# Aries Public Release Checklist & Packaging Plan

Status: **Planning / Preparation** (items marked *Untested* have not been run on a clean PC yet).

## 1. Per-User Installer (No Admin Rights)
- Target install directory: `%LOCALAPPDATA%\Programs\Aries\` (per-user, zero UAC prompt).
- Data directory: `%LOCALAPPDATA%\Aries\` (private ACL: `telemetry/`, `ui_memory.json`, `preferences.json`).
- Recommended packaging: Inno Setup (`PrivilegesRequired=lowest`) or WiX v4 per-user MSI (`InstallScope="perUser"`).
- **Clean uninstall checklist:**
  - Stop running `aries.exe` / `aries.exe mcp` / tray icon.
  - Remove `%LOCALAPPDATA%\Programs\Aries\`, Start Menu shortcut, and optional HKCU Run entry.
  - Prompt user before deleting `%LOCALAPPDATA%\Aries\` and Windows Credential Manager entries (`aries/*`).

## 2. Signed Auto-Update Support *(Planned)*
- Fetch release manifest (`version`, `url`, `sha256`, `signature`).
- Verify HTTPS TLS, SHA-256 digest, **and** Authenticode signature (`WinVerifyTrust`) before replacing the binary.
- Never replace a running executable in place without staging & atomic swap on restart.

## 3. Code Signing Preparation *(No purchase made)*
- Obtain an OV/EV Windows code-signing certificate (e.g., Azure Trusted Signing or CA certificate).
- Signing command template (CI or release machine):
  ```powershell
  signtool sign /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 /a .\target\release\aries.exe
  signtool verify /pa /v .\target\release\aries.exe
  ```

## 4. Slint License & Attribution
- Aries uses `slint` `1.19.1` under `LicenseRef-Slint-Royalty-free-2.0`.
- Keep **Built with Slint** visible in Settings / About (`ui/main_window.slint`) and retain `THIRD_PARTY_NOTICES.md`, `LICENSE-MIT`, `LICENSE-APACHE`, `aries.example.toml`, and SHA-256 checksums in every release package (`scripts/package-release.ps1`).
- Check commercial distribution terms at https://slint.dev/licensing before publishing paid builds.

## 5. Privacy & Diagnostics
- First-run setup includes explicit **hosted-screenshot consent** (`src/ui/setup.rs`); declining runs in local/UIA text-only mode.
- Redacted diagnostics export (`src/diagnostics_export.rs` implemented; Settings UI button still planned): bundle `aries doctor --json` + latest redacted `request_trace-*.jsonl` + `action_log-*.jsonl` (never API keys, passwords, typed text, or screen content).

## 6. Required Pre-Release Clean-PC Test Matrix *(Untested)*
- [ ] Clean Windows 11 x64 PC (no Rust toolchain installed)
- [ ] Standard (non-administrator) Windows account
- [ ] Display scaling: 100%, 125%, 150%, 200%
- [ ] Dual monitors (different DPI, Orb expanding inward near screen edges)
- [ ] Light and Dark Windows themes (Main Window, Orb/Pill/Panel, Confirm Prompt)
- [ ] Non-English OS display language (e.g., Spanish, French, German, Hindi, Japanese)
- [ ] Clean install → first-run wizard (local-only mode) → uninstall
- [ ] MCP connection & confirmation pipe with Ask mode (`Allow once` / `Deny` / `Esc` / 30 s timeout)
- [ ] Full mode resets to Ask on restart (stored CredMan value ignored & deleted)
