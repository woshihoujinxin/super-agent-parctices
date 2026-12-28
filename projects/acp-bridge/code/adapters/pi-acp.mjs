#!/usr/bin/env node
// Pi ACP launcher: configures an isolated PI_CODING_AGENT_DIR that routes the
// local pi coding agent through Claude Code Router (CCR :3456) and starts pi-acp.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { findInPath, forwardExit, loadCcrToken, repoRoot, spawnInherit } from "./common.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const runtimeDir = process.env.PI_AGENT_DIR || path.join(repoRoot, ".run", "im-poc", "pi-agent");
const baseUrl = process.env.PI_CCR_BASE_URL || "http://127.0.0.1:3456/v1";
const model = process.env.PI_MODEL || "zhipu-anthropic/glm-5.3-flash";
const token = loadCcrToken();
if (!token) {
  process.stderr.write("[pi-acp-wrapper] no CCR token found (CUS_API_KEY / codex bearer)\n");
  process.exit(1);
}
fs.mkdirSync(runtimeDir, { recursive: true });
const provider = "ccr";
const models = {
  providers: {
    [provider]: {
      baseUrl,
      api: "openai-completions",
      apiKey: token,
      models: [
        { id: "zhipu-anthropic/glm-5.3-flash", name: "GLM-5.3-Flash" },
        { id: "zhipu-anthropic/glm-5.3", name: "GLM-5.3" },
      ],
    },
  },
};
fs.writeFileSync(path.join(runtimeDir, "models.json"), JSON.stringify(models, null, 2), { mode: 0o600 });
// Preserve existing settings if present so sessions/other preferences survive,
// only enforce the default provider/model and offline startup.
let settings = {};
try { settings = JSON.parse(fs.readFileSync(path.join(runtimeDir, "settings.json"), "utf8")); } catch {}
settings.defaultProvider = provider;
settings.defaultModel = model;
settings.defaultThinkingLevel = process.env.PI_THINKING || "off";
settings.quietStartup = true;
settings.quietStart = true;
fs.writeFileSync(path.join(runtimeDir, "settings.json"), JSON.stringify(settings, null, 2), { mode: 0o600 });

const bin = process.env.PI_ACP_BIN
  || findInPath(["pi-acp.cmd", "pi-acp.exe", "pi-acp"])
  || "pi-acp";
const env = {
  ...process.env,
  PI_CODING_AGENT_DIR: runtimeDir,
  PI_OFFLINE: "1",
  PI_SKIP_VERSION_CHECK: "1",
};
const child = spawnInherit(bin, [], { env });
forwardExit(child);
