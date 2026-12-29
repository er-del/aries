---
title: Building a Native AI Desktop Agent for Windows with Rust
published: false
description: Architecture, Win32 overlays, Slint, MCP, permission gates, and honest lessons from building Aries — a local-first Windows 11 desktop agent in pure Rust.
tags: rust, windows, ai, opensource
---

Desktop AI agents have a reputation for being heavy, fragile, and a bit scary to give access to your mouse and keyboard. **Aries** started as an experiment to build the opposite: a local-first Windows 11 (x64) desktop agent in pure **Rust**, **Slint**, and **Win32** — with no Electron, Node.js, Python, or webview runtime.

Repository: [https://github.com/er-del/aries](https://github.com/er-del/aries)

---

## 1. Architecture at a Glance

Aries compiles into a single Windows x64 executable (`aries.exe`) that serves both the desktop app (`aries ui`), the standalone CLI (`aries run`, `aries doctor --json`), and the stdio MCP server (`aries mcp`).

The core subsystems are:

- **Control Runtime (`src/control/`):** central `Owner`, `SafetyAdmission`, `permission.rs` gate, `physical_gate.rs`, and `autonomy.rs` loop tracking.
- **Desktop Backend (`src/desktop/`):** a trait (`DesktopBackend`) with both `Win32Desktop` (capture, UI Automation worker, stamped `SendInput`, open-app reuse) and `FakeDesktop` so automated tests run headlessly without moving a real mouse.
- **4-Tier UI Memory (`src/memory/`):** resolves requests in strict order — direct Win32/shortcuts/instant commands → saved UI Automation selector → edge-relative position → AI model fallback.
- **Model Router & Registry (`src/models/`, `config/models.toml`):** supports local Ollama / LM Studio alongside hosted providers (Gemini HTTP/Live, OpenRouter, Groq, Cloudflare Workers AI, NVIDIA NIM, OpenAI, ChatGPT Plan SIWC OAuth + PKCE, Anthropic, DeepSeek) and helper decision models. API keys live in Windows Credential Manager.
- **Native UI & Floating Surface (`ui/`, `src/ui/`):** Slint `1.19.1` (`renderer-software`) for the main window, setup wizard, and confirmation prompt; raw Win32 layered windows rendered with `tiny-skia` + `cosmic-text` for the floating Orb/Pill/Panel and `resvg` for the click-through `Aries.Cursor`.

## 2. Why Win32 Layered Windows Alongside Slint?

Slint handles structured screens (Settings, Models, Memory, Activity, Setup Wizard, Confirm Prompt) cleanly with small memory overhead using `renderer-software`. For the floating command surface (`38×38` constellation Orb → `364×42` obsidian Pill → `332 px` Panel height), direct Win32 layered windows (`WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW`) gave us exact control over:

- Per-pixel transparency and anchored morphing without side-flipping near monitor edges.
- `WDA_EXCLUDEFROMCAPTURE`, ensuring screenshots captured by Aries never include Aries' own floating UI or cursor.
- Staying out of Alt+Tab and not stealing focus on hover.

Recorded Phase 5 release measurements (`BENCHMARKS.md`): **`45.4 ms`** cold start (`--version` p50), **`30.57 MiB`** binary, **`29.93–31.74 MB`** idle RAM, and **`0.00%–0.78%`** idle CPU.

## 3. Making Permission Control Hard to Bypass

If an AI agent can click and type, safety cannot just live in the system prompt. Every action — regardless of source (UI, instant command, saved memory, model, or MCP) — passes through `evaluate_permission_gate`:

1. **Always starts in Ask mode:** any stored permission flag is ignored and deleted. `Full` mode exists only in memory for the current process run and can only be toggled inside the local Aries UI (`Settings → Permission mode`).
2. **Hard blocks in both modes:** download-piped-into-shell commands, own-window control (`is_own_process_id`), own-hotkey spoofing, and mode-escalation phrases — including split payloads spread across multiple calls (`ENABLE ` + `FULL`).
3. **Physical-input attestation:** `src/control/physical_gate.rs` tracks low-level hook timestamps so injected `SendInput` events cannot click `Allow once` or `Enable Full`.
4. **Password-field refusal & Privacy Shield:** Ask mode strictly refuses typing into password fields, never saves password-field targets to UI memory, and uses `src/privacy_shield.rs` to flag sensitive apps/domains and redact secrets from JSONL logs.
5. **Stamped synthetic input:** every synthetic key/mouse event sent by Aries carries `INPUT_MARKER`, separating Aries' own actions from real user stop/takeover inputs (`Esc`, `Alt+S`, `Ctrl+Alt+S`, `F8`).

## 4. MCP Integration (12 Tools)

`aries mcp` exposes **12 line-delimited JSON-RPC 2.0 tools** over stdio:

`desktop_observe`, `desktop_act`, `overlay_annotate`, `session_status`, `session_resume`, `session_stop`, `consult_host_agent`, `list_windows`, `find_element`, `read_text`, `wait_for`, and `run_command`.

Every tool rejects unknown JSON fields with `-32602`, tags screen-derived text as `"data_trust": "untrusted_screen_text"`, and routes risky actions through the same local `ConfirmPromptWindow` over `\\.\pipe\aries-confirm-<sid>` (fail-closed if no Aries UI is running).

## 5. Challenges Encountered

- **Windows Credential Manager size limits:** OpenAI SIWC JWT token bundles (`access_token` + `refresh_token` + `id_token`) exceeded `CRED_MAX_CREDENTIAL_BLOB_SIZE` (`2,560` bytes), requiring chunked ASCII base64url storage with a committed manifest.
- **UIPI / elevated windows:** running non-elevated is safer, which means Windows blocks input into admin/UAC windows (`os error 5`). Instead of silently retrying, Aries detects it and reports plainly.
- **UI Automation latency & timeouts:** cold UIA walks can take seconds, so Aries never deletes a saved UIA selector on timeout — only when a completed search returns `Ok(None)`.
- **Self-captured overlays:** without `WDA_EXCLUDEFROMCAPTURE`, the model would see and react to Aries' own HUD. One trade-off is that `BitBlt` screenshot tools can't capture the overlay either, so visual QA needs human eyeballs over real wallpaper.
- **Testing without hijacking the mouse:** building a thorough `FakeDesktop` backend made it possible to test permission gates, split-payload MCP attacks, and routing offline without ever touching a developer's real desktop.

## 6. What Remains Unfinished (Honest Status)

Aries is pre-release `0.1.0`. Still open:

- Publishing tagged release binaries & Windows code signing.
- Clean-PC, standard-user, multi-DPI (`100%–200%`), High Contrast, and non-English Windows QA.
- Reconciling several legacy integration tests with Phase 5.4's pause/Esc behavior.
- Finishing live voice (Phase 7), wiring `ElementCache` / `verify_by_event` live, inline `ReplanGuard` enforcement, dynamic `RoutingProfiles`, and the `bubble_win32.rs` layered loop.
- Adding a Settings → About button on top of the existing `src/diagnostics_export.rs` redacted bundle builder.

## 7. How to Contribute

If building a fast, local-first, safety-focused native Windows agent in Rust sounds interesting, we'd love your help — whether you write Rust, design Slint UIs, know Win32/UIA, test MCP clients, or just want to run the clean-PC QA checklist:

- [CONTRIBUTING.md](https://github.com/er-del/aries/blob/master/CONTRIBUTING.md)
- [Contributor Roadmap](https://github.com/er-del/aries/blob/master/docs/CONTRIBUTOR_ROADMAP.md)
- [Good First Issues](https://github.com/er-del/aries/labels/good%20first%20issue)
