# Progress

Older Phase 1 & Phase 2 detail lives in [docs/history.md](docs/history.md).

## Phase 1: Windows-only Aries — DONE (`363b307`, `617697b`)
- Windows-only Rust crate ported from DeskDive; 31 integration suites ported; `cargo test --lib` 536 passed; release build clean.

## Phase 2: Instant commands, warm UIA worker, 4-tier UI memory — DONE (`2f45720`)
- Freefall-derived `src/instant/` & `src/grammar/`, warm `--aries-uia-worker`, `src/memory/` 4-tier store/resolver, wired into `ControlHandle::command()`.
- Verified: 549 lib tests, 32/32 integration suites, live test window (`uia_selector` 48.9 ms repeat, `direct` 48 ms wall, 0 model calls).

## Phase 3: Providers — IN PROGRESS (awaiting user key + live test)

### Done
- Checked current official docs for Google Gemini (`gemini-3.8-flash`), OpenRouter (`openrouter/free`), Groq (`qwen/qwen3.8-27b`, `llama-3.3-70b-versatile`), Cloudflare Workers AI, NVIDIA NIM, Ollama, LM Studio, OpenAI (`gpt-4.1`, `gpt-4o`), Anthropic (`claude-sonnet-5-6`), and DeepSeek (`deepseek-flash` vision, `deepseek-v4-pro` text).
- Added [config/models.toml](config/models.toml) and [src/models/registry.rs](src/models/registry.rs) (embedded fallback + disk override, hosting/vision/rate-limit metadata).
- Added Windows Credential Manager store in [src/config/credman.rs](src/config/credman.rs) (`CredWriteW`/`CredReadW`/`CredDeleteW`/`CredEnumerateW`, `Aries/<name>` prefix, hidden console input via `read_secret_hidden`) and wired `aries credential` in `src/cli/management.rs`, `src/main.rs`, and `src/models/routing.rs`.
- Added [src/models/resilience.rs](src/models/resilience.rs): `BackoffPolicy` (exponential + `Retry-After`), `FailoverPolicy` (refuses local→hosted without explicit consent), and `ScreenshotConsent` (`%LOCALAPPDATA%\Aries\screenshot_consent.json`).
- Added [src/models/stream_exec.rs](src/models/stream_exec.rs): incremental SSE reader invoking callbacks as soon as each command line completes, handling partial chunks, malformed output, 429 retries, and opt-in failover.
- Added [tests/phase3_providers_suite.rs](tests/phase3_providers_suite.rs) against a local mock HTTP server.

### Not done / untested
- Live request per provider with a user-added key (none added yet; waiting for user to add key via `aries credential set <NAME>`).
- Providers not yet live-tested: Gemini, OpenRouter, Groq, Cloudflare Workers AI, NVIDIA NIM, Ollama, LM Studio, OpenAI, Anthropic, DeepSeek.
- Live test window run (empty UI memory → model finds button → saves → repeat uses 0 model calls). Will ask user before starting.
- Phase 4+: Ask/Full permission modes & `Ctrl+Alt+S` stop hotkey, Slint UI & SVG logo, skill/voice/benchmarks/cleanup.

### How each item was verified
- `cargo test --lib -- credman registry resilience` → `15 passed` (`0.14s`), including real Windows Credential Manager roundtrip on isolated prefix.
- `cargo test --test phase3_providers_suite` → `5 passed` (`0.03s`): immediate streaming emit before chunk 2, partial lines/malformed chunks, 429 backoff retry, hosted→hosted failover, local→hosted blocked without consent, `models.toml` + screenshot disclosure.
- `cargo clippy --lib --bins --test phase3_providers_suite -- -D warnings` → exit `0` (0 issues).
- `cargo build --release` → exit `0` (`4m 24s`).

### Next step
1. User adds API key(s) inside Aries (`target\release\aries.exe credential set GEMINI_API_KEY`).
2. With user permission, run one live test in an isolated test window with empty UI memory (model finds button → saves → repeat uses 0 model calls).
3. Commit Phase 3 and proceed to `prompts/phase-4.md` in a new conversation.
