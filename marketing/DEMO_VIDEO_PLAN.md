# Short Demo Video Plan (30–60 seconds)

> **Rule:** Record only real, working behavior on your own Windows 11 desktop with no API keys, emails, or personal information visible. Because Aries overlays use `WDA_EXCLUDEFROMCAPTURE`, capture with a method that records the visible desktop (or confirm in preview before recording that the Orb/Pill/Panel appear).

## Target Specs
- **Length:** 45 seconds (works for GitHub README, Reddit, Show HN, X/Bluesky, YouTube Shorts/landscape)
- **Resolution:** 1920×1080 (landscape) at 30–60 fps
- **Audio:** Optional calm voiceover + crisp captions (must make sense muted!)
- **Existing assets available:** `docs/media/Aries_intro_landscape_1920x1080.mp4`, `docs/media/Aries_thumbnail_landscape_1920x1080.jpg`

---

## Storyboard (45 seconds)

| Time | Visual / Action on Screen | On-Screen Caption | Notes |
| --- | --- | --- | --- |
| **0:00 – 0:06** | Clean Windows 11 desktop. Launch `aries.exe ui`. Show tray icon + floating `38×38` constellation Orb resting calmly at screen corner. | `Aries — Local-first Windows 11 AI agent in pure Rust` | Show Task Manager briefly (optional): ~30–37 MB RAM, zero Electron/Node. |
| **0:06 – 0:14** | Click the Orb (or press `Alt+A`) → morphs into `364×42` obsidian Pill; expand chevron → show Panel (theme toggle, recents, `Ask mode (safe)`). Collapse back to Pill. | `Native Win32 Orb → Pill → Panel` | Keep motion smooth; verify reduced-motion is off so morph shows cleanly. |
| **0:14 – 0:24** | Type `"open Notepad"` and submit. Notepad opens immediately with **`0 calls`**. Repeat once or show the Activity/History row highlighting `0 calls`. | `Instant commands & 4-tier UI memory = 0 model calls` | Zero API cost, instant feedback. |
| **0:24 – 0:34** | Trigger a real **Ask mode** confirmation (e.g., a risky action or MCP `desktop_act` test action) showing `ConfirmPromptWindow` with focus defaulting to **Deny**. Click **Allow once** physically (or click **Deny** / press `Esc` to show fail-closed safety!). | `Ask mode default · Physical confirmation required` | Blur/avoid any sensitive app text; use a blank test Notepad window. |
| **0:34 – 0:40** | Show the completed safe desktop result (e.g., text typed into blank Notepad or instant `Alt+S` / `Esc` stop message releasing held inputs). | `Instant stop: Esc / Alt+S / Ctrl+Alt+S` | Show `"Stopped"` state honestly if demonstrating stop. |
| **0:40 – 0:45** | End card using official `assets/aries.svg` + `github.com/er-del/aries` + `MIT OR Apache-2.0 · Rust + Slint + Win32 · Contributors welcome`. | `Star, test, or contribute → github.com/er-del/aries` | Point viewers to `good first issue` and `docs/CONTRIBUTOR_ROADMAP.md`. |

## Pre-Recording Checklist
- [ ] Switch Windows desktop to a clean wallpaper with no personal icons/notifications (turn on *Do Not Disturb*).
- [ ] Hide `.env`, terminals with API keys/tokens, browser bookmarks, and email/chat apps.
- [ ] Confirm Aries is in **Ask mode** (`aries mode status`).
- [ ] Confirm exact build hash shown in Settings → About and test every click once before recording.
- [ ] Re-verify the exported MP4 frame-by-frame for accidental personal data.
