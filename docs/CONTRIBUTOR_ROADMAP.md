# Contributor Roadmap

Every item below corresponds to a real open gap, pending verification item, or documented follow-up in [PROGRESS.md](../PROGRESS.md), [docs/QA.md](QA.md), [docs/RELEASE_CHECKLIST.md](RELEASE_CHECKLIST.md), or the current source tree.

> **Security notice:** Items marked **🔒 Security review required** touch permission gates, privacy redaction, credential handling, MCP confirmation, or input injection and require explicit maintainer review before merging.

---

## Beginner

### 1. Clean-PC build & troubleshooting verification
- **Description:** Follow [docs/DEVELOPMENT.md](DEVELOPMENT.md) on a fresh Windows 11 (x64) machine without an existing Aries setup and document any missing prerequisite, unclear step, or error message.
- **Why it matters:** Solo-maintained projects often accumulate implicit setup assumptions. Fresh eyes directly lower onboarding friction for every future contributor.
- **Relevant files:** `README.md`, `docs/DEVELOPMENT.md`, `CONTRIBUTING.md`.
- **Expected outcome:** PR fixing unclear steps or adding verified troubleshooting entries.
- **Difficulty:** Beginner · **Dependencies:** Windows 11 PC · **Testing:** Follow commands end-to-end and paste exact `aries --version` / `aries doctor --json` (redacted) output.

### 2. MCP host configuration examples & walkthrough
- **Description:** Verify `aries mcp --print-config` and `aries connect <host>` documentation for one or more supported hosts (`antigravity`, `claude-code`, `cursor`, `codex`, `opencode`, `github-copilot`) and add copy-pasteable troubleshooting notes (such as `runtime.lock` conflicts and empty 0-byte config files).
- **Why it matters:** Clear MCP setup brings developers from other agent ecosystems into Aries without needing to read Rust code first.
- **Relevant files:** `docs/MCP.md`, `skills/aries/SKILL.md`, `src/connect/`.
- **Expected outcome:** Verified examples and FAQ additions in `docs/MCP.md`.
- **Difficulty:** Beginner · **Dependencies:** None (host client optional for live test) · **Testing:** Run `aries mcp --print-config` and `cargo test --lib -j 2 -- connect::tests`.

### 3. Accessibility, high-contrast & DPI scaling audit
- **Description:** Inspect Aries' Main Window, Setup Wizard, Confirm Prompt, and floating Orb/Pill/Panel under Windows High Contrast, Reduced Motion (`SPI_GETCLIENTAREAANIMATION`), keyboard-only navigation, and `100%` / `125%` / `150%` / `200%` scaling.
- **Why it matters:** Keyboard-only navigation, contrast, and crisp multi-DPI rendering are essential for usability and listed as untested in `docs/RELEASE_CHECKLIST.md`.
- **Relevant files:** `ui/theme.slint`, `ui/main_window.slint`, `ui/confirm_prompt.slint`, `ui/setup_wizard.slint`, `src/ui/surface_win32.rs`.
- **Expected outcome:** Actionable GitHub issue(s) with redacted screenshots and reproduction steps (or small Slint fixes).
- **Difficulty:** Beginner · **Dependencies:** Windows 11 PC · **Testing:** Manual visual & keyboard pass; note exact display resolution and scaling percentage.

### 4. Execute & report the manual QA checklist
- **Description:** Run pending non-sensitive items from [docs/QA.md](QA.md) and [docs/RELEASE_CHECKLIST.md](RELEASE_CHECKLIST.md) (e.g., Orb drag persistence, tray menu, `Memory` CRUD, `Activity` filters, `Settings` controls, light/dark themes) and report pass/fail results.
- **Why it matters:** Several recent UI and control changes compiled and passed unit tests but have not yet been live-exercised on a second Windows desktop.
- **Relevant files:** `docs/QA.md`, `docs/RELEASE_CHECKLIST.md`, `PROGRESS.md`.
- **Expected outcome:** Reproducible bug reports for failures or an updated verification checklist comment/PR.
- **Difficulty:** Beginner · **Dependencies:** Windows 11 PC (non-admin account ideal) · **Testing:** Manual desktop pass; clearly mark anything skipped or untested.

---

## Intermediate

### 5. Reconcile legacy takeover & double-Esc integration tests with Phase 5.4
- **Description:** Update or triage the known legacy test failures documented in `PROGRESS.md` (*Known Failing / Hanging Tests*): tests expecting old auto-pause or double-Esc defaults in `issue1_gemini_suite`, `logging_suite`, `mcp_suite`, `reset_session_suite`, `safety_v04_suite`, and `surface_loopback_suite`, plus `authority_suite` (2 missing history assertions) and `control_suite::wake_filters_pcm_and_background_before_provisional_and_committed_commands`.
- **Why it matters:** Returning the full `cargo test --no-fail-fast` suite to green lets CI run every `FakeDesktop` suite automatically instead of a subset.
- **Relevant files:** `tests/issue1_gemini_suite.rs`, `tests/logging_suite.rs`, `tests/mcp_suite.rs`, `tests/reset_session_suite.rs`, `tests/safety_v04_suite.rs`, `tests/surface_loopback_suite.rs`, `tests/authority_suite.rs`, `tests/control_suite.rs`.
- **Expected outcome:** Separate focused PRs aligning stale assertions with current Phase 5.4 single-Esc / opt-in pause behavior (or fixing real bugs discovered!).
- **Difficulty:** Intermediate · **Dependencies:** None (runs on `FakeDesktop`) · **Testing:** Run the specific modified test suite(s) and paste exact pass/fail counts.

### 6. Wire redacted diagnostics export into Settings → About *(🔒 Security review required)*
- **Description:** Connect the existing `src/diagnostics_export.rs` bundle builder to an **Export redacted diagnostics** button in Settings → About, writing a user-selected JSON file after confirming secret redaction.
- **Why it matters:** Makes bug reporting dramatically easier while keeping API keys, passwords, typed text, and screen captures out of exported files.
- **Relevant files:** `src/diagnostics_export.rs`, `ui/main_window.slint`, `src/ui/app.rs`, `src/telemetry/action_log.rs`.
- **Expected outcome:** Working UI button + unit test confirming exported bundle strips sentinel secret patterns.
- **Difficulty:** Intermediate · **Dependencies:** None · **Testing:** `cargo test --lib -j 2 -- diagnostics_export telemetry::action_log` plus manual button click verifying redacted output.

### 7. Fix minor UI polish: `PillBadge` sizing & CLI takeover wording
- **Description:** Fix `PillBadge` chips inside Models / Voice rows stretching wider than their labels, align CLI stderr takeover wording (`"Physical input paused automation."` vs `"Paused - you took over"` in `action_log`), and add an explicit `"Built with Slint"` notice/link in Settings → About (`ui/main_window.slint`) to satisfy Slint royalty-free attribution clarity.
- **Why it matters:** Sharp visual polish and clear attribution build immediate user trust.
- **Relevant files:** `ui/main_window.slint`, `src/ui_copy.rs`, `src/control/owner/intervention.rs`.
- **Expected outcome:** Crisp badge widths, consistent copy, visible `"Built with Slint"` notice, and updated screenshots.
- **Difficulty:** Intermediate · **Dependencies:** None · **Testing:** `cargo test --lib -j 2 -- ui::` + before/after screenshots (light & dark).

### 8. Clean up legacy `x11/` leftovers & `cargo fmt` baseline
- **Description:** Audit uncompiled `src/desktop/x11/` files inherited from DeskDive and outdated Linux/macOS CLI doc comments (e.g., `"MacBook Pro"` notch note in `src/cli/mod.rs`), propose safe cleanup/gating, and establish a clean `cargo fmt --all` baseline once in-flight branches settle.
- **Why it matters:** Reduces confusion for contributors browsing `src/` and unblocks strict `cargo fmt --all -- --check` in CI.
- **Relevant files:** `src/desktop/x11/`, `src/desktop/mod.rs`, `src/cli/mod.rs`.
- **Expected outcome:** Maintainer-approved cleanup PR with zero regressions on Windows builds.
- **Difficulty:** Intermediate · **Dependencies:** Coordinate timing with maintainer to avoid merge conflicts with active uncommitted branch work · **Testing:** `cargo check -j 2`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all -- --check`.

---

## Advanced

### 9. Wire `ElementCache` & `verify_by_event` into live `WarmUiaClient` / `settle_repaint`
- **Description:** Integrate the already unit-tested `ElementCache` and `verify_by_event` helpers into the live UI Automation worker structure-changed events and `settle_repaint` verification loop.
- **Why it matters:** Cuts redundant UIA tree walks and speeds up post-action verification on complex Windows apps.
- **Relevant files:** `src/desktop/semantic/cache.rs`, `src/desktop/semantic/uia.rs`, `src/memory/resolver.rs`.
- **Expected outcome:** Measurable reduction in repeat UIA latency with safe cache invalidation on structure/window changes.
- **Difficulty:** Advanced · **Dependencies:** Issue discussion on cache invalidation semantics · **Testing:** Unit tests + `phase2_command_path` + optional benchmark numbers in `BENCHMARKS.md`.

### 10. Inline `ReplanGuard` enforcement & dynamic `RoutingProfiles` switching
- **Description:** Wire `ReplanGuard::check_before_action` / `note_screen_check` ahead of every tool dispatch inside `Owner` and connect `RoutingProfiles` (`planner_profile` / `fast_profile`) to dynamic per-turn model switching in the live session runner.
- **Why it matters:** Prevents blind repeated actions after unverified steps and saves tokens/latency by routing simple turns to fast models.
- **Relevant files:** `src/control/owner.rs`, `src/control/autonomy.rs`, `src/models/registry.rs`, `src/interactive.rs`.
- **Expected outcome:** Verified inline guard checks and measurable fast-vs-planner routing tests.
- **Difficulty:** Advanced · **Dependencies:** Confirm interaction with existing `LoopTracker` in `src/control/owner.rs` · **Testing:** Unit & `FakeDesktop` `control_suite` / `routing_suite` tests.

### 11. Expand permission-gate & `privacy_shield` regression suite *(🔒 Security review required)*
- **Description:** Add adversarial `FakeDesktop` regression tests covering split-payload escalation attempts across `desktop_act`, `consult_host_agent`, and `run_command`; Unicode homoglyph/invisible-mark stripping; `privacy_shield` redaction edge cases; and `confirm_pipe` fail-closed handling.
- **Why it matters:** Aries executes real inputs on Windows desktops; every safety invariant needs permanent regression coverage.
- **Relevant files:** `src/control/permission.rs`, `src/privacy_shield.rs`, `src/overlay/confirm_pipe.rs`, `tests/phase4_permissions_suite.rs`, `tests/phase6_split_text_repro.rs`.
- **Expected outcome:** New deterministic tests (plus any hardened edge cases approved by maintainer).
- **Difficulty:** Advanced · **Dependencies:** None (never post exploitable live issues publicly — use `SECURITY.md` for real vulnerabilities) · **Testing:** `cargo test --test phase4_permissions_suite --test phase6_split_text_repro -j 2` and `cargo test --lib -j 2 -- privacy_shield::`.

### 12. Wire live `bubble_win32.rs` overlay loop & `ValuePattern` background text entry
- **Description:** Complete the native Win32 `WS_EX_NOACTIVATE` layered bubble overlay loop (with `cosmic-text` compositing) and wire unit-tested `background_set_value` (`ValuePattern`) into `Primitive::Text` with safe fallback to mouse/keyboard when unsupported.
- **Why it matters:** Keeps user focus undisturbed during confirmations/status bubbles and lets Aries fill compatible fields cleanly in the background.
- **Relevant files:** `src/ui/bubble_win32.rs`, `src/ui/app.rs`, `src/desktop/win32/input.rs`, `src/desktop/semantic/uia.rs`.
- **Expected outcome:** Focus-preserving bubbles and safe `ValuePattern` text entry with password-field refusal strictly preserved.
- **Difficulty:** Advanced · **Dependencies:** Design discussion with maintainer on replacing modal `ConfirmPromptWindow` path (security review required!) · **Testing:** Unit tests + manual Windows 11 desktop verification across Notepad, Explorer, and Chrome.
