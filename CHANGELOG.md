# Changelog

All notable user-facing changes to **PrismLab** are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

---

## [0.2.11] - 2026-12-07 - Multi-Agent Reasoning Upgrades, Clean Workspace Locks & In-App Updater

### Added
- **In-App Verified Updater & Changelog Viewer**: Configured default update feed (`https://prismlab.wmxs.tech/updates/latest.json`) with in-app installer download, real-time progress bar, strict SHA-256 verification, one-click installer launch, browser fallback, and an integrated multi-version changelog modal.
- **DeepSeek Harness & Grok Build Full Integration**: Added custom API channel writers, redacted preview diffs, local model discovery, and bidirectional ACP collaboration support for both `dsh` (DeepSeek Harness) and `grok-build` (Grok Build).
- **Upstream & Custom Per-Model Reasoning Efforts**: Automatically reads upstream `/v1/models` reasoning metadata (supported efforts, default effort, fast mode, context window) and lets users customize per-model reasoning levels, disable reasoning, or toggle Fast mode directly in Settings.
- **Universal Claude Code `ultracode` & Fast Mode**: Unlocked `ultracode` and Fast mode for third-party and custom-channel models on modern Claude Code versions, with automatic `CLAUDE_CODE_MODEL_CAPABILITIES` synchronization and dotted/context-suffixed (`[1m]`) model ID handling.
- **Progressive 5-Stage Effort Spectrum Slider & Visual FX**: Redesigned the reasoning effort slider with a progressive luminous spectrum (slate -> blue -> cyan -> violet -> magenta prism -> blazing gold aurora) plus opt-in Composer Skins (`glass`, `prism`, `obsidian`), Activity Trails, Sidebar Running Beams, 4 color palettes, and an optional 3D Progress Particle Orb.
- **Built-in Workbench Tools Settings Page**: Added live Chromium/Edge environment inspection (`GET /api/v1/browser/environment`) and a dedicated Settings section surfacing the Built-in Browser (12 CDP tools), Draw.io & Mermaid Canvas, PDF Evidence Reader (`bbox` + anchored comments + KaTeX), and Curated Research Skills.
- **Standalone Windows Packaging**: Statically linked MSVC runtime (eliminating external `VCRUNTIME140.dll` requirements) and switched WebView2 installation mode to `downloadBootstrapper`.

### Changed
- **Zero-Pollution Workspace Locks**: Relocated `.prismlab-owner.lock` and `.prismlab-owner.json` out of user project folders into private app storage (`%LOCALAPPDATA%\PrismLab\workspace-locks\<sha256>\`), automatically migrating and cleaning up legacy dotfiles when existing workspaces are reopened.
- **Default-Collapsed Streaming Blocks**: Thinking blocks and tool-call details now start collapsed during streaming output and expand on demand.
- **Native Provider Headers**: Preserved native client headers without injecting custom User-Agent overrides on upstream provider requests.

### Fixed
- Fixed Settings squircle icon badges appearing clipped at the top edge in Light mode on HiDPI displays.
- Fixed closed top-bar conversation tabs reappearing after refresh or reopen.
- Fixed transient local service disconnects when opening brand-new project folders by eliminating lock starvation and pinning `Weak` references in background tasks.
- Fixed 20+ Settings Agent & API channel UX bugs (raised `PUT /channels/{id}` payload limit to 2 MiB for large model lists, added release-takeover dialog and conflict handling in Quick Config, fixed Antigravity OAuth state sync, Magpie live delete sync, and model pagination).

---

## [0.2.10] - 2026-12-06 - Stable-Origin Tauri IPC, Multiplexed SSE & Security Hardening

### Added
- **Stable-Origin Tauri Desktop IPC & Multiplexed SSE**: Unified push event stream replacing high-frequency polling, dramatically reducing idle CPU and network overhead.
- **Native Slash Command Menu & Compact Mode**: Exposed built-in runtime commands (including `/compact` and native workflow shortcuts) directly from the composer.

### Fixed
- Hardened WebView2 origin isolation, CSP compliance (zero inline styles), and desktop window lifecycle recovery.

---

## [0.2.9] - 2026-12-05 - 21-Agent ACP/MCP Matrix, Magpie Channels & WebView2 Recovery

### Added
- Expanded multi-agent orchestration across 20+ coding runtimes via native adapters and ACP/MCP bridges.
- Added Magpie local gateway detection, one-click API channel import, and per-agent native configuration writers with backup, diff preview, and drift protection.
- Added automatic WebView2 crash recovery and memory guardrails.

### Fixed
- Fixed unexpected auto-pause edge cases, long-session OOM pressure, and transcript scroll/hover interactions.

---

## [0.2.8] - 2026-12-04 - Unified Task Center, Automations & Multi-Conversation Teams

### Added
- **Multi-Conversation Workspaces**: Run multiple independent coordinator/worker teams inside the same project directory with isolated tasks, approvals, budgets, and explicit versioned artifact handoff.
- **Built-in Browser, Draw.io Canvas & PDF Evidence**: Integrated CDP-backed Chromium/Edge browser automation, offline SVG Draw.io/Mermaid diagram studio, and PDF page/region evidence anchoring.
- **Unified Task Center, Team Presets & Automations**: Added reusable team presets, scheduled/event-driven automations, workspace file explorer, Git diff inspector, and full-text grep (`Ctrl+Shift+F`).
