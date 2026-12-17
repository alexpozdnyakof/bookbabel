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
        if let Ok(rd) = std::fs::read_dir(src) {
            for entry in rd.flatten() {
                let p = entry.path();
                let is_adoc = matches!(
                    p.extension().and_then(|s| s.to_str()),
                    Some("adoc" | "asciidoc")
                );
                if is_adoc && !files.contains(&p) {
                    if let Some(name) = p.file_name() {
                        let _ = std::fs::copy(&p, staging.join(name));
                    }
                }
            }
        }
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
                if from.is_dir() && std::fs::symlink_metadata(&to).is_err() {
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
        let include_path = format!("include-path={}", staging.display());
        for f in &files {
            let stem = f.file_stem().ok_or("bad stem")?.to_string_lossy();
            let ext = f.extension().and_then(|s| s.to_str()).unwrap_or("adoc");
            let adoc_path = abs_out.join(format!("{stem}.{ext}"));
            let html_path = abs_out.join(format!("{stem}.html"));
            run_cmd(
                "asciidoctor",
                &[
                    "-a", "icons=font",
                    "-a", "doctype=book",
                    "-a", &include_path,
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
    let pass = Regex::new(r"pass:\[([^\]]*)\]").unwrap();
    let s = pass.replace_all(s, "$1");
    let tags = Regex::new(r"<[^>]+>").unwrap();
    let s = tags.replace_all(&s, "");
    let role = Regex::new(r"\[[^\]]*\]#([^#]+)#").unwrap();
    let s = role.replace_all(&s, "$1");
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
        .or_else(|| {
            std::fs::read_to_string(src.join("README.md")).ok().and_then(|t| {
                t.lines()
                    .map(str::trim)
                    .find_map(|l| l.strip_prefix("# ").map(|s| s.trim().to_string()))
            })
        })
        .unwrap_or_else(|| "Book".into())
}

fn write_site_shell(out: &Path, toc: &[(String, String)], lang: &str, src: &Path) -> Result<(), String> {
    let title = book_title(src);
    let (prev_lbl, toc_lbl, next_lbl, menu_lbl) = match lang {
        "ru" => ("← Назад", "Содержание", "Вперёд →", "Открыть оглавление"),
        _ => ("← Prev", "Contents", "Next →", "Open table of contents"),
    };
    let mut labels = std::collections::HashMap::new();
    let mut anchor_pages = std::collections::HashMap::new();
    let any_id = Regex::new(r#"\bid="([^"]+)""#).unwrap();
    for (href, _) in toc {
        if let Ok(raw) = std::fs::read_to_string(out.join(href)) {
            collect_anchor_labels(&raw, &mut labels);
            for cap in any_id.captures_iter(&raw) {
                anchor_pages.entry(cap[1].to_string()).or_insert_with(|| href.clone());
            }
        }
    }

    let render_page = |active: Option<&str>, body: &str, prev: Option<&(String, String)>, next: Option<&(String, String)>| {
        let mut nav = format!("<aside class=\"sidebar\" id=\"sidebar\"><a class=\"sidebar-title\" href=\"index.html\">{}</a><nav><ol>\n", html_escape(&title));
        for (href, chapter) in toc {
            let current = if Some(href.as_str()) == active { " aria-current=\"page\"" } else { "" };
            nav.push_str(&format!("<li><a href=\"{href}\"{current}>{}</a></li>\n", html_escape(chapter)));
        }
        nav.push_str("</ol></nav></aside>\n");

        let pager = build_pager(prev, next, prev_lbl, toc_lbl, next_lbl);
        let prev_href = prev.map(|p| p.0.as_str()).unwrap_or("");
        let next_href = next.map(|n| n.0.as_str()).unwrap_or("");
        let page_title = active
            .and_then(|a| toc.iter().find(|(h, _)| h == a))
            .map(|(_, ch)| format!("{} — {}", ch, title))
            .unwrap_or_else(|| title.clone());

        format!(
            "<!DOCTYPE html><html lang=\"{lang}\"><head><meta charset=\"utf-8\">\
             <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
             <title>{}</title><style>{SITE_CSS}</style></head><body>\
             <button class=\"menu-btn\" id=\"menu-btn\" aria-label=\"{menu_lbl}\" aria-controls=\"sidebar\" aria-expanded=\"false\">☰</button>\
             <div class=\"overlay\" id=\"overlay\"></div>{nav}\
             <div class=\"content-wrap\"><main class=\"book\">{pager}{body}{pager}</main></div>\
             <script>window.__prev=\"{prev_href}\";window.__next=\"{next_href}\";</script>\
             <script>{SITE_JS}</script></body></html>",
            html_escape(&page_title),
        )
    };

    let index_toc = {
        let mut s = String::from("<div class=\"toc-page\">\n");
        for (href, chapter) in toc {
            s.push_str(&format!("<a class=\"toc-card\" href=\"{href}\">{}</a>\n", html_escape(chapter)));
        }
        s.push_str("</div>");
        s
    };
    let index_html = render_page(None, &index_toc, None, toc.first());
    std::fs::write(out.join("index.html"), index_html).map_err(|e| e.to_string())?;

    for (idx, (href, _)) in toc.iter().enumerate() {
        let path = out.join(href);
        let raw = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let body = extract_adoc_body(&raw);
        let body = fix_xrefs(&body, &labels, &anchor_pages);
        let page = render_page(Some(href), &body, idx.checked_sub(1).map(|i| &toc[i]), toc.get(idx + 1));
        std::fs::write(&path, page).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn build_pager(
    prev: Option<&(String, String)>,
    next: Option<&(String, String)>,
    prev_lbl: &str,
    toc_lbl: &str,
    next_lbl: &str,
) -> String {
    let prev_html = match prev {
        Some((href, title)) => format!(
            "<a class=\"prev\" href=\"{href}\"><span class=\"dir\">{prev_lbl}</span><span class=\"ch\">{}</span></a>",
            html_escape(title)
        ),
        None => "<span class=\"disabled\"></span>".to_string(),
    };
    let next_html = match next {
        Some((href, title)) => format!(
            "<a class=\"next\" href=\"{href}\"><span class=\"dir\">{next_lbl}</span><span class=\"ch\">{}</span></a>",
            html_escape(title)
        ),
        None => "<span class=\"disabled\"></span>".to_string(),
    };
    format!("<div class=\"pager\">{prev_html}<a class=\"toc\" href=\"index.html\">{toc_lbl}</a>{next_html}</div>")
}

fn strip_html(s: &str) -> String {
    let tags = Regex::new(r"(?s)<[^>]+>").unwrap();
    let mut out = tags.replace_all(s, "").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'");
    out = Regex::new(r"\s+").unwrap().replace_all(&out, " ").trim().to_string();
    out
}

pub(crate) fn anchor_labels(html: &str) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    collect_anchor_labels(html, &mut out);
    out
}

fn collect_anchor_labels(html: &str, out: &mut std::collections::HashMap<String, String>) {
    let heading = Regex::new(r#"(?s)<h[1-6][^>]*\bid="([^"]+)"[^>]*>(.*?)</h[1-6]>"#).unwrap();
    for cap in heading.captures_iter(html) {
        let text = strip_html(&cap[2]);
        if !text.is_empty() {
            out.entry(cap[1].to_string()).or_insert(text);
        }
    }
    let table = Regex::new(r#"(?s)<table[^>]*\bid="([^"]+)"[^>]*>.*?<caption[^>]*>(.*?)</caption>"#).unwrap();
    for cap in table.captures_iter(html) {
        let text = strip_html(&cap[2]);
        if !text.is_empty() {
            out.entry(cap[1].to_string()).or_insert(text);
        }
    }
    let block = Regex::new(
        r#"(?s)<div[^>]*\bid="([^"]+)"[^>]*class="[^"]*(?:sidebarblock|exampleblock|imageblock|listingblock)[^"]*"[^>]*>.*?<div class="title">(.*?)</div>"#,
    )
    .unwrap();
    for cap in block.captures_iter(html) {
        let text = strip_html(&cap[2]);
        if !text.is_empty() {
            out.entry(cap[1].to_string()).or_insert(text);
        }
    }
}

fn fix_xrefs(html: &str, labels: &std::collections::HashMap<String, String>, anchor_pages: &std::collections::HashMap<String, String>) -> String {
    let local_ids: std::collections::HashSet<String> = Regex::new(r#"\bid="([^"]+)""#)
        .unwrap()
        .captures_iter(html)
        .map(|c| c[1].to_string())
        .collect();
    let hash_href = Regex::new(r##"href="#([^"]+)""##).unwrap();
    let linked = hash_href.replace_all(html, |cap: &regex::Captures| {
        let id = &cap[1];
        match anchor_pages.get(id) {
            Some(page) if !local_ids.contains(id) => format!("href=\"{page}#{id}\""),
            _ => cap[0].to_string(),
        }
    });
    let xref = Regex::new(r##"(?s)<a([^>]*\bhref="[^"]*#[^"]+"[^>]*)>\[([^\]<]+)\]</a>"##).unwrap();
    xref.replace_all(&linked, |cap: &regex::Captures| {
        let id = &cap[2];
        let label = labels.get(id).filter(|s| !s.is_empty()).cloned().unwrap_or_else(|| id.replace('_', " "));
        format!("<a{}>{}</a>", &cap[1], html_escape(&label))
    }).into_owned()
}

fn extract_adoc_body(raw: &str) -> String {
    if let Some(start_tag) = raw.find("<div id=\"content\">") {
        let start = start_tag + "<div id=\"content\">".len();
        let rest = &raw[start..];
        let end = ["<div id=\"footnotes\">", "<div id=\"footer\">", "</body>"]
            .iter()
            .filter_map(|m| rest.find(m))
            .min()
            .unwrap_or(rest.len());
        let mut inner = rest[..end].trim_end();
        if let Some(pos) = inner.rfind("</div>") {
            if inner[pos + 6..].trim().is_empty() {
                inner = inner[..pos].trim_end();
            }
        }
        if rest[end..].starts_with("<div id=\"footnotes\">") {
            let fn_block = &rest[end..];
            let fn_end = ["<div id=\"footer\">", "</body>"]
                .iter()
                .filter_map(|m| fn_block.find(m))
                .min()
                .unwrap_or(fn_block.len());
            return format!("{inner}\n{}", &fn_block[..fn_end]);
        }
        return inner.to_string();
    }
    let body = Regex::new(r"(?s)<body[^>]*>(.*?)</body>").unwrap();
    body.captures(raw).map(|c| c[1].to_string()).unwrap_or_else(|| raw.to_string())
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

const SITE_CSS: &str = r#"
:root {
  --bg: #ffffff; --fg: #1f2328; --muted: #59636e; --link: #0969da;
  --border: #d1d9e0; --sidebar-bg: #f6f8fa; --code-bg: #f6f8fa; --active-bg: #ddf4ff;
}
@media (prefers-color-scheme: dark) {
  :root {
    --bg: #0d1117; --fg: #e6edf3; --muted: #9198a1; --link: #4493f8;
    --border: #3d444d; --sidebar-bg: #151b23; --code-bg: #151b23; --active-bg: #1f2d3d;
  }
}
* { box-sizing: border-box; }
body { margin: 0; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "Noto Sans", sans-serif; background: var(--bg); color: var(--fg); line-height: 1.65; }
.sidebar { position: fixed; inset: 0 auto 0 0; width: 290px; background: var(--sidebar-bg); border-right: 1px solid var(--border); overflow-y: auto; padding: 1.25rem 0.9rem 2rem; z-index: 20; transition: transform .2s ease; }
.sidebar-title { display: block; font-weight: 700; font-size: 1.05rem; line-height: 1.35; color: var(--fg); text-decoration: none; margin: 0 .5rem 1rem; }
.sidebar ol { list-style: none; margin: 0; padding: 0; }
.sidebar a:not(.sidebar-title) { display: block; padding: .35rem .6rem; border-radius: 6px; color: var(--fg); font-size: .92rem; line-height: 1.4; text-decoration: none; }
.sidebar a:not(.sidebar-title):hover { background: var(--active-bg); }
.sidebar a[aria-current="page"] { background: var(--active-bg); color: var(--link) !important; font-weight: 600; }
.content-wrap { margin-left: 290px; min-height: 100vh; }
.book { max-width: 820px; margin: 0 auto; padding: 1.5rem 2rem 3rem; }
.menu-btn { display: none; position: fixed; top: .75rem; left: .75rem; z-index: 30; border: 1px solid var(--border); background: var(--sidebar-bg); color: var(--fg); border-radius: 6px; width: 2.2rem; height: 2.2rem; font-size: 1.15rem; cursor: pointer; }
.overlay { display: none; position: fixed; inset: 0; background: rgba(0,0,0,.45); z-index: 15; }
.pager { display: grid; grid-template-columns: 1fr auto 1fr; gap: .6rem; align-items: stretch; margin: 0 0 1.5rem; }
.pager a { display: flex; flex-direction: column; justify-content: center; padding: .5rem .75rem; border: 1px solid var(--border); border-radius: 8px; background: var(--sidebar-bg); color: var(--fg); text-decoration: none; line-height: 1.3; min-width: 0; }
.pager a:hover { border-color: var(--link); text-decoration: none; }
.pager a.next { text-align: right; align-items: flex-end; }
.pager a.toc { align-items: center; justify-content: center; white-space: nowrap; font-size: .88rem; }
.pager .dir { font-size: .74rem; color: var(--muted); }
.pager .ch { font-size: .85rem; font-weight: 500; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 100%; }
.pager .disabled { visibility: hidden; }
.book > .pager:last-child { margin: 2rem 0 0; }
.book h1, .book h2, .book h3, .book h4, .book h5 { line-height: 1.3; margin-top: 1.6em; margin-bottom: .6em; }
.book > h2:first-child { margin-top: 0; font-size: 1.9rem; }
.book p, .book li { font-size: 1.02rem; }
.book a { color: var(--link); text-decoration: none; }
.book a:hover { text-decoration: underline; }
.book pre { background: var(--code-bg); border: 1px solid var(--border); padding: 1rem; overflow-x: auto; border-radius: 8px; font-size: .9rem; line-height: 1.5; }
.book code { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; background: var(--code-bg); padding: .12em .35em; border-radius: 4px; font-size: .92em; }
.book pre code { background: none; padding: 0; }
.book img { max-width: 100%; height: auto; }
.book table { border-collapse: collapse; width: 100%; display: block; overflow-x: auto; margin: 1rem 0; }
.book th, .book td { border: 1px solid var(--border); padding: .45rem .65rem; text-align: left; }
.book th { background: var(--sidebar-bg); }
.book .admonitionblock > table { border: 0; background: var(--sidebar-bg); border-left: 4px solid var(--link); }
.book .admonitionblock td.icon, .book .admonitionblock td.content { border: 0; }
.book .sidebarblock, .book .exampleblock { border: 1px solid var(--border); background: var(--sidebar-bg); border-radius: 8px; padding: 1rem 1.25rem; margin: 1.25rem 0; }
.book .title { font-weight: 600; margin-bottom: .4rem; }
.book caption, .book .caption { font-size: .88rem; color: var(--muted); text-align: left; padding: .4rem 0; caption-side: bottom; }
.book .footnote { font-size: .9rem; color: var(--muted); }
.book #footnotes hr { border: 0; border-top: 1px solid var(--border); margin: 2rem 0 1rem; }
.toc-page { display: grid; gap: .5rem; }
.toc-card { display: block; padding: .8rem 1rem; border: 1px solid var(--border); border-radius: 8px; background: var(--sidebar-bg); color: var(--fg); font-weight: 500; text-decoration: none; }
.toc-card:hover { border-color: var(--link); text-decoration: none; }
@media (max-width: 900px) {
  .sidebar { transform: translateX(-100%); padding-top: 3.5rem; }
  body.nav-open .sidebar { transform: translateX(0); }
  body.nav-open .overlay { display: block; }
  .content-wrap { margin-left: 0; }
  .menu-btn { display: inline-flex; align-items: center; justify-content: center; }
  .book { padding: 3.5rem 1.1rem 2rem; }
  .pager .ch { display: none; }
  .pager { grid-template-columns: 1fr auto 1fr; }
}
"#;

const SITE_JS: &str = r#"
(function(){
  var b=document.getElementById('menu-btn'),o=document.getElementById('overlay');
  if(b)b.onclick=function(){var open=document.body.classList.toggle('nav-open');b.setAttribute('aria-expanded',open?'true':'false');};
  if(o)o.onclick=function(){document.body.classList.remove('nav-open');if(b)b.setAttribute('aria-expanded','false');};
  var cur=document.querySelector('.sidebar a[aria-current="page"]');
  if(cur)cur.scrollIntoView({block:'center'});
  document.addEventListener('keydown',function(e){
    if(e.altKey||e.ctrlKey||e.metaKey||e.shiftKey)return;
    var t=e.target;if(t&&(t.tagName==='INPUT'||t.tagName==='TEXTAREA'||t.isContentEditable))return;
    if(e.key==='ArrowLeft'&&window.__prev)location.href=window.__prev;
    if(e.key==='ArrowRight'&&window.__next)location.href=window.__next;
  });
})();
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_content_and_footnotes_from_classed_body() {
        let raw = r#"<html><head><style>body{color:red}</style></head><body class="article">
<div id="header"></div>
<div id="content"><div class="sect1"><div class="sidebarblock"><div class="content">x</div></div><p>Hello</p></div></div>
<div id="footnotes"><div class="footnote">fn</div></div>
<div id="footer"><div id="footer-text">Last updated</div></div>
</body></html>"#;
        let body = extract_adoc_body(raw);
        assert!(body.contains("<p>Hello</p>"));
        assert!(body.contains("<div id=\"footnotes\">"));
        assert!(!body.contains("Last updated"));
        assert!(!body.contains("color:red"));
        assert_eq!(body.matches("<div").count(), body.matches("</div>").count());
    }

    #[test]
    fn resolves_bare_xref_labels_from_headings_and_captions() {
        let raw = r#"<h2 id="mining">Майнинг и консенсус</h2>
<table id="recovery_code_sample"><caption>Примеры кодов восстановления</caption><tr><td>x</td></tr></table>"#;
        let mut labels = std::collections::HashMap::new();
        collect_anchor_labels(raw, &mut labels);
        let mut anchor_pages = std::collections::HashMap::new();
        anchor_pages.insert("mining".to_string(), "ch12_mining.html".to_string());
        let page = r##"<a href="#mining">[mining]</a> · <a href="#recovery_code_sample">[recovery_code_sample]</a> · <a href="#mining">Добыча</a> · <a href="#_footnotedef_1">1</a><div id="_footnotedef_1"></div>"##;
        let fixed = fix_xrefs(page, &labels, &anchor_pages);
        assert!(fixed.contains(r##"<a href="ch12_mining.html#mining">Майнинг и консенсус</a>"##));
        assert!(fixed.contains(r##"<a href="#recovery_code_sample">Примеры кодов восстановления</a>"##));
        assert!(fixed.contains(r##"<a href="ch12_mining.html#mining">Добыча</a>"##));
        assert!(fixed.contains(r##"<a href="#_footnotedef_1">1</a>"##));
    }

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
