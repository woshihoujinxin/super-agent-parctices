# agent-v3（Router / Worker / Task Tree，`:8092`）

> 新架构原型：**无状态 Router + 无状态 Worker + Worker 自拆任务树（无 Planner、无预生成 DAG）+ Context Service**。
> 设计见 `docs/versions/2.0/CONTEXT-SERVICE.md`；对比见 `docs/versions/3.0/COMPARE-RESULT.md`。

## 核心语义

- **Router（router_decide）**：只做 `reply / clarify / dispatch`；不拆任务、不写 DAG、不做技术方案；输入来自 `context_pack(purpose=router.route)`。
- **Worker（stateless）**：每次运行（attempt）都从 `context_pack(purpose=worker.start|worker.continue, task_id)` 开始；没有跨 run 的进程会话记忆；把进度/决策/证据写回 context-service 工作记忆。
- **任务树（替代 DAG）**：Worker 需要并行/分工时调用 `POST /api/v3/tasks/{id}/spawn`（或 mock executor 直接返回 `WaitingChildren`）创建子任务，再 `POST /api/v3/tasks/{id}/report` `status=waiting_children`；所有子任务终态后自动 `schedule` 父任务，用 `worker.continue` Pack 唤醒父 Worker 汇总。深度上限 4，失败按 `V3_MAX_ATTEMPTS` 重试。

## API

| 方法/路径 | 说明 |
|---|---|
| `GET /` / `GET /demo` | 内嵌演示台 HTML：任务树可视化、触发 reply/clarify/research、Context Pack 预览、指标卡（调用 `:8091` 上下文服务） |
| `GET /health` | 服务/executor/架构标识 |
| `POST /api/v3/triggers` | `{text, conversation_id?, requester_id?, requester_name?, project_id?, member_id?}` → Router 决策 `{decision, reply|question, task?, router}`；dispatch 时创建根任务并异步驱动 |
| `GET /api/v3/tasks` / `GET /api/v3/tasks/{id}` | 任务列表/详情（`children` 展开为子任务摘要：id/title/state/attempt/result/error） |
| `POST /api/v3/tasks/{id}/spawn` | Worker 工具：`{goal, title?, acceptance?, constraints?}` → 新建子任务（返回 `child_task_id`） |
| `POST /api/v3/tasks/{id}/report` | Worker 工具：`{status: done\|needs_input\|blocked\|waiting_children\|failed, summary?, artifacts?, checks?, question?}` |
| `GET /api/v3/metrics` | 调用计数（triggers/router_replies/router_clarifies/dispatches/worker_runs/worker_failures/children_spawned/context_calls/prompt_chars/pack_chars/total_latency_ms）与任务统计 |

## Executor

- `V3_EXECUTOR=mock`（默认）：确定性无状态 Worker 模拟器（用于测试与 v2/v3 对比）：research 任务由父 Worker 拆 3 个并行子任务，子任务完成并 `worker.continue` 唤醒后汇总；简单任务 1 次 Worker run 完成。
- `V3_EXECUTOR=acp`：每次 run 调 `acp-bridge /api/acp/runs`（新建会话，不 resume）执行真实 ACP 适配器（`V3_AGENT` 默认 `opencode`），Worker 可通过 `scripts/sa_v3.py` 使用上下文/任务工具；提示词末尾要求 JSON 报告。真实模式尚未做完整实机验证（留待后续）。

## 配置

`V3_BIND`(127.0.0.1:8092)、`V3_DATA_DIR`、`V3_WORKSPACE_ROOT`、`CONTEXT_URL`(http://127.0.0.1:8091)、`BRIDGE_URL`(http://127.0.0.1:8086)、`V3_EXECUTOR`(mock|acp)、`V3_AGENT`(opencode)、`V3_MAX_ATTEMPTS`(2)、`V3_MOCK_DELAY_MS`(30)、`V3_RETRY_DELAY_MS`(120)。

## 运行/测试

```powershell
cargo test -p agent-v3                # 2 tests：router reply/clarify + research 任务树（1 根 + 3 子，5 worker runs），spawn/report + 持久化
pwsh scripts/start-v3.ps1             # 启动 context-service:8091 + agent-v3:8092（与 v2 栈 8081..8089 共存）
python scripts/compare_v3.py          # 需要 8081..8089/8091/8092 空闲；对比 v2 vs v3 并生成报告
```

任务数据：`state.json` + `state.json.bak` + `journal.jsonl`（task upsert 事件），重启回放；`task_view` 供 context-service 组装 `worker.*` Pack。

## 与 v2 的关系

- v2（master）：Planner 预生成 `RootWork+WorkNode DAG`，Gateway `/api/planner/decide` + `/api/worker/execute`，共享上下文板，IM 卡片/验收/经验采集。
- v3（本分支原型）：Router + Worker + 任务树 + Context Service；当前**独立服务运行**（端口 8091/8092），尚未替换 im-service/Mattermost/Admin Console 接入；经验采集暂未接入 v3 任务终态（后续复用 experience-service capture）。
- 对比口径与结果见 `docs/versions/3.0/`。
