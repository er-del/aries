# Aries — Feature Inventory & Live QA Report

Last updated: **2026-12-26** (live tested on **`target\release\aries.exe`** built from **`aad6525`**, Ask mode, 1920×1080 at 96 DPI / 100%).
Status legend: **Works (seen)** · **Broken** · **Needs my test** · **Not built / hidden**

> **Live QA Session (`aad6525`):** `%LOCALAPPDATA%\Aries` backed up (`15` files) before testing and restored afterwards (`15` files). App was in **`full`** mode beforehand; switched to **`ask`** mode for testing and left safely in **`ask`**. Test `Notepad` closed cleanly. Zero API keys printed/logged.

## Live Findings From `aad6525`
### Passing Live (verified on real desktop)
- **Idle RAM / CPU:** **`33.98 MB`** RAM (`< 80 MB`), **`0.00%`** idle CPU (2 s window).
- **Single-surface morphing Orb / Pill / Panel (`Aries.CommandSurface`):** `456×424` fixed canvas, `STYLE=0x94000000` (`WS_POPUP`), `EX=0x08080088`, `AFF=17` (`WDA_EXCLUDEFROMCAPTURE`).
  - **Click-through:** `WindowFromPoint` returns `Aries.CommandSurface` on the Orb (`on_orb=True`) and passes straight through on empty canvas pixels (`empty_passes_through=True`).
  - **Hover-glow only:** hovering the Orb center `(1851, 105)` for `500 ms` did **NOT** open the Pill (`1_HOVER_OPENED_PILL=False`).
  - **Click Orb → Pill:** smoothly morphed to `420×52` capsule (`2_CLICK_OPENED_PILL=True`) with keyboard focus (`FOCUSED=True`) and blinking caret.
  - **Expand inward:** Orb at `(1827, 81)` anchored right side and expanded **leftward** (`win_x=1437`) so nothing left the screen.
  - **Pill instant commands:** `"open Notepad"` (`0 -> 1` Notepad, `action_log`: `open`/`dispatched`/`ask`), `"scroll down"` (`scroll`/`dispatched`), `"minimize this"` (`NOTEPAD_MINIMIZED=True`).
  - **`Ctrl+Alt+Space`:** opened Pill focused (`4_HOTKEY_FOCUSED=True`).
  - **Panel:** Expand button opened `420×320` Panel (`6_PANEL_OPENED=True`) showing the exact live recents (`05:08 · 0 calls · instant`), `Dark` pill, and `Ask mode (safe)` (never `Switch to Full`).
  - **`Ctrl+Alt+S`:** logged `stop` / `stopped` with Aries alive (`8_CTRL_ALT_S_ALIVE=True`).
  - **Drag persistence:** dragging `(-100, +60)` saved `orb_x=1727, orb_y=141` (exact delta from `(1827, 81)`) in `ui_state.json`.
- **Click-through Aries cursor window (`Aries.Cursor`):** spawned hidden (`VIS=False`, `EX=0x080800A8`, `AFF=17`) sleeping at 0% CPU when idle.
- **Gemini Live CLI (`gemini-live-1`, Ask mode, `pause_on_user_input = false`):**
  - `aries.exe doctor`: all 6 checks `[ok]`, including `legacy DeskDive HUD removed` and `wss://generativelanguage.googleapis.com connected`.
  - `aries.exe run --text-only --dev --prompt "Open Notepad and write Aries Test in it."`: launched `Notepad` (`PID 10376`, **`*Untitled - Notepad`**), typed **`"Aries Test"`**, replied `"I've opened Notepad and typed Aries Test inside it for you."`, reached `event=finished` → `Ready` (`10,588` text in, `126` out, `micro_usd: 9116`).

### Real Issues / Polish Found (honest list)
1. **CLI `hosted_screenshots_allowed()` ignores saved `ui_state.json`:** even with `"hosted_screenshot_consent": true`, `aries.exe run` logged `hosted_screenshot_omitted_no_consent` (`image_input_tokens: 0`). Fix: load `ui_state.json` in `hosted_screenshots_allowed()` before checking the atomic flag.
2. **Pill model label shows `"Google Gemini..."` instead of `"gemini-live-1"`:** `src/ui/app.rs` passes provider display name instead of concise model ID.
3. **Panel `Dark` button text slightly left-aligned** (`tb_x + 13px` in `surface_win32.rs`).
4. **Multi-step Gemini Live loop not yet wired into the floating Pill:** Pill runs instant offline commands (`0 calls`); full Gemini Live loops run via `aries.exe run`.
5. **Settings `"Pause when I use mouse or keyboard"` toggle** saves `ui_state.json` (`pause_on_user_input`), not yet synced into live `ControlConfig` / executor.
6. **Needs human test (not automated):** eyeballing the live translucent Orb/Pill/Panel & `Aries.Cursor` over your wallpaper (`WDA_EXCLUDEFROMCAPTURE` hides them from BitBlt), `Enable Full…` and `Allow once` physical-input checks, `Models` key Save/Remove/Test, `Memory` JSON CRUD, `Activity` filter clicks, `Settings → Run setup wizard`, tray right-click menu (`Open Aries` / `Quit`), `150%` Windows scaling, and repeat UI-memory call after moving a window.

## Feature Status Matrix

| # | Feature | Where in UI / CLI | Code Location | Status |
|---|---|---|---|---|
| 1 | Resting Orb (`48×48`, transparent stacked-depth logo, light glass rim, hover glow only) | Floating desktop surface | `src/ui/surface_win32.rs` | **Works (seen)** |
| 2 | Pill (`420×52`, click-to-expand, Collapse/Esc back, drag anywhere, expand inward) | Floating desktop surface | `src/ui/surface_win32.rs` | **Works (seen)** *(polish: show `gemini-live-1` instead of `Google Gemini...`)* |
| 3 | Pill `Ctrl+Alt+Space` global hotkey + focus + caret | Global hotkey → Pill | `src/ui/app.rs`, `src/ui/surface_win32.rs` | **Works (seen)** |
| 4 | Pill `"open Notepad"`, `"scroll down"`, `"minimize this"` | Pill text submit | `src/ui/executor.rs` | **Works (seen)** |
| 5 | Pill multi-step AI commands (Gemini Live) | Pill text submit | `src/ui/executor.rs` | **Broken** (not wired — use `aries run`) |
| 6 | Panel (`420×320`, real recents, `0 calls`, Light/Dark, `Ask mode (safe)`) | Pill Expand button | `src/ui/surface_win32.rs` | **Works (seen)** *(polish: center `Dark` label)* |
| 7 | Orb/Pill drag position persistence | Surface → `ui_state.json` | `src/ui/surface_win32.rs` | **Works (seen)** (`(1827,81) -> (1727,141)`) |
| 8 | Click-through Aries tilted cursor window (`Aries.Cursor`, `AFF=17`) | Desktop overlay | `src/ui/cursor_win32.rs`, `src/overlay/aries_cursor.rs` | **Works (seen)** (window flags & exclusion) / **Needs my test** (visual glide during model clicks) |
| 9 | Global Stop hotkey (`Ctrl+Alt+S`) & Stop button | Pill / Tray / global | `src/ui/app.rs`, `src/control/owner/intervention.rs` | **Works (seen)** |
| 10 | `"Pause when I use mouse or keyboard"` toggle | Settings tab | `ui/main_window.slint`, `src/ui/state.rs`, `src/config/mod.rs` | **Works (seen)** (UI & config) / **Broken** (UI pref not synced to live `ControlConfig`) |
| 11 | Permission gate & `aries mode full` CLI refusal | Core / CLI | `src/control/permission.rs`, `src/main.rs` | **Works (seen)** (`phase4_permissions_suite` 12/12) |
| 12 | Physical-input attestation (`Allow once` / `Enable Full`) | Hooks + Confirm + Settings | `src/control/physical_gate.rs` | **Needs my test** (human physical click) |
| 13 | Confirmation prompt (Ask mode) + password refusal | Popup dialog | `ui/confirm_prompt.slint`, `src/ui/confirm.rs` | **Needs my test** |
| 14 | System tray (no `Switch to Full`) | Notification area | `src/tray/win32.rs` | **Needs my test** (live menu click) |
| 15 | Main Window (`Home`, `Models`, `Memory`, `Activity`, `Settings`, slate-glass theme) | Desktop window | `ui/main_window.slint`, `src/ui/main_vm.rs` | **Works (seen)** (`Home` & `Settings` screenshots verified; resize & close-to-tray verified) |
| 16 | Models (`config/models.toml`, `gemini_live` / `gemini-live-1`, Credential Manager) | Models tab | `src/ui/keys_vm.rs` | **Needs my test** (live key entry/Test) |
| 17 | Memory CRUD & read-only `memory/*.md` notes | Memory tab | `src/ui/memory_vm.rs` | **Needs my test** (live JSON CRUD) |
| 18 | Activity filters (`All`/`Allowed`/`Blocked`/`0 calls`) | Activity tab | `src/ui/main_vm.rs` | **Needs my test** (live filter click) |
| 19 | First-run Setup wizard | Startup / Settings | `ui/setup_wizard.slint`, `src/ui/setup.rs` | **Needs my test** |
| 20 | Hosted screenshot consent enforcement in model routing | Model routing | `src/models/exchange/{bounded,interactive}.rs` | **Broken** (CLI `aries run` doesn't reload `ui_state.json`, so omits screenshots even when `true`) |
| 21 | Gemini Live (`gemini-live-1` over `BidiGenerateContent` `v1beta` WS) | `aries.exe run` | `src/models/brain/gemini_live.rs`, `config/models.toml` | **Works (seen)** (opened Notepad & typed `Aries Test` -> `finished`) |
| 22 | Legacy DeskDive HUD removed / Freefall conflict audit | Build / `doctor` | `src/overlay/mod.rs`, `src/main.rs` | **Works (seen)** |
| 23 | `Reduce motion` (`SPI_GETCLIENTAREAANIMATION`) & High contrast | Theme / surface | `ui/theme.slint`, `src/ui/surface_win32.rs` | **Needs my test** |
| 24 | Repeat UI-memory action after moving window (`0 calls`) | Core / CLI | `src/memory/` | **Needs my test** |
| 25 | Voice / mic button | Phase 7 (excluded) | `assets/ui/icons/mic*.svg` | **Not built / hidden** |

## Verification Summary (`aad6525`)
- `cargo test --lib -- ui:: overlay::aries_cursor` → **33 passed**
- `cargo test --test phase4_permissions_suite` → **12 passed**
- `cargo clippy --all-targets -- -D warnings` → **No issues found**
- `cargo build --release` → **0 errors, 0 warnings** (`6m 56s`)
- Live dumps inspected: `surface_orb.png`, `surface_pill.png`, `surface_panel.png` (scratch dir).
