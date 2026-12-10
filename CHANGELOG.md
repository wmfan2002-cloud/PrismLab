# Changelog

All notable user-facing changes to **PrismLab** are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

---

## [0.2.13] - 2026-12-09 - Native macOS Desktop, Automatic Installer Cleanup & Unified 3-OS Releases

### Added
- **Native macOS Desktop Builds (Apple Silicon & Intel)**: Added unsigned `.dmg` packages (`PrismLab_0.2.13_aarch64.dmg` and `PrismLab_0.2.13_x86_64.dmg`) with native file pickers, notification click activation, `caffeinate` keep-awake, Terminal login handoff, Dock reopen window restore, launchd `PATH` / `fnm` / `nvm` discovery, and process-group resource sampling.
- **Unified 3-OS Release Pipeline**: Consolidated Windows x64 (statically linked CRT), Linux x86_64 (`.deb`, `.AppImage`, and standalone CLI `.tar.gz`), and macOS (`aarch64` and `x86_64` `.dmg`) builds into a single tag/dispatch release workflow with version preflight, binary verification, unified `latest.json` / `changelog.json` / `SHA256SUMS.txt` generation, and human-readable GitHub Release asset labels.

### Changed
- **Antigravity CLI `>= 1.5.1` ACP Integration Optimization**: Aligned Antigravity ACP integration with `agy >= 1.5.1` using standard unmodified `clientInfo` and actionable upgrade diagnostics for older versions, extended ACP handshake timeout to `90s`, set `AGY_CLI_DISABLE_AUTO_UPDATE=true` to prevent mid-session self-updates, and added `~/.gemini/antigravity-cli` to local Skill/resource discovery roots.

### Fixed
- **Settings Agent Management Border Glitch**: Stopped applying the sub-item `.setting-highlight` border and tinted background to full-page Settings tab containers (such as **Agent Management**) and cleared consumed deep-link targets on tab switches so the phantom border no longer appears when entering or revisiting **Agent Management**.
- **Automatic Update Installer Cleanup**: Added 3-layer automatic cleanup of downloaded update packages (post-install reaper on Windows, startup cleanup for `<= current_version` and stale installers including `.dmg`, and pre-download sweep) and fixed macOS `OpenDmg` download-phase transitions and UI labels.
- **macOS Runtime & PDF Helper Reliability**: Replaced ineffective Darwin `RLIMIT_AS` with parent-monitored process-group RSS enforcement while retaining CPU limits, fixed macOS zombie-group `EPERM` termination retry and fast-exit PDF sampling races, and fixed macOS `ps` CPU baseline starvation on rapid polls.

---

## [0.2.12] - 2026-12-08 - Reliable Model Switching, Grok Build Isolation & Interactive Chat Cards

### Added
- **Structured Ask-User Question Cards**: Coordinator and worker follow-up questions with options now render as clean interactive cards with readable choices, descriptions, custom-answer hints, and one-click selection instead of raw JSON blocks in chat transcripts.
- **Interactive Lab Contract Entity Chips**: Internal collaboration identifiers (`task-*`, `run-*`, `auto-<runtime>`, `instance-*`, `approval-*`, `question-*`, `sub-*`, `mat-*`, `call-turn-*`) and status badges in assistant messages now upgrade into clickable chips with agent icons, resolved task goals, live status badges, and direct drawer navigation while skipping code blocks, math, and URLs.
- **Hidden Developer Mode & Roadmap View**: Kept the default Settings experience clean for public releases while adding a hidden Developer Mode (unlocked via 5 taps on the version badge in **Settings → About & Updates**) showing a 16-item implementation roadmap overview and upcoming feature previews.

### Changed
- **All-Agent Synchronous Model & Effort Switching**: Synchronized model and reasoning-effort switches across Pi, ACP runtimes, Claude Code, Codex, the collaboration engine, and the Web composer — persisting settings before coordinator selection, awaiting pending setting commits before sending, serializing overlapping live requests, waiting for runtime acknowledgements before starting turns, and automatically recycling unconfirmed warmups when a live switch cannot apply in place.
- **Grok Build Process-Only Isolation & ACP Reliability**: Isolated `grok-build` sessions per process without touching user config files by suppressing foreign Claude/Cursor/Codex hooks, skipping blocking startup model-catalog refreshes, disabling foreign MCP imports under on-demand MCP mode, passing explicit ACP `yoloMode` metadata, and guiding Grok through PrismLab's deferred MCP tools.

### Fixed
- Fixed `QuestionText` deserialization rejecting structured `options`, `allow_custom`, and `dependent_work` fields on follow-up question prompts.
- Fixed an `end_turn` channel bug across Pi, ACP, and Claude Code where queued live settings were checked while the turn was still marked active, causing newly selected models to miss the next turn.
- Fixed ACP pending reasoning-effort values being dropped before delivery and guarded late Claude `system/init` events from overwriting freshly applied live models.
- Fixed Grok Build sessions hanging on foreign Windows MCP initialization, `search_tool` startup deadlocks, headless permission prompts, and slow model-catalog retries.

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
