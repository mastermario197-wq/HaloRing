using System.IO;
using System.Numerics;
using System.Text.Json.Nodes;
using Reclaimer.Blam.Common;

namespace H2Convert;

/// <summary>
/// Halo: Combat Evolved's guns in first person, from the Master Chief Collection's halo1 maps (the
/// original models, not the Anniversary ones): the weapon's first-person model on CE's own hands
/// (globals "first person hands", characters\cyborg\fp\fp), animated by its first-person animation
/// graph (antr), into the same pack format as Halo 2's (viewmodels_ce.bin).
///
/// CE animations (antr, layout from Invader's definitions): per animation, three 64-bit node masks
/// (rotation, translation, scale animated); "default data" holds every node's components that don't
/// change, "frame data" per frame the ones that do, both interleaved node by node in the order
/// rotation (4 x i16 quaternion / 32767), translation (3 floats), scale (float). (Checked on the
/// pistol's idle: frame 0 reads bone 23's scale 1.15, bone 26's translation, bones 29-31's scales,
/// then bone 41's translation.) Overlays (type 1) become deltas from their first frame.
/// </summary>
internal static partial class Viewmodel
{
    /// Halo CE guns: pack key, weapon tag, the name the mod shows.
    /// (Campaign versions: the needler is weapons\needler\needler, not the multiplayer mp_needler.)
    public static readonly (string key, string tag, string name)[] CeWeapons =
    {
        ("ce_pistol", @"weapons\pistol\pistol", "Pistol (CE)"),
        ("ce_assault_rifle", @"weapons\assault rifle\assault rifle", "Assault Rifle (CE)"),
        ("ce_shotgun", @"weapons\shotgun\shotgun", "Shotgun (CE)"),
        ("ce_sniper_rifle", @"weapons\sniper rifle\sniper rifle", "Sniper Rifle (CE)"),
        ("ce_rocket_launcher", @"weapons\rocket launcher\rocket launcher", "Rocket Launcher (CE)"),
        ("ce_plasma_pistol", @"weapons\plasma pistol\plasma pistol", "Plasma Pistol (CE)"),
        ("ce_plasma_rifle", @"weapons\plasma rifle\plasma rifle", "Plasma Rifle (CE)"),
        ("ce_needler", @"weapons\needler\needler", "Needler (CE)"),
        ("ce_fuel_rod", @"weapons\plasma_cannon\plasma_cannon", "Fuel Rod Gun (CE)"),
        ("ce_flamethrower", @"weapons\flamethrower\flamethrower", "Flamethrower (CE)"),
    };
    const string CeHands = @"characters\cyborg\fp\fp";

    /// CE first-person animation names -> the labels the mod plays (Halo 2's).
    static readonly Dictionary<string, string> CeActions = new(StringComparer.OrdinalIgnoreCase)
    {
        ["first-person idle"] = "actions:idle",
        ["first-person ready"] = "actions:ready",
        ["first-person fire-1"] = "actions:fire_1",
        ["first-person firing"] = "actions:fire_1", // the Assault Rifle's
        ["first-person fire-2"] = "actions:fire_2",
        ["first-person misfire-1"] = "actions:misfire_1",
        ["first-person posing"] = "actions:posing",
        ["first-person put-away"] = "actions:put_away",
        ["first-person reload-full"] = "actions:reload_full",
        ["first-person reload-empty"] = "actions:reload_empty",
        ["first-person throw-grenade"] = "actions:throw_grenade",
        ["first-person throw-overheated"] = "actions:throw_overheated",
        ["first-person melee"] = "actions:melee_strike_1",
        ["first-person overheating"] = "actions:overheating",
        ["first-person overheated"] = "actions:overheated",
        ["first-person o-h-exit"] = "actions:o_h_exit",
        ["first-person o-h-s-enter"] = "actions:o_h_s_enter",
        ["first-person overcharged"] = "actions:overcharged",
        ["first-person moving"] = "overlays:moving",
        ["first-person ammunition"] = "overlays:ammunition", // the Needler's needles
    };

    /// The Shotgun loads shell by shell: enter, one "reload-empty" per shell, exit (Halo 2's
    /// reload_enter / reload_continue_full / reload_exit).
    static readonly Dictionary<string, string> CeShotgunActions = new(StringComparer.OrdinalIgnoreCase)
    {
        ["first-person enter"] = "actions:reload_enter",
        ["first-person reload-empty"] = "actions:reload_continue_full",
        ["first-person exit-full"] = "actions:reload_exit",
    };

    /// The label the mod plays a CE gun's animation as, or null.
    public static string CeLabel(string key, string animName)
    {
        if (key == "ce_shotgun" && CeShotgunActions.TryGetValue(animName, out var s)) return s;
        return CeActions.TryGetValue(animName, out var l) ? l : null;
    }

    public static void BuildCe(string mapPath, string outDir, string pluginDir, string only, string preview)
    {
        cache = CacheFactory.ReadCacheFile(mapPath);
        dumper = new TagDump(cache, pluginDir) { Blobs = new Dictionary<string, byte[]>() };
        modelClass = "mod2";
        textures.Clear();
        texIndex.Clear();
        Directory.CreateDirectory(outDir);
        var vms = new List<Vm>();
        foreach (var (key, tag, _) in CeWeapons)
        {
            if (only != null && !only.Split(',').Contains(key)) continue;
            try
            {
                var vm = BuildCeOne(key, tag);
                vms.Add(vm);
                if (!string.IsNullOrEmpty(vm.WorldModel))
                {
                    try { vms.Add(BuildRender("world:" + key, vm.WorldModel)); }
                    catch (Exception e) { Console.WriteLine($"world model {key}: FAILED {e.GetType().Name}: {e.Message}"); }
                }
                Console.WriteLine($"viewmodel {key}: {vm.Nodes.Count} nodes, {vm.Meshes.Count} meshes " +
                                  $"({vm.Meshes.Sum(m => m.V.Count)} verts, {vm.Meshes.Sum(m => m.I.Count) / 3} tris), " +
                                  $"{vm.Mats.Count} materials, {vm.Anims.Count} animations, {vm.Actions.Count} actions, {vm.Markers.Count} markers");
            }
            catch (Exception e) { Console.WriteLine($"viewmodel {key}: FAILED {e.GetType().Name}: {e.Message}\n{e.StackTrace}"); }
        }
        if (only == null || only.Split(',').Contains("ce_flamethrower"))
        {
            try { vms.Add(CeFlameFx()); }
            catch (Exception e) { Console.WriteLine($"pfx:ce_flame: FAILED {e.GetType().Name}: {e.Message}"); }
        }
        // Halo CE's Ghost for the vehicle menu (user, 2026-11-14: "a menu pops up letting players
        // choose a vehicle (example being a ghost from ce ..."; the mod's warthog.rs): its model and
        // its graph's overlays (vehicle steering: the flaps; suspension). The graph has no node list:
        // its animations run over the model's nodes in order (5 and 5).
        if (only == null || only.Split(',').Contains("vehicle:ghost"))
        {
            try
            {
                var vehi = dumper.Dump(ModelExport.FindTag(cache, "vehi", @"vehicles\ghost\ghost_mp"));
                var vm = BuildRender("vehicle:ghost", TagOf(vehi["Model"]));
                vm.JmadTag = TagOf(vehi["Animation Graph"]);
                BakeCeAnimations(vm, dumper.Dump(ModelExport.FindTag(cache, "antr", vm.JmadTag)));
                vms.Add(vm);
                Console.WriteLine($"vehicle:ghost: {vm.Nodes.Count} nodes ({string.Join(", ", vm.Nodes.Select(n => n.Name))}), {vm.Meshes.Count} meshes " +
                                  $"({vm.Meshes.Sum(m => m.V.Count)} verts), {vm.Mats.Count} materials, markers {string.Join(", ", vm.Markers.Select(m => m.Name))}; " +
                                  $"animations {string.Join(", ", vm.Anims.Select(a => $"{a.Name} ({a.Frames} f, type {a.Type})"))}");
            }
            catch (Exception e) { Console.WriteLine($"vehicle:ghost: FAILED {e.GetType().Name}: {e.Message}\n{e.StackTrace}"); }
        }
        // Halo CE's Spartan for the mod's invaders (user, 2026-11-20: "halo ce, 2, 3, or reach
        // spartans. randomize it"): the multiplayer cyborg (team colours) on its graph, standing with a
        // rifle or pistol, idling and running ("stand rifle idle" -> combat/rifle/any/actions:idle).
        if (only == null || only.Split(',').Contains("body:ce_actor"))
        {
            try
            {
                var bipd = dumper.Dump(ModelExport.FindTag(cache, "bipd", @"characters\cyborg_mp\cyborg_mp"));
                if (Environment.GetEnvironmentVariable("H2C_TEXDEBUG") == "1")
                    Console.WriteLine($"  bipd fields: {string.Join(", ", bipd.Select(kv => kv.Key).Take(40))}");
                string Field(params string[] names) => names.Select(n => bipd[n] == null ? null : TagOf(bipd[n])).FirstOrDefault(s => !string.IsNullOrEmpty(s));
                var vm = new Vm { Key = "body:ce_actor", ModelTag = Field("Model", "model"), JmadTag = Field("Animation Graph", "animation graph") };
                var antr = dumper.Dump(ModelExport.FindTag(cache, "antr", vm.JmadTag));
                var nodeByName = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
                foreach (JsonObject n in (JsonArray)antr["nodes"])
                {
                    nodeByName[n["name"].GetValue<string>()] = vm.Nodes.Count;
                    int parent = (int)Num(n["parent node index"]);
                    vm.Nodes.Add(new Node { Name = n["name"].GetValue<string>(), Parent = parent >= vm.Nodes.Count ? -1 : parent });
                }
                AddModel(vm, vm.ModelTag, nodeByName, false);
                BakeCeAnimations(vm, antr);
                var labels = new Dictionary<string, string> { ["idle"] = "idle", ["move-front"] = "move_front", ["move-back"] = "move_back",
                                                              ["move-left"] = "move_left", ["move-right"] = "move_right", ["airborne"] = "airborne", ["land-soft"] = "land_soft" };
                for (int i = 0; i < vm.Anims.Count; i++)
                {
                    var parts = vm.Anims[i].Name.Split(' ');
                    // Standing and crouched ("crouch rifle idle" -> crouch/rifle/any/actions:idle).
                    if (parts.Length == 3 && parts[0] is "stand" or "crouch" && parts[1] is "rifle" or "pistol" or "unarmed" && labels.TryGetValue(parts[2], out var lab))
                        vm.Actions.Add(($"{(parts[0] == "stand" ? "combat" : "crouch")}/{parts[1]}/any/actions:{lab}", i));
                }
                // How it dies (user, 2026-11-21: "death animation is wrong"): CE's airborne-dead and
                // landing-dead, the unarmed (or class-free) ones first, as the other games' combat/any.
                foreach (var (ce, lab) in new[] { ("airborne-dead", "airborne_dead"), ("landing-dead", "landing_dead") })
                {
                    var found = Enumerable.Range(0, vm.Anims.Count).Where(i => vm.Anims[i].Name.EndsWith(ce))
                        .OrderBy(i => vm.Anims[i].Name.Split(' ').Length == 1 || vm.Anims[i].Name.Contains("unarmed") ? 0 : 1).ToList();
                    if (Environment.GetEnvironmentVariable("H2C_DEADDEBUG") == "1")
                        Console.WriteLine($"  body:ce_actor {ce}: {string.Join(", ", found.Select(i => vm.Anims[i].Name))}");
                    if (found.Count > 0) vm.Actions.Add(($"combat/any/any/actions:{lab}", found[0]));
                }
                // Only the kept animations.
                var keep = vm.Actions.Select(a => a.anim).Distinct().OrderBy(i => i).ToList();
                var remap = keep.Select((old, k) => (old, k)).ToDictionary(p => p.old, p => p.k);
                vm.Anims = keep.Select(i => vm.Anims[i]).ToList();
                vm.Actions = vm.Actions.Select(a => (a.path, remap[a.anim])).ToList();
                Console.WriteLine($"body:ce_actor: {vm.ModelTag} on {vm.JmadTag}: {vm.Nodes.Count} nodes, {vm.Meshes.Count} meshes, {vm.Mats.Count} materials, " +
                                  $"{vm.Markers.Count} markers ({string.Join(", ", vm.Markers.Select(m => m.Name).Where(n => n.Contains("hand")))}), actions {string.Join(", ", vm.Actions.Select(a => a.path))}");
                vms.Add(vm);
            }
            catch (Exception e) { Console.WriteLine($"body:ce_actor: FAILED {e.GetType().Name}: {e.Message}\n{e.StackTrace}"); }
        }
        var path = Path.Combine(outDir, "viewmodels_ce.bin");
        Write(path, vms);
        Console.WriteLine($"wrote {path}: {vms.Count} viewmodels, {textures.Count} textures, {new FileInfo(path).Length / 1048576.0:F1} MB");
        if (preview != null)
        {
            var parts = preview.Split(':');
            var vm = vms.First(v => v.Key == parts[0]);
            var animName = string.Join(":", parts.Skip(1).Take(parts.Length - 2));
            var frame = float.Parse(parts[^1], System.Globalization.CultureInfo.InvariantCulture);
            RenderPreview(vm, animName, frame, Path.Combine(outDir, $"preview_{vm.Key}.png"));
        }
    }

    /// The Flamethrower's fire ("pfx:ce_flame", drawn by trails.rs behind each flame projectile):
    /// CE's own fire art (weapons\flamethrower\bitmaps\cloud fire, a 7 x 7 sheet of fireballs; one
    /// cell repeated along the stream) as a bright, short-lived, widening contrail that cools from
    /// yellow-orange to dark red as it fades (user, 2026-10-30: "CE flamethrower orange untextured
    /// balls (no fire)"). CE draws the flame with particle systems; this is the mod's contrail
    /// look for them.
    static Vm CeFlameFx()
    {
        var vm = new Vm { Key = "pfx:ce_flame", ModelTag = @"weapons\flamethrower\flame", JmadTag = "" };
        vm.Nodes.Add(new Node { Name = "root", Parent = -1, Bound = true });
        var f = new Flash { Marker = "" };
        f.Texture = AddBitmap(@"weapons\flamethrower\bitmaps\cloud fire");
        if (f.Texture < 0) throw new InvalidDataException("no cloud fire bitmap");
        f.TexW = textures[f.Texture].W;
        f.TexH = textures[f.Texture].H;
        f.Sprites.Add((new Vector4(0, 0.141f, 0, 0.141f), new Vector2(0.5f, 0.5f)));
        var t = new Contrail { RenderType = 4, Blend = 3, FadeMode = 0, Rate = 40, Repeats = new Vector2(1, 1), Animation = Vector2.Zero };
        t.States.Add(new ContrailState { Duration = new Vector2(0.08f), Transition = new Vector2(0.3f), Width = 0.12f,
                                         ColorLo = new Vector4(1f, 0.85f, 0.45f, 1), ColorHi = new Vector4(1f, 0.75f, 0.35f, 1) });
        t.States.Add(new ContrailState { Duration = new Vector2(0.05f), Transition = new Vector2(0.35f), Width = 0.4f,
                                         ColorLo = new Vector4(0.9f, 0.4f, 0.12f, 1), ColorHi = new Vector4(0.8f, 0.35f, 0.1f, 1) });
        t.States.Add(new ContrailState { Width = 0.6f, ColorLo = new Vector4(0, 0, 0, 0), ColorHi = new Vector4(0, 0, 0, 0) });
        f.Trail = t;
        f.Size = 0.6f;
        f.Life = 0.8f;
        vm.Flashes.Add(f);
        Console.WriteLine($"pfx:ce_flame: cloud fire contrail ({f.TexW}x{f.TexH}), 40 points/s, 0.12 -> 0.6 wu, 0.8 s");
        return vm;
    }

    /// Any JSON number (the dump writes int32 and uint32 fields as they are).
    static long Num(JsonNode n) => n == null ? 0 : long.Parse(n.ToJsonString(), System.Globalization.CultureInfo.InvariantCulture);

    static string TagOf(JsonNode n) { var s = n?.GetValue<string>() ?? ""; return s.Contains(':') ? s[(s.IndexOf(':') + 1)..] : s; }

    static Vm BuildCeOne(string key, string weapTag)
    {
        var weap = dumper.Dump(ModelExport.FindTag(cache, "weap", weapTag));
        var vm = new Vm { Key = key, ModelTag = TagOf(weap["First Person Model"]), JmadTag = TagOf(weap["First Person Animations"]) };
        weaponFunctions = new Dictionary<string, (string import, byte[] fn)>(StringComparer.OrdinalIgnoreCase);
        CeWeaponFunctions(weap);
        vm.WorldModel = TagOf(weap["Model"]);
        var antr = dumper.Dump(ModelExport.FindTag(cache, "antr", vm.JmadTag));
        var nodeByName = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
        foreach (JsonObject n in (JsonArray)antr["nodes"])
        {
            nodeByName[n["name"].GetValue<string>()] = vm.Nodes.Count;
            // CE gives the root bone itself as its parent: a parent at or after the node means none.
            int parent = (int)Num(n["parent node index"]);
            vm.Nodes.Add(new Node { Name = n["name"].GetValue<string>(), Parent = parent >= vm.Nodes.Count ? -1 : parent });
        }
        AddModel(vm, CeHands, nodeByName, true);
        AddModel(vm, vm.ModelTag, nodeByName, false);
        ReadCeFlashes(vm, weap);
        foreach (var n in vm.Nodes.Where(n => !n.Bound))
            Console.WriteLine($"  {key}: graph node {n.Name} has no model bone (identity default)");
        BakeCeAnimations(vm, antr);
        return vm;
    }

    static void BakeCeAnimations(Vm vm, JsonObject antr)
    {
        int nc = vm.Nodes.Count;
        int index = -1;
        bool checkedConvention = false;
        foreach (JsonObject a in (JsonArray)antr["animations"])
        {
            index++;
            string name = a["name"].GetValue<string>();
            int type = EnumValue(a["type"]);
            int frames = Math.Max(1, (int)Num(a["frame count"]));
            int animNodes = (int)Num(a["node count"]);
            if (animNodes != nc) Console.WriteLine($"  {vm.Key}: animation {name} has {animNodes} nodes, graph {nc}");
            if (Num(a["offset to compressed data"]) != 0 || (a["flags"] as JsonArray)?.Any(f => f.GetValue<string>().Contains("compressed")) == true)
                Console.WriteLine($"  {vm.Key}: animation {name} is compressed (not supported yet; frames left at the bind pose)");
            ulong Mask(string field) => (ulong)Num(a[field + " 0"]) & 0xFFFFFFFF | ((ulong)Num(a[field + " 1"]) & 0xFFFFFFFF) << 32;
            ulong rotMask = Mask("node rotation flag data"), transMask = Mask("node transform flag data"), scaleMask = Mask("node scale flag data");
            byte[] Blob(string field) { var f = (a[field] as JsonObject)?["file"]?.GetValue<string>(); return f != null && dumper.Blobs.TryGetValue(f, out var b) ? b : Array.Empty<byte>(); }
            var def = Blob("default data");
            var frm = Blob("frame data");
            int frameSize = (int)Num(a["frame size"]);

            var anim = new Anim { Name = name, Type = (byte)(type == 1 ? 1 : 0), Frames = frames, Loop = (short)(int)Num(a["loop frame index"]) };
            if ((int)Num(a["key frame index"]) >= 0) anim.Events.Add((0, (int)Num(a["key frame index"])));
            if ((int)Num(a["sound"]) >= 0) anim.Sounds.Add(((int)Num(a["sound"]), Math.Max(0, (int)Num(a["sound frame index"]))));
            anim.Mask = new byte[nc];
            for (int n = 0; n < Math.Min(nc, 64); n++)
                anim.Mask[n] = (byte)((((rotMask >> n) & 1) != 0 ? 1 : 0) | (((transMask >> n) & 1) != 0 ? 2 : 0) | (((scaleMask >> n) & 1) != 0 ? 4 : 0));

            // Static components once, from the default data.
            var rot = new Quaternion[nc];
            var trans = new Vector3[nc];
            var scale = new float[nc];
            int dp = 0;
            for (int n = 0; n < nc && n < animNodes; n++)
            {
                bool ar = ((rotMask >> n) & 1) != 0, at = ((transMask >> n) & 1) != 0, asc = ((scaleMask >> n) & 1) != 0;
                rot[n] = vm.Nodes[n].R; trans[n] = vm.Nodes[n].T; scale[n] = vm.Nodes[n].S;
                if (!ar && dp + 8 <= def.Length) { rot[n] = Q(def, dp); dp += 8; }
                if (!at && dp + 12 <= def.Length) { trans[n] = V(def, dp); dp += 12; }
                if (!asc && dp + 4 <= def.Length) { scale[n] = BitConverter.ToSingle(def, dp); dp += 4; }
            }
            if (!checkedConvention)
            {
                // The animation's own rest values of a bound node against the model's bind pose.
                checkedConvention = true;
                for (int n = 0; n < nc; n++)
                    if (vm.Nodes[n].Bound && ((rotMask >> n) & 1) == 0)
                    {
                        float same = Math.Abs(Quaternion.Dot(rot[n], vm.Nodes[n].R)), conj = Math.Abs(Quaternion.Dot(Quaternion.Conjugate(rot[n]), vm.Nodes[n].R));
                        Console.WriteLine($"  {vm.Key}: rotation convention check on {vm.Nodes[n].Name}: |dot| as stored {same:F3}, conjugated {conj:F3}; translation {trans[n]} vs bind {vm.Nodes[n].T}");
                        break;
                    }
            }
            anim.Data = new float[frames * nc * 8];
            var r0 = new Quaternion[nc];
            var t0 = new Vector3[nc];
            var s0 = new float[nc];
            for (int f = 0; f < frames; f++)
            {
                int p = f * frameSize;
                var r = (Quaternion[])rot.Clone();
                var t = (Vector3[])trans.Clone();
                var s = (float[])scale.Clone();
                for (int n = 0; n < nc && n < animNodes; n++)
                {
                    if (((rotMask >> n) & 1) != 0 && p + 8 <= frm.Length) { r[n] = Q(frm, p); p += 8; }
                    if (((transMask >> n) & 1) != 0 && p + 12 <= frm.Length) { t[n] = V(frm, p); p += 12; }
                    if (((scaleMask >> n) & 1) != 0 && p + 4 <= frm.Length) { s[n] = BitConverter.ToSingle(frm, p); p += 4; }
                }
                if (f == 0) { r0 = r; t0 = t; s0 = s; }
                int o = f * nc * 8;
                for (int n = 0; n < nc; n++, o += 8)
                {
                    var rr = r[n]; var tt = t[n]; var ss = s[n];
                    // The ammunition overlay (Needler needles) stays absolute: the mod sets its nodes
                    // to the frame for the rounds loaded (vmdata apply_base), as Halo 2's.
                    if (anim.Type == 1 && !name.EndsWith("ammunition"))
                    {
                        // Overlay: the change from its first frame.
                        rr = Quaternion.Normalize(rr * Quaternion.Conjugate(r0[n]));
                        tt = tt - t0[n];
                        ss = s0[n] != 0 ? ss / s0[n] : 1;
                    }
                    anim.Data[o] = rr.X; anim.Data[o + 1] = rr.Y; anim.Data[o + 2] = rr.Z; anim.Data[o + 3] = rr.W;
                    anim.Data[o + 4] = tt.X; anim.Data[o + 5] = tt.Y; anim.Data[o + 6] = tt.Z; anim.Data[o + 7] = ss;
                }
            }
            if (Environment.GetEnvironmentVariable("H2_CE_DEBUG") == name)
                for (int n = 0; n < Math.Min(4, nc); n++)
                    Console.WriteLine($"  {name} frame 0 node {n}: {string.Join(", ", anim.Data.Skip(n * 8).Take(8).Select(x => x.ToString("F3")))}");
            vm.Anims.Add(anim);
            if (CeLabel(vm.Key, name) is string label)
                vm.Actions.Add(("any/any/any/" + label, index));
        }
        dumper.Blobs.Clear();
    }

    /// CE stores animation rotations inverted relative to its models' bind pose (as stored, the pistol
    /// idle opens the hand away from the gun; conjugated, the hand grips it): conjugate them.
    static readonly bool ceConjugate = Environment.GetEnvironmentVariable("H2_CE_CONJ") != "0";

    static Quaternion Q(byte[] b, int p)
    {
        var q = new Quaternion(BitConverter.ToInt16(b, p) / 32767f, BitConverter.ToInt16(b, p + 2) / 32767f,
                               BitConverter.ToInt16(b, p + 4) / 32767f, BitConverter.ToInt16(b, p + 6) / 32767f);
        q = q.LengthSquared() > 1e-6f ? Quaternion.Normalize(q) : Quaternion.Identity;
        return ceConjugate ? Quaternion.Conjugate(q) : q;
    }

    static Vector3 V(byte[] b, int p) => new(BitConverter.ToSingle(b, p), BitConverter.ToSingle(b, p + 4), BitConverter.ToSingle(b, p + 8));
}
