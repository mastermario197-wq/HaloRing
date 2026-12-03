//! Halo 3's, ODST's and Reach's own HUDs (chud), drawn when a gun of that game is in the right hand
//! (user, 2026-10-31: "can we change the HUD too? for each respective gun?"). The data is each game's
//! chud tags from the user's MCC (converter HudGen3.cs -> hud_<game>.txt + hudpack_<game>.bin):
//! widget collections and widgets with their states, placement, shader, colours, inputs and
//! animations. The rules (MODLOG "Per-game HUDs"):
//! - a 1280x720 virtual screen inside the globals' safe frame; a widget's point = its anchor (a
//!   safe-frame corner or centre, the crosshair, a grenade slot, or its parent's point) + its offset
//!   in virtual pixels (y down); its art (pixels x scale) is placed so that the point sits at its
//!   origin (-1 left / top .. +1 right / bottom); "mirror horizontal" adds a copy mirrored about the
//!   point. Fitted to Bungie's 720p screenshot (motion sensor, ammo count, schematic, bullets).
//! - a widget shows when every state category it lists has one of the current states (zoom, armed
//!   hand, skin, game ...), unless one of its "hidden" states holds; its flash states start its
//!   flashing animation. Animations: alpha / flash keyframes (Active: played once and held;
//!   Flashing: looped).
//! - colours come from the HUD shaders, disassembled from the game's own chud pixel shaders
//!   (simple, meter, meter_shield, crosshair, solid; hud2::shade_pixels "@g3").
//! Shields: the mod keeps Halo 2's; health bars show the mod's value (user, 2026-10-31).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use crate::h2data;
use crate::hud2::{Draw, Frame, HudData, HudGun, HudState, Shade};

#[derive(Clone, Copy)]
enum Col {
    Rgba([f32; 4]),
    Global(u8),
}

#[derive(Clone, Default)]
struct Anim {
    ms: f32,
    alpha: Vec<(f32, f32)>,
    flash: Vec<(f32, f32)>,
    /// Reach texture coordinate keys: (time, [window u, window v, offset u, offset v]).
    uv: Vec<(f32, [f32; 4])>,
    /// Reach position keys (virtual pixels) and rotation keys (degrees).
    pos: Vec<(f32, [f32; 2])>,
    rot: Vec<(f32, f32)>,
    /// Reach: the tag's looping (0 plays once and holds, 1 loops, 2 back and forth); None in data
    /// converted before 2026-11-07 (then Active and Flash animations loop, as they used to).
    looping: Option<u8>,
}

impl Anim {
    fn sample(keys: &[(f32, f32)], t_ms: f32) -> Option<f32> {
        let first = keys.first()?;
        if t_ms <= first.0 {
            return Some(first.1);
        }
        for w in keys.windows(2) {
            if t_ms <= w[1].0 {
                let k = if w[1].0 > w[0].0 { (t_ms - w[0].0) / (w[1].0 - w[0].0) } else { 1.0 };
                return Some(w[0].1 + (w[1].1 - w[0].1) * k);
            }
        }
        keys.last().map(|k| k.1)
    }

    fn sample_pos(&self, t_ms: f32) -> Option<[f32; 2]> {
        let xs: Vec<(f32, f32)> = self.pos.iter().map(|k| (k.0, k.1[0])).collect();
        let ys: Vec<(f32, f32)> = self.pos.iter().map(|k| (k.0, k.1[1])).collect();
        Some([Self::sample(&xs, t_ms)?, Self::sample(&ys, t_ms)?])
    }

    fn sample_uv(&self, t_ms: f32) -> Option<[f32; 4]> {
        let first = self.uv.first()?;
        if t_ms <= first.0 {
            return Some(first.1);
        }
        for w in self.uv.windows(2) {
            if t_ms <= w[1].0 {
                let k = if w[1].0 > w[0].0 { (t_ms - w[0].0) / (w[1].0 - w[0].0) } else { 1.0 };
                return Some(std::array::from_fn(|i| w[0].1[i] + (w[1].1[i] - w[0].1[i]) * k));
            }
        }
        self.uv.last().map(|k| k.1)
    }
}

#[derive(Clone)]
struct W {
    path: String,
    parent: Option<usize>,
    text: bool,
    anchor: i32,
    ox: f32,
    oy: f32,
    gx: f32,
    gy: f32,
    sx: f32,
    sy: f32,
    flags: u32,
    shader: i32,
    ina: u8,
    inb: u8,
    cols: [Col; 6],
    scal: [u8; 6],
    cust: [f32; 4],
    img: Option<String>,
    font: u8,
    anims: [Option<String>; 6],
    states: Vec<(String, Vec<String>)>,
    /// Reach: state groups ('y' active, 'f' flashing, 'n' hidden; each kind holds when all its
    /// groups hold, a group when one of its states does), each a list of (inverted, state).
    rs: Vec<(char, Vec<(bool, u16)>)>,
    /// Reach: how each animation slot is driven (0 time, 1 input, 2 range input, 3 held at its
    /// start; +10 played in reverse).
    afn: [u8; 6],
    /// Reach: drawn once per item (4 = per grenade type).
    special: i32,
    /// Reach: sprites picked by the input / range input (flags bits 20 / 21).
    imgs: Vec<Option<String>>,
    /// The text's string id (numbers are "chud_out_*").
    str: Option<String>,
    /// Reach's blend mode (1 additive, 3 alpha blend).
    blend: u8,
    /// This art's own pixels per virtual pixel, when MCC upscaled it differently.
    art: Option<f32>,
}

#[derive(Default)]
struct Game {
    vw: f32,
    vh: f32,
    sfx: f32,
    sfy: f32,
    gren: f32,
    /// ODST: grenade anchors measured from the screen's top edge (Halo 3: the safe frame's).
    gren_screen_top: bool,
    sensor_r: f32,
    /// Reach: the motion sensor's centre (virtual pixels from the top left) for its anchor.
    sensor_at: Option<[f32; 2]>,
    colors: HashMap<u8, [f32; 4]>,
    /// Bitmap pixels per virtual pixel (Reach's MCC art is 2x: 0.5).
    art: f32,
    /// The virtual screen is the safe frame itself (Reach), not the screen with a margin.
    vsafe: bool,
    anims: HashMap<String, Anim>,
    blocks: HashMap<String, Vec<W>>,
    player: Option<String>,
    weapons: HashMap<String, String>,
}

#[derive(Default)]
pub struct G3Hud {
    games: HashMap<String, Game>,
    /// The game whose lines are being read.
    cur: String,
}

/// Reach's HUD (on since 2026-10-31: TagTool's Reach chud definitions, MCC 1080p screenshots).
const REACH_HUD: bool = true;

fn reach_hud_on() -> bool {
    REACH_HUD || (cfg!(test) && std::env::var("HUDTEST_REACH").is_ok())
}

const MIRROR_H: u32 = 1;
const MIRROR_V: u32 = 2;
const STRETCH: u32 = 2048;
/// Reach: the widget goes away when its intro ends.
const DIE_ON_ACTIVE: u32 = 1 << 22;
/// Reach: the art's border colour fills the rest of the screen (scope masks).
const EXTEND_BORDER: u32 = 1 << 23;
/// Reach: the frame engine-driven crosshair animations reach at full spread bloom (see draw_pass).
const REACH_BLOOM_FRAME: f32 = 50.0;
/// Reach: crosshair art is 4x the virtual screen (half the rest of the HUD's 2x art scale).
const REACH_CROSSHAIR_ART: f32 = 0.5;
/// Halo 3 / ODST: art scale of crosshair markers set far out by their origin (see draw_pass).
const GEN3_ORBIT_ART: f32 = 0.55;

fn hex(s: &str) -> [f32; 4] {
    let v = u32::from_str_radix(s, 16).unwrap_or(0);
    let c = |sh: u32| ((v >> sh) & 0xFF) as f32 / 255.0;
    [c(16), c(8), c(0), c(24)]
}

impl G3Hud {
    pub fn parse_line(&mut self, kind: &str, rest: &str) {
        let kv = h2data::parse_kv(rest);
        let f = |k: &str, d: f32| kv.get(k).and_then(|v| v.parse::<f32>().ok()).unwrap_or(d);
        let mut words = rest.split_whitespace();
        match kind {
            "g3game" => {
                let Some(name) = words.next() else { return };
                self.cur = name.to_string();
                let g = self.games.entry(name.to_string()).or_default();
                g.vw = f("vw", 1280.0);
                g.vh = f("vh", 720.0);
                g.sfx = f("sfx", 0.87);
                g.sfy = f("sfy", 0.87);
                g.gren = f("gren", 53.0);
                g.sensor_r = f("sensorr", 58.0);
                g.art = 1.0;
            }
            "g3layout" => {
                if let Some(g) = words.next().and_then(|n| self.games.get_mut(n)) {
                    g.art = f("art", 1.0);
                    g.vsafe = f("vsafe", 0.0) != 0.0;
                }
            }
            "g3color" => {
                let (Some(i), Some(c)) = (words.next().and_then(|v| v.parse::<u8>().ok()), words.next()) else { return };
                if let Some(g) = self.games.get_mut(&self.cur) {
                    g.colors.insert(i, hex(c));
                }
            }
            "g3anim" => {
                let Some(name) = words.next() else { return };
                let keys = |k: &str| -> Vec<(f32, f32)> {
                    kv.get(k).map_or(Vec::new(), |v| {
                        v.split(',').filter_map(|p| p.split_once(':')).filter_map(|(t, x)| Some((t.parse().ok()?, x.parse().ok()?))).collect()
                    })
                };
                let uv = kv.get("uv").map_or(Vec::new(), |v| {
                    v.split(',')
                        .filter_map(|p| p.split_once(':'))
                        .filter_map(|(t, x)| {
                            let n: Vec<f32> = x.split(';').filter_map(|c| c.parse().ok()).collect();
                            if n.len() != 4 {
                                return None;
                            }
                            Some((t.parse().ok()?, [n[0], n[1], n[2], n[3]]))
                        })
                        .collect()
                });
                let pos = kv.get("p").map_or(Vec::new(), |v| {
                    v.split(',')
                        .filter_map(|p| p.split_once(':'))
                        .filter_map(|(t, x)| {
                            let (a, b) = x.split_once(';')?;
                            Some((t.parse().ok()?, [a.parse().ok()?, b.parse().ok()?]))
                        })
                        .collect()
                });
                let looping = kv.get("loop").and_then(|v| v.parse().ok());
                let a = Anim { ms: f("ms", 1000.0), alpha: keys("a"), flash: keys("f"), uv, pos, rot: keys("r"), looping };
                if let Some(g) = self.games.get_mut(&self.cur) {
                    g.anims.insert(name.to_string(), a);
                }
            }
            "g3w" => {
                let (Some(block), Some(path)) = (words.next(), words.next()) else { return };
                let Some(g) = self.games.get_mut(&self.cur) else { return };
                let list = g.blocks.entry(block.to_string()).or_default();
                let parent = kv.get("parent").filter(|p| **p != "-").and_then(|p| list.iter().position(|w| w.path == *p));
                let cols: Vec<Col> = kv.get("cols").map_or(Vec::new(), |v| {
                    v.split(',').map(|c| if let Some(i) = c.strip_prefix('g') { Col::Global(i.parse().unwrap_or(0)) } else { Col::Rgba(hex(c)) }).collect()
                });
                let mut cs = [Col::Rgba([1.0; 4]); 6];
                for (i, c) in cols.iter().take(6).enumerate() {
                    cs[i] = *c;
                }
                let mut scal = [0u8; 6];
                if let Some(v) = kv.get("scal") {
                    for (i, s) in v.split(',').take(6).enumerate() {
                        scal[i] = s.parse().unwrap_or(0);
                    }
                }
                let mut cust = [0.0f32; 4];
                if let Some(v) = kv.get("cust") {
                    for (i, s) in v.split(',').take(4).enumerate() {
                        cust[i] = s.parse().unwrap_or(0.0);
                    }
                }
                let mut anims: [Option<String>; 6] = Default::default();
                if let Some(v) = kv.get("anim") {
                    for (i, a) in v.split(',').take(6).enumerate() {
                        anims[i] = (a != "-").then(|| a.to_string());
                    }
                }
                let rs = kv.get("rs").filter(|s| **s != "-").map_or(Vec::new(), |s| {
                    s.split('|')
                        .filter_map(|g| g.split_once(':'))
                        .map(|(k, ts)| {
                            let list = ts
                                .split('.')
                                .filter_map(|t| {
                                    let var = t.starts_with('v');
                                    t.trim_start_matches('v').parse::<u16>().ok().map(|i| (var, i))
                                })
                                .collect();
                            (k.chars().next().unwrap_or('y'), list)
                        })
                        .collect()
                });
                let mut afn = [0u8; 6];
                if let Some(v) = kv.get("afn") {
                    for (i, a) in v.split(',').take(6).enumerate() {
                        afn[i] = a.parse().unwrap_or(0);
                    }
                }
                let imgs = kv.get("imgs").map_or(Vec::new(), |v| v.split(',').map(|n| (n != "-").then(|| n.to_string())).collect());
                let states = kv.get("st").filter(|s| **s != "-").map_or(Vec::new(), |s| {
                    s.split(';')
                        .filter_map(|c| c.split_once(':'))
                        .map(|(cat, names)| (cat.to_string(), names.split('|').map(|n| n.to_string()).collect()))
                        .collect()
                });
                list.push(W {
                    path: path.to_string(),
                    parent,
                    text: f("text", 0.0) != 0.0,
                    anchor: f("anchor", -1.0) as i32,
                    ox: f("ox", 0.0),
                    oy: f("oy", 0.0),
                    gx: f("gx", 0.0),
                    gy: f("gy", 0.0),
                    sx: f("sx", 1.0),
                    sy: f("sy", 1.0),
                    flags: f("flags", 0.0) as u32,
                    shader: f("shader", -1.0) as i32,
                    ina: f("ina", 0.0) as u8,
                    inb: f("inb", 0.0) as u8,
                    cols: cs,
                    scal,
                    cust,
                    img: kv.get("img").filter(|v| **v != "-").map(|v| v.to_string()),
                    font: f("font", 8.0) as u8,
                    anims,
                    states,
                    rs,
                    afn,
                    special: f("special", 0.0) as i32,
                    imgs,
                    str: kv.get("str").filter(|v| **v != "-").map(|v| v.to_string()),
                    blend: f("blend", 3.0) as u8,
                    // Reach's empty-shield flash is 1x art (MCC redrew the rest at 2x): at the 2x scale
                    // it was a half-size copy of the bar inside the bar (user, 2026-11-08: "halo reaches
                    // shield when depleted shows a tiny version of the shield bar inside the regular
                    // one"); at 1x it covers the bar's raised middle, as in Reach.
                    art: kv.get("art").and_then(|v| v.parse().ok()).or_else(|| {
                        kv.get("img").is_some_and(|i| i.starts_with("reach_campaign_shield_flash")).then_some(1.0)
                    }),
                });
            }
            "g3sensor" => {
                if let Some(g) = words.next().and_then(|n| self.games.get_mut(n)) {
                    g.sensor_at = Some([f("x", 88.0), f("y", 656.0)]);
                    g.sensor_r = f("r", g.sensor_r);
                }
            }
            "g3grenade_top" => {
                if let Some(g) = words.next().and_then(|n| self.games.get_mut(n)) {
                    g.gren_screen_top = true;
                }
            }
            "g3player" => {
                if let (Some(g), Some(b)) = (self.games.get_mut(&self.cur), words.next()) {
                    g.player = Some(b.to_string());
                }
            }
            "g3weapon" => {
                if let (Some(g), Some(k), Some(b)) = (self.games.get_mut(&self.cur), words.next(), words.next()) {
                    g.weapons.insert(k.to_string(), b.to_string());
                }
            }
            _ => {}
        }
    }

    /// The game and HUD block for a gun, if its game's HUD has one. Reach's isn't drawn yet: its
    /// art scale, animation slots and state triggers aren't worked out (MODLOG), so Reach guns
    /// keep Halo 2's HUD.
    pub fn weapon_block(&self, weapon: usize) -> Option<(&str, &str)> {
        let w = h2data::weapons().get(weapon)?;
        if w.game == "reach" && !reach_hud_on() {
            return None;
        }
        let g = self.games.get(&w.game)?;
        g.weapons.get(&w.key).map(|b| (w.game.as_str(), b.as_str()))
    }
}

/// When each widget became visible (for its Active animation), keyed by game/block/path.
static SHOWN_SINCE: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
/// When the HUD came up (and its last frame): widgets appearing after it has settled skip their
/// boot-up flash (Reach's grenade pictures replayed theirs on every frag / plasma swap and were
/// gone for a second: user, 2026-11-07, "sometimes they disappear on the HUD").
static HUD_UP: Mutex<Option<(Instant, Instant)>> = Mutex::new(None);
const HUD_SETTLE_SECS: f32 = 3.0;

/// The current states, by category, as the tags name them.
struct States {
    on: HashMap<&'static str, Vec<&'static str>>,
}

impl States {
    /// Names compare without case (ODST writes "720P_Fullscreen", Halo 3 "720p_Fullscreen").
    fn has(&self, cat: &str, name: &str) -> bool {
        self.on.get(cat).is_some_and(|v| v.iter().any(|n| n.eq_ignore_ascii_case(name)))
    }
}

fn current_states(st: &HudState, armed: &'static str, g: &HudGun) -> States {
    let mut on: HashMap<&'static str, Vec<&'static str>> = HashMap::new();
    on.insert("Game_State", vec!["Campaign_Solo"]);
    on.insert("Skin_State", vec!["Spartan"]);
    on.insert("Window_State", vec!["720p_Fullscreen"]);
    on.insert("Hindsight_State", vec!["Sensor_Range_25m"]);
    on.insert("Unit_Zoom_State", vec![match st.zoom {
        0 => "Unzoomed",
        1 => "Zoom_Lvl_1",
        _ => "Zoom_Lvl_2",
    }]);
    on.insert("Unit_Armed_State", vec![if st.left.is_some() { "Dual_Wielding" } else { "Single_Wielding" }]);
    let mut misc = vec!["Motion_Sensor_Enabled", "First_Person", "Shield_Available", "Binoculars_Disabled"];
    misc.push(if st.grenade_sel == 1 { "Human_Gren_Selected" } else { "Plasma_Gren_Selected" });
    on.insert("Unit_Misc_State", misc);
    on.insert("Weapon_Armed_State", vec![armed]);
    on.insert("Weapon_Crosshair_State", vec![if st.red { "Enemy" } else { "Normal" }]);
    let mut hidden = Vec::new();
    if st.zoom > 0 {
        hidden.push("Zoomed");
    }
    on.insert("Hidden_State", hidden);
    // Flashes.
    let mut wf = Vec::new();
    let low_loaded = (g.mag_max / 4).max(1);
    if g.uses_battery {
        if g.battery <= 0.25 {
            wf.push("Battery_Low");
        }
        if g.battery <= 0.0 {
            wf.push("Battery_Empty");
        }
    } else if g.mag_max > 0 {
        if g.mag <= low_loaded {
            wf.push("Ammo_Loaded_Low");
        }
        if g.mag == 0 {
            wf.push("Ammo_Loaded_Empty");
        }
        if g.reserve <= g.mag_max {
            wf.push("Ammo_Reserve_Low");
        }
        if g.reserve == 0 {
            wf.push("Ammo_Reserve_Empty");
        }
    }
    if g.overheated || g.heat > 0.8 {
        wf.push("Overheating");
    }
    on.insert("Weapon_Flash", wf);
    let mut nf = Vec::new();
    if st.shield < 0.25 {
        nf.push("Shield_Low");
    }
    if st.shield <= 0.0 {
        nf.push("Shield_Empty");
    }
    if st.frag == 0 {
        nf.push("Frag_Empty");
    }
    if st.plasma == 0 {
        nf.push("Plasma_Empty");
    }
    // ODST's health bar: one band at a time (each has its own flashing copy of the bar); the
    // last once the shield is gone and the body is being hit.
    let v = vitality(st);
    if st.shield <= 0.0 {
        nf.push("Health_Critical");
    } else if v < 0.55 {
        nf.push("Health_Major");
    } else if v < 0.85 {
        nf.push("Health_Minor");
    }
    on.insert("Non_Weapon_Flash", nf);
    States { on }
}

/// (visible, flashing) for a widget's states.
fn check(w: &W, s: &States) -> (bool, bool) {
    let mut flashing = false;
    for (cat, names) in &w.states {
        match cat.as_str() {
            "Weapon_Flash" | "Non_Weapon_Flash" => {
                if names.iter().any(|n| s.has(cat, n)) {
                    flashing = true;
                }
            }
            "Hidden_State" => {
                if names.iter().any(|n| s.has(cat, n)) {
                    return (false, false);
                }
            }
            _ => {
                if !names.iter().any(|n| s.has(cat, n)) {
                    return (false, false);
                }
            }
        }
    }
    (true, flashing)
}

struct Ctx<'a> {
    hud: &'a HudData,
    st: &'a HudState,
    g: &'a Game,
    fr: &'a mut Frame,
    /// Screen pixels per virtual pixel (Reach: across and down, its virtual screen squeezed
    /// into the safe frame).
    k: f32,
    kx: f32,
    ky: f32,
    /// Safe frame: left, right, top, bottom.
    win: [f32; 4],
    /// The virtual screen's top and left edges.
    top: f32,
    left: f32,
    shown: HashMap<String, Instant>,
    seen: Vec<String>,
    /// The HUD has been up past its boot-up (HUD_SETTLE_SECS).
    settled: bool,
}

impl Ctx<'_> {
    fn anchor(&self, a: i32, parent: Option<[f32; 2]>) -> [f32; 2] {
        let [l, r, t, b] = self.win;
        let cx = self.st.w * 0.5;
        match a {
            0 => [l, t],
            1 => [r, t],
            2 => [r, b],
            3 => [l, b],
            4 => [cx, self.st.crosshair_y],
            5 | 36 => [cx, t],
            6..=9 => [l + (a - 6) as f32 * self.g.gren * self.k, if self.g.gren_screen_top { self.top } else { t }],
            12 => parent.unwrap_or([cx, self.st.h * 0.5]),
            // Reach's motion sensor anchor: a fixed point of the virtual screen.
            50 => {
                let p = self.g.sensor_at.unwrap_or([88.0, 656.0]);
                if self.g.vsafe {
                    [l + p[0] * self.kx, t + p[1] * self.ky]
                } else {
                    [self.left + p[0] * self.k, self.top + p[1] * self.k]
                }
            }
            // Reach: backpack weapon (top right, under the gun), grenades (top left), equipment.
            51 => [r, t],
            52 | 53 => [l, t],
            14 => [r, t],
            23 => [cx, b],
            _ => [cx, self.st.h * 0.5],
        }
    }

    fn color(&self, c: Col) -> [f32; 4] {
        match c {
            Col::Rgba(v) => v,
            Col::Global(i) => self.g.colors.get(&i).copied().unwrap_or([1.0; 4]),
        }
    }
}

/// External inputs (chdt External Input enum).
/// Chief's whole vitality, 0..1: shield and body by their Halo 2 points (70 + 30). ODST's one bar
/// (the Rookie's health, under the compass) shows this: ODST has stamina instead of shields, and
/// with the body alone the bar sat full while the shield drained and refilled (user, 2026-11-06:
/// "odst hud shields not showing depletion or regeneration").
fn vitality(st: &HudState) -> f32 {
    let (s, b) = (crate::H2_SHIELD_VITALITY, crate::H2_BODY_VITALITY);
    ((st.shield.clamp(0.0, 1.0) * s + st.body.clamp(0.0, 1.0) * b) / (s + b)).clamp(0.0, 1.0)
}

fn input(id: u8, st: &HudState, g: &HudGun, gren_type: Option<usize>, odst: bool) -> f32 {
    match id {
        1 => 1.0,
        4 | 5 if odst => vitality(st) * 255.0,
        4 => st.body * 255.0,
        5 => st.body * 255.0,
        6 => st.shield.clamp(0.0, 1.0) * 255.0,
        7 => st.shield_shown.max(st.shield).clamp(0.0, 1.0) * 255.0,
        8 => g.mag as f32,
        9 => if g.uses_battery { (g.battery * 100.0).round() } else { g.reserve as f32 },
        10 => g.heat * 255.0,
        11 => g.battery * 255.0,
        13 => if st.red { 1.0 } else { 0.0 },
        14 => 1.0,
        // Halo 3: the weapon's charge-up (the Spartan Laser's reticle turns with it), camera yaw.
        16 => g.charge,
        28 => st.yaw,
        15 => match gren_type {
            Some(0) => st.frag as f32,
            Some(1) => st.plasma as f32,
            _ => 0.0,
        },
        49 => 25.0,
        // Reach: camera yaw (0..1), the grenade type a collection is drawn for, the selected type.
        120 => st.yaw,
        121 => gren_type.unwrap_or(0) as f32,
        123 => if st.grenade_sel == 1 { 0.0 } else { 1.0 },
        // Reach: clip / total ammo as fractions (the text widgets show the counts).
        108 => if g.mag_max > 0 { g.mag as f32 / g.mag_max as f32 } else { g.battery },
        109 => if g.mag_max > 0 { (g.reserve as f32 / (g.mag_max as f32 * 4.0)).min(1.0) } else { g.battery },
        _ => 0.0,
    }
}

/// How many rounds a Reach ammo strip holds (Img::max_fill), once per image.
fn fill_steps(name: &str, im: &crate::hud2::Img) -> u32 {
    static CACHE: Mutex<Option<HashMap<String, u32>>> = Mutex::new(None);
    let Ok(mut c) = CACHE.lock() else { return im.max_fill() };
    *c.get_or_insert_with(HashMap::new).entry(name.to_string()).or_insert_with(|| im.max_fill())
}

/// An input as an animation position (0..1).
fn input_frac(id: u8, v: f32) -> f32 {
    match id {
        4..=7 | 10 | 11 => v / 255.0,
        _ => v,
    }
    .clamp(0.0, 1.0)
}

/// Reach's widget states (TagTool ChudStateEnumReach; the tags' trigger indices). Only the ones
/// the mod can know; the rest (multiplayer, scripts, fireteams, vehicles...) are false.
fn reach_state(id: u16, st: &HudState, armed: &str, g: &HudGun, gren: Option<usize>) -> bool {
    let low_loaded = (g.mag_max / 4).max(1);
    // The grenade type a "Grenades" collection is being drawn for (0 frag, 1 plasma).
    let selected = if st.grenade_sel == 1 { 0 } else { 1 };
    let gren_count = |t: usize| if t == 0 { st.frag } else { st.plasma };
    match id {
        1 => true,                        // WideFull (16:9 full screen)
        21 => true,                       // Spartan
        24 => true,                       // FirstPersonCamera
        26 => st.body < 0.75,             // HealthMinorDamage
        27 => st.body < 0.5,              // HealthMediumDamage
        28 => st.body < 0.25,             // HealthHeavyDamage
        29 => st.shield < 0.75,           // ShieldsMinorDamage
        30 => st.shield < 0.5,            // ShieldsMediumDamage
        31 => st.shield <= 0.0,           // ShieldsHeavyDamage (empty: the red outline flashes)
        32 => true,                       // HasShields
        39 => true,                       // SensorRange25m
        43 => st.left.is_none(),          // IsSingleWielding
        44 => st.left.is_some(),          // IsDualWielding
        47 => true,                       // MotionTrackerEnabled
        50 => true,                       // BinocularsNotActive
        52 => true,                       // EquipmentInactive
        56 => true,                       // LasingDisabled
        67 => g.mag > 0 || (g.uses_battery && g.battery > 0.0), // AirstrikeEnabled (Target Locator ready)
        82 => st.back.is_none(),          // BackpackWeaponUnavailable
        83 => st.zoom > 0,                // Zoomed
        84 => st.zoom == 0,               // Unzoomed
        85 => st.zoom == 1,               // ZoomLvl1
        86 => st.zoom >= 2,               // ZoomLvl2
        93 => gren.is_some_and(|t| t == selected),            // GrenadeSelected
        94 => gren.is_some_and(|t| t != selected),            // GrenadeUnselected
        96 => gren.is_some_and(|t| gren_count(t) == 0),       // GrenadeEmpty
        97 => armed == "Right_Hand",      // WeaponIsRightHand
        98 => armed == "Left_Hand",       // WeaponIsLeftHand
        99 => armed == "Backpack",        // WeaponIsBackpacked
        100 => !st.red,                   // CrosshairNormal
        102 => st.red,                    // CrosshairEnemy
        103 => st.red && st.head,         // CrosshairEnemyHeadshot
        107 => g.mag_max > 0 && g.mag <= low_loaded,          // AmmoLoadedLow
        108 => g.mag_max > 0 && g.mag == 0,                   // AmmoLoadedEmpty
        109 => g.mag_max > 0 && g.reserve <= g.mag_max,       // AmmoReserveLow
        110 => g.mag_max > 0 && g.reserve == 0,               // AmmoReserveEmpty
        111 => g.uses_battery && g.battery <= 0.25,           // BatteryLow
        112 => g.uses_battery && g.battery <= 0.0,            // BatteryEmpty
        113 => g.overheated,              // Overheating
        116 => true,                      // LockUnavailable
        118 => true,                      // LockedOnUnavailable
        157 | 158 | 159 => true,          // PlayerActive / Alive / IsMe
        178 => true,                      // CampaignSolo
        _ => false,
    }
}

/// (visible, flashing) for a Reach widget: Active, Flash and Hidden are each an AND of groups,
/// each group an OR of (possibly inverted) states.
fn reach_check(w: &W, st: &HudState, armed: &str, g: &HudGun, gren: Option<usize>) -> (bool, bool) {
    let all = |kind: char| -> Option<bool> {
        let mut any_group = false;
        for (k, list) in &w.rs {
            if *k != kind {
                continue;
            }
            any_group = true;
            if !list.iter().any(|(inv, i)| reach_state(*i, st, armed, g, gren) != *inv) {
                return Some(false);
            }
        }
        any_group.then_some(true)
    };
    if all('y') == Some(false) || all('n') == Some(true) {
        return (false, false);
    }
    (true, all('f') == Some(true))
}

/// Draws the game's HUD for the right-hand gun: the player's block, then the guns' blocks (right
/// hand, left hand, holstered). Returns false when the game has no HUD data.
pub fn draw(hud: &HudData, g3: &G3Hud, st: &HudState, game: &str, top: &str, fr: &mut Frame) -> bool {
    let Some(g) = g3.games.get(game) else { return false };
    let k = st.h / g.vh.max(1.0);
    let (vw, vh) = (g.vw * k, g.vh * k);
    let (ox, oy) = ((st.w - vw) * 0.5, (st.h - vh) * 0.5);
    let win = [
        ox + vw * (1.0 - g.sfx) * 0.5,
        ox + vw - vw * (1.0 - g.sfx) * 0.5,
        oy + vh * (1.0 - g.sfy) * 0.5,
        oy + vh - vh * (1.0 - g.sfy) * 0.5,
    ];
    let (kx, ky) = if g.vsafe { (k * g.sfx, k * g.sfy) } else { (k, k) };
    let shown = SHOWN_SINCE.lock().ok().and_then(|mut s| s.take()).unwrap_or_default();
    let settled = match HUD_UP.lock() {
        Ok(mut g) => {
            let now = Instant::now();
            let since = match *g {
                Some((since, last)) if now.duration_since(last).as_secs_f32() < 1.0 => since,
                _ => now,
            };
            *g = Some((since, now));
            now.duration_since(since).as_secs_f32() > HUD_SETTLE_SECS
        }
        Err(_) => false,
    };
    let mut c = Ctx { hud, st, g, fr, k, kx, ky, win, top: oy, left: ox, shown, seen: Vec::new(), settled };
    let Some(right) = st.right else { return false };
    if let Some(p) = &g.player {
        draw_block(&mut c, game, p, "Right_Hand", &right);
    }
    draw_block(&mut c, game, top, "Right_Hand", &right);
    if let Some(l) = st.left {
        if let Some((_, lb)) = g3.weapon_block(l.weapon).filter(|(lg, _)| *lg == game) {
            draw_block(&mut c, game, lb, "Left_Hand", &l);
        }
    }
    if let Some(b) = st.back {
        if let Some((_, bb)) = g3.weapon_block(b.weapon).filter(|(bg, _)| *bg == game) {
            draw_block(&mut c, game, bb, "Backpack", &b);
        }
    }
    // Forget widgets that went away (their Active animations restart when they come back).
    let seen = std::mem::take(&mut c.seen);
    c.shown.retain(|key, _| seen.contains(key));
    if let Ok(mut s) = SHOWN_SINCE.lock() {
        *s = Some(c.shown);
    }
    true
}

/// Reach's motion sensor is drawn as a tilted disc: MCC shows it 220 x 154 px at 1080p where its
/// art is round (Halopedia HTMCCHR-M247THUD), so everything under its anchor is squashed down.
const REACH_SENSOR_TILT: f32 = 0.7;

fn draw_block(c: &mut Ctx, game: &str, block: &str, armed: &'static str, gun: &HudGun) {
    let Some(list) = c.g.blocks.get(block) else { return };
    let states = current_states(c.st, armed, gun);
    // Reach draws its "Grenades" collections once per grenade type (frag 0, plasma 1).
    let per_grenade = list.iter().any(|w| w.parent.is_none() && w.special == 4);
    let passes: &[Option<usize>] = if per_grenade { &[None, Some(0), Some(1)] } else { &[None] };
    for &gren in passes {
        draw_pass(c, game, block, armed, gun, &states, gren);
    }
}

fn draw_pass(c: &mut Ctx, game: &str, block: &str, armed: &'static str, gun: &HudGun, states: &States, gren: Option<usize>) {
    let Some(list) = c.g.blocks.get(block) else { return };
    let reach = c.g.vsafe;
    let now = Instant::now();
    // Each widget's point, and whether it's visible (a collection hides its children).
    let mut points: Vec<Option<[f32; 2]>> = vec![None; list.len()];
    let mut visible = vec![false; list.len()];
    // Halo 3's glass scopes (Beam Rifle, Carbine, Fuel Rod): collections with a distortion widget
    // (shader 20). The game blurs the scene behind their frame; the mod can't, so the glass is a
    // light haze and the frame's colourless art a faint one (drawn black it was a near-opaque frame
    // over the view: user, 2026-11-01 "halo 3s beam rifle scope in still broken").
    let glass: Vec<usize> = list.iter().filter(|w| w.shader == 20).filter_map(|w| w.parent).collect();
    // Halo 3 / ODST scope collections (a scope mask, glass, or shown only zoomed): drawn inside the
    // safe frame like Reach's whole HUD. Measured on an MCC 1080p Beam Rifle shot: its heat meters
    // 570 px from the centre where the full scale put them at 654 (436 virtual px x 1.5; x 0.87 =
    // 569), its brackets 390 px tall against 446.
    let scope: Vec<usize> = if reach {
        Vec::new()
    } else {
        (0..list.len())
            .filter(|&i| {
                list[i].parent.is_none()
                    && (list[i].states.iter().any(|(_, v)| v.iter().any(|x| x.starts_with("Zoom_Lvl")))
                        || list.iter().any(|w| w.parent == Some(i) && (w.shader == 20 || (w.flags & 4 != 0 && w.flags & 3 == 3))))
            })
            .collect()
    };
    for (i, w) in list.iter().enumerate() {
        // A per-grenade collection draws only in the grenade passes, everything else only once.
        let top = w.parent.unwrap_or(i);
        if (list[top].special == 4) != gren.is_some() {
            continue;
        }
        let (vis, flashing) = if w.rs.is_empty() { check(w, states) } else { reach_check(w, c.st, armed, gun, gren) };
        let parent_ok = w.parent.is_none_or(|p| visible[p]);
        if !vis || !parent_ok || w.anchor == 99 {
            continue;
        }
        // Reach's tilted motion sensor.
        let tilt = if reach && list[top].anchor == 50 { REACH_SENSOR_TILT } else { 1.0 };
        let parent_pt = w.parent.and_then(|p| points[p]);
        // Reach: a collection's scale carries to its widgets' offsets and sizes (the stowed
        // weapon's panel is a half-size copy).
        let (psx, psy) = match w.parent {
            Some(pi) if reach => (list[pi].sx, list[pi].sy),
            Some(pi) if scope.contains(&pi) => (c.g.sfx, c.g.sfy),
            None if scope.contains(&i) => (c.g.sfx, c.g.sfy),
            _ => (1.0, 1.0),
        };
        // Reach's crosshair (anchor 4): its 720-line virtual screen is scaled to the whole screen
        // height (not squeezed into the safe frame) and its art is 4x (MCC's Reach reticles are
        // 4K-ready). Measured on MCC's 1080p Steam shot of the AR at rest: ring 87 px across, ticks
        // 10.5-22.5 px from the centre; the old 2x / safe-frame scale drew it about twice that size
        // (user, 2026-11-06: "reach weapons crosshairs are still incorrect").
        let cross = reach && w.anchor == 4;
        let (kx, ky) = if cross { (c.st.h / 720.0, c.st.h / 720.0) } else { (c.kx, c.ky) };
        let p = if w.anchor < 0 {
            parent_pt
        } else {
            let a = c.anchor(w.anchor, parent_pt);
            Some([a[0] + w.ox * psx * kx, a[1] + w.oy * psy * ky])
        };
        points[i] = p;
        visible[i] = true;
        if w.parent.is_none() {
            continue; // collections have no art
        }
        // The Focus Rifle scope's outer pair of brackets at the screen's sides (and their overheat
        // flashes there) are left out: user, 2026-11-07, "focus rifle doesn't need the 2 extra
        // bars on the side of the zoom in". Its inner heat and battery arcs stay.
        if reach && block == "focus_rifle" && w.img.as_deref().is_some_and(|m| m.contains("scope_meter_border") || m.contains("scope_overheat_border")) {
            continue;
        }
        let key = format!("{game}/{block}/{}/{armed}/{gren:?}", w.path);
        c.seen.push(key.clone());
        // Offline renders (HUDTEST_AGE=<s>): widgets as if shown that long ago (past their boot-up).
        let shown_at = if cfg!(test) {
            let age = std::env::var("HUDTEST_AGE").ok().and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
            now.checked_sub(std::time::Duration::from_secs_f32(age)).unwrap_or(now)
        } else {
            now
        };
        let boot = w.anims[0].as_deref().is_some_and(|n| n.contains("boot"));
        let shown_at = if boot && c.settled && !cfg!(test) { now.checked_sub(std::time::Duration::from_secs(60)).unwrap_or(now) } else { shown_at };
        let since = *c.shown.entry(key).or_insert(shown_at);
        let t_ms = now.duration_since(since).as_secs_f32() * 1000.0;
        let anim = |slot: usize| w.anims[slot].as_ref().and_then(|n| c.g.anims.get(n));
        // The grenade slot the widget's collection sits in (Halo 3: frag 6, plasma 7, ...;
        // Reach: the pass's grenade type).
        let gren_type = gren.or_else(|| {
            w.parent.and_then(|pi| match list[pi].anchor {
                6 => Some(0),
                7 => Some(1),
                8 => Some(2),
                9 => Some(3),
                _ => None,
            })
        });
        let odst = game == "odst";
        let ext = [input(w.ina, c.st, gun, gren_type, odst), input(w.inb, c.st, gun, gren_type, odst)];
        let mut alpha = 1.0f32;
        let mut flash = 0.0;
        let mut uvwin: Option<[f32; 4]> = None;
        // Reach: a position offset (virtual pixels) and a turn (degrees) from the animation.
        let mut shift = [0.0f32; 2];
        let mut turn = 0.0f32;
        if reach {
            // Reach: Initializing plays once when the widget appears, then Active (looped in
            // time, or following its input; no animation = fully on), or the widget dies there
            // ("die on active": the boot-up lines). Flashing replaces it while a flash state
            // holds. Measured: MCC's shield panel at 0.41 alpha = its Active "dim_lines" 0.4.
            let pos = |slot: usize, a: &Anim, t: f32, looped: bool| -> f32 {
                let f = w.afn[slot];
                // An input-driven animation whose input the tag leaves at "zero" is fed by the
                // engine: the crosshair's bloom. At rest it is frame 0 (MCC's 1080p AR shot: a
                // bright circle, faint ticks 10-22 px from the centre; 2026-11-06, the old frame 50
                // showed every reticle fully bloomed: circle dimmed, ticks pushed out); the gun's
                // spread bloom opens it up to REACH_BLOOM_FRAME.
                let bloom_frame = gun.bloom.clamp(0.0, 1.0) * REACH_BLOOM_FRAME;
                let mut x = match f % 10 {
                    1 if w.ina == 0 => bloom_frame.min(a.ms),
                    2 if w.inb == 0 => bloom_frame.min(a.ms),
                    1 => input_frac(w.ina, ext[0]) * a.ms,
                    2 => input_frac(w.inb, ext[1]) * a.ms,
                    3 => 0.0,
                    // A turn-only animation that doesn't loop sets the widget's orientation: where
                    // it ends. The Focus Rifle scope's right heat arc (keyed +90 -> -90 over 1 s)
                    // swept half a turn every time you zoomed (user, 2026-11-07: "the one on the
                    // right spins"); at -90 it mirrors the left arc, as Halo 3's does.
                    _ if looped && a.looping == Some(0) && !a.rot.is_empty() && a.alpha.is_empty() && a.pos.is_empty() && a.uv.is_empty() => a.ms,
                    // Time-driven: as the tag says (looping, back and forth, or once and held).
                    _ if looped && a.ms > 0.0 => match a.looping {
                        Some(0) => t.min(a.ms),
                        Some(2) => {
                            let x = t % (2.0 * a.ms);
                            if x > a.ms { 2.0 * a.ms - x } else { x }
                        }
                        _ => t % a.ms,
                    },
                    _ => t.min(a.ms),
                };
                if f >= 10 {
                    x = a.ms - x;
                }
                x
            };
            let init_ms = anim(0).map_or(0.0, |a| a.ms);
            let initializing = anim(0).is_some_and(|_| t_ms < init_ms);
            let die = w.flags & DIE_ON_ACTIVE != 0 || list[top].flags & DIE_ON_ACTIVE != 0;
            if !initializing && die {
                continue;
            }
            match (initializing, anim(0), anim(1)) {
                (true, Some(a), _) => {
                    if let Some(v) = Anim::sample(&a.alpha, pos(0, a, t_ms, false)) {
                        alpha = v;
                    }
                }
                (_, _, Some(a)) => {
                    if let Some(v) = Anim::sample(&a.alpha, pos(1, a, (t_ms - init_ms).max(0.0), true)) {
                        alpha = v;
                    }
                }
                _ => {}
            }
            {
                let (slot, x) = if initializing { (0, t_ms) } else { (1, (t_ms - init_ms).max(0.0)) };
                if let Some(a) = anim(slot) {
                    let x = pos(slot, a, x, slot == 1);
                    if let Some(p) = a.sample_pos(x) {
                        shift = p;
                    }
                    if let Some(r) = Anim::sample(&a.rot, x) {
                        turn = r;
                    }
                }
            }
            // A texture window (the compass) follows its animation's input from the start.
            for slot in [1, 0] {
                if let Some(a) = anim(slot).filter(|a| !a.uv.is_empty()) {
                    uvwin = a.sample_uv(pos(slot, a, (t_ms - if slot == 1 { init_ms } else { 0.0 }).max(0.0), slot == 1));
                    break;
                }
            }
            if flashing {
                if let Some(a) = anim(2) {
                    let x = pos(2, a, t_ms, true);
                    if let Some(v) = Anim::sample(&a.alpha, x) {
                        alpha = v;
                    }
                    flash = Anim::sample(&a.flash, x).unwrap_or(0.0);
                } else {
                    flash = 0.5 + 0.5 * (c.st.time * std::f32::consts::TAU * 2.0).sin();
                }
            }
        } else {
            // Halo 3 / ODST: Active's turn, played once and held (the Carbine's zoom ticks settle
            // 33 degrees in 0.2 s). Driven by its input when the tag says so (the Spartan Laser's
            // reticle by the charge, its zoomed ring by the camera's yaw).
            // A timed swing of half a turn or more starts at its end: the Beam Rifle's right heat
            // meter is keyed +90 -> -90 over 1 s, which spun it on every zoom (user, 2026-11-06);
            // Halo 3 shows it still, mirroring the left one (constant -90).
            let init_ms = anim(0).map_or(0.0, |a| a.ms);
            if let Some(a) = anim(1) {
                let swing = match (a.rot.first(), a.rot.last()) {
                    (Some(f), Some(l)) => (l.1 - f.1).abs(),
                    _ => 0.0,
                };
                let x = match w.afn[1] % 10 {
                    1 => input_frac(w.ina, ext[0]) * a.ms,
                    2 => input_frac(w.inb, ext[1]) * a.ms,
                    3 => 0.0,
                    _ if swing >= 179.0 => a.ms,
                    _ => (t_ms - init_ms).max(0.0).min(a.ms),
                };
                if let Some(r) = Anim::sample(&a.rot, x) {
                    turn = r;
                }
            }
            // Initializing plays once when the widget appears (the boot-up wipes), then Active.
            let init = anim(0).filter(|a| t_ms < a.ms && !a.alpha.is_empty());
            alpha = match init {
                Some(a) => Anim::sample(&a.alpha, t_ms).unwrap_or(1.0),
                None => anim(1).and_then(|a| Anim::sample(&a.alpha, (t_ms - anim(0).map_or(0.0, |a| a.ms)).max(0.0))).unwrap_or(1.0),
            };
            if flashing {
                if let Some(a) = anim(2) {
                    let tt = if a.ms > 0.0 { t_ms % a.ms } else { 0.0 };
                    if let Some(v) = Anim::sample(&a.alpha, tt) {
                        alpha = v;
                    }
                    flash = Anim::sample(&a.flash, tt).unwrap_or(0.0);
                } else {
                    flash = 0.5 + 0.5 * (c.st.time * std::f32::consts::TAU * 2.0).sin();
                }
            }
        }
        // The full-screen warning flashes ("stretch" art at the centre anchor) aren't drawn yet.
        if alpha <= 0.004 || (w.flags & STRETCH != 0 && w.anchor == 13) {
            continue;
        }
        let Some(p) = p.map(|p| [p[0] + shift[0] * kx, p[1] + shift[1] * ky]) else { continue };
        let scalar = |src: u8| -> f32 {
            match src {
                0 => ext[0],
                1 => ext[1],
                2..=5 => w.cust[(src - 2) as usize],
                6 => flash,
                8 => 1.0,
                _ => 0.0,
            }
        };
        let sc = w.scal.map(scalar);
        let mut cols = w.cols.map(|x| c.color(x));
        // Halo 3 / ODST grenade types Chief can't carry (spike, firebomb): greyed out (user,
        // 2026-11-01: "grey out the spike grenades and flame grenades").
        let greyed = !reach && matches!(gren_type, Some(2 | 3));
        if greyed {
            for col in cols.iter_mut() {
                let l = 0.3 * col[0] + 0.59 * col[1] + 0.11 * col[2];
                *col = [l, l, l, col[3]];
            }
            alpha *= 0.35;
        }
        // The glass scopes: the distortion widget as a light haze, the frame's colourless art faint.
        let in_glass = !reach && w.parent.is_some_and(|pi| glass.contains(&pi));
        let mut shader_override = None;
        if in_glass && w.shader == 20 {
            cols[0] = [0.78, 0.8, 0.84, 1.0];
            shader_override = Some(9);
            alpha *= 0.22;
        } else if in_glass && w.shader == 0 && w.cols.iter().all(|x| c.color(*x)[..3].iter().all(|v| *v == 0.0)) {
            cols[0] = [0.85, 0.87, 0.9, 1.0];
            shader_override = Some(9);
            alpha *= 0.1;
        }
        // Reach's weapon pictures: glyphs of MCC's icon font (font 6; the string id names the gun),
        // packed as images by the converter (ReachIcons.cs). Drawn as art in the widget's colour,
        // centred on its point (as MCC's: clear of the ammo bar below, the count over its top).
        let glyph = if reach && w.text && w.font == 6 {
            w.str.as_deref().map(|s| format!("reach_glyph_{s}")).filter(|n| c.hud.images.contains_key(n))
        } else {
            None
        };
        if glyph.is_some() {
            shader_override = Some(9);
        }
        if w.text && glyph.is_none() {
            // Reach's number widgets read the ammo fractions; they show counts.
            let mut sc = sc;
            if w.scal[0] == 0 {
                sc[0] = match w.ina {
                    108 => gun.mag as f32,
                    109 => if gun.uses_battery { (gun.battery * 100.0).round() } else { gun.reserve as f32 },
                    // Battery and heat as percentages (Halo 3 showed the meter's 0..255: "204 charge").
                    11 => (gun.battery * 100.0).round(),
                    10 => (gun.heat * 100.0).round(),
                    _ => sc[0],
                };
            }
            // Reach's few fixed labels (string ids from its hud_messages).
            let label = w.str.as_deref().and_then(|s| match s {
                "10m" | "25m" | "75m" | "150m" => Some(s.to_string()),
                "warning" => Some("WARNING".to_string()),
                _ => None,
            });
            if w.flags & (1 << 16) == 0 && label.is_none() {
                continue;
            }
            draw_text(c, w, p, &cols, &sc, alpha, label.as_deref());
            continue;
        }
        // The sprite: Reach can pick it by an input (the grenade type's schematic).
        let img = if glyph.is_some() {
            glyph.clone()
        } else if w.flags & (3 << 20) != 0 && !w.imgs.is_empty() {
            let v = if w.flags & (1 << 21) != 0 { ext[1] } else { ext[0] };
            w.imgs.get(v.max(0.0) as usize).cloned().flatten().or_else(|| w.img.clone())
        } else {
            w.img.clone()
        };
        // Halo 3's battery meters with no art of their own (the Energy Sword's, the Gravity
        // Hammer's: an empty outline) use the Beam Rifle's identical energy meter.
        let img = img.or_else(|| {
            (!reach && w.shader == 4 && w.ina == 11).then(|| format!("{game}_energy_meter_right_0")).filter(|n| c.hud.images.contains_key(n))
        });
        let Some(img) = img else { continue };
        let Some(im) = c.hud.images.get(&img) else { continue };
        // ODST's health bar (the Rookie's, under the compass) is faint by design: art alpha <= 0.67,
        // local 0.7, dimmed to 0.6 = ~0.28 gold, which over the visor band and Elden Ring's bright
        // skies read as an empty frame (user, 2026-11-06: "odst hud does not show health (just a
        // blank bar)"). Drawn undimmed, its lit part at the art's own alpha.
        let odst_bar = game == "odst" && img.starts_with("odst_health_bar");
        if odst_bar {
            alpha = (alpha / 0.6).min(1.0);
        }
        // Shaders the mod doesn't draw: Reach's unmapped ones (turbulence, texture cams,
        // emblems...) and distortion / blur outside the glass scopes (20: drawn raw it was a yellow
        // sheet over the Halo 3 Beam Rifle's and Fuel Rod's zoom, purple hexagons on the Carbine's).
        if (reach && w.shader < 0) || (w.shader == 20 && shader_override.is_none()) {
            continue;
        }
        // Halo 3 / ODST crosshair markers placed far out by their origin (the Spartan Laser's charge
        // triangle, origin -10: it rides the reticle's ring) are MCC's 2x art: at full size it sat
        // 135 px under the reticle, at the pickup text, instead of on the ring's bottom (MCC 1080p
        // shot, Halopedia H3-SpartanLaserHUD: about 12 px tall, its tip on the ring; user,
        // 2026-11-07: "halo 3s spartan laser has wrong crosshair").
        let orbit = !reach && w.anchor == 4 && (w.gx.abs() > 2.0 || w.gy.abs() > 2.0);
        let art = w.art.unwrap_or(c.g.art) * if cross { REACH_CROSSHAIR_ART } else if orbit { GEN3_ORBIT_ART } else { 1.0 };
        // A texture window (Reach's compass) only picks the part of the art the quad shows.
        let (mut bw, bh) = (im.w as f32 * w.sx * psx * art * kx, im.h as f32 * w.sy * psy * art * ky * tilt);
        let (mut uv0, uv1) = match uvwin {
            Some([su, sv, ou, ov]) => ([ou, ov], [ou + su, ov + sv]),
            None => ([0.0, 0.0], [1.0, 1.0]),
        };
        // Reach's meters (shader 101) hold each part's place in the fill order in blue.
        // Ammo strips (reach_ballistic_meters*) number their rounds 1..N (blue = n / 255) from the
        // right: the 24-round strip one per 16 px, the 2-row strip in pairs (bottom, top) per
        // column, the scoped ones 2-5. A round is lit while n <= the rounds loaded, and only the
        // gun's magazine shows, as MCC does (the Magnum 8 of 24, the AR 16 columns of 20; every
        // gun had shown all of them, user 2026-11-06). The mod compared blue with the loaded
        // FRACTION, which kept every round lit until the last (user, 2026-11-07: "the ammo
        // counter doesnt go down like it does with the other weapons"). Battery and heat meters
        // (scalar e 100 / 255) fill by the input's fraction: input / e had the battery ones full
        // down to 39%.
        let mut meter: Option<f32> = None;
        if reach && w.shader == 101 && w.scal[0] == 0 {
            if img.starts_with("reach_ballistic_meters") {
                let rounds = fill_steps(&img, im);
                if rounds > 0 {
                    let rows = if img.contains("2_rows") { 2 } else { 1 };
                    let mut shown = rounds;
                    if gun.mag_max > 0 && gun.mag_max < rounds && !img.contains("scoped") {
                        let k = gun.mag_max.div_ceil(rows) as f32 / rounds.div_ceil(rows) as f32;
                        bw *= k;
                        uv0[0] = uv1[0] - (uv1[0] - uv0[0]) * k;
                        shown = gun.mag_max;
                    }
                    let loaded = if w.ina == 108 && gun.mag_max > 0 {
                        gun.mag.min(shown) as f32
                    } else {
                        (input_frac(w.ina, ext[0]) * shown as f32).round()
                    };
                    meter = Some((loaded + 0.5) / 255.0);
                }
            } else if matches!(w.ina, 10 | 11) && sc[4] > 1.0 {
                meter = Some(input_frac(w.ina, ext[0]));
            }
        }
        let x0 = p[0] - (w.gx + 1.0) * 0.5 * bw;
        let mut y0 = p[1] - (w.gy + 1.0) * 0.5 * bh;
        // Reach's crosshair ticks (thin art, turned 0/90/180/270 about their point): their drawn
        // line centred on the point across its width, so the four sit on the ring's axes as in MCC
        // (1080p shot: +-15 px, dead on both axes). With the tag's registration (left -0.5, right
        // and top -1) and the art's line 1.5 px above its middle, the right tick sat 3 px below the
        // left and the top / bottom ones 2.5 px right of centre (user, 2026-11-06: "reach
        // crosshairs are slightly off still").
        if reach && cross && w.flags & 3 == 0 && im.w as f32 > 3.0 * im.h as f32 {
            y0 = p[1] - im.alpha_centroid()[1] * bh;
        }
        let mut regs = [[0.0f32; 4]; 9];
        for i in 0..6 {
            regs[i] = cols[i];
        }
        // A Reach meter's own limit (above) goes in as scalar a over scalar e = 1.
        regs[6] = [meter.unwrap_or(sc[0]), sc[1], if odst_bar { 1.0 } else { sc[2] }, sc[3]];
        regs[7] = [if meter.is_some() { 1.0 } else { sc[4] }, sc[5], 0.0, 1.0];
        // Additive art (Reach's compass glow) is shaded premultiplied with no coverage.
        let additive = reach && w.blend == 1;
        regs[8] = [shader_override.unwrap_or(w.shader) as f32, if additive { 1.0 } else { 0.0 }, 0.0, 0.0];
        let q: Vec<i32> = regs.iter().flat_map(|r| r.iter().map(|v| (v * 100.0) as i32)).collect();
        let slot = crate::hud2::hash(("g3", game, block, &w.path, armed, gren));
        let skey = crate::hud2::hash((&img, q));
        c.fr.shades.push(Shade { slot, key: skey, img: img.clone(), shader: Some("@g3".into()), regs });
        let col = if additive {
            c.fr.premul.push(slot);
            [alpha; 4]
        } else {
            [1.0, 1.0, 1.0, alpha]
        };
        if cfg!(test) && std::env::var("HUDTEST_LIST").is_ok() {
            println!("HUDW {block}/{} img={img} at ({:.0},{:.0}) {:.0}x{:.0} alpha {alpha:.2} shader {} blend {} turn {turn:.1}", w.path, x0, y0, bw, bh, w.shader, w.blend);
        }
        // Turned about its point (Reach's crosshair parts: ticks at 180 / 270 degrees, the
        // Repeater's and Needle Rifle's arrows at 45). Screen y is down: a turn of t maps (dx, dy)
        // to (dx cos t - dy sin t, dx sin t + dy cos t); worked out from the AR's four ticks.
        if turn.rem_euclid(360.0).abs() > 0.5 && (turn.rem_euclid(360.0) - 360.0).abs() > 0.5 {
            let (sn, cs) = turn.to_radians().sin_cos();
            let corner = |dx: f32, dy: f32| [p[0] + dx * cs - dy * sn, p[1] + dx * sn + dy * cs];
            let (dx0, dx1, dy0, dy1) = (x0 - p[0], x0 + bw - p[0], y0 - p[1], y0 + bh - p[1]);
            let pts = [corner(dx0, dy0), corner(dx1, dy0), corner(dx1, dy1), corner(dx0, dy1)];
            let uvs = [[uv0[0], uv0[1]], [uv1[0], uv0[1]], [uv1[0], uv1[1]], [uv0[0], uv1[1]]];
            c.fr.draws.push(Draw::Quad { slot, pts, uvs, col });
            continue;
        }
        // A window running past the art's right edge wraps (the compass strip loops): two quads.
        let mut quads = Vec::new();
        let u0 = if uvwin.is_some() { uv0[0].rem_euclid(1.0) } else { uv0[0] };
        let su = uv1[0] - uv0[0];
        if uvwin.is_some() && u0 + su > 1.0 + 1e-4 {
            let split = (1.0 - u0) / su;
            quads.push(([x0, y0], [x0 + bw * split, y0 + bh], [u0, uv0[1]], [1.0, uv1[1]]));
            quads.push(([x0 + bw * split, y0], [x0 + bw, y0 + bh], [0.0, uv0[1]], [u0 + su - 1.0, uv1[1]]));
        } else {
            quads.push(([x0, y0], [x0 + bw, y0 + bh], [u0, uv0[1]], [u0 + su, uv1[1]]));
        }
        for (q0, q1, t0, t1) in quads {
            c.fr.draws.push(Draw::Image { slot, p0: q0, p1: q1, uv0: t0, uv1: t1, col });
            let (mx0, mx1) = (2.0 * p[0] - q1[0], 2.0 * p[0] - q0[0]);
            let (my0, my1) = (2.0 * p[1] - q1[1], 2.0 * p[1] - q0[1]);
            if w.flags & MIRROR_H != 0 {
                c.fr.draws.push(Draw::Image { slot, p0: [mx0, q0[1]], p1: [mx1, q1[1]], uv0: [t1[0], t0[1]], uv1: [t0[0], t1[1]], col });
            }
            if w.flags & MIRROR_V != 0 {
                c.fr.draws.push(Draw::Image { slot, p0: [q0[0], my0], p1: [q1[0], my1], uv0: [t0[0], t1[1]], uv1: [t1[0], t0[1]], col });
            }
            // Mirrored both ways: the diagonal copy too (quarter-circle scope masks and Reach's
            // quarter-disc sensor; without it Halo 3's Battle Rifle zoom showed one quarter).
            if w.flags & MIRROR_H != 0 && w.flags & MIRROR_V != 0 {
                c.fr.draws.push(Draw::Image { slot, p0: [mx0, my0], p1: [mx1, my1], uv0: [t1[0], t1[1]], uv1: [t0[0], t0[1]], col });
            }
        }
        // A scope mask: the art's outer border colour (shaded like the art) covers the rest of the
        // screen around the mirrored art.
        // (Reach: bit 3 of its flags; Halo 3 / ODST: "Extend Border", 4.)
        if (reach && w.flags & EXTEND_BORDER != 0) || (!reach && w.flags & 4 != 0) {
            let (fx, fy) = (if w.gx < 0.0 { im.w - 1 } else { 0 }, if w.gy < 0.0 { im.h - 1 } else { 0 });
            let px = crate::hud2::shade_pixels(&im.pixel(fx, fy), Some(("@g3", regs)), c.hud);
            let a = px[3] as f32 / 255.0 * alpha;
            if a > 0.004 {
                let ec = [px[0] as f32 / 255.0, px[1] as f32 / 255.0, px[2] as f32 / 255.0, a];
                let hx = if w.flags & MIRROR_H != 0 { (p[0] - x0).abs().max((x0 + bw - p[0]).abs()) } else { 0.0 };
                let hy = if w.flags & MIRROR_V != 0 { (p[1] - y0).abs().max((y0 + bh - p[1]).abs()) } else { 0.0 };
                let (l, r) = if hx > 0.0 { (p[0] - hx, p[0] + hx) } else { (x0, x0 + bw) };
                let (t, b) = if hy > 0.0 { (p[1] - hy, p[1] + hy) } else { (y0, y0 + bh) };
                let (sw, sh) = (c.st.w, c.st.h);
                c.fr.draws.push(Draw::Rect { p0: [0.0, 0.0], p1: [sw, t.max(0.0)], col: ec });
                c.fr.draws.push(Draw::Rect { p0: [0.0, b.min(sh)], p1: [sw, sh], col: ec });
                c.fr.draws.push(Draw::Rect { p0: [0.0, t.max(0.0)], p1: [l.max(0.0), b.min(sh)], col: ec });
                c.fr.draws.push(Draw::Rect { p0: [r.min(sw), t.max(0.0)], p1: [sw, b.min(sh)], col: ec });
            }
        }
        // The motion sensor's contacts, at the tracker's centre.
        if w.path.ends_with(".b0") && img.contains("motion_tracker_") && !img.contains("meters") {
            let (center, scale) = if reach {
                // Reach: the sensor anchor's point; radius from the globals (virtual pixels).
                (p, c.g.sensor_r * c.kx / 83.0)
            } else {
                ([x0 + bw * 0.5, y0 + bh * 0.5], c.g.sensor_r * c.k / 83.0)
            };
            c.hud.draw_sensor(c.fr, c.st, center, scale, false);
        }
    }
}

/// chud_text_simple: lerp(colour a, colour b, saturate(scalar b)), the glyph's alpha; the number
/// is scalar a ("chud_out_a"). Drawn in the mod's Halo 2 HUD font (also Conduit) at the font's size.
fn draw_text(c: &mut Ctx, w: &W, p: [f32; 2], cols: &[[f32; 4]; 6], sc: &[f32; 6], alpha: f32, label: Option<&str>) {
    let v = sc[0].max(0.0).round() as i64;
    let s = label.map_or_else(|| v.to_string(), |l| l.to_string());
    let t = sc[1].clamp(0.0, 1.0);
    // With the shaders' gamma step (square root), as the art.
    let rgb = [0, 1, 2].map(|i| (cols[0][i] + (cols[1][i] - cols[0][i]) * t).max(0.0).sqrt());
    if c.g.vsafe {
        // Reach's fonts by index (plugin): [0] Fixedsys 9, [1] TV Nord Condensed 18, [2] bold 24,
        // [3] bold 42, [4] bold 30, [5] Eurostile 13, [6] TV Nord HUD 15, [7] TV Nord Condensed
        // 15, [8] Eurostile 18 (ammo), [9] 16, [10] 17. Placed by the widget's origin.
        let pt = match w.font {
            0 => 9.0,
            1 => 18.0,
            2 => 24.0,
            3 => 42.0,
            4 => 30.0,
            5 => 13.0,
            6 | 7 => 15.0,
            9 => 16.0,
            10 => 17.0,
            _ => 18.0,
        };
        let h = pt * REACH_TEXT_SCALE * c.ky * w.sy.max(0.1);
        let just = if w.gx < -0.5 { 0 } else if w.gx > 0.5 { 2 } else { 1 };
        c.hud.draw_text_px(c.fr, &s, [p[0], p[1] - h * 0.5], h, just, [rgb[0], rgb[1], rgb[2], alpha]);
        return;
    }
    // Halo 3's fonts by index: [08] Conduit 18 (ammo), [00] Fixedsys 9, [01] / [09] Conduit 16 ...
    let px = match w.font {
        1 | 2 => 9.0,
        3 | 9 => 16.0,
        4 | 5 => 32.0,
        6 => 23.0,
        7 => 10.0,
        10 => 14.0,
        _ => 18.0,
    } * c.k;
    let h = px * w.sy.max(0.1);
    let just = if w.flags & (1 << 17) != 0 { 2 } else if w.flags & (1 << 18) != 0 { 0 } else { 1 };
    c.hud.draw_text_px(c.fr, &s, [p[0], p[1] - h * 0.5], h, just, [rgb[0], rgb[1], rgb[2], alpha]);
}

/// Reach's text height per font point (virtual pixels), fitted to MCC's 1080p "25m".
const REACH_TEXT_SCALE: f32 = 1.0;
