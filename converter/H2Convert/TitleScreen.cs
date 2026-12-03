using System.IO;
using System.Buffers.Binary;
using System.IO.Compression;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;

namespace H2Convert;

/// <summary>
/// The HALO RING title screen, built from the player's own Elden Ring: its menu/{hi,low}/01_common.tpf.dcx
/// with the title logo sprite (MENU_Title_EldenRing_01, a 2532x1532 rectangle of the BC7 sheet
/// SB_Title_01) replaced by the HALO RING logo. Only the logo's 4x4 blocks change; every other byte of
/// the texture pack stays as the game shipped it. The result goes in a me3 package folder.
///
/// The archives (Data*.bdt) are read through me3's cache of decrypted indexes (boot boost: a u32 length,
/// then raw Deflate), so me3 must have started the game once. Paths are looked up by Elden Ring's
/// 64-bit path hash (hash * 133 + byte over the lowercased path); each file's encrypted ranges are
/// AES-128-ECB with its own key. The packs are DCX (Oodle Kraken), done with the game's own
/// oo2core_6_win64.dll.
/// </summary>
internal static class TitleScreen
{
    /// The logo's place in SB_Title_01 per texture quality (Elden Ring 1.17.2's SB_Title_01.layout).
    static readonly (string path, int x, int y)[] Packs =
    {
        ("/menu/hi/01_common.tpf.dcx", 0, 60),
        ("/menu/low/01_common.tpf.dcx", 0, 0),
    };
    const string Sheet = "SB_Title_01";
    const int LogoW = 2532, LogoH = 1532, SheetW = 4096, SheetH = 2048;
    const int DdsHeader = 148;
    const int DxgiBc7 = 98;

    /// <summary>0 built, 3 no me3 cache yet, 2 anything else wrong.</summary>
    public static int Build(string gameDir, string logoPng, string outDir, string dataDir = null)
    {
        var cacheDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "garyttierney", "me3", "cache");
        var caches = Directory.Exists(cacheDir) ? Directory.GetFiles(cacheDir, "*.bhd.zz") : Array.Empty<string>();
        if (caches.Length == 0)
        {
            Console.WriteLine($"title: no me3 index cache in {cacheDir} yet (start the game once with me3, then run Setup again)");
            return 3;
        }
        var oodle = new Oodle(Path.Combine(gameDir, "oo2core_6_win64.dll"));
        var logo = LoadRgba(logoPng, out int lw, out int lh);
        if (lw != LogoW || lh != LogoH) throw new InvalidDataException($"{logoPng} is {lw}x{lh}, expected {LogoW}x{LogoH}");
        Console.WriteLine("title: encoding the HALO RING logo (BC7)...");
        var enc = new BCnEncoder.Encoder.BcEncoder();
        enc.OutputOptions.GenerateMipMaps = false;
        enc.OutputOptions.Format = BCnEncoder.Shared.CompressionFormat.Bc7;
        enc.OutputOptions.Quality = BCnEncoder.Encoder.CompressionQuality.Balanced;
        var logoBlocks = enc.EncodeToRawBytes(logo, LogoW, LogoH, BCnEncoder.Encoder.PixelFormat.Rgba32, 0, out _, out _);
        if (logoBlocks.Length != LogoW / 4 * (LogoH / 4) * 16) throw new InvalidDataException("unexpected BC7 size");

        // Newest index first: me3 keeps the indexes of earlier game versions too, and an old one can
        // still point at an old copy of a file that the archives keep (2026-11-11: the April index gave
        // an outdated menu.msgbnd).
        var bhds = caches.OrderByDescending(File.GetLastWriteTimeUtc).Select(LoadBhd).Where(b => b != null).ToList();
        var bdts = Directory.GetFiles(gameDir, "*.bdt");
        foreach (var (path, x0, y0) in Packs)
        {
            var dcx = ReadArchiveFile(bhds, bdts, path);
            if (dcx == null)
            {
                Console.WriteLine($"title: {path} not found in the game's archives (is me3's cache from this install?)");
                return 2;
            }
            var tpf = DcxDecompress(oodle, dcx);
            var (offset, size) = FindTexture(tpf, Sheet);
            if (size != DdsHeader + SheetW * SheetH || BinaryPrimitives.ReadInt32LittleEndian(tpf.AsSpan(offset + 128)) != DxgiBc7 ||
                BinaryPrimitives.ReadInt32LittleEndian(tpf.AsSpan(offset + 12)) != SheetH || BinaryPrimitives.ReadInt32LittleEndian(tpf.AsSpan(offset + 16)) != SheetW)
                throw new InvalidDataException($"{path}: {Sheet} isn't the {SheetW}x{SheetH} BC7 sheet this build knows (game updated?)");
            var original = (byte[])tpf.Clone();
            // The logo's blocks, row by row, into the sheet (1024 blocks of 16 bytes per row).
            int rowBlocks = LogoW / 4;
            for (int by = 0; by < LogoH / 4; by++)
            {
                int dst = offset + DdsHeader + ((y0 / 4 + by) * (SheetW / 4) + x0 / 4) * 16;
                Buffer.BlockCopy(logoBlocks, by * rowBlocks * 16, tpf, dst, rowBlocks * 16);
            }
            var outDcx = DcxCompress(oodle, dcx, tpf);
            // Check: it unpacks to exactly what was meant, and only the logo's bytes differ from the game's.
            var back = DcxDecompress(oodle, outDcx);
            if (!back.AsSpan().SequenceEqual(tpf)) throw new InvalidDataException($"{path}: round trip mismatch");
            long changed = 0, outside = 0;
            int logoStart = offset + DdsHeader + (y0 / 4) * (SheetW / 4) * 16, logoEnd = offset + DdsHeader + ((y0 + LogoH) / 4) * (SheetW / 4) * 16;
            for (int i = 0; i < tpf.Length; i++)
                if (tpf[i] != original[i]) { changed++; if (i < logoStart || i >= logoEnd) outside++; }
            if (outside > 0) throw new InvalidDataException($"{path}: {outside} bytes changed outside the logo");
            var dst2 = Path.Combine(outDir, path.TrimStart('/').Replace('/', Path.DirectorySeparatorChar));
            Directory.CreateDirectory(Path.GetDirectoryName(dst2));
            File.WriteAllBytes(dst2, outDcx);
            Console.WriteLine($"title: {path}: HALO RING logo in ({x0},{y0}); {changed} of {tpf.Length} bytes changed, all inside the logo; {outDcx.Length} bytes written");
        }
        // The graces' texts as Halo 4's Cortana terminals (the mod's terminal.rs draws the terminals). The
        // game reads menu_dlc02 when Shadow of the Erdtree is installed (each DLC binder is a full copy of
        // the menu texts), so all three get the same change.
        foreach (var menuMsg in MenuMsgs)
        {
            var msg = ReadArchiveFile(bhds, bdts, menuMsg);
            if (msg == null)
            {
                Console.WriteLine($"title: {menuMsg} not found in the game's archives: its texts stay");
                continue;
            }
            var bnd = DcxDecompress(oodle, msg);
            var patched = PatchMenuTexts(bnd, out int texts);
            var outMsg = DcxCompress(oodle, msg, patched);
            if (!DcxDecompress(oodle, outMsg).AsSpan().SequenceEqual(patched)) throw new InvalidDataException($"{menuMsg}: round trip mismatch");
            var dst = Path.Combine(outDir, menuMsg.TrimStart('/').Replace('/', Path.DirectorySeparatorChar));
            Directory.CreateDirectory(Path.GetDirectoryName(dst));
            File.WriteAllBytes(dst, outMsg);
            Console.WriteLine($"title: {menuMsg}: {texts} text(s) changed (Upload Cortana, TERMINAL ACTIVATED, THREAT NEUTRALIZED, FIGHT FINISHED); {outMsg.Length} bytes written");
        }
        // The graces' names (the PlaceName texts) for the terminals' rest menu title (the mod's
        // restmenu.rs): grace_names.txt, "id<TAB>name" per line. The DLC binders are full copies.
        if (dataDir != null)
        {
            byte[] item = null;
            string from = null;
            foreach (var p in new[] { "/msg/engus/item_dlc02.msgbnd.dcx", "/msg/engus/item_dlc01.msgbnd.dcx", "/msg/engus/item.msgbnd.dcx" })
                if ((item = ReadArchiveFile(bhds, bdts, p)) != null) { from = p; break; }
            if (item == null)
                Console.WriteLine("title: the item texts weren't found: the rest menu shows FORERUNNER TERMINAL");
            else
            {
                var names = PlaceNames(DcxDecompress(oodle, item));
                Directory.CreateDirectory(dataDir);
                var lines = names.Select(kv => $"{kv.Key}\t{kv.Value.Replace('\n', ' ').Replace('\t', ' ').Trim()}");
                File.WriteAllText(Path.Combine(dataDir, "grace_names.txt"), string.Join("\n", lines) + "\n");
                Console.WriteLine($"title: {names.Count} place names from {from} -> grace_names.txt");
            }
        }
        // The graces themselves off: only the mod's terminals stand there (user, 2026-11-11: "we just
        // need to remove the graces and make the terminals the only thing there").
        const string GraceAsset = "/asset/aeg/aeg099/aeg099_060.geombnd.dcx";
        var grace = ReadArchiveFile(bhds, bdts, GraceAsset);
        if (grace == null)
            Console.WriteLine($"title: {GraceAsset} not found: the graces keep their light");
        else
        {
            var bnd = DcxDecompress(oodle, grace);
            var patched = HideGrace(bnd, out int effects, out int faceSets);
            var outDcx = DcxCompress(oodle, grace, patched);
            if (!DcxDecompress(oodle, outDcx).AsSpan().SequenceEqual(patched)) throw new InvalidDataException($"{GraceAsset}: round trip mismatch");
            var dst = Path.Combine(outDir, GraceAsset.TrimStart('/').Replace('/', Path.DirectorySeparatorChar));
            Directory.CreateDirectory(Path.GetDirectoryName(dst));
            File.WriteAllBytes(dst, outDcx);
            Console.WriteLine($"title: {GraceAsset}: {effects} effect event(s) muted, {faceSets} face set(s) emptied; {outDcx.Length} bytes written");
        }
        HideLevers(oodle, bhds, bdts, outDir, dataDir);
        return 0;
    }

    /// Elden Ring's levers: every asset whose object act (ObjActParam, numbered after the model) has a
    /// "Pull lever" / "Push lever" action button (ActionButtonText 3000 / 3010), read from the game's
    /// params in game (1.17.2, 2026-11-22; the mod's lever.rs logs the same list), plus AEG227_090
    /// (Leyndell, set up by its event script).
    static readonly string[] LeverModels =
    {
        "AEG001_200", "AEG027_002", "AEG027_080", "AEG027_115", "AEG030_183", "AEG099_026", "AEG099_182", "AEG219_010",
        "AEG219_030", "AEG227_050", "AEG227_051", "AEG227_052", "AEG227_090", "AEG239_020", "AEG239_021", "AEG257_002",
        "AEG267_023", "AEG267_038", "AEG277_000", "AEG277_021", "AEG277_081", "AEG300_500", "AEG300_510", "AEG302_420",
        "AEG304_873", "AEG324_012", "AEG324_051", "AEG331_312", "AEG350_003", "AEG350_021", "AEG370_502", "AEG394_051",
        "AEG417_009", "AEG427_015", "AEG427_019", "AEG427_023", "AEG427_024", "AEG427_038", "AEG447_054", "AEG447_115",
        "AEG449_011", "AEG449_026", "AEG464_009", "AEG464_016", "AEG464_019", "AEG464_021", "AEG464_026", "AEG464_061",
    };
    /// Bigger than this (the model's bounding box, any side, m) isn't just a lever (a lift or a gate with
    /// its lever built in): left as it is, so nothing but the lever disappears.
    const float LeverMaxSize = 2.5f;

    /// The levers drawing nothing (user, 2026-11-21: "i want levers ... replaced with the halo 4 buttons
    /// with the button press animation"; the mod's lever.rs draws the buttons): each lever-sized lever
    /// model's face sets emptied, as the graces' (its animation, collision and object act stay: the game
    /// still pulls it). The models hidden go to levers.txt in the data folder, which lever.rs reads.
    static void HideLevers(Oodle oodle, List<Dictionary<ulong, Entry>> bhds, string[] bdts, string outDir, string dataDir)
    {
        var hidden = new List<string>();
        int missing = 0;
        foreach (var model in LeverModels)
        {
            var path = $"/asset/aeg/{model[..6].ToLowerInvariant()}/{model.ToLowerInvariant()}.geombnd.dcx";
            var dcx = ReadArchiveFile(bhds, bdts, path);
            if (dcx == null) { missing++; continue; }
            var bnd = (byte[])DcxDecompress(oodle, dcx).Clone();
            float size = 0;
            int faceSets = 0;
            foreach (var (name, off) in Bnd4Files(bnd, 0))
                if (name.EndsWith(".flver", StringComparison.OrdinalIgnoreCase)) size = Math.Max(size, FlverSize(bnd, off));
            if (size > LeverMaxSize)
            {
                Console.WriteLine($"title: lever {model}: its model is {size:F1} m across, more than a lever: left as it is");
                continue;
            }
            foreach (var (name, off) in Bnd4Files(bnd, 0))
                if (name.EndsWith(".flver", StringComparison.OrdinalIgnoreCase)) faceSets += EmptyFlver(bnd, off);
            var outDcx = DcxCompress(oodle, dcx, bnd);
            if (!DcxDecompress(oodle, outDcx).AsSpan().SequenceEqual(bnd)) throw new InvalidDataException($"{path}: round trip mismatch");
            var dst = Path.Combine(outDir, path.TrimStart('/').Replace('/', Path.DirectorySeparatorChar));
            Directory.CreateDirectory(Path.GetDirectoryName(dst));
            File.WriteAllBytes(dst, outDcx);
            hidden.Add(model);
            Console.WriteLine($"title: lever {model} ({size:F1} m): {faceSets} face set(s) emptied");
        }
        Console.WriteLine($"title: {hidden.Count} lever model(s) hidden for the Halo 4 buttons ({missing} not in this game's archives)");
        if (dataDir != null)
        {
            Directory.CreateDirectory(dataDir);
            File.WriteAllText(Path.Combine(dataDir, "levers.txt"), string.Join("\n", hidden) + "\n");
        }
    }

    /// A FLVER2 model's bounding box's biggest side (m): min at 0x28, max at 0x34.
    static float FlverSize(byte[] b, int at)
    {
        if (Encoding.ASCII.GetString(b, at, 5) != "FLVER") return 0;
        float F(int o) => BinaryPrimitives.ReadSingleLittleEndian(b.AsSpan(at + o));
        return Math.Max(F(0x34) - F(0x28), Math.Max(F(0x38) - F(0x2C), F(0x3C) - F(0x30)));
    }

    /// The grace asset (aeg099_060.geombnd: its model and its animation bundle) drawing nothing: every
    /// effect event of its animations (TAE type 96: the lit grace's gold light 1011, its lighting-up and
    /// resting bursts 1000-1002 ...) gets effect id -1, and every face set of its model 0 indices. All in
    /// place (no size changes); its collision (a separate file) and the game's grace logic stay.
    static byte[] HideGrace(byte[] bnd, out int effects, out int faceSets)
    {
        effects = faceSets = 0;
        var b = (byte[])bnd.Clone();
        foreach (var (name, off) in Bnd4Files(b, 0))
        {
            if (name.EndsWith(".anibnd", StringComparison.OrdinalIgnoreCase))
            {
                foreach (var (inner, ioff) in Bnd4Files(b, off))
                    if (inner.EndsWith(".tae", StringComparison.OrdinalIgnoreCase)) effects += MuteTaeEffects(b, ioff);
            }
            else if (name.EndsWith(".flver", StringComparison.OrdinalIgnoreCase)) faceSets += EmptyFlver(b, off);
        }
        return b;
    }

    /// A BND4's files (names, absolute offsets of their data) for a BND4 starting at `at` in `b`.
    static IEnumerable<(string name, int off)> Bnd4Files(byte[] b, int at)
    {
        if (Encoding.ASCII.GetString(b, at, 4) != "BND4") yield break;
        int count = BinaryPrimitives.ReadInt32LittleEndian(b.AsSpan(at + 0x0C));
        int fhs = (int)BinaryPrimitives.ReadInt64LittleEndian(b.AsSpan(at + 0x20));
        for (int i = 0; i < count; i++)
        {
            int h = at + 0x40 + i * fhs;
            int off = (int)BinaryPrimitives.ReadUInt32LittleEndian(b.AsSpan(h + 0x18));
            int nameOff = (int)BinaryPrimitives.ReadUInt32LittleEndian(b.AsSpan(h + 0x20));
            int e = at + nameOff;
            while (b[e] != 0 || b[e + 1] != 0) e += 2;
            yield return (Encoding.Unicode.GetString(b, at + nameOff, e - at - nameOff), at + off);
        }
    }

    /// A TAE's (64-bit, DS3 / Elden Ring layout) effect events (type 96) pointed at no effect (-1).
    static int MuteTaeEffects(byte[] b, int at)
    {
        if (Encoding.ASCII.GetString(b, at, 4) != "TAE ") return 0;
        long I64(long o) => BinaryPrimitives.ReadInt64LittleEndian(b.AsSpan((int)(at + o)));
        int I32(long o) => BinaryPrimitives.ReadInt32LittleEndian(b.AsSpan((int)(at + o)));
        int n = 0, anims = I32(0x54);
        long animsOff = I64(0x58);
        for (int a = 0; a < anims; a++)
        {
            long aoff = I64(animsOff + a * 16 + 8);
            long headers = I64(aoff);
            int count = I32(aoff + 0x20);
            for (int e = 0; e < count; e++)
            {
                long data = I64(headers + e * 24 + 16);
                if (I32(data) != 96) continue;
                long prm = I64(data + 8);
                BinaryPrimitives.WriteInt32LittleEndian(b.AsSpan((int)(at + prm)), -1);
                n++;
            }
        }
        return n;
    }

    /// A FLVER2 model drawing nothing: every face set's index count 0 (header 0x80, then dummies 0x40,
    /// materials 0x20, bones 0x80, meshes 0x30 each, then the face sets, 0x20 each, count at +8).
    static int EmptyFlver(byte[] b, int at)
    {
        if (Encoding.ASCII.GetString(b, at, 5) != "FLVER") return 0;
        int I32(int o) => BinaryPrimitives.ReadInt32LittleEndian(b.AsSpan(at + o));
        int dummies = I32(20), materials = I32(24), bones = I32(28), meshes = I32(32), faceSets = I32(80);
        int off = at + 0x80 + dummies * 0x40 + materials * 0x20 + bones * 0x80 + meshes * 0x30;
        for (int i = 0; i < faceSets; i++) BinaryPrimitives.WriteInt32LittleEndian(b.AsSpan(off + i * 0x20 + 8), 0);
        return faceSets;
    }

    /// Every PlaceName FMG's texts in a msgbnd (BND4 of FMGs), by id (the first copy of an id wins).
    static SortedDictionary<int, string> PlaceNames(byte[] bnd)
    {
        var names = new SortedDictionary<int, string>();
        if (Encoding.ASCII.GetString(bnd, 0, 4) != "BND4") throw new InvalidDataException("item texts: not a BND4");
        int count = BinaryPrimitives.ReadInt32LittleEndian(bnd.AsSpan(0x0C));
        int fhs = (int)BinaryPrimitives.ReadInt64LittleEndian(bnd.AsSpan(0x20));
        for (int i = 0; i < count; i++)
        {
            int h = 0x40 + i * fhs;
            long size = BinaryPrimitives.ReadInt64LittleEndian(bnd.AsSpan(h + 8));
            int off = (int)BinaryPrimitives.ReadUInt32LittleEndian(bnd.AsSpan(h + 0x18));
            int nameOff = (int)BinaryPrimitives.ReadUInt32LittleEndian(bnd.AsSpan(h + 0x20));
            int e = nameOff;
            while (bnd[e] != 0 || bnd[e + 1] != 0) e += 2;
            var stem = Path.GetFileNameWithoutExtension(Encoding.Unicode.GetString(bnd, nameOff, e - nameOff).Replace('\\', '/').Split('/').Last());
            if (!stem.StartsWith("PlaceName", StringComparison.OrdinalIgnoreCase)) continue;
            var fmg = bnd.AsSpan(off, (int)size);
            int groups = BinaryPrimitives.ReadInt32LittleEndian(fmg.Slice(0x0C));
            long soff = BinaryPrimitives.ReadInt64LittleEndian(fmg.Slice(0x18));
            for (int g = 0; g < groups; g++)
            {
                int p = 0x28 + g * 0x10;
                int first = BinaryPrimitives.ReadInt32LittleEndian(fmg.Slice(p)), firstId = BinaryPrimitives.ReadInt32LittleEndian(fmg.Slice(p + 4)), lastId = BinaryPrimitives.ReadInt32LittleEndian(fmg.Slice(p + 8));
                for (int k = 0; k <= lastId - firstId; k++)
                {
                    long so = BinaryPrimitives.ReadInt64LittleEndian(fmg.Slice((int)soff + (first + k) * 8));
                    if (so <= 0) continue;
                    int s = (int)so, t = s;
                    while (fmg[t] != 0 || fmg[t + 1] != 0) t += 2;
                    var text = Encoding.Unicode.GetString(fmg.Slice(s, t - s));
                    if (text.Length > 0) names.TryAdd(firstId + k, text);
                }
            }
        }
        return names;
    }

    /// Halo 4's Cortana terminals in place of the graces (user, 2026-11-11: "a new prompt that instead of
    /// saying 'touch grace' its 'upload cortana'. instead of 'lost grace discovered' put 'Terminal
    /// activated'"): English menu texts (msg/engus/menu.msgbnd.dcx), by FMG and text id.
    static readonly (string fmg, int id, string text)[] MenuTexts =
    {
        ("ActionButtonText", 1800, "Upload Cortana"),  // "Touch grace"
        ("ActionButtonText", 1810, "Upload Cortana"),  // "Rest at site of grace"
        ("GR_MenuText", 331311, "<font color=\"#4FB4FF\">TERMINAL ACTIVATED</font>"), // "LOST GRACE DISCOVERED", in blue
        // Every boss's banner (user, 2026-11-14: "change all boss slain messges with 'Threat Neutralized'
        // with halos blue text").
        ("GR_MenuText", 331301, "<font color=\"#4FB4FF\">THREAT NEUTRALIZED</font>"), // "DEMIGOD FELLED"
        ("GR_MenuText", 331302, "<font color=\"#4FB4FF\">THREAT NEUTRALIZED</font>"), // "LEGEND FELLED"
        ("GR_MenuText", 331303, "<font color=\"#4FB4FF\">THREAT NEUTRALIZED</font>"), // "GREAT ENEMY FELLED"
        ("GR_MenuText", 331304, "<font color=\"#4FB4FF\">THREAT NEUTRALIZED</font>"), // "ENEMY FELLED"
        // ... except the gods' (user: "exceptions being the 'God Slain' texts. I want thet to say 'Fight
        // Finished'", "in halo blue obviously").
        ("GR_MenuText", 331322, "<font color=\"#4FB4FF\">FIGHT FINISHED</font>"), // "GOD SLAIN"
    };
    static readonly string[] MenuMsgs =
    {
        "/msg/engus/menu.msgbnd.dcx", "/msg/engus/menu_dlc01.msgbnd.dcx", "/msg/engus/menu_dlc02.msgbnd.dcx",
    };

    /// The binder (BND4) with those texts changed: a changed FMG is added at the binder's end (its file
    /// entry points there; the old copy stays unused), so no other file moves. BND4 file entries (36
    /// bytes from 0x40): flags, -1, compressed size i64 (+8), size i64 (+0x10), data offset u32
    /// (+0x18), id (+0x1C), name offset u32 (+0x20).
    static byte[] PatchMenuTexts(byte[] bnd, out int changed)
    {
        changed = 0;
        if (Encoding.ASCII.GetString(bnd, 0, 4) != "BND4") throw new InvalidDataException("menu texts: not a BND4");
        int count = BinaryPrimitives.ReadInt32LittleEndian(bnd.AsSpan(0x0C));
        int fhs = (int)BinaryPrimitives.ReadInt64LittleEndian(bnd.AsSpan(0x20));
        var outBuf = new List<byte>(bnd);
        for (int i = 0; i < count; i++)
        {
            int h = 0x40 + i * fhs;
            long size = BinaryPrimitives.ReadInt64LittleEndian(bnd.AsSpan(h + 8));
            int off = (int)BinaryPrimitives.ReadUInt32LittleEndian(bnd.AsSpan(h + 0x18));
            int nameOff = (int)BinaryPrimitives.ReadUInt32LittleEndian(bnd.AsSpan(h + 0x20));
            int e = nameOff;
            while (bnd[e] != 0 || bnd[e + 1] != 0) e += 2;
            var name = Encoding.Unicode.GetString(bnd, nameOff, e - nameOff);
            var stem = Path.GetFileNameWithoutExtension(name.Replace('\\', '/').Split('/').Last());
            var edits = MenuTexts.Where(t => t.fmg == stem).ToList();
            if (edits.Count == 0) continue;
            var fmg = PatchFmg(bnd.AsSpan(off, (int)size).ToArray(), edits, ref changed);
            while (outBuf.Count % 16 != 0) outBuf.Add(0);
            int newOff = outBuf.Count;
            outBuf.AddRange(fmg);
            var buf = outBuf;
            void W64(int at, long v) { var b = BitConverter.GetBytes(v); for (int k = 0; k < 8; k++) buf[at + k] = b[k]; }
            void W32(int at, uint v) { var b = BitConverter.GetBytes(v); for (int k = 0; k < 4; k++) buf[at + k] = b[k]; }
            W64(h + 8, fmg.Length);
            W64(h + 0x10, fmg.Length);
            W32(h + 0x18, (uint)newOff);
        }
        return outBuf.ToArray();
    }

    /// An FMG (version 2) with entries pointing at new strings added at its end. Layout: file size i32
    /// (+4), group count (+0x0C), string offsets table i64 (+0x18), groups from +0x28 (first index,
    /// first id, last id, pad), offsets i64 from the FMG's start.
    static byte[] PatchFmg(byte[] fmg, List<(string fmg, int id, string text)> edits, ref int changed)
    {
        int groups = BinaryPrimitives.ReadInt32LittleEndian(fmg.AsSpan(0x0C));
        long soff = BinaryPrimitives.ReadInt64LittleEndian(fmg.AsSpan(0x18));
        var buf = new List<byte>(fmg);
        foreach (var edit in edits)
        {
            int index = -1;
            for (int g = 0; g < groups && index < 0; g++)
            {
                int p = 0x28 + g * 0x10;
                int first = BinaryPrimitives.ReadInt32LittleEndian(fmg.AsSpan(p)), firstId = BinaryPrimitives.ReadInt32LittleEndian(fmg.AsSpan(p + 4)), lastId = BinaryPrimitives.ReadInt32LittleEndian(fmg.AsSpan(p + 8));
                if (edit.id >= firstId && edit.id <= lastId) index = first + (edit.id - firstId);
            }
            if (index < 0) { Console.WriteLine($"title: {edit.fmg} has no text {edit.id}"); continue; }
            while (buf.Count % 2 != 0) buf.Add(0);
            long at = buf.Count;
            buf.AddRange(Encoding.Unicode.GetBytes(edit.text + "\0"));
            var b = BitConverter.GetBytes(at);
            for (int k = 0; k < 8; k++) buf[(int)soff + index * 8 + k] = b[k];
            changed++;
        }
        var size = BitConverter.GetBytes(buf.Count);
        for (int k = 0; k < 4; k++) buf[4 + k] = size[k];
        return buf.ToArray();
    }

    /// <summary>One file from Elden Ring's archives (through me3's index cache) whose first 4 bytes are
    /// `magic`, or null.</summary>
    public static byte[] ReadGameFile(string gameDir, string path, string magic)
    {
        var cacheDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "garyttierney", "me3", "cache");
        if (!Directory.Exists(cacheDir)) return null;
        var bhds = Directory.GetFiles(cacheDir, "*.bhd.zz").Select(LoadBhd).Where(b => b != null).ToList();
        var bdts = Directory.GetFiles(gameDir, "*.bdt", SearchOption.AllDirectories);
        return ReadArchiveFile(bhds, bdts, path, magic);
    }

    /// <summary>`erfile game_dir out_dir magic path...`: copies files out of Elden Ring's archives
    /// (through me3's index cache) whose first 4 bytes are `magic` (BKHD for sound banks). Research.</summary>
    public static int Extract(string gameDir, string outDir, string magic, string[] paths)
    {
        // "DCX\0" typed on a command line: the backslash-zero is the NUL of DCX's magic.
        magic = magic.Replace("\\0", "\0");
        var cacheDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "garyttierney", "me3", "cache");
        var bhds = Directory.GetFiles(cacheDir, "*.bhd.zz").Select(LoadBhd).Where(b => b != null).ToList();
        // The sound archives (sd.bdt, sd_dlc02.bdt) are in Game\sd.
        var bdts = Directory.GetFiles(gameDir, "*.bdt", SearchOption.AllDirectories);
        Directory.CreateDirectory(outDir);
        int found = 0;
        foreach (var path in paths)
        {
            var data = ReadArchiveFile(bhds, bdts, path, magic);
            ulong h = PathHash(path);
            var hits = bhds.Select((b, i) => b.TryGetValue(h, out var e) ? $"bhd {i} ({e.Padded} bytes)" : null).Where(x => x != null).ToList();
            Console.WriteLine($"{path}: {(data == null ? "not found" : data.Length + " bytes")}; hash {h:x16} in {(hits.Count == 0 ? "no index" : string.Join(", ", hits))}");
            if (data == null) continue;
            File.WriteAllBytes(Path.Combine(outDir, Path.GetFileName(path)), data);
            found++;
        }
        return found > 0 ? 0 : 2;
    }

    // ---------------------------------------------------------------- archives

    sealed class Entry { public long Padded, Unpadded, Offset; public byte[] Key; public List<(long start, long end)> Ranges = new(); }

    static Dictionary<ulong, Entry> LoadBhd(string zz)
    {
        var raw = File.ReadAllBytes(zz);
        int n = BinaryPrimitives.ReadInt32LittleEndian(raw);
        var data = new byte[n];
        using (var ds = new DeflateStream(new MemoryStream(raw, 4, raw.Length - 4), CompressionMode.Decompress))
        {
            int got = 0;
            while (got < n) { int r = ds.Read(data, got, n - got); if (r <= 0) break; got += r; }
            if (got != n) return null;
        }
        if (Encoding.ASCII.GetString(data, 0, 4) != "BHD5") return null;
        var map = new Dictionary<ulong, Entry>();
        int buckets = BinaryPrimitives.ReadInt32LittleEndian(data.AsSpan(0x10)), bucketsOff = BinaryPrimitives.ReadInt32LittleEndian(data.AsSpan(0x14));
        for (int b = 0; b < buckets; b++)
        {
            int count = BinaryPrimitives.ReadInt32LittleEndian(data.AsSpan(bucketsOff + b * 8)), off = BinaryPrimitives.ReadInt32LittleEndian(data.AsSpan(bucketsOff + b * 8 + 4));
            for (int i = 0; i < count; i++)
            {
                var e = data.AsSpan(off + i * 40);
                ulong hash = BinaryPrimitives.ReadUInt64LittleEndian(e);
                var en = new Entry
                {
                    Padded = BinaryPrimitives.ReadUInt32LittleEndian(e[8..]),
                    Unpadded = BinaryPrimitives.ReadUInt32LittleEndian(e[12..]),
                    Offset = BinaryPrimitives.ReadInt64LittleEndian(e[16..]),
                };
                long aesOff = BinaryPrimitives.ReadInt64LittleEndian(e[32..]);
                if (aesOff > 0)
                {
                    en.Key = data.AsSpan((int)aesOff, 16).ToArray();
                    int rc = BinaryPrimitives.ReadInt32LittleEndian(data.AsSpan((int)aesOff + 16));
                    for (int r = 0; r < rc; r++)
                        en.Ranges.Add((BinaryPrimitives.ReadInt64LittleEndian(data.AsSpan((int)aesOff + 20 + r * 16)), BinaryPrimitives.ReadInt64LittleEndian(data.AsSpan((int)aesOff + 28 + r * 16))));
                }
                map.TryAdd(hash, en);
            }
        }
        return map;
    }

    static ulong PathHash(string path)
    {
        ulong h = 0;
        foreach (var c in Encoding.UTF8.GetBytes(path.ToLowerInvariant().Replace('\\', '/'))) h = unchecked(h * 133 + c);
        return h;
    }

    static byte[] ReadArchiveFile(List<Dictionary<ulong, Entry>> bhds, string[] bdts, string path, string magic = "DCX\0")
    {
        ulong h = PathHash(path);
        foreach (var bhd in bhds)
        {
            if (!bhd.TryGetValue(h, out var e)) continue;
            // Which archive: the one where it decrypts to a DCX file.
            foreach (var bdt in bdts)
            {
                if (new FileInfo(bdt).Length < e.Offset + e.Padded) continue;
                var buf = new byte[e.Padded];
                using (var f = File.OpenRead(bdt)) { f.Seek(e.Offset, SeekOrigin.Begin); f.ReadExactly(buf); }
                if (e.Key != null)
                {
                    using var aes = Aes.Create();
                    aes.Key = e.Key;
                    foreach (var (s, en) in e.Ranges)
                        if (s >= 0 && en > s)
                            aes.DecryptEcb(buf.AsSpan((int)s, (int)(en - s)), buf.AsSpan((int)s, (int)(en - s)), PaddingMode.None);
                }
                if (Encoding.ASCII.GetString(buf, 0, 4) == magic)
                    return e.Unpadded > 0 ? buf.AsSpan(0, (int)e.Unpadded).ToArray() : buf;
                if (Environment.GetEnvironmentVariable("ERFILE_DEBUG") == "1")
                    Console.WriteLine($"  {Path.GetFileName(bdt)} @0x{e.Offset:X}: {Convert.ToHexString(buf.AsSpan(0, Math.Min(16, buf.Length)))} key {(e.Key != null)} ranges {e.Ranges.Count}");
            }
        }
        return null;
    }

    // ---------------------------------------------------------------- DCX (Oodle Kraken) and TPF

    const int DcxData = 0x4C;

    static byte[] DcxDecompress(Oodle o, byte[] dcx)
    {
        if (Encoding.ASCII.GetString(dcx, 0x28, 4) != "KRAK") throw new InvalidDataException("not a DCX_KRAK file");
        int raw = BinaryPrimitives.ReadInt32BigEndian(dcx.AsSpan(0x1C)), comp = BinaryPrimitives.ReadInt32BigEndian(dcx.AsSpan(0x20));
        var src = dcx.AsSpan(DcxData, comp).ToArray();
        var dst = new byte[raw];
        long n = o.Decompress(src, src.Length, dst, raw, 1, 0, 0, IntPtr.Zero, 0, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, 0, 3);
        if (n != raw) throw new InvalidDataException($"Oodle decompressed {n} of {raw} bytes");
        return dst;
    }

    /// The game's own DCX header, its compressed size updated. Compressed like SoulsFormats' DCX_KRAK:
    /// Kraken with the library's default options plus seekChunkReset and seekChunkLen 0x40000, so the
    /// stream restarts every 256 KB. Elden Ring decodes big DCX files in independent 256 KB chunks:
    /// a stream without the resets passes OodleLZ_Decompress here but makes the game panic at the
    /// title screen (2026-10-30: the Setup-built HALO RING title crashed every launch).
    static byte[] DcxCompress(Oodle o, byte[] originalDcx, byte[] raw)
    {
        var comp = new byte[raw.Length + raw.Length / 8 + 65536];
        const int Kraken = 8, Normal = 4;
        // OodleLZ_CompressOptions (Oodle 2.6): unused verbosity, minMatchLen, seekChunkReset (+8),
        // seekChunkLen (+12), profile, dictionarySize, spaceSpeedTradeoffBytes, maxHuffmansPerChunk,
        // sendQuantumCRCs, maxLocalDictionarySize, makeLongRangeMatcher, matchTableSizeLog2 (48 bytes).
        var options = Marshal.AllocHGlobal(256);
        long n;
        try
        {
            var defaults = o.GetDefaultOptions(Kraken, Normal);
            var copy = new byte[48];
            Marshal.Copy(defaults, copy, 0, copy.Length);
            Marshal.Copy(copy, 0, options, copy.Length);
            Marshal.WriteInt32(options, 8, 1);        // seekChunkReset
            Marshal.WriteInt32(options, 12, 0x40000); // seekChunkLen
            n = o.Compress(Kraken, raw, raw.Length, comp, Normal, options, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, 0);
        }
        finally { Marshal.FreeHGlobal(options); }
        if (n <= 0) throw new InvalidDataException("Oodle compression failed");
        var outDcx = new byte[DcxData + n];
        Buffer.BlockCopy(originalDcx, 0, outDcx, 0, DcxData);
        BinaryPrimitives.WriteInt32BigEndian(outDcx.AsSpan(0x1C), raw.Length);
        BinaryPrimitives.WriteInt32BigEndian(outDcx.AsSpan(0x20), (int)n);
        Buffer.BlockCopy(comp, 0, outDcx, DcxData, (int)n);
        return outDcx;
    }

    /// A texture's (data offset, size) in a PC TPF.
    static (int offset, int size) FindTexture(byte[] tpf, string name)
    {
        if (Encoding.ASCII.GetString(tpf, 0, 4) != "TPF\0") throw new InvalidDataException("not a TPF");
        int count = BinaryPrimitives.ReadInt32LittleEndian(tpf.AsSpan(8));
        bool utf16 = tpf[0x0E] == 1;
        int p = 0x10;
        for (int i = 0; i < count; i++)
        {
            int off = BinaryPrimitives.ReadInt32LittleEndian(tpf.AsSpan(p)), size = BinaryPrimitives.ReadInt32LittleEndian(tpf.AsSpan(p + 4));
            int nameOff = BinaryPrimitives.ReadInt32LittleEndian(tpf.AsSpan(p + 12));
            int floats = BinaryPrimitives.ReadInt32LittleEndian(tpf.AsSpan(p + 16));
            p += 20;
            if (floats == 1) p += 8 + BinaryPrimitives.ReadInt32LittleEndian(tpf.AsSpan(p + 4));
            string n;
            if (utf16)
            {
                int e = nameOff;
                while (tpf[e] != 0 || tpf[e + 1] != 0) e += 2;
                n = Encoding.Unicode.GetString(tpf, nameOff, e - nameOff);
            }
            else
            {
                int e = nameOff;
                while (tpf[e] != 0) e++;
                n = Encoding.ASCII.GetString(tpf, nameOff, e - nameOff);
            }
            if (n == name) return (off, size);
        }
        throw new InvalidDataException($"no {name} in the TPF");
    }

    static byte[] LoadRgba(string png, out int w, out int h)
    {
        using var bmp = new System.Drawing.Bitmap(png);
        w = bmp.Width; h = bmp.Height;
        var rect = new System.Drawing.Rectangle(0, 0, w, h);
        var bd = bmp.LockBits(rect, System.Drawing.Imaging.ImageLockMode.ReadOnly, System.Drawing.Imaging.PixelFormat.Format32bppArgb);
        var bgra = new byte[w * h * 4];
        for (int y = 0; y < h; y++) Marshal.Copy(bd.Scan0 + y * bd.Stride, bgra, y * w * 4, w * 4);
        bmp.UnlockBits(bd);
        for (int i = 0; i < bgra.Length; i += 4) (bgra[i], bgra[i + 2]) = (bgra[i + 2], bgra[i]);
        return bgra;
    }

    sealed class Oodle
    {
        [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
        public delegate long DecompressFn(byte[] comp, long compLen, byte[] raw, long rawLen, int fuzzSafe, int checkCrc, int verbosity,
            IntPtr decBufBase, long decBufSize, IntPtr callback, IntPtr callbackData, IntPtr decoderMemory, long decoderMemorySize, int threadPhase);
        [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
        public delegate long CompressFn(int compressor, byte[] raw, long rawLen, byte[] comp, int level, IntPtr options,
            IntPtr dictionaryBase, IntPtr lrm, IntPtr scratch, long scratchSize);
        [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
        public delegate IntPtr GetDefaultOptionsFn(int compressor, int level);
        public readonly DecompressFn Decompress;
        public readonly CompressFn Compress;
        /// OodleLZ_CompressOptions_GetDefault: a pointer to the library's default options.
        public readonly GetDefaultOptionsFn GetDefaultOptions;

        public Oodle(string dll)
        {
            if (!File.Exists(dll)) throw new FileNotFoundException($"Elden Ring's Oodle library isn't at {dll}");
            var lib = NativeLibrary.Load(dll);
            Decompress = Marshal.GetDelegateForFunctionPointer<DecompressFn>(NativeLibrary.GetExport(lib, "OodleLZ_Decompress"));
            Compress = Marshal.GetDelegateForFunctionPointer<CompressFn>(NativeLibrary.GetExport(lib, "OodleLZ_Compress"));
            GetDefaultOptions = Marshal.GetDelegateForFunctionPointer<GetDefaultOptionsFn>(NativeLibrary.GetExport(lib, "OodleLZ_CompressOptions_GetDefault"));
        }
    }
}
