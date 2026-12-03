using System.IO;
using System.Text;
using System.Text.Json.Nodes;
using Reclaimer.Blam.Common;

namespace H2Convert;

/// <summary>
/// Halo: Combat Evolved's original sounds for its guns (sounds_ce.bin, the same bank format as Halo
/// 2's sounds.bin), from the Master Chief Collection. MCC keeps CE's audio in FMOD banks:
/// halo1\sound\pc\sounds_adpcm.fsb (effects), sounds_dialogs.fsb (English dialogue), with
/// lst\*.lst.bin indexes: u32 version, u32 count, then per sound tag u32 name length, the name
/// (null-terminated), u32 first subsong, u32 subsong count. The classic sounds are listed as
/// sound\old_sfx\... for the maps' sound\sfx\... tags (the Anniversary audio isn't in these banks).
///
/// FSB5 (version 1, 0x3C header): per subsong a u64 (bit 0 more chunks, bits 1-4 rate index, bits 5-6
/// channels 1/2/6/8, bits 7-33 data offset / 32, bits 34-63 samples), then extra chunks
/// (u32: bit 0 more, bits 1-24 size, 25-31 type). Mode 7 = IMA ADPCM, which for 1-2 channels is
/// Xbox IMA ADPCM: the same 36-byte blocks the mod plays, copied as they are.
/// </summary>
internal static class SoundsCe
{
    sealed class Bank
    {
        public string Path;
        public int Mode;
        public long DataStart, DataSize;
        public List<(int rate, int channels, long offset, long samples, string name)> Subs = new();
        public Dictionary<string, (int first, int count)> Index = new(StringComparer.OrdinalIgnoreCase);
    }

    static readonly int[] Rates = { 0, 8000, 11000, 11025, 16000, 22050, 24000, 32000, 44100, 48000, 96000 };

    static Bank Open(string fsb, string lst)
    {
        var b = new Bank { Path = fsb };
        using (var f = new BinaryReader(File.OpenRead(fsb)))
        {
            if (Encoding.ASCII.GetString(f.ReadBytes(4)) != "FSB5") throw new InvalidDataException($"{fsb}: not FSB5");
            int ver = f.ReadInt32(), n = f.ReadInt32(), shdr = f.ReadInt32(), names = f.ReadInt32();
            b.DataSize = f.ReadInt32();
            b.Mode = f.ReadInt32();
            int headerSize = ver == 0 ? 0x40 : 0x3C;
            f.BaseStream.Seek(headerSize, SeekOrigin.Begin);
            var raw = new List<(int, int, long, long)>();
            for (int i = 0; i < n; i++)
            {
                ulong m = f.ReadUInt64();
                bool more = (m & 1) != 0;
                int ri = (int)((m >> 1) & 0xF);
                int ch = ((m >> 5) & 3) switch { 0 => 1, 1 => 2, 2 => 6, _ => 8 };
                long off = (long)((m >> 7) & 0x07FFFFFF) << 5;
                long samples = (long)((m >> 34) & 0x3FFFFFFF);
                while (more)
                {
                    uint c = f.ReadUInt32();
                    more = (c & 1) != 0;
                    int size = (int)((c >> 1) & 0xFFFFFF);
                    f.BaseStream.Seek(size, SeekOrigin.Current);
                }
                raw.Add((ri < Rates.Length ? Rates[ri] : 0, ch, off, samples));
            }
            long nameStart = headerSize + shdr;
            f.BaseStream.Seek(nameStart, SeekOrigin.Begin);
            var nameOffsets = Enumerable.Range(0, n).Select(_ => f.ReadInt32()).ToArray();
            var nameBlob = f.ReadBytes(names - n * 4);
            b.DataStart = nameStart + names;
            for (int i = 0; i < n; i++)
            {
                int o = nameOffsets[i] - n * 4, e = o;
                while (e >= 0 && e < nameBlob.Length && nameBlob[e] != 0) e++;
                string name = o >= 0 && o < nameBlob.Length ? Encoding.ASCII.GetString(nameBlob, o, e - o) : $"sub{i}";
                b.Subs.Add((raw[i].Item1, raw[i].Item2, raw[i].Item3, raw[i].Item4, name));
            }
        }
        var l = File.ReadAllBytes(lst);
        int count = BitConverter.ToInt32(l, 4), p = 8;
        for (int i = 0; i < count && p + 4 <= l.Length; i++)
        {
            int len = BitConverter.ToInt32(l, p);
            var name = Encoding.ASCII.GetString(l, p + 4, len).TrimEnd('\0');
            int first = BitConverter.ToInt32(l, p + 4 + len), cnt = BitConverter.ToInt32(l, p + 8 + len);
            b.Index[name] = (first, cnt);
            p += 12 + len;
        }
        return b;
    }

    public static void Build(string mapPath, string outDir, string pluginDir)
    {
        var cache = CacheFactory.ReadCacheFile(mapPath);
        var dumper = new TagDump(cache, pluginDir);
        JsonObject Dump(string cls, string tag)
        {
            if (string.IsNullOrEmpty(tag)) return null;
            try { return dumper.Dump(ModelExport.FindTag(cache, cls, tag)); } catch { return null; }
        }
        string Ref(JsonNode n) { var s = n?.GetValue<string>() ?? ""; return s.Contains(':') ? s[(s.IndexOf(':') + 1)..] : s; }
        var soundDir = Path.Combine(Path.GetDirectoryName(Path.GetDirectoryName(Path.GetFullPath(mapPath))), "sound", "pc");
        var banks = new List<Bank>();
        foreach (var name in new[] { "sounds_adpcm", "sounds_dialogs" })
        {
            var fsb = Path.Combine(soundDir, name + ".fsb");
            var lst = Path.Combine(soundDir, "lst", name + ".lst.bin");
            if (File.Exists(fsb) && File.Exists(lst))
            {
                try { banks.Add(Open(fsb, lst)); Console.WriteLine($"sounds_ce: {name}.fsb: {banks[^1].Subs.Count} sounds, mode {banks[^1].Mode}"); }
                catch (Exception e) { Console.WriteLine($"sounds_ce: {name}: {e.Message}"); }
            }
        }

        // The table: what the mod plays for each CE gun (as Sounds.cs does for Halo 2's).
        var table = new List<(string key, List<string> tags)>();
        foreach (var (key, tag, _) in Viewmodel.CeWeapons)
        {
            var weap = Dump("weap", tag);
            if (weap == null) continue;
            var trig = (weap["Triggers"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault();
            var effects = (trig?["Firing Effects"] as JsonArray)?.OfType<JsonObject>().ToList() ?? new();
            List<string> Sounds(string effectTag)
            {
                var e = Dump("effe", effectTag);
                return (e?["Events"] as JsonArray ?? new JsonArray()).OfType<JsonObject>()
                    .SelectMany(ev => (ev["Parts"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                    .Select(p => p["Type"]?.GetValue<string>() ?? "").Where(t => t.StartsWith("snd!:")).Select(t => t[5..]).Distinct().ToList();
            }
            var fire = effects.SelectMany(e => Sounds(Ref(e["Firing Effect"]))).Distinct().ToList();
            var dry = effects.SelectMany(e => Sounds(Ref(e["Empty Effect"]))).Distinct().ToList();
            if (fire.Count > 0) table.Add(($"weapon:{key}:fire", fire));
            if (dry.Count > 0) table.Add(($"weapon:{key}:dry", dry));
            var antr = Dump("antr", Ref(weap["First Person Animations"]));
            var anim = (antr?["sound references"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().Select(s => Ref(s["sound"])).ToList();
            if (anim.Count > 0) table.Add(($"weapon:{key}:anim", anim));
            // Its charging sound (user, 2026-11-14: "halo ce plasma pistol also has no charge sound when
            // being charged"): a "charging" looping sound among its attachments, start then loop.
            var charging = (weap["Attachments"] as JsonArray ?? new JsonArray()).OfType<JsonObject>()
                .Select(a => a["Type"]?.GetValue<string>() ?? "")
                .FirstOrDefault(t => t.StartsWith("lsnd:") && t.Contains("charging"));
            var chargeTrack = (Dump("lsnd", Ref(JsonValue.Create(charging ?? "")))?["Tracks"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault();
            if (chargeTrack != null)
                foreach (var (part, field) in new[] { ("charge_in", "Start"), ("charge_loop", "Loop") })
                {
                    var t = Ref(chargeTrack[field]);
                    if (t.Length > 0) table.Add(($"weapon:{key}:{part}", new List<string> { t }));
                }
            Console.WriteLine($"sounds_ce {key}: fire {fire.Count}, dry {dry.Count}, animation {anim.Count}{(chargeTrack != null ? ", charging" : "")}");
        }

        // The Ghost's engine (the mod's vehicle menu, warthog.rs): its looping sound's start, loop and end.
        if ((Dump("lsnd", @"sound\sfx\vehicles\ghost")?["Tracks"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault() is JsonObject ghostTrack)
            foreach (var (key, field) in new[] { ("vehicle:ghost:engine", "Loop"), ("vehicle:ghost:start", "Start"), ("vehicle:ghost:stop", "End") })
            {
                var t = Ref(ghostTrack[field]);
                if (t.Length > 0) table.Add((key, new List<string> { t }));
                Console.WriteLine($"sounds_ce {key}: {(t.Length > 0 ? t : "none")}");
            }

        var decoded = new List<(string tag, int rate, int channels, List<(string name, byte[] adpcm)> perms)>();
        foreach (var tag in table.SelectMany(t => t.tags).Where(t => t.Length > 0).Distinct())
        {
            var listed = tag.StartsWith(@"sound\sfx\", StringComparison.OrdinalIgnoreCase) ? @"sound\old_sfx\" + tag[10..] : tag;
            var bank = banks.FirstOrDefault(b => b.Index.ContainsKey(listed));
            if (bank == null) { Console.WriteLine($"  {tag}: not in the banks ({listed})"); continue; }
            if (bank.Mode != 7) { Console.WriteLine($"  {tag}: bank codec {bank.Mode} not supported"); continue; }
            var (first, cnt) = bank.Index[listed];
            var perms = new List<(string, byte[])>();
            int rate = 0, channels = 0;
            using var fs = File.OpenRead(bank.Path);
            for (int s = first; s < first + cnt && s < bank.Subs.Count; s++)
            {
                var sub = bank.Subs[s];
                if (sub.channels > 2) continue;
                long end = s + 1 < bank.Subs.Count ? bank.Subs[s + 1].offset : bank.DataSize;
                int block = 36 * sub.channels;
                // The subsong's own blocks (its sample count, 64 per block; padding after them).
                long size = Math.Min(end - sub.offset, (sub.samples + 63) / 64 * block);
                var data = new byte[size / block * block];
                fs.Seek(bank.DataStart + sub.offset, SeekOrigin.Begin);
                fs.ReadExactly(data);
                rate = sub.rate; channels = sub.channels;
                var name = sub.name;
                int u = name.LastIndexOf('_');
                if (u > 0) { int u2 = name.LastIndexOf('_', u - 1); if (u2 > 0) name = name[..u2]; }
                perms.Add((name, data));
            }
            if (perms.Count > 0) decoded.Add((tag, rate, channels, perms));
        }

        Directory.CreateDirectory(outDir);
        var path = Path.Combine(outDir, "sounds_ce.bin");
        using (var w = new BinaryWriter(File.Create(path)))
        {
            void Str(string s) { var b = Encoding.UTF8.GetBytes(s ?? ""); w.Write((ushort)b.Length); w.Write(b); }
            w.Write(Encoding.ASCII.GetBytes("H2SN"));
            w.Write(2u);
            w.Write((uint)decoded.Count);
            foreach (var (tag, rate, channels, perms) in decoded)
            {
                Str(tag); w.Write((uint)rate); w.Write((ushort)channels); w.Write((ushort)perms.Count);
                foreach (var (name, adpcm) in perms)
                {
                    Str(name); w.Write((uint)(adpcm.Length / (36 * channels) * 65)); w.Write((byte)1); w.Write((uint)adpcm.Length);
                    w.Write(adpcm);
                }
            }
            w.Write((uint)table.Count);
            foreach (var (key, list) in table)
            {
                Str(key); w.Write((ushort)list.Count);
                foreach (var t in list) Str(t);
            }
        }
        Console.WriteLine($"wrote {path}: {decoded.Count} sounds, {table.Count} table entries");
    }
}
