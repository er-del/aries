<p align="center">
  <img src="assets/aries.svg" alt="Aries logo" width="64" height="64" />
</p>

<h1 align="center">Aries</h1>

<p align="center">
  <strong>A local-first Windows 11 AI desktop agent built in pure Rust.</strong><br/>
  It combines native desktop automation, a permission-controlled execution runtime, 4-tier UI memory, and MCP integration in one floating desktop experience.
</p>

<p align="center">
  <a href="LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg" alt="License: MIT OR Apache-2.0" /></a>
  <a href="https://github.com/er-del/aries/actions/workflows/ci.yml"><img src="https://img.shields.io/badge/platform-Windows%2011%20(x64)-0078D4.svg" alt="Platform: Windows 11 x64" /></a>
  <img src="https://img.shields.io/badge/rust-%3E%3D%201.89-orange.svg" alt="Rust >= 1.89" />
  <img src="https://img.shields.io/badge/status-pre--release%200.1.0-yellow.svg" alt="Status: pre-release 0.1.0" />
</p>

<p align="center">
  <a href="#installation">Install &amp; Build</a> ·
  <a href="#contribute">Contribute</a> ·
  <a href="docs/ARCHITECTURE.md">Architecture</a> ·
  <a href="docs/MCP.md">MCP (12 Tools)</a> ·
  <a href="docs/CONTRIBUTOR_ROADMAP.md">Roadmap</a> ·
  <a href="docs/QA.md">QA Status</a>
</p>

<p align="center">
  <img src="docs/media/Aries_thumbnail_landscape_1920x1080.jpg" alt="Aries — Local-first Windows 11 desktop agent" width="100%" />
</p>

---

## Contribute

Aries is an actively developed, solo-maintained open-source project looking for contributors in **Rust, Slint UI, Win32/UI Automation, MCP integrations, testing, QA, accessibility, and documentation**.

- **[CONTRIBUTING.md](CONTRIBUTING.md)** — Setup, workflow, code standards, and PR checklist.
- **[Good First Issues](https://github.com/er-del/aries/labels/good%20first%20issue)** · **[Help Wanted](https://github.com/er-del/aries/labels/help%20wanted)** — Starter and priority tasks.
- **[Contributor Roadmap](docs/CONTRIBUTOR_ROADMAP.md)** — Curated Beginner, Intermediate, and Advanced opportunities.
- **[Questions & Discussions](SUPPORT.md)** — Where to ask for help *(GitHub Discussions planned; use `question` issues meanwhile)*.

---

## Showcase

| Say the outcome | It asks first | Point with your voice |
| :---: | :---: | :---: |
| ![Say the outcome](<docs/media/Say the outcome@2x.png>) | ![It asks first](<docs/media/It asks first@2x.png>) | ![Point with your voice](<docs/media/Point with your voice@2x.png>) |

**Intro video:** [`docs/media/Aries_intro_landscape_1920x1080.mp4`](docs/media/Aries_intro_landscape_1920x1080.mp4) (1080p landscape overview).

> **Note:** Previous floating-surface PNG captures under `docs/media/surface/` are not present in this working tree and were removed to avoid broken links. Fresh captures of the `38×38` constellation Orb, `364×42` obsidian Pill, and `332 px` Panel are welcome as contributions!

---

## Key Features

### Native Windows Desktop Experience
- Pure **Rust + Slint + Win32** single binary — **no Electron, Node.js, Python, or webview runtime**.
- Excludes its own overlay windows from screenshots (`WDA_EXCLUDEFROMCAPTURE`), respects Windows reduced-motion (`SPI_GETCLIENTAREAANIMATION`) and high-contrast settings, and reuses open browsers/editors instead of spawning duplicate windows.
- Recorded Phase 5 release measurements ([BENCHMARKS.md](BENCHMARKS.md)): `45.4 ms` cold start (`--version` p50), `30.57 MiB` release binary, `29.93–31.74 MB` idle RAM, `0.00%–0.78%` idle CPU.

### Floating Orb, Pill & Panel
- Single frameless, always-on-top, per-pixel transparent Win32 layered surface (`WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW`) rendered with `tiny-skia` and `cosmic-text`.
- Morphs between the **`38×38` constellation Orb**, **`364×42` obsidian Pill**, and **`332 px`-tall Panel** (anchored drag, expands inward near screen edges, never opens on hover).
- Separate click-through **`Aries.Cursor`** overlay rendered from Aries' SVG cursor assets via `resvg`.

### Permission-Controlled Execution
- Always starts in **Ask mode** (confirms sending, deleting, paying, credentials, installing, shell commands, and system settings; refuses typing into password fields).
- **Full mode** skips confirmations and lives **in memory only** per process run — it can only be enabled inside the local Aries window (`Settings → Permission mode`). CLI, config files, screen text, models, and MCP cannot escalate mode.
- **Physical-input attestation** (`src/control/physical_gate.rs`) ensures only real hardware clicks/keypresses can confirm `Allow once` or `Enable Full`.
- **Hard blocks in both modes:** download-piped-into-shell commands, own-window control, own-hotkey spoofing, and mode-escalation phrases (including split payloads).
- **Instant stop:** `Stop` button, single `Esc`, `Alt+S`, or `Ctrl+Alt+S` terminates immediately and releases held inputs; `F8` interrupts an active action.

### 4-Tier UI Memory & Instant Commands
- Resolves requests strictly from fastest/cheapest to most expensive:
  1. Direct Win32 API / shortcut / instant command (**0 model calls**)
  2. Saved UI Automation selector (**0 model calls**)
  3. Saved relative position with visual verification (**0 model calls**)
  4. AI model fallback (saves verified non-password actions atomically to `%LOCALAPPDATA%\Aries`)
- Includes `LoopTracker` cycle/failure detection and `repair_tool_args` in `src/control/autonomy.rs`.

### Multiple Model Providers & Local-First Privacy
- Data-driven catalog in [config/models.toml](config/models.toml) (embedded via `include_str!`, overridable on disk):
  - **Hosted:** Free API key tier — Google Gemini (HTTP), OpenRouter (`:free` only), Groq (LLM only), Cloudflare Workers AI, NVIDIA NIM; opt-in **Gemini Live** (off by default, `"Audio is sent to Google"`); **ChatGPT Plus/Pro (official SIWC OAuth + PKCE, `chatgpt.tokens.use.direct`)**; and **Anthropic Claude** (`"Paid API key required"` exception). Local LLMs: Ollama and LM Studio. STT is **local-only** in-process `sherpa-onnx` (**Parakeet v2** default; zero cloud STT fallback).
  - **Local (offline):** Ollama and LM Studio (never fail over to hosted providers without consent).
  - **Helper decision models:** built-in local offline decider, Gemini Decision, TypeSafe JEV, OpenRouter JEV, OpenAI Decisions, and Ollama Decision.
- **Privacy Shield** (`src/privacy_shield.rs`) flags sensitive apps/domains and redacts secrets; API keys live in **Windows Credential Manager** (never logged).
- Today's request/token/cost usage and free-tier quota tracking in `src/ui/quota_vm.rs`.

### MCP Integration (12 Tools)
- `aries mcp` runs a line-delimited JSON-RPC 2.0 server over stdio exposing **12 tools**: `desktop_observe`, `desktop_act`, `overlay_annotate`, `session_status`, `session_resume`, `session_stop`, `consult_host_agent`, `list_windows`, `find_element`, `read_text`, `wait_for`, and `run_command`.
- Risky MCP actions open Aries' local `ConfirmPromptWindow` over `\\.\pipe\aries-confirm-<sid>` (fail-closed if no UI is running).
- Built-in non-destructive registration via `aries connect <antigravity|claude-code|cursor|codex|opencode|github-copilot>`.
- See [docs/MCP.md](docs/MCP.md) and [skills/aries/SKILL.md](skills/aries/SKILL.md).

### Diagnostics & Monitoring
- `aries doctor --json` and `aries self-check --json` provide plain-English readiness checks (keys, provider reachability, display capture, elevation/UIPI).
- Private-ACL redacted JSONL logs in `%LOCALAPPDATA%\Aries\telemetry\` (`action_log-*.jsonl`, `request_trace-*.jsonl`, `usage-*.jsonl`).
- Library module `src/diagnostics_export.rs` builds redacted support bundles (Settings UI button planned).

---

## Technology Stack

| Layer | Technology |
| --- | --- |
| Language & Runtime | Rust (`>= 1.89`, Edition 2024), `tokio` async runtime |
| Desktop UI | Slint `1.19.1` (`backend-winit`, `renderer-software`, `accessibility`) |
| Floating Surface & Vector Rendering | Win32 layered windows, `tiny-skia`, `cosmic-text`, `resvg`, `image` |
| Platform Integration | `windows` `0.62` (UI Automation / COM), `windows-sys` `0.101` (Win32, DWM, GDI, CredMan, Job Objects, Pipes, `SendInput`), `cpal` (audio) |
| Networking & Crypto | `reqwest` + `rustls`, `tokio-tungstenite`, `ring` (SIWC JWKS/PKCE verification), `zeroize` |
| CLI, Config & Telemetry | `clap`, `serde`, `toml`/`toml_edit`, `tracing`, `thiserror` |

---

## Installation

> Aries has not yet published a tagged GitHub release binary. Build from source below (portable ZIP packaging via `scripts/package-release.ps1` and Inno Setup via `packaging/aries.iss` are included for releases).

### Prerequisites

- **OS:** Windows 11 (x64)
- **Rust:** Stable MSVC toolchain **`>= 1.89`** (`x86_64-pc-windows-msvc`) via [rustup.rs](https://rustup.rs/)
- **Native Build Tools:** Visual Studio Build Tools with **Desktop development with C++** and **Windows 11 SDK** (provides `rc.exe`, required by `build.rs`)
- **Git** for Windows

### Build & Run

```powershell
git clone https://github.com/er-del/aries.git
cd aries

# Optional: reuse a target directory on another drive to save C: space
# $env:CARGO_TARGET_DIR = "D:\aries-target"

# Build release binary
cargo build --release

# Launch Aries (Main Window + floating Orb/Pill/Panel + tray icon)
.\target\release\aries.exe ui

# Check desktop, display, elevation/UIPI, and provider readiness
.\target\release\aries.exe doctor --json

# Standalone text-only CLI session
.\target\release\aries.exe run --text-only

# Print stdio MCP config for coding agents
.\target\release\aries.exe mcp --print-config
```

### Configuring AI Providers

- **Recommended:** Open `aries ui` → **Models** (or the Setup Wizard) to save API keys directly into **Windows Credential Manager**, use **Continue with ChatGPT** (SIWC), or connect local **Ollama** / **LM Studio**.
- **CLI alternative:** pipe a key via `aries credential set <NAME> --stdin` (never pass secrets as CLI arguments or paste them into chat).
- **Optional config file:** copy [aries.example.toml](aries.example.toml) or [.env.example](.env.example) as a starting point. See [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) for details.

### Troubleshooting

- **`failed to run rc.exe`:** install *Desktop development with C++* and *Windows 11 SDK*, or run inside *Developer PowerShell for VS*.
- **Out of disk space:** set `$env:CARGO_TARGET_DIR` to a drive with more free space and build with `-j 2`.
- **Elevated / UAC windows (`os error 5`):** Aries runs non-elevated; Windows UIPI blocks input to admin/UAC windows by design.
- **`runtime.lock` / `CODE=5`:** close any existing acting `aries.exe` process before starting a second instance.

More troubleshooting tips live in [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md).

### Default Controls & Hotkeys

| Control | Action |
| --- | --- |
| `Alt+A` | Open / focus the floating Pill command bar |
| `Alt+S` (or `Ctrl+Alt+S`) | Global emergency stop (releases held inputs) |
| `Alt+Space` | Toggle microphone |
| `Esc` | Stop when running, deny when confirming, or step back (`Panel → Pill → Orb`) |
| `F8` | Interrupt active action (even with keyboard pause off) |
| Hover Orb | Subtle glow only (never auto-opens) |
| Click Orb | Morph to Pill & focus input |
| Drag Orb / Pill (`> 4 px`) | Move & persist position without flipping sides |

---

## Project Maturity

Aries is **pre-release (`0.1.0`)**. Not every implemented module has been verified live on a clean Windows 11 PC. See [docs/QA.md](docs/QA.md) and [PROGRESS.md](PROGRESS.md) for full honesty notes.

| Maturity | Areas |
| --- | --- |
| **Stable & tested** | Permission gate & hard blocks (`phase4_permissions_suite`), split-text MCP safety (`phase6_split_text_repro`), Credential Manager key storage, instant command grammar, `FakeDesktop` test architecture, core Win32 own-window guard |
| **Implemented, needs more live validation** | `38×38` constellation Orb / `364×42` Pill / Panel visual QA over wallpaper, `Aries.Cursor` glide & ripple, OpenAI SIWC end-to-end browser sign-in, Provider Quota card, `LoopTracker` live multi-step runs, MCP confirmation pipe live click, `100%–200%` DPI & multi-monitor scaling, clean non-admin PC test matrix |
| **Experimental / In progress** | Live voice / microphone pipeline (Phase 7), Benson UI extras (`bubble_win32.rs` live loop, `LocalScheduler` firing tick, `UpdateCard`), `ElementCache` / `verify_by_event` live UIA wiring, `ReplanGuard` inline enforcement, dynamic `RoutingProfiles` switching |
| **Planned** | Tagged GitHub release binaries & code signing, Settings → About **Export redacted diagnostics** button, signed auto-updates, reconciling legacy Phase 5.4 test assertions listed in `PROGRESS.md` |

---

## Documentation

| Document | Contents |
| --- | --- |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | System architecture, 4-tier UI memory, permission gate, and hotkeys |
| [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) | Build setup, repo layout, testing, debugging, and troubleshooting |
| [docs/MCP.md](docs/MCP.md) | All 12 MCP tools, `consult_host_agent` flow, error codes, and host setup |
| [docs/CONTRIBUTOR_ROADMAP.md](docs/CONTRIBUTOR_ROADMAP.md) | Beginner, Intermediate, and Advanced contributor tasks |
| [docs/QA.md](docs/QA.md) | Live desktop QA report and update notice |
| [docs/RELEASE_CHECKLIST.md](docs/RELEASE_CHECKLIST.md) | Packaging, signing, Slint attribution, and clean-PC test matrix |
| [skills/aries/SKILL.md](skills/aries/SKILL.md) | Agent skill for readiness checks and safe MCP connection |
| [BENCHMARKS.md](BENCHMARKS.md) | Recorded Phase 5 release timings, memory, and CPU |
| [PROGRESS.md](PROGRESS.md) | Phase-by-phase engineering log, known test failures, and open items |
| [CHANGELOG.md](CHANGELOG.md) | Unreleased changes in Keep a Changelog format |
| [CONTRIBUTING.md](CONTRIBUTING.md) | How to contribute to Aries |
| [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) | Community behavior standards |
| [SECURITY.md](SECURITY.md) | Responsible vulnerability reporting |
| [SUPPORT.md](SUPPORT.md) | Where to ask questions and get help |

---

## License & Attributions

Original Aries code and original vector assets are dual-licensed under **MIT OR Apache-2.0**:

- [LICENSE-MIT](LICENSE-MIT)
- [LICENSE-APACHE](LICENSE-APACHE)

Aries adapts code, patterns, and icons from open-source projects (including DeskDive, Freefall, Benson, `rust-ui/ui`, and Lucide) and links **Slint `1.19.1`** (`LicenseRef-Slint-Royalty-free-2.0`). See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for full copyright notices, license texts, and maintainer licensing notes.
