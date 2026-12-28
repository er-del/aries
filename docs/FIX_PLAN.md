# Aries fix plan (2026-12-28)

One release that fixes all reported problems, built in the order below. Problem numbers are the user's (there is no 6).

## Evidence and limits
- Logs in `logs/` were copied about 18:26, so they cover runs BEFORE the latest build. Recollect before changing behaviour.
- "Seen" = found in logs or code. "Likely" = inferred, confirm first.
- `request_trace-2026-12-28.jsonl` tail looks like test output (many records within milliseconds). Do not use it for latency.

## Findings
1. **Clicks fail.** Seen: the last 8 clicks in today's history all failed; 6 were refused as `policy_denied`. `control/work.rs` (~line 497) refuses a click when the target point is on an Aries window OR the foreground window is Aries. Ctrl+W was also refused as "cannot control its own windows".
   Likely: the Aries main window (where the mic button is) stays in front, so clicks are refused and the model is not told why in a useful way.
2. **Also possible.** The drawn cursor is shown at the target before the click. `desktop/win32/focus.rs::is_own_point` counts any window of the Aries process. Test that the click-through cursor window is never returned by `WindowFromPoint`. The new 1.5 s linger keeps it on screen longer.
3. **Cursor overlap.** Seen: real pointer is used unless `ARIES_BACKGROUND_CLICK=1` (off by default, never tried live).
4. **Cursor missing.** Seen: `control/owner/feedback.rs` sends no position for text, key or scroll. Launch and open-URL have no cursor position either (likely).
5. **Memory lost.** Seen: `ui/app.rs` starts a new `aries run` child per typed request and quits it on TaskDone. Voice keeps one child only while the mic is on. Today's history has a new session id every few requests.
6. **Repeats.** Seen: `open_url https://x.com` was run 3 times in about 65 s, ending `applied_unverified`.
7. **Countdown on ordinary steps.** Seen: `control/gate.rs::requires_review` flags every Enter. Enter in the address bar waited 10 s and was cancelled. The `permission.rs` label change does not affect this.
8. **Slow.** Seen: turns take 8-22 s; first action often 3-14 s in. Causes not yet measured.
9. **Freezes.** Seen: Windows AppHangB1 at 18:01 and 18:10. Cause unknown.
10. **No mic on pill.** Seen: `ui/command_bar.slint` has no mic control; the mic button is in the main window.

## Step 0: baseline
- Reproduce on the current build with a fixed script of 6 tasks: open x.com; click a button in Character Map; type in Notepad; scroll File Explorer; follow-up "do that again"; draft a message and send it to yourself.
- Add one timing line per turn: end of speech, first model byte, capture, decider, confirm wait, action, verify.
- Record success, seconds and pointer moved (yes/no) per task.

## Step 1: clicks work (problems 2, 1)
- On task start, hide or minimise the Aries main window and restore focus to the last non-Aries window.
- If Aries is still in front at dispatch, restore that window and re-capture. Keep the own-window hard block; never click or type into Aries.
- Return a plain reason to the model ("Aries window was in front"), not just `policy_denied`.
- Add a regression test for both cases, plus the `WindowFromPoint` test from finding 2.
- Done when: 0 `policy_denied` in the baseline tasks.

## Step 2: freezes
- Add a UI heartbeat: if the event loop does not answer for 2 s, log the last UI event and what is waiting.
- Check in `ui/app.rs`: locks held across Slint calls (`active_confirm` around `invoke_begin_allow_timer`), and any child wait on the UI thread. These are suspects, not proven.
- If it freezes again, make a dump from Task Manager before closing.
- Done when: 30 minutes of the baseline script with no hang.

## Step 3: one long-lived session (problem 2)
- One runner process for the whole `aries ui` lifetime; typed and voice requests go to it over the bridge. Mic off stops audio only.
- Keep a small task journal (last 15 requests, actions, outcomes, front window) and give it to the model on start or reconnect. Redact as `logging/redact.rs` does; reset memory clears it.
- After each action, tell the model the outcome; on `applied_unverified`, inspect once before any repeat.
- Done when: "do that again" and "send it to him" work after a mic off/on.

## Step 4: speed (problem 1)
Use Step 0 timings and fix the largest stage first. Candidates: repeated `inspect` calls before acting; capture and image size; decider calls on harmless steps; spoken replies. Proposed target: first visible action within 2 s of end of speech for simple commands, median.

## Step 5: own cursor (problems 3, 4)
- Test `ARIES_BACKGROUND_CLICK=1` per app (Character Map, Notepad, Explorer, Chrome, WhatsApp), then make it the default for those that pass.
- Add UIA ValuePattern for typing and ScrollPattern for scrolling.
- Send a cursor position for text, key, scroll, launch and URL actions; keep the cursor visible through the whole task.
- When only the real pointer works: wait for the user to be idle, hide the drawn cursor, click, put the pointer back where it was.
- Limit: Windows has one system pointer. Drag, right-click and apps without UIA support will still borrow it.
- Done when: the pointer does not move in the supported apps.

## Step 6: permission (problem 5)
- Replace the 520x372 dialog with a ring on the target button plus a small Cancel chip that does not take focus. Taking focus can cancel the action (`recheck` returns `FocusChanged`).
- Enter: no prompt in a verified search or address field; still prompt in chat, mail, forms and unknown fields.
- Cancel by Esc, Ctrl+Alt+S, voice "stop", or clicking the chip.
- **Decision needed:** auto-click after 3 s (`docs/REDESIGN_SPEC.md`) conflicts with `prompts/phase-7.md` (risky actions need a physical click). Recommendation: auto-click for send/submit only; delete and payment keep a physical click. Do not implement auto-click without the user's answer.

## Step 7: voice and pill (problems 7, 8)
- Mic toggle on the orb/pill with states off, listening, thinking; same toggle as Ctrl+Alt+M. Start by locating the orb code (likely `src/surface/`).
- Keep consent: first enable needs a real click or keypress.
- Speaking interrupts the current action; show short text replies instead of speaking them.
- Tune end-of-speech (now 600 ms) from recorded timings; check Aries does not hear its own voice.
- Done when: 10 spoken commands in a row need no repeat.

## Verification and rules
- Per step: `cargo clippy --all-targets -j 2 -- -D warnings`, then suites one at a time (see the rules file named in CLAUDE.md).
- `CARGO_TARGET_DIR=D:\Lenovo\Documents\aries-clean-release-build\target`.
- Never weaken hard blocks or floor tests. F8 must always interrupt.
- Never move the user's mouse or type on their desktop without telling them first.
- Do not commit `logs/`. No commit until the user has reviewed the diff.
