# Build the Super Agent Mattermost plugin bundle (server: linux-amd64; webapp: no-build plain JS).
# Usage: pwsh -File projects/mattermost-plugin/code/build.ps1 [-Deploy]
param(
  [switch]$Deploy,
  [string]$PluginsDir = ""
)

$ErrorActionPreference = "Stop"
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = Resolve-Path (Join-Path $here "..\..\..")
$serverDir = Join-Path $here "server"
$webappSrc = Join-Path $here "webapp\src\index.js"
$webappDist = Join-Path $here "webapp\dist"
$distRoot = Join-Path $here "dist"
$pkg = Join-Path $distRoot "com.superagent.mattermost"

New-Item -ItemType Directory -Force -Path $webappDist | Out-Null
Copy-Item $webappSrc (Join-Path $webappDist "main.js") -Force
node --check (Join-Path $webappDist "main.js")
if ($LASTEXITCODE -ne 0) { throw "webapp main.js syntax check failed" }

# Copy promoted deliverable renderer packages into server/renderers so `go:embed` ships them as built-ins.
$renderersDir = Join-Path $serverDir "renderers"
New-Item -ItemType Directory -Force -Path $renderersDir | Out-Null
Get-ChildItem $renderersDir -Force | Where-Object { $_.Name -ne "README.txt" } | Remove-Item -Recurse -Force
$typesDir = Join-Path $root "projects\deliverables\types"
if (Test-Path $typesDir) {
  Get-ChildItem $typesDir -Directory | ForEach-Object {
    $typeId = $_.Name
    Get-ChildItem $_.FullName -Directory | ForEach-Object {
      $version = $_.Name
      $dest = Join-Path $renderersDir (Join-Path $typeId $version)
      New-Item -ItemType Directory -Force -Path $dest | Out-Null
      Copy-Item -Recurse -Force (Join-Path $_.FullName "*") $dest
      Write-Host "[build] embedded deliverable renderer: $typeId@$version"
    }
  }
}

Push-Location $serverDir
try {
  $env:GOTOOLCHAIN = "go1.27.5"
  $env:CGO_ENABLED = "0"
  $env:GOOS = "linux"
  $env:GOARCH = "amd64"
  New-Item -ItemType Directory -Force -Path (Join-Path $serverDir "dist") | Out-Null
  go build -trimpath -ldflags "-s -w" -o (Join-Path $serverDir "dist\plugin-linux-amd64") .
  if ($LASTEXITCODE -ne 0) { throw "go build failed" }
} finally {
  Pop-Location
}

if (Test-Path $pkg) { Remove-Item -Recurse -Force $pkg }
New-Item -ItemType Directory -Force -Path (Join-Path $pkg "server\dist"), (Join-Path $pkg "webapp\dist"), (Join-Path $pkg "assets") | Out-Null
Copy-Item (Join-Path $here "plugin.json") (Join-Path $pkg "plugin.json")
Copy-Item (Join-Path $here "assets\icon.svg") (Join-Path $pkg "assets\icon.svg")
Copy-Item (Join-Path $serverDir "dist\plugin-linux-amd64") (Join-Path $pkg "server\dist\plugin-linux-amd64")
Copy-Item (Join-Path $webappDist "main.js") (Join-Path $pkg "webapp\dist\main.js")

$tar = Join-Path $distRoot "com.superagent.mattermost-0.1.0.tar.gz"
python (Join-Path $here "pack_bundle.py") $distRoot "com.superagent.mattermost" $tar
if ($LASTEXITCODE -ne 0) { throw "pack_bundle failed" }
Write-Host "[build] bundle: $tar"

if ($Deploy) {
  if (-not $PluginsDir) {
    $PluginsDir = Join-Path $root ".run\im-poc\mattermost\volumes\app\mattermost\plugins"
  }
  $target = Join-Path $PluginsDir "com.superagent.mattermost"
  if (Test-Path $target) { Remove-Item -Recurse -Force $target }
  Copy-Item -Recurse -Force $pkg $target
  Write-Host "[build] deployed to: $target"
}
