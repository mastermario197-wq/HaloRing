using System.Globalization;
using System.IO;
using System.Text;
using System.Text.Json.Nodes;
using Reclaimer.Blam.Common;

namespace H2Convert;

/// <summary>
/// Halo 3's guns in weapons.txt's format (weapons_h3.txt), from the Master Chief Collection's halo3
/// maps (Sandbox). Halo 3's weapon, projectile and damage tags are Halo 2's with a few renames (one
/// magnetism pair, "HUD Interface" is a chdt, flags read by name); speeds are world units per second
/// as in Halo 2. Damage is converted to Halo 2 points: x (Halo 2 Chief's 70 + 30) / (Halo 3 Chief's body
/// + shield, read from his model: 45 + 70). The HUD is borrowed from Halo 2's nearest gun until the
/// Halo 3 HUD style exists. Halo 3's guns follow their own dual-wield flag (user's rule).
/// </summary>
internal static class RuntimeH3
{
    const double Wu = 3.048;
    static readonly CultureInfo Inv = CultureInfo.InvariantCulture;

    /// Halo 2's HUD each Halo 3 gun borrows (its nearest Halo 2 gun).
    static readonly Dictionary<string, string> Huds = new()
    {
        ["h3_assault_rifle"] = "smg", ["h3_battle_rifle"] = "battle_rifle", ["h3_smg"] = "smg", ["h3_magnum"] = "magnum",
        ["h3_shotgun"] = "shotgun", ["h3_sniper_rifle"] = "sniper_rifle", ["h3_rocket_launcher"] = "rocket_launcher",
        ["h3_spartan_laser"] = "rocket_launcher", ["h3_mauler"] = "shotgun", ["h3_spiker"] = "smg", ["h3_needler"] = "needler",
        ["h3_plasma_pistol"] = "pp_test", ["h3_plasma_rifle"] = "pr_hud", ["h3_brute_plasma_rifle"] = "pr_hud",
        ["h3_carbine"] = "carbine", ["h3_beam_rifle"] = "beam_rifle", ["h3_brute_shot"] = "brute_shot",
        ["h3_fuel_rod"] = "flak_cannon", ["h3_sentinel_beam"] = "pr_hud", ["h3_energy_sword"] = "plasma_sword",
        ["h3_gravity_hammer"] = "plasma_sword", ["h3_flamethrower"] = "smg", ["h3_missile_pod"] = "rocket_launcher",
        ["h3_machinegun_turret"] = "smg", ["h3_plasma_cannon"] = "pr_hud",
        ["odst_smg"] = "smg", ["odst_magnum"] = "magnum",
        ["reach_magnum"] = "magnum", ["reach_assault_rifle"] = "smg", ["reach_dmr"] = "battle_rifle", ["reach_shotgun"] = "shotgun",
        ["reach_sniper_rifle"] = "sniper_rifle", ["reach_grenade_launcher"] = "brute_shot", ["reach_rocket_launcher"] = "rocket_launcher",
        ["reach_spartan_laser"] = "rocket_launcher", ["reach_target_locator"] = "rocket_launcher", ["reach_plasma_pistol"] = "pp_test",
        ["reach_needler"] = "needler", ["reach_plasma_rifle"] = "pr_hud", ["reach_plasma_repeater"] = "pr_hud", ["reach_needle_rifle"] = "carbine",
        ["reach_spiker"] = "smg", ["reach_concussion_rifle"] = "brute_shot", ["reach_focus_rifle"] = "beam_rifle", ["reach_plasma_launcher"] = "flak_cannon",
        ["reach_fuel_rod"] = "flak_cannon", ["reach_energy_sword"] = "plasma_sword", ["reach_gravity_hammer"] = "plasma_sword",
        ["reach_machinegun_turret"] = "smg", ["reach_plasma_turret"] = "pr_hud",
        // Halo 4 (its own HUD is CUI screens, not converted yet): the nearest Halo 2 HUD.
        ["h4_magnum"] = "magnum", ["h4_assault_rifle"] = "smg", ["h4_battle_rifle"] = "battle_rifle", ["h4_dmr"] = "battle_rifle",
        ["h4_sniper_rifle"] = "sniper_rifle", ["h4_shotgun"] = "shotgun", ["h4_saw"] = "smg", ["h4_railgun"] = "rocket_launcher",
        ["h4_sticky_detonator"] = "brute_shot", ["h4_rocket_launcher"] = "rocket_launcher", ["h4_spartan_laser"] = "rocket_launcher",
        ["h4_target_designator"] = "rocket_launcher", ["h4_plasma_pistol"] = "pp_test", ["h4_needler"] = "needler",
        ["h4_covenant_carbine"] = "carbine", ["h4_beam_rifle"] = "beam_rifle", ["h4_concussion_rifle"] = "brute_shot",
        ["h4_fuel_rod"] = "flak_cannon", ["h4_energy_sword"] = "plasma_sword", ["h4_gravity_hammer"] = "plasma_sword",
        ["h4_light_rifle"] = "battle_rifle", ["h4_suppressor"] = "smg", ["h4_binary_rifle"] = "sniper_rifle",
        ["h4_scattershot"] = "shotgun", ["h4_boltshot"] = "magnum", ["h4_incineration_cannon"] = "flak_cannon",
        ["h4_machinegun_turret"] = "smg",
    };

    /// Halo 2's gun whose sounds each Halo 3 gun borrows until Halo 3's audio (FMOD banks) is converted.
    static readonly Dictionary<string, string> Sounds = new()
    {
        ["h3_assault_rifle"] = "smg", ["h3_battle_rifle"] = "battle_rifle", ["h3_smg"] = "smg", ["h3_magnum"] = "magnum",
        ["h3_shotgun"] = "shotgun", ["h3_sniper_rifle"] = "sniper_rifle", ["h3_rocket_launcher"] = "rocket_launcher",
        ["h3_spartan_laser"] = "beam_rifle", ["h3_mauler"] = "shotgun", ["h3_spiker"] = "brute_plasma_rifle", ["h3_needler"] = "needler",
        ["h3_plasma_pistol"] = "plasma_pistol", ["h3_plasma_rifle"] = "plasma_rifle", ["h3_brute_plasma_rifle"] = "brute_plasma_rifle",
        ["h3_carbine"] = "carbine", ["h3_beam_rifle"] = "beam_rifle", ["h3_brute_shot"] = "brute_shot",
        ["h3_fuel_rod"] = "fuel_rod", ["h3_sentinel_beam"] = "plasma_rifle", ["h3_energy_sword"] = "energy_sword",
        ["h3_gravity_hammer"] = "energy_sword", ["h3_flamethrower"] = "smg", ["h3_missile_pod"] = "rocket_launcher",
        ["h3_machinegun_turret"] = "smg", ["h3_plasma_cannon"] = "plasma_rifle",
        ["odst_smg"] = "smg", ["odst_magnum"] = "magnum",
        ["reach_magnum"] = "magnum", ["reach_assault_rifle"] = "smg", ["reach_dmr"] = "battle_rifle", ["reach_shotgun"] = "shotgun",
        ["reach_sniper_rifle"] = "sniper_rifle", ["reach_grenade_launcher"] = "brute_shot", ["reach_rocket_launcher"] = "rocket_launcher",
        ["reach_spartan_laser"] = "beam_rifle", ["reach_target_locator"] = "beam_rifle", ["reach_plasma_pistol"] = "plasma_pistol",
        ["reach_needler"] = "needler", ["reach_plasma_rifle"] = "plasma_rifle", ["reach_plasma_repeater"] = "plasma_rifle",
        ["reach_needle_rifle"] = "carbine", ["reach_spiker"] = "brute_plasma_rifle", ["reach_concussion_rifle"] = "brute_shot",
        ["reach_focus_rifle"] = "beam_rifle", ["reach_plasma_launcher"] = "fuel_rod", ["reach_fuel_rod"] = "fuel_rod",
        ["reach_energy_sword"] = "energy_sword", ["reach_gravity_hammer"] = "energy_sword",
        ["reach_machinegun_turret"] = "smg", ["reach_plasma_turret"] = "plasma_rifle",
        // Halo 4 (its own audio is Wwise, not converted yet): the nearest Halo 2 gun's.
        ["h4_magnum"] = "magnum", ["h4_assault_rifle"] = "smg", ["h4_battle_rifle"] = "battle_rifle", ["h4_dmr"] = "battle_rifle",
        ["h4_sniper_rifle"] = "sniper_rifle", ["h4_shotgun"] = "shotgun", ["h4_saw"] = "smg", ["h4_railgun"] = "beam_rifle",
        ["h4_sticky_detonator"] = "brute_shot", ["h4_rocket_launcher"] = "rocket_launcher", ["h4_spartan_laser"] = "beam_rifle",
        ["h4_target_designator"] = "beam_rifle", ["h4_plasma_pistol"] = "plasma_pistol", ["h4_needler"] = "needler",
        ["h4_covenant_carbine"] = "carbine", ["h4_beam_rifle"] = "beam_rifle", ["h4_concussion_rifle"] = "brute_shot",
        ["h4_fuel_rod"] = "fuel_rod", ["h4_energy_sword"] = "energy_sword", ["h4_gravity_hammer"] = "energy_sword",
        ["h4_light_rifle"] = "beam_rifle", ["h4_suppressor"] = "plasma_rifle", ["h4_binary_rifle"] = "beam_rifle",
        ["h4_scattershot"] = "brute_shot", ["h4_boltshot"] = "plasma_pistol", ["h4_incineration_cannon"] = "fuel_rod",
        ["h4_machinegun_turret"] = "smg",
    };

    /// Halo 2's gun whose effects (tracers, bolts, muzzle flashes, explosions) each gun borrows until
    /// its own game's effects are converted: the sound partner, except where that looks wrong (the
    /// Sentinel Beam fires a beam, the Needle Rifle needles; the flamethrower needs fire of its own).
    static string FxPartner(string key) => key switch
    {
        "h3_sentinel_beam" => "beam_rifle",
        "reach_needle_rifle" => "needler",
        "h3_flamethrower" => "",
        // Blue plasma, not the Fuel Rod's green: its muzzle glow is held while the launcher charges
        // (user, 2026-11-07: "plasma launcher ... fires wrong bullets"); its bolts and blast are the
        // plasma grenade's (combat.rs plasma_grenade_bolt).
        "reach_plasma_launcher" => "plasma_rifle",
        // Forerunner fire, not the Fuel Rod's green blast (user, 2026-11-13: "incineration cannon looks
        // right up until the bullet hits. then theres a green effect like seen in a fuel rod explosion"):
        // the rocket's orange fireball.
        "h4_incineration_cannon" => "rocket_launcher",
        // Halo 4's Railgun slug bursts in fire (its detonation: grenade_explosion, fireball, embers), not
        // the Beam Rifle's (its sound partner) nothing / purple (user, 2026-11-13: "railgun fires blue
        // projectile and has blue effect. that is not accurate").
        "h4_railgun" => "rocket_launcher",
        _ => Sounds.GetValueOrDefault(key, ""),
    };

    static ICacheFile cache;
    static TagDump dumper;
    static readonly Dictionary<string, JsonObject> tags = new();
    static double damageScale = 1;
    static string supportCamera = "";

    public static void Build(string mapPath, string outDir, string pluginDir) => Build("h3", mapPath, outDir, pluginDir);

    /// "h3" (Sandbox) or "odst" (h100): weapons_<game>.txt. Both in Halo 3's damage units (Chief's
    /// 115 vitality; ODST's guns are tuned on Halo 3's scale).
    public static void Build(string game, string mapPath, string outDir, string pluginDir)
    {
        var weaponList = Viewmodel.WeaponsFor(game);
        cache = CacheFactory.ReadCacheFile(mapPath);
        dumper = new TagDump(cache, pluginDir) { Blobs = new Dictionary<string, byte[]>() };
        tags.Clear();
        JsonObject chief = null;
        // Halo 4's Chief: storm_masterchief (his health scales the damage; his camera track the support guns).
        try { chief = Tag("hlmt", game == "h4" ? @"objects\characters\storm_masterchief\storm_masterchief" : @"objects\characters\masterchief\mp_masterchief\mp_masterchief"); }
        catch (Exception e) { Console.WriteLine($"runtime_{game}: Chief's model not in this map ({e.Message}); Halo 3's 45 + 70"); }
        var dmg = Block(chief, "New Damage Info").OfType<JsonObject>().FirstOrDefault();
        double body = D(dmg, "Maximum Vitality", 45), shield = D(dmg, "Maximum Shield Vitality", 70);
        damageScale = (70.0 + 30.0) / Math.Max(1, body + shield);
        // Chief's camera track for support weapons (third person): its control points' positions.
        supportCamera = "";
        try
        {
            var bipd = Tag("bipd", game == "reach" ? @"objects\characters\spartans\spartans" : game == "h4" ? @"objects\characters\storm_masterchief\storm_masterchief" : @"objects\characters\masterchief\mp_masterchief\mp_masterchief");
            if (Block(bipd, "Camera Tracks").OfType<JsonObject>().FirstOrDefault() is JsonObject ct && Ref(ct["Track"]) is JsonObject trak)
                supportCamera = string.Join(";", Block(trak, "Control Points").OfType<JsonObject>().Select(cp => Fs(A(cp, "Position"))));
            Console.WriteLine($"runtime_h3: support camera track {(supportCamera.Length > 0 ? supportCamera.Split(';').Length + " points" : "missing")}");
        }
        catch (Exception e) { Console.WriteLine($"runtime_h3: support camera: {e.Message}"); }

        var sb = new StringBuilder();
        sb.AppendLine($"# Generated by H2Convert runtime_{game} from {Path.GetFileName(mapPath)} on {DateTime.Now:yyyy-MM-dd HH:mm}.");
        sb.AppendLine($"# {(game == "h4" ? "Halo 4" : game == "reach" ? "Halo: Reach" : game == "odst" ? "Halo 3: ODST" : "Halo 3")}'s guns (Master Chief Collection), built from the user's own files; never commit or share.");
        sb.AppendLine($"# Damage in Halo 2 points (Halo 3 damage x {damageScale:F3}: Chief {body} body + {shield} shield). Speeds in m/s, distances in m, angles in degrees, times in seconds.");
        int written = 0;
        foreach (var (key, tag, name) in weaponList)
        {
            JsonObject w;
            try { w = Tag("weap", tag); }
            catch (Exception e) { Console.WriteLine($"runtime_h3: {key}: {e.Message}"); continue; }
            sb.AppendLine();
            sb.AppendLine($"[{key}]");
            sb.AppendLine($"name={name}");
            sb.AppendLine($"tag={tag}");
            sb.AppendLine($"game={game}");
            sb.AppendLine($"hud={(Huds.TryGetValue(key, out var hud) ? hud : "smg")}");
            if (Sounds.TryGetValue(key, out var snd)) sb.AppendLine($"sounds={snd}");
            if (FxPartner(key) is { Length: > 0 } fx) sb.AppendLine($"fx={fx}");
            sb.AppendLine($"class={w["Weapon Class"]?.GetValue<string>() ?? "rifle"}");
            sb.AppendLine($"dual={(game == "h3" && HasFlag(w, "Flags #3", "Can Be Dual Wielded") ? 1 : 0)}");
            sb.AppendLine("dual_only=0");
            // Halo 3's carried turrets and the flamethrower: third-person camera, support-weapon rules
            // (held on top of your two guns, Y drops it), slower movement, no crouching.
            // Halo 4 keeps these in "Flags #4" (its turret was carried in first person: user, 2026-11-11,
            // "halo 4s turrent is in 1st person rather than 3rd").
            bool Gen3Flag(string f) => HasFlag(w, "Flags #3", f) || HasFlag(w, "Flags #4", f);
            if (Gen3Flag("Uses 3rd Person Camera"))
            {
                sb.AppendLine("third_person=1");
                sb.AppendLine($"tp_pitch_range={Fs(A(w, "Support Third Person Camera Range"))}");
                if (supportCamera.Length > 0) sb.AppendLine($"tp_camera={supportCamera}");
            }
            if (Gen3Flag("Support Weapon")) sb.AppendLine("support=1");
            if (Gen3Flag("Prevents Crouching")) sb.AppendLine("no_crouch=1");
            if (D(w, "Forward Movement Penalty") > 0 || D(w, "Sideways Movement Penalty") > 0)
                sb.AppendLine($"move_penalty={F(D(w, "Forward Movement Penalty"))},{F(D(w, "Sideways Movement Penalty"))}");
            if (w["Weapon Name"]?.GetValue<string>() is string wn && wn.Length > 0) sb.AppendLine($"anim_type={wn}");
            sb.AppendLine($"zoom_levels={F(D(w, "Magnification Levels"))}");
            sb.AppendLine($"zoom_range={Fs(A(w, "Magnification Range"))}");
            sb.AppendLine($"autoaim={F(D(w, "Autoaim Angle"))},{F(D(w, "Autoaim Range") * Wu)}");
            sb.AppendLine($"magnetism={F(D(w, "Magnetism Angle"))},{F(D(w, "Magnetism Range") * Wu)}");
            sb.AppendLine($"heat_loss={F(D(w, "Heat Loss Per Second"))}");
            sb.AppendLine($"heat_recovery={F(D(w, "Heat Recovery Threshold"))}");
            sb.AppendLine($"overheat={F(D(w, "Overheated Threshold"))}");
            sb.AppendLine($"overheated_loss={F(D(w, "Overheated Heat Loss Per Second"))}");
            // Reach drives cooling through a function of heat (the Plasma Repeater's 0.06..0.25 per
            // second, cold to hot) and vents in a set time.
            if (HeatFunction(w, Str(w, "Heat Loss Function")) is byte[] loss)
                sb.AppendLine($"heat_loss_range={F(FnMin(loss))},{F(FnMax(loss))}");
            if (D(w, "Heat Venting Time") > 0) sb.AppendLine($"vent_time={F(D(w, "Heat Venting Time"))}");
            if (Ref(w["1st Hit Melee Damage"]) is JsonObject melee) sb.AppendLine($"melee_damage={F(A(melee, "Damage Upper Bound").DefaultIfEmpty(0).Max() * damageScale)}");

            if (Block(w, "Magazines").OfType<JsonObject>().FirstOrDefault() is JsonObject m)
            {
                var loaded = D(m, "Rounds Loaded Maximum");
                sb.AppendLine($"mag={F(loaded)}");
                sb.AppendLine($"reserve_start={F(Math.Max(0, D(m, "Rounds Total Initial") - loaded))}");
                sb.AppendLine($"reserve_max={F(D(m, "Rounds Inventory Maximum"))}");
                sb.AppendLine($"rounds_reloaded={F(D(m, "Rounds Reloaded"))}");
                sb.AppendLine($"reload_tag={F(D(m, "Reload Time"))}");
            }

            var barrels = Block(w, "Barrels");
            if (Block(w, "New Triggers").OfType<JsonObject>().FirstOrDefault() is JsonObject t)
            {
                sb.AppendLine($"trigger={EnumName(t, "Behavior")}");
                sb.AppendLine($"secondary_action={EnumName(t, "Secondary Action")}");
                sb.AppendLine($"charge_time={F(D(t, "Charging Time"))}");
                sb.AppendLine($"autofire_time={F(D(t, "Autofire Time"))}");
                int pi = (int)D(t, "Primary Barrel Index"), si = (int)D(t, "Secondary Barrel Index");
                if (pi >= 0 && pi < barrels.Count) WriteBarrel(sb, "", barrels[pi] as JsonObject, w, key);
                if (si >= 0 && si < barrels.Count && si != pi) WriteBarrel(sb, "alt_", barrels[si] as JsonObject, w, key);
            }
            else sb.AppendLine("trigger=melee");

            // First-person animation lengths (30 frames per second).
            if (Block(w, "First Person").OfType<JsonObject>().FirstOrDefault() is JsonObject fp && Ref(fp["First Person Animations"]) is JsonObject jmadRaw
                && AnimH3.NormalizeReach(jmadRaw) is JsonObject jmad)
                foreach (var an in Block(jmad, "Animations").OfType<JsonObject>())
                {
                    var an_name = an["Name"]?.GetValue<string>() ?? "";
                    if (!an_name.StartsWith("first_person:")) continue;
                    var k = an_name["first_person:".Length..].Replace(':', '.');
                    if (k.StartsWith("fire") || k.StartsWith("posing") || k is "moving" or "overlays" or "pitch_and_turn") continue;
                    sb.AppendLine($"anim.{k}={F(D(an, "Frame Count") / 30.0)}");
                }
            written++;
        }
        Directory.CreateDirectory(outDir);
        var path = Path.Combine(outDir, $"weapons_{game}.txt");
        File.WriteAllText(path, sb.ToString());
        Console.WriteLine($"runtime_{game}: {path}: {written} of {weaponList.Length} guns");

        // The game's own HUD (hud_<game>.txt + hudpack_<game>.bin; HudGen3.cs).
        try
        {
            JsonObject SafeTag(string cls, string name)
            {
                if (string.IsNullOrEmpty(name)) return null;
                try { return Tag(cls, name); }
                catch (Exception e) { Console.WriteLine($"  hud_{game}: {cls} {name}: {e.Message}"); return null; }
            }
            var biped = game switch
            {
                "reach" => @"objects\characters\spartans\spartans",
                "odst" => @"objects\characters\odst_recon\odst_recon",
                _ => @"objects\characters\masterchief\mp_masterchief\mp_masterchief",
            };
            // Halo 4 has CUI screens (HudH4.cs), the others chud.
            // Raw tag data behind a pointer (Halo 4's polyart scopes keep their shapes there).
            byte[] Peek(uint ptr, int len)
            {
                using var r = cache.CreateReader(cache.DefaultAddressTranslator);
                r.Seek(dumper.FileAddress(ptr), SeekOrigin.Begin);
                return r.ReadBytes(len);
            }
            if (game == "h4") HudH4.Build(cache, SafeTag, outDir, weaponList.Select(w => (w.key, w.tag)), Peek);
            else HudGen3.Build(game, cache, SafeTag, outDir, biped, weaponList.Select(w => (w.key, w.tag)));
        }
        catch (Exception e) { Console.WriteLine($"runtime_{game}: HUD FAILED {e.GetType().Name}: {e.Message}"); }
    }

    /// Guns whose fire rate runs the other way from their tag: the Plasma Repeater starts slow and
    /// speeds up as it heats until it overheats (user, 2026-10-30: "plasma repeater fires slow,
    /// gradually speeds up until it overheats"; Reach's tag goes 15 -> 3 rounds a second).
    static readonly HashSet<string> RofReversed = new() { "reach_plasma_repeater" };

    /// A weapon function's data by its export name, when it is driven by the gun's heat (Reach's heat
    /// generation, cooling and heat-driven rate of fire).
    static byte[] HeatFunction(JsonObject w, string export)
    {
        if (w == null || string.IsNullOrEmpty(export)) return null;
        foreach (var f in Block(w, "Functions").OfType<JsonObject>())
            if (Str(f, "Export Name") == export && Str(f, "Import Name") == "heat"
                && (f["Default Function"] as JsonObject)?["file"]?.GetValue<string>() is string file
                && dumper.Blobs.TryGetValue(file, out var bytes) && bytes.Length >= 32)
                return bytes;
        return null;
    }

    static double FnMin(byte[] f) => BitConverter.ToSingle(f, 4);
    static double FnMax(byte[] f) => BitConverter.ToSingle(f, 8);
    static string Str(JsonObject o, string k) => o?[k] is JsonValue v && v.TryGetValue<string>(out var s) ? s : "";

    static void WriteBarrel(StringBuilder sb, string p, JsonObject b, JsonObject w = null, string key = "")
    {
        if (b == null) return;
        var rof = A(b, "Rounds Per Second");
        if (RofReversed.Contains(key)) rof = rof.Reverse().ToArray();
        sb.AppendLine($"{p}rof={Fs(rof)}");
        // Reach's heat-driven rate of fire: the spin-up follows heat ^ exponent (function type 9:
        // min, max, exponent after the 32-byte header).
        if (HeatFunction(w, Str(b, "Rate Of Fire Acceleration")) is byte[] rf)
            sb.AppendLine($"{p}rof_heat={F(rf[0] == 9 && rf.Length >= 44 ? BitConverter.ToSingle(rf, 40) : 1)}");
        sb.AppendLine($"{p}rof_accel={F(D(b, "Acceleration Time"))}");
        sb.AppendLine($"{p}rof_decel={F(D(b, "Deceleration Time"))}");
        sb.AppendLine($"{p}shots_per_fire={F(A(b, "Shots Per Fire").DefaultIfEmpty(1).First())}");
        sb.AppendLine($"{p}fire_recovery={F(D(b, "Fire Recovery Time"))}");
        sb.AppendLine($"{p}rounds_per_shot={F(D(b, "Rounds Per Shot"))}");
        // From Halo 3 on a shotgun's pellets are its projectile's "Conical Spread" (yaw count x pitch
        // count over a cone of Spread degrees; Halo 3, ODST, Reach and Halo 4: 15), the barrel
        // firing one: every one of these shotguns shot a single pellet (2026-11-11).
        double pellets = Math.Max(1, D(b, "Projectiles Per Shot")), cone = 0;
        try
        {
            if (pellets <= 1 && Ref(b["Projectile"]) is JsonObject pj
                && (pj["Conical Spread"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault() is JsonObject cs
                && D(cs, "Yaw Count") * D(cs, "Pitch Count") > 1)
            {
                pellets = D(cs, "Yaw Count") * D(cs, "Pitch Count");
                cone = D(cs, "Spread");
            }
        }
        catch (Exception e) { Console.WriteLine($"  {key}: projectile spread not read ({e.Message})"); }
        sb.AppendLine($"{p}pellets={F(pellets)}");
        // As in Halo 2: the first error block is the dual-wield error, "#2" the normal one.
        // Reach has one error block ("Minimum Error", "Error Angle"), no dual-wield one.
        bool single = A(b, "Error Angle #2").Length == 0;
        // Halo 4 scales a gun's spread by its "Spread Multiplier" (the Binary Rifle's 4 degrees x 0.1:
        // without it the sniper sprayed, user, 2026-11-11: Halo 4's guns "super broken").
        double mult = w != null && w.ContainsKey("Spread Multiplier") ? D(w, "Spread Multiplier", 1) : 1;
        if (mult <= 0) mult = 1;
        string Err(string name) => cone > 0 && A(b, name).DefaultIfEmpty(0).Max() < cone ? Fs(new[] { cone, cone }) : Fs(A(b, name).Select(x => x * mult).ToArray());
        sb.AppendLine($"{p}error_min={F(D(b, single ? "Minimum Error" : "Minimum Error #2") * mult)}");
        sb.AppendLine($"{p}error={Err(single ? "Error Angle" : "Error Angle #2")}");
        sb.AppendLine($"{p}error_accel={F(D(b, "Acceleration Time #2", single ? 0.5 : 0))}");
        sb.AppendLine($"{p}error_decel={F(D(b, "Deceleration Time #2"))}");
        sb.AppendLine($"{p}dual_error_min={F(D(b, "Minimum Error"))}");
        sb.AppendLine($"{p}dual_error={Err("Error Angle")}");
        // Reach: heat per round through a function of heat (the Plasma Repeater's constant 0.03).
        var heat = D(b, "Heat Generated Per Round");
        if (heat == 0 && HeatFunction(w, Str(b, "Heat Generated Per Round Function")) is byte[] hf)
            heat = hf[0] == 1 ? FnMin(hf) : (FnMin(hf) + FnMax(hf)) / 2;
        sb.AppendLine($"{p}heat_per_round={F(heat)}");
        sb.AppendLine($"{p}age_per_round={F(D(b, "Age Generated Per Round"))}");
        sb.AppendLine($"{p}dual_damage_scale={F(D(b, "Dual Wield Damage Scale", 1))}");

        if (Ref(b["Projectile"]) is not JsonObject proj) return;
        sb.AppendLine($"{p}proj=h3_{Short(RefName(b["Projectile"]))}");
        // The mod's projectile flags (h2data.rs PROJ_*) are the tag's bit positions.
        int flags = (HasFlag(proj, "Flags #2", "Has Super Combining Explosion") ? 1 << 3 : 0)
                    | (HasFlag(proj, "Flags #2", "Damage Scales Based On Distance") ? 1 << 4 : 0)
                    | (HasFlag(proj, "Flags #2", "Travels Instantaneously") ? 1 << 5 : 0);
        sb.AppendLine($"{p}proj_flags={flags}");
        sb.AppendLine($"{p}proj_speed={F(D(proj, "Initial Velocity") * Wu)},{F(D(proj, "Final Velocity") * Wu)}");
        sb.AppendLine($"{p}proj_accel_range={Fs(A(proj, "Acceleration Range").Select(x => x * Wu).ToArray())}");
        sb.AppendLine($"{p}proj_range={F(D(proj, "Maximum Range") * Wu)}");
        sb.AppendLine($"{p}proj_reach={F(D(proj, "Maximum Range") * Wu)}");
        sb.AppendLine($"{p}proj_air_damage_range={Fs(A(proj, "Air Damage Range").Select(x => x * Wu).ToArray())}");
        sb.AppendLine($"{p}proj_guided={F(D(proj, "Guided Angular Velocity Lower"))},{F(D(proj, "Guided Angular Velocity Upper"))}");
        sb.AppendLine($"{p}proj_gravity={F(D(proj, "Air Gravity Scale"))}");
        sb.AppendLine($"{p}proj_timer={Fs(A(proj, "Timer"))}");
        sb.AppendLine($"{p}proj_timer_starts={EnumValue(proj["Detonation Timer Starts"])}");
        sb.AppendLine($"{p}proj_radius={F(D(proj, "Collision Radius") * Wu)}");
        WriteDamage(sb, p + "impact", Ref(proj["Impact Damage"]));
        WriteDamage(sb, p + "det", Ref(proj["Detonation Damage"]));
        var superCount = D(proj, "Super Detonation Projectile Count");
        if (superCount > 0)
        {
            sb.AppendLine($"{p}super_count={F(superCount)}");
            WriteDamage(sb, p + "super", Ref(proj["Super Detonation Damage"]));
        }
    }

    static void WriteDamage(StringBuilder sb, string p, JsonObject j)
    {
        if (j == null) return;
        var up = A(j, "Damage Upper Bound");
        sb.AppendLine($"{p}_damage={F(D(j, "Damage Lower Bound") * damageScale)},{F((up.Length > 0 ? up[0] : 0) * damageScale)},{F((up.Length > 1 ? up[1] : 0) * damageScale)}");
        var r = A(j, "Radius");
        sb.AppendLine($"{p}_radius={F((r.Length > 0 ? r[0] : 0) * Wu)},{F((r.Length > 1 ? r[1] : 0) * Wu)}");
        // Halo 3 keeps the flag in "Flags", ODST's layout in "Flags #2".
        sb.AppendLine($"{p}_headshot={(HasFlag(j, "Flags", "Can Cause Headshots") || HasFlag(j, "Flags #2", "Can Cause Headshots") ? 1 : 0)}");
        sb.AppendLine($"{p}_category={EnumName(j, "Category")}");
        // The push a blast gives what it hits (wu/s -> m/s): the mod's grenade and rocket jumps.
        sb.AppendLine($"{p}_accel={F(D(j, "Instantaneous Acceleration") * Wu)}");
    }

    // ------------------------------------------------------------------ helpers

    static JsonObject Tag(string cls, string name)
    {
        var k = cls + ":" + name;
        if (!tags.TryGetValue(k, out var o)) tags[k] = o = dumper.Dump(ModelExport.FindTag(cache, cls, name));
        return o;
    }

    static string RefName(JsonNode n) { var s = n?.GetValue<string>() ?? ""; return s.Contains(':') ? s[(s.IndexOf(':') + 1)..] : s; }

    static JsonObject Ref(JsonNode n)
    {
        var s = n?.GetValue<string>() ?? "";
        if (!s.Contains(':')) return null;
        try { return Tag(s[..s.IndexOf(':')], s[(s.IndexOf(':') + 1)..]); }
        catch { return null; }
    }

    static string Short(string tagName) => tagName?.Replace('\\', '/').Split('/')[^1];

    static double D(JsonObject o, string k, double def = 0)
    {
        if (o == null || !o.TryGetPropertyValue(k, out var n) || n == null) return def;
        try { return n.GetValue<double>(); } catch { }
        return double.TryParse(n.ToString(), NumberStyles.Float, Inv, out var v) ? v : def;
    }

    static double[] A(JsonObject o, string k) =>
        o != null && o.TryGetPropertyValue(k, out var n) && n is JsonArray a
            ? a.Select(x => double.TryParse(x?.ToString(), NumberStyles.Float, Inv, out var v) ? v : 0).ToArray()
            : Array.Empty<double>();

    static JsonArray Block(JsonObject o, string k) => o != null && o.TryGetPropertyValue(k, out var n) && n is JsonArray a ? a : new JsonArray();

    static bool HasFlag(JsonObject o, string field, string flag) =>
        Block(o, field).Any(x => string.Equals(x?.GetValue<string>(), flag, StringComparison.OrdinalIgnoreCase));

    static int EnumValue(JsonNode n)
    {
        var s = n?.ToString() ?? "";
        int a = s.LastIndexOf('('), b = s.LastIndexOf(')');
        return a >= 0 && b > a && int.TryParse(s[(a + 1)..b], out var v) ? v : int.TryParse(s, out var w) ? w : 0;
    }

    /// An enum's option name as weapons.txt spells it ("Latch-Autofire (2)" -> latch_autofire).
    static string EnumName(JsonObject o, string k)
    {
        var s = o?[k]?.ToString() ?? "";
        int a = s.LastIndexOf('(');
        if (a > 0) s = s[..a];
        return s.Trim().ToLowerInvariant().Replace('-', '_').Replace(' ', '_');
    }

    static string F(double v) => Math.Round(v, 6).ToString(Inv);

    static string Fs(params double[] v) => string.Join(",", v.Select(F));
}
