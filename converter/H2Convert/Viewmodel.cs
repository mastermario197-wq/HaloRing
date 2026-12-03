using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.Numerics;
using System.Text;
using System.Text.Json.Nodes;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using Reclaimer.Blam.Common;
using Reclaimer.Geometry;

namespace H2Convert;

/// <summary>
/// Builds viewmodels.bin: Master Chief's first-person arms with every weapon's first-person model,
/// skeleton, baked animations, markers and textures, ready for the mod's renderer.
///
/// Everything stays in Halo space: world units (1 wu = 3.048 m), X forward, Y left, Z up, row vectors
/// (System.Numerics): local = S * R * T, world = local * parentWorld, skin = invBind * world.
/// Graph nodes are the weapon's first-person animation graph (jmad) nodes; render model bones are
/// matched to them by name, as Halo does.
///
/// File format (little endian; str = u16 byte length + UTF-8):
///   "H2VM" u32 version=5, f32 idleMin, f32 idleMax (first-person idle seconds before a pose), f32 idleSkip
///   u32 textureCount; per texture: str name, u16 w, u16 h, u8 mipCount, u8 format (0 = RGBA8, 3 = BC7; version 5), u16 0,
///       per mip: u32 size, bytes
///   u32 viewmodelCount; per viewmodel:
///     str key, str modelTag, str jmadTag, f32x3 firstPersonOffset (weapon tag, wu)
///     u32 nodeCount; per node: str name, i16 parent, u16 flags (1 = has bind), f32x4 rot (xyzw),
///         f32x3 trans, f32 scale (default local pose), f32x16 invBind (M11..M44)
///     u32 materialCount; per material: str name, i32 diffuse, i32 colorChange, i32 selfIllum, i32 normal,
///         i32 detail, u8 alphaMode (0 opaque, 1 clip, 2 blend, 3 add), u8x3 0, f32x2 diffuseTiling,
///         f32x2 detailTiling, f32x3 primaryColor, f32x3 secondaryColor, f32x3 emissive (additive glow colour;
///         when non-zero the material is drawn additively as diffuse texture * emissive)
///     u32 meshCount; per mesh: str name, u32 material, u32 vertexCount, u32 indexCount,
///         vertices (f32x3 pos, f32x3 normal, f32x2 uv, u8x4 joints (node indices), u8x4 weights) = 40 bytes,
///         indices u32
///     u32 markerCount; per marker: str name, i16 node, u16 0, f32x3 pos, f32x4 rot (relative to the node)
///     u32 animCount; per animation: str name, u8 type (0 base, 1 overlay, 2 replacement), u8 frameInfoType,
///         i8 blendScreen, u8 0, u16 frameCount, i16 loopFrame, u16 eventCount, u16 soundCount,
///         events (u16 type, u16 frame), sounds (i16 soundIndex, u16 frame),
///         u8[nodeCount] mask (1 rot, 2 trans, 4 scale), then frameCount * nodeCount * (f32x4 rot, f32x3 trans,
///         f32 scale). Base animations hold full local poses (defaults filled in); overlays and replacements
///         hold their own channel values (identity where the mask is clear).
///     u32 actionCount; per action: str path ("mode/class/type/kind:label"), i16 animIndex, u16 0
///     u32 blendScreenCount; per screen: str label, f32 rightYawPerFrame, f32 leftYawPerFrame, u16 rightFrames,
///         u16 leftFrames, f32 downPitchPerFrame, f32 upPitchPerFrame, u16 downFrames, u16 upFrames (radians)
///     u32 flashCount; per first-person muzzle flash particle: str marker, i32 texture, u8 billboard (0 screen
///         facing, 1 along the marker's direction), u8 spriteCount, u16 0, f32 size (wu), f32 life (s), f32 scaleStart, f32 scaleEnd (times size over the life), f32x3 tint,
///         per sprite f32 u0, u1, v0, v1, regU, regV (registration point from the sprite's top-left, texture units)
/// Version 2 added the material kind after the emissive colour: u8 kind (0 normal; 1 digit counter: u8 input,
///   u8 frameCount, i32 frames[]; 2 meter: i32 mask, f32 value, f32x4 below, f32x4 above, u8 animCount, per
///   animation u8 target, u8 input, u8 samples, f32x4 table[]; 3 sky: f32 haze; 4 env glass: i32 cube map (faces stacked vertically), f32x3 tint face-on,
///   f32x3 tint grazing). Version 3 added the flashes. Version 4 added after each flash's sprites u8 hasEmitter,
///   then (world effects) u8 blend (0 additive, 1 alpha), u8 shape, u8 up, u8 flags (1 spins, 2/4 random U/V
///   mirror, 8 local), f32 delay, f32 duration, f32 gravityScale (NaN = no physics), f32 airFriction, and 8
///   properties (rate per tick, life s, speed wu/s, spin deg/s, size wu, alpha, emission radius wu, emission
///   angle deg), each u8 input, u8 rangeInput, f32 curveA[8], f32 curveB[8] over the input; then the tint: u8 input,
///   u8 rangeInput, f32x3 curveA[8], f32x3 curveB[8]. Version 6: that byte is the flash's kind: 0 none,
///   1 emitter (as above), 2 contrail: u8 renderType, u8 blend, u8 fadeMode, u8 flags (1 first point unfaded,
///   2 edge fades slowly), f32 rate, f32 velocityLo, f32 velocityHi, f32 coneAngle, f32 inherited,
///   f32x2 textureRepeats, f32x2 textureAnimation, u8 stateCount, u8x3 0, per state f32x2 duration,
///   f32x2 transition, f32 width (wu), f32x4 colourLo (RGBA), f32x4 colourHi; 3 light volume: f32 falloff,
///   f32 cutoff (wu), f32 parallelScale, f32 parallelThreshold, f32 parallelExponent, u8 spriteCount, u8x3 0,
///   per sprite f32 t, f32 offset (wu), f32 radius (wu), f32x3 colour, f32 aspectAlong, f32 aspectAway
///   ("pfx:" entries, ProjectileFx.cs). Viewmodels with a
///   ':' in the key ("world:battle_rifle", "proj:rocket") are world models: bind pose, no animations.
/// </summary>
internal static partial class Viewmodel
{
    const string ArmsModel = @"objects\characters\masterchief\fp\fp";
    /// Chief's change colours (bipd objects\characters\masterchief\masterchief, Change Colors 0 and 1).
    static readonly Vector3 ChiefPrimary = new(0.458824f, 0.521569f, 0.313726f);
    static readonly Vector3 ChiefSecondary = new(0.333333f, 0.380392f, 0.227451f);

    sealed class Tex { public string Name; public int W, H; public List<byte[]> Mips = new(); }

    sealed class Mat
    {
        public string Name;
        public int Diffuse = -1, ColorChange = -1, SelfIllum = -1, Normal = -1, Detail = -1, Transparency = -1;
        public byte Alpha;
        public Vector2 DiffuseTiling = Vector2.One, DetailTiling = Vector2.One;
        /// Glow colour for additive (energy) materials; zero for normal ones.
        public Vector3 Emissive;
        public string Shader, Template;
        /// 0 normal, 1 digit counter (texture frame chosen by an ammo digit), 2 meter (Halo 2 meter shader),
        /// 3 sky (unlit, hazed; MeterValue holds the haze amount).
        public byte Kind;
        /// Digit counters: input (Inputs) and the bitmap's frames, frame i showing digit i.
        public byte DigitInput;
        public List<int> Frames = new();
        /// Meters: mask bitmap, threshold value (c1.w), colour+alpha below and at/above the threshold (c3, c4).
        public int Mask = -1;
        public float MeterValue;
        public Vector4 Below, Above;
        public List<(byte target, byte input, Vector4[] table)> Animated = new();
        /// Kind 4 (environment-mapped glass, scope lenses): cube map (faces stacked) and tints
        /// face-on and at grazing angles.
        public int EnvMap = -1;
        public Vector3 EnvPerp, EnvParallel;
        /// Halo CE (ViewmodelCeShaders.cs). Kind 5 numeric: input, counter limit, digit place (Frames
        /// = the bitmap's frames). Kind 6 meter: input, gradient min / max, background (Emissive = the
        /// signed flash colour). Kind 7 map animated by gun state: per axis input, offset, scale.
        public byte CeInput, CeLimit, CePlace;
        public Vector3 CeMin, CeMax, CeBackground;
        public byte ScrollUInput, ScrollVInput;
        public Vector2 ScrollU, ScrollV;
        /// Kind 8, Halo 3 / ODST / Reach (ViewmodelGen3Shaders.cs): glow mode (1 glow map x colour,
        /// 2 meter, 3 plasma mask x colour, 4 diffuse x colour), colour, strength, the glow map's
        /// transform (scale u, v, offset u, v), meter colours and value. Animated targets: 0 meter
        /// value, 1 colour, 2 strength.
        public byte G3Mode;
        public Vector3 G3Color, G3On, G3Off;
        public float G3Strength = 1, G3Value;
        public Vector3 G3Albedo = Vector3.One;
        public Vector4 G3Xform = new(1, 1, 0, 0);
        /// Halo 4 surface shading (H4Surface.cs; any kind): the normal map (Normal), a control map
        /// (specular, gloss, reflection in r, g, b), the material's reflection cube (faces stacked),
        /// the specular colour and intensity, the specular power at gloss 0 and 1, the reflection tint
        /// and intensity. Written after the kind's data when the byte after Alpha is 1.
        public bool Surface;
        public int SurfControl = -1, SurfCube = -1;
        public Vector4 SurfSpec = new(1, 1, 1, 1), SurfReflect = Vector4.Zero, SurfAlbedo = Vector4.One;
        public Vector2 SurfPower = new(8, 64);
        /// Halo 4 Covenant shells: three colour layers by the angle of view (rgb, exponent in w); the
        /// surface byte is then 2 and they follow SurfPower.
        public Vector4[] SurfLayers;
    }

    struct Vert
    {
        public Vector3 P, N;
        public Vector2 UV;
        public byte J0, J1, J2, J3, W0, W1, W2, W3;
    }

    sealed class MeshOut { public string Name; public int Mat; public List<Vert> V = new(); public List<uint> I = new(); }

    sealed class Node
    {
        public string Name;
        public int Parent;
        public Quaternion R = Quaternion.Identity;
        public Vector3 T;
        public float S = 1;
        public Matrix4x4 InvBind = Matrix4x4.Identity;
        public bool Bound;
    }

    sealed class MarkerOut { public string Name; public int Node; public Vector3 P; public Quaternion R; }

    sealed class Anim
    {
        public string Name;
        public byte Type, FrameInfo;
        public sbyte BlendScreen;
        public int Frames;
        public short Loop;
        public List<(int type, int frame)> Events = new();
        public List<(int sound, int frame)> Sounds = new();
        public byte[] Mask;
        public float[] Data;
    }

    sealed class Screen { public string Label; public float RYaw, LYaw, DPitch, UPitch; public int RCount, LCount, DCount, UCount; }

    sealed class Vm
    {
        public string Key, ModelTag, JmadTag;
        /// The weapon's own (third person) model tag, for its world model.
        public string WorldModel;
        public Vector3 FpOffset;
        public List<Node> Nodes = new();
        public List<Mat> Mats = new();
        public List<MeshOut> Meshes = new();
        public List<MarkerOut> Markers = new();
        public List<Anim> Anims = new();
        public List<(string path, int anim)> Actions = new();
        public List<Screen> Screens = new();
        public List<Flash> Flashes = new();
    }

    static ICacheFile cache;
    /// The render model tag class: Halo 2's "mode", Halo CE's "mod2" (gbxmodel).
    static string modelClass = "mode";
    static Vector2 idleTime = new(30, 60);
    static float idleSkip = 0.5f;
    /// The current weapon's object functions: export name -> (import name, function).
    static Dictionary<string, (string import, byte[] fn)> weaponFunctions = new();
    static TagDump dumper;
    static readonly List<Tex> textures = new();
    static readonly Dictionary<string, int> texIndex = new();

    public static void Build(string mapPath, string outDir, string pluginDir, string only, string preview, string skyMap = null, string skyModels = null)
    {
        cache = CacheFactory.ReadCacheFile(mapPath);
        dumper = new TagDump(cache, pluginDir) { Blobs = new Dictionary<string, byte[]>() };
        Directory.CreateDirectory(outDir);

        try
        {
            var g = dumper.Dump(ModelExport.FindTag(cache, "matg", @"globals\globals"));
            if ((g["Player Information"] as JsonArray)?.FirstOrDefault() is JsonObject pi)
            {
                if (pi["First Person Idle Time"] is JsonArray it && it.Count == 2) idleTime = new Vector2(F(it[0]), F(it[1]));
                idleSkip = F(pi["First Person Skip Fraction"]);
            }
            Console.WriteLine($"first-person idle: posing after {idleTime.X:F1}..{idleTime.Y:F1} s idle, skip fraction {idleSkip:F2}");
        }
        catch (Exception e) { Console.WriteLine($"globals: {e.Message} (default idle timing)"); }

        var vms = new List<Vm>();
        foreach (var spec in Runtime.Weapons)
        {
            if (only != null && !only.Split(',').Contains(spec.Key)) continue;
            try
            {
                var vm = BuildOne(spec);
                vms.Add(vm);
                // The gun as it lies on the ground (its hlmt render model, bind pose).
                if (!string.IsNullOrEmpty(vm.WorldModel))
                    AddWorld(vms, "world:" + spec.Key, vm.WorldModel);
                Console.WriteLine($"viewmodel {spec.Key}: {vm.Nodes.Count} nodes, {vm.Meshes.Count} meshes " +
                                  $"({vm.Meshes.Sum(m => m.V.Count)} verts, {vm.Meshes.Sum(m => m.I.Count) / 3} tris), " +
                                  $"{vm.Mats.Count} materials, {vm.Anims.Count} animations, {vm.Markers.Count} markers");
            }
            catch (Exception e)
            {
                Console.WriteLine($"viewmodel {spec.Key}: FAILED {e.GetType().Name}: {e.Message}");
            }
        }

        // Chief's legs for looking down in first person.
        if (only == null)
        {
            try
            {
                var body = BuildBody();
                vms.Add(body);
                Console.WriteLine($"body {body.Key}: {body.Nodes.Count} nodes, {body.Meshes.Count} meshes ({body.Meshes.Sum(m => m.V.Count)} verts, " +
                                  $"{body.Meshes.Sum(m => m.I.Count) / 3} tris), {body.Actions.Count} actions");
            }
            catch (Exception e) { Console.WriteLine($"body: FAILED {e.GetType().Name}: {e.Message}"); }
            try
            {
                var death = BuildDeathBody();
                vms.Add(death);
                Console.WriteLine($"body {death.Key}: {death.Nodes.Count} nodes, {death.Meshes.Count} meshes ({death.Meshes.Sum(m => m.V.Count)} verts), {death.Actions.Count} actions");
            }
            catch (Exception e) { Console.WriteLine($"death body: FAILED {e.GetType().Name}: {e.Message}"); }
            // Invaders as Halo 2's Spartan and Elite (the mod's invaders.rs).
            foreach (var (akey, atag) in new[] { ("body:h2_actor", ChiefTag), ("body:h2_elite", @"objects\characters\elite\elite") })
            {
                try
                {
                    var actor = BuildActorBody(akey, atag);
                    vms.Add(actor);
                    Console.WriteLine($"body {actor.Key}: {actor.Nodes.Count} nodes, {actor.Meshes.Count} meshes ({actor.Meshes.Sum(m => m.V.Count)} verts), {actor.Actions.Count} actions");
                }
                catch (Exception e) { Console.WriteLine($"{akey}: FAILED {e.GetType().Name}: {e.Message}"); }
            }
        }

        // Grenades (pickups and thrown) and the projectiles that have models.
        weaponFunctions = new Dictionary<string, (string import, byte[] fn)>(StringComparer.OrdinalIgnoreCase);
        if (only == null)
            foreach (var (key, tag) in WorldExtras)
                AddWorld(vms, key, tag);

        // Effects as particle emitters: grenade explosions and glows, projectile explosions.
        if (only == null)
        {
            foreach (var (key, tag) in EffectTags)
                AddEffect(vms, key, tag);
            AddProjectileEffects(vms);
            AddProjectileVisuals(vms);
            AddVehicles(vms);
        }

        // Sky models from a level map (the Halo ring): "--sky <map> --sky-models key=mode tag;...".
        if (skyMap != null && skyModels != null)
        {
            var (mainCache, mainDumper) = (cache, dumper);
            cache = CacheFactory.ReadCacheFile(skyMap);
            dumper = new TagDump(cache, pluginDir) { Blobs = new Dictionary<string, byte[]>() };
            weaponFunctions = new Dictionary<string, (string import, byte[] fn)>(StringComparer.OrdinalIgnoreCase);
            foreach (var entry in skyModels.Split(';', StringSplitOptions.RemoveEmptyEntries))
            {
                var (key, tag) = (entry[..entry.IndexOf('=')], entry[(entry.IndexOf('=') + 1)..]);
                try
                {
                    var vm = tag.StartsWith("ring:") ? BuildRing("sky:" + key, tag[5..]) : BuildRender("sky:" + key, tag);
                    vms.Add(vm);
                    Console.WriteLine($"sky model sky:{key}: {vm.Nodes.Count} nodes, {vm.Meshes.Count} meshes ({vm.Meshes.Sum(m => m.V.Count)} verts), {vm.Mats.Count} materials");
                }
                catch (Exception e) { Console.WriteLine($"sky model {key}: FAILED {e.GetType().Name}: {e.Message}"); }
            }
            (cache, dumper) = (mainCache, mainDumper);
        }

        var path = Path.Combine(outDir, "viewmodels.bin");
        Write(path, vms);
        long texBytes = textures.Sum(t => t.Mips.Sum(m => (long)m.Length));
        Console.WriteLine($"wrote {path}: {vms.Count} viewmodels, {textures.Count} textures ({texBytes / 1048576.0:F1} MB), " +
                          $"{new FileInfo(path).Length / 1048576.0:F1} MB total");

        if (preview != null)
        {
            // key:animation:frame, e.g. battle_rifle:first_person:idle:0
            var parts = preview.Split(':');
            var vm = vms.First(v => v.Key == parts[0]);
            var animName = string.Join(":", parts.Skip(1).Take(parts.Length - 2));
            var frame = float.Parse(parts[^1], System.Globalization.CultureInfo.InvariantCulture);
            RenderPreview(vm, animName, frame, Path.Combine(outDir, $"preview_{vm.Key}.png"));
        }
    }

    // ------------------------------------------------------------------ building

    static Vm BuildOne(Runtime.WeaponSpec spec)
    {
        var weap = dumper.Dump(ModelExport.FindTag(cache, "weap", spec.Tag));
        var fp = (weap["First Person"] as JsonArray)?.FirstOrDefault() as JsonObject
                 ?? throw new InvalidDataException("weapon has no First Person block");
        string Ref(JsonNode n) { var s = n?.GetValue<string>() ?? ""; return s.Contains(':') ? s[(s.IndexOf(':') + 1)..] : s; }
        var vm = new Vm { Key = spec.Key, ModelTag = Ref(fp["First Person Model"]), JmadTag = Ref(fp["First Person Animations"]) };
        weaponFunctions = new Dictionary<string, (string import, byte[] fn)>(StringComparer.OrdinalIgnoreCase);
        foreach (var f in (weap["Functions"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
        {
            var export = f["Export Name"]?.GetValue<string>() ?? "";
            var file = (f["Default Function"] as JsonObject)?["file"]?.GetValue<string>();
            if (export.Length > 0 && file != null && dumper.Blobs.TryGetValue(file, out var fb))
                weaponFunctions[export] = (f["Import Name"]?.GetValue<string>() ?? "", fb);
        }
        vm.WorldModel = Ref(weap["Model"]);
        if (weap["First Person Weapon Offset"] is JsonArray off && off.Count == 3)
            vm.FpOffset = new Vector3((float)off[0].GetValue<double>(), (float)off[1].GetValue<double>(), (float)off[2].GetValue<double>());

        var jmad = dumper.Dump(ModelExport.FindTag(cache, "jmad", vm.JmadTag));
        var nodeByName = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
        foreach (JsonObject n in (JsonArray)jmad["Skeleton Nodes"])
        {
            nodeByName[n["Name"].GetValue<string>()] = vm.Nodes.Count;
            vm.Nodes.Add(new Node { Name = n["Name"].GetValue<string>(), Parent = n["Parent Node Index"].GetValue<int>() });
        }

        AddModel(vm, ArmsModel, nodeByName, true);
        AddModel(vm, vm.ModelTag, nodeByName, false);
        foreach (var n in vm.Nodes.Where(n => !n.Bound))
            Console.WriteLine($"  {spec.Key}: graph node {n.Name} has no render model bone (identity default)");

        BakeAnimations(vm, jmad);
        ReadActions(vm, jmad);
        ReadFlashes(vm, weap);
        foreach (JsonObject b in (JsonArray)jmad["Blend Screens"])
        {
            const float Rad = MathF.PI / 180f; // the dump gives degrees
            vm.Screens.Add(new Screen
            {
                Label = b["Label"]?.GetValue<string>() ?? "",
                RYaw = F(b["Right Yaw Per Frame"]) * Rad, LYaw = F(b["Left Yaw Per Frame"]) * Rad,
                RCount = b["Right Frame Count"].GetValue<int>(), LCount = b["Left Frame Count"].GetValue<int>(),
                DPitch = F(b["Down Pitch Per Frame"]) * Rad, UPitch = F(b["Up Pitch Per Frame"]) * Rad,
                DCount = b["Down Pitch Frame Count"].GetValue<int>(), UCount = b["Up Pitch Frame Count"].GetValue<int>(),
            });
        }
        return vm;
    }

    static float F(JsonNode n) => n == null ? 0 : (float)n.GetValue<double>();

    /// World models beyond the weapons: (pack key, hlmt tag).
    static readonly (string key, string tag)[] WorldExtras =
    {
        ("world:frag_grenade", @"objects\weapons\grenade\frag_grenade\frag_grenade"),
        ("world:plasma_grenade", @"objects\weapons\grenade\plasma_grenade\plasma_grenade"),
        ("proj:rocket", @"objects\weapons\support_high\rocket_launcher\projectiles\rocket\rocket"),
        ("proj:needle", @"objects\weapons\pistol\needler\projectiles\needler_shard\needler_shard"),
        ("proj:fuel_rod", @"objects\weapons\support_high\flak_cannon\projectiles\flak_projectile"),
        ("proj:brute_shot", @"objects\weapons\support_low\brute_shot\projectiles\grenade\grenade"),
    };

    const string ChiefTag = @"objects\characters\masterchief\masterchief";
    const string ChiefFpBody = @"objects\characters\masterchief\fp_body\fp_body";
    /// Weapon classes whose stance and movement the legs take (the weapon tag's "Weapon Class"; dual
    /// wielding is "dual", no weapon "unarmed").
    static readonly string[] BodyClasses = { "rifle", "pistol", "missile", "support", "sword", "unarmed", "dual" };

    /// Chief's body for looking down in first person, as Halo 2 draws it: the globals' first-person
    /// body model (matg Player Representation 0 "First Person Body Model", fp_body: legs and hips) on
    /// his third-person skeleton, with his movement animations for every weapon class (standing and
    /// crouched), the aiming overlays and their blend screens (they bend him over as he looks down),
    /// and the head marker of his third-person model, which the first-person camera follows.
    static Vm BuildBody()
    {
        var hlmt = dumper.Dump(ModelExport.FindTag(cache, "hlmt", ChiefTag));
        string Ref(JsonNode n) { var v = n?.GetValue<string>() ?? ""; return v.Contains(':') ? v[(v.IndexOf(':') + 1)..] : v; }
        var thirdPerson = Ref(hlmt["Render Model"]);
        var jmadTag = Ref(hlmt["Animation"]);
        if (jmadTag.Length == 0) jmadTag = ChiefTag;
        var fpBody = ChiefFpBody;
        try
        {
            var g = dumper.Dump(ModelExport.FindTag(cache, "matg", @"globals\globals"));
            var rep = (g["Player Representation"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault();
            var m = Ref(rep?["First Person Body Model"]);
            if (m.Length > 0) fpBody = m;
        }
        catch (Exception e) { Console.WriteLine($"body: globals {e.Message}; using {fpBody}"); }
        var vm = new Vm { Key = "body:masterchief", ModelTag = fpBody, JmadTag = jmadTag };
        var jmad = dumper.Dump(ModelExport.FindTag(cache, "jmad", jmadTag));
        var nodeByName = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
        foreach (JsonObject n in (JsonArray)jmad["Skeleton Nodes"])
        {
            nodeByName[n["Name"].GetValue<string>()] = vm.Nodes.Count;
            vm.Nodes.Add(new Node { Name = n["Name"].GetValue<string>(), Parent = n["Parent Node Index"].GetValue<int>() });
        }
        weaponFunctions = new Dictionary<string, (string import, byte[] fn)>(StringComparer.OrdinalIgnoreCase);
        AddModel(vm, fpBody, nodeByName, false);
        AddModel(vm, thirdPerson, nodeByName, false, new HashSet<string> { "head" });
        foreach (JsonObject b in (JsonArray)jmad["Blend Screens"])
        {
            const float Rad = MathF.PI / 180f;
            vm.Screens.Add(new Screen
            {
                Label = b["Label"]?.GetValue<string>() ?? "",
                RYaw = F(b["Right Yaw Per Frame"]) * Rad, LYaw = F(b["Left Yaw Per Frame"]) * Rad,
                RCount = b["Right Frame Count"].GetValue<int>(), LCount = b["Left Frame Count"].GetValue<int>(),
                DPitch = F(b["Down Pitch Per Frame"]) * Rad, UPitch = F(b["Up Pitch Per Frame"]) * Rad,
                DCount = b["Down Pitch Frame Count"].GetValue<int>(), UCount = b["Up Pitch Frame Count"].GetValue<int>(),
            });
        }

        ReadActions(vm, jmad);
        var actions = new[] { "idle", "airborne", "land_soft", "land_hard", "move_front", "move_back", "move_left", "move_right", "turn_left", "turn_right" };
        var overlays = new[] { "aim_still_up", "aim_still_down", "aim_move_up", "aim_move_down" };
        bool Wanted(string path)
        {
            var parts = path.Split('/');
            if (parts.Length < 4 || !(parts[0] is "combat" or "crouch") || !BodyClasses.Contains(parts[1]) || parts[2] != "any") return false;
            var label = path[(path.IndexOf(':') + 1)..];
            return path.Contains("/actions:") ? actions.Contains(label) : overlays.Contains(label);
        }
        var keep = new HashSet<int>(vm.Actions.Where(a => Wanted(a.path)).Select(a => a.anim));
        BakeAnimations(vm, jmad, keep);
        // Only the actions the legs use.
        vm.Actions = vm.Actions.Where(a => Wanted(a.path)).ToList();
        Console.WriteLine($"body: {Path.GetFileName(fpBody)} on {Path.GetFileName(jmadTag)}'s skeleton, {vm.Markers.Count} markers, " +
                          $"{vm.Actions.Count} actions for {string.Join(", ", BodyClasses)}");
        return vm;
    }

    /// Chief's whole third-person body for the Halo death camera (user, 2026-10-24: "die a halo death
    /// (3rd person ragdoll death cam)"): his render model on his skeleton with the two death actions
    /// Halo 2 has for him, combat/any/any airborne_dead (falling) and landing_dead (hitting the ground).
    static Vm BuildDeathBody()
    {
        var hlmt = dumper.Dump(ModelExport.FindTag(cache, "hlmt", ChiefTag));
        string Ref(JsonNode n) { var v = n?.GetValue<string>() ?? ""; return v.Contains(':') ? v[(v.IndexOf(':') + 1)..] : v; }
        var thirdPerson = Ref(hlmt["Render Model"]);
        var jmadTag = Ref(hlmt["Animation"]);
        if (jmadTag.Length == 0) jmadTag = ChiefTag;
        var vm = new Vm { Key = "body:masterchief_death", ModelTag = thirdPerson, JmadTag = jmadTag };
        var jmad = dumper.Dump(ModelExport.FindTag(cache, "jmad", jmadTag));
        var nodeByName = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
        foreach (JsonObject n in (JsonArray)jmad["Skeleton Nodes"])
        {
            nodeByName[n["Name"].GetValue<string>()] = vm.Nodes.Count;
            vm.Nodes.Add(new Node { Name = n["Name"].GetValue<string>(), Parent = n["Parent Node Index"].GetValue<int>() });
        }
        weaponFunctions = new Dictionary<string, (string import, byte[] fn)>(StringComparer.OrdinalIgnoreCase);
        AddModel(vm, thirdPerson, nodeByName, false);
        ReadActions(vm, jmad);
        bool Wanted(string path) => path is "combat/any/any/actions:airborne_dead" or "combat/any/any/actions:landing_dead";
        var keep = new HashSet<int>(vm.Actions.Where(a => Wanted(a.path)).Select(a => a.anim));
        BakeAnimations(vm, jmad, keep);
        vm.Actions = vm.Actions.Where(a => Wanted(a.path)).ToList();
        Console.WriteLine($"death body: {Path.GetFileName(thirdPerson)} on {Path.GetFileName(jmadTag)}'s skeleton, {vm.Actions.Count} actions");
        return vm;
    }

    /// A whole third-person character idling and running with a rifle (pistol, unarmed): an invader
    /// drawn as Halo 2's Master Chief or Elite (the mod's invaders.rs; user, 2026-11-20: "halo ce, 2,
    /// 3, or reach spartans. randomize it", "maybe even a random elite here and there").
    static Vm BuildActorBody(string key, string hlmtTag)
    {
        var hlmt = dumper.Dump(ModelExport.FindTag(cache, "hlmt", hlmtTag));
        string Ref(JsonNode n) { var v = n?.GetValue<string>() ?? ""; return v.Contains(':') ? v[(v.IndexOf(':') + 1)..] : v; }
        var thirdPerson = Ref(hlmt["Render Model"]);
        var jmadTag = Ref(hlmt["Animation"]);
        if (jmadTag.Length == 0) jmadTag = hlmtTag;
        var vm = new Vm { Key = key, ModelTag = thirdPerson, JmadTag = jmadTag };
        var jmad = dumper.Dump(ModelExport.FindTag(cache, "jmad", jmadTag));
        var nodeByName = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
        foreach (JsonObject n in (JsonArray)jmad["Skeleton Nodes"])
        {
            nodeByName[n["Name"].GetValue<string>()] = vm.Nodes.Count;
            vm.Nodes.Add(new Node { Name = n["Name"].GetValue<string>(), Parent = n["Parent Node Index"].GetValue<int>() });
        }
        weaponFunctions = new Dictionary<string, (string import, byte[] fn)>(StringComparer.OrdinalIgnoreCase);
        // The Elite as its variants all are: no Honor Guard headdress (user, 2026-11-21: "some of the
        // invaders model was broken").
        skipRegions = key == "body:h2_elite" ? new HashSet<string> { "hg" } : null;
        try { AddModel(vm, thirdPerson, nodeByName, false); }
        finally { skipRegions = null; }
        ReadActions(vm, jmad);
        var acts = new[] { "idle", "move_front", "move_back", "move_left", "move_right", "airborne", "land_soft" };
        bool Wanted(string path)
        {
            if (ActorDeathWanted(path)) return true;
            var parts = path.Split('/');
            // Standing and crouched (a co-op partner crouching).
            if (parts.Length < 4 || !(parts[0] is "combat" or "crouch") || !(parts[1] is "rifle" or "pistol" or "unarmed") || parts[2] != "any" || !path.Contains("/actions:")) return false;
            return acts.Contains(path[(path.IndexOf(':') + 1)..]);
        }
        if (Environment.GetEnvironmentVariable("H2C_DEADDEBUG") == "1")
            foreach (var a in vm.Actions.Where(a => a.path.Contains("dead") || a.path.Contains("die") || a.path.Contains("death") || a.path.Contains("ping")).Select(a => a.path).Distinct().Take(60))
                Console.WriteLine($"  {key} has {a}");
        var keep = new HashSet<int>(vm.Actions.Where(a => Wanted(a.path)).Select(a => a.anim));
        BakeAnimations(vm, jmad, keep);
        vm.Actions = vm.Actions.Where(a => Wanted(a.path)).ToList();
        Console.WriteLine($"{key}: death: {string.Join(", ", vm.Actions.Where(a => ActorDeathWanted(a.path)).Select(a => a.path))}");
        return vm;
    }

    /// An invader's or partner's death animations (user, 2026-11-21: "death animation is wrong": the
    /// body had tipped over stiff in its standing pose): Halo's own airborne_dead (falling dead) and
    /// landing_dead (crumpling onto the ground), and Reach's falling-backward pair.
    public static bool ActorDeathWanted(string path)
    {
        var parts = path.Split('/');
        if (parts.Length < 4 || parts[0] != "combat" || !path.Contains("/actions:")) return false;
        // ODST's graph has only "landing_dead:var1".
        return path[(path.IndexOf(':') + 1)..] is "airborne_dead" or "landing_dead" or "airborne_dead_back" or "landing_dead_back" or "landing_dead:var1";
    }

    static void AddWorld(List<Vm> vms, string key, string hlmtTag)
    {
        try
        {
            var vm = BuildWorld(key, hlmtTag);
            vms.Add(vm);
            Console.WriteLine($"world model {key}: {vm.Nodes.Count} nodes, {vm.Meshes.Count} meshes " +
                              $"({vm.Meshes.Sum(m => m.V.Count)} verts), {vm.Mats.Count} materials, {vm.Markers.Count} markers");
        }
        catch (Exception e)
        {
            Console.WriteLine($"world model {key}: FAILED {e.GetType().Name}: {e.Message}");
        }
    }

    /// An object's render model in its bind pose, nodes = the render model's own bones (no animation).
    static Vm BuildWorld(string key, string hlmtTag)
    {
        var hlmt = dumper.Dump(ModelExport.FindTag(cache, "hlmt", hlmtTag));
        var mode = hlmt["Render Model"]?.GetValue<string>() ?? "";
        mode = mode.Contains(':') ? mode[(mode.IndexOf(':') + 1)..] : mode;
        if (mode.Length == 0) throw new InvalidDataException($"{hlmtTag} has no render model");
        return BuildRender(key, mode);
    }

    /// A Halo ring band, built here (Halo 2 has no full ring model, only cutscene paintings): unit
    /// radius around the Y axis, width 0.09 of the radius (Halo rings are 0.064; a little wider reads better),
    /// inner face textured with the given painting of the ring's surface, outer face and edges with the
    /// Forerunner metal. Spec: "ring:<surface bitmap>|<metal bitmap>".
    static Vm BuildRing(string key, string spec)
    {
        var parts = spec.Split('|');
        var vm = new Vm { Key = key, ModelTag = "procedural ring", JmadTag = "" };
        vm.Nodes.Add(new Node { Name = "ring", Parent = -1, Bound = true });
        var surface = new Mat { Name = "ring_surface", Diffuse = AddBitmap(parts[0]), Kind = 3, MeterValue = 0.18f, Emissive = new Vector3(0.95f) };
        var metal = new Mat { Name = "ring_metal", Diffuse = AddBitmap(parts.Length > 1 ? parts[1] : parts[0]), Kind = 3, MeterValue = 0.25f, Emissive = new Vector3(0.75f) };
        vm.Mats.Add(surface);
        vm.Mats.Add(metal);
        const int Segments = 720;
        const float Width = 0.09f, Wall = 0.012f, Repeat = 36f;
        var inner = new MeshOut { Name = "ring:inner", Mat = 0 };
        var outer = new MeshOut { Name = "ring:outer", Mat = 1 };
        var edges = new MeshOut { Name = "ring:edges", Mat = 1 };
        Vert V(Vector3 p, Vector3 n, Vector2 uv) => new Vert { P = p, N = n, UV = uv, W0 = 255 };
        for (int i = 0; i <= Segments; i++)
        {
            // Every other tile mirrored, so the painting's top and bottom edges always meet their twin.
            float a = i * MathF.Tau / Segments, along = i * Repeat / Segments;
            int tile = (int)MathF.Floor(along);
            float frac = along - tile;
            float v = tile % 2 == 0 ? frac : 1 - frac;
            if (i == Segments) v = (int)Repeat % 2 == 0 ? 0 : 1;
            var radial = new Vector3(MathF.Cos(a), 0, MathF.Sin(a));
            for (int side = 0; side < 2; side++)
            {
                float y = side == 0 ? -Width / 2 : Width / 2;
                // The painting runs lengthwise down the texture, edge to edge across it.
                inner.V.Add(V(radial + new Vector3(0, y, 0), -radial, new Vector2(side, v)));
                outer.V.Add(V(radial * (1 + Wall) + new Vector3(0, y, 0), radial, new Vector2(side, v)));
            }
            for (int side = 0; side < 2; side++)
            {
                float y = side == 0 ? -Width / 2 : Width / 2;
                var n = new Vector3(0, side == 0 ? -1 : 1, 0);
                edges.V.Add(V(radial + new Vector3(0, y, 0), n, new Vector2(0, v)));
                edges.V.Add(V(radial * (1 + Wall) + new Vector3(0, y, 0), n, new Vector2(0.15f, v)));
            }
        }
        for (int i = 0; i < Segments; i++)
        {
            uint a = (uint)(i * 2), b = a + 1, c = a + 2, d = a + 3;
            inner.I.AddRange(new[] { a, c, b, b, c, d });
            outer.I.AddRange(new[] { a, b, c, b, d, c });
            uint e = (uint)(i * 4);
            edges.I.AddRange(new[] { e, e + 1, e + 4, e + 1, e + 5, e + 4, e + 2, e + 6, e + 3, e + 3, e + 6, e + 7 });
        }
        vm.Meshes.AddRange(new[] { inner, outer, edges });
        return vm;
    }

    /// A glowing band standing on the ground: radius 1 wu around the up axis (z), `height` wu tall,
    /// seen from inside and out (both windings), an additive constant glow. Halo 4's Regeneration Field
    /// has no model of its own (only particle effects), so the mod draws its edge and pulses with this
    /// (user, 2026-11-27: "yes make the regen field ring").
    static Vm BuildGlowBand(string key, System.Numerics.Vector3 color, float strength, float height)
    {
        var vm = new Vm { Key = key, ModelTag = "procedural glow band", JmadTag = "" };
        vm.Nodes.Add(new Node { Name = "band", Parent = -1, Bound = true });
        vm.Mats.Add(new Mat
        {
            Name = "glow_band",
            Diffuse = AddBitmap(@"shaders\default_bitmaps\bitmaps\color_white"),
            Kind = 8,
            G3Mode = 4,
            G3Color = color,
            G3Strength = strength,
            G3Albedo = System.Numerics.Vector3.Zero,
            Alpha = 3,
        });
        const int Segments = 96;
        var band = new MeshOut { Name = "band", Mat = 0 };
        Vert V(Vector3 p, Vector3 n, Vector2 uv) => new Vert { P = p, N = n, UV = uv, W0 = 255 };
        for (int i = 0; i <= Segments; i++)
        {
            float a = i * MathF.Tau / Segments;
            var radial = new Vector3(MathF.Cos(a), MathF.Sin(a), 0);
            band.V.Add(V(radial, radial, new Vector2((float)i / Segments, 0)));
            band.V.Add(V(radial + new Vector3(0, 0, height), radial, new Vector2((float)i / Segments, 1)));
        }
        for (int i = 0; i < Segments; i++)
        {
            uint a = (uint)(i * 2), b = a + 1, c = a + 2, d = a + 3;
            band.I.AddRange(new[] { a, c, b, b, c, d });
            band.I.AddRange(new[] { a, b, c, b, d, c });
        }
        vm.Meshes.Add(band);
        Console.WriteLine($"glow band {key}: {band.V.Count} verts, colour {color} x {strength:0.00}, {height} wu tall");
        return vm;
    }

    /// A render model (mode tag) in its bind pose.
    static Vm BuildRender(string key, string mode)
    {
        var vm = new Vm { Key = key, ModelTag = mode, JmadTag = "" };
        var item = ModelExport.FindTag(cache, modelClass, mode);
        if (!ContentFactory.TryGetGeometryContent(item, out var provider))
            throw new InvalidOperationException($"no geometry provider for {item.TagName}");
        var model = provider.GetContent().EnumerateModels().First();
        var nodeByName = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
        foreach (var b in model.Bones)
        {
            nodeByName[b.Name] = vm.Nodes.Count;
            vm.Nodes.Add(new Node { Name = b.Name, Parent = b.ParentIndex });
        }
        AddModel(vm, mode, nodeByName, false);
        return vm;
    }

    /// `markersOnly`: add just these markers of the model (no meshes, materials or textures).
    /// Region -> permutation to draw (a model variant's choice, e.g. Noble Six = the Spartan model's
    /// "default" variant); null: each region's first. With a choice, regions it leaves out aren't drawn
    /// (the first ones made a mix of Noble Team: Kat's arm, Emile's decals, Carter's helmet parts).
    static Dictionary<string, string> permutationChoice;

    /// Regions left out when there's no variant choice (Halo 2's Elite: "hg", the Honor Guard's
    /// headdress, which every variant of its model turns off; drawn, it stood up as big white blades).
    static HashSet<string> skipRegions;

    static T PickPermutation<T>(string region, IEnumerable<T> perms, Func<T, string> name) where T : class
    {
        if (skipRegions != null && skipRegions.Contains(region)) return null;
        if (permutationChoice == null) return perms.FirstOrDefault();
        return permutationChoice.TryGetValue(region, out var p) && p != null ? perms.FirstOrDefault(x => name(x) == p) : null;
    }

    /// A model (hlmt) variant's region -> permutation choice, or null when it has no such variant.
    static Dictionary<string, string> VariantChoice(string hlmtTag, string variant)
    {
        var hl = dumper.Dump(ModelExport.FindTag(cache, "hlmt", hlmtTag));
        var v = (hl["Variants"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault(x => x["Name"]?.ToString() == variant);
        if (v == null) return null;
        var choice = new Dictionary<string, string>();
        foreach (var r in (v["Regions"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
        {
            var region = (r["Region Name"] ?? r["Name"])?.ToString();
            var perm = (r["Permutations"] as JsonArray)?.OfType<JsonObject>().Select(p => (p["Permutation Name"] ?? p["Name"])?.ToString()).FirstOrDefault();
            if (region != null) choice[region] = perm;
        }
        return choice;
    }

    static void AddModel(Vm vm, string tagName, Dictionary<string, int> nodeByName, bool isArms, HashSet<string> markersOnly = null)
    {
        var item = ModelExport.FindTag(cache, modelClass, tagName);
        if (!ContentFactory.TryGetGeometryContent(item, out var provider))
            throw new InvalidOperationException($"no geometry provider for {item.TagName}");
        var scene = provider.GetContent();
        var model = scene.EnumerateModels().First();
        // Rigid sections ride their own "Rigid Node Index" (a render model node). Reclaimer reports the
        // node map's local index (0) instead, so the energy sword's blade rode the handle, not its
        // "blades" node (which the draw animation scales, and the mod hides until the blade lights).
        int[] rigidNodes = null;
        try
        {
            var sections = (dumper.Dump(item)["Sections"] as JsonArray)?.OfType<JsonObject>().ToList();
            if (sections != null && sections.Count == model.Meshes.Count)
                rigidNodes = sections.Select(x => (x["Geometry Classification"]?.GetValue<string>() ?? "").StartsWith("Rigid") ? x["Rigid Node Index"]?.GetValue<int>() ?? -1 : -1).ToArray();
        }
        catch (Exception e) { Console.WriteLine($"  {tagName}: sections not read ({e.Message})"); }

        // Bones: bind pose (model space) and their graph nodes.
        var world = new Matrix4x4[model.Bones.Count];
        var boneNode = new int[model.Bones.Count];
        for (int i = 0; i < model.Bones.Count; i++)
        {
            var b = model.Bones[i];
            world[i] = b.ParentIndex >= 0 ? b.LocalTransform * world[b.ParentIndex] : b.LocalTransform;
            int ni = -1;
            for (int k = i; k >= 0 && ni < 0; k = model.Bones[k].ParentIndex)
                if (nodeByName.TryGetValue(model.Bones[k].Name, out var found)) ni = found;
            if (ni < 0)
            {
                Console.WriteLine($"  {vm.Key}: bone {b.Name} of {Path.GetFileName(tagName)} has no graph node; using node 0");
                ni = 0;
            }
            boneNode[i] = ni;
            var node = vm.Nodes[ni];
            if (!node.Bound && nodeByName.ContainsKey(b.Name))
            {
                Matrix4x4.Decompose(b.LocalTransform, out var s, out var r, out var t);
                node.R = r; node.T = t; node.S = (s.X + s.Y + s.Z) / 3f;
                node.InvBind = Matrix4x4.Invert(world[i], out var inv) ? inv : Matrix4x4.Identity;
                node.Bound = true;
            }
        }

        // Markers, relative to their bone's graph node.
        void AddMarkers(HashSet<string> only)
        {
            foreach (var mk in model.Markers)
            {
                if (only != null && !only.Contains(mk.Name)) continue;
                foreach (var inst in mk.Instances)
                {
                    int bone = inst.BoneIndex >= 0 && inst.BoneIndex < model.Bones.Count ? inst.BoneIndex : 0;
                    // Express the marker in the graph node's frame (the node may be an ancestor of the bone).
                    var local = Matrix4x4.CreateFromQuaternion(inst.Rotation) * Matrix4x4.CreateTranslation(inst.Position);
                    var inModel = local * world[bone];
                    var node = vm.Nodes[boneNode[bone]];
                    var rel = inModel * node.InvBind;
                    Matrix4x4.Decompose(rel, out _, out var r, out var t);
                    vm.Markers.Add(new MarkerOut { Name = mk.Name, Node = boneNode[bone], P = t, R = r });
                }
            }
        }
        if (markersOnly != null)
        {
            AddMarkers(markersOnly);
            return;
        }

        // Materials (Reclaimer keeps each one's shader tag name in its custom properties).
        var matIndex = new Dictionary<int, int>();
        // Halo CE: one entry per shader block entry, kept apart even when two share a shader (the
        // Assault Rifle's "numbers" twice: the ones and the tens digit). Reclaimer's own list merges
        // them by tag id.
        var matByRef = new Dictionary<Material, int>(ReferenceEqualityComparer.Instance);
        var sceneMats = modelClass == "mod2"
            ? model.Meshes.Where(me => me != null).SelectMany(me => me.Segments).Select(s => s.Material).Where(x => x != null)
                .Distinct(ReferenceEqualityComparer.Instance).Cast<Material>().ToList()
            : scene.EnumerateMaterials().ToList();
        if (gen3Models)
        {
            // Halo 3 models carry many permutations and LODs: only the materials of the meshes drawn
            // (each region's first permutation), so their large textures aren't all converted.
            var used = model.Regions.Select(r => PickPermutation(r.Name, r.Permutations, p => p.Name)).Where(p => p != null)
                .SelectMany(p => p.MeshIndices).Select(i => model.Meshes.ElementAtOrDefault(i)).Where(me => me != null)
                .SelectMany(me => me.Segments).Select(s => s.Material).Where(x => x != null).Select(x => x.Id).ToHashSet();
            sceneMats = sceneMats.Where(m => used.Contains(m.Id)).ToList();
        }
        foreach (var m in sceneMats)
        {
            var mat = new Mat { Name = m.Name ?? $"mat{m.Id}" };
            var am = (m.AlphaMode ?? "").ToLowerInvariant();
            mat.Alpha = am.Contains("clip") ? (byte)1 : am.Contains("blend") || am.Contains("multipl") ? (byte)2 : am.Contains("add") ? (byte)3 : (byte)0;
            var ceMasks = new List<TextureMapping>();
            if (Environment.GetEnvironmentVariable("VM_DEBUG_ARMS") != null)
                Console.WriteLine($"  material {mat.Name}: " + string.Join(", ", m.TextureMappings.Where(t => t.Texture != null).Select(t => $"{t.Usage}={t.Texture.Name}")));
            bool h4 = cache.Metadata.Engine == Reclaimer.Blam.Common.BlamEngine.Halo4;
            bool h4NoColour = false;
            Reclaimer.Geometry.Texture h4Control = null;
            foreach (var tm in m.TextureMappings)
            {
                if (tm.Texture == null) continue;
                if (Environment.GetEnvironmentVariable("H2C_TEXDEBUG") == "1") Console.WriteLine($"  tex {m.Name}: {tm.Usage} {tm.Texture.Name} mask {tm.ChannelMask}");
                // Halo 4: a control map (gloss, specular... in its channels) and a tint mask (where the
                // armour colours go: red / green / blue) are never colour, though the library files them
                // as diffuse (the techsuit came out red and blue).
                if (h4 && tm.Usage == "diffuse")
                {
                    var bn = (tm.Texture.Name ?? "").ToLowerInvariant();
                    if (bn.EndsWith("_control") || bn.Contains("_control_") || bn.EndsWith("_tint") || bn.Contains("tint_map"))
                    {
                        h4NoColour = true;
                        if (bn.EndsWith("_control")) h4Control ??= tm.Texture;
                        continue;
                    }
                }
                // Halo 4's placeholder maps (a 1 x 1 white self-illumination on its displays): the
                // renderer added it, drawing the Target Designator's green screen white (user,
                // 2026-11-13: "target designator has white screen").
                if (h4 && tm.Usage is "self_illumination" or "self_illum" && (tm.Texture.Name ?? "").Contains("default_bitmaps", StringComparison.OrdinalIgnoreCase))
                    continue;
                // Halo CE: one channel of the multipurpose map each; separated by CeMaterialMasks.
                if (modelClass == "mod2" && tm.ChannelMask != Reclaimer.Geometry.ChannelMask.Default &&
                    tm.Usage is TextureUsage.SelfIllumination or TextureUsage.ColorChange or TextureUsage.Specular or TextureUsage.Other)
                {
                    ceMasks.Add(tm);
                    continue;
                }
                switch (tm.Usage)
                {
                    case "diffuse" when mat.Diffuse < 0: mat.Diffuse = AddTexture(tm.Texture); mat.DiffuseTiling = tm.Tiling; break;
                    case "color_change" when mat.ColorChange < 0:
                        mat.ColorChange = AddTexture(tm.Texture);
                        if (Environment.GetEnvironmentVariable("H2C_TEXDEBUG") == "1" && mat.ColorChange >= 0)
                        {
                            var px = textures[mat.ColorChange].Mips[0];
                            double[] sum = new double[4];
                            for (int i = 0; i < px.Length; i += 4) for (int k = 0; k < 4; k++) sum[k] += px[i + k];
                            int n = Math.Max(1, px.Length / 4);
                            Console.WriteLine($"  cc {tm.Texture.Name}: {textures[mat.ColorChange].W}x{textures[mat.ColorChange].H} mean R {sum[0] / n:0} G {sum[1] / n:0} B {sum[2] / n:0} A {sum[3] / n:0}");
                        }
                        break;
                    case "self_illumination" or "self_illum" when mat.SelfIllum < 0: mat.SelfIllum = AddTexture(tm.Texture); break;
                    case "transparency" when mat.Diffuse < 0 && mat.Transparency < 0: mat.Transparency = AddTexture(tm.Texture); break;
                    case "normal" when mat.Normal < 0: mat.Normal = AddTexture(tm.Texture); break;
                    case "diffuse_detail" when mat.Detail < 0: mat.Detail = AddTexture(tm.Texture); mat.DetailTiling = tm.Tiling; break;
                }
            }
            matIndex[m.Id] = vm.Mats.Count;
            matByRef[m] = vm.Mats.Count;
            vm.Mats.Add(mat);
            if (modelClass == "mod2" && m.CustomProperties.TryGetValue("shader_class", out var scObj) && scObj is string sc && sc is not ("soso" or "senv"))
            {
                CeTransparent(mat, m, sc);
                continue;
            }
            if (ceMasks.Count > 0)
            {
                mat.Shader = m.CustomProperties.TryGetValue("tag_name", out var ceSrc) ? ceSrc as string : null;
                CeMaterialMasks(mat, ceMasks, mat.Shader);
                continue;
            }
            if (h4)
            {
                // Halo 4: materials (mat) instead of render_method shaders. A material without a colour
                // map (the techsuit: its shader colours it from the control map) takes its albedo tint, or
                // a dark suit grey.
                mat.Shader = m.CustomProperties.TryGetValue("tag_name", out var h4s) ? h4s as string : null;
                if (H4Counter(mat)) continue;
                // The Energy Sword's blade (srf_energy_sword: plasma noise, a mask and a pale blue ramp,
                // additive): Reclaimer gave it the handle's colour map, a faint grey smear (2026-11-11).
                // Drawn as the gen-3 glow: Halo 4's cloud noise x a plasma blue, added.
                try
                {
                    if (!string.IsNullOrEmpty(mat.Shader)
                        && (dumper.Dump(ModelExport.FindTag(cache, "mat ", mat.Shader))?["Material Shader"]?.ToString() ?? "").Contains("srf_energy_sword"))
                    {
                        mat.Diffuse = AddBitmap(@"shaders\default_bitmaps\bitmaps\clouds_a");
                        mat.Kind = 8;
                        mat.G3Mode = 4;
                        mat.G3Color = new Vector3(0.3f, 0.55f, 1f);
                        mat.G3Strength = 1.1f;
                        mat.Alpha = 3;
                        Console.WriteLine($"  {mat.Name}: energy sword blade (blue plasma glow)");
                        continue;
                    }
                }
                catch (Exception e) { Console.WriteLine($"  {mat.Name}: blade shader not read ({e.Message})"); }
                // Constant glows (srf_constant / srf_char_constant without a texture of their own: the
                // Forerunner light strips of the Domain Terminal, fore_full_cover_glow): the material's
                // colour (float constant 0: rgb, intensity in d), unlit. Without this they drew as
                // plain grey (user, 2026-11-11: "terminals are untextured").
                try
                {
                    if (mat.Diffuse < 0 && !string.IsNullOrEmpty(mat.Shader)
                        && dumper.Dump(ModelExport.FindTag(cache, "mat ", mat.Shader)) is JsonObject cj
                        && (cj["Material Shader"]?.ToString() ?? "") is var csh && (csh.Contains("srf_constant") || csh.Contains("srf_char_constant"))
                        && cj["Postprocess Definition"] is JsonArray cpp
                        && cpp.OfType<JsonObject>().FirstOrDefault()?["Float Constants"] is JsonArray cfs
                        && cfs.OfType<JsonObject>().FirstOrDefault() is JsonObject cc0)
                    {
                        static float C(JsonNode n) => n != null && float.TryParse(n.ToString(), System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out var f) ? f : 0;
                        var col = new Vector3(C(cc0["Constant a"]), C(cc0["Constant b"]), C(cc0["Constant c"]));
                        float top = Math.Max(col.X, Math.Max(col.Y, col.Z));
                        if (top > 0.01f)
                        {
                            mat.Diffuse = AddBitmap(@"shaders\default_bitmaps\bitmaps\color_white");
                            mat.Kind = 8;
                            mat.G3Mode = 4;
                            mat.G3Color = col / top;
                            mat.G3Strength = Math.Max(1f, Gen3Strength(C(cc0["Constant d"])));
                            mat.G3Albedo = Vector3.Zero;
                            Console.WriteLine($"  {mat.Name}: constant glow {mat.G3Color} x {mat.G3Strength:0.00}");
                            continue;
                        }
                    }
                    // A coloured constant WITH a texture (the Carbine's green holographic sight,
                    // base_gradient 0.09 1 0 x 10): its texture in that colour, unlit, blended as the
                    // material says. Drawn as a lit texture it was a white blob on the gun (user,
                    // 2026-11-13: "the gun textures arent right"). White ones (screens) stay as they were.
                    if (mat.Diffuse >= 0 && !string.IsNullOrEmpty(mat.Shader)
                        && dumper.Dump(ModelExport.FindTag(cache, "mat ", mat.Shader)) is JsonObject tj
                        && Path.GetFileName((tj["Material Shader"]?.ToString() ?? "").Replace((char)92, '/')) is var tsh
                        && tj["Postprocess Definition"] is JsonArray tpp
                        && tpp.OfType<JsonObject>().FirstOrDefault()?["Float Constants"] is JsonArray tfs
                        && tfs.OfType<JsonObject>().FirstOrDefault() is JsonObject tc0)
                    {
                        var cs = tfs.OfType<JsonObject>().Select(c => new Vector4(Cf(c["Constant a"]), Cf(c["Constant b"]), Cf(c["Constant c"]), Cf(c["Constant d"]))).ToList();
                        static float Top(Vector4 v) => Math.Max(v.X, Math.Max(v.Y, v.Z));
                        static bool Saturated(Vector4 v) => Top(v) > 0.05f && Top(v) - Math.Min(v.X, Math.Min(v.Y, v.Z)) > 0.2f;
                        var blend = tj["Alpha Blend Mode"]?.ToString() ?? "";
                        Vector4? glow = null;
                        string why = "";
                        // Constants (srf_constant, _illumscroll, _scope; not the meters): unlit, the texture
                        // in their colour (the first constant, or the second when the first is black), or in
                        // its own colours when that is white (the AR's counter plate, the BR's top display).
                        if (tsh is "srf_constant" or "srf_char_constant" or "srf_constant_illumscroll" or "srf_constant_scope")
                        {
                            var c = Top(cs[0]) > 0.05f ? cs[0] : cs.Count > 1 && Top(cs[1]) > 0.05f ? cs[1] : new Vector4(1, 1, 1, 1);
                            glow = c;
                            why = "unlit constant";
                            // A blank first map (the engine's 1 x 1 white) with the picture in the second
                            // sampler (the AR's compass arrow): that picture. The blank one drew the
                            // compass as a white square on the ammo counter.
                            static bool Blank(TextureMapping t) => (t.Texture?.Name ?? "").Contains("default_bitmaps", StringComparison.OrdinalIgnoreCase);
                            if (m.TextureMappings.FirstOrDefault(t => t.Usage == "diffuse") is { } d0 && Blank(d0)
                                && m.TextureMappings.FirstOrDefault(t => t.Usage is "self_illumination" or "self_illum" && t.Texture != null && !Blank(t)) is { } pic)
                            {
                                mat.Diffuse = AddTexture(pic.Texture);
                                why = "unlit constant (second map)";
                            }
                        }
                        // Self-lit Blinn parts: a glow mesh (its first constant a saturated colour: the
                        // Light Rifle's and Boltshot's orange strips; user, 2026-11-13: "light rifle doesnt
                        // have its orange glow"), or a display seen through its transparency (the BR's blue
                        // rear sight: "battle rifle needs blue in its scope").
                        else if (tsh.Contains("selfillum") && Saturated(cs[0]))
                        {
                            glow = new Vector4(cs[0].X, cs[0].Y, cs[0].Z, Math.Max(cs[0].W, cs.Count > 6 ? cs[6].X : 0));
                            why = "self-lit glow";
                        }
                        else if (tsh.Contains("selfillum") && m.TextureMappings.Any(t => t.Usage == "transparency") && Top(cs[0]) > 0.9f)
                        {
                            glow = new Vector4(1, 1, 1, Math.Max(1, cs[0].W));
                            why = "self-lit display";
                        }
                        if (glow is Vector4 g)
                        {
                            float top = Math.Max(0.001f, Top(g));
                            mat.Kind = 8;
                            mat.G3Mode = 4;
                            mat.G3Color = new Vector3(g.X, g.Y, g.Z) / top;
                            mat.G3Strength = Math.Max(1f, Gen3Strength(g.W));
                            mat.G3Albedo = Vector3.Zero;
                            mat.SelfIllum = -1;
                            if (blend.Contains("Add", StringComparison.OrdinalIgnoreCase)) mat.Alpha = 3;
                            else if (blend.Contains("Blend", StringComparison.OrdinalIgnoreCase) && mat.Alpha == 0) mat.Alpha = 2;
                            // The map's transform (scale u, v, offset u, v): the Scattershot's energy bar
                            // shows its gradient's lit half at u x 0.5 + 1.5 (viewmodel.rs adds the offset
                            // for Halo 4's glows).
                            if (tpp.OfType<JsonObject>().FirstOrDefault()?["Texture Constants"] is JsonArray ttc
                                && ttc.OfType<JsonObject>().FirstOrDefault() is JsonObject t0)
                            {
                                float ou = Cf(t0["Constant c"]), ov = Cf(t0["Constant d"]);
                                ou -= MathF.Floor(ou); ov -= MathF.Floor(ov);
                                if (ou != 0 || ov != 0) mat.G3Xform = new Vector4(Cf(t0["Constant a"]), Cf(t0["Constant b"]), ou, ov);
                            }
                            Console.WriteLine($"  {mat.Name}: {why} {mat.G3Color} x {mat.G3Strength:0.00} ({tsh}, {blend}){(mat.G3Xform.Z != 0 || mat.G3Xform.W != 0 ? $" offset {mat.G3Xform.Z} {mat.G3Xform.W}, tiling {mat.DiffuseTiling}" : "")}");
                            continue;
                        }
                    }
                }
                catch (Exception e) { Console.WriteLine($"  {mat.Name}: constant material not read ({e.Message})"); }
                if (mat.Diffuse < 0 && h4NoColour)
                {
                    // The techsuit's colour comes from its control map's masks: a dark suit grey (its
                    // white tint drew white gloves once its hands showed, 2026-11-11). Others: the
                    // material's first float constant when it is a colour (the Binary Rifle's metal
                    // 0.62 grey), else the albedo tint, else the suit grey.
                    var suit = new Vector3(0.09f, 0.09f, 0.1f);
                    var tint = m.Tints.FirstOrDefault(t => t.Usage == TintUsage.Albedo);
                    Vector3? fc0 = null;
                    try
                    {
                        if (!string.IsNullOrEmpty(mat.Shader)
                            && dumper.Dump(ModelExport.FindTag(cache, "mat ", mat.Shader))?["Postprocess Definition"] is JsonArray ppd
                            && ppd.OfType<JsonObject>().FirstOrDefault()?["Float Constants"] is JsonArray fcs
                            && fcs.OfType<JsonObject>().FirstOrDefault() is JsonObject c0)
                        {
                            static float P(JsonNode n) => n != null && float.TryParse(n.ToString(), System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out var f) ? f : 0;
                            var v = new Vector3(P(c0["Constant a"]), P(c0["Constant b"]), P(c0["Constant c"]));
                            if (v.X >= 0 && v.Y >= 0 && v.Z >= 0 && Math.Max(v.X, Math.Max(v.Y, v.Z)) < 0.99f && v.Length() > 0.01f) fc0 = v;
                        }
                    }
                    catch (Exception e) { Console.WriteLine($"  {mat.Name}: material constants not read ({e.Message})"); }
                    mat.G3Albedo = (mat.Name ?? "").Contains("techsuit", StringComparison.OrdinalIgnoreCase) ? suit
                        : fc0 ?? (tint != null ? new Vector3(tint.Color.R / 255f, tint.Color.G / 255f, tint.Color.B / 255f) : suit);
                    // The gen-3 kind, glow off: the renderer applies the albedo tint only there.
                    mat.Kind = 8;
                    mat.G3Mode = 0;
                    string shaderType = "";
                    try { shaderType = dumper.Dump(ModelExport.FindTag(cache, "mat ", mat.Shader))?["Material Shader"]?.ToString() ?? ""; } catch { }
                    // Forerunner metal (srf_char_forerunner_*: the Binary Rifle, Boltshot, Suppressor...):
                    // its detail is all in the control map. Baked into a colour texture (user, 2026-11-11:
                    // "halo 4s binary rifle is a great example of untextured").
                    // Self-lit parts (srf_char_blinn_selfillum: the Suppressor's and Incineration Cannon's
                    // glows): the glow where the control map's green is, in the material's glow colour
                    // (its brightest saturated float constant, intensity in d). They drew flat white.
                    if (h4Control != null && shaderType.Contains("selfillum", StringComparison.OrdinalIgnoreCase)
                        && H4GlowColour(mat.Shader) is var (gcol, gint) && gint > 0)
                    {
                        var mask = BakeControlGlowMask(h4Control);
                        if (mask >= 0)
                        {
                            mat.Diffuse = mask;
                            mat.G3Mode = 4;
                            mat.G3Color = gcol;
                            mat.G3Strength = Math.Max(1f, Gen3Strength(gint));
                            mat.G3Albedo = new Vector3(0.22f);
                        }
                    }
                    else if (h4Control != null && shaderType.Contains("forerunner", StringComparison.OrdinalIgnoreCase))
                    {
                        var baked = BakeForerunnerAlbedo(h4Control, mat.G3Albedo);
                        if (baked >= 0)
                        {
                            mat.Diffuse = baked;
                            mat.G3Albedo = Vector3.One;
                        }
                    }
                    Console.WriteLine($"  h4 {mat.Name}: no colour map ({Path.GetFileName(shaderType.Replace((char)92, '/'))}): " +
                                      (mat.G3Mode == 4 ? $"glow {mat.G3Color} x {mat.G3Strength:0.00} where its control map is green"
                                       : mat.Diffuse >= 0 ? "colour baked from its control map" : $"flat {mat.G3Albedo}"));
                }
                // Normal map, control map and reflection cube for the surface shading (H4Surface.cs).
                H4Surface(mat, m);
                continue;
            }
            if (gen3Models)
            {
                // Halo 3 / ODST / Reach render_method shaders, decoded from their compiled data.
                mat.Shader = m.CustomProperties.TryGetValue("tag_name", out var g3) ? g3 as string : null;
                try { Gen3Material(mat, m); }
                catch (Exception e) { Console.WriteLine($"  gen3 {mat.Name}: shader not decoded ({e.GetType().Name}: {e.Message})"); }
                continue;
            }
            SpecialShader(mat, m.CustomProperties.TryGetValue("tag_name", out var src) ? src as string : null);
            AnimatedShader(vm, mat);
            H2IllumTint(mat);
        }

        // Meshes (first permutation of every region, or the variant's choice).
        foreach (var region in model.Regions)
        {
            var perm = PickPermutation(region.Name, region.Permutations, p => p.Name);
            if (isArms && Environment.GetEnvironmentVariable("VM_DEBUG_ARMS") != null)
                Console.WriteLine($"  arms region {region.Name}: {region.Permutations.Count} permutations, picked {perm?.Name ?? "none"}, meshes " +
                                  string.Join(",", perm?.MeshIndices.Select(i => $"{i}:{model.Meshes.ElementAtOrDefault(i)?.VertexCount ?? -1}") ?? Array.Empty<string>()));
            if (perm == null) continue;
            var permX = perm.GetFinalTransform();
            foreach (var mi in perm.MeshIndices)
            {
                var mesh = model.Meshes.ElementAtOrDefault(mi);
                if (mesh == null || mesh.VertexCount == 0) continue;
                var posX = mesh.PositionBounds.CreateExpansionMatrix();
                var texX = mesh.TextureBounds.CreateExpansionMatrix();
                var pos = mesh.GetPositions().Select(v => Vector3.Transform(Vector3.Transform(v, posX), permX)).ToList();
                var nrm = mesh.GetNormals()?.Select(n => Vector3.Normalize(Vector3.TransformNormal(n, permX))).ToList();
                var uv = mesh.GetTexCoords()?.Select(t => Vector2.Transform(t, texX)).ToList();
                var bi = mesh.GetBlendIndices()?.ToList();
                var bw = mesh.GetBlendWeights()?.ToList();
                bool rigid = mesh.BoneIndex is byte rb && rb < byte.MaxValue || bi == null;
                int rigidBone = mesh.BoneIndex is byte rb2 && rb2 < model.Bones.Count ? rb2 : 0;
                if (rigid && rigidNodes != null && mi < rigidNodes.Length && rigidNodes[mi] >= 0 && rigidNodes[mi] < model.Bones.Count && rigidNodes[mi] != rigidBone)
                {
                    Console.WriteLine($"  {vm.Key}: mesh {mi} ({region.Name}) rides node {model.Bones[rigidNodes[mi]].Name} (its section's rigid node; was {model.Bones[rigidBone].Name})");
                    rigidBone = rigidNodes[mi];
                }
                // Energy Sword blades on the blade node: Reach's came out on b_handle (its sections'
                // rigid node isn't read for Reach), so the mod couldn't hide the blade until it lights
                // (user, 2026-11-06: "halo reach sword doesnt flash before showing").
                if (region.Name == "blade")
                {
                    int bladeBone = model.Bones.ToList().FindIndex(bn => bn.Name is "b_blades" or "blades");
                    if (bladeBone >= 0 && (bladeBone != rigidBone || !rigid))
                    {
                        Console.WriteLine($"  {vm.Key}: mesh {mi} (blade) rides node {model.Bones[bladeBone].Name} (was {model.Bones[rigidBone].Name}{(rigid ? "" : ", skinned")})");
                        rigid = true;
                        rigidBone = bladeBone;
                    }
                }
                byte rigidNode = (byte)boneNode[rigidBone];
                bool implied = mesh.Flags.HasFlag(MeshFlags.UseImpliedBlendWeights) || mesh.VertexBuffer.HasImpliedBlendWeights;
                if (Environment.GetEnvironmentVariable("H2VM_DEBUG_MESH") == "1")
                    Console.WriteLine($"  mesh {mi} ({region.Name}): bone {mesh.BoneIndex?.ToString() ?? "none"}, blend indices {(bi == null ? "none" : string.Join(",", bi.Select(x => x.ToString()).Distinct().Take(20)))} weights {(bw == null ? "none" : string.Join(",", bw.Select(x => x.ToString()).Distinct().Take(6)))}, weights {(bw == null ? "none" : "yes")}, implied {implied}, flags {mesh.Flags}, rigid {rigid}");

                var verts = new List<Vert>(pos.Count);
                for (int v = 0; v < pos.Count; v++)
                {
                    var vert = new Vert { P = pos[v], N = nrm != null ? nrm[v] : Vector3.UnitZ, UV = uv != null ? uv[v] : default };
                    if (rigid)
                    {
                        vert.J0 = rigidNode; vert.W0 = 255;
                    }
                    else
                    {
                        var idx = bi[v];
                        var w = bw != null ? bw[v] : new Vector4(1, 0, 0, 0);
                        if (implied) w = new Vector4(w.X, w.Y, w.Z, Math.Max(0, 1 - w.X - w.Y - w.Z));
                        var sum = w.X + w.Y + w.Z + w.W;
                        w = sum > 1e-6f ? w / sum : new Vector4(1, 0, 0, 0);
                        byte J(float f) => (byte)boneNode[Math.Clamp((int)MathF.Round(f), 0, model.Bones.Count - 1)];
                        vert.J0 = J(idx.X); vert.J1 = J(idx.Y); vert.J2 = J(idx.Z); vert.J3 = J(idx.W);
                        // Quantize the weights to bytes that sum to exactly 255.
                        int w1 = (int)MathF.Round(w.Y * 255), w2 = (int)MathF.Round(w.Z * 255), w3 = (int)MathF.Round(w.W * 255);
                        int w0 = Math.Max(0, 255 - w1 - w2 - w3);
                        vert.W0 = (byte)w0; vert.W1 = (byte)w1; vert.W2 = (byte)w2; vert.W3 = (byte)w3;
                    }
                    verts.Add(vert);
                }

                foreach (var seg in mesh.Segments)
                {
                    var tri = mesh.GetTriangleIndicies(seg).ToList();
                    int mat = seg.Material == null ? -1
                        : modelClass == "mod2" ? (matByRef.TryGetValue(seg.Material, out var mr) ? mr : -1)
                        : matIndex.TryGetValue(seg.Material.Id, out var m) ? m : -1;
                    if (mat < 0) continue;
                    var outMesh = new MeshOut { Name = $"{(isArms ? "arms" : "weapon")}:{region.Name}:{mi}:{vm.Mats[mat].Name}", Mat = mat };
                    if (Environment.GetEnvironmentVariable("H2VM_DEBUG_MESH") == "1")
                        Console.WriteLine($"  mesh {outMesh.Name}: {tri.Count / 3} tris, material kind {vm.Mats[mat].Kind} alpha {vm.Mats[mat].Alpha}");
                    var remap = new Dictionary<int, uint>();
                    for (int t = 0; t + 2 < tri.Count; t += 3)
                    {
                        int a = tri[t], b = tri[t + 1], c = tri[t + 2];
                        if (a == b || b == c || a == c) continue;
                        foreach (var k in new[] { a, b, c })
                        {
                            if (!remap.TryGetValue(k, out var ni))
                            {
                                ni = (uint)outMesh.V.Count;
                                remap[k] = ni;
                                outMesh.V.Add(verts[k]);
                            }
                            outMesh.I.Add(ni);
                        }
                    }
                    if (outMesh.I.Count > 0) vm.Meshes.Add(outMesh);
                }
            }
        }

        AddMarkers(null);
    }


    /// Halo 2's single-colour glow templates (tex_bump_illum, tex_bump_illum_bloom) tint a grey glow
    /// map by the shader's first colour property (the Fuel Rod's ammo rods: flak_cannon_illum x
    /// (0.25, 1, 0.25) green; added raw they drew grey, user 2026-10-30). Becomes a kind-8 glow
    /// (glow map x colour, read at the diffuse tiling).
    static void H2IllumTint(Mat mat)
    {
        if (mat.Kind != 0 || string.IsNullOrEmpty(mat.Shader)) return;
        JsonObject shad;
        try { shad = dumper.Dump(ModelExport.FindTag(cache, "shad", mat.Shader)); }
        catch { return; }
        var template = shad["Template"]?.GetValue<string>() ?? "";
        var name = template[(template.LastIndexOf((char)92) + 1)..];
        if (name is not ("tex_bump_illum" or "tex_bump_illum_bloom")) return;
        Console.WriteLine($"  illum shader {mat.Name} ({name}): glow map {(mat.SelfIllum >= 0 ? "mapped" : "not mapped")}");
        var pp = (shad["Postprocess Definition"] as JsonArray)?.FirstOrDefault() as JsonObject;
        if ((pp?["Color Properties"] as JsonArray)?.FirstOrDefault() is not JsonObject cp || cp["Color"] is not JsonArray c || c.Count < 3) return;
        var tint = new Vector3(Fl(c[0]), Fl(c[1]), Fl(c[2]));
        if (tint == Vector3.Zero) return;
        if (mat.SelfIllum < 0)
        {
            // Reclaimer leaves these glow maps out: the template's second bitmap property (after the
            // base map) indexes the postprocess bitmaps.
            var bitmaps = (pp["Bitmaps"] as JsonArray ?? new JsonArray())
                .Select(b => (b as JsonObject)?["Bitmap Group"]?.GetValue<string>() ?? "")
                .Select(b => b.Contains(':') ? b[(b.IndexOf(':') + 1)..] : b).ToList();
            var props = (pp["Bitmap Properties"] as JsonArray ?? new JsonArray()).OfType<JsonObject>()
                .Select(o => o["Bitmap Index"]?.GetValue<int>() ?? -1).ToList();
            int bi = props.Count > 1 ? props[1] : -1;
            var glow = bi >= 0 && bi < bitmaps.Count ? bitmaps[bi] : bitmaps.FirstOrDefault(b => b.Contains("illum"));
            if (string.IsNullOrEmpty(glow)) return;
            try { mat.SelfIllum = AddBitmap(glow); }
            catch (Exception e) { Console.WriteLine($"  illum {mat.Name}: {glow}: {e.Message}"); return; }
            if (mat.SelfIllum < 0) return;
        }
        mat.Kind = 8;
        mat.G3Mode = 1;
        mat.G3Color = tint;
        mat.G3Strength = 1;
        mat.G3Xform = new Vector4(mat.DiffuseTiling.X, mat.DiffuseTiling.Y, 0, 0);
        Console.WriteLine($"  illum tint {mat.Name} ({name}): {tint}");
    }

    /// Halo 2 transparent shaders Reclaimer does not map (plasma blades, needles, plasma currents):
    /// read the shader's cached bitmaps and colours and turn them into an additive glow material.
    static void SpecialShader(Mat mat, string shaderTag)
    {
        mat.Shader = shaderTag;
        if (mat.Diffuse >= 0 || string.IsNullOrEmpty(shaderTag)) return;
        JsonObject shad;
        try { shad = dumper.Dump(ModelExport.FindTag(cache, "shad", shaderTag)); }
        catch (Exception e) { Console.WriteLine($"  shader {shaderTag}: {e.Message}"); return; }
        var template = shad["Template"]?.GetValue<string>() ?? "";
        mat.Template = template[(template.LastIndexOf((char)92) + 1)..];
        var pp = (shad["Postprocess Definition"] as JsonArray)?.FirstOrDefault() as JsonObject;
        var bitmaps = ((pp?["Bitmaps"] as JsonArray) ?? new JsonArray())
            .Select(b => (b as JsonObject)?["Bitmap Group"]?.GetValue<string>() ?? "")
            .Select(b => b.Contains(':') ? b[(b.IndexOf(':') + 1)..] : b).Where(b => b.Length > 0).ToList();
        var colours = ((pp?["Pixel Constants"] as JsonArray) ?? new JsonArray())
            .Select(c => (c as JsonObject)?["Color"]?.GetValue<string>() ?? "#00000000")
            .Select(c => Convert.ToUInt32(c.TrimStart('#'), 16))
            .Select(v => new Vector3(((v >> 16) & 255) / 255f, ((v >> 8) & 255) / 255f, (v & 255) / 255f)).ToList();
        var brightest = colours.OrderByDescending(c => c.X + c.Y + c.Z).FirstOrDefault();

        string pick = null;
        if (mat.Template.StartsWith("plasma"))
            pick = bitmaps.FirstOrDefault(b => b.EndsWith("_mask")) ?? bitmaps.FirstOrDefault(b => !b.StartsWith("shaders\\"));
        if (pick != null)
        {
            mat.Diffuse = AddBitmap(pick);
            // The plasma's own colour is the first constant; the brightest is its highlight. The
            // brightest alone drew the Beam Rifle's crystal battery near white (user, 2026-10-30:
            // "Beam Rifle's 3 crystals under the gun not purple": #CB6FEA plasma, #F8CCFD highlight).
            // (plasma_alpha only: the sword blade's plasma_mask_offset stays its bright cyan.)
            var first = mat.Template.StartsWith("plasma_alpha") ? colours.FirstOrDefault(c => c.LengthSquared() > 0.01f) : Vector3.Zero;
            mat.Emissive = first.LengthSquared() > 0 ? first * 0.7f + brightest * 0.3f
                : brightest.LengthSquared() > 0 ? brightest : new Vector3(0.5f, 0.8f, 1f);
            mat.Alpha = 3;
        }
        else if (mat.Transparency >= 0)
        {
            // Glowing parts (needles, displays) add light; painted decals blend over the model.
            mat.Diffuse = mat.Transparency;
            bool glows = mat.Name.Contains("luminous") || mat.Name.Contains("ammo") || mat.Template.StartsWith("meter")
                         || mat.Template.Contains("illum");
            mat.Emissive = glows ? Vector3.One : Vector3.Zero;
            // The Beam Rifle's crystals (the Needler's dark purple needle texture on small shapes
            // over the grey gun) only tinted it grey-pink at 1x (user, 2026-10-30: "crystals under
            // the gun not purple"): they glow brighter, as the needles do in the open.
            if (glows && mat.Name.Contains("ammo") && mat.Template.StartsWith("one_alpha")) mat.Emissive = new Vector3(2.5f);
            mat.Alpha = glows ? (byte)3 : (byte)2;
        }
        Console.WriteLine($"  special shader {mat.Name}: {mat.Template}, glow ({mat.Emissive.X:F2}, {mat.Emissive.Y:F2}, {mat.Emissive.Z:F2}), texture {(mat.Diffuse >= 0 ? textures[mat.Diffuse].Name : "none")}");
    }

    // ------------------------------------------------------------------ muzzle flashes

    /// One first-person muzzle flash particle of a weapon's firing effect.
    sealed class Flash
    {
        public string Marker;
        public int Texture = -1;
        /// 0 screen facing, 1 parallel to the marker's direction.
        public byte Billboard;
        public float Size, Life;
        /// The particle tag's scale over the particle's life (start, end), times Size.
        public float ScaleStart = 1, ScaleEnd = 1;
        public Vector3 Tint = Vector3.One;
        /// Per sprite: u0, u1, v0, v1 (texture units), registration point (relative to the sprite's corner).
        public List<(Vector4 rect, Vector2 reg)> Sprites = new();
        public int TexW = 1, TexH = 1;
        /// World effects ("fx:" viewmodels): how the particles are emitted (Effects.cs).
        public Emitter Emit;
        /// Projectile visuals ("pfx:" viewmodels, ProjectileFx.cs): a contrail or a light volume.
        public Contrail Trail;
        public LightVolume Volume;
    }

    /// The first-person flash particles of the weapon's first barrel's firing effect: the effect's
    /// particle systems at a marker, in first-person (or both) camera mode, whose particle tag is a
    /// muzzle flash. Emitter properties: count, lifespan, velocity, angular velocity, size, tint;
    /// the particle tag's third property is its scale.
    static void ReadFlashes(Vm vm, JsonObject weap)
    {
        string Ref(JsonNode n) { var s = n?.GetValue<string>() ?? ""; return s.Contains(':') ? s[(s.IndexOf(':') + 1)..] : s; }
        byte[] Blob(JsonNode n) { var f = (n as JsonObject)?["file"]?.GetValue<string>(); return f != null && dumper.Blobs.TryGetValue(f, out var b) ? b : null; }
        var barrel = (weap["Barrels"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault();
        var effectTag = Ref((barrel?["Firing Effects"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault()?["Firing Effect"]);
        // No barrel (the energy sword): its ready effect instead, the plasma flash the blade lights
        // with (blade_activate_fp at the blade_activate marker); the mod fires it at ignition.
        bool ready = effectTag.Length == 0;
        if (ready) effectTag = Ref(weap["Ready Effect"]);
        if (effectTag.Length == 0) return;
        JsonObject effe;
        try { effe = dumper.Dump(ModelExport.FindTag(cache, "effe", effectTag)); }
        catch (Exception e) { Console.WriteLine($"  {vm.Key}: firing effect {effectTag}: {e.Message}"); return; }
        var locations = (effe["Locations"] as JsonArray ?? new JsonArray()).OfType<JsonObject>().Select(l => l["Marker Name"]?.GetValue<string>() ?? "").ToList();
        // Particles attached to the gun (local coordinates) that first person shows; flashes first.
        int Priority(string n) => n.Contains("flash") || n.Contains("muzzle") || n.Contains("burst") || n.Contains("flare") ? 0 : 1;
        var systems = (effe["Events"] as JsonArray ?? new JsonArray()).OfType<JsonObject>()
            // (The ready effect's flash is delayed 0.5 s, to the wrist flick; the mod times it.)
            .Where(e => ready || (e["Delay Bounds"] as JsonArray)?.FirstOrDefault()?.GetValue<double>() is null or < 0.02)
            .SelectMany(e => (e["Particle Systems"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
            .Where(ps => !(ps["Camera Mode"]?.GetValue<string>() ?? "").Contains("Third Person")
                         && (ps["Coordinate System"]?.GetValue<string>() ?? "").StartsWith("Local"))
            .Select(ps => (ps, name: Ref(ps["Particle"])[(Ref(ps["Particle"]).LastIndexOf((char)92) + 1)..]))
            .Where(x => !x.name.Contains("trail") && !x.name.Contains("arc"))
            .OrderBy(x => Priority(x.name))
            .Take(4).ToList();
        foreach (var (ps, name) in systems)
        {
            var prtTag = Ref(ps["Particle"]);
            int loc = ps["Location Index"]?.GetValue<int>() ?? 0;
            var emitter = (ps["Emitters"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault();
            if (emitter == null || loc < 0 || loc >= locations.Count) continue;
            JsonObject prt;
            try { prt = dumper.Dump(ModelExport.FindTag(cache, "prt3", prtTag)); }
            catch (Exception e) { Console.WriteLine($"  {vm.Key}: particle {prtTag}: {e.Message}"); continue; }
            var bitmapTag = Ref((prt["Shader Parameters"] as JsonArray)?.OfType<JsonObject>().Select(p => p["Bitmap"]).FirstOrDefault(b => !string.IsNullOrEmpty(b?.GetValue<string>())));
            if (bitmapTag.Length == 0) continue;
            var f = new Flash
            {
                Marker = locations[loc],
                Billboard = (byte)(EnumValue(prt["Particle Billboard Style"]) == 0 ? 0 : 1),
                Life = Math.Clamp(EvalFunction(Blob(emitter["Function #2"]), 0.5f).X, 0.03f, 0.3f),
            };
            if (Blob(prt["Function #3"]) is byte[] sf && sf.Length >= 20)
            {
                // Scale over the particle's age (Halo's flashes grow as they fade).
                f.ScaleStart = EvalFunction(sf, 0).X;
                f.ScaleEnd = EvalFunction(sf, 1).X;
                if (Math.Max(Math.Abs(f.ScaleStart), Math.Abs(f.ScaleEnd)) < 1e-4) f.ScaleStart = f.ScaleEnd = 1;
            }
            f.Size = EvalFunction(Blob(emitter["Function #5"]), 0.5f).X;
            if (Blob(emitter["Function #6"]) is byte[] tf && tf.Length >= 20 && (tf[1] & 0x30) != 0)
            {
                Vector3 C(int i) { uint v = BitConverter.ToUInt32(tf, 4 + i * 4); return new Vector3(((v >> 16) & 255) / 255f, ((v >> 8) & 255) / 255f, (v & 255) / 255f); }
                f.Tint = Vector3.Lerp(C(0), C(3), Math.Clamp(EvalFunction(tf.Take(4).Concat(new byte[16]).Concat(tf.Skip(20)).ToArray(), 1).X, 0, 1));
                if (f.Tint.LengthSquared() < 0.01f) f.Tint = Vector3.One;
            }
            // Sprites of the sequences the particle picks from.
            var item = ModelExport.FindTag(cache, "bitm", bitmapTag);
            var bitmap = item.ReadMetadata<Reclaimer.Blam.Halo2.BitmapTag>();
            f.Texture = AddBitmap(bitmapTag);
            if (f.Texture >= 0) { f.TexW = textures[f.Texture].W; f.TexH = textures[f.Texture].H; }
            int first = prt["First Sequence Index"]?.GetValue<int>() ?? 0, count = prt["Sequence Count"]?.GetValue<int>() ?? 0;
            for (int si = first; si < first + Math.Max(count, 1) && si < bitmap.Sequences.Count; si++)
                foreach (var sp in bitmap.Sequences[si].Sprites.Where(s => s.SubmapIndex == 0))
                    f.Sprites.Add((new Vector4(sp.Left, sp.Right, sp.Top, sp.Bottom), new Vector2(sp.RegPoint.X, sp.RegPoint.Y)));
            if (f.Sprites.Count == 0) f.Sprites.Add((new Vector4(0, 1, 0, 1), new Vector2(0.5f, 0.5f)));
            vm.Flashes.Add(f);
            Console.WriteLine($"  {vm.Key}: muzzle flash {name} at {f.Marker}: size {f.Size:F3} wu x {f.ScaleStart:F2}..{f.ScaleEnd:F2}, life {f.Life:F2} s, {(f.Billboard == 0 ? "screen facing" : "along the barrel")}, {f.Sprites.Count} sprites, tint {f.Tint}");
        }
    }

    // ------------------------------------------------------------------ animated shaders

    /// Gun state the renderer supplies per hand (pack codes).
    /// Gun state codes the mod supplies (vmdata.rs INPUT_*); Age, Compass and Charge are Halo CE's.
    enum Input : byte { None = 0, Ammo = 1, Heat = 2, Ones = 3, Tens = 4, Hundreds = 5, Age = 6, Compass = 7, Charge = 8, Time = 9 }

    static Input InputCode(string name) => name switch
    {
        "primary_ammunition" => Input.Ammo,
        "heat" => Input.Heat,
        "primary_ammunition_ones" => Input.Ones,
        "primary_ammunition_tens" => Input.Tens,
        "primary_ammunition_hundreds" => Input.Hundreds,
        _ => Input.None,
    };

    /// Samples per baked function, over input 0..1.
    const int TableSize = 33;

    /// Shader overlays that read the gun's state: ammo digit counters (Battle Rifle) and Halo 2's meter
    /// shader (plasma heat gauges, Carbine ammo display). The meter layout comes from the compiled pixel
    /// shader of shaders\shader_passes\transparent\meter_active_camo:
    ///   on = map.a >= c1.w;  rgb = map.rgb * (on ? c4.rgb : c3.rgb);  a = mask.a * (on ? c4.a : c3.a)
    /// and the template's remapping codes (component kind << 5 | register; kind 3 = w, 4 = xyz):
    /// 97 = c1.w, 131 = c3.rgb, 99 = c3.w, 132 = c4.rgb, 100 = c4.w, filled from the shader's five pixel
    /// constants in that order. Block index data packs the start in the low 9 bits and the count above.
    static void AnimatedShader(Vm vm, Mat mat)
    {
        if (string.IsNullOrEmpty(mat.Shader)) return;
        JsonObject shad;
        try { shad = dumper.Dump(ModelExport.FindTag(cache, "shad", mat.Shader)); }
        catch { return; }
        var pp = (shad["Postprocess Definition"] as JsonArray)?.FirstOrDefault() as JsonObject;
        if (pp == null) return;
        var template = shad["Template"]?.GetValue<string>() ?? "";
        template = template[(template.LastIndexOf((char)92) + 1)..];

        List<JsonObject> Block(string name) => (pp[name] as JsonArray ?? new JsonArray()).OfType<JsonObject>().ToList();
        var overlays = Block("Overlays");
        var overlayRefs = Block("Overlay References");
        var animParams = Block("Animated Parameters");
        (string input, byte[] fn)? Param(int i)
        {
            if (i < 0 || i >= animParams.Count) return null;
            int packed = animParams[i]["Overlay References Block Index Data"].GetValue<int>();
            int start = packed & 511, count = packed >> 9;
            if (count < 1 || start >= overlayRefs.Count) return null;
            int oi = overlayRefs[start]["Overlay Index"].GetValue<int>();
            if (oi < 0 || oi >= overlays.Count) return null;
            var o = overlays[oi];
            var file = (o["Function"] as JsonObject)?["file"]?.GetValue<string>();
            return (o["Input Name"]?.GetValue<string>() ?? "", file != null && dumper.Blobs.TryGetValue(file, out var b) ? b : null);
        }
        var paramRefs = Block("Animated Parameter References")
            .Select(r => (code: r["Unknown"].GetValue<int>(), param: r["Parameter Index"].GetValue<int>())).ToList();
        var bitmaps = Block("Bitmaps").Select(b => b["Bitmap Group"]?.GetValue<string>() ?? "")
            .Select(b => b.Contains(':') ? b[(b.IndexOf(':') + 1)..] : b).ToList();
        var consts = Block("Pixel Constants")
            .Select(c => Convert.ToUInt32((c["Color"]?.GetValue<string>() ?? "#00000000").TrimStart('#'), 16))
            .Select(v => new Vector4(((v >> 16) & 255) / 255f, ((v >> 8) & 255) / 255f, (v & 255) / 255f, (v >> 24) / 255f)).ToList();

        // Digit counters: a bitmap whose frame follows an ammo digit (frame = digit).
        foreach (var bp in Block("Bitmap Properties"))
        {
            int bi = bp["Bitmap Index"].GetValue<int>(), ap = bp["Animated Parameter Index"].GetValue<int>();
            var p = Param(ap);
            if (p == null || bi < 0 || bi >= bitmaps.Count || bitmaps[bi].Length == 0) continue;
            var input = InputCode(p.Value.input);
            if (input is not (Input.Ones or Input.Tens or Input.Hundreds)) continue;
            mat.Kind = 1;
            mat.DigitInput = (byte)input;
            mat.Frames = AddBitmapFrames(bitmaps[bi]);
            mat.Diffuse = mat.Frames.FirstOrDefault(-1);
            mat.Emissive = consts.Count > 0 ? new Vector3(consts[0].X, consts[0].Y, consts[0].Z) : Vector3.One;
            mat.Alpha = 0;
            Console.WriteLine($"  digit counter {mat.Name}: {p.Value.input}, {mat.Frames.Count} frames of {bitmaps[bi]}, colour {mat.Emissive}");
            return;
        }

        // The Sniper Rifle's rear screen (template "scope"): a picture of the scope view, self-lit.
        if (template == "scope")
        {
            var view = bitmaps.LastOrDefault(b => b.Length > 0 && !b.Contains("color_black") && !b.Contains("default_"));
            if (view != null)
            {
                mat.Diffuse = AddBitmap(view);
                mat.Kind = 3;
                mat.MeterValue = 0;
                mat.Emissive = new Vector3(0.9f);
                mat.Alpha = 0;
                Console.WriteLine($"  scope screen {mat.Name}: {view}");
            }
            return;
        }
        // Scope lenses (environment-mapped glass): their reflection is all they show.
        if (template.Contains("env") && mat.Name.Contains("lens"))
        {
            var cube = bitmaps.FirstOrDefault(b => b.Contains("cubemap") || b.Contains("reflection"));
            if (cube != null)
            {
                mat.EnvMap = AddBitmap(cube);
                mat.Kind = 4;
                Vector3 Rgb(Vector4 c) => new(c.X, c.Y, c.Z);
                // The perpendicular (face-on) and parallel (grazing) tints: the first coloured
                // constant and the one after it. Project Cartographer's maps list them first; MCC's
                // Halo 2 maps put a white constant in front (battle_rifle_lens: FFFFFF, 0A17FF blue,
                // C2EB00 yellow-green), and taking the first two drew the lens white with blue edges
                // (user, 2026-11-21: "the scope is grey instead of blue").
                float Sat(Vector4 c) => MathF.Max(c.X, MathF.Max(c.Y, c.Z)) - MathF.Min(c.X, MathF.Min(c.Y, c.Z));
                int first = consts.FindIndex(c => Sat(c) > 0.25f);
                if (first < 0) first = 0;
                mat.EnvPerp = consts.Count > first ? Rgb(consts[first]) : new Vector3(0.05f, 0.1f, 1f);
                mat.EnvParallel = consts.Count > first + 1 ? Rgb(consts[first + 1]) : new Vector3(0.75f, 0.9f, 0.3f);
                Console.WriteLine($"  lens {mat.Name}: reflection {cube}, tints {mat.EnvPerp} / {mat.EnvParallel}");
            }
            return;
        }

        if (template == "meter_active_camo" && bitmaps.Count >= 2 && consts.Count >= 5)
        {
            mat.Kind = 2;
            mat.Diffuse = AddBitmap(bitmaps[0]);
            mat.Mask = AddBitmap(bitmaps[1]);
            mat.Alpha = 2;
            mat.Emissive = Vector3.Zero;
            mat.MeterValue = consts[0].W;
            mat.Below = new Vector4(consts[1].X, consts[1].Y, consts[1].Z, consts[2].W);
            mat.Above = new Vector4(consts[3].X, consts[3].Y, consts[3].Z, consts[4].W);
            foreach (var (code, param) in paramRefs)
            {
                byte target = code switch { 97 => 0, 131 => 1, 99 => 2, 132 => 3, 100 => 4, _ => 255 };
                var p = Param(param);
                if (target == 255 || p == null || p.Value.fn == null) continue;
                if (p.Value.input is "one" or "zero")
                {
                    // Halo's constant inputs: bake the value into the constant.
                    var c = EvalFunction(p.Value.fn, p.Value.input == "one" ? 1 : 0);
                    switch (target)
                    {
                        case 0: mat.MeterValue = c.X; break;
                        case 1: mat.Below = new Vector4(c.X, c.Y, c.Z, mat.Below.W); break;
                        case 2: mat.Below.W = c.X; break;
                        case 3: mat.Above = new Vector4(c.X, c.Y, c.Z, mat.Above.W); break;
                        case 4: mat.Above.W = c.X; break;
                    }
                    Console.WriteLine($"  meter {mat.Name}: target {target} = {c} (constant input {p.Value.input})");
                    continue;
                }
                var (input, chain) = ResolveInput(p.Value.input);
                if (input == Input.None)
                {
                    Console.WriteLine($"  meter {mat.Name}: input {p.Value.input} is not supplied by the mod; left constant");
                    continue;
                }
                var table = new Vector4[TableSize];
                for (int i = 0; i < TableSize; i++)
                {
                    float x = i / (float)(TableSize - 1);
                    foreach (var f in chain) x = EvalFunction(f, x).X;
                    table[i] = EvalFunction(p.Value.fn, x);
                }
                mat.Animated.Add((target, (byte)input, table));
            }
            Console.WriteLine($"  meter {mat.Name}: value {mat.MeterValue:F3}, below {mat.Below}, above {mat.Above}; " +
                              string.Join("; ", mat.Animated.Select(a => $"target {a.target} <- input {a.input}: {a.table[0]} .. {a.table[TableSize / 2]} .. {a.table[^1]}")));
        }
        else if (overlays.Any(o => (o["Input Name"]?.GetValue<string>() ?? "").Length > 0))
            Console.WriteLine($"  animated shader {mat.Name} ({template}) not handled; inputs " +
                              string.Join(", ", overlays.Select(o => o["Input Name"]?.GetValue<string>()).Where(n => !string.IsNullOrEmpty(n)).Distinct()));
    }

    /// Follows the weapon's object functions (export -> import) down to an input the mod supplies.
    /// The returned chain is in evaluation order (innermost first).
    static (Input input, List<byte[]> chain) ResolveInput(string name)
    {
        var chain = new List<byte[]>();
        for (int depth = 0; depth < 4; depth++)
        {
            var code = InputCode(name);
            if (code != Input.None) { chain.Reverse(); return (code, chain); }
            if (!weaponFunctions.TryGetValue(name, out var f)) break;
            chain.Add(f.fn);
            name = f.import;
        }
        return (Input.None, chain);
    }

    /// Halo 2 function data (shader overlays, object functions). 20-byte header: u8 type, u8 flags
    /// (0x20 = colour output), 2 bytes, then f32 min and max (or four ARGB colours for colour output);
    /// then the curve: type 0 identity, 1 constant, 2 transition, 5 linear key (4 points), 7 spline
    /// (4 points, then cubic coefficients a3..a0). Ranged functions use their first curve. Returns the
    /// scalar in X, or a colour in XYZ (alpha in W).
    static Vector4 EvalFunction(byte[] f, float x)
    {
        if (f == null || f.Length < 20) return new Vector4(x, 0, 0, 0);
        x = Math.Clamp(x, 0, 1);
        float t = f[0] switch
        {
            0 => x,
            1 => f.Length >= 24 ? BitConverter.ToSingle(f, 20) : 1,
            2 => Transition(f.Length > 20 ? f[20] : 0, x),
            5 when f.Length >= 52 => LinearKey(f, 20, x),
            7 when f.Length >= 68 => Cubic(f, 52, x),
            _ => x,
        };
        if ((f[1] & 0x20) != 0)
        {
            Vector4 C(int i)
            {
                uint v = BitConverter.ToUInt32(f, 4 + i * 4);
                return new Vector4(((v >> 16) & 255) / 255f, ((v >> 8) & 255) / 255f, (v & 255) / 255f, (v >> 24) / 255f);
            }
            var cs = new[] { C(0), C(1), C(2), C(3) };
            t = Math.Clamp(t, 0, 1);
            // Two-colour gradients keep their colours in the first and last slots.
            if (cs[1] == Vector4.Zero && cs[2] == Vector4.Zero) return Vector4.Lerp(cs[0], cs[3], t);
            float s = t * 3; int k = Math.Min(2, (int)s);
            return Vector4.Lerp(cs[k], cs[k + 1], s - k);
        }
        float min = BitConverter.ToSingle(f, 4), max = BitConverter.ToSingle(f, 8);
        return new Vector4(min + (max - min) * t, 0, 0, 0);
    }

    static float Transition(int fn, float x) => fn switch
    {
        1 => 1 - (1 - x) * (1 - x),               // early
        2 => 1 - MathF.Pow(1 - x, 4),             // very early
        3 => x * x,                               // late
        4 => MathF.Pow(x, 4),                     // very late
        5 => (1 - MathF.Cos(MathF.PI * x)) / 2,   // cosine
        6 => 1,
        7 => 0,
        _ => x,                                   // linear
    };

    static float LinearKey(byte[] f, int o, float x)
    {
        var px = new float[4]; var py = new float[4];
        for (int i = 0; i < 4; i++) { px[i] = BitConverter.ToSingle(f, o + i * 8); py[i] = BitConverter.ToSingle(f, o + i * 8 + 4); }
        if (x <= px[0]) return py[0];
        for (int i = 0; i < 3; i++)
            if (x <= px[i + 1])
            {
                float w = px[i + 1] - px[i];
                return w > 1e-6f ? py[i] + (py[i + 1] - py[i]) * (x - px[i]) / w : py[i + 1];
            }
        return py[3];
    }

    static float Cubic(byte[] f, int o, float x)
    {
        float a3 = BitConverter.ToSingle(f, o), a2 = BitConverter.ToSingle(f, o + 4), a1 = BitConverter.ToSingle(f, o + 8), a0 = BitConverter.ToSingle(f, o + 12);
        return ((a3 * x + a2) * x + a1) * x + a0;
    }

    /// Adds every bitmap of a bitmap tag (animation frames) as textures.
    /// Halo 4's on-gun ammo counters (the Assault Rifle's "ones" / "tens"): an srf_constant material
    /// whose digit sheet is paged by a Frame Index function of primary_ammunition_ones / _tens, in its
    /// colour (float constant 1: rgb, intensity). Drawn as the mod's digit counter; without this the
    /// display showed the sheet's first frame, "00".
    static bool H4Counter(Mat mat)
    {
        if (string.IsNullOrEmpty(mat.Shader)) return false;
        JsonObject j;
        try { j = dumper.Dump(ModelExport.FindTag(cache, "mat ", mat.Shader)); } catch { return false; }
        var pp = (j?["Postprocess Definition"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault();
        var fn = (pp?["Functions"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault(f => (f["Type"]?.ToString() ?? "").StartsWith("Frame Index"));
        if (fn == null) return false;
        var input = Gen3Input(fn["Input Name"]?.ToString() ?? "");
        if (input is not (Input.Ones or Input.Tens or Input.Hundreds)) return false;
        var tex = (pp["Textures"] as JsonArray)?.OfType<JsonObject>().Select(t => TagOf(t["Bitmap Reference"]))
            .FirstOrDefault(b => b.Length > 0 && !b.Contains("default_bitmaps"));
        if (tex == null) return false;
        // Halo 4's digit sheets hold the digit in alpha over a flat colour; the mod's counters draw
        // the colour, added (Halo 3's: light digits on black). Baked: colour x alpha, opaque.
        var (count, dds) = BitmapFrames(tex);
        if (count < 2) return false;
        var frames = new List<int>();
        for (int i = 0; i < count; i++)
        {
            var key = $"{tex}#h4digit{i}";
            if (texIndex.TryGetValue(key, out var have)) { frames.Add(have); continue; }
            var (w, h, rgba) = DecodeDds(dds(i));
            for (int k = 0; k < rgba.Length; k += 4)
            {
                int a = rgba[k + 3];
                rgba[k] = (byte)(rgba[k] * a / 255);
                rgba[k + 1] = (byte)(rgba[k + 1] * a / 255);
                rgba[k + 2] = (byte)(rgba[k + 2] * a / 255);
                rgba[k + 3] = 255;
            }
            frames.Add(AddRgba(key, w, h, rgba));
        }
        var fc = (pp["Float Constants"] as JsonArray)?.OfType<JsonObject>().ToList() ?? new List<JsonObject>();
        float F(JsonObject c, string k) => float.TryParse(c?[k]?.ToString(), System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out var v) ? v : 1f;
        // The colour: the most saturated non-black constant (the Assault Rifle's is the second, after a
        // white one; the Battle Rifle's the first), its intensity in d.
        float Sat(JsonObject c) { float r = F(c, "Constant a"), g = F(c, "Constant b"), bl = F(c, "Constant c"); float mx = MathF.Max(r, MathF.Max(g, bl)), mn = MathF.Min(r, MathF.Min(g, bl)); return mx <= 0.01f ? -1 : (mx - mn) / mx; }
        var cc = fc.Where(c => Sat(c) >= 0).OrderByDescending(Sat).FirstOrDefault();
        mat.Frames = frames;
        mat.Diffuse = frames[0];
        mat.SelfIllum = -1;
        mat.Emissive = new Vector3(F(cc, "Constant a"), F(cc, "Constant b"), F(cc, "Constant c")) * Gen3Strength(F(cc, "Constant d"));
        mat.Kind = 1;
        mat.DigitInput = (byte)input;
        mat.Alpha = 3;
        Console.WriteLine($"  h4 {mat.Name}: digit counter <- {fn["Input Name"]} ({frames.Count} frames of {tex}), glow {mat.Emissive}");
        return true;
    }

    /// Halo 4's Forerunner metal (srf_char_forerunner_*) has no colour map: its shader shades a flat
    /// colour (float constant 0) with the control map. Red holds the surface's light and dark detail
    /// (bright panels, dark grooves), blue the polished silver panels, green the small glowing bits.
    /// Baked: colour x (0.3 + 0.7 red + 0.15 blue), plus the green bits a little brighter.
    static int BakeForerunnerAlbedo(Reclaimer.Geometry.Texture control, Vector3 color)
    {
        var key = (control.Name ?? $"tex{control.Id}") + "#forerunner_albedo";
        if (texIndex.TryGetValue(key, out var have)) return have;
        try
        {
            var (w, h, rgba) = DecodeDds(control.GetDds());
            while ((w > MaxGen3Texture || h > MaxGen3Texture) && w > 1 && h > 1)
                (w, h, rgba) = HalveRgba(w, h, rgba);
            var o = new byte[rgba.Length];
            for (int i = 0; i < rgba.Length; i += 4)
            {
                float r = rgba[i] / 255f, g = rgba[i + 1] / 255f, b = rgba[i + 2] / 255f;
                float shade = 0.3f + 0.7f * r + 0.15f * b;
                float glow = MathF.Max(0, g - 0.6f) * 1.5f;
                o[i] = (byte)Math.Clamp((color.X * shade + glow) * 255f, 0, 255);
                o[i + 1] = (byte)Math.Clamp((color.Y * shade + glow) * 255f, 0, 255);
                o[i + 2] = (byte)Math.Clamp((color.Z * shade + glow) * 255f, 0, 255);
                o[i + 3] = 255;
            }
            return AddRgba(key, w, h, o);
        }
        catch (Exception e)
        {
            Console.WriteLine($"  texture {key}: {e.GetType().Name}: {e.Message}");
            texIndex[key] = -1;
            return -1;
        }
    }

    /// A Halo 4 material's glow colour: its most saturated float constant with an intensity (d > 1),
    /// normalised to its brightest channel, and that intensity.
    static (Vector3, float) H4GlowColour(string shader)
    {
        try
        {
            var fcs = (dumper.Dump(ModelExport.FindTag(cache, "mat ", shader))?["Postprocess Definition"] as JsonArray)?
                .OfType<JsonObject>().FirstOrDefault()?["Float Constants"] as JsonArray;
            if (fcs == null) return (Vector3.Zero, 0);
            static float P(JsonNode n) => n != null && float.TryParse(n.ToString(), System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out var f) ? f : 0;
            (Vector3 c, float d, float sat) best = (Vector3.Zero, 0, -1);
            foreach (var c in fcs.OfType<JsonObject>())
            {
                var v = new Vector3(P(c["Constant a"]), P(c["Constant b"]), P(c["Constant c"]));
                float d = P(c["Constant d"]), mx = MathF.Max(v.X, MathF.Max(v.Y, v.Z)), mn = MathF.Min(v.X, MathF.Min(v.Y, v.Z));
                if (d <= 1 || mx <= 0.01f) continue;
                float sat = (mx - mn) / mx;
                if (sat > best.sat) best = (v / mx, d, sat);
            }
            return (best.c, best.d);
        }
        catch { return (Vector3.Zero, 0); }
    }

    /// The glow mask of a Halo 4 control map (its green channel), as a grey texture.
    static int BakeControlGlowMask(Reclaimer.Geometry.Texture control)
    {
        var key = (control.Name ?? $"tex{control.Id}") + "#glow_mask";
        if (texIndex.TryGetValue(key, out var have)) return have;
        try
        {
            var (w, h, rgba) = DecodeDds(control.GetDds());
            while ((w > MaxGen3Texture || h > MaxGen3Texture) && w > 1 && h > 1)
                (w, h, rgba) = HalveRgba(w, h, rgba);
            var o = new byte[rgba.Length];
            for (int i = 0; i < rgba.Length; i += 4)
            {
                byte v = (byte)Math.Clamp((rgba[i + 1] / 255f - 0.08f) * 1.4f * 255f, 0, 255);
                o[i] = o[i + 1] = o[i + 2] = v;
                o[i + 3] = 255;
            }
            return AddRgba(key, w, h, o);
        }
        catch (Exception e)
        {
            Console.WriteLine($"  texture {key}: {e.GetType().Name}: {e.Message}");
            texIndex[key] = -1;
            return -1;
        }
    }

    static List<int> AddBitmapFrames(string bitmapTag)
    {
        // Gen-3 bitmaps share file names across guns (numbers_plate, display_plate): key them by path.
        var name = gen3Models ? bitmapTag : Path.GetFileName(bitmapTag.Replace((char)92, '/'));
        var (count, dds) = BitmapFrames(bitmapTag);
        var frames = new List<int>();
        for (int i = 0; i < count; i++)
        {
            var key = $"{name}#{i}";
            frames.Add(texIndex.TryGetValue(key, out var have) ? have : AddDds(key, dds(i)));
        }
        return frames;
    }

    /// Adds a bitmap tag (first submap) as a texture.
    static int AddBitmap(string bitmapTag)
    {
        var name = gen3Models ? bitmapTag : Path.GetFileName(bitmapTag.Replace((char)92, '/'));
        if (texIndex.TryGetValue(name, out var have)) return have;
        return AddDds(name, BitmapFrames(bitmapTag).dds(0));
    }

    /// A bitmap tag's submap count and reader, Halo 2's or (CE models, "mod2") Halo CE's layout.
    static (int count, Func<int, Reclaimer.Drawing.DdsImage> dds) BitmapFrames(string bitmapTag)
    {
        var item = ModelExport.FindTag(cache, "bitm", bitmapTag);
        if (modelClass == "mod2")
        {
            var b1 = item.ReadMetadata<Reclaimer.Blam.Halo1.BitmapTag>();
            return (b1.Bitmaps.Count, b1.ToDds);
        }
        if (gen3Models && cache.Metadata.Engine == Reclaimer.Blam.Common.BlamEngine.HaloReach)
        {
            var br = item.ReadMetadata<Reclaimer.Blam.HaloReach.BitmapTag>();
            return (br.Bitmaps.Count, br.ToDds);
        }
        if (gen3Models && cache.Metadata.Engine == Reclaimer.Blam.Common.BlamEngine.Halo4)
        {
            var b4 = item.ReadMetadata<Reclaimer.Blam.Halo4.BitmapTag>();
            return (b4.Bitmaps.Count, b4.ToDds);
        }
        if (gen3Models)
        {
            var b3 = item.ReadMetadata<Reclaimer.Blam.Halo3.BitmapTag>();
            return (b3.Bitmaps.Count, b3.ToDds);
        }
        var b2 = item.ReadMetadata<Reclaimer.Blam.Halo2.BitmapTag>();
        return (b2.Bitmaps.Count, b2.ToDds);
    }

    static int AddTexture(Reclaimer.Geometry.Texture tex)
    {
        var name = tex.Name ?? $"tex{tex.Id}";
        if (texIndex.TryGetValue(name, out var have)) return have;
        Reclaimer.Drawing.DdsImage dds;
        try { dds = tex.GetDds(); }
        catch (Exception e)
        {
            Console.WriteLine($"  texture {name}: {e.GetType().Name}: {e.Message}");
            texIndex[name] = -1;
            return -1;
        }
        return AddDds(name, dds);
    }

    /// A DDS image as RGBA bytes.
    internal static (int w, int h, byte[] rgba) DecodeDds(Reclaimer.Drawing.DdsImage dds)
    {
        var src = dds.ToBitmapSource();
        var conv = new FormatConvertedBitmap(src, PixelFormats.Bgra32, null, 0);
        int w = conv.PixelWidth, h = conv.PixelHeight;
        var bgra = new byte[w * h * 4];
        conv.CopyPixels(bgra, w * 4, 0);
        var rgba = new byte[bgra.Length];
        for (int i = 0; i < bgra.Length; i += 4)
        {
            rgba[i] = bgra[i + 2]; rgba[i + 1] = bgra[i + 1]; rgba[i + 2] = bgra[i]; rgba[i + 3] = bgra[i + 3];
        }
        return (w, h, rgba);
    }

    static int AddDds(string name, Reclaimer.Drawing.DdsImage dds)
    {
        try
        {
            var (w, h, rgba) = DecodeDds(dds);
            // Halo 3 / ODST / Reach textures run to 2048 px: at most 1024 here (Halo 2's are ~512).
            // Halo 4's guns keep their 2048: a first-person gun fills the screen and halved they looked
            // blurry and low-poly (user, 2026-11-13).
            // Colour and normal maps only: the control maps are smooth, and every 2048 texture adds
            // BC7 time to the player's Setup.
            int cap = cache?.Metadata.Engine == Reclaimer.Blam.Common.BlamEngine.Halo4 && name.Contains(@"\weapons\", StringComparison.OrdinalIgnoreCase)
                      && (name.Contains("diff", StringComparison.OrdinalIgnoreCase) || name.Contains("normal", StringComparison.OrdinalIgnoreCase))
                ? 2048 : MaxGen3Texture;
            while (gen3Models && (w > cap || h > cap) && w > 1 && h > 1)
                (w, h, rgba) = HalveRgba(w, h, rgba);
            return AddRgba(name, w, h, rgba);
        }
        catch (Exception e)
        {
            Console.WriteLine($"  texture {name}: {e.GetType().Name}: {e.Message}");
            texIndex[name] = -1;
            return -1;
        }
    }

    const int MaxGen3Texture = 1024;

    /// Half the size, 2x2 box filtered.
    static (int w, int h, byte[] rgba) HalveRgba(int w, int h, byte[] rgba)
    {
        int nw = Math.Max(1, w / 2), nh = Math.Max(1, h / 2);
        var o = new byte[nw * nh * 4];
        for (int y = 0; y < nh; y++)
            for (int x = 0; x < nw; x++)
                for (int c = 0; c < 4; c++)
                {
                    int x0 = Math.Min(w - 1, x * 2), x1 = Math.Min(w - 1, x * 2 + 1), y0 = Math.Min(h - 1, y * 2), y1 = Math.Min(h - 1, y * 2 + 1);
                    o[(y * nw + x) * 4 + c] = (byte)((rgba[(y0 * w + x0) * 4 + c] + rgba[(y0 * w + x1) * 4 + c] + rgba[(y1 * w + x0) * 4 + c] + rgba[(y1 * w + x1) * 4 + c] + 2) / 4);
                }
        return (nw, nh, o);
    }

    /// Adds RGBA pixels as a texture, with a box-filtered mip chain down to 1x1.
    static int AddRgba(string name, int w, int h, byte[] rgba)
    {
        if (texIndex.TryGetValue(name, out var have)) return have;
        var t = new Tex { Name = name, W = w, H = h };
        t.Mips.Add(rgba);
        int mw = w, mh = h;
        var cur = rgba;
        while (mw > 1 || mh > 1)
        {
            int nw = Math.Max(1, mw / 2), nh = Math.Max(1, mh / 2);
            var next = new byte[nw * nh * 4];
            for (int y = 0; y < nh; y++)
                for (int x = 0; x < nw; x++)
                    for (int c = 0; c < 4; c++)
                    {
                        int x0 = Math.Min(x * 2, mw - 1), x1 = Math.Min(x * 2 + 1, mw - 1);
                        int y0 = Math.Min(y * 2, mh - 1), y1 = Math.Min(y * 2 + 1, mh - 1);
                        int sum = cur[(y0 * mw + x0) * 4 + c] + cur[(y0 * mw + x1) * 4 + c] + cur[(y1 * mw + x0) * 4 + c] + cur[(y1 * mw + x1) * 4 + c];
                        next[(y * nw + x) * 4 + c] = (byte)((sum + 2) / 4);
                    }
            t.Mips.Add(next);
            cur = next; mw = nw; mh = nh;
        }
        texIndex[name] = textures.Count;
        textures.Add(t);
        return textures.Count - 1;
    }

    /// Halo: Combat Evolved's shader_model packs four masks into one "multipurpose" map, one per channel
    /// (Reclaimer labels each with its use; which channel is which depends on the shader's "OG Xbox
    /// channel order" flag). The mod's shader wants them apart: the glow as its own colour texture,
    /// the change-colour mask in red, the specular mask in the base map's alpha.
    static void CeMaterialMasks(Mat mat, List<TextureMapping> masks, string shaderTag)
    {
        var tex = masks[0].Texture;
        int w, h;
        byte[] px;
        try { (w, h, px) = DecodeDds(tex.GetDds()); }
        catch (Exception e) { Console.WriteLine($"  multipurpose map {tex.Name}: {e.GetType().Name}: {e.Message}"); return; }
        static int Ch(Reclaimer.Geometry.ChannelMask m) => m switch
        {
            Reclaimer.Geometry.ChannelMask.Red => 0,
            Reclaimer.Geometry.ChannelMask.Green => 1,
            Reclaimer.Geometry.ChannelMask.Blue => 2,
            _ => 3,
        };
        bool Used(int c) { for (int i = c; i < px.Length; i += 4) if (px[i] > 8) return true; return false; }
        JsonObject soso = null;
        if (!string.IsNullOrEmpty(shaderTag))
            try { soso = dumper.Dump(ModelExport.FindTag(cache, "soso", shaderTag)); } catch { }
        Vector3 Col(JsonNode n) => n is JsonArray a && a.Count >= 3
            ? new Vector3((float)a[0].GetValue<double>(), (float)a[1].GetValue<double>(), (float)a[2].GetValue<double>()) : Vector3.Zero;
        var baseName = tex.Name ?? $"tex{tex.Id}";
        var parts = new List<string>();

        // Glow: the mask times the shader's self-illumination colour (the brighter animation bound).
        var illum = masks.FirstOrDefault(t => t.Usage == TextureUsage.SelfIllumination);
        var glow = Vector3.Max(Col(soso?["Animation Color Lower Bound"]), Col(soso?["Animation Color Upper Bound"]));
        if (illum != null && glow.LengthSquared() > 1e-4f && Used(Ch(illum.ChannelMask)))
        {
            int c = Ch(illum.ChannelMask);
            var o = new byte[px.Length];
            for (int i = 0; i < px.Length; i += 4)
            {
                float v = px[i + c] / 255f;
                o[i] = (byte)Math.Min(255, v * glow.X * 255 + 0.5f);
                o[i + 1] = (byte)Math.Min(255, v * glow.Y * 255 + 0.5f);
                o[i + 2] = (byte)Math.Min(255, v * glow.Z * 255 + 0.5f);
                o[i + 3] = 255;
            }
            mat.SelfIllum = AddRgba($"{baseName}@glow:{glow.X:F2},{glow.Y:F2},{glow.Z:F2}", w, h, o);
            parts.Add($"glow ({glow.X:F2}, {glow.Y:F2}, {glow.Z:F2})");
        }

        // Change colour (Chief's armour colour): the mask in red, where the mod's shader reads it.
        var cc = masks.FirstOrDefault(t => t.Usage == TextureUsage.ColorChange);
        if (cc != null && EnumValue(soso?["Change Color Source"]) > 0 && Used(Ch(cc.ChannelMask)))
        {
            int c = Ch(cc.ChannelMask);
            var o = new byte[px.Length];
            for (int i = 0; i < px.Length; i += 4) { o[i] = px[i + c]; o[i + 3] = 255; }
            mat.ColorChange = AddRgba($"{baseName}@cc", w, h, o);
            parts.Add("change colour");
        }

        // Specular mask into the base map's alpha (opaque materials only: others use it for alpha).
        var spec = masks.FirstOrDefault(t => t.Usage == TextureUsage.Specular);
        if (spec != null && mat.Alpha == 0 && mat.Diffuse >= 0)
        {
            int c = Ch(spec.ChannelMask);
            var d = textures[mat.Diffuse];
            var o = (byte[])d.Mips[0].Clone();
            for (int y = 0; y < d.H; y++)
                for (int x = 0; x < d.W; x++)
                {
                    int sx = x * w / d.W, sy = y * h / d.H;
                    o[(y * d.W + x) * 4 + 3] = px[(sy * w + sx) * 4 + c];
                }
            mat.Diffuse = AddRgba($"{d.Name}@spec:{baseName}", d.W, d.H, o);
            parts.Add("specular mask");
        }
        Console.WriteLine($"  CE material {mat.Name}: {(parts.Count > 0 ? string.Join(", ", parts) : "no masks used")}");
    }

    static int EnumValue(JsonNode n)
    {
        // Enum fields dump as "Name (value)".
        var s = n?.ToString() ?? "0";
        var i = s.LastIndexOf('(');
        return i >= 0 && int.TryParse(s[(i + 1)..].TrimEnd(')'), out var v) ? v : (int.TryParse(s, out var w) ? w : 0);
    }

    /// `h3`: Halo 3 / ODST, whose animation data is in tag resources (AnimH3): the members of each of
    /// the graph's resource groups. Otherwise Halo 2: each animation's "Resource" data and its sizes.
    static void BakeAnimations(Vm vm, JsonObject jmad, HashSet<int> keep = null, List<List<AnimH3.Member>> h3 = null)
    {
        int nc = vm.Nodes.Count;
        int index = -1;
        // Halo 4: the graph's shared static pools (codec 11 channels index into them).
        var pool = AnimCodec.SharedPool.From(jmad);
        foreach (JsonObject a in (JsonArray)jmad["Animations"])
        {
            index++;
            if (keep != null && !keep.Contains(index))
            {
                // Not used: a one-frame placeholder keeps the indices.
                var stub = new Anim { Name = a["Name"].GetValue<string>(), Frames = 1, Loop = 0, Mask = new byte[nc], Data = new float[nc * 8] };
                for (int n = 0; n < nc; n++)
                {
                    var nd = vm.Nodes[n];
                    var o = n * 8;
                    stub.Data[o] = nd.R.X; stub.Data[o + 1] = nd.R.Y; stub.Data[o + 2] = nd.R.Z; stub.Data[o + 3] = nd.R.W;
                    stub.Data[o + 4] = nd.T.X; stub.Data[o + 5] = nd.T.Y; stub.Data[o + 6] = nd.T.Z; stub.Data[o + 7] = nd.S;
                }
                vm.Anims.Add(stub);
                continue;
            }
            var anim = new Anim
            {
                Name = a["Name"].GetValue<string>(),
                Type = (byte)EnumValue(a["Type"] ?? a["Animation Type"]),
                FrameInfo = (byte)EnumValue(a["Frame Info Type"]),
                // (Halo 4 has none here: its aim screens are "New Blend Screens", picked by overlay group.)
                BlendScreen = (sbyte)(a["Blend Screen Index"]?.GetValue<int>() ?? -1),
                Frames = Math.Max(1, a["Frame Count"].GetValue<int>()),
                Loop = (short)a["Loop Frame Index"].GetValue<int>(),
            };
            foreach (JsonObject e in (a["Frame Events"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                if (e["Frame"] != null) anim.Events.Add((EnumValue(e["Type"]), e["Frame"].GetValue<int>()));
            foreach (JsonObject e in (a["Sound Events"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                if (e["Sound Index"] != null && e["Frame"] != null) anim.Sounds.Add((e["Sound Index"].GetValue<int>(), e["Frame"].GetValue<int>()));

            int animNodes = a["Node Count"].GetValue<int>();
            byte[] blob = null;
            int[] extra = null;
            AnimCodec.Sizes sizes;
            if (h3 != null)
            {
                int gi = a["Resource Group Index"]?.GetValue<int>() ?? -1, mi = a["Resource Group Member Index"]?.GetValue<int>() ?? -1;
                var member = gi >= 0 && gi < h3.Count && mi >= 0 && mi < h3[gi].Count ? h3[gi][mi] : null;
                blob = member?.Blob;
                extra = member?.Extra;
                sizes = member?.Sizes ?? default;
                if (member == null) Console.WriteLine($"  {vm.Key}: animation {anim.Name}: no resource member {gi}/{mi}");
            }
            else
            {
                var file = (a["Resource"] as JsonObject)?["file"]?.GetValue<string>();
                if (file != null) dumper.Blobs.TryGetValue(file, out blob);
                sizes = new AnimCodec.Sizes(a["Unknown #2"].GetValue<int>(), a["Unknown #3"].GetValue<int>(), a["Unknown #4"].GetValue<int>(),
                    a["Unknown #5"].GetValue<int>(), a["Unknown #6"].GetValue<int>(), a["Unknown #7"].GetValue<int>(), a["Unknown #8"].GetValue<int>());
            }
            bool isBase = anim.Type == 0;
            anim.Mask = new byte[nc];
            anim.Data = new float[anim.Frames * nc * 8];
            AnimCodec codec = null;
            if (blob != null && blob.Length > 0)
            {
                try { codec = new AnimCodec(blob, animNodes, anim.Frames, sizes, extra, pool); }
                catch (Exception e) { Console.WriteLine($"  {vm.Key}: animation {anim.Name}: {e.Message}"); }
            }
            if (codec != null)
            {
                var cov = codec.Coverage(nc, isBase);
                for (int n = 0; n < nc; n++)
                    anim.Mask[n] = (byte)((cov[0][n] ? 1 : 0) | (cov[1][n] ? 2 : 0) | (cov[2][n] ? 4 : 0));
            }
            var rot = new Quaternion[nc];
            var trans = new Vector3[nc];
            var scale = new float[nc];
            for (int f = 0; f < anim.Frames; f++)
            {
                for (int n = 0; n < nc; n++)
                {
                    if (isBase) { rot[n] = vm.Nodes[n].R; trans[n] = vm.Nodes[n].T; scale[n] = vm.Nodes[n].S; }
                    else { rot[n] = Quaternion.Identity; trans[n] = Vector3.Zero; scale[n] = 1; }
                }
                codec?.Sample(f, rot, trans, scale, isBase);
                int o = f * nc * 8;
                for (int n = 0; n < nc; n++, o += 8)
                {
                    anim.Data[o] = rot[n].X; anim.Data[o + 1] = rot[n].Y; anim.Data[o + 2] = rot[n].Z; anim.Data[o + 3] = rot[n].W;
                    anim.Data[o + 4] = trans[n].X; anim.Data[o + 5] = trans[n].Y; anim.Data[o + 6] = trans[n].Z; anim.Data[o + 7] = scale[n];
                }
            }
            vm.Anims.Add(anim);
        }
        dumper.Blobs.Clear();
    }

    static void ReadActions(Vm vm, JsonObject jmad)
    {
        foreach (JsonObject mode in (JsonArray)jmad["Modes"])
            foreach (JsonObject cls in (JsonArray)mode["Weapon Class"])
                foreach (JsonObject type in (JsonArray)cls["Weapon Type"])
                {
                    var prefix = $"{mode["Label"]}/{cls["Label"]}/{type["Label"]}/";
                    // Reach adds a "Sets" level under the weapon type; its "any" set is the plain one.
                    var holders = type["Sets"] is JsonArray sets
                        ? sets.OfType<JsonObject>().Where(st => st["Label"]?.GetValue<string>() == "any").ToList()
                        : new List<JsonObject> { type };
                    foreach (var holder in holders)
                        foreach (var kind in new[] { "Actions", "Overlays" })
                            foreach (JsonObject act in (holder[kind] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
                            {
                                if (act["Graph Index"].GetValue<int>() != -1) continue; // inherited graphs: not used by FP graphs
                                vm.Actions.Add((prefix + kind.ToLowerInvariant() + ":" + act["Label"], act["Animation Index"].GetValue<int>()));
                            }
                }
    }

    // ------------------------------------------------------------------ writing

    /// Texture formats in the pack: 0 RGBA8, 3 BC7 (block compressed, 1 byte per pixel).
    const byte TexRgba8 = 0, TexBc7 = 3;

    /// Every texture BC7-compressed (a quarter of RGBA8, on disk and on the GPU), except those
    /// whose size isn't a multiple of 4 (Direct3D needs whole blocks at the top level): those stay RGBA8.
    static List<(byte format, List<byte[]> mips)> CompressTextures()
    {
        var t0 = DateTime.Now;
        var result = new (byte, List<byte[]>)[textures.Count];
        Parallel.For(0, textures.Count, ti =>
        {
            var t = textures[ti];
            if (t.W % 4 != 0 || t.H % 4 != 0 || t.W < 4 || t.H < 4)
            {
                result[ti] = (TexRgba8, t.Mips);
                return;
            }
            var enc = new BCnEncoder.Encoder.BcEncoder();
            enc.OutputOptions.GenerateMipMaps = false;
            enc.OutputOptions.Format = BCnEncoder.Shared.CompressionFormat.Bc7;
            enc.OutputOptions.Quality = BCnEncoder.Encoder.CompressionQuality.Fast;
            var mips = new List<byte[]>();
            for (int mi = 0; mi < t.Mips.Count; mi++)
            {
                int mw = Math.Max(1, t.W >> mi), mh = Math.Max(1, t.H >> mi);
                var px = t.Mips[mi];
                // The smallest mips (under a block) padded to 4x4 by repeating their edge pixels.
                if (mw < 4 || mh < 4)
                {
                    var pad = new byte[4 * 4 * 4];
                    for (int y = 0; y < 4; y++)
                        for (int x = 0; x < 4; x++)
                            Buffer.BlockCopy(px, (Math.Min(y, mh - 1) * mw + Math.Min(x, mw - 1)) * 4, pad, (y * 4 + x) * 4, 4);
                    px = pad;
                    mw = mh = 4;
                }
                var block = enc.EncodeToRawBytes(px, mw, mh, BCnEncoder.Encoder.PixelFormat.Rgba32, 0, out _, out _);
                mips.Add(block);
            }
            result[ti] = (TexBc7, mips);
        });
        long before = textures.Sum(t => t.Mips.Sum(m => (long)m.Length)), after = result.Sum(r => r.Item2.Sum(m => (long)m.Length));
        Console.WriteLine($"textures: {result.Count(r => r.Item1 == TexBc7)} of {textures.Count} BC7-compressed, " +
                          $"{before / 1048576.0:F1} MB -> {after / 1048576.0:F1} MB in {(DateTime.Now - t0).TotalSeconds:F1} s");
        return result.ToList();
    }

    static void Str(BinaryWriter w, string s)
    {
        var b = Encoding.UTF8.GetBytes(s ?? "");
        w.Write((ushort)b.Length);
        w.Write(b);
    }

    static void Write(string path, List<Vm> vms)
    {
        using var w = new BinaryWriter(File.Create(path));
        w.Write(Encoding.ASCII.GetBytes("H2VM"));
        w.Write(6u);
        // First-person idle "posing" timing (matg Player Information: idle time range, skip fraction).
        w.Write(idleTime.X); w.Write(idleTime.Y); w.Write(idleSkip);
        w.Write((uint)textures.Count);
        var encoded = CompressTextures();
        for (int ti = 0; ti < textures.Count; ti++)
        {
            var t = textures[ti];
            var (format, mips) = encoded[ti];
            Str(w, t.Name);
            w.Write((ushort)t.W); w.Write((ushort)t.H); w.Write((byte)mips.Count); w.Write(format); w.Write((ushort)0);
            foreach (var m in mips) { w.Write((uint)m.Length); w.Write(m); }
        }
        w.Write((uint)vms.Count);
        foreach (var vm in vms)
        {
            Str(w, vm.Key); Str(w, vm.ModelTag); Str(w, vm.JmadTag);
            w.Write(vm.FpOffset.X); w.Write(vm.FpOffset.Y); w.Write(vm.FpOffset.Z);

            w.Write((uint)vm.Nodes.Count);
            foreach (var n in vm.Nodes)
            {
                Str(w, n.Name);
                w.Write((short)n.Parent); w.Write((ushort)(n.Bound ? 1 : 0));
                w.Write(n.R.X); w.Write(n.R.Y); w.Write(n.R.Z); w.Write(n.R.W);
                w.Write(n.T.X); w.Write(n.T.Y); w.Write(n.T.Z); w.Write(n.S);
                var m = n.InvBind;
                foreach (var v in new[] { m.M11, m.M12, m.M13, m.M14, m.M21, m.M22, m.M23, m.M24, m.M31, m.M32, m.M33, m.M34, m.M41, m.M42, m.M43, m.M44 })
                    w.Write(v);
            }

            w.Write((uint)vm.Mats.Count);
            foreach (var m in vm.Mats)
            {
                Str(w, m.Name);
                w.Write(m.Diffuse); w.Write(m.ColorChange); w.Write(m.SelfIllum); w.Write(m.Normal); w.Write(m.Detail);
                w.Write(m.Alpha); w.Write((byte)(!m.Surface ? 0 : m.SurfLayers != null ? 2 : 1)); w.Write((byte)0); w.Write((byte)0);
                w.Write(m.DiffuseTiling.X); w.Write(m.DiffuseTiling.Y); w.Write(m.DetailTiling.X); w.Write(m.DetailTiling.Y);
                w.Write(ChiefPrimary.X); w.Write(ChiefPrimary.Y); w.Write(ChiefPrimary.Z);
                w.Write(ChiefSecondary.X); w.Write(ChiefSecondary.Y); w.Write(ChiefSecondary.Z);
                w.Write(m.Emissive.X); w.Write(m.Emissive.Y); w.Write(m.Emissive.Z);
                w.Write(m.Kind);
                if (m.Kind == 1)
                {
                    w.Write(m.DigitInput); w.Write((byte)m.Frames.Count);
                    foreach (var f in m.Frames) w.Write(f);
                }
                else if (m.Kind == 3)
                {
                    w.Write(m.MeterValue); // haze amount
                }
                else if (m.Kind == 5)
                {
                    w.Write(m.CeInput); w.Write(m.CeLimit); w.Write(m.CePlace); w.Write((byte)m.Frames.Count);
                    foreach (var f in m.Frames) w.Write(f);
                }
                else if (m.Kind == 6)
                {
                    w.Write(m.CeInput);
                    foreach (var c in new[] { m.CeMin, m.CeMax, m.CeBackground }) { w.Write(c.X); w.Write(c.Y); w.Write(c.Z); }
                }
                else if (m.Kind == 7)
                {
                    w.Write(m.ScrollUInput); w.Write(m.ScrollU.X); w.Write(m.ScrollU.Y);
                    w.Write(m.ScrollVInput); w.Write(m.ScrollV.X); w.Write(m.ScrollV.Y);
                }
                else if (m.Kind == 4)
                {
                    w.Write(m.EnvMap);
                    w.Write(m.EnvPerp.X); w.Write(m.EnvPerp.Y); w.Write(m.EnvPerp.Z);
                    w.Write(m.EnvParallel.X); w.Write(m.EnvParallel.Y); w.Write(m.EnvParallel.Z);
                }
                else if (m.Kind == 8)
                {
                    w.Write(m.G3Mode);
                    w.Write(m.G3Color.X); w.Write(m.G3Color.Y); w.Write(m.G3Color.Z); w.Write(m.G3Strength);
                    w.Write(m.G3Xform.X); w.Write(m.G3Xform.Y); w.Write(m.G3Xform.Z); w.Write(m.G3Xform.W);
                    foreach (var c in new[] { m.G3On, m.G3Off }) { w.Write(c.X); w.Write(c.Y); w.Write(c.Z); }
                    w.Write(m.G3Value);
                    w.Write(m.G3Albedo.X); w.Write(m.G3Albedo.Y); w.Write(m.G3Albedo.Z);
                    w.Write((byte)m.Animated.Count);
                    foreach (var (target, input, table) in m.Animated)
                    {
                        w.Write(target); w.Write(input); w.Write((byte)table.Length);
                        foreach (var v in table) { w.Write(v.X); w.Write(v.Y); w.Write(v.Z); w.Write(v.W); }
                    }
                }
                else if (m.Kind == 2)
                {
                    w.Write(m.Mask); w.Write(m.MeterValue);
                    foreach (var v in new[] { m.Below, m.Above }) { w.Write(v.X); w.Write(v.Y); w.Write(v.Z); w.Write(v.W); }
                    w.Write((byte)m.Animated.Count);
                    foreach (var (target, input, table) in m.Animated)
                    {
                        w.Write(target); w.Write(input); w.Write((byte)table.Length);
                        foreach (var v in table) { w.Write(v.X); w.Write(v.Y); w.Write(v.Z); w.Write(v.W); }
                    }
                }
                if (m.Surface)
                {
                    w.Write(m.SurfControl); w.Write(m.SurfCube);
                    foreach (var v in new[] { m.SurfSpec, m.SurfReflect, m.SurfAlbedo }) { w.Write(v.X); w.Write(v.Y); w.Write(v.Z); w.Write(v.W); }
                    w.Write(m.SurfPower.X); w.Write(m.SurfPower.Y);
                    if (m.SurfLayers != null)
                        foreach (var v in m.SurfLayers) { w.Write(v.X); w.Write(v.Y); w.Write(v.Z); w.Write(v.W); }
                }
            }

            w.Write((uint)vm.Meshes.Count);
            foreach (var mesh in vm.Meshes)
            {
                Str(w, mesh.Name);
                w.Write((uint)mesh.Mat); w.Write((uint)mesh.V.Count); w.Write((uint)mesh.I.Count);
                foreach (var v in mesh.V)
                {
                    w.Write(v.P.X); w.Write(v.P.Y); w.Write(v.P.Z);
                    w.Write(v.N.X); w.Write(v.N.Y); w.Write(v.N.Z);
                    w.Write(v.UV.X); w.Write(v.UV.Y);
                    w.Write(v.J0); w.Write(v.J1); w.Write(v.J2); w.Write(v.J3);
                    w.Write(v.W0); w.Write(v.W1); w.Write(v.W2); w.Write(v.W3);
                }
                foreach (var i in mesh.I) w.Write(i);
            }

            w.Write((uint)vm.Markers.Count);
            foreach (var mk in vm.Markers)
            {
                Str(w, mk.Name);
                w.Write((short)mk.Node); w.Write((ushort)0);
                w.Write(mk.P.X); w.Write(mk.P.Y); w.Write(mk.P.Z);
                w.Write(mk.R.X); w.Write(mk.R.Y); w.Write(mk.R.Z); w.Write(mk.R.W);
            }

            w.Write((uint)vm.Anims.Count);
            foreach (var a in vm.Anims)
            {
                Str(w, a.Name);
                w.Write(a.Type); w.Write(a.FrameInfo); w.Write(a.BlendScreen); w.Write((byte)0);
                w.Write((ushort)a.Frames); w.Write(a.Loop); w.Write((ushort)a.Events.Count); w.Write((ushort)a.Sounds.Count);
                foreach (var (t, f) in a.Events) { w.Write((ushort)t); w.Write((ushort)f); }
                foreach (var (s, f) in a.Sounds) { w.Write((short)s); w.Write((ushort)f); }
                w.Write(a.Mask);
                foreach (var v in a.Data) w.Write(v);
            }

            w.Write((uint)vm.Actions.Count);
            foreach (var (p, i) in vm.Actions) { Str(w, p); w.Write((short)i); w.Write((ushort)0); }

            w.Write((uint)vm.Screens.Count);
            foreach (var s in vm.Screens)
            {
                Str(w, s.Label);
                w.Write(s.RYaw); w.Write(s.LYaw); w.Write((ushort)s.RCount); w.Write((ushort)s.LCount);
                w.Write(s.DPitch); w.Write(s.UPitch); w.Write((ushort)s.DCount); w.Write((ushort)s.UCount);
            }

            w.Write((uint)vm.Flashes.Count);
            foreach (var f in vm.Flashes)
            {
                Str(w, f.Marker);
                w.Write(f.Texture); w.Write(f.Billboard); w.Write((byte)f.Sprites.Count); w.Write((ushort)0);
                w.Write(f.Size); w.Write(f.Life); w.Write(f.ScaleStart); w.Write(f.ScaleEnd);
                w.Write(f.Tint.X); w.Write(f.Tint.Y); w.Write(f.Tint.Z);
                foreach (var (r, g) in f.Sprites)
                {
                    w.Write(r.X); w.Write(r.Y); w.Write(r.Z); w.Write(r.W); w.Write(g.X); w.Write(g.Y);
                }
                w.Write((byte)(f.Emit != null ? 1 : f.Trail != null ? 2 : f.Volume != null ? 3 : 0));
                if (f.Emit != null) WriteEmitter(w, f.Emit);
                else if (f.Trail != null) WriteContrail(w, f.Trail);
                else if (f.Volume != null) WriteLightVolume(w, f.Volume);
            }
        }
    }

    // ------------------------------------------------------------------ offline preview

    /// Poses one frame on the CPU and renders it from the first-person camera (origin, looking +X, Z up,
    /// Chief's 70 degree horizontal FOV), plus a side view, so a converted viewmodel can be checked as a picture.
    static void RenderPreview(Vm vm, string animName, float frame, string path)
    {
        int nc = vm.Nodes.Count;
        var ai = vm.Anims.FindIndex(a => a.Name == animName);
        if (ai < 0) throw new InvalidOperationException($"no animation {animName}; have {string.Join(", ", vm.Anims.Select(a => a.Name))}");
        var anim = vm.Anims[ai];
        int f0 = Math.Clamp((int)frame, 0, anim.Frames - 1);
        var world = new Matrix4x4[nc];
        for (int n = 0; n < nc; n++)
        {
            int o = (f0 * nc + n) * 8;
            var r = new Quaternion(anim.Data[o], anim.Data[o + 1], anim.Data[o + 2], anim.Data[o + 3]);
            var t = new Vector3(anim.Data[o + 4], anim.Data[o + 5], anim.Data[o + 6]);
            var local = Matrix4x4.CreateScale(anim.Data[o + 7]) * Matrix4x4.CreateFromQuaternion(r) * Matrix4x4.CreateTranslation(t);
            int p = vm.Nodes[n].Parent;
            world[n] = p >= 0 ? local * world[p] : local * Matrix4x4.CreateTranslation(vm.FpOffset);
        }
        // Research (PREVIEW_EYE=1): seen from the b_camera node (a cinematic's Chief, from his eyes).
        if (Environment.GetEnvironmentVariable("PREVIEW_EYE") == "1")
        {
            int cam = vm.Nodes.FindIndex(x => x.Name == "b_camera");
            if (cam >= 0 && Matrix4x4.Invert(world[cam], out var toEye))
                for (int n = 0; n < nc; n++) world[n] = world[n] * toEye;
        }
        for (int n = 0; n < nc; n++)
        {
            Matrix4x4.Decompose(world[n], out _, out _, out var wt);
            Console.WriteLine($"  node {n,2} {vm.Nodes[n].Name,-16} world ({wt.X,7:F3}, {wt.Y,7:F3}, {wt.Z,7:F3}) wu  mask {anim.Mask[n]}");
        }
        var skin = new Matrix4x4[nc];
        for (int n = 0; n < nc; n++) skin[n] = vm.Nodes[n].InvBind * world[n];

        var tris = new List<(Vector3 a, Vector3 b, Vector3 c, Vector2 ta, Vector2 tb, Vector2 tc, int tex)>();
        var glow = new List<(Vector3 a, Vector3 b, Vector3 c, Vector2 ta, Vector2 tb, Vector2 tc, int tex)>();
        var glowColour = new List<Vector3>();
        foreach (var mesh in vm.Meshes)
        {
            var mat = vm.Mats[mesh.Mat];
            if (mat.Diffuse < 0) continue; // untextured (scope screens, digit counters): not drawn
            var posed = mesh.V.Select(v =>
            {
                var p = Vector3.Zero;
                void Add(byte j, byte w) { if (w > 0) p += Vector3.Transform(v.P, skin[j]) * (w / 255f); }
                Add(v.J0, v.W0); Add(v.J1, v.W1); Add(v.J2, v.W2); Add(v.J3, v.W3);
                return p;
            }).ToList();
            for (int i = 0; i + 2 < mesh.I.Count; i += 3)
            {
                int a = (int)mesh.I[i], b = (int)mesh.I[i + 1], c = (int)mesh.I[i + 2];
                var t = (posed[a], posed[b], posed[c], mesh.V[a].UV * mat.DiffuseTiling, mesh.V[b].UV * mat.DiffuseTiling, mesh.V[c].UV * mat.DiffuseTiling, mat.Diffuse);
                if (mat.Alpha == 3) { glow.Add(t); glowColour.Add(mat.Emissive); } else tris.Add(t);
            }
        }

        const int W = 960, H = 540;
        var px = new int[W * 2 * H];
        Array.Fill(px, unchecked((int)0xFF3A4048));
        var light = Vector3.Normalize(new Vector3(-0.3f, 0.5f, 0.8f));
        for (int view = 0; view < 2; view++)
        {
            var z = new float[W * H];
            Array.Fill(z, float.MaxValue);
            float fx = (W / 2f) / MathF.Tan(70f * MathF.PI / 360f);
            // view 0: first person (camera at origin, +X forward); view 1: from the left side, orthographic.
            Vector3 Proj(Vector3 v) => view == 0
                ? new Vector3(W / 2f - v.Y / v.X * fx, H / 2f - v.Z / v.X * fx, v.X)
                : new Vector3(W / 2f + (v.X - 0.15f) * 2400f, H / 2f - v.Z * 2400f, v.Y);
            foreach (var (a, b, c, ta, tb, tc, tex) in tris)
            {
                if (view == 0 && (a.X < 0.01f || b.X < 0.01f || c.X < 0.01f)) continue;
                var pa = Proj(a); var pb = Proj(b); var pc = Proj(c);
                var nrm = Vector3.Cross(b - a, c - a);
                if (nrm.LengthSquared() < 1e-20f) continue;
                nrm = Vector3.Normalize(nrm);
                float shade = 0.35f + 0.65f * MathF.Abs(Vector3.Dot(nrm, light));
                float area = (pb.X - pa.X) * (pc.Y - pa.Y) - (pb.Y - pa.Y) * (pc.X - pa.X);
                if (MathF.Abs(area) < 1e-6f) continue;
                int x0 = Math.Max(0, (int)MathF.Floor(MathF.Min(pa.X, MathF.Min(pb.X, pc.X))));
                int x1 = Math.Min(W - 1, (int)MathF.Ceiling(MathF.Max(pa.X, MathF.Max(pb.X, pc.X))));
                int y0 = Math.Max(0, (int)MathF.Floor(MathF.Min(pa.Y, MathF.Min(pb.Y, pc.Y))));
                int y1 = Math.Min(H - 1, (int)MathF.Ceiling(MathF.Max(pa.Y, MathF.Max(pb.Y, pc.Y))));
                var t = tex >= 0 ? textures[tex] : null;
                for (int y = y0; y <= y1; y++)
                    for (int x = x0; x <= x1; x++)
                    {
                        float qx = x + 0.5f, qy = y + 0.5f;
                        float w0 = ((pb.X - qx) * (pc.Y - qy) - (pb.Y - qy) * (pc.X - qx)) / area;
                        float w1 = ((pc.X - qx) * (pa.Y - qy) - (pc.Y - qy) * (pa.X - qx)) / area;
                        float w2 = 1 - w0 - w1;
                        if (w0 < 0 || w1 < 0 || w2 < 0) continue;
                        float depth = w0 * pa.Z + w1 * pb.Z + w2 * pc.Z;
                        int zi = y * W + x;
                        if (depth >= z[zi]) continue;
                        z[zi] = depth;
                        int r = 190, g = 190, bl = 190;
                        if (t != null)
                        {
                            var uv = ta * w0 + tb * w1 + tc * w2;
                            float u = uv.X - MathF.Floor(uv.X), v = uv.Y - MathF.Floor(uv.Y);
                            int tx = Math.Clamp((int)(u * t.W), 0, t.W - 1), ty = Math.Clamp((int)(v * t.H), 0, t.H - 1);
                            int ti = (ty * t.W + tx) * 4;
                            r = t.Mips[0][ti]; g = t.Mips[0][ti + 1]; bl = t.Mips[0][ti + 2];
                        }
                        r = (int)(r * shade); g = (int)(g * shade); bl = (int)(bl * shade);
                        px[y * W * 2 + view * W + x] = unchecked((int)0xFF000000) | (r << 16) | (g << 8) | bl;
                    }
            }
            // Additive glow: colour += texture * glow colour (texture alpha as coverage), depth tested.
            for (int gi = 0; gi < glow.Count; gi++)
            {
                var (a, b, c, ta, tb, tc, tex) = glow[gi];
                var col = glowColour[gi];
                if (view == 0 && (a.X < 0.01f || b.X < 0.01f || c.X < 0.01f)) continue;
                var pa = Proj(a); var pb = Proj(b); var pc = Proj(c);
                float area = (pb.X - pa.X) * (pc.Y - pa.Y) - (pb.Y - pa.Y) * (pc.X - pa.X);
                if (MathF.Abs(area) < 1e-6f) continue;
                int x0 = Math.Max(0, (int)MathF.Floor(MathF.Min(pa.X, MathF.Min(pb.X, pc.X))));
                int x1 = Math.Min(W - 1, (int)MathF.Ceiling(MathF.Max(pa.X, MathF.Max(pb.X, pc.X))));
                int y0 = Math.Max(0, (int)MathF.Floor(MathF.Min(pa.Y, MathF.Min(pb.Y, pc.Y))));
                int y1 = Math.Min(H - 1, (int)MathF.Ceiling(MathF.Max(pa.Y, MathF.Max(pb.Y, pc.Y))));
                var t = textures[tex];
                for (int y = y0; y <= y1; y++)
                    for (int x = x0; x <= x1; x++)
                    {
                        float qx = x + 0.5f, qy = y + 0.5f;
                        float w0 = ((pb.X - qx) * (pc.Y - qy) - (pb.Y - qy) * (pc.X - qx)) / area;
                        float w1 = ((pc.X - qx) * (pa.Y - qy) - (pc.Y - qy) * (pa.X - qx)) / area;
                        float w2 = 1 - w0 - w1;
                        if (w0 < 0 || w1 < 0 || w2 < 0) continue;
                        float depth = w0 * pa.Z + w1 * pb.Z + w2 * pc.Z;
                        if (depth >= z[y * W + x]) continue;
                        var uv = ta * w0 + tb * w1 + tc * w2;
                        float u = uv.X - MathF.Floor(uv.X), v = uv.Y - MathF.Floor(uv.Y);
                        int tx = Math.Clamp((int)(u * t.W), 0, t.W - 1), ty = Math.Clamp((int)(v * t.H), 0, t.H - 1);
                        int ti = (ty * t.W + tx) * 4;
                        float cov = t.Mips[0][ti + 3] / 255f;
                        int pi = y * W * 2 + view * W + x;
                        int old = px[pi];
                        int R = Math.Min(255, ((old >> 16) & 255) + (int)(t.Mips[0][ti] * col.X * cov));
                        int G = Math.Min(255, ((old >> 8) & 255) + (int)(t.Mips[0][ti + 1] * col.Y * cov));
                        int B = Math.Min(255, (old & 255) + (int)(t.Mips[0][ti + 2] * col.Z * cov));
                        px[pi] = unchecked((int)0xFF000000) | (R << 16) | (G << 8) | B;
                    }
            }
        }
        // (glow pass is drawn inside the view loop)
        using var bmp = new Bitmap(W * 2, H, System.Drawing.Imaging.PixelFormat.Format32bppArgb);
        var bd = bmp.LockBits(new Rectangle(0, 0, W * 2, H), ImageLockMode.WriteOnly, System.Drawing.Imaging.PixelFormat.Format32bppArgb);
        System.Runtime.InteropServices.Marshal.Copy(px, 0, bd.Scan0, px.Length);
        bmp.UnlockBits(bd);
        using (var gfx = Graphics.FromImage(bmp))
        using (var font = new Font("Segoe UI", 12))
        {
            gfx.DrawString($"{vm.Key} {animName} frame {f0} - first person (70 deg)", font, System.Drawing.Brushes.White, 6, 6);
            gfx.DrawString("side view (+X right, +Z up)", font, System.Drawing.Brushes.White, W + 6, 6);
        }
        bmp.Save(path, ImageFormat.Png);
        Console.WriteLine($"preview: {path}");
    }
}
