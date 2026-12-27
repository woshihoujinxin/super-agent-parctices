# acp-bridge

ACP v1 客户端桥 + 适配器注册表（`:8086`）：把本地 ACP agent 进程（opencode / dsh / codex-acp / kode-acp / mock）封装成稳定的 HTTP API，并提供实时状态与取消。

## 模块与职责

- **适配器解析/注册**：内置 `opencode`；`BRIDGE_AGENTS_CONFIG` 追加 `{id,name,command,args?,env?,description?}`（或裸数组）。裸命令名按 `PATH`/`PATHEXT` 解析；Windows `.cmd/.bat` 自动包装 `cmd.exe /C`；opencode 优先 `ACP_OPENCODE_COMMAND`/`ACP_OPENCODE_ARGS`。`GET /api/agents` 展示各适配器 `available`。
- **ACP 会话**：`POST /api/acp/runs` 每次启动独立子进程，stdio JSON-RPC 完成 `initialize → session/new →（可选 model 配置）→ session/prompt`；处理 `session/update`（文本/思考/tool_call/usage）、`session/request_permission`（按 `auto_approve_permissions` 允许或拒绝）、超时终止。返回 `AcpRunResponse` 并写 `runs.jsonl`。
- **Live / Cancel**：每个 `session/update` 即时更新 `LiveRun`；`GET /api/acp/live[/{id}]` 提供活动/输出字数/tool_calls/updated_at；`POST /api/acp/runs/{id}/cancel` 取消运行并终止子进程。gateway 轮询该快照做长任务监督。
- **不负责**：业务 JSON/plan/checks 校验、prompt 内容、Agent 选择与回退、上下文存储。

## 端点与配置

- HTTP 端点与 `AcpRunRequest/AcpRunResponse` 字段见 [docs/ACP-RUNTIME.md](../../../docs/ACP-RUNTIME.md) §2.2。
- 环境变量总表见 [docs/SYSTEM-DESIGN.md](../../../docs/SYSTEM-DESIGN.md) §5（`BRIDGE_*`、`BRIDGE_AGENTS_CONFIG`、`MOCK_AGENT_DELAY_MS`、`ACP_OPENCODE_*` 等）。
- 手工验证：`GET :8086/api/agents` 看适配器可用性；`GET :8086/api/acp/live` 看实时 ACP 会话。

## 测试

`cargo test -p acp-bridge`（6）：真实 stdio mock ACP 握手/权限/tool_call、拒绝策略、`/api/acp/live`、取消/超时终止、HTTP API + `runs.jsonl`、PATH/Windows `.cmd` 规范化。

## 已知边界

一次 run 一个独立 ACP 会话（无 `session/load` 复用）；不声明/处理 `fs/*`、`terminal/*` 客户端请求（由 ACP agent 自带工具）；未做子进程沙箱。
