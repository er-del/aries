# Progress

Older Phase 1 & Phase 2 detail lives in [docs/history.md](docs/history.md).

## Phase 1–2 — DONE (`363b307`, `617697b`, `2f45720`)
- Windows-only Rust crate ported from DeskDive; `src/instant/`, `src/grammar/`, warm `--aries-uia-worker`, `src/memory/` 4-tier store/resolver.

## Phase 3: Providers & pre-Phase-4 fixes — DONE (`03055a9` → `a8d89c2`, `4027ad4`, `031bc4c`, `eeff297`)

### Done
- [config/models.toml](config/models.toml) + [src/models/registry.rs](src/models/registry.rs): docs-verified registry with `fallback_models`; benchmarked defaults:
  - Gemini: `gemini-3.5-flash-lite` (**3/3 ok, 3/3 hit, 3,486 ms avg**), fallbacks `gemini-3.5-flash` (0/3 parseable, 16,881 ms), `gemini-3.8-flash` (0/2, 503).
  - OpenRouter `:free`: `openrouter/free`, fallbacks `particle-ai/particle-1:free` (1/3 ok, 1,119 ms, 429×2), `google/gemma-4-26b-a4b-it:free` (429×3), `nvidia/nemotron-3.5-super-vl:free` (503×3).
  - NVIDIA NIM: `nvidia/nemotron-3.5-super-vl-120b-a12b` (text `975 ms`, vision 503×3), fallback `qwen/qwen4-35b-a3b` (vision 503×3).
- [src/config/credman.rs](src/config/credman.rs): Windows Credential Manager + `aries keys import <path>` (never opened `.env`).
- [src/models/resilience.rs](src/models/resilience.rs) & [src/models/stream_exec.rs](src/models/stream_exec.rs): `BackoffPolicy`, HTTP `503`/timeout retry & failover, `FailoverPolicy`, `ScreenshotConsent`, immediate line emit.
- UI memory write-back ([work.rs](src/control/work.rs), [owner.rs](src/control/owner.rs), [turn.rs](src/control/owner/dialogue/turn.rs)):
  - Pre-click frame patch + exact point capture for `Target::Point`, `Target::Query`, and `semantic_action` clicks.
  - **Root cause of live `Uncertain` verdict:** `verify_capture_diag` showed `dispatch_to_after_ms=24.33 ms`, `roi_cmp=Unchanged`, `verdict_detail=Uncertain { reason: "Screen changed outside the target region" }` (all save prerequisites `true`). Fixed with a minimal bounded repaint-settle retry in `work.rs` (non-`Fake` desktop only, up to `2 × 150 ms` when `roi_cmp == Unchanged`), extracted to cancellation/deadline-aware `settle_repaint` with unit + integration tests.
  - Temporary debug logging removed from `work.rs`, `turn.rs`, and `tools.rs`.
- Test isolation: `ControlConfig` defaults `ui_memory_enabled: false`; `cfg!(test)` guards unit tests; spawned `aries.exe` tests share [tests/aries_test_bin.rs](tests/aries_test_bin.rs) (`ARIES_DISABLE_CREDMAN=1` + temp `ARIES_UI_MEMORY_DIR`).

### How each item was verified
- `cargo clippy --all-targets -- -D warnings` → **0 issues**.
- `phase2_command_path` → **13/13 passed**; `verify_suite` → **25/25 passed**; `logging_suite` → **25/25 passed**; `phase3_providers_suite` → **8/8 passed**.
- `cargo test --lib` → **565 passed, 0 failed, 5 ignored**.
- `cargo test --lib -- models::brain::tools` → **9/9 passed** (norm1000→`[0,1]` normalization + mixed/out-of-range rejection in [tools.rs](src/models/brain/tools.rs)).
- `cargo test --lib -- control::work` → **7/7 passed** (repaint-settle retry bound, cancellation, deadline, recapture failure).
- `cargo build --release` → exit `0` (`5m 13s`).
- Live test window (`task-854`, `target\release\aries.exe`, empty temp memory, `gemini-3.5-flash-lite`):
  - **Step 1:** Clicked `"Target Button"` (`BUTTON_TEXT='Clicked: 1'`), repaint-settle verified `Confirmed`, **wrote `ui_memory.json`** (`format_version: 1`, `bottom_left`, `dx=204, dy=-119`, 32×32 patch, `verified: true`).
  - **Step 2:** Button had turned blue→green (`"Target Button"` → `"Clicked: 1"`), so the 32×32 patch guard intentionally rejected the stale blue patch and re-resolved via the model (`BUTTON_TEXT='Clicked: 2'`, wrote updated `resolution_log.jsonl`).
  - Note: repeat hits with **0 model calls** are already verified end-to-end in `phase2_command_path` (when button pixels match) and `ui_memory.json` live write-back is now confirmed.

### Open items (for user review)
- To see **0 model calls** on the live `aries.exe` repeat itself, test against a button whose **own** pixels stay identical on click (e.g. an external status label updates to `"Clicked: N"` instead of recoloring/relabeling the button).
- `surface_loopback_suite` parallel default: 2 `gate_02` cold-start timeouts (`policy_unavailable`, passes 103/103 with `--test-threads=1`). Production timeout untouched.
- Untested providers (no keys): Groq, Cloudflare, Ollama, LM Studio, OpenAI, Anthropic, DeepSeek.

### Next step
Start a new conversation with `Do prompts/phase-4.md` (Ask/Full permission modes, `Ctrl+Alt+S` stop hotkey, takeover).
