# HaloRing - setup.
# Builds the mod's data (guns, Chief, the Warthog, effects, sounds, HUD) from YOUR OWN copy of
# Halo: The Master Chief Collection: Halo 2 always, plus Halo: Combat Evolved, Halo 3, Halo 3: ODST,
# Halo: Reach and Halo 4 when they're installed in it. Nothing from any Halo game ships with the mod.

$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$tool = Join-Path $here 'tools\H2Convert.exe'
$data = Join-Path $here 'data'

Write-Host ''
Write-Host '  HaloRing - setup' -ForegroundColor Green
Write-Host '  Builds the mod from your own Halo: The Master Chief Collection (up to 10 minutes).'
Write-Host ''

if (-not (Test-Path $tool)) { throw "tools\H2Convert.exe is missing. Unzip the whole mod folder and try again." }

# Steam's library folders (for the Master Chief Collection and Elden Ring).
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

# The Master Chief Collection with its Halo 2 installed: in your Steam libraries, else ask.
$h2Maps = 'halo2\h2_maps_win64_dx11'
function Test-Mcc($dir) { $dir -and (Test-Path (Join-Path $dir "$h2Maps\single_player_shared.map")) }
$mcc = Get-SteamLibraries | ForEach-Object { Join-Path $_ 'steamapps\common\Halo The Master Chief Collection' } |
    Where-Object { Test-Mcc $_ } | Select-Object -First 1
if (-not $mcc) {
    Write-Host '  The Master Chief Collection (with Halo 2 installed) was not found in your Steam libraries.'
    Write-Host '  Pick its folder, "Halo The Master Chief Collection".'
    Add-Type -AssemblyName System.Windows.Forms
    $dlg = New-Object System.Windows.Forms.FolderBrowserDialog
    $dlg.Description = 'Pick your "Halo The Master Chief Collection" folder (Halo 2 must be installed in it)'
    if ($dlg.ShowDialog() -ne [System.Windows.Forms.DialogResult]::OK) { throw 'No folder picked.' }
    $mcc = $dlg.SelectedPath
    # Also accept a folder inside it (halo2, or its maps folder).
    foreach ($up in 1..3) {
        if (Test-Mcc $mcc) { break }
        $mcc = Split-Path -Parent $mcc
    }
    if (-not (Test-Mcc $mcc)) {
        throw "Halo 2 isn't installed in that folder. Install Halo 2 in the Master Chief Collection (Steam: Manage > DLC), then run Setup again."
    }
}
Write-Host "  The Master Chief Collection: $mcc"
$maps = Join-Path $mcc $h2Maps
$shared = Join-Path $maps 'single_player_shared.map'
$delta = Join-Path $maps '05a_deltaapproach.map'
$fonts = Join-Path $mcc 'halo2\h2_fonts'

New-Item -ItemType Directory -Force -Path $data | Out-Null

function Run($label, [string[]]$arguments) {
    Write-Host "  - $label..."
    $log = Join-Path $data "setup_$($arguments[0]).log"
    & $tool @arguments *> $log
    if ($LASTEXITCODE -ne 0) { throw "$label failed (see $log)." }
}

Run "Halo 2's guns, movement and the HUD" @('runtime', $shared, $data, $fonts)
if (Test-Path $delta) {
    Run "Master Chief, Halo 2's gun models, the Warthog, effects and the Halo ring" @('viewmodel', $shared, $data, '--sky', $delta,
        '--sky-models', 'ring=ring:objects\cinematics\matte_paintings\bitmaps\delta_halo_close|objects\cinematics\matte_paintings\bitmaps\alpha_halo_space')
} else {
    Write-Host '    (05a_deltaapproach.map not found: no Halo ring in the sky)'
    Run "Master Chief, Halo 2's gun models, the Warthog and effects" @('viewmodel', $shared, $data)
}
Run "Halo 2's sounds" @('sounds', $shared, $data)
# The Halo main menus behind the HALO RING title (one at random each launch): where YOUR OWN Master
# Chief Collection keeps them (MCC\Content\Movies, played in place by the game's own Bink library;
# nothing is copied). Optional: without them the title has Elden Ring's background.
$movies = Join-Path $mcc 'MCC\Content\Movies'
$menuLines = @(
    @('h1', 'FMS_h1_bg.bk2'), @('h2', 'FMS_h2_bg.bk2'), @('h3', 'FMS_h3_bg.bk2'),
    @('odst', 'FMS_h3odst_bg.bk2'), @('reach', 'FMS_hr_bg.bk2'), @('h4', 'FMS_h4_bg.bk2')
) | Where-Object { Test-Path (Join-Path $movies $_[1]) } | ForEach-Object { "$($_[0])`t$(Join-Path $movies $_[1])" }
if ($menuLines) {
    Set-Content -Path (Join-Path $data 'menus.txt') -Value $menuLines -Encoding UTF8
    Write-Host "  - $(@($menuLines).Count) Halo main menus for the title screen"
} else {
    Write-Host '    (no Halo main menu videos in your Master Chief Collection: the title keeps its background)' -ForegroundColor Yellow
}
# Halo 2's main menu music for the title screen (Windows' own WMA decoder reads it). Optional: without
# it the title is quiet.
$mainmenu = Join-Path $maps 'mainmenu.map'
if (Test-Path $mainmenu) {
    Write-Host '  - the main menu music...'
    & $tool menumusic $mainmenu $data *> (Join-Path $data 'setup_menumusic.log')
    if ($LASTEXITCODE -ne 0) { Write-Host "    The menu music wasn't made (see data\setup_menumusic.log)." -ForegroundColor Yellow }
}
# The other games' menu music (Halo CE, 3, ODST, Reach, 4), each with its menu behind the title: the
# Master Chief Collection's own, from its MCC folder. Optional: without it the title plays Halo 2's.
Write-Host "  - the other games' menu music..."
& $tool titlemusic $mcc $data *> (Join-Path $data 'setup_titlemusic.log')
if ($LASTEXITCODE -ne 0) { Write-Host "    The other games' menu music wasn't made (see data\setup_titlemusic.log)." -ForegroundColor Yellow }
# Halo loading screens (a random one with a Halo quote on each of Elden Ring's loads): the Master
# Chief Collection's own loading screen art, from its Data\UI\texturepacks. Optional: without them the
# loads keep Elden Ring's screens.
Write-Host '  - the Halo loading screens...'
& $tool loadscreens $mcc $data *> (Join-Path $data 'setup_loadscreens.log')
if ($LASTEXITCODE -ne 0) { Write-Host "    The Halo loading screens weren't made (see data\setup_loadscreens.log)." -ForegroundColor Yellow }

foreach ($f in 'viewmodels.bin', 'sounds.bin', 'hudpack.bin', 'weapons.txt', 'movement.txt') {
    if (-not (Test-Path (Join-Path $data $f))) { throw "data\$f wasn't made; see the setup_*.log files in data." }
}

# The other games' guns, from the Master Chief Collection's original Halo: Combat Evolved, Halo 3,
# Halo 3: ODST, Halo: Reach and Halo 4. Each game is all or nothing, and a game you haven't installed in the
# Master Chief Collection is skipped (the mod then has the guns of the games you have).
$games = @(
    @{ Name = "Halo: Combat Evolved's guns"; Short = 'Halo: Combat Evolved'; Map = 'halo1\maps\bloodgulch.map'
       Steps = @('runtime_ce', 'viewmodel_ce', 'sounds_ce')
       Files = @('weapons_ce.txt', 'viewmodels_ce.bin', 'sounds_ce.bin', 'hud_ce.txt', 'hudpack_ce.bin') },
    @{ Name = "Halo 3's guns (a few minutes)"; Short = 'Halo 3'; Map = 'halo3\maps\sandbox.map'
       Steps = @('runtime_h3', 'viewmodel_h3', 'sounds_h3')
       Files = @('weapons_h3.txt', 'viewmodels_h3.bin', 'sounds_h3.bin', 'hud_h3.txt', 'hudpack_h3.bin') },
    @{ Name = "Halo 3: ODST's silenced SMG and Magnum"; Short = 'Halo 3: ODST'; Map = 'halo3odst\maps\h100.map'
       Steps = @('runtime_odst', 'viewmodel_odst', 'sounds_odst')
       Files = @('weapons_odst.txt', 'viewmodels_odst.bin', 'sounds_odst.bin', 'hud_odst.txt', 'hudpack_odst.bin') },
    @{ Name = "Halo: Reach's guns (a few minutes)"; Short = 'Halo: Reach'; Map = 'haloreach\maps\forge_halo.map'
       Steps = @('runtime_reach', 'viewmodel_reach', 'sounds_reach')
       Files = @('weapons_reach.txt', 'viewmodels_reach.bin', 'sounds_reach.bin', 'hud_reach.txt', 'hudpack_reach.bin') },
    # Halo 4: Forge Erosion has every gun; Chief's armoured hands come from the campaign's m020. Its
    # sounds are Wwise (halo4\sound\pc), decoded with tools\vgmstream.
    @{ Name = "Halo 4's guns (a few minutes)"; Short = 'Halo 4'; Map = 'halo4\maps\ca_forge_erosion.map'
       Steps = @('runtime_h4', 'viewmodel_h4', 'sounds_h4')
       Files = @('weapons_h4.txt', 'viewmodels_h4.bin', 'sounds_h4.bin', 'hud_h4.txt', 'hudpack_h4.bin') }
)
foreach ($g in $games) {
    $map = Join-Path $mcc $g.Map
    if (-not (Test-Path $map)) {
        Write-Host "    ($($g.Short) isn't installed in your Master Chief Collection: its guns are left out)"
        continue
    }
    Write-Host "  - $($g.Name)..."
    $ok = $true
    foreach ($step in $g.Steps) {
        $log = Join-Path $data "setup_$step.log"
        & $tool $step $map $data *> $log
        if ($LASTEXITCODE -ne 0) { $ok = $false; Write-Host "    failed (see $log)" -ForegroundColor Yellow; break }
    }
    if (-not $ok -or ($g.Files | Where-Object { -not (Test-Path (Join-Path $data $_)) })) {
        # Half a set would show guns without models or sounds.
        $g.Files | ForEach-Object { Remove-Item (Join-Path $data $_) -ErrorAction SilentlyContinue }
        Write-Host "    $($g.Short)'s guns left out." -ForegroundColor Yellow
    }
}

# The armor abilities and Halo 3 equipment (version 3.0): Noble Six and Halo 4 Chief playing their
# abilities in third person, the Drop Shield bubble, the Hardlight Shield, the Autosentry, and Halo 3's
# equipment as it lies on the ground and when it is used. The converter names its output after the
# game, so each is built in its own folder and renamed (viewmodels_<game>_ability.bin). Optional:
# without one the abilities still work, unseen.
$abilityPacks = @(
    @{ Short = 'Halo: Reach'; Map = 'haloreach\maps\forge_halo.map'; Step = 'viewmodel_reach'; Only = 'body:reach_ability'; From = 'viewmodels_reach.bin'; To = 'viewmodels_reach_ability.bin' },
    @{ Short = 'Halo 4'; Map = 'halo4\maps\ca_forge_erosion.map'; Step = 'viewmodel_h4'; Only = 'body:h4_ability'; From = 'viewmodels_h4.bin'; To = 'viewmodels_h4_ability.bin' },
    @{ Short = 'Halo 3'; Map = 'halo3\maps\sandbox.map'; Step = 'viewmodel_h3'; Only = 'equip:h3'; From = 'viewmodels_h3.bin'; To = 'viewmodels_h3_ability.bin' }
)
Write-Host '  - the armor abilities and Halo 3 equipment (a couple of minutes)...'
foreach ($a in $abilityPacks) {
    $map = Join-Path $mcc $a.Map
    if (-not (Test-Path $map)) { continue }
    $tmp = Join-Path $data "ability_build_$($a.Step)"
    New-Item -ItemType Directory -Force $tmp | Out-Null
    $log = Join-Path $data "setup_$($a.Step)_ability.log"
    & $tool $a.Step $map $tmp --only $a.Only *> $log
    $built = Join-Path $tmp $a.From
    if ($LASTEXITCODE -eq 0 -and (Test-Path $built)) {
        Move-Item -Force $built (Join-Path $data $a.To)
    } else {
        Write-Host "    $($a.Short)'s ability models weren't made (see $log)." -ForegroundColor Yellow
    }
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}

# Halo music in place of Elden Ring's soundtrack, from all five games' own music (a few minutes;
# Halo CE's through the Master Chief Collection's own FMOD). Optional: without it Elden Ring keeps
# its music. A game you haven't installed just leaves its tracks out.
Write-Host '  - Halo music for Elden Ring (a few minutes)...'
$musicLog = Join-Path $data 'setup_music.log'
& $tool music $mcc $data *> $musicLog
if ($LASTEXITCODE -ne 0) { Write-Host "    The music wasn't made (see $musicLog); Elden Ring keeps its own." -ForegroundColor Yellow }

# The terminals' "Listen to random Halo quote": Master Chief, Cortana, Sgt. Johnson and the Arbiter's exchanges
# from Halo: Combat Evolved, Halo 2 and Halo 3, their own voice lines and subtitles. Optional: without
# it the rest menu has no quote option.
Write-Host '  - Halo quotes for the terminals (a few minutes)...'
$quotesLog = Join-Path $data 'setup_quotes.log'
& $tool quotes $mcc $data *> $quotesLog
if ($LASTEXITCODE -ne 0) { Write-Host "    The quotes weren't made (see $quotesLog)." -ForegroundColor Yellow }

# The HALO RING title screen, made from YOUR OWN Elden Ring's menu textures (only the logo changes),
# and the English menu texts with the graces as Cortana terminals ("TERMINAL ACTIVATED" in blue).
# It reads the game's archives through me3's cache, so me3 must have started the game once.
function Find-EldenRing {
    foreach ($r in (Get-SteamLibraries)) {
        $g = Join-Path $r 'steamapps\common\ELDEN RING\Game'
        if (Test-Path (Join-Path $g 'eldenring.exe')) { return $g }
    }
    return $null
}
$er = Find-EldenRing
if ($er) {
    Write-Host '  - the HALO RING title screen, the terminal texts and the graces turned into terminals...'
    $titleLog = Join-Path $data 'setup_title.log'
    & $tool title $er (Join-Path $here 'tools\halo_ring_logo.png') (Join-Path $here 'title') $data *> $titleLog
    switch ($LASTEXITCODE) {
        0 { }
        3 { Write-Host '    Start the game once with haloring.me3, then run Setup.bat again for the HALO RING title screen.' -ForegroundColor Yellow }
        default { Write-Host "    The title screen wasn't made (see $titleLog); the game keeps its own." -ForegroundColor Yellow }
    }
    # The Master Chief Collection's menu select click in Elden Ring's menus (from both games' own
    # sound banks; optional).
    Write-Host "  - MCC's menu click..."
    $clickLog = Join-Path $data 'setup_menusound.log'
    & $tool menusound $er $mcc (Join-Path $here 'title') *> $clickLog
    if ($LASTEXITCODE -ne 0) { Write-Host "    Elden Ring's menu click stays (see $clickLog)." -ForegroundColor Yellow }
} else {
    Write-Host '    (Elden Ring not found in your Steam libraries: the title screen stays ELDEN RING)' -ForegroundColor Yellow
}
$mb = [math]::Round(((Get-ChildItem $data -File | Measure-Object Length -Sum).Sum / 1MB), 0)
Write-Host ''
Write-Host "  Done: $mb MB of Halo data in $data" -ForegroundColor Green
Write-Host '  Next: start the game with haloring.me3 (see README.txt).'
Write-Host ''
