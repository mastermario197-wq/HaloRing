using System.Numerics;
using System.Text.Json.Nodes;
using Reclaimer.Geometry;

namespace H2Convert;

/// <summary>
/// Halo CE's transparent model shaders on its guns: the Assault Rifle's ammo digits and compass, the
/// Flamethrower's fuel digits and heat bar, the Fuel Rod Gun's ammo and heat displays, the plasma
/// guns' gauges, the Needler's glowing needles, the Sniper Rifle's screens. Rules from OpenCE
/// (github.com/OpenCommunityEdition/OpenCE, a rebuild of the original Xbox source):
/// - numeric (rasterizer_xbox_transparent_geometry.c): value = round(limit * f), f = the object's
///   function A, or D when the bitmap has exactly 8 frames (the compass); the model's shader
///   permutation is the digit place; frame = (value / n^place) % n, n = frame count.
/// - map animation (shaders.c, shader_texture_animation_evaluate): offset = map offset + function
///   value * animation scale ("none" counts as 1; the "one" function).
/// - meter: see vmdata.rs MatKind::CeMeter (decoded from its register combiners).
/// The object's functions A..D come from the weapon tag: each "Scale Function By" names an input
/// whose source is the object's (A In..D In) or, if none, the weapon's (A In #3..D In #3).
/// </summary>
internal static partial class Viewmodel
{
    /// The mod input each of the current CE weapon's functions A..D follows (None = not supplied).
    static Input[] ceOutputs = new Input[4];

    /// Fills ceOutputs from a CE weapon tag.
    static void CeWeaponFunctions(JsonObject weap)
    {
        ceOutputs = new Input[4];
        var fns = (weap["Functions"] as JsonArray)?.OfType<JsonObject>().ToList() ?? new();
        for (int i = 0; i < Math.Min(4, fns.Count); i++)
        {
            int by = EnumValue(fns[i]["Scale Function By"]); // 1..4 = A In..D In
            if (by is < 1 or > 4) continue;
            string letter = "ABCD"[by - 1].ToString();
            string src = weap[$"{letter} In"]?.GetValue<string>() ?? "";
            if (src.StartsWith("None")) src = weap[$"{letter} In #3"]?.GetValue<string>() ?? "";
            ceOutputs[i] = src switch
            {
                _ when src.StartsWith("Primary Ammunition") => Input.Ammo,
                _ when src.StartsWith("Heat") => Input.Heat,
                _ when src.StartsWith("Age") => Input.Age,
                _ when src.StartsWith("Compass") => Input.Compass,
                _ when src.StartsWith("Primary Charged") => Input.Charge,
                _ => Input.None,
            };
        }
        Console.WriteLine($"  CE functions A..D -> {string.Join(", ", ceOutputs)}");
    }

    /// A field by any of its names (the plugins spell them differently), ignoring case.
    static JsonNode Field(JsonObject o, params string[] names)
    {
        foreach (var n in names)
            foreach (var kv in o)
                if (string.Equals(kv.Key, n, StringComparison.OrdinalIgnoreCase)) return kv.Value;
        return null;
    }

    static bool HasFlag(JsonObject o, string flag, params string[] fields) =>
        fields.Select(f => Field(o, f) as JsonArray).Where(a => a != null)
            .Any(a => a.Any(x => x?.GetValue<string>()?.Contains(flag, StringComparison.OrdinalIgnoreCase) == true));

    static float Fl(JsonNode n) => n == null ? 0f : float.Parse(n.ToJsonString(), System.Globalization.CultureInfo.InvariantCulture);

    static Vector3 Rgb(JsonNode n) => n is JsonArray a && a.Count >= 3 ? new Vector3(Fl(a[0]), Fl(a[1]), Fl(a[2])) : Vector3.Zero;

    /// The mod input of a CE "function out" source (1..4 = A..D out), None when the mod doesn't supply it.
    static Input OutInput(int source) => source is >= 1 and <= 4 ? ceOutputs[source - 1] : Input.None;

    /// A CE transparent shader (schi, scex, sotr, smet, sgla, spla) on a gun model.
    static void CeTransparent(Mat mat, Material m, string cls)
    {
        mat.Shader = m.CustomProperties.TryGetValue("tag_name", out var t) ? t as string : null;
        int permutation = m.CustomProperties.TryGetValue("shader_permutation", out var p) && p is int pi ? pi : 0;
        JsonObject s;
        try { s = dumper.Dump(ModelExport.FindTag(cache, cls, mat.Shader)); }
        catch (Exception e) { Console.WriteLine($"  CE shader {mat.Shader} ({cls}): {e.Message}; left as Reclaimer read it"); return; }

        if (cls == "smet")
        {
            var map = TagOf(Field(s, "map"));
            if (map.Length == 0) return;
            mat.Diffuse = AddBitmap(map);
            mat.Kind = 6;
            mat.Alpha = 3;
            mat.CeInput = (byte)OutInput(EnumValue(Field(s, "value source")));
            mat.CeMin = Rgb(Field(s, "gradient min color"));
            mat.CeMax = Rgb(Field(s, "gradient max color"));
            mat.CeBackground = Rgb(Field(s, "background color"));
            bool negative = HasFlag(s, "negative", "meter flags", "flags");
            mat.Emissive = Rgb(Field(s, "flash color")) * (negative ? -1 : 1);
            Console.WriteLine($"  CE meter {mat.Name}: {map}, value from {(Input)mat.CeInput}, {mat.CeMin} -> {mat.CeMax}, background {mat.CeBackground}");
            return;
        }
        if (cls == "sgla" && TagOf(Field(s, "reflection map")) is var cube && cube.Length > 0)
        {
            // Glass (the Needler's needles): the mod's environment glass, the reflection tinted by
            // the perpendicular colour face-on and the parallel colour at grazing angles.
            mat.EnvMap = AddBitmap(cube);
            if (mat.EnvMap >= 0)
            {
                mat.Kind = 4;
                mat.EnvPerp = Rgb(Field(s, "perpendicular tint color")) * Fl(Field(s, "perpendicular brightness"));
                mat.EnvParallel = Rgb(Field(s, "parallel tint color")) * Fl(Field(s, "parallel brightness"));
                var glass = TagOf(Field(s, "diffuse map"));
                if (glass.Length > 0) mat.Diffuse = AddBitmap(glass);
                mat.Alpha = 3; // added over the scene (viewmodel.rs: flags 8 + 512)
                Console.WriteLine($"  CE glass {mat.Name}: reflection {cube}, tints {mat.EnvPerp} / {mat.EnvParallel}");
                return;
            }
        }
        if (cls is "sgla" or "spla")
        {
            var tex = new[] { "diffuse map", "background tint map", "primary noise map" }
                .Select(f => TagOf(Field(s, f))).FirstOrDefault(x => x.Length > 0);
            if (tex == null) { mat.Alpha = 3; mat.Emissive = Vector3.Zero; return; } // nothing to draw
            mat.Diffuse = AddBitmap(tex);
            mat.Alpha = 2;
            Console.WriteLine($"  CE {cls} {mat.Name}: {tex}, alpha blended");
            return;
        }

        // Chicago (schi, scex) and generic (sotr): maps, framebuffer blending, numeric counters.
        var maps = (Field(s, "Maps") as JsonArray)?.OfType<JsonObject>().ToList() ?? new();
        if (maps.Count == 0) { mat.Alpha = 3; mat.Emissive = Vector3.Zero; return; }
        var map0 = maps[0];
        var bitmap = TagOf(Field(map0, "Map"));
        int blend = EnumValue(Field(s, "Framebuffer Blend Function"));
        // 0 alpha blend, 1 multiply, 2 double multiply, 3 add, 4 subtract, 5 min, 6 max, 7 alpha-multiply add.
        switch (blend)
        {
            case 3 or 6 or 7: mat.Alpha = 3; mat.Emissive = Vector3.One; break;
            case 4 or 5: mat.Alpha = 3; mat.Emissive = Vector3.Zero; break; // darkening: not drawn
            default: mat.Alpha = 2; break;
        }
        if (bitmap.Length == 0) return;
        mat.DiffuseTiling = new Vector2(Fl(Field(map0, "Map U-Scale", "map u scale")) is var us && us != 0 ? us : 1,
                                        Fl(Field(map0, "Map V-Scale", "map v scale")) is var vs && vs != 0 ? vs : 1);

        int limit = (int)Fl(Field(s, "Numeric Counter Limit"));
        bool numeric = limit > 0 && HasFlag(s, "numeric", "Flags #3", "shader transparent generic flags", "shader transparent chicago flags");
        if (numeric)
        {
            mat.Frames = AddBitmapFrames(bitmap);
            mat.Diffuse = mat.Frames.FirstOrDefault(-1);
            mat.Kind = 5;
            mat.CeLimit = (byte)Math.Min(255, limit);
            mat.CePlace = (byte)Math.Max(0, permutation);
            mat.CeInput = (byte)ceOutputs[mat.Frames.Count == 8 ? 3 : 0];
            Console.WriteLine($"  CE numeric {mat.Name}: {bitmap} ({mat.Frames.Count} frames), limit {limit}, place {permutation}, from {(Input)mat.CeInput}");
            return;
        }

        mat.Diffuse = AddBitmap(bitmap);
        // Generic shaders with several combiner stages (the Needler's core) mix their maps down to
        // a much dimmer result than the first map alone (the core: masked grey around one half).
        var stages = (Field(s, "stages") as JsonArray)?.Count ?? 0;
        if (cls == "sotr" && stages > 1 && mat.Alpha == 3) mat.Emissive = new Vector3(0.4f);
        int uSrc = EnumValue(Field(map0, "U-Animation Source", "u animation source"));
        int vSrc = EnumValue(Field(map0, "V-Animation Source", "v animation source"));
        // Maps that slide with time (no source, function Slide): the Sniper Rifle's scrolling screen
        // (user, 2026-10-30: "its green on-gun display doesn't move"). Offset grows by scale / period
        // a second (period and scale 0 mean 1), from the phase; the texture wraps.
        (byte input, Vector2 offsetScale)? TimeSlide(int src, string fn, string fn2, string per, string per2, string ph, string ph2, string sc, string sc2, string off, string off2)
        {
            if (src != 0 || EnumValue(Field(map0, fn, fn2)) != 6) return null;
            float period = Fl(Field(map0, per, per2)) is var pv && pv > 0 ? pv : 1;
            float scale = Fl(Field(map0, sc, sc2)) is var sv && sv != 0 ? sv : 1;
            float speed = scale / period;
            return ((byte)Input.Time, new Vector2(Fl(Field(map0, off, off2)) + speed * Fl(Field(map0, ph, ph2)), speed));
        }
        var uSlide = TimeSlide(uSrc, "U-Animation Function", "u animation function", "U-Animation Period", "u animation period",
                               "U-Animation Phase", "u animation phase", "U-Animation Scale", "u animation scale", "Map U-Offset", "map u offset");
        var vSlide = TimeSlide(vSrc, "V-Animation Function", "v animation function", "V-Animation Period", "v animation period",
                               "V-Animation Phase", "v animation phase", "V-Animation Scale", "v animation scale", "Map V-Offset", "map v offset");
        if (uSlide != null || vSlide != null)
        {
            mat.Kind = 7;
            (mat.ScrollUInput, mat.ScrollU) = uSlide ?? (0, new Vector2(Fl(Field(map0, "Map U-Offset", "map u offset")), 0));
            (mat.ScrollVInput, mat.ScrollV) = vSlide ?? (0, new Vector2(Fl(Field(map0, "Map V-Offset", "map v offset")), 0));
            Console.WriteLine($"  CE sliding map {mat.Name}: {bitmap}, u {mat.ScrollU.Y}/s, v {mat.ScrollV.Y}/s");
            return;
        }
        if (uSrc > 0 || vSrc > 0)
        {
            // An axis following a function the mod doesn't supply stays put.
            (byte input, Vector2 offsetScale) Axis(int src, string offset, string offset2, string scale, string scale2)
            {
                float off = Fl(Field(map0, offset, offset2)), sc = Fl(Field(map0, scale, scale2));
                if (src == 0) return (0, new Vector2(off, sc));
                var input = OutInput(src);
                return input == Input.None ? ((byte)0, new Vector2(off, 0)) : ((byte)input, new Vector2(off, sc));
            }
            (mat.ScrollUInput, mat.ScrollU) = Axis(uSrc, "Map U-Offset", "map u offset", "U-Animation Scale", "u animation scale");
            (mat.ScrollVInput, mat.ScrollV) = Axis(vSrc, "Map V-Offset", "map v offset", "V-Animation Scale", "v animation scale");
            if (mat.ScrollUInput != 0 || mat.ScrollVInput != 0)
            {
                mat.Kind = 7;
                Console.WriteLine($"  CE animated map {mat.Name}: {bitmap}, u {(Input)mat.ScrollUInput} x {mat.ScrollU.Y}, v {(Input)mat.ScrollVInput} x {mat.ScrollV.Y}");
                return;
            }
        }
        Console.WriteLine($"  CE {cls} {mat.Name}: {bitmap}, {(mat.Alpha == 3 ? "added" : "alpha blended")}");
    }
}
