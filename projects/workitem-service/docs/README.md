# workitem-service（工单组件）

## 定位

任务编排的**工单事实源**（`:8087`）。把 planner 产出的 DAG 物化为「根工单 + 子工单 + 关系」：

- **根工单** `WorkItem{kind:"root"}`：验收容器 + DAG 根；携带 `root_state / acceptance_policy / acceptance_state / acceptance_by / revision_note`。
- **子工单** `WorkItem{kind:"task"}`：与 DAG 节点 **1:1**（`node_key`）；携带执行态 `idle|running|done|failed|cancelled`、`attempt`、`result_summary`、`artifacts`、`checks`、`last_error`。
- **关系** `WorkItemRelation`：`parent`（root → 子工单）与 `blocks`（前驱工单 → 后继工单，**即 DAG 的边**）。
- **DAG 不是另一张表**：由工单 + `blocks` 关系推导；物化时用 Kahn 校验成环/未知依赖；建图后不可变（改需求走取消旧 root + 新任务）。
- **ready 集合**：`status == "idle"` 且其所有 `blocks` 前驱 `status == "done"` 的 task 工单。
- **审计**：每次变化追加 `events.jsonl`（`workitem.created / relation.created / execution.updated / root.state_changed`）。
- **持久化**：`state.json`（`WORKITEM_DATA_DIR`）。

与 orchestrator 的协作：orchestrator 在 `plan` 时调用 `POST /api/workitems/plan` 强制物化（失败则不调度未登记工单）；节点执行/完成/失败/重试/取消/驳回重置时同步执行态；root 状态变化时同步 root 字段；UI 通过 `im-service → orchestrator → workitem-service` 读取图。

## HTTP API

| 方法与路径 | 说明 |
|------------|------|
| `GET /health` | 工单数 / root 数 / 关系数 / next_seq |
| `POST /api/workitems/plan` | `{root:{id,title,description,instruction,acceptance_policy,max_parallel?}, nodes:[{id,key,title,description,instruction,kind,deps}]}` → `WorkItemGraph`；幂等（同 root id 重复调用返回已有图）；DAG 校验失败 400 |
| `GET /api/roots/{root_id}/graph` | `WorkItemGraph{root, items(仅 task，1:1 节点), relations, ready_ids}` |
| `GET /api/workitems?root_id=` | 工单列表（含 root） |
| `GET /api/workitems/{id}` | 单个工单 |
| `POST /api/workitems/{id}/execution` | 更新 task 执行态：`{status?, attempt?, result_summary?, artifacts?, checks?, error?, reset?}`；`reset:true` 清零为 `idle/attempt=0` 并清结果/错误 |
| `POST /api/roots/{root_id}/state` | 更新 root 工作流：`{root_state, acceptance_state?, acceptance_by?, revision_note?}`；`root_state ∈ running|verifying|closed|failed|cancelled` |
| `GET /api/events?root_id=` | 最近 300 条审计事件（可选按 root 过滤） |

工单号：全局递增 `WO-0001`、`WO-0002`…（root 先分配，随后按节点顺序分配）。

## 环境变量

| 变量 | 默认 | 说明 |
|------|------|------|
| `WORKITEM_BIND` | `127.0.0.1:8087` | 监听地址 |
| `WORKITEM_DATA_DIR` | `projects/workitem-service/artifacts/data` | `state.json` + `events.jsonl` |

## 运行与测试

```powershell
cargo run -p workitem-service
cargo test -p workitem-service
```

5 个单测：
1. `plan_creates_root_child_tickets_relations_and_is_idempotent`：工单号、4 子工单 1:1、4 parent + 3 blocks 关系、ready 初始集合、重复物化幂等；
2. `rejects_cycles_unknown_dependencies_and_duplicate_keys`：环 / 未知依赖 / 重复 key 返回 400；
3. `execution_updates_drive_ready_set_and_reset`：done/idle 推进 ready；failed 记录错误；reset 返工；重试 attempt=2 完成；
4. `root_state_events_and_persistence_survive_reload`：root verifying/pending 状态、事件覆盖、落盘后重新 `AppState::load` 恢复；
5. `rejects_invalid_updates`：非法状态/错误对象 404/400。

## 已知限制

单进程内存锁 + JSON/JSONL 持久化（未上 Postgres）；调度循环仍由 orchestrator 本地 DAG 驱动并同步工单执行态（ready 计算在工单组件 API 中同样可查，但尚未反向驱动调度）；未实现 lease/CAS、工单级 waker 唤醒与容量准入。
