# Aries

Aries is a Windows 11 desktop AI agent written in Rust. It provides a desktop interface, a guarded execution runtime and an MCP server for coding agents.

**Status:** Pre-release (0.1.0). Windows x64 is the primary target. Automated tests cover parts of the control and permission paths; live desktop, provider, voice and clean-install behavior still need separate verification. See [PROGRESS.md](PROGRESS.md) and [the QA notes](docs/QA.md) for recorded results and limits.

## Build and start

Install:

- Windows 11 x64 and Git
- Rust 1.89 or newer with the MSVC toolchain
- Visual Studio Build Tools with Desktop development with C++ and the Windows SDK (`rc.exe`)

From PowerShell in the repository:

```powershell
git clone https://github.com/er-del/aries.git
cd aries
cargo build --locked --release
.\target\release\aries.exe ui
```

If `CARGO_TARGET_DIR` is set, use `$env:CARGO_TARGET_DIR\release\aries.exe` instead of the default path. Builds can require substantial disk space. Run as a standard user.

Other useful commands:

```powershell
.\target\release\aries.exe doctor --json
.\target\release\aries.exe run --text-only
.\target\release\aries.exe mcp --print-config
```

## Providers and privacy

Use setup or the Models settings to configure a provider. Local options include Ollama and LM Studio; hosted providers require their own credentials and may receive prompts and screen data. Review the selected route and its privacy settings before use. Windows Credential Manager is the normal store for keys; the runtime also supports environment variables and a legacy local credentials file. Never put secrets in the repository.

The catalog is in [config/models.toml](config/models.toml); [aries.example.toml](aries.example.toml) shows configuration options. Speech recognition requires local model files for the local speech path. Live voice and provider connections need their own setup and verification.

## Permissions and limitations

- Ask mode is the default. Risky actions may require confirmation; Full mode skips confirmations and requires explicit local authorization. Hard blocks and preflight checks still apply.
- Screen and model text can be untrusted. Review requested actions and use Stop if a task behaves unexpectedly.
- Windows prevents ordinary non-elevated automation of elevated or UAC windows. Capture exclusion, physical input, multiple displays and DPI behavior require live checks.
- Signed automatic updates are disabled. Portable packaging and an Inno Setup definition exist; signing and clean-PC validation remain release tasks.

## Development

The Rust control host routes actions through the owner, permission checks and desktop preflight. Slint provides the desktop interface; Win32 handles native Windows integration. The MCP server exposes the guarded runtime to coding agents.

See [CONTRIBUTING.md](CONTRIBUTING.md) for validation commands, [incremental validation](docs/DEVELOPMENT.md#incremental-validation) for the local script and cache, and [docs/MCP.md](docs/MCP.md) for MCP setup. Report security issues through the private channel in [SECURITY.md](SECURITY.md).

## License

Aries is licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE). See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for dependency notices, including Slint licensing terms.
