# Claude 离线协议合成夹具

本目录所有 JSON 均为 PrismLab 为测试独立编写的**合成报文**，不是实际 Agent 运行记录。UUID、请求号、工具命令、内容与 token 数均为测试数据；测试不执行夹具中的命令。

字段形状依据只读参考源码与已有官方文档摘录，来源提交、读取范围及兼容边界见 [CLAUDE_PROTOCOL.md](../../../../../docs/verification/CLAUDE_PROTOCOL.md)。夹具用于验证初始化关联、精确输入回显、逐请求审批和原生结果分类，不能证明实际版本的会话隔离、审批拦截、模型兼容或跨运行时消息回流。

`permission.json` 故意包含 `localSettings` 持久权限建议。测试验证 PrismLab 的单次允许回复不会把它写进 `updatedPermissions`，不会因为原生建议而获得修改配置的授权。
