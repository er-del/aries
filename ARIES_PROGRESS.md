# ARIES_PROGRESS

Branch: `release/hardening-phases-1-7`

## Status Summary (honest per-item status)

### Phase 1: Failing tests
- Baseline comparison (`8ea1dbd` vs `54adc1a`, `--test-threads=1`, 7 suites): **done and tested** (22/22 identical).
- `phase4_permissions_suite`: **done and tested** (`12/12 passed`, `5.99s`).
- Update 16 outdated Group A/B tests (single `Esc` → `Terminated`, `keyboard_pauses` default `false`): **not done**.
- Root-cause fix for Group C (`safety_v04_suite` 3 `TextEntryEvidence` timeouts) & Group D (`phase2_command_path` 3 5 s timeouts): **not done**.

### Phase 2: Baseline
- Prior MCP-headless baseline: **done and tested**.
- Release rebuild from `release/hardening-phases-1-7`: **not done** (blocked by running `aries.exe mcp` PID `15720`).
- Live desktop baseline (real model router, test note, `request_trace-*.jsonl`): **not done** (waiting on PID `15720`, personal windows closed, and `"go"`).

### Phase 3: Safety
- 3(a) In-memory-only Full mode (ignore & delete stored CredMan value): **done and tested** (`control::permission` tests).
- 3(b) Physical input attestation: code in `src/ui/confirm.rs:167-180` (`try_allow_once_with_physical_gate`) and `src/control/physical_gate.rs`; **done and tested** (unit tests in `ui::confirm`; live UI click untested).
- 3(c) Approval binding (`process_id`, `element_id`, `payload_hash`): **done and tested** (`ui::confirm::tests::approval_binds_process_element_and_payload`).
- 3(d) Risk rules + explicit safe-label allowlist (`is_known_safe_click_label` in `src/control/permission.rs`): **done and tested** (`Senden`, `Enviar`, `Supprimer`, `MysteryWidget` all confirm; `Supprimer` classifies as `Deleting`; `Cancel`/`Back`/`Search`/`File`/`Edit`/`New tab` allowed without prompt). `RiskEscalation::Allow` never lowers risk.

### Phase 4: Reliability
- 4(a) Order (permission → execute → verify → save): code in `src/memory/resolver.rs` & `src/control/owner/admission.rs`; **done and tested** (resolver & `phase4_permissions_suite` `12/12`).
- 4(b) MCP `run_command` observe-before-act (preserves `preflight`): **done but untested** live (pending release rebuild).
- 4(c) State machine diagram synced in `docs/ARCHITECTURE.md` matching `src/control/owner/intervention.rs:423-491`; `Resume` kept as-is: **done and tested**.

### Phase 5: Speed
- Network connect (`10s`) & read/idle (`120s`) timeouts (`src/models/brain/transport.rs`): **done and tested**.
- Single reused `WarmUiaClient` inside `mcp.rs::Dispatcher` (`warm_uia()`): **done and tested** (`mcp::tests::find_element_rejects_invalid_and_missing_window_id`).
- UIA `CacheRequest`/native conditions and condition-based wait replacements: **not done**.

### Phase 6: Public release
- OS-backed SHA-256 (`bcrypt.dll` `BCryptHash`) signed-update verifier with `UPDATES_ENABLED = false` ([src/update.rs](src/update.rs)): **done and tested** (NIST `"abc"` vector, tampered payload & manifest rejected, disabled until certified).
- Redacted diagnostics export module ([src/diagnostics_export.rs](src/diagnostics_export.rs)): **done and tested**.
- Per-user no-admin installer ([scripts/install.ps1](scripts/install.ps1)), clean uninstall ([scripts/uninstall.ps1](scripts/uninstall.ps1)), Inno Setup spec ([packaging/aries.iss](packaging/aries.iss)): **done but untested** (not run on clean PC).
- Diagnostics export UI button & live `WinVerifyTrust` swap: **not done**.
- First-run privacy screen (hosted-screenshot consent in `src/ui/setup.rs`): **done and tested** (existing `setup.rs` tests).
- Slint license & `THIRD_PARTY_NOTICES.md` + [docs/RELEASE_CHECKLIST.md](docs/RELEASE_CHECKLIST.md): **done and tested**.

### Phase 7: Documents
- `docs/ARCHITECTURE.md`, `docs/MCP.md`, `skills/aries/SKILL.md`, `docs/RELEASE_CHECKLIST.md`: **done and tested** (re-sync pending after Phase 2/5 completion).
