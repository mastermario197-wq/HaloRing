using System.IO;
using System.Text;
using System.Text.Json.Nodes;

namespace H2Convert;

/// <summary>
/// Halo 4's scopes: the "&lt;gun&gt;_scope" screen beside each gun's HUD screen (the Battle Rifle's
/// battle_rifle_scope, the Carbine's carbine_scope, ...), shown while zoomed. They are polyart only:
/// vector shapes (paas) with a tint, an opacity and a blend mode per widget (user, 2026-11-13: "zooming
/// in with battle rifle is wrong", "carbine wrong ... zoom in, same with beam rifle", "binary rifle wrong
/// zoom in", "sniper crosshair is wrong").
///
/// A paas holds its shapes behind two interop pointers (vertices, indices): a header with the data's
/// size (u32 at 0) and the data's address (at 12; pointers count 4-byte units, so the data ends where
/// the header starts). Vertices are 4 halves: x, y in pixels from the screen centre (y up), z (about
/// -0.4), and an alpha (1 inside, 0 on the antialiasing fringe). The indices are one triangle strip,
/// joined by repeated vertices. Each shape is seen by the paas's camera (horizontal field of view 45
/// at z -1507: about 1.03 px per unit on the 1280 x 720 screen).
///
/// The scope is drawn into two pictures (the shading and vignettes, which are smooth, small; the wires
/// and text sharp, at 1.5 x for 1080p) and added to the gun's block as "img" widgets with zoom=1, under
/// the reticle. Blend mode 1 adds; the rest blend.
/// </summary>
internal static partial class HudH4
{
    const double ScopeSharp = 1.5, ScopeSoft = 0.25;
    /// Halo 4 draws its scopes around its own crosshair height, 435 of 720 (the BR's inner wire, the
    /// DMR's iris and the Sniper's kill box all centre there): lifted to the screen's middle, then drawn
    /// at the mod's crosshair (ret=1) so the reticle sits in the scope's centre (user, 2026-11-13: "same
    /// with all of halo 4s scopes.. can we move the scope graphic up just a bbit so that it centers?").
    const double ScopeLift = 75;

    /// The scope screen beside a gun's HUD screen ("ui\hud\weapons\human\br\battle_rifle" ->
    /// "ui\hud\weapons\human\br\battle_rifle_scope"), if there is one.
    static string ScopeScreenFor(Reclaimer.Blam.Common.ICacheFile cache, string screen)
    {
        var dir = screen[..(screen.LastIndexOf((char)92) + 1)];
        return cache.TagIndex.Where(t => t.ClassCode == "cusc" && t.TagName.StartsWith(dir, StringComparison.OrdinalIgnoreCase)
                                         && t.TagName.EndsWith("_scope", StringComparison.OrdinalIgnoreCase)
                                         && t.TagName.IndexOf((char)92, dir.Length) < 0)
            .Select(t => t.TagName).OrderBy(n => n.Length).FirstOrDefault();
    }

    sealed class PolyLayer
    {
        public string Name;
        public List<(double x, double y, double a)[]> Tris = new();
        public double R, G, B, A;
        public bool Add, Soft;
        public double MinX = double.MaxValue, MinY = double.MaxValue, MaxX = double.MinValue, MaxY = double.MinValue;
    }

    /// The scope's widgets: lines for the gun's block, pictures into the pack. Returns how many.
    static int Scope(StringBuilder hud, string block, string scopeTag, Func<string, string, JsonObject> dump, Func<uint, int, byte[]> peek, Runtime.HudPack pack,
                     Reclaimer.Blam.Common.ICacheFile cache, Dictionary<string, string> glyphs)
    {
        var comps = Screen(dump, scopeTag);
        var layers = new List<PolyLayer>();
        foreach (var p in Flatten(comps).Where(p => p.C.Type == "polyart_widget"))
        {
            var reference = RefOf(p.C.P.GetValueOrDefault("polyart_reference"));
            if (reference.Length == 0 || p.Op <= 0.004) continue;
            // Target indicators Halo 4 lights only on a target (the Carbine's enemy and headshot glyphs).
            if (p.C.Name.Contains("enemy", StringComparison.OrdinalIgnoreCase) || p.C.Name.Contains("headshot", StringComparison.OrdinalIgnoreCase)
                || p.C.Name.Contains("friend", StringComparison.OrdinalIgnoreCase)) continue;
            var paas = dump("paas", reference);
            if (paas == null) continue;
            var vtype = Str(paas["Polyart Vertex Type"]);
            if (!vtype.StartsWith("Position (0)")) { Console.WriteLine($"  scope {block}: {p.C.Name}: vertex type {vtype} not read"); continue; }
            byte[] Interop(string field)
            {
                if (!uint.TryParse(Str(paas[field]), out var ptr) || ptr == 0) return null;
                var head = peek(ptr, 16);
                int size = BitConverter.ToInt32(head, 0);
                uint data = BitConverter.ToUInt32(head, 12);
                return size > 0 && size < 16_000_000 ? peek(data, size) : null;
            }
            var vb = Interop("Vertex Polyart Interop Pointer");
            var ib = Interop("Index Polyart Interop Pointer");
            if (vb == null || ib == null) continue;
            var place = (paas["Placement Data"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault();
            double hfov = Num(place?["Horizontal Field of View"], 45);
            double camZ = (place?["Camera Position"] as JsonArray)?.Count == 3 ? Num(place["Camera Position"][2], -1507) : -1507;
            double focal = 640 / Math.Tan(hfov * Math.PI / 360);
            // Its size times its scale (the Sniper's screen tint: 1280 x 720 at -160, -90, scale 1.25).
            double sc = Num(p.C.P.GetValueOrDefault("scale"), 1);
            double w = Num(p.C.P.GetValueOrDefault("width"), 1280) * sc, h = Num(p.C.P.GetValueOrDefault("height"), 720) * sc;
            double cx = p.X + w * 0.5, cy = p.Y + h * 0.5, kx = w / 1280, ky = h / 720;
            int nv = vb.Length / 8;
            var pts = new (double x, double y, double a)[nv];
            for (int i = 0; i < nv; i++)
            {
                double x = (double)BitConverter.ToHalf(vb, i * 8), y = (double)BitConverter.ToHalf(vb, i * 8 + 2);
                double z = (double)BitConverter.ToHalf(vb, i * 8 + 4), a = (double)BitConverter.ToHalf(vb, i * 8 + 6);
                double s = focal / Math.Max(1, z - camZ);
                pts[i] = (cx + x * s * kx, cy - y * s * ky - ScopeLift, Math.Clamp(a, 0, 1));
            }
            var tint = p.Tint ?? new double[] { 1, 1, 1, 1 };
            var layer = new PolyLayer
            {
                Name = p.C.Name, A = Math.Clamp(p.Op * tint[0], 0, 1), R = tint[1], G = tint[2], B = tint[3],
                Add = Num(p.C.P.GetValueOrDefault("alpha_blend_mode")) == 1,
                Soft = p.C.Name.Contains("shade", StringComparison.OrdinalIgnoreCase) || p.C.Name.Contains("vignette", StringComparison.OrdinalIgnoreCase)
                       || p.C.Name.Contains("horizon", StringComparison.OrdinalIgnoreCase) || p.C.Name.Contains("tint", StringComparison.OrdinalIgnoreCase),
            };
            int ni = ib.Length / 2;
            var idx = new int[ni];
            for (int i = 0; i < ni; i++) idx[i] = BitConverter.ToUInt16(ib, i * 2);
            for (int i = 0; i + 2 < ni; i++)
            {
                int a0 = idx[i], a1 = idx[i + 1], a2 = idx[i + 2];
                if (a0 == a1 || a1 == a2 || a0 == a2 || a0 >= nv || a1 >= nv || a2 >= nv) continue;
                var t = new[] { pts[a0], pts[a1], pts[a2] };
                layer.Tris.Add(t);
                foreach (var q in t)
                {
                    layer.MinX = Math.Min(layer.MinX, q.x); layer.MaxX = Math.Max(layer.MaxX, q.x);
                    layer.MinY = Math.Min(layer.MinY, q.y); layer.MaxY = Math.Max(layer.MaxY, q.y);
                }
            }
            // Flat masks far bigger than the screen (the frames around a scope's window) are smooth too.
            if ((layer.MaxX - layer.MinX) * (layer.MaxY - layer.MinY) > 3 * 1280 * 720) layer.Soft = true;
            if (layer.Tris.Count > 0) layers.Add(layer);
            if (Environment.GetEnvironmentVariable("H4SCOPE_LOG") != null)
                Console.WriteLine($"    {block} {p.C.Name}: mode {Num(p.C.P.GetValueOrDefault("alpha_blend_mode"), -1)} op {F(layer.A)} rgb {F(layer.R)} {F(layer.G)} {F(layer.B)} " +
                                  $"box {F(layer.MinX)},{F(layer.MinY)}..{F(layer.MaxX)},{F(layer.MaxY)} widget {F(p.X)},{F(p.Y)} {F(w)}x{F(h)} cam {F(camZ)} fov {F(hfov)}");
        }
        int n = 0;
        foreach (var soft in new[] { true, false })
        {
            var group = layers.Where(l => l.Soft == soft).ToList();
            if (group.Count == 0) continue;
            // The pictures follow the crosshair (ret=1: Halo 2's crosshair sits below the centre, and the
            // scope's middle has to be on it; user, 2026-11-13: "halo 4 dmr zoom in seems a little low
            // (crosshair isnt in the middle)"): 120 px more above and below so a shifted vignette still
            // covers the screen.
            const double Margin = 120;
            double x0 = Math.Max(0, Math.Floor(group.Min(l => l.MinX))), y0 = Math.Max(-Margin, Math.Floor(group.Min(l => l.MinY)));
            double x1 = Math.Min(1280, Math.Ceiling(group.Max(l => l.MaxX))), y1 = Math.Min(720 + Margin, Math.Ceiling(group.Max(l => l.MaxY)));
            // Sharp art at 1.5 x (1080p) when it's small; filling the screen, at 720p (a 1080p picture
            // each was 8 MB: 110 MB for the twelve scopes).
            double k = soft ? ScopeSoft : (x1 - x0) * (y1 - y0) <= 0.45 * 1280 * 720 ? ScopeSharp : 1;
            int pw = (int)Math.Ceiling((x1 - x0) * k), ph = (int)Math.Ceiling((y1 - y0) * k);
            if (pw <= 0 || ph <= 0) continue;
            var rgba = Composite(group, x0, y0, k, pw, ph);
            var name = $"h4_scope_{block}_{(soft ? "soft" : "sharp")}";
            pack.AddRgba(name, pw, ph, rgba);
            hud.AppendLine($"h4w {block} img {name} x={F(x0)} y={F(y0)} w={F(x1 - x0)} h={F(y1 - y0)} sc=1 px=0 py=0 rot=0 fx=0 fy=0 op=1 col=FFFFFFFF ret=1 zoom=1 just=0 size=16 img={name} arg=-");
            Console.WriteLine($"  scope {block}: {(soft ? "soft" : "sharp")} {string.Join(", ", group.Select(l => l.Name.Replace("polyart_", "")))}: {pw} x {ph} px at {F(x0)},{F(y0)}");
            if (Environment.GetEnvironmentVariable("H4SCOPE_PNG") is string dir && dir.Length > 0)
            {
                Directory.CreateDirectory(dir);
                using var bmp = new System.Drawing.Bitmap(pw, ph, System.Drawing.Imaging.PixelFormat.Format32bppArgb);
                var bd = bmp.LockBits(new System.Drawing.Rectangle(0, 0, pw, ph), System.Drawing.Imaging.ImageLockMode.WriteOnly, bmp.PixelFormat);
                var bgra = new byte[rgba.Length];
                // Premultiplied: shown over a grey-green backdrop.
                byte Over(byte v, byte a, int bg) => (byte)Math.Min(255, v + bg * (255 - a) / 255);
                for (int i = 0; i < rgba.Length; i += 4) { bgra[i] = Over(rgba[i + 2], rgba[i + 3], 0x60); bgra[i + 1] = Over(rgba[i + 1], rgba[i + 3], 0x7f); bgra[i + 2] = Over(rgba[i], rgba[i + 3], 0x6a); bgra[i + 3] = 255; }
                System.Runtime.InteropServices.Marshal.Copy(bgra, 0, bd.Scan0, bgra.Length);
                bmp.UnlockBits(bd);
                bmp.Save(Path.Combine(dir, name + ".png"));
            }
            n++;
        }
        // The scope's bitmaps and text (the Sniper's elevation bars, its zoom readout), zoomed only.
        var rest = new StringBuilder();
        Emit(rest, block, comps, cache, pack, glyphs, name => !name.StartsWith("polyart", StringComparison.OrdinalIgnoreCase));
        foreach (var raw in rest.ToString().Split((char)10, StringSplitOptions.RemoveEmptyEntries))
        {
            var line = raw.TrimEnd((char)13);
            // Lifted with the art (the DMR's hex brackets, the Sniper's readouts).
            line = System.Text.RegularExpressions.Regex.Replace(line, " y=(-?[0-9.]+) ",
                mm => $" y={F(double.Parse(mm.Groups[1].Value, System.Globalization.CultureInfo.InvariantCulture) - ScopeLift)} ");
            // Strips Halo 4 clips to a window (the Sniper's 2000 px elevation bars): the mod's HUD
            // doesn't clip, so they'd run down the screen.
            var hm = System.Text.RegularExpressions.Regex.Match(line, " h=([0-9.]+) ");
            if (hm.Success && double.Parse(hm.Groups[1].Value, System.Globalization.CultureInfo.InvariantCulture) > 900) continue;
            hud.AppendLine(line.Replace(" zoom=-1 ", " zoom=1 ").Replace(" zoom=0 ", " zoom=1 ").Replace(" ret=0 ", " ret=1 "));
            n++;
        }
        return n;
    }

    /// The layers drawn into one picture: each layer's coverage (its triangles' interpolated alpha, the
    /// largest where they overlap), then over the picture in its colour, or added (blend mode 1).
    /// Premultiplied (the HUD draws it so: hudh4.rs), so added light stays added.
    static byte[] Composite(List<PolyLayer> group, double x0, double y0, double k, int pw, int ph)
    {
        var c = new float[pw * ph * 3];
        var add = new float[pw * ph * 3];
        var al = new float[pw * ph];
        var cov = new float[pw * ph];
        foreach (var l in group)
        {
            Array.Clear(cov);
            foreach (var t in l.Tris)
            {
                double ax = (t[0].x - x0) * k, ay = (t[0].y - y0) * k, bx = (t[1].x - x0) * k, by = (t[1].y - y0) * k, cx = (t[2].x - x0) * k, cy = (t[2].y - y0) * k;
                double area = (bx - ax) * (cy - ay) - (cx - ax) * (by - ay);
                if (Math.Abs(area) < 1e-9) continue;
                int minx = Math.Max(0, (int)Math.Floor(Math.Min(ax, Math.Min(bx, cx)))), maxx = Math.Min(pw - 1, (int)Math.Ceiling(Math.Max(ax, Math.Max(bx, cx))));
                int miny = Math.Max(0, (int)Math.Floor(Math.Min(ay, Math.Min(by, cy)))), maxy = Math.Min(ph - 1, (int)Math.Ceiling(Math.Max(ay, Math.Max(by, cy))));
                for (int y = miny; y <= maxy; y++)
                    for (int x = minx; x <= maxx; x++)
                    {
                        double px = x + 0.5, py = y + 0.5;
                        double w0 = ((bx - px) * (cy - py) - (cx - px) * (by - py)) / area;
                        double w1 = ((cx - px) * (ay - py) - (ax - px) * (cy - py)) / area;
                        double w2 = 1 - w0 - w1;
                        if (w0 < -1e-6 || w1 < -1e-6 || w2 < -1e-6) continue;
                        float a = (float)(w0 * t[0].a + w1 * t[1].a + w2 * t[2].a);
                        int i = y * pw + x;
                        if (a > cov[i]) cov[i] = a;
                    }
            }
            float r = (float)l.R, g = (float)l.G, b = (float)l.B, op = (float)l.A;
            for (int i = 0; i < cov.Length; i++)
            {
                float a = cov[i] * op;
                if (a <= 0) continue;
                if (l.Add)
                {
                    add[i * 3] += r * a; add[i * 3 + 1] += g * a; add[i * 3 + 2] += b * a;
                }
                else
                {
                    c[i * 3] = r * a + c[i * 3] * (1 - a); c[i * 3 + 1] = g * a + c[i * 3 + 1] * (1 - a); c[i * 3 + 2] = b * a + c[i * 3 + 2] * (1 - a);
                    add[i * 3] *= 1 - a; add[i * 3 + 1] *= 1 - a; add[i * 3 + 2] *= 1 - a;
                    al[i] = a + al[i] * (1 - a);
                }
            }
        }
        var outp = new byte[pw * ph * 4];
        for (int i = 0; i < al.Length; i++)
        {
            float pr = c[i * 3] + add[i * 3], pg = c[i * 3 + 1] + add[i * 3 + 1], pb = c[i * 3 + 2] + add[i * 3 + 2];
            outp[i * 4] = (byte)Math.Round(Math.Clamp(pr, 0, 1) * 255);
            outp[i * 4 + 1] = (byte)Math.Round(Math.Clamp(pg, 0, 1) * 255);
            outp[i * 4 + 2] = (byte)Math.Round(Math.Clamp(pb, 0, 1) * 255);
            outp[i * 4 + 3] = (byte)Math.Round(Math.Clamp(al[i], 0, 1) * 255);
        }
        return outp;
    }
}
