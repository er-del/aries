# Reddit Post Draft

> Suitable for `r/rust`, `r/windows`, or `r/LocalLLaMA` (tailor the opening line and flair to each subreddit's self-promotion rules — read subreddit rules before posting!).

**Suggested title (r/rust):**
`Aries: a local-first Windows 11 AI desktop agent written in Rust + Slint + Win32 (pre-release, looking for feedback & contributors)`

**Suggested title (r/LocalLLaMA):**
`I built a native Rust Windows 11 desktop agent that works with Ollama/LM Studio, caches verified UI actions locally, and gates every click`

---

Hey folks,

I've been building **Aries** solo in Rust — a native Windows 11 (x64) AI desktop agent with no Electron, Python, Node.js, or webview runtime. It's pre-release (`0.1.0`, `MIT OR Apache-2.0` with third-party notices in `THIRD_PARTY_NOTICES.md`), and I'd really appreciate technical feedback (and contributors if anyone enjoys Win32/Slint/Rust systems work).

Repo: https://github.com/er-del/aries

**How it's built:**
- **UI & overlays:** Slint `1.19.1` (`renderer-software`) for the main window, setup wizard, and confirmation prompt; raw Win32 layered windows (`tiny-skia` + `cosmic-text`) for the floating `38×38` Orb / `364×42` Pill / Panel and click-through cursor (`WDA_EXCLUDEFROMCAPTURE` so screenshots never catch the overlay).
- **4-tier UI memory:** tries direct Win32/shortcuts/instant grammar → saved UI Automation selector → edge-relative position → AI model fallback. Verified non-password actions save locally so repeats cost zero model calls.
- **Safety / permission gate:** always starts in **Ask mode** (refuses typing in password fields, confirms risky categories). Full mode is strictly in-memory per process run and can only be flipped from the local UI. Hard blocks run in both modes (download-piped-to-shell, own-window control, split-payload mode escalation). Approvals check `WH_KEYBOARD_LL` / `WH_MOUSE_LL` timestamps in `physical_gate.rs` so synthetic `SendInput` can't click "Allow once."
- **MCP server:** `aries mcp` exposes **12 JSON-RPC 2.0 tools** over stdio (including `consult_host_agent` and `run_command`), routed through the same gate and a per-user confirmation pipe (`\\.\pipe\aries-confirm-<sid>`).
- **Models:** Ollama, LM Studio, Gemini (HTTP & Live), OpenRouter, Groq, Cloudflare Workers AI, NVIDIA NIM, OpenAI, ChatGPT Plan (SIWC OAuth + PKCE), Anthropic, DeepSeek, custom OpenAI-compatible endpoints, plus helper decision models. Keys stay in Windows Credential Manager.

**Phase 5 release numbers** (from `BENCHMARKS.md`, Windows 11 x64):
- Cold start (`--version` p50): `45.4 ms`
- Release binary: `30.57 MiB`
- Idle RAM (resident tray + Orb + MainWindow): `29.93–31.74 MB`
- Idle CPU: `0.00%–0.78%`

**What's rough / honest caveats:**
- No tagged GitHub release binary yet — currently build from source (`Rust >= 1.89`, VS Build Tools + Windows SDK for `rc.exe`).
- Live voice (Phase 7) and a few newer modules (`bubble_win32.rs`, `ElementCache` wiring, `ReplanGuard` inline enforcement) are still WIP.
- Some older integration tests still expect pre-Phase-5.4 auto-pause/double-Esc defaults — great intermediate tasks in `docs/CONTRIBUTOR_ROADMAP.md`.
- Only tested on my dev Windows 11 machine so far; clean-PC / multi-DPI / High Contrast testing would help a ton.

Happy to answer questions about the Win32 layered surface, `FakeDesktop` testing, the permission gate, or how Slint behaved with `renderer-software`!
