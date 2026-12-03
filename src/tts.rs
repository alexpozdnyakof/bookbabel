//! TTS provider client (xAI Grok TTS: POST {base}/tts -> raw MP3 bytes).

use serde_json::json;
use std::time::Duration;

/// Grok TTS rejects requests above this size.
pub const MAX_TTS_CHARS: usize = 15_000;

pub struct TtsClient {
    http: reqwest::blocking::Client,
    base_url: String,
    api_key: String,
    pub model: String,
    pub voice: String,
    pub language: String,
}

impl TtsClient {
    pub fn new(base_url: &str, api_key: &str, model: &str, voice: &str, language: &str) -> Self {
        TtsClient {
            http: reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(300))
                .build()
                .expect("failed to build HTTP client"),
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key: api_key.to_string(),
            model: model.to_string(),
            voice: voice.to_string(),
            language: language.to_string(),
        }
    }

    /// Synthesize one text into MP3 bytes.
    pub fn synthesize(&self, text: &str) -> Result<Vec<u8>, String> {
        let body = json!({
            "text": text,
            "voice_id": self.voice,
            "model": self.model,
            "language": self.language,
            "output_format": {"format": "mp3", "sample_rate": 44100},
        });
        let resp = self
            .http
            .post(format!("{}/tts", self.base_url))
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
        resp.bytes().map(|b| b.to_vec()).map_err(|e| e.to_string())
    }
}

/// Split text into <= MAX_TTS_CHARS pieces on paragraph/sentence boundaries.
pub fn split_for_tts(text: &str) -> Vec<String> {
    if text.len() <= MAX_TTS_CHARS {
        return vec![text.to_string()];
    }
    let mut pieces = Vec::new();
    let mut cur = String::new();
    for para in text.split("\n\n") {
        if !cur.is_empty() && cur.len() + para.len() + 2 > MAX_TTS_CHARS {
            pieces.push(std::mem::take(&mut cur));
        }
        if para.len() > MAX_TTS_CHARS {
            // last resort: hard split on spaces
            for word in para.split_whitespace() {
                if cur.len() + word.len() + 1 > MAX_TTS_CHARS {
                    pieces.push(std::mem::take(&mut cur));
                }
                cur.push_str(word);
                cur.push(' ');
            }
        } else {
            cur.push_str(para);
            cur.push_str("\n\n");
        }
    }
    if !cur.trim().is_empty() {
        pieces.push(cur);
    }
    pieces
}

/// Deterministic FNV-1a hash for cache keys (stable across runs, unlike
/// std's DefaultHasher).
pub fn cache_key(text: &str, voice: &str, model: &str, lang: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in format!("{voice}|{model}|{lang}|{text}").as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_not_split() {
        assert_eq!(split_for_tts("hello world").len(), 1);
    }

    #[test]
    fn long_text_split_under_limit() {
        let para = "word ".repeat(2000); // ~10k chars
        let text = format!("{para}\n\n{para}\n\n{para}");
        let pieces = split_for_tts(&text);
        assert!(pieces.len() >= 2);
        assert!(pieces.iter().all(|p| p.len() <= MAX_TTS_CHARS));
    }

    #[test]
    fn cache_key_stable_and_sensitive() {
        let a = cache_key("hello", "sal", "grok-tts", "en");
        assert_eq!(a, cache_key("hello", "sal", "grok-tts", "en"));
        assert_ne!(a, cache_key("hello", "eve", "grok-tts", "en"));
        assert_ne!(a, cache_key("hello!", "sal", "grok-tts", "en"));
    }
}
