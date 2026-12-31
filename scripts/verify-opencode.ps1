#requires -Version 7
<#
Verifies the REAL opencode runtime end-to-end over ACP:
  IM -> orchestrator -> acp-gateway -> acp-bridge -> `opencode acp` (planner + worker)

Requires the `opencode` CLI installed and authenticated (checked by opencode itself).
Starts a fresh stack in default ACP mode, runs scripts/opencode-e2e.mjs, then
stops all services. Takes roughly 1-2 minutes because real models + tools run.

Usage: pwsh scripts/verify-opencode.ps1 [-NoBuild]
#>
param(
  [switch]$NoBuild,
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
  Write-Host "[verify-opencode] using opencode $ver"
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
  # Default mode = ACP runtime (opencode planner/worker via acp-gateway -> acp-bridge).
  & (Join-Path $PSScriptRoot "start-all.ps1") -Engine v2 -Fresh -NoBuild -StepDelayMs $StepDelayMs -DataRoot ".run/test-data/verify-opencode"
  node scripts/opencode-e2e.mjs
  $code = $LASTEXITCODE
} finally {
  try {
    $deps = (Invoke-RestMethod http://127.0.0.1:8085/api/deployments -TimeoutSec 3).deployments
    foreach ($dep in @($deps)) {
      if ($dep -and $dep.root_id -and $dep.pid -gt 0) {
        try { Invoke-RestMethod -Method Post "http://127.0.0.1:8085/api/deployments/$($dep.root_id)/stop" -TimeoutSec 5 | Out-Null } catch { }
      }
    }
  } catch { }
  & (Join-Path $PSScriptRoot "stop-all.ps1") -Quiet
}

if ($code -ne 0) { exit $code }
Write-Host "[verify-opencode] real opencode ACP planner + worker E2E passed"
