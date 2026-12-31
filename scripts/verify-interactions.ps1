#requires -Version 7
<#
Interaction matrix E2E on a deterministic, fresh stack:
  三种交互模式   : reply / confirm / plan
  三种会话场景   : Agent 单聊 / 含 Agent 群聊 @触发 / 普通会话不触发
  三种验收模式   : auto / rule / human
  三种人工交互状态: pending（待验收）→ rejected（驳回返工中）→ accepted（已接受）
  三种人工动作   : accept / reject / cancel
Uses StepDelayMs=600 so the short rejected/rework window is reliably observable.

Usage: pwsh scripts/verify-interactions.ps1 [-NoBuild]
#>
param(
  [switch]$NoBuild,
  [int]$StepDelayMs = 600
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

if (-not $NoBuild) {
  cargo build --workspace
  if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}

& (Join-Path $PSScriptRoot "stop-all.ps1") -Quiet
$code = 1
try {
  & (Join-Path $PSScriptRoot "start-all.ps1") -Engine v2 -Fresh -NoBuild -Deterministic -StepDelayMs $StepDelayMs -DataRoot ".run/test-data/verify-interactions"
  node scripts/interactions-e2e.mjs
  $code = $LASTEXITCODE
} finally {
  & (Join-Path $PSScriptRoot "stop-all.ps1") -Quiet
}
if ($code -ne 0) { exit $code }
Write-Host "[verify-interactions] interaction matrix E2E passed"
