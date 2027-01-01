# Proposed GitHub Contributor Issues (Draft — Pending Maintainer Approval)

> **Status:** Drafted for maintainer review. **Not yet published** to `er-del/aries` GitHub Issues (to avoid creating public issues without explicit maintainer approval).
>
> **Label note:** Existing repository labels include `accessibility`, `bug`, `documentation`, `enhancement`, `good first issue`, `help wanted`, `question`. New labels referenced below (`testing`, `rust`, `ui`, `mcp`) can be created before publishing.

---

## Issue 1 — Beginner
- **Title:** Verify clean-PC Windows 11 build guide and troubleshooting steps
- **Labels:** `good first issue`, `documentation`, `help wanted`
- **Body:**
  Walk through `docs/DEVELOPMENT.md` and `README.md` on a Windows 11 (x64) PC that hasn't built Aries before. Note any missing prerequisite (such as `rc.exe` / Windows SDK, Rust >= 1.89, or disk-space guidance), confusing command, or outdated step, and open a PR with fixes.
  - Files: `README.md`, `docs/DEVELOPMENT.md`, `CONTRIBUTING.md`
  - Done when: Commands verified end-to-end; any friction points documented cleanly.

## Issue 2 — Beginner
- **Title:** Verify & expand MCP setup walkthrough for supported coding-agent hosts
- **Labels:** `good first issue`, `documentation`, `mcp`
- **Body:**
  Test `aries mcp --print-config` and document practical setup notes (including empty 0-byte JSON config behavior and `runtime.lock` contention) for one or more supported hosts (`antigravity`, `claude-code`, `cursor`, `codex`, `opencode`, `github-copilot`).
  - Files: `docs/MCP.md`, `skills/aries/SKILL.md`, `src/connect/`
  - Done when: `cargo test --lib -j 2 -- connect::tests` passes and verified notes are added to `docs/MCP.md`.

## Issue 3 — Beginner
- **Title:** Accessibility, High Contrast & multi-DPI visual audit report
- **Labels:** `good first issue`, `accessibility`, `ui`, `help wanted`
- **Body:**
  Check Aries' Main Window, Setup Wizard, Confirm Prompt, and Orb/Pill/Panel under Windows High Contrast, Reduced Motion, keyboard-only navigation, and `100%` / `125%` / `150%` / `200%` display scaling. Report findings with redacted screenshots and OS/display details (or submit small `ui/*.slint` fixes).
  - Files: `ui/theme.slint`, `ui/main_window.slint`, `ui/confirm_prompt.slint`, `ui/setup_wizard.slint`, `src/ui/surface_win32.rs`
  - Done when: Clear reproducible findings filed per issue or fixed via PR.

## Issue 4 — Beginner
- **Title:** Run pending manual desktop QA checklist items and report results
- **Labels:** `good first issue`, `testing`, `help wanted`
- **Body:**
  Run pending items from `docs/QA.md` and `docs/RELEASE_CHECKLIST.md` on a standard (non-admin) Windows 11 account — Orb drag persistence, tray menu, Memory CRUD, Activity filters, light/dark themes, and Settings toggles — and report actual pass/fail outcomes (never report untested paths as passing).
  - Files: `docs/QA.md`, `docs/RELEASE_CHECKLIST.md`
  - Done when: Results table posted with Aries commit hash and Windows build number.

## Issue 5 — Intermediate
- **Title:** Reconcile legacy takeover & double-Esc assertions in integration tests (Phase 5.4)
- **Labels:** `help wanted`, `testing`, `rust`
- **Body:**
  `PROGRESS.md` (*Known Failing / Hanging Tests*) lists legacy test assertions expecting pre-Phase-5.4 auto-pause or double-Esc defaults across `issue1_gemini_suite`, `logging_suite`, `mcp_suite`, `reset_session_suite`, `safety_v04_suite`, and `surface_loopback_suite` (plus 2 missing assertions in `authority_suite` and a timeout in `control_suite::wake_filters_pcm_and_background_before_provisional_and_committed_commands`). Triage each test: update stale assertions or fix real regressions in small focused PRs.
  - Files: `tests/*.rs`, `PROGRESS.md`
  - Done when: Affected suite passes locally under `FakeDesktop` with zero weakened safety checks.

## Issue 6 — Intermediate
- **Title:** Wire `diagnostics_export` into a Settings → About "Export redacted diagnostics" button
- **Labels:** `enhancement`, `rust`, `ui`, `help wanted`
- **Body:**
  `src/diagnostics_export.rs` already builds a redacted JSON diagnostics bundle, but there is no UI button yet. Wire it to Settings → About with a safe save dialog and unit tests verifying secret patterns are stripped.
  - **Requires maintainer security review** (verifies zero secret leakage).
  - Files: `src/diagnostics_export.rs`, `ui/main_window.slint`, `src/ui/app.rs`
  - Done when: Button exports valid redacted JSON; unit tests cover secret redaction.

## Issue 7 — Intermediate
- **Title:** UI polish: `PillBadge` sizing, CLI takeover wording & explicit "Built with Slint" notice
- **Labels:** `enhancement`, `ui`, `help wanted`
- **Body:**
  Three small polish items tracked across `PROGRESS.md` and `docs/RELEASE_CHECKLIST.md`:
  1. Tighten `PillBadge` chips in Models / Voice rows so they don't stretch wider than their labels.
  2. Align CLI stderr takeover message (`"Physical input paused automation."` vs `"Paused - you took over"` in `action_log`).
  3. Add an explicit `"Built with Slint"` notice (and link to `THIRD_PARTY_NOTICES.md`) in Settings → About to clearly fulfill Slint royalty-free attribution guidance.
  - Files: `ui/main_window.slint`, `src/ui_copy.rs`, `src/control/owner/intervention.rs`
  - Done when: `cargo test --lib -j 2 -- ui::` passes and before/after screenshots are attached.

## Issue 8 — Intermediate
- **Title:** Clean up uncompiled `src/desktop/x11/` leftovers and establish `cargo fmt` baseline
- **Labels:** `help wanted`, `rust`, `documentation`
- **Body:**
  Coordinate with `@er-del` (after active uncommitted branch changes land) to remove or clearly gate legacy uncompiled `src/desktop/x11/` files inherited from DeskDive, clean up outdated non-Windows CLI help comments (e.g., `src/cli/mod.rs` MacBook notch text), and bring `cargo fmt --all -- --check` green.
  - Files: `src/desktop/x11/`, `src/desktop/mod.rs`, `src/cli/mod.rs`
  - Done when: `cargo fmt --all -- --check`, `cargo clippy --all-targets -- -D warnings`, and Windows build pass.

## Issue 9 — Advanced
- **Title:** Wire `ElementCache` and `verify_by_event` into live `WarmUiaClient` / `settle_repaint`
- **Labels:** `enhancement`, `rust`, `help wanted`
- **Body:**
  `ElementCache` and `verify_by_event` are implemented and unit-tested, but not yet wired into live `WarmUiaClient` structure-changed events or the main `settle_repaint` loop. Discuss invalidation invariants here before submitting a PR.
  - Files: `src/desktop/semantic/cache.rs`, `src/desktop/semantic/uia.rs`, `src/memory/resolver.rs`
  - Done when: Safe invalidation on window/structure changes verified by unit tests and `phase2_command_path`.

## Issue 10 — Advanced
- **Title:** Enforce `ReplanGuard` inline in `Owner` and wire dynamic `RoutingProfiles` switching
- **Labels:** `enhancement`, `rust`, `help wanted`
- **Body:**
  Connect `ReplanGuard::check_before_action` / `note_screen_check` ahead of tool dispatch in `Owner` (coordinating with the existing `LoopTracker` in `src/control/autonomy.rs`) and wire `RoutingProfiles` (`planner_profile` / `fast_profile`) to per-turn model switching in the live session runner.
  - Files: `src/control/owner.rs`, `src/control/autonomy.rs`, `src/models/registry.rs`, `src/interactive.rs`
  - Done when: Deterministic tests prove repeated unverified actions are blocked and planner/fast routes switch cleanly.

## Issue 11 — Advanced
- **Title:** Expand permission-gate, split-payload MCP & `privacy_shield` regression tests
- **Labels:** `testing`, `rust`, `mcp`, `help wanted`
- **Body:**
  Strengthen adversarial `FakeDesktop` coverage for split-payload escalation across `desktop_act` / `consult_host_agent` / `run_command`, invisible-mark stripping, `privacy_shield` secret/domain redaction edge cases, and `confirm_pipe` fail-closed behavior.
  - **Requires maintainer security review.** Do **not** post live vulnerabilities publicly — use `SECURITY.md`.
  - Files: `src/control/permission.rs`, `src/privacy_shield.rs`, `src/overlay/confirm_pipe.rs`, `tests/phase4_permissions_suite.rs`, `tests/phase6_split_text_repro.rs`
  - Done when: New deterministic regression tests pass cleanly with zero weakened invariants.

## Issue 12 — Advanced
- **Title:** Wire live `bubble_win32.rs` overlay loop & `ValuePattern` background text entry
- **Labels:** `enhancement`, `rust`, `ui`, `help wanted`
- **Body:**
  Complete the `WS_EX_NOACTIVATE` layered bubble overlay loop with `cosmic-text` compositing and wire `background_set_value` (`ValuePattern`) into `Primitive::Text` with safe fallback. Please discuss design and Ask-mode confirmation security invariants with `@er-del` before implementing.
  - **Requires maintainer security review** (if replacing modal `ConfirmPromptWindow`).
  - Files: `src/ui/bubble_win32.rs`, `src/ui/app.rs`, `src/desktop/win32/input.rs`, `src/desktop/semantic/uia.rs`
  - Done when: Focus-preserving bubbles and password-refusal-safe `ValuePattern` entry verified in tests and on Windows 11.
