# Progress

Older Phase 1 & Phase 2 detail lives in [docs/history.md](docs/history.md).

## Phase 1: Windows-only Aries — DONE (`363b307`, `617697b`)
- Windows-only Rust crate ported from DeskDive; 31 integration suites ported; `cargo test --lib` 536 passed; release build clean.

## Phase 2: Instant commands, warm UIA worker, 4-tier UI memory — DONE (`2f45720`)
- Freefall-derived `src/instant/` & `src/grammar/`, warm `--aries-uia-worker`, `src/memory/` 4-tier store/resolver, wired into `ControlHandle::command()`.
- Verified: 549 lib tests, 32/32 integration suites, live test window (`uia_selector` 48.9 ms repeat, `direct` 48 ms wall, 0 model calls).

## Phase 3: Providers — DONE (`03055a9` + live Gemini verification)

### Done
- Docs-verified registry in [config/models.toml](config/models.toml) + [src/models/registry.rs](src/models/registry.rs) (Gemini, OpenRouter, Groq, Cloudflare Workers AI, NVIDIA NIM, Ollama, LM Studio, OpenAI, Anthropic, DeepSeek).
- Windows Credential Manager store in [src/config/credman.rs](src/config/credman.rs) (`CredManStore`, `LayeredCredentialsStore`, `read_secret_hidden`) wired into `aries credential` (`src/cli/management.rs`), runtime `launch()` (`src/main.rs`), and `src/models/routing.rs`.
- [src/models/resilience.rs](src/models/resilience.rs): `BackoffPolicy` (exponential + `Retry-After`), `FailoverPolicy` (refuses local→hosted without consent), and `ScreenshotConsent`.
- [src/models/stream_exec.rs](src/models/stream_exec.rs): incremental SSE reader emitting each command as soon as its line completes, handling partial lines, malformed chunks, 429 retries, and opt-in failover.
- Added [tests/phase3_providers_suite.rs](tests/phase3_providers_suite.rs) (local mock HTTP server).

### Not done / untested
- Providers not live-tested (no keys added): OpenRouter, Groq, Cloudflare Workers AI, NVIDIA NIM, Ollama, LM Studio, OpenAI, Anthropic, DeepSeek.
- Full `aries run` end-to-end live turn paused on physical input hooks during active desktop use; live find-save-repeat used a scratch harness reading `Aries/GEMINI_API_KEY` from Credential Manager and saving/replaying `ui_memory.json`.
- `gemini-3.8-flash` timed out / returned transient HTTP 503 during the image test; `gemini-3.5-flash-lite` succeeded.
- Phase 4+: Ask/Full permission modes & `Ctrl+Alt+S` stop hotkey, Slint UI & SVG logo, skill/voice/benchmarks/cleanup.

### How each item was verified
- `cargo test --lib -- credman registry resilience` → `15 passed` (`0.14s`).
- `cargo test --test phase3_providers_suite` → `5 passed` (`0.03s`): immediate emit, partial/malformed lines, 429 retry, hosted→hosted failover, local→hosted consent block, `models.toml` + screenshot disclosure.
- `cargo clippy --lib --bins --test phase3_providers_suite -- -D warnings` → exit `0`.
- `cargo build --release` → exit `0` (`3m 44s` after `LayeredCredentialsStore` fix).
- Live Gemini text request (`gemini-3.8-flash`, key from `Aries/GEMINI_API_KEY`, never printed) → `OK` (`12s`).
- Live isolated `"Aries Live Test Window"` test (empty UI memory → `gemini-3.5-flash-lite` returned `click 493 538` norm1000 → `(207,140)`, `clicks=1`, `model_calls=1`, `7,286 ms`; repeat from saved `ui_memory.json` → `clicks=2`, `model_calls=0`, `379 ms`).

### Next step
Start a new conversation with `Do prompts/phase-4.md` (Ask/Full permission modes, global stop hotkey `Ctrl+Alt+S`, and takeover).
