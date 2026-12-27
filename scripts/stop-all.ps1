# Stops services started by scripts/start-all.ps1.
param([switch]$Quiet)
$root = Split-Path -Parent $PSScriptRoot
# Stop locally deployed app processes recorded by the gateway (detached children)
# before the gateway itself goes away.
try {
  $deps = (Invoke-RestMethod http://127.0.0.1:8085/api/deployments -TimeoutSec 2).deployments
  foreach ($dep in @($deps)) {
    if ($dep -and $dep.root_id) {
      try {
        Invoke-RestMethod -Method Post "http://127.0.0.1:8085/api/deployments/$($dep.root_id)/stop" -TimeoutSec 3 | Out-Null
        if (-not $Quiet) { Write-Host "[stop-all] stopped deployment $($dep.name) for $($dep.root_id)" }
      } catch { }
    }
  }
} catch { }
$pidFile = Join-Path $root ".run/pids.json"
if (Test-Path $pidFile) {
  $entries = Get-Content $pidFile -Raw | ConvertFrom-Json
  foreach ($entry in @($entries)) {
    $proc = Get-Process -Id $entry.pid -ErrorAction SilentlyContinue
    if ($proc) {
      Stop-Process -Id $entry.pid -Force
      if (-not $Quiet) { Write-Host "[stop-all] stopped $($entry.name) (pid $($entry.pid))" }
    }
  }
  Remove-Item $pidFile -Force -ErrorAction SilentlyContinue
}
