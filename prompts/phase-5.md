# Phase 5: interface

Build the Aries interface in Slint on top of the finished Phase 1 to 4 core. This phase adds screens and wiring. It must not weaken any Phase 4 safety behaviour.

## Read first

- `PROGRESS.md` and `PLAN.md`
- `ARIES_PROMPT.md`: "Rules", "UI memory", "Permission modes", "Providers", "Interface", "Speed targets"
- The code you will wire into:
  - `src/control/permission.rs`: gate, mode, `FullModeToken`
  - `src/control/owner/`: admission, intervention, status
  - `src/overlay/`: existing native overlay and `hud_snapshot`
  - `src/memory/`: store and resolver
  - `src/telemetry/`: `action_log.rs`, `ledger.rs`
  - `src/config/credman.rs` and `config/models.toml`
  - `src/cli/` and `src/main.rs`: daemon, tray and command dispatch

Reuse what exists (DeskDive's overlay, tray and daemon). If a path or API above differs from the code, trust the code and say so.

## Step 0: preflight

Fix any failure, add a test for it, and commit before starting the UI.

1. **Escalation through a terminal.** With the fake desktop, have the model, instant commands and MCP try to type `aries mode full` then `ENABLE FULL` into Windows Terminal, including split across several actions. All must be refused in both modes.
2. **Double-Esc window.** `PROGRESS.md` mentions both 1000 ms and 400 ms. Find the shipped default, assert it in a test and correct the note.
3. **Full test run.** Run `cargo test` with no filters. Explain the uncommitted changes in `tests/fixtures/surface/*` and `tests/surface_loopback_suite.rs`; do not discard or commit them without asking me.
4. **Live stop test.** Tell me before taking control. Against a test window you create, check `Ctrl+Alt+S`, double-Esc and mouse/keyboard takeover during long typing, in Ask and Full (I switch modes). No key or button may stay held.

## Design note

Before UI code, write a short section in `PLAN.md` covering:

- Which process owns the windows, tray, overlay and hotkeys, and how they talk to the control core. Follow the existing daemon design.
- How the command bar appears in under 100 ms (for example, a window created hidden at startup).
- The effect on idle CPU, memory (under 80 MB) and cold start (under 500 ms).
- The current Slint version and licence options, checked in official Slint docs. Tell me which licence you chose and what attribution it requires, and record it in `THIRD_PARTY_NOTICES.md`.

Do not add a web view, Electron or a second UI toolkit.

## Rules for every screen

- **Look:** calm, clear, native to Windows 11. Segoe UI Variable, one accent colour, generous spacing, transitions of about 100 to 200 ms. Respect the system "reduce motion" setting.
- **Tokens:** colours, type sizes, spacing and radii live in one Slint theme file. Screens contain no hard-coded colours.
- **Themes:** light and dark, following Windows by default, with a manual override. Stay readable in high contrast mode.
- **Mica:** use it only if it works cleanly. Otherwise use a solid background.
- **Keyboard:** everything reachable and usable without a mouse, with visible focus and logical tab order. `Esc` closes or cancels. Controls have accessible names.
- **States:** loading, empty and error states. Errors say what happened and what to do next, in plain English, with no raw error dumps.
- **Threading:** no network, disk, Credential Manager or UI Automation work on the UI thread.
- **Honesty:** no placeholder data or dead buttons. If something is not built, leave it out and list it in `PROGRESS.md`.
- **Secrets:** never show, log or screenshot a full API key or sensitive text.

## Safety rules for the new windows

These matter more than appearance. Each needs a test.

1. Aries cannot click, type into, focus, read for planning or invoke through UI Automation any Aries window, including the command bar, dialogs, tray menu and overlay.
2. Aries cannot synthesize its own hotkeys (command bar or stop) from a model, memory, instant command or MCP action.
3. The command bar accepts requests only from me. Model output, MCP calls and screen text never fill or submit it.
4. Switching to Full and approving a risky action require real physical input. Injected keyboard or mouse events and UI Automation invocation from any process do not count. Keyboard-only use must still work. Note in the UI that remote or on-screen input may not be accepted.
5. The stop hotkey and takeover work while any Aries window is open or busy.
6. Full can be enabled only from the main window. MCP, IPC, config files, the tray and the command bar cannot do it.

## Build order

Commit after each step.

### 1. Theme, logo and command bar

- Draw an original SVG logo and icon that stays legible at 16 px. Generate the Windows `.ico` sizes from it.
- Command bar: global hotkey (configurable, with a clear message if another app owns it), appears centred on the active monitor, input focused, `Enter` submits, `Esc` closes.
- Show: idle, planning, acting (with the current step), waiting for confirmation, done, failed, stopped and paused. Port useful UI states from Freefall.
- Return focus to the previous window before acting, so input never lands in the command bar.
- Show the active model and whether it is local or hosted.

**Show me screenshots and wait for my feedback.**

### 2. Main window

- **Home:** status, mode, active provider and model, both hotkeys, recent requests, and anything that needs setup.
- **Models:** every provider in `ARIES_PROMPT.md`, loaded from `config/models.toml`. Add, replace and remove keys (masked, stored in Credential Manager). Test connection. Show which models read images, local or hosted, and data-use notes. Choose an optional failover provider; going from local to cloud needs explicit consent.
- **Memory:** search, view, edit, delete and export saved entries and phrases. Confirm before deleting. An edited entry must pass verification again before reuse. Password-field data never appears.
- **Activity:** read the JSONL action log: time, source (me, memory, instant, MCP, model), action, decision, outcome and **model calls used**. Filter by date and result. A repeated request resolved from memory must visibly show zero model calls. Stay responsive with a large log, and skip damaged lines with a notice.
- **Settings:** theme, command bar hotkey, start with Windows (off by default), mode section and data location.

**Show me screenshots and wait for my feedback.**

### 3. Confirmation prompt, overlay and tray

- **Confirmation prompt (Ask mode):** show the exact action, target app and window, category and who asked. Sensitive text stays hidden. Buttons: Allow once and Deny. Focus starts on Deny, `Esc` denies, and no answer within a stated timeout denies. If the target changes before approval is used, ask again.
- Keep Phase 4's refusal to type into password fields in Ask mode, and explain it plainly in the UI. Record it in `PROGRESS.md` as a deliberate difference from the spec's "confirm".
- **Overlay:** keep the native one. It is click-through, never takes focus, shows the current action and where Aries will click, and is excluded from Aries's screenshots. Check placement on mixed-DPI monitors if available.
- **Tray:** status, open Aries, pause or resume, stop, switch to Ask, quit. No "switch to Full".

### 4. First-run setup

Steps: welcome and what Aries can do, pick a provider, paste a key (or detect Ollama / LM Studio), test it, dry run, show the hotkeys.

- A dry run observes and plans, shows the intended action and target, and sends **no input**. If the core lacks this, add it and test that the input layer receives nothing.
- Before the first screenshot goes to a hosted provider, name the provider and get my consent. Declining keeps UI Automation text-only behaviour where possible and says what will not work.
- Allow skipping and resuming. Never leave a half-saved key or provider.

### 5. Mode switch in the window

- Move switching to Full into Settings, with a one-time warning that states what Full cannot protect against (copy the list in `PROGRESS.md` in plain words).
- Keep `aries mode status` and `aries mode ask`. Make `aries mode full` refuse and point to the window. Keep the existing sealed token and Credential Manager storage.
- Switching back to Ask is one action.
- While Full is active, show an indicator in the main window, command bar, overlay and tray icon, using text or shape as well as colour. It must remain visible when the main window is closed, and be correct after restart.

## Testing and screenshots

- Automated tests use the fake desktop. Run live input only against a test window you create, and tell me first.
- Test view-model logic and every safety rule above without needing a real window.
- Screenshot every screen and state in light and dark, at 100% and 150% scaling. Look at each image and fix clipping, overlap, misalignment and contrast (text at least 4.5:1). Save the final set in `docs/screenshots/`, with no real keys or personal data.
- A scale-factor override is fine while iterating. Ask me to change Windows scaling for one final check at 150%.
- On a release build, measure hotkey to command bar visible (p50 over at least 20 runs), cold start, idle CPU and memory. Write them to `BENCHMARKS.md`. If a target is missed, report the number and cause.

## Done means

- Every screen works by keyboard alone, in both themes, at 100% and 150%, with loading, empty and error states.
- Screenshots reviewed and problems fixed.
- Command bar visible in under 100 ms.
- Every safety rule has a passing test, and all Phase 4 tests still pass.
- `cargo test`, `cargo clippy --all-targets -- -D warnings` and `cargo build --release` succeed.
- `THIRD_PARTY_NOTICES.md` and `PROGRESS.md` are current, and changes are committed.

## Finish

Stop after Phase 5. Do not start MCP, `doctor` or voice work. Report what you built, what you ran, what you did not test and any missed target. Never describe a stub or untested path as working.

If this is too much for one conversation, stop after a completed step, commit, and write the exact resume point in `PROGRESS.md`.