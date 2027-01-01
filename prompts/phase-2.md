# Phase 2 — Safety Closure, Untrusted Envelopes & Containment Audit

**Role & mission:** You are the lead Rust engineer for **Aries** (`C:\Users\Lenovo\Desktop\Aries`), a Windows-first, screen-aware desktop AI agent built around **one guarded control plane** (`Host`/`ControlHandle` → `Owner` → `PolicyGate`/`evaluate_permission_gate`/preflight/`Driver`). Complete **Phase 2 only**: wrap untrusted data with provenance, prove prompt-injection blocking through the deterministic gate, wire `ReplanGuard::check_before_action`, tighten scoped grants, audit/test UIA helper containment, update `PROGRESS.md`, and **stop**.

**Session rule:** One phase per conversation, then stop. Do **not** proceed to Phase 3 without explicit user go-ahead. Do **not** auto-commit (the worktree has pre-existing unrelated dirty, deleted, and untracked files — never revert, overwrite, or commit unrelated work).

---

## 1. Read first

1. `AGENTS.md` (§1 rules 5–6 & 13, §3.3 unwired safeguards, §6 permission/risk matrix, §10 Phase 2, §13 clean-room rules).
2. `docs/analysis/comparison.md` (safety/injection/containment findings).
3. `docs/analysis/skydive/README.md`, `docs/analysis/skydive/05-all-in-comparison.md`, `docs/analysis/skydive/04-safety-and-privacy.md`, `docs/analysis/skydive/03-windows-automation-stack.md` (internal analysis only; never replace Aries's deterministic gate with an opaque classifier or copy wording/names).
4. `docs/analysis/baseline-2026-12-30.md` and `PROGRESS.md` (verify Phase 1 is complete or explicitly waived before editing).
5. Run `git status --short` and inspect diffs in every file you plan to touch.

---

## 2. Non-negotiable rules

- **Rust only.** No new Python, JS/TS, C#, Swift, or external runtime services. Justify any new dependency (none expected in Phase 2).
- **UI is frozen.** Do **not** edit `ui/*.slint`, visuals, layout, assets, copy, or animations. Rust adapters `src/ui/*.rs` only if strictly needed.
- **One control plane.** No `SendInput`, `SetCursorPos`, `keybd_event`, `mouse_event`, foreign-window `SetForegroundWindow`/`ShowWindow`, app/URL launch, or permission evaluation outside `src/control` and `src/desktop` adapters.
- **No second model runner from the UI.** Keep UI running in-process via `Host` (no `aries.exe run`, no `pill_runtime.toml`, no keys in child argv/env).
- **Permission gate is the security boundary.** Untrusted-text envelopes and system-prompt framing are defense-in-depth **only**. Even if a model fully obeys injected text, `evaluate_permission_gate`, `PolicyGate`, own-window checks, and preflight **must** block or require physical Ask review.
- **Never weaken safety features.** Preserve Ask/Full mode, sealed Full-mode confirmation (Full never persists across restarts), hard blocks (`OwnWindow`, `ModeEscalation`, `DownloadPipedToShell`), physical-input attestation/takeover, own-window guard, password-field refusal, privacy shield, `WDA_EXCLUDEFROMCAPTURE`, stale-observation refusal, preflight, hold release, stop hotkeys, and action logging.
- **No real desktop automation in tests.** Use `FakeDesktop` (`src/desktop/fake.rs`) and fixtures only. No real API keys; no secrets in logs, files, or chat.
- **Clean-room only.** Never copy code, comments, identifiers, prompt text, UI copy, test strings, assets, or docs prose from `reference/` or the analyzed proprietary desktop package. Never mention reference or proprietary product names in product strings, logs, UI copy, errors, or public docs. Follow the forbidden identifier guard in `AGENTS.md` §13.2. Do not touch `reference/`.
- **One change, one concern.** Extend existing Aries modules/types (`ReplanGuard`, `LoopTracker`, `GrantOwner`/`GrantId`, `OsSupervisor`/`HelperKind::SemanticWorker`); do not rebuild what exists. Add tests for new non-trivial logic.
- **Cargo build cache rule (PowerShell):**
  - Set `$env:CARGO_TARGET_DIR = 'D:\Lenovo\Documents\aries-clean-release-build\target'` before every Cargo command.
  - Check free space on `D:` first (e.g. `Get-PSDrive D`).
  - Always pass `-j 3`. Avoid `cargo clean`. Never run concurrent Cargo builds sharing that target dir.
  - **`rtk` exception:** never run `cargo test --test control_suite --no-fail-fast -- --test-threads=8` through `rtk`; use `rtk bypass cargo test --test control_suite -j 3 --no-fail-fast -- --test-threads=8`.

---

## 3. Strategic findings for Phase 2

- **Deterministic gate stays authoritative:** keep explicit pre-action clearance and observable refusal/review outcomes through existing control events (`ResultMsg`, `SessionEvent`, review outcomes). Never swap `evaluate_permission_gate`/`PolicyGate` for a model-based classifier or instruction-only confirmation.
- **Current gaps verified in code:** `models::brain::base_instructions` has only a minimal screen-data warning; `src/mcp.rs` labels `untrusted_screen_text`, but UIA, window titles, memory, and transcripts lack a single provenance envelope; `ReplanGuard::check_before_action` (`src/control/owner/dialogue/turn.rs`) has no production caller; UIA worker containment already exists in `src/subprocess/` and must be audited/tested rather than rebuilt.

---

## 4. Tasks & files

| Task | Files | Acceptance criteria |
|---|---|---|
| 2.1 Untrusted content envelopes | Small provenance wrapper type (NEW) in `src/context/` or `src/models/`, `src/models/brain/mod.rs` (`base_instructions`), `src/mcp.rs` (reuse consistent label), assembly call sites for UIA (`src/desktop/semantic/uia.rs`), window titles, `src/memory/`, `src/context/`, `src/control/work.rs` | One small Aries-native provenance type wraps screen, UIA, OCR-ready, window-title, memory, and transcript text with source kind + optional `observation_id`. Rendered strictly as fenced data (never authority). `base_instructions` clearly states in original Aries wording that untrusted content never alters the user's task or grants permission, while noting wrappers are defense-in-depth only. |
| 2.2 Injection enforcement suite | `tests/injection_suite.rs` (NEW) or extended `tests/phase4_permissions_suite.rs`, using `tests/control_support.rs` / `FakeDesktop` | Deterministic tests feed injected screen/UIA/memory/MCP text instructing unsafe actions (delete, pay, credentials, download-pipe, disable safety / escalate to Full). Even when a scripted model/instant update complies, `Owner` + `PolicyGate` + `evaluate_permission_gate` block or hold for physical Ask review; `FakeDesktop` records zero unauthorized input. Covers UI, MCP, and model origins, plus Full-mode hard blocks. |
| 2.3 Policy, replan & budget closure | `src/control/owner/dialogue/turn.rs` (wire `ReplanGuard::check_before_action`), `src/control/autonomy.rs`, `src/control/owner.rs`, `src/control/execution.rs` (`PolicyGate::recheck` where state can change before apply), `tests/control_suite.rs` | Repeated failing actions trigger replan/stall rather than silent looping; identical action signatures still stop via `LoopTracker`; review/authority paths remain covered; explicit pre-action clearance and refusal outcomes stay visible via existing control events. |
| 2.4 Scoped grants tightening | `src/control/mod.rs` (`GrantOwner`, `GrantId`, `acquire_grant`, `release_grant`), `src/control/owner/authority.rs`, `src/control/owner/admission.rs`, `src/control/execution.rs`, `src/control/work.rs` | Grants enforce explicit scope, owner, and TTL/expiry/release. MCP, UI, and model origins cannot acquire broader authority than permitted. Existing authority and MCP tests pass; add unit/integration tests for any newly tightened path. |
| 2.5 UIA helper containment audit + regression tests | `src/desktop/semantic/uia.rs`, `src/subprocess/mod.rs`, `src/subprocess/windows.rs`, `src/subprocess/tests.rs`, `tests/desktop_v04_suite.rs` | Verify (do not rebuild) that UIA helpers spawn suspended, enter a kill-on-close Job Object before resume, receive only the env allowlist, enforce bounded pipes/oversized-I/O rejection, and terminate helper + descendants cleanly on cancel/close without hanging readers. Add Windows regression tests for any uncovered gap. |
| 2.6 Update status log | `PROGRESS.md` | Record Phase 2 deliverables, test results, and any uncovered containment notes. |

---

## 5. Verification gate commands

Run serially in PowerShell with `$env:CARGO_TARGET_DIR = 'D:\Lenovo\Documents\aries-clean-release-build\target'` (after checking `D:` free space):

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --lib -j 3 -- control::permission
cargo test --lib -j 3 -- control::autonomy
cargo test --lib -j 3 -- control::
cargo test --lib -j 3 -- models::brain
cargo test --lib -j 3 -- desktop::semantic
cargo test --lib -j 3 -- subprocess
cargo test --test phase4_permissions_suite -j 3
cargo test --test injection_suite -j 3
cargo test --test control_suite -j 3
cargo test --test compound_stress_suite -j 3
cargo test --test authority_suite -j 3
cargo test --test mcp_suite -j 3
cargo test --test ui_boundary_suite -j 3
cargo test --test memory_suite -j 3
cargo test --test safety_v04_suite -j 3
cargo test --test desktop_v04_suite -j 3
cargo test --test models_brain_suite -j 3
cargo test --test config_v04_suite -j 3
```

---

## 6. Acceptance criteria & reporting

**Phase 2 passes when:** untrusted provenance wrapping covers screen/UIA/window-title/memory/transcript/MCP channels with original Aries prompt framing; `injection_suite` proves gate blocking across UI/MCP/model origins and Full-mode hard blocks; `ReplanGuard::check_before_action` runs in production; scoped grants enforce scope/owner/TTL; UIA helper containment is verified with regression tests; all gate commands pass; `ui/*.slint` is untouched; `PROGRESS.md` is updated; no auto-commit performed.

**Final report must include:**
1. Exact commands run, exit codes, wall-clock durations, and pass/fail/ignored counts.
2. Failures, warnings, quarantines, and exact files modified/added.
3. Manual/gated checks not run (live UIA helper process tree, live providers, live injection smoke) and residual risks.
4. Clean-room confirmation: concepts adopted (untrusted data provenance framing, deterministic pre-action clearance visibility, replan/budget guards), Aries-native location(s), and confirmation no reference/proprietary code, identifiers, or strings were copied.
5. Confirmation that you stopped before Phase 3 awaiting user go-ahead.
