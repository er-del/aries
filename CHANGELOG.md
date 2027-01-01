# Changelog

All notable changes to **Aries** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and Aries follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

> Aries has not yet published a tagged GitHub release. Current development targets `0.1.0` on branch `master`. Historical development milestones are recorded in [PROGRESS.md](PROGRESS.md).

## [Unreleased]

### Added
- Native Windows 11 (x64) Rust + Slint desktop agent architecture with layered Win32 `Orb / Pill / Panel` surface and `Aries.Cursor` overlay.
- 4-tier UI memory resolver (`src/memory/`) and zero-model instant command grammar (`src/instant/`, `src/grammar/`).
- Unified Ask/Full permission gate with in-memory `FullModeToken`, hard blocks, physical-input attestation (`src/control/physical_gate.rs`), and redacted JSONL action/trace logging.
- Stdio JSON-RPC 2.0 MCP server (`aries mcp`) exposing 12 tools, including `consult_host_agent`, and per-user confirmation pipe (`\\.\pipe\aries-confirm-<sid>`).
- Data-driven provider and model registry (`config/models.toml`) supporting Google Gemini (HTTP & Live), OpenRouter, Groq, Cloudflare Workers AI, NVIDIA NIM, OpenAI, ChatGPT Plan (SIWC OAuth + PKCE), Anthropic, DeepSeek, custom OpenAI-compatible endpoints, local Ollama/LM Studio, and helper decision models.
- Local Privacy Shield sensitive-app/domain list and secret redactor (`src/privacy_shield.rs`).
- Provider quota usage card (`src/ui/quota_vm.rs`) and autonomous `LoopTracker` / tool-argument repair (`src/control/autonomy.rs`).
- Redacted diagnostics bundle builder (`src/diagnostics_export.rs`; UI button pending).
- Open-source community and engineering foundations: root `LICENSE-MIT` and `LICENSE-APACHE`, `CONTRIBUTING.md`, `CODE_OF_CONDUCT.md`, `SECURITY.md`, `SUPPORT.md`, `docs/DEVELOPMENT.md`, `docs/CONTRIBUTOR_ROADMAP.md`, GitHub Actions CI/release workflows, issue/PR templates, and portable ZIP packaging script (`scripts/package-release.ps1`).

### Changed
- Reconciled documentation with the actual implementation: MCP tool count (`12`), default global hotkeys (`Alt+A`, `Alt+S` / `Ctrl+Alt+S`, `Alt+Space`), floating surface dimensions (`38×38` Orb, `364×42` Pill, `332 px` Panel height), and `THIRD_PARTY_NOTICES.md` icon provenance.
- Updated `Cargo.toml` package metadata (`repository`, `homepage`, `readme`, `keywords`, `categories`).

### Fixed
- Corrected typo in `THIRD_PARTY_NOTICES.md` (`OPENDIVE` GPL `asr/` exclusion note).
- Removed broken links to deleted `docs/media/surface/*.png` files from `README.md` and dangling `PLAN.md` link from `BENCHMARKS.md`.

### Security
- Documented Aries' security scope, responsible disclosure path, and maintainer-review areas in `SECURITY.md` and `CONTRIBUTING.md`.
- Note: Full mode remains strictly in-memory per process run and defaults to `Ask` on every start.

### Removed
- None in this unreleased preparation pass (existing project features and assets preserved).
