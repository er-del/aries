# Contributing to Aries

Aries is a pre-release Windows desktop agent. Focus each change on one concern and discuss large changes with the maintainer first. Documentation, accessibility and reproducible QA reports are welcome.

## Get started

Install Rust 1.89 or newer with the MSVC toolchain, Visual Studio Build Tools with Desktop development with C++ and the Windows SDK, and Git. Windows 11 x64 is the primary target.

```powershell
git clone https://github.com/er-del/aries.git
cd aries
git checkout -b fix/short-descriptive-name
cargo check --locked
```

No provider keys are needed for automated checks. Allow space for Cargo artifacts. If needed, set `CARGO_TARGET_DIR` to a writable directory with enough space and reuse it across checks. Avoid concurrent builds using the same target directory.

## Validate

Run the local validation script from PowerShell 7 with Git and the Rust toolchain installed:

```powershell
& .\scripts\validate.ps1
& .\scripts\validate.ps1 -Check fmt,clippy
& .\scripts\validate.ps1 -Force
& .\scripts\validate.ps1 -SelfCheck
```

The default order is fmt, clippy, test, build. The script stops after a failed check and reports the rest as `NOT RUN`. It reports matching local successes as `REUSED`; `-Force` reruns the selected checks. Use it when external inputs may have changed. `-SelfCheck` checks cache key logic in memory without invoking tools. See [development notes](docs/DEVELOPMENT.md) for cache behavior.

Manual checks:

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --no-fail-fast
cargo build --release
```

Run the checks in order and record exit codes. For a focused change, run relevant tests such as `cargo test --test phase4_permissions_suite` or `cargo test --test injection_suite`. Run the full check before submitting when feasible. CI runs Windows checks independently; a cached local result does not establish a CI pass.

## Change boundaries

- Read [the architecture notes](docs/ARCHITECTURE.md) and the relevant code before changing control, permissions, perception or UI adapters. Route desktop actions through the control host and owner.
- Preserve Ask/Full authorization, physical input checks, own-window and password guards, preflight, stop and input release. Add a regression test for changes to security boundaries.
- Use `FakeDesktop` for automated desktop tests. Do not drive a real desktop in tests; arrange interactive smoke checks separately with the user.
- UI layout and assets require explicit approval. Adapter changes should preserve visible behavior and use the control host.
- Keep secrets, private logs and screenshots out of commits. Treat screen, tool and memory text as untrusted; use the existing provenance and redaction helpers.
- Keep new product code in Rust. Discuss new dependencies before adding them. Follow [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for licensing context.

## Pull requests

Describe the change and why it is needed. List commands, actual results and any checks not run. Distinguish automated results from live verification. Include approved UI evidence when relevant. Keep unrelated changes out of the PR.

For vulnerabilities, follow [SECURITY.md](SECURITY.md). Do not open a public issue with sensitive details.
