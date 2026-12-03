# Builds the shareable mod: dist\HaloRing\ and dist\HaloRing-v<version>.zip.
# The zip has no Halo 2 content: players run Setup.bat to build it from their own Halo 2 maps.
param([string]$Version = '0.1')
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$dist = Join-Path $root 'dist'
$out = Join-Path $dist 'HaloRing'
# Halo 2's base tag layouts (Assembly-format, as shipped with Project Cartographer), kept in the repo.
$plugins = Join-Path $root 'converter\plugins'

Write-Host 'Building the mod (release)...'
Push-Location $root
cargo build --release
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
Pop-Location

if (-not (Test-Path (Join-Path $root 'external\Reclaimer\Reclaimer.sln'))) { & (Join-Path $root 'get_reclaimer.ps1') }

Write-Host 'Publishing the converter (single exe, no .NET install needed)...'
$conv = Join-Path $root 'converter\H2Convert'
$pub = Join-Path $dist 'converter_publish'
dotnet publish $conv -c Release -r win-x64 --self-contained true -p:PublishSingleFile=true `
    -p:IncludeNativeLibrariesForSelfExtract=true -p:EnableCompressionInSingleFile=true -p:DebugType=none -o $pub
if ($LASTEXITCODE -ne 0) { throw 'dotnet publish failed' }

Write-Host "Assembling $out..."
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
Copy-Item -Recurse (Join-Path $root 'package') $out
Copy-Item (Join-Path $root 'target\release\halomod_rs.dll') $out
Copy-Item (Join-Path $pub 'H2Convert.exe') (Join-Path $out 'tools')
# Xiph's libvorbis (BSD; from vgmstream's release): the converter decodes MCC's gen-3 sounds with it.
Copy-Item (Join-Path $conv 'native\libvorbis.dll') (Join-Path $out 'tools')
# vgmstream's Windows release (ISC; its COPYING inside): the converter decodes Halo 4's Wwise sounds with it.
Copy-Item -Recurse (Join-Path $conv 'native\vgmstream') (Join-Path $out 'tools\vgmstream')
Copy-Item -Recurse $plugins (Join-Path $out 'tools\plugins')
# The Master Chief Collection's Halo 2 layouts (Assembly's Halo2MCC plugins; the converter prefers them for MCC maps).
Copy-Item -Recurse (Join-Path $root 'converter\plugins_mcc') (Join-Path $out 'tools\plugins_mcc')
# Halo CE (MCC) layouts: Assembly's Halo1MCC plugins plus ones generated from Invader's definitions.
Copy-Item -Recurse (Join-Path $root 'converter\plugins_h1mcc') (Join-Path $out 'tools\plugins_h1mcc')
# Halo 3, ODST, Reach and Halo 4 (MCC) layouts: Assembly's MCC plugins, gaps filled from its Xbox 360 set (from_xbox\).
foreach ($p in 'plugins_h3mcc', 'plugins_odstmcc', 'plugins_reachmcc', 'plugins_h4mcc') {
    Copy-Item -Recurse (Join-Path $root "converter\$p") (Join-Path $out "tools\$p")
}
$src = Join-Path $out 'tools\source\H2Convert'
New-Item -ItemType Directory -Force $src | Out-Null
Copy-Item (Join-Path $conv '*.cs'), (Join-Path $conv '*.csproj') $src
# Our changes to Reclaimer (GPL-3.0; built into H2Convert.exe), as a patch on its upstream commit.
Copy-Item -Recurse (Join-Path $root 'converter\reclaimer_patch') (Join-Path $out 'tools\source\reclaimer_patch')
# The HALO RING logo's generator (tools\halo_ring_logo.png is its output).
Copy-Item (Join-Path $root 'converter\title\make_logo.py') (Join-Path $out 'tools\source')
New-Item -ItemType Directory -Force (Join-Path $out 'data') | Out-Null

$zip = Join-Path $dist "HaloRing-v$Version.zip"
if (Test-Path $zip) { Remove-Item $zip }
# Windows' own tar (bsdtar) writes a standard zip; Windows PowerShell 5.1's Compress-Archive stores
# backslashes in entry names, which some unzip tools reject.
& "$env:SystemRoot\System32\tar.exe" -a -c -f $zip -C $dist (Split-Path -Leaf $out)
if ($LASTEXITCODE -ne 0) { throw 'zip failed' }
$mb = [math]::Round((Get-Item $zip).Length / 1MB, 1)
Write-Host "Done: $zip ($mb MB)"
