//! Halo 3's carried turrets and flamethrower (user, 2026-10-25: "in the game you actually hold them
//! in 3rd person"). While one is in your hands (weapons.txt `third_person=1`), the camera sits
//! behind Chief as Halo 3's does and he is drawn whole, carrying it (viewmodel.rs `body_draw`).
//!
//! The camera follows Halo 3 Chief's support-weapon camera track (bipd "Camera Tracks" ->
//! trak camera\biped_support_camera, written to weapons_h3.txt as `tp_camera=`): 13 control points
//! from looking straight down to straight up (15 degrees apart), each an offset from his head in
//! his yaw frame (Halo units: forward, left, up). Level: 0.69 wu behind, 0.175 to the right (over
//! his right shoulder), 0.05 down. Scaled like his body (his 0.62 wu camera height = your eye
//! height), pulled in front of walls.
//!
//! Shots leave Chief's head toward what the reticle covers (Halo 3 aims the unit at the point
//! under the reticle), so reach (melee, pickups, the sword) still counts from Chief, not the camera.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use crate::combat::V3;
use crate::h2data::Weapon;
use crate::log;

/// Halo 3 Chief's support camera at level (wu: forward, left, up) when the data has no track.
const LEVEL_OFFSET: [f32; 3] = [-0.692, -0.175, -0.051];
/// Halo 3 Chief's standing camera height (wu); your eye height maps to it.
const CHIEF_CAMERA_WU: f32 = 0.62;
/// The camera eases out of Chief's eyes over this long when he picks one up.
const EASE_SECS: f32 = 0.35;
/// Kept this far in front of a wall between Chief's head and the camera.
const WALL_GAP: f32 = 0.25;

struct State {
    /// The weapon index carried, since when.
    since: Option<(usize, Instant)>,
    /// Chief's head (the first-person eye) this frame, before the camera moved.
    head: Option<V3>,
    last_fire: Option<Instant>,
}

static STATE: Mutex<State> = Mutex::new(State { since: None, head: None, last_fire: None });
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// The held weapon if it's carried in third person.
pub fn weapon() -> Option<&'static Weapon> {
    let w = crate::weapons::held()?;
    let d = crate::weapons::def(w);
    d.third_person.then_some(d)
}

/// Third person this frame (set by `camera`, from the game thread just before drawing).
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// Chief's head while in third person (where shots and reach start).
pub fn head() -> Option<V3> {
    if !active() {
        return None;
    }
    STATE.try_lock().ok()?.head
}

/// A shot from the carried weapon (for Chief's firing animation).
pub fn note_fire() {
    if let Ok(mut s) = STATE.try_lock() {
        s.last_fire = Some(Instant::now());
    }
}

/// Seconds since the last shot and since the weapon was picked up.
pub fn timing() -> (Option<f32>, Option<f32>) {
    let Ok(s) = STATE.try_lock() else { return (None, None) };
    (s.last_fire.map(|t| t.elapsed().as_secs_f32()), s.since.map(|(_, t)| t.elapsed().as_secs_f32()))
}

fn norm(v: V3) -> Option<V3> {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    (l > 1e-5).then(|| [v[0] / l, v[1] / l, v[2] / l])
}

/// The track's offset for a pitch (radians, up positive): linear between the control points.
fn track_offset(points: &[[f32; 3]], pitch: f32) -> [f32; 3] {
    if points.len() < 2 {
        return points.first().copied().unwrap_or(LEVEL_OFFSET);
    }
    let x = ((pitch.to_degrees() + 90.0) / 180.0).clamp(0.0, 1.0) * (points.len() - 1) as f32;
    let i = (x.floor() as usize).min(points.len() - 2);
    let t = x - i as f32;
    let (a, b) = (points[i], points[i + 1]);
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// Game thread, just before drawing. `rows` is the camera (right, up, forward, position), `feet`
/// the player's. Moves the camera behind Chief while he carries a third-person weapon.
pub fn camera(rows: &mut [V3; 4], feet: V3, allowed: bool) {
    let Ok(mut s) = STATE.try_lock() else { return };
    let held = crate::weapons::held();
    let w = weapon().filter(|_| allowed);
    let Some(w) = w else {
        if ACTIVE.swap(false, Ordering::Relaxed) {
            log("THIRD PERSON: off (back to first person)");
        }
        s.since = None;
        s.head = None;
        return;
    };
    let index = held.unwrap_or(0);
    if s.since.is_none_or(|(i, _)| i != index) {
        s.since = Some((index, Instant::now()));
        log(&format!("THIRD PERSON: carrying {}; camera behind Chief", w.name));
    }
    let head = rows[3];
    s.head = Some(head);
    ACTIVE.store(true, Ordering::Relaxed);

    let Some(fwd) = norm(rows[2]) else { return };
    let flat = norm([fwd[0], 0.0, fwd[2]]).unwrap_or([0.0, 0.0, 1.0]);
    // Physical left: the camera's right, flattened and turned round (whatever the handedness).
    let left = norm([-rows[0][0], 0.0, -rows[0][2]]).unwrap_or([-flat[2], 0.0, flat[0]]);
    let pitch = fwd[1].clamp(-1.0, 1.0).asin();
    let o = track_offset(&w.tp_camera, pitch);
    let k = (head[1] - feet[1]).clamp(1.0, 2.6) / CHIEF_CAMERA_WU;
    let off = [
        (flat[0] * o[0] + left[0] * o[1]) * k,
        o[2] * k,
        (flat[2] * o[0] + left[2] * o[1]) * k,
    ];
    let ease = s.since.map_or(1.0, |(_, t)| (t.elapsed().as_secs_f32() / EASE_SECS).clamp(0.0, 1.0));
    let e = ease * ease * (3.0 - 2.0 * ease);
    let mut want = [head[0] + off[0] * e, head[1] + off[1] * e, head[2] + off[2] * e];
    // In front of any wall between Chief's head and the camera.
    let d = [want[0] - head[0], want[1] - head[1], want[2] - head[2]];
    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if len > 0.05 {
        if let Some(hit) = crate::combat::cast(head, d) {
            let hd = ((hit[0] - head[0]).powi(2) + (hit[1] - head[1]).powi(2) + (hit[2] - head[2]).powi(2)).sqrt();
            let keep = ((hd - WALL_GAP) / len).clamp(0.0, 1.0);
            want = [head[0] + d[0] * keep, head[1] + d[1] * keep, head[2] + d[2] * keep];
        }
    }
    rows[3] = want;
}

/// Offline tests: pretend a shot was fired `secs` ago.
#[cfg(test)]
pub fn test_fired(secs: f32) {
    if let Ok(mut s) = STATE.lock() {
        s.last_fire = Some(Instant::now() - std::time::Duration::from_secs_f32(secs.max(0.0)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Halo 3's track: level is point 6, straight down point 0, halfway between two points blends.
    #[test]
    fn track_follows_pitch() {
        let pts: Vec<[f32; 3]> = (0..13).map(|i| [i as f32, 0.0, -(i as f32)]).collect();
        assert_eq!(track_offset(&pts, 0.0), [6.0, 0.0, -6.0]);
        assert_eq!(track_offset(&pts, -std::f32::consts::FRAC_PI_2), [0.0, 0.0, 0.0]);
        assert_eq!(track_offset(&pts, std::f32::consts::FRAC_PI_2), [12.0, 0.0, -12.0]);
        let half = track_offset(&pts, 7.5f32.to_radians());
        assert!((half[0] - 6.5).abs() < 1e-4, "{half:?}");
    }
}
