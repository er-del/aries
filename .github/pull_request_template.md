## Summary

<!-- Briefly describe what this PR changes and why. -->

## Related Issue

<!-- e.g., Closes #123, or "N/A - small doc fix" -->

## Changes Made

-

## Testing Performed

<!-- List exact commands run and actual outcomes (pass/fail/untested). Do NOT claim untested paths work. -->

- [ ] `cargo fmt --all -- --check` (or noted pre-existing diffs)
- [ ] `cargo clippy --all-targets -- -D warnings`
- [ ] Relevant `cargo test` commands (paste summary below)
- [ ] Manual Windows 11 test (if UI / Win32 / desktop-interactive change — describe below)

```text
Paste concise test results here.
```

## Screenshots (UI Changes)

<!-- Attach light/dark screenshots if UI or overlay rendering changed. Never include secrets or private desktop content. -->

## Compatibility & Safety Checklist

- [ ] Preserves native Rust + Slint + Win32 architecture (no Electron, Node.js, Python, or webview runtime added).
- [ ] Does not weaken permission gates, Ask-mode default, physical-input attestation, own-window guard, password refusal, or hard blocks.
- [ ] No secrets, API keys, `.env`, personal logs, binaries, or build outputs committed.
- [ ] Updated relevant documentation (`README.md`, `docs/`, `CHANGELOG.md`) if behavior, CLI flags, hotkeys, or MCP tools changed.
- [ ] Focused diff (no unrelated reformatting or refactoring).
- [ ] Security-sensitive paths flagged for maintainer review (if touching `permission.rs`, `admission.rs`, `physical_gate.rs`, `privacy_shield.rs`, `credman.rs`, `siwc_auth.rs`, `mcp.rs`, `confirm_pipe.rs`, `input.rs`, or `subprocess/`).
