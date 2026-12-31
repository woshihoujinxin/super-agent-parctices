# im-service

## 定位

**IM 网关 + Web 客户端托管 + 实时广播**（见 [IM 选型](../../../docs/versions/1.0/IM-CLIENT-OPTIONS.md)）：
维护用户/会话/消息，识别哪些消息该唤起 Agent，把 Agent 的进度/交付卡片实时推到前端。
它是「可替换的 IM 适配器参考实现」，Agent 编排/ACP 执行/共享上下文在 orchestrator、acp-gateway、acp-bridge，不在这里。

## 接口（默认 `http://127.0.0.1:8081`）

| 方法与路径 | 说明 |
|------------|------|
| `GET /`、`/styles.css`、`/app.js` | 内嵌 Web SPA（来自 `web-client` crate） |
| `GET /health` | 健康检查（用户/会话/消息数、WS 订阅数） |
| `GET /api/bootstrap` | 种子数据：`me`、`agent_id`、`instance_id`、`users`、`conversations`、各会话最近 80 条 `recent_messages` |
| `GET /api/users` | 用户列表（人类 + 内置/自定义 Agent） |
| `POST /api/users` | `{name, title?}` 创建人类成员（名字唯一、不含空格/@、≤24 字）；广播 `user.created` |
| `POST /api/users/import` | `{users:[{name,title?}]}` 批量导入人类成员（≤500 条，逐行校验，重复/非法行跳过）；返回 `{created, skipped[{name,error}]}`，逐条广播 `user.created` |
| `POST /api/agents` | `{name, title?, acp_agent?, instructions?}` 注册独立 Agent 身份（`acp_agent` 为 ACP 绑定，留空跟随默认；`instructions` 为人设/附加指令）；广播 `user.created` |
| `POST /api/uploads` | 上传 WebUI 附件：`{name, media_type, content_base64}`（单文件 ≤20MB，JSON body 上限 32MB）→ 写入 `<data_dir>/uploads/<id>/<name>`，返回 `Attachment{name, media_type, path, size_bytes}` |
| `PATCH /api/agents/{id}` | 更新 Agent 的 `name/title/acp_agent/instructions`（仅传需要改的字段；空 `acp_agent`/`instructions` 表示清空）；写入 journal 并广播 `user.updated` |
| `POST /api/conversations` | `{kind:"direct"|"group", title, member_ids}`；自动补 `u_me`；单聊按成员集合去重 |
| `GET /api/conversations/{id}/messages` | 会话消息 |
| `POST /api/conversations/{id}/messages` | `{sender_id, content, attachments?}` → 解析 mentions、落库（WAL journal fsync + 快照）、广播 `message.created`、按规则为一到多个 Agent 异步派发 `AgentTrigger`（携带 `attachments`）；触发时附带最近 30 条 `history`，仅附件无文本时自动以「请看附件：…」作为文本 |
| `POST /api/conversations/{id}/members` | 群聊添加成员 `{user_ids:[...]}`；广播 `conversation.updated`；单聊返回 400 |
| `DELETE /api/conversations/{id}/members/{user_id}` | 群聊移除成员（不能移除自己，至少保留 2 人）；广播 `conversation.updated` |
| `POST /api/agent/actions` | 代理到 orchestrator `POST /api/actions`，透传状态码与响应体 |
| `GET /api/roots/{id}/tickets` | 代理 orchestrator（再代理 workitem-service）的工单 + DAG 图，供 Web 工作台「工单组件」面板使用 |
| `GET /api/runtime` | 代理 orchestrator `/api/runtime` 运行实况聚合，供 Web 同源轮询 |
| `GET /api/roots/{id}/history` | 代理 orchestrator 的历史回放数据（审计事件 + gateway 运行记录），供 Web「运行回放」视图使用 |
| `POST /internal/agent/events` | 接收 `AgentFeedback`：新建 Agent 消息或原地更新消息（`message_id` 存在时）并广播；`agent_user_id` 指定发送身份的 Agent 用户，缺省回退 `u_agent` |
| `GET /ws` | WebSocket：`hello`（含 `instance_id`，前端据此发现服务端重启/重置并重新 bootstrap）、`user.created`、`user.updated`、`conversation.created`、`conversation.updated`、`message.created`、`message.updated` |

## Agent 触发与 @ 提及规则

- 会话成员中可同时有人类与多个 Agent（内置 `u_agent` 超级助手 + 自定义 `u_agent_*`）。
- mention 解析：每个成员支持 `@<name>`；内置 `u_agent` 额外兼容 `@超级助手`、`@agent`、`@super-agent`。命中的成员 id 写入 `ChatMessage.mentions`，正文用于展示，派发前剥离所有成员 mention。
- **单聊**：人类 ↔ Agent（含自定义 Agent）每条消息都触发该 Agent，无需 @；人类 ↔ 人类不触发。
- **群聊**：只触发消息中被 `@` 的 Agent（1 个或多个；按会话成员顺序逐个派发独立 trigger，各自 `agent` 绑定与 `agent_user_id`）；只 `@` 人类不触发；不含 @ 的消息作为普通群消息。
- Agent 自己发的消息永不触发。
- 自定义 Agent 的 `User.acp_agent` 作为 `AgentTrigger.agent` 下发（orchestrator 会固定对应 ACP planner/worker 绑定，未知绑定回退默认）；`AgentTrigger.agent_user_id` 让该 Agent 的进度/交付/错误反馈以它的 IM 身份发出；`User.instructions` 作为 `AgentTrigger.agent_instructions` 下发，成为该任务 Planner/Worker 的人设补充（`RootWork.agent_instructions`）。

## 种子数据

- 用户：`u_me` 你（需求人）、`u_lin` 林晓（产品经理）、`u_chen` 陈默（后端工程师）、`u_agent` 超级助手。
- 会话：`c_agent` 与超级助手单聊、`c_group` 研发协作群（含 Agent）、`c_lin` 与林晓单聊。
- 新用户/Agent 通过上面的 `POST` 接口创建并持久化（`JournalEvent::User`）。

## 环境变量

| 变量 | 默认 | 说明 |
|------|------|------|
| `IM_BIND` | `127.0.0.1:8081`（`start-all.ps1` 默认设为 `0.0.0.0:8081` 供局域网访问） | 监听地址 |
| `IM_DATA_DIR` | `projects/im-service/artifacts/data` | 持久化目录：`state.json`（+`.bak`，原子写+sync）、`journal.jsonl`（追加式 WAL，先 fsync 再写快照；加载按 snapshot→bak→journal replay 恢复） |
| `ORCHESTRATOR_URL` | `http://127.0.0.1:8082` | 触发与动作转发目标 |
| `IM_TRIGGER_TIMEOUT_MS` | `120000` | 触发请求超时（planner agent 首次调用可能 10–30s）；失败时向会话补一条 Agent 错误消息 |

## 运行与测试

```powershell
cargo run -p im-service
cargo test -p im-service
```

9 个单测：bootstrap 种子数据 + `/` 返回 SPA；内置触发规则；Feedback 新建与原地更新；单聊去重；卡片详情 history 渲染；持久化/备份回退/删除快照后 `journal.jsonl` 重放恢复消息；注册人类/Agent + 群成员增删 + 自定义 Agent 反馈归属；多 Agent mention 解析/路由与 `@` 人类不触发；Agent 人设 PATCH + CSV 批量导入（跳过重复/无效行）。


## v3 路由（本分支新增）

- `V3_URL`（或 `TRIGGER_ENGINE=v3`，默认 `http://127.0.0.1:8092`）：设置后消息触发转发到 agent-v3 `/api/v3/triggers`（带 `message_id/conversation_id/requester/agent_user_id/source`）；`/api/agent/actions` 中 `v3t_` 任务 id 的 accept/reject/cancel/approve/deny 转发到 agent-v3 对应接口。不设置时保持 v2 orchestrator 行为。
