#requires -Version 7.4
<#
Starts the full Super Agent IM stack locally (ACP backend only):
  artifact-service :8084, workitem-service :8087 (工单组件),
  acp-bridge :8086 (ACP v1 client bridge + adapter registry),
  acp-gateway :8085 (ACP driver: planner + worker role channels, context injection),
  agent-orchestrator :8082 (Agent abstraction + planner/worker definitions + shared context,
                            DAG scheduler, ACP agents via acp-agent),
  im-service :8081 (web client).

Planner and worker are both Agent jobs executed through the Agent abstraction
(`projects/agent`); the concrete backend is ACP (`projects/acp-agent` ->
acp-gateway -> acp-bridge -> local ACP agent process, default `opencode`).
Additional ACP agents (dsh / codex / pi / zcode / workbuddy / claudecode ...) are registered through
BRIDGE_AGENTS_CONFIG + ACP_AGENTS_CONFIG.

  pwsh scripts/start-all.ps1                 # default: real ACP agents (opencode planner/worker)
  pwsh scripts/start-all.ps1 -Fresh
  pwsh scripts/start-all.ps1 -NoBuild
  pwsh scripts/start-all.ps1 -Deterministic  # mock ACP agent through the real gateway/bridge (no LLM calls)
#>
param(
  [switch]$Fresh,
  [switch]$NoBuild,
  [int]$StepDelayMs = 700,
  [switch]$Deterministic,
  # Restore persisted data from a previous -Fresh backup before starting:
  #   -RestoreBackup latest      # newest backup under .run/backups
  #   -RestoreBackup <dir>       # specific backup directory
  [string]$RestoreBackup = ""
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

$dataDirs = @(
  "projects/artifact-service/artifacts/data",
  "projects/workitem-service/artifacts/data",
  "projects/agent-orchestrator/artifacts/data",
  "projects/im-service/artifacts/data",
  "projects/acp-bridge/artifacts/data",
  "projects/acp-gateway/artifacts/data",
  "projects/acp-gateway/artifacts/workspaces"
)
function Clear-DataDirs {
  foreach ($dir in $dataDirs) {
    if (Test-Path $dir) {
      try {
        Remove-Item -Recurse -Force $dir -ErrorAction Stop
      } catch {
        Write-Host "[start-all] warning: could not fully clear $dir ($($_.Exception.Message))"
      }
    }
  }
}

if ($Fresh) {
  # Never destroy conversation/task records silently: snapshot data first so
  # `-RestoreBackup latest` can bring chat history + task records back.
  $backupRoot = Join-Path $runDir "backups"
  $stamp = Get-Date -Format "yyyyMMdd-HHmmss"
  $backupDir = Join-Path $backupRoot $stamp
  $backed = 0
  foreach ($dir in $dataDirs) {
    if (Test-Path $dir) {
      $dest = Join-Path $backupDir $dir
      New-Item -ItemType Directory -Force -Path (Split-Path $dest -Parent) | Out-Null
      Copy-Item -Recurse -Force $dir $dest
      $backed += 1
    }
  }
  if ($backed -gt 0) {
    Write-Host "[start-all] data backed up to $backupDir (restore with: pwsh scripts/start-all.ps1 -RestoreBackup latest)"
  }
  Clear-DataDirs
  Write-Host "[start-all] cleared persisted data"
}

if ($RestoreBackup) {
  $backupRoot = Join-Path $runDir "backups"
  $source = if ($RestoreBackup -eq "latest") {
    $latest = Get-ChildItem -Path $backupRoot -Directory -ErrorAction SilentlyContinue | Sort-Object Name -Descending | Select-Object -First 1
    if ($latest) { $latest.FullName } else { "" }
  } else {
    $RestoreBackup
  }
  if (-not $source -or -not (Test-Path $source)) {
    throw "[start-all] restore backup not found: $RestoreBackup (looked under $backupRoot)"
  }
  $source = (Resolve-Path $source).Path
  Write-Host "[start-all] restoring persisted data from $source ..."
  Clear-DataDirs
  $restored = 0
  foreach ($dir in $dataDirs) {
    $src = Join-Path $source $dir
    if (Test-Path $src) {
      $dest = Join-Path $root $dir
      New-Item -ItemType Directory -Force -Path (Split-Path $dest -Parent) | Out-Null
      Copy-Item -Recurse -Force $src $dest
      $restored += 1
    }
  }
  Write-Host "[start-all] restored $restored data director(ies) from backup"
}

# Forward optional ACP settings from the caller's environment.
$agentEnv = @{}
foreach ($key in @(
    "ACP_OPENCODE_COMMAND", "ACP_OPENCODE_ARGS", "BRIDGE_AGENTS_CONFIG", "BRIDGE_DEFAULT_AGENT",
    "PLANNER_AGENT", "WORKER_AGENT", "ACP_PLANNER_MODEL", "ACP_WORKER_MODEL",
    "PLANNER_INSTRUCTIONS", "WORKER_INSTRUCTIONS",
    "GATEWAY_PLANNER_TIMEOUT_MS", "GATEWAY_WORKER_TIMEOUT_MS",
    "GATEWAY_WORKER_IDLE_TIMEOUT_MS", "GATEWAY_WORKER_BUDGET_MS", "GATEWAY_WORKER_HARD_CAP_MS",
    "GATEWAY_PLANNER_MAX_ATTEMPTS", "GATEWAY_MAX_WORKER_RUNS", "GATEWAY_DEPLOY_HEALTH_TIMEOUT_MS",
    "BRIDGE_DEFAULT_TIMEOUT_MS", "BRIDGE_MAX_TIMEOUT_MS"
  )) {
  $value = [Environment]::GetEnvironmentVariable($key)
  if ($value) { $agentEnv[$key] = $value }
}
# Agent pool / first-class Agent definition inputs read by the orchestrator.
$orchestratorAgentEnv = @{}
foreach ($key in @(
    "PLANNER_AGENT", "WORKER_AGENT", "ACP_PLANNER_MODEL", "ACP_WORKER_MODEL",
    "PLANNER_INSTRUCTIONS", "WORKER_INSTRUCTIONS",
    "AGENT_DEFAULT", "AGENT_FALLBACKS", "ACP_AGENTS_CONFIG"
  )) {
  $value = [Environment]::GetEnvironmentVariable($key)
  if ($value) { $orchestratorAgentEnv[$key] = $value }
}
# Default to the local multi-agent registry (opencode/dsh/codex/pi/zcode)
# unless the caller explicitly overrides the config or runs deterministic mode.
if (-not $Deterministic) {
  if (-not $agentEnv.ContainsKey("BRIDGE_AGENTS_CONFIG")) {
    $defaultAgents = Join-Path $root "scripts/examples/agents.json"
    if (Test-Path $defaultAgents) { $agentEnv["BRIDGE_AGENTS_CONFIG"] = "scripts/examples/agents.json" }
  }
  if (-not $orchestratorAgentEnv.ContainsKey("ACP_AGENTS_CONFIG")) {
    $defaultOrchAgents = Join-Path $root "scripts/examples/orchestrator-agents.json"
    if (Test-Path $defaultOrchAgents) { $orchestratorAgentEnv["ACP_AGENTS_CONFIG"] = "scripts/examples/orchestrator-agents.json" }
  }
}
if ($Deterministic) {
  # Deterministic mode still uses the real ACP driver path
  # (orchestrator AgentRegistry -> AcpAgent -> acp-gateway -> acp-bridge ->
  # mock ACP agent stdio); only the agent process is deterministic.
  $agentEnv["BRIDGE_AGENTS_CONFIG"] = "scripts/examples/mock-agents.json"
  $agentEnv["BRIDGE_DEFAULT_AGENT"] = "mock"
  $agentEnv["MOCK_AGENT_DELAY_MS"] = "$StepDelayMs"
  $agentEnv["PLANNER_AGENT"] = "mock"
  $agentEnv["WORKER_AGENT"] = "mock"
  $agentEnv.Remove("ACP_PLANNER_MODEL")
  $agentEnv.Remove("ACP_WORKER_MODEL")
  $orchestratorAgentEnv["PLANNER_AGENT"] = "mock"
  $orchestratorAgentEnv["WORKER_AGENT"] = "mock"
  $orchestratorAgentEnv["AGENT_DEFAULT"] = "acp:mock"
  $orchestratorAgentEnv["AGENT_FALLBACKS"] = "off"
  $orchestratorAgentEnv.Remove("ACP_PLANNER_MODEL")
  $orchestratorAgentEnv.Remove("ACP_WORKER_MODEL")
  $orchestratorAgentEnv.Remove("ACP_AGENTS_CONFIG")
}

# LAN accessibility: web/IM + artifact downloads can be reached from other
# machines on the same network. Internal services stay bound to loopback.
$lanIp = $env:SUPER_AGENT_LAN_IP
if (-not $lanIp) {
  try {
    $candidates = Get-NetIPAddress -AddressFamily IPv4 -ErrorAction Stop |
      Where-Object {
        $_.IPAddress -notlike "127.*" -and
        $_.IPAddress -notlike "169.254.*" -and
        $_.PrefixOrigin -ne "WellKnown" -and
        $_.InterfaceAlias -notmatch 'vEthernet|WSL|Hyper-V|VMware|VMnet|VirtualBox|Docker|Loopback|TAP|TUN'
      }
    # Prefer private LAN subnets (192.168.x.x / 10.x.x.x), then lowest metric.
    $lanIp = ($candidates | Where-Object { $_.IPAddress -like "192.168.*" } | Sort-Object InterfaceMetric | Select-Object -First 1 -ExpandProperty IPAddress)
    if (-not $lanIp) {
      $lanIp = ($candidates | Where-Object { $_.IPAddress -like "10.*" } | Sort-Object InterfaceMetric | Select-Object -First 1 -ExpandProperty IPAddress)
    }
    if (-not $lanIp) {
      $lanIp = ($candidates | Sort-Object InterfaceMetric | Select-Object -First 1 -ExpandProperty IPAddress)
    }
  } catch { $lanIp = $null }
}
$imBind = if ($env:IM_BIND) { $env:IM_BIND } else { "0.0.0.0:8081" }
$artifactBind = if ($env:ARTIFACT_BIND) { $env:ARTIFACT_BIND } else { "0.0.0.0:8084" }
$artifactPort = ($artifactBind -split ":")[-1]
$artifactPublicUrl = if ($env:ARTIFACT_PUBLIC_URL) {
  $env:ARTIFACT_PUBLIC_URL
} elseif ($lanIp) {
  "http://${lanIp}:${artifactPort}"
} else {
  "http://127.0.0.1:${artifactPort}"
}
$webUrl = if ($lanIp) { "http://${lanIp}:8081" } else { "http://127.0.0.1:8081" }

$services = @(
  @{
    Name = "artifact-service"
    Health = "http://127.0.0.1:8084/health"
    Env = @{
      ARTIFACT_BIND = $artifactBind
      ARTIFACT_DATA_DIR = "projects/artifact-service/artifacts/data"
      ARTIFACT_PUBLIC_URL = $artifactPublicUrl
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
    } + $orchestratorAgentEnv
  },
  @{
    Name = "im-service"
    Health = "http://127.0.0.1:8081/health"
    Env = @{
      IM_BIND = $imBind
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

# Ensure agent config files are absolute paths (orchestrator/gateway/bridge
# inherit the repo root as working directory, so relative paths also work).
$agentInfo = if ($Deterministic) { "acp:mock (deterministic mock ACP agent)" } else { "acp:opencode" }
$agentIds = ""
$definitionIds = ""
try {
  $r = Invoke-RestMethod -Uri "http://127.0.0.1:8082/api/agents" -TimeoutSec 3
  $agentInfo = "$($r.default_agent)" + $(if (@($r.fallbacks).Count -gt 0) { " (fallbacks: " + (@($r.fallbacks) -join " -> ") + ")" } else { "" })
  $agentIds = (@($r.agents) | ForEach-Object { $_.id }) -join ", "
  $definitionIds = (@($r.definitions) | ForEach-Object { "$($_.id)[$($_.role)]" }) -join ", "
} catch { }
Write-Host "[start-all] Agent pool default: $agentInfo"
if ($agentIds) { Write-Host "[start-all] registered ACP agents: $agentIds" }
if ($definitionIds) { Write-Host "[start-all] Agent definitions: $definitionIds" }
Write-Host "[start-all] web client (local): http://127.0.0.1:8081"
if ($lanIp) { Write-Host "[start-all] web client (LAN):   $webUrl" }
Write-Host "[start-all] artifact public URL: $artifactPublicUrl"
