# How to run the build

## Folder

    aries/
      AGENTS.md          (Antigravity loads this by itself)
      ARIES_PROMPT.md    (the full spec)
      prompts/
      reference/         (your two downloaded projects)

## For each phase
1. Start a new conversation in the Antigravity app, with the `aries` folder as the project.
2. Pick the model setting from the table.
3. Type: `Do prompts/phase-0.md` (change the number each time).
4. Read the report and try the result before moving on.

| File | Phase | Gemini Helium level |
|---|---|---|
| phase-0.md | Audit and plan | High |
| phase-1.md | Windows-only Aries | Medium |
| phase-2.md | Instant commands and memory | High |
| phase-3.md | Providers | Medium |
| phase-4.md | Permissions and stop | High |
| phase-5.md | Interface | Medium |
| phase-6.md | MCP and doctor | Medium |
| phase-7.md | Voice | Medium |
| phase-8.md | Release and cleanup | Medium |
| fix.md | Any bug (fill in the brackets) | High, then Extra |

If a phase runs out of quota, start a new conversation later and type: `Continue phase N from PROGRESS.md, following prompts/phase-N.md`.
