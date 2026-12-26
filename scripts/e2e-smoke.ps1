#requires -Version 7
<#
End-to-end API smoke test against a running stack (pwsh scripts/start-all.ps1 -Fresh).

Covers:
  1. health of all 4 services + web client assets
  2. bootstrap seed data
  3. reply intent (small talk answered directly, no task)
  4. confirm intent (vague request asks one clarifying question)
  5. plan intent: research request -> DAG work card -> worker execution ->
     delivery card with downloadable artifacts (auto acceptance)
  6. human acceptance: pending -> reject -> rework artifact (new digest) -> accept
  7. group chat: plain message does not trigger; @mention triggers a task
  8. group conversation creation API
  9. WhatsApp/WS realtime check is run separately by scripts/ws-check.mjs
#>
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$IM = "http://127.0.0.1:8081"
$ORCH = "http://127.0.0.1:8082"
$RT = "http://127.0.0.1:8083"
$ART = "http://127.0.0.1:8084"

function Get-Json([string]$url) {
  Invoke-RestMethod -Uri $url -Method Get -TimeoutSec 10
}

function Post-Json([string]$url, $payload) {
  $json = $payload | ConvertTo-Json -Depth 20 -Compress
  $bytes = [System.Text.Encoding]::UTF8.GetBytes($json)
  Invoke-RestMethod -Uri $url -Method Post -ContentType "application/json; charset=utf-8" -Body $bytes -TimeoutSec 40
}

function Get-Messages([string]$convId) {
  @((Get-Json "$IM/api/conversations/$convId/messages").messages)
}

function Send-Message([string]$convId, [string]$text) {
  Post-Json "$IM/api/conversations/$convId/messages" @{ sender_id = "u_me"; content = $text }
}

function Wait-For([string]$desc, [scriptblock]$probe, [int]$timeoutSec = 45) {
  $deadline = (Get-Date).AddSeconds($timeoutSec)
  while ((Get-Date) -lt $deadline) {
    $result = & $probe
    if ($null -ne $result -and @($result).Count -gt 0) { return @($result)[0] }
    Start-Sleep -Milliseconds 300
  }
  throw "TIMEOUT waiting for: $desc"
}

function Check($condition, [string]$message) {
  if (-not $condition) { throw "ASSERTION FAILED: $message" }
  Write-Host "  PASS  $message"
}

function Skip {
  param([int]$n, $items)
  @($items | Select-Object -Skip $n)
}

Write-Host "== 1. health =="
foreach ($svc in @(
    @{ name = "im-service"; url = "$IM/health" },
    @{ name = "agent-orchestrator"; url = "$ORCH/health" },
    @{ name = "agent-runtime"; url = "$RT/health" },
    @{ name = "artifact-service"; url = "$ART/health" }
  )) {
  try {
    $h = Get-Json $svc.url
  } catch {
    throw "service $($svc.name) is not reachable at $($svc.url); run: pwsh scripts/start-all.ps1"
  }
  Check ($h.status -eq "ok" -and $h.service -eq $svc.name) "health $($svc.name)"
}

Write-Host "== 2. bootstrap + web client =="
$boot = Get-Json "$IM/api/bootstrap"
Check ($boot.me -eq "u_me") "bootstrap returns me=u_me"
$agentUser = @($boot.users | Where-Object { $_.id -eq "u_agent" })[0]
Check ($null -ne $agentUser -and $agentUser.name -eq "超级助手") "agent user seeded"
Check (@($boot.conversations).Count -ge 3) "seeded conversations >= 3"
$index = Invoke-WebRequest -Uri "$IM/" -UseBasicParsing -TimeoutSec 10
Check ($index.Content -match "Super Agent IM") "web client HTML served at /"
$js = Invoke-WebRequest -Uri "$IM/app.js" -UseBasicParsing -TimeoutSec 10
Check ($js.Content -match "/api/bootstrap") "web client JS served at /app.js"

Write-Host "== 3. reply intent =="
$before = (Get-Messages "c_agent").Count
Send-Message "c_agent" "你好" | Out-Null
$reply = Wait-For "reply to greeting" {
  $new = Skip $before (Get-Messages "c_agent")
  $new | Where-Object { $_.sender_kind -eq "agent" -and -not $_.card -and $_.content -match "直接告诉我你要完成什么" }
}
Check ($reply.sender_id -eq "u_agent") "greeting answered by agent without a task card"

Write-Host "== 4. confirm intent =="
$before = (Get-Messages "c_agent").Count
Send-Message "c_agent" "帮我处理一下" | Out-Null
$confirm = Wait-For "confirm card" {
  $new = Skip $before (Get-Messages "c_agent")
  $new | Where-Object { $_.card -and $_.card.type -eq "confirm" }
}
Check (@($confirm.card.hints).Count -ge 2) "vague request returns confirm card with hints"

Write-Host "== 5. plan intent: research DAG -> delivery (auto acceptance) =="
$before = (Get-Messages "c_agent").Count
Send-Message "c_agent" "帮我调研 Rust Web 框架并输出对比报告" | Out-Null
$work = Wait-For "work card" {
  $new = Skip $before (Get-Messages "c_agent")
  $new | Where-Object { $_.card -and $_.card.type -eq "work" }
}
$rootId = $work.card.root_id
Check ($work.card.nodes.Count -eq 4) "research plan has 4 DAG nodes"
Check ($work.card.acceptance_policy -eq "auto") "default acceptance policy is auto"

$deliveryMsg = Wait-For "research delivery bundle" {
  $new = Skip $before (Get-Messages "c_agent")
  $new | Where-Object { $_.card -and $_.card.type -eq "delivery" -and $_.card.root_id -eq $rootId -and $_.card.acceptance.state -eq "accepted" }
} 60
$d = $deliveryMsg.card
Check ($d.acceptance.state -eq "accepted") "auto acceptance closes delivery"
Check (@($d.artifacts).Count -ge 2) "delivery exposes >= 2 artifacts"
$names = @($d.artifacts | ForEach-Object { $_.name })
Check (($names -contains "delivery-report.md") -and ($names -contains "delivery-manifest.json")) "report + manifest artifacts present"
$reportArt = @($d.artifacts | Where-Object { $_.name -eq "delivery-report.md" })[0]
$report = Invoke-WebRequest -Uri $reportArt.url -UseBasicParsing -TimeoutSec 10
Check ($report.Content -match "Rust") "report artifact downloadable and on-topic"
$manifestArt = @($d.artifacts | Where-Object { $_.name -eq "delivery-manifest.json" })[0]
$manifest = Invoke-WebRequest -Uri $manifestArt.url -UseBasicParsing -TimeoutSec 10
Check ($manifest.Content -match '"root_id"') "manifest artifact downloadable and valid"
$root = Get-Json "$ORCH/api/roots/$rootId"
Check ($root.state -eq "closed" -and $root.acceptance_state -eq "accepted") "root closed with auto acceptance"
Check (@($root.nodes | Where-Object { $_.status -eq "done" }).Count -eq 4) "all 4 nodes done"
$finalWork = Wait-For "final work card state" {
  $new = Skip $before (Get-Messages "c_agent")
  $new | Where-Object { $_.card -and $_.card.type -eq "work" -and $_.card.root_id -eq $rootId -and $_.card.state -eq "closed" }
}
Check (@($finalWork.card.nodes | Where-Object { $_.status -eq "done" }).Count -eq 4) "work card updated to closed with all nodes done"

Write-Host "== 6. human acceptance: reject -> rework -> accept =="
$before = (Get-Messages "c_agent").Count
Send-Message "c_agent" "人工验收：整理一份项目周报模板" | Out-Null
$verifyMsg = Wait-For "pending human verification delivery" {
  $new = Skip $before (Get-Messages "c_agent")
  $new | Where-Object { $_.card -and $_.card.type -eq "delivery" -and $_.card.acceptance.state -eq "pending" }
} 60
$humanRoot = $verifyMsg.card.root_id
Check ($verifyMsg.card.acceptance.policy -eq "human") "human acceptance policy honored"
$rootState = Get-Json "$ORCH/api/roots/$humanRoot"
Check ($rootState.state -eq "verifying") "root stays in verifying while waiting for human"
$origReportDigest = (@($verifyMsg.card.artifacts | Where-Object { $_.name -eq "delivery-report.md" })[0]).digest

$rejectRes = Post-Json "$IM/api/agent/actions" @{
  root_work_item_id = $humanRoot
  action = "reject"
  user_id = "u_me"
  user_name = "你"
  text = "请补充风险说明与下一步行动，并标注修订版本"
}
Check ($rejectRes.ok) "reject action accepted"

$verifyMsg2 = Wait-For "reworked delivery pending again" {
  $new = Skip $before (Get-Messages "c_agent")
  $new | Where-Object {
    $_.card -and $_.card.type -eq "delivery" -and $_.card.root_id -eq $humanRoot -and
    $_.card.acceptance.state -eq "pending" -and $_.card.summary -match "已按驳回意见修订"
  }
} 60
$newReportArt = @($verifyMsg2.card.artifacts | Where-Object { $_.name -eq "delivery-report.md" })[0]
$newReport = Invoke-WebRequest -Uri $newReportArt.url -UseBasicParsing -TimeoutSec 10
Check ($newReport.Content -match "针对上一轮驳回意见的修订") "reworked artifact includes the revision note"
Check ($newReport.Content -match "风险说明") "reworked artifact reflects rejection feedback"
Check ($newReportArt.digest -ne $origReportDigest) "reworked artifact has a new SHA-256 digest"

$acceptRes = Post-Json "$IM/api/agent/actions" @{
  root_work_item_id = $humanRoot
  action = "accept"
  user_id = "u_me"
  user_name = "你"
  text = $null
}
Check ($acceptRes.ok) "accept action accepted"
$acceptedMsg = Wait-For "accepted delivery message" {
  $new = Skip $before (Get-Messages "c_agent")
  $new | Where-Object {
    $_.card -and $_.card.type -eq "delivery" -and $_.card.root_id -eq $humanRoot -and $_.card.acceptance.state -eq "accepted"
  }
} 30
Check ($acceptedMsg.card.acceptance.by -match "user:") "acceptance recorded with user identity"
$rootAfter = Get-Json "$ORCH/api/roots/$humanRoot"
Check ($rootAfter.state -eq "closed" -and $rootAfter.acceptance_state -eq "accepted") "human-accepted delivery is closed"
Check ($rootAfter.revision_note -match "风险说明") "revision note recorded on root"

Write-Host "== 7. group chat: plain message vs @mention =="
$rootsBefore = @((Get-Json "$ORCH/api/roots").roots).Count
$before = (Get-Messages "c_group").Count
Send-Message "c_group" "大家中午好" | Out-Null
Start-Sleep -Milliseconds 1500
$plainNew = Skip $before (Get-Messages "c_group")
Check (@($plainNew | Where-Object { $_.sender_kind -eq "agent" }).Count -eq 0) "plain group message does not trigger agent"
Check (@((Get-Json "$ORCH/api/roots").roots).Count -eq $rootsBefore) "plain group message creates no root"

$before = (Get-Messages "c_group").Count
Send-Message "c_group" "@超级助手 帮我设计一个待办事项 API 并给出实现步骤" | Out-Null
$groupDelivery = Wait-For "group-triggered delivery" {
  $new = Skip $before (Get-Messages "c_group")
  $new | Where-Object { $_.card -and $_.card.type -eq "delivery" -and $_.card.acceptance.state -eq "accepted" }
} 60
Check ($groupDelivery.card.node_count -eq 4) "code plan created in group has 4 nodes"
$groupRoot = Get-Json "$ORCH/api/roots/$($groupDelivery.card.root_id)"
Check ($groupRoot.conversation_kind -eq "group" -and $groupRoot.requester_id -eq "u_me") "group task attributed to requester"
Check (@($groupRoot.nodes | ForEach-Object { $_.key }) -join "," -eq "design,build,test,doc") "code plan nodes are design,build,test,doc"

Write-Host "== 8. create group conversation =="
$newGroup = Post-Json "$IM/api/conversations" @{
  kind = "group"
  title = "验收小组"
  member_ids = @("u_lin", "u_chen", "u_agent")
}
Check ($newGroup.kind -eq "group" -and ($newGroup.member_ids -contains "u_me") -and ($newGroup.member_ids -contains "u_agent")) "group conversation created with agent+humans"
$dedupe = Post-Json "$IM/api/conversations" @{ kind = "direct"; title = ""; member_ids = @("u_agent") }
Check ($dedupe.id -eq "c_agent") "direct conversation deduplicated"

Write-Host "== 9. event log =="
$eventsPath = "projects/agent-orchestrator/artifacts/data/events.jsonl"
Check (Test-Path $eventsPath) "orchestrator append-only events log exists"
$eventText = Get-Content $eventsPath -Raw
Check ($eventText -match "root\.created" -and $eventText -match "acceptance\.rejected" -and $eventText -match "acceptance\.accepted") "event log records lifecycle transitions"

Write-Host ""
Write-Host "E2E API smoke passed. Roots: $($rootId), $humanRoot, $($groupDelivery.card.root_id)"
