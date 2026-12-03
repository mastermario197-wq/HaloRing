//! Halo: Reach's assassinations as Reach shows them (user, 2026-11-06: "add the halo reach
//! assassination animations for assassinations"). When an assassination starts (assassinate.rs),
//! the camera pulls out to the side of the pair and Noble Six (pack body:reach_sync: the Spartan
//! model's "default" variant on Reach's own graph) plays one of the Spartan's sync actions, attacker
//! side, with the knife in his right hand (the biped's Assassination Weapon, world:reach_knife;
//! with the Energy Sword in hand, the sword's own assassinations and the sword) and the action's own
//! sound (sounds_reach "body:reach_sync:anim"). The enemy plays its own critically-hit animation.
//! Reach's actions are 75 frames (2.5 s); the blow lands at STRIKE_SECS (Reach's "kill" dialogue
//! event is frame 25 of svs_ground_close_backstab).
//!
//! Reach puts attacker and victim on one origin: the victim's feet, facing its way. The attacker
//! starts 0.4 wu behind and lunges in (checked offline, svs_ground_close_backstab: attacker pelvis
//! x -0.31 -> 0.02 wu at frame 40 while the victim's goes 0.09 -> 0.35 as it stumbles forward).
//! Elden Ring's enemy doesn't stumble that way, so the origin sits that far behind its feet, or
//! behind its body's edge for big ones. The origin follows the enemy until the blow.
//!
//! Game thread: `start`, `follow` (assassinate.rs). Camera task: `camera`. Renderer: `view`
//! (viewmodel.rs sync_draw).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;

use crate::combat::V3;
use crate::log;

/// The blow lands this long after the start (Reach's; Halo 4's actions carry their own: `View::strike`).
pub const STRIKE_SECS: f32 = 0.85;
/// Reach's Spartan eye height (wu): the body is sized so it maps to your eye height.
pub const REACH_EYE_WU: f32 = 0.58;
/// Halo 4's Chief: his head marker standing (wu), as Reach's eye height above.
pub const H4_EYE_WU: f32 = 0.63;
/// The Reach victim's pelvis at the stab, ahead of the origin (wu).
const VICTIM_AHEAD_WU: f32 = 0.35;
/// Camera: this far from the pair (plus the enemy's radius), this high, swinging from
/// CAM_ANGLE_DEG behind the side by CAM_SWING_DEG over the action.
const CAM_DIST: f32 = 3.0;
const CAM_HEIGHT: f32 = 0.45;
const CAM_ANGLE_DEG: f32 = 30.0;
const CAM_SWING_DEG: f32 = 25.0;
const LOOK_AT_HEIGHT: f32 = 0.95;
/// Seconds to pull out of Chief's eyes, and back into them at the end.
const EASE_SECS: f32 = 0.35;
/// Kept this far in front of a wall between the pair and the camera.
const WALL_GAP: f32 = 0.3;

/// Spartan-sized enemies, from behind, standing (the svs_ground ones that stab).
const GROUND: [&str; 4] = [
    "sync:any:svs_ground_close_backstab_attacker",
    "sync:any:svs_ground_skull_stab_attacker",
    "sync:any:svs_ground_left_backstab_tear_attacker",
    "sync:any:svs_ground_right_gutstab_drop_attacker",
];
/// Chief in the air.
const POUNCE: [&str; 1] = ["sync:any:svs_pounce_neck_snap_attacker"];
/// Big enemies: the ones against Elites (a taller victim).
const BIG: [&str; 4] = [
    "sync:any:sve_ground_left_necksnapper_attacker",
    "sync:any:sve_ground_climb_neckstab_attacker",
    "sync:any:sve_ground_left_eyedrag_attacker",
    "sync:any:sve_ground_right_snap_tackle_pop_attacker",
];
/// The Energy Sword in hand.
const SWORD: [&str; 1] = ["sync:sword:svs_ground_swipe_stab_attacker"];
const SWORD_POUNCE: [&str; 1] = ["sync:sword:svs_pounce_swipe_stab_attacker"];
const SWORD_BIG: [&str; 1] = ["sync:sword:sve_ground_ride_back_stab_attacker"];

/// Halo 4's (body:h4_sync, Chief's own graph). Each assassination is Reach's or Halo 4's at random
/// (user, 2026-11-10: "have the player randomly get a reach or 4 assassination"). Halo 4 has none
/// against Elites, so big enemies always get Reach's.
const H4_GROUND: [&str; 7] = [
    "sync:any:svs_ground_back_stab_kick_p0_attacker",
    "sync:any:svs_ground_neck_break_p15_attacker",
    "sync:any:svs_ground_phonebooth_cerebellum_stab_p0_attacker",
    "sync:any:svs_ground_hit_throw_stab_n37_attacker",
    "sync:any:svs_ground_phonebooth_hold_to_throatcut_p0_attacker",
    "sync:any:svs_ground_tackle_and_facestab_attacker",
    "sync:any:svs_ground_neckstab_n75_attacker",
];
const H4_POUNCE: [&str; 2] = ["sync:any:svs_pounce_tackle_and_facestab_p0_attacker", "sync:any:svs_pounce_neck_grappler_p0_attacker"];
const H4_SWORD: [&str; 1] = ["sync:sword:svs_ground_back_stab_impale_p0_attacker"];
const H4_SWORD_POUNCE: [&str; 1] = ["sync:sword:svs_pounce_back_stab_impale_p0_attacker"];

/// Which game's assassinations: the pack body, its eye height (wu), its knife.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Set {
    pub body: &'static str,
    pub eye_wu: f32,
    pub knife: &'static str,
}
pub const REACH: Set = Set { body: "body:reach_sync", eye_wu: REACH_EYE_WU, knife: "world:reach_knife" };
pub const H4: Set = Set { body: "body:h4_sync", eye_wu: H4_EYE_WU, knife: "world:h4_knife" };

#[derive(Clone, Copy, Debug)]
pub struct View {
    /// The shared origin (Havok space) and the pair's facing (horizontal unit).
    pub origin: V3,
    pub fwd: V3,
    /// Seconds since the start, and the action's length.
    pub t: f32,
    pub secs: f32,
    /// The set's body's action ("sync:<class>:<label>").
    pub anim: &'static str,
    /// Reach's or Halo 4's.
    pub set: Set,
    /// When the blow lands (s).
    pub strike: f32,
    /// The sword's pack key when it is the Energy Sword's assassination (drawn in his hand).
    pub sword: Option<&'static str>,
    /// The enemy's radius (m): the camera stands back further for big ones.
    pub radius: f32,
    pub id: u32,
}

struct State {
    start: Instant,
    view: View,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static COUNT: AtomicU32 = AtomicU32::new(0);

/// Starts Noble Six's side of an assassination. `victim` and `chief` are feet (Havok space);
/// `sword` is the Energy Sword's pack key when that is in hand. Returns the action's length, or
/// None when the data has no assassinations (older viewmodels_reach.bin): the old first-person
/// assassination then plays.
pub fn start(victim: V3, radius: f32, chief: V3, big: bool, sword: Option<&'static str>, airborne: bool) -> Option<(f32, f32)> {
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    let reach: &[&'static str] = match (sword.is_some(), big, airborne) {
        (true, true, _) => &SWORD_BIG,
        (true, false, true) => &SWORD_POUNCE,
        (true, false, false) => &SWORD,
        (false, true, _) => &BIG,
        (false, false, true) => &POUNCE,
        (false, false, false) => &GROUND,
    };
    let h4: &[&'static str] = match (sword.is_some(), airborne) {
        (true, true) => &H4_SWORD_POUNCE,
        (true, false) => &H4_SWORD,
        (false, true) => &H4_POUNCE,
        (false, false) => &H4_GROUND,
    };
    // Each in turn within a set (the same one twice in a row looks canned).
    let pick = |set: Set, list: &[&'static str]| {
        (0..list.len()).map(|i| list[(n as usize + i) % list.len()]).find_map(|a| Some((set, a, crate::viewmodel::sync_anim(set.body, a)?)))
    };
    let h4_first = !big && crate::combat::rand01() < 0.5;
    let (set, anim, (secs, strike)) = if h4_first {
        pick(H4, h4).or_else(|| pick(REACH, reach))
    } else {
        pick(REACH, reach).or_else(|| if big { None } else { pick(H4, h4) })
    }?;
    let d = [victim[0] - chief[0], 0.0, victim[2] - chief[2]];
    let l = d[0].hypot(d[2]);
    let fwd = if l > 1e-3 { [d[0] / l, 0.0, d[2] / l] } else { [0.0, 0.0, 1.0] };
    let strike = strike.unwrap_or(STRIKE_SECS).min(secs - 0.3).max(0.3);
    let view = View { origin: origin_for(victim, fwd, radius, set), fwd, t: 0.0, secs, anim, set, strike, sword, radius, id: n + 1 };
    log(&format!(
        "SYNC: {} {anim} ({secs:.2} s, blow at {strike:.2} s){}, enemy radius {radius:.2} m{}",
        set.body,
        sword.map_or(String::new(), |s| format!(" with {s}")),
        if big { " (big)" } else { "" }
    ));
    if let Ok(mut st) = STATE.lock() {
        *st = Some(State { start: Instant::now(), view });
    }
    Some((secs, strike))
}

/// Where the shared origin sits for an enemy standing at `feet`.
fn origin_for(feet: V3, fwd: V3, radius: f32, set: Set) -> V3 {
    let k = eye_height() / set.eye_wu;
    let back = (VICTIM_AHEAD_WU * k).max(radius * 0.85);
    [feet[0] - fwd[0] * back, feet[1], feet[2] - fwd[2] * back]
}

fn eye_height() -> f32 {
    crate::viewmodel::eye_height().unwrap_or(1.55)
}

/// The enemy's feet now (until the blow lands, the pair moves with it).
pub fn follow(victim: V3) {
    let Ok(mut st) = STATE.lock() else { return };
    let Some(s) = st.as_mut() else { return };
    if s.start.elapsed().as_secs_f32() < s.view.strike {
        s.view.origin = origin_for(victim, s.view.fwd, s.view.radius, s.view.set);
    }
}

/// The assassination showing now, if any.
pub fn view() -> Option<View> {
    let mut st = STATE.try_lock().ok()?;
    let s = st.as_mut()?;
    let t = s.start.elapsed().as_secs_f32();
    if t >= s.view.secs {
        log(&format!("SYNC: {} played to its end ({t:.2} s)", s.view.anim));
        *st = None;
        return None;
    }
    Some(View { t, ..s.view })
}

pub fn active() -> bool {
    view().is_some()
}

/// Ends it now (death, a load).
pub fn cancel() {
    if let Ok(mut st) = STATE.lock() {
        if let Some(s) = st.take() {
            log(&format!("SYNC: {} cut off at {:.2} s", s.view.anim, s.start.elapsed().as_secs_f32()));
        }
    }
}

struct Cam {
    id: u32,
    from_eye: V3,
    from_fwd: V3,
}

static CAM: Mutex<Option<Cam>> = Mutex::new(None);

/// The assassination camera. `rows` is the game camera's matrix this frame (right, up, forward,
/// position); it is replaced: out of Chief's eyes to the side of the pair, swinging slowly round
/// them while the action plays, and back into his eyes at the end.
pub fn camera(v: &View, rows: &mut [V3; 4]) {
    let Ok(mut cam) = CAM.try_lock() else { return };
    let game_fwd = norm(rows[2]);
    let hand = if dot(cross([0.0, 1.0, 0.0], game_fwd), rows[0]) >= 0.0 { 1.0 } else { -1.0 };
    if cam.as_ref().is_none_or(|c| c.id != v.id) {
        *cam = Some(Cam { id: v.id, from_eye: rows[3], from_fwd: game_fwd });
    }
    let Some(c) = cam.as_ref() else { return };
    // The pair's right (as you'd see it standing behind Chief).
    let r = norm(cross([0.0, 1.0, 0.0], v.fwd));
    let right = [r[0] * hand, r[1] * hand, r[2] * hand];
    let a = (CAM_ANGLE_DEG + CAM_SWING_DEG * (v.t / v.secs.max(0.1))).to_radians();
    let dir = norm([right[0] * a.cos() - v.fwd[0] * a.sin(), 0.0, right[2] * a.cos() - v.fwd[2] * a.sin()]);
    let k = eye_height() / 1.55;
    let target = [v.origin[0] + v.fwd[0] * 0.2, v.origin[1] + LOOK_AT_HEIGHT * k, v.origin[2] + v.fwd[2] * 0.2];
    let dist = CAM_DIST * k + v.radius.min(8.0);
    let mut orbit = [target[0] + dir[0] * dist, target[1] + CAM_HEIGHT * k, target[2] + dir[2] * dist];
    // In front of walls and the ground between the pair and the camera.
    let span = [orbit[0] - target[0], orbit[1] - target[1], orbit[2] - target[2]];
    if let Some(hit) = crate::combat::cast(target, span) {
        let len = dot(span, span).sqrt().max(1e-3);
        let got = dot([hit[0] - target[0], hit[1] - target[1], hit[2] - target[2]], span) / len;
        let keep = ((got - WALL_GAP) / len).clamp(0.15, 1.0);
        orbit = [target[0] + span[0] * keep, target[1] + span[1] * keep, target[2] + span[2] * keep];
    }
    // In from Chief's eyes, and back to where they are now at the end.
    let ease = |x: f32| {
        let x = x.clamp(0.0, 1.0);
        x * x * (3.0 - 2.0 * x)
    };
    let (from_eye, from_fwd, e) = if v.t < v.secs - EASE_SECS {
        (c.from_eye, c.from_fwd, ease(v.t / EASE_SECS))
    } else {
        (rows[3], game_fwd, ease((v.secs - v.t) / EASE_SECS))
    };
    let eye = lerp(from_eye, orbit, e);
    let at = norm([target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]]);
    let fwd = norm(lerp(from_fwd, at, e));
    let r = norm(cross([0.0, 1.0, 0.0], fwd));
    let right = [r[0] * hand, r[1] * hand, r[2] * hand];
    let mut up = norm(cross(fwd, right));
    if up[1] < 0.0 {
        up = [-up[0], -up[1], -up[2]];
    }
    *rows = [right, up, fwd, eye];
}

fn lerp(a: V3, b: V3, t: f32) -> V3 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn norm(v: V3) -> V3 {
    let l = dot(v, v).sqrt();
    if l < 1e-6 { [0.0, 0.0, 1.0] } else { [v[0] / l, v[1] / l, v[2] / l] }
}

/// Test hook (viewmodel.rs offline render): an action showing at a fixed time.
#[cfg(test)]
pub fn test_view(anim: &'static str, t: f32) -> View {
    let fwd = if std::env::var("VMTEST_SYNC_RIGHT").is_ok() { [1.0, 0.0, 0.0] } else { [-1.0, 0.0, 0.0] };
    // VMTEST_SYNC_H4=1: Halo 4's set; VMTEST_SYNC_TERMINAL=1: the Cortana terminal's Chief.
    let set = if std::env::var("VMTEST_SYNC_TERMINAL").is_ok() {
        Set { body: "terminal:chief", eye_wu: H4_EYE_WU, knife: "" }
    } else if std::env::var("VMTEST_SYNC_H4").is_ok() {
        H4
    } else {
        REACH
    };
    // VMTEST_SYNC_BODY=<key>: another body with the same eye height (body:reach_ability, body:h4_ability).
    let set = match std::env::var("VMTEST_SYNC_BODY") {
        Ok(b) => Set { body: Box::leak(b.into_boxed_str()), ..set },
        Err(_) => set,
    };
    View { origin: [-fwd[0] * 0.6, -1.55, 3.0], fwd, t, secs: 2.5, anim, set, strike: STRIKE_SECS, sword: None, radius: 0.4, id: 1 }
}

#[cfg(test)]
mod tests {
    /// SYNCTEST=1: skins body:reach_sync's vertices (bind pose) and lists the ones far from his body,
    /// by mesh and bone (stray "strings" from his hands in the first renders, 2026-11-06).
    #[test]
    fn reach_sync_stray_vertices() {
        if std::env::var("SYNCTEST").is_err() {
            return;
        }
        let pack = crate::vmdata::Pack::load(crate::vmdata::path()).expect("pack");
        // SYNCTEST_KEY=<pack key>: another model (a gun's first-person arms, 2026-11-11).
        let key = std::env::var("SYNCTEST_KEY").unwrap_or_else(|_| "body:reach_sync".into());
        let v = &pack.vms[pack.find(&key).expect("key")];
        let mut pose = v.default_pose();
        // SYNCTEST_ANIM=<action>:<frame>: posed (else the bind pose).
        let posed = std::env::var("SYNCTEST_ANIM").ok();
        if let Some(spec) = &posed {
            let (a, f) = spec.rsplit_once(':').unwrap();
            let anim = &v.anims[*v.actions.get(a).expect("action")];
            anim.apply_base(f.parse().unwrap(), &mut pose);
            for (i, t) in pose.iter().enumerate() {
                let len = (t.t[0] * t.t[0] + t.t[1] * t.t[1] + t.t[2] * t.t[2]).sqrt();
                if len > 0.6 || t.s < 0.5 || t.s > 2.0 || !t.s.is_finite() {
                    println!("node {i} {}: t {:?} s {} (default t {:?} s {})", v.nodes[i].name, t.t, t.s, v.nodes[i].default.t, v.nodes[i].default.s);
                }
            }
        }
        let world = crate::vmdata::world_matrices(v, &pose, &crate::vmdata::IDENTITY);
        let pal = crate::vmdata::skin_palette(v, &world);
        let xf = |m: &crate::vmdata::M4, p: [f32; 3]| {
            [0, 1, 2].map(|j| p[0] * m[0][j] + p[1] * m[1][j] + p[2] * m[2][j] + m[3][j])
        };
        for (mi, m) in v.meshes.iter().enumerate() {
            let mut far = 0;
            let mut bones = std::collections::BTreeMap::new();
            let n = m.vertices.len() / crate::vmdata::VERTEX_SIZE;
            for c in m.vertices.chunks_exact(crate::vmdata::VERTEX_SIZE) {
                let f = |o: usize| f32::from_le_bytes(c[o..o + 4].try_into().unwrap());
                let p = [f(0), f(4), f(8)];
                let (j, w) = (&c[32..36], &c[36..40]);
                let mut s = [0.0f32; 3];
                for k in 0..4 {
                    let wt = w[k] as f32 / 255.0;
                    if wt > 0.0 {
                        let q = xf(&pal[(j[k] as usize).min(pal.len() - 1)], p);
                        for a in 0..3 {
                            s[a] += q[a] * wt;
                        }
                    }
                }
                let d = if posed.is_some() { s[0].abs().max(s[1].abs()).max(s[2].abs()) * 0.05 } else { (s[0] - p[0]).abs() + (s[1] - p[1]).abs() + (s[2] - p[2]).abs() };
                if d > 0.05 {
                    far += 1;
                    for k in 0..4 {
                        if w[k] > 0 {
                            *bones.entry((j[k], v.nodes.get(j[k] as usize).map_or("?".to_string(), |n| n.name.clone()))).or_insert(0) += 1;
                        }
                    }
                }
            }
            let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
            for c in m.vertices.chunks_exact(crate::vmdata::VERTEX_SIZE) {
                let f = |o: usize| f32::from_le_bytes(c[o..o + 4].try_into().unwrap());
                let p = [f(0), f(4), f(8)];
                let (j, w) = (&c[32..36], &c[36..40]);
                let mut s = [0.0f32; 3];
                for k in 0..4 {
                    let wt = w[k] as f32 / 255.0;
                    if wt > 0.0 {
                        let q = xf(&pal[(j[k] as usize).min(pal.len() - 1)], p);
                        for a in 0..3 {
                            s[a] += q[a] * wt;
                        }
                    }
                }
                for a in 0..3 {
                    lo[a] = lo[a].min(s[a]);
                    hi[a] = hi[a].max(s[a]);
                }
            }
            println!("mesh {mi} {}: {n} verts, {far} moved off their bind position; posed box {lo:.3?}..{hi:.3?}; bones {:?}", m.name, bones.iter().take(8).collect::<Vec<_>>());
        }
    }
}
