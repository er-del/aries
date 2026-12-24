# Progress

Older Phase 1 & Phase 2 detail lives in [docs/history.md](docs/history.md).

## Phase 1: Windows-only Aries — DONE (`363b307`, `617697b`)
- Windows-only Rust crate ported from DeskDive; 31 integration suites ported; `cargo test --lib` 536 passed; release build clean.

## Phase 2: Instant commands, warm UIA worker, 4-tier UI memory — DONE (`2f45720`)
- Freefall-derived `src/instant/` & `src/grammar/`, warm `--aries-uia-worker`, `src/memory/` 4-tier store/resolver.
- Verified: 549 lib tests, 32/32 integration suites, live test window (`uia_selector` 48.9 ms repeat, `direct` 48 ms wall, 0 model calls).

## Phase 3: Providers & pre-Phase-4 checks — DONE (`03055a9`, `406e4d5`, plus this commit)

### Done
- [config/models.toml](config/models.toml) + [src/models/registry.rs](src/models/registry.rs): docs-verified registry (Gemini, OpenRouter, Groq, Cloudflare Workers AI, NVIDIA NIM, Ollama, LM Studio, OpenAI, Anthropic, DeepSeek).
- [src/config/credman.rs](src/config/credman.rs): Windows Credential Manager (`CredManStore`, `LayeredCredentialsStore`, `read_secret_hidden`) wired into `aries credential`, `aries doctor` ([src/doctor.rs](src/doctor.rs)), runtime `launch()` ([src/main.rs](src/main.rs)), and [src/models/routing.rs](src/models/routing.rs).
- `aries keys import <path>` ([src/cli/management.rs](src/cli/management.rs)): imports `GEMINI_API_KEY`, `OPENROUTER_API_KEY`, `NVIDIA_API_KEY` into Credential Manager, verifies readback, deletes file only if all three verify, prints names/status only. Never opened user's `.env`.
- [src/models/resilience.rs](src/models/resilience.rs) & [src/models/stream_exec.rs](src/models/stream_exec.rs): `BackoffPolicy` (exponential + `Retry-After` + `request_timeout`), HTTP `503`/timeout retry & failover, `FailoverPolicy` (refuses local→hosted without consent), `ScreenshotConsent`, immediate line emit.
- Live text requests (keys from Credential Manager, never printed/logged):
  - Gemini (`gemini-3.5-flash-lite`): `OK` (`5,731 ms`).
  - OpenRouter (`openrouter/free` → `recursive/flint-v1.1:free`): HTTP `200` (`2,517 ms`).
  - NVIDIA NIM (`nvidia/nemotron-3.5-super-vl-120b-a12b`): `OK` (`975 ms`); `qwen/qwen4-35b-a3b` timed out (30s) and hit HTTP 503 once.
- Not live-tested (no keys added): Groq, Cloudflare Workers AI, Ollama, LM Studio, OpenAI, Anthropic, DeepSeek.

### Real bugs found & open before Phase 4
- **UI memory write-back missing on Brain tool calls:** Running `target\release\aries.exe run --text-only --headless --dev --config gemini_lite_live.toml` against `"Aries Live Test Window"` (empty UI memory) clicked `"Target Button"` via Gemini (`clicks=1`), **then made a 2nd model call on repeat** (`clicks=2`, `stream=2 generation=3`; no `ui_memory.json` or `resolution_log.jsonl` written).
- `surface_loopback_suite`: `ipc::gate_02_evaluator_escalates` & `local::gate_02_evaluator_escalates` failed (`policy_unavailable`); `gate_30` failed during full run and passed on rerun.

### How each item was verified
- `cargo test --test phase3_providers_suite` → **7 passed** (`0.38s`): immediate emit, partial/malformed lines, 429 retry, hosted→hosted failover, local→hosted consent block, 503 + timeout failover, `keys import` with fake keys on isolated prefix.
- `cargo build --release` → exit `0` (`4m 22s`).
- `cargo test --lib` → **554 passed, 0 failed, 5 ignored** (`26.91s`).
- Sequential integration suites (`tests/*.rs`) → **32/33 passed**; failed: `surface_loopback_suite` (2 `gate_02` failures on rerun; `gate_30` passed on rerun).

### Next step
Do not start Phase 4 yet until user reviews the two open items (Brain click → `ui_memory.json` write-back, and `surface_loopback_suite` `gate_02`).
