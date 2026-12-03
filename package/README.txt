HALO RING
=========

Play Elden Ring as Master Chief, in first person (the mod's own camera): Halo 2's guns, grenades,
shields, HUD, movement and sounds, Chief's arms and legs, Halo 2's explosions, Halo 2's death camera (no YOU DIED: Chief's
death line, then you're back at your last grace), Torrent as the Warthog, the Master Chief
Collection's menu sounds, Halo music in place of Elden Ring's whole soundtrack (each area and boss has
its own track from Halo CE, 2, 3, ODST or Reach, played Halo-style: a few minutes, then quiet), a
HALO RING title screen with a Halo menu, and Halo loading screens with Halo quotes. During Elden
Ring's cutscenes the guns and
HUD are hidden. Plus the guns of Halo: Combat Evolved, Halo 3, Halo 3: ODST,
Halo: Reach and Halo 4, each with its own models, arms, animations, sounds and HUD (the HUD
follows the gun in your right hand). Sites of grace are Halo 4's Cortana terminals: Chief plugs
Cortana's chip into them, and resting opens a Halo menu (Pass time, a random Halo quote between
Chief, Cortana, Sgt. Johnson and the Arbiter, Leave) in place of Elden Ring's grace menu. Roundtable
Hold's grace stays as it is. The graces themselves are gone: only the terminals stand there.

Nothing from any Halo game is included. Setup builds it all from YOUR OWN copy of Halo: The Master
Chief Collection.

What's new in each version: UPDATES.txt.


WHAT YOU NEED
-------------
- Elden Ring 1.17.2 on Steam (the mod checks the game version and stays off on any other).
- Halo: The Master Chief Collection on Steam, with Halo 2 installed (Setup finds it in your Steam
  libraries). Only the original models and sounds are used, never the Anniversary ones.
    Halo 2                15 guns, labelled "(Halo 2)", plus Master Chief, the HUD, movement,
                          grenades, the Warthog and the effects.
- The other games' guns come from whichever of these you have installed in the Master Chief
  Collection (Steam: right-click it > Manage > DLC):
    Halo: Combat Evolved  10 guns, labelled "(CE)", with their original sounds, and the
                          flashlight's look (its rings; without CE it is a plain beam).
    Halo 3                25 guns, labelled "(Halo 3)", including the Gravity Hammer and the
                          carried turrets (Machine Gun Turret, Plasma Cannon, Missile Pod,
                          Flamethrower).
    Halo 3: ODST          the Silenced SMG and the Silenced Magnum, labelled "(ODST)", in the
                          Rookie's gloves.
    Halo: Reach           23 guns, labelled "(Reach)", in Noble Six's arms.
    Halo 4                27 guns, labelled "(Halo 4)", in Chief's Halo 4 arms, with Halo 4's
                          own sounds (from its Wwise sound banks) and HUD.
  Every gun is kept, so there are duplicates like "Shotgun (CE)", "Shotgun (Halo 3)" and
  "Shotgun (Reach)". CE, ODST, Reach and Halo 4 guns can't be dual wielded; Halo 3's follow Halo 3's
  rules.
  Halo 3, ODST and Reach guns use their own games' sounds (from the Master Chief Collection's FMOD
  banks), Halo 4's its Wwise ones; they borrow Halo 2's bullet and explosion effects.
- The title screen plays Halo 2's main menu music (Setup builds it from Halo 2's mainmenu map; it
  fades out when you load in). Elden Ring's own title music is silenced by the title folder.
- Selecting things in Elden Ring's menus clicks like the Master Chief Collection's menus (Setup builds
  it from both games' own sound banks).
- me3, the mod loader: https://github.com/garyttierney/me3 (install it; it opens .me3 files).
  Nothing else: the first-person camera is the mod's own.


INSTALL
-------
1. Unzip this folder anywhere (for example Documents\HaloRing). Keep the folder together.
   Updating from "Halo 2: Elden Ring" (v1.17 or older; the mod's old name): unzip into your old folder
   (or copy its data and settings folders here) and start it with haloring.me3 from now on. Your Halo
   save (ER0000_halo.sl2) and saved loadouts carry over.
   From v1.17 or older: run Setup.bat again after updating (it rebuilds Halo CE's music, which was
   buzzy, and Halo 3's Needler, whose needles were white).
   From v1.19 on the first-person camera is the mod's own: delete the old "erfps2" folder.
2. Run Setup.bat. It finds the Master Chief Collection (or asks you for its folder) and builds the
   data folder. With every game installed it takes about 10 minutes and makes about 370 MB; Halo 2
   alone takes a minute or two and makes about 75 MB.
3. Optional, to play your own character: the mod uses a separate save, ER0000_halo.sl2, because it
   locks your level and runes. Copy ER0000.sl2 to ER0000_halo.sl2 in
   %APPDATA%\EldenRing\<your number>\  (your main save is never touched).
4. Start the game by opening haloring.me3 (double-click it), or run:
   me3 launch -g eldenring -p haloring.me3
5. The HALO RING title screen: Setup also makes it from your own Elden Ring's menu textures (only the
   logo changes). It needs me3 to have started the game once, so on a first install Setup says so:
   start the game once, quit, and run Setup.bat again. To keep the ELDEN RING title, delete
   title\menu.

Updating from an older version: unzip the new version over the old folder (your settings folder is
kept) and run Setup.bat again, so the new sounds and models are built too.


CONTROLS (controller)
---------------------
RT  shoot                         LT  throw grenade (fires the left gun when dual wielding)
A   jump                          B   melee (Halo 2: about one a second; dual wielding, it drops the left gun)
    Hold B at an enemy's critical spot to assassinate it, Halo: Reach style ("Hold B to assassinate"
    shows): right behind it, or in front of it once your hits have broken its stance. The camera cuts
    out and Noble Six plays one of Reach's own assassinations with his knife (the Energy Sword's with
    the sword in hand, a pounce from the air, the ones against Elites on tall enemies).
    Big enemies (golems, giants) and bosses only once they are staggered. A plain enemy dies to it; a
    big one or a boss loses a large share of its health.
    Parry: press B just as an enemy's blow is about to land (about a dagger parry's timing). The blow
    does no harm, the enemy is staggered, and you can assassinate it from the front.
X   tap: reload / hold: pick up the gun in front of you. Elden Ring's items are off (no flasks:
    Chief's shield heals him; no pouch either).
Y   tap: switch weapons / hold: dual wield the gun in front of you
    With an Elden Ring prompt on screen (door, fog wall, item, talk), Y is the game's interact. At a
    grace (a Cortana terminal) Y uploads Cortana; at one you haven't found yet, Chief presses its
    panel and the terminal is activated. Resting there opens the terminal's menu: up / down
    choose, A picks, B leaves (Chief takes Cortana back). If Melina comes to talk, the menu waits
    until she's done.
    While talking, A goes to the game too, until you walk off with the left stick.
LB  switch grenade type           RB  use your armor ability, or the Halo 3 equipment you carry
                                    first (holding Reach's Plasma Repeater: vent its heat)
D-pad left / right  choose an armor ability     D-pad down  flashlight on / off (Halo CE's, no battery)
R3  zoom                          L3  crouch
D-pad up  the vehicle menu: left / right choose, A calls it, B or D-pad up closes the menu.
          Ghost (Halo: Combat Evolved), Warthog (Halo 2), Mongoose (Halo 3), Banshee (Halo: Reach),
          each built from its own game by Setup (greyed out when that game isn't set up). Riding,
          the menu swaps to another vehicle on the spot, or "Get off" (a flying Banshee lands first;
          as in Elden Ring, there must be room to step off). The mod keeps the Spectral Steed Whistle
          in your quick items (once Melina has given it to you).
Driving: left stick drives, B is the boost, L3 is the horn (Warthog, Mongoose). No jumping.
Flying the Banshee, as in Halo 3 and Reach: the left stick flies toward where you look (look up to
          climb, down to dive; back slows and reverses, sideways strafes), LT (or B) boosts, A with
          the stick left or right does a barrel roll, A with it back a flip. Let go and it hovers.
Vehicles run people over: anyone in the way of a fast vehicle is hurt or killed and thrown.
Ladders, Halo style: walk into a ladder, at its bottom or its top, and Chief grabs it (no prompt, as
in Halo); keep pushing and he goes on the way he came. On the ladder, push forward looking up (or level) to
climb and looking down to go down; pull back for the opposite. At the top and bottom he steps off.
A slides down. Your gun stays in your hands.
Turrets and other carried weapons (Halo 3 / Reach): hold X to pick one up. Your gun goes on your
back and the camera moves behind Chief; you walk slower, can't crouch or throw grenades. Tap Y (or
run out of ammo) to drop it and get your gun back.
Hold View (Back) for 1 second: hand all buttons back to Elden Ring (and again to return).

ARMOR ABILITIES AND EQUIPMENT (3.0)
Every armor ability from Halo: Reach and Halo 4 (12, no duplicates), always on the HUD (low on the
left: its name and its energy). D-pad left / right (arrow keys) choose one, RB (Left Shift) uses it.
  Halo: Reach  Sprint (hold), Jet Pack (hold), Hologram (a copy of you runs ahead), Active Camo
               (press on / off; you turn see-through and enemies lose track of you until you attack
               or it runs out; you can still be hurt), Armor Lock (hold: you can't move or shoot,
               nothing hurts you), Drop Shield (a bubble that heals you and stops shots from
               outside), Evade (a quick dodge the way you push the stick)
  Halo 4       Promethean Vision (press on / off: enemies seen through walls), Hardlight Shield (hold:
               stops hits from the front, you walk slower), Regeneration Field (heals you inside it),
               Autosentry (press on / off: a turret beside you shoots enemies), Thruster Pack
               (a dash, in the air too)
Each one has its own energy, as in Halo; Armor Lock, Drop Shield, Regeneration Field, Hardlight Shield,
Autosentry and Thruster Pack show Chief in third person while they play, as Halo's own camera does.
Halo 3's equipment drops from enemies now and then (bosses always): walk over it to pick it up (one
at a time). RB (Left Shift) uses it before your ability; its name shows in gold under the ability.
  Bubble Shield, Regenerator, Trip Mine, Power Drainer, Flare, Radar Jammer, Grav Lift, Deployable
  Cover, Auto Turret, Invincibility (10 s), Active Camo (10 s).


CONTROLS (keyboard and mouse)
-----------------------------
Works with or without a controller plugged in (you can switch between them at any time).
W A S D      move                       Mouse        look (Elden Ring's own mouse camera)
Left click   shoot                      Right click  zoom
Space        jump                       Left Ctrl    crouch (in the Warthog: the horn)
G            throw grenade              F            switch grenade type
Q            melee (hold Q at an enemy's critical spot to assassinate it; tap it as an enemy swings
             to parry; in the Warthog: boost)
R            tap: reload / hold: pick up the gun in front of you
E            same as R, but with an Elden Ring prompt on screen (grace, door, item, talk) it's the
             game's interact
Tab          tap: switch weapons / hold: dual wield the gun in front of you
Mouse wheel  switch weapons
Left Shift   armor ability / equipment  Left / Right arrows  choose an armor ability
T            flashlight                 H            the vehicle menu (A / D choose, Space calls,
                                                     Q closes; flying: G boosts, Space with A / D
                                                     rolls, Space with S flips)
Esc          the pause menu (see PAUSE MENU below)
During play the mod keeps these keys and mouse buttons from Elden Ring, so the
Tarnished doesn't also attack, dodge or use items. To change a key: pause menu > Settings > Controls.


PAUSE MENU
----------
Start (Esc) opens HaloRing's pause menu, in the Master Chief Collection's style:
  Resume        back to the game
  Status        Elden Ring's Status screen (B comes back to the menu)
  Messages, Multiplayer   greyed: the mod plays offline
  Settings      Field of view: a slider (Left / Right, or A / D), seen at once behind the menu.
                Controls: every Halo control's key and controller button. Pick one with A (Enter),
                then press the new key or button; a control already on it takes the old one. Esc or
                Start cancels. Restore defaults puts them all back. Controller changes apply in play;
                menus keep A to select and B to go back.
                Elden Ring options: the game's own System screen (graphics, sound, display, and so on).
  Quit          to the title screen or to the desktop; the game saves first, as Elden Ring's own
                Quit Game does.
Your choices are saved in the settings folder (halomod_look.txt fov=, halomod_kbm.txt, halomod_pad.txt).
pause_menu=0 in halomod_hud.txt brings back Elden Ring's own pause menu.


CO-OP (optional)
----------------
Play Halo Ring with friends through Seamless Co-op. Single player doesn't need any of this.
1. Install Seamless Co-op (LukeYui's mod, from Nexus Mods) yourself: extract it into your Elden Ring
   Game folder so that SeamlessCoop\ersc.dll is there. Halo Ring doesn't include it, and you don't
   need its own launcher. Everyone playing together needs Halo Ring and Seamless Co-op.
2. Run "Co-op Setup.bat" once. It finds Seamless Co-op and asks for a co-op password: everyone
   playing together must use the same one.
3. Start co-op with "Play Halo Ring Co-op.bat" (not haloring.me3).
4. Rest at a terminal once: Seamless Co-op hands out its co-op items there.
5. Pause menu > Multiplayer:
     Open my world     host: your friends can then join you
     Join a friend     join a friend's world (they open theirs first)
     Invade a world    join someone's world as an invader
     Leave session     leave the session, or send everyone home if you're the host
     Game rules        Seamless Co-op's rules (PvP, friendly fire)
   Each one brings up Seamless Co-op's own list for it: pick the option there with A. The line at
   the bottom says whether you are hosting or in someone's world; the players in the session are
   listed under the options. With the normal haloring.me3 launch, Multiplayer stays greyed.
Your co-op character is separate: the first time, it starts as a copy of your Halo Ring save
(ER0000.hrc). Your normal Seamless Co-op save (ER0000.co2) and its settings are never touched (the
co-op launcher sets the save and password for each start and puts Seamless Co-op's settings back).


TESTER TOOLS (optional)
-----------------------
The "Tester tools" folder has double-click tools for testing while the game runs: drop every gun (or
one game's) in front of you, unlock every Site of Grace, bring defeated bosses back, god mode on/off.
They change the loaded character, so back up your save first. Its README.txt says what each does.

SETTINGS (optional)
-------------------
Text files in the "settings" folder, named halomod_<name>.txt, one "key=value" per line:
  halomod_loadout.txt    the guns you start with, e.g.  battle_rifle, sniper_rifle  (default SMG + Magnum)
  halomod_title.txt      menu=random  (the Halo main menu behind the title screen: random each start,
                         or always one of h1 h2 h3 odst reach h4; off: Elden Ring's background)
  halomod_sound.txt      volume=1.0   enabled=1   menu_music=1 (0: no Halo 2 title music)
                         halo_music=1  (0: Elden Ring's own soundtrack instead of the Halo tracks)
  halomod_viewmodel.txt  fov=70   legs=1   legs_back=0.25  (metres the legs sit behind the camera)
                         ring=0  (1: the Halo ring in the sky)   depth=1   enabled=1
  halomod_warthog.txt    enabled=1   camera_distance=6.5   camera_height=2.2  (the Warthog's chase camera)
                         ghost_camera_distance=5.2  mongoose_camera_distance=4.6  banshee_camera_distance=8.5
                         (and ..._camera_height= for each)
  halomod_ladder.txt     mode=halo  (mode=game: Elden Ring's rung-by-rung climb)   speed=2.6  (m/s)
                         grab=auto  (grab=y: press Y at a ladder instead of walking into it)
  halomod_movement.txt   enabled=1  (0: Elden Ring's own movement)   scale=body  (Halo 2's speeds and jump
                         at your character's size; scale=halo: Halo's absolute metres, about 20% faster)
  halomod_pickups.txt    weapon_chance=0.6   grenade_chance=0.25  (how often enemies drop them, 0..1)
  halomod_look.txt       enabled=1  (Halo 2's look on the right stick; 0: Elden Ring's camera)
                         sensitivity=1   invert=0   aim_assist=1  (Halo 2's magnetism and autoaim)
                         fov=   (the first-person view across the screen in degrees, 60-130; unset: a
                                 view 90 degrees tall, as the mod is tuned for)
                         vertical=1.75  (up/down look speed, times Halo 2's)
                         look_up=85  look_down=70  (how far you can look up and down, degrees)
  halomod_kbm.txt        keyboard and mouse keys, e.g.  jump=SPACE   melee=V   fire=LMB   enabled=1
                         names: forward back left right jump crouch fire zoom grenade melee reload use
                         switch_weapon switch_grenade flashlight warthog (the vehicle menu) ability ability_prev
                         ability_next; keys: a letter or digit, LMB RMB
                         MMB MB4 MB5 TAB ENTER SPACE LSHIFT RSHIFT LCTRL RCTRL LALT CAPS BACKSPACE UP DOWN
                         LEFT RIGHT F1-F12. enabled=0 turns keyboard controls off. (Pause menu > Settings >
                         Controls writes this file for you.)
  halomod_pad.txt        controller buttons, e.g.  jump=RB   flashlight=A  (names: jump melee reload
                         switch_weapon switch_grenade flashlight grenade fire crouch zoom warthog ability
                         ability_prev ability_next; buttons: A B X Y LB RB LT RT LS RS DPAD_UP DPAD_DOWN
                         DPAD_LEFT DPAD_RIGHT). Pause menu > Settings > Controls
                         writes it.
  halomod_hud.txt        elden_prompts=1  (bring back Elden Ring's own "Y" prompts: doors, items, people)
                         elden_popups=1   (bring back Elden Ring's tutorial pop-ups and item pick-up list)
                         title_menu=0     (Elden Ring's own title screen menu instead of the Halo one)
                         halo_loading_screens=0  (Elden Ring's own loading screens instead of Halo's)
  halomod_hud.txt        hide_elden_hud=1   safe_area=0  (with Elden Ring's HUD hidden, boss health
                         bars are drawn in Halo 2's style instead; hide_elden_hud=0 brings back the game's)
                         crosshair=halo2  (every gun's crosshair at Halo 2's height, a little below
                         the centre; crosshair=center puts it at the middle of the screen)
  halomod_shield.txt     shield_fraction=1.0  (how much damage a full shield soaks, of your max HP;
                         your health soaks 30/70 of that again)
  halomod_damage.txt     scale=0.55   guns=1.3   grenades=2   melee=3  (melee includes the sword;
                         scale applies to everything, the others multiply on top of it)
                         h2=1  ce=1  h3=2  odst=2  reach=2  h4=2  (each game's guns, on top of guns=)
Your shots hurt everything, friendly characters included, and an enemy you hit turns on you.
Your guns, ammo and grenades are remembered per character (settings\halomod_saved_loadout.txt) and
given back when you load that character again; the loadout file only sets what a new character starts with.
Guns by name: magnum, smg, battle_rifle, shotgun, sniper_rifle, rocket_launcher, plasma_pistol,
plasma_rifle, brute_plasma_rifle, needler, carbine, beam_rifle, brute_shot, fuel_rod, energy_sword.
The other games' guns: the name with the game in front, e.g. ce_pistol, ce_assault_rifle,
h3_assault_rifle, h3_battle_rifle, h3_spartan_laser, h3_gravity_hammer, odst_smg, odst_magnum,
reach_dmr, reach_needle_rifle, reach_focus_rifle, h4_assault_rifle, h4_light_rifle (the full lists are in the data folder's
weapons_<game>.txt files, one [name] per gun).


IF SOMETHING'S WRONG
--------------------
- halomod.log (next to the mod) says what the mod did: which data it loaded, what failed.
- No guns or HUD: run Setup.bat again; check the setup_*.log files in the data folder.
- Elden Ring updated: the mod waits for a matching update (it logs "Exe hash MISMATCH").
- Low memory crashes: let Windows manage the page file (Settings > System > About > Advanced system
  settings > Performance > Advanced > Virtual memory > "Automatically manage...").


CREDITS
-------
Halo: Combat Evolved, Halo 2, Halo 3, Halo 3: ODST, Halo: Reach, Halo 4 and the Master Chief Collection are
(c) Microsoft / Bungie / 343 Industries; their content is read from your own copy and never distributed.
Elden Ring is (c) FromSoftware / Bandai Namco. Fan-made, not affiliated with either.
See tools\CREDITS.txt for the libraries and tools the mod uses.
