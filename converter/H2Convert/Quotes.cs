using System.IO;
using System.Text;
using System.Text.RegularExpressions;
using Reclaimer.Blam.Common;

namespace H2Convert;

/// <summary>
/// "Listen to random Halo quote" at the mod's terminals (restmenu.rs / quotes.rs; user, 2026-11-11: "lets
/// add arbiters quotes as well",
/// "quotes between halo and cortana to play randomly", "can i get quotes from ce as well", "add sgt
/// johnson quotes as well"): exchanges between Master Chief, Cortana and Sgt. Johnson, their own voice
/// lines with their subtitles, from the player's own Master Chief Collection.
///
/// `quotes <MCC dir> <out dir>` writes sounds_quotes.bin (the lines, keys "quote:<game>:<name>") and
/// quotes.txt (one exchange per block, blank lines between; per line "key TAB speaker TAB subtitle").
///
/// Halo 3: the dialogue is english.fsb (fmod\pc), each sound named like its subtitle's string id
/// ("130lc_140_mas": scene 130lc, line 140, Master Chief). The speaker is the name's last part (cor
/// Cortana, mas Master Chief, jon Johnson); the subtitles are the campaign maps' locale strings. Lines of
/// one scene in number order are an exchange while only these three speak; another speaker splits it.
/// </summary>
internal static class Quotes
{
    internal sealed class Line
    {
        public string Game, Name, Group, Speaker, Text;
        public int Num;
        public short[] Pcm;
        public int Rate, Channels;
        /// Set for the announcer's lines ("announcer:<name>"), which aren't quotes.
        public string KeyOverride;
        public string Key => KeyOverride ?? $"quote:{Game}:{Name}";
    }

    /// The speakers kept, by their code in the line names.
    static readonly Dictionary<string, string> H3Speakers = new() { ["cor"] = "Cortana", ["mas"] = "Master Chief", ["jon"] = "Sgt. Johnson", ["arb"] = "Arbiter", ["grv"] = "Gravemind", ["sma"] = "Shipmaster" };
    /// Longest exchange kept (lines); longer runs are split.
    const int MaxLines = 8;
    /// Lines shorter than this (s) aren't quotes on their own (grunts, "Go!").
    const float MinSoloSecs = 1.6f;

    public static int Build(string mccDir, string outDir)
    {
        var exchanges = new List<List<Line>>();
        try { exchanges.AddRange(H3(Path.Combine(mccDir, "halo3"))); }
        catch (Exception e) { Console.WriteLine($"quotes: Halo 3 skipped ({e.GetType().Name}: {e.Message})"); }
        try { exchanges.AddRange(CE(Path.Combine(mccDir, "halo1"))); }
        catch (Exception e) { Console.WriteLine($"quotes: Halo CE skipped ({e.GetType().Name}: {e.Message})"); }
        try { exchanges.AddRange(H2(Path.Combine(mccDir, "halo2"))); }
        catch (Exception e) { Console.WriteLine($"quotes: Halo 2 skipped ({e.GetType().Name}: {e.Message})"); }
        if (exchanges.Count == 0)
        {
            Console.WriteLine("quotes: none found");
            return 2;
        }
        var announcer = new List<Line>();
        try { announcer = Announcer(Path.Combine(mccDir, "halo3")); }
        catch (Exception e) { Console.WriteLine($"quotes: the Halo 3 announcer skipped ({e.GetType().Name}: {e.Message})"); }
        try { announcer.AddRange(EliteWort(Path.Combine(mccDir, "haloreach"))); }
        catch (Exception e) { Console.WriteLine($"quotes: the Elites' cry skipped ({e.GetType().Name}: {e.Message})"); }
        Write(outDir, exchanges, announcer);
        return 0;
    }

    /// The Elites' "Wort! Wort! Wort!" (user, 2026-11-21: "can we make elites say the famous 'wort
    /// wort wort' when the invader is an elite"): Reach's Elite cheering over a dead Spartan
    /// (sound\dialog\combat\elite1\default\10_exclaim\chr_deadmc), takes 15 and 17: three short
    /// barks each, of one timbre, the last the highest (picked by their rhythm: no take is named for
    /// its words). Keys "elite:wort_1", "elite:wort_2".
    static readonly string[] WortTakes = { "chr_deadmc_15", "chr_deadmc_17" };

    static List<Line> EliteWort(string reachDir)
    {
        var outp = new List<Line>();
        var fsbPath = Path.Combine(reachDir, "fmod", "pc", "english.fsb");
        var map = Path.Combine(reachDir, "maps", "m10.map");
        if (!File.Exists(fsbPath) || !File.Exists(map)) { Console.WriteLine("quotes: Halo: Reach isn't installed: no Elite cry"); return outp; }
        var fsb = SoundsGen3.OpenFsbForQuotes(fsbPath);
        using var fs = File.OpenRead(fsbPath);
        var perms = SoundsGen3.TagPermutations(map, Program.DefaultPluginDir, fsb, @"sound\dialog\combat\elite1\default\10_exclaim\chr_deadmc");
        int n = 0;
        foreach (var take in WortTakes)
        {
            var p = perms.FirstOrDefault(x => string.Equals(x.name, take, StringComparison.OrdinalIgnoreCase));
            if (p.name == null || p.sample < 0) { Console.WriteLine($"quotes: Elite cry {take}: not found"); continue; }
            var (pcm, rate, ch) = SoundsGen3.DecodeForQuotes(fsb, fs, p.sample);
            if (pcm == null || pcm.Length == 0) continue;
            n++;
            outp.Add(new Line { Game = "reach", Name = take, Speaker = "Elite", Text = "", Pcm = pcm, Rate = rate, Channels = ch, KeyOverride = $"elite:wort_{n}" });
        }
        Console.WriteLine($"quotes: the Elites' cry: {outp.Count} takes ({string.Join(", ", outp.Select(l => $"{l.Name} {l.Pcm.Length / (float)(l.Rate * l.Channels):F2} s"))})");
        return outp;
    }

    /// Halo 3's multiplayer announcer lines the mod plays (co-op, coop.rs: user, 2026-11-20: "the
    /// announcer says 'teammate gained' when someone joins", "the halo 3 multiplayer announcer to say
    /// the 'slayer' sound when an invader invades"): sfx.fsb's samples by name (Bungie's spelling,
    /// "teamate"). Keys "announcer:<name>".
    static readonly string[] AnnouncerLines =
    {
        "teamate_gained", "teamate_joined", "slayer", "game_over", "betrayal",
        // Multi-kills (user, 2026-11-20: "make it to where the halo 3 medals play with the amount of
        // enemies you kill like 'double kill' 'triple kill'") and sprees (combat.rs medals).
        "double_kill", "triple_kill", "overkill", "killtacular", "killtrocity", "killimanjaro", "killtastrophe", "killpocalypse", "killionaire",
        "killing_spree", "killing_frenzy", "running_riot", "rampage", "untouchable", "invincible",
    };

    static List<Line> Announcer(string gameDir)
    {
        var fsbPath = Path.Combine(gameDir, "fmod", "pc", "sfx.fsb");
        var outp = new List<Line>();
        if (!File.Exists(fsbPath)) { Console.WriteLine("quotes: Halo 3 isn't installed (no sfx.fsb): no announcer"); return outp; }
        var names = SoundsGen3.FsbNames(fsbPath);
        var fsb = SoundsGen3.OpenFsbForQuotes(fsbPath);
        using var fs = File.OpenRead(fsbPath);
        // sfx.fsb has a copy of each line per language under one name (user, 2026-11-20: "the
        // announcments arent in english"): the English one through a multiplayer map's English tags.
        var tagOf = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        var mp = Path.Combine(gameDir, "maps", "guardian.map");
        var english = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
        if (File.Exists(mp))
        {
            var cache = CacheFactory.ReadCacheFile(mp);
            foreach (var t in cache.TagIndex.Where(t => t.ClassCode == "snd!" && t.TagName.StartsWith(@"sound\dialog\multiplayer_en\", StringComparison.OrdinalIgnoreCase)))
            {
                var leaf = t.TagName[(t.TagName.LastIndexOf('\\') + 1)..];
                if (AnnouncerLines.Contains(leaf, StringComparer.OrdinalIgnoreCase)) tagOf.TryAdd(leaf, t.TagName);
            }
            english = SoundsGen3.TagSamples(mp, Program.DefaultPluginDir, fsb, tagOf.Values);
        }
        Console.WriteLine($"quotes: announcer: {english.Count} of {AnnouncerLines.Length} lines found through guardian.map's English tags");
        foreach (var want in AnnouncerLines)
        {
            int i = tagOf.TryGetValue(want, out var tag) && english.TryGetValue(tag, out var si) ? si : -1;
            if (i < 0) { Console.WriteLine($"quotes: announcer line {want}: no English tag found; left out"); continue; }
            var (pcm, rate, ch) = SoundsGen3.DecodeForQuotes(fsb, fs, i);
            if (pcm == null || pcm.Length == 0) continue;
            outp.Add(new Line { Game = "h3", Name = want, Speaker = "Announcer", Text = "", Pcm = pcm, Rate = rate, Channels = ch, KeyOverride = $"announcer:{want}" });
        }
        Console.WriteLine($"quotes: Halo 3 announcer: {outp.Count} of {AnnouncerLines.Length} lines ({string.Join(", ", outp.Select(l => $"{l.Name} {l.Pcm.Length / (float)(l.Rate * l.Channels):F2} s"))})");
        return outp;
    }

    /// One named line of a game's dialogue: scene, number in it, speaker code.
    record struct Named(string Name, string Group, int Num, string Spk, int Index);

    static readonly Regex LineName = new(@"^(?<g>[0-9a-z]+)_(?<n>\d{2,4})_(?<s>[a-z]+\d*)$", RegexOptions.IgnoreCase);

    static Named? ParseName(string name, int index)
    {
        var m = LineName.Match(name ?? "");
        if (!m.Success) return null;
        return new Named(name, m.Groups["g"].Value.ToLowerInvariant(), int.Parse(m.Groups["n"].Value), m.Groups["s"].Value.ToLowerInvariant(), index);
    }

    /// The exchanges among a game's named lines: runs of our speakers scene by scene (another speaker
    /// splits a run), kept when Chief and Cortana both speak or Johnson, the Arbiter, Gravemind or the Shipmaster does; each line's subtitle and
    /// audio by its name (null: left out).
    static IEnumerable<List<Line>> Exchanges(string game, string title, List<Named> all, Dictionary<string, string> speakers,
        Func<IEnumerable<Named>, Dictionary<string, string>> subtitles, Func<Named, (short[] pcm, int rate, int ch)?> audio, bool textless = false)
    {
        // Every speaker code in the line names, most lines first (to find a character's code).
        Console.WriteLine($"quotes: {title}: speaker codes " + string.Join(", ", all.GroupBy(l => l.Spk).OrderByDescending(g => g.Count()).Take(40).Select(g => $"{g.Key} {g.Count()}")));
        var dupes = all.GroupBy(l => l.Name, StringComparer.OrdinalIgnoreCase).Count(g => g.Count() > 1);
        if (dupes > 0) Console.WriteLine($"quotes: {title}: {dupes} line names appear more than once");
        // QUOTES_PEEK=code,code: a few subtitled lines of those speakers (who a code is), nothing built.
        if (Environment.GetEnvironmentVariable("QUOTES_PEEK") is { Length: > 0 } peek)
        {
            var codes = peek.Split(',');
            var sample = all.Where(l => codes.Contains(l.Spk)).GroupBy(l => l.Spk).SelectMany(g => g.Take(12)).ToList();
            var said = subtitles(sample);
            foreach (var l in sample.Where(l => said.ContainsKey(l.Name)).GroupBy(l => l.Spk).SelectMany(g => g.Take(5)))
                Console.WriteLine($"quotes: peek {title} {l.Spk} {l.Name}: {said[l.Name]}");
            yield break;
        }
        var runs = new List<List<Named>>();
        foreach (var g in all.GroupBy(l => l.Group))
        {
            var cur = new List<Named>();
            foreach (var l in g.OrderBy(l => l.Num).ThenBy(l => l.Name))
            {
                if (speakers.ContainsKey(l.Spk)) { cur.Add(l); continue; }
                if (cur.Count > 0) runs.Add(cur);
                cur = new();
            }
            if (cur.Count > 0) runs.Add(cur);
        }
        string Who(Named l) => speakers[l.Spk];
        bool Keep(IEnumerable<Named> r) =>
            r.Any(l => Who(l) is "Sgt. Johnson" or "Arbiter" or "Gravemind" or "Shipmaster") || (r.Any(l => Who(l) == "Cortana") && r.Any(l => Who(l) == "Master Chief"));
        var keep = runs.Where(Keep).SelectMany(r => r.Chunk(MaxLines)).Where(r => Keep(r)).ToList();
        Console.WriteLine($"quotes: {title}: {all.Count} named lines, {runs.Count} runs of our speakers, {keep.Count} kept");
        var text = subtitles(keep.SelectMany(r => r));
        Console.WriteLine($"quotes: {title}: subtitles for {text.Count} of {keep.Sum(r => r.Length)} lines");
        foreach (var run in keep)
        {
            var ex = new List<Line>();
            var extra = new List<Line>();
            (string spk, int num) prev = ("", -10);
            foreach (var l in run)
            {
                string t = "";
                if (!textless && (!text.TryGetValue(l.Name, out t) || Noise(t))) continue;
                (short[] pcm, int rate, int ch)? a;
                try { a = audio(l); }
                catch (Exception e) { Console.WriteLine($"quotes: {l.Name}: {e.Message}"); continue; }
                if (a is not var (pcm, rate, ch) || pcm.Length == 0) continue;
                var line = new Line { Game = game, Name = l.Name, Group = l.Group, Num = l.Num, Speaker = Who(l), Text = t, Pcm = pcm, Rate = rate, Channels = ch };
                // The same name twice (Halo 3's english.fsb holds some lines twice: the Arbiter's "What do
                // you see?" played twice in a row, user 2026-11-13): one line, the longer recording.
                int same = ex.FindIndex(e => e.Name == line.Name);
                if (same >= 0)
                {
                    float s0 = ex[same].Pcm.Length / (float)(ex[same].Rate * ex[same].Channels), s1 = pcm.Length / (float)(rate * ch);
                    Console.WriteLine($"quotes: {l.Name} twice ({s0:F2} s and {s1:F2} s): the {(s1 > s0 ? "second" : "first")} kept");
                    if (s1 > s0) ex[same] = line;
                    continue;
                }
                // Alternative takes of one line are numbered one apart by the same speaker ("Then they
                // must love the smell of green / hero / warrior..."): the first stays in the exchange,
                // the others are quotes of their own.
                bool alt = l.Spk == prev.spk && l.Num == prev.num + 1;
                prev = (l.Spk, l.Num);
                // Another take of something the same speaker already said in this exchange, numbered
                // further apart (user, 2026-11-13: quotes "repeated a phrase in the same quote").
                var twin = alt ? null : ex.FirstOrDefault(e => e.Speaker == line.Speaker && SameWords(e.Text, line.Text));
                if (twin != null)
                {
                    Console.WriteLine($"quotes: {l.Name} repeats {twin.Name} (\"{line.Text}\"): its own quote");
                    alt = true;
                }
                (alt ? extra : ex).Add(line);
            }
            if (Worth(ex)) yield return ex;
            // At most the two longest alternatives (the "smell of..." gag has eight).
            foreach (var e in extra.Where(e => Worth(new List<Line> { e })).OrderByDescending(e => e.Text.Length).Take(2))
                yield return new List<Line> { e };
        }
    }

    /// Halo 3: english.fsb's named samples; the campaign maps' English strings by the same names.
    static IEnumerable<List<Line>> H3(string gameDir)
    {
        var fsbPath = Path.Combine(gameDir, "fmod", "pc", "english.fsb");
        if (!File.Exists(fsbPath)) { Console.WriteLine("quotes: Halo 3 isn't installed (no english.fsb)"); return Enumerable.Empty<List<Line>>(); }
        var names = SoundsGen3.FsbNames(fsbPath);
        var all = names.Select((n, i) => ParseName(n, i)).Where(x => x != null).Select(x => x.Value).ToList();
        Dictionary<string, string> Subtitles(IEnumerable<Named> lines)
        {
            var wanted = lines.Select(l => l.Name).ToHashSet(StringComparer.OrdinalIgnoreCase);
            var text = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            foreach (var map in Directory.GetFiles(Path.Combine(gameDir, "maps"), "*.map").Where(m => Regex.IsMatch(Path.GetFileName(m), @"^\d{3}_")))
            {
                if (wanted.All(text.ContainsKey)) break;
                try
                {
                    var cache = CacheFactory.ReadCacheFile(map);
                    var english = (cache as Reclaimer.Blam.Common.Gen3.IGen3CacheFile)?.LocaleIndex?.Languages[0];
                    if (english == null) continue;
                    foreach (var n in wanted.Where(n => !text.ContainsKey(n)))
                    {
                        int id = cache.StringIndex.GetStringId(n);
                        if (id < 0) continue;
                        var t = english[new StringId(id, cache)];
                        if (!string.IsNullOrWhiteSpace(t)) text[n] = Clean(t);
                    }
                }
                catch (Exception e) { Console.WriteLine($"quotes: {Path.GetFileName(map)}: {e.Message}"); }
            }
            return text;
        }
        var fsb = SoundsGen3.OpenFsbForQuotes(fsbPath);
        var fs = File.OpenRead(fsbPath);
        return Exchanges("h3", "Halo 3", all, H3Speakers, Subtitles, l => SoundsGen3.DecodeForQuotes(fsb, fs, l.Index));
    }

    /// Halo 2: each campaign map's dialogue sound tags (sound\dialog\levels\...\c01_9010_cor), their
    /// subtitles in the map's English string table (globals +0x190: the first of 9 language packs,
    /// each 0x1C: string count, data size, index table offset, data offset; the index table is
    /// (string id, offset) pairs), their audio in MCC's sounds_en.dat (MccSounds).
    static IEnumerable<List<Line>> H2(string gameDir)
    {
        var mapsDir = Path.Combine(gameDir, "h2_maps_win64_dx11");
        if (!Directory.Exists(mapsDir)) { Console.WriteLine("quotes: Halo 2 isn't installed"); yield break; }
        var maps = Directory.GetFiles(mapsDir, "*.map").Where(m => Regex.IsMatch(Path.GetFileName(m), @"^0\d[a-z]_")).OrderBy(m => m).ToList();
        foreach (var map in maps)
        {
            ICacheFile cache;
            Dictionary<int, string> english;
            try
            {
                cache = CacheFactory.ReadCacheFile(map);
                english = H2English(cache);
            }
            catch (Exception e) { Console.WriteLine($"quotes: {Path.GetFileName(map)}: {e.Message}"); continue; }
            var tags = cache.TagIndex.Where(t => t.ClassCode == "snd!" && t.TagName.StartsWith(@"sound\dialog\levels\", StringComparison.OrdinalIgnoreCase)).ToList();
            var byName = new Dictionary<string, IIndexItem>(StringComparer.OrdinalIgnoreCase);
            var all = new List<Named>();
            foreach (var t in tags)
            {
                var leaf = t.TagName[(t.TagName.LastIndexOf('\\') + 1)..];
                if (ParseName(leaf, 0) is Named n && byName.TryAdd(leaf, t)) all.Add(n);
            }
            if (all.Count == 0) continue;
            Dictionary<string, string> Subtitles(IEnumerable<Named> lines)
            {
                var text = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
                foreach (var l in lines)
                {
                    int id = cache.StringIndex.GetStringId(l.Name);
                    if (id < 0) continue;
                    if ((english.TryGetValue(id, out var t) || english.TryGetValue(id & 0xFFFFFF, out t)) && !string.IsNullOrWhiteSpace(t))
                        text[l.Name] = Clean(t);
                }
                return text;
            }
            var mcc = new MccSounds(cache);
            (short[], int, int)? Audio(Named l)
            {
                var (rate, ch, perms) = mcc.Read(byName[l.Name]);
                if (perms.Count == 0) return null;
                if (perms.Count > 1)
                    Console.WriteLine($"quotes: {l.Name}: {perms.Count} permutations: " + string.Join(", ", perms.Select(p => $"{p.name} {p.adpcm.Length / (36f * ch) * 64 / rate:F2} s")));
                var pcm = Sounds.DecodeXboxAdpcm(perms[0].adpcm, ch);
                return (Normalize(pcm), rate, ch);
            }
            foreach (var ex in Exchanges("h2", "Halo 2 " + Path.GetFileNameWithoutExtension(map), all, H2Speakers, Subtitles, Audio))
                yield return ex;
        }
    }

    /// Halo 2 calls the Arbiter the Dervish ("der") in its line names, and the Shipmaster (Rtas 'Vadumee) the Spec Ops Commander ("soc").
    static readonly Dictionary<string, string> H2Speakers = new() { ["cor"] = "Cortana", ["mas"] = "Master Chief", ["jon"] = "Sgt. Johnson", ["der"] = "Arbiter", ["arb"] = "Arbiter", ["grv"] = "Gravemind", ["soc"] = "Shipmaster" };

    /// Halo: Combat Evolved's speakers in its line names ("A10_641_Cortana", "A30_160_Sarge": Johnson).
    static readonly Dictionary<string, string> CeSpeakers = new()
    {
        ["cortana"] = "Cortana", ["cor"] = "Cortana", ["chief"] = "Master Chief", ["che"] = "Master Chief",
        ["sarge"] = "Sgt. Johnson", ["sarge2"] = "Sgt. Johnson",
    };

    /// Halo: Combat Evolved: sounds_dialogs.fsb's named samples (CELT: vgmstream decodes them),
    /// "A10_641_Cortana", "A50_insert_030_Sarge". CE keeps no subtitles for them: the menu shows the
    /// speaker and the game instead.
    static IEnumerable<List<Line>> CE(string gameDir)
    {
        var fsbPath = Path.Combine(gameDir, "sound", "pc", "sounds_dialogs.fsb");
        if (!File.Exists(fsbPath)) { Console.WriteLine("quotes: Halo: Combat Evolved isn't installed (no sounds_dialogs.fsb)"); return Enumerable.Empty<List<Line>>(); }
        var rx = new Regex(@"^(?<g>.+)_(?<n>\d{2,4})_(?<s>[a-z]+\d*)$", RegexOptions.IgnoreCase);
        var all = new List<Named>();
        var names = SoundsGen3.FsbNames(fsbPath);
        for (int i = 0; i < names.Count; i++)
        {
            var m = rx.Match(names[i] ?? "");
            if (m.Success) all.Add(new Named(names[i], m.Groups["g"].Value.ToLowerInvariant(), int.Parse(m.Groups["n"].Value), m.Groups["s"].Value.ToLowerInvariant(), i));
        }
        var exe = SoundsH4.Vgmstream();
        var tmp = Path.Combine(Path.GetTempPath(), "h2c_quotes_ce");
        Directory.CreateDirectory(tmp);
        (short[], int, int)? Audio(Named l)
        {
            var wav = Path.Combine(tmp, "line.wav");
            if (File.Exists(wav)) File.Delete(wav);
            var psi = new System.Diagnostics.ProcessStartInfo(exe) { UseShellExecute = false, RedirectStandardOutput = true, RedirectStandardError = true, CreateNoWindow = true };
            psi.ArgumentList.Add("-s");
            psi.ArgumentList.Add((l.Index + 1).ToString());
            psi.ArgumentList.Add("-o");
            psi.ArgumentList.Add(wav);
            psi.ArgumentList.Add(fsbPath);
            using (var p = System.Diagnostics.Process.Start(psi))
            {
                var so = p.StandardOutput.ReadToEndAsync();
                var se = p.StandardError.ReadToEndAsync();
                p.WaitForExit();
                _ = so.Result;
                _ = se.Result;
            }
            if (!File.Exists(wav)) return null;
            var (f, ch, rate) = SoundsH4.ReadWav(File.ReadAllBytes(wav));
            if (f.Length == 0) return null;
            var pcm = new short[f.Length];
            for (int i = 0; i < f.Length; i++) pcm[i] = (short)Math.Clamp((int)MathF.Round(f[i] * 32767f), -32768, 32767);
            return (Normalize(pcm), rate, ch);
        }
        return Exchanges("ce", "Halo: Combat Evolved", all, CeSpeakers, _ => new Dictionary<string, string>(), Audio, textless: true);
    }

    /// A Halo 2 map's English strings by string id (full id and its index part).
    static Dictionary<int, string> H2English(ICacheFile cache)
    {
        var matg = ModelExport.FindTag(cache, "matg", @"globals\globals");
        using var r = cache.CreateReader(cache.DefaultAddressTranslator);
        r.Seek(matg.MetaPointer.Address + 0x190, SeekOrigin.Begin);
        int count = r.ReadInt32(), size = r.ReadInt32(), indexAt = r.ReadInt32(), dataAt = r.ReadInt32();
        var map = new Dictionary<int, string>();
        if (count <= 0 || count > 200000 || size <= 0) return map;
        r.Seek(indexAt, SeekOrigin.Begin);
        var index = new (int id, int off)[count];
        for (int i = 0; i < count; i++) index[i] = (r.ReadInt32(), r.ReadInt32());
        r.Seek(dataAt, SeekOrigin.Begin);
        var data = r.ReadBytes(size);
        foreach (var (id, off) in index)
        {
            if (off < 0 || off >= data.Length) continue;
            int e = off;
            while (e < data.Length && data[e] != 0) e++;
            var s = Encoding.UTF8.GetString(data, off, e - off);
            map.TryAdd(id, s);
            map.TryAdd(id & 0xFFFFFF, s);
        }
        return map;
    }

    /// The loudest peak at half scale (the mod plays 16-bit sounds at x2), at most 4x gain.
    static short[] Normalize(short[] pcm)
    {
        int peak = 1;
        foreach (var s in pcm) peak = Math.Max(peak, Math.Abs((int)s));
        float k = Math.Min(4f, 0.5f * 32767f / peak);
        for (int i = 0; i < pcm.Length; i++) pcm[i] = (short)Math.Clamp((int)MathF.Round(pcm[i] * k), -32768, 32767);
        return pcm;
    }

    /// An exchange worth playing: a single line on its own must say something (a few words, a moment).
    static bool Worth(List<Line> ex) =>
        ex.Count > 1 || ex.Count == 1 && ex[0].Pcm.Length / (float)(ex[0].Rate * ex[0].Channels) >= MinSoloSecs
                                      && (ex[0].Text.Length == 0 || ex[0].Text.Split(' ', StringSplitOptions.RemoveEmptyEntries).Length >= 4);

    /// Two subtitles that say much the same: most of the shorter one's words are in the longer
    /// (another take of a line, a line and its pick-up). Empty texts (Halo CE's) never match.
    static bool SameWords(string a, string b)
    {
        static string[] W(string t) => Regex.Matches(t.ToLowerInvariant(), "[a-z0-9']+").Select(m => m.Value).ToArray();
        var wa = W(a);
        var wb = W(b);
        if (wa.Length < 3 || wb.Length < 3) return false;
        var (shortW, longW) = wa.Length <= wb.Length ? (wa, wb) : (wb, wa);
        var set = longW.ToHashSet();
        return shortW.Count(set.Contains) >= 0.75 * shortW.Length;
    }

    /// A line that is only a noise ("(grunt)", "(pained exhale)").
    static bool Noise(string t) => Regex.IsMatch(t, @"^\s*[\(\[][^\)\]]*[\)\]]\s*$");

    /// Subtitle text without the game's markup.
    static string Clean(string t)
    {
        t = Regex.Replace(t, @"<[^>]*>", "");
        t = t.Replace("|n", " ");
        t = new string(t.Where(c => c >= 0x20 && !(c >= 0xE000 && c <= 0xF8FF)).ToArray());
        t = t.Replace('’', '\'').Replace('‘', '\'').Replace('“', '"').Replace('”', '"').Replace("…", "...").Replace("—", " - ");
        return Regex.Replace(t, @"\s+", " ").Trim();
    }

    static void Write(string outDir, List<List<Line>> exchanges, List<Line> announcer)
    {
        Directory.CreateDirectory(outDir);
        var lines = exchanges.SelectMany(e => e).Concat(announcer).GroupBy(l => l.Key).Select(g => g.First()).ToList();
        var bin = Path.Combine(outDir, "sounds_quotes.bin");
        long bytes = 0;
        using (var w = new BinaryWriter(File.Create(bin)))
        {
            void Str(string s) { var b = Encoding.UTF8.GetBytes(s ?? ""); w.Write((ushort)b.Length); w.Write(b); }
            w.Write(Encoding.ASCII.GetBytes("H2SN"));
            w.Write(2u);
            w.Write((uint)lines.Count);
            foreach (var l in lines)
            {
                var raw = new byte[l.Pcm.Length * 2];
                Buffer.BlockCopy(l.Pcm, 0, raw, 0, raw.Length);
                Str(l.Key); w.Write((uint)l.Rate); w.Write((ushort)l.Channels); w.Write((ushort)1);
                Str(l.Name); w.Write((uint)(raw.Length / (2 * l.Channels))); w.Write((byte)2); w.Write((uint)raw.Length);
                w.Write(raw);
                bytes += raw.Length;
            }
            w.Write((uint)lines.Count);
            foreach (var l in lines) { Str(l.Key); w.Write((ushort)1); Str(l.Key); }
            w.Write(Encoding.ASCII.GetBytes("LIMS"));
            w.Write(0u);
        }
        var txt = new StringBuilder("# Halo quotes for the terminals' rest menu (H2Convert quotes): key, speaker, subtitle.\n");
        foreach (var e in exchanges)
        {
            txt.Append('\n');
            foreach (var l in e) txt.Append($"{l.Key}\t{l.Speaker}\t{l.Text}\n");
        }
        File.WriteAllText(Path.Combine(outDir, "quotes.txt"), txt.ToString());
        Console.WriteLine($"wrote {bin}: {lines.Count} lines ({bytes / 1048576.0:F1} MB), {exchanges.Count} exchanges in quotes.txt");
    }
}
