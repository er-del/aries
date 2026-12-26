# Aries MCP Server

`aries mcp` runs a line-delimited JSON-RPC 2.0 server over stdio. Stdout is reserved strictly for JSON-RPC frames; every desktop request passes through Aries's unified permission gate and control runtime.

## Tools (7)

| Tool | Purpose |
| --- | --- |
| `desktop_observe` | Capture a HUD-free JPEG (supports `monitor_id`, `roi`, `max_size`, `include_image`, `since_observation_id`) and return the `envelope`. |
| `desktop_act` | Submit one action (`text`, `key`, `click`, `move`, `drag`, `scroll`, `inspect`, `wait`, `hold`, `release`, `release_all`, overlay shapes, or `semantic_action`). Rejects `confirm: true`. |
| `overlay_annotate` | Draw shapes (`circle`, `box`, `normalized_rect`, `arrow`, `label`) on the click-through overlay, or pass `shapes: []` to clear. |
| `session_status` | Read `state`, `permission_mode`, `host_capabilities`, look up a result (`get_result`), or take a queued HUD command (`take_command`). |
| `session_resume` | Read-only check of whether local control has resumed; cannot clear a pause, stop, edit, or pending review. |
| `session_stop` | Stop automation immediately, release held inputs, and flush audio. |
| `consult_host_agent` | Typed delegation tool accepting a command, compact context/envelope, optional `frame_ref` or `include_screenshot`, `fast_path` hint, `hints`, and strict `deadline_ms` (`100..=60000`). |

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
                MCP->>Gate: Re-check state & generation, run Dispatcher::act
                alt Review required (Ask mode)
                    MCP-->>Caller: review_required + review_id (stops cleanly)
                else Hard block / refusal
                    MCP-->>Caller: isError + policy_denied (held_inputs_released = true)
                end
            end
            MCP-->>Caller: executed + step results
        end
    end
```

### Delegation Error Codes

| Code | Meaning |
| --- | --- |
| `timeout` | `deadline_ms` budget expired before observation or `action_plan` completed. |
| `host_unavailable` | Session is stopped/paused/unavailable or step cannot execute right now. |
| `stale_observation` | `session_id`, `generation_id`, `scene_revision`, or `frame_ref` no longer matches live state. |
| `policy_denied` | Refused by hard blocks, own-window guard, permission policy, or disallowed fields. |
| `review_required` | Ask-mode confirmation is required; execution paused awaiting local human approval. |
| `invalid_request` | Malformed arguments, empty/oversized plan (`1..=8`), or forbidden fields (e.g., `confirm: true`). |

## Connecting a Coding Agent

Print the exact stdio entry (read-only):

```powershell
.\target\release\aries.exe mcp --print-config
```

Register non-destructively in a supported host (writes only the `aries` entry; handles empty 0-byte JSON config files):

```powershell
.\target\release\aries.exe connect antigravity     # ~/.gemini/config/mcp_config.json
.\target\release\aries.exe connect claude-code     # ~/.claude.json
.\target\release\aries.exe connect cursor          # ~/.cursor/mcp.json
.\target\release\aries.exe connect codex           # ~/.codex/config.toml
.\target\release\aries.exe connect opencode        # ~/.config/opencode/opencode.json
.\target\release\aries.exe connect github-copilot  # ~/.copilot/mcp-config.json
```

Manual entry for Antigravity / Claude Code / Cursor (`mcpServers`):

```json
{
  "mcpServers": {
    "aries": {
      "command": "C:\\Users\\Lenovo\\Desktop\\Aries\\target\\release\\aries.exe",
      "args": ["mcp"]
    }
  }
}
```

## Safety Invariants

- Every `desktop_act` and `consult_host_agent` action passes the same permission gate as local UI commands.
- MCP callers **cannot** switch to Full mode, pass `confirm: true`, or approve a pending confirmation.
- On `session_stop`, cancellation, or refusal, held inputs are released cleanly.
