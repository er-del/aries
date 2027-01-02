# Aries — Feature Inventory & QA Report

> [!IMPORTANT]
> **Automated status (2027-01-02):** The Windows CI run on master passed formatting, Clippy, tests, and the release build. See [the run and test totals](#windows-ci-2027-01-02). The [manual checklist](#3-manual--gated-live-desktop--provider-checks) still needs live verification.

---

## 1. Current Architecture & Implementation Summary

- **Single guarded control plane (UI included):** `aries ui` starts the in-process control runtime (`LocalHost` + `UiOverlayBridge` in `src/host/`) **before** opening the Slint UI (`src/main.rs`). There is no child `aries.exe run` model runner from the UI, no `pill_runtime.toml`, and no UI-side Win32 input injection.
- **Wired subsystems:** `ElementCache` (`src/desktop/semantic/cache.rs`), offline `WinRtOcr` (`src/desktop/semantic/ocr.rs`), `TargetBinding`-gated `background_click` / `background_scroll` / `background_set_value` (`src/desktop/driver.rs`, `src/desktop/win32.rs`), `verify_with_optional_event` / `verify_by_event` (`src/control/execution.rs`, hook-ready with `None` event source in `src/control/work.rs`), `ReplanGuard::check_before_action`, `LoopTracker`, `UntrustedText` envelopes across all 7 channels (`src/context/untrusted.rs`), pre-persistence redaction (`src/memory/session_journal.rs`, `src/memory/store.rs`, `src/privacy_shield.rs`), `FailoverBrain` / `ProviderHealthTracker`, `TurnPolicy` (`src/audio/turn_policy.rs`), redacted `PointerAccuracyRecord` (`src/models/motor/telemetry.rs`, `src/telemetry/ledger.rs`), and `GrantScope::{Observe, Actuate}` + `MAX_GRANT_TTL`.
- **Deferred (Phase 3):** Win32 background-input restoration and clipboard-preserving paste.
- **Tracked progress:** see [PROGRESS.md](../PROGRESS.md).

---

## 2. Automated Verification (`FakeDesktop` — No Real Desktop Input)

### Windows CI (2027-01-02)

[Windows CI run 53282719135](https://github.com/er-del/aries/actions/runs/53282719135) passed on master at `f9e8f4d82dd93889d2e38b668354252c8171a9f1`. The run used headless Windows fixtures without provider credentials or real desktop input.

| Check | Command | Result |
| --- | --- | --- |
| Formatting | `cargo fmt --all -- --check` | Passed |
| Clippy | `cargo clippy --locked --all-targets -- -D warnings` | Passed |
| Automated tests | `cargo test --locked --no-fail-fast` | 2,053 passed, 0 failed, 11 ignored |
| Release build | `cargo build --locked --release` | Passed |

### Historical Phase 5 local run (2026-12-31)

This snapshot records the earlier local runs, including the formatting backlog and test failures that preceded the maintenance update.

| Suite / Check | Exact Command | Exit | Wall (s) | Result in this run |
| --- | --- | ---: | ---: | --- |
| Format | `cargo fmt --all -- --check` | `1` | `12.34` | Pre-existing backlog across 126 files (`tests/fault_matrix_suite.rs` clean) |
| Clippy (post-fix) | `cargo clippy --all-targets -j 3 -- -D warnings` | `0` | `94.38` | **PASS** — 0 warnings *(initial run: exit `0`, `112.68s`; rerun after fault-matrix fix: `5.81s`)* |
| Library unit tests (post-fix, Step 13b) | `cargo test --lib -j 3` | `0` | `115.54` | **`852p / 0f / 5i`** *(all 7 `privacy_shield::tests::*` pass after `src/privacy_shield.rs:246-249` fix)* |
| Fault matrix (Phase 5.1) | `cargo test --test fault_matrix_suite -j 3` | `0` | `13.42` | **`11p / 0f / 0i`** *(initial run: exit `101`, `9p / 2f`, `80.11s` — fixed)* |
| Compound stress | `cargo test --test compound_stress_suite -j 3` | `0` | `67.18` | **`6p / 0f / 1i`** |
| Control runtime | `cargo test --test control_suite -j 3` | `101` | `48.52` | **`208p / 2f / 0i`** *(improved from `4f` in Phase 0; 2 known baseline timeouts)* |
| UI boundary guard | `cargo test --test ui_boundary_suite -j 3` | `0` | `22.82` | **`10p / 0f / 0i`** |
| Prompt / UIA / OCR / memory / MCP injection (post-fix, Step 13c) | `cargo test --test injection_suite -j 3` | `0` | `82.65` | **`12p / 0f / 0i`** *(initial run: exit `0`, `21.22s`)* |
| Full suite (Step 11a, `--no-fail-fast`) | `cargo test --no-fail-fast -j 3` | `101` | `664.00` | Step 11a: `1,942p / 17f / 12i` (44 targets, 8 failed, 0 hangs). **Combined with post-fix Step 13b (`852p / 0f / 5i`):** **`1,943p / 16f / 12i`** (7 failed integration suites, `0` lib failures, `0` hangs) |
| Release build (post-fix, Step 13d) | `cargo build --release -j 3` | `0` | `735.67` | **PASS** — `release\aries.exe` = **`40,942,592` bytes** *(initial Step 11b: `482.52s`, `40,945,152` bytes)* |

*Note: runs executed serially with direct `C:\Users\Lenovo\.cargo\bin\cargo.exe` (`-j 3`, `rtk` bypassed) and `CARGO_TARGET_DIR=D:\Lenovo\Documents\aries-clean-release-build\target` (`D:` 145.86 GB free). Targeted suites included in Step 11a (`surface_loopback_suite`: `103p/0f/1i`, improved from `6f -> 0f`; `models_brain_suite`: `111p/2f/0i`, improved from `3f -> 2f` with close-code privacy leak passing).*

### Phase 5 vs. Phase 0 Baseline Comparison & Remaining 16 Failures

- **Phase 0 baseline ([Phase 0 progress log](../PROGRESS.md#phase-0--rewritten-prompts--baseline-2026-12-30)):** `1,821 passed / 25 failed / 12 ignored` (40 targets, 0 hangs after quarantining 1 test).
- **Phase 5 combined (Step 11a + Step 13b):** **`1,943 passed / 16 failed / 12 ignored`** (44 targets, `0` lib failures, `0` hangs).
  - Fixed vs. baseline: `surface_loopback_suite` (`6f -> 0f`), `control_suite` (`4f -> 2f`), `models_brain_suite` (`3f -> 2f`; `websocket_provider_close_code_is_reported_without_private_reason` now PASS).
  - Regression caught and fixed in Phase 5: `privacy_shield::tests::redacts_inline_kv_secrets_and_preserves_benign_prose` (`src/privacy_shield.rs:863`, fixed at `:246-249`).
- **Remaining 16 baseline failures (7 integration suites) + 1 quarantined hang:**
  1. `tests/authority_suite.rs` (`40p / 2f / 0i`): `disabled_brain_rejects_prompts_without_a_turn_or_grant_loss` (`:951`), `external_turn_settles_ready_or_listening_and_records_monitor_local_geometry` (`:1254`).
  2. `tests/brains_v04_suite.rs` (`6p / 2f / 0i`): `http_brain_resizes_to_the_default_or_explicit_edge_without_upscaling` (`:109`: `(1600, 900) != (1280, 720)`), `realtime_keeps_its_1024_default_and_caps_base64_even_with_an_override` (`:157`: `(1440, 810) != (1024, 576)`).
  3. `tests/control_suite.rs` (`208p / 2f / 0i`): `each_physically_confirmed_brain_action_counts_once` (`:418`: timeout), `wake_filters_pcm_and_background_before_provisional_and_committed_commands` (`:408`: timeout).
  4. `tests/decision_wire_suite.rs` (`16p / 1f / 1i`): `rerank_tracks_same_name_targets_on_the_full_frame_and_never_guesses` (`:268`: `Ambiguous motor target`); **quarantined hang (1):** `m1_singleton_candidates_use_typed_score_and_resolved_target_skips_rerank` (`#[ignore]`).
  5. `tests/issue1_gemini_suite.rs` (`39p / 6f / 0i`): `gemini_prefix_keeps_fixed_instructions_stable_across_direct_and_routed_rotations` (`:2293`), `idle_rotation_keeps_setup_for_usage_only_and_retries_after_new_work` (`:2884`), `live_local_eviction_reuses_the_socket_until_one_granted_go_away` (`:1712`), `live_commits_frame_then_drains_before_replacing_the_prefix` (`:1920`), `live_only_counts_consecutive_bad_calls_and_stops_before_the_third_correction` (`:42`: `ResetWithoutClosingHandshake`), `malformed_arguments_point_to_the_field_and_never_consume_a_sequence_number` (`:42`: `ResetWithoutClosingHandshake`).
  6. `tests/models_brain_suite.rs` (`111p / 2f / 0i`): `deepseek_advances_scene_only_with_accepted_screens_and_sees_tool_result_screens` (`:2176`: `"high" != "auto"`), `openai_resizes_and_replaces_screens_including_post_tool_images` (`:815`: `"high" != "auto"`).
  7. `tests/realtime_suite.rs` (`19p / 1f / 0i`): `image_is_a_conversation_item_without_pcm_and_microphone_keeps_its_rate_across_packets` (`:1077`: `(32, 24) != (16, 12)`).

*(Note: `cargo test --lib` recreated `docs/screenshots/confirm/{confirm_dark,confirm_light,confirm_password_refused_light}.png` as a test side effect.)*

---

## 3. Manual / Gated Live Desktop & Provider Checks

These checks **require explicit user consent** on a real Windows 11 desktop or live provider credentials and are **not** run in automated suites:

| # | Check | What to Verify | Status |
| --- | --- | --- | --- |
| 1 | Live click / type / stop | Simple click, multi-line text entry, and immediate stop releasing held keys | **Needs manual test** |
| 2 | `aries.exe ui` interactive smoke | Launch in-process control runtime + Orb / Pill / Panel / Main Window / Tray; verify zero child `aries.exe run` processes | **Needs manual test** |
| 3 | Multi-DPI visual QA | Layout, hitboxes, and coordinate alignment across `100%`, `125%`, `150%`, `200%` scaling and multi-monitor edges | **Needs manual test** |
| 4 | `WDA_EXCLUDEFROMCAPTURE` | Visual confirmation that Orb, Pill, Panel, and cursor overlay render over wallpaper and stay excluded from `BitBlt` captures | **Needs manual test** |
| 5 | Physical hotkeys & takeover | `Alt+A`, `Alt+S`, `Ctrl+Alt+S`, `Alt+Space`, single `Esc` immediate terminate, `F8`, physical mouse/keyboard takeover, `Allow once`, and `Enable Full` attestation | **Needs manual test** |
| 6 | Live provider failover & rate limits | Real provider requests (Gemini HTTP/Live, OpenAI SIWC OAuth, OpenRouter, Groq, NVIDIA NIM, local Ollama/LM Studio), cooldowns, and rate-limit errors | **Needs manual test** |
| 7 | Live mic / VAD / TTS / barge-in | Real microphone capture, silence endpointing, speech playback, barge-in flush, and no execution of partial transcripts | **Needs manual test** |
| 8 | Live `WinRtOcr` accuracy | Real Windows display text recognition across DPI/themes (offline, zero network) | **Needs manual test** |
| 9 | Live UIA helper process tree | Helper spawns cleanly, stays contained in its Job Object, and exits cleanly with zero orphan processes on stop/crash | **Needs manual test** |

---

## 4. Historical Live QA Notes (2026-12-26 — Superseded)

> [!NOTE]
> Everything in this section records an **early historical snapshot (2026-12-26)** prior to the Phase 0–4 control-plane consolidation, `LocalHost`/`UiOverlayBridge` rewiring, single-`Esc` immediate termination, updated hotkeys (`Alt+A` / `Alt+S` / `Alt+Space`), and current `38×38` / `364×42` / `332 px` surface dimensions. Old pass counts (`1,677 passed / 0 failed` from 2026-12-26) are **not current** and must not be cited as today's status.

### Historical Live Observations (2026-12-26)

- **Pill essay task (Ask mode, historical runner):** launched `Notepad`, typed 696 characters (`outcome: "allowed"`, `decider_calls_saved: 1`, `images_sent: 3`, child exited cleanly after `47.5 s`). A newline-omission bug in `\n` typing was subsequently fixed in `src/desktop/win32/input.rs` (to send `VK_RETURN` and skip `\r`).
- **Stop halfway (`Ctrl+Alt+S`):** stopped active child task cleanly (`5 ms` exit, UI stayed alive).
- **Floating surface & idle memory:** idle RAM measured at `33.4 MB`; hover glow did not open Pill; clicking Orb focused Pill; short model ID rendered cleanly; `Dark` label centered in Panel; `"open Notepad"` executed as an instant command; stop updated status text.
- **Hosted screenshot consent (`aries run`):** verified with a local live-run TOML config with zero `hosted_screenshot_omitted_no_consent` warnings (`images_sent: 2`).
- **Physical-input takeover (`aries run`):** physical mouse motion paused automation and logged `action_kind: "takeover"`, `outcome: "takeover"`.
- **Historical scratch captures inspected (not committed in repo):** `surface_orb.png`, `surface_pill.png`, `surface_panel.png`, `settings_full_dark.png`.

### Historical Gap Notes (2026-12-26 — Status Changed by Phases 1–4)

- The old child-process Pill model runner (`stdin` waiting on `quit`) was **removed** in Phase 1 when `aries ui` switched to the in-process control plane (`LocalHost` + `UiOverlayBridge`).
- Single `Esc` immediate termination replaced the old double-`Esc` pause/terminate flow (`src/control/owner/intervention.rs`).
- Default registered hotkeys were simplified to `Alt+A` (command bar), `Alt+S` (stop, plus `Ctrl+Alt+S` via `KeyEdges`), `Alt+Space` (mic), `Esc`, and `F8`.
- `ActionHighlight` visual drawing, live `ConfirmPromptWindow` human clicks, visual cursor glide inspection, and multi-DPI scaling checks remain in Section 3 (Manual / Gated).
