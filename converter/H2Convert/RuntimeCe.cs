using System.Globalization;
using System.IO;
using System.Text;
using System.Text.Json.Nodes;
using Reclaimer.Blam.Common;

namespace H2Convert;

/// <summary>
/// Halo: Combat Evolved's guns for the mod's weapon logic (weapons_ce.txt, the same format as Halo 2's
/// weapons.txt) and their scopes (hud_ce.txt + hudpack_ce.bin, the same format as Halo 2's HUD), from
/// the Master Chief Collection's halo1 maps. Layouts: Assembly's Halo1MCC plugins (weap, proj, jpt!,
/// effe, wphi) and Invader's definitions (antr), in converter\plugins_h1mcc.
///
/// Units: CE world units are 3.048 m (as Halo 2's); projectile velocities are stored per game tick
/// (30 a second). Damage: CE points scaled by Halo 2's player vitality over CE's, so a CE gun takes
/// as many shots against the mod's Halo 2 Chief (70 shield + 30 body) as against CE's (the cyborg's
/// collision model: 75 body + 75 shield). Explosions are in the projectile's detonation effect (a
/// jpt! part), a stuck needle's in "Attached Detonation Damage", the needle supercombine's in "Super
/// Detonation". The user's rules: labelled "(CE)", never dual wielded.
/// </summary>
internal static class RuntimeCe
{
    const float Wu = 3.048f;
    const float TicksPerSecond = 30f;
    const float DamageScale = (70f + 30f) / (75f + 75f);
    /// CE needles supercombine at 7 (Halopedia, CE:Needler); the count is the engine's, not a tag field.
    const int NeedleSuperCount = 7;
    /// HUD units (1/960 of the screen height) per pixel of CE's HUD art: MCC's art is twice CE's HUD
    /// units. Measured at 1080p on Halopedia's MCC screenshots: the pistol's 100 px reticle is 58 px
    /// unzoomed (53 zoomed), the "2x" glyph's 92 x 55 px is 44 x 31, the shield panel's 481 px 271 px.
    const float CeSpriteScale = 0.5f;
    /// A trigger with no rate of fire fires once per pull; at most this often.
    const float PullRecovery = 0.1f;

    /// The mod's stance class for each CE gun (its legs and third-person body animations).
    static readonly Dictionary<string, string> Classes = new()
    {
        ["ce_pistol"] = "pistol",
        ["ce_assault_rifle"] = "rifle",
        ["ce_shotgun"] = "rifle",
        ["ce_sniper_rifle"] = "rifle",
        ["ce_rocket_launcher"] = "missile",
        ["ce_plasma_pistol"] = "pistol",
        ["ce_plasma_rifle"] = "rifle",
        ["ce_needler"] = "pistol",
        ["ce_fuel_rod"] = "missile",
        ["ce_flamethrower"] = "support",
    };

    /// The Halo 2 HUD each CE gun borrows for its ammo display (Halo 2's nearest gun) until the CE HUD
    /// style exists. CE's own scope is added on top ("+<key>_zoom").
    static string CeFxPartner(string key) => key switch
    {
        "ce_pistol" => "magnum", "ce_assault_rifle" => "smg", "ce_shotgun" => "shotgun", "ce_sniper_rifle" => "sniper_rifle",
        "ce_rocket_launcher" => "rocket_launcher", "ce_plasma_pistol" => "plasma_pistol", "ce_plasma_rifle" => "plasma_rifle",
        "ce_needler" => "needler", "ce_fuel_rod" => "fuel_rod",
        _ => "",
    };

    static readonly Dictionary<string, string> Huds = new()
    {
        ["ce_pistol"] = "magnum",
        ["ce_assault_rifle"] = "smg",
        ["ce_shotgun"] = "shotgun",
        ["ce_sniper_rifle"] = "sniper_rifle",
        ["ce_rocket_launcher"] = "rocket_launcher",
        ["ce_plasma_pistol"] = "pp_test",
        ["ce_plasma_rifle"] = "pr_hud",
        ["ce_needler"] = "needler",
        ["ce_fuel_rod"] = "flak_cannon",
        ["ce_flamethrower"] = "smg",
    };

    /// The projectile names the mod sees (its 2D markers pick a look from the name: "plasma_pistol"
    /// green, "plasma" blue, "needle", "rocket", "flak" the fuel rod's).
    static readonly Dictionary<string, string> ProjNames = new()
    {
        ["ce_pistol"] = "ce_pistol_bullet",
        ["ce_assault_rifle"] = "ce_assault_rifle_bullet",
        ["ce_shotgun"] = "ce_shotgun_pellet",
        ["ce_sniper_rifle"] = "ce_sniper_bullet",
        ["ce_rocket_launcher"] = "ce_rocket",
        ["ce_plasma_pistol"] = "ce_plasma_pistol_bolt",
        ["ce_plasma_rifle"] = "ce_plasma_rifle_bolt",
        ["ce_needler"] = "ce_needle",
        ["ce_fuel_rod"] = "ce_fuel_rod_flak",
        ["ce_flamethrower"] = "ce_flame",
    };

    // Halo 2 HUD visibility flags (hud2.rs): unit flags, weapon flags.
    const int U_UNZOOMED = 1 << 6, U_ZOOM1 = 1 << 7, U_ZOOM2 = 1 << 8;
    const int W_BACKPACK = 1 << 2;

    public static void Build(string mapPath, string outDir, string pluginDir)
    {
        var cache = CacheFactory.ReadCacheFile(mapPath);
        var dumper = new TagDump(cache, pluginDir) { RawFlags = false, Blobs = new Dictionary<string, byte[]>() };
        JsonObject Dump(string cls, string tag)
        {
            if (string.IsNullOrEmpty(tag)) return null;
            try { return dumper.Dump(ModelExport.FindTag(cache, cls, tag)); }
            catch (Exception e) { Console.WriteLine($"runtime_ce: {cls} {tag}: {e.GetType().Name}: {e.Message}"); return null; }
        }
        var sb = new StringBuilder();
        sb.AppendLine($"# Generated by H2Convert runtime_ce from {Path.GetFileName(mapPath)} on {DateTime.Now:yyyy-MM-dd HH:mm}.");
        sb.AppendLine("# Halo: Combat Evolved's guns (Master Chief Collection), built from the user's own files; never commit or share.");
        sb.AppendLine($"# Damage in Halo 2 points (CE damage x {DamageScale:F3}). Speeds in m/s, distances in m, angles in degrees, times in seconds.");
        var hud = new StringBuilder();
        hud.AppendLine($"# Generated by H2Convert runtime_ce from {Path.GetFileName(mapPath)} on {DateTime.Now:yyyy-MM-dd HH:mm}.");
        hud.AppendLine("# Halo: Combat Evolved's scopes in the mod's HUD format (hud.txt); built from the user's own files.");
        var pack = new Runtime.HudPack { Prefix = "ce_" };
        packedMasks.Clear();
        var shaders = new SortedDictionary<string, string>();
        int written = 0;
        var weaponHuds = new List<(string key, string wphi)>();

        foreach (var (key, tag, name) in Viewmodel.CeWeapons)
        {
            try
            {
                var weap = Dump("weap", tag) ?? throw new InvalidDataException("no weapon tag");
                var mag = (weap["Magazines"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault();
                var trigs = (weap["Triggers"] as JsonArray)?.OfType<JsonObject>().ToList() ?? new();
                var t0 = trigs.FirstOrDefault() ?? throw new InvalidDataException("no trigger");
                var t1 = trigs.Skip(1).FirstOrDefault();
                // The Plasma Pistol: a pull fires trigger 0's bolt, holding charges trigger 1's.
                bool charge = D(t0["Charging Time"]) > 0 && t1 != null;
                bool semi = Flags(t0).Any(f => f.Contains("Not Repeat"));
                var melee = Dump("jpt!", Ref(weap["Player Melee Damage"]));
                var antr = Dump("antr", Ref(weap["First Person Animations"]));
                int zoomLevels = I(weap["Magnification Levels"]);
                weaponHuds.Add((key, Ref(weap["HUD Interface"])));
                string zoomHud = null;
                if (zoomLevels > 0)
                {
                    try { zoomHud = ZoomHud(cache, Dump, Dump("wphi", Ref(weap["HUD Interface"])), key, zoomLevels, hud, pack, shaders); }
                    catch (Exception e) { Console.WriteLine($"runtime_ce: {key}: scope FAILED {e.GetType().Name}: {e.Message}"); }
                }

                sb.AppendLine();
                sb.AppendLine($"[{key}]");
                sb.AppendLine($"name={name}");
                sb.AppendLine($"tag={tag}");
                sb.AppendLine("game=ce");
                sb.AppendLine($"hud={Huds.GetValueOrDefault(key, "magnum")}{(zoomHud != null ? "+" + zoomHud : "")}");
                // Halo 2's gun whose effects (tracers, bolts, muzzle flashes, explosions) it borrows
                // until CE's own are converted (the Flamethrower needs fire of its own).
                if (CeFxPartner(key) is { Length: > 0 } fx) sb.AppendLine($"fx={fx}");
                sb.AppendLine($"class={Classes.GetValueOrDefault(key, "rifle")}");
                sb.AppendLine("dual=0");
                sb.AppendLine("dual_only=0");
                sb.AppendLine($"zoom_levels={zoomLevels}");
                sb.AppendLine($"zoom_range={Pair(weap["Magnification Range"])}");
                sb.AppendLine($"autoaim={F(D(weap["Autoaim Angle"]))},{F(D(weap["Autoaim Range"]) * Wu)}");
                sb.AppendLine($"magnetism={F(D(weap["Magnetism Angle"]))},{F(D(weap["Magnetism Range"]) * Wu)}");
                // CE has one heat loss rate, overheated or not.
                sb.AppendLine($"heat_loss={F(D(weap["Heat Loss Per Second"]))}");
                sb.AppendLine($"heat_recovery={F(D(weap["Heat Recovery Threshold"]))}");
                sb.AppendLine($"overheat={F(D(weap["Overheated Threshold"]))}");
                sb.AppendLine($"overheated_loss={F(D(weap["Heat Loss Per Second"]))}");
                sb.AppendLine($"melee_damage={F(MaxDamage(melee) * DamageScale)}");
                // Covenant guns have no magazine: they run on their battery (age per round).
                int loaded = I(mag?["Rounds Loaded Maximum"]), initial = I(mag?["Rounds Total Initial"]), max = I(mag?["Rounds Total Maximum"]);
                sb.AppendLine($"mag={loaded}");
                sb.AppendLine($"reserve_start={Math.Max(0, initial - loaded)}");
                sb.AppendLine($"reserve_max={Math.Max(0, max - loaded)}");
                sb.AppendLine($"rounds_reloaded={I(mag?["Rounds Reloaded"])}");
                sb.AppendLine($"reload_tag={F(D(mag?["Reload Time"]))}");
                sb.AppendLine($"pickup_rounds={loaded * 2}");
                sb.AppendLine($"trigger={(charge ? "latch_autofire" : semi ? "latch" : "spew")}");
                sb.AppendLine($"secondary_action={(charge ? "charge" : "fire")}");
                sb.AppendLine($"charge_time={F(D(t0["Charging Time"]))}");
                sb.AppendLine("autofire_time=0");
                Barrel(sb, "", key, t0, false, Dump);
                if (charge) Barrel(sb, "alt_", key, t1, true, Dump);
                // First-person animation lengths (30 frames a second), by the mod's labels.
                foreach (JsonObject a in (antr?["animations"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                {
                    var an = a["name"]?.GetValue<string>() ?? "";
                    if (Viewmodel.CeLabel(key, an) is not string label || !label.StartsWith("actions:")) continue;
                    sb.AppendLine($"anim.{label["actions:".Length..]}={F(I(a["frame count"]) / TicksPerSecond)}");
                }
                written++;
                Console.WriteLine($"runtime_ce: {key} ({name}): {(loaded > 0 ? $"mag {loaded}" : "battery")}, {Pair(t0["Rounds Per Second"])} rps, " +
                                  $"{(charge ? "charge " : semi ? "semi-auto " : "automatic ")}{(zoomHud != null ? $", scope {zoomHud}" : "")}");
            }
            catch (Exception e) { Console.WriteLine($"runtime_ce: {key}: FAILED {e.GetType().Name}: {e.Message}"); }
        }
        Directory.CreateDirectory(outDir);
        var path = Path.Combine(outDir, "weapons_ce.txt");
        File.WriteAllText(path, sb.ToString());
        Console.WriteLine($"runtime_ce: {path}: {written} of {Viewmodel.CeWeapons.Length} guns");
        try { Flashlight(cache, mapPath, outDir); }
        catch (Exception e) { Console.WriteLine($"runtime_ce: flashlight FAILED {e.GetType().Name}: {e.Message}"); }
        try { HudCe.Build(cache, Dump, hud, pack, weaponHuds); }
        catch (Exception e) { Console.WriteLine($"runtime_ce: CE HUD FAILED {e.GetType().Name}: {e.Message} {e.StackTrace}"); }
        foreach (var line in shaders.Values) hud.AppendLine(line);
        File.WriteAllText(Path.Combine(outDir, "hud_ce.txt"), hud.ToString());
        pack.Write(Path.Combine(outDir, "hudpack_ce.bin"));
        Console.WriteLine($"runtime_ce: hud_ce.txt + hudpack_ce.bin ({pack.Count} images, {shaders.Count} shaders)");
    }

    /// One barrel's lines (prefix "" or "alt_"): fire rate, spread, heat, battery, projectile, damage.
    static void Barrel(StringBuilder sb, string p, string key, JsonObject trig, bool alt, Func<string, string, JsonObject> dump)
    {
        var rps = trig["Rounds Per Second"] as JsonArray;
        bool noRate = D(rps?[0]) <= 0 && D(rps?[1]) <= 0;
        sb.AppendLine($"{p}rof={Pair(trig["Rounds Per Second"])}");
        sb.AppendLine($"{p}rof_accel={F(D(trig["Acceleration Time"]))}");
        sb.AppendLine($"{p}rof_decel={F(D(trig["Deceleration Time"]))}");
        sb.AppendLine($"{p}shots_per_fire=1");
        sb.AppendLine($"{p}fire_recovery={F(noRate ? PullRecovery : 0)}");
        sb.AppendLine($"{p}rounds_per_shot={I(trig["Rounds Per Shot"])}");
        sb.AppendLine($"{p}pellets={Math.Max(1, I(trig["Projectiles Per Shot"]))}");
        sb.AppendLine($"{p}error_min={F(D(trig["Minimum Error"]))}");
        sb.AppendLine($"{p}error={Pair(trig["Error Angle"])}");
        sb.AppendLine($"{p}error_accel={F(D(trig["Acceleration Time #2"]))}");
        sb.AppendLine($"{p}error_decel={F(D(trig["Deceleration Time #2"]))}");
        sb.AppendLine($"{p}dual_error_min=0");
        sb.AppendLine($"{p}dual_error=0,0");
        sb.AppendLine($"{p}heat_per_round={F(D(trig["Heat Generated Per Round"]))}");
        sb.AppendLine($"{p}age_per_round={F(D(trig["Age Generated Per Round"]))}");
        sb.AppendLine($"{p}dual_damage_scale=0");

        var proj = dump("proj", Ref(trig["Projectile"]));
        if (proj == null) return;
        var impact = dump("jpt!", Ref(proj["Impact Damage"]));
        // Detonation: a stuck needle's own damage, else the detonation effect's damage part.
        var det = dump("jpt!", Ref(proj["Attached Detonation Damage"])) ?? EffectDamage(dump, Ref(proj["Effect"]));
        var super_ = EffectDamage(dump, Ref(proj["Super Detonation"]));
        float v0 = D(proj["Initial Velocity"]) * TicksPerSecond * Wu, v1 = D(proj["Final Velocity"]) * TicksPerSecond * Wu;
        float range = D(proj["Maximum Range"]) * Wu;
        var adr = proj["Air Damage Range"] as JsonArray;
        float a0 = D(adr?[0]) * Wu, a1 = D(adr?[1]) * Wu;
        if (range <= 0) range = Math.Max(a1, 100f);
        int flags = 0;
        // CE scales damage between the air-damage distances when the lower bound is below the upper.
        if (impact != null && D(impact["Damage Lower Bound"]) < MaxUpper(impact)) flags |= 1 << 4;
        if (super_ != null) flags |= 1 << 3;
        var pname = ProjNames.GetValueOrDefault(key, key + "_projectile") + (alt ? "_charged" : "");
        sb.AppendLine($"{p}proj={pname}");
        sb.AppendLine($"{p}proj_flags={flags}");
        sb.AppendLine($"{p}proj_speed={F(v0)},{F(v1)}");
        sb.AppendLine($"{p}proj_accel_range=0,0");
        sb.AppendLine($"{p}proj_range={F(range)}");
        sb.AppendLine($"{p}proj_reach={F(range)}");
        sb.AppendLine($"{p}proj_air_damage_range={F(a0)},{F(a1)}");
        float guided = D(proj["Guided Angular Velocity"]);
        sb.AppendLine($"{p}proj_guided={F(guided)},{F(guided)}");
        sb.AppendLine($"{p}proj_gravity={F(D(proj["Air Gravity Scale"]))}");
        sb.AppendLine($"{p}proj_timer={Pair(proj["Timer"])}");
        sb.AppendLine($"{p}proj_timer_starts={EnumValue(proj["Detonation Timer Starts"])}");
        sb.AppendLine($"{p}proj_radius=0");
        if (impact != null) Damage(sb, p + "impact", impact);
        if (det != null) Damage(sb, p + "det", det);
        if (super_ != null)
        {
            sb.AppendLine($"{p}super_count={NeedleSuperCount}");
            Damage(sb, p + "super", super_);
        }
    }

    /// The strongest damage part (jpt!) of an effect, or null.
    static JsonObject EffectDamage(Func<string, string, JsonObject> dump, string effect)
    {
        var e = dump("effe", effect);
        if (e == null) return null;
        return (e["Events"] as JsonArray ?? new JsonArray()).OfType<JsonObject>()
            .SelectMany(ev => (ev["Parts"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
            .Select(pt => pt["Type"]?.GetValue<string>() ?? "")
            .Where(t => t.StartsWith("jpt!:"))
            .Select(t => dump("jpt!", t[5..]))
            .Where(j => j != null)
            .OrderByDescending(j => MaxDamage(j))
            .FirstOrDefault(j => MaxDamage(j) > 0);
    }

    static void Damage(StringBuilder sb, string p, JsonObject jpt)
    {
        float lo = D(jpt["Damage Lower Bound"]) * DamageScale;
        var up = jpt["Damage Upper Bound"] as JsonArray;
        float u0 = D(up?[0]) * DamageScale, u1 = D(up?[1]) * DamageScale;
        var rad = jpt["Radius"] as JsonArray;
        sb.AppendLine($"{p}_damage={F(lo)},{F(u0)},{F(u1)}");
        sb.AppendLine($"{p}_radius={F(D(rad?[0]) * Wu)},{F(D(rad?[1]) * Wu)}");
        bool head = Flags(jpt, "Flags #2").Any(f => f.Contains("Headshot"));
        sb.AppendLine($"{p}_headshot={(head ? 1 : 0)}");
        var cat = jpt["Category"]?.GetValue<string>() ?? "";
        sb.AppendLine($"{p}_category={(cat.Contains('(') ? cat[..cat.IndexOf('(')].Trim().ToLowerInvariant().Replace(' ', '_') : "bullet")}");
        // The push a blast gives what it hits (wu/s -> m/s; Halo CE keeps it as a vector).
        var ia = jpt["Instantaneous Acceleration"];
        float acc = ia is JsonArray v ? MathF.Sqrt(v.Sum(x => D(x) * D(x))) : D(ia);
        sb.AppendLine($"{p}_accel={F(acc * Wu)}");
    }

    // ------------------------------------------------------------------ scopes

    /// A CE gun's scope as a HUD block "<key>_zoom": the screen effect mask's ring (MCC draws the
    /// pistol and rocket masks as a sharp circle with a thin black ring, the rest blurred: the blur is
    /// not done yet), the zoom overlay ("2x"), the aim crosshair and any zoom-only crosshairs (the
    /// sniper's scope lines). All shown only zoomed; the borrowed Halo 2 block hides its own zoom widgets.
    /// Returns the block name, or null when the HUD tag has nothing for the zoom.
    static string ZoomHud(ICacheFile cache, Func<string, string, JsonObject> dump, JsonObject wphi, string key, int zoomLevels,
                          StringBuilder hud, Runtime.HudPack pack, SortedDictionary<string, string> shaders)
    {
        if (wphi == null) return null;
        var lines = new List<string>();
        string Vis(int zoom) => zoom switch
        {
            1 => $"yes={U_ZOOM1},0,0,0 no={U_UNZOOMED | U_ZOOM2},0,{W_BACKPACK},0",
            2 => $"yes={U_ZOOM2},0,0,0 no={U_UNZOOMED | U_ZOOM1},0,{W_BACKPACK},0",
            _ => $"yes={U_ZOOM1 | U_ZOOM2},0,0,0 no={U_UNZOOMED},0,{W_BACKPACK},0",
        };

        // The screen effect mask, as its ring.
        foreach (var se in (wphi["Screen Effect"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
        {
            var mask = Ref(se["Mask (Fullscreen)"]);
            if (string.IsNullOrEmpty(mask)) continue;
            var ring = MaskRing(cache, pack, mask);
            if (ring == null) continue;
            // Flag 16: the mask's edge colour fills the rest of the screen (hud2.rs F_STRETCH).
            lines.Add($"bmp name=scope_mask anchor=4 {Vis(0)} cut=0,0,0 flags=16 img={ring} ox=0 oy=0 rx=0.5 ry=0.5 " +
                      $"shader={Shader(shaders, "000000", null)} special=0 in=0,0,0,0 fx=-");
        }

        foreach (var ch in (wphi["Crosshairs"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
        {
            var type = ch["Crosshair Type"]?.GetValue<string>() ?? "";
            var map = ch["Can Use On Map Type"]?.GetValue<string>() ?? "";
            if (map.StartsWith("Splitscreen")) continue;
            var bitmap = Ref(ch["Crosshair Bitmap"]);
            bool aim = type.StartsWith("Aim"), zoomOverlay = type.StartsWith("Zoom Overlay");
            if (!aim && !zoomOverlay) continue;
            int oi = 0;
            foreach (var ov in (ch["Crosshair Overlays"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
            {
                oi++;
                var flags = Flags(ov);
                bool onlyZoomed = flags.Any(f => f.Contains("Only When Zoomed"));
                bool flashes = flags.Any(f => f.Contains("Flashes When Active"));
                bool notSprite = flags.Any(f => f.Contains("Not A Sprite"));
                int seq = I(ov["Sequence Index"]);
                var off = ov["Anchor Offset"] as JsonArray;
                int ox = I(off?[0]), oy = I(off?[1]);
                var shader = Shader(shaders, Rgb(ov["Default Color"]), flashes ? Rgb(ov["Flashing Color"]) : null);
                string In() => flashes ? "18,0,0,0" : "0,0,0,0";
                if (zoomOverlay)
                {
                    // One sprite per zoom level ("2x", "10x").
                    for (int z = 1; z <= zoomLevels; z++)
                    {
                        var img = pack.Sprite(cache, bitmap, seq, z - 1);
                        if (img == null) continue;
                        lines.Add($"bmp name=zoom_overlay_{z} anchor=4 {Vis(zoomLevels > 1 ? z : 0)} cut=0,0,0 flags=0 img={img} ox={ox} oy={oy} rx=0.5 ry=0.5 " +
                                  $"shader={shader} special=0 in={In()} fx=- sc={F(CeSpriteScale)}");
                    }
                }
                else
                {
                    // The aim crosshair while zoomed (unzoomed, the borrowed Halo 2 crosshair shows),
                    // and zoom-only crosshairs (whole bitmaps when "not a sprite").
                    var img = notSprite ? pack.Submap(cache, bitmap, seq) : pack.Sprite(cache, bitmap, seq);
                    if (img == null) continue;
                    lines.Add($"bmp name=crosshair_{oi} anchor=4 {Vis(0)} cut=0,0,0 flags=0 img={img} ox={ox} oy={oy} rx=0.5 ry=0.5 " +
                              $"shader={shader} special=0 in={In()} fx=- sc={F(CeSpriteScale)}");
                }
            }
        }
        if (lines.Count == 0) return null;
        var name = key + "_zoom";
        hud.AppendLine();
        hud.AppendLine($"nhdt {name} low_clip=0 low_ammo=0 age=0");
        foreach (var l in lines) hud.AppendLine(l);
        return name;
    }

    /// A CE scope mask's darkening layer as a black image with that alpha, at one HUD unit per mask
    /// pixel. The mask holds two layers: this one (0 inside the scope, a 255 line round it, about 130
    /// outside) and a soft blur weight (0 in the middle, 255 outside). Which channel holds which
    /// depends on the bitmap format (the pistol's A8R8G8B8 has it in colour, the sniper's A8Y8 in
    /// alpha): it's the layer whose corner is mid-grey. Checked on MCC's pistol scope at 1080p
    /// (Halopedia PistolScope-cropped.png): the ring is 270 px from the centre (the mask's 238 px x
    /// 1.125 = 268), a black line, and outside it the screen is half as bright (floor 165 -> 75).
    static readonly HashSet<string> packedMasks = new();

    static string MaskRing(ICacheFile cache, Runtime.HudPack pack, string maskTag)
    {
        var (_, dds) = Runtime.HudPack.OpenBitmap(cache, maskTag);
        var (w, h, px) = Viewmodel.DecodeDds(dds(0));
        int Lum(int i) => Math.Min(px[i * 4], Math.Min(px[i * 4 + 1], px[i * 4 + 2]));
        bool inAlpha = Math.Abs(px[3] - 128) < Math.Abs(Lum(0) - 128);
        var rgba = new byte[w * h * 4];
        int line = 0;
        for (int i = 0; i < w * h; i++)
        {
            int v = inAlpha ? px[i * 4 + 3] : Lum(i);
            rgba[i * 4 + 3] = (byte)v;
            if (v > 200) line++;
        }
        if (line == 0) return null;
        var name = "ce_" + Path.GetFileName(maskTag.Replace('\\', '/')).Replace(' ', '_') + "_shade";
        if (packedMasks.Add(name)) pack.AddRgba(name, w, h, rgba);
        Console.WriteLine($"  {maskTag}: {w}x{h}, darkening layer in {(inAlpha ? "alpha" : "colour")}, outside {(inAlpha ? px[3] : Lum(0))}/255");
        return name;
    }

    /// A "simple" HUD shader in CE's colour (and its flash colour when aimed at an enemy: input 1).
    static string Shader(SortedDictionary<string, string> shaders, string rgb, string flash)
    {
        var name = flash == null ? $"ce_{rgb}" : $"ce_{rgb}_{flash}";
        if (!shaders.ContainsKey(name))
        {
            string C(string hex) => string.Join(",", Enumerable.Range(0, 3).Select(i => F(Convert.ToInt32(hex.Substring(i * 2, 2), 16) / 255f)));
            shaders[name] = $"shad {name} tmpl=widget_simple_flash c1={C(rgb)},0 c2={C(flash ?? rgb)},0 c3=0,0,0,0 c4=0,0,0,0 c5=0,0,0,0 " +
                            $"c6=0,0,0,0 c7=0,0,0,0 c8=0,0,0,0 drive={(flash != null ? "61:input1," : "")}62:opacity";
        }
        return name;
    }

    /// "#AARRGGBB" -> "rrggbb".
    static string Rgb(JsonNode n)
    {
        var s = n?.GetValue<string>() ?? "#FFFFFFFF";
        return s.Length >= 9 ? s.Substring(3, 6).ToLowerInvariant() : "ffffff";
    }

    static IEnumerable<string> Flags(JsonObject o, string field = "Flags") =>
        (o?[field] as JsonArray)?.Select(f => f?.GetValue<string>() ?? "") ?? Enumerable.Empty<string>();
    static string Ref(JsonNode n) { var s = n?.GetValue<string>() ?? ""; return s.Contains(':') ? s[(s.IndexOf(':') + 1)..] : s; }
    static float D(JsonNode n) => n == null ? 0 : float.Parse(n.ToJsonString(), CultureInfo.InvariantCulture);
    static int I(JsonNode n) => (int)D(n);
    static string F(float v) => v.ToString("0.#####", CultureInfo.InvariantCulture);
    static string Pair(JsonNode n) => n is JsonArray a && a.Count >= 2 ? $"{F(D(a[0]))},{F(D(a[1]))}" : "0,0";
    static int EnumValue(JsonNode n)
    {
        var s = n?.ToString() ?? "0";
        var i = s.LastIndexOf('(');
        return i >= 0 && int.TryParse(s[(i + 1)..].TrimEnd(')'), out var v) ? v : (int.TryParse(s, out var w) ? w : 0);
    }
    static float MaxUpper(JsonObject jpt)
    {
        var up = jpt?["Damage Upper Bound"] as JsonArray;
        return up == null ? 0 : Math.Max(D(up[0]), D(up[1]));
    }
    static float MaxDamage(JsonObject jpt) => jpt == null ? 0 : Math.Max(D(jpt["Damage Lower Bound"]), MaxUpper(jpt));

    /// <summary>
    /// Halo CE's flashlight for the mod (flashlight_ce.txt, read by viewmodel.rs flash_spec): the
    /// cyborg's light tag, read raw in Invader's light layout (no Assembly plugin for CE lights):
    /// radius at 0x04 (world units), falloff and cutoff angles at 0x10 / 0x14 (radians), colour upper
    /// bound (ARGB) at 0x48; and its gel (the primary cube map at 0x64): the forward face's brightness
    /// by distance from its centre, GelSteps steps out to the face's edge (tan 1, 45 degrees).
    /// </summary>
    static void Flashlight(ICacheFile cache, string mapPath, string outDir)
    {
        const string LightTag = @"characters\cyborg\flashlight_cyborg";
        const string GelTag = @"characters\cyborg\bitmaps\spotlight cyborg";
        const int GelSteps = 28;
        var item = ModelExport.FindTag(cache, "ligh", LightTag);
        byte[] b;
        using (var r = cache.CreateReader(cache.DefaultAddressTranslator))
        {
            r.Seek(item.MetaPointer.Address, SeekOrigin.Begin);
            b = r.ReadBytes(0x74);
        }
        float At(int o) => BitConverter.ToSingle(b, o);
        float radius = At(0x04), falloff = At(0x10), cutoff = At(0x14);
        if (!(radius > 0 && radius < 100 && falloff >= 0 && cutoff > falloff && cutoff < MathF.PI))
            throw new InvalidDataException($"unexpected light values (radius {radius}, angles {falloff} / {cutoff})");
        var colour = new[] { At(0x4C), At(0x50), At(0x54) };
        if (colour.All(c => c <= 0)) colour = new[] { 1f, 1f, 1f };

        // The gel: its forward face (the first w x w of the faces), centred on its bright core.
        var (_, dds) = Runtime.HudPack.OpenBitmap(cache, GelTag);
        var (w, h, rgba) = Viewmodel.DecodeDds(dds(0));
        int n = Math.Min(w, h);
        float Px(int x, int y) => rgba[(y * w + x) * 4] / 255f;
        double tot = 0, sx = 0, sy = 0;
        for (int y = 0; y < n; y++)
            for (int x = 0; x < n; x++) { double v = Px(x, y) * Px(x, y); tot += v; sx += v * x; sy += v * y; }
        double cx = tot > 0 ? sx / tot + 0.5 : n / 2.0, cy = tot > 0 ? sy / tot + 0.5 : n / 2.0;
        var gel = new float[GelSteps];
        for (int i = 0; i < GelSteps; i++)
        {
            double rad = (double)i / (GelSteps - 1) * (n / 2.0), sum = 0;
            int cnt = 0;
            for (int k = 0; k < 256; k++)
            {
                double a = k / 256.0 * 2 * Math.PI;
                int x = (int)(cx + rad * Math.Cos(a)), y = (int)(cy + rad * Math.Sin(a));
                if (x >= 0 && x < n && y >= 0 && y < n) { sum += Px(x, y); cnt++; }
            }
            gel[i] = cnt > 0 ? (float)(sum / cnt) : 0;
        }
        float peak = gel.Max();
        if (peak <= 0) throw new InvalidDataException("the gel is black");
        var sb = new StringBuilder();
        sb.AppendLine($"# Generated by H2Convert runtime_ce from {Path.GetFileName(mapPath)} on {DateTime.Now:yyyy-MM-dd HH:mm}: Halo CE's flashlight");
        sb.AppendLine($"# ({LightTag} and its gel), built from the user's own files; never commit or share.");
        sb.AppendLine($"range_m={F(radius * Wu)}");
        sb.AppendLine($"falloff_deg={F(falloff * 180 / MathF.PI)}");
        sb.AppendLine($"cutoff_deg={F(cutoff * 180 / MathF.PI)}");
        sb.AppendLine($"color={string.Join(" ", colour.Select(F))}");
        sb.AppendLine($"gel={string.Join(" ", gel.Select(g => (g / peak).ToString("0.000", CultureInfo.InvariantCulture)))}");
        Directory.CreateDirectory(outDir);
        File.WriteAllText(Path.Combine(outDir, "flashlight_ce.txt"), sb.ToString());
        Console.WriteLine($"runtime_ce: flashlight_ce.txt ({F(radius * Wu)} m, {F(falloff * 180 / MathF.PI)}-{F(cutoff * 180 / MathF.PI)} deg, gel {n}x{n})");
    }
}
