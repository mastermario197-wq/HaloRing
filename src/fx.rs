//! Halo 2 effects in the world: grenade and projectile explosions, the armed plasma grenade's glow
//! and the frag's smoke trail. The effects are the pack's "fx:" entries (H2Convert Effects.cs):
//! Halo 2 particle systems whose emitters are baked as curves. They are simulated here and drawn
//! by the viewmodel pass as camera-facing sprites, hidden behind scenery by the game's depth.
//!
//! Game threads queue effects (`spawn`, `attach`, `move_to`, `end`); the render thread steps them
//! each frame (`frame`).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use crate::vmdata::{input, prop, Emitter, Pack};

/// Halo 2 emits per 1/30 s tick.
const TICK: f32 = 1.0 / 30.0;
const METRES_PER_WU: f32 = 3.048;
/// Halo 2 gravity, 4.17 wu/s^2, in m/s^2.
const GRAVITY: f32 = 4.17 * METRES_PER_WU;
const MAX_PARTICLES: usize = 700;
/// An attached effect whose owner stops moving it for this long ends by itself.
const ORPHAN_SECS: f32 = 1.0;

type V3 = [f32; 3];

enum Cmd {
    Spawn { id: u64, key: String, pos: V3, up: V3, attached: bool, looping: bool },
    Move { id: u64, pos: V3 },
    End { id: u64 },
    /// The physics space moved (origin.rs): every effect and particle moves with it.
    Shift { d: V3 },
}

static CMDS: Mutex<Vec<Cmd>> = Mutex::new(Vec::new());
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn push(c: Cmd) {
    if let Ok(mut q) = CMDS.lock() {
        if q.len() < 512 {
            q.push(c);
        }
    }
}

/// Plays an effect once at a point (explosions). `up` is the surface normal or world up.
pub fn spawn(key: &str, pos: V3, up: V3) {
    push(Cmd::Spawn { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), key: key.to_string(), pos, up, attached: false, looping: false });
}

/// Starts an effect that follows something (`move_to` every frame) until `end`. `looping` repeats
/// its events (a glow); otherwise it plays once while following (a fuse's sparks).
pub fn attach(key: &str, pos: V3, looping: bool) -> u64 {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    push(Cmd::Spawn { id, key: key.to_string(), pos, up: [0.0, 1.0, 0.0], attached: true, looping });
    id
}

pub fn move_to(id: u64, pos: V3) {
    push(Cmd::Move { id, pos });
}

pub fn shift(d: V3) {
    push(Cmd::Shift { d });
}

pub fn end(id: u64) {
    push(Cmd::End { id });
}

/// One sprite to draw this frame.
#[derive(Clone, Copy, Debug)]
pub struct Sprite {
    /// Pack viewmodel ("fx:") and its flash (particle system), for the texture.
    pub vm: usize,
    pub sys: usize,
    pub pos: V3,
    pub vel: V3,
    /// Width in metres.
    pub size: f32,
    pub rot: f32,
    pub alpha: f32,
    /// Colour (0..1 per channel).
    pub tint: [f32; 3],
    pub sprite: usize,
    pub mirror: [bool; 2],
    /// Halo 2 billboard style (0 screen facing, 1 along its velocity, 3 vertical, 4 horizontal).
    pub billboard: u8,
    pub additive: bool,
}

struct Particle {
    vm: usize,
    sys: usize,
    pos: V3,
    vel: V3,
    age: f32,
    life: f32,
    r: [f32; 4],
    er: [f32; 2],
    rot: f32,
    spin: f32,
    sprite: usize,
    mirror: [bool; 2],
    /// Local particles ride with their effect: (instance id, offset from it).
    owner: Option<(u64, V3)>,
}

struct Instance {
    id: u64,
    vm: usize,
    pos: V3,
    up: V3,
    age: f32,
    /// Particles owed per system (fractions carry over).
    acc: Vec<f32>,
    burst_done: Vec<bool>,
    er: [f32; 2],
    attached: bool,
    looping: bool,
    ended: bool,
    since_move: f32,
}

struct World {
    instances: Vec<Instance>,
    particles: Vec<Particle>,
    rng: u32,
}

static WORLD: Mutex<World> = Mutex::new(World { instances: Vec::new(), particles: Vec::new(), rng: 0x2545_F491 });

impl World {
    fn rand(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }

    fn rand_dir(&mut self) -> V3 {
        let z = self.rand() * 2.0 - 1.0;
        let a = self.rand() * std::f32::consts::TAU;
        let r = (1.0 - z * z).max(0.0).sqrt();
        [r * a.cos(), z, r * a.sin()]
    }
}

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(a: V3) -> Option<V3> {
    let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    (l > 1e-6 && l.is_finite()).then(|| scale(a, 1.0 / l))
}

/// The value of an input for a particle: its age fraction, its or its emitter's random numbers,
/// or the emitter's age fraction.
fn input_value(code: u8, age: f32, r: &[f32; 4], er: &[f32; 2], eage: f32) -> f32 {
    match code {
        input::PARTICLE_AGE => age,
        input::PARTICLE_RANDOM_1 => r[0],
        input::PARTICLE_RANDOM_2 => r[1],
        input::EMITTER_AGE => eage,
        input::EMITTER_RANDOM_1 => er[0],
        input::EMITTER_RANDOM_2 => er[1],
        14 => r[2],
        15 => r[3],
        _ => 1.0, // system LOD, effect scales: full
    }
}

fn value(e: &Emitter, which: usize, age: f32, r: &[f32; 4], er: &[f32; 2], eage: f32) -> f32 {
    let p = &e.props[which];
    p.eval(input_value(p.input, age, r, er, eage), input_value(p.range, age, r, er, eage))
}

/// A direction around `axis` within `half_angle` (radians).
fn cone(w: &mut World, axis: V3, half_angle: f32) -> V3 {
    if half_angle <= 1e-4 {
        return axis;
    }
    let side = norm(cross(axis, if axis[1].abs() < 0.9 { [0.0, 1.0, 0.0] } else { [1.0, 0.0, 0.0] })).unwrap_or([1.0, 0.0, 0.0]);
    let other = cross(axis, side);
    let cos_t = 1.0 - w.rand() * (1.0 - half_angle.min(std::f32::consts::PI).cos());
    let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
    let a = w.rand() * std::f32::consts::TAU;
    add(scale(axis, cos_t), add(scale(side, sin_t * a.cos()), scale(other, sin_t * a.sin())))
}

fn emit(w: &mut World, pack: &Pack, inst: usize, sys: usize, eage: f32) {
    if w.particles.len() >= MAX_PARTICLES {
        return;
    }
    let (vm, origin, up, er, id) = {
        let i = &w.instances[inst];
        (i.vm, i.pos, i.up, i.er, i.id)
    };
    let Some(f) = pack.vms.get(vm).and_then(|v| v.flashes.get(sys)) else { return };
    let Some(e) = f.emitter.as_ref() else { return };
    let r = [w.rand(), w.rand(), w.rand(), w.rand()];
    let life = value(e, prop::LIFE, 0.0, &r, &er, eage);
    if life <= 0.01 {
        return;
    }
    // Emission direction: the effect's up (its surface normal) or world forward along it.
    let axis = if e.up { up } else { norm(cross(up, [0.0, 0.0, 1.0])).unwrap_or([1.0, 0.0, 0.0]) };
    let dir = match e.shape {
        0 => {
            let angle = value(e, prop::ANGLE, 0.0, &r, &er, eage).to_radians() * 0.5;
            cone(w, axis, angle)
        }
        1 | 4 => {
            // Disc / tube: outward in the plane across the axis.
            let d = w.rand_dir();
            let flat = add(d, scale(axis, -(d[0] * axis[0] + d[1] * axis[1] + d[2] * axis[2])));
            norm(flat).unwrap_or([1.0, 0.0, 0.0])
        }
        _ => w.rand_dir(),
    };
    let speed = value(e, prop::SPEED, 0.0, &r, &er, eage) * METRES_PER_WU;
    let radius = value(e, prop::RADIUS, 0.0, &r, &er, eage) * METRES_PER_WU;
    let offset = scale(dir, radius * w.rand().sqrt());
    let spin = if e.flags & 1 != 0 { value(e, prop::SPIN, 0.0, &r, &er, eage).to_radians() } else { 0.0 };
    let rot = w.rand() * std::f32::consts::TAU;
    let sprite = ((w.rand() * f.sprites.len() as f32) as usize).min(f.sprites.len().saturating_sub(1));
    let mirror = [e.flags & 2 != 0 && w.rand() < 0.5, e.flags & 4 != 0 && w.rand() < 0.5];
    let local = e.flags & 8 != 0;
    w.particles.push(Particle {
        vm,
        sys,
        pos: add(origin, offset),
        vel: scale(dir, speed),
        age: 0.0,
        life,
        r,
        er,
        rot,
        spin,
        sprite,
        mirror,
        owner: local.then_some((id, offset)),
    });
}

/// Steps every effect by `dt` seconds and returns this frame's sprites. Render thread.
pub fn frame(pack: &Pack, dt: f32) -> Vec<Sprite> {
    let dt = dt.clamp(0.0, 0.1);
    let cmds = CMDS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
    let Ok(mut w) = WORLD.lock() else { return Vec::new() };
    for c in cmds {
        match c {
            Cmd::Spawn { id, key, pos, up, attached, looping } => {
                let Some(vm) = pack.find(&key) else { continue };
                let n = pack.vms[vm].flashes.len();
                let er = [w.rand(), w.rand()];
                let up = norm(up).unwrap_or([0.0, 1.0, 0.0]);
                w.instances.push(Instance { id, vm, pos, up, age: 0.0, acc: vec![0.0; n], burst_done: vec![false; n], er, attached, looping, ended: false, since_move: 0.0 });
            }
            Cmd::Move { id, pos } => {
                if let Some(i) = w.instances.iter_mut().find(|i| i.id == id) {
                    i.pos = pos;
                    i.since_move = 0.0;
                }
            }
            Cmd::End { id } => {
                if let Some(i) = w.instances.iter_mut().find(|i| i.id == id) {
                    i.ended = true;
                }
            }
            Cmd::Shift { d } => {
                for i in w.instances.iter_mut() {
                    i.pos = add(i.pos, d);
                }
                for p in w.particles.iter_mut() {
                    p.pos = add(p.pos, d);
                }
            }
        }
    }

    // Emission.
    let mut k = 0;
    while k < w.instances.len() {
        let (vm, age, looping) = {
            let i = &mut w.instances[k];
            i.age += dt;
            if i.attached {
                i.since_move += dt;
                if i.since_move > ORPHAN_SECS {
                    i.ended = true;
                }
            }
            (i.vm, i.age, i.looping)
        };
        let mut active = false;
        let systems = pack.vms.get(vm).map_or(0, |v| v.flashes.len());
        for s in 0..systems {
            let Some(e) = pack.vms[vm].flashes[s].emitter.as_ref() else { continue };
            let dur = e.duration.max(TICK);
            let t = age - e.delay;
            if t < 0.0 {
                active = true;
                continue;
            }
            if w.instances[k].ended {
                continue;
            }
            let eage;
            if looping {
                eage = (t % dur) / dur;
            } else if t <= dur + dt {
                eage = (t / dur).clamp(0.0, 1.0);
            } else {
                continue;
            }
            active = true;
            let er = w.instances[k].er;
            let r0 = [0.5; 4];
            let rate = value(e, prop::RATE, 0.0, &r0, &er, eage).max(0.0);
            let count = if !looping && dur <= TICK * 1.5 {
                // A one-tick event: its particles all at once.
                if w.instances[k].burst_done[s] {
                    continue;
                }
                w.instances[k].burst_done[s] = true;
                rate
            } else {
                rate * dt / TICK
            };
            let owed = w.instances[k].acc[s] + count;
            let whole = owed.floor();
            w.instances[k].acc[s] = owed - whole;
            for _ in 0..whole as usize {
                emit(&mut w, pack, k, s, eage);
            }
        }
        let done = !active || w.instances[k].ended;
        if done {
            w.instances.swap_remove(k);
        } else {
            k += 1;
        }
    }

    // Motion and drawing.
    let World { instances, particles, .. } = &mut *w;
    particles.retain_mut(|p| {
        p.age += dt;
        if p.age >= p.life {
            return false;
        }
        let Some(e) = pack.vms.get(p.vm).and_then(|v| v.flashes.get(p.sys)).and_then(|f| f.emitter.as_ref()) else { return false };
        if let Some(g) = e.gravity {
            p.vel[1] -= g * GRAVITY * dt;
            if e.friction > 0.0 {
                p.vel = scale(p.vel, (-e.friction * dt).exp());
            }
        }
        p.rot += p.spin * dt;
        match p.owner {
            Some((id, offset)) => {
                let offset = add(offset, scale(p.vel, dt));
                match instances.iter().find(|i| i.id == id) {
                    Some(i) => {
                        p.pos = add(i.pos, offset);
                        p.owner = Some((id, offset));
                    }
                    None => {
                        p.pos = add(p.pos, scale(p.vel, dt));
                        p.owner = None;
                    }
                }
            }
            None => p.pos = add(p.pos, scale(p.vel, dt)),
        }
        true
    });
    particles
        .iter()
        .filter_map(|p| {
            let f = pack.vms.get(p.vm)?.flashes.get(p.sys)?;
            let e = f.emitter.as_ref()?;
            let a = p.age / p.life;
            let size = value(e, prop::SIZE, a, &p.r, &p.er, 0.0) * METRES_PER_WU;
            let alpha = value(e, prop::ALPHA, a, &p.r, &p.er, 0.0).clamp(0.0, 1.0);
            let tint = e.tint.each_ref().map(|t| t.eval(input_value(t.input, a, &p.r, &p.er, 0.0), input_value(t.range, a, &p.r, &p.er, 0.0)).clamp(0.0, 1.0));
            (size > 0.005 && alpha > 0.003).then_some(Sprite {
                vm: p.vm,
                sys: p.sys,
                pos: p.pos,
                vel: p.vel,
                size,
                rot: p.rot,
                alpha,
                tint,
                sprite: p.sprite,
                mirror: p.mirror,
                billboard: f.billboard,
                additive: e.blend == 0,
            })
        })
        .collect()
}

/// Live effects and particles (for the log).
pub fn counts() -> (usize, usize) {
    WORLD.lock().map(|w| (w.instances.len(), w.particles.len())).unwrap_or((0, 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The frag explosion from the real pack: a burst of particles that fades within a few seconds.
    #[test]
    fn frag_explosion_bursts_and_fades() {
        let Ok(pack) = Pack::load(crate::vmdata::path()) else { return };
        if pack.find("fx:frag_explosion").is_none() {
            return;
        }
        spawn("fx:frag_explosion", [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        let first = frame(&pack, 1.0 / 60.0);
        let (_, live) = counts();
        println!("frag explosion: {live} particles, {} sprites drawn on the first frame", first.len());
        assert!(live >= 15, "only {live} particles");
        let biggest = first.iter().map(|s| s.size).fold(0.0, f32::max);
        println!("largest sprite {biggest:.2} m");
        assert!(biggest > 0.3 && biggest < 8.0);
        let mut t = 0.0;
        while t < 4.0 {
            frame(&pack, 1.0 / 30.0);
            t += 1.0 / 30.0;
        }
        let (inst, live) = counts();
        println!("after 4 s: {inst} effects, {live} particles");
        assert_eq!(inst, 0);
        assert!(live < 5);
    }
}
