#requires -Version 7
<#
End-to-end API smoke test for orchestration / deterministic ACP path.
Run against a deterministic stack (mock ACP agent through the real
acp-gateway -> acp-bridge -> ACP stdio path; no model calls):
  pwsh scripts/start-all.ps1 -Engine v2 -Fresh -Deterministic -DataRoot .run/test-data/e2e
  pwsh scripts/e2e-smoke.ps1 -DataRoot .run/test-data/e2e
The real opencode ACP planner + worker path is verified by scripts/verify-opencode.ps1.

Covers:
  1. health of all 7 services + web client assets + /api/agents (acp:mock only, agent/v1)
  2. bootstrap seed data
  3. reply intent (small talk answered directly, no task)
  4. confirm intent (vague request asks one clarifying question)
  5. plan intent: research request -> DAG work card -> ACP worker execution ->
     delivery card with downloadable artifacts (auto acceptance)
  6. human acceptance: pending -> reject -> rework artifact (new digest) -> accept
  7. group chat: plain message does not trigger; @mention triggers a task
  8. group conversation creation API
  9. WhatsApp/WS realtime check is run separately by scripts/ws-check.mjs
#>
param(
  [string]$DataRoot = ""
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$dataRootPrefix = if ($DataRoot) {
  if ([System.IO.Path]::IsPathRooted($DataRoot)) { $DataRoot } else { Join-Path $root $DataRoot }
} else { $root }

$IM = "http://127.0.0.1:8081"
$ORCH = "http://127.0.0.1:8082"
$GATEWAY = "http://127.0.0.1:8085"
$BRIDGE = "http://127.0.0.1:8086"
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
    @{ name = "acp-gateway"; url = "$GATEWAY/health" },
    @{ name = "acp-bridge"; url = "$BRIDGE/health" },
    @{ name = "artifact-service"; url = "$ART/health" },
    @{ name = "workitem-service"; url = "http://127.0.0.1:8087/health" },
    @{ name = "experience-service"; url = "http://127.0.0.1:8089/health" }
  )) {
  try {
    $h = Get-Json $svc.url
  } catch {
    throw "service $($svc.name) is not reachable at $($svc.url); run: pwsh scripts/start-all.ps1"
  }
  Check ($h.status -eq "ok" -and $h.service -eq $svc.name) "health $($svc.name)"
}
$agents = Get-Json "$ORCH/api/agents"
Check ($agents.spi -eq "agent/v1" -and $agents.default_agent -eq "acp:mock") "Agent SPI (agent/v1) defaults to acp:mock in deterministic mode"
Check (@($agents.agents).Count -eq 1 -and $agents.agents[0].id -eq "acp:mock" -and $agents.agents[0].kind -eq "acp" -and $agents.agents[0].agent -eq "mock") "only acp:mock ACP Agent registered (no local driver)"
Check (@($agents.fallbacks).Count -eq 0 -and $agents.agents[0].health.ok -eq $true) "acp:mock Agent healthy, no fallback chain"
Check (@($agents.definitions | Where-Object { $_.role -eq "planner" -and $_.runtime -eq "acp:mock" -and $_.agent -eq "mock" -and $_.shared_context -eq $true }).Count -eq 1) "planner is a first-class Agent definition with shared context"
Check (@($agents.definitions | Where-Object { $_.role -eq "worker" -and $_.runtime -eq "acp:mock" -and $_.agent -eq "mock" -and $_.shared_context -eq $true }).Count -eq 1) "worker is a first-class Agent definition over the same Agent pool"
$bridgeAgents = Get-Json "$BRIDGE/api/agents"
Check (@($bridgeAgents.agents | Where-Object { $_.id -eq "mock" -and $_.available -eq $true }).Count -eq 1) "acp-bridge exposes available mock ACP adapter"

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
Check ($root.plan_source -eq "acp:mock" -and $root.plan_rationale -match "mock ACP planner") "planner provenance + rationale recorded on root"
$draftNode = @($root.nodes | Where-Object { $_.key -eq "draft" })[0]
Check ($draftNode.instruction -match "delivery-report.md") "planner wrote concrete worker instruction for draft node"
Check ($draftNode.result.trace.Count -ge 2 -and $draftNode.result.trace[0].tool -eq "write_file") "worker executed tool steps and recorded trace"
$finalWork = Wait-For "final work card state" {
  $new = Skip $before (Get-Messages "c_agent")
  $new | Where-Object { $_.card -and $_.card.type -eq "work" -and $_.card.root_id -eq $rootId -and $_.card.state -eq "closed" }
}
Check (@($finalWork.card.nodes | Where-Object { $_.status -eq "done" }).Count -eq 4) "work card updated to closed with all nodes done"
Check ($finalWork.card.plan_source -eq "acp:mock") "work card carries planner source"
$draftCard = @($finalWork.card.nodes | Where-Object { $_.key -eq "draft" })[0]
Check ($draftCard.tool_steps -ge 2 -and $draftCard.trace[0].tool -eq "write_file") "work card exposes worker tool_steps and trace"

Write-Host "== 5b. workitem component (工单 + blocks DAG) =="
$tickets = Get-Json "$IM/api/roots/$rootId/tickets"
Check ($tickets.root.kind -eq "root" -and $tickets.root.code -match '^WO-\d{4}$') "workitem root ticket created with code"
Check ($tickets.root.root_state -eq "closed" -and $tickets.root.acceptance_state -eq "accepted") "root ticket reflects closed/accepted workflow state"
Check (@($tickets.items).Count -eq 4 -and @($tickets.items | Where-Object { $_.kind -eq "task" -and $_.status -eq "done" }).Count -eq 4) "4 task tickets created 1:1 with DAG nodes and all done"
Check (@($tickets.items | Where-Object { $_.code -notmatch '^WO-\d{4}$' }).Count -eq 0) "every task ticket has a WO code"
$parentCount = @($tickets.relations | Where-Object { $_.kind -eq "parent" }).Count
$blockCount = @($tickets.relations | Where-Object { $_.kind -eq "blocks" }).Count
Check ($parentCount -eq 4 -and $blockCount -eq 3) "relations: 4 parent edges + 3 blocks edges derive the DAG"
$collTicket = @($tickets.items | Where-Object { $_.node_key -eq "collect" })[0]
$compTicket = @($tickets.items | Where-Object { $_.node_key -eq "compare" })[0]
$draftTicket = @($tickets.items | Where-Object { $_.node_key -eq "draft" })[0]
$verifyTicket = @($tickets.items | Where-Object { $_.node_key -eq "verify" })[0]
$blockEdges = @($tickets.relations | Where-Object { $_.kind -eq "blocks" } | ForEach-Object { "$($_.from_id)->$($_.to_id)" })
Check (($blockEdges -contains "$($collTicket.id)->$($draftTicket.id)") -and ($blockEdges -contains "$($compTicket.id)->$($draftTicket.id)") -and ($blockEdges -contains "$($draftTicket.id)->$($verifyTicket.id)")) "blocks edges match collect/compare -> draft -> verify"
Check ((@($draftTicket.blocks) -contains $collTicket.id) -and (@($draftTicket.blocks) -contains $compTicket.id) -and (@($verifyTicket.blocks) -contains $draftTicket.id)) "tickets carry blocks predecessors"
Check (@($tickets.ready_ids).Count -eq 0) "no ready task tickets remain after completion"
Check ($finalWork.card.ticket_code -eq $tickets.root.code -and $draftCard.ticket_code -eq $draftTicket.code) "work card carries root and per-node ticket codes"
Check ($tickets.root.result_summary -eq $null -and $draftTicket.result_summary -ne $null) "task tickets store worker result summaries"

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
$humanTickets = Get-Json "$ORCH/api/roots/$humanRoot/tickets"
Check ($humanTickets.root.root_state -eq "closed" -and $humanTickets.root.acceptance_state -eq "accepted") "root ticket reflects human acceptance"
Check (@($humanTickets.items | Where-Object { $_.status -eq "done" }).Count -eq @($humanTickets.items).Count) "all task tickets done after human acceptance"
Check ($humanTickets.root.revision_note -match "风险说明") "root ticket keeps the rejection revision note"
Check (@($humanTickets.items | Where-Object { $_.last_error -ne $null }).Count -eq 0) "no task ticket is left in a failed/error state"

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

Write-Host "== 9. shared context board =="
$ctx = Get-Json "$ORCH/api/contexts/c_agent"
$ctxKinds = @($ctx.entries | ForEach-Object { $_.kind })
Check ($ctxKinds -contains "request" -and $ctxKinds -contains "plan" -and $ctxKinds -contains "node_result") "conversation context board records request + plan + node_result"
Check (@($ctx.entries | Where-Object { $_.author -like "planner:*" }).Count -ge 1 -and @($ctx.entries | Where-Object { $_.author -like "worker:*" }).Count -ge 1) "conversation context board records planner and worker authors"
Check ($ctxKinds -contains "rejection" -and $ctxKinds -contains "acceptance") "conversation context board records human rejection and acceptance"
$rootWithContext = Get-Json "$ORCH/api/roots/$humanRoot"
$rootKinds = @($rootWithContext.shared_context | ForEach-Object { $_.kind })
Check ($rootKinds -contains "plan" -and $rootKinds -contains "node_result" -and $rootKinds -contains "rejection" -and $rootKinds -contains "acceptance") "root shared_context snapshot records plan, worker results, rejection and acceptance"
$agentBoardPath = Join-Path $dataRootPrefix "projects/acp-gateway/artifacts/workspaces/$humanRoot/AGENT_CONTEXT.md"
Check (Test-Path $agentBoardPath) "gateway materialized AGENT_CONTEXT.md in the shared workspace"
$agentBoardText = Get-Content $agentBoardPath -Raw -Encoding UTF8
Check ($agentBoardText -match "# AGENT_CONTEXT" -and $agentBoardText -match "Shared context" -and $agentBoardText -match "worker:") "AGENT_CONTEXT.md carries shared context entries injected for agents"

Write-Host "== 10. event log =="
$eventsPath = Join-Path $dataRootPrefix "projects/agent-orchestrator/artifacts/data/events.jsonl"
Check (Test-Path $eventsPath) "orchestrator append-only events log exists"
$eventText = Get-Content $eventsPath -Raw
Check ($eventText -match "root\.created" -and $eventText -match "acceptance\.rejected" -and $eventText -match "acceptance\.accepted") "event log records lifecycle transitions"
Check ($eventText -match '"kind":"plan\.decided"' -and $eventText -match '"source":"acp:mock"') "event log records ACP planner decisions"
$wiEventsPath = Join-Path $dataRootPrefix "projects/workitem-service/artifacts/data/events.jsonl"
Check (Test-Path $wiEventsPath) "workitem component audit log exists"
$wiEvents = Get-Content $wiEventsPath -Raw -Encoding UTF8
Check ($wiEvents -match "workitem\.created" -and $wiEvents -match "relation\.created" -and $wiEvents -match "execution\.updated" -and $wiEvents -match "root\.state_changed") "workitem events cover creation, relations, execution and root state"

Write-Host ""
Write-Host "E2E API smoke passed. Roots: $($rootId), $humanRoot, $($groupDelivery.card.root_id)"
