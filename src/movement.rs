//! Halo 2 movement: Master Chief's run speeds, acceleration, air control, floaty jump and gravity
//! (movement.txt, from the user's own matg and Chief's bipd), driven by a kinematic controller over
//! Elden Ring's world. Approach from the CS2 field note (knowledge base): ray casts against map
//! collision, write `physics.position` + `chr_proxy_pos_update_requested` each frame after physics.
//!
//! While the controller drives, the game's own gravity is off (`gravity_multiplier` 0,
//! `gravity_disabled`): otherwise the physics body builds up a hidden fall speed and the game plays
//! its scripted fall death at touchdown. Falls use Halo 2's hard-landing damage instead.
//!
//! The game keeps control in menus, on ladders and Torrent, when dead, and whenever it moves the
//! character itself (doors, levers, grabs, knockback, lifts, warps): the controller notices the
//! character moved without it, waits until the game has finished, and takes over again from there.
//!
//! The step itself (`step`) is pure: it only sees the world through `World::cast`, so the offline
//! tests drive it over a fake world.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use crate::combat::V3;
use crate::log;

fn settings_path() -> String {
    crate::paths::settings("movement")
}
/// Map collision (the CS2 note's filter; the weapons use it too).
const DEFAULT_RAY_FILTER: u32 = 0x0200_0058;

/// Highest step walked up without jumping (Elden Ring stairs are ~0.2 m), metres.
const STEP_HEIGHT: f32 = 0.45;
/// How far below the feet the ground may drop and still be followed (walking down stairs, slopes).
const GROUND_SNAP: f32 = 0.35;
/// Gap kept between the body and walls.
const SKIN: f32 = 0.04;
/// The game moved the character by more than this in one frame: it is doing something itself.
/// Smaller moves (its collision settling the body, another character pushing, knockback) are kept.
const GAME_MOVE_H: f32 = 0.45;
const GAME_MOVE_V: f32 = 0.50;
/// Farther than this in one frame is a warp (grace travel, map re-basing).
const WARP_DISTANCE: f32 = 3.0;
/// Up to this far, a warp is the game re-basing its map coordinates as you run (jumps of 32-41 m,
/// multiples of 8 m, dozens per session): Chief keeps his speed and footing. Each one used to stop
/// him dead (user, 2026-10-24: "randomly slowed down").
const REBASE_DISTANCE: f32 = 100.0;
/// While the game finishes moving the character itself, the stick is kept from it this long:
/// otherwise it walked Chief at Elden Ring's speed for as long as the stick was held, and Halo
/// movement (which waits for the character to stand still) never came back.
const GAME_MOVE_MASK_SECS: f32 = 1.0;
/// The game hands back once the character has stood still this long.
const GAME_STILL_SECS: f32 = 0.2;
/// The game keeps the character this long after an interaction (fog walls, doors, graces).
const INTERACTION_SECS: f32 = 3.0;
const GAME_STILL_DISTANCE: f32 = 0.006;
/// A jump press is remembered this long (pressed a moment before landing still jumps).
const JUMP_BUFFER_SECS: f32 = 0.12;
/// Thrown forward off the top of a grav lift at this speed (m/s).
const TOP_PUSH: f32 = 7.0;
/// Falling this long with no ground within VOID_GROUND_RANGE below kills Chief, and falling
/// FALL_KILL_SECS kills him whatever is below. Elden Ring's own fall deaths never come while the
/// mod drives (its fall timer is held at zero, and its no-death switch is on while Chief lives):
/// a friend fell off the Chapel of Anticipation and didn't die (user, 2026-11-08: "death barrier
/// seem to be gone"), and a fling off a Leyndell branch fell under the map for good.
const VOID_FALL_SECS: f32 = 4.0;
const VOID_GROUND_RANGE: f32 = 400.0;
/// After a takeover Chief is held until ground is this close below him, or any ground at all
/// within VOID_GROUND_RANGE after GROUND_WAIT_ANY_SECS, or GROUND_WAIT_MAX_SECS have passed.
const GROUND_WAIT_NEAR: f32 = 40.0;
const GROUND_WAIT_ANY_SECS: f32 = 3.0;
const GROUND_WAIT_MAX_SECS: f32 = 15.0;
const FALL_KILL_SECS: f32 = 10.0;

// ---------------------------------------------------------------------------- settings

pub struct Settings {
    pub enabled: bool,
    pub ray_filter: u32,
    /// Halo 2's movement at the character's size (speeds, jump and gravity times your eye height
    /// over Chief's 1.89 m camera height, so Halo's timing and proportions hold) instead of in
    /// Halo's absolute metres (`scale=halo`).
    pub body_scale: bool,
}

pub fn settings() -> &'static Settings {
    static S: OnceLock<Settings> = OnceLock::new();
    S.get_or_init(|| {
        let text = std::fs::read_to_string(settings_path()).unwrap_or_default();
        let get = |k: &str| {
            text.lines().find_map(|l| {
                let (a, b) = l.split_once('=')?;
                (a.trim() == k).then(|| b.trim().to_string())
            })
        };
        let filter = get("ray_filter")
            .and_then(|v| u32::from_str_radix(v.trim_start_matches("0x"), 16).ok())
            .unwrap_or(DEFAULT_RAY_FILTER);
        Settings {
            enabled: get("enabled").map_or(true, |v| v != "0" && v != "false"),
            ray_filter: filter,
            body_scale: get("scale").map_or(true, |v| !v.eq_ignore_ascii_case("halo")),
        }
    })
}

// ---------------------------------------------------------------------------- the step

/// The world as the controller sees it.
pub trait World {
    /// First hit of a ray from `from` along `delta` (the full travel), if any.
    fn cast(&self, from: V3, delta: V3) -> Option<V3>;
}

/// Halo 2 movement numbers in Elden Ring units (m, m/s, m/s^2) and the body's size.
#[derive(Clone, Copy, Debug)]
pub struct Params {
    pub run_forward: f32,
    pub run_backward: f32,
    pub run_sideways: f32,
    pub run_accel: f32,
    pub crouch_forward: f32,
    pub crouch_backward: f32,
    pub crouch_sideways: f32,
    pub crouch_accel: f32,
    pub air_accel: f32,
    pub jump_velocity: f32,
    pub gravity: f32,
    pub height: f32,
    pub crouch_height: f32,
    pub radius: f32,
    pub crouch_time: f32,
    /// Cosine of the steepest walkable slope.
    pub max_slope_cos: f32,
    pub hard_landing: f32,
    pub max_hard_landing: f32,
}

impl Params {
    /// Halo 2's numbers with the body sized like the Elden Ring character (so it fits the game's
    /// doorways and tunnels; Chief is 2.2 m tall).
    pub fn from_halo(m: &crate::h2data::Movement, er_height: f32, er_radius: f32) -> Params {
        let height = if er_height > 0.8 && er_height < 3.0 { er_height } else { 1.75 };
        let radius = if er_radius > 0.1 && er_radius < 1.0 { er_radius } else { 0.35 };
        let ratio = if m.height_standing > 0.0 { m.height_crouching / m.height_standing } else { 0.69 };
        Params {
            run_forward: m.run_forward,
            run_backward: m.run_backward,
            run_sideways: m.run_sideways,
            run_accel: m.run_accel,
            crouch_forward: m.crouch_forward,
            crouch_backward: m.crouch_backward,
            crouch_sideways: m.crouch_sideways,
            crouch_accel: m.crouch_accel,
            air_accel: m.air_accel,
            jump_velocity: m.jump_velocity,
            gravity: m.gravity,
            height,
            crouch_height: height * ratio,
            radius,
            crouch_time: if m.crouch_transition > 0.01 { m.crouch_transition } else { 0.2 },
            max_slope_cos: m.max_slope.to_radians().cos(),
            hard_landing: m.hard_landing_velocity,
            max_hard_landing: m.max_hard_landing_velocity,
        }
    }
}

impl Params {
    /// Every speed, acceleration, jump and gravity times `k`: the same timing (airtime, time to full
    /// speed) and proportions at another size.
    pub fn scaled(mut self, k: f32) -> Params {
        for v in [
            &mut self.run_forward,
            &mut self.run_backward,
            &mut self.run_sideways,
            &mut self.run_accel,
            &mut self.crouch_forward,
            &mut self.crouch_backward,
            &mut self.crouch_sideways,
            &mut self.crouch_accel,
            &mut self.air_accel,
            &mut self.jump_velocity,
            &mut self.gravity,
            &mut self.hard_landing,
            &mut self.max_hard_landing,
        ] {
            *v *= k;
        }
        self
    }
}

/// The character's standing eye height (m), measured while standing (Elden Ring's is about 1.55).
static EYE_HEIGHT_BITS: AtomicU32 = AtomicU32::new(0);

/// Halo 2's size factor now (1 without movement data).
pub fn size_factor() -> f32 {
    crate::h2data::movement().map_or(1.0, body_scale)
}

/// Halo 2's size factor: the character's eye height over Chief's camera height (0.62 wu = 1.89 m).
fn body_scale(m: &crate::h2data::Movement) -> f32 {
    if !settings().body_scale {
        return 1.0;
    }
    let eye = match EYE_HEIGHT_BITS.load(Ordering::Relaxed) {
        0 => 1.55,
        b => f32::from_bits(b),
    };
    let chief = if m.camera_standing > 0.5 { m.camera_standing } else { 1.89 };
    (eye / chief).clamp(0.6, 1.0)
}

/// Stick and buttons for one step. `forward` / `right` in -1..1 (stick), `jump` this step.
#[derive(Clone, Copy, Debug, Default)]
pub struct Controls {
    pub forward: f32,
    pub right: f32,
    pub jump: bool,
    pub crouch: bool,
    /// The energy sword's lunge: this horizontal velocity, regardless of the stick (no jumping).
    pub lunge: Option<V3>,
    /// Riding a grav lift (gravlift.rs): this upward speed instead of gravity.
    pub lift: Option<f32>,
    /// A jet pack's upward acceleration (m/s^2, against gravity; abilities.rs) and its top climb speed.
    pub thrust: Option<(f32, f32)>,
}

/// The controlled body: feet position, velocity, ground contact, crouch amount (0..1).
#[derive(Clone, Copy, Debug)]
pub struct Body {
    pub pos: V3,
    pub vel: V3,
    pub on_ground: bool,
    pub crouch: f32,
    /// How long the ground under the feet has read too steep (s); STEEP_GRACE_SECS before sliding.
    pub steep_for: f32,
    /// How long a slide down a too-steep surface has gone nowhere (s; wedged in a crease).
    pub wedged_for: f32,
}

impl Body {
    pub fn at(pos: V3) -> Body {
        Body { pos, vel: [0.0; 3], on_ground: false, crouch: 0.0, steep_for: 0.0, wedged_for: 0.0 }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct StepResult {
    /// Downward speed at touchdown (m/s).
    pub landed: Option<f32>,
    /// The ground went too steep to stand on: its slope (degrees), the slide starting.
    pub slid: Option<f32>,
    pub jumped: bool,
    /// Ran into a wall this step.
    pub blocked: bool,
}

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn scale(a: V3, k: f32) -> V3 {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn len_h(a: V3) -> f32 {
    (a[0] * a[0] + a[2] * a[2]).sqrt()
}
fn norm(a: V3) -> Option<V3> {
    let l = dot(a, a).sqrt();
    (l > 1e-6).then(|| scale(a, 1.0 / l))
}
/// Horizontal unit vector.
fn flat(a: V3) -> Option<V3> {
    norm([a[0], 0.0, a[2]])
}
/// Rotates a horizontal direction about the vertical axis.
fn turn(d: V3, angle: f32) -> V3 {
    let (s, c) = angle.sin_cos();
    [d[0] * c - d[2] * s, 0.0, d[0] * s + d[2] * c]
}

/// How far either side of the feet the ground is sampled for its slope (m). Wide enough that a
/// stair edge between two samples reads as the stairs' slope, not a cliff: at 0.15 m a 0.2 m step
/// measured 53 degrees, too steep to stand on, and Chief slid and floated on stairs and bumps.
const SLOPE_SPAN: f32 = 0.3;
/// Where SLOPE_SPAN reads steeper than about 35 degrees, the slope is also read this far either
/// side and the gentler reading stands: Leyndell's Erdtree branches are 25-35 degrees (the game's
/// own reading) but their deep bark grooves read up to 52 at 0.3 m, so Chief slid off them (user,
/// 2026-11-08: "the branches in the capital, i found it was difficult to climb up because i would
/// just slide"). A real slope is steep at both widths.
const SLOPE_SPAN_WIDE: f32 = 0.6;
const SLOPE_RECHECK_TAN2: f32 = 0.49;
/// Ground that reads too steep only this briefly is still stood on (a knot in the bark, a stone).
const STEEP_GRACE_SECS: f32 = 0.12;
/// Fastest slide down a too-steep surface, in run speeds. Unlimited, a long slide off a Leyndell
/// branch reached 47 m/s and threw Chief out over the edge of the city, under the map (2026-11-08).
const MAX_SLIDE_RUNS: f32 = 1.5;
/// In the air, horizontal speed above this many run speeds bleeds away (nothing in Halo's
/// movement goes faster: jumps, grav lifts and the sword lunge stay under it).
const MAX_AIR_RUNS: f32 = 2.0;
const AIR_EXCESS_DECAY: f32 = 3.0;
/// A slide down a too-steep surface that hasn't got anywhere for this long is standing (wedged
/// in a crease between two steep faces: no jump at all before).
const WEDGED_SECS: f32 = 0.25;

/// Ground under a point: (height, surface normal). Casts from `top` straight down by `depth`,
/// plus four neighbours for the slope. Along each axis the slope is the gentler of the two sides:
/// a real slope is steep on both, while a ledge, a curb or a stair edge is steep on one side only
/// and Chief stands there (both-sides averages read edges as cliffs: "too steep", no jumping;
/// user, 2026-10-24: "sometimes it clips in the ground a tad bit and prevents me from jumping high").
fn ground(w: &dyn World, x: f32, z: f32, top: f32, depth: f32) -> Option<(f32, V3)> {
    let down = [0.0, -depth, 0.0];
    let c = w.cast([x, top, z], down)?;
    let slopes = |d: f32| {
        // Each side sample looks 2 spans further up and down than the centre: on ground steeper
        // than about 56 degrees both 0.3 m samples used to miss it, which read as flat (Chief
        // could stand on, even walk up, near-cliffs).
        let reach = [0.0, -(depth + 4.0 * d), 0.0];
        let h = |dx: f32, dz: f32| w.cast([x + dx, top + 2.0 * d, z + dz], reach).map(|p| p[1]);
        let slope = |plus: Option<f32>, minus: Option<f32>| {
            let up = plus.map(|p| (p - c[1]) / d);
            let down = minus.map(|m| (c[1] - m) / d);
            match (up, down) {
                // Same direction on both sides: a slope, as gentle as its gentler side.
                (Some(a), Some(b)) if a * b > 0.0 => a.abs().min(b.abs()).copysign(a),
                // A peak, a dip or an edge: flat enough to stand on.
                (Some(_), Some(_)) => 0.0,
                // A side that drops away (a ledge): the other side's slope.
                (Some(a), None) | (None, Some(a)) => a,
                (None, None) => 0.0,
            }
        };
        (slope(h(d, 0.0), h(-d, 0.0)), slope(h(0.0, d), h(0.0, -d)))
    };
    let (mut sx, mut sz) = slopes(SLOPE_SPAN);
    if sx * sx + sz * sz > SLOPE_RECHECK_TAN2 {
        let (wx, wz) = slopes(SLOPE_SPAN_WIDE);
        if wx * wx + wz * wz < sx * sx + sz * sz {
            (sx, sz) = (wx, wz);
        }
    }
    let n = norm([-sx, 1.0, -sz]).unwrap_or([0.0, 1.0, 0.0]);
    Some((c[1], n))
}

/// Caps the horizontal speed a slide has added: no faster than `cap`, or than before the slide.
fn cap_slide(b: &mut Body, before: f32, cap: f32) {
    let h = len_h(b.vel);
    let limit = cap.max(before);
    if h > limit {
        let k = limit / h;
        b.vel[0] *= k;
        b.vel[2] *= k;
    }
}

/// Horizontal normal of the wall hit by a ray from `o` along `dir`: two more rays a little to
/// either side give the wall's direction.
fn wall_normal(w: &dyn World, o: V3, dir: V3, reach: f32, hit: V3) -> V3 {
    let back = scale(dir, -1.0);
    let probe = |a: f32| w.cast(o, scale(turn(dir, a), reach));
    let pts: Vec<V3> = [probe(0.2), probe(-0.2)].into_iter().flatten().collect();
    let tangent = match pts.as_slice() {
        [a, b] => sub(*a, *b),
        [a] => sub(*a, hit),
        _ => return back,
    };
    let Some(t) = flat(tangent) else { return back };
    let n = [t[2], 0.0, -t[0]];
    if dot(n, dir) > 0.0 {
        scale(n, -1.0)
    } else {
        n
    }
}

/// Moves horizontally by `delta`, sliding along walls. Probes at knee (above a step), waist and
/// head height. Returns the new feet position and the last wall normal hit.
fn slide(w: &dyn World, mut pos: V3, mut delta: V3, height: f32, radius: f32) -> (V3, Option<V3>) {
    let mut wall = None;
    let heights = [STEP_HEIGHT + 0.05, height * 0.55, (height - 0.12).max(STEP_HEIGHT + 0.1)];
    for _ in 0..3 {
        let len = len_h(delta);
        if len < 1e-5 {
            break;
        }
        let dir = scale([delta[0], 0.0, delta[2]], 1.0 / len);
        let reach = len + radius + SKIN;
        let mut best: Option<(f32, V3, V3)> = None;
        for h in heights {
            let o = [pos[0], pos[1] + h, pos[2]];
            if let Some(hit) = w.cast(o, scale(dir, reach)) {
                let d = len_h(sub(hit, o));
                if best.map_or(true, |b| d < b.0) {
                    best = Some((d, o, hit));
                }
            }
        }
        let Some((d, o, hit)) = best else {
            pos = add(pos, [delta[0], 0.0, delta[2]]);
            break;
        };
        // Keep the body's radius from the wall itself (not along the ray: at a slant that's closer).
        let n = wall_normal(w, o, dir, reach, hit);
        wall = Some(n);
        let facing = (-dot(dir, n)).max(0.05);
        let gap = d * facing;
        let allowed = ((gap - radius - SKIN) / facing).clamp(0.0, len);
        pos = add(pos, scale(dir, allowed));
        let rest = scale(dir, len - allowed);
        let into = dot(rest, n);
        delta = if into < 0.0 { sub(rest, scale(n, into)) } else { rest };
        // Nudge out of the wall if we started too close.
        if gap < radius {
            pos = add(pos, scale(n, (radius - gap).min(0.05)));
        }
    }
    // Clearance: short rays all around at knee and chest height push the body back out to its
    // radius (sliding nearly parallel to a wall, the rays ahead are too short to see it).
    for h in [STEP_HEIGHT + 0.05, height * 0.6] {
        for i in 0..8 {
            let a = i as f32 * std::f32::consts::FRAC_PI_4;
            let dir = [a.cos(), 0.0, a.sin()];
            let o = [pos[0], pos[1] + h, pos[2]];
            if let Some(hit) = w.cast(o, scale(dir, radius + SKIN)) {
                let g = len_h(sub(hit, o));
                if g < radius {
                    pos = sub(pos, scale(dir, radius - g));
                    wall = wall.or(Some(scale(dir, -1.0)));
                }
            }
        }
    }
    (pos, wall)
}

/// One step of Halo 2 ground and air movement. `fwd` / `right`: the camera's horizontal axes.
pub fn step(b: &mut Body, c: &Controls, fwd: V3, right: V3, p: &Params, dt: f32, w: &dyn World) -> StepResult {
    let mut out = StepResult::default();
    if dt <= 0.0 {
        return out;
    }
    let fwd = flat(fwd).unwrap_or([0.0, 0.0, 1.0]);
    let right = flat(right).unwrap_or([fwd[2], 0.0, -fwd[0]]);

    // Crouch (held), unless there's no room to stand up.
    let want = if c.crouch { 1.0 } else { 0.0 };
    let rate = dt / p.crouch_time.max(0.01);
    if want < b.crouch {
        let head_room = w.cast(add(b.pos, [0.0, p.crouch_height, 0.0]), [0.0, p.height - p.crouch_height, 0.0]);
        if head_room.is_none() {
            b.crouch = (b.crouch - rate).max(0.0);
        }
    } else {
        b.crouch = (b.crouch + rate).min(want.max(b.crouch));
    }
    let height = p.height + (p.crouch_height - p.height) * b.crouch;
    let crouched = b.crouch > 0.5;

    // Desired velocity: Halo's forward / backward / sideways speeds, blended on an ellipse.
    let (vf, vb, vs, accel) = if crouched {
        (p.crouch_forward, p.crouch_backward, p.crouch_sideways, p.crouch_accel)
    } else {
        (p.run_forward, p.run_backward, p.run_sideways, p.run_accel)
    };
    let (mut f, mut r) = (c.forward, c.right);
    let m = (f * f + r * r).sqrt();
    if m > 1.0 {
        f /= m;
        r /= m;
    }
    let mag = m.min(1.0);
    let desired = if mag > 1e-3 {
        let (uf, ur) = (f / mag, r / mag);
        let along = if uf >= 0.0 { vf } else { vb };
        let limit = 1.0 / ((uf / along.max(0.01)).powi(2) + (ur / vs.max(0.01)).powi(2)).sqrt();
        add(scale(fwd, uf * limit * mag), scale(right, ur * limit * mag))
    } else {
        [0.0; 3]
    };

    let mut hv = [b.vel[0], 0.0, b.vel[2]];
    let a = if b.on_ground { accel } else if mag > 0.05 { p.air_accel } else { 0.0 };
    let dv = sub([desired[0], 0.0, desired[2]], hv);
    let dvl = len_h(dv);
    if dvl > 1e-6 {
        hv = add(hv, scale(dv, (a * dt / dvl).min(1.0)));
    }
    if let Some(l) = c.lunge {
        hv = [l[0], 0.0, l[2]];
    }
    b.vel[0] = hv[0];
    b.vel[2] = hv[2];

    if c.lift.is_some() {
        b.on_ground = false;
    }
    // A jet pack lifts off the ground once its push beats gravity.
    if let Some((a, _)) = c.thrust {
        if b.on_ground && a > p.gravity {
            b.on_ground = false;
            b.vel[1] = b.vel[1].max(0.5);
        }
    }
    if b.on_ground && c.jump && !crouched && c.lunge.is_none() {
        b.vel[1] = p.jump_velocity;
        b.on_ground = false;
        out.jumped = true;
    }

    // Horizontal move with collision.
    let (pos, wall) = slide(w, b.pos, [hv[0] * dt, 0.0, hv[2] * dt], height, p.radius);
    b.pos = pos;
    if let Some(n) = wall {
        out.blocked = true;
        let into = dot([b.vel[0], 0.0, b.vel[2]], n);
        if into < 0.0 {
            b.vel[0] -= n[0] * into;
            b.vel[2] -= n[2] * into;
        }
    }

    // Vertical: follow the ground, or fly and fall.
    let slide_cap = p.run_forward * MAX_SLIDE_RUNS;
    if b.on_ground {
        match ground(w, b.pos[0], b.pos[2], b.pos[1] + STEP_HEIGHT, STEP_HEIGHT + GROUND_SNAP) {
            Some((y, n)) if n[1] >= p.max_slope_cos => {
                b.pos[1] = y;
                b.vel[1] = 0.0;
                b.steep_for = 0.0;
            }
            // Too steep only for a moment (a knot, a groove): still stood on.
            Some((y, _)) if b.steep_for + dt < STEEP_GRACE_SECS => {
                b.steep_for += dt;
                b.pos[1] = y;
                b.vel[1] = 0.0;
            }
            Some((_, n)) => {
                // Too steep to stand on: slide off it.
                b.on_ground = false;
                out.slid = Some(n[1].clamp(-1.0, 1.0).acos().to_degrees());
                let before = len_h(b.vel);
                b.vel[0] += n[0] * p.gravity * dt;
                b.vel[2] += n[2] * p.gravity * dt;
                cap_slide(b, before, slide_cap);
            }
            None => {
                // Walked off a ledge.
                b.on_ground = false;
                b.vel[1] = b.vel[1].min(0.0);
            }
        }
    }
    if !b.on_ground && c.lift.is_none() && c.lunge.is_none() {
        // Nothing in Halo's movement flies faster than this: more bleeds away.
        let h = len_h(b.vel);
        let limit = p.run_forward * MAX_AIR_RUNS;
        if h > limit {
            let k = (limit + (h - limit) * (-AIR_EXCESS_DECAY * dt).exp()) / h;
            b.vel[0] *= k;
            b.vel[2] *= k;
        }
    }
    if !b.on_ground {
        match c.lift {
            // A grav lift: up at its speed (eased, so stepping in isn't a jolt).
            Some(v) => b.vel[1] += (v - b.vel[1]) * (dt * 6.0).min(1.0),
            None => b.vel[1] -= p.gravity * dt,
        }
        if let Some((a, top)) = c.thrust {
            if c.lift.is_none() && b.vel[1] < top {
                b.vel[1] = (b.vel[1] + a * dt).min(top.max(b.vel[1]));
            }
        }
        let dy = b.vel[1] * dt;
        if dy > 0.0 {
            let head = [b.pos[0], b.pos[1] + height - 0.1, b.pos[2]];
            match w.cast(head, [0.0, dy + 0.1 + SKIN, 0.0]) {
                Some(hit) => {
                    b.pos[1] = (hit[1] - height - SKIN).max(b.pos[1]);
                    b.vel[1] = 0.0;
                }
                None => b.pos[1] += dy,
            }
        } else {
            // Landing: ground between a step above the feet and where they'll be.
            match ground(w, b.pos[0], b.pos[2], b.pos[1] + STEP_HEIGHT, STEP_HEIGHT - dy + 0.02) {
                Some((y, n)) if n[1] >= p.max_slope_cos && y >= b.pos[1] + dy - 0.02 => {
                    out.landed = Some(-b.vel[1]);
                    b.pos[1] = y;
                    b.vel[1] = 0.0;
                    b.on_ground = true;
                    b.steep_for = 0.0;
                    b.wedged_for = 0.0;
                }
                // Too steep to stand on: slide down it on its surface (it used to sink Chief into it).
                Some((y, n)) if y >= b.pos[1] + dy - 0.02 => {
                    b.pos[1] = y;
                    let into = b.vel[1].min(0.0);
                    b.vel[1] = 0.0;
                    // The fall turns into speed down the slope (up to the slide's top speed).
                    let before = len_h(b.vel);
                    if let Some(downhill) = flat([n[0], 0.0, n[2]]) {
                        let k = -into * (1.0 - n[1] * n[1]).sqrt();
                        b.vel[0] += downhill[0] * k;
                        b.vel[2] += downhill[2] * k;
                    }
                    cap_slide(b, before, slide_cap);
                    // Going nowhere (wedged between steep faces): standing, so he can jump out.
                    if len_h(b.vel) < 1.0 {
                        b.wedged_for += dt;
                        if b.wedged_for >= WEDGED_SECS {
                            b.on_ground = true;
                            b.steep_for = 0.0;
                            b.wedged_for = 0.0;
                        }
                    } else {
                        b.wedged_for = 0.0;
                    }
                }
                _ => {
                    b.pos[1] += dy;
                    b.wedged_for = 0.0;
                }
            }
        }
    }
    out
}

/// In the air while the game says Chief stands on something this long: riding a moving floor (a
/// lift), not falling.
const RIDE_SECS: f32 = 0.3;

/// Halo 2's hard landing: harmless below `hard_landing`, lethal at `max_hard_landing`, a share of
/// full vitality (shield + body, 0..1) in between.
pub fn landing_damage(speed: f32, p: &Params) -> f32 {
    if speed < p.hard_landing {
        0.0
    } else if speed >= p.max_hard_landing {
        1.0
    } else {
        (speed - p.hard_landing) / (p.max_hard_landing - p.hard_landing).max(0.1)
    }
}

// ---------------------------------------------------------------------------- the game side

/// True while the controller drives (the input hook then hides the stick, A and L3 from the game).
static DRIVING: AtomicBool = AtomicBool::new(false);
/// The stick stays hidden from the game while it finishes a move of its own (GAME_MOVE_MASK_SECS).
static MASK_STICK: AtomicBool = AtomicBool::new(false);

/// The energy sword lunge's target (feet), set by combat each frame while Chief dashes at it.
static LUNGE: Mutex<Option<V3>> = Mutex::new(None);
/// Halo 2's lunge speed at Chief's size (m/s; it covers the 5 m lunge range in about 0.35 s).
const LUNGE_SPEED: f32 = 14.0;

pub fn set_lunge(target: Option<V3>) {
    if let Ok(mut l) = LUNGE.lock() {
        *l = target;
    }
}

/// Blast pushes waiting for the next step (combat.rs: Chief's own grenades and rockets).
static PUSH: Mutex<Option<V3>> = Mutex::new(None);

/// Chief stands on the ground (abilities.rs: Reach's Evade, Sprint, Armor Lock and Drop Shield can't
/// start in the air).
static ON_GROUND: AtomicBool = AtomicBool::new(true);
pub fn on_ground() -> bool {
    ON_GROUND.load(Ordering::Relaxed)
}

/// Armor abilities' movement (abilities.rs, stage 2; Halo's tags in docs/armor_abilities):
/// - Sprint (Reach): forward speed x SPRINT_SCALE while held and moving forward.
/// - Evade (Reach "dive_*"), Thruster Pack (Halo 4 "thruster_*", Speed Multiplier 0.7 of a dash):
///   a burst in the stick's direction (forward when it's centred), for the use's length; Evade only
///   on the ground, the Thruster in the air too (it holds Chief level while it lasts).
/// - Jet Packs: thrust against gravity, ramping to full over Halo's Thrust Attack Time (2.5 s),
///   stronger while falling (Negative Velocity Acceleration Scale: Reach 1.9, Halo 4 1.45), with
///   more air steering.
const SPRINT_SCALE: f32 = 1.55;
/// Sprint is speeding Chief up this frame (held, pushing forward, not crouched): the viewmodel's
/// sprint animations follow it.
static SPRINTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn sprinting() -> bool {
    SPRINTING.load(std::sync::atomic::Ordering::Relaxed)
}
/// A dash's speed in runs (Halo 2 run speeds, scaled to your size like every other speed). User 11-27: "shorten
/// them to about 4-5 m": Evade 1.35 runs x 0.6 s, Thruster 1.6 x 0.5 s (~4.5 m each; were ~8.8 / ~8).
const EVADE_RUNS: f32 = 1.35;
const THRUSTER_RUNS: f32 = 1.6;
/// A jet pack at full thrust: this many g (just over 1: a slow climb, as Halo's).
const JET_G: f32 = 1.3;
const JET_RAMP_SECS: f32 = 2.5;
/// A jet pack's push starts at this share of full.
const JET_START: f32 = 0.85;
/// Top climb speed, in runs.
const JET_TOP_RUNS: f32 = 0.9;
const JET_AIR_STEER: f32 = 3.0;
/// The dash under way: the use it belongs to, its velocity, and whether it is the Thruster's.
static DASH: Mutex<Option<(u64, V3, bool)>> = Mutex::new(None);

/// A blast throws Chief: `v` (m/s at Chief's full size, Halo's "instantaneous acceleration" with its
/// falloff) is added to his velocity at the next step, scaled to your size like every other speed,
/// and lifts him off the ground when it points up. Grenade and rocket jumps (user, 2026-11-11: "can
/// we also add halos physics? where grande jumps and rocket jumps are possible?").
pub fn push(v: V3) {
    if let Ok(mut p) = PUSH.lock() {
        *p = Some(add(p.unwrap_or([0.0; 3]), v));
    }
}

fn take_push() -> Option<V3> {
    PUSH.try_lock().ok().and_then(|mut p| p.take())
}

/// No moving or jumping at all (EVENT_HOLD_SECS into a fog wall's walk-through).
static HOLD_STILL: AtomicBool = AtomicBool::new(false);
/// Chief is at a grace (its event animations a000_068xxx: 68010 / 68020 sitting down and resting,
/// 68012 / 68023 getting up; 682xx while Melina talks to him there). The world models (the terminal)
/// stay drawn over the grace menu (user, 2026-11-11: "when 'resting' at a grace the terminal
/// disappears and reappears after leaving").
static RESTING: AtomicBool = AtomicBool::new(false);
pub fn resting_at_grace() -> bool {
    RESTING.load(Ordering::Relaxed)
}
const GRACE_REST_ANIMS: std::ops::Range<i32> = 68000..69000;
/// The character's animation this frame (restmenu.rs tells resting from Melina's visits).
static CURRENT_ANIM: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
pub fn current_anim_id() -> i32 {
    CURRENT_ANIM.load(Ordering::Relaxed)
}

/// The input hook hides the left stick, A and L3 from the game too.
pub fn hold_still() -> bool {
    HOLD_STILL.load(Ordering::Relaxed)
}

/// The input hook hides the left stick from the game.
pub fn hide_stick() -> bool {
    DRIVING.load(Ordering::Relaxed) || MASK_STICK.load(Ordering::Relaxed)
}
/// Crouch amount for the camera, 0..1 (f32 bits), and how far crouching lowers it (m).
static CROUCH: AtomicU32 = AtomicU32::new(0);

/// Elden Ring's own crouch is a toggle on L3. A press that reached the game while it had Chief (a
/// stagger, a door, a pickup) left its character crouched under him: the first-person camera rides
/// its head, so the view sank to knee height with Chief's body through the floor, and Halo's jump,
/// sized by that eye height, came out short (user, 2026-11-08: "sometimes chief clips into the
/// floor and has a restricted jump until you crouch repeatedly to get unstuck"). L3 never reaches
/// the game now (input.rs); a crouch found anyway is undone with one press of the mod's own.
static GAME_CROUCH_PRESS: Mutex<Option<Instant>> = Mutex::new(None);
/// How long the mod's L3 press is held for the game.
const GAME_CROUCH_PRESS_SECS: f32 = 0.12;
/// The eye this far below its standing height (on the ground, Halo's crouch off) for this long is
/// Elden Ring's crouch.
const GAME_CROUCH_EYE: f32 = 0.8;
const GAME_CROUCH_SECS: f32 = 0.4;
/// Between presses (standing up takes the game a moment), and at most this many in a row.
const GAME_CROUCH_RETRY_SECS: f32 = 1.5;
const GAME_CROUCH_MAX_PRESSES: u32 = 3;

/// The mod's L3 press for the game (to stand its character back up): Some(true) while held,
/// Some(false) for a moment after (the release), None otherwise.
pub fn game_crouch_press() -> Option<bool> {
    let until = GAME_CROUCH_PRESS.try_lock().ok().and_then(|p| *p)?;
    let now = Instant::now();
    if now < until {
        Some(true)
    } else if now < until + std::time::Duration::from_millis(150) {
        Some(false)
    } else {
        None
    }
}

fn start_game_crouch_press() {
    if let Ok(mut p) = GAME_CROUCH_PRESS.lock() {
        *p = Some(Instant::now() + std::time::Duration::from_secs_f32(GAME_CROUCH_PRESS_SECS));
    }
}

/// The standing eye height learned so far (m; Elden Ring's default body until measured).
fn standing_eye() -> f32 {
    match EYE_HEIGHT_BITS.load(Ordering::Relaxed) {
        0 => 1.55,
        b => f32::from_bits(b),
    }
}

/// Test hook "erl3 [hold]": one L3 press for the game (puts its character into its own crouch);
/// with "hold" the mod leaves that crouch alone for 8 s (to look at it).
static GAME_CROUCH_FIX_OFF: Mutex<Option<Instant>> = Mutex::new(None);

pub fn test_game_crouch(hold: bool) {
    log(&format!("MOVE TEST: pressing Elden Ring's crouch (L3) once{}", if hold { "; left alone for 8 s" } else { "" }));
    if hold {
        if let Ok(mut f) = GAME_CROUCH_FIX_OFF.lock() {
            *f = Some(Instant::now() + std::time::Duration::from_secs(8));
        }
    }
    start_game_crouch_press();
}

fn game_crouch_fix_off() -> bool {
    GAME_CROUCH_FIX_OFF.try_lock().ok().and_then(|f| *f).is_some_and(|t| Instant::now() < t)
}

/// Test hook "skyfall": Chief 600 m up in the air, falling (the void-fall death).
static SKYFALL: AtomicBool = AtomicBool::new(false);

pub fn test_skyfall() {
    log("MOVE TEST: skyfall: Chief goes 600 m up");
    SKYFALL.store(true, Ordering::Relaxed);
}

/// Test hook "diag [on|off]": the heights and the game's own slope readings, once or every 0.25 s
/// (logged by the movement tick).
static DIAG: AtomicU32 = AtomicU32::new(0);
static DIAG_LAST: Mutex<Option<Instant>> = Mutex::new(None);

pub fn request_diag(mode: &str) {
    DIAG.store(
        match mode {
            "on" => 2,
            "off" => 0,
            _ => 1,
        },
        Ordering::Relaxed,
    );
}

fn diag_due() -> bool {
    match DIAG.load(Ordering::Relaxed) {
        0 => false,
        1 => {
            DIAG.store(0, Ordering::Relaxed);
            true
        }
        _ => {
            let Ok(mut last) = DIAG_LAST.try_lock() else { return false };
            let now = Instant::now();
            if last.is_some_and(|t| now.duration_since(t).as_secs_f32() < 0.25) {
                return false;
            }
            *last = Some(now);
            true
        }
    }
}

fn diag(player: &eldenring::cs::PlayerIns, body: Option<Body>) {
    let phys = &player.chr_ins.modules.physics;
    // Halo's own reading of the ground here: its slope (degrees).
    let halo_slope = body.and_then(|b| {
        let w = GameWorld { filter: settings().ray_filter, fallback: game_stands(phys) };
        ground(&w, b.pos[0], b.pos[2], b.pos[1] + STEP_HEIGHT, STEP_HEIGHT + GROUND_SNAP + 0.5)
            .map(|(_, n)| n[1].clamp(-1.0, 1.0).acos().to_degrees())
    });
    let (anim, _, _) = current_anim(player);
    let eye = crate::combat::camera_snap().map(|c| c.eye[1] - c.feet[1]);
    let si = &phys.slide_info;
    // The game's own action layer (does an L3 press arrive; is crouch allowed now).
    let ar = &*player.chr_ins.modules.action_request;
    // The bytes after the slide info (its limits are somewhere near; logged as floats).
    let after = unsafe {
        let base = (si as *const eldenring::cs::ChrPhysicsSlideInfo as *const u8).add(std::mem::size_of::<eldenring::cs::ChrPhysicsSlideInfo>());
        (0..12).map(|i| (base as *const f32).add(i).read_unaligned()).collect::<Vec<f32>>()
    };
    log(&format!(
        "MOVE DIAG: anim {anim}; L3 held {} new {} blocked {} allowed {}; eye {} (standing {:.2}); ER capsule {:.2} x {:.2} (hit {:.2} x {:.2}); Halo body {}; Halo slope {}; game slope {:.1} deg (sliding {}, angle check {}, enabled {}), standing on ground {}, touching {}, slide vector ({:.2}, {:.2}, {:.2}); after slide info {:?}",
        ar.action_requests.l3(),
        ar.new_action_presses.l3(),
        ar.disabled_action_inputs.l3(),
        ar.possible_action_inputs.l3(),
        eye.map_or("?".into(), |e| format!("{e:.2}")),
        standing_eye(),
        phys.chr_hit_height,
        phys.chr_hit_radius,
        phys.hit_height,
        phys.hit_radius,
        body.map_or("none".into(), |b| format!(
            "on ground {} crouch {:.2} at ({:.2}, {:.2}, {:.2}) speed {:.2}",
            b.on_ground,
            b.crouch,
            b.pos[0],
            b.pos[1],
            b.pos[2],
            len_h(b.vel)
        )),
        halo_slope.map_or("?".into(), |a| format!("{a:.1} deg")),
        si.normal_angle_deg,
        si.is_sliding,
        si.enable_angle_check,
        si.enabled,
        phys.standing_on_solid_ground,
        phys.touching_solid_ground,
        si.slide_vector.0,
        si.slide_vector.1,
        si.slide_vector.2,
        after
    ));
}

pub fn driving() -> bool {
    DRIVING.load(Ordering::Relaxed)
}

/// Chief's legs stay hidden: riding Torrent, on a ladder, dead or loading.
static NO_LEGS: AtomicBool = AtomicBool::new(false);

pub fn legs_hidden() -> bool {
    NO_LEGS.load(Ordering::Relaxed)
}

/// Velocity, ground contact and crouch while the controller drives (for Chief's legs).
static LEGS: Mutex<Option<(V3, bool, f32)>> = Mutex::new(None);

pub fn legs_state() -> Option<(V3, bool, f32)> {
    if !driving() {
        return None;
    }
    *LEGS.try_lock().ok()?
}

/// How crouched Chief is (0 standing .. 1 crouched): sent to co-op partners (net.rs).
pub fn crouch_amount() -> f32 {
    f32::from_bits(CROUCH.load(Ordering::Relaxed)).clamp(0.0, 1.0)
}

/// How far the camera drops for the current crouch (Halo 2: camera 0.62 -> 0.45 of 0.725 tall).
pub fn crouch_camera_drop(eye_above_feet: f32) -> f32 {
    let k = f32::from_bits(CROUCH.load(Ordering::Relaxed));
    let ratio = crate::h2data::movement()
        .filter(|m| m.camera_standing > 0.0)
        .map_or(0.45 / 0.62, |m| m.camera_crouching / m.camera_standing);
    k * eye_above_feet.max(0.0) * (1.0 - ratio)
}

struct GameWorld {
    filter: u32,
    /// The game says Chief stands on something: floors the map filter misses count too.
    fallback: bool,
}

/// Floors only these filters see: Volcano Manor's hall, where the game stands its characters (and
/// says so: standing on solid ground, not falling) but the map filter 0x0200_0058 finds nothing, so
/// Chief walked through it into the void, twice at the same spot (user, 2026-11-10). Measured there:
/// these three hit the floor at the feet; 0x58, 0x10, 0x48, 0x50, 0xff and all-ones miss.
const FALLBACK_FILTERS: [u32; 3] = [0x0200_0018, 0x0200_0008, 0x0200_0040];

impl World for GameWorld {
    fn cast(&self, from: V3, delta: V3) -> Option<V3> {
        crate::combat::cast_filtered(self.filter, from, delta).or_else(|| {
            // Only looking down for a floor: these filters also see barriers the game lets characters
            // walk through, so as walls they shut a Volcano Manor hallway (user, 2026-11-10: "i can no
            // longer enter the hallway").
            let down = delta[1] < 0.0 && delta[0] * delta[0] + delta[2] * delta[2] < 0.01 * delta[1] * delta[1];
            if !self.fallback || !down {
                return None;
            }
            let hit = FALLBACK_FILTERS.iter().find_map(|&f| crate::combat::cast_filtered(f, from, delta).map(|h| (f, h)))?;
            if !FALLBACK_LOGGED.swap(true, Ordering::Relaxed) {
                log(&format!(
                    "MOVE: standing on a floor the map filter misses (filter {:#010x} finds it, and the game says Chief stands); using it",
                    hit.0
                ));
            }
            Some(hit.1)
        })
    }
}
static FALLBACK_LOGGED: AtomicBool = AtomicBool::new(false);

/// The game's own contact: Chief's character stands or touches the ground (last physics step).
fn game_stands(phys: &eldenring::cs::CSChrPhysicsModule) -> bool {
    (phys.standing_on_solid_ground || phys.is_touching_ground) && !phys.is_falling
}

/// Start with Halo movement driving: Elden Ring refuses its menu while it sees Chief falling (the
/// mod keeps the game's gravity off), so Start often did nothing (user, 2026-11-06: "the pause menu
/// wouldnt pop up", Alt+F4 to quit; the log: "Start did NOT open the game's menu"). When the menu
/// hasn't opened MENU_WAIT_SECS after a press, the game gets Chief ("pause menu") and Start is
/// pressed again for the player once he's out of the falling animations (twice at most).
struct MenuCall {
    since: Instant,
    replays: u8,
    replay_at: Option<Instant>,
}
static MENU_CALL: Mutex<Option<MenuCall>> = Mutex::new(None);
static START_REPLAY: AtomicBool = AtomicBool::new(false);
const MENU_WAIT_SECS: f32 = 0.15;
const MENU_GIVE_UP_SECS: f32 = 2.5;

/// Start went down in gameplay (input thread).
pub fn start_pressed() {
    if let Ok(mut m) = MENU_CALL.lock() {
        if m.is_none() {
            *m = Some(MenuCall { since: Instant::now(), replays: 0, replay_at: None });
        }
    }
}

/// Start pressed again for the player this frame (input.rs adds it to what the game sees).
pub fn start_replay() -> bool {
    START_REPLAY.load(Ordering::Relaxed)
}

fn menu_calling() -> bool {
    MENU_CALL.try_lock().is_ok_and(|m| m.as_ref().is_some_and(|c| c.since.elapsed().as_secs_f32() >= MENU_WAIT_SECS))
}

/// Game thread, each frame.
fn menu_tick(player: &eldenring::cs::PlayerIns) {
    let Ok(mut m) = MENU_CALL.try_lock() else { return };
    let Some(c) = m.as_mut() else {
        START_REPLAY.store(false, Ordering::Relaxed);
        return;
    };
    let waited = c.since.elapsed().as_secs_f32();
    let (anim, _, _) = current_anim(player);
    if !crate::input::in_gameplay() {
        if c.replays > 0 {
            log(&format!("MOVE: the game's menu opened {waited:.2} s after Start (pressed again {} time(s))", c.replays));
        }
        *m = None;
        START_REPLAY.store(false, Ordering::Relaxed);
        return;
    }
    if waited > MENU_GIVE_UP_SECS {
        log(&format!("MOVE: the game's menu still didn't open after Start (animation {anim})"));
        *m = None;
        START_REPLAY.store(false, Ordering::Relaxed);
        return;
    }
    if waited < MENU_WAIT_SECS {
        return;
    }
    if let Some(t) = c.replay_at {
        if t.elapsed().as_secs_f32() >= 0.15 {
            START_REPLAY.store(false, Ordering::Relaxed);
        }
        if t.elapsed().as_secs_f32() < 0.8 || c.replays >= 2 {
            return;
        }
    }
    // Out of the falling animations (a000_004xxx), or the game has had him a while.
    let landed = !(4000..5000).contains(&anim);
    if (landed && waited > MENU_WAIT_SECS + 0.1) || waited > 0.9 {
        c.replays += 1;
        c.replay_at = Some(Instant::now());
        START_REPLAY.store(true, Ordering::Relaxed);
        log(&format!("MOVE: Start pressed again for the game's menu ({waited:.2} s, animation {anim})"));
    }
}

/// Why the game drives this frame, if it does.
fn game_turn(player: &eldenring::cs::PlayerIns) -> Option<&'static str> {
    if !crate::input::in_gameplay() {
        return Some("menu");
    }
    if menu_calling() {
        return Some("pause menu");
    }
    // On a ladder before anything else: talk mode (after the Y that grabbed it) used to win here and
    // give the game the raw stick, which played one rung of Elden Ring's climb at the first push.
    if player.chr_ins.modules.ladder.state != eldenring::cs::LadderState::None {
        return Some("ladder");
    }
    // Calling the Warthog: the game has Chief so he can blow the whistle (warthog.rs).
    if crate::warthog::calling() {
        return Some("whistle");
    }
    // Getting on a ladder: the game walks Chief to it (from the top, Halo movement taking over then
    // walked him off the edge).
    if crate::ladder::grab_pending() {
        return Some("ladder");
    }
    // Interacting (fog walls, doors, levers, items): the game's walk-through animation moves the
    // character slowly, below the "game moved Chief" threshold, so hand over as soon as Y goes through.
    // Also for a few seconds after: the fog wall's walk-through starts with the character standing
    // still, and Halo movement taking over then pinned Chief in front of the wall (2026-10-24).
    if crate::input::interact_held() || crate::input::talk_mode() {
        return Some("interaction");
    }
    // The rest of the window can end early (tick: once the interaction's animation is over).
    if crate::input::interacted_within(INTERACTION_SECS) {
        return Some("interaction window");
    }
    let chr = &player.chr_ins;
    if chr.modules.data.hp <= 0 || chr.chr_flags1c5.death_flag() {
        return Some("dead");
    }
    if chr.modules.ladder.state != eldenring::cs::LadderState::None {
        return Some("ladder");
    }
    let ride = &chr.modules.ride;
    // Not when the flags are stale (warthog.rs: Chief isn't on Torrent).
    if (ride.is_mounted || ride.is_mounting) && !crate::warthog::ride_stuck() {
        return Some("Torrent");
    }
    None
}

struct Ctl {
    body: Option<Body>,
    /// Where we last put the character.
    last_written: Option<V3>,
    saved_gravity: Option<f32>,
    /// The game's turn: why, where the character was last frame, since when it stood still.
    game: Option<(&'static str, V3, Option<Instant>)>,
    last_tick: Option<Instant>,
    jump_seen: u32,
    jump_at: Option<Instant>,
    logged_params: bool,
    rebases: u32,
    /// When the game last took over because it moved the character itself.
    game_moved_at: Option<Instant>,
    interaction: Option<InteractAnim>,
    lunging: bool,
    /// Test teleport: Chief held here until the ground under it has loaded (since when; land on the
    /// highest surface).
    teleport_hold: Option<(V3, Instant, bool)>,
    /// Elden Ring's own crouch found on under Chief: since when, presses sent, the last press.
    game_crouch: Option<Instant>,
    game_crouch_presses: u32,
    game_crouch_pressed_at: Option<Instant>,
    /// Falling since (for the void-fall death), and whether that death has been dealt.
    falling_since: Option<Instant>,
    fall_killed: bool,
    /// Taken over from the game (load, respawn, its own move) at this time and still holding Chief
    /// where it put him until ground has loaded under him.
    ground_wait: Option<Instant>,
    /// When a slide start was last logged.
    slide_logged: Option<Instant>,
    /// When a lost-ground check was last logged.
    lost_logged: Option<Instant>,
    /// Seconds of this time in the air that the game itself said Chief stood on something: a lift's
    /// moving floor the mod's own casts lost (user, 2026-11-27: "i died for no reason": a lift ride down
    /// was scored as a 3.5 s fall and a 43.8 m/s landing). Such a "fall" neither hurts nor kills.
    game_stood_secs: f32,
}

/// The character's animations around an interaction: the one playing when it began, the first
/// other one after it (picking up, opening, walking through the fog), and whether that is over.
#[derive(Clone, Copy)]
struct InteractAnim {
    before: i32,
    during: Option<i32>,
    done: bool,
    walking_logged: bool,
    /// When an event animation (EVENT_ANIMS) started.
    event_at: Option<Instant>,
}

impl InteractAnim {
    fn new(anim: i32) -> InteractAnim {
        InteractAnim { before: anim, during: None, done: false, walking_logged: false, event_at: None }
    }
}

/// The player's walking and running animations (a000_02xxxx).
const LOCOMOTION_ANIMS: std::ops::Range<i32> = 20000..30000;
/// The game walking or turning the character to an action's spot (a000_028xxx: seen only after Y
/// at a ladder, 28999 / 28040 / 28030). Not "only walking": taking over there cancelled getting on
/// the ladder (user, 2026-10-31: "ladders glitch out").
const APPROACH_ANIMS: std::ops::Range<i32> = 28000..29000;
/// The player's event animations (a000_06xxxx): walking through a fog wall (seen 60060, 60200),
/// opening doors, pulling levers, sitting at a grace (68010). The game keeps the character for the
/// whole animation: Halo movement taking over halfway through a fog wall let Chief walk back out
/// and left the boss frozen (user, 2026-10-24).
const EVENT_ANIMS: std::ops::Range<i32> = 60000..70000;
/// From the start of an event animation, Chief can't move or jump at all for this long (user:
/// "can we have 2 seconds where you cannot move when entering a fog wall?").
const EVENT_HOLD_SECS: f32 = 2.0;
/// An event animation still playing after this long no longer holds the game's turn (safety).
const EVENT_MAX_SECS: f32 = 10.0;

/// The character's current animation: (id, play time, length).
fn current_anim(player: &eldenring::cs::PlayerIns) -> (i32, f32, f32) {
    let ta = &player.chr_ins.modules.time_act;
    let a = &ta.anim_queue[ta.read_idx as usize % ta.anim_queue.len()];
    (a.anim_id, a.play_time, a.anim_length)
}

/// After an interaction, Halo movement comes back as soon as the game's animation for it has
/// played out (an item pickup takes about a second), instead of after the whole INTERACTION_SECS:
/// the game walked Chief at Elden Ring's speed for the rest of it (user, 2026-10-24: "randomly
/// slowed down"). Without an animation seen, the full window stands (fog walls: the walk-through
/// starts with the character standing still).
fn interaction_over(ia: &mut InteractAnim, anim: i32) -> bool {
    // The game walking the character (the stick goes to it during the interaction) is no
    // interaction: Halo movement takes over. Seen: 20100 while Elden Ring walked Chief off.
    // Only while it walks: a walk-through that starts a moment later still keeps the game's turn.
    if LOCOMOTION_ANIMS.contains(&anim) && !APPROACH_ANIMS.contains(&anim) {
        if !ia.walking_logged {
            ia.walking_logged = true;
            log(&format!("MOVE: the game is only walking the character (animation {anim}); Halo movement back"));
        }
        return true;
    }
    match ia.during {
        None if anim != ia.before => {
            ia.during = Some(anim);
            log(&format!("MOVE: interaction animation {anim} (was {})", ia.before));
        }
        // Back to what played before. (Not the event module's idle_anim_id: it switches to the
        // interaction's own animation, which ended every interaction at once.)
        Some(_) if !ia.done && anim == ia.before => {
            ia.done = true;
            log(&format!("MOVE: interaction animation over (now {anim})"));
        }
        _ => {}
    }
    ia.done
}

static CTL: Mutex<Ctl> = Mutex::new(Ctl {
    body: None,
    last_written: None,
    saved_gravity: None,
    game: Some(("start", [0.0; 3], None)),
    last_tick: None,
    jump_seen: 0,
    jump_at: None,
    logged_params: false,
    rebases: 0,
    game_moved_at: None,
    interaction: None,
    lunging: false,
    teleport_hold: None,
    game_crouch: None,
    game_crouch_presses: 0,
    game_crouch_pressed_at: None,
    falling_since: None,
    fall_killed: false,
    ground_wait: None,
    slide_logged: None,
    lost_logged: None,
    game_stood_secs: 0.0,
});

fn hand_to_game(ctl: &mut Ctl, phys: &mut eldenring::cs::CSChrPhysicsModule, why: &'static str, pos: V3) {
    if let Some(g) = ctl.saved_gravity.take() {
        phys.gravity_multiplier = g;
        phys.gravity_disabled = false;
    }
    if ctl.game.map(|g| g.0) != Some(why) {
        if ctl.game.is_none() {
            log(&format!("MOVE: the game drives ({why})"));
        }
        ctl.game = Some((why, pos, None));
    }
    ctl.last_written = None;
    ctl.body = None;
    CROUCH.store(0f32.to_bits(), Ordering::Relaxed);
    DRIVING.store(false, Ordering::Relaxed);
}

/// Called every frame after physics on the game thread.
/// Turns the body to the camera's heading. A character's nose is its local -Z (measured on Torrent,
/// warthog.rs; assassinate.rs uses the same for enemies), so the yaw is atan2(-x, -z) of the view.
fn face_view(phys: &mut eldenring::cs::CSChrPhysicsModule) {
    let Ok(cam) = (unsafe { <eldenring::cs::CSCamera as fromsoftware_shared::FromStatic>::instance() }) else { return };
    let m = &cam.pers_cam_1.matrix;
    let (fx, fz) = (m.2.0, m.2.2);
    if !(fx * fx + fz * fz > 1e-4) {
        return;
    }
    let want = (-fx).atan2(-fz);
    // Now and then: did the body keep the heading set last frame (or did the game turn it back)?
    static FACE_LOG: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if FACE_LOG.fetch_add(1, Ordering::Relaxed) % 240 == 0 {
        let q = &phys.orientation;
        let had = 2.0 * q.1.atan2(q.3);
        let gap = (want - had + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        log(&format!("FACE: view heading {:.0} deg, body {:.0} deg before turning ({:.0} deg apart; tilt {:.2} {:.2})", want.to_degrees(), had.to_degrees(), gap.to_degrees(), q.0, q.2));
    }
    let (s, c) = (want * 0.5).sin_cos();
    phys.orientation.0 = 0.0;
    phys.orientation.1 = s;
    phys.orientation.2 = 0.0;
    phys.orientation.3 = c;
}

pub fn tick() {
    if !settings().enabled {
        return;
    }
    let Some(m) = crate::h2data::movement() else { return };
    let Ok(mut guard) = CTL.lock() else { return };
    let ctl = &mut *guard;
    let Ok(player) = (unsafe { eldenring::cs::PlayerIns::local_player_mut() }) else {
        ctl.body = None;
        ctl.last_written = None;
        ctl.saved_gravity = None;
        ctl.game = Some(("loading", [0.0; 3], None));
        ctl.interaction = None;
        HOLD_STILL.store(false, Ordering::Relaxed);
        DRIVING.store(false, Ordering::Relaxed);
        NO_LEGS.store(true, Ordering::Relaxed);
        return;
    };
    let now = Instant::now();
    let dt = ctl.last_tick.map_or(0.0, |t| now.duration_since(t).as_secs_f32()).min(0.05);
    ctl.last_tick = Some(now);
    crate::ladder::observe(player);
    menu_tick(player);
    if diag_due() {
        diag(player, ctl.body);
    }

    MASK_STICK.store(
        ctl.game.is_some_and(|g| g.0 == "the game moved Chief")
            && ctl.game_moved_at.is_some_and(|t| now.duration_since(t).as_secs_f32() < GAME_MOVE_MASK_SECS),
        Ordering::Relaxed,
    );
    let mut turn_reason = game_turn(player);
    let (anim, _, _) = current_anim(player);
    RESTING.store(GRACE_REST_ANIMS.contains(&anim), Ordering::Relaxed);
    CURRENT_ANIM.store(anim, Ordering::Relaxed);
    crate::kbm::observe_anim(anim);
    let interacting = matches!(turn_reason, Some("interaction" | "interaction window"));
    if interacting {
        // Each Y press starts over (another pickup, a door right after).
        if crate::input::interact_held() {
            ctl.interaction = Some(InteractAnim::new(anim));
        }
        ctl.interaction.get_or_insert(InteractAnim::new(anim));
    }
    let mut hold = false;
    if let Some(ia) = ctl.interaction.as_mut() {
        let over = interaction_over(ia, anim);
        if EVENT_ANIMS.contains(&anim) && ia.event_at.is_none() {
            ia.event_at = Some(now);
            log(&format!("MOVE: event animation {anim}: the game keeps Chief until it ends (no moving for {EVENT_HOLD_SECS} s)"));
        }
        let event_for = ia.event_at.map(|t| now.duration_since(t).as_secs_f32());
        let held = event_for.is_some_and(|e| e < EVENT_HOLD_SECS);
        let playing = event_for.is_some_and(|e| e < EVENT_MAX_SECS) && EVENT_ANIMS.contains(&anim);
        // Menus, death, ladders and Torrent keep their own reasons.
        let free = turn_reason.is_none() || interacting;
        if free && (held || playing) {
            turn_reason = Some("interaction");
            hold = held;
        } else if turn_reason == Some("interaction window") {
            // Once ended, it stays ended (Halo movement then holds the game's animation at idle).
            ia.done |= over;
            turn_reason = if over { None } else { Some("interaction") };
        } else if !interacting && !held && !playing {
            if ia.event_at.is_some() {
                log(&format!("MOVE: event animation over (now {anim})"));
            }
            ctl.interaction = None;
        }
    }
    // Reach's assassinations: Chief stays put while the blow lands (assassinate.rs).
    // ... and while he uploads Cortana into a grace's terminal (terminal.rs).
    let hold = hold || crate::assassinate::busy() || crate::terminal::active() || crate::restmenu::open() || crate::warthog::menu_open();
    HOLD_STILL.store(hold, Ordering::Relaxed);
    // At a terminal, from the upload until Chief has taken Cortana back: he stays put (user,
    // 2026-11-11: "i can also move around while resting. lock chiefs position until he pulls cortana
    // out"). The game keeps him (sitting down at the grace) with a still pad; Halo movement waits.
    if turn_reason.is_none() && (crate::terminal::active() || crate::restmenu::busy()) {
        turn_reason = Some("terminal");
    }
    NO_LEGS.store(matches!(turn_reason, Some("ladder" | "Torrent" | "dead")), Ordering::Relaxed);
    // Halo's ladder climb while the game has Chief on a ladder (ladder.rs).
    if turn_reason == Some("ladder") {
        crate::ladder::climb(player, dt);
    } else {
        crate::ladder::off();
    }
    let phys = &mut player.chr_ins.modules.physics;
    let pos = [phys.position.0, phys.position.1, phys.position.2];

    if let Some(why) = turn_reason {
        // A pressed while the game has Chief (a ladder's slide, dialogue) isn't a jump afterwards.
        ctl.jump_seen = crate::input::movement_input().jump_presses;
        hand_to_game(ctl, phys, why, pos);
        if let Some(g) = ctl.game.as_mut() {
            g.1 = pos;
            g.2 = None;
        }
        return;
    }

    // Test hook (ladder.rs "goto"): put Chief somewhere, facing a direction.
    if let Some((to, face, far)) = crate::ladder::take_teleport() {
        phys.position.0 = to[0];
        phys.position.1 = to[1];
        phys.position.2 = to[2];
        phys.chr_proxy_pos_update_requested = true;
        ctl.body = Some(Body::at(to));
        ctl.last_written = Some(to);
        ctl.game = None;
        ctl.teleport_hold = Some((to, now, far));
        crate::look::aim_at(face, 0.0);
        log(&format!("MOVE: test teleport to ({:.2}, {:.2}, {:.2}); held until the ground there loads", to[0], to[1], to[2]));
        return;
    }
    if let Some((mut at, since, far)) = ctl.teleport_hold {
        // The game re-bases its coordinates after a long jump: follow it.
        let moved = sub(pos, at);
        if dot(moved, moved) > 9.0 {
            at = add(at, moved);
            log(&format!("MOVE: test teleport: coordinates re-based by ({:.1}, {:.1}, {:.1})", moved[0], moved[1], moved[2]));
        }
        let waited = now.duration_since(since).as_secs_f32();
        let ground = if far {
            // Far-off terrain loads before the spot's own ground: a warp to the Fire Giant took the
            // valley 200 m below and the fall killed Chief (2026-11-06). Wait for ground near the
            // asked height (10 s at most).
            crate::combat::cast([at[0], at[1] + 300.0, at[2]], [0.0, -600.0, 0.0]).filter(|g| at[1] - g[1] < 40.0 || waited > 10.0)
        } else {
            crate::combat::ground_below(at).filter(|g| at[1] - g[1] < 8.0)
        };
        if ground.is_some() || waited > 15.0 {
            log(&format!("MOVE: test teleport: {} after {waited:.1} s", ground.map_or("no ground yet; letting go".to_string(), |g| format!("ground at {:.2}", g[1]))));
            ctl.teleport_hold = None;
            let to = ground.map_or(at, |g| [at[0], g[1] + 0.05, at[2]]);
            ctl.body = Some(Body::at(to));
            ctl.last_written = Some(to);
        } else {
            ctl.teleport_hold = Some((at, since, far));
            ctl.last_written = Some(at);
            ctl.body = Some(Body::at(at));
        }
        let at = ctl.last_written.unwrap_or(at);
        phys.position.0 = at[0];
        phys.position.1 = at[1];
        phys.position.2 = at[2];
        phys.chr_proxy_pos_update_requested = true;
        player.chr_ins.modules.fall.fall_timer = 0.0;
        return;
    }

    // An interaction (talk mode) ended because the player walked off: Halo movement at once (the
    // stand-still wait below is for the game's own moves).
    if ctl.game.is_some_and(|g| g.0 == "interaction") {
        log("MOVE: Halo 2 movement takes over (walked off after an interaction)");
        ctl.game = None;
        ctl.falling_since = None;
        ctl.fall_killed = false;
    }
    // The game's turn (it moved the character): wait until it has stood still for a moment.
    if let Some((why, last, still)) = ctl.game {
        let moved = dot(sub(pos, last), sub(pos, last)).sqrt();
        let still = if moved < GAME_STILL_DISTANCE { Some(still.unwrap_or(now)) } else { None };
        ctl.game = Some((why, pos, still));
        match still {
            Some(t) if now.duration_since(t).as_secs_f32() >= GAME_STILL_SECS => {
                log(&format!("MOVE: Halo 2 movement takes over (after {why})"));
                ctl.game = None;
                ctl.ground_wait = Some(now);
                // A fall that began before the game took Chief (a jump into a menu) is over: its clock
                // ran on through the menu and killed him the moment the mod took back (user,
                // 2026-11-10: "then i randomly died?"; log: "fell 57.6 s with ground 0 m below").
                ctl.falling_since = None;
                ctl.fall_killed = false;
            }
            _ => return,
        }
    }

    // Just taken over (load, respawn, the game's own move): hold Chief where the game put him until
    // ground has loaded under him. Collision streams in after the character appears; driving at
    // once dropped him through the unloaded ground and the kill barrier took him 4 s later (user,
    // 2026-11-10: "chief randomly dies when landing in, respawning").
    if let Some(since) = ctl.ground_wait {
        let waited = now.duration_since(since).as_secs_f32();
        let below = GameWorld { filter: settings().ray_filter, fallback: game_stands(phys) }.cast([pos[0], pos[1] + 1.5, pos[2]], [0.0, -(VOID_GROUND_RANGE + 1.5), 0.0]);
        let drop = below.map(|g| pos[1] - g[1]);
        // Ground close below (or any ground after a moment: he may really be in the air), or give up.
        let release = drop.is_some_and(|d| d < GROUND_WAIT_NEAR || waited > GROUND_WAIT_ANY_SECS) || waited > GROUND_WAIT_MAX_SECS;
        if release {
            if waited > 0.1 || drop.is_none() {
                log(&format!(
                    "MOVE: ground under Chief after {waited:.1} s: {}",
                    drop.map_or("none yet; letting go".to_string(), |d| format!("{d:.1} m below"))
                ));
            }
            ctl.ground_wait = None;
            // A fresh body: the takeover below finds the ground under it (Body::at starts in the air).
            ctl.body = None;
            ctl.last_written = Some(pos);
            ctl.falling_since = None;
        } else {
            ctl.body = Some(Body::at(pos));
            ctl.last_written = Some(pos);
            ctl.falling_since = None;
            phys.position.0 = pos[0];
            phys.position.1 = pos[1];
            phys.position.2 = pos[2];
            phys.chr_proxy_pos_update_requested = true;
            player.chr_ins.modules.fall.fall_timer = 0.0;
            return;
        }
    }

    // Our own first-person camera (no First Person Souls, which turned the character for us): the
    // body faces where Chief looks, so melee, parries, pick-ups and the game's prompts follow the view.
    if !crate::external_fps() && !crate::cutscene::playing() && !crate::warthog::active() && !crate::sync::active() && !crate::terminal::active() && !crate::death::active() && !crate::look::trace_noface() {
        face_view(phys);
    }

    // Did the game move the character since we last put it somewhere?
    let mut body = ctl.body.unwrap_or_else(|| Body::at(pos));
    if let Some(last) = ctl.last_written {
        let d = sub(pos, last);
        let dist = dot(d, d).sqrt();
        if dist > REBASE_DISTANCE {
            log(&format!("MOVE: warped {dist:.1} m; following"));
            body = Body::at(pos);
        } else if dist > WARP_DISTANCE {
            // The map re-based: same place, new coordinates. Keep going.
            ctl.rebases += 1;
            if ctl.rebases <= 3 || ctl.rebases % 50 == 0 {
                log(&format!("MOVE: map re-based by {dist:.1} m (x{}); speed kept", ctl.rebases));
            }
            body.pos = pos;
        } else if len_h(d) > GAME_MOVE_H || d[1].abs() > GAME_MOVE_V {
            log(&format!("MOVE: the game moved Chief {:.2} m sideways, {:+.2} m up in one frame", len_h(d), d[1]));
            ctl.game_moved_at = Some(now);
            hand_to_game(ctl, phys, "the game moved Chief", pos);
            return;
        } else {
            // Small pushes: keep them and carry on from there.
            body.pos = pos;
        }
    }

    let er_height = phys.chr_hit_height.max(phys.hit_height);
    let er_radius = phys.chr_hit_radius.max(phys.hit_radius);
    // The eye height above the feet, standing on the ground (sizes Halo 2's movement). A crouched
    // Elden Ring character's lower eye isn't learned (it shrank Halo's jump).
    let mut eye_low = false;
    // Only with a camera that follows the character's head (First Person Souls'). The mod's own
    // camera sits at a fixed height, so the eye says nothing about Elden Ring's crouch, and a
    // cutscene's camera once taught it a 1.98 m "standing" eye: from then on 1.55 read as crouched
    // and the mod pressed Elden Ring's crouch over and over, between the player's interact presses
    // (user, 2026-11-11: "enetering malenias fog wall seems hard", "resting as well is difficult").
    if body.on_ground && body.crouch < 0.05 && crate::external_fps() {
        if let Some(cam) = crate::combat::camera_snap() {
            let eh = cam.eye[1] - cam.feet[1];
            let standing = standing_eye();
            // (Between 0.4 m and the threshold: a map re-base between the camera and the position
            // once read -1842 m.)
            eye_low = eh > 0.4 && eh < standing * GAME_CROUCH_EYE;
            if eh > 1.0 && eh < 2.5 && eh > standing * 0.88 {
                let old = match EYE_HEIGHT_BITS.load(Ordering::Relaxed) {
                    0 => eh,
                    b => f32::from_bits(b),
                };
                EYE_HEIGHT_BITS.store((old + (eh - old) * 0.02).to_bits(), Ordering::Relaxed);
            }
        }
    }
    // Elden Ring's own crouch under Chief: one L3 press stands it back up.
    if eye_low {
        let since = *ctl.game_crouch.get_or_insert(now);
        let waited = ctl.game_crouch_pressed_at.map_or(f32::MAX, |t| now.duration_since(t).as_secs_f32());
        if now.duration_since(since).as_secs_f32() >= GAME_CROUCH_SECS
            && waited >= GAME_CROUCH_RETRY_SECS
            && !game_crouch_fix_off()
            && ctl.game_crouch_presses < GAME_CROUCH_MAX_PRESSES
        {
            ctl.game_crouch_presses += 1;
            ctl.game_crouch_pressed_at = Some(now);
            start_game_crouch_press();
            let eh = crate::combat::camera_snap().map_or(0.0, |c| c.eye[1] - c.feet[1]);
            log(&format!(
                "MOVE: Elden Ring's own crouch is on under Chief (eye {eh:.2} m, standing {:.2} m, animation {anim}): pressing its L3 to stand it up (try {})",
                standing_eye(),
                ctl.game_crouch_presses
            ));
        }
    } else if ctl.game_crouch.take().is_some() && ctl.game_crouch_presses > 0 {
        log(&format!("MOVE: Elden Ring's character stands again (after {} press(es))", ctl.game_crouch_presses));
        ctl.game_crouch_presses = 0;
    }
    let k = body_scale(m);
    let mut p = Params::from_halo(m, er_height, er_radius).scaled(k);
    // Halo 3's carried turrets slow Chief down (Forward / Sideways Movement Penalty 0.4: 60%).
    let held = crate::weapons::held().map(crate::weapons::def);
    if let Some(w) = held.filter(|w| w.move_penalty.0 > 0.0 || w.move_penalty.1 > 0.0) {
        let (f, sd) = ((1.0 - w.move_penalty.0).clamp(0.1, 1.0), (1.0 - w.move_penalty.1).clamp(0.1, 1.0));
        p.run_forward *= f;
        p.run_backward *= f;
        p.run_sideways *= sd;
    }
    if !ctl.logged_params {
        ctl.logged_params = true;
        log(&format!(
            "MOVE: Halo 2 movement at {:.2}x (your size): run {:.2} m/s, jump {:.2} m/s, gravity {:.2} m/s^2 (apex {:.2} m); body {:.2} m x {:.2} m (Elden Ring's)",
            k,
            p.run_forward,
            p.jump_velocity,
            p.gravity,
            p.jump_velocity * p.jump_velocity / (2.0 * p.gravity.max(0.1)),
            p.height,
            p.radius
        ));
    }

    // The game's gravity off while we drive (CS2 note: otherwise a hidden fall speed kills on landing).
    if ctl.saved_gravity.is_none() {
        ctl.saved_gravity = Some(phys.gravity_multiplier);
    }
    phys.gravity_multiplier = 0.0;
    phys.gravity_disabled = true;
    player.chr_ins.modules.fall.fall_timer = 0.0;
    let phys = &mut player.chr_ins.modules.physics;

    // Controls.
    let input = crate::input::movement_input();
    if input.jump_presses != ctl.jump_seen {
        ctl.jump_seen = input.jump_presses;
        ctl.jump_at = Some(now);
    }
    let jump = ctl.jump_at.is_some_and(|t| now.duration_since(t).as_secs_f32() <= JUMP_BUFFER_SECS);
    // The sword lunge: straight at the target at LUNGE_SPEED; when it ends Chief stops there (Halo 2
    // doesn't carry the dash on into the enemy).
    let lunge_target = LUNGE.try_lock().ok().and_then(|l| *l);
    let lunge = lunge_target.and_then(|t| flat(sub(t, body.pos))).map(|d| scale(d, LUNGE_SPEED));
    if lunge.is_none() && ctl.lunging {
        body.vel[0] = 0.0;
        body.vel[2] = 0.0;
    }
    ctl.lunging = lunge.is_some();
    let crouch = input.crouch && !held.is_some_and(|w| w.no_crouch);
    let lift = crate::gravlift::lift(body.pos).map(|(speed, centre)| {
        // Held in the beam, as Halo's lifts do: sideways speed drawn toward its centre (walking
        // through it carried Chief out 5 m short of the top, 2026-11-06).
        let to = [centre[0] - body.pos[0], centre[1] - body.pos[2]];
        let k = (dt * 3.0).min(1.0);
        body.vel[0] += (to[0] * 1.5 - body.vel[0]) * k;
        body.vel[2] += (to[1] * 1.5 - body.vel[2]) * k;
        speed
    });
    // Topped out: thrown forward off the lift, toward where Chief looks (Halo's lifts carry you over
    // the ledge; straight up and down he fell back into the beam).
    if lift.is_none() && crate::gravlift::take_release() {
        if let Some(cf) = crate::combat::world_view().and_then(|v| flat([v.cam.fwd[0], 0.0, v.cam.fwd[2]])) {
            body.vel[0] = cf[0] * TOP_PUSH;
            body.vel[2] = cf[2] * TOP_PUSH;
            body.vel[1] = body.vel[1].max(2.0);
        }
    }
    // A blast's push (grenade and rocket jumps). Up off the ground when it lifts; in the air the stick
    // only steers (air acceleration), so the throw carries as in Halo.
    if let Some(v) = take_push() {
        let v = scale(v, k);
        body.vel = add(body.vel, v);
        if v[1] > 0.5 {
            body.on_ground = false;
        }
        log(&format!(
            "MOVE: blast push {:.1} m/s (up {:.1}), velocity now [{:.1}, {:.1}, {:.1}]",
            dot(v, v).sqrt(),
            v[1],
            body.vel[0],
            body.vel[1],
            body.vel[2]
        ));
    }
    let (fwd, right) = match crate::combat::world_view() {
        Some(v) => (v.cam.fwd, v.cam.right),
        None => ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
    };
    // Armor abilities (abilities.rs).
    let mut thrust = None;
    let mut dash = None;
    {
        use crate::abilities::Kind;
        let ab = crate::abilities::active();
        SPRINTING.store(false, std::sync::atomic::Ordering::Relaxed);
        let mut d = DASH.lock().unwrap_or_else(|e| e.into_inner());
        match ab {
            Some((Kind::Sprint, _, _, _)) if input.forward > 0.3 && !crouch => {
                SPRINTING.store(true, std::sync::atomic::Ordering::Relaxed);
                p.run_forward *= SPRINT_SCALE;
                p.run_sideways *= 1.15;
            }
            Some((kind @ (Kind::Evade | Kind::Thruster), _, _, id)) => {
                let thruster = kind == Kind::Thruster;
                if d.as_ref().is_none_or(|(i, _, _)| *i != id) {
                    // The stick's direction at the start, in the camera's heading (forward when centred).
                    let (f, r) = if input.forward.abs() + input.right.abs() < 0.2 { (1.0, 0.0) } else { (input.forward, input.right) };
                    let ff = flat(fwd).unwrap_or([0.0, 0.0, 1.0]);
                    let rr = flat(right).unwrap_or([ff[2], 0.0, -ff[0]]);
                    let dir = flat(add(scale(ff, f), scale(rr, r))).unwrap_or(ff);
                    let v = scale(dir, p.run_forward * if thruster { THRUSTER_RUNS } else { EVADE_RUNS });
                    log(&format!("MOVE: {} dash {:.1} m/s toward [{:.2}, {:.2}] (on the ground {})", if thruster { "Thruster Pack" } else { "Evade" }, len_h(v), dir[0], dir[2], body.on_ground));
                    *d = Some((id, v, thruster));
                }
                if let Some((_, v, thr)) = *d {
                    dash = Some(v);
                    if thr && !body.on_ground {
                        body.vel[1] = body.vel[1].max(0.0);
                    }
                }
            }
            // Hardlight Shield: Halo 4's Movement Traits speed while it's up.
            Some((Kind::Hardlight, ..)) => {
                let k = crate::abilities::HARDLIGHT_SPEED;
                p.run_forward *= k;
                p.run_backward *= k;
                p.run_sideways *= k;
            }
            Some((Kind::JetPack, def, secs, _)) => {
                let ramp = JET_START + (1.0 - JET_START) * (secs / JET_RAMP_SECS).min(1.0);
                let falling = if body.vel[1] < 0.0 { if def.game == "h4" { 1.45 } else { 1.9 } } else { 1.0 };
                thrust = Some((p.gravity * JET_G * ramp * falling, p.run_forward * JET_TOP_RUNS));
                p.air_accel *= JET_AIR_STEER;
            }
            _ => {}
        }
        if !matches!(ab, Some((Kind::Evade | Kind::Thruster, ..))) && d.take().is_some() {
            // The dash ends: its speed eases off as a run would.
        }
    }
    // Armor Lock: Chief kneels in place until he is up again (abilities.rs).
    let locked = crate::abilities::locked();
    let controls = if locked {
        Controls { forward: 0.0, right: 0.0, jump: false, crouch: false, lunge: None, lift, thrust: None }
    } else {
        Controls { forward: input.forward, right: input.right, jump, crouch, lunge: lunge.or(dash), lift, thrust }
    };

    if SKYFALL.swap(false, Ordering::Relaxed) {
        body.pos[1] += 600.0;
        body.vel = [0.0; 3];
        body.on_ground = false;
    }
    if ctl.body.is_none() {
        // Taking over: find the ground under the feet.
        let w = GameWorld { filter: settings().ray_filter, fallback: game_stands(phys) };
        body.on_ground = ground(&w, body.pos[0], body.pos[2], body.pos[1] + STEP_HEIGHT, STEP_HEIGHT + GROUND_SNAP).is_some();
    }
    let w = GameWorld { filter: settings().ray_filter, fallback: game_stands(phys) };
    let was_on_ground = body.on_ground;
    let r = step(&mut body, &controls, fwd, right, &p, dt, &w);
    ON_GROUND.store(body.on_ground, Ordering::Relaxed);
    // Trace while an armor ability is on (checks Sprint / dash / jet pack speeds in the log).
    if let Some((kind, _, secs, _)) = crate::abilities::active().filter(|(k, ..)| {
        use crate::abilities::Kind;
        matches!(k, Kind::Sprint | Kind::Evade | Kind::Thruster | Kind::JetPack | Kind::ArmorLock | Kind::Hardlight)
    }) {
        static LAST: Mutex<Option<Instant>> = Mutex::new(None);
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_none_or(|t| t.elapsed().as_secs_f32() >= 0.25) {
            *last = Some(Instant::now());
            log(&format!(
                "MOVE: {kind:?} {secs:.2} s: speed {:.2} m/s (run {:.2}), up {:.2} m/s, y {:.2}, on the ground {}",
                len_h(body.vel),
                p.run_forward,
                body.vel[1],
                body.pos[1],
                body.on_ground
            ));
        }
    }
    if r.jumped {
        ctl.jump_at = None;
    }
    // DIAG (2026-11-10, Chief fell through Volcano Manor's floor twice: no ground within 400 m): when
    // the ground is lost without a jump, what the game's own contact says, and which collision filters
    // still find a floor under him.
    if was_on_ground && !body.on_ground && !r.jumped && body.vel[1] <= 0.0 && ctl.lost_logged.is_none_or(|t| now.duration_since(t).as_secs_f32() > 1.0) {
        ctl.lost_logged = Some(now);
        let from = [body.pos[0], body.pos[1] + STEP_HEIGHT, body.pos[2]];
        let probes = [0x0200_0058u32, 0x0000_0058, 0x0200_0018, 0x0200_0050, 0x0200_0048, 0x0200_0040, 0x0200_0010, 0x0200_0008, 0x0200_00ff, 0x0200_ffff, 0xffff_ffff]
            .iter()
            .map(|&f| {
                let hit = crate::combat::cast_filtered(f, from, [0.0, -(STEP_HEIGHT + 3.0), 0.0]);
                format!("{f:#010x}: {}", hit.map_or("miss".to_string(), |h| format!("{:.2} m", from[1] - h[1])))
            })
            .collect::<Vec<_>>()
            .join(", ");
        log(&format!(
            "MOVE: lost the ground at ({:.2}, {:.2}, {:.2}); the game: standing {} touching {} on-ground {} falling {}; casts down: {probes}",
            body.pos[0],
            body.pos[1],
            body.pos[2],
            phys.standing_on_solid_ground,
            phys.touching_solid_ground,
            phys.is_touching_ground,
            phys.is_falling
        ));
    }
    if let Some(deg) = r.slid {
        if ctl.slide_logged.is_none_or(|t| now.duration_since(t).as_secs_f32() > 0.5) {
            ctl.slide_logged = Some(now);
            log(&format!(
                "MOVE: too steep to stand on ({deg:.1} deg; the game reads {:.1}): sliding at ({:.2}, {:.2}, {:.2})",
                phys.slide_info.normal_angle_deg,
                body.pos[0],
                body.pos[1],
                body.pos[2]
            ));
        }
    }
    // Riding a platform the casts lost (the game still says he stands): counted, so the ride's end
    // isn't a hard landing.
    if body.on_ground {
        if let Some(speed) = r.landed.filter(|_| ctl.game_stood_secs > 0.0) {
            log(&format!("MOVE: back on the ground after riding something the game stood him on ({:.1} s of the {speed:.1} m/s 'fall'): no landing damage", ctl.game_stood_secs));
        }
    } else if phys.standing_on_solid_ground || phys.is_touching_ground {
        ctl.game_stood_secs += dt;
    }
    let riding = ctl.game_stood_secs >= RIDE_SECS;
    // A fall with nothing below: Halo's kill barrier in place of Elden Ring's fall death.
    if body.on_ground || controls.lift.is_some() || riding {
        ctl.falling_since = None;
        ctl.fall_killed = false;
    } else if body.vel[1] < -1.0 && !ctl.fall_killed {
        let since = *ctl.falling_since.get_or_insert(now);
        let secs = now.duration_since(since).as_secs_f32();
        if secs >= VOID_FALL_SECS {
            let below = crate::combat::cast(body.pos, [0.0, -VOID_GROUND_RANGE, 0.0]);
            if below.is_none() || secs >= FALL_KILL_SECS {
                ctl.fall_killed = true;
                log(&format!(
                    "MOVE: fell {secs:.1} s with {} below: Chief dies (Halo's kill barrier; Elden Ring's fall death can't come while the mod drives)",
                    below.map_or(format!("no ground within {VOID_GROUND_RANGE:.0} m"), |g| format!("ground {:.0} m", body.pos[1] - g[1]))
                ));
                crate::halo_damage(crate::H2_SHIELD_VITALITY + crate::H2_BODY_VITALITY + 1.0, "fell out of the world");
            }
        }
    }
    if let Some(speed) = r.landed {
        // After a grav lift the fall doesn't hurt (Elden Ring's spirit springs land you safely too).
        let share = if crate::gravlift::take_safe_landing() || riding { 0.0 } else { landing_damage(speed, &p) };
        if share > 0.0 {
            crate::halo_damage(share * (crate::H2_SHIELD_VITALITY + crate::H2_BODY_VITALITY), "hard landing");
        }
        if speed > 8.0 {
            log(&format!("MOVE: landed at {speed:.1} m/s{}", if share > 0.0 { format!(" (hard landing, {:.0}% vitality)", share * 100.0) } else { String::new() }));
        }
    }

    if body.on_ground {
        ctl.game_stood_secs = 0.0;
    }
    phys.position.0 = body.pos[0];
    phys.position.1 = body.pos[1];
    phys.position.2 = body.pos[2];
    phys.chr_proxy_pos_update_requested = true;
    ctl.last_written = Some(body.pos);
    ctl.body = Some(body);
    CROUCH.store(body.crouch.to_bits(), Ordering::Relaxed);
    if let Ok(mut l) = LEGS.try_lock() {
        *l = Some((body.vel, body.on_ground, body.crouch));
    }
    DRIVING.store(true, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flat floor at y = 0, optionally a wall (x >= wall_x), a box step and a ceiling.
    struct Fake {
        wall_x: Option<f32>,
        step: Option<(f32, f32)>, // x from which the floor is at this height
        ceiling: Option<f32>,
        floor: bool,
    }

    impl World for Fake {
        fn cast(&self, from: V3, d: V3) -> Option<V3> {
            let mut best: Option<(f32, V3)> = None;
            let mut try_t = |t: f32| {
                if (0.0..=1.0).contains(&t) && best.map_or(true, |b| t < b.0) {
                    best = Some((t, add(from, scale(d, t))));
                }
            };
            // Floor (and the raised step) as horizontal planes.
            let floor_y = |x: f32| match self.step {
                Some((sx, sy)) if x >= sx => sy,
                _ => 0.0,
            };
            if self.floor && d[1] < 0.0 {
                // March along the ray to handle the step edge.
                for i in 0..=200 {
                    let t = i as f32 / 200.0;
                    let p = add(from, scale(d, t));
                    if p[1] <= floor_y(p[0]) && from[1] >= floor_y(p[0]) {
                        let t0 = (from[1] - floor_y(p[0])) / -d[1];
                        try_t(t0.min(t));
                        break;
                    }
                }
            }
            if let Some((sx, sy)) = self.step {
                // The step's vertical face.
                if d[0] > 0.0 && from[0] < sx {
                    let t = (sx - from[0]) / d[0];
                    let p = add(from, scale(d, t));
                    if p[1] < sy {
                        try_t(t);
                    }
                }
            }
            if let Some(wx) = self.wall_x {
                if d[0] > 0.0 && from[0] < wx {
                    try_t((wx - from[0]) / d[0]);
                }
            }
            if let Some(cy) = self.ceiling {
                if d[1] > 0.0 && from[1] < cy {
                    try_t((cy - from[1]) / d[1]);
                }
            }
            best.map(|b| b.1)
        }
    }

    fn params() -> Params {
        Params {
            run_forward: 6.858,
            run_backward: 6.096,
            run_sideways: 6.096,
            run_accel: 29.26,
            crouch_forward: 2.74,
            crouch_backward: 1.98,
            crouch_sideways: 1.83,
            crouch_accel: 14.63,
            air_accel: 3.2,
            jump_velocity: 9.388,
            gravity: 12.714,
            height: 1.75,
            crouch_height: 1.2,
            radius: 0.35,
            crouch_time: 0.2,
            max_slope_cos: 50f32.to_radians().cos(),
            hard_landing: 21.336,
            max_hard_landing: 36.576,
        }
    }

    const DT: f32 = 1.0 / 60.0;
    const FWD: V3 = [1.0, 0.0, 0.0];
    const RIGHT: V3 = [0.0, 0.0, -1.0];

    fn run(b: &mut Body, c: Controls, secs: f32, w: &dyn World) -> Vec<StepResult> {
        let p = params();
        (0..(secs / DT) as usize).map(|_| step(b, &c, FWD, RIGHT, &p, DT, w)).collect()
    }

    #[test]
    fn reaches_halo_run_speed() {
        let w = Fake { wall_x: None, step: None, ceiling: None, floor: true };
        let mut b = Body { on_ground: true, ..Body::at([0.0; 3]) };
        run(&mut b, Controls { forward: 1.0, ..Default::default() }, 0.5, &w);
        assert!((len_h(b.vel) - 6.858).abs() < 0.01, "speed {}", len_h(b.vel));
        assert!(b.on_ground && b.pos[1].abs() < 1e-4);
        // Halo 2: 6.858 m/s reached in 6.858 / 29.26 = 0.23 s.
        let mut b2 = Body { on_ground: true, ..Body::at([0.0; 3]) };
        run(&mut b2, Controls { forward: 1.0, ..Default::default() }, 0.1, &w);
        assert!(len_h(b2.vel) < 3.2, "accel too fast: {}", len_h(b2.vel));
        // Diagonal stays on the ellipse (not faster than forward).
        let mut b3 = Body { on_ground: true, ..Body::at([0.0; 3]) };
        run(&mut b3, Controls { forward: 1.0, right: 1.0, ..Default::default() }, 0.5, &w);
        let s = len_h(b3.vel);
        assert!(s > 6.096 && s < 6.858, "diagonal {s}");
    }

    #[test]
    fn jump_matches_halo_apex_and_airtime() {
        let w = Fake { wall_x: None, step: None, ceiling: None, floor: true };
        let mut b = Body { on_ground: true, ..Body::at([0.0; 3]) };
        let p = params();
        let mut apex = 0.0f32;
        let mut t = 0.0;
        let r = step(&mut b, &Controls { jump: true, ..Default::default() }, FWD, RIGHT, &p, DT, &w);
        assert!(r.jumped);
        let mut landed = None;
        for _ in 0..400 {
            t += DT;
            let r = step(&mut b, &Controls::default(), FWD, RIGHT, &p, DT, &w);
            apex = apex.max(b.pos[1]);
            if let Some(v) = r.landed {
                landed = Some(v);
                break;
            }
        }
        // v^2 / 2g = 3.47 m; airtime 2v/g = 1.48 s.
        assert!((apex - 3.466).abs() < 0.1, "apex {apex}");
        assert!((t - 1.477).abs() < 0.05, "airtime {t}");
        assert!(landed.unwrap() > 9.0 && b.on_ground);
        assert_eq!(landing_damage(landed.unwrap(), &p), 0.0);
    }

    #[test]
    fn slides_along_walls_and_steps_up() {
        // Walking diagonally into a wall: stops at the wall, keeps sliding along it.
        let w = Fake { wall_x: Some(2.0), step: None, ceiling: None, floor: true };
        let mut b = Body { on_ground: true, ..Body::at([0.0; 3]) };
        run(&mut b, Controls { forward: 1.0, right: 0.7, ..Default::default() }, 2.0, &w);
        assert!(b.pos[0] <= 2.0 - 0.35 + 0.01 && b.pos[0] > 1.5, "x {}", b.pos[0]);
        assert!(b.pos[2] < -3.0, "didn't slide: z {}", b.pos[2]);
        // A 0.3 m step is walked up; a 1 m one blocks.
        let low = Fake { wall_x: None, step: Some((2.0, 0.3)), ceiling: None, floor: true };
        let mut b = Body { on_ground: true, ..Body::at([0.0; 3]) };
        run(&mut b, Controls { forward: 1.0, ..Default::default() }, 1.0, &low);
        assert!(b.pos[0] > 3.0 && (b.pos[1] - 0.3).abs() < 1e-3, "pos {:?}", b.pos);
        let high = Fake { wall_x: None, step: Some((2.0, 1.0)), ceiling: None, floor: true };
        let mut b = Body { on_ground: true, ..Body::at([0.0; 3]) };
        run(&mut b, Controls { forward: 1.0, ..Default::default() }, 1.0, &high);
        assert!(b.pos[0] < 2.0 && b.pos[1].abs() < 1e-3, "pos {:?}", b.pos);
        // ...but jumping clears it (Halo jumps 3.5 m).
        let mut b = Body { on_ground: true, ..Body::at([0.0; 3]) };
        let p = params();
        step(&mut b, &Controls { jump: true, forward: 1.0, ..Default::default() }, FWD, RIGHT, &p, DT, &high);
        run(&mut b, Controls { forward: 1.0, ..Default::default() }, 2.0, &high);
        assert!(b.pos[0] > 3.0 && (b.pos[1] - 1.0).abs() < 1e-3, "pos {:?}", b.pos);
    }

    #[test]
    fn ceiling_stops_the_jump_and_crouch_waits_for_room() {
        let w = Fake { wall_x: None, step: None, ceiling: Some(2.5), floor: true };
        let mut b = Body { on_ground: true, ..Body::at([0.0; 3]) };
        let p = params();
        step(&mut b, &Controls { jump: true, ..Default::default() }, FWD, RIGHT, &p, DT, &w);
        let mut top = 0.0f32;
        for _ in 0..200 {
            step(&mut b, &Controls::default(), FWD, RIGHT, &p, DT, &w);
            top = top.max(b.pos[1] + p.height);
        }
        assert!(top <= 2.5 + 1e-3, "head went through the ceiling: {top}");
        assert!(b.on_ground);
        // Crouched under a 1.5 m ceiling, standing up waits.
        let low = Fake { wall_x: None, step: None, ceiling: Some(1.5), floor: true };
        let mut b = Body { on_ground: true, crouch: 1.0, ..Body::at([0.0; 3]) };
        run(&mut b, Controls::default(), 0.5, &low);
        assert!(b.crouch > 0.99, "stood up into the ceiling");
    }

    /// Stairs going up along +x from x = 0: `run` deep, `rise` high.
    struct Stairs {
        run: f32,
        rise: f32,
    }

    impl Stairs {
        fn height(&self, x: f32) -> f32 {
            if x < 0.0 { 0.0 } else { ((x / self.run).floor() + 1.0) * self.rise }
        }
    }

    impl World for Stairs {
        fn cast(&self, from: V3, d: V3) -> Option<V3> {
            if from[1] < self.height(from[0]) {
                return None;
            }
            // March along the ray to the first point below the surface.
            let n = 2000;
            for i in 1..=n {
                let p = add(from, scale(d, i as f32 / n as f32));
                let y = self.height(p[0]);
                if p[1] <= y {
                    // Down rays stop on the tread; others on the riser.
                    return Some(if d[1] < 0.0 && d[0] == 0.0 && d[2] == 0.0 { [p[0], y, p[2]] } else { p });
                }
            }
            None
        }
    }

    #[test]
    fn stairs_are_walked_not_slid_down() {
        // Ordinary 34 degree stairs (0.2 m steps, 0.3 m deep), up and back down: on the ground the
        // whole way (the old 0.15 m slope span read step edges as 53 degree slopes).
        let w = Stairs { run: 0.3, rise: 0.2 };
        let p = params();
        let mut b = Body { on_ground: true, ..Body::at([-1.0, 0.0, 0.0]) };
        let mut air = 0;
        for _ in 0..(1.5 / DT) as usize {
            step(&mut b, &Controls { forward: 1.0, ..Default::default() }, FWD, RIGHT, &p, DT, &w);
            air += (!b.on_ground) as usize;
        }
        assert!(b.pos[0] > 6.0, "slowed on the stairs: x {}", b.pos[0]);
        assert!(air < 5, "airborne {air} frames going up");
        assert!((b.pos[1] - w.height(b.pos[0])).abs() < 0.05, "off the treads: {:?}", b.pos);
        let mut air = 0;
        for _ in 0..(0.8 / DT) as usize {
            step(&mut b, &Controls { forward: -1.0, ..Default::default() }, FWD, RIGHT, &p, DT, &w);
            air += (!b.on_ground) as usize;
        }
        assert!(air < 5, "airborne {air} frames going down");
    }

    /// A raised ledge (y = 1 for x < 0) or a 60 degree slope going up along +x from x = 0.
    struct Shape {
        ledge: bool,
    }

    impl Shape {
        fn height(&self, x: f32) -> f32 {
            if self.ledge {
                if x < 0.0 { 1.0 } else { 0.0 }
            } else {
                (x.max(0.0)) * 60f32.to_radians().tan()
            }
        }
    }

    impl World for Shape {
        fn cast(&self, from: V3, d: V3) -> Option<V3> {
            if from[1] < self.height(from[0]) {
                return None;
            }
            let n = 2000;
            for i in 1..=n {
                let p = add(from, scale(d, i as f32 / n as f32));
                if p[1] <= self.height(p[0]) {
                    return Some(if d[0] == 0.0 && d[2] == 0.0 { [p[0], self.height(p[0]), p[2]] } else { p });
                }
            }
            None
        }
    }

    #[test]
    fn ledge_edges_are_ground_and_steep_slopes_are_not_sunk_into() {
        // Standing 0.1 m from a ledge's edge: on the ground, and a jump goes up the full height.
        let w = Shape { ledge: true };
        let p = params();
        let mut b = Body { on_ground: true, ..Body::at([-0.1, 1.0, 0.0]) };
        run(&mut b, Controls::default(), 0.2, &w);
        assert!(b.on_ground && (b.pos[1] - 1.0).abs() < 1e-3, "at the ledge: {:?} ground {}", b.pos, b.on_ground);
        let r = step(&mut b, &Controls { jump: true, ..Default::default() }, FWD, RIGHT, &p, DT, &w);
        assert!(r.jumped, "couldn't jump at a ledge's edge");
        // Dropped onto a 60 degree slope: slides down on its surface, never below it.
        let w = Shape { ledge: false };
        let mut b = Body::at([2.0, 4.0, 0.0]);
        let mut lowest = f32::MAX;
        for _ in 0..(2.0 / DT) as usize {
            step(&mut b, &Controls::default(), FWD, RIGHT, &p, DT, &w);
            lowest = lowest.min(b.pos[1] - w.height(b.pos[0]));
        }
        assert!(lowest > -0.05, "sank {lowest} m into the slope");
        assert!(b.pos[0] < 0.5 && b.on_ground, "didn't slide down: {:?}", b.pos);
    }

    /// A plain slope of `deg` going up along +x from x = 0 (flat before it).
    struct Ramp {
        deg: f32,
    }

    impl Ramp {
        fn height(&self, x: f32) -> f32 {
            x.max(0.0) * self.deg.to_radians().tan()
        }
    }

    impl World for Ramp {
        fn cast(&self, from: V3, d: V3) -> Option<V3> {
            if from[1] < self.height(from[0]) {
                return None;
            }
            let n = 2000;
            for i in 1..=n {
                let p = add(from, scale(d, i as f32 / n as f32));
                if p[1] <= self.height(p[0]) {
                    return Some(if d[0] == 0.0 && d[2] == 0.0 { [p[0], self.height(p[0]), p[2]] } else { p });
                }
            }
            None
        }
    }

    #[test]
    fn steep_ground_reads_steep_and_walkable_slopes_are_climbed() {
        // Read standing on each slope (the on-ground check's reach): its own angle, give or take.
        for deg in [30.0f32, 45.0, 60.0, 65.0] {
            let w = Ramp { deg };
            let x = 3.0;
            let y = w.height(x);
            let (_, n) = ground(&w, x, 0.0, y + STEP_HEIGHT, STEP_HEIGHT + GROUND_SNAP).expect("no ground");
            let read = n[1].acos().to_degrees();
            assert!((read - deg).abs() < 2.0, "a {deg} degree slope read {read:.1}");
        }
        // Walking up 40 degrees: stays on it and gets up.
        let w = Ramp { deg: 40.0 };
        let p = params();
        let mut b = Body { on_ground: true, ..Body::at([0.5, w.height(0.5), 0.0]) };
        let mut airborne = 0;
        for _ in 0..(3.0 / DT) as usize {
            step(&mut b, &Controls { forward: 1.0, ..Default::default() }, FWD, RIGHT, &p, DT, &w);
            airborne += !b.on_ground as u32;
        }
        assert!(b.pos[0] > 8.0 && airborne < 5, "40 degrees: got to {:.1} m, {airborne} frames off it", b.pos[0]);
        // Walking at 60 degrees: can't get up it.
        let w = Ramp { deg: 60.0 };
        let mut b = Body { on_ground: true, ..Body::at([-1.0, 0.0, 0.0]) };
        run(&mut b, Controls { forward: 1.0, ..Default::default() }, 3.0, &w);
        assert!(b.pos[1] < 1.0, "walked {:.1} m up a 60 degree slope", b.pos[1]);
    }

    #[test]
    fn slides_have_a_top_speed_and_flings_bleed_away() {
        // 30 m down a 60 degree slope: no faster than MAX_SLIDE_RUNS run speeds.
        let w = Shape { ledge: false };
        let p = params();
        let top = 30.0 * 60f32.to_radians().tan();
        let mut b = Body::at([30.0, top + 0.3, 0.0]);
        let mut fastest = 0.0f32;
        for _ in 0..(6.0 / DT) as usize {
            step(&mut b, &Controls::default(), FWD, RIGHT, &p, DT, &w);
            fastest = fastest.max(len_h(b.vel));
        }
        assert!(fastest <= p.run_forward * MAX_SLIDE_RUNS + 0.01, "slid at {fastest:.1} m/s");
        assert!(b.pos[0] < 1.0, "didn't reach the bottom: {:?}", b.pos);
        // Thrown sideways at 47 m/s over nothing: down to twice the run speed within a couple of seconds.
        let w = Fake { wall_x: None, step: None, ceiling: None, floor: false };
        let mut b = Body { vel: [47.0, 0.0, 0.0], ..Body::at([0.0, 100.0, 0.0]) };
        run(&mut b, Controls::default(), 2.0, &w);
        assert!(len_h(b.vel) < p.run_forward * MAX_AIR_RUNS + 0.5, "still flying at {:.1} m/s", len_h(b.vel));
    }

    #[test]
    fn sword_lunge_dashes_at_its_speed() {
        let w = Fake { wall_x: None, step: None, ceiling: None, floor: true };
        let mut b = Body { on_ground: true, ..Body::at([0.0; 3]) };
        let c = Controls { lunge: Some([14.0, 0.0, 0.0]), jump: true, ..Default::default() };
        run(&mut b, c, 0.3, &w);
        assert!((b.pos[0] - 4.2).abs() < 0.1 && b.on_ground, "lunge moved {:?}", b.pos);
    }

    #[test]
    fn jet_pack_lifts_off_and_climbs_to_its_top_speed() {
        let w = Fake { wall_x: None, step: None, ceiling: None, floor: true };
        let p = params();
        let mut b = Body { on_ground: true, ..Body::at([0.0; 3]) };
        let top = p.run_forward * JET_TOP_RUNS;
        let c = Controls { thrust: Some((p.gravity * JET_G, top)), ..Default::default() };
        run(&mut b, c, 2.0, &w);
        assert!(!b.on_ground && b.pos[1] > 1.0 && b.vel[1] <= top + 1e-3, "jet pack: {:?} {:?}", b.pos, b.vel);
        // Thrust off: falls back down and lands.
        run(&mut b, Controls::default(), 6.0, &w);
        assert!(b.on_ground, "landed {:?}", b.pos);
    }

    #[test]
    fn walking_off_a_ledge_falls_and_hard_landings_hurt() {
        let w = Fake { wall_x: None, step: None, ceiling: None, floor: true };
        let p = params();
        // From 30 m: v = sqrt(2 * 12.714 * 30) = 27.6 m/s: a hard landing.
        let mut b = Body::at([0.0, 30.0, 0.0]);
        let mut hit = None;
        for _ in 0..600 {
            if let Some(v) = step(&mut b, &Controls::default(), FWD, RIGHT, &p, DT, &w).landed {
                hit = Some(v);
                break;
            }
        }
        let v = hit.expect("never landed");
        assert!((v - 27.6).abs() < 0.6, "landing speed {v}");
        let share = landing_damage(v, &p);
        assert!(share > 0.3 && share < 0.5, "damage share {share}");
        assert_eq!(landing_damage(40.0, &p), 1.0);
    }
}
