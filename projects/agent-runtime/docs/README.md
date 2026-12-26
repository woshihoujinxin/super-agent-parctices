# agent-runtime

## 定位

**无状态 worker 执行器**：每次只处理 orchestrator 派发的一个 DAG 节点任务（`ExecuteRequest`），
返回摘要、结构化输出、交付物草稿和自检项。可独立横向扩容，不直接接触 IM 或编排状态。

## 接口（默认 `http://127.0.0.1:8083`）

- `GET /health`：返回当前 executor（是否启用 DeepSeek）。
- `POST /api/execute`：`ExecuteRequest → ExecuteResponse`。

## 节点类型

| kind | 行为 |
|------|------|
| `collect` / `compare` / `analyze` / `design` / `build` / `test` | 确定性 worker 生成对应阶段摘要与结构化 output（覆盖测试/结构校验类检查） |
| `draft` / `produce` / `doc` | 生成交付文档 `delivery-report.md` + 清单 `delivery-manifest.json`，附带 `CheckResult` |
| `verify` | 质量校验：前置产出完整、结构与产物引用、验收标准核对 |

交付文档按领域（Research / Code / Generic）生成；若 `revision_note` 非空，写入
「针对上一轮驳回意见的修订」章节（人工驳回返工的可见证据）。

## 执行器

- 默认：**确定性 demo worker**（不联网、可重复、测试稳定）。
- 可选：配置 `DEEPSEEK_API_KEY`（及可选 `DEEPSEEK_BASE_URL`、`DEEPSEEK_MODEL`）后，
  交付文档节点会尝试调用 DeepSeek `chat/completions` 起草/润色；调用失败自动回退确定性报告。

## 环境变量

| 变量 | 默认 | 说明 |
|------|------|------|
| `RUNTIME_BIND` | `127.0.0.1:8083` | 监听地址 |
| `RUNTIME_STEP_DELAY_MS` | `700` | 模拟每个节点耗时（smoke 用 300，单测用 0） |
| `DEEPSEEK_API_KEY` | 未设置 | 设置后启用 LLM 辅助起草 |
| `DEEPSEEK_BASE_URL` | `https://api.deepseek.com` | OpenAI 兼容地址 |
| `DEEPSEEK_MODEL` | `deepseek-chat` | 模型名 |

## 运行与测试

```powershell
cargo run -p agent-runtime
cargo test -p agent-runtime
```

测试覆盖：Research 报告（含 `Axum` 与验收清单）与 2 个 artifact；`verify` 节点检查；未知 kind 回退。
