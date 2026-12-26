# agent-orchestrator

## 定位

**混合领域内核 + 调度器**：把「对话里的一句话」变成可执行、可观察、可验收的 DAG 任务。
融合官方 `dsh-superagent-prototype`（Trigger/Source、Ticket 式 root、attempts、Attention 验收门、
单一写入者 + 事件日志）与 Worker 体系 v11（DAG、固定计划、ready set、max_parallel、
重试、验收策略、统一 Feedback、waker 安全网）。详细设计见
[docs/SYSTEM-DESIGN.md](../../../docs/SYSTEM-DESIGN.md)。

## 接口（默认 `http://127.0.0.1:8082`）

| 方法与路径 | 说明 |
|------------|------|
| `GET /health` | 健康检查（root 数、活跃 root 数） |
| `POST /api/triggers` | 接收入口触发（`AgentTrigger`），`trigger_id` 幂等；返回 `intent: reply|confirm|plan` |
| `POST /api/actions` | 人工动作：`accept` / `reject` / `cancel`（`AgentAction`） |
| `GET /api/roots` | 任务列表摘要 |
| `GET /api/roots/{id}` | 任务全量状态（节点、结果、bundle、验收、修订说明） |

## 模块

- `src/domain.rs`：纯逻辑（无 I/O、可单测）
  - `classify_intent`：`reply`（寒暄/致谢/身份/纯提问）| `confirm`（空或含糊工作请求）| `plan`
  - `parse_acceptance`：`human`（人工验收/我来验收…）| `rule` | `auto`（默认）
  - `build_plan`：Research / Code / Generic 三套 DAG 模板
  - `validate_plan`：唯一 key、依赖存在、无环（Kahn）
  - `RootWork`：`ready_node_keys`、`node_card_status`、`work_card`、`delivery_card`
- `src/engine.rs`：异步执行
  - `on_trigger`：三通道分流；`plan` 建 root 并发首个 Work 卡后异步跑 DAG
  - `run_root`：ready 节点（≤ max_parallel）并发调 runtime；失败按 attempt 退避重试；
    每个节点成功后把 runtime 产物草稿上传 artifact-service，保存 `ArtifactMeta`
  - `finalize_root`：汇总 bundle/checks/交付摘要；`auto/rule` 直接关闭，`human` 进入 `verifying`
  - `accept_delivery` / `reject_delivery` / `cancel_root`：人工验收闭环
  - `spawn_sweeper`：定时扫描 `running` root 拉起（防止丢失唤醒）；启动时回收遗留 `Running` 节点为 `Pending`
- `src/lib.rs`：`AppState`、路由、持久化（`roots.json` 原子写、`events.jsonl` 追加）、`Config`

## 状态与事件

- `RootState`: `running | verifying | closed | failed | cancelled`
- `NodeStatus`: `pending | running | done | failed | cancelled`
- `AcceptancePolicy`: `auto | rule | human`；`AcceptanceState`: `not_required | pending | accepted | rejected`
- 事件：`root.created`、`node.started`、`node.completed`、`node.retry_scheduled`、`node.failed`、
  `root.verify_ready`、`root.closed`、`root.failed`、`root.cancelled`、`acceptance.accepted`、`acceptance.rejected` 等，
  每条带 `at`、`kind`、`root_work_item_id`、`data`。

驳回返工语义：清空 bundle，仅重置交付与校验类节点（`draft|produce|doc|verify|test`），
保留上游已有结果（如 research 的 collect/compare）；`revision_note` 带入后续 `ExecuteRequest`，
重新产出后 artifact 摘要变化，再次进入 `verifying`。

## 环境变量

| 变量 | 默认 | 说明 |
|------|------|------|
| `ORCH_BIND` | `127.0.0.1:8082` | 监听地址 |
| `ORCH_DATA_DIR` | `projects/agent-orchestrator/artifacts/data` | `roots.json` + `events.jsonl` |
| `RUNTIME_URL` | `http://127.0.0.1:8083` | worker 运行时 |
| `ARTIFACT_URL` | `http://127.0.0.1:8084` | 产物服务 |
| `IM_URL` | `http://127.0.0.1:8081` | 回写 Feedback 的 IM 服务 |
| `ORCH_MAX_ATTEMPTS` | `3` | 节点最大尝试次数 |
| `ORCH_RETRY_DELAY_MS` | `400` | 重试退避 |
| `ORCH_SWEEP_MS` | `1000` | 安全网扫描间隔 |

## 运行与测试

```powershell
cargo run -p agent-orchestrator
cargo test -p agent-orchestrator
```

单测覆盖：意图三通道、验收策略解析、三套模板与 DAG 校验（未知依赖/环）、ready set 与
`work_card` 的 `ready` 状态推进。
