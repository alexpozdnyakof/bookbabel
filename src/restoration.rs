use crate::format::chapter_ref;
use crate::po::Catalog;
use regex::Regex;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::path::Path;

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RestorationFile {
    #[serde(default)]
    pub labels: Labels,
    #[serde(default)]
    pub restore: Vec<Restoration>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Labels {
    pub summary: Option<String>,
    pub original_link: Option<String>,
    pub restored_link: Option<String>,
    pub source_label: Option<String>,
    pub original_banner: Option<String>,
    pub back_to_restored: Option<String>,
}

impl Labels {
    fn for_lang(lang: &str) -> Self {
        if lang == "ru" {
            Self {
                summary: Some("обновлено".into()),
                original_link: Some("Читать абзац в оригинальном переводе →".into()),
                restored_link: Some("Читать обновлённый абзац →".into()),
                source_label: Some("Источник".into()),
                original_banner: Some("Вы читаете исходный перевод без реставраций.".into()),
                back_to_restored: Some("Перейти к обновлённой версии →".into()),
            }
        } else {
            Self {
                summary: Some("updated".into()),
                original_link: Some("Read this passage in the original translation →".into()),
                restored_link: Some("Read the updated passage →".into()),
                source_label: Some("Source".into()),
                original_banner: Some("You are reading the original translation without restorations.".into()),
                back_to_restored: Some("Switch to the updated edition →".into()),
            }
        }
    }

    fn merged(self, lang: &str) -> ResolvedLabels {
        let d = Self::for_lang(lang);
        ResolvedLabels {
            summary: self.summary.unwrap_or_else(|| d.summary.unwrap()),
            original_link: self.original_link.unwrap_or_else(|| d.original_link.unwrap()),
            restored_link: self.restored_link.unwrap_or_else(|| d.restored_link.unwrap()),
            source_label: self.source_label.unwrap_or_else(|| d.source_label.unwrap()),
            original_banner: self.original_banner.unwrap_or_else(|| d.original_banner.unwrap()),
            back_to_restored: self.back_to_restored.unwrap_or_else(|| d.back_to_restored.unwrap()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedLabels {
    pub summary: String,
    pub original_link: String,
    pub restored_link: String,
    pub source_label: String,
    pub original_banner: String,
    pub back_to_restored: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Restoration {
    pub id: String,
    pub text: String,
    pub reason: String,
    #[serde(default)]
    pub source_url: Option<String>,
    #[serde(default)]
    pub date: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AppliedRestore {
    pub id: String,
    pub chapter_html: String,
    pub original_text: String,
    pub restored_text: String,
    pub reason: String,
    pub source_url: Option<String>,
    pub date: Option<String>,
}

#[derive(Debug)]
pub struct RestorationSet {
    pub labels: Labels,
    pub items: Vec<Restoration>,
}

impl RestorationSet {
    pub fn load(path: &Path) -> Result<Self, String> {
        let raw = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let file: RestorationFile =
            toml::from_str(&raw).map_err(|e| format!("cannot parse {}: {e}", path.display()))?;
        let mut seen = std::collections::HashSet::new();
        for item in &file.restore {
            if item.id.trim().is_empty() {
                return Err(format!("{}: restoration with empty id", path.display()));
            }
            if !seen.insert(item.id.clone()) {
                return Err(format!("{}: duplicate restoration id {}", path.display(), item.id));
            }
        }
        Ok(Self {
            labels: file.labels,
            items: file.restore,
        })
    }

    pub fn apply(&self, cat: &mut Catalog) -> (Vec<AppliedRestore>, Vec<String>) {
        let mut by_id: HashMap<String, usize> = HashMap::new();
        for (idx, e) in cat.entries.iter().enumerate() {
            if !e.msgid.trim().is_empty() {
                by_id.entry(segment_id(&e.msgid)).or_insert(idx);
            }
        }

        let mut applied = Vec::new();
        let mut warnings = Vec::new();
        for item in &self.items {
            let Some(&idx) = by_id.get(&item.id) else {
                warnings.push(format!(
                    "restoration {}: no matching msgid in catalog (upstream text changed?)",
                    item.id
                ));
                continue;
            };
            let entry = &mut cat.entries[idx];
            let Some((slug, _)) = chapter_ref(&entry.comments, &["SUMMARY.md", "book.adoc"]) else {
                warnings.push(format!(
                    "restoration {}: cannot determine source chapter from comments",
                    item.id
                ));
                continue;
            };
            let original_text = if entry.msgstr.trim().is_empty() {
                entry.msgid.clone()
            } else {
                entry.msgstr.clone()
            };
            if original_text.trim() == item.text.trim() {
                warnings.push(format!(
                    "restoration {}: text is identical to current translation",
                    item.id
                ));
            }
            entry.msgstr = item.text.clone();
            entry.set_fuzzy(false);
            applied.push(AppliedRestore {
                id: item.id.clone(),
                chapter_html: format!("{slug}.html"),
                original_text,
                restored_text: item.text.clone(),
                reason: item.reason.clone(),
                source_url: item.source_url.clone(),
                date: item.date.clone(),
            });
        }
        (applied, warnings)
    }
}

pub fn segment_id(msgid: &str) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    msgid.trim().hash(&mut h);
    format!("{:016x}", h.finish())
}

pub fn relative_href(from_dir: &Path, to_dir: &Path, suffix: &str) -> String {
    let from: Vec<_> = from_dir.components().collect();
    let to: Vec<_> = to_dir.components().collect();
    let common = from.iter().zip(to.iter()).take_while(|(a, b)| a == b).count();
    let ups = from.len().saturating_sub(common);
    let mut parts: Vec<String> = vec!["..".to_string(); ups];
    for comp in &to[common..] {
        parts.push(comp.as_os_str().to_string_lossy().into_owned());
    }
    if parts.is_empty() {
        suffix.trim_start_matches('/').to_string()
    } else {
        format!("{}/{}", parts.join("/"), suffix.trim_start_matches('/'))
    }
}

fn normalize_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        if c == '&' {
            let entities = [
                ("&amp;", '&'),
                ("&lt;", '<'),
                ("&gt;", '>'),
                ("&quot;", '"'),
                ("&#39;", '\''),
                ("&#x27;", '\''),
            ];
            if let Some((ent, decoded)) = entities.iter().find(|(ent, _)| rest.starts_with(ent)) {
                out.push(*decoded);
                rest = &rest[ent.len()..];
                continue;
            }
        }
        out.push(if c == '\u{00a0}' { ' ' } else { c });
        rest = &rest[c.len_utf8()..];
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn inline_to_plain(text: &str, labels: &HashMap<String, String>) -> String {
    let mut s = text.to_string();
    let idx = Regex::new(r"\(\(\([^)]*\)\)\)").unwrap();
    s = idx.replace_all(&s, "").to_string();
    let link = Regex::new(r"https?://[^\s\[]+\[([^\]]*)\]").unwrap();
    s = link.replace_all(&s, "$1").to_string();
    let xref = Regex::new(r"<<([^>,]+),\s*([^>]+)>>").unwrap();
    s = xref.replace_all(&s, "$2").to_string();
    let bare_xref = Regex::new(r"<<([^>]+)>>").unwrap();
    s = bare_xref
        .replace_all(&s, |c: &regex::Captures| {
            labels.get(&c[1]).cloned().unwrap_or_else(|| c[1].to_string())
        })
        .to_string();
    let macro_link = Regex::new(r"\b[a-zA-Z][a-zA-Z0-9+.-]*:([^\s\[]+)\[([^\]]*)\]").unwrap();
    s = macro_link.replace_all(&s, "$2").to_string();
    let md_link = Regex::new(r"\[([^\]]+)\]\([^)]*\)").unwrap();
    s = md_link.replace_all(&s, "$1").to_string();
    let code = Regex::new(r"`([^`]+)`|\+([^+]+)\+").unwrap();
    s = code
        .replace_all(&s, |c: &regex::Captures| {
            c.get(1).or_else(|| c.get(2)).map(|m| m.as_str().to_string()).unwrap_or_default()
        })
        .to_string();
    let role = Regex::new(r"\[[^\]]*\]#([^#]+)#").unwrap();
    s = role.replace_all(&s, "$1").to_string();
    let pass = Regex::new(r"pass:\[([^\]]*)\]").unwrap();
    s = pass.replace_all(&s, "$1").to_string();
    let em = Regex::new(r"(\*\*|\*|__|_)").unwrap();
    s = em.replace_all(&s, "").to_string();
    normalize_text(&s)
}

fn strip_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut depth = 0usize;
    for c in html.chars() {
        if c == '<' {
            depth += 1;
        } else if c == '>' {
            depth = depth.saturating_sub(1);
        } else if depth == 0 {
            out.push(c);
        }
    }
    normalize_text(&out)
}

#[derive(Debug)]
struct BlockMatch {
    tag_end: usize,
    note_pos: usize,
    plain: String,
}

fn find_blocks(html: &str) -> Vec<BlockMatch> {
    let re = Regex::new(
        r#"(?s)<div class="paragraph">|<div class="admonitionblock[^"]*">|<li(?:\s[^>]*)?>|<h[1-6](?:\s[^>]*)?>"#,
    )
    .unwrap();
    let close_div = Regex::new(r"</?div\b[^>]*>").unwrap();
    let mut blocks = Vec::new();
    for m in re.find_iter(html) {
        let start = m.start();
        let tag = m.as_str();
        let open_tag_end = start + tag.len();
        if tag.starts_with("<div class=\"paragraph\">") {
            if let Some(rel_end) = html[open_tag_end..].find("</div>") {
                let inner_end = open_tag_end + rel_end;
                blocks.push(BlockMatch {
                    tag_end: open_tag_end - 1,
                    note_pos: inner_end + "</div>".len(),
                    plain: strip_tags(&html[open_tag_end..inner_end]),
                });
            }
        } else if tag.starts_with("<div class=\"admonitionblock") {
            let mut depth = 1usize;
            let mut pos = open_tag_end;
            let mut content_open: Option<usize> = None;
            while depth > 0 {
                let Some(next) = close_div.find(&html[pos..]) else { break };
                let m_start = pos + next.start();
                let m_end = pos + next.end();
                if html[m_start..m_end].starts_with("</div") {
                    depth -= 1;
                    if depth == 0 {
                        if let Some(co) = content_open {
                            blocks.push(BlockMatch {
                                tag_end: co - 1,
                                note_pos: m_end,
                                plain: strip_tags(&html[co..m_start]),
                            });
                        }
                    }
                } else {
                    depth += 1;
                    if depth == 2 && html[m_start..m_end].contains("class=\"content\"") {
                        content_open = Some(m_end);
                    }
                }
                pos = m_end;
            }
        } else if tag.starts_with("<li") {
            if let Some(rel_end) = html[open_tag_end..].find("</li>") {
                let inner_end = open_tag_end + rel_end;
                blocks.push(BlockMatch {
                    tag_end: open_tag_end - 1,
                    note_pos: inner_end,
                    plain: strip_tags(&html[open_tag_end..inner_end]),
                });
            }
        } else {
            let level = &tag[2..3];
            let close = format!("</h{level}>");
            if let Some(rel_end) = html[open_tag_end..].find(&close) {
                let inner_end = open_tag_end + rel_end;
                blocks.push(BlockMatch {
                    tag_end: open_tag_end - 1,
                    note_pos: inner_end + close.len(),
                    plain: strip_tags(&html[open_tag_end..inner_end]),
                });
            }
        }
    }
    blocks.sort_by_key(|b| b.tag_end);
    blocks
}

fn render_note(
    r: &AppliedRestore,
    labels: &ResolvedLabels,
    jump_href: &str,
    jump_label: &str,
) -> String {
    let mut body = format!(
        "\n<details class=\"restore-note\" id=\"note-{id}\"><summary><span class=\"restore-mark\">↻</span> {summary}</summary><div class=\"restore-body\">",
        id = r.id,
        summary = html_escape(&labels.summary),
    );
    if let Some(date) = &r.date {
        body.push_str(&format!("<div class=\"restore-date\">{}</div>", html_escape(date)));
    }
    body.push_str(&format!("<p>{}</p>", html_escape(&r.reason)));
    let mut links = Vec::new();
    if let Some(url) = &r.source_url {
        links.push(format!(
            "<a class=\"restore-src\" href=\"{}\" target=\"_blank\" rel=\"noopener\">{}</a>",
            html_escape(url),
            html_escape(&labels.source_label)
        ));
    }
    links.push(format!(
        "<a class=\"restore-jump\" href=\"{}\">{}</a>",
        html_escape(jump_href),
        html_escape(jump_label)
    ));
    body.push_str(&format!(
        "<div class=\"restore-links\">{}</div></div></details>\n",
        links.join("<span class=\"restore-sep\"> · </span>")
    ));
    body
}

pub fn annotate_site(
    site_dir: &Path,
    applied: &[AppliedRestore],
    counterpart_dir: &Path,
    lang: &str,
    custom_labels: &Labels,
    is_original: bool,
) -> Result<usize, String> {
    let labels = custom_labels.clone().merged(lang);
    let mut by_chapter: BTreeMap<&str, Vec<&AppliedRestore>> = BTreeMap::new();
    for r in applied {
        by_chapter.entry(r.chapter_html.as_str()).or_default().push(r);
    }
    let mut total = 0usize;
    let mut missing = Vec::new();

    for (chapter, items) in by_chapter {
        let path = site_dir.join(chapter);
        if !path.exists() {
            for r in items {
                missing.push(format!("{}: missing {}", r.id, path.display()));
            }
            continue;
        }
        let touched = !items.is_empty();
        let mut html = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let labels_map = crate::format::asciidoc::anchor_labels(&html);
        let blocks = find_blocks(&html);
        let mut all_edits: Vec<(usize, String)> = Vec::new();

        for r in &items {
            let target_text = if is_original { &r.original_text } else { &r.restored_text };
            let expected = inline_to_plain(target_text, &labels_map);
            let matches: Vec<&BlockMatch> = blocks.iter().filter(|b| b.plain == expected).collect();
            if matches.len() != 1 {
                missing.push(format!(
                    "restoration {} in {}: expected 1 matching block, found {}",
                    r.id,
                    chapter,
                    matches.len()
                ));
                continue;
            }
            let b = matches[0];
            let jump_href = relative_href(site_dir, counterpart_dir, &format!("{chapter}#seg-{}", r.id));
            let jump_label = if is_original {
                &labels.restored_link
            } else {
                &labels.original_link
            };
            all_edits.push((b.tag_end, format!(" id=\"seg-{}\"", r.id)));
            all_edits.push((b.note_pos, render_note(r, &labels, &jump_href, jump_label)));
            total += 1;
        }

        if !all_edits.is_empty() {
            all_edits.sort_by_key(|e| e.0);
            let mut out = String::with_capacity(html.len() + 4096);
            let mut last = 0usize;
            for (pos, text) in all_edits {
                out.push_str(&html[last..pos]);
                out.push_str(&text);
                last = pos;
            }
            out.push_str(&html[last..]);
            html = out;
        }

        if is_original {
            let back_href = relative_href(site_dir, counterpart_dir, "index.html");
            let banner = format!(
                "<div class=\"restore-banner\">{} <a href=\"{}\">{}</a></div>",
                html_escape(&labels.original_banner),
                html_escape(&back_href),
                html_escape(&labels.back_to_restored)
            );
            if let Some(pos) = html.find("<main class=\"book\">") {
                let at = pos + "<main class=\"book\">".len();
                html.insert_str(at, &banner);
            }
        }

        if touched && !html.contains("details.restore-note") {
            if let Some(pos) = html.find("</head>") {
                html.insert_str(pos, &format!("<style>{RESTORE_CSS}</style>"));
            }
            if let Some(pos) = html.rfind("</body>") {
                html.insert_str(pos, &format!("<script>{RESTORE_JS}</script>"));
            }
        }

        std::fs::write(&path, html).map_err(|e| e.to_string())?;
    }

    for m in missing {
        eprintln!("  warning: {m}");
    }
    Ok(total)
}

pub fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub const RESTORE_CSS: &str = r#"
.restore-banner { font-size: .85rem; color: var(--muted); background: var(--sidebar-bg); border: 1px solid var(--border); border-radius: 6px; padding: .45rem .75rem; margin-bottom: 1.25rem; }
details.restore-note { margin: -.35rem 0 1rem; font-size: .82rem; line-height: 1.45; color: var(--muted); }
details.restore-note > summary { display: inline-flex; align-items: center; gap: .25rem; cursor: pointer; font-size: .78rem; color: var(--muted); list-style: none; user-select: none; }
details.restore-note > summary::-webkit-details-marker { display: none; }
details.restore-note > summary:hover { color: var(--link); }
details.restore-note .restore-mark { font-size: .85rem; }
details.restore-note[open] > summary { margin-bottom: .3rem; color: var(--link); }
details.restore-note .restore-body { border-left: 2px solid var(--border); padding: .25rem 0 .25rem .75rem; max-width: 680px; }
details.restore-note .restore-body p { margin: 0 0 .35rem; font-size: .85rem; color: var(--fg); }
details.restore-note .restore-date { font-size: .74rem; opacity: .8; margin-bottom: .15rem; }
details.restore-note .restore-links { font-size: .8rem; }
details.restore-note .restore-sep { opacity: .5; }
.book [id^="seg-"]:target { scroll-margin-top: 1.5rem; }
"#;

pub const RESTORE_JS: &str = r#"
(function(){
  if(location.hash.indexOf('#seg-')===0){
    var id='note-'+location.hash.slice(5);
    var d=document.getElementById(id);
    if(d)d.open=true;
  }
})();
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segment_id_is_stable_and_whitespace_trimmed() {
        assert_eq!(segment_id("Hello world"), segment_id("  Hello world\n"));
        assert_ne!(segment_id("Hello"), segment_id("World"));
        assert_eq!(segment_id("Hello").len(), 16);
    }

    #[test]
    fn relative_href_between_sibling_builds() {
        let a = Path::new("/tmp/site/ru");
        let b = Path::new("/tmp/site/original/ru");
        assert_eq!(relative_href(a, b, "04.html#seg-1"), "../original/ru/04.html#seg-1");
        assert_eq!(relative_href(b, a, "04.html#seg-1"), "../../ru/04.html#seg-1");
    }

    #[test]
    fn inline_to_plain_matches_rendered_paragraph() {
        let src = "`c-lightning` — это лёгкая реализация от Blockstream на https://github.com/ElementsProject/lightning[GitHub] и <<ch01,главу 1>>.";
        assert_eq!(
            inline_to_plain(src, &HashMap::new()),
            "c-lightning — это лёгкая реализация от Blockstream на GitHub и главу 1."
        );
    }

    #[test]
    fn normalize_decodes_entities_after_markup_changes() {
        assert_eq!(normalize_text("a &amp; b &lt;tag&gt; &quot;q&quot;"), "a & b <tag> \"q\"");
    }

    #[test]
    fn annotate_finds_paragraph_and_injects_crosslink() {
        let dir = std::env::temp_dir().join(format!("bb-restore-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let orig = dir.join("original/ru");
        let upd = dir.join("ru");
        std::fs::create_dir_all(&orig).unwrap();
        std::fs::create_dir_all(&upd).unwrap();
        let page = "<html><body><main class=\"book\"><div class=\"sect2\"><div class=\"paragraph\">\n<p><code>c-lightning</code> — старая версия.</p>\n</div></div></main></body></html>";
        std::fs::write(orig.join("04.html"), page).unwrap();
        std::fs::write(upd.join("04.html"), page.replace("старая версия", "Core Lightning")).unwrap();
        let r = AppliedRestore {
            id: "abc123".into(),
            chapter_html: "04.html".into(),
            original_text: "`c-lightning` — старая версия.".into(),
            restored_text: "`c-lightning` — Core Lightning.".into(),
            reason: "Переименование проекта".into(),
            source_url: Some("https://github.com/ElementsProject/lightning".into()),
            date: Some("2026-12".into()),
        };
        let n1 = annotate_site(&orig, &[r.clone()], &upd, "ru", &Labels::default(), true).unwrap();
        let n2 = annotate_site(&upd, &[r], &orig, "ru", &Labels::default(), false).unwrap();
        assert_eq!((n1, n2), (1, 1));
        let oh = std::fs::read_to_string(orig.join("04.html")).unwrap();
        let uh = std::fs::read_to_string(upd.join("04.html")).unwrap();
        assert!(oh.contains("<div class=\"paragraph\" id=\"seg-abc123\">"));
        assert!(oh.contains("../../ru/04.html#seg-abc123"));
        assert!(uh.contains("../original/ru/04.html#seg-abc123"));
        assert!(uh.contains("Переименование проекта"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
