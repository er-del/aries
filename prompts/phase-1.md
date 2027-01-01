# Phase 1 — One Control Plane (Bring Desktop UI Into Guarded Runtime)

**Role & mission:** You are the lead Rust engineer for **Aries** (`C:\Users\Lenovo\Desktop\Aries`), a Windows-first, screen-aware desktop AI agent built around **one guarded control plane** (`Host`/`ControlHandle` → `Owner` → `PolicyGate`/`evaluate_permission_gate`/preflight/`Driver`). Complete **Phase 1 only**: eliminate the UI control-plane bypass and child model-runner spawn, prove the boundary with automated tests, update `PROGRESS.md`, and **stop**.

**Session rule:** One phase per conversation, then stop. Do **not** proceed to Phase 2 without explicit user go-ahead. Do **not** auto-commit (the worktree has pre-existing unrelated dirty, deleted, and untracked files — never revert, overwrite, or commit unrelated work).

---

## 1. Read first

1. `AGENTS.md` (§1 hard rules, §3.2 UI bypass, §4 target architecture, §7 UI–core boundary, §10 Phase 1, §13 clean-room rules).
2. `docs/analysis/comparison.md` (reliability shortlist: single-control-plane priority).
3. `docs/analysis/skydive/README.md`, `docs/analysis/skydive/05-all-in-comparison.md`, `docs/analysis/skydive/04-safety-and-privacy.md`, `docs/analysis/skydive/03-windows-automation-stack.md` (internal analysis only; adopt invariants cleanly, never copy code/names/strings).
4. `docs/analysis/baseline-2026-12-30.md` and `PROGRESS.md` (know existing baseline status and quarantines before changing code).
5. Run `git status --short` and inspect diffs of every file you plan to touch (`src/main.rs`, `src/ui/app.rs`, `src/ui/executor.rs`, `src/ui/surface_win32.rs`, `src/host/*`, `src/control/instant.rs`).

---

## 2. Non-negotiable rules

- **Rust only.** No new Python, JS/TS, C#, Swift, or external runtime services. Justify any new dependency.
- **UI is frozen.** Do **not** edit `ui/*.slint`, visuals, layout, assets, copy, or animations. Only rewire Rust adapters in `src/ui/*.rs` (plus `src/main.rs`, `src/host/*`, and minimal `src/control/*` wiring) while preserving existing visible behavior and outcome wording.
- **One control plane.** Every desktop action (click, type, key, scroll, drag, launch, focus, clipboard-to-desktop action, UIA invoke/set-value), observation, and permission decision must enter through `Host`/`ControlHandle` → `Owner`. No `SendInput`, `SetCursorPos`, `keybd_event`, `mouse_event`, foreign-window `SetForegroundWindow`/`ShowWindow`, app/URL launch, or permission evaluation outside `src/control` and `src/desktop` adapters.
- **No second model runner from the UI.** Delete the `run_model_task_from_pill` path that writes `pill_runtime.toml` and spawns `std::env::current_exe()` with `run --headless --config ...` and provider keys in child env/argv. Submit model tasks in-process through `Host`.
- **Permission gate is the security boundary.** Untrusted wrappers are defense-in-depth only. Preserve/add tests proving injected or UI-origin unsafe actions cannot execute without passing `Owner`, `PolicyGate`, `evaluate_permission_gate`, own-window checks, and preflight.
- **Never weaken safety features.** Preserve Ask/Full mode, sealed Full-mode confirmation (Full never persists across restarts), hard blocks, physical-input attestation/takeover, own-window guard, password-field refusal, privacy shield, `WDA_EXCLUDEFROMCAPTURE`, stale-observation refusal, preflight, hold release, stop hotkeys, and action logging.
- **No real desktop automation in tests.** Use `FakeDesktop` (`src/desktop/fake.rs`) and fixtures only. No real API keys; keep secrets out of logs, files, and chat. Live smoke tests are manual/gated.
- **Clean-room only.** Never copy code, comments, identifiers, prompt text, UI copy, test strings, assets, or docs prose from `reference/` or the analyzed proprietary desktop package. Never mention reference or proprietary product names in product strings, logs, UI copy, errors, or public docs. Follow the forbidden identifier guard in `AGENTS.md` §13.2. Do not touch `reference/`.
- **One change, one concern.** Extend existing Aries types/modules; do not rebuild what exists. Add tests for new non-trivial logic.
- **Cargo build cache rule (PowerShell):**
  - Set `$env:CARGO_TARGET_DIR = 'D:\Lenovo\Documents\aries-clean-release-build\target'` before every Cargo command.
  - Check free space on `D:` first (e.g. `Get-PSDrive D`).
  - Always pass `-j 3` on local builds/tests.
  - Avoid `cargo clean`. Never run concurrent Cargo builds sharing that target dir.
  - **`rtk` exception:** never run `cargo test --test control_suite --no-fail-fast -- --test-threads=8` through `rtk`; use `rtk bypass cargo test --test control_suite -j 3 --no-fail-fast -- --test-threads=8`.

---

## 3. Strategic findings & locked codebase decisions for Phase 1

- **Why Phase 1 touches more than `src/ui/`:** `src/main.rs::Command::Ui` currently returns to `launch_desktop_ui()` before `ControlHandle::start_with_runtime` is created; `src/host/*` and minimal `src/control/*` wiring may be needed so UI actions express everything through `Host`/`LocalHost`.
- **Reuse existing instant parser (locked):** `src/control/instant.rs` already contains `parse_aries(...)` (currently used by `src/control/owner/dialogue/turn.rs` and `src/mcp.rs`). Reuse and wire control-side instant parsing instead of inventing a parallel parser in `src/ui/`.
- **Audit existing physical-input hooks (locked):** `src/ui/app.rs::start_physical_input_hooks` already forwards physical and injected keyboard/mouse events to `src/control/physical_gate.rs`. Verify there is **one** attestation/evidence path (no duplicate authorization or takeover logic) and route the `Esc` stop callback through `Host::stop` rather than a parallel stop/auth path.
- **Fresh-input & no-retarget invariants (clean-room):** Keep `Owner`/`Driver` enforcing fresh observation after physical user input before further input, and refusing target identity/bounds/owner/foreground changes rather than silently retargeting. Keep refusal/review outcomes observable via existing control events (`ResultMsg`, `SessionEvent`, review outcomes).

---

## 4. Tasks & files

| Task | Files | Acceptance criteria |
|---|---|---|
| 1.1 Start control runtime before UI | `src/main.rs`, `src/ui/app.rs`, `src/host/mod.rs`, `src/host/local.rs` (only missing UI-parity methods over `ControlHandle`) | `Command::Ui` builds config/models/desktop/overlay/audio, calls `permission::load_authorized_mode()`, starts `ControlHandle::start_with_runtime(...)`, creates `LocalHost`, and passes host + runtime guard into `launch_desktop_ui` **before** detaching the console. Runtime guard lives for the full UI lifetime without blocking the Slint UI thread; single-instance/tray/hotkey behavior preserved. |
| 1.2 Route UI instant commands through Host/control | `src/ui/executor.rs`, `src/ui/app.rs` call site, `src/control/instant.rs` (`parse_aries`), `src/control/work.rs` / `src/control/owner.rs` (only as needed) | `execute_surface_command_with_style` no longer calls `evaluate_permission_gate` or `dispatch_instant_win32`; it submits through `Host::submit` / control-side `parse_aries`. Gate, preflight, verification, stop, and logging occur in control. Existing style semantics (`dry-run`, `guide`, `background`, `drive`) and outcome wording are preserved; unit tests updated. |
| 1.3 Replace child model runner with in-process Host submission | `src/ui/app.rs` (`run_model_task_from_pill` and bridge wiring), `src/ui/executor.rs` if referenced, `src/models/`/`src/control/` only for missing submit wiring; keep `src/overlay/bridge.rs` only if daemon/IPC still uses it | No `Command::new(current_exe)` spawning `run --headless`; no `pill_runtime.toml` written for UI tasks; no provider keys in child env/argv. Streaming, confirm/review, stop, and voice flow through control events/review outcomes in-process. |
| 1.4 Remove UI Win32 input & foreign-focus paths | `src/ui/executor.rs` (remove `dispatch_instant_win32`, `restore_foreground`, duplicate gate logic, direct `release_all_modifiers`), `src/ui/app.rs` (remove `restore_and_focus_sync` / action-time `is_own_window_id` / `Win32Desktop` action uses; audit `start_physical_input_hooks` → `control::physical_gate` and route `Esc` through `Host::stop`), `src/ui/surface_win32.rs` (remove foreign `SetForegroundWindow(raw target_hwnd)`; keep own-HUD focus only), `src/ui/confirm.rs`, `src/ui/cursor_win32.rs`, `src/ui/bubble_win32.rs` (verify no injection or independent authorization) | No `SendInput`, `SetCursorPos`, `keybd_event`, `mouse_event`, or foreign-window `SetForegroundWindow`/`ShowWindow` anywhere in `src/ui/`. Own-window checks enforced by control. Single physical-input evidence path confirmed. |
| 1.5 Add boundary guard test | `tests/ui_boundary_suite.rs` (NEW), `src/ui/mod.rs` only if helper needed | Automated guard fails if `src/ui/` reintroduces direct Win32 input APIs, foreign-window focus/show calls, `dispatch_instant_win32`, `pill_runtime.toml`, or spawning `current_exe`/`aries.exe run` for model tasks. Behavioral test proves a UI-origin risky command cannot execute without passing `Owner`/gate/review (`FakeDesktop` records zero input on refusal) and verifies no silent retarget on changed target identity. |
| 1.6 Audit all process spawns | `src/main.rs`, `src/daemon/server.rs`, `src/desktop/win32/launcher.rs`, `src/ui/app.rs`, `src/ui/app_notes.rs`, `src/ui/codex_plan.rs`, `src/ui/launch_at_login.rs`, `src/ui/stt_models.rs`, `src/subprocess/windows.rs`, `src/logging/mod.rs` | Review `rg -n "Command::new|current_exe" src`. Classify every spawn site in code comments or doc notes as: control-gated desktop action, daemon lifecycle, local non-desktop UI helper (no secrets in argv/logs), or test helper. Confirm zero UI spawns of `aries.exe run`. |
| 1.7 Update status log | `PROGRESS.md` | Record Phase 1 changes, spawn audit outcome, verification results, and any manual smoke check status. |

---

## 5. Verification gate commands

Run serially in PowerShell with `$env:CARGO_TARGET_DIR = 'D:\Lenovo\Documents\aries-clean-release-build\target'` (after checking `D:` free space):

```powershell
rg -n "SendInput|SetCursorPos|keybd_event|mouse_event|dispatch_instant_win32|pill_runtime\.toml" src\ui
rg -n "Command::new|current_exe" src
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --lib -j 3
cargo test --lib -j 3 -- ui::
cargo test --test host_suite -j 3
cargo test --test control_suite -j 3
cargo test --test phase4_permissions_suite -j 3
cargo test --test ui_boundary_suite -j 3
cargo test --test desktop_v04_suite -j 3
cargo test --test safety_v04_suite -j 3
cargo build --release -j 3
```

Manual gated smoke check (report as **not run** if not performed interactively): launch `& "$env:CARGO_TARGET_DIR\release\aries.exe" ui`, exercise a Pill command, Ask-mode confirmation, and Esc/physical takeover stop.

---

## 6. Acceptance criteria & reporting

**Phase 1 passes when:** `aries.exe ui` runs with a live in-process `ControlHandle`/`Owner`; no path from `src/ui/` reaches Win32 input, foreign focus/launch, `pill_runtime.toml`, or `aries.exe run`; `parse_aries` is reused on the control side; `start_physical_input_hooks` has a single attestation path with `Esc` routed via `Host::stop`; `ui_boundary_suite` and all gate commands pass; `ui/*.slint` is untouched; `PROGRESS.md` is updated; no auto-commit performed.

**Final report must include:**
1. Exact commands run, exit codes, wall-clock durations, and pass/fail/ignored counts (including `rg` audit results).
2. Failures, warnings, quarantines, and exact files modified/added.
3. Manual/gated checks not run (live `aries.exe ui` smoke, multi-DPI, hotkeys, live providers) and residual risks (e.g. UI-thread/tokio lifecycle edge cases).
4. Clean-room confirmation: concepts adopted (single-control-plane boundary, fresh-frame/no-retarget invariants), Aries-native location(s), and confirmation no reference/proprietary code, identifiers, or strings were copied.
5. Confirmation that you stopped before Phase 2 awaiting user go-ahead.
