# bookbabel

Translate [mdBook](https://rust-lang.github.io/mdBook/) documentation (or any
gettext `.po` catalog) into other languages using any OpenAI-compatible LLM
API. Built to translate *Mastering Ethereum, 2nd Edition* into 10 languages
for about $40 in API credits.

## Why not just "paste the book into ChatGPT"

- **Gettext-native**: works on `.po` catalogs produced by
  [mdbook-i18n-helpers](https://github.com/google/mdbook-i18n-helpers). Your
  source tree stays untouched, so you can merge upstream changes forever
  without conflicts.
- **Structural validation without an LLM**: every translated segment must
  contain the exact same placeholders (backtick spans, `{name}`, `%s`, URLs)
  as the source. Mismatches are rejected, never written.
- **Prompt-caching aware (`--cache-pad`)**: appends a stable ~1k-token style
  guide so consecutive requests share a long common prefix — cached input
  bills at a fraction of the price (e.g. $0.50 vs $2.00 per 1M tokens on
  grok-4.6). Deliberately "wasting" tokens saves real money.
- **Two-pass cost tuning**: run prose with `--reasoning-effort low`, then a
  second pass over code-heavy segments with `medium` (`--min-backticks 1
  --overwrite`).
- **Idempotent, resumable**: state lives in the `.po` file. Crash-safe,
  re-runnable, and interchangeable with other gettext tools.

## Install

```sh
cargo install --path .
# or: cargo install bookbabel   (once published)
```

## Quick start

```sh
export OPENAI_API_KEY=sk-...

# 1. extract the source catalog (mdbook-i18n-helpers)
MDBOOK_OUTPUT='{"xgettext": {"pot-file": "messages.pot"}}' mdbook build -d po
msginit -i po/messages.pot -o po/zh.po -l zh

# 2. translate (prose, cheap)
bookbabel --po po/zh.po --lang Chinese --model grok-4.6 \
    --base-url https://api.x.ai/v1 --reasoning-effort low --cache-pad

# 3. second pass over code-heavy segments (better quality)
bookbabel --po po/zh.po --lang Chinese --model grok-4.6 \
    --base-url https://api.x.ai/v1 --reasoning-effort medium \
    --min-backticks 1 --overwrite --cache-pad

# 4. build the translated book
MDBOOK_BOOK__LANGUAGE=zh mdbook build -d book/zh
```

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
bookbabel --po po/zh.po --lang Chinese --estimate
# Segments: 4656
# Input:  ~315565 tokens
# Output: ~303206 tokens
# Cost (no cache):   ~$2.45
# Cost (cached in):  ~$1.98 (cached input $0.50/1M)
```

## Options

```
--po <FILE>               PO file to translate (modified in place)
--lang <NAME>             target language, e.g. "Chinese"
--model <NAME>            [default: gpt-4o-mini, or $MODEL]
--base-url <URL>          [default: https://api.openai.com/v1, or $OPENAI_BASE_URL]
--include-fuzzy           also translate fuzzy segments
--overwrite               re-translate already-translated segments
--min-backticks <N>       only segments with >=N pairs of backticks
--reasoning-effort <E>    low | medium | high (xAI-style APIs)
--batch-size <N>          segments per request [default: 32]
--cache-pad               append stable style guide for prompt caching
--estimate                estimate cost without API calls
--input-price / --output-price   $ per 1M tokens, for --estimate
--limit <N>               max segments this run
```

## Terminology glossaries

Built-in per-language term lists (Russian, Japanese, Korean, Indonesian,
Thai, Chinese) keep translations consistent. Pass `--lang English` or any
unsupported language and translation proceeds glossary-free.

## License

MIT. The glossaries and prompts are yours to adapt.
