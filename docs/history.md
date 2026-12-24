# Aries Build History

Detailed logs moved out of `PROGRESS.md` to keep it concise.

## Phase 1: Windows-only Aries — DONE

### Done
- Recorded all user decisions in [PLAN.md](../PLAN.md) §5 (drop recording/uplink/ACP/TUI; hotkeys `Ctrl+Alt+Space`, double `Esc` + `Ctrl+Alt+S`; Windows accent + Gemini first; non-admin; Full mode hard block only for download-piped-to-shell; `release` thin LTO / 16 CGU + `dist` fat LTO / 1 CGU; debug test profile).
- Copied Windows-relevant DeskDive sources into `src/` (211 files), wrote Windows-only [Cargo.toml](../Cargo.toml) and [build.rs](../build.rs).
- Dropped `recording/`, `daemon/acp.rs`, `daemon/uplink.rs`, `daemon/server/jobs.rs`, `daemon/local_stream.rs`, `tui/`, and all Linux/macOS modules & `cfg(feature = "wayland" | "tray")` code.
- Renamed `DeskDive`/`deskdive`/`DESKDIVE` → `Aries`/`aries`/`ARIES` across 61 source files; default config dir `%LOCALAPPDATA%\Aries`; stripped upstream repo/website/update URLs.
- Created [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md) with full copyright notices and license texts.
- Fixed `overlay::win32::tests::scroll_registration_returns_only_with_the_acknowledged_review` (`repeat(240)` → `600`).
- Updated `overlay::panel::tests::scaled_views_stay_on_the_work_area_and_hit_only_visible_controls` height check (`424 → 388`).
- Copied TLS test fixtures into `tests/fixtures/tls/`.

### Verification
- `cargo test --lib` → `536 passed, 0 failed, 5 ignored` (`26.72s`).
- `cargo clippy --lib --bins -- -D warnings` → clean.
- `cargo build --release` → exit `0` (`11m 47s`, `20,603,392 B`).
- `aries.exe doctor --json` → `5/5 ok`, `aries.exe self-check --json` → exit `0`.

## Phase 1 leftovers — DONE (`617697b`)

- Removed dead Linux branches, `cfg(feature = "wayland")` gates, and placeholder URL from [src/doctor.rs](../src/doctor.rs).
- Fixed `.config/aries` leftovers in `src/models/brain/history.rs` and `src/models/routing.rs` to use `default_config_dir()`.
- Added [aries.example.toml](../aries.example.toml) and ported 31 Windows-relevant integration test suites + fixtures from `reference/DeskDive/tests/`.
- `cargo clippy --all-targets -- -D warnings` clean.

## Phase 2: Instant commands, warm UIA worker, and 4-tier UI memory — DONE (`2f45720`)

- Ported Freefall-derived instant command grammar in `src/instant/` (`mod.rs`, `keys.rs`, `open_links.rs`).
- Ported Freefall-derived streaming line parser (`LineParser`, `norm1000`↔pixel, `#N` refs) and `StreamGuard` in `src/grammar/`.
- Added persistent warm UIA worker (`--aries-uia-worker`) in `src/desktop/semantic/uia.rs` using Job-Object-supervised `HelperKind::SemanticWorker`.
- Added Win32 direct/metadata helpers (`minimize_window`, `close_window`, `window_class`, `window_dpi`, `app_version`, `system_uses_light_theme`).
- Built versioned 4-tier UI memory in `src/memory/` (`store.rs`, `resolver.rs`, `mod.rs`): `Direct` → `UiaSelector` → `SavedPosition` → `Model`, password field refusal, stale discard, `resolution_log.jsonl`.
- Wired `src/instant`, `src/grammar`, and `src/memory` into `ControlHandle::command()` path; added `tests/phase2_command_path.rs`.
- Set `debug = "line-tables-only"` under `[profile.dev]` in `Cargo.toml`.

### Verification
- `cargo test --lib` → `549 passed; 0 failed; 5 ignored` (`16.43s`).
- All **32/32** integration suites passed.
- `cargo clippy --all-targets -- -D warnings` → exit `0`.
- `cargo build --release` → exit `0` (`4m 23s`).
- Live test window (`target\release\aries.exe run --text-only`):
  1. Saved UIA selector (cold worker) → `uia_selector`, `model_calls: 0`, resolver `257.5 ms`, wall `1,775 ms`.
  2. Repeat after move/resize → `uia_selector`, `model_calls: 0`, resolver `48.9 ms`, wall `344 ms`.
  3. `"minimize this"` → `direct`, `model_calls: 0`, wall `48 ms`.
