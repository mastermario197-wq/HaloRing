using System.Buffers.Binary;
using System.Diagnostics;
using System.IO;
using System.Numerics;
using System.Text;

namespace H2Convert;

/// <summary>
/// Halo 4's own sounds for its guns (sounds_h4.bin, the mod's bank format), from the Master Chief
/// Collection. Halo 4 plays its sounds through Wwise, not FMOD like the other games:
///
/// * A sound tag (snd!) holds only Wwise event IDs: "Event Name Hash" (heard from the world),
///   "Player Event Name Hash" (first person: the one used when set) and a fallback. Events, like
///   banks, are FNV-1 hashes of their lowercased names (the gun's player bank sound\soundbanks\
///   weapons_unsc\player\assault_rifle_player is bank 1512722119 = fnv("assault_rifle_player")).
/// * halo4\sound\pc\sfxbank.pck (AKPK: version, language map, bank and stream tables, then a fifth
///   table, the externals, whose size field the header also carries) holds 577 banks (version 88);
///   sfxstream.pck holds 2085 streamed .wem files.
/// * A bank's HIRC objects (type u8, size u32, id u32, body): an event is a u32 count and action ids;
///   a play action (type 0x04xx) has a target and its delay (property 0x0E, ms); a sound (2) its
///   source (plugin u32, stream type u32, source id, file id, then for embedded media offset and
///   size, a byte, then the node's base parameters); random/sequence (5), switch (6) and layer (9)
///   containers end with their child list (u32 count and ids; switches then their switch groups).
///   Base parameters: override-FX byte, FX count (+ a bypass byte and 7 bytes per FX), bus u32,
///   parent u32, two priority bytes, then the properties (count, ids, 4-byte values: 0x00 volume dB,
///   0x02 pitch cents, 0x0E delay).
/// * A first-person shot is several sounds at once (the Assault Rifle's: 7 play actions, each a
///   random pick among 2-4 recordings, some delayed 10-100 ms). The mod plays one recording per
///   sound tag, so each tag becomes a few pre-mixed variants: variant i takes recording i of every
///   layer, at its delay, volume and pitch (each node's own plus its parents').
/// * The audio is Wwise Vorbis (.wem with RIFF headers): decoded by vgmstream-cli (vgmstream\ next to
///   the converter), many files per run.
/// </summary>
internal static class SoundsH4
{
    // ---------------------------------------------------------------- Wwise

    sealed class Library
    {
        public readonly Dictionary<uint, (byte type, byte[] body)> Objs = new();
        /// Media by id: the file and where in it (embedded in a bank's DATA, or a streamed .wem).
        public readonly Dictionary<uint, (string file, long at, int size)> Embedded = new();
        public readonly Dictionary<uint, (string file, long at, int size)> Streamed = new();
        public int Banks;

        public static Library Open(string soundDir)
        {
            var lib = new Library();
            foreach (var name in new[] { "sfxbank.pck", "sfxbank_dlc.pck" })
            {
                var path = Path.Combine(soundDir, name);
                if (!File.Exists(path)) continue;
                var (banks, _) = Pck(path);
                using var f = File.OpenRead(path);
                foreach (var (_, at, size) in banks)
                {
                    lib.ReadBank(f, path, at, size);
                    lib.Banks++;
                }
            }
            foreach (var name in new[] { "sfxstream.pck", "sfxstream_dlc.pck" })
            {
                var path = Path.Combine(soundDir, name);
                if (!File.Exists(path)) continue;
                foreach (var (id, at, size) in Pck(path).streams)
                    lib.Streamed.TryAdd(id, (path, at, size));
            }
            return lib;
        }

        /// An AKPK package's bank and streamed-file tables: (id, offset, size).
        static (List<(uint, long, int)> banks, List<(uint, long, int)> streams) Pck(string path)
        {
            var empty = (new List<(uint, long, int)>(), new List<(uint, long, int)>());
            if (new FileInfo(path).Length < 32) return empty;
            using var f = File.OpenRead(path);
            var head = new byte[8];
            f.ReadExactly(head);
            if (Encoding.ASCII.GetString(head, 0, 4) != "AKPK") return empty;
            int hsize = BinaryPrimitives.ReadInt32LittleEndian(head.AsSpan(4));
            var h = new byte[hsize];
            f.ReadExactly(h);
            int lang = BinaryPrimitives.ReadInt32LittleEndian(h.AsSpan(4));
            int banks = BinaryPrimitives.ReadInt32LittleEndian(h.AsSpan(8));
            int streams = BinaryPrimitives.ReadInt32LittleEndian(h.AsSpan(12));
            // Four size fields, or five (the externals' table too).
            int fields = 16 + lang + banks + streams == hsize ? 4 : 5;
            int o = 4 * fields + lang;
            List<(uint, long, int)> Lut(int at)
            {
                var l = new List<(uint, long, int)>();
                int n = BinaryPrimitives.ReadInt32LittleEndian(h.AsSpan(at));
                for (int i = 0; i < n; i++)
                {
                    var e = h.AsSpan(at + 4 + 20 * i);
                    uint id = BinaryPrimitives.ReadUInt32LittleEndian(e);
                    uint block = BinaryPrimitives.ReadUInt32LittleEndian(e[4..]);
                    int size = BinaryPrimitives.ReadInt32LittleEndian(e[8..]);
                    uint start = BinaryPrimitives.ReadUInt32LittleEndian(e[12..]);
                    l.Add((id, (long)start * block, size));
                }
                return l;
            }
            return (Lut(o), Lut(o + banks));
        }

        void ReadBank(FileStream f, string path, long at, int size)
        {
            var hdr = new byte[8];
            long end = at + size, p = at, dataAt = -1;
            var didx = new List<(uint id, int off, int size)>();
            while (p + 8 <= end)
            {
                f.Seek(p, SeekOrigin.Begin);
                f.ReadExactly(hdr);
                var tag = Encoding.ASCII.GetString(hdr, 0, 4);
                int n = BinaryPrimitives.ReadInt32LittleEndian(hdr.AsSpan(4));
                if (n < 0 || p + 8 + n > end) break;
                if (tag == "DIDX")
                {
                    var d = new byte[n];
                    f.ReadExactly(d);
                    for (int i = 0; i + 12 <= n; i += 12)
                        didx.Add((BinaryPrimitives.ReadUInt32LittleEndian(d.AsSpan(i)), BinaryPrimitives.ReadInt32LittleEndian(d.AsSpan(i + 4)), BinaryPrimitives.ReadInt32LittleEndian(d.AsSpan(i + 8))));
                }
                else if (tag == "DATA") dataAt = p + 8;
                else if (tag == "HIRC")
                {
                    var d = new byte[n];
                    f.ReadExactly(d);
                    int count = BinaryPrimitives.ReadInt32LittleEndian(d);
                    for (int i = 0, q = 4; i < count && q + 9 <= n; i++)
                    {
                        byte t = d[q];
                        int s = BinaryPrimitives.ReadInt32LittleEndian(d.AsSpan(q + 1));
                        uint id = BinaryPrimitives.ReadUInt32LittleEndian(d.AsSpan(q + 5));
                        if (s < 4 || q + 5 + s > n) break;
                        Objs.TryAdd(id, (t, d.AsSpan(q + 9, s - 4).ToArray()));
                        q += 5 + s;
                    }
                }
                p += 8 + n;
            }
            if (dataAt >= 0)
                foreach (var (id, off, sz) in didx)
                    Embedded.TryAdd(id, (path, dataAt + off, sz));
        }

        public byte[] ReadMedia((string file, long at, int size) m)
        {
            using var f = File.OpenRead(m.file);
            f.Seek(m.at, SeekOrigin.Begin);
            var b = new byte[m.size];
            f.ReadExactly(b);
            return b;
        }

        static uint U32(byte[] b, int o) => o + 4 <= b.Length ? BinaryPrimitives.ReadUInt32LittleEndian(b.AsSpan(o)) : 0;

        /// Where a node's base parameters start in its body (after a sound's source).
        static int NodeBase(byte type, byte[] b)
        {
            if (type != 2) return 0;
            uint plugin = U32(b, 0), stream = U32(b, 4);
            int p = 16 + (stream != 1 ? 8 : 0) + 1;
            if ((plugin & 0xF) == 2) p += 4 + (int)U32(b, p);
            return p;
        }

        /// A node's parent and its properties (id -> 4 raw bytes as float).
        public (uint parent, Dictionary<byte, float> props) Base(uint id)
        {
            var props = new Dictionary<byte, float>();
            if (!Objs.TryGetValue(id, out var o)) return (0, props);
            var b = o.body;
            int p = NodeBase(o.type, b);
            if (p + 2 > b.Length) return (0, props);
            int fx = b[p + 1];
            p += 2 + (fx > 0 ? 1 + 7 * fx : 0);
            uint parent = U32(b, p + 4);
            p += 8 + 2;
            if (p >= b.Length) return (parent, props);
            int c = b[p];
            if (p + 1 + 5 * c > b.Length) return (parent, props);
            for (int i = 0; i < c; i++)
                props[b[p + 1 + i]] = BitConverter.ToSingle(b, p + 1 + c + 4 * i);
            return (parent, props);
        }

        /// Volume (dB) and pitch (cents) of a node with its parents'.
        public (float db, float cents) Chain(uint id)
        {
            float db = 0, cents = 0;
            var seen = new HashSet<uint>();
            for (int depth = 0; depth < 24 && id != 0 && seen.Add(id) && Objs.ContainsKey(id); depth++)
            {
                var (parent, props) = Base(id);
                if (props.TryGetValue(0x00, out var v) && float.IsFinite(v)) db += Math.Clamp(v, -96f, 24f);
                if (props.TryGetValue(0x02, out var c) && float.IsFinite(c)) cents += Math.Clamp(c, -2400f, 2400f);
                id = parent;
            }
            return (db, cents);
        }

        /// A container's child ids: the u32 count and ids found nearest its end (MenuSound's rule),
        /// and where the list starts.
        public (List<uint> ids, int at) Children(byte[] b)
        {
            for (int k = b.Length - 8; k > 0; k--)
            {
                int c = BinaryPrimitives.ReadInt32LittleEndian(b.AsSpan(k));
                if (c <= 0 || c >= 256 || k + 4 + 4 * c > b.Length) continue;
                var ids = Enumerable.Range(0, c).Select(i => U32(b, k + 4 + 4 * i)).ToList();
                if (ids.All(x => Objs.TryGetValue(x, out var ch) && ch.type is 2 or 5 or 6 or 9))
                    return (ids, k);
            }
            return (new List<uint>(), -1);
        }

        /// The event's play actions: (target, delay ms).
        public List<(uint target, int delay)> Plays(uint ev)
        {
            var list = new List<(uint, int)>();
            if (!Objs.TryGetValue(ev, out var e) || e.type != 4 || e.body.Length < 4) return list;
            int n = (int)U32(e.body, 0);
            for (int i = 0; i < n && 4 + 4 * i + 4 <= e.body.Length; i++)
            {
                if (!Objs.TryGetValue(U32(e.body, 4 + 4 * i), out var a) || a.type != 3 || a.body.Length < 8) continue;
                ushort type = BinaryPrimitives.ReadUInt16LittleEndian(a.body);
                if (type >> 8 != 0x04) continue;
                uint target = U32(a.body, 2);
                int delay = 0;
                int c = a.body[7];
                for (int k = 0; k < c && 8 + c + 4 * k + 4 <= a.body.Length; k++)
                    if (a.body[8 + k] == 0x0E) delay = (int)U32(a.body, 8 + c + 4 * k);
                list.Add((target, Math.Clamp(delay, 0, 3000)));
            }
            return list;
        }
    }

    /// One recording: its media, level, pitch and start delay.
    record Voice(uint Media, bool Streamed, float Db, float Cents, int DelayMs);

    /// The alternatives a node plays (the game picks one each time); each is the voices heard
    /// together. A layer container's children all play: their alternatives are zipped.
    static List<List<Voice>> Alternatives(Library lib, uint id, int delay, HashSet<uint> path)
    {
        var none = new List<List<Voice>>();
        if (!path.Add(id) || !lib.Objs.TryGetValue(id, out var o)) return none;
        try
        {
            switch (o.type)
            {
                case 2:
                {
                    var b = o.body;
                    if (b.Length < 16) return none;
                    uint stream = BinaryPrimitives.ReadUInt32LittleEndian(b.AsSpan(4));
                    uint source = BinaryPrimitives.ReadUInt32LittleEndian(b.AsSpan(8));
                    uint file = BinaryPrimitives.ReadUInt32LittleEndian(b.AsSpan(12));
                    var (db, cents) = lib.Chain(id);
                    // Embedded media is the source id in the bank; streamed (1) and prefetched (2)
                    // media is a .wem in the stream package.
                    if (stream == 0 && lib.Embedded.ContainsKey(source))
                        return new() { new() { new Voice(source, false, db, cents, delay) } };
                    foreach (var m in new[] { source, file })
                        if (lib.Streamed.ContainsKey(m))
                            return new() { new() { new Voice(m, true, db, cents, delay) } };
                    if (lib.Embedded.ContainsKey(source))
                        return new() { new() { new Voice(source, false, db, cents, delay) } };
                    return none;
                }
                case 5:
                {
                    var (kids, _) = lib.Children(o.body);
                    return kids.SelectMany(k => Alternatives(lib, k, delay, path)).ToList();
                }
                case 6:
                {
                    // A switch: its default switch's group (the u32 before the "continuous validation"
                    // byte that precedes the child list), else the first group with anything in it.
                    var (kids, at) = lib.Children(o.body);
                    var pick = kids;
                    if (at >= 5)
                    {
                        var b = o.body;
                        uint def = BinaryPrimitives.ReadUInt32LittleEndian(b.AsSpan(at - 5));
                        int q = at + 4 + 4 * kids.Count;
                        var groups = new List<(uint sw, List<uint> items)>();
                        if (q + 4 <= b.Length)
                        {
                            int n = BinaryPrimitives.ReadInt32LittleEndian(b.AsSpan(q));
                            q += 4;
                            for (int g = 0; g < n && g < 64 && q + 8 <= b.Length; g++)
                            {
                                uint sw = BinaryPrimitives.ReadUInt32LittleEndian(b.AsSpan(q));
                                int m = BinaryPrimitives.ReadInt32LittleEndian(b.AsSpan(q + 4));
                                q += 8;
                                if (m < 0 || m > 64 || q + 4 * m > b.Length) break;
                                groups.Add((sw, Enumerable.Range(0, m).Select(i => BinaryPrimitives.ReadUInt32LittleEndian(b.AsSpan(q + 4 * i))).ToList()));
                                q += 4 * m;
                            }
                        }
                        var chosen = groups.FirstOrDefault(g => g.sw == def && g.items.Count > 0).items ?? groups.FirstOrDefault(g => g.items.Count > 0).items;
                        if (chosen != null) pick = chosen;
                    }
                    return pick.SelectMany(k => Alternatives(lib, k, delay, path)).ToList();
                }
                case 9:
                {
                    var (kids, _) = lib.Children(o.body);
                    return Zip(kids.Select(k => Alternatives(lib, k, delay, path)).ToList());
                }
                default:
                    return none;
            }
        }
        finally { path.Remove(id); }
    }

    /// Layers heard together, each with its alternatives: variant i takes alternative i of each.
    static List<List<Voice>> Zip(List<List<List<Voice>>> layers, int most = 6)
    {
        layers = layers.Where(l => l.Count > 0).ToList();
        if (layers.Count == 0) return new();
        int n = Math.Min(most, layers.Max(l => l.Count));
        return Enumerable.Range(0, n).Select(i => layers.SelectMany(l => l[i % l.Count]).ToList()).ToList();
    }

    /// An event's variants (each a list of voices).
    static List<List<Voice>> EventVariants(Library lib, uint ev) =>
        Zip(lib.Plays(ev).Select(p => Alternatives(lib, p.target, p.delay, new HashSet<uint>())).ToList());

    // ---------------------------------------------------------------- decoding and mixing

    internal static string Vgmstream()
    {
        var here = AppContext.BaseDirectory;
        return new[]
        {
            // The package's tools\vgmstream; the build output's native\vgmstream.
            Path.Combine(here, "vgmstream", "vgmstream-cli.exe"),
            Path.Combine(here, "native", "vgmstream", "vgmstream-cli.exe"),
        }.FirstOrDefault(File.Exists) ?? throw new FileNotFoundException("vgmstream\\vgmstream-cli.exe is missing next to the converter");
    }

    /// Decodes media (by id) with vgmstream-cli: interleaved float PCM, channels, rate.
    static Dictionary<(uint, bool), (float[] pcm, int ch, int rate)> Decode(Library lib, IEnumerable<(uint id, bool streamed)> media, string tempDir)
    {
        var outp = new Dictionary<(uint, bool), (float[], int, int)>();
        var list = media.Distinct().ToList();
        Directory.CreateDirectory(tempDir);
        var names = new List<((uint, bool) key, string name)>();
        foreach (var key in list)
        {
            var src = key.streamed ? lib.Streamed[key.id] : lib.Embedded[key.id];
            var name = $"{(key.streamed ? "s" : "e")}{key.id}.wem";
            File.WriteAllBytes(Path.Combine(tempDir, name), lib.ReadMedia(src));
            names.Add((key, name));
        }
        var exe = Vgmstream();
        for (int i = 0; i < names.Count; i += 200)
        {
            var batch = names.Skip(i).Take(200).ToList();
            var psi = new ProcessStartInfo(exe) { WorkingDirectory = tempDir, UseShellExecute = false, RedirectStandardOutput = true, RedirectStandardError = true, CreateNoWindow = true };
            psi.ArgumentList.Add("-o");
            psi.ArgumentList.Add("?f.wav");
            foreach (var (_, n) in batch) psi.ArgumentList.Add(n);
            using var p = Process.Start(psi);
            var so = p.StandardOutput.ReadToEndAsync();
            var se = p.StandardError.ReadToEndAsync();
            p.WaitForExit();
            _ = so.Result;
            _ = se.Result;
            foreach (var (key, n) in batch)
            {
                var wav = Path.Combine(tempDir, n + ".wav");
                if (File.Exists(wav) && ReadWav(File.ReadAllBytes(wav)) is var (pcm, ch, rate) && pcm.Length > 0)
                    outp[key] = (pcm, ch, rate);
            }
        }
        try { Directory.Delete(tempDir, true); } catch { }
        return outp;
    }

    /// A 16-bit PCM WAV (vgmstream's output): float samples, channels, rate.
    internal static (float[] pcm, int ch, int rate) ReadWav(byte[] w)
    {
        if (w.Length < 44 || Encoding.ASCII.GetString(w, 0, 4) != "RIFF") return (Array.Empty<float>(), 0, 0);
        int ch = 0, rate = 0, bits = 0;
        for (int o = 12; o + 8 <= w.Length;)
        {
            var id = Encoding.ASCII.GetString(w, o, 4);
            int n = BinaryPrimitives.ReadInt32LittleEndian(w.AsSpan(o + 4));
            if (id == "fmt ")
            {
                ch = BinaryPrimitives.ReadInt16LittleEndian(w.AsSpan(o + 10));
                rate = BinaryPrimitives.ReadInt32LittleEndian(w.AsSpan(o + 12));
                bits = BinaryPrimitives.ReadInt16LittleEndian(w.AsSpan(o + 22));
            }
            else if (id == "data" && bits == 16 && ch > 0)
            {
                n = Math.Min(n, w.Length - o - 8);
                var pcm = new float[n / 2];
                for (int i = 0; i < pcm.Length; i++) pcm[i] = BinaryPrimitives.ReadInt16LittleEndian(w.AsSpan(o + 8 + 2 * i)) / 32768f;
                return (pcm, ch, rate);
            }
            o += 8 + n + (n & 1);
        }
        return (Array.Empty<float>(), 0, 0);
    }

    const int OutRate = 48000;
    /// The longest variant kept (a shot's reverb tail runs 2-3 s).
    const float MaxSeconds = 6f;

    /// A variant mixed to stereo at OutRate: each voice at its delay, gain and pitch.
    static float[] Mix(List<Voice> voices, Dictionary<(uint, bool), (float[] pcm, int ch, int rate)> audio)
    {
        int frames = 0;
        var parts = new List<(float[] pcm, int ch, double step, int start, float gain, int len)>();
        foreach (var v in voices)
        {
            if (!audio.TryGetValue((v.Media, v.Streamed), out var a) || a.ch <= 0 || a.rate <= 0) continue;
            double step = Math.Pow(2, v.Cents / 1200.0) * a.rate / OutRate;
            int srcFrames = a.pcm.Length / a.ch;
            int len = (int)(srcFrames / step);
            int start = v.DelayMs * OutRate / 1000;
            parts.Add((a.pcm, a.ch, step, start, MathF.Pow(10, v.Db / 20), len));
            frames = Math.Max(frames, start + len);
        }
        frames = Math.Min(frames, (int)(MaxSeconds * OutRate));
        var mix = new float[frames * 2];
        foreach (var (pcm, ch, step, start, gain, len) in parts)
        {
            int srcFrames = pcm.Length / ch;
            for (int i = 0; i < len && start + i < frames; i++)
            {
                double s = i * step;
                int j = (int)s;
                float t = (float)(s - j);
                int j1 = Math.Min(j + 1, srcFrames - 1);
                float Sample(int c) => pcm[j * ch + c] * (1 - t) + pcm[j1 * ch + c] * t;
                float l, r;
                if (ch == 1) l = r = Sample(0);
                else if (ch == 2) { l = Sample(0); r = Sample(1); }
                else
                {
                    // More channels: even ones left, odd ones right (centre-ish into both).
                    l = r = 0;
                    for (int c = 0; c < ch; c++) { if (c % 2 == 0) l += Sample(c); else r += Sample(c); }
                    l *= 2f / ch;
                    r *= 2f / ch;
                }
                mix[2 * (start + i)] += l * gain;
                mix[2 * (start + i) + 1] += r * gain;
            }
        }
        return mix;
    }

    // ---------------------------------------------------------------- the gun's sounds

    /// The event a sound tag plays (first person when it has one) and its fallback.
    static IEnumerable<uint> Events(System.Text.Json.Nodes.JsonObject snd)
    {
        foreach (var k in new[] { "Player Event Name Hash", "Event Name Hash", "Fallback Event Name Hash" })
            if (snd?[k] is System.Text.Json.Nodes.JsonValue v && long.TryParse(v.ToString(), out var h) && h != 0)
                yield return (uint)h;
    }

    /// Fills `decoded` with the table's sound tags (16-bit stereo PCM at 48 kHz, scale `level`).
    public static void Decode(string mapPath, List<(string key, List<string> tags)> table, Func<string, string, System.Text.Json.Nodes.JsonObject> dump,
        List<(string tag, int rate, int channels, List<(string name, byte[] adpcm)> perms)> decoded, Dictionary<string, (int max, int pre)> limits,
        float level, string tempDir, ref long bytes)
    {
        var gameDir = Path.GetDirectoryName(Path.GetDirectoryName(Path.GetFullPath(mapPath)));
        var t0 = Stopwatch.StartNew();
        var lib = Library.Open(Path.Combine(gameDir, "sound", "pc"));
        Console.WriteLine($"sounds_h4: Wwise: {lib.Banks} banks, {lib.Objs.Count} objects, {lib.Embedded.Count} embedded and {lib.Streamed.Count} streamed sounds ({t0.Elapsed.TotalSeconds:F1} s)");

        var plans = new List<(string tag, uint ev, List<List<Voice>> variants)>();
        foreach (var tag in table.SelectMany(t => t.tags).Where(t => t.Length > 0).Distinct())
        {
            var snd = dump("snd!", tag);
            if (snd == null) { Console.WriteLine($"  {tag}: no sound tag"); continue; }
            var found = Events(snd).Select(e => (e, v: EventVariants(lib, e))).FirstOrDefault(x => x.v.Count > 0);
            if (found.v == null) { Console.WriteLine($"  {tag}: no Wwise sound for events {string.Join(", ", Events(snd))}"); continue; }
            plans.Add((tag, found.e, found.v));
        }
        var media = plans.SelectMany(p => p.variants.SelectMany(v => v.Select(x => (x.Media, x.Streamed)))).ToList();
        var audio = Decode(lib, media, tempDir);
        Console.WriteLine($"sounds_h4: {plans.Count} sounds, {audio.Count} of {media.Distinct().Count()} recordings decoded ({t0.Elapsed.TotalSeconds:F1} s)");

        bool fire(string tag) => table.Any(t => t.tags.Contains(tag) && (t.key.EndsWith(":fire") || t.key.EndsWith(":fire_alt")));
        foreach (var (tag, ev, variants) in plans)
        {
            var perms = new List<(string, byte[])>();
            float peak = 0;
            for (int i = 0; i < variants.Count; i++)
            {
                var mix = Mix(variants[i], audio);
                if (mix.Length < 2) continue;
                var raw = new byte[mix.Length * 2];
                for (int k = 0; k < mix.Length; k++)
                {
                    float v = mix[k] * level;
                    peak = MathF.Max(peak, MathF.Abs(v));
                    BinaryPrimitives.WriteInt16LittleEndian(raw.AsSpan(2 * k), (short)Math.Clamp((int)MathF.Round(v * 32767f), -32768, 32767));
                }
                perms.Add(($"v{i}", raw));
                bytes += raw.Length;
            }
            if (perms.Count == 0) { Console.WriteLine($"  {tag}: no audio"); continue; }
            decoded.Add((tag, OutRate, 2, perms));
            // A shot carries its tail: at most two at once, a new one cutting the oldest.
            if (fire(tag)) limits[tag] = (2, 0);
            Console.WriteLine($"  {tag}: event {ev}, {perms.Count} variants of {variants.Max(v => v.Count)} layers, peak {peak:F2}");
        }
    }
}
