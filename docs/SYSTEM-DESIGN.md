# Super Agent IM 系统设计（MVP 落地版）

> 目标：直接对话 → 调用 Agent 干活 → 交付可验收的产出物。
> 方案：官方 `dsh-superagent-prototype` 概念 + Worker 工作体系 v11 的**混合处理**，
> 用 Rust workspace 拆成 4 个可独立部署的服务 + 共享契约 + 内嵌 Web 客户端。
>
> 相关文档：[ARCHITECTURE.md](ARCHITECTURE.md)（概念）、[WORKER-DESIGN.md](WORKER-DESIGN.md)、
> [SUPERAGENT-COMPARE.md](SUPERAGENT-COMPARE.md)、[IM-CLIENT-OPTIONS.md](IM-CLIENT-OPTIONS.md)（IM 选型）。

## 1. 全景

```text
                        浏览器（http://127.0.0.1:8081）
                        ┌───────────────────────────────┐
                        │ Web SPA（内嵌在 im-service）    │
                        │ 会话列表｜聊天/卡片｜工作台      │
                        └───────────┬───────────────────┘
                          REST + WebSocket(/ws)
                                    ▼
┌─────────────────────────────────────────────────────────────────────┐
│ im-service :8081          IM 网关 + 前端托管 + 实时广播               │
│  users / conversations / messages（state.json）                     │
│  触发规则：Agent 单聊全部触发；群聊仅 @超级助手/@agent 触发            │
└───────────────┬──────────────────────────────▲──────────────────────┘
   POST /api/triggers（异步）                   │ POST /internal/agent/events
                ▼                               │（AgentFeedback 回调）
┌─────────────────────────────────────────────────────────────────────┐
│ agent-orchestrator :8082   混合领域内核（无状态 worker 之上的有状态调度）│
│  意图识别 reply/confirm/plan → 模板拆 DAG → ready set 并发调度        │
│  max_parallel / 重试退避 / 验收策略 auto|rule|human                  │
│  人工验收：accept / reject（带修订意见返工）/ cancel                   │
│  roots.json + events.jsonl（append-only）                            │
└───────────────┬──────────────────────────────┬──────────────────────┘
   POST /api/execute（每节点一次）                │ POST /api/artifacts（上传）
                ▼                              ▼
┌──────────────────────────────┐   ┌──────────────────────────────────┐
│ agent-runtime :8083          │   │ artifact-service :8084            │
│ 无状态 worker 执行器          │   │ 内容寻址/SHA-256 + blobs + index   │
│ 确定性 demo worker（默认）    │   │ 上传/列表/元数据/下载，CORS 开放    │
│ 可选 DeepSeek 起草文档       │   │ index.json + files/               │
└──────────────────────────────┘   └──────────────────────────────────┘
```

共享契约：`projects/contracts`（crate `super-agent-contracts`），所有服务只通过其中的 DTO 通信；
Web 资源：`projects/web-client`（crate `web-client`），通过 `include_str!` 编译进 `im-service` 二进制。

### 为什么这样拆

| 服务 | 变化原因 | 状态 | 可替换性 |
|------|---------|------|---------|
| im-service | UI/IM 形态、触发规则 | 有状态（JSON） | 高：换 Tailchat/Mattermost 只重写适配器 |
| agent-orchestrator | 调度策略、验收策略 | 有状态（roots + events） | 中：领域核心，保留 |
| agent-runtime | 模型、工具、worker 能力 | **无状态** | 高：可横向扩容，换模型/真实编码 worker |
| artifact-service | 存储后端 | 有状态（index + blobs） | 高：换 S3/OSS 不改调用方 |
| contracts | 跨服务协议 | 纯库 | 版本化演进 |

## 2. 混合领域模型

### 2.1 来自官方 `dsh-superagent-prototype` 的概念

- **Source → Trigger 入口**：所有外部消息先标准化为 `AgentTrigger`，再做意图判定；
  避免把「聊天」和「干活」混在一起。
- **Ticket 式 root + attempts**：一个根任务（`RootWork`）拆成 `WorkNode`，
  每个节点记录 `attempt`；失败重试和人工驳回返工都有明确次数与历史。
- **Attention / 验收门**：只在必要时把决策交给人（`verify_ready` 待验收），
  人工动作通过统一 `AgentAction` 进入。
- **Single writer + 事件**：orchestrator 独占 root 状态写入；`events.jsonl` 只追加不修改。

### 2.2 来自 Worker 工作体系 v11 的概念

- **DAG = 节点 + 依赖边**：模板一次性建图，建图后不可变；范围变更走「取消旧任务 + 新任务」。
- **ready set + max_parallel**：只有依赖全部 `done` 的节点可调度，按计划顺序取满并行上限。
- **验收策略**：`auto`（默认，自检通过即交付）/ `rule`（检查项全部通过即交付）/ `human`（等待人工）。
- **统一 Feedback 回写**：orchestrator 不直接写 IM 数据库，`AgentFeedback{message_id?}` 决定新建还是原地更新卡片。
- **安全网 waker**：定时扫 `Running` 的 root 重新拉起；启动时把遗留 `Running` 节点回收为 `Pending`（不重复计 attempt）。

### 2.3 意图三通道（入口分类）

| 意图 | 示例 | 行为 |
|------|------|------|
| `reply` | “你好” / “你是谁” / “谢谢” / 纯信息问题 | Agent 直接回复，不建任务 |
| `confirm` | “帮我处理一下” / “做一下” / 空消息 | 回确认卡片 + 可点击提示，不建任务 |
| `plan` | “帮我调研 Rust Web 框架并输出对比报告” | 建 DAG，调度执行，产出交付物 |

验收策略由同一条消息解析：含「人工验收 / 我来验收」→ `human`；含「规则验收」→ `rule`；默认 `auto`。

### 2.4 DAG 模板

| 领域 | 触发词（节选） | 节点 |
|------|--------------|------|
| Research | 调研 / 研究 / 对比 / 报告 / 模板 / 周报 … | `collect` + `compare`（并行）→ `draft` → `verify` |
| Code | 代码 / 实现 / 开发 / 接口 / api / bug / 服务 … | `design` → `build` → `test` → `doc` |
| Generic | 其他明确工作 | `analyze` → `produce` → `verify` |

### 2.5 生命周期

```text
message(发送) ─▶ im-service 保存并广播 message.created
             ─▶ should_trigger? ──否──▶ 结束（普通群聊/普通单聊）
                    │是（剥离 @mention 文本）
                    ▼
             POST /api/triggers ─▶ reply: Agent 消息
                                ├▶ confirm: Confirm 卡片
                                └▶ plan: 建 DAG
                                         │
      ┌──────────────────────────────────┴─────────────────────────────┐
      │ run_root 循环：取 ready 节点 ≤ max_parallel → 并发 POST runtime │
      │  runtime 返回 report/manifest 草稿 → orchestrator 上传 artifact  │
      │  成功→ Done；失败 attempt<max → Pending 退避重试；否则 Failed      │
      │  每步：写 roots.json、追加事件、原地更新 Work DAG 卡片             │
      └──────────────────────────────────┬─────────────────────────────┘
                                         ▼
      finalize_root：汇总 artifacts/checks/node_summaries → DeliveryBundle
        acceptance=auto/rule → Closed，发 Delivery 卡（接受人与来源）
        acceptance=human     → Verifying + Pending，发待验收 Delivery 卡
                                 │ 用户 accept / reject / cancel
              accept → Closed；reject → 带 revision_note 重置 draft/produce/doc/verify
                       重新执行（artifact digest 变化）→ 再次待验收
```

## 3. 各服务实现要点

### 3.1 contracts（`projects/contracts`）

`User / Conversation / ChatMessage / Card::{Work, Delivery, Confirm} / ArtifactMeta /
AgentTrigger / AgentFeedback / AgentAction / ExecuteRequest / ExecuteResponse / CheckResult / Usage`，
`new_id(prefix)` 生成 `prefix_` + 12 位十六进制；`now_iso()` 秒级 UTC RFC3339。
`Card` 用内部标签 `type: "work" | "delivery" | "confirm"`，方便前端和以后适配器映射。

### 3.2 im-service（:8081，有状态）

- 种子数据：用户 `u_me`（你）、`u_lin`（林晓·产品）、`u_chen`（陈默·后端）、`u_agent`（超级助手）；
  会话：与超级助手单聊 `c_agent`、研发协作群 `c_group`、与林晓单聊 `c_lin`。
- 接口：
  - `GET /health`、`GET /api/bootstrap`（me/users/conversations/各会话最近 80 条）
  - `GET /api/users`
  - `POST /api/conversations`（`{kind,title,member_ids}`；单聊按成员集合去重）
  - `GET /api/conversations/{id}/messages`
  - `POST /api/conversations/{id}/messages`（`{sender_id,content}`；落库、广播、按规则异步触发 Agent）
  - `POST /api/agent/actions`（原样代理 orchestrator `/api/actions`，透传状态码/响应体）
  - `POST /internal/agent/events`（`AgentFeedback` → 新建或更新 Agent 消息 → 返回 `FeedbackAck`）
  - `GET /ws`（`hello` / `message.created` / `message.updated` / `conversation.created`）
  - `GET /`、`/styles.css`、`/app.js`（内嵌 SPA）
- 触发规则：`Direct` 且成员含 Agent → 全部消息触发；`Group` 且含 Agent → 文本含 `@超级助手 | @agent | @super-agent` 才触发；其他不触发。
- 调度失败兜底：调用 orchestrator 失败时向会话补一条 Agent 错误消息说明原因。
- 持久化：`projects/im-service/artifacts/data/state.json`。

### 3.3 agent-orchestrator（:8082，有状态）

- `POST /api/triggers`：幂等（`trigger_id` 去重）；三通道分流；`plan` 建图后立即返回 `root_work_item_id`，执行异步。
- `POST /api/actions`：`accept` / `reject` / `cancel`；非法状态返回 400 与中文原因。
- `GET /api/roots`、`GET /api/roots/{id}`：查询任务全量状态（含节点结果、bundle、revision_note）。
- `GET /health`：root 数、活跃 root 数。
- 调度：每轮把 ready 节点置 `Running`、`attempt += 1`，并发调用 runtime；整批返回后一次写状态并推送 Work 卡；
  重试按 `ORCH_RETRY_DELAY_MS` 退避；`ORCH_MAX_ATTEMPTS` 用尽后节点 `Failed`，root 收口为 `Failed` 并告知用户可重新发起。
- 校验：runtime 返回任何 `passed=false` 的检查都视为节点失败并触发重试。
- 验收：`auto` → `acceptance_by=bfa:auto`；`rule` → `bfa:rule:checks-passed`；`human` → 等待；人工动作后 `acceptance_by=user:<name>`。
- 驳回：保留上游（如 collect/compare/build/test 中未重置的）结果，只重置交付与校验节点；清空 bundle；
  `revision_note` 传入后续每个 `ExecuteRequest`，runtime 在报告中写入「针对上一轮驳回意见的修订」。
- 持久化：`projects/agent-orchestrator/artifacts/data/{roots.json,events.jsonl}`；
  `events.jsonl` 事件包括 `root.created/node.started/node.completed/node.failed/node.retry_scheduled/root.verify_ready/root.closed/root.failed/root.cancelled/acceptance.accepted/acceptance.rejected` 等。

### 3.4 agent-runtime（:8083，无状态）

- `POST /api/execute`（`ExecuteRequest` → `ExecuteResponse`）；`GET /health` 暴露当前 executor。
- 节点类型：`collect / compare / draft / produce / doc / verify / test / design / build / analyze`；
  默认确定性 demo worker，根据节点类型、请求文本和依赖结果生成摘要；
  `draft | produce | doc` 生成真实产物：
  - `delivery-report.md`：按领域（Research / Code / Generic）生成结构化 Markdown，带主题关键词、依赖摘要、修订说明；
  - `delivery-manifest.json`：`root_id / work_item_key / title / request / sector / attempt / revision_note / artifacts`。
- 可选 DeepSeek：配置 `DEEPSEEK_API_KEY`（可选 `DEEPSEEK_BASE_URL`、`DEEPSEEK_MODEL`）后，
  交付文档尝试调用 `chat/completions` 润色/起草；失败自动回退确定性生成，不阻塞交付。
- `RUNTIME_STEP_DELAY_MS`（默认 700）模拟 worker 耗时，便于观察 DAG 推进；测试与 smoke 用 0/300。

### 3.5 artifact-service（:8084，有状态）

- `POST /api/artifacts`（`ArtifactUpload{root_id,name,media_type,content}`）→ `ArtifactMeta`
- `GET /api/artifacts`（可按 `?root_id=` 过滤）、`GET /api/artifacts/{id}`、`GET /api/artifacts/{id}/download`
- SHA-256 摘要、按 id 存 blobs、`index.json` 元数据索引；下载设置 `Content-Disposition` 支持中文文件名（RFC 5987）。
- `ARTIFACT_PUBLIC_URL` 决定 `ArtifactMeta.url` 的前缀，容器/远程部署时改成对外地址。

### 3.6 web-client（内嵌 SPA）

- 三栏布局：深色会话栏（发起群聊/单聊、未读点、最近消息预览）、聊天流（消息气泡 + Agent 卡片）、右侧工作台（选中任务的 DAG、交付摘要、交付物下载、自检结果）。
- 卡片：
  - **Work DAG 卡**：策略标签、状态 pill、进度条、节点列表（状态点、描述、依赖/尝试次数、摘要）、进行中可取消；
  - **Delivery 卡**：交付摘要、交付物列表（大小、SHA-256 前 12 位、下载链接）、自检结果、验收状态；
    待验收时显示「接受交付 / 驳回并返工」，驳回弹出输入意见；
  - **Confirm 卡**：问题 + 可点击提示（自动带入输入框；群聊自动补 `@超级助手`）。
- 快捷指令随会话类型变化：Agent 单聊 / 含 Agent 群聊 / 普通会话；工作台空状态展示流程与示例指令。
- 实时：启动 `GET /api/bootstrap`，随后 WebSocket 接收增量事件；按消息 id 幂等 upsert；兜底重连。
- 安全：所有动态文本经 `escapeHtml`；无外部 CDN/字体依赖，离线可用。

## 4. 运行与验证

环境：Rust 1.92+ / Cargo（Edition 2024）、PowerShell 7；浏览器验收用本机 Chrome + 全局 Playwright（仅 `ui-check.mjs` 需要）。

```powershell
# 一键构建 + 启动 4 个服务（首次清空演示数据）
pwsh scripts/start-all.ps1 -Fresh
# 打开 http://127.0.0.1:8081 ；默认选中与「超级助手」的单聊

pwsh scripts/stop-all.ps1
```

分步运行/自定义：

```powershell
cargo run -p artifact-service      # :8084
cargo run -p agent-runtime         # :8083
cargo run -p agent-orchestrator    # :8082
cargo run -p im-service            # :8081
```

自动化验证（本次交付已全部执行并通过）：

| 命令 | 覆盖 | 结果 |
|------|------|------|
| `cargo test --workspace` | 契约、artifact、runtime、orchestrator 领域规则、im-service（HTTP 路由/触发规则/卡片更新/去重）、web-client 资源 | 18 passed |
| `cargo clippy --workspace --all-targets` | 静态检查 | 0 warnings |
| `pwsh scripts/e2e-smoke.ps1` | API 全链路：健康、bootstrap、reply/confirm/plan、DAG 交付、artifact 下载、人工驳回→返工新摘要→接受、群聊普通消息不触发 vs @ 触发、建群、事件日志 | 40 项断言全 PASS |
| `node scripts/ws-check.mjs` | WebSocket `hello` + 用户/Agent `message.created` 实时事件 | PASS |
| `node scripts/ui-check.mjs` | 真实浏览器（Chrome headless）：加载、发需求、DAG 卡、交付卡、artifact 链接、工作台、人工驳回→接受、建群 + @ 触发、无控制台错误 | 20 项 PASS + 6 张截图 |

截图（`docs/assets/`）：

| | |
|---|---|
| ![首屏](assets/ui-01-home.png) | ![自动验收交付](assets/ui-02-delivery.png) |
| ![待人工验收](assets/ui-03-pending-verify.png) | ![驳回返工后](assets/ui-04-reworked.png) |
| ![接受交付](assets/ui-05-accepted.png) | ![群聊 @ 触发](assets/ui-06-group.png) |

### 环境变量

| 服务 | 变量 | 默认值 |
|------|------|--------|
| artifact-service | `ARTIFACT_BIND` / `ARTIFACT_DATA_DIR` / `ARTIFACT_PUBLIC_URL` | `127.0.0.1:8084` / `projects/artifact-service/artifacts/data` / `http://<bind>` |
| agent-runtime | `RUNTIME_STEP_DELAY_MS` / `DEEPSEEK_API_KEY` / `DEEPSEEK_BASE_URL` / `DEEPSEEK_MODEL` | `700` / 未设置（确定性 worker）/ `https://api.deepseek.com` / `deepseek-chat` |
| agent-orchestrator | `ORCH_BIND` / `ORCH_DATA_DIR` / `RUNTIME_URL` / `ARTIFACT_URL` / `IM_URL` / `ORCH_MAX_ATTEMPTS` / `ORCH_RETRY_DELAY_MS` / `ORCH_SWEEP_MS` | `127.0.0.1:8082` / `projects/agent-orchestrator/artifacts/data` / `http://127.0.0.1:8083` / `http://127.0.0.1:8084` / `http://127.0.0.1:8081` / `3` / `400` / `1000` |
| im-service | `IM_BIND` / `IM_DATA_DIR` / `ORCHESTRATOR_URL` / `IM_TRIGGER_TIMEOUT_MS` | `127.0.0.1:8081` / `projects/im-service/artifacts/data` / `http://127.0.0.1:8082` / `15000` |

## 5. 当前边界与下一步

**已知边界（MVP 有意取舍）**

- 身份固定在 `u_me`，无登录/鉴权；所有 API 与 CORS 目前开放，仅适合本机/内网演示。
- 持久化是每服务单进程 JSON + 进程内锁；WS 广播是单实例 `tokio::broadcast`，多实例需换 Centrifugo/Redis/NATS。
- agent-runtime 的默认 worker 是确定性演示实现（不是真正的检索/编码工具调用环）；DeepSeek 只用于文档生成且为可选。
- 群聊没有「多人同时 @ 同一任务」的会话上下文聚合；每条触发独立建 root。
- 没有文件/图片上传、消息编辑/撤回、分页历史（每会话取最近 80 条）、已读回执。

**下一步优先级**

1. 鉴权与多用户（OIDC/邮箱登录），会话成员权限，artifact 下载签名；生产配置关闭开放 CORS。
2. 存储升级：roots/events 用 Postgres（事件表 + 状态表），artifact blobs 用 S3/OSS，IM 消息用同一数据库或独立存储。
3. 编排放大：事件总线 outbox、分布式锁/租约、真正可横向扩展的 runtime worker（工具调用、代码沙箱、测试命令）。
4. 体验：交付物在线预览（Markdown/代码/表格）、@ 多个 Agent、任务列表页（跨会话查看所有 root）。
5. 可选接入：按 [IM-CLIENT-OPTIONS.md](IM-CLIENT-OPTIONS.md) 的路线把 im-service 替换为 Tailchat 插件适配器或给现有 IM 做机器人桥。
