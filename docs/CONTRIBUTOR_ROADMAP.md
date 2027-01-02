# Contributor Roadmap

See [QA.md](QA.md) for the dated CI results and pending live checks, [RELEASE_CHECKLIST.md](RELEASE_CHECKLIST.md) for release verification, and [PROGRESS.md](../PROGRESS.md) for project history.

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

### 5. Legacy takeover and double-Esc test status
- The earlier failures were tracked in the [Phase 5 snapshot](QA.md#historical-phase-5-local-run-2026-12-31). The [2027-01-02 Windows CI run](QA.md#windows-ci-2027-01-02) passed the automated suite. Live hotkey and takeover behavior still needs verification through the [manual QA checklist](QA.md#3-manual--gated-live-desktop--provider-checks).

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

### 8. Review legacy X11 sources
- **Description:** Audit the uncompiled `src/desktop/x11/` files and stale platform references in the CLI. Windows CI already enforces `cargo fmt --all -- --check`.
- **Relevant files:** `src/desktop/x11/`, `src/desktop/mod.rs`, `src/cli/mod.rs`.
- **Testing:** `cargo check -j 2`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --all -- --check`.

---

## Advanced

### 9. Connect UI Automation events to post-action verification
- **Landed:** [Revision-bound `ElementCache` lookups](../src/control/work.rs) are used when resolving semantic nodes and queries.
- **Remaining:** Connect a live UI Automation event source to `verify_with_optional_event`. The current call in [`Work`](../src/control/work.rs) passes `None` and uses the existing verification path.
- **Testing:** Cover event confirmation and fallback without a usable event.

### 10. Use routing profiles for per-turn model selection
- **Landed:** [`Owner`](../src/control/owner.rs) calls the replan guard before admitting guarded actions and records outcomes.
- **Remaining:** Use the [`planner_profile` and `fast_profile` registry accessors](../src/models/registry.rs) for per-turn model selection in the live session runner.
- **Testing:** Add targeted routing tests showing which profile each supported turn selects.

### 11. Expand permission-gate & `privacy_shield` regression suite *(🔒 Security review required)*
- **Description:** Add adversarial `FakeDesktop` regression tests covering split-payload escalation attempts across `desktop_act`, `consult_host_agent`, and `run_command`; Unicode homoglyph/invisible-mark stripping; `privacy_shield` redaction edge cases; and `confirm_pipe` fail-closed handling.
- **Why it matters:** Aries executes real inputs on Windows desktops; every safety invariant needs permanent regression coverage.
- **Relevant files:** `src/control/permission.rs`, `src/privacy_shield.rs`, `src/overlay/confirm_pipe.rs`, `tests/phase4_permissions_suite.rs`, `tests/phase6_split_text_repro.rs`.
- **Expected outcome:** New deterministic tests (plus any hardened edge cases approved by maintainer).
- **Difficulty:** Advanced · **Dependencies:** None (never post exploitable live issues publicly — use `SECURITY.md` for real vulnerabilities) · **Testing:** `cargo test --test phase4_permissions_suite --test phase6_split_text_repro -j 2` and `cargo test --lib -j 2 -- privacy_shield::`.

### 12. Wire the native bubble overlay into the live UI
- **Landed:** [The text action path](../src/desktop/driver.rs) already attempts UI Automation `ValuePattern` entry through the Win32 backend.
- **Remaining:** Connect the [bubble renderer](../src/ui/bubble_win32.rs) to a live non-activating Win32 overlay. Discuss the confirmation flow with the maintainer before changing it.
- **Testing:** Run the automated UI tests and verify focus and confirmation behavior on a Windows desktop.
