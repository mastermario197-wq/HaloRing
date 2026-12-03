//! Halo 4's own HUD, drawn when a Halo 4 gun is in the right hand (user, 2026-11-11: "finish halo 4s
//! guns and HUD"). Halo 4 draws its HUD with CUI screens; the converter (HudH4.cs) flattens them to
//! widgets on a 1280 x 720 screen in hud_h4.txt (art in hudpack_h4.bin):
//! - the shield bar (top centre): Halo 4's meter, lit where the art's blue is at or under the value
//!   (its blue runs 0..255 left to right), a white "recent damage" layer and a red flash when empty;
//! - frag and plasma grenades (top left): icon-font glyphs and counts;
//! - the weapon panel (top right): the gun's glyph, the ammo strip (two-tone: its blue numbers the
//!   rounds 1..N; spent ones in the dim colour), the reserve count;
//! - the reticle, around the mod's crosshair point;
//! - the motion sensor (bottom left): Halo 4's backing is vector art the converter can't read, so a
//!   tinted disk, with Halo 4's blip art.
//! Numbers use the mod's Halo 2 HUD font.
//! Reticles move as Halo 4's do: CUI binds an animation to a value of the gun (the spread bloom, the
//! charge, the sniper's refire wait), and the converter exports those tracks with each widget.

use std::collections::HashMap;

use crate::h2data;
use crate::hud2::{Draw, Frame, HudData, HudGun, HudState, Shade};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Img,
    Meter,
    Number,
    Glyph,
    Flash,
}

/// What a reticle animation follows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Input {
    /// Spread bloom from continuous fire (0 at rest).
    Spread,
    /// Charge-up (0 at rest).
    Charge,
    /// Through the refire wait (1 when ready: the sniper's arcs regrow after a shot).
    Recovery,
}

impl Input {
    /// Every input rests at 0: no bloom, no charge, and (Halo 4's prop_barrel_recovery_fraction) none
    /// of the refire wait left.
    fn rest(self) -> f32 {
        0.0
    }
}

#[derive(Clone, Copy)]
enum Prop {
    Left,
    Top,
    Width,
    Height,
    Scale,
    Opacity,
    Rotation,
}

/// One animated property: (input 0..1, value) keys. A widget's line holds its resting pose; a track
/// adds how far its value has moved from the value at rest.
#[derive(Clone)]
struct Track {
    input: Input,
    prop: Prop,
    keys: Vec<(f32, f32)>,
}

fn sample(keys: &[(f32, f32)], t: f32) -> f32 {
    let Some(&(t0, v0)) = keys.first() else { return 0.0 };
    if t <= t0 {
        return v0;
    }
    for k in keys.windows(2) {
        let ((a, va), (b, vb)) = (k[0], k[1]);
        if t <= b {
            return if b > a { va + (vb - va) * (t - a) / (b - a) } else { vb };
        }
    }
    keys.last().map_or(0.0, |k| k.1)
}

fn parse_prop(s: &str) -> Option<Prop> {
    Some(match s {
        "left" => Prop::Left,
        "top" => Prop::Top,
        "width" => Prop::Width,
        "height" => Prop::Height,
        "scale" => Prop::Scale,
        "opacity" => Prop::Opacity,
        "rotation" => Prop::Rotation,
        _ => return None,
    })
}

/// zin=left:53/opacity:0.7/top:7 (scoped: how far each property moves from rest).
fn parse_zoom(s: &str) -> Vec<(Prop, f32)> {
    s.split('/')
        .filter_map(|t| {
            let (p, v) = t.split_once(':')?;
            Some((parse_prop(p)?, v.parse().ok()?))
        })
        .collect()
}

/// anim=spread/left:0:-25:1:10/top:0:-26:1:9+recovery/...
fn parse_anim(s: &str) -> Vec<Track> {
    let mut out = Vec::new();
    for a in s.split('+') {
        let mut parts = a.split('/');
        let input = match parts.next() {
            Some("spread") => Input::Spread,
            Some("charge") => Input::Charge,
            Some("recovery") => Input::Recovery,
            _ => continue,
        };
        for t in parts {
            let mut f = t.split(':');
            let Some(prop) = f.next().and_then(parse_prop) else { continue };
            let nums: Vec<f32> = f.filter_map(|v| v.parse().ok()).collect();
            let keys: Vec<(f32, f32)> = nums.chunks_exact(2).map(|c| (c[0], c[1])).collect();
            if !keys.is_empty() {
                out.push(Track { input, prop, keys });
            }
        }
    }
    out
}

#[derive(Clone)]
struct W {
    kind: Kind,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    sc: f32,
    px: f32,
    py: f32,
    rot: f32,
    fx: bool,
    fy: bool,
    op: f32,
    col: [f32; 4],
    col2: Option<[f32; 4]>,
    /// The colour with the reticle on an enemy (Halo 4's red; None: not part of the reticle).
    cole: Option<[f32; 4]>,
    /// Shown only with the reticle on a head (the precision guns' centre dot).
    head: bool,
    ret: bool,
    zoom: i8,
    just: u8,
    size: f32,
    img: Option<String>,
    arg: String,
    /// The parents' opacity and the widget's own at rest (its opacity can be animated).
    opp: f32,
    opo: f32,
    anim: Vec<Track>,
    /// Scoped: how far properties move from rest (Halo 4's zoom-in animation).
    zin: Vec<(Prop, f32)>,
}

impl W {
    /// The widget posed for the gun's spread, charge and refire wait, and the scope.
    fn posed(&self, gun: &HudGun, zoomed: bool) -> W {
        let mut p = self.clone();
        let mut own = self.opo;
        let mut fades = false;
        let moves = self.anim.iter().map(|tr| {
            let v = match tr.input {
                Input::Spread => gun.bloom,
                Input::Charge => gun.charge,
                // Halo 4's barrel recovery fraction is the part of the refire wait still to go (1 just
                // after a shot, 0 ready): the Sniper Rifle rests as a bright dot and its arcs spring
                // out after a shot and close in. Read the other way round they stood open all the time
                // (user, 2026-11-14: "halo 4 sniper crosshair still wrong").
                Input::Recovery => 1.0 - gun.recovery,
            };
            (tr.prop, sample(&tr.keys, v.clamp(0.0, 1.0)) - sample(&tr.keys, tr.input.rest()))
        });
        let zoom = self.zin.iter().copied().filter(|_| zoomed);
        for (prop, d) in moves.chain(zoom) {
            match prop {
                Prop::Left => p.x += d,
                Prop::Top => p.y += d,
                Prop::Width => p.w += d,
                Prop::Height => p.h += d,
                Prop::Scale => p.sc += d,
                Prop::Rotation => p.rot += d,
                Prop::Opacity => {
                    own += d;
                    fades = true;
                }
            }
        }
        if fades {
            p.op = self.opp * own.clamp(0.0, 1.0);
        }
        p
    }
}

#[derive(Clone)]
struct Sensor {
    x: f32,
    y: f32,
    r: f32,
    img: String,
    col: [f32; 4],
    op: f32,
    blip: Option<String>,
}

#[derive(Default)]
pub struct H4Hud {
    blocks: HashMap<String, Vec<W>>,
    weapons: HashMap<String, String>,
    sensor: Option<Sensor>,
}

/// AARRGGBB -> RGBA 0..1. CUI's colours are linear: the square root brings them to the screen's
/// gamma (as hud2's gen-3 shaders do); as they were, the blue HUD was faint over Elden Ring's scenes.
fn argb(s: &str) -> [f32; 4] {
    let v = u32::from_str_radix(s, 16).unwrap_or(0xFFFF_FFFF);
    let c = |sh: u32| ((v >> sh) & 0xFF) as f32 / 255.0;
    [c(16).sqrt(), c(8).sqrt(), c(0).sqrt(), c(24)]
}

impl H4Hud {
    pub fn is_empty(&self) -> bool {
        self.weapons.is_empty()
    }

    pub fn parse_line(&mut self, kind: &str, rest: &str) {
        let words: Vec<&str> = rest.split_whitespace().collect();
        let kv: HashMap<&str, &str> = words.iter().filter_map(|w| w.split_once('=')).collect();
        let f = |k: &str, d: f32| kv.get(k).and_then(|v| v.parse::<f32>().ok()).unwrap_or(d);
        match kind {
            "h4w" if words.len() >= 3 => {
                let kind = match words[1] {
                    "img" => Kind::Img,
                    "meter" => Kind::Meter,
                    "number" => Kind::Number,
                    "glyph" => Kind::Glyph,
                    "flash" => Kind::Flash,
                    _ => return,
                };
                let w = W {
                    kind,
                    x: f("x", 0.0),
                    y: f("y", 0.0),
                    w: f("w", 0.0),
                    h: f("h", 0.0),
                    sc: f("sc", 1.0),
                    px: f("px", 0.0),
                    py: f("py", 0.0),
                    rot: f("rot", 0.0),
                    fx: f("fx", 0.0) != 0.0,
                    fy: f("fy", 0.0) != 0.0,
                    op: f("op", 1.0),
                    col: argb(kv.get("col").copied().unwrap_or("FFFFFFFF")),
                    col2: kv.get("col2").map(|c| argb(c)),
                    cole: kv.get("cole").map(|c| argb(c)),
                    head: f("head", 0.0) != 0.0,
                    ret: f("ret", 0.0) != 0.0,
                    zoom: f("zoom", -1.0) as i8,
                    just: f("just", 0.0) as u8,
                    size: f("size", 16.0),
                    img: kv.get("img").filter(|v| **v != "-").map(|v| v.to_string()),
                    arg: kv.get("arg").copied().unwrap_or("-").to_string(),
                    opp: f("opp", 1.0),
                    opo: f("opo", 1.0),
                    anim: kv.get("anim").map(|a| parse_anim(a)).unwrap_or_default(),
                    zin: kv.get("zin").map(|a| parse_zoom(a)).unwrap_or_default(),
                };
                self.blocks.entry(words[0].to_string()).or_default().push(w);
            }
            "h4sensor" => {
                self.sensor = Some(Sensor {
                    x: f("x", 247.0),
                    y: f("y", 646.0),
                    r: f("r", 50.0),
                    img: kv.get("img").copied().unwrap_or("h4_radar_disk").to_string(),
                    // Kept dark as the tag has it (gamma-lifted, the backing turned a pale grey disk).
                    col: argb(kv.get("col").copied().unwrap_or("FF2A3A59")).map(|v| v * v),
                    op: f("op", 0.35) * 1.4,
                    blip: kv.get("blip").filter(|v| **v != "-").map(|v| v.to_string()),
                });
            }
            "h4weapon" if words.len() >= 2 => {
                self.weapons.insert(words[0].to_string(), words[1].to_string());
            }
            _ => {}
        }
    }

    /// The HUD block of a gun, when it is Halo 4's.
    pub fn weapon_block(&self, weapon: usize) -> Option<&str> {
        let key = h2data::weapons().get(weapon)?.key.as_str();
        self.weapons.get(key).map(|s| s.as_str())
    }
}

struct Ctx<'a> {
    hud: &'a HudData,
    st: &'a HudState,
    fr: &'a mut Frame,
    /// Screen pixels per virtual pixel, and the left edge of the 16:9 frame.
    s: f32,
    x0: f32,
}

impl Ctx<'_> {
    fn at(&self, w: &W, x: f32, y: f32) -> [f32; 2] {
        if w.ret {
            [self.st.w * 0.5 + (x - 640.0) * self.s, self.st.crosshair_y + (y - 360.0) * self.s]
        } else {
            [self.x0 + x * self.s, y * self.s]
        }
    }

    /// The widget's box on screen: scaled about its pivot, turned about it.
    fn quad(&self, w: &W, iw: f32, ih: f32) -> [[f32; 2]; 4] {
        let (bw, bh) = if w.w > 0.0 && w.h > 0.0 { (w.w, w.h) } else { (iw, ih) };
        let (cx, cy) = (w.x + w.px, w.y + w.py);
        let corners = [[w.x, w.y], [w.x + bw, w.y], [w.x + bw, w.y + bh], [w.x, w.y + bh]];
        let (sn, cs) = w.rot.to_radians().sin_cos();
        corners.map(|[x, y]| {
            let (dx, dy) = ((x - cx) * w.sc, (y - cy) * w.sc);
            self.at(w, cx + dx * cs - dy * sn, cy + dx * sn + dy * cs)
        })
    }

    fn uvs(w: &W) -> [[f32; 2]; 4] {
        let (u0, u1) = if w.fx { (1.0, 0.0) } else { (0.0, 1.0) };
        let (v0, v1) = if w.fy { (1.0, 0.0) } else { (0.0, 1.0) };
        [[u0, v0], [u1, v0], [u1, v1], [u0, v1]]
    }

    fn image(&mut self, w: &W, img: &str, shader: &str, regs: [[f32; 4]; 9], col: [f32; 4]) {
        let Some(im) = self.hud.images.get(img) else { return };
        let q: Vec<i32> = regs.iter().flat_map(|r| r.iter().map(|v| (v * 1000.0) as i32)).collect();
        let slot = crate::hud2::hash(("h4", img, shader, &q));
        self.fr.shades.push(Shade { slot, key: slot, img: img.to_string(), shader: Some(shader.to_string()), regs });
        // The scopes' polyart pictures are premultiplied (their glows add: HudH4Scope.cs).
        if img.starts_with("h4_scope_") {
            self.fr.premul.push(slot);
        }
        let pts = self.quad(w, im.w as f32, im.h as f32);
        let col = [col[0], col[1], col[2], col[3].max(1.0 / 255.0)];
        if w.rot.abs() < 0.01 {
            let uv = Self::uvs(w);
            self.fr.draws.push(Draw::Image { slot, p0: pts[0], p1: pts[2], uv0: uv[0], uv1: uv[2], col });
        } else {
            self.fr.draws.push(Draw::Quad { slot, pts, uvs: Self::uvs(w), col });
        }
    }

    fn number(&mut self, w: &W, value: u32, suffix: &str) {
        let text = format!("{value}{suffix}");
        let px = w.size * w.sc * self.s;
        let scale = px / self.hud.font_ascent().max(1.0);
        let (bx, bw) = (w.x, if w.w > 0.0 { w.w } else { 40.0 });
        let x = match w.just {
            1 => bx + bw * 0.5,
            2 => bx + bw,
            _ => bx,
        };
        let y = w.y + ((if w.h > 0.0 { w.h } else { w.size }) - w.size * w.sc) * 0.5;
        let p = self.at(w, x, y);
        let col = [w.col[0], w.col[1], w.col[2], w.col[3] * w.op];
        self.hud.draw_label(self.fr, &text, p, scale, w.just.min(2), col);
    }
}

/// Draws Halo 4's HUD for `gun` (block `block`) and Chief's part. False if there's nothing to draw.
pub fn draw(hud: &HudData, h4: &H4Hud, st: &HudState, gun: &HudGun, block: &str, fr: &mut Frame) -> bool {
    let Some(gun_ws) = h4.blocks.get(block) else { return false };
    let s = st.h / 720.0;
    let mut c = Ctx { hud, st, fr, s, x0: (st.w - 1280.0 * s) * 0.5 };
    let frac = |v: f32, max: f32| if max > 0.0 { (v / max).clamp(0.0, 1.0) } else { 0.0 };
    let zoomed = st.zoom > 0;
    let empty = st.depleted_for.is_some();
    let player = h4.blocks.get("player").map(|v| v.as_slice()).unwrap_or(&[]);
    for w in player.iter().chain(gun_ws.iter()) {
        if (w.zoom == 1 && !zoomed) || (w.zoom == 0 && zoomed) || (w.head && !st.head) {
            continue;
        }
        let posed;
        let w = if w.anim.is_empty() && (w.zin.is_empty() || !zoomed) {
            w
        } else {
            posed = w.posed(gun, zoomed);
            if posed.op < 0.01 {
                continue;
            }
            &posed
        };
        // On an enemy the reticle turns Halo 4's red (user, 2026-11-20: "halo 4 gun crosshairs dont turn red").
        let base = match w.cole {
            Some(e) if st.red => e,
            _ => w.col,
        };
        let col = [base[0], base[1], base[2], base[3] * w.op];
        match w.kind {
            Kind::Img => {
                if let Some(img) = &w.img {
                    c.image(w, img, "@raw", [[0.0; 4]; 9], col);
                }
            }
            Kind::Flash => {
                // The shield gone: a red pulse.
                if let (true, Some(img)) = (empty, &w.img) {
                    let pulse = 0.35 + 0.35 * (st.time * std::f32::consts::TAU * 1.5).sin().abs();
                    c.image(w, img, "@raw", [[0.0; 4]; 9], [w.col[0], w.col[1], w.col[2], pulse]);
                }
            }
            Kind::Meter => {
                let Some(img) = &w.img else { continue };
                let value = match w.arg.as_str() {
                    "shield" => st.shield,
                    "shield_shown" => st.shield_shown.max(st.shield),
                    "ammo" => {
                        if gun.uses_battery {
                            gun.battery
                        } else {
                            frac(gun.mag as f32, gun.mag_max as f32)
                        }
                    }
                    // The Target Designator's charge meter fills as it charges (drawn whole, it was a
                    // blue box by the reticle: user, 2026-11-11).
                    "charge" => gun.charge,
                    "recovery" => 1.0 - gun.recovery,
                    _ => 1.0,
                };
                let lit = [base[0], base[1], base[2], value];
                let off = w.col2.unwrap_or([0.0; 4]);
                let mut regs = [[0.0f32; 4]; 9];
                regs[0] = lit;
                regs[1] = off;
                c.image(w, img, "@h4meter", regs, [1.0, 1.0, 1.0, w.op]);
            }
            Kind::Number => {
                let v = match w.arg.as_str() {
                    "mag" => gun.mag,
                    "reserve" => {
                        if gun.uses_battery {
                            (gun.battery * 100.0).round() as u32
                        } else {
                            gun.reserve
                        }
                    }
                    // Halo 4's battery text (text id energy_percentage: the Spartan Laser, Energy
                    // Sword, Gravity Hammer): the charge left in percent.
                    "energy" if gun.uses_battery => {
                        c.number(w, (gun.battery * 100.0).round() as u32, "%");
                        continue;
                    }
                    "energy" => gun.reserve,
                    "frag" => st.frag,
                    "plasma" => st.plasma,
                    _ => continue,
                };
                c.number(w, v, "");
            }
            Kind::Glyph => {
                let Some(img) = &w.img else { continue };
                let Some(im) = hud.images.get(img) else { continue };
                // The icon font's x2 art: two pixels per virtual pixel, centred in the text box.
                let (gw, gh) = (im.w as f32 * 0.5, im.h as f32 * 0.5);
                let (bw, bh) = (if w.w > 0.0 { w.w } else { gw }, if w.h > 0.0 { w.h } else { gh });
                let gx = match w.just {
                    1 => w.x + (bw - gw * w.sc) * 0.5,
                    2 => w.x + bw - gw * w.sc,
                    _ => w.x,
                };
                // Top-aligned in its box: the gun picture sits above the ammo strip.
                let _ = bh;
                let gy = w.y;
                let g = W { x: gx, y: gy, w: gw * w.sc, h: gh * w.sc, sc: 1.0, px: 0.0, py: 0.0, rot: 0.0, ..w.clone() };
                // Grenades: the one selected full, the other dimmer.
                let dim = match w.arg.as_str() {
                    "frag_grenade_icon" if st.grenade_sel != 1 => 0.45,
                    "plasma_grenade_icon" if st.grenade_sel != 0 => 0.45,
                    _ => 1.0,
                };
                c.image(&g, img, "@raw", [[0.0; 4]; 9], [col[0], col[1], col[2], col[3] * dim]);
            }
        }
    }
    // The motion sensor: its disk and the contacts within range.
    if let Some(sn) = &h4.sensor {
        let center = [c.x0 + sn.x * s, sn.y * s];
        let r = sn.r * s;
        let disk = W {
            kind: Kind::Img,
            x: sn.x - sn.r,
            y: sn.y - sn.r,
            w: sn.r * 2.0,
            h: sn.r * 2.0,
            sc: 1.0,
            px: 0.0,
            py: 0.0,
            rot: 0.0,
            fx: false,
            fy: false,
            op: sn.op,
            col: sn.col,
            col2: None,
            cole: None,
            head: false,
            ret: false,
            zoom: -1,
            just: 0,
            size: 0.0,
            img: None,
            arg: String::new(),
            opp: 1.0,
            opo: 1.0,
            anim: Vec::new(),
            zin: Vec::new(),
        };
        c.image(&disk, &sn.img, "@raw", [[0.0; 4]; 9], [sn.col[0], sn.col[1], sn.col[2], sn.op]);
        let range = hud.motion_range_m().max(1.0);
        for &(right, fwd, hostile) in &st.blips {
            let d = (right * right + fwd * fwd).sqrt();
            if d > range {
                continue;
            }
            let p = [center[0] + right / range * r, center[1] - fwd / range * r];
            let half = 4.0 * s;
            let col = if hostile { [1.0, 0.2, 0.15, 1.0] } else { [1.0, 0.85, 0.2, 1.0] };
            match &sn.blip {
                Some(b) if hud.images.contains_key(b) => {
                    let slot = crate::hud2::hash(("h4blip", b));
                    c.fr.shades.push(Shade { slot, key: slot, img: b.clone(), shader: Some("@raw".into()), regs: [[0.0; 4]; 9] });
                    c.fr.draws.push(Draw::Image { slot, p0: [p[0] - half, p[1] - half], p1: [p[0] + half, p[1] + half], uv0: [0.0, 0.0], uv1: [1.0, 1.0], col });
                }
                _ => c.fr.draws.push(Draw::Rect { p0: [p[0] - half * 0.6, p[1] - half * 0.6], p1: [p[0] + half * 0.6, p[1] + half * 0.6], col }),
            }
        }
    }
    true
}
