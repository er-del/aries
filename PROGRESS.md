# Progress

Older Phase 1 & Phase 2 detail lives in [docs/history.md](docs/history.md).

## Phase 1: Windows-only Aries — DONE (`363b307`, `617697b`)
- Windows-only Rust crate ported from DeskDive; 31 integration suites ported; `cargo test --lib` 536 passed; release build clean.

## Phase 2: Instant commands, warm UIA worker, 4-tier UI memory — DONE (`2f45720`)
- Freefall-derived `src/instant/` & `src/grammar/`, warm `--aries-uia-worker`, `src/memory/` 4-tier store/resolver.
- Verified: 549 lib tests, 32/32 integration suites, live test window (`uia_selector` 48.9 ms repeat, `direct` 48 ms wall, 0 model calls).

## Phase 3: Providers & pre-Phase-4 fixes — DONE (`03055a9`, `406e4d5`, `f10ffc2`, plus this commit)

### Done
- [config/models.toml](config/models.toml) + [src/models/registry.rs](src/models/registry.rs): docs-verified registry (Gemini, OpenRouter, Groq, Cloudflare Workers AI, NVIDIA NIM, Ollama, LM Studio, OpenAI, Anthropic, DeepSeek).
- [src/config/credman.rs](src/config/credman.rs): Windows Credential Manager (`CredManStore`, `LayeredCredentialsStore`, `read_secret_hidden`) wired into `aries credential`, `aries doctor`, runtime `launch()`, and `routing.rs` (with `ARIES_DISABLE_CREDMAN` guard for tests).
- `aries keys import <path>` ([src/cli/management.rs](src/cli/management.rs)): verified with fake keys on isolated prefix; never opened user's `.env`.
- [src/models/resilience.rs](src/models/resilience.rs) & [src/models/stream_exec.rs](src/models/stream_exec.rs): `BackoffPolicy`, HTTP `503`/timeout retry & failover, `FailoverPolicy`, `ScreenshotConsent`, immediate line emit.
- **UI memory write-back fixed** ([src/control/owner.rs](src/control/owner.rs), [src/control/owner/dialogue/turn.rs](src/control/owner/dialogue/turn.rs)):
  - Set `last_command_phrase` in `admit_command()` and reset per-turn tracking.
  - Saves ONLY a single `ResultMsg::Verified(Confirmed)` non-password click per command; rolls back/deletes if a second action fires in the same turn. Never saves unconfirmed/failed/password clicks.
  - Added `ControlConfig::ui_memory_enabled` (default `true`; `false` in `surface_loopback_suite` `Rig::start` so tests never pollute real `%LOCALAPPDATA%\Aries\ui_memory.json`). Removed the polluted `"describe the draft"` test entry from real `ui_memory.json`.
  - No `DIAG_*` prints remain; session check and `STATELESS_TIMEOUT` (250 ms) untouched.
- Live text requests (Credential Manager, keys never printed): Gemini `gemini-3.5-flash-lite` `OK` (`5,731 ms`), OpenRouter `openrouter/free` HTTP `200` (`2,517 ms`), NVIDIA NIM `nvidia/nemotron-3.5-super-vl-120b-a12b` `OK` (`975 ms`).
- Untested providers (no keys): Groq, Cloudflare Workers AI, Ollama, LM Studio, OpenAI, Anthropic, DeepSeek.

### How each item was verified
- `cargo test --test phase2_command_path` → **5/5 tests passed** (`10 passed` parent+child, `4.59s`): verified save + 0-model-call repeat clicking exact `(450/1280, 340/720)`, two-click saves nothing, unconfirmed saves nothing, password field never saved.
- `cargo test --test surface_loopback_suite -- --test-threads=1` → **103/103 passed, 1 ignored** (`105 passed`, `41.49s`), including `gate_02` and `gate_30`.
- `cargo clippy --lib --bins --test phase2_command_path --test surface_loopback_suite -- -D warnings` → **0 issues**.
- `cargo test --lib` → **554 passed, 0 failed, 5 ignored** (`26.15s`).

### Next step
Ready for live `target\release\aries.exe` find-save-repeat test (ask user first), free vision-model benchmark in `config/models.toml`, and then Phase 4 (`Do prompts/phase-4.md`).
