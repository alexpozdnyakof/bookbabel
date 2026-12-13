//! LLM translation core: prompt construction, batching, structural
//! validation, and the OpenAI-compatible chat-completions client.

use crate::format::BookFormat;
use regex::Regex;
use serde_json::{json, Value};
use std::time::Duration;

pub const BATCH_SIZE: usize = 32;

const SYSTEM_TEMPLATE: &str = r#"You are a professional technical translator translating {book} into {lang}.

Rules:
1. Translate the segment to {lang}. Preserve {markup} formatting exactly (links, code spans, bold, italics, lists).
2. NEVER translate code: text inside backticks, identifiers, function names, file names, URLs must stay unchanged.
3. Keep placeholders like {{name}}, %s, [text](url) intact.
4. Use the established terminology consistently:
{glossary}
5. Tone: technical, precise, same style as the original. Address the reader as in the original text.
6. Output ONLY the translated segment, nothing else."#;

/// Stable "style guide" appended to the system prompt (~1k tokens) to push
/// requests over the provider's automatic prompt-caching threshold: cached
/// input bills at $0.50/1M vs $2.00/1M (grok-4.6 pricing). Do NOT change the
/// content casually — any change invalidates the cache.
const CACHE_PAD: &str = r#"

## Style guide (reference material — follow consistently)

### Formatting
- Preserve all Markdown exactly: link targets, code spans with backticks,
  bold/italic markers, heading levels, list structure, blockquote markers.
- Never translate content inside backticks: identifiers, commands, file names.
- Never translate URL paths; keep query strings unchanged.
- Keep numeric formats as in the source (1,000,000.5 stays as is).

### Numbers, units, notation
- Keep gas amounts, ether amounts and addresses exactly as written.
- Translate unit words when they are prose ("10 days" -> "10 days"),
  keep symbolic notation unchanged ("10 days" inside code stays).
- Hex values (0x...) are never altered.

### Tone
- Technical, precise, neutral. The book addresses the reader directly.
- Prefer established translations of technical terms; do not invent new ones.
- When a term has no established translation, keep the English term.

### Common patterns in this book
- Chapter cross-references ("As we saw in Chapter 7") must keep the chapter
  number intact and point to the same chapter.
- Warnings and notes starting with "Note"/"Warning" keep their marker style.
- Function signatures and decorators are code: never translate them.
- Smart contract, transaction, block, address, wallet, key, signature,
  gas, opcode, bytecode, compiler, deployment are core domain terms:
  translate them the same way every time.
"#;

pub fn build_system_prompt(book: &str, lang: &str, markup: &str, glossary_lines: &str, cache_pad: bool) -> String {
    let glossary_section = if glossary_lines.is_empty() {
        "   (no glossary provided — use the most established terminology)".to_string()
    } else {
        glossary_lines.to_string()
    };
    let mut system = SYSTEM_TEMPLATE
        .replace("{book}", book)
        .replace("{lang}", lang)
        .replace("{markup}", markup)
        .replace("{glossary}", &glossary_section);
    if cache_pad {
        system.push_str(CACHE_PAD);
    }
    system
}

/// Structural acceptance test: the multiset of format-specific protected
/// tokens must be identical in source and translation. Cheap, no LLM.
pub fn validate(fmt: &dyn BookFormat, msgid: &str, msgstr: &str) -> bool {
    let mut a = fmt.protected_tokens(msgid);
    let mut b = fmt.protected_tokens(msgstr);
    a.sort();
    b.sort();
    a == b
}

pub struct Client {
    http: reqwest::blocking::Client,
    base_url: String,
    api_key: String,
    pub model: String,
    pub reasoning_effort: Option<String>,
}

impl Client {
    pub fn new(base_url: &str, api_key: &str, model: &str, reasoning_effort: Option<String>) -> Self {
        Client {
            http: reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(300))
                .build()
                .expect("failed to build HTTP client"),
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key: api_key.to_string(),
            model: model.to_string(),
            reasoning_effort,
        }
    }

    /// One chat-completion round-trip. Returns (content, total tokens).
    pub fn chat(&self, system: &str, user: &str) -> Result<(String, usize), String> {
        let mut body = json!({
            "model": self.model,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user},
            ],
            "temperature": 0.2,
        });
        if let Some(effort) = &self.reasoning_effort {
            body["reasoning_effort"] = json!(effort);
        }

        let resp = self
            .http
            .post(format!("{}/chat/completions", self.base_url))
            .header("Content-Type", "application/json")
            .header("Authorization", format!("Bearer {}", self.api_key))
            .json(&body)
            .send()
            .map_err(|e| e.to_string())?;

        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().unwrap_or_default();
            return Err(format!("HTTP {status}: {text}"));
        }

        let data: Value = resp.json().map_err(|e| e.to_string())?;
        let content = data["choices"][0]["message"]["content"]
            .as_str()
            .ok_or("missing choices[0].message.content")?
            .to_string();
        let tokens = data["usage"]["total_tokens"].as_u64().unwrap_or(0) as usize;
        Ok((content, tokens))
    }

    /// Translate one batch of segments. Returns (id -> translation, total tokens).
    pub fn translate_batch(
        &self,
        system: &str,
        segments: &[&str],
        lang_name: &str,
        extra_rules: &str,
    ) -> Result<(std::collections::HashMap<usize, String>, usize), String> {
        let items = segments
            .iter()
            .enumerate()
            .map(|(i, s)| format!("<seg id={i}>{s}</seg>"))
            .collect::<Vec<_>>()
            .join("\n");
        let rules = if extra_rules.is_empty() {
            String::new()
        } else {
            format!("\n\nAdditional rules:\n{extra_rules}")
        };
        let user = format!(
            "Translate each <seg> to {lang_name}. Output format: one <seg id=N>translation</seg> per line.{rules}\n\n{items}"
        );

        let (content, tokens) = self.chat(system, &user)?;

        let seg_re = Regex::new(r"(?s)<seg id=(\d+)>(.*?)</seg>").unwrap();
        let results = seg_re
            .captures_iter(&content)
            .map(|c| {
                let id: usize = c.get(1).unwrap().as_str().parse().unwrap();
                let text = c.get(2).unwrap().as_str().trim().to_string();
                (id, text)
            })
            .collect();

        Ok((results, tokens))
    }
}

pub struct CostEstimate {
    pub segments: usize,
    pub input_tokens: f64,
    pub output_tokens: f64,
    pub cost_plain: f64,
    pub cost_cached: f64,
}

/// Rough token/cost estimate without calling the API (chars/4 for CJK-heavy
/// text underestimates a bit — treat as a lower bound).
pub fn estimate(
    total_chars: usize,
    segments: usize,
    batch_size: usize,
    input_price: f64,
    output_price: f64,
) -> CostEstimate {
    let batches = (segments + batch_size - 1) / batch_size;
    let inp = total_chars as f64 / 4.0 + 500.0 * batches.max(1) as f64;
    let out = total_chars as f64 / 3.2;
    CostEstimate {
        segments,
        input_tokens: inp,
        output_tokens: out,
        cost_plain: inp / 1e6 * input_price + out / 1e6 * output_price,
        cost_cached: inp / 1e6 * 0.5 + out / 1e6 * output_price,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_detects_mismatch() {
        use crate::format::mdbook::Mdbook;
        assert!(validate(&Mdbook, "call `f()` now", "вызовите `f()` сейчас"));
        assert!(!validate(&Mdbook, "call `f()` now", "вызовите f() сейчас"));
        assert!(!validate(&Mdbook, "see {{name}}", "без плейсхолдера"));
    }

    #[test]
    fn system_prompt_contains_glossary_and_pad() {
        let s = build_system_prompt("a book on mesh networks", "Chinese", "Markdown", "   \"gas\" = \"燃料\"", true);
        assert!(s.contains("a book on mesh networks"));
        assert!(s.contains("into Chinese"));
        assert!(s.contains("\"gas\" = \"燃料\""));
        assert!(s.contains("## Style guide"));
        let s2 = build_system_prompt("a book", "Chinese", "AsciiDoc", "", false);
        assert!(s2.contains("Preserve AsciiDoc formatting"));
        assert!(!s2.contains("## Style guide"));
        assert!(s2.contains("no glossary provided"));
    }
}
