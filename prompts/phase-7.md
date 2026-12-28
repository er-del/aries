# Phase 7: live voice

Read `PROGRESS.md`, `PLAN.md`, and `ARIES_PROMPT.md`: "Rules",
"Permission modes", "Providers", "Voice". This replaces push to talk.
If an earlier phase is unfinished, tell me first.

## First: plan, then STOP
- Check the existing Gemini Live code and `reference/` and reuse it.
- Check Google's current docs for model ID, live audio and screen
  input, tool calls, interruption, session limits, cost, free limits
  and data use. Tell me what isn't possible.
- Wait for my approval before adding dependencies.

## Live mode
- One click on the mic (or one hotkey press) turns it on. It stays
  on until I turn it off. No holding and no clicking per request.
- It keeps listening WHILE it works. I can add, correct or change a
  task ("no, the other folder") without restarting.
- It starts acting as soon as my request is clear.
- A new request while busy: change the task if it's a correction,
  otherwise queue it. Never let two tasks control the PC at once.
- It answers with short voice and text. I can talk over it, and I
  can mute its voice.
- Saying "stop" cancels the task and keeps listening. The Stop
  button or Esc ends the task and turns the mic off.
- While working, it sees my screen as fresh frames.
- Reconnect when a session ends, without repeating actions.

## Safety and privacy
- Show clearly when the mic is on, listening, thinking and acting.
- Ask my consent before audio or screen goes to Google.
- Never capture system audio. Don't react to Aries's own voice.
- Speech can never click Allow or enable Full. Delete, pay,
  password, install, shell, and system settings require an explicit
  Yes click. Send, upload, attach, and share use the 2-second
  cancelable ring wait.
- If speech is unclear or seems meant for someone else, don't act.
- Turn the mic off after 5 minutes of silence and when Windows locks.
- Never save or log audio. Never send password fields.

## Test and finish
- Test with fake audio first. Tell me before live tests; I'll speak.
- Test: correction mid-task, talk-over, "stop", risky action, TV or
  music nearby, speakers and headphones, lost connection.
- Measure speech end to first action, idle CPU and memory.
- Run cargo test, clippy and a release build. Record this change in
  `ARIES_PROMPT.md` and `PROGRESS.md`, then commit.
- Report anything not seen working as untested. Stop after Phase 7.