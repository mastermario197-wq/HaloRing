using System.Buffers.Binary;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json.Nodes;
using Reclaimer.Blam.Common;

namespace H2Convert;

/// <summary>
/// Halo music for Elden Ring (user, 2026-11-07: "i want to change elden rings OST completely with halo
/// ones", with a list of Elden Ring piece -> Halo album track). `music &lt;Master Chief Collection&gt;
/// &lt;out dir&gt;` writes sounds_music.bin: per track key "music:KEY:in", "music:KEY:loop" (every loop
/// permutation) and "music:KEY:out", Xbox ADPCM, each track brought to the same loudness.
///
/// Album tracks are arrangements of the games' own music cues; each key below names the cue it comes
/// from (found by level and moment, then by the cue's own descriptive names):
/// - Halo CE: MCC's halo1\sound\pc\sounds_music.fsb (FSB5, CELT) through MCC's own fmodex64.dll; the
///   lst index names each piece (sound\old_music\music\&lt;piece&gt;\in, loops, out: the original score).
/// - Halo 2: a level's music looping sound (lsnd), its first track's in / loop / out, read with
///   MccSounds (MCC's sounds_*.dat).
/// - Halo 3, ODST, Reach: a level's music lsnd (or a cinematic's one-shot music sound), through
///   SoundsGen3.Gen3Music (fmod\pc\sfx.fsb, Vorbis).
/// </summary>
internal static class Music
{
    public enum Kind { Ce, Lsnd, Snd }

    public sealed record Source(string Key, string Game, string Map, Kind Kind, string Tag, string Album);

    /// <summary>Every Halo track the mod plays, by key.</summary>
    public static readonly Source[] Tracks =
    {
        // ---- Halo: Combat Evolved (pieces of the original score)
        new("opening_suite", "ce", "", Kind.Ce, @"sound\old_music\music\title1", "Opening Suite (main menu chant)"),
        new("silent_cartographer", "ce", "", Kind.Ce, @"sound\old_music\music\halo_orig", "The Silent Cartographer (beach landing)"),
        new("truth_and_reconciliation", "ce", "", Kind.Ce, @"sound\old_music\music\strnglp3", "Truth and Reconciliation Suite"),
        new("enough_dead_heroes", "ce", "", Kind.Ce, @"sound\old_music\music\battle2_full", "Enough Dead Heroes"),
        new("ambient_wonder", "ce", "", Kind.Ce, @"sound\old_music\music\magic", "Ambient Wonder"),
        new("shadows", "ce", "", Kind.Ce, @"sound\old_music\music\nightmare", "Shadows"),
        new("alien_corridors", "ce", "", Kind.Ce, @"sound\old_music\music\scifi_full", "Alien Corridors"),
        new("perchance_to_dream", "ce", "", Kind.Ce, @"sound\old_music\music\wierd", "Perchance to Dream"),
        new("drumrun", "ce", "", Kind.Ce, @"sound\old_music\music\drmnbss", "Drumrun"),
        new("library_suite", "ce", "", Kind.Ce, @"sound\old_music\music\spooky4", "Library Suite"),
        new("dust_and_echoes", "ce", "", Kind.Ce, @"sound\old_music\music\misc\long", "Dust and Echoes"),
        new("on_a_pale_horse", "ce", "", Kind.Ce, @"sound\old_music\music\mor1", "On a Pale Horse"),
        new("lament_for_jenkins", "ce", "", Kind.Ce, @"sound\old_music\music\string_low1", "Lament for Pvt. Jenkins"),
        new("devils_monsters", "ce", "", Kind.Ce, @"sound\old_music\music\nightmare_perc", "Devils... Monsters..."),
        new("halo", "ce", "", Kind.Ce, @"sound\old_music\music\halo_origwguit", "Halo (main theme)"),
        new("covenant_dance", "ce", "", Kind.Ce, @"sound\old_music\music\jig_lp", "Covenant Dance"),
        new("what_once_was_lost", "ce", "", Kind.Ce, @"sound\old_music\music\nightmare3", "What Once Was Lost"),
        new("walking_away", "ce", "", Kind.Ce, @"sound\old_music\music\rr2cello", "Walking Away (A Walk in the Woods)"),
        // ---- Halo 2 (classic score; the cues' own names)
        new("flawed_legacy", "h2", "04a_gasgiant", Kind.Lsnd, @"scenarios\solo\04a_gasgiant\04a_music\04a_02", "Flawed Legacy"),
        new("odyssey", "h2", "04a_gasgiant", Kind.Lsnd, @"scenarios\solo\04a_gasgiant\04a_music\04a_04", "Odyssey 1st Movement (Follow)"),
        new("heretic_hero", "h2", "05a_deltaapproach", Kind.Lsnd, @"scenarios\solo\05a_deltaapproach\05a_music\05a_04", "Heretic, Hero"),
        new("in_amber_clad", "h2", "05a_deltaapproach", Kind.Lsnd, @"scenarios\solo\05a_deltaapproach\05a_music\05a_05", "In Amber Clad"),
        new("high_charity", "h2", "07b_forerunnership", Kind.Lsnd, @"scenarios\solo\07b_forerunnership\07b_music\07b_04", "High Charity"),
        new("earth_city", "h2", "03b_newmombasa", Kind.Lsnd, @"scenarios\solo\03b_newmombasa\03b_music\03b_03", "Earth City"),
        new("orbit_of_glass", "h2", "06a_sentinelwalls", Kind.Lsnd, @"scenarios\solo\06a_sentinelwalls\06a_music\06a_04", "Orbit of Glass"),
        new("heavy_price_paid", "h2", "08a_deltacliffs", Kind.Lsnd, @"scenarios\solo\08a_deltacliffs\08a_music\08a_01", "Heavy Price Paid"),
        new("last_spartan", "h2", "08a_deltacliffs", Kind.Lsnd, @"scenarios\solo\08a_deltacliffs\08a_music\08a_04", "The Last Spartan"),
        new("blow_me_away", "h2", "07a_highcharity", Kind.Lsnd, @"scenarios\solo\07a_highcharity\07a_music\07a_07", "Blow Me Away"),
        // ---- Halo 3
        new("luck", "h3", "005_intro", Kind.Snd, @"sound\cinematics\010_jungle\010la\music\010la_music_1_3", "Luck"),
        new("gravemind", "h3", "100_citadel", Kind.Lsnd, @"levels\solo\100_citadel\music\100_music_12", "Gravemind"),
        new("this_is_the_hour", "h3", "040_voi", Kind.Lsnd, @"levels\solo\040_voi\music\040_music_13", "This is the Hour"),
        new("out_of_shadow", "h3", "030_outskirts", Kind.Lsnd, @"levels\solo\030_outskirts\music\030_music_02", "Out of Shadow"),
        new("halo_reborn", "h3", "120_halo", Kind.Lsnd, @"levels\solo\120_halo\music\120_music_05", "Halo Reborn"),
        new("movement", "h3", "030_outskirts", Kind.Lsnd, @"sound\game_sfx\ui\main_menu_music\main_menu_music", "Movement (main menu)"),
        new("black_tower", "h3", "100_citadel", Kind.Lsnd, @"levels\solo\100_citadel\music\100_music_06", "Black Tower"),
        new("last_of_the_brave", "h3", "020_base", Kind.Lsnd, @"levels\solo\020_base\music\020_music_01", "Last of the Brave"),
        new("brutes", "h3", "020_base", Kind.Lsnd, @"levels\solo\020_base\music\020_music_11", "Brutes"),
        new("tribute", "h3", "130_epilogue", Kind.Snd, @"sound\cinematics\130_epilogue\130lb\130lb_music_1_4", "Tribute"),
        new("one_final_effort", "h3", "100_citadel", Kind.Lsnd, @"levels\solo\100_citadel\music\100_music_08", "One Final Effort"),
        new("finish_the_fight", "h3", "120_halo", Kind.Lsnd, @"levels\solo\120_halo\music\120_music_15", "Finish the Fight"),
        // ---- Halo 3: ODST
        new("odst_overture", "odst", "h100", Kind.Lsnd, @"sound\music\atlas\menu\menu", "Overture (main menu)"),
        new("deference_for_darkness", "odst", "h100", Kind.Lsnd, @"levels\atlas\h100\music\h100_music100", "Deference for Darkness (Rain)"),
        new("asphalt_and_ablution", "odst", "h100", Kind.Lsnd, @"levels\atlas\h100\music\h100_music110", "Asphalt and Ablution"),
        new("neon_night", "odst", "h100", Kind.Lsnd, @"levels\atlas\h100\music\h100_music120", "Neon Night"),
        new("no_stone_unturned", "odst", "h100", Kind.Lsnd, @"levels\atlas\h100\music\h100_music140", "No Stone Unturned"),
        new("more_than_his_share", "odst", "sc100", Kind.Lsnd, @"levels\atlas\sc100\music\sc100_music01", "More Than His Share"),
        new("the_menagerie", "odst", "sc110", Kind.Lsnd, @"levels\atlas\sc110\music\sc110_music01", "The Menagerie"),
        new("traffic_jam", "odst", "sc120", Kind.Lsnd, @"levels\atlas\sc120\music\sc120_music04", "Traffic Jam"),
        new("the_oni", "odst", "sc130", Kind.Lsnd, @"levels\atlas\sc130\music\sc130_music03", "The Office of Naval Intelligence"),
        new("both_ways", "odst", "sc130", Kind.Lsnd, @"levels\atlas\sc130\music\sc130_music07", "Both Ways (Uphill, Both Ways)"),
        new("special_delivery", "odst", "l300", Kind.Lsnd, @"levels\atlas\l300\music\l300_music06", "Special Delivery"),
        // ---- Halo: Reach
        new("reach_overture", "reach", "m10", Kind.Lsnd, @"sound\music\alpha_main_menu\alpha_main_menu", "Overture (main menu)"),
        new("winter_contingency", "reach", "m10", Kind.Lsnd, @"levels\solo\m10\music\m10_music01", "Winter Contingency"),
        new("oni_sword_base", "reach", "m20", Kind.Lsnd, @"levels\solo\m20\music\m20_music01", "ONI Sword Base (Sword Control)"),
        new("at_any_cost", "reach", "m20", Kind.Lsnd, @"levels\solo\m20\music\m20_music05", "At Any Cost"),
        new("nightfall", "reach", "m30", Kind.Lsnd, @"levels\solo\m30\music\m30_music01", "Nightfall"),
        new("tip_of_the_spear", "reach", "m70_a", Kind.Snd, @"sound\cinematics\m70\m70_credits\m70_credits_music", "Tip of the Spear"),
        new("long_night_of_solace", "reach", "m45", Kind.Lsnd, @"levels\solo\m45\music\m45_music_10", "Long Night of Solace"),
        new("exodus", "reach", "m50", Kind.Lsnd, @"levels\solo\m50\music\m50_music_08", "Exodus"),
        new("new_alexandria", "reach", "m52", Kind.Lsnd, @"levels\solo\m52\music\m52_music_01", "New Alexandria"),
        new("from_the_vault", "reach", "m60", Kind.Lsnd, @"levels\solo\m60\music\m60_music_08", "From the Vault"),
        new("epilogue", "reach", "m70_bonus", Kind.Lsnd, @"levels\solo\m70_bonus\music\m70b_music_01", "Epilogue"),
        new("not_going_anywhere", "reach", "m70", Kind.Lsnd, @"levels\solo\m70\music\m70_music_12", "We're Not Going Anywhere"),
    };

    /// <summary>Each track's loops brought to this RMS level (about -20 dBFS), its peaks kept under -1 dBFS.</summary>
    const double TargetRms = 0.1;
    const double PeakCap = 0.89;

    sealed class Track
    {
        public string Key;
        public int Rate, Channels;
        public List<(string part, List<(string name, short[] pcm)> perms)> Parts = new();
    }

    public static int Build(string mcc, string outDir, string pluginDir, string only = null)
    {
        var wanted = Tracks.Where(t => only == null || only.Split(',').Contains(t.Key)).ToList();
        var done = new List<Track>();
        // Halo CE through MCC's FMOD.
        var ce = wanted.Where(t => t.Game == "ce").ToList();
        if (ce.Count > 0)
        {
            try
            {
                using var fmod = new CeMusic(Path.Combine(mcc, "halo1"));
                foreach (var t in ce)
                {
                    var tr = fmod.Read(t);
                    if (tr == null) Console.WriteLine($"  {t.Key}: {t.Tag} not in sounds_music.fsb");
                    else done.Add(tr);
                }
            }
            catch (Exception e) { Console.WriteLine($"music: Halo CE's music skipped ({e.Message})"); }
        }
        // Halo 2, then the gen-3 games, map by map.
        foreach (var group in wanted.Where(t => t.Game != "ce").GroupBy(t => (t.Game, t.Map)))
        {
            var (game, map) = group.Key;
            string mapPath = game switch
            {
                "h2" => Path.Combine(mcc, "halo2", "h2_maps_win64_dx11", map + ".map"),
                "h3" => Path.Combine(mcc, "halo3", "maps", map + ".map"),
                "odst" => Path.Combine(mcc, "halo3odst", "maps", map + ".map"),
                _ => Path.Combine(mcc, "haloreach", "maps", map + ".map"),
            };
            if (!File.Exists(mapPath)) { Console.WriteLine($"music: {mapPath} not found; {string.Join(", ", group.Select(t => t.Key))} skipped"); continue; }
            try
            {
                if (game == "h2") done.AddRange(group.Select(t => H2Track(mapPath, t, pluginDir)).Where(t => t != null));
                else
                {
                    using var g3 = new SoundsGen3.Gen3Music(mapPath, pluginDir);
                    foreach (var t in group)
                    {
                        var tr = new Track { Key = t.Key };
                        if (t.Kind == Kind.Snd)
                        {
                            var (rate, ch, perms) = g3.Sound(t.Tag);
                            if (perms.Count > 0) { tr.Rate = rate; tr.Channels = ch; tr.Parts.Add(("loop", perms)); }
                        }
                        else
                            foreach (var (part, rate, ch, perms) in g3.Track(t.Tag))
                            {
                                if (tr.Rate != 0 && (rate != tr.Rate || ch != tr.Channels)) continue;
                                tr.Rate = rate; tr.Channels = ch;
                                tr.Parts.Add((part, perms));
                            }
                        if (tr.Parts.Count == 0) Console.WriteLine($"  {t.Key}: {t.Tag}: no audio in {map}");
                        else done.Add(tr);
                    }
                }
            }
            catch (Exception e) { Console.WriteLine($"music: {map}: {e.GetType().Name}: {e.Message}"); }
        }
        if (done.Count == 0) { Console.WriteLine("music: no tracks"); return 2; }
        Write(Path.Combine(outDir, "sounds_music.bin"), done);
        return 0;
    }

    /// <summary>A Halo 2 music cue: its first track's in / loop / out (MCC's audio).</summary>
    static Track H2Track(string mapPath, Source t, string pluginDir)
    {
        var cache = CacheFactory.ReadCacheFile(mapPath);
        var dumper = new TagDump(cache, pluginDir);
        JsonObject l;
        try { l = dumper.Dump(ModelExport.FindTag(cache, "lsnd", t.Tag)); }
        catch (Exception e) { Console.WriteLine($"  {t.Key}: {e.Message}"); return null; }
        var first = (l["Tracks"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault();
        if (first == null) { Console.WriteLine($"  {t.Key}: no tracks"); return null; }
        var mcc = new MccSounds(cache);
        var tr = new Track { Key = t.Key };
        foreach (var (field, part) in new[] { ("In", "in"), ("Loop", "loop"), ("Out", "out") })
        {
            var refStr = first[field]?.ToString() ?? "";
            var tag = refStr.Contains(':') ? refStr[(refStr.IndexOf(':') + 1)..] : refStr;
            if (tag.Length == 0) continue;
            try
            {
                var (rate, ch, perms) = mcc.Read(ModelExport.FindTag(cache, "snd!", tag));
                if (perms.Count == 0 || (tr.Rate != 0 && (rate != tr.Rate || ch != tr.Channels))) continue;
                tr.Rate = rate; tr.Channels = ch;
                tr.Parts.Add((part, perms.Select(p => (p.name, Sounds.DecodeXboxAdpcm(p.adpcm, ch))).ToList()));
            }
            catch (Exception e) { Console.WriteLine($"  {t.Key} {part}: {e.Message}"); }
        }
        if (tr.Parts.Count == 0) { Console.WriteLine($"  {t.Key}: no audio"); return null; }
        return tr;
    }

    /// <summary>Levels each track (loops to TargetRms, peaks under PeakCap), encodes Xbox ADPCM and
    /// writes the H2SN v2 bank.</summary>
    static void Write(string path, List<Track> tracks)
    {
        var sounds = new List<(string tag, int rate, int ch, List<(string name, byte[] adpcm)> perms)>();
        var table = new List<(string key, string tag)>();
        long bytes = 0;
        foreach (var t in tracks)
        {
            var loops = t.Parts.Where(p => p.part == "loop").SelectMany(p => p.perms).Select(p => p.pcm).ToList();
            if (loops.Count == 0) loops = t.Parts.SelectMany(p => p.perms).Select(p => p.pcm).ToList();
            double sum = 0; long n = 0; int peak = 1;
            foreach (var pcm in loops)
                foreach (var v in pcm) { sum += (double)v * v; n++; }
            foreach (var pcm in t.Parts.SelectMany(p => p.perms).Select(p => p.pcm))
                foreach (var v in pcm) peak = Math.Max(peak, Math.Abs((int)v));
            double rms = Math.Sqrt(sum / Math.Max(1, n)) / 32768.0;
            double gain = rms > 1e-5 ? TargetRms / rms : 1.0;
            gain = Math.Min(gain, PeakCap * 32768.0 / peak);
            foreach (var (part, perms) in t.Parts)
            {
                var tag = $@"music\{t.Key}\{part}";
                var enc = perms.Select(p =>
                {
                    var scaled = new short[p.pcm.Length];
                    for (int i = 0; i < scaled.Length; i++) scaled[i] = (short)Math.Clamp(Math.Round(p.pcm[i] * gain), -32768, 32767);
                    return (p.name, MccSounds.EncodeXboxAdpcm(scaled, t.Channels));
                }).ToList();
                bytes += enc.Sum(e => (long)e.Item2.Length);
                sounds.Add((tag, t.Rate, t.Channels, enc));
                table.Add(($"music:{t.Key}:{part}", tag));
            }
            double secs = t.Parts.Sum(p => p.perms.Sum(q => q.pcm.Length)) / (double)Math.Max(1, t.Channels * t.Rate);
            Console.WriteLine($"  {t.Key}: {string.Join(" ", t.Parts.Select(p => $"{p.part}x{p.perms.Count}"))}, {t.Rate} Hz x{t.Channels}, {secs:F0} s, gain {20 * Math.Log10(gain):+0.0;-0.0} dB");
        }
        Directory.CreateDirectory(Path.GetDirectoryName(path));
        using (var w = new BinaryWriter(File.Create(path)))
        {
            void Str(string s) { var b = Encoding.UTF8.GetBytes(s ?? ""); w.Write((ushort)b.Length); w.Write(b); }
            w.Write(Encoding.ASCII.GetBytes("H2SN"));
            w.Write(2u);
            w.Write((uint)sounds.Count);
            foreach (var (tag, rate, ch, perms) in sounds)
            {
                Str(tag); w.Write((uint)rate); w.Write((ushort)ch); w.Write((ushort)perms.Count);
                foreach (var (name, adpcm) in perms)
                {
                    Str(name); w.Write((uint)(adpcm.Length / (36 * ch) * 65)); w.Write((byte)1); w.Write((uint)adpcm.Length);
                    w.Write(adpcm);
                }
            }
            w.Write((uint)table.Count);
            foreach (var (key, tag) in table) { Str(key); w.Write((ushort)1); Str(tag); }
        }
        Console.WriteLine($"wrote {path}: {tracks.Count} tracks ({bytes / 1048576.0:F1} MB of Xbox ADPCM)");
    }

    /// <summary>Halo CE's music through MCC's own FMOD Ex (fmodex64.dll in halo1): sounds_music.fsb is
    /// CELT, which nothing else here decodes. The FSB opens as a stream; getSubSound seeks it to one
    /// sound and readData on the parent decodes it (reading the subsound itself hangs).</summary>
    sealed class CeMusic : IDisposable
    {
        [UnmanagedFunctionPointer(CallingConvention.Winapi)] delegate int SystemCreate(out IntPtr sys);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)] delegate int SetOutput(IntPtr sys, int type);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)] delegate int Init(IntPtr sys, int channels, uint flags, IntPtr extra);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)] delegate int CreateSound(IntPtr sys, byte[] name, uint mode, IntPtr exinfo, out IntPtr sound);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)] delegate int GetSubSound(IntPtr sound, int index, out IntPtr sub);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)] delegate int GetFormat(IntPtr sound, out int type, out int format, out int channels, out int bits);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)] delegate int GetDefaults(IntPtr sound, out float freq, out float vol, out float pan, out int pri);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)] delegate int GetLength(IntPtr sound, out uint length, uint unit);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)] delegate int ReadData(IntPtr sound, IntPtr buffer, uint len, out uint read);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)] delegate int Release(IntPtr handle);

        readonly IntPtr lib, sys, stream;
        readonly GetSubSound getSub;
        readonly GetFormat getFormat;
        readonly GetDefaults getDefaults;
        readonly GetLength getLength;
        readonly ReadData readData;
        readonly Release soundRelease, systemRelease;
        readonly Dictionary<string, (int first, int count)> index = new(StringComparer.OrdinalIgnoreCase);

        T Fn<T>(string name) => Marshal.GetDelegateForFunctionPointer<T>(NativeLibrary.GetExport(lib, name));

        public CeMusic(string halo1Dir)
        {
            lib = NativeLibrary.Load(Path.Combine(halo1Dir, "fmodex64.dll"));
            getSub = Fn<GetSubSound>("FMOD_Sound_GetSubSound");
            getFormat = Fn<GetFormat>("FMOD_Sound_GetFormat");
            getDefaults = Fn<GetDefaults>("FMOD_Sound_GetDefaults");
            getLength = Fn<GetLength>("FMOD_Sound_GetLength");
            readData = Fn<ReadData>("FMOD_Sound_ReadData");
            soundRelease = Fn<Release>("FMOD_Sound_Release");
            systemRelease = Fn<Release>("FMOD_System_Release");
            Check(Fn<SystemCreate>("FMOD_System_Create")(out sys), "System_Create");
            Check(Fn<SetOutput>("FMOD_System_SetOutput")(sys, 4), "SetOutput"); // NOSOUND_NRT
            Check(Fn<Init>("FMOD_System_Init")(sys, 32, 0, IntPtr.Zero), "Init");
            var fsb = Path.Combine(halo1Dir, "sound", "pc", "sounds_music.fsb");
            // OPENONLY | CREATESTREAM | SOFTWARE | 2D
            Check(Fn<CreateSound>("FMOD_System_CreateSound")(sys, Encoding.UTF8.GetBytes(fsb + "\0"), 0x100 | 0x80 | 0x40 | 0x8, IntPtr.Zero, out stream), "CreateSound");
            // lst: u32 version, u32 count, per sound tag: u32 name length, name, u32 first, u32 count.
            var lst = File.ReadAllBytes(Path.Combine(halo1Dir, "sound", "pc", "lst", "sounds_music.lst.bin"));
            int n = BinaryPrimitives.ReadInt32LittleEndian(lst.AsSpan(4)), o = 8;
            for (int i = 0; i < n; i++)
            {
                int len = BinaryPrimitives.ReadInt32LittleEndian(lst.AsSpan(o)); o += 4;
                var name = Encoding.ASCII.GetString(lst, o, len).TrimEnd('\0'); o += len;
                index[name] = (BinaryPrimitives.ReadInt32LittleEndian(lst.AsSpan(o)), BinaryPrimitives.ReadInt32LittleEndian(lst.AsSpan(o + 4)));
                o += 8;
            }
            Console.WriteLine($"music: Halo CE: sounds_music.fsb through MCC's FMOD, {index.Count} sound tags");
        }

        static void Check(int rc, string what)
        {
            if (rc != 0) throw new InvalidOperationException($"FMOD {what} failed ({rc})");
        }

        /// <summary>One sound of the FSB as 16-bit PCM. The parent stream decodes with the FSB's widest
        /// layout (6 channels for sounds_music.fsb) whatever the sound's own: a stereo piece comes out as
        /// L R 0 0 0 0 frames. Read as stereo, every third frame held the music and the rest silence (a
        /// loud mirror image at a third of the rate: user, 2026-11-08: "limgrave music is buzzy",
        /// "lurnia of lakes music is buzzing as well"), and only a third of each piece was read.</summary>
        (short[] pcm, int channels, int rate) Decode(int sub)
        {
            Check(getSub(stream, sub, out var s), "GetSubSound");
            getFormat(s, out _, out _, out int ch, out int bits);
            getDefaults(s, out float freq, out _, out _, out _);
            getLength(s, out uint frames, 2);
            if (bits != 16 || ch < 1 || ch > 2) throw new NotSupportedException($"{ch} ch {bits} bit");
            getFormat(stream, out _, out _, out int pch, out int pbits);
            if (pbits != 16 || pch < ch) throw new NotSupportedException($"parent stream {pch} ch {pbits} bit");
            var wide = new short[(long)frames * pch];
            var h = GCHandle.Alloc(wide, GCHandleType.Pinned);
            long got = 0;
            try
            {
                long want = (long)wide.Length * 2;
                while (got < want)
                {
                    uint chunk = (uint)Math.Min(1 << 20, want - got);
                    int rc = readData(stream, h.AddrOfPinnedObject() + (nint)got, chunk, out uint read);
                    got += Math.Min(read, chunk);
                    if (rc != 0 || read == 0) break;
                }
            }
            finally { h.Free(); }
            long done = Math.Min(Math.Min(got, (long)wide.Length * 2) / 2 / pch, frames);
            var pcm = new short[done * ch];
            for (long f = 0; f < done; f++)
                for (int c = 0; c < ch; c++)
                    pcm[f * ch + c] = wide[f * pch + c];
            // (Debug: H2_CE_DUMP=<dir> writes each decoded sound's 16-bit PCM there.)
            var dump = Environment.GetEnvironmentVariable("H2_CE_DUMP");
            if (!string.IsNullOrEmpty(dump))
            {
                Directory.CreateDirectory(dump);
                var raw = new byte[pcm.Length * 2];
                Buffer.BlockCopy(pcm, 0, raw, 0, raw.Length);
                File.WriteAllBytes(Path.Combine(dump, $"sub{sub}_{ch}ch_{(int)freq}hz.raw"), raw);
                Console.WriteLine($"    CE sub {sub}: {ch} ch {freq} Hz, {done} of {frames} frames (parent stream {pch} ch)");
            }
            return (pcm, ch, (int)freq);
        }

        public Track Read(Source t)
        {
            var tr = new Track { Key = t.Key };
            foreach (var (suffix, part) in new[] { ("in", "in"), ("loops", "loop"), ("out", "out") })
            {
                // A piece may be one sound (misc\long, drmnbss's parts): then that sound is the loop.
                if (!index.TryGetValue($@"{t.Tag}\{suffix}", out var e))
                {
                    if (part != "loop" || !index.TryGetValue(t.Tag, out e)) continue;
                }
                var perms = new List<(string, short[])>();
                for (int i = 0; i < e.count; i++)
                {
                    var (pcm, ch, rate) = Decode(e.first + i);
                    if (pcm.Length < ch * 64 || (tr.Rate != 0 && (rate != tr.Rate || ch != tr.Channels))) continue;
                    tr.Rate = rate; tr.Channels = ch;
                    perms.Add(($"{suffix}{i}", pcm));
                }
                if (perms.Count > 0) tr.Parts.Add((part, perms));
            }
            return tr.Parts.Count > 0 ? tr : null;
        }

        public void Dispose()
        {
            if (stream != IntPtr.Zero) soundRelease(stream);
            if (sys != IntPtr.Zero) systemRelease(sys);
        }
    }
}
