# Contributing to Aries

Thank you for considering contributing to **Aries**! Whether you are fixing a typo, reporting a bug, testing on a fresh Windows 11 machine, polishing Slint UI layouts, hardening Windows automation, or adding MCP tests, your help is welcome.

Aries is currently maintained by a solo developer and is pre-release (`0.1.0`). Please be patient with review times and open an issue before starting large architectural changes.

---

## Ways to Contribute (Not Only Rust!)

You do **not** need to be a Rust expert to make a high-impact contribution:

- **Rust development:** control runtime, UI memory, model adapters, privacy shield, error handling, and diagnostics.
- **Slint & UI polish:** layouts, dark/light/high-contrast themes, DPI scaling, keyboard navigation, and micro-interactions in `ui/*.slint`.
- **Windows API / Win32 & UIA:** `SendInput`, layered windows, DPI handling, UI Automation reliability, and focus/UIPI edge cases.
- **MCP integrations:** stdio JSON-RPC server behavior, host-agent setup docs, and coding-agent compatibility tests.
- **Testing & QA:** expanding `FakeDesktop` tests, verifying legacy test suites, and running the clean-PC test matrix in [docs/RELEASE_CHECKLIST.md](docs/RELEASE_CHECKLIST.md).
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
5. **Disk space:** allow enough free space for Rust compilation artifacts and Cargo caches (see [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) for reusing `CARGO_TARGET_DIR`).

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

4. **Compile and check:**

   ```powershell
   cargo check -j 2
   ```

5. **Run relevant tests:**

   ```powershell
   # Unit tests matching a module filter
   cargo test --lib -j 2 -- control::permission

   # One integration suite (uses FakeDesktop; safe without moving your real mouse)
   cargo test --test phase4_permissions_suite -j 2
   ```

6. **Run the app (optional, uses your desktop only when you submit commands):**

   ```powershell
   cargo build --release -j 2
   .\target\release\aries.exe ui
   ```

See [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) for full debugging, build-cache, test-suite, and troubleshooting details.

---

## Development Workflow

1. **Find an issue** labeled [`good first issue`](https://github.com/er-del/aries/labels/good%20first%20issue) or [`help wanted`](https://github.com/er-del/aries/labels/help%20wanted), or pick an item from [docs/CONTRIBUTOR_ROADMAP.md](docs/CONTRIBUTOR_ROADMAP.md).
2. **Discuss larger changes first:** open an issue describing the problem and proposed design before writing a large PR.
3. **Create a focused branch:** keep one logical change per branch and PR.
4. **Make clean edits:** preserve existing Aries architecture, branding, icons, and permission invariants.
5. **Add or update tests:** prefer `FakeDesktop` unit/integration tests that run headlessly without moving a real mouse or typing on a real desktop.
6. **Validate locally:**

   ```powershell
   cargo fmt --all -- --check
   cargo clippy --all-targets -- -D warnings
   cargo test --lib -j 2
   ```

   *(If pre-existing formatting differences or unrelated failing tests exist on the base branch, note them honestly in your PR rather than reformatting unrelated files.)*

7. **Open a pull request** using [.github/pull_request_template.md](.github/pull_request_template.md).
8. **Respond to review feedback** promptly and concisely.

---

## Code Quality & Project Standards

- **Formatting:** follow standard `rustfmt` conventions; avoid unrelated reformatting in touched files.
- **Naming:** use idiomatic Rust (`snake_case` functions/modules, `CamelCase` types, `SCREAMING_SNAKE_CASE` constants) and clear, domain-accurate names.
- **Error handling:** use `thiserror` for structured domain errors; avoid `.unwrap()`/`.expect()` on untrusted input, filesystem I/O, IPC, or network paths. Surface plain-English messages for user-facing failures (such as UIPI/UAC access denied or missing API keys).
- **Logging & privacy:** use `tracing` and pass any logs/records through secret redaction (`src/telemetry/action_log.rs` / `src/privacy_shield.rs`). Never log API keys, OAuth tokens, passwords, clipboard secrets, or raw screen text.
- **Dependencies:** keep dependencies minimal and pure Rust where possible. Do **not** introduce Electron, Python, Node.js, or webview runtimes into the Aries application. Discuss new crates in an issue before adding them.
- **Testing:** deterministic `FakeDesktop` tests for control, MCP, memory, permission gate, and provider behavior. Do **not** run real mouse/keyboard automation in automated tests.
- **Documentation:** update relevant docs (`README.md`, `docs/ARCHITECTURE.md`, `docs/MCP.md`, `docs/DEVELOPMENT.md`, `CHANGELOG.md`) when behavior, CLI flags, hotkeys, or MCP tools change.

---

## Architecture & Directory Overview

Please read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) before modifying the control runtime, permission gate, UI memory, or MCP server. High-level layout:

| Directory | Responsibility |
| --- | --- |
| `src/control/` | Control owner, admission, permission gate, physical-input gate, autonomy/loop tracking |
| `src/desktop/` | `DesktopBackend` trait, `FakeDesktop`, Win32 capture/input/UIA/open-app reuse |
| `src/memory/` | 4-tier UI memory resolver, store, and session journal |
| `src/models/` | Provider registry (`config/models.toml`), adapters, SIWC OAuth, routing, resilience |
| `src/ui/`, `ui/` | Slint windows + Win32 layered Orb/Pill/Panel surface & cursor |
| `src/mcp.rs`, `src/delegation.rs` | Stdio JSON-RPC MCP server (12 tools) and host-agent delegation |
| `src/telemetry/`, `src/logging/` | Redacted JSONL action ledger, traces, and logging |
| `src/privacy_shield.rs` | Sensitive-app/domain list and secret redactor |
| `tests/` | Integration test suites (mostly `FakeDesktop`-backed) |

---

## Security-Sensitive Changes (Maintainer Review Required)

Any PR touching these areas requires explicit maintainer security review:

- `src/control/permission.rs`, `src/control/owner/admission.rs`, `src/control/physical_gate.rs`
- `src/privacy_shield.rs`, `src/config/credman.rs`, `src/models/siwc_auth.rs`
- `src/mcp.rs`, `src/delegation.rs`, `src/overlay/confirm_pipe.rs`
- `src/desktop/win32/input.rs`, `src/subprocess/`

Never bypass the Ask/Full permission gate, physical-input attestation, own-window guard, password-field refusal, or hard blocks.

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
