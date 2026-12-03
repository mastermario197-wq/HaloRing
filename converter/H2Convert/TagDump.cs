using System.Globalization;
using System.IO;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Xml.Linq;
using Reclaimer.Blam.Common;
using H2 = Reclaimer.Blam.Halo2;

namespace H2Convert;

/// <summary>
/// Reads any Halo 2 Vista tag field by field, using an Assembly-format plugin XML for the layout
/// (the ones Project Cartographer ships in mods\plugins). Produces JSON.
///
/// Halo 2 Vista layout facts used here (little endian):
///   tag block  = int32 count, uint32 pointer (8 bytes); pointer -> file address via MetadataTranslator
///   tag ref    = int32 class, int32 datum (8 bytes); tag slot = datum & 0xFFFF
///   string id  = int32; string index = id & 0xFFFF (high byte holds the length)
///   data ref   = int32 size, uint32 pointer (8 bytes)
/// </summary>
internal sealed class TagDump
{
    readonly ICacheFile cache;
    /// <summary>Halo CE (gen 1) encodings: a tag reference is class, name pointer, name length, datum
    /// (16 bytes, datum at +12); a data reference is size, flags, file offset, pointer, 0 (20 bytes,
    /// pointer at +12); no string ids. Halo 2: tag ref class + datum, data ref size + pointer.</summary>
    readonly bool gen1;
    /// <summary>Halo 3, ODST and Reach (gen 3): tag reference = class, name pointer, name length, datum
    /// (datum at +12); data reference = size, flags, 0, pointer, 0 (pointer at +12); tag block = count,
    /// pointer, 0; string ids through the cache's translator (set and index bits). MCC caches store
    /// pointers compressed (the cache's PointerExpander restores them before translation).</summary>
    readonly bool gen3;
    readonly Reclaimer.Blam.Utilities.IPointerExpander expander;
    readonly string pluginDir;
    readonly int maxElements;
    int dataCount;

    /// <summary>When set, the bytes behind every non-empty data ref are written here as files.</summary>
    public string DataDir { get; set; }

    /// <summary>When set, the bytes behind every non-empty data ref are kept here, keyed by the JSON "file" name.</summary>
    public Dictionary<string, byte[]> Blobs { get; set; }

    /// <summary>When true, flags fields come out as their raw integer value instead of a list of names.</summary>
    public bool RawFlags { get; set; }

    public TagDump(ICacheFile cache, string pluginDir, int maxElements = 4096)
    {
        this.cache = cache ?? throw new ArgumentNullException(nameof(cache));
        gen1 = cache is Reclaimer.Blam.Halo1.CacheFile;
        gen3 = cache is Reclaimer.Blam.Common.Gen3.IGen3CacheFile;
        expander = (cache as Reclaimer.Blam.Common.Gen3.IMccCacheFile)?.PointerExpander;
        this.pluginDir = pluginDir;
        // TAGDUMP_MAX=<n>: dump bigger blocks (the material shader bank's 5000 compiled shaders).
        this.maxElements = int.TryParse(Environment.GetEnvironmentVariable("TAGDUMP_MAX"), out var mx) ? mx : maxElements;
    }

    public static string PluginFileName(string classCode) => classCode.Replace('*', '_').Replace('<', '_').Replace('>', '_').TrimEnd() + ".xml";

    /// <summary>Layouts for the Master Chief Collection's Halo 2 (Assembly's Halo2MCC plugins: only the
    /// tags MCC changed, e.g. lsnd gained a remastered looping sound reference at 0x0 that shifts every
    /// field by 8). Next to the Vista plugins as "plugins_mcc"; used for MCC maps when one exists.</summary>
    public static string MccPluginDir(string pluginDir) => SiblingPluginDir(pluginDir, "plugins_mcc");

    /// <summary>A plugin folder next to the Halo 2 Vista one (plugins_mcc: Halo 2 MCC; plugins_h1mcc: Halo CE MCC).</summary>
    public static string SiblingPluginDir(string pluginDir, string name)
    {
        var parent = Path.GetDirectoryName(Path.GetFullPath(pluginDir.TrimEnd(Path.DirectorySeparatorChar, '/')));
        foreach (var d in new[] { Path.Combine(parent ?? "", name), Path.Combine(AppContext.BaseDirectory, name),
                                  Path.Combine(AppContext.BaseDirectory, "..", "..", "..", "..", name) })
            if (Directory.Exists(d)) return d;
        return null;
    }

    /// <summary>The layout folder for a gen-3 cache: Assembly's MCC set for that game, its gaps filled
    /// from the Xbox set (each folder's from_xbox\LIST.txt names those).</summary>
    public static string Gen3PluginFolder(ICacheFile cache) => cache.Metadata.Engine switch
    {
        BlamEngine.Halo3ODST => "plugins_odstmcc",
        BlamEngine.HaloReach => "plugins_reachmcc",
        BlamEngine.Halo4 => "plugins_h4mcc",
        _ => "plugins_h3mcc",
    };

    /// <summary>A pointer read from tag data as a file address.</summary>
    long Address(uint ptr) => cache.DefaultAddressTranslator.GetAddress(expander != null ? expander.Expand((int)ptr) : ptr);

    /// <summary>A pointer read from tag data as a file address (for readers walking raw blocks).</summary>
    public long FileAddress(uint ptr) => Address(ptr);

    public JsonObject Dump(IIndexItem item)
    {
        var path = Path.Combine(pluginDir, PluginFileName(item.ClassCode));
        if (gen1)
            path = Path.Combine(SiblingPluginDir(pluginDir, "plugins_h1mcc") ?? pluginDir, PluginFileName(item.ClassCode));
        else if (gen3)
            path = Path.Combine(SiblingPluginDir(pluginDir, Gen3PluginFolder(cache)) ?? pluginDir, PluginFileName(item.ClassCode));
        else if (cache.Metadata.IsMcc && MccPluginDir(pluginDir) is string mcc && File.Exists(Path.Combine(mcc, PluginFileName(item.ClassCode))))
            path = Path.Combine(mcc, PluginFileName(item.ClassCode));
        if (!File.Exists(path)) throw new FileNotFoundException($"no plugin for class {item.ClassCode}", path);
        var root = XDocument.Load(path).Root;
        using var reader = cache.CreateReader(cache.DefaultAddressTranslator);
        var obj = new JsonObject { ["_tag"] = item.TagName, ["_class"] = item.ClassCode };
        ReadStruct(reader, root, item.MetaPointer.Address, obj, 0);
        return obj;
    }

    void ReadStruct(Reclaimer.IO.EndianReader r, XElement layout, long baseAddr, JsonObject into, int depth)
    {
        foreach (var e in layout.Elements())
        {
            var kind = e.Name.LocalName.ToLowerInvariant();
            if (kind is "revisions" or "revision" or "comment" or "undefined" or "option" or "bit") continue;
            var name = (string)e.Attribute("name") ?? kind;
            var offAttr = (string)e.Attribute("offset");
            if (offAttr == null) continue;
            long addr = baseAddr + ParseInt(offAttr);
            JsonNode value;
            try { value = ReadValue(r, e, kind, addr, depth); }
            catch (Exception ex) { value = $"<error {ex.GetType().Name}: {ex.Message}>"; }
            if (value == null) continue;
            var key = name;
            for (int n = 2; into.ContainsKey(key); n++) key = $"{name} #{n}";
            into[key] = value;
        }
    }

    JsonNode ReadValue(Reclaimer.IO.EndianReader r, XElement e, string kind, long addr, int depth)
    {
        r.Seek(addr, SeekOrigin.Begin);
        switch (kind)
        {
            case "int8": return (int)r.ReadSByte();
            case "uint8": return (int)r.ReadByte();
            case "int16": return (int)r.ReadInt16();
            case "uint16": return (int)r.ReadUInt16();
            case "int32": return r.ReadInt32();
            case "uint32": return r.ReadUInt32();
            case "float32": case "undefined": return F(r.ReadSingle());
            case "degree": return F(r.ReadSingle() * 180f / MathF.PI);
            case "enum8": return Enum(e, r.ReadByte());
            case "enum16": return Enum(e, r.ReadInt16());
            case "enum32": return Enum(e, r.ReadInt32());
            case "flags8": { var v = r.ReadByte(); return RawFlags ? (JsonNode)(long)v : Flags(e, v); }
            case "flags16": { var v = (ushort)r.ReadInt16(); return RawFlags ? (JsonNode)(long)v : Flags(e, v); }
            case "flags32": { var v = r.ReadUInt32(); return RawFlags ? (JsonNode)(long)v : Flags(e, v); }
            case "stringid": return StringId(r.ReadInt32());
            case "tagref":
            {
                // withGroup="false": a bare 4-byte datum (cached shader bitmaps), no class field.
                if (gen1 || gen3) { r.Seek(addr + 12, SeekOrigin.Begin); return TagRef(r.ReadInt32()); }
                if ((string)e.Attribute("withGroup") != "false") r.ReadInt32();
                return TagRef(r.ReadInt32());
            }
            case "datum": return $"0x{r.ReadUInt32():X8}";
            case "rangef": return new JsonArray(F(r.ReadSingle()), F(r.ReadSingle()));
            case "ranged": return new JsonArray(F(r.ReadSingle() * 180f / MathF.PI), F(r.ReadSingle() * 180f / MathF.PI));
            case "range16": return new JsonArray((int)r.ReadInt16(), (int)r.ReadInt16());
            case "point2": case "vector2": return Floats(r, 2);
            case "point3": case "vector3": case "plane2": return Floats(r, 3);
            case "vector4": case "plane3": return Floats(r, 4);
            case "degree2": return new JsonArray(Floats(r, 2).Select(v => (JsonNode)F((float)v.GetValue<double>() * 180f / MathF.PI)).ToArray());
            case "degree3": return new JsonArray(Floats(r, 3).Select(v => (JsonNode)F((float)v.GetValue<double>() * 180f / MathF.PI)).ToArray());
            case "point16": return new JsonArray((int)r.ReadInt16(), (int)r.ReadInt16());
            case "rect16": return new JsonArray((int)r.ReadInt16(), (int)r.ReadInt16(), (int)r.ReadInt16(), (int)r.ReadInt16());
            case "quat16": return new JsonArray((int)r.ReadInt16(), (int)r.ReadInt16(), (int)r.ReadInt16(), (int)r.ReadInt16());
            case "colorf":
                return (string)e.Attribute("alpha") == "true" ? Floats(r, 4) : Floats(r, 3); // ARGB or RGB
            case "color32":
            {
                var v = r.ReadUInt32();
                return $"#{v:X8}"; // AARRGGBB
            }
            case "ascii":
            {
                var size = (int)ParseInt((string)e.Attribute("size") ?? (string)e.Attribute("length") ?? "0x20");
                var bytes = r.ReadBytes(size);
                var end = Array.IndexOf(bytes, (byte)0);
                return Encoding.ASCII.GetString(bytes, 0, end < 0 ? size : end);
            }
            case "utf16":
            {
                var size = (int)ParseInt((string)e.Attribute("size") ?? (string)e.Attribute("length") ?? "0x40");
                var s = Encoding.Unicode.GetString(r.ReadBytes(size));
                var end = s.IndexOf('\0');
                return end < 0 ? s : s[..end];
            }
            case "dataref":
            {
                var size = r.ReadInt32();
                if (gen1 || gen3) r.Seek(addr + 12, SeekOrigin.Begin);
                var ptr = r.ReadUInt32();
                var o = new JsonObject { ["size"] = size, ["pointer"] = $"0x{ptr:X8}" };
                if ((DataDir != null || Blobs != null) && size > 0 && ptr != 0)
                {
                    r.Seek(Address(ptr), SeekOrigin.Begin);
                    var file = $"data_{dataCount++:D3}_{size}.bin";
                    var bytes = r.ReadBytes(size);
                    if (DataDir != null)
                    {
                        Directory.CreateDirectory(DataDir);
                        File.WriteAllBytes(Path.Combine(DataDir, file), bytes);
                    }
                    if (Blobs != null) Blobs[file] = bytes;
                    o["file"] = file;
                }
                return o;
            }
            case "tagblock":
            {
                var count = r.ReadInt32(); var ptr = r.ReadUInt32();
                var arr = new JsonArray();
                if (count <= 0 || ptr == 0) return arr;
                if (count > maxElements) return $"<block of {count} elements (over limit)>";
                var size = ParseInt((string)e.Attribute("elementSize") ?? (string)e.Attribute("entrySize") ?? "0");
                var start = Address(ptr);
                for (int i = 0; i < count; i++)
                {
                    var o = new JsonObject();
                    ReadStruct(r, e, start + i * size, o, depth + 1);
                    arr.Add(o);
                }
                return arr;
            }
            default:
                return null;
        }
    }

    JsonNode StringId(int id)
    {
        if (id == 0) return "";
        if (cache.StringIndex == null) return $"<sid 0x{id:X8}>";
        return cache.StringIndex.TryGetValue(gen3 ? id : id & 0xFFFF, out var s) && s != null ? s : $"<sid 0x{id:X8}>";
    }

    JsonNode TagRef(int datum)
    {
        if (datum == -1 || datum == 0) return null;
        try
        {
            var item = cache.TagIndex[datum & 0xFFFF];
            return $"{item.ClassCode}:{item.TagName}";
        }
        catch { return $"<tag 0x{datum:X8}>"; }
    }

    static JsonNode Enum(XElement e, long v)
    {
        var opt = e.Elements("option").FirstOrDefault(o => ParseInt((string)o.Attribute("value")) == v);
        var n = (string)opt?.Attribute("name");
        return n != null && n != "..." ? $"{n} ({v})" : v.ToString(CultureInfo.InvariantCulture);
    }

    static JsonNode Flags(XElement e, ulong v)
    {
        var set = new JsonArray();
        for (int i = 0; i < 32; i++)
        {
            if ((v & (1UL << i)) == 0) continue;
            var bit = e.Elements("bit").FirstOrDefault(b => (int)ParseInt((string)b.Attribute("index")) == i);
            set.Add((string)bit?.Attribute("name") ?? $"bit {i}");
        }
        return set;
    }

    static JsonArray Floats(Reclaimer.IO.EndianReader r, int n)
    {
        var a = new JsonArray();
        for (int i = 0; i < n; i++) a.Add(F(r.ReadSingle()));
        return a;
    }

    static JsonNode F(float f) => float.IsFinite(f) ? (JsonNode)Math.Round((double)f, 6) : f.ToString(CultureInfo.InvariantCulture);

    static long ParseInt(string s)
    {
        s = s.Trim();
        return s.StartsWith("0x", StringComparison.OrdinalIgnoreCase)
            ? long.Parse(s[2..], NumberStyles.HexNumber, CultureInfo.InvariantCulture)
            : long.Parse(s, CultureInfo.InvariantCulture);
    }

    public static string ToJson(JsonNode n) => n.ToJsonString(new JsonSerializerOptions { WriteIndented = true, Encoder = System.Text.Encodings.Web.JavaScriptEncoder.UnsafeRelaxedJsonEscaping });
}
