# acp-bridge

## 定位

**自研 ACP（Agent Client Protocol）客户端桥 + 适配器注册表**（`:8086`）：把任意 ACP 兼容 agent 子进程（默认 `opencode acp`；可注册 `dsh acp`、codex ACP 适配器、kode-acp、hermes-acp、Claude 等）
封装成稳定的 HTTP API。负责协议握手/会话/提示词回合、权限请求决策、流式文本与 tool_call 收集、超时终止与运行审计。
不解析业务 JSON、不决定 planner/worker 角色语义（这些在 `acp-gateway`）；它是 Agent 抽象下 ACP 实现（[`projects/acp-agent`](../../acp-agent/docs/README.md)）使用的协议执行层（见 [docs/ACP-RUNTIME.md](../../../docs/ACP-RUNTIME.md) 与 [docs/AGENT-ARCHITECTURE.md](../../../docs/AGENT-ARCHITECTURE.md)）。

底层使用官方 Rust SDK `agent-client-protocol 5.10`（ACP v1：`Client.v1()` + `AcpAgent` + `SessionNotification` / `RequestPermissionRequest` / `PromptRequest` / `SetSessionConfigOptionRequest`）。

## HTTP API

| 方法与路径 | 说明 |
|------------|------|
| `GET /health` | 服务状态、默认 agent、适配器数量、最近运行数 |
| `GET /api/agents` | 适配器列表：`id/name/description/command/args/available/is_default`（不泄露 env） |
| `POST /api/acp/runs` | 执行一次 ACP prompt 回合（见下） → `AcpRunResponse` |
| `GET /api/acp/runs` | 最近 100 次运行记录（内存） |
| `GET /api/acp/runs/{id}` | 指定运行记录 |

请求 `AcpRunRequest`：

```json
{
  "agent": "opencode",
  "role": "planner",
  "cwd": "C:/abs/path/workspace",
  "prompt": "...",
  "model": "opencode-go/deepseek-v4.1-flash",
  "timeout_ms": 90000,
  "auto_approve_permissions": false
}
```

响应 `AcpRunResponse`：`run_id, agent, role, acp_session_id, agent_name, agent_version, stop_reason, output, thought_chars, tool_calls[ToolTraceStep], permission_grants, permission_denials, context_tokens, context_window, model_requested, duration_ms`。

## ACP 交互实现

1. 启动适配器命令（见「适配器与启动解析」）为子进程，stdio 换行分隔 JSON-RPC 2.0。
2. `initialize { protocolVersion: 1 }` → 记录 `agentInfo`。
3. `session/new { cwd: 绝对路径, mcpServers: [] }` → 记录 `sessionId`（opencode 返回 `ses_...`）。
4. 若请求带 `model`：`session/set_config_option { sessionId, configId: "model", value }`（opencode 的 `model` select）。
5. `session/prompt { sessionId, prompt: [{type:"text", text}] }`。
6. 处理 `session/update`：`agent_message_chunk` 累积 `output`；`agent_thought_chunk` 统计字数；`tool_call`/`tool_call_update` 维护工具调用表并映射为 `ToolTraceStep { tool, summary, ok, duration_ms }`；`usage_update` 记录 context tokens。
7. `session/request_permission`：`auto_approve_permissions=true` 时按 `PermissionOptionKind` 优先 `allow_once` 其次 `allow_always`；否则（或没有允许选项）回复 `Cancelled`；累计 grants/denials。
8. 收到 prompt 响应后读取 `stopReason`（`end_turn/max_tokens/refusal/cancelled/...`）并关闭连接；整体超时用 `tokio::time::timeout` 包裹，超时后 SDK 终止子进程并返回错误。
9. 无论成功/失败追加 `runs.jsonl` 审计记录。

本次会话隔离：一次 HTTP run = 一个 ACP 进程 + 一个新 session（不持久复用）；多轮上下文由 gateway prompt 提供。

## 适配器与启动解析

- 内置 `opencode`：`resolve_opencode_launch()` 优先 `ACP_OPENCODE_COMMAND` + `ACP_OPENCODE_ARGS`（默认 `acp`）；
  否则扫描 `PATH`：`opencode.exe` → `opencode.cmd`（Windows 下若同目录存在 `node_modules/@opencode/cli/bin/opencode.exe` 则自动改用该 exe，避免 shell wrapper 进程清理问题；否则 `cmd.exe /C <cmd> acp`）→ Unix `opencode`。
- 其他 agent：`BRIDGE_AGENTS_CONFIG=/abs/agents.json`，格式 `{"agents":[{"id","name","command","args","env","description"}]}`（也接受裸数组）；随后 gateway 用 `PLANNER_AGENT` / `WORKER_AGENT` 做默认绑定，或 orchestrator 的 `AcpAgent` 通过 `x-acp-agent` / `x-acp-model` 按 AgentDefinition 选择适配器与模型。
  - 加载时对每个适配器执行 `resolve_launch`：裸命令名按 `PATH` 解析（如 `dsh` → `dsh.cmd`、`kode-acp` → `kode-acp.cmd`）；Windows 下裸命令名只匹配 `PATHEXT` 候选（`.com/.exe/.bat/.cmd`），跳过 npm/pnpm 生成的 extensionless Unix shell 脚本（避免 CreateProcess `os error 193`），`.cmd` / `.bat` 自动包装为 `cmd.exe /C <shim> ...`；Linux/macOS 保持解析后的路径。
  - 示例（`scripts/examples/agents.json`）：`opencode`（`opencode acp`）、`dsh`（`dsh acp`，DSH provider 凭证需就绪）、`codex`（`codex-acp` 等 ACP 适配器，按本机安装替换 command）、`kode`（`kode-acp`）。`GET /api/agents` 可看每个适配器的 `available`。
  - 剩余未就绪的适配器不影响其他 Agent；执行时返回错误，由 orchestrator 的 `AgentRegistry` 回退链处理。

## 环境变量

| 变量 | 默认 | 说明 |
|------|------|------|
| `BRIDGE_BIND` | `127.0.0.1:8086` | 监听地址 |
| `BRIDGE_DATA_DIR` | `projects/acp-bridge/artifacts/data` | `runs.jsonl` 位置 |
| `BRIDGE_DEFAULT_AGENT` | `opencode` | 请求未指定 agent 时使用 |
| `BRIDGE_AGENTS_CONFIG` | 未设置 | 多 agent 注册 JSON 文件 |
| `ACP_OPENCODE_COMMAND` / `ACP_OPENCODE_ARGS` | 自动解析 / `acp` | 覆盖内置 opencode 启动命令 |
| `BRIDGE_DEFAULT_TIMEOUT_MS` / `BRIDGE_MAX_TIMEOUT_MS` | `600000` / `900000` | 默认/最大 run 超时（1s–900s） |

## 运行与测试

```powershell
cargo run -p acp-bridge
cargo test -p acp-bridge
```

5 个单测（使用 `tests/fixtures/mock_acp_agent.mjs` 真实走 stdio JSON-RPC）：
1. `run_acp_streams_output_auto_approves_permission_and_maps_tools`：握手、`model` 配置、文本流、权限自动批准、tool_call → trace、tokens/session 字段；
2. `deny_policy_cancels_permission_requests`：禁止策略下权限被拒绝；
3. `hanging_agent_times_out_and_kills_process`：prompt 永不返回时在超时后返回错误（子进程被终止）；
4. `http_api_runs_agent_and_records_run`：HTTP `/api/acp/runs` + `/api/acp/runs` 列表 + `runs.jsonl` 落盘；
5. `resolve_launch_normalizes_path_and_wraps_windows_batch_shims`：PATH 解析可执行文件，Windows `.cmd` 自动包 `cmd.exe /C`（非 Windows 保留路径）。

## 已知限制

一次 run 一个会话（无长驻会话/取消透传）；不处理未来 agent 可能发起的 `fs/*`、`terminal/*` 客户端请求（当前 initialize 不声明这些能力，opencode 自带工具）；未做子进程沙箱。
