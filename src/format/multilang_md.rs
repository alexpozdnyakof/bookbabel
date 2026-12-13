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
        let (staging, _) = prepare_staging(src, "en", po_dir)?;
        let res = Mdbook.extract(&staging, out_pot);
        let _ = std::fs::remove_dir_all(&staging);
        res
    }

    fn render(&self, src: &Path, po_dir: &Path, lang: &str, out: &Path) -> Result<(), String> {
        let po_file = po_dir.join(format!("{lang}.po"));
        if !po_file.exists() {
            return Err(format!("missing catalog {}", po_file.display()));
        }
        let (staging, _) = prepare_staging(src, lang, po_dir)?;
        let mut res = Mdbook.render(&staging, po_dir, lang, out);
        if res.is_ok() {
            res = enable_inline_math(&staging, out);
        }
        let _ = std::fs::remove_dir_all(&staging);
        res
    }

    fn speech_block(&self, msgid: &str) -> SpeechBlock {
        let t = msgid.trim();
        if t.len() > 4 && t.starts_with("$$") && t.ends_with("$$") {
            SpeechBlock::AnnounceFormula
        } else {
            Mdbook.speech_block(msgid)
        }
    }

    fn speak(&self, text: &str) -> String {
        let display = Regex::new(r"(?s)\$\$.*?\$\$").unwrap();
        let s = display.replace_all(text, " ");
        let s = strip_inline_math(&s);
        Mdbook.speak(&s)
    }

    fn strip_non_prose(&self, text: &str) -> String {
        let display = Regex::new(r"(?s)\$\$.*?\$\$").unwrap();
        let s = display.replace_all(text, " ");
        let s = strip_inline_math(&s);
        Mdbook.strip_non_prose(&s)
    }

    fn protected_tokens(&self, text: &str) -> Vec<String> {
        let mut toks = Mdbook.protected_tokens(text);
        let display = Regex::new(r"(?s)\$\$.*?\$\$").unwrap();
        toks.extend(display.find_iter(text).map(|m| m.as_str().to_string()));
        for (start, end) in inline_math_matches(text) {
            toks.push(text[start..end].to_string());
        }
        toks
    }

    fn translator_notes(&self) -> &'static str {
        "Preserve every LaTeX formula ($...$ and $$...$$) byte-for-byte, including \\mathbf, \\mathbb, \\text and subscripts. Do not translate text inside math blocks."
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

const MATHJAX_CONFIG: &str = r#"<script type="text/x-mathjax-config">
MathJax.Hub.Config({
  tex2jax: {
    inlineMath: [['$', '$'], ['\\(', '\\)']],
    displayMath: [['$$', '$$'], ['\\[', '\\]']],
    processEscapes: true
  }
});
</script>
"#;

fn enable_inline_math(staging: &Path, out: &Path) -> Result<(), String> {
    let rd = std::fs::read_dir(out).map_err(|e| e.to_string())?;
    for entry in rd {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.extension().and_then(|s| s.to_str()) != Some("html") {
            continue;
        }
        let mut html = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
            if let Ok(md) = std::fs::read_to_string(staging.join("src").join(format!("{stem}.md"))) {
                html = repair_math_html(&html, &extract_md_math(&md));
            }
        }
        if !html.contains("text/x-mathjax-config") {
            if let Some(pos) = html.find("<!-- MathJax -->").or_else(|| html.find("</head>")) {
                let mut updated = String::with_capacity(html.len() + MATHJAX_CONFIG.len());
                updated.push_str(&html[..pos]);
                updated.push_str(MATHJAX_CONFIG);
                updated.push_str(&html[pos..]);
                html = updated;
            }
        }
        std::fs::write(&path, html).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Extract `$...$` and `$$...$$` spans from Markdown, skipping code blocks
/// and inline code spans. Returns `(latex, is_display)`.
fn extract_md_math(md: &str) -> Vec<(String, bool)> {
    let fenced = Regex::new(r"(?s)```.*?```|`[^`]*`").unwrap();
    let masked = fenced.replace_all(md, " ");
    let display = Regex::new(r"(?s)\$\$(.+?)\$\$").unwrap();
    let inline = Regex::new(r"\$([^\s$](?:[^$\n]*?[^\s$])?)\$").unwrap();
    let mut spans: Vec<(usize, usize, String, bool)> = Vec::new();
    for cap in display.captures_iter(&masked) {
        let m = cap.get(0).unwrap();
        spans.push((m.start(), m.end(), cap[1].to_string(), true));
    }
    for cap in inline.captures_iter(&masked) {
        let m = cap.get(0).unwrap();
        if spans.iter().any(|(s, e, _, _)| m.start() >= *s && m.end() <= *e) {
            continue;
        }
        if !masked.as_bytes().get(m.end()).is_some_and(|b| b.is_ascii_digit()) {
            spans.push((m.start(), m.end(), cap[1].to_string(), false));
        }
    }
    spans.sort_by_key(|(s, _, _, _)| *s);
    spans.into_iter().map(|(_, _, tex, d)| (tex, d)).collect()
}

fn norm_math(s: &str) -> String {
    static TAGS: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    static WS: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let tags = TAGS.get_or_init(|| Regex::new(r"</?(?:em|strong)>").unwrap());
    let ws = WS.get_or_init(|| Regex::new(r"\s+").unwrap());
    let s = tags.replace_all(s, "");
    let decoded = s
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    let stripped: String = decoded.chars().filter(|c| *c != '_' && *c != '*').collect();
    ws.replace_all(&stripped, " ").trim().to_string()
}

/// mdBook 0.4.x's CommonMark parser turns `_` inside `$...$` into `<em>`,
/// eating underscores before MathJax runs. Restore the exact LaTeX from the
/// source Markdown as `\(...\)` / `\[...\]` spans.
fn repair_math_html(html: &str, spans: &[(String, bool)]) -> String {
    if spans.is_empty() {
        return html.to_string();
    }
    let expected: Vec<String> = spans
        .iter()
        .map(|(tex, d)| {
            let delim = if *d { "$$" } else { "$" };
            norm_math(&format!("{delim}{tex}{delim}"))
        })
        .collect();
    let skip_re = Regex::new(
        r"(?is)<pre\b[^>]*>.*?</pre>|<code\b[^>]*>.*?</code>|<script\b[^>]*>.*?</script>|<style\b[^>]*>.*?</style>",
    )
    .unwrap();
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0;
    let mut span_idx = 0;

    for sk in skip_re.find_iter(html) {
        out.push_str(&repair_math_segment(&html[cursor..sk.start()], spans, &expected, &mut span_idx));
        out.push_str(sk.as_str());
        cursor = sk.end();
    }
    out.push_str(&repair_math_segment(&html[cursor..], spans, &expected, &mut span_idx));
    out
}

fn repair_math_segment(
    seg: &str,
    spans: &[(String, bool)],
    expected: &[String],
    idx: &mut usize,
) -> String {
    let mut out = String::with_capacity(seg.len());
    let mut pos = 0;
    while pos < seg.len() {
        let Some(rel) = seg[pos..].find('$') else {
            out.push_str(&seg[pos..]);
            break;
        };
        let start = pos + rel;
        out.push_str(&seg[pos..start]);
        if *idx >= spans.len() {
            out.push_str(&seg[start..]);
            break;
        }
        let (ref_tex, is_display) = &spans[*idx];
        let search_from = if seg[start..].starts_with("$$") { start + 2 } else { start + 1 };
        let close_pat = if *is_display { "$$" } else { "$" };
        let mut found = None;
        let mut scan = search_from;
        for _ in 0..8 {
            let Some(end_rel) = seg[scan..].find(close_pat) else { break };
            let end = scan + end_rel;
            let cand = &seg[start..end + close_pat.len()];
            if norm_math(cand) == expected[*idx] {
                found = Some(end + close_pat.len());
                break;
            }
            scan = end + 1;
        }
        if found.is_none() {
            *idx += 1;
        }
        if let Some(end) = found {
            let escaped = ref_tex
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            if *is_display {
                out.push_str(&format!("<span class=\"math\">\\[{escaped}\\]</span>"));
            } else {
                out.push_str(&format!("<span class=\"math\">\\({escaped}\\)</span>"));
            }
            *idx += 1;
            pos = end;
        } else {
            out.push('$');
            pos = start + 1;
        }
    }
    out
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

fn prepare_staging(src: &Path, lang: &str, po_dir: &Path) -> Result<(PathBuf, Vec<ChapterSpec>), String> {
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
    for ch in &chapters {
        if current_section != Some(ch.section.as_str()) {
            current_section = Some(&ch.section);
            summary.push_str(&format!("\n# {}\n", ch.section));
        }
        summary.push_str(&format!("- [{}]({}.md)\n", ch.title, ch.slug));
        let raw = std::fs::read_to_string(&ch.source).map_err(|e| e.to_string())?;
        let media_re = Regex::new(r"\]\((?:\./)?media/").unwrap();
        let rewritten = media_re.replace_all(&raw, format!("](media/{}/", ch.slug));
        std::fs::write(src_dir.join(format!("{}.md", ch.slug)), rewritten.as_ref())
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

    Ok((staging, chapters))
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
    fn repairs_commonmark_emphasis_inside_math() {
        let md = "Point $[x]_1\\bullet[x]_2$ in $\\mathbb{G}_{12}$ and `code $a_b$`.";
        let spans = extract_md_math(md);
        assert_eq!(spans.len(), 2);
        let html = "<p>Point $[x]_1\\bullet[x]<em>2$ in $\\mathbb{G}</em>{12}$ and <code>code $a_b$</code>.</p>";
        let fixed = repair_math_html(html, &spans);
        assert!(fixed.contains(r#"<span class="math">\([x]_1\bullet[x]_2\)</span>"#));
        assert!(fixed.contains(r#"<span class="math">\(\mathbb{G}_{12}\)</span>"#));
        assert!(fixed.contains("<code>code $a_b$</code>"));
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
    fn speech_skips_math() {
        let fmt = MultilangMd;
        assert_eq!(fmt.speech_block("$$\nx = 1\n$$"), SpeechBlock::AnnounceFormula);
        assert_eq!(fmt.speak("Point $\\mathbb{G}_1$ and $\\tau$ on curve."), "Point and on curve.");
    }
}
