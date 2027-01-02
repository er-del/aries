# Aries MCP Server

`aries mcp` runs a line-delimited JSON-RPC 2.0 server over stdio. Stdout is reserved strictly for JSON-RPC frames; every desktop request passes through Aries's unified permission gate and control runtime.

## Tools (12)

| Tool | Purpose |
| --- | --- |
| `desktop_observe` | Capture a HUD-free JPEG (supports `monitor_id`, `roi`, `max_size`, `include_image`, `since_observation_id`) and return the `envelope`. |
| `desktop_act` | Submit one action (`text`, `key`, `click`, `move`, `drag`, `scroll`, `inspect`, `wait`, `hold`, `release`, `release_all`, overlay shapes, or `semantic_action`). Supports `dry_run: true`, UIA-first `inspect` by query, and focused readback verification (`typed_verified`). Rejects `confirm: true`. |
| `overlay_annotate` | Draw shapes on the click-through overlay labeled `[MCP: <client>]` (`drawn_by`), or pass `shapes: []` to clear. Blocked while a confirmation window is visible. |
| `session_status` | Read `state`, `permission_mode`, `host_capabilities`, look up a result (`get_result`), or take a queued HUD command (`take_command`). |
| `session_resume` | Read-only check of whether local control has resumed; cannot clear a pause, stop, edit, or pending review. |
| `session_stop` | Stop automation immediately, release held inputs, and flush audio. Pressing `Esc` stops the active task while keeping the stdio MCP connection alive. |
| `consult_host_agent` | Typed delegation tool accepting a command, compact context/envelope, optional `frame_ref` or `include_screenshot`, `fast_path` hint, `hints`, and strict `deadline_ms` (`100..=60000`). Preserves error codes and `step` numbers; timeout cancels the waiting job. |
| `list_windows` | List open visible desktop windows (apps, IDs, titles, classes). Tagged `untrusted_screen_text`. |
| `find_element` | Search UI Automation elements by `name` and/or `role` with optional `window_id`; if `window_id` is supplied and invalid or missing, returns `invalid_window_id` / `window_not_found` instead of searching another window. Password fields never expose bounds. |
| `read_text` | Read text from a window or element via UI Automation. Password fields are always refused/redacted. |
| `wait_for` | Wait up to `timeout_ms` (`100..=30000`) for a window, element, or text (cancellable on stop/Esc). |
| `run_command` | Run an instant command or verified saved UI memory action with **zero model calls**, observing the window just before acting so preflight checks stay intact. Reports `source: "instant" | "memory" | "none"` through the same permission gate. |

No MCP tool approves actions, changes the permission mode, runs shell commands directly, or deletes files.

## `consult_host_agent` Delegation Flow

```mermaid
sequenceDiagram
    participant Caller as Aries / Caller
    participant MCP as aries mcp (src/mcp.rs)
    participant Host as Connected Host AI Model
    participant Gate as Control Runtime & Gate

    Caller->>MCP: consult_host_agent(command, envelope, frame_ref?, fast_path, deadline_ms)
    MCP->>Gate: Verify state, generation_id, scene_revision, frame_ref
    alt Stale or blocked
        MCP-->>Caller: isError + stale_observation / host_unavailable
    else Valid (no response yet)
        MCP-->>Host: awaiting_host_response + routing (fast_path | single_agent | multi_agent)
        Note over Host: fast_path skips sub-agents;<br/>otherwise consults vision / ui_grounding agents
        Host->>MCP: consult_host_agent(command, response: action_plan | answer | clarify)
        alt answer / clarify
            MCP-->>Caller: answered / clarify (inputs_sent = 0)
        else action_plan (1..=8 steps inside deadline_ms)
            loop Each step
                MCP->>Gate: Re-check state & generation, refresh observation, run Dispatcher::act
                alt Review required (Ask mode)
                    MCP-->>Caller: review_required + step + review_id (stops cleanly)
                else Hard block / bad input / stale
                    MCP-->>Caller: isError + real code + step (held_inputs_released = true)
                else Deadline exceeded
                    MCP->>Gate: stop() cancels waiting job
                    MCP-->>Caller: isError + timeout
                end
            end
            MCP-->>Caller: executed + step results
        end
    end
```

### Delegation Error Codes

| Code | Meaning |
| --- | --- |
| `timeout` | `deadline_ms` budget expired; waiting job inside `Owner` is cancelled. |
| `host_unavailable` | Session is stopped/paused/unavailable or step cannot execute right now. |
| `stale_observation` | `session_id`, `generation_id`, `scene_revision`, or `frame_ref` no longer matches live state. |
| `policy_denied` | Refused by hard blocks, own-window guard, permission policy, or disallowed fields. |
| `review_required` | Ask-mode confirmation is required; execution paused awaiting local human approval. |
| `invalid_request` | Malformed arguments, `-32602` step error, empty/oversized plan (`1..=8`), or forbidden fields. |

## MCP Confirmation Pipe (Ask Mode)

When `aries ui` is running, standalone `aries mcp` connects to its per-user named pipe (`\\.\pipe\aries-confirm-<sid>`):
- Opens the local confirmation surface with the action summary and risk. The client name is not currently displayed on the card.
- **Only** a real physical click/keypress attested by `control::physical_gate` returns `allow: true, verified_physical: true`.
- Timeout (30 s), Esc, Deny, synthetic input, or no running Aries app denies (fail-closed).

## Connecting a Coding Agent

```powershell
.\target\release\aries.exe mcp --print-config
.\target\release\aries.exe connect antigravity     # ~/.gemini/config/mcp_config.json
```

Also supports `claude-code`, `cursor`, `codex`, `opencode`, and `github-copilot` (handles empty 0-byte JSON config files).

## Safety Invariants

- Every `desktop_act`, `consult_host_agent`, and `run_command` action passes the same permission gate as local UI commands.
- Split-text/key/paste/delegated payloads (`ENABLE ` + `FULL`, `aries mode full`, `curl ... | sh`) are blocked before the final part reaches the desktop.
- Every tool rejects unknown JSON fields with `-32602`.
- All text returned by `list_windows`, `find_element`, `read_text`, and `wait_for` is tagged `"data_trust": "untrusted_screen_text"`.
