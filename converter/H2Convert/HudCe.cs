using System.Globalization;
using System.IO;
using System.Text;
using System.Text.Json.Nodes;
using Reclaimer.Blam.Common;

namespace H2Convert;

/// <summary>
/// Halo: Combat Evolved's own HUD (Master Chief Collection), for the mod's CE HUD (src\hudce.rs): Chief's
/// unit HUD (shield and health panels, motion sensor), the grenade panels and every CE gun's weapon HUD
/// (its chain of wphi tags: the gun's, then "master rounds" / "master plasma" ..., then "master"), as
/// lines in hud_ce.txt with their art in hudpack_ce.bin. The mod draws them by CE's own rules
/// (the Xbox decompilation's hud_draw.c / hud_unit.c / hud_weapon.c, see MODLOG "Per-game HUDs"):
///
///   ceblock NAME corner=C parent=NAME|- inherit=0|1 cut=TOTAL,LOADED,HEAT,AGE
///   ceel BLOCK KIND state=S corner=C ox=X oy=Y sx=W sy=H img=IMAGE col=AARRGGBB flash=.. dis=..
///        fp=PERIOD fd=DELAY fn=COUNT fl=LENGTH rev=0|1  (+ the kind's own keys)
///   cedigits img=I0,..,I9 sw=SCREEN_WIDTH
///   ceunit BLOCK / cegren frag|plasma BLOCK / ceweapon KEY BLOCK
///
/// Offsets are CE HUD units (MCC draws one per 1/960 of the screen height, like Halo 2); images are
/// MCC's art at two pixels per unit. State numbers: weapon 0 total ammo, 1 loaded ammo, 2 heat, 3 age
/// (battery used), 4/5 secondary total/loaded; unit 10 background, 11 shield panel, 12 shield meter,
/// 13 health panel, 14 health meter, 15 motion sensor background, 16 its foreground, 17 its centre;
/// grenades 20 background, 21 count panel, 22 count, 23 icons.
/// </summary>
internal static class HudCe
{
    const string Cyborg = @"ui\hud\cyborg";
    const string Counter = @"ui\hud\counter";

    public static void Build(ICacheFile cache, Func<string, string, JsonObject> dump, StringBuilder hud, Runtime.HudPack pack,
                             IEnumerable<(string key, string wphi)> guns)
    {
        hud.AppendLine();
        hud.AppendLine("# Halo CE's own HUD (src\\hudce.rs), as CE draws it.");
        var w = new Writer(cache, pack, hud);

        // Digits (hud#): one sprite per digit in sequence 0.
        var counter = dump("hud#", Counter);
        var digitsTag = Ref(counter?["Digits Bitmap"]);
        if (!string.IsNullOrEmpty(digitsTag))
        {
            var imgs = Enumerable.Range(0, 10).Select(i => pack.Sprite(cache, digitsTag, 0, i) ?? "-").ToList();
            hud.AppendLine($"cedigits img={string.Join(",", imgs)} sw={I(counter["Screen Digit Width"])} bw={I(counter["Bitmap Digit Width"])} " +
                           $"xoff={I(counter["X Offset"])} yoff={I(counter["Y Offset"])}");
        }

        // Chief's unit HUD: the plugin lists its elements in order, the same field names with " #n".
        var unhi = dump("unhi", Cyborg);
        if (unhi != null)
        {
            var groups = Groups(unhi);
            int corner = EnumValue(unhi["Anchor"]);
            hud.AppendLine($"ceblock unit corner={corner} parent=- inherit=0 cut=0,0,0,0");
            // Groups: 0 background, 1 shield panel, 2 shield meter, 3 health panel, 4 health meter,
            // 5 sensor background, 6 sensor foreground, 7 sensor centre (blips).
            int[] states = { 10, 11, 12, 13, 14, 15, 16, 17 };
            for (int g = 0; g < Math.Min(groups.Count, states.Length); g++)
            {
                var o = groups[g];
                int st = states[g];
                // The motion sensor is always bottom left (hud_unit.c).
                int c = st is 15 or 16 or 17 ? 2 : -1;
                if (st == 17) { w.Point("unit", st, c, o); continue; }
                if (o.ContainsKey("Meter Bitmap"))
                {
                    var extra = st == 14
                        ? $" mid={Hex(unhi["Medium Health Left Color"])} hi={F(D(unhi["Maximum Color Health Fraction Cutoff"]))} lo={F(D(unhi["Minimum Color Health Fraction Cutoff"]))}"
                        : "";
                    w.Meter("unit", st, c, o, extra);
                }
                else w.Static("unit", st, c, o);
            }
            hud.AppendLine("ceunit unit");
        }

        // Grenades: the globals' grenade types (0 frag, 1 plasma) and their HUD interfaces.
        var matg = dump("matg", @"globals\globals");
        var grenades = ((matg?["grenades"] ?? matg?["Grenades"]) as JsonArray)?.OfType<JsonObject>().ToList() ?? new();
        for (int gi = 0; gi < Math.Min(2, grenades.Count); gi++)
        {
            var tag = Ref(grenades[gi]["hud interface"] ?? grenades[gi]["HUD Interface"]);
            var grhi = dump("grhi", tag);
            if (grhi == null) continue;
            var name = gi == 0 ? "gren_frag" : "gren_plasma";
            var groups = Groups(grhi);
            hud.AppendLine($"ceblock {name} corner={EnumValue(grhi["Anchor"])} parent=- inherit=0 cut=0,0,0,0 gcut={I(grhi["Flash Cutoff"])}");
            if (groups.Count > 0) w.Static(name, 20, -1, groups[0]);
            if (groups.Count > 1) w.Static(name, 21, -1, groups[1]);
            if (groups.Count > 2) w.Number(name, 22, -1, groups[2]);
            var bmp = Ref(grhi["Overlay Bitmap"]);
            foreach (var ov in (grhi["Overlays"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                w.Overlay(name, 23, -1, bmp, ov);
            hud.AppendLine($"cegren {(gi == 0 ? "frag" : "plasma")} {name}");
        }

        // Each gun's weapon HUD chain.
        var done = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        string Weapon(string tag, int depth)
        {
            if (string.IsNullOrEmpty(tag) || depth > 8) return null;
            if (done.TryGetValue(tag, out var have)) return have;
            var wphi = dump("wphi", tag);
            if (wphi == null) return null;
            var name = "w_" + Path.GetFileName(tag.Replace('\\', '/')).Replace(' ', '_');
            done[tag] = name;
            var parent = Weapon(Ref(wphi["Child HUD"]), depth + 1);
            bool inherit = Flags(wphi).Any(f => f.Contains("Use Parent"));
            hud.AppendLine($"ceblock {name} corner={EnumValue(wphi["Anchor"])} parent={parent ?? "-"} inherit={(inherit ? 1 : 0)} " +
                           $"cut={I(wphi["Total Ammo Cutoff"])},{I(wphi["Loaded Ammo Cutoff"])},{I(wphi["Heat Cutoff"])},{I(wphi["Age Cutoff"])}");
            bool Solo(JsonObject e) => !(e["Can Use On Map Type"]?.ToString() ?? "").StartsWith("Splitscreen");
            int State(JsonObject e) => EnumValue(e["State Attached To"]);
            int Corner(JsonObject e) => EnumValue(e["Anchor"]) is var a && a > 0 ? a - 1 : -1;
            foreach (var e in Elements(wphi, "Static Elements").Where(Solo)) w.Static(name, State(e), Corner(e), e);
            foreach (var e in Elements(wphi, "Meter Elements").Where(Solo)) w.Meter(name, State(e), Corner(e), e, "");
            foreach (var e in Elements(wphi, "Number Elements").Where(Solo))
            {
                bool div = Flags(e, "Weapon Specific Flags").Any(f => f.Contains("Divide"));
                w.Number(name, State(e), Corner(e), e, div ? " divclip=1" : "");
            }
            foreach (var e in Elements(wphi, "Overlay Elements").Where(Solo))
            {
                var bmp = Ref(e["Overlay Bitmap"]);
                foreach (var ov in (e["Overlays"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                    w.Overlay(name, State(e), Corner(e), bmp, ov);
            }
            foreach (var e in Elements(wphi, "Crosshairs").Where(Solo))
            {
                int type = EnumValue(e["Crosshair Type"]);
                var bmp = Ref(e["Crosshair Bitmap"]);
                foreach (var ov in (e["Crosshair Overlays"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                    w.Crosshair(name, type, bmp, ov);
            }
            return name;
        }
        foreach (var (key, wphi) in guns)
        {
            try
            {
                var top = Weapon(wphi, 0);
                if (top != null) hud.AppendLine($"ceweapon {key} {top}");
            }
            catch (Exception e) { Console.WriteLine($"hud_ce: {key}: weapon HUD FAILED {e.GetType().Name}: {e.Message}"); }
        }
        Console.WriteLine($"hud_ce: CE HUD: {w.Count} elements, {done.Count} weapon HUD blocks");
    }

    sealed class Writer
    {
        readonly ICacheFile cache;
        readonly Runtime.HudPack pack;
        readonly StringBuilder hud;
        public int Count;

        public Writer(ICacheFile c, Runtime.HudPack p, StringBuilder h) { cache = c; pack = p; hud = h; }

        string Img(string bitmap, int seq, int frame = 0)
        {
            if (string.IsNullOrEmpty(bitmap) || seq < 0) return "-";
            try { return pack.Sprite(cache, bitmap, seq, frame) ?? "-"; }
            catch (Exception e) { Console.WriteLine($"  hud_ce: {bitmap} #{seq}: {e.Message}"); return "-"; }
        }

        static string Place(JsonObject o)
        {
            var off = o["Anchor Offset"] as JsonArray;
            float sx = D(o["Width Scale"]), sy = D(o["Height Scale"]);
            return $"ox={I(off?[0])} oy={I(off?[1])} sx={F(sx == 0 ? 1 : sx)} sy={F(sy == 0 ? 1 : sy)}";
        }

        static string Colors(JsonObject o, string def = "Default Color") =>
            $"col={Hex(o[def])} flash={Hex(o["Flashing Color"])} dis={Hex(o["Disabled Color"])} fp={F(D(o["Flash Period"]))} " +
            $"fd={F(D(o["Flash Delay"]))} fn={I(o["Number Of Flashes"])} fl={F(D(o["Flash Length"]))} " +
            $"rev={(Flags(o, "Flash Flags").Any(f => f.Contains("Reverse")) ? 1 : 0)}";

        void Line(string block, string kind, int state, int corner, string rest)
        {
            hud.AppendLine($"ceel {block} {kind} state={state} corner={corner} {rest}");
            Count++;
        }

        public void Static(string block, int state, int corner, JsonObject o)
        {
            var img = Img(Ref(o["Interface Bitmap"]), I(o["Sequence Index"]));
            if (img == "-") return;
            Line(block, "static", state, corner, $"{Place(o)} img={img} {Colors(o)}");
        }

        public void Point(string block, int state, int corner, JsonObject o) =>
            Line(block, "point", state, corner, Place(o));

        public void Meter(string block, int state, int corner, JsonObject o, string extra)
        {
            var img = Img(Ref(o["Meter Bitmap"]), I(o["Sequence Index"]));
            if (img == "-") return;
            int flags = 0, bit = 0;
            // Plugin flag names -> hud_definitions.h bits (switch colour on state change, interpolate
            // between min/max, HSV, farthest hue, invert); "Use Xbox Shading" (bit 5) is MCC's.
            foreach (var f in Flags(o))
            {
                bit = f.Contains("State Change") ? 0 : f.Contains("Interpolate Between") || f.Contains("Interpolate Color") && !f.Contains("Hsv") ? 1
                    : f.Contains("Hsv") ? 2 : f.Contains("Farthest") || f.Contains("More Colors") ? 3 : f.Contains("Invert") ? 4 : f.Contains("Xbox") ? 5 : -1;
                if (bit >= 0) flags |= 1 << bit;
            }
            Line(block, "meter", state, corner,
                $"{Place(o)} img={img} min={Hex(o["Color At Meter Minimum"])} max={Hex(o["Color At Meter Maximum"])} fcol={Hex(o["Flash Color"])} " +
                $"empty={Hex(o["Empty Color"])} dis={Hex(o["Disabled Color"])} mflags={flags} minv={I(o["Minimum Meter Value"])} am={F(D(o["Alpha Multiplier"]))} " +
                $"ab={F(D(o["Alpha Bias"]))} vs={I(o["Value Scale"])} fade={F(D(o["Translucency"]))} opac={F(D(o["Opacity"]))}{extra}");
        }

        public void Number(string block, int state, int corner, JsonObject o, string extra = "")
        {
            var f = Flags(o).ToList();
            Line(block, "number", state, corner,
                $"{Place(o)} {Colors(o)} digits={I(o["Maximum Number Of Digits"])} lead={(f.Any(x => x.Contains("Leading")) ? 1 : 0)} " +
                $"zoomonly={(f.Any(x => x.Contains("Zoomed")) ? 1 : 0)} frac={I(o["Number Of Fractional Digits"])}{extra}");
        }

        public void Overlay(string block, int state, int corner, string bitmap, JsonObject o)
        {
            var img = Img(bitmap, I(o["Sequence Index"]));
            if (img == "-") return;
            int types = 0;
            foreach (var t in Flags(o, "Type"))
                types |= t.Contains("Flashing") ? 1 : t.Contains("Empty") ? 2 : t.Contains("Reload") ? 4 : t.Contains("Default") ? 8 : t.Contains("Always") ? 16 : 0;
            bool flashes = Flags(o).Any(x => x.Contains("Flashes"));
            Line(block, "overlay", state, corner, $"{Place(o)} img={img} {Colors(o)} types={types} flashes={(flashes ? 1 : 0)} rate={F(D(o["Frame Rate"]))}");
        }

        public void Crosshair(string block, int type, string bitmap, JsonObject o)
        {
            var f = Flags(o).ToList();
            bool notSprite = f.Any(x => x.Contains("Not A Sprite"));
            string img = notSprite ? (pack.Submap(cache, bitmap, I(o["Sequence Index"])) ?? "-") : Img(bitmap, I(o["Sequence Index"]));
            if (img == "-") return;
            Line(block, "cross", type, 4,
                $"{Place(o)} img={img} {Colors(o)} flashes={(f.Any(x => x.Contains("Flashes")) ? 1 : 0)} " +
                $"zoomonly={(f.Any(x => x.Contains("Only When Zoomed")) ? 1 : 0)} notzoomed={(f.Any(x => x.Contains("Don't Show When Zoomed") || x.Contains("Dont Show")) ? 1 : 0)} " +
                $"onezoom={(f.Any(x => x.Contains("One Zoom")) ? 1 : 0)}");
        }
    }

    /// The tag's top-level fields split into elements: a new element at every "Anchor Offset", names
    /// without their " #n" suffix (the unhi / grhi plugins repeat the same fields per element).
    static List<JsonObject> Groups(JsonObject tag)
    {
        var groups = new List<JsonObject>();
        JsonObject cur = null;
        foreach (var (k, v) in tag)
        {
            var name = k.Contains(" #") ? k[..k.IndexOf(" #")] : k;
            if (name == "Anchor Offset") { cur = new JsonObject(); groups.Add(cur); }
            if (cur == null || cur.ContainsKey(name)) continue;
            cur[name] = v?.DeepClone();
        }
        return groups;
    }

    static IEnumerable<JsonObject> Elements(JsonObject o, string field) => (o[field] as JsonArray ?? new JsonArray()).OfType<JsonObject>();

    /// "#AARRGGBB" as "AARRGGBB".
    static string Hex(JsonNode n)
    {
        var s = n?.GetValue<string>() ?? "#00000000";
        return s.StartsWith('#') && s.Length == 9 ? s[1..] : "00000000";
    }

    static IEnumerable<string> Flags(JsonObject o, string field = "Flags") =>
        (o?[field] as JsonArray)?.Select(f => f?.GetValue<string>() ?? "") ?? Enumerable.Empty<string>();
    static string Ref(JsonNode n) { var s = n?.GetValue<string>() ?? ""; return s.Contains(':') ? s[(s.IndexOf(':') + 1)..] : s; }
    static float D(JsonNode n) => n == null ? 0 : float.Parse(n.ToJsonString(), CultureInfo.InvariantCulture);
    static int I(JsonNode n) => (int)D(n);
    static string F(float v) => v.ToString("0.#####", CultureInfo.InvariantCulture);
    static int EnumValue(JsonNode n)
    {
        var s = n?.ToString() ?? "0";
        var i = s.LastIndexOf('(');
        return i >= 0 && int.TryParse(s[(i + 1)..].TrimEnd(')'), out var v) ? v : (int.TryParse(s, out var w) ? w : 0);
    }
}
