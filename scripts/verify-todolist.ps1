#requires -Version 7
<#
Acceptance E2E for the full closed loop in a GROUP CHAT:
  developer asks @超级助手 in「研发协作群」to build a TodoList full-stack app
  (SQLite + REST API + web frontend + tests) and deploy it (deploy.json).
  Verifies: workitem tickets + blocks DAG, opencode planner/worker sessions,
  artifacts, gateway deployment health, Web page, CRUD API and SQLite rows.

Usage:
  pwsh scripts/verify-todolist.ps1 -NoBuild            # run; keep stack + deployed app running and print access links
  pwsh scripts/verify-todolist.ps1 -NoBuild -StopAfter # stop stack + deployed app at the end
Requires `opencode` installed/authenticated. Takes several minutes (real agents).
#>
param(
  [switch]$NoBuild,
  [switch]$StopAfter,
  [switch]$KeepAlive, # legacy flag; keeping the stack alive is now the default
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
  & (Join-Path $PSScriptRoot "start-all.ps1") -Engine v2 -Fresh -NoBuild -StepDelayMs $StepDelayMs -DataRoot ".run/test-data/verify-todolist"
  node scripts/todolist-e2e.mjs
  $code = $LASTEXITCODE
} finally {
  if ($StopAfter) {
    & (Join-Path $PSScriptRoot "stop-all.ps1") -Quiet
  }
}

if ($code -ne 0) { exit $code }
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
    $lanIp = ($candidates | Where-Object { $_.IPAddress -like "192.168.*" } | Sort-Object InterfaceMetric | Select-Object -First 1 -ExpandProperty IPAddress)
    if (-not $lanIp) {
      $lanIp = ($candidates | Sort-Object InterfaceMetric | Select-Object -First 1 -ExpandProperty IPAddress)
    }
  } catch { $lanIp = $null }
}
$webLan = if ($lanIp) { "http://${lanIp}:8081" } else { "http://127.0.0.1:8081" }
$appLan = if ($lanIp) { "http://${lanIp}:18420" } else { "http://127.0.0.1:18420" }
Write-Host "[verify-todolist] group-chat TodoList build + deploy E2E passed"
Write-Host "[verify-todolist] services are RUNNING - open directly:"
Write-Host "[verify-todolist]   平台 Web / 群聊: http://127.0.0.1:8081   LAN: $webLan"
Write-Host "[verify-todolist]   TodoList 应用:   http://127.0.0.1:18420  LAN: $appLan"
Write-Host "[verify-todolist] stop later with: pwsh scripts/stop-all.ps1"
