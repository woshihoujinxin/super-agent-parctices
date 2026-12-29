# references

仓库级参考资料目录。

用于存放跨子项目共享的调研材料、外部文档摘要、链接清单与素材。
子项目专属的参考资料放在各自 `projects/<subproject>/references/`。

## Worker 工作体系设计稿（2026-12-24）

- `2026-12-24-worker-v11-complete-design-zh.md` — **唯一权威最终方案**（合并替代 v5–v10）
- `2026-12-24-worker-open-gaps-zh.md` — 缺口清单 G1–G25（已被 v11 覆盖，用于追溯）
- `2026-12-24-worker-decision-execution-design-zh.md`（v5）— 决策/执行设计、能力外部化
- `2026-12-24-worker-v6-dag-state-machine-design-zh.md`（v6）— DAG 状态机、组件、时序
- `2026-12-24-worker-v7-single-worker-role-design-zh.md`（v7）— 单一 Worker + 角色化、调用通道、`cm` 进 ksxc
- `2026-12-24-worker-v8-a2a-and-completion-design-zh.md`（v8）— planner ↔ worker 通信、A2A 结论、完成感知
- `2026-12-24-worker-v9-parallelism-capacity-design-zh.md`（v9）— 并行度与容量控制

> 结论沉淀与仓库映射见 [../docs/versions/1.0/ARCHITECTURE.md](../docs/versions/1.0/ARCHITECTURE.md) 与 [../docs/versions/1.0/SYSTEM-DESIGN.md](../docs/versions/1.0/SYSTEM-DESIGN.md)。

## UI 参考：Mattermost 与飞书 H5（2026-12-27）

- [`UI-REFERENCE.md`](UI-REFERENCE.md) — 两套界面源码/观察素材的模式对比，以及「统一 token 与组件配方、不强行统一布局」的结论
- `mattermost/` — Mattermost `webapp/` UI 相关源码的稀疏快照（`mattermost/mattermost` @ `9af3ac39`，Apache-2.0；不含 `.git`）
- `feishu-h5/` — 飞书官方 `larksuite/lark-samples` 快照（@ `de3d8b6d`，Apache-2.0）+ `m.feishu.cn` 移动端登录页观察截图与 token 摘要；说明见 `feishu-h5/README.md`
- 落地文档：[../docs/versions/1.0/UI-DESIGN.md](../docs/versions/1.0/UI-DESIGN.md)；实现：`projects/web-client/code/web/`、`projects/feishu-h5/code/web/`

## 官方参考项目：dsh-superagent-prototype

- 来源：<https://github.com/deepseek-ai/dsh-superagent-prototype>
- 快照 commit：`8c32a9dc5d72c033816c6a8110b37f40cf94fba4`（2026-10-31，`feat: add the dsh-superagent research prototype`）
- 许可证：MIT（见 `dsh-superagent-prototype/LICENSE`）
- 目录：`dsh-superagent-prototype/`（含 `docs/`、`prompts/`、`src/`、`tests/` 等完整快照，不含 `.git`）
- 定位：DeepSeek 官方开源的 **research prototype**（非官方产品）；与内部版本及文章 *Exploring Super-agent Design: Towards a More Autonomous Agent System* 不完全相同
- 说明：正文内容未做修改，仅作为参考材料随仓库留存

> 与 Worker 工作体系 v11 的对比见 [../docs/versions/1.0/SUPERAGENT-COMPARE.md](../docs/versions/1.0/SUPERAGENT-COMPARE.md)。
