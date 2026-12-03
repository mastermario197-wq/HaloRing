using System.IO;
using System.Numerics;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace H2Convert;

/// <summary>
/// Minimal glTF 2.0 binary (.glb) writer: one buffer, accessors, meshes, nodes, one skin, PNG images.
/// </summary>
internal sealed class Glb
{
    readonly MemoryStream bin = new();
    readonly JsonArray bufferViews = new();
    readonly JsonArray accessors = new();
    readonly JsonArray meshes = new();
    readonly JsonArray nodes = new();
    readonly JsonArray materials = new();
    readonly JsonArray textures = new();
    readonly JsonArray images = new();
    readonly JsonArray samplers = new();
    readonly JsonArray skins = new();
    readonly JsonArray sceneNodes = new();

    const int ARRAY_BUFFER = 34962;
    const int ELEMENT_ARRAY_BUFFER = 34963;
    const int FLOAT = 5126, UNSIGNED_BYTE = 5121, UNSIGNED_SHORT = 5123, UNSIGNED_INT = 5125;

    int AddView(byte[] data, int? target)
    {
        while (bin.Length % 4 != 0) bin.WriteByte(0);
        var offset = (int)bin.Length;
        bin.Write(data);
        var view = new JsonObject { ["buffer"] = 0, ["byteOffset"] = offset, ["byteLength"] = data.Length };
        if (target.HasValue) view["target"] = target.Value;
        bufferViews.Add(view);
        return bufferViews.Count - 1;
    }

    int AddAccessor(int view, int componentType, int count, string type, float[] min = null, float[] max = null, bool normalized = false)
    {
        var a = new JsonObject { ["bufferView"] = view, ["componentType"] = componentType, ["count"] = count, ["type"] = type };
        if (normalized) a["normalized"] = true;
        if (min != null) a["min"] = new JsonArray(min.Select(v => (JsonNode)v).ToArray());
        if (max != null) a["max"] = new JsonArray(max.Select(v => (JsonNode)v).ToArray());
        accessors.Add(a);
        return accessors.Count - 1;
    }

    public int AddVec3(IReadOnlyList<Vector3> v, bool withBounds)
    {
        var data = new byte[v.Count * 12];
        var span = System.Runtime.InteropServices.MemoryMarshal.Cast<byte, float>(data.AsSpan());
        Vector3 mn = new(float.MaxValue), mx = new(float.MinValue);
        for (int i = 0; i < v.Count; i++)
        {
            span[i * 3] = v[i].X; span[i * 3 + 1] = v[i].Y; span[i * 3 + 2] = v[i].Z;
            mn = Vector3.Min(mn, v[i]); mx = Vector3.Max(mx, v[i]);
        }
        var view = AddView(data, ARRAY_BUFFER);
        return withBounds
            ? AddAccessor(view, FLOAT, v.Count, "VEC3", new[] { mn.X, mn.Y, mn.Z }, new[] { mx.X, mx.Y, mx.Z })
            : AddAccessor(view, FLOAT, v.Count, "VEC3");
    }

    public int AddVec2(IReadOnlyList<Vector2> v)
    {
        var data = new byte[v.Count * 8];
        var span = System.Runtime.InteropServices.MemoryMarshal.Cast<byte, float>(data.AsSpan());
        for (int i = 0; i < v.Count; i++) { span[i * 2] = v[i].X; span[i * 2 + 1] = v[i].Y; }
        return AddAccessor(AddView(data, ARRAY_BUFFER), FLOAT, v.Count, "VEC2");
    }

    public int AddVec4(IReadOnlyList<Vector4> v)
    {
        var data = new byte[v.Count * 16];
        var span = System.Runtime.InteropServices.MemoryMarshal.Cast<byte, float>(data.AsSpan());
        for (int i = 0; i < v.Count; i++) { span[i * 4] = v[i].X; span[i * 4 + 1] = v[i].Y; span[i * 4 + 2] = v[i].Z; span[i * 4 + 3] = v[i].W; }
        return AddAccessor(AddView(data, ARRAY_BUFFER), FLOAT, v.Count, "VEC4");
    }

    public int AddJoints(IReadOnlyList<(ushort, ushort, ushort, ushort)> j)
    {
        var data = new byte[j.Count * 8];
        var span = System.Runtime.InteropServices.MemoryMarshal.Cast<byte, ushort>(data.AsSpan());
        for (int i = 0; i < j.Count; i++) { span[i * 4] = j[i].Item1; span[i * 4 + 1] = j[i].Item2; span[i * 4 + 2] = j[i].Item3; span[i * 4 + 3] = j[i].Item4; }
        return AddAccessor(AddView(data, ARRAY_BUFFER), UNSIGNED_SHORT, j.Count, "VEC4");
    }

    public int AddIndices(IReadOnlyList<int> idx)
    {
        var data = new byte[idx.Count * 4];
        var span = System.Runtime.InteropServices.MemoryMarshal.Cast<byte, uint>(data.AsSpan());
        for (int i = 0; i < idx.Count; i++) span[i] = (uint)idx[i];
        return AddAccessor(AddView(data, ELEMENT_ARRAY_BUFFER), UNSIGNED_INT, idx.Count, "SCALAR");
    }

    public int AddMat4(IReadOnlyList<Matrix4x4> m)
    {
        var data = new byte[m.Count * 64];
        var span = System.Runtime.InteropServices.MemoryMarshal.Cast<byte, float>(data.AsSpan());
        for (int i = 0; i < m.Count; i++)
        {
            // System.Numerics is row-vector; glTF is column-vector, column-major.
            // Column-major of the transpose == row-major of the original.
            var x = m[i];
            float[] f = { x.M11, x.M12, x.M13, x.M14, x.M21, x.M22, x.M23, x.M24, x.M31, x.M32, x.M33, x.M34, x.M41, x.M42, x.M43, x.M44 };
            f.CopyTo(span.Slice(i * 16, 16));
        }
        return AddAccessor(AddView(data, null), FLOAT, m.Count, "MAT4");
    }

    public int AddPngTexture(byte[] png, string name)
    {
        if (samplers.Count == 0)
            samplers.Add(new JsonObject { ["magFilter"] = 9729, ["minFilter"] = 9987, ["wrapS"] = 10497, ["wrapT"] = 10497 });
        var view = AddView(png, null);
        images.Add(new JsonObject { ["bufferView"] = view, ["mimeType"] = "image/png", ["name"] = name });
        textures.Add(new JsonObject { ["sampler"] = 0, ["source"] = images.Count - 1 });
        return textures.Count - 1;
    }

    public int AddMaterial(string name, int? baseColorTexture)
    {
        var pbr = new JsonObject { ["metallicFactor"] = 0.0, ["roughnessFactor"] = 0.8 };
        if (baseColorTexture.HasValue) pbr["baseColorTexture"] = new JsonObject { ["index"] = baseColorTexture.Value };
        materials.Add(new JsonObject { ["name"] = name, ["pbrMetallicRoughness"] = pbr, ["doubleSided"] = false });
        return materials.Count - 1;
    }

    public sealed record Primitive(int Position, int Normal, int? TexCoord, int? Joints, int? Weights, int Indices, int? Material);

    public int AddMesh(string name, IEnumerable<Primitive> prims)
    {
        var arr = new JsonArray();
        foreach (var p in prims)
        {
            var attrs = new JsonObject { ["POSITION"] = p.Position, ["NORMAL"] = p.Normal };
            if (p.TexCoord.HasValue) attrs["TEXCOORD_0"] = p.TexCoord.Value;
            if (p.Joints.HasValue) attrs["JOINTS_0"] = p.Joints.Value;
            if (p.Weights.HasValue) attrs["WEIGHTS_0"] = p.Weights.Value;
            var o = new JsonObject { ["attributes"] = attrs, ["indices"] = p.Indices, ["mode"] = 4 };
            if (p.Material.HasValue) o["material"] = p.Material.Value;
            arr.Add(o);
        }
        meshes.Add(new JsonObject { ["name"] = name, ["primitives"] = arr });
        return meshes.Count - 1;
    }

    public int AddNode(JsonObject node, bool root)
    {
        nodes.Add(node);
        if (root) sceneNodes.Add(nodes.Count - 1);
        return nodes.Count - 1;
    }

    public JsonObject Node(int index) => (JsonObject)nodes[index];

    public int AddSkin(IReadOnlyList<int> joints, int inverseBindMatrices, int? skeletonRoot)
    {
        var s = new JsonObject
        {
            ["joints"] = new JsonArray(joints.Select(j => (JsonNode)j).ToArray()),
            ["inverseBindMatrices"] = inverseBindMatrices,
        };
        if (skeletonRoot.HasValue) s["skeleton"] = skeletonRoot.Value;
        skins.Add(s);
        return skins.Count - 1;
    }

    public void Save(string path, string generator)
    {
        while (bin.Length % 4 != 0) bin.WriteByte(0);
        var root = new JsonObject
        {
            ["asset"] = new JsonObject { ["version"] = "2.0", ["generator"] = generator },
            ["scene"] = 0,
            ["scenes"] = new JsonArray(new JsonObject { ["nodes"] = sceneNodes }),
            ["nodes"] = nodes,
            ["meshes"] = meshes,
            ["accessors"] = accessors,
            ["bufferViews"] = bufferViews,
            ["buffers"] = new JsonArray(new JsonObject { ["byteLength"] = bin.Length }),
        };
        if (materials.Count > 0) root["materials"] = materials;
        if (textures.Count > 0) { root["textures"] = textures; root["images"] = images; root["samplers"] = samplers; }
        if (skins.Count > 0) root["skins"] = skins;

        var json = Encoding.UTF8.GetBytes(root.ToJsonString(new JsonSerializerOptions { WriteIndented = false }));
        var jsonPad = (4 - json.Length % 4) % 4;
        var binBytes = bin.ToArray();

        using var fs = File.Create(path);
        using var w = new BinaryWriter(fs);
        w.Write(0x46546C67u); // "glTF"
        w.Write(2u);
        w.Write((uint)(12 + 8 + json.Length + jsonPad + 8 + binBytes.Length));
        w.Write((uint)(json.Length + jsonPad));
        w.Write(0x4E4F534Au); // "JSON"
        w.Write(json);
        for (int i = 0; i < jsonPad; i++) w.Write((byte)0x20);
        w.Write((uint)binBytes.Length);
        w.Write(0x004E4942u); // "BIN\0"
        w.Write(binBytes);
    }
}
