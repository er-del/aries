# Redesign goal (received 2026-12-28, not yet implemented)

Redesign Aries into a voice-first, spatially aware desktop agent with an independent virtual cursor, ephemeral visual replies, and a 3-second countdown safeguard for high-stakes actions.

## 1. Voice-first, minimal main UI
- Remove the persistent command/typing pill from the main overlay. Optionally keep text input inside the main menu as a fallback only.
- Voice is the sole active trigger on the main screen, with a minimal ambient cue (subtle glow or micro-waveform on the Aries cursor) while listening.

## 2. Independent virtual cursor (zero hijacking)
- Aries always uses its own virtual cursor and never moves, locks or interferes with the user's physical OS cursor.
- Distinct accent-styled pointer, smooth curved movement, subtle click ripples, soft halo while thinking, brief target highlight before clicks, idle fade-out.

## 3. Smart ephemeral reply pill
- Show replies visually rather than relying on spoken audio.
- Anchor beneath the Aries cursor by default; shift to the nearest open space so it never covers active text, buttons or user focus.
- Start as a small circular orb that expands into a sized pill as words stream in.
- Auto-dismiss after a reading-speed-scaled delay, or clear/morph on the next command or step. Pause dismissal on hover and show a quick-copy button.

## 4. 3-second countdown gate (high-stakes actions only)
- Only critical or irreversible actions (sending messages/email, submitting forms, deleting files, payments), never routine clicks.
- When the cursor reaches the target button, pause and draw a 3-second radial progress ring around it (smooth glowing arc, subtle pulse, no modal).
- When the ring completes, click automatically. Abort at any time by voice ("stop", "cancel"), Esc, or clicking the ring.

## 5. Micro-interactions
- Speaking mid-task immediately pauses or redirects Aries.
- State colors: blue = listening, violet = thinking, amber = countdown/caution, green = done.
- Keep the last 10-15 replies/actions in the main menu for review or copying.
- Auto-dim and tuck the cursor to the screen edge during fullscreen video, gaming or rapid typing; wake on voice.

## Open decision
Section 4 auto-execute conflicts with `prompts/phase-7.md`: "Risky actions still need my physical click."
