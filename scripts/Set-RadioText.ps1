# Set-RadioText.ps1 - the station's name, and the artist and title every one of its songs shows, in the game's own
# text tables (data.rpf), changed in place. The originals are kept beside data.rpf (data.rpf.radio-text.bak).
#   .\scripts\Set-RadioText.ps1 -Game 'E:\GTA6' -Schedule 'E:\radiowork\schedule.json' -Station radio_vice_city_fm `
#       -Name 'Kultura Breakz' -Artist 'DJ KULTÜR' -Title 'Kultura Breakz'
#   .\scripts\Set-RadioText.ps1 -Game 'E:\GTA6' -Restore
# schedule.json comes from GTA-VI-RadioSimulator: RadioSim.exe --game <game> --export schedule.json
# The name is changed in the English and Spanish tables (-AllLanguages: every one it fits in); the songs in all.
param(
    [Parameter(Mandatory)][string]$Game,
    [string]$Schedule,
    [string]$Station = 'radio_vice_city_fm',
    [string]$Name,
    [string]$Artist,
    [string]$Title,
    [switch]$AllLanguages,
    [switch]$Restore
)
$ErrorActionPreference = 'Stop'
$pkg = Split-Path -Parent $PSScriptRoot
$tool = Join-Path $pkg 'tools\radioindex\target\release\radioindex.exe'
if (-not (Test-Path $tool)) { throw 'radioindex is not built: run scripts\Install-LiveRadio.ps1 first' }
if (Test-Path $Game -PathType Leaf) { $Game = Split-Path -Parent $Game }
$data = Join-Path $Game 'data.rpf'
if (-not (Test-Path $data)) { throw "no data.rpf in $Game" }
if (Get-Process vodka, victory, bandaid -ErrorAction SilentlyContinue) { throw 'the game is running: close it first' }
if ($Restore) {
    & $tool text-restore $data
    if ($LASTEXITCODE) { throw 'could not restore' }
    return
}
if (-not $Schedule -or -not $Name -or -not $Artist -or -not $Title) { throw 'give -Schedule, -Name, -Artist and -Title (or -Restore)' }
$a = @('text', $data, $Schedule, $Station, '--name', $Name, '--artist', $Artist, '--title', $Title)
if ($AllLanguages) { $a += '--all-languages' }
Write-Host 'reading data.rpf (a minute)...' -ForegroundColor Cyan
& $tool @a
if ($LASTEXITCODE) { throw 'the texts were not changed' }
