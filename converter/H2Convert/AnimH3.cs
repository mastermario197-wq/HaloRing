using System.Buffers.Binary;
using System.IO;
using System.Text.Json.Nodes;
using Reclaimer.Blam.Common;
using H3 = Reclaimer.Blam.Halo3;
using HR = Reclaimer.Blam.HaloReach;
using H4 = Reclaimer.Blam.Halo4;

namespace H2Convert;

/// <summary>
/// Halo 3 / ODST (Master Chief Collection) animation data. A jmad's animations live in tag resources
/// ("Tag Resource Groups": one zone resource per group, members = animations). A resource has a
/// definition (in the zone tag's fixup data: this entry's slice, its pointers given by the entry's
/// "resource fixups") and raw data (pages, read by Reclaimer's ResourceIdentifier.ReadData).
/// model_animation_tag_resource definition (TagTool's ModelAnimationTagResource, gen 3):
///   tag block group members (count, address, 0); member (0x30 bytes): string id name, u32 checksum,
///   s16 frame count, u8 node count, u8 movement data type, packed data sizes (u8 static node flags,
///   u8 animated node flags, s16 movement, s16 pill offset, s16 default (static codec) data,
///   s32 uncompressed data, s32 compressed (animated codec) data), tag data (s32 size, 0, 0, address, 0).
/// The sizes have Halo 2's layout, and so do the codec blobs (AnimCodec decodes them).
/// A fixup is (u32 offset in the definition, u32 address); the address's top bits give its kind
/// (definition-relative or data-relative), the low 28 bits the offset.
/// </summary>
internal static class AnimH3
{
    public sealed class Member
    {
        public string Name;
        public int FrameCount, NodeCount, MovementType;
        public AnimCodec.Sizes Sizes;
        public byte[] Blob;
        /// Halo 4 / Reach: the sizes of the extra data after the flags and movement, one by one.
        public int[] Extra = Array.Empty<int>();
    }

    /// One zone resource entry, whichever engine: its definition slice and pointer fixups.
    sealed class Entry
    {
        public int FixupOffset, FixupSize;
        public List<(int at, int target)> Fixups = new();
        public string Owner;
    }

    static ICacheFile gestaltCache;
    static byte[] fixupData;
    static Func<int, Entry> entryAt;
    static bool reach;
    static bool halo4;

    /// The animations (members) of one tag resource group, by its zone resource datum.
    public static List<Member> ReadGroup(ICacheFile cache, int resourceDatum, bool verbose = false)
    {
        if (!ReferenceEquals(gestaltCache, cache))
        {
            gestaltCache = cache;
            reach = cache.Metadata.Engine == BlamEngine.HaloReach;
            halo4 = cache.Metadata.Engine == BlamEngine.Halo4;
            using var r = cache.CreateReader(cache.DefaultAddressTranslator);
            if (halo4)
            {
                // Halo 4: an entry's definition starts at its first fixup offset (no offset field of
                // its own); its pointer fixups are Reach's (where, masked target).
                var g = cache.TagIndex.GetGlobalTag("zone").ReadMetadata<H4.CacheFileResourceGestaltTag>();
                r.Seek(g.FixupDataPointer.Address, SeekOrigin.Begin);
                fixupData = r.ReadBytes(g.FixupDataSize);
                entryAt = i =>
                {
                    var e = g.ResourceEntries[i];
                    return new Entry { FixupOffset = e.FixupOffsets.FirstOrDefault(), FixupSize = e.FixupSize, Owner = e.OwnerReference.Tag?.TagName,
                                       Fixups = e.ResourceFixups.Select(f => (f.Unknown, f.Offset)).ToList() };
                };
            }
            else if (reach)
            {
                var g = cache.TagIndex.GetGlobalTag("zone").ReadMetadata<HR.CacheFileResourceGestaltTag>();
                r.Seek(g.FixupDataPointer.Address, SeekOrigin.Begin);
                fixupData = r.ReadBytes(g.FixupDataSize);
                entryAt = i =>
                {
                    var e = g.ResourceEntries[i];
                    return new Entry { FixupOffset = e.FixupOffset, FixupSize = e.FixupSize, Owner = e.OwnerReference.Tag?.TagName,
                                       Fixups = e.ResourceFixups.Select(f => (f.Unknown, f.Offset)).ToList() };
                };
            }
            else
            {
                var g = cache.TagIndex.GetGlobalTag("zone").ReadMetadata<H3.CacheFileResourceGestaltTag>();
                r.Seek(g.FixupDataPointer.Address, SeekOrigin.Begin);
                fixupData = r.ReadBytes(g.FixupDataSize);
                entryAt = i =>
                {
                    var e = g.ResourceEntries[i];
                    return new Entry { FixupOffset = e.FixupOffset, FixupSize = e.FixupSize, Owner = e.OwnerReference.Tag?.TagName,
                                       Fixups = e.ResourceFixups.Select(f => (f.Unknown, f.Offset)).ToList() };
                };
            }
        }
        int index = resourceDatum & 0xFFFF;
        var entry = entryAt(index);
        var def = fixupData.AsSpan(entry.FixupOffset, entry.FixupSize).ToArray();
        // Where each pointer in the definition points.
        var fix = new Dictionary<int, uint>();
        foreach (var f in entry.Fixups) fix[f.at] = (uint)f.target;
        if (verbose)
        {
            Console.WriteLine($"resource {index}: definition {def.Length} bytes, {fix.Count} fixups, owner {entry.Owner}");
            foreach (var kv in fix.Take(6)) Console.WriteLine($"  fixup at +0x{kv.Key:X}: 0x{kv.Value:X8}");
            if (Environment.GetEnvironmentVariable("H3ANIM_HEX") != null)
                for (int i = 0; i < def.Length; i += 16)
                    Console.WriteLine($"  {i:X4}: {string.Join(" ", def.Skip(i).Take(16).Select(x => x.ToString("x2")))}");
        }
        var data = halo4 ? new H4.ResourceIdentifier(resourceDatum, cache).ReadData(H4.PageType.Auto)
                 : reach ? new HR.ResourceIdentifier(resourceDatum, cache).ReadData(HR.PageType.Auto)
                         : new H3.ResourceIdentifier(resourceDatum, cache).ReadData(H3.PageType.Auto);
        if (verbose) Console.WriteLine($"  data {data.Length} bytes");

        int I32(int o) => BinaryPrimitives.ReadInt32LittleEndian(def.AsSpan(o));
        int Target(int at) => fix.TryGetValue(at, out var a) ? (int)(a & 0x0FFFFFFF) : -1;

        // The definition's root struct (the members block: count, address, 0) comes after the data it
        // points to; its address is the one fixup that points into the definition, not the data.
        var root = fix.Where(kv => (kv.Value >> 28) != 4).Select(kv => kv.Key).DefaultIfEmpty(-1).First();
        int count = root >= 4 ? I32(root - 4) : def.Length / 0x30;
        int members = root >= 4 ? Target(root) : 0;
        if (verbose) Console.WriteLine($"  members block at +0x{root - 4:X}: {count} members at +0x{members:X}");
        var list = new List<Member>();
        // Reach's member is 0x64 bytes: its packed sizes are ints in another order (TagTool's
        // PackedDataSizesStructReach: static data, compressed data, static node flags, animated node
        // flags, movement, then 12 sizes of extra data after the flags), its tag data at +0x50.
        // Halo 4's is 0x68: Reach's shifted by 4 (a 32-bit word first, then the checksum at +4, frames
        // at +8; sizes from +0x10, the total at +0x54, the data pointer at +0x60). Read from the
        // Assault Rifle's graph (2026-11-10): 23 members x 0x68 + the 12-byte root = its 2404 bytes,
        // and each total is the sum of its parts.
        int stride = halo4 ? 0x68 : reach ? 0x64 : 0x30;
        if (members < 0 || members + count * stride > def.Length) throw new InvalidDataException("group members block out of range");
        for (int i = 0; i < count; i++)
        {
            int m = members + i * stride;
            AnimCodec.Sizes sizes;
            int size, at;
            int[] extras = Array.Empty<int>();
            if (halo4)
            {
                // Sizes: static data +0x0C, animated data +0x10 (one codec block, header-sized), static node
                // flags +0x14, animated node flags +0x18, movement +0x1C, the rest +0x20..+0x50; in the
                // blob in the decoder's order (data, flags, movement, the rest).
                int extra = 0;
                for (int k = 0; k < 13; k++) extra += I32(m + 0x20 + 4 * k);
                sizes = new AnimCodec.Sizes(I32(m + 0x14), I32(m + 0x18), I32(m + 0x1C), extra, I32(m + 0x0C), 0, I32(m + 0x10));
                extras = Enumerable.Range(0, 13).Select(k => I32(m + 0x20 + 4 * k)).ToArray();
                size = I32(m + 0x54);
                at = Target(m + 0x60);
            }
            else if (reach)
            {
                int extra = 0;
                for (int k = 0; k < 12; k++) extra += I32(m + 0x20 + 4 * k);
                sizes = new AnimCodec.Sizes(I32(m + 0x14), I32(m + 0x18), I32(m + 0x1C), extra, I32(m + 0x0C), 0, I32(m + 0x10));
                size = I32(m + 0x50);
                at = Target(m + 0x5C);
            }
            else
            {
                sizes = new AnimCodec.Sizes(def[m + 12], def[m + 13], BinaryPrimitives.ReadInt16LittleEndian(def.AsSpan(m + 14)),
                    BinaryPrimitives.ReadInt16LittleEndian(def.AsSpan(m + 16)), BinaryPrimitives.ReadInt16LittleEndian(def.AsSpan(m + 18)),
                    I32(m + 20), I32(m + 24));
                size = I32(m + 28);
                at = Target(m + 40);
            }
            var mem = new Member
            {
                Name = cache.StringIndex.TryGetValue(I32(m), out var s) ? s : $"<sid 0x{I32(m):X8}>",
                FrameCount = BinaryPrimitives.ReadInt16LittleEndian(def.AsSpan(m + 8)),
                NodeCount = def[m + 10],
                MovementType = def[m + 11],
                Sizes = sizes,
                Extra = extras,
                Blob = at >= 0 && size > 0 && at + size <= data.Length ? data.AsSpan(at, size).ToArray() : Array.Empty<byte>(),
            };
            if (verbose && mem.Blob.Length > 0)
                Console.WriteLine($"      first bytes: {string.Join(" ", mem.Blob.Take(24).Select(x => x.ToString("x2")))}");
            if (verbose)
                Console.WriteLine($"  [{i}] {mem.Name}: {mem.FrameCount} frames, {mem.NodeCount} nodes, data {size} bytes at {at} " +
                                  $"(sizes {sizes.StaticFlags}/{sizes.AnimatedFlags}/{sizes.Movement}/{sizes.Unknown04}/{sizes.StaticData}/{sizes.Unknown08}/{sizes.AnimatedData} = {sizes.Total})");
            list.Add(mem);
        }
        return list;
    }

    /// Reach's graphs keep each animation's frame count, type, events and resource link in a nested
    /// "Shared Animation Data" entry (or share another animation's: "Shared Animation Index"), and
    /// number the types one higher (None 0, Base 1, Overlay 2, Replacement 3). Flattened here into
    /// Halo 3's shape (Base 0, Overlay 1, Replacement 2) so the rest of the converter reads it as is.
    public static JsonObject NormalizeReach(JsonObject jmad)
    {
        if (jmad["Animations"] is not JsonArray anims) return jmad;
        var shared = new List<JsonObject>();
        foreach (var a in anims.OfType<JsonObject>())
            shared.Add((a["Shared Animation Data"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault());
        for (int i = 0; i < anims.Count; i++)
        {
            if (anims[i] is not JsonObject a) continue;
            var sd = shared[i];
            if (sd == null && a["Shared Animation Index"]?.GetValue<int>() is int si && si >= 0 && si < shared.Count) sd = shared[si];
            if (sd == null || a.ContainsKey("Frame Count")) continue;
            foreach (var kv in sd.ToList())
            {
                if (a.ContainsKey(kv.Key)) continue;
                a[kv.Key] = kv.Value?.DeepClone();
            }
            var type = a["Animation Type"]?.ToString() ?? "";
            int lp = type.LastIndexOf('('), rp = type.LastIndexOf(')');
            if (lp >= 0 && rp > lp && int.TryParse(type[(lp + 1)..rp], out var tv))
                a["Animation Type"] = $"{type[..lp].Trim()} ({Math.Max(0, tv - 1)})";
        }
        return jmad;
    }

    /// Diagnostic: h3anim <map> <jmad tag> [plugin dir]: lists the jmad's animations with their codecs.
    public static void Report(string mapPath, string jmadTag, string pluginDir)
    {
        var cache = CacheFactory.ReadCacheFile(mapPath);
        var dumper = new TagDump(cache, pluginDir);
        var jmad = NormalizeReach(dumper.Dump(ModelExport.FindTag(cache, "jmad", jmadTag)));
        var groups = (jmad["Tag Resource Groups"] as JsonArray)?.OfType<JsonObject>().ToList() ?? new();
        var anims = (jmad["Animations"] as JsonArray)?.OfType<JsonObject>().ToList() ?? new();
        var pool = AnimCodec.SharedPool.From(jmad);
        int nodes = (jmad["Skeleton Nodes"] as JsonArray)?.Count ?? 0;
        Console.WriteLine($"{jmadTag}: {anims.Count} animations, {nodes} nodes, {groups.Count} resource groups");
        var members = new List<List<Member>>();
        foreach (var g in groups)
        {
            var datum = Convert.ToInt32(g["[zone] Asset Datum"]?.GetValue<string>() ?? "0", 16);
            members.Add(ReadGroup(cache, datum, verbose: true));
        }
        foreach (var a in anims)
        {
            int gi = a["Resource Group Index"]?.GetValue<int>() ?? -1, mi = a["Resource Group Member Index"]?.GetValue<int>() ?? -1;
            var name = a["Name"]?.GetValue<string>();
            if (gi < 0 || gi >= members.Count || mi < 0 || mi >= members[gi].Count) { Console.WriteLine($"  {name}: no member"); continue; }
            var m = members[gi][mi];
            // H2C_ANIM_DUMP=<dir>: each animation's raw data as <name>.bin plus its sizes (codec study).
            if (Environment.GetEnvironmentVariable("H2C_ANIM_DUMP") is string dumpDir && dumpDir != "")
            {
                Directory.CreateDirectory(dumpDir);
                var file = string.Concat(name.Select(ch => char.IsLetterOrDigit(ch) || ch == '_' ? ch : '-'));
                File.WriteAllBytes(Path.Combine(dumpDir, file + ".bin"), m.Blob);
                var s = m.Sizes;
                File.WriteAllText(Path.Combine(dumpDir, file + ".txt"),
                    $"{m.FrameCount} {nodes} {s.StaticFlags} {s.AnimatedFlags} {s.Movement} {s.Unknown04} {s.StaticData} {s.Unknown08} {s.AnimatedData} {m.MovementType}\n{string.Join(" ", m.Extra)}\n");
            }
            try
            {
                var codec = new AnimCodec(m.Blob, nodes, m.FrameCount, m.Sizes, m.Extra, pool);
                Console.WriteLine($"  {name}: {m.FrameCount} frames, codecs {string.Join("+", codec.CodecNames)}");
            }
            catch (Exception e) { Console.WriteLine($"  {name}: decode failed: {e.Message}"); }
        }
    }
}
