# HaloRing - start co-op (Seamless Co-op + Halo Ring). Run "Co-op Setup.bat" once first.
#
# Seamless Co-op reads SeamlessCoop\ersc_settings.ini once as the game starts and names the save after
# its save_file_extension. So that Halo co-op has its own save (ER0000.hrc) and your normal Seamless
# Co-op save (ER0000.co2) is never touched, this sets the extension (and the co-op password you chose
# in Co-op Setup) for this start only, and puts your own ini back as soon as the game reaches its
# title screen (or exits). The first time, the co-op save is a copy of your Halo Ring save.

$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$cfg = Join-Path $here 'settings\halomod_coop.txt'
$coopProfile = Join-Path $here 'haloring_coop.me3'
$log = Join-Path $here 'halomod.log'

function Stop-WithMessage($text) {
    Write-Host ''
    Write-Host "  $text" -ForegroundColor Yellow
    Write-Host ''
    Read-Host '  Press Enter to close'
    exit 1
}

if (-not (Test-Path $cfg) -or -not (Test-Path $coopProfile)) { Stop-WithMessage 'Run "Co-op Setup.bat" first.' }
$settings = @{}
foreach ($line in Get-Content $cfg) {
    if ($line -match '^\s*([a-z_]+)\s*=\s*(.*)$') { $settings[$Matches[1]] = $Matches[2].Trim() }
}
$ersc = $settings['ersc']
if (-not $ersc -or -not (Test-Path $ersc)) { Stop-WithMessage 'Seamless Co-op is no longer where Co-op Setup found it: run "Co-op Setup.bat" again.' }
$ini = Join-Path (Split-Path $ersc) 'ersc_settings.ini'
$backup = Join-Path $here 'settings\ersc_settings.ini.yours'

$me3 = (Get-Command me3 -ErrorAction SilentlyContinue).Source
if (-not $me3) { $me3 = Join-Path $env:LOCALAPPDATA 'Programs\garyttierney\me3\bin\me3.exe' }
if (-not (Test-Path $me3)) { Stop-WithMessage 'me3 (the mod loader) was not found. Install it as the README says.' }
if (Get-Process eldenring -ErrorAction SilentlyContinue) { Stop-WithMessage 'Elden Ring is already running. Close it first.' }

# A start that didn't get to put your ini back (the game crashed first): it is put back now.
if (Test-Path $backup) { Copy-Item $backup $ini -Force } else { Copy-Item $ini $backup }

# The Halo co-op save: a copy of your Halo Ring save the first time.
$saveDir = Get-ChildItem "$env:APPDATA\EldenRing" -Directory -ErrorAction SilentlyContinue |
    Where-Object { $_.Name -match '^\d+$' -and (Test-Path (Join-Path $_.FullName 'ER0000_halo.sl2')) } | Select-Object -First 1
if ($saveDir) {
    $coopSave = Join-Path $saveDir.FullName 'ER0000.hrc'
    if (-not (Test-Path $coopSave)) {
        Copy-Item (Join-Path $saveDir.FullName 'ER0000_halo.sl2') $coopSave
        Write-Host '  Your Halo co-op character starts as a copy of your Halo Ring save.'
    }
}

# This start's settings: Halo co-op's save extension and password.
$text = [IO.File]::ReadAllText($backup)
$text = [Text.RegularExpressions.Regex]::Replace($text, '(?m)^(\s*save_file_extension\s*=\s*)[^\r\n]*', '${1}hrc')
if ($settings['password']) {
    $pw = $settings['password'].Replace('$', '$$')
    $text = [Text.RegularExpressions.Regex]::Replace($text, '(?m)^(\s*cooppassword\s*=\s*)[^\r\n]*', '${1}' + $pw)
}
[IO.File]::WriteAllText($ini, $text)

$logStart = if (Test-Path $log) { (Get-Item $log).Length } else { 0 }
Write-Host '  Starting Halo Ring with Seamless Co-op...'
try {
    Start-Process -FilePath $me3 -ArgumentList @('launch', '-g', 'eldenring', '-p', $coopProfile) -WindowStyle Minimized | Out-Null
    $t0 = Get-Date
    while ((Get-Date) - $t0 -lt [TimeSpan]::FromMinutes(4)) {
        Start-Sleep -Seconds 1
        if (Test-Path $log) {
            $len = (Get-Item $log).Length
            $from = if ($len -ge $logStart) { $logStart } else { 0 }
            $fs = [IO.File]::Open($log, 'Open', 'Read', 'ReadWrite')
            try {
                $null = $fs.Seek($from, 'Begin')
                $new = (New-Object IO.StreamReader($fs)).ReadToEnd()
            } finally { $fs.Dispose() }
            if ($new -match 'TITLE MENU: showing|HUD state -> 0') { break }
        }
        if (((Get-Date) - $t0).TotalSeconds -gt 40 -and -not (Get-Process eldenring -ErrorAction SilentlyContinue)) { break }
    }
}
finally {
    Copy-Item $backup $ini -Force
    Remove-Item $backup -Force
    Write-Host '  Your Seamless Co-op settings are back as they were. Have fun!'
    Start-Sleep -Seconds 3
}
