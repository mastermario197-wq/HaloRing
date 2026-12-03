using System.IO;
using System.Numerics;
using System.Text.Json.Nodes;

namespace H2Convert;

/// <summary>
/// Halo CE first-person muzzle flashes: the particles of the weapon's firing effect (first trigger,
/// first firing effect) created in first person, in air, that add light (the flash petals and the
/// spinning centre; smoke and casings are left out). Each CE particle sits at an offset from its
/// marker and points along its own direction (the Assault Rifle's six-petal star), which the mod's
/// flashes don't carry: every particle gets its own marker, the effect's marker moved by that offset
/// and turned to that direction ("primary trigger~ce0", ...).
/// CE units: offsets and radii in world units; a particle's radius is half its size.
/// </summary>
internal static partial class Viewmodel
{
    const int MaxCeFlashes = 8;

    static void ReadCeFlashes(Vm vm, JsonObject weap)
    {
        var trig = (weap["Triggers"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault();
        var effectTag = TagOf((trig?["Firing Effects"] as JsonArray)?.OfType<JsonObject>().FirstOrDefault()?["Firing Effect"]);
        if (effectTag.Length == 0) return;
        JsonObject effe;
        try { effe = dumper.Dump(ModelExport.FindTag(cache, "effe", effectTag)); }
        catch (Exception e) { Console.WriteLine($"  {vm.Key}: firing effect {effectTag}: {e.Message}"); return; }
        var locations = (effe["Locations"] as JsonArray ?? new JsonArray()).OfType<JsonObject>()
            .Select(l => l["Marker Name"]?.GetValue<string>() ?? "").ToList();
        var particles = new Dictionary<string, JsonObject>(StringComparer.OrdinalIgnoreCase);
        int n = 0;
        foreach (var ev in (effe["Events"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
            foreach (var p in (ev["Particles"] as JsonArray ?? new JsonArray()).OfType<JsonObject>())
            {
                if (n >= MaxCeFlashes) break;
                // Create: 0 either camera, 1 first person only, 2 third person only, 3 first person if possible.
                if (EnumValue(p["Create"]) == 2 || EnumValue(p["Create In"]) == 2) continue; // third person / water only
                var partTag = TagOf(p["Particle Type"]);
                if (partTag.Length == 0) continue;
                if (!particles.TryGetValue(partTag, out var part))
                {
                    try { part = dumper.Dump(ModelExport.FindTag(cache, "part", partTag)); }
                    catch (Exception e) { Console.WriteLine($"  {vm.Key}: particle {partTag}: {e.Message}"); continue; }
                    particles[partTag] = part;
                }
                if (EnumValue(Field(part, "framebuffer blend function")) is not (3 or 6 or 7)) continue; // flashes add light
                var bitmapTag = TagOf(Field(part, "bitmap"));
                int loc = (int)Num(p["Location Index"]);
                if (bitmapTag.Length == 0 || loc < 0 || loc >= locations.Count) continue;
                var baseMarker = vm.Markers.FirstOrDefault(m => m.Name == locations[loc]);
                if (baseMarker == null) continue;

                // The particle's own marker: offset and direction in the effect marker's frame.
                var offset = Vec3(p["Relative Offset"]);
                var dir = Vec3(p["Relative Direction Vector"]);
                var turn = FromX(dir.LengthSquared() > 1e-8f ? Vector3.Normalize(dir) : Vector3.UnitX);
                var marker = new MarkerOut
                {
                    Name = $"{baseMarker.Name}~ce{n}",
                    Node = baseMarker.Node,
                    P = baseMarker.P + Vector3.Transform(offset, baseMarker.R),
                    R = Quaternion.Concatenate(turn, baseMarker.R),
                };

                var radius = Pair(p["Radius"]);
                var life = Pair(Field(part, "lifespan"));
                var radiusAnim = Pair(Field(part, "radius animation"));
                // CE picks the tint between its bounds (ARGB) at random: the middle.
                Vector3 Tint(JsonNode n) => n is JsonArray ta && ta.Count >= 4 ? new Vector3(Fl(ta[1]), Fl(ta[2]), Fl(ta[3])) : Vector3.One;
                var tint = (Tint(p["Tint Lower Bound"]) + Tint(p["Tint Upper Bound"])) / 2;
                var f = new Flash
                {
                    Marker = marker.Name,
                    Billboard = (byte)(EnumValue(Field(part, "orientation")) == 1 ? 1 : 0),
                    Life = Math.Clamp((life.X + life.Y) / 2, 0.03f, 0.5f),
                    Size = radius.X + radius.Y, // twice the mean radius
                    ScaleStart = radiusAnim.X == 0 ? 1 : radiusAnim.X,
                    ScaleEnd = radiusAnim.Y == 0 ? 1 : radiusAnim.Y,
                    Tint = tint.LengthSquared() < 0.01f ? Vector3.One : tint,
                };
                // Sprite sheets can span several submaps (the Pistol's petals are on the second):
                // the flash uses the submap most of its sequences' sprites are on.
                var bitmap = ModelExport.FindTag(cache, "bitm", bitmapTag).ReadMetadata<Reclaimer.Blam.Halo1.BitmapTag>();
                int first = (int)Fl(Field(part, "first sequence index")), count = (int)Fl(Field(part, "initial sequence count"));
                var sprites = new List<(int submap, Vector4 rect, Vector2 reg)>();
                for (int si = first; si < first + Math.Max(count, 1) && si < bitmap.Sequences.Count; si++)
                    foreach (var sp in bitmap.Sequences[si].Sprites)
                        sprites.Add((sp.SubmapIndex, new Vector4(sp.Left, sp.Right, sp.Top, sp.Bottom), new Vector2(sp.RegPoint.X, sp.RegPoint.Y)));
                int submap = sprites.Count > 0 ? sprites.GroupBy(s => s.submap).OrderByDescending(g => g.Count()).First().Key : 0;
                var frames = AddBitmapFrames(bitmapTag);
                f.Texture = submap >= 0 && submap < frames.Count ? frames[submap] : frames.FirstOrDefault(-1);
                if (f.Texture >= 0) { f.TexW = textures[f.Texture].W; f.TexH = textures[f.Texture].H; }
                foreach (var s in sprites.Where(s => s.submap == submap)) f.Sprites.Add((s.rect, s.reg));
                if (f.Sprites.Count == 0) f.Sprites.Add((new Vector4(0, 1, 0, 1), new Vector2(0.5f, 0.5f)));
                vm.Markers.Add(marker);
                vm.Flashes.Add(f);
                n++;
                Console.WriteLine($"  {vm.Key}: CE flash {Path.GetFileName(partTag.Replace((char)92, '/'))} at {marker.Name}: size {f.Size:F3} wu, " +
                                  $"life {f.Life:F3} s, {(f.Billboard == 1 ? "along its direction" : "screen facing")}, {f.Sprites.Count} sprites");
            }
    }

    static Vector3 Vec3(JsonNode n) => n is JsonArray a && a.Count >= 3 ? new Vector3(Fl(a[0]), Fl(a[1]), Fl(a[2])) : Vector3.Zero;

    static Vector2 Pair(JsonNode n) => n is JsonArray a && a.Count >= 2 ? new Vector2(Fl(a[0]), Fl(a[1])) : Vector2.Zero;

    /// The rotation taking +X to `d` (unit).
    static Quaternion FromX(Vector3 d)
    {
        float c = Vector3.Dot(Vector3.UnitX, d);
        if (c > 0.9999f) return Quaternion.Identity;
        if (c < -0.9999f) return Quaternion.CreateFromAxisAngle(Vector3.UnitZ, MathF.PI);
        var axis = Vector3.Normalize(Vector3.Cross(Vector3.UnitX, d));
        return Quaternion.CreateFromAxisAngle(axis, MathF.Acos(Math.Clamp(c, -1, 1)));
    }
}
