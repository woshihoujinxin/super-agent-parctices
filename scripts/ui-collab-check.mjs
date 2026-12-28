// Browser-level collaboration check: add people, register Agents, group member
// management, @ mention autocomplete (humans + Agents) and multi-Agent routing.
//
//   pwsh scripts/start-all.ps1 -Fresh -Deterministic -StepDelayMs 60 -DataRoot .run/test-data/ui
//   node scripts/ui-collab-check.mjs
//
// Requires a fresh stack (seed conversations c_agent / c_group). Screenshots:
// docs/assets/ui-17-members-modal.png, ui-18-mention-popup.png, ui-19-multi-agent.png.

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
async function getJson(pathname) {
  const res = await fetch(`${BASE}${pathname}`);
  if (!res.ok) throw new Error(`GET ${pathname} -> HTTP ${res.status}`);
  return res.json();
}
async function getMessages(convId) {
  return (await getJson(`/api/conversations/${encodeURIComponent(convId)}/messages`)).messages || [];
}
async function waitFor(fn, { timeout = 20_000, interval = 250, label = "condition" } = {}) {
  const start = Date.now();
  let lastErr = null;
  while (Date.now() - start < timeout) {
    try {
      const value = await fn();
      if (value) return value;
    } catch (err) {
      lastErr = err;
    }
    await new Promise((resolve) => setTimeout(resolve, interval));
  }
  throw new Error(`timeout waiting for ${label}${lastErr ? `: ${lastErr.message}` : ""}`);
}

const DOC_PERSONA = "你是一名严谨的技术文档工程师。先给结论，再列要点；输出使用 Markdown。";

const browser = await chromium.launch({ channel: "chrome", headless: true });
const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1 });
const page = await context.newPage();
const consoleErrors = [];
page.on("console", (msg) => {
  if (msg.type() === "error" && !msg.text().includes("favicon")) consoleErrors.push(msg.text());
});
page.on("pageerror", (err) => consoleErrors.push(`pageerror: ${err.message}`));

try {
  console.log("== Collab 1. open page and create a new human + Agent from sidebar ==");
  await page.goto(BASE, { waitUntil: "domcontentloaded" });
  await page.waitForSelector("#messages .agent-text");
  await page.waitForSelector("#btn-new-member");
  await page.locator("#btn-new-member").click();
  await page.waitForSelector("#members-backdrop:not(.hidden)");
  check((await page.locator("#members-group-sections").isHidden()), "global add-member modal hides group sections");
  check((await page.locator("#members-title").innerText()).includes("添加 Agent / 同事"), "global modal title mentions Agent / 同事");

  await page.locator("#new-human-name").fill("赵敏");
  await page.locator("#new-human-title").fill("运营");
  await page.locator("#btn-create-human").click();
  await page.waitForFunction(() => document.querySelector("#new-human-name")?.value === "");
  const human = await waitFor(async () => {
    const { users } = await getJson("/api/users");
    return users.find((u) => u.name === "赵敏");
  }, { label: "created human 赵敏" });
  check(human.kind === "human" && human.title === "运营", "POST /api/users creates human 赵敏 (运营)");

  await page.locator("#new-agent-name").fill("文档助手");
  await page.locator("#new-agent-title").fill("文档与规范整理");
  const bindingOptions = await page.locator("#new-agent-binding option").evaluateAll((opts) => opts.map((o) => o.value));
  check(bindingOptions.length >= 1, `binding select populated from /api/runtime (${bindingOptions.join(", ") || "default only"})`);
  if (bindingOptions.includes("mock")) await page.selectOption("#new-agent-binding", "mock");
  await page.locator("#btn-create-agent").click();
  await page.waitForFunction(() => document.querySelector("#new-agent-name")?.value === "");
  const agent = await waitFor(async () => {
    const { users } = await getJson("/api/users");
    return users.find((u) => u.name === "文档助手");
  }, { label: "created agent 文档助手" });
  check(agent.kind === "agent" && agent.title === "文档与规范整理", "POST /api/agents creates independent Agent 文档助手");
  if (bindingOptions.includes("mock")) check(agent.acp_agent === "mock", "custom Agent stores ACP binding acp_agent=mock");

  console.log("== Collab 1b. bulk import colleagues from CSV + set Agent persona ==");
  await page.locator(".import-box summary").click();
  await page.locator("#import-people").fill("name,title\n孙悦,数据分析师\n周航,运维工程师\n林晓,重复用户");
  await page.locator("#btn-import-people").click();
  await waitFor(async () => (await page.locator("#import-result").innerText()).includes("成功导入 2 位同事"), {
    label: "CSV import result",
  });
  const importText = await page.locator("#import-result").innerText();
  check(importText.includes("跳过 1 行") && importText.includes("林晓"), "CSV import creates valid rows and reports duplicates");
  const afterImport = (await getJson("/api/users")).users;
  check(
    afterImport.some((u) => u.name === "孙悦") && afterImport.some((u) => u.name === "周航"),
    "imported colleagues exist in /api/users",
  );
  check((await page.locator("#members-agents .member-row").count()) >= 2, "global modal lists existing Agents (built-in + custom)");
  await page.waitForSelector("#toast", { state: "hidden", timeout: 5000 }).catch(() => {});
  await page.locator('#members-agents .member-row:has-text("文档助手") [data-agent-edit]').click();
  await page.waitForSelector("#agent-settings-backdrop:not(.hidden)");
  check((await page.locator("#agent-settings-heading").innerText()).includes("文档助手"), "Agent settings modal opens for 文档助手");
  await page.locator("#agent-settings-instructions").fill(DOC_PERSONA);
  await page.waitForTimeout(200);
  await shot(page, "ui-20-agent-settings.png");
  await page.locator("#agent-settings-save").click();
  await page.waitForSelector("#agent-settings-backdrop", { state: "hidden" });
  const agentWithPersona = await waitFor(async () => {
    const { users } = await getJson("/api/users");
    const user = users.find((x) => x.id === agent.id);
    return user && user.instructions === DOC_PERSONA ? user : null;
  }, { label: "agent persona saved" });
  check(agentWithPersona.instructions === DOC_PERSONA, "PATCH /api/agents/{id} persists persona instructions");
  check(
    (await page.locator('#members-agents .member-row:has-text("文档助手")').innerText()).includes("已设人设"),
    "Agent directory reflects 已设人设 after save",
  );
  await page.locator("#members-close").click();
  await page.waitForSelector("#members-backdrop", { state: "hidden" });

  await page.locator("#btn-new-group").click();
  await page.waitForSelector("#modal-backdrop:not(.hidden)");
  const memberOptionsText = await page.locator("#modal-members").innerText();
  check(memberOptionsText.includes("赵敏") && memberOptionsText.includes("文档助手"), "create-chat modal lists the new human and Agent");
  await page.locator("#modal-cancel").click();

  console.log("== Collab 2. group members: add existing human and Agent ==");
  await page.locator('.conv-item[data-conv="c_group"]').click();
  await page.waitForFunction(() => document.getElementById("chat-title")?.textContent === "研发协作群");
  await page.waitForSelector("#btn-members:not(.hidden)");
  await page.locator("#btn-members").click();
  await page.waitForSelector("#members-backdrop:not(.hidden)");
  const initialCount = await page.locator("#members-current .member-row").count();
  check(initialCount === 4, `研发协作群 starts with 4 members (${initialCount})`);
  await page.locator('#members-candidates .member-row:has-text("赵敏") [data-member-add]').click();
  await page.waitForSelector('#members-current .member-row:has-text("赵敏")');
  await page.locator('#members-candidates .member-row:has-text("文档助手") [data-member-add]').click();
  await page.waitForSelector('#members-current .member-row:has-text("文档助手")');
  check((await page.locator("#members-count").innerText()).includes("6 人"), "group now has 6 members after adding 赵敏 + 文档助手");
  check((await page.locator("#chat-subtitle").innerText()).includes("6 人"), "chat header subtitle updates to 6 members");
  check((await page.locator("#header-badge").innerText()).includes("2 Agent"), "chat header badge shows 2 Agents");
  await page.waitForSelector("#toast", { state: "hidden", timeout: 5000 }).catch(() => {});
  await shot(page, "ui-17-members-modal.png");
  await page.locator("#members-close").click();
  await page.waitForSelector("#members-backdrop", { state: "hidden" });

  console.log("== Collab 3. @ autocomplete popup + custom Agent routing ==");
  const input = page.locator("#composer-input");
  await input.click();
  await page.keyboard.type("@");
  await page.waitForSelector("#mention-popup:not(.hidden)");
  const mentionItems = await page.locator("#mention-popup .mention-item").allInnerTexts();
  check(mentionItems.length === 5, `@ popup lists all 5 mentionable members (${mentionItems.length})`);
  check(
    mentionItems.some((t) => t.includes("文档助手") && t.includes("Agent")) &&
      mentionItems.some((t) => t.includes("赵敏")),
    "@ popup includes both Agents and humans",
  );
  await shot(page, "ui-18-mention-popup.png");
  await page.keyboard.type("文档");
  await page.waitForFunction(() => document.querySelectorAll("#mention-popup .mention-item").length === 1);
  check((await page.locator("#mention-popup .mention-item").innerText()).includes("文档助手"), "@ typing filters the member list");
  await page.keyboard.press("Enter");
  check((await input.inputValue()) === "@文档助手 ", "Enter selects the mention and inserts @文档助手");
  check(await page.locator("#mention-popup").isHidden(), "mention popup closes after selection");

  const groupBefore = (await getMessages("c_group")).length;
  await page.keyboard.type("帮我调研 Rust Web 框架并输出对比报告");
  await page.keyboard.press("Enter");
  const customTask = await waitFor(async () => {
    const msgs = (await getMessages("c_group")).slice(groupBefore);
    const userMsg = msgs.find((m) => m.sender_id === "u_me" && m.content.includes("@文档助手"));
    const work = msgs.find((m) => m.sender_id === agent.id && m.card && m.card.type === "work");
    const delivery = msgs.find((m) => m.sender_id === agent.id && m.card && m.card.type === "delivery");
    return userMsg && work && delivery ? { userMsg, work, delivery } : null;
  }, { timeout: 45_000, label: "custom Agent work + delivery cards" });
  check(customTask.userMsg.mentions.includes(agent.id), "message.mentions records the mentioned custom Agent id");
  check(customTask.work.sender_name === "文档助手" && customTask.delivery.sender_name === "文档助手", "work/delivery feedback is owned by 文档助手");
  const runtimeAfterCustom = await getJson("/api/runtime");
  const customRoot = (runtimeAfterCustom.roots || []).find((r) => r.id === customTask.work.card.root_id);
  check(
    Boolean(customRoot && customRoot.agent_instructions === DOC_PERSONA),
    "RootWork stores the IM Agent persona (agent_instructions) for the task",
  );
  await page.waitForSelector('#messages .card-msg:has(.card-kicker:has-text("文档助手")):has(.card-icon.delivery)', { timeout: 15_000 });
  check((await page.locator('#messages .card-msg:has(.card-kicker:has-text("文档助手"))').count()) >= 2, "chat renders work + delivery cards from 文档助手");
  await page.waitForSelector('#messages .msg-row.mine .mention');
  const highlighted = await page.locator("#messages .msg-row.mine .mention").last().innerText();
  check(highlighted.includes("@文档助手"), "mention is highlighted in the sent message");

  console.log("== Collab 4. @human mentions do not trigger Agents ==");
  const cardsBeforeHuman = await page.locator("#messages .card-msg").count();
  await input.click();
  await page.keyboard.type("@赵");
  await page.waitForFunction(() => document.querySelectorAll("#mention-popup .mention-item").length === 1);
  check((await page.locator("#mention-popup .mention-item").innerText()).includes("赵敏"), "@赵 filters to human 赵敏");
  await page.keyboard.press("Enter");
  check((await input.inputValue()) === "@赵敏 ", "human mention inserted as @赵敏");
  await page.keyboard.type("看一下这个排期");
  await page.keyboard.press("Enter");
  const zhaoMsg = await waitFor(async () => {
    const msgs = await getMessages("c_group");
    return [...msgs].reverse().find((m) => m.sender_id === "u_me" && m.content.includes("@赵敏"));
  }, { label: "human mention message persisted" });
  check(zhaoMsg.mentions.includes(human.id), "human mention is recorded in message.mentions");
  await page.waitForFunction((text) => [...document.querySelectorAll("#messages .msg-row.mine .mention")].some((el) => el.textContent === text), "@赵敏");
  check(true, "human mention is highlighted in the bubble");
  await page.waitForTimeout(900);
  check(
    (await page.locator("#messages .card-msg").count()) === cardsBeforeHuman,
    "human-only @mention does not trigger any Agent card",
  );

  console.log("== Collab 5. one message mentioning two Agents triggers both ==");
  const multiBefore = (await getMessages("c_group")).length;
  await input.fill("@超级助手 @文档助手 帮我调研 Rust Web 框架并输出对比报告");
  await page.keyboard.press("Enter");
  const multi = await waitFor(async () => {
    const msgs = (await getMessages("c_group")).slice(multiBefore);
    const workBy = (name) => msgs.find((m) => m.sender_name === name && m.card && m.card.type === "work");
    const a = workBy("超级助手");
    const b = workBy("文档助手");
    return a && b ? { a, b } : null;
  }, { timeout: 45_000, label: "two Agent work cards" });
  check(
    multi.a.sender_id !== multi.b.sender_id && multi.a.card.root_id !== multi.b.card.root_id,
    "multi-Agent @mention creates one task per mentioned Agent with distinct owners/roots",
  );
  await page.waitForTimeout(1500);
  await shot(page, "ui-19-multi-agent.png");

  console.log("== Collab 6. remove a member from the group ==");
  await page.locator("#btn-members").click();
  await page.waitForSelector("#members-backdrop:not(.hidden)");
  await page.locator('#members-current .member-row:has-text("赵敏") [data-member-remove]').click();
  await page.waitForFunction(() => !document.querySelector("#members-current")?.textContent.includes("赵敏"));
  check((await page.locator("#members-count").innerText()).includes("5 人"), "removing 赵敏 updates group member count to 5");
  await page.locator("#members-close").click();
  await page.waitForSelector("#members-backdrop", { state: "hidden" });

  console.log("== Collab 7. direct chat with a custom Agent triggers without @ ==");
  await page.locator("#btn-new-direct").click();
  await page.waitForSelector("#modal-backdrop:not(.hidden)");
  await page.locator(`#modal-members input[value="${agent.id}"]`).check();
  await page.locator("#modal-submit").click();
  await page.waitForFunction(() => document.getElementById("chat-title")?.textContent === "文档助手", null, { timeout: 10_000 });
  check((await page.locator("#header-badge").innerText()).includes("单聊 · Agent"), "direct chat with custom Agent shows 单聊 · Agent");
  await page.waitForSelector("#btn-agent-settings:not(.hidden)");
  check(await page.locator("#btn-agent-settings").isVisible(), "direct Agent chat header exposes Agent 设置 button");
  await page.locator("#btn-agent-settings").click();
  await page.waitForSelector("#agent-settings-backdrop:not(.hidden)");
  check(
    (await page.locator("#agent-settings-instructions").inputValue()) === DOC_PERSONA,
    "direct-chat Agent settings loads the saved persona",
  );
  await page.locator("#agent-settings-cancel").click();
  await page.waitForSelector("#agent-settings-backdrop", { state: "hidden" });
  const boot = await getJson("/api/bootstrap");
  const dm = boot.conversations.find((c) => c.kind === "direct" && c.member_ids.includes(agent.id));
  const dmBefore = (await getMessages(dm.id)).length;
  await input.fill("帮我调研 Rust Web 框架并输出对比报告");
  await page.keyboard.press("Enter");
  const directTask = await waitFor(async () => {
    const msgs = (await getMessages(dm.id)).slice(dmBefore);
    return msgs.find((m) => m.sender_id === agent.id && m.card && m.card.type === "work") || null;
  }, { timeout: 45_000, label: "direct custom Agent work card" });
  check(directTask.sender_name === "文档助手", "direct chat without @ routes to custom Agent 文档助手");
  await page.waitForSelector('#messages .card-msg:has(.card-kicker:has-text("文档助手"))', { timeout: 10_000 });
  check(true, "direct chat renders cards owned by 文档助手");

  console.log("== Collab 8. mobile 390px: Agent settings, members modal, @ popup ==");
  const mobileContext = await browser.newContext({
    viewport: { width: 390, height: 844 },
    deviceScaleFactor: 2,
    isMobile: true,
    hasTouch: true,
  });
  const mpage = await mobileContext.newPage();
  mpage.on("console", (msg) => {
    if (msg.type() === "error" && !msg.text().includes("favicon")) consoleErrors.push(`mobile: ${msg.text()}`);
  });
  mpage.on("pageerror", (err) => consoleErrors.push(`mobile: pageerror ${err.message}`));
  await mpage.goto(BASE, { waitUntil: "domcontentloaded" });
  await mpage.waitForSelector("#messages .agent-text");
  check((await mpage.evaluate(() => document.documentElement.scrollWidth)) <= 390, "mobile page has no horizontal overflow");
  await mpage.waitForSelector("#btn-agent-settings:not(.hidden)");
  check(await mpage.locator("#btn-agent-settings").isVisible(), "mobile direct Agent chat shows 人设 button");
  await mpage.locator("#btn-agent-settings").click();
  await mpage.waitForSelector("#agent-settings-backdrop:not(.hidden)");
  const agentModalBox = await mpage.locator("#agent-settings-backdrop .modal").boundingBox();
  check(
    agentModalBox.x >= 0 && agentModalBox.x + agentModalBox.width <= 390 && agentModalBox.height <= 844,
    `mobile Agent settings modal fits viewport (${Math.round(agentModalBox.width)}×${Math.round(agentModalBox.height)})`,
  );
  await mpage.waitForTimeout(300);
  await shot(mpage, "ui-23-mobile-agent-settings.png");
  await mpage.locator("#agent-settings-close").click();
  await mpage.waitForSelector("#agent-settings-backdrop", { state: "hidden" });

  await mpage.locator("#btn-sidebar-toggle").click();
  await mpage.waitForSelector(".sidebar", { state: "visible" });
  await mpage.locator('#conv-list [data-conv="c_group"]').click();
  await mpage.waitForFunction(() => document.getElementById("chat-title")?.textContent === "研发协作群");
  await mpage.waitForTimeout(350);
  await mpage.locator("#btn-members").click();
  await mpage.waitForSelector("#members-backdrop:not(.hidden)");
  const membersBox = await mpage.locator("#members-backdrop .modal").boundingBox();
  check(
    membersBox.x >= 0 && membersBox.x + membersBox.width <= 390 && membersBox.height <= 844,
    `mobile members modal fits viewport (${Math.round(membersBox.width)}×${Math.round(membersBox.height)})`,
  );
  check(
    await mpage.locator("#members-backdrop").evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
    "mobile members modal has no horizontal overflow",
  );
  await mpage.waitForTimeout(300);
  await shot(mpage, "ui-21-mobile-members.png");
  await mpage.locator("#members-close").click();
  await mpage.waitForSelector("#members-backdrop", { state: "hidden" });

  const minput = mpage.locator("#composer-input");
  await minput.click();
  await mpage.keyboard.type("@");
  await mpage.waitForSelector("#mention-popup:not(.hidden)");
  const popupBox = await mpage.locator("#mention-popup").boundingBox();
  check(
    popupBox.x >= 0 && popupBox.x + popupBox.width <= 390 && popupBox.y >= 0,
    `mobile @ popup fits viewport (${Math.round(popupBox.width)}px wide)`,
  );
  check((await mpage.locator("#mention-popup .mention-item").count()) >= 4, "mobile @ popup lists conversation members");
  await mpage.waitForTimeout(300);
  await shot(mpage, "ui-22-mobile-mention.png");
  await mpage.keyboard.press("Escape");
  check(await mpage.locator("#mention-popup").isHidden(), "mobile @ popup closes with Escape");
  await mobileContext.close();

  console.log("== Collab 9. no browser console errors ==");
  check(consoleErrors.length === 0, `no browser console errors (${consoleErrors.length})`);
  if (consoleErrors.length) console.error(consoleErrors.join("\n"));
} catch (err) {
  failures += 1;
  console.error("[ui-collab-check] FAILED:", err.message);
  try {
    await page.screenshot({ path: path.join(OUT, "ui-collab-failure.png") });
  } catch {
    /* ignore */
  }
} finally {
  await browser.close();
}

console.log("");
if (failures > 0) {
  console.error(`UI collab check failed with ${failures} failure(s).`);
  process.exit(1);
}
console.log(`UI collab check passed. Screenshots saved (${shots.length} files).`);
