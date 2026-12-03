using System.Text.Json.Nodes;

namespace H2Convert;

/// <summary>
/// The Warthog, drawn where Torrent is: the vehicle with its own animation graph (steering, wheel
/// spin by ground speed, suspension per corner), its chaingun turret (default variant, on the
/// "turret" marker) and Master Chief in the driver's seat (his warthog_d animations).
/// </summary>
internal static partial class Viewmodel
{
    const string WarthogTag = @"objects\vehicles\warthog\warthog";
    const string WarthogChaingunTag = @"objects\vehicles\warthog\turrets\chaingun\chaingun";

    static void AddVehicles(List<Vm> vms)
    {
        foreach (var (key, tag, wanted) in new (string, string, Func<string, bool>)[]
        {
            ("vehicle:warthog", WarthogTag, _ => true),
            ("body:masterchief_driver", ChiefTag, n => n.StartsWith("warthog_d:")),
        })
        {
            try
            {
                var vm = BuildAnimated(key, tag, wanted);
                vms.Add(vm);
                Console.WriteLine($"vehicle model {key}: {vm.Nodes.Count} nodes, {vm.Meshes.Count} meshes ({vm.Meshes.Sum(m => m.V.Count)} verts), " +
                                  $"{vm.Markers.Count} markers, animations: {string.Join(", ", vm.Anims.Where(a => a.Frames > 1 || wanted(a.Name)).Where(a => wanted(a.Name)).Select(a => $"{a.Name} ({a.Frames} f, type {a.Type})"))}");
            }
            catch (Exception e) { Console.WriteLine($"vehicle model {key}: FAILED {e.GetType().Name}: {e.Message}"); }
        }
        AddWorld(vms, "world:warthog_chaingun", WarthogChaingunTag);
    }

    /// An object with its animation graph: nodes from the graph, the render model skinned to them,
    /// and the animations whose names pass `wanted` baked (the rest kept as one-frame stubs).
    static Vm BuildAnimated(string key, string hlmtTag, Func<string, bool> wanted)
    {
        string Ref(JsonNode n) { var v = n?.GetValue<string>() ?? ""; return v.Contains(':') ? v[(v.IndexOf(':') + 1)..] : v; }
        var hlmt = dumper.Dump(ModelExport.FindTag(cache, "hlmt", hlmtTag));
        var mode = Ref(hlmt["Render Model"]);
        var jmadTag = Ref(hlmt["Animation"]);
        if (jmadTag.Length == 0) jmadTag = hlmtTag;
        var vm = new Vm { Key = key, ModelTag = mode, JmadTag = jmadTag };
        var jmad = dumper.Dump(ModelExport.FindTag(cache, "jmad", jmadTag));
        var nodeByName = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
        foreach (JsonObject n in (JsonArray)jmad["Skeleton Nodes"])
        {
            nodeByName[n["Name"].GetValue<string>()] = vm.Nodes.Count;
            vm.Nodes.Add(new Node { Name = n["Name"].GetValue<string>(), Parent = n["Parent Node Index"].GetValue<int>() });
        }
        weaponFunctions = new Dictionary<string, (string import, byte[] fn)>(StringComparer.OrdinalIgnoreCase);
        AddModel(vm, mode, nodeByName, false);
        var keep = new HashSet<int>();
        int i = -1;
        foreach (JsonObject a in (JsonArray)jmad["Animations"])
        {
            i++;
            if (wanted(a["Name"].GetValue<string>())) keep.Add(i);
        }
        BakeAnimations(vm, jmad, keep);
        return vm;
    }
}
