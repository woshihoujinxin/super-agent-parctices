// Browser-level responsive layout check for the Super Agent IM web client.
// Covers the Mattermost-style desktop shell + drawer behavior on tablet/mobile
// and the Feishu-H5-style segmented views inside the runtime overlay.
//
//   pwsh scripts/start-all.ps1 -Fresh -Deterministic -StepDelayMs 60 -DataRoot .run/test-data/ui
//   node scripts/ui-layout-check.mjs
//
// Screenshots are written to docs/assets/ as ui-11..ui-16.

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
  if (cond) console.log(`  PASS  ${message}`);
  else {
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
const consoleErrors = [];
function watch(page, tag) {
  page.on("console", (msg) => {
    if (msg.type() === "error" && !msg.text().includes("favicon")) consoleErrors.push(`${tag}: ${msg.text()}`);
  });
  page.on("pageerror", (err) => consoleErrors.push(`${tag}: pageerror ${err.message}`));
}

try {
  console.log("== Layout 1. desktop 1440: three-pane shell, workbench toggle, runtime tabs ==");
  const desktop = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1 });
  const page = await desktop.newPage();
  watch(page, "desktop");
  await page.goto(BASE, { waitUntil: "domcontentloaded" });
  await page.waitForSelector("#messages .agent-text");
  check((await page.locator(".conv-section").count()) === 2, "sidebar groups conversations into 群聊 / 私信 sections");
  check(await page.locator(".inspector").isVisible(), "desktop shows the RHS workbench by default");
  const cols = (await page.locator("#app").evaluate((el) => getComputedStyle(el).gridTemplateColumns)).split(" ").filter(Boolean);
  check(cols.length === 3, `desktop grid has three columns (${cols.join(" / ")})`);
  check(!(await page.locator("#btn-sidebar-toggle").isVisible()), "mobile sidebar button is hidden on desktop");

  // Produce one task with a DAG so every pane has real content.
  await page.locator('#quick-prompts [data-action="quick"]').first().click();
  await page.waitForFunction(() => document.querySelectorAll("#messages .card-msg .card-icon.delivery").length > 0, null, { timeout: 45_000 });
  await page.waitForSelector("#inspector-body .dag-node", { timeout: 15_000 });
  await page.waitForSelector("#inspector-body .node-detail .trace-step", { timeout: 10_000 }).catch(() => {});
  await page.locator("#inspector-body .dag-node.status-done").last().click();
  await page.waitForSelector("#inspector-body .node-detail");
  await page.waitForTimeout(400);
  await shot(page, "ui-11-desktop-workbench.png");

  await page.locator("#btn-workbench").click();
  await page.waitForSelector(".inspector", { state: "hidden", timeout: 3000 });
  check(!(await page.locator(".inspector").isVisible()), "workbench header button collapses the RHS panel on desktop");
  const colsCollapsed = (await page.locator("#app").evaluate((el) => getComputedStyle(el).gridTemplateColumns)).split(" ").filter(Boolean);
  check(colsCollapsed.length === 2, `collapsed desktop grid has two columns (${colsCollapsed.join(" / ")})`);
  await page.locator("#btn-workbench").click();
  await page.waitForSelector(".inspector", { state: "visible", timeout: 3000 });
  check(await page.locator(".inspector").isVisible(), "workbench header button restores the RHS panel");

  await page.locator("#btn-runtime").click();
  await page.waitForSelector("#runtime-overlay:not(.hidden)");
  check((await page.locator("#runtime-overlay .rt-tab").count()) === 3, "runtime overlay exposes three segmented tabs");
  await page.locator('#runtime-overlay [data-action="rt-view"][data-view="agents"]').click();
  await page.waitForSelector("#runtime-overlay .rt-agent-filter", { timeout: 5000 });
  check((await page.locator("#runtime-overlay .rt-tab.active").innerText()).includes("Agent 视角"), "Agent 视角 tab switches to agent aggregation view");
  await page.locator('#runtime-overlay [data-action="rt-view"][data-view="replay"]').click();
  await page.waitForSelector("#replay-root-select", { timeout: 10_000 });
  await page.waitForSelector(".replay-stage .dag-node", { timeout: 10_000 });
  check((await page.locator(".replay-stage .dag-node").count()) >= 1, "运行回放 tab renders replay DAG");
  await page.waitForTimeout(300);
  await shot(page, "ui-16-runtime-replay.png");
  await page.locator("#rt-close").click();
  await page.waitForSelector("#runtime-overlay", { state: "hidden" });

  console.log("== Layout 2. tablet 1100: inspector becomes a right drawer ==");
  const tablet = await browser.newContext({ viewport: { width: 1100, height: 800 }, deviceScaleFactor: 1 });
  const tpage = await tablet.newPage();
  watch(tpage, "tablet");
  await tpage.goto(BASE, { waitUntil: "domcontentloaded" });
  await tpage.waitForSelector("#messages .agent-text");
  await tpage.waitForSelector("#messages .card-msg", { state: "attached", timeout: 10_000 });
  check(!(await tpage.locator(".inspector").isVisible()), "tablet starts with the workbench drawer closed");
  check(await tpage.locator("#btn-workbench").isVisible(), "tablet header keeps the workbench toggle");
  await tpage.locator("#btn-workbench").click();
  await tpage.waitForSelector(".inspector", { state: "visible", timeout: 3000 });
  check(await tpage.locator(".inspector").isVisible(), "tablet workbench opens as a drawer");
  check(await tpage.locator("#shell-backdrop").evaluate((el) => el.classList.contains("is-visible")), "tablet drawer shows the backdrop");
  await tpage.waitForTimeout(350);
  await shot(tpage, "ui-12-tablet-workbench.png");
  await tpage.locator("#shell-backdrop").click({ position: { x: 30, y: 200 } });
  await tpage.waitForSelector(".inspector", { state: "hidden", timeout: 3000 });
  check(!(await tpage.locator(".inspector").isVisible()), "clicking the backdrop closes the tablet workbench drawer");

  console.log("== Layout 3. mobile 390: sidebar + workbench drawers, runtime sheet ==");
  const mobile = await browser.newContext({
    viewport: { width: 390, height: 844 },
    deviceScaleFactor: 2,
    isMobile: true,
    hasTouch: true,
  });
  const mpage = await mobile.newPage();
  watch(mpage, "mobile");
  await mpage.goto(BASE, { waitUntil: "domcontentloaded" });
  await mpage.waitForSelector("#messages .agent-text");
  await mpage.waitForSelector("#messages .card-msg", { state: "attached", timeout: 10_000 });
  check((await mpage.evaluate(() => document.documentElement.scrollWidth)) <= 390, "mobile has no horizontal page overflow");
  check(!(await mpage.locator(".sidebar").isVisible()), "mobile starts with the conversation drawer closed");
  check(await mpage.locator("#btn-sidebar-toggle").isVisible(), "mobile header shows the menu button");
  await mpage.waitForTimeout(350);
  await shot(mpage, "ui-13-mobile-chat.png");

  await mpage.locator("#btn-sidebar-toggle").click();
  await mpage.waitForSelector(".sidebar", { state: "visible", timeout: 3000 });
  await mpage.waitForTimeout(350);
  check(await mpage.locator(".sidebar").isVisible(), "menu button opens the mobile conversation drawer");
  await mpage.locator('#conv-list [data-conv="c_group"]').click();
  await mpage.waitForFunction(() => document.getElementById("chat-title")?.textContent === "研发协作群", null, { timeout: 5000 });
  await mpage.waitForTimeout(350);
  check(!(await mpage.evaluate(() => document.body.classList.contains("sidebar-open"))), "selecting a conversation closes the mobile drawer");

  await mpage.locator("#btn-sidebar-toggle").click();
  await mpage.waitForSelector(".sidebar", { state: "visible" });
  await mpage.locator('#conv-list [data-conv="c_agent"]').click();
  await mpage.waitForFunction(() => document.getElementById("chat-title")?.textContent === "超级助手", null, { timeout: 5000 });
  await mpage.waitForTimeout(300);

  await mpage.locator("#btn-workbench").click();
  await mpage.waitForSelector(".inspector", { state: "visible", timeout: 3000 });
  await mpage.waitForSelector("#inspector-body .dag-node", { timeout: 10_000 });
  check(await mpage.locator("#inspector-body .dag-node").first().isVisible(), "mobile workbench drawer shows the interactive DAG");
  await mpage.waitForTimeout(350);
  await shot(mpage, "ui-14-mobile-workbench.png");
  await mpage.locator("#btn-inspector-close").click();
  await mpage.waitForSelector(".inspector", { state: "hidden", timeout: 3000 });
  check(!(await mpage.locator(".inspector").isVisible()), "mobile workbench close button hides the drawer");

  await mpage.locator("#btn-runtime").click();
  await mpage.waitForSelector("#runtime-overlay:not(.hidden)");
  await mpage.waitForSelector("#runtime-overlay .rt-tab", { timeout: 5000 });
  const panelBox = await mpage.locator("#runtime-overlay .rt-panel").boundingBox();
  check(
    Math.round(panelBox.width) === 390 && Math.round(panelBox.height) === 844,
    `mobile runtime overlay is a full-screen sheet (${Math.round(panelBox.width)}×${Math.round(panelBox.height)})`,
  );
  await mpage.waitForTimeout(350);
  await shot(mpage, "ui-15-mobile-runtime.png");
  await mpage.locator("#rt-close").click();
  await mpage.waitForSelector("#runtime-overlay", { state: "hidden" });

  console.log("== Layout 4. no console errors ==");
  check(consoleErrors.length === 0, `no browser console errors (${consoleErrors.length})`);
  if (consoleErrors.length) console.error(consoleErrors.join("\n"));
} catch (err) {
  failures += 1;
  console.error("[ui-layout-check] FAILED:", err.message);
} finally {
  await browser.close();
}

console.log("");
if (failures > 0) {
  console.error(`UI layout check failed with ${failures} failure(s).`);
  process.exit(1);
}
console.log(`UI layout check passed. Screenshots saved (${shots.length} files).`);
