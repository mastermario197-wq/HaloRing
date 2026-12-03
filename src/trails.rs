//! Projectiles in flight as Halo 2 draws them: the contrails and light volumes attached to each
//! projectile tag ("pfx:<projectile>" pack entries, converter ProjectileFx.cs). Covenant bolts have
//! no model; these are all you see of them. Hitscan shots (Battle Rifle, Carbine, Beam Rifle,
//! Sniper) get a visual-only projectile that flies from the gun to the hit at the tag's speed, as
//! Halo's own projectile would, leaving its contrail.
//!
//! The game thread reports bolts (combat.rs); the render thread (viewmodel.rs) calls `frame` each
//! frame to step the contrails and get what to draw. Contrails follow the decompiled contrail code
//! (halo2-decompiled unknown_17b850.cpp): points are emitted at the projectile `rate` times a
//! second, interpolated along its path, plus one where it detonates; each point holds its state
//! for the state's duration, blends to the next state over the state's transition, and dies after
//! the last state. The weapons' contrails have no point physics, so points stay where they were
//! emitted. Light volumes are drawn at the projectile while it flies.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use crate::vmdata::{Contrail, Pack};

type V3 = [f32; 3];
/// Metres per Halo world unit.
const WU: f32 = 3.048;
/// Most projectiles with visuals at once (oldest dropped first).
const MAX_SHOTS: usize = 96;
/// Most points kept per contrail (the Beam Rifle emits 1500 a second).
const MAX_POINTS: usize = 400;
/// A bolt not reported for this long has ended (its contrail stays until it fades).
const STALE_SECS: f32 = 0.5;

enum Cmd {
    Bolt { id: u64, proj: String, pos: V3, vel: V3, scale: f32 },
    End { id: u64, at: Option<V3> },
    Tracer { proj: String, from: V3, to: V3, speed: f32 },
    /// The physics space moved (origin.rs).
    Shift { d: V3 },
}

static QUEUE: Mutex<Vec<Cmd>> = Mutex::new(Vec::new());
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn push(c: Cmd) {
    if let Ok(mut q) = QUEUE.lock() {
        if q.len() < 4096 {
            q.push(c);
        }
    }
}

/// A new projectile id for `bolt` / `end`.
pub fn new_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

/// A projectile (`proj` = its tag name, as in weapons.txt) is at `pos` moving at `vel` (m, m/s).
/// Call every tick while it flies.
pub fn bolt(id: u64, proj: &str, pos: V3, vel: V3) {
    push(Cmd::Bolt { id, proj: proj.to_string(), pos, vel, scale: 1.0 });
}

/// The same, its contrails drawn `scale` times as wide (another game's projectile wearing these
/// visuals at its own size: Halo 3's flame stream in Halo CE's flame).
pub fn bolt_scaled(id: u64, proj: &str, pos: V3, vel: V3, scale: f32) {
    push(Cmd::Bolt { id, proj: proj.to_string(), pos, vel, scale });
}

/// The projectile is gone (`at`: where it hit or exploded). Its contrail fades out by itself.
pub fn end(id: u64, at: Option<V3>) {
    push(Cmd::End { id, at });
}

/// A hitscan shot: a visual-only projectile from `from` to `to` at `speed` m/s.
pub fn tracer(proj: &str, from: V3, to: V3, speed: f32) {
    push(Cmd::Tracer { proj: proj.to_string(), from, to, speed });
}

/// The physics space moved by `d` (origin.rs): every contrail moves with it.
pub fn shift(d: V3) {
    push(Cmd::Shift { d });
}

/// True when the pack has visuals for this projectile (the HUD then skips its 2D marker).
pub fn has_visuals(pack: &Pack, proj: &str) -> bool {
    pack.find(&format!("pfx:{proj}")).is_some()
}

/// One point of a contrail ready to draw (head first).
#[derive(Clone, Copy, Debug)]
pub struct StripPoint {
    pub pos: V3,
    /// Half the width, metres.
    pub half_width: f32,
    pub rgba: [f32; 4],
    /// Texture position along the contrail.
    pub u: f32,
}

/// A contrail to draw: pack viewmodel and flash (texture and settings), its points head first.
pub struct Strip {
    pub vm: usize,
    pub flash: usize,
    pub points: Vec<StripPoint>,
}

/// A light volume to draw at a projectile: pack viewmodel and flash, position and flight axis.
pub struct Glow {
    pub vm: usize,
    pub flash: usize,
    pub pos: V3,
    pub axis: V3,
}

struct Point {
    pos: V3,
    /// -1 before the first state.
    state: i32,
    /// 0..1 through the current hold or transition.
    time: f32,
    rate: f32,
    transition: bool,
    dead: bool,
    /// Where between the state's lower and upper colour this point is.
    rnd: f32,
}

struct Trail {
    flash: usize,
    /// Newest first.
    points: Vec<Point>,
    /// Seconds until the next point.
    delay: f32,
}

struct Shot {
    vm: usize,
    trails: Vec<Trail>,
    pos: V3,
    vel: V3,
    attached: bool,
    /// A tracer: where it stops.
    to: Option<V3>,
    seen: Instant,
    /// Contrail width multiplier.
    scale: f32,
}

struct World {
    shots: HashMap<u64, Shot>,
    order: Vec<u64>,
    tracer_id: u64,
    rng: u32,
    clock: f32,
}

static WORLD: Mutex<Option<World>> = Mutex::new(None);

fn rand(w: &mut World) -> f32 {
    let mut x = w.rng;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    w.rng = x;
    (x >> 8) as f32 / (1u32 << 24) as f32
}

fn lerp3(a: V3, b: V3, t: f32) -> V3 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn dist(a: V3, b: V3) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn new_point(pos: V3, rnd: f32) -> Point {
    Point { pos, state: -1, time: 0.0, rate: 0.0, transition: true, dead: false, rnd }
}

fn range(r: [f32; 2], k: f32) -> f32 {
    r[0] + (r[1] - r[0]) * k
}

/// Steps a point through its states (function_17c540).
fn advance(p: &mut Point, c: &Contrail, dt: f32, k: f32) {
    if p.dead || c.states.is_empty() {
        p.dead = true;
        return;
    }
    p.time += p.rate * dt;
    let mut guard = 0;
    while (p.rate == 0.0 || p.time > 1.0) && guard < 16 {
        guard += 1;
        if p.transition {
            p.state += 1;
            p.time = 0.0;
            let d = range(c.states[p.state as usize].duration, k);
            p.rate = if d > 0.0 { 1.0 / d } else { 0.0 };
            p.transition = false;
        } else {
            if p.state + 1 >= c.states.len() as i32 {
                p.dead = true;
                break;
            }
            p.time = 0.0;
            let d = range(c.states[p.state as usize].transition, k);
            p.rate = if d > 0.0 { 1.0 / d } else { 0.0 };
            p.transition = true;
        }
    }
}

/// A point's width (wu) and colour now: its state's, or blending into the next state.
fn look(p: &Point, c: &Contrail) -> (f32, [f32; 4]) {
    let n = c.states.len() as i32;
    let at = |i: i32| {
        let s = &c.states[i.clamp(0, n - 1) as usize];
        let mut col = [0.0; 4];
        for k in 0..4 {
            col[k] = s.color_lo[k] + (s.color_hi[k] - s.color_lo[k]) * p.rnd;
        }
        (s.width, col)
    };
    let (w0, c0) = at(p.state);
    if p.transition && p.state >= 0 && p.state + 1 < n {
        let (w1, c1) = at(p.state + 1);
        let t = p.time.clamp(0.0, 1.0);
        let mut col = [0.0; 4];
        for k in 0..4 {
            col[k] = c0[k] + (c1[k] - c0[k]) * t;
        }
        (w0 + (w1 - w0) * t, col)
    } else {
        (w0, c0)
    }
}

fn shot_for(pack: &Pack, proj: &str, pos: V3, vel: V3) -> Option<Shot> {
    let vm = pack.find(&format!("pfx:{proj}"))?;
    let trails = pack.vms[vm]
        .flashes
        .iter()
        .enumerate()
        .filter(|(_, f)| f.contrail.is_some())
        .map(|(flash, _)| Trail { flash, points: Vec::new(), delay: 0.0 })
        .collect();
    Some(Shot { vm, trails, pos, vel, attached: true, to: None, seen: Instant::now(), scale: 1.0 })
}

/// Emits this frame's points at the shot's new position (function_17c040 / 17c0e0). `force`: one
/// point at `pos` whatever the rate (creation and detonation).
fn emit(pack: &Pack, w: &mut World, id: u64, pos: V3, dt: f32, force: bool) {
    let Some(mut shot) = w.shots.remove(&id) else { return };
    let vm = &pack.vms[shot.vm];
    for t in shot.trails.iter_mut() {
        let Some(c) = vm.flashes[t.flash].contrail.as_ref() else { continue };
        let interval = if c.rate > 0.0 { 1.0 / c.rate } else { f32::INFINITY };
        let mut count = 0usize;
        let mut left = dt;
        while left > 0.0 && count < 256 {
            if left >= t.delay {
                left -= t.delay;
                count += 1;
                t.delay = interval;
            } else {
                t.delay -= left;
                break;
            }
        }
        if force {
            count = count.max(1);
        }
        let prev = t.points.first().map(|p| p.pos);
        match prev {
            None => {
                let r = rand(w);
                t.points.insert(0, new_point(pos, r));
            }
            Some(prev) if count > 0 && (force || dist(prev, pos) > 1e-4) => {
                for j in 1..=count {
                    let r = rand(w);
                    t.points.insert(0, new_point(lerp3(prev, pos, j as f32 / count as f32), r));
                }
            }
            _ => {}
        }
        t.points.truncate(MAX_POINTS);
    }
    shot.pos = pos;
    w.shots.insert(id, shot);
}

fn apply(pack: &Pack, w: &mut World, cmd: Cmd) {
    match cmd {
        Cmd::Bolt { id, proj, pos, vel, scale } => {
            if let Some(s) = w.shots.get_mut(&id) {
                s.vel = vel;
                s.seen = Instant::now();
                // Points are emitted in `frame` as time passes; the head moves now.
                s.pos = pos;
                return;
            }
            if let Some(mut s) = shot_for(pack, &proj, pos, vel) {
                s.scale = scale;
                w.shots.insert(id, s);
                w.order.push(id);
                emit(pack, w, id, pos, 0.0, true);
            }
        }
        Cmd::End { id, at } => {
            let pos = match w.shots.get_mut(&id) {
                Some(s) if s.attached => {
                    s.attached = false;
                    at
                }
                _ => return,
            };
            if let Some(p) = pos {
                emit(pack, w, id, p, 0.0, true);
            }
        }
        Cmd::Shift { d } => {
            let mv = |p: &mut V3| *p = [p[0] + d[0], p[1] + d[1], p[2] + d[2]];
            for s in w.shots.values_mut() {
                mv(&mut s.pos);
                if let Some(t) = s.to.as_mut() {
                    mv(t);
                }
                for t in s.trails.iter_mut() {
                    for p in t.points.iter_mut() {
                        mv(&mut p.pos);
                    }
                }
            }
        }
        Cmd::Tracer { proj, from, to, speed } => {
            let d = dist(from, to);
            if d < 0.01 || speed <= 0.0 {
                return;
            }
            let dir = [(to[0] - from[0]) / d, (to[1] - from[1]) / d, (to[2] - from[2]) / d];
            let vel = [dir[0] * speed, dir[1] * speed, dir[2] * speed];
            if let Some(mut s) = shot_for(pack, &proj, from, vel) {
                s.to = Some(to);
                w.tracer_id = w.tracer_id.wrapping_add(1);
                let id = (1u64 << 63) | w.tracer_id;
                w.shots.insert(id, s);
                w.order.push(id);
                emit(pack, w, id, from, 0.0, true);
            }
        }
    }
}

/// Steps every contrail by `dt` seconds and returns what to draw this frame.
pub fn frame(pack: &Pack, dt: f32) -> (Vec<Strip>, Vec<Glow>) {
    let cmds = QUEUE.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
    let Ok(mut guard) = WORLD.lock() else { return (Vec::new(), Vec::new()) };
    let w = guard.get_or_insert_with(|| World { shots: HashMap::new(), order: Vec::new(), tracer_id: 0, rng: 0x2545_F491, clock: 0.0 });
    let dt = dt.clamp(0.0, 0.1);
    w.clock += dt;
    for c in cmds {
        apply(pack, w, c);
    }

    // Move tracers; emit along every attached projectile's path; drop stale bolts.
    let ids: Vec<u64> = w.order.clone();
    for id in &ids {
        let Some(s) = w.shots.get(id) else { continue };
        if !s.attached {
            continue;
        }
        if let Some(to) = s.to {
            let step = [s.vel[0] * dt, s.vel[1] * dt, s.vel[2] * dt];
            let next = [s.pos[0] + step[0], s.pos[1] + step[1], s.pos[2] + step[2]];
            let (reached, pos) = if dist(s.pos, next) >= dist(s.pos, to) { (true, to) } else { (false, next) };
            emit(pack, w, *id, pos, dt, reached);
            if reached {
                if let Some(s) = w.shots.get_mut(id) {
                    s.attached = false;
                }
            }
        } else if s.seen.elapsed().as_secs_f32() > STALE_SECS {
            if let Some(s) = w.shots.get_mut(id) {
                s.attached = false;
            }
        } else {
            let pos = s.pos;
            emit(pack, w, *id, pos, dt, false);
        }
    }

    // Age the points; drop dead tails and finished shots.
    let mut strips = Vec::new();
    let mut glows = Vec::new();
    for id in &ids {
        let Some(mut s) = w.shots.remove(id) else { continue };
        let vm = &pack.vms[s.vm];
        for t in s.trails.iter_mut() {
            let Some(c) = vm.flashes[t.flash].contrail.as_ref() else { continue };
            for p in t.points.iter_mut() {
                let k = p.rnd;
                advance(p, c, dt, k);
            }
            // Trim dead points from the tail (keeping one dead end point after a live one).
            while t.points.len() >= 2 && t.points[t.points.len() - 1].dead && t.points[t.points.len() - 2].dead {
                t.points.pop();
            }
            if t.points.len() == 1 && t.points[0].dead {
                t.points.clear();
            }
        }
        let alive = s.attached || s.trails.iter().any(|t| !t.points.is_empty());
        if !alive {
            continue;
        }
        for t in &s.trails {
            let Some(c) = vm.flashes[t.flash].contrail.as_ref() else { continue };
            if t.points.is_empty() {
                continue;
            }
            let mut pts: Vec<StripPoint> = Vec::with_capacity(t.points.len() + 1);
            // The head rides with the projectile between emitted points.
            if s.attached && dist(s.pos, t.points[0].pos) > 1e-3 {
                let (wd, col) = look(&new_point(s.pos, t.points[0].rnd), c);
                pts.push(StripPoint { pos: s.pos, half_width: wd * 0.5 * WU * s.scale, rgba: col, u: 0.0 });
            }
            for p in &t.points {
                let (wd, col) = look(p, c);
                pts.push(StripPoint { pos: p.pos, half_width: wd * 0.5 * WU * s.scale, rgba: col, u: 0.0 });
            }
            if pts.len() < 2 {
                continue;
            }
            let n = (pts.len() - 1) as f32;
            for (i, p) in pts.iter_mut().enumerate() {
                p.u = i as f32 / n * c.repeats[0].max(0.0) - w.clock * c.animation[0];
            }
            strips.push(Strip { vm: s.vm, flash: t.flash, points: pts });
        }
        if s.attached {
            let speed = (s.vel[0].powi(2) + s.vel[1].powi(2) + s.vel[2].powi(2)).sqrt();
            if speed > 1e-3 {
                let axis = [s.vel[0] / speed, s.vel[1] / speed, s.vel[2] / speed];
                for (flash, f) in vm.flashes.iter().enumerate() {
                    if f.volume.is_some() {
                        glows.push(Glow { vm: s.vm, flash, pos: s.pos, axis });
                    }
                }
            }
        }
        w.shots.insert(*id, s);
    }
    w.order.retain(|id| w.shots.contains_key(id));
    while w.order.len() > MAX_SHOTS {
        let old = w.order.remove(0);
        w.shots.remove(&old);
    }
    (strips, glows)
}

/// How many projectiles have visuals right now (for the log).
pub fn count() -> usize {
    WORLD.lock().ok().and_then(|w| w.as_ref().map(|w| w.shots.len())).unwrap_or(0)
}
