# Codex 合成协议夹具

这些 JSONL 是人工构造的离线测试输入，**不是实际 Agent 运行捕获**。`synthetic-*`、工作目录、模型、时间和原生身份都是测试值，不包含用户提示词、配置、认证或真实会话。

- `lifecycle.jsonl`：初始化、创建 thread、启动 turn、文本增量、最终消息和原生轮次结束。客户端命令由测试在相应响应前构造。
- `approvals.jsonl`：命令审批、文件审批及服务端请求清除通知。它们是双向 JSON-RPC 请求，不能当作普通日志通知。
- 负路径、请求 ID 类型、乱序回执、未知字段及恢复状态由测试明确变换这些结构。

依据：OpenAI 官方 [Codex App Server](https://developers.openai.com/codex/app-server) 文档，以及只读参考 `repo/codex` 的提交 `ce0323f2f2d3b25e82806cd555237da3db4e1897`。字段仅保留所测语义，完整来源与边界见 `docs/verification/CODEX_PROTOCOL.md`。该提交是证据版本，不是用户必须安装的版本。
