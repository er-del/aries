# Aries — Feature Inventory & Live QA Report

> [!NOTE]
> **Update Notice (2026-12-29):** The body below documents the **2026-12-26 Phase 5 baseline**. Later work — Phase 5.4 (no auto-pause by default, open-app reuse), Phase 6 / 6.1 / 6.2 (12 MCP tools, confirmation pipe, universal cursor / action timer), Phase 7 voice (in progress), Benson UI port, Freefall-inspired main menu redesign, OpenAI SIWC (`chatgpt_siwc`), Privacy Shield (`src/privacy_shield.rs`), Provider Quota usage card (`src/ui/quota_vm.rs`), and autonomous `LoopTracker` / `repair_tool_args` (`src/control/autonomy.rs`) — is tracked in [PROGRESS.md](../PROGRESS.md) and includes **several items that have not yet been live-verified on a real desktop**, plus known legacy takeover/double-Esc test failures listed under `PROGRESS.md` → *Known Failing / Hanging Tests*.

Last updated: **2026-12-26** (Phase 5 complete — final release build `30.57 MiB`, `45.4 ms` cold start, `1,677 passed / 0 failed`, `clippy` clean, `MODE=ask`).
Status legend: **Works (seen)** · **Broken** · **Untested / Not wired yet** · **Needs my test** · **Not built / hidden**

> **Final Phase 5 Verification:** `cargo clippy --all-targets -- -D warnings` (**No issues found**), `cargo test --no-fail-fast` (**1,677 passed, 11 ignored, 0 failed** across **63 suites**), `cargo build --release` (**0 errors**, `30.57 MiB` / `32,051,712 B`, cold start **`45.4 ms` p50**, `MODE=ask`). Zero edits to `assets/` or uncommitted test files.

## Phase 5 Final Changes (Post-`c747e02`, not yet live-run)
- **Escape stops working immediately:** `VK_ESCAPE` inside Pill/Panel during active/paused/reviewing states emits `SurfaceEvent::Stop`; single `Esc` in `control/owner/intervention.rs` pauses with no auto-resume (double-`Esc` terminates).
- **Custom Aries cursor in direct CLI `aries run`:** added `CursorOnlyOverlay` (`src/overlay/bridge.rs`) + `spawn_cursor_overlay()` in `src/main.rs`; upgraded `src/ui/cursor_win32.rs` with real DPI (`GetDpiForSystem`), `120 ms` cubic ease-out glide (respects `SPI_GETCLIENTAREAANIMATION`), and `200 ms` click-ripple hold.
- **Website cookie / consent pop-ups:** added concise visual-cursor dismissal guidance in `src/models/exchange/interactive.rs` (benign banners only; Ask-mode checks unchanged).
- **Multi-line typing fix:** `src/desktop/win32/input.rs` now sends `VK_RETURN` for `\n` (skipping `\r`).
- *Note: these four items passed full `cargo test` + `clippy` + `--release` build; they have **not** been live-exercised on the desktop yet (listed honestly as untested until tried).*

## Live Findings From Phase 5.3 (Pill Essay + Stop)
- **Pill essay task (`"Why Stars Twinkle"`, `gemini-live-1`, Ask mode):**
  - **Works (seen):** launched `Notepad` (`PID 11760`, `verified`), typed **696 characters** (`outcome: "allowed"`, `waiting_confirm=False`, `overlay_unavail=False`, `decider_calls_saved: 1`, `images_sent: 3`, `micro_usd: 11392`), child exited cleanly on its own (`T1_CHILD_EXITED_SELF=True`, `47.5 s`).
  - **Minor typing polish:** `\n` inside `Action::Text` was omitted while typing into Notepad (`TwinkleWhen`, `air.As`, `fluctuate.In`).
- **Stop halfway (`Ctrl+Alt+S` on second Pill task):**
  - **Works (seen):** spawned child (`PID 2156`), stopped and exited cleanly in **`5 ms`** (`child_exited_on_stop=True`, `ui_alive=True`).
- **Not seen live yet:**
  - Live `ConfirmPromptWindow` popup triggered by a Pill model task with a real human Allow/Deny click (unit-tested in `overlay::bridge`).
  - Live 3 s `TakeoverAutoResume` after moving the mouse during a Pill task.
  - Live re-run of `open_url` → `launch_app("Notepad")` (`stale_target` fix is unit-tested in `control::gate`).
  - Visual eyeball of `Aries.Cursor` over wallpaper (`WDA_EXCLUDEFROMCAPTURE` hides it from BitBlt).

## Live Findings From `a9a7aa2` (Skydive Phase 5.2)
### Passing Live (verified on real desktop)
- **Idle RAM:** **`33.4 MB`** RAM (`< 80 MB`, down from `33.98 MB`), `Aries.CommandSurface` (`HWND 0x604EA`), `Aries.Cursor` (`HWND 0x905B0`).
- **Orb / Pill / Panel (`Aries.CommandSurface`):**
  - **Hover-glow only:** `HOVER_OPENED_PILL=False`.
  - **Click Orb → Pill:** `CLICK_PILL=True FOCUSED=True`.
  - **Short model name in Pill & Panel:** inspected live dumps `surface_pill.png` and `surface_panel.png` — shows **`gemini-live-1`** cleanly (previous `"Google Gemini..."` fixed).
  - **Centered `Dark` label in Panel:** inspected `surface_panel.png` — **`Dark`** text is centered inside its pill button, alongside `"Ask mode (safe)"` and real `0 calls` recents.
  - **Pill instant command & Stop:** `"open Notepad"` (`0 -> 1`, `action_log`: `open`/`dispatched`/`ask`), `Ctrl+Alt+S` (`action_log`: `stop`/`stopped`, `ALIVE_AFTER_STOP=True`), `surface_pill.png` displays `"Stopped · Cancelled immediately. Held keys released."`.
- **Hosted screenshot consent in CLI `aries.exe run`:**
  - Tested with `skydive_live_notepad.toml` (no `pause_on_user_input = false`, no `interrupt_on_external_input = false`).
  - Zero `hosted_screenshot_omitted_no_consent` warnings in stderr (previous `aad6525` emitted it every turn). `usage-2026-12-26.jsonl` recorded `model: "gemini-live-1"`, `images_sent: 2`, `input_tokens: 10635`, `output_tokens: 69`, `micro_usd: 8287`.
  - *(Note: `image_input_tokens: 0` reflects Gemini Live WS usage-metadata reporting, same as prior runs with `images_sent: 5..10`.)*
- **Always-on Skydive takeover (`aries.exe run`, default config, Ask mode):**
  - Both live runs caught real physical mouse motion immediately and logged `{"action_kind":"takeover","target_summary":"motion","outcome":"takeover","reason":"Paused - you took over"}` in `action_log-2026-12-26.jsonl`.
  - Run 1 exited at `turn=1` with `Aries: Action blocked by session state` after mouse motion paused it (`pause=1`).
  - Run 2 launched `Notepad` (`launch_app`/`allowed`), ran `focus_window` (`allowed`), sent 2 frames (`images_sent: 2`), then paused cleanly on mouse motion (`Physical input paused automation.` on stderr).

### Honest Gaps / Not Yet Wired or Untested
1. **`TakeoverAutoResume` (3 s screen re-check auto-resume):** unit-tested in `src/ui/state.rs`, **not yet connected** to `src/control/owner`'s live auto-resume timer.
2. **`ActionHighlight` (`guide_only` box) & per-step cursor glide:** `ActionHighlight` is stored in `src/overlay/hud_snapshot.rs` but **not yet drawn** inside `src/ui/cursor_win32.rs`; `run_model_task_from_pill` does not yet push per-step glide coordinates to `cursor_win32.rs`.
3. **Pill model loop child exit (`run_model_task_from_pill`):** `aries.exe run --text-only --headless --prompt ...` enters the interactive `Ready` loop waiting on `stdin` (`EXITED=False` after 30 s in live test), and `run_model_task_from_pill` keeps `stdin` piped without sending `quit\n`. Needs EOF/`quit\n` or single-shot exit so completed Pill model tasks terminate promptly.
4. **CLI stderr wording mismatch:** `action_log` records `"reason":"Paused - you took over"`, while CLI stderr prints `"Physical input paused automation."`.
5. **Stale key in user prefs:** `ui_state.json` still carries `"pause_on_user_input": false` from an earlier build (ignored by always-on takeover).
6. **Needs live test:** Pill non-instant model task + follow-up steering, `Ctrl+Alt+Space` stopping an active task, double-Esc (1 s) during a live task, `Settings` new controls (`Custom instructions`, `Cursor speed`, `Reset memory`) clicked live, visual eyeball of `Aries.Cursor` unchanged SVGs & translucent surface over wallpaper (`WDA_EXCLUDEFROMCAPTURE` hides them from BitBlt), `Enable Full…` and `Allow once` physical-input checks, `Models` key Save/Remove/Test, `Memory` JSON CRUD, `Activity` filter clicks, `Setup` wizard, tray right-click menu, `150%` scaling, and repeat UI-memory action after moving a window.

## Feature Status Matrix

| # | Feature | Where in UI / CLI | Code Location | Status |
|---|---|---|---|---|
| 1 | Resting Orb (`48×48`, transparent stacked-depth logo, light glass rim, hover glow only) | Floating desktop surface | `src/ui/surface_win32.rs` | **Works (seen)** (`surface_orb.png`, `HOVER_OPENED_PILL=False`) |
| 2 | Pill (`420×52`, click-to-expand, Collapse/Esc back, drag anywhere, expand inward, short model ID `gemini-live-1`) | Floating desktop surface | `src/ui/surface_win32.rs`, `src/ui/app.rs` | **Works (seen)** (`surface_pill.png`, `CLICK_PILL=True FOCUSED=True`) |
| 3 | Pill `Ctrl+Alt+Space` global hotkey + focus + caret (and stop during active task) | Global hotkey → Pill | `src/ui/app.rs`, `src/ui/surface_win32.rs` | **Works (seen)** (focus) / **Untested** (stop during active task) |
| 4 | Pill `"open Notepad"`, `"scroll down"`, `"minimize this"` | Pill text submit | `src/ui/executor.rs` | **Works (seen)** (`0 -> 1` Notepad in `a9a7aa2`) |
| 5 | Pill multi-step AI commands (Gemini Live) & follow-up steering | Pill text submit | `src/ui/executor.rs`, `src/ui/app.rs` | **Untested / Not wired cleanly** (`stdin` waits for `quit`; live Pill model run not tested) |
| 6 | Panel (`420×320`, real recents, `0 calls`, centered `Dark` pill, `Ask mode (safe)`) | Pill Expand button | `src/ui/surface_win32.rs` | **Works (seen)** (`surface_panel.png`, `PANEL_OPENED=True`) |
| 7 | Orb/Pill drag position persistence | Surface → `ui_state.json` | `src/ui/surface_win32.rs` | **Works (seen)** (`aad6525`: `(1827,81) -> (1727,141)`) |
| 8 | Click-through Aries tilted cursor window (`Aries.Cursor`, `AFF=17`, unchanged SVGs via `resvg`) | Desktop overlay | `src/ui/cursor_win32.rs`, `src/overlay/aries_cursor.rs` | **Untested / Needs my test** (window flags verified; live visual glide & `ActionHighlight` not yet drawn) |
| 9 | Global Stop hotkey (`Ctrl+Alt+S`) & Stop button | Pill / Tray / global | `src/ui/app.rs`, `src/control/owner/intervention.rs` | **Works (seen)** (`ALIVE_AFTER_STOP=True`, `action_log`: `stopped`) |
| 10 | Always-on Skydive takeover (pause switch removed, `"Always on"` badge) | Settings + Control core | `ui/main_window.slint`, `src/control/owner/intervention.rs` | **Works (seen)** (`action_log`: `"Paused - you took over"`) / **Untested** (3 s `TakeoverAutoResume` not wired to live timer) |
| 11 | Permission gate & `aries mode full` CLI refusal | Core / CLI | `src/control/permission.rs`, `src/main.rs` | **Works (seen)** (`phase4_permissions_suite` 12/12) |
| 12 | Physical-input attestation (`Allow once` / `Enable Full`) | Hooks + Confirm + Settings | `src/control/physical_gate.rs` | **Needs my test** (human physical click) |
| 13 | Confirmation prompt (Ask mode) + password refusal | Popup dialog | `ui/confirm_prompt.slint`, `src/ui/confirm.rs` | **Needs my test** |
| 14 | System tray (no `Switch to Full`) | Notification area | `src/tray/win32.rs` | **Needs my test** (live menu click) |
| 15 | Main Window (`Home`, `Models`, `Memory`, `Activity`, `Settings`, Custom instructions, Cursor speed, Reset memory) | Desktop window | `ui/main_window.slint`, `src/ui/main_vm.rs`, `src/ui/app.rs` | **Works (seen)** (renders verified in `settings_full_dark.png`) / **Needs my test** (live clicks on new Settings controls) |
| 16 | Models (`config/models.toml`, `gemini_live` / `gemini-live-1`, Credential Manager) | Models tab | `src/ui/keys_vm.rs` | **Needs my test** (live key entry/Test) |
| 17 | Memory CRUD & read-only `memory/*.md` notes | Memory tab | `src/ui/memory_vm.rs` | **Needs my test** (live JSON CRUD) |
| 18 | Activity filters (`All`/`Allowed`/`Blocked`/`0 calls`) | Activity tab | `src/ui/main_vm.rs` | **Needs my test** (live filter click) |
| 19 | First-run Setup wizard | Startup / Settings | `ui/setup_wizard.slint`, `src/ui/setup.rs` | **Needs my test** |
| 20 | Hosted screenshot consent enforcement in CLI `aries run` | Model routing | `src/main.rs`, `src/models/exchange/{bounded,interactive}.rs` | **Works (seen)** (zero `hosted_screenshot_omitted_no_consent` warnings; `images_sent: 2`) |
| 21 | Gemini Live (`gemini-live-1` over `BidiGenerateContent` `v1beta` WS) | `aries.exe run` | `src/models/brain/gemini_live.rs`, `config/models.toml` | **Works (seen)** (`aad6525` typed `Aries Test` -> `finished`; `a9a7aa2` launched & focused Notepad before physical takeover pause) |
| 22 | Legacy DeskDive HUD removed / Freefall conflict audit | Build / `doctor` | `src/overlay/mod.rs`, `src/main.rs` | **Works (seen)** |
| 23 | `Reduce motion` (`SPI_GETCLIENTAREAANIMATION`) & High contrast | Theme / surface | `ui/theme.slint`, `src/ui/surface_win32.rs` | **Needs my test** |
| 24 | Repeat UI-memory action after moving window (`0 calls`) | Core / CLI | `src/memory/` | **Needs my test** |
| 25 | Voice / mic button | Phase 7 (excluded) | `assets/ui/icons/mic*.svg` | **Not built / hidden** |

## Verification Summary (`a9a7aa2`)
- `cargo test --lib -- ui:: overlay::aries_cursor` → **34 passed**
- `cargo test --test phase4_permissions_suite` → **12 passed**
- `cargo test --test control_suite -- takeover_is_always_on` → **1 passed**
- `cargo clippy --all-targets -- -D warnings` → **No issues found**
- `cargo build --release` → **0 errors** (`7m 41s`)
- Live UI dumps inspected: `surface_orb.png`, `surface_pill.png`, `surface_panel.png` (scratch dir).
- Live `%LOCALAPPDATA%\Aries` backup: `15` files backed up & restored (`MODE=ask`).
