# Bulk-import human members from a CSV file (columns: name,title) via im-service.
#   pwsh scripts/import-people.ps1 -Csv scripts/examples/people.csv
#   pwsh scripts/import-people.ps1 -Csv .\people.csv -BaseUrl http://127.0.0.1:8081
param(
  [Parameter(Mandatory = $true)][string]$Csv,
  [string]$BaseUrl = "http://127.0.0.1:8081"
)

$ErrorActionPreference = "Stop"
if (-not (Test-Path $Csv)) { throw "CSV file not found: $Csv" }

$rows = @(Import-Csv -Path $Csv -Encoding UTF8 | ForEach-Object {
  $name = if ($null -ne $_.name) { "$($_.name)".Trim() } else { "" }
  $title = if ($null -ne $_.title) { "$($_.title)".Trim() } else { "" }
  if ($name -or $title) { @{ name = $name; title = $title } }
})
if ($rows.Count -eq 0) {
  Write-Host "[import-people] no rows found in $Csv"
  exit 0
}

$json = @{ users = $rows } | ConvertTo-Json -Depth 5 -Compress
$bytes = [System.Text.Encoding]::UTF8.GetBytes($json)
try {
  $resp = Invoke-RestMethod -Method Post -Uri "$($BaseUrl.TrimEnd('/'))/api/users/import" `
    -ContentType "application/json; charset=utf-8" -Body $bytes -TimeoutSec 30
} catch {
  Write-Error "[import-people] request failed: $($_.Exception.Message)"
  exit 1
}

Write-Host "[import-people] created $($resp.created.Count) member(s)"
foreach ($u in @($resp.created)) { Write-Host "  + $($u.name) ($($u.title)) -> $($u.id)" }
if (@($resp.skipped).Count -gt 0) {
  Write-Host "[import-people] skipped $(@($resp.skipped).Count) row(s)"
  foreach ($s in @($resp.skipped)) { Write-Host "  - $($s.name): $($s.error)" }
}
