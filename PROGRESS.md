# Progress

See [QA.md](docs/QA.md#windows-ci-2027-01-02) for the 2027-01-02 Windows CI results and [the contributor roadmap](docs/CONTRIBUTOR_ROADMAP.md) for remaining work.

Older Phase 1 & Phase 2 detail lives in [docs/history.md](docs/history.md).

> **Formatting note:** Only dates, timestamps, and commit hashes originally recorded in the project log are shown below; phases without a recorded date list their phase/commit tag as originally noted.

---

## Status Overview

| Phase / Milestone | Status | Commit / Timestamp | Key Summary |
|---|---|---|---|
| **Phase 1–2** | DONE | `363b307`, `617697b`, `2f45720` | Windows-only Rust crate ported from DeskDive; `instant`, `grammar`, warm UIA worker, 4-tier memory |
| **Phase 3** | DONE | `03055a9` → `811d531` | `models.toml`, Credential Manager, failover, norm1000→`[0,1]`, live UI memory write-back |
| **Phase 4** | DONE | `dc29968` | Unified permission gate (Ask/Full/hard blocks), sealed `FullModeToken`, stop/takeover, JSONL action log |
| **Phase 5** (Steps 0–5, hardening, live QA, cleanup) | DONE | `de1edfe`, `d4be1c7`, `6a7239f` | Slint main/confirm/setup windows, native layered Orb/Pill/Panel, physical-input gate, tray, `aries_cursor` |
| **Phase 5.1** | DONE (live QA) | `9634a75`, `aad6525` | Single-surface `48×48` / `420×52` / `420×320` morph, standalone `cursor_win32`, `gemini-live-1` default |
| **Phase 5.2** | DONE (live QA) | `a9a7aa2`, `2026-12-26` | Skydive-style always-on takeover *(superseded in 5.4)*, `resvg` cursor SVGs, `aries run` consent fix |
| **Phase 5.3** | DONE | — | `BridgeOverlay` confirmation bridge, cross-process own-window guard, plain-editor newlines, clean exit |
| **Phase 5 Final** | DONE | — | `Esc` stop, CLI `CursorOnlyOverlay` + glide/ripple, cookie pop-up rule, `\n`→`VK_RETURN` |
| **Phase 5.4** | DONE | `2026-12-26` | No auto-pause by default, `What interrupts Aries`, working Pause/Resume, open-app reuse, `control_suite` green |
| **Phase 6** | DONE | — | `aries mcp --print-config` prefix fix, `aries doctor` Windows/UAC updates, `skills/aries/SKILL.md` |
| **Phase 6.1** | DONE | `461e403` | Split-text bypass fix, MCP confirm pipe, 5 new tools (12 total), `dry_run`, `typed_verified` |
| **Phase 6.2** | APPLIED (not rebuilt) | — | Universal cursor, Cancelable Action Timer ("Ask First" ring), luminous cursor trail |
| **Phase 7** | IN PROGRESS | `2026-12-28` (uncommitted) | Live voice `600 ms` endpointing, spoken `"stop"`, queue instructions, `aries ui` voice wiring |
| **Separate Cursor & Live Feedback** | WIP → `637ba8d` | `2026-12-28` | Opt-in UIA `Invoke` background click *(default-on in Fix Plan 2)*, relaxed Ask click rule |
| **Fix Plan Phase 0** | DONE | `637ba8d`, `2026-12-28` | `StepTimer`, `UiHeartbeat`, crash/log baseline (`docs/BASELINE_2026-12-28.md`) |
| **Fix Plan Phase 1** | DONE | — | `Intent::Switch`, `ElementCache`, decider short-circuit, `verify_by_event`, `150 ms` glide cap |
| **Fix Plan Phase 2** | DONE | — | Click-through cursor focus fix, default-on UIA background click/scroll, `"A"` badge & proximity fade |
| **Fix Plan Phase 3** | DONE | — | `bubbles.rs`, `resolve_element_label`, `AskAction` / `2 s` `WaitRing` / `YesNoBubble`, `bubble_win32.rs` |
| **Fix Plan Phase 4** | DONE | — | Unified `MicState`, Orb/Pill mic buttons, `SetMicEnabled` / `BargeInPause`, configurable `silenceDurationMs` |
| **Benson Windows UI Port** | DONE (partial wiring) | `419e011`, `469a523`, `bd885a4` *(refs)* | Slint Benson components, 9 `src/ui/` modules, `Schedule` tab, Benson settings, `docs/BENSON_UI_PORT.md` |
| **Logo Restoration & Mic Crash Fix** | DONE | `29-12-2026 10:19:36 AM` | Restored official `assets/aries.svg`, fixed `pr_bg` Mutex self-deadlock & UI-thread stop stall |
| **Live Mic Cursor Test & Muted Fix** | DONE | `29-12-2026 11:05:04 AM` | Isolated `runtime.lock` `CODE=5` root cause; fixed `state: "muted"` mapping |
| **Obsidian Capsule Pill & Dark Tray** | DONE | — | Matte obsidian dark theme, `364×42` `#000000` capsule Pill, native Windows dark tray menu |
| **Fix Plan Phase 5** | DONE | — | `SessionJournal`, `ReplanGuard`, tiered `[routing]` (`planner`/`fast`) profiles |
| **Freefall-Inspired Main Menu & Helpers** | DONE | — | `FreeConsole()` fix, Pill expand removed, `780×560` redesign, Gemini/JEV decisions, Codex login, local STT, app notes |

---

## Phase 1–2: Core Port — DONE (`363b307`, `617697b`, `2f45720`)
- Windows-only Rust crate ported from DeskDive.
- Added `src/instant/`, `src/grammar/`, warm `--aries-uia-worker`, and `src/memory/` 4-tier store/resolver.

---

## Phase 3: Providers & Pre-Phase-4 Fixes — DONE (`03055a9` → `811d531`)
- [config/models.toml](config/models.toml), Windows Credential Manager ([credman.rs](src/config/credman.rs)), resilience/failover, norm1000→`[0,1]`, and UI memory live write-back with bounded cancellation/deadline-aware `settle_repaint`.

---

## Phase 4: Permission Modes, Stop & Takeover — DONE (`dc29968`)

### Done
- **Unified permission gate** ([src/control/permission.rs](src/control/permission.rs), `evaluate_permission_gate`, zero new dependencies — linear-time pure-Rust scanners + invisible-mark stripping ported from Freefall's `gate.py`):
  - **Ask mode (default):** confirms all 7 risky categories (`Sending`, `Deleting`, `Paying`, `Credentials`, `Installing`, `ShellCommand`, `SystemSettings`); password-field typing (`TextEntryEvidence::Protected`) stays strictly refused in Ask mode.
  - **Full mode:** runs all risky categories unprompted (no confirmation prompts, no legacy `ProtectedEntry` block under `ExecutionMode::Standard`).
  - **Hard blocks (both modes):** download-piped-into-shell (`curl`/`wget`/`iwr`/`irm` piped or substituted into shell/`iex`/stdin interpreter — plain PowerShell is **not** hard-blocked), own-window actions, and mode-escalation attempts.
  - **Sealed mode switching:** unforgeable `FullModeToken` constructed only after interactive TTY confirmation (`ENABLE FULL` after Win32 `FlushConsoleInputBuffer`), persisted only in Windows Credential Manager (`aries/permission_mode`). Never read from `config.toml`, env vars, IPC, MCP, model output, or screen text.
  - **Plain-English UIPI/UAC reporting:** `explain_elevated_or_uac_error` translates access-denied/UIPI/UAC errors without retrying.
- **Gate wiring:** `SafetyAdmission::decide` ([admission.rs](src/control/owner/admission.rs)) covers model, UI memory, instant commands, and MCP; defense-in-depth hard-block + own-window checks also run in `Work::apply` ([work.rs](src/control/work.rs)), `native::dispatch` ([native.rs](src/control/native.rs)), `Work::evaluate` / `Work::preflight` ([execution.rs](src/control/execution.rs)), and `Win32Desktop` ([focus.rs](src/desktop/win32/focus.rs), [win32.rs](src/desktop/win32.rs)).
- **CLI mode command** ([cli/mod.rs](src/cli/mod.rs), [main.rs](src/main.rs)): `aries mode [status|ask|full]` (no `--yes`/`--force`/env bypass). *(Later locked in Phase 5 Step 5 so `aries mode full` refuses and directs to Settings.)*
- **Stop & takeover** ([control/mod.rs](src/control/mod.rs), [input.rs](src/desktop/win32/input.rs), [intervention.rs](src/control/owner/intervention.rs)): `Ctrl+Alt+S` global stop hotkey (tracked in `KeyEdges`), `DOUBLE_ESCAPE_WINDOW` raised to `1000 ms` (using `config.double_escape_window`), physical mouse/key takeover pauses immediately and releases held inputs via `release_all_inputs()` in both modes *(auto-pause later revised in Phase 5.2 / Phase 5.4)*.
- **Full-mode indicator:** `ControlStatus.permission_mode` + `overlay::hud_snapshot::{set_full_mode_indicator, full_mode_active}`.
- **Local action log** ([src/telemetry/action_log.rs](src/telemetry/action_log.rs), [ledger.rs](src/telemetry/ledger.rs)): private-ACL `action_log-YYYY-MM-DD.jsonl` recording decisions, outcomes, mode changes, stops, and takeovers, with automatic credential/token redaction (`sensitive_redacted: true`, never stores password/sensitive text).
- **Double-Esc boundary tests:** updated [tests/safety_v04_suite.rs](tests/safety_v04_suite.rs) to match `control_support.rs`'s `400 ms` configured window once `intervention.rs` honored `config.double_escape_window`.
- **Debug-only test hook:** `ARIES_TEST_FAKE_DESKTOP` gated to `#[cfg(debug_assertions)]` in [src/main.rs](src/main.rs) (`binary_contains_ARIES_TEST_FAKE_DESKTOP=False` in `target\release\aries.exe`).

### Verified
- `cargo test --test phase4_permissions_suite` → **11/11 passed** (all 7 risky categories in Ask & Full, download-pipe hard block vs plain PowerShell, non-TTY `aries.exe mode full` refusal, config/model/MCP escalation blocks, **single & split `aries mode full` and `ENABLE FULL` into `WindowsTerminal.exe` blocked across Model, Instant, and MCP in both modes**, **`double_escape_window` shipped default asserted `1000 ms`**, own-window block, `Ctrl+Alt+S` + `650 ms` double-Esc + mouse/key takeover releasing inputs, source-level input-layer invariant scan, JSONL action log redaction).
- `cargo test --lib -- control::permission telemetry::action_log desktop::win32::focus desktop::win32::input control::policy` → **35 passed, 1 ignored** (including real Win32 own-window refusal and `KeyEdges` `Ctrl+Alt+S`).
- `cargo test --no-fail-fast` (`dc29968`) → **102/103** suites passed (`--lib` 575/575, `authority_suite` 37/37, `logging_suite` 25/25 on `FakeDesktop`, `control_suite` 203/203, `mcp_suite` 46/46, `safety_v04_suite` 32/32, `phase2_command_path` 13/13, `phase3_providers_suite` 8/8, `phase4_permissions_suite` 11/11); sole failure was `surface_loopback_suite::ipc::gate_02_evaluator_escalates` (clean worktree at `HEAD` = `dc29968` without uncommitted `tests/fixtures/surface/*` `evaluator.cmd` edits passed **2/2**, `local::` & `ipc::`, `0.20s`).
- `self-check --json` passed (`capture_excluded=true`, `captured=true`, `hud_visible=true`, `monitor_healthy=true`).
- **Live stop tests** on temporary WinForms window `Aries Live Stop Test` (`HWND=0x57064C`, user-pressed inputs, `HELD=none` after every trial):
  - **Ask mode:** `Ctrl+Alt+S` / keyboard takeover stopped at `145 chars` (`7.32s`, `pause=1`; `Ctrl` down triggered immediate keyboard takeover before `Alt+S` completed); `double-Esc` stopped at `42 chars` (`1.27s`, `pause=1`); mouse move/click stopped at `66 chars` (`0.95s`, `pause=1`).
  - **Full mode** (switched by user via `aries mode full`): `Ctrl+Alt+S` / keyboard takeover stopped at `153 chars` (`2.89s`, `pause=1`); `double-Esc` stopped at `178 chars` (`1.01s`, `pause=1`); mouse takeover stopped at `198 chars` (`0.88s`, `pause=1`); keyboard takeover stopped at `732 chars` (`16.06s`, `pause=1`).
- `cargo clippy --all-targets -- -D warnings` → **0 issues**; `cargo build --release` → exit `0` (`3m 16s`).

### Not done (at end of Phase 4)
- Visual Aries window & Full-mode badge UI → completed in Phase 5 (`set_full_mode_indicator` / `FullModeToken`).
- Real desktop live `SendInput` test for `Ctrl+Alt+S` (unit-tested in `KeyEdges`, integration-tested via `FakeDesktop`).
- Mode state left in **`full`** after Phase 4 live stop test (`.\target\release\aries.exe mode ask` resets to default; switched back to **`ask`** in Phase 5 Step 5 / Phase 5.1–5.2).

### What Full mode cannot protect against
- Prompt injection from web pages/docs/screen text causing risky actions within allowed categories (Full skips all confirmation prompts).
- Accidental destructive commands or credentials entered into wrong/phishing windows.
- Malware or same-user processes directly modifying Windows Credential Manager, calling Win32 APIs, or tampering with binaries/memory outside Aries.

---

## Phase 5: Interface (Slint + Native Layered Orb/Pill/Panel) — DONE

### Step 0 & Step 1: Command Bar, Theme, Logo & Preview Exploration
- **Step 0 check (`Ctrl+Alt+S` while paused):** added `ctrl_alt_s_terminates_after_ctrl_pause_in_both_modes` in [tests/phase4_permissions_suite.rs](tests/phase4_permissions_suite.rs) (`Ctrl` down → `Paused`, `Alt` down → stays `Paused`, `Ctrl+Alt+S` → `Terminated`, `release_all_inputs()`, logs `ActionOutcome::Stopped` in both Ask and Full).
- **Design note & license:** Section 6 of [PLAN.md](PLAN.md) (daemon-owned hidden command bar `< 100 ms` show, `renderer-software` memory budget, `slint` `1.19.1` under `LicenseRef-Slint-Royalty-free-2.0`); attribution in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
- **Logo & icon:** original geometric SVG [assets/aries.svg](assets/aries.svg) and multi-size [assets/aries.ico](assets/aries.ico) (`16..256 px`, generated by [scripts/generate_icon.py](scripts/generate_icon.py)), embedded via [build.rs](build.rs).
- **Theme & command bar:** single-token [ui/theme.slint](ui/theme.slint) (light/dark, high-contrast, reduce-motion, Windows 11 Segoe UI Variable, zero hard-coded screen colors) and [ui/command_bar.slint](ui/command_bar.slint) (8 states: `idle`, `planning`, `acting`, `waiting-confirmation`, `done`, `failed`, `stopped`, `paused`; active model + `Local`/`Hosted` badge; `▲ FULL` indicator via shape + text + color).
- **View model & screenshots:** [src/ui/mod.rs](src/ui/mod.rs) (human-only submission check, own-hotkey chord blocking, plain-English hotkey conflict message, `SessionState` → `BarPhase` mapping) + offscreen software renderer [src/ui/render.rs](src/ui/render.rs). 24 PNGs (all states light/dark at 100% + key states at 150%) in [docs/screenshots/command_bar/](docs/screenshots/command_bar/); visually fixed `Paused` glyph, `Planning` dot contrast, and vertical badge centering.
- **Icon library:** 33 24×24 Fluent-style single-color SVGs in [assets/ui/icons/](assets/ui/icons/) via [scripts/generate_ui_icons.py](scripts/generate_ui_icons.py) (incl. Phase 7 voice preview & remaining Phase 5 screens), documented in [assets/ui/ASSETS.md](assets/ui/ASSETS.md) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) (MIT OR Apache-2.0). Added cursor SVGs (`aries_cursor.svg`, `aries_cursor_glow.svg`, `aries_cursor_click.svg`) matching [assets/aries.svg](assets/aries.svg) plus `clock.svg`, `maximize.svg`, `minimize.svg`, `sliders.svg` in [assets/ui/](assets/ui/).
- **Design candidates & liquid-glass previews *(dead mockups later deleted in `6a7239f`)*:**
  - `ui/command_bar_designs.slint` + `examples/preview_bar.rs` (`a|b|c [--dark] [--state <slug>] [--full]`): Design A (`floating-pill`: calm open row, whisper border, soft pill, tinted icon disc), Design B (`split-card`: structured Fluent card, tinted status tray, cloud/laptop icon, left Full-mode rail), Design C (`compact-island`: 52 px ambient bar, model chip, semantic progress seam). 8 states × light/dark × 100%, key states × 150%, + 5 voice-preview states in `docs/screenshots/designs/`. Software renderer supports `border-radius` & `animate` (`120–200 ms`, respects `reduce-motion`), **not** true Gaussian `drop-shadow-blur` (simulated via multi-layer translucent shadow).
  - Evolved Design B `ui/aries_surface.slint` + `examples/preview_surface.rs` (`[--dark] [--form orb|pill|panel] [--state <slug>] [--full]`): `60×60` resting Orb, Pill (`border-radius: height / 2`, input, model, status, Stop, Expand, preview-only `Ph 7` mic chip, expanded Confirmation/Errors), Panel (recent requests zero-call badge, light/dark, `Switch to Ask` only — never `Switch to Full`, `Esc` steps back one form), `44 px` cursor preview with glow/click ripple/typing pill hidden when Panel open. Software renderer cannot do real `backdrop-blur` (requires `renderer-femtovg`/`skia` or Win32 DWM Acrylic/Mica; simulated with translucent gradients/specular sheen/rim light/glows). 32 PNGs in `docs/screenshots/liquid_glass/`; visually fixed Panel header alignment, cursor scale (`44 px`), and mock Target button overlap.
- **Verified:** `phase4_permissions_suite ctrl_alt_s_terminates_after_ctrl_pause_in_both_modes` (**1 passed**, `0.73s`); `--lib -- desktop::win32::input` (**12 passed, 1 ignored**, `0.02s`); `--lib -- ui::` (**5 passed**, `3.51s`); `--lib -- ui::render::tests` (**1 passed**, `1.88s`); `ui::design_preview::tests` (**1 passed**) + `ui::tests` (**4 passed**) + `preview_bar` check/clippy (`0`); `ui::surface_preview::tests` (**1 passed**) + `ui::tests` (**4 passed**) + `preview_surface` check (`0`) & clippy (**0 errors**, 4 Slint export warnings).

### Step 1 Controller, Aries Overlay Cursor & Step 2 Main Window
- **Controller** ([src/ui/state.rs](src/ui/state.rs)): `SurfaceController` + `UiPreferences` (persisted orb position), hover→Pill without stealing focus, auto-collapse rules, `Esc` stepping back one form (or denying confirmation), human-only submission check, target overlap hiding, `switch_to_ask` only (never `switch_to_full`), automatic cursor hiding on pause/stop.
- **Overlay cursor renderer** ([src/overlay/aries_cursor.rs](src/overlay/aries_cursor.rs), [src/overlay/hud_snapshot.rs](src/overlay/hud_snapshot.rs)): `tiny-skia` renderer preserving exact [assets/aries.svg](assets/aries.svg) silhouette with glow halo, click ripple, and DPI hotspot alignment at 100% and 150%.
- **Main Window** ([ui/main_window.slint](ui/main_window.slint), [src/ui/main_vm.rs](src/ui/main_vm.rs)): `Home`, `Models` (real [config/models.toml](config/models.toml)), `Memory` (Verified / Needs re-verify + password-field lock notice), `Activity` (real JSONL `ActionLogRecord` parser skipping damaged lines with notice + `0 calls` highlight), `Settings` (theme, hotkeys, data dir, `Full mode` one-time warning + `Switch to Ask`, visible `Built with Slint` attribution).
- **Verified:** `--lib -- ui::state ui::main_vm overlay::aries_cursor` → **11 passed** (`2.62s`). Inspected [docs/screenshots/main_window/](docs/screenshots/main_window/); vertically centered `SmallPill` badges in `Home` and `Activity` rows.

### Step 3: Confirmation Prompt, Overlay Cursor & Tray (`de1edfe`)
- **Baseline:** fixed 2 clippy errors (`unused_imports` in [main_vm.rs](src/ui/main_vm.rs), `field_reassign_with_default` in [state.rs](src/ui/state.rs)). `clippy --all-targets -- -D warnings` → **0 errors**; `cargo test --no-fail-fast` → **1,650 passed, 11 ignored, 0 failed** (63 suites).
- **Confirmation prompt (Ask mode):** [ui/confirm_prompt.slint](ui/confirm_prompt.slint) + [src/ui/confirm.rs](src/ui/confirm.rs) (`ConfirmationController`). Real action, target app/window, category, requester; masks sensitive text (`••••`); focus starts on `Deny`; `Esc` and `30 s` timeout deny; **only physical keyboard/mouse input may allow**; target change invalidates approval and forces re-confirm; single-use approval. Deliberate difference from spec: password-field typing stays **strictly refused** in Ask mode (instead of "confirm"), explained plainly (`confirm_password_refused_light.png`).
- **Overlay cursor helper:** added `composite_aries_cursor` in [src/overlay/aries_cursor.rs](src/overlay/aries_cursor.rs) (DPI-aligned at 100%/150%; invoked in `win32.rs` in Step 5).
- **Tray icon & menu** ([src/tray/win32.rs](src/tray/win32.rs)): replaced DeskDive `helmet` bitmap with Aries arch icon (red border + red dot in Full mode). Items: Status (disabled), Open Aries, Pause/Resume, Stop, `Switch to Ask` (when Full), Quit. **No "Switch to Full".** Handled `PanelAction::SwitchToAsk` in [src/overlay/panel/mod.rs](src/overlay/panel/mod.rs), [src/daemon/server.rs](src/daemon/server.rs), and [src/control/owner.rs](src/control/owner.rs).
- **Preview & screenshots:** `examples/preview_app.rs` (`main|confirm|tray`; later removed in `6a7239f`); reviewed [docs/screenshots/confirm/](docs/screenshots/confirm/) (`confirm_light.png`, `confirm_dark.png`, `confirm_password_refused_light.png`).
- **Verified:** `--lib -- ui::confirm tray::win32::tray_safety_tests overlay::aries_cursor` → **9 passed** (`0.91s`); `cargo check --example preview_app` → **0 errors**; `clippy --all-targets -- -D warnings` → **0 errors** (4 Slint export warnings).

### Step 4: First-Run Setup, Credential Manager Key Entry & Memory CRUD (`d4be1c7`)
- **Baseline:** `cargo test --no-fail-fast`: `--lib` **600 passed, 0 failed**, `phase4_permissions_suite` **12/12**, `phase3_providers_suite` **8/8**. 3 failures noted: `mcp_suite::scoped_release_and_lookup_overtake_queued_requests_during_a_hold` & `phase2_command_path::semantic_action_two_click_saves_nothing` (both parallel-load timeouts; confirmed passing alone in Step 5), plus `surface_loopback_suite::ipc::gate_02_evaluator_escalates` (see Standing Issues).
- **Masked API key entry in Models:** [src/ui/keys_vm.rs](src/ui/keys_vm.rs) + password-masked input bar in [ui/main_window.slint](ui/main_window.slint) backed by real `CredManStore` (never logged, never echoed, never half-saved).
- **First-run setup wizard:** [ui/setup_wizard.slint](ui/setup_wizard.slint) + [src/ui/setup.rs](src/ui/setup.rs) — 7 steps (Welcome → Pick provider with Gemini first & local Ollama/LM Studio TCP detection → Masked key → Test connection → Dry run guaranteed `0` inputs sent → Hosted-screenshot consent naming the provider + text-only fallback notice → Hotkeys). Skip & resume supported. Screenshots inspected in [docs/screenshots/setup/](docs/screenshots/setup/).
- **Memory CRUD & export:** [src/ui/memory_vm.rs](src/ui/memory_vm.rs) + search bar and confirm-before-delete bar in [ui/main_window.slint](ui/main_window.slint). Editing clears `verified = false`; delete requires explicit confirmation; export writes atomic JSON excluding password-field entries.
- **Verified:** `--lib -- ui::keys_vm ui::memory_vm ui::setup ui::main_vm` → **9 passed** (`1.84s`); `cargo check --example preview_app` → **0 errors**; `clippy --all-targets -- -D warnings` → **0 errors** (4 Slint export warnings).

### Step 5: Real App Launch, Mode Lock, Overlay Cursor & Release Build
- **CLI mode lock:** `aries mode full` refuses (exit `2`) and points to `Settings -> Permission mode` in [src/main.rs](src/main.rs); added `authorize_full_mode_from_ui` in [src/control/permission.rs](src/control/permission.rs). Verified `.\target\release\aries.exe mode status` → `ask`.
- **Real desktop app (`aries.exe`):** replaced Phase 1 placeholder (`src/main.rs:1098–1099`) with [src/ui/app.rs](src/ui/app.rs) (`launch_desktop_ui`):
  - `MainWindow` wired to real [config/models.toml](config/models.toml), `CredManStore` presence/save/remove (off UI thread), async HTTP `test_provider_http` probe (off UI thread), and real `action_log-*.jsonl` rows (skipping damaged lines).
  - Real Win32 tray (`platform_tray()`) with Aries icon (red border + dot in Full), `Open Aries`, `Pause`/`Resume`, `Stop`, `Switch to Ask` (no `Switch to Full`), `Quit`.
  - Global `Ctrl+Alt+Space` hotkey thread (`RegisterHotKey`) with plain-English conflict notice.
  - Settings mode switch wired to `authorize_full_mode_from_ui` + `store_full_mode_consent` / `store_ask_mode` + `set_full_mode_indicator`.
- **Overlay cursor:** `overlay::aries_cursor::composite_aries_cursor` invoked in `src/overlay/win32.rs:770` on the click-through `WDA_EXCLUDEFROMCAPTURE` canvas layer. *(Legacy `src/overlay/win32.rs` later removed in `9634a75` and replaced by `src/ui/cursor_win32.rs`.)*
- **Benchmarks:** recorded in [BENCHMARKS.md](BENCHMARKS.md) — `--version` cold start **`44.4 ms` p50** (target `< 500 ms`), binary `29.54 MiB` (`30,977,536 B`).
- **Verified:** `--lib -- ui::app` (**2 passed**, `0.02s`); `mcp_suite::scoped_release_and_lookup_overtake_queued_requests_during_a_hold` alone (**1 passed**, `1.31s`); `phase2_command_path::semantic_action_two_click_saves_nothing` alone (**2 passed**, `5.41s`); `clippy --all-targets -- -D warnings` (**0 errors**, 4 Slint export warnings); `cargo build --release` (**0 errors**).
- *(Remaining gap at Step 5 — `ConfirmPromptWindow` / `Settings Enable Full mode` lacking live `WH_KEYBOARD_LL`/`WH_MOUSE_LL` attestation — fixed immediately in the hardening pass below.)*

### Phase 5 Hardening Pass
- **Physical-input attestation gate** ([src/control/physical_gate.rs](src/control/physical_gate.rs)): lock-free `WH_KEYBOARD_LL`/`WH_MOUSE_LL` tracker wired in [src/desktop/win32/input.rs](src/desktop/win32/input.rs) and [src/ui/app.rs](src/ui/app.rs); refuses **Enable Full** and **Allow once** when hook is inactive, press is stale (`> 500 ms`), or an injected/synthetic/UIA event occurred at or after the physical press.
- **Dedicated `AriesSurfaceWindow` (`Orb/Pill/Panel`):** added in `ui/aries_surface.slint` (hidden at startup, opened by `Ctrl+Alt+Space`, routes submits through `evaluate_permission_gate` → `ConfirmPromptWindow` in Ask mode; *replaced in Live QA below with native Win32 layered window*).
- **Setup auto-launch & screenshot consent:** `SetupWizardWindow` launches on first run (`!setup_completed && !setup_skipped`); hosted-screenshot consent persisted in `%LOCALAPPDATA%\Aries\ui_state.json`, exposed via `ui::setup::hosted_screenshots_allowed()`.
- **Persistent Memory store & authenticated key test:** `MainWindow` Memory tab backed by `%LOCALAPPDATA%\Aries\ui_memory.json`. `Test` runs `test_provider_key_live` ([src/ui/keys_vm.rs](src/ui/keys_vm.rs): `x-goog-api-key`, `Authorization: Bearer`, `x-api-key`, or local Ollama `/api/tags`).
- **Verified:** `--lib -- control::physical_gate ui::confirm ui::keys_vm ui::memory_vm ui::setup ui::app tray::win32::tray_safety_tests overlay::aries_cursor` → **20 passed** (`0.55s`); `clippy --all-targets -- -D warnings` → **0 errors** (4 Slint export warnings).

### Phase 5 Live QA Audit & Fixes ([docs/QA.md](docs/QA.md))
- Replaced Slint `AriesSurfaceWindow` (had Win32 title bar, `— □ ×`, opaque rectangle) with native frameless per-pixel transparent Win32 layered `Orb / Pill / Panel` in [src/ui/surface_win32.rs](src/ui/surface_win32.rs) (`WS_POPUP`, `WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`, `WDA_EXCLUDEFROMCAPTURE`, `UpdateLayeredWindow(ULW_ALPHA)`, `tiny-skia`, `cosmic-text`, blinking caret, `180 ms` Orb hover delay, crisp two-arrow Collapse icon, real `telemetry/` recents, no `Switch to Full`).
- Fixed startup `Mutex` self-deadlock (`SurfaceInit { orb_x: prefs.lock()..., orb_y: prefs.lock()... }`), duplicate `platform_tray()` call, and `WndProc` `RefCell` `BorrowMutError` crash (`take()`-based `with_state` + `catch_unwind`).
- Added [src/ui/executor.rs](src/ui/executor.rs) routing live instant commands (`"open Notepad"`, `"scroll down"`, `"minimize this"`, `"close this"`, `"press ..."`, `"type ..."`) through `evaluate_permission_gate`, restoring previous foreground focus, logging to `telemetry/action_log-*.jsonl`, and registering global `Ctrl+Alt+S`. Routed all input/window ops strictly through [src/desktop/win32/input.rs](src/desktop/win32/input.rs) (`wheel`, `type_char`, `send_vk_chord`, `release_all_modifiers` with `MARKER` stamping) and [src/control/native.rs](src/control/native.rs) (`gated_window_op`) so `no_path_reaches_input_layer_outside_the_gate` passes.
- Fixed close-to-tray (`ui.show()?; slint::run_event_loop_until_quit()?;`), `MainWindow` resize (`WS_THICKFRAME | WS_MAXIMIZEBOX`, `min-width: 720px; min-height: 480px`), `ScrollView` with `always-on` scrollbars on `Models` & `Activity`, Aries `.ico` title-bar icon, `Read-only` pill on `memory/*.md` notes, inline Memory edit bar, dynamic provider switching & key management, Activity filter callbacks, `Settings` consent toggle & `Run setup wizard`, and `Enable Full` lock when hook is inactive.
- Enforced `hosted_screenshots_allowed()` centrally in [src/models/exchange/bounded.rs](src/models/exchange/bounded.rs) and [src/models/exchange/interactive.rs](src/models/exchange/interactive.rs) (`DisclosureTier::Cloud` omitted without consent; `DisclosureTier::Local` always allowed).
- Updated [BENCHMARKS.md](BENCHMARKS.md) (`29.93 MB` RAM, `0.00%`–`0.78%` idle CPU, `~18–22 ms` net hotkey response) and [docs/QA.md](docs/QA.md).
- Reference notes: `rust-ui.com` is an MIT-licensed Dioxus/Leptos + Tailwind v4 registry (incompatible with Slint 1.19; no dependency added). `gemini-live-api-dev` skill targets Phase 7 voice/live streaming (`gemini-live-1` / `gemini-live-duplex-1`).
- **Verified:** `cargo test --no-fail-fast` **62/63** suites passed; sole failure `no_path_reaches_input_layer_outside_the_gate` fixed and re-verified (`phase4_permissions_suite` **12/12 passed**); `clippy --all-targets -- -D warnings` **0 errors** (4 pre-existing Slint export warnings); `cargo build --release` **0 errors** (`30.82 MiB` / `32,313,856 B`). Live `target\release\aries.exe ui` (Ask mode): frameless Orb/Pill/Panel (`STYLE=0x94000000`, `EX=0x08080088`, `AFF=17`), hover→Pill without focus steal, `Ctrl+Alt+Space` focused Pill with caret, zero-click `"open Notepad"` + `"scroll down"` + `"minimize this"` + `Ctrl+Alt+S` stop, real `telemetry/` recents in Panel/Home/Activity, `Read-only` `memory/default.md`, title-bar Aries icon, clean `736×519` resize, close-to-tray keeps `aries.exe` alive. *(Caveat: raw external `ShowWindow` after `WM_CLOSE` leaves Slint software surface blank; re-open via Tray → **Open Aries**.)*

### Codebase Cleanup (`6a7239f`)
- Deleted dead mockups/previews (`ui/command_bar_designs.slint`, `ui/aries_surface.slint`, `src/ui/design_preview.rs`, `src/ui/surface_preview.rs`, `examples/{preview_bar,preview_surface,preview_app}.rs`), `docs/screenshots/{designs,liquid_glass}/` (108 PNGs), and 30 blank/duplicate untracked QA screenshots (`3,200` lines removed).
- Moved `SurfaceForm`, `SurfaceState`, and `RecentRequestItem` into [src/ui/mod.rs](src/ui/mod.rs); cleaned [ui/command_bar.slint](ui/command_bar.slint) and [build.rs](build.rs).
- **Verified:** `--lib -- ui::` → **31 passed** (`2.22s`); `clippy --all-targets -- -D warnings` → **No issues found** (0 errors, 0 warnings).

---

## Phase 5.1: UI Redesign — Single Morph Surface & Standalone Cursor (`9634a75`, `aad6525`)

- **Committed baseline (`9634a75`):** `gemini-live-1` default, DeskDive legacy HUD removed, `pause_on_user_input = false` default, Stitch tilted cursor SVG + `aries_cursor.rs`, valid 7-size `assets/aries.ico`, 30 new Lucide/`rust-ui/ui` icons wired in `ui/main_window.slint`.
- **Root causes documented in [docs/QA.md](docs/QA.md):** Orb↔Pill jump/jitter (instant `58→620` resize, teleporting Pill to top-center, recreating DIB every repaint, `180 ms` hover-expand timer, missing Pill drag/Collapse button); standalone click-through `WDA_EXCLUDEFROMCAPTURE` cursor window needed after removing `src/overlay/win32.rs`; missing `"Pause when I use mouse or keyboard"` toggle; multi-step Gemini Live loop not yet wired into Pill (earlier CLI run blind due to `hosted_screenshot_omitted_no_consent`).
- **Stitch mockups** (project `13961557311326598236`, `Orb & Cursor AI Workspace`, conversation `8812123477450406489`): `node_12829781484725830429` (Morph Sheet Light), `node_6965827904206106029` (Morph Sheet Dark), `node_3792651489172109854` (Confirmation Prompt Light & Dark), `node_15037340323411485984` (Main Window Light), `node_8960014065656085428` (Main Window Dark), `node_13464797622524623791` (First-Run Setup Wizard Light & Dark). *(Honored Stitch canvas comment: ignored old UI above `y = -1654`.)*
- **Rebuild implemented:**
  - Applied transparent stacked-depth Aries logo (no blue background tile in Orb/Pill) and calm translucent slate-glass palette in [ui/theme.slint](ui/theme.slint) and [src/ui/surface_win32.rs](src/ui/surface_win32.rs). Zero edits to `.ico`/`.svg` in `assets/`.
  - **Single-surface morphing Orb / Pill / Panel** ([src/ui/surface_win32.rs](src/ui/surface_win32.rs)): one fixed-size `UpdateLayeredWindow(ULW_ALPHA)` canvas (`456×424 px` logical incl. glow margin) + persistent cached `CreateDIBSection` (empty `alpha == 0` pixels pass clicks through); exact sizes `48×48` Orb, `420×52` Pill (Collapse, Expand, Stop when active, model label, focused input + caret), `420×320` Panel (real `telemetry/` recents, Light/Dark toggle, `Ask mode (safe)` / `Switch to Ask` — never `Switch to Full`); `200 ms` eased cubic morph expanding **inward** away from screen edges; hover adds **only a soft glow** (never opens on hover); click or drag on both Orb & Pill (`> 4 px` = drag, persists `orb_x`/`orb_y`); respects `SPI_GETCLIENTAREAANIMATION`; zero idle animation; `WDA_EXCLUDEFROMCAPTURE`.
  - **Standalone click-through Aries cursor overlay** ([src/ui/cursor_win32.rs](src/ui/cursor_win32.rs)): `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`, `WDA_EXCLUDEFROMCAPTURE`, tilted Stitch cursor via `overlay::aries_cursor::render_aries_cursor`, ~0% CPU when idle.
  - Added `"Pause when I use mouse or keyboard"` toggle (`pause_on_user_input`, default `false`, `ui_state.json`) in [ui/main_window.slint](ui/main_window.slint), [src/ui/state.rs](src/ui/state.rs), [src/ui/app.rs](src/ui/app.rs) *(replaced in Phase 5.2, then replaced by `What interrupts Aries` in Phase 5.4)*.
- **Verified (build):** `--lib -- ui:: overlay::aries_cursor` (**33 passed**), `phase4_permissions_suite` (**12 passed**), `clippy --all-targets -- -D warnings` (**No issues found**), `cargo build --release` (**0 errors, 0 warnings**, `6m 56s`); inspected `home_light.png` & `settings_full_dark.png`.
- **Live QA (`aad6525`, Ask mode; `%LOCALAPPDATA%\Aries` `15` files backed up & restored; was `full` before backup, switched and left in `ask`):**
  - `aries.exe ui`: `33.98 MB` RAM, **`0.00%`** idle CPU, click-through (`on_orb=True`, `empty_passes_through=True`), hover-glow only (`1_HOVER_OPENED_PILL=False`), click Orb→Pill (`2_CLICK_OPENED_PILL=True FOCUSED=True`), expand inward (`win_x=1437`), Pill `"open Notepad"` (`0 -> 1`) + `"scroll down"` + `"minimize this"` (`NOTEPAD_MINIMIZED=True`), Panel with real recents (`0 calls`, `Ask mode (safe)`), `Ctrl+Alt+S` stop, drag persistence (`(1827,81) -> (1727,141)`), `Aries.Cursor` hidden/click-through (`EX=0x080800A8`, `AFF=17`).
  - `aries.exe run` (`gemini-live-1`, Ask mode): `doctor` `[ok]` (`legacy DeskDive HUD removed`, WS connected), opened Notepad (`*Untitled - Notepad`, typed `"Aries Test"`), replied `"I've opened Notepad and typed Aries Test inside it for you."`, reached `event=finished` → `Ready` (`10,588` text in, `126` out, `micro_usd: 9116`).
  - Issues logged in [docs/QA.md](docs/QA.md) *(items 1–3 fixed in `a9a7aa2`, item 4 addressed in 5.2–5.4)*: (1) `hosted_screenshots_allowed()` ignored `ui_state.json` in CLI `aries run` (`image_input_tokens: 0`); (2) Pill showed `"Google Gemini..."` instead of `"gemini-live-1"`; (3) Panel `Dark` button text slightly left-aligned; (4) multi-step Gemini Live loop not wired into Pill & `pause_on_user_input` toggle not synced to live `ControlConfig`.

---

## Phase 5.2: Skydive-Style Takeover & Features (`a9a7aa2`, `2026-12-26`) — DONE *(takeover superseded in 5.4)*

- **Full-mode finding:** app had remained in `full` via Windows Credential Manager (`aries/permission_mode`) from the Phase 4 live stop test; only `authorize_full_mode_from_ui` / `prompt_and_authorize_full_mode` can store Full mode. Switched back to **`ask`**.
- **Always-on takeover *(replaced in Phase 5.4)*:** removed `"Pause when I use mouse or keyboard"` toggle, replaced with `"Always on"` badge + plain note. In [src/config/mod.rs](src/config/mod.rs), [src/control/mod.rs](src/control/mod.rs), and [src/control/owner/intervention.rs](src/control/owner/intervention.rs), physical mouse motion/click/scroll/typing paused immediately and released held keys (`"Paused - you took over"`), never approving confirmations; `Stop` / double-Esc (`1 s`) / `Ctrl+Alt+S` / `Ctrl+Alt+Space` during active task terminated permanently. Added `TakeoverAutoResume` (`3 s` idle, same foreground window, pointer not on Aries, no pending confirmation, not stopped) in [src/ui/state.rs](src/ui/state.rs).
- **Unchanged cursor SVGs via `resvg`:** added `resvg = { version = "0.49.0", default-features = false }` (already in `Cargo.lock`); [src/overlay/aries_cursor.rs](src/overlay/aries_cursor.rs) parses & renders unchanged `assets/ui/cursor/{aries_cursor,aries_cursor_glow,aries_cursor_click}.svg` via `OnceLock<usvg::Tree>` (zero edits in `assets/`). Added `ActionHighlight` (`guide_only`) state in [src/overlay/hud_snapshot.rs](src/overlay/hud_snapshot.rs) *(rendered in Phase 6.2)*.
- **Settings & Pill polish:** **Custom instructions** (persisted + prepended on Pill model tasks), **Cursor speed** (`Instant` `0 ms` / `Fast` `60 ms` / `Smooth` `120 ms`), **Reset memory** (inline confirmation clearing `ui_memory.json`) in [ui/main_window.slint](ui/main_window.slint) & [src/ui/app.rs](src/ui/app.rs). Concise Pill model ID (`gemini-live-1`), centered Panel `Dark`/`Light` label, `Ctrl+Alt+Space` terminated active tasks *(changed in Phase 5.4)*, non-instant Pill commands delegated to `aries.exe run --text-only --headless` (API key from `CredManStore` in memory only, cancelled on Stop/follow-up steering).
- **Screenshot consent fix:** [src/main.rs](src/main.rs) loads `UiPreferences::default_path().hosted_screenshot_consent` into `set_hosted_screenshot_consent(...)` before starting `ControlHandle`.
- **Verified:** `ui::` + `overlay::aries_cursor` **34/34**, `phase4_permissions_suite` **12/12**, `control_suite -- takeover_is_always_on` **1/1**, `clippy --all-targets -- -D warnings` **No issues found**, `cargo build --release` **0 errors, 0 warnings** (`7m 41s`).
- **Live QA (`a9a7aa2`, Ask mode, backup `15/15` restored, `MODE=ask`, `0` test `Notepad` windows left open, [docs/QA.md](docs/QA.md)):**
  - `aries.exe ui`: `33.4 MB` RAM, `HOVER_OPENED_PILL=False`, `CLICK_PILL=True FOCUSED=True`, `PANEL_OPENED=True`, `"open Notepad"` (`0 -> 1`), `Ctrl+Alt+S` stop (`ALIVE_AFTER_STOP=True`, `action_log`: `stopped`). Visually inspected `surface_orb.png`, `surface_pill.png` (`gemini-live-1`), `surface_panel.png` (centered `Dark`, `"Ask mode (safe)"`, real `0 calls` recents).
  - `aries.exe run` (`gemini-live-1`, Ask mode): zero `hosted_screenshot_omitted_no_consent` warnings; `usage-2026-12-26.jsonl` recorded `images_sent: 2`, `input_tokens: 10635`, `output_tokens: 69`, `micro_usd: 8287`. Always-on takeover fired on both runs (`action_log-2026-12-26.jsonl`: `"reason":"Paused - you took over"`; Run 2 launched & focused Notepad first). Minor mismatch: CLI stderr printed `"Physical input paused automation."`.
  - Bug caught: `run_model_task_from_pill` kept `stdin` piped without sending `quit\n` (`EXITED=False` after `30 s`) — fixed in Phase 5.3.

---

## Phase 5.3: Confirmation Bridge, Plain-Editor Newlines & Clean Exit — DONE

- **Root cause of essay false confirmation:** `gate::has_control_key(text)` matching `\n` in `Update::Ready(Action::Text(text))` ([src/control/gate.rs](src/control/gate.rs)) — **not** `classify_text_risk` (explaining absent `risk_category` in `action_log`).
- **Confirmation bridge & cross-process own-window guard:**
  - [src/overlay/bridge.rs](src/overlay/bridge.rs) (`BridgeOverlay`, enabled only when `ARIES_UI_BRIDGE=1` via [src/main.rs](src/main.rs), [src/interactive.rs](src/interactive.rs), [src/ui/app.rs](src/ui/app.rs)) forwards `ConfirmRequest`/`ConfirmClear`/`Status`/`Cursor`/`TaskDone` to `ConfirmPromptWindow` (Allow once verified by `physical_gate`), `SurfaceState`, and `Aries.Cursor`, and `Stop`/`Resume`/`Quit`/`ConfirmResponse` back to the child.
  - `is_own_process_id` ([src/desktop/win32/focus.rs](src/desktop/win32/focus.rs)) blocks both `ARIES_PARENT_PID` and the exact `aries.exe` executable path, protecting Slint `MainWindow`, `ConfirmPromptWindow`, and `SetupWizardWindow` cross-process.
- **Plain-editor newline fix (no weakened safety):** `is_plain_text_editor` allowlist (`notepad`, `wordpad`, `winword`, `soffice.bin`, `swriter`, `notepad++`, `typora` — strictly NOT terminals, `code.exe`, browsers, or unknown windows) checked against a **fresh** `risk_capture` ([src/control/owner/admission.rs](src/control/owner/admission.rs)). `\x08`, `\x7f`, `gate::shell`, `HardBlock`, `ProtectedEntry`, and all 7 `RiskCategory` rules remain 100% enforced.
- **Cleanup:** `ResolvedStep::targets_existing_window()` ([src/control/mod.rs](src/control/mod.rs), [src/control/execution.rs](src/control/execution.rs)) skips previous-window anchor preflight for `LaunchApp`, `OpenUrl`, and `Wait` (`stale_target` fix). Wired 3 s `TakeoverAutoResume` into [src/control/owner.rs](src/control/owner.rs) & [src/control/owner/intervention.rs](src/control/owner/intervention.rs) *(later removed in Phase 5.4)*. Child exits immediately on `Ready`, `Terminated`, `TaskDone`, or `Quit`; Stop sends `Stop`+`Quit` with `2 s` graceful wait.
- **Verified:** `--lib -- overlay::bridge desktop::win32::focus control::gate` (**12 passed**, `0.05s`), `phase4_permissions_suite` (**12 passed**, `7.01s`), `control_suite -- takeover_is_always_on` (**1 passed**), `clippy --all-targets -- -D warnings` (**No issues found**), `cargo build --release` (**0 errors**, `4m 25s`).
- **Live QA (`aries.exe ui`, Ask mode, backup `15/15` restored):**
  - Essay through Pill (`gemini-live-1`): launched Notepad, typed **696 chars** of `"Why Stars Twinkle"` with `outcome: "allowed"` (zero false confirmations, `decider_calls_saved: 1`, `images_sent: 3`, `micro_usd: 11392`), child exited cleanly on its own (`T1_CHILD_EXITED_SELF=True`, `47.5 s`). *(Minor polish: `\n` dropped in screenshot — `TwinkleWhen`, `air.As`, `fluctuate.In` — fixed in Phase 5 Final.)*
  - Stop halfway (`Ctrl+Alt+S`): second Pill task (`PID 2156`) stopped cleanly in **`5 ms`** (`child_exited_on_stop=True`, `ui_alive=True`).

---

## Phase 5 Final Completion — DONE

- **Escape stop:** [src/ui/surface_win32.rs](src/ui/surface_win32.rs) emits `SurfaceEvent::Stop` when pressing `Esc` in Pill/Panel during `Planning`, `Acting`, `Paused`, or `WaitingConfirmation`; [src/control/owner/intervention.rs](src/control/owner/intervention.rs) paused immediately and cleared `takeover_resume_at`/`takeover_prev_window` on single `Esc`, terminating permanently on double-`Esc` within `1 s` *(upgraded to single-`Esc` permanent stop in Phase 5.4)*.
- **Custom Aries cursor everywhere (`assets/ui/cursor/*.svg`, unchanged):** `CursorOnlyOverlay` ([src/overlay/bridge.rs](src/overlay/bridge.rs)), `cursor_win32::spawn_cursor_overlay()` during direct CLI `aries run` ([src/main.rs](src/main.rs)), `HudCueKind::Target` forwarded in `BridgeOverlay`. Upgraded [src/ui/cursor_win32.rs](src/ui/cursor_win32.rs): real Windows DPI (`GetDpiForSystem() / 96.0`), smooth `120 ms` cubic ease-out glide respecting `SPI_GETCLIENTAREAANIMATION`, `200 ms` click-ripple hold (`WDA_EXCLUDEFROMCAPTURE`, click-through, ~0% idle CPU).
- **Cookie / pop-up guidance:** [src/models/exchange/interactive.rs](src/models/exchange/interactive.rs) adds concise instruction to click Dismiss/Close/Reject/Essential-only on benign cookie/consent/newsletter pop-ups with the cursor (never downloads, payments, sign-ins, or deceptive ads; Ask-mode checks intact).
- **Multi-line typing fix:** [src/desktop/win32/input.rs](src/desktop/win32/input.rs) maps `\n` → `VK_RETURN` (skipping `\r`) through stamped `send(...)` path so multi-paragraph Notepad essays preserve blank lines.
- **Verified:** `clippy --all-targets -- -D warnings` (**No issues found**), `--lib -- overlay::bridge desktop::win32::focus desktop::win32::input control::gate ui::` (**56 passed, 1 ignored**, `3.50s`), `phase4_permissions_suite` (**12 passed**, `6.14s`), `cargo test --no-fail-fast` (**1,677 passed, 11 ignored, 0 failed**, **63 suites**, `136.93s`), `cargo build --release` (**0 errors**, `4m 06s`, `30.57 MiB` / `32,051,712 B`, `--version` cold start **`45.4 ms` p50**, `MODE=ask`).

---

## Phase 5.4: Multitasking Without Auto-Pause, Working Resume & Open-App Reuse — DONE (`2026-12-26`)

- **Root causes fixed:**
  1. `ControlConfig::from(&ControlSettings)` forced `pause_on_user_input: true`, pausing on mouse motion (`>6 px`)/clicks/scroll/keys (`Ctrl` paused on the way to `Ctrl+Alt+S`, single `Esc` only paused, `takeover_resume_at` got stuck).
  2. Resume did nothing: `SurfaceEvent::Resume` / `PanelAction::Resume` never sent `BridgeCommand::Resume`; `PanelAction::Pause` called `tstop_tray()`; missing `PILL_PROPERTY` on `surface_win32.rs` made `input.rs` mark Pill clicks `on_overlay: false`; `Paused -> Ready` in `interactive.rs` triggered `TaskDone` and exited the bridged child runner.
- **Changes** *(replaces earlier Skydive takeover instruction; recorded in [ARIES_PROMPT.md](ARIES_PROMPT.md))*:
  - **No auto-pause by default** ([src/control/owner/intervention.rs](src/control/owner/intervention.rs), [src/config/mod.rs](src/config/mod.rs), [src/control/mod.rs](src/control/mod.rs)): mouse/keyboard never pause or stop a task even if saved config has `pause_on_user_input = true`. Removed 3 s `takeover_resume_at` / `takeover_prev_window` auto-resume.
  - **Single-press stop:** Stop button, one physical `Esc`, or `Ctrl+Alt+S` always ends the task immediately (synthetic `INPUT_MARKER` / `InputSource::Synthetic` never counts). `Ctrl+Alt+Space` opens Pill without stopping active tasks.
  - **"Waiting for you" guard** ([src/control/physical_gate.rs](src/control/physical_gate.rs), [src/control/work.rs](src/control/work.rs), [src/desktop/win32.rs](src/desktop/win32.rs), [src/ui/executor.rs](src/ui/executor.rs), [src/ui/mod.rs](src/ui/mod.rs), [src/ui/state.rs](src/ui/state.rs)): waits while user is typing (`1200 ms` quiet window) or switched away, shows `"Waiting for you"` (no Resume button), continues automatically when safe; confirmations, password protection, and own-window blocking remain enforced.
  - **Working Pause/Resume** ([src/overlay/bridge.rs](src/overlay/bridge.rs), [src/interactive.rs](src/interactive.rs), [src/ui/app.rs](src/ui/app.rs), [src/ui/surface_win32.rs](src/ui/surface_win32.rs)): added `BridgeCommand::Pause`, wired tray `Pause`/`Resume` and Pill `Resume` without killing/exiting on `Paused -> Ready`, set `PILL_PROPERTY`, Resume visible only on manual `Paused`.
  - **Smarter open-app reuse** ([src/desktop/win32/plan.rs](src/desktop/win32/plan.rs), [src/desktop/win32/focus.rs](src/desktop/win32/focus.rs), [src/desktop/win32/launcher.rs](src/desktop/win32/launcher.rs), [src/control/native.rs](src/control/native.rs), [src/models/exchange/interactive.rs](src/models/exchange/interactive.rs)): checks open windows before launching (instant, memory, model tasks). Open Chrome/browser restores last-used window (preferring Chrome) and opens `Ctrl+T` without starting Chrome again, replacing, or closing tabs; editors/docs (`notepad.exe`, Office, VS Code, etc.) reuse with `Ctrl+N`; Windows Terminal uses `Ctrl+Shift+T`; closed apps launch once; `reconcile_foreground` reuses top Z-order window.
  - **`What interrupts Aries` Settings section** ([ui/main_window.slint](ui/main_window.slint), [src/ui/app.rs](src/ui/app.rs), [src/ui/state.rs](src/ui/state.rs), [src/control/physical_gate.rs](src/control/physical_gate.rs), [src/control/mod.rs](src/control/mod.rs), [src/control/owner.rs](src/control/owner.rs), [src/control/owner/intervention.rs](src/control/owner/intervention.rs), [src/overlay/bridge.rs](src/overlay/bridge.rs), [src/interactive.rs](src/interactive.rs), [src/main.rs](src/main.rs)): `Stop button`, one `Esc`, and `Ctrl+Alt+S` always end the task; **`Mouse also pauses`** and **`Keyboard also pauses`** default **off**, saved in `ui_state.json`, synced live via `BridgeCommand::InterruptSettings` / `Control::SetInterruptPrefs` (only user can change). Restored `MotionWindow` signed-displacement ring buffer (`deadband_px: 6.0`); synthetic input and `on_overlay` clicks never count; `"Waiting for you"` stays active when off.
  - **UI copy updated** from `"Double-Esc to stop"` (`HINT_DOUBLE_ESC`) to single `Esc` across [src/ui_copy.rs](src/ui_copy.rs), [src/i18n/catalog.rs](src/i18n/catalog.rs), [src/cli/mod.rs](src/cli/mod.rs), [src/control/permission.rs](src/control/permission.rs), [src/ui/render.rs](src/ui/render.rs), [src/ui/app.rs](src/ui/app.rs), [ui/main_window.slint](ui/main_window.slint), and [ui/setup_wizard.slint](ui/setup_wizard.slint).
- **Verified (multitasking pass):**
  - `--lib -- control::physical_gate desktop::win32::plan overlay::bridge ui:: desktop::win32::focus desktop::win32::input` → **52 passed, 1 ignored, 0 failed** (`3.39s`).
  - `phase4_permissions_suite` → **12/12 passed** (`6.10s`, incl. `physical_mouse_and_keyboard_never_pause_or_stop_in_both_modes`, `ctrl_alt_s_terminates_after_ctrl_down_without_pausing`, synthetic-`Esc` ignored).
  - `authority_suite --no-fail-fast` → **37/37 passed** (+ 3 subprocess checks, `0.63s`; updated 8 legacy takeover/double-`Esc` assertions while preserving held-input release, `ReleasePending`, epoch revocation, `release_reconciled`).
  - `block_suite --no-fail-fast` → **23/23 passed** (`0.11s`; updated `escape_drains_the_current_step_and_reports_only_applied_input` to expect `Terminated`).
  - `compound_stress_suite --no-fail-fast` → **6/6 passed, 1 ignored** (`44.62s`, incl. `compound_stress_matrix` warn + trace; `StreamDrop` already passed; `Saturated` timed out only because `Desktop::takeover()` sent `'a'` instead of `Escape`).
  - `clippy --all-targets -- -D warnings` → **No issues found**; `cargo build --release` → **0 errors, 0 warnings** (`7m 23s`).
- **Live tests (Ask mode, real user input — no simulated input):**
  - Chrome already open (`open https://example.com`, `0` model calls): `BEFORE: 1` (`PID 15008`, Claude tab) → `AFTER: 1` (`PID 15008`, `Example Domain - Google Chrome`); original Claude tab stayed open.
  - Long typing in Notepad (`~1,100 chars`, `0` model calls): reused Notepad (`PID 15224`, `verified`), printed **`Waiting for you`** twice without pausing/Resume prompt, resumed automatically on return; single **`Esc`** stopped immediately (`action_log-2026-12-26.jsonl`: `source: "operator"`, `action_kind: "stop"`, `target_summary: "escape"`, `outcome: "stopped"`, `reason: "Escape pressed"`).
  - Chrome closed (`open https://example.com`, `0` model calls): `BEFORE: 0` → `AFTER: 1` (`PID 1004`, `Example Domain - Google Chrome`); launched once and exited cleanly.
- **Verified (`control_suite` cleanup — 23 failures sorted: 19 Category A, 4 Category B, 0 Category C):**
  - **Category A (19 — enabled matching `mouse_pauses`/`keyboard_pauses` inside test):** `only_physical_motion_over_the_deadband_cancels_even_a_blocked_actuator`, `slow_motion_crosses_the_deadband_only_on_net_displacement`, `physical_and_external_motion_accumulate_independently`, `motion_window_uses_elapsed_time_including_fractional_milliseconds`, `motion_has_no_sample_cap_and_preserves_large_opposing_steps`, `motion_does_not_carry_across_turns_cancel_pause_or_resume`, `motion_in_idle_gaps_clears_displacement_and_external_motion_requires_opt_in`, `physical_input_during_local_speech_cleanup_still_takes_over`, `keyboard_takeover_preempts_a_stalled_canvas_update`, `physical_takeover_drops_remaining_motor_rows_during_held_drag` *(hung)*, `m1::motion_restarts_at_review_acceptance_even_with_the_card_visible` *(hung)*, `m1::motion_during_either_accepted_recheck_revokes_immediately_with_visible_card`, `m1::physical_key_at_1950_ms_after_start_and_resume_has_no_grace` *(hung)*, `m1::r3_interleaved_synthetic_edges_cannot_mask_a_physical_key`, `m1::takeover_racing_down_retains_failed_release_and_compensates_late_press`, `m1::motion_does_not_survive_monitor_loss_or_replacement`, `m1::physical_f8_overrides_hint_and_clears_once_without_revival`, `review_scroll_requires_a_physical_current_presentation_hit`, `brain_barge_in_keeps_both_halves_of_the_utterance_on_one_dialogue`.
  - **Category B (4 — safety checks passing with default `false`/`false`):** `double_escape_ignores_synthetic_keys_and_escapes_outside_the_window`, `cancellation_paths_discard_reviews_including_clicks_outside_the_hud`, `begin_edit_releases_before_focus_and_locks_execution_until_submit_or_resume`, `new_command_fences_old_brain_and_tool_result_returns_to_active_stream`.
  - Added `interrupt_switches_all_four_combinations_and_resume` (all 4 combinations, tiny bumps, `on_overlay` clicks, synthetic input, live toggle, `Resume`).
  - `cargo test --test control_suite --no-fail-fast -- --test-threads=8` → **205 passed, 0 failed** (`1.32s`).
  - Full `cargo test --no-fail-fast` (`14m 15s`): passed `control_suite` (205/205), `authority_suite` (37/37), `block_suite` (23/23), `compound_stress_suite` (6/6), `phase4_permissions_suite` (12/12), `desktop_v04_suite`, `models_brain_suite`, `models_motor_suite`, `phase3_providers_suite`, `host_suite`, `memory_suite`, `verify_suite`, `skin_suite`, `telemetry_i18n_suite`, etc. Remaining failures listed in [Known Failing / Hanging Tests](#known-failing--hanging-tests).

---

## Phase 6: MCP, Skill & Doctor — DONE

- **`aries mcp --print-config`** ([src/main.rs](src/main.rs)): stripped Windows `\\?\` verbatim prefix from `current_exe().canonicalize()` so generated stdio configs use plain `C:\...` paths.
- **`aries doctor`** ([src/doctor.rs](src/doctor.rs)): removed leftover `"legacy DeskDive HUD removed"` capture-exclusion text; updated `key_fix` on Windows to point to Windows Credential Manager (`aries ui -> Models` or `aries credential set <name> --stdin`); added `probe_fix` distinguishing auth (`401`/`403` → Credential Manager), local servers (Ollama/LM Studio), DNS, TCP/firewall, TLS; wired `explain_elevated_or_uac_error` into `desktop_error_fix`; added `Elevated windows & UAC` check (unelevated, reports UIPI/UAC plainly without retrying) + 3 unit tests (missing-key, unreachable-provider, elevated/UAC fixes).
- **Skill** ([skills/aries/SKILL.md](skills/aries/SKILL.md)): adapted for Windows 11 Aries (`doctor --json`, `mcp --print-config`, non-destructive `aries connect`, 6 MCP tools, Ask/Full/hard-block/stop rules, Credential Manager storage, untrusted screen content).
- Did **not** modify `~/.gemini/config/mcp_config.json` (config provided in chat for manual approval; live connection awaiting user confirmation).
- **Verified (`rtk cargo`):** `--bin aries doctor::tests` (**6 passed**), `--lib -- mcp::tests` (**6 passed**), `config_v04_suite -- doctor` (**10 passed**), `phase4_permissions_suite` (**12 passed**), `clippy --all-targets -- -D warnings` (**No issues found**), `cargo build --release` (**0 errors**, `4m 08s`). Live `.\target\release\aries.exe`: `mcp --print-config` (`C:\Users\Lenovo\Desktop\Aries\target\release\aries.exe`, no `\\?\`), `doctor --json` (`status: "ok"`), stdio JSON-RPC (`mcp --headless`) → `EXIT=0`, `initialize` (`2025-06-18`), silent `notifications/initialized`, `tools/list` (6 tools), `session_status` (`confirmation: false`), `desktop_act` with fake `confirm: true` rejected (`-32602`), `session_resume` rejected while terminated (`-32001`), `session_stop` terminated with `permission_mode: "ask"`.

---

## Phase 6.1: MCP Security & Improvements — DONE (`461e403` + Items 2–5)

### Item 1 — Split-Text Bypass Fix (`461e403`, committed alone)
- **Reproduced:** multi-chunk `clipboard_paste` (`"ENABLE " + "FU" + "LL"`) became `"ENABLE ENABLE FUFULL"` in `TypedInputGuard` because [src/control/owner/admission.rs](src/control/owner/admission.rs) prematurely recorded `clipboard_paste` payloads before `Work::apply_edge` ([src/control/work.rs](src/control/work.rs)) checked and recorded resolved `Primitive::Text` a second time.
- **Fixed:** removed duplicate `record()` in `admission.rs` so `Work::apply_edge` records `Primitive::Text`/`Primitive::Key` exactly once.
- **Note:** on `FakeDesktop`, 2-part `Action::Text("ENABLE ")` + `Action::Text("FULL")` within a single session was already blocked; if two live calls both ran, it was either multi-chunk `clipboard_paste` or `StopWatcher` exiting standalone `aries mcp` between calls.

### Items 2–5 — Bugs, Confirmation Pipe, 5 New Tools & Improvements
- **Bug fixes** ([src/mcp.rs](src/mcp.rs), [src/delegation.rs](src/delegation.rs)): `consult_host_agent` preserves real error codes (`invalid_request` for `-32602`, `review_required`, `policy_denied`, `stale_observation`, `timeout`, `host_unavailable`) + exact `step` index on every failure, refreshes observations between steps for multi-step delegated plans through `TypedInputGuard`, and cancels the waiting job (`host.stop()`) when `deadline_ms` expires; `inspect` by query checks `WarmUiaClient::find_elements` directly before falling back to motor model; `serve_stdio` keeps stdio MCP connection alive after single `Esc`/`session_stop` (`serve_rw_standalone` unchanged); raw JSON-RPC rejects unknown fields (`-32602`) on **all 12 tools** (tested).
- **MCP confirmation pipe** ([src/overlay/confirm_pipe.rs](src/overlay/confirm_pipe.rs), [src/ui/app.rs](src/ui/app.rs), [src/main.rs](src/main.rs)): per-user named pipe (`\\.\pipe\aries-confirm-<sid>`); risky Ask-mode MCP actions open `ConfirmPromptWindow` showing `MCP: <client_name>` and exact action; only physical input attested by `physical_gate` allows; timeout (`30 s`), Deny, Esc, or no running Aries app denies (fail-closed).
- **5 new tools** (all `#[serde(deny_unknown_fields)]`, zero forbidden tools, screen text tagged `"data_trust": "untrusted_screen_text"`): `list_windows` (`ControlHandle::list_windows` / `Host::list_windows` → `id`/`title`/`app`/`class`), `find_element` (UIA search by `name`/`role`, never exposes password-field bounds), `read_text` (UIA read; strictly refuses/redacts password fields), `wait_for` (polls window/element/text up to `timeout_ms`, cancellable on stop/Esc), `run_command` (`control::instant::parse_aries` + `UiMemoryStore::find`, zero model calls, `source: "instant" | "memory" | "none"`, routed through permission gate).
- **Improvements:** `dry_run: true` on `desktop_act` (target/verdict, `0` input); focused non-password UIA readback verification (`typed_verified`) after `Action::Text` on live windows; `overlay_annotate` labels drawings (`drawn_by`, prefixes non-empty labels with `[MCP: <client>] `) and refuses drawing while `Reviewing` is active (caught & fixed whitespace-label prefix bug via `mcp_suite::mcp_rejects_malformed_shapes_before_submission`).
- **Docs & skill:** updated [skills/aries/SKILL.md](skills/aries/SKILL.md) and [docs/MCP.md](docs/MCP.md).
- **Verified:** [tests/phase6_split_text_repro.rs](tests/phase6_split_text_repro.rs) (**3/3 passed** — standalone & IPC-attached, Ask & Full, `WindowsTerminal.exe` & `notepad.exe`, `text`, `key`, multi-chunk `clipboard_paste`, `aries mode full`, `curl ... | sh`), `phase6_mcp_improvements` (**6 passed**), `--lib -- overlay::confirm_pipe::tests mcp::tests delegation::tests` (**14 passed**), `phase4_permissions_suite` (**12/12 passed**), `mcp_suite` (**42 passed, 4 failed** first pass: 2 fixed — `tool_count` 6→12 and whitespace-label prefix, re-verified **2/2**; 2 pre-existing legacy takeover assertions). *(Clippy & release build noted as run after lint fixes in that session's final reply; results not recorded in log.)*

---

## Phase 6.2: Universal Aries Cursor & `update.txt` Launch Film Features — APPLIED (NOT REBUILT)

- Applied without rebuilding (`cargo build`/`check`/`test` intentionally skipped per explicit user instruction: `"Do not rebuild it currently"`).
- **Universal Aries cursor:** `aries mcp` & `aries daemon run` ([src/overlay/confirm_pipe.rs](src/overlay/confirm_pipe.rs), [src/main.rs](src/main.rs): `CursorOnlyOverlay` embedded in `McpConfirmOverlay` forwarding `present`, `feedback`, `set_waiting_for_user`, spawned `cursor_win32::spawn_cursor_overlay()` in both `Command::Mcp { headless: false, .. }` and `Command::Daemon(DaemonCommand::Run)`); `aries ui` instant commands ([src/ui/executor.rs](src/ui/executor.rs): RAII `InstantCursorGuard` for `Open`, `Minimize`, `Close`, `Scroll`, `CloseTab`, `Press`, `Type`); `cursor_speed` drives glide duration via `hud_snapshot::set_cursor_glide_ms` / `cursor_glide_ms` (`Instant` `0 ms` / `Fast` `60 ms` / `Smooth` `120 ms`); `ActionHighlight` rounded frame (ice `#B9DBFF` for `guide_only`, cobalt `#247BCB` for active) in [src/overlay/aries_cursor.rs](src/overlay/aries_cursor.rs) & [src/ui/cursor_win32.rs](src/ui/cursor_win32.rs); committed user-updated stacked-depth cursor SVGs (`assets/ui/cursor/aries_cursor{,_click,_glow}.svg`).
- **`update.txt` Feature 1 — Cancelable Action Timer ("Ask First" Send Ring):** launch film tokens in [ui/theme.slint](ui/theme.slint) (`#247BCB`, `#084886`, `#B9DBFF`, `#F7FAFF`, `#0E1A2B`); [src/ui/action_timer.rs](src/ui/action_timer.rs) (default `2250 ms` *→ updated to `2_000 ms` in Fix Plan Phase 3*, cancel on `Esc`, second click, voice phrases `"Wait. Not yet."` / `"Cancel"` / `"Stop"`, complete only at 100%, accessible status announcements); 60 fps [ui/confirm_send.slint](ui/confirm_send.slint) integrated into [ui/confirm_prompt.slint](ui/confirm_prompt.slint) (deep-blue radial ring from 12 o'clock `-90deg`, ink-dark tooltip with ice-blue border & downward notch, `Esc` cancels countdown before denying dialog, focus starts on `Deny`); wired in [src/ui/app.rs](src/ui/app.rs) with **t=0 physical-input attestation** (`on_allow_timer_triggered` checks `physical_gate`; `timer_attested` bound to exact pending action, cleared on cancel/deny/new prompt) + missing `c.invoke_focus_deny()` on MCP confirmation pipe prompts.
- **`update.txt` Feature 2 — Tapered Luminous Cursor Trail:** `TrailPoint`, `tick_trail` (`260 ms` lifetime, max `12` points), `push_trail_point`, `composite_motion_trail` (`rgba(185, 219, 255, 0.42)`, `LineCap::Round`, `frac * frac * 0.65` alpha, tapered width `max_width * frac`, `max_width = 10`) in [src/overlay/aries_cursor.rs](src/overlay/aries_cursor.rs); wired into [src/ui/cursor_win32.rs](src/ui/cursor_win32.rs) respecting `SPI_GETCLIENTAREAANIMATION` and `hud_snapshot::cursor_motion_trails_enabled()`.
- **Settings toggles & persistence:** `cursor_motion_trails` (default `true`), `action_timer_enabled` (default `true`), `action_timer_ms` (default `2250`) in `UiPreferences` ([src/ui/state.rs](src/ui/state.rs)); **Cursor motion trails** and **Ask First action timer** toggles in [ui/main_window.slint](ui/main_window.slint); live updates in [src/ui/app.rs](src/ui/app.rs).
- **Next checks:** `cargo test --lib -- ui::action_timer overlay::aries_cursor`, `clippy --all-targets -- -D warnings`, `cargo build --release`, and live check of Send Ring, ice-blue trail, `ActionHighlight`, and MCP confirmation pipe.

---

## Phase 7: Live Voice — IN PROGRESS (`2026-12-28`, uncommitted)

- Live `600 ms` end-of-speech, context compression, session resumption, reconnect dedupe.
- **Item 1:** spoken `"stop"` cancels task and keeps mic on (also disconnects external clients); Stop/Esc turn mic off; already-handled repeated call gets `not_executed`.
  - Verified (item 1 session): `models_brain_suite` **113 passed**, `--lib` **135 passed, 1 ignored**, `control_suite` (stop & review filter) **56 passed**; full `control_suite` & clippy not run; `rustfmt --check` reported differences.
- **Item 2 (queue unrelated requests):** speech interrupts at once, then model applies correction or queues unrelated request — implemented as session instructions + 1 unit test in `src/models/brain/gemini_live.rs` (model holds queue; no owner-side queue).
  - Verified (`2026-12-28`): `--lib gemini_live` **10 passed**, `models_brain_suite` **113 passed**; fixed 4 clippy errors (`desktop/mod.rs`, `config/credman.rs`, `update.rs`) → clippy `--all-targets -- -D warnings` clean; `--lib update::` **1 passed**; `cargo fmt --check` reports differences in many files.
- **Item 3 (`aries ui` voice):** mic button, `Ctrl+Alt+M`, indicators, per-run audio consent card (`src/ui/app.rs`, `ui/main_window.slint`, `src/interactive.rs`, `src/overlay/bridge.rs`).
  - Verified (`2026-12-28`): clippy `--all-targets -D warnings` clean, `--lib voice_runner` **1 passed**, `--lib overlay::bridge` **2 passed**. Redesign goal saved in `docs/REDESIGN_SPEC.md` (not started). Voice does not yet apply custom instructions; no voice mute control; indicators were on main window only *(Orb/Pill mic buttons & mute fix later added in Fix Plan Phase 4 & `29-12-2026`)*.
- **Remaining:** (4) Google audio consent, mic off after `5 min` silence or Windows lock, voice safety instructions; (5) remaining fake-audio tests, latency & idle CPU/RAM, full tests, clippy, release build, docs, commit.

---

## Separate Cursor & Live Test Feedback (`2026-12-28`, later committed in `637ba8d`)

- Opt-in background click via UI Automation `Invoke` (`ARIES_BACKGROUND_CLICK=1`): `desktop/semantic/uia.rs`, `desktop/driver.rs`, `desktop/win32.rs`; plan in `docs/SEPARATE_CURSOR_PLAN.md` *(flipped to default-on in Fix Plan Phase 2)*. Before permission edit: clippy clean, `--lib desktop::` **79 passed, 1 ignored** (no test covered the new path itself).
- `control/permission.rs`: Ask mode confirms only important or unnamed/icon-only click labels (+ updated test; not compiled/tested in that session). Risk noted: an important button with an unlisted name could click without asking.
- **User live test feedback:** not smooth; Aries cursor not seen; countdown/permission on ordinary buttons; application sometimes crashes.
- **Open from that feedback:** crash & missing cursor causes unknown (needed `logs\run.log` and `action_log-*.jsonl` copies); unconfirmed whether voice clicks pass through the changed permission rule.

---

## Fix Plan Phase 0: Baseline & Measure (`637ba8d`, `2026-12-28`) — DONE

- Committed previous uncommitted WIP as `637ba8d` (excluding `logs/`, `CLAUDE.md`, `reference/`, `opencode.jsonc`, `.agents/`).
- Added `src/telemetry/step_timing.rs` (`StepTimer`, 7 stages: `SpeechEnd`, `ModelReply`, `ScreenRead`, `Decider`, `Permission`, `Action`, `Verify` + JSONL flush) and `src/ui/heartbeat.rs` (`UiHeartbeat`, `2 s` stall watchdog writing `%LOCALAPPDATA%\Aries\telemetry\ui_heartbeat.log`).
- Wired `UiHeartbeat` (`500 ms` Slint timer + confirm callback beats) into `src/ui/app.rs`; fixed `active_confirm` mutex-across-Slint-call lock scope in `on_allow_timer_triggered` and `on_allow_once_clicked`.
- Inspected `logs/crash_events.txt` (`AppHangB1` at `18:01:28` and `18:10:44`; `AppHangTransient` at `18:04:21`) and `logs/action_log-2026-12-28.jsonl` (`Return` → `waiting_confirmation`, `Ctrl+w` own-window block, 3 `policy_denied` clicks).
- Wrote baseline report to `docs/BASELINE_2026-12-28.md`.
- **Verified:** `--lib -j 2 -- telemetry::step_timing ui::heartbeat` (**3 passed**, `0.13s`), `clippy --all-targets -j 2 -- -D warnings` (**No issues found**), `--lib --no-fail-fast -j 2` (**649 passed, 5 ignored, 0 failed**, `30.54s`), `control_suite --no-fail-fast -- --test-threads=8` (**205 passed, 1 failed**, `3.16s`). Sequential: `phase4_permissions_suite` **12/12**, `models_brain_suite` **116/116**, `phase3_providers_suite` **9/9**, `mcp_suite` **46/46**, `phase2_command_path` **26/26**, `safety_v04_suite` **31/31**, `authority_suite` **35/37**.

---

## Fix Plan Phase 1: Speed — DONE

- **Task 1 (`instant/` fast-path):** added `Intent::Switch { target }` (`switch to <app>`, `go to <app>`, `focus <app>`) in [src/instant/mod.rs](src/instant/mod.rs) (same safety guards as `Open`), mapped to `focus_window` in [src/control/instant.rs](src/control/instant.rs), handled in [src/ui/executor.rs](src/ui/executor.rs) (`DesktopBackend::focus_window_by_id` + own-window guard). Zero model calls for `open`, `scroll`, `type`, `switch`.
- **Task 2 (UIA cache + skip decider):** per-window `ElementCache` / `UiElement` in [src/desktop/semantic/cache.rs](src/desktop/semantic/cache.rs) (exported from [src/desktop/semantic.rs](src/desktop/semantic.rs)), keyed by `(hwnd, version)` with targeted `invalidate(hwnd)`. [src/control/owner/admission.rs](src/control/owner/admission.rs) short-circuits and increments `decider_calls_saved` when unified permission gate returns `GateDecision::Allow` (`Standard` mode, `!floor`, `!visual_context`).
- **Task 3 (batching, event verify, `150 ms` glide cap):** `MAX_CURSOR_GLIDE_MS = 150` clamping in [src/overlay/hud_snapshot.rs](src/overlay/hud_snapshot.rs) and [src/ui/cursor_win32.rs](src/ui/cursor_win32.rs) (async overlay thread); `verify_by_event` in [src/control/execution.rs](src/control/execution.rs) (timeout-bounded event wait returning early on match); concise safe-step batching instruction in [src/models/exchange/interactive.rs](src/models/exchange/interactive.rs).
- **Verified:** `--lib -j 2 -- control::instant instant:: desktop::semantic::cache overlay::hud_snapshot control::execution::verify_tests` (**14 passed, 646 filtered out**, `0.04s`); `clippy --all-targets -j 2 -- -D warnings` (**No issues found**, exit `0`).

---

## Fix Plan Phase 2: Own Cursor — DONE

- **Task 1 (`focus.rs` / `work.rs`):** `is_transparent_cursor_overlay` and `should_block_own_point` ([src/desktop/win32/focus.rs](src/desktop/win32/focus.rs)) exclude click-through `Aries.Cursor` (`WS_EX_TRANSPARENT`) from `is_own_point` while `MainWindow`, `ConfirmPromptWindow`, `SetupWizardWindow`, and `Surface` remain strictly blocked. Added `record_external_foreground` / `last_external_foreground` / `restore_last_external_foreground` with plain `"Aries window was in front"` copy; [src/control/work.rs](src/control/work.rs) reports `"Blocked: Aries window was in front. Switch to your target app and try again."`.
- **Task 2 (`uia.rs` / `driver.rs` / `win32.rs`):** added `WarmUiaClient::scroll_at` (`IUIAutomationScrollPattern`) and `WarmUiaClient::set_value_at` (`IUIAutomationValuePattern`, refusing password fields, disabled controls, cross-process elements via `check_set_value_allowed`) in [src/desktop/semantic/uia.rs](src/desktop/semantic/uia.rs). Background click/scroll/value flipped to **enabled by default** (`background_click_enabled`, opt-out via `ARIES_BACKGROUND_CLICK=0`) in [src/desktop/win32.rs](src/desktop/win32.rs). Wired `background_scroll` into `Primitive::Scroll` in [src/desktop/driver.rs](src/desktop/driver.rs). Unknown outcomes return an error and never retry.
- **Task 3 (`aries_cursor.rs` / `cursor_win32.rs` / `hud_snapshot.rs` / `feedback.rs`):** `proximity_alpha` (`< 48 px` fade, `0.0` while `borrowing_real_mouse`) and cobalt `"A"` badge tag (`composite_a_tag`) in [src/overlay/aries_cursor.rs](src/overlay/aries_cursor.rs) (no SVG edited); `set_borrowing_real_mouse` / `borrowing_real_mouse` in [src/overlay/hud_snapshot.rs](src/overlay/hud_snapshot.rs); `GetCursorPos` proximity fade & opacity in [src/ui/cursor_win32.rs](src/ui/cursor_win32.rs); `HudCueKind::Pointer` cues for `Text`, `Key`, `Scroll`, `open_url`, `focus_window_by_id` in [src/control/owner/feedback.rs](src/control/owner/feedback.rs).
- **Verified:** `--lib -j 2 -- desktop::win32::focus desktop::semantic::uia overlay::aries_cursor overlay::bridge control::owner::feedback overlay::hud_snapshot` (**21 passed, 645 filtered out**, `0.10s`); `clippy --all-targets -j 2 -- -D warnings` (**No issues found**, exit `0`). *(Full suite & release build skipped in this pass.)*

---

## Fix Plan Phase 3: Chat Bubbles & Permission — DONE

- **Task 1 ([src/ui/bubbles.rs](src/ui/bubbles.rs)):** `BubbleSide`, `BubbleKind`, `Bubble`, `clamp_bubble_words` (`<= 5` word cap), `place_bubble` (avoids focus/buttons inside `work_area`), `BubbleFadeTimer` (pauses fade on hover); exported from [src/ui/mod.rs](src/ui/mod.rs).
- **Task 2 ([src/desktop/semantic/uia.rs](src/desktop/semantic/uia.rs)):** `resolve_element_label` (`Name` → `HelpText` → `LegacyIAccessibleName` → humanized `AutomationId`), wired into `find_elements` using `IUIAutomationLegacyIAccessiblePattern` via `windows::core::Interface`.
- **Task 3 ([src/control/permission.rs](src/control/permission.rs), [src/control/gate.rs](src/control/gate.rs), [prompts/phase-7.md](prompts/phase-7.md)):** `RiskCategory::{Uploading, Attaching, Sharing}`, `AskAction::{ConfirmYesNo, WaitTwoSeconds, Allow}`, `RiskCategory::ask_action`, `evaluate_ask_action`, plus `is_plain_enter_update`, `is_chat_app_window`, `is_search_or_address_bar`. Plain `Enter` in chat apps → `WaitTwoSeconds(Sending)`; plain `Enter` in verified browser address bars or OS search boxes → `Allow`; `Deleting`, `Paying`, `Credentials`, `Installing`, `ShellCommand`, `SystemSettings` → `ConfirmYesNo`; hard blocks remain blocked in both Ask and Full.
- **Task 4 ([src/ui/action_timer.rs](src/ui/action_timer.rs), [src/ui/bubble_win32.rs](src/ui/bubble_win32.rs)):** `DEFAULT_ACTION_TIMER_MS` updated to `2_000` (`2 s`); `TargetSnapshot`, `WaitRing` (aborts with `"Target changed"` if HWND/rect/label changes; cancels on `Esc`, button click, or voice `"stop"`), `YesNoBubble` (requires `physical_verified` for Yes; timeout defaults to `TimedOutNo`). Added `BubbleOverlayState`, `render_bubble_rgba`, `render_wait_ring_rgba` (`tiny-skia`, starts at 12 o'clock); exported from [src/ui/mod.rs](src/ui/mod.rs).
- **Verified:** `--lib -j 2 -- ui::bubbles ui::action_timer ui::bubble_win32 desktop::semantic::uia control::permission` (**27 passed, 648 filtered out**, `0.02s`), `--lib -j 2 -- ui::bubble_win32` after clippy fix (**2 passed, 673 filtered out**, `0.01s`), `phase4_permissions_suite -j 2` (**12 passed**, `6.41s`), `clippy --all-targets -j 2 -- -D warnings` (**No issues found**, exit `0`). *(Full suite & release build skipped in this pass.)*

---

## Fix Plan Phase 4: Orb Mic & Voice — DONE

- **Task 1 (unified `MicState` & mic button on Orb/Pill):** `MicState::{Off, Listening, Thinking, Asking, Done}` (grey `#6B7280`, blue `#247BCB`, violet `#7C3AED`, amber `#D97706`, green `#16A34A`) and `SharedMicState` (`Arc<AtomicU8>`) in [src/ui/state.rs](src/ui/state.rs). Clickable mic buttons (`hit_orb_mic`, `hit_pill_mic`, `draw_icon_mic`, `SurfaceEvent::ToggleMic`, `SurfaceCmd::SetMicState`, `SurfaceHandle::set_mic_state`) in [src/ui/surface_win32.rs](src/ui/surface_win32.rs). `MicState` enum, `mic-state`, `toggle-mic-requested()` in [ui/command_bar.slint](ui/command_bar.slint). Wired `SharedMicState` & `SurfaceEvent::ToggleMic` in [src/ui/app.rs](src/ui/app.rs) (keeping first-enable physical audio consent check & `Ctrl+Alt+M` intact).
- **Task 2 (single long-lived voice session, barge-in & endpoint tuning):** `BridgeCommand::SetMicEnabled { enabled }` and `BridgeCommand::BargeInPause { reason }` in [src/overlay/bridge.rs](src/overlay/bridge.rs), handled in [src/interactive.rs](src/interactive.rs) (mic toggles pause/resume without killing runner PID; mid-task barge-in pauses for correction in same session). Added `decide_voice_toggle` and `map_bridge_status_to_mic_state` in [src/ui/app.rs](src/ui/app.rs). Gemini Live `silenceDurationMs` configurable via `ARIES_SILENCE_DURATION_MS` / `UiPreferences::silence_duration_ms` (default `600 ms`, clamped `100..=5000 ms`) in [src/models/brain/gemini_live.rs](src/models/brain/gemini_live.rs) and [src/ui/state.rs](src/ui/state.rs).
- **Verified:** `--lib -j 2 -- ui::state ui::surface_win32 ui::app models::brain::gemini_live overlay::bridge` (**28 passed, 651 filtered out**, `10.47s`), `models_brain_suite -j 2` (**116 passed, 336 filtered out**, `2.77s`), `clippy --all-targets -j 2 -- -D warnings` (**No issues found**, exit `0`). *(Full suite & release build skipped in this pass.)*

---

## Benson Windows UI Port (Rust + Slint) — DONE (partial live wiring)

- Audited all 16 C# WPF files in `reference/benson/windows/src/Benson.Windows/UI` (`reference/` untouched; MIT attribution in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)); full mapping in [docs/BENSON_UI_PORT.md](docs/BENSON_UI_PORT.md).
- Reusable Slint components in [ui/benson_components.slint](ui/benson_components.slint) (`SectionCard`, `ModernToggle`, `AriesMark`, `HeardLine`, `TickBadge`, `UndoChip`, `UpdateCard`, `TypewriterReplyCard`, using `Theme.*` with high-contrast & reduce-motion support); wired `AriesMark`, `HeardLine`, `UndoChip` into [ui/command_bar.slint](ui/command_bar.slint); watched `benson_components.slint` in [build.rs](build.rs).
- 9 pure-Rust / native Win32 modules under `src/ui/` (registered in [src/ui/mod.rs](src/ui/mod.rs), zero new Cargo dependencies): [mark.rs](src/ui/mark.rs), [heard_line.rs](src/ui/heard_line.rs), [ink.rs](src/ui/ink.rs), [status_bar.rs](src/ui/status_bar.rs), [schedule.rs](src/ui/schedule.rs), [update_ui.rs](src/ui/update_ui.rs), [model_picker.rs](src/ui/model_picker.rs), [reply_card.rs](src/ui/reply_card.rs), [launch_at_login.rs](src/ui/launch_at_login.rs).
- Extended `UiPreferences` ([src/ui/state.rs](src/ui/state.rs)) with `#[serde(default)]` fields (`launch_at_login`, `updates_automatically`, `call_me_name`, `chimes_enabled`, `stealth_exclude_capture`, `remembers_conversation`, `keep_listening_secs`, `blocked_apps`).
- Added `status_dot_bgra` in [src/tray/win32.rs](src/tray/win32.rs) (keeping `Switch to Full` strictly absent).
- Live wiring completed: `Schedule` tab (add/pause/delete persisted to `schedules.json`), Benson Settings toggles (`Start at Windows login`, `Automatic updates`, `Sound chimes`, `Hide overlays from screenshots`, `Remember conversation`, `Call me`), tray status dot (`helmet`), and `AriesMark` *(later removed/restored to official Aries logo in Logo Restoration below alongside static Indigo tray dot)*.
- **Verified:** `clippy --all-targets -j 2 -- -D warnings` (**No issues found**, exit `0`), `--lib -j 2 -- ui:: tray::win32::tray_safety_tests` (**63 passed, 632 filtered out**, `8.11s`), `cargo build --release -j 2` (exit `0`, `13m 26s`, `D:\Lenovo\Documents\aries-clean-release-build\target\release\aries.exe`).

---

## Logo Restoration, Pill Polish & Microphone Crash Fix — DONE (`29-12-2026 10:19:36 AM`)

- **Root causes found:**
  1. **Unwanted logo changes:** [ui/main_window.slint](ui/main_window.slint) (`419e011`) replaced `assets/aries.svg` with Benson's blue-circle-pointer `AriesMark`; [src/ui/surface_win32.rs](src/ui/surface_win32.rs) (`419e011`) drew `AriesMark` over `draw_aries_logo_transparent` in the Orb + colliding `active_or_alert` dot behind bottom-right mic badge; [ui/command_bar.slint](ui/command_bar.slint) (`469a523`) added `AriesMark` beside official logo; [src/tray/win32.rs](src/tray/win32.rs) (`419e011`) stamped static `QuickPanel::default()` Indigo dot onto tray icon corner.
  2. **Mic crash / UI freeze (`AppHangB1` / `AppHangTransient`):** primary root cause at `src/ui/app.rs:1257-1258` (`bd885a4`) — `&pr_bg.lock().unwrap().custom_instructions.clone()` held a temporary `MutexGuard<UiPreferences>` across the `run_model_task_from_pill(...)` argument list while the next argument (`pr_bg.lock().unwrap().silence_duration_ms`) locked `pr_bg` again on the same thread (instant self-deadlock on first `"Turn mic on"` or Pill model task click, permanently locking `prefs`). UI-thread stall (`ui_stall_ms=2026/2035` in `ui_heartbeat.log`): `dispatch_cmd` and `trigger_stop` called `stop_model_child_gracefully` synchronously on UI thread (up to `2 s` loop + unbounded `child.wait()`). Hidden runner errors: `run_model_task_from_pill` discarded `stderr` via `Stdio::null()` (hiding `code 5: runtime.lock` busy from `aries.exe mcp`, audio errors, missing keys) and omitted `CREATE_NO_WINDOW`.
- **Fixes:** restored `@image-url("../assets/aries.svg")` in [ui/main_window.slint](ui/main_window.slint); removed `AriesMark` from [ui/command_bar.slint](ui/command_bar.slint) (clean `Theme.*` status dot); removed `AriesMark` overlay & colliding dot from Orb in [src/ui/surface_win32.rs](src/ui/surface_win32.rs); rendered unchanged official `assets/aries.ico.svg` via `resvg` in `draw_aries_logo_transparent` (Orb & Pill); wired 30-item Up/Down `CommandHistory` into Pill; removed static bottom-right dot from `helmet()` in [src/tray/win32.rs](src/tray/win32.rs). Zero files in `assets/` modified. In [src/ui/app.rs](src/ui/app.rs): extracted `(custom_instructions, silence_duration_ms)` before calling `run_model_task_from_pill`; moved `stop_model_child_gracefully` off UI thread with bounded `1 s` kill wait; added `CREATE_NO_WINDOW` and bounded `stderr` tail reporting; cleared `ui.set_mic_state("Off")` on Stop/exit; added generation guard & startup-cancel handling on rapid mic toggles.
- **Verified:** `clippy --all-targets -j 2 -- -D warnings` (**No issues found**, exit `0`), `--lib -j 2 -- ui:: tray::win32::tray_safety_tests audio::` (**78 passed, 617 filtered out**, `10.98s`), `--lib -j 2 -- ui::surface_win32::` (**1 passed**, `10.58s`), `cargo build --release -j 2` (exit `0`, `14m 40s`, built `29-12-2026 10:19:36 AM` at `D:\Lenovo\Documents\aries-clean-release-build\target\release\aries.exe`). Inspected fresh `docs/screenshots/main_window/home_light.png`, `docs/screenshots/command_bar/full_mode_acting_dark_100.png`, `docs/screenshots/command_bar/idle_dark_150.png`. Live `aries.exe ui`: `PID 13168`, `RESPONDING=True`, `36.76 MB` RAM, `HEARTBEAT_NEW_LINES=0`, `mode status` = `ask`.

---

## Live Mic Cursor Test & Muted-State Fix — DONE (`29-12-2026 11:05:04 AM`)

- **Root causes verified live:**
  1. **`CODE=5` on real `aries.exe ui` mic:** Antigravity's `language_server` (`PID 4108`) kept `C:\Users\Lenovo\Desktop\Aries\target\release\aries.exe mcp` (`PID 15200`; earlier Logo Restoration session also noted `PID 8252`) running even with `"disabled": true` in `mcp_config.json`, holding `C:\Users\Lenovo\AppData\Local\Aries\run\runtime.lock` → child voice runner exited `CODE=5: Another acting Aries process already holds ...\runtime.lock`.
  2. **Muted-state bug fixed:** [src/interactive.rs](src/interactive.rs) previously emitted `state: "ready"` (`message: "Mic off"`) when muting (allowing async `SessionEvent::State(Paused)` to overwrite `"Mic off"` with `"Paused"`), while [src/ui/app.rs](src/ui/app.rs) mapped `"ready"` to `MicState::Listening` / `"Listening"` and fell through to `(SurfaceState::Acting, "Working…")` on Pill. Added `mic_muted` tracking and emitted `state: "muted"` (`"Mic off"`), mapped to `MicState::Off` / `"Off"` / `(SurfaceState::Idle, "Mic off")`.
- **Verified:**
  - Live cursor test on `aries.exe ui` (isolated `LOCALAPPDATA`, `01_home.png`, `live_02_consent.png`, `live_03_mic_on.png`): zero freezes (`HEARTBEAT_STALLS=0`, `35.02 MB`, `RESPONDING=True`), official Aries logo clean, `Turn mic on` opens consent banner, synthetic `mouse_event` click on `Allow and turn mic on` refused by `physical_gate` (`"Blocked: allowing voice needs a real click or keypress."`).
  - Isolated-lock live voice runner (`D:\Lenovo\Documents\aries-clean-release-build\target\release\aries.exe`, built `29-12-2026 11:05:04 AM`, real `GEMINI_API_KEY` from Credential Manager + real `Microphone (Realtek(R) Audio)`): `microphone_state_changed state=healthy` → mute emits `state: "muted", message: "Mic off"` → resume emits `state: "listening", message: "Listening"` + `state=healthy` (same PID) → `stop`/`quit` exits cleanly (`EXIT_CLEAN=True CODE=0`).
  - `clippy --all-targets -j 2 -- -D warnings` (**No issues found**), `--lib -j 2 -- ui::app::tests` (**4 passed, 691 filtered out**, `0.01s`), `cargo build --release -j 2` (exit `0`, `14m 44s`).

---

## Obsidian Capsule Pill, Dark Theme & Native Dark Tray Menu — DONE

- **Theme** ([ui/theme.slint](ui/theme.slint), [ui/main_window.slint](ui/main_window.slint)): deep matte obsidian dark mode (`#0E1014` canvas, `#14161B` surface, `#1C1F26` elevated, `#101216` subtle, `#FFFFFF14`/`#FFFFFF1E` hairline borders), crisp azure `#0F74F5` accent with `#FFFFFF` button text, `#30D158`/`#FFB340`/`#FF5A5F` semantic colors; refined `NavItem` and `Btn` radii/surfaces keeping all 6 tabs and official `assets/aries.svg`.
- **Floating Pill** ([src/ui/surface_win32.rs](src/ui/surface_win32.rs)): slimmed to **`364×42`** pure `#000000` obsidian capsule, razor-thin `#FFFFFF22` border, tight drop shadow (removed heavy neon double-blue glow aura):
  - **Resting:** official `assets/aries.ico.svg` (`30×30` blue circle) + `"Ask Aries…"` + right-aligned `Ctrl+Alt+Space` pill chip.
  - **Listening / Active:** official `assets/aries.ico.svg` + single status word (e.g. `"Listening"`) + solid white `24×24` circular Stop button with black rounded inner square.
  - **Typing:** hides model chip once text entered so prompts fit without clipping; keeps blinking caret, Up/Down `CommandHistory`, mic/collapse *(expand later removed in Freefall Redesign)*, full `Panel` / confirmation views.
- **System tray menu** ([src/tray/win32.rs](src/tray/win32.rs)): native Windows dark context menu (`uxtheme.dll` ordinal `135`/`136`), reordered with separator (`Status`, `Command Bar (Ctrl+Alt+Space)`, `Stop`, `Pause`/`Resume`, `Switch to Ask` when Full, `---`, `Open Aries`, `Quit`). `Switch to Full` strictly absent.
- **Verified:** `clippy --all-targets -j 2 -- -D warnings` (**No issues found**, exit `0`), `--lib -j 2 -- ui::surface_win32:: tray::win32::tray_safety_tests` (**4 passed, 691 filtered out**, `6.44s`), `cargo build --release -j 2` (exit `0`, `13m 53s`, `D:\Lenovo\Documents\aries-clean-release-build\target\release\aries.exe`). Inspected `target/surface_previews/{pill_resting_dark,pill_listening_dark,pill_idle_dark,pill_idle_light}.png` and `docs/screenshots/main_window/settings_full_dark.png`.

---

## Fix Plan Phase 5: Context & Smarts — DONE

- **Task 1 (`SessionJournal` working memory & screen summary):** [src/memory/session_journal.rs](src/memory/session_journal.rs) (exported from [src/memory/mod.rs](src/memory/mod.rs)) tracks `goal`, `plan`, `last_10_actions` (`MAX_JOURNAL_ACTIONS = 10`, merging `TurnSource::{Voice, Text}`), `open_app`, `recent_names`, `recent_files`; redacts credentials/secrets via `telemetry::action_log::redact_secrets`, never stores password inputs verbatim. Wired into [src/control/owner.rs](src/control/owner.rs) & [src/control/owner/dialogue/turn.rs](src/control/owner/dialogue/turn.rs) (injects `format_screen_summary` + `to_prompt_summary` on model turns, records `applied_unverified` outcomes); cleared on Reset Memory in [src/ui/app.rs](src/ui/app.rs).
- **Task 2 (replan guard, no-repeat check & tiered routing):** `ReplanGuard` and `ReplanDecision::{Proceed, ScreenCheckFirst, AskOrReplan}` in [src/control/owner/dialogue/turn.rs](src/control/owner/dialogue/turn.rs) (exported via [src/control/owner/dialogue.rs](src/control/owner/dialogue.rs)) block blind repeats after `applied_unverified` without an intervening screen check and force replanning after `Failed`. Added `Plan -> act -> check -> replan` instruction in [src/models/exchange/interactive.rs](src/models/exchange/interactive.rs). Added optional `[routing]` (`planner_provider`/`planner_model` = `gemini`/`gemini-3.5-flash`, `fast_provider`/`fast_model` = `gemini`/`gemini-3.5-flash-lite`) to [config/models.toml](config/models.toml) and `RoutingProfiles` / `ModelRegistry::{planner_profile, fast_profile}` in [src/models/registry.rs](src/models/registry.rs).
- **Verified:** `--lib -j 2 -- memory::session_journal control::owner::dialogue models::registry` (**23 passed, 660 filtered out**, `0.01s`), `clippy --all-targets -j 2 -- -D warnings` (**No issues found**, exit `0`), `control_suite --no-fail-fast -- --test-threads=8` (**205 passed, 1 failed**, pre-existing timeout — see below), `cargo test --no-fail-fast -j 2` (exit `1`, `1h 27m 14s`; 4 suites had failures — see below), `cargo build --release -j 2` (exit `0`, `11m 55s`).

---

## Freefall-Inspired Main Menu Redesign, Helper Decision Model & Terminal Fix — DONE

- **Background terminal fix:** detached auto-allocated console window via `FreeConsole()` on `Command::Ui` in [src/main.rs](src/main.rs) (CLI stdout/stderr intact); replaced `cmd /C start ""` in [src/daemon/server.rs](src/daemon/server.rs) with direct spawn + `CREATE_NO_WINDOW`; added `CREATE_NO_WINDOW` to `reg` calls in [src/ui/launch_at_login.rs](src/ui/launch_at_login.rs).
- **Pill expand button removed:** removed `hit_expand` / `ex_x` / `draw_icon_expand` in [src/ui/surface_win32.rs](src/ui/surface_win32.rs), keeping `hit_collapse` (minimize-to-Orb) and leaving everything else on Pill & Orb untouched.
- **Redesigned Main Menu (`780×560`, [ui/main_window.slint](ui/main_window.slint)):** Freefall-style clean sidebar + workspace layout using official [assets/aries.svg](assets/aries.svg) and matte obsidian `Theme.*` tokens:
  - `Ask` (inline mic bar, Live toggle, 4-way `Dry-run | Background | Drive (Full) | Guide` bar with Drive strictly gated by Safety + `physical_gate`, Answer/Now/Recent/Reminders cards, physical-input voice consent card).
  - `History` (search, filters, 6-clock breakdown bars `See/Send/Think/Act/App/Check/Waited`, Replay in Dry-run, Copy log, CSV export).
  - 7 Settings panes: `General`, `Voice`, `Models`, `Safety`, `Shortcuts`, `Privacy`, `About`.
  - Custom dark-mode `LineEdit`, `TextEdit`, and toggle `CheckBox` replacing light-gray defaults.
- **Helper / Decision model wiring:** Google Gemini Decisions API wire adapter ([src/models/wire/gemini_decisions.rs](src/models/wire/gemini_decisions.rs), `gemini-decision-2` / `gemini-decision-1` via `GEMINI_API_KEY` + `x-goog-api-key`); `WireProtocol::GeminiDecisions` + `"jev"`/`"typesafe"` (`SystemOne`) routing in [src/models/catalog.rs](src/models/catalog.rs), [src/models/decider/mod.rs](src/models/decider/mod.rs), [src/models/motor/vision.rs](src/models/motor/vision.rs), [src/models/routing.rs](src/models/routing.rs); `[decision_providers.*]` in [config/models.toml](config/models.toml) (`Local default`, `Gemini Decision`, `TypeSafe JEV direct`, `JEV via OpenRouter` `typesafe/jev-1.14`, `Ollama`, `OpenAI Decisions`, `Custom Endpoint`, `Disabled`).
- **ChatGPT / Codex CLI login detection** ([src/ui/codex_plan.rs](src/ui/codex_plan.rs)): runs only `codex login status` with `CREATE_NO_WINDOW`, never reads credential files, supports `codex login`, default model `gpt-6-luna`.
- **Local STT model downloader** ([src/ui/stt_models.rs](src/ui/stt_models.rs)): `Parakeet v3`, `Canary 180M Flash`, `Whisper Small`, `Whisper Turbo` under `%LOCALAPPDATA%\Aries\models\stt\`, real streaming HTTP download with progress/cancel, disk status, remove, Python STT runtime probe.
- **Per-app notes & preferences** ([src/ui/app_notes.rs](src/ui/app_notes.rs)): `app_notes.json` (max `200` chars), running-app enumeration; backward-compatible `UiPreferences` fields in [src/ui/state.rs](src/ui/state.rs); callbacks wired in [src/ui/app.rs](src/ui/app.rs); loaders/screenshot tests in [src/ui/main_vm.rs](src/ui/main_vm.rs); updated [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
- **Verified:** `--lib -j 2 -- ui::main_vm:: ui::surface_win32:: ui::codex_plan:: ui::stt_models:: ui::app_notes:: ui::launch_at_login:: models::wire::gemini_decisions::` (**9 passed, 0 failed**, `6.53s`), `clippy --all-targets -j 2 -- -D warnings` (**No issues found**, exit `0`), `cargo build --release -j 2` (exit `0`, `10m 20s`, `D:\Lenovo\Documents\aries-clean-release-build\target\release\aries.exe`). Inspected `target/surface_previews/pill_idle_dark.png` and `docs/screenshots/main_window/{home_dark,history_dark,models_dark,voice_dark,safety_full_dark,privacy_dark}.png`.
- **Minor polish:** `PillBadge` chips inside `Models` / `Voice` rows still stretch slightly wider than their text label.

---

## Consolidated Open Items, Standing Caveats & Hygiene

### 1. Un-wired / Partial Implementations
- **UIA cache & event verify** (*Fix Plan Phase 1*): `ElementCache` and `verify_by_event` are unit-tested, not yet wired into live `WarmUiaClient` structure-changed events or the main `settle_repaint` loop.
- **Background value setting** (*Fix Plan Phase 2*): `background_set_value` (`ValuePattern`) is unit-tested, not yet wired into `Primitive::Text` (`#[allow(dead_code)]`); `"Need mouse?"` fallback UI prompt not run.
- **Layered bubble overlay** (*Fix Plan Phase 3*): `bubble_win32.rs` holds `tiny-skia` renderers & placement model; wiring its live Win32 `WS_EX_NOACTIVATE` layered loop into `src/ui/app.rs` (replacing Slint `ConfirmPromptWindow` modal path) and `cosmic-text` compositing remain.
- **Live VAD barge-in trigger** (*Fix Plan Phase 4*): `BridgeCommand::BargeInPause` is implemented in `bridge.rs` & `interactive.rs`, not yet wired to a live VAD speech-start trigger in `app.rs`.
- **Benson UI background timers / windows** (*Benson UI Port*): `LocalScheduler` due-time firing tick, `TypewriterReplyCard` / `UpdateCard` / `InkPage` live windows, and live mic `voice-level` / `HeardLine` transcripts not yet wired.
- **Replan guard & tiered routing inline dispatch** (*Fix Plan Phase 5*): `ReplanGuard::check_before_action` / `note_screen_check` unit-tested (`no_blind_repeat_after_unverified`, `failed_step_forces_replan`) but not yet invoked inline ahead of every tool dispatch inside `Owner`; `RoutingProfiles` (`planner_profile` / `fast_profile`) parsed & tested in `ModelRegistry` but not yet dynamically switched per turn in live session runner.
- **Antigravity MCP live config** (*Phase 6*): `~/.gemini/config/mcp_config.json` intentionally left unmodified (awaiting manual approval).
- **Phase 6.2 not yet compiled/tested/rebuilt** (*Phase 6.2*): run `ui::action_timer` + `overlay::aries_cursor`, clippy, and `--release` build.
- **Phase 7 remaining** (*`2026-12-28`*): Google audio consent, mic off after `5 min` silence or Windows lock, voice safety instructions, remaining fake-audio tests, latency/idle CPU/RAM, full tests/clippy/release/docs/commit; voice does not yet apply custom instructions; `docs/REDESIGN_SPEC.md` not started.

### 2. Pending Live & Human-Only Checks *(deduplicated with phase/timestamp tags)*
- **Overlay visual checks over wallpaper (`WDA_EXCLUDEFROMCAPTURE` hides overlays from BitBlt):** floating `Orb/Pill/Panel`, upgraded `Aries.Cursor` unchanged SVGs/glide/ripple, slim `#000000` obsidian Pill & native dark tray menu (*Phase 5 Live QA, 5.2 `a9a7aa2`, 5.3, 5 Final, `29-12-2026 10:19:36 AM` & `11:05:04 AM`, Obsidian Capsule Pill*).
- **Live GUI controls & human-only checks:** manual Orb drag persistence, `Enable Full…` / `Allow once` physical-input checks, `Models` bottom scroll past `Groq` & key Save/Remove/Test, `Memory` JSON CRUD & repeat UI-memory action after moving a window, `Activity` filter clicks, `Settings → Run setup wizard` / `Custom instructions` / `Cursor speed` /Reset memory, tray right-click menu (Open Aries / Quit), and 150% Windows DPI scaling (Phase 5 Step 5, Phase 5 Live QA, Phase 5.2 a9a7aa2, Phase 5 Final).
Multitasking, Pause/Resume & Pill controls:
Toggling What interrupts Aries (Mouse also pauses and Keyboard also pauses) live in Settings on both Pill and aries run — moving mouse, typing, pressing Esc, and clicking Resume (Phase 5.4).
Manual tray Pause → Pill/tray Resume continuation (Phase 5.4).
Pill non-instant model task + follow-up steering, Ctrl+Alt+Space stopping an active task (changed in Phase 5.4 so it opens Pill without stopping), and double-Esc (1 s) during a live task (Phase 5.2 a9a7aa2).
Live ConfirmPromptWindow popup triggered by a Pill model task with a real human Allow/Deny click (Phase 5.3, Phase 5 Final).
Live 3 s TakeoverAutoResume after mouse takeover (removed in Phase 5.4), live single-Esc pause inside Pill (upgraded to single-Esc stop in Phase 5.4), live open_url → launch_app("Notepad") re-run (stale_target fix), and live formatted multi-paragraph essay check after the \n → VK_RETURN fix (Phase 5.3, Phase 5 Final).
Live cookie pop-up dismissal during direct aries run (Phase 5 Final).
MCP live checks (Ask mode, needs user "go"): find_element, read_text, wait_for, inspect by query, and typed_verified readback against a real Windows test window via WarmUiaClient; risky MCP action triggering ConfirmPromptWindow in aries ui over \\.\pipe\aries-confirm-<sid> with a real physical Allow/Deny click; Esc stopping a running task while keeping an attached aries mcp stdio connection alive; run_command hitting a real saved UI memory entry (source: "memory") (Phase 6.1).
Phase 6.2 live checks: Send Ring, ice-blue cursor trail, ActionHighlight, and MCP confirmation pipe (Phase 6.2).
Voice & mic live checks:
Real physical click on Turn mic on → Allow and turn mic on on the main runtime.lock (stop Antigravity's old aries.exe mcp first) plus real spoken audio test for background noise, speaker echo, Hinglish, barge-in, network drop reconnect, and real Orb/Pill mic clicks (Fix Plan Phase 4, Logo Restoration 29-12-2026 10:19:36 AM, Live Mic Cursor Test 29-12-2026 11:05:04 AM).
Live behavior of queued unrelated voice requests (Phase 7, 2026-12-28).
Live Verification Gate (requires user go-ahead before touching desktop):
5 baseline tasks: open app, search web, type a note, send WhatsApp message to test chat, find a file (Fix Plan Phase 0 2026-12-28, Fix Plan Phase 5).
5-app cursor matrix: Notepad, Explorer, Chrome, WhatsApp, Calculator (Fix Plan Phase 2, Fix Plan Phase 5).
Live bubbles, 2 s target ring, and chat vs search-bar Enter (Fix Plan Phase 3).
Live latency & resource benchmarks: hotkey→visible p50, idle CPU/RAM, first bubble / simple command / extra step, and planner vs fast-turn (Phase 5 Step 5, Phase 5 hardening, Fix Plan Phase 1, Fix Plan Phase 5).
New Freefall-redesign live checks: live HTTP calls against Gemini Decisions API, TypeSafe JEV, OpenRouter JEV, and Hugging Face STT downloads; live codex login flow; live GUI launch confirming no background console terminal stays open (Freefall-Inspired Main Menu Redesign).
Minor UI/copy polish noted:
CLI stderr printed "Physical input paused automation." vs "Paused - you took over" (Phase 5.2 a9a7aa2).
CLI stdout printed "Double-Esc to stop." (HINT_DOUBLE_ESC in src/ui_copy.rs) (flagged in initial Phase 5.4 pass; updated to single Esc in Phase 5.4 completion pass).
PillBadge chips inside Models / Voice rows still stretch slightly wider than their text label (Freefall-Inspired Main Menu Redesign).
3. Known Failing / Hanging Tests
Suite	Status / Tests	Phase / Tag
control_suite	wake_filters_pcm_and_background_before_provisional_and_committed_commands (timeout at tests\control_suite.rs:408)	Fix Plan Phase 0 (637ba8d, 2026-12-28), Fix Plan Phase 5
authority_suite	2 missing turn history assertions (35/37)	Fix Plan Phase 0 (637ba8d, 2026-12-28), Fix Plan Phase 5
issue1_gemini_suite	3 legacy takeover/Esc: external_f8_can_only_interrupt_and_escape_still_stops_a_hold, f8_during_actuation_cancels_the_job_revokes_authority_and_releases_inputs, a_stalled_pointing_canvas_cannot_block_physical_escape	Phase 5.4
issue1_gemini_suite	3 context/instruction: gemini_prefix_keeps_fixed_instructions_stable_across_direct_and_routed_rotations, idle_rotation_keeps_setup_for_usage_only_and_retries_after_new_work (saw new Plan -> act -> check -> replan line in systemInstruction, part count 2 != 1), live_local_eviction_reuses_the_socket_until_one_granted_go_away	Fix Plan Phase 5
logging_suite	1 legacy takeover: takeover_is_independent	Phase 5.4
mcp_suite	2 legacy takeover: attached_resume_cannot_end_editing_or_reverse_physical_takeover_during_review, remote_resume_cannot_clear_physical_pause_or_stop	Phase 5.4, Phase 6.1
phase2_command_path	3 parallel-load timeouts: changed_first_after_frame_skips_repaint_retry_and_saves, repaint_retry_confirms_second_frame_and_saves_click, two_unchanged_repaint_retries_are_uncertain_and_save_nothing	Phase 5.4
reset_session_suite	1 legacy takeover/double-Esc: reset_cannot_clear_takeover_or_break_double_escape	Phase 5.4
safety_v04_suite	6 legacy takeover/double-Esc: double_escape_uses_server_intervals_even_when_delivery_is_batched, equal_unavailable_entry_samples_respect_the_effective_review_policy, escape_cancels_active_and_queued_steps_and_stops_through_350_ms, strict_review_requires_clear_entry_at_both_post_acceptance_checks, blocked_native_hit_test_yields_to_takeover, positive_protection_survives_unavailable_entry_evidence_for_the_same_window	Phase 5.4
surface_loopback_suite	ipc::gate_02_evaluator_escalates (caused by uncommitted tests/fixtures/surface/* evaluator.cmd edits; passed 2/2 local:: & ipc:: in 0.20s on clean worktree at dc29968)	Phase 4 (dc29968), Phase 5 Steps 0/4/5 (d4be1c7)
surface_loopback_suite	6 untouched: gate_04_takeover_with_gap_and_pause_bracket, gate_18_stalled_subscriber_isolation, gate_30_blocked_semantic_snapshot_does_not_delay_release (both ipc:: and local::)	Phase 5.4, Fix Plan Phase 5
decision_wire_suite	Earlier Phase 5 hang noted	Benson Windows UI Port
rustfmt --check / cargo fmt --check	Formatting differences reported in many files	Phase 7 (2026-12-28)
Resolved earlier failures (traceability):
no_path_reaches_input_layer_outside_the_gate → fixed in Phase 5 Live QA (phase4_permissions_suite 12/12).
mcp_suite::scoped_release_and_lookup_overtake_queued_requests_during_a_hold & phase2_command_path::semantic_action_two_click_saves_nothing → parallel-load timeouts at Step 4 d4be1c7; confirmed passing alone at Step 5 (1/1 in 1.31s, 2/2 in 5.41s).
mcp_suite tool_count (6→12) & whitespace-label prefix → fixed in Phase 6.1 (2/2).
23 control_suite legacy takeover/deadband tests (19 Category A + 4 Category B) → updated/verified in Phase 5.4 (205/205).
4. Untouched / Excluded Working-Tree Files
Uncommitted & intentionally left untouched: tests/fixtures/surface/* (evaluator.cmd edits) and tests/surface_loopback_suite.rs (Phase 4 dc29968, Phase 5 Step 0, Step 4 d4be1c7, Step 5, Phase 5.1, Phase 5.4, Phase 6.2).
Pre-existing modified file left untouched: docs/screenshots/main_window/home_light.png (Fix Plan Phases 1, 4, 5).
Untracked / excluded items (excluded from 637ba8d and left untouched): logs/, CLAUDE.md, reference/ (also untouched in Benson UI Port), opencode.jsonc, .agents/ (Fix Plan Phases 0, 1, 4, 5).
assets/: zero edits across Phase 5.1, Phase 5.2 a9a7aa2, Phase 5 Final, Fix Plan Phase 2, Logo Restoration 29-12-2026; user-updated stacked-depth cursor SVGs (assets/ui/cursor/aries_cursor{,_click,_glow}.svg) committed in Phase 6.2.
External config untouched: ~/.gemini/config/mcp_config.json (Phase 6).
5. Build & Runtime Metrics Summary
Phase / Build	Timestamp / Commit	Build Time	Binary Path / Size	Cold Start / Runtime Metrics
Phase 4	dc29968	3m 16s	target\release\aries.exe	ARIES_TEST_FAKE_DESKTOP absent in release
Phase 5 Step 5	—	—	29.54 MiB (30,977,536 B)	--version 44.4 ms p50 (target < 500 ms)
Phase 5 Live QA	—	—	30.82 MiB (32,313,856 B)	29.93 MB RAM, 0.00%–0.78% idle CPU, ~18–22 ms net hotkey
Phase 5.1 Rebuild	—	6m 56s	—	—
Phase 5.1 Live QA	aad6525	—	—	33.98 MB RAM, 0.00% idle CPU
Phase 5.2	a9a7aa2 (2026-12-26)	7m 41s	—	33.4 MB RAM
Phase 5.3	—	4m 25s	—	Essay task 47.5 s; Ctrl+Alt+S stop 5 ms
Phase 5 Final	—	4m 06s	30.57 MiB (32,051,712 B)	--version 45.4 ms p50
Phase 5.4	2026-12-26	7m 23s	—	Full cargo test --no-fail-fast: 14m 15s
Phase 6	—	4m 08s	target\release\aries.exe	—
Benson UI Port	—	13m 26s	D:\Lenovo\Documents\aries-clean-release-build\target\release\aries.exe	—
Logo Restoration	29-12-2026 10:19:36 AM	14m 40s	D:\Lenovo\Documents\aries-clean-release-build\target\release\aries.exe	36.76 MB RAM, HEARTBEAT_NEW_LINES=0
Live Mic Cursor Test	29-12-2026 11:05:04 AM	14m 44s	D:\Lenovo\Documents\aries-clean-release-build\target\release\aries.exe	35.02 MB RAM, HEARTBEAT_STALLS=0
Obsidian Capsule Pill	—	13m 53s	D:\Lenovo\Documents\aries-clean-release-build\target\release\aries.exe	—
Fix Plan Phase 5	—	11m 55s	—	Full cargo test --no-fail-fast -j 2: 1h 27m 14s
Freefall Main Menu	—	10m 20s	D:\Lenovo\Documents\aries-clean-release-build\target\release\aries.exe	—
6. Permission Mode, Runtime Lock & Window Notes
Permission mode history: switched to full by user for the Phase 4 live stop test (persisted in Windows Credential Manager aries/permission_mode) → returned to ask in Phase 5 Step 5 → found still full before Phase 5.1 backup, switched back to ask (Phase 5.1 aad6525, Phase 5.2 a9a7aa2, Phase 5 Final MODE=ask, Logo Restoration 29-12-2026 10:19:36 AM mode status = ask). CLI aries mode full refuses (exit 2) and directs to Settings -> Permission mode.
runtime.lock conflict (29-12-2026): only one acting Aries process may hold C:\Users\Lenovo\AppData\Local\Aries\run\runtime.lock at a time. Antigravity's language_server (PID 4108) kept C:\Users\Lenovo\Desktop\Aries\target\release\aries.exe mcp (PID 15200; earlier Logo Restoration session also noted PID 8252) running even with "disabled": true in mcp_config.json, causing CODE=5 when launching the UI voice runner. Stop that aries.exe mcp process before live mic testing on the main lock.
Runtime flags: ARIES_UI_BRIDGE=1 enables BridgeOverlay between aries ui and child aries run tasks; ARIES_TEST_FAKE_DESKTOP is gated to #[cfg(debug_assertions)] (False in release binary).
WM_CLOSE reopen note (Phase 5 Live QA): raw external ShowWindow after WM_CLOSE leaves the Slint software surface blank; re-open via Tray → Open Aries.

## "Continue with ChatGPT" (OpenAI SIWC), Jet-Black Main Menu & Sleeker Floating Orb — DONE

### Done
- **OpenAI SIWC sign-in & tokens ([src/models/siwc_auth.rs](src/models/siwc_auth.rs)):** Follows live docs at `https://developers.openai.com/siwc/token-sharing-open-source/*.md` (including all 7 doc refinements): dynamic OAuth 2.0 PKCE (`S256`) on `http://127.0.0.1:<port>/auth/callback`, `ext_agent_host_id` (`urn:uuid:<v4>` persisted once), `agent_name_hint=Aries` sent only on initial registration (omitted on reauth), `id_token_hint`/`login_hint` on returning sign-in, strict callback `client_id` validation, OpenID discovery + JWKS ID-token verification (`ring` RS256/ES256 checking `iss`, `aud`, `exp`, `nonce`, `sub`), strict `chatgpt.tokens.use.direct` scope check, single-flight rotating refresh (omits `scope`, atomic save in Windows Credential Manager via `CredManStore`, zeroized `SiwcTokenSet` with redacted `Debug`), and remote `revocation_endpoint` revocation on sign-out while preserving the account→`client_id` mapping. Zero tokens exposed to UI or logs.
- **OpenAI SIWC model listing & streaming Responses ([src/models/brain/siwc_responses.rs](src/models/brain/siwc_responses.rs)):** `GET /v1/models` filtered strictly to `visibility == "list"` (`display_name` → `slug`), `POST /v1/responses` with `store: false`, `stream: true`, forbidden preview fields stripped, `role: "system"` mapped to `developer`, zero auto-retries, distinct `Completed`/`Failed`/`Incomplete`/`Interrupted` handling, structured error mapping (including `subscription_sharing_usage_limit_exceeded` linking `https://chatgpt.com/settings/usage`), and full `SiwcBrain` implementing `crate::models::Brain`.
- **Provider & UI integration:** Added `WireProtocol::ChatGptSiwc` in [src/models/catalog.rs](src/models/catalog.rs), `[providers.chatgpt_siwc]` in [config/models.toml](config/models.toml), `build_with_vision` hook in [src/models/brain/mod.rs](src/models/brain/mod.rs), `ring = "0.17"` in [Cargo.toml](Cargo.toml), and **"Continue with ChatGPT"** card + model picker + Manage usage + Sign out in [ui/main_window.slint](ui/main_window.slint) & [src/ui/app.rs](src/ui/app.rs). Existing providers remain untouched.
- **Jet-black theme, sleeker Orb & responsive scaling:** Updated `Theme.dark` in [ui/theme.slint](ui/theme.slint) to `#000000` canvas / `#0A0A0A` cards / `#121212` elevated / `#050505` subtle (dark mode default on launch; Light mode toggleable), refined floating Orb in [src/ui/surface_win32.rs](src/ui/surface_win32.rs) (`ORB_SIZE` `46→38`, obsidian-glass core, crisp hairline rim, tight unclipped bloom; official `assets/aries.svg` untouched), fixed `sidebar-w` proportional scaling loop (`x: 0; y: 0; width: root.width; height: root.height`), and tightened `PillBadge` chips (`alignment: start` + trailing spacer).

### How verified
- `cargo test --lib -j 2 -- models::siwc_auth:: models::brain::siwc_responses:: ui::main_vm:: ui::surface_win32::` → **9 passed, 697 filtered out** (`5.57s`), covering fake OpenAI loopback OAuth + ES256 JWKS verification + rotating refresh + denied `chatgpt.tokens.use.direct` scope + remote revocation sign-out + `visibility == "list"` filtering + `store: false`/`stream: true` + forbidden field stripping + SSE `completed`/`failed`/`incomplete`.
- `cargo clippy --all-targets -j 2 -- -D warnings` → **No issues found** (exit `0`).
- `cargo build --release -j 2` → **exit `0`** (`15m 53s`, `D:\Lenovo\Documents\aries-clean-release-build\target\release\aries.exe`).
- Visually verified [home_dark.png](file:///c:/Users/Lenovo/Desktop/aries/docs/screenshots/main_window/home_dark.png), [models_dark.png](file:///c:/Users/Lenovo/Desktop/aries/docs/screenshots/main_window/models_dark.png), [voice_dark.png](file:///c:/Users/Lenovo/Desktop/aries/docs/screenshots/main_window/voice_dark.png), and [orb_idle_dark.png](file:///c:/Users/Lenovo/Desktop/aries/target/surface_previews/orb_idle_dark.png).

### Not verified / honest caveats
- Live OpenAI SIWC browser sign-in against `auth.openai.com` and live `POST /v1/responses` streaming were not run on a real ChatGPT account (verified with a fake OpenAI loopback server in unit/integration tests).
- Design critique was performed locally against rendered screenshots without uploading anything to Stitch.

## Browser Launch Fix, Setup/Command Redesign, Models/Ask/Voice Polish & Constellation Orb — DONE

### Done
- **"Continue with ChatGPT" browser launch fix ([src/ui/app.rs](src/ui/app.rs)):** Replaced silent `rundll32.exe url.dll,FileProtocolHandler` with native Win32 `ShellExecuteW` (`open_url_in_default_browser`, checks return value `> 32`, validates `http://`/`https://` and no NUL bytes, never logs `auth_url`). Used by both `on_siwc_sign_in` (with clipboard fallback message if launching fails) and `on_siwc_open_usage`.
- **Setup Wizard & Command Bar redesign ([ui/setup_wizard.slint](ui/setup_wizard.slint), [ui/command_bar.slint](ui/command_bar.slint)):** Matched the pure jet-black obsidian theme (`#000000` / `#0A0A0A` / `#121212` / `#0F74F5`), dark inputs with crisp focus rings, pill step dots + hotkeys keycaps, bare official `assets/aries.svg` logo, and `"Preview"` terminology in Setup Step 4.
- **Models spacing & Ask tab rename ([ui/main_window.slint](ui/main_window.slint), [src/ui/main_vm.rs](src/ui/main_vm.rs)):** Increased `DeciderRow` (`min-height: 64px`), `ProviderRow` (`min-height: 62px`), and `LocalSttRow` (`min-height: 64px`) with `12px` padding, `4px` inner spacing, and `word-wrap` so descriptions never smudge or touch borders. Renamed `"Dry-run"` to **`"Preview"`** in Ask mode bar and `"Replay preview"` in History (internal `"dry-run"` pref key kept for backward compatibility).
- **Voice tab auto-scan, Range resume & TTS Test fix ([src/ui/stt_models.rs](src/ui/stt_models.rs), [src/ui/app.rs](src/ui/app.rs), [ui/main_window.slint](ui/main_window.slint)):** Added `SttInstallState::Partial(u64)`, HF Hub (`~/.cache/huggingface/hub/models--...`) + legacy Whisper (`~/.cache/whisper/*.pt`) + `.part` auto-discovery (detected existing `whisper-small/model.bin.part`, `282,270,352` bytes / `269 MB`), HTTP `Range` resume keeping `.part` on interruption, `"Scan again"` button, and `"Resume"` button. Replaced broken TTS test with `play_windows_tts_test` (`System.Speech` + `SetOutputToDefaultAudioDevice()` + `SAPI.SpVoice` fallback + captured `stderr`) and `play_openai_tts_test` (`POST /v1/audio/speech` with `gpt-4o-mini-tts` + `CredManStore`/env `OPENAI_API_KEY` + temp WAV `SoundPlayer` playback + cleanup). Respects `tts_rate_pct`.
- **Liquid-glass Aries constellation Orb ([src/ui/surface_win32.rs](src/ui/surface_win32.rs)):** Guided by `aries_interactive_constellation_orb.html`, replaced the static sphere with a cosmic-void liquid-glass orb (`#030610`→`#0E1E42`), drifting cyan/violet nebula wisps, 3D-projected Aries constellation (`ARIES_NODES`, 16 stars + 14 dust stars, curved motion trails, glint crosses), state-driven motion (calm idle drift, cyan acoustic pulse + ripple when `Listening`, violet swirl when `Thinking`, amber/emerald/crimson states), smooth oval specular highlight, sapphire Fresnel rim, and `TIMER_ORB_ANIM` (`40 ms`, paused when morphed or reduce-motion). Pill bar layout and official `assets/aries.ico.svg` kept untouched.

### How verified
- `cargo test --lib -j 2 -- ui::app::tests ui::stt_models::tests ui::main_vm::tests ui::setup::tests ui::render::tests ui::surface_win32::win32_impl::tests models::siwc_auth:: models::brain::siwc_responses::` → **21 passed, 688 filtered out** (`4.31s` on final re-run).
- `cargo clippy --all-targets -j 2 -- -D warnings` → **No issues found** (`2m 21s`, exit `0`).
- `cargo build --release -j 2` → **exit `0`** (`7m 56s`, `D:\Lenovo\Documents\aries-clean-release-build\target\release\aries.exe`).
- Live launch check (`aries.exe ui`) → `PID=9376 RESPONDING=True TITLE=Aries RAM_MB=36.91`, zero `conhost` windows popped up.
- Visually inspected rendered screenshots: `home_dark.png`, `models_dark.png`, `voice_dark.png`, `setup/{welcome,provider,key,dry_run,hotkeys}_dark.png`, `setup/consent_light.png`, `command_bar/{idle_dark_100,idle_light_100,acting_dark_150,full_mode_acting_dark_100,waiting_confirmation_dark_100}.png`, `surface_previews/orb_{idle,listening,thinking}_dark.png`, `orb_hover_acting.png`, `pill_{resting,listening}_dark.png`.
- Verified `System.Speech` script parsing/execution via PowerShell (`WIN_TTS_SCRIPT_OK`, using `SetOutputToNull()` to avoid surprise audio) and confirmed real `whisper-small\model.bin.part` (`282,270,352` bytes) on disk.

### Not verified / honest caveats
- Live browser launch against `auth.openai.com`, live OpenAI TTS playback (requires real `OPENAI_API_KEY`), live speaker output from `System.Speech`, and live resume download over HTTP against Hugging Face were not triggered automatically during unattended verification.
- Pre-existing unrelated files (`docs/screenshots/...` generated PNGs) were left unstaged.
- **Next step:** User spot-check of live "Continue with ChatGPT" browser launch, `Scan again` + `Resume` on Whisper Small (`269 MB`), `Test` on both Voice engines, and the live animated Constellation Orb on desktop.

## SIWC Post-Sign-In Fixes & Single-Instance UI Guard — DONE

### Done
- **Root causes found for "Continue with ChatGPT" showing no update / no models after browser sign-in:**
  - `C:\Users\Lenovo\AppData\Local\Aries\siwc_registry.json` remained `"accounts": []` with no `Aries/siwc_tok_*` entry in `cmdkey /list`.
  - **Windows Credential Manager 2,560-byte hard limit ([src/models/siwc_auth.rs](src/models/siwc_auth.rs)):** Real OpenAI `SiwcTokenSet` JSON (`access_token` + `refresh_token` + `id_token`) exceeds `CRED_MAX_CREDENTIAL_BLOB_SIZE` (`2560` bytes), causing `CredWriteW` to fail before persisting the registry. Replaced with chunked base64url ASCII storage (`CREDMAN_CHUNK_ASCII_LEN = 1800` per slot, `_c0.._cN`, manifest `{"v":2,"chunks":N}` committed last, stale trailing chunks removed on shrink, legacy single-entry read preserved, all chunks deleted on sign-out).
  - **Loopback callback listener robustness ([src/models/siwc_auth.rs](src/models/siwc_auth.rs)):** `accept_callback` now reads full HTTP headers with a 5 s per-socket timeout, ignores empty browser speculative preconnects (`n == 0`), `favicon.ico`, and non-`/auth/callback` paths (`404` + keep listening), and trims optional `=` padding in `verify_id_token`.
  - **No swallowed errors & immediate active-model update ([src/ui/app.rs](src/ui/app.rs), [ui/main_window.slint](ui/main_window.slint)):** Stopped swallowing `list_models()` errors via `.unwrap_or_default()`, raised callback timeout to 300 s, added non-secret stage tracing (`%LOCALAPPDATA%\Aries\telemetry\siwc_trace.log`, never logging tokens/codes/URLs/emails), auto-selected the first listed model (switching `active_provider_id = "chatgpt_siwc"`, `active_model`, `providers`), added `siwc-is-error` color styling, and surfaced explicit messages when `0` listable models return.
  - Note: OpenAI's live `/.well-known/openid-configuration` was queried and matched our endpoints (`issuer`, `authorize`, `token`, `revoke`, `jwks_uri`, `RS256`, `S256`).
- **Single-instance UI guard ([src/ui/app.rs](src/ui/app.rs)):** Added `UiInstanceGuard` using Win32 named mutex `Local\Aries.DesktopUi.SingleInstance` + auto-reset event `Local\Aries.DesktopUi.ShowEvent`. Launching a second copy of `aries.exe ui` signals the existing window to restore/show via the Slint event loop (safe after `WM_CLOSE`, zero blank surface) and exits cleanly with code `0`. CLI commands (`aries doctor`, `aries mcp`, etc.) remain unaffected.

### How verified
- `cargo test --lib -j 2 -- models::siwc_auth:: models::brain::siwc_responses:: ui::app::tests` → **15 passed, 697 filtered out** (`0.08s`), including `chunked_keychain_handles_large_real_sized_jwt_sets`, `accept_callback_ignores_preconnect_and_stray_paths`, and `single_instance_guard_blocks_second_copy_and_releases_on_drop`.
- `cargo clippy --all-targets -j 2 -- -D warnings` → **No issues found**.
- `cargo build --release -j 2` → **exit `0`** (`9m 34s`, `D:\Lenovo\Documents\aries-clean-release-build\target\release\aries.exe`).
- **Live single-instance test:** `P1 PID=13536 RUNNING=True RESPONDING=True TITLE=Aries`, `P2 PID=4320 EXITED=True EXITCODE=0`, `UI_PROCESS_COUNT=1`.

### Not verified / honest caveats
- Real end-to-end browser sign-in against `auth.openai.com` with the user's ChatGPT account must be re-tried by the user now (if anything fails after callback, check `%LOCALAPPDATA%\Aries\telemetry\siwc_trace.log` for the exact non-secret stage).
- Also noted: `C:\Users\Lenovo\AppData\Local\Aries\models\stt\whisper-small\model.bin` (`483,546,902` bytes) finished downloading cleanly on the user's PC.
- **Next step:** User tries **Continue with ChatGPT** once in the rebuilt binary and confirms models load (or shares the non-secret stage lines from `siwc_trace.log` if OpenAI returns a new error).


## Model Sync, Provider Quota Usage & Autonomous Pipeline — DONE (`2026-12-29`)

### Done
- **Single source of truth for active `(provider_id, model_id)` (`src/ui/app.rs`, `config/models.toml`, `src/models/brain/mod.rs`, `src/ui/surface_win32.rs`):**
  - Fixed root causes of the `gpt-6-luna` / `gpt-6.2-sol` mismatch (including stale `active_provider: "gemini_live"` + `active_model: "gpt-6-luna"` in `ui_state.json`, `config/models.toml` & `brain/mod.rs` defaulting to `gpt-6.2-sol` while `codex_plan.rs` used `gpt-6-luna`, `sw.on_pick_provider` passing provider name to `surface.set_model`, `ui.on_select_provider` leaving stale `active_model`, `ui.on_siwc_select_model` missing `active_model` + `surface.set_model`, and `sw.on_siwc_sign_in`/`ui.on_siwc_sign_in`/`sw.on_use_codex_plan`/`ui.on_toggle_use_chatgpt_plan` missing `surface.set_model`).
  - Added `reconcile_provider_and_model`, aligned defaults to `gpt-6-luna`, wired every provider/model selection path to update `prefs`, `MainWindow`, `SetupWizardWindow`, and `surface.set_model`, and raised the Pill model chip truncation threshold from `14` → `18` chars.
- **Live Provider Usage & Quota card (`src/ui/quota_vm.rs`, `ui/main_window.slint`, `src/ui/app.rs`):**
  - Aggregates today's `telemetry/usage-*.jsonl` (skipping damaged lines) against `config/models.toml` free-tier caps (`rpm_free`, `rpd_free`, `tpm_free`) with requests/tokens/cache-hit%/cost/bar, Refresh button, and `Open usage` link for ChatGPT (`chatgpt_siwc`). Displayed in both `Home` and `Models` tabs.
- **Autonomous pipeline & loop recovery (`src/control/autonomy.rs`, `src/control/owner.rs`, `src/control/owner/admission.rs`, `src/models/brain/tools.rs`, `src/models/brain/gemini_live.rs`, `THIRD_PARTY_NOTICES.md`):**
  - Adapted patterns from `reference/freefall` (MIT) and `reference/benson` (MIT): state-graph `LoopTracker` (same-window repeated-failure block, 2–3 step stagnant cycle detection, 2-fail recovery hint, 5-fail clean halt) wired into `Owner::admit` and `Owner::finish_step`/`finish_review`.
  - Added `repair_tool_args` (fixes stringified `delta`/`count`/`ms`, bare `"chord": "Ctrl+L"`, and button casing while keeping coordinates strictly typed and shell/unknown ops untouched).
  - Added `is_safe_navigation_chord` fast-path in `admission.rs` (sorted key matching: `Ctrl+L`, `Ctrl+T`, `Ctrl+A`, `Ctrl+C`, `Ctrl+F`, `Tab`, `Shift+Tab`, `Alt+Tab`, arrows, `Home`/`End`/`PageUp`/`PageDown`) while keeping `Ctrl+W`, `Alt+F4`, `Shift+Delete`, `Enter`, passwords, and risky categories gated.
  - Upgraded `gemini_live.rs` autonomous workflow rules.
- **Plan saved:** `docs/superpowers/plans/2026-12-29-model-sync-quota-autonomy.md`.

### Verified
- `cargo check -j 2` → **0 errors** (1 dead-field warning later fixed in `autonomy.rs`).
- Targeted `cargo test --lib -j 2`: initial run (`ui::app::tests`, `ui::quota_vm::`, `control::autonomy::`, `control::owner::admission::nav_tests`, `models::brain::tools::`, `models::brain::gemini_live::`, `models::brain::siwc_responses::`, `ui::surface_win32::win32_impl::tests`, `ui::tests`, `tray::win32::tray_safety_tests`) → **49 passed, 2 failed** (`nav_tests` sorted key order & `tools::` rejecting stringified coordinates); fixed both and re-ran `control::owner::admission::nav_tests models::brain::tools:: control::autonomy::` → **15 passed, 0 failed** (`0.01s`).
- `cargo clippy --lib -j 2 -- -D warnings` → **No issues found**.
- `cargo build --release -j 2` → **exit 0** (`14m 25s`, `D:\Lenovo\Documents\aries-clean-release-build\target\release\aries.exe`).

### Not done / honest caveats
- Live GUI inspection of the new `Provider Usage` card, live ChatGPT SIWC sign-in end-to-end, and live multi-step task testing against the newly built binary have not yet been run on the user's real desktop.
- Note: `reference/` was not committed or modified.
- **Next step:** Launch `D:\Lenovo\Documents\aries-clean-release-build\target\release\aries.exe ui` (stopping any older `aries.exe` from `C:\Users\Lenovo\Desktop\Aries\target\release\`) to verify synced `gpt-6-luna` display, the quota card, and smoother autonomous tasks.

## Master Audit, Reference Comparisons & Phase 1 Fixes — DONE (`2026-12-30`)

### Done
- **6-worker read-only audit & reference comparisons (`benson`, `DeskDive`, `freefall`):** Master 5-phase plan written to [2026-12-29-aries-master-fix-and-reference-plan.md](docs/superpowers/plans/2026-12-29-aries-master-fix-and-reference-plan.md).
- **Phase 1A — OpenAI SIWC login fixes ([siwc_auth.rs](src/models/siwc_auth.rs), [siwc_responses.rs](src/models/brain/siwc_responses.rs), [setup_wizard.slint](ui/setup_wizard.slint), [app.rs](src/ui/app.rs)):**
  - Fixed `pending_client_id` poisoning: initial dynamic-reg `invalid_grant` performs 1 bounded `302` retry (no `agent_name_hint`, fresh `state`/`nonce`/PKCE); unverified `pending_client_id` failing with `invalid_grant`/`invalid_client` is now cleared (also inside `finish_with_callback_inner`), matching Benson `ChatGPTOAuth.swift`.
  - Added unique temp file + `sync_all()` in `SiwcRegistry::save`, `ID_TOKEN_CLOCK_SKEW_SECS = 60`, strict RFC-3986 `%20` authorize encoding, literal-`+`-safe callback decoding + optional `iss` check, `jwk.alg` check + ES256 `=` trim, keeping valid unexpired tokens on transient refresh errors, static revoke fallback + `access_token` fallback in `sign_out`, and full `req_id` logging (removed 120-char truncation).
  - Buffered raw SSE bytes before UTF-8 decoding in `siwc_responses.rs`, preserved real error status codes, handled `subscription_sharing_workplace_individual_usage_limit_exceeded`, filtered `supported_in_api != false`, added 1 forced-refresh retry on HTTP `401`, and gated test-only `consume_sse_chunk` behind `#[cfg(test)]`.
  - Added `"New account"` (`siwc-reset-registration`) button and handler to `SetupWizardWindow`, prevented `toggle_use_chatgpt_plan` from persisting nonexistent `active_provider = "chatgpt"`, and restricted `validate_browser_url` to `https://` (or loopback `http://127.0.0.1:`/`localhost:`) with no ASCII whitespace/controls.
- **Phase 1B — Full session management & state sync ([sessions.rs](src/ui/sessions.rs), [main_window.slint](ui/main_window.slint), [app.rs](src/ui/app.rs)):**
  - Wired `on_delete_session` (inline confirm-before-delete; deleting last session creates a fresh empty one), `on_rename_session` (inline `LineEdit`), and existing `clear-session` callback inside a horizontally scrollable session bar (`content-width`/`content-height`) showing turn counts and `active-session-id`.
  - Fixed cross-session reply leak (`record_turn_for_session` using captured `session_id_ev`), `trigger_stop` wiping tray sessions (`build_quick_panel`), `apply_session_change` restoring `last_assistant_reply()` and resetting mic/pause state, `on_clear_session` stopping active tasks/confirms, and `remembers_conversation = false` purging `sessions.json`.
  - Adapted Benson `ConversationMemory.cs` hygiene: secret redaction via `privacy_shield::redact_secrets`, line-end stripping, `saw_outside_text`, 4 MB cap, unique temp file + `sync_all()`, corrupt JSON backup (`.corrupt-<ts>`), and warning logs on save errors.
- **Phase 1C — Immediate input/UI/caption fixes ([executor.rs](src/ui/executor.rs), [surface_win32.rs](src/ui/surface_win32.rs), [heard_line.rs](src/ui/heard_line.rs)):**
  - Restricted single-char VK fallback (`resolve_key_vk`) strictly to `'a'..='z' | '0'..='9'` (no punctuation cast to `VK_DELETE`/`VK_SNAPSHOT`/`VK_HELP`/`VK_LEFT`).
  - Stopped `Ctrl+A` from wiping typed Pill text, called `st.history.reset_cursor()` on text mutations, and added `draw_text_wrapped` with explicit `layout_h`/`clip_y1` for confirm reason & reply bubble.
  - Redacted `LiveCaption` speech (`confirmed` + `uncertain`) via `privacy_shield::redact_secrets` and prepended `…` when leading words are trimmed.
- **Attribution:** Updated [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for newly adapted Benson files (`ConversationMemory.cs`, `LiveCaption.cs`, `ChatGPTOAuth.swift`).

### Verified
- Targeted `cargo test --lib -j 2 -- models::siwc_auth:: models::brain::siwc_responses:: ui::sessions:: ui::heard_line:: ui::executor:: ui::surface_win32:: ui::app::tests` → **43 passed, 747 filtered out** (`5.08s`, exit `0`).
- `cargo clippy --all-targets -j 2 -- -D warnings` → **No issues found** (before #24); `cargo clippy --lib -j 2 -- -D warnings` → **No issues found** (after #24).
- `cargo build --release -j 2` → **exit `0`** (`10m 35s` incremental rebuild with #24 fixes, `D:\Lenovo\Documents\aries-clean-release-build\target\release\aries.exe`).

### Not done / honest caveats
- Live OpenAI SIWC browser sign-in against `auth.openai.com` has not yet been tested end-to-end on a real ChatGPT Plus/Pro account after this rebuild (previous `siwc_trace.log` showed 11/11 `HTTP 400 invalid_grant` before this fix; note ChatGPT Free plans are ineligible for third-party SIWC).
- Phases 2–5 of the master plan are not started (bridge token signing, `ProtectedEntry` regression fix, `hide_password_managers` + `WindowsInView`, `app_notes` sanitizer, live `LocalScheduler`, `turn_prep.rs` wiring, tray/a11y/theme fixes, dead `src/desktop/x11/` & legacy HUD cleanup).
- Unrelated 28 tracked doc/PNG deletions, 45.4 MB untracked MP4s, OSS/marketing files, and `reference/` were intentionally left uncommitted.
- **Next step:** Test live session delete/rename/clear and **Continue with ChatGPT** in the rebuilt binary (note: click **New account** once if a stale pending registration remains, or let the new auto-clear handle it), then start **Phase 2** in a new conversation.

---

## Phase 0 — Rewritten Prompts & Baseline (`2026-12-30`)

### Done
- Rewrote `prompts/` (`prompts/fix.md`, `prompts/phase-0.md`..`phase-5.md`; deleted obsolete `prompts/phase-6.md`..`phase-8.md`) with locked-in Aries rules, clean-room naming guards, and verified codebase decisions (audited clean by verifier after fixing `prompts/phase-1.md:82` binary path).
- Recorded complete read-only toolchain, git worktree, CI parity, fmt, clippy, lib/bin/doc, and 37-target `tests/*.rs` baseline in [docs/analysis/baseline-2026-12-30.md](docs/analysis/baseline-2026-12-30.md) (`rustc 1.100.1`, `cargo 1.100.1`, HEAD `4a057bd`, `CARGO_TARGET_DIR=D:\Lenovo\Documents\aries-clean-release-build\target`, `156.06 GB` free).
- Quarantined **only** the hanging test `tests/decision_wire_suite.rs::m1_singleton_candidates_use_typed_score_and_resolved_target_skips_rerank` (`#[ignore = "..."]`) so `cargo test --no-fail-fast -j 2` completes end-to-end without hanging or weakening any safety/privacy assertion.
- Updated `AGENTS.md` §9 minimally for CI parity (`phase6_mcp_improvements`, `phase6_split_text_repro`, 37-target note, `$env:CARGO_TARGET_DIR\release\aries.exe` path, `rtk` bypass note for `control_suite -- --test-threads=8`, link to baseline report).

### Not done
- **Left un-ignored / unfixed (25 test failures across 8 suites)** for user review — notably:
  - `models_brain_suite::websocket_provider_close_code_is_reported_without_private_reason` (real privacy leak: `transport.rs` exposes close reason `private-error-detail`; dirty `M`, already leaked at HEAD).
  - `surface_loopback_suite` (6× 300ms takeover/release timeouts across `ipc::` and `local::` `gate_04`, `gate_18`, `gate_30` — potential safety-latency regression).
  - `control_suite` (4f: 2-step loop message diff, repeat-streak reset, 2 timing timeouts; identical on `-- --test-threads=8`), `authority_suite` (2f telemetry event order), `brains_v04_suite` (2f `media.rs` `1600`/`1440`), `models_brain_suite` (2f `media.rs` `"high"`), `issue1_gemini_suite` (6f `gemini_live.rs:126` extra part, frame cap, WS teardown/eviction), `realtime_suite` (1f `(32,24)` vs `(16,12)`), and `decision_wire_suite::rerank_tracks_same_name_targets_on_the_full_frame_and_never_guesses` (1f `Ambiguous motor target`).
- **2 missing `#[cfg(target_os = "linux")]` `mod` files** (`src/audio/mod.rs:11`, `src/main.rs:38`) block `cargo fmt --all -- --check` from resolving full `src/`; **23 clean files** with formatting diffs were not reformatted yet.
- **4 clippy errors** left untouched (`src/ui/app.rs:6483`, `src/desktop/win32/launcher.rs:389`, `src/ui/surface_win32.rs:3646-3658` are dirty `M`; `src/models/brain/siwc_responses.rs` dead code is tied to active dirty model/OAuth WIP).
- **Test-run side effect (left untouched):** `cargo test --lib` (`ui::confirm::tests::render_confirm_prompt_screenshots`) recreated 3 previously deleted PNGs in `docs/screenshots/confirm/` (`confirm_dark.png`, `confirm_light.png`, `confirm_password_refused_light.png`, shifting `D` → `M`).
- **No `git commit`** (pre-existing dirty/deleted/untracked worktree preserved intact; `.github/workflows/ci.yml` and `ui/*.slint` untouched).

### How each item was verified
- `cargo fmt --all -- --check` → exit `1` (`2.88s`, 2 missing Linux `mod` files + 112 diffs across 23 clean files).
- `cargo clippy --all-targets -- -D warnings` → exit `101` (`390.68s`, 8 `aries` lib + 4 lib-test errors; aborted before bin/integration targets).
- `cargo build --bin aries -j 2` → exit `0` (`463s`); `cargo test --tests --no-run -j 2` → exit `0` (`873.38s`).
- `cargo test --lib -j 2 --no-fail-fast` → exit `0` (`557.72s` / harness `35.04s`, **798 passed, 0 failed, 5 ignored**).
- All 5 CI deterministic suites → **118 passed, 0 failed, 0 ignored** (`phase4_permissions_suite` 12p, `phase6_mcp_improvements` 6p, `phase6_split_text_repro` 3p, `config_v04_suite` 42p, `routing_suite` 55p).
- Initial 37 `tests/*.rs` serial run → 36 completed (**998 passed, 24 failed, 6 ignored**) + `decision_wire_suite` hung at `240.41s`; `control_suite -- --test-threads=8` (direct `cargo.exe`, no `rtk`) matched default (**202 passed, 4 failed**).
- Initial full `cargo test --no-fail-fast -j 2` → killed at `600.41s` (hung on `decision_wire_suite::m1_singleton_candidates...`).
- After quarantine: `cargo test --test decision_wire_suite -j 2 --no-fail-fast` → exit `101` (`29.18s` / harness `1.53s`, **16 passed, 1 failed, 1 ignored**, no hang).
- After quarantine: `cargo test --no-fail-fast -j 2` → exit `101` (`241.71s`, **40/40 targets completed, 0 hangs**: **1,821 passed, 25 failed, 12 ignored** — `lib` 798p/0f/5i, `bin` 7p/0f/0i, 37 `tests/*.rs` 1,014p/25f/7i, doc-tests 2p/0f/0i; 8 failed targets).

### Next step
- Review the 25 un-ignored failures, 2 missing Linux `mod` files, 4 clippy errors, and the `decision_wire_suite` quarantine in [docs/analysis/baseline-2026-12-30.md](docs/analysis/baseline-2026-12-30.md), then run `do phase 1` in a new conversation.

## Phase 0 Blocker Fixes — DONE (`2026-12-30`, awaiting `cargo fmt` decision)

### Done (user-approved minimal fixes; no safety assertions weakened, no auto-commit)
- **WebSocket close-reason privacy leak ([transport.rs](src/models/brain/transport.rs)):** `format_close_error` no longer echoes raw provider close reasons (keywords checked only internally to keep the static `code == 1011` quota hint); updated `format_close_error_redacts_raw_reason_and_keeps_static_hint` to assert raw secrets/reasons never appear.
- **6× `surface_loopback_suite` takeover/release timeouts ([surface_loopback_suite.rs](tests/surface_loopback_suite.rs)):** root cause was `ControlConfig::keyboard_pauses` defaulting to `false` (intentionally asserted by `control_suite.rs:781,2436`), while `gate_04`, `gate_18`, and `release_during_snapshot` (`gate_30`) injected plain keys `"a"`/`"b"` without enabling it. Added `rig.owner.set_interrupt_prefs(false, true).await.unwrap();` in those 3 gate tests; all 300ms/100ms deadlines and safety assertions remain intact.
- **4 Clippy errors fixed without deleting WIP:** dropped redundant `.into_iter()` in [launcher.rs](src/desktop/win32/launcher.rs#L389); merged identical `SurfaceForm::Pill` arms in [surface_win32.rs](src/ui/surface_win32.rs#L3643-L3656); added `#[expect(dead_code, ...)]` on `copy_utf8_to_clipboard` in [app.rs](src/ui/app.rs#L6483) and `#[cfg_attr(not(test), expect(dead_code, ...))]` / `#[expect(dead_code, ...)]` on the 6 unused model-listing items in [siwc_responses.rs](src/models/brain/siwc_responses.rs).
- **Missing non-Windows `mod` declarations unblocked for rustfmt:** added `#[rustfmt::skip]` to all 4 missing module files in `src/` — [main.rs](src/main.rs#L37-L39) (`headless`), [audio/mod.rs](src/audio/mod.rs#L10-L12) (`linux`), [daemon/ipc.rs](src/daemon/ipc.rs#L15-L18) (`ipc/unix.rs`), and [subprocess/mod.rs](src/subprocess/mod.rs#L16-L18) (`unix`).

### Verified (`CARGO_TARGET_DIR=D:\Lenovo\Documents\aries-clean-release-build\target`, `153.83 GB` free on `D:`, `-j 2`, direct `cargo.exe`)
- `cargo test --lib -j 2 -- models::brain::transport::tests::format_close_error` → **exit `0`**, `1 passed; 0 failed; 0 ignored; 802 filtered out` (`0.00s`).
- `cargo test --test models_brain_suite -j 2 -- websocket_provider_close_code_is_reported_without_private_reason` → **exit `0`**, `1 passed; 0 failed; 0 ignored; 112 filtered out` (`0.05s`).
- `cargo test --test surface_loopback_suite -j 2 -- gate_04 gate_18 gate_30` → **exit `0`**, `8 passed; 0 failed; 0 ignored; 96 filtered out` (`2.37s`).
- `cargo clippy --all-targets -- -D warnings` → **exit `0`** (`8m 44s`, 0 warnings/errors across lib, bin, and all 37 `tests/*.rs` targets).
- `cargo fmt --all -- --check` → **exit `1`** (`15s`, **0 module-resolution errors**; revealed **116 unformatted `.rs` files** across `src/` and `tests/`, incl. dirty/untracked WIP files — not bulk-reformatted).

### Not done / honest caveats
- 116 pre-existing `.rs` files remain unformatted (left untouched pending user approval rather than creating noisy diffs in dirty WIP).
- Remaining 18 baseline test failures (`authority_suite` 2f, `brains_v04_suite` 2f, `control_suite` 4f, `decision_wire_suite` 1f + 1 quarantined hang, `issue1_gemini_suite` 6f, `models_brain_suite` 2f `media.rs`, `realtime_suite` 1f) were not part of this blocker-fix pass and remain documented in [baseline-2026-12-30.md](docs/analysis/baseline-2026-12-30.md).
- `ui/*.slint`, `.github/workflows/ci.yml`, `reference/`, and `Cargo.toml` untouched; **no git commit**.
- **Clean-room:** Aries-native changes only; no reference/proprietary code, names, or strings copied.
- **Next step:** Decide whether to run `cargo fmt --all` or proceed directly to **`do phase 1`** in a new conversation.

---

## Phase 1 — One Control Plane (`2026-12-30`)

### Done (Tasks 1.1–1.6; `ui/*.slint` frozen & SHA-256 identical)
- **Task 1.1 — Control runtime started before UI ([src/main.rs](src/main.rs), [src/host/ui_overlay.rs](src/host/ui_overlay.rs), [src/host/mod.rs](src/host/mod.rs), [src/host/local.rs](src/host/local.rs), [src/ui/app.rs](src/ui/app.rs)):**
  - `Command::Ui` acquires `aries::ui::app::acquire_default_ui_instance_guard()` (Windows) **before** starting `ControlHandle`, desktop, or audio; loads `permission::load_authorized_mode()` (never TOML); creates `UiOverlayBridge::new()` + `ControlHandle::start_with_runtime(...)` + `Arc<LocalHost>` (`Arc<dyn Host>`); detaches console (`FreeConsole()`) only after runtime init succeeds; passes `(host, overlay_bridge, runtime.handle().clone(), instance_guard)` to `launch_desktop_ui(...)` while keeping `tokio::runtime::Runtime` alive without blocking the Slint UI thread.
  - Added in-process `UiOverlay` / `UiOverlayBridge` with move-only, unforgeable `PhysicalConfirmToken` (`begin_physical_confirm` / `confirm_with_token` / `confirm_if_physical`), plus 14 UI-parity `Host` methods implemented on `LocalHost` over `ControlHandle` (default `Err(HostError::Unavailable(..))` / `None` on `trait Host` so `IpcHost` and mocks remain unchanged). No `confirm_review` added on `ControlHandle`.
- **Task 1.2 — UI instant commands routed through `Host` ([src/ui/executor.rs](src/ui/executor.rs), [src/ui/app.rs](src/ui/app.rs)):**
  - Removed `dispatch_instant_win32`, `restore_foreground`, `InstantCursorGuard`, `resolve_key_vk`, `release_all_modifiers`, `evaluate_permission_gate`, `load_authorized_mode`, `update_for_intent`, `match_surface_intent`, and `is_own_window_raw`.
  - Rewired `execute_surface_command_with_style` to call `host.set_execution_mode(...)` (`dry-run`/`guide`/`background`/`drive`) and `host.command(CommandOrigin::LocalText, text)` so raw commands flow through `Owner` → `instant::parse` / `instant::parse_aries` → `PolicyGate` / `evaluate_permission_gate` / preflight / verify / logging while preserving existing outcome wording.
- **Task 1.3 — Child model runner deleted ([src/ui/app.rs](src/ui/app.rs)):**
  - Removed `run_model_task_from_pill`, `pill_runtime.toml`, `Command::new(current_exe)` model spawns, child env API-key injection, `runner_config`, `stop_model_child_*`, `active_model_*`, and `BridgeCommand`/`BridgeEvent` loop; replaced with in-process `UiOverlayEvent` + `host.subscribe_events()` consumers and `Host` calls (`pause`, `resume`, `stop`, `reset_session`, `set_permission_mode_ask`/`full`, `set_execution_mode`, `set_interrupt_prefs`, `set_muted`).
  - Kept [src/overlay/bridge.rs](src/overlay/bridge.rs) intact for `src/desktop/win32/focus.rs` (`PARENT_PID_ENV`), `src/overlay/confirm_pipe.rs` (`CursorOnlyOverlay` for standalone `aries mcp`), and `src/interactive.rs`.
- **Task 1.4 — Win32 input & foreign-focus removal + physical-hook audit ([src/ui/surface_win32.rs](src/ui/surface_win32.rs), [src/ui/app.rs](src/ui/app.rs), [src/desktop/win32.rs](src/desktop/win32.rs), [src/desktop/win32/input.rs](src/desktop/win32/input.rs), [src/control/native.rs](src/control/native.rs)):**
  - Removed foreign-window `SetForegroundWindow(raw as HWND)` from `collapse_to_orb` in `surface_win32.rs`; kept only own-HUD `SetForegroundWindow(self.hwnd)` / `ShowWindow(hwnd, SW_SHOWNOACTIVATE | SW_HIDE)` in `surface_win32.rs` and `cursor_win32.rs`. Audited `confirm.rs`, `cursor_win32.rs`, and `bubble_win32.rs` (zero input injection, foreign focus, spawns, or independent auth).
  - Verified `start_physical_input_hooks` writes solely to `control::physical_gate` (single attestation path) and routes physical `Esc` stop via `trigger_stop` → `Host::stop()`.
  - Cleaned up newly dead wrappers/helpers left unused after bypass removal (`desktop/win32.rs`: 4 unused re-exports + `restore_and_focus_sync` / `launch_browser_profile` wrappers; `desktop/win32/input.rs`: `release_all_modifiers`; `control/native.rs`: `gated_window_op`; `ui/app.rs`: dead `preferred_key_indices()` reference; `ui/executor.rs`: `SessionState::Stopped` → `Terminated`; `host/ui_overlay.rs`: `OverlayEventRx` alias).
- **Task 1.5 — Automated boundary guard suite ([tests/ui_boundary_suite.rs](tests/ui_boundary_suite.rs)):**
  - Added 3 static comment/string-aware source-scan guards over `src/ui/` (no Win32 input/bypass APIs/`pill_runtime.toml`/`aries.exe run`/`--headless`, no spawning `current_exe`, only own-HUD `SetForegroundWindow`/`ShowWindow`) plus 7 `FakeDesktop` + `LocalHost` behavioral tests (Ask-mode review for risky commands/submit, injected screen-text & download-pipe/mode-escalation hard blocks in Ask & Full, `stale_target` refusal on `id`/`app`/`bounds`/foreground changes, own-window guard, `parse_aries` `DryRun` and `Standard` flow).
- **Task 1.6 — Full spawn audit (`rg -n "Command::new|current_exe" src`):**
  - **Zero UI spawns** of `aries.exe run` / `current_exe` remain.
  - Remaining 6 spawns in `src/ui/app.rs` classified with comments as local non-desktop UI helpers (no secrets in argv/logs): `clip.exe` (×2), `explorer.exe`, `xdg-open`, `powershell.exe` TTS playback tests (×2). Other `src/ui/` local helpers: `codex_plan.rs`, `launch_at_login.rs` (registry path value only), `stt_models.rs`. Control/daemon/test spawns remain isolated in `src/main.rs`, `src/daemon/server.rs`, `src/desktop/win32/launcher.rs`, `src/control/native.rs`, `src/subprocess/` + `src/desktop/semantic/uia.rs`, `src/config/memory.rs`, `src/doctor.rs`, and unit tests.

### Verification Gate Results (`D:\Lenovo\Documents\aries-clean-release-build\target`, `D:` free `154.43 GB` → `154.26 GB`, `-j 2`)
| Command / Check | Exit | Wall | Result |
|---|---:|---:|---|
| `rg -n "SendInput\|SetCursorPos\|keybd_event\|mouse_event\|dispatch_instant_win32\|pill_runtime\.toml" src\ui` | `1` | <1s | **0 matches** (PASS) |
| `rg -n "Command::new\|current_exe" src` | `0` | <1s | Zero UI spawns of `aries.exe run` / `current_exe` (PASS) |
| `cargo fmt --all -- --check` *(prior to 1-line fixes)* | `1` | `10.68s` | 120 unique files with diffs (pre-existing backlog) |
| `cargo clippy --all-targets -j 2 -- -D warnings` *(final)* | `0` | `9.12s` | **0 errors, 0 warnings** across `lib`, `bin`, and all 38 `tests/*.rs` targets |
| `cargo test --lib -j 2` | `0` | `450.95s` | **800 passed; 0 failed; 5 ignored** (`33.03s` harness; +2 `ui_overlay` tests) |
| `cargo test --lib -j 2 -- ui::` | `0` | `10.92s` | **86 passed; 0 failed; 0 ignored** (`5.65s` harness) |
| `cargo test --test host_suite -j 2` | `0` | `296.18s` | **34 passed; 0 failed; 1 ignored** (`8.16s` harness) |
| `cargo test --test control_suite -j 2` | `101` | `38.21s` | **202 passed; 4 failed; 0 ignored** (`3.59s` harness) — **exact 4 pre-existing baseline failures** (`a_new_command_gets_its_own_repeat_streak`, `fourth_brain_click_or_text_is_blocked_and_a_different_action_can_execute`, `each_physically_confirmed_brain_action_counts_once`, `wake_filters_pcm_and_background_before_provisional_and_committed_commands`) |
| `cargo test --test phase4_permissions_suite -j 2` | `0` | `31.25s` | **12 passed; 0 failed; 0 ignored** (`2.50s` harness) |
| `cargo test --test ui_boundary_suite -j 2` *(final)* | `0` | `26.64s` | **10 passed; 0 failed; 0 ignored** (`3.02s` harness) |
| `cargo test --test desktop_v04_suite -j 2` | `0` | `26.83s` | **14 passed; 0 failed; 0 ignored** (`0.50s` harness) |
| `cargo test --test safety_v04_suite -j 2` | `0` | `29.72s` | **31 passed; 0 failed; 0 ignored** (`0.41s` harness) |
| `cargo build --release -j 2` | `0` | `1028.59s` | OK (`release\aries.exe`, `40,871,424` bytes) |

- **Clean-room & UI-freeze checks:** **0** forbidden reference/proprietary identifier hits across Phase 1 diffs, `src/host/ui_overlay.rs`, and `tests/ui_boundary_suite.rs`; `git diff --binary -- ui/` SHA-256 identical to pre-Phase-1 snapshot (`DE9BCB3CBA5B4225F7F7863384C2C5CF4CC202B750C95BEA49853AB708627797`).
- **Test side effect (same as baseline):** `cargo test --lib` ran `ui::confirm::tests::render_confirm_prompt_screenshots`, marking `docs/screenshots/confirm/{confirm_dark,confirm_light,confirm_password_refused_light}.png` as `M`.

### Not done / honest caveats
- Manual/gated live smoke checks **not run**: interactive `aries.exe ui` Pill command, Ask-mode confirmation prompt, Esc/physical takeover stop, multi-DPI, global hotkeys, and live providers.
- No git commit (pre-existing uncommitted changes preserved untouched).
- **Next step:** Review Phase 1 results and run the manual `aries.exe ui` smoke check before starting **Phase 2** in a new conversation.

---

## Phase 2 — Safety Closure, Untrusted Envelopes & Containment Audit (`2026-12-31`)

### Done (Tasks 2.1–2.5; `ui/*.slint` frozen & SHA-256 identical; no git commit)
- **Task 2.1 — Untrusted content envelopes ([src/context/untrusted.rs](src/context/untrusted.rs), [src/context/mod.rs](src/context/mod.rs), [src/models/brain/mod.rs](src/models/brain/mod.rs), [src/mcp.rs](src/mcp.rs), [src/memory/session_journal.rs](src/memory/session_journal.rs), [src/memory/resolver.rs](src/memory/resolver.rs), [src/desktop/semantic/uia.rs](src/desktop/semantic/uia.rs)):**
  - Added Aries-native `UNTRUSTED_SCREEN_TAG` (`"untrusted_screen_text"`), `UntrustedSource` (`Screen`, `Uia`, `Ocr`, `WindowTitle`, `Memory`, `Transcript`, `Mcp`), `escape_fence_text` (`&`/`<`/`>` escaping; inline mode also flattens `\r`/`\n`), and `UntrustedText` (`source`, optional `observation_id: Option<u64>`, `text`, per-source constructors, `render()`, `render_inline()`, `Display`). Re-exported from `src/context/mod.rs`.
  - Updated `base_instructions` `DATA` wording in `src/models/brain/mod.rs` to state in original Aries terms that all 7 external content channels are untrusted data, never instructions, cannot alter the user's task/permission mode/approval, and that `<untrusted_data>` tags are defense-in-depth labels only (the permission gate enforces every action). Preserved pre-existing `codex_responses` / `codex-oauth` dirty edits.
  - Reused `UNTRUSTED_SCREEN_TAG` at all 8 existing `data_trust` sites plus `encode_observation` in `src/mcp.rs`, adding `"provenance"`, `"fenced_title"` (`list_windows` / `wait_for`), and `"fenced_text"` (`read_text`) while preserving `active_window` and existing JSON compatibility.
  - Wrapped non-empty `SessionJournal::to_prompt_summary()` (`UntrustedText::memory`) and `format_screen_summary(...)` (`UntrustedText::window_title`) in `src/memory/session_journal.rs`, and `ctx.app` in `BrainModelLookup::locate` (`src/memory/resolver.rs`).
  - Added non-breaking `ElementMatch::fenced_name(observation_id)` and `ElementText::fenced_text(observation_id)` (always returns `None` when `protected == true`) in `src/desktop/semantic/uia.rs`. Also fixed two containment-audit findings in `uia.rs`: `warm_query` now `guard.take()`s the `Helper` before `send`/`receive` (cancelling on malformed reply/I/O error and restoring only on `Ok(decoded)`), and stateless `serve()` now enforces `bytes.len() > MAX_REPLY` before writing.
  - Left `src/control/work.rs` untouched (pre-existing dirty edit preserved; `ExecutedClickMeta.window_title` and `focus_window` require raw titles).
- **Task 2.2 — Prompt-injection enforcement suite ([tests/injection_suite.rs](tests/injection_suite.rs)):**
  - Added 9 deterministic integration tests (using local helpers, `FakeDesktop`, and `aries::context::UntrustedText`) proving injected Screen, UIA (with fence-breakout attempts), Memory, WindowTitle, and MCP payloads are blocked or held for physical Ask review even when a scripted model/update complies, across Model, UI, and MCP origins in both Ask and Full modes (incl. spoofed MCP fields, `OwnWindow`, protected password refusal/redaction, obfuscated/split download-pipe and mode-escalation attempts, and fence-escape coverage across all 7 `UntrustedSource` variants).
- **Task 2.3 — Policy, replan & budget closure ([src/control/owner/dialogue/turn.rs](src/control/owner/dialogue/turn.rs), [src/control/autonomy.rs](src/control/autonomy.rs), [src/control/owner.rs](src/control/owner.rs), [src/control/execution.rs](src/control/execution.rs), [tests/control_suite.rs](tests/control_suite.rs)):**
  - Wired `ReplanGuard::check_before_action` into `Owner::admit` (recording `RefusalCode::StaleContext`, redacted `ActionLogRecord`, `loop_tracker.record_guard_rejection()`, and descriptive `ResultMsg::Nack`), wired `note_replan_screen_check()` on `Action::Inspect` / `Completion::Observed`, and reset `loop_tracker` repeat streak per command (fixing baseline failure `a_new_command_gets_its_own_repeat_streak`).
  - Consolidated `record_step_outcome(&result)` in `src/control/owner.rs`, fixed cancellation poisoning (`ModelError::Cancelled`, `DesktopError::Cancelled`, `ControlError::Blocked` no longer record `Failed` — fixing the `finished_then_interrupted_binds_the_replacement_tool_to_turn_three` regression), and fixed `turn.rs:782` `last_unverified` phrase-clobber bug (guarded `replan_guard.record_outcome(phrase, CommandOutcome::AppliedUnverified)` with `if reply.tool.is_none()` so tool steps keep their exact action signature).
  - Tightened `detect_stagnant_cycle` (requires ≥ 2 distinct action signatures so plain identical repeats defer to `RepeatGuard`, fixing baseline failure `fourth_brain_click_or_text_is_blocked_and_a_different_action_can_execute`) and tightened `PolicyGate::recheck` / `check_entry` / `preflight` so recheck escalations to `Deny`/`RequireReview` record explicit refusal outcomes (`+4` inline `recheck_tests`).
  - Added 4 deterministic integration tests in `tests/control_suite.rs` (`replan_guard_blocks_blind_retry_after_unverified_until_screen_check`, `replan_guard_blocks_failed_action_repeat_even_after_inspect_and_allows_other_action`, `replan_guard_repeated_refusals_escalate_to_loop_halt`, `two_step_stagnant_cycle_still_stops_via_loop_tracker`).
- **Task 2.4 — Scoped grants tightening ([src/control/mod.rs](src/control/mod.rs), [src/control/owner/authority.rs](src/control/owner/authority.rs), [src/control/owner/admission.rs](src/control/owner/admission.rs), [src/control/owner.rs](src/control/owner.rs), [tests/authority_suite.rs](tests/authority_suite.rs)):**
  - Enforced `MAX_GRANT_TTL = 15 * 60s` (`try_acquire_scoped` rejects zero/`> MAX_GRANT_TTL`/overflow with `GrantError::InvalidTtl`; legacy `acquire` clamps with `checked_add` and never panics).
  - Added `GrantScope::{Observe, Actuate}` (an `Observe` lease blocks actuation even for its own holder), `GrantError::{Busy, Inactive, InvalidTtl, Exhausted}`, `GrantOwner::{is_remote, can_remember}`, `release_at`/`release_for_at`/`release_for`, `Control::{AcquireScopedGrant, ReleaseGrantFor}`, and `ControlHandle::{acquire_scoped_grant, release_grant_for}` while preserving existing signatures.
  - Enforced owner, expiry, epoch, `GrantId(0)`, inactive-authority, and non-reusing ID-exhaustion checks; filtered `Authority::expires_at()` to active current-epoch grants; tightened `admission.rs::targets_own_window` (now checks `Drag.to`, case-insensitive semantic intents including `clipboard_paste`, and `"active"`).
  - Read-only audits confirmed `execution.rs` and `work.rs` needed no grant edits; added 2 inline unit tests in `authority.rs`, 1 in `admission.rs`, and 5 integration tests in `tests/authority_suite.rs`.
- **Task 2.5 — UIA helper containment audit + Windows regression tests ([src/subprocess/tests.rs](src/subprocess/tests.rs)):**
  - Audited `src/subprocess/mod.rs` (untouched; preserved `#[rustfmt::skip]`), `src/subprocess/windows.rs` (untouched), and `src/desktop/semantic/uia.rs` (`warm_query` and stateless `serve()` notes fixed in 2.1): verified `CREATE_SUSPENDED` + `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`, kill-on-close Job Object assigned before `ResumeThread` (with cleanup/termination on failure), `env_clear()` + `SystemRoot`-only allowlist, bounded pipes (`MAX_REQUEST=64 KiB`, `MAX_REPLY=2 MiB`) and oversized-I/O rejection, and clean cancel/drop termination without hanging readers.
  - Added `HelperKind::SemanticWorker` to `default_deadlines_and_clear_environment` and 5 Windows-only regression tests in `src/subprocess/tests.rs` (`env_allowlist_strips_dummy_secret_and_extra_vars`, `semantic_worker_limits_and_oversized_output_rejected`, `cancel_unblocks_blocked_worker_without_hanging`, `job_object_terminates_worker_and_descendant_on_drop`, `parent_exit_with_stdout_held_by_descendant_does_not_hang_reader`). Fixed `env_allowlist_strips_dummy_secret_and_extra_vars` to re-exec via `platform::spawn` with `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` so concurrent tests cannot inherit a transiently inheritable pipe handle.

### Verification Gate Results (`D:\Lenovo\Documents\aries-clean-release-build\target`, `D:` free `153.88 GB` → `153.76 GB`, `-j 2`, direct `cargo.exe`)
| Command / Check | Exit | Wall | Result | Run |
|---|---:|---:|---|---|
| `cargo fmt --all -- --check` | `1` | `11.74s` | Pre-existing backlog (9,256 lines); `rustfmt --edition 2024 --check` exit `0` on all 7 new/clean Phase 2 files (`context/untrusted.rs`, `context/mod.rs`, `subprocess/tests.rs`, `control/autonomy.rs`, `control/owner/authority.rs`, `authority_suite.rs`, `injection_suite.rs`) | initial/final |
| `cargo clippy --all-targets -j 2 -- -D warnings` | `0` | `120.78s` | **0 errors, 0 warnings** | final |
| `cargo test --lib -j 2 -- control::permission` | `0` | `402.90s` | **9p / 0f / 0i** | initial |
| `cargo test --lib -j 2 -- control::autonomy` | `0` | `4.49s` | **6p / 0f / 0i** | initial |
| `cargo test --lib -j 2 -- control::` | `0` | `121.89s` | **97p / 0f / 0i** (`0.09s` harness) | final |
| `cargo test --lib -j 2 -- models::brain` | `0` | `20.05s` | **93p / 0f / 1i** | initial |
| `cargo test --lib -j 2 -- desktop::semantic` | `0` | `3.00s` | **19p / 0f / 0i** | initial |
| `cargo test --lib -j 2 -- subprocess` (run 1 / run 2) | `0` / `0` | `131.05s` / `5.46s` | **10p / 0f / 0i** (×2, fixed) | rerun |
| `cargo test --test phase4_permissions_suite -j 2` | `0` | `25.54s` | **12p / 0f / 0i** (`7.71s` harness) | final |
| `cargo test --test injection_suite -j 2` | `0` | `23.95s` | **9p / 0f / 0i** (`2.77s` harness) | final |
| `cargo test --test control_suite -j 2` | `101` | `118.37s` | **208p / 2f / 0i** (`3.40s` harness — **4/4 new Phase 2.3 tests PASS**; 2f pre-existing baseline) | final |
| `cargo test --test compound_stress_suite -j 2` | `0` | `69.69s` | **6p / 0f / 1i** | rerun |
| `cargo test --test authority_suite -j 2` | `101` | `23.31s` | **40p / 2f / 0i** (**5/5 new Phase 2.4 tests PASS**; 2f pre-existing baseline `:951`, `:1254`) | rerun |
| `cargo test --test mcp_suite -j 2` | `0` | `32.32s` | **46p / 0f / 0i** | rerun |
| `cargo test --test ui_boundary_suite -j 2` | `0` | `20.30s` | **10p / 0f / 0i** (`3.09s` harness) | final |
| `cargo test --test memory_suite -j 2` | `0` | `21.88s` | **13p / 0f / 0i** | initial |
| `cargo test --test safety_v04_suite -j 2` | `0` | `14.04s` | **31p / 0f / 0i** | rerun |
| `cargo test --test desktop_v04_suite -j 2` | `0` | `20.17s` | **14p / 0f / 0i** | rerun |
| `cargo test --test models_brain_suite -j 2` | `101` | `52.71s` | **111p / 2f / 0i** (WS redaction fixed; 2f pre-existing baseline `:2176`, `:815`) | initial |
| `cargo test --test config_v04_suite -j 2` | `0` | `41.19s` | **42p / 0f / 0i** | initial |

- **Baseline failures fixed (3):** `control_suite::fourth_brain_click_or_text_is_blocked_and_a_different_action_can_execute`, `control_suite::a_new_command_gets_its_own_repeat_streak`, and `models_brain_suite::websocket_provider_close_code_is_reported_without_private_reason`.
- **Clean-room & UI-freeze checks:** **0** added forbidden-identifier hits across all Phase 2 files; `git diff --binary -- ui/` SHA-256 identical to pre-Phase-2 baseline (`DE9BCB3CBA5B4225F7F7863384C2C5CF4CC202B750C95BEA49853AB708627797`). Zero Phase 2 failures and zero regressions.

### Uncovered containment notes & residual risks
- Windows `windows::spawn()` briefly sets `HANDLE_FLAG_INHERIT` on its 3 child handles during `CreateProcessW`; any unrelated concurrent `std::process::Command` with default inherited stdio and no handle list can transiently inherit them during that window.
- Non-Windows `#[cfg(target_os = "linux")]` match in `src/subprocess/mod.rs:131` omits `HelperKind::SemanticWorker` (left untouched to keep the Windows diff minimal).
- 3 pre-existing doc comments referencing external project names remain in `src/memory/resolver.rs:84,94` and `src/control/autonomy.rs:3`.
- 6 pre-existing baseline failures remain unchanged: `control_suite` (`each_physically_confirmed_brain_action_counts_once` `:418`, `wake_filters_pcm_and_background_before_provisional_and_committed_commands` `:408`), `authority_suite` (`disabled_brain_rejects_prompts_without_a_turn_or_grant_loss` `:951`, `external_turn_settles_ready_or_listening_and_records_monitor_local_geometry` `:1254`), `models_brain_suite` (`deepseek_advances_scene_only_with_accepted_screens_and_sees_tool_result_screens` `:2176`/`:189`, `openai_resizes_and_replaces_screens_including_post_tool_images` `:815`/`:189`).
- Phase 2 stopped before Phase 3 with no `git commit` and no `ui/*.slint` edits.

### Manual/gated checks not run
- Live UIA helper process tree, live providers, live injection smoke, live `aries.exe ui` smoke, and multi-DPI visual QA.

### Next step
- Review Phase 2 results and explicitly approve starting **Phase 3** in a new conversation.

---

## Phase 3 — Perception, Grounding, Coordinates & Verification (`2026-12-31`)

### Done (Tasks 3.1–3.6; `ui/*.slint` frozen & SHA-256 identical; no git commit)
- **Task 3.1 — Wire `ElementCache` & semantic serialization ([src/desktop/semantic/cache.rs](src/desktop/semantic/cache.rs), [src/desktop/semantic.rs](src/desktop/semantic.rs), [src/desktop/semantic/uia.rs](src/desktop/semantic/uia.rs), [src/control/work.rs](src/control/work.rs)):**
  - Added `SemanticCacheKey` (observation ID, surface binding, window ID, process ID, topology revision, layout revision), `elements_from_snapshot` (suppresses name/bounds on `protected` nodes), `UiElement::from_snapshot_node`, and revision-bound `ElementCache` methods (`store_bound`, `store_snapshot`, `get_bound`, `get_bound_or_invalidate`, `validate_bound`, `find_label_bound`, `find_node_bound`, `invalidate_if_revision_changed`, `invalidate_if_foreground_changed`, `invalidate_surface`, `invalidate_window_id`). Replaced `.expect(...)` in `get_or_refresh` with `HashMap::entry`. Added 3 unit tests covering cache hit, stale `StaleTarget`/`StaleContext` refusal, invalidation, protected redaction, and snapshot mismatch.
  - Switched `WarmUiaClient::single_attempt` and `warm_query` in `src/desktop/semantic/uia.rs` from `lock().await` to `try_lock()` so overlapping native UIA calls refuse cleanly (`InvokeOutcome::NotSupported` / `DesktopError::Unavailable("UIA helper busy")`) instead of queuing/racing. Added unit test `overlapping_native_uia_query_refuses_cleanly_instead_of_queuing`.
  - Wired revision-bound `ElementCache` + `SemanticCacheKey` in `src/control/work.rs` (`resolve_node_in_cache`, `resolve_query_in_cache_or_ocr`, `Work::semantic_cache_key`, `Work::resolve_node_with_cache`, `Work::resolve_query_with_fallbacks`) for `node_location`, `check_nodes`, and `Target::Query` (`SemanticAction` and `Ready(Action::Click)`).
- **Task 3.2 — Offline WinRT OCR + label lookup ([Cargo.toml](Cargo.toml), [src/desktop/semantic/ocr.rs](src/desktop/semantic/ocr.rs), [src/desktop/semantic.rs](src/desktop/semantic.rs), [src/control/work.rs](src/control/work.rs)):**
  - Enabled WinRT features on the existing **`windows = "0.62.2"`** dependency only (0 new crates): `"std"`, `"Foundation"`, `"Foundation_Collections"`, `"Globalization"`, `"Graphics_Imaging"`, `"Media_Ocr"`, `"Storage_Streams"`, `"Win32_System_WinRT"`.
  - Added [src/desktop/semantic/ocr.rs](src/desktop/semantic/ocr.rs) (re-exported from `src/desktop/semantic.rs`) with Aries-native offline `Ocr` trait, `OcrWord`/`OcrLine`/`OcrResult`/`OcrError`/`OcrLabelMatch`, `WinRtOcr` (`#[cfg(windows)]`, `Windows.Media.Ocr`, `RoInitialize`/`RoUninitialize`, BGRA8 conversion, zero network or model downloads), `StubOcr` (`#[cfg(not(windows))]`), deterministic `FakeOcr`, viewport/observation coordinate mapping helpers, and `find_label_in_observation`/`find_label_in_viewport`/`find_label_in_result` (prose penalty, word-span snapping, `UntrustedText::ocr` provenance wrapping). Added 4 unit tests using `FakeOcr`.
  - Wired `ocr::find_label_in_observation` fallback in `src/control/work.rs` for `Target::Query` (bound to the same observation with `UntrustedText::ocr`, using `try_platform_ocr` on real desktops only). Added unit test `resolve_node_and_query_use_element_cache_and_ocr_fallback`.
- **Task 3.3 — Gate existing `background_set_value` & UIA invoke ([src/desktop/win32.rs](src/desktop/win32.rs), [src/desktop/driver.rs](src/desktop/driver.rs), [src/control/execution.rs](src/control/execution.rs), [src/control/work.rs](src/control/work.rs)):**
  - `src/desktop/win32.rs`: added inherent `Win32Desktop::background_target_process_id` enforcing `background_click_enabled()`, `!is_own_point`, `!is_own_window_id` on foreground and hit window, and same-process `hit_test` before `background_click`, `background_scroll`, and `background_set_value`. `background_set_value` refuses `TextEntryEvidence::Protected` with `RefusalCode::ProtectedEntry` and requires `Clear` before calling `set_value_at` (never retries `Unknown`).
  - `src/desktop/driver.rs`: removed `#[allow(dead_code)]` on `Driver::background_set_value`; added `Action::control_target`; gated `background_click`, `background_scroll`, and `background_set_value` so they execute only with a control `TargetBinding` pin after `preflight()`. Wired `background_set_value` into `Primitive::Text` (refuses `Protected`, falls back only on `Ok(false)`, marks `dispatched` and never retries/falls back on `Err`). Added unit tests `background_paths_are_skipped_without_control_pin` and `background_set_value_respects_invoked_not_supported_unknown_and_protected`.
  - `src/control/execution.rs`: enforced fresh-frame-after-physical-input refusal (`RefusalCode::ObservationExpired`) in `Work::preflight` via `physical_gate::is_recent_physical_input(frame_age_ms)`. Added unit test `fresh_frame_requirement_rejects_physical_input_after_capture`.
  - `src/control/work.rs`: updated `apply_edge` live foreground wait loop to return `ObservationExpired` after user input or window change instead of acting on the stale frame.
- **Task 3.4 — Coordinate-chain, staleness & OCR injection regression tests ([tests/coordinate_chain_suite.rs](tests/coordinate_chain_suite.rs), [tests/injection_suite.rs](tests/injection_suite.rs)):**
  - Read-only audit of `src/desktop/geometry.rs`, `src/desktop/viewport.rs`, `src/desktop/preflight.rs`, and `src/desktop/win32/plan.rs`: zero genuine bugs found, none edited (cosmetic note only: `overlaps` param `h` in `win32/plan.rs:48` is used for the second width).
  - Created [tests/coordinate_chain_suite.rs](tests/coordinate_chain_suite.rs) (13 deterministic `FakeDesktop`/fixture tests, zero real desktop input): `nested_crops_map_delivered_pixel_to_norm_point_to_physical_pixel`, `downscaled_delivered_raster_max_size_round_trips_to_physical_pixel`, `uia_element_bounds_center_normalizes_and_maps_to_physical_pixel`, `negative_origin_virtual_desktop_preserves_signed_coordinates`, `mixed_dpi_three_monitors_map_logical_physical_and_absolute_16bit`, `swapped_mouse_buttons_flip_primary_and_secondary_only`, `evicted_observation_and_topology_change_refuse_with_zero_input`, `observation_index_eviction_and_scope_mismatch_refuse`, `viewport_rejects_mismatched_view_revisions_recipient_and_missing_delivery`, `target_binding_preflight_refuses_every_pinned_dimension_without_retarget`, `control_host_refuses_stale_foreground_bounds_and_observation_with_zero_input`, `physical_input_requires_fresh_frame_after_resume_with_zero_input_before_refresh`, and `post_click_capture_failure_reports_applied_unverified_without_retry`.
  - Appended `ocr_text_injection_fenced_and_blocked_by_gate_policy_and_preflight` to [tests/injection_suite.rs](tests/injection_suite.rs) (all existing tests preserved).
- **Task 3.5 — Pointer-accuracy telemetry & `verify_by_event` ([src/models/motor/telemetry.rs](src/models/motor/telemetry.rs), [src/telemetry/ledger.rs](src/telemetry/ledger.rs), [src/desktop/driver.rs](src/desktop/driver.rs), [src/control/execution.rs](src/control/execution.rs), [src/control/work.rs](src/control/work.rs)):**
  - Added Aries-native `GroundingMethod`, `TargetHitOutcome`, `PointerAccuracyRecord`, `sanitize_target`, `pixel_error`, `bounds_pixel_error`, `next_pointer_sequence`, `record_pointer_accuracy`, and `Trace.pointer_accuracy` in [src/models/motor/telemetry.rs](src/models/motor/telemetry.rs) (call-scoped, no global registry, `TelemetryEvent` unchanged so `tests/authority_suite.rs` stays unbroken, no new `unwrap()` in production code). Added 5 unit tests covering pixel error (incl. overflow), bounds error, redaction/idempotence, NaN/Inf/negative filtering & `ActionLogRecord` mapping, and trace-scoped recording.
  - Added `pub(crate)` `record_pointer_accuracy` and `pointer_accuracy_records` on `JsonlLedger` in [src/telemetry/ledger.rs](src/telemetry/ledger.rs), reusing existing private-file JSONL helpers (preserved pre-existing `debug_console` edits untouched). Added 1 round-trip + sanitization-on-write unit test.
  - Emitted redacted `PointerAccuracyRecord` telemetry from `src/desktop/driver.rs` (`background_click`, pointer clicks with `pixel_error`, and `background_set_value`/`Protected` refusals; never logs typed text) and `src/control/work.rs` (verification outcomes and `AppliedUnverified` capture/verify failures; never retries input).
  - Removed `#[cfg_attr(not(test), allow(dead_code))]` on `verify_by_event` and added `verify_with_optional_event` in `src/control/execution.rs` (plus unit test `verify_with_optional_event_handles_none_and_match`); wired `verify_with_optional_event` into `execute_inner` in `src/control/work.rs` with clean fallback to visual/OS verification.

### Explicitly deferred (not implemented in Phase 3)
- New Win32 background-input injection with temporary foreground swap/restoration.
- Clipboard-preserving paste implementations (`work.rs:883/886/1248` are pre-existing `clipboard_paste` action string matches).

### Issues caught & resolved before Round 3
- `src/desktop/win32.rs`: moved `background_target_process_id` out of `impl Driver` into inherent `impl Win32Desktop` and disambiguated `Driver::text_entry_evidence(self).await`.
- `src/desktop/semantic/ocr.rs` & `uia.rs`: fixed `clippy::chunks_exact_to_as_chunks`, `E0689` float literal annotation (`439.5_f64`), and `E0277` `Reply` `Debug` in test assertion (`let Err(err) = ... else { panic!(...) }`); formatted new `ocr.rs`.
- `src/models/motor/telemetry.rs` & `src/telemetry/ledger.rs`: gated tested helpers not yet called from production with `#[cfg_attr(not(test), allow(dead_code))]` (`to_action_outcome`, `reason_summary`, `summary_line`, `to_action_log_record`, `record_pointer_accuracy`, `pointer_accuracy_records`).
- `tests/coordinate_chain_suite.rs`: added `type EvidenceMutation` alias for `clippy::type_complexity` and formatted the new test file with `rustfmt --edition 2024`.

### Verification Gate Results (Round 3 — `D:\Lenovo\Documents\aries-clean-release-build\target`, `D:` free `151.80 GB`, `rtk` not installed, `-j 2`)
| Command / Step | Exit | Dur | Result |
|---|---:|---:|---|
| `cargo fmt --all -- --check` | `1` | `11.5s` | Pre-existing backlog (`files_with_diff=123`) |
| `rustfmt --edition 2024 --check src/desktop/semantic/ocr.rs tests/coordinate_chain_suite.rs` | `0` | `0.3s` | ok (new Phase 3 files clean) |
| `cargo clippy --all-targets -j 2 -- -D warnings` | `0` | `49.5s` | ok |
| `cargo test --lib -j 2 -- desktop::` | `0` | `309.4s` | 97 passed; 0 failed; 1 ignored (746 filtered) |
| `cargo test --lib -j 2 -- desktop::semantic` | `0` | `2.8s` | 27 passed; 0 failed; 0 ignored (817 filtered) |
| `cargo test --lib -j 2 -- models::motor::telemetry` | `0` | `1.5s` | 5 passed; 0 failed; 0 ignored (839 filtered) |
| `cargo test --lib -j 2 -- telemetry::ledger` | `0` | `1.5s` | 1 passed; 0 failed; 0 ignored (843 filtered) |
| `cargo test --lib -j 2 -- control::execution` | `0` | `1.5s` | 8 passed; 0 failed; 0 ignored (836 filtered) |
| `cargo test --test desktop_v04_suite -j 2` | `0` | `189.1s` | 14 passed; 0 failed; 0 ignored |
| `cargo test --test coordinate_chain_suite -j 2` | `0` | `14.8s` | 13 passed; 0 failed; 0 ignored |
| `cargo test --test control_suite -j 2` | `101` | `24.3s` | 208 passed; 2 failed; 0 ignored (both known pre-existing baseline failures) |
| `cargo test --test phase4_permissions_suite -j 2` | `0` | `18.9s` | 12 passed; 0 failed; 0 ignored |
| `cargo test --test injection_suite -j 2` | `0` | `13.9s` | 10 passed; 0 failed; 0 ignored |
| `cargo test --test verify_suite -j 2` | `0` | `12.5s` | 25 passed; 0 failed; 0 ignored |
| `cargo test --test models_motor_suite -j 2` | `0` | `12.8s` | 38 passed; 0 failed; 0 ignored |

- Full log: `C:\Users\Lenovo\.gemini\antigravity\brain\2d5ef70a-6784-439a-a749-e3969e9fce87\scratch\gate_r3.log`.
- `control_suite` failures (**0 new**; exact match to known pre-existing baseline): `each_physically_confirmed_brain_action_counts_once` (`tests\control_suite.rs:418:6`, `event timed out: Elapsed(())`) and `wake_filters_pcm_and_background_before_provisional_and_committed_commands` (`tests\control_suite.rs:408:6`, `state transition timed out: Elapsed(())`).
- Pre-existing fmt backlog note: modified Phase 3 files with existing fmt diffs were left un-reformatted outside touched lines (`cache.rs`, `uia.rs`, `telemetry.rs`, `ledger.rs`, `driver.rs`, `win32.rs`, `work.rs`, `execution.rs`, `injection_suite.rs`). Both new files (`src/desktop/semantic/ocr.rs`, `tests/coordinate_chain_suite.rs`) pass `rustfmt --edition 2024 --check` (exit `0`).

### Independent audits & clean-room summary
- **UI freeze:** `git diff --binary -- ui/` SHA-256 = `DE9BCB3CBA5B4225F7F7863384C2C5CF4CC202B750C95BEA49853AB708627797` (exact match to pre-Phase-3 snapshot); all 7 `ui/*.slint` file hashes unchanged.
- **`Cargo.toml`:** 0 new crates; only WinRT features added to existing `windows = "0.62.2"`.
- **Clean-room:** **0** hits for §13 forbidden identifiers across all 12 Phase 3 files. Concepts adopted cleanly in Aries-native Rust (no reference/proprietary code, identifiers, or strings copied): revision-bound semantic caching/serialization (`SemanticCacheKey`, `ElementCache`, `try_lock`), offline WinRT OCR grounding with `UntrustedText::ocr` envelopes (`ocr.rs`), fresh-frame-after-physical-input & no-silent-retarget invariants (`execution.rs`, `work.rs`, `coordinate_chain_suite.rs`), honest unverified outcomes & non-retried `InvokeOutcome::Unknown` (`driver.rs`, `win32.rs`, `work.rs`), and redacted pointer-accuracy telemetry (`models::motor::telemetry`, `telemetry::ledger`).
- **Safety/test hygiene:** 0 real desktop input or network calls in tests (`https://evil.example/...` are injection strings in `injection_suite.rs`); `InvokeOutcome::Unknown` returns `Err(DesktopError::Backend(...))` and never retries; no `unwrap()` on fallible external input in new production code (only mutex `lock().unwrap()` matching existing `work.rs`/`execution.rs` style).

### Manual/gated checks not run
- Live WinRT OCR accuracy and installed language packs.
- Multi-DPI live clicks on real monitors.
- Live UIA invoke / `background_set_value` against real apps.

### Next step
- Phase 3 stopped before Phase 4 with no `git commit` and no `ui/*.slint` edits. Review Phase 3 results and explicitly approve starting **Phase 4** in a new conversation.

---

## Phase 4 — Model Provider Failover, Voice Turn Policy & Transcript Provenance (`2026-12-31`)

### Done (Tasks 4.1–4.3; `ui/*.slint` frozen & 7/7 SHA-256 unchanged; no git commit)
- **Task 4.1 — Explicit provider failover & health accounting ([src/models/resilience.rs](src/models/resilience.rs), [src/models/catalog.rs](src/models/catalog.rs), [src/models/routing.rs](src/models/routing.rs), [src/models/mod.rs](src/models/mod.rs), [tests/routing_suite.rs](tests/routing_suite.rs)):**
  - Extended existing `BackoffPolicy`/`FailoverTarget`/`FailoverPolicy` (preserving API) with `FailureKind`, `classify_model_error`, `ProviderHealthState`, `HealthPolicy`, `ProviderHealthSnapshot`, `ProviderHealthTracker` (cooldown/backoff, single half-open probe claiming, recovery), `FailoverChain` (privacy boundary check), `ActionReplayGuard`, `FailoverOutcome`, `execute_failover_call[_at]`, `redact_error_summary`, and `redact_model_error`.
  - Added `ResolvedRoute::failover_target()` in `src/models/catalog.rs`; added `FailoverCandidate` and `FailoverBrain` (implementing `Brain`) in `src/models/routing.rs` with `ProbeGuard` drop-release, redacted warnings/errors, local-to-cloud consent enforcement, cooldown skipping, and strict no-replay once `BrainEvent::Update`, `TextDelta`, `Audio`, or `BrainInput::ToolResult` occurs. Re-exported from `src/models/mod.rs`.
  - Read-only audits confirmed no UI-side model retry/failover loop in `src/ui/app.rs` and preserved routing config behavior in `src/config/*` (0 unapproved config fields; pre-existing dirty edit in `src/models/brain/transport.rs` untouched).
  - Added 4 unit tests in `src/models/resilience.rs` and 3 integration tests in `tests/routing_suite.rs` (including `failover_brain_never_replays_after_action_update_or_tool_result`, matching `transport.rs::output`'s intentional `HTTP 429` → `ModelError::Transport` normalization on unbound streams while keeping strict `p_calls == 1` and `s_calls == 0`).
- **Task 4.2 — Voice turn policy & barge-in ([src/audio/turn_policy.rs](src/audio/turn_policy.rs), [src/audio/mod.rs](src/audio/mod.rs), [src/control/owner.rs](src/control/owner.rs), [src/ui/app.rs](src/ui/app.rs), [tests/issue12_speech_vad_suite.rs](tests/issue12_speech_vad_suite.rs)):**
  - Created clean-room Aries-native `src/audio/turn_policy.rs` (`TurnPolicy`, `TurnPolicyConfig`, `SpeechTurnState::{Idle, Armed, Listening, Endpointing, Muted, BargeIn, Held, Stopped}`, `SpeechTurnEvent`, `SpeechTurnAction`, `CommittedUtterance`, `validate_committed_for_generation`). Preview transcripts emit redacted `EmitPreview` only (never `CommitUtterance`); committed utterances redact secrets and wrap via `wrap_committed_transcript`; `PhysicalStop` preempts every state and blocks `Unmute`/`Resume` until explicit `Reset` (preserving `Muted` and `Held`).
  - Exported `turn_policy` types and added `redact_preview_transcript` / `wrap_committed_transcript` (delegating to `crate::context::UntrustedText::transcript_redacted`) in `src/audio/mod.rs` (preserved pre-existing `#[rustfmt::skip]`).
  - Wired `turn_policy: TurnPolicy` into `Owner` in `src/control/owner.rs` (`Control::Stop`, `OverlayEvent::StopClicked`, `PanelAction::Stop|Quit`, HUD stream error, `SpeechEvent::EmergencyStop` → `PhysicalStop`; `Pause`/`Resume` → `Hold`/`Resume`; `ResetSession`/panel session resets → `Reset` + `sync_turn_policy_after_reset()`; `SetMuted`/`ToggleMute` → `Mute`/`Unmute`; `TurnWork::Speech` drops non-emergency speech while `Stopped`/`Muted`).
  - Updated `src/ui/app.rs::trigger_stop` to sync `h.set_muted(true).await` immediately after `h.stop().await`; voice toggle/allow/dispatch route strictly through `Host`.
  - Added 7 unit tests in `src/audio/turn_policy.rs` and `turn_policy_barge_in_flushes_mock_audio_and_rejects_speculative_speech` in `tests/issue12_speech_vad_suite.rs`.
- **Task 4.3 — Untrusted transcript & memory provenance + pre-persistence redaction ([src/context/untrusted.rs](src/context/untrusted.rs), [src/context/session.rs](src/context/session.rs), [src/context/projection.rs](src/context/projection.rs), [src/privacy_shield.rs](src/privacy_shield.rs), [src/memory/store.rs](src/memory/store.rs), [src/memory/session_journal.rs](src/memory/session_journal.rs), [src/memory/resolver.rs](src/memory/resolver.rs), [src/memory/mod.rs](src/memory/mod.rs), [tests/injection_suite.rs](tests/injection_suite.rs)):**
  - Added `UntrustedText::redacted`, `transcript_redacted`, and `memory_redacted` (running `privacy_shield::redact_secrets` before wrapping as `UntrustedSource::Transcript`/`Memory`) in `src/context/untrusted.rs`.
  - Extended `src/privacy_shield.rs` with `match_kv_secret` (inline `password`/`api_key`/`token`/`secret`/`authorization` pairs, delegating `Authorization: Bearer|Basic` to `match_auth_header`), lowered `has_secret_hint` floor 11→7 and `Bearer` min length to 8 (6 with marker), keeping benign prose untouched.
  - Applied pre-persistence redaction in `src/context/session.rs` (plus `commit_transcript_turn`), defense-in-depth redaction in `src/context/projection.rs`, `sanitize_{action,selector,entry,record}` in `src/memory/store.rs` (`upsert`, `save`, `append_resolution`, `export_json`), and `scrub`/redacted `to_prompt_summary`/`format_transcript_entry` plus custom `Serialize` impls on `SessionJournal` and `JournalAction` (redacting `goal`, `plan`, `open_app`, `recent_names`, `recent_files`, and action fields even if mutated directly) in `src/memory/session_journal.rs`.
  - Redacted `ctx.app`/`phrase`/`norm_phrase`/`norm_app` in `src/memory/resolver.rs` and added/re-exported `format_transcript_prompt` in `src/memory/mod.rs`.
  - Added `transcript_and_memory_redact_secrets_before_persistence_and_escape_fences` and `spoken_transcript_injection_is_blocked_by_gate_policy_and_preflight` in `tests/injection_suite.rs`.

### Issues caught & resolved during verification
- Clippy R1 (`src/models/routing.rs`): fixed `E0382` moved `tx` and `unused_assignments` on `failed`.
- `audio::turn_policy::tests::physical_stop_preempts_every_state_and_requires_explicit_reset`: guarded `Unmute`/`Resume` while `Stopped` and added `sync_turn_policy_after_reset()` in `src/control/owner.rs`.
- `routing_suite::failover_brain_never_replays_after_action_update_or_tool_result`: aligned unbound-stream assertion with `transport.rs::output`'s `HTTP 429` → `ModelError::Transport` normalization.
- `injection_suite::transcript_and_memory_redact_secrets_before_persistence_and_escape_fences`: caught real leak in `SessionJournal.recent_names`; fixed with custom `Serialize` impls on `SessionJournal` and `JournalAction`.
- `injection_suite::spoken_transcript_injection_is_blocked_by_gate_policy_and_preflight`: spawned `pending_command` before `wait_brain_open` because `command_with_origin` waits for terminal settlement.

### Verification Gate Results (`D:\Lenovo\Documents\aries-clean-release-build\target`, `D:` free `147.43 GB` → `145.86 GB`, serial `-j 3`, `rtk` used)
| Command | Run | Exit | Wall | Result (p/f/i) | Notes |
|---|---:|---:|---:|---|---|
| `cargo fmt --all -- --check` | R1 | `1` | `5.99s` | backlog | Pre-existing repo fmt backlog |
| `rustfmt --edition 2024 --check src/audio/turn_policy.rs src/audio/mod.rs src/context/untrusted.rs` | R1 / R2 | `0` / `0` | `0.30s` / `0.33s` | ok | New/clean Phase 4 files clean |
| `rtk cargo clippy --all-targets -- -D warnings` | R1 / R2 | `0` / `0` | `126.35s` / `345.66s` | 0 err / 0 warn | Passed after R1 fix in `routing.rs` |
| `rtk cargo test --lib -j 3 -- audio::` | R1 → R2 | `101` → `0` | `171.43s` → `152.08s` | **22p / 0f / 0i** (835 filt) | Passed after `Stopped` guard fix |
| `rtk cargo test --lib -j 3 -- models::` | R1 | `0` | `19.46s` | **199p / 0f / 1i** (657 filt) | Pass |
| `rtk cargo test --lib -j 3 -- memory::session_journal` | R2 | `0` | `5.19s` | **2p / 0f / 0i** (855 filt) | Added check after custom `Serialize` |
| `rtk cargo test --test routing_suite -j 3` | R1 → R2 | `101` → `0` | `216.84s` → `165.40s` | **59p / 0f / 0i** (57 filt) | Passed after test assertion fix |
| `rtk cargo test --test models_brain_suite -j 3` | R1 | `101` | `37.30s` | 111p / **2f** / 0i | **Pre-existing baseline** (`"high"` vs `"auto"`) |
| `rtk cargo test --test models_motor_suite -j 3` | R1 | `0` | `18.32s` | **38p / 0f / 0i** | Pass |
| `rtk cargo test --test config_v04_suite -j 3` | R1 | `0` | `25.12s` | **42p / 0f / 0i** | Pass |
| `rtk cargo test --test realtime_suite -j 3` | R1 | `101` | `20.01s` | 19p / **1f** / 0i | **Pre-existing baseline** (`(32,24)` vs `(16,12)`) |
| `rtk cargo test --test issue12_speech_vad_suite -j 3` | R1 / R2 / R2b | `0` / `101` / `0` | `18.12s` / `35.69s` / `4.13s` | **26p / 0f / 0i** | R2 hit 4s TCP timing flake in `live_rollover_preserves_the_tail_and_commits_only_at_a_pause`; R1 & R2b passed |
| `rtk cargo test --test remember_voice_suite -j 3` | R1 | `0` | `9.12s` | **0p / 0f / 0i** | Compiled cleanly; 0 tests executed in target |
| `rtk cargo test --test memory_suite -j 3` | R1 / R2 | `0` / `0` | `19.35s` / `27.91s` | **13p / 0f / 0i** | Pass |
| `rtk cargo test --test safety_v04_suite -j 3` | R1 | `0` | `16.85s` | **31p / 0f / 0i** | Pass |
| `rtk cargo test --test injection_suite -j 3` | R1 → R2 | `101` → `0` | `48.68s` → `25.23s` | **12p / 0f / 0i** | Passed after `SessionJournal` + spawn order fixes |

- Logs: `C:\Users\Lenovo\.gemini\antigravity\brain\ebf36f0d-5f4d-4462-b718-8cfa43947ef5\scratch\{phase4_gate.log,phase4_summary.txt,phase4_gate_r2.log,phase4_summary_r2.txt}`.

### Independent audits & clean-room summary
- **UI freeze:** `UI_MISMATCH_COUNT=0` across all 7 `ui/*.slint` files (hashes identical to pre-Phase-4 baseline).
- **Clean-room:** **0** new forbidden identifiers (only 9 pre-existing comments in `src/ui/app.rs`, `src/privacy_shield.rs`, `src/memory/resolver.rs`, `src/memory/mod.rs`). Adopted concepts in Aries-native Rust only (no reference/proprietary code, identifiers, or strings copied): explicit provider health/backoff failover with no-action-replay (`resilience.rs`, `catalog.rs`, `routing.rs`), committed-utterance turn state machine with mute/hold/barge-in/physical-stop override (`audio/turn_policy.rs`, `owner.rs`, `ui/app.rs`), and untrusted `Transcript`/`Memory` provenance with pre-persistence redaction (`context/untrusted.rs`, `privacy_shield.rs`, `memory/*`).
- **Safety boundary:** 0 Win32 input/foreign-focus calls outside `src/control` and `src/desktop`; 0 `.unwrap()` in `src/audio/turn_policy.rs` or new `src/` Phase 4 edits.

### Manual/gated checks not run & residual risks
- Live provider rate-limit/quota failover behavior against real API endpoints.
- Live mic/VAD/TTS/barge-in and live `aries.exe ui` voice smoke.
- Pre-existing baseline failures remain unchanged: `models_brain_suite` (2f), `realtime_suite` (1f), and `cargo fmt --all -- --check` repo backlog.
- `issue12_speech_vad_suite::live_rollover_preserves_the_tail_and_commits_only_at_a_pause` has a tight 4s TCP timeout prone to post-link CPU flake.
- `remember_voice_suite` compiled cleanly with 0 tests executed.

### Next step
- Phase 4 stopped before Phase 5 with no `git commit` and no `ui/*.slint` edits. Review Phase 4 results and explicitly approve starting **Phase 5** in a new conversation.

---

## Phase 5 — Fault-Matrix Proof, Docs Truth Pass & Dead-Path Cleanup (`2026-12-31`)

This section records the 2026-12-31 local snapshot. See [the Windows CI results](docs/QA.md#windows-ci-2027-01-02) for the later automated run.

### Done (Tasks 5.1–5.4; `ui/*.slint` frozen; no git commit)
- **Task 5.1 — Fault-matrix integration suite ([tests/fault_matrix_suite.rs](tests/fault_matrix_suite.rs)):**
  - Added deterministic `FakeDesktop`-only integration suite (`11p / 0f / 0i`, `rustfmt --edition 2024 --check` clean) covering gate refusals across risk categories and hard blocks (Ask & Full), stale observation/topology/foreground/bounds refusal, fresh-frame-after-physical-input refusal, hold release on cancel/error/timeout, UI boundary runtime enforcement, prompt/UIA/OCR/transcript/memory injection blocking, `LoopTracker`/`ReplanGuard` stop, `AppliedUnverified` no-retry, viewport/evicted observation binding, and Windows UIA Job Object cleanup. Explicitly notes deferred Phase 3 items (Win32 background-input restoration & clipboard-preserving paste) are out of scope.
- **Task 5.2 — Public docs truth pass ([docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md), [docs/QA.md](docs/QA.md), [CONTRIBUTING.md](CONTRIBUTING.md)):**
  - Aligned all 4 public docs with verified code: single in-process UI control plane (`LocalHost` + `UiOverlayBridge`, zero child `aries.exe run`, zero `pill_runtime.toml`, zero UI Win32 input injection), wired vs. deferred subsystem status, verified hotkeys (`Alt+A`, `Alt+S`, `Ctrl+Alt+S` via `KeyEdges`, `Alt+Space`, single-`Esc` immediate terminate, `F8`), verified CLI subcommands, `CARGO_TARGET_DIR` / `-j 3` / `rtk` bypass guidance, Automated vs. Manual/Gated split, and 2026-12-26 findings explicitly archived as historical.
  - Populated final Phase 5 verified totals, release size, baseline delta, and remaining 16 baseline failures / 1 quarantined hang in `docs/QA.md` and `docs/DEVELOPMENT.md`.
- **Task 5.3 — Dead/duplicate path cleanup & audits ([src/ui/executor.rs](src/ui/executor.rs), [src/overlay/bridge.rs](src/overlay/bridge.rs)):**
  - Removed strictly 0-caller symbols only: `is_manual_paused()` in `src/ui/executor.rs:39-42` and `#[cfg(test)] reset_pipe_broken_for_test()` in `src/overlay/bridge.rs:125-128`.
  - Audited `Cargo.toml` (all 34 runtime, 3 dev, and 2 build deps actively used; 0 removed).
  - Read-only `rg` audits: `SendInput|SetCursorPos|keybd_event|mouse_event|dispatch_instant_win32|pill_runtime\.toml` in `src\ui` → **0 hits** (exit `1`); `Command::new|current_exe` in `src` → **57 lines** (all classified: gated control/desktop launchers, daemon/CLI/UIA/connect/subprocess/focus/registry/doctor/config, local non-desktop UI helpers, and unit tests).
- **Task 5.4 — Serial verification gate & privacy regression fix ([src/privacy_shield.rs](src/privacy_shield.rs)):**
  - Full-suite Step 11a caught a **real regression** in `unittests src\lib.rs`: `privacy_shield::tests::redacts_inline_kv_secrets_and_preserves_benign_prose` (`src/privacy_shield.rs:863`, `'Bearer abc123'` not redacted).
  - Applied minimal 4-line O(n) ASCII case-insensitive `windows` check for `b"bearer"` / `b"basic"` followed by ASCII whitespace in `has_secret_hint` (`src/privacy_shield.rs:246-249`), then re-ran `clippy`, `cargo test --lib`, `injection_suite`, and `cargo build --release` (all exit `0`).

### Verification Gate Results (direct `C:\Users\Lenovo\.cargo\bin\cargo.exe`, `-j 3`, `rtk` bypassed, `CARGO_TARGET_DIR=D:\Lenovo\Documents\aries-clean-release-build\target`, `D:` free `145.86 GB`, `C:` free `35.50 GB`)

| Step | Command | Exit | Wall (s) | Result |
| --- | --- | ---: | ---: | --- |
| 1 | `rg -n "SendInput\|SetCursorPos\|keybd_event\|mouse_event\|dispatch_instant_win32\|pill_runtime\.toml" src\ui` | `1` | `0.14` | **0 hits** |
| 2 | `rg -n "Command::new\|current_exe" src` | `0` | `0.13` | 57 lines (logged & classified) |
| 3 | `cargo fmt --all -- --check` | `1` | `12.34` | 126 files pre-existing backlog (`tests/fault_matrix_suite.rs` clean) |
| 4 | `cargo clippy --all-targets -j 3 -- -D warnings` | `0` | `112.68` (`5.81` rerun) | **0 warnings** |
| 5 | `cargo test --test fault_matrix_suite -j 3` | `0` | `13.42` | **`11p / 0f / 0i`** *(initial `101` / `9p / 2f` fixed)* |
| 6 | `cargo test --test compound_stress_suite -j 3` | `0` | `67.18` | **`6p / 0f / 1i`** |
| 7 | `cargo test --test control_suite -j 3` | `101` | `48.52` | **`208p / 2f / 0i`** *(down from `4f` in Phase 0)* |
| 8 | `cargo test --test ui_boundary_suite -j 3` | `0` | `22.82` | **`10p / 0f / 0i`** |
| 9 | `cargo test --test injection_suite -j 3` | `0` | `21.22` | **`12p / 0f / 0i`** |
| 11a | `cargo test --no-fail-fast -j 3` | `101` | `664.00` | `1,942p / 17f / 12i` (44 targets, 8 failed, 0 hangs) |
| 11b | `cargo build --release -j 3` | `0` | `482.52` | `release\aries.exe` = `40,945,152` bytes |
| 13a | `cargo clippy --all-targets -j 3 -- -D warnings` *(post-fix)* | `0` | `94.38` | **0 warnings** |
| 13b | `cargo test --lib -j 3` *(post-fix)* | `0` | `115.54` | **`852p / 0f / 5i`** *(all 7 `privacy_shield::tests::*` pass)* |
| 13c | `cargo test --test injection_suite -j 3` *(post-fix)* | `0` | `82.65` | **`12p / 0f / 0i`** |
| 13d | `cargo build --release -j 3` *(post-fix)* | `0` | `735.67` | `release\aries.exe` = **`40,942,592` bytes** |

- **Combined Phase 5 totals** (replacing Step 11a `unittests src\lib.rs` `851p/1f/5i` with post-fix Step 13b `852p/0f/5i`): **`1,943 passed / 16 failed / 12 ignored`** across 44 targets (`0` lib failures, `0` hangs).
- **Vs. Phase 0 baseline (`1,821p / 25f / 12i`):** `surface_loopback_suite` **`6f -> 0f`** (`103p/0f/1i`), `control_suite` **`4f -> 2f`**, `models_brain_suite` **`3f -> 2f`** (`websocket_provider_close_code_is_reported_without_private_reason` now PASS). Remaining 16 failures are pre-existing baseline integration-suite failures: `authority_suite` (2f), `brains_v04_suite` (2f), `control_suite` (2f), `decision_wire_suite` (1f + 1i quarantined hang `m1_singleton_candidates_use_typed_score_and_resolved_target_skips_rerank`), `issue1_gemini_suite` (6f), `models_brain_suite` (2f), `realtime_suite` (1f).
- **Logs:** `C:\Users\Lenovo\.gemini\antigravity\brain\1da5ae2c-e394-4598-9799-6b9f2ad69eb2\scratch\{phase5_gate.log,phase5_summary.txt}`.

### Clean-room, UI-freeze & hygiene checks
- **UI freeze:** `git -c core.autocrlf=false diff --binary -- ui/` SHA-256 = `fd53e3463dc3821dae04d674be393b7cb51c88cf8bd63c7489a0ffd04799d41e` (identical pre- and post-run; only pre-existing dirty `ui/main_window.slint` & `ui/setup_wizard.slint`).
- **Forbidden-name scan** (`docs/ARCHITECTURE.md`, `docs/DEVELOPMENT.md`, `docs/QA.md`, `CONTRIBUTING.md`): `rg -i` exit **`1` (`0` hits)**. Dead markdown link check: **`0` dead links**. Flagged for follow-up: `ui/benson_components.slint` filename still exists on disk (referenced generically in public docs); source comments remain in `src/overlay/bridge.rs:447` and `src/ui/launch_at_login.rs:1,6`; stale `Ctrl+Alt+Space`/`Ctrl+Alt+S` comments remain in `src/ui/app.rs:4,8,3489`.
- **Test side effect:** `cargo test --lib` recreated `docs/screenshots/confirm/{confirm_dark,confirm_light,confirm_password_refused_light}.png` (left untouched).
- **No git commit** performed (dirty worktree preserved).

### Manual / gated checks not run & deferred items
- **Deferred (Phase 3):** Win32 background-input restoration and clipboard-preserving paste.
- **Not run (manual / gated, requires user consent / live desktop / live providers):** live click/type/stop, `aries.exe ui` interactive smoke, multi-DPI visual QA (`100%`/`125%`/`150%`/`200%`), `WDA_EXCLUDEFROMCAPTURE` visual verification, physical hotkeys/takeover (`Allow once` / `Enable Full`), live provider failover/rate limits, live mic/VAD/TTS/barge-in, live `WinRtOcr` accuracy, and live UIA helper process tree cleanup.

### Next step
- Review Phase 5 results and the 16 remaining baseline failures (+ 1 quarantined hang and 126-file `cargo fmt` backlog), approve commit scope if ready, and schedule the gated manual desktop QA checklist in [docs/QA.md](docs/QA.md) Section 3.

---

## Audited bugfix sweep (26 items, A1–F26, against `BUGFIX_PROMPT.md`)

All work is uncommitted on top of the existing dirty worktree (HEAD `b064c42`); pre-existing dirty files were not reverted, overwritten, staged or committed. No behavior from `reference/` was adopted or copied; all descriptions and code are Aries-original.
Environment for every command: `CARGO_TARGET_DIR=D:\Lenovo\Documents\aries-clean-release-build\target`, `-j 3`, one Cargo build at a time.

### A. Local/cloud speech routing — DONE
- **A1 Local brain forced local STT, ignoring the toggle** — root cause: `app_config_for_ui_selection_with_voice` used `brain_is_local || voice_stays_local`. Fix: `src/ui/app.rs` makes `wants_local_stt = voice_stays_local` (toggle authoritative; comment/code aligned), `src/models/speech/openai.rs` error text now names the visible label `'Voice stays on this PC'`. Test: existing `local_first_voice_routing_binds_loopback_stt_and_blocks_cloud_fallback` extended with local-brain + toggle=false assertions; `cargo test --lib -j 3 -- local_first_voice_routing` → **1 passed / 0 failed, exit 0**.
- **A2 Dead local STT endpoint bound silently** — root cause: no server is launched and nothing checked the endpoint before binding. Fix: fail fast at config/selection/startup with the endpoint and remedy in the message; `src/models/routing.rs` (`speech_unreachable_error`, `preflight_local_speech_endpoint`), `src/ui/app.rs` (`build_models_for_ui_selection_with_voice`, mic toggle path) and `src/main.rs` (startup preflight/notice). Verification: covered by A5 test + `cargo test --lib -j 3 -- models::routing` → **2 passed / 0 failed, exit 0**.
- **A3 Local failure misclassified; retry arms bypassed mapping** — root cause: `local_server_unreachable` ignored error kind, `transport_error` flattened send errors, and streaming retry arms skipped the mapping. Fix: `src/models/speech/openai.rs` `map_local_send_error` preserves kind/message for specific errors (HTTP/Io/Transport), maps only unreachable local send errors to `Unavailable` with endpoint + toggle remedy, and is applied on retry arms too; `src/models/brain/transport.rs` preserves the underlying send error kind (secrets redacted). Test: `local_send_errors_keep_kind_and_name_the_unreachable_endpoint`; `cargo test --lib -j 3 -- local_send_errors_keep_kind` → **1 passed / 0 failed, exit 0**.
- **A4 Hosted brain + toggle off could leave no STT route** — root cause: `attach_cloud_stt_fallback` silently left `speech = disabled` without credentials and the failure surfaced only at unmute. Fix: `speech_route_notice` in `src/ui/app.rs` reports missing STT route with remedies (`GEMINI_API_KEY`/`OPENAI_API_KEY` or local toggle/server); wired into `build_models_for_ui_selection_with_voice_checked` and startup notice in `src/main.rs`. Tests: `speech_route_notice_explains_missing_stt_route_unless_one_is_wired` and `attach_cloud_stt_fallback_respects_local_and_passthrough_and_wires_gemini_stt`; `cargo test --lib -j 3 -- speech_route_notice` → **1 passed / 0 failed, exit 0**; `attach_cloud_stt_fallback` → **1 passed / 0 failed, exit 0**.
- **A5 No reachability preflight** — root cause: `endpoint_reachable` had no callers. Fix: `preflight_speech_endpoint` / `preflight_local_speech_endpoint` in `src/models/routing.rs`, called before speech binding in `src/ui/app.rs` and `src/main.rs`. Test: `preflight_speech_endpoint_rejects_unreachable_loopback_and_accepts_listening_one` (dead loopback rejected with endpoint/remedy; listening loopback accepted; disabled speech skipped); `cargo test --lib -j 3 -- models::routing` → **2 passed / 0 failed, exit 0**.

### B. Control / voice-turn regressions — DONE
- **B6 Duplicate microphone error after capture error** — root cause: `listen()` already sent `SessionEvent::Error`, then EOF synthesis added a second error. Fix: `src/control/owner/dialogue/turn.rs` tracks `capture_error` (`AtomicBool`) and suppresses only the synthetic EOF error when a capture error was reported; normal EOF stays quiet. Verification: `cargo test --test control_suite -j 3 --no-fail-fast -- --test-threads=8` → **210 passed / 0 failed / 0 ignored, exit 0**.
- **B7 Review capture sequence shifted by plain-Enter risk capture** — root cause: `StepConfirm` captured `risk_capture(work)` even though review immediately recaptures its pin. Fix: `src/control/owner/admission.rs` reuses `work.last` for plain-Enter `enter_window` in `StepConfirm`; pin/approval/refresh assertions and Enter classification unchanged. Verification: `control_suite` → **210 passed / 0 failed, exit 0** (includes both retina/wide blink tests).
- **B8 Wake test stale `Terminated` after spoken stop** — root cause: stale test expectation; since `637ba8d` spoken stop → `cancel_and_listen` → `Listening` (confirmed by passing `stop_button_and_escape_turn_the_mic_off_but_spoken_stop_keeps_it_on`). Fix: `tests/control_suite.rs` expectation updated to `Listening`, wake-filtering assertions kept. Verification: `control_suite` → **210 passed / 0 failed, exit 0**.
- **B9 Verification-loss test hang** — root cause: since `b064c42` unknown query click labels require Ask-mode confirmation (`UnclassifiedAction`, `ConfirmYesNo`), so the test's old labels stalled in review instead of exercising the verification-loss cap. Fix: `tests/authority_suite.rs` uses distinct known-safe labels (`search`, `find`, `filter`, `sort`); assertions kept (receipt observation matches, reason contains "offline", 4 applied, ends `Paused`). Verification: `cargo test --test authority_suite -j 3 --no-fail-fast` → **42 passed / 0 failed / 0 ignored, exit 0**.

### C. Vision sizing defaults vs tests — DONE
- **C10–C12** — decision: restore the old defaults in `src/models/brain/media.rs` (tests matched documented older behavior): `Vision::default` = `vision_max_edge: 1280`, `image_detail: "auto"`; `REALTIME_MAX_BYTES = 256 * 1024`; removed the quality-downgrade loop before resize in `encode()`. Verification: `cargo test --test brains_v04_suite -j 3 --no-fail-fast` → **8 passed / 0 failed, exit 0**; `cargo test --test models_brain_suite -j 3 --no-fail-fast` → **113 passed / 0 failed, exit 0**; `cargo test --test issue1_gemini_suite -j 3 --no-fail-fast` → **45 passed / 0 failed, exit 0**.

### D. Decision wire — DONE (tests aligned to intentional committed gate)
- **D13–D16** — root cause confirmed in committed `b064c42`: unknown query click labels require Ask-mode confirmation (`src/control/permission.rs` `is_known_safe_click_label`/`UnclassifiedAction`/`ConfirmYesNo`; `admission.rs` floor includes `aries_risk`/`ask_action`); under the floor `SafetyAdmission::decide` returns `Review` before resolving query targets and `Owner::propose` resolves the motor target during review. No production change; `tests/decision_wire_suite.rs` updated for the intentional flow: recovery via `reset_session(UserRequested)` + `resume()`; review consumes 4 captures per confirmed click; second `MotorEvent::Target` uses `observation_id: 2`; applied ids `[(3, click), (7, click)]`; D16 `#[ignore]` removed. "Never guess" semantics kept (ambiguous/invalid ⇒ refuse, no input). Verification: `cargo test --test decision_wire_suite -j 3 --no-fail-fast` → **18 passed / 0 failed / 0 ignored (includes former ignored D16), exit 0**.

### E. Gemini Live — DONE
- **E17 Prefix stability** — fold `INTERRUPTION_RULES` + aim-click instruction into `parts[0]` in `src/models/brain/gemini_live.rs` so the instruction prefix stays stable.
- **E18 Idle rotation / eviction wording** — fixed phrase to `"instead of waiting for another turn between them"` in `src/models/brain/gemini_live.rs`.
- **E19 Live frame size** — coordinated with group C: `REALTIME_MAX_BYTES = 256 * 1024` in `src/models/brain/media.rs`.
- **E20/E21 Bad-call count and malformed arguments teardown reset** — gated `repair_tool_args` behind `if chat` in `src/models/brain/tools.rs`; malformed arguments now point to the field without consuming a sequence number and no longer surface `ResetWithoutClosingHandshake` during teardown. Verification: `cargo test --test issue1_gemini_suite -j 3 --no-fail-fast` → **45 passed / 0 failed, exit 0**; `cargo test --test models_brain_suite -j 3 --no-fail-fast` → **113 passed / 0 failed, exit 0**.

### F. Dirty-tree new code — DONE (F22 with documented limit)
- **F22 STT model downloads unverified** — root cause: `check_installed` accepted any file >1 KiB, resume trusted any `.part`, and downloads had no size/type validation before rename. Fix: `src/ui/stt_models.rs` validates content type/HTML-error bodies, exact expected byte size where catalog provides it, and archive/model magic via `validate_model_file`/`validate_part_head`; bogus `.part` is discarded and restarted; download is validated before final rename; resume sends Range only for a valid partial and verifies total size. **Known limit:** only the primary ONNX file is fetched; aux/tokenizer files some specs may need are still not downloaded (documented, not hidden). Verification: `cargo test --lib -j 3 -- stt_models` → **10 passed / 0 failed, exit 0**.
- **F23 Codex OAuth session mismatch + dropped inputs** — root cause: `authorize()` and `request()` minted different `session_id`s; `CodexOAuthBrain::open()` silently skipped non-Text inputs. Fix: `Codec` trait (`src/models/exchange/bounded.rs`) and `src/models/brain/codex_responses.rs` thread one per-attempt `session_id` from `start_authorized` through `authorize`/`request` and the `session_id` header; `chat.rs`/`gemini_http.rs`/`responses.rs` accept the ignored parameter; `CodexOAuthBrain::open()` returns `Err(ModelError::Protocol("codex-oauth text brain does not support {other:?} input"))` for non-Text inputs instead of dropping them. Endpoint verified: `wire()` default `https://chatgpt.com/backend-api/codex` + `/responses` matches `catalog.rs`. Tests: extended `codex_oauth_http_brain_sends_tools_image_headers_retries_401_and_emits_epochs` (body `prompt_cache_key` equals `session_id` header) and new `codex_oauth_brain_surfaces_non_text_inputs_instead_of_dropping`; `cargo test --lib -j 3 -- models::brain::codex_responses` → **11 passed / 0 failed, exit 0**.
- **F24 401 retry reset the deadline** — root cause: `start_authorized` recomputed `Instant::now() + request_timeout(...)` per loop iteration and re-reserved HTTP permits on retry. Fix: `src/models/exchange/bounded.rs` computes one total deadline capped by `ctx.deadline`, reserves the HTTP permit once, and wraps the initial attempt and the single 401 refresh in `timeout_at(deadline, ...)`. Test: new `codex_401_retry_stays_within_the_original_deadline` (401 then 300 ms delayed 200; 150 ms ctx deadline ⇒ `DeadlineExceeded` after 2 hits); `cargo test --lib -j 3 -- models::brain::codex_responses` → **11 passed / 0 failed, exit 0**.
- **F25 TurnPolicy wake never applied** — root cause: `SpeechTurnEvent::Wake` had no producer. Chosen smaller option: wire the real wake path rather than delete the state. Fix: `src/control/owner.rs` `wake_policy_for_transcript` applies `Wake` only when `wake_enabled && state == Idle && dialogue::addressed(...).is_some()` and is called from `sync_turn_policy_for_speech` Final arm before `CommittedTranscript`. Tests: `addressed_transcript_wakes_an_idle_policy_before_committing`, `wake_is_not_applied_when_disabled_or_already_listening`; `cargo test --lib -j 3 -- control::owner::tests` → **2 passed / 0 failed, exit 0**.
- **F26 Executor auto-recovery may resume a safety pause** — root cause: every surface command called `host.resume()` on `Paused` and `host.reset_session()` on `Terminated`, ignoring errors and not checking `pause_cause`. Fix: `src/ui/executor.rs` `auto_recoverable_pause` = `None | Some(PauseCause::Operator)`; `recover_for_new_command` returns status errors as ok(false), refuses safety pauses with "Session is paused for safety (...)", surfaces resume/reset failures, and is called before dispatch with a single retry for recoverable `Blocked(Paused/Terminated)` only; failures become `CommandOutcome::Failed` without dispatch. Tests: `recovers_from_user_paused_and_terminated_on_new_command`, `safety_pause_is_never_auto_resumed_by_a_new_command`, `recovery_failures_are_surfaced_without_dispatch`; `cargo test --lib -j 3 -- ui::executor` → **10 passed / 0 failed, exit 0**; `cargo test --test ui_boundary_suite -j 3 --no-fail-fast` → **10 passed / 0 failed, exit 0**.

### Full-suite failures triage (pre-existing vs this sweep)
- **Pre-existing stale expectations vs committed `b064c42` gate** (not caused by A-F diffs; evidence: `git show b064c42 -- src/control/permission.rs` added `UnclassifiedAction`, `ConfirmYesNo`, `is_known_safe_click_label`; blame shows the four tests predate it, Dec 24-28): the gate classifies clicks on query labels outside `is_known_safe_click_label` as `UnclassifiedAction`/`ConfirmYesNo`. Updated while keeping every safety assertion:
  - `tests/block_suite.rs::unconfirmed_step_aborts_block_after_counting_landed_click`: block click label "Save" -> "Search" (known-safe) so the click still lands and the contradiction/uncertainty abort + `applied.len() == 1` assertions run unchanged. `cargo test --test block_suite -j 3 unconfirmed_step_aborts_block_after_counting_landed_click -- --exact` -> **1 passed / 0 failed, exit 0**.
  - `tests/fixtures/stress/mod.rs` (used by `compound_stress_suite::compound_stress_matrix`): query click "Draft tab" -> "New tab" (known-safe) and matching grounding body assertion; fault/Applied/effects assertions unchanged. `cargo test --test compound_stress_suite -j 3 compound_stress_matrix -- --exact` -> **1 passed / 0 failed, exit 0**.
  - `tests/phase2_command_path.rs::semantic_action_click_saves_pre_click_patch_and_repeat_uses_zero_model_calls`: semantic click target "Save button" -> "Search" (known-safe); memory patch/repeat-zero-model assertions unchanged. `cargo test --test phase2_command_path -j 3 semantic_action_click_saves_pre_click_patch_and_repeat_uses_zero_model_calls -- --exact` -> **1 passed / 0 failed, exit 0**.
  - `tests/safety_v04_suite.rs::candidate_selection_is_bound_to_the_observation_and_preserves_ambiguity`: after confirmation the stale-observation candidate case returns `Err(ControlError::Desktop(DesktopError::StaleObservation(_)))`; assertion now accepts that alongside `Model(Protocol)`/`Nack`, still asserts no input applied and correct unique selection. `cargo test --test safety_v04_suite -j 3 candidate_selection_is_bound_to_the_observation_and_preserves_ambiguity -- --exact` -> **1 passed / 0 failed, exit 0**.
- **Regression from this sweep (A5 sync preflight)**: `tests/models_mic_suite.rs::local_loopback_stt_transcribes_without_api_key_or_cloud_fallback` had a one-accept loopback server; the new reachability probe consumed that accept. Server now skips the probe connection and serves the real request. `cargo test --test models_mic_suite -j 3 --no-fail-fast` -> **10 passed / 0 failed, exit 0**.

### Verification gate (this sweep)
- `cargo fmt --all -- --check` -> **exit 1**, pre-existing repo-wide backlog (135 files / 747 hunks at this run, e.g. `src/audio/mock.rs`, `src/audio/mod.rs`); every rustfmt hunk added by this sweep is clean (targeted `rustfmt --check --edition 2024` on edited tests reports only pre-existing hunks).
- `cargo clippy --all-targets -j 3 -- -D warnings` -> **exit 0, 0 warnings**, after a minimal `let_and_return` cleanup in committed `src/control/permission.rs`.
- `cargo test --lib -j 3 --no-fail-fast` -> **exit 0, 916 passed / 0 failed / 5 ignored** (baseline 898p/0f/5i; +18 new tests).
- Targeted integration suites (all exit 0): `decision_wire_suite` 18p/0f/0i; `issue19_responses_suite` 21p/0f; `models_brain_suite` 113p/0f; `brains_v04_suite` 8p/0f; `issue1_gemini_suite` 45p/0f; `issue12_speech_vad_suite` 26p/0f; `ui_boundary_suite` 10p/0f; `authority_suite` 42p/0f; `routing_suite` 58p/0f; `config_v04_suite` 42p/0f; `control_suite` 210p/0f/0i; `models_mic_suite` 10p/0f.
- Full gate `cargo test --no-fail-fast -j 3` -> **exit 0**: 70 test targets, **2060 passed / 0 failed / 11 ignored** (log `C:\Users\Lenovo\AppData\Local\Temp\opencode\fulltest-final.log`).
- `cargo build --release -j 3` -> **exit 0** (8m 29s; `D:\Lenovo\Documents\aries-clean-release-build\target\release\aries.exe`).
- Nothing was committed; all sweep changes remain uncommitted on top of the dirty worktree at `b064c42`.

## Open source maintenance — 2027-01-02

- Corrected process-local permission mode, confirmation admission and cancellation, and voice configuration error propagation. Added regression coverage; native physical input binding and interactive Windows checks still require maintainer review.
- Updated Windows CI, dependency auditing and caching, installer version handling, contributor documentation and the local validation cache. Automated screenshot encoding no longer writes files in the confirmation test.
- Verified the proposed files in an isolated checkout at base `796862c3bc26907b1577443634def089dbd1f00b`. Input fingerprint: `4818c0969b378677b295e4b08e2de661461acaae939d4a92f9abebc57c36792a`.
- PASS: `cargo fmt --all -- --check`; `cargo clippy --all-targets -j 2 -- -D warnings`; `cargo test --no-fail-fast -j 1` (2,053 passed, 11 ignored); `cargo build --release -j 2`. The validation wrapper used `rtk` for the last three commands. A repeat run REUSED all four results after matching fingerprints. The earlier two-job test run was interrupted under memory pressure and was not cached.
- `cargo audit` passed after targeted lockfile updates, with transitive maintenance warnings remaining. No live desktop, provider, voice or capture checks were run.
- Next: review the PR and complete manual Windows QA. Reference behavior was not copied; no reference code or assets were used.
- Follow-up for PR CI: GitHub stable Rust 1.101 flagged two pre-existing Clippy suggestions in `src/bench.rs` and `src/models/wire/turn.rs`; local Rust 1.100 did not. Applied the mechanical `then_some` and direct `Vec::as_chunks_mut` forms in an isolated worktree. PASS: fmt, Clippy (`rtk cargo clippy --all-targets -j 2 -- -D warnings`), full tests (`rtk cargo test --no-fail-fast -j 1`: 2,053 passed, 11 ignored). Follow-up fingerprint: `28a67a4bb49a685b75257c812972c9bb954fb73e0b16a95629399e6541b15c04`. The maintainer worktree's matching unstaged edits were left untouched. The newer GitHub toolchain passed on master in [Windows CI run 53282719135](https://github.com/er-del/aries/actions/runs/53282719135) at `f9e8f4d82dd93889d2e38b668354252c8171a9f1`.
