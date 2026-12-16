use super::mdbook::{absolutize, Mdbook};
use super::{BookFormat, SpeechBlock};
use regex::Regex;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub struct MultilangMd;

#[derive(Clone, Debug)]
pub struct ChapterSpec {
    pub slug: String,
    pub title: String,
    pub source: PathBuf,
    pub media_dir: Option<PathBuf>,
    pub section: String,
}

pub fn is_multilang_md(src: &Path) -> bool {
    let content = src.join("content");
    let Ok(rd) = std::fs::read_dir(&content) else {
        return false;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let slug = entry.file_name().to_string_lossy().into_owned();
        if p.join(format!("{slug}.md")).is_file() || p.join("en").join(format!("{slug}.md")).is_file() {
            return true;
        }
    }
    false
}

impl BookFormat for MultilangMd {
    fn name(&self) -> &'static str {
        "multilang-md"
    }

    fn markup_name(&self) -> &'static str {
        "Markdown with LaTeX math ($...$ and $$...$$)"
    }

    fn extract(&self, src: &Path, out_pot: &Path) -> Result<(), String> {
        let po_dir = out_pot.parent().unwrap_or_else(|| Path::new("po"));
        let (staging, _, _, descriptions) = prepare_staging(src, "en", po_dir)?;
        let res = Mdbook.extract(&staging, out_pot);
        let _ = std::fs::remove_dir_all(&staging);
        res?;
        if !descriptions.is_empty() {
            let text = std::fs::read_to_string(out_pot).map_err(|e| e.to_string())?;
            let mut cat = crate::po::parse(&text)?;
            for (slug, (raw_msgid, _)) in &descriptions {
                if !cat.entries.iter().any(|e| &e.msgid == raw_msgid) {
                    cat.entries.push(crate::po::Entry {
                        comments: vec![format!("#: src/{slug}.md")],
                        msgid: raw_msgid.clone(),
                        msgstr: String::new(),
                    });
                }
            }
            std::fs::write(out_pot, crate::po::save(&cat)).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn render(&self, src: &Path, po_dir: &Path, lang: &str, out: &Path) -> Result<(), String> {
        let po_file = po_dir.join(format!("{lang}.po"));
        if !po_file.exists() {
            return Err(format!("missing catalog {}", po_file.display()));
        }
        let (staging, chapters, spans, descriptions) = prepare_staging(src, lang, po_dir)?;
        let mut res = Mdbook.render(&staging, po_dir, lang, out);
        if res.is_ok() {
            let mut title_aliases = std::collections::HashMap::new();
            let mut meta_descriptions = std::collections::HashMap::new();
            if let Ok(cat) = crate::po::parse(&std::fs::read_to_string(&po_file).map_err(|e| e.to_string())?) {
                for ch in &chapters {
                    title_aliases.insert(ch.title.clone(), ch.slug.clone());
                    if let Some(entry) = cat.entries.iter().find(|e| e.msgid == ch.title && !e.msgstr.trim().is_empty()) {
                        title_aliases.insert(entry.msgstr.clone(), ch.slug.clone());
                    }
                }
                for (slug, (raw_msgid, fallback)) in &descriptions {
                    let translated = cat
                        .entries
                        .iter()
                        .find(|e| &e.msgid == raw_msgid && !e.msgstr.trim().is_empty() && &e.msgstr != raw_msgid)
                        .map(|e| e.msgstr.clone())
                        .unwrap_or_else(|| fallback.clone());
                    meta_descriptions.insert(slug.clone(), translated);
                }
            }
            res = restore_math_html(out, &spans, &title_aliases, &meta_descriptions);
        }
        let _ = std::fs::remove_dir_all(&staging);
        res
    }

    fn speech_block(&self, msgid: &str) -> SpeechBlock {
        let t = msgid.trim();
        if (t.len() > 4 && t.starts_with("$$") && t.ends_with("$$"))
            || Regex::new(r"^BOOKBABELMATH\d+BOOKBABEL$").unwrap().is_match(t)
        {
            SpeechBlock::AnnounceFormula
        } else {
            Mdbook.speech_block(msgid)
        }
    }

    fn speak(&self, text: &str) -> String {
        let display = Regex::new(r"(?s)\$\$.*?\$\$").unwrap();
        let s = display.replace_all(text, " ");
        let s = strip_inline_math(&s);
        let s = Regex::new(r"BOOKBABELMATH\d+BOOKBABEL").unwrap().replace_all(&s, " ");
        Mdbook.speak(&s)
    }

    fn strip_non_prose(&self, text: &str) -> String {
        let display = Regex::new(r"(?s)\$\$.*?\$\$").unwrap();
        let s = display.replace_all(text, " ");
        let s = strip_inline_math(&s);
        let s = Regex::new(r"BOOKBABELMATH\d+BOOKBABEL").unwrap().replace_all(&s, " ");
        Mdbook.strip_non_prose(&s)
    }

    fn protected_tokens(&self, text: &str) -> Vec<String> {
        let mut toks = Mdbook.protected_tokens(text);
        let display = Regex::new(r"(?s)\$\$.*?\$\$").unwrap();
        toks.extend(display.find_iter(text).map(|m| m.as_str().to_string()));
        for (start, end) in inline_math_matches(text) {
            toks.push(text[start..end].to_string());
        }
        toks.extend(
            Regex::new(r"BOOKBABELMATH\d+BOOKBABEL")
                .unwrap()
                .find_iter(text)
                .map(|m| m.as_str().to_string()),
        );
        toks
    }

    fn translator_notes(&self) -> &'static str {
        "Preserve every LaTeX formula ($...$ and $$...$$) and every BOOKBABELMATH<number>BOOKBABEL placeholder byte-for-byte. Never translate or alter text inside math blocks or math placeholders."
    }
}

fn inline_math_matches(text: &str) -> Vec<(usize, usize)> {
    let re = Regex::new(r"\$([^\s\d$](?:[^$\n]*[^\s$])?)\$").unwrap();
    re.find_iter(text)
        .filter(|m| {
            !text.as_bytes().get(m.end()).is_some_and(|b| b.is_ascii_digit())
                && !text[..m.start()].ends_with('\\')
        })
        .map(|m| (m.start(), m.end()))
        .collect()
}

fn strip_inline_math(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (start, end) in inline_math_matches(text) {
        out.push_str(&text[last..start]);
        out.push(' ');
        last = end;
    }
    out.push_str(&text[last..]);
    let spaces = Regex::new(r"[ \t]{2,}").unwrap();
    spaces.replace_all(&out, " ").into_owned()
}

const KATEX_HEAD: &str = r#"<link rel="stylesheet" href="https://cdn.jsdelivr.net/npm/katex@0.16.22/dist/katex.min.css">
<link rel="preload" href="https://cdn.jsdelivr.net/npm/katex@0.16.22/dist/fonts/KaTeX_Main-Regular.woff2" as="font" type="font/woff2" crossorigin>
<link rel="preload" href="https://cdn.jsdelivr.net/npm/katex@0.16.22/dist/fonts/KaTeX_Math-Italic.woff2" as="font" type="font/woff2" crossorigin>
<link rel="preload" href="https://cdn.jsdelivr.net/npm/katex@0.16.22/dist/fonts/KaTeX_Main-Bold.woff2" as="font" type="font/woff2" crossorigin>
<style>
span.math:not(.katex-rendered) { visibility: hidden; }
.katex-display { margin: 0.8em 0; overflow-x: auto; overflow-y: hidden; }
</style>
"#;

const KATEX_TAIL: &str = r#"<script src="https://cdn.jsdelivr.net/npm/katex@0.16.22/dist/katex.min.js"></script>
<script>
(function () {
  document.querySelectorAll('span.math').forEach(function (el) {
    var raw = el.textContent;
    var display = raw.slice(0, 2) === '\\[';
    var tex = raw.slice(2, -2);
    katex.render(tex, el, { displayMode: display, throwOnError: false, strict: false });
    el.classList.add('katex-rendered');
  });
})();
</script>
"#;

#[derive(Clone, Debug)]
pub struct MathSpan {
    pub tex: String,
    pub is_display: bool,
}

fn math_token(idx: usize) -> String {
    format!("BOOKBABELMATH{idx}BOOKBABEL")
}

fn is_escaped(bytes: &[u8], pos: usize) -> bool {
    let mut count = 0;
    let mut i = pos;
    while i > 0 && bytes[i - 1] == b'\\' {
        count += 1;
        i -= 1;
    }
    count % 2 == 1
}

fn blockquote_prefix(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    while i < bytes.len() && bytes[i] == b'>' {
        i += 1;
        if i < bytes.len() && bytes[i] == b' ' {
            i += 1;
        }
        while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
            i += 1;
        }
    }
    &line[..i]
}

fn bq_space(prefix: &str) -> &'static str {
    if prefix.ends_with('>') { " " } else { "" }
}

fn fence_marker(line: &str) -> Option<&'static str> {
    let t = line.trim_start();
    if t.starts_with("```") {
        Some("```")
    } else if t.starts_with("~~~") {
        Some("~~~")
    } else {
        None
    }
}

/// Replace every `$...$` and `$$...$$` span (outside code blocks/spans) with an
/// alphanumeric placeholder so neither mdBook's CommonMark parser nor
/// mdbook-gettext can split formulas or eat backslashes and underscores.
pub fn mask_math(md: &str) -> (String, Vec<MathSpan>) {
    let mut spans = Vec::new();
    let mut out = String::with_capacity(md.len());
    let lines: Vec<&str> = md.split('\n').collect();
    let mut fence: Option<&'static str> = None;
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        if let Some(marker) = fence {
            out.push_str(line);
            if line.trim_start().starts_with(marker) {
                fence = None;
            }
            if i + 1 < lines.len() {
                out.push('\n');
            }
            i += 1;
            continue;
        }
        if let Some(marker) = fence_marker(line) {
            fence = Some(marker);
            out.push_str(line);
            if i + 1 < lines.len() {
                out.push('\n');
            }
            i += 1;
            continue;
        }

        let prefix = blockquote_prefix(line);
        let rest = &line[prefix.len()..];
        let rest_trim = rest.trim_start();
        let indent = &rest[..rest.len() - rest_trim.len()];
        if let Some(after_open) = rest_trim.strip_prefix("$$") {
            let trimmed_end = after_open.trim_end();
            if let Some(single) = trimmed_end.strip_suffix("$$") {
                if !single.trim().is_empty() {
                    let token = math_token(spans.len());
                    spans.push(MathSpan { tex: single.to_string(), is_display: true });
                    out.push_str(&format!("{prefix}{}{indent}{token}", bq_space(prefix)));
                    if i + 1 < lines.len() {
                        out.push('\n');
                    }
                    i += 1;
                    continue;
                }
            }

            let mut tex = String::from(after_open);
            let mut suffix = String::new();
            let mut closed = false;
            let mut j = i + 1;
            while j < lines.len() {
                let l = lines[j];
                let close_prefix = blockquote_prefix(l);
                let close_rest = &l[close_prefix.len()..];
                let trimmed_start = close_rest.trim_start();
                if let Some(after_close) = trimmed_start.strip_prefix("$$") {
                    if !tex.trim().is_empty() {
                        suffix = after_close.to_string();
                        closed = true;
                        break;
                    }
                }
                let t = close_rest.trim_end();
                if let Some(head) = t.strip_suffix("$$") {
                    if !head.trim().is_empty() {
                        tex.push('\n');
                        tex.push_str(head);
                    }
                    suffix = close_rest[head.len() + 2..].to_string();
                    closed = true;
                    break;
                }
                tex.push('\n');
                tex.push_str(&l[close_prefix.len()..]);
                j += 1;
            }
            if closed {
                let token = math_token(spans.len());
                spans.push(MathSpan {
                    tex: tex.trim_matches('\n').to_string(),
                    is_display: true,
                });
                let masked_suffix = mask_inline_line(&[suffix.as_str()], 0, &mut spans).0;
                out.push_str(&format!("{prefix}{}{indent}{token}{masked_suffix}", bq_space(prefix)));
                if j + 1 < lines.len() {
                    out.push('\n');
                }
                i = j + 1;
                continue;
            }
        }

        let (masked, next_i) = mask_inline_line(&lines, i, &mut spans);
        out.push_str(&masked);
        if next_i + 1 < lines.len() {
            out.push('\n');
        }
        i = next_i + 1;
    }

    (out, spans)
}

fn find_dollar(bytes: &[u8], from: usize) -> Option<usize> {
    let mut scan = from;
    while scan < bytes.len() {
        if bytes[scan] == b'$' && !is_escaped(bytes, scan) {
            if !bytes.get(scan + 1).is_some_and(|b| b.is_ascii_digit()) {
                return Some(scan);
            }
        }
        scan += 1;
    }
    None
}

fn mask_inline_line(lines: &[&str], idx: usize, spans: &mut Vec<MathSpan>) -> (String, usize) {
    let line = lines[idx];
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let ticks = i - start;
            let mut scan = i;
            let mut close_end = None;
            while scan < bytes.len() {
                if bytes[scan] == b'`' {
                    let cs = scan;
                    while scan < bytes.len() && bytes[scan] == b'`' {
                        scan += 1;
                    }
                    if scan - cs == ticks {
                        close_end = Some(scan);
                        break;
                    }
                } else {
                    scan += 1;
                }
            }
            let end = close_end.unwrap_or(bytes.len());
            out.push_str(&line[start..end]);
            i = end;
            continue;
        }
        if bytes[i] == b'$' && !is_escaped(bytes, i) {
            if bytes.get(i + 1) == Some(&b'$') {
                let mut scan = i + 2;
                let mut close = None;
                while scan + 1 < bytes.len() {
                    if bytes[scan] == b'$' && bytes[scan + 1] == b'$' && !is_escaped(bytes, scan) {
                        close = Some(scan);
                        break;
                    }
                    scan += 1;
                }
                if let Some(end) = close {
                    let inner = &line[i + 2..end];
                    if !inner.trim().is_empty() {
                        let token = math_token(spans.len());
                        spans.push(MathSpan { tex: inner.to_string(), is_display: true });
                        out.push_str(&token);
                        i = end + 2;
                        continue;
                    }
                }
            }
            if let Some(end) = find_dollar(bytes, i + 1) {
                let inner = &line[i + 1..end];
                if !inner.trim().is_empty() {
                    let token = math_token(spans.len());
                    spans.push(MathSpan { tex: inner.to_string(), is_display: false });
                    out.push_str(&token);
                    i = end + 1;
                    continue;
                }
            } else {
                let mut tex = String::from(&line[i + 1..]);
                let mut j = idx + 1;
                while j < lines.len() {
                    let next = lines[j];
                    let nt = next.trim_start();
                    if nt.is_empty() || fence_marker(next).is_some() || nt.starts_with("$$") || nt.starts_with('#') {
                        break;
                    }
                    if let Some(end) = find_dollar(next.as_bytes(), 0) {
                        tex.push('\n');
                        tex.push_str(&next[..end]);
                        if !tex.trim().is_empty() {
                            let token = math_token(spans.len());
                            spans.push(MathSpan { tex, is_display: false });
                            out.push_str(&token);
                            let tail = [&next[end + 1..]];
                            let (rest, _) = mask_inline_line(&tail, 0, spans);
                            out.push_str(&rest);
                            return (out, j);
                        }
                        break;
                    }
                    tex.push('\n');
                    tex.push_str(next);
                    j += 1;
                }
            }
        }
        let ch = line[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    (out, idx)
}

fn replace_math_tokens(html: &str, spans: &[MathSpan], token_re: &Regex) -> String {
    token_re
        .replace_all(html, |cap: &regex::Captures| {
            let idx: usize = cap[1].parse().unwrap_or(usize::MAX);
            let Some(span) = spans.get(idx) else { return cap[0].to_string() };
            let escaped = span.tex.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
            if span.is_display {
                format!("<span class=\"math\">\\[{escaped}\\]</span>")
            } else {
                format!("<span class=\"math\">\\({escaped}\\)</span>")
            }
        })
        .into_owned()
}

fn restore_math_html(
    out: &Path,
    spans_by_chapter: &std::collections::HashMap<String, Vec<MathSpan>>,
    title_aliases: &std::collections::HashMap<String, String>,
    meta_descriptions: &std::collections::HashMap<String, String>,
) -> Result<(), String> {
    let rd = std::fs::read_dir(out).map_err(|e| e.to_string())?;
    let token_re = Regex::new(r"BOOKBABELMATH(\d+)BOOKBABEL").unwrap();
    let page_break = r#"<div style="break-before: page; page-break-before: always;"></div>"#;
    let h1_re = Regex::new(r"(?s)<h1[^>]*>(.*?)</h1>").unwrap();
    let meta_re = Regex::new(r#"<meta\s+name="description"[^>]*>"#).unwrap();

    for entry in rd {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.extension().and_then(|s| s.to_str()) != Some("html") {
            continue;
        }
        let mut html = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if let Some(spans) = spans_by_chapter.get(stem) {
            html = replace_math_tokens(&html, spans, &token_re);
        } else if stem == "print" && html.contains(page_break) {
            let parts: Vec<&str> = html.split(page_break).collect();
            let mut rebuilt = String::with_capacity(html.len());
            for (i, part) in parts.iter().enumerate() {
                if i > 0 {
                    rebuilt.push_str(page_break);
                }
                let matched = h1_re
                    .captures(part)
                    .map(|c| strip_tags(&c[1]))
                    .and_then(|title| title_aliases.get(&title))
                    .and_then(|slug| spans_by_chapter.get(slug));
                match matched {
                    Some(spans) => rebuilt.push_str(&replace_math_tokens(part, spans, &token_re)),
                    None => rebuilt.push_str(part),
                }
            }
            html = rebuilt;
        }
        if !html.contains("katex.min.js") {
            let legacy_re = Regex::new(
                r#"(?s)\s*(?:<!-- MathJax -->)?\s*<script[^>]*cdnjs\.cloudflare\.com/ajax/libs/mathjax/2[^>]*></script>|<script>window\.MathJax\s*=\s*\{.*?</script>\s*<style>\s*mjx-container[^<]*</style>\s*<script id="MathJax-script"[^>]*></script>"#,
            )
            .unwrap();
            html = legacy_re.replace_all(&html, "").into_owned();
            if let Some(pos) = html.find("</head>") {
                let mut updated = String::with_capacity(html.len() + KATEX_HEAD.len() + KATEX_TAIL.len());
                updated.push_str(&html[..pos]);
                updated.push_str(KATEX_HEAD);
                updated.push_str(&html[pos..]);
                html = updated;
            }
            if let Some(pos) = html.rfind("</body>") {
                let mut updated = String::with_capacity(html.len() + KATEX_TAIL.len());
                updated.push_str(&html[..pos]);
                updated.push_str(KATEX_TAIL);
                updated.push_str(&html[pos..]);
                html = updated;
            }
        }
        if let Some(desc) = meta_descriptions.get(stem) {
            html = meta_re.replace(&html, "").into_owned();
            let escaped = desc
                .replace('&', "&amp;")
                .replace('"', "&quot;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            let tag = format!("<meta name=\"description\" content=\"{escaped}\">");
            if let Some(pos) = html.find("</head>") {
                html.insert_str(pos, &tag);
            }
        }
        std::fs::write(&path, html).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn strip_tags(s: &str) -> String {
    Regex::new(r"<[^>]+>").unwrap().replace_all(s, "").trim().to_string()
}

pub fn discover(src: &Path, lang: &str) -> Result<Vec<ChapterSpec>, String> {
    let content_dir = src.join("content");
    let rd = std::fs::read_dir(&content_dir)
        .map_err(|e| format!("cannot read {}: {e}", content_dir.display()))?;
    let mut chapters = Vec::new();
    for entry in rd {
        let entry = entry.map_err(|e| e.to_string())?;
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let slug = entry.file_name().to_string_lossy().into_owned();
        let candidates = [
            dir.join(lang).join(format!("{slug}.md")),
            dir.join("en").join(format!("{slug}.md")),
            dir.join(format!("{slug}.md")),
        ];
        let Some(source) = candidates.iter().find(|p| p.is_file()).cloned() else {
            continue;
        };
        let raw = std::fs::read_to_string(&source).map_err(|e| e.to_string())?;
        let title = raw
            .lines()
            .find_map(|l| l.trim().strip_prefix("# ").map(clean_heading))
            .unwrap_or_else(|| humanize(&slug));
        let media_dir = [
            source.parent().map(|p| p.join("media")),
            Some(dir.join("media")),
        ]
        .into_iter()
        .flatten()
        .find(|p| p.is_dir());
        chapters.push(ChapterSpec {
            slug,
            title,
            source,
            media_dir,
            section: "Appendix".to_string(),
        });
    }
    if chapters.is_empty() {
        return Err(format!("no Markdown chapters found under {}", content_dir.display()));
    }

    let toc_path = src.join("table-of-contents.md");
    if let Ok(toc) = std::fs::read_to_string(&toc_path) {
        order_by_toc(&toc, &mut chapters);
    } else {
        chapters.sort_by(|a, b| a.title.cmp(&b.title));
    }
    Ok(chapters)
}

type FrontmatterMap = std::collections::HashMap<String, (String, String)>;

fn split_frontmatter(raw: &str) -> (Option<&str>, &str) {
    let after_open = if let Some(r) = raw.strip_prefix("---\r\n") {
        r
    } else if let Some(r) = raw.strip_prefix("---\n") {
        r
    } else {
        return (None, raw);
    };
    for marker in ["\n---\n", "\n---\r\n", "\n...\n", "\n...\r\n"] {
        if let Some(pos) = after_open.find(marker) {
            return (Some(&after_open[..pos]), &after_open[pos + marker.len()..]);
        }
    }
    (None, raw)
}

fn parse_frontmatter_description(fm: &str) -> Option<(String, String)> {
    for line in fm.lines() {
        let l = line.trim();
        if let Some(val) = l.strip_prefix("description:") {
            let v = val.trim();
            if v.is_empty() {
                continue;
            }
            let clean = v
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .or_else(|| v.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                .unwrap_or(v)
                .to_string();
            if !clean.is_empty() {
                return Some((format!("description: {v}"), clean));
            }
        }
    }
    None
}

fn prepare_staging(
    src: &Path,
    lang: &str,
    po_dir: &Path,
) -> Result<
    (
        PathBuf,
        Vec<ChapterSpec>,
        std::collections::HashMap<String, Vec<MathSpan>>,
        FrontmatterMap,
    ),
    String,
> {
    let chapters = discover(src, lang)?;
    let staging = std::env::temp_dir().join(format!("bookbabel-mlmd-{}-{lang}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    let src_dir = staging.join("src");
    std::fs::create_dir_all(&src_dir).map_err(|e| e.to_string())?;

    let abs_po = absolutize(po_dir);
    let title = book_title(src);
    let book_toml = format!(
        "[book]\ntitle = {}\nlanguage = \"en\"\nsrc = \"src\"\n\n\
         [preprocessor.gettext]\nafter = [\"links\"]\npo-dir = {}\n\n\
         [output.html]\nmathjax-support = true\ndefault-theme = \"light\"\npreferred-dark-theme = \"navy\"\n",
        toml_string(&title),
        toml_string(&abs_po.to_string_lossy()),
    );
    std::fs::write(staging.join("book.toml"), book_toml).map_err(|e| e.to_string())?;

    let mut summary = String::from("# Summary\n\n[About this edition](README.md)\n");
    let mut current_section: Option<&str> = None;
    let mut spans_by_chapter = std::collections::HashMap::new();
    let mut descriptions = FrontmatterMap::new();
    for ch in &chapters {
        if current_section != Some(ch.section.as_str()) {
            current_section = Some(&ch.section);
            summary.push_str(&format!("\n# {}\n", ch.section));
        }
        summary.push_str(&format!("- [{}]({}.md)\n", ch.title, ch.slug));
        let raw = std::fs::read_to_string(&ch.source).map_err(|e| e.to_string())?;
        let (frontmatter, body) = split_frontmatter(&raw);
        if let Some((raw_msgid, clean)) = frontmatter.and_then(parse_frontmatter_description) {
            descriptions.insert(ch.slug.clone(), (raw_msgid, clean));
        }
        let media_re = Regex::new(r"\]\((?:\./)?media/").unwrap();
        let rewritten = media_re.replace_all(body, format!("](media/{}/", ch.slug));
        let (masked, spans) = mask_math(&rewritten);
        spans_by_chapter.insert(ch.slug.clone(), spans);
        std::fs::write(src_dir.join(format!("{}.md", ch.slug)), masked)
            .map_err(|e| e.to_string())?;
        if let Some(media) = &ch.media_dir {
            copy_dir(media, &src_dir.join("media").join(&ch.slug))?;
        }
    }
    std::fs::write(src_dir.join("SUMMARY.md"), summary).map_err(|e| e.to_string())?;
    let readme = format!(
        "# {title}\n\nSource: `{}`\n\nUnofficial draft translation for review. All rights to the original text belong to their respective authors.\n",
        src.file_name().map(|s| s.to_string_lossy()).unwrap_or_default()
    );
    std::fs::write(src_dir.join("README.md"), readme).map_err(|e| e.to_string())?;

    Ok((staging, chapters, spans_by_chapter, descriptions))
}

fn order_by_toc(toc: &str, chapters: &mut [ChapterSpec]) {
    let mut sections: Vec<(String, Vec<String>)> = Vec::new();
    let mut current = "Chapters".to_string();
    let entry_re = Regex::new(r"^(?:\d+\.\s+(?:\[.\]\s+)?|Optional Chapter:\s*)(.+?)\s*$").unwrap();
    for line in toc.lines() {
        let l = line.trim();
        if let Some(h) = l.strip_prefix("## ") {
            current = clean_heading(h);
            sections.push((current.clone(), Vec::new()));
        } else if let Some(cap) = entry_re.captures(l) {
            if sections.is_empty() {
                sections.push((current.clone(), Vec::new()));
            }
            sections.last_mut().unwrap().1.push(clean_heading(&cap[1]));
        }
    }

    let prepared: Vec<(HashSet<String>, HashSet<String>)> = chapters
        .iter()
        .map(|ch| (tokens(&ch.title), tokens(&ch.slug.replace('-', " "))))
        .collect();
    let n = chapters.len() as f64;
    let mut df: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (t, s) in &prepared {
        for w in t.union(s) {
            *df.entry(w.clone()).or_default() += 1;
        }
    }
    let idf: std::collections::HashMap<String, f64> = df
        .into_iter()
        .map(|(w, c)| {
            let v = ((n + 1.0) / (c as f64 + 1.0)).ln() + 1.0;
            (w, v)
        })
        .collect();
    let weight = |w: &str| idf.get(w).copied().unwrap_or(1.0);

    let mut assigned: HashSet<usize> = HashSet::new();
    let mut ordered = Vec::new();
    for (section, entries) in sections {
        for entry in entries {
            let best = chapters
                .iter()
                .enumerate()
                .filter(|(i, _)| !assigned.contains(i))
                .map(|(i, _)| (match_score(&entry, &prepared[i].0, &prepared[i].1, &weight), i))
                .max_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((score, idx)) = best {
                if score > 0.0 {
                    assigned.insert(idx);
                    chapters[idx].section = section.clone();
                    ordered.push(chapters[idx].clone());
                }
            }
        }
    }
    let mut rest: Vec<ChapterSpec> = chapters
        .iter()
        .enumerate()
        .filter(|(i, _)| !assigned.contains(i))
        .map(|(_, ch)| ch.clone())
        .collect();
    rest.sort_by(|a, b| a.title.cmp(&b.title));
    ordered.extend(rest);
    chapters.clone_from_slice(&ordered);
}

const TOC_STOPWORDS: &[&str] = &[
    "the", "a", "an", "and", "or", "of", "to", "in", "for", "with", "as", "at", "by", "from",
    "is", "are", "on", "how", "works", "it", "its", "this", "that", "without", "via",
];

fn match_score(
    toc_title: &str,
    title: &HashSet<String>,
    slug: &HashSet<String>,
    weight: &dyn Fn(&str) -> f64,
) -> f64 {
    let toc = tokens(toc_title);
    if toc.is_empty() || slug.is_empty() {
        return 0.0;
    }
    let sum = |set: &HashSet<String>| set.iter().map(|w| weight(w)).sum::<f64>();
    let both: HashSet<_> = title.union(slug).cloned().collect();
    let cov = sum(&toc.intersection(&both).cloned().collect()) / sum(&toc);
    if cov < 0.65 {
        return 0.0;
    }
    let slug_cov = sum(&toc.intersection(slug).cloned().collect()) / sum(&toc);
    let slug_prec = sum(&toc.intersection(slug).cloned().collect()) / sum(slug);
    cov + 0.3 * slug_prec + 1.5 * slug_cov
}

fn tokens(s: &str) -> HashSet<String> {
    let lower = s.to_lowercase();
    let mut set: HashSet<String> = Regex::new(r"[a-z0-9]+")
        .unwrap()
        .find_iter(&lower)
        .map(|m| m.as_str().to_string())
        .filter(|w| !TOC_STOPWORDS.contains(&w.as_str()))
        .map(|w| if w == "one" { "1".to_string() } else { w })
        .collect();
    let mut extra = Vec::new();
    for w in &set {
        match w.as_str() {
            "qap" => extra.extend(["quadratic", "arithmetic", "program"]),
            "r1cs" => extra.extend(["rank", "1", "constraint", "system"]),
            "zk" | "zkp" | "zkps" => extra.extend(["zero", "knowledge", "proof"]),
            "snark" | "snarks" => extra.extend(["succinct", "non", "interactive"]),
            "fft" => extra.extend(["fast", "fourier", "transform"]),
            "ntt" => extra.extend(["number", "theoretic", "transform"]),
            _ => {}
        }
    }
    for e in extra {
        set.insert(e.to_string());
    }
    set
}

fn book_title(src: &Path) -> String {
    std::fs::read_to_string(src.join("README.md"))
        .ok()
        .and_then(|c| {
            c.lines()
                .find_map(|l| l.trim().strip_prefix("# ").map(clean_heading))
        })
        .unwrap_or_else(|| "Book".to_string())
}

fn clean_heading(s: &str) -> String {
    s.trim()
        .trim_end_matches('#')
        .replace("**", "")
        .replace('*', "")
        .replace('`', "")
        .trim()
        .to_string()
}

fn humanize(slug: &str) -> String {
    let s = slug.replace('-', " ");
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => s,
    }
}

fn toml_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(from).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if path.is_file() {
            std::fs::copy(&path, to.join(entry.file_name())).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_multilang_layout() {
        let dir = std::env::temp_dir().join(format!("bb-mlmd-detect-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("content/groth16/en")).unwrap();
        std::fs::write(dir.join("content/groth16/en/groth16.md"), "# Groth16 Explained\n").unwrap();
        assert!(is_multilang_md(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn matches_toc_titles_to_chapters() {
        let dir = std::env::temp_dir().join(format!("bb-mlmd-toc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (slug, h1) in [
            ("arithmetic-circuit", "Arithmetic Circuits for ZK"),
            ("elliptic-curve-qap", "Evaluating a Quadratic Arithmetic Program on a Trusted Setup"),
            ("groth16", "Groth16 Explained"),
            ("zkvm", "How a ZKVM Works"),
        ] {
            let p = dir.join("content").join(slug).join("en");
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join(format!("{slug}.md")), format!("# {h1}\n\nBody.\n")).unwrap();
        }
        std::fs::write(
            dir.join("table-of-contents.md"),
            "## ZK-SNARKS Part 1 (Groth16)\n1. [x] Arithmetic Circuits\n2. [x] Evaluating a QAP on a Trusted Setup\n3. [x] Groth16 Explained\n",
        )
        .unwrap();
        let chs = discover(&dir, "en").unwrap();
        let slugs: Vec<_> = chs.iter().map(|c| (c.slug.as_str(), c.section.as_str())).collect();
        assert_eq!(
            slugs,
            vec![
                ("arithmetic-circuit", "ZK-SNARKS Part 1 (Groth16)"),
                ("elliptic-curve-qap", "ZK-SNARKS Part 1 (Groth16)"),
                ("groth16", "ZK-SNARKS Part 1 (Groth16)"),
                ("zkvm", "Appendix"),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disambiguates_shared_phrases() {
        let dir = std::env::temp_dir().join(format!("bb-mlmd-disamb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (slug, h1) in [
            ("p-vs-np", "P vs NP Explained Simply, and Why It Matters for ZK Proofs"),
            ("schwartz-zippel-lemma", "The Schwartz-Zippel Lemma and its application to Zero Knowledge Proofs"),
            ("pedersen-commitment", "What are Pedersen Commitments and How They Work"),
            ("pedersen-polynomial-commitment", "Polynomial Commitments Via Pedersen Commitments"),
        ] {
            let p = dir.join("content").join(slug).join("en");
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join(format!("{slug}.md")), format!("# {h1}\n")).unwrap();
        }
        std::fs::write(
            dir.join("table-of-contents.md"),
            "1. [x] P vs NP and its application to Zero Knowledge Proofs\n\
             2. [x] The Schwartz-Zippel Lemma\n\
             3. [x] Pedersen Commitments\n\
             4. [x] Pedersen Polynomial Commitments\n",
        )
        .unwrap();
        let slugs: Vec<_> = discover(&dir, "en").unwrap().into_iter().map(|c| c.slug).collect();
        assert_eq!(
            slugs,
            vec!["p-vs-np", "schwartz-zippel-lemma", "pedersen-commitment", "pedersen-polynomial-commitment"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn masks_multiline_matrices_and_adjacent_inline_math() {
        let md = "Before $[x]_1$ and $a$$b$:\n\n$$\n\\left[ \\begin{array}{cc}\n1 & 2 \\\\\n= 3 & 4\n\\end{array} \\right]\n$$\n\nAfter `code $a_b$`.";
        let (masked, spans) = mask_math(md);
        assert_eq!(spans.len(), 4);
        assert!(!masked.contains("\\begin"));
        assert_eq!(masked.matches('$').count(), 2);
        assert!(masked.contains("`code $a_b$`"));
        assert!(spans[3].tex.contains("\\\\\n= 3"));
    }

    #[test]
    fn closes_display_math_at_line_start_with_trailing_prose() {
        let md = "  - Solutions:\n    $$\\{(0,1),\\,(0,2)\\},\n    $$ for a total of $4$ solutions, matching $p+1=4$.";
        let (masked, spans) = mask_math(md);
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0].tex, "\\{(0,1),\\,(0,2)\\},");
        assert!(spans[0].is_display);
        assert_eq!(spans[1].tex, "4");
        assert_eq!(spans[2].tex, "p+1=4");
        assert_eq!(
            masked,
            "  - Solutions:\n    BOOKBABELMATH0BOOKBABEL for a total of BOOKBABELMATH1BOOKBABEL solutions, matching BOOKBABELMATH2BOOKBABEL."
        );
    }

    #[test]
    fn masks_blockquoted_display_math() {
        let md = ">$$  \\langle4\\rangle = \\{4, 16\\}\n>$$";
        let (masked, spans) = mask_math(md);
        assert_eq!(masked.trim(), "> BOOKBABELMATH0BOOKBABEL");
        assert_eq!(spans.len(), 1);
        assert!(spans[0].is_display);
        assert!(spans[0].tex.contains("\\langle4\\rangle"));
    }

    #[test]
    fn protects_latex_and_ignores_currency() {
        let fmt = MultilangMd;
        let text = "Costs $5 and $10 for $\\mathbb{G}_1$ and:\n$$\n\\sum_{i=1}^n a_i\n$$";
        let toks = fmt.protected_tokens(text);
        assert!(toks.contains(&"$\\mathbb{G}_1$".to_string()));
        assert!(toks.contains(&"$$\n\\sum_{i=1}^n a_i\n$$".to_string()));
        assert!(!toks.iter().any(|t| t.contains("$5 and")));
        assert!(crate::translator::validate(&fmt, text, "Стоит $5 и $10 за $\\mathbb{G}_1$ и:\n$$\n\\sum_{i=1}^n a_i\n$$"));
    }

    #[test]
    fn swaps_legacy_mathjax_for_katex() {
        let dir = std::env::temp_dir().join(format!("bb-mlmd-katex-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("demo.html"),
            "<html><head>\n        <!-- MathJax -->\n        <script async src=\"https://cdnjs.cloudflare.com/ajax/libs/mathjax/2.7.1/MathJax.js?config=TeX-AMS-MML_HTMLorMML\"></script>\n</head><body><p>BOOKBABELMATH0BOOKBABEL</p></body></html>",
        )
        .unwrap();
        let mut spans = std::collections::HashMap::new();
        spans.insert(
            "demo".to_string(),
            vec![MathSpan { tex: "x_1".into(), is_display: false }],
        );
        let mut descriptions = std::collections::HashMap::new();
        descriptions.insert("demo".to_string(), "Пример \"описания\"".to_string());
        restore_math_html(&dir, &spans, &std::collections::HashMap::new(), &descriptions).unwrap();
        let html = std::fs::read_to_string(dir.join("demo.html")).unwrap();
        assert!(!html.contains("cdnjs.cloudflare.com"));
        assert!(html.contains("katex.min.css"));
        assert!(html.contains("katex.min.js"));
        assert!(html.contains("<span class=\"math\">\\(x_1\\)</span>"));
        assert!(html.contains("<meta name=\"description\" content=\"Пример &quot;описания&quot;\">"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn strips_yaml_frontmatter_description() {
        let raw = "---\ndescription: \"What are roots of unity?\"\n---\n# Roots of Unity\n\nBody.";
        let (fm, body) = split_frontmatter(raw);
        assert_eq!(body, "# Roots of Unity\n\nBody.");
        let (msgid, clean) = parse_frontmatter_description(fm.unwrap()).unwrap();
        assert_eq!(msgid, "description: \"What are roots of unity?\"");
        assert_eq!(clean, "What are roots of unity?");
    }

    #[test]
    fn speech_skips_math() {
        let fmt = MultilangMd;
        assert_eq!(fmt.speech_block("$$\nx = 1\n$$"), SpeechBlock::AnnounceFormula);
        assert_eq!(fmt.speak("Point $\\mathbb{G}_1$ and $\\tau$ on curve."), "Point and on curve.");
    }
}
