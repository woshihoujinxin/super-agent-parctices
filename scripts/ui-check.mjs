// Browser-level UI smoke test for the Super Agent IM web client.
// Requires Playwright (global install is fine) and a running deterministic stack.
//
//   pwsh scripts/start-all.ps1 -Fresh -StepDelayMs 300 -Deterministic -DataRoot .run/test-data/ui
//   node scripts/ui-check.mjs
//
// Uses the system Chrome (channel: "chrome"), captures screenshots into
// docs/assets/ and exercises: reply/plan via UI, DAG card, delivery card,
// artifact links, human reject -> rework -> accept, and group creation +
// @mention trigger.

import { createRequire } from "node:module";
import { execSync } from "node:child_process";
import { mkdirSync } from "node:fs";
import path from "node:path";

const require = createRequire(import.meta.url);
const globalRoot = execSync("npm root -g", { encoding: "utf8" }).trim();
const { chromium } = require(path.join(globalRoot, "playwright"));

const BASE = process.env.IM_URL || "http://127.0.0.1:8081";
const OUT = path.resolve("docs/assets");
mkdirSync(OUT, { recursive: true });

const shots = [];
let failures = 0;

function check(cond, message) {
  if (cond) {
    console.log(`  PASS  ${message}`);
  } else {
    failures += 1;
    console.error(`  FAIL  ${message}`);
  }
}

async function shot(page, name) {
  const file = path.join(OUT, name);
  await page.screenshot({ path: file, fullPage: false });
  shots.push(file);
}

const browser = await chromium.launch({ channel: "chrome", headless: true });
const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1 });
const page = await context.newPage();
const consoleErrors = [];
page.on("console", (msg) => {
  if (msg.type() === "error") consoleErrors.push(msg.text());
});
page.on("pageerror", (err) => consoleErrors.push(`pageerror: ${err.message}`));

try {
  console.log("== UI 1. home loads with seeded conversations ==");
  await page.goto(BASE, { waitUntil: "domcontentloaded" });
  await page.waitForSelector(".conv-item");
  const convCount = await page.locator(".conv-item").count();
  check(convCount >= 3, `sidebar shows seeded conversations (${convCount})`);
  await page.waitForFunction(() => document.getElementById("chat-title")?.textContent === "超级助手");
  check(true, "default conversation is direct chat with 超级助手");
  await page.waitForSelector("#messages .agent-text");
  check((await page.locator("#messages .agent-text").count()) >= 1, "agent welcome message rendered");
  await shot(page, "ui-01-home.png");

  console.log("== UI 2. send research request -> DAG card -> delivery card ==");
  const input = page.locator("#composer-input");
  const deliveriesBefore = await page.locator("#messages .card-msg:has(.card-icon.delivery)").count();
  await input.fill("帮我调研 Rust Web 框架并输出对比报告");
  await input.press("Enter");
  await page.waitForFunction(
    (n) => document.querySelectorAll("#messages .card-msg:has(.card-icon.delivery)").length > n,
    deliveriesBefore,
    { timeout: 45_000 },
  );
  const deliveryCard = page.locator("#messages .card-msg:has(.card-icon.delivery)").last();
  await deliveryCard.locator(".artifact-item").first().waitFor({ timeout: 10_000 });
  const deliveryText = await deliveryCard.innerText();
  check(deliveryText.includes("delivery-report.md"), "delivery card lists delivery-report.md");
  check(deliveryText.includes("delivery-manifest.json"), "delivery card lists delivery-manifest.json");
  check(deliveryText.includes("已交付"), "auto-accepted delivery shows 已交付");
  const artifactHref = await deliveryCard.locator(".artifact-item").first().getAttribute("href");
  check(Boolean(artifactHref && artifactHref.startsWith("http")), "artifact link points to artifact-service");
  await page.waitForSelector("#inspector-body .dag-node", { timeout: 10_000 });
  check((await page.locator("#inspector-body .dag-node").count()) >= 4, "workbench shows interactive DAG graph nodes");
  check((await page.locator("#inspector-body .dag-edge").count()) >= 3, "workbench DAG graph shows dependency edges");
  check((await page.locator("#inspector-body .artifact-item").count()) >= 2, "workbench shows delivery artifacts");
  check((await page.locator("#messages .card-msg:has(.node-dot.done)").count()) >= 1, "work card reflects completed DAG nodes");
  check((await page.locator("#messages .trace-step").count()) >= 2, "work card shows worker tool trace chips");
  const workKicker = await page.locator('#messages .card-kicker:has-text("Work DAG")').last().innerText();
  check(workKicker.toLowerCase().includes("planner"), `work card shows planner provenance (${workKicker})`);
  const planNote = await page.locator("#inspector-body .insp-plan-note").innerText();
  check(planNote.includes("mock ACP planner"), `workbench shows planner rationale (${planNote.slice(0, 60)})`);
  await page.locator("#inspector-body .dag-node.status-done").last().click();
  await page.waitForSelector("#inspector-body .node-detail", { timeout: 5000 });
  const nodeDetailText = await page.locator("#inspector-body .node-detail").innerText();
  check(nodeDetailText.includes("执行 Agent") && nodeDetailText.includes("节点指令"), "clicking a DAG node shows agent + instruction detail");
  check(nodeDetailText.includes("耗时") || nodeDetailText.includes("已运行"), "node detail shows lifecycle timing");
  check((await page.locator("#inspector-body .node-detail .trace-step").count()) >= 2, "selected node detail shows tool trace chips");
  check((await page.locator("#inspector-body .insp-plan-assumptions, #inspector-body .insp-timing").count()) >= 1, "workbench shows task timing/progress");
  await page.waitForSelector("#insp-tickets-body .ticket-item", { timeout: 10_000 });
  const ticketCount = await page.locator("#insp-tickets-body .ticket-item").count();
  check(ticketCount >= 5, `workbench renders 工单 component: root + 4 task tickets (${ticketCount})`);
  const ticketText = await page.locator("#insp-tickets-section").innerText();
  check(
    ticketText.includes("工单组件") && ticketText.includes("blocks 依赖边") && /WO-\d{4}/.test(ticketText),
    "工单 section shows ticket codes and blocks DAG edges",
  );
  check((await page.locator("#messages .ticket-tag").count()) >= 4, "work card nodes show ticket codes");
  await shot(page, "ui-02-delivery.png");

  console.log("== UI 2b. runtime overlay: agents, live runs, DAG graph ==");
  await page.locator("#btn-runtime").click();
  await page.waitForSelector("#runtime-overlay:not(.hidden)");
  await page.waitForSelector("#runtime-overlay .rt-task", { timeout: 10_000 });
  await page.waitForSelector("#runtime-overlay .rt-agent-card", { timeout: 10_000 });
  const rtText = await page.locator("#rt-body").innerText();
  check(rtText.includes("Agent 池与角色定义") && rtText.includes("执行 Agent"), "runtime overlay shows agent pool/roles and execution");
  check(rtText.includes("拆分粒度") || rtText.includes("Persona"), "runtime overlay exposes planner persona/splitting principles");
  check((await page.locator("#runtime-overlay .rt-live-card").count()) >= 1, "runtime overlay shows live/recent planner/worker runs");
  check((await page.locator("#runtime-overlay .rt-task .dag-node").count()) >= 4, "runtime overlay renders task DAG graph");
  check((await page.locator("#runtime-overlay .rt-task-timing").count()) >= 1, "runtime overlay shows task elapsed timing");
  const rtNode = page.locator("#runtime-overlay .rt-task .dag-node").first();
  await rtNode.click();
  await page.waitForSelector("#runtime-overlay .node-detail", { timeout: 5000 });
  check((await page.locator("#runtime-overlay .node-detail").count()) >= 1, "runtime overlay DAG node click opens node detail");
  await shot(page, "ui-07-runtime.png");
  await page.locator("#rt-close").click();
  await page.waitForSelector("#runtime-overlay", { state: "hidden", timeout: 5000 });

  console.log("== UI 3. human acceptance: reject -> rework -> accept ==");
  const verifyBefore = await page.locator("#messages .card-msg:has(.card-icon.verify)").count();
  await page.locator('#quick-prompts [data-action="quick"]', { hasText: "人工验收" }).click();
  await page.waitForFunction(
    (n) => document.querySelectorAll("#messages .card-msg:has(.card-icon.verify)").length > n,
    verifyBefore,
    { timeout: 45_000 },
  );
  const verifyCard = page.locator("#messages .card-msg:has(.card-icon.verify)").last();
  await verifyCard.locator('[data-action="reject"]').waitFor();
  check((await verifyCard.innerText()).includes("待验收"), "human acceptance delivery is 待验收");
  await shot(page, "ui-03-pending-verify.png");

  page.once("dialog", (dialog) => dialog.accept("请补充风险说明与下一步行动，并标注修订版本"));
  await verifyCard.locator('[data-action="reject"]').click();
  const revisedCard = page.locator("#messages .card-msg", { hasText: "已按驳回意见修订" }).last();
  await revisedCard.locator('[data-action="accept"]').waitFor({ timeout: 45_000 });
  const revisedText = await revisedCard.innerText();
  check(revisedText.includes("人工验收"), "reworked delivery still pending human acceptance");
  check(/sha256\s+[0-9a-f]{12}/.test(revisedText), "reworked delivery shows fresh artifact digest");
  await shot(page, "ui-04-reworked.png");

  await revisedCard.locator('[data-action="accept"]').click();
  await page.waitForFunction(() => {
    const cards = [...document.querySelectorAll("#messages .card-msg")];
    const card = cards.reverse().find((el) => el.textContent.includes("已按驳回意见修订"));
    return card && card.textContent.includes("已交付") && !card.querySelector('[data-action="accept"]');
  }, { timeout: 15_000 });
  check(true, "accept closes the delivery and hides accept/reject buttons");
  await shot(page, "ui-05-accepted.png");

  console.log("== UI 4. create group + @mention triggers agent ==");
  await page.locator("#btn-new-group").click();
  await page.waitForSelector("#modal-backdrop:not(.hidden)");
  await page.locator("#modal-name").fill("UI 验收小组");
  await page.locator('#modal-members input[value="u_lin"]').check();
  await page.locator('#modal-members input[value="u_agent"]').check();
  await page.locator("#modal-submit").click();
  await page.waitForFunction(() => document.getElementById("chat-title")?.textContent === "UI 验收小组", null, { timeout: 10_000 });
  check(true, "group conversation created and selected");
  await input.fill("大家好，准备开始联调");
  await input.press("Enter");
  await page.waitForFunction(() =>
    [...document.querySelectorAll("#messages .msg-row")].some((el) => el.textContent.includes("大家好，准备开始联调")),
  );
  await page.waitForTimeout(1200);
  check((await page.locator("#messages .msg-row").count()) === 1, "plain group message sent by me");
  check((await page.locator("#messages .card-msg").count()) === 0, "plain group message does not trigger agent");

  await page.locator('#quick-prompts [data-action="quick"]').first().click();
  await page.waitForSelector("#messages .card-msg:has(.card-icon.delivery)", { timeout: 60_000 });
  const groupDelivery = page.locator("#messages .card-msg:has(.card-icon.delivery)").last();
  await groupDelivery.locator(".artifact-item").first().waitFor({ timeout: 10_000 });
  check((await groupDelivery.innerText()).includes("delivery-report.md"), "group @mention produces a delivery bundle");
  await shot(page, "ui-06-group.png");

  console.log("== UI 5. side panel / confirm card ==");
  const inspectorText = await page.locator("#inspector-body").innerText();
  check(inspectorText.includes("交付物") && inspectorText.includes("自检结果"), "workbench renders delivery + checks for group task");

  await page.locator('.conv-item[data-conv="c_agent"]').click();
  await page.waitForFunction(() => document.getElementById("chat-title")?.textContent === "超级助手", null, { timeout: 10_000 });
  const confirmsBefore = await page.locator("#messages .card-msg:has(.hint-chip)").count();
  await input.fill("帮我处理一下");
  await input.press("Enter");
  await page.waitForFunction(
    (n) => document.querySelectorAll("#messages .card-msg:has(.hint-chip)").length > n,
    confirmsBefore,
    { timeout: 30_000 },
  );
  const confirmCard = page.locator("#messages .card-msg:has(.hint-chip)").last();
  const confirmText = await confirmCard.innerText();
  check(confirmText.includes("需要补充信息") && confirmText.includes("待确认"), "confirm card rendered with pending state");
  const hintCount = await confirmCard.locator(".hint-chip").count();
  check(hintCount >= 2, `confirm card shows ${hintCount} clickable hint chips`);
  await confirmCard.locator(".hint-chip").first().click();
  check((await input.inputValue()).trim().length > 5, "clicking a hint chip fills the composer");
  await input.fill("");

  console.log("== UI 6. no console errors ==");
  const relevantErrors = consoleErrors.filter((e) => !e.includes("favicon"));
  check(relevantErrors.length === 0, `no browser console errors (${relevantErrors.length})`);
  if (relevantErrors.length) console.error(relevantErrors.join("\n"));
} catch (err) {
  failures += 1;
  console.error("[ui-check] FAILED:", err.message);
  try {
    await shot(page, "ui-failure.png");
  } catch {
    // ignore screenshot failures
  }
} finally {
  await browser.close();
}

console.log("");
if (failures > 0) {
  console.error(`UI check failed with ${failures} failure(s). Screenshots: ${shots.join(", ")}`);
  process.exit(1);
}
console.log(`UI check passed. Screenshots saved to docs/assets/ (${shots.length} files)`);
