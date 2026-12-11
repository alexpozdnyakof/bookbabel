//! One-way import of born-digital PDFs into a standard mdBook project.
//! Typography (monospace fonts, sizes, coordinates) is read from Poppler's
//! `pdftohtml -xml`, bookmarks from `lopdf`. The resulting mdBook repo feeds
//! the regular `Mdbook` extract/translate/build pipeline.

use crate::translator;
use lopdf::TocType;
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use regex::Regex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct Options {
    pub pdf: PathBuf,
    pub out: PathBuf,
    pub title: Option<String>,
    pub pages: Option<(u32, u32)>,
    pub limit: usize,
    pub extract_images: bool,
    pub llm_cleanup: bool,
}

#[derive(Debug)]
pub struct Summary {
    pub chapters: usize,
    pub pages: usize,
    pub images: usize,
    pub llm_tokens: usize,
}

#[derive(Clone, Debug)]
struct FontSpec {
    size: f32,
    is_mono: bool,
    is_bold: bool,
}

impl FontSpec {
    fn from_raw(id: &str, family: &str, size: f32) -> (usize, Self) {
        let fam = family.to_ascii_lowercase();
        let is_mono = ["mono", "courier", "typewriter", "consol", "menlo", "inconsolata"]
            .iter()
            .any(|k| fam.contains(k));
        let is_bold = ["bold", "black", "heavy", "semibold", "demi"].iter().any(|k| fam.contains(k));
        (id.parse().unwrap_or(0), Self { size, is_mono, is_bold })
    }
}

#[derive(Clone, Debug)]
struct Span {
    top: f32,
    left: f32,
    width: f32,
    font: usize,
    text: String,
    link: Option<String>,
}

#[derive(Debug)]
enum Item {
    Span(Span),
    Image { top: f32, left: f32, file: String },
}

#[derive(Debug)]
struct RawPage {
    number: u32,
    height: f32,
    items: Vec<Item>,
}

#[derive(Debug, Clone)]
enum Block {
    Heading { level: usize, text: String },
    Paragraph(String),
    Code(String),
    ListItem(String),
    Image(String),
}

struct VisualLine {
    top: f32,
    spans: Vec<Span>,
}

pub fn run(opts: &Options, llm: Option<&translator::Client>) -> Result<Summary, String> {
    if !opts.pdf.is_file() {
        return Err(format!("PDF not found: {}", opts.pdf.display()));
    }
    ensure_tool("pdftohtml", "install Poppler (brew install poppler / apt install poppler-utils)")?;
    if opts.out.exists() && std::fs::read_dir(&opts.out).map(|mut d| d.next().is_some()).unwrap_or(false) {
        return Err(format!("output directory {} is not empty", opts.out.display()));
    }

    let doc = lopdf::Document::load(&opts.pdf)
        .map_err(|e| format!("cannot read PDF structure {}: {e}", opts.pdf.display()))?;
    let meta_title = pdf_title(&doc);
    let title = opts
        .title
        .clone()
        .or(meta_title)
        .unwrap_or_else(|| {
            opts.pdf
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Imported Book".into())
        });

    let tmp = std::env::temp_dir().join(format!("bookbabel-pdf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("cannot create {}: {e}", tmp.display()))?;
    let xml = match dump_xml(&opts.pdf, opts.pages, &tmp) {
        Ok(x) => x,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(e);
        }
    };

    let (mut pages, fonts) = parse_xml(&xml)?;
    if pages.is_empty() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err("PDF contains no extractable text (scanned PDFs need OCR first)".into());
    }
    let total_pages = pages.len();
    let body_size = detect_body_size(&pages, &fonts);
    let running = detect_running_lines(&pages);
    for page in &mut pages {
        let page_height = page.height;
        page.items.retain(|item| match item {
            Item::Span(s) => !is_running(page_height, s, &running),
            Item::Image { .. } => true,
        });
    }

    let toc = doc.get_toc().map(|t| t.toc).unwrap_or_default();
    let mut ranges = chapter_ranges(&toc, &pages, opts.pages);
    if opts.limit > 0 {
        ranges.truncate(opts.limit);
    }
    if ranges.is_empty() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err("no chapters selected".into());
    }

    let src_dir = opts.out.join("src");
    let img_dir = src_dir.join("images");
    std::fs::create_dir_all(&img_dir).map_err(|e| e.to_string())?;

    let system_prompt = cleanup_prompt(&title);
    let mut summary = Summary { chapters: 0, pages: total_pages, images: 0, llm_tokens: 0 };
    let mut summary_rows = Vec::new();
    let mut used_slugs: HashMap<String, usize> = HashMap::new();

    for (idx, ch) in ranges.iter().enumerate() {
        let mut blocks = Vec::new();
        for page in pages.iter().filter(|p| (p.number as usize) >= ch.start_page && (p.number as usize) <= ch.end_page) {
            let page_blocks = page_to_blocks(page, &fonts, body_size);
            blocks.extend(page_blocks);
        }
        let mut md = render_chapter(&ch.title, &blocks);
        if opts.llm_cleanup {
            let Some(client) = llm else {
                return Err("--llm-cleanup requires OPENAI_API_KEY".into());
            };
            let raw: String = blocks.iter().map(block_raw_text).collect::<Vec<_>>().join("\n\n");
            let cleaned = cleanup_with_llm(client, &system_prompt, &raw, &mut summary.llm_tokens)?;
            md = format!("# {}\n\n{}\n", ch.title, cleaned.trim());
        }

        if opts.extract_images {
            for block in &blocks {
                if let Block::Image(file) = block {
                    let from = tmp.join(file);
                    if from.is_file() {
                        std::fs::copy(&from, img_dir.join(file)).map_err(|e| e.to_string())?;
                        summary.images += 1;
                    }
                }
            }
        }

        let base_slug = slugify(&ch.title, idx + 1);
        let n = used_slugs.entry(base_slug.clone()).or_insert(0);
        *n += 1;
        let slug = if *n == 1 { base_slug } else { format!("{base_slug}-{}", *n) };
        let file_name = format!("{slug}.md");
        std::fs::write(src_dir.join(&file_name), md).map_err(|e| e.to_string())?;
        summary_rows.push((file_name, ch.title.clone()));
        summary.chapters += 1;
        println!("  chapter {}/{}: {} (pages {}-{})", idx + 1, ranges.len(), ch.title, ch.start_page, ch.end_page);
    }

    if !opts.extract_images {
        let _ = std::fs::remove_dir_all(&img_dir);
    }
    let _ = std::fs::remove_dir_all(&tmp);

    write_book_toml(&opts.out, &title)?;
    write_summary(&src_dir, &summary_rows)?;
    Ok(summary)
}

fn ensure_tool(bin: &str, hint: &str) -> Result<(), String> {
    match std::process::Command::new(bin)
        .arg("-v")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
    {
        Ok(_) => Ok(()),
        Err(_) => Err(format!("{bin} not found — {hint}")),
    }
}

fn pdf_title(doc: &lopdf::Document) -> Option<String> {
    let info = doc.trailer.get(b"Info").ok()?.as_reference().ok()?;
    let dict = doc.get_object(info).ok()?.as_dict().ok()?;
    let raw = dict.get(b"Title").ok()?;
    lopdf::decode_text_string(raw).ok().filter(|s| !s.trim().is_empty())
}

fn dump_xml(pdf: &Path, range: Option<(u32, u32)>, cwd: &Path) -> Result<String, String> {
    let mut cmd = std::process::Command::new("pdftohtml");
    cmd.args(["-xml", "-stdout", "-q"]);
    if let Some((from, to)) = range {
        cmd.args(["-f", &from.to_string(), "-l", &to.to_string()]);
    }
    let abs_pdf = std::fs::canonicalize(pdf).map_err(|e| e.to_string())?;
    cmd.arg(abs_pdf).current_dir(cwd);
    let out = cmd.output().map_err(|e| format!("failed to run pdftohtml: {e}"))?;
    if !out.status.success() {
        return Err(format!("pdftohtml failed ({}):\n{}", out.status, String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn attr(e: &BytesStart, key: &str) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.as_ref() == key)
        .and_then(|a| a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok())
        .map(|c| c.into_owned())
}

fn parse_xml(xml: &str) -> Result<(Vec<RawPage>, HashMap<usize, FontSpec>), String> {
    let mut reader = Reader::from_str(xml);
    let mut pages = Vec::new();
    let mut fonts: HashMap<usize, FontSpec> = HashMap::new();
    let mut in_text: Option<Span> = None;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                match e.name().as_ref() {
                    "page" => {
                        let number = attr(&e, "number").and_then(|v| v.parse().ok()).unwrap_or(1);
                        let height = attr(&e, "height").and_then(|v| v.parse().ok()).unwrap_or(1000.0);
                        pages.push(RawPage { number, height, items: Vec::new() });
                    }
                    "fontspec" => {
                        let id = attr(&e, "id").unwrap_or_default();
                        let family = attr(&e, "family").unwrap_or_default();
                        let size = attr(&e, "size").and_then(|v| v.parse().ok()).unwrap_or(12.0);
                        let (fid, spec) = FontSpec::from_raw(&id, &family, size);
                        fonts.insert(fid, spec);
                    }
                    "text" => {
                        let font = attr(&e, "font").and_then(|v| v.parse().ok()).unwrap_or(0);
                        in_text = Some(Span {
                            top: attr(&e, "top").and_then(|v| v.parse().ok()).unwrap_or(0.0),
                            left: attr(&e, "left").and_then(|v| v.parse().ok()).unwrap_or(0.0),
                            width: attr(&e, "width").and_then(|v| v.parse().ok()).unwrap_or(0.0),
                            font,
                            text: String::new(),
                            link: None,
                        });
                    }
                    "a" => {
                        if let Some(span) = in_text.as_mut() {
                            span.link = attr(&e, "href").filter(|h| h.starts_with("http"));
                        }
                    }
                    "image" => {
                        if let (Some(page), Some(src)) = (pages.last_mut(), attr(&e, "src")) {
                            let file = Path::new(&src)
                                .file_name()
                                .map(|s| s.to_string_lossy().into_owned())
                                .unwrap_or(src);
                            page.items.push(Item::Image {
                                top: attr(&e, "top").and_then(|v| v.parse().ok()).unwrap_or(0.0),
                                left: attr(&e, "left").and_then(|v| v.parse().ok()).unwrap_or(0.0),
                                file,
                            });
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(t)) => {
                if let Some(span) = in_text.as_mut() {
                    let raw = t.as_ref();
                    let decoded = quick_xml::escape::unescape(raw).map(|c| c.into_owned()).unwrap_or_else(|_| raw.to_string());
                    span.text.push_str(&decoded);
                }
            }
            Ok(Event::GeneralRef(r)) => {
                if let Some(span) = in_text.as_mut() {
                    let name = r.as_ref();
                    let resolved = quick_xml::escape::resolve_xml_entity(name).map(str::to_string).or_else(|| {
                        let hex = name.strip_prefix("#x");
                        let dec = name.strip_prefix('#');
                        let parsed = if let Some(h) = hex {
                            u32::from_str_radix(h, 16).ok()
                        } else if let Some(d) = dec {
                            d.parse::<u32>().ok()
                        } else {
                            None
                        };
                        parsed.and_then(char::from_u32).map(|c| c.to_string())
                    });
                    if let Some(s) = resolved {
                        span.text.push_str(&s);
                    }
                }
            }
            Ok(Event::End(e)) => {
                if e.name().as_ref() == "text" {
                    if let Some(span) = in_text.take() {
                        if let Some(page) = pages.last_mut() {
                            if !span.text.trim().is_empty() {
                                page.items.push(Item::Span(span));
                            }
                        }
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("invalid pdftohtml XML: {e}")),
            _ => {}
        }
    }
    Ok((pages, fonts))
}

fn group_lines(page: &RawPage, fonts: &HashMap<usize, FontSpec>, body_size: f32) -> Vec<VisualLine> {
    let mut spans: Vec<&Span> = page
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Span(s) => Some(s),
            _ => None,
        })
        .collect();
    spans.sort_by(|a, b| a.top.partial_cmp(&b.top).unwrap_or(std::cmp::Ordering::Equal).then(a.left.partial_cmp(&b.left).unwrap_or(std::cmp::Ordering::Equal)));

    let mut lines: Vec<VisualLine> = Vec::new();
    for s in spans {
        let size = fonts.get(&s.font).map(|f| f.size).unwrap_or(12.0);
        let tol = (size * 0.35).max(3.0);
        if let Some(last) = lines.last_mut() {
            if (last.top - s.top).abs() <= tol {
                last.spans.push(s.clone());
                continue;
            }
        }
        lines.push(VisualLine { top: s.top, spans: vec![s.clone()] });
    }
    let mut split_lines: Vec<VisualLine> = Vec::new();
    for mut line in lines {
        line.spans.sort_by(|a, b| a.left.partial_cmp(&b.left).unwrap_or(std::cmp::Ordering::Equal));
        let mut cur = VisualLine { top: line.top, spans: vec![line.spans[0].clone()] };
        for w in line.spans.windows(2) {
            let gap = w[1].left - (w[0].left + w[0].width);
            if gap > body_size * 4.0 && !is_mono_line(&cur, fonts) && !is_mono_line(&VisualLine { top: line.top, spans: vec![w[1].clone()] }, fonts) {
                split_lines.push(cur);
                cur = VisualLine { top: line.top, spans: vec![w[1].clone()] };
            } else {
                cur.spans.push(w[1].clone());
            }
        }
        split_lines.push(cur);
    }
    split_lines
}

fn line_plain_text(line: &VisualLine) -> String {
    let mut out = String::new();
    for (i, s) in line.spans.iter().enumerate() {
        if i > 0 {
            let prev = &line.spans[i - 1];
            let gap = s.left - (prev.left + prev.width);
            if gap > 1.5 {
                out.push(' ');
            }
        }
        out.push_str(&s.text);
    }
    out.trim().to_string()
}

fn detect_body_size(pages: &[RawPage], fonts: &HashMap<usize, FontSpec>) -> f32 {
    let mut counts: HashMap<u32, usize> = HashMap::new();
    for page in pages.iter().take(60) {
        for line in group_lines(page, fonts, 12.0) {
            let mono_chars: usize = line
                .spans
                .iter()
                .filter(|s| fonts.get(&s.font).map(|f| f.is_mono).unwrap_or(false))
                .map(|s| s.text.trim().len())
                .sum();
            let total: usize = line.spans.iter().map(|s| s.text.trim().len()).sum();
            if total > 40 && mono_chars * 2 < total {
                if let Some(f) = line.spans.first().and_then(|s| fonts.get(&s.font)) {
                    *counts.entry(f.size.round() as u32).or_default() += 1;
                }
            }
        }
    }
    counts
        .into_iter()
        .max_by_key(|(_, n)| *n)
        .map(|(sz, _)| sz as f32)
        .unwrap_or(12.0)
}

fn normalize_running(s: &str) -> String {
    let digits = Regex::new(r"\d+").unwrap();
    let spaced = Regex::new(r"\b([A-Za-zА-Яа-я]) ([A-Za-zА-Яа-я])\b").unwrap();
    let s = digits.replace_all(s, "#");
    let s = spaced.replace_all(&s, "$1$2");
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

fn is_running(page_height: f32, s: &Span, running: &std::collections::HashSet<String>) -> bool {
    let top_zone = page_height * 0.08;
    let bottom_zone = page_height * 0.92;
    if s.top > top_zone && s.top < bottom_zone {
        return false;
    }
    let t = s.text.trim();
    let page_num = Regex::new(r"^(?:\d{1,4}|[ivxlcdmIVXLCDM]{1,6})$").unwrap();
    if page_num.is_match(t) {
        return true;
    }
    let norm = normalize_running(t);
    running.contains(&norm)
}

fn detect_running_lines(pages: &[RawPage]) -> std::collections::HashSet<String> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for p in pages {
        let mut seen = std::collections::HashSet::new();
        for item in &p.items {
            let Item::Span(s) = item else { continue };
            if s.top < p.height * 0.08 || s.top > p.height * 0.92 {
                let norm = normalize_running(&s.text);
                if norm.len() >= 4 {
                    seen.insert(norm);
                }
            }
        }
        for norm in seen {
            *counts.entry(norm).or_default() += 1;
        }
    }
    let threshold = (pages.len() / 4).max(3);
    counts
        .into_iter()
        .filter(|(_, n)| *n >= threshold)
        .map(|(k, _)| k)
        .collect()
}

fn is_list_start(text: &str) -> bool {
    let re = Regex::new(r"^(?:[•◦▪·]\s+|[-*]\s+|\d+[.)]\s+|[a-z][.)]\s+)").unwrap();
    re.is_match(text)
}

fn is_caption(text: &str) -> bool {
    let re = Regex::new(r"(?i)^(?:figure|fig\.|listing|table|example|рисунок|листинг|таблица)\s+\d").unwrap();
    re.is_match(text)
}

fn render_span_text(s: &Span, mono: bool) -> String {
    let t = s.text.trim();
    if mono && !t.is_empty() {
        let escaped = format!("`{t}`");
        if let Some(url) = &s.link {
            return format!("[{escaped}]({url})");
        }
        return escaped;
    }
    if let Some(url) = &s.link {
        return format!("[{t}]({url})");
    }
    t.to_string()
}

struct PositionedBlock {
    top: f32,
    left: f32,
    block: Block,
}

fn is_mono_line(line: &VisualLine, fonts: &HashMap<usize, FontSpec>) -> bool {
    let mut mono_chars = 0usize;
    let mut total_chars = 0usize;
    for s in &line.spans {
        let t = s.text.trim();
        if t.is_empty() {
            continue;
        }
        if s.link.is_some() {
            return false;
        }
        if fonts.get(&s.font).map(|f| f.is_mono).unwrap_or(false) {
            mono_chars += t.len();
        }
        total_chars += t.len();
    }
    total_chars > 0 && mono_chars * 2 >= total_chars
}

/// Remove standalone sequential line-number spans from LaTeX-style listings.
fn strip_listing_line_numbers(lines: &mut [VisualLine], fonts: &HashMap<usize, FontSpec>) {
    let int_re = Regex::new(r"^\d{1,4}$").unwrap();
    let mut i = 0;
    while i < lines.len() {
        let starts_with_num = |line: &VisualLine| {
            line.spans.len() >= 2
                && int_re.is_match(line.spans[0].text.trim())
                && line.spans[1].left - (line.spans[0].left + line.spans[0].width) > 3.0
        };
        if !is_mono_line(&lines[i], fonts) || !starts_with_num(&lines[i]) {
            i += 1;
            continue;
        }
        let start = i;
        let mut nums = Vec::new();
        while i < lines.len() && is_mono_line(&lines[i], fonts) && starts_with_num(&lines[i]) {
            if let Ok(n) = lines[i].spans[0].text.trim().parse::<usize>() {
                nums.push(n);
            }
            i += 1;
        }
        let run = &mut lines[start..i];
        let sequential = nums.windows(2).filter(|w| w[1] == w[0] + 1).count();
        if run.len() >= 4 && nums.len() == run.len() && sequential * 4 >= run.len() * 3 {
            for line in run.iter_mut() {
                line.spans.remove(0);
            }
        }
    }
}

fn render_code_line(line: &VisualLine, base_left: f32, char_w: f32) -> String {
    let first = &line.spans[0];
    let indent = ((first.left - base_left) / char_w).round().clamp(0.0, 60.0) as usize;
    let mut out = " ".repeat(indent);
    for (i, s) in line.spans.iter().enumerate() {
        let t = s.text.trim();
        if i > 0 {
            let prev = &line.spans[i - 1];
            let gap = s.left - (prev.left + prev.width);
            let spaces = ((gap / char_w).round() as usize).clamp(1, 40);
            out.push_str(&" ".repeat(spaces));
        }
        out.push_str(t);
    }
    out.trim_end().to_string()
}

fn page_to_blocks(page: &RawPage, fonts: &HashMap<usize, FontSpec>, body_size: f32) -> Vec<Block> {
    let mut lines = group_lines(page, fonts, body_size);
    strip_listing_line_numbers(&mut lines, fonts);

    let mut events: Vec<PositionedBlock> = Vec::new();
    for item in &page.items {
        if let Item::Image { top, left, file } = item {
            events.push(PositionedBlock {
                top: *top,
                left: *left,
                block: Block::Image(format!("images/{file}")),
            });
        }
    }

    let mut idx = 0;
    while idx < lines.len() {
        let line = &lines[idx];
        let plain = line_plain_text(line);
        if plain.is_empty() {
            idx += 1;
            continue;
        }
        if is_mono_line(line, fonts) && !is_caption(&plain) {
            let start = idx;
            while idx < lines.len() && is_mono_line(&lines[idx], fonts) && !is_caption(&line_plain_text(&lines[idx])) {
                idx += 1;
            }
            let run = &lines[start..idx];
            let base_left = run.iter().filter_map(|l| l.spans.first().map(|s| s.left)).fold(f32::INFINITY, f32::min);
            let size = run[0].spans.first().and_then(|s| fonts.get(&s.font)).map(|f| f.size).unwrap_or(body_size);
            let mut widths: Vec<f32> = run
                .iter()
                .flat_map(|l| l.spans.iter())
                .filter(|s| s.text.trim().chars().count() >= 4 && s.width > 0.0)
                .map(|s| s.width / s.text.trim().chars().count() as f32)
                .collect();
            widths.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let char_w = widths.get(widths.len() / 2).copied().unwrap_or(size * 0.6).clamp(3.0, 40.0);
            let code = run.iter().map(|l| render_code_line(l, base_left, char_w)).collect::<Vec<_>>().join("\n");
            events.push(PositionedBlock { top: line.top, left: base_left, block: Block::Code(code) });
            continue;
        }
        idx += 1;

        let mut max_size = 0f32;
        let mut all_bold = true;
        for s in &line.spans {
            if s.text.trim().is_empty() {
                continue;
            }
            if let Some(f) = fonts.get(&s.font) {
                max_size = max_size.max(f.size);
                if !f.is_bold && !f.is_mono {
                    all_bold = false;
                }
            }
        }
        let mut text = String::new();
        for (i, s) in line.spans.iter().enumerate() {
            let is_mono = fonts.get(&s.font).map(|f| f.is_mono).unwrap_or(false);
            if i > 0 {
                let prev = &line.spans[i - 1];
                let gap = s.left - (prev.left + prev.width);
                if gap > 1.5 && !text.ends_with(char::is_whitespace) {
                    text.push(' ');
                }
            }
            text.push_str(&render_span_text(s, is_mono));
        }
        let text = text.trim().to_string();

        let block = if is_list_start(&plain) {
            Block::ListItem(text)
        } else if max_size >= body_size * 1.18 || (all_bold && plain.len() < 90 && !plain.ends_with('.')) {
            let level = if max_size >= body_size * 1.5 { 2 } else { 3 };
            Block::Heading { level, text: plain }
        } else {
            Block::Paragraph(text)
        };
        let left = line.spans.first().map(|s| s.left).unwrap_or(0.0);
        events.push(PositionedBlock { top: line.top, left, block });
    }

    events.sort_by(|a, b| a.top.partial_cmp(&b.top).unwrap_or(std::cmp::Ordering::Equal).then(a.left.partial_cmp(&b.left).unwrap_or(std::cmp::Ordering::Equal)));

    let mut blocks: Vec<Block> = Vec::new();
    for ev in events {
        match (&mut blocks.last_mut(), &ev.block) {
            (Some(Block::Code(prev)), Block::Code(code)) => {
                prev.push('\n');
                prev.push_str(code);
            }
            (Some(Block::ListItem(prev)), Block::Paragraph(p)) if !ends_sentence(prev) || p.chars().next().map(|c| c.is_lowercase()).unwrap_or(false) => {
                join_prose(prev, p);
            }
            _ => blocks.push(ev.block),
        }
    }
    blocks
}

fn ends_sentence(s: &str) -> bool {
    let t = s.trim_end_matches(['"', '\'', ')', ']', '’']);
    t.ends_with('.') || t.ends_with('?') || t.ends_with('!') || t.ends_with(':') || t.ends_with(';')
}

fn join_prose(prev: &mut String, next: &str) {
    let trimmed = next.trim_start();
    if prev.ends_with('-') && !prev.ends_with(" -") {
        let before = &prev[..prev.len() - 1];
        let last_word = before.rsplit([' ', '\n']).next().unwrap_or("");
        let first_next = trimmed.split_whitespace().next().unwrap_or("");
        let is_url_or_code = last_word.contains('/') || last_word.contains('\\') || last_word.contains('_');
        if !is_url_or_code && last_word.chars().any(|c| c.is_alphabetic()) && trimmed.chars().next().map(|c| c.is_lowercase()).unwrap_or(false) && !first_next.contains('(') {
            prev.truncate(prev.len() - 1);
            prev.push_str(trimmed);
            return;
        }
    }
    if !prev.ends_with(char::is_whitespace) {
        prev.push(' ');
    }
    prev.push_str(trimmed);
}

fn render_chapter(chapter_title: &str, blocks: &[Block]) -> String {
    let mut out = format!("# {chapter_title}\n\n");
    let mut para = String::new();
    let mut in_code = false;
    let title_norm = normalize_running(chapter_title);

    let flush = |out: &mut String, para: &mut String| {
        if !para.trim().is_empty() {
            out.push_str(para.trim());
            out.push_str("\n\n");
            para.clear();
        }
    };

    for (i, block) in blocks.iter().enumerate() {
        match block {
            Block::Heading { level, text } => {
                if i < 2 && normalize_running(text) == title_norm {
                    continue;
                }
                flush(&mut out, &mut para);
                if in_code {
                    out.push_str("```\n\n");
                    in_code = false;
                }
                let hashes = "#".repeat((*level).max(2).min(4));
                out.push_str(&format!("{hashes} {text}\n\n"));
            }
            Block::Code(code) => {
                flush(&mut out, &mut para);
                if !in_code {
                    out.push_str("```text\n");
                    in_code = true;
                }
                out.push_str(code);
                out.push('\n');
            }
            Block::ListItem(item) => {
                flush(&mut out, &mut para);
                if in_code {
                    out.push_str("```\n\n");
                    in_code = false;
                }
                let cleaned = Regex::new(r"^[•◦▪·]\s+").unwrap().replace(item, "- ");
                out.push_str(&format!("{cleaned}\n"));
            }
            Block::Image(path) => {
                flush(&mut out, &mut para);
                if in_code {
                    out.push_str("```\n\n");
                    in_code = false;
                }
                out.push_str(&format!("![]({path})\n\n"));
            }
            Block::Paragraph(p) => {
                if in_code {
                    out.push_str("```\n\n");
                    in_code = false;
                }
                if p.starts_with('`') && p.ends_with('`') && !p[1..p.len() - 1].contains('`') && p.len() < 120 {
                    out.push_str(&format!("`{p}`\n\n"));
                    continue;
                }
                if !para.is_empty() && is_caption(p) {
                    flush(&mut out, &mut para);
                    out.push_str(&format!("*{p}*\n\n"));
                    continue;
                }
                if para.is_empty() && out.ends_with('\n') && !out.ends_with("\n\n") {
                    out.push('\n');
                }
                if para.is_empty() {
                    para.push_str(p);
                } else {
                    join_prose(&mut para, p);
                }
                if ends_sentence(p) {
                    flush(&mut out, &mut para);
                }
            }
        }
    }
    flush(&mut out, &mut para);
    if in_code {
        out.push_str("```\n\n");
    }
    out
}

fn block_raw_text(b: &Block) -> String {
    match b {
        Block::Heading { text, .. } => format!("## {text}"),
        Block::Paragraph(p) | Block::ListItem(p) => p.clone(),
        Block::Code(c) => format!("```\n{c}\n```"),
        Block::Image(path) => format!("![]({path})"),
    }
}

fn cleanup_prompt(book_title: &str) -> String {
    format!(
        "You are cleaning up raw text extracted from a born-digital PDF of \"{book_title}\".\n\
         Convert it into clean, valid Markdown for an mdBook chapter. Rules:\n\
         1. Preserve every sentence and all technical details. Do NOT summarize or rewrite.\n\
         2. Merge broken lines into flowing paragraphs. Fix hyphenation across line breaks (e.g. `mem- ory` -> `memory`).\n\
         3. Identify code listings and terminal commands: wrap them in fenced code blocks with the right language tag (```rust, ```c, ```solidity, ```bash, ```text). Remove listing line numbers. Fix indentation.\n\
         4. Convert section headings to `##` / `###`, bullet lists to `- `, and tables to Markdown tables.\n\
         5. Replace garbled ASCII diagrams with `> [Diagram omitted — see the PDF]` keeping the figure caption if present. Keep `![](images/...)` image references in place.\n\
         6. Keep inline identifiers in backticks. Keep URLs and Markdown links intact.\n\
         7. Do NOT output a top-level `# ` heading (the chapter title is already set). Output ONLY Markdown."
    )
}

fn cleanup_with_llm(
    client: &translator::Client,
    system: &str,
    raw: &str,
    tokens: &mut usize,
) -> Result<String, String> {
    const CHUNK: usize = 14_000;
    if raw.len() <= CHUNK {
        let (text, t) = client.chat(system, raw)?;
        *tokens += t;
        return Ok(strip_code_fence_wrapper(&text));
    }
    let mut out = String::new();
    let mut start = 0;
    while start < raw.len() {
        let mut end = (start + CHUNK).min(raw.len());
        while !raw.is_char_boundary(end) {
            end -= 1;
        }
        if end < raw.len() {
            if let Some(nl) = raw[start..end].rfind("\n\n") {
                end = start + nl;
            }
        }
        let part = &raw[start..end];
        let (text, t) = client.chat(system, part)?;
        *tokens += t;
        out.push_str(strip_code_fence_wrapper(&text).trim());
        out.push_str("\n\n");
        start = end;
    }
    Ok(out)
}

fn strip_code_fence_wrapper(s: &str) -> String {
    let t = s.trim();
    if t.starts_with("```markdown\n") && t.ends_with("```") {
        return t["```markdown\n".len()..t.len() - 3].to_string();
    }
    if t.starts_with("```md\n") && t.ends_with("```") {
        return t["```md\n".len()..t.len() - 3].to_string();
    }
    t.to_string()
}

#[derive(Debug, Clone)]
struct ChapterRange {
    title: String,
    start_page: usize,
    end_page: usize,
}

fn chapter_ranges(toc: &[TocType], pages: &[RawPage], page_filter: Option<(u32, u32)>) -> Vec<ChapterRange> {
    let first_page = pages.first().map(|p| p.number as usize).unwrap_or(1);
    let last_page = pages.last().map(|p| p.number as usize).unwrap_or(1);
    let (from, to) = page_filter.map(|(a, b)| (a as usize, b as usize)).unwrap_or((first_page, last_page));

    let has_parts = toc.iter().any(|t| t.level == 1 && is_part_title(&t.title));
    let mut anchors: Vec<(usize, String)> = Vec::new();
    for entry in toc {
        let is_chapter = if has_parts {
            (entry.level == 1 && !is_part_title(&entry.title)) || (entry.level == 2 && !is_front_back_matter(&entry.title))
        } else {
            entry.level == 1 && !is_front_back_matter(&entry.title)
        };
        if is_chapter && entry.page >= 1 {
            anchors.push((entry.page, clean_title(&entry.title)));
        }
    }
    anchors.sort_by_key(|(p, _)| *p);
    anchors.dedup_by_key(|(p, _)| *p);

    if anchors.is_empty() {
        return detect_chapters_from_headings(pages);
    }

    let mut ranges = Vec::new();
    for i in 0..anchors.len() {
        let start = anchors[i].0;
        let end = anchors.get(i + 1).map(|(p, _)| p.saturating_sub(1)).unwrap_or(to);
        let clamped_start = start.max(from);
        let clamped_end = end.min(to);
        if clamped_start <= clamped_end && clamped_start <= last_page && end >= from {
            ranges.push(ChapterRange {
                title: anchors[i].1.clone(),
                start_page: clamped_start,
                end_page: clamped_end,
            });
        }
    }
    ranges
}

fn is_part_title(title: &str) -> bool {
    Regex::new(r"(?i)^part\s+([ivxlcdm]+|\d+)\b").unwrap().is_match(title.trim())
}

fn is_front_back_matter(title: &str) -> bool {
    Regex::new(r"(?i)^(?:contents|table of contents|index)\b")
        .unwrap()
        .is_match(title.trim())
}

fn clean_title(title: &str) -> String {
    let t = title.trim();
    let re = Regex::new(r"(?i)^chapter\s+\d+\s*[:\-—.]?\s*").unwrap();
    let stripped = re.replace(t, "");
    if stripped.is_empty() { t.to_string() } else { stripped.to_string() }
}

fn detect_chapters_from_headings(pages: &[RawPage]) -> Vec<ChapterRange> {
    let fonts = HashMap::new();
    let re = Regex::new(r"(?i)^(?:chapter|глава)\s+(\d+)\b").unwrap();
    let mut found = Vec::new();
    for page in pages {
        for line in group_lines(page, &fonts, 12.0) {
            let text = line_plain_text(&line);
            if re.is_match(&text) && text.len() < 100 {
                found.push((page.number as usize, clean_title(&text)));
                break;
            }
        }
    }
    let last_page = pages.last().map(|p| p.number as usize).unwrap_or(1);
    if found.is_empty() {
        return vec![ChapterRange { title: "Full Text".into(), start_page: 1, end_page: last_page }];
    }
    let mut ranges = Vec::new();
    for i in 0..found.len() {
        let end = found.get(i + 1).map(|(p, _)| p.saturating_sub(1)).unwrap_or(last_page);
        ranges.push(ChapterRange { title: found[i].1.clone(), start_page: found[i].0, end_page: end.max(found[i].0) });
    }
    ranges
}

fn slugify(title: &str, fallback_idx: usize) -> String {
    let re = Regex::new(r"[^a-z0-9]+").unwrap();
    let slug = re.replace_all(&title.to_lowercase(), "-").trim_matches('-').to_string();
    if slug.is_empty() {
        format!("ch{fallback_idx:02}")
    } else if slug.len() > 60 {
        slug[..60].trim_matches('-').to_string()
    } else {
        slug
    }
}

fn write_book_toml(out: &Path, title: &str) -> Result<(), String> {
    let escaped = title.replace('\\', "\\\\").replace('"', "\\\"");
    let toml = format!(
        "[book]\ntitle = \"{escaped}\"\nlanguage = \"en\"\nsrc = \"src\"\n\n\
         [preprocessor.gettext]\nafter = [\"links\"]\npo-dir = \"po\"\n\n\
         [output.html]\ndefault-theme = \"light\"\n"
    );
    std::fs::write(out.join("book.toml"), toml).map_err(|e| e.to_string())
}

fn write_summary(src_dir: &Path, rows: &[(String, String)]) -> Result<(), String> {
    let mut s = String::from("# Summary\n\n");
    for (file, title) in rows {
        s.push_str(&format!("- [{}]({file})\n", title.replace('[', "\\[").replace(']', "\\]")));
    }
    std::fs::write(src_dir.join("SUMMARY.md"), s).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pdf_xml_and_preserves_code_and_links() {
        let xml = r##"<?xml version="1.0" encoding="UTF-8"?>
<pdf2xml>
 <page number="1" height="1000" width="800">
  <fontspec id="0" size="12" family="ABCDEF+Serif"/>
  <fontspec id="1" size="12" family="ABCDEF+Mono"/>
  <fontspec id="2" size="18" family="ABCDEF+Bold"/>
  <text top="20" left="50" width="200" height="14" font="0">My Book — Page 1</text>
  <text top="80" left="50" width="200" height="20" font="2"><b>1.1 Getting Started</b></text>
  <text top="120" left="50" width="30" height="14" font="0">Call</text>
  <text top="120" left="85" width="36" height="14" font="1"><a href="https://example.com/f">foo()</a></text>
  <text top="120" left="126" width="30" height="14" font="0">now.</text>
  <text top="160" left="50" width="77" height="14" font="1">fn main() {</text>
  <text top="180" left="78" width="105" height="14" font="1">println!(&quot;hi&quot;);</text>
  <text top="200" left="50" width="7" height="14" font="1">}</text>
 </page>
</pdf2xml>"##;
        let (pages, fonts) = parse_xml(xml).unwrap();
        let blocks = page_to_blocks(&pages[0], &fonts, 12.0);
        let dbg = format!("{blocks:#?}");
        assert!(blocks.iter().any(|b| matches!(b, Block::Heading { level: 2, text } if text == "1.1 Getting Started")), "{dbg}");
        assert!(blocks.iter().any(|b| matches!(b, Block::Paragraph(p) if p.contains("[`foo()`](https://example.com/f)"))), "{dbg}");
        assert!(blocks.iter().any(|b| matches!(b, Block::Code(c) if c == "fn main() {\n    println!(\"hi\");\n}")), "{dbg}");
    }

    #[test]
    fn dehyphenates_and_joins_paragraphs_across_pages() {
        let mut p = "The mem-".to_string();
        join_prose(&mut p, "ory allocator works.");
        assert_eq!(p, "The memory allocator works.");
        let mut p2 = "Call foo(".to_string();
        join_prose(&mut p2, "bar);");
        assert_eq!(p2, "Call foo( bar);");
    }

    #[test]
    fn strips_sequential_listing_numbers() {
        let mut fonts = HashMap::new();
        let (fid, f) = FontSpec::from_raw("0", "ABCDEF+Mono", 10.0);
        fonts.insert(fid, f);
        let char_w = 6.0;
        let mut lines = Vec::new();
        for (i, (indent_cols, text)) in [(0, "struct {"), (4, "int a = 1;"), (4, "int b = 2;"), (0, "};")].iter().enumerate() {
            let num_left = 100.0;
            let code_left = 200.0 + *indent_cols as f32 * char_w;
            lines.push(VisualLine {
                top: 100.0 + i as f32 * 14.0,
                spans: vec![
                    Span { top: 100.0, left: num_left, width: 18.0, font: 0, text: (114 + i).to_string(), link: None },
                    Span { top: 100.0, left: code_left, width: text.len() as f32 * char_w, font: 0, text: text.to_string(), link: None },
                ],
            });
        }
        strip_listing_line_numbers(&mut lines, &fonts);
        let code = render_code_line(&lines[1], 200.0, char_w);
        assert_eq!(code, "    int a = 1;");
        assert_eq!(lines[0].spans.len(), 1);
    }

    #[test]
    fn code_without_line_numbers_does_not_loop() {
        let mut fonts = HashMap::new();
        let (fid, f) = FontSpec::from_raw("0", "CourierNew", 12.0);
        fonts.insert(fid, f);
        let lines = vec![
            VisualLine { top: 10.0, spans: vec![
                Span { top: 10.0, left: 50.0, width: 30.0, font: 0, text: "fn".into(), link: None },
                Span { top: 10.0, left: 85.0, width: 40.0, font: 0, text: "main".into(), link: None },
            ] },
            VisualLine { top: 24.0, spans: vec![
                Span { top: 24.0, left: 50.0, width: 10.0, font: 0, text: "}".into(), link: None },
                Span { top: 24.0, left: 65.0, width: 20.0, font: 0, text: "//".into(), link: None },
            ] },
        ];
        let mut copy = lines;
        strip_listing_line_numbers(&mut copy, &fonts);
        assert_eq!(copy[0].spans.len(), 2);
    }

    #[test]
    fn normalizes_running_headers() {
        assert_eq!(normalize_running("The Linux Book 42"), normalize_running("The Linux Book 7"));
        assert_eq!(normalize_running("45 | P a g e"), normalize_running("46 | P a g e"));
    }
}
