# Super Agent 3.0 实验版：Router / Worker / Context Service（无 DAG）

> 分支：`feat/router-worker-context-v3`（worktree 开发，基于 `master` 的 2.0 文档/代码）
> 定位：Router/Worker/任务树/Context Service 新架构实现；**`start-all.ps1` 默认已统一切换为 Engine=v3**（`-Engine v2` 仅用于回退/对比），mock 可完整回归，真实 ACP agent 支持 opencode/codex/doubao。**怎么用见 [USER-GUIDE.md](USER-GUIDE.md)**。

## 为什么有 3.0

2.0 的问题：

- `Planner` 实质上在做技术规划（预生成 DAG/instruction/并行度），与“Main Session 只路由”的 Super Agent 理念不一致；
- Planner/Worker 带人设与常驻会话上下文，状态藏在进程/会话里，难以替换与重放；
- 上下文散落在 im-service/orchestrator/artifact/experience/workspace，AI 需要反复猜接口；
- DAG 预生成把“怎么拆任务”的决定提前锁死，Worker 自己无法按需调整。

3.0 实验：

1. **Router**：只路由（reply / clarify / dispatch），不拆任务、不写 DAG、不做技术方案；
2. **Worker**：无状态、无人设的纯执行者；每次 run 从 Context Pack 开始，进度写回 Context Service；
3. **任务树替代 DAG**：Worker 自己 `task_spawn` 子任务，`waiting_children` 后由系统在子任务完成时用 `worker.continue` Pack 唤醒父 Worker；
4. **Context Service**：把组织/项目/会话/任务/产物/经验/Agent 能力封装为统一 `ctx://` 资源与最短路径工具 `pack / read / search / write`；
5. **Skill + CLI**：`superagent-context` Skill 与 `scripts/sa_v3.py`，让 AI 一看就会调。

设计文档：[../2.0/CONTEXT-SERVICE.md](../2.0/CONTEXT-SERVICE.md)

## 已实现组件（本分支）

| 组件 | 端口 | 说明 |
|---|---|---|
| `projects/context-service` | `:8091` | 上下文服务：`POST /api/context/pack|read|search|write`、`GET /api/context/node|metrics`；资源森林 + 任务工作记忆（journal+snapshot）；只读投影 im/agent-v3/experience/orchestrator |
| `projects/agent-v3` | `:8092` | Router/Worker/Task Tree：`/api/v3/triggers`、`/tasks`、`/status`、`/messages`、`/control`、`/acceptance`、`/permission`、`/direct`、`/spawn`、`/report`、`/events`(SSE)、`/audit`、`/metrics`；确定性绑定 + Inbox + Status Responder + 验收/返工/权限 + 直连 lane；`mock` 或 `acp` executor；IM 反馈/产物上传/经验采集可选接入 |
| `scripts/sa_v3.py` | — | 供 ACP Worker 通过 shell 调用上下文/任务工具的 CLI（与未来 MCP 工具同参） |
| `skills/superagent-context/SKILL.md` | — | 配套 Skill：黄金规则、场景→最短调用、预算、写回/etag、不可做 |
| `scripts/start-v3.ps1` / `stop-v3.ps1` | — | 启动/停止 v3 两个服务（可与 v2 栈 8081..8089 共存）；`start-all.ps1 -Engine v3` 可整套启动并让 IM 走 v3 |
| `im-service`（本分支） | `:8081` | 新增 `V3_URL` / `TRIGGER_ENGINE=v3`：消息触发转发到 v3，卡片 accept/reject/cancel 动作转发到 v3 对应接口 |
| `admin-console`（本分支） | `:8088` | 新增「v3 任务与事件」页：任务/子任务/Inbox/验收/权限/产物、指标、审计、操作按钮、追加消息、直连会话；`/api/v3/*` 代理 |
| `scripts/compare_v3.py` | — | 自动起 v2 确定性栈 + v3 服务，跑同一组场景，输出对比结果 |

### 测试

```powershell
cargo test -p context-service   # 3 passed：pack（含 active_tasks/inbox）、read/write/etag/persistence/search、只读拒绝
cargo test -p agent-v3          # 11 passed：任务树、绑定/Inbox/状态、澄清、needs_input、验收返工、多任务消歧/扇出、取消竞态/确认重开、权限、IM 反馈/产物/经验/直连/SSE/审计
cargo test -p im-service        # 17 passed：含 v3 触发转发与卡片动作转发测试
cargo test -p admin-console     # 代理与控制台
```

## 运行

完整启动与使用方法见 **[USER-GUIDE.md](USER-GUIDE.md)**。最短路径：

```powershell
# 整套栈 + IM 消息走 v3（确定性 mock executor）
pwsh scripts/start-all.ps1 -Deterministic
# 或只启动 v3 服务（默认 mock executor，确定性，无 LLM）
pwsh scripts/start-v3.ps1
# 打开演示台（可视化看任务树 / Context Pack / 指标）
# http://127.0.0.1:8092/demo

# 或命令行触发
# 触发
# POST http://127.0.0.1:8092/api/v3/triggers {"text":"帮我调研 Rust Web 框架并输出对比报告","conversation_id":"c_agent"}
# 查看
# GET  http://127.0.0.1:8092/api/v3/tasks/<task_id>
# 上下文
# python scripts/sa_v3.py pack --purpose worker.start --task <task_id>
# 停止
pwsh scripts/stop-v3.ps1
```

## 演示台（可视化）

启动 v3 后打开 `http://127.0.0.1:8092/demo`：

- 顶部按钮：`说“你好” → reply`、`说“帮我处理一下” → clarify`、`调研 Rust Web 框架 → dispatch/任务树`；
- 任务树卡片：根任务 + Worker 自拆的子任务、状态、attempt/duration、checks/summary；
- 点击任务上的「查看 Worker Context Pack」：显示 `worker.continue` 的实际注入条目（contract/progress/evidence/subtasks/thread/experience/tools）；
- 指标卡：触发/路由、Worker 运行、任务树、Context Service pack/read/write、上下文调用与 pack 字符数。
- 截图：`docs/versions/3.0/assets/v3-demo.png`。

> 指标为进程内计数（重启 agent-v3 会清零，任务与工作记忆仍持久化）。

## 对比 v2 vs v3（可重复）

```powershell
# 需要 8081..8089 空闲（先停掉运行中的栈：pwsh scripts/stop-all.ps1）
cargo build --workspace
python scripts/compare_v3.py
# 结果：docs/versions/3.0/COMPARE-RESULT.md + .run/compare/result.json
```

对比口径、指标定义、真实 LLM 对比方案见 [COMPARE.md](COMPARE.md)；最新一次实测结果见 [COMPARE-RESULT.md](COMPARE-RESULT.md)。

任务后续消息（follow-up）与“周报进度如何”如何绑定回同一任务：见 [TASK-BINDING.md](TASK-BINDING.md)。

交互全景、问题清单与交互模型：见 [INTERACTION-REVIEW.md](INTERACTION-REVIEW.md)（一页式评审文档：9 个模型+关键问题+12 个决策）、[INTERACTION-MODEL.md](INTERACTION-MODEL.md)、[INTERACTION-QUESTIONS.md](INTERACTION-QUESTIONS.md)（Q1–Q90）、[INTERACTION-MODELS.md](INTERACTION-MODELS.md)（模型决策变量与建议默认）。

## 当前边界（诚实说明）

- 对比默认使用确定性 mock 执行器（v2 的 `-Deterministic` mock agent 与 v3 的 mock router/worker），**证明的是架构行为差异与可运行性**，不代表真实 LLM 下的成功率/耗时。
- `V3_EXECUTOR=acp` 已用真实 `opencode` / `codex` / `doubao` 验证：单 Worker 建文件任务、Inbox 追加返工（同任务 attempt=2）、artifact 上传、直连持久会话 resume 全部通过（opencode/codex/doubao 各自实测，详见 `USER-GUIDE.md` §8.1 与 `IMPLEMENTATION-STATUS.md` §3.4）；**真实 LLM 自动拆子任务树尚未专项验证**。`codex` 依赖本机 CCR 桌面应用运行（:3456）。
- 已接入：im-service 触发与卡片动作转发（WebUI 私聊/群 @）、Admin Console v3 页面、artifact 上传、experience draft 采集、SSE 事件流、审计日志。**未接** Mattermost/飞书宿主插件；Mattermost 需要宿主侧转发到 im-service/agent-v3。
- 权限：任务级 `needs_permission` + 人工 approve/deny 重跑已实现；ACP 进程内挂起式交互审批未改 bridge（直连 ACP lane 默认不自动批准权限）。
- 未做：多数字员工互触发防循环、预算/并发队列限流、细粒度权限 token/作用域；v3 默认只绑定 `127.0.0.1`。
- v2 代码路径保留在分支内未删（用于对比与回退）。

**交互设计全集（合并版，单文件自包含）**：见 [INTERACTION-FULL.md](INTERACTION-FULL.md)（9 个模型 + 决策变量/建议默认 + 任务绑定与直连 + 场景全景表 + Q1–Q90 问题库）。

**使用指南（启动/IM/Admin/API/配置/排错）**：见 [USER-GUIDE.md](USER-GUIDE.md)。

**九个交互场景（M0–M8）测试清单**：见 [TEST-9-SCENARIOS.md](TEST-9-SCENARIOS.md)。

**实现现状核查（对照 9 个交互模型/Q1–Q90 的支持矩阵与仍未完成项）**：见 [IMPLEMENTATION-STATUS.md](IMPLEMENTATION-STATUS.md)。
