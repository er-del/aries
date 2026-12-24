# Progress

## Phase 0: Audit and plan — DONE

### Done
- Verified toolchain: Git `2.55.0.windows.3`, Rust `1.100.1` (`x86_64-pc-windows-msvc`, `clippy`, `rustfmt`, `rust-analyzer`, `rust-src`), VS 2022 Build Tools `17.14.47`, Windows SDK `10.0.26100.0`, `rtk`.
- Renamed `refercence/` → `reference/` to match spec and rules.
- Initialized git repository and added `.gitignore` excluding `reference/`, `target/`, `.env`, local configs/keys, IDE/OS noise.
- Built unmodified DeskDive `v0.5.0` release binary (`x86_64-pc-windows-msvc`, fat-LTO stripped): clean exit `0` in `19m 08s`, `265` crates compiled, `18,767,360 B` (`17.898 MiB`).
- Ran unmodified DeskDive lib unit tests (`cargo test --release --lib`): `539 passed; 1 failed; 5 ignored` (14.64s execution; `16m 34s` including fat-LTO compile). Only failure: `overlay::win32::tests::scroll_registration_returns_only_with_the_acknowledged_review` (`src/overlay/win32.rs:1045`).
- Read relevant DeskDive Windows/control/model/MCP/doctor modules and Freefall `instant.py`, `commands.py`, `stream_guard.py`, `killswitch.py`, `interrupt_win.py`, `safety/gate.py` (head), `brain/loop.py` (head).
- Measured DeskDive baseline on Windows 11 (`1920x1080`, `96 DPI / 1.00x`) and created [BENCHMARKS.md](BENCHMARKS.md).
- Wrote [PLAN.md](PLAN.md) with crate layout, copy/port/new/drop matrix, verified Windows gaps vs README claims, risks, and open questions.

### Not done (by design for Phase 0)
- No Aries source code written yet.
- Did not run `deskdive bench --gui` or live Session 1 `--ignored` tests (would move real mouse / draw on desktop).
- Did not run DeskDive integration test binaries (avoids another ~16 min per fat-LTO compile; unit lib suite + live CLI probes covered core status).
- Did not install any missing packages (nothing was missing).

### How each item was verified
- Toolchain: `git --version`, `rustc --version`, `cargo --version`, `rustup component list --installed`, `vswhere.exe`, registry `KitsRoot10`.
- DeskDive build: `cargo build --release --manifest-path reference\DeskDive\Cargo.toml` (exit 0).
- DeskDive tests: `cargo test --release --manifest-path reference\DeskDive\Cargo.toml --lib` (`539 passed; 1 failed; 5 ignored`).
- Benchmarks: 10x `deskdive --version` (p50 `83.69 ms`), `deskdive doctor --json` (`2,921.83 ms`, `6/6 ok`), `deskdive self-check --json` (`1,332.3 ms`, `4/4 true`, `capture_excluded: true`), `deskdive bench --output <scratch> --json` (20 captures p50 `53.78 ms` / p95 `68.33 ms`, `verify_os` p50 `0.042 ms`).

### Next step
Answer open questions in [PLAN.md](PLAN.md) §5 (optional), then start a new conversation for Phase 1 (`Do prompts/phase-1.md`).
