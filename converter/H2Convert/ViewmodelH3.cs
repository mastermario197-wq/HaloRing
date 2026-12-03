using System.IO;
using System.Numerics;
using System.Text.Json.Nodes;
using Reclaimer.Blam.Common;
using Reclaimer.Geometry;

namespace H2Convert;

/// <summary>
/// Halo 3's guns in first person, from the Master Chief Collection's halo3 maps (Sandbox has them all):
/// the weapon's first-person model (its weap "First Person" block, Chief's entry) on Chief's
/// first-person hands (the globals' "chief_multiplayer" representation in a multiplayer map), animated
/// by its first-person graph, whose animation data is in tag resources (AnimH3) and uses Halo 2's
/// codecs. Same pack format as Halo 2's (viewmodels_h3.bin).
/// </summary>
internal static partial class Viewmodel
{
    /// Halo 3 guns: pack key, weapon tag, the name the mod shows. (ODST's silenced SMG and Magnum come
    /// from ODST's maps, labelled "(ODST)".)
    public static readonly (string key, string tag, string name)[] H3Weapons =
    {
        ("h3_assault_rifle", @"objects\weapons\rifle\assault_rifle\assault_rifle", "Assault Rifle (Halo 3)"),
        ("h3_battle_rifle", @"objects\weapons\rifle\battle_rifle\battle_rifle", "Battle Rifle (Halo 3)"),
        ("h3_smg", @"objects\weapons\rifle\smg\smg", "SMG (Halo 3)"),
        ("h3_magnum", @"objects\weapons\pistol\magnum\magnum", "Magnum (Halo 3)"),
        ("h3_shotgun", @"objects\weapons\rifle\shotgun\shotgun", "Shotgun (Halo 3)"),
        ("h3_sniper_rifle", @"objects\weapons\rifle\sniper_rifle\sniper_rifle", "Sniper Rifle (Halo 3)"),
        ("h3_rocket_launcher", @"objects\weapons\support_high\rocket_launcher\rocket_launcher", "Rocket Launcher (Halo 3)"),
        ("h3_spartan_laser", @"objects\weapons\support_high\spartan_laser\spartan_laser", "Spartan Laser (Halo 3)"),
        ("h3_mauler", @"objects\weapons\pistol\excavator\excavator", "Mauler (Halo 3)"),
        ("h3_spiker", @"objects\weapons\rifle\spike_rifle\spike_rifle", "Spiker (Halo 3)"),
        ("h3_needler", @"objects\weapons\pistol\needler\needler", "Needler (Halo 3)"),
        ("h3_plasma_pistol", @"objects\weapons\pistol\plasma_pistol\plasma_pistol", "Plasma Pistol (Halo 3)"),
        ("h3_plasma_rifle", @"objects\weapons\rifle\plasma_rifle\plasma_rifle", "Plasma Rifle (Halo 3)"),
        ("h3_brute_plasma_rifle", @"objects\weapons\rifle\plasma_rifle_red\plasma_rifle_red", "Brute Plasma Rifle (Halo 3)"),
        ("h3_carbine", @"objects\weapons\rifle\covenant_carbine\covenant_carbine", "Covenant Carbine (Halo 3)"),
        ("h3_beam_rifle", @"objects\weapons\rifle\beam_rifle\beam_rifle", "Beam Rifle (Halo 3)"),
        ("h3_brute_shot", @"objects\weapons\support_low\brute_shot\brute_shot", "Brute Shot (Halo 3)"),
        ("h3_fuel_rod", @"objects\weapons\support_high\flak_cannon\flak_cannon", "Fuel Rod Gun (Halo 3)"),
        ("h3_sentinel_beam", @"objects\weapons\support_low\sentinel_gun\sentinel_gun", "Sentinel Beam (Halo 3)"),
        ("h3_energy_sword", @"objects\weapons\melee\energy_blade\energy_blade", "Energy Sword (Halo 3)"),
        ("h3_gravity_hammer", @"objects\weapons\melee\gravity_hammer\gravity_hammer", "Gravity Hammer (Halo 3)"),
        ("h3_flamethrower", @"objects\weapons\turret\flamethrower\flamethrower", "Flamethrower (Halo 3)"),
        ("h3_missile_pod", @"objects\weapons\turret\missile_pod\missile_pod", "Missile Pod (Halo 3)"),
        ("h3_machinegun_turret", @"objects\weapons\turret\machinegun_turret\machinegun_turret", "Machine Gun Turret (Halo 3)"),
        ("h3_plasma_cannon", @"objects\weapons\turret\plasma_cannon\plasma_cannon", "Plasma Cannon (Halo 3)"),
    };

    /// ODST's own guns (user, 2026-10-24: "only its own two guns"; the rest of its arsenal is Halo 3's),
    /// from ODST's Mombasa hub (h100), on the Rookie's first-person hands. Single-wield only.
    public static readonly (string key, string tag, string name)[] OdstWeapons =
    {
        ("odst_smg", @"objects\weapons\rifle\smg_silenced\smg_silenced", "Silenced SMG (ODST)"),
        ("odst_magnum", @"objects\weapons\pistol\automag\automag", "Silenced Magnum (ODST)"),
    };

    /// Reach's guns (Forge World has all 21 carried ones and both detachable turrets), on Noble Six's
    /// first-person hands (the globals' Spartan). Not dual wielded (user's rule).
    public static readonly (string key, string tag, string name)[] ReachWeapons =
    {
        ("reach_magnum", @"objects\weapons\pistol\magnum\magnum", "Magnum (Reach)"),
        ("reach_assault_rifle", @"objects\weapons\rifle\assault_rifle\assault_rifle", "Assault Rifle (Reach)"),
        ("reach_dmr", @"objects\weapons\rifle\dmr\dmr", "DMR (Reach)"),
        ("reach_shotgun", @"objects\weapons\rifle\shotgun\shotgun", "Shotgun (Reach)"),
        ("reach_sniper_rifle", @"objects\weapons\rifle\sniper_rifle\sniper_rifle", "Sniper Rifle (Reach)"),
        ("reach_grenade_launcher", @"objects\weapons\rifle\grenade_launcher\grenade_launcher", "Grenade Launcher (Reach)"),
        ("reach_rocket_launcher", @"objects\weapons\support_high\rocket_launcher\rocket_launcher", "Rocket Launcher (Reach)"),
        ("reach_spartan_laser", @"objects\weapons\support_high\spartan_laser\spartan_laser", "Spartan Laser (Reach)"),
        ("reach_target_locator", @"objects\weapons\pistol\target_laser\target_laser", "Target Locator (Reach)"),
        ("reach_plasma_pistol", @"objects\weapons\pistol\plasma_pistol\plasma_pistol", "Plasma Pistol (Reach)"),
        ("reach_needler", @"objects\weapons\pistol\needler\needler", "Needler (Reach)"),
        ("reach_plasma_rifle", @"objects\weapons\rifle\plasma_rifle\plasma_rifle", "Plasma Rifle (Reach)"),
        ("reach_plasma_repeater", @"objects\weapons\rifle\plasma_repeater\plasma_repeater", "Plasma Repeater (Reach)"),
        ("reach_needle_rifle", @"objects\weapons\rifle\needle_rifle\needle_rifle", "Needle Rifle (Reach)"),
        ("reach_spiker", @"objects\weapons\rifle\spike_rifle\spike_rifle", "Spiker (Reach)"),
        ("reach_concussion_rifle", @"objects\weapons\rifle\concussion_rifle\concussion_rifle", "Concussion Rifle (Reach)"),
        ("reach_focus_rifle", @"objects\weapons\rifle\focus_rifle\focus_rifle", "Focus Rifle (Reach)"),
        ("reach_plasma_launcher", @"objects\weapons\support_high\plasma_launcher\plasma_launcher", "Plasma Launcher (Reach)"),
        ("reach_fuel_rod", @"objects\weapons\support_high\flak_cannon\flak_cannon", "Fuel Rod Gun (Reach)"),
        ("reach_energy_sword", @"objects\weapons\melee\energy_sword\energy_sword", "Energy Sword (Reach)"),
        ("reach_gravity_hammer", @"objects\weapons\melee\gravity_hammer\gravity_hammer", "Gravity Hammer (Reach)"),
        ("reach_machinegun_turret", @"objects\vehicles\human\turrets\machinegun\weapon\machinegun_turret\machinegun_turret", "Machine Gun Turret (Reach)"),
        ("reach_plasma_turret", @"objects\vehicles\covenant\turrets\plasma_turret\weapon\plasma_turret\plasma_turret", "Plasma Turret (Reach)"),
    };

    /// Halo 4's guns (Forge Erosion, ca_forge_erosion, has every carried one), on Chief's Halo 4 hands
    /// (the globals' first-person hands model, its default variant: his armour over the techsuit).
    /// Tags are "storm_" (the game's code name). Not dual wielded (Halo 4 has none).
    public static readonly (string key, string tag, string name)[] H4Weapons =
    {
        ("h4_magnum", @"objects\weapons\pistol\storm_magnum\storm_magnum", "Magnum (Halo 4)"),
        ("h4_assault_rifle", @"objects\weapons\rifle\storm_assault_rifle\storm_assault_rifle", "Assault Rifle (Halo 4)"),
        ("h4_battle_rifle", @"objects\weapons\rifle\storm_br\storm_br", "Battle Rifle (Halo 4)"),
        ("h4_dmr", @"objects\weapons\rifle\storm_dmr\storm_dmr", "DMR (Halo 4)"),
        ("h4_sniper_rifle", @"objects\weapons\rifle\storm_sniper_rifle\storm_sniper_rifle", "Sniper Rifle (Halo 4)"),
        ("h4_shotgun", @"objects\weapons\rifle\storm_shotgun\storm_shotgun", "Shotgun (Halo 4)"),
        ("h4_saw", @"objects\weapons\rifle\storm_lmg\storm_lmg", "SAW (Halo 4)"),
        ("h4_railgun", @"objects\weapons\rifle\storm_rail_gun\storm_rail_gun", "Railgun (Halo 4)"),
        ("h4_sticky_detonator", @"objects\weapons\pistol\storm_sticky_detonator\storm_sticky_detonator", "Sticky Detonator (Halo 4)"),
        ("h4_rocket_launcher", @"objects\weapons\support_high\storm_rocket_launcher\storm_rocket_launcher", "Rocket Launcher (Halo 4)"),
        ("h4_spartan_laser", @"objects\weapons\support_high\storm_spartan_laser\storm_spartan_laser", "Spartan Laser (Halo 4)"),
        ("h4_target_designator", @"objects\weapons\pistol\storm_target_laser\storm_target_laser", "Target Designator (Halo 4)"),
        ("h4_plasma_pistol", @"objects\weapons\pistol\storm_plasma_pistol\storm_plasma_pistol", "Plasma Pistol (Halo 4)"),
        ("h4_needler", @"objects\weapons\pistol\storm_needler\storm_needler", "Needler (Halo 4)"),
        ("h4_covenant_carbine", @"objects\weapons\rifle\storm_covenant_carbine\storm_covenant_carbine", "Covenant Carbine (Halo 4)"),
        ("h4_beam_rifle", @"objects\weapons\rifle\storm_beam_rifle\storm_beam_rifle", "Beam Rifle (Halo 4)"),
        ("h4_concussion_rifle", @"objects\weapons\rifle\storm_concussion_rifle\storm_concussion_rifle", "Concussion Rifle (Halo 4)"),
        ("h4_fuel_rod", @"objects\weapons\support_high\storm_fuel_rod_cannon\storm_fuel_rod_cannon", "Fuel Rod Cannon (Halo 4)"),
        ("h4_energy_sword", @"objects\weapons\melee\storm_energy_sword\storm_energy_sword", "Energy Sword (Halo 4)"),
        ("h4_gravity_hammer", @"objects\weapons\melee\storm_gravity_hammer\storm_gravity_hammer", "Gravity Hammer (Halo 4)"),
        ("h4_light_rifle", @"objects\weapons\rifle\storm_forerunner_rifle\storm_forerunner_rifle", "Light Rifle (Halo 4)"),
        ("h4_suppressor", @"objects\weapons\rifle\storm_forerunner_smg\storm_forerunner_smg", "Suppressor (Halo 4)"),
        ("h4_binary_rifle", @"objects\weapons\rifle\storm_forerunner_sniper_rifle\storm_forerunner_sniper_rifle", "Binary Rifle (Halo 4)"),
        ("h4_scattershot", @"objects\weapons\rifle\storm_spread_gun\storm_spread_gun", "Scattershot (Halo 4)"),
        ("h4_boltshot", @"objects\weapons\pistol\storm_stasis_pistol\storm_stasis_pistol", "Boltshot (Halo 4)"),
        ("h4_incineration_cannon", @"objects\weapons\support_high\storm_forerunner_incineration_launcher\storm_forerunner_incineration_launcher", "Incineration Cannon (Halo 4)"),
        ("h4_machinegun_turret", @"objects\weapons\turret\storm_machinegun_turret\storm_machinegun_turret", "Machine Gun Turret (Halo 4)"),
    };

    public static (string key, string tag, string name)[] WeaponsFor(string game) => game switch
    {
        "odst" => OdstWeapons,
        "reach" => ReachWeapons,
        "h4" => H4Weapons,
        _ => H3Weapons,
    };

    /// Halo 4's hands: a model (hlmt) whose variant picks the armour; the region -> permutation choice
    /// used while the hands are added (null for the other games).
    static Dictionary<string, string> h3HandsChoice;
    /// Halo 4's Master Chief: his model (campaign maps hold its geometry) and his animation graph.
    const string H4Chief = @"objects\characters\storm_masterchief\storm_masterchief";

    /// The player representation whose hands and body each gen-3 game's guns use (matg Player
    /// Representation): ODST's Rookie ("odst01": odst_recon); Reach's has no names (its first, the Spartan).
    static string RepresentationFor(string game) => game == "odst" ? "odst01" : "chief_multiplayer";

    /// AddModel: Halo 3 / ODST / Reach models (render_method shaders: no Halo 2 shader lookups).
    static bool gen3Models;

    /// Chief's first-person hands, and the cache they're read from: his campaign hands from a campaign
    /// map (010_jungle; the guns' first-person graphs are his campaign graphs), else the multiplayer
    /// Spartan's from this map's globals (white: their armour takes the player's colours).
    static string h3Hands;
    static ICacheFile h3HandsCache;
    static TagDump h3HandsDumper;

    public static void BuildH3(string mapPath, string outDir, string pluginDir, string only, string preview) =>
        BuildGen3("h3", mapPath, outDir, pluginDir, only, preview);

    /// A gen-3 game's guns ("h3": Halo 3 from Sandbox; "odst": ODST from h100) into viewmodels_<game>.bin.
    public static void BuildGen3(string game, string mapPath, string outDir, string pluginDir, string only, string preview)
    {
        var weaponList = WeaponsFor(game);
        cache = CacheFactory.ReadCacheFile(mapPath);
        dumper = new TagDump(cache, pluginDir) { Blobs = new Dictionary<string, byte[]>() };
        modelClass = "mode";
        gen3Models = true;
        textures.Clear();
        texIndex.Clear();
        Directory.CreateDirectory(outDir);
        h3HandsCache = cache;
        h3HandsDumper = dumper;
        h3Hands = null;
        var campaign = Path.Combine(Path.GetDirectoryName(mapPath) ?? "", "010_jungle.map");
        if (game == "h3" && File.Exists(campaign))
        {
            try
            {
                var hc = CacheFactory.ReadCacheFile(campaign);
                ModelExport.FindTag(hc, "mode", @"objects\characters\masterchief\fp\fp");
                (h3HandsCache, h3HandsDumper, h3Hands) = (hc, new TagDump(hc, pluginDir) { Blobs = new Dictionary<string, byte[]>() }, @"objects\characters\masterchief\fp\fp");
            }
            catch (Exception e) { Console.WriteLine($"campaign hands ({campaign}): {e.Message}"); }
        }
        h3HandsChoice = null;
        // Halo 4: Chief's armour is only in the campaign maps' hands model (multiplayer maps keep the
        // pieces' names but not their geometry: "strip_for_mp"); m020's has it all.
        var h4Campaign = Path.Combine(Path.GetDirectoryName(mapPath) ?? "", "m020.map");
        if (game == "h4" && File.Exists(h4Campaign))
        {
            try
            {
                var hc = CacheFactory.ReadCacheFile(h4Campaign);
                var hd = new TagDump(hc, pluginDir) { Blobs = new Dictionary<string, byte[]>() };
                const string handsModel = @"objects\characters\storm_fp\storm_fp";
                var hl = hd.Dump(ModelExport.FindTag(hc, "hlmt", handsModel));
                var (c0, d0) = (cache, dumper);
                (cache, dumper) = (hc, hd);
                try { h3HandsChoice = VariantChoice(handsModel, "default"); }
                finally { (cache, dumper) = (c0, d0); }
                (h3HandsCache, h3HandsDumper, h3Hands) = (hc, hd, TagOf(hl["Render Model"]));
            }
            catch (Exception e) { Console.WriteLine($"campaign hands ({h4Campaign}): {e.Message}"); h3HandsChoice = null; }
        }
        if (h3Hands == null && game == "h4")
        {
            // Halo 4: the globals' hands are a model (hlmt); its render model, with the default
            // variant's armour (Chief's: "chief" arms and shoulders over the techsuit).
            var matg = dumper.Dump(ModelExport.FindTag(cache, "matg", @"globals\globals"));
            var rep = (matg["Player Representation"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault(r => r["First Person Hands Model"] != null);
            var handsModel = TagOf(rep?["First Person Hands Model"]);
            if (!string.IsNullOrEmpty(handsModel))
            {
                var hl = dumper.Dump(ModelExport.FindTag(cache, "hlmt", handsModel));
                h3Hands = TagOf(hl["Render Model"]);
                h3HandsChoice = VariantChoice(handsModel, "default");
            }
        }
        if (h3Hands == null)
        {
            var matg = dumper.Dump(ModelExport.FindTag(cache, "matg", @"globals\globals"));
            var reps = (matg["Player Representation"] as JsonArray)?.OfType<JsonObject>().ToList() ?? new();
            var want = RepresentationFor(game);
            var rep = game == "reach"
                ? reps.FirstOrDefault(r => r["First Person Hands Model"] != null)
                : reps.FirstOrDefault(r => r["Name"]?.GetValue<string>() == want);
            h3Hands = TagOf(rep?["First Person Hands Model"]);
        }
        Console.WriteLine($"{game}: first-person hands {h3Hands} ({Path.GetFileName(h3HandsCache.FileName)})");

        var vms = new List<Vm>();
        foreach (var (key, tag, _) in weaponList)
        {
            if (only != null && !only.Split(',').Contains(key)) continue;
            try
            {
                // Halo 3's turrets and flamethrower have no first-person model: Chief carries them in
                // third person (body:h3_tp below), the gun being its world model on his hands.
                var w3 = dumper.Dump(ModelExport.FindTag(cache, "weap", tag));
                if ((w3["First Person"] as JsonArray)?.Count is null or 0)
                {
                    var model = TagOf(w3["Model"]);
                    if (string.IsNullOrEmpty(model)) throw new InvalidDataException("weapon has no First Person block and no model");
                    AddWorld(vms, "world:" + key, model);
                    Console.WriteLine($"viewmodel {key}: third person only (world model {Path.GetFileName(model)})");
                    continue;
                }
                var vm = BuildH3One(key, tag);
                vms.Add(vm);
                if (!string.IsNullOrEmpty(vm.WorldModel)) AddWorld(vms, "world:" + key, vm.WorldModel);
                Console.WriteLine($"viewmodel {key}: {vm.Nodes.Count} nodes, {vm.Meshes.Count} meshes " +
                                  $"({vm.Meshes.Sum(m => m.V.Count)} verts, {vm.Meshes.Sum(m => m.I.Count) / 3} tris), " +
                                  $"{vm.Mats.Count} materials, {vm.Anims.Count} animations, {vm.Actions.Count} actions, {vm.Markers.Count} markers");
            }
            catch (Exception e) { Console.WriteLine($"viewmodel {key}: FAILED {e.GetType().Name}: {e.Message}\n{e.StackTrace}"); }
        }
        if ((game == "h3" || game == "reach" || game == "odst" || game == "h4") && (only == null || only.Split(',').Any(k => k.StartsWith("body:"))))
        {
            // Chief's third-person body for the carried turrets (campaign Chief on the multiplayer
            // graph, which has the per-turret fire / grip / ready variants), and his first-person
            // body (legs) for looking down with Halo 3 guns.
            var tpModel = h3HandsCache != cache ? @"objects\characters\masterchief\masterchief" : @"objects\characters\masterchief\mp_masterchief\mp_masterchief";
            var graph = @"objects\characters\masterchief\masterchief";
            var fpBody = @"objects\characters\masterchief\fp_body\fp_body";
            if (game == "odst")
            {
                // The Rookie (matg Player Representation odst01): his first-person body on his graph
                // (legs for looking down with ODST's guns; no turrets, so no third-person body).
                graph = @"objects\characters\odst_recon\odst_recon";
                fpBody = @"objects\characters\odst_recon\fp_body\fp_body";
                tpModel = @"objects\characters\odst\odst";
            }
            if (game == "reach")
            {
                // Noble Six: the globals' Spartan (its model's render model) on its own graph.
                graph = @"objects\characters\spartans\spartans";
                fpBody = @"objects\characters\spartans\fp_body\fp_body";
                var hl = dumper.Dump(ModelExport.FindTag(cache, "hlmt", @"objects\characters\spartans\spartans"));
                tpModel = TagOf(hl["Render Model"]);
                if (string.IsNullOrEmpty(tpModel)) tpModel = @"objects\characters\spartans\spartans";
            }
            if (game == "h4")
            {
                // Halo 4: the globals' First Person Body Model is all of Chief (storm_masterchief, from
                // the campaign map like the hands) drawn with its "fp_body_default" variant: his leg
                // armour, the techsuit under it and the waist cap (BuildH3Body picks the variant).
                graph = H4Chief;
                var hl = h3HandsDumper.Dump(ModelExport.FindTag(h3HandsCache, "hlmt", H4Chief));
                fpBody = tpModel = TagOf(hl["Render Model"]);
            }
            var classes = new[] { "rifle", "pistol", "missile", "support", "sword", "hammer", "unarmed", "dual", "turret" };
            var acts = new[] { "idle", "airborne", "airborne_arc", "land_soft", "land_hard", "move_front", "move_back", "move_left", "move_right",
                               "walk_front", "walk_back", "walk_left", "walk_right", "turn_left", "turn_right" };
            var bodies = new List<(string, string, Func<string, bool>)>();
            // Noble Six for the assassinations (user, 2026-11-06: "add the halo reach assassination
            // animations"): only the graph's sync actions, attacker side (75 frames each, no IK).
            if (game == "reach") bodies.Add(("body:reach_sync", tpModel, path => path.StartsWith("sync:")));
            // Halo 4's Chief for the assassinations (user, 2026-11-10: "import halo 4s assassination
            // animations and just have the player randomly get a reach or 4 assassination"): his
            // "chief" variant, the plain and Energy Sword sync actions, attacker side.
            if (game == "h4") bodies.Add(("body:h4_sync", tpModel, path => path.StartsWith("sync:any:") || path.StartsWith("sync:sword:")));
            // Armor abilities in third person (abilities.rs): Noble Six / Halo 4 Chief with only the
            // ability animations (armor_lock_*, drop_shield_*, regen_field_*, thruster_* ...).
            if (game == "reach" || game == "h4") bodies.Add(($"body:{game}_ability", tpModel, path => path.StartsWith("ability:")));
            foreach (var (bkey, model, wanted) in bodies.Concat(new (string, string, Func<string, bool>)[]
            {
                ($"body:{game}_tp", tpModel, path =>
                {
                    var parts = path.Split('/');
                    if (parts.Length < 4 || parts[0] != "combat" || parts[1] != "turret") return false;
                    var label = path[(path.IndexOf(':') + 1)..];
                    return path.Contains("/actions:") ? acts.Contains(label) : true;
                }),
                ($"body:{game}", fpBody, path =>
                {
                    var parts = path.Split('/');
                    if (parts.Length < 4 || !(parts[0] is "combat" or "crouch") || !classes.Contains(parts[1]) || parts[2] != "any") return false;
                    var label = path[(path.IndexOf(':') + 1)..];
                    return path.Contains("/actions:") ? acts.Contains(label) : label.StartsWith("aim_");
                }),
            }))
            {
                if (only != null && !only.Split(',').Contains(bkey)) continue;
                // Reach's third-person animations place the hands by IK around a grip anchor
                // (Forward-Invert Kinetic Anchor Nodes, ik Chain Events), which isn't converted: its
                // turrets borrow Halo 3 Chief's body for now (the mod falls back to body:h3_tp).
                if (bkey == "body:reach_tp" && only == null) continue;
                if (bkey == "body:odst_tp" || bkey == "body:h4_tp") continue;
                try
                {
                    var vm = BuildH3Body(bkey, model, bkey.EndsWith("_tp") ? null : tpModel, wanted, graph);
                    vms.Add(vm);
                }
                catch (Exception e) { Console.WriteLine($"{bkey}: FAILED {e.GetType().Name}: {e.Message}\n{e.StackTrace}"); }
            }
            // Invaders and the Mimic Tear as Spartans and Elites (the mod's invaders.rs; user,
            // 2026-11-20: "halo ce, 2, 3, or reach spartans. randomize it", "maybe even a rookie odst",
            // "maybe even a random elite here and there"): the third-person body (Chief, the Rookie,
            // Noble Six) and the map's Elite, idling and running with a rifle.
            if (game != "h4")
            {
                var actorActs = new[] { "idle", "move_front", "move_back", "move_left", "move_right", "airborne", "land_soft" };
                bool ActorWanted(string path)
                {
                    // How it dies (Halo's airborne_dead / landing_dead; user, 2026-11-21: "death animation is wrong").
                    if (Viewmodel.ActorDeathWanted(path)) return true;
                    var parts = path.Split('/');
                    // Standing and crouched (a co-op partner crouching: user, 2026-11-21: "we cant see when we crouch").
                    if (parts.Length < 4 || !(parts[0] is "combat" or "crouch") || !(parts[1] is "rifle" or "pistol" or "unarmed") || parts[2] != "any" || !path.Contains("/actions:")) return false;
                    return actorActs.Contains(path[(path.IndexOf(':') + 1)..]);
                }
                var actors = new List<(string key, string model, string graph, bool here)>();
                // Halo 3: the multiplayer Spartan first (its armour takes team colours: invaders are
                // the red team; campaign Chief has no change-colour mask), campaign Chief if it has no
                // meshes here (the first of a key that builds is kept).
                if (game == "h3")
                {
                    try
                    {
                        var mh = dumper.Dump(ModelExport.FindTag(cache, "hlmt", @"objects\characters\masterchief\mp_masterchief\mp_masterchief"));
                        var mm = TagOf(mh["Render Model"]);
                        if (!string.IsNullOrEmpty(mm)) actors.Add(($"body:{game}_actor", mm, graph, true));
                    }
                    catch (Exception e) { Console.WriteLine($"body:{game}_actor: mp_masterchief: {e.Message}"); }
                }
                actors.Add(($"body:{game}_actor", tpModel, graph, false));
                // The Elite: its model (Halo 3's multiplayer maps name it mp_elite) on the elite graph.
                foreach (var eliteTag in new[] { @"objects\characters\elite\elite", @"objects\characters\elite\mp_elite\mp_elite" })
                {
                    try
                    {
                        var eh = dumper.Dump(ModelExport.FindTag(cache, "hlmt", eliteTag));
                        var em = TagOf(eh["Render Model"]);
                        if (string.IsNullOrEmpty(em)) continue;
                        actors.Add(($"body:{game}_elite", em, @"objects\characters\elite\elite", true));
                        break;
                    }
                    catch (Exception e) { Console.WriteLine($"body:{game}_elite: {eliteTag}: {e.Message}"); }
                }
                foreach (var (akey, amodel, agraph, here) in actors)
                {
                    if (only != null && !only.Split(',').Contains(akey)) continue;
                    if (vms.Any(v => v.Key == akey)) continue;
                    try
                    {
                        var vm = BuildH3Body(akey, amodel, null, ActorWanted, agraph, null, here);
                        // Halo 3's multiplayer Elite has no meshes in its map: left out, not drawn invisible.
                        if (vm.Meshes.Count == 0) { Console.WriteLine($"{akey}: no meshes in {amodel}: left out"); continue; }
                        Console.WriteLine($"{akey}: {amodel} on {agraph}, {vm.Anims.Count} animations; death: " +
                                          string.Join(", ", vm.Actions.Where(a => Viewmodel.ActorDeathWanted(a.path)).Select(a => a.path)));
                        vms.Add(vm);
                    }
                    catch (Exception e) { Console.WriteLine($"{akey}: FAILED {e.GetType().Name}: {e.Message}"); }
                }
            }
            // The Spartan's assassination knife (bipd "Assassination Weapon"), held in the right hand
            // for the assassinations (its origin on the right_hand marker, as Halo holds weapons).
            if (game == "reach" && (only == null || only.Split(',').Contains("body:reach_sync")))
                AddWorld(vms, "world:reach_knife", @"objects\props\human\unsc\spartan_knife\spartan_knife");
            // Armor ability models (the mod's abilities.rs): Reach's Drop Shield bubble (the eqip it
            // spawns, drop_shield_shield) and Halo 4's Hardlight Shield (the bloc its ability holds up).
            if (game == "reach" && (only == null || only.Split(',').Contains("body:reach_ability")))
                AddWorld(vms, "world:reach_drop_shield", @"objects\equipment\drop_shield\drop_shield_shield\drop_shield_shield");
            if (game == "h4" && (only == null || only.Split(',').Contains("body:h4_ability")))
            {
                try
                {
                    var blk = dumper.Dump(ModelExport.FindTag(cache, "bloc", @"objects\equipment\storm_active_shield\shield\storm_active_shield\storm_active_shield"));
                    AddWorld(vms, "world:h4_hardlight", TagOf(blk["Model"]));
                }
                catch (Exception e) { Console.WriteLine($"world:h4_hardlight: FAILED {e.Message}"); }
                // The Autosentry (storm_auto_turret's ability "Weapon": the vehi turret_mounted).
                try
                {
                    var tur = dumper.Dump(ModelExport.FindTag(cache, "vehi", @"objects\equipment\storm_auto_turret\turret_mounted"));
                    AddWorld(vms, "world:h4_autosentry", TagOf(tur["Model"]));
                }
                catch (Exception e) { Console.WriteLine($"world:h4_autosentry: FAILED {e.Message}"); }
                // The Regeneration Field's dome: the healing_field its discharge spawns (stasis_shield_shield;
                // its own material is an additive black placeholder, so AbilityGlows gives it the field look).
                try { AddWorld(vms, "world:h4_regen_field", @"objects\equipment\storm_regen_field\healing_field\healing_field"); }
                catch (Exception e) { Console.WriteLine($"world:h4_regen_field: FAILED {e.Message}"); }
            }
            AbilityGlows(vms);
            // Halo 4's Regeneration Field: its edge and outward pulses (gold, as its discharge effect).
            if (game == "h4" && (only == null || only.Split(',').Contains("body:h4_ability")))
                vms.Add(BuildGlowBand("world:h4_regen_ring", new System.Numerics.Vector3(1f, 0.8f, 0.3f), 0.3f, 0.12f));
            // Halo 4's: the biped's Assassination Weapon is a weapon (storm_knife); its model.
            if (game == "h4" && (only == null || only.Split(',').Contains("body:h4_sync")))
            {
                try
                {
                    var knife = dumper.Dump(ModelExport.FindTag(cache, "weap", @"objects\weapons\melee\storm_knife\storm_knife"));
                    AddWorld(vms, "world:h4_knife", TagOf(knife["Model"]));
                }
                catch (Exception e) { Console.WriteLine($"world:h4_knife: FAILED {e.Message}"); }
            }
        }
        // Research (H4_WORLD_LIST="<map file>|<hlmt tag>|<key>;..."): those Halo 4 world models from any
        // map next to this one (device controls for Elden Ring's levers: user, 2026-11-21: "i want levers
        // ... replaced with the halo 4 buttons with the button press animation"); render them with
        // VMTEST_WORLD=<key> VMTEST_EXTRA_PACK=<this pack>.
        var worldList = Environment.GetEnvironmentVariable("H4_WORLD_LIST");
        if (game == "h4" && worldList != null)
        {
            var (c0, d0) = (cache, dumper);
            foreach (var spec in worldList.Split(';', StringSplitOptions.RemoveEmptyEntries))
            {
                var p = spec.Split('|');
                try
                {
                    var wc = CacheFactory.ReadCacheFile(Path.Combine(Path.GetDirectoryName(mapPath) ?? "", p[0]));
                    (cache, dumper) = (wc, new TagDump(wc, pluginDir) { Blobs = new Dictionary<string, byte[]>() });
                    AddWorld(vms, p[2], p[1]);
                }
                catch (Exception e) { Console.WriteLine($"{p.ElementAtOrDefault(2)}: FAILED {e.GetType().Name}: {e.Message}"); }
                finally { (cache, dumper) = (c0, d0); }
            }
        }
        // Halo 4's Cortana terminals for the graces.
        if (game == "h4" && (only == null || only.Split(',').Any(k => k.StartsWith("terminal:") || k == "world:h4_terminal")))
            BuildH4Terminal(vms, mapPath, pluginDir);
        if (game == "h3") AddH3Mongoose(vms, only);
        if (game == "reach") AddReachBanshee(vms, only);
        // Halo 3's Forge grav lift, set on Elden Ring's spirit springs (user, 2026-11-06: "change all
        // spirit springs to halo grav lifts"; the mod's gravlift.rs).
        // Halo 3's equipment (the mod's abilities.rs, stage 5; user, 2026-11-24: "drops in the world like
        // guns, one use each"): each item as it lies on the ground (world:h3_eq_<name>, its eqip Model)
        // and what it puts down when used (world:h3_dep_<name>, the Spawned Object's model; the Auto
        // Turret's is a vehicle). Built with --only equip:h3.
        if (game == "h3" && (only == null || only.Split(',').Contains("equip:h3")))
        {
            var names = new[] { "autoturret", "bubbleshield", "gravlift", "instantcover", "invincibility", "invisibility", "jammer", "powerdrain", "regenerator", "superflare", "tripmine" };
            foreach (var n in names)
            {
                try { AddWorld(vms, $"world:h3_eq_{n}", $@"objects\equipment\{n}_equipment\{n}_equipment"); }
                catch (Exception e) { Console.WriteLine($"world:h3_eq_{n}: FAILED {e.Message}"); }
                if (n is "invincibility" or "invisibility") continue;
                try
                {
                    var cls = n == "autoturret" ? "vehi" : "eqip";
                    var dep = dumper.Dump(ModelExport.FindTag(cache, cls, $@"objects\equipment\{n}\{n}"));
                    AddWorld(vms, $"world:h3_dep_{n}", TagOf(dep["Model"]));
                }
                catch (Exception e) { Console.WriteLine($"world:h3_dep_{n}: FAILED {e.Message}"); }
            }
            AbilityGlows(vms);
            AddH3BubbleLayers(vms);
        }
        if (game == "h3" && (only == null || only.Split(',').Contains("world:gravlift")))
            AddWorld(vms, "world:gravlift", @"objects\equipment\gravlift_permanent\gravlift_permanent");
        // The guns' own beams (Spartan Lasers, Sentinel Beam, Focus Rifle) and laser charge glows.
        AddGen3Beams(vms, weaponList, only);
        // Halo 4's tracers and light volumes for its projectiles in flight (H4ProjectileFx.cs).
        if (game == "h4")
            AddH4ProjectileVisuals(vms, weaponList, only);
        var path = Path.Combine(outDir, $"viewmodels_{game}.bin");
        Write(path, vms);
        Console.WriteLine($"wrote {path}: {vms.Count} viewmodels, {textures.Count} textures, {new FileInfo(path).Length / 1048576.0:F1} MB");
        gen3Models = false;
        // key:animation:frame; keys may hold a colon (body:h3_tp), so the longest matching key wins. Several
        // separated by ';' write preview_<key>_<anim>_<frame>.png each.
        foreach (var spec in (preview ?? "").Split(';', StringSplitOptions.RemoveEmptyEntries))
        {
            var vm = vms.Where(v => spec.StartsWith(v.Key + ":")).OrderByDescending(v => v.Key.Length).First();
            var parts = spec[(vm.Key.Length + 1)..].Split(':');
            var animName = string.Join(":", parts.Take(parts.Length - 1));
            var frame = float.Parse(parts[^1], System.Globalization.CultureInfo.InvariantCulture);
            var file = preview.Contains(';') ? $"preview_{vm.Key.Replace(':', '_')}_{animName.Replace(':', '_')}_{frame:0}.png" : $"preview_{vm.Key.Replace(':', '_')}.png";
            try { RenderPreview(vm, animName, frame, Path.Combine(outDir, file)); }
            catch (Exception e) { Console.WriteLine($"preview {spec}: {e.Message}"); }
        }
    }

    /// A new grace's panel press ("touch" on terminal:chief): Halo 4's own gameplay button push, from
    /// Dawn's map (m10_crash): Chief's left hand comes up open and presses the panel with all its fingers
    /// (user, 2026-11-20: "the panel press is just all of his fingers touching the panel", "in the first
    /// campaign misison of halo 4", "theres an open hand press"). It is the one animation of one of the
    /// map's extra storm_masterchief graphs ("vin_global_solo_button_push_var1", 65 frames; Dawn's
    /// "m10_button_push_3rdperson" is its third-person twin), on the same 120-node skeleton as the tower
    /// scene's Chief, so it joins his animations as is. Earlier: the tower scene's shots 29 / 30 (a
    /// pointing index: "wrong animation").
    static void AddH4ButtonPush(Vm chief, string chiefModel, string mapPath, string pluginDir)
    {
        AddH4Press(chief, chiefModel, mapPath, pluginDir, "m10_crash.map", "vin_global_solo_button_push_var1", "touch");
        // The levers' Halo 4 buttons (the mod's lever.rs): the var3 push, fingertips first (user,
        // 2026-11-22, from renders of all of them: "var3: fingertips"; Requiem's map has it).
        AddH4Press(chief, chiefModel, mapPath, pluginDir, "m020.map", "vin_global_solo_button_push_var3", "button");
        // Research (H4_PRESS_VARIANTS=1): Halo 4's other gameplay button pushes, as press_<name> (user,
        // 2026-11-22, at the levers' buttons: "chief has a button pressing animation ... the wrong
        // animation plays"). Render: VMTEST_TERMINAL_ACTION=<action>.
        if (Environment.GetEnvironmentVariable("H4_PRESS_VARIANTS") == "1")
            foreach (var (map, anim, action) in new[]
            {
                ("m80_delta.map", "vin_global_solo_button_push_var4", "press_var4"),
                ("m80_delta.map", "vin_global_solo_button_push_var5", "press_var5"),
                ("m020.map", "vin_global_solo_button_push_var6", "press_var6"),
                ("m020.map", "vin_m20_solo_2025_button_push", "press_m20"),
                ("m30_cryptum.map", "m30_cryptum_console_activation", "press_console"),
                ("m90_sacrifice.map", "vin_m90_didact_battle_mas_kk_buttonpress", "press_didact"),
            })
                AddH4Press(chief, chiefModel, mapPath, pluginDir, map, anim, action);
    }

    /// One of Halo 4's one-animation Chief graphs (`anim` in `mapFile`, the campaign map next to the
    /// multiplayer one) added to terminal:chief as `action`.
    static void AddH4Press(Vm chief, string chiefModel, string mapPath, string pluginDir, string mapFile, string anim, string action)
    {
        var m10 = Path.Combine(Path.GetDirectoryName(mapPath) ?? "", mapFile);
        if (!File.Exists(m10)) { Console.WriteLine($"  terminal:chief: no {m10}: no {action}"); return; }
        var (c1, d1) = (cache, dumper);
        try
        {
            var rc = CacheFactory.ReadCacheFile(m10);
            (cache, dumper) = (rc, new TagDump(rc, pluginDir) { Blobs = new Dictionary<string, byte[]>() });
            var Push = anim;
            // The graph holding it (Reclaimer numbers same-named tags: storm_masterchief19 in this map).
            var graph = cache.TagIndex.Where(t => t.ClassCode == "jmad" && t.TagName.StartsWith(@"objects\characters\storm_masterchief\storm_masterchief", StringComparison.OrdinalIgnoreCase))
                .Select(t => t.TagName).Distinct()
                .FirstOrDefault(n => n != @"objects\characters\storm_masterchief\storm_masterchief"
                    && ((JsonArray)dumper.Dump(ModelExport.FindTag(cache, "jmad", n))["Animations"]).OfType<JsonObject>().Any(a => a["Name"]?.GetValue<string>() == Push));
            if (graph == null) { Console.WriteLine($"  terminal:chief: {Push} not found in {m10}: no panel press"); return; }
            var push = BuildH3Body("terminal:push", chiefModel, chiefModel, p => p == action, graph, new Dictionary<string, string> { [Push] = action });
            if (!push.Nodes.Select(n => n.Name).SequenceEqual(chief.Nodes.Select(n => n.Name)) || !push.Actions.Any())
            {
                Console.WriteLine($"  terminal:chief: {graph} has another skeleton or no {Push}: no panel press");
                return;
            }
            foreach (var (path, ai) in push.Actions)
            {
                chief.Anims.Add(push.Anims[ai]);
                chief.Actions.Add((path, chief.Anims.Count - 1));
                Console.WriteLine($"  terminal:chief: {path} = {graph} {push.Anims[ai].Name} ({push.Anims[ai].Frames} frames)");
            }
        }
        catch (Exception e) { Console.WriteLine($"  terminal:chief: panel press FAILED {e.GetType().Name}: {e.Message}"); }
        finally { (cache, dumper) = (c1, d1); }
    }

    /// Halo 4's Cortana terminals for Elden Ring's graces (user, 2026-11-11: "change graces to halo 4
    /// cortana terminals ... chief takes the chip from behind his head and puts it in the terminal"),
    /// from Requiem's campaign map (m020): Chief in the tower scene (cin_m021_tower_010) where he pulls
    /// Cortana's chip from the back of his helmet and plugs it in (shot 2, 142 frames) and takes it back
    /// (shot 28, 53 frames), played from his eyes ("terminal:chief"); a new grace's panel press ("touch",
    /// AddH4ButtonPush: Dawn's gameplay push); the chip in the same scene space ("terminal:chip");
    /// and the Forerunner Domain Terminal ("world:h4_terminal").
    static void BuildH4Terminal(List<Vm> vms, string mapPath, string pluginDir)
    {
        if (h3HandsCache == null || h3HandsCache == cache)
        {
            Console.WriteLine("terminal: needs Halo 4's campaign map m020 next to the multiplayer map (skipped)");
            return;
        }
        const string Scene = @"cinematics\cin_m021_tower\objects\cin_m021_tower_010\";
        var (c0, d0) = (cache, dumper);
        (cache, dumper) = (h3HandsCache, h3HandsDumper);
        try
        {
            string RenderOf(string hlmt) => TagOf(dumper.Dump(ModelExport.FindTag(cache, "hlmt", hlmt))["Render Model"]);
            // Research (H4_SCENE_SHOTS=<map file>|<scene folder>): every one of Chief's shots in another
            // campaign scene (e.g. m10_crash.map|cinematics\cin_m010_opening\objects\cin_m010_opening_000\),
            // as "shot_<n>", his model from this map; nothing else is built.
            var research = Environment.GetEnvironmentVariable("H4_SCENE_SHOTS");
            if (research != null)
            {
                var parts = research.Split('|');
                var chiefModel = RenderOf(H4Chief);
                var rc = CacheFactory.ReadCacheFile(Path.Combine(Path.GetDirectoryName(mapPath) ?? "", parts[0]));
                (cache, dumper) = (rc, new TagDump(rc, pluginDir) { Blobs = new Dictionary<string, byte[]>() });
                // Optional third part: the graph's name in the scene folder (default masterchief; some scenes
                // have storm_masterchief). FINGER_SCAN=1 lists the two-finger press frames (FingerScan.cs).
                var graph = parts.Length > 2 ? parts[2] : "masterchief";
                // Every animation of the graph, by its own name (cutscene shots, or a gameplay graph's
                // one-offs such as Dawn's storm_masterchief19 vin_global_solo_button_push_var1).
                var shotsHere = ((JsonArray)dumper.Dump(ModelExport.FindTag(cache, "jmad", parts[1] + graph))["Animations"]).OfType<JsonObject>()
                    .Select(a => a["Name"]?.GetValue<string>() ?? "").Where(n => n.Length > 0).Distinct().ToDictionary(n => n, n => n);
                var researched = BuildH3Body("terminal:chief", chiefModel, chiefModel, _ => true, parts[1] + graph, shotsHere);
                vms.Add(researched);
                if (Environment.GetEnvironmentVariable("FINGER_SCAN") == "1")
                    FingerScan(researched, parts[1].TrimEnd('\\').Split('\\').Last());
                return;
            }
            try
            {
                // Research (H4_TERMINAL_SHOTS=1): every one of Chief's shots in the scene, as "shot_<n>".
                var all = Environment.GetEnvironmentVariable("H4_TERMINAL_SHOTS") == "1";
                var shots = all
                    ? Enumerable.Range(1, 40).ToDictionary(n => $"masterchief_{n}", n => $"shot_{n}")
                    : new Dictionary<string, string> { ["masterchief_2"] = "insert", ["masterchief_28"] = "take" };
                var chiefModel = RenderOf(H4Chief);
                var chief = BuildH3Body("terminal:chief", chiefModel, chiefModel, p => all || p is "insert" or "take", Scene + "masterchief", shots);
                if (!all) AddH4ButtonPush(chief, chiefModel, mapPath, pluginDir);
                vms.Add(chief);
            }
            catch (Exception e) { Console.WriteLine($"terminal:chief: FAILED {e.GetType().Name}: {e.Message}\n{e.StackTrace}"); }
            try
            {
                var chip = BuildH3Body("terminal:chip", RenderOf(@"objects\cinematics\storm_cortana_chip\storm_cortana_chip"), null, p => p == "insert" || p == "take", Scene + "chip",
                    new Dictionary<string, string> { ["chip_2"] = "insert", ["chip_28"] = "take" });
                vms.Add(chip);
            }
            catch (Exception e) { Console.WriteLine($"terminal:chip: FAILED {e.GetType().Name}: {e.Message}\n{e.StackTrace}"); }
            AddWorld(vms, "world:h4_terminal", @"environments\shared\crates\fore\fore_domain_terminal\fore_domain_terminal");
            // Cortana, as a hologram at the terminal once she's uploaded (user, 2026-11-11: "can we have a
            // random cortana model show up at the terminal as well when shes uploaded"): Halo 4's, idling.
            try
            {
                var cortana = BuildH3Body("cortana:h4", RenderOf(@"objects\characters\storm_cortana\storm_cortana"), null, p => p == "idle",
                    @"objects\characters\storm_cortana\storm_cortana", new Dictionary<string, string> { ["any:idle"] = "idle" });
                Hologram(cortana);
                vms.Add(cortana);
                Console.WriteLine($"cortana:h4: {cortana.Nodes.Count} nodes, {cortana.Meshes.Count} meshes, {cortana.Mats.Count} materials (hologram)");
            }
            catch (Exception e) { Console.WriteLine($"cortana:h4: FAILED {e.GetType().Name}: {e.Message}"); }
        }
        finally { (cache, dumper) = (c0, d0); }
        // The plinth for the regular graces (user, 2026-11-11: "the other terminal model, its just a
        // small cylander with cortana popping up from it"; "big terminal at boss graces, small at
        // regular"): Halo 4's Forerunner plinth, from Cryptum's campaign map (m30_cryptum).
        var cryptum = Path.Combine(Path.GetDirectoryName(mapPath) ?? "", "m30_cryptum.map");
        if (!File.Exists(cryptum)) { Console.WriteLine("terminal: no m30_cryptum.map: the regular graces get the Domain Terminal too"); return; }
        try
        {
            var pc = CacheFactory.ReadCacheFile(cryptum);
            (cache, dumper) = (pc, new TagDump(pc, pluginDir) { Blobs = new Dictionary<string, byte[]>() });
            AddWorld(vms, "world:h4_plinth", @"environments\shared\crates\fore\fore_plinth\fore_plinth");
            // Elden Ring's levers (the mod's lever.rs; user, 2026-11-21): a Forerunner button where a
            // lever has no wall for the keypad ("if they cannot go on a wall make it the other kind of
            // button that does float"): Cryptum's door button.
            AddWorld(vms, "world:h4_fore_button", @"environments\solo\m30_cryptum\device_control\m30_door_button\m30_door_button");
        }
        catch (Exception e) { Console.WriteLine($"world:h4_plinth: FAILED {e.GetType().Name}: {e.Message}"); }
        finally { (cache, dumper) = (c0, d0); }
        // The UNSC keypad panel for the levers on a wall (user: "UNSC keypad panel"), from Dawn's map
        // (m10_crash), where Chief's button push comes from.
        var dawn = Path.Combine(Path.GetDirectoryName(mapPath) ?? "", "m10_crash.map");
        if (File.Exists(dawn))
        {
            try
            {
                var dc = CacheFactory.ReadCacheFile(dawn);
                (cache, dumper) = (dc, new TagDump(dc, pluginDir) { Blobs = new Dictionary<string, byte[]>() });
                AddWorld(vms, "world:h4_button", @"objects\levels\shared\device_controls\switches\hum_single_button_1\hum_single_button_1");
            }
            catch (Exception e) { Console.WriteLine($"world:h4_button: FAILED {e.GetType().Name}: {e.Message}"); }
            finally { (cache, dumper) = (c0, d0); }
        }
    }

    /// A hologram: every material drawn as its texture in a pale Halo blue, added to the scene.
    static void Hologram(Vm vm)
    {
        foreach (var m in vm.Mats)
        {
            if (m.Diffuse < 0) m.Diffuse = AddBitmap(@"shaders\default_bitmaps\bitmaps\color_white");
            m.Kind = 8;
            m.G3Mode = 4;
            m.G3Color = new System.Numerics.Vector3(0.35f, 0.72f, 1f);
            m.G3Strength = 1.1f;
            m.G3Albedo = System.Numerics.Vector3.Zero;
            m.Alpha = 3;
        }
    }

    /// Halo 3 Chief's body: `model` (from the campaign map when there is one) on his multiplayer
    /// graph (Sandbox's objects\characters\masterchief\masterchief), with the graph's actions and
    /// overlays `wanted` keeps (by "mode/class/type/kind:label"), their blend screens, and for the
    /// first-person body the head marker of `headFrom` (the legs' camera rule follows it).
    /// The armor ability models' energy surfaces, which convert without a glow (in game 2026-11-27 the
    /// Drop Shield bubble was invisible: its palettized plasma came out at strength 0; the Hardlight
    /// Shield showed only its dark frame): an additive constant glow in Halo's colour. The bubble: its
    /// shader's plasma blue (0.14, 0.21, 1). The hardlight: Halo 4's orange hard light. Materials that
    /// convert with a texture of their own and no glow (the hardlight's frame) are kept.
    static void AbilityGlows(List<Vm> vms)
    {
        // Energy fields (the mod's shader mode 6: tint + rim + drifting plasma veins). Reach's Drop Shield
        // from its halogram (rmhg drop_shield): albedo tint orange (1, 0.459, 0.208), palettized plasma
        // (palette black to ~0.86 then white) over clouds_256 tiled 10 x 5 in its self_illum_color blue
        // (0.137, 0.212, 1), additive, edge fade; it had drawn as a flat blue tint (user, 2026-11-27:
        // "the drop shield forcefield (making it look more accurate)"). Halo 4's Regeneration Field: its
        // dome has only a black placeholder: the field's gold.
        foreach (var vm in vms.Where(v => v.Key is "world:reach_drop_shield" or "world:h4_regen_field"))
        {
            bool reach = vm.Key == "world:reach_drop_shield";
            var noise = AddBitmap(reach ? @"shaders\default_bitmaps\bitmaps\clouds_256" : @"fx\bitmaps\2d\energy\plasma_cloud_01");
            foreach (var mat in vm.Mats)
            {
                mat.Diffuse = AddBitmap(@"shaders\default_bitmaps\bitmaps\color_white");
                mat.SelfIllum = noise;
                mat.Kind = 8;
                mat.G3Mode = 6;
                // Twice the tag's tiling: on the mod's bubble UVs the veins came out as broad blotches (in game 11-27).
                mat.G3Xform = reach ? new System.Numerics.Vector4(20, 10, 0, 0) : new System.Numerics.Vector4(12, 8, 0, 0);
                var vein = reach ? new System.Numerics.Vector3(0.137f, 0.212f, 1f) : new System.Numerics.Vector3(1f, 0.85f, 0.4f);
                var tint = reach ? new System.Numerics.Vector3(1f, 0.459f, 0.208f) : new System.Numerics.Vector3(1f, 0.72f, 0.25f);
                mat.G3Color = vein * (reach ? 0.35f : 0.22f);
                mat.G3Strength = 1f;
                mat.G3On = tint * 0.035f;
                mat.G3Value = 2.5f;
                mat.G3Off = tint * (reach ? 0.45f : 0.35f);
                mat.G3Albedo = System.Numerics.Vector3.Zero;
                mat.Alpha = 3;
                Console.WriteLine($"  {vm.Key} material {mat.Name}: energy field (noise {noise}, veins {mat.G3Color}, tint {mat.G3On}, rim {mat.G3Off})");
            }
        }
        // Halo 3's deployed Bubble Shield: its generator keeps its own material (bubbleshield_active: its
        // diffuse, bump and illum maps; the flat gold glow below had covered it, user 2026-11-29: "pretty
        // untextured"), and its "physical" dome (rmhg bubbleshield_physical: additive, edge fade tints
        // 0.0039 at the centre and 0 at the edge, so Halo 3 draws next to nothing) is left out: the dome
        // is the effect's particle models (AddH3BubbleLayers).
        foreach (var vm in vms.Where(v => v.Key == "world:h3_dep_bubbleshield"))
        {
            var dome = vm.Mats.FindIndex(m => (m.Name ?? "").Contains("physical", StringComparison.OrdinalIgnoreCase));
            if (dome >= 0)
            {
                int removed = vm.Meshes.RemoveAll(me => me.Mat == dome);
                Console.WriteLine($"  {vm.Key}: physical dome ({vm.Mats[dome].Name}) left out, {removed} mesh(es); materials {string.Join(", ", vm.Mats.Select(m => m.Name))}");
            }
        }
        foreach (var vm in vms.Where(v => v.Key is "world:h4_hardlight"))
        {
            bool bubble = vm.Key != "world:h4_hardlight";
            bool gold = vm.Key == "world:h3_dep_bubbleshield";
            foreach (var mat in vm.Mats)
            {
                var n = (mat.Name ?? "").ToLowerInvariant();
                Console.WriteLine($"  {vm.Key} material {mat.Name}: diffuse {mat.Diffuse}, glow map {mat.SelfIllum}, alpha {mat.Alpha}, kind {mat.Kind}, glow mode {mat.G3Mode} x {mat.G3Strength:0.00}");
                bool energy = bubble || mat.Diffuse < 0 || n.Contains("energy") || n.Contains("light") || n.Contains("glow") || n.Contains("plasma") || n.Contains("hard");
                if (!energy) continue;
                mat.Diffuse = AddBitmap(@"shaders\default_bitmaps\bitmaps\color_white");
                mat.Kind = 8;
                mat.G3Mode = 4;
                // Halo 3's Bubble Shield is a gold hex dome.
                mat.G3Color = gold ? new System.Numerics.Vector3(1f, 0.72f, 0.25f) : bubble ? new System.Numerics.Vector3(0.14f, 0.21f, 1f) : new System.Numerics.Vector3(1f, 0.55f, 0.15f);
                // 0.35 / 0.5 washed the whole view blue / orange in game (11-27): both faces add.
                mat.G3Strength = bubble ? 0.1f : 0.2f;
                mat.G3Albedo = System.Numerics.Vector3.Zero;
                mat.Alpha = 3;
                Console.WriteLine($"  {vm.Key} material {mat.Name}: additive glow {mat.G3Color} x {mat.G3Strength:0.00}");
            }
        }
    }

    /// Halo 3's Bubble Shield dome as Halo draws it (user, 2026-11-29: "the halo 3 bubble shield is pretty
    /// untextured ... make it look exactly like how halo 3s bubble shield is"). The deployed model's own
    /// dome (bubbleshield_physical) is only a plain gold halogram: the look is its attached effect
    /// objects\equipment\bubbleshield\fx\active, whose particle systems are particle MODELS (pmdf):
    ///   shield_sphere_hex_glow: the hex sphere (fx\...\shield_sphere), hex lines (shield_sphere_diffuse),
    ///     add_src_times_srcalpha, tint ffc03a (1, 0.753, 0.227), alpha 0.2, fades edge-on (range 10,
    ///     cutoff 5 degrees), one-sided, depth fade 0.25 wu.
    ///   shield_sphere_glow: its own mesh, contrail "beam" band, same blend, tint de9553 (0.871, 0.584,
    ///     0.325), alpha 0.35, screen facing, double-sided, edge-on fade 25 / 15, depth fade 0.5 wu.
    ///   shield_sphere: the hex sphere as DISTORTION only (distortion_expensive, scale 3.5): drawn by the
    ///     mod as the screen bent through the hex lines (world:h3_bubble_warp, mode 8).
    /// Sizes, fades and the deploy "pop" are the emitters' functions (runtime viewmodel.rs bubble_layers).
    static void AddH3BubbleLayers(List<Vm> vms)
    {
        const string Dir = @"fx\particles\models\mesh_fx\shield_sphere\";
        var hex = AddBitmap(Dir + @"_bitmaps\shield_sphere_diffuse");
        var beam = AddBitmap(@"fx\contrails\_bitmaps\beam");
        Mat Layer(string name, int tex, Vector3 tint, float alpha, float cutoff, float range, bool oneSided, float depthFadeWu, byte mode = 7) => new Mat
        {
            Name = name,
            Diffuse = tex,
            Kind = 8,
            G3Mode = mode,
            G3Color = tint,
            G3Strength = alpha,
            // Mode 7: edge-on fade (cutoff, range in degrees), one-sided flag; depth fade (wu).
            G3On = new Vector3(cutoff, range, oneSided ? 1 : 0),
            G3Off = new Vector3(depthFadeWu, 0, 0),
            G3Albedo = Vector3.Zero,
            Alpha = 3,
        };
        var layers = new (string key, string pmdf, Mat mat)[]
        {
            ("world:h3_bubble_hex", "shield_sphere", Layer("shield_sphere_hex_glow", hex, new Vector3(1f, 0.753f, 0.227f), 0.2f, 5, 10, true, 0.25f)),
            ("world:h3_bubble_glow", "shield_sphere_glow", Layer("shield_sphere_glow", beam, new Vector3(0.871f, 0.584f, 0.325f), 0.35f, 15, 25, false, 0.5f)),
            // Distortion: G3Strength = distortion_scale 3.5 (the runtime scales it to pixels).
            ("world:h3_bubble_warp", "shield_sphere", Layer("shield_sphere", hex, Vector3.One, 3.5f, 0, 0, false, 1f, 8)),
        };
        foreach (var (key, pmdf, mat) in layers)
        {
            try { vms.Add(BuildParticleModel(key, Dir + pmdf, mat)); }
            catch (Exception e) { Console.WriteLine($"{key}: FAILED {e.GetType().Name}: {e.Message}"); }
        }
    }

    /// A Halo 3 particle model (pmdf) as a one-node world model with the given material.
    static Vm BuildParticleModel(string key, string pmdf, Mat mat)
    {
        var item = ModelExport.FindTag(cache, "pmdf", pmdf);
        var model = item.ReadMetadata<Reclaimer.Blam.Halo3.ParticleModelTag>().GetModelContent();
        var vm = new Vm { Key = key, ModelTag = pmdf, JmadTag = "" };
        vm.Nodes.Add(new Node { Name = "root", Parent = -1, Bound = true });
        vm.Mats.Add(mat);
        var lo = new Vector3(float.MaxValue); var hi = new Vector3(float.MinValue);
        var uvLo = new Vector2(float.MaxValue); var uvHi = new Vector2(float.MinValue);
        foreach (var (mesh, mi) in model.Meshes.Select((m, i) => (m, i)))
        {
            if (mesh == null || mesh.VertexCount == 0) continue;
            var posX = mesh.PositionBounds.CreateExpansionMatrix();
            var texX = mesh.TextureBounds.CreateExpansionMatrix();
            var pos = mesh.GetPositions().Select(v => Vector3.Transform(v, posX)).ToList();
            var raw = mesh.GetNormals()?.ToList();
            // Check of the vertex layout: decoded normals should be unit length and point outward.
            if (raw != null && raw.Count > 0)
            {
                var pos0 = mesh.GetPositions().Select(v => Vector3.Transform(v, posX)).ToList();
                int unit = raw.Count(n => Math.Abs(n.Length() - 1) < 0.1f);
                int outward = raw.Select((n, k) => Vector3.Dot(n, pos0[k])).Count(d => d > 0);
                var radii = pos0.Select(p => p.Length()).ToList();
                Console.WriteLine($"  {key} mesh {mi}: {raw.Count} normals, {unit} unit length, {outward} outward; radius {radii.Min():0.000}..{radii.Max():0.000}");
            }
            // Particle models have no parts: the whole (unindexed) buffer is one strip.
            if (mesh.Segments.Count == 0)
                mesh.Segments.Add(new MeshSegment { IndexStart = 0, IndexLength = mesh.IndexBuffer.Count });
            var nrm = raw?.Select(n => Vector3.Normalize(n)).ToList();
            var uv = mesh.GetTexCoords()?.Select(t => Vector2.Transform(t, texX)).ToList();
            var outMesh = new MeshOut { Name = $"{key}:{mi}", Mat = 0 };
            var remap = new Dictionary<int, uint>();
            foreach (var seg in mesh.Segments)
            {
                var tri = mesh.GetTriangleIndicies(seg).ToList();
                for (int t = 0; t + 2 < tri.Count; t += 3)
                {
                    int a = tri[t], b = tri[t + 1], c = tri[t + 2];
                    if (a == b || b == c || a == c) continue;
                    foreach (var k in new[] { a, b, c })
                    {
                        if (!remap.TryGetValue(k, out var ni))
                        {
                            ni = (uint)outMesh.V.Count;
                            remap[k] = ni;
                            var p = pos[k];
                            // Particle models have no usable normals for an outward test: the sphere's own direction.
                            var n = nrm != null && nrm[k].LengthSquared() > 0.5f ? nrm[k] : Vector3.Normalize(p);
                            outMesh.V.Add(new Vert { P = p, N = n, UV = uv != null ? uv[k] : default, W0 = 255 });
                            lo = Vector3.Min(lo, p); hi = Vector3.Max(hi, p);
                            if (uv != null) { uvLo = Vector2.Min(uvLo, uv[k]); uvHi = Vector2.Max(uvHi, uv[k]); }
                        }
                        outMesh.I.Add(ni);
                    }
                }
            }
            if (outMesh.I.Count > 0) vm.Meshes.Add(outMesh);
        }
        Console.WriteLine($"particle model {key} ({pmdf}): {vm.Meshes.Sum(m => m.V.Count)} verts, {vm.Meshes.Sum(m => m.I.Count) / 3} tris, " +
                          $"bounds {lo} .. {hi}, uv {uvLo} .. {uvHi}, material mode {mat.G3Mode} tint {mat.G3Color} x {mat.G3Strength}");
        return vm;
    }

    static Vm BuildH3Body(string key, string model, string headFrom, Func<string, bool> wanted, string ChiefGraph, Dictionary<string, string> byName = null, bool modelHere = false)
    {
        var jmad = AnimH3.NormalizeReach(dumper.Dump(ModelExport.FindTag(cache, "jmad", ChiefGraph)));
        var vm = new Vm { Key = key, ModelTag = model, JmadTag = ChiefGraph };
        var nodeByName = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
        foreach (JsonObject n in (JsonArray)jmad["Skeleton Nodes"])
        {
            nodeByName[n["Name"].GetValue<string>()] = vm.Nodes.Count;
            vm.Nodes.Add(new Node { Name = n["Name"].GetValue<string>(), Parent = n["Parent Node Index"].GetValue<int>() });
        }
        weaponFunctions = new Dictionary<string, (string import, byte[] fn)>(StringComparer.OrdinalIgnoreCase);
        var (c0, d0) = (cache, dumper);
        // Chief's models come from the campaign map with the hands; a vehicle (modelHere) from this one.
        if (!modelHere) (cache, dumper) = (h3HandsCache, h3HandsDumper);
        try
        {
            // The Mongoose: its undamaged pieces, without the spinning wheels' blur region.
            if (key == "vehicle:mongoose")
                permutationChoice = new[] { "hull", "bumper", "lf_wheel", "rf_wheel", "lb_wheel", "rb_wheel" }.ToDictionary(r => r, _ => "default");
            // Reach's Banshee: its undamaged pieces, no damage decals.
            if (key == "vehicle:banshee")
                permutationChoice = new[] { "guns", "hull", "rudder_left", "rudder_right", "wing_left", "wing_right" }.ToDictionary(r => r, _ => "default");
            // Noble Six: the Spartan model's "default" variant, not every region's first armour piece.
            if (key == "body:reach_sync")
            {
                permutationChoice = VariantChoice(@"objects\characters\spartans\spartans", "default");
                Console.WriteLine($"  {key}: variant default: {string.Join(", ", permutationChoice?.Select(kv => $"{kv.Key}={kv.Value ?? "none"}") ?? new[] { "not found" })}");
            }
            if (key == "body:reach_ability")
                permutationChoice = VariantChoice(@"objects\characters\spartans\spartans", "default");
            if (key == "body:h4_sync" || key == "body:h4_ability")
                permutationChoice = VariantChoice(H4Chief, "chief");
            // Halo 3's multiplayer Spartan: Mark VI, every region's "base" piece, as the model's team
            // variants (red, blue ...) start. Each region's first piece had made a mix: MCC's Air Assault
            // helmet on the "legacy" one-piece body, its upper arms drawn white (user, 2026-11-21: "i
            // also saw some of the invaders model was broken").
            if (key == "body:h3_actor" && model.Contains("mp_masterchief"))
            {
                permutationChoice = new[] { "helmet", "body", "arms", "legs", "chest", "leftshoulder", "rightshoulder" }.ToDictionary(r => r, _ => "base");
                if (Environment.GetEnvironmentVariable("H2C_H3_LEGACY") == "1") permutationChoice = null;
            }
            // The other invader bodies, by their model's own variant (each region's first piece had
            // mixed squads: Noble Six with a skull face and Emile's knife scratches, the Rookie with
            // Johnson's head, cap and cigar; same report): Noble Six, the Rookie (the player's odst01),
            // Reach's plain Elite.
            var actorVariant = key switch
            {
                "body:reach_actor" => (@"objects\characters\spartans\spartans", "default"),
                "body:odst_actor" => (@"objects\characters\odst_recon\odst_recon", "odst01"),
                "body:reach_elite" => (@"objects\characters\elite\elite", "minor"),
                _ => (null, null),
            };
            if (actorVariant.Item1 != null)
            {
                try { permutationChoice = VariantChoice(actorVariant.Item1, actorVariant.Item2); }
                catch (Exception e) { Console.WriteLine($"  {key}: variant {actorVariant.Item2}: {e.Message}"); }
                Console.WriteLine($"  {key}: variant {actorVariant.Item2}: {string.Join(", ", permutationChoice?.Select(kv => $"{kv.Key}={kv.Value ?? "none"}") ?? new[] { "not found: first pieces" })}");
            }
            // The terminal sequence is seen from Chief's eyes: his "chief" armour less what Halo 4's
            // first-person body hides (helmet, head, visor, torso, shoulders: the camera sits in them).
            if (key == "terminal:chief")
            {
                permutationChoice = VariantChoice(H4Chief, "chief");
                if (permutationChoice != null)
                    foreach (var r in new[] { "armor_head", "body_head", "visor", "armor_torso", "body_torso", "armor_shoulder_left", "armor_shoulder_right" }) permutationChoice[r] = null;
            }
            if (key == "body:h4")
            {
                permutationChoice = VariantChoice(H4Chief, "fp_body_default");
                Console.WriteLine($"  {key}: variant fp_body_default: {string.Join(", ", permutationChoice?.Select(kv => $"{kv.Key}={kv.Value ?? "none"}") ?? new[] { "not found" })}");
            }
            AddModel(vm, model, nodeByName, false);
            if (headFrom != null) AddModel(vm, headFrom, nodeByName, false, new HashSet<string> { "head" });
        }
        finally { (cache, dumper) = (c0, d0); permutationChoice = null; }
        foreach (var n in vm.Nodes.Where(n => !n.Bound))
            Console.WriteLine($"  {key}: graph node {n.Name} has no render model bone (identity default)");
        foreach (var b in (jmad["Blend Screens"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
        {
            const float Rad = MathF.PI / 180f;
            vm.Screens.Add(new Screen
            {
                Label = b["Label"]?.GetValue<string>() ?? "",
                RYaw = F(b["Right Yaw Per Frame"]) * Rad, LYaw = F(b["Left Yaw Per Frame"]) * Rad,
                RCount = b["Right Frame Count"].GetValue<int>(), LCount = b["Left Frame Count"].GetValue<int>(),
                DPitch = F(b["Down Pitch Per Frame"]) * Rad, UPitch = F(b["Up Pitch Per Frame"]) * Rad,
                DCount = b["Down Pitch Frame Count"].GetValue<int>(), UCount = b["Up Pitch Frame Count"].GetValue<int>(),
            });
        }
        ReadActions(vm, jmad);
        // Halo 4 names its cycles locomote_run_<dir> / locomote_walk_<dir>; the mod asks for Halo 3's
        // move_<dir> / walk_<dir> (the diagonals keep their names and stay out).
        if (key == "body:h4")
            vm.Actions = vm.Actions.Select(a =>
            {
                int c = a.path.IndexOf(':');
                var label = a.path[(c + 1)..];
                label = label.StartsWith("locomote_run_") ? "move_" + label["locomote_run_".Length..]
                      : label.StartsWith("locomote_walk_") ? "walk_" + label["locomote_walk_".Length..] : label;
                return (a.path[..(c + 1)] + label, a.anim);
            }).ToList();
        // Reach's sync actions (assassinations) by animation name: "sync:<class>:<label>", e.g.
        // any:sword:any:sync_actions:svs_ground_swipe_stab_attacker -> sync:sword:svs_ground_swipe_stab_attacker.
        int ai = 0;
        foreach (JsonObject a in (JsonArray)jmad["Animations"])
        {
            var parts = (a["Name"]?.GetValue<string>() ?? "").Split(':');
            if (parts.Length == 5 && parts[3] == "sync_actions" && (parts[4].EndsWith("_attacker") || Environment.GetEnvironmentVariable("H2C_SYNC_VICTIMS") == "1"))
                vm.Actions.Add(($"sync:{parts[1]}:{parts[4]}", ai));
            ai++;
        }
        // Armor abilities (the mod's abilities.rs; user, 2026-11-24: "with the 3rd person animation playing
        // for each ability too"): every animation whose name holds an ability's, as "ability:<last part>"
        // (e.g. any:any:any:armor_lock_enter -> ability:armor_lock_enter). Listed on the console.
        if (key.EndsWith("_ability"))
        {
            var abilityWords = new[] { "armor_lock", "drop_shield", "regen_field", "thruster", "jetpack", "jet_pack", "hologram", "sprint", "evade", "dive", "hardlight", "active_shield", "autosentry", "auto_turret", "vision", "camo" };
            int ki = 0;
            foreach (JsonObject a in (JsonArray)jmad["Animations"])
            {
                var name = a["Name"]?.GetValue<string>() ?? "";
                var last = name.Split(':').Last();
                // The standing pose under replacement animations (Halo 4's Hardlight Shield moves only the
                // upper body): the rifle idle, as "ability:stand".
                if (name == "combat:rifle:idle" && !vm.Actions.Any(x => x.path == "ability:stand"))
                    vm.Actions.Add(("ability:stand", ki));
                // ... and walking under it (the Hardlight Shield lets Chief walk: he glided on the stand pose).
                foreach (var dir in new[] { "front", "back", "left", "right" })
                    if (name == $"combat:rifle:locomote_walk_{dir}" && !vm.Actions.Any(x => x.path == $"ability:walk_{dir}"))
                        vm.Actions.Add(($"ability:walk_{dir}", ki));
                if (abilityWords.Any(w => last.Contains(w)))
                {
                    Console.WriteLine($"  {key}: {name}");
                    if (!vm.Actions.Any(x => x.path == "ability:" + last)) vm.Actions.Add(("ability:" + last, ki));
                }
                ki++;
            }
        }
        // Cinematic graphs (no modes): their animations by name, e.g. masterchief_2 -> "insert".
        if (byName != null)
        {
            int bi = 0;
            foreach (JsonObject a in (JsonArray)jmad["Animations"])
            {
                if (byName.TryGetValue(a["Name"]?.GetValue<string>() ?? "", out var label)) vm.Actions.Add((label, bi));
                bi++;
            }
        }
        if (Environment.GetEnvironmentVariable("H2C_DEADDEBUG") == "1" && key.Contains("_actor") || Environment.GetEnvironmentVariable("H2C_DEADDEBUG") == "1" && key.Contains("_elite"))
            foreach (var a in vm.Actions.Where(a => a.path.Contains("dead") || a.path.Contains("die") || a.path.Contains("death") || a.path.Contains("ping")).Select(a => a.path).Distinct().Take(60))
                Console.WriteLine($"  {key} has {a}");
        var keep = new HashSet<int>(vm.Actions.Where(a => wanted(a.path)).Select(a => a.anim));
        var groups = new List<List<AnimH3.Member>>();
        var needed = new HashSet<int>();
        var animList = (JsonArray)jmad["Animations"];
        foreach (var i in keep)
            if (animList[i] is JsonObject a && a["Resource Group Index"]?.GetValue<int>() is int gi) needed.Add(gi);
        int g = 0;
        foreach (var grp in (jmad["Tag Resource Groups"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
        {
            var datum = Convert.ToInt32((grp["[zone] Asset Datum"]?.GetValue<string>() ?? "0x0").Replace("0x", ""), 16);
            if (!needed.Contains(g++)) { groups.Add(new()); continue; }
            try { groups.Add(AnimH3.ReadGroup(cache, datum)); }
            catch (Exception e) { Console.WriteLine($"  {key}: animation resource 0x{datum:X8}: {e.Message}"); groups.Add(new()); }
        }
        BakeAnimations(vm, jmad, keep, groups);
        vm.Actions = vm.Actions.Where(a => wanted(a.path)).ToList();
        Console.WriteLine($"{key}: {Path.GetFileName(model)} on Halo 3 Chief's skeleton ({vm.Nodes.Count} nodes), {vm.Meshes.Count} meshes " +
                          $"({vm.Meshes.Sum(m => m.V.Count)} verts), {vm.Mats.Count} materials, {vm.Markers.Count} markers, {vm.Actions.Count} actions");
        return vm;
    }

    const string MongooseTag = @"objects\vehicles\mongoose\mongoose";

    /// Halo 3's Mongoose, the second steed (user, 2026-11-14: "can we add a 2nd steed whistle i wanna
    /// have the option to ride a mongoose from halo 3 as well. up d pad warthog down d pad mongoose";
    /// the mod's warthog.rs): the vehicle with its own steering, wheel spin and suspension animations
    /// (named as Halo 2's Warthog's), and Halo 3 Chief with his Mongoose driver animations (mongoose_d:
    /// enter, idle, grip, exit) for its "driver" marker.
    static void AddH3Mongoose(List<Vm> vms, string only)
    {
        bool Want(string k) => only == null || only.Split(',').Contains(k);
        if (Want("vehicle:mongoose"))
            try
            {
                var hl = dumper.Dump(ModelExport.FindTag(cache, "hlmt", MongooseTag));
                var names = new[] { "vehicle:steering", "vehicle:ground_speed", "suspension:left:front", "suspension:right:front", "suspension:left:back", "suspension:right:back" };
                var vm = BuildH3Body("vehicle:mongoose", TagOf(hl["Render Model"]), null, names.Contains, TagOf(hl["Animation"]), names.ToDictionary(n => n), modelHere: true);
                vms.Add(vm);
                Console.WriteLine($"vehicle:mongoose: markers {string.Join(", ", vm.Markers.Select(m => m.Name).Where(n => n is "driver" or "mongoose_d_enter" or "lf_tire" or "lb_tire"))}; " +
                                  $"animations {string.Join(", ", vm.Anims.Where(a => a.Frames > 1).Select(a => $"{a.Name} ({a.Frames} f)"))}");
            }
            catch (Exception e) { Console.WriteLine($"vehicle:mongoose: FAILED {e.GetType().Name}: {e.Message}\n{e.StackTrace}"); }
        // Halo 3 Chief for the vehicle menu's Mongoose, Ghost (Halo CE's) and Banshee (Reach's) (user,
        // 2026-11-14: "when you press up on the dpad a menu pops up letting players choose a vehicle
        // (example being a ghost from ce, a warhog from halo 2, a mongoose from halo 3, a banshee from
        // reach with flying capabilities)"): his seat animations for each.
        if (Want("body:h3_driver"))
            try
            {
                var tpModel = h3HandsCache != cache ? @"objects\characters\masterchief\masterchief" : @"objects\characters\masterchief\mp_masterchief\mp_masterchief";
                var names = new[] { "mongoose_d", "ghost_d", "banshee_d" }
                    .SelectMany(s => new[] { $"{s}:enter", $"{s}:any:idle", $"{s}:any:grip", $"{s}:grip", $"{s}:exit" }).ToArray();
                var vm = BuildH3Body("body:h3_driver", tpModel, null, names.Contains, @"objects\characters\masterchief\masterchief", names.ToDictionary(n => n));
                vms.Add(vm);
                Console.WriteLine($"body:h3_driver: animations {string.Join(", ", vm.Anims.Where(a => names.Contains(a.Name)).Select(a => $"{a.Name} ({a.Frames} f)"))}");
            }
            catch (Exception e) { Console.WriteLine($"body:h3_driver: FAILED {e.GetType().Name}: {e.Message}\n{e.StackTrace}"); }
    }

    const string ReachBansheeTag = @"objects\vehicles\covenant\banshee\banshee";

    /// Reach's Banshee for the vehicle menu (it flies: the mod's warthog.rs): the vehicle with its
    /// steering, roll, acceleration and boost animations, its undamaged pieces (no damage decals).
    /// Halo 3 Chief (body:h3_driver) sits on its "banshee_d" marker.
    static void AddReachBanshee(List<Vm> vms, string only)
    {
        if (only != null && !only.Split(',').Contains("vehicle:banshee")) return;
        try
        {
            var hl = dumper.Dump(ModelExport.FindTag(cache, "hlmt", ReachBansheeTag));
            var names = new[] { "vehicle:steering", "vehicle:roll_left", "vehicle:roll_right", "vehicle:roll_back", "vehicle:acceleration", "boosting", "vehicle:open_close", "any:idle" };
            var vm = BuildH3Body("vehicle:banshee", TagOf(hl["Render Model"]), null, names.Contains, TagOf(hl["Animation"]), names.ToDictionary(n => n), modelHere: true);
            vms.Add(vm);
            Console.WriteLine($"vehicle:banshee: markers {string.Join(", ", vm.Markers.Select(m => m.Name).Where(n => n.StartsWith("banshee_d")))}; " +
                              $"animations {string.Join(", ", vm.Anims.Where(a => names.Contains(a.Name)).Select(a => $"{a.Name} ({a.Frames} f, type {a.Type})"))}");
        }
        catch (Exception e) { Console.WriteLine($"vehicle:banshee: FAILED {e.GetType().Name}: {e.Message}\n{e.StackTrace}"); }
    }

    /// `gen3shaders <map> <game> [--only k1,k2]`: every shader on each gun's first-person model, its
    /// world model and the hands, decoded (Gen3Shaders.cs), as a report on stdout.
    public static void SurveyGen3Shaders(string game, string mapPath, string pluginDir, string only)
    {
        var c = CacheFactory.ReadCacheFile(mapPath);
        var d = new TagDump(c, pluginDir) { Blobs = new Dictionary<string, byte[]>() };
        var seen = new HashSet<string>();
        void Model(ICacheFile mc, TagDump md, string label, string modeTag)
        {
            if (string.IsNullOrEmpty(modeTag)) return;
            Console.WriteLine($"== {label}: {modeTag}");
            JsonObject mode;
            try { mode = md.Dump(ModelExport.FindTag(mc, "mode", modeTag)); }
            catch (Exception e) { Console.WriteLine($"  model: {e.Message}"); return; }
            foreach (var m in (mode["Materials"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
            {
                var rm = (m["Render Method"] ?? m["Shader"])?.ToString();
                if (string.IsNullOrEmpty(rm)) continue;
                if (!seen.Add(rm)) { Console.WriteLine($"  (again) {rm}"); continue; }
                var s = Gen3Shader.Read(mc, md, rm);
                Console.Write(s == null ? $"  {rm}: not read\n" : "  " + s.Describe().Replace("\n", "\n  ").TrimEnd() + "\n");
            }
        }
        // Hands: Halo 3 Chief's campaign hands (010_jungle), else the globals' representation.
        var campaign = Path.Combine(Path.GetDirectoryName(mapPath) ?? "", "010_jungle.map");
        if (game == "h3" && File.Exists(campaign) && (only == null || only.Split(',').Contains("hands")))
        {
            var hc = CacheFactory.ReadCacheFile(campaign);
            Model(hc, new TagDump(hc, pluginDir) { Blobs = new Dictionary<string, byte[]>() }, "hands", @"objects\characters\masterchief\fp\fp");
        }
        foreach (var (key, tag, _) in WeaponsFor(game))
        {
            if (only != null && !only.Split(',').Contains(key)) continue;
            try
            {
                var w = d.Dump(ModelExport.FindTag(c, "weap", tag));
                var fp = (w["First Person"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault();
                if (fp != null) Model(c, d, key, TagOf(fp["First Person Model"]));
                var hl = TagOf(w["Model"]);
                if (!string.IsNullOrEmpty(hl))
                    Model(c, d, "world:" + key, TagOf(d.Dump(ModelExport.FindTag(c, "hlmt", hl))["Render Model"]));
            }
            catch (Exception e) { Console.WriteLine($"== {key}: FAILED {e.Message}"); }
        }
    }

    static Vm BuildH3One(string key, string weapTag)
    {
        var weap = dumper.Dump(ModelExport.FindTag(cache, "weap", weapTag));
        var fp = (weap["First Person"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault()
                 ?? throw new InvalidDataException("weapon has no First Person block");
        var vm = new Vm { Key = key, ModelTag = TagOf(fp["First Person Model"]), JmadTag = TagOf(fp["First Person Animations"]) };
        weaponFunctions = new Dictionary<string, (string import, byte[] fn)>(StringComparer.OrdinalIgnoreCase);
        vm.WorldModel = TagOf(weap["Model"]);
        if (weap["First Person Weapon Offset"] is JsonArray off && off.Count == 3)
            vm.FpOffset = new System.Numerics.Vector3(F(off[0]), F(off[1]), F(off[2]));

        var jmad = AnimH3.NormalizeReach(dumper.Dump(ModelExport.FindTag(cache, "jmad", vm.JmadTag)));
        var nodeByName = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
        foreach (JsonObject n in (JsonArray)jmad["Skeleton Nodes"])
        {
            nodeByName[n["Name"].GetValue<string>()] = vm.Nodes.Count;
            vm.Nodes.Add(new Node { Name = n["Name"].GetValue<string>(), Parent = n["Parent Node Index"].GetValue<int>() });
        }
        if (!string.IsNullOrEmpty(h3Hands))
        {
            var (c0, d0) = (cache, dumper);
            (cache, dumper) = (h3HandsCache, h3HandsDumper);
            var p0 = permutationChoice;
            permutationChoice = h3HandsChoice ?? p0;
            try { AddModel(vm, h3Hands, nodeByName, true); }
            finally { (cache, dumper) = (c0, d0); permutationChoice = p0; }
        }
        AddModel(vm, vm.ModelTag, nodeByName, false);
        foreach (var n in vm.Nodes.Where(n => !n.Bound))
            Console.WriteLine($"  {key}: graph node {n.Name} has no render model bone (identity default)");

        var groups = new List<List<AnimH3.Member>>();
        foreach (var g in (jmad["Tag Resource Groups"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
        {
            var datum = Convert.ToInt32((g["[zone] Asset Datum"]?.GetValue<string>() ?? "0x0").Replace("0x", ""), 16);
            try { groups.Add(AnimH3.ReadGroup(cache, datum)); }
            catch (Exception e) { Console.WriteLine($"  {key}: animation resource 0x{datum:X8}: {e.Message}"); groups.Add(new()); }
        }
        BakeAnimations(vm, jmad, null, groups);
        ReadActions(vm, jmad);
        try { ReadFlashes(vm, weap); }
        catch (Exception e) { Console.WriteLine($"  {key}: muzzle flash: {e.Message}"); }
        foreach (var b in (jmad["Blend Screens"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
        {
            const float Rad = MathF.PI / 180f;
            try
            {
                vm.Screens.Add(new Screen
                {
                    Label = b["Label"]?.GetValue<string>() ?? "",
                    RYaw = F(b["Right Yaw Per Frame"]) * Rad, LYaw = F(b["Left Yaw Per Frame"]) * Rad,
                    RCount = b["Right Frame Count"].GetValue<int>(), LCount = b["Left Frame Count"].GetValue<int>(),
                    DPitch = F(b["Down Pitch Per Frame"]) * Rad, UPitch = F(b["Up Pitch Per Frame"]) * Rad,
                    DCount = b["Down Pitch Frame Count"].GetValue<int>(), UCount = b["Up Pitch Frame Count"].GetValue<int>(),
                });
            }
            catch (Exception e) { Console.WriteLine($"  {key}: blend screen: {e.Message}"); }
        }
        return vm;
    }
}
