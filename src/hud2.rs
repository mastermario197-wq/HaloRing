//! Master Chief's Halo 2 HUD, drawn from the HUD data and art converted from the user's own Halo 2
//! files (converter `runtime`: hud.txt + hudpack.bin). Layout, visibility rules, shader maths and
//! font follow Halo 2 itself (MODLOG "HUD (exact rules)"):
//! - position = (offset - registration * size) * scale + anchor, anchors from halo2.exe 0x223969;
//! - scale = height / 960 (crosshair) and that times the HUD size factor (everything else);
//! - a widget draws if any YES flag is true and no NO flag is true;
//! - colours are the HUD pixel shaders, evaluated on the CPU into textures.
//! Only Chief's variant of each sprite is used (Elite/Arbiter HUDs are not).

use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
};

use crate::{h2data, log};

// Unit flags.
const U_DEFAULT: u16 = 1 << 0;
const U_GREN_NONE: u16 = 1 << 1;
const U_GREN_FRAG: u16 = 1 << 2;
const U_GREN_PLASMA: u16 = 1 << 3;
const U_SINGLE: u16 = 1 << 4;
const U_DUAL: u16 = 1 << 5;
const U_UNZOOMED: u16 = 1 << 6;
const U_ZOOM1: u16 = 1 << 7;
const U_ZOOM2: u16 = 1 << 8;
const U_MOTION_SENSOR: u16 = 1 << 11;
const U_SHIELD: u16 = 1 << 12;
// Extra flags.
const X_AUTOAIM_HEADSHOT: u16 = 1 << 2;
// Weapon flags.
const W_PRIMARY: u16 = 1 << 0;
const W_SECONDARY: u16 = 1 << 1;
const W_BACKPACK: u16 = 1 << 2;
const W_AGE_BELOW: u16 = 1 << 3;
const W_CLIP_BELOW: u16 = 1 << 4;
const W_TOTAL_BELOW: u16 = 1 << 5;
const W_OVERHEATED: u16 = 1 << 6;
const W_OUT_OF_AMMO: u16 = 1 << 7;
// Game engine flags.
const G_CAMPAIGN_SOLO: u16 = 1 << 0;
// Bitmap widget flags.
const F_FLIP_H: u16 = 1 << 0;
const F_FLIP_V: u16 = 1 << 1;
const F_MIRROR_H: u16 = 1 << 2;
const F_MIRROR_V: u16 = 1 << 3;
const F_STRETCH: u16 = 1 << 4;
// Text widget flags.
const T_NUMBER: u16 = 1 << 0;
const T_2DIGIT: u16 = 1 << 1;
const T_3DIGIT: u16 = 1 << 2;

const SPECIAL_SHIELD: u8 = 5;
const ANCHOR_CROSSHAIR: u8 = 4;
/// Halo 2's motion sensor: 166 HUD units across, sweep every 2.1 s (Cartographer motion_sensor.cpp).
const SENSOR_SIZE: f32 = 166.0;
const SWEEP_PERIOD: f32 = 2.1;
/// Chief's shield colours (Cartographer new_hud_draw.cpp, layer 0, not Elite).
const SHIELD_SECONDARY: [f32; 3] = [0.0, 85.0 / 255.0, 170.0 / 255.0];
const SHIELD_TERTIARY: [f32; 3] = [0.0, 120.0 / 255.0, 240.0 / 255.0];
/// Optional override of the Halo 2 video settings, e.g. "safe_area=1".
fn override_path() -> String {
    crate::paths::settings("hud")
}

pub struct Img {
    pub w: u32,
    pub h: u32,
    ch: u8,
    px: Vec<u8>,
}

impl Img {
    /// One pixel of this image as its own 1 x 1 image (to shade a single colour).
    pub fn pixel(&self, x: u32, y: u32) -> Img {
        let i = (y.min(self.h.saturating_sub(1)) * self.w + x.min(self.w.saturating_sub(1))) as usize;
        let n = self.ch as usize;
        Img { w: 1, h: 1, ch: self.ch, px: self.px.get(i * n..i * n + n).map_or(vec![0; n], |p| p.to_vec()) }
    }

    /// Where the art's coverage is centred (alpha-weighted, 0..1 across and down).
    pub fn alpha_centroid(&self) -> [f32; 2] {
        let (mut sx, mut sy, mut sa) = (0.0f32, 0.0f32, 0.0f32);
        for y in 0..self.h {
            for x in 0..self.w {
                let a = self.rgba((y * self.w + x) as usize)[3];
                sx += (x as f32 + 0.5) * a;
                sy += (y as f32 + 0.5) * a;
                sa += a;
            }
        }
        if sa <= 0.0 { [0.5, 0.5] } else { [sx / sa / self.w as f32, sy / sa / self.h as f32] }
    }

    /// The highest blue (x 255) under the art's opaque pixels: on a Reach ammo strip, how many
    /// rounds it holds (they are numbered 1..N in blue).
    pub fn max_fill(&self) -> u32 {
        let mut m = 0.0f32;
        for i in 0..(self.w * self.h) as usize {
            let p = self.rgba(i);
            if p[3] > 0.5 {
                m = m.max(p[2]);
            }
        }
        (m * 255.0).round() as u32
    }

    fn rgba(&self, i: usize) -> [f32; 4] {
        if self.ch == 4 {
            let p = &self.px[i * 4..i * 4 + 4];
            [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0, p[3] as f32 / 255.0]
        } else {
            [1.0, 1.0, 1.0, self.px[i] as f32 / 255.0]
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tmpl {
    Gradient,
    Meter,
    Shield,
    Simple,
    Text,
}

#[derive(Clone, Copy)]
enum Drive {
    Input(usize),
    Opacity,
    Special(usize),
}

struct ShaderDef {
    tmpl: Tmpl,
    c: [[f32; 4]; 9],
    drive: Vec<(u8, Drive)>,
}

struct Widget {
    text: bool,
    name: String,
    anchor: u8,
    yes: [u16; 4],
    no: [u16; 4],
    flags: u16,
    img: Option<String>,
    ox: f32,
    oy: f32,
    rx: f32,
    ry: f32,
    shader: String,
    special: u8,
    inputs: [u8; 4],
    string_input: usize,
    just: u8,
    /// HUD units per image pixel (1 for Halo 2's; CE's reticle sprites are drawn smaller).
    sc: f32,
}

struct Nhdt {
    low_clip: u32,
    low_ammo: u32,
    age: u32,
    widgets: Vec<Widget>,
}

struct Glyph {
    adv: f32,
    w: u32,
    h: u32,
    ox: f32,
    img: String,
}

#[derive(Default)]
struct Font {
    ascent: f32,
    glyphs: HashMap<u8, Glyph>,
    kern: HashMap<(u8, u8), f32>,
}

pub struct HudData {
    nhdts: HashMap<String, Nhdt>,
    shaders: HashMap<String, ShaderDef>,
    font: Font,
    art: HashMap<String, String>,
    pub images: HashMap<String, Img>,
    hud_size: u32,
    safe_area: u32,
    motion_range: f32,
    motion_scale: f32,
    /// Halo CE's own HUD (hudce.rs), from hud_ce.txt's "ce..." lines.
    pub ce: crate::hudce::CeHud,
    /// Halo 3's, ODST's and Reach's own HUDs (hudgen3.rs), from hud_<game>.txt's "g3..." lines.
    pub g3: crate::hudgen3::G3Hud,
    /// Halo 4's own HUD (hudh4.rs), from hud_h4.txt's "h4..." lines.
    pub h4: crate::hudh4::H4Hud,
    /// Halo 3's medal icons (medals.rs), by medal name: hud_h3.txt's "g3medal <name> <image>" lines.
    pub medals: HashMap<String, String>,
}

// ---------------------------------------------------------------------------
// Loading
// ---------------------------------------------------------------------------

fn nums<T: std::str::FromStr + Default + Copy, const N: usize>(s: Option<&&str>) -> [T; N] {
    let mut out = [T::default(); N];
    if let Some(s) = s {
        for (i, v) in s.split(',').enumerate().take(N) {
            out[i] = v.parse().unwrap_or_default();
        }
    }
    out
}

fn num<T: std::str::FromStr + Default>(s: Option<&&str>) -> T {
    s.and_then(|v| v.parse().ok()).unwrap_or_default()
}

fn load_pack(path: &str) -> Result<HashMap<String, Img>, String> {
    let d = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    if d.len() < 12 || &d[..8] != b"H2HUDPK1" {
        return Err(format!("{path}: not a HUD pack"));
    }
    let n = u32::from_le_bytes(d[8..12].try_into().unwrap()) as usize;
    let mut o = 12;
    let mut out = HashMap::new();
    for _ in 0..n {
        let rd16 = |o: usize| u16::from_le_bytes([d[o], d[o + 1]]) as usize;
        let l = rd16(o);
        o += 2;
        let name = String::from_utf8_lossy(&d[o..o + l]).to_string();
        o += l;
        let (w, h, ch) = (rd16(o), rd16(o + 2), d[o + 4] as usize);
        o += 5;
        let size = w * h * ch;
        if o + size > d.len() {
            return Err(format!("{path}: truncated at {name}"));
        }
        out.insert(name, Img { w: w as u32, h: h as u32, ch: ch as u8, px: d[o..o + size].to_vec() });
        o += size;
    }
    Ok(out)
}

pub fn load() -> Result<HudData, String> {
    let dir = h2data::runtime_dir();
    let text = std::fs::read_to_string(format!("{dir}\\hud.txt")).map_err(|e| format!("hud.txt: {e}"))?;
    let images = load_pack(&format!("{dir}\\hudpack.bin"))?;
    let mut hud = HudData {
        nhdts: HashMap::new(),
        shaders: HashMap::new(),
        font: Font::default(),
        art: HashMap::new(),
        images,
        hud_size: 2,
        safe_area: 0,
        motion_range: 24.4,
        motion_scale: 32.0,
        ce: Default::default(),
        g3: Default::default(),
        medals: HashMap::new(),
        h4: Default::default(),
    };
    // Other games' HUD blocks and images (hud_ce.txt + hudpack_ce.bin, ...) join Halo 2's.
    let main_txt = format!("{dir}\\hud.txt");
    let mut texts = vec![text];
    for p in crate::vmdata::extra_files(&main_txt, "hud_", ".txt") {
        match std::fs::read_to_string(&p) {
            Ok(t) => {
                log(&format!("HUD: added {p}"));
                texts.push(t);
            }
            Err(e) => log(&format!("HUD: {p}: {e}")),
        }
    }
    for p in crate::vmdata::extra_files(&main_txt, "hudpack_", ".bin") {
        match load_pack(&p) {
            Ok(imgs) => hud.images.extend(imgs),
            Err(e) => log(&format!("HUD: {e}")),
        }
    }
    for text in &texts {
    let mut cur: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (kind, rest) = line.split_once(' ').unwrap_or((line, ""));
        let kv = h2data::parse_kv(rest);
        match kind {
            "settings" => {
                hud.hud_size = num(kv.get("hud_size"));
                hud.safe_area = num(kv.get("safe_area"));
            }
            "hudg" => {
                hud.motion_range = num(kv.get("motion_range"));
                hud.motion_scale = num(kv.get("motion_scale"));
            }
            "nhdt" => {
                let name = rest.split_whitespace().next().unwrap_or("").to_string();
                hud.nhdts.insert(
                    name.clone(),
                    Nhdt { low_clip: num(kv.get("low_clip")), low_ammo: num(kv.get("low_ammo")), age: num(kv.get("age")), widgets: Vec::new() },
                );
                cur = Some(name);
            }
            "bmp" | "txt" => {
                let Some(n) = cur.as_ref().and_then(|c| hud.nhdts.get_mut(c)) else { continue };
                let img = kv.get("img").filter(|v| **v != "-").map(|v| v.to_string());
                let string = kv.get("string").copied().unwrap_or("");
                n.widgets.push(Widget {
                    text: kind == "txt",
                    name: kv.get("name").copied().unwrap_or("").to_string(),
                    anchor: num(kv.get("anchor")),
                    yes: nums(kv.get("yes")),
                    no: nums(kv.get("no")),
                    flags: num(kv.get("flags")),
                    img,
                    ox: num(kv.get("ox")),
                    oy: num(kv.get("oy")),
                    rx: num(kv.get("rx")),
                    ry: num(kv.get("ry")),
                    shader: kv.get("shader").copied().unwrap_or("-").to_string(),
                    special: num(kv.get("special")),
                    inputs: nums(kv.get("in")),
                    string_input: string.strip_prefix("hud_input").and_then(|v| v.parse().ok()).unwrap_or(0),
                    just: num(kv.get("just")),
                    sc: kv.get("sc").and_then(|v| v.parse().ok()).filter(|v: &f32| *v > 0.0).unwrap_or(1.0),
                });
            }
            "shad" => {
                let name = rest.split_whitespace().next().unwrap_or("").to_string();
                let tmpl = match kv.get("tmpl").copied().unwrap_or("") {
                    "widget_gradient_flash" => Tmpl::Gradient,
                    "ammo_meter" | "widget_legacy_meter" => Tmpl::Meter,
                    "shield_test" => Tmpl::Shield,
                    "text_flash" => Tmpl::Text,
                    _ => Tmpl::Simple,
                };
                let mut c = [[0.0f32; 4]; 9];
                for (i, reg) in c.iter_mut().enumerate().skip(1) {
                    *reg = nums(kv.get(format!("c{i}").as_str()));
                }
                let mut drive = Vec::new();
                for d in kv.get("drive").copied().unwrap_or("-").split(',') {
                    let Some((code, what)) = d.split_once(':') else { continue };
                    let Ok(code) = u8::from_str_radix(code, 16) else { continue };
                    let dv = if let Some(n) = what.strip_prefix("input") {
                        Drive::Input(n.parse::<usize>().unwrap_or(1).clamp(1, 4) - 1)
                    } else if let Some(n) = what.strip_prefix("special") {
                        Drive::Special(n.parse::<usize>().unwrap_or(1).clamp(1, 3) - 1)
                    } else if what == "opacity" {
                        Drive::Opacity
                    } else {
                        continue;
                    };
                    drive.push((code, dv));
                }
                hud.shaders.insert(name, ShaderDef { tmpl, c, drive });
            }
            "art" => {
                let name = rest.split_whitespace().next().unwrap_or("").to_string();
                if let Some(img) = kv.get("img") {
                    hud.art.insert(name, img.to_string());
                }
            }
            "ceblock" | "ceel" | "cedigits" | "ceunit" | "cegren" | "ceweapon" => hud.ce.parse_line(kind, rest),
            "g3game" | "g3color" | "g3anim" | "g3w" | "g3player" | "g3weapon" | "g3grenade_top" | "g3sensor" | "g3layout" => hud.g3.parse_line(kind, rest),
            "g3medal" => {
                let mut w = rest.split_whitespace();
                if let (Some(name), Some(img)) = (w.next(), w.next()) {
                    hud.medals.insert(name.to_string(), img.to_string());
                }
            }
            "h4hud" | "h4w" | "h4sensor" | "h4weapon" => hud.h4.parse_line(kind, rest),
            "font" => hud.font.ascent = num(kv.get("ascent")),
            "kern" => {
                hud.font.kern.insert((num(kv.get("a")), num(kv.get("b"))), num(kv.get("v")));
            }
            "glyph" => {
                let c: u8 = num(kv.get("c"));
                hud.font.glyphs.insert(
                    c,
                    Glyph {
                        adv: num(kv.get("adv")),
                        w: num(kv.get("w")),
                        h: num(kv.get("h")),
                        ox: num(kv.get("ox")),
                        img: kv.get("img").copied().unwrap_or("").to_string(),
                    },
                );
            }
            _ => {}
        }
    }
    }
    if let Ok(o) = std::fs::read_to_string(override_path()) {
        for (k, v) in o.split(|c: char| c.is_whitespace()).filter_map(|t| t.split_once('=')) {
            match k {
                "safe_area" => hud.safe_area = v.parse().unwrap_or(hud.safe_area),
                "hud_size" => hud.hud_size = v.parse().unwrap_or(hud.hud_size),
                _ => {}
            }
        }
    }
    log(&format!(
        "HUD: Halo 2 HUD loaded: {} HUD definitions, {} shaders, {} images, {} glyphs; HUD size {}, safe area {}.",
        hud.nhdts.len(),
        hud.shaders.len(),
        hud.images.len(),
        hud.font.glyphs.len(),
        hud.hud_size,
        hud.safe_area
    ));
    Ok(hud)
}

// ---------------------------------------------------------------------------
// Per-frame state and output
// ---------------------------------------------------------------------------

/// One gun as the HUD sees it.
#[derive(Clone, Copy)]
pub struct HudGun {
    pub weapon: usize,
    pub mag: u32,
    pub mag_max: u32,
    pub reserve: u32,
    pub battery: f32,
    pub heat: f32,
    pub overheated: bool,
    pub uses_battery: bool,
    /// Charge-up, 0..1 (Spartan Laser, Plasma Pistol).
    pub charge: f32,
    /// Spread bloom, 0..1 (Reach's crosshairs).
    pub bloom: f32,
    /// Through the refire wait, 0 just after a shot .. 1 ready (Halo 4's sniper reticle).
    pub recovery: f32,
}

pub struct HudState {
    pub w: f32,
    pub h: f32,
    pub time: f32,
    /// 0..1 and the value Halo shows while a hit drains it.
    pub shield: f32,
    pub shield_shown: f32,
    /// White flash on the shield bar when hit, 0..1.
    pub shield_flash: f32,
    pub body: f32,
    /// Seconds the shield has been empty.
    pub depleted_for: Option<f32>,
    pub right: Option<HudGun>,
    pub left: Option<HudGun>,
    pub back: Option<HudGun>,
    pub frag: u32,
    pub plasma: u32,
    /// 0 = plasma, 1 = frag
    pub grenade_sel: usize,
    pub zoom: u8,
    pub red: bool,
    pub head: bool,
    /// Screen y of the crosshair anchor (Halo 2 puts it below the centre).
    pub crosshair_y: f32,
    /// The camera's heading as a fraction of a turn (0 north, 0.25 east), for compasses.
    pub yaw: f32,
    /// Motion sensor contacts: (metres right, metres forward, hostile).
    pub blips: Vec<(f32, f32, bool)>,
    pub prompts: Vec<String>,
    /// Boss health bars (bossbar.rs), bottom one first.
    pub bosses: Vec<crate::bossbar::Bar>,
}

/// What to draw. Images reference a texture slot the renderer keeps up to date.
pub enum Draw {
    Image { slot: u64, p0: [f32; 2], p1: [f32; 2], uv0: [f32; 2], uv1: [f32; 2], col: [f32; 4] },
    Rect { p0: [f32; 2], p1: [f32; 2], col: [f32; 4] },
    /// A turned rectangle: its four screen corners and their texture coordinates (art's top
    /// left, top right, bottom right, bottom left): Reach's turned crosshair parts.
    Quad { slot: u64, pts: [[f32; 2]; 4], uvs: [[f32; 2]; 4], col: [f32; 4] },
}

/// A texture slot's wanted contents: an image shaded with given parameters (or "white" for
/// images tinted at draw time).
pub struct Shade {
    pub slot: u64,
    pub key: u64,
    pub img: String,
    pub shader: Option<String>,
    pub regs: [[f32; 4]; 9],
}

pub struct Frame {
    pub draws: Vec<Draw>,
    pub shades: Vec<Shade>,
    /// Slots drawn with premultiplied blending (Halo CE's HUD: colour added, scene darkened by alpha).
    pub premul: Vec<u64>,
}

pub(crate) fn hash<T: Hash>(t: T) -> u64 {
    let mut h = DefaultHasher::new();
    t.hash(&mut h);
    h.finish()
}

fn lerp3(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn sat(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

/// Runs a HUD shader over an image, exactly as the disassembled Halo 2 pixel shaders do (ps_2_0
/// variants). Output is straight RGBA8; blending is SRCALPHA / INVSRCALPHA like Halo's.
pub fn shade_pixels(img: &Img, tmpl_regs: Option<(&str, [[f32; 4]; 9])>, hud: &HudData) -> Vec<u8> {
    let n = (img.w * img.h) as usize;
    let mut out = vec![0u8; n * 4];
    let to8 = |v: f32| (sat(v) * 255.0 + 0.5) as u8;
    let tmpl = tmpl_regs.and_then(|(s, _)| hud.shaders.get(s).map(|d| d.tmpl));
    // "@luma": brightness becomes alpha (the motion sensor sweep ring).
    let luma = tmpl_regs.is_some_and(|(s, _)| s == "@luma");
    // "@g3": Halo 3's / ODST's / Reach's chud pixel shaders (hudgen3.rs), as disassembled from the
    // game's own: c0..c5 = colour outputs a..f, c6 = scalar outputs a..d, c7.xy = e, f, c8.x =
    // the shader type. Texture channels: g blends colours, b holds a meter's fill order, a = alpha.
    if let Some(("@g3", c)) = tmpl_regs {
        let mut out = vec![0u8; n * 4];
        let [sa, sb, sc, sd] = c[6];
        let se = c[7][0];
        let shader = c[8][0] as i32;
        let mix = |x: [f32; 4], y: [f32; 4], t: f32| [x[0] + (y[0] - x[0]) * t, x[1] + (y[1] - x[1]) * t, x[2] + (y[2] - x[2]) * t];
        for i in 0..n {
            let [r, g, b, a] = img.rgba(i);
            let u = ((i as u32 % img.w) as f32 + 0.5) / img.w as f32;
            let (rgb, alpha) = match shader {
                // simple, really simple
                0 | 24 => {
                    let base = mix(c[1], c[0], g);
                    let k = sa;
                    ([0, 1, 2].map(|j| base[j] * (1.0 - k) + c[3][j] * k + c[2][j] * b), a)
                }
                // meter: lit while the fill order (blue x 255) is below scalar a
                1 => {
                    if b * 255.0 - sa < 0.5 {
                        (mix(c[1], c[0], g), a * sc)
                    } else {
                        (mix(c[2], c[3], sb), (sb * sc + sd * (1.0 - sb)) * a)
                    }
                }
                // meter gradient (Halo 3's heat and battery meters): lit while the fill order
                // (blue x 255) is below the input (scalar a, 0..255), coloured along the art by
                // green from colour b to a; the rest a dim track in colour d.
                4 => {
                    if b * 255.0 < sa {
                        (mix(c[1], c[0], g), a)
                    } else {
                        ([c[3][0], c[3][1], c[3][2]], a * 0.25)
                    }
                }
                // meter shield: along the bar (u x 255) against scalar a (shield) and b (recent damage)
                3 => {
                    let u255 = u * 255.0;
                    if sb >= u255 {
                        let dz = sb - sa;
                        let mut k = if u255 < sa + dz * 0.25 && dz.abs() > 1e-4 { (u255 - sa) / (dz * 0.25) } else { 1.0 };
                        if sa >= u255 {
                            k = 0.0;
                        }
                        let k = k.clamp(0.0, 1.0);
                        let lit = mix(c[0], c[1], g);
                        ([0, 1, 2].map(|j| lit[j] * (1.0 - k) + c[2][j] * k), a * (1.0 - k) + k * a * sc)
                    } else {
                        (mix(c[3], c[4], se), (se + (1.0 - se) * sd) * a)
                    }
                }
                // Reach meter: lit while blue is below scalar a / scalar e
                101 => {
                    let lim = sa / if se.abs() > 1e-6 { se } else { 1.0 };
                    if b < lim {
                        (mix(c[1], c[0], g), a * sc)
                    } else {
                        (mix(c[2], c[3], sb), (sb * sc + sd * (1.0 - sb)) * a)
                    }
                }
                // Reach shield meter: as Halo 3's, the fill order in blue (x 255) instead of along the bar
                103 => {
                    let f255 = b * 255.0;
                    if sb >= f255 {
                        let dz = sb - sa;
                        let mut k = if f255 < sa + dz * 0.25 && dz.abs() > 1e-4 { (f255 - sa) / (dz * 0.25) } else { 1.0 };
                        if sa >= f255 {
                            k = 0.0;
                        }
                        let k = k.clamp(0.0, 1.0);
                        let lit = mix(c[0], c[1], g);
                        ([0, 1, 2].map(|j| lit[j] * (1.0 - k) + c[2][j] * k), a * (1.0 - k) + k * a * sc)
                    } else {
                        (mix(c[3], c[4], se), (se + (1.0 - se) * sd) * a)
                    }
                }
                // crosshair: normal, enemy (scalar a >= 1), friendly (<= -1)
                5 => {
                    let col = if sa >= 1.0 { c[1] } else if sa <= -1.0 { c[2] } else { c[0] };
                    ([col[0], col[1], col[2]], a)
                }
                // solid
                7 => ([c[0][0], c[0][1], c[0][2]], c[0][3]),
                // meter single colour and the rest: the colour over the art's alpha
                9 => ([c[0][0], c[0][1], c[0][2]], a),
                _ => ([r, g, b], a),
            };
            // The shaders' gamma step (their colours are linear): square root. Without it the
            // motion sensor drew dark navy where Halo 3's is light blue.
            let rgb = rgb.map(|v| v.max(0.0).sqrt());
            if c[8][1] > 0.5 {
                // Additive (Reach): premultiplied, next to no coverage (ImGui skips alpha 0).
                out[i * 4] = to8(rgb[0] * alpha);
                out[i * 4 + 1] = to8(rgb[1] * alpha);
                out[i * 4 + 2] = to8(rgb[2] * alpha);
                out[i * 4 + 3] = 1;
                continue;
            }
            out[i * 4] = to8(rgb[0]);
            out[i * 4 + 1] = to8(rgb[1]);
            out[i * 4 + 2] = to8(rgb[2]);
            out[i * 4 + 3] = to8(alpha);
        }
        return out;
    }
    // "@h4meter": Halo 4's hud_meter / hud_meter_two_tone (hudh4.rs). The art's blue is the fill
    // order (an ammo strip numbers its rounds 1..N, the shield bar runs 0..255 left to right): pixels
    // whose blue is at or under c0.w x the art's highest blue light in c0 (shaded by the art's red),
    // the rest take c1 at alpha c1.w (the spent rounds' dim colour; 0 for the shield).
    if let Some(("@h4meter", c)) = tmpl_regs {
        let mut maxb = 0.0f32;
        for i in 0..n {
            let p = img.rgba(i);
            if p[3] > 0.0 {
                maxb = maxb.max(p[2]);
            }
        }
        let thr = c[0][3] * maxb + 0.5 / 255.0;
        let mut out = vec![0u8; n * 4];
        for i in 0..n {
            let [r, _, b, a] = img.rgba(i);
            let (rgb, al) = if c[0][3] > 0.0 && b <= thr {
                ([c[0][0] * r, c[0][1] * r, c[0][2] * r], a)
            } else {
                ([c[1][0], c[1][1], c[1][2]], a * c[1][3])
            };
            out[i * 4] = to8(rgb[0]);
            out[i * 4 + 1] = to8(rgb[1]);
            out[i * 4 + 2] = to8(rgb[2]);
            out[i * 4 + 3] = to8(al);
        }
        return out;
    }
    // "@raw": the art as it is (Halo CE's HUD, tinted and blended premultiplied at draw time).
    if tmpl_regs.is_some_and(|(s, _)| s == "@raw") {
        let mut out = vec![0u8; n * 4];
        for i in 0..n {
            let p = img.rgba(i);
            for k in 0..4 {
                out[i * 4 + k] = to8(p[k]);
            }
        }
        return out;
    }
    // "@cemeter": Halo CE's meter (hudce.rs Ctx::meter). Fill order and shape: see below. Pixels
    // below c0.w light in the gradient c0 -> c1 (along the fill order), up to c2.w in the flash
    // colour c2, the rest in the empty colour c3 (alpha c3.w). c4 = tint (rgb intensity, alpha =
    // the meter's translucency). Output premultiplied.
    if let Some(("@cemeter", c)) = tmpl_regs {
        let mut out = vec![0u8; n * 4];
        for i in 0..n {
            let [r, g, b, a] = img.rgba(i);
            let lum = (r + g + b) / 3.0;
            // MCC's CE meters (all flagged "use Xbox shading") hold the fill order in alpha and the
            // shape in colour, checked against an MCC screenshot (the pistol's 12 lit rounds).
            let (fill, shape) = if c[5][0] > 0.5 { (a, lum) } else { (lum, a) };
            let (rgb, alpha) = if fill < c[0][3] - 1e-4 {
                let t = if c[0][3] > 0.0 { (fill / c[0][3]).clamp(0.0, 1.0) } else { 0.0 };
                (lerp3(c[0], c[1], t), 1.0)
            } else if fill < c[2][3] - 1e-4 {
                ([c[2][0], c[2][1], c[2][2]], 1.0)
            } else {
                ([c[3][0], c[3][1], c[3][2]], c[3][3])
            };
            // The translucency fades the meter like an ordinary blend (the MCC shield bar shows the
            // scene through at half strength), so the colour is premultiplied by it too.
            let k = shape * alpha * c[4][3];
            out[i * 4] = to8(rgb[0] * c[4][0] * k);
            out[i * 4 + 1] = to8(rgb[1] * c[4][1] * k);
            out[i * 4 + 2] = to8(rgb[2] * c[4][2] * k);
            out[i * 4 + 3] = to8(k);
        }
        return out;
    }
    let c = tmpl_regs.map(|(_, c)| c).unwrap_or([[0.0; 4]; 9]);
    // shield_test: Vista's compiled shader reads brightness from c7.w and HUD opacity from c6.w; the
    // Master Chief Collection's swaps them (its opacity drives c7.w, brightness 0.502 sits in c6.w).
    // Follow the register the opacity drive feeds, so both data sets draw the same shield bar.
    let mcc_shield = tmpl_regs
        .and_then(|(s, _)| hud.shaders.get(s))
        .is_some_and(|d| d.drive.iter().any(|(code, dv)| *code == 0x67 && matches!(dv, Drive::Opacity)));
    let (bright, opac) = if mcc_shield { (c[6][3], c[7][3]) } else { (c[7][3], c[6][3]) };
    for i in 0..n {
        let [r, g, b, a] = img.rgba(i);
        let (rgb, alpha) = match tmpl {
            Some(Tmpl::Gradient) => {
                let f = sat(c[1][3]);
                let base = lerp3(c[3], c[2], g);
                let flash = lerp3(c[5], c[4], g);
                let a2 = [base[0] + (flash[0] - base[0]) * f, base[1] + (flash[1] - base[1]) * f, base[2] + (flash[2] - base[2]) * f];
                let cc = lerp3(c[6], c[7], f);
                (
                    [a2[0] + (cc[0] - a2[0]) * b, a2[1] + (cc[1] - a2[1]) * b, a2[2] + (cc[2] - a2[2]) * b],
                    a * c[6][3],
                )
            }
            Some(Tmpl::Meter) => {
                let full = sat((c[2][3] - b + 1.001_961).floor());
                let lit = lerp3(c[4], c[5], b);
                let rgb = [
                    lit[0] * full + c[6][0] * (1.0 - full),
                    lit[1] * full + c[6][1] * (1.0 - full),
                    lit[2] * full + c[6][2] * (1.0 - full),
                ];
                (rgb, sat(full * g + a) * c[8][3])
            }
            Some(Tmpl::Shield) => {
                let t8 = sat(b * 8.0);
                let base = lerp3(c[1], c[3], t8);
                let col = [sat(base[0] + c[4][0]), sat(base[1] + c[4][1]), sat(base[2] + c[4][2])];
                let empty = sat((b - c[4][3] + 1.0).floor());
                let mix = [
                    col[0] + (c[5][0] - col[0]) * empty,
                    col[1] + (c[5][1] - col[1]) * empty,
                    col[2] + (c[5][2] - col[2]) * empty,
                ];
                let k = 2.0 * a;
                (
                    [sat(mix[0] * bright) * k, sat(mix[1] * bright) * k, sat(mix[2] * bright) * k],
                    a * sat((1.0 - empty) * opac),
                )
            }
            _ if luma => ([1.0, 1.0, 1.0], sat((r + g + b) / 3.0 * 3.0)),
            // Simple, text and "white" images are tinted at draw time.
            _ => ([1.0, 1.0, 1.0], a),
        };
        out[i * 4] = to8(rgb[0]);
        out[i * 4 + 1] = to8(rgb[1]);
        out[i * 4 + 2] = to8(rgb[2]);
        out[i * 4 + 3] = to8(alpha);
    }
    out
}

impl HudData {
    pub(crate) fn scales(&self, h: f32) -> (f32, f32, f32) {
        let secondary = h / 960.0;
        let k = match self.hud_size {
            0 => 0.8,
            1 => 0.9,
            _ => 1.0,
        };
        let safe = if self.safe_area != 0 { h * 0.05 } else { 0.0 };
        (secondary * k, secondary, safe)
    }

    /// Shader registers with this frame's inputs, opacity and special colours applied.
    fn regs(&self, shader: &str, inputs: [f32; 4], special: [[f32; 3]; 3]) -> Option<(Tmpl, [[f32; 4]; 9])> {
        let d = self.shaders.get(shader)?;
        let mut c = d.c;
        for (code, dv) in &d.drive {
            let reg = (code & 0x1F) as usize;
            if reg > 8 {
                continue;
            }
            let rgb = code & 0xE0 == 0x80;
            match *dv {
                Drive::Input(i) => {
                    if rgb {
                        c[reg][0] = inputs[i];
                        c[reg][1] = inputs[i];
                        c[reg][2] = inputs[i];
                    } else {
                        c[reg][3] = inputs[i];
                    }
                }
                Drive::Opacity => c[reg][3] = 1.0,
                Drive::Special(k) => {
                    if rgb {
                        c[reg][0] = special[k][0];
                        c[reg][1] = special[k][1];
                        c[reg][2] = special[k][2];
                    }
                }
            }
        }
        Some((d.tmpl, c))
    }

    fn input(&self, id: u8, st: &HudState, gun: Option<&HudGun>) -> f32 {
        let g = gun;
        match id {
            0 => 0.0,
            1 => 1.0,
            2 => st.time,
            3 => 1.0,
            16 => st.shield,
            17 => st.body,
            18 => st.red as u8 as f32,
            19 => (st.frag + st.plasma == 0) as u8 as f32,
            20 => st.frag as f32,
            21 => st.plasma as f32,
            // Shield empty: Halo's shield outline pulses red (about twice a second).
            22 => st.depleted_for.map_or(0.0, |t| 0.5 + 0.5 * (t * std::f32::consts::TAU * 2.0).sin()),
            23 => st.zoom as f32 / 2.0,
            48 => g.map_or(0.0, |g| g.mag as f32),
            49 => g.map_or(0.0, |g| g.heat),
            50 => g.map_or(0.0, |g| (g.battery * 100.0).round()),
            51 => g.map_or(0.0, |g| if g.uses_battery { (g.battery * 100.0).round() } else { g.reserve as f32 }),
            53 => g.map_or(0.0, |g| g.overheated as u8 as f32),
            54 => g.map_or(0.0, |g| if g.mag_max > 0 { g.mag as f32 / g.mag_max as f32 } else { 0.0 }),
            56 => g.map_or(0.0, |g| g.battery),
            _ => 0.0,
        }
    }

    fn unit_flags(&self, st: &HudState) -> u16 {
        let mut u = U_DEFAULT | U_MOTION_SENSOR | U_SHIELD;
        u |= if st.left.is_some() { U_DUAL } else { U_SINGLE };
        u |= match st.zoom {
            0 => U_UNZOOMED,
            1 => U_ZOOM1,
            _ => U_ZOOM2,
        };
        // Halo shows the selected grenade type even at zero ("none" is for units without grenades).
        u |= if st.grenade_sel == 1 { U_GREN_FRAG } else { U_GREN_PLASMA };
        let _ = U_GREN_NONE;
        u
    }

    fn weapon_flags(&self, nhdt: &Nhdt, role: u16, g: &HudGun) -> u16 {
        let mut f = role;
        if g.uses_battery {
            if (g.battery * 100.0) < nhdt.age as f32 {
                f |= W_AGE_BELOW;
            }
            if g.battery <= 0.0 {
                f |= W_OUT_OF_AMMO;
            }
        } else {
            if g.mag < nhdt.low_clip {
                f |= W_CLIP_BELOW;
            }
            if g.reserve < nhdt.low_ammo {
                f |= W_TOTAL_BELOW;
            }
            if g.mag == 0 && g.reserve == 0 {
                f |= W_OUT_OF_AMMO;
            }
        }
        if g.overheated {
            f |= W_OVERHEATED;
        }
        f
    }

    /// Builds this frame's draws and texture updates.
    pub fn evaluate(&self, st: &HudState) -> Frame {
        let mut fr = Frame { draws: Vec::new(), shades: Vec::new(), premul: Vec::new() };
        let (prim, sec, safe) = self.scales(st.h);
        let round = |v: f32| (v + 0.5).floor();
        let anchors = [
            [round(st.w - safe), round(safe)],
            [round(safe), round(safe / sec)],
            [round(safe), round(st.h - safe)],
            [round(st.w - safe), round(st.h - safe)],
            [round(st.w * 0.5), round(st.crosshair_y)],
            [round(st.w * 0.5), round(st.h * 0.5)],
        ];
        let unit = self.unit_flags(st);
        let extra = if st.head { X_AUTOAIM_HEADSHOT } else { 0 };
        let mut sensor: Option<([f32; 2], f32)> = None;

        // Chief first, then the guns: holstered, left hand, right hand.
        // (block, weapon role, gun, borrowed: drop its zoom-only widgets).
        // A Halo CE gun in the right hand: CE's own HUD (hudce.rs) instead of Chief's and the gun's
        // Halo 2 blocks; only the gun's scope block (mask, zoom level) still comes from below.
        let ce_top = st.right.as_ref().and_then(|g| self.ce.weapon_block(g.weapon)).map(|s| s.to_string());
        if let (Some(top), Some(g)) = (&ce_top, st.right.as_ref()) {
            crate::hudce::draw(self, &self.ce, st, g, top, &mut fr);
        }
        // A Halo 4 gun: Halo 4's own HUD (hudh4.rs).
        if ce_top.is_none() {
            if let Some((g, block)) = st.right.as_ref().and_then(|g| self.h4.weapon_block(g.weapon).map(|b| (g, b))) {
                if crate::hudh4::draw(self, &self.h4, st, g, block, &mut fr) {
                    for (i, p) in st.prompts.iter().enumerate() {
                        let y = st.h * 0.70 + i as f32 * (self.font.ascent + 8.0) * prim;
                        self.draw_string(&mut fr, p, [st.w * 0.5, y], prim, 1, [147.0 / 255.0, 201.0 / 255.0, 1.0, 1.0]);
                    }
                    self.draw_boss_bars(&mut fr, st, prim);
                    return fr;
                }
            }
        }
        // A Halo 3 / ODST / Reach gun: that game's own HUD (hudgen3.rs), nothing of Halo 2's.
        if ce_top.is_none() {
            if let Some((game, block)) = st.right.as_ref().and_then(|g| self.g3.weapon_block(g.weapon)) {
                if crate::hudgen3::draw(self, &self.g3, st, game, block, &mut fr) {
                    for (i, p) in st.prompts.iter().enumerate() {
                        let y = st.h * 0.70 + i as f32 * (self.font.ascent + 8.0) * prim;
                        self.draw_string(&mut fr, p, [st.w * 0.5, y], prim, 1, [147.0 / 255.0, 201.0 / 255.0, 1.0, 1.0]);
                    }
                    self.draw_boss_bars(&mut fr, st, prim);
                    return fr;
                }
            }
        }
        let mut passes: Vec<(&str, u16, Option<HudGun>, bool)> =
            if ce_top.is_some() { Vec::new() } else { vec![("masterchief", 0, None, false)] };
        for (gun, role) in [(st.back, W_BACKPACK), (st.left, W_SECONDARY), (st.right, W_PRIMARY)] {
            if ce_top.is_some() && role != W_PRIMARY {
                continue;
            }
            if let Some(g) = gun {
                // `hud=` may list several blocks: "magnum+ce_pistol_zoom" (a CE gun's own scope on
                // the Halo 2 gun's ammo display). The earlier, borrowed blocks lose their zoom-only
                // widgets (a Halo 2 scope mask), the last block brings the gun's own.
                let key = h2data::weapons().get(g.weapon).map(|w| w.hud.as_str()).unwrap_or("");
                let n = key.split('+').count();
                for (i, k) in key.split('+').enumerate() {
                    // With CE's HUD only the CE scope block (the last, "<gun>_zoom") is wanted.
                    if ce_top.is_some() && (i + 1 < n || !k.ends_with("_zoom")) {
                        continue;
                    }
                    passes.push((k, role, Some(g), i + 1 < n));
                }
            }
        }

        for (pass, (nhdt_name, role, gun, borrowed)) in passes.iter().enumerate() {
            let Some(nhdt) = self.nhdts.get(*nhdt_name) else { continue };
            let wflags = gun.as_ref().map_or(0, |g| self.weapon_flags(nhdt, *role, g));
            let state = [unit, extra, wflags, G_CAMPAIGN_SOLO];
            for (wi, w) in nhdt.widgets.iter().enumerate() {
                let yes = (0..4).any(|i| w.yes[i] & state[i] != 0);
                let no = (0..4).any(|i| w.no[i] & state[i] != 0);
                if !yes || no || (*borrowed && w.no[0] & U_UNZOOMED != 0) {
                    continue;
                }
                // CE's HUD draws its own crosshairs, zoomed or not.
                if ce_top.is_some() && w.name.starts_with("crosshair_") {
                    continue;
                }
                let inputs = [0, 1, 2, 3].map(|i| self.input(w.inputs[i], st, gun.as_ref()));
                let anchor = anchors[w.anchor.min(5) as usize];
                if w.text {
                    self.draw_text(&mut fr, w, &inputs, anchor, prim);
                    continue;
                }
                let Some(img_name) = w.img.as_ref() else { continue };
                let Some(img) = self.images.get(img_name) else { continue };
                let scale = if w.anchor == ANCHOR_CROSSHAIR { sec } else { prim };
                let (bw, bh) = (img.w as f32 * w.sc, img.h as f32 * w.sc);
                let x = (w.ox - w.rx * bw) * scale + anchor[0];
                let y = (w.oy - w.ry * bh) * scale + anchor[1];
                let (sw, sh) = (bw * scale, bh * scale);

                let special = [[0.0; 3], SHIELD_SECONDARY, SHIELD_TERTIARY];
                let mut shade_inputs = inputs;
                let mut special = special;
                if w.special == SPECIAL_SHIELD {
                    // hud_input1 = the shield level shown, primary colour = white damage flash.
                    shade_inputs[0] = st.shield_shown;
                    shade_inputs[1] = st.shield;
                    special[0] = [st.shield_flash; 3];
                    if st.shield_shown <= 0.0 && st.shield <= 0.0 {
                        continue;
                    }
                }
                let Some((tmpl, regs)) = self.regs(&w.shader, shade_inputs, special) else { continue };
                let tinted = matches!(tmpl, Tmpl::Simple | Tmpl::Text);
                let (slot, col) = if tinted {
                    // One white copy of the image; colour = lerp(c1, c2, c1.w), alpha = c2.w.
                    let f = sat(regs[1][3]);
                    let rgb = lerp3(regs[1], regs[2], f);
                    let slot = hash(("white", img_name));
                    fr.shades.push(Shade { slot, key: slot, img: img_name.clone(), shader: None, regs });
                    (slot, [rgb[0], rgb[1], rgb[2], regs[2][3]])
                } else {
                    let slot = hash((nhdt_name, wi, pass));
                    let q: Vec<i32> = regs.iter().flat_map(|r| r.iter().map(|v| (v * 1000.0) as i32)).collect();
                    let key = hash((img_name, &w.shader, q));
                    fr.shades.push(Shade { slot, key, img: img_name.clone(), shader: Some(w.shader.clone()), regs });
                    (slot, [1.0, 1.0, 1.0, 1.0])
                };

                let mut uv0 = [0.0, 0.0];
                let mut uv1 = [1.0, 1.0];
                if w.flags & F_FLIP_H != 0 {
                    std::mem::swap(&mut uv0[0], &mut uv1[0]);
                }
                if w.flags & F_FLIP_V != 0 {
                    std::mem::swap(&mut uv0[1], &mut uv1[1]);
                }
                let mut quads = vec![([x, y], [x + sw, y + sh], uv0, uv1)];
                if w.flags & F_MIRROR_H != 0 {
                    quads.push(([x + sw, y], [x + 2.0 * sw, y + sh], [uv1[0], uv0[1]], [uv0[0], uv1[1]]));
                }
                if w.flags & F_MIRROR_V != 0 {
                    quads.push(([x, y + sh], [x + sw, y + 2.0 * sh], [uv0[0], uv1[1]], [uv1[0], uv0[1]]));
                }
                if w.flags & F_MIRROR_H != 0 && w.flags & F_MIRROR_V != 0 {
                    quads.push(([x + sw, y + sh], [x + 2.0 * sw, y + 2.0 * sh], uv1, uv0));
                }
                if w.flags & F_STRETCH != 0 {
                    // Scope masks: Halo stretches the outer edge texel over the rest of the screen.
                    // A tinted widget draws a white copy times its colour: the edge too.
                    let edge_img = Img { w: 1, h: 1, ch: 4, px: img.px[..4.min(img.px.len())].to_vec() };
                    let edge = shade_pixels(&edge_img, if tinted { None } else { Some((&w.shader, regs)) }, self);
                    let mut ec = [edge[0] as f32 / 255.0, edge[1] as f32 / 255.0, edge[2] as f32 / 255.0, edge[3] as f32 / 255.0];
                    if tinted {
                        for k in 0..4 {
                            ec[k] *= col[k];
                        }
                    }
                    let x1 = x + if w.flags & F_MIRROR_H != 0 { 2.0 * sw } else { sw };
                    let y1 = y + if w.flags & F_MIRROR_V != 0 { 2.0 * sh } else { sh };
                    if ec[3] > 0.01 {
                        for (p0, p1) in [
                            ([0.0, 0.0], [st.w, y]),
                            ([0.0, y1], [st.w, st.h]),
                            ([0.0, y], [x, y1]),
                            ([x1, y], [st.w, y1]),
                        ] {
                            if p1[0] > p0[0] && p1[1] > p0[1] {
                                fr.draws.push(Draw::Rect { p0, p1, col: ec });
                            }
                        }
                    }
                }
                for (p0, p1, uv0, uv1) in quads {
                    fr.draws.push(Draw::Image { slot, p0, p1, uv0, uv1, col });
                }
                if *nhdt_name == "masterchief" && w.name == "motion_tracker_background" && w.yes[0] & U_MOTION_SENSOR != 0 {
                    sensor = Some(([x + sw * 0.5, y + sh * 0.5], prim));
                }
            }
            if pass == 0 {
                if let Some((center, scale)) = sensor {
                    self.draw_sensor(&mut fr, st, center, scale, true);
                }
            }
        }

        // Pickup prompts, centred low on the screen in the HUD font.
        for (i, p) in st.prompts.iter().enumerate() {
            let y = st.h * 0.70 + i as f32 * (self.font.ascent + 8.0) * prim;
            self.draw_string(&mut fr, p, [st.w * 0.5, y], prim, 1, [147.0 / 255.0, 201.0 / 255.0, 1.0, 1.0]);
        }
        self.draw_boss_bars(&mut fr, st, prim);
        fr
    }

    /// Boss health bars, bottom centre (where Elden Ring keeps its own), in Halo 2's HUD look: the
    /// name in the HUD font and text colour, a bar in the shield meter's blues with the lighter
    /// "damage taken" stretch draining after a hit, flashing red when low as Halo's shield does.
    fn draw_boss_bars(&self, fr: &mut Frame, st: &HudState, prim: f32) {
        let c = |r: f32, g: f32, b: f32, a: f32| [r / 255.0, g / 255.0, b / 255.0, a];
        let bw = (st.w * 0.40).round();
        let bh = (12.0 * prim).round().max(5.0);
        let x0 = ((st.w - bw) * 0.5).round();
        let line = (1.5 * prim).max(1.0);
        for (i, b) in st.bosses.iter().enumerate() {
            let a = b.alpha;
            let y0 = (st.h - (80.0 + i as f32 * 56.0) * prim).round();
            let (x1, y1) = (x0 + bw, y0 + bh);
            // Name above the bar, left-aligned, in capitals like Halo's HUD text.
            let ts = prim * 0.8;
            self.draw_string(fr, &b.name.to_uppercase(), [x0, y0 - (self.font.ascent + 4.0) * ts], ts, 0, c(147.0, 201.0, 255.0, a));
            // Soft glow around the bar, then its dark backing.
            for (g, ga) in [(6.0, 0.06), (3.0, 0.10)] {
                let g = g * prim;
                fr.draws.push(Draw::Rect { p0: [x0 - g, y0 - g], p1: [x1 + g, y1 + g], col: c(0.0, 120.0, 240.0, ga * a) });
            }
            fr.draws.push(Draw::Rect { p0: [x0, y0], p1: [x1, y1], col: c(0.0, 20.0, 40.0, 0.65 * a) });
            // Damage just taken: Halo's flash blue, draining after a moment.
            let fx = x0 + bw * b.frac.clamp(0.0, 1.0);
            let sx = x0 + bw * b.shown.clamp(0.0, 1.0);
            if sx > fx + 0.5 {
                fr.draws.push(Draw::Rect { p0: [fx, y0], p1: [sx, y1], col: c(136.0, 196.0, 255.0, 0.85 * a) });
            }
            // Health: the shield meter's two blues as a vertical gradient; red pulse when low.
            let low = b.frac < 0.25 && b.frac > 0.0;
            let pulse = if low { 0.5 + 0.5 * (st.time * 8.0).sin() } else { 0.0 };
            let mix = |x: [f32; 3], y: [f32; 3]| [x[0] + (y[0] - x[0]) * pulse, x[1] + (y[1] - x[1]) * pulse, x[2] + (y[2] - x[2]) * pulse];
            let bands = [mix([90.0, 170.0, 255.0], [255.0, 80.0, 80.0]), mix([0.0, 120.0, 240.0], [255.0, 0.0, 0.0]), mix([0.0, 85.0, 170.0], [145.0, 0.0, 0.0])];
            if fx > x0 + 0.5 {
                for (k, col) in bands.iter().enumerate() {
                    let ya = y0 + bh * k as f32 / 3.0;
                    let yb = y0 + bh * (k + 1) as f32 / 3.0;
                    fr.draws.push(Draw::Rect { p0: [x0, ya], p1: [fx, yb], col: c(col[0], col[1], col[2], 0.95 * a) });
                }
            }
            // Tenths, faintly, like a meter.
            for k in 1..10 {
                let x = (x0 + bw * k as f32 / 10.0).round();
                fr.draws.push(Draw::Rect { p0: [x, y0], p1: [x + 1.0, y1], col: c(0.0, 20.0, 40.0, 0.45 * a) });
            }
            // Outline in the HUD's blue.
            let edge = c(0.0, 120.0, 240.0, 0.9 * a);
            for (p0, p1) in [
                ([x0 - line, y0 - line], [x1 + line, y0]),
                ([x0 - line, y1], [x1 + line, y1 + line]),
                ([x0 - line, y0], [x0, y1]),
                ([x1, y0], [x1 + line, y1]),
            ] {
                fr.draws.push(Draw::Rect { p0, p1, col: edge });
            }
        }
    }

    /// `sweep`: Halo 2's growing pulse (Halo CE's sensor has none).
    pub(crate) fn draw_sensor(&self, fr: &mut Frame, st: &HudState, center: [f32; 2], scale: f32, sweep: bool) {
        let radius = SENSOR_SIZE * 0.5 * scale;
        // Sweep: a pulse that grows from the centre to the edge every 2.1 s.
        if let Some(img) = self.art.get("hud_sweeper").filter(|_| sweep) {
            let t = (st.time % SWEEP_PERIOD) / SWEEP_PERIOD;
            let r = radius * t;
            let slot = hash(("luma", img));
            fr.shades.push(Shade { slot, key: slot, img: img.clone(), shader: Some("@luma".into()), regs: [[0.0; 4]; 9] });
            fr.draws.push(Draw::Image {
                slot,
                p0: [center[0] - r, center[1] - r],
                p1: [center[0] + r, center[1] + r],
                uv0: [0.0, 0.0],
                uv1: [1.0, 1.0],
                col: [0.53, 0.77, 1.0, 0.8 * (1.0 - t)],
            });
        }
        // Contacts: red for enemies, yellow for allies (Halo 2 colours).
        if let Some(img) = self.art.get("hud_sensor_blip") {
            let slot = hash(("white", img));
            fr.shades.push(Shade { slot, key: slot, img: img.clone(), shader: None, regs: [[0.0; 4]; 9] });
            let size = self.motion_scale * 0.5 * scale;
            for &(right, fwd, hostile) in &st.blips {
                let d = (right * right + fwd * fwd).sqrt();
                if d > self.motion_range {
                    continue;
                }
                let k = radius / self.motion_range.max(1.0);
                let (px, py) = (center[0] + right * k, center[1] - fwd * k);
                let col = if hostile { [1.0, 0.15, 0.1, 0.95] } else { [1.0, 0.9, 0.2, 0.95] };
                fr.draws.push(Draw::Image {
                    slot,
                    p0: [px - size * 0.5, py - size * 0.5],
                    p1: [px + size * 0.5, py + size * 0.5],
                    uv0: [0.0, 0.0],
                    uv1: [1.0, 1.0],
                    col,
                });
            }
        }
    }

    fn draw_text(&self, fr: &mut Frame, w: &Widget, inputs: &[f32; 4], anchor: [f32; 2], prim: f32) {
        if w.flags & T_NUMBER == 0 || w.string_input == 0 {
            return;
        }
        let v = inputs[(w.string_input - 1).min(3)].max(0.0).round() as i64;
        let s = if w.flags & T_3DIGIT != 0 {
            format!("{v:03}")
        } else if w.flags & T_2DIGIT != 0 {
            format!("{v:02}")
        } else {
            v.to_string()
        };
        let Some((_, regs)) = self.regs(&w.shader, *inputs, [[0.0; 3]; 3]) else { return };
        // text_flash: colour lerp(c1, c2, c1.w), alpha = glyph * opacity (c2.w) * c5.w.
        let rgb = lerp3(regs[1], regs[2], sat(regs[1][3]));
        let col = [rgb[0], rgb[1], rgb[2], regs[2][3] * regs[5][3]];
        let pos = [w.ox * prim + anchor[0], w.oy * prim + anchor[1]];
        self.draw_string(fr, &s, pos, prim, w.just, col);
    }

    /// `s` in the HUD font at `px` pixels tall (its ascent).
    pub(crate) fn draw_text_px(&self, fr: &mut Frame, s: &str, pos: [f32; 2], px: f32, just: u8, col: [f32; 4]) {
        let scale = px / self.font.ascent.max(1.0);
        self.draw_string(fr, s, pos, scale, just, col);
    }

    /// Draws `s` with the Halo 2 HUD font. `just`: 0 left, 1 centre, 2 right of `pos.x`; `pos.y` is the top.
    /// The HUD font's height and the motion sensor's range (metres), and text in the HUD font, for the
    /// other games' HUDs.
    pub(crate) fn font_ascent(&self) -> f32 {
        self.font.ascent
    }

    /// The HUD font has a glyph for this character.
    pub(crate) fn has_glyph(&self, c: u8) -> bool {
        self.font.glyphs.contains_key(&c)
    }

    pub(crate) fn motion_range_m(&self) -> f32 {
        self.motion_range
    }

    pub(crate) fn draw_label(&self, fr: &mut Frame, s: &str, pos: [f32; 2], scale: f32, just: u8, col: [f32; 4]) {
        self.draw_string(fr, s, pos, scale, just, col);
    }

    fn draw_string(&self, fr: &mut Frame, s: &str, pos: [f32; 2], scale: f32, just: u8, col: [f32; 4]) {
        let bytes: Vec<u8> = s.bytes().collect();
        let mut width = 0.0;
        for (i, c) in bytes.iter().enumerate() {
            if let Some(g) = self.font.glyphs.get(c) {
                width += g.adv;
            }
            if let Some(n) = bytes.get(i + 1) {
                width += self.font.kern.get(&(*c, *n)).copied().unwrap_or(0.0);
            }
        }
        let wpx = (width * scale).ceil();
        let mut x = match just {
            1 => pos[0] - (wpx as i32 >> 1) as f32,
            2 => pos[0] - wpx,
            _ => pos[0],
        };
        let y = pos[1];
        for (i, c) in bytes.iter().enumerate() {
            if let Some(g) = self.font.glyphs.get(c) {
                if g.w > 0 && g.h > 0 {
                    let slot = hash(("white", &g.img));
                    fr.shades.push(Shade { slot, key: slot, img: g.img.clone(), shader: None, regs: [[0.0; 4]; 9] });
                    let gx = x + g.ox * scale;
                    fr.draws.push(Draw::Image {
                        slot,
                        p0: [gx, y],
                        p1: [gx + g.w as f32 * scale, y + g.h as f32 * scale],
                        uv0: [0.0, 0.0],
                        uv1: [1.0, 1.0],
                        col,
                    });
                }
                x += g.adv * scale;
            }
            if let Some(n) = bytes.get(i + 1) {
                x += self.font.kern.get(&(*c, *n)).copied().unwrap_or(0.0) * scale;
            }
        }
    }

    /// Icon for a weapon (its holstered-weapon sprite), shaded like the HUD, for pickup markers.
    pub fn weapon_icon(&self, weapon: usize) -> Option<(String, String)> {
        let key = h2data::weapons().get(weapon)?.hud.as_str();
        let w = key
            .split('+')
            .filter_map(|k| self.nhdts.get(k))
            .find_map(|n| n.widgets.iter().find(|w| !w.text && w.name == "backpack"))?;
        Some((w.img.clone()?, w.shader.clone()))
    }

    pub fn shade_for(&self, shader: &str) -> Option<[[f32; 4]; 9]> {
        self.regs(shader, [0.0; 4], [[0.0; 3]; 3]).map(|(_, c)| c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Software compositor for the HUD's draw list (bilinear sampling, SRCALPHA blending), so the
    /// layout can be checked against a Halo 2 screenshot without starting the game. Writes raw
    /// RGBA8 to $HUDTEST_OUT (1920x1080) when set. $HUDTEST_SHIELD = shield level 0..1 (default 1).
    #[test]
    fn render_reference_frame() {
        let Ok(out) = std::env::var("HUDTEST_OUT") else { return };
        let hud = load().expect("hud data");
        let idx = |k: &str| h2data::weapon_index(k).expect(k);
        let gun = |k: &str, mag: u32, reserve: u32| {
            let d = &h2data::weapons()[idx(k)];
            let charge = std::env::var("HUDTEST_CHARGE").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0);
            let bloom = std::env::var("HUDTEST_BLOOM").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0);
            // HUDTEST_BATTERY / HUDTEST_HEAT = 0..1 (defaults full / cold).
            let battery = std::env::var("HUDTEST_BATTERY").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
            let heat = std::env::var("HUDTEST_HEAT").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0);
            // HUDTEST_RECOVERY = 0..1 through the refire wait (default ready).
            let recovery = std::env::var("HUDTEST_RECOVERY").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
            HudGun { weapon: idx(k), mag, mag_max: d.mag, reserve, battery, heat, overheated: false, uses_battery: d.uses_battery(), charge, bloom, recovery }
        };
        let (w, h) = (1920.0f32, 1080.0f32);
        let dual = std::env::var("HUDTEST_DUAL").is_ok();
        let shield: f32 = std::env::var("HUDTEST_SHIELD").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
        let st = HudState {
            w,
            h,
            time: std::env::var("HUDTEST_TIME").ok().and_then(|v| v.parse().ok()).unwrap_or(0.7),
            shield,
            shield_shown: shield,
            shield_flash: 0.0,
            // HUDTEST_BODY = body health 0..1 (default 1).
            body: std::env::var("HUDTEST_BODY").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0),
            depleted_for: if shield <= 0.0 { Some(0.125) } else { None },
            // HUDTEST_GUN=<key>: the gun in hand (default the SMG); HUDTEST_ZOOM=<level>.
            right: Some(std::env::var("HUDTEST_GUN").map_or_else(
                |_| gun("smg", 60, 180),
                // HUDTEST_MAG=<rounds left> (default a full magazine).
                |k| {
                    let full = h2data::weapons()[idx(&k)].mag;
                    let mag = std::env::var("HUDTEST_MAG").ok().and_then(|v| v.parse().ok()).unwrap_or(full);
                    gun(&k, mag, std::env::var("HUDTEST_RESERVE").ok().and_then(|v| v.parse().ok()).unwrap_or(30))
                },
            )),
            left: if dual { Some(gun("smg", 41, 120)) } else { None },
            back: Some(gun("battle_rifle", 36, 72)),
            frag: std::env::var("HUDTEST_FRAGS").ok().and_then(|v| v.parse().ok()).unwrap_or(0),
            // HUDTEST_PLASMAS / HUDTEST_GSEL (1 frag, 2 plasma).
            plasma: std::env::var("HUDTEST_PLASMAS").ok().and_then(|v| v.parse().ok()).unwrap_or(0),
            grenade_sel: std::env::var("HUDTEST_GSEL").ok().and_then(|v| v.parse().ok()).unwrap_or(1),
            zoom: std::env::var("HUDTEST_ZOOM").ok().and_then(|v| v.parse().ok()).unwrap_or(0),
            // HUDTEST_RED / HUDTEST_HEAD: the reticle on an enemy / on its head.
            red: std::env::var("HUDTEST_RED").is_ok(),
            head: std::env::var("HUDTEST_HEAD").is_ok(),
            crosshair_y: std::env::var("HUDTEST_CROSSY").ok().and_then(|v| v.parse().ok()).unwrap_or(h * 0.5 + 87.0),
            yaw: std::env::var("HUDTEST_YAW").ok().and_then(|v| v.parse().ok()).unwrap_or(0.6),
            blips: vec![(5.0, 10.0, true), (-8.0, 3.0, false)],
            prompts: vec!["Hold X to pick up the Battle Rifle".into()],
            // HUDTEST_BOSS=<health>: a boss bar (and a second, low one) as in a fight.
            bosses: std::env::var("HUDTEST_BOSS").ok().and_then(|v| v.parse::<f32>().ok()).map_or(Vec::new(), |f| {
                vec![
                    crate::bossbar::Bar { name: "Margit, the Fell Omen".into(), frac: f, shown: (f + 0.12).min(1.0), alpha: 1.0 },
                    crate::bossbar::Bar { name: "Godrick the Grafted".into(), frac: 0.18, shown: 0.18, alpha: 1.0 },
                ]
            }),
        };
        let mut frame = hud.evaluate(&st);
        // HUDTEST_MEDALS=<n>: n quick kills' medals (Double Kill .. and the spree at 5), settled.
        if let Some(n) = std::env::var("HUDTEST_MEDALS").ok().and_then(|v| v.parse::<u32>().ok()) {
            for _ in 0..n {
                crate::medals::on_kill();
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
            crate::medals_frame(&hud, &mut frame, w, h);
        }
        // HUDTEST_BANNER=<opacity>: the TERMINAL ACTIVATED banner over it.
        if let Some(a) = std::env::var("HUDTEST_BANNER").ok().and_then(|v| v.parse::<f32>().ok()) {
            crate::banner_frame(&hud, &mut frame, a, w, h);
        }
        let mut tex: HashMap<u64, (u32, u32, Vec<u8>)> = HashMap::new();
        for s in &frame.shades {
            if tex.contains_key(&s.slot) {
                continue;
            }
            let img = &hud.images[&s.img];
            let px = shade_pixels(img, s.shader.as_deref().map(|n| (n, s.regs)), &hud);
            tex.insert(s.slot, (img.w, img.h, px));
        }
        let (cw, ch) = (w as usize, h as usize);
        let mut canvas = vec![0f32; cw * ch * 3];
        // HUDTEST_BGIMG=<raw RGBA 1920x1080>: a screenshot to draw over (layout checks).
        let bgimg = std::env::var("HUDTEST_BGIMG").ok().and_then(|p| std::fs::read(p).ok());
        // HUDTEST_BG=<grey 0..1>: a lighter background shows scope masks' dimming.
        let bg: f32 = std::env::var("HUDTEST_BG").ok().and_then(|v| v.parse().ok()).unwrap_or(-1.0);
        for (i, c) in canvas.chunks_mut(3).enumerate() {
            c.copy_from_slice(&if bg >= 0.0 { [bg, bg, bg] } else { [0.06, 0.07, 0.08] });
            if let Some(b) = bgimg.as_ref().filter(|b| b.len() >= cw * ch * 4) {
                for k in 0..3 {
                    c[k] = b[i * 4 + k] as f32 / 255.0;
                }
            }
        }
        let blend = |canvas: &mut Vec<f32>, x: usize, y: usize, c: [f32; 4]| {
            let i = (y * cw + x) * 3;
            for k in 0..3 {
                canvas[i + k] = canvas[i + k] * (1.0 - c[3]) + c[k] * c[3];
            }
        };
        for d in &frame.draws {
            match d {
                Draw::Rect { p0, p1, col } => {
                    for y in p0[1].max(0.0) as usize..(p1[1].min(h)) as usize {
                        for x in p0[0].max(0.0) as usize..(p1[0].min(w)) as usize {
                            blend(&mut canvas, x, y, *col);
                        }
                    }
                }
                Draw::Image { .. } | Draw::Quad { .. } => {
                    let (slot, pts, col, uvs) = match d {
                        Draw::Image { slot, p0, p1, uv0, uv1, col } => {
                            (slot, [*p0, [p1[0], p0[1]], *p1, [p0[0], p1[1]]], col, [*uv0, [uv1[0], uv0[1]], *uv1, [uv0[0], uv1[1]]])
                        }
                        Draw::Quad { slot, pts, uvs, col } => (slot, *pts, col, *uvs),
                        _ => unreachable!(),
                    };
                    // Pixel -> (s, t) across the parallelogram pts[0] + s (pts[1] - pts[0]) + t (pts[3] - pts[0]).
                    let (ex, ey) = ([pts[1][0] - pts[0][0], pts[1][1] - pts[0][1]], [pts[3][0] - pts[0][0], pts[3][1] - pts[0][1]]);
                    let det = ex[0] * ey[1] - ex[1] * ey[0];
                    if det.abs() < 1e-6 {
                        continue;
                    }
                    let lo = [pts.iter().map(|p| p[0]).fold(f32::MAX, f32::min), pts.iter().map(|p| p[1]).fold(f32::MAX, f32::min)];
                    let hi = [pts.iter().map(|p| p[0]).fold(f32::MIN, f32::max), pts.iter().map(|p| p[1]).fold(f32::MIN, f32::max)];
                    let premul = frame.premul.contains(slot);
                    let Some((tw, th, px)) = tex.get(slot) else { continue };
                    let (tw, th) = (*tw as usize, *th as usize);
                    let sample = |u: f32, v: f32| -> [f32; 4] {
                        let fx = (u * tw as f32 - 0.5).clamp(0.0, (tw - 1) as f32);
                        let fy = (v * th as f32 - 0.5).clamp(0.0, (th - 1) as f32);
                        let (x0, y0) = (fx as usize, fy as usize);
                        let (x1, y1) = ((x0 + 1).min(tw - 1), (y0 + 1).min(th - 1));
                        let (ax, ay) = (fx - x0 as f32, fy - y0 as f32);
                        let g = |x: usize, y: usize, k: usize| px[(y * tw + x) * 4 + k] as f32 / 255.0;
                        let mut o = [0.0; 4];
                        for (k, ok) in o.iter_mut().enumerate() {
                            let top = g(x0, y0, k) * (1.0 - ax) + g(x1, y0, k) * ax;
                            let bot = g(x0, y1, k) * (1.0 - ax) + g(x1, y1, k) * ax;
                            *ok = top * (1.0 - ay) + bot * ay;
                        }
                        o
                    };
                    for y in lo[1].max(0.0) as usize..(hi[1].min(h)).ceil() as usize {
                        for x in lo[0].max(0.0) as usize..(hi[0].min(w)).ceil() as usize {
                            let (dx, dy) = (x as f32 + 0.5 - pts[0][0], y as f32 + 0.5 - pts[0][1]);
                            let tx = (dx * ey[1] - dy * ey[0]) / det;
                            let ty = (ex[0] * dy - ex[1] * dx) / det;
                            if !(0.0..=1.0).contains(&tx) || !(0.0..=1.0).contains(&ty) {
                                continue;
                            }
                            // Bilinear across the four corners' coordinates.
                            let top = [uvs[0][0] + (uvs[1][0] - uvs[0][0]) * tx, uvs[0][1] + (uvs[1][1] - uvs[0][1]) * tx];
                            let bot = [uvs[3][0] + (uvs[2][0] - uvs[3][0]) * tx, uvs[3][1] + (uvs[2][1] - uvs[3][1]) * tx];
                            let s = sample(top[0] + (bot[0] - top[0]) * ty, top[1] + (bot[1] - top[1]) * ty);
                            let c = [s[0] * col[0], s[1] * col[1], s[2] * col[2], s[3] * col[3]];
                            if premul {
                                let i = (y * cw + x) * 3;
                                for k in 0..3 {
                                    canvas[i + k] = canvas[i + k] * (1.0 - c[3]) + c[k];
                                }
                            } else {
                                blend(&mut canvas, x, y, c);
                            }
                        }
                    }
                }
            }
        }
        let bytes: Vec<u8> = canvas.chunks(3).flat_map(|c| [c[0], c[1], c[2], 1.0].map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8)).collect();
        std::fs::write(out, bytes).unwrap();
        println!("{} draws, {} textures", frame.draws.len(), tex.len());
    }
}

#[cfg(test)]
mod image_stats {
    /// HUDTEST_IMG=<name>: one HUD image's size and channel ranges, and a PNG-able dump
    /// (HUDTEST_IMG_OUT=<file.rgba>, w x h RGBA8; 1-channel images as white with that alpha).
    #[test]
    fn hud_image_stats() {
        let Ok(name) = std::env::var("HUDTEST_IMG") else { return };
        let hud = super::load().expect("hud");
        let img = hud.images.get(&name).expect("image");
        let n = (img.w * img.h) as usize;
        let (mut lo, mut hi) = ([1.0f32; 4], [0.0f32; 4]);
        let mut out = Vec::with_capacity(n * 4);
        for i in 0..n {
            let p = img.rgba(i);
            for k in 0..4 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
            out.extend(p.map(|v| (v * 255.0) as u8));
        }
        println!("{name}: {} x {}, {} channels; min {lo:.3?} max {hi:.3?}", img.w, img.h, img.ch);
        if let Ok(f) = std::env::var("HUDTEST_IMG_OUT") {
            std::fs::write(f, out).unwrap();
        }
    }
}
