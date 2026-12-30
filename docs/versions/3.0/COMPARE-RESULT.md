# v2 vs v3 对比结果（自动生成）

> 生成时间：2026-12-30T18:37:16 · 模式：deterministic mock (no LLM)
> 口径：v2 = 现有 Planner + 预生成 DAG；v3 = Router/Worker（无状态）+ Worker 自拆任务树 + Context Service（无预生成 DAG）。
> 说明：本对比使用确定性 mock 执行器（不调用 LLM），测量的是**架构行为差异**（是否预规划、谁拆任务、任务/节点结构、上下文调用、耗时、成功率），不代表真实 LLM 质量；真实 LLM 对比方法见文档。

## 1. 场景明细

| 场景 | 版本 | 成功 | 耗时 ms | planner 调用 | router 调用 | worker 运行 | 节点/任务数 | 子任务数 | 上下文调用 | 状态 |
|---|---|---|---:|---:|---:|---:|---:|---:|---:|---|
| reply | v2 | ✅ | 153 | 1 | 0 | 0 | 0 | 0 | 0 | replied |
| reply | v3 | ✅ | 6 | 0 | 1 | 0 | 0 | 0 | 1 | reply |
| clarify | v2 | ✅ | 170 | 1 | 0 | 0 | 0 | 0 | 0 | replied |
| clarify | v3 | ✅ | 4 | 0 | 1 | 0 | 0 | 0 | 1 | clarify |
| research | v2 | ✅ | 897 | 1 | 0 | 4 | 4 | 0 | 0 | closed |
| research | v3 | ✅ | 281 | 0 | 1 | 5 | 4 | 3 | 15 | done |
| act | v2 | ✅ | 380 | 1 | 0 | 1 | 1 | 0 | 0 | closed |
| act | v3 | ✅ | 186 | 0 | 1 | 1 | 1 | 0 | 3 | done |

## 2. 汇总

| 指标 | v2（Planner + DAG） | v3（Router/Worker + Task Tree） |
|---|---:|---:|
| 场景成功数 | 4/4 | 4/4 |
| 总耗时 ms | 1600 | 477 |
| Planner 调用 | 4 | 0 |
| Router 调用 | 0 | 4 |
| Worker 运行次数 | 5 | 6 |
| 总 Agent 调用（planner/router + worker） | 9 | 10 |
| 任务/节点总数 | 5 | 5 |
| 子任务数 | 0 | 3 |
| 上下文服务调用 | 0 | 20 |

## 3. 解读与边界

- **v3 没有 Planner/DAG**：research 场景由 Worker 在运行中自己拆 3 个调研子任务（任务树），完成后自动 `worker.continue` 唤醒父 Worker 汇总；v2 则由 Planner 预先产出 4 节点 DAG 再逐节点调度。
- **调用次数对照**：research 场景 v2 = 1 planner + 4 worker = 5 次；v3 = 1 router + 5 worker（父拆+3 子+父汇总）= 6 次，但 v3 少了一次全局规划、每个 Worker 都是无状态从 Context Pack 启动；是否符合预期取决于真实模型下 Planner 质量与 Worker 自主性。
- **上下文调用（v3 独有）**：v3 的 `context_calls` 来自 Context Service 的 pack/write 计数；v2 没有统一上下文服务（上下文注入是隐式的）。
- **真实 LLM 质量/成功率/耗时对比仍需另跑**：在 `V3_EXECUTOR=acp` 下用真实 ACP 适配器执行同一批场景，与当前生产 v2 对比验收通过率、返工/重试、token/耗时、人工介入；当前确定性报告只证明两套架构均可运行、行为差异可量化。

## 4. 复现

```powershell
# 1) 停掉占用 8081..8089 的运行栈（生产数据不受影响）
pwsh scripts/stop-all.ps1
# 2) 构建并运行对比（自动起 v2 确定性栈 + v3 服务，跑完自动停止）
cargo build --workspace
python scripts/compare_v3.py
# 3) 查看：docs/versions/3.0/COMPARE-RESULT.md / .run/compare/result.json
```
