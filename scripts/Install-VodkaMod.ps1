# Install-VodkaMod.ps1 - the live radio as a VODKA native mod: builds mod\ (kultura-breakz.dll) and puts it in the
# mods folder beside vodka.exe. No vodka.exe of our own: the official one, which VODKA's launcher keeps up to date.
#   .\scripts\Install-VodkaMod.ps1 -Vodka "$env:LOCALAPPDATA\VODKA"
#   .\scripts\Install-VodkaMod.ps1 -Vodka "$env:LOCALAPPDATA\VODKA" -Remove   (takes it out again)
# Then, once: .\scripts\Set-LiveRadio.ps1 -Vodka -Game <game folder> -Url <stream> (the same settings as the patch).
# A vodka.exe built with patch\vodka.patch has the live radio already: it is put back to the official one
# (vodka.exe.orig, if it belongs to this launcher), since the mod stays off under it.
param([Parameter(Mandatory)][string]$Vodka, [string]$Name = 'kultura-breakz.dll', [switch]$Remove)
$ErrorActionPreference = 'Stop'
$pkg = Split-Path -Parent $PSScriptRoot
$Vodka = (Resolve-Path -LiteralPath $Vodka).Path
$exe = Join-Path $Vodka 'vodka.exe'
$launcher = Join-Path $Vodka 'vodka-launcher.exe'
$mods = Join-Path $Vodka 'mods'
$dll = Join-Path $mods $Name
if (-not (Test-Path $exe) -or -not (Test-Path $launcher)) { throw "no vodka.exe and vodka-launcher.exe in $Vodka" }
if (Get-Process vodka, vodka-launcher -ErrorAction SilentlyContinue) { throw 'close the game and the VODKA launcher first' }

if ($Remove) {
    foreach ($f in @($dll, "$dll.disabled")) { if (Test-Path $f) { Remove-Item -Force $f; Write-Host "removed $f" -ForegroundColor Green } }
    return
}

function Get-Stamp([string]$file) {
    # VODKA-BUILD-ID:<12 hex>-<14 digits>; of an official build ('' if none, 'dev' for one built by hand).
    $text = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($file))
    foreach ($m in [regex]::Matches($text, 'VODKA-BUILD-ID:([^;]{1,80});')) {
        if ($m.Groups[1].Value -match '^[0-9a-fA-F]{12}-\d{14}$') { return $m.Groups[1].Value }
    }
    $any = [regex]::Match($text, 'VODKA-BUILD-ID:([^;]{1,80});')
    if ($any.Success) { return $any.Groups[1].Value } else { return '' }
}
function Test-Patched([string]$file) {
    $text = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($file))
    return $text.Contains('live radio: on (LARP_LIVE_RADIO_*)')
}

# 1) the official vodka.exe
$front = Get-Stamp $launcher
if (Test-Patched $exe) {
    $orig = "$exe.orig"
    if ((Test-Path $orig) -and -not (Test-Patched $orig) -and (Get-Stamp $orig) -eq $front) {
        Copy-Item -Force $orig $exe
        Write-Host "vodka.exe had the live-radio patch: the official one ($front) is back (vodka.exe.orig)" -ForegroundColor Green
    } else {
        throw "vodka.exe has the live-radio patch and no official vodka.exe of this launcher ($front) is kept beside it: update or repair VODKA from its launcher, then run this again"
    }
} elseif ((Get-Stamp $exe) -ne $front) {
    Write-Host "note: vodka.exe ($(Get-Stamp $exe)) is not this launcher's build ($front); the mod does not mind" -ForegroundColor Yellow
}

# 2) ffmpeg, which reads the stream
if (-not (Get-Command ffmpeg -ErrorAction SilentlyContinue)) {
    winget install --id Gyan.FFmpeg -e --accept-source-agreements --accept-package-agreements
}

# 3) radioindex (the station's index, its DJ lines, its texts) + the station list it reads (SixFM's app_stations.json)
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

# 4) the mod
$src = Join-Path $pkg 'mod'
Push-Location $src
try {
    cargo build --release --locked
    if ($LASTEXITCODE) { throw 'the mod did not build' }
} finally { Pop-Location }
New-Item -ItemType Directory -Force $mods | Out-Null
if (Test-Path "$dll.disabled") { Remove-Item -Force "$dll.disabled" }
Copy-Item -Force (Join-Path $src 'target\release\kultura_breakz.dll') $dll
Write-Host "installed: $dll" -ForegroundColor Green

# 5) native mods must be on in the launcher
$config = Join-Path $env:APPDATA 'app.skuza.vodka\launcher-config.json'
if (Test-Path $config) {
    try {
        $c = [IO.File]::ReadAllText($config).TrimStart([char]0xFEFF) | ConvertFrom-Json
        if ($c.launch.disableNativeMods -eq $true) {
            Write-Host 'native mods are turned off in the launcher (Mods): turn them on, or the mod is not loaded' -ForegroundColor Yellow
        }
    } catch { }
}
if ([Environment]::GetEnvironmentVariable('LARP_NO_MODS', 'User') -eq '1') {
    Write-Host 'LARP_NO_MODS=1 is set for your user: remove it, or the mod is not loaded' -ForegroundColor Yellow
}
if (-not [Environment]::GetEnvironmentVariable('LARP_LIVE_RADIO_INDEX', 'User') -or -not [Environment]::GetEnvironmentVariable('LARP_LIVE_RADIO_URL', 'User')) {
    Write-Host 'next: .\scripts\Set-LiveRadio.ps1 -Vodka -Game <game folder> -Url <stream>' -ForegroundColor Yellow
}
Write-Host "done. Start VODKA as always; what the mod does goes to $env:LOCALAPPDATA\gta6-live-radio\kultura-breakz.log" -ForegroundColor Green
