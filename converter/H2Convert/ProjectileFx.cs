using System.IO;
using System.Numerics;
using System.Text.Json.Nodes;

namespace H2Convert;

/// <summary>
/// What a projectile looks like in flight ("pfx:PROJECTILE" viewmodels, pack version 6): the
/// contrails ('cont') and light volumes ('MGS2') attached to each weapon projectile tag. Covenant
/// bolts have no render model; these attachments are all you see of them. Each contrail or light
/// volume is one flash of the entry, carrying its texture and the baked tag data.
///
/// Contrails follow the decompiled contrail code (halo2-decompiled unknown_17b850.cpp): points are
/// emitted at the projectile at a rate, each walks through the tag's point states (hold for the
/// state's duration, then blend to the next state over its transition), and dies after the last.
/// Colours are ARGB in the tag. Light volumes are a row of sprites along the projectile's axis: the
/// volume's functions give each sprite's offset along the axis (wu, negative = behind), radius (wu),
/// brightness and colour at the sprite's position (the tag's runtime offsets, 0 front .. 1 tail);
/// the aspect functions stretch each sprite along / across the axis.
/// </summary>
internal static partial class Viewmodel
{
    sealed class ContrailState
    {
        public Vector2 Duration, Transition;
        public float Width;
        /// RGBA (0..1), from the tag's ARGB.
        public Vector4 ColorLo, ColorHi;
    }

    sealed class Contrail
    {
        /// Halo 2 render type (4 = viewer facing), framebuffer blend (3 = add), fade mode (1 = fade when perpendicular).
        public byte RenderType, Blend, FadeMode;
        /// 1 first point unfaded, 2 edge effect fades slowly.
        public byte Flags;
        public float Rate, ConeAngle, Inherited;
        public Vector2 Velocity, Repeats, Animation;
        public List<ContrailState> States = new();
    }

    sealed class LightVolume
    {
        /// Fades out between these distances from the camera (wu).
        public float Falloff, Cutoff;
        public float ParallelScale, ParallelThreshold, ParallelExponent;
        /// Per sprite: position 0..1, offset (wu), radius (wu), colour times brightness, aspect along / away from the axis.
        public List<(float t, float offset, float radius, Vector3 colour, float along, float away)> Sprites = new();
    }

    static float Eval(byte[] f, float t)
    {
        if (f == null || f.Length < 12) return 0;
        float min = BitConverter.ToSingle(f, 4), max = BitConverter.ToSingle(f, 8);
        return min + (max - min) * FunctionCurve(f, t, false);
    }

    /// A colour function at t. The curve's value 1 is the colour at byte 4 (the light volumes' bright
    /// front end has value 1; reading it the other way round leaves the plasma pistol's outer volume black).
    static Vector3 EvalColour(byte[] f, float t)
    {
        if (f == null || f.Length < 20 || (f[1] & 0x30) == 0) return Vector3.One;
        Vector3 C(int o) { uint v = BitConverter.ToUInt32(f, o); return new Vector3(((v >> 16) & 255) / 255f, ((v >> 8) & 255) / 255f, (v & 255) / 255f); }
        var a = C(4);
        var b = (f[1] & 1) != 0 ? C(8) : C(16);
        return Vector3.Lerp(b, a, Math.Clamp(FunctionCurve(f, t, false), 0, 1));
    }

    static Vector2 V2(JsonNode n) => n is JsonArray a && a.Count >= 2 ? new Vector2(F(a[0]), F(a[1])) : Vector2.Zero;
    static Vector4 Argb(JsonNode n) => n is JsonArray a && a.Count >= 4 ? new Vector4(F(a[1]), F(a[2]), F(a[3]), F(a[0])) : Vector4.One;

    /// A bitmap's sprite rectangles (its sequences, or the whole texture) onto a flash.
    static bool FlashBitmap(Flash f, string bitmapTag, int first, int count)
    {
        if (string.IsNullOrEmpty(bitmapTag)) return false;
        var bitmap = ModelExport.FindTag(cache, "bitm", bitmapTag).ReadMetadata<Reclaimer.Blam.Halo2.BitmapTag>();
        f.Texture = AddBitmap(bitmapTag);
        if (f.Texture < 0) return false;
        f.TexW = textures[f.Texture].W;
        f.TexH = textures[f.Texture].H;
        for (int si = first; si < first + Math.Max(count, 1) && si < bitmap.Sequences.Count; si++)
            foreach (var sp in bitmap.Sequences[si].Sprites.Where(s => s.SubmapIndex == 0))
                f.Sprites.Add((new Vector4(sp.Left, sp.Right, sp.Top, sp.Bottom), new Vector2(sp.RegPoint.X, sp.RegPoint.Y)));
        if (f.Sprites.Count == 0) f.Sprites.Add((new Vector4(0, 1, 0, 1), new Vector2(0.5f, 0.5f)));
        return true;
    }

    static Flash BakeContrail(string tag, string marker)
    {
        string Ref(JsonNode n) { var s = n?.GetValue<string>() ?? ""; return s.Contains(':') ? s[(s.IndexOf(':') + 1)..] : s; }
        var c = dumper.Dump(ModelExport.FindTag(cache, "cont", tag));
        var f = new Flash { Marker = marker };
        if (!FlashBitmap(f, Ref(c["Bitmap"]), c["First Sequence Index"]?.GetValue<int>() ?? 0, c["Sequence Count"]?.GetValue<int>() ?? 0))
            return null;
        var flags = (c["Flags"] as JsonArray ?? new JsonArray()).Select(x => x?.GetValue<string>() ?? "").ToList();
        var t = new Contrail
        {
            RenderType = (byte)Math.Clamp(EnumValue(c["Render Type"]), 0, 255),
            Blend = (byte)Math.Clamp(EnumValue(c["Framebuffer Blend Function"]), 0, 255),
            FadeMode = (byte)Math.Clamp(EnumValue(c["Framebuffer Fade Mode"]), 0, 255),
            Flags = (byte)((flags.Contains("First Point Unfaded") ? 1 : 0) | (flags.Contains("Edge Effect Fades Slowly") ? 2 : 0)),
            Rate = F(c["Point Generation Rate"]),
            Velocity = V2(c["Point Velocity"]),
            ConeAngle = F(c["Point Velocity Cone Angle"]),
            Inherited = F(c["Inherited Velocity Fraction"]),
            Repeats = new Vector2(F(c["Texture Repeats u"]), F(c["Texture Repeats v"])),
            Animation = new Vector2(F(c["Texture Animation u"]), F(c["Texture Animation v"])),
        };
        foreach (JsonObject s in (c["Point States"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
            t.States.Add(new ContrailState
            {
                Duration = V2(s["Duration"]),
                Transition = V2(s["Transition Duration"]),
                Width = F(s["Width"]),
                ColorLo = Argb(s["Color Lower Bound"]),
                ColorHi = Argb(s["Color Upper Bound"]),
            });
        if (t.States.Count == 0) return null;
        f.Trail = t;
        f.Size = t.States.Max(s => s.Width);
        f.Life = t.States.Sum(s => Math.Max(s.Duration.X, s.Duration.Y) + Math.Max(s.Transition.X, s.Transition.Y));
        string name = tag[(tag.LastIndexOf((char)92) + 1)..];
        Console.WriteLine($"    contrail {name}: render {t.RenderType}, blend {t.Blend}, fade {t.FadeMode}, {t.Rate:F0} points/s, " +
                          $"life {f.Life:F2} s, width {string.Join("/", t.States.Select(s => s.Width.ToString("F3")))} wu, " +
                          $"colour {string.Join(" -> ", t.States.Select(s => $"{Hex(new Vector3(s.ColorLo.X, s.ColorLo.Y, s.ColorLo.Z))} a{s.ColorLo.W:F2}"))}, " +
                          $"repeats {t.Repeats.X}x{t.Repeats.Y}, scroll {t.Animation.X}");
        return f;
    }

    static IEnumerable<Flash> BakeLightVolumes(string tag)
    {
        string Ref(JsonNode n) { var s = n?.GetValue<string>() ?? ""; return s.Contains(':') ? s[(s.IndexOf(':') + 1)..] : s; }
        byte[] Blob(JsonNode n) { var file = (n as JsonObject)?["file"]?.GetValue<string>(); return file != null && dumper.Blobs.TryGetValue(file, out var b) ? b : null; }
        var lv = dumper.Dump(ModelExport.FindTag(cache, "MGS2", tag));
        string name = tag[(tag.LastIndexOf((char)92) + 1)..];
        int vi = 0;
        foreach (JsonObject v in (lv["Volumes"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
        {
            vi++;
            // A volume without a bitmap gets the soft light volume dot the others use.
            var bitmapTag = Ref(v["Bitmap"]);
            if (bitmapTag.Length == 0) bitmapTag = @"effects\bitmaps\lens_flares\light_volume";
            var f = new Flash { Marker = "" };
            if (!FlashBitmap(f, bitmapTag, 0, 0)) continue;
            var aspect = (v["Aspect"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault();
            var vol = new LightVolume
            {
                Falloff = F(lv["Falloff Distance From Camera"]),
                Cutoff = F(lv["Cutoff Distance From Camera"]),
                ParallelScale = aspect != null ? F(aspect["Parallel Scale"]) : 1,
                ParallelThreshold = aspect != null ? F(aspect["Parallel Threshold Angle"]) : 0,
                ParallelExponent = aspect != null ? F(aspect["Parallel Exponent"]) : 1,
            };
            byte[] offset = Blob(v["Function"]), radius = Blob(v["Function #2"]), brightness = Blob(v["Function #3"]), colour = Blob(v["Function #4"]);
            byte[] along = aspect != null ? Blob(aspect["Function"]) : null, away = aspect != null ? Blob(aspect["Function #2"]) : null;
            int count = Math.Max(1, v["Sprite Count"]?.GetValue<int>() ?? 1);
            // The tag's runtime offsets: where along the volume each sprite sits (0..1).
            var ts = (v["Unknown"] as JsonArray ?? new JsonArray()).OfType<JsonObject>()
                .Select(o => o["Unknown"] is JsonArray p && p.Count > 0 ? F(p[0]) : float.NaN).Where(x => !float.IsNaN(x)).ToList();
            if (ts.Count != count) ts = Enumerable.Range(0, count).Select(i => count == 1 ? 0f : i / (float)(count - 1)).ToList();
            foreach (var t in ts)
            {
                float a = along != null ? Eval(along, t) : 1, w = away != null ? Eval(away, t) : 1;
                vol.Sprites.Add((t, Eval(offset, t), Eval(radius, t), EvalColour(colour, t) * Eval(brightness, t),
                                 a > 0 ? a : 1, w > 0 ? w : 1));
            }
            f.Volume = vol;
            f.Size = vol.Sprites.Max(s => s.radius) * 2;
            f.Life = 0;
            var s0 = vol.Sprites[0];
            var sl = vol.Sprites[^1];
            Console.WriteLine($"    light volume {name} #{vi}: {count} sprites of {bitmapTag[(bitmapTag.LastIndexOf((char)92) + 1)..]}, " +
                              $"offset {s0.offset:F3}..{sl.offset:F3} wu, radius {s0.radius:F3}..{sl.radius:F3} wu, " +
                              $"colour {Hex(s0.colour)}..{Hex(sl.colour)}, aspect {s0.along:F1}..{sl.along:F1} x {s0.away:F1}, cutoff {vol.Cutoff} wu");
            yield return f;
        }
    }

    /// Every weapon projectile's flight visuals: "pfx:" + the projectile tag's file name (the name the
    /// mod's weapons.txt uses), for the contrails and light volumes attached to it.
    static void AddProjectileVisuals(List<Vm> vms)
    {
        string Ref(JsonNode n) { var s = n?.GetValue<string>() ?? ""; return s.Contains(':') ? s[(s.IndexOf(':') + 1)..] : s; }
        var done = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (var spec in Runtime.Weapons)
        {
            JsonObject weap;
            try { weap = dumper.Dump(ModelExport.FindTag(cache, "weap", spec.Tag)); }
            catch (Exception e) { Console.WriteLine($"projectile visuals {spec.Key}: {e.Message}"); continue; }
            foreach (var barrel in (weap["Barrels"] as JsonArray)?.OfType<JsonObject>().Take(2) ?? Enumerable.Empty<JsonObject>())
            {
                var projTag = Ref(barrel["Projectile"]);
                if (projTag.Length == 0) continue;
                var name = projTag[(projTag.LastIndexOf((char)92) + 1)..];
                if (!done.Add(name)) continue;
                try
                {
                    var proj = dumper.Dump(ModelExport.FindTag(cache, "proj", projTag));
                    var vm = new Vm { Key = "pfx:" + name, ModelTag = projTag, JmadTag = "" };
                    vm.Nodes.Add(new Node { Name = "root", Parent = -1, Bound = true });
                    Console.WriteLine($"projectile visuals pfx:{name} ({spec.Key}):");
                    foreach (var att in (proj["Attachments"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                    {
                        var type = att["Type"]?.GetValue<string>() ?? "";
                        var marker = att["Marker"]?.GetValue<string>() ?? "";
                        try
                        {
                            if (type.StartsWith("cont:") && BakeContrail(type[5..], marker) is Flash cf) vm.Flashes.Add(cf);
                            else if (type.StartsWith("MGS2:")) vm.Flashes.AddRange(BakeLightVolumes(type[5..]));
                            else if (type.Length > 0) Console.WriteLine($"    {type}: not drawn (only contrails and light volumes are)");
                        }
                        catch (Exception e) { Console.WriteLine($"    {type}: FAILED {e.GetType().Name}: {e.Message}"); }
                    }
                    if (vm.Flashes.Count > 0) vms.Add(vm);
                    else Console.WriteLine("    nothing drawn in flight");
                }
                catch (Exception e) { Console.WriteLine($"projectile visuals {name}: FAILED {e.GetType().Name}: {e.Message}"); }
            }
        }
    }

    static void WriteContrail(BinaryWriter w, Contrail t)
    {
        w.Write(t.RenderType); w.Write(t.Blend); w.Write(t.FadeMode); w.Write(t.Flags);
        w.Write(t.Rate); w.Write(t.Velocity.X); w.Write(t.Velocity.Y); w.Write(t.ConeAngle); w.Write(t.Inherited);
        w.Write(t.Repeats.X); w.Write(t.Repeats.Y); w.Write(t.Animation.X); w.Write(t.Animation.Y);
        w.Write((byte)t.States.Count); w.Write((byte)0); w.Write((ushort)0);
        foreach (var s in t.States)
        {
            w.Write(s.Duration.X); w.Write(s.Duration.Y); w.Write(s.Transition.X); w.Write(s.Transition.Y); w.Write(s.Width);
            foreach (var c in new[] { s.ColorLo, s.ColorHi }) { w.Write(c.X); w.Write(c.Y); w.Write(c.Z); w.Write(c.W); }
        }
    }

    static void WriteLightVolume(BinaryWriter w, LightVolume v)
    {
        w.Write(v.Falloff); w.Write(v.Cutoff); w.Write(v.ParallelScale); w.Write(v.ParallelThreshold); w.Write(v.ParallelExponent);
        w.Write((byte)v.Sprites.Count); w.Write((byte)0); w.Write((ushort)0);
        foreach (var s in v.Sprites)
        {
            w.Write(s.t); w.Write(s.offset); w.Write(s.radius);
            w.Write(s.colour.X); w.Write(s.colour.Y); w.Write(s.colour.Z);
            w.Write(s.along); w.Write(s.away);
        }
    }
}
