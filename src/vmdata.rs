//! The converted Halo 2 first-person viewmodels (viewmodels.bin, built by `H2Convert viewmodel`):
//! parsing, animation sampling and skinning palettes. Pure Rust, no game or GPU access.
//!
//! Halo space throughout: world units (1 wu = 3.048 m), X forward, Y left, Z up, row vectors
//! (v' = v * M): local = S * R * T, world = local * parent world, skin = inverse bind * world.
//! Format: see converter/H2Convert/Viewmodel.cs.

use std::collections::HashMap;

pub fn path() -> String {
    crate::paths::data("viewmodels.bin")
}

/// The other games whose guns Setup can add (from the player's Master Chief Collection).
pub const GAMES: [&str; 5] = ["ce", "h3", "odst", "reach", "h4"];

/// The other games' data files next to `main` that exist: `<prefix><game><suffix>` (viewmodels_ce.bin,
/// sounds_ce.bin, weapons_ce.txt). Only these names: backups like viewmodels_backup_*.bin stay out.
pub fn extra_files(main: &str, prefix: &str, suffix: &str) -> Vec<String> {
    let dir = std::path::Path::new(main).parent().map(|d| d.to_path_buf()).unwrap_or_default();
    GAMES
        .iter()
        .map(|g| dir.join(format!("{prefix}{g}{suffix}")))
        .filter(|p| p.exists())
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}
/// Halo 2 animations run at 30 frames per second.
pub const FPS: f32 = 30.0;

pub type M4 = [[f32; 4]; 4];

pub const IDENTITY: M4 = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trs {
    /// Quaternion x, y, z, w.
    pub r: [f32; 4],
    pub t: [f32; 3],
    pub s: f32,
}

impl Trs {
    pub const IDENTITY: Trs = Trs { r: [0.0, 0.0, 0.0, 1.0], t: [0.0; 3], s: 1.0 };
}

/// Texture formats in the pack.
pub const TEX_RGBA8: u8 = 0;
pub const TEX_BC7: u8 = 3;

pub struct Tex {
    pub name: String,
    pub w: u32,
    pub h: u32,
    /// TEX_RGBA8 or TEX_BC7 (block compressed: 16 bytes per 4x4 block).
    pub format: u8,
    /// RGBA8, largest first (in the mapped file).
    pub mips: Vec<&'static [u8]>,
}

pub struct Node {
    pub name: String,
    pub parent: i32,
    pub default: Trs,
    pub inv_bind: M4,
}

pub struct Mat {
    pub name: String,
    pub diffuse: i32,
    pub cc: i32,
    pub illum: i32,
    pub normal: i32,
    pub detail: i32,
    /// 0 opaque, 1 alpha test, 2 alpha blend, 3 additive.
    pub alpha: u8,
    pub diffuse_tiling: [f32; 2],
    pub detail_tiling: [f32; 2],
    pub primary: [f32; 3],
    pub secondary: [f32; 3],
    pub emissive: [f32; 3],
    pub kind: MatKind,
    /// Halo 4 surface shading (converter H4Surface.cs), on top of any kind.
    pub surface: Option<Surface>,
}

/// Halo 4's surface: the material's normal map (Mat::normal) plus a control map (specular, gloss and
/// reflection in r, g, b), its reflection cube (faces stacked; -1: the renderer's sky-over-ground),
/// specular colour, the specular power at gloss 0 and 1, reflection tint and strength, albedo tint.
#[derive(Clone, Copy, Debug)]
pub struct Surface {
    pub control: i32,
    pub cube: i32,
    pub spec: [f32; 4],
    pub reflect: [f32; 4],
    pub albedo: [f32; 4],
    pub power: [f32; 2],
    /// Halo 4's Covenant shells (srf_char_cov_*): three colours (rgb) the pearl colour map takes on by
    /// the angle of view (facing, mid, edge), each with its exponent (w), where the control map's alpha
    /// says. All zero: none. Pack: the surface byte is 2 and they follow the powers.
    pub layers: [[f32; 4]; 3],
}

/// Gun state an animated material follows (pack input codes; index into `Mat::meter_state` inputs).
pub const INPUT_AMMO: usize = 1;
pub const INPUT_HEAT: usize = 2;
pub const INPUT_ONES: usize = 3;
pub const INPUT_TENS: usize = 4;
pub const INPUT_HUNDREDS: usize = 5;
/// Halo CE "age": battery used, 1 - charge left (Fuel Rod Gun's display).
pub const INPUT_AGE: usize = 6;
/// Halo CE "compass": the player's heading, 0..1 (objects.c: angle from north / 2 pi + 0.5).
pub const INPUT_COMPASS: usize = 7;
/// Halo CE "primary charged": the Plasma Pistol's charge, 0..1.
pub const INPUT_CHARGE: usize = 8;
/// Seconds (wrapping every 1000 s): Halo CE maps that slide with time (the Sniper Rifle's screen).
pub const INPUT_TIME: usize = 9;
pub const INPUT_COUNT: usize = 10;

pub enum MatKind {
    Normal,
    /// Ammo counter digit: texture frame i shows digit i (Battle Rifle).
    Digits { input: u8, frames: Vec<i32> },
    /// Halo 2's meter shader (plasma heat gauges, Carbine display): a pixel takes the `above` colour
    /// and alpha where the map's alpha >= `value`, else `below`; `mask` alpha scales the result.
    Meter { mask: i32, value: f32, below: [f32; 4], above: [f32; 4], animated: Vec<MeterAnim> },
    /// Far-away sky objects (the Halo ring): unlit, blended toward the haze colour by `haze`.
    Sky { haze: f32 },
    /// Environment-mapped glass (scope lenses): a cube map (six faces stacked vertically) tinted
    /// `perp` face-on and `parallel` at grazing angles.
    Env { cube: i32, perp: [f32; 3], parallel: [f32; 3] },
    /// Halo CE numeric shader (Assault Rifle ammo digits and compass, Flamethrower fuel): the frame is
    /// (round(limit * input) / n^place) % n, n = the frame count (rasterizer_xbox_transparent_geometry.c).
    CeNumeric { input: u8, limit: u8, place: u8, frames: Vec<i32> },
    /// Halo CE meter shader (Plasma Pistol and Rifle gauges): the map's blue channel is the position
    /// along the gauge and its alpha the shape; below the value the colour runs from `min` to `max`
    /// (plus the signed flash colour, kept in `emissive`, near the end), elsewhere `background`. Added.
    CeMeter { input: u8, min: [f32; 3], max: [f32; 3], background: [f32; 3] },
    /// Halo CE map animation driven by gun state: uv += offset + scale * input per axis (input 0 is
    /// CE's "none", which counts as 1). Fuel Rod and Flamethrower displays.
    CeScroll { u_input: u8, u: [f32; 2], v_input: u8, v: [f32; 2] },
    /// Halo 3 / ODST / Reach shader glow (converter ViewmodelGen3Shaders.cs). Modes: 1 glow map x
    /// colour, 2 meter (map.x >= 0.5: meter_color_on where value >= map.w, else meter_color_off),
    /// 3 plasma (alpha mask x colour), 4 diffuse x colour. The glow map is the material's illum
    /// texture, read at uv * xform.xy + xform.zw. Animated targets: 0 value, 1 colour, 2 strength, 3 meter on colour.
    /// `albedo` tints the base texture (Halo 3: base x detail x albedo_color). Targets also 4 off
    /// colour, 5 albedo.
    Gen3 { mode: u8, color: [f32; 3], strength: f32, xform: [f32; 4], on: [f32; 3], off: [f32; 3], value: f32, albedo: [f32; 3], animated: Vec<MeterAnim> },
}

/// A gen-3 glow for one gun state: (colour x strength, mode), transform, (on, value), (off, 0).
pub struct Gen3State {
    pub glow: [f32; 4],
    pub xform: [f32; 4],
    pub on: [f32; 4],
    pub off: [f32; 4],
    pub albedo: [f32; 4],
}

/// A meter constant driven by gun state. Targets: 0 value, 1 below.rgb, 2 below.a, 3 above.rgb, 4 above.a.
pub struct MeterAnim {
    pub target: u8,
    pub input: u8,
    /// Samples over input 0..1.
    pub table: Vec<[f32; 4]>,
}

impl MeterAnim {
    pub fn sample(&self, x: f32) -> [f32; 4] {
        let n = self.table.len();
        if n == 0 {
            return [0.0; 4];
        }
        let f = x.clamp(0.0, 1.0) * (n - 1) as f32;
        let i = (f as usize).min(n - 1);
        let j = (i + 1).min(n - 1);
        let k = f - i as f32;
        let (a, b) = (self.table[i], self.table[j]);
        [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k, a[2] + (b[2] - a[2]) * k, a[3] + (b[3] - a[3]) * k]
    }
}

impl Mat {
    /// Meter constants for this gun state: (value, below, above).
    pub fn meter_state(&self, inputs: &[f32; INPUT_COUNT]) -> Option<(f32, [f32; 4], [f32; 4])> {
        let MatKind::Meter { value, below, above, animated, .. } = &self.kind else { return None };
        let (mut value, mut below, mut above) = (*value, *below, *above);
        for a in animated {
            let x = inputs.get(a.input as usize).copied().unwrap_or(0.0);
            let v = a.sample(x);
            match a.target {
                0 => value = v[0],
                1 => below[..3].copy_from_slice(&v[..3]),
                2 => below[3] = v[0],
                3 => above[..3].copy_from_slice(&v[..3]),
                4 => above[3] = v[0],
                _ => {}
            }
        }
        Some((value, below, above))
    }

    /// The gen-3 glow constants for this gun state.
    pub fn gen3_state(&self, inputs: &[f32; INPUT_COUNT]) -> Option<Gen3State> {
        let MatKind::Gen3 { mode, color, strength, xform, on, off, value, albedo, animated } = &self.kind else { return None };
        let (mut color, mut strength, mut value, mut on, mut off, mut albedo) = (*color, *strength, *value, *on, *off, *albedo);
        for a in animated {
            let v = a.sample(inputs.get(a.input as usize).copied().unwrap_or(0.0));
            match a.target {
                0 => value = v[0],
                1 => color.copy_from_slice(&v[..3]),
                2 => strength = v[0],
                3 => on.copy_from_slice(&v[..3]),
                4 => off.copy_from_slice(&v[..3]),
                5 => albedo.copy_from_slice(&v[..3]),
                _ => {}
            }
        }
        Some(Gen3State {
            glow: [color[0] * strength, color[1] * strength, color[2] * strength, *mode as f32],
            xform: *xform,
            on: [on[0], on[1], on[2], value],
            off: [off[0], off[1], off[2], 0.0],
            // Three-channel glow (mode 5) lights the on / off colours by the same strength.
            albedo: [albedo[0], albedo[1], albedo[2], strength],
        })
    }

    /// Texture of a digit counter (Halo 2's or CE's numeric shader) for this gun state.
    pub fn digit_texture(&self, inputs: &[f32; INPUT_COUNT]) -> Option<i32> {
        match &self.kind {
            MatKind::Digits { input, frames } => {
                let digit = inputs.get(*input as usize).copied().unwrap_or(0.0).round().max(0.0) as usize;
                frames.get(digit.min(frames.len().saturating_sub(1))).copied()
            }
            MatKind::CeNumeric { input, limit, place, frames } => {
                let n = frames.len();
                if n == 0 {
                    return None;
                }
                let x = inputs.get(*input as usize).copied().unwrap_or(0.0);
                let limit = *limit as f32;
                let mut value = (limit * x + 0.5).floor().clamp(0.0, limit) as usize;
                for _ in 0..*place {
                    value /= n;
                }
                frames.get(value % n).copied()
            }
            _ => None,
        }
    }

    /// Texture offset of a CE map animated by gun state.
    pub fn uv_offset(&self, inputs: &[f32; INPUT_COUNT]) -> Option<[f32; 2]> {
        let MatKind::CeScroll { u_input, u, v_input, v } = &self.kind else { return None };
        let get = |i: u8| if i == 0 { 1.0 } else { inputs.get(i as usize).copied().unwrap_or(0.0) };
        Some([u[0] + u[1] * get(*u_input), v[0] + v[1] * get(*v_input)])
    }
}

/// Inputs for a gun with `rounds` loaded of a `mag`-round magazine (battery and heat 0..1).
pub fn gun_inputs(rounds: u32, mag: u32, battery: Option<f32>, heat: f32) -> [f32; INPUT_COUNT] {
    let mut v = [0.0; INPUT_COUNT];
    v[INPUT_AMMO] = match battery {
        Some(b) => b.clamp(0.0, 1.0),
        None if mag > 0 => (rounds as f32 / mag as f32).clamp(0.0, 1.0),
        None => 0.0,
    };
    v[INPUT_AGE] = battery.map_or(0.0, |b| 1.0 - b.clamp(0.0, 1.0));
    v[INPUT_COMPASS] = 0.5;
    v[INPUT_HEAT] = heat.clamp(0.0, 1.0);
    v[INPUT_ONES] = (rounds % 10) as f32;
    v[INPUT_TENS] = (rounds / 10 % 10) as f32;
    v[INPUT_HUNDREDS] = (rounds / 100 % 10) as f32;
    v
}

pub const VERTEX_SIZE: usize = 40;

pub struct Mesh {
    /// "arms:<region>:<mesh>:<material>" or "weapon:<region>:<mesh>:<material>".
    pub name: String,
    pub mat: usize,
    pub vertex_count: u32,
    /// Raw vertices, VERTEX_SIZE bytes each: pos f32x3, normal f32x3, uv f32x2, joints u8x4, weights u8x4.
    pub vertices: &'static [u8],
    pub indices: Vec<u32>,
}

impl Mesh {
    pub fn is_arms(&self) -> bool {
        self.name.starts_with("arms:")
    }

    /// "left" or "right" for Chief's arms (the fp model's two regions).
    pub fn arm_side(&self) -> Option<&str> {
        self.name.strip_prefix("arms:").and_then(|r| r.split(':').next())
    }
}

/// Chief's arm meshes named by the side they really are, from the bones they're skinned to
/// (l_* / r_*): a dual-wielded gun shows only its own hand. Halo 2's fp arms name their regions the
/// other way round (its "left" is the right arm: a dual-wielded H2 gun showed no hand, user: "H2
/// Magnum dual wield: Chief's hand disappears"), and Halo 3's / Reach's have one region with both
/// arms (two H3 guns showed "two sets of arms"): split by triangle.
fn arms_by_side(meshes: Vec<Mesh>, nodes: &[Node]) -> Vec<Mesh> {
    let side_of = |joint: usize| -> u8 {
        match nodes.get(joint).map(|n| n.name.as_str()) {
            Some(n) if n.starts_with("l_") => 1,
            Some(n) if n.starts_with("r_") => 2,
            _ => 0,
        }
    };
    let mut out = Vec::with_capacity(meshes.len() + 4);
    for m in meshes {
        let mut parts = m.name.splitn(3, ':');
        let (kind, _region, rest) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        if kind != "arms" || m.indices.len() < 3 {
            out.push(m);
            continue;
        }
        // A vertex's side: its heaviest bone's.
        let vside = |v: u32| -> u8 {
            let o = v as usize * VERTEX_SIZE;
            if o + VERTEX_SIZE > m.vertices.len() {
                return 0;
            }
            let (j, w) = (&m.vertices[o + 32..o + 36], &m.vertices[o + 36..o + 40]);
            let k = (0..4).max_by_key(|&i| w[i]).unwrap_or(0);
            side_of(j[k] as usize)
        };
        let (mut left, mut right) = (Vec::new(), Vec::new());
        for t in m.indices.chunks_exact(3) {
            let (mut l, mut r) = (0, 0);
            for &v in t {
                match vside(v) {
                    1 => l += 1,
                    2 => r += 1,
                    _ => {}
                }
            }
            if l > r { left.extend_from_slice(t) } else { right.extend_from_slice(t) }
        }
        for (side, idx) in [("left", left), ("right", right)] {
            if !idx.is_empty() {
                out.push(Mesh { name: format!("arms:{side}:{rest}"), mat: m.mat, vertex_count: m.vertex_count, vertices: m.vertices, indices: idx });
            }
        }
    }
    out
}

pub struct Marker {
    pub name: String,
    pub node: usize,
    pub t: [f32; 3],
    pub r: [f32; 4],
}

pub struct Anim {
    pub name: String,
    /// 0 base, 1 overlay, 2 replacement.
    pub kind: u8,
    pub frame_info: u8,
    pub blend_screen: i8,
    pub frames: usize,
    pub loop_frame: usize,
    /// (type, frame); type 0 = primary keyframe (Halo's "fire now" / "reload done" marker).
    pub events: Vec<(u16, u16)>,
    pub sounds: Vec<(i16, u16)>,
    /// Per node: 1 rotation, 2 translation, 4 scale are driven by this animation.
    pub mask: Vec<u8>,
    /// frames * nodes * 8 floats (quaternion, translation, scale).
    pub data: Vec<f32>,
}

/// A first-person muzzle flash particle of the weapon's firing effect.
pub struct Flash {
    pub marker: String,
    pub texture: i32,
    /// 0 screen facing, 1 along the marker's direction.
    pub billboard: u8,
    /// World units, and seconds.
    pub size: f32,
    pub life: f32,
    /// Scale over the particle's life, times `size`.
    pub scale: [f32; 2],
    pub tint: [f32; 3],
    /// Per sprite: (u0, u1, v0, v1), registration point from the sprite's top-left (texture units).
    pub sprites: Vec<([f32; 4], [f32; 2])>,
    /// World effects ("fx:" entries): how this particle system emits.
    pub emitter: Option<Emitter>,
    /// Projectile visuals ("pfx:" entries, pack version 6): a contrail or a light volume.
    pub contrail: Option<Contrail>,
    pub volume: Option<LightVolume>,
}

/// One point state of a Halo 2 contrail: hold for `duration`, then blend to the next state over
/// `transition` (seconds, random in the range). Width in world units, colours RGBA.
#[derive(Clone, Debug)]
pub struct ContrailState {
    pub duration: [f32; 2],
    pub transition: [f32; 2],
    pub width: f32,
    pub color_lo: [f32; 4],
    pub color_hi: [f32; 4],
}

/// A Halo 2 contrail ('cont'), as the converter baked it (ProjectileFx.cs).
#[derive(Clone, Debug)]
pub struct Contrail {
    /// 4 = viewer facing (all of the weapons' contrails).
    pub render_type: u8,
    /// Halo 2 framebuffer blend: 0 alpha blend, 3 add (colour only, alpha unused).
    pub blend: u8,
    /// 1 = fade when perpendicular (seen end-on).
    pub fade_mode: u8,
    /// 1 first point unfaded, 2 edge effect fades slowly.
    pub flags: u8,
    /// Points per second.
    pub rate: f32,
    pub velocity: [f32; 2],
    pub cone_angle: f32,
    pub inherited: f32,
    /// Texture repeats along / across the contrail, and its scroll speed (repeats per second).
    pub repeats: [f32; 2],
    pub animation: [f32; 2],
    pub states: Vec<ContrailState>,
}

/// One sprite of a light volume: where it sits along the volume (0 front, 1 tail), its offset along
/// the projectile's axis and radius (world units), colour (times brightness), and stretch along /
/// across the axis.
#[derive(Clone, Copy, Debug)]
pub struct VolumeSprite {
    pub t: f32,
    pub offset: f32,
    pub radius: f32,
    pub colour: [f32; 3],
    pub along: f32,
    pub away: f32,
}

/// A Halo 2 light volume ('MGS2') volume: a row of glowing sprites along the projectile.
#[derive(Clone, Debug)]
pub struct LightVolume {
    /// Fades out between these distances from the camera (world units).
    pub falloff: f32,
    pub cutoff: f32,
    pub parallel_scale: f32,
    pub parallel_threshold: f32,
    pub parallel_exponent: f32,
    pub sprites: Vec<VolumeSprite>,
}

/// A Halo 2 particle property: a function of `input` baked as two curves (8 samples over 0..1);
/// the `range` variable blends between them. Halo units (world units, seconds, degrees).
#[derive(Clone, Debug, Default)]
pub struct Prop {
    pub input: u8,
    pub range: u8,
    pub a: [f32; 8],
    pub b: [f32; 8],
}

impl Prop {
    pub fn eval(&self, x: f32, r: f32) -> f32 {
        let s = x.clamp(0.0, 1.0) * 7.0;
        let i = (s.floor() as usize).min(6);
        let f = s - i as f32;
        let a = self.a[i] + (self.a[i + 1] - self.a[i]) * f;
        let b = self.b[i] + (self.b[i + 1] - self.b[i]) * f;
        a + (b - a) * r.clamp(0.0, 1.0)
    }
}

/// Halo 2 function inputs (the number in the tag's enum).
pub mod input {
    pub const PARTICLE_AGE: u8 = 0;
    pub const PARTICLE_RANDOM_1: u8 = 2;
    pub const PARTICLE_RANDOM_2: u8 = 3;
    pub const EMITTER_AGE: u8 = 4;
    pub const EMITTER_RANDOM_1: u8 = 5;
    pub const EMITTER_RANDOM_2: u8 = 6;
}

/// How a world effect's particle system emits (Halo 2 particle system emitter, baked).
#[derive(Clone, Debug)]
pub struct Emitter {
    /// 0 additive, 1 alpha blend.
    pub blend: u8,
    /// Halo 2 emission shape: 0 sprayer (cone), 1 disc, 2 globe, others treated as a globe.
    pub shape: u8,
    /// Emits along the effect's up direction (else forward).
    pub up: bool,
    /// 1 spins, 2 random U mirror, 4 random V mirror, 8 local (rides with its object).
    pub flags: u8,
    pub delay: f32,
    pub duration: f32,
    /// Gravity scale (None: no physics) and air friction per second.
    pub gravity: Option<f32>,
    pub friction: f32,
    /// rate (per 1/30 s tick), life, speed, spin, size, alpha, emission radius, emission angle.
    pub props: [Prop; 8],
    /// Colour curves (red, green, blue props sharing the tint's input and range).
    pub tint: [Prop; 3],
}

pub mod prop {
    pub const RATE: usize = 0;
    pub const LIFE: usize = 1;
    pub const SPEED: usize = 2;
    pub const SPIN: usize = 3;
    pub const SIZE: usize = 4;
    pub const ALPHA: usize = 5;
    pub const RADIUS: usize = 6;
    pub const ANGLE: usize = 7;
}

pub struct Screen {
    pub label: String,
    pub right_yaw: f32,
    pub left_yaw: f32,
    pub right_frames: u16,
    pub left_frames: u16,
    pub down_pitch: f32,
    pub up_pitch: f32,
    pub down_frames: u16,
    pub up_frames: u16,
}

pub struct Viewmodel {
    pub key: String,
    pub model_tag: String,
    pub jmad_tag: String,
    /// The weapon tag's "First Person Weapon Offset" (wu), added to the root.
    pub fp_offset: [f32; 3],
    pub nodes: Vec<Node>,
    pub mats: Vec<Mat>,
    pub meshes: Vec<Mesh>,
    pub markers: Vec<Marker>,
    pub anims: Vec<Anim>,
    /// "mode/class/type/kind:label" -> animation index.
    pub actions: HashMap<String, usize>,
    pub screens: Vec<Screen>,
    pub flashes: Vec<Flash>,
}

pub struct Pack {
    pub textures: Vec<Tex>,
    pub vms: Vec<Viewmodel>,
    /// Halo 2's first-person idle poses: seconds of standing still before one (min, max), and the
    /// chance one is skipped (matg Player Information).
    pub idle_time: [f32; 2],
    pub idle_skip: f32,
}

// ---------------------------------------------------------------------------- parsing

struct Rd<'a> {
    b: &'a [u8],
    o: usize,
}

impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.o + n > self.b.len() {
            return Err(format!("viewmodels.bin ends early (need {n} bytes at {})", self.o));
        }
        let s = &self.b[self.o..self.o + n];
        self.o += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn i16(&mut self) -> Result<i16, String> {
        Ok(self.u16()? as i16)
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> Result<i32, String> {
        Ok(self.u32()? as i32)
    }
    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn f3(&mut self) -> Result<[f32; 3], String> {
        Ok([self.f32()?, self.f32()?, self.f32()?])
    }
    fn f4(&mut self) -> Result<[f32; 4], String> {
        Ok([self.f32()?, self.f32()?, self.f32()?, self.f32()?])
    }
    fn str(&mut self) -> Result<String, String> {
        let n = self.u16()? as usize;
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
    fn floats(&mut self, n: usize) -> Result<Vec<f32>, String> {
        let raw = self.take(n * 4)?;
        Ok(raw.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect())
    }
}

impl Pack {
    /// Maps the file (no big allocation while the game loads) and parses it.
    pub fn load(path: impl AsRef<str>) -> Result<Pack, String> {
        let path = path.as_ref();
        let mut pack = Self::parse(crate::mapped::map_file(path)?)?;
        // Other games' guns (viewmodels_ce.bin, ...), built by Setup from the player's Master Chief
        // Collection: their own textures, after these.
        // Plus the armor abilities' third-person bodies (viewmodels_reach_ability.bin,
        // viewmodels_h4_ability.bin: H2Convert viewmodel_reach / viewmodel_h4 --only
        // body:<game>_ability, renamed; abilities.rs).
        let mut extras = extra_files(path, "viewmodels_", ".bin");
        extras.extend(extra_files(path, "viewmodels_", "_ability.bin"));
        for extra in extras {
            match crate::mapped::map_file(&extra).and_then(Self::parse) {
                Ok(p) => pack.merge(p),
                Err(e) => crate::log(&format!("VIEWMODEL: {extra}: {e}")),
            }
        }
        // Offline: VMTEST_EXTRA_PACK=<file> adds a freshly converted pack (its keys are found when the
        // installed packs lack them), so new parts can be checked without replacing the game's data.
        if cfg!(test) {
            // Several, separated by ';'.
            let list = std::env::var("VMTEST_EXTRA_PACK").unwrap_or_default();
            for extra in list.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                let fresh = crate::mapped::map_file(extra).and_then(Self::parse)?;
                // Its models replace the installed ones of the same key.
                for v in pack.vms.iter_mut() {
                    if fresh.vms.iter().any(|f| f.key == v.key) {
                        v.key.push_str("#installed");
                    }
                }
                pack.merge(fresh);
            }
        }
        Ok(pack)
    }

    /// Appends another pack's viewmodels, their texture indices moved past this pack's textures.
    pub fn merge(&mut self, other: Pack) {
        let off = self.textures.len() as i32;
        let shift = |t: &mut i32| {
            if *t >= 0 {
                *t += off;
            }
        };
        for mut vm in other.vms {
            for m in &mut vm.mats {
                for t in [&mut m.diffuse, &mut m.cc, &mut m.illum, &mut m.normal, &mut m.detail] {
                    shift(t);
                }
                match &mut m.kind {
                    MatKind::Digits { frames, .. } | MatKind::CeNumeric { frames, .. } => frames.iter_mut().for_each(shift),
                    MatKind::Meter { mask, .. } => shift(mask),
                    MatKind::Env { cube, .. } => shift(cube),
                    MatKind::Normal | MatKind::Sky { .. } | MatKind::CeMeter { .. } | MatKind::CeScroll { .. } | MatKind::Gen3 { .. } => {}
                }
                if let Some(s) = &mut m.surface {
                    shift(&mut s.control);
                    shift(&mut s.cube);
                }
            }
            for f in &mut vm.flashes {
                shift(&mut f.texture);
            }
            self.vms.push(vm);
        }
        self.textures.extend(other.textures);
    }

    pub fn parse(bytes: &'static [u8]) -> Result<Pack, String> {
        let mut r = Rd { b: bytes, o: 0 };
        if r.take(4)? != b"H2VM" {
            return Err("not a viewmodels.bin (bad magic)".into());
        }
        let version = r.u32()?;
        if version != 5 && version != 6 {
            return Err(format!("viewmodels.bin version {version}, expected 5 or 6 (rebuild with H2Convert viewmodel)"));
        }
        let idle_time = [r.f32()?, r.f32()?];
        let idle_skip = r.f32()?;
        let mut textures = Vec::new();
        for _ in 0..r.u32()? {
            let name = r.str()?;
            let (w, h) = (r.u16()? as u32, r.u16()? as u32);
            let mips = r.u8()? as usize;
            let format = r.u8()?;
            if format != TEX_RGBA8 && format != TEX_BC7 {
                return Err(format!("texture {name}: unknown format {format}"));
            }
            r.u16()?;
            let mut levels = Vec::with_capacity(mips);
            for _ in 0..mips {
                let n = r.u32()? as usize;
                levels.push(r.take(n)?);
            }
            textures.push(Tex { name, w, h, format, mips: levels });
        }
        let mut vms = Vec::new();
        for _ in 0..r.u32()? {
            let key = r.str()?;
            let model_tag = r.str()?;
            let jmad_tag = r.str()?;
            let fp_offset = r.f3()?;
            let mut nodes = Vec::new();
            for _ in 0..r.u32()? {
                let name = r.str()?;
                let parent = r.i16()? as i32;
                let _flags = r.u16()?;
                let rot = r.f4()?;
                let t = r.f3()?;
                let s = r.f32()?;
                let m = r.floats(16)?;
                let inv_bind = [[m[0], m[1], m[2], m[3]], [m[4], m[5], m[6], m[7]], [m[8], m[9], m[10], m[11]], [m[12], m[13], m[14], m[15]]];
                nodes.push(Node { name, parent, default: Trs { r: rot, t, s }, inv_bind });
            }
            let mut mats = Vec::new();
            for _ in 0..r.u32()? {
                let name = r.str()?;
                let (diffuse, cc, illum, normal, detail) = (r.i32()?, r.i32()?, r.i32()?, r.i32()?, r.i32()?);
                let alpha = r.u8()?;
                let surface_kind = r.u8()?;
                let has_surface = surface_kind >= 1;
                r.take(2)?;
                let diffuse_tiling = [r.f32()?, r.f32()?];
                let detail_tiling = [r.f32()?, r.f32()?];
                let primary = r.f3()?;
                let secondary = r.f3()?;
                let emissive = r.f3()?;
                let kind = match r.u8()? {
                    1 => {
                        let input = r.u8()?;
                        let n = r.u8()? as usize;
                        let frames = (0..n).map(|_| r.i32()).collect::<Result<Vec<_>, _>>()?;
                        MatKind::Digits { input, frames }
                    }
                    2 => {
                        let mask = r.i32()?;
                        let value = r.f32()?;
                        let below = r.f4()?;
                        let above = r.f4()?;
                        let mut animated = Vec::new();
                        for _ in 0..r.u8()? {
                            let target = r.u8()?;
                            let input = r.u8()?;
                            let n = r.u8()? as usize;
                            let table = (0..n).map(|_| r.f4()).collect::<Result<Vec<_>, _>>()?;
                            animated.push(MeterAnim { target, input, table });
                        }
                        MatKind::Meter { mask, value, below, above, animated }
                    }
                    3 => MatKind::Sky { haze: r.f32()? },
                    4 => MatKind::Env { cube: r.i32()?, perp: r.f3()?, parallel: r.f3()? },
                    5 => {
                        let (input, limit, place) = (r.u8()?, r.u8()?, r.u8()?);
                        let n = r.u8()? as usize;
                        let frames = (0..n).map(|_| r.i32()).collect::<Result<Vec<_>, _>>()?;
                        MatKind::CeNumeric { input, limit, place, frames }
                    }
                    6 => MatKind::CeMeter { input: r.u8()?, min: r.f3()?, max: r.f3()?, background: r.f3()? },
                    7 => {
                        let u_input = r.u8()?;
                        let u = [r.f32()?, r.f32()?];
                        let v_input = r.u8()?;
                        let v = [r.f32()?, r.f32()?];
                        MatKind::CeScroll { u_input, u, v_input, v }
                    }
                    8 => {
                        let mode = r.u8()?;
                        let color = r.f3()?;
                        let strength = r.f32()?;
                        let xform = r.f4()?;
                        let on = r.f3()?;
                        let off = r.f3()?;
                        let value = r.f32()?;
                        let albedo = r.f3()?;
                        let mut animated = Vec::new();
                        for _ in 0..r.u8()? {
                            let target = r.u8()?;
                            let input = r.u8()?;
                            let n = r.u8()? as usize;
                            let table = (0..n).map(|_| r.f4()).collect::<Result<Vec<_>, _>>()?;
                            animated.push(MeterAnim { target, input, table });
                        }
                        MatKind::Gen3 { mode, color, strength, xform, on, off, value, albedo, animated }
                    }
                    _ => MatKind::Normal,
                };
                let surface = if has_surface {
                    let mut s = Surface { control: r.i32()?, cube: r.i32()?, spec: r.f4()?, reflect: r.f4()?, albedo: r.f4()?, power: [r.f32()?, r.f32()?], layers: [[0.0; 4]; 3] };
                    if surface_kind == 2 {
                        s.layers = [r.f4()?, r.f4()?, r.f4()?];
                    }
                    Some(s)
                } else {
                    None
                };
                mats.push(Mat { name, diffuse, cc, illum, normal, detail, alpha, diffuse_tiling, detail_tiling, primary, secondary, emissive, kind, surface });
            }
            let mut meshes = Vec::new();
            for _ in 0..r.u32()? {
                let name = r.str()?;
                let mat = r.u32()? as usize;
                let vertex_count = r.u32()?;
                let index_count = r.u32()? as usize;
                let vertices = r.take(vertex_count as usize * VERTEX_SIZE)?;
                let raw = r.take(index_count * 4)?;
                let indices = raw.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
                meshes.push(Mesh { name, mat, vertex_count, vertices, indices });
            }
            let meshes = arms_by_side(meshes, &nodes);
            let mut markers = Vec::new();
            for _ in 0..r.u32()? {
                let name = r.str()?;
                let node = r.i16()?.max(0) as usize;
                r.u16()?;
                let t = r.f3()?;
                let rot = r.f4()?;
                markers.push(Marker { name, node, t, r: rot });
            }
            let mut anims = Vec::new();
            let nn = nodes.len();
            for _ in 0..r.u32()? {
                let name = r.str()?;
                let kind = r.u8()?;
                let frame_info = r.u8()?;
                let blend_screen = r.u8()? as i8;
                r.u8()?;
                let frames = (r.u16()? as usize).max(1);
                let loop_frame = r.i16()?.max(0) as usize;
                let (ne, ns) = (r.u16()? as usize, r.u16()? as usize);
                let mut events = Vec::with_capacity(ne);
                for _ in 0..ne {
                    events.push((r.u16()?, r.u16()?));
                }
                let mut sounds = Vec::with_capacity(ns);
                for _ in 0..ns {
                    sounds.push((r.i16()?, r.u16()?));
                }
                let mask = r.take(nn)?.to_vec();
                let data = r.floats(frames * nn * 8)?;
                anims.push(Anim { name, kind, frame_info, blend_screen, frames, loop_frame: loop_frame.min(frames - 1), events, sounds, mask, data });
            }
            let mut actions = HashMap::new();
            for _ in 0..r.u32()? {
                let path = r.str()?;
                let idx = r.i16()?;
                r.u16()?;
                if idx >= 0 && (idx as usize) < anims.len() {
                    actions.insert(path, idx as usize);
                }
            }
            let mut screens = Vec::new();
            for _ in 0..r.u32()? {
                let label = r.str()?;
                let right_yaw = r.f32()?;
                let left_yaw = r.f32()?;
                let (right_frames, left_frames) = (r.u16()?, r.u16()?);
                let down_pitch = r.f32()?;
                let up_pitch = r.f32()?;
                let (down_frames, up_frames) = (r.u16()?, r.u16()?);
                screens.push(Screen { label, right_yaw, left_yaw, right_frames, left_frames, down_pitch, up_pitch, down_frames, up_frames });
            }
            let mut flashes = Vec::new();
            for _ in 0..r.u32()? {
                let marker = r.str()?;
                let texture = r.i32()?;
                let billboard = r.u8()?;
                let n = r.u8()? as usize;
                r.u16()?;
                let size = r.f32()?;
                let life = r.f32()?;
                let scale = [r.f32()?, r.f32()?];
                let tint = r.f3()?;
                let mut sprites = Vec::with_capacity(n);
                for _ in 0..n {
                    let rect = r.f4()?;
                    sprites.push((rect, [r.f32()?, r.f32()?]));
                }
                // Version 5: 0 or 1 (emitter). Version 6: 0 none, 1 emitter, 2 contrail, 3 light volume.
                let kind = r.u8()?;
                let (mut contrail, mut volume) = (None, None);
                if kind == 2 {
                    let (render_type, blend, fade_mode, flags) = (r.u8()?, r.u8()?, r.u8()?, r.u8()?);
                    let rate = r.f32()?;
                    let velocity = [r.f32()?, r.f32()?];
                    let (cone_angle, inherited) = (r.f32()?, r.f32()?);
                    let repeats = [r.f32()?, r.f32()?];
                    let animation = [r.f32()?, r.f32()?];
                    let n = r.u8()? as usize;
                    r.take(3)?;
                    let mut states = Vec::with_capacity(n);
                    for _ in 0..n {
                        let duration = [r.f32()?, r.f32()?];
                        let transition = [r.f32()?, r.f32()?];
                        let width = r.f32()?;
                        states.push(ContrailState { duration, transition, width, color_lo: r.f4()?, color_hi: r.f4()? });
                    }
                    contrail = Some(Contrail { render_type, blend, fade_mode, flags, rate, velocity, cone_angle, inherited, repeats, animation, states });
                } else if kind == 3 {
                    let (falloff, cutoff) = (r.f32()?, r.f32()?);
                    let (parallel_scale, parallel_threshold, parallel_exponent) = (r.f32()?, r.f32()?, r.f32()?);
                    let n = r.u8()? as usize;
                    r.take(3)?;
                    let mut sprites = Vec::with_capacity(n);
                    for _ in 0..n {
                        let (t, offset, radius) = (r.f32()?, r.f32()?, r.f32()?);
                        let colour = r.f3()?;
                        sprites.push(VolumeSprite { t, offset, radius, colour, along: r.f32()?, away: r.f32()? });
                    }
                    volume = Some(LightVolume { falloff, cutoff, parallel_scale, parallel_threshold, parallel_exponent, sprites });
                } else if kind > 3 {
                    return Err(format!("{key}: unknown flash kind {kind}"));
                }
                let emitter = if kind == 1 {
                    let (blend, shape, up, flags) = (r.u8()?, r.u8()?, r.u8()? != 0, r.u8()?);
                    let (delay, duration, density, friction) = (r.f32()?, r.f32()?, r.f32()?, r.f32()?);
                    let mut props: [Prop; 8] = Default::default();
                    for p in props.iter_mut() {
                        p.input = r.u8()?;
                        p.range = r.u8()?;
                        for v in p.a.iter_mut() {
                            *v = r.f32()?;
                        }
                        for v in p.b.iter_mut() {
                            *v = r.f32()?;
                        }
                    }
                    let (ti, tr) = (r.u8()?, r.u8()?);
                    let mut tint: [Prop; 3] = Default::default();
                    for t in tint.iter_mut() {
                        t.input = ti;
                        t.range = tr;
                    }
                    for half in 0..2 {
                        for k in 0..8 {
                            for t in tint.iter_mut() {
                                let v = r.f32()?;
                                if half == 0 {
                                    t.a[k] = v;
                                } else {
                                    t.b[k] = v;
                                }
                            }
                        }
                    }
                    let gravity = (!density.is_nan()).then_some(density);
                    Some(Emitter { blend, shape, up, flags, delay, duration, gravity, friction, props, tint })
                } else {
                    None
                };
                flashes.push(Flash { marker, texture, billboard, size, life, scale, tint, sprites, emitter, contrail, volume });
            }
            vms.push(Viewmodel { key, model_tag, jmad_tag, fp_offset, nodes, mats, meshes, markers, anims, actions, screens, flashes });
        }
        if r.o != bytes.len() {
            return Err(format!("viewmodels.bin has {} unread bytes", bytes.len() - r.o));
        }
        Ok(Pack { textures, vms, idle_time, idle_skip })
    }

    pub fn find(&self, key: &str) -> Option<usize> {
        self.vms.iter().position(|v| v.key == key)
    }
}

impl Viewmodel {
    /// The animation for an action label ("idle", "fire_1", ...). `dual` prefers the dual-wield
    /// set ("any/dual/any"), falling back to the single set.
    pub fn action(&self, dual: bool, label: &str) -> Option<usize> {
        let key = |class: &str| format!("any/{class}/any/actions:{label}");
        if dual {
            if let Some(&i) = self.actions.get(&key("dual")) {
                return Some(i);
            }
        }
        self.actions.get(&key("any")).copied()
    }

    pub fn overlay(&self, dual: bool, label: &str) -> Option<usize> {
        let key = |class: &str| format!("any/{class}/any/overlays:{label}");
        if dual {
            if let Some(&i) = self.actions.get(&key("dual")) {
                return Some(i);
            }
        }
        self.actions.get(&key("any")).copied()
    }

    pub fn default_pose(&self) -> Vec<Trs> {
        self.nodes.iter().map(|n| n.default).collect()
    }

    pub fn node(&self, name: &str) -> Option<usize> {
        self.nodes.iter().position(|n| n.name == name)
    }
}

// ---------------------------------------------------------------------------- math

pub fn qnorm(q: [f32; 4]) -> [f32; 4] {
    let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if l > 1e-12 { [q[0] / l, q[1] / l, q[2] / l, q[3] / l] } else { [0.0, 0.0, 0.0, 1.0] }
}

/// Normalised linear blend along the shorter arc.
pub fn nlerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let s = if dot < 0.0 { -1.0 } else { 1.0 };
    qnorm([
        a[0] + (b[0] * s - a[0]) * t,
        a[1] + (b[1] * s - a[1]) * t,
        a[2] + (b[2] * s - a[2]) * t,
        a[3] + (b[3] * s - a[3]) * t,
    ])
}

/// Hamilton product a * b (Halo's overlay rule: base * overlay).
pub fn qmul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

pub fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

pub fn blend(a: &Trs, b: &Trs, t: f32) -> Trs {
    Trs { r: nlerp(a.r, b.r, t), t: lerp3(a.t, b.t, t), s: a.s + (b.s - a.s) * t }
}

/// S * R * T as a row-vector matrix (System.Numerics CreateScale * CreateFromQuaternion * CreateTranslation).
pub fn trs_matrix(p: &Trs) -> M4 {
    let [x, y, z, w] = p.r;
    let s = p.s;
    [
        [s * (1.0 - 2.0 * (y * y + z * z)), s * 2.0 * (x * y + z * w), s * 2.0 * (x * z - y * w), 0.0],
        [s * 2.0 * (x * y - z * w), s * (1.0 - 2.0 * (x * x + z * z)), s * 2.0 * (y * z + x * w), 0.0],
        [s * 2.0 * (x * z + y * w), s * 2.0 * (y * z - x * w), s * (1.0 - 2.0 * (x * x + y * y)), 0.0],
        [p.t[0], p.t[1], p.t[2], 1.0],
    ]
}

/// a then b (row vectors): v * a * b.
pub fn mul(a: &M4, b: &M4) -> M4 {
    let mut m = [[0.0f32; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            m[i][j] = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j] + a[i][3] * b[3][j];
        }
    }
    m
}

pub fn translation(t: [f32; 3]) -> M4 {
    let mut m = IDENTITY;
    m[3] = [t[0], t[1], t[2], 1.0];
    m
}

pub fn transform_point(p: [f32; 3], m: &M4) -> [f32; 3] {
    [
        p[0] * m[0][0] + p[1] * m[1][0] + p[2] * m[2][0] + m[3][0],
        p[0] * m[0][1] + p[1] * m[1][1] + p[2] * m[2][1] + m[3][1],
        p[0] * m[0][2] + p[1] * m[1][2] + p[2] * m[2][2] + m[3][2],
    ]
}

// ---------------------------------------------------------------------------- animation

impl Anim {
    pub fn frame(&self, f: usize, node: usize, nodes: usize) -> Trs {
        let o = (f.min(self.frames - 1) * nodes + node) * 8;
        let d = &self.data[o..o + 8];
        Trs { r: [d[0], d[1], d[2], d[3]], t: [d[4], d[5], d[6]], s: d[7] }
    }

    /// Seconds for one play-through.
    pub fn duration(&self) -> f32 {
        self.frames as f32 / FPS
    }

    /// True when this animation moves the node: its rotation or translation changes over the frames
    /// (a node it only holds still, or doesn't drive, is false).
    pub fn moves(&self, node: usize) -> bool {
        let nodes = self.mask.len();
        if node >= nodes || self.frames < 2 || (self.kind != 0 && self.mask[node] == 0) {
            return false;
        }
        let a = self.frame(0, node, nodes);
        (1..self.frames).any(|f| {
            let b = self.frame(f, node, nodes);
            a.r.iter().zip(&b.r).any(|(x, y)| (x - y).abs() > 1e-3) || a.t.iter().zip(&b.t).any(|(x, y)| (x - y).abs() > 1e-4)
        })
    }

    /// Frame position for a time since the animation started: clamped at the end, or looped
    /// back to the loop frame.
    pub fn frame_at(&self, t: f32, looping: bool) -> f32 {
        let f = t.max(0.0) * FPS;
        let last = (self.frames - 1) as f32;
        if !looping || self.frames < 2 {
            return f.min(last);
        }
        if f <= last {
            return f;
        }
        let start = self.loop_frame as f32;
        let span = (last - start).max(1.0);
        start + (f - last).rem_euclid(span)
    }

    /// Base or replacement animation at a fractional frame: writes the driven channels.
    /// Base animations hold full poses, so every node is written.
    pub fn apply_base(&self, frame: f32, pose: &mut [Trs]) {
        let nn = pose.len().min(self.mask.len());
        let f0 = frame.floor().max(0.0) as usize;
        let f1 = (f0 + 1).min(self.frames - 1);
        let t = (frame - f0 as f32).clamp(0.0, 1.0);
        for n in 0..nn {
            if self.kind != 0 && self.mask[n] == 0 {
                continue;
            }
            let a = self.frame(f0, n, self.mask.len());
            let b = self.frame(f1, n, self.mask.len());
            let v = blend(&a, &b, t);
            if self.kind == 0 {
                pose[n] = v;
            } else {
                let m = self.mask[n];
                if m & 1 != 0 {
                    pose[n].r = v.r;
                }
                if m & 2 != 0 {
                    pose[n].t = v.t;
                }
                if m & 4 != 0 {
                    pose[n].s = v.s;
                }
            }
        }
    }

    /// One node's channels at a fractional frame.
    fn sample(&self, frame: f32, n: usize) -> Trs {
        let f0 = frame.floor().max(0.0) as usize;
        let f1 = (f0 + 1).min(self.frames - 1);
        let t = (frame - f0 as f32).clamp(0.0, 1.0);
        blend(&self.frame(f0, n, self.mask.len()), &self.frame(f1, n, self.mask.len()), t)
    }

    /// Overlay at a fractional frame, scaled by `weight` (Halo blend methods 2 and 3):
    /// rotation = base * overlay, translation += overlay, scale *= overlay.
    pub fn apply_overlay(&self, frame: f32, weight: f32, pose: &mut [Trs]) {
        self.apply_overlay_rows(frame, frame, 0.0, weight, pose);
    }

    /// Overlay blended between two fractional frames (an aiming screen's pitch rows, Halo 2's
    /// function_279e40), then applied like `apply_overlay`.
    pub fn apply_overlay_rows(&self, frame_a: f32, frame_b: f32, k: f32, weight: f32, pose: &mut [Trs]) {
        if weight <= 0.0 {
            return;
        }
        let nn = pose.len().min(self.mask.len());
        for n in 0..nn {
            let m = self.mask[n];
            if m == 0 {
                continue;
            }
            let a = self.sample(frame_a, n);
            let v = if k > 1e-4 { blend(&a, &self.sample(frame_b, n), k) } else { a };
            if m & 1 != 0 {
                let q = nlerp([0.0, 0.0, 0.0, 1.0], v.r, weight.min(1.0));
                pose[n].r = qnorm(qmul(pose[n].r, q));
            }
            if m & 2 != 0 {
                for k in 0..3 {
                    pose[n].t[k] += v.t[k] * weight;
                }
            }
            if m & 4 != 0 {
                pose[n].s *= 1.0 + (v.s - 1.0) * weight;
            }
        }
    }
}

/// World matrices of every node for a pose; the root gets the first-person offset (and `root`).
pub fn world_matrices(vm: &Viewmodel, pose: &[Trs], root: &M4) -> Vec<M4> {
    let base = mul(&translation(vm.fp_offset), root);
    let mut world: Vec<M4> = Vec::with_capacity(vm.nodes.len());
    for (i, n) in vm.nodes.iter().enumerate() {
        let local = trs_matrix(&pose[i]);
        let parent = if n.parent >= 0 && (n.parent as usize) < i { world[n.parent as usize] } else { base };
        world.push(mul(&local, &parent));
    }
    world
}

/// Skinning palette: inverse bind * world, per node.
pub fn skin_palette(vm: &Viewmodel, world: &[M4]) -> Vec<M4> {
    vm.nodes.iter().zip(world).map(|(n, w)| mul(&n.inv_bind, w)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Matches the converter's own preview (H2Convert viewmodel --preview battle_rifle:first_person:idle:0):
    /// gun node at (0.073, -0.033, -0.083) wu, camera_control at the weapon's fp offset.
    #[test]
    fn battle_rifle_idle_matches_converter() {
        let Ok(pack) = Pack::load(path()) else { return };
        let vm = &pack.vms[pack.find("battle_rifle").expect("battle_rifle")];
        let idle = &vm.anims[vm.action(false, "idle").expect("idle")];
        let mut pose = vm.default_pose();
        idle.apply_base(0.0, &mut pose);
        let world = world_matrices(vm, &pose, &IDENTITY);
        let gun = world[vm.node("gun").unwrap()][3];
        assert!((gun[0] - 0.073).abs() < 0.002 && (gun[1] + 0.033).abs() < 0.002 && (gun[2] + 0.083).abs() < 0.002, "gun at {gun:?}");
        let cam = world[vm.node("camera_control").unwrap()][3];
        assert!((cam[0] - 0.020).abs() < 0.002 && cam[1].abs() < 0.002 && (cam[2] + 0.004).abs() < 0.002, "camera_control at {cam:?}");
        // Halo 2's 15 weapons (other games' guns are keyed <game>_<gun>), plus their world models,
        // the grenades and the projectile models.
        let other_game = |k: &str| GAMES.iter().any(|g| k.starts_with(&format!("{g}_")));
        assert_eq!(pack.vms.iter().filter(|v| !v.key.contains(':') && !other_game(&v.key)).count(), 15);
        assert!(pack.find("world:battle_rifle").is_some() && pack.find("world:frag_grenade").is_some());
        // Every viewmodel has the basic actions the state machine uses.
        for v in pack.vms.iter().filter(|v| !v.key.contains(':')) {
            assert!(v.action(false, "idle").is_some(), "{} idle", v.key);
            assert!(v.action(false, "ready").is_some(), "{} ready", v.key);
        }
    }

    /// Prints node world positions in the bind pose and at frame 0 of an action (VMNODES=key|path).
    /// The Warthog's animations: where its left-front tire and its bottom go for each frame
    /// (Halo space: x forward, y left, z up), to read which way steering, spin and suspension run.
    #[test]
    fn print_warthog_frames() {
        let Ok(pack) = Pack::load(path()) else { return };
        let Some(vi) = pack.find("vehicle:warthog") else { return };
        let v = &pack.vms[vi];
        let node = |name: &str| v.nodes.iter().position(|n| n.name == name).unwrap();
        let (tire, wheel) = (node("lf_tire"), node("steering_wheel"));
        let show = |label: &str, pose: &[Trs]| {
            let w = world_matrices(v, pose, &IDENTITY);
            let m = &w[tire];
            let p = [m[3][0], m[3][1], m[3][2]];
            // A point 0.15 wu below the tire's centre in its own frame (its contact patch at rest).
            let b = [p[0] - 0.15 * m[2][0], p[1] - 0.15 * m[2][1], p[2] - 0.15 * m[2][2]];
            let fx = [m[0][0], m[0][1], m[0][2]];
            let wr = pose[wheel].r;
            println!("{label:28} tire at ({:.3}, {:.3}, {:.3}) bottom ({:.3}, {:.3}, {:.3}) tire x-axis ({:.2}, {:.2}, {:.2}) wheel rot {:?}",
                p[0], p[1], p[2], b[0], b[1], b[2], fx[0], fx[1], fx[2], wr.map(|x| (x * 100.0).round() / 100.0));
        };
        show("bind", &v.default_pose());
        for a in &v.anims {
            if a.frames < 2 {
                continue;
            }
            for f in 0..a.frames {
                let mut pose = v.default_pose();
                a.apply_overlay(f as f32, 1.0, &mut pose);
                show(&format!("{} f{f}", a.name), &pose);
            }
        }
        for m in v.markers.iter().filter(|m| ["driver", "turret", "passenger", "gunner"].contains(&m.name.as_str())) {
            println!("marker {} on node {} at {:?}", m.name, v.nodes[m.node].name, m.t);
        }
    }

    #[test]
    fn print_node_positions() {
        let Ok(spec) = std::env::var("VMNODES") else { return };
        let (key, action) = spec.split_once('|').unwrap();
        let pack = Pack::load(path()).expect("pack");
        let vm = &pack.vms[pack.find(key).expect("key")];
        let ai = *vm.actions.get(action).expect("action");
        let bind = world_matrices(vm, &vm.default_pose(), &IDENTITY);
        let mut pose = vm.default_pose();
        vm.anims[ai].apply_base(0.0, &mut pose);
        let anim = world_matrices(vm, &pose, &IDENTITY);
        for n in ["pelvis", "spine", "l_thigh", "l_calf", "l_foot", "r_foot", "head"] {
            if let Some(i) = vm.node(n) {
                let (b, a) = (bind[i][3], anim[i][3]);
                println!("{n:8} bind ({:+.3} {:+.3} {:+.3})  anim ({:+.3} {:+.3} {:+.3})  local r {:?} t {:?}", b[0], b[1], b[2], a[0], a[1], a[2], pose[i].r, pose[i].t);
            }
        }
        println!("mask pelvis {}", vm.anims[ai].mask[0]);
    }

    /// Prints which nodes an animation drives and how they differ between two frames
    /// (VMANIM=key:label:frameA:frameB).
    #[test]
    fn print_anim_channels() {
        let Ok(spec) = std::env::var("VMANIM") else { return };
        let p: Vec<&str> = spec.split(':').collect();
        let pack = Pack::load(path()).expect("pack");
        let vm = &pack.vms[pack.find(p[0]).expect("key")];
        let ai = vm.overlay(false, p[1]).or_else(|| vm.action(false, p[1])).expect("label");
        let a = &vm.anims[ai];
        let (fa, fb): (usize, usize) = (p[2].parse().unwrap(), p[3].parse().unwrap());
        println!("{} kind {} frames {}", a.name, a.kind, a.frames);
        for (n, node) in vm.nodes.iter().enumerate() {
            let m = a.mask[n];
            if m == 0 {
                continue;
            }
            let (x, y) = (a.frame(fa, n, vm.nodes.len()), a.frame(fb, n, vm.nodes.len()));
            println!("  {:3} {:24} mask {} r {:?} -> {:?} t {:?} -> {:?} s {} -> {}", n, node.name, m, x.r, y.r, x.t, y.t, x.s, y.s);
        }
        let used: std::collections::BTreeSet<usize> = vm.meshes.iter().flat_map(|me| me.vertices.chunks(VERTEX_SIZE).flat_map(|c| [c[32], c[33], c[34], c[35]].into_iter().zip([c[36], c[37], c[38], c[39]]).filter(|(_, w)| *w > 0).map(|(j, _)| j as usize).collect::<Vec<_>>())).collect();
        println!("nodes used by vertices: {:?}", used.iter().map(|i| vm.nodes[*i].name.as_str()).collect::<Vec<_>>());
    }

    /// Prints where each frame of an overlay moves the gun (VMOVERLAY=key:label), for working out
    /// blend-screen layouts.
    #[test]
    fn print_overlay_frames() {
        let Ok(spec) = std::env::var("VMOVERLAY") else { return };
        let (key, label) = spec.split_once(':').unwrap();
        let pack = Pack::load(path()).expect("pack");
        let vm = &pack.vms[pack.find(key).expect(key)];
        let idle = &vm.anims[vm.action(false, "idle").expect("idle")];
        let ov = &vm.anims[vm.overlay(false, label).or_else(|| vm.action(false, label)).expect(label)];
        let gun = vm.node("gun").unwrap_or(0);
        for f in 0..ov.frames {
            let mut pose = vm.default_pose();
            idle.apply_base(0.0, &mut pose);
            if ov.kind == 0 {
                ov.apply_base(f as f32, &mut pose);
            } else {
                ov.apply_overlay(f as f32, 1.0, &mut pose);
            }
            let w = world_matrices(vm, &pose, &IDENTITY);
            let m = w[gun];
            println!("frame {f}: gun at ({:+.3} {:+.3} {:+.3}) forward ({:+.2} {:+.2} {:+.2})", m[3][0], m[3][1], m[3][2], m[0][0], m[0][1], m[0][2]);
        }
    }

    #[test]
    fn print_materials() {
        // VMKEYS=key1,key2: each mesh with its material (textures, blend, kind).
        let want = std::env::var("VMKEYS").unwrap_or_default();
        let Ok(pack) = Pack::load(std::env::var("VMPACK").unwrap_or_else(|_| path())) else { return };
        for v in pack.vms.iter().filter(|v| want.split(',').any(|k| k == v.key)) {
            for m in &v.meshes {
                let t = &v.mats[m.mat];
                let tex = |i: i32| if i < 0 { "-".to_string() } else { pack.textures.get(i as usize).map_or("?".into(), |x| format!("{} {}x{}", x.name, x.w, x.h)) };
                let kind = match &t.kind {
                    MatKind::Gen3 { mode, color, strength, .. } => format!("gen3 mode {mode} colour {color:?} x {strength}"),
                    MatKind::Normal => "normal".into(),
                    _ => "other".into(),
                };
                println!(
                    "MESH {} {} ({} verts): mat {} alpha {} diffuse [{}] illum [{}] emissive {:?} {kind}",
                    v.key, m.name, m.vertex_count, t.name, t.alpha, tex(t.diffuse), tex(t.illum), t.emissive
                );
            }
        }
    }

    #[test]
    fn print_textures() {
        // VMTEX=part1,part2: textures whose name contains one of these: size, format, mean RGBA (RGBA8 only).
        let want = std::env::var("VMTEX").unwrap_or_default();
        let Ok(pack) = Pack::load(std::env::var("VMPACK").unwrap_or_else(|_| path())) else { return };
        for t in pack.textures.iter().filter(|t| want.split(',').any(|w| !w.is_empty() && t.name.contains(w))) {
            let top = t.mips.first().map(|m| *m).unwrap_or(&[]);
            let mean = if t.format == 0 && !top.is_empty() {
                let n = top.len() / 4;
                let mut acc = [0u64; 4];
                for px in top.chunks_exact(4) {
                    for c in 0..4 {
                        acc[c] += px[c] as u64;
                    }
                }
                format!("{:?}", acc.map(|a| a / n.max(1) as u64))
            } else {
                "(compressed)".into()
            };
            println!("TEX {} {}x{} format {} mean {}", t.name, t.w, t.h, t.format, mean);
        }
    }

    /// AMMO_RELOAD=1: every gun whose reload animations move a part its ammunition pose also sets
    /// (the reload wins for those parts while it plays: viewmodel.rs apply_ammunition).
    #[test]
    fn ammo_parts_moved_by_reloads() {
        if std::env::var("AMMO_RELOAD").is_err() {
            return;
        }
        let Ok(pack) = Pack::load(path()) else { return };
        for v in &pack.vms {
            for dual in [false, true] {
                let Some(o) = v.overlay(dual, "ammunition") else { continue };
                let ammo = &v.anims[o];
                for label in ["reload_full", "reload_empty", "reload_enter", "reload_continue_full", "reload_exit"] {
                    let Some(ri) = v.action(dual, label) else { continue };
                    let r = &v.anims[ri];
                    let moved: Vec<&str> = (0..v.nodes.len())
                        .filter(|&n| ammo.mask.get(n).is_some_and(|&m| m != 0) && r.moves(n))
                        .map(|n| v.nodes[n].name.as_str())
                        .collect();
                    if !moved.is_empty() {
                        println!("AMMO {} {}{label}: {}", v.key, if dual { "dual " } else { "" }, moved.join(", "));
                    }
                }
            }
        }
    }

    #[test]
    fn print_actions() {
        // VMKEYS=key1,key2 VMPACK=<file>: a gun's animation keys (which labels it has).
        let want = std::env::var("VMKEYS").unwrap_or_default();
        let file = std::env::var("VMPACK").unwrap_or_else(|_| path());
        let Ok(pack) = Pack::load(file) else { return };
        for v in pack.vms.iter().filter(|v| want.split(',').any(|k| k == v.key)) {
            let mut keys: Vec<_> = v.actions.keys().cloned().collect();
            keys.sort();
            println!("ACTIONS {}: {}", v.key, keys.join(" | "));
            for k in &keys {
                if let Some(&ai) = v.actions.get(k) {
                    let a = &v.anims[ai];
                    println!("  {k}: {} frames ({:.2} s), kind {}, events {:?}", a.frames, a.duration(), a.kind, a.events);
                }
            }
            let snd: Vec<String> = v.anims.iter().filter(|a| !a.sounds.is_empty()).map(|a| format!("{} {:?}", a.name, a.sounds)).collect();
            println!("SOUNDS {}: {}", v.key, snd.join(" | "));
            println!("MARKERS {}: {}", v.key, v.markers.iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join(", "));
            println!("NODES {}: {}", v.key, v.nodes.iter().map(|n| n.name.as_str()).collect::<Vec<_>>().join(", "));
            for f in &v.flashes {
                println!("FLASH {}: marker {} billboard {} size {} life {} scale {:?} tint {:?} sprites {}", v.key, f.marker, f.billboard, f.size, f.life, f.scale, f.tint, f.sprites.len());
            }
        }
    }

    /// Prints the ammunition overlays (Needlers' needles): animation type and frame count.
    #[test]
    fn print_ammunition_overlays() {
        let Ok(pack) = Pack::load(path()) else { return };
        for v in &pack.vms {
            if let Some(o) = v.overlay(false, "ammunition") {
                let a = &v.anims[o];
                println!("AMMO {}: kind {} frames {} ({})", v.key, a.kind, a.frames, a.name);
            }
        }
    }
}

#[cfg(test)]
mod list_actions {
    /// VMLIST=<key>: a pack entry's actions (path -> animation, frames, sound events).
    #[test]
    fn list_pack_entries() {
        // VMPACK_ENTRIES=<file>: every entry (key, meshes, vertices, animations, textures used).
        let Ok(file) = std::env::var("VMPACK_ENTRIES") else { return };
        let pack = super::Pack::load(file).expect("pack");
        println!("{} entries, {} textures", pack.vms.len(), pack.textures.len());
        for v in &pack.vms {
            let verts: usize = v.meshes.iter().map(|m| m.vertices.len() / super::VERTEX_SIZE).sum();
            println!("ENTRY {} meshes={} verts={} anims={} model={}", v.key, v.meshes.len(), verts, v.anims.len(), v.model_tag);
        }
    }

    #[test]
    fn list_vm_actions() {
        let Ok(key) = std::env::var("VMLIST") else { return };
        // VMLIST_PACK=<file>: another pack (viewmodels_reach.bin, a backup) instead of the main one.
        let pack = super::Pack::load(std::env::var("VMLIST_PACK").unwrap_or_else(|_| super::path())).expect("pack");
        let v = &pack.vms[pack.find(&key).expect("key")];
        println!("nodes: {}", v.nodes.iter().map(|n| n.name.as_str()).collect::<Vec<_>>().join(", "));
        for m in &v.meshes {
            let mut used = std::collections::BTreeSet::new();
            for c in m.vertices.chunks_exact(super::VERTEX_SIZE) {
                for k in 0..4 {
                    if c[36 + k] > 0 {
                        used.insert(v.nodes.get(c[32 + k] as usize).map_or("?".to_string(), |n| n.name.clone()));
                    }
                }
            }
            println!("mesh {} ({} verts): {:?}", m.name, m.vertices.len() / super::VERTEX_SIZE, used);
        }
        for m in &v.mats {
            if std::env::var("VMLIST_MATS").is_ok() {
                let kind = match &m.kind {
                    super::MatKind::Gen3 { .. } => "gen3",
                    super::MatKind::Env { .. } => "env",
                    super::MatKind::Normal => "normal",
                    _ => "other",
                };
                println!("mat {}: kind {kind} alpha {} diffuse {} illum {}", m.name, m.alpha, m.diffuse, m.illum); if let super::MatKind::Gen3 { mode, color, strength, albedo, animated, .. } = &m.kind { println!("   gen3 mode {mode} color {color:?} strength {strength} albedo {albedo:?} anims {}", animated.len()); }
            }
            if let super::MatKind::Env { cube, perp, parallel } = &m.kind {
                println!("glass {}: cube {cube} face-on {perp:?} grazing {parallel:?}", m.name);
            }
        }
        let mut acts: Vec<_> = v.actions.iter().collect();
        acts.sort();
        for (path, &i) in acts {
            let a = &v.anims[i];
            println!("{path} -> {} ({} frames, sounds {:?})", a.name, a.frames, a.sounds);
        }
    }
}

#[cfg(test)]
mod sprint_survey {
    use super::*;
    /// Lists each gun's actions whose name matches VMACTIONS (e.g. "sprint") in every game's pack.
    #[test]
    fn list_actions_matching() {
        let Ok(word) = std::env::var("VMACTIONS") else { return };
        for file in ["viewmodels.bin", "viewmodels_ce.bin", "viewmodels_h3.bin", "viewmodels_odst.bin", "viewmodels_reach.bin", "viewmodels_h4.bin"] {
            let Ok(pack) = Pack::load(crate::paths::data(file)) else { println!("{file}: not loaded"); continue };
            for v in pack.vms.iter().filter(|v| !v.key.contains(':')) {
                let mut hits: Vec<&String> = v.actions.keys().filter(|k| k.contains(&word)).collect();
                hits.sort();
                println!("{file} {}: {} actions, {word}: {:?}", v.key, v.actions.len(), hits);
            }
        }
    }
}

#[cfg(test)]
mod gun_nodes {
    use super::*;
    /// Prints node names containing VMNODENAME for the listed keys (VMNODEKEYS=a,b).
    #[test]
    fn print_gun_nodes() {
        let (Ok(w), Ok(keys)) = (std::env::var("VMNODENAME"), std::env::var("VMNODEKEYS")) else { return };
        let pack = Pack::load(path()).expect("pack");
        for k in keys.split(',') {
            let Some(i) = pack.find(k) else { println!("{k}: missing"); continue };
            let v = &pack.vms[i];
            let names: Vec<(usize, &str, i32)> = v.nodes.iter().enumerate().filter(|(_, n)| n.name.contains(&w)).map(|(i, n)| (i, n.name.as_str(), n.parent)).collect();
            println!("{k}: {} nodes; {:?}; root(s) {:?}", v.nodes.len(), names, v.nodes.iter().enumerate().filter(|(_, n)| n.parent < 0).map(|(i, n)| (i, n.name.as_str())).collect::<Vec<_>>());
        }
    }
}
