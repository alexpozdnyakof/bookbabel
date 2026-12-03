//! Audiobook generation from a PO/POT catalog: markdown -> speech text,
//! code blocks -> LLM narration, chapters grouped via `#: src/...` refs.
//! TTS and ffmpeg orchestration live in main (subcommand `voice`).

use crate::po::Catalog;
use regex::Regex;

#[derive(Clone, Copy, PartialEq)]
pub enum CodeMode {
    Narrate,
    Announce,
    Skip,
}

pub struct SpeechItem {
    pub text: String,
    /// pause after this item, milliseconds
    pub pause_ms: u32,
    /// true if produced by the code narrator (for stats)
    pub narrated: bool,
}

/// One position in a chapter: either ready-to-speak text or a code block
/// waiting for the narrator LLM (replaced in place, order preserved).
pub enum Item {
    Speak(SpeechItem),
    PendingCode { code: String, announce: String },
}

pub struct Chapter {
    pub slug: String, // e.g. "chapter_9" from "src/chapter_9.md"
    pub title: String,
    pub items: Vec<Item>,
}

pub fn is_code_block(msgid: &str) -> bool {
    msgid.trim_start().starts_with("```")
}

fn chapter_slug(comments: &[String]) -> Option<String> {
    // An entry may be referenced from several files ("#: src/SUMMARY.md
    // src/chapter_9.md") — the TOC ref must not hide the real chapter ref.
    for c in comments {
        if let Some(rest) = c.strip_prefix("#: ") {
            for file in rest.split_whitespace() {
                let Some(stem) = file.strip_prefix("src/") else { continue };
                if stem == "SUMMARY.md" {
                    continue;
                }
                return Some(stem.trim_end_matches(".md").to_string());
            }
        }
    }
    None
}

/// Strip the baked-in line numbers mdbook examples carry ("1 contract X {").
pub fn strip_line_numbers(code: &str) -> String {
    let line_re = Regex::new(r"^\d+([ \t])").unwrap();
    let blank_re = Regex::new(r"^\d+$").unwrap();
    code.lines()
        .map(|l| {
            let l = line_re.replace(l, "$1");
            if blank_re.is_match(&l) {
                String::new()
            } else {
                l.into_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Extract the inner code of a fenced block (drop ``` fences and language tag).
pub fn unfence(msgid: &str) -> String {
    let t = msgid.trim();
    let inner = t
        .strip_prefix("```")
        .map(|rest| {
            // drop the language tag on the first line
            match rest.find('\n') {
                Some(i) => &rest[i + 1..],
                None => rest,
            }
        })
        .unwrap_or(t);
    inner.trim_end_matches("```").trim().to_string()
}

/// Markdown -> speakable prose. Deterministic, no LLM.
pub fn md_to_speech(md: &str) -> String {
    let mut s = md.to_string();
    // images: keep alt text
    let img = Regex::new(r"!\[([^\]]*)\]\([^)]*\)").unwrap();
    s = img.replace_all(&s, "$1").to_string();
    // links: keep anchor text
    let link = Regex::new(r"\[([^\]]+)\]\([^)]*\)").unwrap();
    s = link.replace_all(&s, "$1").to_string();
    // reference-style links and footnote defs
    let reflink = Regex::new(r"(?m)^\[[^\]]+\]:\s*\S+.*$").unwrap();
    s = reflink.replace_all(&s, "").to_string();
    // html tags
    let html = Regex::new(r"</?[a-zA-Z][^>]*>").unwrap();
    s = html.replace_all(&s, "").to_string();
    // inline code: keep the identifier itself
    let code = Regex::new(r"`([^`]+)`").unwrap();
    s = code.replace_all(&s, "$1").to_string();
    // emphasis markers
    let em = Regex::new(r"(\*\*|__|\*|_)").unwrap();
    s = em.replace_all(&s, "").to_string();
    // heading markers
    let heading = Regex::new(r"(?m)^#{1,6}\s*").unwrap();
    s = heading.replace_all(&s, "").to_string();
    // tables -> one announcement
    let table = Regex::new(r"(?m)^\|.*\|\s*$").unwrap();
    if table.is_match(&s) {
        s = table.replace_all(&s, "").to_string();
        if !s.contains("see the book") {
            s.push_str("\n\nThere is a table here, see the book.");
        }
    }
    // horizontal rules
    let hr = Regex::new(r"(?m)^\s*(-{3,}|\*{3,})\s*$").unwrap();
    s = hr.replace_all(&s, "").to_string();
    // collapse >2 newlines
    let nl = Regex::new(r"\n{3,}").unwrap();
    nl.replace_all(&s, "\n\n").trim().to_string()
}

const NARRATOR_SYSTEM: &str = r#"You are narrating a technical audiobook in {lang}. Describe the code listing aloud for a listener who cannot see it.
Rules:
- 2-6 sentences of natural spoken {lang}, no markdown, no bullet points.
- Say what the listing demonstrates, name the key variables/functions in words, and walk through the flow in order ("first it checks..., then it..., finally...").
- Do NOT spell out syntax character by character; convey the meaning.
- Use this terminology consistently:
{glossary}"#;

pub fn narrator_prompt(lang: &str, glossary_lines: &str) -> String {
    let glossary = if glossary_lines.is_empty() {
        "   (use established terminology)".to_string()
    } else {
        glossary_lines.to_string()
    };
    NARRATOR_SYSTEM
        .replace("{lang}", lang)
        .replace("{glossary}", &glossary)
}

pub fn narrator_user(book: &str, code: &str) -> String {
    format!("Book: {book}\n\nNarrate this code listing:\n\n{code}")
}

/// Turn catalog entries into chapters, preserving segment order. Code blocks
/// become `Item::PendingCode` (mode narrate) for main to resolve via LLM.
pub fn build_chapters(
    catalog: &Catalog,
    code_mode: CodeMode,
    chapter_filter: Option<&str>,
) -> Vec<Chapter> {
    let mut chapters: Vec<Chapter> = Vec::new();
    let mut by_slug: std::collections::HashMap<String, usize> = std::collections::HashMap::new();

    for entry in &catalog.entries {
        if entry.msgid.trim().is_empty() {
            continue;
        }
        let Some(slug) = chapter_slug(&entry.comments) else {
            continue;
        };
        if let Some(f) = chapter_filter {
            if slug != f {
                continue;
            }
        }
        // entries of one chapter are NOT necessarily adjacent in the POT:
        // headings shared with SUMMARY.md sit in the TOC block at the top
        let ci = *by_slug.entry(slug.clone()).or_insert_with(|| {
            chapters.push(Chapter {
                slug: slug.clone(),
                title: String::new(),
                items: Vec::new(),
            });
            chapters.len() - 1
        });

        // speak the translation if present, else the original
        let source = if entry.msgstr.trim().is_empty() {
            &entry.msgid
        } else {
            &entry.msgstr
        };

        if is_code_block(&entry.msgid) {
            let announce = "There is a code listing here, see the book.".to_string();
            match code_mode {
                CodeMode::Skip => {}
                CodeMode::Announce => {
                    chapters[ci].items.push(Item::Speak(SpeechItem {
                        text: announce,
                        pause_ms: 500,
                        narrated: false,
                    }));
                }
                CodeMode::Narrate => {
                    chapters[ci].items.push(Item::PendingCode {
                        code: strip_line_numbers(&unfence(&entry.msgid)),
                        announce,
                    });
                }
            }
            continue;
        }

        let text = md_to_speech(source);
        if text.is_empty() {
            continue;
        }
        // xgettext strips '#' from headings, so markdown markers can't
        // identify them — but the first entry of a chapter IS its heading.
        let is_first = chapters[ci].items.is_empty();
        if is_first {
            chapters[ci].title = text.clone();
        }
        chapters[ci].items.push(Item::Speak(SpeechItem {
            text,
            pause_ms: if is_first { 900 } else { 500 },
            narrated: false,
        }));
    }

    chapters
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_code_blocks() {
        assert!(is_code_block("```solidity\ncontract X {}\n```"));
        assert!(is_code_block("  ```bash\nls\n```"));
        assert!(!is_code_block("Use `f()` here"));
    }

    #[test]
    fn strips_baked_line_numbers() {
        let code = "1 contract EtherStore {\n2      uint256 x = 1;\n3\n10    function f() {}";
        let out = strip_line_numbers(code);
        assert_eq!(out, " contract EtherStore {\n      uint256 x = 1;\n\n    function f() {}");
    }

    #[test]
    fn unfence_drops_language_tag() {
        assert_eq!(unfence("```solidity\ncontract X {}\n```"), "contract X {}");
        assert_eq!(unfence("```\nls -la\n```"), "ls -la");
    }

    #[test]
    fn md_to_speech_cleans_markdown() {
        let md = "## Heading\n\nSee [the docs](https://x.io) and `msg.sender`. ![diagram of a block](img.png)\n\n| a | b |\n|---|---|\n| 1 | 2 |";
        let s = md_to_speech(md);
        assert!(!s.contains("http"));
        assert!(!s.contains("##"));
        assert!(!s.contains('`'));
        assert!(s.contains("the docs"));
        assert!(s.contains("msg.sender"));
        assert!(s.contains("diagram of a block"));
        assert!(s.contains("table here"));
        assert!(!s.contains("|---|"));
    }

    #[test]
    fn chapter_slug_from_comments() {
        let c = vec!["#: src/chapter_9.md".to_string()];
        assert_eq!(chapter_slug(&c), Some("chapter_9".to_string()));
        let toc = vec!["#: src/SUMMARY.md".to_string()];
        assert_eq!(chapter_slug(&toc), None);
        // TOC label shared with the chapter heading: the chapter ref wins
        let shared = vec!["#: src/SUMMARY.md src/preface.md".to_string()];
        assert_eq!(chapter_slug(&shared), Some("preface".to_string()));
    }

    #[test]
    fn narrator_prompt_has_lang_and_glossary() {
        let p = narrator_prompt("Russian", "   \"gas\" = \"газ\"");
        assert!(p.contains("audiobook in Russian"));
        assert!(p.contains("\"gas\" = \"газ\""));
    }
}
