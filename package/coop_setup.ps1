# HaloRing - co-op setup (optional).
# Only for playing Halo Ring together with friends. It needs Seamless Co-op (LukeYui's mod, from Nexus
# Mods), which you install yourself: Halo Ring doesn't include it. Single player doesn't need any of
# this: keep using haloring.me3.
#
# What it does: checks Seamless Co-op is installed in your Elden Ring folder, asks for the co-op
# password you and your friends will share, and writes haloring_coop.me3 (Seamless Co-op + Halo Ring)
# and settings\halomod_coop.txt. Then start co-op with "Play Halo Ring Co-op.bat".

$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path

Write-Host ''
Write-Host '  HaloRing - co-op setup (optional)' -ForegroundColor Green
Write-Host '  Play Halo Ring with friends through Seamless Co-op.'
Write-Host ''

if (-not (Test-Path (Join-Path $here 'halomod_rs.dll'))) { throw 'Run this from the HaloRing folder (next to halomod_rs.dll).' }

function Get-SteamLibraries {
    $roots = @()
    $steam = (Get-ItemProperty 'HKCU:\Software\Valve\Steam' -ErrorAction SilentlyContinue).SteamPath
    if ($steam) {
        $roots += $steam
        $vdf = Join-Path $steam 'steamapps\libraryfolders.vdf'
        if (Test-Path $vdf) {
            $roots += (Select-String -Path $vdf -Pattern '"path"\s+"([^"]+)"' -AllMatches).Matches | ForEach-Object { $_.Groups[1].Value -replace '\\\\', '\' }
        }
    }
    $roots += "${env:ProgramFiles(x86)}\Steam"
    return $roots | Select-Object -Unique
}

function Find-EldenRing {
    foreach ($r in (Get-SteamLibraries)) {
        $g = Join-Path $r 'steamapps\common\ELDEN RING\Game'
        if (Test-Path (Join-Path $g 'eldenring.exe')) { return $g }
    }
    return $null
}

$er = Find-EldenRing
while (-not $er -or -not (Test-Path (Join-Path $er 'eldenring.exe'))) {
    $er = Read-Host '  Elden Ring was not found. Paste the path of its Game folder (the one with eldenring.exe)'
    $er = $er.Trim('"', ' ')
}
Write-Host "  Elden Ring: $er"

$ersc = Join-Path $er 'SeamlessCoop\ersc.dll'
$ini = Join-Path $er 'SeamlessCoop\ersc_settings.ini'
if (-not (Test-Path $ersc) -or -not (Test-Path $ini)) {
    Write-Host ''
    Write-Host '  Seamless Co-op is not installed.' -ForegroundColor Yellow
    Write-Host '  1. Download "Seamless Co-op" (by LukeYui) from Nexus Mods.'
    Write-Host "  2. Extract it into $er"
    Write-Host '     so that SeamlessCoop\ersc.dll and SeamlessCoop\ersc_settings.ini are there.'
    Write-Host '     (You do not need its launcher: Halo Ring starts it for you.)'
    Write-Host '  3. Run Co-op Setup.bat again.'
    Write-Host ''
    Read-Host '  Press Enter to close'
    exit 1
}
Write-Host "  Seamless Co-op: $ersc"

# The co-op password: everyone playing together must use the same one.
$current = (Select-String -Path $ini -Pattern '^\s*cooppassword\s*=\s*(.*)$' | Select-Object -First 1).Matches.Groups[1].Value
Write-Host ''
Write-Host '  Everyone playing together needs the same co-op password.'
if ($current) { Write-Host '  Press Enter to keep the one your Seamless Co-op already uses.' }
$pw = Read-Host '  Co-op password for Halo Ring'
$pw = $pw.Trim()

$settings = Join-Path $here 'settings'
New-Item -ItemType Directory -Force $settings | Out-Null
$lines = @(
    '# Halo Ring co-op (Co-op Setup.bat). Start co-op with "Play Halo Ring Co-op.bat".',
    "ersc=$ersc",
    "password=$pw"
)
[IO.File]::WriteAllLines((Join-Path $settings 'halomod_coop.txt'), $lines)

# The co-op launch profile: Seamless Co-op, then Halo Ring. No savefile line: Seamless Co-op names the
# save itself (the launcher gives Halo co-op its own, ER0000.hrc).
$profileText = @"
# Halo Ring + Seamless Co-op. Start it with "Play Halo Ring Co-op.bat" (it keeps your normal Seamless
# Co-op save and settings separate); for single player keep using haloring.me3.
profileVersion = "v1"
disable_arxan = true

[[supports]]
game = "eldenring"

[[natives]]
path = "$($ersc -replace '\\', '/')"

[[natives]]
path = "halomod_rs.dll"

[[packages]]
id = "halo-ring-title"
path = "title"
"@
[IO.File]::WriteAllText((Join-Path $here 'haloring_coop.me3'), $profileText)

Write-Host ''
Write-Host '  Done.' -ForegroundColor Green
Write-Host '  Start co-op with "Play Halo Ring Co-op.bat". In the game: pause menu > Multiplayer:'
Write-Host '  Open my world (host), Join a friend, Leave session. Rest at a terminal once first: Seamless'
Write-Host '  Co-op hands out its co-op items there.'
Write-Host '  Your co-op character starts as a copy of your Halo Ring save; your normal Seamless Co-op save'
Write-Host '  and settings are left alone.'
Write-Host ''
Read-Host '  Press Enter to close'
