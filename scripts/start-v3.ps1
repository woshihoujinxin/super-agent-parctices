#requires -Version 7.4
<#
Starts the Super Agent v3 services (Router/Worker + Task Tree + Context Service):
  context-service :8091  (Context Pack/Read/Search/Write; work memory)
  agent-v3        :8092  (stateless Router + Worker + worker-spawned task tree; no planner/DAG)

Coexists with the v2 stack on 8081..8089; context-service automatically projects
im-service/projects/conversations/experience when available (degrades gracefully).
Stop with scripts/stop-v3.ps1.

  pwsh scripts/start-v3.ps1                 # mock executor (deterministic, default)
  pwsh scripts/start-v3.ps1 -Executor acp   # real ACP worker via bridge :8086 (V3_AGENT default opencode)
  pwsh scripts/start-v3.ps1 -NoBuild
#>
param(
  [ValidateSet("mock", "acp")]
  [string]$Executor = "mock",
  [string]$Agent = "opencode",
  [int]$MockDelayMs = 30,
  # Optional: push IM replies/cards back to im-service :8081 (requires im-service TRIGGER_ENGINE=v3 / V3_URL)
  [string]$ImUrl = "",
  [switch]$NoBuild
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$runDir = Join-Path $root ".run"
New-Item -ItemType Directory -Force -Path $runDir | Out-Null

& (Join-Path $PSScriptRoot "stop-v3.ps1") -Quiet

if (-not $NoBuild) {
  Write-Host "[start-v3] cargo build -p context-service -p agent-v3 ..."
  cargo build -p context-service -p agent-v3
  if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}

$dCtx = Join-Path $root "projects/context-service/artifacts/data"
$dV3 = Join-Path $root "projects/agent-v3/artifacts/data"
$dWs = Join-Path $root "projects/agent-v3/artifacts/workspaces"

$services = @(
  @{
    Name = "context-service"
    Health = "http://127.0.0.1:8091/health"
    Env = @{
      CONTEXT_BIND = "127.0.0.1:8091"
      CONTEXT_DATA_DIR = $dCtx
      IM_SERVICE_URL = "http://127.0.0.1:8081"
      TASK_SERVICE_URL = "http://127.0.0.1:8092"
      ORCHESTRATOR_URL = "http://127.0.0.1:8082"
      EXPERIENCE_URL = "http://127.0.0.1:8089"
    }
  },
  @{
    Name = "agent-v3"
    Health = "http://127.0.0.1:8092/health"
    Env = @{
      V3_BIND = "127.0.0.1:8092"
      V3_DATA_DIR = $dV3
      V3_WORKSPACE_ROOT = $dWs
      CONTEXT_URL = "http://127.0.0.1:8091"
      BRIDGE_URL = "http://127.0.0.1:8086"
      V3_EXECUTOR = $Executor
      V3_AGENT = $Agent
      V3_MOCK_DELAY_MS = "$MockDelayMs"
      ARTIFACT_URL = "http://127.0.0.1:8084"
      EXPERIENCE_URL = "http://127.0.0.1:8089"
      IM_URL = $ImUrl
    }
  }
)

$started = @()
foreach ($svc in $services) {
  $exe = Join-Path $root "target/debug/$($svc.Name).exe"
  if (-not (Test-Path $exe)) { throw "missing binary: $exe (run without -NoBuild first)" }
  $out = Join-Path $runDir "$($svc.Name).out.log"
  $err = Join-Path $runDir "$($svc.Name).err.log"
  $proc = Start-Process -FilePath $exe -WorkingDirectory $root -PassThru -WindowStyle Hidden `
    -RedirectStandardOutput $out -RedirectStandardError $err -Environment $svc.Env
  $started += [pscustomobject]@{ name = $svc.Name; pid = $proc.Id; health = $svc.Health }
}
$started | ConvertTo-Json | Set-Content -Encoding UTF8 (Join-Path $runDir "v3-pids.json")

foreach ($svc in $started) {
  $healthy = $false
  for ($i = 0; $i -lt 60; $i++) {
    try {
      $resp = Invoke-RestMethod -Uri $svc.health -TimeoutSec 2
      if ($resp.status -eq "ok") { $healthy = $true; break }
    } catch { Start-Sleep -Milliseconds 300 }
  }
  if (-not $healthy) { throw "$($svc.name) did not become healthy; see .run/$($svc.name).err.log" }
  Write-Host "[start-v3] $($svc.name) healthy - $($svc.health) (pid $($svc.pid))"
}
Write-Host "[start-v3] context-service http://127.0.0.1:8091 (pack/read/search/write)"
Write-Host "[start-v3] agent-v3        http://127.0.0.1:8092 (triggers/tasks/metrics, executor=$Executor)"
Write-Host "[start-v3] CLI: python scripts/sa_v3.py --help ; Skill: skills/superagent-context/SKILL.md"
Write-Host "[start-v3] compare v2 vs v3: cargo build --workspace; python scripts/compare_v3.py"
