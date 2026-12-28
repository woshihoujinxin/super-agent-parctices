#!/usr/bin/env node
// DSH ACP launcher: runs `dsh --profile acp --patch dsh-acp.patch.yml` with
// local credential refs from ~/.dsh/.credentials.yaml injected as env.
import path from "node:path";
import { fileURLToPath } from "node:url";
import { findInPath, forwardExit, loadDshRefs, spawnInherit } from "./common.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const refs = loadDshRefs();
const command = process.env.DSH_BIN
  || findInPath(["dsh.cmd", "dsh.bat", "dsh.exe", "dsh"])
  || "dsh";
const profile = process.env.DSH_PROFILE || "acp";
const patch = process.env.DSH_ACP_PATCH || path.join(here, "dsh-acp.patch.yml");
const args = ["--profile", profile, "--patch", patch];
if (!refs.CUS_API_KEY) {
  process.stderr.write("[dsh-acp] warning: CUS_API_KEY not found in ~/.dsh/.credentials.yaml; relying on inherited env\n");
}
const child = spawnInherit(command, args, { env: refs });
forwardExit(child);
