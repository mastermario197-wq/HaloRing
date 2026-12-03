using System.IO;
using System.Numerics;
using System.Text.Json.Nodes;

namespace H2Convert;

/// <summary>
/// Halo 2 effects rebuilt as particle emitters for the mod's renderer: grenade and projectile
/// explosions, the armed plasma grenade's glow, the frag's smoke trail. Each effect becomes an
/// "fx:KEY" viewmodel with no geometry whose flashes are its particle systems, each carrying an
/// emitter (pack version 4).
///
/// An emitter's properties are Halo 2 functions of an input (particle age, a per-particle or
/// per-emitter random number, the emitter's age). They are baked as two 8-sample curves over the
/// input; a ranged function blends between them by its range variable, else both are the same.
/// Values stay in Halo units (world units, seconds, degrees). Counts are particles per 1/30 s tick
/// over the event's duration (a one-tick explosion event emits that many at once).
/// </summary>
internal static partial class Viewmodel
{
    /// Effects to bake: (pack key, effect tag).
    static readonly (string key, string tag)[] EffectTags =
    {
        ("fx:frag_explosion", @"effects\impact\explosion_small\frag_grenade\airborne_detonation"),
        ("fx:frag_trail", @"effects\objects\weapons\grenade\frag_grenade\smoke_trail"),
        ("fx:plasma_explosion", @"effects\impact\explosion_small\plasma_grenade\detonation"),
        ("fx:plasma_armed", @"effects\objects\weapons\grenade\plasma_grenade\plasma_grenade_armed"),
        ("fx:plasma_start", @"effects\objects\weapons\grenade\plasma_grenade\detonation_start"),
        // Tartarus's Gravity Hammer slam (distortion ripple, energy blast ring, electric arcs): the
        // Halo 3 / Reach hammers' swing, whose own impact is the same energy ring (user, 2026-11-07:
        // "supposed to be a whoosh sound with a little energy blast", not the Brute Shot explosion).
        ("fx:hammer_impact", @"effects\objects\characters\brute\tartarus_hammer_impact"),
    };

    sealed class Prop
    {
        public byte Input, Range;
        public float[] A = new float[8], B = new float[8];
    }

    sealed class Emitter
    {
        /// 0 additive, 1 alpha blend.
        public byte Blend;
        /// Halo 2 emission shape (0 sprayer, 1 disc, 2 globe, ...).
        public byte Shape;
        /// 1 if the effect location points up (the emission direction), 0 forward.
        public byte Up;
        /// 1 spins, 2 random U mirror, 4 random V mirror, 8 local (moves with its object).
        public byte Flags;
        public float Delay, Duration;
        /// Particle physics: gravity scale (NaN = no physics) and air friction (per second).
        public float Density = float.NaN, Friction;
        /// rate, life, velocity, angular velocity, size, alpha, emission radius, emission angle.
        public Prop[] Props = new Prop[8];
        /// Colour: the emitter's tint times the particle tag's colour.
        public byte TintInput, TintRange;
        public Vector3[] TintA = new Vector3[8], TintB = new Vector3[8];
    }

    static readonly string[] PropFunctions =
        { "Function", "Function #2", "Function #3", "Function #4", "Function #5", "Function #7", "Function #8", "Function #9" };
    static readonly int[] PropVariables = { 1, 2, 3, 4, 5, 7, 8, 9 };

    static byte VariableCode(JsonNode n) => (byte)Math.Clamp(EnumValue(n), 0, 255);

    /// One curve of a Halo 2 function at x (0..1), as the 0..1 position between its min and max:
    /// `second` picks a ranged function's second curve.
    static float FunctionCurve(byte[] f, float x, bool second)
    {
        x = Math.Clamp(x, 0, 1);
        if (f == null || f.Length < 20) return x;
        float R(int o) => o + 4 <= f.Length ? BitConverter.ToSingle(f, o) : 0;
        switch (f[0])
        {
            case 0: return x;
            case 1: return R(second ? 24 : 20);
            case 2: return EvalFunctionT(f, x);
            case 4:
            {
                // Linear: per curve two points then slope and intercept.
                int o = second ? 44 : 20;
                if (f.Length < o + 16) return x;
                float x0 = R(o), y0 = R(o + 4), x1 = R(o + 8), y1 = R(o + 12);
                if (x <= x0) return y0;
                if (x >= x1) return y1;
                return x1 - x0 > 1e-6f ? y0 + (y1 - y0) * (x - x0) / (x1 - x0) : y1;
            }
            case 5:
            {
                int o = second ? 100 : 20;
                return f.Length >= o + 32 ? LinearKey(f, o, x) : x;
            }
            case 7:
            case 10:
            {
                int o = second ? 100 : 52;
                return f.Length >= o + 16 ? Cubic(f, o, x) : x;
            }
            default: return x;
        }
    }

    /// A non-colour function's curve position (transition and the simple types) through EvalFunction.
    static float EvalFunctionT(byte[] f, float x)
    {
        float min = BitConverter.ToSingle(f, 4), max = BitConverter.ToSingle(f, 8);
        var v = EvalFunction(f, x).X;
        return Math.Abs(max - min) > 1e-9f ? (v - min) / (max - min) : 1;
    }

    /// A colour function's two colours: ARGB at byte 4 and byte 16 (byte 8 for a ranged function).
    static (Vector3 lo, Vector3 hi) FunctionColours(byte[] f)
    {
        Vector3 C(int o) { uint v = BitConverter.ToUInt32(f, o); return new Vector3(((v >> 16) & 255) / 255f, ((v >> 8) & 255) / 255f, (v & 255) / 255f); }
        if (f == null || f.Length < 20 || (f[1] & 0x30) == 0) return (Vector3.One, Vector3.One);
        return (f[1] & 1) != 0 ? (C(4), C(8)) : (C(4), C(16));
    }

    /// The emitter's tint (Function #6) as colour curves, times the particle tag's own colour.
    static void BakeTint(Emitter e, JsonObject em, JsonObject prt, Func<JsonNode, byte[]> blob)
    {
        var f = blob(em["Function #6"]);
        e.TintInput = VariableCode(em["Input Variable #6"]);
        e.TintRange = VariableCode(em["Range Variable #6"]);
        var pf = blob(prt["Function"]);
        var (plo, phi) = FunctionColours(pf);
        var particle = Vector3.Lerp(plo, phi, Math.Clamp(FunctionCurve(pf, 0.5f, false), 0, 1));
        var (lo, hi) = FunctionColours(f);
        bool ranged = f != null && f.Length >= 2 && (f[1] & 1) != 0;
        for (int k = 0; k < 8; k++)
        {
            float x = k / 7f;
            e.TintA[k] = Vector3.Lerp(lo, hi, Math.Clamp(FunctionCurve(f, x, false), 0, 1)) * particle;
            e.TintB[k] = ranged ? Vector3.Lerp(lo, hi, Math.Clamp(FunctionCurve(f, x, true), 0, 1)) * particle : e.TintA[k];
        }
    }

    static Prop BakeProp(JsonObject em, int i, Func<JsonNode, byte[]> blob)
    {
        string suffix = PropVariables[i] == 1 ? "" : $" #{PropVariables[i]}";
        var f = blob(em[PropFunctions[i]]);
        var p = new Prop { Input = VariableCode(em["Input Variable" + suffix]), Range = VariableCode(em["Range Variable" + suffix]) };
        float min = 0, max = 0;
        if (f != null && f.Length >= 12 && (f[1] & 0x30) == 0) { min = BitConverter.ToSingle(f, 4); max = BitConverter.ToSingle(f, 8); }
        bool ranged = f != null && f.Length >= 2 && (f[1] & 1) != 0;
        for (int k = 0; k < 8; k++)
        {
            float x = k / 7f;
            p.A[k] = min + (max - min) * FunctionCurve(f, x, false);
            p.B[k] = ranged ? min + (max - min) * FunctionCurve(f, x, true) : p.A[k];
        }
        return p;
    }

    /// A particle physics tag's gravity scale and air friction (its Physics movement).
    static (float density, float friction) ReadPhysics(string pmovTag, Func<JsonNode, byte[]> blob)
    {
        if (string.IsNullOrEmpty(pmovTag)) return (float.NaN, 0);
        try
        {
            var pm = dumper.Dump(ModelExport.FindTag(cache, "pmov", pmovTag));
            foreach (var mv in (pm["Movements"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
            {
                if (EnumValue(mv["Type"]) != 0) continue;
                float density = 1, friction = 0;
                foreach (var prm in (mv["Parameters"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                {
                    var f = blob(prm["Function"]);
                    if (f == null || f.Length < 12) continue;
                    float min = BitConverter.ToSingle(f, 4), max = BitConverter.ToSingle(f, 8);
                    float v = min + (max - min) * FunctionCurve(f, 0.5f, false);
                    switch (prm["Parameter ID"]?.GetValue<int>() ?? -1)
                    {
                        case 0: density = v; break;
                        case 1: friction = v; break;
                    }
                }
                return (density, friction);
            }
        }
        catch (Exception e) { Console.WriteLine($"  physics {pmovTag}: {e.Message}"); }
        return (float.NaN, 0);
    }

    /// Texture and sprites of a particle tag (its bitmap's sequences) onto a flash.
    static bool ParticleTexture(Flash f, JsonObject prt)
    {
        string Ref(JsonNode n) { var s = n?.GetValue<string>() ?? ""; return s.Contains(':') ? s[(s.IndexOf(':') + 1)..] : s; }
        var bitmapTag = Ref((prt["Shader Parameters"] as JsonArray)?.OfType<JsonObject>().Select(p => p["Bitmap"]).FirstOrDefault(b => !string.IsNullOrEmpty(b?.GetValue<string>())));
        if (bitmapTag.Length == 0) return false;
        var bitmap = ModelExport.FindTag(cache, "bitm", bitmapTag).ReadMetadata<Reclaimer.Blam.Halo2.BitmapTag>();
        f.Texture = AddBitmap(bitmapTag);
        if (f.Texture < 0) return false;
        f.TexW = textures[f.Texture].W;
        f.TexH = textures[f.Texture].H;
        int first = prt["First Sequence Index"]?.GetValue<int>() ?? 0, count = prt["Sequence Count"]?.GetValue<int>() ?? 0;
        for (int si = first; si < first + Math.Max(count, 1) && si < bitmap.Sequences.Count; si++)
            foreach (var sp in bitmap.Sequences[si].Sprites.Where(s => s.SubmapIndex == 0))
                f.Sprites.Add((new Vector4(sp.Left, sp.Right, sp.Top, sp.Bottom), new Vector2(sp.RegPoint.X, sp.RegPoint.Y)));
        if (f.Sprites.Count == 0) f.Sprites.Add((new Vector4(0, 1, 0, 1), new Vector2(0.5f, 0.5f)));
        return true;
    }

    static void AddEffect(List<Vm> vms, string key, string effectTag)
    {
        string Ref(JsonNode n) { var s = n?.GetValue<string>() ?? ""; return s.Contains(':') ? s[(s.IndexOf(':') + 1)..] : s; }
        byte[] Blob(JsonNode n) { var file = (n as JsonObject)?["file"]?.GetValue<string>(); return file != null && dumper.Blobs.TryGetValue(file, out var b) ? b : null; }
        try
        {
            var effe = dumper.Dump(ModelExport.FindTag(cache, "effe", effectTag));
            var vm = new Vm { Key = key, ModelTag = effectTag, JmadTag = "" };
            vm.Nodes.Add(new Node { Name = "root", Parent = -1, Bound = true });
            var locations = (effe["Locations"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().Select(l => l["Marker Name"]?.GetValue<string>() ?? "").ToList();
            foreach (var ev in (effe["Events"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
            {
                float delay = (ev["Delay Bounds"] as JsonArray)?.FirstOrDefault() is JsonNode d0 ? (float)d0.GetValue<double>() : 0;
                float duration = (ev["Duration Bounds"] as JsonArray)?.FirstOrDefault() is JsonNode u0 ? (float)u0.GetValue<double>() : 0;
                foreach (var ps in (ev["Particle Systems"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                {
                    if ((ps["Camera Mode"]?.GetValue<string>() ?? "").Contains("First Person Only")) continue;
                    var prtTag = Ref(ps["Particle"]);
                    JsonObject prt;
                    try { prt = dumper.Dump(ModelExport.FindTag(cache, "prt3", prtTag)); }
                    catch (Exception e) { Console.WriteLine($"  {key}: particle {prtTag}: {e.Message}"); continue; }
                    var template = Ref(prt["Shader Template"]);
                    // Screen distortion (heat haze, shock ripples) bends what's behind it; the mod can't,
                    // and drawn as colour its normal map was a big purple square (Tartarus's hammer
                    // ripple, 2026-11-07).
                    if (template.Contains("distortion"))
                    {
                        Console.WriteLine($"  {key}: {Path.GetFileName(prtTag.Replace('\\', '/'))}: distortion, left out");
                        continue;
                    }
                    int loc = ps["Location Index"]?.GetValue<int>() ?? 0;
                    var locName = loc >= 0 && loc < locations.Count ? locations[loc] : "";
                    var flags = (prt["Flags"] as JsonArray ?? new JsonArray()).Select(x => x?.GetValue<string>() ?? "").ToList();
                    bool local = (ps["Coordinate System"]?.GetValue<string>() ?? "").StartsWith("Local");
                    foreach (var em in (ps["Emitters"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                    {
                        var f = new Flash { Marker = locName, Billboard = (byte)Math.Min(EnumValue(prt["Particle Billboard Style"]), 255) };
                        if (!ParticleTexture(f, prt)) continue;
                        var e = new Emitter
                        {
                            Blend = (byte)(template.Contains("alpha_blend") || template.Contains("multiply") || template.Contains("_alpha") ? 1 : 0),
                            Shape = (byte)Math.Clamp(EnumValue(em["Emission Shape"]), 0, 255),
                            Up = (byte)(locName is "up" or "normal" or "gravity" or "root" or "smoke" ? 1 : 0),
                            Flags = (byte)((flags.Contains("Spins") ? 1 : 0) | (flags.Contains("Random U Mirror") ? 2 : 0) | (flags.Contains("Random V Mirror") ? 4 : 0) | (local ? 8 : 0)),
                            Delay = delay,
                            Duration = duration,
                        };
                        (e.Density, e.Friction) = ReadPhysics(Ref(em["Particle Physics"]), Blob);
                        for (int i = 0; i < 8; i++) e.Props[i] = BakeProp(em, i, Blob);
                        BakeTint(e, em, prt, Blob);
                        f.Emit = e;
                        f.Life = e.Props[1].A.Max();
                        f.Size = e.Props[4].A.Max();
                        vm.Flashes.Add(f);
                        string name = prtTag[(prtTag.LastIndexOf((char)92) + 1)..];
                        Console.WriteLine($"  {key}: {name} ({(e.Blend == 0 ? "additive" : "blend")}, {template[(template.LastIndexOf((char)92) + 1)..]}): " +
                                          $"{e.Props[0].A[0]:F1}/tick for {duration:F2} s after {delay:F2} s, life {e.Props[1].A.Min():F2}..{e.Props[1].A.Max():F2} s, " +
                                          $"size {e.Props[4].A.Min():F2}..{e.Props[4].A.Max():F2} wu, speed {e.Props[2].A.Min():F2}..{e.Props[2].A.Max():F2} wu/s, " +
                                          $"shape {e.Shape}, tint {Hex(e.TintA[0])}..{Hex(e.TintA[7])}, {f.Sprites.Count} sprites{(float.IsNaN(e.Density) ? "" : $", gravity {e.Density:F2} friction {e.Friction:F2}")}{(local ? ", local" : "")}");
                    }
                }
            }
            if (vm.Flashes.Count == 0) { Console.WriteLine($"effect {key}: no particle systems"); return; }
            vms.Add(vm);
            Console.WriteLine($"effect {key}: {vm.Flashes.Count} particle systems from {effectTag}");
        }
        catch (Exception e) { Console.WriteLine($"effect {key}: FAILED {e.GetType().Name}: {e.Message}"); }
    }

    /// Projectile weapons' explosions ("fx:det:KEY"): the detonation effect of each explosive
    /// projectile's primary barrel.
    static void AddProjectileEffects(List<Vm> vms)
    {
        string Ref(JsonNode n) { var s = n?.GetValue<string>() ?? ""; return s.Contains(':') ? s[(s.IndexOf(':') + 1)..] : s; }
        foreach (var spec in Runtime.Weapons)
        {
            try
            {
                var weap = dumper.Dump(ModelExport.FindTag(cache, "weap", spec.Tag));
                var barrels = (weap["Barrels"] as JsonArray)?.OfType<JsonObject>().Take(2).ToList() ?? new List<JsonObject>();
                for (int bi = 0; bi < barrels.Count; bi++)
                {
                    var projTag = Ref(barrels[bi]["Projectile"]);
                    if (projTag.Length == 0) continue;
                    var proj = dumper.Dump(ModelExport.FindTag(cache, "proj", projTag));
                    if (Ref(proj["Detonation Damage"]).Length == 0) continue;
                    var effect = new[] { "Airborne Detonation Effect", "Ground Detonation Effect", "Impact Effect" }
                        .Select(k => proj[k]?.GetValue<string>() ?? "").FirstOrDefault(s => s.StartsWith("effe:"));
                    if (effect != null) AddEffect(vms, "fx:det:" + spec.Key + (bi == 0 ? "" : "_alt"), effect[5..]);
                }
            }
            catch (Exception e) { Console.WriteLine($"effect fx:det:{spec.Key}: {e.Message}"); }
        }
    }

    static string Hex(Vector3 c) => $"#{(int)(Math.Clamp(c.X, 0, 1) * 255):X2}{(int)(Math.Clamp(c.Y, 0, 1) * 255):X2}{(int)(Math.Clamp(c.Z, 0, 1) * 255):X2}";

    static void WriteEmitter(BinaryWriter w, Emitter e)
    {
        w.Write(e.Blend); w.Write(e.Shape); w.Write(e.Up); w.Write(e.Flags);
        w.Write(e.Delay); w.Write(e.Duration); w.Write(e.Density); w.Write(e.Friction);
        foreach (var p in e.Props)
        {
            w.Write(p.Input); w.Write(p.Range);
            foreach (var v in p.A) w.Write(v);
            foreach (var v in p.B) w.Write(v);
        }
        w.Write(e.TintInput); w.Write(e.TintRange);
        foreach (var c in e.TintA) { w.Write(c.X); w.Write(c.Y); w.Write(c.Z); }
        foreach (var c in e.TintB) { w.Write(c.X); w.Write(c.Y); w.Write(c.Z); }
    }
}
