using System.IO;
using System.Diagnostics;
using System.Text;

namespace H2Convert;

/// <summary>
/// Each game's own menu music for the title screen (user, 2026-11-14: "whatever title screen you get
/// at the beginning of the game to have its matching title screen music (not just halo 2s anymore)";
/// the mod's titlevideo.rs picks a game's menu video, menumusic.rs plays its music).
///
/// The Master Chief Collection plays each game's menu suite from its own Wwise bank
/// (MCC\Content\Paks\MCC-WindowsNoEditor.pak, an Unreal 4 pak v7 with an open index:
/// MCC\Content\WwiseAudio\Windows\Main_Bank.bnk and its streamed .wem files, stored uncompressed).
/// In the bank (v132) one music switch picks by game: its children are a switch per game (each
/// keeps its game's state name, FNV-1 of "halo2", "halo3", "halo3odst", "haloreach", "halo4"; Halo
/// CE's is the one left) holding a playlist of segments, a track each, a .wem each. References are
/// found by scanning objects for each other's ids, playlists' second id list being their play order.
///
/// `titlemusic <MCC folder> <out dir>` -> sounds_title.bin: per game one sound whose parts are its
/// segments in play order ("music:title_KEY:loop"), Wwise Vorbis decoded by vgmstream, 4 or 6
/// channels mixed to stereo, levelled as the area music (Music.cs) and stored as Xbox ADPCM.
/// Halo 2 keeps its own menu music (mainmenu.map, sounds_menu.bin), so it isn't built.
/// </summary>
internal static class TitleMusic
{
    const double TargetRms = 0.1;
    const double PeakCap = 0.89;

    static uint Fnv1(string s)
    {
        uint h = 2166136261;
        foreach (var c in Encoding.ASCII.GetBytes(s.ToLowerInvariant())) { h *= 16777619; h ^= c; }
        return h;
    }

    sealed record PakEntry(long Offset, long Size, int Comp, byte Flags);

    static Dictionary<string, PakEntry> ReadPak(string pak)
    {
        using var f = File.OpenRead(pak);
        var foot = new byte[45];
        f.Seek(-45, SeekOrigin.End);
        f.ReadExactly(foot);
        if (BitConverter.ToUInt32(foot, 1) != 0x5A6F12E1) throw new InvalidDataException("not a UE4 pak (v7 footer)");
        if (foot[0] != 0) throw new InvalidDataException("the pak's index is encrypted");
        long idxOff = BitConverter.ToInt64(foot, 9), idxSize = BitConverter.ToInt64(foot, 17);
        var idx = new byte[idxSize];
        f.Seek(idxOff, SeekOrigin.Begin);
        f.ReadExactly(idx);
        int o = 0;
        string Str()
        {
            int n = BitConverter.ToInt32(idx, o); o += 4;
            if (n == 0) return "";
            if (n < 0) { var s = Encoding.Unicode.GetString(idx, o, -n * 2); o += -n * 2; return s.TrimEnd('\0'); }
            var a = Encoding.UTF8.GetString(idx, o, n); o += n; return a.TrimEnd('\0');
        }
        var mount = Str();
        int count = BitConverter.ToInt32(idx, o); o += 4;
        var map = new Dictionary<string, PakEntry>(StringComparer.OrdinalIgnoreCase);
        for (int i = 0; i < count; i++)
        {
            var name = Str();
            long off = BitConverter.ToInt64(idx, o), size = BitConverter.ToInt64(idx, o + 8);
            int comp = BitConverter.ToInt32(idx, o + 24);
            o += 28 + 20;
            if (comp != 0) { int nb = BitConverter.ToInt32(idx, o); o += 4 + nb * 16; }
            byte flags = idx[o]; o += 1 + 4;
            map[(mount + name).Replace("../", "")] = new PakEntry(off, size, comp, flags);
        }
        return map;
    }

    static byte[] ReadEntry(string pak, PakEntry e)
    {
        if (e.Comp != 0 || e.Flags != 0) throw new InvalidDataException("compressed or encrypted entry");
        using var f = File.OpenRead(pak);
        // Each entry's data follows a copy of its index record (53 bytes for v7, uncompressed).
        f.Seek(e.Offset + 53, SeekOrigin.Begin);
        var b = new byte[e.Size];
        f.ReadExactly(b);
        return b;
    }

    public static void Build(string mccDir, string outDir)
    {
        var pak = new[] { Path.Combine(mccDir, "MCC", "Content", "Paks", "MCC-WindowsNoEditor.pak"), Path.Combine(mccDir, "Content", "Paks", "MCC-WindowsNoEditor.pak") }
            .FirstOrDefault(File.Exists) ?? throw new FileNotFoundException("MCC\\Content\\Paks\\MCC-WindowsNoEditor.pak not found");
        var files = ReadPak(pak);
        const string Audio = "MCC/Content/WwiseAudio/Windows/";
        var bankEntry = files.FirstOrDefault(kv => kv.Key.EndsWith(Audio + "Main_Bank.bnk", StringComparison.OrdinalIgnoreCase)).Value
            ?? throw new FileNotFoundException("Main_Bank.bnk not in the pak");
        var bank = ReadEntry(pak, bankEntry);
        var wems = new Dictionary<uint, PakEntry>();
        foreach (var (name, e) in files)
        {
            var i = name.IndexOf(Audio, StringComparison.OrdinalIgnoreCase);
            if (i < 0 || !name.EndsWith(".wem", StringComparison.OrdinalIgnoreCase)) continue;
            var file = name[(i + Audio.Length)..];
            if (file.Contains('/')) continue;
            if (uint.TryParse(Path.GetFileNameWithoutExtension(file), out var id)) wems[id] = e;
        }

        // The bank's objects (HIRC): type and data (after its id) by id.
        var objs = new Dictionary<uint, (byte type, byte[] data)>();
        for (int o = 0; o + 8 <= bank.Length;)
        {
            var tag = Encoding.ASCII.GetString(bank, o, 4);
            int n = BitConverter.ToInt32(bank, o + 4);
            if (tag == "HIRC")
            {
                int cnt = BitConverter.ToInt32(bank, o + 8), p = o + 12;
                for (int k = 0; k < cnt; k++)
                {
                    byte t = bank[p];
                    int sz = BitConverter.ToInt32(bank, p + 1);
                    uint id = BitConverter.ToUInt32(bank, p + 5);
                    objs[id] = (t, bank[(p + 9)..(p + 5 + sz)]);
                    p += 5 + sz;
                }
            }
            o += 8 + n;
        }
        List<(int at, uint id)> Refs(byte[] d, Func<uint, bool> want)
        {
            var r = new List<(int, uint)>();
            for (int i = 0; i + 4 <= d.Length; i++) { var v = BitConverter.ToUInt32(d, i); if (want(v)) r.Add((i, v)); }
            return r;
        }
        bool Is(uint id, byte t) => objs.TryGetValue(id, out var x) && x.type == t;
        const byte Segment = 10, Track = 11, Switch = 12, Playlist = 13;

        // The switch by game: the music switch with "main_menu" among its keys.
        var top = objs.FirstOrDefault(kv => kv.Value.type == Switch && Refs(kv.Value.data, v => v == Fnv1("main_menu")).Count > 0);
        if (top.Value.data == null) throw new InvalidDataException("no music switch with a main_menu state in the bank");
        var gameSwitches = Refs(top.Value.data, v => v != top.Key && Is(v, Switch)).Select(r => r.id).Distinct().ToList();
        var known = new Dictionary<uint, string> { [Fnv1("halo2")] = "h2", [Fnv1("halo3")] = "h3", [Fnv1("halo3odst")] = "odst", [Fnv1("haloreach")] = "reach", [Fnv1("halo4")] = "h4" };
        var games = new List<(string key, List<uint> wems)>();
        foreach (var sw in gameSwitches)
        {
            var d = objs[sw].data;
            string key = null;
            for (int i = 0; i + 4 <= Math.Min(d.Length, 32); i++) if (known.TryGetValue(BitConverter.ToUInt32(d, i), out var k)) { key = k; break; }
            // Its playlist with the music (another holds silent segments); the play order is the
            // playlist's second id list.
            var list = new List<uint>();
            foreach (var pl in Refs(d, v => v != sw && Is(v, Playlist)).Select(r => r.id).Distinct())
            {
                var segs = Refs(objs[pl].data, v => Is(v, Segment)).Select(r => r.id).ToList();
                if (segs.Count == 0) continue;
                var distinct = segs.Distinct().ToList();
                var second = segs.Skip(distinct.Count).Distinct().ToList();
                var order = second.Concat(distinct.Where(s => !second.Contains(s))).ToList();
                var found = new List<uint>();
                foreach (var seg in order)
                {
                    var tracks = Refs(objs[seg].data, v => Is(v, Track)).Select(r => r.id).Distinct();
                    var w = tracks.SelectMany(t => Refs(objs[t].data, v => wems.ContainsKey(v)).Select(r => r.id)).FirstOrDefault();
                    if (w != 0 && !found.Contains(w)) found.Add(w);
                }
                if (found.Count > list.Count) list = found;
            }
            if (list.Count == 0) continue;
            // The switch that mixes every game's music has them all.
            if (list.Count > 12) { Console.WriteLine($"titlemusic: switch {sw}: {list.Count} pieces (every game's mix), skipped"); continue; }
            games.Add((key ?? "?", list));
        }
        // Halo CE: the game switch no known name was found in.
        var unknown = games.Where(g => g.key == "?").ToList();
        if (unknown.Count == 1) games[games.IndexOf(unknown[0])] = ("h1", unknown[0].wems);
        foreach (var g in games) Console.WriteLine($"titlemusic: {g.key}: {g.wems.Count} pieces ({string.Join(", ", g.wems)})");

        // Decode, mix to stereo, level, encode.
        var exe = SoundsH4.Vgmstream();
        var temp = Path.Combine(outDir, "titlemusic_tmp");
        Directory.CreateDirectory(temp);
        var sounds = new List<(string tag, int rate, List<(string name, byte[] adpcm)> perms)>();
        var table = new List<(string key, string tag)>();
        long bytes = 0;
        foreach (var (key, list) in games.Where(g => g.key != "?" && g.key != "h2"))
        {
            var parts = new List<float[]>();
            int rate = 0;
            foreach (var id in list)
            {
                var wem = Path.Combine(temp, $"{id}.wem");
                File.WriteAllBytes(wem, ReadEntry(pak, wems[id]));
                var wav = wem + ".wav";
                var psi = new ProcessStartInfo(exe) { WorkingDirectory = temp, UseShellExecute = false, RedirectStandardOutput = true, RedirectStandardError = true, CreateNoWindow = true };
                psi.ArgumentList.Add("-o"); psi.ArgumentList.Add(wav); psi.ArgumentList.Add(wem);
                using (var p = Process.Start(psi)) { p.StandardOutput.ReadToEnd(); p.StandardError.ReadToEnd(); p.WaitForExit(); }
                var (pcm, ch, r) = File.Exists(wav) ? SoundsH4.ReadWav(File.ReadAllBytes(wav)) : (Array.Empty<float>(), 0, 0);
                File.Delete(wem);
                if (File.Exists(wav)) File.Delete(wav);
                if (pcm.Length == 0 || ch == 0) { Console.WriteLine($"  {key} {id}: not decoded"); continue; }
                if (rate != 0 && r != rate) { Console.WriteLine($"  {key} {id}: {r} Hz (the others {rate}), skipped"); continue; }
                rate = r;
                parts.Add(Stereo(pcm, ch));
                Console.WriteLine($"  {key} {id}: {pcm.Length / ch / (double)r:F1} s, {ch} channels");
            }
            if (parts.Count == 0) continue;
            double sum = 0; long n = 0; float peak = 1e-6f;
            foreach (var pcm in parts) foreach (var v in pcm) { sum += (double)v * v; n++; peak = Math.Max(peak, Math.Abs(v)); }
            double rms = Math.Sqrt(sum / Math.Max(1, n));
            double gain = rms > 1e-5 ? TargetRms / rms : 1.0;
            gain = Math.Min(gain, PeakCap / peak);
            var tag = $@"music\title_{key}\loop";
            var perms = parts.Select((pcm, i) =>
            {
                var s = new short[pcm.Length];
                for (int k = 0; k < s.Length; k++) s[k] = (short)Math.Clamp(Math.Round(pcm[k] * gain * 32767.0), -32768, 32767);
                return ($"{i}", MccSounds.EncodeXboxAdpcm(s, 2));
            }).ToList();
            bytes += perms.Sum(p => (long)p.Item2.Length);
            sounds.Add((tag, rate, perms));
            table.Add(($"music:title_{key}:loop", tag));
            Console.WriteLine($"titlemusic: {key}: {parts.Count} pieces, {parts.Sum(p => p.Length / 2) / (double)rate:F0} s, gain {20 * Math.Log10(gain):+0.0;-0.0} dB");
        }
        try { Directory.Delete(temp, true); } catch { }
        Directory.CreateDirectory(outDir);
        var path = Path.Combine(outDir, "sounds_title.bin");
        using (var w = new BinaryWriter(File.Create(path)))
        {
            void Str(string s) { var b = Encoding.UTF8.GetBytes(s ?? ""); w.Write((ushort)b.Length); w.Write(b); }
            w.Write(Encoding.ASCII.GetBytes("H2SN"));
            w.Write(2u);
            w.Write((uint)sounds.Count);
            foreach (var (tag, rate, perms) in sounds)
            {
                Str(tag); w.Write((uint)rate); w.Write((ushort)2); w.Write((ushort)perms.Count);
                foreach (var (name, adpcm) in perms)
                {
                    Str(name); w.Write((uint)(adpcm.Length / (36 * 2) * 65)); w.Write((byte)1); w.Write((uint)adpcm.Length);
                    w.Write(adpcm);
                }
            }
            w.Write((uint)table.Count);
            foreach (var (key, tag) in table) { Str(key); w.Write((ushort)1); Str(tag); }
        }
        Console.WriteLine($"wrote {path}: {sounds.Count} menu suites ({bytes / 1048576.0:F1} MB of Xbox ADPCM)");
    }

    /// Interleaved float PCM of 1, 2, 4 (front, back) or 6 (5.1) channels as stereo.
    static float[] Stereo(float[] pcm, int ch)
    {
        int frames = pcm.Length / ch;
        var o = new float[frames * 2];
        const float S = 0.7071f;
        for (int i = 0; i < frames; i++)
        {
            var f = pcm.AsSpan(i * ch, ch);
            float l, r;
            switch (ch)
            {
                case 1: l = r = f[0]; break;
                case 2: l = f[0]; r = f[1]; break;
                case 4: l = (f[0] + S * f[2]) / (1 + S); r = (f[1] + S * f[3]) / (1 + S); break;
                case 6: l = (f[0] + S * f[2] + S * f[4]) / (1 + 2 * S); r = (f[1] + S * f[2] + S * f[5]) / (1 + 2 * S); break;
                default: l = f[0]; r = ch > 1 ? f[1] : f[0]; break;
            }
            o[i * 2] = l;
            o[i * 2 + 1] = r;
        }
        return o;
    }
}
