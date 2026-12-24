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

### Next step
Start a new conversation with `Do prompts/phase-2.md` (instant commands, streaming parser + `StreamGuard`, and 4-tier UI memory).
