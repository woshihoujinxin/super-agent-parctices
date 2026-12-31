# admin-console（独立 Admin Console，2.0）

> 端口：`:8088`（`ADMIN_CONSOLE_BIND`，默认 `0.0.0.0:8088`）
> 形态：独立 Rust 服务（axum）+ 内嵌 SPA（`web/index.html`、`web/app.js`、`web/styles.css`）
> 边界：**只做管理与观测，不做日常聊天**；日常聊天在 Mattermost / 飞书 / H5。Mattermost System Console 只保留插件必要配置（Bridge URL / Token / 开关）；Mattermost 插件 RHS 负责任务/审批/交付并跳转本后台。

## 为什么独立

- Organization 是事实组织；Mattermost Team 只是协作/临时队伍，不能把管理后台挂在 Mattermost Team 概念上；
- 管理界面是重表格/组织树/审计/跨 IM 配置，不适合塞进 Mattermost System Console 插件设置页；
- 独立进程、独立端口、独立主题/登录演进空间（后续 SSO/RBAC），且一套后台同时管理 Mattermost / 飞书 / Slack 等接入。

## 功能（当前起步版）

| 页面 | 路由 | 能力 |
|---|---|---|
| 概览 | `#/overview` | 组织横幅、成员/部门/团队/项目/IM 账号/任务/ACP Agent 统计、6 服务健康探针、Agent 池在线状态、最近任务 |
| 快速上手 | `#/guide` | 7 步新手使用步骤、当前准备情况检查清单、入口一览、常见问题 FAQ |
| 组织架构 | `#/organization` | 编辑组织信息；部门树新增/编辑/删除；部门成员统计 |
| 协作团队 | `#/teams` | 新建/编辑/归档/恢复/删除 Team；类型 `project|squad|temporary`；Mattermost Team ID 绑定；跨部门成员（人类 + 数字员工） |
| 项目与频道 | `#/projects` | Project 仓库/默认分支/负责部门/协作团队/状态 CRUD；ChannelBinding 绑定/编辑/解绑（频道/话题、平台、项目、团队、外部 Team ID）；删除项目级联解绑 |
| 成员与数字员工 | `#/members` | 搜索/部门/类型/状态筛选；新增/编辑/停用成员与数字员工；**IM 账号映射**（添加/停用/启用/解除；一成员一平台一账号） |
| ACP Agents | `#/agents` | Agent 池（在线/不可用、默认 Agent、绑定数字员工）、AgentDefinition 角色表 |
| 任务与运行 | `#/tasks` | orchestrator `/api/runtime` 任务列表（状态/工单/计划来源/节点进度/会话/创建时间） |
| 审计日志 | `#/audit` | 审计事件表（时间/动作/对象/摘要/操作者），支持搜索、动作/对象类型筛选、刷新 |
| 知识 → 经验库 | `#/experience` | 经验统计、搜索/筛选、Case 详情（质量/计划/步骤/踩坑/验证/来源/历史）、发布/归档/👍👎/评分；**检索测试**展示命中与真实注入上下文 |
| 系统状态 | `#/system` | 服务健康明细与外部入口链接（Mattermost / IM WebUI / H5 / Artifact） |

- 主题：亮色/暗色（localStorage `sa_admin_theme`）；响应式：≤1100px 两列、≤820px 单列 + 抽屉侧栏。
- 管理员令牌门：设置 `ADMIN_CONSOLE_TOKEN` 后，所有 `/api/*` 要求 `X-Admin-Token`；静态页面始终可加载，前端 401 时提示输入并保存到 localStorage。未设置时仅适合本机/内网开发，生产部署请配置令牌或前置反向代理鉴权。

## 后端接口（本服务）

| 方法/路径 | 说明 |
|---|---|
| `GET /`、`/app.js`、`/styles.css`、`/favicon.ico` | 内嵌 SPA 静态资源（`/favicon.ico` 返回 204） |
| `GET /health` | `{status:"ok", service:"admin-console", version:"2.0"}` |
| `GET /api/overview` | 聚合组织/部门/成员/团队/身份映射/Agents/任务/服务健康 |
| `GET /api/tasks` | 归一化的任务列表（来源 orchestrator `/api/runtime`） |
| `GET /api/audit` | 代理 im-service `/api/audit?limit=500`（审计日志，最新在前） |
| `GET /api/experience/items`、`PATCH /api/experience/items/{id}`、`POST /api/experience/items/{id}/feedback`、`POST /api/experience/search` | 代理 `experience-service`（`:8089`，`EXPERIENCE_URL` 可覆盖）；经验库列表/审核/反馈/检索测试 |
| `GET /api/runtime/agents` | 代理 orchestrator `/api/agents` |
| `GET/POST /api/organization`、`/api/departments*`、`/api/teams*`、`/api/projects*`、`/api/channel-bindings*`、`/api/members/*`、`/api/identities*` | 代理 `im-service`（组织/部门/团队/项目/频道绑定/成员/数字员工/IM 账号映射） |

数据权威存储仍在 `im-service` / `agent-orchestrator`；Admin Console 不另存一份，不做业务规则重复实现（校验由 im-service 统一返回 400 `{error}`，前端 toast 展示）。

## 配置

| 环境变量 | 默认 | 说明 |
|---|---|---|
| `ADMIN_CONSOLE_BIND` | `0.0.0.0:8088` | 监听地址 |
| `ADMIN_CONSOLE_TOKEN` | 空 | 非空时启用 API 令牌门 |
| `IM_SERVICE_URL` | `http://127.0.0.1:8081` | im-service 地址 |
| `ORCHESTRATOR_URL` | `http://127.0.0.1:8082` | agent-orchestrator 地址 |
| `ARTIFACT_URL` | `http://127.0.0.1:8084` | artifact-service 健康探针 |
| `GATEWAY_URL` | `http://127.0.0.1:8085` | acp-gateway 健康探针 |
| `BRIDGE_URL` | `http://127.0.0.1:8086` | acp-bridge 健康探针 |
| `WORKITEM_URL` | `http://127.0.0.1:8087` | workitem-service 健康探针 |
| `EXPERIENCE_URL` | `http://127.0.0.1:8089` | experience-service 代理与健康探针 |

`scripts/start-all.ps1` 自动启动本服务并等待 `/health`；`scripts/stop-all.ps1` 依据 `.run/pids.json` 停止；`start-all.ps1` 会把 `ADMIN_CONSOLE_BIND`、`ADMIN_CONSOLE_TOKEN` 从调用环境传入。

## 本地开发 / 测试

```powershell
# 单独构建/测试
cargo test -p admin-console
cargo run -p admin-console   # 直接以默认 env 启动（需 im-service/orchestrator 已运行）

# 完整栈
pwsh scripts/start-all.ps1
# 一键：服务没起就启动（保留数据），然后打开浏览器
pwsh scripts/open-admin.ps1
# 打开 http://127.0.0.1:8088
```

首次使用请看 [docs/versions/2.0/USER-GUIDE.md](../../../docs/versions/2.0/USER-GUIDE.md)（页面内「快速上手」有同一份引导）。

测试：`serves_health_and_embedded_spa`（健康检查、内嵌页面、静态资源、favicon）、`token_gate_protects_api_when_configured`（令牌门保护 API 而静态资源可用）。端到端验证见 [docs/versions/2.0/ROADMAP.md](../../../docs/versions/2.0/ROADMAP.md) §1.5/§1.6 与截图 `docs/versions/2.0/assets/admin-console-*.png`。

## 后续

- Skills/策略、审批收件箱、用量；
- SSO/RBAC 与细粒度权限；
- Mattermost Bot Account 自动开通（创建 Bot + 写 `MemberIdentity`）与飞书独立 Bot/App 身份适配；
- 真实登录用户写入审计 `actor`（当前固定 `admin`）；
- 从 Admin Console 一键跳转 Mattermost DM；
- 单聊/项目绑定与 Mattermost 插件 RHS 的联动。


## v3 路由（本分支新增）

- `V3_URL`（默认 `http://127.0.0.1:8092`）：新增 `/api/v3/tasks|metrics|audit` 与 `/api/v3/tasks/{id}/{acceptance|control|permission|messages|direct}` 代理；SPA 新增「v3 任务与事件」页（指标、任务树/Inbox/验收/权限、操作、追加消息、直连会话、审计）。
