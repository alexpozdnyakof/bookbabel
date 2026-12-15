use super::{run_cmd, BookFormat, SpeechBlock};
use regex::Regex;
use std::path::{Path, PathBuf};

pub struct Mdbook;

impl BookFormat for Mdbook {
    fn name(&self) -> &'static str {
        "mdbook"
    }

    fn markup_name(&self) -> &'static str {
        "Markdown"
    }

    fn extract(&self, src: &Path, out_pot: &Path) -> Result<(), String> {
        let abs_out = absolutize(out_pot);
        let out_dir = abs_out.parent().ok_or("POT path has no parent")?;
        std::fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
        let pot_name = abs_out.file_name().ok_or("bad POT filename")?.to_string_lossy();
        let mdb_output = format!(
            "{{\"xgettext\": {{\"pot-file\": \"{pot_name}\", \"granularity\": 0}}}}"
        );
        let build_dir = out_dir.to_string_lossy().into_owned();
        run_cmd(
            "mdbook",
            &["build", "-d", &build_dir],
            Some(src),
            &[
                ("MDBOOK_OUTPUT", &mdb_output),
                ("MDBOOK_BOOK__LANGUAGE", "en"),
            ],
        )
    }

    fn render(&self, src: &Path, po_dir: &Path, lang: &str, out: &Path) -> Result<(), String> {
        let abs_po = absolutize(po_dir);
        let abs_out = absolutize(out);
        let po_str = abs_po.to_string_lossy().into_owned();
        let out_str = abs_out.to_string_lossy().into_owned();
        let site_url = format!("/{lang}/");
        run_cmd(
            "mdbook",
            &["build", "-d", &out_str],
            Some(src),
            &[
                ("MDBOOK_BOOK__LANGUAGE", lang),
                ("MDBOOK_BOOK__PO_DIR", &po_str),
                ("MDBOOK_OUTPUT__HTML__SITE_URL", &site_url),
            ],
        )?;
        polish_font_loading(&abs_out)
    }

    fn speech_block(&self, msgid: &str) -> SpeechBlock {
        if msgid.trim_start().starts_with("```") {
            SpeechBlock::Code
        } else if msgid.trim_start().starts_with('|') && msgid.lines().any(|l| l.contains("---")) {
            SpeechBlock::AnnounceTable
        } else if msgid.trim().is_empty() {
            SpeechBlock::Skip
        } else {
            SpeechBlock::Prose
        }
    }

    fn speak(&self, text: &str) -> String {
        to_speech(text)
    }

    fn strip_non_prose(&self, text: &str) -> String {
        let re = Regex::new(r"`[^`]*`|https?://\S+|\{\w+\}|</?[a-zA-Z][^>]*>|!\[[^\]]*\]\([^)]*\)")
            .unwrap();
        re.replace_all(text, " ").to_string()
    }

    fn protected_tokens(&self, text: &str) -> Vec<String> {
        let re = Regex::new(r"`[^`]+`|\{\w+\}|%[sd]|https?://[^\s)]+").unwrap();
        re.find_iter(text).map(|m| m.as_str().to_string()).collect()
    }
}

/// Turn raw POT text into speakable prose. Deterministic, no LLM.
pub fn to_speech(md: &str) -> String {
    let mut s = md.to_string();
    let img = Regex::new(r"!\[([^\]]*)\]\([^)]*\)").unwrap();
    s = img.replace_all(&s, "$1").to_string();
    let link = Regex::new(r"\[([^\]]+)\]\([^)]*\)").unwrap();
    s = link.replace_all(&s, "$1").to_string();
    let reflink = Regex::new(r"(?m)^\[[^\]]+\]:\s*\S+.*$").unwrap();
    s = reflink.replace_all(&s, "").to_string();
    let html = Regex::new(r"</?[a-zA-Z][^>]*>").unwrap();
    s = html.replace_all(&s, "").to_string();
    let code = Regex::new(r"`([^`]+)`").unwrap();
    s = code.replace_all(&s, "$1").to_string();
    let em = Regex::new(r"(\*\*|__|\*|_)").unwrap();
    s = em.replace_all(&s, "").to_string();
    let heading = Regex::new(r"(?m)^#{1,6}\s*").unwrap();
    s = heading.replace_all(&s, "").to_string();
    let table = Regex::new(r"(?m)^\|.*\|\s*$").unwrap();
    if table.is_match(&s) {
        s = table.replace_all(&s, "").to_string();
        if !s.contains("see the book") {
            s.push_str("\n\nThere is a table here, see the book.");
        }
    }
    let hr = Regex::new(r"(?m)^\s*(-{3,}|\*{3,})\s*$").unwrap();
    s = hr.replace_all(&s, "").to_string();
    let nl = Regex::new(r"\n{3,}").unwrap();
    nl.replace_all(&s, "\n\n").trim().to_string()
}

pub(crate) fn polish_font_loading(out: &Path) -> Result<(), String> {
    let fonts_css = out.join("fonts/fonts.css");
    let Ok(css) = std::fs::read_to_string(&fonts_css) else {
        return Ok(());
    };

    let mut preloads = Vec::new();
    let url_re = Regex::new(r"url\('([^']*open-sans[^']*(?:regular|700)\.woff2)'\)").unwrap();
    for cap in url_re.captures_iter(&css) {
        let name = &cap[1];
        if out.join("fonts").join(name).is_file() && !preloads.contains(&name.to_string()) {
            preloads.push(name.to_string());
        }
    }
    preloads.sort();

    if !css.contains("font-display") {
        let block_re = Regex::new(r"(?s)(@font-face\s*\{[^}]*?)(\s*\})").unwrap();
        let patched = block_re.replace_all(&css, "$1\n  font-display: block;$2");
        std::fs::write(&fonts_css, patched.as_bytes()).map_err(|e| e.to_string())?;
    }

    if preloads.is_empty() {
        return Ok(());
    }
    let rd = std::fs::read_dir(out).map_err(|e| e.to_string())?;
    for entry in rd {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.extension().and_then(|s| s.to_str()) != Some("html") {
            continue;
        }
        let html = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        if html.contains(r#"rel="preload""#) {
            continue;
        }
        let links: String = preloads
            .iter()
            .map(|name| {
                format!(
                    "        <link rel=\"preload\" href=\"fonts/{name}\" as=\"font\" type=\"font/woff2\" crossorigin>\n"
                )
            })
            .collect();
        let updated = if let Some(pos) = html.find("</head>") {
            format!("{}{}{}", &html[..pos], links, &html[pos..])
        } else {
            continue;
        };
        std::fs::write(&path, updated).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn absolutize(p: &Path) -> PathBuf {
    if p.is_absolute() {
        return p.to_path_buf();
    }
    std::env::current_dir().map(|cwd| cwd.join(p)).unwrap_or_else(|_| p.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_markdown_for_speech() {
        let md = "## Heading\n\nSee [the docs](https://x.io) and `msg.sender`. ![diagram of a block](img.png)\n\n| a | b |\n|---|---|\n| 1 | 2 |";
        let s = to_speech(md);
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
    fn strips_code_and_urls_from_prose() {
        let s = Mdbook.strip_non_prose("Call `msg.sender` see https://x.io/a and {name} <b>bold</b> text");
        assert!(!s.contains("msg.sender"));
        assert!(!s.contains("https"));
        assert!(!s.contains("{name}"));
        assert!(s.contains("bold"));
    }

    #[test]
    fn prevents_fout_with_block_display_and_preload() {
        let dir = std::env::temp_dir().join(format!("bb-mdbook-fonts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("fonts")).unwrap();
        std::fs::write(
            dir.join("fonts/fonts.css"),
            "@font-face {\n  font-family: 'Open Sans';\n  src: url('open-sans-v17-all-charsets-regular.woff2') format('woff2');\n}\n\
             @font-face {\n  font-family: 'Open Sans';\n  font-weight: 700;\n  src: url('open-sans-v17-all-charsets-700.woff2') format('woff2');\n}\n\
             @font-face {\n  font-family: 'Source Code Pro';\n  src: url('source-code-pro-v11-all-charsets-500.woff2') format('woff2');\n}\n",
        )
        .unwrap();
        for name in [
            "open-sans-v17-all-charsets-regular.woff2",
            "open-sans-v17-all-charsets-700.woff2",
        ] {
            std::fs::write(dir.join("fonts").join(name), b"font").unwrap();
        }
        std::fs::write(dir.join("index.html"), "<html><head>\n</head><body></body></html>").unwrap();

        polish_font_loading(&dir).unwrap();
        polish_font_loading(&dir).unwrap();

        let css = std::fs::read_to_string(dir.join("fonts/fonts.css")).unwrap();
        assert_eq!(css.matches("font-display: block;").count(), 3);
        let html = std::fs::read_to_string(dir.join("index.html")).unwrap();
        assert_eq!(html.matches(r#"rel="preload""#).count(), 2);
        assert_eq!(html.matches("crossorigin").count(), 2);
        assert!(!html.contains("source-code-pro"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn protected_tokens_cover_code_and_urls() {
        let text = "Use `withdrawFunds` with {{name}} and %s, see https://example.com/x)";
        let p = Mdbook.protected_tokens(text);
        assert_eq!(p, vec!["`withdrawFunds`", "{name}", "%s", "https://example.com/x"]);
    }
}
