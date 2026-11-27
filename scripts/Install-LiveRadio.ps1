# Install-LiveRadio.ps1 — applies the live-radio patch to a VIctory-based fork and builds everything.
#   .\scripts\Install-LiveRadio.ps1 -Repo 'D:\VIcious-Scarlett'
param([Parameter(Mandatory)][string]$Repo)
$ErrorActionPreference = 'Stop'
$pkg = Split-Path -Parent $PSScriptRoot
$patch = Join-Path $pkg 'patch\live-radio.patch'
if (-not (Test-Path (Join-Path $Repo 'crates\victory-hle\src\modules\apu.rs'))) { throw "$Repo does not look like a VIctory fork (no crates\victory-hle\src\modules\apu.rs)" }
Get-Process victory -ErrorAction SilentlyContinue | Stop-Process -Force

# 1) the patch (skipped if already in)
if (Test-Path (Join-Path $Repo 'crates\victory-hle\src\modules\live_radio.rs')) {
    Write-Host 'patch: already applied' -ForegroundColor Yellow
} else {
    $opts = @('--whitespace=nowarn')
    git -C $Repo apply --check @opts $patch
    if ($LASTEXITCODE) { $opts += '--ignore-whitespace'; git -C $Repo apply --check @opts $patch }   # CRLF checkouts
    if ($LASTEXITCODE) { throw 'the patch does not apply to this fork: see README, "Applying by hand"' }
    git -C $Repo apply @opts $patch
    Write-Host 'patch: applied' -ForegroundColor Green
}

# 2) ffmpeg
if (-not (Get-Command ffmpeg -ErrorAction SilentlyContinue)) {
    winget install --id Gyan.FFmpeg -e --accept-source-agreements --accept-package-agreements
    $env:Path = [Environment]::GetEnvironmentVariable('Path','Machine') + ';' + [Environment]::GetEnvironmentVariable('Path','User')
}

# 3) radioindex + the station list it reads (SixFM's app_stations.json)
$tool = Join-Path $pkg 'tools\radioindex'
Push-Location $tool
try {
    cargo build --release
    if ($LASTEXITCODE) { throw 'radioindex did not build' }
    $json = Join-Path $tool 'target\release\app_stations.json'
    if (-not (Test-Path $json)) {
        Invoke-WebRequest -UseBasicParsing 'https://raw.githubusercontent.com/jaylikesbunda/SixFM/27bf30ee27e5e418778ec10513058071432233b1/src-tauri/data/app_stations.json' -OutFile $json
    }
} finally { Pop-Location }

# 4) the fork itself
Push-Location $Repo
try {
    cargo build --release --locked -p victory
    if ($LASTEXITCODE) { cargo build --release -p victory }
    if ($LASTEXITCODE) { throw 'victory did not build' }
} finally { Pop-Location }
Write-Host 'done. Next: . .\scripts\Set-LiveRadio.ps1 -Game <game folder> -Url <stream>' -ForegroundColor Green
