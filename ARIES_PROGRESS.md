# ARIES_PROGRESS

Branch: `release/hardening-phases-1-7`

## Status Summary (honest per-item status)

### Phase 1: Failing tests
- Baseline comparison (`8ea1dbd` vs `54adc1a`, `--test-threads=1`, 7 suites): **done and tested** (all 22 failures identical, zero regressions from `54adc1a`).
- `phase4_permissions_suite` failure caused by Phase 3(d): **done and tested** (`12/12 passed`, `1.49s`; split mode-escalation still proven blocked).
- Updating the 16 outdated Group A/B tests (single `Esc` → `Terminated`, `keyboard_pauses` default `false`): **not done**.
- Root-cause fix for Group C (`safety_v04_suite` 3 `TextEntryEvidence` timeouts) and Group D (`phase2_command_path` 3 5 s timeouts): **not done**.

### Phase 2: Baseline
- Prior MCP-headless baseline (cold max `3,084 ms`, repeat max `1,241 ms`): **done and tested** (note: `scroll` failed with `stale_target` in that earlier run).
- Release rebuild from `release/hardening-phases-1-7`: **not done** (blocked by running `aries.exe mcp` PID `15720`).
- Live desktop baseline through real model router + test note typing/save/verify + `request_trace-*.jsonl`: **not done** (waiting on user closing PID `15720`, personal windows, and saying `"go"`).

### Phase 3: Safety
- 3(a) In-memory-only Full mode (ignore & delete stored CredMan value): **done and tested** (`control::permission` tests pass).
- 3(b) Physical input attestation (`WH_KEYBOARD_LL`/`WH_MOUSE_LL` on `Allow once` / `Enable Full`): **done and tested** (unit tests pass; live UI click untested).
- 3(c) Approval binding (`process_id`, `element_id`, `payload_hash`): **done and tested** (`ui::confirm` tests pass).
- 3(d) Expanded risk rules (send/submit chords, `Win+R`, unnamed/icon-only clicks, unknown non-ASCII/foreign-language click labels, `RiskEscalation::Allow` never lowers risk): **done and tested** (`control::permission` + `phase4_permissions_suite` `12/12` pass).

### Phase 4: Reliability
- 4(a) Order (permission → execute → verify → save): **done and tested** (existing resolver & tests).
- 4(b) MCP `run_command` observe-before-act (preserves `preflight`): **done but untested** live (compiled & unit tests pass; live `scroll` not re-run until release rebuild).
- 4(c) State machine diagram updated in `docs/ARCHITECTURE.md`; `Resume` kept as-is: **done and tested** (docs match code).

### Phase 5: Speed
- Network connect (`10s`) and idle/read (`120s`) timeouts: **done and tested** (`models::brain::transport` tests pass).
- Reused `WarmUiaClient`, UIA `CacheRequest`/native conditions, and condition-based wait replacements: **not done**.

### Phase 6: Public release
- Redacted diagnostics export module ([src/diagnostics_export.rs](src/diagnostics_export.rs)): **done and tested** (unit test scrubs secrets & caps lines).
- Signed-update manifest & pure-Rust FIPS 180-4 SHA-256 verifier ([src/update.rs](src/update.rs)): **done and tested** (NIST `"abc"` vector + HTTPS/signature/semver/tamper checks pass).
- Per-user no-admin installer script ([scripts/install.ps1](scripts/install.ps1)), clean uninstall ([scripts/uninstall.ps1](scripts/uninstall.ps1)), and Inno Setup spec ([packaging/aries.iss](packaging/aries.iss)): **done but untested** (not executed on a clean PC).
- UI button wired to `diagnostics_export` & `update` download/swap + Authenticode `WinVerifyTrust` call: **not done**.
- First-run privacy screen (hosted-screenshot consent): **done and tested** (existing `src/ui/setup.rs` unit tests).
- Slint license & `THIRD_PARTY_NOTICES.md` + release checklist ([docs/RELEASE_CHECKLIST.md](docs/RELEASE_CHECKLIST.md)): **done and tested**.

### Phase 7: Documents
- Updated `docs/ARCHITECTURE.md`, `docs/MCP.md`, `skills/aries/SKILL.md`, `docs/RELEASE_CHECKLIST.md`: **done and tested** (aligned with current code; planned/untested items labeled).
- Re-sync documents after Phase 2/5 completion: **not done**.
