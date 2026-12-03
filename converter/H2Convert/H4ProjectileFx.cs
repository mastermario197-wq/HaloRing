using System.Numerics;
using System.Text.Json.Nodes;

namespace H2Convert;

/// <summary>
/// Halo 4's projectiles in flight (user, 2026-11-11: "halo 4s bullets are orange balls"): the mod
/// drew the Forerunner shots (Suppressor, Light Rifle, Scattershot, Boltshot, Binary Rifle) as flat
/// 2D dots, having no visuals of their own for them. Each projectile's attached effect ("effe")
/// holds Halo 4 tracer systems ('trac', the streaks) and light volumes ('ltvl', the glowing bolts);
/// both become the projectile's "pfx:h3_&lt;projectile&gt;" entry, drawn by the mod's contrail and
/// light volume renderer like Halo 2's.
///
/// Tracer system properties (the plugin leaves them unnamed; read off the guns' values): #1 lifetime
/// (s: Light Rifle core 0.08, Binary Rifle 0.25, glows up to 0.8), #5 width (wu, over the tracer's
/// age), #12 colour (ARGB), #13 fade (1 -> 0 over its life), #17 brightness (cores 40, glows 5-6).
/// The texture is seen through the palette gradient ("tracer_palettized"), as Halo 3's beams.
///
/// Light volume properties, in Reach's order: length, offset (wu along the flight axis; the volume
/// runs from offset to offset + length, its far end ahead), profile density (profiles per wu),
/// profile length (wu), profile thickness, colour, alpha, intensity, each over the position 0..1
/// along the volume. The material ("light_volume_smooth") draws a soft dot, no bitmap.
///
/// Halo 4's curves (function type 8) are pieces of polynomials after a 36-byte header: per piece its
/// start, end and coefficients from the highest power (cubic: 6 floats, linear: 4), in x itself.
/// </summary>
internal static partial class Viewmodel
{
    static string NodeText(JsonNode n) => n is JsonValue v && v.TryGetValue<string>(out var t) ? t : n?.ToString() ?? "";

    /// A palettized tracer texture: each pixel the palette gradient's colour at its grey level, its
    /// alpha the brighter of its own and its grey level (Halo 4's "tracer_palettized" shader).
    static int PaletteTexture(string baseTex, string palette)
    {
        try
        {
            var (w, h, rgba) = DecodeDds(BitmapFrames(baseTex).dds(0));
            var (gw, gh, grad) = DecodeDds(BitmapFrames(palette).dds(0));
            int gy = gh / 2;
            var outp = new byte[rgba.Length];
            for (int i = 0; i + 3 < rgba.Length; i += 4)
            {
                int v = Math.Max(rgba[i], Math.Max(rgba[i + 1], rgba[i + 2]));
                int gx = Math.Clamp(v * (gw - 1) / 255, 0, gw - 1);
                int o = (gy * gw + gx) * 4;
                outp[i] = grad[o];
                outp[i + 1] = grad[o + 1];
                outp[i + 2] = grad[o + 2];
                // The grey level is the shot's brightness too (the palette starts black): the Light
                // Rifle's beam keeps its shape in a faint alpha (0.4), its light in the grey.
                outp[i + 3] = (byte)Math.Max(rgba[i + 3], v);
            }
            return AddRgba(baseTex + "#" + palette, w, h, outp);
        }
        catch (Exception e) { Console.WriteLine($"    palette {palette}: {e.Message}"); return -1; }
    }

    /// How much wider an HDR brightness draws without bloom: 1 at 1, 2.2 at 5, 3.7 at 40.
    static float Bloom(float brightness) => 1 + 0.5f * MathF.Log2(Math.Max(1, brightness));

    /// A Halo 4 curve (type 8) at x, 0..1 (other types: Gen3's evaluator).
    static float H4Curve(byte[] f, float x)
    {
        x = Math.Clamp(x, 0, 1);
        if (f == null || f.Length < 36) return x;
        if (f[0] != 8) return EvalGen3Scalar01(f, x);
        int body = f.Length - 36;
        int stride = body % 24 == 0 ? 24 : body % 16 == 0 ? 16 : 0;
        if (stride == 0) return x;
        int n = body / stride;
        for (int i = 0; i < n; i++)
        {
            int o = 36 + i * stride;
            float end = BitConverter.ToSingle(f, o + 4);
            if (x <= end || i == n - 1)
            {
                int k = (stride - 8) / 4;
                float v = 0;
                for (int c = 0; c < k; c++) v = v * x + BitConverter.ToSingle(f, o + 8 + c * 4);
                return v;
            }
        }
        return x;
    }

    /// A scalar gen-3 function's curve position 0..1 (identity, constant, transition, exponent).
    static float EvalGen3Scalar01(byte[] f, float x)
    {
        if (f == null || f.Length < 12) return x;
        float min = BitConverter.ToSingle(f, 4), max = BitConverter.ToSingle(f, 8);
        var v = EvalGen3(f, x).X;
        return Math.Abs(max - min) > 1e-9f ? (v - min) / (max - min) : 0;
    }

    /// A Halo 4 scalar property at x: min + (max - min) * curve (a constant: its value).
    static float H4Value(byte[] f, float x)
    {
        if (f == null || f.Length < 12) return 0;
        float min = BitConverter.ToSingle(f, 4), max = BitConverter.ToSingle(f, 8);
        if (float.IsNaN(min)) return 0;
        if (f[0] == 1 || float.IsNaN(max)) return min;
        return min + (max - min) * H4Curve(f, x);
    }

    /// A Halo 4 colour property at x (one to four colours, run through the curve).
    static Vector3 H4Colour(byte[] f, float x)
    {
        if (f == null || f.Length < 20 || f[2] == 0) return Vector3.One;
        Vector3 C(int o) { uint v = BitConverter.ToUInt32(f, o); return new Vector3(((v >> 16) & 255) / 255f, ((v >> 8) & 255) / 255f, (v & 255) / 255f); }
        var stops = f[2] switch
        {
            1 => new[] { C(4) },
            2 => new[] { C(4), C(16) },
            3 => new[] { C(4), C(8), C(16) },
            _ => new[] { C(4), C(8), C(12), C(16) },
        };
        if (stops.Length == 1) return stops[0];
        float t = Math.Clamp(f[0] == 8 ? H4Curve(f, x) : f[0] == 1 ? 0 : x, 0, 1);
        float s = t * (stops.Length - 1);
        int k = Math.Min(stops.Length - 2, (int)s);
        return Vector3.Lerp(stops[k], stops[k + 1], s - k);
    }

    /// Halo 4's light volume dot ("light_volume_smooth": no bitmap, a soft round falloff).
    static int H4SmoothDot(float falloff)
    {
        const int N = 64;
        var rgba = new byte[N * N * 4];
        for (int y = 0; y < N; y++)
            for (int x = 0; x < N; x++)
            {
                float dx = (x + 0.5f) / N * 2 - 1, dy = (y + 0.5f) / N * 2 - 1;
                float r = MathF.Min(1, MathF.Sqrt(dx * dx + dy * dy));
                byte v = (byte)Math.Round(255 * MathF.Pow(1 - r, Math.Max(0.5f, falloff)));
                int o = (y * N + x) * 4;
                rgba[o] = rgba[o + 1] = rgba[o + 2] = rgba[o + 3] = v;
            }
        return AddRgba($"h4_light_volume_smooth_{falloff:F1}", N, N, rgba);
    }

    static void AddH4ProjectileVisuals(List<Vm> vms, (string key, string tag, string name)[] weapons, string only)
    {
        byte[] Blob(JsonNode n) { var f = (n as JsonObject)?["file"]?.GetValue<string>(); return f != null && dumper.Blobs.TryGetValue(f, out var b) ? b : null; }
        var have = new HashSet<string>(vms.Select(v => v.Key), StringComparer.OrdinalIgnoreCase);
        foreach (var (key, tag, _) in weapons)
        {
            JsonObject weap;
            try { weap = dumper.Dump(ModelExport.FindTag(cache, "weap", tag)); }
            catch { continue; }
            foreach (var barrel in (weap["Barrels"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().Take(2))
            {
                var projTag = TagRef(barrel["Projectile"]);
                if (projTag.Length == 0) continue;
                var pkey = "pfx:h3_" + projTag[(projTag.LastIndexOf((char)92) + 1)..];
                if (have.Contains(pkey) || (only != null && !only.Split(',').Contains(pkey) && !only.Split(',').Contains(key))) continue;
                try
                {
                    var proj = dumper.Dump(ModelExport.FindTag(cache, "proj", projTag));
                    // The parts of the effects attached to the projectile (and light volumes attached directly).
                    var parts = new List<string>();
                    // Effects inside the effect's particles too (the Incineration Cannon's fireball: its
                    // core particle carries the shot's own trail and head glow; user, 2026-11-13:
                    // "inceneration canons does not shoot correct bullet").
                    var seenFx = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                    void Effect(string tag, int depth)
                    {
                        if (depth > 2 || !seenFx.Add(tag)) return;
                        var effect = dumper.Dump(ModelExport.FindTag(cache, "effe", tag));
                        foreach (JsonObject ev in (effect["Events"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                        {
                            foreach (JsonObject p in (ev["Parts"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                            {
                                if (TagClass(p["Type"]) is "ltvl" or "trac") parts.Add(TagClass(p["Type"]) + ":" + TagRef(p["Type"]));
                                else if (TagClass(p["Type"]) == "effe") Effect(TagRef(p["Type"]), depth + 1);
                            }
                            foreach (JsonObject ps in (ev["Particle Systems"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                            {
                                if (TagClass(ps["Particle"]) != "prt3") continue;
                                try
                                {
                                    var prt = dumper.Dump(ModelExport.FindTag(cache, "prt3", TagRef(ps["Particle"])));
                                    // Anywhere in the particle (the fireball's sits in an unnamed block).
                                    void Find(JsonNode n)
                                    {
                                        switch (n)
                                        {
                                            case JsonObject o: foreach (var kv in o) Find(kv.Value); break;
                                            case JsonArray a: foreach (var x in a) Find(x); break;
                                            case JsonValue v when v.TryGetValue<string>(out var r) && r.StartsWith("effe:"): Effect(r[5..], depth + 1); break;
                                        }
                                    }
                                    Find(prt);
                                }
                                catch (Exception e) { Console.WriteLine($"    particle {TagRef(ps["Particle"])}: {e.Message}"); }
                            }
                        }
                    }
                    foreach (JsonObject att in (proj["Attachments"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                    {
                        var cls = TagClass(att["Type"]);
                        if (cls == "ltvl" || cls == "trac") parts.Add(cls + ":" + TagRef(att["Type"]));
                        if (cls == "effe") Effect(TagRef(att["Type"]), 0);
                    }
                    var vm = new Vm { Key = pkey, ModelTag = projTag, JmadTag = "" };
                    vm.Nodes.Add(new Node { Name = "root", Parent = -1, Bound = true });
                    Console.WriteLine($"projectile visuals {pkey} ({key}):");
                    foreach (var part in parts.Distinct())
                    {
                        var cls = part[..4];
                        var ptag = part[5..];
                        try
                        {
                            if (cls == "trac") vm.Flashes.AddRange(BakeH4Tracer(ptag, Blob));
                            else vm.Flashes.AddRange(BakeH4LightVolume(ptag, Blob));
                        }
                        catch (Exception e) { Console.WriteLine($"    {part}: FAILED {e.GetType().Name}: {e.Message}"); }
                    }
                    // Nothing on the projectile: the tracers of the barrel's firing effect (the Spartan
                    // Laser's red beam and its aiming line: firing / firing_tracer, "firing_1p"; user,
                    // 2026-11-13: "spartan laser doesnt have the correct beam (like halo 3 and reachs)").
                    // First-person ones when there are both.
                    if (vm.Flashes.Count == 0)
                    {
                        var fireTracers = new List<string>();
                        foreach (JsonObject fe in (barrel["Firing Effects"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                        {
                            if (TagClass(fe["Firing Effect"]) != "effe") continue;
                            try
                            {
                                var fx = dumper.Dump(ModelExport.FindTag(cache, "effe", TagRef(fe["Firing Effect"])));
                                foreach (JsonObject ev in (fx["Events"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                                    foreach (JsonObject p in (ev["Parts"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                                        if (TagClass(p["Type"]) == "trac") fireTracers.Add(TagRef(p["Type"]));
                            }
                            catch (Exception e) { Console.WriteLine($"    firing effect: {e.Message}"); }
                        }
                        var firstPerson = fireTracers.Where(t => t.EndsWith("_1p")).ToList();
                        foreach (var t in (firstPerson.Count > 0 ? firstPerson : fireTracers).Distinct())
                        {
                            try
                            {
                                // A beam stays a while (Halo 4's own lifetime, 0.1 s, was a blink next to
                                // the Halo 3 and Reach lasers the user compared it with).
                                const float BeamLife = 0.35f;
                                foreach (var f in BakeH4Tracer(t, Blob))
                                {
                                    if (f.Life > 0 && f.Life < BeamLife && f.Trail != null)
                                    {
                                        float k = BeamLife / f.Life;
                                        f.Life = BeamLife;
                                        foreach (var st in f.Trail.States) { st.Duration *= k; st.Transition *= k; }
                                    }
                                    vm.Flashes.Add(f);
                                }
                                Console.WriteLine($"    (from the firing effect: {t[(t.LastIndexOf((char)92) + 1)..]}, held at least 0.35 s)");
                            }
                            catch (Exception e) { Console.WriteLine($"    trac:{t}: FAILED {e.GetType().Name}: {e.Message}"); }
                        }
                    }
                    // The Incineration Cannon's shot is only particles (a ball of fire, "projectile_main_core"):
                    // a fireball glow in its place, the Forerunner orange of its muzzle effects.
                    if (vm.Flashes.Count == 0 && projTag.Contains("incineration"))
                    {
                        var f = new Flash { Marker = "" };
                        f.Texture = H4SmoothDot(1.5f);
                        f.TexW = textures[f.Texture].W;
                        f.TexH = textures[f.Texture].H;
                        f.Sprites.Add((new Vector4(0, 1, 0, 1), new Vector2(0.5f, 0.5f)));
                        var vol = new LightVolume { Falloff = 100, Cutoff = 160, ParallelScale = 1, ParallelThreshold = 0, ParallelExponent = 1 };
                        for (int i = 0; i < 8; i++)
                        {
                            float x = i / 7f;
                            vol.Sprites.Add((1 - x, -0.7f + 0.8f * x, 0.08f + 0.17f * x, Vector3.Lerp(new Vector3(0.9f, 0.18f, 0.02f), new Vector3(1.6f, 0.75f, 0.2f), x), 1.4f, 1));
                        }
                        f.Volume = vol;
                        f.Size = 0.5f;
                        vm.Flashes.Add(f);
                        Console.WriteLine("    particles only: a fireball glow (8 dots, -0.70..0.10 wu, radius up to 0.25 wu)");
                    }
                    if (vm.Flashes.Count == 0) { Console.WriteLine("    nothing drawn in flight (particles only)"); continue; }
                    vms.Add(vm);
                    have.Add(pkey);
                }
                catch (Exception e) { Console.WriteLine($"projectile visuals {pkey} ({key}): FAILED {e.GetType().Name}: {e.Message}"); }
            }
        }
    }

    /// A Halo 4 tracer: each tracer system a contrail (a ribbon along the projectile's path), its
    /// texture through the palette, as wide as its width curve, fading over its lifetime.
    static IEnumerable<Flash> BakeH4Tracer(string tag, Func<JsonNode, byte[]> blob)
    {
        var t = dumper.Dump(ModelExport.FindTag(cache, "trac", tag));
        string name = tag[(tag.LastIndexOf((char)92) + 1)..];
        var systems = (t["Tracer System"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().ToList();
        // The colour of a core drawn through a coloured gradient (the Carbine's green): the shot's
        // other glowing layers take it (its "blue_plasma_outer", #000A5C in the tag, made the bolts
        // blue; user, 2026-11-13: "halo 4 carbine shoots blue bolts instead of green").
        Vector3? coreColour = null;
        foreach (var s0 in systems)
        {
            var post0 = (s0["Postprocess Definition"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault();
            var pal0 = (post0?["Textures"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().Select(x => TagRef(x["Bitmap Reference"]))
                .Skip(1).FirstOrDefault(x => x.Contains("grad") || x.Contains("palette"));
            if (pal0 != null && GradientColor(pal0) is Vector3 g0 && Math.Max(g0.X, Math.Max(g0.Y, g0.Z)) - Math.Min(g0.X, Math.Min(g0.Y, g0.Z)) > 0.15f) { coreColour = g0; break; }
        }
        foreach (JsonObject s in systems)
        {
            byte[] P(int n) => blob(s[n == 1 ? "Unknown" : $"Unknown #{n}"]);
            var post = (s["Postprocess Definition"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault();
            var texs = (post?["Textures"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().Select(x => TagRef(x["Bitmap Reference"])).Where(x => x.Length > 0).ToList();
            if (texs.Count == 0) continue;
            string baseTex = texs[0], palette = texs.Skip(1).FirstOrDefault(x => x.Contains("grad") || x.Contains("palette"));
            float life = H4Value(P(1), 0);
            if (life <= 0.01f) life = 0.1f;
            float w0 = Math.Max(0.005f, H4Value(P(5), 0)), w1 = Math.Max(0.005f, H4Value(P(5), 1));
            var c = H4Colour(P(12), 0);
            if (c.Length() < 0.05f) c = Vector3.One;
            // "tracer_palettized": the texture's grey picks the colour along the palette gradient
            // (black -> orange -> pale yellow for the Forerunner guns), baked into the texture; the
            // tint then only brightens. Averaging the gradient into one tint made the hot core of the
            // Light Rifle's beam a faint orange outline.
            int palTex = palette != null ? PaletteTexture(baseTex, palette) : -1;
            // A coloured palette is the colour; a grey one (the Fuel Rod's braids, the smoke trails)
            // leaves it to the tint.
            if (palTex >= 0 && GradientColor(palette) is Vector3 gc && Math.Max(gc.X, Math.Max(gc.Y, gc.Z)) - Math.Min(gc.X, Math.Min(gc.Y, gc.Z)) > 0.15f) c = Vector3.One;
            float bright = H4Value(P(17), 0);
            float strength = Gen3Strength(Math.Max(1, bright));
            float alpha = Math.Clamp(H4Value(P(13), 0), 0.2f, 1);
            // Halo 4 draws these in HDR, and its bloom spreads a brightness-40 core far wider than
            // the ribbon; the mod has no bloom, so bright tracers are drawn wider (at the tag's width
            // they were faint hairlines).
            // Bloom thickens thin bright cores; a wide trail (the rocket's 1 wu exhaust) barely grows.
            float bloom = Bloom(bright);
            w0 += (bloom - 1) * Math.Min(w0, 0.05f);
            w1 += (bloom - 1) * Math.Min(w1, 0.05f);
            var f = new Flash { Marker = "" };
            f.Texture = palTex >= 0 ? palTex : BeamTexture(baseTex);
            if (f.Texture < 0) continue;
            f.TexW = textures[f.Texture].W;
            f.TexH = textures[f.Texture].H;
            f.Sprites.Add((new Vector4(0, 1, 0, 1), new Vector2(0.5f, 0.5f)));
            // Brightened colours are held to 1 keeping their hue (clamped channel by channel, the
            // Boltshot's orange turned yellow-green).
            Vector4 Rgba(Vector3 x, float a) { float m = Math.Max(1, Math.Max(x.X, Math.Max(x.Y, x.Z))); return new(x.X / m, x.Y / m, x.Z / m, a); }
            // Glowing streaks add light; smoke trails (the rocket's, the sniper's) blend over the scene.
            var blendMode = NodeText(s["Alpha Blend Mode"]);
            bool additive = blendMode.Length == 0 || blendMode.Contains("Add", StringComparison.OrdinalIgnoreCase);
            if (palTex < 0 && additive && coreColour is Vector3 cc)
            {
                static Vector3 Unit(Vector3 v) { float m = Math.Max(v.X, Math.Max(v.Y, v.Z)); return m > 0 ? v / m : v; }
                if (Vector3.Dot(Vector3.Normalize(Unit(c) + new Vector3(1e-4f)), Vector3.Normalize(Unit(cc) + new Vector3(1e-4f))) < 0.9f)
                {
                    float top = Math.Max(c.X, Math.Max(c.Y, c.Z));
                    Console.WriteLine($"    tracer {name}/{NodeText(s["Name"])}: {Hex(c)} takes its core's colour {Hex(cc)}");
                    c = Unit(cc) * top;
                }
            }
            var rgb = additive ? c * strength : c;
            if (!additive) alpha *= 0.6f;
            // Halo 4's fade (#13) holds near full for the first part of the life, then falls away.
            const float KEEP = 0.3f;
            var tr = new Contrail { RenderType = 4, Blend = (byte)(additive ? 3 : 0), FadeMode = 0, Rate = 1500, Repeats = new Vector2(1, 1), Animation = new Vector2(0, 0) };
            tr.States.Add(new ContrailState { Duration = new Vector2(life * KEEP), Transition = new Vector2(life * (1 - KEEP)), Width = w0, ColorLo = Rgba(rgb, alpha), ColorHi = Rgba(rgb, alpha) });
            tr.States.Add(new ContrailState { Width = w1, ColorLo = new Vector4(0, 0, 0, 0), ColorHi = new Vector4(0, 0, 0, 0) });
            f.Trail = tr;
            f.Size = Math.Max(w0, w1);
            f.Life = life;
            Console.WriteLine($"    tracer {name}/{NodeText(s["Name"])}: {baseTex[(baseTex.LastIndexOf((char)92) + 1)..]}" +
                              $"{(palette != null ? " via " + palette[(palette.LastIndexOf((char)92) + 1)..] : "")}, colour {Hex(c)} x {strength:F2} " +
                              $"(brightness {bright:G3}, #6 {H4Value(P(6), 0):G3}), width {w0:F3} -> {w1:F3} wu, life {life:F2} s, {(additive ? "additive" : "blended: " + blendMode)}");
            yield return f;
        }
    }

    /// A Halo 4 light volume: each system a row of soft dots along the flight axis.
    static IEnumerable<Flash> BakeH4LightVolume(string tag, Func<JsonNode, byte[]> blob)
    {
        var lv = dumper.Dump(ModelExport.FindTag(cache, "ltvl", tag));
        string name = tag[(tag.LastIndexOf((char)92) + 1)..];
        foreach (JsonObject s in (lv["Light Volume System"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
        {
            byte[] P(int n) => blob(s[n == 1 ? "Unknown" : $"Unknown #{n}"]);
            float length = H4Value(P(3), 0), offset = H4Value(P(4), 0), density = H4Value(P(5), 0), profLen = H4Value(P(6), 0);
            if (length <= 0.001f) continue;
            // The material's falloff (light_volume_smooth "falloff"): how soft the dot's edge is.
            float falloff = 2;
            foreach (JsonObject mp in (s["Material Parameters"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                if (NodeText(mp["Parameter Name"]) == "falloff") falloff = F(mp["Real"]);
            var f = new Flash { Marker = "" };
            f.Texture = H4SmoothDot(falloff);
            f.TexW = textures[f.Texture].W;
            f.TexH = textures[f.Texture].H;
            f.Sprites.Add((new Vector4(0, 1, 0, 1), new Vector2(0.5f, 0.5f)));
            var vol = new LightVolume { Falloff = 100, Cutoff = 160, ParallelScale = 1, ParallelThreshold = 0, ParallelExponent = 1 };
            int count = Math.Clamp((int)Math.Round(length * Math.Max(1, density)), 2, 48);
            for (int i = 0; i < count; i++)
            {
                float x = i / (float)(count - 1);
                float intensity = Math.Max(0, H4Value(P(10), x));
                // Wider for its brightness, as the tracers (Halo 4's bloom; the Suppressor's bolt was a speck).
                float radius = Math.Min(0.25f, Math.Max(0.004f, H4Value(P(7), x)) * Math.Min(1.8f, Bloom(intensity)));
                var colour = H4Colour(P(8), x) * Math.Clamp(P(9) != null ? H4Value(P(9), x) : 1, 0, 1) * Gen3Strength(intensity);
                // A profile is profile-length long along the axis (when seen from the side).
                float along = profLen > 0 ? Math.Max(1, profLen * 0.5f / radius) : 1;
                vol.Sprites.Add((1 - x, offset + length * x, radius, colour, along, 1));
            }
            // A soft halo around the brightest part (Halo 4's bloom; seen from behind, the Suppressor's
            // bolt was a speck).
            var peak = vol.Sprites.OrderByDescending(v => v.colour.Length()).First();
            vol.Sprites.Add((peak.t, peak.offset, Math.Clamp(peak.radius * 1.5f, 0.08f, 0.2f), peak.colour * 0.35f, 1, 1));
            f.Volume = vol;
            f.Size = vol.Sprites.Max(v => v.radius) * 2;
            f.Life = 0;
            var mid = peak;
            Console.WriteLine($"    light volume {name}/{NodeText(s["Name"])}: {count} dots, {offset:F2}..{offset + length:F2} wu, " +
                              $"radius up to {vol.Sprites.Max(v => v.radius):F3} wu, brightest {Hex(mid.colour)} (x {mid.colour.Length():F2}) at {mid.offset:F2} wu");
            yield return f;
        }
    }
}
