# Community & Growth Strategy (Solo Maintainer Playbook)

**Goal:** Build a small, trustworthy circle of recurring contributors who care about native Windows Rust engineering, desktop safety, and local-first AI agents — **not** vanity star spikes or spammy hype.

---

## 1. Target Contributor Profiles

| Profile | What draws them to Aries | Best entry points |
| --- | --- | --- |
| **Rust systems / desktop devs** | Pure Rust Windows 11 app, `tokio`, `win32`, `FakeDesktop` architecture, zero Electron | Legacy test triage, `ElementCache`, `ReplanGuard`, `x11/` cleanup |
| **Slint / native UI devs** | Real-world Slint `1.19.1` desktop app + custom `tiny-skia` / `cosmic-text` layered windows | `PillBadge` sizing, High Contrast & DPI audits, screenshots |
| **Windows / accessibility / QA users** | Native speed, non-admin standard-user support, UIA reliability | Clean-PC setup guide, manual QA checklist, bug reports |
| **AI agent & MCP builders** | 12-tool stdio MCP server, `consult_host_agent`, permission gate, local Ollama/LM Studio | MCP host walkthroughs, integration tests, provider configs |
| **Security-minded engineers** | Permission gate, `FullModeToken`, `physical_gate.rs`, split-payload defense | Adversarial `FakeDesktop` regression tests, private audits (`SECURITY.md`) |

---

## 2. Relevant Communities & Posting Guidelines

Always read each community's rules first. Share **engineering substance and honest limits**, never sales pitches or mass cross-posts on the same day.

- **Rust communities:** `r/rust`, `This Week in Rust` (submit PRs/call for participation if a milestone ships), Rust Users forum, Slint community/GitHub Discussions (note Aries uses Slint `1.19.1` cleanly!).
- **Windows dev communities:** `r/windows`, `r/dotnet` (skip unless comparing Win32/UIA), Win32/UI Automation developer blogs & forums.
- **AI agent / local-first communities:** `r/LocalLLaMA` (lead with Ollama/LM Studio + 4-tier UI memory saving tokens), Hacker News (`Show HN`), DEV Community (`marketing/DEV_TO_ARTICLE.md`).
- **MCP developer communities:** MCP Discord / GitHub community showcases (lead with the 12 tools, `consult_host_agent`, and confirmation pipe).
- **Open-source contributor hubs:** GitHub `good first issue` / `help wanted` labels (once published), `Up For Grabs` / `Good First Issue` aggregators once 5+ real starter issues are live.

### What to avoid
- No spam, mass DMs, unsolicited promo replies on unrelated threads, fake stars/forks/issues, or exaggerated benchmark claims.
- Do not cross-post the exact same copy to 5 subreddits in one hour.

---

## 3. Solo-Maintainer Engagement & Review Habits

To avoid burnout:

- **Response budget:** batch issue/PR triage **2–3 times per week** (state clearly in `CONTRIBUTING.md` that Aries is solo-maintained and responses are best-effort).
- **First-time contributor rule:** reply warmly within a few days, even if just to say *"Thanks — I'll review this weekend."* Label clear next steps instead of leaving PRs silently open.
- **PR review practices:**
  - Keep reviews specific, kind, and tied to concrete behavior/tests.
  - Strictly guard security-sensitive files (`permission.rs`, `physical_gate.rs`, `credman.rs`, `siwc_auth.rs`, `privacy_shield.rs`, `mcp.rs`, `confirm_pipe.rs`, `input.rs`).
  - Ask contributors to paste real test output — never merge claims of "should work."
- **Handling feature requests:**
  - Ask *"How does this fit native Rust + local-first + Ask-mode safety?"*
  - Say **no** politely and early for scope-expanding ideas (e.g., Electron/Python runtimes, cloud-only accounts, bypassing Ask mode).
- **Managing expectations:**
  - Keep `docs/QA.md` and `README.md` maturity labels honest.
  - Invite anyone who finds a gap to help verify or fix it, rather than promising delivery dates.
- **Retaining contributors:**
  - Give credit in `CHANGELOG.md` and weekly updates.
  - Invite repeat helpers to review PRs or own a subsystem (e.g., MCP docs, DPI QA, a specific test suite).

---

## 4. Realistic 30-Day Launch Plan

### Week 1 — Foundation & Polish (Before Any Public Post)
- [ ] Review, commit, and push all pending branch work and open-source prep files (after resolving any uncommitted edits/deletions you want kept).
- [ ] Verify GitHub detects `MIT OR Apache-2.0` license, update repository description & topics, enable **Discussions** and **Private Vulnerability Reporting**.
- [ ] Review CI (`ci.yml`) on GitHub; fix any formatting/clippy/test failures blocking a green badge.
- [ ] Add 2–3 fresh screenshots of the current Orb/Pill/Panel + Main Window (no secrets!) or record the 45 s demo (`marketing/DEMO_VIDEO_PLAN.md`).
- [ ] Create missing labels (`testing`, `rust`, `ui`, `mcp`) and publish the vetted subset of `.github/ISSUE_DRAFTS.md`.

### Week 2 — Soft Developer Launch
- [ ] Tag and manually publish first pre-release (`v0.1.0-alpha.1` or `v0.1.0`) using `release.yml` artifact inspection + SHA-256 checksums.
- [ ] Publish `marketing/DEV_TO_ARTICLE.md` (with real screenshots/video and accurate links).
- [ ] Post `marketing/REDDIT_POST.md` in **one** well-matched community (`r/rust` or `r/LocalLLaMA`), respond thoughtfully to every technical question for 48 hours.
- [ ] Turn recurring feedback into clean GitHub issues rather than trying to fix everything in one night.

### Week 3 — Focused Outreach & First Contributors
- [ ] Post `marketing/SHOW_HN.md` (only once a crisp demo video/GIF and green CI/release binary exist).
- [ ] Share a concise MCP-focused note in one MCP developer community (linking `docs/MCP.md` and `skills/aries/SKILL.md`).
- [ ] Actively shepherd the first 2–3 `good first issue` PRs from clone to merge.
- [ ] Post your first `WEEKLY_UPDATE_TEMPLATE.md` update in GitHub Discussions.

### Week 4 — Stabilize & Retain
- [ ] Triage bugs/clean-PC QA reports into `docs/QA.md` and `docs/RELEASE_CHECKLIST.md`.
- [ ] Merge community docs/test improvements and credit contributors in `CHANGELOG.md`.
- [ ] Reflect on which channel actually brought thoughtful engineers (not just views) and double down on that one next month.
