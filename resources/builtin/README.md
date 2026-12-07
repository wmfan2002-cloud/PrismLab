# 内置技能与 MCP 模板

这个目录在编译时整体嵌入 `prismlab-host`（`crates/prismlab-host/build.rs`），运行时由 `builtin_resources` 模块读取。技能由 Lab 按任务选择并注入完整核心正文，也可通过 `lab_resources` 查找、`lab_skill` 按需读取。MCP 模板要由用户在资源库里“添加”成自己的定义并允许按需使用后才会被启动。

## 目录结构

```
skills/
  titles.json            每个技能的中文标题与摘要（键为 <pack>/<folder>），用于界面展示和中文检索
  <pack>/
    LICENSE              来源仓库的许可全文
    pack.json            来源地址、提交、版权行、分类、收录的技能与未收录文件数
    <folder>/SKILL.md    技能正文（带 name、description 的 frontmatter），以及它引用的其他文本文件
mcp/
  catalog.json           MCP 模板：名称、说明、分类、启动方式（固定版本）、所需密钥的字段名、数据去向
```

技能标识为 `builtin-<pack>-<folder>`。同一个包里的技能可以用 `../<兄弟目录>/…` 引用彼此的文件（CCFA 的公共规范就是这样引用的），`lab_skill` 的 `file` 参数支持这种路径，但不能越出所在的包。

## 当前收录

94 个技能，13 个包，全部为 MIT 许可：

| 包 | 分类 | 技能数 | 来源 |
| --- | --- | --- | --- |
| `ccfa` | 科研全流程 | 18 | mikubaka88/CCFA-Skills |
| `research-writing` | 论文写作 | 19 | Norman-bury/research-writing-skill |
| `paper-writing` | 论文写作 | 1 | Master-cai/Research-Paper-Writing-Skills |
| `paper-skills` | 论文写作 | 2 | lishix520/academic-paper-skills |
| `anti-defensive` | 论文写作 | 2 | Adkid-Zephyr/anti-defensive-writing-Skill |
| `paper-review` | 论文评审 | 1 | jam-cc/paper-review.skill |
| `figure-prompt` | 科研绘图 | 2 | LigphiDonk/academic-figure-generator |
| `hermes-dev` | 软件开发 | 11 | NousResearch/hermes-agent |
| `hermes-research` | 文献与研究 | 4 | NousResearch/hermes-agent |
| `hermes-ml` | 机器学习工程 | 23 | NousResearch/hermes-agent（多数由 Orchestra Research 撰写） |
| `open-science` | 数据分析与计算 | 7 | ai4s-research/open-science |
| `pocock-skills` | 软件开发 | 3 | mattpocock/skills（取自 rovai-ai 随附的改编版本） |
| `rovai` | 软件开发 | 1 | murray17/rovai-ai |

42 个 MCP 模板。原有 32 项的包名、版本与启动方式于 2026-11-12 从 npm、PyPI 和各远程地址核对后固定：文档检索（Context7、DeepWiki、Microsoft Learn）、网页与搜索（Fetch、DuckDuckGo、Tavily、Exa、Brave、Firecrawl、SearXNG）、科研文献（arXiv、Paper Search、Semantic Scholar、Zotero）、文档处理（MarkItDown、Docling、Pandoc）、数据（Excel、Jupyter）、机器学习（Hugging Face）、图表（AntV Chart、draw.io）、浏览器（Playwright、Chrome DevTools）、开发工具（Git、GitHub、Repomix、Figma）、知识库（Notion）、记忆与思考（Memory、Sequential Thinking、Time）。模板本身不含任何密钥；需要密钥的模板只列出字段名，由用户添加时填写。本地程序在当前项目目录里启动，所以模板参数里的 `.` 指项目目录。

2026-12-04 增补 10 项官方模板：Filesystem、Linear、Sentry、Atlassian、Supabase、Stripe、Vercel、Neon、Cloudflare Docs、Figma Desktop。候选来自 `repo/magpie/internal/library/market.go`（提交 `151bc2ab4a9ae936b99f9ffe61adea21f0caf2ad`），地址、前置条件与许可按模板 `homepage` 指向的官方资料补核，中文说明独立编写。Filesystem 固定为 npm `2.4.1`，许可沿用上游 Apache-2.0/MIT 过渡说明；托管服务在 `license` 中列明服务条款或源码许可与托管条款的区别。

需要账号的远程服务在保存后逐服务完成 OAuth 授权；Linear、Stripe、Neon 也可按模板说明填写 `Authorization`。Figma Desktop 需在桌面应用的开发模式中启用 MCP 并打开设计文件，使用本机服务地址 `http://127.0.0.1:3845/mcp`。

## 全局路由与批量管理

`resource-routing.json` 中的 `skills_auto_routing` 默认开启，旧文件缺少该字段时也按开启读取。关闭后，内置和已确认的 Skills 仍可搜索、显式选用和读取正文，Lab 不再按任务自动选择它们。单项停用和导入安全审查继续生效。

- `PUT /api/v1/agent-config/resources/routing`：接受 `native_mcp_on_demand`、`skills_auto_routing` 中的一个或两个布尔值，未提供的开关保持原值；空请求返回 `400 invalid_input`。
- `PUT /api/v1/agent-config/resources/routing/batch`：用 `kind: "skill" | "mcp"`、`action: "enable" | "disable"` 和 `ids` 批量更新。MCP 必须是已保存的服务定义；全部校验通过后才一次写入。启用清单包含待审查 Skill 时整批返回 `403 confirmation_required`，先在对应 Skill 的审查入口确认后再重试。
- 恢复默认：发送 `{"kind":"skill","action":"reset_defaults"}`，清空 `skills_off` 并开启 `skills_auto_routing`。导入审查状态、`mcp_allowed` 和 `native_mcp_on_demand` 保持原值；`ids` 不参与整组恢复。

以上更新均返回与 `GET /api/v1/agent-config/resources/routing` 相同的完整路由对象。新任务按当前策略选择资源；已有 Run 继续沿用已冻结的资源清单和正文。

## 收录规则

- 只收录许可允许再分发的内容，并保留许可全文、版权行、来源地址和提交。`repo/skill/` 里采用 CC BY-NC 4.0 的两个集合，以及没有许可文件的三个集合，没有收录。
- 只收录文本文件。图片与 PDF 等二进制文件、超过 200 KiB 的文件、已发表论文的全文、上游项目整份文档的转储（`llms*.txt`）和集合自带的测试脚本不收录；每个包的 `pack.json` 记有未收录的文件数。
- 技能目录自带的 `LICENSE`、`NOTICE` 一并保留。
- 从 hermes-agent 挑选的技能只取与具体产品无关的部分；依赖 Hermes 自身工具或看板的、以及绕过模型安全限制一类的技能没有收录。部分技能的正文里仍会提到 Hermes 的工具名，Agent 需要换成自己的等价工具。
- 文本按来源原样收录（仅统一换行符），不改写内容。

## 增加或更新

1. 把技能目录放到 `skills/<pack>/<folder>/`，补上 `LICENSE` 与 `pack.json`。
2. 在 `titles.json` 里加上中文标题与摘要。上游描述多为英文，没有中文摘要时中文任务很难匹配到它。
3. 在 `THIRD_PARTY_NOTICES.md` 第 10 节登记来源。
4. 重新编译 `prismlab-host`。`build.rs` 会重新生成嵌入清单。

MCP 模板在 `mcp/catalog.json` 里增加一项，启动命令必须写明固定版本（`npx -y 包@版本`、`uvx 包==版本`），不使用 `latest`。
