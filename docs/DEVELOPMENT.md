# Development Guide

This guide covers building, running, testing, debugging, and troubleshooting **Aries** on Windows 11 (x64).

---

## Repository Structure

| Path | Purpose |
| --- | --- |
| `src/main.rs` | CLI entrypoint (`aries`) initializing the in-process control plane before launching `ui`, and dispatching `run`, `mcp`, `doctor`, `mode`, etc. |
| `src/lib.rs` | Library root exporting all modules |
| `src/cli/` | Clap CLI definitions (`src/cli/mod.rs`) and command dispatchers |
| `src/host/` | `Host` trait, `LocalHost` over `ControlHandle`, `IpcHost`, and in-process `UiOverlay` / `UiOverlayBridge` (`src/host/ui_overlay.rs`) |
| `src/control/` | `Owner`, `SafetyAdmission`, `PolicyGate`, `permission.rs`, `physical_gate.rs`, `autonomy.rs`, `work.rs`, `execution.rs`, `owner/authority.rs`, `owner/intervention.rs` |
| `src/context/untrusted.rs` | `UntrustedText` / `UntrustedSource` provenance envelopes for all 7 external text channels |
| `src/desktop/` | `DesktopBackend` trait, `Driver`, `FakeDesktop`, `Win32Desktop` (`win32/`), UIA worker (`semantic/uia.rs`), revision-bound `ElementCache` (`semantic/cache.rs`), offline `WinRtOcr` (`semantic/ocr.rs`). Legacy `x11/` files remain uncompiled on Windows. |
| `src/instant/`, `src/grammar/` | Zero-model instant commands and command parser |
| `src/memory/` | 4-tier UI memory `store.rs`, resolver, and `session_journal.rs` (pre-persistence secret redaction) |
| `src/models/` | Registry (`config/models.toml`), provider adapters, `siwc_auth.rs`, `routing.rs` (`FailoverBrain`), `resilience.rs` (`ProviderHealthTracker`), `motor/telemetry.rs` (`PointerAccuracyRecord`), exchange |
| `src/mcp.rs`, `src/delegation.rs` | Stdio JSON-RPC 2.0 MCP server (12 tools) and typed host-agent delegation |
| `src/connect/` | Non-destructive MCP registration for coding agent hosts |
| `src/overlay/` | Overlay bridge, confirmation pipe (`confirm_pipe.rs`), `aries_cursor.rs`, HUD snapshot |
| `src/ui/`, `ui/` | Slint windows (`main_window.slint`, `command_bar.slint`, `confirm_prompt.slint`, `confirm_send.slint`, `setup_wizard.slint`, `theme.slint`, plus 1 shared component `.slint` file) and Win32 layered `surface_win32.rs`, `cursor_win32.rs`, `bubble_win32.rs` |
| `src/privacy_shield.rs` | Local Privacy Shield sensitive-app/domain list and secret redactor |
| `src/telemetry/`, `src/logging/` | Private-ACL redacted JSONL action ledger, traces, pointer accuracy, usage, and structured logging |
| `src/doctor.rs` | Plain-English readiness diagnostics |
| `src/diagnostics_export.rs` | Redacted diagnostics bundle builder (library module) |
| `src/tray/` | Windows notification-area tray icon and menu |
| `src/audio/` | Audio capture and deterministic `turn_policy.rs` (`TurnPolicy` voice turn state machine) |
| `src/subprocess/`, `src/daemon/`, `src/surface/`, `src/i18n/` | Job Object subprocesses, named-pipe daemon IPC, surface pacing/bindings, localization |
| `config/models.toml` | Provider/model catalog, free-tier quotas, and routing defaults (embedded via `include_str!` with optional disk override next to cwd/exe) |
| `assets/` | Brand SVG/ICO and UI/cursor SVGs (listed in `.gitignore`, though existing files are tracked) |
| `packaging/`, `scripts/` | Inno Setup script (`aries.iss`), per-user install/uninstall PowerShell scripts, release ZIP packager (`package-release.ps1`), icon generators |
| `skills/aries/SKILL.md` | Agent skill describing readiness checks and MCP integration |
| `tests/` | Integration test suites (`FakeDesktop`, TLS, injection, coordinate chain, UI boundary, fault matrix, stress helpers) |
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

- Reuse a single Cargo target directory rather than running `cargo clean` or creating a fresh `target/` per worktree. Never run two Cargo builds concurrently against the same target directory.
- On the standard dev layout (or any drive with sufficient room), point Cargo away from `C:` and check free disk space first:

  ```powershell
  $base = 'D:\Lenovo\Documents\aries-clean-release-build'
  if (Test-Path $base) { $env:CARGO_TARGET_DIR = "$base\target" }
  "CARGO_TARGET_DIR = $env:CARGO_TARGET_DIR"
  Get-PSDrive C, D -ErrorAction SilentlyContinue |
    Select-Object Name, @{n='FreeGB'; e={[math]::Round($_.Free / 1GB, 1)}}
  ```

- Cargo uses all logical CPUs by default. If memory runs tight, cap parallelism with `-j 3`:

  ```powershell
  cargo check -j 3
  ```

- **Note on `rtk`:** if you use `rtk` as a shell command wrapper, run `cargo test --test control_suite --no-fail-fast -- --test-threads=8` **directly without `rtk`**.

### 3. Build Profiles (`Cargo.toml`)

- **`dev`:** `debug = "line-tables-only"` (faster links, smaller PDBs).
- **`release`:** `lto = "thin"`, `codegen-units = 16`, `opt-level = "s"`, `strip = "symbols"`, `panic = "unwind"` (with `opt-level = 3` overrides for `image` and `tiny-skia`).
- **`dist`:** inherits `release` with `lto = "fat"` and `codegen-units = 1`.

Use `cargo check` and targeted `cargo test` runs during development; build `--release` for benchmarks, live desktop checks, and full verification. When `CARGO_TARGET_DIR` is redirected, run `& "$env:CARGO_TARGET_DIR\release\aries.exe"`.

### Incremental validation

From PowerShell 7, with Git, Cargo, rustc, rustfmt and Clippy installed:

```powershell
& .\scripts\validate.ps1
& .\scripts\validate.ps1 -Check fmt,clippy
& .\scripts\validate.ps1 -Check test,build -Force
& .\scripts\validate.ps1 -SelfCheck
```

The default sequence is `fmt,clippy,test,build`. It checks formatting, runs Clippy with warnings denied, runs tests with `--no-fail-fast`, and builds the release binary. The script uses two Cargo jobs for Clippy, tests and build. On machines under memory pressure, use `-TestJobs 1` to serialize test compilation. It uses `rtk` for non-format checks when available and falls back to Cargo if the wrapper cannot be identified.

Successful checks may be reused from `%LOCALAPPDATA%\Aries\validation-cache`. Output shows `REUSED (previous success; fingerprint matches)` for a reused result and `PASS (stored)` for a newly stored success. A failed check stops the sequence and later checks show `NOT RUN`; the script exits nonzero. A successful run may report `PASS (inputs changed or unknown; not stored)` when reuse is unsafe. Unknown ignored inputs can also disable caching.

The cache records the Git revision and hashes relevant file contents, tool versions, selected environment values and Cargo configuration. Committing unchanged contents does not invalidate a result. Records are local hints. Use `-Force` to run checks again when external inputs may have changed. `-SelfCheck` exercises key construction in memory without running Cargo or writing cache records. CI runs its own checks; a cached result does not verify live desktop behavior.

---

## Running Aries

Verified CLI subcommands from `src/cli/mod.rs`:

```powershell
# Desktop app (in-process control runtime + Main Window + floating Orb/Pill/Panel + tray icon)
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

# Event stream, usage, history, config, providers, credentials, keys, memory, session, daemon, bench
aries events --jsonl
aries usage
aries history
aries config show
aries provider list
aries credential list
aries keys --help
aries memory --help
aries session --help
aries daemon --help
aries provider list --json
aries bench --output runs/local
```

Default global hotkeys (`src/ui/mod.rs`, `src/ui/app.rs` `RegisterHotKey`, `src/desktop/win32/input.rs` `KeyEdges`):

- **`Alt+A`** — open/focus Pill command bar (`DEFAULT_COMMAND_BAR_HOTKEY`)
- **`Alt+S`** (and **`Ctrl+Alt+S`** via `KeyEdges`) — global stop hotkey (`DEFAULT_STOP_HOTKEY`)
- **`Alt+Space`** — toggle microphone (`DEFAULT_MIC_HOTKEY`)
- **`Esc`** — terminate active task immediately, deny confirmation, or step back (`Panel → Pill → Orb`)
- **`F8`** — interrupt active action (physical `VK_F8`)

---

## Testing Guide

### Current Verification Status (2026-12-31)

- Phases 0–5 automated verification complete (direct `cargo.exe`, `-j 3`, `CARGO_TARGET_DIR=D:\Lenovo\Documents\aries-clean-release-build\target`, `rtk` bypassed).
- **Phase 0 baseline** ([analysis/baseline-2026-12-30.md](analysis/baseline-2026-12-30.md)): `1,821 passed / 25 failed / 12 ignored` (40 targets, 1 quarantined hang: `decision_wire_suite::m1_singleton_candidates_use_typed_score_and_resolved_target_skips_rerank`).
- **Phase 5 verified results** (Step 11a combined with post-fix Step 13b after `src/privacy_shield.rs:246-249` fix):
  - `cargo fmt --all -- --check`: exit `1` (`12.34s`, 126 files pre-existing backlog; `tests/fault_matrix_suite.rs` clean).
  - `cargo clippy --all-targets -j 3 -- -D warnings`: exit `0` (`94.38s`, **0 warnings**).
  - `cargo test --lib -j 3` (Step 13b): exit `0` (`115.54s`, **`852p / 0f / 5i`**).
  - `cargo test --test fault_matrix_suite -j 3`: exit `0` (`13.42s`, **`11p / 0f / 0i`**); `ui_boundary_suite`: exit `0` (`22.82s`, **`10p / 0f / 0i`**); `injection_suite` (Step 13c): exit `0` (`82.65s`, **`12p / 0f / 0i`**); `compound_stress_suite`: exit `0` (`67.18s`, **`6p / 0f / 1i`**); `control_suite`: exit `101` (`48.52s`, **`208p / 2f / 0i`**).
  - `cargo test --no-fail-fast -j 3` (Step 11a): exit `101` (`664.00s`, `1,942p / 17f / 12i`, 44 targets, 0 hangs); combined with Step 13b (`852p / 0f / 5i`): **`1,943 passed / 16 failed / 12 ignored`** (`0` lib failures, `0` hangs). Notable baseline wins: `surface_loopback_suite` `6f -> 0f`, `control_suite` `4f -> 2f`, `models_brain_suite` `3f -> 2f`. Remaining 16 failures are pre-existing baseline failures across 7 integration suites (`authority_suite` 2f, `brains_v04_suite` 2f, `control_suite` 2f, `decision_wire_suite` 1f + 1i quarantined hang, `issue1_gemini_suite` 6f, `models_brain_suite` 2f, `realtime_suite` 1f).
  - `cargo build --release -j 3` (Step 13d): exit `0` (`735.67s`, `release\aries.exe` = **`40,942,592` bytes**).
- Full per-suite breakdown and Manual/Gated checklist: [QA.md](QA.md).

### Automated / CI-Safe Tests (`FakeDesktop`)

These tests do **not** require API keys and do **not** move your real mouse or type on your real desktop:

```powershell
# Fast targeted unit tests
cargo test --lib -- control::permission
cargo test --lib -- privacy_shield::
cargo test --lib -- ui::

# Safety, boundary, coordinate, and fault-matrix suites
cargo test --test phase4_permissions_suite
cargo test --test ui_boundary_suite
cargo test --test injection_suite
cargo test --test coordinate_chain_suite
cargo test --test fault_matrix_suite
cargo test --test compound_stress_suite
cargo test --test host_suite

# control_suite (bypass rtk wrapper if installed)
cargo test --test control_suite --no-fail-fast -- --test-threads=8

# Remaining CI deterministic suites
cargo test --test phase6_mcp_improvements
cargo test --test phase6_split_text_repro
cargo test --test config_v04_suite
cargo test --test routing_suite

# Full suite (use --no-fail-fast to inspect all suites; add -j 3 if memory is tight)
cargo test --no-fail-fast
```

### Deferred Scope (Phase 3)

- Win32 background-input restoration and clipboard-preserving paste were deferred in Phase 3 and are not covered by the automated fault matrix.

### Manual / Gated Live Desktop & Provider Checks

The following **cannot** run in unattended CI and must be verified manually on Windows 11 with explicit user consent:

- Live click, typing, and stop verification on real desktop windows.
- `aries.exe ui` interactive smoke test (Orb / Pill / Panel / Main Window / Tray).
- Multi-DPI (`100%`, `125%`, `150%`, `200%`) and multi-monitor visual QA.
- Visual inspection of `WDA_EXCLUDEFROMCAPTURE` overlays (`Orb`, `Pill`, `Panel`, cursor overlay) over wallpaper (hidden from `BitBlt` captures).
- Real physical mouse/keyboard attestation (`Allow once`, `Enable Full`), hotkeys, and takeover via `src/control/physical_gate.rs`.
- Live `ConfirmPromptWindow` triggered via the in-process `UiOverlayBridge` (and `\\.\pipe\aries-confirm-<sid>` for daemon/CLI paths).
- Live AI provider calls, failover, and rate limits (Gemini HTTP/Live, OpenAI SIWC OAuth, OpenRouter, Groq, NVIDIA NIM, Ollama/LM Studio).
- Live microphone, VAD, TTS, and barge-in hardware checks.
- Live `WinRtOcr` accuracy on real Windows displays.
- Live UIA helper process tree cleanup on exit and crash.

See [QA.md](QA.md), [RELEASE_CHECKLIST.md](RELEASE_CHECKLIST.md), and [PROGRESS.md](../PROGRESS.md) for current manual test status and historical baseline details.

---

## Configuration & Local Data

- **Model catalog:** `config/models.toml` is compiled into the binary (`include_str!`). Placing an edited `config/models.toml` in the current working directory or beside `aries.exe` overrides the embedded copy at runtime. Current default `[routing]` selects `gemini-3.5-flash` (planner), `gemini-3.5-flash-lite` (fast), and `local` (decider).
- **TOML config template:** [aries.example.toml](../aries.example.toml) (used with `aries run --config <path>` or `%LOCALAPPDATA%\Aries\aries.toml`).
- **Environment template:** [.env.example](../.env.example) (optional; **Windows Credential Manager** is preferred for storing keys via `aries ui` → **Models** or `aries credential set <name> --stdin`).
- **Local runtime data:** `%LOCALAPPDATA%\Aries\` (preferences, 4-tier UI memory, private-ACL redacted `telemetry/action_log-*.jsonl`, `telemetry/request_trace-*.jsonl`, `telemetry/usage-*.jsonl`, pointer accuracy records, and `run/runtime.lock`).

---

## Debugging

- Set operational log level via `--log` (e.g., `aries --log debug,control=trace doctor --json`), `--log-format jsonl`, or `--log-file <PATH>`.
- Check `%LOCALAPPDATA%\Aries\telemetry\request_trace-YYYY-MM-DD.jsonl` and `action_log-YYYY-MM-DD.jsonl` for redacted stage timings and permission decisions.
- Never paste raw tokens, `.env`, or unredacted personal logs into issues or PRs.
- Debug builds support `ARIES_TEST_FAKE_DESKTOP` (`#[cfg(debug_assertions)]` only; excluded from release binaries).
- Set `ARIES_BACKGROUND_CLICK=0` (or `false`) to opt out of gated background UIA click dispatch.

---

## Common Build & Runtime Problems

| Problem | Cause & Fix |
| --- | --- |
| `failed to run rc.exe` during `build.rs` | Missing Windows SDK / MSVC Build Tools. Install *Desktop development with C++* and *Windows 11 SDK*, or run from a *Developer PowerShell for VS*. |
| Out of disk space during Cargo build | Set `$env:CARGO_TARGET_DIR` to a drive with sufficient free space (e.g. `D:\Lenovo\Documents\aries-clean-release-build\target`), check `Get-PSDrive`, and reuse one cache across builds. |
| Out of memory during Cargo build | Add `-j 3` to limit parallel compilation units. |
| `runtime.lock` error / `CODE=5` on launch | Only one acting Aries instance may hold `%LOCALAPPDATA%\Aries\run\runtime.lock` at a time. Check for an existing `aries.exe` (such as an MCP server launched by a coding agent) before starting a second acting instance. |
| Elevated window / UAC access denied (`os error 5`) | Aries runs non-elevated; Windows UIPI blocks input to elevated/admin windows. This is expected and reported plainly without retrying. |
| `Alt+A` / `Alt+S` / `Alt+Space` conflict | Another app registered that global hotkey. Close the conflicting app or customize the command bar hotkey in Settings. |
| Blank window after external `ShowWindow` on closed UI | Re-open Aries via the tray icon (**Open Aries**) or launch `aries.exe ui` again (single-instance guard signals the Slint event loop to show safely). |
| Slow build when switching worktrees or profiles | Changing profiles (`dev`/`release`/`dist`) or flags like `CARGO_PROFILE_TEST_DEBUG=0` triggers recompilation. Stick to one `CARGO_TARGET_DIR` and profile while iterating. |
