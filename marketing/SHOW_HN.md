# Show HN Draft

> Do **not** auto-submit. Pair with a short real demo video (`docs/media/Aries_intro_landscape_1920x1080.mp4` uploaded cleanly) or live link, and stick around to answer technical questions thoughtfully.

**Title:**
`Show HN: Aries – Native Rust/Win32 AI desktop agent for Windows 11 with permission gates`

**URL:**
`https://github.com/er-del/aries`

**Comment (optional first comment by author):**

Hi HN,

I've been working on Aries, an open-source, local-first AI desktop agent for Windows 11 (x64) built in Rust, Slint, and Win32 (no Electron, Node.js, Python, or webview runtime).

A few engineering choices I wanted to get right from day one:

1. **Permission gate before every action:** Whether a step comes from the UI, instant commands, saved UI memory, a model, or an MCP client, it goes through `evaluate_permission_gate`. Aries always starts in Ask mode (even a previously stored mode flag is ignored and deleted), keeps Full mode strictly in memory per run, refuses typing into password fields in Ask mode, and blocks download-piped-into-shell, own-window control, and split-payload mode escalation in both modes.
2. **Physical input attestation:** Confirmations (`Allow once`, `Enable Full`) check low-level hook timestamps (`src/control/physical_gate.rs`) so synthetic `SendInput` events cannot self-approve risky actions.
3. **4-tier UI memory:** Most clicks shouldn't burn tokens twice. Aries resolves requests via Win32/shortcuts → saved UI Automation selectors → relative saved positions → AI model fallback, saving verified non-password targets locally.
4. **Separate capture-excluded overlay:** The `38×38` Orb / `364×42` Pill / Panel and click-through cursor use `WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW` with `WDA_EXCLUDEFROMCAPTURE` so screenshots never feed Aries' own UI back into the model.
5. **12-tool stdio MCP server:** Coding agents can call `desktop_observe`, `desktop_act`, `find_element`, `read_text`, `wait_for`, `run_command`, `consult_host_agent`, etc. through the same gate and a per-user confirmation pipe (`\\.\pipe\aries-confirm-<sid>`).

Recorded Phase 5 release numbers (Windows 11 x64, `BENCHMARKS.md`): `45.4 ms` cold start (`--version` p50), `30.57 MiB` binary, `29.93–31.74 MB` idle RAM, `0.00%–0.78%` idle CPU.

It's honestly still pre-release `0.1.0` — you build from source right now (`Rust >= 1.89` + MSVC Build Tools + Windows SDK), several older integration tests need updating after our Phase 5.4 pause/Esc changes, and I still need clean-PC/multi-DPI testers and reviewers. Happy to dig into the Win32, UIA, Slint, or MCP internals!
