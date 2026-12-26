param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^[a-z][a-z0-9-]*$')]
    [string]$Name
)

$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
$template = Join-Path $root 'templates/subproject'
$target = Join-Path $root "projects/$Name"

if (Test-Path $target) {
    throw "Subproject already exists: $target"
}

Copy-Item -Recurse $template $target

Get-ChildItem $target -Recurse -File | ForEach-Object {
    $content = Get-Content -Raw -LiteralPath $_.FullName
    $content = $content.Replace('{{name}}', $Name)
    Set-Content -LiteralPath $_.FullName -Value $content -NoNewline -Encoding utf8
}

Write-Host "Created subproject: projects/$Name"
Write-Host "Run: cargo run -p $Name"
