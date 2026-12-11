# Install-LiveRadio.ps1 - applies the live-radio patch to a VIctory-based fork, or to bandaid, and builds everything.
#   .\scripts\Install-LiveRadio.ps1 -Repo 'D:\VIcious-Scarlett'
param([Parameter(Mandatory)][string]$Repo)
$ErrorActionPreference = 'Stop'
$pkg = Split-Path -Parent $PSScriptRoot
$Repo = (Resolve-Path -LiteralPath $Repo).Path
$bandaid = Test-Path (Join-Path $Repo 'crates\larp-hle\src\modules\apu.rs')
if (-not $bandaid -and -not (Test-Path (Join-Path $Repo 'crates\victory-hle\src\modules\apu.rs'))) { throw "$Repo is neither a VIctory fork (no crates\victory-hle\src\modules\apu.rs) nor bandaid (no crates\larp-hle\...)" }
$patch = Join-Path $pkg $(if ($bandaid) { 'patch\bandaid.patch' } else { 'patch\live-radio.patch' })
$module = Join-Path $Repo $(if ($bandaid) { 'crates\larp-hle\src\modules\live_radio.rs' } else { 'crates\victory-hle\src\modules\live_radio.rs' })
if ($bandaid) {
    if (Get-Process bandaid -ErrorAction SilentlyContinue) { throw 'bandaid is running: close the game first' }
} else {
    Get-Process victory -ErrorAction SilentlyContinue | Stop-Process -Force
}

# 1) the patch (skipped if already in)
if (Test-Path $module) {
    Write-Host 'patch: already applied' -ForegroundColor Yellow
    # An older version's module: the hooks in apu.rs are the same, so the file alone is brought up to date.
    if (-not $bandaid) { Copy-Item -Force (Join-Path $pkg 'patch\live_radio.rs') $module }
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

# 4) bandaid: its own live-radio.cmd uses the tools, so they go with it
if ($bandaid) {
    foreach ($t in @(@('tools\radioindex', 'tools\radioindex'), @('logo', 'tools\radio-logo'))) {
        $to = Join-Path $Repo $t[1]
        New-Item -ItemType Directory -Force $to | Out-Null
        Get-ChildItem (Join-Path $pkg $t[0]) | Where-Object Name -ne 'target' | Copy-Item -Destination $to -Recurse -Force
    }
    $built = Join-Path $Repo 'tools\radioindex\target\release'
    New-Item -ItemType Directory -Force $built | Out-Null
    Copy-Item -Force (Join-Path $tool 'target\release\radioindex.exe') $built
    Push-Location $Repo
    try {
        cargo build --release --locked -p larp -p bandaid-launcher
        if ($LASTEXITCODE) { throw 'bandaid did not build' }
    } finally { Pop-Location }
    Write-Host "done. Next, in ${Repo}: configure.cmd (once), then live-radio.cmd -Station <id> -Url <stream>" -ForegroundColor Green
    return
}

# 5) the fork itself
Push-Location $Repo
try {
    cargo build --release --locked -p victory
    if ($LASTEXITCODE) { cargo build --release -p victory }
    if ($LASTEXITCODE) { throw 'victory did not build' }
} finally { Pop-Location }
Write-Host 'done. Next: . .\scripts\Set-LiveRadio.ps1 -Game <game folder> -Url <stream>' -ForegroundColor Green
