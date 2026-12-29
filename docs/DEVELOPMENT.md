# Development Guide

This guide covers building, running, testing, debugging, and troubleshooting **Aries** on Windows 11 (x64).

---

## Repository Structure

| Path | Purpose |
| --- | --- |
| `src/main.rs` | CLI entrypoint (`aries`) dispatching `ui`, `run`, `mcp`, `doctor`, `mode`, etc. |
| `src/lib.rs` | Library root exporting all modules |
| `src/cli/` | Clap CLI definitions and command dispatchers |
| `src/control/` | `Owner`, `SafetyAdmission`, `permission.rs`, `physical_gate.rs`, `autonomy.rs`, `turn_prep.rs`, stop/intervention |
| `src/desktop/` | `DesktopBackend` trait, `FakeDesktop`, `Win32Desktop` (`win32/`), UIA worker (`semantic/uia.rs`). Legacy `x11/` files remain uncompiled on Windows. |
| `src/instant/`, `src/grammar/` | Zero-model instant commands and command parser |
| `src/memory/` | 4-tier UI memory store, resolver, and session journal |
| `src/models/` | Registry (`config/models.toml`), provider adapters, `siwc_auth.rs`, routing, resilience, exchange |
| `src/mcp.rs`, `src/delegation.rs` | Stdio JSON-RPC 2.0 MCP server (12 tools) and typed host-agent delegation |
| `src/connect/` | Non-destructive MCP registration for coding agent hosts |
| `src/overlay/` | Overlay bridge, confirmation pipe (`confirm_pipe.rs`), `aries_cursor.rs`, HUD snapshot |
| `src/ui/`, `ui/` | Slint windows (`main_window.slint`, `command_bar.slint`, `confirm_prompt.slint`, `confirm_send.slint`, `setup_wizard.slint`, `benson_components.slint`, `theme.slint`) and Win32 layered `surface_win32.rs`, `cursor_win32.rs`, `bubble_win32.rs` |
| `src/privacy_shield.rs` | Local Privacy Shield sensitive-app/domain list and secret redactor |
| `src/telemetry/`, `src/logging/` | Private-ACL redacted JSONL action ledger, traces, usage, and structured logging |
| `src/doctor.rs` | Plain-English readiness diagnostics |
| `src/diagnostics_export.rs` | Redacted diagnostics bundle builder (library module) |
| `src/tray/` | Windows notification-area tray icon and menu |
| `src/audio/`, `src/subprocess/`, `src/daemon/`, `src/host/`, `src/surface/`, `src/i18n/` | Audio capture, Job Object subprocesses, named-pipe daemon IPC, host abstractions, localization |
| `config/models.toml` | Provider/model catalog and free-tier quotas (embedded via `include_str!` with optional disk override next to cwd/exe) |
| `assets/` | Brand SVG/ICO and UI/cursor SVGs (note: `assets/` is listed in `.gitignore`, though existing files are tracked) |
| `packaging/`, `scripts/` | Inno Setup script (`aries.iss`), per-user install/uninstall PowerShell scripts, release ZIP packager (`package-release.ps1`), icon generators |
| `skills/aries/SKILL.md` | Agent skill describing readiness checks and MCP integration |
| `tests/` | Integration test suites and `tests/fixtures/` (`FakeDesktop`, TLS, fault/stress helpers) |
| `build.rs` | Compiles `ui/command_bar.slint` via `slint-build` and embeds Windows icon + version info via `rc.exe` |

---

## Build Setup

### 1. Required Tools

- **Windows 11 (x64)**
- **Rust `>= 1.89`** (`x86_64-pc-windows-msvc`, Edition 2024)
- **Visual Studio Build Tools** with:
  - *Desktop development with C++*
  - *Windows 11 SDK* (provides `rc.exe` required by `build.rs`)

### 2. Reusing Cargo Build Cache & Saving Disk Space

Aries compiles `slint`, `tiny-skia`, `cosmic-text`, `tokio`, `reqwest`, and `ring`, so build outputs can be several gigabytes.

- Reuse a single Cargo target directory rather than running `cargo clean` or creating a fresh `target/` per worktree.
- On low-space machines, point Cargo to a drive with more free space:

  ```powershell
  $env:CARGO_TARGET_DIR = "D:\path\to\aries-target"
  ```

- Use `-j 2` to limit peak memory and disk pressure when iterating:

  ```powershell
  cargo check -j 2
  ```

### 3. Build Profiles (`Cargo.toml`)

- **`dev`:** `debug = "line-tables-only"` (faster links, smaller PDBs).
- **`release`:** `lto = "thin"`, `codegen-units = 16`, `opt-level = "s"`, `strip = "symbols"`, `panic = "unwind"` (with `opt-level = 3` overrides for `image` and `tiny-skia`).
- **`dist`:** inherits `release` with `lto = "fat"` and `codegen-units = 1`.

Use `cargo check` and `cargo test` during normal development; build `--release` for benchmarks, live desktop checks, and packaging.

---

## Running Aries

Verified CLI subcommands from `src/cli/mod.rs`:

```powershell
# Desktop app (Main Window + floating Orb/Pill/Panel + tray icon)
aries ui

# Standalone text-only session (no microphone)
aries run --text-only

# Diagnostics (machine-readable)
aries doctor --json
aries doctor --all-routes --json

# Permission mode (always starts in Ask; `aries mode full` refuses in CLI)
aries mode status
aries mode ask

# Stdio MCP server (12 JSON-RPC tools)
aries mcp --print-config
aries mcp --print-config --headless
aries mcp

# Register/unregister Aries with a coding agent host
aries connect <antigravity|claude-code|cursor|codex|opencode|github-copilot>
aries disconnect <host>

# Local self-check (capture, HUD, input monitoring)
aries self-check --json

# Usage, history, config, providers, credentials, memory, daemon, bench
aries usage
aries history
aries config show
aries provider list
aries credential list
```

Default global hotkeys (`src/ui/mod.rs`, `src/ui/app.rs`, `src/desktop/win32/input.rs`):

- `Alt+A` — open/focus Pill command bar
- `Alt+S` (and `Ctrl+Alt+S` via `KeyEdges`) — global stop hotkey
- `Alt+Space` — toggle microphone
- `Esc` — stop active task, deny confirmation, or step back (`Panel → Pill → Orb`)
- `F8` — interrupt active action

---

## Testing Guide

### Automated / CI-Safe Tests (`FakeDesktop`)

These tests do **not** require API keys and do **not** move your real mouse or type on your real desktop:

```powershell
# Fast targeted unit tests
cargo test --lib -j 2 -- control::permission
cargo test --lib -j 2 -- privacy_shield::
cargo test --lib -j 2 -- ui::

# Key integration suites
cargo test --test phase4_permissions_suite -j 2
cargo test --test phase6_mcp_improvements -j 2
cargo test --test phase6_split_text_repro -j 2
cargo test --test config_v04_suite -j 2
cargo test --test routing_suite -j 2

# Full suite (use --no-fail-fast to inspect all suites)
cargo test --no-fail-fast -j 2
```

### Tests Requiring Manual Interactive Desktop / Live Providers

The following **cannot** run in unattended CI and must be verified manually on Windows 11 with user consent:

- Visual inspection of `WDA_EXCLUDEFROMCAPTURE` overlays (`Orb`, `Pill`, `Panel`, `Aries.Cursor`) over wallpaper (hidden from `BitBlt` screen captures).
- Real physical mouse/keyboard input attestation (`Allow once`, `Enable Full`) via `physical_gate.rs`.
- Live `ConfirmPromptWindow` triggered over `\\.\pipe\aries-confirm-<sid>`.
- Multi-DPI (`100%`, `125%`, `150%`, `200%`) and multi-monitor layout checks.
- Live AI provider calls (Gemini HTTP/Live, OpenAI SIWC OAuth, OpenRouter, Groq, NVIDIA NIM, Ollama/LM Studio) and microphone/TTS hardware checks.

See [QA.md](QA.md), [RELEASE_CHECKLIST.md](RELEASE_CHECKLIST.md), and [PROGRESS.md](../PROGRESS.md) for current manual test status and known failing/legacy test suites.

---

## Configuration & Local Data

- **Model catalog:** `config/models.toml` is compiled into the binary (`include_str!`). Placing an edited `config/models.toml` in the current working directory or beside `aries.exe` overrides the embedded copy at runtime.
- **TOML config template:** [aries.example.toml](../aries.example.toml) (used with `aries run --config <path>` or `%LOCALAPPDATA%\Aries\aries.toml`).
- **Environment template:** [.env.example](../.env.example) (optional; **Windows Credential Manager** is preferred for storing keys via `aries ui` → **Models** or `aries credential set <name> --stdin`).
- **Local runtime data:** `%LOCALAPPDATA%\Aries\` (preferences, 4-tier UI memory, private-ACL redacted `telemetry/action_log-*.jsonl`, `telemetry/request_trace-*.jsonl`, `telemetry/usage-*.jsonl`, and `run/runtime.lock`).

---

## Debugging

- Set operational log level via `--log-level` (e.g., `aries --log-level debug,control=trace doctor --json`).
- Check `%LOCALAPPDATA%\Aries\telemetry\request_trace-YYYY-MM-DD.jsonl` and `action_log-YYYY-MM-DD.jsonl` for redacted stage timings and permission decisions.
- Never paste raw tokens, `.env`, or unredacted personal logs into issues or PRs.
- Debug builds support `ARIES_TEST_FAKE_DESKTOP` (`#[cfg(debug_assertions)]` only; excluded from release binaries).

---

## Common Build & Runtime Problems

| Problem | Cause & Fix |
| --- | --- |
| `failed to run rc.exe` during `build.rs` | Missing Windows SDK / MSVC Build Tools. Install *Desktop development with C++* and *Windows 11 SDK*, or run from a *Developer PowerShell for VS*. |
| Out of disk space during Cargo build | Set `$env:CARGO_TARGET_DIR` to a drive with sufficient free space and reuse it across builds with `-j 2`. |
| `runtime.lock` error / `CODE=5` on launch | Only one acting Aries instance may hold `%LOCALAPPDATA%\Aries\run\runtime.lock` at a time. Check for an existing `aries.exe` (such as an MCP server launched by a coding agent) before starting a second acting instance. |
| Elevated window / UAC access denied (`os error 5`) | Aries runs non-elevated; Windows UIPI blocks input to elevated/admin windows. This is expected and reported plainly without retrying. |
| `Alt+A` / `Alt+S` / `Alt+Space` conflict | Another app registered that global hotkey. Close the conflicting app or customize the command bar hotkey in Settings. |
| Blank window after external `ShowWindow` on closed UI | Re-open Aries via the tray icon (**Open Aries**) or launch `aries.exe ui` again (single-instance guard signals the Slint event loop to show safely). |
| Slow build when switching worktrees or profiles | Changing profiles (`dev`/`release`/`dist`) or flags like `CARGO_PROFILE_TEST_DEBUG=0` triggers recompilation. Stick to one `CARGO_TARGET_DIR` and profile while iterating. |
