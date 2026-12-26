# Aries — Feature Inventory & Live QA Report

Last updated: **2026-12-26** (commit `9634a75`).
Status legend: **Works (seen)** · **Broken** · **Needs my test** · **Not built / hidden**

> **Note:** Earlier live QA runs tested pre-`9634a75` builds (`target\release\aries.exe` from Phase 5 QA). After `9634a75`, DeskDive's legacy HUD was removed, `gemini-live-1` became the default Live model, `pause_on_user_input` became `false` by default, the Stitch tilted cursor SVG was updated, and 30 new Lucide/`rust-ui/ui` icons were added. Full live re-verification awaits user **"go"** + backup of `%LOCALAPPDATA%\Aries`.

## Root Causes Already Identified (Before Redesign)
1. **Orb ↔ Pill jump & jitter (`src/ui/surface_win32.rs`):**
   - `target_logical_size()` snaps instantly (`0 ms`, no easing) from `58×58` Orb to `620×54` Pill.
   - `desired_position()` **teleports** the Pill to top-center `(center, 88)` instead of stretching outward/inward from the Orb's own position.
   - `present_pixmap()` allocates a fresh `CreateDIBSection` + `CreateCompatibleDC` + `GetDC` on every repaint (including caret blink).
   - `WM_MOUSEMOVE` starts `TIMER_HOVER_EXPAND` (180 ms) instead of hover-glow-only.
   - Pill has no Collapse button and cannot be dragged (only Orb can drag).
2. **Aries cursor not rendered live:**
   - Removing DeskDive's legacy HUD (`src/overlay/win32.rs`) removed the only caller of `composite_aries_cursor`. A standalone click-through `WDA_EXCLUDEFROMCAPTURE` cursor overlay window is needed to show the new tilted cursor (`assets/ui/cursor/aries_cursor.svg`) during actions.
3. **Blind Gemini Live run in CLI:**
   - Every turn logged `hosted_screenshot_omitted_no_consent` because hosted-screenshot consent was off, so `gemini-live-1` received `image_input_tokens: 0` and paused after 3 ineffective actions.
4. **UI multi-step AI tasks:**
   - Instant offline commands (`"open Notepad"`, `"scroll down"`, `"minimize this"`, `"close this"`, `"press ..."`, `"type ..."`) execute via `src/ui/executor.rs`. Natural-language multi-step AI tasks inside the floating Pill currently return `"Model loop not wired in UI yet"` (full Gemini Live loop works via `aries.exe run`).

## Complete User-Facing Feature Inventory

| # | Feature | Where in UI / CLI | Code Location | Status | Notes |
|---|---|---|---|---|---|
| 1 | Resting Orb (`~48 px`, frameless, transparent, always-on-top, excluded from capture) | Floating desktop surface | `src/ui/surface_win32.rs` | **Broken** | Currently `58 px`, opens on 180 ms hover instead of click-only, teleports on expand instead of stretching in place. |
| 2 | Pill (`~420×52 px`, click to expand from Orb, Collapse/Esc back, drag anywhere, expand inward near edge) | Floating desktop surface | `src/ui/surface_win32.rs` | **Broken** | Currently `620×54`, jumps to top-center, no Collapse button, not draggable, no 180–220 ms smooth morph. |
| 3 | Pill `Ctrl+Alt+Space` global hotkey + focus + caret | Global hotkey → Pill | `src/ui/app.rs`, `src/ui/surface_win32.rs` | **Needs my test** | Previously worked live (`~18–22 ms` net); re-test on rebuilt release app. |
| 4 | Pill `"open Notepad"` / instant offline commands | Pill text submit | `src/ui/executor.rs` | **Needs my test** | Previously worked live on older build; unit tests pending/running; re-test after user says "go". |
| 5 | Pill multi-step AI commands (Gemini Live) | Pill text submit | `src/ui/executor.rs` | **Broken** (not wired) | Currently displays `"Model loop not wired in UI yet"` — needs wiring to live `ControlRuntime` / Gemini Live loop. |
| 6 | Pill Panel (recent requests + `0 calls` badge + quick settings + theme toggle + `Switch to Ask`) | Pill Expand button | `src/ui/surface_win32.rs` | **Works (seen)** (pre-redesign) | Shows real `telemetry/` recents; never offers `Switch to Full`. Needs visual polish & hover-glow-only update. |
| 7 | Orb/Pill drag position persistence | Floating desktop surface → `ui_state.json` | `src/ui/surface_win32.rs`, `src/ui/state.rs` | **Needs my test** | Pill dragging not built yet; Orb drag persistence needs manual live check. |
| 8 | Click-through Aries tilted cursor (excluded from screenshots) | Desktop overlay during acting | `src/overlay/aries_cursor.rs`, `assets/ui/cursor/*.svg` | **Broken** (no live window) | Renderer + Stitch tilted SVG updated & unit-tested (2/2); standalone Win32 click-through window not built yet. |
| 9 | Global Stop hotkey (`Ctrl+Alt+S`) & Stop button | Pill / Tray / global | `src/ui/app.rs`, `src/control/owner/intervention.rs` | **Works (seen)** | Stops immediately in Ask & Full; releases all modifiers. |
| 10 | `"Pause when I use mouse or keyboard"` toggle | Settings tab | `src/config/mod.rs`, `src/control/owner/intervention.rs` | **Not built / hidden** (UI switch missing) | Core flag `pause_on_user_input` exists (default `false`); Settings UI toggle not wired yet. |
| 11 | Permission gate (Ask/Full, 7 risky categories, hard blocks, own-window block, download-pipe block) | Core + UI executor | `src/control/permission.rs`, `src/control/owner/admission.rs` | **Works (seen)** | `phase4_permissions_suite` 12/12 passed (with `pause_on_user_input: true` for takeover tests). |
| 12 | `aries mode full` CLI refusal | CLI | `src/main.rs` | **Works (seen)** | Refuses with exit code `2` and points to Settings window. |
| 13 | Physical-input attestation for `Allow once` & `Enable Full` | Hooks + Confirm + Settings | `src/control/physical_gate.rs`, `src/ui/app.rs` | **Needs my test** | Unit-tested; `WH_KEYBOARD_LL`/`WH_MOUSE_LL` live refusal of injected input needs human test. |
| 14 | Confirmation prompt (Ask mode) + password-field strict refusal | Popup dialog | `ui/confirm_prompt.slint`, `src/ui/confirm.rs` | **Needs my test** | Deny focused by default, Esc/30s timeout denies. Needs live Ask-mode `"close this"` test. |
| 15 | System tray (Status, Open Aries, Pause/Resume, Stop, Switch to Ask, Quit — no Switch to Full) | Windows notification area | `src/tray/win32.rs` | **Needs my test** | Menu items unit-tested (`tray_safety_tests`); live right-click & reopen after close need human test. |
| 16 | Main Window shell (resize, close-to-tray, Aries icon, sidebar, `Built with Slint`) | Desktop window | `ui/main_window.slint`, `src/ui/app.rs` | **Works (seen)** (pre-redesign) | `736×519` resize clean; `WM_CLOSE` keeps app alive; raw `ShowWindow` leaves Slint unpainted (use Tray → Open Aries). |
| 17 | Main Window → Home (Status, Active model, Hotkeys, Recent activity, Setup banner) | Home tab | `ui/main_window.slint`, `src/ui/main_vm.rs` | **Works (seen)** | Scrollable, real `telemetry/` rows, updated Lucide icons verified in screenshots. |
| 18 | Main Window → Models (list from `config/models.toml`, `gemini_live` / `gemini-live-1`, masked Credential Manager key Save/Remove/Test, `Use`) | Models tab | `ui/main_window.slint`, `src/ui/keys_vm.rs` | **Needs my test** | `gemini_live` added (`free_tier = true`, `fallback_models = []`); `keys_vm` supports `wss://` → `https://` `/v1beta/models` probe. Live key save/test/Use needs user key. |
| 19 | Main Window → Memory (search, Verified / Needs re-verify / Read-only, inline edit clears verified, confirm-delete, atomic JSON export) | Memory tab | `ui/main_window.slint`, `src/ui/memory_vm.rs` | **Needs my test** | `memory/default.md` displays `Read-only`; JSON CRUD unit-tested; needs live edit/delete/export test. |
| 20 | Main Window → Activity (JSONL reader, skips damaged lines, `All`/`Allowed`/`Blocked`/`0 calls` filters, model call count) | Activity tab | `ui/main_window.slint`, `src/ui/main_vm.rs` | **Needs my test** | Rows verified; live filter button clicks need test. |
| 21 | Main Window → Settings (Theme Light/Dark, Hosted screenshots consent toggle, `Run setup wizard`, Permission mode + one-time Full warning, Hotkeys notice, Data dir, Start with Windows notice) | Settings tab | `ui/main_window.slint`, `src/ui/app.rs` | **Works (seen)** (partial) | Needs `"Pause when I use mouse or keyboard"` toggle added + live Enable Full physical test. |
| 22 | First-run Setup wizard (7 steps: Welcome, Provider, Masked key, Test, Dry run `0 inputs`, Screenshot consent, Hotkeys, Skip/Resume) | Startup / Settings → Run setup wizard | `ui/setup_wizard.slint`, `src/ui/setup.rs` | **Needs my test** | Consent enforced centrally in `exchange/{bounded,interactive}.rs`; needs full step-by-step live run. |
| 23 | Hosted screenshot consent enforcement | Model routing | `src/models/exchange/{bounded,interactive}.rs` | **Works (seen)** | Confirmed live in CLI run: `hosted_screenshot_omitted_no_consent`, `image_input_tokens: 0`. |
| 24 | Gemini Live backend (`gemini-live-1` over `BidiGenerateContent` `v1beta` WS) | `aries.exe run` / Models | `src/models/brain/gemini_live.rs`, `config/models.toml` | **Works (seen)** (WS handshake + CLI launch) | Live WS `setupComplete` verified; CLI opened Notepad (`7001` text tok, `0` img tok without consent). Needs live run *with* screenshot consent enabled. |
| 25 | Legacy DeskDive HUD removed from production | Build / `aries run` / `doctor` / `self-check` | `src/overlay/mod.rs`, `src/main.rs`, `src/doctor.rs`, `src/diagnostics.rs` | **Works (seen)** | `win32.rs` excluded via `#[cfg(test)]`; `doctor` confirms `legacy DeskDive HUD removed`. |
| 26 | Freefall conflict audit | Core parsers & gate | `src/grammar/`, `src/instant/`, `src/control/` | **Works (seen)** | Pure parsers/safety rules only; zero UI, tray, hotkey, or hook conflicts. |
| 27 | `Reduce motion` & High contrast support | Theme tokens | `ui/theme.slint`, `src/ui/surface_win32.rs` | **Needs my test** | Tokens exist in `theme.slint`; native surface must query Windows `SPI_GETCLIENTAREAANIMATION`. |
| 28 | UI memory persistence / 4-tier resolver (repeat request after moving window = `0` calls) | Core + CLI | `src/memory/` | **Needs my test** | Unit-tested in Phase 2/3; needs live window-moved test. |
| 29 | Voice input / mic button | Phase 7 (excluded) | `assets/ui/icons/mic*.svg` (assets only) | **Not built / hidden** | No mic button or recording code in real app until Phase 7. |
| 30 | Optional failover provider picker (local→cloud consent) & hotkey rebinding | Models / Settings | `ui/main_window.slint` | **Not built / hidden** | Noted honestly in Settings; not yet built. |

## Build & Test Baseline (commit `9634a75`)
- `cargo clippy --all-targets -- -D warnings` → **No issues found**
- `cargo test --test phase4_permissions_suite` → **12 passed**
- `cargo test --test control_suite -- continuous_mode_ignores` → **1 passed**
- `cargo test --lib -- overlay::aries_cursor` → **2 passed**
- `cargo test --lib -- ui::` → **31 passed**
- `cargo build --release` → **0 errors, 0 warnings**
- Idle RAM (pre-`9634a75`): **`29.93 MB`** (target `< 80 MB`)
- Renderer: currently **Slint `renderer-software`** (CPU, zero GPU overhead, ~30 MB total RAM). Switching to `renderer-femtovg` (OpenGL) or `renderer-skia` adds ~25–60 MB RAM + GPU context startup; we can keep `renderer-software` + native Win32 `UpdateLayeredWindow` with a **persistent cached DIB** for buttery smooth 180–220 ms Orb↔Pill morphing at minimal RAM (~30–35 MB), OR confirm if you prefer changing Slint's renderer.
