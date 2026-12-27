# Phase 1: Windows-only Aries

Read `PROGRESS.md`, `PLAN.md` and the "Rules" section of `ARIES_PROMPT.md`.

1. Copy the DeskDive code named in the plan and rename it to Aries.
2. Remove Linux and macOS code, features and dependencies.
3. Remove DeskDive branding, update URLs and release scripts.
4. Start `THIRD_PARTY_NOTICES.md` with the original notices and licence texts.
5. Keep the existing safety gate working. Phase 4 replaces its rules.
6. Keep or add a fake desktop backend for tests.

**Done when:** the release build, tests and `clippy` pass; Aries starts on this PC; and searching for "deskdive" outside `reference/` finds only notices and planning files.
