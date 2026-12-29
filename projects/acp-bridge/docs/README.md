# acp-bridge

ACP v1 客户端桥 + 适配器注册表（`:8086`）：把本地 ACP 适配器进程（opencode / dsh / codex-acp / pi-acp / zcode-acp / codebuddy-workbuddy / claude-agent-acp / mock）封装成稳定的 HTTP API，并提供实时状态与取消、原生会话列表/恢复与思考文本采集。

## 模块与职责

- **适配器解析/注册**：内置 `opencode`；`BRIDGE_AGENTS_CONFIG` 追加 `{id,name,command,args?,env?,description?}`（或裸数组）。裸命令名按 `PATH`/`PATHEXT` 解析；Windows `.cmd/.bat` 自动包装 `cmd.exe /C`；opencode 优先 `ACP_OPENCODE_COMMAND`/`ACP_OPENCODE_ARGS`。`GET /api/agents` 展示各适配器 `available`。
- **ACP 会话**：`POST /api/acp/runs` 每次启动独立子进程，stdio JSON-RPC 完成 `initialize → session/new`（或 `session/resume`/`session/load` 复用已有会话）` →（可选 model 配置）→ session/prompt`；处理 `session/update`（文本/思考/tool_call/usage）、`session/request_permission`（按 `auto_approve_permissions` 允许或拒绝）、超时终止。思考块除 `thought_chars` 外还保存 `thought_text`（尾部最多 32K 字符）。返回 `AcpRunResponse`（含 `resumed`/`resume_mode`/`thought_text`）并写 `runs.jsonl`。
- **会话列表/复用**：请求可带 `acp_session_id` 或 `auto_resume=true`；`GET /api/acp/sessions?agent=&cwd=` 调适配器 `session/list`（不发送 prompt）。dsh / zcode 等适配器可读取并恢复各自原生会话。
- **Live / Cancel**：每个 `session/update` 即时更新 `LiveRun`；`GET /api/acp/live[/{id}]` 提供活动/输出字数/`thought_text`/`thought_chars`/tool_calls/updated_at；`POST /api/acp/runs/{id}/cancel` 取消运行并终止子进程。gateway 轮询该快照做长任务监督，并把 `thought_text` 透传到 H5。`AcpRunRequest.attachments` 中的图片（单张 ≤8MB）在 agent 声明 `promptCapabilities.image` 时以 ACP `ImageContent`（base64+mime）加入 `session/prompt`，否则 prompt 里的工作区 `uploads/` 路径作为工具读取回退。
- **不负责**：业务 JSON/plan/checks 校验、prompt 内容、Agent 选择与回退、上下文存储。

## 端点与配置

- HTTP 端点与 `AcpRunRequest/AcpRunResponse` 字段见 [../../../docs/versions/1.0/ACP-RUNTIME.md](../../../docs/versions/1.0/ACP-RUNTIME.md) §2.2。
- 环境变量总表见 [../../../docs/versions/1.0/SYSTEM-DESIGN.md](../../../docs/versions/1.0/SYSTEM-DESIGN.md) §5（`BRIDGE_*`、`BRIDGE_AGENTS_CONFIG`、`MOCK_AGENT_DELAY_MS`、`ACP_OPENCODE_*` 等）。
- 手工验证：`GET :8086/api/agents` 看适配器可用性；`GET :8086/api/acp/live` 看实时 ACP 会话。

## 测试

`cargo test -p acp-bridge`（6）：真实 stdio mock ACP 握手/权限/tool_call、拒绝策略、`/api/acp/live`、取消/超时终止、HTTP API + `runs.jsonl`、PATH/Windows `.cmd` 规范化。

## 已知边界

一次 run 一个独立 ACP 适配器子进程；默认新建会话，可通过 `acp_session_id`/`auto_resume` 以 `session/resume`（失败回退 `session/load`）复用已有会话，适配器不支持恢复时回退新会话或报错；不声明/处理 `fs/*`、`terminal/*` 客户端请求（由 ACP 适配器进程自带工具）；未做子进程沙箱。
