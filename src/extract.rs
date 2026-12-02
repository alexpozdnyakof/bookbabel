//! Glossary generation: extract domain terms from a POT/PO catalog with an
//! LLM, merge, translate into target languages, write TOML glossary files.
//!
//! Pipeline: (optional) frequency hints -> per-chunk LLM extraction ->
//! local dedupe -> LLM merge/filter -> per-language LLM translation.

use crate::glossary::Glossary;
use crate::translator::Client;
use regex::Regex;
use std::collections::{BTreeSet, HashMap};

/// ~40K chars ≈ 10-13K tokens per extraction chunk.
const CHUNK_CHARS: usize = 40_000;
const MIN_FREQ: usize = 5;
const TOP_UNIGRAMS: usize = 30;
const TOP_BIGRAMS: usize = 60;
const TOP_TRIGRAMS: usize = 30;

const STOPWORDS: &[&str] = &[
    "the", "a", "an", "and", "or", "but", "of", "to", "in", "on", "for", "with", "as", "at",
    "by", "from", "is", "are", "was", "were", "be", "been", "it", "its", "this", "that",
    "these", "those", "you", "your", "we", "our", "they", "their", "he", "she", "his", "her",
    "not", "no", "can", "will", "would", "should", "could", "may", "might", "must", "do",
    "does", "did", "have", "has", "had", "if", "then", "than", "so", "such", "when", "which",
    "who", "what", "how", "all", "any", "each", "more", "most", "other", "some", "only",
    "also", "into", "out", "up", "down", "over", "under", "between", "through", "about",
];

const EXTRACT_SYSTEM: &str = "You extract domain terminology from technical books. \
Output ONLY a plain list, one term per line: lowercase, singular, 1-4 words, no numbering, \
no explanations. Skip code identifiers, file names, proper names of people, and generic words.";

const MERGE_SYSTEM: &str = "You curate a glossary for translating a technical book. \
Pick the 30-60 most important domain terms from the candidates. Output ONLY a plain list, \
one term per line, lowercase, no numbering, no explanations.";

/// Remove everything that must not be translated anyway: code spans, URLs,
/// placeholders, HTML tags. What remains is prose worth counting.
pub fn strip_non_prose(text: &str) -> String {
    let re =
        Regex::new(r"`[^`]*`|https?://\S+|\{\w+\}|</?[a-zA-Z][^>]*>|!\[[^\]]*\]\([^)]*\)").unwrap();
    re.replace_all(text, " ").to_string()
}

fn is_stopword(w: &str) -> bool {
    STOPWORDS.contains(&w)
}

/// Crude singular form for counting: "contracts" -> "contract". Keeps the
/// original surface form in the output; only groups counts together.
fn naive_singular(w: &str) -> &str {
    if w.len() > 3 && w.ends_with('s') && !w.ends_with("ss") && !w.ends_with("us") {
        &w[..w.len() - 1]
    } else {
        w
    }
}

/// Frequency hints: top n-grams of prose (code stripped), bucketed by n so
/// unigrams don't drown out the bigrams/trigrams where most terms live.
pub fn freq_hints(msgids: &[String]) -> Vec<String> {
    let word_re = Regex::new(r"[a-z][a-z\-']+").unwrap();
    let mut unigrams: HashMap<String, usize> = HashMap::new();
    let mut bigrams: HashMap<String, usize> = HashMap::new();
    let mut trigrams: HashMap<String, usize> = HashMap::new();

    for msgid in msgids {
        let prose = strip_non_prose(msgid).to_lowercase();
        let words: Vec<&str> = word_re.find_iter(&prose).map(|m| m.as_str()).collect();
        for (i, w) in words.iter().enumerate() {
            let singular = naive_singular(w);
            if !is_stopword(w) {
                *unigrams.entry(singular.to_string()).or_default() += 1;
            }
            if i + 1 < words.len() {
                let b = format!("{} {}", naive_singular(w), naive_singular(words[i + 1]));
                if !is_stopword(w) && !is_stopword(words[i + 1]) {
                    *bigrams.entry(b).or_default() += 1;
                }
            }
            if i + 2 < words.len() {
                let t = format!(
                    "{} {} {}",
                    naive_singular(w),
                    naive_singular(words[i + 1]),
                    naive_singular(words[i + 2])
                );
                if !is_stopword(w) && !is_stopword(words[i + 2]) {
                    *trigrams.entry(t).or_default() += 1;
                }
            }
        }
    }

    fn top(map: HashMap<String, usize>, n: usize) -> Vec<String> {
        let mut v: Vec<(String, usize)> =
            map.into_iter().filter(|(_, c)| *c >= MIN_FREQ).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v.into_iter().take(n).map(|(t, _)| t).collect()
    }

    let mut out = top(unigrams, TOP_UNIGRAMS);
    out.extend(top(bigrams, TOP_BIGRAMS));
    out.extend(top(trigrams, TOP_TRIGRAMS));
    out
}

/// Split msgids into chunks of ~CHUNK_CHARS for extraction requests.
pub fn chunk_msgids(msgids: &[String]) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut cur = String::new();
    for m in msgids {
        if !cur.is_empty() && cur.len() + m.len() > CHUNK_CHARS {
            chunks.push(std::mem::take(&mut cur));
        }
        cur.push_str(m);
        cur.push('\n');
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    chunks
}

/// Parse "one term per line" LLM output into normalized terms.
fn parse_term_lines(content: &str) -> Vec<String> {
    content
        .lines()
        .map(|l| {
            l.trim()
                .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == '-' || c == '*')
                .trim()
                .to_lowercase()
        })
        .filter(|l| !l.is_empty() && l.split_whitespace().count() <= 5 && l.len() <= 60)
        .collect()
}

/// Parse "en term<TAB>translation" lines from the per-language call.
fn parse_translation_lines(content: &str) -> Vec<(String, String)> {
    content
        .lines()
        .filter_map(|l| {
            let (en, tr) = l.split_once('\t').or_else(|| l.split_once(" = "))?;
            let en = en.trim().trim_matches('"').to_lowercase();
            let tr = tr.trim().trim_matches('"').to_string();
            if en.is_empty() || tr.is_empty() {
                None
            } else {
                Some((en, tr))
            }
        })
        .collect()
}

fn chat_with_retry(client: &Client, system: &str, user: &str) -> Result<(String, usize), String> {
    let mut last_err = String::new();
    for attempt in 1..=3 {
        match client.chat(system, user) {
            Ok(r) => return Ok(r),
            Err(e) => {
                last_err = e;
                eprintln!("  retry {attempt}/3: {last_err}");
                std::thread::sleep(std::time::Duration::from_secs(10 * attempt));
            }
        }
    }
    Err(last_err)
}

pub struct Generated {
    pub glossaries: Vec<(String, String, Glossary)>, // (code, lang name, glossary)
    pub total_tokens: usize,
    pub term_count: usize,
}

/// Full generation pipeline. `langs` is (file code, language name) pairs.
pub fn generate(
    client: &Client,
    book: &str,
    msgids: &[String],
    langs: &[(String, String)],
    use_freq_hint: bool,
) -> Result<Generated, String> {
    let mut total_tokens = 0usize;

    // Stage A (optional): deterministic frequency hints for recall.
    let hints = if use_freq_hint {
        let h = freq_hints(msgids);
        println!("Frequency hints: {} candidates", h.len());
        h
    } else {
        Vec::new()
    };

    // Stage B: per-chunk LLM extraction.
    let chunks = chunk_msgids(msgids);
    println!("Extracting terms from {} chunks...", chunks.len());
    let mut candidates: Vec<String> = Vec::new();
    for (i, chunk) in chunks.iter().enumerate() {
        let hint_block = if hints.is_empty() {
            String::new()
        } else {
            format!(
                "\n\nFrequent word sequences in this book (hints, may contain noise):\n{}",
                hints.join(", ")
            )
        };
        let user = format!(
            "Book: {book}\n\nExtract domain terms from this excerpt (one per line):{hint_block}\n\n{chunk}"
        );
        let (content, tokens) = chat_with_retry(client, EXTRACT_SYSTEM, &user)?;
        total_tokens += tokens;
        let terms = parse_term_lines(&content);
        println!("  chunk {}/{}: {} terms", i + 1, chunks.len(), terms.len());
        candidates.extend(terms);
    }

    // Local dedupe (case-insensitive, first form wins), then LLM merge.
    let mut seen = BTreeSet::new();
    candidates.retain(|t| seen.insert(t.clone()));
    println!("Merging {} unique candidates...", candidates.len());
    let user = format!(
        "Book: {book}\n\nCandidates:\n{}\n\nPick the 30-60 terms a translator must render consistently.",
        candidates.join("\n")
    );
    let (content, tokens) = chat_with_retry(client, MERGE_SYSTEM, &user)?;
    total_tokens += tokens;
    let terms = parse_term_lines(&content);
    if terms.is_empty() {
        return Err("merge step returned no terms".to_string());
    }
    println!("Final term list: {} terms", terms.len());

    // Stage C: translate the term list into each target language.
    let mut glossaries = Vec::new();
    for (code, lang) in langs {
        let user = format!(
            "Translate each English term to {lang}. Output one term per line as: english term<TAB>translation\n\n{}",
            terms.join("\n")
        );
        let (content, tokens) = chat_with_retry(client, EXTRACT_SYSTEM, &user)?;
        total_tokens += tokens;
        let pairs = parse_translation_lines(&content);
        println!("  {lang}: {} terms translated", pairs.len());
        glossaries.push((code.clone(), lang.clone(), pairs.into_iter().collect()));
    }

    Ok(Generated {
        glossaries,
        total_tokens,
        term_count: terms.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_removes_code_and_urls() {
        let s = strip_non_prose("Call `msg.sender` see https://x.io/a and {name} <b>bold</b> text");
        assert!(!s.contains("msg.sender"));
        assert!(!s.contains("https"));
        assert!(!s.contains("{name}"));
        assert!(s.contains("bold"));
        assert!(s.contains("text"));
    }

    #[test]
    fn freq_hints_buckets_and_plurals() {
        let msgids: Vec<String> = (0..6)
            .map(|i| {
                format!(
                    "The mesh network routes packets. Mesh networks use firmware v{i}. `meshCode()` https://x.io"
                )
            })
            .collect();
        let hints = freq_hints(&msgids);
        // plural merged into singular, bigram present
        assert!(hints.iter().any(|h| h == "mesh network"), "hints: {hints:?}");
        // code identifier must not leak into hints
        assert!(!hints.iter().any(|h| h.contains("meshcode")));
    }

    #[test]
    fn chunking_respects_budget() {
        let msgids: Vec<String> = (0..10).map(|_| "x".repeat(CHUNK_CHARS / 3)).collect();
        let chunks = chunk_msgids(&msgids);
        assert!(chunks.len() >= 3);
        assert!(chunks.iter().all(|c| c.len() <= CHUNK_CHARS + CHUNK_CHARS / 3));
    }

    #[test]
    fn parse_term_lines_cleans_output() {
        let out = "1. Smart Contract\n- mesh network\n\n* firmware\nthis line is way too long to be a real term of any book because it keeps going\n";
        let terms = parse_term_lines(out);
        assert_eq!(terms, vec!["smart contract", "mesh network", "firmware"]);
    }

    #[test]
    fn parse_translation_lines_tab_and_eq() {
        let out = "smart contract\tсмарт-контракт\nmesh network = ячеистая сеть\nbroken line\n";
        let pairs = parse_translation_lines(out);
        assert_eq!(pairs.len(), 2);
        assert_eq!(pairs[0], ("smart contract".to_string(), "смарт-контракт".to_string()));
        assert_eq!(pairs[1], ("mesh network".to_string(), "ячеистая сеть".to_string()));
    }
}
