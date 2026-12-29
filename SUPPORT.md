# Support

Need help installing, configuring, or troubleshooting **Aries**? Here is where to go so your question reaches the right place quickly.

| Topic | Where to go |
| --- | --- |
| **Installation & build questions** | Check [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) and [README.md](README.md) first; then open an issue with the [`question`](https://github.com/er-del/aries/labels/question) label *(or use GitHub Discussions once enabled)*. |
| **Configuration & AI providers** | Review [config/models.toml](config/models.toml), [aries.example.toml](aries.example.toml), and run `aries doctor --json`. |
| **MCP setup (Antigravity, Claude Code, Cursor, Codex, etc.)** | See [docs/MCP.md](docs/MCP.md) and [skills/aries/SKILL.md](skills/aries/SKILL.md). |
| **Bug reports** | Use the [Bug Report template](https://github.com/er-del/aries/issues/new?template=bug_report.yml). |
| **Feature requests & ideas** | Use the [Feature Request template](https://github.com/er-del/aries/issues/new?template=feature_request.yml). |
| **General discussion & Q&A** | GitHub Discussions *(not yet enabled on `er-del/aries` — use GitHub Issues with the `question` label until Discussions is turned on)*. |
| **Security vulnerabilities** | **Never open a public issue.** Follow [SECURITY.md](SECURITY.md). |

---

## Before Asking for Help

Running the built-in diagnostic command resolves most setup problems immediately:

```powershell
.\target\release\aries.exe doctor --json
```

When sharing logs or outputs publicly:

- **Remove or redact** API keys, OAuth tokens, passwords, email addresses, private URLs, and personal screenshots.
- **Never** paste an API key into an issue, pull request, or chat.
- Include your Windows version, Aries commit hash (or version), and whether you are running under a standard or elevated account.

## Project Status Note

Aries is currently maintained by a solo developer at pre-release `0.1.0`. Some features documented in [PROGRESS.md](PROGRESS.md) and [docs/QA.md](docs/QA.md) still require clean-PC or live desktop verification. Response times are best-effort.
