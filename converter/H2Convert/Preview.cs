using System.Drawing;
using System.Drawing.Imaging;
using System.Numerics;

namespace H2Convert;

/// <summary>
/// Tiny software rasteriser: renders exported triangles from three views (side, front, three-quarter)
/// with texture and simple lighting, so a converted model can be checked as a picture.
/// </summary>
internal static class Preview
{
    const int Cell = 512;

    public static void Render(List<(Vector3 a, Vector3 b, Vector3 c, Vector2 ta, Vector2 tb, Vector2 tc, int matId)> tris,
                              Dictionary<int, Bitmap> textures, string path)
    {
        if (tris.Count == 0) return;
        var views = new (string name, Matrix4x4 rot)[]
        {
            ("left side", Matrix4x4.CreateRotationY(MathF.PI / 2)),
            ("front", Matrix4x4.CreateRotationY(MathF.PI)),
            ("3/4", Matrix4x4.CreateRotationY(MathF.PI * 0.75f) * Matrix4x4.CreateRotationX(-0.45f)),
        };

        // Texture pixels, read once.
        var texPixels = new Dictionary<int, (int w, int h, int[] px)>();
        foreach (var (id, bmp) in textures)
        {
            var data = bmp.LockBits(new Rectangle(0, 0, bmp.Width, bmp.Height), ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb);
            var px = new int[bmp.Width * bmp.Height];
            System.Runtime.InteropServices.Marshal.Copy(data.Scan0, px, 0, px.Length);
            bmp.UnlockBits(data);
            texPixels[id] = (bmp.Width, bmp.Height, px);
        }

        var outPx = new int[Cell * views.Length * Cell];
        Array.Fill(outPx, unchecked((int)0xFF2A2F3A));
        var light = Vector3.Normalize(new Vector3(0.4f, 0.8f, -0.6f));

        for (int vi = 0; vi < views.Length; vi++)
        {
            var rot = views[vi].rot;
            var pts = tris.Select(t => (Vector3.Transform(t.a, rot), Vector3.Transform(t.b, rot), Vector3.Transform(t.c, rot))).ToList();
            Vector3 mn = new(float.MaxValue), mx = new(float.MinValue);
            foreach (var (a, b, c) in pts) { mn = Vector3.Min(mn, Vector3.Min(a, Vector3.Min(b, c))); mx = Vector3.Max(mx, Vector3.Max(a, Vector3.Max(b, c))); }
            var size = Math.Max(mx.X - mn.X, mx.Y - mn.Y);
            var scale = (Cell * 0.9f) / Math.Max(size, 1e-6f);
            var centre = (mn + mx) / 2;
            var z = new float[Cell * Cell];
            Array.Fill(z, float.MaxValue);

            for (int i = 0; i < tris.Count; i++)
            {
                var (a, b, c) = pts[i];
                Vector2 P(Vector3 v) => new((v.X - centre.X) * scale + Cell / 2f, Cell / 2f - (v.Y - centre.Y) * scale);
                var pa = P(a); var pb = P(b); var pc = P(c);
                var n = Vector3.Cross(b - a, c - a);
                if (n.LengthSquared() < 1e-20f) continue;
                n = Vector3.Normalize(n);
                var shade = 0.35f + 0.65f * Math.Abs(Vector3.Dot(n, light));
                var tri = tris[i];
                texPixels.TryGetValue(tri.matId, out var tex);

                int x0 = (int)Math.Max(0, Math.Floor(Math.Min(pa.X, Math.Min(pb.X, pc.X))));
                int x1 = (int)Math.Min(Cell - 1, Math.Ceiling(Math.Max(pa.X, Math.Max(pb.X, pc.X))));
                int y0 = (int)Math.Max(0, Math.Floor(Math.Min(pa.Y, Math.Min(pb.Y, pc.Y))));
                int y1 = (int)Math.Min(Cell - 1, Math.Ceiling(Math.Max(pa.Y, Math.Max(pb.Y, pc.Y))));
                float area = (pb.X - pa.X) * (pc.Y - pa.Y) - (pb.Y - pa.Y) * (pc.X - pa.X);
                if (Math.Abs(area) < 1e-6f) continue;
                for (int y = y0; y <= y1; y++)
                    for (int x = x0; x <= x1; x++)
                    {
                        float px = x + 0.5f, py = y + 0.5f;
                        float w0 = ((pb.X - px) * (pc.Y - py) - (pb.Y - py) * (pc.X - px)) / area;
                        float w1 = ((pc.X - px) * (pa.Y - py) - (pc.Y - py) * (pa.X - px)) / area;
                        float w2 = 1 - w0 - w1;
                        if (w0 < 0 || w1 < 0 || w2 < 0) continue;
                        float depth = -(w0 * a.Z + w1 * b.Z + w2 * c.Z);
                        int zi = y * Cell + x;
                        if (depth >= z[zi]) continue;
                        z[zi] = depth;
                        int r = 190, g = 190, bl = 190;
                        if (tex.px != null)
                        {
                            var uv = tri.ta * w0 + tri.tb * w1 + tri.tc * w2;
                            float u = uv.X - MathF.Floor(uv.X), v = uv.Y - MathF.Floor(uv.Y);
                            int tx = Math.Clamp((int)(u * tex.w), 0, tex.w - 1), ty = Math.Clamp((int)(v * tex.h), 0, tex.h - 1);
                            int c0 = tex.px[ty * tex.w + tx];
                            r = (c0 >> 16) & 255; g = (c0 >> 8) & 255; bl = c0 & 255;
                        }
                        r = (int)(r * shade); g = (int)(g * shade); bl = (int)(bl * shade);
                        outPx[y * Cell * views.Length + vi * Cell + x] = unchecked((int)0xFF000000) | (r << 16) | (g << 8) | bl;
                    }
            }
        }

        using var bmpOut = new Bitmap(Cell * views.Length, Cell, PixelFormat.Format32bppArgb);
        var od = bmpOut.LockBits(new Rectangle(0, 0, bmpOut.Width, bmpOut.Height), ImageLockMode.WriteOnly, PixelFormat.Format32bppArgb);
        System.Runtime.InteropServices.Marshal.Copy(outPx, 0, od.Scan0, outPx.Length);
        bmpOut.UnlockBits(od);
        using (var gfx = Graphics.FromImage(bmpOut))
        using (var font = new Font("Segoe UI", 12))
            for (int vi = 0; vi < views.Length; vi++)
                gfx.DrawString(views[vi].name, font, Brushes.White, vi * Cell + 6, 6);
        bmpOut.Save(path, ImageFormat.Png);
        Console.WriteLine($"preview: {path}");
    }
}
