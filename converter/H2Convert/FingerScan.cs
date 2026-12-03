using System.Numerics;

namespace H2Convert;

internal static partial class Viewmodel
{
    /// Research (FINGER_SCAN=1 with H4_SCENE_SHOTS): finds the frames of a cinematic's Chief where a hand
    /// holds out its index and middle fingers with the ring and little fingers curled, in front of his eyes:
    /// the two-finger panel press the user asked for (2026-11-15: "chief presses the panel with his middle
    /// and pointer finger"). Per finger the bend is the angle hand->knuckle vs knuckle->2nd joint plus 2nd
    /// vs 3rd segment (straight ~0-35 degrees, curled 70+). Positions are in b_camera space (+X ahead).
    static void FingerScan(Vm vm, string scene)
    {
        int nc = vm.Nodes.Count;
        int Find(string name) => vm.Nodes.FindIndex(n => n.Name.Equals(name, StringComparison.OrdinalIgnoreCase));
        int cam = Find("b_camera");
        var fingers = new[] { "index", "middle", "ring", "pinky" };
        foreach (var side in new[] { "l", "r" })
        {
            var miss = fingers.SelectMany(f => new[] { $"b_{side}_{f}1", $"b_{side}_{f}2", $"b_{side}_{f}3" }).Append($"b_{side}_hand").Where(n => Find(n) < 0).ToList();
            if (miss.Count > 0) Console.WriteLine($"FINGERS {scene}: side {side} lacks {string.Join(",", miss)}");
        }
        foreach (var anim in vm.Anims)
        {
            var world = new Matrix4x4[nc];
            var hits = new List<string>();
            int runStart = -1; string runSide = null; float best = 0; string bestLine = null;
            void Close(int f)
            {
                if (runStart >= 0) hits.Add($"{runSide} {runStart}-{f - 1} score {best:F0} [{bestLine}]");
                runStart = -1; best = 0; bestLine = null;
            }
            for (int f = 0; f < anim.Frames; f++)
            {
                for (int n = 0; n < nc; n++)
                {
                    int o = (f * nc + n) * 8;
                    var r = new Quaternion(anim.Data[o], anim.Data[o + 1], anim.Data[o + 2], anim.Data[o + 3]);
                    var t = new Vector3(anim.Data[o + 4], anim.Data[o + 5], anim.Data[o + 6]);
                    var local = Matrix4x4.CreateScale(anim.Data[o + 7]) * Matrix4x4.CreateFromQuaternion(r) * Matrix4x4.CreateTranslation(t);
                    int p = vm.Nodes[n].Parent;
                    world[n] = p >= 0 ? local * world[p] : local;
                }
                // FINGER_DUMP_WORLD=<anim>: both hands' middle and index fingertips and the eyes (b_camera)
                // in the animation's own space (root at the origin at frame 0; wu), every 3rd frame: where a
                // press's hand lands (lever buttons, user 2026-11-22: var3).
                if (Environment.GetEnvironmentVariable("FINGER_DUMP_WORLD") == anim.Name && f % 3 == 0)
                {
                    string W(string name) { int k = Find(name); if (k < 0) return "-"; var v = world[k].Translation; return $"({v.X:F3},{v.Y:F3},{v.Z:F3})"; }
                    Console.WriteLine($"  WORLD {anim.Name} f{f}: l_middle3 {W("b_l_middle3")} l_index3 {W("b_l_index3")} r_middle3 {W("b_r_middle3")} r_index3 {W("b_r_index3")} camera {W("b_camera")}");
                }
                Matrix4x4 toEye = Matrix4x4.Identity;
                if (cam >= 0) Matrix4x4.Invert(world[cam], out toEye);
                Vector3 P(int n) => Vector3.Transform(world[n].Translation, toEye);
                static float Ang(Vector3 a, Vector3 b) =>
                    MathF.Acos(Math.Clamp(Vector3.Dot(Vector3.Normalize(a), Vector3.Normalize(b)), -1f, 1f)) * 180f / MathF.PI;
                string matched = null; float score = 0; string line = null;
                foreach (var side in new[] { "l", "r" })
                {
                    int hand = Find($"b_{side}_hand");
                    if (hand < 0) continue;
                    var bend = new float[4];
                    bool ok = true;
                    for (int i = 0; i < 4 && ok; i++)
                    {
                        int k1 = Find($"b_{side}_{fingers[i]}1"), k2 = Find($"b_{side}_{fingers[i]}2"), k3 = Find($"b_{side}_{fingers[i]}3");
                        if (k1 < 0 || k2 < 0 || k3 < 0) { ok = false; break; }
                        Vector3 h = P(hand), a = P(k1), b = P(k2), c = P(k3);
                        bend[i] = Ang(a - h, b - a) + Ang(b - a, c - b);
                    }
                    if (!ok) continue;
                    var tip = P(Find($"b_{side}_index3"));
                    if (Environment.GetEnvironmentVariable("FINGER_DUMP") == anim.Name && f % 3 == 0)
                        Console.WriteLine($"  {anim.Name} f{f} {side}: i{bend[0]:F0} m{bend[1]:F0} r{bend[2]:F0} p{bend[3]:F0} tip ({tip.X:F2},{tip.Y:F2},{tip.Z:F2})");
                    // Index and middle out, ring and pinky clearly more bent, the hand ahead of the eyes.
                    // (The bend has an offset: a pointing index reads ~85, so rank by contrast.)
                    float s = Math.Min(bend[2], bend[3]) - Math.Max(bend[0], bend[1]);
                    bool two = s > 30 && (cam < 0 || tip.X > 0.1f);
                    // FINGER_FLAT=1: an open hand instead (user, 2026-11-20: "the panel press is just all of
                    // his fingers touching the panel"): every finger about as straight as a pointing index
                    // (85 here), reaching well ahead. Score: how far ahead (cm).
                    if (Environment.GetEnvironmentVariable("FINGER_FLAT") == "1")
                    {
                        float most = bend.Max();
                        two = most < 100 && bend.Max() - bend.Min() < 40 && tip.X > 0.15f;
                        s = tip.X * 100;
                    }
                    if (!two) continue;
                    if (s > score)
                    {
                        (matched, score) = (side, s);
                        line = $"f{f} bends i{bend[0]:F0} m{bend[1]:F0} r{bend[2]:F0} p{bend[3]:F0} tip ({tip.X:F2},{tip.Y:F2},{tip.Z:F2})";
                    }
                }
                if (matched != null && (runStart < 0 || runSide != matched)) { Close(f); runStart = f; runSide = matched; }
                else if (matched == null) Close(f);
                if (matched != null && score > best) { best = score; bestLine = line; }
            }
            Close(anim.Frames);
            Console.WriteLine($"FINGERS {scene} {anim.Name} ({anim.Frames} frames): " + (hits.Count == 0 ? "-" : string.Join("; ", hits)));
        }
    }
}
