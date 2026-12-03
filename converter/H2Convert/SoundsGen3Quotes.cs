using System.IO;
using System.Text;

namespace H2Convert;

/// The pieces of the gen-3 sound reader the quotes (Quotes.cs) use: an FSB5 bank's sample names and
/// one sample as level-matched 16-bit PCM.
internal static partial class SoundsGen3
{
    /// An FSB5 bank's sample names (its name table), by sample index.
    internal static List<string> FsbNames(string path)
    {
        using var f = new BinaryReader(File.OpenRead(path));
        if (Encoding.ASCII.GetString(f.ReadBytes(4)) != "FSB5") throw new InvalidDataException($"{path}: not FSB5");
        int ver = f.ReadInt32(), n = f.ReadInt32(), shdr = f.ReadInt32(), names = f.ReadInt32();
        int headerSize = ver == 0 ? 0x40 : 0x3C;
        var list = new List<string>(n);
        if (names <= 0) { for (int i = 0; i < n; i++) list.Add(null); return list; }
        f.BaseStream.Seek(headerSize + shdr, SeekOrigin.Begin);
        var table = f.ReadBytes(names);
        for (int i = 0; i < n; i++)
        {
            int o = BitConverter.ToInt32(table, i * 4);
            int e = o;
            while (e < table.Length && table[e] != 0) e++;
            list.Add(o >= 0 && o < table.Length ? Encoding.ASCII.GetString(table, o, e - o) : null);
        }
        return list;
    }

    internal static Fsb OpenFsbForQuotes(string path) => OpenFsb(path);

    /// Each sound tag's first sample in the game's sfx.fsb, through the map's sound gestalt (the
    /// announcer: sfx.fsb holds one sample per language under the same name, "slayer" in Chinese
    /// first; the English tag, sound\dialog\multiplayer_en\..., names the English one).
    internal static Dictionary<string, int> TagSamples(string mapPath, string pluginDir, Fsb fsb, IEnumerable<string> tags)
    {
        var cache = Reclaimer.Blam.Common.CacheFactory.ReadCacheFile(mapPath);
        var dumper = new TagDump(cache, pluginDir);
        var (namesAt, prAt, permAt, permSize, _) = Layout(cache);
        var gs = Gestalt.Read(cache, dumper, namesAt, prAt, permAt, permSize);
        var outp = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
        foreach (var tag in tags)
        {
            try
            {
                var snd = dumper.Dump(ModelExport.FindTag(cache, "snd!", tag));
                var perms = Permutations(cache, gs, fsb, snd);
                if (perms.Count > 0) outp[tag] = perms[0].sample;
            }
            catch (Exception e) { Console.WriteLine($"  {tag}: {e.Message}"); }
        }
        return outp;
    }

    /// Every permutation of one sound tag (its name, its sample in `fsb`) through a map's gestalt.
    internal static List<(string name, int sample)> TagPermutations(string mapPath, string pluginDir, Fsb fsb, string tag)
    {
        var cache = Reclaimer.Blam.Common.CacheFactory.ReadCacheFile(mapPath);
        var dumper = new TagDump(cache, pluginDir);
        var (namesAt, prAt, permAt, permSize, _) = Layout(cache);
        var gs = Gestalt.Read(cache, dumper, namesAt, prAt, permAt, permSize);
        return Permutations(cache, gs, fsb, dumper.Dump(ModelExport.FindTag(cache, "snd!", tag)));
    }

    /// One sample, its loudest peak brought to half scale (the mod plays 16-bit sounds at x2) with at
    /// most 4x gain: (PCM, rate, channels).
    internal static (short[] pcm, int rate, int channels) DecodeForQuotes(Fsb fsb, FileStream fs, int index)
    {
        var pcm = Decode(fsb, fs, index, 1f);
        int peak = 1;
        foreach (var s in pcm) peak = Math.Max(peak, Math.Abs((int)s));
        float k = Math.Min(4f, 0.5f * 32767f / peak);
        for (int i = 0; i < pcm.Length; i++) pcm[i] = (short)Math.Clamp((int)MathF.Round(pcm[i] * k), -32768, 32767);
        return (pcm, fsb.Subs[index].rate, OutChannels(fsb, index));
    }
}
