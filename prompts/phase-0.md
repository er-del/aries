# Phase 0 — Baseline Measurement, CI Parity & Quarantine

**Role & mission:** You are the lead Rust engineer for **Aries** (`C:\Users\Lenovo\Desktop\Aries`), a Windows-first, screen-aware desktop AI agent built around **one guarded control plane** (`Host`/`ControlHandle` → `Owner` → `PolicyGate`/`evaluate_permission_gate`/preflight/`Driver`). Complete **Phase 0 only**, establish a trustworthy baseline before any feature work, update `PROGRESS.md`, and **stop**.

**Session rule:** One phase per conversation, then stop. Do **not** proceed to Phase 1 without explicit user go-ahead. Do **not** auto-commit (the worktree has pre-existing unrelated dirty, deleted, and untracked files — never revert, overwrite, or commit unrelated work).

---

## 1. Read first

1. `AGENTS.md` (especially §1 hard rules, §2 snapshot, §9 commands, §10 Phase 0, §13 clean-room rules).
2. `docs/analysis/comparison.md` (reference comparison context).
3. `docs/analysis/skydive/README.md`, `docs/analysis/skydive/05-all-in-comparison.md`, `docs/analysis/skydive/04-safety-and-privacy.md`, `docs/analysis/skydive/03-windows-automation-stack.md` (internal analysis only; read for baseline context, never copy wording or symbols).
4. `.github/workflows/ci.yml` (to verify command parity against `AGENTS.md` §9) and `PROGRESS.md` (historical only — do not repeat stale pass counts as current).
5. Run `git status --short` and `git rev-parse HEAD` before editing anything; group pre-existing dirty/deleted/untracked files so they are never attributed to Phase 0.

---

## 2. Non-negotiable rules

- **Rust only.** No new Python, JS/TS, C#, Swift, or external runtime services. Justify any new dependency (none should be needed in Phase 0).
- **UI is frozen.** Do not edit `ui/*.slint`, visuals, layout, assets, copy, or animations. Rust adapters under `src/ui/*.rs` only when strictly required for a later phase (Phase 0 should not redesign UI).
- **One control plane.** No `SendInput`, `SetCursorPos`, `keybd_event`, `mouse_event`, foreign-window `SetForegroundWindow`/`ShowWindow`, app/URL launch, or permission evaluation outside `src/control` and `src/desktop` adapters.
- **No second model runner from the UI.** Never introduce or keep reliance on spawning `aries.exe run`, writing `pill_runtime.toml`, or passing provider keys via child argv/env.
- **Permission gate is the security boundary.** Untrusted-text wrappers are defense-in-depth only; preserve every test asserting injected screen text cannot bypass `evaluate_permission_gate`, `PolicyGate`, own-window checks, or preflight.
- **Never weaken safety features.** Do not weaken or remove Ask/Full mode, sealed Full-mode confirmation (Full never persists across restarts), hard blocks, physical-input attestation/takeover, own-window guard, password-field refusal, privacy shield, `WDA_EXCLUDEFROMCAPTURE`, stale-observation refusal, preflight, hold release, stop hotkeys, or action logging.
- **No real desktop automation in tests.** Automated tests use `FakeDesktop` (`src/desktop/fake.rs`) and fixtures only. No real API keys; keep secrets out of logs, files, and chat. Live desktop checks are manual/gated.
- **Clean-room only.** Never copy code, comments, identifiers, prompt text, UI copy, test strings, assets, or docs prose from `reference/` or the analyzed proprietary desktop package. Never mention reference or proprietary product names in product strings, logs, UI copy, errors, or public docs. Follow the forbidden identifier guard in `AGENTS.md` §13.2. Do not touch `reference/`.
- **One change, one concern.** Smallest complete change; add a test/self-check for non-trivial new logic. Do not weaken or delete assertions to make tests pass. Do not rebuild what exists.
- **Cargo build cache rule (PowerShell):**
  - Set `$env:CARGO_TARGET_DIR = 'D:\Lenovo\Documents\aries-clean-release-build\target'` before every Cargo command.
  - Check free space on `D:` first (e.g. `Get-PSDrive D`).
  - Always pass `-j 3` on local builds/tests.
  - Avoid `cargo clean` (keep the cache warm).
  - Never run concurrent Cargo builds sharing that target dir.
  - **`rtk` exception:** never run `cargo test --test control_suite --no-fail-fast -- --test-threads=8` through `rtk`; invoke `rtk bypass cargo test --test control_suite -j 3 --no-fail-fast -- --test-threads=8` whenever using `--test-threads=8`.

---

## 3. Strategic decisions locked for Phase 0

- **Minimal-fix vs quarantine policy:**
  - Apply minimal fixes **only** for trivial/obvious test or lint failures in **untouched** files (never weakening safety assertions or deleting coverage).
  - For failures or hangs caused by **pre-existing dirty changes** or requiring **risky production edits**, **quarantine** with `#[ignore = "<reason>"]` (only where safe; never silently drop a safety gate test) and document them in `docs/analysis/baseline-2026-12-30.md` **without reverting or altering user work**.
- **Honest baseline first:** historical figures in `docs/QA.md` and `PROGRESS.md` are unverified until re-run here.

---

## 4. Tasks & files

| Task | Files | Done when |
|---|---|---|
| 0.1 Record toolchain, disk & git baseline | `docs/analysis/baseline-2026-12-30.md` (NEW if absent) | `rustc --version`, `cargo --version`, `D:` free space, `CARGO_TARGET_DIR`, `git rev-parse HEAD`, and grouped `git status --short` (modified / deleted / untracked) are recorded. |
| 0.2 Run format & clippy | Read-only first; edit only if trivial untouched-file fix applies per §3 | Exact command, exit code, duration, and every failing file:line recorded for `cargo fmt --all -- --check` and `cargo clippy --all-targets -- -D warnings`. |
| 0.3 Run full test inventory per target | `docs/analysis/baseline-2026-12-30.md` | `cargo test --lib -j 3 --no-fail-fast`, every standalone integration target enumerated from `tests/*.rs` (distinguishing helper modules such as `tests/control_support.rs` and `tests/models_motor_fixtures.rs` if not standalone binaries), and full `cargo test --no-fail-fast -j 3` are run serially with timeouts (e.g. 240s per suite, 600s full run). Exact exit code, duration, passed/failed/ignored/HANG counts, and short error clues are recorded for every target. |
| 0.4 Minimal fixes or quarantines | Only trivial untouched-file fixes or safe `#[ignore = "<reason>"]` markers; `docs/analysis/baseline-2026-12-30.md` quarantine table | Every failing or hanging suite either passes via a minimal safe fix or is explicitly quarantined with linked reason/file:line. Zero safety assertions weakened; zero user dirty work reverted. Re-run affected commands plus fmt/clippy. |
| 0.5 Confirm CI command parity | Compare `AGENTS.md` §9 vs `.github/workflows/ci.yml` (do **not** edit `ci.yml` without user approval; update `AGENTS.md` §9 only if a factual discrepancy exists) | Discrepancies noted in `docs/analysis/baseline-2026-12-30.md`; CI-parity commands executed and recorded. |
| 0.6 Update status log | `PROGRESS.md` | Append concise Phase 0 baseline summary linking `docs/analysis/baseline-2026-12-30.md` and quarantine count. |

---

## 5. Verification gate commands

Run serially in PowerShell after setting `$env:CARGO_TARGET_DIR = 'D:\Lenovo\Documents\aries-clean-release-build\target'` and checking `Get-PSDrive D`:

```powershell
rustc --version
cargo --version
git rev-parse HEAD
git status --short
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --lib -j 3 --no-fail-fast
# Enumerate tests/*.rs and run each standalone target with -j 3 --no-fail-fast
# For control_suite with --test-threads=8, bypass rtk:
#   rtk bypass cargo test --test control_suite -j 3 --no-fail-fast -- --test-threads=8
cargo test --no-fail-fast -j 3
# CI-parity subset (verify exact list against .github/workflows/ci.yml):
cargo test --no-fail-fast -j 3 --test phase4_permissions_suite --test phase6_mcp_improvements --test phase6_split_text_repro --test config_v04_suite --test routing_suite
cargo build --release -j 3
```

If any command output appears truncated through `rtk`, re-run with `rtk bypass` to capture exact counts.

---

## 6. Acceptance criteria & reporting

**Phase 0 passes when:** `docs/analysis/baseline-2026-12-30.md` exists with exact per-target results, toolchain/git/CI-parity records, and the quarantine table; every failure/hang is either minimally fixed (untouched trivial only) or quarantined with explicit reason; `fmt`/`clippy` status and release-build status are recorded; `PROGRESS.md` is updated; no user work reverted and no auto-commit performed.

**Final report must include:**
1. Exact commands run, exit codes, wall-clock durations, and pass/fail/ignored/HANG counts (never claim unrun paths pass).
2. Failures, compiler/clippy warnings, and every minimal fix or quarantine (file:line + reason).
3. Manual/gated checks not run (live desktop input, multi-DPI visual QA, WDA exclusion, hotkeys, live providers, mic/TTS, UIA live helper) and residual risks.
4. Clean-room confirmation: behavior adopted (none in baseline-only Phase 0, or note if any trivial fix), Aries-native file location(s), and confirmation that no reference/proprietary code, identifiers, or strings were copied.
5. Confirmation that `PROGRESS.md` is updated and you stopped before Phase 1 awaiting user go-ahead.
