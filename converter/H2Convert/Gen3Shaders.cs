using System.IO;
using System.Numerics;
using System.Text;
using System.Text.Json.Nodes;
using Reclaimer.Blam.Common;

namespace H2Convert;

/// <summary>
/// Halo 3 / ODST / Reach render_method shaders (rmsh, rmhg, rmcs, rmd, ...), decoded from their compiled
/// data. The Master Chief Collection's maps keep no authoring parameters (the "Parameters" block is
/// empty); the "Postprocess" block holds what the game draws with:
///   * the template (rmt2), whose Float Constants / Textures blocks name each constant in order;
///   * Float Constants (4 floats each; a texture's transform is the constant at its "Texture Transform
///     Constant Index": scale u, scale v, offset u, offset v);
///   * Textures (bitmap, image index, and the range of overlays animating it: "Block Index Data" =
///     count &lt;&lt; 10 | first);
///   * Overlays (TagTool's RenderMethodAnimatedParameterBlock): Value, Color, ScaleUniform, ScaleX,
///     ScaleY, TranslationX, TranslationY, FrameIndex, Alpha, each driven by an object function
///     ("Input Name", e.g. primary_ammunition_ones) through a 32-byte+ function (header: byte 0 type,
///     1 flags, 2 output type; scalar output range at 4 / 8; colours ARGB at 4, 8, 12, 16).
/// The definition (rmdf) names the option chosen in each category ("Options" in Halo 3 / ODST,
/// "Template Identifier" in Reach).
/// </summary>
internal sealed class Gen3Shader
{
    public string Tag, Class, Definition, Template;
    public readonly Dictionary<string, string> Options = new();
    public readonly Dictionary<string, Vector4> Floats = new();
    public readonly List<Gen3Texture> Textures = new();
    public readonly List<Gen3Overlay> Overlays = new();
    public int BlendMode;

    public string Option(string category) => Options.TryGetValue(category, out var o) ? o : null;
    public Vector4? Float(string name) => Floats.TryGetValue(name, out var v) ? v : null;
    public Gen3Texture Texture(string name) => Textures.FirstOrDefault(t => t.Name == name);

    /// rmdf / rmt2 tags already read, per dumper (one per map).
    static readonly Dictionary<(TagDump, string), JsonObject> support = new();

    static JsonObject Support(ICacheFile cache, TagDump dumper, string reference)
    {
        if (string.IsNullOrEmpty(reference) || !reference.Contains(':')) return null;
        if (support.TryGetValue((dumper, reference), out var found)) return found;
        var (cls, name) = (reference[..reference.IndexOf(':')], reference[(reference.IndexOf(':') + 1)..]);
        JsonObject o = null;
        try { o = dumper.Dump(ModelExport.FindTag(cache, cls, name)); }
        catch (Exception e) { Console.WriteLine($"  shader support {reference}: {e.Message}"); }
        support[(dumper, reference)] = o;
        return o;
    }

    static JsonArray Block(JsonObject o, string k) => o != null && o.TryGetPropertyValue(k, out var n) && n is JsonArray a ? a : new JsonArray();
    static string Str(JsonNode o, string k) => o is JsonObject j && j.TryGetPropertyValue(k, out var n) && n != null ? n.ToString() : null;
    /// A JSON number as a double, however the dumper stored it (int, long, float or double).
    static double Num(JsonNode n) => double.Parse(n.ToString(), System.Globalization.CultureInfo.InvariantCulture);
    static float F(JsonNode o, string k) => o is JsonObject j && j.TryGetPropertyValue(k, out var n) && n is JsonValue ? (float)Num(n) : 0f;
    static int I(JsonNode o, string k, int d = 0) => o is JsonObject j && j.TryGetPropertyValue(k, out var n) && n is JsonValue ? (int)Num(n) : d;

    /// "Frame Index (7)" -> "Frame Index".
    static string EnumName(string s) => s == null ? null : s.Contains(" (") ? s[..s.LastIndexOf(" (")] : s;

    /// Reads a render method ("rmsh:objects\...") from the cache the dumper reads. Null when it can't.
    public static Gen3Shader Read(ICacheFile cache, TagDump dumper, string reference)
    {
        if (string.IsNullOrEmpty(reference) || !reference.Contains(':')) return null;
        var cls = reference[..reference.IndexOf(':')];
        var name = reference[(reference.IndexOf(':') + 1)..];
        JsonObject tag;
        try { tag = dumper.Dump(ModelExport.FindTag(cache, cls, name)); }
        catch (Exception e) { Console.WriteLine($"  shader {reference}: {e.Message}"); return null; }
        var s = new Gen3Shader { Tag = name, Class = cls, Definition = Str(tag, "Definition") };

        // Options, named by the definition's categories.
        var picks = Block(tag, "Options").Select(o => I(o, "Short")).ToList();
        if (picks.Count == 0) picks = Block(tag, "Template Identifier").Select(o => I(o, "Value")).ToList();
        var rmdf = Support(cache, dumper, s.Definition);
        // Field names differ per layout set: Halo 3 / Reach "Categories" / "Category Name" / "Options" /
        // "Option Name"; ODST "Methods" / "Type" / "Shader Options" / "Type".
        var cats = Block(rmdf, "Categories");
        if (cats.Count == 0) cats = Block(rmdf, "Methods");
        for (int c = 0; c < cats.Count && c < picks.Count; c++)
        {
            var opts = Block(cats[c] as JsonObject, "Options");
            if (opts.Count == 0) opts = Block(cats[c] as JsonObject, "Shader Options");
            var cat = Str(cats[c], "Category Name") ?? Str(cats[c], "Type") ?? $"category{c}";
            s.Options[cat] = picks[c] >= 0 && picks[c] < opts.Count ? Str(opts[picks[c]], "Option Name") ?? Str(opts[picks[c]], "Type") : $"#{picks[c]}";
        }

        var pp = Block(tag, "Postprocess").OfType<JsonObject>().FirstOrDefault();
        if (pp == null) return s;
        s.Template = Str(pp, "Shader Template");
        s.BlendMode = I(pp, "Blend Mode");
        var rmt2 = Support(cache, dumper, s.Template);

        // Float constants: Halo 3 "Constant" [x, y, z] + "Constant w"; Reach "Constant a".."d".
        var floatNames = Block(rmt2, "Float Constants").Select(n => Str(n, "Parameter Name")).ToList();
        var floats = Block(pp, "Float Constants").Select(c =>
        {
            if (c is JsonObject o && o["Constant"] is JsonArray xyz)
                return new Vector4((float)Num(xyz[0]), (float)Num(xyz[1]), (float)Num(xyz[2]), F(o, "Constant w"));
            return new Vector4(F(c, "Constant a"), F(c, "Constant b"), F(c, "Constant c"), F(c, "Constant d"));
        }).ToList();
        for (int i = 0; i < floats.Count; i++)
        {
            var n = i < floatNames.Count && !string.IsNullOrEmpty(floatNames[i]) ? floatNames[i] : $"float{i}";
            s.Floats.TryAdd(n, floats[i]);
        }

        // Overlays (animated parameters).
        foreach (var ov in Block(pp, "Overlays").OfType<JsonObject>())
        {
            var fn = (ov["Animation Function"] ?? ov["Function"]) as JsonObject;
            byte[] bytes = null;
            if (Str(fn, "file") is string file && dumper.Blobs != null) dumper.Blobs.TryGetValue(file, out bytes);
            s.Overlays.Add(new Gen3Overlay
            {
                Type = EnumName(Str(ov, "Type")),
                Input = Str(ov, "Input Name") ?? "",
                Range = Str(ov, "Range Name") ?? "",
                Period = F(ov, "Time Period"),
                Function = bytes,
            });
        }

        // Which parameter each overlay drives: the passes' real-constant ranges ("... Real ...", block
        // index data count << 10 | first) select routing entries whose Source Index is the overlay and
        // Type Specific the float constant (checked on needler_pink: overlay 0 -> glancing_specular_power,
        // a constant 30; overlay 1 -> self_illum_intensity, pulsing 3..1).
        var routing = Block(pp, "Routing Info").OfType<JsonObject>().ToList();
        foreach (var pass in Block(pp, "Passes").OfType<JsonObject>())
            foreach (var (k, v) in pass)
            {
                if (!k.Contains("Real") || v is not JsonValue) continue;
                int bid = (int)Num(v), count = bid >> 10, first = bid & 0x3FF;
                for (int r = first; r < first + count && r < routing.Count; r++)
                {
                    int ov = I(routing[r], "Source Index", -1), param = I(routing[r], "Type Specific", -1);
                    if (ov >= 0 && ov < s.Overlays.Count && param >= 0 && param < floatNames.Count && s.Overlays[ov].Parameter == null)
                        s.Overlays[ov].Parameter = floatNames[param];
                }
            }

        // Textures, named by the template, with their transforms and overlays.
        var texNames = Block(rmt2, "Textures").Select(n => Str(n, "Parameter Name")).ToList();
        var texs = Block(pp, "Textures").OfType<JsonObject>().ToList();
        for (int i = 0; i < texs.Count; i++)
        {
            var t = texs[i];
            var tx = new Gen3Texture
            {
                Name = i < texNames.Count ? texNames[i] : $"texture{i}",
                Bitmap = Str(t, "Bitmap Reference"),
                BitmapIndex = I(t, "Bitmap Index"),
            };
            int ti = I(t, "Texture Transform Constant Index", -1);
            if (ti >= 0 && ti < floats.Count) tx.Transform = floats[ti];
            int bid = I(t, "Block Index Data");
            int count = bid >> 10, first = bid & 0x3FF;
            for (int k = first; k < first + count && k < s.Overlays.Count; k++)
            {
                tx.Overlays.Add(s.Overlays[k]);
                s.Overlays[k].Target = tx.Name;
            }
            s.Textures.Add(tx);
        }
        return s;
    }

    /// One line per fact, for the survey report.
    public string Describe()
    {
        var sb = new StringBuilder();
        sb.AppendLine($"{Class}:{Tag}  blend {BlendMode}  template {Template?.Split('\\').LastOrDefault()}");
        var opts = Options.Where(kv => kv.Value is not ("off" or "none" or "default" or "opaque" or "no_specular_mask" or "first_person_never" or "diffuse_only"))
            .Select(kv => $"{kv.Key}={kv.Value}");
        sb.AppendLine($"    options: {string.Join(", ", opts)}");
        foreach (var t in Textures.Where(t => t.Bitmap != null && !t.Name.StartsWith("g_")))
            sb.AppendLine($"    tex {t.Name}: {t.Bitmap}[{t.BitmapIndex}] xform {V(t.Transform)}");
        foreach (var kv in Floats.Where(kv => !Textures.Any(t => t.Name == kv.Key)))
            sb.AppendLine($"    {kv.Key} = {V(kv.Value)}");
        foreach (var o in Overlays)
            sb.AppendLine($"    overlay {o.Type} on {o.Parameter ?? o.Target ?? "?"} <- {o.Input}{(o.Range != "" ? " range " + o.Range : "")} period {o.Period} fn {o.Describe()}");
        return sb.ToString();
    }

    static string V(Vector4 v) => $"({v.X:0.###}, {v.Y:0.###}, {v.Z:0.###}, {v.W:0.###})";
}

internal sealed class Gen3Texture
{
    public string Name, Bitmap;
    public int BitmapIndex;
    public Vector4 Transform = new(1, 1, 0, 0);
    public readonly List<Gen3Overlay> Overlays = new();
}

internal sealed class Gen3Overlay
{
    public string Type, Input, Range, Target;
    /// The float constant (parameter) the overlay drives, from the routing table: e.g.
    /// self_illum_intensity, meter_value, self_illum_map (a texture's transform / frame).
    public string Parameter;
    public float Period;
    public byte[] Function;

    public int FnType => Function is { Length: > 0 } ? Function[0] : -1;
    public int FnFlags => Function is { Length: > 1 } ? Function[1] : 0;
    public int FnOutput => Function is { Length: > 2 } ? Function[2] : 0;
    float At(int o) => Function != null && Function.Length >= o + 4 ? BitConverter.ToSingle(Function, o) : 0f;
    /// Scalar output range (header bytes 4 and 8).
    public float Min => At(4);
    public float Max => At(8);
    /// Colour outputs: ARGB bytes at 4, 8, 12, 16 (TagTool's Color2, Color3, Color4, Color1).
    public Vector4 Color(int i)
    {
        int o = i switch { 1 => 16, 2 => 4, 3 => 8, _ => 12 };
        if (Function == null || Function.Length < o + 4) return Vector4.Zero;
        // Stored as B, G, R, A bytes (little-endian ARGB).
        return new Vector4(Function[o + 2] / 255f, Function[o + 1] / 255f, Function[o] / 255f, Function[o + 3] / 255f);
    }

    public string Describe()
    {
        if (Function == null) return "none";
        var head = $"type {FnType} flags 0x{FnFlags:X2} out {FnOutput}";
        if (FnOutput == 0) head += $" range {Min:0.###}..{Max:0.###}";
        else head += $" colours {Color(1)} {Color(2)}";
        if (Function.Length > 32) head += $" +{Function.Length - 32} bytes";
        return head + " [" + Convert.ToHexString(Function.AsSpan(0, Math.Min(Function.Length, 48))) + "]";
    }
}
