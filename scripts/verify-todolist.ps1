#requires -Version 7
<#
Acceptance E2E for the full closed loop in a GROUP CHAT:
  developer asks @超级助手 in「研发协作群」to build a TodoList full-stack app
  (SQLite + REST API + web frontend + tests) and deploy it (deploy.json).
  Verifies: workitem tickets + blocks DAG, opencode planner/worker sessions,
  artifacts, gateway deployment health, Web page, CRUD API and SQLite rows.

Usage:
  pwsh scripts/verify-todolist.ps1 -NoBuild            # run + cleanup at the end
  pwsh scripts/verify-todolist.ps1 -NoBuild -KeepAlive # keep stack + deployed app running
Requires `opencode` installed/authenticated. Takes several minutes (real agents).
#>
param(
  [switch]$NoBuild,
  [switch]$KeepAlive,
  [int]$StepDelayMs = 80
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$opencodeCmd = Get-Command opencode -ErrorAction SilentlyContinue
if (-not $opencodeCmd) {
  throw "opencode CLI not found in PATH. Install opencode and run 'opencode auth login' first."
}
try {
  $ver = (& opencode --version 2>&1 | Select-Object -First 1)
  Write-Host "[verify-todolist] using opencode $ver"
} catch {
  throw "failed to run 'opencode --version': $($_.Exception.Message)"
}

if (-not $NoBuild) {
  cargo build --workspace
  if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}

& (Join-Path $PSScriptRoot "stop-all.ps1") -Quiet
$code = 1
try {
  & (Join-Path $PSScriptRoot "start-all.ps1") -Fresh -NoBuild -StepDelayMs $StepDelayMs
  node scripts/todolist-e2e.mjs
  $code = $LASTEXITCODE
} finally {
  if (-not $KeepAlive) {
    # Stop any locally deployed app processes recorded by the gateway first.
    try {
      $deps = (Invoke-RestMethod http://127.0.0.1:8085/api/deployments -TimeoutSec 3).deployments
      foreach ($dep in @($deps)) {
        if ($dep -and $dep.root_id) {
          try {
            Invoke-RestMethod -Method Post "http://127.0.0.1:8085/api/deployments/$($dep.root_id)/stop" -TimeoutSec 5 | Out-Null
          } catch { }
        }
      }
    } catch { }
    & (Join-Path $PSScriptRoot "stop-all.ps1") -Quiet
  }
}

if ($code -ne 0) { exit $code }
Write-Host "[verify-todolist] group-chat TodoList build + deploy E2E passed"
if ($KeepAlive) {
  Write-Host "[verify-todolist] kept alive: IM http://127.0.0.1:8081 · deployed app http://127.0.0.1:18420"
}
