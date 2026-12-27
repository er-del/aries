# Phase 0: audit and plan

Read all of `ARIES_PROMPT.md`. Write no Aries code in this phase.

1. Check that Git, the Rust toolchain, MSVC build tools and the Windows SDK are present. Tell me what is missing before installing anything.
2. Run `git init` and add `reference/` and build output to `.gitignore`.
3. Build DeskDive unmodified on this PC and run its tests. Record what really works on Windows, as opposed to what its README claims.
4. Read the parts of Freefall worth porting. Do not read the whole project.
5. Measure DeskDive's startup time, capture time and binary size, and start `BENCHMARKS.md`.
6. Write `PLAN.md`: crate layout; a table of copy, port, new and drop with source file paths; risks; and questions for me.
7. Write `PROGRESS.md`.

**Done when:** `PLAN.md` lets a new conversation start Phase 1 without reading both projects again. Then wait for my go-ahead.
