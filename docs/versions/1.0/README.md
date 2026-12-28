# 1.0 文档归档（MVP）

> 状态：**冻结快照（Archived）**
> 归档日期：2026-12-28
> 对应版本：`v0.1.0-mvp`（tag = `a794c969817331f65840d086090ac0bbbd1a4157`，commit = `79f8f8d`）
> 说明：本目录是 MVP 阶段文档的只读归档。后续产品化演进（组织、人、数字员工、IM 互通等）全部写入 [2.0 文档](../2.0/README.md)。

## 归档内容

| 文件 | 内容 |
|---|---|
| [PROJECT-README.md](PROJECT-README.md) | MVP 时期根 README 快照 |
| [ARCHITECTURE.md](ARCHITECTURE.md) | 系统分层、角色与数据流 |
| [CONTEXT-LAYER.md](CONTEXT-LAYER.md) | 上下文 SPI、原生会话与注入 |
| [ACP-RUNTIME.md](ACP-RUNTIME.md) | ACP gateway/bridge、会话复用、超时/续跑、适配器 |
| [SYSTEM-DESIGN.md](SYSTEM-DESIGN.md) | 领域模型、API、持久化、配置与验证 |
| [BEST-PRACTICES.md](BEST-PRACTICES.md) | Planner 决策、DAG 拆分、上下文实践 |
| [UI-DESIGN.md](UI-DESIGN.md) | Mattermost × 飞书 H5 统一 UI 方案 |
| [IM-POC.md](IM-POC.md) | Mattermost vs Zulip POC 记录 |
| [PRODUCT-RESEARCH.md](PRODUCT-RESEARCH.md) | 业界产品参考调研与取舍（作为 2.0 的输入） |
| [VISION.md](VISION.md) / [SUPERAGENT-COMPARE.md](SUPERAGENT-COMPARE.md) / [IM-CLIENT-OPTIONS.md](IM-CLIENT-OPTIONS.md) / [CONVENTIONS.md](CONVENTIONS.md) | 历史愿景、对比与约定 |

## 1.0（MVP）完成范围

- 多 ACP Agent 接入：opencode / dsh / codex / pi / zcode / workbuddy / claudecode
- Planner + Worker DAG 编排、工单、共享上下文、验收/驳回/返工/重试
- Mattermost 接入（频道 @、DM、卡片、插件 RHS 任务面板）
- 飞书接入（lark-cli 长连接 + 卡片 + H5 任务中心）与旧 WebUI
- ACP `session/list` / `resume` / `load`，思考过程展示（`thought_text`）
- 多模态输入：飞书/WebUI 图片与文件，ACP 图片内容块（claudecode 视觉实测）
- 图片/PDF 二进制产物上传与 H5 图片预览
- 自然语言指定 Agent / 会话粘性切换、pinned-agent 防串台修复
- 动态 LAN IP（飞书 H5 链接 + artifact 公网地址）、防误删持久化与备份恢复
- 基础文档与测试：Rust workspace 测试、17 个 Python Bridge 测试

## 1.0 已知边界（由 2.0 继续解决）

- 成员仅有 `human | agent` 身份与标题，没有组织机构、部门、岗位、工号、直属上级、在职/停用状态；
- 数字员工与人类只在会话里“能 @ 到”，数字员工之间不能互相发起触发式沟通；
- 没有组织/成员管理界面；
- 仍以本地单用户、本机进程运行为主，尚未做 worktree/沙箱/RBAC 等产品化能力（见 2.0 路线图）。

## 说明

- 归档副本中的截图链接已重写到当前 `docs/assets/`（避免复制大体积图片）；其余正文按归档时内容原样保存。
- 新功能与新概念请以 [2.0 文档](../2.0/README.md) 为准；1.0 文档仅作历史依据。
