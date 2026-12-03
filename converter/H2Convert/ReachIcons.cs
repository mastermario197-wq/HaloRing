using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;

namespace H2Convert;

/// Reach's weapon pictures on the HUD (the outline beside the ammo count) are not bitmaps: they are
/// glyphs of MCC's icon font, maps\fonts\font_package_icon_x2.bin (x2 = 2 pixels per virtual
/// pixel, like the rest of MCC's Reach HUD art), drawn by text widgets with font 6 and a string id
/// ("assault_rifle") whose text is one private-use character. Format after TagTool's
/// FontPackage.cs / FontBitmapPacker.cs (TheGuardians-CI/TagTool, GPL-3). Each string id's glyph
/// comes from the map's English language table (its private-use string under that id); the table
/// below is only the fallback. It was matched by picture on 2026-11-06 and had seven wrong (user,
/// 2026-11-07: the Fuel Rod showed the Concussion Rifle, the Plasma Launcher the Fuel Rod, the
/// Focus Rifle the Plasma Turret, the Plasma Repeater the Plasma Launcher); now as the map's table.
/// Writes "reach_glyph_<string id>" (RGBA, white with coverage) into the HUD pack.
internal static class ReachIcons
{
    /// HUD string id -> codepoint in the icon font's "fixedsys_hud-15" (font id 6).
    static readonly Dictionary<string, int> Glyphs = new()
    {
        ["assault_rifle"] = 0xE112,
        ["dmr"] = 0xE114,
        ["grenade_launcher"] = 0xE116,
        ["needle_rifle"] = 0xE117,
        ["sword"] = 0xE119,
        ["plasma_launcher"] = 0xE128,
        ["hammer"] = 0xE120,
        ["fuel_rod"] = 0xE11F,
        ["machinegun"] = 0xE122,
        ["magnum"] = 0xE123,
        ["needler"] = 0xE125,
        ["plasma_turret"] = 0xE12B,
        ["plasma_repeater"] = 0xE12E,
        ["plasma_pistol"] = 0xE129,
        ["plasma_rifle"] = 0xE12A,
        ["focus_rifle"] = 0xE126,
        ["spartan_laser"] = 0xE12C,
        ["rocket_launcher"] = 0xE12D,
        ["concussion_rifle"] = 0xE121,
        ["shotgun"] = 0xE12F,
        ["sniper_rifle"] = 0xE131,
        ["spiker"] = 0xE132,
        ["laser_designator"] = 0xE076,
    };

    /// Every English string under a string id (Reclaimer's indexer gives only the first; a gun's
    /// name has its display name and its HUD glyph).
    public static List<string> EnglishStrings(Reclaimer.Blam.Common.ICacheFile cache, string name)
    {
        try
        {
            var english = (cache as Reclaimer.Blam.Common.Gen3.IGen3CacheFile)?.LocaleIndex?.Languages[0];
            int id = cache.StringIndex.GetStringId(name);
            if (english == null || id < 0) return new List<string>();
            _ = english[new Reclaimer.Blam.Common.StringId(id, cache)];
            var values = english.GetType().GetField("values", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance)?.GetValue(english) as Dictionary<int, List<string>>;
            return values != null && values.TryGetValue(id, out var l) ? l : new List<string>();
        }
        catch (Exception e)
        {
            Console.WriteLine($"  hud_reach: language table: {e.Message}");
            return new List<string>();
        }
    }

    public static int Add(Runtime.HudPack pack, Reclaimer.Blam.Common.ICacheFile cache)
    {
        var mapPath = cache.FileName;
        var path = Path.Combine(Path.GetDirectoryName(mapPath) ?? ".", "fonts", "font_package_icon_x2.bin");
        if (!File.Exists(path))
        {
            Console.WriteLine($"  hud_reach: no {path}: weapon pictures left out");
            return 0;
        }
        var chars = Read(File.ReadAllBytes(path), 6);
        int n = 0, fromMap = 0;
        foreach (var (id, fallback) in Glyphs)
        {
            // The map's own glyph for this string id: a one-character private-use string.
            int cp = fallback;
            var own = EnglishStrings(cache, id).LastOrDefault(t => t.Length == 1 && t[0] >= 0xE000 && t[0] <= 0xF8FF);
            if (own != null)
            {
                cp = own[0];
                fromMap++;
            }
            if (cp != fallback) Console.WriteLine($"  hud_reach: {id}: glyph U+{cp:X4} from the map (table said U+{fallback:X4})");
            if (!chars.TryGetValue(cp, out var c) || c.w <= 0 || c.h <= 0) continue;
            pack.AddRgba($"reach_glyph_{id}", c.w, c.h, c.rgba);
            n++;
        }
        Console.WriteLine($"  hud_reach: {fromMap} of {Glyphs.Count} weapon glyphs from the map's language table");
        return n;
    }

    /// Halo 4's HUD icons (weapon pictures, grenade and equipment icons): each text id's private-use
    /// character from the map's language table, drawn from the icon font that has them. Returns
    /// text id -> pack image name (prefix + id).
    public static Dictionary<string, string> AddGlyphs(Runtime.HudPack pack, Reclaimer.Blam.Common.ICacheFile cache, IEnumerable<string> ids, string prefix)
    {
        var result = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        var path = Path.Combine(Path.GetDirectoryName(cache.FileName) ?? ".", "fonts", "font_package_icon_x2.bin");
        if (!File.Exists(path)) { Console.WriteLine($"  no {path}: HUD icons left out"); return result; }
        var b = File.ReadAllBytes(path);
        var want = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
        foreach (var id in ids)
        {
            var s = EnglishStrings(cache, id).LastOrDefault(t => t.Any(ch => ch >= 0xE000 && ch <= 0xF8FF));
            if (s != null) want[id] = s.First(ch => ch >= 0xE000 && ch <= 0xF8FF);
        }
        if (want.Count == 0) return result;
        Dictionary<int, (int w, int h, byte[] rgba)> best = null;
        int bestHits = 0, bestFont = -1;
        for (int f = 0; f < 64; f++)
        {
            Dictionary<int, (int w, int h, byte[] rgba)> chars;
            try { chars = Read(b, f, new HashSet<int>(want.Values)); } catch (Exception e) { if (f == 1) Console.WriteLine($"  icon font {f}: {e.GetType().Name}: {e.Message}"); continue; }
            int hits = want.Values.Count(chars.ContainsKey);
            if (hits > bestHits) { (best, bestHits, bestFont) = (chars, hits, f); }
            if (hits == want.Count) break;
        }
        foreach (var (id, cp) in want)
            if (best != null && best.TryGetValue(cp, out var c) && c.w > 0 && c.h > 0)
            {
                var name = prefix + id;
                pack.AddRgba(name, c.w, c.h, c.rgba);
                result[id] = name;
            }
        Console.WriteLine($"  icon font {bestFont}: {result.Count} of {want.Count} glyphs");
        return result;
    }

    /// The glyphs of the font a HUD font id maps to: codepoint -> (width, height, RGBA).
    static Dictionary<int, (int w, int h, byte[] rgba)> Read(byte[] b, int fontId, HashSet<int> only = null)
    {
        uint ver = BitConverter.ToUInt32(b, 0);
        bool v4 = ver == 0xC0000004;
        int maxFonts = v4 ? 64 : 16;
        int o = 8 + 12 * maxFonts;
        int font = BitConverter.ToInt32(b, o + 4 * fontId);
        o += 4 * maxFonts;
        int packages = BitConverter.ToInt32(b, o + 12);
        // Pages: 48 KB in Reach's packages, 64 KB in Halo 4's (the file is the header page and its pages).
        int pkgSize = packages > 0 && b.Length % (packages + 1) == 0 && b.Length / (packages + 1) >= 0x8000 ? b.Length / (packages + 1) : v4 ? 0xC000 : 0x8000;
        var outp = new Dictionary<int, (int, int, byte[])>();
        for (int p = 0; p < packages; p++)
        {
            int bas = (p + 1) * pkgSize;
            int tOff = BitConverter.ToUInt16(b, bas), tCount = BitConverter.ToInt16(b, bas + 2);
            for (int j = 0; j < tCount; j++)
            {
                int lo = bas + tOff + 8 * j;
                uint key = BitConverter.ToUInt32(b, lo);
                if ((int)(key >> 16) != font) continue;
                if (only != null && !only.Contains((int)(key & 0xFFFF))) continue;
                try
                {
                    int co = bas + (v4 ? (int)BitConverter.ToUInt32(b, lo + 4) : BitConverter.ToUInt16(b, lo + 4));
                    // Reach's records have 32-bit fields (size at +4, width/height at +8); Halo 4's
                    // packages, though version 4, the 16-bit ones (size at +2, width/height at +4).
                    bool wide = v4;
                    if (wide)
                    {
                        int ws = BitConverter.ToInt32(b, co + 4), ww = BitConverter.ToInt16(b, co + 8), wh = BitConverter.ToInt16(b, co + 10);
                        if (ws <= 0 || ws > 0x10000 || ww <= 0 || wh <= 0 || ww > 1024 || wh > 1024) wide = false;
                    }
                    int size = wide ? BitConverter.ToInt32(b, co + 4) : BitConverter.ToUInt16(b, co + 2);
                    int c2 = co + (wide ? 8 : 4);
                    int w = BitConverter.ToInt16(b, c2), h = BitConverter.ToInt16(b, c2 + 2);
                    if (w <= 0 || h <= 0 || w > 1024 || h > 1024 || size < 0 || c2 + 8 + size > b.Length) continue;
                    var data = new ReadOnlySpan<byte>(b, c2 + 8, size);
                    outp[(int)(key & 0xFFFF)] = (w, h, ToRgba(Unpack(data), w, h));
                }
                catch (Exception) { }
            }
        }
        return outp;
    }

    static ushort Px(ushort basePx, int q) => (ushort)((q << 13) | ((q & 1) << 12) | basePx);

    /// Run-length decoding of A4R4G4B4 pixels (TagTool FontBitmapPacker.UnpackCharacterPixels).
    static List<ushort> Unpack(ReadOnlySpan<byte> d)
    {
        var o = new List<ushort>();
        ushort basePx = 0xFFF;
        for (int i = 0; i < d.Length;)
        {
            byte code = d[i];
            int k = (code >> 6) & 3;
            if (k <= 1)
            {
                int size = code & 0x3F;
                if (size != 0 || k != 0)
                {
                    var px = Px(basePx, k != 0 ? 7 : 0);
                    for (int j = 0; j < size; j++) o.Add(px);
                    i++;
                }
                else
                {
                    var px = (ushort)(d[i + 1] << 8 | d[i + 2]);
                    o.Add(px);
                    basePx = (ushort)(px & 0xFFF);
                    i += 3;
                }
            }
            else if (k == 2)
            {
                o.Add(Px(basePx, (code >> 3) & 7));
                (int n, int q) = (code & 7) switch { 1 => (4, 7), 2 => (3, 7), 3 => (2, 7), 4 => (5, 0), 5 => (4, 0), 6 => (3, 0), 7 => (2, 0), _ => (0, 0) };
                var px = Px(basePx, q);
                for (int j = 0; j < n; j++) o.Add(px);
                i++;
            }
            else
            {
                o.Add(Px(basePx, (code >> 3) & 7));
                o.Add(Px(basePx, code & 7));
                i++;
            }
        }
        return o;
    }

    static byte[] ToRgba(List<ushort> px, int w, int h)
    {
        var o = new byte[w * h * 4];
        for (int n = 0; n < Math.Min(px.Count, w * h); n++)
        {
            int p = px[n];
            o[n * 4] = (byte)(((p >> 8) & 0xF) * 17);
            o[n * 4 + 1] = (byte)(((p >> 4) & 0xF) * 17);
            o[n * 4 + 2] = (byte)((p & 0xF) * 17);
            o[n * 4 + 3] = (byte)(((p >> 12) & 0xF) * 17);
        }
        return o;
    }
}
