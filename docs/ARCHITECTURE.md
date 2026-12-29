# Aries Architecture

Aries is a single-binary Windows 11 (x64) Rust application combining a **Slint** desktop UI, native **Win32 layered** floating surfaces (`Orb / Pill / Panel` and `Aries.Cursor`), a guarded **Control Runtime**, a **4-tier UI memory** resolver, a multi-provider **Model Router**, and a stdio **MCP server**.

## 1. System Architecture

```mermaid
flowchart TD
    User["User (Hotkey / Orb / Pill / Tray / CLI)"] --> UI["Slint Windows (Main, Confirm, Setup)<br/>+ Win32 Layered Surface & Cursor"]
    Host["MCP Client<br/>(Antigravity, Claude Code, Codex, Cursor)"] <-->|JSON-RPC stdio| MCP["MCP Server<br/>src/mcp.rs + src/delegation.rs"]

    UI --> Control["Control Runtime<br/>src/control/owner.rs"]
    MCP --> Control

    Control --> Gate["Unified Permission Gate<br/>src/control/permission.rs + admission.rs"]
    Control --> Instant["Instant Grammar & Direct Ops<br/>src/instant/ + src/grammar/"]
    Control --> Memory["4-Tier UI Memory<br/>src/memory/"]
    Control --> Models["Model Router & Providers<br/>src/models/ + config/models.toml"]
    Models <--> CredMan["Windows Credential Manager<br/>src/config/credman.rs"]

    Gate --> Desktop["Win32 Desktop Layer<br/>src/desktop/win32/"]
    Desktop --> UIA["UI Automation Worker<br/>--aries-uia-worker"]
    Desktop --> Capture["DXGI / BitBlt Capture<br/>(WDA_EXCLUDEFROMCAPTURE)"]
    Desktop --> Input["Stamped SendInput<br/>(INPUT_MARKER)"]

    Gate --> Log["Redacted JSONL Action & Trace Logs<br/>src/telemetry/{action_log,trace}.rs"]
```

- **Own-window protection:** `is_own_process_id` blocks Aries from clicking or typing into its own windows (including child processes).
- **Capture exclusion:** overlay windows use `WDA_EXCLUDEFROMCAPTURE` so screenshots never include Aries's own HUD or cursor.
- **Physical input attestation:** `physical_gate.rs` tracks `WH_KEYBOARD_LL` / `WH_MOUSE_LL` timestamps so **Enable Full** and **Allow once** only accept real physical user input.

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
    T3 -->|stale / mismatch| T4["4. AI Model<br/>(UIA first, cropped screenshot if needed)"]
    T4 --> Verify{"Action verified?<br/>& not password field"}
    Verify -->|yes| Save["Save atomically to %LOCALAPPDATA%\\Aries"] --> Exec
    Verify -->|no| Fail["Report plainly (do not save)"]
```

- Password-field entries are **never** saved to memory.
- Saved UIA selectors are **never deleted on timeout** (`uia_timeout = 1500 ms` provisional default; cold baseline max was `3,084 ms`, repeat max `1,241 ms`); they are deleted only when a completed search in the target window returns no match (`Ok(None)`).
- If a saved entry fails verification after an app update, move, or resize, Aries discards it and falls back to the model.
- Every request through `FourTierResolver` writes a redacted `RequestTraceRecord` (`memory_tier`, stage durations, `retries`, `uia_timeout_fallback`, `outcome`, sanitized `error`) to `%LOCALAPPDATA%\Aries\telemetry\request_trace-YYYY-MM-DD.jsonl` — never typed text or screen content.

## 3. Permission Gate & Safety Flow

Every action—whether from the UI, instant commands, UI memory, AI models, or MCP—passes through `evaluate_permission_gate`:

```mermaid
flowchart TD
    Act["Proposed Action / Update"] --> Hard{"Hard Block?<br/>download-pipe-to-shell, own-window,<br/>mode-escalation phrase"}
    Hard -->|yes| Deny["Block & Log (Both Modes)"]
    Hard -->|no| Mode{"Permission Mode?"}

    Mode -->|Full| Run["Execute via Stamped SendInput"]
    Mode -->|Ask default| Pw{"Password field<br/>typing?"}
    Pw -->|yes| DenyPw["Refuse (Ask Mode)"]
    Pw -->|no| Risk{"Risky category?<br/>Send, Delete, Pay, Creds,<br/>Install, Shell, Settings"}
    Risk -->|no| Run
    Risk -->|yes| Confirm["Local ConfirmPrompt<br/>(Focus on Deny, 30s timeout)"]
    Confirm -->|Physical Allow once| Run
    Confirm -->|Deny / Esc / Timeout| Deny

    Run --> UIPI{"Elevated / UAC<br/>os error 5?"}
    UIPI -->|yes| Plain["Plain-English Error (No Retry)"]
    UIPI -->|no| Log["Append Redacted ActionLogRecord"]
```

- **Mode switching lock (in-memory only):** Aries **always starts in `Ask` mode**. Any stored `aries/permission_mode` value in Windows Credential Manager is ignored and deleted. `FullModeToken` can only be issued from the local Aries UI after a one-time warning (or interactive TTY in CLI) and sets `Full` mode **in memory only** for the current process run. CLI, config files, screen text, models, and MCP cannot switch to Full mode.
- **The mandatory floor cannot be waived:** risky categories, unknown click labels and protected or unknown focus always require review, and no model decider or MCP client can lower that. Only after the floor passes may a decider `RiskEscalation::Allow` run the action (`Review` keeps it). Pointer moves and scrolls that pass the floor run without asking the decider. The unknown-label rule covers clicks by name only, so an unflagged click on a point or element relies on the decider.
- **Approval binding:** Every Ask-mode approval binds `app`, `window_title`, `window_id`, `process_id`, `element_id`, and `payload_hash` (FNV-1a hash; no plaintext stored). Any change cancels approval with `TargetChanged`.
- **Expanded Ask-mode triggers:** send/submit chords (`Ctrl+Enter`), Run dialog (`Win+R`), keyboard delete (`Delete`/`Del`), unnamed or icon-only click targets, and non-English send/delete labels require confirmation.

## 4. Control, Multitasking & Stop State Machine

```mermaid
stateDiagram-v2
    [*] --> Ready
    Ready --> Planning: Submit command
    Planning --> Acting: Step admitted by gate
    Acting --> WaitingForYou: User typing / window switched<br/>(default switches OFF)
    WaitingForYou --> Acting: Quiet window & safe focus
    Acting --> Reviewing: Risky action in Ask mode
    Reviewing --> Acting: Physical Allow once
    Reviewing --> Ready: Deny / Esc / Timeout
    Acting --> Paused: Manual Pause or optional<br/>Mouse/Keyboard pause switch
    Paused --> Ready: User clicks Resume
    Planning --> Terminated: Stop / single Esc / Ctrl+Alt+S
    Acting --> Terminated: Stop / single Esc / Ctrl+Alt+S
    WaitingForYou --> Terminated: Stop / single Esc / Ctrl+Alt+S
    Paused --> Terminated: Stop / single Esc / Ctrl+Alt+S
    Terminated --> [*]: release_all_inputs()
```

- **Synthetic input immunity:** keys and pointer events injected by Aries carry `INPUT_MARKER` and never trigger stop or takeover.

## 5. Key Directory Map

| Path | Responsibility |
| --- | --- |
| `src/control/` | `Owner`, `SafetyAdmission`, `permission.rs` gate, `physical_gate.rs`, `autonomy.rs` loop tracker, `turn_prep.rs`, stop/intervention |
| `src/desktop/win32/` | Win32 capture, focus/own-window guard, open-app reuse (`plan.rs`), stamped `SendInput` |
| `src/instant/`, `src/grammar/` | Zero-model instant commands and command parser |
| `src/memory/` | 4-tier UI memory store, `session_journal.rs`, and resolver |
| `src/models/` | Provider adapters (OpenAI-compat, Gemini HTTP/Live, Anthropic, DeepSeek, Qwen Omni Realtime, Ollama/LM Studio, ChatGPT SIWC via `siwc_auth.rs` & `brain/siwc_responses.rs`), `brain/{reasoning_policy,streaming}.rs`, routing, consent |
| `src/privacy_shield.rs` | Local Privacy Shield sensitive-app/domain list and secret redaction |
| `src/ui/`, `ui/` | Slint windows (`main_window`, `confirm_prompt`, `setup_wizard`, `command_bar`, `benson_components`) + Win32 layered `surface_win32.rs` (`38×38` constellation Orb, `364×42` Pill, `332 px` Panel height) & `cursor_win32.rs` + `quota_vm.rs` & `sessions.rs` |
| `src/mcp.rs`, `src/delegation.rs` | Stdio JSON-RPC MCP server (12 tools) and typed host-agent delegation |
| `src/doctor.rs` | Plain-English readiness diagnostics (keys, local/remote providers, UIPI/UAC) |
| `src/diagnostics_export.rs` | Redacted diagnostics bundle builder (library module; UI export button planned) |
| `src/connect/` | Non-destructive MCP registration for coding agent hosts |
| `src/telemetry/{action_log,trace}.rs` | Private-ACL redacted JSONL action ledger and per-request timing trace |
| `config/models.toml` | Provider/model catalog, free-tier quotas, image support, and routing defaults (embedded via `include_str!` with disk override) |
| `skills/aries/SKILL.md` | Agent skill describing Aries setup, MCP tools, and safety rules |

### Default Global Hotkeys

Registered in `src/ui/app.rs` (`src/ui/mod.rs` constants) and `src/desktop/win32/input.rs`:

- **`Alt+A`:** open/focus the floating Pill command bar (`DEFAULT_COMMAND_BAR_HOTKEY`)
- **`Alt+S`** (and **`Ctrl+Alt+S`** detected in `KeyEdges`): global stop hotkey, releases held inputs (`DEFAULT_STOP_HOTKEY`)
- **`Alt+Space`:** toggle microphone (`DEFAULT_MIC_HOTKEY`)
- **`Esc`:** stop active task, deny confirmation, or step back (`Panel → Pill → Orb`)
- **`F8`:** interrupt active action (even when keyboard pause is off)

> **Note on `src/desktop/x11/`:** Legacy Linux/X11 files inherited from DeskDive remain in the tree; `src/desktop/mod.rs` only compiles `win32` on Windows 11.
