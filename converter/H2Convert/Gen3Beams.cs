using System.Numerics;
using System.Text.Json.Nodes;

namespace H2Convert;

/// <summary>
/// Halo 3's and Reach's own beams (user, 2026-10-31: the Spartan Lasers shot "no red charge or red laser";
/// "can you use halo 3s laser and halo reach's?"). A gun's firing effect holds "beam" systems (the
/// Spartan Laser's firing_1p / firing_tracer_1p, the Sentinel Beam's, the Focus Rifle's): an aligned
/// ribbon of a texture coloured through a palette gradient, with animated length, thickness, colour,
/// alpha and intensity (the plugin's order: Length, Offset, Profile Density, Profile Offset, Profile
/// Rotation, Profile Thickness, Profile Color, Profile Alpha, Profile Black Point, Profile Palette,
/// Profile Intensity = Function .. Function #11). Each becomes the barrel's projectile visuals
/// ("pfx:h3_&lt;projectile&gt;", the mod's contrail renderer, laid out like Halo 2's Beam Rifle beam: a
/// bright core and a wider glow fading over the effect's duration).
///
/// The gun's charging effect (an attachment driven by primary_charged) gives "chg:&lt;gun&gt;": its first
/// particle's texture, tinted with the beam's colour, held at the muzzle while charging.
/// </summary>
internal static partial class Viewmodel
{
    static string TagRef(JsonNode n) { var s = n is JsonValue v && v.TryGetValue<string>(out var t) ? t : ""; return s.Contains(':') ? s[(s.IndexOf(':') + 1)..] : s; }
    static string TagClass(JsonNode n) { var s = n is JsonValue v && v.TryGetValue<string>(out var t) ? t : ""; return s.Contains(':') ? s[..s.IndexOf(':')] : ""; }

    static void AddGen3Beams(List<Vm> vms, (string key, string tag, string name)[] weapons, string only)
    {
        byte[] Blob(JsonNode n) { var f = (n as JsonObject)?["file"]?.GetValue<string>(); return f != null && dumper.Blobs.TryGetValue(f, out var b) ? b : null; }
        float Max(byte[] f) => f != null && f.Length >= 12 ? BitConverter.ToSingle(f, 8) : 0;
        float Min(byte[] f) => f != null && f.Length >= 12 ? BitConverter.ToSingle(f, 4) : 0;
        var done = new HashSet<string>();
        foreach (var (key, tag, _) in weapons)
        {
            if (only != null && !only.Split(',').Contains(key)) continue;
            JsonObject weap;
            try { weap = dumper.Dump(ModelExport.FindTag(cache, "weap", tag)); }
            catch { continue; }
            Vector3 gunColour = Vector3.Zero;
            var barrels = (weap["Barrels"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().Take(2).ToList();
            foreach (var barrel in barrels)
            {
                var projTag = TagRef(barrel["Projectile"]);
                if (projTag.Length == 0) continue;
                var pkey = "pfx:h3_" + projTag[(projTag.LastIndexOf((char)92) + 1)..];
                foreach (JsonObject fe in (barrel["Firing Effects"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                {
                    if (TagClass(fe["Firing Effect"]) != "effe") continue;
                    JsonObject effect;
                    try { effect = dumper.Dump(ModelExport.FindTag(cache, "effe", TagRef(fe["Firing Effect"]))); }
                    catch { continue; }
                    // The effect's beams (first-person first) and how long their event lasts.
                    var beams = new List<(string beam, float life)>();
                    foreach (JsonObject ev in (effect["Events"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                    {
                        float life = (ev["Duration Bounds"] as JsonArray)?.Select(x => (float)x.GetValue<double>()).DefaultIfEmpty(0).Max() ?? 0;
                        foreach (JsonObject p in (ev["Parts"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                            if (TagClass(p["Type"]) == "beam") beams.Add((TagRef(p["Type"]), life));
                    }
                    var pick = beams.OrderBy(b => b.beam.EndsWith("_1p") ? 0 : 1).FirstOrDefault();
                    if (pick.beam == null || !done.Add(pkey)) continue;
                    try
                    {
                        var beam = dumper.Dump(ModelExport.FindTag(cache, "beam", pick.beam));
                        var sys = (beam["Beam System"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault();
                        var post = (sys?["Postprocess"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault();
                        var texs = (post?["Textures"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().Select(t => TagRef(t["Bitmap Reference"])).ToList();
                        if (sys == null || texs.Count == 0) continue;
                        string baseTex = texs[0], palette = texs.Skip(1).FirstOrDefault(t => t.Contains("gradient") || t.Contains("palette"));
                        // Halo 3's plugin names the properties "Function #n", Reach's "Unknown #n".
                        byte[] Prop(int n) => Blob(sys[n == 1 ? "Function" : $"Function #{n}"]) ?? Blob(sys[n == 1 ? "Unknown" : $"Unknown #{n}"]);
                        byte[] thick = Prop(6), colour = Prop(7), intensity = Prop(11);
                        // Its colour: the palette gradient's bright part (it runs from black; the shader
                        // indexes it by the beam's brightness), times the colour property's first colour,
                        // brightened by its intensity.
                        Vector3 c = Vector3.One;
                        if (palette != null && GradientColor(palette) is Vector3 pc) c = pc;
                        if (colour != null && colour.Length >= 8 && colour[2] != 0)
                        {
                            // The gradient's colours (two or more at 4..16 when byte 2 says so).
                            var cols = new List<Vector3>();
                            for (int o = 4; o + 4 <= Math.Min(colour.Length, 20); o += 4)
                            {
                                uint v = BitConverter.ToUInt32(colour, o);
                                var cv = new Vector3(((v >> 16) & 255) / 255f, ((v >> 8) & 255) / 255f, (v & 255) / 255f);
                                if (cv.Length() > 0.05f) cols.Add(cv);
                                if (colour[2] < 2) break;
                            }
                            // Its first colour; Reach's Focus Rifle fires "a thick orange beam" (user,
                            // 2026-11-07): its gradient's other end, orange-red (the first, blue, drew a
                            // thin pale blue line).
                            if (cols.Count > 0) c *= key == "reach_focus_rifle" ? cols[^1] : cols[0];
                        }
                        float strength = Gen3Strength(Math.Max(1, Max(intensity)));
                        float w0 = Math.Max(0.01f, Min(thick)), w1 = Math.Max(w0, Max(thick));
                        if (key == "reach_focus_rifle")
                        {
                            w0 *= 2.5f;
                            w1 *= 2.5f;
                        }
                        float life = pick.life > 0.05f ? pick.life : 0.5f;
                        gunColour = c;
                        var vm = new Vm { Key = pkey, ModelTag = projTag, JmadTag = "" };
                        vm.Nodes.Add(new Node { Name = "root", Parent = -1, Bound = true });
                        Vector4 Rgba(Vector3 x, float a) => new(Math.Min(1, x.X), Math.Min(1, x.Y), Math.Min(1, x.Z), a);
                        var core = Vector3.Lerp(c * strength, Vector3.One, 0.35f);
                        foreach (var (width, rgb, alpha, keep) in new[] { (w0 * 0.5f, core, 1f, 0.35f), (w1, c * strength, 0.55f, 0.2f) })
                        {
                            var f = new Flash { Marker = "" };
                            f.Texture = BeamTexture(baseTex);
                            if (f.Texture < 0) continue;
                            f.TexW = textures[f.Texture].W;
                            f.TexH = textures[f.Texture].H;
                            f.Sprites.Add((new Vector4(0, 1, 0, 1), new Vector2(0.5f, 0.5f)));
                            var t = new Contrail { RenderType = 4, Blend = 3, FadeMode = 0, Rate = 1500, Repeats = new Vector2(1, 1), Animation = new Vector2(5, 0) };
                            t.States.Add(new ContrailState { Duration = new Vector2(life * keep), Transition = new Vector2(life * (1 - keep)), Width = width, ColorLo = Rgba(rgb, alpha), ColorHi = Rgba(rgb, alpha) });
                            t.States.Add(new ContrailState { Width = width * 1.5f, ColorLo = new Vector4(0, 0, 0, 0), ColorHi = new Vector4(0, 0, 0, 0) });
                            f.Trail = t;
                            f.Size = width * 1.5f;
                            f.Life = life;
                            vm.Flashes.Add(f);
                        }
                        if (vm.Flashes.Count == 0) continue;
                        vms.Add(vm);
                        Console.WriteLine($"beam {pkey} ({key}): {pick.beam[(pick.beam.LastIndexOf((char)92) + 1)..]}, texture {baseTex[(baseTex.LastIndexOf((char)92) + 1)..]}, " +
                                          $"colour {Hex(c)} x {strength:F2}, width {w0:F3}..{w1:F3} wu, life {life:F2} s");
                    }
                    catch (Exception e) { Console.WriteLine($"beam {pkey} ({key}): FAILED {e.GetType().Name}: {e.Message}"); }
                }
            }
            if (gunColour == Vector3.Zero) continue;
            // The charging glow: the charging effect's first particle, in the beam's colour.
            foreach (JsonObject att in (weap["Attachments"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
            {
                if (TagClass(att["Type"]) != "effe" || (att["Primary Scale"]?.ToString() ?? "") != "primary_charged") continue;
                try
                {
                    var effect = dumper.Dump(ModelExport.FindTag(cache, "effe", TagRef(att["Type"])));
                    var prt = (effect["Events"] as JsonArray ?? new JsonArray()).OfType<JsonObject>()
                        .SelectMany(ev => (ev["Particle Systems"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                        .Select(ps => TagRef(ps["Particle"] ?? ps["Particle Type"])).FirstOrDefault(p => p.Length > 0);
                    if (prt == null) continue;
                    var particle = dumper.Dump(ModelExport.FindTag(cache, "prt3", prt));
                    var post = (particle["Postprocess"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault();
                    var tex = (post?["Textures"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().Select(t => TagRef(t["Bitmap Reference"])).FirstOrDefault(t => t.Length > 0);
                    if (tex == null) continue;
                    var f = new Flash { Marker = TagRef(att["Marker"]) is { Length: > 0 } mk ? mk : "primary_trigger", Billboard = 0, Size = 0.09f, Life = 1, Tint = gunColour };
                    f.Marker = att["Marker"]?.GetValue<string>() is { Length: > 0 } m2 ? m2 : "primary_trigger";
                    f.Texture = AddBitmap(tex);
                    if (f.Texture < 0) continue;
                    f.TexW = textures[f.Texture].W;
                    f.TexH = textures[f.Texture].H;
                    f.Sprites.Add((new Vector4(0, 1, 0, 1), new Vector2(0.5f, 0.5f)));
                    var vm = new Vm { Key = "chg:" + key, ModelTag = prt, JmadTag = "" };
                    vm.Nodes.Add(new Node { Name = "root", Parent = -1, Bound = true });
                    vm.Flashes.Add(f);
                    vms.Add(vm);
                    Console.WriteLine($"charge glow chg:{key}: {prt[(prt.LastIndexOf((char)92) + 1)..]} ({tex[(tex.LastIndexOf((char)92) + 1)..]}) at {f.Marker}, colour {Hex(gunColour)}");
                    break;
                }
                catch (Exception e) { Console.WriteLine($"charge glow chg:{key}: FAILED {e.GetType().Name}: {e.Message}"); }
            }
        }
    }

    /// A beam texture for the additive contrail: as it is, or, when its shape is in alpha over near-black
    /// colour (Halo 3's energy_trail, read through a palette in the game), white with that alpha.
    static int BeamTexture(string bitmapTag)
    {
        try
        {
            var (w, h, rgba) = DecodeDds(BitmapFrames(bitmapTag).dds(0));
            double rgb = 0, a = 0;
            for (int i = 0; i + 3 < rgba.Length; i += 4) { rgb += Math.Max(rgba[i], Math.Max(rgba[i + 1], rgba[i + 2])); a += rgba[i + 3]; }
            int n = Math.Max(1, rgba.Length / 4);
            if (rgb / n < 25 && a / n > 25)
            {
                var white = new byte[rgba.Length];
                for (int i = 0; i + 3 < rgba.Length; i += 4) { white[i] = white[i + 1] = white[i + 2] = rgba[i + 3]; white[i + 3] = rgba[i + 3]; }
                Console.WriteLine($"  beam texture {bitmapTag[(bitmapTag.LastIndexOf((char)92) + 1)..]}: shape in alpha (colour {rgb / n:F0}, alpha {a / n:F0}), drawn white");
                return AddRgba(bitmapTag + "#alpha", w, h, white);
            }
        }
        catch { }
        return AddBitmap(bitmapTag);
    }

    /// A gradient bitmap's representative colour: the mean of its middle row's pixels at least a quarter
    /// as bright as the brightest (the dark start of a black-to-colour ramp left out).
    static Vector3? GradientColor(string bitmapTag)
    {
        try
        {
            var (w, h, rgba) = DecodeDds(BitmapFrames(bitmapTag).dds(0));
            int y = h / 2;
            var row = Enumerable.Range(0, w).Select(x => { int o = (y * w + x) * 4; return new Vector3(rgba[o] / 255f, rgba[o + 1] / 255f, rgba[o + 2] / 255f); }).ToList();
            float max = row.Max(v => Math.Max(v.X, Math.Max(v.Y, v.Z)));
            if (max <= 0) return null;
            var bright = row.Where(v => Math.Max(v.X, Math.Max(v.Y, v.Z)) >= max * 0.25f).ToList();
            var mean = bright.Aggregate(Vector3.Zero, (a, v) => a + v) / bright.Count;
            return mean / Math.Max(mean.X, Math.Max(mean.Y, mean.Z));
        }
        catch { return null; }
    }
}
