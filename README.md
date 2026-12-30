# super-agent-parctices

Super Agent IM 的可运行工程实践：人在 IM 里提需求、看交付、做验收；Planner 与 Worker 作为两类 Agent job，共享上下文完成规划、执行、验证与部署。

> **版本：2.0（产品化演进）** — 1.0 MVP 文档已实际迁移并冻结归档到 [`docs/versions/1.0/`](docs/versions/1.0/README.md)；2.0 新增组织/部门/成员/数字员工管理与 IM 互通，概念与设计见 [`docs/versions/2.0/`](docs/versions/2.0/README.md)，版本索引见 [`docs/README.md`](docs/README.md)。

## 先看这里：怎么读文档

核心文档 5 篇，每篇只回答一类问题，不重复讲同一件事：

| 文档 | 回答的问题 | 你会看到什么 |
|---|---|---|
| **[docs/versions/1.0/ARCHITECTURE.md](docs/versions/1.0/ARCHITECTURE.md)** | 系统有哪些角色/组件？它们怎么分层、怎么通信？Planner 和 Worker 具体怎么跑？ | 概念词典、静态分层图、进程/组件数据流图、**Planner 与 Worker 各自的组件数据流图和时序图**、失败/回退、验收状态机 |
| **[docs/versions/1.0/CONTEXT-LAYER.md](docs/versions/1.0/CONTEXT-LAYER.md)** | 上下文到底是什么？Planner/Worker/人怎么共享？原生会话怎么读、怎么转格式、怎么注入？ | `ContextEntry` 上下文板、`ContextAdapter`/`ContextBridge` SPI、原生格式表、注入时序、安全与恢复 |
| **[docs/versions/1.0/ACP-RUNTIME.md](docs/versions/1.0/ACP-RUNTIME.md)** | ACP 后端怎么接？gateway/bridge 暴露什么端点？worker 长任务、超时取消、断点续跑、产物、checks、部署怎么规则化？ | 端点表、ACP 会话过程、超时/取消/`RESUME`、`deploy.json` 部署监管、适配器启动 |
| **[docs/versions/1.0/SYSTEM-DESIGN.md](docs/versions/1.0/SYSTEM-DESIGN.md)** | 业务对象、状态机、完整 API、持久化防丢、配置项、启动/测试命令和验证证据是什么？ | 领域模型、状态机、API 参考、WAL/备份/恢复、环境变量表、验证记录 |
| **[docs/versions/1.0/BEST-PRACTICES.md](docs/versions/1.0/BEST-PRACTICES.md)** | 什么算“最佳”？Planner 如何决定拆不拆/怎么拆？上下文有哪些类型与怎么载入？ | `reply/confirm/act/plan` 四档执行模式与路由规则、过度拆分红线、拆分质量护栏与评估集、11 类上下文与按角色 `ContextPack`、SSH 探测案例复盘、路线图 |

- IM UI 对比 POC（Mattermost vs Zulip，保留旧 WebUI 并行测试）：[docs/versions/1.0/IM-POC.md](docs/versions/1.0/IM-POC.md)。
- 当前版本 2.0 文档（组织、人、数字员工、IM 互通与路线图）：[docs/versions/2.0/README.md](docs/versions/2.0/README.md)；1.0 MVP 文档归档：[docs/versions/1.0/README.md](docs/versions/1.0/README.md)。
- 产品参考调研（Orca / Slack Code / OpenHands / Copilot / Mattermost Agents 等，以及我们的取舍）：[docs/versions/1.0/PRODUCT-RESEARCH.md](docs/versions/1.0/PRODUCT-RESEARCH.md)。
- UI 设计统一方案（参考 Mattermost 与飞书 H5）：[docs/versions/1.0/UI-DESIGN.md](docs/versions/1.0/UI-DESIGN.md)；参考源码/观察素材在 [references/](references/README.md)。
- 子项目分工与端口：[projects/README.md](projects/README.md)；每个子项目 `projects/<name>/docs/README.md` 只写自己的边界和入口。
- 历史/背景资料：[docs/versions/1.0/VISION.md](docs/versions/1.0/VISION.md)、[docs/versions/1.0/IM-CLIENT-OPTIONS.md](docs/versions/1.0/IM-CLIENT-OPTIONS.md)、[docs/versions/1.0/SUPERAGENT-COMPARE.md](docs/versions/1.0/SUPERAGENT-COMPARE.md)、[docs/versions/1.0/CONVENTIONS.md](docs/versions/1.0/CONVENTIONS.md)。

## 30 秒理解

```text
人在 IM 提需求/验收
   ↓
orchestrator 记录共享上下文，把任务作为 AgentJob 交给 AgentRegistry
   ├─ AgentJob::Planner → AcpAgent → acp-gateway → acp-bridge → ACP 适配器进程（planner）→ 决策 reply/confirm/act/plan
   └─ AgentJob::Worker  → AcpAgent → acp-gateway → acp-bridge → ACP 适配器进程（worker，共享工作区）→ 产物/checks/trace
   ↓
共享上下文回写 → 工单/产物/交付卡片 → 人工验收（auto / rule / human）
```

几个容易混淆的概念先定清（完整定义见 [docs/versions/1.0/ARCHITECTURE.md](docs/versions/1.0/ARCHITECTURE.md)）：

- **Agent 是中心抽象，不是 Worker**；Planner 和 Worker 只是 `AgentJob` 的 role。
- **ACP 是 Agent 的一种实现**（`projects/acp-agent` 的 Rust 类型 `AcpAgent`），不是抽象层；`acp-gateway`/`acp-bridge` 是 ACP driver；外部工具进程统一称 **ACP 适配器进程**，不再用大小写变体称呼两种东西。
- **共享上下文**的权威存储在 orchestrator；`agent-context` 负责原生会话读取/格式转换/注入与 `AGENT_CONTEXT.md` 渲染。

## v3 实验分支（Router / Worker / Context Service，无 DAG）

当前工作树分支 `feat/router-worker-context-v3` 在保留 v2 的同时新增了 v3 垂直切片：

- `projects/context-service`（`:8091`）：`context_pack / read / search / write` 上下文服务（资源森林 + 任务工作记忆）
- `projects/agent-v3`（`:8092`）：无状态 Router + 无状态 Worker + Worker 自拆任务树（无 Planner、无 DAG）
- `scripts/sa_v3.py` + `skills/superagent-context/SKILL.md`：Worker 上下文/任务 CLI 与配套 Skill
- `scripts/start-v3.ps1` / `stop-v3.ps1`：启动/停止 v3 服务
- `python scripts/compare_v3.py`：一键对比 v2（Planner+DAG）vs v3（Router/Worker+Context）确定性场景
- 文档：`docs/versions/3.0/README.md`、`docs/versions/3.0/COMPARE.md`、`docs/versions/3.0/COMPARE-RESULT.md`

## 快速开始

> **第一次用、不知道从哪下手？** 看 [2.0 使用指南](docs/versions/2.0/USER-GUIDE.md)，或直接运行一键脚本（服务没起会自动启动并保留数据，然后打开浏览器）：

```powershell
pwsh scripts/open-admin.ps1
# → http://127.0.0.1:8088（左侧「快速上手」有 7 步图文引导）
```

```powershell
# 真实 opencode 模式（本机需已登录 opencode）
# 默认启动保留已持久化数据；-Fresh 在默认数据目录非空时会拒绝清空
pwsh scripts/start-all.ps1
# 本机 Web: http://127.0.0.1:8081
# 独立 Admin Console: http://127.0.0.1:8088（组织/部门/协作团队/项目与频道绑定/成员与数字员工/IM 账号映射/Agents/任务/审计/经验库/系统状态）
# 启动日志还会打印 web client / admin console (LAN) 地址；其他机器可访问 LAN IP:8081 / :8088
# 可选：$env:ADMIN_CONSOLE_TOKEN = "..." 后启动，为 Admin Console API 启用 X-Admin-Token 令牌门
# 经验库验证：任务完成后自动采集 Case，可在 Admin Console「知识 → 经验库」审核发布；跑 pwsh scripts/verify-experience.ps1 验证闭环

# 查看 Agent 池、AgentDefinition 与会话共享上下文
Invoke-RestMethod http://127.0.0.1:8082/api/agents
Invoke-RestMethod http://127.0.0.1:8082/api/contexts/c_agent
Invoke-RestMethod http://127.0.0.1:8082/api/runtime

# 停止
pwsh scripts/stop-all.ps1

# 备份恢复：-Fresh 会先把数据备份到 .run/backups/<timestamp>/；latest 只匹配时间戳目录
pwsh scripts/start-all.ps1 -RestoreBackup latest
# 确需清空生产数据：显式加 -ForceReset（先备份）；测试/实验请用隔离数据目录 -DataRoot
# pwsh scripts/start-all.ps1 -Fresh -ForceReset
# pwsh scripts/start-all.ps1 -Fresh -DataRoot .run/test-data/demo
```

确定性回归（不调用模型，仍走真实 `AgentRegistry → AcpAgent → acp-gateway → acp-bridge → ACP stdio`，只把 ACP 适配器进程换成 `scripts/mock-acp-agent.mjs`）：

```powershell
pwsh scripts/start-all.ps1 -Fresh -Deterministic -StepDelayMs 60 -DataRoot .run/test-data/e2e
pwsh scripts/e2e-smoke.ps1 -DataRoot .run/test-data/e2e
node scripts/ui-collab-check.mjs
node scripts/ui-check.mjs
node scripts/ui-layout-check.mjs
node scripts/ws-check.mjs
pwsh scripts/verify-interactions.ps1 -NoBuild

# 批量导入同事（人类成员）：CSV 列 name,title
pwsh scripts/import-people.ps1 -Csv scripts/examples/people.csv
```

真实 ACP 端到端：

```powershell
pwsh scripts/verify-opencode.ps1 -NoBuild      # 真实 opencode planner + worker
pwsh scripts/verify-todolist.ps1 -NoBuild      # 群聊 TodoList 全栈（真实 opencode；跑完保留服务与已部署应用并打印访问链接；加 -StopAfter 才清理）
```

### 多 Agent 与自然语言路由

默认 `scripts/start-all.ps1 -NoBuild` 会加载 `scripts/examples/agents.json` 与 `scripts/examples/orchestrator-agents.json`，可用 Agent：

| id | 适配器 | 本机接入方式 |
|---|---|---|
| `opencode` | `opencode acp` | 内置默认；本机已登录 opencode |
| `dsh` | `node projects/acp-bridge/code/adapters/dsh-acp.mjs` | 读取 `~/.dsh/.credentials.yaml` 与 `dsh-acp.patch.yml`，经本地 CCR（CUS provider） |
| `codex` | `codex-acp` | `@agentclientprotocol/codex-acp`，经本地 CCR |
| `pi` | `node projects/acp-bridge/code/adapters/pi-acp.mjs` | 隔离 `PI_CODING_AGENT_DIR=.run/im-poc/pi-agent`，经 CCR；会话不写默认 `~/.pi/agent` |
| `zcode` | `node projects/acp-bridge/code/adapters/zcode-acp.mjs` | headless `zcode -p/-c`；从 `~/.zcode/cli/db/db.sqlite` 读取/恢复会话；无思考流 |
| `workbuddy` | `codebuddy --acp --model custom-local:zhipu-anthropic/glm-5.3-flash` | 使用 `~/.codebuddy/models.json` 中的 CCR 自定义模型，无需腾讯登录 |
| `claudecode` | `claude-agent-acp` | `@agentclientprotocol/claude-agent-acp@0.120.1`，复用 `~/.claude/settings.json` 的 Claude Code / CCR 配置 |

> 原 `trae`（`traecli acp serve`）已移除：本机没有 TRAE CLI 登录态，且 TRAE CLI 需要企业版或 Lite/Pro/Pro+/Ultra 会员资格；改由 `claudecode` 替代。

在 IM 里可以直接用自然语言指定 Agent（不必记斜杠命令）：

- `用 dsh 帮我创建文件 a.txt` / `让 codex 看看项目`：仅本次任务使用指定 Agent，planner 与全部 worker 节点都固定为它。
- `接下来都用 pi` / `换成 claudecode 吧`：把当前 IM 会话的默认 Agent 设为指定 Agent，后续消息沿用。
- `恢复默认`：清除会话级偏好，回到平台默认 Agent。
- 旧命令保持兼容：`/agents`、`/agent <id> [任务]`、`/agent <id>`、`/agent auto`。

ACP 会话复用：`acp-bridge` 支持 `session/list`（`GET /api/acp/sessions`）、`session/resume`、`session/load`；gateway 的 planner 按会话工作区自动续接，worker 重试时按 `.superagent/sessions.json` 续接同一节点会话。运行中的思考文本（`thought_text`）经 bridge → gateway 透传到 H5，在任务节点详情的「模型思考过程」折叠区展示，2 秒轮询不会重置展开状态。

### 多模态（图片 / 文件）

目前支持 **飞书/WebUI 发送图片/文件 → 写入 Agent 工作区 → 交给模型/工具处理**，并支持图片/PDF 二进制交付物：

- **WebUI**：输入框支持 📎 选择文件（可多选）和直接粘贴图片；`POST /api/uploads` 将图片/文件存到 `projects/im-service/artifacts/data/uploads/<id>/`（单文件 ≤20MB），随消息通过 `ChatMessage.attachments` 和 `AgentTrigger.attachments` 进入同一条编排链路。

- 飞书 Provider 解析 `image` / `file` / `post`（富文本图片）消息：通过 `lark-cli im +messages-resources-download` 下载到 `.run/im-poc/bridge/uploads/<message_id>/`，并以 `attachments[{name, media_type, path, size_bytes}]` 随 `AgentTrigger` 传入（单文件上限 20MB、单条消息最多 4 个）。
- 群聊里先发图片再 `@机器人` 时，若当前 @ 消息自身没有附件，会从最近群历史中带上前 1–2 条图片/文件（依赖群历史读取权限）。
- 编排链路：`AgentTrigger.attachments` → `PlannerRequest.attachments`（planner 工作区同步到 `uploads/`）→ `RootWork.attachments` 持久化 → `ExecuteRequest.attachments`（worker 工作区在快照前同步到 `uploads/`，不会算成交付产物）。prompt 会列出附件路径、MIME 与大小；带附件时 planner 默认走 `act`，由 worker 实际读取。
- ACP：`acp-bridge` 在 `initialize` 看到 agent 声明 `promptCapabilities.image=true` 时，把图片附件作为 ACP `ImageContent`（base64 + mime）随 prompt 发送；不支持的 agent 仍可通过工作区 `uploads/` 文件路径用工具读取。
- 已验证：
  - `dsh`：`wi_a92afd9ba7a0` 读取 `uploads/red_dot.png` 真实字节数并写出 `attach_check.txt`。
  - `claudecode`：`wi_9a7da2c69b98` 在未调用工具的情况下用视觉准确描述飞书真实截图（9 天前的截图里的文字/提示详情都对上），证明 planner 与 worker 都收到了图片内容块。
  - 飞书资源解析/下载：`om_x100b7c262d1850a8df91138b5f3e293`（`post` + `img_v3_...`）成功下载 109KB JPEG。
  - WebUI 上传：root `wi_93b5c44e85c2` 收到 `uploads/photo.jpg` 并写出 `webui_check.txt`；Playwright 实测 `#composer-file` 上传返回 200、附件 chip 显示/移除正常。
  - 二进制产物：root `wi_bc4095e87adb`（dsh）生成合法 64x64 红图 `chart.png`，gateway 以 base64 收集上传为 artifact `art_0194babe5571`（`image/png`, 169B），artifact-service 下载返回 PNG 签名，H5 任务详情可见该图片产物。
- 产物白名单：worker 会自动收集 `.png/.jpg/.jpeg/.gif/.webp/.pdf`（单文件 ≤8MB；`.svg` 走文本产物），artifact-service 支持 `content_base64` 二进制上传与下载。
- 尚未支持：飞书语音/视频；WebUI 聊天气泡内图片缩略图预览（目前显示附件 chip）；图片以外的 Office 二进制产物自动收集。

> 飞书卡片里的「打开任务面板」链接会按当前 LAN IP 自动刷新（`feishu.panel_h5_auto=true`），WLAN IP 变化（如 `192.168.31.33` → `192.168.1.17`）后无需改配置。

### 切换/追加 ACP 适配器进程

```powershell
$env:BRIDGE_AGENTS_CONFIG = "scripts/examples/agents.json"                 # bridge 侧适配器命令
$env:ACP_AGENTS_CONFIG = "scripts/examples/orchestrator-agents.json"       # orchestrator 侧 AgentDefinition 绑定
$env:PLANNER_AGENT = "opencode"       # planner 用哪个 ACP 适配器
$env:WORKER_AGENT = "dsh"             # worker 用哪个 ACP 适配器
$env:AGENT_DEFAULT = "acp:dsh"        # 默认执行绑定（省略则 acp:<WORKER_AGENT>）
$env:AGENT_FALLBACKS = "acp:opencode" # 可选有序回退
pwsh scripts/start-all.ps1 -Fresh -ForceReset   # 仅在明确要清空默认数据时；会先备份
# 更推荐用隔离数据目录试验，不碰生产数据：
# pwsh scripts/start-all.ps1 -Fresh -DataRoot .run/test-data/agent-switch
```

默认启动会加载多 Agent 配置；只有需要覆盖默认绑定或关闭多 Agent 时，才显式设置上面的环境变量（`-Deterministic` 仍强制使用 mock 适配器）。

完整环境变量见 [docs/versions/1.0/SYSTEM-DESIGN.md](docs/versions/1.0/SYSTEM-DESIGN.md) §5。

## 子项目速查

| 层 | 子项目 | 一句话职责 |
|---|---|---|
| 抽象 | [projects/agent](projects/agent/docs/README.md) | Agent 抽象：`trait Agent`、`AgentJob`/`AgentOutcome`、`AgentRegistry` |
| 抽象 | [projects/agent-context](projects/agent-context/docs/README.md) | 上下文 SPI：原生会话适配器、`ContextBridge`、canonical 转换、`AGENT_CONTEXT.md` |
| 实现 | [projects/acp-agent](projects/acp-agent/docs/README.md) | `impl Agent for AcpAgent`：通过 HTTP 调 ACP driver 执行 Planner/Worker job |
| 契约 | [projects/contracts](projects/contracts/docs/README.md) | 跨服务 DTO、`AgentDefinition`、`ContextEntry`、`AGENT_SPI="agent/v1"` |
| 应用 | [projects/agent-orchestrator](projects/agent-orchestrator/docs/README.md) | 编排：AgentCatalog/Registry、共享上下文、DAG、工单同步、验收/返工/重试、运行实况 |
| ACP | [projects/acp-gateway](projects/acp-gateway/docs/README.md) | ACP driver 服务端：角色 prompt、上下文注入、工作区/产物/checks/部署、live/cancel |
| ACP | [projects/acp-bridge](projects/acp-bridge/docs/README.md) | ACP v1 客户端桥：适配器注册、会话/权限/tool_call、live/cancel |
| 产品 | [projects/im-service](projects/im-service/docs/README.md) | IM API/WS/Web 客户端静态资源、会话与卡片展示 |
| 领域 | [projects/workitem-service](projects/workitem-service/docs/README.md) | 工单组件：root/task 工单、parent/blocks 关系、ready 集合 |
| 基础 | [projects/artifact-service](projects/artifact-service/docs/README.md) | 产物 SHA-256 存储与下载 |
| 前端 | [projects/web-client](projects/web-client/docs/README.md) | Web 工作台/运行实况/交互式 DAG 源码（构建产物嵌入 im-service） |
| 入口 | [projects/super-agent](projects/super-agent/docs/README.md) | 愿景/入口占位 |

## 验证快照

| 检查 | 最近结果 |
|---|---|
| `cargo test --workspace` | **85 passed / 0 failed** |
| `cargo clippy --workspace --all-targets` | **0 warnings** |
| `scripts/verify-opencode.ps1 -NoBuild`（真实 opencode 基线） | **62 checks PASS**（root `wi_be42495c7cbe`：planner 10.9s、root 43.4s、2 节点、7 工具调用、7 checks、2 产物；共享上下文与 `AGENT_CONTEXT.md` 通过） |
| `scripts/e2e-smoke.ps1`（确定性 mock ACP） | **76 checks PASS** |
| `scripts/verify-interactions.ps1 -NoBuild` | **56 checks PASS** |
| `node scripts/ui-collab-check.mjs`（全新确定性栈） | **49 checks PASS**（添加同事/Agent、CSV 批量导入、**Agent 人设设置并写入 `RootWork.agent_instructions`**、群成员增删、`@` 成员弹层与过滤、`@` 人类不触发、`@` 多 Agent 各自派发与身份归属、自定义 Agent 单聊、390px 手机端人设/成员/@ 回归；截图 `ui-17..23`） |
| `node scripts/ui-check.mjs` + `node scripts/ui-layout-check.mjs` | **39 + 25 checks PASS**（截图 `docs/versions/1.0/assets/ui-01..07`、`ui-11..16`；覆盖运行实况三视图/回放、DAG 缩放拖拽与节点详情、桌面三栏折叠、平板抽屉、手机抽屉与全屏运行实况、无横向溢出/无 console error）；旧 `ui-08..10` 为专项检查/真实 opencode 运行截图 |
| `node scripts/ws-check.mjs` | **PASS** |
| `scripts/verify-todolist.ps1 -NoBuild`（真实 opencode，2026-12-27） | **76 checks PASS**（root `wi_99c4a76287a5`：6 节点 / 11 条依赖边 / 638s / 11 产物 / 自动部署 `http://127.0.0.1:18420/` 健康；Delivery 卡片带可点击部署链接；详见 [docs/versions/1.0/SYSTEM-DESIGN.md](docs/versions/1.0/SYSTEM-DESIGN.md) §7.4） |
| 多 Agent 真实 ACP 端到端（2026-12-27） | **opencode / dsh / codex / pi / zcode PASS**（planner+worker 固定同 Agent，均产出工作区文件）；**workbuddy PASS**（`WORKBUDDY_OK` + 同 session resume）；**claudecode PASS**（`claude-agent-acp@0.120.1`：`CLAUDE_ACP_OK` 单轮 + 同 session `CLAUDE_RESUME_OK`，`resume_mode=resume`，返回 301 字思考文本）；详见 [docs/versions/1.0/SYSTEM-DESIGN.md](docs/versions/1.0/SYSTEM-DESIGN.md) §7.5 |

> 说明：85 个单测/静态检查是当前工作树最新结果（覆盖 WAL/重放、持久化恢复、运行实况三视图/重启历史恢复/运行回放、DAG 缩放/拖拽、Planner 四档决策 `reply/confirm/act/plan` 与 `act` 快速通道、依赖完整性校验/自动修复与 `max_parallel` 并行宽度提升、长任务超时取消续跑、`/api/runtime` 与 `/api/roots/{id}/history` 聚合、ACP 会话恢复、IM 成员/Agent 注册、CSV 批量导入、Agent 人设 PATCH 与 prompt 合并、@ 多 Agent 路由等）；端到端数字来自 2026-12-26 的基线运行，另有新一轮运行实况专项 UI 检查、响应式布局检查、协作能力/Agent 人设检查与真实 opencode 实测；完整日志在 `.run/`（不入库）。

## 仓库结构

```text
projects/      子项目（抽象层 / 实现层 / 服务 / Web 客户端）
docs/          架构、上下文与最佳实践（ARCHITECTURE / CONTEXT-LAYER / ACP-RUNTIME / SYSTEM-DESIGN / BEST-PRACTICES）+ 截图
scripts/       启动/停止、E2E、验证脚本、mock ACP 适配器进程、示例配置
references/    历史参考材料（不参与运行）
templates/     新子项目模板
```
