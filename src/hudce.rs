//! Halo: Combat Evolved's own HUD, drawn when a CE gun is in the right hand (user, 2026-10-31: "can
//! we change the HUD too? for each respective gun?"). The data is CE's unit, grenade and weapon HUD
//! tags from the user's MCC (converter HudCe.cs -> hud_ce.txt + hudpack_ce.bin); the rules follow
//! CE's own code (the Xbox decompilation's hud_draw.c, hud_unit.c, hud_weapon.c; MODLOG "Per-game
//! HUDs"):
//! - a point = the anchor corner + offset (mirrored for right / bottom corners), and the art extends
//!   inward from it; the motion sensor is always bottom left;
//! - colours flash with get_flash_color's cosine pulse; elements of an empty state use their
//!   disabled colour;
//! - meters light the pixels whose fill order is below alpha_multiplier * value + alpha_bias;
//! - numbers are drawn right to left, digit by digit, from CE's digit sprites;
//! - CE blends with "alpha multiply add": the colour is added and the scene darkens by the alpha
//!   (drawn with the renderer's premultiplied mode).
//! MCC draws CE's HUD on Halo 2's scale (one unit = 1/960 of the screen height) with its art at two
//! pixels per unit. Health: the mod keeps Halo 2's recharging shields (user: "keep the health bars
//! but just make the shields recharge like in halo 2 and 3"); the health bar shows the mod's value.

use std::collections::HashMap;
use std::sync::Mutex;

use crate::h2data;
use crate::hud2::{Draw, Frame, HudData, HudGun, HudState, Shade};

/// Screen margins MCC leaves round CE's HUD at 1080p (pixels; scaled with the height), fitted to
/// Halopedia's MCC screenshot (D:\Modding\ce_test\ref\hce_m6d_fp.jpg): left, right, top.
const MARGIN_1080: [f32; 3] = [24.0, 31.0, 18.0];
/// How much further into the corner MCC draws CE's motion sensor than its tag says (HUD units).
const SENSOR_SHIFT: f32 = 20.0;
/// HUD units per pixel of MCC's CE HUD art.
const ART_SCALE: f32 = 0.5;

#[derive(Clone, Copy, Default)]
struct Colors {
    col: [f32; 4],
    flash: [f32; 4],
    dis: [f32; 4],
    period: f32,
    delay: f32,
    count: f32,
    length: f32,
    reverse: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Static,
    Meter,
    Number,
    Overlay,
    Cross,
    Point,
}

#[derive(Clone)]
struct El {
    kind: Kind,
    state: u8,
    corner: i8,
    ox: f32,
    oy: f32,
    sx: f32,
    sy: f32,
    img: Option<String>,
    colors: Colors,
    // Meters.
    min: [f32; 4],
    max: [f32; 4],
    fcol: [f32; 4],
    empty: [f32; 4],
    mflags: u32,
    minv: f32,
    am: f32,
    ab: f32,
    vs: f32,
    fade: f32,
    opac: f32,
    mid: [f32; 4],
    hi: f32,
    lo: f32,
    // Numbers.
    digits: u32,
    lead: bool,
    zoomonly: bool,
    divclip: bool,
    // Overlays.
    types: u32,
    flashes: bool,
    // Crosshairs.
    notzoomed: bool,
}

#[derive(Default)]
struct Block {
    corner: u8,
    parent: Option<String>,
    inherit: bool,
    cut: [f32; 4],
    gcut: f32,
    els: Vec<El>,
}

#[derive(Default)]
pub struct CeHud {
    blocks: HashMap<String, Block>,
    digits: Vec<String>,
    digit_width: f32,
    unit: Option<String>,
    gren_frag: Option<String>,
    gren_plasma: Option<String>,
    weapons: HashMap<String, String>,
}

/// When each (block, state) started flashing (seconds of HUD time), for the flash pulse.
static FLASH_SINCE: Mutex<Option<HashMap<(String, u8), f32>>> = Mutex::new(None);

fn hex(s: &str) -> [f32; 4] {
    let v = u32::from_str_radix(s, 16).unwrap_or(0);
    let c = |sh: u32| ((v >> sh) & 0xFF) as f32 / 255.0;
    [c(16), c(8), c(0), c(24)]
}

impl CeHud {
    pub fn is_empty(&self) -> bool {
        self.weapons.is_empty()
    }

    /// One hud_ce.txt line of the CE HUD (kinds ceblock, ceel, cedigits, ceunit, cegren, ceweapon).
    pub fn parse_line(&mut self, kind: &str, rest: &str) {
        let mut words = rest.split_whitespace();
        let kv = h2data::parse_kv(rest);
        let f = |k: &str, d: f32| kv.get(k).and_then(|v| v.parse::<f32>().ok()).unwrap_or(d);
        let h = |k: &str| kv.get(k).map_or([0.0; 4], |v| hex(v));
        match kind {
            "ceblock" => {
                let Some(name) = words.next() else { return };
                let cut: Vec<f32> = kv.get("cut").map_or(Vec::new(), |v| v.split(',').filter_map(|x| x.parse().ok()).collect());
                let b = self.blocks.entry(name.to_string()).or_default();
                b.corner = f("corner", 0.0) as u8;
                b.parent = kv.get("parent").filter(|p| **p != "-").map(|p| p.to_string());
                b.inherit = f("inherit", 0.0) != 0.0;
                for (i, c) in cut.iter().take(4).enumerate() {
                    b.cut[i] = *c;
                }
                b.gcut = f("gcut", 0.0);
            }
            "ceel" => {
                let (Some(block), Some(k)) = (words.next(), words.next()) else { return };
                let kind = match k {
                    "static" => Kind::Static,
                    "meter" => Kind::Meter,
                    "number" => Kind::Number,
                    "overlay" => Kind::Overlay,
                    "cross" => Kind::Cross,
                    "point" => Kind::Point,
                    _ => return,
                };
                let el = El {
                    kind,
                    state: f("state", 0.0) as u8,
                    corner: f("corner", -1.0) as i8,
                    ox: f("ox", 0.0),
                    oy: f("oy", 0.0),
                    sx: f("sx", 1.0),
                    sy: f("sy", 1.0),
                    img: kv.get("img").filter(|v| **v != "-").map(|v| v.to_string()),
                    colors: Colors {
                        col: h("col"),
                        flash: h("flash"),
                        dis: h("dis"),
                        period: f("fp", 0.0),
                        delay: f("fd", 0.0),
                        count: f("fn", 0.0),
                        length: f("fl", 0.0),
                        reverse: f("rev", 0.0) != 0.0,
                    },
                    min: h("min"),
                    max: h("max"),
                    fcol: h("fcol"),
                    empty: h("empty"),
                    mflags: f("mflags", 0.0) as u32,
                    minv: f("minv", 0.0),
                    am: f("am", 1.0),
                    ab: f("ab", 0.0),
                    vs: f("vs", 0.0),
                    fade: f("fade", 1.0),
                    opac: f("opac", 0.0),
                    mid: h("mid"),
                    hi: f("hi", 1.0),
                    lo: f("lo", 0.0),
                    digits: f("digits", 0.0) as u32,
                    lead: f("lead", 0.0) != 0.0,
                    zoomonly: f("zoomonly", 0.0) != 0.0,
                    divclip: f("divclip", 0.0) != 0.0,
                    types: f("types", 0.0) as u32,
                    flashes: f("flashes", 0.0) != 0.0,
                    notzoomed: f("notzoomed", 0.0) != 0.0,
                };
                self.blocks.entry(block.to_string()).or_default().els.push(el);
            }
            "cedigits" => {
                self.digits = kv.get("img").map_or(Vec::new(), |v| v.split(',').map(|s| s.to_string()).collect());
                self.digit_width = f("sw", 18.0);
            }
            "ceunit" => self.unit = words.next().map(|s| s.to_string()),
            "cegren" => {
                let (Some(which), Some(block)) = (words.next(), words.next()) else { return };
                if which == "frag" {
                    self.gren_frag = Some(block.to_string());
                } else {
                    self.gren_plasma = Some(block.to_string());
                }
            }
            "ceweapon" => {
                if let (Some(key), Some(block)) = (words.next(), words.next()) {
                    self.weapons.insert(key.to_string(), block.to_string());
                }
            }
            _ => {}
        }
    }

    /// The CE weapon HUD block for a gun, if it's a CE gun with one.
    pub fn weapon_block(&self, weapon: usize) -> Option<&str> {
        let key = &h2data::weapons().get(weapon)?.key;
        self.weapons.get(key).map(|s| s.as_str())
    }
}

/// CE's get_flash_color: the default colour, or while flashing (since `since` seconds of HUD time)
/// `count` pulses of `length` every `delay + length`, repeating every `period`.
fn flash_color(c: &Colors, now: f32, since: Option<f32>) -> [f32; 4] {
    let Some(t0) = since else { return c.col };
    if c.period <= 0.0 {
        return if c.reverse { c.col } else { c.flash };
    }
    let t = (now - t0).rem_euclid(c.period);
    let step = c.delay + c.length;
    let (a, b) = if c.reverse { (c.flash, c.col) } else { (c.col, c.flash) };
    if step > 0.0 && t < c.count * step {
        let tt = t.rem_euclid(step);
        if tt < c.length {
            let k = (1.0 - ((tt / c.length * std::f32::consts::TAU).cos() + 1.0) * 0.5).clamp(0.0, 1.0).sqrt();
            return [0, 1, 2, 3].map(|i| a[i] + (b[i] - a[i]) * k);
        }
        return a;
    }
    c.col
}

/// One state's draw flags: flashing (and since when), disabled.
#[derive(Clone, Copy, Default)]
struct StateFlags {
    flashing: bool,
    disabled: bool,
    since: Option<f32>,
}

/// CE's weapon interface state, from the mod's gun.
struct WeaponState {
    rem: f32,
    loaded: f32,
    heat: f32,
    /// Battery left, percent.
    battery: f32,
    overheated: bool,
    mag_max: f32,
}

impl WeaponState {
    fn of(g: &HudGun) -> Self {
        WeaponState {
            rem: g.reserve as f32,
            loaded: g.mag as f32,
            heat: g.heat,
            battery: if g.uses_battery { (g.battery * 100.0).round() } else { 100.0 },
            overheated: g.overheated,
            mag_max: g.mag_max.max(1) as f32,
        }
    }

    /// numbers[state]: total, loaded, heat (0..255), battery percent.
    fn number(&self, state: u8) -> f32 {
        match state {
            0 => self.rem,
            1 => self.loaded,
            2 => self.heat * 255.0,
            3 => self.battery,
            _ => 0.0,
        }
    }
}

struct Ctx<'a> {
    hud: &'a HudData,
    st: &'a HudState,
    fr: &'a mut Frame,
    /// Pixels per HUD unit.
    u: f32,
    /// Window edges: left, right, top, bottom.
    win: [f32; 4],
    flash: HashMap<(String, u8), f32>,
}

impl Ctx<'_> {
    /// The flags for (block, state), keeping when its flashing began.
    fn flags(&mut self, block: &str, state: u8, flashing: bool, disabled: bool) -> StateFlags {
        let key = (block.to_string(), state);
        let since = if flashing { Some(*self.flash.entry(key).or_insert(self.st.time)) } else {
            self.flash.remove(&key);
            None
        };
        StateFlags { flashing, disabled, since }
    }

    /// The point for an element: corner 0 top left, 1 top right, 2 bottom left, 3 bottom right,
    /// 4 centre (the crosshair), 5-8 MCC's top / bottom / left / right centres.
    fn point(&self, corner: u8, ox: f32, oy: f32) -> [f32; 2] {
        let [l, r, t, b] = self.win;
        let u = self.u;
        let cx = self.st.w * 0.5;
        let cy = self.st.crosshair_y;
        match corner {
            0 => [l + ox * u, t + oy * u],
            1 => [r - ox * u, t + oy * u],
            2 => [l + ox * u, b - oy * u],
            3 => [r - ox * u, b - oy * u],
            5 => [cx + ox * u, t + oy * u],
            6 => [cx + ox * u, b - oy * u],
            7 => [l + ox * u, self.st.h * 0.5 + oy * u],
            8 => [r - ox * u, self.st.h * 0.5 + oy * u],
            _ => [cx + ox * u, cy + oy * u],
        }
    }

    /// Where art of this size goes from a point: it extends inward from the corner.
    fn rect(corner: u8, p: [f32; 2], w: f32, h: f32) -> ([f32; 2], [f32; 2]) {
        let (x0, x1) = match corner {
            1 | 3 | 8 => (p[0] - w, p[0]),
            0 | 2 | 7 => (p[0], p[0] + w),
            _ => (p[0] - w * 0.5, p[0] + w * 0.5),
        };
        let (y0, y1) = match corner {
            2 | 3 | 6 => (p[1] - h, p[1]),
            0 | 1 | 5 => (p[1], p[1] + h),
            _ => (p[1] - h * 0.5, p[1] + h * 0.5),
        };
        ([x0, y0], [x1, y1])
    }

    /// Draws `img` (as it is, premultiplied blend) at an element's place in `col`.
    fn image(&mut self, img: &str, corner: u8, ox: f32, oy: f32, sx: f32, sy: f32, col: [f32; 4]) {
        let Some(im) = self.hud.images.get(img) else { return };
        let (w, h) = (im.w as f32 * ART_SCALE * sx * self.u, im.h as f32 * ART_SCALE * sy * self.u);
        let p = self.point(corner, ox, oy);
        let (p0, p1) = Self::rect(corner, p, w, h);
        self.raw(img, p0, p1, col);
    }

    fn raw(&mut self, img: &str, p0: [f32; 2], p1: [f32; 2], col: [f32; 4]) {
        let slot = crate::hud2::hash(("ceraw", img));
        self.fr.shades.push(Shade { slot, key: slot, img: img.to_string(), shader: Some("@raw".into()), regs: [[0.0; 4]; 9] });
        self.fr.premul.push(slot);
        // ImGui skips images with no alpha; CE's additive colours have none.
        let col = [col[0], col[1], col[2], col[3].max(1.0 / 255.0)];
        self.fr.draws.push(Draw::Image { slot, p0, p1, uv0: [0.0, 0.0], uv1: [1.0, 1.0], col });
    }

    fn color(&self, el: &El, f: &StateFlags) -> [f32; 4] {
        if f.disabled {
            el.colors.dis
        } else if f.flashing {
            flash_color(&el.colors, self.st.time, f.since)
        } else {
            el.colors.col
        }
    }

    /// hud_draw_meter: the meter's art shaded for these values (0..255) on the CPU.
    fn meter(&mut self, block: &str, el: &El, corner: u8, min_value: f32, max_value: f32, f: &StateFlags, min_c: [f32; 4], max_c: [f32; 4]) {
        let Some(img) = el.img.as_ref() else { return };
        let thr = |v: f32| ((el.am * v + el.ab).round().clamp(0.0, 255.0)).max(el.minv) / 255.0;
        let (min_a, max_a) = (thr(min_value), thr(max_value));
        let (lo, hi, flash) = if f.disabled {
            ([0.0; 3], [0.0; 3], [0.0; 3])
        } else if el.mflags & 1 == 0 {
            ([min_c[0], min_c[1], min_c[2]], [max_c[0], max_c[1], max_c[2]], [el.fcol[0], el.fcol[1], el.fcol[2]])
        } else if f.flashing {
            ([max_c[0], max_c[1], max_c[2]], [max_c[0], max_c[1], max_c[2]], [0.0; 3])
        } else {
            ([min_c[0], min_c[1], min_c[2]], [min_c[0], min_c[1], min_c[2]], [0.0; 3])
        };
        let bg = [el.empty[0], el.empty[1], el.empty[2], 1.0 - el.empty[3]];
        let mut regs = [[0.0f32; 4]; 9];
        regs[0] = [lo[0], lo[1], lo[2], min_a];
        regs[1] = [hi[0], hi[1], hi[2], 0.0];
        regs[2] = [flash[0], flash[1], flash[2], max_a];
        regs[3] = bg;
        regs[4] = [1.0 - el.opac, 1.0 - el.opac, 1.0 - el.opac, el.fade];
        regs[5] = [if el.mflags & 32 != 0 { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0];
        let Some(im) = self.hud.images.get(img) else { return };
        let (w, h) = (im.w as f32 * ART_SCALE * el.sx * self.u, im.h as f32 * ART_SCALE * el.sy * self.u);
        let p = self.point(corner, el.ox, el.oy);
        let (p0, p1) = Self::rect(corner, p, w, h);
        let slot = crate::hud2::hash(("cemeter", block, img, el.state));
        let q: Vec<i32> = regs.iter().flat_map(|r| r.iter().map(|v| (v * 1000.0) as i32)).collect();
        let key = crate::hud2::hash((img, q));
        self.fr.shades.push(Shade { slot, key, img: img.clone(), shader: Some("@cemeter".into()), regs });
        self.fr.premul.push(slot);
        self.fr.draws.push(Draw::Image { slot, p0, p1, uv0: [0.0, 0.0], uv1: [1.0, 1.0], col: [1.0, 1.0, 1.0, 1.0] });
    }

    /// hud_draw_numbers: right to left from CE's cursor rule.
    fn number(&mut self, ce: &CeHud, el: &El, corner: u8, value: f32, col: [f32; 4]) {
        if ce.digits.len() < 10 {
            return;
        }
        let u = self.u;
        let sw = ce.digit_width;
        let mut v = value.max(0.0).round() as i64;
        let p = self.point(corner, el.ox, el.oy);
        let n = el.digits as f32;
        let mut x = match corner {
            0 | 2 | 7 => p[0] + (n - 2.0) * sw * u,
            1 | 3 | 8 => p[0],
            _ => p[0] + (n - 1.0) * sw * u * 0.5,
        };
        for _ in 0..el.digits {
            if v == 0 && !el.lead {
                break;
            }
            let img = ce.digits[(v % 10) as usize].clone();
            if let Some(im) = self.hud.images.get(&img) {
                let (w, h) = (im.w as f32 * ART_SCALE * u, im.h as f32 * ART_SCALE * u);
                let (p0, p1) = Self::rect(corner, [x, p[1]], w, h);
                self.raw(&img, p0, p1, col);
            }
            x -= sw * u;
            v /= 10;
        }
    }
}

/// The overlay flags (show on flashing 1, empty 2, reload/overheat 4, default 8, always 16).
fn overlay_flags(state: u8, ws: &WeaponState, cut: &[f32; 4]) -> u32 {
    let (flashing, empty, reload) = match state {
        0 => (ws.rem <= cut[0], ws.rem <= 0.0, false),
        1 => (ws.loaded <= cut[1], ws.loaded <= 0.0, false),
        2 => (ws.heat * 100.0 >= cut[2] && cut[2] > 0.0, ws.battery <= 0.0, ws.overheated),
        3 => (ws.battery <= cut[3], ws.battery <= 0.0, ws.overheated),
        _ => (false, false, false),
    };
    let mut f = 16;
    if flashing {
        f |= 1;
    }
    if empty {
        f |= 2;
    }
    if reload {
        f |= 4;
    }
    if f == 16 {
        f |= 8;
    }
    f
}

/// Draws the CE HUD for the right-hand CE gun: Chief's unit HUD (shields, health, motion sensor),
/// the selected grenade's panel and the gun's weapon HUD chain with its crosshairs. Returns false
/// if there's nothing to draw it with (the caller then draws Halo 2's).
pub fn draw(hud: &HudData, ce: &CeHud, st: &HudState, gun: &HudGun, top: &str, fr: &mut Frame) -> bool {
    let (prim, _, _) = hud.scales(st.h);
    let k = st.h / 1080.0;
    let win = [MARGIN_1080[0] * k, st.w - MARGIN_1080[1] * k, MARGIN_1080[2] * k, st.h];
    let flash = FLASH_SINCE.lock().ok().and_then(|mut g| g.take()).unwrap_or_default();
    let mut c = Ctx { hud, st, fr, u: prim, win, flash };
    let zoomed = st.zoom > 0;

    // Unit HUD.
    if let Some(b) = ce.unit.as_ref().and_then(|n| ce.blocks.get(n)) {
        let shield_flash = c.flags("unit", 11, st.shield < 0.25, false);
        let health_flash = c.flags("unit", 13, st.shield <= 0.0, false);
        let mut sensor_center = None;
        for el in &b.els {
            let corner = if el.corner >= 0 { el.corner as u8 } else { b.corner };
            match (el.kind, el.state) {
                (Kind::Static, 11) | (Kind::Static, 13) => {
                    let f = if el.state == 11 { shield_flash } else { health_flash };
                    let col = c.color(el, &f);
                    if let Some(img) = &el.img {
                        c.image(img, corner, el.ox, el.oy, el.sx, el.sy, col);
                    }
                }
                (Kind::Meter, 12) => {
                    let vs = if el.vs > 0.0 { el.vs } else { 255.0 };
                    let v = (st.shield.clamp(0.0, 1.0) * vs).round().min(255.0);
                    let last = (st.shield_shown.clamp(0.0, 1.0) * vs).round().min(255.0).max(v);
                    c.meter("unit", el, corner, v, last, &shield_flash, el.min, el.max);
                }
                (Kind::Meter, 14) => {
                    let vs = if el.vs > 0.0 { el.vs } else { 8.0 };
                    let body = st.body.clamp(0.0, 1.0);
                    let (mn, mx) = if body >= el.hi {
                        (el.max, el.max)
                    } else if body <= el.lo {
                        (el.min, el.min)
                    } else {
                        (el.mid, el.mid)
                    };
                    let v = (body * vs).floor().min(255.0);
                    c.meter("unit", el, corner, v, v, &health_flash, mn, mx);
                }
                // Motion sensor: bottom left. MCC draws it 20 units further out than its offsets
                // (into the corner, cut by the screen's bottom edge), fitted to the MCC screenshot.
                (Kind::Static, 15) | (Kind::Static, 16) => {
                    if let Some(img) = &el.img {
                        let col = el.colors.col;
                        c.image(img, 2, el.ox - SENSOR_SHIFT, el.oy - SENSOR_SHIFT, el.sx, el.sy, col);
                    }
                }
                (Kind::Point, 17) => sensor_center = Some(c.point(2, el.ox - SENSOR_SHIFT, el.oy - SENSOR_SHIFT)),
                _ => {}
            }
        }
        if let Some(p) = sensor_center {
            hud.draw_sensor(c.fr, st, p, prim, false);
        }
    }

    // The selected grenade type's panel.
    let (gname, count) = if st.grenade_sel == 1 { (ce.gren_frag.as_ref(), st.frag) } else { (ce.gren_plasma.as_ref(), st.plasma) };
    if let Some((name, b)) = gname.and_then(|n| ce.blocks.get(n).map(|b| (n, b))) {
        let f = c.flags(name, 20, (count as f32) <= b.gcut, count == 0);
        for el in &b.els {
            let corner = if el.corner >= 0 { el.corner as u8 } else { b.corner };
            match el.kind {
                Kind::Static => {
                    let col = c.color(el, &f);
                    if let Some(img) = &el.img {
                        c.image(img, corner, el.ox, el.oy, el.sx, el.sy, col);
                    }
                }
                Kind::Number => {
                    let col = c.color(el, &f);
                    c.number(ce, el, corner, count as f32, col);
                }
                Kind::Overlay => {
                    let types = if f.flashing { 1 } else { 8 } | 16;
                    if el.types & types != 0 {
                        let col = if el.flashes && f.flashing { flash_color(&el.colors, st.time, f.since) } else { el.colors.col };
                        if let Some(img) = &el.img {
                            c.image(img, corner, el.ox, el.oy, el.sx, el.sy, col);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // The weapon HUD chain: parents first (render_weapon_hud draws its parent before itself).
    let ws = WeaponState::of(gun);
    let mut chain = Vec::new();
    let mut cur = Some(top.to_string());
    while let Some(n) = cur {
        if chain.len() > 8 {
            break;
        }
        cur = ce.blocks.get(&n).and_then(|b| b.parent.clone());
        chain.push(n);
    }
    let top_cut = ce.blocks.get(top).map_or([0.0; 4], |b| b.cut);
    for name in chain.iter().rev() {
        let Some(b) = ce.blocks.get(name) else { continue };
        let cut = if b.inherit { top_cut } else { b.cut };
        let flags: Vec<StateFlags> = (0u8..4)
            .map(|s| {
                let (flashing, disabled) = match s {
                    0 => (ws.rem <= cut[0], ws.rem <= 0.0),
                    1 => (ws.loaded <= cut[1], false),
                    2 => (ws.heat * 100.0 >= cut[2] && cut[2] > 0.0, false),
                    _ => (ws.battery <= cut[3], ws.battery <= 0.0),
                };
                c.flags(name, s, flashing, disabled)
            })
            .collect();
        let fl = |s: u8| flags.get(s as usize).copied().unwrap_or_default();
        for el in &b.els {
            let corner = if el.corner >= 0 { el.corner as u8 } else { b.corner };
            match el.kind {
                Kind::Static => {
                    // Centre-anchored art (the sniper's angle ticks) belongs to the scope.
                    if corner == 4 && !zoomed {
                        continue;
                    }
                    let col = c.color(el, &fl(el.state));
                    if let Some(img) = &el.img {
                        c.image(img, corner, el.ox, el.oy, el.sx, el.sy, col);
                    }
                }
                Kind::Meter => {
                    let v = ws.number(el.state).clamp(0.0, 255.0);
                    c.meter(name, el, corner, v, v, &fl(el.state), el.min, el.max);
                }
                Kind::Number => {
                    if el.state > 3 || (el.zoomonly && !zoomed) {
                        continue;
                    }
                    let mut v = ws.number(el.state);
                    if el.divclip {
                        v = (v / ws.mag_max).floor();
                    }
                    let col = c.color(el, &fl(el.state));
                    c.number(ce, el, corner, v, col);
                }
                Kind::Overlay => {
                    let types = overlay_flags(el.state, &ws, &cut);
                    if el.types & types == 0 {
                        continue;
                    }
                    let f = fl(el.state);
                    let col = if el.flashes && f.flashing { flash_color(&el.colors, st.time, f.since) } else { el.colors.col };
                    if let Some(img) = &el.img {
                        c.image(img, corner, el.ox, el.oy, el.sx, el.sy, col);
                    }
                }
                Kind::Cross => {
                    if (el.zoomonly && !zoomed) || (el.notzoomed && zoomed) {
                        continue;
                    }
                    // Crosshair types (wphi plugin): 0 aim, 1 zoom overlay (drawn by the scope block),
                    // 3 should reload, 4 heat, 5 total ammo, 6 battery, 7 reload/overheat,
                    // 10 low ammo and none left; the rest need trigger state the mod doesn't keep.
                    let (show, flashing) = match el.state {
                        0 => (true, st.red),
                        3 => (ws.rem > 0.0 && ws.loaded <= cut[1] && gun.mag_max > 0, true),
                        4 => (ws.heat * 100.0 >= cut[2] && cut[2] > 0.0, true),
                        5 => (ws.rem <= cut[0] && gun.mag_max > 0, true),
                        6 => (gun.uses_battery && ws.battery <= cut[3], true),
                        7 => (ws.overheated, true),
                        10 => (ws.rem <= 0.0 && ws.loaded <= cut[1] && gun.mag_max > 0 && (ws.loaded > 0.0 || ws.rem > 0.0), true),
                        _ => (false, false),
                    };
                    if !show {
                        continue;
                    }
                    let since = if el.state == 0 { None } else { c.flags(name, 100 + el.state, true, false).since };
                    let col = if el.flashes && flashing {
                        if el.state == 0 { flash_color(&el.colors, st.time, Some(st.time - 0.5 * el.colors.length.max(0.01))) } else { flash_color(&el.colors, st.time, since) }
                    } else {
                        el.colors.col
                    };
                    // The aim crosshair turns its flash colour on a target (red).
                    let col = if el.state == 0 && el.flashes && st.red { el.colors.flash } else { col };
                    if let Some(img) = &el.img {
                        c.image(img, 4, el.ox, el.oy, el.sx, el.sy, col);
                    }
                }
                Kind::Point => {}
            }
        }
    }
    if let Ok(mut g) = FLASH_SINCE.lock() {
        *g = Some(c.flash);
    }
    true
}
