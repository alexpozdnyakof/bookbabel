mod extract;
mod format;
mod glossary;
mod import;
mod po;
mod restoration;
mod translator;
mod tts;
mod voice;

use clap::{Args as ClapArgs, Parser, Subcommand};
use std::path::Path;
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "bookbabel",
    version,
    about = "Translate and narrate technical books (mdBook + AsciiDoc) via gettext and any OpenAI-compatible LLM API"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Extract translatable segments from a book into a gettext POT catalog
    Extract(ExtractArgs),
    /// Render a translated static site for one language
    Build(BuildArgs),
    /// List segment IDs (for restorations/<lang>.toml) from a PO catalog
    Segments(SegmentsArgs),
    /// Translate a PO catalog in place
    Translate(TranslateArgs),
    /// Generate glossary TOML files from a POT/PO catalog (review before use!)
    Glossary(GlossaryArgs),
    /// Generate an audiobook from a PO/POT catalog (TTS + code narration)
    Voice(VoiceArgs),
    /// Import a born-digital PDF into a new mdBook project (requires Poppler)
    Import(ImportArgs),
}

#[derive(ClapArgs)]
struct FormatArgs {
    /// Book source directory (used for format auto-detection and timelines)
    #[arg(long, default_value = ".")]
    src: String,

    /// Book format: auto-detected from book.toml or *.adoc
    #[arg(long, default_value = "auto", value_name = "auto|mdbook|asciidoc")]
    format: String,
}

#[derive(ClapArgs)]
struct ExtractArgs {
    /// Book source directory
    #[arg(long, default_value = ".")]
    src: String,

    /// Output POT file
    #[arg(long, default_value = "po/messages.pot")]
    out: String,

    /// Book format: auto-detected from book.toml or *.adoc
    #[arg(long, default_value = "auto", value_name = "auto|mdbook|asciidoc")]
    format: String,
}

#[derive(ClapArgs)]
struct BuildArgs {
    /// Target language code, e.g. "ru"
    #[arg(long)]
    lang: String,

    /// Book source directory
    #[arg(long, default_value = ".")]
    src: String,

    /// Directory containing messages.pot and <lang>.po
    #[arg(long, default_value = "po")]
    po_dir: String,

    /// Output directory for the rendered site
    #[arg(long)]
    out: String,

    /// Book format: auto-detected from book.toml or *.adoc
    #[arg(long, default_value = "auto", value_name = "auto|mdbook|asciidoc")]
    format: String,

    /// TOML file with text restorations (updated passages + reasons)
    #[arg(long)]
    restorations: Option<String>,

    /// Output directory for the pristine original build (default: <out>/../original/<lang>)
    #[arg(long)]
    original_out: Option<String>,
}

#[derive(ClapArgs)]
struct SegmentsArgs {
    /// PO or POT file to inspect
    #[arg(long)]
    po: String,

    /// Only segments from this chapter slug (e.g. "04_node_client")
    #[arg(long)]
    chapter: Option<String>,

    /// Case-insensitive substring filter on msgid/msgstr
    #[arg(long)]
    grep: Option<String>,
}

#[derive(ClapArgs)]
struct ImportArgs {
    /// Path to the source PDF file
    #[arg(long = "from")]
    pdf: String,

    /// Output directory for the new mdBook project
    #[arg(long)]
    out: String,

    /// Book title (defaults to PDF metadata title or file name)
    #[arg(long)]
    title: Option<String>,

    /// Only import a page range, e.g. "20-60" (for quick tests)
    #[arg(long, value_name = "FROM-TO")]
    pages: Option<String>,

    /// Import at most N chapters
    #[arg(long, default_value_t = 0)]
    limit: usize,

    /// Copy extracted images into src/images/ and reference them in Markdown
    #[arg(long)]
    extract_images: bool,

    /// Clean up paragraphs, code fences and tables via the LLM
    #[arg(long)]
    llm_cleanup: bool,

    #[command(flatten)]
    api: ApiArgs,
}

#[derive(ClapArgs)]
struct ApiArgs {
    /// Model name
    #[arg(long, default_value = "gpt-4o-mini")]
    model: String,

    /// OpenAI-compatible API base URL
    #[arg(long, default_value = "https://api.openai.com/v1")]
    base_url: String,

    /// Reasoning effort (xAI/Grok-style APIs)
    #[arg(long, value_name = "low|medium|high")]
    reasoning_effort: Option<String>,
}

#[derive(ClapArgs)]
struct TranslateArgs {
    /// PO file to translate (modified in place)
    #[arg(long)]
    po: String,

    /// Target language name, e.g. "Russian", "Chinese"
    #[arg(long)]
    lang: String,

    /// Glossary TOML file: flat map "english term" = "translation"
    #[arg(long)]
    glossary: Option<String>,

    /// Book title used in the system prompt
    #[arg(long, default_value = "a technical book")]
    book_title: String,

    /// Also translate fuzzy segments
    #[arg(long)]
    include_fuzzy: bool,

    /// Re-translate already-translated segments (second pass)
    #[arg(long)]
    overwrite: bool,

    /// Only segments with >=N pairs of backticks (code-heavy segments)
    #[arg(long, default_value_t = 0)]
    min_backticks: u32,

    /// Segments per request (large batches improve cache hit-rate)
    #[arg(long, default_value_t = translator::BATCH_SIZE)]
    batch_size: usize,

    /// Append a stable style guide to the system prompt so requests qualify
    /// for the provider's automatic prompt caching (cached input is cheaper)
    #[arg(long)]
    cache_pad: bool,

    /// Estimate cost without calling the API
    #[arg(long)]
    estimate: bool,

    /// Price per 1M input tokens, USD
    #[arg(long, default_value_t = 2.0)]
    input_price: f64,

    /// Price per 1M output tokens, USD
    #[arg(long, default_value_t = 6.0)]
    output_price: f64,

    /// Max segments to translate this run (0 = no limit)
    #[arg(long, default_value_t = 0)]
    limit: usize,

    #[command(flatten)]
    fmt: FormatArgs,

    #[command(flatten)]
    api: ApiArgs,
}

#[derive(ClapArgs)]
struct GlossaryArgs {
    /// POT or PO file to extract terms from
    #[arg(long)]
    pot: String,

    /// Target languages as code:Name pairs, e.g. "ru:Russian,ja:Japanese"
    #[arg(long)]
    langs: String,

    /// Output directory for glossary.<code>.toml files
    #[arg(long, default_value = "glossaries")]
    out: String,

    /// Book title used in prompts
    #[arg(long, default_value = "a technical book")]
    book_title: String,

    /// Add deterministic n-gram frequency hints to extraction prompts
    #[arg(long)]
    freq_hint: bool,

    #[command(flatten)]
    fmt: FormatArgs,

    #[command(flatten)]
    api: ApiArgs,
}

#[derive(ClapArgs)]
struct VoiceArgs {
    /// PO or POT file (translated msgstr is spoken when present, else msgid)
    #[arg(long)]
    po: String,

    /// BCP-47 language code for TTS, e.g. "en", "ru"
    #[arg(long)]
    lang_code: String,

    /// Language name for narrator prompts, e.g. "English"
    #[arg(long)]
    lang: String,

    /// Book title used in narrator prompts
    #[arg(long, default_value = "a technical book")]
    book_title: String,

    /// Glossary TOML for the code narrator
    #[arg(long)]
    glossary: Option<String>,

    /// TTS voice id (Grok: eve, ara, rex, sal, leo)
    #[arg(long, default_value = "sal")]
    voice: String,

    /// TTS model name
    #[arg(long, default_value = "grok-tts")]
    tts_model: String,

    /// TTS API base URL
    #[arg(long, default_value = "https://api.x.ai/v1")]
    tts_base_url: String,

    /// Code block handling
    #[arg(long, default_value = "narrate", value_name = "narrate|announce|skip")]
    code_mode: String,

    /// Only this chapter slug, e.g. "chapter_9"
    #[arg(long)]
    chapter: Option<String>,

    /// Max TTS requests this run (0 = no limit) — for demos
    #[arg(long, default_value_t = 0)]
    limit: usize,

    /// Output directory
    #[arg(long, default_value = "audio")]
    out: String,

    /// MP3 bitrate for chapter files
    #[arg(long, default_value = "64k")]
    bitrate: String,

    /// Estimate cost without calling APIs
    #[arg(long)]
    estimate: bool,

    /// $ per 1M TTS characters (for --estimate and the final report)
    #[arg(long, default_value_t = 4.2)]
    tts_price: f64,

    #[command(flatten)]
    fmt: FormatArgs,

    #[command(flatten)]
    api: ApiArgs,
}


fn resolve_api(api: &mut ApiArgs) -> Result<String, String> {
    if let Ok(url) = std::env::var("OPENAI_BASE_URL") {
        if api.base_url == "https://api.openai.com/v1" {
            api.base_url = url;
        }
    }
    if let Ok(model) = std::env::var("MODEL") {
        if api.model == "gpt-4o-mini" {
            api.model = model;
        }
    }
    match std::env::var("OPENAI_API_KEY") {
        Ok(k) if !k.is_empty() => Ok(k),
        _ => Err("OPENAI_API_KEY is not set".to_string()),
    }
}

fn needs_translation(entry: &po::Entry, args: &TranslateArgs) -> bool {
    if entry.msgid.trim().is_empty() {
        return false;
    }
    if entry.is_fuzzy() {
        if !args.include_fuzzy {
            return false;
        }
    } else if !entry.msgstr.is_empty() && !args.overwrite {
        return false;
    }
    if args.min_backticks > 0 {
        let pairs = entry.msgid.matches('`').count() / 2;
        if (pairs as u32) < args.min_backticks {
            return false;
        }
    }
    true
}

fn resolve_format(kind: &str, src: &str) -> Result<Box<dyn format::BookFormat>, String> {
    let k = format::FormatKind::parse(kind)?;
    k.resolve(Path::new(src))
}

fn run_extract(args: ExtractArgs) -> ExitCode {
    let fmt = match resolve_format(&args.format, &args.src) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    match fmt.extract(Path::new(&args.src), Path::new(&args.out)) {
        Ok(()) => {
            println!("extracted {} segments into {} (format: {})",
                po::parse(&std::fs::read_to_string(&args.out).unwrap_or_default())
                    .map(|c| c.entries.len())
                    .unwrap_or(0),
                args.out,
                fmt.name()
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn run_build(args: BuildArgs) -> ExitCode {
    let fmt = match resolve_format(&args.format, &args.src) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let src = Path::new(&args.src);
    let po_dir = Path::new(&args.po_dir);
    let out = Path::new(&args.out);

    let Some(rest_path) = &args.restorations else {
        return match fmt.render(src, po_dir, &args.lang, out) {
            Ok(()) => {
                println!("rendered {} site into {} (format: {})", args.lang, args.out, fmt.name());
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    };

    let set = match restoration::RestorationSet::load(Path::new(rest_path)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let po_path = po_dir.join(format!("{}.po", args.lang));
    let raw = match std::fs::read_to_string(&po_path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("cannot read {}: {e}", po_path.display());
            return ExitCode::FAILURE;
        }
    };
    let mut catalog = match po::parse(&raw) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("cannot parse {}: {e}", po_path.display());
            return ExitCode::FAILURE;
        }
    };
    let (applied, warnings) = set.apply(&mut catalog);
    for w in warnings {
        eprintln!("  warning: {w}");
    }
    if applied.is_empty() {
        eprintln!("no restorations applied — nothing to build");
        return ExitCode::FAILURE;
    }

    let original_out = args
        .original_out
        .as_deref()
        .map(|s| Path::new(s).to_path_buf())
        .unwrap_or_else(|| {
            out.parent()
                .unwrap_or_else(|| Path::new("."))
                .join("original")
                .join(&args.lang)
        });

    if let Err(e) = fmt.render(src, po_dir, &args.lang, &original_out) {
        eprintln!("original build failed: {e}");
        return ExitCode::FAILURE;
    }

    let tmp_dir = std::env::temp_dir().join(format!("bookbabel-restore-{}", std::process::id()));
    if let Err(e) = std::fs::create_dir_all(&tmp_dir) {
        eprintln!("cannot create {}: {e}", tmp_dir.display());
        return ExitCode::FAILURE;
    }
    if let Ok(rd) = std::fs::read_dir(po_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|s| s.to_str()) == Some("pot") {
                if let Some(name) = p.file_name() {
                    let _ = std::fs::copy(&p, tmp_dir.join(name));
                }
            }
        }
    }
    let tmp_po = tmp_dir.join(format!("{}.po", args.lang));
    if let Err(e) = std::fs::write(&tmp_po, po::save(&catalog)) {
        eprintln!("cannot write {}: {e}", tmp_po.display());
        return ExitCode::FAILURE;
    }
    let render_res = fmt.render(src, &tmp_dir, &args.lang, out);
    let _ = std::fs::remove_dir_all(&tmp_dir);
    if let Err(e) = render_res {
        eprintln!("restored build failed: {e}");
        return ExitCode::FAILURE;
    }

    let abs_out = format::mdbook::absolutize(out);
    let abs_orig = format::mdbook::absolutize(&original_out);
    let n_upd = restoration::annotate_site(&abs_out, &applied, &abs_orig, &args.lang, &set.labels, false).unwrap_or(0);
    let n_orig = restoration::annotate_site(&abs_orig, &applied, &abs_out, &args.lang, &set.labels, true).unwrap_or(0);
    println!(
        "rendered {} site into {} + original into {} ({} restorations, {} cross-linked)",
        args.lang,
        args.out,
        original_out.display(),
        applied.len(),
        n_upd.min(n_orig)
    );
    ExitCode::SUCCESS
}

fn run_segments(args: SegmentsArgs) -> ExitCode {
    let text = match std::fs::read_to_string(&args.po) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("cannot read {}: {e}", args.po);
            return ExitCode::FAILURE;
        }
    };
    let catalog = match po::parse(&text) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("cannot parse {}: {e}", args.po);
            return ExitCode::FAILURE;
        }
    };
    let needle = args.grep.as_deref().map(|s| s.to_lowercase());
    for e in &catalog.entries {
        if e.msgid.trim().is_empty() {
            continue;
        }
        if let Some(ch) = &args.chapter {
            let found = e.comments.iter().any(|c| c.contains(ch.as_str()));
            if !found {
                continue;
            }
        }
        if let Some(n) = &needle {
            if !e.msgid.to_lowercase().contains(n) && !e.msgstr.to_lowercase().contains(n) {
                continue;
            }
        }
        let loc = e
            .comments
            .iter()
            .find_map(|c| c.strip_prefix("#: "))
            .unwrap_or("");
        let preview: String = e.msgid.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(110).collect();
        println!("{}  {:<34} {}", restoration::segment_id(&e.msgid), loc, preview);
    }
    ExitCode::SUCCESS
}

fn run_translate(mut args: TranslateArgs) -> ExitCode {
    let fmt = match resolve_format(&args.fmt.format, &args.fmt.src) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let api_key = if args.estimate {
        String::new()
    } else {
        match resolve_api(&mut args.api) {
            Ok(k) => k,
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::FAILURE;
            }
        }
    };

    let text = match std::fs::read_to_string(&args.po) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("cannot read {}: {e}", args.po);
            return ExitCode::FAILURE;
        }
    };
    let mut catalog = match po::parse(&text) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("cannot parse {}: {e}", args.po);
            return ExitCode::FAILURE;
        }
    };

    let todo_idxs: Vec<usize> = catalog
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| needs_translation(e, &args))
        .map(|(i, _)| i)
        .collect();

    if args.estimate {
        let total_chars: usize = todo_idxs.iter().map(|&i| catalog.entries[i].msgid.len()).sum();
        let est = translator::estimate(
            total_chars,
            todo_idxs.len(),
            args.batch_size,
            args.input_price,
            args.output_price,
        );
        println!("Segments: {}", est.segments);
        println!("Input:  ~{:.0} tokens", est.input_tokens);
        println!("Output: ~{:.0} tokens", est.output_tokens);
        println!("Cost (no cache):   ~${:.2}", est.cost_plain);
        println!("Cost (cached in):  ~${:.2} (cached input $0.50/1M)", est.cost_cached);
        return ExitCode::SUCCESS;
    }

    let mut todo = todo_idxs;
    if args.limit > 0 {
        todo.truncate(args.limit);
    }
    if todo.is_empty() {
        println!("Nothing to translate — catalog is complete.");
        return ExitCode::SUCCESS;
    }

    let gloss_lines = match &args.glossary {
        Some(path) => match glossary::load(path) {
            Ok(g) => {
                println!("Glossary: {} terms from {path}", g.len());
                glossary::render_lines(&g)
            }
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::FAILURE;
            }
        },
        None => String::new(),
    };
    let system = translator::build_system_prompt(
        &args.book_title,
        &args.lang,
        fmt.markup_name(),
        &gloss_lines,
        args.cache_pad,
    );

    println!(
        "Translating {} segments in {} (model: {})",
        todo.len(),
        args.po,
        args.api.model
    );
    let client = translator::Client::new(
        &args.api.base_url,
        &api_key,
        &args.api.model,
        args.api.reasoning_effort.clone(),
    );

    let mut total_tokens = 0usize;
    let mut done = 0usize;

    for chunk_start in (0..todo.len()).step_by(args.batch_size) {
        let batch: Vec<usize> =
            todo[chunk_start..(chunk_start + args.batch_size).min(todo.len())].to_vec();
        let segments: Vec<&str> = batch.iter().map(|&i| catalog.entries[i].msgid.as_str()).collect();

        let mut results = None;
        for attempt in 1..=3 {
            match client.translate_batch(&system, &segments, &args.lang, fmt.translator_notes()) {
                Ok(r) => {
                    results = Some(r);
                    break;
                }
                Err(e) => {
                    eprintln!("  retry {attempt}/3: {e}");
                    std::thread::sleep(std::time::Duration::from_secs(10 * attempt));
                }
            }
        }
        let (results, tokens) = match results {
            Some(r) => r,
            None => {
                eprintln!("  batch skipped after 3 attempts");
                continue;
            }
        };
        total_tokens += tokens;

        for (j, &idx) in batch.iter().enumerate() {
            match results.get(&j) {
                Some(tr) if translator::validate(&*fmt, &catalog.entries[idx].msgid, tr) => {
                    catalog.entries[idx].msgstr = tr.clone();
                    catalog.entries[idx].set_fuzzy(false);
                    done += 1;
                }
                _ => {
                    let preview: String = catalog.entries[idx].msgid.chars().take(60).collect();
                    eprintln!("  skip (placeholder mismatch): {preview}...");
                }
            }
        }

        if let Err(e) = std::fs::write(&args.po, po::save(&catalog)) {
            eprintln!("cannot write {}: {e}", args.po);
            return ExitCode::FAILURE;
        }
        println!(
            "  {}/{todo_len} segments (~{total_tokens} tokens)",
            (chunk_start + args.batch_size).min(todo.len()),
            todo_len = todo.len()
        );
    }

    println!(
        "Done: translated {done}/{} segments, ~{total_tokens} tokens total.",
        todo.len()
    );
    ExitCode::SUCCESS
}

fn run_glossary(mut args: GlossaryArgs) -> ExitCode {
    let fmt = match resolve_format(&args.fmt.format, &args.fmt.src) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let api_key = match resolve_api(&mut args.api) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };

    let langs: Vec<(String, String)> = match args
        .langs
        .split(',')
        .map(|p| {
            p.split_once(':')
                .map(|(c, n)| (c.trim().to_string(), n.trim().to_string()))
                .ok_or_else(|| format!("bad --langs entry {p:?}, expected code:Name"))
        })
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(l) if !l.is_empty() => l,
        Ok(_) => {
            eprintln!("--langs is empty");
            return ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };

    let text = match std::fs::read_to_string(&args.pot) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("cannot read {}: {e}", args.pot);
            return ExitCode::FAILURE;
        }
    };
    let catalog = match po::parse(&text) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("cannot parse {}: {e}", args.pot);
            return ExitCode::FAILURE;
        }
    };
    let msgids: Vec<String> = catalog
        .entries
        .iter()
        .map(|e| e.msgid.clone())
        .filter(|m| !m.trim().is_empty())
        .collect();
    println!("Extracting glossary from {} ({} segments)", args.pot, msgids.len());

    let client = translator::Client::new(
        &args.api.base_url,
        &api_key,
        &args.api.model,
        args.api.reasoning_effort.clone(),
    );

    let generated = match extract::generate(
        &*fmt,
        &client,
        &args.book_title,
        &msgids,
        &langs,
        args.freq_hint,
    ) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("glossary generation failed: {e}");
            return ExitCode::FAILURE;
        }
    };

    if let Err(e) = std::fs::create_dir_all(&args.out) {
        eprintln!("cannot create {}: {e}", args.out);
        return ExitCode::FAILURE;
    }
    for (code, lang, g) in &generated.glossaries {
        let path = format!("{}/glossary.{}.toml", args.out, code);
        let text = glossary::to_toml(g, lang, &args.book_title, &args.api.model);
        if let Err(e) = std::fs::write(&path, text) {
            eprintln!("cannot write {path}: {e}");
            return ExitCode::FAILURE;
        }
        println!("wrote {path} ({} terms)", g.len());
    }

    println!(
        "Done: {} terms, ~{} tokens total.",
        generated.term_count, generated.total_tokens
    );
    println!("REVIEW the files before translating — LLM-generated terminology needs a human pass.");
    ExitCode::SUCCESS
}

fn ffprobe_duration(path: &str) -> Option<f64> {
    let out = std::process::Command::new("ffprobe")
        .args([
            "-v", "error",
            "-show_entries", "format=duration",
            "-of", "default=noprint_wrappers=1:nokey=1",
            path,
        ])
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

fn run_voice(mut args: VoiceArgs) -> ExitCode {
    let fmt = match resolve_format(&args.fmt.format, &args.fmt.src) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let api_key = if args.estimate {
        String::new()
    } else {
        match resolve_api(&mut args.api) {
            Ok(k) => k,
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::FAILURE;
            }
        }
    };
    for tool in ["ffmpeg", "ffprobe"] {
        if std::process::Command::new(tool)
            .arg("-version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_err()
        {
            eprintln!("{tool} not found — install ffmpeg first");
            return ExitCode::FAILURE;
        }
    }
    let code_mode = match args.code_mode.as_str() {
        "narrate" => voice::CodeMode::Narrate,
        "announce" => voice::CodeMode::Announce,
        "skip" => voice::CodeMode::Skip,
        other => {
            eprintln!("bad --code-mode {other:?}, expected narrate|announce|skip");
            return ExitCode::FAILURE;
        }
    };

    let text = match std::fs::read_to_string(&args.po) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("cannot read {}: {e}", args.po);
            return ExitCode::FAILURE;
        }
    };
    let catalog = match po::parse(&text) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("cannot parse {}: {e}", args.po);
            return ExitCode::FAILURE;
        }
    };

    let mut chapters = fmt.build_chapters(
        Path::new(&args.fmt.src),
        &catalog,
        code_mode,
        args.chapter.as_deref(),
    );
    let n_items: usize = chapters.iter().map(|c| c.items.len()).sum();
    if chapters.is_empty() || n_items == 0 {
        println!("Nothing to voice.");
        return ExitCode::SUCCESS;
    }

    if args.estimate {
        let speech_chars: usize = chapters
            .iter()
            .flat_map(|c| &c.items)
            .map(|i| match i {
                voice::Item::Speak(s) => s.text.len(),
                voice::Item::PendingCode { announce, .. } => announce.len() + 200, // ~narration
            })
            .sum();
        let n_code: usize = chapters
            .iter()
            .flat_map(|c| &c.items)
            .filter(|i| matches!(i, voice::Item::PendingCode { .. }))
            .count();
        let tts_cost = speech_chars as f64 / 1e6 * args.tts_price;
        let narr_cost = n_code as f64 * 800.0 / 1e6 * 2.0 + n_code as f64 * 200.0 / 1e6 * 6.0;
        println!("Chapters:  {}", chapters.len());
        println!("Items:     {n_items} ({n_code} code listings to narrate)");
        println!("TTS chars: ~{speech_chars}");
        println!("TTS cost:      ~${tts_cost:.2} (at ${:.2}/1M chars)", args.tts_price);
        println!("Narrator cost: ~${narr_cost:.2}");
        return ExitCode::SUCCESS;
    }

    let cache_dir = format!("{}/.cache", args.out);
    if let Err(e) = std::fs::create_dir_all(&cache_dir) {
        eprintln!("cannot create {cache_dir}: {e}");
        return ExitCode::FAILURE;
    }

    // Resolve code narrations via LLM (in place, order preserved).
    if code_mode == voice::CodeMode::Narrate {
        let gloss_lines = match &args.glossary {
            Some(path) => match glossary::load(path) {
                Ok(g) => glossary::render_lines(&g),
                Err(e) => {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
            },
            None => String::new(),
        };
        let narrator = translator::Client::new(
            &args.api.base_url,
            &api_key,
            &args.api.model,
            args.api.reasoning_effort.clone(),
        );
        let system = voice::narrator_prompt(&args.lang, &gloss_lines);
        let mut n_narrated = 0usize;
        let mut narr_tokens = 0usize;
        for ch in &mut chapters {
            for item in &mut ch.items {
                if let voice::Item::PendingCode { code, announce } = item {
                    // narrations are cached by code+model+lang: re-runs after
                    // an interrupted build don't re-spend LLM tokens
                    let nkey = tts::cache_key(code, "narrator", &args.api.model, &args.lang);
                    let npath = format!("{cache_dir}/narr-{nkey}.txt");
                    let spoken = match std::fs::read_to_string(&npath) {
                        Ok(cached) if !cached.trim().is_empty() => cached,
                        _ => {
                            let user = voice::narrator_user(&args.book_title, code);
                            match narrator.chat(&system, &user) {
                                Ok((text, tokens)) => {
                                    narr_tokens += tokens;
                                    let t = text.trim().to_string();
                                    std::fs::write(&npath, &t).ok();
                                    t
                                }
                                Err(e) => {
                                    eprintln!("  narrator failed ({e}), falling back to announce");
                                    announce.clone()
                                }
                            }
                        }
                    };
                    *item = voice::Item::Speak(voice::SpeechItem {
                        text: spoken,
                        pause_ms: 600,
                        narrated: true,
                    });
                    n_narrated += 1;
                    if n_narrated % 20 == 0 {
                        println!("  narrated {n_narrated} code listings (~{narr_tokens} tokens)");
                    }
                }
            }
        }
        println!("Narrated {n_narrated} code listings (~{narr_tokens} LLM tokens)");
    }

    // Collect speakable items in order; apply --limit.
    let tts = tts::TtsClient::new(
        &args.tts_base_url,
        &api_key,
        &args.tts_model,
        &args.voice,
        &args.lang_code,
    );
    let out_dir = format!("{}/{}", args.out, args.lang_code);
    if let Err(e) = std::fs::create_dir_all(&out_dir) {
        eprintln!("cannot create {out_dir}: {e}");
        return ExitCode::FAILURE;
    }

    // silence files per distinct pause value
    let mut silences: std::collections::HashMap<u32, String> = std::collections::HashMap::new();
    for &ms in chapters
        .iter()
        .flat_map(|c| &c.items)
        .filter_map(|i| match i {
            voice::Item::Speak(s) => Some(s.pause_ms),
            _ => None,
        })
        .collect::<std::collections::BTreeSet<_>>()
        .iter()
    {
        let path = format!("{cache_dir}/silence-{ms}.mp3");
        if !std::path::Path::new(&path).exists() {
            let status = std::process::Command::new("ffmpeg")
                .args([
                    "-y", "-v", "error",
                    "-f", "lavfi",
                    "-i", "anullsrc=r=44100:cl=mono",
                    "-t", &format!("{:.3}", ms as f64 / 1000.0),
                    path.as_str(),
                ])
                .status();
            if !matches!(status, Ok(s) if s.success()) {
                eprintln!("ffmpeg failed to generate silence");
                return ExitCode::FAILURE;
            }
        }
        silences.insert(ms, path);
    }

    let mut total_chars = 0usize;
    let mut synth_count = 0usize;
    let mut cache_hits = 0usize;
    let mut budget = if args.limit > 0 { args.limit } else { usize::MAX };
    let mut manifest: Vec<serde_json::Value> = Vec::new();

    'chapters: for (idx, ch) in chapters.iter().enumerate() {
        let mut concat_lines: Vec<String> = Vec::new();
        let mut items_done = 0usize;

        for item in &ch.items {
            let voice::Item::Speak(s) = item else { continue };
            for piece in tts::split_for_tts(&s.text) {
                if budget == 0 {
                    println!("--limit reached, stopping (chapters already built are kept)");
                    break 'chapters;
                }
                let key = tts::cache_key(&piece, &args.voice, &args.tts_model, &args.lang_code);
                let path = format!("{cache_dir}/{key}.mp3");
                if std::path::Path::new(&path).exists() {
                    cache_hits += 1;
                } else {
                    let mut bytes = None;
                    for attempt in 1..=3 {
                        match tts.synthesize(&piece) {
                            Ok(b) => {
                                bytes = Some(b);
                                break;
                            }
                            Err(e) => {
                                eprintln!("  tts retry {attempt}/3: {e}");
                                std::thread::sleep(std::time::Duration::from_secs(5 * attempt));
                            }
                        }
                    }
                    let Some(b) = bytes else {
                        eprintln!("  tts failed after 3 attempts, item skipped");
                        continue;
                    };
                    if let Err(e) = std::fs::write(&path, b) {
                        eprintln!("cannot write {path}: {e}");
                        return ExitCode::FAILURE;
                    }
                    total_chars += piece.len();
                    synth_count += 1;
                    if synth_count % 25 == 0 {
                        println!("  synthesized {synth_count} segments (~{total_chars} chars)");
                    }
                    budget = budget.saturating_sub(1);
                }
                let abs = std::fs::canonicalize(&path)
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| path.clone());
                concat_lines.push(format!("file '{abs}'"));
            }
            if let Some(sil) = silences.get(&s.pause_ms) {
                let abs = std::fs::canonicalize(sil)
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| sil.clone());
                concat_lines.push(format!("file '{abs}'"));
            }
            items_done += 1;
        }

        if concat_lines.is_empty() {
            continue;
        }
        let list_path = format!("{cache_dir}/concat-{}.txt", ch.slug);
        if let Err(e) = std::fs::write(&list_path, concat_lines.join("\n")) {
            eprintln!("cannot write {list_path}: {e}");
            return ExitCode::FAILURE;
        }
        let out_file = format!("{out_dir}/{}.mp3", ch.slug);
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-y", "-v", "error",
                "-f", "concat", "-safe", "0",
                "-i", list_path.as_str(),
                "-ac", "1", "-ar", "44100",
                "-b:a", args.bitrate.as_str(),
                out_file.as_str(),
            ])
            .status();
        if !matches!(status, Ok(s) if s.success()) {
            eprintln!("ffmpeg concat failed for {}", ch.slug);
            return ExitCode::FAILURE;
        }
        let duration = ffprobe_duration(&out_file).unwrap_or(0.0);
        println!(
            "chapter {} ({}): {:.1} min, {} items",
            idx + 1,
            ch.slug,
            duration / 60.0,
            items_done
        );
        manifest.push(serde_json::json!({
            "slug": ch.slug,
            "title": ch.title,
            "file": format!("{}.mp3", ch.slug),
            "duration_s": duration.round() as u64,
            "voice": args.voice,
            "model": args.tts_model,
            "language": args.lang_code,
        }));
    }

    let manifest_path = format!("{out_dir}/manifest.json");
    if let Err(e) = std::fs::write(
        &manifest_path,
        serde_json::to_string_pretty(&manifest).unwrap_or_default(),
    ) {
        eprintln!("cannot write {manifest_path}: {e}");
        return ExitCode::FAILURE;
    }

    let narrated_total: usize = chapters
        .iter()
        .flat_map(|c| &c.items)
        .filter(|i| matches!(i, voice::Item::Speak(s) if s.narrated))
        .count();
    let cost = total_chars as f64 / 1e6 * args.tts_price;
    println!(
        "Done: {} chapters, {} synthesized + {} cache hits ({} narrated listings), ~{total_chars} TTS chars (~${cost:.2}).",
        manifest.len(),
        synth_count,
        cache_hits,
        narrated_total
    );
    ExitCode::SUCCESS
}

fn run_import(mut args: ImportArgs) -> ExitCode {
    let parsed_pages: Option<Result<(u32, u32), String>> = args.pages.as_deref().map(|s| {
        let (a, b) = s.split_once('-').ok_or_else(|| format!("bad --pages {s:?}, expected FROM-TO"))?;
        Ok((
            a.trim().parse::<u32>().map_err(|_| format!("bad start page in {s:?}"))?,
            b.trim().parse::<u32>().map_err(|_| format!("bad end page in {s:?}"))?,
        ))
    });
    let pages = match parsed_pages {
        Some(Ok(r)) => Some(r),
        Some(Err(e)) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
        None => None,
    };

    let llm_client = if args.llm_cleanup {
        match resolve_api(&mut args.api) {
            Ok(key) => Some(translator::Client::new(
                &args.api.base_url,
                &key,
                &args.api.model,
                args.api.reasoning_effort.clone(),
            )),
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };

    let opts = import::Options {
        pdf: args.pdf.clone().into(),
        out: args.out.clone().into(),
        title: args.title,
        pages,
        limit: args.limit,
        extract_images: args.extract_images,
        llm_cleanup: args.llm_cleanup,
    };

    match import::run(&opts, llm_client.as_ref()) {
        Ok(summary) => {
            println!(
                "Imported {} chapters ({} pages, {} images) into {} (~{} LLM tokens)",
                summary.chapters,
                summary.pages,
                summary.images,
                args.out,
                summary.llm_tokens
            );
            println!("Next: bookbabel extract --src {}", args.out);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    dotenvy::dotenv().ok();
    match Cli::parse().cmd {
        Cmd::Extract(args) => run_extract(args),
        Cmd::Build(args) => run_build(args),
        Cmd::Segments(args) => run_segments(args),
        Cmd::Translate(args) => run_translate(args),
        Cmd::Glossary(args) => run_glossary(args),
        Cmd::Voice(args) => run_voice(args),
        Cmd::Import(args) => run_import(args),
    }
}
