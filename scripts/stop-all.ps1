# Stops services started by scripts/start-all.ps1.
param([switch]$Quiet)
$root = Split-Path -Parent $PSScriptRoot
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
