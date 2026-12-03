using System.Numerics;
using System.Text.Json.Nodes;
using Reclaimer.Geometry;

namespace H2Convert;

/// <summary>
/// Halo 4's surfaces (user, 2026-11-13: "halo 4 still looks pretty low poly and the gun textures
/// arent right"). Halo 4 draws its guns with a normal map (all the bevels and panel lines: without
/// it a gun looks low-poly), a control map (specular, gloss and reflection in red, green and blue:
/// "SpGlRf") and, for the reflective shaders, the gun's own reflection cube (the Covenant Carbine's
/// purple-teal sheen is its cube, not its colour map). The mod drew the colour map alone. This
/// records them on the material (Mat.Surface...) for the renderer's surface shading.
///
/// The material's float constants are unnamed in the tags (the material shader's parameter list
/// doesn't decode); H4MAT_SURVEY=1 logs every material's shader and constants. Read so far
/// (srf_char_blinn_reflection, the Carbine): c1 = specular colour (rgb) and power (w, 15), c3 =
/// reflection colour (rgb, teal) and intensity (w, 1.5).
/// </summary>
internal static partial class Viewmodel
{
    static void H4Surface(Mat mat, Material m)
    {
        string shaderType = "";
        var fc = new List<Vector4>();
        try
        {
            if (!string.IsNullOrEmpty(mat.Shader) && dumper.Dump(ModelExport.FindTag(cache, "mat ", mat.Shader)) is JsonObject j)
            {
                shaderType = j["Material Shader"]?.ToString() ?? "";
                if (j["Postprocess Definition"] is JsonArray pp && pp.OfType<JsonObject>().FirstOrDefault()?["Float Constants"] is JsonArray fcs)
                    foreach (var c in fcs.OfType<JsonObject>())
                        fc.Add(new Vector4(Cf(c["Constant a"]), Cf(c["Constant b"]), Cf(c["Constant c"]), Cf(c["Constant d"])));
            }
        }
        catch (Exception e) { Console.WriteLine($"  h4 surface {mat.Name}: material not read ({e.Message})"); }
        string Leaf(string s) => s[(s.LastIndexOfAny(new[] { (char)92, ':' }) + 1)..];
        var shader = Leaf(shaderType);
        foreach (var tm in m.TextureMappings)
        {
            if (tm.Texture == null) continue;
            var name = (tm.Texture.Name ?? "").ToLowerInvariant();
            if (name.Contains(@"default_bitmaps")) continue; // the engine's placeholders (flat normal, grey spec)
            if (tm.Usage == "specular" && mat.SurfControl < 0) mat.SurfControl = AddTexture(tm.Texture);
            else if (tm.Usage == "reflection_cube" && mat.SurfCube < 0) mat.SurfCube = AddTexture(tm.Texture);
        }
        if (Environment.GetEnvironmentVariable("H4MAT_SURVEY") != null)
            Console.WriteLine($"  h4mat {mat.Name}: {shader} normal {(mat.Normal >= 0 ? "yes" : "no")} control {(mat.SurfControl >= 0 ? "yes" : "no")} cube {(mat.SurfCube >= 0 ? "yes" : "no")} | " +
                              string.Join(" | ", fc.Select(v => $"{v.X:0.###} {v.Y:0.###} {v.Z:0.###} {v.W:0.###}")));
        // Nothing to shade beyond the colour map: leave it as it was.
        if (mat.Normal < 0 && mat.SurfControl < 0) return;
        mat.Surface = true;
        static bool Colour(Vector4 v) => v.X >= 0 && v.Y >= 0 && v.Z >= 0 && Math.Max(v.X, Math.Max(v.Y, v.Z)) is > 0.01f and <= 1.001f;
        static Vector4 Unit(Vector4 v) { float k = Math.Max(v.X, Math.Max(v.Y, v.Z)); return k > 0 ? new Vector4(v.X / k, v.Y / k, v.Z / k, v.W) : v; }
        // Specular: the control map's red, in the specular colour; gloss (green) runs the power around
        // the material's. Every Blinn material keeps its specular colour and power in c1 (BR 0.66 0.66
        // 0.8 x 17, AR 0.54 0.63 1 x 20, Carbine 0.76 0.76 0.66 x 15).
        mat.SurfSpec = new Vector4(1, 1, 1, 1);
        mat.SurfPower = new Vector2(8, 48);
        bool blinn = shader.Contains("blinn") || shader.Contains("specdetail");
        if (blinn && fc.Count >= 2 && Colour(fc[1]) && fc[1].W > 1)
        {
            mat.SurfSpec = new Vector4(fc[1].X, fc[1].Y, fc[1].Z, 1);
            mat.SurfPower = new Vector2(Math.Max(3, fc[1].W * 0.35f), Math.Max(8, fc[1].W * 2.5f));
        }
        // Albedo tint: c0 of the plain (not self-lit) Blinn materials, a grey (Carbine 0.58, Magnum 0.71;
        // the self-lit ones keep their glow colour there).
        if (shader.Contains("blinn") && !shader.Contains("selfillum") && fc.Count >= 1 && Colour(fc[0]) && Math.Abs(fc[0].X - fc[0].Y) < 0.05f && Math.Abs(fc[0].Y - fc[0].Z) < 0.05f)
            mat.SurfAlbedo = new Vector4(fc[0].X, fc[0].Y, fc[0].Z, 1);
        // Reflection, masked by the control map's blue: the material's own cube (Covenant and Forerunner
        // guns) in its reflection colour (c3), or the renderer's sky-over-ground stand-in.
        var rt = fc.Count >= 4 && Colour(fc[3]) ? Unit(fc[3]) : new Vector4(1, 1, 1, 0);
        mat.SurfReflect = shader.Contains("reflection") || shader.Contains("specdetail")
            ? new Vector4(rt.X, rt.Y, rt.Z, mat.SurfCube >= 0 ? 0.7f : 0.35f)
            : new Vector4(1, 1, 1, 0.15f);
        // Covenant shells (srf_char_cov_specdetail, _selfillum), read from the shaders' own compiled
        // passes (disassembled from the map's material shader bank, 2026-11-13): the albedo pass tints
        // the pearl colour map with three colours by the angle of view, screened, where the control
        // map's alpha says (c1: facing, its w the exponent of N.V; c2: mid; c3: edge; exponents of
        // 1 - N.V); the lighting pass has diffuse intensity c4.x, specular colour c4.yzw x c5.x / pi,
        // specular power 1 / lerp(c5.y, c5.z, 1 - gloss), mixed toward the albedo by c5.w, and the cube
        // in c6.rgb (saturation c6.w) x (1 - N.V)^c3.w.
        if (shader.StartsWith("srf_char_cov_") && fc.Count >= 7)
        {
            mat.SurfLayers = new[] { fc[1], fc[2], fc[3] };
            mat.SurfAlbedo = new Vector4(fc[0].X * fc[4].X, fc[0].Y * fc[4].X, fc[0].Z * fc[4].X, 1);
            float si = Math.Min(3f, fc[5].X / MathF.PI) * (1 - 0.5f * Math.Clamp(fc[5].W, 0, 1)) / 1.6f;
            mat.SurfSpec = new Vector4(fc[4].Y * si, fc[4].Z * si, fc[4].W * si, 1);
            mat.SurfPower = new Vector2(Math.Clamp(1 / Math.Max(1e-4f, fc[5].Z), 2, 256), Math.Clamp(1 / Math.Max(1e-4f, fc[5].Y), 2, 256));
            mat.SurfReflect = new Vector4(fc[6].X, fc[6].Y, fc[6].Z, mat.SurfCube >= 0 ? 1f : 0.5f);
            Console.WriteLine($"  {mat.Name}: Covenant layers {fc[1]} {fc[2]} {fc[3]}");
        }
    }

    static float Cf(JsonNode n) => n != null && float.TryParse(n.ToString(), System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out var f) ? f : 0;
}
