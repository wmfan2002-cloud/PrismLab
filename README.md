<div align="center">

<a href="https://prismlab.wmxs.tech/">
  <img src="./logo/refined/png/app-256.png" width="88" height="88" alt="PrismLab Logo" />
</a>

# PrismLab

### The Local-First Multi-Agent Collaboration Workbench

**Orchestrate Claude Code, Codex, OpenCode, Pi, DeepSeek Harness, Grok Build, Gemini CLI, and 20+ coding agents in one fast workspace — with automatic result return, unified API channels, and built-in research tools.**

[![Release](https://img.shields.io/github/v/release/wmfan2002-cloud/PrismLab?color=3b82f6&label=release&style=flat-square)](https://github.com/wmfan2002-cloud/PrismLab/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-10b981?style=flat-square)](./LICENSE)
[![Platform](https://img.shields.io/badge/platform-Windows%20x64%20%7C%20Linux%20x64-6366f1?style=flat-square)](https://github.com/wmfan2002-cloud/PrismLab/releases/latest)
[![Built with](https://img.shields.io/badge/built%20with-Rust%20%2B%20Tauri%202%20%2B%20React-f97316?style=flat-square)](https://tauri.app/)
[![Website](https://img.shields.io/badge/website-prismlab.wmxs.tech-0ea5e9?style=flat-square)](https://prismlab.wmxs.tech/)

**English** · [简体中文](./README.zh.md) · [Changelog](./CHANGELOG.md)

**[Official Website](https://prismlab.wmxs.tech/) · [Download](https://github.com/wmfan2002-cloud/PrismLab/releases/latest) · [Features](#why-prismlab) · [Supported Agents](#supported-agents) · [Build from Source](#build-from-source) · [Roadmap](#roadmap)**

</div>

---

## Why PrismLab

Most AI coding tools force you to either juggle multiple terminals by hand or lock into a single vendor's agent. **PrismLab** turns any local project directory into a structured multi-agent lab where your existing coding agents collaborate directly — without copy-pasting messages, without reselling tokens, and without polluting your workspace.

- **Role-Decoupled Multi-Agent Teams** — Any supported agent can serve as the **Coordinator** (planning, delegating, reviewing) or as a **Worker** (executing tasks in parallel native sessions). Mix and match agents, models, and reasoning levels per conversation or per task.
- **Closed-Loop Result Return** — Delegated tasks run in isolated native sessions, and results, errors, questions, and artifacts flow back automatically to the coordinator. You can step in to answer a worker's question, revise requirements mid-flight, or switch seamlessly between **Auto (YOLO/bypass)** and **Fine (pre-execution approval)** modes.
- **Unified API Channels & Per-Model Reasoning Controls** — Keep your native subscriptions and logins, or configure custom OpenAI / Anthropic / Gemini-compatible channels with backup, diff preview, drift detection, and local Magpie import. Automatically inspects upstream model capabilities and lets you customize per-model reasoning efforts (including universal `ultracode` & Fast mode on modern Claude Code).
- **Built-in Research & Engineering Workbench** — Inspect code, diffs, and Git history; read PDFs with page/region (`bbox`) evidence anchoring and KaTeX; sketch architecture diagrams in the offline **Draw.io & Mermaid Studio**; and let agents drive the sandboxed **Built-in Chromium/Edge Browser** over CDP.
- **Local-First Privacy & Zero Workspace Pollution** — API keys, OAuth tokens, SQLite state, and workspace ownership locks live strictly in private local directories — never inside your project folder, prompts, logs, or diagnostic exports.
- **Native Rust Performance** — Powered by a 6-crate Rust core, multiplexed SSE push streams, strict CSP (zero inline styles), and a lightweight Tauri 2 desktop shell with SHA-256 verified in-app updates.

---

## Supported Agents

PrismLab drives the coding agents already installed on your machine through native adapters, ACP, and MCP bridges — and provides in-app discovery, install guides, and live configuration inspection:

| Category | Agents |
| --- | --- |
| **Core Native & Dual-Role** | **Claude Code**, **Codex CLI**, **OpenCode**, **Pi**, **OMP (oh-my-pi)**, **Kimi Code**, **Qwen Code** |
| **Extended ACP / CLI Ecosystem** | **DeepSeek Harness (`dsh`)**, **Grok Build**, **Gemini CLI**, **GitHub Copilot CLI**, **Droid**, **CodeBuddy**, **Amp**, **Cline**, **Kilo Code**, **Mistral Vibe**, **Hermes Agent**, **Antigravity**, **MiniMax Code**, **MiMo Code**, **Command Code**, **Snow CLI** |
| **Custom Agents** | Register your own CLI / ACP runtimes via `agents.d` descriptors |

> **Note:** PrismLab does not bundle or lock external agent versions. Install and sign in to your preferred agents natively, or attach custom API channels inside **Settings → API Channels**.

---

## Key Capabilities

- **Multi-Conversation Workspaces**: Run multiple independent coordinator/worker teams inside the same project folder with isolated tasks, approvals, budgets, and explicit versioned artifact handoffs.
- **Smart `@` Delegation & File Citations**: Mention `@Agent` to route work to specific teammates, or cite exact workspace files and line ranges directly from the side reader.
- **On-Demand Skills & MCP Resource Library**: Curated skills and approved MCP servers load selectively per task instead of bloating every session's context window.
- **Progressive Reasoning Spectrum & Customizable Visuals**: Luminous 5-stage effort slider (`off` → `low` → `medium` → `high` → `xhigh` → `max` / `ultracode`), 4 light/dark themes, and opt-in visual FX (Composer Skins, Activity Trails, Sidebar Beams, 3D Progress Orb).
- **Task Center, Automations & Team Presets**: Track plans, active runs, token/cost guardrails, reusable team templates, and scheduled checks from a single view.
- **Built-In Update Checker**: Quiet background checks against `https://prismlab.wmxs.tech/updates/latest.json`, with in-app SHA-256 verified downloads and full version changelog viewing.

---

## Download & Quick Start

### Windows Desktop App (x64)

Download the latest standalone installer (**v0.2.12** — statically linked, no separate VC++ Redistributable required):

- **Official Mirror (Fast Direct Download):** [PrismLab_0.2.12_x64-setup.exe](https://prismlab.wmxs.tech/releases/PrismLab_0.2.12_x64-setup.exe) (`28.9 MB`)
- **GitHub Releases:** [Latest Release & SHA256SUMS](https://github.com/wmfan2002-cloud/PrismLab/releases/latest)
- **Product Homepage:** [https://prismlab.wmxs.tech/](https://prismlab.wmxs.tech/)

### Linux Desktop & CLI (x86_64, Ubuntu 22.04+ / Debian 12+ / GLIBC 2.34+)

- **Debian / Ubuntu Desktop (`.deb`):** [PrismLab_0.2.12_amd64.deb](https://prismlab.wmxs.tech/releases/PrismLab_0.2.12_amd64.deb) (`38.3 MB`)
  ```bash
  sudo apt install ./PrismLab_0.2.12_amd64.deb
  ```
- **Portable Desktop (`.AppImage`):** [PrismLab_0.2.12_amd64.AppImage](https://prismlab.wmxs.tech/releases/PrismLab_0.2.12_amd64.AppImage) (`113.2 MB`)
  ```bash
  chmod +x PrismLab_0.2.12_amd64.AppImage && ./PrismLab_0.2.12_amd64.AppImage
  ```
- **CLI / Headless Server Workbench (`.tar.gz` — ideal for SSH & Linux servers):** [PrismLab_0.2.12_linux_x86_64-cli.tar.gz](https://prismlab.wmxs.tech/releases/PrismLab_0.2.12_linux_x86_64-cli.tar.gz) (`27.7 MB`)
  ```bash
  tar -xzf PrismLab_0.2.12_linux_x86_64-cli.tar.gz
  cd prismlab-0.2.12-linux-x86_64 && ./install.sh
  prismlab # starts the local workbench in the current directory (or pass --port / workspace path)
  ```

### macOS Desktop App (Apple Silicon & Intel)

Native unsigned `.dmg` packaging for both Apple Silicon and Intel is merged on `main` and ships starting with the next release alongside Windows x64 and Linux x86_64 via the unified release workflow:

- **Apple Silicon (M1 and newer):** `PrismLab_<version>_aarch64.dmg`
- **Intel:** `PrismLab_<version>_x86_64.dmg`

Open the DMG and drag **PrismLab** into **Applications**. These builds are distributed outside the App Store and are not signed with an Apple Developer ID or notarized. On macOS 15+, attempt to launch **PrismLab** once, dismiss the Gatekeeper alert, then open **System Settings → Privacy & Security** and click **Open Anyway** (alternatively, run `xattr -dr com.apple.quarantine /Applications/PrismLab.app` in Terminal). `SHA256SUMS.txt` is published with every release for verification.

### Get Started in 3 Steps

1. **Install & Launch PrismLab** and pick any local project directory (no Git initialization required).
2. **Pick Your Coordinator & Team**: PrismLab automatically detects locally installed coding agents. Use your existing native logins or add custom API channels in **Settings → API Channels**.
3. **Describe Your Goal**: Choose **Auto** or **Fine** approval mode, set a model and reasoning effort, and let your coordinator plan, delegate, and synthesize results.

---

## Build from Source

### Prerequisites

- **Rust** `1.90.0+` (`rustup`)
- **Node.js** `22+` & `npm`
- **PowerShell 7** (optional, for unified local check scripts on Windows)

### Build Core Backend & Web Workbench

```bash
# Build Rust backend service and MCP bridge
cargo build --workspace --bins --lib --locked

# Install frontend dependencies and build Web UI
npm --prefix web ci
npm --prefix web run build
```

Run the local Web workbench directly on Windows:

```powershell
pwsh -NoProfile -File ./scripts/start-web.ps1
```

### Build Tauri 2 Desktop Installer (Windows x64)

```bash
npm --prefix desktop ci
npm --prefix desktop run bundle
```

Generate update manifests (`latest.json`, `changelog.json`, `SHA256SUMS.txt`):

```bash
npm --prefix desktop run manifest -- --changelog-file ../CHANGELOG.md
```

### Build macOS `.dmg`

Prerequisites on macOS: **Xcode Command Line Tools** (`xcode-select --install`), **Rust `1.90.0`** (`rustup toolchain install 1.90.0`), and **Node.js `22+`**.

Fetch locked Rust dependencies, install Web and desktop npm dependencies, and build for your Mac's native architecture:

```bash
cargo fetch --locked
cargo fetch --manifest-path desktop/src-tauri/Cargo.toml --locked
npm --prefix web ci
npm --prefix desktop ci
npm --prefix desktop run bundle:macos
```

(`npm --prefix desktop run bundle` also works on macOS because Tauri 2 automatically loads `src-tauri/tauri.macos.conf.json`.)

The unified release workflow builds Windows x64, Linux x86_64, and macOS (Apple Silicon and Intel) packages on matching GitHub-hosted runners and creates a draft release for mirror verification before publication. Developer ID signing and Apple notarization are not configured.

---

## Architecture

| Module | Responsibility |
| --- | --- |
| `crates/prismlab-domain` | Domain types for tasks, revisions, runs, approvals, and session identity |
| `crates/prismlab-runtime` | Native agent protocol drivers, reasoning effort mapping, and managed child processes |
| `crates/prismlab-application` | Transactional task commands, SQLite persistence, inbox/outbox delivery |
| `crates/prismlab-host` | Private workspace leases, multi-turn native channels, API channel store & native config writers, MCP client |
| `crates/prismlab-collaboration` | Project & conversation registry, multi-agent scheduler, turns, messages, and recovery |
| `crates/prismlab-web` | Authenticated loopback HTTP/SSE service, CDP built-in browser, PDF evidence helper, and stdio MCP bridge (`prismlab-bridge`) |
| `web/` | React 19 + TypeScript + Vite workbench UI (strict CSP, zero inline styles) |
| `desktop/` | Tauri 2 native desktop shell (tray icon, native file drag-and-drop, taskbar progress, window persistence) |

---

## Roadmap

- [ ] **Multi-Language (i18n) Support** — Full UI internationalization starting with **English** and **Simplified Chinese**, plus an extensible locale pack architecture for community translations.
- [x] **Linux Desktop & CLI Releases** — Native x86_64 `.deb`, `.AppImage`, and standalone CLI server tarball (`.tar.gz`, GLIBC 2.34+) shipped alongside Windows x64.
- [ ] **macOS Desktop Releases** — Unsigned Apple Silicon and Intel `.dmg` support is merged on `main` and ships starting with the next release alongside Windows x64 and Linux x86_64.
- [ ] **Deeper ACP / MCP Ecosystem & Workflow Packs** — Expanded domain templates for scientific research, literature review, experiment ledgers, and engineering reviews.
- [ ] **Optional Remote Workspace & Compute Bridges** — Connect local PrismLab teams to remote GPU/Linux servers cleanly.
- [ ] **Mobile Companion** — Monitor running multi-agent sessions and approve actions on the go.

---

## Contributing & Security

Issues, bug reports, feature ideas, and focused pull requests are welcome!

- **Contributing Guide**: Read [CONTRIBUTING.md](./CONTRIBUTING.md) before opening a pull request.
- **Discussions & Ideas**: Share workflows or ask questions in [GitHub Discussions](https://github.com/wmfan2002-cloud/PrismLab/discussions).
- **Bug Reports**: File issues via [GitHub Issues](https://github.com/wmfan2002-cloud/PrismLab/issues).
- **Security Policy**: Report vulnerabilities privately following [SECURITY.md](./SECURITY.md).

```bash
cargo test --workspace
npm --prefix web run build
```

---

## Community

- [LINUX DO](https://linux.do/): Welcome to share your experience, report issues, and suggest improvements.

---

## License

PrismLab is open-source software licensed under the [MIT License](./LICENSE).
See [THIRD_PARTY_NOTICES.md](./THIRD_PARTY_NOTICES.md) and [`docs/licenses/`](./docs/licenses/) for third-party dependency license texts.
