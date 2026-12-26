#requires -Version 7.4
<#
Starts the full Super Agent IM stack locally (ACP driver only):
  artifact-service :8084, workitem-service :8087 (工单组件),
  acp-bridge :8086 (ACP v1 client bridge + adapter registry),
  acp-gateway :8085 (planner role channel + ACP worker runtime driver),
  agent-orchestrator :8082 (DAG orchestrator + ACP worker runtime registry), im-service :8081 (web client).

Worker execution is ACP-only: the planner and worker are ACP agents driven via
acp-gateway -> acp-bridge (`acp:<agent>`, default `acp:opencode`). Additional
ACP agents (dsh / codex adapters / kode ...) are registered through
BRIDGE_AGENTS_CONFIG + WORKER_RUNTIMES_CONFIG.

  pwsh scripts/start-all.ps1                 # default: real ACP agents (opencode planner/worker)
  pwsh scripts/start-all.ps1 -Fresh
  pwsh scripts/start-all.ps1 -NoBuild
  pwsh scripts/start-all.ps1 -Deterministic  # mock ACP agent through the real gateway/bridge (no LLM calls)
#>
param(
  [switch]$Fresh,
  [switch]$NoBuild,
  [int]$StepDelayMs = 700,
  [switch]$Deterministic
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$runDir = Join-Path $root ".run"
New-Item -ItemType Directory -Force -Path $runDir | Out-Null

& (Join-Path $PSScriptRoot "stop-all.ps1") -Quiet

if (-not $NoBuild) {
  Write-Host "[start-all] cargo build --workspace ..."
  cargo build --workspace
  if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}

if ($Fresh) {
  $dataDirs = @(
    "projects/artifact-service/artifacts/data",
    "projects/workitem-service/artifacts/data",
    "projects/agent-orchestrator/artifacts/data",
    "projects/im-service/artifacts/data",
    "projects/acp-bridge/artifacts/data",
    "projects/acp-gateway/artifacts/data",
    "projects/acp-gateway/artifacts/workspaces"
  )
  foreach ($dir in $dataDirs) {
    if (Test-Path $dir) {
      try {
        Remove-Item -Recurse -Force $dir -ErrorAction Stop
      } catch {
        Write-Host "[start-all] warning: could not fully clear $dir ($($_.Exception.Message))"
      }
    }
  }
  Write-Host "[start-all] cleared persisted data"
}

# Forward optional ACP settings from the caller's environment.
$agentEnv = @{}
foreach ($key in @(
    "ACP_OPENCODE_COMMAND", "ACP_OPENCODE_ARGS", "BRIDGE_AGENTS_CONFIG", "BRIDGE_DEFAULT_AGENT",
    "PLANNER_AGENT", "WORKER_AGENT", "ACP_PLANNER_MODEL", "ACP_WORKER_MODEL",
    "GATEWAY_PLANNER_TIMEOUT_MS", "GATEWAY_WORKER_TIMEOUT_MS", "GATEWAY_PLANNER_MAX_ATTEMPTS",
    "GATEWAY_MAX_WORKER_RUNS", "GATEWAY_DEPLOY_HEALTH_TIMEOUT_MS"
  )) {
  $value = [Environment]::GetEnvironmentVariable($key)
  if ($value) { $agentEnv[$key] = $value }
}
# Worker runtime registry inputs read by the orchestrator (acp:<agent> entries).
$runtimeEnv = @{}
foreach ($key in @("WORKER_AGENT", "WORKER_RUNTIME", "WORKER_FALLBACK_RUNTIMES", "WORKER_RUNTIMES_CONFIG")) {
  $value = [Environment]::GetEnvironmentVariable($key)
  if ($value) { $runtimeEnv[$key] = $value }
}
if ($Deterministic) {
  # Deterministic mode still uses the real ACP gateway/bridge path; only the
  # agent process is a deterministic mock ACP agent (no model calls).
  $agentEnv["BRIDGE_AGENTS_CONFIG"] = "scripts/examples/mock-agents.json"
  $agentEnv["BRIDGE_DEFAULT_AGENT"] = "mock"
  $agentEnv["PLANNER_AGENT"] = "mock"
  $agentEnv["WORKER_AGENT"] = "mock"
  $agentEnv["MOCK_AGENT_DELAY_MS"] = "$StepDelayMs"
  $runtimeEnv["WORKER_AGENT"] = "mock"
  $runtimeEnv["WORKER_RUNTIME"] = "acp:mock"
  $runtimeEnv["WORKER_FALLBACK_RUNTIMES"] = "off"
  $runtimeEnv.Remove("WORKER_RUNTIMES_CONFIG")
}

$services = @(
  @{
    Name = "artifact-service"
    Health = "http://127.0.0.1:8084/health"
    Env = @{
      ARTIFACT_DATA_DIR = "projects/artifact-service/artifacts/data"
      ARTIFACT_PUBLIC_URL = "http://127.0.0.1:8084"
    }
  },
  @{
    Name = "workitem-service"
    Health = "http://127.0.0.1:8087/health"
    Env = @{
      WORKITEM_BIND = "127.0.0.1:8087"
      WORKITEM_DATA_DIR = "projects/workitem-service/artifacts/data"
    }
  },
  @{
    Name = "acp-bridge"
    Health = "http://127.0.0.1:8086/health"
    Env = @{
      BRIDGE_BIND = "127.0.0.1:8086"
      BRIDGE_DATA_DIR = "projects/acp-bridge/artifacts/data"
    } + $agentEnv
  },
  @{
    Name = "acp-gateway"
    Health = "http://127.0.0.1:8085/health"
    Env = @{
      GATEWAY_BIND = "127.0.0.1:8085"
      ACP_BRIDGE_URL = "http://127.0.0.1:8086"
      GATEWAY_WORKSPACE_ROOT = "projects/acp-gateway/artifacts/workspaces"
      GATEWAY_DATA_DIR = "projects/acp-gateway/artifacts/data"
    } + $agentEnv
  },
  @{
    Name = "agent-orchestrator"
    Health = "http://127.0.0.1:8082/health"
    Env = @{
      ORCH_DATA_DIR = "projects/agent-orchestrator/artifacts/data"
      ARTIFACT_URL = "http://127.0.0.1:8084"
      IM_URL = "http://127.0.0.1:8081"
      WORKITEM_URL = "http://127.0.0.1:8087"
      ACP_GATEWAY_URL = "http://127.0.0.1:8085"
    } + $runtimeEnv
  },
  @{
    Name = "im-service"
    Health = "http://127.0.0.1:8081/health"
    Env = @{
      IM_DATA_DIR = "projects/im-service/artifacts/data"
      ORCHESTRATOR_URL = "http://127.0.0.1:8082"
      IM_TRIGGER_TIMEOUT_MS = "180000"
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
  $started += [pscustomobject]@{
    name = $svc.Name
    pid = $proc.Id
    health = $svc.Health
    out = $out
    err = $err
  }
}
$started | ConvertTo-Json | Set-Content -Encoding UTF8 (Join-Path $runDir "pids.json")

foreach ($svc in $started) {
  $healthy = $false
  for ($i = 0; $i -lt 100; $i++) {
    try {
      $resp = Invoke-RestMethod -Uri $svc.health -TimeoutSec 2
      if ($resp.status -eq "ok") { $healthy = $true; break }
    } catch {
      Start-Sleep -Milliseconds 400
    }
  }
  if (-not $healthy) {
    throw "$($svc.name) did not become healthy; see $($svc.err)"
  }
  Write-Host "[start-all] $($svc.name) healthy - $($svc.health) (pid $($svc.pid))"
}

$runtimeInfo = if ($Deterministic) { "acp:mock (deterministic mock ACP agent)" } else { "acp:opencode" }
$runtimeIds = ""
try {
  $r = Invoke-RestMethod -Uri "http://127.0.0.1:8082/api/runtimes" -TimeoutSec 3
  $runtimeInfo = "$($r.default_runtime)" + $(if (@($r.fallbacks).Count -gt 0) { " (fallbacks: " + (@($r.fallbacks) -join " -> ") + ")" } else { "" })
  $runtimeIds = (@($r.runtimes) | ForEach-Object { $_.id }) -join ", "
} catch { }
Write-Host "[start-all] worker runtime default: $runtimeInfo"
if ($runtimeIds) { Write-Host "[start-all] registered ACP runtimes: $runtimeIds" }
Write-Host "[start-all] web client: http://127.0.0.1:8081"
