using System.Globalization;
using System.IO;
using System.Text;
using System.Text.Json.Nodes;
using Reclaimer.Blam.Common;

namespace H2Convert;

/// <summary>
/// Halo 4's own HUD, for the mod's src\hudh4.rs: hud_h4.txt lines and the art in hudpack_h4.bin.
///
/// Halo 4 draws its HUD with CUI screens (cusc), not chud: a screen is a tree of components
/// (containers, bitmap widgets, style-text widgets, data readers, shaders), each with properties
/// per overlay (the widescreen one is 1280 x 720). A screen's template instantiations bring in
/// another screen's components and their default properties (the guns' screens all instantiate
/// ui\hud\weapons\shared\switch_weapons: the weapon panel at 857, 87 top right, the reticle
/// container at 640, 360); the screen's own overlay overrides them. Positions ("left", "top") add
/// up down the tree; opacity multiplies; a tint is the nearest one set.
///
/// What the mod draws:
///   h4w BLOCK KIND NAME x= y= w= h= sc= px= py= rot= fx= fy= op= col=AARRGGBB ret=0|1 zoom=-1|0|1 img=NAME|- arg=..
///     KIND: img (static art), meter (lit where the art's blue <= the value: arg = shield, shield_shown,
///     ammo; col2= the spent colour), number (arg = mag, reserve, frag, plasma, battery), glyph
///     (an icon-font glyph), flash (shown while the shield is empty).
///   h4sensor x= y= r= img=disk col= blip=NAME   (the motion sensor; its backing is polyart in Halo 4)
///   h4weapon KEY BLOCK
/// Polyart (vector art: the visor frame, the radar backing) is resource data and isn't drawn.
/// The meters' blue channel is their fill order: the Assault Rifle's ammo strip numbers its 32
/// bullets 1..32, the shield bar runs 0..255 left to right (hud_meter / hud_meter_two_tone).
/// </summary>
internal static partial class HudH4
{
    sealed class Comp
    {
        public string Name, Type, Parent = "";
        public readonly Dictionary<string, JsonNode> P = new(StringComparer.OrdinalIgnoreCase);
        /// Animations bound to a value of the gun: (input, property, key times 0..1, values).
        public readonly List<(string input, string prop, double[] t, double[] v)> Tracks = new();
        /// Where the zoom-in animation ends (the property's value while scoped).
        public readonly Dictionary<string, double> ZoomIn = new(StringComparer.OrdinalIgnoreCase);
        /// A meter shader's value source (the data reader's property bound to its current meter value).
        public string MeterSource;
    }

    /// The gun values the mod can drive a bound animation with (the data reader's property).
    static string AnimInput(string source) => source switch
    {
        "prop_normalized_spread" => "spread",
        "prop_charge" => "charge",
        "prop_barrel_recovery_fraction" => "recovery",
        _ => null,
    };

    /// The input's value with the gun at rest: no bloom, no charge, ready to fire.
    /// (Halo 4's prop_barrel_recovery_fraction is the refire wait still to go: 0 when ready.)
    static double AnimRest(string input) => 0;

    static readonly HashSet<string> Animatable = new(StringComparer.OrdinalIgnoreCase) { "left", "top", "width", "height", "scale", "opacity", "rotation" };

    static double Sample(double[] t, double[] v, double x)
    {
        if (x <= t[0]) return v[0];
        for (int i = 1; i < t.Length; i++)
            if (x <= t[i]) return t[i] > t[i - 1] ? v[i - 1] + (v[i] - v[i - 1]) * (x - t[i - 1]) / (t[i] - t[i - 1]) : v[i];
        return v[^1];
    }

    static string Str(JsonNode n) => n is JsonValue v ? v.ToString() : n?.ToJsonString() ?? "";
    static string RefOf(JsonNode n) { var s = Str(n); return s.Contains(':') ? s[(s.IndexOf(':') + 1)..] : s; }
    static double Num(JsonNode n, double d = 0) =>
        n != null && double.TryParse(Str(n), NumberStyles.Float, CultureInfo.InvariantCulture, out var v) ? v : d;
    static string F(double v) => v.ToString("0.###", CultureInfo.InvariantCulture);

    /// The reticle on a target (switch_weapons): a row selector picks a row of its colour table by
    /// the data reader's prop_target_type and binds its target_color to a container's tint
    /// (reticule_art_color; rows: 0 none, 1 enemy = red, 2 friend = green; blend 1 on a target, so
    /// the colour replaces the reticle's blue). headshot_art's visibility is bound to
    /// prop_is_targeting_head (the precision guns' centre dot shows only on a head).
    static readonly HashSet<string> TargetTinted = new(StringComparer.OrdinalIgnoreCase);
    static readonly HashSet<string> HeadOnly = new(StringComparer.OrdinalIgnoreCase);
    static double[] EnemyTint;

    static void NoteTargeting(JsonObject j)
    {
        foreach (var b in (j["Property Bindings"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
        {
            var (src, dst) = (Str(b["Source Property Name"]), Str(b["Target Property Name"]));
            if (src == "target_color" && dst == "prop_tint_color") TargetTinted.Add(Str(b["Target Component Name"]));
            else if (src == "prop_is_targeting_head" && dst == "prop_visible") HeadOnly.Add(Str(b["Target Component Name"]));
        }
        foreach (var t in (j["Static Data Tables"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
        {
            var rows = (t["Rows"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().ToList();
            if (rows.Count < 2) continue;
            var c = (rows[1]["Colors"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().FirstOrDefault(x => Str(x["Name"]) == "target_color");
            if (c?["Value"] is JsonArray a && a.Count == 4) EnemyTint = a.Select(v => Num(v, 1)).ToArray();
        }
    }

    /// A screen's components with the widescreen overlay's properties, its templates' first.
    static Dictionary<string, Comp> Screen(Func<string, string, JsonObject> dump, string tag, int depth = 0)
    {
        var comps = new Dictionary<string, Comp>(StringComparer.OrdinalIgnoreCase);
        var j = depth < 4 ? dump("cusc", tag) : null;
        if (j == null) return comps;
        NoteTargeting(j);
        foreach (var t in (j["Template Instantiations"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
            foreach (var (k, c) in Screen(dump, RefOf(t["Screen Reference"]), depth + 1))
                comps[k] = c;
        foreach (var c in (j["Components"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
        {
            var name = Str(c["Name"]);
            if (name.Length == 0) continue;
            var type = Str(c["Type"]);
            if (!comps.TryGetValue(name, out var have)) comps[name] = have = new Comp { Name = name, Type = type };
            // A template's own components name their real type; the instancing screen repeats the name.
            if (type.Length > 0 && (have.Type == null || have.Type.Length == 0 || have.Type == name)) have.Type = type;
            var parent = Str(c["Parent"]);
            if (parent.Length > 0) have.Parent = parent;
        }
        var overlays = (j["Overlays"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().ToList();
        var ov = overlays.FirstOrDefault(o => Str(o["Resolution"]) == "resolution_widescreen") ?? overlays.FirstOrDefault();
        foreach (var c in (ov?["Components"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
        {
            var name = Str(c["Name"]);
            if (!comps.TryGetValue(name, out var have)) comps[name] = have = new Comp { Name = name, Type = "" };
            foreach (var k in new[] { "Long Properties", "Real Properties", "String ID Properties", "Tag Reference Properties", "String Properties", "ARGB Color Properties", "Component Pointer Properties" })
                foreach (var p in (c[k] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                {
                    var pn = Str(p["Name"] ?? p["Property"]);
                    if (pn.StartsWith("prop_")) pn = pn[5..];
                    if (pn.Length > 0) have.P[pn] = p["Value"]?.DeepClone();
                }
        }
        // A template's copy of a component: its type is that component's name (switch_weapons_charge's
        // "inventory_ammo_text_copy_template" is switch_weapons' "inventory_ammo_text_copy", the
        // battery percentage): the original's real type and its properties where the copy sets none.
        foreach (var c in comps.Values.ToList())
        {
            if (string.IsNullOrEmpty(c.Type) || c.Type == c.Name || !comps.TryGetValue(c.Type, out var src) || src == c) continue;
            c.Type = src.Type;
            foreach (var (k, v) in src.P)
                if (!c.P.ContainsKey(k)) c.P[k] = v?.DeepClone();
        }
        // The zoom animations (the zoom decision's "else" plays unzoomed, "then" scoped): the reticle
        // rests where zoom-out ends (the overlay has the Binary Rifle's lower right corner 50 px out).
        var zoomOut = comps.TryGetValue("zoom_decision", out var zd) ? Str(zd.P.GetValueOrDefault("else")) : "";
        var zoomIn = zd != null ? Str(zd.P.GetValueOrDefault("then")) : "";
        foreach (var a in (ov?["Animations"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
        {
            var an = Str(a["Name"]);
            if (an.Length == 0 || (an != zoomOut && an != zoomIn) || !Str(a["Animation Input"]).StartsWith("Time")) continue;
            foreach (var c in (a["Components"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
            {
                if (!comps.TryGetValue(Str(c["Name"]), out var have)) continue;
                foreach (var p in (c["Real Properties"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                {
                    var pn = Str(p["Name"]);
                    if (pn.StartsWith("prop_")) pn = pn[5..];
                    var keys = (p["Real Keyframes"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().ToList();
                    if (!Animatable.Contains(pn) || !Str(p["Composition"]).StartsWith("Absolute") || keys.Count == 0) continue;
                    var end = Num(keys[^1]["Value"]);
                    if (an == zoomOut) have.P[pn] = JsonValue.Create(end);
                    else have.ZoomIn[pn.ToLowerInvariant()] = end;
                }
            }
        }
        // Animations bound to the gun (the reticle opening with spread, the sniper's arcs regrowing
        // after a shot). Their values replace the overlay's: the sniper's arcs sit at x -253 there,
        // off to the left, and only the animation puts them around the dot.
        var binds = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        foreach (var b in (j["Property Bindings"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
        {
            if (Str(b["Target Property Name"]) == "prop_animation_input")
                binds[Str(b["Target Component Name"])] = Str(b["Source Property Name"]);
            else if (Str(b["Target Property Name"]) == "prop_current_meter_value" && comps.TryGetValue(Str(b["Target Component Name"]), out var meter))
                meter.MeterSource = Str(b["Source Property Name"]);
            // Art picked by a decision (the Energy Sword's energy bar: energy_meter_energysword, or
            // ..._plus with an ammo pack; the Spartan Laser's the same): its usual pick, the decision's
            // "else". The widget's own art was the plain ammo ticks (user, 2026-11-14: "the energy bar
            // is a bunch of lines next to each other").
            else if (Str(b["Target Property Name"]) == "prop_bitmap_reference"
                     && comps.TryGetValue(Str(b["Source Component Name"]), out var dec) && dec.P.GetValueOrDefault("else") is JsonNode els
                     && RefOf(els).Length > 0 && comps.TryGetValue(Str(b["Target Component Name"]), out var art))
                art.P["bitmap_reference"] = els.DeepClone();
        }
        foreach (var a in (ov?["Animations"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
        {
            if (!Str(a["Animation Input"]).StartsWith("Binding")) continue;
            var input = AnimInput(binds.GetValueOrDefault(Str(a["Name"]), ""));
            if (input == null) continue;
            foreach (var c in (a["Components"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
            {
                if (!comps.TryGetValue(Str(c["Name"]), out var have)) continue;
                foreach (var p in (c["Real Properties"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                {
                    var pn = Str(p["Name"]);
                    if (pn.StartsWith("prop_")) pn = pn[5..];
                    if (!Animatable.Contains(pn) || !Str(p["Composition"]).StartsWith("Absolute")) continue;
                    var keys = (p["Real Keyframes"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().ToList();
                    if (keys.Count == 0) continue;
                    // Each key's duration runs from the one before; the input 0..1 spans the property's total.
                    var t = new double[keys.Count];
                    var v = new double[keys.Count];
                    double sum = 0;
                    for (int i = 0; i < keys.Count; i++) { sum += Num(keys[i]["Duration"]); t[i] = sum; v[i] = Num(keys[i]["Value"]); }
                    var span = Math.Max(Num(p["Total Milliseconds"]), sum);
                    for (int i = 0; i < t.Length; i++) t[i] = span > 0 ? t[i] / span : 0;
                    have.Tracks.RemoveAll(x => x.input == input && x.prop.Equals(pn, StringComparison.OrdinalIgnoreCase));
                    have.Tracks.Add((input, pn.ToLowerInvariant(), t, v));
                    // The resting pose: the last animation of a property wins, as CUI applies them in order.
                    have.P[pn] = JsonValue.Create(Sample(t, v, AnimRest(input)));
                }
            }
        }
        return comps;
    }

    sealed class Placed
    {
        public Comp C;
        public double X, Y, Op, ParentOp;
        public double[] Tint;
        /// The tint with the reticle on an enemy (null: not under the target-coloured container).
        public double[] EnemyTint;
        public bool Ret, Head;
        public int Zoom = -1;
    }

    /// Every visible widget with its place on the 1280 x 720 screen.
    static List<Placed> Flatten(Dictionary<string, Comp> comps)
    {
        var kids = comps.Values.GroupBy(c => c.Parent ?? "").ToDictionary(g => g.Key, g => g.ToList(), StringComparer.OrdinalIgnoreCase);
        var outp = new List<Placed>();
        void Walk(string parent, double x, double y, double op, double[] tint, double[] etint, bool head, bool ret, int zoom, int depth)
        {
            if (depth > 32 || !kids.TryGetValue(parent, out var list)) return;
            foreach (var c in list)
            {
                if (c.P.TryGetValue("visible", out var vis) && Num(vis, 1) == 0) continue;
                double cx = x + Num(c.P.GetValueOrDefault("left")), cy = y + Num(c.P.GetValueOrDefault("top"));
                // The grenade counts fade in by animation (their containers are 0 at rest): shown.
                double cop = op * (c.Name is "grenade_frag_container" or "grenade_plasma_container" ? 1 : Num(c.P.GetValueOrDefault("opacity"), 1));
                // A tint multiplies its parent's (the reticle's white corners take the reticle's blue),
                // except with tint blend mode 3 (the weapon panel's own text colours).
                var own = c.P.GetValueOrDefault("tint_color") is JsonArray a && a.Count == 4 ? a.Select(v => Num(v, 1)).ToArray() : null;
                var ct = own == null ? tint : Num(c.P.GetValueOrDefault("tint_blend_mode")) == 3 ? own : own.Zip(tint, (x, y) => x * y).ToArray();
                // On an enemy the target-coloured container takes the table's red; below it tints
                // multiply as above.
                var cet = TargetTinted.Contains(c.Name) && EnemyTint != null ? EnemyTint
                    : etint == null || own == null ? etint
                    : Num(c.P.GetValueOrDefault("tint_blend_mode")) == 3 ? own : own.Zip(etint, (x, y) => x * y).ToArray();
                bool chead = head || HeadOnly.Contains(c.Name);
                bool cret = ret || c.Name.Equals("reticule_art_container", StringComparison.OrdinalIgnoreCase);
                int czoom = c.Name.Equals("scoped_art", StringComparison.OrdinalIgnoreCase) ? 1 : c.Name.Equals("unscoped_art", StringComparison.OrdinalIgnoreCase) ? 0 : zoom;
                // A reticle piece can rest invisible and fade in with an animation (the sniper's arcs).
                if (cop <= 0.001 && c.Tracks.Count == 0 && Num(c.ZoomIn.GetValueOrDefault("opacity")) <= 0) continue;
                outp.Add(new Placed { C = c, X = cx, Y = cy, Op = cop, ParentOp = op, Tint = ct, EnemyTint = cet, Head = chead, Ret = cret, Zoom = czoom });
                Walk(c.Name, cx, cy, cop, ct, cet, chead, cret, czoom, depth + 1);
            }
        }
        Walk("", 0, 0, 1, new double[] { 1, 1, 1, 1 }, null, false, false, -1, 0);
        return outp;
    }

    static string Argb(double[] t, double mul = 1) =>
        string.Concat(new[] { t[0] * mul, t[1], t[2], t[3] }.Select(v => ((int)Math.Round(Math.Clamp(v, 0, 1) * 255)).ToString("X2")));

    /// One screen's widgets as h4w lines under `block`.
    static int Emit(StringBuilder hud, string block, Dictionary<string, Comp> comps, ICacheFile cache, Runtime.HudPack pack, Dictionary<string, string> glyphs, Func<string, bool> keep = null)
    {
        int n = 0;
        // The two-tone ammo meter's colours (an explicit shader next to the tick art).
        double[] Color(string comp, string prop) =>
            comps.TryGetValue(comp, out var c) && c.P.GetValueOrDefault(prop) is JsonArray a && a.Count == 4 ? a.Select(v => Num(v, 1)).ToArray() : null;
        foreach (var p in Flatten(comps))
        {
            var c = p.C;
            var type = c.Type ?? "";
            var name = c.Name;
            if ((p.Op < 0.05 && c.Tracks.Count == 0 && Num(c.ZoomIn.GetValueOrDefault("opacity")) <= 0) || (keep != null && !keep(name))) continue;
            string kind = null, img = "-", arg = "-", col2 = null;
            bool native = false;
            if (type == "bitmap_widget" && c.P.GetValueOrDefault("bitmap_reference") is JsonNode br && RefOf(br).Length > 0)
            {
                var tag = RefOf(br);
                int seq = (int)Num(c.P.GetValueOrDefault("sequence_index"), -1), frame = (int)Num(c.P.GetValueOrDefault("sprite_frame"), 0);
                try { img = seq >= 0 || frame > 0 ? pack.Sprite(cache, tag, Math.Max(seq, 0), frame) : pack.Submap(cache, tag, 0); }
                catch (Exception e) { Console.WriteLine($"  hud_h4 {block} {name}: {tag}: {e.Message}"); img = null; }
                if (img == null) continue;
                kind = "img";
                // CUI stretches a bitmap over its box only with "scale to bounds"; otherwise it keeps
                // its own size (the Target Designator's small circle, stretched over a 240 x 160 box,
                // was a big blue ellipse over the gun's grip: user, 2026-11-13).
                native = Num(c.P.GetValueOrDefault("scale_to_bounds")) == 0;
                var shader = Str(c.P.GetValueOrDefault("shader"));
                if (name.Contains("ammo_ticks", StringComparison.OrdinalIgnoreCase))
                {
                    kind = "meter";
                    arg = "ammo";
                    var c1 = Color("shader_ammo_ticks", "color1");
                    var c2 = Color("shader_ammo_ticks", "color2");
                    if (c1 != null) p.Tint = c1;
                    if (c2 != null) col2 = Argb(c2);
                }
                else if (name.Equals("shield_bitmap", StringComparison.OrdinalIgnoreCase)) { kind = "meter"; arg = "shield"; }
                else if (name.Equals("recent_shield_damage_bitmap", StringComparison.OrdinalIgnoreCase)) { kind = "meter"; arg = "shield_shown"; }
                else if (name.Equals("no_shield_bitmap", StringComparison.OrdinalIgnoreCase)) kind = "flash";
                else if (!name.StartsWith("overshield", StringComparison.OrdinalIgnoreCase) && comps.TryGetValue(shader, out var ms)
                         && Str(ms.P.GetValueOrDefault("shader_name")).StartsWith("hud_meter", StringComparison.OrdinalIgnoreCase))
                {
                    // Art seen through a meter shader: lit up to a gun value (the Target Designator's
                    // charge meter; drawn whole it was a blue box by the reticle: user, 2026-11-11). One
                    // on a value the mod doesn't track (the shield bar's backing) is drawn whole, as before.
                    var input = AnimInput(ms.MeterSource ?? "");
                    if (input is "charge" or "recovery") { kind = "meter"; arg = input; }
                    // Without "scale to bounds" the art keeps its own size in its box (the Target
                    // Designator's 5 x 18 meter sits in a 240 x 160 box: stretched, it was the blue box).
                    native = Num(c.P.GetValueOrDefault("scale_to_bounds")) == 0;
                    Console.WriteLine($"  hud_h4 {block} {name}: meter {ms.Name} on {ms.MeterSource ?? "nothing"} -> {(kind == "meter" ? arg : "drawn whole")}{(native ? ", own size" : "")}");
                }
                else if (name.StartsWith("overshield", StringComparison.OrdinalIgnoreCase) || name.StartsWith("hit_", StringComparison.OrdinalIgnoreCase)
                         || name is "top_left" or "top_right" or "bottom_left" or "bottom_right" || name.StartsWith("blip_") || name.StartsWith("gutter_")
                         || name.Contains("grid") || name == "pulse" || shader.Contains("grid")) continue;
            }
            else if (type == "style_text_widget")
            {
                var textId = Str(c.P.GetValueOrDefault("text_id"));
                if (name.Contains("clip_ammo", StringComparison.OrdinalIgnoreCase)) { kind = "number"; arg = "mag"; }
                else if (name.Equals("inventory_ammo_styletext", StringComparison.OrdinalIgnoreCase)) { kind = "number"; arg = "reserve"; }
                // The charge guns' template (switch_weapons_charge: Spartan Laser, Energy Sword, ...) hides
                // the stock text and shows this copy: the battery left in percent, or the reserve (user,
                // 2026-11-13: "spartan laser does not show battery percentage", "sword does not ...").
                else if (name.StartsWith("inventory_ammo_text_copy", StringComparison.OrdinalIgnoreCase)) { kind = "number"; arg = textId == "energy_percentage" ? "energy" : "reserve"; }
                else if (name.StartsWith("frag_grenade_remaining")) { kind = "number"; arg = "frag"; }
                else if (name.StartsWith("plasma_grenade_remaining")) { kind = "number"; arg = "plasma"; }
                else if (name == "grenade_icon_bitmap") continue; // the incoming-grenade marker
                else if (textId.Length > 0 && glyphs.TryGetValue(textId, out var g)) { kind = "glyph"; img = g; arg = textId; }
                else continue;
            }
            // The same copy where its type is the template's own name ("inventory_ammo_text_copy": the
            // Spartan Laser's and Energy Sword's screens).
            else if (name.StartsWith("inventory_ammo_text_copy", StringComparison.OrdinalIgnoreCase)) { kind = "number"; arg = "reserve"; }
            else continue;
            double w = native ? 0 : Num(c.P.GetValueOrDefault("width")), h = native ? 0 : Num(c.P.GetValueOrDefault("height"));
            var tint = p.Tint ?? new double[] { 1, 1, 1, 1 };
            hud.Append($"h4w {block} {kind} {name} x={F(p.X)} y={F(p.Y)} w={F(w)} h={F(h)} sc={F(Num(c.P.GetValueOrDefault("scale"), 1))} " +
                       $"px={F(Num(c.P.GetValueOrDefault("pivot_x")))} py={F(Num(c.P.GetValueOrDefault("pivot_y")))} rot={F(Num(c.P.GetValueOrDefault("rotation")))} " +
                       $"fx={(Num(c.P.GetValueOrDefault("bitmap_flipx")) != 0 ? 1 : 0)} fy={(Num(c.P.GetValueOrDefault("bitmap_flipy")) != 0 ? 1 : 0)} " +
                       $"op={F(p.Op)} col={Argb(tint)} ret={(p.Ret ? 1 : 0)} zoom={p.Zoom} just={(int)Num(c.P.GetValueOrDefault("justification"), 0)} " +
                       $"size={F(StyleSize(Str(c.P.GetValueOrDefault("style_name"))))} img={img} arg={arg}{(col2 != null ? $" col2={col2}" : "")}" +
                       // The reticle's colour on an enemy, and art shown only on a head.
                       $"{(p.EnemyTint != null ? $" cole={Argb(p.EnemyTint)}" : "")}{(p.Head ? " head=1" : "")}");
            if (c.Tracks.Count > 0 || c.ZoomIn.Count > 0)
                hud.Append($" opp={F(p.ParentOp)} opo={F(Num(c.P.GetValueOrDefault("opacity"), 1))}");
            if (c.Tracks.Count > 0)
                hud.Append(" anim=" + string.Join("+",
                    c.Tracks.GroupBy(x => x.input).Select(g => g.Key + string.Concat(g.Select(x =>
                        "/" + x.prop + string.Concat(x.t.Zip(x.v, (a, b) => $":{F(a)}:{F(b)}")))))));
            // Scoped: how far each property moves from the resting pose.
            var zin = c.ZoomIn.Select(z => (z.Key, d: z.Value - Num(c.P.GetValueOrDefault(z.Key), z.Key is "opacity" or "scale" ? 1 : 0)))
                .Where(z => Math.Abs(z.d) > 0.001).ToList();
            if (zin.Count > 0) hud.Append(" zin=" + string.Join("/", zin.Select(z => $"{z.Key}:{F(z.d)}")));
            hud.AppendLine();
            n++;
        }
        return n;
    }

    /// A text style's size: Halo 4 names them by it ("hud_17_t": 17 virtual pixels).
    static double StyleSize(string style)
    {
        var parts = style.Split('_');
        return parts.Length >= 2 && double.TryParse(parts[1], NumberStyles.Float, CultureInfo.InvariantCulture, out var v) ? v : 16;
    }

    /// A white disk with a soft edge (the motion sensor's backing; Halo 4's is polyart).
    static void Disk(Runtime.HudPack pack, string name, int size)
    {
        var rgba = new byte[size * size * 4];
        float r = size * 0.5f - 1;
        for (int y = 0; y < size; y++)
            for (int x = 0; x < size; x++)
            {
                float d = MathF.Sqrt((x + 0.5f - size * 0.5f) * (x + 0.5f - size * 0.5f) + (y + 0.5f - size * 0.5f) * (y + 0.5f - size * 0.5f));
                float a = Math.Clamp(r - d, 0f, 1f);
                int i = 4 * (y * size + x);
                rgba[i] = rgba[i + 1] = rgba[i + 2] = 255;
                rgba[i + 3] = (byte)(a * 255);
            }
        pack.AddRgba(name, size, size, rgba);
    }

    public static void Build(ICacheFile cache, Func<string, string, JsonObject> dump, string outDir, IEnumerable<(string key, string weap)> guns, Func<uint, int, byte[]> peek = null)
    {
        var hud = new StringBuilder();
        hud.AppendLine($"# Generated by H2Convert runtime_h4 on {DateTime.Now:yyyy-MM-dd HH:mm}: Halo 4's own HUD (src\\hudh4.rs).");
        hud.AppendLine("# Built from the user's own files; never commit or share.");
        hud.AppendLine("h4hud vw=1280 vh=720");
        var pack = new Runtime.HudPack { Prefix = "h4_" };

        // Weapon pictures and grenade icons: glyphs of MCC's icon font, by the HUD's text ids.
        var screens = guns.Select(g => (g.key, screen: RefOf(dump("weap", g.weap)?["HUD Screen Reference"]))).ToList();
        var player = new[] { @"ui\hud\player_huds\shared\base_hud" };
        var textIds = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (var s in screens.Select(x => x.screen).Concat(player).Where(s => s.Length > 0).Distinct())
            foreach (var c in Screen(dump, s).Values)
                if (c.Type == "style_text_widget" && Str(c.P.GetValueOrDefault("text_id")) is var t && t.Length > 0) textIds.Add(t);
        var glyphs = ReachIcons.AddGlyphs(pack, cache, textIds, "h4_glyph_");
        Console.WriteLine($"runtime_h4: {glyphs.Count} of {textIds.Count} HUD text ids are icon glyphs");

        // The player's HUD: the shield bar (and grenades, when their screens resolve).
        int pn = 0;
        foreach (var s in player)
            pn += Emit(hud, "player", Screen(dump, s), cache, pack, glyphs,
                // The shield bar and the grenades (base_hud also holds medals, ordnance and the like).
                n => n.Contains("shield", StringComparison.OrdinalIgnoreCase) || n.Contains("grenade", StringComparison.OrdinalIgnoreCase));
        // The motion sensor: its template's sensor area (bottom left).
        var radar = Screen(dump, @"ui\hud\player_huds\shared\radar\radar");
        var placed = Flatten(radar);
        var ms = placed.FirstOrDefault(p => p.C.Name == "motion_sensor_widget");
        var blip = radar.TryGetValue("blip_main_body", out var bm) && bm.P.GetValueOrDefault("bitmap_reference") is JsonNode bmr ? RefOf(bmr) : null;
        if (ms != null)
        {
            Disk(pack, "h4_radar_disk", 128);
            string blipImg = "-";
            try { if (blip != null) blipImg = pack.Sprite(cache, blip, 0, 0) ?? "-"; } catch { }
            double size = Num(ms.C.P.GetValueOrDefault("width"), 100);
            var backer = placed.FirstOrDefault(p => p.C.Name == "radar_backer");
            hud.AppendLine($"h4sensor x={F(ms.X + size * 0.5)} y={F(ms.Y + size * 0.5)} r={F(size * 0.5)} img=h4_radar_disk col={Argb(backer?.Tint ?? new double[] { 1, 0.17, 0.23, 0.35 })} op={F(backer?.Op ?? 0.35)} blip={blipImg}");
        }
        int wn = 0, sn = 0;
        foreach (var (key, screen) in screens)
        {
            if (screen.Length == 0) { Console.WriteLine($"  hud_h4 {key}: no HUD screen"); continue; }
            var block = screen.Replace((char)92, '/').Split('/').Last();
            if (!hud.ToString().Contains($"h4w {block} "))
            {
                // The gun's scope first (drawn under its reticle).
                if (peek != null && ScopeScreenFor(cache, screen) is string scope)
                {
                    try { sn += Scope(hud, block, scope, dump, peek, pack, cache, glyphs); }
                    catch (Exception e) { Console.WriteLine($"  scope {block}: FAILED {e.GetType().Name}: {e.Message}"); }
                }
                Emit(hud, block, Screen(dump, screen), cache, pack, glyphs);
            }
            hud.AppendLine($"h4weapon {key} {block}");
            wn++;
        }
        Directory.CreateDirectory(outDir);
        File.WriteAllText(Path.Combine(outDir, "hud_h4.txt"), hud.ToString());
        pack.Write(Path.Combine(outDir, "hudpack_h4.bin"));
        Console.WriteLine($"runtime_h4: HUD: {pn} player widgets, {wn} guns, {sn} scope pictures, {pack.Count} images");
    }
}
