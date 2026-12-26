# Aries UI Assets

All 67 SVG icons under `assets/ui/icons/` and 3 tilted pointer cursors under
`assets/ui/cursor/` use the unified **Aries Stacked-Depth Luminous** style
(`#FFFFFF → #E3ECFF → #A3C9FF → #4CC2FF → #0F6CBD` dual-layer gradients with
`userSpaceOnUse` elevation shadows, transparent background), recreated from the
Stitch **Aries UI Elements & Icon Kit** (`html/AriesIconKit.html` in project
`13961557311326598236`).

Refinements applied during export:
- `filterUnits="userSpaceOnUse"` on all `<feDropShadow>` filters (fixes clipping and zero-height disappearance on flat strokes like `minus.svg`).
- `icons/sliders.svg`: broken track lines around knobs instead of hardcoded `#0B0E13` fills so knobs stay transparent on any backdrop.
- `icons/command.svg`: corrected inverted loop arc geometry to the canonical ⌘ shape.
- `cursor/aries_cursor*.svg`: centered glow/ripple at the exact tilted apex hotspot `(22.75, 15.43)` and restored leading-edge specular highlight & core dot glint.

Voice icons (`mic*.svg`) are stored for **previews and Phase 7** only — no audio capture
or visible microphone button is wired into the live app until Phase 7.

## Core, Status & Voice Icons (`37` — Original Aries compositions restyled in stacked-depth)

| Path | Source | Licence | Intended use |
|---|---|---|---|
| `icons/activity.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Main window: Activity log navigation |
| `icons/alert-circle.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Failed / error state |
| `icons/check-circle.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Done / verified state |
| `icons/chevron-right.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Disclosure / step indicator |
| `icons/cloud.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Hosted cloud model indicator |
| `icons/cpu.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Main window: Models navigation |
| `icons/database.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Main window: Memory navigation |
| `icons/dismiss.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Close command bar or dialog |
| `icons/download.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Memory: export saved entries |
| `icons/edit.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Memory: edit entry |
| `icons/home.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Main window: Home navigation |
| `icons/info.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Information / data-use notice |
| `icons/key.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Models: API key stored in Credential Manager |
| `icons/laptop.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Local on-device model indicator |
| `icons/lock.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Password field / protected input notice |
| `icons/mic.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Voice preview: idle microphone (Phase 7) |
| `icons/mic-error.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Voice preview: microphone error (Phase 7) |
| `icons/mic-listening.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Voice preview: listening waveform (Phase 7) |
| `icons/mic-muted.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Voice preview: muted microphone (Phase 7) |
| `icons/mic-transcribing.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Voice preview: transcribing speech (Phase 7) |
| `icons/moon.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Settings: dark theme |
| `icons/pause.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Paused state indicator |
| `icons/play.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Acting / Resume button |
| `icons/refresh.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Refresh / retry / test connection |
| `icons/search.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Search input & memory filter |
| `icons/send.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Submit command prompt |
| `icons/settings.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Main window: Settings navigation |
| `icons/shield-alert.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Confirmation prompt & Full permission mode indicator |
| `icons/shield-check.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Ask mode / protected status |
| `icons/sparkle.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Planning / AI thinking state |
| `icons/stop.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Stop button / Stopped state |
| `icons/sun.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Settings: light theme |
| `icons/trash.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Memory: delete entry |
| `icons/clock.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Panel: recent requests |
| `icons/maximize.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Pill: expand to Panel |
| `icons/minimize.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Panel: collapse to Pill |
| `icons/sliders.svg` | Aries Stacked-Depth Icon Kit (Stitch) | MIT OR Apache-2.0 | Panel: quick settings |
| `cursor/aries_cursor.svg` | Aries Stitch design (`Aries App Cursor` / Icon Kit) | MIT OR Apache-2.0 | Overlay pointer (tilted `-28°`, cyan-to-ice-blue arch, apex hotspot `(22.75, 15.43)`) |
| `cursor/aries_cursor_glow.svg` | Aries Stitch design (`Aries App Cursor` + soft radial glow) | MIT OR Apache-2.0 | Overlay pointer with apex-centered radial glow halo |
| `cursor/aries_cursor_click.svg` | Aries Stitch design (`Aries App Cursor` + apex click ripple) | MIT OR Apache-2.0 | Overlay pointer with apex-centered click ripple |

## Extended Utility & Action Icons (`30` — Lucide / `rust-ui/ui` restyled in stacked-depth)

Adapted from [`rust-ui.com/icons`](https://rust-ui.com/icons) /
[`github.com/rust-ui/ui`](https://github.com/rust-ui/ui) (`crates/icons`, Lucide port)
into the Aries stacked-depth luminous style. Redistributed under MIT (`rust-ui/ui`,
Copyright (c) 2025 Max Wells) and ISC (Lucide / Feather). See `THIRD_PARTY_NOTICES.md`.

| Path | Source | Licence | Intended use |
|---|---|---|---|
| `icons/arrow-down.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Scroll down / step order |
| `icons/arrow-up.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Scroll up / step order |
| `icons/bell.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Notifications / alerts |
| `icons/bot.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Agent / assistant identity |
| `icons/check.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Inline confirm / copied state |
| `icons/chevron-down.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Collapse / dropdown trigger |
| `icons/chevron-left.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Back / previous step |
| `icons/chevron-up.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Expand / scroll top |
| `icons/code.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Code / JSON view |
| `icons/command.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Hotkeys / command shortcut card |
| `icons/copy.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Copy output / diagnostics |
| `icons/external-link.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Open docs / external page |
| `icons/eye.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Show masked value / inspect |
| `icons/eye-off.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Hide masked value |
| `icons/file-text.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Logs / notes / document |
| `icons/folder.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Local folder / storage |
| `icons/history.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Recent activity / history |
| `icons/image.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Screenshot / vision indicator |
| `icons/loader-circle.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Busy / loading spinner |
| `icons/menu.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Overflow / navigation menu |
| `icons/minus.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Minimize / decrement |
| `icons/panel-left.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Toggle sidebar |
| `icons/paperclip.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Future attachment affordance |
| `icons/pin.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Pin / always-on-top indicator |
| `icons/plus.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Add item / new rule |
| `icons/shield.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Safety / permission badge |
| `icons/square.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Stop square glyph |
| `icons/terminal.svg` | Lucide via `rust-ui/ui` | MIT / ISC | CLI / command log |
| `icons/upload.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Import config / memory |
| `icons/zap.svg` | Lucide via `rust-ui/ui` | MIT / ISC | Instant action / fast path |
