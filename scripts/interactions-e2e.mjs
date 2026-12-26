// Interaction matrix E2E (deterministic stack, fast, no opencode needed):
//   A. 三种交互模式（入口意图）：reply / confirm / plan
//   B. 三种会话场景：Agent 单聊 / 含 Agent 群聊(@触发) / 普通会话不触发
//   C. 三种验收/交互模式：auto / rule / human
//   D. 人工验收的三种交互状态：pending（待验收）→ rejected（已驳回/返工中）→ accepted（已接受）
//   E. 三种人工动作：accept / reject（带 revision_note 返工）/ cancel（工单随 root 取消）
//
// Run via `pwsh scripts/verify-interactions.ps1` (starts deterministic stack with
// StepDelayMs=600 so the short rejected/rework window is reliably observable).

import { readFileSync } from "node:fs";

const IM = process.env.IM_URL || "http://127.0.0.1:8081";
const ORCH = process.env.ORCHESTRATOR_URL || "http://127.0.0.1:8082";

let passed = 0;
let failed = 0;
function check(cond, message) {
  if (cond) {
    passed += 1;
    console.log(`  PASS  ${message}`);
  } else {
    failed += 1;
    console.error(`  FAIL  ${message}`);
  }
}

async function getJson(url, timeoutMs = 10_000) {
  const res = await fetch(url, { signal: AbortSignal.timeout(timeoutMs) });
  if (!res.ok) throw new Error(`GET ${url} -> HTTP ${res.status}`);
  return res.json();
}

async function postJson(url, payload, timeoutMs = 60_000) {
  const res = await fetch(url, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(payload),
    signal: AbortSignal.timeout(timeoutMs),
  });
  const text = await res.text();
  let body = null;
  try {
    body = JSON.parse(text);
  } catch {
    body = text;
  }
  if (!res.ok) throw new Error(`POST ${url} -> HTTP ${res.status}: ${text}`);
  return body;
}

async function messagesOf(convId) {
  return (await getJson(`${IM}/api/conversations/${convId}/messages`)).messages;
}

async function send(convId, content) {
  return postJson(`${IM}/api/conversations/${convId}/messages`, { sender_id: "u_me", content });
}

async function rootIds() {
  return new Set((await getJson(`${ORCH}/api/roots`)).roots.map((r) => r.id));
}

async function waitFor(desc, probe, timeoutMs = 45_000, intervalMs = 200) {
  const deadline = Date.now() + timeoutMs;
  let last = null;
  while (Date.now() < deadline) {
    last = await probe();
    if (last) return last;
    await new Promise((r) => setTimeout(r, intervalMs));
  }
  throw new Error(`TIMEOUT waiting for: ${desc}`);
}

async function waitNewRoot(beforeIds, timeoutMs = 30_000) {
  const summary = await waitFor(
    "new root created",
    async () => {
      const roots = (await getJson(`${ORCH}/api/roots`)).roots;
      return roots.find((r) => !beforeIds.has(r.id)) || null;
    },
    timeoutMs,
    150,
  );
  return summary.id;
}

async function waitRootState(rootId, states, timeoutMs = 45_000) {
  return waitFor(
    `root ${rootId} state in ${states.join("/")}`,
    async () => {
      const root = await getJson(`${ORCH}/api/roots/${rootId}`);
      if (root.state === "failed" && !states.includes("failed")) {
        throw new Error(`root failed: ${JSON.stringify(root.nodes.map((n) => ({ key: n.key, error: n.last_error })))}`);
      }
      return states.includes(root.state) ? root : null;
    },
    timeoutMs,
    150,
  );
}

async function graphOf(rootId) {
  return getJson(`${ORCH}/api/roots/${rootId}/tickets`);
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// ---------------------------------------------------------------------------
console.log("== Interactions 0. preconditions ==");
const [imHealth, orchHealth, wiHealth, agents] = await Promise.all([
  getJson(`${IM}/health`),
  getJson(`${ORCH}/health`),
  getJson("http://127.0.0.1:8087/health"),
  getJson(`${ORCH}/api/agents`),
]);
check(imHealth.status === "ok" && orchHealth.status === "ok", "IM + orchestrator healthy");
check(wiHealth.status === "ok" && wiHealth.service === "workitem-service", "workitem component healthy");
check(
  agents.spi === "agent/v1" && agents.default_agent === "acp:mock" &&
    (agents.agents || []).some((r) => r.id === "acp:mock" && r.kind === "acp" && r.agent === "mock" && r.health?.ok === true) &&
    (agents.fallbacks || []).length === 0,
  "Agent SPI active: ACP-only acp:mock Agent (healthy, no fallback chain)",
);
check(
  (agents.definitions || []).some((d) => d.role === "planner" && d.runtime === "acp:mock" && d.shared_context === true) &&
    (agents.definitions || []).some((d) => d.role === "worker" && d.runtime === "acp:mock" && d.shared_context === true),
  "first-class Agent definitions include planner + worker sharing context",
);

// ---------------------------------------------------------------------------
console.log("== Interactions A/B1. 普通会话：不触发 Agent ==");
const rootsBeforeHuman = await rootIds();
const cLinBefore = (await messagesOf("c_lin")).length;
await send("c_lin", "林晓，中午吃什么？");
await waitFor("human DM message stored", async () => ((await messagesOf("c_lin")).length > cLinBefore ? true : null), 5_000, 100);
await sleep(600);
const cLinNew = (await messagesOf("c_lin")).slice(cLinBefore);
check(cLinNew.some((m) => m.sender_id === "u_me"), "human DM message stored/broadcast");
check(!cLinNew.some((m) => m.sender_id === "u_agent"), "human DM with u_lin does not trigger agent");
check((await rootIds()).size === rootsBeforeHuman.size, "human DM creates no root/work items");

const plainGroup = await postJson(`${IM}/api/conversations`, {
  kind: "group",
  title: "无 Agent 群",
  member_ids: ["u_lin", "u_chen"],
});
check(plainGroup.kind === "group" && !plainGroup.member_ids.includes("u_agent"), "created plain group without agent");
await send(plainGroup.id, "这个群没有 Agent，只聊协作安排");
await sleep(800);
const plainMsgs = await messagesOf(plainGroup.id);
check(plainMsgs.length === 1 && plainMsgs[0].sender_id === "u_me", "plain group message stays human-only");
check((await rootIds()).size === rootsBeforeHuman.size, "plain group creates no root/work items");

// ---------------------------------------------------------------------------
console.log("== Interactions A/B2. Agent 单聊：reply / confirm / plan 三模式 ==");
const rootsBeforeDirect = await rootIds();

// reply
let before = (await messagesOf("c_agent")).length;
await send("c_agent", "你好");
const replyMsg = await waitFor(
  "reply message",
  async () => {
    const nw = (await messagesOf("c_agent")).slice(before);
    return nw.find((m) => m.sender_id === "u_agent" && !m.card && /超级助手/.test(m.content)) || null;
  },
  15_000,
  150,
);
check(Boolean(replyMsg) && !replyMsg.card, "reply mode: small talk answered directly without card");
check((await rootIds()).size === rootsBeforeDirect.size, "reply mode creates no root/work items");

// confirm
before = (await messagesOf("c_agent")).length;
await send("c_agent", "帮我处理一下");
const confirmMsg = await waitFor(
  "confirm card",
  async () => {
    const nw = (await messagesOf("c_agent")).slice(before);
    return nw.find((m) => m.card?.type === "confirm") || null;
  },
  15_000,
  150,
);
check(confirmMsg.card.hints.length >= 2 && confirmMsg.card.question.length > 5, "confirm mode: returns Confirm card with question + hint chips");
check((await rootIds()).size === rootsBeforeDirect.size, "confirm mode creates no root/work items");

// plan (auto acceptance) directly
before = (await messagesOf("c_agent")).length;
const beforePlanRoots = await rootIds();
const planSentAt = Date.now();
await send("c_agent", "帮我起草一份上线检查清单");
const autoRootId = await waitNewRoot(beforePlanRoots);
const autoRoot = await waitRootState(autoRootId, ["closed"]);
check(autoRoot.nodes.length >= 3, `plan mode: DAG created (${autoRoot.nodes.length} nodes)`);
check(autoRoot.plan_source === "acp:mock" && autoRoot.conversation_kind === "direct", "plan mode root attributed to direct chat + ACP planner source recorded");
const autoMsgs = (await messagesOf("c_agent")).slice(before);
check(autoMsgs.some((m) => m.card?.type === "work"), "plan mode emits Work DAG card");
const autoDelivery = autoMsgs.find((m) => m.card?.type === "delivery" && m.card.root_id === autoRootId);
check(Boolean(autoDelivery) && autoDelivery.card.artifacts.length >= 2, "plan mode emits Delivery card with artifacts");
const autoGraph = await graphOf(autoRootId);
check(
  autoGraph.root.root_state === "closed" && autoGraph.items.every((t) => t.status === "done") && autoGraph.items.length === autoRoot.nodes.length,
  "plan mode: workitem root closed + task tickets done",
);

// ---------------------------------------------------------------------------
console.log("== Interactions C1. auto 验收模式 ==");
check(autoRoot.acceptance === "auto" && autoRoot.acceptance_state === "accepted", "auto acceptance: root closed/accepted");
check(autoRoot.acceptance_by === "bfa:auto", `auto acceptance acceptor is bfa:auto (${autoRoot.acceptance_by})`);
check(autoDelivery.card.acceptance.policy === "auto" && autoDelivery.card.acceptance.state === "accepted", "auto acceptance: Delivery card policy=auto state=accepted");
check(autoGraph.root.acceptance_policy === "auto" && autoGraph.root.acceptance_state === "accepted", "auto acceptance: root ticket policy/state synced");

// ---------------------------------------------------------------------------
console.log("== Interactions B3/C2. 含 Agent 群聊：普通消息不触发，@触发 + rule 验收 ==");
const groupBefore = (await messagesOf("c_group")).length;
const rootsBeforeGroup = await rootIds();
await send("c_group", "大家好，同步一下今天的进度");
await sleep(900);
const groupPlainNew = (await messagesOf("c_group")).slice(groupBefore);
check(groupPlainNew.some((m) => m.sender_id === "u_me") && !groupPlainNew.some((m) => m.sender_id === "u_agent"), "group plain message does not trigger agent");
check((await rootIds()).size === rootsBeforeGroup.size, "group plain message creates no root");

const ruleBefore = (await messagesOf("c_group")).length;
await send("c_group", "@超级助手 规则验收：帮我整理一份项目周报模板");
const ruleRootId = await waitNewRoot(rootsBeforeGroup);
const ruleRoot = await waitRootState(ruleRootId, ["closed"]);
const ruleMsgs = (await messagesOf("c_group")).slice(ruleBefore);
const ruleDelivery = ruleMsgs.find((m) => m.card?.type === "delivery" && m.card.root_id === ruleRootId);
const ruleGraph = await graphOf(ruleRootId);
check(ruleRoot.conversation_kind === "group" && ruleRoot.requester_id === "u_me", "group @mention triggers agent task attributed to requester");
check(ruleRoot.acceptance === "rule" && ruleRoot.acceptance_state === "accepted", "rule acceptance: root closed/accepted");
check(ruleRoot.acceptance_by === "bfa:rule:checks-passed", `rule acceptance acceptor is bfa:rule:checks-passed (${ruleRoot.acceptance_by})`);
check(ruleDelivery?.card?.acceptance?.policy === "rule" && ruleDelivery?.card?.acceptance?.state === "accepted", "rule acceptance: Delivery card policy=rule state=accepted");
check(ruleGraph.root.root_state === "closed" && ruleGraph.root.acceptance_state === "accepted", "rule acceptance: root ticket synced");
check(ruleGraph.items.every((t) => t.status === "done") && ruleMsgs.some((m) => m.card?.type === "work" && m.card.root_id === ruleRootId), "rule acceptance: tickets done + Work card present");

// ---------------------------------------------------------------------------
console.log("== Interactions C3/D. human 验收模式：pending → rejected → pending → accepted ==");
const humanRootsBefore = await rootIds();
const humanMsgBefore = (await messagesOf("c_agent")).length;
await send("c_agent", "人工验收：整理一份项目周报模板");
const humanRootId = await waitNewRoot(humanRootsBefore);
const humanRootPending = await waitRootState(humanRootId, ["verifying"]);
const humanDeliveryPending = (
  await waitFor(
    "pending delivery card",
    async () => {
      const nw = (await messagesOf("c_agent")).slice(humanMsgBefore);
      return nw.find((m) => m.card?.type === "delivery" && m.card.root_id === humanRootId && m.card.acceptance.state === "pending") || null;
    },
    30_000,
    150,
  )
);
const humanGraphPending = await graphOf(humanRootId);
check(
  humanRootPending.acceptance === "human" && humanRootPending.acceptance_state === "pending" && humanRootPending.acceptance_by === null,
  "human acceptance state 1/3 pending: root verifying/pending, no acceptor yet",
);
check(
  humanDeliveryPending.card.acceptance.policy === "human" && humanDeliveryPending.card.acceptance.state === "pending",
  "human acceptance state pending: Delivery card waits for accept/reject",
);
check(
  humanGraphPending.root.root_state === "verifying" && humanGraphPending.root.acceptance_state === "pending",
  "human acceptance state pending: workitem root synced verifying/pending",
);
const defaultArtName = "delivery-report.md";
const pendingReportDigest = (humanDeliveryPending.card.artifacts.find((a) => a.name === defaultArtName) || {}).digest;

// reject -> state 2/3 rejected + rework
const rejectAt = Date.now();
const rejectRes = await postJson(`${IM}/api/agent/actions`, {
  root_work_item_id: humanRootId,
  action: "reject",
  user_id: "u_me",
  user_name: "你",
  text: "请补充风险说明与下一步行动，并标注修订版本",
});
check(rejectRes.ok === true, "human action reject accepted");
const rootRejected = await getJson(`${ORCH}/api/roots/${humanRootId}`);
const graphRejected = await graphOf(humanRootId);
check(
  rootRejected.state === "running" && rootRejected.acceptance_state === "rejected" && /风险说明/.test(rootRejected.revision_note || ""),
  "human acceptance state 2/3 rejected: root running/rejected with revision_note",
);
check(
  graphRejected.root.root_state === "running" &&
    graphRejected.root.acceptance_state === "rejected" &&
    /风险说明/.test(graphRejected.root.revision_note || ""),
  "human acceptance state rejected: workitem root synced with revision_note",
);
const wiEventsAtReject = readFileSync("projects/workitem-service/artifacts/data/events.jsonl", "utf8");
const resetLines = wiEventsAtReject
  .split(/\r?\n/)
  .filter((line) => {
    try {
      const e = JSON.parse(line);
      return (
        e.kind === "execution.updated" &&
        e.root_id === humanRootId &&
        e.data?.reset === true &&
        e.data?.status === "idle" &&
        e.data?.previous_status === "done"
      );
    } catch {
      return false;
    }
  });
const idleReady = graphRejected.items.some((t) => t.status === "idle") && graphRejected.ready_ids.length >= 1;
check(
  idleReady || resetLines.length >= 1,
  `human reject resets deliverable tickets to idle and re-derives ready set (${idleReady ? "observed idle + ready_ids" : `${resetLines.length} reset event(s) recorded; rework re-dispatched from idle`})`,
);

const humanRootPending2 = await waitRootState(humanRootId, ["verifying"], 45_000);
const humanDeliveryPending2 = await waitFor(
  "reworked pending delivery",
  async () => {
    const nw = (await messagesOf("c_agent")).slice(humanMsgBefore);
    return (
      nw
        .filter((m) => m.card?.type === "delivery" && m.card.root_id === humanRootId && m.card.acceptance.state === "pending" && /已按驳回意见修订/.test(m.card.summary || ""))
        .pop() || null
    );
  },
  60_000,
  200,
);
const graphPending2 = await graphOf(humanRootId);
const newReportDigest = (humanDeliveryPending2.card.artifacts.find((a) => a.name === defaultArtName) || {}).digest;
check(humanRootPending2.acceptance_state === "pending" && humanRootPending2.acceptance_by === null, "rework finished back in pending state");
check(graphPending2.root.root_state === "verifying" && graphPending2.root.acceptance_state === "pending", "rework finished: workitem root back to verifying/pending");
check(newReportDigest && newReportDigest !== pendingReportDigest, "reworked artifact has a fresh SHA-256 digest");
check(graphPending2.items.every((t) => t.status === "done") && graphPending2.ready_ids.length === 0, "reworked tickets done, ready set empty");
console.log(`  ... reject -> rework -> pending took ${((Date.now() - rejectAt) / 1000).toFixed(1)}s`);

// accept -> state 3/3 accepted
const acceptRes = await postJson(`${IM}/api/agent/actions`, {
  root_work_item_id: humanRootId,
  action: "accept",
  user_id: "u_me",
  user_name: "你",
  text: null,
});
check(acceptRes.ok === true, "human action accept accepted");
const humanRootAccepted = await waitRootState(humanRootId, ["closed"], 15_000);
const humanGraphAccepted = await graphOf(humanRootId);
const humanDeliveryAccepted = await waitFor(
  "accepted delivery card",
  async () => {
    const nw = (await messagesOf("c_agent")).slice(humanMsgBefore);
    return (
      nw
        .filter((m) => m.card?.type === "delivery" && m.card.root_id === humanRootId && m.card.acceptance.state === "accepted")
        .pop() || null
    );
  },
  15_000,
  150,
);
check(
  humanRootAccepted.acceptance_state === "accepted" && /user:/.test(humanRootAccepted.acceptance_by || ""),
  "human acceptance state 3/3 accepted: closed with user acceptor",
);
check(
  humanGraphAccepted.root.root_state === "closed" && humanGraphAccepted.root.acceptance_state === "accepted",
  "human accepted: workitem root synced closed/accepted",
);
check(
  humanDeliveryAccepted.card.acceptance.state === "accepted" && humanDeliveryAccepted.card.acceptance.by?.startsWith("user:"),
  "human accepted: Delivery card updated to accepted with acceptor",
);

// ---------------------------------------------------------------------------
console.log("== Interactions E. cancel 人工动作：running -> cancelled，旧 DAG 只读归档 ==");
const cancelBefore = await rootIds();
await send("c_agent", "帮我调研 Rust Web 框架并输出对比报告");
const cancelRootId = await waitNewRoot(cancelBefore);
const cancelRes = await postJson(`${IM}/api/agent/actions`, {
  root_work_item_id: cancelRootId,
  action: "cancel",
  user_id: "u_me",
  user_name: "你",
  text: null,
});
check(cancelRes.ok === true, "human action cancel accepted");
const cancelRoot = await waitRootState(cancelRootId, ["cancelled"], 10_000);
const cancelGraph = await graphOf(cancelRootId);
check(cancelRoot.acceptance_state === "not_required", "cancelled root acceptance state not_required");
check(
  cancelGraph.root.root_state === "cancelled" &&
    cancelGraph.items.some((t) => t.status === "cancelled") &&
    !cancelGraph.items.some((t) => t.status === "running"),
  "cancel syncs root + running/pending task tickets to cancelled",
);
check(
  cancelGraph.ready_ids.length >= 0 && cancelGraph.items.every((t) => ["cancelled", "done"].includes(t.status)),
  "cancelled DAG has no active/idle tickets left",
);

// ---------------------------------------------------------------------------
console.log("== Interactions F. 审计事件覆盖三种状态/模式 ==");
const ctxData = await getJson(`${ORCH}/api/contexts/c_agent`);
const ctxEntries = ctxData.entries || [];
const ctxKinds = new Set(ctxEntries.map((e) => e.kind));
check(
  ["request", "plan", "node_result", "rejection", "acceptance", "cancel"].every((k) => ctxKinds.has(k)),
  `conversation shared context board records ${[...ctxKinds].join(", ")}`,
);
check(
  ctxEntries.some((e) => e.author === "planner:mock") &&
    ctxEntries.some((e) => e.author.startsWith("worker:")) &&
    ctxEntries.some((e) => e.author.startsWith("human:")),
  "shared context entries attribute planner, worker and human authors",
);
const sharedHumanRoot = await getJson(`${ORCH}/api/roots/${humanRootId}`);
const rootCtxKinds = new Set((sharedHumanRoot.shared_context || []).map((e) => e.kind));
check(
  ["request", "plan", "node_result", "rejection", "acceptance"].every((k) => rootCtxKinds.has(k)),
  `root snapshot carries shared context ${[...rootCtxKinds].join(", ")}`,
);
const humanBoard = readFileSync(
  `projects/acp-gateway/artifacts/workspaces/${humanRootId}/AGENT_CONTEXT.md`,
  "utf8",
);
check(
  humanBoard.includes("# AGENT_CONTEXT") && humanBoard.includes("worker:") && humanBoard.includes("rejection"),
  "gateway materialized AGENT_CONTEXT.md with shared planner/worker/human entries",
);
const events = readFileSync("projects/agent-orchestrator/artifacts/data/events.jsonl", "utf8");
check(
  events.includes('"kind":"acceptance.rejected"') &&
    events.includes('"kind":"acceptance.accepted"') &&
    events.includes('"kind":"root.cancelled"'),
  "orchestrator audit log records reject + accept + cancel",
);
const wiEvents = readFileSync("projects/workitem-service/artifacts/data/events.jsonl", "utf8");
check(
  wiEvents.includes('"kind":"execution.updated"') &&
    wiEvents.includes('"kind":"root.state_changed"') &&
    wiEvents.includes('"kind":"relation.created"'),
  "workitem audit log records ticket relations, execution updates and root state changes",
);

console.log("");
if (failed > 0) {
  console.error(`Interactions E2E FAILED: ${failed} failure(s), ${passed} passed`);
  process.exit(1);
}
console.log(`Interactions E2E PASSED: ${passed} checks`);
