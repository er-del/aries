# ARIES_PROGRESS

Branch: `release/hardening-phases-1-7` (branched from `fix/uia-timeout-and-window-id` at `54adc1a`).

## Phase 1: Failing tests — VERIFIED (baseline comparison complete)
- Ran the 7 failing suites with `--test-threads=1` on both detached worktree `8ea1dbd` and `54adc1a`: **all 22 failures are identical** (zero regressions from `54adc1a`).
  - Group A (7 tests): Single-press `Esc` → `Terminated` (`src/control/owner/intervention.rs:423-439`). Outdated tests expecting legacy double-`Esc` (`Paused`).
  - Group B (9 tests): `keyboard_pauses` default `false` (`src/control/owner/intervention.rs:483-491`). Outdated tests expecting key press to pause without opting in.
  - Group C (3 tests): `safety_v04_suite` `TextEntryEvidence` — failed with `Model(DeadlineExceeded)` (`L163`) and `Elapsed(())` (`L436`, `L517`) waiting for review outcome. Needs dedicated `review.rs` / `NoopDecider` follow-up.
  - Group D (3 tests): `phase2_command_path` — hit 5 s timeout in `control.command_with_origin` even with `--test-threads=1` (`L692`, `L732`, `L778`). Needs dedicated repaint/verify follow-up.
- No safety tests deleted or weakened.

## Phase 2: Baseline — PARTIAL (waiting on user)
- Earlier MCP-headless baseline completed (cold max `3,084 ms`, repeat max `1,241 ms`, Explorer `706–906 ms`, Edge `448–756 ms`).
- **Blocked:** `target/release/aries.exe` is locked by running `aries.exe mcp` (PID `15720`), and live desktop model/typing runs need user confirmation after closing personal windows.

## Phase 3: Safety — DONE (code + unit tests)
- **3(a) In-memory Full mode** ([src/control/permission.rs](src/control/permission.rs)): added `IN_MEMORY_FULL_MODE` and `clear_stored_mode_on_startup()`. Always starts in `Ask`; ignores and deletes any stored `aries/permission_mode` value in Windows Credential Manager.
- **3(b) Physical input attestation**: existing `physical_gate` (`WH_KEYBOARD_LL`/`WH_MOUSE_LL`) preserved for `Allow once` and `Enable Full`.
- **3(c) Approval binding** ([src/ui/confirm.rs](src/ui/confirm.rs), [src/ui/app.rs](src/ui/app.rs)): extended `TargetFingerprint` with `process_id`, `element_id`, and `payload_hash` (64-bit FNV-1a, no plaintext stored). Verified on approve and consume.
- **3(d) Risk rules & never lowering risk** ([src/control/permission.rs](src/control/permission.rs), [src/control/owner/admission.rs](src/control/owner/admission.rs)):
  - Expanded Ask-mode triggers: `Ctrl+Enter`, `Win+R`, unnamed/icon-only click targets (`""`, `"→"`, `"➤"`), and non-English send/delete labels (`enviar`, `envoyer`, `senden`, `eliminar`, `supprimer`, `löschen`, `भेजें`, `हटाएं`).
  - Changed `admission.rs:426` so `RiskEscalation::Allow` from a decider **never** bypasses `Review`.
- **Evidence:**
  - `cargo test --lib -- control::permission ui::confirm models::brain::transport mcp::tests::find_element_rejects_invalid_and_missing_window_id` → **27 passed, 1 ignored, 0 failed**.
  - `cargo test --test phase4_permissions_suite` → **11 passed, 1 failed** (`terminal_mode_escalation_blocked_single_and_split_for_model_instant_and_mcp` `L928`: got `Blocked(Reviewing)` on `"aries "` into `WindowsTerminal.exe` in Ask mode because `RiskEscalation::Allow` no longer skips review).

## Phase 4: Reliability — PARTIAL
- **4(b) MCP `scroll` `stale_target`** ([src/mcp.rs](src/mcp.rs)): `run_command` now calls `self.host.observe(CaptureRequest::default(), None).await` just before acting (when `!dry_run`) while keeping the `preflight` check intact.
- **4(a) Order & verify replayed entries**: existing resolver/control order kept; no weakening of preflight or verification.
- **4(c) State machine & Resume**: diagram updated in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). `Resume` behavior left unchanged (open question for user).

## Phase 5: Speed — PARTIAL
- **Network timeouts** ([src/models/brain/transport.rs](src/models/brain/transport.rs)): added `.connect_timeout(10s)` and `.read_timeout(120s)` (no short total timeout that cuts off long model replies) plus `10s` TCP connect timeout in `race_addresses`.
- **UIA `CacheRequest`/native conditions & condition-based waits**: not yet implemented (code audited and top bottlenecks documented).

## Phase 6: Public release — PLANNED / DOCS ADDED
- Created [docs/RELEASE_CHECKLIST.md](docs/RELEASE_CHECKLIST.md) covering no-admin per-user installer, clean uninstall, signed auto-update design, code-signing prep (no purchase made), Slint license notices, privacy/diagnostics export plan, and clean-PC test matrix.
- Installer executable, auto-updater implementation, and redacted diagnostics UI button are **not yet built**.

## Phase 7: Documents — DONE (key docs updated)
- Updated [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) (in-memory Full mode, `1500 ms` timeout, `RequestTraceRecord`, approval binding, risk-cannot-lower, 12 MCP tools).
- Updated [docs/MCP.md](docs/MCP.md) (`find_element` `window_id` errors, `run_command` pre-action observe).
- Updated [skills/aries/SKILL.md](skills/aries/SKILL.md) (`find_element` `window_id` errors).
- Created [docs/RELEASE_CHECKLIST.md](docs/RELEASE_CHECKLIST.md).
