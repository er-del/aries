# Aries

<p align="center">
  <img src="docs/media/Aries_thumbnail_landscape_1920x1080.jpg" alt="Aries — Local-first Windows 11 desktop agent" width="100%" />
</p>

<p align="center">
  <strong>Fast, local-first Windows 11 (x64) desktop agent written in pure Rust.</strong><br/>
  Type a request and Aries observes, plans, acts, and verifies on your desktop while keeping you in full control.
</p>

---

## Showcase

| Say the outcome | It asks first | Point with your voice |
| :---: | :---: | :---: |
| ![Say the outcome](<docs/media/Say the outcome@2x.png>) | ![It asks first](<docs/media/It asks first@2x.png>) | ![Point with your voice](<docs/media/Point with your voice@2x.png>) |

### Floating Command Surface (Orb → Pill → Panel)

Aries floats as a frameless, per-pixel transparent, always-on-top Win32 layered surface (`WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW`) rendered with `tiny-skia` and `cosmic-text`. It stays out of screen captures (`WDA_EXCLUDEFROMCAPTURE`), respects reduced-motion settings, never opens on hover, and expands smoothly from the anchored Orb.

| Orb (Acting) | Pill (Dark) | Pill (Ask First) |
| :---: | :---: | :---: |
| ![Aries Orb](docs/media/surface/orb_hover_acting.png) | ![Aries Pill Dark](docs/media/surface/pill_idle_dark.png) | ![Aries Pill Ask First](docs/media/surface/pill_confirm_dark.png) |

| Panel (Dark) | Panel (Light) |
| :---: | :---: |
| ![Aries Panel Dark](docs/media/surface/panel_dark.png) | ![Aries Panel Light](docs/media/surface/panel_light.png) |

### Main Window

| Home | Models | Memory | Activity |
| :---: | :---: | :---: | :---: |
| ![Home](docs/screenshots/main_window/home_light.png) | ![Models](docs/screenshots/main_window/models_light.png) | ![Memory](docs/screenshots/main_window/memory_dark.png) | ![Activity](docs/screenshots/main_window/activity_light.png) |

---

## Core features

- **Direct-first agent loop & 4-tier UI memory:** tries Windows API calls and shortcuts first, then saved UI Automation selectors, then relative saved positions, and calls an AI model only when needed—saving verified actions locally in `%LOCALAPPDATA%\Aries` so repeats cost zero model calls.
- **Native Orb → Pill → Panel surface:** single fixed-size layered canvas with 200 ms cubic morphing, cobalt/ice glass styling (light & dark), single-line scrolling input with strict clipping, anchored drag without side-flipping, and quick access to recent requests and theme switching.
- **Ask / Full permission modes:** defaults to **Ask** (confirms sending, deleting, paying, credentials, installing, shell commands, and system settings; refuses password-field typing). **Full** mode skips confirmations and can only be enabled inside the local Aries window (`Settings -> Permission mode`). The floating surface and tray only ever offer **Switch to Ask**, never **Switch to Full**.
- **Cancelable Ask First action ring & universal cursor:** clear visual indicator with trail/highlight and a countdown ring that cancels immediately on a second click, `Esc`, or voice phrase.
- **Hard blocks in both modes:** blocks download-piped-into-shell commands, self-window control, own-hotkey spoofing, and mode-escalation attempts. Only human keyboard submissions are accepted.
- **Multitasking & instant stop:** Stop button, one press of `Esc`, or `Ctrl+Alt+S` always ends a task immediately and releases held inputs. Optional **Mouse also pauses** and **Keyboard also pauses** default to **off**, with automatic `"Waiting for you"` protection. `F8` always interrupts a running action, even with keyboard pausing off.
- **Smart open-app reuse:** reuses already-open browsers (new tab) and editors/docs (new tab/document) instead of spawning duplicate windows.
- **Multi-provider & Credential Manager:** supports Google Gemini, OpenRouter, Groq, Cloudflare Workers AI, NVIDIA NIM, OpenAI, Anthropic, DeepSeek, custom OpenAI-compatible URLs, and local Ollama / LM Studio. API keys are stored in **Windows Credential Manager** (never logged).
- **MCP server & host delegation:** `aries mcp` serves 7 JSON-RPC tools over stdio—including `consult_host_agent`—so coding agents (Antigravity, Claude Code, Codex, Cursor, OpenCode, GitHub Copilot CLI) can observe and act through Aries's same permission gate.

---

## Quick start

```powershell
# Copy the environment template (optional; keys are normally stored in Credential Manager)
Copy-Item .env.example .env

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

### Surface controls

| Control | Action |
| --- | --- |
| Hover Orb | Subtle glow only (never auto-opens) |
| Click Orb | Morph to Pill & focus input |
| Drag Orb / Pill (`> 4 px`) | Move & persist position without flipping sides |
| `Esc` | Stop when running, deny when confirming, or step back (`Panel → Pill → Orb`) |
| `Ctrl+Alt+S` | Global emergency stop (releases held inputs) |
| Panel chevron | Toggle between Pill and Panel (theme, recents, `Switch to Ask`) |

---

## Requirements

- **OS:** Windows 11 (x64)
- **Toolchain:** Rust (stable MSVC toolchain)
- **UI & rendering:** Slint 1.19, `tiny-skia` 0.12, `cosmic-text` 0.19, native Win32 (`windows-sys`)

## Documentation

| Document | Contents |
| --- | --- |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | System architecture, 4-tier UI memory algorithm, permission gate, and control/stop state machine |
| [docs/MCP.md](docs/MCP.md) | All 7 MCP tools, `consult_host_agent` delegation sequence, error codes, and host setup |
| [skills/aries/SKILL.md](skills/aries/SKILL.md) | Agent skill for readiness checks, safe MCP connection, and Aries safety rules |
| [BENCHMARKS.md](BENCHMARKS.md) | Release build timings, memory, and CPU measurements |
| [PROGRESS.md](PROGRESS.md) | Phase-by-phase status, verification results, and open items |
| [docs/QA.md](docs/QA.md) | Live desktop QA findings and manual test checklist |
| [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) | Copyright notices and license attributions |

## License & notices

See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for third-party copyright notices and license attributions.
