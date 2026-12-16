# Builds clipo and packages the custom setup/uninstaller exe into dist\.
#   .\scripts\build-installer.ps1
param([string]$Dist = "")
$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
if (-not $Dist) { $Dist = Join-Path $root "dist" }

cargo build --release --manifest-path (Join-Path $root "Cargo.toml")
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

cargo build --release --manifest-path (Join-Path $root "installer\Cargo.toml")
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$version = (Select-String -Path (Join-Path $root "Cargo.toml") -Pattern '^version = "([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
New-Item -ItemType Directory -Force -Path $Dist | Out-Null
$setup = Join-Path $root "installer\target\release\clipo-setup.exe"
$out = Join-Path $Dist "clipo-setup-$version.exe"
Copy-Item $setup $out -Force
$kb = [math]::Round((Get-Item $out).Length / 1KB)
Write-Host "Built $out ($kb KB)"
