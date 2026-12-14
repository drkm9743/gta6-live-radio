# Set-LiveRadio.ps1 - prepares one station for the live radio and sets the VICTORY_LIVE_RADIO_* variables.
# (bandaid has its own: live-radio.cmd, in its folder.)
# VODKA: add -Vodka. The LARP_LIVE_RADIO_* variables are then saved for your Windows user, so VODKA's launcher,
# started as always, passes them to the game (reopen the launcher after running this). -Vodka -Off removes them.
#   .\scripts\Set-LiveRadio.ps1 -Vodka -Game 'D:\GTA6' -Station radio_vice_city_fm -Url 'https://dagstreaming.com/public/kultura_breakz'
# Dot-source it so the variables stay in your PowerShell session:
#   . .\scripts\Set-LiveRadio.ps1 -Game 'D:\GTA6' -Station radio_vice_city_fm -Url 'https://dagstreaming.com/public/kultura_breakz'
# Then start the game from the same window. It also prints the settings as NAME=VALUE;NAME=VALUE for
# launchers that clear VICTORY_* variables and take extra switches instead (see README).
param(
    [string]$Game,
    [string]$Url,
    [string]$Station = 'radio_vice_city_fm',
    [double]$Gain = 1.0,
    [switch]$Trace,
    [switch]$Reindex,
    [switch]$Vodka,
    # GTA-VI-RadioSimulator's export (RadioSim.exe --game <game> --export schedule.json): silences the station's DJ
    # lines over the stream (needs the layer's patch of this version: VODKA's patch\vodka.patch).
    [string]$Schedule,
    [switch]$Off,
    [string]$IndexDir = (Join-Path $env:LOCALAPPDATA 'gta6-live-radio')
)
$prefix = if ($Vodka) { 'LARP' } else { 'VICTORY' }
if ($Off) {
    foreach ($k in 'INDEX', 'URL', 'FFMPEG', 'GAIN', 'TRACE', 'BUFFER_MS') {
        $name = "${prefix}_LIVE_RADIO_$k"
        if ($Vodka) { [Environment]::SetEnvironmentVariable($name, $null, 'User') }
        Remove-Item "Env:$name" -ErrorAction SilentlyContinue
    }
    Write-Host "live radio: off ($prefix`_LIVE_RADIO_* removed)$(if ($Vodka) { '; reopen the VODKA launcher' })" -ForegroundColor Green
    return
}
if (-not $Game -or -not $Url) { throw 'give -Game <game folder> and -Url <stream> (or -Off)' }
if (Test-Path $Game -PathType Leaf) { $Game = Split-Path -Parent $Game }
$pkg = Split-Path -Parent $PSScriptRoot
$tool = Join-Path $pkg 'tools\radioindex\target\release\radioindex.exe'
if (-not (Test-Path $tool)) { throw 'radioindex is not built: run scripts\Install-LiveRadio.ps1 first' }
$rpf = Join-Path $Game 'audio.rpf'
if (-not (Test-Path $rpf)) { throw "no audio.rpf in $Game" }

# 1) the station's packet index (once per station)
New-Item -ItemType Directory -Force $IndexDir | Out-Null
$index = Join-Path $IndexDir "$Station.vrix"
if ($Reindex -or -not (Test-Path $index)) {
    Write-Host "indexing $Station in audio.rpf (once, a few minutes)..." -ForegroundColor Cyan
    & $tool $rpf $Station "$index.part"
    if ($LASTEXITCODE) { throw "could not index $Station (list: $tool --list)" }
    Move-Item -Force "$index.part" $index
}
if ($Schedule) {
    if (-not (Test-Path $Schedule)) { throw "no $Schedule (make it with: RadioSim.exe --game <game> --export $Schedule)" }
    Write-Host "finding $Station's DJ lines, to silence them..." -ForegroundColor Cyan
    & $tool mute $rpf $index $Schedule $Station
    if ($LASTEXITCODE) { throw "could not read $Station's DJ lines" }
}

# 2) the stream: an AzuraCast page (https://host/public/<station>) is turned into its audio URL
if ($Url -match '^(https?://[^/]+)/public/([^/?#]+)') {
    $base = $Matches[1]; $name = $Matches[2]; $listen = $null
    for ($try = 1; $try -le 3 -and -not $listen; $try++) {
        try {
            $np = Invoke-RestMethod -TimeoutSec 20 "$base/api/nowplaying/$name"
            if ($np -is [array]) { $np = $np[0] }
            $listen = $np.station.listen_url
            if (-not $listen -and $np.station.mounts) { $listen = @($np.station.mounts)[0].url }
        } catch { Write-Host "$base did not answer: $($_.Exception.Message)" }
    }
    if (-not $listen) {
        try {
            $m3u = (Invoke-WebRequest -UseBasicParsing -TimeoutSec 15 "$base/public/$name/playlist.m3u").Content
            if ($m3u -is [byte[]]) { $m3u = [Text.Encoding]::UTF8.GetString($m3u) }
            $listen = ($m3u -split "`r?`n" | Where-Object { $_ -match '^https?://' } | Select-Object -First 1)
        } catch { }
    }
    # (Guessing the usual address instead can give one that plays nothing.)
    if (-not $listen) { throw "$Url did not say where its audio is: try again, or give the stream's own address" }
    $Url = "$listen".Trim()
}
if ($Url -match ';') { throw 'the stream URL cannot contain ";"' }
Write-Host "stream: $Url" -ForegroundColor Cyan

# 3) ffmpeg
$ff = (Get-Command ffmpeg -ErrorAction SilentlyContinue).Source
if (-not $ff) { throw 'ffmpeg is not on PATH (winget install Gyan.FFmpeg)' }

# 4) the variables
$vars = [ordered]@{
    "${prefix}_LIVE_RADIO_INDEX"  = $index
    "${prefix}_LIVE_RADIO_URL"    = $Url
    "${prefix}_LIVE_RADIO_FFMPEG" = $ff
    "${prefix}_LIVE_RADIO_GAIN"   = $Gain.ToString([cultureinfo]::InvariantCulture)
}
if ($Trace) { $vars["${prefix}_LIVE_RADIO_TRACE"] = '1' }
foreach ($k in $vars.Keys) { Set-Item "Env:$k" $vars[$k] }
if ($Vodka) {
    # Saved for the user: VODKA's launcher clears only its own LARP_* keys, so these reach vodka.exe.
    foreach ($k in $vars.Keys) { [Environment]::SetEnvironmentVariable($k, $vars[$k], 'User') }
    if (-not $Trace) { [Environment]::SetEnvironmentVariable("${prefix}_LIVE_RADIO_TRACE", $null, 'User') }
    Write-Host "live radio: on, $Url in place of $Station. Close and reopen the VODKA launcher, then play as always." -ForegroundColor Green
    Write-Host 'In the launcher, the Console page should show "live radio: on (LARP_LIVE_RADIO_*)" once you are in the game.'
    return
}
$global:LiveRadioExtra = ($vars.Keys | ForEach-Object { "$_=$($vars[$_])" }) -join ';'
Write-Host 'set in this session. For launchers that clear VICTORY_* variables, pass:' -ForegroundColor Green
Write-Host $global:LiveRadioExtra
