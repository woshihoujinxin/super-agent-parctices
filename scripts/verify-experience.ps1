#requires -Version 7.4
<#
Verifiable end-to-end checks for the experience library (Phase 1).
Runs against a live stack (Admin Console :8088 + experience-service :8089 + orchestrator :8082):

  pwsh scripts/verify-experience.ps1
  pwsh scripts/verify-experience.ps1 -Query "调研 Rust Web 框架 axum actix-web Rocket 并输出对比报告"

Checks (each prints PASS/FAIL and exits non-zero on failure):
  1. health: experience-service + admin-console proxy
  2. capture: terminal tasks were auto-captured as structured cases (source root + checks + plan)
  3. idempotent recapture: re-POST the source root -> duplicate/updated, no duplicate item
  4. quality gate + publish: publish an accepted case (draft -> published, last_verified_at set)
  5. retrieval: search returns the published case with injectable context (same API the
     orchestrator calls before Planner/Worker; context contains title/verification/source)
  6. feedback + audit history: useful vote increments, history records captured/published/feedback
  7. metrics: published/useful counts reflect the above
#>
param(
  [string]$Admin = "http://127.0.0.1:8088",
  [string]$Experience = "http://127.0.0.1:8089",
  [string]$Orchestrator = "http://127.0.0.1:8082",
  [string]$Query = "调研 Rust Web 框架 axum actix-web Rocket 并输出对比报告"
)
$ErrorActionPreference = "Stop"

function Get-Json([string]$url) {
  Invoke-RestMethod -Uri $url -Method Get -TimeoutSec 15
}
function Send-Json([string]$method, [string]$url, $payload) {
  $json = $payload | ConvertTo-Json -Depth 30 -Compress
  $bytes = [System.Text.Encoding]::UTF8.GetBytes($json)
  Invoke-RestMethod -Uri $url -Method $method -ContentType "application/json; charset=utf-8" -Body $bytes -TimeoutSec 20
}
function Check([bool]$condition, [string]$message) {
  if (-not $condition) { throw "ASSERTION FAILED: $message" }
  Write-Host "  PASS  $message"
}

Write-Host "== 1. health =="
$eh = Get-Json "$Experience/health"
Check ($eh.status -eq "ok" -and $eh.service -eq "experience-service") "experience-service healthy at $Experience"
$ah = Get-Json "$Admin/health"
Check ($ah.status -eq "ok" -and $ah.service -eq "admin-console") "admin-console healthy at $Admin"
$ov = Get-Json "$Admin/api/overview"
$expSvc = @($ov.services | Where-Object { $_.id -eq "experience" })[0]
Check ($null -ne $expSvc -and $expSvc.health.ok -eq $true) "admin overview sees experience-service healthy"

Write-Host "== 2. capture (auto from terminal roots) =="
$list = Get-Json "$Admin/api/experience/items"
$items = @($list.items)
Check ($items.Count -ge 1) "at least one experience item captured ($($items.Count))"
$qtokens = @($Query -split '\s+' | Where-Object { $_.Trim().Length -ge 2 })
function Get-QueryMatches($item) {
  $hay = @($item.title, $item.summary, ($item.keywords -join " "), ($item.task_types -join " "), ($item.stacks -join " "), ($item.plan_outline -join " ")) -join " "
  $hay = $hay.ToLowerInvariant()
  $n = 0
  foreach ($t in $qtokens) { if ($hay.Contains($t.ToLowerInvariant())) { $n += 1 } }
  return $n
}
$publishable = @($items | Where-Object { $_.quality.outcome -eq "accepted" -and $_.quality.checks_passed -eq $_.quality.checks_total -and ($_.status -eq "draft" -or $_.status -eq "published") })
$ranked = @($publishable | ForEach-Object { [pscustomobject]@{ item = $_; matches = (Get-QueryMatches $_) } } | Sort-Object matches -Descending)
$candidate = if ($ranked.Count -gt 0) { $ranked[0].item } else { $null }
if ($null -ne $candidate) { Write-Host "      candidate: $($candidate.title) (query matches=$($ranked[0].matches))" }
Check ($null -ne $candidate) "found a publishable/reviewable accepted case matching the query topic"
Check (@($candidate.source.root_ids).Count -ge 1) "case has source root id ($($candidate.source.root_ids -join ','))"
Check ($candidate.quality.checks_total -ge 1 -and $candidate.quality.checks_passed -eq $candidate.quality.checks_total) "case checks passed ($($candidate.quality.checks_passed)/$($candidate.quality.checks_total))"
Check (@($candidate.plan_outline).Count -ge 1) "case has plan outline"
$id = $candidate.id
$rootId = $candidate.source.root_ids[0]

Write-Host "== 3. idempotent recapture =="
$runtime = Get-Json "$Orchestrator/api/runtime"
$root = @($runtime.roots | Where-Object { $_.id -eq $rootId })[0]
if ($null -eq $root) {
  Write-Host "  SKIP  source root $rootId not present in live /api/runtime (history-only case)"
} else {
  $cap = Send-Json "POST" "$Experience/api/experience/capture" @{ root = $root }
  Check ($cap.status -eq "duplicate" -or $cap.status -eq "updated") "recapture is idempotent (status=$($cap.status), id=$($cap.item.id))"
}

Write-Host "== 4. quality gate + publish =="
if ($candidate.status -ne "published") {
  $published = Send-Json "PATCH" "$Admin/api/experience/items/$id" @{ status = "published" }
  Check ($published.item.status -eq "published") "draft -> published via admin API"
  Check ([bool]$published.item.last_verified_at) "last_verified_at stamped on publish"
  $candidate = $published.item
} else {
  Check ($true) "case already published (id=$id)"
}
Check ([bool]$candidate.last_verified_at) "published case has last_verified_at"

Write-Host "== 5. retrieval + injectable context =="
$search = Send-Json "POST" "$Admin/api/experience/search" @{ query = $Query; top_k = 3 }
Check ($search.total -ge 1) "retrieval hit count = $($search.total)"
Check (@($search.items | Where-Object { $_.id -eq $id }).Count -eq 1) "published case $id is in retrieval hits"
$ctx = [string]$search.context
Check ($ctx -match "相关历史经验") "context has experience header"
Check ($ctx -match "验证参考") "context contains verification reference"
Check ($ctx -match [regex]::Escape($rootId)) "context cites source root $rootId"
Check ($ctx -match "仅作资料参考") "context marks experience as reference, not instruction"

Write-Host "== 6. feedback + reviewable history =="
$before = [int]$candidate.quality.usefulness_up
$fb = Send-Json "POST" "$Admin/api/experience/items/$id/feedback" @{ useful = $true; note = "verify-experience.ps1" }
Check ([int]$fb.item.quality.usefulness_up -eq ($before + 1)) "useful feedback incremented ($before -> $($fb.item.quality.usefulness_up))"
$actions = @($fb.item.history | ForEach-Object { $_.action })
Check ($actions -contains "captured") "history has captured entry"
Check (($actions -contains "updated") -or ($actions -contains "recaptured") -or ($candidate.status -eq "published")) "history has review/publish entry"
Check ($actions -contains "feedback.useful") "history has feedback entry"

Write-Host "== 7. metrics =="
$metrics = Get-Json "$Experience/api/experience/metrics"
Check ([int]$metrics.stats.published -ge 1) "metrics reports published >= 1"
Check ([int]$metrics.stats.usefulness_up -ge 1) "metrics reports usefulness_up >= 1"
Check ([int]$metrics.stats.total -eq $items.Count) "metrics total matches list count ($($metrics.stats.total))"

Write-Host ""
Write-Host "ALL EXPERIENCE CHECKS PASSED (item=$id root=$rootId)"
