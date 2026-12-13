<#
.SYNOPSIS
  Build Tug (release) and lay out the installer payload in dist/<rid>.

.EXAMPLE
  .\build.ps1
#>
param(
  [string]$Rid    = "win-x64",
  [string]$Config = "Release"
)

$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

# The linker cannot overwrite a running exe. Tug runs as administrator, so an
# ordinary prompt cannot stop it with Stop-Process; ask it to quit instead (it
# accepts that from any prompt). This stops whichever Tug is running, including
# an installed one: start it again afterwards.
$built = Join-Path $PSScriptRoot "target\release\tug.exe"
if ((Get-Process -Name tug -ErrorAction SilentlyContinue) -and (Test-Path $built)) {
    Write-Host "Asking the running Tug to quit..." -ForegroundColor Yellow
    $p = Start-Process -FilePath $built -ArgumentList "--quit" -Wait -PassThru -NoNewWindow
    if ($p.ExitCode -ne 0) { Write-Warning "Tug did not quit; the build may fail to replace tug.exe." }
}

Write-Host "Testing..." -ForegroundColor Cyan
cargo test --quiet
if ($LASTEXITCODE -ne 0) { Write-Host "TESTS FAILED - nothing was built." -ForegroundColor Red; exit $LASTEXITCODE }

Write-Host "Building Tug ($Config)..." -ForegroundColor Cyan
cargo build --release
if ($LASTEXITCODE -ne 0) {
    Write-Host "BUILD FAILED - any binary in dist\$Rid is STALE." -ForegroundColor Red
    exit $LASTEXITCODE
}

$outDir = Join-Path $PSScriptRoot "dist\$Rid"
if (Test-Path $outDir) {
    Write-Host "Clearing $outDir ..." -ForegroundColor Cyan
    Remove-Item $outDir -Recurse -Force
}
New-Item -ItemType Directory -Path $outDir | Out-Null

# Tug is one exe with no runtime to carry. The licence is copied into the payload
# (rather than listed in forge.toml) because Forge silently drops a [[files]] entry
# whose source is also the licence step's file.
Copy-Item $built (Join-Path $outDir "Tug.exe")
Copy-Item (Join-Path $PSScriptRoot "LICENSE.txt") (Join-Path $outDir "LICENSE.txt")

$exe = Join-Path $outDir "Tug.exe"
if (-not (Test-Path $exe)) { throw "Build reported success but $exe is missing." }
$ver = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($exe).FileVersion

Write-Host "`nDone. Output: $outDir" -ForegroundColor Green
Write-Host ("  Tug.exe: {0} MB, version {1}" -f [math]::Round((Get-Item $exe).Length / 1MB, 1), $ver)
