#requires -Version 7.4
<#
Starts the full Super Agent IM stack locally (ACP backend only):
  artifact-service :8084, workitem-service :8087 (工单组件),
  acp-bridge :8086 (ACP v1 client bridge + adapter registry),
  acp-gateway :8085 (ACP driver: planner + worker role channels, context injection),
  agent-orchestrator :8082 (Agent abstraction + planner/worker definitions + shared context,
                            DAG scheduler, ACP agents via acp-agent),
  im-service :8081 (web client),
  admin-console :8088 (独立 Admin Console 管理后台, 2.0),
  experience-service :8089 (经验库：任务采集 / 检索 / 审核 / 反馈, 2.0).

Planner and worker are both Agent jobs executed through the Agent abstraction
(`projects/agent`); the concrete backend is ACP (`projects/acp-agent` ->
acp-gateway -> acp-bridge -> local ACP agent process, default `opencode`).
Additional ACP agents (dsh / codex / pi / zcode / workbuddy / claudecode ...) are registered through
BRIDGE_AGENTS_CONFIG + ACP_AGENTS_CONFIG.

  pwsh scripts/start-all.ps1                 # default: Engine v3 (Router/Worker + Task Tree) + real ACP agent (opencode)
  pwsh scripts/start-all.ps1 -Fresh
  pwsh scripts/start-all.ps1 -NoBuild
  pwsh scripts/start-all.ps1 -Engine v2      # legacy Planner + DAG stack
  pwsh scripts/start-all.ps1 -Deterministic  # deterministic mock executor/agent (no LLM calls)
#>
param(
  [switch]$Fresh,
  # Destructive reset of the default (production) data dirs. -Fresh alone now
  # refuses to wipe non-empty production data; tests should use -DataRoot.
  [switch]$ForceReset,
  # Optional isolated data root for tests/experiments (mirrors the default
  # relative layout, e.g. .run/test-data/e2e/projects/...). Production data is
  # never touched when -DataRoot is set.
  [string]$DataRoot = "",
  [switch]$NoBuild,
  [int]$StepDelayMs = 700,
  [switch]$Deterministic,
  # Which execution architecture handles IM messages:
  #   v3 = Router/Worker + Task Tree + Context Service (agent-v3 :8092 + context-service :8091, default)
  #   v2 = Planner + DAG (agent-orchestrator :8082; legacy, pass -Engine v2)
  [ValidateSet("v2", "v3")]
  [string]$Engine = "v3",
  # Restore persisted data from a previous backup before starting:
  #   -RestoreBackup latest      # newest timestamped backup under .run/backups
  #   -RestoreBackup <dir>       # specific backup directory
  [string]$RestoreBackup = ""
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$runDir = Join-Path $root ".run"
New-Item -ItemType Directory -Force -Path $runDir | Out-Null

$defaultDataDirs = @(
  "projects/artifact-service/artifacts/data",
  "projects/workitem-service/artifacts/data",
  "projects/agent-orchestrator/artifacts/data",
  "projects/im-service/artifacts/data",
  "projects/experience-service/artifacts/data",
  "projects/acp-bridge/artifacts/data",
  "projects/acp-gateway/artifacts/data",
  "projects/acp-gateway/artifacts/workspaces",
  "projects/context-service/artifacts/data",
  "projects/agent-v3/artifacts/data",
  "projects/agent-v3/artifacts/workspaces"
)
$dataBase = if ($DataRoot) {
  if ([System.IO.Path]::IsPathRooted($DataRoot)) { $DataRoot } else { Join-Path $root $DataRoot }
} else {
  $root
}
function Get-DataPath([string]$rel) { Join-Path $dataBase $rel }
$dataDirs = @($defaultDataDirs | ForEach-Object { Get-DataPath $_ })
$backupRoot = if ($DataRoot) { Join-Path $dataBase ".backups" } else { Join-Path $runDir "backups" }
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
function Test-AnyData {
  foreach ($dir in $dataDirs) {
    if (Test-Path $dir) {
      $files = Get-ChildItem -Path $dir -Recurse -File -Force -ErrorAction SilentlyContinue | Select-Object -First 1
      if ($files) { return $true }
    }
  }
  return $false
}

# `-Fresh` without -DataRoot must never silently wipe production records.
# Check before stopping services or building so a refused reset leaves the
# running stack untouched. Normal restart keeps data; tests should pass
# -DataRoot; an intentional reset of production data requires -ForceReset.
if ($Fresh -and -not $DataRoot -and -not $ForceReset -and (Test-AnyData)) {
  throw "[start-all] refusing to clear existing persisted data under default data dirs. Normal restart: pwsh scripts/start-all.ps1 (without -Fresh). Intentional reset (backs up first): add -ForceReset. Tests/experiments: pass -DataRoot .run/test-data/<name>."
}

& (Join-Path $PSScriptRoot "stop-all.ps1") -Quiet

if (-not $NoBuild) {
  Write-Host "[start-all] cargo build --workspace ..."
  cargo build --workspace
  if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}

if ($Fresh) {
  # Never destroy conversation/task records silently: snapshot data first so
  # `-RestoreBackup latest` can bring chat history + task records back.
  $stamp = Get-Date -Format "yyyyMMdd-HHmmss"
  $backupDir = Join-Path $backupRoot $stamp
  $backed = 0
  foreach ($dir in $defaultDataDirs) {
    $srcDir = Get-DataPath $dir
    if (Test-Path $srcDir) {
      $dest = Join-Path $backupDir $dir
      New-Item -ItemType Directory -Force -Path (Split-Path $dest -Parent) | Out-Null
      Copy-Item -Recurse -Force $srcDir $dest
      $backed += 1
    }
  }
  if ($backed -gt 0) {
    Write-Host "[start-all] data backed up to $backupDir (restore with: pwsh scripts/start-all.ps1 -RestoreBackup latest)"
  }
  Clear-DataDirs
  $where = if ($DataRoot) { " (isolated data root: $dataBase)" } else { "" }
  Write-Host "[start-all] cleared persisted data$where"
}

if ($RestoreBackup) {
  if ($DataRoot) {
    throw "[start-all] -RestoreBackup only restores the default production data dirs; do not combine it with -DataRoot."
  }
  $source = if ($RestoreBackup -eq "latest") {
    $latest = Get-ChildItem -Path $backupRoot -Directory -ErrorAction SilentlyContinue |
      Where-Object { $_.Name -match '^\d{8}-\d{6}$' } |
      Sort-Object Name -Descending | Select-Object -First 1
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
  foreach ($dir in $defaultDataDirs) {
    $src = Join-Path $source $dir
    if (Test-Path $src) {
      $dest = Get-DataPath $dir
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
    "AGENT_DEFAULT", "AGENT_FALLBACKS", "ACP_AGENTS_CONFIG",
    "EXPERIENCE_TOP_K", "EXPERIENCE_TIMEOUT_MS"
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
$adminBind = if ($env:ADMIN_CONSOLE_BIND) { $env:ADMIN_CONSOLE_BIND } else { "0.0.0.0:8088" }
$adminPort = ($adminBind -split ":")[-1]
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

$dArtifact = Get-DataPath "projects/artifact-service/artifacts/data"
$dWorkitem = Get-DataPath "projects/workitem-service/artifacts/data"
$dBridge = Get-DataPath "projects/acp-bridge/artifacts/data"
$dGateway = Get-DataPath "projects/acp-gateway/artifacts/data"
$dWorkspaces = Get-DataPath "projects/acp-gateway/artifacts/workspaces"
$dOrch = Get-DataPath "projects/agent-orchestrator/artifacts/data"
$dIm = Get-DataPath "projects/im-service/artifacts/data"
$dExperience = Get-DataPath "projects/experience-service/artifacts/data"
$dCtx = Get-DataPath "projects/context-service/artifacts/data"
$dV3 = Get-DataPath "projects/agent-v3/artifacts/data"
$dV3Ws = Get-DataPath "projects/agent-v3/artifacts/workspaces"
if ($DataRoot) { Write-Host "[start-all] isolated data root: $dataBase (production data untouched)" }
$services = @(
  @{
    Name = "artifact-service"
    Health = "http://127.0.0.1:8084/health"
    Env = @{
      ARTIFACT_BIND = $artifactBind
      ARTIFACT_DATA_DIR = $dArtifact
      ARTIFACT_PUBLIC_URL = $artifactPublicUrl
    }
  },
  @{
    Name = "workitem-service"
    Health = "http://127.0.0.1:8087/health"
    Env = @{
      WORKITEM_BIND = "127.0.0.1:8087"
      WORKITEM_DATA_DIR = $dWorkitem
    }
  },
  @{
    Name = "acp-bridge"
    Health = "http://127.0.0.1:8086/health"
    Env = @{
      BRIDGE_BIND = "127.0.0.1:8086"
      BRIDGE_DATA_DIR = $dBridge
    } + $agentEnv
  },
  @{
    Name = "acp-gateway"
    Health = "http://127.0.0.1:8085/health"
    Env = @{
      GATEWAY_BIND = "127.0.0.1:8085"
      ACP_BRIDGE_URL = "http://127.0.0.1:8086"
      GATEWAY_WORKSPACE_ROOT = $dWorkspaces
      GATEWAY_DATA_DIR = $dGateway
    } + $agentEnv
  },
  @{
    Name = "experience-service"
    Health = "http://127.0.0.1:8089/health"
    Env = @{
      EXPERIENCE_BIND = "127.0.0.1:8089"
      EXPERIENCE_DATA_DIR = $dExperience
    }
  },
  @{
    Name = "agent-orchestrator"
    Health = "http://127.0.0.1:8082/health"
    Env = @{
      ORCH_DATA_DIR = $dOrch
      ARTIFACT_URL = "http://127.0.0.1:8084"
      IM_URL = "http://127.0.0.1:8081"
      WORKITEM_URL = "http://127.0.0.1:8087"
      ACP_GATEWAY_URL = "http://127.0.0.1:8085"
      EXPERIENCE_URL = "http://127.0.0.1:8089"
    } + $orchestratorAgentEnv
  },
  @{
    Name = "im-service"
    Health = "http://127.0.0.1:8081/health"
    Env = @{
      IM_BIND = $imBind
      IM_DATA_DIR = $dIm
      ORCHESTRATOR_URL = "http://127.0.0.1:8082"
      IM_TRIGGER_TIMEOUT_MS = "180000"
      V3_URL = if ($Engine -eq "v3") { "http://127.0.0.1:8092" } else { "" }
      TRIGGER_ENGINE = $Engine
    }
  },
  @{
    Name = "admin-console"
    Health = "http://127.0.0.1:${adminPort}/health"
    Env = @{
      ADMIN_CONSOLE_BIND = $adminBind
      IM_SERVICE_URL = "http://127.0.0.1:8081"
      ORCHESTRATOR_URL = "http://127.0.0.1:8082"
      ARTIFACT_URL = "http://127.0.0.1:8084"
      GATEWAY_URL = "http://127.0.0.1:8085"
      BRIDGE_URL = "http://127.0.0.1:8086"
      WORKITEM_URL = "http://127.0.0.1:8087"
      EXPERIENCE_URL = "http://127.0.0.1:8089"
      V3_URL = "http://127.0.0.1:8092"
      ADMIN_CONSOLE_TOKEN = if ($env:ADMIN_CONSOLE_TOKEN) { $env:ADMIN_CONSOLE_TOKEN } else { "" }
    }
  }
)
if ($Engine -eq "v3") {
  $v3Executor = if ($env:V3_EXECUTOR) { $env:V3_EXECUTOR } elseif ($Deterministic) { "mock" } else { "acp" }
  $v3Agent = if ($env:V3_AGENT) { $env:V3_AGENT } elseif ($Deterministic) { "mock" } else { "opencode" }
  $services += @(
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
        V3_WORKSPACE_ROOT = $dV3Ws
        CONTEXT_URL = "http://127.0.0.1:8091"
        BRIDGE_URL = "http://127.0.0.1:8086"
        IM_URL = "http://127.0.0.1:8081"
        ARTIFACT_URL = "http://127.0.0.1:8084"
        EXPERIENCE_URL = "http://127.0.0.1:8089"
        V3_EXECUTOR = $v3Executor
        V3_AGENT = $v3Agent
        V3_MOCK_DELAY_MS = if ($env:V3_MOCK_DELAY_MS) { $env:V3_MOCK_DELAY_MS } else { "30" }
      }
    }
  )
}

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
Write-Host "[start-all] admin console (local): http://127.0.0.1:${adminPort}"
if ($lanIp) { Write-Host "[start-all] admin console (LAN):   http://${lanIp}:${adminPort}" }
Write-Host "[start-all] artifact public URL: $artifactPublicUrl"
