using System.Numerics;
using Reclaimer.Geometry;

namespace H2Convert;

/// <summary>
/// Halo 3 / ODST / Reach materials from their decoded render_method shaders (Gen3Shaders.cs):
///   * ammo counters and compasses (a "Frame Index" overlay on the self-illumination map): kind 1
///     digits (ones / tens / hundreds) or kind 5 numeric (compass), drawn glowing;
///   * glows (self_illumination simple / with alpha mask / from diffuse / plasma / meter / ...): kind 8,
///     the glow map, colour and strength, the Halo 3 meter rule (self_illumination.fx:
///     map.x >= 0.5 ? (meter_value >= map.w ? meter_color_on : meter_color_off) : 0), and the overlays
///     the mod has inputs for (heat, ammo, charge, battery) baked into tables over input 0..1;
///   * glow-only parts (constant albedo: sword blades, needles, screens) use the glow map as their
///     texture so they're drawn at all.
/// Animated targets: 0 meter value, 1 glow colour, 2 strength, 3 meter on colour.
/// Overlays on inputs the mod doesn't track are evaluated once: blade_activate 1 (the blade is on),
/// stowed / holstered / camo 0, time-driven pulses at mid-cycle.
/// </summary>
internal static partial class Viewmodel
{
    /// Gun state behind a gen-3 overlay input, when the mod tracks it.
    static Input Gen3Input(string name) => name switch
    {
        "heat" or "overheated" => Input.Heat,
        "ammo" or "primary_ammunition" => Input.Ammo,
        "primary_charged" => Input.Charge,
        "batter_empty" or "weapon_battery_empty" or "battery_empty" => Input.Age,
        "compass" => Input.Compass,
        "primary_ammunition_ones" => Input.Ones,
        "primary_ammunition_tens" => Input.Tens,
        "primary_ammunition_hundreds" => Input.Hundreds,
        _ => Input.None,
    };

    /// A bitmap's average colour (alpha-weighted), or null when it can't be read.
    static Vector3? MeanColor(string bitmapTag)
    {
        try
        {
            var (w, h, rgba) = DecodeDds(BitmapFrames(bitmapTag).dds(0));
            double r = 0, g = 0, b = 0, wsum = 0;
            for (int i = 0; i + 3 < rgba.Length; i += 4)
            {
                double a = rgba[i + 3] / 255.0;
                r += rgba[i] * a; g += rgba[i + 1] * a; b += rgba[i + 2] * a; wsum += a;
            }
            if (wsum <= 0) return null;
            return new Vector3((float)(r / wsum / 255), (float)(g / wsum / 255), (float)(b / wsum / 255));
        }
        catch { return null; }
    }

    /// The value an untracked overlay input is baked at.
    static float Gen3Baked(string name) => name switch
    {
        "blade_activate" or "pilot_light" or "illumination" => 1f,
        // In hand the sword is on and not cloaked: Reach's blade colour and plasma follow fx_camo
        // (1 when visible: its blade effects are scaled by it), so 0 left the blade black and
        // invisible (user, 2026-10-31: "enegery sword halo reach - invisible").
        "fx_camo" or "blade_on" or "turned_on" or "alive" => 1f,
        "" => 0.5f, // time-driven: mid-cycle
        _ => 0f,
    };

    /// Glow strength from Halo's HDR intensity, compressed for the mod's LDR pass (1 -> 1, 3 -> 1.5,
    /// 10 -> 1.8): bright parts stay bright without washing out to white.
    static float Gen3Strength(float intensity) => intensity <= 0 ? 0 : 2 * intensity / (1 + intensity);

    /// Evaluates a gen-3 function (Gen3Overlay.Function) at x: the curve gives t in 0..1, then a scalar
    /// output is min + (max - min) t (X), a colour output the gradient through its colours (XYZ, W alpha):
    /// two colours at bytes 4 / 16, three at 4 / 8 / 16, four at 4 / 8 / 12 / 16 (checked on Halo 3's heat
    /// gauges: cold first, red last).
    static Vector4 EvalGen3(byte[] f, float x)
    {
        if (f == null || f.Length < 32) return new Vector4(x, 0, 0, 0);
        x = Math.Clamp(x, 0, 1);
        float D(int o) => f.Length >= o + 4 ? BitConverter.ToSingle(f, o) : 0f;
        float t = f[0] switch
        {
            0 => x,                                                              // identity
            1 => 0,                                                              // constant: the first value
            2 => D(36) + (D(40) - D(36)) * Transition(f.Length >= 36 ? BitConverter.ToInt32(f, 32) : 0, x), // transition
            // exponent: min, max, exponent after the header (Reach's Plasma Repeater: 0, 1, 1.5)
            9 => D(32) + (D(36) - D(32)) * MathF.Pow(x, Math.Max(0.01f, D(40))),
            _ => x,                                                              // periodic, splines: linear
        };
        t = Math.Clamp(t, 0, 1);
        if (f[2] != 0)
        {
            Vector4 C(int o)
            {
                uint v = BitConverter.ToUInt32(f, o);
                return new Vector4(((v >> 16) & 255) / 255f, ((v >> 8) & 255) / 255f, (v & 255) / 255f, (v >> 24) / 255f);
            }
            var stops = f[2] switch
            {
                1 => new[] { C(4) },
                2 => new[] { C(4), C(16) },
                3 => new[] { C(4), C(8), C(16) },
                _ => new[] { C(4), C(8), C(12), C(16) },
            };
            if (stops.Length == 1) return stops[0];
            float s = t * (stops.Length - 1);
            int k = Math.Min(stops.Length - 2, (int)s);
            return Vector4.Lerp(stops[k], stops[k + 1], s - k);
        }
        float min = D(4), max = D(8);
        return new Vector4(min + (max - min) * t, 0, 0, 0);
    }

    /// Fills a gen-3 material from its shader. Returns false when the shader can't be read (the
    /// material keeps Reclaimer's texture mappings).
    static bool Gen3Material(Mat mat, Material m)
    {
        var item = cache.TagIndex[m.Id & 0xFFFF];
        if (item == null || !item.ClassCode.StartsWith("rm")) return false;
        var s = Gen3Shader.Read(cache, dumper, $"{item.ClassCode}:{item.TagName}");
        if (s == null || s.Template == null) return false;
        mat.Template = s.Template;
        if (Environment.GetEnvironmentVariable("H2C_TEXDEBUG") == "1")
            Console.WriteLine($"  shader {m.Name}: {item.TagName}; options {string.Join(", ", s.Options.Select(kv => $"{kv.Key}={kv.Value}"))}; " +
                              $"floats {string.Join(", ", s.Floats.Select(kv => $"{kv.Key}=({kv.Value.X:0.##} {kv.Value.Y:0.##} {kv.Value.Z:0.##} {kv.Value.W:0.##})"))}");

        // Blend: opaque (alpha test -> clip), additive, alpha blend; multiply kinds aren't drawn.
        var blend = s.Option("blend_mode") ?? "opaque";
        mat.Alpha = blend switch
        {
            "additive" => 3,
            "alpha_blend" or "pre_multiplied_alpha" => 2,
            _ => s.Option("alpha_test") == "simple" ? (byte)1 : (byte)0,
        };
        // Test: H2C_HIDE_MAT=<name,...> leaves those materials undrawn (to find which part is which).
        if (Environment.GetEnvironmentVariable("H2C_HIDE_MAT") is string hide && hide.Length > 0 && hide.Split(',').Contains(mat.Name))
        {
            mat.Diffuse = -1;
            Console.WriteLine($"  gen3 {mat.Name}: hidden (H2C_HIDE_MAT)");
            return true;
        }
        if (blend is "multiply" or "double_multiply")
        {
            mat.Diffuse = -1;
            Console.WriteLine($"  gen3 {mat.Name}: {blend} blend, not drawn");
            return true;
        }

        // Scope lenses (Halo 3's Battle Rifle: battle_rifle_lens): Cook-Torrance glass whose look is all
        // reflection, a deep-blue Fresnel tint face-on (fresnel_color 0.03 0.15 0.58) over the scene's
        // dynamic cube map. Drawn as the gun's texture they came out flat black (user, 2026-11-11:
        // "halo 3s battle rifle has no lens color. its blue just like halo 2s"). The mod's environment
        // glass, reflecting Halo 3's human optics map: the Fresnel colour face-on (brightest channel at
        // the reflection's strength), the reflection tint at grazing angles.
        if (blend == "opaque" && s.Option("environment_mapping") == "dynamic" && mat.Name.Contains("lens", StringComparison.OrdinalIgnoreCase)
            && s.Float("fresnel_color") is Vector4 fres)
        {
            int cube = -1;
            foreach (var c in new[] { @"objects\bitmaps\reflection_maps\human_optics", @"shaders\default_bitmaps\bitmaps\default_dynamic_cube_map" })
            {
                try { cube = AddBitmap(c); break; }
                catch (Exception e) { Console.WriteLine($"  gen3 {mat.Name}: no {c} ({e.Message})"); }
            }
            if (cube >= 0)
            {
                float strength = Math.Clamp((s.Float("environment_map_specular_contribution") ?? Vector4.One).X, 0.25f, 2f) * 0.5f;
                var face = new Vector3(fres.X, fres.Y, fres.Z);
                float top = MathF.Max(face.X, MathF.Max(face.Y, face.Z));
                var tint = s.Float("env_tint_color") ?? new Vector4(0.25f);
                mat.Kind = 4;
                mat.EnvMap = cube;
                mat.EnvPerp = top > 0.01f ? face / top * strength : new Vector3(0.05f, 0.25f, 1f) * strength;
                mat.EnvParallel = new Vector3(tint.X, tint.Y, tint.Z) * 2f * strength;
                Console.WriteLine($"  gen3 {mat.Name}: lens glass, tints {mat.EnvPerp} face-on / {mat.EnvParallel} grazing");
                return true;
            }
        }

        var illumMode = s.Option("self_illumination") ?? "off";
        // Halo 3's multiplayer Spartan armour glows through campaign Chief's illum map (another
        // texture layout): drawn, it lit the whole body white over its team colour (the invaders'
        // red). Its lights are small; left unlit.
        if (illumMode == "self_illum_times_diffuse" && mat.Name.StartsWith("mp_masterchief")) illumMode = "off";
        var illumMap = s.Texture("self_illum_map");
        var color = s.Float("self_illum_color") ?? Vector4.One;
        var intensity = (s.Float("self_illum_intensity") ?? Vector4.One).X;
        bool constantAlbedo = s.Option("albedo") == "constant_color";
        // A placeholder base (Halo 3's default 50% gray): the part is defined by its glow or reflection,
        // and the gray, lit and added, only washes it out to white in the mod's simpler lighting.
        bool placeholderBase = (s.Texture("base_map")?.Bitmap ?? "").EndsWith(@"default_bitmaps\bitmaps\gray_50_percent", StringComparison.OrdinalIgnoreCase);

        // Ammo counters and compasses: a frame-index overlay on the glow map.
        var frameOv = illumMap?.Overlays.FirstOrDefault(o => o.Type == "Frame Index");
        if (frameOv != null && illumMap.Bitmap is string fb && fb.StartsWith("bitm:"))
        {
            var input = Gen3Input(frameOv.Input);
            var frames = AddBitmapFrames(fb[5..]);
            if (frames.Count > 1 && input != Input.None)
            {
                mat.Frames = frames;
                mat.Diffuse = frames[0];
                mat.SelfIllum = -1;
                mat.Emissive = new Vector3(color.X, color.Y, color.Z) * Gen3Strength(intensity);
                if (input is Input.Ones or Input.Tens or Input.Hundreds)
                {
                    mat.Kind = 1;
                    mat.DigitInput = (byte)input;
                }
                else
                {
                    // Compass and other 0..1 inputs: frame = round(max * input) % frames.
                    mat.Kind = 5;
                    mat.CeInput = (byte)input;
                    mat.CeLimit = (byte)Math.Clamp(MathF.Round(frameOv.Max), 1, 255);
                    mat.CePlace = 0;
                }
                if (mat.Alpha == 0) mat.Alpha = 3; // a lit screen: add it
                Console.WriteLine($"  gen3 {mat.Name}: {(mat.Kind == 1 ? "digit" : "numeric")} counter <- {frameOv.Input} ({frames.Count} frames of {fb[5..]}), glow {mat.Emissive}");
                return true;
            }
        }

        byte mode = illumMode switch
        {
            "off" or "none" => 0,
            "meter" => 2,
            "plasma" or "palettized_plasma" => 3,
            "from_diffuse" or "self_illum_times_diffuse" => 4,
            "3_channel_self_illum" => 5,
            _ => 1, // simple, simple_with_alpha_mask, 3_channel, illum_detail, multilayer_additive, change_color...
        };
        // The texture the glow reads: the meter map, plasma's alpha mask, else the glow map.
        var glowTex = mode switch
        {
            2 => s.Texture("meter_map"),
            5 => s.Texture("self_illum_map") ?? illumMap,
            3 => s.Texture("alpha_mask_map") ?? illumMap,
            _ => illumMap,
        };
        // A pilot light (a flat quad shaped only by scrolling noise, its alpha mask a default grey
        // placeholder: the Plasma Repeater's) would draw as a solid white square without the noise:
        // skipped. Shaped meshes with such plasma (Needler and Beam Rifle luminous parts) stay.
        if (mode == 3 && glowTex?.Bitmap is string pb && pb.Contains("default_bitmaps", StringComparison.OrdinalIgnoreCase)
            && item.TagName.Contains("pilot", StringComparison.OrdinalIgnoreCase))
        {
            mat.Diffuse = -1;
            Console.WriteLine($"  gen3 {mat.Name}: plasma with a placeholder mask, not drawn");
            return true;
        }
        if (mode is 1 or 2 or 3 or 5 && glowTex?.Bitmap is string gb && gb.StartsWith("bitm:"))
        {
            mat.SelfIllum = AddBitmap(gb[5..]);
            mat.G3Xform = glowTex.Transform;
        }
        else if (mode is 1 or 2 or 3 or 5)
            mode = 0;

        if (mode == 3)
        {
            // Plasma: its three bands over the alpha mask (the two scrolling noise maps that pick
            // between them aren't drawn): medium plus half each of the wide and sharp bands. The
            // medium band alone is nearly black on Halo 3's sword (user: "H3 Energy Sword blade not
            // right"); wide (purple-blue) and sharp (cyan) are what shows.
            var med = s.Float("color_medium") ?? Vector4.One;
            var c = new Vector3(med.X * med.W, med.Y * med.W, med.Z * med.W);
            foreach (var band in new[] { "color_wide", "color_sharp" })
                if (s.Float(band) is Vector4 b) c += 0.5f * new Vector3(b.X * b.W, b.Y * b.W, b.Z * b.W);
            // Reach's palettized plasma takes its colours from a palette texture (the sword's blade
            // drew white without it): its average colour, times self_illum_color.
            if (illumMode == "palettized_plasma" && s.Texture("palette")?.Bitmap is string pal && pal.StartsWith("bitm:")
                && MeanColor(pal[5..]) is Vector3 pm)
            {
                var sc = s.Float("self_illum_color") ?? Vector4.One;
                c = pm * new Vector3(sc.X, sc.Y, sc.Z);
            }
            color = new Vector4(c, 1);
        }
        if (mode == 5)
        {
            // Three-channel glow: the map's red, green and blue each light their channel's colour
            // (x its alpha). Kept in the colour and the meter on / off slots.
            Vector3 Ch(string n) => s.Float(n) is Vector4 v ? new Vector3(v.X, v.Y, v.Z) * v.W : Vector3.Zero;
            color = new Vector4(Ch("channel_a"), 1);
            mat.G3On = Ch("channel_b");
            mat.G3Off = Ch("channel_c");
        }
        if (mode == 2)
        {
            var on = s.Float("meter_color_on") ?? Vector4.One;
            var off = s.Float("meter_color_off") ?? Vector4.Zero;
            mat.G3On = new Vector3(on.X, on.Y, on.Z);
            mat.G3Off = new Vector3(off.X, off.Y, off.Z);
            mat.G3Value = (s.Float("meter_value") ?? new Vector4(0.5f)).X;
        }
        mat.G3Mode = mode;
        mat.G3Color = new Vector3(color.X, color.Y, color.Z);
        mat.G3Strength = Gen3Strength(intensity);
        // Plasma glows keep their hue: the Needler's needle crystals (needler_luminous) summed to
        // (1.3, 0.4, 1.3) times its strength, every channel past full: drawn white (user, 2026-11-08:
        // "halo 3 needler has white needles on the model instead of pink"). Brightest channel at
        // most 1, strength at most 1.
        if (mode == 3)
        {
            float top = MathF.Max(mat.G3Color.X, MathF.Max(mat.G3Color.Y, mat.G3Color.Z));
            if (top > 1f) mat.G3Color /= top;
            mat.G3Strength = MathF.Min(mat.G3Strength, 1f);
        }
        // A blade's activation sweep (Reach's sword) only shows while it turns on, which the mod
        // doesn't play; drawn all the time it washed the blade out white.
        bool activation = item.TagName.EndsWith("_activation", StringComparison.OrdinalIgnoreCase);
        if (activation) mat.G3Strength = 0;
        // Halo 3's albedo is base x detail x albedo_color (albedo.hlsli): keep the tint (the Needler's
        // pink and blue crystal parts are a lavender-tinted base).
        if (!constantAlbedo && s.Float("albedo_color") is Vector4 ac)
            mat.G3Albedo = new Vector3(ac.X, ac.Y, ac.Z);
        // A plasma-lit surface takes its colour from the glow (Halo 3's Needler needles are opaque
        // crystals over a white mask texture, needler_luminous_3: the glow on top of white read white;
        // user, 2026-11-08: "halo 3 needler has white needles on the model instead of pink").
        if (mode == 3)
        {
            float top = MathF.Max(color.X, MathF.Max(color.Y, color.Z));
            if (top > 1e-4f)
            {
                var tint = new Vector3(color.X, color.Y, color.Z) / top;
                mat.G3Albedo = mat.G3Albedo * tint;
            }
        }

        // Overlays on the parameters the mod draws (routing table, Gen3Shaders.cs): targets 0 meter
        // value, 1 glow colour, 2 glow strength, 3 meter on colour, 4 meter off colour, 5 albedo tint.
        foreach (var o in s.Overlays.Where(o => o.Type is "Value" or "Color"))
        {
            byte target = o.Parameter switch
            {
                "meter_value" => 0,
                "self_illum_color" => 1,
                // Halo 3's plasma bands are mixed above; their overlays (stowed: off in hand) aren't.
                "color_medium" when mode == 3 && s.Float("color_wide") == null => 1,
                // Three-channel glow: channel a's colour and brightness (the Reach sword's hilt
                // lights up with blade_activate).
                "channel_a" when mode == 5 => 6,
                "self_illum_intensity" => 2,
                "meter_color_on" => 3,
                "meter_color_off" => 4,
                "albedo_color" => 5,
                _ => 255,
            };
            if (target == 255) continue; // specular, environment, other plasma bands: not drawn by the mod
            if (activation && target == 2) continue;
            var input = Gen3Input(o.Input);
            if (target == 6)
            {
                // channel_a's alpha (its brightness), baked: the colour times the overlay's value.
                var ca = s.Float("channel_a") ?? Vector4.One;
                var av = EvalGen3(o.Function, Gen3Baked(o.Input));
                float alpha = o.Type == "Value" ? av.X : av.W;
                color = new Vector4(ca.X * alpha, ca.Y * alpha, ca.Z * alpha, 1);
                mat.G3Color = new Vector3(color.X, color.Y, color.Z);
                continue;
            }
            Vector4 Sample(float x)
            {
                var v = EvalGen3(o.Function, x);
                return target == 2 ? new Vector4(Gen3Strength(v.X), 0, 0, 0) : v;
            }
            if (input == Input.None)
            {
                var v = Sample(Gen3Baked(o.Input));
                if (target == 0) mat.G3Value = v.X;
                else if (target == 1) mat.G3Color = new Vector3(v.X, v.Y, v.Z);
                else if (target == 3) mat.G3On = new Vector3(v.X, v.Y, v.Z);
                else if (target == 4) mat.G3Off = new Vector3(v.X, v.Y, v.Z);
                else if (target == 5) mat.G3Albedo = new Vector3(v.X, v.Y, v.Z);
                else mat.G3Strength = v.X;
                continue;
            }
            var table = new Vector4[TableSize];
            for (int i = 0; i < TableSize; i++) table[i] = Sample(i / (float)(TableSize - 1));
            mat.Animated.Add((target, (byte)input, table));
        }

        // Additive mirror glass with no glow (the Needler's needles): the mod's environment glass, the
        // cube map's reflection tinted by env_tint_color.
        if (mode == 0 && mat.Alpha == 3 && s.Option("environment_mapping") is "per_pixel" or "custom_map" &&
            s.Texture("environment_map")?.Bitmap is string eb && eb.StartsWith("bitm:") && mat.Diffuse >= 0)
        {
            var tint = s.Float("env_tint_color") ?? Vector4.One;
            mat.Kind = 4;
            mat.EnvMap = AddBitmap(eb[5..]);
            // The mod's glass adds its reflection at 1.8x (made for Halo CE's dim cube maps); Halo 3's
            // mirror_surface is bright, so a quarter of the tint keeps the needles' own glow showing.
            mat.EnvPerp = mat.EnvParallel = new Vector3(tint.X, tint.Y, tint.Z) * 0.25f;
            if (placeholderBase)
            {
                try { mat.Diffuse = AddBitmap(@"shaders\default_bitmaps\bitmaps\color_black"); }
                catch (Exception e) { Console.WriteLine($"  gen3 {mat.Name}: no black base ({e.Message})"); }
            }
            Console.WriteLine($"  gen3 {mat.Name}: additive glass reflecting {eb[5..]}, tint {mat.EnvPerp}");
            return true;
        }

        // Glow-only parts (constant albedo: blades, needles, screens; or a see-through glowing part on
        // a placeholder base, like the Needler's needles) are drawn with their glow map. The
        // see-through ones stay alpha-blended as in Halo 3: added instead, the Needler's pink needles
        // over Elden Ring's bright snow and sky summed to white (user, 2026-11-08: "halo 3 needler has
        // white needles on the model instead of pink").
        bool seeThroughGlow = placeholderBase && mat.Alpha == 2 && mode != 0 && mat.SelfIllum >= 0;
        if ((constantAlbedo || mat.Diffuse < 0 || (placeholderBase && mat.Alpha == 3) || seeThroughGlow) && mat.SelfIllum >= 0)
        {
            mat.Diffuse = mat.SelfIllum;
            if (mat.Alpha == 0) mat.Alpha = 3;
        }
        mat.Kind = 8; // every gen-3 material carries its albedo tint (and glow, when it has one)
        Console.WriteLine($"  gen3 {mat.Name}: {blend}, glow {illumMode}" +
                          (mode != 0 ? $" x {mat.G3Color} strength {mat.G3Strength:0.##}" : "") +
                          (mode == 2 ? $", meter on {mat.G3On} off {mat.G3Off} value {mat.G3Value:0.##}" : "") +
                          (mat.G3Albedo != Vector3.One ? $", albedo tint {mat.G3Albedo}" : "") +
                          string.Concat(mat.Animated.Select(a => $", animated target {a.target} <- {(Input)a.input}")));
        return true;
    }
}
