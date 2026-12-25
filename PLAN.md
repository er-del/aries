# Aries Architecture & Reuse Plan

Goal: fast, pure-Rust Windows 11 (x64) desktop agent built by copying/adapting DeskDive (`MIT OR Apache-2.0`) and porting Freefall's best ideas (`MIT`). No Linux/macOS code, no Electron/webview/Python/Node at runtime.

> Phase 1 can start directly from this document without re-reading either reference project.

---

## 1. Crate Layout (Phase 1+)

Start with a **single workspace** with a fast build profile for development (avoid fat LTO in dev; keep `lto = "thin"` or `"fat"` only in release):

```text
aries/
  Cargo.toml              # workspace root (edition 2024, rust-version 1.89+)
  Cargo.lock
  config/
    models.toml           # provider registry, model IDs, vision flags, limits (Phase 3)
  skills/
    aries/SKILL.md        # adapted from DeskDive (Phase 6)
  assets/
    aries.svg             # original SVG logo/icon (Phase 5)
  src/                    # aries binary + library (single crate in Phase 1; split only if compile time demands)
    main.rs               # CLI entry: ui, bar, daemon, run, mcp, doctor, self-check, bench, memory
    lib.rs
    cli/                  # clap CLI (Windows-only)
    config/               # AppConfig, %LOCALAPPDATA%\Aries paths, Windows Credential Manager (Phase 3)
    desktop/              # DesktopBackend trait, FakeDesktop, Win32Desktop, UIA semantic, win32/plan
    memory/               # NEW (Phase 2): phrase->action cache, UIA selectors, relative positions
    instant/              # PORT (Phase 2): instant command grammar from Freefall
    grammar/              # PORT (Phase 2): streaming line-command parser + StreamGuard from Freefall
    control/              # single-writer control owner, permission modes (Ask/Full), stop/takeover
    daemon/               # resident daemon + Windows named pipe IPC (SDDL owner-only)
    host/                 # LocalHost / IpcHost abstraction for CLI, UI, MCP
    mcp.rs                # JSON-RPC stdio MCP server
    models/               # provider adapters (OpenAI-compat, Gemini, Anthropic, Ollama/LM Studio)
    overlay/              # click-through layered HUD (WDA_EXCLUDEFROMCAPTURE) + tiny-skia
    tray/                 # Windows tray icon + TaskbarCreated recovery
    ui/                   # NEW (Phase 5): Slint command bar + main window (Home/Models/Memory/Activity/Settings)
    audio/                # WASAPI capture via cpal (Phase 7)
    private_fs/           # Windows ACL private files/dirs (reparse-point safe)
    subprocess/           # Windows suspended CreateProcessW + kill-on-close Job Object
    logging/              # bounded operational logs with redaction
    telemetry/            # local action/usage JSONL ledger
    doctor.rs             # plain-English readiness diagnostics
    diagnostics.rs        # local self-check
    bench.rs              # reproducible benchmark runner
```

Alternative option considered: splitting `aries-core` / `aries-win32` / `aries-ui` crates immediately. **Recommendation:** keep DeskDive's single-crate layout for Phase 1 to minimize churn during copy/strip, then split `aries-ui` (Slint) or `aries-core` in Phase 5 if Slint rebuild times hurt iteration.

---

## 2. Copy / Port / New / Drop Matrix

### Copy & Adapt from DeskDive (`reference/DeskDive/`) — keep MIT OR Apache-2.0 notices in `THIRD_PARTY_NOTICES.md`

| Source path(s) | Target | Notes |
|---|---|---|
| `src/desktop/mod.rs`, `driver.rs`, `fake.rs`, `focus.rs`, `geometry.rs`, `index.rs`, `preflight.rs`, `semantic.rs`, `viewport.rs` | `src/desktop/` | Strip `x11`, `wayland`, `kwin`, `xdg`, `macos` cfg arms and modules |
| `src/desktop/win32.rs`, `src/desktop/win32/{focus,gdi,input,launcher,plan}.rs` | `src/desktop/win32*` | Keep `PhysicalPixels`, `Dib`, `WDA_EXCLUDEFROMCAPTURE`, `WH_KEYBOARD_LL`/`WH_MOUSE_LL`, `MARKER` tag, `Launcher` (`ShellExecuteExW`). Revisit 15 ms `TEXT_CHAR_GAP` only if tested safely. Note GDI 1080p capture is `53.8 ms p50` on this PC |
| `src/desktop/semantic/uia.rs` | `src/desktop/semantic/uia.rs` | Supervised UIA helper (`--aries-uia-helper`). Rename switch from `--deskdive-uia-helper`. Phase 2: evaluate warm helper / in-proc MTA with timeout for `< 60 ms` saved-selector lookups |
| `src/overlay/mod.rs`, `fake.rs`, `hud_snapshot.rs`, `layout.rs`, `native.rs`, `native/*`, `panel/*`, `render.rs`, `win32.rs` | `src/overlay/` | Keep native layered click-through HUD + `WDA_EXCLUDEFROMCAPTURE`. Rename window class `DeskDive.Layer` → `Aries.Layer` and mutex `Local\DeskDive.PassiveAnnotations` → `Local\Aries.PassiveAnnotations` |
| `src/tray/mod.rs`, `src/tray/win32.rs` | `src/tray/` | Keep hidden window + `TaskbarCreated` recovery. Replace `helmet()` icon with Aries icon (Phase 5) |
| `src/daemon/mod.rs`, `ipc.rs`, `ipc/windows.rs`, `lifecycle.rs`, `local_stream.rs`, `server.rs`, `server/*`, `watch.rs` | `src/daemon/` | Windows named pipe IPC with SDDL user-SID protection |
| `src/private_fs/mod.rs`, `src/private_fs/windows.rs` | `src/private_fs/` | Reparse-point rejection + user-only DACLs |
| `src/subprocess/mod.rs`, `src/subprocess/windows.rs` | `src/subprocess/` | Suspended `CreateProcessW` + kill-on-close Job Object |
| `src/control/mod.rs`, `block.rs`, `canvas.rs`, `claim.rs`, `execution.rs`, `gate.rs`, `hold.rs`, `instant.rs`, `lineage.rs`, `motion.rs`, `native.rs`, `owner.rs`, `owner/*`, `policy.rs`, `policy/*`, `validation.rs`, `work.rs` | `src/control/` | Reuse single-writer owner, held-key ledger, `PolicyGate`, physical takeover. Adapt modes to Aries `Ask` (default) / `Full` in Phase 4 |
| `src/host/*`, `src/mcp.rs`, `src/connect/*` | `src/host/`, `src/mcp.rs`, `src/connect/` | Reuse 6 MCP tools (`desktop_observe`, `desktop_act`, `overlay_annotate`, `session_status`, `session_resume`, `session_stop`) and non-destructive `connect` |
| `src/models/{mod,catalog,routing,aggregate,voice_output}.rs`, `src/models/brain/{anthropic,chat,deepseek,echo,gemini_http,history,media,mod,ollama,openai_compat,responses,tools,trace,transport*}.rs`, `src/models/wire/*`, `src/models/verify/*`, `src/models/exchange/*` | `src/models/` | Adapt provider catalog in Phase 3: add OpenRouter `:free`, Groq, Cloudflare Workers AI, NVIDIA NIM, LM Studio; verify live docs & move model metadata to `config/models.toml` |
| `src/config/{mod,credentials,extensions,memory,persist,policy}.rs` | `src/config/` | Change config dir from `~/.config/deskdive` → `%LOCALAPPDATA%\Aries`. Replace `EnvFileStore` with Windows Credential Manager in Phase 3 (keep `SecretValue` + `zeroize`) |
| `src/logging/*`, `src/telemetry/*`, `src/session_events/*`, `src/context/*` | same | Keep secret redaction and bounded JSONL ledgers |
| `src/cli/*`, `src/doctor.rs`, `src/diagnostics.rs`, `src/bench.rs`, `src/frame.rs`, `src/screenshots.rs`, `src/decimal.rs`, `src/utc.rs` | same | Strip Linux/macOS flags (`--session`, `--forget-session`, `needs_appkit`) |
| `src/audio/{mod,native,rate,tap,wasapi}.rs` | `src/audio/` | Copy in Phase 1 or Phase 7 (keep behind feature or minimal until Phase 7) |
| `build.rs` | `build.rs` | Keep MSVC `rc.exe` `VERSIONINFO` embedding; rename to Aries; drop macOS Objective-C compilation |
| `skills/deskdive/SKILL.md` | `skills/aries/SKILL.md` | Rewrite for Aries in Phase 6 |
| `tests/*` (Windows-relevant suites) | `tests/` | Port fake-desktop suites in Phase 1; skip `native_linux_suite`, `native_macos_suite` |

### Port Ideas from Freefall (`reference/freefall/`) — keep MIT notice in `THIRD_PARTY_NOTICES.md`

| Source path(s) | Target | Concept to port to Rust |
|---|---|---|
| `src/freefall/instant.py` | `src/instant/` (Phase 2) | Pre-model English instant-command grammar: `open`, `scroll up/down [N]`, page scrolls, `next/prev tab`, `zoom in/out`, browser-only shortcuts (`find`, `back`, `forward`, `reload`, `new tab`), `undo`, `press <chord>`, `click`/`double`/`right click`, `type`, `again` / `a little more` (15 s repeat window). Polite prefix stripping + `_TASKY` guard so complex phrases fall through to model |
| `src/freefall/commands.py` | `src/grammar/` (Phase 2) | Streaming line-command parser (`LineParser`): one command per newline, lenient markdown/bullet/comma/smart-quote stripping, `norm1000`↔pixel conversion, element refs (`#N`), `MUTATING` vs read-only classification |
| `src/freefall/brain/stream_guard.py` | `src/grammar/stream_guard.rs` (Phase 2) | Deduplicate/reorder streamed `Delta` chunks by offset & attempt; halt turn on divergence so half of two plans never executes |
| `src/freefall/safety/killswitch.py` | `src/control/` (Phase 4) | Double-Esc within 1.0 s instant stop latch (combine with global stop hotkey) |
| `src/freefall/act/interrupt_win.py` | `src/desktop/win32/input.rs` (verify in Phase 4) | Compare `dwExtraInfo` tagging & `WH_KEYBOARD_LL`/`WH_MOUSE_LL` handling with DeskDive's existing hooks; keep DeskDive's stronger `LLKHF_LOWER_IL_INJECTED` + held-key ledger |
| `src/freefall/safety/gate.py` | `src/control/policy/` (Phase 4) | Always-confirm rules, risky-word element name floor, hard deny rules for dangerous shell/network-pipe patterns (`curl | sh`, `pwsh`), password-field protection |

### New Code (Aries-only)

| Module | Phase | Purpose |
|---|---|---|
| `src/memory/` | 2 | 4-tier resolution (Direct API/shortcut → Saved UIA selector → Saved relative position tagged with app version/DPI/theme + patch check → Model), phrase→action cache, `%LOCALAPPDATA%\Aries` JSON/TOML store, never cache password fields, invalidate on failed verification |
| `src/config/credman.rs` | 3 | Windows Credential Manager (`CredWriteW`/`CredReadW`/`CredDeleteW`) backing `CredentialsStore` |
| `config/models.toml` | 3 | Data-driven provider/model catalog verified from official docs (vision support, limits, data-use terms, failover rules — never local→cloud without consent) |
| `src/ui/` + `assets/aries.svg` | 5 | **Slint** command bar (global hotkey), main window (`Home`, `Models`, `Memory`, `Activity`, `Settings`), first-run wizard, Light/Dark + Mica if clean, original SVG logo |
| `src/audio/stt.rs` | 7 | Push-to-talk with hosted or local STT option |

### Drop (do not copy)

- All Linux modules: `x11.rs`, `wayland.rs`, `wayland/`, `kwin.rs`, `xdg.rs`, `semantic/atspi.rs`, `tray/linux.rs`, `overlay/x11.rs`, `overlay/wayland/`, `audio/linux.rs`, `recording/linux.rs`, `daemon/ipc/unix.rs`, `subprocess/unix.rs`, `session.rs`, `headless.rs`.
- All macOS modules: `macos.rs`, `macos/`, `semantic/ax.rs`, `tray/macos.rs`, `overlay/macos.rs`, `overlay/macos/`, `recording/macos.rs`, `recording/macos_recorder.m`.
- Linux/macOS crates: `libc`, `x11rb`, `zbus`, `wayland-*`, `core-graphics`, `foreign-types`.
- DeskDive branding, logos, `README.zh-CN.md`, `site/`, `scripts/install.*`, `glama.json`, `.github/`, update URLs, sponsor blocks.
- Multi-locale copy & 8-language TUI (`src/tui/`, most of `src/i18n/` — keep English copy only unless requested later).
- GPU engines (`engine/dexter`, `engine/vlx`), `qwen_omni_realtime.rs`, `gemini_live.rs` (unless needed in Phase 3/7), `daemon/acp.rs` / `uplink.rs`, `recording/` (drop or defer to avoid bloat; verify binary size stays lean).

---

## 3. Verified Windows Reality vs DeskDive Claims

1. **Binary size:** DeskDive v0.5.0 MSVC stripped release is **17.898 MiB** (`18,767,360 B`), not the `~10–14 MB` in README (`11.4 MiB` v0.4.2) or `14.410 MiB` (`windows-gnu`) in `docs/benchmarks.md`. Dropping Linux/macOS, `ratatui`/`crossterm` TUI, `recording`, and 8-locale tables should trim it back down, though adding Slint in Phase 5 will add some weight.
2. **Capture latency:** DeskDive's Windows GDI `BitBlt` + `CAPTUREBLT` measured **53.78 ms p50** (68.33 ms p95) at 1920x1080 — ~9x slower than Linux X11's headline `5.74 ms`. Aries should rely on UIA-first observation and cropped target-window capture, and consider DXGI Desktop Duplication / WGC in Phase 2/8 if full-screen capture latency matters.
3. **`WDA_EXCLUDEFROMCAPTURE`:** Verified **working (`true`)** on this physical Windows 11 PC (unlike DeskDive's KVM host where it returned `0`).
4. **Startup latency:** `--version` took **83.69 ms p50** (vs Linux `1.05 ms`). Command bar hotkey target (`< 100 ms`) requires keeping Aries resident in the tray/daemon (never cold-spawning on hotkey).
5. **Credentials:** DeskDive uses a local encrypted/ACL'd file (`EnvFileStore`), **not** Windows Credential Manager.
6. **UIA helper:** DeskDive spawns a fresh child process per UIA query (`--deskdive-uia-helper`, ~69–73 ms in DeskDive docs). That alone would blow Aries's `< 60 ms` saved-memory target — Phase 2 should add a warm persistent UIA worker (still supervised by Job Object) or bounded in-process thread.
7. **Typing delay:** `win32.rs` enforces `TEXT_CHAR_GAP = 15 ms` per character for Win11 Notepad reliability (`VK_PACKET` drops below 10 ms).
8. **Release build time:** Unmodified DeskDive fat-LTO release took **19m 08s** on this PC, and `cargo test --release --lib` took **16m 34s** (mostly fat LTO). Use `lto = "thin"` or default dev profile while iterating, and reserve fat LTO for Phase 8 release builds.
9. **Lib unit tests (Windows 11, unmodified):** `539 passed; 1 failed; 5 ignored` (`14.64s` runtime). The sole failure was `overlay::win32::tests::scroll_registration_returns_only_with_the_acknowledged_review` (`src/overlay/win32.rs:1045`, `REVIEW_SCROLL_HIT` was `None` after presenting a `DesktopReview` scene; likely global static contention or non-scrollable viewport at 1080p/1.0x DPI — investigate when copying `overlay/win32.rs` in Phase 1/4).

---

## 4. Key Risks

1. **UIA cold subprocess vs `< 60 ms` target:** Mitigate with a warm persistent UIA helper process (Job-Object supervised, auto-restart on hang) instead of spawn-per-query.
2. **Full-screen GDI capture (`53.8 ms p50`):** Mitigate with UIA-first + cropped target-window capture; evaluate WGC/DXGI only if needed.
3. **Slint binary size, idle RAM (`< 80 MB`), and Mica backdrop:** Verify idle memory and Mica rendering on Win11 early in Phase 5; fall back to clean solid translucent surface if Mica conflicts with Slint/winit.
4. **Self-control prevention (Aries must never control its own windows or toggle `Full` via tool/MCP):** Enforce by PID + HWND exclusion inside `desktop` and `control` before action execution, not just in UI/prompts.
5. **DeskDive test suite coupling:** Some DeskDive modules/tests may depend on `i18n`, `tui`, or `recording` types; Phase 1 should stub/prune cleanly with minimal diff and keep `cargo test` green.
6. **Phase 0 reference folder typo:** Renamed `refercence/` → `reference/` to match `ARIES_PROMPT.md` and `.agents` rules (gitignored).

---

## 5. Decided Requirements (approved before Phase 1)

1. **Scope:** Drop `recording/` (Media Foundation H.264) and `uplink`/`acp` (plus `tui/`, Linux, macOS).
2. **Global hotkeys (both configurable):**
   - Open Command Bar: `Ctrl+Alt+Space`
   - Global Stop: double `Esc` **and** `Ctrl+Alt+S`
3. **Theme & first run:** Use the **Windows accent color**. Show **Google Gemini** first in onboarding, with a clear data-use notice.
4. **Privilege model:** Run non-admin (standard user) and report elevated/UAC blocks plainly.
5. **Full mode & hard block (Phase 4):** Full mode never prompts. The **only** hard block is piping a download straight into a shell (do **not** block PowerShell as a whole).
6. **Build & test profiles:**
   - `profile.release`: `lto = "thin"`, `codegen-units = 16`, `opt-level = "s"` (fast release builds while developing).
   - `profile.dist`: inherits `release`, `lto = "fat"`, `codegen-units = 1`, `strip = "symbols"` (for benchmarks and final releases).
   - Run tests in the **debug** profile (`cargo test`).
7. **Known DeskDive failure to fix:** Root-cause and fix `overlay::win32::tests::scroll_registration_returns_only_with_the_acknowledged_review` without weakening or ignoring it.

---

## 6. Phase 5 UI Design Note (Slint)

### Process Ownership & IPC
- The resident **Aries daemon** owns the control core (`ControlRuntime`), native click-through overlay (`Aries.Layer`), tray icon, and global hotkeys (`Ctrl+Alt+Space` command bar, `Ctrl+Alt+S` and double-`Esc` stop).
- The **Slint UI thread** lives inside the same resident desktop process (no separate webview, Electron, or second UI toolkit) and communicates with the `ControlRuntime` asynchronously over bounded `tokio::sync::mpsc` / `watch` channels.
- CLI invocations (`aries bar`, `aries ui`) send a single-shot request over the existing owner-only SDDL named pipe IPC to show/focus the already-created window.
- **No blocking on the UI thread:** disk I/O, network calls, Credential Manager access, and UIA queries all run on background Tokio tasks and post view-model snapshots back via `slint::invoke_from_event_loop`.

### Sub-100 ms Command Bar Show
- Cold-spawning `aries.exe` takes ~84 ms on this PC, so spawning on hotkey would exceed the 100 ms target.
- Instead, the Slint command bar window is **created hidden at startup** (with `borderless` / `always-on-top` window attributes) and warmed on first launch.
- When `Ctrl+Alt+Space` fires, the resident process moves it to the center of the active monitor, sets the snapshot (active model, local/hosted badge, mode, state), calls `show()`, focuses the input box, and returns focus to the previous window before executing any action.

### Performance Budget Impact
- **Idle CPU:** 0% (event-driven Slint + winit loop; no busy polling or background animations while hidden).
- **Idle memory (< 80 MB):** Using Slint's **software renderer** (`renderer-software`, no persistent GPU/OpenGL/D3D swap-chain driver allocation) keeps resident memory lean while still rendering crisp anti-aliased Segoe UI Variable text and rounded surfaces. Measured numbers will be recorded in `BENCHMARKS.md`.
- **Cold start (< 500 ms):** The command bar is created hidden after tray startup; `window.hide()` keeps it unmapped until hotkey. No font-scanning bloat or heavy image assets at startup.

### Slint Version & License
- **Crate:** `slint` `1.19.1` (`slint-build` `1.19.1`), checked via `cargo search slint` / `cargo info slint` and official Slint docs (`https://slint.dev/docs`).
- **License chosen:** `LicenseRef-Slint-Royalty-free-2.0` (triple-licensed under `GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0`).
- **Why:** Free for desktop applications, allows keeping Aries itself under `MIT OR Apache-2.0`, and does not trigger GPL copyleft. (Embedded systems are excluded from Royalty-free 2.0, which does not apply to Windows 11 desktop Aries.)
- **Attribution required:** Visible attribution stating Aries is built with Slint (shown in the Settings / About section via `AboutSlint` or a "Built with Slint" notice) and recorded in `THIRD_PARTY_NOTICES.md`.
