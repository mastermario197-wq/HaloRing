//! Halo 2's look controls on the right stick. The game never sees the right stick in normal play
//! (input.rs masks it); this turns its follow camera instead, by Halo 2's own rules from the user's
//! globals (matg Player Control):
//! - turn rates: Look Default Yaw Rate 120 deg/s, Pitch Rate 60 deg/s at full stick;
//! - response: the Look Function (6 samples over the stick's travel: 0, .05, .1, .25, .58, 1);
//! - acceleration: past the Look Peg Threshold (0.85) the rate ramps to Look Yaw/Pitch Acceleration
//!   Scale (2.5x) over Look Yaw/Pitch Acceleration Time (0.8 s);
//! - zoomed, the rates shrink by the magnification (as Halo's do);
//! - magnetism (aim assist): with a hostile inside the weapon's magnetism cone and range, Magnetism
//!   Friction (0.6) slows the turn and Magnetism Adhesion (0.7) carries the aim along with the target.
//!
//! The follow camera (ChrCam + 0x60) keeps its view angles at +0x150 (pitch, radians, positive
//! down) and +0x154 (yaw, radians; mouse right = increasing), copied at +0x158 / +0x15c, and
//! +0x160 (pitch); First Person Souls' pitch limits are at +0x258 (up, down). Found 2026-10-23 by
//! turning the camera and diffing the struct (camdebug.rs). The mouse keeps working: this adds to
//! whatever the camera did itself.
//!
//! Settings (halomod_look.txt): enabled=1, sensitivity=1 (times the Halo 2 rates), invert=0,
//! aim_assist=1, fov= (horizontal degrees of the mod's own first-person camera, 60..130; unset:
//! 90 degrees top to bottom, as First Person Souls drew it),
//! vertical=1.75 (up/down speed times Halo 2's, whose 60 deg/s is half its turn rate: "too slow or
//! sluggish" next to First Person Souls, user 2026-11-10; 0.5..3), look_up=85 look_down=70 (degrees;
//! the game's own camera stops at 40 up, 70 down; at 85 down a walking boot swung into the top of
//! the screen, user 2026-11-10: "the legs if look down too much it appears at the top").
//!
//! The mod's own first-person camera (no First Person Souls, 2026-11-10): the follow camera's pitch
//! limits (+0x258 up, +0x25c down; the game's own are -40..70 degrees) are set to look_up /
//! look_down every frame.

use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use retour::GenericDetour;

use crate::combat::V3;
use crate::log;

const PITCH: usize = 0x150;
const YAW: usize = 0x154;
const PITCH_COPY: usize = 0x158;
const YAW_COPY: usize = 0x15c;
const PITCH_COPY_2: usize = 0x160;
const ANGLE_LIMIT: usize = 0x258;

/// Halo 2's Player Control (user's globals.matg).
const YAW_RATE: f32 = 120.0;
const PITCH_RATE: f32 = 60.0;
const LOOK_FUNCTION: [f32; 6] = [0.0, 0.05, 0.1, 0.25, 0.58, 1.0];
const PEG_THRESHOLD: f32 = 0.85;
const ACCEL_TIME: f32 = 0.8;
const ACCEL_SCALE: f32 = 2.5;
const MAGNETISM_FRICTION: f32 = 0.6;
const MAGNETISM_ADHESION: f32 = 0.7;
/// Right stick dead zone (XINPUT_GAMEPAD_RIGHT_THUMB_DEADZONE), rescaled to 0..1 outside it.
const DEAD_ZONE: f32 = 8689.0 / 32767.0;

pub struct Settings {
    pub enabled: bool,
    pub sensitivity: f32,
    pub invert: bool,
    pub aim_assist: bool,
    /// Horizontal field of view of the mod's own first-person camera, degrees; None: First Person
    /// Souls' own view, 90 degrees top to bottom (its camera's fov 1.571), which the legs, the
    /// crosshair's drop and the flashlight were tuned with (user 2026-11-10: "legs feel a bit too big,
    /// crosshairs a bit too low. can we match it with how it looked with erfps2?" at 59 degrees).
    pub fov: Option<f32>,
    /// Up/down speed times Halo 2's.
    pub vertical: f32,
    /// How far up / down the mod's own camera looks, degrees.
    pub look_up: f32,
    pub look_down: f32,
}

pub fn settings() -> &'static Settings {
    static S: OnceLock<Settings> = OnceLock::new();
    S.get_or_init(|| {
        let text = std::fs::read_to_string(crate::paths::settings("look")).unwrap_or_default();
        let get = |k: &str| text.lines().find_map(|l| l.split_once('=').filter(|(a, _)| a.trim() == k).map(|(_, v)| v.trim().to_string()));
        let flag = |k: &str, d: bool| get(k).map_or(d, |v| v != "0" && !v.eq_ignore_ascii_case("false"));
        let s = Settings {
            enabled: flag("enabled", true),
            sensitivity: get("sensitivity").and_then(|v| v.parse().ok()).filter(|v: &f32| *v > 0.0).unwrap_or(1.0),
            invert: flag("invert", false),
            aim_assist: flag("aim_assist", true),
            fov: get("fov").and_then(|v| v.parse().ok()).filter(|v: &f32| v.is_finite()).map(|v: f32| v.clamp(60.0, 130.0)),
            look_up: get("look_up").and_then(|v| v.parse().ok()).filter(|v: &f32| v.is_finite()).unwrap_or(85.0).clamp(30.0, 89.0),
            look_down: get("look_down").and_then(|v| v.parse().ok()).filter(|v: &f32| v.is_finite()).unwrap_or(70.0).clamp(30.0, 89.0),
            vertical: get("vertical").and_then(|v| v.parse().ok()).filter(|v: &f32| v.is_finite()).unwrap_or(1.75).clamp(0.5, 3.0),
        };
        log(&format!(
            "LOOK: Halo 2 look {} (sensitivity {:.2}{}, aim assist {})",
            if s.enabled { "on" } else { "off (the game's own)" },
            s.sensitivity,
            if s.invert { ", inverted" } else { "" },
            if s.aim_assist { "on" } else { "off" }
        ));
        s
    })
}

/// The field of view set in the pause menu's Settings (pausemenu.rs), horizontal degrees (bits; 0:
/// the settings file's), and the screen's shape the camera last had.
static FOV_LIVE: AtomicU32 = AtomicU32::new(0);
static ASPECT: AtomicU32 = AtomicU32::new(0);

/// The mod's camera's horizontal field of view, degrees (None: 90 degrees tall).
pub fn fov() -> Option<f32> {
    match FOV_LIVE.load(Ordering::Relaxed) {
        0 => settings().fov,
        b => Some(f32::from_bits(b)),
    }
}

/// The camera's screen shape (lib.rs, every frame).
pub fn note_aspect(aspect: f32) {
    ASPECT.store(aspect.to_bits(), Ordering::Relaxed);
}

/// The field of view now, horizontal degrees (the default view worked out at this screen's shape).
pub fn fov_degrees() -> f32 {
    fov().unwrap_or_else(|| {
        let a = f32::from_bits(ASPECT.load(Ordering::Relaxed));
        let a = if a > 0.5 && a < 4.0 { a } else { 16.0 / 9.0 };
        (2.0 * (std::f32::consts::FRAC_PI_4.tan() * a).atan()).to_degrees().round()
    })
}

pub const FOV_MIN: f32 = 60.0;
pub const FOV_MAX: f32 = 130.0;

/// Sets the field of view at once (the pause menu's slider).
pub fn set_fov(degrees: f32) {
    FOV_LIVE.store(degrees.clamp(FOV_MIN, FOV_MAX).to_bits(), Ordering::Relaxed);
}

/// Writes the field of view into the look settings (fov=).
pub fn save_fov() {
    crate::paths::set_settings("look", &[("fov", format!("{:.0}", fov_degrees()))]);
}

/// Test hook: a view direction to hold (unit), the reticle's pitch below the view centre
/// (radians), and until when.
static AIM_OVERRIDE: Mutex<Option<(V3, f32, Instant)>> = Mutex::new(None);

/// Holds the view on `dir` (the reticle on it, `pitch_offset` radians below the view centre) for
/// the next 0.3 s; called every frame by a test that tracks a target.
pub fn aim_at(dir: V3, pitch_offset: f32) {
    if let Ok(mut a) = AIM_OVERRIDE.lock() {
        *a = Some((dir, pitch_offset, Instant::now()));
    }
}

fn aim_override() -> Option<(V3, f32)> {
    let a = AIM_OVERRIDE.try_lock().ok()?;
    a.filter(|(_, _, t)| t.elapsed().as_secs_f32() < 0.3).map(|(d, o, _)| (d, o))
}

/// The right stick is Halo's look this frame (input.rs hides it from the game then).
static ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// A hostile for the aim assist, from combat.rs: direction from the eye (unit) and distance (m).
#[derive(Clone, Copy)]
pub struct Target {
    pub id: u64,
    pub dir: V3,
    pub dist: f32,
}

struct State {
    last: Option<Instant>,
    peg_yaw: f32,
    peg_pitch: f32,
    /// The target the aim stuck to last frame, and its direction then (yaw, pitch, radians).
    stuck: Option<(u64, f32, f32)>,
    logged: bool,
    /// Turned since the last report (degrees yaw, pitch; seconds; friction seen).
    turned: (f32, f32, f32, bool),
}
static STATE: Mutex<State> =
    Mutex::new(State { last: None, peg_yaw: 0.0, peg_pitch: 0.0, stuck: None, logged: false, turned: (0.0, 0.0, 0.0, false) });

/// An axis this small next to a pushed one counts as zero (a resting stick drifts a little).
const AXIAL_DEAD_ZONE: f32 = 0.15;

/// Halo 2's turn rates (degrees per second, yaw right and pitch up positive) for a stick position:
/// radial dead zone, the Look Function on the magnitude, and peg acceleration per axis (`peg_*`
/// count seconds held past the threshold). `scale`: sensitivity over magnification.
fn stick_rates(stick: (f32, f32), peg_yaw: &mut f32, peg_pitch: &mut f32, dt: f32, scale: f32) -> (f32, f32) {
    let (mut x, mut y) = stick;
    if x.abs() < AXIAL_DEAD_ZONE && y.abs() > x.abs() * 2.0 {
        x = 0.0;
    }
    if y.abs() < AXIAL_DEAD_ZONE && x.abs() > y.abs() * 2.0 {
        y = 0.0;
    }
    let m = (x * x + y * y).sqrt();
    if m <= DEAD_ZONE {
        *peg_yaw = 0.0;
        *peg_pitch = 0.0;
        return (0.0, 0.0);
    }
    let k = ((m - DEAD_ZONE) / (1.0 - DEAD_ZONE)).min(1.0);
    let r = response(k);
    let (ux, uy) = (x / m, y / m);
    *peg_yaw = if ux.abs() * k > PEG_THRESHOLD { *peg_yaw + dt } else { 0.0 };
    *peg_pitch = if uy.abs() * k > PEG_THRESHOLD { *peg_pitch + dt } else { 0.0 };
    let ay = 1.0 + (ACCEL_SCALE - 1.0) * (*peg_yaw / ACCEL_TIME).min(1.0);
    let ap = 1.0 + (ACCEL_SCALE - 1.0) * (*peg_pitch / ACCEL_TIME).min(1.0);
    (YAW_RATE * ay * scale * r * ux, PITCH_RATE * ap * scale * r * uy)
}

fn response(m: f32) -> f32 {
    let x = m.clamp(0.0, 1.0) * 5.0;
    let i = (x.floor() as usize).min(4);
    LOOK_FUNCTION[i] + (LOOK_FUNCTION[i + 1] - LOOK_FUNCTION[i]) * (x - i as f32)
}

/// Test hook (settings file "viewtrace", development): log the view angles every 5 frames for 600
/// frames; a line "reaim=1" in it lets the follow camera re-aim meanwhile (the old behaviour, to
/// compare). The file is deleted when read.
static TRACE_LEFT: AtomicU32 = AtomicU32::new(0);
static TRACE_REAIM: AtomicBool = AtomicBool::new(false);
static TRACE_NOFACE: AtomicBool = AtomicBool::new(false);

/// During a view trace with "noface=1": the body isn't turned to the view.
pub fn trace_noface() -> bool {
    TRACE_NOFACE.load(Ordering::Relaxed)
}
static TRACE_CHECK: AtomicU32 = AtomicU32::new(0);

/// Render tick (camera_tick): the view trace, when asked for.
pub fn view_trace(pos: V3) {
    if TRACE_CHECK.fetch_add(1, Ordering::Relaxed) % 30 == 0 {
        let path = crate::paths::settings("viewtrace");
        if let Ok(text) = std::fs::read_to_string(&path) {
            let _ = std::fs::remove_file(&path);
            let reaim = text.lines().any(|l| l.trim() == "reaim=1");
            TRACE_REAIM.store(reaim, Ordering::Relaxed);
            TRACE_NOFACE.store(text.lines().any(|l| l.trim() == "noface=1"), Ordering::Relaxed);
            TRACE_LEFT.store(600, Ordering::Relaxed);
            log(&format!(
                "VIEWTRACE: start (follow camera re-aim {}, body {})",
                if reaim { "ON, the old way" } else { "off" },
                if trace_noface() { "NOT turned" } else { "turned to the view" }
            ));
        }
    }
    let left = TRACE_LEFT.load(Ordering::Relaxed);
    if left == 0 {
        return;
    }
    TRACE_LEFT.store(left - 1, Ordering::Relaxed);
    if left == 1 {
        TRACE_REAIM.store(false, Ordering::Relaxed);
        TRACE_NOFACE.store(false, Ordering::Relaxed);
        log("VIEWTRACE: end");
    } else if left % 5 == 0 {
        if let Some((y, p)) = view_angles() {
            // The game's own camera turn input, [[follow cam + 0x60] + 0x90] (x, y).
            let turn = crate::camdebug::follow_cam()
                .map(|fc| unsafe { std::ptr::read_unaligned(fc.add(0x60) as *const *const f32) })
                .filter(|p| !p.is_null())
                .map(|p| unsafe { (std::ptr::read_unaligned((p as *const u8).add(0x90) as *const f32), std::ptr::read_unaligned((p as *const u8).add(0x94) as *const f32)) });
            log(&format!(
                "VIEWTRACE: yaw {:.2} pitch {:.2} at ({:.2}, {:.2}) turn input {}",
                y.to_degrees(),
                p.to_degrees(),
                pos[0],
                pos[2],
                turn.map_or("?".to_string(), |(a, b)| format!("({a:.3}, {b:.3})"))
            ));
        }
    }
}

/// The mod's own first-person camera is in charge (no First Person Souls, no cutscene).
pub fn own_camera() -> bool {
    !crate::external_fps() && !crate::cutscene::playing()
}

/// The view angles: (yaw, pitch) in radians, pitch positive looking down. Our camera's kept angles
/// while it holds them (the game may turn its follow camera again after the update), else the
/// follow camera's.
pub fn view_angles() -> Option<(f32, f32)> {
    if own_camera() && !TRACE_REAIM.load(Ordering::Relaxed) {
        if let Some(h) = held() {
            return Some(h);
        }
    }
    let fc = crate::camdebug::follow_cam()?;
    let rd = |o: usize| unsafe { std::ptr::read_unaligned(fc.add(o) as *const f32) };
    let (y, p) = (rd(YAW), rd(PITCH));
    (y.is_finite() && p.is_finite() && p.abs() < 1.6).then_some((y, p))
}

/// The view direction for (yaw, pitch), the inverse of `angles`.
pub fn view_dir(yaw: f32, pitch: f32) -> V3 {
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    [sy * cp, -sp, cy * cp]
}

fn angles(d: V3) -> (f32, f32) {
    // Same convention as the follow camera: yaw = atan2(x, z), pitch positive looking down.
    (d[0].atan2(d[2]), -d[1].clamp(-1.0, 1.0).asin())
}

fn wrap(a: f32) -> f32 {
    (a + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

/// Every game tick. `stick`: the right stick (raw -1..1, up positive); `gameplay`: normal play
/// (no menus); `targets`: hostiles in the weapon's magnetism range; `magnetism`: the weapon's
/// magnetism cone (degrees); `zoom`: the magnification.
pub fn tick(stick: (f32, f32), gameplay: bool, view_fwd: Option<V3>, targets: &[Target], magnetism: f32, zoom: f32) {
    let s = settings();
    let on = s.enabled && gameplay && !crate::warthog::active();
    ACTIVE.store(on, Ordering::Relaxed);
    let Ok(mut st) = STATE.try_lock() else { return };
    let now = Instant::now();
    let dt = st.last.map_or(0.0, |t| now.duration_since(t).as_secs_f32()).min(0.1);
    st.last = Some(now);
    if !on || dt <= 0.0 {
        st.peg_yaw = 0.0;
        st.peg_pitch = 0.0;
        st.stuck = None;
        clear_rate();
        return;
    }
    let Some(fc) = crate::camdebug::follow_cam() else {
        clear_rate();
        return;
    };
    let rd = |o: usize| unsafe { std::ptr::read_unaligned(fc.add(o) as *const f32) };
    let wr = |o: usize, v: f32| unsafe { std::ptr::write_unaligned(fc.add(o) as *mut f32, v) };
    let (yaw, pitch) = (rd(YAW), rd(PITCH));
    if !yaw.is_finite() || !pitch.is_finite() {
        return;
    }
    if !crate::external_fps() {
        // Our own first-person camera: Halo's pitch range (the game puts its own back now and then).
        wr(ANGLE_LIMIT, -settings().look_up.to_radians());
        wr(ANGLE_LIMIT + 4, settings().look_down.to_radians());
    }
    let (lim_up, lim_down) = (rd(ANGLE_LIMIT), rd(ANGLE_LIMIT + 4));
    let (lim_up, lim_down) = if lim_up.is_finite() && lim_down.is_finite() && lim_up < lim_down {
        (lim_up, lim_down)
    } else {
        (-80f32.to_radians(), 70f32.to_radians())
    };
    if !st.logged {
        st.logged = true;
        log(&format!("LOOK: Halo 2 look drives the camera (pitch limits {:.0}..{:.0} deg)", lim_up.to_degrees(), lim_down.to_degrees()));
    }

    // Test hook (combat.rs "aimtest"): hold the view on a direction.
    if let Some((dir, pitch_offset)) = aim_override() {
        let (ty, tp) = angles(dir);
        let (dy, dp) = (wrap(ty - yaw), (tp - pitch_offset) - pitch);
        drop(st);
        if hook_ready() {
            set_rate(fc, dy / dt, dp / dt);
        } else {
            wr(YAW, wrap(yaw + dy));
            wr(YAW_COPY, wrap(yaw + dy));
            let np = (pitch + dp).clamp(lim_up, lim_down);
            wr(PITCH, np);
            wr(PITCH_COPY, np);
            wr(PITCH_COPY_2, np);
        }
        return;
    }

    let (mut peg_yaw, mut peg_pitch) = (st.peg_yaw, st.peg_pitch);
    let (yaw_rate, pitch_rate) = stick_rates(stick, &mut peg_yaw, &mut peg_pitch, dt, s.sensitivity / zoom.max(1.0));
    let pitch_rate = pitch_rate * s.vertical;
    (st.peg_yaw, st.peg_pitch) = (peg_yaw, peg_pitch);
    let mut dyaw = yaw_rate.to_radians() * dt;
    // Stick up looks up (the camera's pitch grows looking down).
    let mut dpitch = -pitch_rate.to_radians() * dt * if s.invert { -1.0 } else { 1.0 };

    // Magnetism: the nearest hostile inside the cone around the aim.
    let mut adhesion = (0.0, 0.0);
    let mut stuck = None;
    if s.aim_assist && magnetism > 0.0 {
        if let Some(fwd) = view_fwd {
            let cone = magnetism.to_radians();
            let best = targets
                .iter()
                .map(|t| (t, (t.dir[0] * fwd[0] + t.dir[1] * fwd[1] + t.dir[2] * fwd[2]).clamp(-1.0, 1.0).acos()))
                .filter(|(_, a)| *a < cone)
                .min_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((t, a)) = best {
                // Friction: full on the target, none at the cone's edge.
                let f = MAGNETISM_FRICTION * (1.0 - a / cone);
                dyaw *= 1.0 - f;
                dpitch *= 1.0 - f;
                let (ty, tp) = angles(t.dir);
                if let Some((id, py, pp)) = st.stuck {
                    if id == t.id {
                        // Adhesion: follow the target's own movement across the view.
                        let k = MAGNETISM_ADHESION * (1.0 - a / cone);
                        adhesion = (wrap(ty - py) * k, (tp - pp) * k);
                    }
                }
                stuck = Some((t.id, ty, tp));
            }
        }
    }
    st.stuck = stuck;
    // Adhesion never yanks the view: at most 90 degrees a second.
    let cap = 90f32.to_radians() * dt;
    let (ay, ap) = (adhesion.0.clamp(-cap, cap), adhesion.1.clamp(-cap, cap));

    let (dy, dp) = (dyaw + ay, dpitch + ap);
    if dy == 0.0 && dp == 0.0 {
        clear_rate();
        return;
    }
    st.turned.0 += dy.to_degrees();
    st.turned.1 -= dp.to_degrees();
    st.turned.3 |= st.stuck.is_some();
    st.turned.2 += dt;
    if st.turned.2 >= 1.0 {
        log(&format!(
            "LOOK: turned {:+.0} deg yaw, {:+.0} deg pitch in {:.2} s{}",
            st.turned.0,
            st.turned.1,
            st.turned.2,
            if st.turned.3 { " (aim assist on a target)" } else { "" }
        ));
        st.turned = (0.0, 0.0, 0.0, false);
    }
    drop(st);
    if hook_ready() {
        // Applied inside the camera's own update (see angle_step_detour), at this rate.
        set_rate(fc, dy / dt, dp / dt);
        return;
    }
    let ny = wrap(yaw + dy);
    let np = (pitch + dp).clamp(lim_up, lim_down);
    wr(YAW, ny);
    wr(YAW_COPY, ny);
    wr(PITCH, np);
    wr(PITCH_COPY, np);
    wr(PITCH_COPY_2, np);
}

// ---- Turning inside the camera's update ----------------------------------------------------
// With a controller in use, the follow camera re-aims itself every frame from where it sits to
// what it looks at (eldenring.exe+0x3b631b), then adds the game's own turn input and clamps
// (the angle step below). Angles written outside that update are thrown away the next frame, so
// the stick did nothing with a pad connected (2026-10-23; the mouse and a pad-less test worked).
// So the Halo turn is added right after the game's angle step, before the camera places itself.

/// eldenring.exe 1.17.2 (the mod checks the exe's hash): the follow camera's angle step,
/// fn(follow cam, dt seconds, re-aim first). It adds [[cam+0x60]+0x90] (turn input) times
/// cam+0x270 (rad/s) times dt to the angles, then clamps pitch to cam+0x258..0x25c. Found with a
/// hardware write watchpoint on the yaw (camdebug.rs "watch").
const ANGLE_STEP_RVA: usize = 0x3b7bf0;
const ANGLE_STEP_PROLOGUE: [u8; 5] = [0x4c, 0x8b, 0xdc, 0x55, 0x53]; // mov r11, rsp; push rbp; push rbx
type AngleStepFn = unsafe extern "C" fn(*mut u8, f32, u8);
static ANGLE_HOOK: OnceLock<Option<GenericDetour<AngleStepFn>>> = OnceLock::new();

/// The turn the hook applies: rad/s yaw and pitch (f32 bits), the camera, and when it was set.
static RATE_YAW: AtomicU32 = AtomicU32::new(0);
static RATE_PITCH: AtomicU32 = AtomicU32::new(0);
static RATE_CAM: AtomicUsize = AtomicUsize::new(0);
static RATE_AT_MS: AtomicU64 = AtomicU64::new(0);

#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn GetModuleHandleA(name: *const u8) -> *const u8;
}

fn clock_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

fn set_rate(fc: *mut u8, yaw: f32, pitch: f32) {
    RATE_YAW.store(yaw.to_bits(), Ordering::Relaxed);
    RATE_PITCH.store(pitch.to_bits(), Ordering::Relaxed);
    RATE_CAM.store(fc as usize, Ordering::Relaxed);
    RATE_AT_MS.store(clock_ms(), Ordering::Relaxed);
}

fn clear_rate() {
    RATE_AT_MS.store(0, Ordering::Relaxed);
}

/// Installs the hook once; false (and the old direct writes) if the game's code isn't as expected.
fn hook_ready() -> bool {
    ANGLE_HOOK
        .get_or_init(|| unsafe {
            let base = GetModuleHandleA(std::ptr::null());
            if base.is_null() {
                return None;
            }
            let target = base.add(ANGLE_STEP_RVA);
            if std::slice::from_raw_parts(target, ANGLE_STEP_PROLOGUE.len()) != ANGLE_STEP_PROLOGUE {
                log("LOOK: the camera's angle step isn't where 1.17.2 has it; turning the camera directly");
                return None;
            }
            let f: AngleStepFn = std::mem::transmute(target);
            match GenericDetour::<AngleStepFn>::new(f, angle_step_detour).and_then(|h| h.enable().map(|_| h)) {
                Ok(h) => {
                    log("LOOK: turning inside the camera's update (eldenring.exe+0x3b7bf0)");
                    Some(h)
                }
                Err(e) => {
                    log(&format!("LOOK: camera hook failed ({e:?}); turning the camera directly"));
                    None
                }
            }
        })
        .is_some()
}

unsafe extern "C" fn angle_step_detour(cam: *mut u8, dt: f32, reaim: u8) {
    let Some(Some(hook)) = ANGLE_HOOK.get() else { return };
    // Our own first-person camera owns the view angles. With a controller the follow camera turns
    // itself to keep looking at Chief from where it trails behind him, so the view drifted whenever
    // he moved and eased back after he stopped (user, 2026-11-10: "camera feels a bit funky",
    // "walking feels like a drunk person", "camera turn with no right stick input"). Each update
    // starts from the angles the player last aimed at; only the mouse (the game's own turn step)
    // and the right stick (Halo look, below) turn them.
    let own = own_camera() && !TRACE_REAIM.load(Ordering::Relaxed) && !cam.is_null() && crate::camdebug::follow_cam() == Some(cam);
    let reaim = if own { 0 } else { reaim };
    if own {
        restore_held(cam);
    }
    unsafe { angle_step_inner(hook, cam, dt, reaim) };
    if own {
        hold(cam);
    }
}

/// The view angles the player aimed at: (yaw, pitch) bits and when they were kept (ms).
static HELD_YAW: AtomicU32 = AtomicU32::new(0);
static HELD_PITCH: AtomicU32 = AtomicU32::new(0);
static HELD_AT_MS: AtomicU64 = AtomicU64::new(0);
/// Kept angles older than this (a load, a cutscene, a menu that stops the camera) are the game's again.
const HELD_FRESH_MS: u64 = 250;

fn held() -> Option<(f32, f32)> {
    let at = HELD_AT_MS.load(Ordering::Relaxed);
    if at == 0 || clock_ms().saturating_sub(at) > HELD_FRESH_MS {
        return None;
    }
    Some((f32::from_bits(HELD_YAW.load(Ordering::Relaxed)), f32::from_bits(HELD_PITCH.load(Ordering::Relaxed))))
}

fn restore_held(cam: *mut u8) {
    let Some((y, p)) = held() else { return };
    let wr = |o: usize, v: f32| unsafe { std::ptr::write_unaligned(cam.add(o) as *mut f32, v) };
    wr(YAW, y);
    wr(YAW_COPY, y);
    wr(PITCH, p);
    wr(PITCH_COPY, p);
    wr(PITCH_COPY_2, p);
}

fn hold(cam: *mut u8) {
    let rd = |o: usize| unsafe { std::ptr::read_unaligned(cam.add(o) as *const f32) };
    let (y, p) = (rd(YAW), rd(PITCH));
    if y.is_finite() && p.is_finite() && p.abs() < 1.6 {
        HELD_YAW.store(y.to_bits(), Ordering::Relaxed);
        HELD_PITCH.store(p.to_bits(), Ordering::Relaxed);
        HELD_AT_MS.store(clock_ms(), Ordering::Relaxed);
    }
}

/// The game's angle step, then the Halo turn at the rate look::tick set.
unsafe fn angle_step_inner(hook: &GenericDetour<AngleStepFn>, cam: *mut u8, dt: f32, reaim: u8) {
    if !crate::external_fps() && !cam.is_null() {
        // Our own first-person camera: Halo's pitch range before the game clamps its own turn (mouse).
        unsafe {
            std::ptr::write_unaligned(cam.add(ANGLE_LIMIT) as *mut f32, -settings().look_up.to_radians());
            std::ptr::write_unaligned(cam.add(ANGLE_LIMIT + 4) as *mut f32, settings().look_down.to_radians());
        }
    }
    unsafe { hook.call(cam, dt, reaim) };
    let at = RATE_AT_MS.load(Ordering::Relaxed);
    // Only the follow camera the rate was computed for, and only while the rate is fresh.
    if at == 0 || cam as usize != RATE_CAM.load(Ordering::Relaxed) || clock_ms().saturating_sub(at) > 150 || !(dt > 0.0 && dt < 0.25) {
        return;
    }
    let (ry, rp) = (f32::from_bits(RATE_YAW.load(Ordering::Relaxed)), f32::from_bits(RATE_PITCH.load(Ordering::Relaxed)));
    if ry == 0.0 && rp == 0.0 {
        return;
    }
    let rd = |o: usize| unsafe { std::ptr::read_unaligned(cam.add(o) as *const f32) };
    let wr = |o: usize, v: f32| unsafe { std::ptr::write_unaligned(cam.add(o) as *mut f32, v) };
    let (yaw, pitch) = (rd(YAW), rd(PITCH));
    if !yaw.is_finite() || !pitch.is_finite() {
        return;
    }
    let (lim_up, lim_down) = (rd(ANGLE_LIMIT), rd(ANGLE_LIMIT + 4));
    let (lim_up, lim_down) =
        if lim_up.is_finite() && lim_down.is_finite() && lim_up < lim_down { (lim_up, lim_down) } else { (-80f32.to_radians(), 70f32.to_radians()) };
    let ny = wrap(yaw + ry * dt);
    let np = (pitch + rp * dt).clamp(lim_up, lim_down);
    wr(YAW, ny);
    wr(YAW_COPY, ny);
    wr(PITCH, np);
    wr(PITCH_COPY, np);
    wr(PITCH_COPY_2, np);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Degrees turned holding `stick` for `secs` at 60 frames a second.
    fn turn(stick: (f32, f32), secs: f32) -> (f32, f32) {
        let (mut py, mut pp, mut total) = (0.0, 0.0, (0.0, 0.0));
        let dt = 1.0 / 60.0;
        for _ in 0..(secs / dt).round() as usize {
            let (y, p) = stick_rates(stick, &mut py, &mut pp, dt, 1.0);
            total.0 += y * dt;
            total.1 += p * dt;
        }
        total
    }

    #[test]
    fn full_stick_accelerates_like_halo_2() {
        // 120 deg/s ramping to 2.5x over 0.8 s: 0.8 s at 1.75x average, then 0.2 s at 300 deg/s.
        let (yaw, pitch) = turn((1.0, 0.0), 1.0);
        assert!((yaw - 228.0).abs() < 4.0, "yaw {yaw}");
        assert_eq!(pitch, 0.0);
        // Pitch: half the yaw rate.
        let (_, pitch) = turn((0.0, 1.0), 0.5);
        assert!((pitch - 0.5 * 60.0 * (1.0 + 1.5 * 0.25 / 0.8 * 0.5 / 0.5)).abs() < 8.0, "pitch {pitch}");
    }

    #[test]
    fn look_function_is_gentle_until_the_edge() {
        // Half stick: the Look Function's 0.05..0.1 stretch, about 10 deg/s.
        let (yaw, _) = turn((0.5, 0.0), 1.0);
        assert!(yaw > 6.0 && yaw < 14.0, "yaw {yaw}");
        // Inside the dead zone: nothing.
        assert_eq!(turn((0.2, 0.1), 1.0), (0.0, 0.0));
    }

    #[test]
    fn resting_drift_on_the_other_axis_is_ignored() {
        let (_, pitch) = turn((1.0, -0.06), 1.0);
        assert_eq!(pitch, 0.0);
    }
}
