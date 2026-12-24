# Progress

## Phase 1: Windows-only Aries — DONE

### Done
- Recorded all user decisions in [PLAN.md](PLAN.md) §5 (drop recording/uplink/ACP/TUI; hotkeys `Ctrl+Alt+Space`, double `Esc` + `Ctrl+Alt+S`; Windows accent + Gemini first; non-admin; Full mode hard block only for download-piped-to-shell; `release` thin LTO / 16 CGU + `dist` fat LTO / 1 CGU; debug test profile).
- Copied Windows-relevant DeskDive sources into `src/` (211 files), wrote Windows-only [Cargo.toml](Cargo.toml) (removed Linux/macOS crates, `ratatui`, `crossterm`, `wayland`/`tray` features) and [build.rs](build.rs).
- Dropped `recording/`, `daemon/acp.rs`, `daemon/uplink.rs`, `daemon/server/jobs.rs`, `daemon/local_stream.rs`, `tui/`, and all Linux/macOS modules & `cfg(feature = "wayland" | "tray")` code (including `AgentPermission` card plumbing).
- Renamed `DeskDive`/`deskdive`/`DESKDIVE` → `Aries`/`aries`/`ARIES` across 61 source files; set default config dir to `%LOCALAPPDATA%\Aries`; stripped upstream repo/website/update URLs.
- Created [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) with full copyright notices and license texts (DeskDive MIT OR Apache-2.0, Freefall MIT, open-skydive MIT, opendyv/OPENDIVE/dexter Apache-2.0, tiny-skia BSD-3-Clause, hyper-util MIT, self_cell/r-efi Apache-2.0).
- Kept DeskDive's existing safety gate and `FakeDesktop` backend intact.
- Fixed `overlay::win32::tests::scroll_registration_returns_only_with_the_acknowledged_review` (attempt 1, no weakening/ignoring): root cause was `"long detail ".repeat(240)` fitting inside the card height at `1920x1080` `1.00x` DPI (`card.overflow == 0`), so `card_scroll_hit` legitimately returned `None`. Increased repeat count to `600` to guarantee overflow at 1.00x DPI.
- Updated `overlay::panel::tests::scaled_views_stay_on_the_work_area_and_hit_only_visible_controls` height check (`424 → 388` after dropping the 36-px Recording row).
- Copied TLS test fixtures into `tests/fixtures/tls/`.

### Not done (deferred by plan)
- Phase 2+: instant commands, streaming line parser, `StreamGuard`, UI memory (`src/memory/`).
- Phase 3: Windows Credential Manager & `config/models.toml`.
- Phase 4: Ask/Full permission modes & global stop hotkey (`Ctrl+Alt+S`).
- Phase 5: Slint UI (`aries ui` currently prints that Phase 5 adds it and exits unavailable) & SVG logo.
- Phase 6–8: `skills/aries/SKILL.md`, voice STT, `dist` fat-LTO benchmarks, cleanup.
- Integration test suites from `reference/DeskDive/tests/` were not ported in Phase 1.
- `tests/fixtures/tls/localhost.der` is a binary test cert fixture copied from DeskDive and still contains its original CN string.
- `src/doctor.rs:527` (dead Linux branch) still mentions `--features wayland` and `https://example.invalid/aries`.

### How each item was verified
- Debug unit tests: `cargo test --lib` → `536 passed, 0 failed, 5 ignored` (`26.72s` run).
- Clippy: `cargo clippy --lib --bins -- -D warnings` → `No issues found`.
- Release build (thin LTO, 16 CGU): `cargo build --release` → exit `0` (`11m 47s`, `20,603,392 B` / `19.649 MiB`).
- Runtime checks (read-only, no mouse/keyboard control):
  - `target\release\aries.exe --version` → `aries 0.1.0`
  - `target\release\aries.exe doctor --json` → exit `0` (`1,812 ms`, `5/5 ok`)
  - `target\release\aries.exe self-check --json` → exit `0` (`1,799.7 ms`, `capture_excluded: true, captured: true, hud_visible: true, monitor_healthy: true`)
- Brand check across non-`reference/` non-`target/` files: zero `deskdive`/`lymvista` hits in `src/`, `Cargo.toml`, or `build.rs` (only notices, planning/prompt files, and binary `tests/fixtures/tls/localhost.der`).

## Phase 1 leftovers — DONE (`617697b`)

### Done
- Removed dead Linux branches, `#[cfg(feature = "wayland")]` gates, and `https://example.invalid/aries` placeholder from [src/doctor.rs](src/doctor.rs).
- Fixed two real leftover `.config/aries` bugs uncovered by ported tests: [src/models/brain/history.rs](src/models/brain/history.rs) and [src/models/routing.rs](src/models/routing.rs) now use `default_config_dir()` (`%LOCALAPPDATA%\Aries`), plus doc/copy updates in `src/cli/mod.rs` and `src/ui_copy.rs`.
- Added [aries.example.toml](aries.example.toml) (renamed from DeskDive's example config) and ported 31 Windows-relevant integration test suites + `tests/fixtures/{fault,stress,surface}/` from `reference/DeskDive/tests/`.
- Updated hardcoded `.config/aries` paths + `LOCALAPPDATA` env in `host_suite`, `issue1_gemini_suite`, `models_brain_suite`, and `logging_suite`.
- Verified `cargo clippy --all-targets -- -D warnings` passes cleanly.

### Skipped from `reference/DeskDive/tests/` (and why)
- Linux/macOS/installer: `native_linux_suite.rs`, `native_macos_suite.rs`, `cli_print_config_session.rs`, `platform_suite.rs`, `supervised_suite.rs`, `installer_*.rs` (5 files).
- Dropped features (`recording`, `tui`, `acp`/`uplink`): `recording_suite.rs`, `tui_suite.rs`, `cli_suite.rs`, `contracts_suite.rs`, `daemon_suite.rs`, `fault_matrix_suite.rs`, `hud_overlay_suite.rs`, `q3_replay_suite.rs`, `sensory_fluidity_suite.rs`, `native_win32_suite.rs` (references `RecordingState` / `hud_snapshot::for_recording`).
- Inside ported suites: 5 macOS `AXSecureTextField` tests in `safety_v04_suite.rs`, 1 recording test in `memory_suite.rs`, 1 TUI test in `telemetry_i18n_suite.rs`, 1 ACP test in `logging_suite.rs`.

## Phase 2: Instant commands, warm UIA worker, and 4-tier UI memory — DONE

### Done
- Ported Freefall-derived instant command grammar in [src/instant/](src/instant/) (`mod.rs`, `keys.rs`, `open_links.rs`): scroll (notches/pages/15 s `again` & `a little more`), tabs, zoom, browser-guarded shortcuts (`find`, `back`, `forward`, `reload`, `new tab`, `close tab`), `undo`, `press <chord>`, `click`/`double`/`right click`, `type`, `open <app|url>`, `minimize`, `close`, polite prefix stripping, tasky guard, and generic on-screen noun stop-words (`file`, `folder`, `menu`, `document`, etc., so `"open the file"` goes to the model).
- Ported Freefall-derived streaming line parser (`LineParser`, `norm1000`↔pixel, element refs `#N`, smart-quote/bullet/fence stripping) and `StreamGuard` (dedup/reorder/divergence halt) in [src/grammar/](src/grammar/).
- Added persistent warm UIA worker (`--aries-uia-worker`) in [src/desktop/semantic/uia.rs](src/desktop/semantic/uia.rs) using Job-Object-supervised `HelperKind::SemanticWorker` in [src/subprocess/mod.rs](src/subprocess/mod.rs) (u32be length-prefixed framing, COM + `CUIAutomation` initialized once, per-call timeout, auto-restart once on error/exit, `UiaSelector` lookup checking `UIA_IsPasswordPropertyId` before reading name/bounds).
- Added Win32 direct/metadata helpers on `Win32Desktop` in [src/desktop/win32.rs](src/desktop/win32.rs) and [src/desktop/win32/focus.rs](src/desktop/win32/focus.rs): `minimize_window` (`SW_MINIMIZE`), `close_window` (`WM_CLOSE`), `window_class`, `window_dpi`, `app_version` (exe size+mtime fingerprint), and `system_uses_light_theme`.
- Built versioned 4-tier UI memory in [src/memory/](src/memory/) (`store.rs`, `resolver.rs`, `mod.rs`):
  - Persists to `%LOCALAPPDATA%\Aries\ui_memory.json` with `format_version = 1`, v0→v1 migration, atomic temp-sibling write, future-version rejection, delete/export APIs.
  - Resolution order: `Direct` → `UiaSelector` → `SavedPosition` (nearest window corner + `app_version`/`dpi`/`theme` + 32×32 XXH3/8×8-luma patch check) → `Model` (via `BrainModelLookup` wrapping DeskDive's `Brain` + `StreamGuard` + `LineParser`).
  - Password fields are unconditionally refused from saving and discarded if encountered.
  - Stale entries are discarded without clicking the wrong spot and refound via the model.
  - Every resolution emits a `tracing::info!` event and appends a JSONL record (`step`, `model_calls`, `discarded_stale`, `verified`, `elapsed_us`) to `%LOCALAPPDATA%\Aries\resolution_log.jsonl`.
- Wired `src/instant`, `src/grammar`, and `src/memory` into the real `aries.exe` command path:
  - [turn.rs](src/control/owner/dialogue/turn.rs), [owner.rs](src/control/owner.rs), [session.rs](src/control/owner/session.rs), [dialogue.rs](src/control/owner/dialogue.rs), [control/instant.rs](src/control/instant.rs), [control/native.rs](src/control/native.rs), [control/work.rs](src/control/work.rs), [control/gate.rs](src/control/gate.rs).
  - `work.rs` browser-only `Action::Key` recheck narrowed to `parse_browser` chords (`is_browser_recheck_chord`) so global instant chords (e.g. `zoom in`) work in any app while keeping browser-only safety rechecks intact.
- Set `debug = "line-tables-only"` under `[profile.dev]` in [Cargo.toml](Cargo.toml) (kept disk at `19–25 GB` free across all 32 integration suites).
- Added [tests/phase2_command_path.rs](tests/phase2_command_path.rs) exercising the real `ControlHandle::command()` path.
- Fixed test isolation in `authority_suite.rs` and `routing_suite.rs` (`LOCALAPPDATA` + `AppData/Local/Aries`).

### Not done
- Tier 4 live model-discovery step was not exercised live (no API key configured; the live run used a pre-seeded UIA selector pointing to our test window).
- `resolution_log.jsonl` for `Direct` instant commands currently logs `elapsed_us: 0` (before Win32 dispatch finishes) and empty `app` when no prior observation exists.
- Phase 3+: `config/models.toml` & Credential Manager, Ask/Full permission modes & `Ctrl+Alt+S` stop hotkey, Slint UI & SVG logo, skill/voice/benchmarks/cleanup.

### How each item was verified
- Phase 1 leftovers (`617697b`): 31 ported integration suites ran (11 initial path/example failures fixed and re-verified passing; `models_brain_suite::paused_reload_replaces_retained_memory_before_the_first_http_and_realtime_request` passed after fixing `history.rs`).
- Unit tests: `cargo test --lib` → `549 passed; 0 failed; 5 ignored` (`16.43s`).
- Integration suites: all **32/32** passed (including `phase2_command_path`: 1, `control_suite`: 203, `authority_suite`: 37, `routing_suite`: 55, `surface_loopback_suite`: 103).
- Clippy: `cargo clippy --all-targets -- -D warnings` → exit `0` (0 warnings).
- Release build (thin LTO, 16 CGU): `cargo build --release` → exit `0` (`4m 23s`, `19.05 GB` free).
- Live run via `target\release\aries.exe run --text-only` against isolated `"Aries Live Test Window"` (temp `LOCALAPPDATA`, no model configured, foreground title asserted before every step):
  1. Saved UIA selector (cold worker spawn) `"click target button"` → `uia_selector`, `model_calls: 0`, resolver `257.5 ms` (`257,503 µs`), end-to-end wall `1,775 ms` (`clicks=1`).
  2. Repeat after move/resize (`(160,140) 360×200` → `(340,220) 440×260`) `"click target button"` → `uia_selector`, `model_calls: 0`, resolver `48.9 ms` (`48,927 µs`), end-to-end wall `344 ms` (`clicks=2`).
  3. Instant command `"minimize this"` → `direct`, `model_calls: 0`, resolver logged `0 µs`, end-to-end wall `48 ms` (`minimized=True`).

### Next step
Start a new conversation with `Do prompts/phase-3.md` (providers, `config/models.toml`, and Windows Credential Manager).
