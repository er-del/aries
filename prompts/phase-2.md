# Phase 2: instant commands and UI memory

Read `PROGRESS.md`, `PLAN.md`, and these parts of `ARIES_PROMPT.md`: "Rules", "Agent loop", "UI memory".

1. Port the instant command grammar: scroll, tabs, zoom, key presses, click, type, open app, minimize, close.
2. Build the four lookup steps in order: direct, saved UI Automation selector, saved position, model. For the model step, use the provider code already copied from DeskDive.
3. Store memory in `%LOCALAPPDATA%\Aries`, with a format version so later updates can migrate it.
4. Log which step resolved each action and how many model calls it used.

**Done when**, with tests for each:
- A repeated request makes zero model calls.
- A saved target still works after its window moves or resizes.
- A stale entry is detected, discarded and found again, without clicking the wrong thing.
- Nothing is saved from password fields.
- One live run against your own test window works. Ask me first.
