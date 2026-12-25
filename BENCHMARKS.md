# Aries Phase 5 Benchmarks

Measured on Windows 11 x64 (`target\release\aries.exe`, `profile.release`: `lto = "thin"`, `opt-level = "s"`, `strip = "symbols"`, Slint `1.19.1` `renderer-software`).

| Metric | Target | Measured | Status |
|---|---|---|---|
| Cold start (`--version`, p50 of 10 runs) | `< 500 ms` | **`44.4 ms`** (`43.03–55.64 ms`) | PASS |
| Release binary size (`aries.exe`) | lean | `29.54 MiB` (`30,977,536 B`) | Measured |
| Hotkey → command bar visible (p50, ≥20 runs) | `< 100 ms` | Not measured interactively yet | Pending live desktop run |
| Idle CPU (resident tray + hidden window) | `~0%` | Not measured interactively yet | Pending live desktop run |
| Idle RAM (resident tray + hidden window) | `< 80 MB` | Not measured interactively yet | Pending live desktop run |

Note: Earlier baseline `cargo test --release` timings and DeskDive GDI capture (`53.78 ms p50` at 1080p) are recorded in `PLAN.md`. Interactive desktop measurements (hotkey latency, idle CPU/RAM) were deferred so we never took control of the real desktop unprompted.
