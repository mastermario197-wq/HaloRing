using System.Buffers.Binary;
using System.IO;
using System.Numerics;

namespace H2Convert;

/// <summary>
/// Decodes Halo 2 animation data (jmad "Animations" block, Resource data ref) into per-node channels.
///
/// Layout, from the halo2-decompiled codec decoders (CC0; src/unknown_279d80.cpp function_2798a0,
/// src/animation_channel_decoders.cpp, src/animation_keyframe_decoders.cpp):
///   blob = [static data][animated data][static node flags][animated node flags][movement data]...
///   sizes (animation +0x30): static flags (s8), animated flags (s8), movement (s16), unknown (s16),
///   static data (s16), unknown (s32), animated data (s32).
///   Each flags block holds three bit arrays (rotation, translation, scale) of ((nodes + 31) >> 3) &amp; ~3 bytes,
///   LSB first. The n-th set bit of a component is that codec block's channel n.
///   Codec block header: codec (u8), rotation/translation/scale channel counts (u8 x3), 8 bytes unused, then
///   per codec:
///     1 static, 2 uncompressed animated, 3 8-byte quantized rotation, 8 blend screen:
///        +0xC translation offset, +0x10 scale offset, +0x14/18/1C rotation/translation/scale stride, rotations at +0x20
///     4/6 byte keyframe, 5/7 word keyframe (reverse = same decoder):
///        +0xC translation runs, +0x10 scale runs, +0x14/18/1C rotation/translation/scale frame lists,
///        +0x20/24/28 rotation/translation/scale keys, rotation runs at +0x30.
///        run (u32) = first key index &lt;&lt; 12 | key count.
///   Quantized rotation = 4 x s16 (i, j, k, w), normalised. Translations are float3 in world units, scales float.
///   Base animations write decoded channels over the default pose; overlays combine
///   (rotation = base * overlay, translation += overlay, scale *= overlay).
/// </summary>
internal sealed class AnimCodec
{
    public readonly struct Sizes
    {
        public readonly int StaticFlags, AnimatedFlags, Movement, Unknown04, StaticData, Unknown08, AnimatedData;
        public Sizes(int sf, int af, int mv, int u4, int sd, int u8, int ad)
        { StaticFlags = sf; AnimatedFlags = af; Movement = mv; Unknown04 = u4; StaticData = sd; Unknown08 = u8; AnimatedData = ad; }
        public int Total => StaticFlags + AnimatedFlags + Movement + Unknown04 + StaticData + Unknown08 + AnimatedData;
    }

    /// One codec block plus the nodes its channels belong to.
    sealed class Block
    {
        public byte Codec;
        public int Base;
        /// The static block (first one); the game reads it only for base animations.
        public bool Static;
        public int[] Counts = new int[3];
        public int[][] Nodes = new int[3][];
        // frame-table codecs
        public int TOff, SOff, RStride, TStride, SStride;
        // keyframe codecs
        public int TRuns, SRuns, RFrames, TFrames, SFrames, RKeys, TKeys, SKeys;
        // Reach's curve codec (9), decoded up front: per channel, per frame
        public Quaternion[][] CurveR;
        // Halo 4's shared static channels (codec 11), resolved from the graph's pools
        public Quaternion[] StaticR;
        public Vector3[] StaticT;
        public float[] StaticS;
        public Vector3[][] CurveT;
        public float[][] CurveS;
    }

    readonly byte[] b;
    readonly int frameCount;
    readonly List<Block> blocks = new();

    public int FrameCount => frameCount;
    public IEnumerable<string> CodecNames => blocks.Select(k => CodecName(k.Codec));

    public static string CodecName(int c) => c switch
    {
        0 => "none", 1 => "static", 2 => "uncompressed", 3 => "8byte_quantized", 4 => "byte_keyframe",
        5 => "word_keyframe", 6 => "reverse_byte_keyframe", 7 => "reverse_word_keyframe", 8 => "blend_screen", 9 => "curve", 10 => "curve_h4", 11 => "shared_static", _ => $"codec{c}"
    };

    /// Halo 4's graph-wide pools of static values (jmad "Rotations", "Translations", "Scale"): an
    /// animation's static channels (codec 11, "shared static") are indices into them.
    public sealed class SharedPool
    {
        public Quaternion[] R = Array.Empty<Quaternion>();
        public Vector3[] T = Array.Empty<Vector3>();
        public float[] S = Array.Empty<float>();

        public static SharedPool From(System.Text.Json.Nodes.JsonObject jmad)
        {
            static float N(System.Text.Json.Nodes.JsonNode n) => n != null && float.TryParse(n.ToString(), System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out var f) ? f : 0;
            var pool = new SharedPool();
            if (jmad["Rotations"] is System.Text.Json.Nodes.JsonArray r)
                pool.R = r.OfType<System.Text.Json.Nodes.JsonObject>().Select(e =>
                {
                    var q = e["Rotation"] as System.Text.Json.Nodes.JsonArray;
                    var v = q == null || q.Count < 4 ? Quaternion.Identity : new Quaternion(N(q[0]), N(q[1]), N(q[2]), N(q[3]));
                    return v.Length() > 0 ? Quaternion.Normalize(v) : Quaternion.Identity;
                }).ToArray();
            if (jmad["Translations"] is System.Text.Json.Nodes.JsonArray t)
                pool.T = t.OfType<System.Text.Json.Nodes.JsonObject>().Select(e =>
                {
                    var v = e["Translation"] as System.Text.Json.Nodes.JsonArray;
                    return v == null || v.Count < 3 ? Vector3.Zero : new Vector3(N(v[0]), N(v[1]), N(v[2]));
                }).ToArray();
            if (jmad["Scale"] is System.Text.Json.Nodes.JsonArray sc)
                pool.S = sc.OfType<System.Text.Json.Nodes.JsonObject>().Select(e => e["Scale"] == null ? 1f : N(e["Scale"])).ToArray();
            return pool.R.Length + pool.T.Length + pool.S.Length > 0 ? pool : null;
        }
    }

    public AnimCodec(byte[] blob, int nodeCount, int frameCount, Sizes sizes, int[] extra = null, SharedPool pool = null)
    {
        b = blob;
        this.frameCount = frameCount;
        if (sizes.Total != blob.Length)
            throw new InvalidDataException($"animation data is {blob.Length} bytes, sizes add to {sizes.Total}");
        int flagBytes = ((nodeCount + 31) >> 3) & ~3;
        int flagsBase = sizes.StaticData + sizes.AnimatedData;
        if (sizes.StaticData > 0)
        {
            var st = ReadBlock(0, sizes.StaticData, flagsBase, flagBytes, nodeCount);
            st.Static = true;
            blocks.Add(st);
        }
        else if (sizes.StaticFlags > 0 && extra != null && extra.Length == 13 && extra[12] > 0)
        {
            // Halo 4: the static channels are the last extra part (codec 11): indices into the
            // graph's shared pools. Without them the fingers, hands and toes kept their bind pose
            // (2026-11-11: the guns' hands missing from their grips, finger armour floating).
            int at = flagsBase + sizes.StaticFlags + sizes.AnimatedFlags + sizes.Movement + extra.Take(12).Sum();
            if (at >= 0 && at + 0x20 <= blob.Length && blob[at] == 11)
            {
                if (pool == null) throw new InvalidDataException("shared static channels (codec 11) but no shared pools");
                var st = ReadShared(at, extra[12], flagsBase, flagBytes, nodeCount, pool);
                st.Static = true;
                blocks.Insert(0, st);
            }
        }
        if (sizes.AnimatedData > 0) blocks.Add(ReadBlock(sizes.StaticData, sizes.AnimatedData, flagsBase + sizes.StaticFlags, flagBytes, nodeCount));
    }

    /// Codec 11: header (codec, rotation / translation / scale counts, u32, f32, translation index
    /// table offset, scale index table offset (= the size when there are none), zeros to +0x20), then
    /// u16 pool indices: rotations from +0x20, translations, scales.
    Block ReadShared(int start, int size, int flagsAt, int flagBytes, int nodeCount, SharedPool pool)
    {
        var k = new Block { Codec = 11, Base = start };
        for (int c = 0; c < 3; c++) k.Counts[c] = b[start + 1 + c];
        for (int c = 0; c < 3; c++)
        {
            var list = new List<int>();
            int at = flagsAt + c * flagBytes;
            for (int n = 0; n < nodeCount; n++)
                if (((b[at + (n >> 3)] >> (n & 7)) & 1) != 0) list.Add(n);
            k.Nodes[c] = list.ToArray();
            if (list.Count != k.Counts[c])
                throw new InvalidDataException($"codec 11: component {c} has {list.Count} flagged nodes but {k.Counts[c]} channels");
        }
        int tIdx = I32(start + 0xC), sIdx = I32(start + 0x10);
        if (0x20 + k.Counts[0] * 2 > size || tIdx + k.Counts[1] * 2 > size || sIdx + k.Counts[2] * 2 > size)
            throw new InvalidDataException("codec 11 index tables past the block");
        T Pick<T>(T[] arr, int i, T fallback) => i >= 0 && i < arr.Length ? arr[i] : fallback;
        k.StaticR = Enumerable.Range(0, k.Counts[0]).Select(i => Pick(pool.R, U16(start + 0x20 + i * 2), Quaternion.Identity)).ToArray();
        k.StaticT = Enumerable.Range(0, k.Counts[1]).Select(i => Pick(pool.T, U16(start + tIdx + i * 2), Vector3.Zero)).ToArray();
        k.StaticS = Enumerable.Range(0, k.Counts[2]).Select(i => Pick(pool.S, U16(start + sIdx + i * 2), 1f)).ToArray();
        return k;
    }

    int I32(int off) => BinaryPrimitives.ReadInt32LittleEndian(b.AsSpan(off));
    uint U32(int off) => BinaryPrimitives.ReadUInt32LittleEndian(b.AsSpan(off));
    float F32(int off) => BinaryPrimitives.ReadSingleLittleEndian(b.AsSpan(off));
    short S16(int off) => BinaryPrimitives.ReadInt16LittleEndian(b.AsSpan(off));
    ushort U16(int off) => BinaryPrimitives.ReadUInt16LittleEndian(b.AsSpan(off));

    Block ReadBlock(int start, int size, int flagsAt, int flagBytes, int nodeCount)
    {
        var k = new Block { Codec = b[start], Base = start };
        for (int c = 0; c < 3; c++) k.Counts[c] = b[start + 1 + c];
        for (int c = 0; c < 3; c++)
        {
            var list = new List<int>();
            int at = flagsAt + c * flagBytes;
            for (int n = 0; n < nodeCount; n++)
                if (((b[at + (n >> 3)] >> (n & 7)) & 1) != 0) list.Add(n);
            k.Nodes[c] = list.ToArray();
            if (list.Count != k.Counts[c])
                throw new InvalidDataException($"codec {k.Codec}: component {c} has {list.Count} flagged nodes but {k.Counts[c]} channels");
        }
        int hi;
        switch (k.Codec)
        {
            case 1: case 2: case 3: case 8:
                k.TOff = I32(start + 0xC); k.SOff = I32(start + 0x10);
                k.RStride = I32(start + 0x14); k.TStride = I32(start + 0x18); k.SStride = I32(start + 0x1C);
                if (k.Codec == 1)
                    hi = Math.Max(0x20 + k.Counts[0] * 8, Math.Max(k.TOff + k.Counts[1] * 12, k.SOff + k.Counts[2] * 4));
                else
                    hi = Math.Max(0x20 + k.RStride * k.Counts[0], Math.Max(k.TOff + k.TStride * k.Counts[1], k.SOff + k.SStride * k.Counts[2]));
                break;
            case 4: case 5: case 6: case 7:
                k.TRuns = I32(start + 0xC); k.SRuns = I32(start + 0x10);
                k.RFrames = I32(start + 0x14); k.TFrames = I32(start + 0x18); k.SFrames = I32(start + 0x1C);
                k.RKeys = I32(start + 0x20); k.TKeys = I32(start + 0x24); k.SKeys = I32(start + 0x28);
                int[] keyEnd = new int[3];
                int[] runs = { 0x30, k.TRuns, k.SRuns };
                for (int c = 0; c < 3; c++)
                    for (int i = 0; i < k.Counts[c]; i++)
                    {
                        uint run = U32(start + runs[c] + i * 4);
                        keyEnd[c] = Math.Max(keyEnd[c], (int)(run >> 12) + (int)(run & 0xFFF));
                    }
                hi = Math.Max(k.RKeys + keyEnd[0] * 8, Math.Max(k.TKeys + keyEnd[1] * 12, k.SKeys + keyEnd[2] * 4));
                break;
            case 9:
            case 10:
                // Halo 4's codec 10 is laid out as Reach's curve codec (same header, channel tables,
                // key lists and Hermite segments), with "RANG" at +0x1C and 255 as the scale table
                // offset when there are no scale channels.
                hi = ReadCurve(k);
                break;
            default:
                throw new InvalidDataException($"unsupported animation codec {k.Codec}");
        }
        if (hi > size) throw new InvalidDataException($"codec {CodecName(k.Codec)} reads {hi} bytes of a {size}-byte block");
        return k;
    }

    // ------------------------------------------------------------------ Reach's curve codec

    /// Halo Reach's "curve" codec (9): per channel a list of keyframes and, between each pair, a cubic
    /// Hermite segment (packed end points plus 4-bit tangents). Ported from TagTool's CurveCodec
    /// (GPL-3, Animations/Codecs/CurveCodec.cs; credit Bonobo), minus its x100 export scale (the mod
    /// works in world units). Header: codec, counts, error f32, rate f32, translation / scale table
    /// offsets, payload offset, total size, then the rotation channels' offsets. Returns the size read.
    int ReadCurve(Block k)
    {
        int at = k.Base;
        int tOff = I32(at + 12), sOff = I32(at + 16), payload = I32(at + 20), total = I32(at + 24);
        int p0 = at + payload;
        int n = frameCount;
        float Sn(int o) => S16(o) / 32767f;
        List<int> KeyList(ref int o, int keyCount)
        {
            var list = new List<int>(keyCount + 1) { 0 };
            int sum = 0;
            for (int i = 0; i < keyCount; i++) { sum += b[o++]; list.Add(sum); }
            return list;
        }
        static float Tangent(int c, float a, float bb) => Math.Abs(c / 7f) * (c / 7f * 0.3f) + (bb - a);
        static float Hermite(float t, float tan1, float tan2, float a, float bb)
        {
            float t2 = t * t, t3 = t2 * t;
            return (2 * t3 - 3 * t2 + 1) * a + (t3 - 2 * t2 + t) * tan1 + (3 * t2 - 2 * t3) * bb + (t3 - t2) * tan2;
        }
        static Quaternion Unpack(float i, float j, float w)
        {
            float kk = MathF.Sqrt(MathF.Max(1 - i * i - j * j, 0));
            if (w < 0) kk = -kk;
            w = MathF.Abs(w) + MathF.Abs(w) - 1;
            float r = MathF.Sqrt(MathF.Max(1 - w * w, 0));
            return new Quaternion(i * r, j * r, kk * r, w);
        }
        // Halo 4 (codec 10) packs a rotation as "smallest three": the three smaller components, each
        // scaled to +-1/sqrt(2), in the order that follows the left-out (largest) one (x y z w, cyclic).
        // Their lowest bits are flags: the second's and third's give the left-out component's index
        // (2 bits), the first's its sign (0 = positive). Worked out from Chief's graph (2026-11-11):
        // with it every knee bends about one axis, one way (standing 23-32 degrees, running 37-129,
        // airborne 140), and keys move smoothly; Reach's packing left the knees straight.
        bool h4 = k.Codec == 10;
        Quaternion Rot(int o)
        {
            if (!h4) return Unpack(Sn(o), Sn(o + 2), Sn(o + 4));
            short r0 = S16(o), r1 = S16(o + 2), r2 = S16(o + 4);
            int drop = ((r1 & 1) << 1) | (r2 & 1);
            Span<float> q = stackalloc float[4];
            const float Scale = 1f / (32767f * 1.41421356f);
            q[(drop + 1) & 3] = r0 * Scale;
            q[(drop + 2) & 3] = r1 * Scale;
            q[(drop + 3) & 3] = r2 * Scale;
            float rest = 1 - q[(drop + 1) & 3] * q[(drop + 1) & 3] - q[(drop + 2) & 3] * q[(drop + 2) & 3] - q[(drop + 3) & 3] * q[(drop + 3) & 3];
            q[drop] = MathF.Sqrt(MathF.Max(rest, 0)) * ((r0 & 1) == 0 ? 1 : -1);
            return new Quaternion(q[0], q[1], q[2], q[3]);
        }

        k.CurveR = new Quaternion[k.Counts[0]][];
        for (int ch = 0; ch < k.Counts[0]; ch++)
        {
            int o = p0 + I32(at + 32 + ch * 4);
            int keyCount = U16(o + 2);
            byte flags = b[o + 4];
            o += 8;
            var keys = (flags & 1) == 0 ? KeyList(ref o, keyCount) : null;
            var frames = new Quaternion[n];
            Quaternion a = Quaternion.Identity, c = Quaternion.Identity;
            byte t0 = 0, t1 = 0, t2 = 0, t3 = 0;
            int from = 0, to = 1, ki = 0;
            for (int f = 0; f < n; f++)
            {
                Quaternion q;
                if (keys == null)
                {
                    q = Rot(o);
                    o += 6;
                }
                else
                {
                    if (ki < keys.Count && keys[ki] == f && f < n - 1)
                    {
                        a = Rot(o);
                        t0 = b[o + 6]; t1 = b[o + 7]; t2 = b[o + 8]; t3 = b[o + 9];
                        c = Rot(o + 10);
                        // Smallest-three keys come in either sign: the segment runs the short way.
                        if (h4 && Quaternion.Dot(a, c) < 0) c = Quaternion.Negate(c);
                        from = keys[ki];
                        to = ki + 1 < keys.Count ? keys[ki + 1] : n - 1;
                        ki++;
                        o += 10; // the next segment starts at this one's end point
                    }
                    float t = to > from ? (float)(f - from) / (to - from) : 0;
                    float H(int hiNibble, float x, float y, int loNibble) => Hermite(t, Tangent(hiNibble - 7, x, y), Tangent(loNibble - 7, x, y), x, y);
                    q = new Quaternion(H(t0 >> 4, a.X, c.X, t0 & 15), H(t1 >> 4, a.Y, c.Y, t1 & 15), H(t2 >> 4, a.Z, c.Z, t2 & 15), H(t3 >> 4, a.W, c.W, t3 & 15));
                }
                frames[f] = Quaternion.Normalize(q);
                // One hemisphere frame to frame, so blending between frames never flips.
                if (h4 && f > 0 && Quaternion.Dot(frames[f], frames[f - 1]) < 0) frames[f] = Quaternion.Negate(frames[f]);
            }
            k.CurveR[ch] = frames;
        }

        k.CurveT = new Vector3[k.Counts[1]][];
        for (int ch = 0; ch < k.Counts[1]; ch++)
        {
            int o = p0 + I32(p0 + tOff + ch * 4);
            int keyCount = U16(o + 2);
            byte flags = b[o + 4];
            var offset = new Vector3(F32(o + 8), F32(o + 12), F32(o + 16));
            float range = F32(o + 20);
            o += 24;
            var keys = (flags & 1) == 0 ? KeyList(ref o, keyCount) : null;
            var frames = new Vector3[n];
            Vector3 a = default, c = default;
            byte t0 = 0, t1 = 0, t2 = 0;
            int from = 0, to = 1, ki = 0;
            for (int f = 0; f < n; f++)
            {
                Vector3 v;
                if (keys == null)
                {
                    v = new Vector3(Sn(o), Sn(o + 2), Sn(o + 4));
                    o += 6;
                }
                else
                {
                    if (ki < keys.Count && keys[ki] == f && f < n - 1)
                    {
                        a = new Vector3(Sn(o), Sn(o + 2), Sn(o + 4));
                        t0 = b[o + 6]; t1 = b[o + 7]; t2 = b[o + 8];
                        c = new Vector3(Sn(o + 9), Sn(o + 11), Sn(o + 13));
                        from = keys[ki];
                        to = ki + 1 < keys.Count ? keys[ki + 1] : n - 1;
                        ki++;
                        o += 9;
                    }
                    float t = to > from ? (float)(f - from) / (to - from) : 0;
                    float H(int hiNibble, float x, float y, int loNibble) => Hermite(t, Tangent(hiNibble - 7, x, y), Tangent(loNibble - 7, x, y), x, y);
                    v = new Vector3(H(t0 >> 4, a.X, c.X, t0 & 15), H(t1 >> 4, a.Y, c.Y, t1 & 15), H(t2 >> 4, a.Z, c.Z, t2 & 15));
                }
                frames[f] = v * range + offset;
            }
            k.CurveT[ch] = frames;
        }

        k.CurveS = new float[k.Counts[2]][];
        for (int ch = 0; ch < k.Counts[2]; ch++)
        {
            int o = p0 + I32(p0 + sOff + ch * 4);
            int keyCount = U16(o + 2);
            byte flags = b[o + 4];
            float offset = F32(o + 8), range = F32(o + 12);
            o += 16;
            var keys = (flags & 1) == 0 ? KeyList(ref o, keyCount) : null;
            var frames = new float[n];
            float a = 0, c = 0;
            byte t0 = 0;
            int from = 0, to = 1, ki = 0;
            for (int f = 0; f < n; f++)
            {
                float v;
                if (keys == null)
                {
                    v = Sn(o);
                    o += 2;
                }
                else
                {
                    if (ki < keys.Count && keys[ki] == f && f < n - 1)
                    {
                        a = Sn(o);
                        t0 = b[o + 2];
                        c = Sn(o + 3);
                        from = keys[ki];
                        to = ki + 1 < keys.Count ? keys[ki + 1] : n - 1;
                        ki++;
                        o += 3;
                    }
                    float t = to > from ? (float)(f - from) / (to - from) : 0;
                    v = Hermite(t, Tangent((t0 >> 4) - 7, a, c), Tangent((t0 & 15) - 7, a, c), a, c);
                }
                frames[f] = v * range + offset;
            }
            k.CurveS[ch] = frames;
        }
        return total;
    }

    // ------------------------------------------------------------------ decoding

    Quaternion QQ(int off)
    {
        var q = new Quaternion(S16(off), S16(off + 2), S16(off + 4), S16(off + 6));
        var len = q.Length();
        return len > 0 ? Quaternion.Multiply(q, 1f / len) : Quaternion.Identity;
    }

    Quaternion QF(int off)
    {
        var q = new Quaternion(F32(off), F32(off + 4), F32(off + 8), F32(off + 12));
        var len = q.Length();
        return len > 0 ? Quaternion.Multiply(q, 1f / len) : Quaternion.Identity;
    }

    Vector3 V3(int off) => new(F32(off), F32(off + 4), F32(off + 8));

    /// Normalised linear blend, as the game blends quantized keys (no shortest-arc flip).
    static Quaternion Nlerp(Quaternion a, Quaternion b, float t)
    {
        var q = new Quaternion(a.X + (b.X - a.X) * t, a.Y + (b.Y - a.Y) * t, a.Z + (b.Z - a.Z) * t, a.W + (b.W - a.W) * t);
        var len = q.Length();
        return len > 0 ? Quaternion.Multiply(q, 1f / len) : a;
    }

    /// Finds the last key at or before the whole frame, then the blend toward the next key at the exact frame.
    (int lo, float t, int count, int start) Keys(Block k, int runsOff, int framesOff, int ch, float frame)
    {
        uint run = U32(k.Base + runsOff + ch * 4);
        int start = (int)(run >> 12), count = (int)(run & 0xFFF);
        bool word = k.Codec is 5 or 7;
        int Frame(int i) => word ? U16(k.Base + framesOff + (start + i) * 2) : b[k.Base + framesOff + start + i];
        int whole = (int)MathF.Floor(frame);
        int lo = 0, hi = count;
        while (hi > lo + 1)
        {
            int mid = (lo + hi) >> 1;
            if (Frame(mid) <= whole) lo = mid; else hi = mid;
        }
        float t = 0;
        if (lo + 1 < count)
        {
            int f0 = Frame(lo), f1 = Frame(lo + 1);
            if (f1 > f0) t = Math.Clamp((frame - f0) / (f1 - f0), 0f, 1f);
        }
        return (lo, t, count, start);
    }

    /// The frame-table codecs sample whole frames and blend toward the next by the fraction.
    (int f0, int f1, float t) Frames(float frame)
    {
        int f0 = Math.Clamp((int)MathF.Floor(frame), 0, frameCount - 1);
        int f1 = Math.Min(f0 + 1, frameCount - 1);
        float t = Math.Clamp(frame - f0, 0f, 1f);
        return (f0, f1, t);
    }

    Quaternion Rotation(Block k, int ch, float frame)
    {
        if (k.StaticR != null) return k.StaticR[ch];
        if (k.CurveR != null)
        {
            var (f0, f1, t) = Frames(frame);
            return Nlerp(k.CurveR[ch][f0], k.CurveR[ch][f1], t);
        }
        switch (k.Codec)
        {
            case 1: return QQ(k.Base + 0x20 + ch * 8);
            case 3:
            {
                var (f0, f1, t) = Frames(frame);
                int at = k.Base + 0x20 + k.RStride * ch;
                return Nlerp(QQ(at + f0 * 8), QQ(at + f1 * 8), t);
            }
            case 2: case 8:
            {
                var (f0, f1, t) = Frames(frame);
                int at = k.Base + 0x20 + k.RStride * ch;
                return Nlerp(QF(at + f0 * 16), QF(at + f1 * 16), t);
            }
            default:
            {
                var (lo, t, count, start) = Keys(k, 0x30, k.RFrames, ch, frame);
                int at = k.Base + k.RKeys + start * 8;
                var a = QQ(at + lo * 8);
                return t > 0 ? Nlerp(a, QQ(at + (lo + 1) * 8), t) : a;
            }
        }
    }

    Vector3 Translation(Block k, int ch, float frame)
    {
        if (k.StaticT != null) return k.StaticT[ch];
        if (k.CurveT != null)
        {
            var (f0, f1, t) = Frames(frame);
            return Vector3.Lerp(k.CurveT[ch][f0], k.CurveT[ch][f1], t);
        }
        switch (k.Codec)
        {
            case 1: return V3(k.Base + k.TOff + ch * 12);
            case 2: case 3: case 8:
            {
                var (f0, f1, t) = Frames(frame);
                int at = k.Base + k.TOff + k.TStride * ch;
                return Vector3.Lerp(V3(at + f0 * 12), V3(at + f1 * 12), t);
            }
            default:
            {
                var (lo, t, count, start) = Keys(k, k.TRuns, k.TFrames, ch, frame);
                int at = k.Base + k.TKeys + start * 12;
                var a = V3(at + lo * 12);
                return t > 0 ? Vector3.Lerp(a, V3(at + (lo + 1) * 12), t) : a;
            }
        }
    }

    float Scale(Block k, int ch, float frame)
    {
        if (k.StaticS != null) return k.StaticS[ch];
        if (k.CurveS != null)
        {
            var (f0, f1, t) = Frames(frame);
            return k.CurveS[ch][f0] + (k.CurveS[ch][f1] - k.CurveS[ch][f0]) * t;
        }
        switch (k.Codec)
        {
            case 1: return F32(k.Base + k.SOff + ch * 4);
            case 2: case 3: case 8:
            {
                var (f0, f1, t) = Frames(frame);
                int at = k.Base + k.SOff + k.SStride * ch;
                float a = F32(at + f0 * 4), c = F32(at + f1 * 4);
                return a + (c - a) * t;
            }
            default:
            {
                var (lo, t, count, start) = Keys(k, k.SRuns, k.SFrames, ch, frame);
                int at = k.Base + k.SKeys + start * 4;
                float a = F32(at + lo * 4);
                return t > 0 ? a + (F32(at + (lo + 1) * 4) - a) * t : a;
            }
        }
    }

    /// Which nodes this animation drives, per component (rotation, translation, scale).
    public bool[][] Coverage(int nodeCount, bool baseAnimation = true)
    {
        var cov = new bool[3][];
        for (int c = 0; c < 3; c++)
        {
            cov[c] = new bool[nodeCount];
            foreach (var k in blocks.Where(k => baseAnimation || !k.Static))
                foreach (var n in k.Nodes[c])
                    if (n < nodeCount) cov[c][n] = true;
        }
        return cov;
    }

    /// Writes this animation's channels at the frame into the pose (base: replace).
    /// For an overlay, call with an identity pose to get the overlay's own values.
    public void Sample(float frame, Quaternion[] rot, Vector3[] trans, float[] scale, bool baseAnimation = true)
    {
        foreach (var k in blocks)
        {
            if (k.Static && !baseAnimation) continue;
            for (int i = 0; i < k.Nodes[0].Length; i++) if (k.Nodes[0][i] < rot.Length) rot[k.Nodes[0][i]] = Rotation(k, i, frame);
            for (int i = 0; i < k.Nodes[1].Length; i++) if (k.Nodes[1][i] < trans.Length) trans[k.Nodes[1][i]] = Translation(k, i, frame);
            for (int i = 0; i < k.Nodes[2].Length; i++) if (k.Nodes[2][i] < scale.Length) scale[k.Nodes[2][i]] = Scale(k, i, frame);
        }
    }

    /// Hamilton product a * b (the game's quaternion_multiply, used for overlays: base * overlay).
    public static Quaternion Mul(Quaternion a, Quaternion b) => new(
        a.W * b.X + a.X * b.W + a.Y * b.Z - a.Z * b.Y,
        a.W * b.Y - a.X * b.Z + a.Y * b.W + a.Z * b.X,
        a.W * b.Z + a.X * b.Y - a.Y * b.X + a.Z * b.W,
        a.W * b.W - a.X * b.X - a.Y * b.Y - a.Z * b.Z);
}
