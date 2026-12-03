using System.IO;
using System.Text;
using System.Text.Json.Nodes;
using Reclaimer.Blam.Common;

namespace H2Convert;

/// <summary>
/// Halo 3's, ODST's and Reach's own sounds for their guns (sounds_h3.bin / sounds_odst.bin /
/// sounds_reach.bin, the mod's bank format), from the Master Chief Collection. Until these, the guns
/// borrowed Halo 2's (user, 2026-10-30/31: Reach AR "smg sounds", spiker "plasma rifle sounds", ...).
///
/// MCC keeps the audio in FMOD: &lt;game&gt;\fmod\pc\sfx.fsb (FSB5, Vorbis) with sfx.fsb.info: one 0x118-byte
/// entry per FSB sample, in the same order: u32 hash, u32 PCM bytes, u32, u32, 8 zero bytes, the source
/// path (0x100). A sound tag points into the map's sound gestalt (ugh!): its pitch ranges, their
/// permutations, the permutations' chunks; a chunk's "FMod Bank ID Hash" is the .info hash.
///
/// FSB5 Vorbis keeps each sample's packets as u16 size + packet, and only a CRC32 of the Vorbis setup
/// header: VorbisSetups.cs has the ones these banks use. The packets are wrapped in an Ogg stream and
/// decoded with NVorbis, then kept as 16-bit PCM 6 dB down (codec 2; Halo 2 / CE banks are Xbox ADPCM).
/// </summary>
internal static partial class SoundsGen3
{
    internal sealed class Fsb
    {
        public string Path;
        public long DataStart, DataSize;
        public List<(int rate, int channels, long offset, int frames, uint crc)> Subs = new();
        /// Per sample: FSB5 chunk 14 (1 when absent). The Vorbis stream has `channels` x this many
        /// channels in every packet (Reach's quad tails: 4; checked against vgmstream: one 4-channel
        /// stream, 192 packets for 160480 frames).
        public List<int> Layers = new();
        public Dictionary<uint, int> ByHash = new();
    }

    static readonly int[] Rates = { 0, 8000, 11000, 11025, 16000, 22050, 24000, 32000, 44100, 48000, 96000 };

    static Fsb OpenFsb(string fsb)
    {
        var b = new Fsb { Path = fsb };
        using (var f = new BinaryReader(File.OpenRead(fsb)))
        {
            if (Encoding.ASCII.GetString(f.ReadBytes(4)) != "FSB5") throw new InvalidDataException($"{fsb}: not FSB5");
            int ver = f.ReadInt32(), n = f.ReadInt32(), shdr = f.ReadInt32(), names = f.ReadInt32();
            b.DataSize = f.ReadInt32();
            int mode = f.ReadInt32();
            if (mode != 15) throw new InvalidDataException($"{fsb}: codec {mode}, expected Vorbis (15)");
            int headerSize = ver == 0 ? 0x40 : 0x3C;
            f.BaseStream.Seek(headerSize, SeekOrigin.Begin);
            for (int i = 0; i < n; i++)
            {
                ulong m = f.ReadUInt64();
                bool more = (m & 1) != 0;
                int ri = (int)((m >> 1) & 0xF);
                int ch = ((m >> 5) & 3) switch { 0 => 1, 1 => 2, 2 => 6, _ => 8 };
                long off = (long)((m >> 7) & 0x07FFFFFF) << 5;
                int frames = (int)((m >> 34) & 0x3FFFFFFF);
                uint crc = 0;
                int layers = 1;
                int rate = ri < Rates.Length ? Rates[ri] : 0;
                while (more)
                {
                    uint c = f.ReadUInt32();
                    more = (c & 1) != 0;
                    int size = (int)((c >> 1) & 0xFFFFFF), type = (int)(c >> 25);
                    long next = f.BaseStream.Position + size;
                    if (type == 11 && size >= 4) crc = f.ReadUInt32();
                    else if (type == 1 && size >= 1) ch = f.ReadByte();
                    else if (type == 2 && size >= 4) rate = f.ReadInt32();
                    else if (type == 14 && size >= 4) layers = Math.Max(1, f.ReadInt32());
                    f.BaseStream.Seek(next, SeekOrigin.Begin);
                }
                b.Subs.Add((rate, ch, off, frames, crc));
                b.Layers.Add(layers);
            }
            b.DataStart = headerSize + shdr + names;
        }
        var info = File.ReadAllBytes(fsb + ".info");
        for (int i = 0; i * 0x118 + 4 <= info.Length && i < b.Subs.Count; i++)
            b.ByHash.TryAdd(BitConverter.ToUInt32(info, i * 0x118), i);
        return b;
    }

    /// <summary>Level the banks' PCM is stored at (codec 2: played back x 1 / PcmScale).</summary>
    const float PcmScale = 0.5f;
    /// Halo 4's guns' level next to the other games' (its Wwise busses aren't applied).
    const float H4Level = 0.5f;

    /// <summary>Glitch bursts muted so far (MuteGlitches), for the build log.</summary>
    static int Glitches;

    /// <summary>NVorbis turns the odd packet into a full-scale burst where libvorbis (vgmstream) gives
    /// near silence: Reach's quad tails ar_tail_ext1 and _ext3 had bursts peaking at 9-15 (full scale
    /// is 1) ~3.45 s in, where the decayed tail's channels fall silent (seemingly coupled channels with
    /// an unused floor; the rest matched vgmstream at 63 dB). Around any sample past 2 (+6 dB, which
    /// real audio doesn't reach), the blocks within Spread that are 4x louder than the level 12-28
    /// blocks away are muted. Returns how many bursts were.</summary>
    static int MuteGlitches(List<float> pcm, int channels, int frames)
    {
        const int B = 256, Near = 12, Far = 28, Spread = 6;
        const float Wild = 2f;
        int blocks = (frames + B - 1) / B;
        var peak = new float[blocks];
        for (int f = 0; f < frames; f++)
            for (int c = 0; c < channels; c++)
            {
                // NaN / infinity from the bad packet (ar_tail_ext1 came out as -32768): a burst too.
                float v = pcm[f * channels + c];
                if (!float.IsFinite(v)) { pcm[f * channels + c] = 0; v = 100f; }
                peak[f / B] = Math.Max(peak[f / B], Math.Abs(v));
            }
        int muted = 0;
        for (int b = 0; b < blocks; b++)
        {
            // Real audio never decodes past +6 dB over full scale; the bad packets reach 9-15.
            if (peak[b] <= Wild) continue;
            // The level around it, away from the burst (its packet's overlap spreads it over ~8 blocks).
            float ctx = 0;
            for (int i = b - Far; i <= b + Far; i++)
                if (i >= 0 && i < blocks && Math.Abs(i - b) >= Near) ctx = Math.Max(ctx, peak[i]);
            float thr = Math.Max(ctx * 4, 1e-4f);
            int last = b;
            for (int i = Math.Max(0, b - Spread); i <= Math.Min(blocks - 1, b + Spread); i++)
            {
                if (peak[i] <= thr) continue;
                for (int f = i * B; f < Math.Min(frames, (i + 1) * B); f++)
                    for (int c = 0; c < channels; c++) pcm[f * channels + c] = 0;
                last = Math.Max(last, i);
            }
            muted++;
            b = last;
        }
        return muted;
    }

    /// <summary>A sample's channels as the banks store it: layered ones are mixed down to stereo.</summary>
    static int OutChannels(Fsb b, int index)
    {
        var sub = b.Subs[index];
        int all = sub.channels * b.Layers[index];
        return b.Layers[index] > 1 ? Math.Min(2, all) : sub.channels;
    }

    /// <summary>One FSB5 Vorbis sample as interleaved 16-bit PCM (OutChannels channels).
    /// Multichannel samples (chunk 14) are one Vorbis stream of all their channels, mixed down
    /// (quad: front + rear per side; 5.1: centre into both): decoded as a mono stream,
    /// Reach's and ODST's quad tails came out garbled and pinned at full scale (user, 2026-11-06:
    /// "reach weapons still sound corrupted", "odst weapons sound corrupted too"; vgmstream decodes
    /// them as 4 clean channels peaking at 0.4). NVorbis clips at +-1 by default: off, so the tag's
    /// gain (`scale`) brings hot peaks down instead of flattening them.</summary>
    static short[] Decode(Fsb b, FileStream fs, int index, float scale = 1f)
    {
        var sub = b.Subs[index];
        int layers = b.Layers[index];
        if (!VorbisSetups.ByCrc.TryGetValue(sub.crc, out var setup)) throw new NotSupportedException($"Vorbis setup {sub.crc:x8} unknown");
        long end = index + 1 < b.Subs.Count ? b.Subs[index + 1].offset : b.DataSize;
        var data = new byte[end - sub.offset];
        fs.Seek(b.DataStart + sub.offset, SeekOrigin.Begin);
        fs.ReadExactly(data);
        var packets = new List<byte[]>();
        for (int p = 0; p + 2 <= data.Length;)
        {
            int size = BitConverter.ToUInt16(data, p);
            if (size == 0 || p + 2 + size > data.Length) break;
            packets.Add(data.AsSpan(p + 2, size).ToArray());
            p += 2 + size;
        }
        int total = sub.channels * layers;
        var ogg = Ogg(total, sub.rate, setup.shortBlock, setup.longBlock, setup.setup, packets, sub.frames);
        if (Environment.GetEnvironmentVariable("H2C_DUMP_OGG") is string dumpDir && dumpDir.Length > 0)
            File.WriteAllBytes(Path.Combine(dumpDir, $"sample_{index}.ogg"), ogg);
        // libvorbis when its DLL is there (exact: matches vgmstream), else NVorbis.
        List<float> decoded;
        if (LibVorbis.Available)
            decoded = new List<float>(LibVorbis.Decode(ogg, total));
        else
        {
            using var reader = new NVorbis.VorbisReader(new MemoryStream(ogg), true) { ClipSamples = false };
            decoded = new List<float>(sub.frames * total);
            var buf = new float[4096 * total];
            int got;
            while ((got = reader.ReadSamples(buf, 0, buf.Length)) > 0)
                for (int i = 0; i < got; i++) decoded.Add(buf[i]);
        }
        int frames = decoded.Count / total;
        if (sub.frames > 0) frames = Math.Min(frames, sub.frames);
        Glitches += MuteGlitches(decoded, total, frames);
        int outCh = OutChannels(b, index);
        float Ch(int c, int f) => decoded[f * total + c];
        var pcm = new short[frames * outCh];
        static short S(float v) => (short)Math.Clamp((int)MathF.Round(v * 32767f), -32768, 32767);
        const float H = 0.7071f;
        for (int f = 0; f < frames; f++)
        {
            if (layers == 1)
            {
                for (int c = 0; c < outCh; c++) pcm[f * outCh + c] = S(Ch(c, f) * scale);
                continue;
            }
            float l, r;
            switch (total)
            {
                case 2: l = Ch(0, f); r = Ch(1, f); break;
                case 3: l = Ch(0, f) + H * Ch(2, f); r = Ch(1, f) + H * Ch(2, f); break;
                case 4: l = H * (Ch(0, f) + Ch(2, f)); r = H * (Ch(1, f) + Ch(3, f)); break;
                case 6: l = Ch(0, f) + H * (Ch(2, f) + Ch(4, f)); r = Ch(1, f) + H * (Ch(2, f) + Ch(5, f)); break;
                default:
                    l = r = 0;
                    for (int c = 0; c < total; c++) { if (c % 2 == 0) l += Ch(c, f); else r += Ch(c, f); }
                    l *= 2f / total; r *= 2f / total;
                    break;
            }
            if (outCh == 1) pcm[f] = S((l + r) * 0.5f * scale);
            else { pcm[f * 2] = S(l * scale); pcm[f * 2 + 1] = S(r * scale); }
        }
        return pcm;
    }

    /// <summary>An Ogg Vorbis stream: identification, comment and setup headers, then the audio
    /// packets one per page (the last page carries the sample count as its granule).</summary>
    static byte[] Ogg(int channels, int rate, int shortBlock, int longBlock, byte[] setup, List<byte[]> packets, int frames)
    {
        var id = new byte[30];
        id[0] = 1; Encoding.ASCII.GetBytes("vorbis").CopyTo(id, 1);
        id[11] = (byte)channels;
        BitConverter.GetBytes(rate).CopyTo(id, 12);
        int Log2(int v) { int l = 0; while ((1 << l) < v) l++; return l; }
        id[28] = (byte)(Log2(shortBlock) | Log2(longBlock) << 4);
        id[29] = 1;
        var comment = new byte[] { 3, (byte)'v', (byte)'o', (byte)'r', (byte)'b', (byte)'i', (byte)'s', 0, 0, 0, 0, 0, 0, 0, 0, 1 };
        var ms = new MemoryStream();
        int seq = 0;
        void Page(byte[] packet, int flags, long granule)
        {
            var lacing = new List<byte>();
            int left = packet.Length;
            while (left >= 255) { lacing.Add(255); left -= 255; }
            lacing.Add((byte)left);
            var h = new byte[27 + lacing.Count];
            Encoding.ASCII.GetBytes("OggS").CopyTo(h, 0);
            h[5] = (byte)flags;
            BitConverter.GetBytes(granule).CopyTo(h, 6);
            BitConverter.GetBytes(0x48414C4F).CopyTo(h, 14); // serial
            BitConverter.GetBytes(seq++).CopyTo(h, 18);
            h[26] = (byte)lacing.Count;
            lacing.CopyTo(h, 27);
            uint crc = OggCrc(0, h);
            crc = OggCrc(crc, packet);
            BitConverter.GetBytes(crc).CopyTo(h, 22);
            ms.Write(h);
            ms.Write(packet);
        }
        Page(id, 2, 0);
        Page(comment, 0, 0);
        Page(setup, 0, 0);
        for (int i = 0; i < packets.Count; i++)
        {
            bool last = i == packets.Count - 1;
            Page(packets[i], last ? 4 : 0, last ? frames : -1);
        }
        return ms.ToArray();
    }

    static uint[] crcTable;

    static uint OggCrc(uint crc, byte[] data)
    {
        if (crcTable == null)
        {
            crcTable = new uint[256];
            for (uint i = 0; i < 256; i++)
            {
                uint r = i << 24;
                for (int k = 0; k < 8; k++) r = (r & 0x80000000) != 0 ? (r << 1) ^ 0x04C11DB7 : r << 1;
                crcTable[i] = r;
            }
        }
        foreach (var d in data) crc = (crc << 8) ^ crcTable[((crc >> 24) & 0xFF) ^ d];
        return crc;
    }

    /// <summary>The map's sound gestalt, read raw (its blocks have thousands of elements).</summary>
    sealed class Gestalt
    {
        public byte[] PitchRanges, Permutations, Chunks, ImportNames, Playbacks;

        public static Gestalt Read(ICacheFile cache, TagDump dumper) => Read(cache, dumper, 0x28, 0x4C, 0x58, 0x18);

        public static Gestalt Read(ICacheFile cache, TagDump dumper, int namesAt, int pitchAt, int permAt, int permSize)
        {
            var item = cache.TagIndex.FirstOrDefault(t => t.ClassCode == "ugh!") ?? throw new InvalidDataException("no sound gestalt (ugh!)");
            using var r = cache.CreateReader(cache.DefaultAddressTranslator);
            long g = item.MetaPointer.Address;
            byte[] Block(int at, int elementSize)
            {
                r.Seek(g + at, SeekOrigin.Begin);
                int count = r.ReadInt32();
                uint ptr = r.ReadUInt32();
                if (count <= 0 || ptr == 0) return Array.Empty<byte>();
                r.Seek(dumper.FileAddress(ptr), SeekOrigin.Begin);
                return r.ReadBytes(count * elementSize);
            }
            return new Gestalt
            {
                ImportNames = Block(namesAt, 4),
                PitchRanges = Block(pitchAt, 0xC),
                Permutations = Block(permAt, permSize),
                Chunks = Block(0xB0, 0x20),
                Playbacks = Block(0x10, cache.Metadata.Engine is BlamEngine.Halo3 or BlamEngine.Halo3ODST ? 0x44 : 0x54),
            };
        }
    }

    /// <summary>The gestalt's layout per game: block offsets in the ugh! tag, the permutation size and
    /// where its FMOD hash sits (Assembly's MCC plugins: "FMod Bank Subsound ID Hash" / "FSB Info Value";
    /// Reach's is the permutation's last u32).</summary>
    static (int names, int pitchRanges, int perms, int permSize, int hashAt) Layout(ICacheFile cache) => cache.Metadata.Engine switch
    {
        BlamEngine.Halo3 => (0x28, 0x40, 0x4C, 0x14, 0x10),
        BlamEngine.Halo3ODST => (0x28, 0x4C, 0x58, 0x14, 0x10),
        _ => (0x28, 0x4C, 0x58, 0x18, 0x14),
    };

    /// <summary>A sound tag's "Gain Base" (dB) from the gestalt's Playbacks block (Halo 3 / ODST: 0x44-byte
    /// entries, gain at 0x1C; Reach: 0x54, at 0x2C). 0 when it can't be read.</summary>
    static float GainBase(ICacheFile cache, Gestalt gs, JsonObject snd)
    {
        int pb = snd["[ugh!] Playback Index"]?.GetValue<int>() ?? -1;
        var (size, at) = cache.Metadata.Engine is BlamEngine.Halo3 or BlamEngine.Halo3ODST ? (0x44, 0x1C) : (0x54, 0x2C);
        if (pb < 0 || gs.Playbacks == null || (pb + 1) * size > gs.Playbacks.Length) return 0;
        float g = BitConverter.ToSingle(gs.Playbacks, pb * size + at);
        return float.IsFinite(g) ? Math.Clamp(g, -60f, 12f) : 0;
    }

    /// <summary>A sound tag's permutations: (name, FSB sample) through its pitch ranges.</summary>
    static List<(string name, int sample)> Permutations(ICacheFile cache, Gestalt gs, Fsb fsb, JsonObject snd)
    {
        var (_, _, _, permSize, hashAt) = Layout(cache);
        int first = snd["[ugh!] First Pitch Range Index"]?.GetValue<int>() ?? -1;
        int count = snd["Pitch Range Count"]?.GetValue<int>() ?? 0;
        var list = new List<(string, int)>();
        for (int pr = first; pr >= 0 && pr < first + count && (pr + 1) * 0xC <= gs.PitchRanges.Length; pr++)
        {
            // First permutation in the low 16 bits, the count in bits 20-25.
            int enc = BitConverter.ToInt32(gs.PitchRanges, pr * 0xC + 8);
            int fp = enc & 0xFFFF, n = (enc >> 20) & 0x3F;
            for (int pm = fp; pm < fp + n && (pm + 1) * permSize <= gs.Permutations.Length; pm++)
            {
                int ni = BitConverter.ToInt16(gs.Permutations, pm * permSize);
                string name = $"perm{pm - fp}";
                try { if (ni >= 0 && (ni + 1) * 4 <= gs.ImportNames.Length) name = cache.StringIndex[BitConverter.ToInt32(gs.ImportNames, ni * 4)] ?? name; } catch { }
                uint hash = BitConverter.ToUInt32(gs.Permutations, pm * permSize + hashAt);
                if (fsb.ByHash.TryGetValue(hash, out var sample)) list.Add((name, sample));
            }
        }
        return list;
    }

    static string RefOf(JsonNode n) { var s = n is JsonValue v && v.TryGetValue<string>(out var t) ? t : ""; return s.Contains(':') ? s[(s.IndexOf(':') + 1)..] : s; }
    static string ClassOf(JsonNode n) { var s = n is JsonValue v && v.TryGetValue<string>(out var t) ? t : ""; return s.Contains(':') ? s[..s.IndexOf(':')] : ""; }

    /// <summary>`sounds_gen3 game map out`: sounds_game.bin for that game's guns.</summary>
    public static void Build(string game, string mapPath, string outDir, string pluginDir)
    {
        var cache = CacheFactory.ReadCacheFile(mapPath);
        var dumper = new TagDump(cache, pluginDir);
        JsonObject Dump(string cls, string tag)
        {
            if (string.IsNullOrEmpty(tag)) return null;
            try { return dumper.Dump(ModelExport.FindTag(cache, cls, tag)); } catch { return null; }
        }
        var gameDir = Path.GetDirectoryName(Path.GetDirectoryName(Path.GetFullPath(mapPath)));
        // Halo 4's sounds are Wwise (SoundsH4), the others' FMOD with the map's sound gestalt.
        bool h4 = game == "h4";
        Fsb fsb = null;
        Gestalt gs = null;
        if (!h4)
        {
            fsb = OpenFsb(Path.Combine(gameDir, "fmod", "pc", "sfx.fsb"));
            var (namesAt, prAt, permAt, permSize, _) = Layout(cache);
            gs = Gestalt.Read(cache, dumper, namesAt, prAt, permAt, permSize);
            Console.WriteLine($"sounds_{game}: sfx.fsb {fsb.Subs.Count} sounds; gestalt {gs.PitchRanges.Length / 0xC} pitch ranges, {gs.Permutations.Length / permSize} permutations");
        }

        // A sound effect's sounds (its parts that are sounds). The mod plays every listed sound at
        // once, so Halo's alternatives are thinned out: the far-away copies (assault_rifle_lod_far,
        // grenade_launcher_fire_lod) and the interior reverb tail (Reach plays the exterior or the
        // interior one by location; Elden Ring is mostly outdoors).
        static bool Kept(string t)
        {
            var n = t.ToLowerInvariant();
            return !n.Contains("_lod") && !n.EndsWith("_far") && !n.Contains("distant")
                && !n.EndsWith("_int") && !n.EndsWith("tail_ins") && !n.Contains("tails_int");
        }
        List<JsonObject> Parts(string effectTag)
        {
            var e = Dump("effe", effectTag);
            return (e?["Events"] as JsonArray ?? new JsonArray()).OfType<JsonObject>()
                .SelectMany(ev => (ev["Parts"] as JsonArray ?? new JsonArray()).OfType<JsonObject>()).ToList();
        }
        List<string> EffectSounds(string effectTag) =>
            Parts(effectTag).Where(p => ClassOf(p["Type"]) == "snd!").Select(p => RefOf(p["Type"])).Where(Kept).Distinct().ToList();
        // A firing / empty effect field: an effect, or (the Focus Rifle's misfire) a sound itself.
        List<string> FieldSounds(JsonNode field) => ClassOf(field) switch
        {
            "snd!" => new List<string> { RefOf(field) },
            "effe" => EffectSounds(RefOf(field)),
            _ => new List<string>(),
        };
        string LoopOf(string lsnd) =>
            (Dump("lsnd", lsnd)?["Tracks"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().Select(t => RefOf(t["Loop"])).FirstOrDefault(x => x.Length > 0) ?? "";
        // A looping sound's main loop (its first track's).
        List<string> EffectLoops(string effectTag) =>
            Parts(effectTag).Where(p => ClassOf(p["Type"]) == "lsnd").Select(p => LoopOf(RefOf(p["Type"])))
                .Where(t => t.Length > 0).Distinct().ToList();

        var table = new List<(string key, List<string> tags)>();
        var limits = new Dictionary<string, (int max, int pre)>(StringComparer.OrdinalIgnoreCase);
        var classes = (Dump("sncl", @"sound\sound_classes")?["Sound Classes"] as JsonArray)?.OfType<JsonObject>().ToList();
        static double Num(JsonNode n) => double.TryParse(n?.ToString(), System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out var v) ? v : 0;
        JsonObject SoundClass(JsonObject snd)
        {
            var v = snd?["Sound Class"]?.ToString() ?? "";
            int open = v.LastIndexOf('(');
            if (classes == null || open < 0 || !int.TryParse(v[(open + 1)..].TrimEnd(')'), out int ci)) return null;
            return ci >= 0 && ci < classes.Count ? classes[ci] : null;
        }
        foreach (var (key, tag, _) in Viewmodel.WeaponsFor(game))
        {
            var weap = Dump("weap", tag);
            if (weap == null) { Console.WriteLine($"  {key}: no weapon tag"); continue; }
            var barrels = (weap["Barrels"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().ToList();
            for (int bi = 0; bi < barrels.Count && bi < 2; bi++)
            {
                var suffix = bi == 0 ? "" : "_alt";
                var effects = (barrels[bi]["Firing Effects"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().ToList();
                var fire = effects.SelectMany(e => FieldSounds(e["Firing Effect"])).Where(Kept).Distinct().ToList();
                var dry = effects.SelectMany(e => FieldSounds(e["Empty Effect"])).Distinct().ToList();
                // Beam weapons fire a looping sound: in the firing effect, or attached to the gun and
                // driven by primary_firing (the Focus Rifle; its first-person "_fp" one first) or
                // firing_sound (Halo 3's Flamethrower: it borrowed Halo 2's SMG shot, 2026-11-07).
                var loop = effects.SelectMany(e => EffectLoops(RefOf(e["Firing Effect"]))).Distinct().ToList();
                if (bi == 0 && loop.Count == 0)
                    loop = (weap["Attachments"] as JsonArray ?? new JsonArray()).OfType<JsonObject>()
                        .Where(a => ClassOf(a["Type"]) == "lsnd" && (a["Primary Scale"]?.ToString() ?? "") is "primary_firing" or "firing_sound" && Kept(RefOf(a["Type"])))
                        .Select(a => RefOf(a["Type"])).OrderBy(t => t.Contains("_fp") ? 0 : 1)
                        .Select(LoopOf).Where(t => t.Length > 0).Distinct().ToList();
                // A silent placeholder loop ("silenceloop": Reach's first-person Focus Rifle firing
                // loop; its sound is the third-person focus_rifle_fire loop) left the gun mute (user,
                // 2026-11-07: "reach focus rifle ... no audio").
                bool SilentLoop(string t)
                {
                    if (h4) return false;
                    var sj = Dump("snd!", t);
                    if (sj == null) return false;
                    var perms = Permutations(cache, gs, fsb, sj);
                    return perms.Count > 0 && perms.All(x => x.name.Contains("silence", StringComparison.OrdinalIgnoreCase));
                }
                var silent = loop.Where(SilentLoop).ToList();
                if (silent.Count > 0) Console.WriteLine($"  {key}: silent loop(s) skipped: {string.Join(", ", silent)}");
                loop = loop.Except(silent).ToList();
                if (fire.Count > 0) table.Add(($"weapon:{key}:fire{suffix}", fire));
                if (bi == 0 && loop.Count > 0)
                {
                    table.Add(($"weapon:{key}:fire_loop", loop.Take(1).ToList()));
                    // The looping sound's start and end around its loop (the Focus Rifle's beam starts
                    // with a zap and ends with a tail: user, 2026-11-07, "focus rifle not playing
                    // correct audio"; only its loop played).
                    var owners = effects.SelectMany(e => Parts(RefOf(e["Firing Effect"])).Where(p => ClassOf(p["Type"]) == "lsnd").Select(p => RefOf(p["Type"])))
                        .Concat((weap["Attachments"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().Where(a => ClassOf(a["Type"]) == "lsnd").Select(a => RefOf(a["Type"])))
                        .Distinct().ToList();
                    var owner = owners.FirstOrDefault(l => LoopOf(l) == loop[0]);
                    if (owner != null)
                    {
                        var track = (Dump("lsnd", owner)?["Tracks"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().FirstOrDefault(t => RefOf(t["Loop"]) == loop[0]);
                        var fin = RefOf(track?["In"]);
                        var fout = RefOf(track?["Out"]);
                        if (fin.Length > 0 && !SilentLoop(fin)) table.Add(($"weapon:{key}:fire_in", new List<string> { fin }));
                        if (fout.Length > 0 && !SilentLoop(fout)) table.Add(($"weapon:{key}:fire_out", new List<string> { fout }));
                    }
                }
                // The Spartan Lasers' charging sound: a looping sound attached to the gun, driven by
                // primary_charged (sound\weapons\spartan_laser\charging\charging: in, loop, out); it was
                // never converted (user, 2026-11-07: "the charge sound the spartan laser is supposed to
                // play doesnt play").
                if (bi == 0)
                {
                    var chg = (weap["Attachments"] as JsonArray ?? new JsonArray()).OfType<JsonObject>()
                        .Where(a => ClassOf(a["Type"]) == "lsnd" && (a["Primary Scale"]?.ToString() ?? "") == "primary_charged")
                        .Select(a => RefOf(a["Type"])).FirstOrDefault(t => t.Length > 0 && Kept(t));
                    var track = chg == null ? null : (Dump("lsnd", chg)?["Tracks"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault();
                    if (track != null)
                    {
                        foreach (var (part, name) in new[] { ("In", "charge_in"), ("Loop", "charge_loop"), ("Out", "charge_out") })
                        {
                            var t = RefOf(track[part]);
                            if (t.Length > 0 && Kept(t)) table.Add(($"weapon:{key}:{name}", new List<string> { t }));
                        }
                        Console.WriteLine($"  {key}: charging sound {chg}");
                    }
                }
                if (bi == 0 && dry.Count > 0) table.Add(($"weapon:{key}:dry", dry));
                if (ClassOf(barrels[bi]["Projectile"]) == "proj" && Dump("proj", RefOf(barrels[bi]["Projectile"])) is JsonObject proj)
                {
                    var det = EffectSounds(RefOf(proj["Airborne Detonation Effect"])).Concat(EffectSounds(RefOf(proj["Ground Detonation Effect"]))).Distinct().ToList();
                    if (det.Count > 0) table.Add(($"weapon:{key}:detonate{suffix}", det));
                    var sup = EffectSounds(RefOf(proj["Super Detonation"]));
                    if (sup.Count > 0) table.Add(($"weapon:{key}:super{suffix}", sup));
                }
                Console.WriteLine($"  {key}{suffix}: fire {string.Join(", ", fire)}; loop {string.Join(", ", loop)}; dry {dry.Count}");
            }
            // The Energy Sword's ignite: its attached "turning on" effect (Halo 3 blade_activate, Reach
            // sword_activate), played by the mod when the blade lights on the draw.
            var ready = (weap["Attachments"] as JsonArray ?? new JsonArray()).OfType<JsonObject>()
                .Where(a => ClassOf(a["Type"]) == "effe" && (a["Primary Scale"]?.ToString() ?? "").Contains("turning_on"))
                .SelectMany(a => EffectSounds(RefOf(a["Type"]))).Distinct().ToList();
            if (ready.Count > 0) table.Add(($"weapon:{key}:ready", ready));
            // Scoping in and out (user, 2026-11-07: "reach focus rifle zoom in ... no audio").
            foreach (var (field, name) in new[] { ("Zoom-In Sound", "zoom_in"), ("Zoom-Out Sound", "zoom_out") })
            {
                var z = FieldSounds(weap[field]);
                if (z.Count > 0) table.Add(($"weapon:{key}:{name}", z));
            }
            // Animation sound events index the first-person graph's sound list.
            var fp = (weap["First Person"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault();
            var jmad = Dump("jmad", RefOf(fp?["First Person Animations"]));
            var anim = (jmad?["Sound References"] as JsonArray ?? new JsonArray()).OfType<JsonObject>()
                .Select(r => ClassOf(r["Sound"]) == "snd!" ? RefOf(r["Sound"]) : "").ToList();
            if (anim.Any(a => a.Length > 0)) table.Add(($"weapon:{key}:anim", anim));
            // The effects its melee strikes fire (the Gravity Hammer's slam: fp_gravity_hammer_impact
            // at frame 4): their sounds, played by the mod where the blow lands.
            var fx = (jmad?["Effect References"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().Select(r => RefOf(r["Effect"])).ToList();
            var struck = new HashSet<int>();
            foreach (var a in (jmad?["Animations"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
            {
                if (!(a["Name"]?.ToString() ?? "").Contains("melee_strike")) continue;
                var shared = (a["Shared Animation Data"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault() ?? a;
                foreach (var e in (shared["Effect Events"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                    if (e["Effect Index"]?.GetValue<int>() is int ei && ei >= 0 && ei < fx.Count) struck.Add(ei);
            }
            var impact = struck.SelectMany(i => EffectSounds(fx[i])).Distinct().ToList();
            // Reach's hammer animations fire no effect on the strike: its world impact effect
            // (fx\gravity_hammer_impact next to the weapon: hammer_hit) is the slam's sound.
            // Both hammers use their world impact effect's sound (hammer_hit): Halo 3's first-person
            // tartarus_melee "does not play quite right" next to Reach's (user, 2026-11-07: "make halo
            // 3s match halo reaches").
            if (tag.Contains("gravity_hammer"))
                impact = EffectSounds(tag[..tag.LastIndexOf('\\')] + @"\fx\gravity_hammer_impact");
            if (impact.Count > 0)
            {
                table.Add(($"weapon:{key}:impact", impact));
                Console.WriteLine($"  {key}: melee impact sounds {string.Join(", ", impact)}");
            }
            Console.WriteLine($"  {key}: animation sounds {anim.Count(a => a.Length > 0)} of {anim.Count}");
        }

        var decoded = new List<(string tag, int rate, int channels, List<(string name, byte[] adpcm)> perms)>();
        long bytes = 0;
        int gains = 0;
            // Armor abilities and Halo 3's equipment (the mod's abilities.rs; user, 2026-11-27: "the sound
            // effects for each armor ability is missing"): "ability:<key>:<part>" / "item:<key>:<part>",
            // part = on, loop, off and a few extras. Reach's from its eqip tags' activate / deactivate
            // effects and loops; Halo 4's are Wwise events named for each ability (its Chief graph plays
            // regen_activate_in and thruster_evade on the ability animations; reflective_shield_* is the
            // Hardlight Shield); a looping sound tag (lsnd) stands for its Loop track (else its In).
            {
                const string R = @"sound\weapons\equipment\";
                const string S = @"sound\storm\equipment\";
                var specs = game switch
                {
                    "reach" => new (string key, string tag)[]
                    {
                        ("ability:reach_sprint:on", R + @"sprint\sprint_activate"),
                        ("ability:reach_sprint:off", R + @"sprint\sprint_deactivate"),
                        ("ability:reach_jet_pack:on", R + @"jet_pack\jet_pack_spartan\track1\in"),
                        ("ability:reach_jet_pack:loop", R + @"jet_pack\jet_pack_spartan\track1\loop"),
                        ("ability:reach_jet_pack:off", R + @"jet_pack\jet_pack_spartan\track1\out"),
                        ("ability:reach_hologram:on", R + @"hologram\holo_activate"),
                        ("ability:reach_hologram:off", R + @"hologram\holo_pop"),
                        ("ability:reach_camo:on", R + @"invisibility\invisibility_activate"),
                        ("ability:reach_camo:loop", R + @"invisibility\invisibility_loop\invisibility\loop"),
                        ("ability:reach_camo:off", R + @"invisibility\invisibility_deactivate"),
                        ("ability:reach_armor_lock:start", R + @"armor_lock\armor_lock_loop\track1\in"),
                        ("ability:reach_armor_lock:on", R + @"armor_lock\armor_lock_hit_ground"),
                        ("ability:reach_armor_lock:loop", R + @"armor_lock\armor_lock_loop\track1\loop"),
                        ("ability:reach_armor_lock:off", R + @"armor_lock\emp_damage\emp_damage_med"),
                        ("ability:reach_drop_shield:on", R + @"drop_shield\deploy_shield"),
                        ("ability:reach_drop_shield:field", R + @"bubble_shield\bubble_activate"),
                        ("ability:reach_drop_shield:loop", R + @"bubble_shield\bubble_loop\track1\loop"),
                        ("ability:reach_drop_shield:off", R + @"bubble_shield\bubble_deativate"),
                        ("ability:reach_evade:on", R + @"evade\evade_activate"),
                    },
                    "h4" => new (string key, string tag)[]
                    {
                        ("ability:h4_vision:on", S + @"forerunner_vision_xray\forerunner_vision_activate"),
                        ("ability:h4_vision:off", S + @"forerunner_vision_xray\forerunner_vision_deactivate"),
                        ("ability:h4_vision:ping", S + @"forerunner_vision_xray\forerunner_vision_beam_ping"),
                        ("ability:h4_hardlight:on", R + @"drop_shield\reflective_shield_in"),
                        ("ability:h4_hardlight:loop", R + @"drop_shield\drop_shield_loop"),
                        ("ability:h4_hardlight:off", R + @"drop_shield\reflective_shield_out"),
                        ("ability:h4_hardlight:hit", R + @"drop_shield\reflective_shield_impacts"),
                        ("ability:h4_regen_field:on", S + @"regen_field\equipment_regen_activate_in"),
                        ("ability:h4_regen_field:field", S + @"regen_field\equipment_healing_field_in"),
                        ("ability:h4_regen_field:off", S + @"regen_field\equipment_healing_field_out"),
                        ("ability:h4_autosentry:on", S + @"regen_field\equipment_regen_activate_in"),
                        ("ability:h4_autosentry:spawn", S + @"auto_turret\equipment_auto_turret_spawn"),
                        ("ability:h4_autosentry:off", S + @"auto_turret\equipment_auto_turret_destroyed"),
                        ("ability:h4_thruster:on", S + @"thruster_pack\equipment_thruster_evade"),
                    },
                    "h3" => new (string key, string tag)[]
                    {
                        ("item:bubble_shield:on", R + @"bubble_shield\bubble_activate"),
                        ("item:bubble_shield:loop", R + @"bubble_shield\bubble_loop\track1\loop"),
                        ("item:bubble_shield:off", R + @"bubble_shield\bubble_deativate"),
                        ("item:regenerator:on", R + @"regenerator\regenerator_arm"),
                        ("item:regenerator:loop", R + @"regenerator\regenerator_looping\regenerator_loop\loop"),
                        ("item:regenerator:off", R + @"regenerator\regenerator_expl"),
                        ("item:trip_mine:on", R + @"tripmine\tripmine_drop"),
                        ("item:trip_mine:armed", R + @"tripmine\tripmine_armed"),
                        ("item:trip_mine:boom", R + @"tripmine\tripmine_explosion"),
                        ("item:power_drainer:on", R + @"power_drain\power_drain_loop\track1\in"),
                        ("item:power_drainer:loop", R + @"power_drain\power_drain_loop\track1\loop"),
                        ("item:power_drainer:off", R + @"power_drain\power_drain_flash"),
                        ("item:flare:on", R + @"superflare\superflare_arm"),
                        ("item:flare:loop", R + @"superflare\superflare_loop\flare_loop\loop"),
                        ("item:flare:off", R + @"superflare\superflare_expl"),
                        ("item:radar_jammer:on", R + @"jammer\jammer_arm"),
                        ("item:radar_jammer:loop", R + @"jammer\jammer_looping\jammer_loop\loop"),
                        ("item:deployable_cover:on", R + @"instantcover\instant_cover_deploy_delay"),
                        ("item:deployable_cover:loop", R + @"instantcover\instantcover_loop\instantcover_loop\loop"),
                        ("item:grav_lift:on", R + @"gravlift\gravlift_up\up\in"),
                        ("item:invincibility:on", R + @"invincibility\invincibility_loop\invincibility\in"),
                        ("item:invincibility:loop", R + @"invincibility\invincibility_loop\invincibility\loop"),
                        ("item:invincibility:off", R + @"invincibility\invincibility_loop\invincibility\out"),
                        ("item:active_camo:on", R + @"invisibility\invisibility_activate"),
                        ("item:active_camo:loop", R + @"invisibility\invisibility_loop\invisibility\loop"),
                        ("item:active_camo:off", R + @"invisibility\invisibility_deactivate"),
                    },
                    _ => Array.Empty<(string, string)>(),
                };
                foreach (var (spec, tag) in specs)
                {
                    var key = spec.StartsWith("lsnd|") ? spec[5..] : spec;
                    var t = tag;
                    if (spec.StartsWith("lsnd|"))
                    {
                        var tracks = (Dump("lsnd", tag)?["Tracks"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().ToList();
                        t = tracks.Select(x => RefOf(x["Loop"])).FirstOrDefault(x => x.Length > 0)
                            ?? tracks.Select(x => RefOf(x["In"])).FirstOrDefault(x => x.Length > 0) ?? "";
                    }
                    if (t.Length > 0 && Dump("snd!", t) != null)
                    {
                        table.Add((key, new List<string> { t }));
                        Console.WriteLine($"  {key}: {t}");
                    }
                    else Console.WriteLine($"  {key}: {tag} not in this map");
                }
            }
            // Reach: its first-person flesh melee impact, for the mod's assassinations (assassinate.rs).
            if (game == "reach") table.Add(("assassination:hit", new List<string> { @"sound\materials\soft\organic_flesh\1st_person_melee" }));
            // Halo 3's grav lift (the mod's gravlift.rs on the spirit springs): its hum and its lift.
            if (game == "h3")
                foreach (var (key, lsnd) in new[] { ("gravlift:loop", @"sound\weapons\equipment\gravlift\gravlift_loop\gravlift_loop"),
                                                    ("gravlift:up", @"sound\weapons\equipment\gravlift\gravlift_up\gravlift_up") })
                {
                    var loop = LoopOf(lsnd);
                    if (loop.Length > 0) table.Add((key, new List<string> { loop }));
                    else Console.WriteLine($"  {key}: no loop in {lsnd}");
                }
            // Halo 3's Mongoose (the mod's second steed, warthog.rs): its engine's left and right loops
            // with their starts and stops, and its horn, as Halo 2's Warthog's ("vehicle:warthog:...").
            if (game == "h3")
            {
                const string Mg = @"sound\vehicles\mongoose\";
                string Part(string lsnd, string part) =>
                    (Dump("lsnd", lsnd)?["Tracks"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().Select(t => RefOf(t[part])).FirstOrDefault(x => x.Length > 0) ?? "";
                var left = Mg + @"mongoose_engine\mongoose_engine2_left\mongoose_engine2_left";
                var right = Mg + @"mongoose_engine\mongoose_engine2_right\mongoose_engine2_right";
                var horn = Mg + @"mongoose_horn\mongoose_horn";
                foreach (var (key, tags) in new[]
                {
                    ("vehicle:mongoose:engine", new[] { Part(left, "Loop"), Part(right, "Loop") }),
                    ("vehicle:mongoose:start", new[] { Part(left, "In"), Part(right, "In") }),
                    ("vehicle:mongoose:stop", new[] { Part(left, "Out"), Part(right, "Out") }),
                    ("vehicle:mongoose:horn_in", new[] { Part(horn, "In") }),
                    ("vehicle:mongoose:horn", new[] { Part(horn, "Loop") }),
                })
                {
                    if (tags.All(t => t.Length > 0)) table.Add((key, tags.ToList()));
                    Console.WriteLine($"  {key}: {(tags.All(t => t.Length > 0) ? string.Join(", ", tags) : "not in this map")}");
                }
            }
            // Reach's Banshee (the vehicle menu's flyer): its engines left and right, with their starts
            // and stops, and its boost.
            if (game == "reach")
            {
                const string Bs = @"sound\vehicles\banshee\";
                string Part(string lsnd, string part) =>
                    (Dump("lsnd", lsnd)?["Tracks"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().Select(t => RefOf(t[part])).FirstOrDefault(x => x.Length > 0) ?? "";
                var left = Bs + @"banshee_multi_eng_left\banshee_multi_eng_left";
                var right = Bs + @"banshee_multi_eng_right\banshee_multi_eng_right";
                var boostL = Bs + @"banshee_boost_left\banshee_boost_left";
                var boostR = Bs + @"banshee_boost_right\banshee_boost_right";
                foreach (var (key, tags) in new[]
                {
                    ("vehicle:banshee:engine", new[] { Part(left, "Loop"), Part(right, "Loop") }),
                    ("vehicle:banshee:start", new[] { Part(left, "In"), Part(right, "In") }.Where(t => t.Length > 0).ToArray()),
                    ("vehicle:banshee:stop", new[] { Part(left, "Out"), Part(right, "Out") }.Where(t => t.Length > 0).ToArray()),
                    ("vehicle:banshee:boost", new[] { Part(boostL, "Loop"), Part(boostR, "Loop") }),
                    ("vehicle:banshee:boost_in", new[] { Part(boostL, "In"), Part(boostR, "In") }.Where(t => t.Length > 0).ToArray()),
                })
                {
                    if (tags.Length > 0 && tags.All(t => t.Length > 0)) table.Add((key, tags.ToList()));
                    Console.WriteLine($"  {key}: {(tags.Length > 0 && tags.All(t => t.Length > 0) ? string.Join(", ", tags) : "not in this map")}");
                }
            }
            // The assassinations' own sounds (body:reach_sync, the mod's sync.rs): the Spartan graph's
            // sound list, index for index, keeping only those its attacker sync actions play.
            // Halo 4's (body:h4_sync) likewise from Chief's graph: several per action (grab, stab, kill).
            if ((game == "reach" || h4) && Dump("jmad", h4 ? @"objects\characters\storm_masterchief\storm_masterchief" : @"objects\characters\spartans\spartans") is JsonObject sj)
            {
                var syncKey = h4 ? "body:h4_sync" : "body:reach_sync";
                var refs = (sj["Sound References"] as JsonArray ?? new JsonArray()).OfType<JsonObject>()
                    .Select(r => ClassOf(r["Sound"]) == "snd!" ? RefOf(r["Sound"]) : "").ToList();
                var used = new HashSet<int>();
                foreach (var a in (sj["Animations"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                {
                    var name = a["Name"]?.ToString() ?? "";
                    if (!name.Contains(":sync_actions:") || !name.EndsWith("_attacker")) continue;
                    var shared = (a["Shared Animation Data"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault() ?? a;
                    foreach (var e in (shared["Sound Events"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                        if (e["Sound Index"]?.GetValue<int>() is int si && si >= 0) used.Add(si);
                }
                var list = refs.Select((t, i) => used.Contains(i) ? t : "").ToList();
                table.Add(($"{syncKey}:anim", list));
                Console.WriteLine($"  {syncKey}: {used.Count} assassination sounds of {refs.Count}");
            }
        if (h4)
            SoundsH4.Decode(mapPath, table, Dump, decoded, limits, PcmScale * H4Level, Path.Combine(outDir, "h4_wem_tmp"), ref bytes);
        else
        using (var fs = File.OpenRead(fsb.Path))
            foreach (var tag in table.SelectMany(t => t.tags).Where(t => t.Length > 0).Distinct())
            {
                var snd = Dump("snd!", tag);
                if (snd == null) { Console.WriteLine($"  {tag}: no sound tag"); continue; }
                // The engine's own play limits from the sound's class (sound\sound_classes): how many
                // copies may play at once per object (Reach: a gun's shot 2, its exterior tail 1)
                // and after how long a new one cuts the oldest; interior-only tails are left out.
                // Without them a Reach rifle stacked ~50 loud shots and tails into a clipping mess.
                {
                    var cls = SoundClass(snd);
                    if (cls?["Bind To Acoustics"] is JsonArray bind && bind.Count == 1 && bind[0]?.ToString() == "Inside")
                    {
                        Console.WriteLine($"  {tag}: interior-only ({snd["Sound Class"]}), left out");
                        continue;
                    }
                    int max = (int)Num(cls?["Maximum Sounds Per Object Per Tag"] ?? cls?["Maximum Sounds Per Object"]);
                    int pre = (int)Num(cls?["Preemption Time"]);
                    if (max > 0) limits[tag] = (max, pre);
                }
                var perms = new List<(string, byte[])>();
                int rate = 0, channels = 0;
                // The tag's own level (Playbacks "Gain Base", dB): MCC plays Reach's AR shot at -5 dB and
                // its outdoor tail at -13; at 0 dB the tails buried every burst in loud reverb (user,
                // 2026-11-06: "reach weapons still sound corrupted when fired").
                float gainDb = GainBase(cache, gs, snd);
                if (gainDb != 0) gains++;
                float level = PcmScale * MathF.Pow(10, gainDb / 20);
                foreach (var (name, sample) in Permutations(cache, gs, fsb, snd))
                {
                    var sub = fsb.Subs[sample];
                    int outCh = OutChannels(fsb, sample);
                    // Reach's exterior tail tags also hold the interior ones (ar_tail_ext: ar_tail_int1-3);
                    // Elden Ring is mostly outdoors, so only the exterior ones are kept.
                    if (System.Text.RegularExpressions.Regex.IsMatch(name, @"_int\d*$") && !tag.EndsWith("_int")) continue;
                    if (outCh > 2 || (channels != 0 && (outCh != channels || sub.rate != rate))) continue;
                    try
                    {
                        // 16-bit PCM 6 dB down (codec 2; the mod plays it at x2 in its float mix).
                        // MCC's guns are mastered at full scale: at full level the Vorbis peaks
                        // clipped (the Reach Magnum's tail: 559 samples), and Xbox ADPCM's 4 bits left
                        // their reverb tails at 17-22 dB signal to noise (user, 2026-11-06: "the
                        // weapons when firing the audio sounds fried").
                        var pcm = Decode(fsb, fs, sample, level);
                        if (pcm.Length < outCh) continue;
                        var raw = new byte[pcm.Length * 2];
                        Buffer.BlockCopy(pcm, 0, raw, 0, raw.Length);
                        perms.Add((name, raw));
                        (rate, channels) = (sub.rate, outCh);
                        bytes += raw.Length;
                    }
                    catch (Exception e) { Console.WriteLine($"  {tag} {name}: {e.Message}"); }
                }
                if (perms.Count > 0) decoded.Add((tag, rate, channels, perms));
                else Console.WriteLine($"  {tag}: no audio");
            }

        Directory.CreateDirectory(outDir);
        var path = Path.Combine(outDir, $"sounds_{game}.bin");
        using (var w = new BinaryWriter(File.Create(path)))
        {
            void Str(string s) { var b = Encoding.UTF8.GetBytes(s ?? ""); w.Write((ushort)b.Length); w.Write(b); }
            w.Write(Encoding.ASCII.GetBytes("H2SN"));
            w.Write(2u);
            w.Write((uint)decoded.Count);
            foreach (var (tag, rate, channels, perms) in decoded)
            {
                Str(tag); w.Write((uint)rate); w.Write((ushort)channels); w.Write((ushort)perms.Count);
                foreach (var (name, raw) in perms)
                {
                    Str(name); w.Write((uint)(raw.Length / (2 * channels))); w.Write((byte)2); w.Write((uint)raw.Length);
                    w.Write(raw);
                }
            }
            w.Write((uint)table.Count);
            foreach (var (key, list) in table)
            {
                Str(key); w.Write((ushort)list.Count);
                foreach (var t in list) Str(t);
            }
            // Optional section: per sound, the most copies at once and the preemption time (ms).
            var lim = limits.Where(l => decoded.Any(d => d.Item1 == l.Key)).ToList();
            w.Write(Encoding.ASCII.GetBytes("LIMS"));
            w.Write((uint)lim.Count);
            foreach (var (t, (max, pre)) in lim) { Str(t); w.Write((byte)Math.Min(255, max)); w.Write((ushort)Math.Clamp(pre, 0, 65535)); }
        }
        Console.WriteLine($"wrote {path}: {decoded.Count} sounds ({bytes / 1048576.0:F1} MB of 16-bit PCM, {gains} at their tag's own gain), {table.Count} table entries, {Glitches} decoder glitch bursts muted");
    }

    /// <summary>Debug: `gen3sound map snd!` walks one sound tag to its FMOD samples.</summary>
    static void WriteWav(string path, short[] pcm, int ch, int rate)
    {
        using var w = new BinaryWriter(File.Create(path));
        w.Write(Encoding.ASCII.GetBytes("RIFF")); w.Write(36 + pcm.Length * 2); w.Write(Encoding.ASCII.GetBytes("WAVEfmt "));
        w.Write(16); w.Write((short)1); w.Write((short)ch); w.Write(rate); w.Write(rate * ch * 2); w.Write((short)(ch * 2)); w.Write((short)16);
        w.Write(Encoding.ASCII.GetBytes("data")); w.Write(pcm.Length * 2);
        foreach (var v in pcm) w.Write(v);
    }

    public static void Debug(string mapPath, string tag, string pluginDir, string wavDir = null)
    {
        var cache = CacheFactory.ReadCacheFile(mapPath);
        var dumper = new TagDump(cache, pluginDir);
        var snd = dumper.Dump(ModelExport.FindTag(cache, "snd!", tag));
        int first = snd["[ugh!] First Pitch Range Index"]?.GetValue<int>() ?? -1;
        int count = snd["Pitch Range Count"]?.GetValue<int>() ?? 0;
        var gs = Gestalt.Read(cache, dumper);
        Console.WriteLine($"{tag}: pitch ranges {first} x {count}; gestalt: {gs.PitchRanges.Length / 0xC} pitch ranges, {gs.Permutations.Length / 0x18} permutations, {gs.Chunks.Length / 0x20} chunks");
        int pb = snd["[ugh!] Playback Index"]?.GetValue<int>() ?? -1;
        if (pb >= 0 && (pb + 1) * 0x54 <= gs.Playbacks.Length)
        {
            var e = gs.Playbacks.AsSpan(pb * 0x54, 0x54);
            Console.WriteLine($"  playback {pb}: gain base {BitConverter.ToSingle(e[0x2C..]):F2} dB, variance {BitConverter.ToSingle(e[0x30..]):F2}, positional {BitConverter.ToSingle(e[0x4C..]):F2}, first person {BitConverter.ToSingle(e[0x50..]):F2}");
        }
        var game = Path.GetDirectoryName(Path.GetDirectoryName(Path.GetFullPath(mapPath)));
        // H2C_FSB=english.fsb for dialogue (Reach's is there; sfx.fsb has effects).
        var fsb = OpenFsb(Path.Combine(game, "fmod", "pc", Environment.GetEnvironmentVariable("H2C_FSB") ?? "sfx.fsb"));
        for (int pr = first; pr < first + count; pr++)
        {
            var p = gs.PitchRanges.AsSpan(pr * 0xC, 0xC);
            Console.WriteLine($"  pitch range {pr}: {Convert.ToHexString(p)}  name {BitConverter.ToInt16(p[0..])} param {BitConverter.ToInt16(p[2..])} enc {BitConverter.ToInt16(p[4..])} rt {BitConverter.ToInt16(p[6..])} firstAndCounts 0x{BitConverter.ToInt32(p[8..]):X8}");
            int fp = BitConverter.ToInt32(p[8..]) & 0xFFFF;
            var info = File.ReadAllBytes(fsb.Path + ".info");
            for (int pm = fp; pm < fp + 6; pm++)
            {
                var e = gs.Permutations.AsSpan(pm * 0x18, 0x18);
                int ni = BitConverter.ToInt16(e[0..]);
                string nm = "?";
                try { nm = cache.StringIndex[BitConverter.ToInt32(gs.ImportNames, ni * 4)] ?? "?"; } catch { }
                int fc = BitConverter.ToInt32(e[8..]), cc = BitConverter.ToInt16(e[12..]);
                var hashes = new List<string>();
                for (int c = fc; c < fc + cc; c++)
                {
                    uint h = BitConverter.ToUInt32(gs.Chunks, c * 0x20 + 0x14);
                    int idx = fsb.ByHash.TryGetValue(h, out var x) ? x : -1;
                    string src = idx >= 0 ? Encoding.ASCII.GetString(info, idx * 0x118 + 0x18, 0x100).TrimEnd('\0') : "-";
                    hashes.Add($"{h:x8} type {BitConverter.ToInt32(gs.Chunks, c * 0x20 + 0x18)} -> {idx} {src}");
                }
                uint ph = BitConverter.ToUInt32(e[0x14..]);
                int pidx = fsb.ByHash.TryGetValue(ph, out var px) ? px : -1;
                string psrc = pidx >= 0 ? Encoding.ASCII.GetString(info, pidx * 0x118 + 0x18, 0x100).TrimEnd('\0') : "-";
                Console.WriteLine($"    perm {pm}: name {nm} encoded gain {(sbyte)e[0xE]} hash {ph:x8} -> sample {pidx} {psrc} {(pidx >= 0 ? fsb.Subs[pidx].ToString() : "")}");
                // gen3sound ... <wav dir>: the decoded sample and its Xbox ADPCM round trip as WAVs,
                // with peak, clipping and the round trip's noise (listening checks).
                if (wavDir != null && pidx >= 0)
                {
                    using var fs = File.OpenRead(fsb.Path);
                    var sub = fsb.Subs[pidx];
                    var pcm = Decode(fsb, fs, pidx);
                    int dch = OutChannels(fsb, pidx);
                    var rt = Sounds.DecodeXboxAdpcm(MccSounds.EncodeXboxAdpcm(pcm, dch), dch);
                    int n = Math.Min(pcm.Length, rt.Length), clip = pcm.Count(v => v >= 32767 || v <= -32768), peak = pcm.Length > 0 ? pcm.Max(v => Math.Abs((int)v)) : 0;
                    double sig = 0, err = 0;
                    for (int i = 0; i < n; i++) { sig += (double)pcm[i] * pcm[i]; err += (double)(pcm[i] - rt[i]) * (pcm[i] - rt[i]); }
                    Console.WriteLine($"      {sub.rate} Hz x{dch} (layers {fsb.Layers[pidx]}), {pcm.Length / Math.Max(1, dch)} frames, peak {peak}, clipped {clip}, ADPCM SNR {10 * Math.Log10(sig / Math.Max(1, err)):F1} dB (lengths {pcm.Length}/{rt.Length})");
                    Directory.CreateDirectory(wavDir);
                    var bn = $"{Path.GetFileName(tag)}_{pm}";
                    WriteWav(Path.Combine(wavDir, bn + "_src.wav"), pcm, dch, sub.rate);
                    WriteWav(Path.Combine(wavDir, bn + "_adpcm.wav"), rt, dch, sub.rate);
                }
            }
        }
    }
    /// <summary>Music (Music.cs): a level's looping music sound (lsnd), its first track's parts as
    /// 16-bit PCM at the tags' own gain: "in", "loop" (every permutation), "out".</summary>
    public sealed class Gen3Music : IDisposable
    {
        readonly ICacheFile cache;
        readonly TagDump dumper;
        readonly Fsb fsb;
        readonly Gestalt gs;
        readonly FileStream fs;

        public Gen3Music(string mapPath, string pluginDir)
        {
            cache = CacheFactory.ReadCacheFile(mapPath);
            dumper = new TagDump(cache, pluginDir);
            var gameDir = Path.GetDirectoryName(Path.GetDirectoryName(Path.GetFullPath(mapPath)));
            fsb = OpenFsb(Path.Combine(gameDir, "fmod", "pc", "sfx.fsb"));
            var (namesAt, prAt, permAt, permSize, _) = Layout(cache);
            gs = Gestalt.Read(cache, dumper, namesAt, prAt, permAt, permSize);
            fs = File.OpenRead(fsb.Path);
        }

        public void Dispose() => fs.Dispose();

        JsonObject Dump(string cls, string tag)
        {
            if (string.IsNullOrEmpty(tag)) return null;
            try { return dumper.Dump(ModelExport.FindTag(cache, cls, tag)); } catch { return null; }
        }

        /// <summary>A one-shot sound (a cinematic's music) as one "loop" part: its permutations.</summary>
        public (int rate, int channels, List<(string name, short[] pcm)> perms) Sound(string tag)
        {
            var snd = Dump("snd!", tag);
            var perms = new List<(string, short[])>();
            int rate = 0, channels = 0;
            if (snd == null) return (0, 0, perms);
            float level = MathF.Pow(10, GainBase(cache, gs, snd) / 20);
            foreach (var (name, sample) in Permutations(cache, gs, fsb, snd))
            {
                int outCh = OutChannels(fsb, sample);
                if (outCh > 2 || (channels != 0 && (outCh != channels || fsb.Subs[sample].rate != rate))) continue;
                try
                {
                    var pcm = Decode(fsb, fs, sample, level);
                    if (pcm.Length < outCh * 64) continue;
                    perms.Add((name, pcm));
                    (rate, channels) = (fsb.Subs[sample].rate, outCh);
                }
                catch (Exception e) { Console.WriteLine($"    {tag} {name}: {e.Message}"); }
            }
            return (rate, channels, perms);
        }

        /// <summary>The lsnd's parts; an empty list when it isn't in this map.</summary>
        public List<(string part, int rate, int channels, List<(string name, short[] pcm)> perms)> Track(string lsnd, int trackIndex = 0)
        {
            var parts = new List<(string, int, int, List<(string, short[])>)>();
            var l = Dump("lsnd", lsnd);
            var tracks = (l?["Tracks"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().ToList();
            if (tracks.Count == 0) return parts;
            var t = tracks[Math.Clamp(trackIndex, 0, tracks.Count - 1)];
            foreach (var (field, part) in new[] { ("In", "in"), ("Loop", "loop"), ("Out", "out") })
            {
                var tag = RefOf(t[field]);
                var snd = Dump("snd!", tag);
                if (snd == null) continue;
                float level = MathF.Pow(10, GainBase(cache, gs, snd) / 20);
                var perms = new List<(string, short[])>();
                int rate = 0, channels = 0;
                foreach (var (name, sample) in Permutations(cache, gs, fsb, snd))
                {
                    int outCh = OutChannels(fsb, sample);
                    if (outCh > 2 || (channels != 0 && (outCh != channels || fsb.Subs[sample].rate != rate))) continue;
                    try
                    {
                        var pcm = Decode(fsb, fs, sample, level);
                        if (pcm.Length < outCh * 64) continue;
                        perms.Add((name, pcm));
                        (rate, channels) = (fsb.Subs[sample].rate, outCh);
                    }
                    catch (Exception e) { Console.WriteLine($"    {tag} {name}: {e.Message}"); }
                }
                if (perms.Count > 0) parts.Add((part, rate, channels, perms));
            }
            return parts;
        }
    }
}
