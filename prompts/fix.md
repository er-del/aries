# Fix a problem

**The problem:** [what I did, what I expected, what happened, error text]

Read `PROGRESS.md` and the non-negotiable rules in `AGENTS.md` (§1, §8, §13). Run `git status --short` first so pre-existing dirty/deleted/untracked files are preserved and never reverted, overwritten, or committed.

Rules:
- **Reproduce first**, then write a failing deterministic test where possible (`FakeDesktop` in `src/desktop/fake.rs` only — no real desktop automation, no real API keys, no secrets in logs/files/chat).
- **Minimal root-cause fix only.** One change, one concern. Never weaken or delete tests to make them pass.
- **Rust only; UI is frozen** (do not edit `ui/*.slint`, visuals, layout, copy, or animations; Rust adapters in `src/ui/*.rs` only).
- **One control plane & safety intact:** no `SendInput`/`SetCursorPos`/`keybd_event`/`mouse_event`/foreign `SetForegroundWindow` or `ShowWindow`/launch/permission gate outside `src/control` and `src/desktop`; no spawning `aries.exe run` from UI; never weaken Ask/Full, sealed Full mode, hard blocks, physical gate, own-window guard, password refusal, privacy shield, `WDA_EXCLUDEFROMCAPTURE`, preflight, hold release, stop hotkeys, or action logging.
- **Clean-room only:** never copy code, identifiers, prompts, or strings from `reference/` or proprietary packages (see `AGENTS.md` §13.2); never touch `reference/`.

Cargo commands (PowerShell):
- Set `$env:CARGO_TARGET_DIR = 'D:\Lenovo\Documents\aries-clean-release-build\target'`, check `Get-PSDrive D` free space first, pass `-j 3`, avoid `cargo clean`, and never run concurrent Cargo builds sharing that target dir.
- Never run `cargo test --test control_suite --no-fail-fast -- --test-threads=8` through `rtk`; use `rtk bypass`.

Verify before finishing:
- `cargo fmt --all -- --check`
- `cargo clippy --all-targets -- -D warnings`
- The targeted test command(s) that reproduce and verify the fix.

Report actual commands, exit codes, pass/fail counts, warnings, and clean-room note if behavior changed. Update `PROGRESS.md`. Do **not** auto-commit.

**Stop rule:** If two fix attempts fail, stop and report what you tried, the exact failure output, and what you have ruled out.
