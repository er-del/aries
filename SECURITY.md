# Security Policy

## Supported versions

Aries is pre-release. Security fixes target the current development branch; older commits have no separate support commitment.

## Reporting a vulnerability

Private vulnerability reporting is enabled and verified for this repository. Submit a report through the [GitHub private advisory form](https://github.com/er-del/aries/security/advisories/new).

Do not post vulnerability details, exploit payloads, credentials or private logs in public issues, pull requests or discussions.

In your private report, include:

- Aries version or commit and Windows version/build
- Affected component and expected impact
- Minimal reproduction steps using a safe local or synthetic target
- Relevant redacted logs, with keys, tokens, passwords and private screen content removed

Allow time for investigation and coordinated disclosure. The maintainer can discuss credit with you after triage.

## Scope and limitations

Areas of interest include permission and mode escalation (`src/control/`), physical input checks, desktop and subprocess boundaries (`src/desktop/`, `src/subprocess/`), credentials and authentication (`src/config/`, `src/models/siwc_auth.rs`), privacy and logs (`src/privacy_shield.rs`, `src/telemetry/`), MCP and confirmation handling (`src/mcp.rs`, `src/overlay/confirm_pipe.rs`), and packaging and updates (`scripts/`, `.github/workflows/`, `src/update.rs`).

Ask mode is the default. Full mode requires explicit local authorization and skips confirmations; untrusted text can still influence a model. Hard blocks and preflight remain applicable. Aries cannot protect against a malicious process with the same user privileges or an administrator who can modify the installation. Windows UIPI limits automation of elevated windows. Signed automatic updates are disabled.
