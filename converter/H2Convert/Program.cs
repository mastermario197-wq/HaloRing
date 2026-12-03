using Reclaimer.Blam.Common;

namespace H2Convert;

internal static class Program
{
    // Tag classes the mod cares about.
    static readonly string[] DefaultClasses = { "weap", "bipd", "mode", "proj", "jpt!", "hlmt", "eqip", "jmad" };

    /// Halo 2's base tag layouts (Assembly-style plugin XMLs, as shipped with Project Cartographer):
    /// next to the converter in a shared install, else the repo's converter\plugins.
    internal static readonly string DefaultPluginDir = new[] {
            System.IO.Path.Combine(AppContext.BaseDirectory, "plugins"),
            System.IO.Path.GetFullPath(System.IO.Path.Combine(AppContext.BaseDirectory, "..", "..", "..", "..", "plugins")) }
        .FirstOrDefault(System.IO.Directory.Exists) ?? System.IO.Path.Combine(AppContext.BaseDirectory, "plugins");

    static int Main(string[] args)
    {
        if (args.Length == 0)
        {
            Console.WriteLine("usage:");
            Console.WriteLine("  H2Convert list <map file> [class ...]   list tags of these classes (default: weap bipd mode proj jpt! hlmt eqip jmad)");
            Console.WriteLine("  H2Convert model <map file> <mode tag> <out dir> [--all-perms]   export a render model to .glb + textures + json + preview");
            Console.WriteLine("  H2Convert bitmap <map file> <bitm tag> [<bitm tag> ...] <out dir>  export bitmaps (PNG per submap + json)");
            Console.WriteLine("  H2Convert runtime <map file> <out dir> [fonts dir]   build weapons.txt, movement.txt, hud.txt, hudpack.bin for the mod");
            Console.WriteLine("  H2Convert dump <map file> <class> <tag> [plugin dir] [--data <dir>]  dump a tag's fields as JSON (Assembly plugin layouts)");
            return 1;
        }

        try
        {
            switch (args[0])
            {
                case "list":
                    return List(args[1], args.Skip(2).ToArray());
                case "locale":
                {
                    // locale <map> <string id>...  -> the English text (private-use characters as U+XXXX)
                    var cache = CacheFactory.ReadCacheFile(args[1]);
                    var index = (cache as Reclaimer.Blam.Common.Gen3.IGen3CacheFile)?.LocaleIndex;
                    if (index == null) { Console.WriteLine("no locale index for this map"); return 1; }
                    var english = index.Languages[0];
                    foreach (var name in args.Skip(2))
                    {
                        int id = cache.StringIndex.GetStringId(name);
                        _ = id < 0 ? null : english[new Reclaimer.Blam.Common.StringId(id, cache)];
                        // Every string under this id (Reclaimer's indexer gives only the first; a
                        // name can have several, e.g. a gun's display name and its HUD glyph).
                        var values = english.GetType().GetField("values", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance)?.GetValue(english) as Dictionary<int, List<string>>;
                        var all = values != null && values.TryGetValue(id, out var l) ? l : new List<string>();
                        string Show(string t) => string.Concat(t.Select(ch => ch >= 0xE000 && ch <= 0xF8FF || ch < 0x20 ? $"<U+{(int)ch:X4}>" : ch.ToString()));
                        Console.WriteLine($"{name}\t{(all.Count == 0 ? "(none)" : string.Join(" | ", all.Select(Show)))}");
                    }
                    return 0;
                }
                case "model":
                    ModelExport.Export(CacheFactory.ReadCacheFile(args[1]), args[2], args[3], args.Contains("--all-perms"));
                    return 0;
                case "bitmap":
                {
                    var cache = CacheFactory.ReadCacheFile(args[1]);
                    for (int i = 2; i < args.Length - 1; i++)
                        BitmapExport.Export(cache, args[i], args[^1]);
                    return 0;
                }
                case "peek":
                {
                    // peek <map> <pointer (tag data, decimal or 0x hex)> <bytes>  -> hex dump at that address
                    var cache = CacheFactory.ReadCacheFile(args[1]);
                    var td = new TagDump(cache, DefaultPluginDir);
                    uint ptr = args[2].StartsWith("0x") ? Convert.ToUInt32(args[2][2..], 16) : uint.Parse(args[2]);
                    long addr = td.FileAddress(ptr);
                    int len = int.Parse(args[3]);
                    using var r = cache.CreateReader(cache.DefaultAddressTranslator);
                    r.Seek(addr, System.IO.SeekOrigin.Begin);
                    var bytes = r.ReadBytes(len);
                    Console.WriteLine($"pointer 0x{ptr:X8} -> file 0x{addr:X}");
                    // peek <map> <ptr> <bytes> <out file>: save the bytes instead (a compiled shader).
                    if (args.Length > 4) { System.IO.File.WriteAllBytes(args[4], bytes); return 0; }
                    for (int o = 0; o < bytes.Length; o += 16)
                        Console.WriteLine($"{o:X4}: {string.Join(" ", bytes.Skip(o).Take(16).Select(b => b.ToString("x2")))}   " +
                                          string.Join(" ", Enumerable.Range(0, Math.Min(4, (bytes.Length - o) / 4)).Select(k => BitConverter.ToSingle(bytes, o + k * 4).ToString("G4"))));
                    return 0;
                }
                case "dump":
                {
                    // dump <map> <class> <tag name> [plugin dir] [--data <dir>]  -> JSON on stdout
                    var rest = args.Skip(4).ToList();
                    string dataDir = null;
                    var di = rest.IndexOf("--data");
                    if (di >= 0) { dataDir = rest[di + 1]; rest.RemoveRange(di, 2); }
                    var cache = CacheFactory.ReadCacheFile(args[1]);
                    var item = ModelExport.FindTag(cache, args[2], args[3]);
                    var plugins = rest.Count > 0 ? rest[0] : DefaultPluginDir;
                    Console.OutputEncoding = System.Text.Encoding.UTF8;
                    Console.WriteLine(TagDump.ToJson(new TagDump(cache, plugins) { DataDir = dataDir }.Dump(item)));
                    return 0;
                }
                case "runtime":
                {
                    // runtime <map> <out dir> [fonts dir]
                    var fonts = args.Length > 3 ? args[3] : System.IO.Path.Combine(System.IO.Path.GetDirectoryName(args[1]), "fonts");
                    Runtime.Build(args[1], fonts, args[2], DefaultPluginDir);
                    return 0;
                }
                case "rawtag":
                {
                    // rawtag <map> <class> <tag> [bytes]  -> hex of the tag's metadata (layout research)
                    var cache = CacheFactory.ReadCacheFile(args[1]);
                    var item = ModelExport.FindTag(cache, args[2], args[3]);
                    int n = args.Length > 4 && args[4] != "block" && args[4] != "ptr" ? int.Parse(args[4]) : 256;
                    using var r = cache.CreateReader(cache.DefaultAddressTranslator);
                    r.Seek(item.MetaPointer.Address, System.IO.SeekOrigin.Begin);
                    var b = r.ReadBytes(n);
                    // rawtag <map> <class> <tag> block <field offset> <element size> <first> <count>
                    // rawtag <map> <class> <tag> ptr <hex pointer> <bytes>
                    if (args.Length > 6 && args[4] == "ptr")
                    {
                        uint p0 = Convert.ToUInt32(args[5], 16);
                        long a0 = cache.DefaultAddressTranslator.GetAddress(p0);
                        r.Seek(a0, System.IO.SeekOrigin.Begin);
                        var pb = r.ReadBytes(int.Parse(args[6]));
                        Console.WriteLine($"pointer 0x{p0:X} -> 0x{a0:X}");
                        for (int i = 0; i < pb.Length; i += 16)
                            Console.WriteLine($"{i:X4}: {string.Join(" ", pb.Skip(i).Take(16).Select(x => x.ToString("x2")))}");
                        return 0;
                    }
                    if (args.Length > 8 && args[4] == "block")
                    {
                        int fo = Convert.ToInt32(args[5], 16), es = int.Parse(args[6]), first = int.Parse(args[7]), cnt = int.Parse(args[8]);
                        r.Seek(item.MetaPointer.Address + fo, System.IO.SeekOrigin.Begin);
                        int bc = r.ReadInt32(); uint bp = r.ReadUInt32();
                        long addr = cache.DefaultAddressTranslator.GetAddress(bp);
                        Console.WriteLine($"block at +0x{fo:X}: {bc} elements, pointer 0x{bp:X} -> 0x{addr:X}");
                        for (int k = first; k < Math.Min(bc, first + cnt); k++)
                        {
                            r.Seek(addr + (long)k * es, System.IO.SeekOrigin.Begin);
                            var e = r.ReadBytes(es);
                            Console.WriteLine($"[{k}] {string.Join(" ", e.Select(x => x.ToString("x2")))}");
                        }
                        return 0;
                    }
                    Console.WriteLine($"{item.ClassCode} {item.TagName} meta at 0x{item.MetaPointer.Address:X} ({cache.CacheType})");
                    for (int i = 0; i < b.Length; i += 16)
                        Console.WriteLine($"{i:X4}: {string.Join(" ", b.Skip(i).Take(16).Select(x => x.ToString("x2")))}");
                    return 0;
                }
                case "sounds_ce":
                    // sounds_ce <halo1 map> <out dir>  -> sounds_ce.bin
                    SoundsCe.Build(args[1], args[2], DefaultPluginDir);
                    return 0;
                case "runtime_ce":
                    // runtime_ce <halo1 map> <out dir>  -> weapons_ce.txt
                    RuntimeCe.Build(args[1], args[2], DefaultPluginDir);
                    return 0;
                case "runtime_h3":
                    // runtime_h3 <halo3 map (sandbox)> <out dir>  -> weapons_h3.txt
                    RuntimeH3.Build(args[1], args[2], DefaultPluginDir);
                    return 0;
                case "runtime_odst":
                    // runtime_odst <odst map (h100)> <out dir>  -> weapons_odst.txt
                    RuntimeH3.Build("odst", args[1], args[2], DefaultPluginDir);
                    return 0;
                case "runtime_h4":
                    // runtime_h4 <halo 4 map (ca_forge_erosion)> <out dir>  -> weapons_h4.txt
                    RuntimeH3.Build("h4", args[1], args[2], DefaultPluginDir);
                    return 0;
                case "runtime_reach":
                    // runtime_reach <reach map (forge_halo)> <out dir>  -> weapons_reach.txt
                    RuntimeH3.Build("reach", args[1], args[2], DefaultPluginDir);
                    return 0;
                case "viewmodel_reach":
                {
                    // viewmodel_reach <reach map (forge_halo)> <out dir> [--only k1,k2] [--preview key:anim:frame]  -> viewmodels_reach.bin
                    var rest = args.Skip(3).ToList();
                    string Opt(string name) { var i = rest.IndexOf(name); return i >= 0 && i + 1 < rest.Count ? rest[i + 1] : null; }
                    Viewmodel.BuildGen3("reach", args[1], args[2], DefaultPluginDir, Opt("--only"), Opt("--preview"));
                    return 0;
                }
                case "viewmodel_h4":
                {
                    // viewmodel_h4 <halo 4 map (ca_forge_erosion)> <out dir> [--only k1,k2] [--preview key:anim:frame]  -> viewmodels_h4.bin
                    var rest = args.Skip(3).ToList();
                    string Opt(string name) { var i = rest.IndexOf(name); return i >= 0 && i + 1 < rest.Count ? rest[i + 1] : null; }
                    Viewmodel.BuildGen3("h4", args[1], args[2], DefaultPluginDir, Opt("--only"), Opt("--preview"));
                    return 0;
                }
                case "viewmodel_odst":
                {
                    // viewmodel_odst <odst map (h100)> <out dir> [--only k1,k2] [--preview key:anim:frame]  -> viewmodels_odst.bin
                    var rest = args.Skip(3).ToList();
                    string Opt(string name) { var i = rest.IndexOf(name); return i >= 0 && i + 1 < rest.Count ? rest[i + 1] : null; }
                    Viewmodel.BuildGen3("odst", args[1], args[2], DefaultPluginDir, Opt("--only"), Opt("--preview"));
                    return 0;
                }
                case "gen3shaders":
                {
                    // gen3shaders <map> <h3|odst|reach> [--only k1,k2]: the guns' shaders, decoded
                    var rest = args.Skip(3).ToList();
                    var oi = rest.IndexOf("--only");
                    Viewmodel.SurveyGen3Shaders(args[2], args[1], DefaultPluginDir, oi >= 0 && oi + 1 < rest.Count ? rest[oi + 1] : null);
                    return 0;
                }
                case "h3anim":
                    // h3anim <halo3 map> <jmad tag> [plugin dir]: a Halo 3 animation graph's resources and codecs
                    AnimH3.Report(args[1], args[2], args.Length > 3 ? args[3] : DefaultPluginDir);
                    return 0;
                case "viewmodel_h3":
                {
                    // viewmodel_h3 <halo3 map (sandbox)> <out dir> [--only k1,k2] [--preview key:anim:frame]  -> viewmodels_h3.bin
                    var rest = args.Skip(3).ToList();
                    string Opt(string name) { var i = rest.IndexOf(name); return i >= 0 && i + 1 < rest.Count ? rest[i + 1] : null; }
                    Viewmodel.BuildH3(args[1], args[2], DefaultPluginDir, Opt("--only"), Opt("--preview"));
                    return 0;
                }
                case "viewmodel_ce":
                {
                    // viewmodel_ce <halo1 map> <out dir> [--only k1,k2] [--preview key:anim:frame]  -> viewmodels_ce.bin
                    var rest = args.Skip(3).ToList();
                    string Opt(string name) { var i = rest.IndexOf(name); return i >= 0 && i + 1 < rest.Count ? rest[i + 1] : null; }
                    Viewmodel.BuildCe(args[1], args[2], DefaultPluginDir, Opt("--only"), Opt("--preview"));
                    return 0;
                }
                case "title":
                    // title <Elden Ring Game dir> <logo png> <out package dir> [data dir]  -> menu/{hi,low}/01_common.tpf.dcx,
                    // the terminal texts, and (with a data dir) grace_names.txt for the rest menu
                    return TitleScreen.Build(args[1], args[2], args[3], args.Length > 4 ? args[4] : null);
                case "sounds":
                    // sounds <map> <out dir>  -> sounds.bin
                    Sounds.Build(args[1], args[2], DefaultPluginDir);
                    return 0;
                case "titlemusic":
                    // titlemusic <MCC folder> <out dir>  -> sounds_title.bin (each game's menu suite, MCC's own)
                    TitleMusic.Build(args[1], args[2]);
                    return 0;
                case "loadscreens":
                    // loadscreens <MCC folder> <out dir>  -> loadscreens\*.bc1 (MCC's own loading screen art)
                    return LoadScreens.Build(args[1], args[2]);
                case "menumusic":
                    // menumusic <halo2 mainmenu.map> <out dir>  -> sounds_menu.bin (the title menu's music)
                    Sounds.BuildMenuMusic(args[1], args[2]);
                    return 0;
                case "sounds_h3":
                case "sounds_odst":
                case "sounds_reach":
                case "sounds_h4":
                    // sounds_<game> <that game's map> <out dir>  -> sounds_<game>.bin (its guns' own sounds)
                    SoundsGen3.Build(args[0][7..], args[1], args[2], DefaultPluginDir);
                    return 0;
                case "quotes":
                    // quotes <MCC dir> <out dir>  -> sounds_quotes.bin + quotes.txt (the terminals' Halo quotes)
                    return Quotes.Build(args[1], args[2]);
                case "music":
                    // music <Master Chief Collection> <out dir> [key,key,...]  -> sounds_music.bin (Halo music for Elden Ring)
                    return Music.Build(args[1], args[2], DefaultPluginDir, args.Length > 3 ? args[3] : null);
                case "menusound":
                    // menusound <ELDEN RING\Game> <Master Chief Collection> <title package dir>
                    //   -> sd\enus\cs_main.bnk: Elden Ring's menu select click is MCC's
                    return MenuSound.Build(args[1], args[2], args[3]);
                case "erfile":
                    // erfile <ELDEN RING\Game> <out dir> <magic> <path> [...]  -> files from the game's archives (research)
                    return TitleScreen.Extract(args[1], args[2], args[3], args.Skip(4).ToArray());
                case "gen3sound":
                    // gen3sound <halo3 / odst / reach map> <snd! tag>  -> how it maps to the FMOD bank (debug)
                    SoundsGen3.Debug(args[1], args[2], DefaultPluginDir, args.Length > 3 ? args[3] : null);
                    return 0;
                case "soundwav":
                    // soundwav <map> <snd! tag> <out dir>  -> one WAV per permutation (listening checks)
                    Sounds.ExportWav(args[1], args[2], args[3]);
                    return 0;
                case "viewmodel":
                {
                    // viewmodel <map> <out dir> [--only k1,k2] [--preview key:anim:frame]
                    //           [--sky <level map> --sky-models key=mode tag;key=mode tag]
                    var rest = args.Skip(3).ToList();
                    string Opt(string name) { var i = rest.IndexOf(name); return i >= 0 && i + 1 < rest.Count ? rest[i + 1] : null; }
                    Viewmodel.Build(args[1], args[2], DefaultPluginDir, Opt("--only"), Opt("--preview"), Opt("--sky"), Opt("--sky-models"));
                    return 0;
                }
                default:
                    Console.Error.WriteLine($"unknown command {args[0]}");
                    return 1;
            }
        }
        catch (Exception e)
        {
            Console.Error.WriteLine($"ERROR: {e}");
            return 2;
        }
    }

    static int List(string mapPath, string[] classes)
    {
        if (classes.Length == 0)
            classes = DefaultClasses;

        var cache = CacheFactory.ReadCacheFile(mapPath);
        Console.WriteLine($"map:    {mapPath}");
        Console.WriteLine($"type:   {cache.CacheType}   build: {cache.BuildString}");
        Console.WriteLine($"tags:   {cache.TagIndex.TagCount} slots, {cache.TagIndex.Count()} readable");

        var byClass = cache.TagIndex.GroupBy(t => t.ClassCode).OrderBy(g => g.Key);
        Console.WriteLine("counts: " + string.Join(" ", byClass.Select(g => $"{g.Key}={g.Count()}")));

        foreach (var cls in classes)
        {
            var items = cache.TagIndex.Where(t => t.ClassCode == cls).OrderBy(t => t.TagName).ToList();
            Console.WriteLine($"--- {cls} ({items.Count})");
            foreach (var t in items)
                Console.WriteLine($"  [{t.Id & 0xFFFF,5}] {t.TagName}");
        }
        return 0;
    }
}
