<p align="center">
  <img src="hero.png" alt="BookBabel" width="100%">
</p>

<h3 align="center">BookBabel</h3>

<p align="center">A Rust tool for smart book translation and narration.</p>

<p align="center">Translate <a href="https://rust-lang.github.io/mdBook/">mdBook</a> and AsciiDoc books (or any
gettext <code>.po</code> catalog) into other languages using any OpenAI-compatible LLM
API. Built to translate <i>Mastering Ethereum, 2nd Edition</i> into 10 languages
for about $40 in API credits.</p>

## Why not just "paste the book into ChatGPT"

- **Format adapters over one gettext core**: mdBook (via `mdbook-xgettext`),
  AsciiDoc (via `po4a` + `asciidoctor`) and multi-language Markdown trees
  (`content/<slug>/<lang>/<slug>.md` with `table-of-contents.md`, rendered
  through a synthesized MathJax-enabled mdBook) share the same translation,
  glossary and voice pipelines. Your source tree stays untouched, so you can
  merge upstream changes forever without conflicts.
- **PDF import (`bookbabel import`)**: turns a born-digital PDF into a clean
  mdBook project using Poppler's font/coordinate data and PDF bookmarks.
  Monospace fonts become fenced code blocks (with listing line numbers
  stripped and indentation kept), running headers/footers and hyphenation
  are cleaned deterministically, and an optional `--llm-cleanup` pass fixes
  code languages, tables and diagrams. Scanned PDFs need OCR first.
- **Structural validation without an LLM**: every translated segment must
  contain the exact same format-specific protected tokens (code spans,
  `{name}`, `%s`, URLs, AsciiDoc `<<cross-refs>>`) as the source. Mismatches
  are rejected, never written.
- **Prompt-caching aware (`--cache-pad`)**: appends a stable ~1k-token style
  guide so consecutive requests share a long common prefix — cached input
  bills at a fraction of the price (e.g. $0.50 vs $2.00 per 1M tokens on
  grok-4.6). Deliberately "wasting" tokens saves real money.
- **Two-pass cost tuning**: run prose with `--reasoning-effort low`, then a
  second pass over code-heavy segments with `medium` (`--min-backticks 1
  --overwrite`).
- **Generated, reviewable glossaries**: `bookbabel glossary` extracts domain
  terms from your book with the LLM and writes per-language TOML files you
  review before translating. The tool is domain-agnostic — works for a book
  on Ethereum, mesh networks, or ESP32 alike.
- **Audiobook output (`bookbabel voice`)**: turns the same catalog into a
  narrated audiobook — prose via TTS, code listings via an LLM *narrator*
  that explains the code aloud instead of spelling it out. Cached per
  segment, so re-runs after edits only re-voice what changed.
- **Idempotent, resumable**: state lives in the `.po` file. Crash-safe,
  re-runnable, and interchangeable with other gettext tools.
- **Non-destructive restorations**: outdated passages (renamed tools, dead
  links, old OS versions) can be refreshed in a `restorations/<lang>.toml`
  overlay. BookBabel builds both the updated edition and the pristine
  original side by side, linked paragraph-by-paragraph with expandable
  explanations — without ever touching `po/<lang>.po`.

## Install

```sh
cargo install --path .
# or: cargo install bookbabel   (once published)
```

## Quick start

The format is auto-detected (`book.toml` → mdBook, `*.adoc` → AsciiDoc,
`content/<slug>/<lang>/<slug>.md` → multilang-md) or forced with
`--format mdbook|asciidoc|multilang-md`. AsciiDoc mode requires `po4a` and
`asciidoctor` on `PATH`.

```sh
export OPENAI_API_KEY=sk-...

# 1. extract the source catalog
bookbabel extract --src /path/to/book --out po/messages.pot
msginit -i po/messages.pot -o po/zh.po -l zh

# 2. generate a glossary for your book (then REVIEW the TOML files!)
bookbabel glossary --src /path/to/book --pot po/messages.pot \
    --langs zh:Chinese --out glossaries \
    --book-title "My Book Title" --model grok-4.6 \
    --base-url https://api.x.ai/v1 --reasoning-effort low --freq-hint

# 3. translate (prose, cheap)
bookbabel translate --src /path/to/book --po po/zh.po --lang Chinese \
    --glossary glossaries/glossary.zh.toml \
    --book-title "My Book Title" --model grok-4.6 \
    --base-url https://api.x.ai/v1 --reasoning-effort low --cache-pad

# 4. second pass over code-heavy segments (better quality)
bookbabel translate --src /path/to/book --po po/zh.po --lang Chinese \
    --glossary glossaries/glossary.zh.toml \
    --book-title "My Book Title" --model grok-4.6 \
    --base-url https://api.x.ai/v1 --reasoning-effort medium \
    --min-backticks 1 --overwrite --cache-pad

# 5. build the translated static site
bookbabel build --src /path/to/book --po-dir po --lang zh --out book/zh
```

### Importing a PDF

For books that only exist as a born-digital PDF, `bookbabel import` scaffolds
an mdBook project you can review in git before translating (requires Poppler:
`brew install poppler` or `apt install poppler-utils`):

```sh
# quick test on a page range, deterministic cleanup only (free, offline)
bookbabel import --from book.pdf --out ./my-book --pages 20-60

# full import with LLM cleanup of code blocks, tables and diagrams
bookbabel import --from book.pdf --out ./my-book --extract-images \
    --llm-cleanup --model grok-4.6 --base-url https://api.x.ai/v1 \
    --reasoning-effort low

bookbabel extract --src ./my-book --out ./my-book/po/messages.pot
```

Only import books whose license permits derivative translations. PDF import is
one-way: unlike mdBook/AsciiDoc sources, a PDF cannot be diffed against a
moving upstream automatically.

## Glossary generation

`bookbabel glossary` runs a three-stage pipeline over the POT file:

1. **(optional, `--freq-hint`)** deterministic n-gram frequency count over
   prose (code spans, URLs and placeholders stripped first) — injected into
   the extraction prompt as recall hints.
2. **Chunked LLM extraction**: the catalog is split into ~40K-char chunks,
   each one yields candidate terms; candidates are deduped and a merge call
   picks the 30–60 terms a translator must render consistently.
3. **Per-language translation** of the term list, one request per language.

Output: `glossaries/glossary.<code>.toml` — a flat TOML map with a header
comment. **Review the files before translating**: LLM-generated terminology
needs a human pass (the model may pick odd renderings for terms your
community translates differently).

Glossaries live in *your book's repository*, versioned alongside the
translations. Example files for the Ethereum domain:
[`examples/`](examples).

## Restorations (updating outdated passages)

Technical books age: projects get renamed, default branches change, LTS
releases move on. Instead of editing `.po` files (which `msgmerge`/`po4a`
would overwrite on the next upstream sync), keep an overlay in
`restorations/<lang>.toml`:

```toml
[[restore]]
id = "ab2b818f199728fe" # hash of the original msgid (see below)
reason = "c-lightning was renamed to Core Lightning (CLN) in 2021."
source_url = "https://github.com/ElementsProject/lightning"
date = "2026-12"
text = '''`c-lightning` (since 2021 — Core Lightning, CLN) is a lightweight...'''
```

Find segment IDs by chapter or keyword:

```sh
bookbabel segments --po po/ru.po --chapter 04_node_client --grep "c-lightning"
```

Build both editions with mutual cross-links:

```sh
bookbabel build --src . --po-dir po --lang ru --out site/ru \
    --restorations restorations/ru.toml
# writes site/ru (updated) and site/original/ru (pristine), or pass --original-out
```

Changed paragraphs get a stable `id="seg-<hash>"` anchor and an expanded,
collapsible `<details>` footnote (pure HTML, zero JS) explaining why the
passage was updated, linking to its source and jumping to the exact same
paragraph in the counterpart edition. If upstream edits a `msgid` so its hash no longer
matches, the build prints an orphaned-restoration warning instead of
silently applying a stale patch. UI strings default to Russian/English and
can be overridden under `[labels]` in the TOML file.

## Audiobooks

`bookbabel voice` turns a catalog into a narrated audiobook. Chapters are
reconstructed from the `#: src/...` refs the xgettext step leaves in every
entry, markdown is converted to speakable prose (links read as their text,
tables announced, headings get a beat of silence), and **code listings are
handled by an LLM narrator**: instead of reading syntax aloud, it explains
what the listing shows and walks through the flow ("first it checks the
balance, then sends the ether, and only after that updates the state") in
the book's language, using your glossary. Requires `ffmpeg`.

```sh
# estimate first
bookbabel voice --po po/messages.pot --lang-code en --lang English --estimate

# one chapter as a demo
bookbabel voice --po po/messages.pot --lang-code en --lang English \
    --book-title "My Book" --chapter chapter_9 --voice sal

# the whole book (translated msgstr is spoken when present, else msgid —
# so the same command voices the original language from a POT file)
bookbabel voice --po po/ru.po --lang-code ru --lang Russian \
    --glossary glossaries/glossary.ru.toml --voice sal
```

Output: `audio/<lang>/<chapter>.mp3` (64k mono by default) plus a
`manifest.json` with titles and durations — ready to wire into an HTML
`<audio>` player or a podcast feed. Every TTS segment is cached by content
hash, so re-running after upstream edits re-voices only changed segments.

Code handling: `--code-mode narrate|announce|skip` (default `narrate`).
TTS defaults target xAI Grok TTS (`--tts-base-url https://api.x.ai/v1`,
`--tts-model grok-tts`, voices: eve, ara, rex, sal, leo); any endpoint
speaking the same request shape works. `--limit N` caps TTS requests for
cheap demos; `--estimate` prints chapter/char/cost counts without API calls.

## Providers

Any OpenAI-compatible endpoint works — only `--base-url` and `--model` change:

| Provider   | `--base-url`                  |
|------------|-------------------------------|
| OpenAI     | `https://api.openai.com/v1`   |
| xAI (Grok) | `https://api.x.ai/v1`         |
| OpenRouter | `https://openrouter.ai/api/v1`|
| Ollama     | `http://localhost:11434/v1`   |

Environment variables: `OPENAI_API_KEY` (required), `OPENAI_BASE_URL`,
`MODEL`. A local `.env` is picked up automatically.

## Cost control

```sh
bookbabel translate --po po/zh.po --lang Chinese --estimate
# Segments: 4656
# Input:  ~315565 tokens
# Output: ~303206 tokens
# Cost (no cache):   ~$2.45
# Cost (cached in):  ~$1.98 (cached input $0.50/1M)
```

## Options

```
bookbabel import
  --from <PDF>              source born-digital PDF (required)
  --out <DIR>               output mdBook project directory (required, must be empty)
  --title <TITLE>           book title [default: PDF metadata title or file name]
  --pages <FROM-TO>         only import a page range (for quick tests)
  --limit <N>               max chapters to import [default: 0 = all]
  --extract-images          copy extracted images into src/images/
  --llm-cleanup             clean up paragraphs, code fences and tables via the LLM

bookbabel extract
  --src <DIR>               book source directory [default: .]
  --out <FILE>              output POT file [default: po/messages.pot]
  --format <FMT>            auto | mdbook | asciidoc [default: auto]

bookbabel build
  --lang <CODE>             target language code, e.g. "zh"
  --src <DIR>               book source directory [default: .]
  --po-dir <DIR>            directory with messages.pot and <lang>.po [default: po]
  --out <DIR>               output site directory (required)
  --format <FMT>            auto | mdbook | asciidoc [default: auto]
  --restorations <FILE>     TOML overlay of updated passages + explanations
  --original-out <DIR>      pristine build output [default: <out>/../original/<lang>]

bookbabel segments
  --po <FILE>               PO/POT catalog to inspect (prints segment IDs)
  --chapter <SLUG>          only segments from this chapter, e.g. "04_node_client"
  --grep <TEXT>             case-insensitive filter on msgid/msgstr

bookbabel translate
  --po <FILE>               PO file to translate (modified in place)
  --lang <NAME>             target language, e.g. "Chinese"
  --glossary <FILE>         TOML glossary: "english term" = "translation"
  --book-title <TITLE>      book title for the system prompt
  --include-fuzzy           also translate fuzzy segments
  --overwrite               re-translate already-translated segments
  --min-backticks <N>       only segments with >=N pairs of backticks
  --batch-size <N>          segments per request [default: 32]
  --cache-pad               append stable style guide for prompt caching
  --estimate                estimate cost without API calls
  --input-price / --output-price   $ per 1M tokens, for --estimate
  --limit <N>               max segments this run

bookbabel glossary
  --pot <FILE>              POT/PO file to extract terms from
  --langs <LIST>            code:Name pairs, e.g. "ru:Russian,ja:Japanese"
  --out <DIR>               output directory [default: glossaries]
  --book-title <TITLE>      book title for prompts
  --freq-hint               add n-gram frequency hints to extraction

bookbabel voice
  --po <FILE>               PO/POT file (msgstr spoken if present, else msgid)
  --lang-code <CODE>        BCP-47 code for TTS, e.g. "en"
  --lang <NAME>             language name for narrator prompts
  --book-title <TITLE>      book title for narrator prompts
  --glossary <FILE>         TOML glossary for the narrator
  --voice <ID>              TTS voice [default: sal]
  --tts-model <NAME>        [default: grok-tts]
  --tts-base-url <URL>      [default: https://api.x.ai/v1]
  --code-mode <MODE>        narrate | announce | skip [default: narrate]
  --chapter <SLUG>          only this chapter, e.g. "chapter_9"
  --limit <N>               max TTS requests this run
  --out <DIR>               output directory [default: audio]
  --bitrate <RATE>          chapter MP3 bitrate [default: 64k]
  --estimate                estimate cost without API calls
  --tts-price <USD>         $ per 1M TTS chars [default: 4.2]

common (translate, glossary, voice)
  --src <DIR>               book source directory [default: .]
  --format <FMT>            auto | mdbook | asciidoc [default: auto]
  --model <NAME>            [default: gpt-4o-mini, or $MODEL]
  --base-url <URL>          [default: https://api.openai.com/v1, or $OPENAI_BASE_URL]
  --reasoning-effort <E>    low | medium | high (xAI-style APIs)
```

## License

MIT. The glossaries and prompts are yours to adapt.
