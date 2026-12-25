# Progress

Older Phase 1 & Phase 2 detail lives in [docs/history.md](docs/history.md).

## Phase 1: Windows-only Aries — DONE (`363b307`, `617697b`)
- Windows-only Rust crate ported from DeskDive; 31 integration suites ported; `cargo test --lib` 536 passed; release build clean.

## Phase 2: Instant commands, warm UIA worker, 4-tier UI memory — DONE (`2f45720`)
- Freefall-derived `src/instant/` & `src/grammar/`, warm `--aries-uia-worker`, `src/memory/` 4-tier store/resolver.
- Verified: 549 lib tests, 32/32 integration suites, live test window (`uia_selector` 48.9 ms repeat, `direct` 48 ms wall, 0 model calls).

## Phase 3: Providers & pre-Phase-4 fixes — DONE (`03055a9` → `47e53ba`, plus this commit)

### Done
- [config/models.toml](config/models.toml) + [src/models/registry.rs](src/models/registry.rs): docs-verified registry (Gemini, OpenRouter, Groq, Cloudflare, NVIDIA NIM, Ollama, LM Studio, OpenAI, Anthropic, DeepSeek).
- [src/config/credman.rs](src/config/credman.rs): Windows Credential Manager (`CredManStore`, `LayeredCredentialsStore`, `read_secret_hidden`) + `aries keys import <path>` (never opened user's `.env`).
- [src/models/resilience.rs](src/models/resilience.rs) & [src/models/stream_exec.rs](src/models/stream_exec.rs): `BackoffPolicy`, HTTP `503`/timeout retry & failover, `FailoverPolicy`, `ScreenshotConsent`, immediate line emit.
- UI memory write-back ([work.rs](src/control/work.rs), [owner.rs](src/control/owner.rs), [turn.rs](src/control/owner/dialogue/turn.rs), [store.rs](src/memory/store.rs)):
  - Captures exact clicked point and 32×32 patch from the **pre-click** frame inside `Work::apply()` for `Target::Point`, `Target::Query`, and `semantic_action` clicks.
  - Saves only a single confirmed non-password non-destructive click for clear `click`/`press`/`tap`/`hit`/`open <target>` phrases; multi-click turns never save or delete earlier entries.
- Pause logging ([intervention.rs](src/control/owner/intervention.rs)): `begin_takeover()` logs `source`, `input_class`, and `active_control` at `debug` level (never any key name or typed text).
- Test isolation:
  - `ControlConfig::default()` / `From<&AppConfig>` default `ui_memory_enabled: false` (real `aries.exe` sets `true`).
  - `cfg!(test)` guards unit tests. Because Cargo builds `tests/` and spawned `aries.exe` without `cfg!(test)`, spawned `aries.exe` tests require `ARIES_DISABLE_CREDMAN=1` and `ARIES_UI_MEMORY_DIR=<temp>`, applied via shared helper [tests/aries_test_bin.rs](tests/aries_test_bin.rs).
- Live text requests (Credential Manager, keys never printed): Gemini `gemini-3.5-flash-lite` `OK` (`5,731 ms`), OpenRouter `openrouter/free` HTTP `200` (`2,517 ms`), NVIDIA NIM `nvidia/nemotron-3.5-super-vl-120b-a12b` `OK` (`975 ms`).
- Untested providers (no keys): Groq, Cloudflare, Ollama, LM Studio, OpenAI, Anthropic, DeepSeek.

### How each item was verified
- `cargo clippy --all-targets -- -D warnings` → **0 issues**.
- `cargo test --lib` → **554 passed, 0 failed, 5 ignored** (`31.25s`).
- `phase2_command_path`: **10/10 passed** (includes `semantic_action_click_saves_pre_click_patch_and_repeat_uses_zero_model_calls`, `semantic_action_two_click_saves_nothing`, `semantic_action_password_field_is_never_saved`).
- `phase3_providers_suite`: **8/8 passed** (includes spawned `aries.exe` isolation guard check).
- `logging_suite`: **25/25 passed** (after switching `automation_paused_by_input` to `debug` level).
- Remaining 29 suites: PASS (`surface_loopback_suite` parallel default: 101 passed, 2 `gate_02` failed `policy_unavailable`, 1 ignored; passes 103/103 with `--test-threads=1`). Production timeout untouched.
- `cargo build --release` → exit `0` (`4m 21s`).

### Next step
Ask user before re-running live `target\release\aries.exe` find-save-repeat test (with `--log control=debug` to confirm pause source if interrupted), then benchmark free vision models for `config/models.toml`. Do not start Phase 4.
