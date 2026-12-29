# Aries — Open-Source Launch Announcement

**Repository:** https://github.com/er-del/aries
**Status:** Pre-release `0.1.0` · Windows 11 (x64) · MIT OR Apache-2.0 (with third-party notices)

---

Hi everyone — I'm open-sourcing **Aries**, a local-first Windows 11 AI desktop agent written in pure Rust.

## Why I built Aries

Most desktop AI agents today ship as heavy Electron wrappers, send screenshots on every trivial click, or treat permissions as an afterthought. I wanted a native Windows 11 assistant that feels instant, remembers verified UI actions locally so repeated tasks cost zero model calls, and puts hard safety guardrails between AI output and real mouse/keyboard input.

## What makes Aries different

- **Pure Rust + Slint + Win32:** single native binary — no Electron, Node.js, Python, or webview runtime. Recorded Phase 5 release numbers (`BENCHMARKS.md`): `45.4 ms` cold start (`--version` p50), `~30–32 MB` idle RAM, `0.00%–0.78%` idle CPU.
- **Floating Orb → Pill → Panel:** frameless transparent Win32 layered surface (`WDA_EXCLUDEFROMCAPTURE` so screenshots never capture Aries' own overlay) plus a separate click-through `Aries.Cursor`.
- **4-tier UI memory:** tries Win32 API/shortcuts/instant grammar first, then saved UI Automation selectors, then relative saved positions, and only falls back to an AI model when needed.
- **Permission-controlled runtime:** always starts in **Ask mode**, enforces hard blocks in both Ask and Full modes (download-piped-to-shell, own-window control, mode-escalation attempts including split payloads), keeps Full mode strictly in memory per run, and checks physical input attestation (`physical_gate.rs`) before accepting `Allow once` or `Enable Full`.
- **12-tool stdio MCP server:** coding agents (Antigravity, Claude Code, Codex, Cursor, OpenCode, GitHub Copilot CLI) can observe and act through Aries' same permission gate and local confirmation pipe (`\\.\pipe\aries-confirm-<sid>`).
- **Flexible providers:** local Ollama / LM Studio, Gemini (HTTP & Live), OpenRouter, Groq, Cloudflare Workers AI, NVIDIA NIM, OpenAI, ChatGPT Plan (SIWC OAuth + PKCE), Anthropic, DeepSeek, and helper decision models — keys stored in Windows Credential Manager.

## Honest maturity status

Aries is **pre-release (`0.1.0`)**. The core permission gate, split-payload MCP guards, instant commands, and `FakeDesktop` test architecture are tested and solid. Several newer features (live voice Phase 7, end-to-end SIWC browser flow on additional accounts, multi-DPI visual QA, and reconciling legacy Phase 5.4 test assertions) still need testing and cleanup — see `docs/QA.md` and `PROGRESS.md`.

## Where you can help

You don't need to be a Rust expert to contribute! I'm looking for help with:

- Clean-PC Windows 11 build & QA verification (`good first issue`)
- Accessibility, High Contrast & multi-DPI visual audits
- Reconciling legacy `FakeDesktop` test assertions with Phase 5.4
- MCP setup guides & integration tests
- Slint UI polish & Win32/UIA reliability

## Links

- **GitHub:** https://github.com/er-del/aries
- **Contribution Guide:** https://github.com/er-del/aries/blob/master/CONTRIBUTING.md
- **Contributor Roadmap:** https://github.com/er-del/aries/blob/master/docs/CONTRIBUTOR_ROADMAP.md
- **Architecture:** https://github.com/er-del/aries/blob/master/docs/ARCHITECTURE.md
- **MCP (12 Tools):** https://github.com/er-del/aries/blob/master/docs/MCP.md
