# Aries Fix Plan Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver the complete Aries fix pass across 6 sequential phases (Baseline & Measure → Speed → Own Cursor → Chat Bubbles & Permission → Orb Mic & Voice → Context & Smarts) so Aries responds fast, acts without hijacking the user's mouse, communicates through compact bubbles with a 2-second cancelable wait for send/upload/attach/share, maintains one persistent voice/text session, and understands follow-ups.

**Architecture:** Preserve Aries's existing Rust workspace (`aries` binary/lib), Win32 layered overlay windows (`surface_win32.rs`, `cursor_win32.rs`), Slint main window (`ui/main_window.slint`), warm `--aries-uia-worker` helper (`desktop/semantic/uia.rs`), and stdout/stdin bridge (`overlay/bridge.rs`). Keep one long-lived runner process alive across typed and voice turns, drive safety strictly through `control/permission.rs` and `control/gate.rs`, and replace the 520 px confirm modal with a cursor-anchored bubble layer and target-ring timer.

**Tech Stack:** Rust (stable, Windows 11), `windows` crate (Win32 + UI Automation), `slint` 1.19.1 (`renderer-software`), `tiny-skia`, `resvg`, `cosmic-text`, `tokio`, `serde_json`, Gemini Live (`gemini-live-1`).

**Spec:** User request `"Aries fix plan"` (2026-12-28), [docs/FIX_PLAN.md](file:///c:/Users/Lenovo/Desktop/aries/docs/FIX_PLAN.md), [docs/REDESIGN_SPEC.md](file:///c:/Users/Lenovo/Desktop/aries/docs/REDESIGN_SPEC.md), [docs/SEPARATE_CURSOR_PLAN.md](file:///c:/Users/Lenovo/Desktop/aries/docs/SEPARATE_CURSOR_PLAN.md).

## Global Constraints

- One phase per conversation or clean phase boundary; keep `logs/` and `CLAUDE.md` out of git commits. Never commit `reference/`.
- Reuse Cargo build cache in PowerShell: `$env:CARGO_TARGET_DIR = 'D:\Lenovo\Documents\aries-clean-release-build\target'`; check disk space before large builds.
- Use `cargo check -j 2` and targeted `cargo test --lib <filter> -j 2` / `cargo test --test <suite> -j 2` while working. Do **not** wrap `cargo test --test control_suite --no-fail-fast -- --test-threads=8` with `rtk`.
- Build with `--release` only for benchmarks and end-of-phase verification.
- Tell the user and wait before any live test moves the mouse or types on their real desktop. Never ask the user to paste an API key into chat.
- Hard blocks stay in every mode (Ask and Full); Aries cannot click its own Yes button (`is_own_process_id` / `is_own_point`).
- Update `prompts/phase-7.md` so the rule matches the approved decision: Delete, pay, password, install, shell, and system settings require an explicit Yes click; send, upload, attach, and share use the 2-second cancelable ring wait.
- Never report a stub, mock, or untested path as working.
- Note on skipped problem #6: The user's original list skips #6. `docs/FIX_PLAN.md` item #6 is **repeated actions after `applied_unverified`** (e.g. `open_url https://x.com` run 3 times in ~65 s). This plan covers it explicitly in Phase 5 (`no_blind_repeat_after_unverified`).

## Review Focus

- **UI-thread lock / hang:** Clicking Allow or receiving `ConfirmRequest` while `active_confirm` mutex is held must never block the Slint event loop or trigger `AppHangB1`. Covered in Phase 0 Task 3 (`ui_heartbeat_logs_stall_over_2s`).
- **Own-window click-through vs `policy_denied`:** `Aries.Cursor` (`WS_EX_TRANSPARENT`) must never be returned by `WindowFromPoint` inside `is_own_point`, and when `MainWindow` is foreground at dispatch, Aries must restore the last non-Aries window before capturing instead of failing silently. Covered in Phase 2 Task 1 (`cursor_overlay_excluded_from_own_point_check`).
- **Enter in chat vs address bar:** Plain `Enter` in WhatsApp/Slack/Discord/Teams/chat input must trigger the 2-second wait; `Enter` in a verified browser address bar or OS search box must execute immediately without a prompt. Covered in Phase 3 Task 3 (`enter_in_chat_waits_2s_enter_in_search_runs_now`).
- **Target mutation during 2-second wait:** If the button text, bounds, or foreground HWND changes during the 2-second ring wait, Aries must abort the click and report `"Target changed"` instead of clicking blindly. Covered in Phase 3 Task 4 (`wait_ring_aborts_if_target_changes`).
- **Word-limit truncation & empty target name:** Bubble text exceeding 5 words must be truncated/shortened in Rust before display, and unnamed/icon buttons must fall back to UIA `HelpText` / `LegacyIAccessibleName` / `AutomationId` before falling back to an Ask prompt. Covered in Phase 3 Task 1 (`bubble_enforces_five_word_cap`) and Task 2 (`unnamed_button_label_improves_from_uia_metadata`).

---

## File Structure

| Phase | Files created / modified | Responsibility |
| --- | --- | --- |
| 0 | `src/telemetry/step_timing.rs` (new), `src/ui/heartbeat.rs` (new), `src/ui/app.rs`, `src/control/owner.rs`, `docs/BASELINE_2026-12-28.md` (new) | Step-by-step latency log, 2 s UI-loop hang watchdog, baseline suite & 5-task recording |
| 1 | `src/control/instant.rs`, `src/control/owner/admission.rs`, `src/desktop/semantic/cache.rs` (new), `src/control/execution.rs`, `src/ui/cursor_win32.rs`, `src/overlay/hud_snapshot.rs` | Instant fast-path, skip decider when gate allows, per-window UIA cache, batching, event-based verify, 150 ms parallel glide |
| 2 | `src/desktop/semantic/uia.rs`, `src/desktop/driver.rs`, `src/desktop/win32.rs`, `src/desktop/win32/focus.rs`, `src/control/owner/feedback.rs`, `src/ui/cursor_win32.rs`, `src/overlay/aries_cursor.rs`, `src/overlay/bridge.rs` | Default background UIA click/scroll/value, `"Need mouse?"` fallback & restore, persistent cursor + `"A"` tag + pointer proximity fade, headless cursor check |
| 3 | `src/ui/bubbles.rs` (new), `src/ui/bubble_win32.rs` (new), `src/ui/action_timer.rs`, `src/control/permission.rs`, `src/control/gate.rs`, `prompts/phase-7.md`, `src/ui/app.rs` | WhatsApp-style bubbles (2–5 words enforced in code), smart placement, Yes/No bubble for high-risk ops, 2 s target ring for send/upload/attach/share + plain Enter in chat, improved UIA button naming |
| 4 | `src/ui/surface_win32.rs`, `ui/command_bar.slint`, `src/ui/state.rs`, `src/ui/app.rs`, `src/models/brain/gemini_live.rs` | Unified mic state (`off`/`listening`/`thinking`/`asking`/`done`), mic button on orb & pill (`Ctrl+Alt+M`), single long-lived voice session, mid-task barge-in pause+correct, endpoint tuning |
| 5 | `src/memory/session_journal.rs` (new), `src/control/owner/dialogue/turn.rs`, `src/models/exchange/interactive.rs`, `src/ui/app.rs`, `config/models.toml` | Working memory per session, screen summary every turn, pronoun resolution, plan/act/check/replan & no blind repeat after `applied_unverified`, shared voice/text history, strong-planner/fast-turn routing |

---

## Phase 0: Baseline and Measure

### Task 1: Review and commit current uncommitted work (excluding `logs/` and `CLAUDE.md`)

**Files:**
- Modify: git staging index only (exclude `logs/`, `CLAUDE.md`, `opencode.jsonc`, `.agents/`, `reference/`)

- [ ] **Step 1: Inspect uncommitted diff summary**

Run: `git status --short; git diff --stat`
Expected: List of modified Rust/Slint files plus untracked `logs/`, `CLAUDE.md`, docs.

- [ ] **Step 2: Run clippy on current checkout to confirm commit baseline state**

Run: `$env:CARGO_TARGET_DIR = 'D:\Lenovo\Documents\aries-clean-release-build\target'; cargo clippy --all-targets -j 2 -- -D warnings`
Expected: Report any errors or warnings; fix any compilation/clippy issue blocking the baseline commit (note if `control/permission.rs` or other WIP files fail).

- [ ] **Step 3: Stage reviewed source/doc changes without `logs/` or `CLAUDE.md` and commit**

Run: `git add -A -- ':!logs/' ':!CLAUDE.md' ':!reference/' ':!opencode.jsonc' ':!.agents/'; git status --short; git commit -m "chore: snapshot phase 7 voice and background click wip"`
Expected: Commit succeeds; `git status --short` shows `logs/` and `CLAUDE.md` still untracked.

### Task 2: Rerun full test suites one at a time and log results

**Files:**
- Create: `docs/BASELINE_2026-12-28.md`

- [ ] **Step 1: Run `cargo test --lib -j 2` and record pass/fail/ignored counts**

Run: `$env:CARGO_TARGET_DIR = 'D:\Lenovo\Documents\aries-clean-release-build\target'; cargo test --lib --no-fail-fast -j 2`
Expected: Record exact pass/fail/ignored count and exit code.

- [ ] **Step 2: Run `control_suite` directly without `rtk`**

Run: `$env:CARGO_TARGET_DIR = 'D:\Lenovo\Documents\aries-clean-release-build\target'; cargo test --test control_suite --no-fail-fast -- --test-threads=8`
Expected: Record exact pass/fail count and exit code.

- [ ] **Step 3: Run remaining key integration suites one at a time**

Run each sequentially: `phase4_permissions_suite`, `models_brain_suite`, `authority_suite`, `mcp_suite`, `phase2_command_path`, `phase3_providers_suite`, `safety_v04_suite`.
Expected: Record every pass/fail/timeout accurately in `docs/BASELINE_2026-12-28.md`.

### Task 3: Add per-step timing logger and 2-second UI-loop hang watchdog

**Files:**
- Create: `src/telemetry/step_timing.rs`
- Create: `src/ui/heartbeat.rs`
- Modify: `src/telemetry/mod.rs`
- Modify: `src/ui/mod.rs`
- Modify: `src/ui/app.rs`
- Modify: `src/control/owner.rs`

**Interfaces:**
- Produces:
  - `telemetry::step_timing::StepTimer` with `mark(&mut self, stage: StepStage)` and `flush_jsonl(&self, path: &Path)` where `StepStage` has variants: `SpeechEnd`, `ModelReply`, `ScreenRead`, `Decider`, `Permission`, `Action`, `Verify`.
  - `ui::heartbeat::UiHeartbeat::start(stall_threshold: Duration, log_path: PathBuf) -> UiHeartbeat` with `beat(&self, label: &'static str)` and `set_waiting(&self, what: &str)`.

- [ ] **Step 1: Write failing unit tests for `StepTimer` and `UiHeartbeat`**

In `src/telemetry/step_timing.rs`:
```rust
#[test]
fn step_timer_records_all_seven_stages_in_ms() {
    let mut t = StepTimer::start("turn-1");
    t.mark(StepStage::SpeechEnd);
    t.mark(StepStage::ModelReply);
    t.mark(StepStage::ScreenRead);
    t.mark(StepStage::Decider);
    t.mark(StepStage::Permission);
    t.mark(StepStage::Action);
    t.mark(StepStage::Verify);
    let rec = t.to_record();
    assert_eq!(rec.stages.len(), 7);
}
```
In `src/ui/heartbeat.rs`:
```rust
#[test]
fn ui_heartbeat_logs_stall_over_2s() {
    // Use 40 ms threshold in unit test to verify stall logging deterministically.
    let tmp = std::env::temp_dir().join("aries_hb_test.log");
    let _ = std::fs::remove_file(&tmp);
    let hb = UiHeartbeat::start(Duration::from_millis(40), tmp.clone());
    hb.beat("active_confirm_lock");
    std::thread::sleep(Duration::from_millis(120));
    drop(hb);
    let text = std::fs::read_to_string(&tmp).unwrap();
    assert!(text.contains("active_confirm_lock"));
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib -- telemetry::step_timing ui::heartbeat -j 2`
Expected: FAIL (modules not defined).

- [ ] **Step 3: Implement `StepTimer` and `UiHeartbeat`, wire `beat()` in `src/ui/app.rs` around Slint callbacks and lock acquisition**

Write JSONL timing lines to `%LOCALAPPDATA%\Aries\telemetry\step_timing-YYYY-MM-DD.jsonl`. On the UI thread, call `heartbeat.beat("...")` on every Slint timer tick and callback entry, and audit `active_confirm` lock scope around `invoke_begin_allow_timer` in `src/ui/app.rs` (drop mutex before calling into Slint).

- [ ] **Step 4: Run tests and clippy**

Run: `cargo test --lib -- telemetry::step_timing ui::heartbeat -j 2 && cargo clippy -p aries --lib -j 2 -- -D warnings`
Expected: PASS, 0 warnings.

- [ ] **Step 5: Record 5 live baseline tasks (with user approval before touching real desktop)**

Tasks to run and log in `docs/BASELINE_2026-12-28.md`:
1. Open an app (Notepad)
2. Search the web
3. Type a note in Notepad
4. Send a WhatsApp message to a test chat
5. Find a file in Explorer

Record per task: success/fail, total ms, per-stage ms (`SpeechEnd`..`Verify`), real pointer moved (yes/no), any freeze/hang line from `UiHeartbeat`.

- [ ] **Step 6: Commit Phase 0**

Run: `git add docs/BASELINE_2026-12-28.md src/telemetry/ src/ui/heartbeat.rs src/ui/mod.rs src/ui/app.rs src/control/owner.rs && git commit -m "chore(phase0): add step timing, UI heartbeat, and baseline report"`

---

## Phase 1: Speed (Problem 1)

**Proposed targets (adjust after Phase 0 numbers):** first bubble `< 500 ms`, simple command `< 1500 ms`, each extra step `< 2000 ms`.

### Task 1: Expand `instant/` fast-path (open, scroll, type, switch) with zero model calls

**Files:**
- Modify: `src/control/instant.rs`
- Test: `src/control/instant.rs` (`#[cfg(test)]`)

**Interfaces:**
- Produces: `control::instant::parse_aries(input: &str) -> Option<InstantCommand>` supporting `Open`, `Scroll`, `Type`, and `Switch` (`switch to <app>`, `go to <app>`, `focus <app>`).

- [ ] **Step 1: Write failing tests for simple commands**

Assert `"open notepad"`, `"scroll down"`, `"scroll up"`, `"type hello world"`, `"switch to chrome"`, `"focus explorer"` all return `Some(...)` with zero model calls.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --lib -- control::instant -j 2`
Expected: FAIL on missing `Switch` / `Type` variants or phrasing.

- [ ] **Step 3: Implement missing `Switch` / phrasing parsers in `src/control/instant.rs`**

Keep parsing strictly local, linear-time, and routed through `evaluate_permission_gate`.

- [ ] **Step 4: Run tests**

Run: `cargo test --lib -- control::instant -j 2`
Expected: PASS.

- [ ] **Step 5: Commit**

Run: `git add src/control/instant.rs && git commit -m "feat(phase1): expand zero-model instant command coverage"`

### Task 2: Skip decider when permission gate already allows; add per-window UIA element cache

**Files:**
- Modify: `src/control/owner/admission.rs`
- Create: `src/desktop/semantic/cache.rs`
- Modify: `src/desktop/semantic/mod.rs` (or `src/desktop/mod.rs`)
- Modify: `src/control/execution.rs`

**Interfaces:**
- Produces: `ElementCache::get_or_refresh(hwnd: isize, version: u64, fetch: impl FnOnce() -> Vec<UiElement>) -> &[UiElement]` and `ElementCache::invalidate(hwnd: isize)`.

- [ ] **Step 1: Write failing tests**

- In `src/desktop/semantic/cache.rs`: assert calling `get_or_refresh` twice with the same `(hwnd, version)` invokes `fetch` once; changing `version` or `hwnd` invokes `fetch` only for the changed window.
- In `src/control/owner/admission.rs`: assert `GateDecision::Allow` increments `decider_calls_saved` and does not invoke the decider model.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib -- desktop::semantic::cache control::owner::admission -j 2`
Expected: FAIL.

- [ ] **Step 3: Implement `ElementCache` and admission short-circuit**

Invalidate cache entry on focus change, UIA structure-changed event, or after any mutating action on that HWND.

- [ ] **Step 4: Run tests**

Run: `cargo test --lib -- desktop::semantic::cache control::owner::admission -j 2`
Expected: PASS.

- [ ] **Step 5: Commit**

Run: `git add src/desktop/semantic/cache.rs src/control/owner/admission.rs src/control/execution.rs && git commit -m "perf(phase1): cache UIA elements per window and skip redundant decider calls"`

### Task 3: Batch obvious steps, event-based verify, and cap cursor glide at 150 ms in parallel

**Files:**
- Modify: `src/models/exchange/interactive.rs`
- Modify: `src/control/execution.rs`
- Modify: `src/overlay/hud_snapshot.rs`
- Modify: `src/ui/cursor_win32.rs`

- [ ] **Step 1: Write failing tests**

- Assert `hud_snapshot::cursor_glide_ms()` clamps any configured glide duration to `<= 150 ms`.
- Assert event-based `verify_by_event` returns immediately when a UIA/window event matches within timeout rather than sleeping the full fixed wait.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib -- overlay::hud_snapshot control::execution -j 2`
Expected: FAIL.

- [ ] **Step 3: Implement**

- Clamp glide duration in `set_cursor_glide_ms` to `0..=150`.
- Trigger cursor glide asynchronously alongside action preparation instead of blocking dispatch before the click/type starts.
- Add concise batching instruction in `src/models/exchange/interactive.rs` for consecutive safe steps (e.g. launch + type, click field + type).
- Replace fixed post-action sleep in `src/control/execution.rs` with bounded UI event wait (falling back to short poll only when events unavailable).

- [ ] **Step 4: Run tests and clippy**

Run: `cargo test --lib -- overlay::hud_snapshot control::execution ui::cursor_win32 -j 2 && cargo clippy --all-targets -j 2 -- -D warnings`
Expected: PASS, 0 errors.

- [ ] **Step 5: Commit**

Run: `git add src/models/exchange/interactive.rs src/control/execution.rs src/overlay/hud_snapshot.rs src/ui/cursor_win32.rs && git commit -m "perf(phase1): cap cursor glide at 150ms, run parallel, and verify by events"`

---

## Phase 2: Own Cursor (Problems 3 and 4)

### Task 1: Fix `WindowFromPoint` own-cursor exclusion and foreground restore

**Files:**
- Modify: `src/desktop/win32/focus.rs`
- Modify: `src/control/work.rs`
- Modify: `src/ui/cursor_win32.rs`

- [ ] **Step 1: Write failing regression tests**

- `cursor_overlay_excluded_from_own_point_check`: confirm `is_own_point` ignores `WS_EX_TRANSPARENT` click-through overlay windows (`Aries.Cursor`).
- `foreground_aries_restores_last_external_window_with_plain_reason`: when `MainWindow` is foreground at dispatch, return a clear `"Aries window was in front"` reason if restore fails, and never click/type into Aries.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib -- desktop::win32::focus -j 2`
Expected: FAIL.

- [ ] **Step 3: Implement**

Check `WS_EX_TRANSPARENT` / cursor window class in `is_own_point` (keeping `MainWindow`, `ConfirmPromptWindow`, and `Surface` strictly blocked). In `control/work.rs` / `ui/app.rs`, hide/restore focus to the last non-Aries HWND before capture/dispatch.

- [ ] **Step 4: Run tests**

Run: `cargo test --lib -- desktop::win32::focus control::work -j 2`
Expected: PASS.

- [ ] **Step 5: Commit**

Run: `git add src/desktop/win32/focus.rs src/control/work.rs src/ui/cursor_win32.rs && git commit -m "fix(phase2): exclude click-through cursor from own-point guard and restore focus"`

### Task 2: Default background UIA Click, Scroll (`ScrollPattern`), and Text (`ValuePattern`)

**Files:**
- Modify: `src/desktop/semantic/uia.rs`
- Modify: `src/desktop/driver.rs`
- Modify: `src/desktop/win32.rs`

**Interfaces:**
- Produces:
  - `WarmUiaClient::invoke_at(&self, x: i32, y: i32, process_id: u32) -> InvokeOutcome` (enabled by default; opt-out via `ARIES_BACKGROUND_CLICK=0`)
  - `WarmUiaClient::scroll_at(&self, x: i32, y: i32, process_id: u32, delta_y: i32) -> InvokeOutcome`
  - `WarmUiaClient::set_value_at(&self, x: i32, y: i32, process_id: u32, text: &str) -> InvokeOutcome` (strictly refuses password fields)

- [ ] **Step 1: Write failing unit tests for pattern fallback & password refusal**

Assert:
- `set_value_at` refuses `UIA_IsPasswordPropertyId == true` without touching the control.
- Default config enables background click without needing `ARIES_BACKGROUND_CLICK=1`.
- `InvokeOutcome::Unknown` returns an error and never retries a second click.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib -- desktop:: -j 2`
Expected: FAIL.

- [ ] **Step 3: Implement `scroll_at` (`IUIAutomationScrollPattern`) and `set_value_at` (`IUIAutomationValuePattern`) in `src/desktop/semantic/uia.rs`, flip default in `src/desktop/win32.rs`**

Only allow same-process elements unless explicitly approved by fallback. When an app returns `NotSupported` (expected for Calculator UWP), emit a `"Need mouse?"` prompt event instead of silently stealing the real pointer. After user Yes, save cursor pos, hide Aries cursor, perform real action, restore cursor pos, and show Aries cursor again.

- [ ] **Step 4: Run tests**

Run: `cargo test --lib -- desktop:: -j 2`
Expected: PASS.

- [ ] **Step 5: Commit**

Run: `git add src/desktop/semantic/uia.rs src/desktop/driver.rs src/desktop/win32.rs && git commit -m "feat(phase2): enable UIA background click/scroll/value by default with Need mouse fallback"`

### Task 3: Always-visible Aries cursor with distinct color, `"A"` tag, proximity fade, and headless bridge check

**Files:**
- Modify: `src/control/owner/feedback.rs`
- Modify: `src/overlay/bridge.rs`
- Modify: `src/overlay/aries_cursor.rs`
- Modify: `src/ui/cursor_win32.rs`

- [ ] **Step 1: Write failing tests**

- Assert `feedback.rs` emits cursor coordinates for `Text`, `Key`, `Scroll`, `LaunchApp`, and `OpenUrl` (not just `Click`).
- Assert `proximity_alpha(aries_pos, real_pos)` fades below `1.0` when distance `< 48 px` and returns `0.0` when `borrowing_real_mouse == true`.
- Assert `aries run --headless` with `ARIES_UI_BRIDGE=1` forwards cursor events over `BridgeOverlay` (and spawns `CursorOnlyOverlay` when run standalone).

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib -- control::owner::feedback overlay::aries_cursor overlay::bridge -j 2`
Expected: FAIL.

- [ ] **Step 3: Implement**

- Render distinct accent color + `"A"` badge tag in `src/overlay/aries_cursor.rs`.
- Compute pointer distance in `src/ui/cursor_win32.rs` using `GetCursorPos` to fade near the user's real pointer and hide while borrowing it.
- Keep cursor visible for the entire task duration across typing, hotkeys, and app launches.

- [ ] **Step 4: Run tests and clippy**

Run: `cargo test --lib -- control::owner::feedback overlay::aries_cursor overlay::bridge ui::cursor_win32 -j 2 && cargo clippy --all-targets -j 2 -- -D warnings`
Expected: PASS, 0 errors.

- [ ] **Step 5: Commit & live test in 5 apps (with user confirmation)**

Run: `git add src/control/owner/feedback.rs src/overlay/bridge.rs src/overlay/aries_cursor.rs src/ui/cursor_win32.rs && git commit -m "feat(phase2): persistent A-tagged cursor with proximity fade and headless bridge"`
Live matrix to verify with user: **Notepad, File Explorer, Chrome, WhatsApp, Calculator** (Calculator expected to trigger `"Need mouse?"` fallback).

---

## Phase 3: Chat Bubbles and Permission (Problems 5 and 9)

### Task 1: Bubble formatter (enforced 2–5 word cap) and smart placement

**Files:**
- Create: `src/ui/bubbles.rs`
- Modify: `src/ui/mod.rs`

**Interfaces:**
- Produces:
  - `pub enum BubbleSide { UserRight, AriesLeft }`
  - `pub struct Bubble { pub side: BubbleSide, pub text: String, pub kind: BubbleKind }` where `BubbleKind` is `Info | AskYesNo | WaitCountdown`
  - `pub fn clamp_bubble_words(text: &str) -> String` (guarantees `<= 5` words)
  - `pub fn place_bubble(anchor: (i32, i32), bubble_size: (i32, i32), avoid_rects: &[Rect], work_area: Rect) -> (i32, i32)`

- [ ] **Step 1: Write failing unit tests**

- `bubble_enforces_five_word_cap`: assert `"Opening Google Chrome browser window right now please wait"` clamps to `<= 5` words; `"Done ✓"` and `"Which file?"` stay unchanged.
- `place_bubble_avoids_focus_and_buttons`: assert returned rect never overlaps `avoid_rects` and stays inside `work_area`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib -- ui::bubbles -j 2`
Expected: FAIL.

- [ ] **Step 3: Implement `src/ui/bubbles.rs`**

Auto-fade timer pauses on hover; history stays in `MainWindow` Activity tab.

- [ ] **Step 4: Run tests**

Run: `cargo test --lib -- ui::bubbles -j 2`
Expected: PASS.

- [ ] **Step 5: Commit**

Run: `git add src/ui/bubbles.rs src/ui/mod.rs && git commit -m "feat(phase3): add bubble word-cap formatter and smart placement"`

### Task 2: Improve unnamed button labels from UIA metadata

**Files:**
- Modify: `src/desktop/semantic/uia.rs`
- Modify: `src/control/permission.rs`

- [ ] **Step 1: Write failing test**

`unnamed_button_label_improves_from_uia_metadata`: given empty `Name` with `HelpText = "Close tab"` or `LegacyIAccessibleName = "Search"`, assert the resolved label is `"Close tab"` / `"Search"` rather than falling back to unnamed confirmation.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --lib -- desktop::semantic::uia control::permission -j 2`
Expected: FAIL.

- [ ] **Step 3: Implement fallback label chain**

Order: `Name` → `HelpText` → `LegacyIAccessibleName` → humanised `AutomationId` (still asking if all are empty/icon-only).

- [ ] **Step 4: Run tests**

Run: `cargo test --lib -- desktop::semantic::uia control::permission -j 2`
Expected: PASS.

- [ ] **Step 5: Commit**

Run: `git add src/desktop/semantic/uia.rs src/control/permission.rs && git commit -m "feat(phase3): derive readable names for icon buttons from UIA metadata"`

### Task 3: Split permission rules — Yes/No bubble vs 2-second wait (including upload/attach/share & plain Enter in chat)

**Files:**
- Modify: `src/control/permission.rs`
- Modify: `src/control/gate.rs`
- Modify: `prompts/phase-7.md`

**Interfaces:**
- Produces: `pub enum AskAction { ConfirmYesNo(RiskCategory), WaitTwoSeconds(RiskCategory), Allow }`
  - `ConfirmYesNo`: `Deleting`, `Paying`, `Credentials` (password), `Installing`, `ShellCommand`, `SystemSettings`. No answer = No.
  - `WaitTwoSeconds`: `Sending`, `Uploading`, `Attaching`, `Sharing` (and plain `Enter` in chat apps). No Yes click required.
  - `Allow`: normal clicks, verified search/address bar `Enter`.

- [ ] **Step 1: Write failing unit tests**

- `enter_in_chat_waits_2s_enter_in_search_runs_now`: plain `Enter` in WhatsApp/Teams/Slack/Discord → `WaitTwoSeconds(Sending)`; plain `Enter` in verified browser address bar or OS search box → `Allow`.
- Assert `"Upload file"`, `"Attach"`, `"Share link"` classify as `WaitTwoSeconds`.
- Assert `"Delete"`, `"Pay"`, `"Install"`, `"PowerShell"`, `"System settings"` classify as `ConfirmYesNo`.
- Assert hard blocks remain blocked in both Ask and Full modes.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib -- control::permission control::gate -j 2`
Expected: FAIL.

- [ ] **Step 3: Implement rules in `permission.rs` and `gate.rs`, update `prompts/phase-7.md`**

Update `prompts/phase-7.md` to record that Delete/pay/password/install/shell/settings require Yes, while send/upload/attach/share use the 2-second cancelable wait.

- [ ] **Step 4: Run tests**

Run: `cargo test --lib -- control::permission control::gate -j 2 && cargo test --test phase4_permissions_suite -j 2`
Expected: PASS.

- [ ] **Step 5: Commit**

Run: `git add src/control/permission.rs src/control/gate.rs prompts/phase-7.md && git commit -m "feat(phase3): split Yes/No bubbles from 2s wait for send/upload/attach/share"`

### Task 4: Native layered bubble + 2-second target ring window (replaces 520 px confirm modal)

**Files:**
- Create: `src/ui/bubble_win32.rs`
- Modify: `src/ui/action_timer.rs`
- Modify: `src/ui/app.rs`

- [ ] **Step 1: Write failing unit tests**

- `wait_ring_aborts_if_target_changes`: start `2000 ms` timer with snapshot `(hwnd, rect, label)`; change any field at `1500 ms`; assert timer cancels and does **not** approve click.
- Assert default `action_timer_ms` is `2000` (2 s).
- Assert `Esc`, voice `"stop"`, or Stop click cancels immediately.
- Assert Yes/No bubble timeout defaults to **No** and displays the real target name.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib -- ui::action_timer ui::bubble_win32 -j 2`
Expected: FAIL.

- [ ] **Step 3: Implement `bubble_win32.rs` and wire into `src/ui/app.rs`**

Render WhatsApp-style bubbles (user right, Aries left, 2–5 words, pause fade on hover, `WS_EX_NOACTIVATE` so taking focus never cancels actions). Draw the 2-second radial ring around the target button bounds with `"Sending to <Target>…"` + Stop button. Keep `physical_gate` attestation on Yes clicks so Aries can never click its own Yes button.

- [ ] **Step 4: Run tests and clippy**

Run: `cargo test --lib -- ui::action_timer ui::bubble_win32 ui::bubbles -j 2 && cargo clippy --all-targets -j 2 -- -D warnings`
Expected: PASS, 0 errors.

- [ ] **Step 5: Commit**

Run: `git add src/ui/bubble_win32.rs src/ui/action_timer.rs src/ui/app.rs && git commit -m "feat(phase3): replace 520px confirm modal with bubbles and 2s target ring"`

---

## Phase 4: Orb Mic and Voice (Problems 7 and 8)

### Task 1: Unified mic state & mic button on orb and pill (`Ctrl+Alt+M`)

**Files:**
- Modify: `src/ui/state.rs`
- Modify: `src/ui/surface_win32.rs`
- Modify: `ui/command_bar.slint`
- Modify: `src/ui/app.rs`

**Interfaces:**
- Produces:
  - `pub enum MicState { Off, Listening, Thinking, Asking, Done }` with exact colors: grey (`Off`), blue (`Listening`), violet (`Thinking`), amber (`Asking`), green (`Done`).
  - Shared `Arc<Mutex<MicState>>` (or atomic) driving orb, pill, and `MainWindow`.

- [ ] **Step 1: Write failing unit tests**

Assert every `MicState` maps to its exact color token and that toggling via orb click, pill click, or `Ctrl+Alt+M` updates all three surfaces through one state source.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib -- ui::state ui::surface_win32 -j 2`
Expected: FAIL.

- [ ] **Step 3: Implement mic button on orb/pill and single state binding**

Keep first-enable audio consent check intact.

- [ ] **Step 4: Run tests**

Run: `cargo test --lib -- ui::state ui::surface_win32 -j 2`
Expected: PASS.

- [ ] **Step 5: Commit**

Run: `git add src/ui/state.rs src/ui/surface_win32.rs ui/command_bar.slint src/ui/app.rs && git commit -m "feat(phase4): add unified mic state and button on orb and pill"`

### Task 2: Single long-lived voice session, mid-task barge-in correction, and endpoint tuning

**Files:**
- Modify: `src/ui/app.rs`
- Modify: `src/models/brain/gemini_live.rs`
- Modify: `src/interactive.rs`

- [ ] **Step 1: Write failing tests**

- Assert mic toggle off/on keeps the single runner process alive (stops/resumes audio stream only, does not kill runner PID).
- Assert speech start mid-task pauses current action and forwards the correction to the same session.
- Assert `silenceDurationMs` is configurable from settings/profile (default `600 ms`) for tuning from real recordings.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib -- models::brain::gemini_live ui::app -j 2`
Expected: FAIL.

- [ ] **Step 3: Implement persistent runner & configurable endpoint**

Wire `aries ui` to keep one runner child across both typed and voice commands. Add test coverage / manual test matrix for background noise, speaker echo, Hinglish (if used), and network drop reconnect.

- [ ] **Step 4: Run tests and clippy**

Run: `cargo test --lib -- models::brain::gemini_live -j 2 && cargo test --test models_brain_suite -j 2 && cargo clippy --all-targets -j 2 -- -D warnings`
Expected: PASS, 0 errors.

- [ ] **Step 5: Commit**

Run: `git add src/ui/app.rs src/models/brain/gemini_live.rs src/interactive.rs && git commit -m "feat(phase4): keep one voice session alive with barge-in and tunable endpoint"`

---

## Phase 5: Context and Smarts (Problem 2 + Skipped #6 No-Repeat Guard)

### Task 1: Session working memory, screen summary, and shared voice/text history

**Files:**
- Create: `src/memory/session_journal.rs`
- Modify: `src/memory/mod.rs`
- Modify: `src/control/owner/dialogue/turn.rs`
- Modify: `src/models/exchange/interactive.rs`
- Modify: `src/ui/app.rs`

**Interfaces:**
- Produces: `SessionJournal` holding: `goal`, `plan`, `last_10_actions` (command + outcome), `open_app`, `recent_names`, `recent_files`. Redacts credentials/passwords via `logging::redact`. Cleared on Reset Memory.

- [ ] **Step 1: Write failing unit tests**

- Assert `SessionJournal` caps history at 10 actions, merges voice and typed turns into the same ring, redacts secrets, and never stores passwords.
- Assert `to_prompt_summary(&self)` formats `"it"`, `"that one"`, and `"again"` context (open app, last file/name, last action).

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib -- memory::session_journal -j 2`
Expected: FAIL.

- [ ] **Step 3: Implement `SessionJournal` and inject short screen summary on every model turn**

Persist lasting preferences into existing `UiMemoryStore` (never passwords).

- [ ] **Step 4: Run tests**

Run: `cargo test --lib -- memory::session_journal -j 2`
Expected: PASS.

- [ ] **Step 5: Commit**

Run: `git add src/memory/session_journal.rs src/memory/mod.rs src/control/owner/dialogue/turn.rs src/models/exchange/interactive.rs src/ui/app.rs && git commit -m "feat(phase5): add session working memory and shared voice/text history"`

### Task 2: Plan → act → check → replan, no blind repeat after `applied_unverified`, and tiered model routing

**Files:**
- Modify: `src/control/owner/dialogue/turn.rs`
- Modify: `src/models/exchange/interactive.rs`
- Modify: `config/models.toml`

- [ ] **Step 1: Write failing unit tests**

- `no_blind_repeat_after_unverified`: assert after an action returns `applied_unverified` (e.g. `open_url`), the same action is not blindly repeated without an intervening screen check/replan.
- Assert failed step forces replan/short clarifying question instead of repeating the identical call.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --lib -- control::owner::dialogue -j 2`
Expected: FAIL.

- [ ] **Step 3: Implement outcome feedback, replan guard, and optional planner/fast-turn profiles in `config/models.toml`**

Document benchmark results comparing a stronger planner model vs fast model for simple turns in `docs/BASELINE_2026-12-28.md` (or `BENCHMARKS.md`).

- [ ] **Step 4: Run final end-of-phase checks**

Run sequentially:
1. `$env:CARGO_TARGET_DIR = 'D:\Lenovo\Documents\aries-clean-release-build\target'; cargo clippy --all-targets -j 2 -- -D warnings`
2. `cargo test --test control_suite --no-fail-fast -- --test-threads=8` (without `rtk`)
3. `cargo test --no-fail-fast -j 2`
4. `cargo build --release -j 2`

Expected: All pass with 0 clippy errors and clean release binary. Record exact pass/fail counts and update `PROGRESS.md`.

- [ ] **Step 5: Commit Phase 5**

Run: `git add src/control/owner/dialogue/turn.rs src/models/exchange/interactive.rs config/models.toml PROGRESS.md && git commit -m "feat(phase5): add replan guard, no-repeat check, and tiered model routing"`

---

## Live Verification Gate (after Phase 5)
Re-run the 5 Phase 0 baseline tasks + 5-app cursor matrix (Notepad, Explorer, Chrome, WhatsApp, Calculator) + voice barge-in/echo/noise check. Confirm:
- Hard blocks enforced in Ask & Full modes.
- Aries cannot click its own Yes button.
- User informed before every live test that moves the mouse or types.
