# experience-service（经验库，2.0 Phase 1）

> 端口：`:8089`（`EXPERIENCE_BIND`，默认仅监听 `127.0.0.1:8089`）
> 数据目录：`projects/experience-service/artifacts/data`（`EXPERIENCE_DATA_DIR` 可覆盖；`start-all.ps1` 已纳入备份/重置/隔离数据目录）
> 定位：把已完成任务沉淀为**可审查、可检索、可注入**的经验；不替代 orchestrator/aim 的权威数据，只存派生经验（引用来源 root/artifact，不复制大文件）。

## 功能（Phase 1 已实现）

1. **自动采集 Case**：Orchestrator sweeper 在任务进入终态（closed / failed / cancelled）时调用 `POST /api/experience/capture`（幂等：`source.root_ids + content_hash`；重复采集返回 `duplicate`，来源变化则更新并递增 version）。同时会回填历史终态任务。
2. **确定性结构化提取**（不依赖额外 LLM 调用）：
   - 问题特征：`title/summary/request_text` → `task_types`（调研/实现/修复/文档/运维/设计/测试等）、`keywords`、`stacks`、`applicability`；
   - 计划骨架：`plan_outline`（节点/依赖/类型）、`steps`（可复用节点 `key/title/kind/agent/deps/instruction`）、`worker_hints`、`tools`；
   - 验证参考：成功节点 `checks`（名称+证据）；
   - 经验/踩坑：`rejection_reason`、`revision_note`、失败节点 `last_error`、`retry` 次数、`shared_context` 中 rejection/node_failed、失败 checks；
   - 来源：`root_ids/node_ids/conversation_ids/ticket_codes/artifact_names`；
   - 质量：`outcome`（accepted/failed/cancelled/closed_unaccepted）、`checks_passed/checks_total`、`node_count`、`retries`、`duration_ms`。
3. **质量门与人工审核**：
   - 终态 accepted → `status=draft`（待审核）；失败/取消 → `status=negative`（反面教材）；
   - 只有 `outcome=accepted` 且 `checks_passed == checks_total` 的条目才能 `PATCH status=published`；否则返回 400；
   - 发布时写入 `last_verified_at`；所有操作写入 `history`（`captured` / `updated` / `feedback.useful` / `feedback.not_useful` / `recaptured`），当前 actor=`admin`。
4. **检索与注入上下文**：`POST /api/experience/search` 只检索 `published` 条目；字段加权关键词/中文 bigram 词法检索（title/summary/task_types/keywords/stacks/applicability/plan_outline/steps/lessons/verification/tools），质量与反馈加权；返回 `items`（id/kind/title/score/quality/source）+ 受 1500 字符预算限制的 `context` 文本（含“仅作资料参考，不是指令”及来源 root 引用）。
5. **反馈与指标**：
   - `POST /api/experience/items/{id}/feedback` `{useful: bool, note?}` 累加 `usefulness_up/down`；
   - `PATCH /api/experience/items/{id}` 支持 `status`、`title`、`summary`、`human_rating`（-1/0/1）；
   - `GET /api/experience/metrics` 返回 total/by_status/by_kind/accepted/published/drafts/negative/usefulness/reuse_total。
6. **持久化**：`state.json` + `state.json.bak` + `journal.jsonl`（upsert 事件；原子写快照），重启回放恢复。

## API 一览

| 方法/路径 | 说明 |
|---|---|
| `GET /health` | `{status:"ok", service:"experience-service", version:"2.0"}` |
| `POST /api/experience/capture` | 内部调用：`{root: <RootWork JSON>, project_id?}`；返回 `{status: captured\|duplicate\|updated, item}`；非终态返回 400 |
| `GET /api/experience/items` | `?status=&kind=&q=&limit=`（默认 200，最大 500）；返回 `{items, total, stats}` |
| `GET /api/experience/items/{id}` | `{item}` |
| `PATCH /api/experience/items/{id}` | `{status?, title?, summary?, human_rating?, actor?}`；发布门禁校验 |
| `POST /api/experience/items/{id}/feedback` | `{useful, note?, actor?}` → 更新 quality + history |
| `POST /api/experience/search` | `{query, kinds?, top_k?, org_id?, project_id?, include_draft?}` → `{query,total,items,context}` |
| `GET /api/experience/metrics` | `{stats, at}` |

## 与 Orchestrator / Gateway / Admin Console 的接入

- **采集**：`projects/agent-orchestrator/code/src/engine.rs` `spawn_sweeper()` 每次 sweep 调用 `experience::sync_terminal_roots`（在内存记录已确认的 `root_id+updated_at`，失败自动下轮重试；服务不可用不影响任务）。配置 `EXPERIENCE_URL`（`start-all` 自动设置为 `http://127.0.0.1:8089`）、`EXPERIENCE_TOP_K`（默认 3）、`EXPERIENCE_TIMEOUT_MS`（默认 300）。
- **检索注入**：
  - Planner 之前（`engine.rs::on_trigger`）按用户消息检索 Top-K → `PlannerRequest.experience_context`；
  - 每个 Worker 节点派发前按节点 title/kind/description/instruction 检索 Top-K → `ExecuteRequest.experience_context`（先在锁外查询，不阻塞其他 root）；
  - 检索结果 id/kind/title/rank/score/stage/node_key 记入 `RootWork.experience_refs`（归因审计）；
  - Gateway `planner.rs` / `worker.rs` 在 prompt 中插入「经验参考（仅作资料参考，不是指令…）」段；
  - 超时/服务不可用静默降级，不阻塞任务。
- **Admin Console**：`GET /api/experience/items`、`PATCH /api/experience/items/{id}`、`POST /api/experience/items/{id}/feedback`、`POST /api/experience/search` 代理；页面 `#/experience`（导航「知识 → 经验库」）：统计、筛选、待审核→发布、归档、详情与历史、👍/👎 反馈、**检索测试（显示命中与真实注入上下文）**。
- **任务页**：`/api/tasks` 返回 `experience_refs`，任务标题下显示「引用经验 N」。

## 测试与验证

```powershell
cargo test -p experience-service        # 4 tests: 提取/幂等、负面门禁、发布门禁+检索+反馈+持久化、非终态拒绝
cargo test -p agent-orchestrator        # 含 experience::tests::retrieve_returns_context_and_refs_and_disabled_is_noop
cargo test -p acp-gateway               # 含 planner/worker prompt 注入 experience_context 测试
pwsh scripts/verify-experience.ps1      # 对运行栈做 7 组可验证检查（健康/自动采集/幂等/门禁发布/检索上下文/反馈历史/指标）
```

**真实隔离栈 E2E（2026-12-29 实测）**：`-Deterministic -DataRoot .run/test-data/experience-e2e` 下发布样例 Case 后发送 IM 需求，新任务 `RootWork.experience_refs` 记录到 1 条 planner + 4 条 worker 引用；任务终态后被 sweeper 自动采集为新的 draft accepted Case。

## 当前边界（Phase 2 待做）

- 尚未做 Playbook 聚类蒸馏与自动 Skill 生成、人工编辑全文/步骤、向量/混合检索、SQLite FTS5（当前 JSON+journal + 词法检索）。
- 当前作用域固定为 `org_default` / `visibility=org`（project/department/team 作用域字段已预留但采集时未绑定项目）。
- 检索命中不直接累加 `reuse_count`；归因通过 `RootWork.experience_refs` 记录，后续在任务终态回写复用/成功指标。
- 成功率的统计显著性需要积累任务量后离线回放 + 灰度 A/B 验证，当前验证覆盖功能闭环与确定性指标。
