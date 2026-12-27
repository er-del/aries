# Phase 8: benchmarks, release and cleanup

Read `PROGRESS.md`, `PLAN.md`, and these parts of `ARIES_PROMPT.md`: "Rules", "Speed targets", "Done means".

1. Measure every speed target with a release build and update `BENCHMARKS.md`.
2. Write `README.md`: install, providers, modes and their risks, privacy, limits.
3. Build a per-user installer that needs no administrator rights.
4. Check `THIRD_PARTY_NOTICES.md` against every copied or ported part.
5. Rename `reference/` temporarily, then do a clean build and run everything under "Done means".
6. Show me the results, one line per check: pass, fail or not tested.

Delete `reference/` only if every check passes. Delete nothing else. Otherwise keep it and tell me what is left.
