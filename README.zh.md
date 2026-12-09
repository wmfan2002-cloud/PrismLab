<div align="center">

<a href="https://prismlab.wmxs.tech/">
  <img src="./logo/refined/png/app-256.png" width="88" height="88" alt="PrismLab 图标" />
</a>

# PrismLab

### 本地优先的多 Agent 协作工作台

**在一个高速工作台里统一调度 Claude Code、Codex、OpenCode、Pi、DeepSeek Harness、Grok Build、Gemini CLI 等 20+ 编程智能体——任务自动派发、结果自动回流、API 渠道一站管理、科研与工程工具开箱即用。**

[![版本](https://img.shields.io/github/v/release/wmfan2002-cloud/PrismLab?color=3b82f6&label=release&style=flat-square)](https://github.com/wmfan2002-cloud/PrismLab/releases)
[![开源协议: MIT](https://img.shields.io/badge/license-MIT-10b981?style=flat-square)](./LICENSE)
[![支持平台](https://img.shields.io/badge/platform-Windows%20x64%20%7C%20Linux%20x64%20%7C%20macOS%20ARM64%20%2B%20Intel-6366f1?style=flat-square)](https://github.com/wmfan2002-cloud/PrismLab/releases/latest)
[![技术栈](https://img.shields.io/badge/built%20with-Rust%20%2B%20Tauri%202%20%2B%20React-f97316?style=flat-square)](https://tauri.app/)
[![官方网站](https://img.shields.io/badge/website-prismlab.wmxs.tech-0ea5e9?style=flat-square)](https://prismlab.wmxs.tech/)

[English](./README.md) · **简体中文** · [更新日志](./CHANGELOG.md)

**[官方网站](https://prismlab.wmxs.tech/) · [下载安装包](https://github.com/wmfan2002-cloud/PrismLab/releases/latest) · [核心特性](#核心特性) · [支持矩阵](#支持的-agent) · [源码构建](#源码构建) · [后续规划](#后续规划)**

</div>

---

## 核心特性

传统 AI 编程工具要么让你在多个终端窗口之间来回复制粘贴，要么把你绑定在单一厂商的模型与运行时里。**PrismLab** 让任意本地项目目录变成一个高效的多 Agent 协作实验室——复用你本机已有的编程智能体与订阅，不转售 Token，也不污染你的项目文件夹。

- **Agent 与角色完全解耦** — 任意正式接入的 Agent 既可以担任**主控（规划、拆解、验收）**，也可以担任**执行者（独立原生会话并行干活）**。同一对话内可随时无弹窗切换主控、模型与思考深度，同一助手还可同时并行处理多个任务。
- **消息与结果自动回流闭环** — 主控派发任务后，执行者的产物、报错与提问会自动回到主控，无需人工搬运上下文；执行者提问时你也可以随时抢先代答。支持**自动模式（YOLO / 免审批）**与**精细模式（执行前审批）**一键切换。
- **统一 API 渠道与逐模型思考档位** — 既可直接沿用各 Agent 原生登录与配置，也可在工作台集中管理 OpenAI / Anthropic / Gemini 兼容渠道（支持差异预览、备份恢复、漂移保护与本机 Magpie 一键导入）。自动探测上游模型能力，支持按模型自定义思考等级，并放开现代 Claude Code 全模型的 `ultracode` 与 Fast 模式。
- **内置科研与工程工具套件** — 集成工作区文件浏览、全文检索（`Ctrl+Shift+F`）与 Git Diff 检视器；内置 **PDF 证据阅读器**（支持 `bbox` 选区、锚定评论与 KaTeX 公式）、离线 **Draw.io / Mermaid 画板**，以及支持 12 项自动化工具的 **内置 Chromium/Edge 浏览器**。
- **本地优先隐私与工作区零污染** — API 密钥、OAuth 凭据、SQLite 状态与工作区独占锁全部存放在用户私有目录，绝不写入项目文件夹、提示词、日志或诊断导出包。
- **Rust 原生性能与安全边界** — 基于 6 Crate Rust 内核、多路复用 SSE 推送、严格 CSP（零内联样式）与轻量 Tauri 2 桌面壳构建，内置支持 SHA-256 完整性校验的应用内更新器。

---

## 支持的 Agent

PrismLab 通过原生适配器、ACP 与 MCP 桥接直接驱动你电脑上已安装的外部编程智能体，并提供应用内自动发现、安装指引与实时配置检查：

| 分类 | 支持列表 |
| --- | --- |
| **核心原生与双角色协作** | **Claude Code**、**Codex CLI**、**OpenCode**、**Pi**、**OMP (oh-my-pi)**、**Kimi Code**、**Qwen Code** |
| **扩展 ACP / CLI 生态** | **DeepSeek Harness (`dsh`)**、**Grok Build**、**Gemini CLI**、**GitHub Copilot CLI**、**Droid**、**CodeBuddy**、**Amp**、**Cline**、**Kilo Code**、**Mistral Vibe**、**Hermes Agent**、**Antigravity**、**MiniMax Code**、**MiMo Code**、**Command Code**、**Snow CLI** |
| **自定义扩展** | 支持通过 `agents.d` 配置文件接入自定义 CLI / ACP Agent |

> **说明**：PrismLab 不锁定外部 Agent 版本。请按各工具官方文档在本机安装与登录，或在 **设置 → API 渠道** 中接入自定义接口。

---

## 亮点功能一览

- **同项目多对话协作**：同一项目目录可同时开启多组独立团队，任务、审批、预算与会话互不串用，并通过版本化资料显式交接成果。
- **`@` 点名派工与精准行段引用**：在输入框输入 `@` 点名指定成员干活，或从右侧文件阅读器直接引用准确文件路径与代码行段。
- **按需加载的 Skills 与 MCP 资源库**：按任务相关性自动选择并注入核心 Skill 与获准 MCP 工具，避免全量工具撑爆上下文。
- **渐进光谱思考滑块与可选视觉特效**：5 档发光光谱思考滑块（柔灰 → 冰蓝 → 青蓝 → 靛紫 → 洋红棱镜 → 炽金极光），内置 4 套主题与可选输入框皮肤、工作活跃轨迹、侧栏流光与 3D 进度粒子球。
- **任务中心、团队预设与自动化**：统一查看全局计划、运行进程资源、Token/费用护栏、可复用团队模板与定时检查任务。
- **内置在线更新与更新日志**：默认通过 `https://prismlab.wmxs.tech/updates/latest.json` 静默检查更新，支持应用内进度下载 + SHA-256 校验 + 打开安装包，以及完整历史版本更新日志查阅。

---

## 下载与快速上手

### Windows 桌面端（x64）

下载最新独立安装包（**v0.2.13** — 已静态链接运行库，无需额外安装 VC++ Redistributable）：

- **官方高速镜像下载：** [PrismLab_0.2.13_x64-setup.exe](https://prismlab.wmxs.tech/releases/PrismLab_0.2.13_x64-setup.exe)
- **GitHub Releases：** [最新版本与 SHA256SUMS](https://github.com/wmfan2002-cloud/PrismLab/releases/latest)
- **官方网站：** [https://prismlab.wmxs.tech/](https://prismlab.wmxs.tech/)

### Linux 桌面端与 CLI 版（x86_64，Ubuntu 22.04+ / Debian 12+ / GLIBC 2.34+）

- **Debian / Ubuntu 桌面安装包（`.deb`）：** [PrismLab_0.2.13_amd64.deb](https://prismlab.wmxs.tech/releases/PrismLab_0.2.13_amd64.deb)
  ```bash
  sudo apt install ./PrismLab_0.2.13_amd64.deb
  ```
- **跨发行版便携桌面端（`.AppImage`）：** [PrismLab_0.2.13_amd64.AppImage](https://prismlab.wmxs.tech/releases/PrismLab_0.2.13_amd64.AppImage)
  ```bash
  chmod +x PrismLab_0.2.13_amd64.AppImage && ./PrismLab_0.2.13_amd64.AppImage
  ```
- **CLI / 无头服务版（`.tar.gz`，适合 SSH 与科研服务器）：** [PrismLab_0.2.13_linux_x86_64-cli.tar.gz](https://prismlab.wmxs.tech/releases/PrismLab_0.2.13_linux_x86_64-cli.tar.gz)
  ```bash
  tar -xzf PrismLab_0.2.13_linux_x86_64-cli.tar.gz
  cd prismlab-0.2.13-linux-x86_64 && ./install.sh
  prismlab  # 在当前目录启动本地工作台（自动输出访问链接与 SSH 转发提示）
  ```

### macOS 桌面端（Apple Silicon 与 Intel）

按芯片架构下载未签名 `.dmg` 安装包（**v0.2.13**）：

- **Apple Silicon（M1 及更新芯片）：** [PrismLab_0.2.13_aarch64.dmg](https://prismlab.wmxs.tech/releases/PrismLab_0.2.13_aarch64.dmg)
- **Intel：** [PrismLab_0.2.13_x86_64.dmg](https://prismlab.wmxs.tech/releases/PrismLab_0.2.13_x86_64.dmg)

打开 DMG 后，将 **PrismLab** 拖入“应用程序”文件夹。安装包通过 App Store 以外的方式分发，未使用 Apple Developer ID 签名，也未经公证。在 macOS 15+ 上，请先尝试启动一次 **PrismLab** 并关闭 Gatekeeper 提示，随后前往 **系统设置 → 隐私与安全性** 点击 **仍要打开**（也可在终端运行 `xattr -dr com.apple.quarantine /Applications/PrismLab.app`）。每次发布均附带 `SHA256SUMS.txt` 供校验。

### 三步开始使用

1. **安装并打开 PrismLab**，选择任意本地项目目录（不强制要求 Git 仓库）。
2. **选择主控与协作团队**：自动检测本机已安装的编程 Agent；可直接沿用原生登录，或在 **设置 → API 渠道** 配置自定义接口。
3. **输入目标即可推进**：选择 **自动** 或 **精细** 模式、选定模型与思考档位，主控将自动拆分计划、并行派工并汇总验收结果。

---

## 源码构建

### 环境要求

- **Rust** `1.90.0+`（`rustup`）
- **Node.js** `22+` 与 `npm`
- **PowerShell 7**（可选，用于 Windows 统一本地检查脚本）

### 构建后端与 Web 工作台

```bash
# 构建 Rust 协作服务与 MCP 桥接程序
cargo build --workspace --bins --lib --locked

# 安装前端依赖并构建生产资源
npm --prefix web ci
npm --prefix web run build
```

在 Windows 上直接启动本地 Web 工作台：

```powershell
pwsh -NoProfile -File ./scripts/start-web.ps1
```

### 打包 Tauri 2 桌面安装包（Windows x64）

```bash
npm --prefix desktop ci
npm --prefix desktop run bundle
```

生成更新清单（`latest.json`、`changelog.json`、`SHA256SUMS.txt`）：

```bash
npm --prefix desktop run manifest -- --changelog-file ../CHANGELOG.md
```

### 构建 macOS `.dmg`

macOS 环境前置要求：**Xcode 命令行工具**（`xcode-select --install`）、**Rust `1.90.0`**（`rustup toolchain install 1.90.0`）以及 **Node.js `22+`**。

预取锁定 Rust 依赖、安装 Web 与桌面端依赖，并为当前 Mac 的原生架构打包：

```bash
cargo fetch --locked
cargo fetch --manifest-path desktop/src-tauri/Cargo.toml --locked
npm --prefix web ci
npm --prefix desktop ci
npm --prefix desktop run bundle:macos
```

（Tauri 2 在 macOS 上会自动合并 `src-tauri/tauri.macos.conf.json`，因此也可直接运行 `npm --prefix desktop run bundle`。）

统一发布工作流会在对应架构的 GitHub runner 上同时构建 Windows x64、Linux x86_64 与 macOS（Apple Silicon / Intel）安装包，并生成草稿 Release 供同步官方镜像后正式发布。目前未配置 Developer ID 签名与 Apple 公证。

---

## 项目架构

| 模块 | 职责说明 |
| --- | --- |
| `crates/prismlab-domain` | 任务、修订、运行、验收与会话身份等领域模型 |
| `crates/prismlab-runtime` | 原生 Agent 协议驱动、思考档位映射与受管子进程传输 |
| `crates/prismlab-application` | 任务命令事务、SQLite 持久化、收发件箱投递 |
| `crates/prismlab-host` | 私有工作区锁、多轮原生通道、API 渠道与原生配置写入器、MCP 客户端 |
| `crates/prismlab-collaboration` | 项目与多对话注册表、多 Agent 调度器、轮次与故障恢复 |
| `crates/prismlab-web` | 回环认证 HTTP/SSE 服务、内置 CDP 浏览器、PDF 证据服务与 stdio MCP 桥（`prismlab-bridge`） |
| `web/` | React 19 + TypeScript + Vite 前端工作台（严格 CSP、零内联样式） |
| `desktop/` | Tauri 2 原生桌面壳（系统托盘、原生拖拽、任务栏进度、窗口记忆） |

---

## 后续规划

- [ ] **多语言国际化（i18n）支持** — 全面支持界面多语言切换，首批覆盖 **English / 简体中文**，并建立可扩展的语言包机制方便社区贡献更多语言。
- [x] **Linux 桌面与 CLI 正式发行** — 已上线 x86_64 `.deb`、`.AppImage` 与独立 CLI 服务包（`.tar.gz`，GLIBC 2.34+）。
- [x] **macOS 桌面端正式发行** — 已上线 Apple Silicon（`aarch64`）与 Intel（`x86_64`）原生 `.dmg` 安装包。
- [ ] **更丰富的 ACP / MCP 生态与领域研究模板** — 持续扩展科研调研、文献综述、实验台账与工程审查工作流包。
- [ ] **可选远程工作区与算力桥接** — 支持本地多 Agent 团队无缝衔接远程 Linux / GPU 服务器执行实验。
- [ ] **移动端伴侣应用** — 随时查看多 Agent 协作进度并完成关键审批确认。

---

## 参与贡献与安全反馈

欢迎通过以下方式参与 PrismLab 开源共建：

- **贡献指南**：提交 PR 前请查阅 [CONTRIBUTING.md](./CONTRIBUTING.md)。
- **讨论区与交流**：欢迎在 [GitHub Discussions](https://github.com/wmfan2002-cloud/PrismLab/discussions) 分享多 Agent 工作流或提出建议。
- **问题反馈**：通过 [GitHub Issues](https://github.com/wmfan2002-cloud/PrismLab/issues) 提交 Bug 或功能需求。
- **安全漏洞披露**：请遵循 [SECURITY.md](./SECURITY.md) 通过私密安全通道报告，勿在公开 Issue 披露。

```bash
cargo test --workspace
npm --prefix web run build
```

---

## 社区

- [LINUX DO](https://linux.do/)：欢迎在社区交流使用体验、反馈问题与提出改进建议。

---

## 开源协议

PrismLab 基于 [MIT 协议](./LICENSE) 开源。
第三方依赖许可声明详见 [THIRD_PARTY_NOTICES.md](./THIRD_PARTY_NOTICES.md) 与 [`docs/licenses/`](./docs/licenses/) 目录。
