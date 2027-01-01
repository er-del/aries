# Phase 3 — Perception, Grounding, Coordinates & Verification

**Role & mission:** You are the lead Rust engineer for **Aries** (`C:\Users\Lenovo\Desktop\Aries`), a Windows-first, screen-aware desktop AI agent built around **one guarded control plane** (`Host`/`ControlHandle` → `Owner` → `PolicyGate`/`evaluate_permission_gate`/preflight/`Driver`). Complete **Phase 3 only**: wire `ElementCache`, add offline WinRT OCR behind a Rust trait, gate existing `background_set_value`/UIA invoke behind control, lock down coordinate-chain and staleness invariants with tests, wire click-accuracy telemetry and `verify_by_event`, update `PROGRESS.md`, and **stop**.

**Session rule:** One phase per conversation, then stop. Do **not** proceed to Phase 4 without explicit user go-ahead. Do **not** auto-commit (the worktree has pre-existing unrelated dirty, deleted, and untracked files — never revert, overwrite, or commit unrelated work).

---

## 1. Read first

1. `AGENTS.md` (§3.3 unwired safeguards, §5.3–5.5 vision/coordinates/input, §10 Phase 3, §13 clean-room rules).
2. `docs/analysis/comparison.md` (grounding, OCR, telemetry, coordinate findings).
3. `docs/analysis/skydive/README.md`, `docs/analysis/skydive/05-all-in-comparison.md`, `docs/analysis/skydive/04-safety-and-privacy.md`, `docs/analysis/skydive/03-windows-automation-stack.md` (internal analysis only; adopt invariants cleanly, never copy code/names/strings).
4. `docs/analysis/baseline-2026-12-30.md` and `PROGRESS.md` (confirm Phase 2 is complete or explicitly waived).
5. `Cargo.toml` (note existing `windows = "0.62.2"` dependency and current features), plus `git status --short` and diffs in files you will edit.

---

## 2. Non-negotiable rules

- **Rust only.** No new Python, JS/TS, C#, Swift, or external runtime services. **No new OCR crate** (use existing `windows = "0.62.2"` — see §3).
- **UI is frozen.** Do **not** edit `ui/*.slint`, visuals, layout, assets, copy, or animations. Rust adapters `src/ui/*.rs` only if strictly needed.
- **One control plane.** No `SendInput`, `SetCursorPos`, `keybd_event`, `mouse_event`, foreign-window `SetForegroundWindow`/`ShowWindow`, app/URL launch, or permission evaluation outside `src/control` and `src/desktop` adapters.
- **No second model runner from the UI.** Keep UI running in-process via `Host`.
- **Permission gate is the security boundary.** OCR text and UIA element names are untrusted data wrapped via Phase 2 envelopes; preserve/add injection-block tests ensuring OCR/UIA text never grants authority or bypasses `evaluate_permission_gate`/`PolicyGate`/preflight.
- **Never weaken safety features.** Preserve Ask/Full mode, sealed Full-mode confirmation (Full never persists across restarts), hard blocks, physical-input attestation/takeover, own-window guard, password-field refusal, privacy shield, `WDA_EXCLUDEFROMCAPTURE`, stale-observation refusal, preflight, hold release, stop hotkeys, and action logging.
- **No real desktop automation in tests.** Use `FakeDesktop` (`src/desktop/fake.rs`), deterministic fake OCR, and fixtures only. No real API keys; no network or model downloads for OCR; no secrets in logs/files/chat.
- **Clean-room only.** Never copy code, comments, identifiers, prompt text, UI copy, test strings, assets, or docs prose from `reference/` or the analyzed proprietary desktop package. Never mention reference or proprietary product names in product strings, logs, UI copy, errors, or public docs. Follow the forbidden identifier guard in `AGENTS.md` §13.2. Do not touch `reference/`.
- **One change, one concern.** Extend existing modules (`ElementCache`, `WarmUiaClient`, `background_set_value`, `verify_by_event`, `models::motor::telemetry`). Add tests for new non-trivial logic.
- **Cargo build cache rule (PowerShell):**
  - Set `$env:CARGO_TARGET_DIR = 'D:\Lenovo\Documents\aries-clean-release-build\target'` before every Cargo command.
  - Check free space on `D:` first (e.g. `Get-PSDrive D`).
  - Always pass `-j 3`. Avoid `cargo clean`. Never run concurrent Cargo builds sharing that target dir.
  - **`rtk` exception:** never run `cargo test --test control_suite --no-fail-fast -- --test-threads=8` through `rtk`; use `rtk bypass cargo test --test control_suite -j 3 --no-fail-fast -- --test-threads=8`.

---

## 3. Locked scope decisions for Phase 3

- **Task 3.2 OCR decision (locked):** Enable WinRT **`Windows.Media.Ocr`** via the existing **`windows = "0.62.2"`** crate in `Cargo.toml` (adding only the required WinRT feature flags — verify exact feature names in `windows` 0.62.2, e.g., `Media_Ocr`, `Graphics_Imaging`, `Storage_Streams`, `Foundation` as needed, plus clean non-Windows stub). Put it behind a small Aries-native Rust `Ocr` trait + deterministic fake OCR implementation. **No network, no model download, no new crate.**
- **Conditional scope decision (locked):**
  - **In scope:** wire the existing `background_set_value` (`src/desktop/driver.rs`, `src/desktop/win32.rs`) and UIA invoke path behind the control permission gate/preflight, and enforce/test the **fresh-frame-after-physical-input** and **no-silent-retarget** invariants (including serialized semantic access so overlapping native UIA work is refused cleanly).
  - **Explicitly deferred (do NOT implement in Phase 3):** new Win32 background-input injection (with temporary foreground swap/restoration) and clipboard-preserving paste implementations. Record them as deferred roadmap items in `PROGRESS.md`.

---

## 4. Tasks & files

| Task | Files | Acceptance criteria |
|---|---|---|
| 3.1 Wire `ElementCache` & semantic bindings | `src/desktop/semantic/cache.rs`, `src/desktop/semantic.rs`, `src/desktop/semantic/uia.rs`, `src/control/work.rs` | Cache keys include observation, surface, topology, and layout revisions; serialize native UIA operations cleanly; foreground/window/revision change invalidates entries; stale entries return `StaleTarget`/`StaleContext` refusal. Production `Target::Query`/`Node` path uses cache (or explicitly bypasses with documented reason). Tests cover hit, invalidation, and stale refusal. |
| 3.2 Offline WinRT OCR + label lookup | `src/desktop/semantic/ocr.rs` (NEW), `src/desktop/semantic.rs`, `src/desktop/geometry.rs` / `src/desktop/viewport.rs` (only if needed), `Cargo.toml` (WinRT features on existing `windows = "0.62.2"` only) | Aries-native `Ocr` trait runs on capture ROI/crop via `Windows.Media.Ocr` (with non-Windows stub + deterministic fake OCR). Line bounds map through viewport/crop/preflight accurately. Extracted text uses Phase 2 untrusted provenance envelopes. `Target::Query` resolves OCR labels bound to a fresh observation. Empty/error results handled cleanly; zero network calls; injection test proves OCR text cannot bypass gate. |
| 3.3 Gate existing `background_set_value` & UIA invoke | `src/desktop/driver.rs`, `src/desktop/win32.rs`, `src/control/work.rs`, `src/control/execution.rs` | Existing `background_set_value` and UIA invoke reachable **only** via control actions after `PolicyGate`, `evaluate_permission_gate`, and preflight. Respect `InvokeOutcome::{Invoked, NotSupported, Unknown}` (**never** retry `Unknown`). Refuse password, disabled, and cross-process targets; require post-action verification evidence; consistent Ask/Full risk classification. No new Win32 background-input or clipboard-preserving paste code (deferred per §3). |
| 3.4 Coordinate-chain & staleness regression tests | `tests/coordinate_chain_suite.rs` (NEW) and/or `tests/desktop_v04_suite.rs`; source fixes in `src/desktop/geometry.rs`, `src/desktop/viewport.rs`, `src/desktop/preflight.rs`, `src/desktop/win32/plan.rs` only if bugs surface | Deterministic tests cover: nested crops, downscaled delivered raster (`max_size`), UIA element → center → physical pixel, negative-origin virtual desktop, mixed-DPI monitor mapping, swapped mouse buttons, stale observation/foreground/identity/owner/bounds/topology refusal (no silent retarget), fresh-frame-after-physical-input requirement, and post-click verification evidence. Every refusal path asserts zero input sent to `FakeDesktop`. |
| 3.5 Click-accuracy telemetry & event verification | `src/desktop/driver.rs`, `src/models/motor/telemetry.rs`, `src/control/execution.rs`, `src/telemetry/` (as needed) | Emit Aries-native click-accuracy records (method: point/query/node/ocr, target, outcome, pixel error when known) through existing redacted telemetry (no secrets/passwords). Wire `verify_by_event` in production where an event source exists, falling back to visual/OS verification. Report `AppliedUnverified`/failure honestly when evidence is missing — **never** blindly retry input after failed capture/verification. |
| 3.6 Update status log | `PROGRESS.md` | Record Phase 3 deliverables, `windows = "0.62.2"` feature additions, deferred items (Win32 background-input & clipboard-preserving paste), and verification counts. |

---

## 5. Verification gate commands

Run serially in PowerShell with `$env:CARGO_TARGET_DIR = 'D:\Lenovo\Documents\aries-clean-release-build\target'` (after checking `D:` free space):

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --lib -j 3 -- desktop::
cargo test --lib -j 3 -- desktop::semantic
cargo test --lib -j 3 -- models::motor::telemetry
cargo test --lib -j 3 -- control::execution
cargo test --test desktop_v04_suite -j 3
cargo test --test coordinate_chain_suite -j 3
cargo test --test control_suite -j 3
cargo test --test phase4_permissions_suite -j 3
cargo test --test injection_suite -j 3
cargo test --test verify_suite -j 3
cargo test --test models_motor_suite -j 3
```

---

## 6. Acceptance criteria & reporting

**Phase 3 passes when:** `ElementCache` is wired with revision invalidation and serialized semantic access; offline `Windows.Media.Ocr` builds via `windows = "0.62.2"` with no new crate, behind a Rust trait + deterministic fake + untrusted envelopes; existing `background_set_value`/UIA invoke are strictly gated with no `Unknown` retry; coordinate-chain, fresh-frame-after-physical-input, and no-silent-retarget tests pass; click-accuracy telemetry and `verify_by_event` are wired; deferred items remain untouched; all gate commands pass; `ui/*.slint` is untouched; `PROGRESS.md` is updated; no auto-commit performed.

**Final report must include:**
1. Exact commands run, exit codes, wall-clock durations, and pass/fail/ignored counts.
2. Failures, warnings, quarantines, exact `Cargo.toml` feature flags added, and files modified/added.
3. Manual/gated checks not run (live WinRT OCR accuracy/languages, multi-DPI live clicks, live UIA invoke/set-value) and residual risks.
4. Clean-room confirmation: concepts adopted (revision-bound semantic caching/serialization, fresh-frame-after-user-input, no-silent-retarget, honest unverified outcome, offline OCR grounding), Aries-native location(s), and confirmation no reference/proprietary code, identifiers, or strings were copied.
5. Confirmation that you stopped before Phase 4 awaiting user go-ahead.
