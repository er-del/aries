# Benchmarks

Measured on this Windows 11 (x64) machine (`1920x1080`, `96 DPI / 1.00x`, primary monitor `\\.\DISPLAY1`).
Toolchain: `rustc 1.100.1` (`x86_64-pc-windows-msvc`), VS 2022 Build Tools `17.14.47`, Windows SDK `10.0.26100.0`.

## Targets vs Baseline

| Measure | Aries target | DeskDive v0.5.0 baseline | Notes |
|---|---:|---:|---|
| Instant command, submit to input sent (p50) | `< 30 ms` | N/A (always model-routed) | New in Phase 2 |
| Saved-memory action, submit to input sent (p50) | `< 60 ms` | N/A (no UI selector memory) | New in Phase 2 |
| Command bar visible after hotkey | `< 100 ms` | N/A (TUI/overlay only) | New in Phase 5 |
| Cold start to usable | `< 500 ms` | `83.69 ms` (`--version`), `1,332 ms` (`self-check`) | README notes `~872 ms` daemon start |
| Idle CPU / memory | `~0%` / `< 80 MB` | Not measured yet | Measure in Phase 5/8 |

## DeskDive v0.5.0 Unmodified Baseline (Windows 11, release fat-LTO stripped)

Build command: `cargo build --release --manifest-path reference\DeskDive\Cargo.toml`
Build time: `19m 08s` (265 crates compiled, clean exit 0).

| Metric | Value | Comparison vs DeskDive docs |
|---|---:|---|
| Binary size (`deskdive.exe`) | `18,767,360 B` (`17.898 MiB`) | README claims `~10–14 MB` (`11.4 MiB` v0.4.2); `docs/benchmarks.md` lists `14.410 MiB` (`x86_64-pc-windows-gnu` v0.5.0) |
| `--version` wall time (10 runs) | min `79.69 ms` / **p50 `83.69 ms`** / max `113.75 ms` | Docs list Linux `1.05 ms` |
| `doctor --json` wall time | `2,921.83 ms` (`6/6 ok`) | Docs list Linux `1,701.84 ms` |
| `self-check --json` wall time | `1,332.3 ms` (`4/4 true`) | `capture_excluded: true` verified live on this PC |
| `bench` 1080p capture (20 frames, GDI `BitBlt` + `CAPTUREBLT`) | **p50 `53.78 ms`**, p95 `68.33 ms` (`20/20`) | Docs headline Linux X11 `5.74 ms`; Windows GDI is ~9x slower → reinforces UIA-first + cropped capture |
| `bench` `verify_os` (19 runs) | **p50 `0.042 ms`**, p95 `0.125 ms` | Fast in-memory/OS state check |
| UIA helper subprocess | Not measured on this PC | Docs report `69.09–72.53 ms` (`11.57 MiB` WS) on KVM |

### DeskDive `doctor --json` output (summary)
- Physical input monitoring: `ok` (`active`)
- Input injection: `ok` (`available`)
- Monitor `\\.\DISPLAY1`: `ok` (`1920x1080 at (0, 0) · 96.0 DPI (1.00x) primary`)
- HUD scale: `ok` (`1.00x`)
- Capture exclusion: `ok` (`Native capture cycle check`)
- Screen recording: `ok` (`Media Foundation H.264`)

### Not run on DeskDive (by safety rule)
- `deskdive bench --gui` (moves real mouse and draws on desktop)
- `native_win32_suite` live Session 1 `--ignored` tests
