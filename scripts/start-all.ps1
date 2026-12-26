#requires -Version 7.4
<#
Starts the full Super Agent IM stack locally (artifact-service, agent-runtime,
agent-orchestrator, im-service) and waits until every service is healthy.

  pwsh scripts/start-all.ps1            # build (incremental) + start
  pwsh scripts/start-all.ps1 -Fresh     # wipe persisted data, then start
  pwsh scripts/start-all.ps1 -NoBuild   # reuse existing binaries
#>
param(
  [switch]$Fresh,
  [switch]$NoBuild,
  [int]$StepDelayMs = 700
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
    "projects/agent-orchestrator/artifacts/data",
    "projects/im-service/artifacts/data"
  )
  foreach ($dir in $dataDirs) {
    if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
  }
  Write-Host "[start-all] cleared persisted data"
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
    Name = "agent-runtime"
    Health = "http://127.0.0.1:8083/health"
    Env = @{ RUNTIME_STEP_DELAY_MS = "$StepDelayMs" }
  },
  @{
    Name = "agent-orchestrator"
    Health = "http://127.0.0.1:8082/health"
    Env = @{
      ORCH_DATA_DIR = "projects/agent-orchestrator/artifacts/data"
      RUNTIME_URL = "http://127.0.0.1:8083"
      ARTIFACT_URL = "http://127.0.0.1:8084"
      IM_URL = "http://127.0.0.1:8081"
    }
  },
  @{
    Name = "im-service"
    Health = "http://127.0.0.1:8081/health"
    Env = @{
      IM_DATA_DIR = "projects/im-service/artifacts/data"
      ORCHESTRATOR_URL = "http://127.0.0.1:8082"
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
  for ($i = 0; $i -lt 80; $i++) {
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

Write-Host "[start-all] web client: http://127.0.0.1:8081"
