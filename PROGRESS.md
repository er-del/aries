# Progress

Older Phase 1 & Phase 2 detail lives in [docs/history.md](docs/history.md).

## Phase 1: Windows-only Aries — DONE (`363b307`, `617697b`)
- Windows-only Rust crate ported from DeskDive; 31 integration suites ported; `cargo test --lib` 536 passed; release build clean.

## Phase 2: Instant commands, warm UIA worker, 4-tier UI memory — DONE (`2f45720`)
- Freefall-derived `src/instant/` & `src/grammar/`, warm `--aries-uia-worker`, `src/memory/` 4-tier store/resolver.
- Verified: 549 lib tests, 32/32 integration suites, live test window (`uia_selector` 48.9 ms repeat, `direct` 48 ms wall, 0 model calls).

## Phase 3: Providers & pre-Phase-4 fixes — DONE (`03055a9`, `406e4d5`, `f10ffc2`, `f34de8e`, `6c5d61b`, plus this commit)

### Done
- [config/models.toml](config/models.toml) + [src/models/registry.rs](src/models/registry.rs): docs-verified registry (Gemini, OpenRouter, Groq, Cloudflare, NVIDIA NIM, Ollama, LM Studio, OpenAI, Anthropic, DeepSeek).
- [src/config/credman.rs](src/config/credman.rs): Windows Credential Manager (`CredManStore`, `LayeredCredentialsStore`, `read_secret_hidden`) + `aries keys import <path>` (never opened user's `.env`).
- [src/models/resilience.rs](src/models/resilience.rs) & [src/models/stream_exec.rs](src/models/stream_exec.rs): `BackoffPolicy`, HTTP `503`/timeout retry & failover, `FailoverPolicy`, `ScreenshotConsent`, immediate line emit.
- UI memory write-back ([turn.rs](src/control/owner/dialogue/turn.rs), [store.rs](src/memory/store.rs)): saves only a single confirmed non-password click for clear `click`/`press`/`tap`/`hit`/`open <target>` phrases; multi-click turns never save or delete earlier entries.
- **Automatic test isolation (no manual env vars):**
  - `ControlConfig::default()` / `From<&AppConfig>` default `ui_memory_enabled: false`; real `aries.exe` ([src/main.rs](src/main.rs)) sets `true`; `phase2_command_path` sets `true` inside `isolated_home`.
  - `UiMemoryStore::default_dir()` returns `None` under `cfg!(test)` unless `ARIES_UI_MEMORY_DIR` is set.
  - `routing::secret()` skips `CredManStore::default()` under `cfg!(test)`; zero integration tests touch real Credential Manager.
- Live text requests (Credential Manager, keys never printed): Gemini `gemini-3.5-flash-lite` `OK` (`5,731 ms`), OpenRouter `openrouter/free` HTTP `200` (`2,517 ms`), NVIDIA NIM `nvidia/nemotron-3.5-super-vl-120b-a12b` `OK` (`975 ms`).
- Untested providers (no keys): Groq, Cloudflare, Ollama, LM Studio, OpenAI, Anthropic, DeepSeek.

### How each item was verified (zero manual env vars)
- `cargo clippy --all-targets -- -D warnings` → **0 issues** (`1m 06s`).
- `cargo test --lib` → **554 passed, 0 failed, 5 ignored** (`18.04s`).
- Sequential integration suites (`tests/*.rs`) → **32/33 passed**:
  - `phase2_command_path`: **7/7 passed** (includes `describe_the_draft_saves_nothing_even_if_it_clicks` and `multi_click_command_preserves_earlier_saved_entry`).
  - `phase3_providers_suite`: **7/7 passed**.
  - `surface_loopback_suite` (default threading): **100 passed, 3 failed, 1 ignored** (`ipc::gate_02_evaluator_escalates`, `local::gate_02_evaluator_escalates` → `policy_unavailable`; `ipc::gate_30_hung_evaluator_does_not_delay_stop` → `Elapsed(())`). Root cause: `cmd.exe` + test binary cold-start contention exceeds `STATELESS_TIMEOUT` (`250 ms`) under parallel load (passes 103/103 with `--test-threads=1`). Production timeout untouched.

### Next step
Rebuild `target\release\aries.exe`, ask user before live find-save-repeat test in isolated test window, then benchmark free vision models for `config/models.toml`. Do not start Phase 4.
