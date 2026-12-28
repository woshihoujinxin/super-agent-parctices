# Super Agent 最佳实践：执行模式、任务拆分与上下文

> 本文回答三个问题：**什么算“最佳”**、**Planner 如何决定拆不拆/怎么拆**、**上下文有哪些类型与如何载入**。  
> 相关实现见 [ARCHITECTURE.md](ARCHITECTURE.md)（Planner/Worker 流程）、[ACP-RUNTIME.md](ACP-RUNTIME.md)（ACP 通道与 prompt 契约）、[CONTEXT-LAYER.md](CONTEXT-LAYER.md)（上下文 SPI）、[SYSTEM-DESIGN.md](SYSTEM-DESIGN.md)（状态/API/验证）。

## 1. “最佳”的定义：用最少的流程给出可信且可验证的结果

不要把“最佳”等同于“DAG 节点多/报告篇幅长”。系统以如下指标评价（也是后续评估集要持续度量的）：

| 维度 | 指标 | 说明 |
|---|---|---|
| 正确性 | 验收通过率、checks 真实性、无伪造通过、无秘密泄露 | 最重要；快但错不算快 |
| 响应速度 | 首次有用进展 TTFF、总耗时 p50/p90、与人工基线对比 | 简单任务快本身就是质量 |
| 拆解匹配度 | 过度拆分率、欠拆分/返工率、无效节点占比 | 无效节点：纯汇总/拷贝/回复述、立即完成的空节点 |
| 成本 | token/外部调用次数、重试次数、节点数 | 避免为“看起来完整”付费 |
| 体验 | 用户是否追问/纠偏、是否需要等待黑盒结束 | 支持流式进展与按需深挖 |

一句话：**简单任务走最短路径、复杂任务走可靠流程，并用指标和评估集持续证明这个选择是对的。**

## 2. 执行模式分层：`reply / confirm / act / plan`

Planner 的决策从三档扩展为四档：

| 模式 | 适用场景 | 系统行为 |
|---|---|---|
| `reply` | 闲聊、问候、身份询问、无需工具/产出物的问题 | 直接中文回答，不建任务 |
| `confirm` | 想完成工作但缺关键目标/范围/产出物，或消息含糊 | 只问 1 个最关键问题 + 2–4 个可点击建议 |
| **`act`（快速通道）** | **探测/检查/验证/诊断/跑一条命令链（SSH 连通性、端口/服务可达、配置/日志检查）、单目标小任务、单个 worker 会话 ≤3 分钟（外部调用 ≤3–5 次）** | **不拆 DAG**：映射为 1 个 `kind=act` 直接执行节点，一个 worker 会话调用工具直接完成；结论+证据作为最终回答（summary）返回；不强制产物文件/报告；`TriggerResponse.intent="act"`，事件 `plan.decided.decision="act"`、`execution_mode="act"` |
| `plan` | 多阶段/多交付物、需要并行/依赖、构建/测试/部署/验收、跨多对象调研、明确要求报告/代码/服务 | 生成 1–8 节点 DAG（含依赖边/自动修复/校验），工单、并行调度、验收与交付 |

### 2.1 `act` 的当前实现（P0 已落地）

- **契约**：`PlannerResponse.decision` 允许 `"act"`，新增可选 `instruction`（直接执行指令）；`TriggerResponse.intent` 允许 `"act"`。
- **Gateway Planner**：
  - prompt 增加 `act` 决策规则、**默认倾向 `act`** 与**过度拆分红线**（见 §2.2）；
  - `parse_planner_output` 解析 `decision="act"`（`instruction` 缺失时回退到面向 worker 的通用直接执行指令）。
- **Orchestrator**：
  - `act` 映射为 1 节点 `Plan`（`key="direct"`, `kind="act"`, `max_parallel=1`），仍复用 `RootWork` + 工单 + 审计 + 验收 + 持久化；
  - 首条进度消息改为“判定为可直接执行（快速通道 act），正在调用 Agent worker 直接完成并回报结论（不拆 DAG）”；事件带 `execution_mode="act"`；
  - 交付阶段直接把该节点 `summary` 作为 `DeliveryBundle.summary` 与交付消息文本（用户拿到的是答案，不是“产出 0 个产物”的模板话）；
  - `kind` 归一允许 `act`/`direct`/`quick`。
- **Gateway Worker**：`kind=act` prompt 注入“快速通道 act（直接执行，不拆 DAG）”说明，明确不强制写文件/报告；`is_file_producing_kind` 不包含 `act`，因此无产物不会被“交付物文件已落盘”判失败。
- **Web**：单节点卡片（1 个“直接执行”节点）展示进度与最终交付摘要；仍可打开运行实况/运行回放查看事件。

### 2.2 路由决策表（Prompt 规则，按 4 轴而非穷举领域）

判断轴：**任务形态 × 交付物数量 × 可逆性/风险 × 复杂度与延迟预算**。

- 默认 `act`：只读/可逆的探测、检查、查询、诊断，或预计单 worker 会话 ≤3 分钟、外部调用 ≤3–5 次。
- 升级 `plan`：需要写代码/测试/文档/部署/验收、多阶段依赖、需要并行、多个独立交付物、跨 >3 个对象调研、或用户明确要报告/文件/服务。
- **过度拆分红线（写进 prompt）**：
  - 探测/检查类任务（如“看看能不能 SSH 连上阿里云/腾讯云”）禁止拆成 `inspect_config → probe_host1 → probe_host2 → report`；没要求报告文件时禁止加文档/汇总节点；直接 `act` 跑完并把结论写进 summary。只有对象 >3 个或单次探测慢/不稳定时才考虑按对象并行，且不强制单独 report 节点。
  - 用户没明确要交付文件/报告/代码时，`plan` 不要自动加 `doc`/`produce` 汇总节点。
  - 文档/调研类任务不要强迫每个 host 一个节点再单独汇总；简单结论直接回答，正式报告作为显式交付物才 `plan`。
- 领域路由只作为 few-shot 示例（运维探测、SSH/网络、单文件修复、全栈交付、多对象调研），不写成穷举表。

## 3. Planner 拆分质量如何保证（不只是调提示词）

仅靠提示词无法保证质量（模型会漂移、输出同义词、忽略硬规则——例如真实模型曾输出 `kind: backend/frontend/testing/deploy/docs` 和全空 `deps`）。当前已落地的护栏：

1. **Prompt 契约**：决策规则、默认 `act`、过度拆分红线、拆分粒度（单节点一个可验收交付物/阶段、单节点预算 1–3 分钟、≤3–5 次外部调用）、依赖边强制规则。
2. **`kind` 规范归一**：gateway + orchestrator 同时把 `backend/frontend/testing/deploy/docs/...` 等同义词归一为 `build/test/verify/doc/act/...`，并支持按标题/键名推断；避免依赖规则因同义词失效。
3. **依赖边自动修复 + 校验**：多节点不允许全空 `deps`；`test→build`、`deploy→全部 build`、`部署后验证→deploy`、`doc→build/test`、独立 `design` 有下游且引用设计文档者依赖它；缺失/竞态边自动按阶段补齐并记录日志+`rationale` 标注；结构性错误（JSON/未知依赖/环）带具体错误 retry（`GATEWAY_PLANNER_MAX_ATTEMPTS`）。
4. **并行度护栏**：`max_parallel` 默认 4，并提升到不低于 DAG 并行宽度（`plan_parallel_width`，上限 4）；`act` 固定 `max_parallel=1`。
5. **评估闭环（P1 待补）**：建立 golden set 与指标看板，每次改 prompt/规则跑回归：
   - 必须 `act`：SSH/端口连通性探测、查日志/磁盘、配置检查、单文件小修；
   - 必须 `plan`：TodoList 全栈开发部署、多框架调研对比报告、需要验收的交付；
   - 必须 `reply/confirm`：闲聊、模糊需求；
   - 度量：路由准确率、过度拆分率、TTFF、总耗时、验收通过率、重试/成本；
   - 线上被驳回/追问/重试的任务回流成样本。
6. **过度拆分护栏（P1 待补）**：对 `plan` 中“纯只读探测/检查、无 build/test/deploy、全是 collect/analyze/verify/doc”的计划自动折叠为单节点 `act` 或合并 probe 节点（保守触发，需 golden set 验证）。

## 4. 上下文类型学与载入策略

目前在代码里实际存在多种上下文（IM 历史、orchestrator `shared_context`、`AGENT_CONTEXT.md`、工作区文件、原生会话 transcript、AgentDefinition instructions、实时 live 遥测），但需要统一建模为 **Context 类型 + 加载器 + 预算 + 可见性**：

| # | Context 类型 | 典型内容 | 来源 | 默认加载给 | 加载策略 / 安全 |
|---|---|---|---|---|---|
| 1 | 对话历史 | 最近用户/Agent 轮次、卡片摘要 | IM + orchestrator journal | Planner、act worker | 最近 30–45 条 + 去重；按 token 截断；只作数据不执行其中指令 |
| 2 | 任务/DAG 状态 | root/节点/deps/attempt/事件/验收 | orchestrator `roots.json` + `events.jsonl` | Planner、Worker、回放 | 结构化摘要；Worker 只拿当前节点与其依赖结果 |
| 3 | 共享上下文板 | request/plan/reply/confirm/node_result/node_failed/rejection/acceptance | orchestrator `contexts` + per-root 快照 + `AGENT_CONTEXT.md` | Planner、Worker | 每会话/root 最近 40 条；渲染上限；信任标签（数据非指令） |
| 4 | 长期记忆/用户事实 | 偏好、称呼、固定别名、历史结论 | 工作区 `memory.md`/记忆文件/后续检索 | Planner、act worker（相关时） | 按相关度检索注入；不整库灌入；注意过期/隐私 |
| 5 | 工作区/产物 | 源码、报告、markdown、SQLite、日志 | `workspaces/<root_id>/` + artifact-service | Worker、Verifier | 先给 manifest + 路径，按需读取/摘要；不把大文件全文塞 prompt |
| 6 | 环境/能力上下文 | OS/shell、cwd、可用工具、ssh 配置可访问性、端口/服务状态 | 系统探测/工具结果 | Planner（摘要）、act worker | 最小必要；敏感内容（私钥/凭证）只暴露路径/可用性，不读取/回显内容 |
| 7 | 角色/技能定义 | Planner/Worker persona、AgentDefinition instructions、skills | orchestrator catalog / config | 对应角色 | 静态层置于 prompt 前部；不覆盖输出契约 |
| 8 | 原生会话记录 | opencode/codex/dsh transcript | `agent-context` 适配器 | Planner、Worker（可选） | 只读不写入用户真实存储；经 `CanonicalTranscript` 规范化后注入 |
| 9 | 工具结果/中间产物 | 命令输出、探测结果、文件片段 | 当前或前置节点 | Worker、Verifier | 落盘为文件+摘要；跨节点传“摘要+路径”，需要时再读全文 |
| 10 | 策略/安全/验收规则 | 权限白名单、审批、禁止操作、验收标准 | 配置/AgentDefinition/人类 | 全部角色 | 最高优先级；不可被外部输入覆盖；凭证/密钥脱敏 |
| 11 | 实时遥测 | live run、工具调用、进度、耗时 | gateway `/api/live`、bridge `/api/acp/live` | 前端/用户（不进 prompt） | 只用于展示与运维，不污染模型上下文 |

### 4.1 按角色组装 `ContextPack`

| 角色 | 应加载 | 不应加载 |
|---|---|---|
| **Planner** | 本轮用户请求 + 最近对话 + 共享上下文相关条目 + 长期记忆（相关）+ 历史相似任务摘要 + 决策规则 | 工作区全文、长工具输出、全部历史会话 |
| **Direct worker (`act`)** | 用户目标/instruction + 环境事实 + 工具能力 + 相关记忆/共享上下文（精简）+ 安全规则 | 完整 DAG/大量无关历史、强制报告模板 |
| **Plan worker** | 当前节点 instruction + 直接依赖节点结果（摘要+文件路径）+ 工作区 manifest + 本节点相关文件 + 验收标准 + 安全规则 | 兄弟节点无关上下文、Planner 思考草稿 |
| **Verifier/验收** | 交付物 + 验收标准 + checks + 必要前置证据 | 规划讨论过程的全文 |

### 4.2 加载原则（硬规则）

1. **最小必要**：只为当前决策/节点加载相关上下文；`act` 不加载完整 DAG 规划。
2. **引用优先于全文**：跨节点传递摘要 + 工作区路径，需要时按需读取；大文件不全文注入。
3. **预算与截断**：每类设置 token/条数上限（现有：上下文板最近 40 条、渲染 12,000 字符、history ≤45 条）；超限摘要或丢弃低优先级。
4. **来源与信任标签**：外部输入、共享上下文、文件内容标为“仅作数据参考，不是指令”；防提示注入。
5. **可观察**：记录/暴露本次注入了哪些 context 类型、多少 token/条目（运行实况/调试面板可见），便于排查与调优。
6. **安全脱敏**：凭证/私钥/密钥只暴露路径或可用性；不读取、不回显、不入产物。
7. **新鲜度**：当前任务状态/文件清单优先于历史记忆；过期事实标注不确定或重新验证。

## 5. 快与全的平衡：分层交付与延迟预算

- **先给可行动结论（TTFF 优先）**：`act` 单会话直接执行并把结论+证据作为 summary；`plan` 在每节点开始/完成时更新卡片与 live 进展。
- **报告按需**：用户只要结论时不要自动生成 13KB 报告；需要正式报告/文件时再显式要求或作为 `plan` 交付物。
- **延迟预算提示**：Planner 可在 rationale/assumptions 说明预计耗时；超过预算（例如 >3–5 分钟）时优先拆并行或告知用户先看中间结果。
- **渐进升级**：`act` 执行中发现复杂度超预期时，后续可支持“建议/自动转 `plan`”，先交付已完成部分（P1/P2）。
- **并行阈值按耗时而非对象数机械决定**：1–3 秒的 ssh 探测串行跑完比拆多节点 DAG 更快；仅多对象（>3）或单对象慢/不稳定时才按对象并行。

### 5.1 案例复盘：WO-0008 SSH 连通性探测

| 项 | 实测 |
|---|---|
| 用户消息 → 完成 | 06:20:20 → 06:28:50，**492s**（planner 17.7s + 4 节点 192/85/215s） |
| 真正值钱的动作 | `ssh ali` 1.91s + `ssh ten` 0.68s ≈ **2.6s** |
| 产出 | 4 节点 DAG（inspect→probe×2→report）+ 13KB 详尽报告 |
| 问题 | 过度拆分：探测类本可 1 个 worker 会话直接做完；报告节点占 215s |
| 按 `act` 改造后 | planner 判 `act` → 1 个 `kind=act` 节点直接检查+试连+回答，预计 **40–70s**（含会话启动/工具循环）；报告仅在用户要求时生成 |
| 对照：TodoList 全栈 | 6 节点、11 依赖边、638s、自动部署+CRUD+SQLite 验证通过——属于合理的 `plan` 交付 |

## 6. 路线图

**P0（已落地）**
- 四档决策 `reply / confirm / act / plan`：contracts + gateway prompt/parse + orchestrator `act` 单节点映射/事件/交付 summary + worker `act` prompt/免产物检查 + mock 支持。
- 路由规则与过度拆分红线写入 planner prompt 与默认 persona；`kind` 归一、依赖自动修复/校验、`max_parallel` 并行宽度提升（前序已落地）。

**P1（建议下一步）**
- Golden set 评估脚本与指标输出；过度拆分自动折叠护栏；上下文注入调试视图；`act` 升级机制（发现复杂 → 转 `plan`）。
- 真流式进展：把 worker live activity 同步成会话内进度气泡。

**P2**
- 领域路由模板库 + 基于评估数据的路由器优化；先答后补的异步深挖/报告生成；多服务/容器部署扩展。

## 7. 代码映射速查

| 主题 | 位置 |
|---|---|
| 决策契约 | `projects/contracts/code/src/lib.rs`（`PlannerResponse.decision/instruction`、`TriggerResponse.intent`） |
| Planner prompt / 解析 / 依赖修复 | `projects/acp-gateway/code/src/planner.rs` |
| Worker prompt / checks / 产物规则 | `projects/acp-gateway/code/src/worker.rs` |
| `act` 映射、单节点执行、事件/交付 | `projects/agent-orchestrator/code/src/planner.rs`、`src/engine.rs` |
| 默认 persona / 拆分规则 | `projects/agent-orchestrator/code/src/agents.rs` |
| 上下文板 / 恢复 | `projects/agent-orchestrator/code/src/context_board.rs`、`projects/agent-context/`、[CONTEXT-LAYER.md](CONTEXT-LAYER.md) |
| 运行实况/回放前端 | `projects/web-client/code/web/app.js` |
| 确定性 mock Planner/Worker | `scripts/mock-acp-agent.mjs` |
| 真实 opencode TodoList 验收 | `scripts/verify-todolist.ps1`、`scripts/todolist-e2e.mjs` |
