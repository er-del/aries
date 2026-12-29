# Benson Windows UI → Aries (Rust + Slint) Port

This document summarizes all 16 original C# WPF files in `reference/benson/windows/src/Benson.Windows/UI` (MIT License, Copyright (c) 2026 Kenvero), how each feature was mapped into Aries's native Rust + Slint architecture without adding WPF, C#, or any new Cargo dependency, and what new capabilities were added.

## Mapping of All 16 Benson Files

| # | Original Benson C# File | Aries Destination | Status & Notes |
|---|---|---|---|
| 1 | `BensonMarkView.cs` | [src/ui/mark.rs](../src/ui/mark.rs) + `AriesMark` in [ui/benson_components.slint](../ui/benson_components.slint) | **Ported.** Concentric spreading rings from white pointer tip clipped to a circle; 4 palettes (`Blue`, `Amber`, `Red`, `SoftBlue`); 5 motions (`Still`, `Voice`, `Breathing`, `Tapping`, `Pulsing`); stops timer when still or reduce-motion is enabled. Includes `tiny-skia` RGBA renderer + unit tests. |
| 2 | `HeardLine.cs` | [src/ui/heard_line.rs](../src/ui/heard_line.rs) + `HeardLine` in [ui/benson_components.slint](../ui/benson_components.slint) | **Ported.** Live caption bar splitting finalized ("sure", bright) and interim ("unsure", dimmed) speech words, trimming oldest leading words first when bar width is tight. Unit-tested. |
| 3 | `TickView.cs` | `TickBadge` in [ui/benson_components.slint](../ui/benson_components.slint) | **Ported.** Green tick (yes) and red cross (no) overlay badge with smooth opacity transition and reduce-motion support. |
| 4 | `UpdateCardView.cs` | [src/ui/update_ui.rs](../src/ui/update_ui.rs) + `UpdateCard` in [ui/benson_components.slint](../ui/benson_components.slint) | **Ported.** Rounded card for `Available`, `Updating` (progress bar), and `WhatsNew` states with bullet highlights, Yes/No buttons, and changelog link. Unit-tested. |
| 5 | `UpdateQuestionWindow.cs` | `UpdateCard` / `resolve_update_question` in [src/ui/update_ui.rs](../src/ui/update_ui.rs) + `UiPreferences::updates_automatically` | **Ported.** One-time auto-update consent question where dismissing/closing without clicking Yes always resolves to No. |
| 6 | `LaunchAtLogin.cs` | [src/ui/launch_at_login.rs](../src/ui/launch_at_login.rs) | **Ported.** Manages `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Aries` via `reg.exe` (no elevation or extra dependencies). Unit-tested. |
| 7 | `ScheduleCard.cs` | [src/ui/schedule.rs](../src/ui/schedule.rs) | **Ported.** Full local scheduler (`LocalScheduler`, `ScheduledItem`, `ScheduleDraft`, `ScheduleOften::{Once, Daily, Days, Interval}`) with atomic JSON persistence (`%LOCALAPPDATA%\Aries\schedules.json`), validation (`HH:MM`, weekday bitmask, 32-item cap, 5–1440 min interval), pause/resume, edit, and delete. Unit-tested. |
| 8 | `OpenRouterModelPickerControl.cs` | [src/ui/model_picker.rs](../src/ui/model_picker.rs) | **Ported.** Searchable model picker state with quick-pick chips, live name/ID filtering, right-aligned pricing labels, selection checkmark, and amber warning banner when fetch fails or the selected model is missing from the catalog. Unit-tested. |
| 9 | `TrayIconManager.cs` | [src/tray/win32.rs](../src/tray/win32.rs) (`status_dot_bgra`) | **Adapted.** Added Benson's dynamic status-dot color mapping (Cyan=Listening, Azure=Running, Amber=Reviewing, Red=Error/Full, Green=Ready, muted gray + dim when Paused). Preserves Aries safety rule: `Switch to Ask` shown when Full; **never** offers `Switch to Full`. |
| 10 | `HudOverlayManager.cs` | [src/ui/reply_card.rs](../src/ui/reply_card.rs) + `TypewriterReplyCard` in [ui/benson_components.slint](../ui/benson_components.slint) | **Adapted.** Added adaptive typewriter reply card (`~200 chars/s`, hover pause, instant reveal under reduce-motion, Copy feedback timer, Action/Dismiss buttons). Existing Aries `cursor_win32.rs` and `bubble_win32.rs` handle click-through overlays and click ripples. |
| 11 | `InkView.cs` | [src/ui/ink.rs](../src/ui/ink.rs) | **Ported.** Handwriting/annotation ink model (`InkPage`, `InkStroke`, `InkWash`) with opposite-brightness soft halo edges (`3.4/0.07`, `2.2/0.11`, `1.1/0.18`) drawn beneath all ink fills, stroke-by-stroke progress, smoothstep slide-in (`350 ms`), and instant draw under reduce-motion. Unit-tested. |
| 12 | `StatusPillWindow.cs` | [src/ui/status_bar.rs](../src/ui/status_bar.rs) + [ui/command_bar.slint](../ui/command_bar.slint) | **Adapted.** Added 30-item Up/Down `CommandHistory` with live draft preservation, `UndoChipState` countdown hairline, `QuestionAnswer`, and Slint bindings (`heard-sure`, `heard-unsure`, `voice-level`, `undo-*`, `history-up`/`history-down`). Re-exports all Benson components cleanly. |
| 13 | `OnboardingWindow.cs` | [ui/setup_wizard.slint](../ui/setup_wizard.slint) + [src/ui/state.rs](../src/ui/state.rs) | **Reused & extended.** Aries already ships a 7-step setup wizard with dry run and hosted-screenshot consent; new `UiPreferences` fields (`launch_at_login`, `updates_automatically`, `call_me_name`) now persist the Benson onboarding choices. |
| 14 | `SettingsWindow.cs` | [ui/main_window.slint](../ui/main_window.slint) + [src/ui/state.rs](../src/ui/state.rs) | **Extended.** Added persisted `UiPreferences` fields with safe `#[serde(default)]` defaults: `launch_at_login`, `updates_automatically`, `call_me_name`, `chimes_enabled`, `stealth_exclude_capture`, `remembers_conversation`, `keep_listening_secs`, and `blocked_apps`. |
| 15 | `WpfHelpers.cs` | [ui/theme.slint](../ui/theme.slint) + [ui/benson_components.slint](../ui/benson_components.slint) | **Adapted.** Reusable Slint `SectionCard`, `ModernToggle`, `AriesMark`, `HeardLine`, `TickBadge`, `UndoChip`, `UpdateCard`, and `TypewriterReplyCard` built exclusively on `Theme.*` tokens with high-contrast and reduce-motion support. |
| 16 | `BensonApplication.cs` | [src/ui/mod.rs](../src/ui/mod.rs) + [src/ui/app.rs](../src/ui/app.rs) | **Integrated.** All new modules registered under `crate::ui` and reuse Aries's existing lifecycle, `CredManStore`, `SharedMicState`, `UiHeartbeat`, `physical_gate`, and permission gate. |

## New Features Added to Aries

1. **Animated Concentric-Ring Mark (`src/ui/mark.rs`, `AriesMark`)** — voice-level reactive, breathing, tapping, pulsing, and zero-CPU still states.
2. **Sure/Unsure Live Speech Caption (`src/ui/heard_line.rs`, `HeardLine`)** — distinguishes finalized vs interim words with width-aware leading trim.
3. **Tick/Cross Answer Feedback Badge (`TickBadge`)** — clear green check / red cross confirmation feedback.
4. **Local Schedule Manager (`src/ui/schedule.rs`)** — persistent reminders and timed commands with `Once`, `Daily`, `Days`, and `Interval` scheduling, validation, and pause/resume.
5. **Searchable Model Picker State (`src/ui/model_picker.rs`)** — quick picks, live search, pricing labels, and catalog warning banner.
6. **Update Card & Auto-Update Consent (`src/ui/update_ui.rs`, `UpdateCard`)** — clean `Available`, `Updating`, and `WhatsNew` cards with fail-safe No default.
7. **Launch at Login (`src/ui/launch_at_login.rs`)** — toggle Aries in the current user's Windows Run registry key.
8. **Adaptive Typewriter Reply Card (`src/ui/reply_card.rs`, `TypewriterReplyCard`)** — ~200 chars/s reveal, hover pause, Copy feedback, instant reveal under reduce-motion.
9. **Ink Annotation Halo & Stroke Engine (`src/ui/ink.rs`)** — readable on both light and dark screens with opposite-brightness halo edges and smoothstep slides.
10. **Command History & Undo Chip (`src/ui/status_bar.rs`, `UndoChip`)** — 30-item Up/Down history preserving drafts + shrinking countdown hairline for reversible actions.
11. **Dynamic Tray Status Dots (`src/tray/win32.rs`)** — phase-colored corner dots with pause dimming while keeping Full-mode safety restrictions.
12. **Extended Persisted UI Preferences (`src/ui/state.rs`)** — `launch_at_login`, `updates_automatically`, `call_me_name`, `chimes_enabled`, `stealth_exclude_capture`, `remembers_conversation`, `keep_listening_secs`, `blocked_apps`.

## Design & Accessibility Review (`ui-ux-pro-max`)

- **Reduced motion:** Every new animated component (`AriesMark`, `InkPage`, `TypewriterReplyCard`, `TickBadge`, `ModernToggle`) respects `Theme.reduce-motion` / `reduce_motion`.
- **Token consistency:** All Slint widgets use `Theme.*` tokens for light, dark, and high-contrast modes instead of hard-coded background/text palettes.
- **Accessible semantics:** `ModernToggle` exposes `accessible-role: checkbox`, `accessible-label`, and `accessible-checked`.
- **Safety preserved:** Zero WPF/C# runtime code, zero new Cargo dependencies, `reference/` untouched, `Switch to Full` remains absent from tray/command bar, and MIT license notice added to [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md).
- **Note on `/design-critique`:** Stitch canvas critique requires an active Stitch project/screen URL; no screens were uploaded or sent externally. This review was performed locally against `ui-ux-pro-max` rules.

## What Is Wired Live vs Not Yet Connected

- **Wired live & built in `--release`:**
  - `AriesMark` in the `MainWindow` sidebar header ([ui/main_window.slint](../ui/main_window.slint)) and inside the floating **Orb** ([src/ui/surface_win32.rs](../src/ui/surface_win32.rs)).
  - **Schedule tab** in `MainWindow` (add daily reminders/actions, pause/resume toggle, delete, persisted atomically to `%LOCALAPPDATA%\Aries\schedules.json`).
  - **Benson Settings toggles** in `MainWindow` (`Start at Windows login` via `HKCU\...\Run\Aries`, `Automatic updates`, `Sound chimes`, `Hide overlays from screenshots`, `Remember conversation`, and `Call me` preferred name).
  - **Tray icon status dot** (`status_dot_bgra` rendered with dark cutout ring inside [src/tray/win32.rs](../src/tray/win32.rs)).
  - `AriesMark`, `HeardLine`, and `UndoChip` integrated in [ui/command_bar.slint](../ui/command_bar.slint).
- **Ready as unit-tested modules, not yet wired to background timers/live overlays:**
  - `LocalScheduler` background due-time trigger tick on Tokio.
  - Displaying `TypewriterReplyCard`, `UpdateCard`, and `InkPage` on live overlay windows.
  - Live microphone / audio-level driving `AriesMark`'s `voice-level` property and live `HeardLine` interim transcripts.
