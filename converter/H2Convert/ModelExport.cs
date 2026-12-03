using System.IO;
using System.Drawing;
using System.Drawing.Imaging;
using System.Numerics;
using System.Text.Json;
using System.Text.Json.Nodes;
using Reclaimer.Blam.Common;
using Reclaimer.Geometry;

namespace H2Convert;

/// <summary>
/// Exports one Halo 2 render model (mode tag) to glTF (.glb) plus PNG textures, a JSON sidecar
/// (bones, markers, materials) and a preview render.
///
/// Units and axes: Halo world units (1 wu = 3.048 m), X forward, Y left, Z up.
/// glTF: metres, Y up, models face +Z. Mapping: (x, y, z)_gl = (y, z, x)_halo * 3.048.
/// It is a pure rotation (cyclic permutation), so handedness and winding are kept.
/// </summary>
internal static class ModelExport
{
    public const float MetresPerWorldUnit = 3.048f;

    // Row-vector matrix C with v_gl = v_halo * C.
    static readonly Matrix4x4 C = new(
        0, 0, 1, 0,   // halo X -> gl Z
        1, 0, 0, 0,   // halo Y -> gl X
        0, 1, 0, 0,   // halo Z -> gl Y
        0, 0, 0, 1);
    static readonly Matrix4x4 CInv = Matrix4x4.Transpose(C);

    public static Vector3 ToGl(Vector3 halo) => new(halo.Y * MetresPerWorldUnit, halo.Z * MetresPerWorldUnit, halo.X * MetresPerWorldUnit);
    public static Vector3 DirToGl(Vector3 halo) => new(halo.Y, halo.Z, halo.X);

    /// Converts a Halo-space row-vector transform to glTF space (rotated, translation in metres).
    static Matrix4x4 TransformToGl(Matrix4x4 m)
    {
        var r = CInv * m * C;
        r.M41 *= MetresPerWorldUnit; r.M42 *= MetresPerWorldUnit; r.M43 *= MetresPerWorldUnit;
        return r;
    }

    public static IIndexItem FindTag(ICacheFile cache, string cls, string name)
    {
        var n = name.Replace('/', '\\');
        var matches = cache.TagIndex.Where(t => t.ClassCode == cls &&
            (t.TagName.Equals(n, StringComparison.OrdinalIgnoreCase) || t.TagName.EndsWith("\\" + n, StringComparison.OrdinalIgnoreCase))).ToList();
        if (matches.Count == 0) throw new InvalidOperationException($"no {cls} tag named {name}");
        // An exact name wins over longer paths ending with it (Halo 2's classic music next to its
        // sound_remastered\... copy).
        var exact = matches.Where(t => t.TagName.Equals(n, StringComparison.OrdinalIgnoreCase)).ToList();
        if (exact.Count == 1) return exact[0];
        if (matches.Count > 1) throw new InvalidOperationException($"{matches.Count} {cls} tags match {name}: {string.Join(", ", matches.Select(m => m.TagName))}");
        return matches[0];
    }

    public static void Export(ICacheFile cache, string tagName, string outDir, bool allPermutations)
    {
        var item = FindTag(cache, "mode", tagName);
        if (!ContentFactory.TryGetGeometryContent(item, out var provider))
            throw new InvalidOperationException($"no geometry provider for {item.TagName}");
        var scene = provider.GetContent();
        var model = scene.EnumerateModels().First();

        var shortName = Path.GetFileName(item.TagName.Replace('\\', '/'));
        Directory.CreateDirectory(outDir);
        var texDir = Path.Combine(outDir, "textures");
        Directory.CreateDirectory(texDir);

        Console.WriteLine($"model:  {item.TagName}  ({model.Regions.Count} regions, {model.Meshes.Count} meshes, {model.Bones.Count} bones, {model.Markers.Count} markers)");
        Console.WriteLine($"scene unit scale: {scene.CoordinateSystem.UnitScale} mm/unit");

        var glb = new Glb();

        // ---- Bones -> nodes (glTF space) ----
        var boneNodes = new List<int>();
        var boneLocal = new List<Matrix4x4>();
        var boneWorld = new List<Matrix4x4>();
        for (int i = 0; i < model.Bones.Count; i++)
        {
            var b = model.Bones[i];
            var local = TransformToGl(b.LocalTransform);
            boneLocal.Add(local);
            Matrix4x4.Decompose(local, out var s, out var q, out var t);
            var node = new JsonObject
            {
                ["name"] = b.Name,
                ["translation"] = new JsonArray(t.X, t.Y, t.Z),
                ["rotation"] = new JsonArray(q.X, q.Y, q.Z, q.W),
            };
            if (Vector3.Distance(s, Vector3.One) > 1e-4f) node["scale"] = new JsonArray(s.X, s.Y, s.Z);
            boneNodes.Add(glb.AddNode(node, b.ParentIndex < 0));
        }
        for (int i = 0; i < model.Bones.Count; i++)
        {
            var p = model.Bones[i].ParentIndex;
            boneWorld.Add(p < 0 ? boneLocal[i] : boneLocal[i] * boneWorld[p]);
            if (p >= 0)
            {
                var parent = glb.Node(boneNodes[p]);
                if (parent["children"] is not JsonArray kids) { kids = new JsonArray(); parent["children"] = kids; }
                kids.Add(boneNodes[i]);
            }
        }
        // Children must be added after parents exist; parents were created in index order above.

        // ---- Materials and textures ----
        var matIndex = new Dictionary<int, int>();
        var matInfo = new JsonArray();
        var texSaved = new Dictionary<int, string>();
        var texCache = new Dictionary<int, Bitmap>();
        foreach (var mat in scene.EnumerateMaterials())
        {
            int? baseTex = null;
            var maps = new JsonArray();
            foreach (var tm in mat.TextureMappings)
            {
                if (tm.Texture == null) continue;
                var file = SaveTexture(tm.Texture, texDir, texSaved);
                maps.Add(new JsonObject { ["usage"] = tm.Usage, ["texture"] = file, ["tiling"] = new JsonArray(tm.Tiling.X, tm.Tiling.Y), ["blend_channel"] = tm.BlendChannel.ToString() });
                if (file != null && baseTex == null && tm.Usage == "diffuse")
                {
                    baseTex = glb.AddPngTexture(File.ReadAllBytes(Path.Combine(texDir, file)), file);
                    try { texCache[mat.Id] = new Bitmap(Path.Combine(texDir, file)); } catch { }
                }
            }
            matIndex[mat.Id] = glb.AddMaterial(mat.Name ?? $"mat{mat.Id}", baseTex);
            matInfo.Add(new JsonObject { ["name"] = mat.Name, ["alpha_mode"] = mat.AlphaMode, ["maps"] = maps });
        }

        // ---- Meshes ----
        var regionsInfo = new JsonArray();
        var preview = new List<(Vector3 a, Vector3 b, Vector3 c, Vector2 ta, Vector2 tb, Vector2 tc, int matId)>();
        int totalTris = 0, totalVerts = 0;
        Vector3 mn = new(float.MaxValue), mx = new(float.MinValue);
        bool skinned = model.Bones.Count > 0;

        foreach (var region in model.Regions)
        {
            var permNames = new JsonArray();
            var perms = allPermutations ? region.Permutations : region.Permutations.Take(1);
            foreach (var perm in perms)
            {
                permNames.Add(perm.Name);
                var permXform = perm.GetFinalTransform();
                foreach (var mi in perm.MeshIndices)
                {
                    var mesh = model.Meshes.ElementAtOrDefault(mi);
                    if (mesh == null || mesh.VertexCount == 0) continue;

                    var posX = mesh.PositionBounds.CreateExpansionMatrix();
                    var texX = mesh.TextureBounds.CreateExpansionMatrix();
                    var pos = mesh.GetPositions().Select(v => ToGl(Vector3.Transform(Vector3.Transform(v, posX), permXform))).ToList();
                    var nrm = (mesh.GetNormals()?.Select(n => Vector3.Normalize(DirToGl(Vector3.TransformNormal(n, permXform)))).ToList())
                              ?? Enumerable.Repeat(Vector3.UnitY, pos.Count).ToList();
                    var uv = mesh.GetTexCoords()?.Select(t => Vector2.Transform(t, texX)).ToList();

                    List<(ushort, ushort, ushort, ushort)> joints = null;
                    List<Vector4> weights = null;
                    if (skinned)
                    {
                        joints = new(pos.Count); weights = new(pos.Count);
                        var bi = mesh.GetBlendIndices()?.ToList();
                        var bw = mesh.GetBlendWeights()?.ToList();
                        for (int v = 0; v < pos.Count; v++)
                        {
                            if (mesh.BoneIndex.HasValue && mesh.BoneIndex.Value < byte.MaxValue || bi == null)
                            {
                                var b = (ushort)(mesh.BoneIndex is byte bx && bx < byte.MaxValue ? bx : 0);
                                joints.Add((b, 0, 0, 0)); weights.Add(new Vector4(1, 0, 0, 0));
                                continue;
                            }
                            var idx = bi[v];
                            Vector4 w;
                            if (bw != null) w = bw[v];
                            else w = new Vector4(1, 0, 0, 0);
                            if (mesh.Flags.HasFlag(MeshFlags.UseImpliedBlendWeights) || mesh.VertexBuffer.HasImpliedBlendWeights)
                                w = new Vector4(w.X, w.Y, w.Z, Math.Max(0, 1 - w.X - w.Y - w.Z));
                            var sum = w.X + w.Y + w.Z + w.W;
                            w = sum > 1e-6f ? w / sum : new Vector4(1, 0, 0, 0);
                            ushort J(float f) => (ushort)Math.Clamp((int)MathF.Round(f), 0, model.Bones.Count - 1);
                            joints.Add((J(idx.X), J(w.Y > 0 ? idx.Y : 0), J(w.Z > 0 ? idx.Z : 0), J(w.W > 0 ? idx.W : 0)));
                            weights.Add(w);
                        }
                    }

                    var aPos = glb.AddVec3(pos, true);
                    var aNrm = glb.AddVec3(nrm, false);
                    int? aUv = uv != null ? glb.AddVec2(uv) : null;
                    int? aJ = joints != null ? glb.AddJoints(joints) : null;
                    int? aW = weights != null ? glb.AddVec4(weights) : null;

                    var prims = new List<Glb.Primitive>();
                    foreach (var seg in mesh.Segments)
                    {
                        var tri = mesh.GetTriangleIndicies(seg).ToList();
                        // Drop degenerate triangles left over from strips.
                        var clean = new List<int>(tri.Count);
                        for (int t = 0; t + 2 < tri.Count; t += 3)
                        {
                            int a = tri[t], b = tri[t + 1], c = tri[t + 2];
                            if (a == b || b == c || a == c) continue;
                            clean.Add(a); clean.Add(b); clean.Add(c);
                            var matId = seg.Material?.Id ?? -1;
                            preview.Add((pos[a], pos[b], pos[c],
                                uv != null ? uv[a] : default, uv != null ? uv[b] : default, uv != null ? uv[c] : default, matId));
                        }
                        if (clean.Count == 0) continue;
                        totalTris += clean.Count / 3;
                        int? mat = seg.Material != null && matIndex.TryGetValue(seg.Material.Id, out var m) ? m : null;
                        prims.Add(new Glb.Primitive(aPos, aNrm, aUv, aJ, aW, glb.AddIndices(clean), mat));
                    }
                    if (prims.Count == 0) continue;
                    totalVerts += pos.Count;
                    foreach (var p in pos) { mn = Vector3.Min(mn, p); mx = Vector3.Max(mx, p); }

                    var meshIdx = glb.AddMesh($"{region.Name}:{perm.Name}:{mi}", prims);
                    var node = new JsonObject { ["name"] = $"{region.Name}:{perm.Name}", ["mesh"] = meshIdx };
                    if (skinned) node["skin"] = 0;
                    glb.AddNode(node, true);
                }
            }
            regionsInfo.Add(new JsonObject { ["name"] = region.Name, ["permutations"] = permNames, ["all_permutations"] = new JsonArray(region.Permutations.Select(p => (JsonNode)p.Name).ToArray()) });
        }

        if (skinned)
        {
            var ibm = boneWorld.Select(w => Matrix4x4.Invert(w, out var inv) ? inv : Matrix4x4.Identity).ToList();
            var rootBone = model.Bones.FindIndex(b => b.ParentIndex < 0);
            glb.AddSkin(boneNodes, glb.AddMat4(ibm), rootBone >= 0 ? boneNodes[rootBone] : null);
        }

        var glbPath = Path.Combine(outDir, shortName + ".glb");
        glb.Save(glbPath, "H2Convert (Reclaimer) for halomod_rs");

        // ---- Sidecar JSON ----
        var bones = new JsonArray();
        for (int i = 0; i < model.Bones.Count; i++)
        {
            Matrix4x4.Decompose(boneWorld[i], out _, out var q, out var t);
            bones.Add(new JsonObject
            {
                ["index"] = i, ["name"] = model.Bones[i].Name, ["parent"] = model.Bones[i].ParentIndex,
                ["world_position"] = new JsonArray(t.X, t.Y, t.Z), ["world_rotation"] = new JsonArray(q.X, q.Y, q.Z, q.W),
            });
        }
        var markers = new JsonArray();
        foreach (var mk in model.Markers)
            foreach (var inst in mk.Instances)
            {
                // Marker positions are relative to their bone (world units, Halo axes).
                var local = Matrix4x4.CreateFromQuaternion(inst.Rotation) * Matrix4x4.CreateTranslation(inst.Position);
                var gl = TransformToGl(local);
                var world = inst.BoneIndex >= 0 && inst.BoneIndex < boneWorld.Count ? gl * boneWorld[inst.BoneIndex] : gl;
                Matrix4x4.Decompose(world, out _, out var q, out var t);
                markers.Add(new JsonObject
                {
                    ["name"] = mk.Name, ["bone"] = inst.BoneIndex,
                    ["bone_name"] = inst.BoneIndex >= 0 && inst.BoneIndex < model.Bones.Count ? model.Bones[inst.BoneIndex].Name : null,
                    ["world_position"] = new JsonArray(t.X, t.Y, t.Z), ["world_rotation"] = new JsonArray(q.X, q.Y, q.Z, q.W),
                    ["region"] = inst.RegionIndex, ["permutation"] = inst.PermutationIndex,
                });
            }
        var info = new JsonObject
        {
            ["tag"] = item.TagName,
            ["source_map"] = Path.GetFileName(cache.FileName),
            ["units"] = "metres, Y up, model faces +Z; (x,y,z)_gl = (y,z,x)_halo * 3.048",
            ["vertices"] = totalVerts, ["triangles"] = totalTris,
            ["bounds_min"] = new JsonArray(mn.X, mn.Y, mn.Z), ["bounds_max"] = new JsonArray(mx.X, mx.Y, mx.Z),
            ["regions"] = regionsInfo, ["bones"] = bones, ["markers"] = markers, ["materials"] = matInfo,
        };
        File.WriteAllText(Path.Combine(outDir, shortName + ".json"), info.ToJsonString(new JsonSerializerOptions { WriteIndented = true }));

        Console.WriteLine($"wrote:  {glbPath}");
        Console.WriteLine($"        {totalVerts} vertices, {totalTris} triangles, {texSaved.Count} textures");
        Console.WriteLine($"bounds: min ({mn.X:F3}, {mn.Y:F3}, {mn.Z:F3})  max ({mx.X:F3}, {mx.Y:F3}, {mx.Z:F3})  size ({mx.X - mn.X:F3} x {mx.Y - mn.Y:F3} x {mx.Z - mn.Z:F3}) m");

        Preview.Render(preview, texCache, Path.Combine(outDir, shortName + "_preview.png"));
        foreach (var b in texCache.Values) b.Dispose();
    }

    static string SaveTexture(Texture tex, string dir, Dictionary<int, string> saved)
    {
        if (saved.TryGetValue(tex.Id, out var existing)) return existing;
        var name = Path.GetFileName((tex.Name ?? $"tex{tex.Id}").Replace('\\', '/'));
        var file = name + ".png";
        try
        {
            var dds = tex.GetDds();
            dds.WriteToDisk(Path.Combine(dir, file), System.Drawing.Imaging.ImageFormat.Png);
        }
        catch (Exception e)
        {
            Console.WriteLine($"  texture {tex.Name}: {e.GetType().Name}: {e.Message}");
            file = null;
        }
        saved[tex.Id] = file;
        return file;
    }
}
