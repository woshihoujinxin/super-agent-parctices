# context-service（v3 上下文服务，`:8091`）

> 最短路径上下文：`pack → read/search → write`；只读投影现有服务，任务工作记忆归本服务所有。
> 设计见 `docs/versions/2.0/CONTEXT-SERVICE.md`；实现 `projects/context-service/code/src/lib.rs`。

## 接口

| 方法/路径 | 说明 |
|---|---|
| `GET /health` | 服务状态 |
| `POST /api/context/pack` | `{purpose: "router.route"\|"worker.start"\|"worker.continue", conversation_id?, task_id?, member_id?, project_id?, budget_tokens?}`；一次返回精选上下文条目（uri/kind/title/summary/hint/tokens）、write_scopes、instructions、pack_id、latency_ms |
| `POST /api/context/read` / `GET /api/context/node?uri=&mode=` | 读 `ctx://` 节点；`mode`: auto/summary/content/children；未知 URI 返回 404 + suggestions |
| `POST /api/context/search` | `{query, types?, limit?}`；检索已发布经验（experience-service）+ 任务工作记忆 |
| `POST /api/context/write` | 写任务工作记忆：仅允许 `ctx://task/{id}/{progress\|decisions\|notes\|evidence}`；`mode: append\|put`，支持 `etag` 乐观锁（冲突 409） |
| `GET /api/context/metrics` | 调用计数（packs/reads/searches/writes/errors/total_latency_ms）与 memories 数，用于对比/验收 |

## 资源森林（`ctx://`）

- `ctx://org/{org_id}` → profile / departments / teams / members / members/{id}
- `ctx://project/{id}` → overview|repo|channels
- `ctx://thread/{conversation_id}` → summary|recent / active-tasks（调 agent-v3 `/api/v3/tasks?conversation_id=` 投影的活跃+最近任务列表；`router.route` Pack 自动注入）
- `ctx://task/{id}` → contract / progress(可写) / decisions(可写) / notes(可写) / evidence(可写) / subtasks / inbox（`worker.*` Pack 自动注入 `queued|delivered` 的追加/回答，不注入已 `consumed` 项；`read` 可读全部条目）
- `ctx://agent/registry`、`ctx://agent/{id}`
- `ctx://knowledge/experience/{id}`
- `ctx://system/{policy|tools}`

数据源：im-service（组织/成员/项目/频道/会话消息）、agent-v3（任务树，`TASK_SERVICE_URL`，不可用时回退 orchestrator `/api/runtime`）、experience-service（已发布经验）、orchestrator（`/api/agents`）。上游不可达时优雅降级；外部上下文只读，只有任务工作记忆可写。
持久化：`state.json` + `state.json.bak` + `journal.jsonl`（`memory` upsert 事件），启动回放。

## 配置

`CONTEXT_BIND`(127.0.0.1:8091)、`CONTEXT_DATA_DIR`、`IM_SERVICE_URL`(8081)、`TASK_SERVICE_URL`(8092)、`ORCHESTRATOR_URL`(8082)、`EXPERIENCE_URL`(8089)、`CONTEXT_HTTP_TIMEOUT_MS`(700)。

## 测试

`cargo test -p context-service`（3 tests）：router/worker pack 最短路径与字段（含 `active_tasks` 与 inbox 注入）、read（task/contract/project/thread/experience/inbox）、memory write append+etag 冲突+只读拒绝、worker.continue 带 progress、search、metrics、重启持久化、未知 URI suggestions。

## 边界（当前 v3 原型）

- 权限 token/SSO 尚未实现（仅本机绑定 `127.0.0.1:8091`）；设计中的 `context_token`/scope 校验留待 Phase E。
- `ctx://artifact/...` 尚未单独提供 provider（pack 里只引用 artifact 名称/路径）；项目/团队 scope 过滤尚未做细粒度权限。
