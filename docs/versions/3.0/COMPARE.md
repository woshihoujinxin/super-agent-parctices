# v2 vs v3 对比方法（如何看效果）

## 对比对象

| | v2（现有主干） | v3（本分支） |
|---|---|---|
| 入口角色 | Planner（拆 DAG、写 instruction） + Worker | Router（只路由） + Worker（无状态、无人设、自拆任务） |
| 执行结构 | 预生成 `RootWork + WorkNode DAG`（`deps`/`max_parallel`） | 任务树：Worker `task_spawn` 子任务；`waiting_children` 后父 Worker 被 `worker.continue` 唤醒 |
| 上下文 | gateway 注入 shared_context/experience（隐式） | Context Service：`context_pack → read/search → write`（显式、可计数、可回放） |
| 状态 | 会话/共享上下文/根记录 | 任务工作记忆（context-service）+ 任务树（agent-v3），Worker 无状态 |
| 服务 | `:8081..:8089`（含 experience） | `:8091` context-service、`:8092` agent-v3（可与 v2 并存） |

## 场景套件（scripts/compare_v3.py）

| 场景 | 输入 | v2 预期 | v3 预期 |
|---|---|---|---|
| `reply` | 你好 | Planner → reply，不建任务 | Router → reply，不建任务 |
| `clarify` | 帮我处理一下 | Planner → confirm，不建任务 | Router → clarify，不建任务 |
| `research` | 帮我调研 Rust Web 框架并输出对比报告 | Planner 预生成 4 节点 DAG → 4 worker 执行 → closed | Router dispatch → 根 Worker 拆 3 个调研子任务 → 子任务并行完成 → 父 Worker 唤醒汇总 → done（1 根 + 3 子） |
| `act` | 探测本机 8081 端口是否连通 | Planner act 直接执行（1 worker） | Router dispatch → 单 Worker 完成 |

## 采集指标

- **成功**：v2 = 新消息/reply/clarify 符合预期或新 root `closed`；v3 = decision 符合预期或 task `done`。
- **耗时 ms**：从发送到得到响应/任务终态。
- **planner_runs / router_runs / worker_runs**：v2 来自 gateway `/api/runs` 新增记录（按 run id 去重增量）；v3 来自 `agent-v3 /api/v3/metrics` 与触发次数。
- **节点/任务数、子任务数**：v2 root.nodes 数；v3 根任务 + children。
- **上下文调用**：v3 context-service metrics（packs+reads+writes+searches）增量；v2 无统一上下文服务。
- 产出：`docs/versions/3.0/COMPARE-RESULT.md`、`.run/compare/result.json`；过程日志 `.run/compare/{v2-start,v3-context,v3-agent}.log`。

## 最新确定性对比（2026-12-30）

结果文件：[COMPARE-RESULT.md](COMPARE-RESULT.md)。摘要：

| 场景 | v2 | v3 |
|---|---|---|
| reply | ✅ 153ms，1 planner | ✅ 6ms，1 router + 1 ctx pack |
| clarify | ✅ 170ms，1 planner | ✅ 4ms，1 router + 1 ctx pack |
| research | ✅ 897ms，1 planner + 4 worker，4 节点 DAG | ✅ 281ms，1 router + 5 worker（父拆+3 子+父汇总），4 任务（3 子），15 次上下文调用 |
| act | ✅ 380ms，1 planner + 1 worker，1 节点 | ✅ 186ms，1 router + 1 worker，1 任务，3 次上下文调用 |
| 汇总 | 4/4 成功；9 次 Agent 调用；总 1600ms | 4/4 成功；10 次 Agent 调用（少 4 次 planner、多 1 次 worker resume）；总 477ms；20 次上下文调用 |

**解读**：

1. 两者在本场景集都能完成；v3 没有 Planner/DAG，`research` 的拆分由 Worker 自己在运行时完成并形成任务树；v3 多了一次父 Worker 续跑（`worker.continue`），这是无状态/任务树模型的固有成本。
2. 确定性 mock 下 v3 更快（子任务并行 + 无 planner 大 prompt 调度开销），但这是 mock 行为，不能外推到真实 LLM。
3. v2 没有显式上下文服务，v3 每次 pack/write 都可见、可计数、可审计（research 15 次、act 3 次）。

## 真实 LLM 对比（下一步，需要模型配额）

1. 在同一批场景上：
   - v2：现有生产/真实栈（真实 planner + worker 适配器，如 opencode/doubao/codex）；
   - v3：`pwsh scripts/start-v3.ps1 -Executor acp -Agent <adapter>`（`agent-v3` 调 acp-bridge 真实适配器，每次 run 新会话；Worker 使用 `scripts/sa_v3.py` 访问上下文/任务工具）。
2. 每个场景重复 N 次（建议 ≥5，按任务类型分层），记录：
   - 端到端成功率（交付验收通过）、返工/人工介入次数、重试次数；
   - 端到端耗时、planner/router 调用与 token/字符、worker runs、子任务数、上下文调用与 pack token；
   - 失败分类（规划错/上下文缺/执行失败/超时）。
3. 统计对比用均值/中位数 + 置信区间；先离线回放（历史任务请求重放）再小流量灰度；不在单次样本上下结论。
4. 待补指标：`agent-v3` 已记 `prompt_chars/pack_chars/total_latency_ms`；v2 需在 gateway/bridge 记录 prompt token（或通过模型用量接口获取）才能做 token 对比。

## 复现步骤

```powershell
# 1) 停掉占用端口的运行栈（不影响生产数据；对比会使用隔离数据目录）
pwsh scripts/stop-all.ps1
# 2) 构建
cargo build --workspace
# 3) 一键对比（自动起 v2 确定性栈 + v3 mock 服务，跑完自动停止，输出报告）
python scripts/compare_v3.py
# 4) 查看结果
Get-Content docs/versions/3.0/COMPARE-RESULT.md
```
