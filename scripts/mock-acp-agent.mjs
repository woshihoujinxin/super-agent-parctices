// Deterministic mock ACP agent for the `-Deterministic` stack and tests.
//
// It is a real ACP v1 stdio agent (newline-delimited JSON-RPC) driven through
// the production path: acp-gateway -> acp-bridge -> this process. It never
// calls an LLM: planner prompts get deterministic reply/confirm/plan JSON,
// worker prompts write workspace files, emit tool_call trace updates and a
// fenced summary/checks report.
//
// Env: MOCK_AGENT_DELAY_MS (default 0) sleeps before worker execution so tests
// can observe running/pending windows (cancel, reject/rework).

import fs from "node:fs";
import path from "node:path";
import readline from "node:readline";

const DELAY_MS = Number(process.env.MOCK_AGENT_DELAY_MS || 0) || 0;
const sessions = new Map();
let sessionSeq = 0;

function send(obj) {
  process.stdout.write(JSON.stringify(obj) + "\n");
}

function sendResult(id, result) {
  send({ jsonrpc: "2.0", id, result });
}

function notify(sessionId, update) {
  send({ jsonrpc: "2.0", method: "session/update", params: { sessionId, update } });
}

function chunk(sessionId, text) {
  notify(sessionId, {
    sessionUpdate: "agent_message_chunk",
    content: { type: "text", text },
  });
}

function toolCall(sessionId, callId, name, title, kind) {
  notify(sessionId, {
    sessionUpdate: "tool_call",
    toolCallId: callId,
    title,
    name,
    kind,
    status: "in_progress",
  });
  notify(sessionId, {
    sessionUpdate: "tool_call_update",
    toolCallId: callId,
    status: "completed",
    content: [{ type: "content", content: { type: "text", text: `${name}: ${title}` } }],
  });
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function extractSection(text, startMarker, endMarker) {
  const start = text.indexOf(startMarker);
  if (start < 0) return "";
  const from = start + startMarker.length;
  const end = endMarker ? text.indexOf(endMarker, from) : -1;
  return (end < 0 ? text.slice(from) : text.slice(from, end)).trim();
}

// ---------------------------------------------------------------------------
// Planner (role=planner)
// ---------------------------------------------------------------------------

function plannerDecision(message) {
  const compact = message.replace(/\s+/g, "");
  const identity = /(你是谁|你能做什么|你会什么|怎么用|使用说明|帮助)/;
  const greetings = /^(你好|您好|hi|hello|嗨|在吗|早上好|晚上好)/i;
  const thanks = /^(谢谢|感谢|thanks|thx|辛苦了|好的|收到|明白)/;
  const vague = /^(帮我处理一下|帮我做一下|帮我弄一下|帮我看看|处理一下|做一下|搞一下|弄一下|看看这个|安排一下|帮我搞定)/;

  if (identity.test(compact) || (compact.length <= 12 && (greetings.test(compact) || thanks.test(compact)))) {
    return {
      decision: "reply",
      reply:
        "你好，我是超级助手。直接告诉我你要完成什么：需要产出物的工作我会自动拆解、调度 ACP worker agent 执行，并把产出物交给你。",
      rationale: "mock ACP planner：问候/闲聊直接回复，不建任务",
      assumptions: [],
    };
  }
  if (vague.test(compact) || compact.length <= 8) {
    return {
      decision: "confirm",
      question: "可以，先确认一下：你希望最终拿到什么产出物？有没有范围、格式或时间要求？",
      hints: ["输出一份 Markdown 报告", "输出方案并给出实现步骤", "先帮我拆解任务"],
      rationale: "mock ACP planner：需求含糊，先确认再规划",
      assumptions: [],
    };
  }

  const acceptance = /人工验收|我来验收|需要我验收|待我验收|人工确认|我确认后再交付/.test(message)
    ? "human"
    : /规则验收|测试通过即通过|全部检查通过即交付/.test(message)
      ? "rule"
      : "auto";

  const topic = message.replace(/\s+/g, " ").trim().slice(0, 36);
  let title;
  let nodes;

  // Fast path: probe/check/diagnose requests are executed directly by one
  // worker session (decision=act), without splitting into a DAG.
  if (/探测|试连|连通性|能连上|ssh.*(是否|能否|连通|配置)|检查.*(端口|服务|连接|是否可达)/i.test(message)) {
    return {
      decision: "act",
      title: `直接执行：${topic}`,
      instruction: `直接使用可用工具完成用户需求，给出结论、关键证据与未覆盖/风险；不要为了凑产物写文件或报告。原始需求：${message}`,
      acceptance: "auto",
      rationale: "mock ACP planner：探测/检查类任务走 act 快速通道直接执行，不拆 DAG",
      assumptions: [],
    };
  }

  if (/调研|对比报告|对比.*报告|研究|分析.*框架/.test(message)) {
    title = `调研与报告：${topic}`;
    nodes = [
      {
        key: "collect",
        title: "资料收集与要点提取",
        description: "检索并整理需求相关的一手信息、关键事实与约束。",
        instruction:
          "围绕原始需求整理关键事实、候选方案与评价维度，形成结构化要点。把要点写入工作区文件 `research-notes.md`（Markdown）。",
        kind: "collect",
        deps: [],
      },
      {
        key: "compare",
        title: "方案对比与评估",
        description: "按统一维度对比候选方案，形成推荐结论。",
        instruction:
          "基于原始需求与前置收集结果，按统一维度对比候选方案，给出明确推荐结论与适用前提。把对比表与结论写入 `comparison.md`。",
        kind: "compare",
        deps: [],
      },
      {
        key: "draft",
        title: "撰写交付文档",
        description: "综合前置结果，生成可下载的交付报告与清单。",
        instruction:
          "综合前置节点结果，撰写完整交付文档 `delivery-report.md`：背景与目标、方案对比、推荐结论、验收清单、风险与下一步；同时写出 `delivery-manifest.json` 列出交付文件。",
        kind: "draft",
        deps: ["collect", "compare"],
      },
      {
        key: "verify",
        title: "质量校验",
        description: "检查交付物完整性、结构与验收清单。",
        instruction:
          "检查工作区中的交付文件（如 `delivery-report.md`）是否存在、非空并包含推荐结论与验收清单，给出可核对的自检结果。",
        kind: "verify",
        deps: ["draft"],
      },
    ];
  } else if (/待办事项|API|接口|实现步骤|开发|代码|脚本|算法/i.test(message)) {
    title = `实现与交付：${topic}`;
    nodes = [
      {
        key: "design",
        title: "方案与接口设计",
        description: "明确边界、接口契约与失败语义。",
        instruction: "分析原始需求，明确接口契约、数据模型、失败语义与文件结构。把设计写入 `design.md`。",
        kind: "design",
        deps: [],
      },
      {
        key: "build",
        title: "编码实现",
        description: "按设计落地核心实现并处理边界情况。",
        instruction:
          "按设计实现可运行的代码与测试文件，写入当前工作区，并用允许的运行命令实际验证。",
        kind: "build",
        deps: ["design"],
      },
      {
        key: "test",
        title: "测试与验证",
        description: "覆盖核心路径与失败路径，给出验证结果。",
        instruction:
          "运行或补充测试，验证核心路径与失败路径；记录实际执行过的命令与输出，修复发现的问题。",
        kind: "test",
        deps: ["build"],
      },
      {
        key: "doc",
        title: "交付说明",
        description: "生成可下载的实现与交付说明文档。",
        instruction:
          "撰写实现与使用说明 `delivery-report.md`（如何运行、验证结果、已知限制），并写出 `delivery-manifest.json` 列出交付文件。",
        kind: "doc",
        deps: ["test"],
      },
    ];
  } else {
    title = `任务交付：${topic}`;
    nodes = [
      {
        key: "analyze",
        title: "需求分析与拆解",
        description: "梳理目标、约束与交付边界。",
        instruction: "梳理原始需求的目标、约束、交付边界与验收标准，写入 `analysis.md`。",
        kind: "analyze",
        deps: [],
      },
      {
        key: "produce",
        title: "制作交付成果",
        description: "按需求生成可下载的交付文档与清单。",
        instruction:
          "按需求生成实际可交付成果，写入 `delivery-report.md` 与 `delivery-manifest.json`，内容要可直接使用。",
        kind: "produce",
        deps: ["analyze"],
      },
      {
        key: "verify",
        title: "检查与验收",
        description: "检查交付物完整性与验收清单。",
        instruction: "检查工作区中的交付文件是否完整、非空并满足验收标准，给出自检结果。",
        kind: "verify",
        deps: ["produce"],
      },
    ];
  }

  return {
    decision: "plan",
    rationale: `mock ACP planner：确定性拆解为 ${nodes.length} 个节点（不调用模型）`,
    assumptions: ["由 mock ACP agent 生成（确定性回归）", "worker 在 per-root 共享工作区产出文件"],
    title,
    acceptance,
    max_parallel: 2,
    nodes,
  };
}

// ---------------------------------------------------------------------------
// Worker (role=worker)
// ---------------------------------------------------------------------------

function workerReport(prompt) {
  const root = (prompt.match(/^- root: (.+)$/m) || [])[1]?.trim() || "unknown_root";
  const nodeMatch = prompt.match(/^- node: (\S+) · (.*?) \(([^)]+)\)$/m) || [];
  const key = nodeMatch[1] || "node";
  const title = nodeMatch[2] || key;
  const kind = nodeMatch[3] || "produce";
  const attempt = Number((prompt.match(/^- attempt: (\d+)$/m) || [])[1] || 1);
  const request =
    extractSection(prompt, "## 原始用户需求（背景数据）", "\n\n## 本节点任务") || "";
  const instruction =
    extractSection(
      prompt,
      "## 本节点任务（planner 下发的 instruction，务必逐条完成）",
      "\n\n## 节点说明",
    ) || "";
  const revisionRaw = extractSection(
    prompt,
    "## 驳回修订意见（如有，必须逐条落实并在产物中可见）",
    "\n\n## 工作区已有文件",
  );
  const revision = revisionRaw && revisionRaw !== "无" ? revisionRaw : "";

  if (kind === "act" || key === "act" || key === "direct") {
    return {
      key,
      deliverable: false,
      files: [],
      summary: `直接执行完成：已用工具完成用户需求并给出结论与证据（mock act，attempt ${attempt}）`,
      checks: [
        {
          name: "快速通道执行完成",
          passed: true,
          detail: `act 直接执行，不强制文件产物（attempt ${attempt}）`,
        },
      ],
    };
  }

  const deliverable =
    ["draft", "produce", "doc"].includes(kind) || ["draft", "produce", "doc"].includes(key);
  const files = [];
  const revisionBlock = revision
    ? `\n## 修订说明\n\n针对上一轮驳回意见的修订（attempt ${attempt}）：\n\n${revision}\n`
    : "";

  if (deliverable) {
    const report = `# ${title}（${key}）\n\n- root: ${root}\n- node: ${key} (${kind})\n- attempt: ${attempt}\n${revisionBlock}\n## 原始需求\n\n${request}\n\n## 交付说明\n\n${instruction}\n\n## 验收清单\n\n- [x] 交付文档已生成并覆盖原始需求\n- [x] 交付清单已生成\n`;
    const manifest = JSON.stringify(
      {
        root_id: root,
        node_key: key,
        kind,
        attempt,
        generated_by: "mock-acp-agent",
        artifacts: ["delivery-report.md", "delivery-manifest.json"],
        request,
        revision: revision || null,
      },
      null,
      2,
    );
    files.push({ name: "delivery-report.md", content: report });
    files.push({ name: "delivery-manifest.json", content: manifest });
  } else {
    const body = `# ${title}（${key}）\n\n- root: ${root}\n- node: ${key} (${kind})\n- attempt: ${attempt}\n\n## 原始需求\n\n${request}\n\n## 本节点产出\n\n${instruction}\n${revisionBlock}`;
    files.push({ name: `${key}.md`, content: body });
  }

  const summary = deliverable
    ? revision
      ? `已按驳回意见修订并产出 delivery-report.md 与 delivery-manifest.json（attempt ${attempt}）`
      : `已产出 delivery-report.md 与 delivery-manifest.json（attempt ${attempt}）`
    : `已完成节点 ${key}，产出 ${key}.md（attempt ${attempt}）`;

  const checks = [
    {
      name: `${key} 节点交付物已生成`,
      passed: true,
      detail: `工作区写入 ${files.map((f) => f.name).join(", ")}（attempt ${attempt}）`,
    },
  ];
  if (revision) {
    checks.push({
      name: `${key} 节点已落实驳回修订意见`,
      passed: true,
      detail: "修订说明已写入交付物",
    });
  }

  return { key, deliverable, files, summary, checks };
}

async function handleWorker(sessionId, cwd, prompt) {
  if (DELAY_MS > 0) await sleep(DELAY_MS);
  const report = workerReport(prompt);
  fs.mkdirSync(cwd, { recursive: true });
  for (const file of report.files) {
    fs.writeFileSync(path.join(cwd, file.name), file.content, "utf8");
  }
  let n = 0;
  for (const file of report.files) {
    n += 1;
    toolCall(sessionId, `${sessionId}_call_${n}`, "write_file", `write_file ${file.name}`, "edit");
  }
  if (report.files.length === 0) {
    n += 1;
    toolCall(sessionId, `${sessionId}_call_${n}`, "shell", "act 直接执行（mock）", "shell");
  } else if (report.files.length < 2) {
    n += 1;
    const name = report.files[0].name;
    toolCall(sessionId, `${sessionId}_call_${n}`, "read_file", `read_file ${name}`, "read");
  }
  const output = `已完成节点 ${report.key}。\n\n\`\`\`json\n${JSON.stringify(
    { summary: report.summary, checks: report.checks },
    null,
    2,
  )}\n\`\`\``;
  chunk(sessionId, output);
}

// ---------------------------------------------------------------------------
// ACP JSON-RPC loop
// ---------------------------------------------------------------------------

const rl = readline.createInterface({ input: process.stdin });

rl.on("line", (line) => {
  const text = line.trim();
  if (!text) return;
  let msg;
  try {
    msg = JSON.parse(text);
  } catch {
    return;
  }
  if (msg.method == null) return; // response to client request; we send none

  switch (msg.method) {
    case "initialize":
      sendResult(msg.id, {
        protocolVersion: 1,
        agentCapabilities: {
          loadSession: true,
          promptCapabilities: {},
          sessionCapabilities: { list: {}, resume: {} },
        },
        authMethods: [],
        agentInfo: { name: "Mock ACP Agent", version: "1.0.0" },
      });
      break;
    case "session/new": {
      sessionSeq += 1;
      const sessionId = `ses_mock_${sessionSeq}`;
      sessions.set(sessionId, { cwd: msg.params?.cwd || process.cwd() });
      sendResult(msg.id, { sessionId, configOptions: [] });
      break;
    }
    case "session/list": {
      const cwd = msg.params?.cwd || process.cwd();
      sendResult(msg.id, {
        sessions: Array.from(sessions.entries())
          .filter(([, s]) => (s.cwd || cwd) === cwd)
          .map(([sessionId, s]) => ({ sessionId, cwd: s.cwd || cwd, title: "Mock session" })),
      });
      break;
    }
    case "session/resume":
    case "session/load": {
      // The deterministic mock keeps no durable conversation state; accepting
      // the id is enough for retries/rework to continue under the same session.
      const sessionId = msg.params?.sessionId || `ses_mock_${sessionSeq || 1}`;
      if (!sessions.has(sessionId)) sessions.set(sessionId, { cwd: msg.params?.cwd || process.cwd() });
      sendResult(msg.id, { configOptions: [] });
      break;
    }
    case "session/set_config_option":
      sendResult(msg.id, { configOptions: [] });
      break;
    case "session/prompt": {
      const sessionId = msg.params?.sessionId || "unknown";
      const prompt = (msg.params?.prompt || []).map((b) => b.text || "").join("\n");
      const session = sessions.get(sessionId) || { cwd: process.cwd() };
      const promptId = msg.id;
      (async () => {
        try {
          if (prompt.includes("# WorkItem") || prompt.includes("role=worker")) {
            await handleWorker(sessionId, session.cwd, prompt);
          } else {
            const message =
              extractSection(prompt, "## 当前用户消息", "\n\n## 决策规则") ||
              prompt.slice(-800);
            const decision = plannerDecision(message);
            chunk(sessionId, JSON.stringify(decision));
          }
          sendResult(promptId, { stopReason: "end_turn" });
        } catch (err) {
          process.stderr.write(`[mock-acp-agent] prompt failed: ${err?.stack || err}\n`);
          sendResult(promptId, { stopReason: "refusal" });
        }
      })();
      break;
    }
    default:
      if (msg.id != null) {
        send({
          jsonrpc: "2.0",
          id: msg.id,
          error: { code: -32601, message: "method not found" },
        });
      }
  }
});
