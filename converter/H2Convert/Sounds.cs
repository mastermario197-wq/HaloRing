using System.IO;
using System.Text;
using System.Text.Json.Nodes;
using Reclaimer.Blam.Common;
using H2 = Reclaimer.Blam.Halo2;

namespace H2Convert;

/// <summary>
/// Halo 2 sounds for the mod: the sound tags (snd!) the weapons, grenades and shields use, read
/// through Reclaimer, Xbox ADPCM decoded to 16-bit PCM here, written to sounds.bin with a table of
/// which sounds play when.
///
/// File format (little endian; str = u16 byte length + UTF-8):
///   "H2SN" u32 version=2
///   u32 soundCount; per sound: str tag, u32 sampleRate, u16 channels, u16 permutationCount;
///       per permutation: str name, u32 frames, u8 codec (1 = Xbox ADPCM: 36-byte blocks per channel,
///       65 frames each), u32 byteCount, bytes
///   u32 tableCount; per entry: str key, u16 count, str tags[count] ("" = no sound at that index)
/// Table keys: "weapon:KEY:fire", "weapon:KEY:dry", "weapon:KEY:anim" (the first-person animation
/// graph's sound references, in order: animation sound events index them), "grenade:frag:explode",
/// "grenade:frag:loop", "grenade:frag:bounce", "grenade:plasma:explode", "grenade:plasma:start",
/// "grenade:plasma:loop", "weapon:KEY:detonate[_alt]", "weapon:KEY:super[_alt]" (Needler supercombine),
/// "weapon:KEY:flight[_alt]" (a projectile's flight loop), "weapon:KEY:bounce[_alt]", "ui:shield_charge", "ui:shield_depleted", "ui:shield_low", "ui:shield_hit".
/// </summary>
internal static class Sounds
{
    static ICacheFile cache;
    static TagDump dumper;

    static string Ref(JsonNode n)
    {
        var s = n?.GetValue<string>() ?? "";
        return s.Contains(':') ? s[(s.IndexOf(':') + 1)..] : s;
    }

    static string RefClass(JsonNode n)
    {
        var s = n?.GetValue<string>() ?? "";
        return s.Contains(':') ? s[..s.IndexOf(':')].Trim() : "";
    }

    static JsonObject Dump(string cls, string tag)
    {
        try { return dumper.Dump(ModelExport.FindTag(cache, cls, tag)); }
        catch (Exception e) { Console.WriteLine($"  {cls} {tag}: {e.Message}"); return null; }
    }

    /// The sounds an effect field names: an effect's sound parts, or a sound or looping sound directly.
    static List<string> FieldSounds(JsonNode n) => RefClass(n) switch
    {
        "snd!" => new List<string> { Ref(n) },
        "lsnd" => LoopSound(Ref(n)),
        "effe" => EffectSounds(Ref(n)),
        _ => new List<string>(),
    };

    /// The sounds an effect plays (its sound parts; looping sounds by their loop track).
    static List<string> EffectSounds(string effect)
    {
        var list = new List<string>();
        if (string.IsNullOrEmpty(effect)) return list;
        var effe = Dump("effe", effect);
        foreach (var ev in (effe?["Events"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
            foreach (var part in (ev["Parts"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
            {
                var cls = RefClass(part["Type"]);
                if (cls == "snd!") list.Add(Ref(part["Type"]));
                else if (cls == "lsnd") list.AddRange(LoopSound(Ref(part["Type"])));
            }
        return list;
    }

    /// Material effect types (the Effects block of a "foot" tag): what a projectile does on landing.
    const int MaterialDetonation = 15, MaterialBounce = 19;

    /// A projectile's sound for one material effect type, on the default material (or, with
    /// `anyMaterial`, the first material that has one): the sound itself, or its effect's sounds.
    static List<string> MaterialSounds(JsonObject proj, int type, bool anyMaterial)
    {
        var list = new List<string>();
        if (RefClass(proj["Material Effects"]) != "foot") return list;
        var foot = Dump("foot", Ref(proj["Material Effects"]));
        var effects = (foot?["Effects"] as JsonArray)?.OfType<JsonObject>().ToList();
        if (effects == null || type >= effects.Count) return list;
        var e = effects[type];
        IEnumerable<JsonObject> Pick(string block) =>
            (e[block] as JsonArray ?? new JsonArray()).OfType<JsonObject>()
                .Where(x => RefClass(x["Tag"]).Length > 0)
                .Where(x => anyMaterial || x["Global Material Name"]?.GetValue<string>() == "default_material")
                .OrderBy(x => x["Global Material Name"]?.GetValue<string>() == "default_material" ? 0 : 1);
        var sound = Pick("Sounds").FirstOrDefault();
        if (sound != null) list.AddRange(FieldSounds(sound["Tag"]));
        if (list.Count == 0)
            foreach (var fx in Pick("Effects").Take(1)) list.AddRange(FieldSounds(fx["Tag"]));
        return list;
    }

    /// A looping sound's main loop.
    static List<string> LoopSound(string lsnd)
    {
        var list = new List<string>();
        var tag = Dump("lsnd", lsnd);
        foreach (var track in (tag?["Tracks"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
        {
            var loop = Ref(track["Loop"]);
            if (loop.Length > 0) { list.Add(loop); break; }
        }
        return list;
    }

    public static void Build(string mapPath, string outDir, string pluginDir)
    {
        cache = CacheFactory.ReadCacheFile(mapPath);
        dumper = new TagDump(cache, pluginDir);
        var table = new List<(string key, List<string> tags)>();
        void Add(string key, IEnumerable<string> tags, bool keepBlanks = false)
        {
            // Classic sounds only: MCC's tags also point at Halo 2 Anniversary's (sound_remastered\...),
            // blanked where a list's positions matter (animation sound events index it).
            tags = tags.Select(t => t != null && t.StartsWith(@"sound_remastered\", StringComparison.OrdinalIgnoreCase) ? "" : t);
            var l = keepBlanks ? tags.ToList() : tags.Where(t => !string.IsNullOrEmpty(t)).Distinct().ToList();
            if (l.All(string.IsNullOrEmpty)) return;
            table.Add((key, l));
        }

        foreach (var spec in Runtime.Weapons)
        {
            var weap = Dump("weap", spec.Tag);
            if (weap == null) continue;
            var barrels = (weap["Barrels"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().ToList();
            var fire = new List<string>();
            var dry = new List<string>();
            foreach (var b in barrels.Take(1))
                foreach (var fe in (b["Firing Effects"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                {
                    fire.AddRange(FieldSounds(fe["Firing Effect"]));
                    dry.AddRange(FieldSounds(fe["Empty Effect"]));
                }
            Add($"weapon:{spec.Key}:fire", fire);
            Add($"weapon:{spec.Key}:dry", dry);
            // Scoping in and out (the sniper's and Battle Rifle's clicks).
            Add($"weapon:{spec.Key}:zoom_in", FieldSounds(weap["Zoom-In Sound"]));
            Add($"weapon:{spec.Key}:zoom_out", FieldSounds(weap["Zoom-Out Sound"]));
            // Projectile weapons: the explosion where the shot lands (and the Needler's supercombine),
            // per barrel ("detonate" primary, "detonate_alt" the Plasma Pistol's charged bolt).
            for (int bi = 0; bi < barrels.Count && bi < 2; bi++)
            {
                if (RefClass(barrels[bi]["Projectile"]) != "proj") continue;
                var proj = Dump("proj", Ref(barrels[bi]["Projectile"]));
                if (proj == null) continue;
                var suffix = bi == 0 ? "" : "_alt";
                // The detonation sound: the projectile's detonation effects and sound, else its material
                // effects (the rocket borrows the frag's explosion there).
                var det = FieldSounds(proj["Airborne Detonation Effect"]).Concat(FieldSounds(proj["Ground Detonation Effect"]))
                    .Concat(FieldSounds(proj["Detonation Sound"])).Distinct().ToList();
                if (det.Count == 0) det = MaterialSounds(proj, MaterialDetonation, anyMaterial: false);
                // The plugin names some projectiles' detonation effect "Impact Effect".
                if (det.Count == 0) det = FieldSounds(proj["Impact Effect"]);
                Add($"weapon:{spec.Key}:detonate{suffix}", det);
                var sup = new List<string>();
                foreach (var (k, v) in proj)
                    if (k.StartsWith("Super Detonation") && v is JsonValue jv && jv.TryGetValue<string>(out _)) sup.AddRange(FieldSounds(v));
                Add($"weapon:{spec.Key}:super{suffix}", sup);
                var loops = new List<string>();
                foreach (var att in (proj["Attachments"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                    if (RefClass(att["Type"]) == "lsnd") loops.AddRange(LoopSound(Ref(att["Type"])));
                Add($"weapon:{spec.Key}:flight{suffix}", loops);
                Add($"weapon:{spec.Key}:bounce{suffix}", MaterialSounds(proj, MaterialBounce, anyMaterial: true));
                if (det.Count + sup.Count + loops.Count > 0)
                    Console.WriteLine($"  {spec.Key} projectile{suffix}: detonation {det.Count}, super {sup.Count}, flight loop {loops.Count}");
            }
            var fp = (weap["First Person"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault();
            var jmad = Dump("jmad", Ref(fp?["First Person Animations"]));
            var refs = (jmad?["Sound References"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().Select(r => Ref(r["Sound"])).ToList();
            Add($"weapon:{spec.Key}:anim", refs, keepBlanks: true);
            Console.WriteLine($"sounds {spec.Key}: fire {fire.Count}, dry {dry.Count}, animation {refs.Count}");
        }

        foreach (var (name, tag) in new[] { ("frag", @"objects\weapons\grenade\frag_grenade\frag_grenade"), ("plasma", @"objects\weapons\grenade\plasma_grenade\plasma_grenade") })
        {
            var proj = Dump("proj", tag);
            if (proj == null) continue;
            var explode = FieldSounds(proj["Airborne Detonation Effect"]).Concat(FieldSounds(proj["Ground Detonation Effect"]));
            Add($"grenade:{name}:explode", explode);
            Add($"grenade:{name}:start", FieldSounds(proj["Detonation Started"]));
            var loops = new List<string>();
            foreach (var att in (proj["Attachments"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                if (RefClass(att["Type"]) == "lsnd") loops.AddRange(LoopSound(Ref(att["Type"])));
            Add($"grenade:{name}:loop", loops);
            Console.WriteLine($"sounds {name} grenade: explode {explode.Count()}, loop {loops.Count}");
        }
        // Frag bounces (the grenade's own bounce sounds).
        Add("grenade:frag:bounce", new[] { @"sound\weapons\frag_grenade\frag_bnc_dirt" });
        // The Plasma Pistol charging (user, 2026-11-14: "halo 2s plasma pistol has no charge sound"): its
        // "charging" looping sound (the weapon's primary_charged attachment), start then loop.
        Add("weapon:plasma_pistol:charge_in", new[] { @"sound\weapons\plasma_pistol\startcharge" });
        Add("weapon:plasma_pistol:charge_loop", new[] { @"sound\weapons\plasma_pistol\charge" });
        // The Warthog (drawn in place of Torrent): engine loops (left and right), start/stop, horn,
        // skid, crash, and Chief getting in and out.
        const string Hog = @"sound\vehicles\warthog\";
        Add("vehicle:warthog:engine", new[] { Hog + @"new_warthog_left\track1\loop", Hog + @"new_warthog_right\track1\loop" });
        Add("vehicle:warthog:start", new[] { Hog + @"new_warthog_left\track1\in", Hog + @"new_warthog_right\track1\in" });
        Add("vehicle:warthog:stop", new[] { Hog + @"new_warthog_left\track1\out", Hog + @"new_warthog_right\track1\out" });
        Add("vehicle:warthog:horn_in", new[] { Hog + @"warthog_horn\horn_loop\in" });
        Add("vehicle:warthog:horn", new[] { Hog + @"warthog_horn\horn_loop\loop" });
        Add("vehicle:warthog:skid", new[] { Hog + @"skid_dirt\skid_dirt\alt_loop" });
        Add("vehicle:warthog:crash", new[] { Hog + @"jeep_crash_hard" });
        Add("vehicle:warthog:enter", new[] { @"sound\characters\masterchief\mc_warthog_d_enter" });
        Add("vehicle:warthog:exit", new[] { @"sound\characters\masterchief\mc_warthog_d_exit" });
        Add("ui:shield_charge", new[] { @"sound\ui\shield_charge\charge\loop" });
        Add("ui:shield_depleted", new[] { @"sound\ui\shield_depleted\deplete\loop" });
        Add("ui:shield_low", new[] { @"sound\ui\shield_low\low\loop" });
        Add("ui:shield_hit", new[] { @"sound\ui\shield_hit" });
        // Chief's death (his own combat dialogue): normal, and from a fall.
        Add("player:death", new[] { @"sound\dialog\combat\masterchief\death" });
        Add("player:fall_death", new[] { @"sound\dialog\combat\masterchief\fall_death" });

        WriteBank(Path.Combine(outDir, "sounds.bin"), table);
    }

    /// Halo 2's main menu music (mainmenu.map) for Elden Ring's title menu: sounds_menu.bin, an
    /// extra bank the mod loads with sounds.bin (user, 2026-10-30: "i want to change elden rings main
    /// menu music to halo 2s main menu music").
    public static void BuildMenuMusic(string mainmenuMap, string outDir)
    {
        cache = CacheFactory.ReadCacheFile(mainmenuMap);
        var table = new List<(string key, List<string> tags)>
        {
            ("music:menu:in", new List<string> { @"sound\ui\main_menu_music\menu_music\in" }),
            ("music:menu:loop", new List<string> { @"sound\ui\main_menu_music\menu_music\loop" }),
        };
        WriteBank(Path.Combine(outDir, "sounds_menu.bin"), table);
    }

    /// Decodes every sound the table names (from `cache`) and writes them as an H2SN v2 bank.
    static void WriteBank(string path, List<(string key, List<string> tags)> table)
    {
        // Decode every sound the table names.
        var tags = table.SelectMany(t => t.tags).Where(t => t.Length > 0).Distinct().ToList();
        var decoded = new List<(string tag, int rate, int channels, List<(string name, byte[] adpcm)> perms)>();
        long bytes = 0;
        // MCC's Halo 2 keeps its audio in sounds_*.dat (Opus etc.): MccSounds reads it.
        var mcc = MccSounds.Applies(cache) ? new MccSounds(cache) : null;
        if (mcc != null) Console.WriteLine("sounds: Master Chief Collection Halo 2 (sounds_neutral.dat / sounds_en.dat)");
        foreach (var tag in tags)
        {
            try
            {
                var item = ModelExport.FindTag(cache, "snd!", tag);
                if (mcc != null)
                {
                    var (mrate, mch, mperms) = mcc.Read(item);
                    if (mperms.Count == 0) { Console.WriteLine($"  {tag}: no audio"); continue; }
                    bytes += mperms.Sum(p => (long)p.adpcm.Length);
                    decoded.Add((tag, mrate, mch, mperms));
                    continue;
                }
                var snd = item.ReadMetadata<H2.SoundTag>();
                if (snd.CompressionCodec != H2.CompressionCodec.XboxAdpcm || snd.Encoding == H2.Encoding.Codec)
                {
                    Console.WriteLine($"  {tag}: {snd.CompressionCodec}/{snd.Encoding} not supported; skipped");
                    continue;
                }
                int channels = snd.Encoding == H2.Encoding.Stereo ? 2 : 1;
                // Kept in Halo 2's own Xbox ADPCM (whole 36-byte blocks per channel); the mod decodes it.
                int block = 36 * channels;
                var perms = snd.GetContent().Permutations.Select(p => (p.Name, p.SoundData.Take(p.SoundData.Length / block * block).ToArray())).ToList();
                bytes += perms.Sum(p => (long)p.Item2.Length);
                decoded.Add((tag, snd.SampleRateInt, channels, perms));
            }
            catch (Exception e) { Console.WriteLine($"  {tag}: {e.GetType().Name}: {e.Message}"); }
        }

        Directory.CreateDirectory(Path.GetDirectoryName(path));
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
        Console.WriteLine($"wrote {path}: {decoded.Count} sounds ({bytes / 1048576.0:F1} MB of Xbox ADPCM), {table.Count} table entries");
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

    static short Step(ref int pred, ref int index, int nibble)
    {
        int step = StepTable[index];
        int diff = step >> 3;
        if ((nibble & 1) != 0) diff += step >> 2;
        if ((nibble & 2) != 0) diff += step >> 1;
        if ((nibble & 4) != 0) diff += step;
        pred = (nibble & 8) != 0 ? pred - diff : pred + diff;
        pred = Math.Clamp(pred, -32768, 32767);
        index = Math.Clamp(index + IndexTable[nibble], 0, 88);
        return (short)pred;
    }

    /// Xbox ADPCM (IMA ADPCM, 36-byte blocks per channel): per block, each channel's header (initial
    /// sample, step index), then eight groups of four bytes per channel, low nibble first: 65 frames.
    public static short[] DecodeXboxAdpcm(byte[] data, int channels)
    {
        int block = 36 * channels;
        int blocks = data.Length / block;
        var output = new short[blocks * 65 * channels];
        var pred = new int[channels];
        var index = new int[channels];
        var tmp = new short[channels, 64];
        int o = 0;
        for (int b = 0; b < blocks; b++)
        {
            int p = b * block;
            for (int c = 0; c < channels; c++)
            {
                pred[c] = (short)(data[p + c * 4] | (data[p + c * 4 + 1] << 8));
                index[c] = Math.Clamp((int)data[p + c * 4 + 2], 0, 88);
                output[o + c] = (short)pred[c];
            }
            p += 4 * channels;
            for (int g = 0; g < 8; g++)
                for (int c = 0; c < channels; c++)
                    for (int k = 0; k < 4; k++)
                    {
                        byte v = data[p++];
                        tmp[c, g * 8 + k * 2] = Step(ref pred[c], ref index[c], v & 15);
                        tmp[c, g * 8 + k * 2 + 1] = Step(ref pred[c], ref index[c], v >> 4);
                    }
            for (int s = 0; s < 64; s++)
                for (int c = 0; c < channels; c++)
                    output[o + (s + 1) * channels + c] = tmp[c, s];
            o += 65 * channels;
        }
        return output;
    }

    /// Writes one sound's permutations as WAV files (for listening checks).
    public static void ExportWav(string mapPath, string tag, string outDir)
    {
        var c = CacheFactory.ReadCacheFile(mapPath);
        var snd = ModelExport.FindTag(c, "snd!", tag).ReadMetadata<H2.SoundTag>();
        int channels = snd.Encoding == H2.Encoding.Stereo ? 2 : 1;
        Directory.CreateDirectory(outDir);
        foreach (var p in snd.GetContent().Permutations)
        {
            var pcm = DecodeXboxAdpcm(p.SoundData, channels);
            var file = Path.Combine(outDir, p.Name + ".wav");
            using var w = new BinaryWriter(File.Create(file));
            int dataBytes = pcm.Length * 2;
            w.Write(Encoding.ASCII.GetBytes("RIFF")); w.Write(36 + dataBytes); w.Write(Encoding.ASCII.GetBytes("WAVEfmt "));
            w.Write(16); w.Write((short)1); w.Write((short)channels); w.Write(snd.SampleRateInt); w.Write(snd.SampleRateInt * channels * 2);
            w.Write((short)(channels * 2)); w.Write((short)16); w.Write(Encoding.ASCII.GetBytes("data")); w.Write(dataBytes);
            var raw = new byte[dataBytes];
            Buffer.BlockCopy(pcm, 0, raw, 0, dataBytes);
            w.Write(raw);
            Console.WriteLine($"{file}: {pcm.Length / channels} frames, {pcm.Length / channels / (double)snd.SampleRateInt:F2} s");
        }
    }
}
