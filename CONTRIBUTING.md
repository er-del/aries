# Contributing to Aries

Thank you for considering contributing to **Aries**! Whether you are fixing a typo, reporting a bug, testing on a fresh Windows 11 machine, polishing Slint UI layouts, hardening Windows automation, or adding MCP tests, your help is welcome.

Aries is currently maintained by a solo developer and is pre-release (`0.1.0`). Please be patient with review times and open an issue before starting large architectural changes.

---

## Ways to Contribute (Not Only Rust!)

You do **not** need to be a Rust expert to make a high-impact contribution:

- **Rust development:** control runtime, `Host`/`LocalHost` adapters, UI memory, model adapters, offline OCR, privacy shield, error handling, and diagnostics.
- **Slint & UI polish:** layouts, dark/light/high-contrast themes, DPI scaling, keyboard navigation, and micro-interactions in `ui/*.slint` (only on explicitly approved UI tasks).
- **Windows API / Win32 & UIA:** `SendInput`, layered windows, DPI handling, UI Automation reliability, offline `Windows.Media.Ocr`, and focus/UIPI edge cases.
- **MCP integrations:** stdio JSON-RPC server behavior, host-agent setup docs, and coding-agent compatibility tests.
- **Testing & QA:** expanding `FakeDesktop` tests, verifying fault matrices and injection guards, and running the clean-PC test matrix in [docs/RELEASE_CHECKLIST.md](docs/RELEASE_CHECKLIST.md).
- **Bug reports:** reproducible reports with Windows version, steps, expected vs. actual behavior, and redacted logs.
- **Documentation:** clarifying setup instructions, provider guides, troubleshooting tips, and contributor docs.
- **Accessibility:** keyboard-only navigation, focus indicators, contrast checks, reduced-motion verification, and screen-reader testing.
- **Performance analysis:** cold-start time, idle CPU/RAM, UIA timeout measurements, and release build profiling.

See [docs/CONTRIBUTOR_ROADMAP.md](docs/CONTRIBUTOR_ROADMAP.md) for curated **Beginner**, **Intermediate**, and **Advanced** opportunities.

---

## Development Environment

Aries is a **native Windows 11 (x64)** Rust application. It does **not** use Electron, Node.js, Python, or webviews at runtime.

### Prerequisites

1. **Windows 11 (x64)** (standard non-administrator user account is recommended for normal testing).
2. **Rust toolchain (`>= 1.89`, Edition 2024):** install via [rustup.rs](https://rustup.rs/) using the `x86_64-pc-windows-msvc` target.
3. **Visual Studio Build Tools** with:
   - *Desktop development with C++* (MSVC linker)
   - *Windows 11 SDK* (provides `rc.exe`, used by `build.rs` to embed version info and `assets/aries.ico`)
4. **Git** for Windows.
5. **Disk space:** allow enough free space for Rust compilation artifacts and Cargo caches (see [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) for reusing `CARGO_TARGET_DIR` and checking `D:` free space).

No API keys are required to build or run the automated test suite.

---

## Getting the Code & Building

1. **Fork** [er-del/aries](https://github.com/er-del/aries) on GitHub.
2. **Clone** your fork:

   ```powershell
   git clone https://github.com/<your-username>/aries.git
   cd aries
   ```

3. **Create a feature branch:**

   ```powershell
   git checkout -b fix/short-descriptive-name
   ```

4. **Point Cargo at a shared build cache with free space (optional on low-`C:` machines):**

   ```powershell
   $base = 'D:\Lenovo\Documents\aries-clean-release-build'
   if (Test-Path $base) { $env:CARGO_TARGET_DIR = "$base\target" }
   Get-PSDrive C, D -ErrorAction SilentlyContinue |
     Select-Object Name, @{n='FreeGB'; e={[math]::Round($_.Free / 1GB, 1)}}
   ```

5. **Compile and check** (add `-j 3` only if memory is constrained):

   ```powershell
   cargo check
   ```

6. **Run relevant tests** (all use `FakeDesktop`; safe without moving your real mouse):

   ```powershell
   # Unit tests matching a module filter
   cargo test --lib -- control::permission

   # Core safety, boundary, coordinate, and fault-matrix suites
   cargo test --test phase4_permissions_suite
   cargo test --test ui_boundary_suite
   cargo test --test injection_suite
   cargo test --test coordinate_chain_suite
   cargo test --test fault_matrix_suite
   cargo test --test compound_stress_suite

   # control_suite (bypass rtk wrapper if installed)
   cargo test --test control_suite --no-fail-fast -- --test-threads=8
   ```

7. **Run the app (optional, uses your desktop only when you submit commands):**

   ```powershell
   cargo build --release
   & "$env:CARGO_TARGET_DIR\release\aries.exe" ui   # or .\target\release\aries.exe ui
   ```

See [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) for full debugging, build-cache, test-suite, and troubleshooting details.

---

## Development Workflow

1. **Find an issue** labeled [`good first issue`](https://github.com/er-del/aries/labels/good%20first%20issue) or [`help wanted`](https://github.com/er-del/aries/labels/help%20wanted), or pick an item from [docs/CONTRIBUTOR_ROADMAP.md](docs/CONTRIBUTOR_ROADMAP.md).
2. **Discuss larger changes first:** open an issue describing the problem and proposed design before writing a large PR.
3. **Create a focused branch:** keep one logical change per branch and PR.
4. **Make clean edits:** preserve existing Aries architecture, branding, icons, and permission invariants. Keep UI changes separate unless explicitly approved.
5. **Add or update tests:** prefer `FakeDesktop` unit/integration tests that run headlessly without moving a real mouse or typing on a real desktop.
6. **Validate locally:**

   ```powershell
   cargo fmt --all -- --check
   cargo clippy --all-targets -- -D warnings
   cargo test --lib --no-fail-fast
   ```

   *(If pre-existing formatting differences or unrelated failing tests exist on the base branch, note them honestly in your PR rather than reformatting unrelated files. See [docs/analysis/baseline-2026-12-30.md](docs/analysis/baseline-2026-12-30.md) for the recorded Phase 0 baseline.)*

7. **Open a pull request** using [.github/pull_request_template.md](.github/pull_request_template.md).
8. **Respond to review feedback** promptly and concisely.

---

## Code Quality & Project Standards

- **Formatting:** follow standard `rustfmt` conventions; avoid unrelated reformatting in touched files.
- **Naming & originality:** use idiomatic Rust (`snake_case` functions/modules, `CamelCase` types, `SCREAMING_SNAKE_CASE` constants) and clear, Aries-native names. Do not copy code or distinctive identifiers from external reference projects.
- **Error handling:** use `thiserror` for structured domain errors; avoid `.unwrap()`/`.expect()` on untrusted input, filesystem I/O, IPC, or network paths. Surface plain-English messages for user-facing failures (such as UIPI/UAC access denied or missing API keys).
- **Logging & privacy:** use `tracing` and pass logs/records/memory through secret redaction (`src/telemetry/action_log.rs`, `src/memory/session_journal.rs`, `src/privacy_shield.rs`). Never log API keys, OAuth tokens, passwords, clipboard secrets, or raw screen text.
- **Untrusted text:** wrap external text entering model context with `UntrustedText` (`src/context/untrusted.rs`). Labels are defense-in-depth only; never rely on them instead of the permission gate or preflight.
- **Dependencies:** keep dependencies minimal and pure Rust where possible. Do **not** introduce Electron, Python, Node.js, or webview runtimes into the Aries application. Discuss new crates in an issue before adding them.
- **Testing:** deterministic `FakeDesktop` tests for control, MCP, memory, permission gate, OCR, voice turn policy, and provider behavior. Do **not** run real mouse/keyboard automation in automated tests.
- **Documentation:** update relevant docs (`README.md`, `docs/ARCHITECTURE.md`, `docs/DEVELOPMENT.md`, `docs/QA.md`, `CONTRIBUTING.md`) when behavior, CLI flags, hotkeys, or MCP tools change.

---

## Architecture & Directory Overview

Please read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) before modifying the control runtime, permission gate, UI memory, or MCP server. All desktop actions, observations, and permission decisions go through one guarded control plane:

`Slint UI / Win32 surfaces → Host / LocalHost → ControlHandle → Owner → PolicyGate + evaluate_permission_gate + preflight → Driver → verify → DesktopBackend`

High-level layout:

| Directory | Responsibility |
| --- | --- |
| `src/host/` | `Host` trait, `LocalHost` over `ControlHandle`, `IpcHost`, and in-process `UiOverlay` / `UiOverlayBridge` |
| `src/control/` | Control owner, admission, `PolicyGate`, permission gate, physical-input gate, autonomy/loop tracking, `GrantScope` |
| `src/context/untrusted.rs` | `UntrustedText` provenance envelopes for all 7 external text channels |
| `src/desktop/` | `DesktopBackend` trait, `Driver`, `FakeDesktop`, Win32 capture/input/open-app reuse, UIA + `ElementCache` + offline `WinRtOcr` |
| `src/audio/` | Audio capture and deterministic `TurnPolicy` voice turn state machine |
| `src/memory/` | 4-tier UI memory resolver, store, and pre-redacted `SessionJournal` |
| `src/models/` | Provider registry (`config/models.toml`), adapters, SIWC OAuth, `FailoverBrain`, `ProviderHealthTracker`, `PointerAccuracyRecord` |
| `src/ui/`, `ui/` | Slint windows + Win32 layered Orb/Pill/Panel surface & cursor (no Win32 input injection, no child `aries.exe run`) |
| `src/mcp.rs`, `src/delegation.rs` | Stdio JSON-RPC MCP server (12 tools) and host-agent delegation |
| `src/telemetry/`, `src/logging/` | Redacted JSONL action ledger, traces, pointer accuracy, and logging |
| `src/privacy_shield.rs` | Sensitive-app/domain list and secret redactor |
| `tests/` | Integration test suites (`FakeDesktop`-backed) |

---

## Security-Sensitive Changes (Maintainer Review Required)

Any PR touching these areas requires explicit maintainer security review:

- `src/control/permission.rs`, `src/control/policy.rs`, `src/control/work.rs`, `src/control/owner/admission.rs`, `src/control/physical_gate.rs`
- `src/host/ui_overlay.rs`, `src/context/untrusted.rs`
- `src/privacy_shield.rs`, `src/config/credman.rs`, `src/models/siwc_auth.rs`
- `src/mcp.rs`, `src/delegation.rs`, `src/overlay/confirm_pipe.rs`
- `src/desktop/win32/input.rs`, `src/subprocess/`

Never bypass the Ask/Full permission gate, physical-input attestation, own-window guard, password-field refusal, stale-observation refusal, or hard blocks.

If you discover a vulnerability, follow [SECURITY.md](SECURITY.md) — **do not** open a public issue.

---

## Pull Request Expectations

- Clear summary explaining **what** changed and **why**.
- Reference related issue(s) (`Closes #123`).
- List exact test commands you ran and their real outcomes (never claim an untested path works).
- Include screenshots for UI changes (light and dark mode when relevant).
- Keep PRs focused — no unrelated edits, build outputs, binaries, or committed secrets.
- Confirm you did not commit `.env`, personal logs, or API keys.

---

## Licensing

By contributing, you agree that your contributions are licensed under **MIT OR Apache-2.0** (matching [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE)), with the understanding that third-party notices in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) and Slint's licensing terms continue to apply.

Thank you for helping build Aries!
