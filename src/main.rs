mod glossary;
mod po;
mod translator;

use clap::Parser;
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "bookbabel",
    about = "Translate gettext PO catalogs (e.g. mdBook books) with any OpenAI-compatible LLM API"
)]
struct Args {
    /// PO file to translate (modified in place)
    #[arg(long)]
    po: String,

    /// Target language name, e.g. "Russian", "Chinese"
    #[arg(long)]
    lang: String,

    /// Model name
    #[arg(long, default_value = "gpt-4o-mini")]
    model: String,

    /// OpenAI-compatible API base URL
    #[arg(long, default_value = "https://api.openai.com/v1")]
    base_url: String,

    /// Also translate fuzzy segments
    #[arg(long)]
    include_fuzzy: bool,

    /// Re-translate already-translated segments (second pass)
    #[arg(long)]
    overwrite: bool,

    /// Only segments with >=N pairs of backticks (code-heavy segments)
    #[arg(long, default_value_t = 0)]
    min_backticks: u32,

    /// Reasoning effort (xAI/Grok-style APIs)
    #[arg(long, value_name = "low|medium|high")]
    reasoning_effort: Option<String>,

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
}

fn needs_translation(entry: &po::Entry, args: &Args) -> bool {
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

fn main() -> ExitCode {
    dotenvy::dotenv().ok();
    let mut args = Args::parse();

    if let Ok(url) = std::env::var("OPENAI_BASE_URL") {
        // env overrides the flag default, flag overrides env
        if args.base_url == "https://api.openai.com/v1" {
            args.base_url = url;
        }
    }
    if let Ok(model) = std::env::var("MODEL") {
        if args.model == "gpt-4o-mini" {
            args.model = model;
        }
    }

    let api_key = match std::env::var("OPENAI_API_KEY") {
        Ok(k) if !k.is_empty() => k,
        _ => {
            eprintln!("OPENAI_API_KEY is not set");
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

    let g = glossary::glossary(&args.lang);
    let gloss_lines = g
        .iter()
        .map(|(k, v)| format!("   \"{k}\" = \"{v}\""))
        .collect::<Vec<_>>()
        .join("\n");
    let system = translator::build_system_prompt(&args.lang, &gloss_lines, args.cache_pad);

    println!(
        "Translating {} segments in {} (model: {})",
        todo.len(),
        args.po,
        args.model
    );
    let client = translator::Client::new(&args.base_url, &api_key, &args.model, args.reasoning_effort.clone());

    let mut total_tokens = 0usize;
    let mut done = 0usize;

    for chunk_start in (0..todo.len()).step_by(args.batch_size) {
        let batch: Vec<usize> = todo[chunk_start..(chunk_start + args.batch_size).min(todo.len())].to_vec();
        let segments: Vec<&str> = batch.iter().map(|&i| catalog.entries[i].msgid.as_str()).collect();

        let mut results = None;
        for attempt in 1..=3 {
            match client.translate_batch(&system, &segments, &args.lang) {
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
                Some(tr) if translator::validate(&catalog.entries[idx].msgid, tr) => {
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
