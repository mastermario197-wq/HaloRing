# HALO RING EARLY BETA

Halo.. in Elden ring?? Yup. This requires your own legally obtained version of Halo MCC (with all halo
games installed) and Elden Ring.

**[Download HALO RING EARLY BETA](https://github.com/mastermario197-wq/HaloRing/releases/latest/download/HALO-RING-EARLY-BETA.zip)** (or see [all releases](https://github.com/mastermario197-wq/HaloRing/releases)). Unzip it, run `Setup.bat`, then start the game with `haloring.me3`.

Co-op is possible with Seamless Co-op, but you must install it from the owner's page:
[Seamless Co-op (Elden Ring) at Elden Ring Nexus - Mods and Community](https://www.nexusmods.com/eldenring/mods/510).

Got something to share about the mod? [Tell me here](https://docs.google.com/forms/d/e/1FAIpQLSerz0Wr5Fmp5IpZ_yfWP77ZeZeWCfh-qUqdc5kMyBwB9yCEXA/viewform?usp=publish-editor).

## About this repository

Source code of HALO RING EARLY BETA, an Elden Ring mod: play Elden Ring as Master Chief, in first person, with the
guns, HUD, shields, movement and sounds of the Halo games.

No content from any Halo game or from Elden Ring is in this repository or in the released mod. The
included converter builds the mod's data on the player's PC from their own copy of Halo: The Master
Chief Collection (and Elden Ring, for the title screen).

This is the current development code: the HaloRing v3.1 release plus newer gameplay work (hologram
decoy, camo legs, sprinting with every gun). (The
converter's source as shipped in v3.1 is also inside that release zip, under tools/source.)

The player-facing instructions are in [package/README.txt](package/README.txt).

## What is here

| Folder | What it is |
| --- | --- |
| `src/` | The mod: a Rust DLL (`halomod_rs.dll`) that the [me3](https://github.com/garyttierney/me3) mod loader loads into Elden Ring. |
| `vendor/hudhook/` | [hudhook](https://github.com/veeenu/hudhook) 0.9.3 (MIT), vendored copy. |
| `converter/H2Convert/` | The converter (C#, .NET 10): reads the player's own Halo map files and writes the mod's data. |
| `converter/H2Convert/native/` | Unmodified third-party binaries from their official releases: [vgmstream](https://github.com/vgmstream/vgmstream) (ISC, licence in `COPYING`) and libvorbis (BSD). |
| `converter/plugins*/` | Halo tag layouts in Assembly's plugin format (from [Assembly](https://github.com/XboxChaos/Assembly)). |
| `converter/reclaimer_patch/` | This mod's changes to [Reclaimer](https://github.com/Gravemind2401/Reclaimer) (GPL-3.0), which the converter is built with. |
| `package/` | Everything else that goes into the release zip: setup and launch scripts, me3 profile, README. |

How to build it: [BUILDING.md](BUILDING.md).

## Licences

The converter (`converter/`) is built with Reclaimer and is therefore released under the GPL-3.0
(`converter/LICENSE-GPL-3.0.txt`). Third-party code keeps its own licence (see the table above and
`package/tools/CREDITS.txt`).
