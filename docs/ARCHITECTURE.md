# Aries Architecture

Aries is a single-binary Windows 11 (x64) Rust application combining a **Slint** desktop UI, native **Win32 layered** floating surfaces (`Orb / Pill / Panel` and cursor overlay), a single guarded **Control Runtime**, a **4-tier UI memory** resolver, a multi-provider **Model Router**, and a stdio **MCP server**.

## 1. System Architecture (Single Control Plane)

Every desktop action, observation, and permission decision—from the UI, CLI, daemon, instant commands, UI memory, AI models, or MCP—flows through **one guarded control plane**:

```mermaid
flowchart TD
    User["User (Hotkey / Orb / Pill / Tray / CLI)"] --> UI["Slint Windows (Main, Confirm, Setup, Command Bar)<br/>+ Win32 Layered Surface & Cursor"]
    HostClient["MCP Client<br/>(Antigravity, Claude Code, Codex, Cursor)"] <-->|JSON-RPC stdio| MCP["MCP Server<br/>src/mcp.rs + src/delegation.rs"]

    UI --> HostApi["Host / LocalHost<br/>src/host/local.rs + src/host/ui_overlay.rs"]
    MCP --> Control["ControlHandle -> Owner<br/>src/control/owner.rs"]
    HostApi --> Control

    Control --> Policy["PolicyGate + evaluate_permission_gate + Preflight<br/>src/control/{policy,permission,work}.rs"]
    Control --> Instant["Instant Grammar & Direct Ops<br/>src/instant/ + src/grammar/"]
    Control --> Memory["4-Tier UI Memory<br/>src/memory/"]
    Control --> Models["Model Router, Failover & Health<br/>src/models/ + config/models.toml"]
    Models <--> CredMan["Windows Credential Manager<br/>src/config/credman.rs"]

    Policy --> Driver["Driver & Verification<br/>src/desktop/driver.rs + src/control/execution.rs"]
    Driver --> Desktop["DesktopBackend (Win32)<br/>src/desktop/win32/"]
    Desktop --> UIA["UI Automation Worker & ElementCache<br/>src/desktop/semantic/{uia,cache}.rs"]
    Desktop --> OCR["Offline WinRT OCR<br/>src/desktop/semantic/ocr.rs"]
    Desktop --> Capture["DXGI / BitBlt Capture<br/>(WDA_EXCLUDEFROMCAPTURE)"]
    Desktop --> Input["Stamped SendInput<br/>(INPUT_MARKER)"]
    Desktop --> Shield["Privacy Shield<br/>src/privacy_shield.rs"]

    Policy --> Log["Redacted JSONL Action, Trace & Accuracy Logs<br/>src/telemetry/{action_log,trace,ledger}.rs"]
```

- **UI boundary (in-process, no bypass):** `aries ui` initializes the control runtime **before** launching the Slint UI (`src/main.rs::launch_ui_runtime`), creates `LocalHost` over `ControlHandle`, and hands a paired `UiOverlayBridge` exclusively to `ui::app::launch_desktop_ui`. There is **no** child `aries.exe run` model runner from the UI, **no** `pill_runtime.toml`, and **no** UI-side Win32 input injection (`src/ui/executor.rs` only routes through `Host` and records outcomes).
- **Physical confirmation bridge:** `UiOverlayBridge` (`src/host/ui_overlay.rs`) is intentionally excluded from `Host`, `ControlHandle`, IPC, MCP, and model surfaces. Confirming a review prompt requires a move-only `PhysicalConfirmToken` minted only when `src/control/physical_gate.rs` attests recent real physical input and matching `(review_id, presentation_id)`.
- **Own-window protection:** `is_own_process_id` blocks Aries from clicking or typing into its own windows (including child processes).
- **Capture exclusion:** overlay windows use `WDA_EXCLUDEFROMCAPTURE` so screenshots never include Aries's own HUD or cursor.
- **Physical input attestation:** `src/control/physical_gate.rs` tracks `WH_KEYBOARD_LL` / `WH_MOUSE_LL` timestamps so **Enable Full** and **Allow once** only accept real physical user input.
- **Untrusted data provenance (defense in depth):** `UntrustedText` (`src/context/untrusted.rs`) wraps external text with `<untrusted_data source="...">` envelopes across all 7 channels (`Screen`, `Uia`, `Ocr`, `WindowTitle`, `Memory`, `Transcript`, `Mcp`), escaping embedded fence markers and offering redacted helpers. Labels are defense-in-depth only; `evaluate_permission_gate`, `PolicyGate`, own-window checks, and preflight remain the sole security boundary.

## 2. 4-Tier Action & UI Memory Algorithm

Aries avoids paying a model twice for the same action by resolving requests strictly from fastest/cheapest to most expensive, stopping at the first tier that works:

```mermaid
flowchart LR
    Req["User Request"] --> T1{"1. Direct?<br/>Win32 API / Shortcut / Instant"}
    T1 -->|yes| Exec["Execute & Log (0 model calls)"]
    T1 -->|no| T2{"2. Saved UIA Selector?<br/>app, class, type, name/id"}
    T2 -->|match & valid| Exec
    T2 -->|miss / invalid| T3{"3. Saved Relative Position?<br/>edge-relative + version/DPI/theme"}
    T3 -->|visual check OK| Exec
    T3 -->|stale / mismatch| T4["4. AI Model<br/>(UIA / offline OCR first, cropped screenshot if needed)"]
    T4 --> Verify{"Action verified?<br/>& not password field"}
    Verify -->|yes| Save["Save redacted & atomically<br/>to %LOCALAPPDATA%\\Aries"] --> Exec
    Verify -->|no| Fail["Report plainly (do not save)"]
```

- Password-field entries are **never** saved to memory.
- `SessionJournal` (`src/memory/session_journal.rs`) and `src/memory/store.rs` run `privacy_shield::redact_secrets` before persistence so secrets are never written verbatim.
- Revision-bound `ElementCache` (`src/desktop/semantic/cache.rs`) caches semantic lookups for `src/control/work.rs` and invalidates on observation/topology/window revision changes.
- Offline `WinRtOcr` (`src/desktop/semantic/ocr.rs`, backed by `Windows.Media.Ocr` with zero network calls or model downloads) provides label lookup fallback bound to the observation/viewport raster; recognized text is wrapped with `UntrustedText::ocr`.
- Saved UIA selectors are **never deleted on timeout**; they are deleted only when a completed search in the target window returns no match (`Ok(None)`).
- Every request through the resolver writes a redacted `RequestTraceRecord` to `%LOCALAPPDATA%\Aries\telemetry\request_trace-YYYY-MM-DD.jsonl` — never typed text or screen content.

## 3. Permission Gate & Safety Flow

Every action—whether from the UI, instant commands, UI memory, AI models, or MCP—passes through `PolicyGate` and `evaluate_permission_gate`:

```mermaid
flowchart TD
    Act["Proposed Action / Update"] --> Hard{"Hard Block?<br/>download-pipe-to-shell, own-window,<br/>mode-escalation phrase"}
    Hard -->|yes| Deny["Block & Log (Both Modes)"]
    Hard -->|no| Mode{"Permission Mode?"}

    Mode -->|Full| Preflight["TargetBinding Preflight &<br/>Loop / Replan Guards"]
    Mode -->|Ask default| Pw{"Password field<br/>typing?"}
    Pw -->|yes| DenyPw["Refuse (Ask Mode)"]
    Pw -->|no| Risk{"Risky category?<br/>Send, Upload, Attach, Share,<br/>Delete, Pay, Creds, Install, Shell, Settings"}
    Risk -->|no| Preflight
    Risk -->|yes| Confirm["Local ConfirmPrompt<br/>(Focus on Deny, 30s timeout)"]
    Confirm -->|Physical Allow once| Preflight
    Confirm -->|Deny / Esc / Timeout| Deny

    Preflight --> Run["Driver Executes<br/>(Background UIA if pinned, else Stamped SendInput)"]
    Run --> UIPI{"Elevated / UAC<br/>os error 5?"}
    UIPI -->|yes| Plain["Plain-English Error (No Retry)"]
    UIPI -->|no| Verify["Post-Action Verify<br/>(no blind retry on AppliedUnverified)"]
    Verify --> Log["Append Redacted ActionLogRecord"]
```

- **Mode switching lock (in-memory only):** Aries **always starts in `Ask` mode**. Any stored permission-mode record in Windows Credential Manager is ignored and deleted. `FullModeToken` can only be issued from the local Aries UI after a one-time warning with physical-input attestation (or interactive TTY in CLI) and sets `Full` mode **in memory only** for the current process run. CLI flags, config files, screen text, models, and MCP cannot switch to Full mode.
- **Scoped execution grants:** `GrantScope::{Observe, Actuate}` and `MAX_GRANT_TTL` (15 minutes) in `src/control/owner/authority.rs` scope lease ownership. `Observe` cannot authorize desktop actuation, and no grant scope can elevate permission mode to `Full`.
- **The mandatory floor cannot be waived:** risky categories, unknown click labels, and protected or unknown focus always require review, and no model decider or MCP client can lower that.
- **Approval binding:** Every Ask-mode approval binds `app`, `window_title`, `window_id`, `process_id`, `element_id`, and `payload_hash` (FNV-1a hash; no plaintext stored). Any change cancels approval.
- **Expanded Ask-mode triggers:** send/submit chords (`Ctrl+Enter`), Run dialog (`Win+R`), keyboard delete (`Delete`/`Del`), unnamed or icon-only click targets, and non-English send/delete labels require confirmation.
- **No blind retry:** `LoopTracker` (`src/control/autonomy.rs`) stops repeated identical actions and stagnant 2-step cycles; `ReplanGuard::check_before_action` (`src/control/owner/dialogue/turn.rs`) blocks unverified blind retries; failed post-action capture records `AppliedUnverified` without re-sending input.

## 4. Control, Takeover & Stop State Machine

```mermaid
stateDiagram-v2
    [*] --> Ready
    Ready --> Planning: Submit command
    Planning --> Acting: Step admitted by gate
    Acting --> WaitingForYou: Optional user-input / focus wait
    WaitingForYou --> Acting: Quiet window & safe focus
    Acting --> Reviewing: Risky action in Ask mode
    Reviewing --> Acting: Physical Allow once
    Reviewing --> Ready: Deny / Esc / Timeout
    Acting --> Paused: Manual Pause or optional<br/>Mouse/Keyboard pause switch
    Paused --> Ready: User clicks Resume
    Planning --> Terminated: Stop / single Esc / Alt+S / Ctrl+Alt+S
    Acting --> Terminated: Stop / single Esc / Alt+S / Ctrl+Alt+S
    WaitingForYou --> Terminated: Stop / single Esc / Alt+S / Ctrl+Alt+S
    Paused --> Terminated: Stop / single Esc / Alt+S / Ctrl+Alt+S
    Terminated --> [*]: release_all_inputs()
```

- **Single Escape terminates immediately:** in `src/control/owner/intervention.rs`, one physical press of `Escape` interrupts and terminates the active task immediately (releasing held inputs, no double-Esc required).
- **Synthetic input immunity:** keys and pointer events injected by Aries carry `INPUT_MARKER` and never trigger stop or takeover.

## 5. Wired vs. Deferred Subsystem Status

| Feature | Status | Location | Notes |
| --- | --- | --- | --- |
| Single in-process UI control plane (`LocalHost` + `UiOverlayBridge`) | **Wired** | `src/main.rs`, `src/host/{local,ui_overlay}.rs`, `src/ui/executor.rs` | No `aries.exe run` child runner, no `pill_runtime.toml`, no UI Win32 input injection |
| Revision-bound `ElementCache` | **Wired** | `src/desktop/semantic/cache.rs`, `src/control/work.rs` | Used during semantic node/query resolution |
| Offline `WinRtOcr` | **Wired** | `src/desktop/semantic/ocr.rs` | `Windows.Media.Ocr` only (no network, no extra crates); output fenced via `UntrustedText::ocr` |
| Gated background UIA actions | **Wired** | `src/desktop/driver.rs`, `src/desktop/win32.rs`, `src/desktop/semantic/uia.rs` | `background_click`, `background_scroll`, `background_set_value` behind `TargetBinding` preflight (`ARIES_BACKGROUND_CLICK=0` opts out) |
| Event-assisted verification helper | **Wired (hook ready)** | `src/control/execution.rs`, `src/control/work.rs` | `verify_with_optional_event` / `verify_by_event`; currently called with `None` event source in `work.rs` |
| `ReplanGuard::check_before_action` & `LoopTracker` | **Wired** | `src/control/owner/dialogue/turn.rs`, `src/control/autonomy.rs` | Blocks repeated identical steps, stagnant 2-step cycles, and unverified retries |
| `UntrustedText` provenance envelopes (7 sources) | **Wired** | `src/context/untrusted.rs` | Covers `Screen`, `Uia`, `Ocr`, `WindowTitle`, `Memory`, `Transcript`, `Mcp` |
| Pre-persistence secret redaction | **Wired** | `src/memory/session_journal.rs`, `src/memory/store.rs`, `src/privacy_shield.rs` | Redacts before serialization/storage |
| `FailoverBrain` & `ProviderHealthTracker` | **Wired** | `src/models/routing.rs`, `src/models/resilience.rs` | Cooldowns, half-open probes, privacy boundary, and no-replay after action emission |
| `TurnPolicy` voice turn state machine | **Wired** | `src/audio/turn_policy.rs` | Deterministic wake/endpointing/mute/barge-in/stop; previews never execute |
| Redacted `PointerAccuracyRecord` | **Wired** | `src/models/motor/telemetry.rs`, `src/telemetry/ledger.rs` | Logs redacted grounding accuracy without raw secrets |
| `GrantScope::{Observe, Actuate}` & `MAX_GRANT_TTL` | **Wired** | `src/control/owner/authority.rs` | 15-minute max grant TTL; `Observe` cannot actuate |
| Win32 background-input restoration | **Deferred (Phase 3)** | — | Out of scope for Phase 5 automated fault matrix |
| Clipboard-preserving paste | **Deferred (Phase 3)** | — | Out of scope for Phase 5 automated fault matrix |

## 6. Key Directory Map

| Path | Responsibility |
| --- | --- |
| `src/host/` | `Host` trait, `LocalHost` over `ControlHandle`, `IpcHost`, and in-process `UiOverlay` / `UiOverlayBridge` |
| `src/control/` | `Owner`, `SafetyAdmission`, `PolicyGate`, `permission.rs`, `physical_gate.rs`, `autonomy.rs`, `work.rs`, `execution.rs`, `owner/authority.rs`, `owner/intervention.rs` |
| `src/context/untrusted.rs` | `UntrustedText` / `UntrustedSource` provenance envelopes and fence escaping |
| `src/desktop/driver.rs`, `src/desktop/win32/` | `Driver`, Win32 capture, coordinate mapping, preflight, focus/own-window guard, open-app reuse (`plan.rs`), stamped `SendInput` |
| `src/desktop/semantic/` | `uia.rs` (`WarmUiaClient`), revision-bound `cache.rs` (`ElementCache`), offline `ocr.rs` (`WinRtOcr`) |
| `src/audio/turn_policy.rs` | Deterministic voice turn state machine, barge-in, and committed-only utterance envelopes |
| `src/instant/`, `src/grammar/` | Zero-model instant commands and command parser |
| `src/memory/` | 4-tier UI memory `store.rs`, `session_journal.rs` (pre-persistence redaction), and resolver |
| `src/models/` | Provider adapters, `routing.rs` (`FailoverBrain`), `resilience.rs` (`ProviderHealthTracker`), `motor/telemetry.rs` (`PointerAccuracyRecord`), `siwc_auth.rs`, `brain/{reasoning_policy,streaming,siwc_responses}.rs` |
| `src/privacy_shield.rs` | Local Privacy Shield sensitive-app/domain list and secret redaction |
| `src/ui/`, `ui/` | Slint windows (`main_window.slint`, `command_bar.slint`, `confirm_prompt.slint`, `confirm_send.slint`, `setup_wizard.slint`, `theme.slint`, plus 1 shared component `.slint` file) + Win32 layered `surface_win32.rs` (`38×38` Orb, `364×42` Pill, `332 px` Panel height) & `cursor_win32.rs` + `quota_vm.rs` & `sessions.rs` |
| `src/mcp.rs`, `src/delegation.rs` | Stdio JSON-RPC MCP server (12 tools: `desktop_observe`, `desktop_act`, `overlay_annotate`, `session_status`, `session_resume`, `session_stop`, `consult_host_agent`, `list_windows`, `find_element`, `read_text`, `wait_for`, `run_command`) |
| `src/doctor.rs` | Plain-English readiness diagnostics (keys, local/remote providers, UIPI/UAC) |
| `src/diagnostics_export.rs` | Redacted diagnostics bundle builder (library module) |
| `src/connect/` | Non-destructive MCP registration for coding agent hosts |
| `src/telemetry/{action_log,trace,ledger}.rs` | Private-ACL redacted JSONL action ledger, timing traces, and pointer accuracy records |
| `config/models.toml` | Provider/model catalog, free-tier quotas, image support, and routing defaults (embedded via `include_str!` with disk override; default routing currently `gemini-3.5-flash` planner, `gemini-3.5-flash-lite` fast, `local` decider) |
| `skills/aries/SKILL.md` | Agent skill describing Aries setup, MCP tools, and safety rules |

### Default Global Hotkeys

Registered in `src/ui/app.rs` (`RegisterHotKey` using constants from `src/ui/mod.rs`) and detected in `src/desktop/win32/input.rs` (`KeyEdges`):

- **`Alt+A`:** open/focus the floating Pill command bar (`DEFAULT_COMMAND_BAR_HOTKEY`)
- **`Alt+S`** (and **`Ctrl+Alt+S`** detected in `KeyEdges`): global stop hotkey, releases held inputs (`DEFAULT_STOP_HOTKEY`)
- **`Alt+Space`:** toggle microphone (`DEFAULT_MIC_HOTKEY`)
- **`Esc`:** stop/terminate active task immediately (`src/control/owner/intervention.rs`), deny confirmation, or step back (`Panel → Pill → Orb`)
- **`F8`:** interrupt active action on physical `VK_F8` (`src/desktop/win32/input.rs`, even when keyboard pause is off)

> **Note on `src/desktop/x11/`:** Legacy Linux/X11 files remain in the tree; `src/desktop/mod.rs` only compiles `win32` on Windows 11.
