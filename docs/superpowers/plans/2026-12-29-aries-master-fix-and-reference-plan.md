# Aries Master Fix & Reference-Comparison Plan

Synthesized on `2026-12-29` from a 6-worker read-only audit of Aries (`release/hardening-phases-1-7`) and per-subject comparisons against `reference/benson` (MIT), `reference/DeskDive` (MIT OR Apache-2.0), and `reference/freefall` (MIT).

> **Rules:** One phase per conversation. Never commit `reference/`. Do not run `git add -A` (working tree has 28 unstaged doc/PNG deletions, 45.4 MB of untracked MP4s, and unrelated OSS/marketing files). Update `THIRD_PARTY_NOTICES.md` when adapting new code from `reference/`.

---

## Phase 1 — OpenAI SIWC Login Fix, Full Session Management & Immediate Input/UI Fixes *(Current)*

Goal: Resolve the two user-cited blockers (**OpenAI SIWC login failing every time** and **missing session delete / broken session UX**) plus the highest-impact immediate input/UI/privacy bugs.

### 1A. OpenAI / "Continue with ChatGPT" (SIWC) Login Fix
- **Evidence from `%LOCALAPPDATA%\Aries\telemetry\siwc_trace.log`:** 11/11 real token exchanges sent valid PKCE verifier/challenge, matching `redirect_uri`, matching `client_id`, `exchange_count=1`, and received `HTTP 400 invalid_grant` (`fields=[error]`, no `error_description`). `siwc_registry.json` holds a stale `pending_client_id` with `accounts: []`.
- **Root cause #1 (logic bug + poisoned state):** Uncommitted `src/models/siwc_auth.rs` auto-retry checks `current.existing_client_id.is_none()`, but `pending_client_id` is saved on callback and fed back into `existing_client_id`, so the retry never fires on subsequent attempts and `pending_client_id` is never cleared on failure (unlike `reference/benson/Sources/Jarvis/Security/ChatGPTOAuth.swift:384-456`).
- **Fixes:**
  - `src/models/siwc_auth.rs`: Fix 302 retry state machine (1 retry on initial-reg `invalid_grant` with `agent_name_hint` omitted and fresh `state`/`nonce`/`PKCE`; clear unverified `pending_client_id` on `invalid_grant`/`invalid_client` so the user is never trapped). Use unique temp file in `SiwcRegistry::save`, `ID_TOKEN_CLOCK_SKEW_SECS = 60`, strict RFC-3986 percent-encoding (`%20`), optional callback `iss` check, `jwk.alg` check if present, trim `=` on ES256 `x`/`y`, `earliest_refresh_at` ISO/numeric check, keep valid unexpired token on transient refresh errors, and revoke fallback in `sign_out`.
  - `src/models/brain/siwc_responses.rs`: Buffer raw SSE bytes before UTF-8 decoding (fixes split multibyte UTF-8), preserve real HTTP error status instead of hardcoded `429`/`400`, add `subscription_sharing_workplace_individual_usage_limit_exceeded`, filter `supported_in_api != false` + `"image"` modality, and allow 1 refresh-and-retry on `401`.
  - `ui/setup_wizard.slint`: Add `"New account"` (`siwc-reset-registration`) action matching `ui/main_window.slint`.
  - `src/ui/app.rs`: Wire `sw.on_siwc_reset_registration`; stop truncating `req_id` at 120 chars and show plain Plus/Pro vs workspace eligibility message; prevent `toggle_use_chatgpt_plan` from persisting nonexistent `active_provider = "chatgpt"`; harden `validate_browser_url` (`https://` + reject ASCII whitespace/CR/LF); sync `active_provider_id`, `prefs`, `ui.siwc_*`, `ui.providers`, and `SetupWizardWindow` across SIWC sign-in/sign-out/select-model handlers.

### 1B. Full Session Management & State Sync (`reference/benson` `ConversationMemory.cs`)
- `src/ui/sessions.rs`:
  - Allow deleting the last session (automatically creates/activates a fresh empty session).
  - Add `rename_session`, `record_turn_for_session(session_id, ...)`, `search` helper, timestamps (`created_at_ms`, `updated_at_ms`), `saw_outside_text: bool`, 4 MB storage cap, `privacy_shield::redact_secrets` + line-end stripping (`\r\n\u{0085}\u{2028}\u{2029}`) on `record_turn`, unique temp file + `sync_all()`, backup corrupt JSON instead of silent wipe, and `purge_persisted_file()` when `remembers_conversation` is toggled off.
- `ui/main_window.slint`:
  - Make session bar horizontally scrollable (no clipping at `600px`).
  - Add per-session delete button with **inline confirmation** (`Confirm` / `Cancel`), rename trigger + inline input, and wire existing `clear-session` callback.
  - Display `active-session-title` and timestamps/turn count.
- `src/ui/app.rs`:
  - Wire `on_delete_session`, `on_rename_session`, updated `on_clear_session` (stops active child, clears `active_confirm`, resets auto-title, updates tray).
  - Fix cross-session leak (`app.rs:2751` records assistant replies to captured `session_id`).
  - Fix `trigger_stop` wiping all sessions from the tray menu (`QuickPanel { ..Default::default() }`).
  - Fix `apply_session_change` to restore switched session's last reply/turns and reset `mic_on`/`mic_state`/`manual_paused`.
  - Delete persisted `sessions.json` when `remembers_conversation` is toggled off.

### 1C. Immediate Critical Input, UI & Caption Fixes
- `src/ui/executor.rs:736`: Restrict single-char VK fallback to `'a'..='z' | '0'..='9'` so `.`, `,`, `/`, `%` never map to `VK_DELETE`/`VK_SNAPSHOT`/`VK_HELP`/`VK_LEFT`.
- `src/ui/surface_win32.rs`: Fix `Ctrl+A` wiping all typed text (`st.text.clear()`), reset `history` cursor on typing edits, and pass explicit multi-line height/clip in `draw_text`/`draw_text_clipped` so wrapped confirm/reply text is not truncated after line 1.
- `src/ui/heard_line.rs`: Redact `confirmed` and `uncertain` speech via `privacy_shield::redact_secrets` and prepend `…` when cutting leading words (`reference/benson` `LiveCaption.cs`).

### Phase 1 Verification Criteria
- Targeted `cargo test --lib -j 2` passes for `models::siwc_auth::`, `models::brain::siwc_responses::`, `ui::sessions::`, `ui::heard_line::`, `ui::executor::`, `ui::surface_win32::`, `ui::app::tests`.
- `cargo clippy --all-targets -j 2 -- -D warnings` exits `0`.
- `cargo build --release -j 2` exits `0` (using shared target dir).
- `THIRD_PARTY_NOTICES.md` and `PROGRESS.md` updated.
- Single focused git commit containing only Phase 1 files (no `reference/`, no 28 deleted docs/PNGs, no MP4s).

---

## Phase 2 — Security, Permission Gate, Privacy Shield & Bridge Hardening
- Bind `BridgeCommand::ConfirmResponse` and `SetExecutionMode` to a parent-issued random session token generated from a physical input event (`src/overlay/bridge.rs`, `src/interactive.rs`).
- Include full redacted `TargetFingerprint`, `RiskCategory`, and `password_refused` in `BridgeEvent::ConfirmRequest`; re-sample live foreground target and call `consume_approval()` in `src/ui/app.rs` / `src/ui/confirm.rs`.
- Route Full/Drive mode changes in `ui/main_window.slint` through host `request-full-mode` / `cancel-full-mode` (never flip `show-full-warning` purely in Slint).
- Restore unconditional `ProtectedEntry` / `EntryEvidenceRequired` enforcement in `src/control/execution.rs` (DeskDive regression).
- Bound `reuse_open_browser_for_url` in `src/desktop/win32/launcher.rs`; resolve `WindowIdentity`, verify `GetForegroundWindow() == hwnd`, and refuse password-field `Intent::Type` in `src/ui/executor.rs`.
- Enforce `hide_password_managers` toggle with `WindowsInView` occlusion, `SensitiveFields` UIA masking, and `TargetBinding` (Benson + Freefall).
- Wire `src/ui/app_notes.rs::notes_for` with Freefall `plain_note` prompt-injection sanitizer, file locking, and WinError 5/32 retry.
- Freefall Windows shell-obfuscation deny rules, close-combo confirmations-off floor, held-chord folding, `Cf` format-char stripping, `IsDialog`/`#32770` context, `DoDefaultAction` fallback, duplicate-send / resend guard, post-confirm refocus / 3rd-app adoption guard, typed-value scrubber, and local-planner egress pinning.

## Phase 3 — Agent Pipeline, Live Scheduler, Providers & Voice
- Wire already-implemented `src/control/turn_prep.rs` into the control loop; wire or prune dead paths in `src/models/brain/reasoning_policy.rs` (`anthropic::request_with_policy`) and `src/models/brain/streaming.rs`.
- Make `LocalScheduler` (`src/ui/schedule.rs`) actually fire: Tokio wall-clock driver, `600 s` sleep/wake catch-up cap, DST-safe validation, `Weekdays`/`Weekends` presets, `from_untrusted_plan` taint forcing Ask confirm, reparse-point check, hidden-timer rejection (Benson).
- Expand `ToolCallRepair` safely (wrapper unwrap, `coordinate`/`point`, typo map excluding privileged ops, bool/null cleanup), add `DoneGate`, upgrade `LoopTracker` (dHash + URL + focus fingerprint, 1–4 step cycles, recovery hints, intra-turn skip-after-reject, fake-progress & no-op `done` guards, overlapped `early_done`, stale-plan watcher).
- OpenRouter `ProviderCachePolicy` (`x-session-id` + conditional `cache_control`), loopback HTTP hardening (`no_proxy`, `300 s` timeout, `404` model hint), Benson `ErrorPresenter` + read-only `ApiKeyValidator`, and upgrade `SiwcBrain` to shared `Arc<SiwcAuthManager>` with images/instructions/tools/history (or implement honest Codex CLI `Brain` adapter).
- Voice: Freefall silence pre-filter, noise-tag cleaner, multilingual stop, `EnergyVAD` noise escape, Benson `TalkOverPolicy` safety rule, and `LockScreenListeningPolicy`.

## Phase 4 — UI/UX Polish, Surface/Tray/Accessibility & Theme Parity
- Restore `SurfaceForm::Panel` reachability (or relocate essential controls into Pill/Tray), add `StatusPillPolicy` and `ScreenReaderWords` / `UiaRaiseNotificationEvent`.
- Fix tray `HICON` size-only cache (Full-mode red ring never updates), `uxtheme.dll` `LoadLibraryW` leak + theme-aware popup, stop `40 ms` continuous idle DIB blit in `surface_win32.rs`, fix `WM_DESTROY`/`PostQuitMessage`/`SURFACE` clear/leaked `JoinHandle`/panic drop/`WM_DPICHANGED`, fix `cursor_win32.rs` DPI/DIB reuse/`JoinHandle`.
- Fix `Alt+Space` default hotkey collision with Windows window menu and align hotkey labels across `main_window.slint`, `setup_wizard.slint`, `surface_win32.rs`, and `tray/win32.rs`.
- Fix `600px` layout overflows, `confirm_prompt`/`confirm_send` tooltip overlap + fake defaults, `FocusScope` keyboard navigation, window-level `Esc`, `accessible-role`/`label`, `Theme.reduce-motion`, hardcoded hex colors (esp. `#b3261e`), slider live drag labels, fake `0.45` `UpdateCard` progress, replace `clip.exe` with Win32 wide clipboard API, and move `launch_at_login.rs` off UI thread using native Win32 registry APIs.
- Upgrade `src/diagnostics_export.rs` with allowlist + `blank_quotes` + crash-resilient BOM-stripping JSONL reader.

## Phase 5 — Dead Code Cleanup, Error Hygiene & Reference Test Ports
- Delete uncompiled `src/desktop/x11/` (2,267L) + legacy `x11` CLI help; prune dead DeskDive HUD (`src/overlay/{native,layout,win32,fake}`) extracting minimal shared types; audit dead `src/i18n/catalog.rs`, `echo.rs`, `last_escape`, `HINT_DOUBLE_ESC`, and unwired UI stubs (`bubble_win32.rs`, `bubbles.rs`, `action_timer.rs`, `reply_card.rs`, `status_bar.rs`).
- Fix `release_all_modifiers()` ledger hygiene (`src/desktop/win32/input.rs:531`); replace high-risk non-lock `.unwrap()` and poisoned-mutex `.unwrap()` chains; stop `confirm.rs` unit test from writing PNGs into tracked `docs/screenshots/confirm/`.
- Port missing DeskDive Windows regression suites (`native_win32_suite`, `daemon_suite`, `fault_matrix_suite`, `cli_suite`, key `safety_v04_suite` tests), add Freefall offline latency simulator, add `.gitattributes` LF/CRLF normalization, and reconcile tracked deletions/untracked media/plan checkboxes.
