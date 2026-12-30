# Stops services started by scripts/start-v3.ps1.
param([switch]$Quiet)
$root = Split-Path -Parent $PSScriptRoot
$pidFile = Join-Path $root ".run/v3-pids.json"
if (Test-Path $pidFile) {
  try {
    $entries = Get-Content $pidFile -Raw | ConvertFrom-Json
    foreach ($entry in @($entries)) {
      $proc = Get-Process -Id $entry.pid -ErrorAction SilentlyContinue
      if ($proc) {
        Stop-Process -Id $entry.pid -Force
        if (-not $Quiet) { Write-Host "[stop-v3] stopped $($entry.name) (pid $($entry.pid))" }
      }
    }
  } catch { }
  Remove-Item $pidFile -Force -ErrorAction SilentlyContinue
}
# Fallback: stop stale v3 binaries if pid file was lost.
if (-not $Quiet) {
  Get-Process | Where-Object { $_.ProcessName -in @("context-service", "agent-v3") } | ForEach-Object {
    try { Stop-Process -Id $_.Id -Force; Write-Host "[stop-v3] stopped $($_.ProcessName) $($_.Id)" } catch { }
  }
}
