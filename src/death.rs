//! Halo 2's death (user, 2026-10-24: "die a halo death (3rd person ragdoll death cam) and it also
//! plays the death sound"). When Chief dies: his death line (combat dialogue `death`, or
//! `fall_death` after a hard landing), the first-person arms and legs go, his whole body is drawn
//! where he fell (Halo 2's airborne_dead while falling, then landing_dead on the ground: there is no
//! ragdoll physics here), and the camera pulls out behind and above him, slowly circling, until the
//! game brings him back.
//!
//! Game thread: `tick`. Camera task: `camera`. Renderer: `view`.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use eldenring::cs::PlayerIns;

use crate::combat::V3;
use crate::log;

/// What the camera and the renderer need.
#[derive(Clone, Copy, Debug)]
pub struct View {
    /// The body's feet (Havok space, follows the game's falling body).
    pub pos: V3,
    /// Facing at death (radians, the legs' convention: dir = (cos, 0, sin)).
    pub yaw: f32,
    /// Seconds since death.
    pub t: f32,
    /// Seconds since the body came to rest (None while falling).
    pub landed: Option<f32>,
    /// Which death this is (counts up).
    pub id: u32,
}

/// Seconds for the camera to pull out from Chief's eyes.
const PULL_SECS: f32 = 1.3;
/// The death camera: this far from the body, looking down at it this steeply, at this point.
const CAM_DIST: f32 = 3.4;
const CAM_PITCH_DEG: f32 = 30.0;
const LOOK_AT_HEIGHT: f32 = 0.45;
/// Falling faster than this (m/s) at death: Chief's fall death line.
const FALL_DEATH_SPEED: f32 = 12.0;

struct State {
    start: Instant,
    pos: V3,
    yaw: f32,
    last_y: f32,
    still_since: Option<Instant>,
    landed_at: Option<Instant>,
    id: u32,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static DEATHS: AtomicU32 = AtomicU32::new(0);
/// Feet height and time last frame while alive (for the fall speed at death).
static LAST_ALIVE: Mutex<Option<(f32, Instant)>> = Mutex::new(None);
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The last damage before death was a hard landing (picks the fall death line).
static FALL_DEATH: AtomicBool = AtomicBool::new(false);

/// The death camera is showing.
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// Called with the cause of every hit Chief takes (lib.rs halo_damage).
pub fn note_damage(why: &str) {
    FALL_DEATH.store(why == "hard landing", Ordering::Relaxed);
}

/// Test hook: the "deathtest" settings file (deleted when read) shows the death camera, body and
/// sound for its number of seconds (default 8) without Chief dying.
fn fake_death() -> bool {
    static UNTIL: Mutex<Option<Instant>> = Mutex::new(None);
    static CHECKED: Mutex<Option<Instant>> = Mutex::new(None);
    let Ok(mut until) = UNTIL.try_lock() else { return false };
    // The settings files are looked at twice a second.
    let check = CHECKED.try_lock().is_ok_and(|mut c| {
        let due = c.is_none_or(|t| t.elapsed().as_secs_f32() >= 0.5);
        if due {
            *c = Some(Instant::now());
        }
        due
    });
    if !check {
        return until.is_some_and(|t| Instant::now() < t);
    }
    // Test hook: the "killme" settings file (deleted when read) kills Chief for real, through
    // Halo 2 vitality and the game's own death and respawn.
    // With a number in it ("killme" = 40), Chief only takes that many Halo points (HUD checks).
    let kill = crate::paths::settings("killme");
    if std::path::Path::new(&kill).exists() {
        let text = std::fs::read_to_string(&kill).unwrap_or_default();
        let _ = std::fs::remove_file(&kill);
        match text.trim().parse::<f32>() {
            Ok(points) if points > 0.0 => {
                log(&format!("DEATH TEST: hurting Chief by {points} Halo points"));
                crate::halo_damage(points, "test hurt");
            }
            _ => {
                log("DEATH TEST: killing Chief");
                crate::halo_damage(10_000.0, "test kill");
            }
        }
    }
    let file = crate::paths::settings("deathtest");
    if let Ok(text) = std::fs::read_to_string(&file) {
        let _ = std::fs::remove_file(&file);
        let secs = text.trim().parse::<f32>().unwrap_or(8.0).clamp(1.0, 60.0);
        log(&format!("DEATH TEST: pretending Chief died for {secs} s"));
        *until = Some(Instant::now() + std::time::Duration::from_secs_f32(secs));
    }
    match *until {
        Some(t) if Instant::now() < t => true,
        Some(_) => {
            *until = None;
            false
        }
        None => false,
    }
}

pub fn view() -> Option<View> {
    let st = STATE.try_lock().ok()?;
    let s = st.as_ref()?;
    let now = Instant::now();
    Some(View {
        pos: s.pos,
        yaw: s.yaw,
        t: now.duration_since(s.start).as_secs_f32(),
        landed: s.landed_at.map(|t| now.duration_since(t).as_secs_f32()),
        id: s.id,
    })
}

pub fn tick() {
    let Ok(mut st) = STATE.try_lock() else { return };
    let Ok(player) = (unsafe { PlayerIns::local_player() }) else {
        // Loading (respawning): over.
        if st.take().is_some() {
            log("DEATH: over (loading)");
        }
        ACTIVE.store(false, Ordering::Relaxed);
        return;
    };
    let chr = &player.chr_ins;
    let dead = chr.modules.data.hp <= 0 || chr.chr_flags1c5.death_flag() || fake_death();
    let p = &chr.modules.physics.position;
    let pos = [p.0, p.1, p.2];
    let now = Instant::now();
    match (dead, st.as_mut()) {
        (true, None) => {
            // Facing: where the camera looked.
            let yaw = crate::combat::camera_snap().map_or(0.0, |c| c.fwd[2].atan2(c.fwd[0]));
            let falling = LAST_ALIVE.try_lock().ok().and_then(|l| *l).is_some_and(|(y, t)| {
                let dt = now.duration_since(t).as_secs_f32();
                dt > 0.001 && dt < 0.5 && (y - pos[1]) / dt > FALL_DEATH_SPEED
            });
            let fall = FALL_DEATH.load(Ordering::Relaxed) || falling;
            log(&format!("DEATH: Chief died{}; death camera", if fall { " (fall)" } else { "" }));
            crate::sound::play(if fall { "player:fall_death" } else { "player:death" }, crate::sound::At::Head, 1.0);
            let id = DEATHS.fetch_add(1, Ordering::Relaxed) + 1;
            *st = Some(State { start: now, pos, yaw, last_y: pos[1], still_since: None, landed_at: None, id });
            ACTIVE.store(true, Ordering::Relaxed);
        }
        (true, Some(s)) => {
            // The body follows the game's (hidden) body as it falls; at rest once it stops dropping.
            let dy = pos[1] - s.last_y;
            s.last_y = pos[1];
            s.pos = pos;
            if s.landed_at.is_none() {
                if dy.abs() < 0.01 {
                    let since = *s.still_since.get_or_insert(now);
                    if now.duration_since(since).as_secs_f32() > 0.15 {
                        s.landed_at = Some(now);
                    }
                } else {
                    s.still_since = None;
                }
            }
        }
        (false, Some(_)) => {
            log("DEATH: over (alive again)");
            *st = None;
            ACTIVE.store(false, Ordering::Relaxed);
        }
        (false, None) => {
            if let Ok(mut l) = LAST_ALIVE.try_lock() {
                *l = Some((pos[1], now));
            }
        }
    }
}

struct Cam {
    id: u32,
    /// Where the camera was and looked when Chief died.
    from_eye: V3,
    from_fwd: V3,
    /// The orbit's heading (radians), turned by the look stick when the game turns its camera.
    yaw: f32,
    /// The forward this module wrote last frame (to tell whether the game rewrote the camera).
    written: V3,
}

static CAM: Mutex<Option<Cam>> = Mutex::new(None);

fn norm(v: V3) -> V3 {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
    [v[0] / n, v[1] / n, v[2] / n]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The death camera. `rows` is the game camera's matrix as it stands this frame (right, up,
/// forward, position); it is replaced. Pulls out of Chief's eyes to CAM_DIST behind and above
/// the body, looking down at it; turning the camera (look stick or mouse) circles it.
pub fn camera(d: &View, rows: &mut [V3; 4]) {
    let Ok(mut cam) = CAM.try_lock() else { return };
    let game_fwd = norm(rows[2]);
    // Which way is right relative to up x forward (keeps the game's handedness).
    let hand = if dot(cross([0.0, 1.0, 0.0], game_fwd), rows[0]) >= 0.0 { 1.0 } else { -1.0 };
    if cam.as_ref().is_none_or(|c| c.id != d.id) {
        *cam = Some(Cam { id: d.id, from_eye: rows[3], from_fwd: game_fwd, yaw: game_fwd[2].atan2(game_fwd[0]), written: [0.0; 3] });
    }
    let Some(c) = cam.as_mut() else { return };
    // The game rebuilt its camera this frame (it does each frame): its heading is the orbit's.
    if dot(game_fwd, c.written) < 0.99999 && (game_fwd[0].abs() + game_fwd[2].abs()) > 0.05 {
        c.yaw = game_fwd[2].atan2(game_fwd[0]);
    }
    let (sp, cp) = (-CAM_PITCH_DEG.to_radians()).sin_cos();
    let orbit_fwd = [cp * c.yaw.cos(), sp, cp * c.yaw.sin()];
    let target = [d.pos[0], d.pos[1] + LOOK_AT_HEIGHT, d.pos[2]];
    let mut orbit_eye = [target[0] - orbit_fwd[0] * CAM_DIST, target[1] - orbit_fwd[1] * CAM_DIST, target[2] - orbit_fwd[2] * CAM_DIST];
    orbit_eye[1] = orbit_eye[1].max(d.pos[1] + 0.3);
    let k = (d.t / PULL_SECS).clamp(0.0, 1.0);
    let e = k * k * (3.0 - 2.0 * k);
    let eye = [
        c.from_eye[0] + (orbit_eye[0] - c.from_eye[0]) * e,
        c.from_eye[1] + (orbit_eye[1] - c.from_eye[1]) * e,
        c.from_eye[2] + (orbit_eye[2] - c.from_eye[2]) * e,
    ];
    // Look from the camera at the body once pulled out; on the way, turn there from the old view.
    let at_body = norm([target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]]);
    let fwd = norm([
        c.from_fwd[0] + (at_body[0] - c.from_fwd[0]) * e,
        c.from_fwd[1] + (at_body[1] - c.from_fwd[1]) * e,
        c.from_fwd[2] + (at_body[2] - c.from_fwd[2]) * e,
    ]);
    let r = norm(cross([0.0, 1.0, 0.0], fwd));
    let right = [r[0] * hand, r[1] * hand, r[2] * hand];
    let mut up = norm(cross(fwd, right));
    if up[1] < 0.0 {
        up = [-up[0], -up[1], -up[2]];
    }
    *rows = [right, up, fwd, eye];
    c.written = fwd;
}
