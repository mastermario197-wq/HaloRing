using System.IO;
using System.Reflection;
using System.Text.Json;
using System.Text.Json.Nodes;
using Reclaimer.Blam.Common;
using H2 = Reclaimer.Blam.Halo2;

namespace H2Convert;

/// <summary>
/// Exports every submap of a Halo 2 bitmap tag as PNG, plus a JSON file with each submap's format
/// details and the tag's sequences and sprite rectangles (HUD reticles and icons are sprite sheets).
/// </summary>
internal static class BitmapExport
{
    public static void Export(ICacheFile cache, string tagName, string outDir)
    {
        var item = ModelExport.FindTag(cache, "bitm", tagName);
        if (cache.Metadata.Engine is BlamEngine.Halo3 or BlamEngine.Halo3ODST or BlamEngine.HaloReach or BlamEngine.Halo4)
        {
            // Halo 3 / ODST / Reach: every submap as PNG, and the sequences' sprite rectangles.
            var (seqs3, dds3) = Runtime.HudPack.OpenBitmap(cache, tagName);
            var sn3 = Path.GetFileName(item.TagName.Replace('\\', '/'));
            Directory.CreateDirectory(outDir);
            int count = seqs3.Count == 0 ? 1 : Math.Max(1, seqs3.Max(q => Math.Max(q.first, q.sprites.Count > 0 ? q.sprites.Max(p => p.sub) : 0)) + 1);
            for (int i = 0; i < count; i++)
            {
                var file = $"{sn3}_{i}.png";
                try
                {
                    var (w, h, rgba) = Viewmodel.DecodeDds(dds3(i));
                    var bgra = new byte[rgba.Length];
                    for (int k = 0; k < rgba.Length; k += 4) { bgra[k] = rgba[k + 2]; bgra[k + 1] = rgba[k + 1]; bgra[k + 2] = rgba[k]; bgra[k + 3] = rgba[k + 3]; }
                    var bs = System.Windows.Media.Imaging.BitmapSource.Create(w, h, 96, 96, System.Windows.Media.PixelFormats.Bgra32, null, bgra, w * 4);
                    using var fs = File.Create(Path.Combine(outDir, file));
                    var enc = new System.Windows.Media.Imaging.PngBitmapEncoder();
                    enc.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(bs));
                    enc.Save(fs);
                    Console.WriteLine($"  [{i}] {w}x{h} -> {file}");
                }
                catch (Exception e) { Console.WriteLine($"  [{i}] {e.GetType().Name}: {e.Message}"); break; }
            }
            for (int q = 0; q < seqs3.Count; q++)
                Console.WriteLine($"  sequence {q}: first {seqs3[q].first}, sprites " +
                    string.Join(" ", seqs3[q].sprites.Select(p => $"[{p.sub}: {p.l:F3}-{p.r:F3} x {p.t:F3}-{p.b:F3}]")));
            return;
        }
        if (cache is Reclaimer.Blam.Halo1.CacheFile)
        {
            // Halo CE: every submap as PNG, and the sequences' sprite rectangles.
            var (seqs, dds) = Runtime.HudPack.OpenBitmap(cache, tagName);
            var t1 = item.ReadMetadata<Reclaimer.Blam.Halo1.BitmapTag>();
            var sn = Path.GetFileName(item.TagName.Replace('\\', '/'));
            Directory.CreateDirectory(outDir);
            for (int i = 0; i < t1.Bitmaps.Count; i++)
            {
                var b = t1.Bitmaps[i];
                var file = t1.Bitmaps.Count == 1 ? $"{sn}.png" : $"{sn}_{i}.png";
                try { dds(i).WriteToDisk(Path.Combine(outDir, file), System.Drawing.Imaging.ImageFormat.Png); }
                catch (Exception e) { file = $"{e.GetType().Name}: {e.Message}"; }
                Console.WriteLine($"  [{i}] {b.Width}x{b.Height} {b.BitmapFormat} {b.BitmapType} -> {file}");
            }
            for (int q = 0; q < seqs.Count; q++)
                Console.WriteLine($"  sequence {q}: first {seqs[q].first}, sprites " +
                    string.Join(" ", seqs[q].sprites.Select(p => $"[{p.sub}: {p.l:F3}-{p.r:F3} x {p.t:F3}-{p.b:F3}]")));
            return;
        }
        var tag = item.ReadMetadata<H2.BitmapTag>();
        var shortName = Path.GetFileName(item.TagName.Replace('\\', '/'));
        Directory.CreateDirectory(outDir);

        var submaps = new JsonArray();
        for (int i = 0; i < tag.Bitmaps.Count; i++)
        {
            var b = tag.Bitmaps[i];
            var info = new JsonObject { ["index"] = i };
            foreach (var p in b.GetType().GetProperties(BindingFlags.Public | BindingFlags.Instance))
            {
                object v;
                try { v = p.GetValue(b); } catch { continue; }
                info[p.Name] = v switch
                {
                    null => null,
                    Enum en => en.ToString(),
                    short or int or long or byte => Convert.ToInt64(v),
                    _ => v.ToString(),
                };
            }
            try { info["lod0_decompressed_bytes"] = b.Lod0Pointer.ReadData(b.Lod0Size).Length; } catch (Exception e) { info["lod0_decompressed_bytes"] = e.Message; }
            var file = tag.Bitmaps.Count == 1 ? $"{shortName}.png" : $"{shortName}_{i}.png";
            try
            {
                tag.ToDds(i).WriteToDisk(Path.Combine(outDir, file), System.Drawing.Imaging.ImageFormat.Png);
                info["png"] = file;
            }
            catch (Exception e)
            {
                info["error"] = $"{e.GetType().Name}: {e.Message}";
            }
            submaps.Add(info);
            Console.WriteLine($"  [{i}] {b.Width}x{b.Height} {b.BitmapFormat} {b.BitmapType} flags={b.Flags} mips={b.MipmapCount} -> {info["png"] ?? info["error"]}");
        }

        var sequences = new JsonArray();
        foreach (var s in tag.Sequences)
        {
            var sprites = new JsonArray();
            foreach (var sp in s.Sprites)
                sprites.Add(new JsonObject
                {
                    ["submap"] = sp.SubmapIndex,
                    ["left"] = sp.Left, ["right"] = sp.Right, ["top"] = sp.Top, ["bottom"] = sp.Bottom,
                    ["reg_point"] = new JsonArray(sp.RegPoint.X, sp.RegPoint.Y),
                });
            sequences.Add(new JsonObject { ["name"] = s.Name, ["first_submap"] = s.FirstSubmapIndex, ["count"] = s.BitmapCount, ["sprites"] = sprites });
        }

        var json = new JsonObject { ["tag"] = item.TagName, ["submaps"] = submaps, ["sequences"] = sequences };
        File.WriteAllText(Path.Combine(outDir, shortName + ".json"), json.ToJsonString(new JsonSerializerOptions { WriteIndented = true }));
        Console.WriteLine($"bitmap: {item.TagName}: {tag.Bitmaps.Count} submaps, {tag.Sequences.Count} sequences -> {outDir}");
    }
}
