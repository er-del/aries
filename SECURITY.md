# Security Policy

## Supported Versions

Aries is currently pre-release (`0.1.0`) and actively developed on `master`. Security fixes are applied to the latest state of the default branch until tagged releases begin.

| Version | Supported |
| --- | --- |
| `master` / latest `0.1.x` pre-release | Yes |
| Older commits | Please update to latest `master` |

---

## Reporting a Vulnerability

**Please do NOT report security vulnerabilities through public GitHub issues, pull requests, or discussions.**

Use GitHub's **Private Vulnerability Reporting** on this repository:

- Navigate to [https://github.com/er-del/aries/security/advisories/new](https://github.com/er-del/aries/security/advisories/new) and submit a private advisory.

*(Maintainer note: ensure **Private vulnerability reporting** is enabled in GitHub repository **Settings → Code security** so reporters can submit advisories directly.)*

### What to include in your report

To help reproduce and resolve the issue quickly, please include:

- Aries version or Git commit hash
- Windows version and build number (and whether running standard user or elevated)
- Affected component (see scope below)
- Clear step-by-step reproduction instructions (using a safe local/synthetic test target, never someone else's accounts or systems)
- Impact assessment (what an attacker could bypass, execute, or exfiltrate)
- Relevant **redacted** log snippets (never real API keys, OAuth tokens, passwords, or private screenshots)

### What NOT to disclose publicly

Do not publish working exploits, bypass payloads, private user logs, exposed API keys, or unpatched vulnerabilities before a fix is released and the maintainer coordinates disclosure.

---

## Aries Security Scope

Because Aries automates the desktop and integrates with AI providers and coding agents, security reports involving the following areas are especially valuable:

1. **Permission gate & mode escalation (`src/control/permission.rs`, `src/control/owner/admission.rs`):** bypassing Ask-mode confirmations, forging `FullModeToken`, escalating from CLI/config/model/MCP/screen text to `Full` mode, or circumventing hard blocks (download-piped-into-shell, own-window control, mode-escalation phrases, including split payloads).
2. **Physical input attestation (`src/control/physical_gate.rs`):** approving `Allow once` or `Enable Full` via synthetic/injected input (`SendInput`) instead of physical hardware input.
3. **Credentials & authentication (`src/config/credman.rs`, `src/models/siwc_auth.rs`):** exposing, mishandling, or failing to revoke API keys or OpenAI SIWC OAuth tokens stored in Windows Credential Manager; PKCE/JWKS/loopback callback vulnerabilities.
4. **Privacy Shield & local logs (`src/privacy_shield.rs`, `src/telemetry/{action_log,trace}.rs`, `src/diagnostics_export.rs`):** secret leakage into JSONL logs, traces, stderr, or exports; bypassing password-field refusal or sensitive-app/domain protection.
5. **MCP server & confirmation pipe (`src/mcp.rs`, `src/delegation.rs`, `src/overlay/confirm_pipe.rs`):** unauthorized access to `\\.\pipe\aries-confirm-<sid>`, bypassing unknown-field rejection (`-32602`), prompt-injection escalation from `untrusted_screen_text`, or bypassing the permission gate via `desktop_act`, `consult_host_agent`, or `run_command`.
6. **Desktop automation & subprocess execution (`src/desktop/win32/`, `src/subprocess/`):** unintended command execution, unsafe shell quoting, symlink/ACL issues in `%LOCALAPPDATA%\Aries`, or failing to release held inputs on stop.
7. **Supply chain & updates (`src/update.rs`, `scripts/`, `.github/workflows/`):** integrity or signature bypasses in packaging/update flows.

---

## Response Expectations

Aries is currently maintained by a solo developer:

- We aim to acknowledge reports as promptly as possible via the GitHub Security Advisory thread.
- Validated reports will be triaged, patched, covered by regression tests, and credited in `CHANGELOG.md` if you wish.
- Please allow reasonable time for investigation and coordinated disclosure before sharing details publicly.

## Security Design Notes

A few intentional limitations to keep in mind when evaluating reports:

- **Full mode** (when explicitly enabled by the local user in memory via `Settings → Permission mode`) skips confirmation prompts by design; prompt injection within allowed categories is a known risk of Full mode.
- **Same-user malware / local admin:** Aries cannot protect against a malicious process already running with the same user privileges or administrator rights that directly modifies Credential Manager, calls Win32 APIs, or tampers with the binary.
- **Windows UIPI:** Aries runs non-elevated and cannot automate elevated/UAC windows.
