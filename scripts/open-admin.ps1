# One-click: make sure the Super Agent stack is running, then open the Admin Console.
#
#   pwsh scripts/open-admin.ps1            # start stack if needed + open browser
#   pwsh scripts/open-admin.ps1 -NoBrowser # only ensure it is running (CI / scripts)
#
# Safe: never passes -Fresh; existing data is kept. If the stack is already
# healthy this script only opens the browser (no restart, no rebuild).
param(
  [switch]$NoBrowser,
  [string]$Url = ""
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$adminUrl = if ($Url) { $Url.TrimEnd('/') } elseif ($env:ADMIN_CONSOLE_URL) { $env:ADMIN_CONSOLE_URL.TrimEnd('/') } else { "http://127.0.0.1:8088" }

function Test-AdminHealthy {
  try {
    $h = Invoke-RestMethod "$adminUrl/health" -TimeoutSec 2
    return ($h.status -eq "ok")
  } catch { return $false }
}

if (-not (Test-AdminHealthy)) {
  Write-Host "[open-admin] Admin Console is not running; starting the stack (existing data is preserved)..."
  $startAll = Join-Path $PSScriptRoot "start-all.ps1"
  $log = Join-Path $root ".run/open-admin-start.log"
  New-Item -ItemType Directory -Force -Path (Join-Path $root ".run") | Out-Null
  Start-Process -FilePath "pwsh" -ArgumentList @("-NoProfile", "-File", $startAll) -WorkingDirectory $root -WindowStyle Hidden -RedirectStandardOutput $log -RedirectStandardError ($log -replace '\.log$','.err.log') | Out-Null
  $deadline = (Get-Date).AddSeconds(180)
  while ((Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 500
    if (Test-AdminHealthy) { break }
  }
}

if (-not (Test-AdminHealthy)) {
  Write-Error "[open-admin] Admin Console did not become healthy at $adminUrl. See $root/.run/open-admin-start.log and .run/admin-console.err.log"
  exit 1
}

Write-Host "[open-admin] Admin Console ready: $adminUrl"
Write-Host "[open-admin] First time? Open '快速上手' in the left sidebar."
if (-not $NoBrowser) {
  Start-Process $adminUrl
}
