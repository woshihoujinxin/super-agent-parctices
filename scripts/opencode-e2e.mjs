// End-to-end verification of the REAL opencode runtime through ACP:
//   IM -> orchestrator -> acp-gateway -> acp-bridge -> `opencode acp` (planner + worker)
// Assumes the stack was started with scripts/start-all.ps1 (default ACP mode,
// not -Deterministic) and that `opencode` is installed and authenticated.
// Run via `pwsh scripts/verify-opencode.ps1` (handles startup/teardown).

import { existsSync, readFileSync } from "node:fs";
import path from "node:path";

const IM = process.env.IM_URL || "http://127.0.0.1:8081";
const ORCH = process.env.ORCHESTRATOR_URL || "http://127.0.0.1:8082";
const GATEWAY = process.env.ACP_GATEWAY_URL || "http://127.0.0.1:8085";
const BRIDGE = process.env.ACP_BRIDGE_URL || "http://127.0.0.1:8086";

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

async function getJson(url) {
  const res = await fetch(url);
  if (!res.ok) throw new Error(`GET ${url} -> HTTP ${res.status}`);
  return res.json();
}

async function postJson(url, payload) {
  const res = await fetch(url, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(payload),
  });
  const text = await res.text();
  if (!res.ok) throw new Error(`POST ${url} -> HTTP ${res.status}: ${text}`);
  return JSON.parse(text);
}

async function messagesOf(convId) {
  return (await getJson(`${IM}/api/conversations/${convId}/messages`)).messages;
}

async function waitFor(desc, probe, timeoutMs = 240_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const result = await probe();
    if (result) return result;
    await new Promise((r) => setTimeout(r, 700));
  }
  throw new Error(`TIMEOUT waiting for: ${desc}`);
}

async function download(artifact) {
  const res = await fetch(artifact.url);
  if (!res.ok) throw new Error(`download ${artifact.name} -> HTTP ${res.status}`);
  return res.text();
}

function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

// ---------------------------------------------------------------------------
// Preconditions: ACP gateway + bridge + opencode available
// ---------------------------------------------------------------------------

console.log("== opencode E2E 0. preconditions ==");
const [bridgeHealth, bridgeAgents, gatewayHealth, gatewayAgents, agents] = await Promise.all([
  getJson(`${BRIDGE}/health`),
  getJson(`${BRIDGE}/api/agents`),
  getJson(`${GATEWAY}/health`),
  getJson(`${GATEWAY}/api/agents`),
  getJson(`${ORCH}/api/agents`),
]);
check(bridgeHealth.status === "ok" && bridgeHealth.service === "acp-bridge", "acp-bridge healthy");
const opencodeAgent = (bridgeAgents.agents || []).find((a) => a.id === "opencode");
check(Boolean(opencodeAgent && opencodeAgent.available), `opencode adapter available (${opencodeAgent?.command})`);
check(gatewayHealth.status === "ok" && gatewayHealth.bridge_ok === true, "acp-gateway healthy and bridge reachable");
check(
  gatewayAgents.role_bindings?.planner?.agent === "opencode" &&
    gatewayAgents.role_bindings?.worker?.agent === "opencode",
  "gateway role bindings: planner=opencode, worker=opencode",
);
check(
  agents.spi === "agent/v1" && agents.default_agent === "acp:opencode",
  `orchestrator Agent SPI default is acp:opencode (spi=${agents.spi}, default=${agents.default_agent})`,
);
check(
  (agents.agents || []).length === 1 &&
    (agents.agents || []).some(
      (r) => r.id === "acp:opencode" && r.kind === "acp" && r.agent === "opencode" && r.health?.ok === true,
    ) &&
    (agents.fallbacks || []).length === 0,
  "Agent pool exposes only acp:opencode (healthy ACP Agent, no fallback chain)",
);
check(
  (agents.definitions || []).some(
    (d) => d.role === "planner" && d.runtime === "acp:opencode" && d.agent === "opencode" && d.shared_context === true,
  ) &&
    (agents.definitions || []).some(
      (d) => d.role === "worker" && d.runtime === "acp:opencode" && d.agent === "opencode" && d.shared_context === true,
    ),
  "first-class Agent definitions include planner + worker sharing context",
);

console.log("== opencode E2E 0b. real planner interaction modes: reply / confirm / group non-trigger ==");
const modeRootIdsBefore = new Set((await getJson(`${ORCH}/api/roots`)).roots.map((r) => r.id));

// reply: small talk answered directly by the real planner (no card, no root)
const replyBefore = (await messagesOf("c_agent")).length;
await postJson(`${IM}/api/conversations/c_agent/messages`, { sender_id: "u_me", content: "你好" });
const replyMsg = await waitFor(
  "real opencode planner reply",
  async () => {
    const nw = (await messagesOf("c_agent")).slice(replyBefore);
    return nw.find((m) => m.sender_kind === "agent" && !m.card && !m.content.includes("[交付]")) || null;
  },
  60_000,
);
check(replyMsg && replyMsg.content.trim().length > 0, "reply mode: real opencode planner answers greeting directly without a card");
check((await getJson(`${ORCH}/api/roots`)).roots.every((r) => modeRootIdsBefore.has(r.id)), "reply mode created no root");

// confirm: vague request -> Confirm card, no root
const confirmBefore = (await messagesOf("c_agent")).length;
await postJson(`${IM}/api/conversations/c_agent/messages`, { sender_id: "u_me", content: "帮我处理一下" });
const confirmCard = await waitFor(
  "real opencode planner confirm card",
  async () => {
    const nw = (await messagesOf("c_agent")).slice(confirmBefore);
    const msg = nw.find((m) => m.card?.type === "confirm");
    return msg ? msg.card : null;
  },
  60_000,
);
check(
  Boolean(confirmCard?.question) && (confirmCard?.hints?.length ?? 0) >= 2,
  "confirm mode: real opencode planner returns Confirm card with question + hints",
);
check((await getJson(`${ORCH}/api/roots`)).roots.every((r) => modeRootIdsBefore.has(r.id)), "confirm mode created no root");

// group plain message (no @mention) does not trigger the agent
const groupBefore = (await messagesOf("c_group")).length;
await postJson(`${IM}/api/conversations/c_group/messages`, { sender_id: "u_me", content: "大家上午好" });
await sleep(1800);
const groupNew = (await messagesOf("c_group")).slice(groupBefore);
check(
  groupNew.some((m) => m.sender_id === "u_me") && !groupNew.some((m) => m.sender_kind === "agent"),
  "group plain message without @mention does not trigger the agent",
);
check((await getJson(`${ORCH}/api/roots`)).roots.every((r) => modeRootIdsBefore.has(r.id)), "group plain message created no root");

const runsBefore = (await getJson(`${GATEWAY}/api/runs`)).runs.length;
const acpRunsBefore = (await getJson(`${BRIDGE}/api/acp/runs`)).runs.length;
const rootIdsBefore = new Set((await getJson(`${ORCH}/api/roots`)).roots.map((r) => r.id));
const msgCountBefore = (await messagesOf("c_agent")).length;

// ---------------------------------------------------------------------------
// Real end-to-end task
// ---------------------------------------------------------------------------

console.log("== opencode E2E 1. send task to real opencode planner + worker ==");
const started = Date.now();
await postJson(`${IM}/api/conversations/c_agent/messages`, {
  sender_id: "u_me",
  content: "帮我用 Node 写一个脚本 hello.js，运行时打印 hello from opencode，并写一个 README.md 说明用法。",
});

const rootSummary = await waitFor("new root created by opencode planner", async () => {
  const roots = (await getJson(`${ORCH}/api/roots`)).roots;
  return roots.find((r) => !rootIdsBefore.has(r.id)) || null;
}, 120_000);
check(true, `opencode planner created root ${rootSummary.id} in ${((Date.now() - started) / 1000).toFixed(1)}s`);

const root = await waitFor("opencode workers finish the DAG", async () => {
  const r = await getJson(`${ORCH}/api/roots/${rootSummary.id}`);
  if (r.state === "failed") {
    throw new Error(`root failed: ${JSON.stringify(r.nodes.map((n) => ({ key: n.key, error: n.last_error, checks: n.result?.checks })))}`);
  }
  return r.state === "closed" ? r : null;
}, 300_000);
console.log(`  ... root closed in ${((Date.now() - started) / 1000).toFixed(1)}s`);

check(root.plan_source === "acp:opencode", `plan_source came from ACP agent (${root.plan_source})`);
check(
  typeof root.plan_rationale === "string" && root.plan_rationale.trim().length > 0,
  "planner agent rationale recorded on root",
);
check(
  Array.isArray(root.plan_assumptions) && root.plan_assumptions.length > 0,
  "planner agent assumptions recorded on root",
);
check(root.nodes.length >= 1 && root.nodes.length <= 8, `planner agent produced dynamic DAG with ${root.nodes.length} node(s)`);
check(
  root.nodes.every((n) => n.status === "done"),
  "all DAG nodes finished as done",
);
check(
  root.nodes.every((n) => typeof n.instruction === "string" && n.instruction.length > 20),
  "planner agent wrote concrete instruction for every node",
);
check(
  root.nodes.every((n) => n.result?.output?.executor === "acp-worker:opencode"),
  `every node executed by ACP opencode worker (${[...new Set(root.nodes.map((n) => n.result?.output?.executor))].join(", ")})`,
);
check(
  root.nodes.every((n) => !(n.result?.trace ?? []).some((t) => t.tool === "agent.fallback")),
  "no node fell back to another Agent (no failed agent.fallback trace step)",
);
check(
  Array.isArray(root.shared_context) &&
    root.shared_context.some((e) => e.kind === "request") &&
    root.shared_context.some((e) => e.kind === "plan") &&
    root.shared_context.some((e) => e.kind === "node_result"),
  "root carries shared context board entries (request + plan + node_result)",
);
const contextBoard = await getJson(`${ORCH}/api/contexts/c_agent`);
check(
  (contextBoard.entries || []).some((e) => e.kind === "request") &&
    (contextBoard.entries || []).some((e) => e.kind === "plan") &&
    (contextBoard.entries || []).some((e) => e.kind === "node_result") &&
    (contextBoard.entries || []).some((e) => e.author === "planner:opencode"),
  "conversation shared context API exposes planner + worker + human entries",
);
const workerBoard = path.resolve("projects/acp-gateway/artifacts/workspaces", root.id, "AGENT_CONTEXT.md");
check(existsSync(workerBoard), "gateway materialized AGENT_CONTEXT.md in the per-root workspace");
check(
  readFileSync(workerBoard, "utf8").includes("Shared context") &&
    readFileSync(workerBoard, "utf8").includes("plan:"),
  "AGENT_CONTEXT.md contains the shared context board injected into workers",
);
const allTools = root.nodes.flatMap((n) => n.result?.trace ?? []);
check(allTools.length > 0 && allTools.some((t) => t.ok), `ACP bridge captured ${allTools.length} real opencode tool calls`);
check(
  root.nodes.every((n) => Array.isArray(n.result?.trace) && n.result.trace.length > 0),
  "every node's work card trace exposes worker tool steps",
);
const allChecks = root.nodes.flatMap((n) => n.result?.checks ?? []);
check(allChecks.length > 0 && allChecks.every((c) => c.passed), `all ${allChecks.length} worker-reported checks passed`);

console.log("== opencode E2E 2. artifacts are real files produced by opencode ==");
const artifacts = root.bundle?.artifacts ?? [];
const names = artifacts.map((a) => a.name);
const helloArt = artifacts.find((a) => /^hello\.js$/i.test(a.name));
const readmeArt = artifacts.find((a) => /^readme\.md$/i.test(a.name));
check(Boolean(helloArt), `delivery bundle contains hello.js (artifacts: ${names.join(", ")})`);
check(Boolean(readmeArt), "delivery bundle contains README.md");
const helloContent = helloArt ? await download(helloArt) : "";
check(
  helloContent.includes("hello from opencode") && /console\.log|process\.stdout\.write|print\(/.test(helloContent),
  "downloaded hello.js is executable JS printing `hello from opencode`",
);
const readmeContent = readmeArt ? await download(readmeArt) : "";
check(
  /hello\.js/i.test(readmeContent) && /hello from opencode/i.test(readmeContent),
  "downloaded README.md documents hello.js usage and output",
);
check(
  artifacts.length >= 2 && artifacts.every((a) => /\.(js|mjs|md|txt|json|html|css)$/i.test(a.name)),
  `only deliverable text artifacts uploaded, no runtime/db files (${names.join(", ")})`,
);

const wsDir = path.resolve("projects/acp-gateway/artifacts/workspaces", root.id);
check(
  existsSync(path.join(wsDir, "hello.js")) && existsSync(path.join(wsDir, "README.md")),
  `per-root agent workspace on disk contains the files (${wsDir})`,
);
check(
  readFileSync(path.join(wsDir, "hello.js"), "utf8").includes("hello from opencode") &&
    readFileSync(path.join(wsDir, "hello.js"), "utf8") === helloContent,
  "workspace hello.js matches the delivered artifact",
);
check(
  readFileSync(path.join(wsDir, "README.md"), "utf8") === readmeContent,
  "workspace README.md matches the delivered artifact",
);

console.log("== opencode E2E 2b. workitem component (工单 + blocks DAG) ==");
const msgsAfter = (await messagesOf("c_agent")).slice(msgCountBefore);
const workCard = msgsAfter.find((m) => m.card?.type === "work" && m.card.root_id === root.id);
const delivery = msgsAfter.find((m) => m.card?.type === "delivery" && m.card.root_id === root.id);
const ticketGraph = await getJson(`${IM}/api/roots/${root.id}/tickets`);
const tickets = ticketGraph.items || [];
const ticketRoot = ticketGraph.root || {};
const ticketByNodeKey = new Map(tickets.map((t) => [t.node_key, t]));
check(
  ticketRoot.kind === "root" && /^WO-\d{4}$/.test(ticketRoot.code || ""),
  `workitem root ticket exists (${ticketRoot.code})`,
);
check(
  ticketRoot.root_state === "closed" && ticketRoot.acceptance_state === "accepted",
  "root ticket closed and accepted",
);
check(
  tickets.length === root.nodes.length,
  `one task ticket per DAG node (${tickets.length} ticket(s) for ${root.nodes.length} node(s))`,
);
check(
  tickets.every((t) => t.kind === "task" && /^WO-\d{4}$/.test(t.code || "") && t.status === "done"),
  "all task tickets have WO codes and are done",
);
const parentEdges = (ticketGraph.relations || []).filter((r) => r.kind === "parent");
const blockEdges = (ticketGraph.relations || []).filter((r) => r.kind === "blocks");
const expectedBlockEdges = root.nodes.reduce((sum, n) => sum + (n.deps || []).length, 0);
check(
  parentEdges.length === root.nodes.length && blockEdges.length === expectedBlockEdges,
  `relations reflect DAG: ${parentEdges.length} parent + ${blockEdges.length} blocks edge(s)`,
);
const edgesOk = root.nodes.every((node) => {
  const ticket = ticketByNodeKey.get(node.key);
  if (!ticket) return false;
  return (node.deps || []).every((dep) => {
    const depTicket = ticketByNodeKey.get(dep);
    return (
      depTicket &&
      (ticket.blocks || []).includes(depTicket.id) &&
      blockEdges.some((e) => e.from_id === depTicket.id && e.to_id === ticket.id)
    );
  });
});
check(edgesOk, "blocks relations and ticket.blocks mirror every DAG dependency");
const ticketArtifactsOk = root.nodes.every((n) => {
  const ticket = ticketByNodeKey.get(n.key);
  if (!ticket || !ticket.result_summary) return false;
  const expected = (n.result?.artifacts ?? []).map((a) => a.name).sort();
  const actual = (ticket.artifacts ?? []).map((a) => a.name).sort();
  return JSON.stringify(expected) === JSON.stringify(actual);
});
check(ticketArtifactsOk, "task tickets store result summaries and artifact metadata");
check(
  (ticketGraph.ready_ids || []).length === 0,
  "ready set is empty after all task tickets are done",
);
check(
  workCard?.card?.ticket_code === ticketRoot.code &&
    root.nodes.every((n) => {
      const cardNode = (workCard?.card?.nodes ?? []).find((c) => c.key === n.key);
      const ticket = ticketByNodeKey.get(n.key);
      return cardNode?.ticket_code === ticket?.code && cardNode?.ticket_id === ticket?.id;
    }),
  "IM work card carries root + per-node ticket codes/ids",
);

console.log("== opencode E2E 3. gateway / bridge / orchestrator records ==");
const runsAfter = (await getJson(`${GATEWAY}/api/runs`)).runs;
const newRuns = runsAfter.slice(0, Math.max(0, runsAfter.length - runsBefore));
const plannerRuns = newRuns.filter((r) => r.kind === "planner" && r.request_ref !== root.id);
const workerRuns = newRuns.filter((r) => r.kind === "worker" && r.request_ref === root.id);
check(
  newRuns.length > 0 && newRuns.every((r) => r.status === "done" && r.agent === "opencode"),
  `gateway recorded ${newRuns.length} successful opencode run(s)`,
);
check(
  plannerRuns.some((r) => r.status === "done" && r.agent === "opencode" && r.attempts >= 1 && r.duration_ms > 0),
  "gateway recorded a successful planner agent run",
);
check(
  workerRuns.length >= root.nodes.length && workerRuns.every((r) => r.status === "done"),
  `gateway recorded ${workerRuns.length} successful worker agent run(s) for ${root.nodes.length} node(s)`,
);

const acpRunsAfter = (await getJson(`${BRIDGE}/api/acp/runs`)).runs;
const newAcpRuns = acpRunsAfter.slice(0, Math.max(0, acpRunsAfter.length - acpRunsBefore));
check(
  newAcpRuns.length >= 1 + root.nodes.length &&
    newAcpRuns.every((r) => r.status === "done" && r.agent === "opencode"),
  `acp-bridge completed ${newAcpRuns.length} ACP run(s)`,
);
check(
  newAcpRuns.every((r) => typeof r.acp_session_id === "string" && r.acp_session_id.startsWith("ses_")),
  "every ACP run established a real opencode ACP session (ses_...)",
);
const workerAcpRuns = newAcpRuns.filter((r) => r.role === "worker");
check(
  workerAcpRuns.some((r) => r.tool_calls > 0),
  "opencode worker executed real tools reported over ACP session/update",
);
check(
  newAcpRuns.some((r) => r.agent === "opencode" && r.output_chars > 0),
  "opencode returned non-empty output over ACP",
);

check(workCard?.card?.plan_source === "acp:opencode", "IM work card carries plan_source=acp:opencode");
check(
  (workCard?.card?.nodes ?? []).every((n) => n.tool_steps > 0 && n.trace?.length > 0),
  "IM work card exposes ACP worker tool steps",
);
check(delivery?.card?.acceptance?.state === "accepted", "IM delivery card accepted and closed");
check(
  (delivery?.card?.artifacts ?? []).some((a) => /^hello\.js$/i.test(a.name)),
  "IM delivery card lists hello.js",
);

const eventsText = readFileSync("projects/agent-orchestrator/artifacts/data/events.jsonl", "utf8");
const planLine = eventsText
  .split(/\r?\n/)
  .filter((line) => line.includes('"decision":"plan"') && line.includes('"source":"acp:opencode"'))
  .pop();
check(Boolean(planLine), "orchestrator event log records plan.decided with source=acp:opencode");
check(
  !eventsText.split(/\r?\n/).some((line) => line.includes('"agent.fallback"') && line.includes(root.id)),
  "no Agent fallback occurred for this root",
);
check(existsSync("projects/acp-gateway/artifacts/data/gateway-runs.jsonl"), "gateway run log persisted");
check(existsSync("projects/acp-bridge/artifacts/data/runs.jsonl"), "bridge run log persisted");
check(readFileSync("projects/acp-gateway/artifacts/data/gateway-runs.jsonl", "utf8").includes(root.id), "gateway run log references the root");

await sleep(50);
console.log("");
if (failed > 0) {
  console.error(`opencode E2E FAILED: ${failed} failure(s), ${passed} passed`);
  process.exit(1);
}
console.log(`opencode E2E PASSED: ${passed} checks (root ${root.id}, ${root.nodes.length} node(s), ${artifacts.length} artifact(s))`);
