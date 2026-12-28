# Separate cursor plan (2026-12-28)

Goal: Aries clicks with its own cursor while the user keeps the real mouse.

## Reference: OpenAI Skydive
- OpenAI: Skydive has its own cursor; user input takes priority. https://openai.com/index/meet-skydive/
- Third-party inspection of the Mac app: one "System Cursor" style takes the pointer, other styles leave it parked. https://www.aydesign.ai/blog/ai-agent-user-interface-skydive
- Its click mechanism was not found in these sources. The approach below is our own.

## Already in Aries
Drawn overlay cursor, trail, target highlight (`ui/cursor_win32.rs`).

## Step 1: background click (clippy clean; `desktop::` tests 79 passed, 1 ignored, 2026-12-28; NOT tried live)
- No test covers the new path itself.
- From code reading: Calculator-style (UWP) apps will likely fall back to a normal click, because the window's process differs from the button's.
- UI Automation `Invoke` at the target point, in the helper process.
- Off unless `ARIES_BACKGROUND_CLICK=1`.
- Single left click only; same process as the foreground window; no password fields.
- No Invoke support: normal click (moves the real pointer).
- Result unknown: error, never a second click.
- Files: `desktop/semantic/uia.rs`, `desktop/driver.rs`, `desktop/win32.rs`.

## Next
1. Build and test per app: Character Map, Notepad, File Explorer, Chrome, WhatsApp.
2. Check the overlay cursor follows background clicks.
3. Scroll and fields via UIA patterns (ScrollPattern, ValuePattern).
4. Move the user's mouse to pause Aries: check current behaviour.

## Limits
Not zero hijacking: drag, right/double click and unsupported controls use the real pointer. An app may still take focus.

## Live test feedback (2026-12-28)
- Not smooth; Aries cursor not seen; countdown on ordinary buttons; occasional crashes.
- Changed, NOT tested: Ask mode now confirms only important or unnamed/icon-only click labels (`control/permission.rs`). An important button with an unlisted name can now click without asking.
- Open: missing cursor, crashes (need logs).
