use super::mdbook::absolutize;
use super::{chapter_ref, find_adoc, run_cmd, BookFormat, SpeechBlock};
use crate::po::Catalog;
use crate::voice::{Chapter, CodeMode, Item, SpeechItem};
use regex::Regex;
use std::path::Path;

pub struct Asciidoc;

impl BookFormat for Asciidoc {
    fn name(&self) -> &'static str {
        "asciidoc"
    }

    fn markup_name(&self) -> &'static str {
        "AsciiDoc"
    }

    fn extract(&self, src: &Path, out_pot: &Path) -> Result<(), String> {
        let files = find_adoc(src)?;
        if files.is_empty() {
            return Err(format!("no .adoc files in {}", src.display()));
        }
        let abs_out = absolutize(out_pot);
        std::fs::create_dir_all(abs_out.parent().ok_or("bad POT path")?).map_err(|e| e.to_string())?;
        let cfg_path = abs_out.with_extension("po4a.conf");

        let mut cfg = format!("[po4a_paths] {}\n[po4a_alias:book] asciidoc\n", abs_out.display());
        for f in &files {
            let name = f.file_name().ok_or("bad filename")?.to_string_lossy();
            cfg.push_str(&format!("[type: book] {name}\n"));
        }
        std::fs::write(&cfg_path, cfg).map_err(|e| e.to_string())?;
        let cfg_str = cfg_path.to_string_lossy().into_owned();
        let res = run_cmd("po4a", &["--no-translations", &cfg_str], Some(src), &[]);
        std::fs::remove_file(&cfg_path).ok();
        res?;

        let raw = std::fs::read_to_string(&abs_out).map_err(|e| e.to_string())?;
        let mut cat = crate::po::parse(&raw)?;
        cat.entries.retain(|e| !entry_type(e).contains("Target for macro image"));
        cat.header = clean_header(&cat.header);
        std::fs::write(&abs_out, crate::po::save(&cat)).map_err(|e| e.to_string())
    }

    fn render(&self, src: &Path, po_dir: &Path, lang: &str, out: &Path) -> Result<(), String> {
        let files = find_adoc(src)?;
        let pot = find_pot(po_dir)?;
        let po_file = absolutize(&po_dir.join(format!("{lang}.po")));
        if !po_file.exists() {
            return Err(format!("missing catalog {}", po_file.display()));
        }
        let abs_out = absolutize(out);
        std::fs::create_dir_all(&abs_out).map_err(|e| format!("cannot create {}: {e}", abs_out.display()))?;
        let staging = std::env::temp_dir().join(format!(
            "bookbabel-adoc-{}-{lang}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;

        let mut cfg = format!(
            "[po4a_paths] {} {lang}:{}\n[po4a_alias:book] asciidoc\n",
            absolutize(&pot).display(),
            po_file.display()
        );
        for f in &files {
            let name = f.file_name().ok_or("bad filename")?.to_string_lossy();
            std::fs::copy(f, staging.join(&*name)).map_err(|e| e.to_string())?;
            let target = abs_out.join(&*name);
            cfg.push_str(&format!(
                "[type: book] {name} {lang}:{}\n",
                target.display()
            ));
        }
        let abs_src = absolutize(src);
        for sub in ["images", "code", "theme", "draft_images", "snippets", "meta"] {
            let from = abs_src.join(sub);
            for base in [&staging, &abs_out] {
                let to = base.join(sub);
                if from.is_dir() && !to.exists() {
                    #[cfg(unix)]
                    std::os::unix::fs::symlink(&from, &to).map_err(|e| e.to_string())?;
                }
            }
        }

        let cfg_path = staging.join("po4a.conf");
        std::fs::write(&cfg_path, cfg).map_err(|e| e.to_string())?;
        let cfg_str = cfg_path.to_string_lossy().into_owned();
        let po4a_res = run_cmd("po4a", &["-k", "0", "--no-update", &cfg_str], Some(&staging), &[]);
        if let Err(e) = po4a_res {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(e);
        }
        // fall back to the English master only where po4a produced nothing
        for f in &files {
            let name = f.file_name().ok_or("bad filename")?.to_string_lossy();
            let target = abs_out.join(&*name);
            if !target.exists() {
                std::fs::copy(f, &target).map_err(|e| e.to_string())?;
            }
        }

        let mut toc = Vec::new();
        for f in &files {
            let stem = f.file_stem().ok_or("bad stem")?.to_string_lossy();
            let adoc_path = abs_out.join(format!("{stem}.adoc"));
            let html_path = abs_out.join(format!("{stem}.html"));
            run_cmd(
                "asciidoctor",
                &[
                    "-a", "icons=font",
                    "-o", &html_path.to_string_lossy(),
                    &adoc_path.to_string_lossy(),
                ],
                Some(&staging),
                &[],
            )?;
            let title = chapter_title(&adoc_path).unwrap_or_else(|| stem.to_string());
            toc.push((format!("{stem}.html"), title));
        }
        let shell_res = write_site_shell(&abs_out, &toc, lang, src);
        let _ = std::fs::remove_dir_all(&staging);
        shell_res
    }

    fn speech_block(&self, msgid: &str) -> SpeechBlock {
        let t = msgid.trim_start();
        if t.starts_with("----") || t.starts_with("[source,") || t.starts_with("....") {
            SpeechBlock::Code
        } else if t.starts_with("|===") {
            SpeechBlock::AnnounceTable
        } else if t.is_empty() {
            SpeechBlock::Skip
        } else {
            SpeechBlock::Prose
        }
    }

    fn speak(&self, text: &str) -> String {
        to_speech(text)
    }

    fn strip_non_prose(&self, text: &str) -> String {
        let re = Regex::new(
            r"\(\(\([^)]*\)\)\)|https?://\S+|<<[^>]+>>|`[^`]*`|image::[^\[]*\[[^\]]*\]|\{\w+\}|<[^>]+>",
        )
        .unwrap();
        re.replace_all(text, " ").to_string()
    }

    fn protected_tokens(&self, text: &str) -> Vec<String> {
        let re = Regex::new(r"`[^`]+`|\{\w+\}|%[sd]|https?://[^\s()\[\]]+|<<[^>]+>>").unwrap();
        re.find_iter(text).map(|m| m.as_str().to_string()).collect()
    }

    fn build_chapters(
        &self,
        src: &Path,
        catalog: &Catalog,
        code_mode: CodeMode,
        chapter_filter: Option<&str>,
    ) -> Vec<Chapter> {
        let files = match find_adoc(src) {
            Ok(f) => f,
            Err(_) => return Vec::new(),
        };
        let mut prose: std::collections::HashMap<String, Vec<(usize, &crate::po::Entry)>> =
            std::collections::HashMap::new();
        for e in &catalog.entries {
            if let Some((slug, line)) = chapter_ref(&e.comments, &["book.adoc"]) {
                if chapter_filter.map(|f| f != slug).unwrap_or(false) {
                    continue;
                }
                prose.entry(slug).or_default().push((line, e));
            }
        }

        let mut chapters = Vec::new();
        for file in &files {
            let slug = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            if chapter_filter.map(|f| f != slug).unwrap_or(false) {
                continue;
            }
            let Ok(content) = std::fs::read_to_string(file) else { continue };
            let code_blocks = scan_code_blocks(&content);
            let mut entries = prose.remove(&slug).unwrap_or_default();
            entries.sort_by_key(|(line, _)| *line);

            let mut ch = Chapter { slug, title: String::new(), items: Vec::new() };
            let mut pi = 0;
            for (line, code) in code_blocks {
                while pi < entries.len() && entries[pi].0 < line {
                    push_prose(&mut ch, entries[pi].1, self);
                    pi += 1;
                }
                match code_mode {
                    CodeMode::Skip => {}
                    CodeMode::Announce => ch.items.push(Item::Speak(SpeechItem {
                        text: "There is a code listing here, see the book.".into(),
                        pause_ms: 500,
                        narrated: false,
                    })),
                    CodeMode::Narrate => ch.items.push(Item::PendingCode {
                        code,
                        announce: "There is a code listing here, see the book.".into(),
                    }),
                }
            }
            while pi < entries.len() {
                push_prose(&mut ch, entries[pi].1, self);
                pi += 1;
            }
            if !ch.items.is_empty() {
                chapters.push(ch);
            }
        }
        chapters
    }
}

fn entry_type(e: &crate::po::Entry) -> String {
    e.comments
        .iter()
        .filter_map(|c| c.strip_prefix("#. type: "))
        .collect::<Vec<_>>()
        .join(", ")
}

fn clean_header(h: &str) -> String {
    let mut out = String::new();
    for line in h.lines() {
        if line.trim() == "#, fuzzy" {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.push('\n');
    out
}

fn find_pot(po_dir: &Path) -> Result<std::path::PathBuf, String> {
    let direct = po_dir.join("messages.pot");
    if direct.exists() {
        return Ok(direct);
    }
    let mut pots = Vec::new();
    for e in std::fs::read_dir(po_dir).map_err(|e| e.to_string())? {
        let p = e.map_err(|e| e.to_string())?.path();
        if p.extension().and_then(|s| s.to_str()) == Some("pot") {
            pots.push(p);
        }
    }
    pots.sort();
    pots.into_iter().next().ok_or_else(|| format!("no .pot file in {}", po_dir.display()))
}

fn push_prose(ch: &mut Chapter, e: &crate::po::Entry, fmt: &Asciidoc) {
    let source = if e.msgstr.trim().is_empty() { &e.msgid } else { &e.msgstr };
    let text = fmt.speak(source);
    if text.is_empty() {
        return;
    }
    let is_first = ch.items.is_empty();
    if is_first {
        ch.title = text.clone();
    }
    ch.items.push(Item::Speak(SpeechItem {
        text,
        pause_ms: if is_first { 900 } else { 500 },
        narrated: false,
    }));
}

/// Find literal/source blocks (`----`, `....`) and return (1-based start line, code).
pub fn scan_code_blocks(content: &str) -> Vec<(usize, String)> {
    let mut blocks = Vec::new();
    let mut in_block: Option<(usize, &str, String)> = None;
    for (idx, line) in content.lines().enumerate() {
        let ln = idx + 1;
        let trimmed = line.trim_end();
        if let Some((start, fence, mut buf)) = in_block.take() {
            if trimmed == fence {
                blocks.push((start, buf.trim_end_matches('\n').to_string()));
            } else {
                buf.push_str(line);
                buf.push('\n');
                in_block = Some((start, fence, buf));
            }
            continue;
        }
        if trimmed == "----" || trimmed == "...." {
            in_block = Some((ln, if trimmed == "----" { "----" } else { "...." }, String::new()));
        }
    }
    blocks
}

/// AsciiDoc -> speakable prose. Deterministic, no LLM.
pub fn to_speech(adoc: &str) -> String {
    let mut s = adoc.to_string();
    let index = Regex::new(r"\(\(\([^)]*\)\)\)").unwrap();
    s = index.replace_all(&s, "").to_string();
    // cross-references <<id>> or <<id,text>>
    let xref = Regex::new(r"<<[^>,]+,\s*([^>]+)>>|<<[^>]+>>").unwrap();
    s = xref.replace_all(&s, "$1").to_string();
    // urls with macro text: https://x.io[anchor]
    let link = Regex::new(r"https?://[^\s\[]+\[([^\]]*)\]").unwrap();
    s = link.replace_all(&s, "$1").to_string();
    let bare_url = Regex::new(r"https?://\S+").unwrap();
    s = bare_url.replace_all(&s, "").to_string();
    let inline_code = Regex::new(r"`([^`]+)`|\+([^+]+)\+").unwrap();
    s = inline_code.replace_all(&s, |c: &regex::Captures| {
        c.get(1).or_else(|| c.get(2)).map(|m| m.as_str().to_string()).unwrap_or_default()
    }).to_string();
    let em = Regex::new(r"(\*\*|\*|__|_)").unwrap();
    s = em.replace_all(&s, "").to_string();
    let heading = Regex::new(r"(?m)^=+\s+").unwrap();
    s = heading.replace_all(&s, "").to_string();
    let list = Regex::new(r"(?m)^(?:\*+|-|\.+)\s+").unwrap();
    s = list.replace_all(&s, "").to_string();
    let admon = Regex::new(r"(?m)^(?:NOTE|TIP|WARNING|IMPORTANT|CAUTION):\s*").unwrap();
    s = admon.replace_all(&s, "").to_string();
    let img = Regex::new(r"image::[^\[]*\[([^\]]*)\]").unwrap();
    s = img.replace_all(&s, "$1").to_string();
    let nl = Regex::new(r"\n{3,}").unwrap();
    nl.replace_all(&s, "\n\n").trim().to_string()
}

fn chapter_title(adoc_path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(adoc_path).ok()?;
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("== ") {
            return Some(clean_inline_adoc(rest).chars().take(80).collect());
        }
    }
    None
}

fn clean_inline_adoc(s: &str) -> String {
    let role = Regex::new(r"\[[^\]]*\]#([^#]+)#").unwrap();
    let s = role.replace_all(s, "$1");
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c != '*' && c != '_' && c != '`' {
            out.push(c);
        }
    }
    out.trim_matches('"').trim().to_string()
}

fn book_title(src: &Path) -> String {
    std::fs::read_to_string(src.join("book.adoc"))
        .ok()
        .and_then(|t| {
            t.lines()
                .map(str::trim)
                .find_map(|l| l.strip_prefix("= ").map(clean_inline_adoc))
        })
        .unwrap_or_else(|| "Book".into())
}

fn write_site_shell(out: &Path, toc: &[(String, String)], lang: &str, src: &Path) -> Result<(), String> {
    let title = book_title(src);
    let (prev_lbl, toc_lbl, next_lbl) = match lang {
        "ru" => ("← Назад", "Содержание", "Вперёд →"),
        _ => ("← Prev", "Contents", "Next →"),
    };
    let mut nav = format!("<nav><strong>{}</strong><ol>\n", html_escape(&title));
    for (href, chapter) in toc {
        nav.push_str(&format!("<li><a href=\"{href}\">{}</a></li>\n", html_escape(chapter)));
    }
    nav.push_str("</ol></nav>\n");
    let index = format!(
        "<!DOCTYPE html><html lang=\"{lang}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{}</title><style>{}</style></head><body>{}</body></html>",
        html_escape(&title), SITE_CSS, nav
    );
    std::fs::write(out.join("index.html"), index).map_err(|e| e.to_string())?;

    let lang_attr = format!("<html lang=\"{lang}\">");
    for (idx, (href, _)) in toc.iter().enumerate() {
        let path = out.join(href);
        let raw = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let prev = idx.checked_sub(1).map(|i| format!("<a href=\"{}\">{prev_lbl}</a>", toc[i].0)).unwrap_or_default();
        let next = toc.get(idx + 1).map(|(h, _)| format!("<a href=\"{h}\">{next_lbl}</a>")).unwrap_or_default();
        let pager = format!("<div class=\"pager\">{prev} · <a href=\"index.html\">{toc_lbl}</a> · {next}</div>");
        let page = if let Some(pos) = raw.find("<body>") {
            format!("{}<body>\n{}{}<main class=\"book\">{}</main>\n</body>{}",
                &raw[..pos], &raw[pos..pos + 6], pager, &raw[pos + 6..raw.rfind("</body>").unwrap_or(raw.len())], pager)
        } else {
            raw
        };
        let page = page.replacen("<html lang=\"en\">", &lang_attr, 1);
        std::fs::write(&path, page).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

const SITE_CSS: &str = r#"
body { font-family: -apple-system, "Segoe UI", Roboto, sans-serif; max-width: 760px; margin: 0 auto; padding: 1.5rem; line-height: 1.65; color: #1f2328; }
nav ol { padding-left: 1.5rem; }
.book { padding: 1rem 0; }
.pager { display: flex; justify-content: center; gap: .5rem; margin: 1rem 0; color: #59636e; }
a { color: #0969da; text-decoration: none; }
a:hover { text-decoration: underline; }
pre { background: #f6f8fa; padding: 1rem; overflow-x: auto; border-radius: 6px; }
@media (prefers-color-scheme: dark) {
  body { background: #0d1117; color: #e6edf3; }
  a { color: #4493f8; }
  pre { background: #161b22; }
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asciidoc_speech_cleans_markup() {
        let s = to_speech("== Private Keys\n\nThe key (_k_) uses `secp256k1` and *elliptic curves*. See <<pubkey-derivation>> and https://example.com[the site].");
        assert!(s.contains("Private Keys"));
        assert!(s.contains("(k)"));
        assert!(s.contains("secp256k1"));
        assert!(s.contains("elliptic curves"));
        assert!(s.contains("the site"));
        assert!(!s.contains("<<"));
        assert!(!s.contains("https://"));
        assert!(!s.contains('*'));
    }

    #[test]
    fn scans_source_blocks_with_line_numbers() {
        let src = "== Title\n\n[source,c]\n----\nint main() {\n  return 0;\n}\n----\n\nText.";
        let blocks = scan_code_blocks(src);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].0, 4);
        assert!(blocks[0].1.contains("int main()"));
    }

    #[test]
    fn protected_tokens_keep_crossrefs() {
        let toks = Asciidoc.protected_tokens("See <<ch04_keys_addresses>> and `WIF` at https://x.io[site]");
        assert!(toks.contains(&"<<ch04_keys_addresses>>".to_string()));
        assert!(toks.contains(&"`WIF`".to_string()));
        assert!(toks.contains(&"https://x.io".to_string()));
    }

    #[test]
    fn timeline_interleaves_pot_prose_and_source_code() {
        let dir = std::env::temp_dir().join(format!("bb-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("ch01_test.adoc"),
            "== Привет\n\nПервый абзац.\n\n[source,c]\n----\nint x = 1;\n----\n\nВторой абзац.\n",
        )
        .unwrap();
        let cat = crate::po::parse(
            "#: ch01_test.adoc:1\nmsgid \"== Hello\"\nmsgstr \"== Привет\"\n\n\
             #: ch01_test.adoc:3\nmsgid \"First paragraph.\"\nmsgstr \"Первый абзац.\"\n\n\
             #: ch01_test.adoc:10\nmsgid \"Second paragraph.\"\nmsgstr \"\"\n",
        )
        .unwrap();
        let chapters = Asciidoc.build_chapters(&dir, &cat, CodeMode::Narrate, Some("ch01_test"));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters[0].title, "Привет");
        assert_eq!(chapters[0].items.len(), 4);
        assert!(matches!(chapters[0].items[2], Item::PendingCode { .. }));
    }
}
