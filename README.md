# Aries

**Aries** is a fast, local-first **Windows 11 (x64)** desktop agent written in pure Rust (Slint UI + native Win32 layered surfaces). Type a request and Aries observes, plans, acts, and verifies on your desktop while keeping you in full control.

## Quick start

```powershell
# Build (release)
cargo build --release

# Open the desktop app (Main Window + floating Orb/Pill/Panel + tray icon)
.\target\release\aries.exe ui

# Check desktop, display, elevation/UAC, and provider readiness
.\target\release\aries.exe doctor --json

# Run a standalone text-only session
.\target\release\aries.exe run --text-only

# Print the stdio MCP config for coding agents
.\target\release\aries.exe mcp --print-config
```

## Core features

- **Direct-first agent loop & 4-tier UI memory:** tries Windows API calls/shortcuts first, then saved UI Automation selectors, then relative saved positions, and calls an AI model only when needed—saving verified actions locally in `%LOCALAPPDATA%\Aries` so repeats cost zero model calls.
- **Ask / Full permission modes:** defaults to **Ask** (confirms sending, deleting, paying, credentials, installing, shell commands, and system settings; refuses password-field typing). **Full** mode skips confirmations and can only be enabled by you inside the local Aries window (`Settings -> Permission mode`).
- **Hard blocks in both modes:** blocks download-piped-into-shell commands, self-window control, and mode-escalation attempts.
- **Multitasking & instant stop:** Stop button, one press of `Esc`, or `Ctrl+Alt+S` always ends a task immediately and releases held inputs. Under `Settings -> What interrupts Aries`, optional **Mouse also pauses** and **Keyboard also pauses** default to **off**, with automatic `"Waiting for you"` protection.
- **Smart open-app reuse:** reuses already-open browsers (new tab) and editors/docs (new tab/document) instead of spawning duplicate windows.
- **Multi-provider & Credential Manager:** supports Google Gemini, OpenRouter, Groq, Cloudflare Workers AI, NVIDIA NIM, OpenAI, Anthropic, DeepSeek, custom OpenAI-compatible URLs, and local Ollama / LM Studio. API keys are stored in **Windows Credential Manager** (never logged).
- **MCP server & host delegation:** `aries mcp` serves 7 JSON-RPC tools over stdio—including `consult_host_agent`—so coding agents (Antigravity, Claude Code, Codex, Cursor, OpenCode, GitHub Copilot CLI) can observe and act through Aries's same permission gate.

## Documentation

| Document | Contents |
| --- | --- |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | System architecture, 4-tier UI memory algorithm, permission gate, and control/stop state machine (with Mermaid diagrams) |
| [docs/MCP.md](docs/MCP.md) | All 7 MCP tools, `consult_host_agent` delegation sequence, error codes, and host setup |
| [skills/aries/SKILL.md](skills/aries/SKILL.md) | Agent skill for readiness checks, safe MCP connection, and Aries safety rules |
| [BENCHMARKS.md](BENCHMARKS.md) | Release build timings, memory, and CPU measurements |
| [PROGRESS.md](PROGRESS.md) | Phase-by-phase status, verification results, and open items |
| [docs/QA.md](docs/QA.md) | Live desktop QA findings and manual test checklist |
| [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) | Copyright notices and license attributions |

## Screenshots

| Home | Models | Memory | Activity |
| --- | --- | --- | --- |
| ![Home](docs/screenshots/main_window/home_light.png) | ![Models](docs/screenshots/main_window/models_light.png) | ![Memory](docs/screenshots/main_window/memory_dark.png) | ![Activity](docs/screenshots/main_window/activity_light.png) |
