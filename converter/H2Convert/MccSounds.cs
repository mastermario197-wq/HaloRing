using System.IO;
using Reclaimer.Blam.Common;

namespace H2Convert;

/// <summary>
/// Halo 2's classic sounds from the Master Chief Collection (so the mod doesn't need Halo 2 Vista).
/// MCC keeps the audio out of the maps: each permutation's chunks are in h2_maps_win64_dx11\
/// sounds_neutral.dat (chunk flag 0x2000) or the language's file (sounds_en.dat for English, the
/// first language). Layout from Assembly's Halo2MCC plugins (snd!, ugh!):
///   snd!  0x3 codec index (into ugh! Codecs), 0x8 pitch range index, 0xA pitch range count
///   ugh!  0x00 Codecs (3 bytes: sample rate 22/44/32/48 kHz, encoding mono/stereo/codec/quad,
///              compression BE PCM / Xbox ADPCM / IMA ADPCM / LE PCM / WMA / Opus)
///         0x18 Import Names (string id), 0x28 Pitch Ranges (12 bytes: name, ..., first perm 0x8,
///              count 0xA), 0x30 Permutations (16 bytes: name 0x0, Localized Chunks Info block 0x8 of
///              8 bytes per language: sample size, first chunk, chunk count),
///         0x60 Permutation Chunks (per language, a block of 16-byte chunks: file offset, size u16,
///              flags u16, uncompressed size, runtime index)
/// Opus chunks are runs of u16-length-prefixed Opus packets (48 kHz). Everything is re-encoded to
/// Xbox ADPCM, the format the mod plays.
/// </summary>
internal sealed class MccSounds
{
    readonly ICacheFile cache;
    readonly Reclaimer.IO.EndianReader r;
    readonly string dir;
    readonly (int rate, int channels, int compression)[] codecs;
    readonly long pitchRanges, permutations;
    readonly long chunks; // English (language 0)
    readonly long names;
    readonly int nameCount;
    FileStream neutral, english;

    public static bool Applies(ICacheFile cache) => cache.Metadata.IsMcc;

    public MccSounds(ICacheFile cache)
    {
        this.cache = cache;
        dir = Path.GetDirectoryName(cache.FileName);
        r = cache.CreateReader(cache.DefaultAddressTranslator);
        var gestalt = cache.TagIndex.FirstOrDefault(t => t.ClassCode == "ugh!") ?? throw new InvalidDataException("no sound gestalt (ugh!)");
        long g = gestalt.MetaPointer.Address;
        var (cc, ca) = Block(g + 0x00);
        codecs = new (int, int, int)[cc];
        for (int i = 0; i < cc; i++)
        {
            r.Seek(ca + i * 3, SeekOrigin.Begin);
            var b = r.ReadBytes(3);
            codecs[i] = (b[0] switch { 0 => 22050, 1 => 44100, 2 => 32000, 3 => 48000, _ => 0 }, b[1] switch { 0 => 1, 1 => 2, 3 => 4, _ => 0 }, b[2]);
        }
        (nameCount, names) = Block(g + 0x18);
        (_, pitchRanges) = Block(g + 0x28);
        (_, permutations) = Block(g + 0x30);
        var (langs, la) = Block(g + 0x60);
        if (langs < 1) throw new InvalidDataException("no permutation chunks");
        (_, chunks) = Block(la);
    }

    (int count, long address) Block(long at)
    {
        r.Seek(at, SeekOrigin.Begin);
        int count = r.ReadInt32();
        uint ptr = r.ReadUInt32();
        return (count, count > 0 ? cache.DefaultAddressTranslator.GetAddress(ptr) : 0);
    }

    string Name(int index)
    {
        if (index < 0 || index >= nameCount) return $"perm{index}";
        r.Seek(names + index * 4, SeekOrigin.Begin);
        int id = r.ReadInt32();
        try { return cache.StringIndex[id & 0xFFFF] ?? $"perm{index}"; } catch { return $"perm{index}"; }
    }

    /// <summary>A sound's sample rate, channels and permutations as Xbox ADPCM (whole 36-byte blocks per channel).</summary>
    public (int rate, int channels, List<(string name, byte[] adpcm)> perms) Read(IIndexItem snd)
    {
        r.Seek(snd.MetaPointer.Address, SeekOrigin.Begin);
        var head = r.ReadBytes(0x1C);
        int codecIndex = head[3];
        // Dialogue is localized: in the language's file (sounds_en.dat); everything else is in
        // sounds_neutral.dat (the chunks' 0x2000 bit is something else: both halves of a two-chunk
        // sniper shot sit side by side in the neutral file with and without it).
        bool localized = head[2] is 0x13 or 0x2D or 0x2F or 0x30;
        short prIndex = BitConverter.ToInt16(head, 8);
        int prCount = head[10];
        if (codecIndex < 0 || codecIndex >= codecs.Length) throw new InvalidDataException($"codec index {codecIndex}");
        var (rate, channels, compression) = codecs[codecIndex];
        // Compression 4 is WMA (Halo 2's music, from the Vista version): its stream says the channels.
        if (rate == 0 || (compression != 4 && channels is not (1 or 2))) throw new NotSupportedException($"codec {rate} Hz, {channels} channels (codec {codecIndex}, compression {compression})");
        if (compression is not (0 or 1 or 3 or 4 or 5)) throw new NotSupportedException($"compression {compression}");
        var perms = new List<(string, byte[])>();
        for (int pr = prIndex; pr < prIndex + prCount; pr++)
        {
            r.Seek(pitchRanges + pr * 12, SeekOrigin.Begin);
            var prb = r.ReadBytes(12);
            short prName = BitConverter.ToInt16(prb, 0), first = BitConverter.ToInt16(prb, 8), count = BitConverter.ToInt16(prb, 10);
            for (int p = first; p < first + count; p++)
            {
                r.Seek(permutations + p * 16, SeekOrigin.Begin);
                var pb = r.ReadBytes(8);
                string name = Name(BitConverter.ToInt16(pb, 0));
                if (prCount > 1) name = $"{Name(prName)}!{name}";
                var (_, info) = Block(permutations + p * 16 + 8);
                if (info == 0) continue;
                r.Seek(info, SeekOrigin.Begin);
                r.ReadUInt32();
                short c0 = r.ReadInt16(), cn = r.ReadInt16();
                var pcm = new List<short>();
                byte[] adpcm = null;
                var adpcmParts = new List<byte[]>();
                var opus = compression == 5 ? Concentus.OpusCodecFactory.CreateDecoder(48000, channels) : null;
                for (int c = c0; c < c0 + cn; c++)
                {
                    r.Seek(chunks + c * 16, SeekOrigin.Begin);
                    int offset = r.ReadInt32();
                    // Size and flags are one u32: the low 29 bits are the compressed size, bit 29
                    // says the chunk is in the language-neutral file.
                    uint sizeFlags = r.ReadUInt32();
                    int size = (int)(sizeFlags & 0x1FFFFFFF);
                    int flags = (int)(sizeFlags >> 16);
                    int uncompressed = r.ReadInt32();
                    // Compressed chunks (Opus, Xbox ADPCM) hold `size` bytes; `uncompressed` is their
                    // decoded PCM size. Reading that many ADPCM bytes ran ~3.5x past the chunk into the
                    // next sounds' data, played as loud noise after every 44.1 kHz ADPCM sound (shield
                    // recharge, Warthog engine, plasma overheat; user, 2026-10-30: "deepfried" audio).
                    int want = compression is 5 or 4 or 1 ? size : uncompressed > 0 ? uncompressed : size;
                    var data = ReadChunk(!localized, offset, want);
                    // Opus: the first packet must look like one (a sane length, its TOC's stereo bit
                    // matching the codec); else the chunk is in the other file.
                    if (compression == 5 && !LooksLikeOpus(data, channels))
                    {
                        var other = ReadChunk(localized, offset, want);
                        if (LooksLikeOpus(other, channels)) data = other;
                    }
                    if (Environment.GetEnvironmentVariable("H2_MCC_DEBUG") == snd.TagName)
                        Console.WriteLine($"  {name} chunk {c}: codec {codecIndex} ({rate} Hz, {channels} ch, comp {compression}) offset 0x{offset:X} size {size} flags 0x{flags:X4} raw 0x{sizeFlags:X8} uncompressed {uncompressed}: {string.Join(" ", data.Take(12).Select(x => x.ToString("x2")))}");
                    int before = pcm.Count;
                    switch (compression)
                    {
                        case 5: DecodeOpus(opus, data, channels, pcm); break;
                        case 4:
                            if (!WmaDecoder.Looks(data)) throw new InvalidDataException("not a WMA v2 chunk");
                            pcm.AddRange(WmaDecoder.Decode(data, out channels, out rate));
                            if (channels is not (1 or 2)) throw new NotSupportedException($"WMA with {channels} channels");
                            break;
                        case 1: adpcmParts.Add(data); break;
                        case 3: for (int i = 0; i + 1 < data.Length; i += 2) pcm.Add((short)(data[i] | data[i + 1] << 8)); break;
                        case 0: for (int i = 0; i + 1 < data.Length; i += 2) pcm.Add((short)(data[i] << 8 | data[i + 1])); break;
                    }
                    if (Environment.GetEnvironmentVariable("H2_MCC_DEBUG") == snd.TagName)
                        Console.WriteLine($"    decoded {(pcm.Count - before) / channels} frames; the chunk says {uncompressed / 2 / channels}");
                }
                if (compression == 1)
                {
                    adpcm = adpcmParts.SelectMany(x => x).ToArray();
                    int block = 36 * channels;
                    adpcm = adpcm.Take(adpcm.Length / block * block).ToArray();
                }
                else
                    adpcm = EncodeXboxAdpcm(pcm.ToArray(), channels);
                if (adpcm.Length >= 36 * channels) perms.Add((name, adpcm));
            }
        }
        return (rate, channels, perms);
    }

    byte[] ReadChunk(bool isNeutral, int offset, int size)
    {
        var fs = isNeutral ? (neutral ??= File.OpenRead(Path.Combine(dir, "sounds_neutral.dat")))
                           : (english ??= File.OpenRead(Path.Combine(dir, "sounds_en.dat")));
        var buf = new byte[size];
        fs.Seek(offset, SeekOrigin.Begin);
        fs.ReadExactly(buf);
        return buf;
    }

    static bool LooksLikeOpus(byte[] d, int channels)
    {
        if (d.Length < 3) return false;
        int len = Math.Abs((int)(short)(d[0] | d[1] << 8));
        return len > 0 && len <= 1275 && len + 2 <= d.Length && ((d[2] & 0x04) != 0) == (channels == 2);
    }

    static void DecodeOpus(Concentus.IOpusDecoder dec, byte[] data, int channels, List<short> pcm)
    {
        var frame = new short[5760 * channels];
        int p = 0;
        while (p + 2 <= data.Length)
        {
            // Packet lengths are i16; the last packet's is negative.
            int len = Math.Abs((int)(short)(data[p] | data[p + 1] << 8));
            if (len == 0 || p + 2 + len > data.Length) break;
            int n = dec.Decode(new ReadOnlySpan<byte>(data, p + 2, len), frame, 5760, false);
            for (int i = 0; i < n * channels; i++) pcm.Add(frame[i]);
            p += 2 + len;
        }
    }

    /// <summary>Xbox ADPCM (IMA ADPCM in 36-byte blocks per channel, 65 frames each), the inverse of
    /// Sounds.DecodeXboxAdpcm: each block's header holds its first frame and the running step index.</summary>
    public static byte[] EncodeXboxAdpcm(short[] pcm, int channels)
    {
        int frames = pcm.Length / channels;
        int blocks = (frames + 64) / 65;
        var outb = new byte[blocks * 36 * channels];
        var index = new int[channels];
        int o = 0;
        for (int b = 0; b < blocks; b++)
        {
            int f0 = b * 65;
            short S(int f, int c) => f < frames ? pcm[f * channels + c] : (short)0;
            var pred = new int[channels];
            for (int c = 0; c < channels; c++)
            {
                pred[c] = S(f0, c);
                outb[o + c * 4] = (byte)(pred[c] & 0xFF);
                outb[o + c * 4 + 1] = (byte)((pred[c] >> 8) & 0xFF);
                outb[o + c * 4 + 2] = (byte)index[c];
                outb[o + c * 4 + 3] = 0;
            }
            int q = o + 4 * channels;
            // Nibbles per channel for frames 1..64, then laid out as the decoder reads them.
            var nib = new int[channels, 64];
            for (int c = 0; c < channels; c++)
                for (int s = 0; s < 64; s++)
                    nib[c, s] = EncodeOne(S(f0 + 1 + s, c), ref pred[c], ref index[c]);
            for (int g = 0; g < 8; g++)
                for (int c = 0; c < channels; c++)
                    for (int k = 0; k < 4; k++)
                        outb[q++] = (byte)(nib[c, g * 8 + k * 2] | nib[c, g * 8 + k * 2 + 1] << 4);
            o += 36 * channels;
        }
        return outb;
    }

    static readonly int[] StepTable =
    {
        7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107,
        118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658, 724, 796, 876,
        963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358,
        5894, 6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086,
        29794, 32767,
    };
    static readonly int[] IndexTable = { -1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8 };

    /// One IMA ADPCM nibble for `sample`, updating the predictor exactly as the decoder will.
    static int EncodeOne(int sample, ref int pred, ref int index)
    {
        int step = StepTable[index];
        int diff = sample - pred;
        int nibble = 0;
        if (diff < 0) { nibble = 8; diff = -diff; }
        int delta = step >> 3;
        if (diff >= step) { nibble |= 4; diff -= step; delta += step; }
        if (diff >= step >> 1) { nibble |= 2; diff -= step >> 1; delta += step >> 1; }
        if (diff >= step >> 2) { nibble |= 1; delta += step >> 2; }
        pred = (nibble & 8) != 0 ? pred - delta : pred + delta;
        pred = Math.Clamp(pred, -32768, 32767);
        index = Math.Clamp(index + IndexTable[nibble], 0, 88);
        return nibble;
    }
}
