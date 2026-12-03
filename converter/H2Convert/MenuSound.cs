using System.Buffers.Binary;
using System.IO;
using System.Text;

namespace H2Convert;

/// <summary>
/// Elden Ring's menu "select" click becomes the Master Chief Collection's (user, 2026-10-31: "change
/// the sound it makes when you click on something to how it sounds when you select an option in mcc").
///
/// Both games use Wwise. MCC's menus are Unreal: MCC\Content\Paks\MCC-WindowsNoEditor.pak (v7, index
/// not encrypted, each entry's data after a 53-byte copy of its header) holds
/// MCC/Content/WwiseAudio/Windows/Main_Bank.bnk, whose event Play_UI_Select_Item plays one embedded
/// Vorbis .wem. Elden Ring's menu sounds are events "Play_f" + 9 digits in sd\enus\cs_main.bnk (read
/// from the game's archives through me3's cache, like the title screen); the select click is
/// Play_f000001000 (found by swapping sounds and recording the menu). Events are FNV-1 hashes of their
/// lowercased names. The bank is rebuilt with MCC's .wem in place of Elden Ring's (both Wwise 2019,
/// the same Vorbis layout: it plays) and +9 dB on that sound (Elden Ring's mixers turn its own loud
/// click down ~9 dB; MCC's is mixed quieter). me3 loads the result from the title folder.
/// </summary>
internal static class MenuSound
{
    /// <summary>Elden Ring's menu sounds and the MCC sound each becomes: the select click, the
    /// cursor moving between options (user, 2026-11-07: "when selecting something in the elden ring
    /// menus can we make it the same sound that plays when you select something in mcc"; only the
    /// click was MCC's), the title's "press any button", and closing a menu (MCC's back).</summary>
    static readonly (string er, string mcc)[] Swaps =
    {
        ("Play_f000001000", "Play_UI_Select_Item"),
        ("Play_f000000000", "Play_UI_Navigate"),
        ("Play_f000001010", "Play_UI_Select_Item"),
        ("Play_f000030100", "Play_UI_Back"),
        // The big confirm: the title menu's (Continue, Load Game...) and the same sound elsewhere
        // (user, 2026-11-07: "hovering over menu options is mcc style now but actually selecting it
        // still plays elden rings select sound").
        ("Play_f000000100", "Play_UI_Select_Item"),
        ("Play_f000060000", "Play_UI_Select_Item"),
        ("Play_f000060010", "Play_UI_Select_Item"),
        ("Play_f000060020", "Play_UI_Select_Item"),
    };
    const float Boost = 9f;

    public static int Build(string erGameDir, string mccDir, string outDir)
    {
        var pak = Path.Combine(mccDir, "MCC", "Content", "Paks", "MCC-WindowsNoEditor.pak");
        var mccBank = ReadPakFile(pak, "MCC/Content/WwiseAudio/Windows/Main_Bank.bnk");
        if (mccBank == null) { Console.WriteLine("menusound: MCC's Main_Bank.bnk not found"); return 2; }
        var mcc = new Bank(mccBank);

        var erBank = TitleScreen.ReadGameFile(erGameDir, "/enus/cs_main.bnk", "BKHD");
        if (erBank == null) { Console.WriteLine("menusound: Elden Ring's enus/cs_main.bnk not found (start the game once with me3)"); return 3; }
        var patched = erBank;
        int done = 0;
        foreach (var (erEvent, mccEvent) in Swaps)
        {
            var mccMedia = mcc.EventMedia(Fnv(mccEvent));
            if (mccMedia.Count == 0) { Console.WriteLine($"menusound: {mccEvent} plays nothing in MCC's bank"); continue; }
            var wem = mcc.Media(mccMedia[0]);
            var er = new Bank(patched);
            var erMedia = er.EventMedia(Fnv(erEvent));
            if (erMedia.Count == 0) { Console.WriteLine($"menusound: {erEvent} not in Elden Ring's bank (game updated?)"); continue; }
            // Layered events (the big confirm plus a small click): only the main (largest) sound is
            // swapped, or MCC's would play twice at once.
            if (erMedia.Count > 1) erMedia = new List<uint> { erMedia.OrderByDescending(m => er.Media(m)?.Length ?? 0).First() };
            patched = er.Replace(new HashSet<uint>(erMedia), wem, Boost);
            Console.WriteLine($"menusound: {erEvent} (media {string.Join(", ", erMedia)}) now plays MCC's {mccEvent} (media {mccMedia[0]}, {wem.Length} bytes) +{Boost} dB");
            done++;
        }
        if (done == 0) return 2;
        var path = Path.Combine(outDir, "sd", "enus", "cs_main.bnk");
        Directory.CreateDirectory(Path.GetDirectoryName(path));
        File.WriteAllBytes(path, patched);
        Console.WriteLine($"menusound: {done} of {Swaps.Length} menu sounds swapped -> {path}");
        return 0;
    }

    static uint Fnv(string name)
    {
        uint h = 2166136261;
        foreach (var c in Encoding.ASCII.GetBytes(name.ToLowerInvariant())) h = unchecked(h * 16777619) ^ c;
        return h;
    }

    /// <summary>One file from an Unreal .pak (v7, unencrypted index, stored uncompressed).</summary>
    static byte[] ReadPakFile(string pak, string name)
    {
        if (!File.Exists(pak)) return null;
        using var f = File.OpenRead(pak);
        var foot = new byte[61];
        f.Seek(-61, SeekOrigin.End);
        f.ReadExactly(foot);
        if (BinaryPrimitives.ReadUInt32LittleEndian(foot.AsSpan(17)) != 0x5A6F12E1 || foot[16] != 0) return null;
        long indexOff = BinaryPrimitives.ReadInt64LittleEndian(foot.AsSpan(25));
        long indexSize = BinaryPrimitives.ReadInt64LittleEndian(foot.AsSpan(33));
        var idx = new byte[indexSize];
        f.Seek(indexOff, SeekOrigin.Begin);
        f.ReadExactly(idx);
        int o = 0;
        string Str()
        {
            int n = BinaryPrimitives.ReadInt32LittleEndian(idx.AsSpan(o));
            o += 4;
            string s;
            if (n < 0) { s = Encoding.Unicode.GetString(idx, o, -2 * n); o += -2 * n; }
            else { s = Encoding.Latin1.GetString(idx, o, n); o += n; }
            return s.TrimEnd('\0');
        }
        Str(); // mount point
        int count = BinaryPrimitives.ReadInt32LittleEndian(idx.AsSpan(o));
        o += 4;
        for (int i = 0; i < count; i++)
        {
            var n = Str();
            long off = BinaryPrimitives.ReadInt64LittleEndian(idx.AsSpan(o));
            long size = BinaryPrimitives.ReadInt64LittleEndian(idx.AsSpan(o + 8));
            int comp = BinaryPrimitives.ReadInt32LittleEndian(idx.AsSpan(o + 24));
            o += 28 + 20;
            if (comp != 0) o += 4 + 16 * BinaryPrimitives.ReadInt32LittleEndian(idx.AsSpan(o));
            o += 1 + 4;
            if (!n.Equals(name, StringComparison.OrdinalIgnoreCase)) continue;
            if (comp != 0) return null;
            var data = new byte[size];
            f.Seek(off + 53, SeekOrigin.Begin);
            f.ReadExactly(data);
            return data;
        }
        return null;
    }

    /// <summary>A Wwise bank (2019, v132-135): sections, embedded media, HIRC objects.</summary>
    sealed class Bank
    {
        readonly List<(string tag, byte[] body)> sections = new();
        readonly Dictionary<uint, (int off, int size)> didx = new();
        readonly List<(uint id, int off, int size)> didxOrder = new();
        readonly byte[] data;
        readonly Dictionary<uint, (byte type, byte[] body)> objs = new();
        readonly byte[] hirc;

        public Bank(byte[] b)
        {
            for (int o = 0; o + 8 <= b.Length;)
            {
                var tag = Encoding.ASCII.GetString(b, o, 4);
                int n = BinaryPrimitives.ReadInt32LittleEndian(b.AsSpan(o + 4));
                sections.Add((tag, b.AsSpan(o + 8, n).ToArray()));
                o += 8 + n;
            }
            var d = Section("DIDX");
            for (int i = 0; i + 12 <= d.Length; i += 12)
            {
                uint id = BinaryPrimitives.ReadUInt32LittleEndian(d.AsSpan(i));
                int off = BinaryPrimitives.ReadInt32LittleEndian(d.AsSpan(i + 4)), size = BinaryPrimitives.ReadInt32LittleEndian(d.AsSpan(i + 8));
                didx[id] = (off, size);
                didxOrder.Add((id, off, size));
            }
            data = Section("DATA");
            hirc = Section("HIRC");
            int count = BinaryPrimitives.ReadInt32LittleEndian(hirc);
            for (int i = 0, p = 4; i < count; i++)
            {
                byte t = hirc[p];
                int size = BinaryPrimitives.ReadInt32LittleEndian(hirc.AsSpan(p + 1));
                uint id = BinaryPrimitives.ReadUInt32LittleEndian(hirc.AsSpan(p + 5));
                objs[id] = (t, hirc.AsSpan(p + 9, size - 4).ToArray());
                p += 5 + size;
            }
        }

        byte[] Section(string tag) => sections.FirstOrDefault(s => s.tag == tag).body ?? Array.Empty<byte>();

        public byte[] Media(uint id) => didx.TryGetValue(id, out var e) ? data.AsSpan(e.off, e.size).ToArray() : null;

        /// <summary>The embedded media an event plays: its play actions' targets, down through
        /// containers (their child list: a u32 count and ids at the end of the body) to sounds.</summary>
        public List<uint> EventMedia(uint ev)
        {
            var media = new List<uint>();
            if (!objs.TryGetValue(ev, out var e) || e.type != 4) return media;
            int k = e.body[0];
            for (int j = 0; j < k; j++)
            {
                uint aid = BinaryPrimitives.ReadUInt32LittleEndian(e.body.AsSpan(1 + 4 * j));
                if (!objs.TryGetValue(aid, out var a) || a.type != 3) continue;
                ushort atype = BinaryPrimitives.ReadUInt16LittleEndian(a.body);
                if (atype >> 8 != 0x04) continue; // play
                Sounds(BinaryPrimitives.ReadUInt32LittleEndian(a.body.AsSpan(2)), media, new HashSet<uint>());
            }
            return media.Distinct().ToList();
        }

        void Sounds(uint id, List<uint> media, HashSet<uint> seen)
        {
            if (!seen.Add(id) || !objs.TryGetValue(id, out var o)) return;
            if (o.type == 2)
            {
                uint m = BinaryPrimitives.ReadUInt32LittleEndian(o.body.AsSpan(5));
                if (didx.ContainsKey(m)) media.Add(m);
                return;
            }
            if (o.type is not (5 or 6 or 9)) return;
            for (int k = o.body.Length - 8; k > 0; k--)
            {
                int c = BinaryPrimitives.ReadInt32LittleEndian(o.body.AsSpan(k));
                if (c <= 0 || c >= 256 || k + 4 + 4 * c > o.body.Length) continue;
                var ids = Enumerable.Range(0, c).Select(i => BinaryPrimitives.ReadUInt32LittleEndian(o.body.AsSpan(k + 4 + 4 * i))).ToList();
                if (!ids.All(x => objs.TryGetValue(x, out var ch) && ch.type is 2 or 5 or 6 or 9)) continue;
                foreach (var x in ids) Sounds(x, media, seen);
                return;
            }
        }

        /// <summary>The bank with `ids`' media replaced by `wem` (DIDX / DATA rebuilt, 16-byte aligned),
        /// the sounds playing them resized and their volume (property 0) set to `volume` dB.</summary>
        public byte[] Replace(HashSet<uint> ids, byte[] wem, float volume)
        {
            var newData = new MemoryStream();
            var newDidx = new MemoryStream();
            var sizes = new Dictionary<uint, int>();
            foreach (var (id, off, size) in didxOrder)
            {
                var blob = ids.Contains(id) ? wem : data.AsSpan(off, size).ToArray();
                while (newData.Length % 16 != 0) newData.WriteByte(0);
                Span<byte> e = stackalloc byte[12];
                BinaryPrimitives.WriteUInt32LittleEndian(e, id);
                BinaryPrimitives.WriteInt32LittleEndian(e[4..], (int)newData.Length);
                BinaryPrimitives.WriteInt32LittleEndian(e[8..], blob.Length);
                newDidx.Write(e);
                newData.Write(blob);
                sizes[id] = blob.Length;
            }
            var newHirc = new MemoryStream();
            newHirc.Write(hirc, 0, 4);
            int count = BinaryPrimitives.ReadInt32LittleEndian(hirc);
            for (int i = 0, p = 4; i < count; i++)
            {
                int size = BinaryPrimitives.ReadInt32LittleEndian(hirc.AsSpan(p + 1));
                var obj = hirc.AsSpan(p, 5 + size).ToArray();
                if (obj[0] == 2 && ids.Contains(BinaryPrimitives.ReadUInt32LittleEndian(obj.AsSpan(9 + 5))))
                {
                    uint m = BinaryPrimitives.ReadUInt32LittleEndian(obj.AsSpan(9 + 5));
                    BinaryPrimitives.WriteInt32LittleEndian(obj.AsSpan(9 + 9), sizes[m]);
                    obj = WithVolume(obj, volume);
                }
                newHirc.Write(obj);
                p += 5 + size;
            }
            var outp = new MemoryStream();
            foreach (var (tag, body) in sections)
            {
                var b = tag switch { "DIDX" => newDidx.ToArray(), "DATA" => newData.ToArray(), "HIRC" => newHirc.ToArray(), _ => body };
                outp.Write(Encoding.ASCII.GetBytes(tag));
                Span<byte> n = stackalloc byte[4];
                BinaryPrimitives.WriteInt32LittleEndian(n, b.Length);
                outp.Write(n);
                outp.Write(b);
            }
            return outp.ToArray();
        }

        /// <summary>A sound object (type, size, id, body) with its volume property set: the property
        /// bundle follows the source (14 bytes) and NodeBaseParams' FX flag, FX count (+ a bypass byte
        /// and 7 bytes per FX), attachment flag, bus id, parent id and bit vector.</summary>
        static byte[] WithVolume(byte[] obj, float volume)
        {
            int q = 9 + 14;
            int nfx = obj[q + 1];
            q += 2 + (nfx > 0 ? 1 + 7 * nfx : 0);
            q += 1 + 4 + 4 + 1;
            int n = obj[q];
            var pids = obj.AsSpan(q + 1, n).ToArray();
            int at = Array.IndexOf(pids, (byte)0);
            if (at >= 0)
            {
                BinaryPrimitives.WriteSingleLittleEndian(obj.AsSpan(q + 1 + n + 4 * at), volume);
                return obj;
            }
            var bundle = new List<byte> { (byte)(n + 1), 0 };
            bundle.AddRange(pids);
            var v = new byte[4];
            BinaryPrimitives.WriteSingleLittleEndian(v, volume);
            bundle.AddRange(v);
            bundle.AddRange(obj.AsSpan(q + 1 + n, 4 * n).ToArray());
            var res = obj.Take(q).Concat(bundle).Concat(obj.Skip(q + 1 + n + 4 * n)).ToArray();
            BinaryPrimitives.WriteInt32LittleEndian(res.AsSpan(1), res.Length - 5);
            return res;
        }
    }
}
