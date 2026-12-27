# Phase 4: permission modes, stop and takeover

Read `PROGRESS.md`, `PLAN.md`, and these parts of `ARIES_PROMPT.md`: "Rules", "Permission modes".

1. Put one gate in front of every action, whether it comes from a model, memory, an instant command or MCP.
2. Build Ask and Full modes. Until the window exists (Phase 5), switch modes with an interactive local command that needs typed confirmation.
3. Build the global stop hotkey and pause on my own mouse or keyboard input. Release held keys and buttons.
4. Add the local action log.

**Done when**, with tests for each:
- Every risky category waits for me in Ask mode and runs unprompted in Full mode.
- No model output, MCP call, tool call, file edit by Aries or screen text can switch Full on.
- Aries cannot act on its own windows.
- No path reaches the input layer without passing the gate.
- Stop and takeover work in both modes.

State in your report what Full mode cannot protect against.
