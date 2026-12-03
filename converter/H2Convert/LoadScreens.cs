using System;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.RegularExpressions;

/// <summary>
/// Halo loading screens for Elden Ring's loads (user, 2026-11-14: "i also want transition screens to be
/// like halos. (itll show a random halo picture with a random halo quote showing)").
///
/// The Master Chief Collection keeps every game's loading screen art in
/// Data\UI\texturepacks\loadingtexturepack.perm.bin: a run of chunks, each a 16-byte header (tag u32,
/// size u32, size u32, u32) and its data. A texture is its pixels (DXT1, 1920 x 1080 = 1036800 bytes)
/// followed by two padding chunks (tags 0xdeadb0ff, 0xc9dc5f62) and its description (tag 0xcdbfa090:
/// the name at +0x34, the format at +0x58 (3 = DXT1), width and height u16 at +0x64).
///
/// `loadscreens <MCC dir> <data dir>` writes the campaign screens of Halo CE, 2, 3, ODST, Reach and 4
/// (69; the Firefight ones carry MCC's map and panel drawn in) as data\loadscreens\<name>.bc1: "BC1\0", width u32, height u32, the DXT1 blocks.
/// The mod picks one at random for each load (loadscreen.rs).
/// </summary>
public static class LoadScreens
{
    const uint PixelsPad1 = 0xdeadb0ff, PixelsPad2 = 0xc9dc5f62, Description = 0xcdbfa090;
    static readonly Regex Wanted = new(@"^(H1|H2|H3|H3ODST|H4|HREACH)_C\d+A?_LOADINGSCREEN$");

    public static int Build(string mccDir, string outDir)
    {
        var pack = new[]
        {
            Path.Combine(mccDir, "Data", "UI", "texturepacks", "loadingtexturepack.perm.bin"),
            Path.Combine(mccDir, "..", "Data", "UI", "texturepacks", "loadingtexturepack.perm.bin"),
        }.FirstOrDefault(File.Exists);
        if (pack == null)
        {
            Console.WriteLine("loadscreens: Data\\UI\\texturepacks\\loadingtexturepack.perm.bin not found in the Master Chief Collection");
            return 2;
        }
        var dir = Path.Combine(outDir, "loadscreens");
        Directory.CreateDirectory(dir);
        foreach (var old in Directory.GetFiles(dir, "*.bc1")) File.Delete(old);
        using var f = File.OpenRead(pack);
        var head = new byte[16];
        long off = 0;
        (long at, int size) pixels = (-1, 0);
        int written = 0, seen = 0;
        while (off + 16 <= f.Length)
        {
            f.Seek(off, SeekOrigin.Begin);
            f.ReadExactly(head);
            uint tag = BitConverter.ToUInt32(head, 0);
            int size = BitConverter.ToInt32(head, 4);
            if (size < 0 || off + 16 + size > f.Length) { Console.WriteLine($"loadscreens: a broken chunk at {off:x}; stopped"); break; }
            if (tag == Description)
            {
                var d = new byte[size];
                f.ReadExactly(d);
                if (size >= 0x68)
                {
                    seen++;
                    var name = Encoding.ASCII.GetString(d, 0x34, 0x24).Split('\0')[0];
                    uint fmt = BitConverter.ToUInt32(d, 0x58);
                    int w = BitConverter.ToUInt16(d, 0x64), h = BitConverter.ToUInt16(d, 0x66);
                    if (Wanted.IsMatch(name) && fmt == 3 && w % 4 == 0 && h % 4 == 0 && pixels.size == w * h / 2)
                    {
                        var px = new byte[pixels.size];
                        f.Seek(pixels.at, SeekOrigin.Begin);
                        f.ReadExactly(px);
                        using var o = File.Create(Path.Combine(dir, name.ToLowerInvariant() + ".bc1"));
                        o.Write(Encoding.ASCII.GetBytes("BC1\0"));
                        o.Write(BitConverter.GetBytes((uint)w));
                        o.Write(BitConverter.GetBytes((uint)h));
                        o.Write(px);
                        written++;
                    }
                }
            }
            else if (tag != PixelsPad1 && tag != PixelsPad2)
            {
                pixels = (off + 16, size);
            }
            off += 16 + size;
        }
        Console.WriteLine($"loadscreens: {written} Halo loading screens of {seen} pictures -> {dir}");
        return written > 0 ? 0 : 3;
    }
}
