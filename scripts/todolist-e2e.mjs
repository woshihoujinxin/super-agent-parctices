// Acceptance E2E: in a GROUP CHAT, ask the agent to build, test and deploy a
// real TodoList full-stack app (SQLite database + REST API + web frontend),
// then verify the deployed service from HTTP down to the database.
//
//   IM group chat c_group -> @超级助手 -> orchestrator -> acp-gateway ->
//   acp-bridge -> opencode planner (DAG) -> workitem-service (tickets +
//   blocks relations) -> opencode workers in shared workspace -> deploy.json
//   -> gateway deployment supervisor -> HTTP service on 127.0.0.1:18420.
//
// Run via `pwsh scripts/verify-todolist.ps1` (handles startup/teardown).

import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import path from "node:path";

const IM = process.env.IM_URL || "http://127.0.0.1:8081";
const ORCH = process.env.ORCHESTRATOR_URL || "http://127.0.0.1:8082";
const GATEWAY = process.env.ACP_GATEWAY_URL || "http://127.0.0.1:8085";
const BRIDGE = process.env.ACP_BRIDGE_URL || "http://127.0.0.1:8086";
const WORKITEM = process.env.WORKITEM_URL || "http://127.0.0.1:8087";
const CONV = "c_group";
const EXPECTED_PORT = 18420;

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

async function getJson(url, timeoutMs = 15_000) {
  const res = await fetch(url, { signal: AbortSignal.timeout(timeoutMs) });
  if (!res.ok) throw new Error(`GET ${url} -> HTTP ${res.status}`);
  return res.json();
}

async function request(method, url, body, timeoutMs = 30_000) {
  const res = await fetch(url, {
    method,
    headers: body !== undefined ? { "content-type": "application/json" } : undefined,
    body: body !== undefined ? JSON.stringify(body) : undefined,
    signal: AbortSignal.timeout(timeoutMs),
  });
  const text = await res.text();
  let json = null;
  try {
    json = text ? JSON.parse(text) : null;
  } catch {
    json = null;
  }
  return { status: res.status, ok: res.ok, text, json, headers: res.headers };
}

async function messagesOf(convId) {
  return (await getJson(`${IM}/api/conversations/${convId}/messages`)).messages;
}

async function waitFor(desc, probe, timeoutMs) {
  const deadline = Date.now() + timeoutMs;
  let lastError = null;
  while (Date.now() < deadline) {
    try {
      const result = await probe();
      if (result) return result;
    } catch (err) {
      lastError = err;
    }
    await new Promise((r) => setTimeout(r, 1000));
  }
  throw new Error(`TIMEOUT waiting for: ${desc}${lastError ? ` (${lastError.message})` : ""}`);
}

function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

async function download(artifact) {
  const res = await fetch(artifact.url, { signal: AbortSignal.timeout(20_000) });
  if (!res.ok) throw new Error(`download ${artifact.name} -> HTTP ${res.status}`);
  return res.text();
}

function walkFiles(dir, predicate, acc = [], depth = 0) {
  if (depth > 6 || acc.length > 80) return acc;
  let entries = [];
  try {
    entries = readdirSync(dir, { withFileTypes: true });
  } catch {
    return acc;
  }
  for (const entry of entries) {
    if (["node_modules", ".git", "target", "artifacts"].includes(entry.name)) continue;
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      walkFiles(full, predicate, acc, depth + 1);
    } else if (entry.isFile() && predicate(full)) {
      acc.push(full);
    }
  }
  return acc;
}

function extractList(payload) {
  if (Array.isArray(payload)) return payload;
  for (const key of ["todos", "items", "data", "result", "rows"]) {
    if (Array.isArray(payload?.[key])) return payload[key];
  }
  return null;
}

function extractTodo(payload) {
  if (!payload || typeof payload !== "object") return null;
  if (payload.id !== undefined || payload.title !== undefined) return payload;
  for (const key of ["todo", "item", "data", "result", "record"]) {
    const inner = payload[key];
    if (inner && typeof inner === "object" && (inner.id !== undefined || inner.title !== undefined)) return inner;
  }
  return null;
}

async function scanSqliteForTitle(dbPath, title) {
  const { DatabaseSync } = await import("node:sqlite");
  const db = new DatabaseSync(dbPath);
  try {
    const tables = db
      .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")
      .all();
    const tableNames = tables.map((t) => t.name);
    let foundTitle = false;
    let foundDone = false;
    let rowsSeen = 0;
    for (const table of tableNames) {
      let rows = [];
      try {
        rows = db.prepare(`SELECT * FROM "${String(table).replaceAll('"', '""')}"`).all();
      } catch {
        continue;
      }
      for (const row of rows) {
        rowsSeen += 1;
        const values = Object.values(row);
        if (values.some((v) => typeof v === "string" && v === title)) {
          foundTitle = true;
          if (values.some((v) => v === 1 || v === true || v === "1" || v === "true")) foundDone = true;
        }
      }
    }
    return { tableNames, rowsSeen, foundTitle, foundDone };
  } finally {
    db.close();
  }
}

function sqliteFilesIn(root) {
  return walkFiles(
    root,
    (file) =>
      /\.(db|sqlite|sqlite3)$/i.test(file) &&
      !/node_modules|[\\/]\.git[\\/]/i.test(file) &&
      statSync(file).size > 0,
  );
}

// ---------------------------------------------------------------------------
// Preconditions
// ---------------------------------------------------------------------------

console.log("== TodoList E2E 0. preconditions ==");
const [bridgeAgents, gatewayHealth, gatewayAgents, workitemHealth, orchestratorHealth, agentPool] = await Promise.all([
  getJson(`${BRIDGE}/api/agents`),
  getJson(`${GATEWAY}/health`),
  getJson(`${GATEWAY}/api/agents`),
  getJson(`${WORKITEM}/health`),
  getJson(`${ORCH}/health`),
  getJson(`${ORCH}/api/agents`),
]);
const opencode = (bridgeAgents.agents || []).find((a) => a.id === "opencode");
check(Boolean(opencode?.available), `opencode ACP adapter available (${opencode?.command})`);
check(gatewayHealth.status === "ok" && gatewayHealth.bridge_ok === true, "acp-gateway healthy + bridge reachable");
check(
  gatewayAgents.role_bindings?.planner?.agent === "opencode" &&
    gatewayAgents.role_bindings?.worker?.agent === "opencode",
  "planner and worker roles bound to opencode",
);
check(workitemHealth.status === "ok" && workitemHealth.service === "workitem-service", "workitem-service (工单组件) healthy");
check(orchestratorHealth.status === "ok", "orchestrator healthy");
check(
  agentPool.spi === "agent/v1" && agentPool.default_agent === "acp:opencode" &&
    (agentPool.agents || []).some((r) => r.id === "acp:opencode" && r.kind === "acp" && r.agent === "opencode" && r.health?.ok === true) &&
    (agentPool.fallbacks || []).length === 0,
  "Agent pool selects acp:opencode via agent/v1 SPI (no fallback)",
);
check(
  (agentPool.definitions || []).some((d) => d.role === "planner" && d.runtime === "acp:opencode" && d.shared_context === true) &&
    (agentPool.definitions || []).some((d) => d.role === "worker" && d.runtime === "acp:opencode" && d.shared_context === true),
  "planner + worker are first-class Agent definitions sharing context",
);

const rootIdsBefore = new Set((await getJson(`${ORCH}/api/roots`)).roots.map((r) => r.id));
const msgCountBefore = (await messagesOf(CONV)).length;
const gatewayRunsBefore = (await getJson(`${GATEWAY}/api/runs`)).runs.length;
const acpRunsBefore = (await getJson(`${BRIDGE}/api/acp/runs`)).runs.length;

// ---------------------------------------------------------------------------
// Group chat request
// ---------------------------------------------------------------------------

console.log("== TodoList E2E 1. 群聊提需求：@超级助手 开发并部署 TodoList ==");
const requestText = [
  "@超级助手 请在群里把这个软件项目真正做出来并交付：开发一个 TodoList 全栈 Web 应用。",
  "必须满足：",
  "1) 使用 SQLite 数据库持久化待办事项（字段：id、title、done、created_at），数据库文件放在项目工作区的 data/ 目录；",
  "2) 提供 REST API：GET /api/health、GET /api/todos、POST /api/todos（body: {title}）、PATCH /api/todos/:id（body: {done}）、DELETE /api/todos/:id；",
  "3) 提供可用的 Web 前端页面（新增、查看、标记完成、删除）；",
  "4) 编写并运行自动化测试，覆盖数据库持久化与 API CRUD；",
  `5) 在项目根目录写 deploy.json（name、start 数组如 ["node","server.js"]、port ${EXPECTED_PORT}、health_url "http://127.0.0.1:${EXPECTED_PORT}/api/health"），由平台自动部署；部署后服务必须在 http://127.0.0.1:${EXPECTED_PORT} 可访问；`,
  "6) 写 README.md 说明启动、测试与部署方式。",
  "完成标准：测试通过、服务已部署可访问、全部交付物齐全。",
].join("\n");

const sentAt = Date.now();
const sent = await request("POST", `${IM}/api/conversations/${CONV}/messages`, {
  sender_id: "u_me",
  content: requestText,
});
check(sent.ok, `message sent in group chat ${CONV} via @超级助手 mention`);
check(sent.json?.conversation_id === CONV && sent.json?.sender_id === "u_me", "group message stored with sender u_me");

const rootSummary = await waitFor(
  "opencode planner creates root ticket for TodoList request in group chat",
  async () => {
    const roots = (await getJson(`${ORCH}/api/roots`)).roots;
    return roots.find((r) => !rootIdsBefore.has(r.id)) || null;
  },
  300_000,
);
console.log(`  ... root created ${rootSummary.id} in ${Math.round((Date.now() - sentAt) / 1000)}s: ${rootSummary.title}`);
const root = await waitFor(
  "opencode workers finish TodoList development + deployment",
  async () => {
    const r = await getJson(`${ORCH}/api/roots/${rootSummary.id}`);
    if (r.state === "failed") {
      const detail = JSON.stringify(
        r.nodes.map((n) => ({ key: n.key, status: n.status, error: n.last_error, checks: n.result?.checks })),
        null,
        1,
      );
      throw new Error(`root failed:\n${detail}`);
    }
    return r.state === "closed" ? r : null;
  },
  // Real opencode workers do real full-stack work (design, code, tests, verify,
  // docs); a 6-node TodoList DAG can take 10-15+ minutes on slow models.
  1_800_000,
);
const totalSec = Math.round((Date.now() - sentAt) / 1000);
console.log(`  ... TodoList root closed in ${totalSec}s (${root.nodes.length} nodes)`);

check(root.conversation_id === CONV && root.conversation_kind === "group", "root belongs to the group conversation");
check(root.requester_id === "u_me", "root attributed to the human requester");
check(root.plan_source === "acp:opencode", `planner is real opencode agent (${root.plan_source})`);
check(
  typeof root.plan_rationale === "string" && root.plan_rationale.trim().length > 0,
  "planner agent rationale recorded for TodoList DAG",
);
check(root.nodes.length >= 3, `planner produced a multi-step DAG (${root.nodes.length} nodes: ${root.nodes.map((n) => n.key).join(", ")})`);
const depEdges = root.nodes.reduce((sum, n) => sum + (n.deps || []).length, 0);
check(depEdges > 0, `planner produced a dependency graph with edges (${depEdges} edge(s), max_parallel ${root.max_parallel})`);
check(root.nodes.every((n) => n.status === "done"), "all TodoList DAG nodes done");
check(
  root.nodes.every((n) => n.result?.output?.executor === "acp-worker:opencode"),
  "every node executed by real opencode ACP worker (no local fallback)",
);
check(
  root.nodes.every((n) => !(n.result?.trace ?? []).some((t) => t.tool === "agent.fallback")),
  "no Agent fallback occurred",
);
check(
  Array.isArray(root.shared_context) &&
    root.shared_context.some((e) => e.kind === "request") &&
    root.shared_context.some((e) => e.kind === "plan") &&
    root.shared_context.some((e) => e.kind === "node_result"),
  "root shared_context snapshot carries request + plan + worker results",
);
const groupCtx = await getJson(`${ORCH}/api/contexts/${CONV}`);
check(
  (groupCtx.entries || []).some((e) => e.author.startsWith("planner:opencode")) &&
    (groupCtx.entries || []).some((e) => e.author.startsWith("worker:")),
  "group conversation context board records planner + worker entries",
);
const workspace = path.resolve("projects/acp-gateway/artifacts/workspaces", root.id);
const sharedBoardPath = path.join(workspace, "AGENT_CONTEXT.md");
check(existsSync(sharedBoardPath), "gateway materialized AGENT_CONTEXT.md in the TodoList workspace");
check(
  readFileSync(sharedBoardPath, "utf8").includes("Shared context") &&
    readFileSync(sharedBoardPath, "utf8").includes("plan:"),
  "AGENT_CONTEXT.md carries the shared context board",
);
const allTools = root.nodes.flatMap((n) => n.result?.trace ?? []);
check(allTools.length > 0, `ACP bridge captured ${allTools.length} real opencode tool calls`);
check(
  root.nodes.every((n) => (n.result?.trace ?? []).length > 0),
  "every node exposes worker tool trace",
);

// ---------------------------------------------------------------------------
// Work items / DAG
// ---------------------------------------------------------------------------

console.log("== TodoList E2E 2. 工单组件 + DAG ==");
const graph = await getJson(`${IM}/api/roots/${root.id}/tickets`);
const tickets = graph.items || [];
const blockEdges = (graph.relations || []).filter((r) => r.kind === "blocks");
const parentEdges = (graph.relations || []).filter((r) => r.kind === "parent");
const expectedBlocks = root.nodes.reduce((sum, n) => sum + (n.deps || []).length, 0);
check(graph.root?.kind === "root" && /^WO-\d{4}$/.test(graph.root?.code || ""), `root ticket ${graph.root?.code} exists`);
check(graph.root?.root_state === "closed" && graph.root?.acceptance_state === "accepted", "root ticket closed + accepted");
check(tickets.length === root.nodes.length && tickets.every((t) => t.status === "done"), `one task ticket per node (${tickets.length}) all done`);
check(
  parentEdges.length === root.nodes.length && blockEdges.length === expectedBlocks,
  `DAG derived from work items: ${parentEdges.length} parent + ${blockEdges.length} blocks edge(s)`,
);
const ticketByNodeKey = new Map(tickets.map((t) => [t.node_key, t]));
check(
  root.nodes.every((n) => {
    const ticket = ticketByNodeKey.get(n.key);
    return ticket && ticket.result_summary && Array.isArray(ticket.blocks);
  }),
  "task tickets carry result summaries and blocks predecessors",
);
check((graph.ready_ids || []).length === 0, "ready set empty after all task tickets done");
const workCardMsg = (await messagesOf(CONV)).find((m) => m.card?.type === "work" && m.card?.root_id === root.id);
const deliveryMsg = (await messagesOf(CONV)).find((m) => m.card?.type === "delivery" && m.card?.root_id === root.id);
check(workCardMsg?.card?.plan_source === "acp:opencode" && workCardMsg?.card?.ticket_code === graph.root?.code, "group work card carries planner + root ticket code");
check(
  root.nodes.every((n) => {
    const cardNode = (workCardMsg?.card?.nodes ?? []).find((c) => c.key === n.key);
    return cardNode?.ticket_code === ticketByNodeKey.get(n.key)?.code && cardNode?.trace?.length > 0;
  }),
  "group work card shows per-node ticket codes and tool trace",
);

// ---------------------------------------------------------------------------
// Artifacts
// ---------------------------------------------------------------------------

console.log("== TodoList E2E 3. 交付物（源码 / 前端 / 测试 / deploy.json / README） ==");
const artifacts = root.bundle?.artifacts ?? [];
const names = artifacts.map((a) => a.name);
const lowerNames = names.map((n) => n.toLowerCase());
console.log(`  artifacts: ${names.join(", ")}`);
const findArt = (re) => artifacts.find((a) => re.test(a.name));
check(Boolean(findArt(/^deploy\.json$/i)), "deploy.json in delivery artifacts");
check(Boolean(findArt(/^readme\.md$/i)), "README.md in delivery artifacts");
const htmlArt = findArt(/\.html?$/i);
check(Boolean(htmlArt), `frontend HTML artifact present (${htmlArt?.name})`);
const testArt = artifacts.find(
  (a) => /(test|spec)/i.test(a.name) && /\.(m?js|ts|py)$/i.test(a.name),
);
check(Boolean(testArt), `automated test artifact present (${testArt?.name})`);
const codeArtifacts = artifacts.filter(
  (a) => /\.(m?js|ts|py)$/i.test(a.name) && a !== testArt && !/(test|spec)/i.test(a.name),
);
check(codeArtifacts.length >= 1, `implementation source artifacts present (${codeArtifacts.map((a) => a.name).join(", ")})`);
const deployJsonText = await download(findArt(/^deploy\.json$/i));
const deployManifest = JSON.parse(deployJsonText);
check(
  Array.isArray(deployManifest.start) || typeof deployManifest.start === "string",
  "deploy.json manifest contains start command",
);
check(deployManifest.port === EXPECTED_PORT || deployManifest.health_url?.includes(String(EXPECTED_PORT)), `deploy.json targets port ${EXPECTED_PORT}`);
const readmeText = await download(findArt(/^readme\.md$/i));
check(
  /todo|待办/i.test(readmeText) && /deploy|部署|启动/.test(readmeText),
  "README documents TodoList usage/deploy",
);

check(existsSync(workspace), `worker workspace exists (${workspace})`);
check(existsSync(path.join(workspace, "deploy.json")), "deploy.json exists in worker workspace");

// ---------------------------------------------------------------------------
// Deployment via gateway supervisor
// ---------------------------------------------------------------------------

console.log("== TodoList E2E 4. 部署：平台按 deploy.json 启动服务并健康检查 ==");
const deployments = (await getJson(`${GATEWAY}/api/deployments`)).deployments ?? [];
const deployment = deployments.find((d) => d.root_id === root.id);
check(Boolean(deployment), "gateway recorded a deployment for the root");
check(deployment?.status === "healthy", `deployment status healthy (${deployment?.detail})`);
check(deployment?.port === EXPECTED_PORT, `deployed on port ${EXPECTED_PORT}`);
check(Boolean(deployment?.pid > 0), `deployment process running (pid ${deployment?.pid})`);
const deployNodes = root.nodes.filter((n) => n.result?.output?.deployment);
check(deployNodes.length >= 1, "a worker node output carries deployment info");
const deployNode = deployNodes[0];
check(
  (deployNode?.result?.checks ?? []).some((c) => c.name === "部署健康检查通过" && c.passed === true),
  "deployment health check passed and recorded as worker check",
);
check(
  (deployNode?.result?.trace ?? []).some((t) => t.tool === "deploy" && t.ok === true),
  "deploy step appears in worker tool trace",
);
check(existsSync(deployment?.log_path || ""), "deployment log file exists");
const healthUrl = deployment?.health_url || `http://127.0.0.1:${EXPECTED_PORT}/api/health`;
const healthResp = await request("GET", healthUrl);
check(healthResp.status >= 200 && healthResp.status < 300, `GET ${healthUrl} -> HTTP ${healthResp.status}`);

// ---------------------------------------------------------------------------
// Web frontend + REST CRUD + SQLite persistence
// ---------------------------------------------------------------------------

console.log("== TodoList E2E 5. 从 Web 到数据库的闭环验证 ==");
const base = `http://127.0.0.1:${EXPECTED_PORT}`;
const page = await request("GET", `${base}/`);
check(page.status === 200, `GET / -> HTTP ${page.status}`);
check(/<!doctype|<html/i.test(page.text), "web page returns HTML");
check(/todo|待办/i.test(page.text) || /<script/i.test(page.text), "web page mentions todo / loads frontend script");

const initial = await request("GET", `${base}/api/todos`);
const initialList = extractList(initial.json);
check(initial.status === 200 && Array.isArray(initialList), `GET /api/todos returns JSON list (HTTP ${initial.status})`);

const uniqueTitle = `E2E 集成测试待办 ${Date.now()}`;
const created = await request("POST", `${base}/api/todos`, { title: uniqueTitle, done: false });
check(created.status === 200 || created.status === 201, `POST /api/todos -> HTTP ${created.status}`);
let createdTodo = extractTodo(created.json);
if (!createdTodo?.id) {
  await sleep(300);
  const list = extractList((await request("GET", `${base}/api/todos`)).json) || [];
  createdTodo = list.find((t) => t.title === uniqueTitle);
}
check(Boolean(createdTodo?.id), "created todo has an id (from POST response or list)");
const todoId = createdTodo?.id;

const afterCreate = extractList((await request("GET", `${base}/api/todos`)).json) || [];
check(afterCreate.some((t) => String(t.id) === String(todoId) && t.title === uniqueTitle), "created todo appears in GET /api/todos");

// Database persistence check: find SQLite file(s) in workspace and scan rows.
const dbFiles = [
  ...(deployManifest.env?.DATABASE_PATH
    ? [path.resolve(workspace, String(deployManifest.env.DATABASE_PATH))]
    : []),
  ...sqliteFilesIn(workspace),
].filter((f, i, arr) => existsSync(f) && arr.indexOf(f) === i);
check(dbFiles.length >= 1, `SQLite database file exists in workspace (${dbFiles.map((f) => path.relative(workspace, f)).join(", ") || "none"})`);
let dbCheck = { tableNames: [], rowsSeen: 0, foundTitle: false, foundDone: false };
let dbError = null;
for (const file of dbFiles) {
  try {
    dbCheck = await scanSqliteForTitle(file, uniqueTitle);
    if (dbCheck.foundTitle) break;
  } catch (err) {
    dbError = err;
  }
}
if (dbError) console.error(`  db scan error: ${dbError.message}`);
check(dbCheck.tableNames.length >= 1, `SQLite has tables (${dbCheck.tableNames.join(", ")})`);
check(dbCheck.foundTitle, "the todo created via Web API is persisted in SQLite database rows");

const patched = await request("PATCH", `${base}/api/todos/${encodeURIComponent(todoId)}`, { done: true });
check(patched.status === 200, `PATCH /api/todos/${todoId} -> HTTP ${patched.status}`);
await sleep(250);
const afterPatchList = extractList((await request("GET", `${base}/api/todos`)).json) || [];
const patchedTodo = afterPatchList.find((t) => String(t.id) === String(todoId));
check(
  Boolean(patchedTodo) && (patchedTodo.done === true || patchedTodo.done === 1 || patchedTodo.completed === true),
  "todo marked done through API",
);
let dbDone = false;
for (const file of dbFiles) {
  try {
    const scan = await scanSqliteForTitle(file, uniqueTitle);
    if (scan.foundTitle && scan.foundDone) {
      dbDone = true;
      break;
    }
  } catch {
    // ignore
  }
}
check(dbDone, "SQLite row reflects done=true after PATCH");

const deleted = await request("DELETE", `${base}/api/todos/${encodeURIComponent(todoId)}`);
check(deleted.status === 200 || deleted.status === 202 || deleted.status === 204, `DELETE /api/todos/${todoId} -> HTTP ${deleted.status}`);
await sleep(250);
const afterDeleteList = extractList((await request("GET", `${base}/api/todos`)).json) || [];
check(!afterDeleteList.some((t) => String(t.id) === String(todoId)), "deleted todo no longer returned by API");
let dbDeleted = true;
for (const file of dbFiles) {
  try {
    const scan = await scanSqliteForTitle(file, uniqueTitle);
    if (scan.foundTitle) dbDeleted = false;
  } catch {
    // ignore
  }
}
check(dbDeleted, "deleted todo removed from SQLite rows");

// ---------------------------------------------------------------------------
// IM cards + logs
// ---------------------------------------------------------------------------

console.log("== TodoList E2E 6. 群聊交付 + 审计记录 ==");
check(deliveryMsg?.card?.acceptance?.state === "accepted", "group delivery card accepted");
const deliveryNames = (deliveryMsg?.card?.artifacts ?? []).map((a) => a.name);
check(deliveryNames.some((n) => /\.html?$/i.test(n)) && deliveryNames.some((n) => /\.(m?js|ts|py)$/i.test(n)), "group delivery card lists frontend + source artifacts");
check(deliveryNames.some((n) => /^deploy\.json$/i.test(n)), "group delivery card lists deploy.json");
check(
  deliveryMsg?.card?.deployment?.status === "healthy" &&
    String(deliveryMsg?.card?.deployment?.url || "").includes(String(EXPECTED_PORT)),
  `group delivery card carries clickable deployed app URL (${deliveryMsg?.card?.deployment?.url})`,
);

const gatewayRuns = (await getJson(`${GATEWAY}/api/runs`)).runs;
const newGatewayRuns = gatewayRuns.slice(0, Math.max(0, gatewayRuns.length - gatewayRunsBefore));
check(
  newGatewayRuns.length >= root.nodes.length + 1 && newGatewayRuns.every((r) => r.status === "done" && r.agent === "opencode"),
  `gateway recorded ${newGatewayRuns.length} successful opencode runs`,
);
const acpRuns = (await getJson(`${BRIDGE}/api/acp/runs`)).runs;
const newAcpRuns = acpRuns.slice(0, Math.max(0, acpRuns.length - acpRunsBefore));
check(
  newAcpRuns.length >= root.nodes.length + 1 && newAcpRuns.every((r) => r.status === "done" && String(r.acp_session_id || "").startsWith("ses_")),
  `acp-bridge completed ${newAcpRuns.length} real opencode ACP sessions`,
);
const eventsText = readFileSync("projects/agent-orchestrator/artifacts/data/events.jsonl", "utf8");
check(
  eventsText.split(/\r?\n/).some((line) => line.includes('"decision":"plan"') && line.includes('"source":"acp:opencode"')),
  "orchestrator event log records ACP plan.decided",
);
check(
  !eventsText.split(/\r?\n/).some((line) => line.includes('"agent.fallback"') && line.includes(root.id)),
  "no Agent fallback occurred for TodoList run",
);
const wiEvents = readFileSync("projects/workitem-service/artifacts/data/events.jsonl", "utf8");
check(
  wiEvents.includes(root.id) && wiEvents.includes("relation.created") && wiEvents.includes("execution.updated"),
  "workitem-service audit log contains ticket + relation + execution events",
);

console.log("");
console.log(
  `  deployment: ${deployment?.name} ${deployment?.url} (health ${deployment?.health_url}, pid ${deployment?.pid})`,
);
console.log(`  database:   ${dbFiles.map((f) => path.relative(workspace, f)).join(", ")}`);
console.log(`  root:       ${root.id} · ${root.nodes.length} nodes · ${artifacts.length} artifacts · ${totalSec}s`);
console.log(`  group chat: http://127.0.0.1:8081  (会话「研发协作群」)`);
console.log(`  open app:   ${deployment?.url || `http://127.0.0.1:${EXPECTED_PORT}`}`);
console.log("");
if (failed > 0) {
  console.error(`TodoList E2E FAILED: ${failed} failure(s), ${passed} passed`);
  process.exit(1);
}
console.log(`TodoList E2E PASSED: ${passed} checks`);
