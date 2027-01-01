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

---

## 2026-12-30 Benchmarks (Automated, Non-GUI, Offline)

Raw logs and JSON/CSV artifacts: [docs/benchmarks/2026-12-30/](docs/benchmarks/2026-12-30/) (`env.txt`, `git_status.txt`, `build_incremental.txt`, `startup_first_post_build.txt`, `startup_version_warm20.csv`, `doctor.json`, `bench_summary_stdout.json`, `samples.jsonl`, `summary.json`, `summary.csv`, `quality_gates.log`).

### Environment
- **Date:** `2026-12-30` (`+05:30`)
- **Git commit:** `4a057bd` (`50` dirty entries — full list in [git_status.txt](docs/benchmarks/2026-12-30/git_status.txt))
- **OS:** Microsoft Windows 11 Home Single Language `10.0.26200` (Build `26200`)
- **CPU:** AMD Ryzen 3 7320U with Radeon Graphics (`4C/8T`)
- **RAM:** `8 GB (usable: 7.24 GB)`
- **GPU:** AMD Radeon 610M
- **Display:** `1920x1080` at `(0, 0)`, `96.0 DPI` (`1.00x`) primary
- **Power mode:** Balanced (`381b4222-f694-41f0-9685-ff5bb260df2e`)
- **Network / Model / Provider:** none (offline; no API calls authorized)
- **Binary:** `D:\Lenovo\Documents\aries-clean-release-build\target\release\aries.exe` (rebuilt after confirming 7 source files were newer than the prior `12:09:13` binary)

### Exact Commands Run
```powershell
$env:CARGO_TARGET_DIR = 'D:\Lenovo\Documents\aries-clean-release-build\target'
cargo build --release -j 2
& "$env:CARGO_TARGET_DIR\release\aries.exe" doctor --json
& "$env:CARGO_TARGET_DIR\release\aries.exe" --version   # 1 post-build + 20 warm runs
& "$env:CARGO_TARGET_DIR\release\aries.exe" bench --output docs/benchmarks/2026-12-30 --json
cargo clippy --all-targets -j 2 -- -D warnings
cargo test --no-fail-fast -j 2 -- --skip m1_singleton_candidates_use_typed_score_and_resolved_target_skips_rerank
```

### 1. Size & Build
| Metric | Result | Comparison vs Phase 5 |
|---|---|---|
| Release binary (`aries.exe`) | **`38.89 MiB`** (`40,783,360 B`) | **`+27.2%` regression** vs `30.57 MiB` (`32,051,712 B`) |
| Installer size | not measured | no installer artifact exists in repo |
| Clean build time | not measured | skipped to preserve shared `D:` Cargo cache (requires explicit OK) |
| Incremental release build (`cargo build --release -j 2`) | **`998.63 s`** (`16m 38s`, exit `0`, 1 `dead_code` warning in `src/ui/app.rs:6362`) | not comparable (earlier Phase 5 table recorded `4m 06s` on different delta) |

### 2. Startup (`--version`)
| Metric | n | Result | Comparison vs Phase 5 |
|---|---|---|---|
| First post-build run (`--version`) | 1 | `4205.07 ms` (unprimed OS cache / Defender scan; standby list **not** flushed — requires admin) | not directly comparable to warm runs |
| Warm start (`--version`, runs after 1st) | 20 | `p50 = 66.62 ms`, `p95 = 74.61 ms`, `min = 61.01 ms`, `max = 74.91 ms` | **`+46.7%` regression** vs `45.4 ms` p50 (still `< 500 ms` target) |
| Time until ready for interactive UI input | 0 | not measured | requires launching UI / hotkey interaction (not approved) |

### 3. Resources
| Metric | Result | Reason if not measured |
|---|---|---|
| Idle / active / peak RAM | not measured | requires resident UI launch (not run in this offline CLI pass) |
| Idle / active CPU | not measured | requires resident UI launch / desktop activity |
| 30-minute memory growth | not measured | not run in this pass |

### 4. Pipeline (`aries.exe bench`, no `--gui`, no model route)
| Metric | n | Passed / Failed / Skipped | Timing | Comparison vs Historical |
|---|---|---|---|---|
| `capture` | 20 | 20 / 0 / 0 | `p50 = 49.78 ms` (interp. median `49.95 ms`), `p95 = 65.38 ms`, `min = 32.54 ms`, `max = 68.78 ms` | **`-7.4%` faster** vs historical `53.78 ms` p50 |
| `verify_os` | 19 | 19 / 0 / 0 (`contradicted: 19` — static desktop) | `median = 0.034 ms`, `range = 0.025–0.121 ms` (`p95` omitted, `n < 20`) | no prior baseline |
| `grounding` | 0 | 0 / 0 / 1 | not measured | no visual grounder configured |
| `brain_ttft` | 0 | 0 / 0 / 1 | not measured | no model/API route authorized |
| `vla_handshake` | 0 | 0 / 0 / 1 | not measured | continuous motor not selected |
| `vla_step` | 0 | 0 / 0 / 1 | not measured | continuous motor not selected |
| `verify_visual` | 0 | 0 / 0 / 1 | not measured | no visual verifier configured |
| `os_gui_20` (incl. action injection) | 0 | 0 / 0 / 1 | not measured | requires `--gui` (moves mouse & draws on desktop; awaiting explicit OK) |

`aries doctor --json`: **PASS** (`exit 0`, `status: "ok"` — physical input monitoring `active`, input injection `available`, capture exclusion `available`).

### 5. End-to-End & 6. Reliability (10 tasks × 5 runs)
- **Not measured** — requires mouse/keyboard takeover on the real desktop and a chosen model route (awaiting explicit OK).
- **Competitors (SkyDive / Opensky):** **not measured** (not approved).

### 7. Quality Gates
- **`cargo clippy --all-targets -j 2 -- -D warnings`:** **FAIL (`exit 101`)** — 1 error: unused function `copy_utf8_to_clipboard` at `src/ui/app.rs:6362` (`-D dead-code`).
- **`cargo test --no-fail-fast -j 2 -- --skip m1_singleton_candidates_use_typed_score_and_resolved_target_skips_rerank`:** **FAIL (`exit 101`)** — **`1,819 passed; 27 failed; 11 ignored`** across 40 test binaries (`codex_oauth` 6/6 and `codex_responses` 4/4 passed; `decision_wire_suite::m1_singleton_candidates_use_typed_score_and_resolved_target_skips_rerank` skipped after hanging >19 min in an earlier run).
  - Failing suites:
    - `authority_suite` (2 failed, 35 passed)
    - `brains_v04_suite` (2 failed, 6 passed)
    - `control_suite` (4 failed, 202 passed)
    - `decision_wire_suite` (1 failed, 16 passed, 1 skipped)
    - `issue1_gemini_suite` (7 failed, 38 passed)
    - `models_brain_suite` (3 failed, 110 passed)
    - `realtime_suite` (1 failed, 19 passed)
    - `surface_loopback_suite` (7 failed, 96 passed, 1 ignored)

### Regressions > 10% vs Phase 5
1. **Binary size:** `30.57 MiB → 38.89 MiB` (**`+27.2%`**).
2. **Warm `--version` startup:** `45.4 ms → 66.62 ms p50` (**`+46.7%`**; still well below the `< 500 ms` target).
3. **Quality gates:** `clippy` now fails on 1 unused function (`src/ui/app.rs:6362`), and 27 integration tests fail + 1 hangs (`docs/benchmarks/2026-12-30/quality_gates.log`).
