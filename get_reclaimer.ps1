# Clones Reclaimer (GPL-3.0, https://github.com/Gravemind2401/Reclaimer) into external\Reclaimer at the
# commit this mod is based on and applies the mod's changes (converter\reclaimer_patch). Needs git.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$dir = Join-Path $root 'external\Reclaimer'
if (Test-Path (Join-Path $dir 'Reclaimer.sln')) { Write-Host "Reclaimer is already in $dir"; exit 0 }
git clone https://github.com/Gravemind2401/Reclaimer.git $dir
if ($LASTEXITCODE -ne 0) { throw 'git clone failed' }
git -C $dir checkout 36224d7
if ($LASTEXITCODE -ne 0) { throw 'git checkout failed' }
git -C $dir apply --whitespace=nowarn (Join-Path $root 'converter\reclaimer_patch\reclaimer_halomod.patch')
if ($LASTEXITCODE -ne 0) { throw 'applying the patch failed' }
Write-Host "Reclaimer ready in $dir"
