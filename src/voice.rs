//! Audiobook generation from a PO/POT catalog: format-specific speech text,
//! code blocks -> LLM narration, chapters grouped via `#:` refs.
//! TTS and ffmpeg orchestration live in main (subcommand `voice`).

use crate::format::{chapter_ref, BookFormat, SpeechBlock};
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
        .map(|rest| match rest.find('\n') {
            Some(i) => &rest[i + 1..],
            None => rest,
        })
        .unwrap_or(t);
    inner.trim_end_matches("```").trim().to_string()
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

/// Default timeline for formats that include all blocks in the POT.
pub fn chapters_from_catalog<F: BookFormat + ?Sized>(
    fmt: &F,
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
        let Some((slug, _)) = chapter_ref(&entry.comments, &["SUMMARY.md"]) else {
            continue;
        };
        if let Some(f) = chapter_filter {
            if slug != f {
                continue;
            }
        }
        let ci = *by_slug.entry(slug.clone()).or_insert_with(|| {
            chapters.push(Chapter {
                slug: slug.clone(),
                title: String::new(),
                items: Vec::new(),
            });
            chapters.len() - 1
        });

        let source = if entry.msgstr.trim().is_empty() {
            &entry.msgid
        } else {
            &entry.msgstr
        };

        match fmt.speech_block(&entry.msgid) {
            SpeechBlock::Skip => continue,
            SpeechBlock::AnnounceTable => {
                chapters[ci].items.push(Item::Speak(SpeechItem {
                    text: "There is a table here, see the book.".to_string(),
                    pause_ms: 500,
                    narrated: false,
                }));
                continue;
            }
            SpeechBlock::AnnounceFormula => {
                chapters[ci].items.push(Item::Speak(SpeechItem {
                    text: "There is a formula here, see the book.".to_string(),
                    pause_ms: 500,
                    narrated: false,
                }));
                continue;
            }
            SpeechBlock::Code => {
                let announce = "There is a code listing here, see the book.".to_string();
                match code_mode {
                    CodeMode::Skip => {}
                    CodeMode::Announce => chapters[ci].items.push(Item::Speak(SpeechItem {
                        text: announce,
                        pause_ms: 500,
                        narrated: false,
                    })),
                    CodeMode::Narrate => chapters[ci].items.push(Item::PendingCode {
                        code: strip_line_numbers(&unfence(&entry.msgid)),
                        announce,
                    }),
                }
                continue;
            }
            SpeechBlock::Prose => {}
        }

        let text = fmt.speak(source);
        if text.is_empty() {
            continue;
        }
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
    fn narrator_prompt_has_lang_and_glossary() {
        let p = narrator_prompt("Russian", "   \"gas\" = \"газ\"");
        assert!(p.contains("audiobook in Russian"));
        assert!(p.contains("\"gas\" = \"газ\""));
    }
}
