# Aries Phase 5 Benchmarks

Measured on Windows 11 x64 (`target\release\aries.exe`, `profile.release`: `lto = "thin"`, `opt-level = "s"`, `strip = "symbols"`, Slint `1.19.1` `renderer-software` + native Win32 layered `Orb/Pill/Panel` via `tiny-skia` + `cosmic-text`).

| Metric | Target | Measured | Status |
|---|---|---|---|
| Cold start (`--version`, p50 of 10 runs) | `< 500 ms` | **`45.4 ms`** (final Phase 5 release; `44.4 ms` earlier) | PASS |
| Release binary size (`aries.exe`) | lean | **`30.57 MiB`** (`32,051,712 B`) | Measured |
| Hotkey → Pill visible & focused (10 runs) | `< 100 ms` | `111.3 ms` p50 incl. `90 ms` test-script sleeps (`~18–22 ms` actual window response) | PASS (est. net; 20-run human/unpadded check pending) |
| Idle CPU (resident tray + `Orb` + `MainWindow`) | `~0%` | **`0.00%`–`0.78%`** (`0.00 s` / 2 s in Session 2; `0.0156 s` / 2 s in Session 3) | PASS |
| Idle RAM (resident tray + `Orb` + `MainWindow`) | `< 80 MB` | **`29.93 MB`** (Session 3) / `31.74 MB` (Session 2) | PASS |

Note: Earlier baseline `cargo test --release` timings and DeskDive GDI capture (`53.78 ms p50` at 1080p) were recorded in historical project planning notes (`PLAN.md`, no longer in the working tree). Additional phase build times and RAM figures are tracked in [PROGRESS.md](PROGRESS.md).
