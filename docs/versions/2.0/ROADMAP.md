# 2.0 产品化演进路线（ROADMAP）

> 基线：1.0 MVP（tag `v0.1.0-mvp` / commit `79f8f8d`，文档已**移入** `docs/versions/1.0/`，根 docs 不再保留副本）
> 产品参考与取舍见 [1.0 归档的 PRODUCT-RESEARCH.md](../1.0/PRODUCT-RESEARCH.md)。
> 2.0 总体设计/架构/IM 集成/UI 设计见 [DESIGN.md](DESIGN.md)、[ARCHITECTURE.md](ARCHITECTURE.md)、[IM-INTEGRATION.md](IM-INTEGRATION.md)、[UI-UX.md](UI-UX.md)。
> 当前阶段：**设计先行**。本期先完成文档与概念基线，不急于扩自研 WebUI；UI 以 Mattermost 插件 + Admin Console 为目标。

## 1. 2.0 已交付（本期）

### 1.1 组织 / 人 / 数字员工管理

- 数据模型：`Organization`、`Department`、`MemberStatus`；`User`（成员）新增 `org_id / department_id / manager_id / employee_no / status`。
- 默认组织与部门初始化、旧数据自动迁移补齐。
- REST API：组织信息、部门 CRUD、人类成员/数字员工创建、通用成员编辑（岗位/部门/上级/工号/状态/ACP/人设）、停用/启用。
- 持久化：组织/部门事件写入 journal + snapshot，重载可恢复。
- WebUI「组织与数字员工」弹窗：组织信息、部门管理、成员目录、按部门/类型/关键词筛选、添加/编辑/停用成员、与任意成员发起单聊。

### 1.2 IM 互通（组织成员像同事一样沟通）

- 人类↔人类、人类↔数字员工、**数字员工↔数字员工** 单聊与群聊。
- 数字员工可以被 @、被私聊、被拉群；数字员工消息 @ 另一个数字员工或单聊对方时触发对方任务。
- 停用成员不可发送/不可触发；数字员工反馈消息不自动触发（防循环）。
- 触发仍复用 1.0 的 `AgentTrigger → orchestrator → gateway → ACP worker`，数字员工以自身身份回复/交付。

### 1.3 文档

- 1.0 文档归档：`docs/versions/1.0/`（冻结自 `v0.1.0-mvp`）。
- 2.0 文档：`docs/versions/2.0/{README,CONCEPTS,ORG-AND-DIGITAL-EMPLOYEE,ROADMAP}.md`。
- 根 README / `docs/README.md` 指向当前 2.0 文档与 1.0 归档。

### 1.4 2.0 设计文档（本期重点）

- `DESIGN.md`：总体设计（组织映射 / 软件工厂 / 目标架构 / 流程 / 状态机 / ADR / 待决策）
- `ARCHITECTURE.md`：技术架构（组件/接口/事件/数据/Worktree/隔离/部署/兼容/可观测）
- `IM-INTEGRATION.md`：IM 集成设计（Mattermost 主宿主插件化；飞书/H5；Provider 契约；多 IM 演进）
- `UI-UX.md`：界面设计（Mattermost RHS 工作台/卡片/Bot/项目绑定；Admin Console 线框；设计系统与验收）
- 明确决策：**不自研 IM 客户端**；现有自研 WebUI 转为过渡 Admin/调试页；后续 UI 优先级放在 Mattermost 插件与 Admin Console。

### 1.5 验证

- `cargo test -p im-service`：包含组织/部门/数字员工生命周期、数字员工互触发、agent-agent 单聊与停用拦截、旧多 Agent 路由更新。
- `cargo test --workspace`、`python projects/im-bridge/code/test_im_bridge.py` 全部通过。
- 真实运行栈验证（见下方“运行验证记录”）。

## 2. 后续产品化路线（2.x）

按 ROI 排序，沿用之前产品调研结论：**Mattermost 主入口 + 飞书/H5 + 后端 Worker 平台**，不重做桌面 IDE。

### P0 — 设计确认后的第一步（Mattermost 专业工作界面，先不重做 IM）

1. **Mattermost 插件升级（主界面）**
   - RHS「Super Agent 工作台」：待我处理 / 任务 / 交付物；
   - Approval/Needs you 卡片与按钮（验收/回答/权限/重试）；
   - 数字员工 Bot 身份与目录映射；频道/线程绑定项目；
   - 产物预览/下载、DAG/trace/checks 展示。
2. **Admin Console 专业化**
   - 以现有组织/数字员工管理页为过渡基础，重构为独立管理后台（组织/部门/成员/数字员工/项目/Skills/策略/审计/集成）；
   - 不再把自研 WebUI 当聊天 IM 继续堆功能。
3. **项目/仓库绑定 + 每任务独立 git worktree + branch**
   - 增加 `Project{id, org_id, owner_department_id, repo_path, default_branch}` 与 `ChannelBinding`；
   - Root 创建时按项目 repo 创建 worktree；产物带 diff / patch / PR 链接；保留/清理策略。
4. **审批/待我处理（Needs you）与成员权限最小闭环**
   - 高风险命令/工作区外写入人工确认；DM 私有、频道共享；与部门/角色关联，后续接 RBAC/SSO。

### P1 — 平台化

- **Skills / Persona 复用**：组织级/部门级/频道级 Skills，自动注入数字员工 Planner/Worker prompt；数字员工 `instructions` 可模板化。
- **Mattermost MCP**：数字员工可搜索频道/读 thread/回帖；外部 AI 客户端（Claude Code/Codex/Cursor）可调用 Super Agent 任务/worktree/产物能力。
- **审计与可观测**：组织成员操作审计（谁创建/停用/改部门/发起任务/审批）、任务事件、成本/用量归因。
- **Agent 能力注册表**：展示/管理每个数字员工的 ACP 适配器可用性、登录状态、vision/session 能力；替代手改 `agents.json`。
- **持久化升级**：SQLite（每服务独立库）替代 JSON+journal 的文件级持久化，支持事务、备份恢复 UI；`-Fresh` 隔离已就绪。

### P2 — 更完整的 ADE 产品能力

- 行级 diff 评论与返工上下文；自动化（定时/事件触发）；多 worktree 并行 fan-out / 多数字员工尝试择优；
- Office/PDF 产物收集与预览；语音/视频输入；GitHub/Linear/邮件入口；
- 部门级权限、预算、配额、企业控制面。

## 3. 关键验收标准（Definition of Done）

### 2.0 本期验收（已完成）

- [x] 能创建/编辑部门，并把人类成员与数字员工分配到部门/上级/工号；成员可停用/启用。
- [x] 成员目录中人类与数字员工同级展示，有组织字段与状态。
- [x] 人类可与数字员工单聊/群聊；数字员工之间可单聊/群聊并互相触发；停用成员不触发。
- [x] 1.0 数据与 API 兼容；重启后组织/成员数据恢复。
- [x] 1.0 文档归档、2.0 概念/设计/路线图文档齐全。
- [x] 相关自动化测试与 workspace 测试通过。

### 2.x 下一阶段验收

- [ ] 在 Mattermost 频道绑定项目后，任务自动创建 worktree，完成后 RHS/卡片可看 diff 并下载补丁/PR 链接。
- [ ] 数字员工停用/跨部门/会话权限符合组织规则；未授权成员不能触发或查看。
- [ ] 审批中心能处理至少 4 类人工动作（验收、回答、权限、重试）并写审计。
- [ ] 新成员（人或数字员工）从组织管理到 IM 对话的流程在真实运行栈中可复现并有 E2E 脚本。

## 4. 运行验证记录（2026-12-28）

### 4.1 自动化测试

- `cargo test -p im-service` → **12 passed / 0 failed**，包含：
  - `organization_departments_and_digital_employee_lifecycle`
  - `digital_employees_can_trigger_each_other_via_im_mentions_and_dm`
  - `im_api_allows_agent_agent_dm_and_message_but_blocks_disabled_sender`
  - 既有 `multi_agent_mentions_and_direct_agent_routing` 已按 2.0 语义更新
- `cargo test --workspace` → 全部通过（im-service 12、acp-gateway 26、agent-orchestrator 20 等）
- `python projects/im-bridge/code/test_im_bridge.py` → **17 tests OK**
- `node --check projects/web-client/code/web/app.js` → 语法通过

### 4.2 真实运行栈（现有数据迁移 + API）

重启 im-service 加载生产数据（旧 1.0 state）：

```text
[im-service] replayed 375 journal event(s)
org: Super Agent 组织
depts: ['产品部', '研发部', '运维部', '数字员工部']
users: [('你','human','dept_engineering','active'),
        ('林晓','human','dept_product','active'),
        ('陈默','human','dept_engineering','active'),
        ('超级助手','agent','dept_digital','active')]
```

说明旧 1.0 数据在无人工干预下完成组织/部门/成员字段补齐；`/api/bootstrap` 返回 `organization` + `departments` + 带组织字段的 `users`。

### 4.3 WebUI 组织与数字员工弹窗（Playwright 实测）

```text
org name: Super Agent 组织
dept rows: 4
member rows: 4
stats: 组织成员 4 人 · 人类成员 3 · 数字员工 1 · 停用 0 · 部门 4
digital badges: 1
edit title: 编辑成员 · 陈默 | name: 陈默 | kind disabled: true
after add dept rows: 5
after delete dept rows: 4
pageerrors: []
```

覆盖：打开组织弹窗、默认组织/部门/成员展示、数字员工徽标、成员编辑表单回填与类型锁定、部门 UI 新增/删除（删除后恢复为 4 个部门）、无页面错误。截图：`docs/assets/ui-24-org-management-2.0.png`。

### 4.4 服务端点

- WebUI：`http://127.0.0.1:8081`（`im-service`）
- orchestrator：`:8082`；artifact：`:8084`；gateway：`:8085`；acp-bridge：`:8086`；workitem：`:8087`；Bridge/H5：`:8090`
- 2.0 新增/扩展端点：`/api/organization`、`/api/departments[/{id}]`、`/api/users/{id}`（PATCH）、`/api/users`、`/api/agents` 的部门/工号/上级字段、`/api/conversations/{id}/messages` 数字员工发送与互触发。
