# Phase 4 — Model Provider Failover, Voice Turn Policy & Transcript Provenance

**Role & mission:** You are the lead Rust engineer for **Aries** (`C:\Users\Lenovo\Desktop\Aries`), a Windows-first, screen-aware desktop AI agent built around **one guarded control plane** (`Host`/`ControlHandle` → `Owner` → `PolicyGate`/`evaluate_permission_gate`/preflight/`Driver`). Complete **Phase 4 only**: implement deterministic provider failover/health accounting, add a Rust voice turn/barge-in policy where only committed utterances reach control, attach untrusted `Transcript` provenance and redaction before memory/prompt persistence, update `PROGRESS.md`, and **stop**.

**Session rule:** One phase per conversation, then stop. Do **not** proceed to Phase 5 without explicit user go-ahead. Do **not** auto-commit (the worktree has pre-existing unrelated dirty, deleted, and untracked files — never revert, overwrite, or commit unrelated work).

---

## 1. Read first

1. `AGENTS.md` (§1 rules, §5.1 loop, §10 Phase 4, §11 voice/failover risks, §13 clean-room rules).
2. `docs/analysis/comparison.md` (model routing, voice turn-taking, provenance notes).
3. `docs/analysis/skydive/README.md`, `docs/analysis/skydive/05-all-in-comparison.md`, `docs/analysis/skydive/04-safety-and-privacy.md`, `docs/analysis/skydive/03-windows-automation-stack.md` (internal analysis only; never copy code/names/strings).
4. `docs/analysis/baseline-2026-12-30.md` and `PROGRESS.md` (confirm Phase 3 is complete or explicitly waived).
5. Run `git status --short` and inspect diffs in files you will edit (`src/models/*`, `src/audio/*`, `src/context/*`, `src/memory/*`, `src/ui/app.rs` voice adapter).

---

## 2. Non-negotiable rules

- **Rust only.** No new Python, JS/TS, C#, Swift, or external runtime services. Justify any new dependency (none expected in Phase 4).
- **UI is frozen.** Do **not** edit `ui/*.slint`, visuals, layout, assets, copy, or animations. Rust voice adapter edits in `src/ui/app.rs` must only route committed utterances/state through `Host`.
- **One control plane.** No `SendInput`, `SetCursorPos`, `keybd_event`, `mouse_event`, foreign-window `SetForegroundWindow`/`ShowWindow`, app/URL launch, or permission evaluation outside `src/control` and `src/desktop` adapters.
- **No second model runner from the UI.** Keep UI running in-process via `Host`; remove any UI-side model retry loop once control owns failover.
- **Permission gate is the security boundary.** Voice transcripts and recalled memory are untrusted data wrapped via Phase 2 envelopes; preserve/add injection tests proving spoken/transcribed or memorized instructions never bypass `evaluate_permission_gate`/`PolicyGate`/preflight.
- **Never weaken safety features.** Preserve Ask/Full mode, sealed Full-mode confirmation (Full never persists across restarts), hard blocks, physical-input attestation/takeover, own-window guard, password-field refusal, privacy shield, `WDA_EXCLUDEFROMCAPTURE`, stale-observation refusal, preflight, hold release, stop hotkeys, and action logging.
- **No real desktop automation or live paid API calls in tests.** Use `FakeDesktop`, mock audio (`src/audio/mock.rs`), and deterministic fake transports only. No real API keys; keep secrets out of logs, TOML, files, and chat.
- **Clean-room only.** Never copy code, comments, identifiers, prompt text, UI copy, test strings, assets, or docs prose from `reference/` or the analyzed proprietary desktop package. Never mention reference or proprietary product names in product strings, logs, UI copy, errors, or public docs. Follow the forbidden identifier guard in `AGENTS.md` §13.2. Do not touch `reference/`.
- **One change, one concern.** Extend existing `src/models/resilience.rs`, `src/models/routing.rs`, `src/models/catalog.rs`, `src/audio/`, `src/context/`, and `src/memory/`; do not rebuild what exists. Add tests for new non-trivial logic.
- **Cargo build cache rule (PowerShell):**
  - Set `$env:CARGO_TARGET_DIR = 'D:\Lenovo\Documents\aries-clean-release-build\target'` before every Cargo command.
  - Check free space on `D:` first (e.g. `Get-PSDrive D`).
  - Always pass `-j 3`. Avoid `cargo clean`. Never run concurrent Cargo builds sharing that target dir.
  - **`rtk` exception:** never run `cargo test --test control_suite --no-fail-fast -- --test-threads=8` through `rtk`; use `rtk bypass cargo test --test control_suite -j 3 --no-fail-fast -- --test-threads=8`.

---

## 3. Strategic guardrails for Phase 4

- **Failover applies to model/observation calls only — never desktop input.** If a model/provider fails after an action step was already submitted or executed, do **not** replay non-idempotent desktop actions.
- **No speculative voice execution.** Partial/preview/uncommitted speech must never enqueue control actions; only committed utterances enter `Envelope` via `Host`, and physical stop/takeover always preempts voice.
- **No secret leakage.** Provider failover health/backoff logs must redact API keys, auth headers, and sensitive tokens.

---

## 4. Tasks & files

| Task | Files | Acceptance criteria |
|---|---|---|
| 4.1 Explicit provider failover & health accounting | `src/models/mod.rs`, `src/models/catalog.rs`, `src/models/routing.rs`, `src/models/resilience.rs`, `src/models/brain/` transport, `src/models/exchange/`, `src/config/` (only existing/approved fields) | Deterministic failover across configured providers/keys on quota, rate-limit, or transient transport errors with health/backoff tracking. No secret values in logs or errors. Existing routing config behavior preserved. Non-idempotent desktop actions are never duplicated on failover. UI holds no duplicate retry loop. |
| 4.2 Voice turn policy & barge-in | New small policy module under `src/audio/` (NEW), `src/audio/mod.rs`, `src/models/speech/`, `src/control/owner.rs` (dialogue integration), `src/ui/app.rs` (Host voice adapter only) | Clean Aries-native Rust state machine covering wake, listening, endpointing, mute, barge-in, and hold states. Preview/partial audio never creates control submissions; only committed utterances submit `Envelope` via `Host`. Physical stop/takeover always overrides voice. Deterministic tests cover transitions, mute, barge-in, preview rejection, and stop override. |
| 4.3 Untrusted transcript & memory provenance | `src/context/`, `src/memory/` (`store.rs`, `resolver.rs`, `session_journal.rs`), `src/audio/` transcript output, `src/privacy_shield.rs` | Transcripts entering prompts or memory carry Phase 2 `Transcript` provenance envelopes. Privacy redaction runs **before** persistence. Memory/transcript entries can never grant permission or escalate mode. Tests prove injected spoken/memorized instructions are blocked by the gate. |
| 4.4 Update status log | `PROGRESS.md` | Record Phase 4 changes, test results, and any live-audio/provider checks left manual. |

---

## 5. Verification gate commands

Run serially in PowerShell with `$env:CARGO_TARGET_DIR = 'D:\Lenovo\Documents\aries-clean-release-build\target'` (after checking `D:` free space):

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --lib -j 3 -- audio::
cargo test --lib -j 3 -- models::
cargo test --test routing_suite -j 3
cargo test --test models_brain_suite -j 3
cargo test --test models_motor_suite -j 3
cargo test --test config_v04_suite -j 3
cargo test --test realtime_suite -j 3
cargo test --test issue12_speech_vad_suite -j 3
cargo test --test remember_voice_suite -j 3
cargo test --test memory_suite -j 3
cargo test --test safety_v04_suite -j 3
cargo test --test injection_suite -j 3
```

---

## 6. Acceptance criteria & reporting

**Phase 4 passes when:** provider failover/health accounting is deterministic, secret-free, and never duplicates desktop input; voice turn/barge-in policy runs in Rust with committed-only submissions and physical stop override; transcripts carry untrusted provenance with pre-persistence redaction; UI voice goes strictly through `Host`; all gate commands pass; `ui/*.slint` is untouched; `PROGRESS.md` is updated; no auto-commit performed.

**Final report must include:**
1. Exact commands run, exit codes, wall-clock durations, and pass/fail/ignored counts.
2. Failures, warnings, quarantines, and exact files modified/added.
3. Manual/gated checks not run (live mic/VAD/TTS/barge-in, live provider rate-limit/failover behavior) and residual risks.
4. Clean-room confirmation: concepts adopted (provider health/backoff failover, committed-utterance turn state machine, transcript provenance & pre-persistence redaction), Aries-native location(s), and confirmation no reference/proprietary code, identifiers, or strings were copied.
5. Confirmation that you stopped before Phase 5 awaiting user go-ahead.
