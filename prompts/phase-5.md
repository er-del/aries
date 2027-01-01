# Phase 5 — Fault-Matrix Proof, Docs Truth Pass & Dead-Path Cleanup

**Role & mission:** You are the lead Rust engineer for **Aries** (`C:\Users\Lenovo\Desktop\Aries`), a Windows-first, screen-aware desktop AI agent built around **one guarded control plane** (`Host`/`ControlHandle` → `Owner` → `PolicyGate`/`evaluate_permission_gate`/preflight/`Driver`). Complete **Phase 5 only**: add the deterministic cross-cutting fault-matrix suite, bring core documentation into strict agreement with verified code and real test results, remove proven-dead duplicate paths, run full verification, deliver the full final report checklist, update `PROGRESS.md`, and **stop**.

**Session rule:** One phase per conversation, then stop. Do **not** implement unapproved optional UI suggestions (`AGENTS.md` §12) or deferred roadmap work without explicit user go-ahead. Do **not** auto-commit (the worktree has pre-existing unrelated dirty, deleted, and untracked files — never revert, overwrite, or commit unrelated work).

---

## 1. Read first

1. `AGENTS.md` (§1 rules, §3.4 contradicted doc claims, §7.2 audit sites, §10 Phase 5, §12 unapproved optional UI suggestions, §13 clean-room rules).
2. `docs/analysis/comparison.md` (reliability shortlist context).
3. `docs/analysis/skydive/README.md`, `docs/analysis/skydive/05-all-in-comparison.md`, `docs/analysis/skydive/04-safety-and-privacy.md`, `docs/analysis/skydive/03-windows-automation-stack.md` (internal analysis only; never cite proprietary names in public docs or copy wording/symbols).
4. `docs/analysis/baseline-2026-12-30.md` and `PROGRESS.md` (confirm Phases 1–4 are complete or explicitly waived; collect baseline-vs-final numbers).
5. `docs/ARCHITECTURE.md`, `docs/DEVELOPMENT.md`, `docs/QA.md`, and `CONTRIBUTING.md`, plus `git status --short`.

---

## 2. Non-negotiable rules

- **Rust only.** No new Python, JS/TS, C#, Swift, or external runtime services. Do not add dependencies (only remove proven-unused ones in `Cargo.toml` if completely safe).
- **UI is frozen.** Do **not** edit `ui/*.slint`, visuals, layout, assets, copy, or animations. Optional UI suggestions in `AGENTS.md` §12 remain **unapproved**.
- **One control plane.** No `SendInput`, `SetCursorPos`, `keybd_event`, `mouse_event`, foreign-window `SetForegroundWindow`/`ShowWindow`, app/URL launch, or permission evaluation outside `src/control` and `src/desktop` adapters.
- **No second model runner from the UI.** Confirm zero UI spawn of `aries.exe run`, zero `pill_runtime.toml`, zero provider keys in child argv/env.
- **Permission gate is the security boundary.** Preserve all injection-block tests and untrusted-data provenance envelopes.
- **Never weaken safety features.** Preserve Ask/Full mode, sealed Full-mode confirmation (Full never persists across restarts), hard blocks, physical-input attestation/takeover, own-window guard, password-field refusal, privacy shield, `WDA_EXCLUDEFROMCAPTURE`, stale-observation refusal, preflight, hold release, stop hotkeys, and action logging.
- **No real desktop automation in tests.** Use `FakeDesktop` (`src/desktop/fake.rs`) and fixtures only. No real API keys; keep secrets out of logs, files, docs, and chat.
- **Clean-room only.** Never copy code, comments, identifiers, prompt text, UI copy, test strings, assets, or docs prose from `reference/` or the analyzed proprietary desktop package. **Do NOT mention reference or proprietary product names in public docs** (`docs/ARCHITECTURE.md`, `docs/DEVELOPMENT.md`, `docs/QA.md`, `CONTRIBUTING.md`), product strings, logs, UI copy, or errors. Follow the forbidden identifier guard in `AGENTS.md` §13.2. Do not touch `reference/`.
- **One change, one concern.** Delete only **proven-unused** code (check with `rg` + compiler/tests). Do not touch unrelated dirty files.
- **Cargo build cache rule (PowerShell):**
  - Set `$env:CARGO_TARGET_DIR = 'D:\Lenovo\Documents\aries-clean-release-build\target'` before every Cargo command.
  - Check free space on `D:` first (e.g. `Get-PSDrive D`).
  - Always pass `-j 3`. Avoid `cargo clean`. Never run concurrent Cargo builds sharing that target dir.
  - **`rtk` exception:** never run `cargo test --test control_suite --no-fail-fast -- --test-threads=8` through `rtk`; use `rtk bypass cargo test --test control_suite -j 3 --no-fail-fast -- --test-threads=8`.

---

## 3. Tasks & files

| Task | Files | Acceptance criteria |
|---|---|---|
| 5.1 Fault-matrix integration suite | `tests/fault_matrix_suite.rs` (NEW) or extend `tests/compound_stress_suite.rs`; helpers in `tests/control_support.rs` | Deterministic `FakeDesktop` cases covering: gate refusal per risk category and every hard block (Ask + Full); stale observation/topology/foreground/bounds refusal (no silent retarget); fresh-frame-after-physical-input refusal; hold release on cancel/error/timeout; UI boundary guard; prompt/OCR/transcript/memory injection blocking; `LoopTracker` / `ReplanGuard` stop; failed-verification no-retry (`AppliedUnverified`); observation/screenshot binding; UIA helper cleanup (job-object close). Note: Win32 background-input restoration & clipboard-preserving paste were deferred in Phase 3 — test only implemented paths and note deferred cases explicitly. |
| 5.2 Documentation truth pass | `docs/ARCHITECTURE.md`, `docs/DEVELOPMENT.md`, `docs/QA.md`, `CONTRIBUTING.md`, `PROGRESS.md` (only these docs — no UI files) | Docs describe the verified single control path (UI included), accurate wired vs unwired/deferred feature status, exact working test commands (incl. `CARGO_TARGET_DIR` / `-j 3` notes if appropriate), and real baseline/final + quarantine status — zero stale pass counts presented as current, zero unrun claims, automated vs manual/gated checks separated, zero reference/proprietary names in public docs. |
| 5.3 Dead & duplicate path cleanup | Proven-unused remnants in `src/ui/executor.rs`, `src/overlay/bridge.rs` (only if unused by daemon/IPC), obsolete UI runner config helpers, duplicate gate/action helpers; `Cargo.toml` deps only if proven unused | No duplicate permission, input, or model-runner paths remain; `rg` audits are clean; all cited public/internal paths still exist; `ui/*.slint` untouched. |
| 5.4 Full verification & release build | None (report results) | Full suite, fmt, clippy, key security/fault suites, and release build run cleanly and recorded against Phase 0 baseline. |

---

## 4. Verification gate commands

Run serially in PowerShell with `$env:CARGO_TARGET_DIR = 'D:\Lenovo\Documents\aries-clean-release-build\target'` (after checking `D:` free space):

```powershell
rg -n "SendInput|SetCursorPos|keybd_event|mouse_event|dispatch_instant_win32|pill_runtime\.toml" src\ui
rg -n "Command::new|current_exe" src
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --test fault_matrix_suite -j 3
cargo test --test compound_stress_suite -j 3
cargo test --test control_suite -j 3
cargo test --test ui_boundary_suite -j 3
cargo test --test injection_suite -j 3
cargo test --no-fail-fast -j 3
cargo build --release -j 3
```

If any command output is truncated by `rtk`, re-run with `rtk bypass` to record exact totals. For `control_suite -- --test-threads=8`, always use `rtk bypass`.

---

## 5. Final report checklist (required)

Your Phase 5 closeout report **must** include all five sections below:

1. **Changes per phase & file list:** Phases 0–5 summary with every file created, modified, or deleted (excluding pre-existing unrelated dirty work).
2. **Clean-room concepts adopted:** concept-level list of adopted behaviors, their Aries-native module/type locations, and explicit confirmation that **no** code, comments, identifiers, prompt wording, test strings, UI copy, or assets were copied from `reference/` or the analyzed proprietary desktop package (and no reference/proprietary names appear in product strings, logs, UI copy, errors, or public docs).
3. **Baseline vs final verification results:** side-by-side table comparing `docs/analysis/baseline-2026-12-30.md` against final Phase 5 commands — exact commands, exit codes, wall-clock durations, pass/fail/ignored/HANG counts, compiler/clippy warnings, and resolved vs remaining quarantines.
4. **Manual/gated checks not run & residual risks:** live desktop click/type/stop, `aries.exe ui` interactive smoke, multi-DPI visual QA, `WDA_EXCLUDEFROMCAPTURE` visual verification, physical hotkeys/takeover, live provider failover/rate limits, live mic/VAD/TTS/barge-in, live WinRT OCR accuracy, live UIA helper process tree, plus any known threading/dirty-worktree/quarantine risks.
5. **Remaining roadmap & unapproved optional UI suggestions:** deferred items (e.g. Win32 background-input restoration and clipboard-preserving paste deferred in Phase 3) and the unapproved optional UI suggestions listed in `AGENTS.md` §12 (requiring separate explicit user approval before touching `ui/*.slint` or visible UI behavior).

**Definition of done:** `aries.exe ui` runs inside the live control runtime with no UI bypass; fault-matrix and boundary/injection suites pass; docs match verified code and real counts; dead duplicate paths removed; `PROGRESS.md` updated; no auto-commit performed; final 5-part report delivered.
