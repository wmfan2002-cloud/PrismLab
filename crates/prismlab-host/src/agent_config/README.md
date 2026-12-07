# Agent 目录来源与维护

`builtin_catalog()` 按文件顺序合并两份 schema v1 数据，再校验重复 ID 与完整目录。当前内置 19 项，按主流优先级排列：`catalog.json` 保存第 1–12 项（Claude Code 至 DeepSeek Harness），`catalog-expanded.json` 保存第 13–19 项（CodeBuddy 至 Gemini CLI）。条目的能力与证据不随排序变化；完整状态见[内部兼容矩阵](../../../../docs/design/AGENT_COMPATIBILITY_MATRIX.md)。用户的 `agents.d` 扩展仍使用同一 schema，不依赖这两份文件的组织方式。

新增目录让未安装的 Agent 也能被找到、查看官方安装步骤和接入限制。原生程序已安装且用户确认准确入口后，已有启动 resolver 才能使用配方；目录读取不会安装程序、执行探测命令或改写原生配置。

## 2026-11-09 扩展记录（历史范围）

以下数量与名单记录当时的扩展；2026-12-04 当前内置名单及顺序以上述 19 项目录和兼容矩阵为准。

| 层级 | 数量 | 实际含义 |
| --- | ---: | --- |
| 原有目录 | 13 | 保留原ID，其中 Claude Code、Codex、OpenCode、Pi 有真实双角色证据；Antigravity 更新为当前原生CLI的实验配方 |
| ACP 与 Lab MCP 实验配方 | 12 | Amp、Qwen、Copilot、MiMo、Auggie、Junie、Kilo、Kiro、Mistral、Qoder、DeepSeek Harness、fast-agent；有源码或文档依据，未通过 PrismLab 真实 Agent 验收 |
| ACP 执行者实验配方 | 20 | 可发现和授权组装原生入口；Lab MCP 未接通或证据不足，不能作为主控 |
| 具体受限条目 | 5 | ZCode、Codebuff、Command Code、Continue、Zero；`control:null`，notice给出驱动或桥接缺口 |

新增项的8种能力均为 `unknown`，没有 `test` 证据，只支持自动模式。2026-11-10 为 Qwen、Copilot 增加原生渠道写入器，其协作状态仍是实验性；其余扩展项保持 `config_writer:none`。`control` 描述待实测的启动机制，不能提升为真实集成结论。`lab_tools` 与 `resume` 独立：Qwen、Copilot、MiMo、Cline、Cursor、Kilo、Kiro、Mistral 配置 `acp_load`，DSH 配置无回放的 `acp_resume`；Auggie、Junie、Qoder 即使有实验性 Lab 工具路径，也暂不提供精确恢复。

ACP 配方与 agents.d 自定义条目可声明 `lab_tools: shell_cli`（2026-11-13）：Agent 在自己的 shell 中运行 `PRISMLAB_CLI`（随附的桥程序）调用 Lab 工具，可担任实验性主控与执行者；本次运行的令牌只在 Agent 进程环境中，其运行的命令会继承。2026-11-14 为 Cursor、Devin 增加这一实验配方，其他原有执行者条目按各自配方保留。改用 Shell CLI 桥须重新确认启动；真实派工、提交与回流证据按运行时和实际版本登记。

每条 Shell CLI 逻辑调用先选择并保留一个 `--request-id`，重试沿用该编号。桥的接受回执与任务完成分开；结果未知时用原编号核对。宿主在每轮提示中附上桥使用方法，普通原生会话无需另装全局 Skill。

## 原生渠道配置

在设置中选择 Agent、选择 API 渠道和模型，预览文件与字段差异后确认。九种写入器使用同一原值备份、版本核对、外部修改检测和恢复流程。渠道保存与本机写入是两个操作；直接沿用原配置仍可用。

渠道的 **更多设置 → 添加请求头** 可保存字面 `User-Agent` 等额外头，值只在本机私有配置中保存，列表与写入预览显示掩码。旧调用省略 `headers` 时保留原值；逐项 keep/set/clear 后按有效内容判断渠道版本，普通渠道默认无额外头。协议、传输及当前所选认证头由原入口负责。

原生写入载体为 Claude 的 `env.ANTHROPIC_CUSTOM_HEADERS`、Codex 的 `model_providers.prismlab.http_headers`、OpenCode v1 的 `provider.prismlab.options.headers`、Pi 的 `providers.prismlab.headers` 和现代 Kimi 的 `providers.prismlab.custom_headers`。Pi 的值沿用字面量转义；OpenCode `{env:…}`／`{file:…}` 不能作为字面值写入。旧 Kimi、OpenCode v2 与当前 Qwen／CodeBuddy／Copilot／Droid 的额外头适配保持明确阻断，空头的原使用方式继续有效。未写过的原生头不因空渠道被删除，移除 Lab 头恢复该字段首次写入前的值；漂移仍先核对。

私有渠道首次保存非空头升schema2，之前在 `backups` 留存配套 channels／applied／checks 与最后发布的manifest。失败预备不冻结基线，只有实际schema2提交才冻结；旧reader不能继续读取新值。详细恢复顺序见[Web渠道契约](../../../../docs/architecture/WEB_CONTRACTS.md#用户级-agent-渠道与连通检查)。

`NativeHeaderSecrets` 是原生启动的内存脱敏输入。管理渠道通过 `applied_header_secrets` 核对准确主／副目标、当前渠道版本、待写事务和字段漂移；头字段在无变化写入未取得所有权时也直接比对。沿用原生配置通过 `native_header_secrets_from_read` 消费准确目标的已读字节，不另外寻找配置、认证或环境值。对象仅提供范围核对和完整性元数据，Debug 全掩码，无序列化或公开原值入口；host 消费非空头值时包含短值，Pi 包含原转义文本与实际字面值。动态表达式、未知选择／格式和超限保留准确缺口。

| Agent | 原生目标 | 可写协议 |
| --- | --- | --- |
| Claude Code | `settings.json` | Anthropic Messages，x-api-key 或 Bearer |
| Codex | `config.toml` | OpenAI Responses，Bearer 或无认证 |
| OpenCode | `opencode.jsonc` / `opencode.json` / `config.json` | v1 `provider` 格式，Anthropic Messages、Responses、Chat Completions |
| Pi | `settings.json` 与 `models.json` | Anthropic Messages、Responses、Chat Completions |
| Kimi Code / Kimi CLI | `config.toml` | Chat Completions，Bearer |
| Qwen Code | `settings.json` | Chat Completions，Bearer |
| CodeBuddy | `settings.json` 与 `models.json` | Chat Completions、Responses，Bearer |
| Copilot CLI | `settings.json` 与 `providers.json` | Anthropic Messages（x-api-key/Bearer/无认证）、Responses 与 Chat Completions（Bearer/无认证） |
| Droid | `.factory/settings.json` | Anthropic Messages（x-api-key/Bearer/无认证）、Responses 与 Chat Completions（Bearer/无认证） |

OpenCode/Pi 的 Anthropic 连接使用 x-api-key，OpenAI 连接使用 Bearer。启动器遵循各 Agent 的目录环境变量与已有文件优先级。OpenCode v2 `providers` 格式当前拒绝写入，继续沿用原生配置。Kimi 使用 `KIMI_CODE_HOME` / `.kimi-code` 优先，随后是旧 `KIMI_SHARE_DIR` / `.kimi`；现代 Kimi 模型声明 `tool_use`，旧 Python CLI 不写该字段。Kimi 自定义模型的初始 `max_context_size` 为 128000，数值在写入预览中显示。

Pi 的提供方文件先落盘、默认模型后落盘；恢复时先还原默认模型，再移除提供方。两个文件共享一个确认、备份与持久写入记录。第二步失败时只撤销仍与本次写入完全一致的第一步；崩溃留下部分写入时，配置页提供“预览撤销中断写入”，确认后恢复两个文件并将原操作登记为已中止。文件被其他程序修改时拒绝覆盖。恢复会逐文件还原原值，删除本次新建且已恢复为空的文件。Pi 密钥的 `!` / `$` 使用原生字面量转义，避免成为命令或环境变量表达式。

CodeBuddy 2.171.0 的 settings 根遵循 `CODEBUDDY_CONFIG_DIR`，models 根优先 `WORKBUDDY_CONFIG_DIR`，否则前者或 `~/.codebuddy`；两者可跨目录。模型 ID 保持上游原值，Chat 地址写完整 `/chat/completions`，Responses 写 base；`api` 分别为 `openai-completions` / `openai-responses`。模型文件为严格 JSON，兼容对象与根数组；非空 `availableModels` 才追加所选模型。字面密钥/地址含 `${变量}` 时明确拒绝，避免原生展开改变值。已知禁用自定义模型文件的环境或带 customization 的发行物不开放常规路径应用。

Copilot 1.0.101 的主文件为 `$COPILOT_HOME/settings.json`，副文件可由 `COPILOT_PROVIDERS_CONFIG` 独立指定。providers 文件严格 JSON，缺失和 null 数组均可添加；新提供方是 `prismlab`，模型 ID 保持原始值，选择 ID 为 `prismlab/<id>`。不修改 GitHub 登录。只管理本次新增的 provider/model 成员，恢复保留后加的其他条目；其他模型仍引用本次提供方时，先提示调整引用再移除提供方。

两个写入器复用上述双文件事务，私有记录固定主/副目标；切换目录不会覆盖旧目标。默认先写连接再切模型，恢复相反；失败可撤销仍等于本次写入的首个文件，混合状态需要用户确认撤销。CodeBuddy 项目模型/设置、环境模型覆盖，以及 Copilot 项目 model 覆盖时，不归为已采用用户层渠道。模型菜单分别读取准确主/副文件，保留各原生项目覆盖和过滤语义。此轮实现依据安装源码和公开合同，未运行新 CLI、协议探针或测试。

Droid 0.245.0 使用 `<FACTORY_HOME_OVERRIDE 或 home>/.factory/settings.json`，保留 JSONC 注释和未知字段；只写现代文件，不迁移旧 `config.json`。`customModels` 中每个自有模型使用稳定选择 ID `custom:prismlab/<原始ID>`，上游 `model` 保持原值，默认只写 `sessionDefaultSettings.model`。条目追加在原成员之后，按私有所有权记录切换与恢复；如果移除或改名会改变后来添加的原生模型自动编号，会明确阻断并提示为该原生模型设置固定 ID。密钥、协议、端点按渠道原值写入，不猜 token 限额、推理能力或网关路径；Anthropic Bearer 使用原生 `authMode`，无认证省略 `apiKey`，字面密钥含原生环境引用或示例占位值时拒绝。

Droid 模型菜单读取用户、同层 local、Git 根/子目录或无 Git 项目、环境指定 runtime 的现代设置，保留各文件的自动 ID 与模型覆盖；用户目标摘要只描述写入目标文件。旧 `config.json.custom_models` 没有本机消费证据，不作为有效候选。`settings.local.json`、项目/folder、`--settings` 或环境 runtime 覆盖会限制用户文件重启归属；组织远端及插件可锁定同 ID 模型，启动时仅凭用户文件与模型 ID 仍无法证明实际渠道，因此运行来源保留“待核对”，不显示为已采用 Lab 渠道。写入、恢复和原生选模可用，双角色协作继续保持实验性。依据见 [安装物合同](../../../../.workflow/.team/CFG4-2026-11-10-droid/source/CONTRACT.md) 与 [官方合同](../../../../.workflow/.team/CFG4-2026-11-10-droid/official/CONTRACT.md)；本轮没有执行 CLI、请求、测试或 GUI。

配置类型 `ConfigRuntime` 与执行驱动 `NativeRuntime` 分开。原有 `open/open_with_acl/open_with_targets` 和 Claude/Codex 方法调用继续可用；启动器通过 `open_with_target_files` 提供可跨目录的副文件位置。新增目标在使用时检查，单个可选 Agent 的配置不可读不会关闭其他 Agent 的渠道管理。

### 从本机连接设置打开渠道草稿

`AgentConfigService::native_channel_drafts` 从上述九类写入器已确定的主、副文件中提取公开端点、协议和模型，返回可编辑草稿。协议建议认证由表单提供，密钥由用户填写；保存仍走现有 `put_channel`，应用到原生 Agent 仍需字段预览与确认。

草稿按提供方、端点与协议合并模型。CodeBuddy 的完整 Chat 操作地址还原成渠道 base；Codex 的模型同时包括同一提供方的公开 profile 选择。未知协议、动态地址、嵌入认证信息的地址和尚未接入的 OpenCode v2 格式给出原因；损坏或不可读的源文件返回错误。草稿读取不访问认证库、环境密钥或第三方管理器。

`GET /api/v1/agent-config/native-drafts` 聚合已配置的九类写入器，返回 `{ items: NativeChannelDrafts[] }`，每项保留 `runtime`、来源路径、`drafts` 与 `notices`。草稿包含 `auth_observed` 与 `key_mask`，密钥仍由用户填写。单个配置无法读取时，该项返回空草稿及 `native_configuration_unreadable`，其他运行时继续可用。

### 检测并接入本机 Magpie

先调用 `GET /api/v1/agent-config/magpie/detect`，再以选定协议调用 `POST /api/v1/agent-config/magpie/import`：

```json
{"command_id":"import-magpie-responses","protocol":"openai-responses","name":"本机 Magpie"}
```

检测返回 `detected`、`running`、`config_dir`、`gateway_url`、`anthropic_base_url`、`openai_base_url`、`version`、`models`、`existing_channel_ids` 与 `detail`。导入返回 `{ channel, created }`；`channel` 使用已有脱敏渠道结构，HTTP 版本号为十进制字符串。协议支持 `anthropic-messages`、`openai-responses`、`openai-chat`；Anthropic 使用网关根地址，OpenAI 使用 `/v1`。三者都使用 Bearer 本地归因令牌 `magpie-prismlab`。

配置目录按绝对 `XDG_CONFIG_HOME/magpie`、用户主目录 `.config/magpie` 解析，Windows 同样如此。地址优先取 `MAGPIE_ADDR`，其次 `gateway.json.addr`，再取 `settings.json.port`（默认 3425）。注入的发现环境是完整快照；生产启动器把相关进程变量写入快照。`0.0.0.0:P`、`:P` 和 `localhost:P` 统一连接 `127.0.0.1:P`。请求禁用代理与重定向，每次请求限时 700ms；先核对 `/` 或 `/api/hello` 的 `name: "magpie"`，再取 `/v1/models`。`providers.json` 只检查是否存在，不读取内容。

同端点、同协议的渠道原位更新；相同 `command_id` 重放原回执，包括 `created`，网关停止后也可重放。模型拉取暂不可用时保留既有列表，检测的 `detail` 会说明状态。导入只保存 Lab 渠道，应用到 Agent 继续使用已有预览、确认、备份与恢复入口。原生写入预览有效期为 **600 秒**；确认时继续核对文件内容，外部修改返回 `PreviewStale`。

### 读取账户与互斥模型来源

`GET /api/v1/agent-config/provider-accounts` 返回 `{ items: ProviderAccount[] }`，账户 `id` 使用运行时 ID，`provider_id` 标识提供商。每项包含 `runtimes`、`auth_kind`、`status`、当前渠道 ID/名称、核实过的 `login_command` 与 `detail`。状态仅依据本机记录和文件元数据：专用登录记录存在时为 `signed_in`，能够确认缺少记录时为 `signed_out`，系统凭据库或混合账户/API Key 存储无法区分时为 `unknown`；Lab 渠道覆盖账户来源时为 `overridden_by_channel`。此读取不启动 Agent、不读取 OAuth 凭据正文、不请求提供商。

`GET /api/v1/agent-config/agents/{runtime}/model-source` 返回 `mode`、`provider_account_id`、`channel_id`、`channel_name`、`active_model`、`can_use_api_channel`、`can_use_provider_account` 与 `detail`。`provider_account` 表示原生登录/本机默认，渠道字段为空；`api_channel` 表示已应用的 Lab 渠道，账户字段为空。已应用配置发生漂移或渠道版本变化时保留来源绑定，并在 `detail` 标明待核对状态。能力字段表示可用的配置入口，不表示已登录或正在运行。

账户列表及模型来源入口覆盖全部 19 个内置运行时。账户按提供商优先级排列，Gemini CLI 位于末尾，`id` 仍为 `gemini`，`provider_id` 为 `google-gemini-legacy`。新增项没有原生写入器时，继续沿用原生账户／本机配置，`can_use_api_channel=false`。

Cursor 仅检查 Windows `APPDATA/Cursor/auth.json`、Linux `XDG_CONFIG_HOME/cursor/auth.json` 或 macOS `~/.cursor/auth.json` 的元数据；Windows 与 Linux 未配置对应目录时分别使用 `~/AppData/Roaming`、`~/.config`。macOS 记录缺失时因可能使用 Keychain 保持 `unknown`。Grok Build 检查 `GROK_HOME/auth.json`（默认 `~/.grok/auth.json`）。只调用 `fs::symlink_metadata`，空文件、目录和符号链接均保持 `unknown`。DSH、Hermes、OMP、Cline、Amp、Kilo Code 未确认专用登录标记，返回 `unknown` 并提示通过原生入口确认；普通配置或密钥存储的存在不用于判定已登录。

Antigravity 使用现有 `antigravity_auth.resolved`：`GoogleAccount` 对应账户模式，`LocalApiKey` 对应 API 模式。其原生 API 配置没有 Lab 应用记录时渠道 ID/名称为空，不凭端点相同认定渠道归属。Google 账户模式不带入本机 API 配置的模型。

机制参考：Magpie 的 `internal/appdir/appdir.go`、`internal/gateway/listening.go`、`gateway.go`、`internal/settings/settings.go`、`internal/agent/applied.go`；Orca 的 `managed-account-types.ts`、`codex-config-mirror.ts`；Antumi 的 `agent-accounts.ts`、`model-providers.ts`。实现沿用 PrismLab 的渠道与原生写入对象。

### 原生菜单、登录方式与重新检测

ACP 模型菜单优先使用 `configOptions`，有配方与启动授权时可使用旧 `models` / `session/set_model`。新增旧选择器不使原有授权失效；旧授权继续使用原来的标准选择入口。模式与思考选项使用各自原生菜单，免审批模式必须有原生 current 回显。只有 setter 接受回执时，观察值保留未知。

登录方式来自当前 `initialize.authMethods` 的安全元数据；Claude、Codex、OpenCode、Pi、Kimi 的目录提供可复制的原生指引。菜单声明与登录状态分别显示。可无模型请求查询状态的 Claude、Codex、Pi 沿用自己的状态命令；Pi 在实际项目目录查询。Codex 的用户提供方、系统配置或项目有效层不能确认时显示未知。

宿主提供 `fresh_search_path` 与 `discover_native_executable_in`，供工作台的重新检测和启动预览共用搜索快照。Windows 用安全注册表库读取 HKLM/HKCU PATH，保留原顺序并追加新绝对目录，覆盖自定义 npm prefix 与 nvm-windows symlink。原生配置根保持启动时的位置；刷新失败保留原搜索路径并给出原因。

机制依据为 Magpie `60f0433d1b1d500a9939eced3dfe6c54232051af`（MIT）的 `internal/agent/agents.go`、`kimi.go`、`qwen.go` 与 Pi 本地参考源码的 `provider-composer.ts`、`resolve-config-value.ts`。代码独立实现；不添加 Magpie 网关或路由。配置事务夹具见 `tests/agent_config_writers.rs`；写入格式通过不代表目标提供方已完成真实请求或任意模型具备相同能力。

fast-agent 复用官方主包的 `fast-agent acp -x --no-permissions`，会话MCP和`acp_load`来自0.10.1发行包源码。可选`model_resume: preserve`表示load保留保存模型：模型选择在第一次Ready前与Lab/原生会话和cwd一并登记，改模型会在重启/恢复前被阻断，并可通过原有用户确认的新会话交接使用新模型。未配置该字段的运行时保持原模型合同；没有原生模型报告时，观察仍为unknown。

Antigravity 保留 `antigravity` / `agy` 身份，使用当前原生 `agy acp --dangerously-skip-permissions`、标准会话MCP与`acp_load`。官方1.5.3 Windows x64发行包显示new/load消费stdio command/args/env并进入MCP加载器；MCP加载错误仍可继续握手，因此实际Lab工具与双角色验证保持unknown。每次新建或恢复确认显式模型，原生继承显示当次返回模型；保持单项目cwd，不追加其他目录。旧版缺少ACP时提示核对`agy acp --help`、登录及官方更新指引，不固定厂家版本。原生deny规则继续生效，精细/纯总结模式关闭。

DSH 的 `auto_bypass.adapter: dsh_permission` 使用每次启动新建的私有 patch / 插件，调用原生权限服务并确认新建或恢复会话的 `danger-full-access` / `never`。权限状态保存在该原生会话记录中；私有文件关闭后删除，不改写用户全局配置文件。固定适配代码不能由目录替换；授权记录包含适配器标识，改变后须重新确认。Lab MCP 仍经 session/new 或 session/resume 注入，模型经标准 configOptions 确认。

Amp 保留 `amp` 目录身份，使用用户安装的 `amp-acp` 开源桥；只安装原生 `amp` 不等于桥入口可用。0.12.0 固定源码核实了会话 MCP 到原生 CLI 的透传。固定 `amp_session` 适配在输入前确认本机执行、bypass 权限和所选运行档位；进程环境禁用“继续最近线程”、使用 CLI transport。Lab 能力令牌从进程环境继承，不进入桥的 MCP JSON 或 CLI 参数。原生模型观察保持未知：Amp 档位不是底层模型 ID。桥映射落盘为 best-effort，底层线程身份未完成独立登记前保持 `resume:none`；中断后走显式新会话交接。安装指引以 `source_kind:community` 区分来源，现有未带字段的厂商指引不变。证据见 [.workflow 本轮记录](../../../../.workflow/.team/WB-2026-11-09-amp-integration/STATE.md)。

## 来源与版本

- [官方 ACP registry](https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json)：2026-11-09读取45项，核对原生 argv、平台与分发程序名。目录使用已经安装的程序，不把 registry 的 `npx` / `uvx` 分发器作为隐式安装启动命令。
- npm公开包metadata：核对 npm 分发项的精确 `bin`、`engines` 和包身份，不运行包脚本。
- 厂商官方安装文档：111条新增平台指引中，30条提供当日核实的可复制命令，81条仅给官方入口与前提。未核实命令保留 `command:null` / `status:unverified`；来源URL与日期保存在每条指引中。
- Gugu只读参考：提交 `c026e12e58443d53d7c223a08acf2895dda87f77`，用于解释31项产品入口及具体机制差异。参考声明不是本项目运行证据；源码未复制进产品。
- Qwen、MiMo、Cline、Kilo、Mistral的MCP/恢复调用链另核对上游固定提交；Copilot、Cursor、Junie、Kiro、Qoder补充官方协议说明。准确提交/URL在每项 `evidence` 与 `control.evidence` 内。
- DSH 原始实现核对到 `deepseek-ai/deepseek-harness@fcc0ad462172522aaf5c93a7b2e01f6b9f0b0159` 的 ACP、MCP、CLI 与 permission-presets；npm 0.2.2-rc.1 元数据声明 Node.js ≥24.9.0。独立权限插件和进程夹具验证见 `implementation/dsh.md`，没有安装或调用真实模型。

版本字段定位证据来源；程序实际版本由既有发现流程记录，不强制用户降级。需要厂商账号、特定配置或原生工具的运行时仍按其原始条件使用，沿用用户已有登录与配置。

## 增补规则

1. 核对程序身份与 argv，避免把同名通用程序、外部桥和原生 CLI 混成一项。对各平台不同的启动参数，先扩展所需驱动合同，不用一个配方伪装通用。
2. 逐项确认客户端 MCP 是否真正交给运行时；只有 ACP 握手或本地 MCP 配置文档不足以证明会话工具注入。Cline当前源码仅存储客户端字段未消费，Cursor参考探针未到tools/list，二者保持执行者配方。
3. 恢复须明确采用Lab登记的原生会话ID。未核实 `session/load` 就保留 `resume:none`；DSH的 `session/resume` 不能映射成 `acp_load`。
4. 验证命令、模型选择、权限、恢复与消息回流后，再为具体版本增加真实运行证据。不能以目录可解析或合成夹具通过代替真实Agent验收。

直接回归为 `cargo test -p prismlab-host --test agent_config_catalog --test agent_catalog_expansion`，另由启动器和HTTP测试覆盖消费目录的路径。扩展测试使用临时空程序文件验证发现/授权/参数与恢复gate，不执行厂商程序。

完整Gugu31项与ACP45项差集、尚缺协议依赖及本次验收结果，见 `.workflow/.team/WB-2026-11-09-agent-onboarding/implementation/catalog.md`。
