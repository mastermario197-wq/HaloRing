//! Master Chief's first-person arms and guns: the converted Halo 2 viewmodels (vmdata.rs), animated
//! with Halo 2's own first-person animations and drawn by our own D3D12 pass inside hudhook's frame,
//! under the HUD (vendor/hudhook/src/dx12_pass.rs).
//!
//! Threads: the weapon logic (input thread) sends events (`event`); the HUD's before_render (render
//! thread) says whether the viewmodel should show (`set_visible`); the pass itself runs on the render
//! thread and owns all GPU state. The pack loads on a background thread at start.
//!
//! The viewmodel lives in camera space, like Halo's: Halo axes (X forward, Y left, Z up) map to the
//! view (X right, Y up, Z forward), with Halo 2's 70 degree field of view (Chief's bipd "Camera Field
//! of View"), its own depth buffer and near plane, so it always draws over the world.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use hudhook::dx12_pass::Dx12PassContext;
use hudhook::util::{create_barrier, drop_barrier, try_out_err_blob, try_out_ptr, Fence};
use hudhook::windows::core::{s, Interface, PCSTR};
use hudhook::windows::Win32::Foundation::RECT;
use hudhook::windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use hudhook::windows::Win32::Graphics::Direct3D::*;
use hudhook::windows::Win32::Graphics::Direct3D12::*;
use hudhook::windows::Win32::Graphics::Dxgi::Common::*;

use crate::log;
use crate::vmdata::{self, Pack, Trs, M4};

// ---------------------------------------------------------------------------- settings

/// Chief's camera field of view (bipd objects\characters\masterchief\masterchief), horizontal.
const DEFAULT_FOV_DEG: f32 = 70.0;
/// Body set back behind the view by default (metres): `legs_back=` in halomod_viewmodel.txt.
/// 0.12 (user, 2026-10-23: "the legs are a bit too forward"), then 0.25 ("still a bit too forward").
const DEFAULT_LEGS_BACK: f32 = 0.25;
fn settings_path() -> String {
    crate::paths::settings("viewmodel")
}
/// Near/far planes of the viewmodel's own projection, in Halo world units.
const NEAR: f32 = 0.005;
const FAR: f32 = 4.0;
/// Halo 2's player run speed (matg/bipd: 2.25 wu/s = 6.86 m/s), for the walk-bob overlay.
const RUN_SPEED_MPS: f32 = 6.86;
/// Bones per draw (Noble Six has 82: his fingers past 64 stretched into strings, 2026-11-06; Halo 4's
/// Chief has 120: his fingers past 96 did the same in his assassinations, 2026-11-11).
const MAX_BONES: usize = 128;

struct Settings {
    fov_deg: f32,
    enabled: bool,
    /// Chief's legs when looking down.
    legs: bool,
    /// How far behind the view the body sits (metres; the user found Halo 2's placement put the
    /// legs too far forward, 2026-10-24).
    legs_back: f32,
    /// Copy the game's depth each frame (hooks Direct3D at start); depth=0 turns it off.
    depth: bool,
    /// The Halo ring in the sky, and its compass direction (degrees).
    ring: bool,
    ring_azimuth: f32,
}

fn settings() -> &'static Settings {
    static S: OnceLock<Settings> = OnceLock::new();
    S.get_or_init(|| {
        let text = std::fs::read_to_string(settings_path()).unwrap_or_default();
        let get = |k: &str| {
            text.lines().find_map(|l| {
                let (a, b) = l.split_once('=')?;
                (a.trim() == k).then(|| b.trim().to_string())
            })
        };
        Settings {
            fov_deg: get("fov").and_then(|v| v.parse().ok()).filter(|v: &f32| *v > 20.0 && *v < 140.0).unwrap_or(DEFAULT_FOV_DEG),
            enabled: get("enabled").map_or(true, |v| v != "0" && v != "false"),
            legs: get("legs").map_or(true, |v| v != "0" && v != "false"),
            legs_back: get("legs_back").and_then(|v| v.parse().ok()).filter(|v: &f32| v.abs() < 1.0).unwrap_or(DEFAULT_LEGS_BACK),
            depth: get("depth").map_or(true, |v| v != "0" && v != "false"),
            // Off unless asked for (user, 2026-10-24: "remove the halo ring, it doesnt look good").
            ring: get("ring").is_some_and(|v| v == "1" || v == "true"),
            ring_azimuth: get("ring_azimuth").and_then(|v| v.parse().ok()).unwrap_or(35.0),
        }
    })
}

// ---------------------------------------------------------------------------- shared state

/// Whether to hook Direct3D for the game's depth (halomod_viewmodel.txt `depth=0` says no).
pub fn depth_wanted() -> bool {
    settings().enabled && settings().depth
}

/// Things the weapon logic tells the viewmodel.
#[derive(Clone, Copy, Debug)]
pub enum Ev {
    Fire { left: bool },
    Reload { empty: bool },
    /// Shell-by-shell reload started (Shotgun).
    ReloadShells,
    Melee,
    Throw,
}

static EVENTS: Mutex<Vec<Ev>> = Mutex::new(Vec::new());
static VISIBLE: AtomicBool = AtomicBool::new(false);
static PACK: OnceLock<Option<Arc<Pack>>> = OnceLock::new();
static DRAWN_FRAMES: AtomicU32 = AtomicU32::new(0);
static GPU_FAILED: AtomicBool = AtomicBool::new(false);

/// True while Chief's arms can be drawn (models loaded, GPU not failed). The player's own Elden Ring
/// body and weapons are hidden then, so only the Halo 2 viewmodel shows.
pub fn active() -> bool {
    settings().enabled && matches!(PACK.get(), Some(Some(_))) && !GPU_FAILED.load(Ordering::Relaxed)
}

pub fn event(e: Ev) {
    if let Ok(mut q) = EVENTS.lock() {
        if q.len() < 64 {
            q.push(e);
        }
    }
}

/// Set by the HUD every frame: true while the HUD draws and the player isn't zoomed.
pub fn set_visible(v: bool) {
    VISIBLE.store(v, Ordering::Relaxed);
}

/// Loads viewmodels.bin on a background thread and installs the D3D12 pass.
pub fn start() {
    if !settings().enabled {
        log("VIEWMODEL: disabled by halomod_viewmodel.txt");
        return;
    }
    std::thread::spawn(|| {
        let t = Instant::now();
        let pack = match crate::mapped::with_retries("VIEWMODEL", 12, 5, || Pack::load(vmdata::path())) {
            Ok(p) => {
                log(&format!(
                    "VIEWMODEL: loaded {} Halo 2 viewmodels, {} textures in {:.2} s",
                    p.vms.len(),
                    p.textures.len(),
                    t.elapsed().as_secs_f32()
                ));
                Some(Arc::new(p))
            }
            Err(e) => {
                log(&format!("VIEWMODEL: could not load {} ({e}); run H2Convert viewmodel. No gun models.", vmdata::path()));
                None
            }
        };
        let _ = PACK.set(pack);
    });
    install_pass();
}

/// The D3D12 pass under the ImGui HUD: Halo's main menu behind the title first (titlevideo.rs), then
/// the models (nothing until the pack has loaded). Installed early, the title shows at once.
pub fn install_pass() {
    static DONE: std::sync::Once = std::sync::Once::new();
    DONE.call_once(|| {
        hudhook::dx12_pass::set_pre_imgui_pass(|ctx| {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crate::titlevideo::pass(ctx)));
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pass(ctx)));
        });
        log("VIEWMODEL: D3D12 pass installed (pre-ImGui)");
    });
}

// ---------------------------------------------------------------------------- animation

/// Gun state the animations follow each frame.
#[derive(Clone, Copy, Default)]
struct GunState {
    reloading: bool,
    overheated: bool,
    /// Plasma Pistol charge, 0..1.
    charge: f32,
    /// Rounds loaded, and what the magazine will hold once a reload completes (ammunition overlay).
    rounds: u32,
    refill: u32,
    /// Battery weapons' charge left, 0..1 (the energy sword shows only its hilt at 0).
    battery: f32,
}

impl GunState {
    fn of(g: &crate::weapons::GunSnap, reloading: bool) -> GunState {
        let d = crate::weapons::def(g.weapon);
        GunState {
            reloading,
            overheated: g.overheated,
            charge: g.charge,
            rounds: g.mag,
            refill: (g.mag + g.reserve).min(d.mag.max(g.mag)),
            battery: if d.uses_battery() { g.battery } else { 1.0 },
        }
    }
}

/// Halo 2's first-person sway inputs (first_person_weapons, function_166d75): the turn rate and the
/// view-relative velocity, each spring-smoothed into -1..1, and the view pitch in radians.
#[derive(Clone, Copy, Default)]
struct Sway {
    turn: f32,
    pitch: f32,
    vel_forward: f32,
    vel_left: f32,
}

impl Sway {
    /// The left gun is the right one mirrored, so sideways sway flips with it.
    fn mirrored(self) -> Sway {
        Sway { turn: -self.turn, vel_left: -self.vel_left, ..self }
    }
}

/// Moves `pos` toward `target` as fast as an acceleration and speed limit allow, arriving without
/// overshoot (the shape of Halo 2's sway springs, function_11eed0). Result stays in -1..1.
fn spring(pos: &mut f32, vel: &mut f32, target: f32, accel: f32, max_speed: f32, dt: f32) {
    if dt <= 0.0 {
        return;
    }
    let d = target - *pos;
    if d.abs() < 1e-4 && vel.abs() < 1e-3 {
        *pos = target.clamp(-1.0, 1.0);
        *vel = 0.0;
        return;
    }
    let desired = (2.0 * accel * d.abs()).sqrt().min(max_speed) * d.signum();
    *vel += (desired - *vel).clamp(-accel * dt, accel * dt);
    let step = *vel * dt;
    // Don't step past the target.
    *pos = if step.abs() > d.abs() && step.signum() == d.signum() { target } else { *pos + step };
    *pos = pos.clamp(-1.0, 1.0);
}

struct Hand {
    vm: usize,
    weapon: usize,
    dual: bool,
    mirrored: bool,
    anim: usize,
    label: &'static str,
    start: Instant,
    looping: bool,
    /// Crossfade from the pose shown when this action started.
    from: Option<(Vec<Trs>, Instant, f32)>,
    pose: Vec<Trs>,
    melee_alt: bool,
    /// Gun state seen last frame (overheat edges, the charge behind a shot).
    was_overheated: bool,
    last_charge: f32,
    /// Muzzle flash particles, and the last shot (for the flash's light).
    particles: Vec<Particle>,
    last_fire: Option<Instant>,
    /// Idle poses: seconds standing still with the gun idle, and when the next pose is due.
    idle_for: f32,
    idle_due: f32,
    last_update: Instant,
    /// The animation whose sound events have played up to `sound_frame`.
    sound_of: Option<(usize, Instant)>,
    sound_frame: f32,
    /// Energy sword: the blade has lit since the draw began.
    ignited: bool,
    /// Generated sprint (guns whose game has none): how far in (0..1), the loop clock (s), the
    /// Reach gun it copies (looked up once), and the view-space move it makes this frame.
    sprint_w: f32,
    sprint_t: f32,
    sprint_src: Option<Option<usize>>,
    sprint_root: M4,
}

/// Energy sword: the blade stays dark while Chief draws the hilt and lights at the wrist flick, with
/// Halo 2's plasma flash (the weapon's ready effect, blade_activate_fp, is delayed 0.5 s) and its
/// ready sound (user, 2026-10-24: "its invisible till chief flicks his wrist and then it pops up in
/// a plasma flash").
const SWORD_IGNITE_SECS: f32 = 0.5;

impl Hand {
    fn new(pack: &Pack, vm: usize, weapon: usize, dual: bool, mirrored: bool, overheated: bool) -> Option<Hand> {
        let v = &pack.vms[vm];
        let mut h = Hand {
            vm,
            weapon,
            dual,
            mirrored,
            anim: v.action(dual, "idle")?,
            label: "idle",
            start: Instant::now(),
            looping: true,
            from: None,
            pose: v.default_pose(),
            melee_alt: false,
            was_overheated: overheated,
            last_charge: 0.0,
            particles: Vec::new(),
            last_fire: None,
            idle_for: 0.0,
            idle_due: 0.0,
            last_update: Instant::now(),
            sound_of: None,
            sound_frame: -1.0,
            ignited: true,
            sprint_w: 0.0,
            sprint_t: 0.0,
            sprint_src: None,
            sprint_root: vmdata::IDENTITY,
        };
        if !(overheated && h.play(pack, "ready_overheated", 0.0)) {
            h.play(pack, "ready", 0.0);
        }
        Some(h)
    }

    /// Starts an action if this graph has it (with fallbacks); false if it doesn't.
    fn play(&mut self, pack: &Pack, label: &'static str, fade: f32) -> bool {
        let v = &pack.vms[self.vm];
        let Some(a) = v.action(self.dual, label) else { return false };
        self.from = (fade > 0.0).then(|| (self.pose.clone(), Instant::now(), fade));
        self.anim = a;
        self.label = label;
        self.start = Instant::now();
        if label.starts_with("ready") {
            self.ignited = false;
        }
        self.looping = matches!(label, "idle" | "reload_continue_full" | "overheated" | "overcharged" | "vent_loop")
            || label.starts_with("sprint_loop");
        true
    }

    /// Plays the first of `labels` this graph has.
    fn play_any(&mut self, pack: &Pack, labels: &[&'static str], fade: f32) -> bool {
        labels.iter().any(|l| self.play(pack, l, fade))
    }

    fn fire(&mut self, pack: &Pack) {
        if crate::weapons::def(self.weapon).is_melee() {
            // Energy Sword: a lunge when an enemy is in reach (red reticle), else alternating strikes.
            if !(crate::combat::RETICLE_RED.load(Ordering::Relaxed) && self.play(pack, "melee_lunge", 0.05)) {
                // The Gravity Hammer's trigger is its full swing ("melee_lunge_unaimed": wind-up,
                // slam, recovery); its melee_strike is the quick butt bash (B), whose swing is over
                // in 0.15 s off screen (user, 2026-11-07: "it doesnt actually swing but rather just
                // plays its melee animation").
                let hammer = crate::weapons::def(self.weapon).class == "hammer";
                if !(hammer && self.play(pack, "melee_lunge_unaimed", 0.05)) {
                    self.melee(pack);
                }
            }
            return;
        }
        // The Plasma Pistol's charged shot has its own animation.
        if !(self.last_charge >= 0.999 && self.play(pack, "fire_2", 0.0)) {
            self.play(pack, "fire_1", 0.0);
        }
        let now = Instant::now();
        self.last_fire = Some(now);
        self.particles.retain(|p| now.saturating_duration_since(p.start).as_secs_f32() < 0.5);
        self.particles.extend(new_particles(pack, self.vm, now));
    }

    fn melee(&mut self, pack: &Pack) {
        let second = self.melee_alt;
        self.melee_alt = !self.melee_alt;
        if !(second && self.play(pack, "melee_strike_2", 0.05)) {
            self.play(pack, "melee_strike_1", 0.05);
        }
    }

    /// The animation's sound events (reload clicks, melee swings, idle fidgets) passed since last
    /// frame; a looping animation's wrap counts.
    fn play_sounds(&mut self, a: &vmdata::Anim, frame: f32) {
        if self.sound_of != Some((self.anim, self.start)) {
            self.sound_of = Some((self.anim, self.start));
            self.sound_frame = -1.0;
        }
        let prev = self.sound_frame;
        self.sound_frame = frame;
        if a.sounds.is_empty() || frame == prev {
            return;
        }
        let key = format!("weapon:{}:anim", crate::weapons::def(self.weapon).key);
        for &(index, at) in &a.sounds {
            let f = at as f32;
            let passed = if frame > prev { f > prev && f <= frame } else { f > prev || f <= frame };
            if passed && index >= 0 {
                crate::sound::play_index(&key, index as usize, crate::sound::At::Head, 1.0);
            }
        }
    }

    fn update(&mut self, pack: &Pack, now: Instant, gun: &GunState, move_phase: f32, move_weight: f32, sway: &Sway) {
        // Overheat (plasma weapons): enter, loop while overheated, then exit. Reach's guns vent
        // (vent_enter / vent_loop / vent_exit); their "overheated" is a melee while hot (the Plasma
        // Repeater meleed over and over after overheating: user, 2026-10-31).
        if gun.overheated && !self.was_overheated {
            self.play_any(pack, &["vent_enter", "overheating", "overheated"], 0.08);
        } else if !gun.overheated && self.was_overheated && matches!(self.label, "overheating" | "overheated" | "vent_enter" | "vent_loop") {
            if !self.play_any(pack, &["vent_exit", "o_h_exit"], 0.08) {
                self.play(pack, "idle", 0.15);
            }
        }
        self.was_overheated = gun.overheated;
        // Plasma Pistol: a full charge holds the overcharged loop until the shot (or a cancel).
        if gun.charge >= 0.999 && matches!(self.label, "idle" | "fire_1") {
            self.play(pack, "overcharged", 0.12);
        } else if gun.charge <= 0.0 && self.label == "overcharged" {
            self.play(pack, "idle", 0.15);
        }
        self.last_charge = gun.charge;

        // Halo 2's idle poses (first_person_weapons, function_166d75): after standing still with the
        // gun idle for a random time in the globals' range, the pose plays unless the skip fraction
        // says no; moving or turning returns to idle at once.
        let dt = now.saturating_duration_since(self.last_update).as_secs_f32().min(0.1);
        self.last_update = now;
        let still = sway.turn.abs() < 0.01 && sway.vel_forward.abs() < 0.01 && sway.vel_left.abs() < 0.01 && move_weight < 0.02;
        if !still || self.dual {
            self.idle_for = 0.0;
            if self.label == "posing" {
                self.play(pack, "idle", 0.2);
            }
        } else if self.label == "idle" {
            if self.idle_due <= 0.0 {
                let [lo, hi] = pack.idle_time;
                self.idle_due = lo + (hi - lo).max(0.0) * rand01();
            }
            self.idle_for += dt;
            if self.idle_for > self.idle_due {
                self.idle_for = 0.0;
                self.idle_due = 0.0;
                if rand01() >= pack.idle_skip {
                    self.play(pack, "posing", 0.25);
                }
            }
        } else {
            self.idle_for = 0.0;
        }

        // Sprint (Reach's armor ability): guns with their own sprint animations (Reach's, Halo 4's)
        // play them: enter, loop (its airborne loop in the air), exit; the "_overheated" set while a
        // plasma gun is hot. Others get the generated sprint below (user, 2026-11-29: "sprint
        // animations for the halo weapons that dont have one").
        let sprint = crate::movement::sprinting() && !self.dual;
        let airborne = !crate::movement::on_ground();
        let native = pack.vms[self.vm].action(self.dual, "sprint_loop").is_some();
        if native {
            let oh = gun.overheated;
            let in_sprint = matches!(self.label, "sprint_enter" | "sprint_enter_overheated") || self.label.starts_with("sprint_loop");
            if sprint && matches!(self.label, "idle" | "posing" | "sprint_exit" | "sprint_exit_overheated") {
                let enter: &[&'static str] = if oh { &["sprint_enter_overheated", "sprint_enter"] } else { &["sprint_enter"] };
                self.play_any(pack, enter, 0.1);
            } else if !sprint && in_sprint {
                let exit: &[&'static str] = if oh { &["sprint_exit_overheated", "sprint_exit"] } else { &["sprint_exit"] };
                if !self.play_any(pack, exit, 0.1) {
                    self.play(pack, "idle", 0.2);
                }
            } else if sprint && self.label.starts_with("sprint_loop") {
                let want = sprint_loop_label(airborne, oh);
                if self.label != want && pack.vms[self.vm].action(self.dual, want).is_some() {
                    self.play(pack, want, 0.15);
                }
            }
        }
        let v = &pack.vms[self.vm];
        let t = now.duration_since(self.start).as_secs_f32();
        let a = &v.anims[self.anim];
        // Action finished: shell reloads chain enter -> continue (while reloading) -> exit; an
        // overheat's entry goes to its loop; the rest go idle.
        if !self.looping && t >= a.duration() {
            let next = match self.label {
                "sprint_enter" | "sprint_enter_overheated" if sprint => {
                    let want = sprint_loop_label(airborne, gun.overheated);
                    self.play(pack, want, 0.0) || self.play(pack, "sprint_loop", 0.0)
                }
                "reload_enter" if gun.reloading => self.play(pack, "reload_continue_full", 0.0),
                "overheating" if gun.overheated => self.play(pack, "overheated", 0.0),
                "vent_enter" if gun.overheated => self.play(pack, "vent_loop", 0.0),
                _ => false,
            };
            if !next {
                self.play(pack, "idle", 0.15);
            }
        } else if self.label == "reload_continue_full" && !gun.reloading {
            if !self.play(pack, "reload_exit", 0.05) {
                self.play(pack, "idle", 0.15);
            }
        }
        let v = &pack.vms[self.vm];
        let a = &v.anims[self.anim];
        let t = now.duration_since(self.start).as_secs_f32();
        let frame = a.frame_at(t, self.looping);
        self.play_sounds(a, frame);
        let mut pose = v.default_pose();
        a.apply_base(frame, &mut pose);
        if let Some((from, t0, fade)) = &self.from {
            let k = (now.duration_since(*t0).as_secs_f32() / fade).clamp(0.0, 1.0);
            if k >= 1.0 {
                self.from = None;
            } else {
                for (p, f) in pose.iter_mut().zip(from) {
                    *p = vmdata::blend(f, p, k);
                }
            }
        }
        apply_sway(v, self.dual, sway, &mut pose);
        // Walk bob: Halo's "moving" overlay, cycled by distance travelled (not over a sprint
        // animation, which has its own).
        if move_weight > 0.01 && !self.label.starts_with("sprint_") {
            if let Some(o) = v.overlay(self.dual, "moving") {
                let ov = &v.anims[o];
                ov.apply_overlay(move_phase * ov.frames as f32, move_weight, &mut pose);
            }
        }
        // Needler: the needles on the gun show the rounds loaded; during a reload they grow back
        // from frame 44 of the reload animation (first_person_weapons, function_16760c).
        let mut rounds = gun.rounds as f32;
        if matches!(self.label, "reload_full" | "reload_empty") && frame >= 44.0 {
            rounds += (gun.refill as f32 - rounds).max(0.0) * ((frame - 44.0) * 0.2).min(1.0);
        }
        let reload = self.label.starts_with("reload_").then_some(a);
        apply_ammunition(v, self.dual, rounds, &mut pose, reload);
        // Generated sprint: only between actions (a reload, shot, melee or draw plays as is).
        let free = matches!(self.label, "idle" | "posing");
        let target = if !native && sprint && free { 1.0 } else { 0.0 };
        if target > self.sprint_w {
            self.sprint_w = (self.sprint_w + dt / SPRINT_IN_SECS).min(1.0);
        } else {
            self.sprint_w = (self.sprint_w - dt / SPRINT_OUT_SECS).max(0.0);
        }
        self.sprint_t = if self.sprint_w > 0.0 { self.sprint_t + dt } else { 0.0 };
        self.sprint_root = vmdata::IDENTITY;
        if self.sprint_w > 0.0 {
            let src = *self.sprint_src.get_or_insert_with(|| {
                let d = crate::weapons::def(self.weapon);
                let s = sprint_source(pack, &d.key, d.class == "pistol");
                log(&format!("VIEWMODEL: {} sprints like {}", d.key, s.map_or("nothing (no Reach guns installed)", |i| pack.vms[i].key.as_str())));
                s
            });
            if let Some(src) = src {
                if let Some(m) = sprint_matrix(pack, src, self.vm, &pose, smoothstep(self.sprint_w), self.sprint_t, airborne) {
                    self.sprint_root = m;
                }
            }
        }
        // Energy sword out of energy: only the hilt (Halo 2; user, 2026-10-24: "when it depletes the
        // sword is supposed to go away and chief just stays with the hilt").
        let blade_spent = crate::weapons::def(self.weapon).is_melee() && gun.battery <= 0.0;
        // The blade node: Halo 2's and Halo 3's "blades", Reach's "b_blades" (Reach's blade was lit
        // through the whole draw: user, 2026-11-06, "reaches sword ... does not play proper
        // animation when pulling it out").
        let blade_node = v.nodes.iter().position(|n| n.name == "blades" || n.name == "b_blades");
        if blade_spent {
            if let Some(n) = blade_node {
                pose[n].s = 0.0;
            }
            self.ignited = true;
        }
        // Only weapons with a blade light one (the Gravity Hammer has none: its "ignite" replayed its
        // draw sound at 0.5 s).
        if blade_node.is_none() {
            self.ignited = true;
        }
        if crate::weapons::def(self.weapon).is_melee() && !self.ignited {
            if self.label.starts_with("ready") && t < SWORD_IGNITE_SECS {
                if let Some(n) = blade_node {
                    pose[n].s = 0.0;
                }
            } else {
                self.ignited = true;
                log(&format!(
                    "VIEWMODEL: {} blade lit {:.2} s into {} (blade node {})",
                    crate::weapons::def(self.weapon).key,
                    t,
                    self.label,
                    if blade_node.is_some() { "hidden until then" } else { "missing: lit throughout" }
                ));
                self.particles.extend(new_particles(pack, self.vm, now));
                self.last_fire = Some(now);
                let key = format!("weapon:{}:anim", crate::weapons::def(self.weapon).key);
                crate::sound::play_index(&key, 0, crate::sound::At::Head, 1.0);
                // Halo 3's and Reach's ignite is the sword's attached "turning on" effect (Halo 3:
                // blade_activate, Reach: sword_activate), not an animation sound: sounds_<game>
                // "weapon:<key>:ready" (user, 2026-11-06: "Halo 3 Sword does not play audio when
                // pulling it out like halo 2s").
                crate::sound::play(&format!("weapon:{}:ready", crate::weapons::def(self.weapon).key), crate::sound::At::Head, 1.0);
            }
        }
        self.pose = pose;
    }
}

fn sprint_loop_label(airborne: bool, overheated: bool) -> &'static str {
    match (airborne, overheated) {
        (false, false) => "sprint_loop",
        (true, false) => "sprint_loop_airborne",
        (false, true) => "sprint_loop_overheated",
        (true, true) => "sprint_loop_airborne_overheated",
    }
}

/// Generated sprint: eases in over this long, out over this long (Reach's sprint_enter is ~0.3 s).
const SPRINT_IN_SECS: f32 = 0.3;
const SPRINT_OUT_SECS: f32 = 0.25;

fn smoothstep(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// The Reach gun whose sprint a gun without one copies: the same gun when Reach has it, else the
/// nearest kind (pistols the Magnum, rifles the Assault Rifle).
pub(crate) fn sprint_source(pack: &Pack, key: &str, pistol: bool) -> Option<usize> {
    let base = ["ce_", "h3_", "odst_", "h2_"].iter().find_map(|p| key.strip_prefix(p)).unwrap_or(key);
    let mapped = match base {
        "pistol" | "magnum" | "smg" | "mauler" => "magnum",
        "battle_rifle" => "dmr",
        "carbine" => "needle_rifle",
        "beam_rifle" | "sentinel_beam" => "focus_rifle",
        "brute_plasma_rifle" => "plasma_rifle",
        "brute_shot" => "grenade_launcher",
        "flamethrower" => "assault_rifle",
        b => b,
    };
    let has_loop = |i: usize| pack.vms[i].action(false, "sprint_loop").is_some();
    pack.find(&format!("reach_{mapped}"))
        .filter(|&i| has_loop(i))
        .or_else(|| pack.find(if pistol { "reach_magnum" } else { "reach_assault_rifle" }).filter(|&i| has_loop(i)))
}

/// The node a gun turns about: its gun bone, else the right hand (swords have no gun bone).
fn sprint_pivot(v: &vmdata::Viewmodel) -> Option<usize> {
    ["b_gun", "gun", "frame gun", "b_r_hand", "r_hand", "frame r hand"]
        .iter()
        .find_map(|n| v.nodes.iter().position(|x| x.name == *n))
}

/// The right hand (where a gun is held).
fn sprint_hand(v: &vmdata::Viewmodel) -> Option<usize> {
    ["b_r_hand", "r_hand", "frame r hand"].iter().find_map(|n| v.nodes.iter().position(|x| x.name == *n))
}

/// Inverse of an affine row-vector matrix.
fn affine_inverse(m: &M4) -> M4 {
    let a = [[m[0][0], m[0][1], m[0][2]], [m[1][0], m[1][1], m[1][2]], [m[2][0], m[2][1], m[2][2]]];
    let det = a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1]) - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0])
        + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]);
    let d = if det.abs() < 1e-12 { 1.0 } else { 1.0 / det };
    let i = [
        [(a[1][1] * a[2][2] - a[1][2] * a[2][1]) * d, (a[0][2] * a[2][1] - a[0][1] * a[2][2]) * d, (a[0][1] * a[1][2] - a[0][2] * a[1][1]) * d],
        [(a[1][2] * a[2][0] - a[1][0] * a[2][2]) * d, (a[0][0] * a[2][2] - a[0][2] * a[2][0]) * d, (a[0][2] * a[1][0] - a[0][0] * a[1][2]) * d],
        [(a[1][0] * a[2][1] - a[1][1] * a[2][0]) * d, (a[0][1] * a[2][0] - a[0][0] * a[2][1]) * d, (a[0][0] * a[1][1] - a[0][1] * a[1][0]) * d],
    ];
    let t = [m[3][0], m[3][1], m[3][2]];
    let it = [
        -(t[0] * i[0][0] + t[1] * i[1][0] + t[2] * i[2][0]),
        -(t[0] * i[0][1] + t[1] * i[1][1] + t[2] * i[2][1]),
        -(t[0] * i[0][2] + t[1] * i[1][2] + t[2] * i[2][2]),
    ];
    [[i[0][0], i[0][1], i[0][2], 0.0], [i[1][0], i[1][1], i[1][2], 0.0], [i[2][0], i[2][1], i[2][2], 0.0], [it[0], it[1], it[2], 1.0]]
}

/// The generated sprint as a view-space move of the whole viewmodel: how Reach's `src` gun turns and
/// shifts from its idle into its sprint loop (at `t` s, `k` of the way in), applied about the
/// target gun's own pivot in `pose`.
pub(crate) fn sprint_matrix(pack: &Pack, src: usize, target: usize, pose: &[Trs], k: f32, t: f32, airborne: bool) -> Option<M4> {
    let s = &pack.vms[src];
    let sn = sprint_pivot(s)?;
    let idle = &s.anims[s.action(false, "idle")?];
    let lp = &s.anims[(if airborne { s.action(false, "sprint_loop_airborne") } else { None }).or_else(|| s.action(false, "sprint_loop"))?];
    let mut pi = s.default_pose();
    idle.apply_base(0.0, &mut pi);
    let mut ps = s.default_pose();
    lp.apply_base(lp.frame_at(t, true), &mut ps);
    let pw: Vec<Trs> = pi.iter().zip(&ps).map(|(a, b)| vmdata::blend(a, b, k)).collect();
    let wi = vmdata::world_matrices(s, &pi, &vmdata::IDENTITY)[sn];
    let ws = vmdata::world_matrices(s, &pw, &vmdata::IDENTITY)[sn];
    let x = vmdata::mul(&affine_inverse(&wi), &ws);
    let r: M4 = [[x[0][0], x[0][1], x[0][2], 0.0], [x[1][0], x[1][1], x[1][2], 0.0], [x[2][0], x[2][1], x[2][2], 0.0], [0.0, 0.0, 0.0, 1.0]];
    let tv = &pack.vms[target];
    // Placed by the right hand when both guns have one: the gun bone sits at different points of
    // different guns (Halo 3's Rocket Launcher's is at its rear, near the eye, so Reach's turn about
    // it swung the tube through the camera; the H3 Shotgun's is 6 cm ahead of Reach's and dropped off
    // the screen). The hand holds every gun at the same place. Turned as Reach's gun turns.
    let (wi, ws, tn) = match (sprint_hand(s), sprint_hand(tv)) {
        (Some(sh), Some(th)) => (
            vmdata::world_matrices(s, &pi, &vmdata::IDENTITY)[sh],
            vmdata::world_matrices(s, &pw, &vmdata::IDENTITY)[sh],
            th,
        ),
        _ => (wi, ws, sprint_pivot(tv)?),
    };
    let g = vmdata::world_matrices(tv, pose, &vmdata::IDENTITY)[tn][3];
    // Where it goes: the direction from the eye Reach's gun ends up in, at this gun's own distance
    // (scaled as Reach's changes). Copying Reach's offset as is pushed guns that start lower or
    // farther than Reach's (Halo 2's Magnum and BR, CE's Pistol) off the screen.
    let len = |v: [f32; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-4);
    let (pi3, ps3, g3) = ([wi[3][0], wi[3][1], wi[3][2]], [ws[3][0], ws[3][1], ws[3][2]], [g[0], g[1], g[2]]);
    let d = len(g3) * len(ps3) / len(pi3);
    let n = len(ps3);
    let to = [ps3[0] / n * d, ps3[1] / n * d, ps3[2] / n * d];
    // Partway in: the straight line from where it is (k already shapes the blend of the Reach poses).
    let to = [g3[0] + (to[0] - g3[0]) * k, g3[1] + (to[1] - g3[1]) * k, g3[2] + (to[2] - g3[2]) * k];
    if std::env::var("VMTEST_SPRINT_DEBUG").is_ok() {
        println!("sprint: reach idle {pi3:?} sprint {ps3:?}; target pivot {} at {g3:?} -> {to:?}", tv.nodes[tn].name);
        println!("sprint: rot rows {:?} {:?} {:?}", r[0], r[1], r[2]);
    }
    Some(vmdata::mul(&vmdata::mul(&vmdata::translation([-g3[0], -g3[1], -g3[2]]), &r), &vmdata::translation(to)))
}

/// Halo 2's view sway: the "pitch_and_turn" aiming screen sampled at (turn rate, view pitch), and
/// the "overlays" animation's velocity frames (0/1 forward/back, 3/2 left/right) weighted by speed.
fn apply_sway(v: &vmdata::Viewmodel, dual: bool, sway: &Sway, pose: &mut [Trs]) {
    if let Some(o) = v.overlay(dual, "pitch_and_turn") {
        let a = &v.anims[o];
        if let Some(s) = usize::try_from(a.blend_screen).ok().and_then(|i| v.screens.get(i)) {
            let (r, l) = (s.right_frames as f32, s.left_frames as f32);
            let (dn, up) = (s.down_frames as f32, s.up_frames as f32);
            let yaw_per = if sway.turn < 0.0 { s.right_yaw } else { s.left_yaw };
            let yaw = if yaw_per < 1e-4 { 0.0 } else { (sway.turn / yaw_per).clamp(-r, l) } + r;
            let pitch_per = if sway.pitch < 0.0 { s.down_pitch } else { s.up_pitch };
            let pitch = if pitch_per < 1e-4 { 0.0 } else { (sway.pitch / pitch_per).clamp(-dn, up) } + dn;
            let columns = r + l + 1.0;
            let lower = pitch.floor().clamp(0.0, dn + up);
            let upper = pitch.ceil().clamp(0.0, dn + up);
            a.apply_overlay_rows(columns * lower + yaw, columns * upper + yaw, pitch - lower, 1.0, pose);
        }
    }
    if let Some(o) = v.overlay(dual, "overlays") {
        let a = &v.anims[o];
        if a.frames >= 9 {
            for (value, pos, neg) in [(sway.vel_forward, 0.0, 1.0), (sway.vel_left, 3.0, 2.0)] {
                if value.abs() > 1e-3 {
                    a.apply_overlay(if value > 0.0 { pos } else { neg }, value.abs(), pose);
                }
            }
        }
    }
}

/// `reload`: the reload animation playing, if any. A part it carries around wins over the
/// ammunition pose (Halo 4's Sticky Detonator: its reload takes the new grenade from Chief's left
/// hand into the barrel, but the empty gun's ammunition frame parks that grenade out of sight, so
/// the hand loaded nothing; user, 2026-11-11: "sticky detonator is glitched when reloading").
fn apply_ammunition(v: &vmdata::Viewmodel, dual: bool, rounds: f32, pose: &mut [Trs], reload: Option<&vmdata::Anim>) {
    if let Some(o) = v.overlay(dual, "ammunition") {
        let a = &v.anims[o];
        let frame = rounds.floor().max(0.0);
        let kept: Vec<(usize, Trs)> = match reload {
            Some(r) if a.kind != 1 => (0..pose.len()).filter(|&n| a.mask.get(n).is_some_and(|&m| m != 0) && r.moves(n)).map(|n| (n, pose[n])).collect(),
            _ => Vec::new(),
        };
        if a.kind == 1 {
            // Halo CE's Needler (OpenCE first_person_weapons.c): an overlay at frame = rounds loaded,
            // applied only while that frame exists. Applied as a base pose it collapsed the full
            // gun's needles into one big needle (user, 2026-10-30).
            if (frame as usize) < a.frames {
                a.apply_overlay(frame, 1.0, pose);
            }
        } else {
            // Halo 2 / 3 / Reach: a replacement animation, frame = rounds loaded (clamped).
            a.apply_base(frame.min((a.frames - 1) as f32), pose);
        }
        for (n, p) in kept {
            pose[n] = p;
        }
    }
}

struct AnimState {
    right: Option<Hand>,
    left: Option<Hand>,
    last_eye: Option<([f32; 3], Instant)>,
    speed: f32,
    move_phase: f32,
    last_frame: Option<Instant>,
    missing_logged: Vec<String>,
    /// The weapon state is read without blocking; when it's busy, the last one stands in.
    last_snap: Option<(crate::weapons::Snapshot, Instant)>,
    /// Camera forward last frame (turn rate), and the sway springs: (position, velocity) for the
    /// turn, forward velocity and sideways velocity.
    last_fwd: Option<[f32; 3]>,
    springs: [(f32, f32); 3],
    pitch: f32,
}

static ANIM: Mutex<AnimState> = Mutex::new(AnimState {
    right: None,
    left: None,
    last_eye: None,
    speed: 0.0,
    move_phase: 0.0,
    last_frame: None,
    missing_logged: Vec::new(),
    last_snap: None,
    last_fwd: None,
    springs: [(0.0, 0.0); 3],
    pitch: 0.0,
});

/// One hand's draw for this frame.
struct HandDraw {
    vm: usize,
    palette: Vec<M4>,
    /// Only Chief's right arm is drawn for a dual-wield graph (the left one comes from the mirrored gun).
    right_arm_only: bool,
    /// This gun's ammo, digits and heat for counters and gauges (vmdata INPUT_*).
    inputs: [f32; vmdata::INPUT_COUNT],
    /// Against the game's depth: 0 none (Chief's arms and legs), 1 hidden behind scenery, 2 sky only.
    depth: u32,
    /// Armour colours (primary, secondary) in place of the model's own change colours: an invader's
    /// red team (invaders.rs).
    team: Option<([f32; 3], [f32; 3])>,
    /// A shield's light over the model (colour, strength 0..2): an invader's shield flaring.
    glow: Option<[f32; 4]>,
    /// Pixels nearer the camera than this (m, view depth) aren't drawn: Chief's own body seen from his
    /// eyes in the Cortana sequence, whose arm passes through the camera (user, 2026-11-22: "you can
    /// also see inside his left arm when his putting her in and pulling her out"). 0: none.
    near_cut: f32,
    /// Active Camo on Chief's own arms and gun: drawn see-through, only a faint shimmer at their edges
    /// (Halo's camo seen from inside; user, 2026-11-27: "i want it to have the invisible effect from halo").
    camo: bool,
}

fn inputs_for(g: &crate::weapons::GunSnap) -> [f32; vmdata::INPUT_COUNT] {
    let d = crate::weapons::def(g.weapon);
    let mut v = vmdata::gun_inputs(g.mag, d.mag, d.uses_battery().then_some(g.battery), g.heat);
    v[vmdata::INPUT_COMPASS] = f32::from_bits(COMPASS.load(Ordering::Relaxed));
    v[vmdata::INPUT_CHARGE] = g.charge.clamp(0.0, 1.0);
    v[vmdata::INPUT_TIME] = st_epoch().elapsed().as_secs_f32() % 1000.0;
    v
}

/// Halo CE's compass function for the held gun (objects.c, _object_function_compass): the heading
/// from "north" (the world's +Z here) over 2 pi, plus 0.5, so 0.5 faces north. The angle grows
/// turning left, as Halo's does. Updated from the camera every frame.
static COMPASS: AtomicU32 = AtomicU32::new(0x3F00_0000);

fn update_compass(fwd: [f32; 3], right: [f32; 3]) {
    let horiz = |v: [f32; 3]| {
        let l = (v[0] * v[0] + v[2] * v[2]).sqrt();
        (l > 1e-4).then(|| [v[0] / l, v[2] / l])
    };
    let (Some(f), Some(r)) = (horiz(fwd), horiz(right)) else { return };
    let left = [-r[0], -r[1]];
    // Which way "left" turns in this world's x-z plane, so the heading grows turning left.
    let turn = if f[0] * left[1] - f[1] * left[0] >= 0.0 { 1.0 } else { -1.0 };
    let north = [0.0f32, 1.0];
    let west = [-north[1] * turn, north[0] * turn];
    let heading = (f[0] * west[0] + f[1] * west[1]).atan2(f[0] * north[0] + f[1] * north[1]);
    let value = (heading / std::f32::consts::TAU + 0.5).clamp(0.0, 1.0);
    COMPASS.store(value.to_bits(), Ordering::Relaxed);
}

fn vm_for_weapon(pack: &Pack, weapon: usize, st: &mut AnimState) -> Option<usize> {
    let key = &crate::weapons::def(weapon).key;
    let found = pack.find(key);
    if found.is_none() && !st.missing_logged.contains(key) {
        st.missing_logged.push(key.clone());
        log(&format!("VIEWMODEL: no viewmodel for weapon {key}"));
    }
    found
}

/// Halo 2's sway spring constants (function_166d75): velocity sway, then turn sway.
const SWAY_VELOCITY_SPRING: (f32, f32) = (72.0, 15.0);
const SWAY_TURN_SPRING: (f32, f32) = (27.0, 6.0);
pub(crate) const METRES_PER_WU: f32 = 3.048;
/// Halo 4's Hardlight Shield in first person: this far ahead of the eyes and below them (m).
/// (1.1 / 0.15 filled the whole view in game, 11-27.)
const HARDLIGHT_AHEAD: f32 = 1.6;
const HARDLIGHT_DOWN: f32 = 0.35;
/// Seen from behind: Halo 4's own placement (storm_active_shield "Offset From Parent" 0.31, 0, -0.07 wu
/// from the biped's origin, plus "Vertical Offset In World Space" 0.45 wu), in wu.
const HARDLIGHT_3P_AHEAD_WU: f32 = 0.31;
const HARDLIGHT_3P_UP_WU: f32 = 0.45 - 0.07;
/// The Regeneration Field's pulses run out from the centre this often (s).
const REGEN_PULSE_SECS: f32 = 1.0;
/// Drop Shield's bubble centre above the feet (m).
const DROP_SHIELD_CENTER_UP: f32 = 0.6;

/// Sway from the camera: turn rate (radians per second, left positive, clamped to 1 as Halo does),
/// view pitch, and the view-relative walking velocity in world units per second.
fn update_sway(st: &mut AnimState, cam: Option<&crate::combat::CamSnap>, eye_velocity: [f32; 3], dt: f32) -> Sway {
    let mut turn_target = 0.0;
    let (mut fwd_target, mut left_target) = (0.0, 0.0);
    if let Some(c) = cam {
        let fwd = c.fwd;
        update_compass(fwd, c.right);
        st.pitch = fwd[1].clamp(-1.0, 1.0).asin();
        let horiz = |v: [f32; 3]| {
            let l = (v[0] * v[0] + v[2] * v[2]).sqrt();
            (l > 1e-4).then(|| [v[0] / l, v[2] / l])
        };
        if let (Some(prev), Some(now_h), true) = (st.last_fwd.and_then(horiz), horiz(fwd), dt > 0.0) {
            // Left of the previous forward, in the horizontal plane (the camera's right, negated).
            let left = horiz([-c.right[0], 0.0, -c.right[2]]).unwrap_or([-prev[1], prev[0]]);
            let dyaw = (now_h[0] * left[0] + now_h[1] * left[1]).atan2(now_h[0] * prev[0] + now_h[1] * prev[1]);
            turn_target = (dyaw / dt).clamp(-1.0, 1.0);
        }
        st.last_fwd = Some(fwd);
        if let Some(f) = horiz(fwd) {
            let to_wu = 1.0 / METRES_PER_WU;
            fwd_target = ((eye_velocity[0] * f[0] + eye_velocity[2] * f[1]) * to_wu).clamp(-1.0, 1.0);
            let r = horiz(c.right).unwrap_or([f[1], -f[0]]);
            left_target = (-(eye_velocity[0] * r[0] + eye_velocity[2] * r[1]) * to_wu).clamp(-1.0, 1.0);
        }
    }
    let [turn, vf, vl] = &mut st.springs;
    spring(&mut turn.0, &mut turn.1, turn_target, SWAY_TURN_SPRING.0, SWAY_TURN_SPRING.1, dt);
    spring(&mut vf.0, &mut vf.1, fwd_target, SWAY_VELOCITY_SPRING.0, SWAY_VELOCITY_SPRING.1, dt);
    spring(&mut vl.0, &mut vl.1, left_target, SWAY_VELOCITY_SPRING.0, SWAY_VELOCITY_SPRING.1, dt);
    Sway { turn: st.springs[0].0, pitch: st.pitch, vel_forward: st.springs[1].0, vel_left: st.springs[2].0 }
}

/// What the first-person pass draws this frame.
#[derive(Default)]
struct Frame {
    hands: Vec<HandDraw>,
    /// First-person field of view (degrees) for the gun in the right hand; 0: the setting.
    fov_deg: f32,
    flashes: Vec<FlashQuad>,
    /// Extra light on Chief's arms and gun from a shot.
    light: [f32; 3],
}

fn animate(pack: &Pack) -> Frame {
    let Ok(mut guard) = ANIM.lock() else { return Frame::default() };
    let st = &mut *guard;
    let now = Instant::now();
    let dt = st.last_frame.map_or(0.0, |t| now.duration_since(t).as_secs_f32()).min(0.1);
    st.last_frame = Some(now);

    let snap = match crate::weapons::snapshot() {
        Some(s) => {
            st.last_snap = Some((s, now));
            s
        }
        // Busy this frame (the weapon logic holds the lock): keep showing the last state.
        None => match st.last_snap {
            Some((s, t)) if now.duration_since(t).as_secs_f32() < 1.0 => s,
            _ => {
                st.right = None;
                st.left = None;
                return Frame::default();
            }
        },
    };
    let dual = snap.left.is_some();

    // Right hand: a new gun (or the dual state changed) plays its ready animation.
    let rw = snap.right.weapon;
    let need_right = st.right.as_ref().map_or(true, |h| h.weapon != rw || h.dual != dual);
    if need_right {
        let vm = vm_for_weapon(pack, rw, st);
        st.right = vm.and_then(|vm| Hand::new(pack, vm, rw, dual, false, snap.right.overheated));
    }
    match snap.left.as_ref() {
        Some(l) => {
            if st.left.as_ref().map_or(true, |h| h.weapon != l.weapon) {
                let vm = vm_for_weapon(pack, l.weapon, st);
                st.left = vm.and_then(|vm| Hand::new(pack, vm, l.weapon, true, true, l.overheated));
            }
        }
        None => st.left = None,
    }

    // Events from the weapon logic.
    let events: Vec<Ev> = EVENTS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
    for e in events {
        match e {
            Ev::Fire { left } => {
                if let Some(h) = if left { st.left.as_mut() } else { st.right.as_mut() } {
                    h.fire(pack);
                }
            }
            Ev::Reload { empty } => {
                let label = if empty { "reload_empty" } else { "reload_full" };
                for h in [st.right.as_mut(), st.left.as_mut()].into_iter().flatten() {
                    // A gun with only one reload animation plays it either way (CE's Flamethrower
                    // has just reload_empty: a reload with fuel left showed nothing, user 2026-10-31).
                    if !h.play(pack, label, 0.08) && !h.play(pack, "reload_full", 0.08) {
                        h.play(pack, "reload_empty", 0.08);
                    }
                }
            }
            Ev::ReloadShells => {
                if let Some(h) = st.right.as_mut() {
                    if !h.play(pack, "reload_enter", 0.08) {
                        h.play(pack, "reload_full", 0.08);
                    }
                }
            }
            Ev::Melee => {
                if let Some(h) = st.right.as_mut() {
                    h.melee(pack);
                }
            }
            Ev::Throw => {
                if let Some(h) = st.right.as_mut() {
                    let labels: &[&'static str] =
                        if h.was_overheated { &["throw_overheated", "throw_grenade"] } else { &["throw_grenade"] };
                    h.play_any(pack, labels, 0.08);
                }
            }
        }
    }

    // Movement from the camera, for the walk bob and the sway.
    let view = crate::combat::world_view();
    let mut eye_velocity = [0.0f32; 3];
    if let Some(wv) = view.as_ref() {
        let eye = wv.cam.eye;
        if let Some((last, t)) = st.last_eye {
            let d = now.duration_since(t).as_secs_f32();
            if d > 0.0 {
                let v = [(eye[0] - last[0]) / d, (eye[1] - last[1]) / d, (eye[2] - last[2]) / d];
                let horiz = (v[0] * v[0] + v[2] * v[2]).sqrt();
                // Teleports and loading screens are not walking.
                if horiz <= 30.0 {
                    eye_velocity = v;
                }
                let speed = if horiz > 30.0 { 0.0 } else { horiz };
                st.speed += (speed - st.speed) * (dt * 8.0).min(1.0);
            }
        }
        st.last_eye = Some((eye, now));
    }
    let sway = update_sway(st, view.as_ref().map(|v| &v.cam), eye_velocity, dt);
    let weight = (st.speed / RUN_SPEED_MPS).clamp(0.0, 1.0);
    // One bob cycle per ~1.6 m at run speed (Halo's 20-frame moving overlay at 30 fps covers 0.67 s).
    let speed = st.speed;
    st.move_phase = (st.move_phase + dt * speed / (RUN_SPEED_MPS * 0.667)).fract();
    let phase = st.move_phase;

    let mut out = Frame::default();
    let guns = [Some(snap.right), snap.left];
    for (hand, is_left) in [(st.right.as_mut(), false), (st.left.as_mut(), true)] {
        let Some(h) = hand else { continue };
        let Some(g) = guns[is_left as usize].as_ref() else { continue };
        let gun = GunState::of(g, snap.reloading);
        let hand_sway = if h.mirrored { sway.mirrored() } else { sway };
        h.update(pack, now, &gun, phase, weight, &hand_sway);
        let v = &pack.vms[h.vm];
        let root = if h.mirrored {
            // The left gun is the right-hand animation mirrored across the view (Halo 2 does the same).
            [[1.0, 0.0, 0.0, 0.0], [0.0, -1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]]
        } else {
            vmdata::IDENTITY
        };
        // The generated sprint's move, in the gun's own (unmirrored) view space.
        let root = vmdata::mul(&h.sprint_root, &root);
        let world = vmdata::world_matrices(v, &h.pose, &root);
        let palette = vmdata::skin_palette(v, &world);
        flash_quads(pack, h.vm, &world, &h.particles, now, &mut out.flashes);
        if !is_left {
            publish_muzzle(v, &world, fp_fov_deg(&crate::weapons::def(h.weapon).game));
        }
        // A Plasma Pistol charging: its muzzle glows, brighter as the charge builds, and lights Chief's
        // hand (user, 2026-10-30: "no glow when charged"). The gun's screen-facing flash, held.
        // The gun's own charging glow when it has one (Halo 3 / Reach Spartan Laser: "chg:<gun>", its
        // charging particle in the beam's red), else its muzzle flash. Not for Halo 4's Forerunner guns:
        // the Boltshot's charge showed Halo 2's Plasma Pistol glow (user, 2026-11-20: "bolt shot has
        // green charge up like plasma pistol it shouldnt have").
        let own_chg = pack.find(&format!("chg:{}", crate::weapons::def(h.weapon).key));
        let borrowed_charge = own_chg.is_none() && FORERUNNER_GUNS.contains(&crate::weapons::def(h.weapon).key.as_str());
        if gun.charge > 0.02 && !borrowed_charge {
            let src = own_chg.unwrap_or_else(|| flash_source(pack, h.vm));
            if let Some((i, f)) = pack.vms[src].flashes.iter().enumerate().find(|(_, f)| f.billboard != 1).or_else(|| pack.vms[src].flashes.iter().enumerate().next()) {
                let c = gun.charge.clamp(0.0, 1.0);
                let held = Particle {
                    src,
                    flash: i,
                    sprite: 0,
                    roll: now.duration_since(st_epoch()).as_secs_f32() * 2.0,
                    // The flash's age sets its size and fade: younger is brighter.
                    start: now - Duration::from_secs_f32(f.life * 0.85 * (1.0 - c)),
                };
                flash_quads(pack, h.vm, &world, std::slice::from_ref(&held), now, &mut out.flashes);
                for k in 0..3 {
                    out.light[k] = out.light[k].max(f.tint[k] * c * FLASH_LIGHT_STRENGTH * 0.2);
                }
            }
        }
        if let Some(t) = h.last_fire {
            let k = (1.0 - now.saturating_duration_since(t).as_secs_f32() / FLASH_LIGHT_SECS).clamp(0.0, 1.0) * FLASH_LIGHT_STRENGTH;
            let tint = pack.vms[flash_source(pack, h.vm)].flashes.first().map_or([1.0, 0.85, 0.6], |f| recoloured(f.tint, flash_recolour(pack, h.vm).map(|(_, c)| c)));
            for c in 0..3 {
                out.light[c] = out.light[c].max(tint[c] * k);
            }
        }
        out.hands.push(HandDraw { vm: h.vm, palette, right_arm_only: h.dual || is_left, inputs: inputs_for(g), depth: 0, team: None, glow: crate::abilities::camo_glow(), near_cut: 0.0, camo: crate::abilities::cloaked() });
        if !is_left {
            out.fov_deg = fp_fov_deg(&crate::weapons::def(h.weapon).game);
        }
    }
    out
}

// ---------------------------------------------------------------------------- muzzle flashes

/// A live muzzle flash particle: which of the gun's flashes, which sprite, its roll, when fired.
#[derive(Clone, Copy)]
struct Particle {
    /// The viewmodel whose flashes this comes from: the gun's own, or its effects partner's when it
    /// has none (flash_source).
    src: usize,
    flash: usize,
    sprite: usize,
    roll: f32,
    start: Instant,
}

/// The arm a dual-wielded gun hides (each gun shows its own hand; the arms are named by their real
/// side at load: vmdata::arms_by_side).
fn dual_hidden_side() -> &'static str {
    "left"
}

/// The right gun's muzzle on screen (normalised device coordinates) and when it was seen there, for
/// tracers to leave the barrel you see (combat::tracer_visual). The first-person view has its own
/// projection, so the world point is found along the camera ray through this screen point.
static MUZZLE: Mutex<Option<([f32; 2], Instant)>> = Mutex::new(None);
/// The last frame's render size (width, height).
static RENDER_SIZE: Mutex<(u32, u32)> = Mutex::new((1920, 1080));

fn publish_muzzle(v: &vmdata::Viewmodel, world: &[M4], fov_deg: f32) {
    let Some(m) = ["primary_trigger", "primary trigger", "muzzle", "barrel"].iter().find_map(|n| v.markers.iter().find(|m| m.name == *n)) else { return };
    let Some(node) = world.get(m.node) else { return };
    let mw = vmdata::mul(&vmdata::trs_matrix(&Trs { r: m.r, t: m.t, s: 1.0 }), node);
    let p = [mw[3][0], mw[3][1], mw[3][2], 1.0];
    let (w, h) = RENDER_SIZE.lock().map(|g| *g).unwrap_or((1920, 1080));
    let vp = view_projection(w, h, fov_deg);
    // vp holds the matrix's columns: clip = column . point.
    let col = |c: usize| vp[c][0] * p[0] + vp[c][1] * p[1] + vp[c][2] * p[2] + vp[c][3] * p[3];
    let cw = col(3);
    if cw <= 1e-4 {
        return;
    }
    let ndc = [col(0) / cw, col(1) / cw];
    if let Ok(mut g) = MUZZLE.lock() {
        *g = Some((ndc, Instant::now()));
    }
}

/// The right gun's muzzle on screen (normalised device coordinates, y up) and the screen's aspect,
/// when seen in the last half second.
pub fn muzzle_ndc() -> Option<([f32; 2], f32)> {
    let (ndc, t) = (*MUZZLE.try_lock().ok()?)?;
    if t.elapsed().as_secs_f32() > 0.5 {
        return None;
    }
    let (w, h) = RENDER_SIZE.try_lock().ok().map(|g| *g)?;
    Some((ndc, w as f32 / h.max(1) as f32))
}

/// The carried third-person gun's muzzle, relative to the camera eye, and when it was drawn.
static CARRY_MUZZLE: Mutex<Option<([f32; 3], Instant)>> = Mutex::new(None);

/// Where a carried turret's shots start (relative to the camera eye), while it's being drawn.
pub fn carry_muzzle() -> Option<[f32; 3]> {
    let (at, t) = (*CARRY_MUZZLE.try_lock().ok()?)?;
    (t.elapsed().as_secs_f32() < 0.3).then_some(at)
}

/// Shader flag: Active Camo (HandDraw::camo).
const CAMO_FLAG: u32 = 134217728;

/// A fixed instant (the first call) for effects that turn with time.
fn st_epoch() -> Instant {
    static E: OnceLock<Instant> = OnceLock::new();
    *E.get_or_init(Instant::now)
}

/// Most flash sprites drawn in one frame.
const MAX_FLASH_QUADS: usize = 48;
/// Most world effect sprites (explosions, grenade glows, contrail segments, light volume sprites)
/// drawn in one frame.
const MAX_PARTICLE_QUADS: usize = 2048;
/// Most segments one contrail is drawn with (long ones are thinned evenly, keeping both ends).
const MAX_TRAIL_SEGMENTS: usize = 48;
/// Contrails fade in from this distance from the camera to this one (m).
const TRAIL_NEAR_FADE: (f32, f32) = (0.7, 3.0);
/// Contrails reach their full width this far from the camera (m), from this fraction at it.
const TRAIL_NEAR_THIN: f32 = 10.0;
const TRAIL_NEAR_MIN_WIDTH: f32 = 0.15;

/// One world effect sprite ready to draw: four vertices in world space.
struct ParticleQuad {
    vm: usize,
    flash: usize,
    verts: [u8; 4 * vmdata::VERTEX_SIZE],
    /// Colour (additive: times its alpha already).
    emissive: [f32; 3],
    alpha: f32,
    additive: bool,
    /// Distance from the camera, for drawing smoke back to front.
    dist: f32,
    /// How far (m) it fades where it meets the scene.
    soft: f32,
}

/// Camera-facing (or Halo's other billboard styles) world quads for this frame's effect sprites.
fn particle_quads(pack: &Pack, cam: &crate::combat::CamSnap, sprites: &[crate::fx::Sprite]) -> Vec<ParticleQuad> {
    let mut out = Vec::with_capacity(sprites.len().min(MAX_PARTICLE_QUADS));
    for sp in sprites {
        let Some(f) = pack.vms.get(sp.vm).and_then(|v| v.flashes.get(sp.sys)) else { continue };
        let Some(&(rect, _)) = f.sprites.get(sp.sprite) else { continue };
        let to = v_sub(sp.pos, cam.eye);
        let dist = v_dot(to, cam.fwd);
        if dist < -sp.size {
            continue; // behind the camera
        }
        let (su, sv) = ((rect[1] - rect[0]).max(1e-4), (rect[3] - rect[2]).max(1e-4));
        let (tw, th) = pack.textures.get(f.texture.max(0) as usize).map_or((1.0, 1.0), |t| (t.w as f32, t.h as f32));
        let width = sp.size;
        let height = width * (sv * th) / (su * tw);
        let (s, c) = sp.rot.sin_cos();
        let (a_axis, b_axis) = match sp.billboard {
            // Along its velocity, turned to face the camera (sparks).
            1 => {
                let along = v_norm(v_sub(sp.vel, v_scale(cam.fwd, v_dot(sp.vel, cam.fwd)))).unwrap_or(cam.right);
                (along, v_norm(v_cross(cam.fwd, along)).unwrap_or(cam.up))
            }
            // Upright, turning about the vertical.
            3 => (v_norm(v_cross([0.0, 1.0, 0.0], to)).unwrap_or(cam.right), [0.0, 1.0, 0.0]),
            // Flat on the ground (shockwaves).
            4 => ([c, 0.0, s], [-s, 0.0, c]),
            _ => (v_add(v_scale(cam.right, c), v_scale(cam.up, s)), v_add(v_scale(cam.up, c), v_scale(cam.right, -s))),
        };
        let normal = v_scale(cam.fwd, -1.0);
        // The world camera's view-projection takes positions relative to the eye (as the models).
        let centre = to;
        let (u0, u1) = if sp.mirror[0] { (rect[1], rect[0]) } else { (rect[0], rect[1]) };
        let (v0, v1) = if sp.mirror[1] { (rect[3], rect[2]) } else { (rect[2], rect[3]) };
        let mut verts = [0u8; 4 * vmdata::VERTEX_SIZE];
        for (i, (a, b)) in [(0.0f32, 0.0f32), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].into_iter().enumerate() {
            let along = width * (a - 0.5);
            let across = -height * (b - 0.5);
            let pt = v_add(centre, v_add(v_scale(a_axis, along), v_scale(b_axis, across)));
            put_vertex(&mut verts, i, pt, normal, [u0 + (u1 - u0) * a, v0 + (v1 - v0) * b]);
        }
        let (emissive, alpha) = if sp.additive { (sp.tint.map(|c| c * sp.alpha), 1.0) } else { (sp.tint, sp.alpha) };
        let soft = (sp.size * 0.6).clamp(0.5, 2.0);
        out.push(ParticleQuad { vm: sp.vm, flash: sp.sys, verts, emissive, alpha, additive: sp.additive, dist, soft });
    }
    sort_particles(&mut out);
    out
}

/// Smoke back to front, then the glow over it; at most MAX_PARTICLE_QUADS.
fn sort_particles(q: &mut Vec<ParticleQuad>) {
    q.sort_by(|a, b| a.additive.cmp(&b.additive).then(b.dist.partial_cmp(&a.dist).unwrap_or(std::cmp::Ordering::Equal)));
    q.truncate(MAX_PARTICLE_QUADS - 1);
}

fn v_len(a: [f32; 3]) -> f32 {
    v_dot(a, a).sqrt()
}

/// Projectile contrails and light volumes (trails.rs) as world quads, like the effect sprites.
fn trail_quads(pack: &Pack, cam: &crate::combat::CamSnap, strips: &[crate::trails::Strip], glows: &[crate::trails::Glow], out: &mut Vec<ParticleQuad>) {
    const WU: f32 = 3.048;
    let normal = v_scale(cam.fwd, -1.0);
    for s in strips {
        let Some(f) = pack.vms.get(s.vm).and_then(|v| v.flashes.get(s.flash)) else { continue };
        let Some(c) = f.contrail.as_ref() else { continue };
        let Some(&(rect, _)) = f.sprites.first() else { continue };
        let additive = c.blend != 0;
        let n = s.points.len();
        if n < 2 {
            continue;
        }
        let idx: Vec<usize> = if n - 1 <= MAX_TRAIL_SEGMENTS {
            (0..n).collect()
        } else {
            (0..=MAX_TRAIL_SEGMENTS).map(|k| k * (n - 1) / MAX_TRAIL_SEGMENTS).collect()
        };
        let pts: Vec<&crate::trails::StripPoint> = idx.iter().map(|&i| &s.points[i]).collect();
        let m = pts.len();
        // Viewer facing: each point's width runs across both the contrail and the line of sight.
        let sides: Vec<Option<[f32; 3]>> = (0..m)
            .map(|i| {
                let tangent = v_norm(v_sub(pts[i.saturating_sub(1)].pos, pts[(i + 1).min(m - 1)].pos))?;
                v_norm(v_cross(tangent, v_sub(pts[i].pos, cam.eye)))
            })
            .collect();
        let tex_u = |u: f32| rect[0] + (rect[1] - rect[0]) * u;
        // Thinner near the camera, so your own shot leaves the gun as a beam, not a wedge.
        let hw = |p: &crate::trails::StripPoint| {
            p.half_width * (v_len(v_sub(p.pos, cam.eye)) / TRAIL_NEAR_THIN).clamp(TRAIL_NEAR_MIN_WIDTH, 1.0)
        };
        let (v0, v1) = (rect[2], rect[2] + (rect[3] - rect[2]) * c.repeats[1].max(0.0).max(1e-3));
        for k in 0..m - 1 {
            let (p0, p1) = (pts[k], pts[k + 1]);
            let (Some(s0), Some(s1)) = (sides[k], sides[k + 1]) else { continue };
            let mid = v_scale(v_add(p0.pos, p1.pos), 0.5);
            let to = v_sub(mid, cam.eye);
            let dist = v_dot(to, cam.fwd);
            if dist < -2.0 {
                continue;
            }
            // Near the camera (your own shots leave from it) a contrail is a screen-filling wedge:
            // fade it in over the first metres.
            let mut fade = ((v_len(to) - TRAIL_NEAR_FADE.0) / (TRAIL_NEAR_FADE.1 - TRAIL_NEAR_FADE.0)).clamp(0.0, 1.0);
            // "Fade when perpendicular": a contrail seen end-on fades (its head can stay unfaded).
            if c.fade_mode == 1 && !(k == 0 && c.flags & 1 != 0) {
                if let (Some(seg), Some(view)) = (v_norm(v_sub(p0.pos, p1.pos)), v_norm(to)) {
                    let sin = v_len(v_cross(seg, view)).clamp(0.0, 1.0);
                    fade *= if c.flags & 2 != 0 { sin.sqrt() } else { sin };
                }
            }
            let col: [f32; 4] = std::array::from_fn(|i| (p0.rgba[i] + p1.rgba[i]) * 0.5);
            // Halo 2's "add" blend adds the colour; alpha only matters for alpha blending.
            let (emissive, alpha) = if additive {
                ([col[0] * fade, col[1] * fade, col[2] * fade], 1.0)
            } else {
                ([col[0], col[1], col[2]], (col[3] * fade).clamp(0.0, 1.0))
            };
            if (additive && emissive.iter().all(|&e| e < 0.002)) || (!additive && alpha < 0.002) {
                continue;
            }
            let mut verts = [0u8; 4 * vmdata::VERTEX_SIZE];
            let corners = [
                (v_add(p0.pos, v_scale(s0, hw(p0))), [tex_u(p0.u), v0]),
                (v_add(p1.pos, v_scale(s1, hw(p1))), [tex_u(p1.u), v0]),
                (v_sub(p1.pos, v_scale(s1, hw(p1))), [tex_u(p1.u), v1]),
                (v_sub(p0.pos, v_scale(s0, hw(p0))), [tex_u(p0.u), v1]),
            ];
            for (i, (p, uv)) in corners.into_iter().enumerate() {
                put_vertex(&mut verts, i, v_sub(p, cam.eye), normal, uv);
            }
            out.push(ParticleQuad { vm: s.vm, flash: s.flash, verts, emissive, alpha, additive, dist, soft: 0.1 });
        }
    }
    for g in glows {
        let Some(f) = pack.vms.get(g.vm).and_then(|v| v.flashes.get(g.flash)) else { continue };
        let Some(lv) = f.volume.as_ref() else { continue };
        let Some(&(rect, _)) = f.sprites.first() else { continue };
        for sp in &lv.sprites {
            let centre = v_add(g.pos, v_scale(g.axis, sp.offset * WU));
            let to = v_sub(centre, cam.eye);
            let dist = v_dot(to, cam.fwd);
            if dist < -0.5 {
                continue;
            }
            let d_wu = v_len(to) / WU;
            let fade = if lv.cutoff > lv.falloff { 1.0 - ((d_wu - lv.falloff) / (lv.cutoff - lv.falloff)).clamp(0.0, 1.0) } else { 1.0 };
            let emissive = sp.colour.map(|c| c * fade);
            if emissive.iter().all(|&e| e < 0.002) {
                continue;
            }
            let Some(view) = v_norm(to) else { continue };
            // Sprites stretch along the flight axis as you see it from the side, and round off
            // when you look along it.
            let sin = v_len(v_cross(g.axis, view)).clamp(0.0, 1.0);
            let stretch = lv.parallel_scale + (sp.along - lv.parallel_scale) * sin.powf(lv.parallel_exponent.max(0.01));
            let along = v_norm(v_sub(g.axis, v_scale(view, v_dot(g.axis, view)))).unwrap_or(cam.right);
            let across = v_norm(v_cross(view, along)).unwrap_or(cam.up);
            let r = sp.radius * WU;
            let (hl, hw) = (r * stretch.max(0.2), r * sp.away.max(0.2));
            let mut verts = [0u8; 4 * vmdata::VERTEX_SIZE];
            for (i, (a, b)) in [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].into_iter().enumerate() {
                let p = v_add(to, v_add(v_scale(along, a * hl), v_scale(across, b * hw)));
                let uv = [rect[0] + (rect[1] - rect[0]) * (a + 1.0) * 0.5, rect[2] + (rect[3] - rect[2]) * (b + 1.0) * 0.5];
                put_vertex(&mut verts, i, p, normal, uv);
            }
            out.push(ParticleQuad { vm: g.vm, flash: g.flash, verts, emissive, alpha: 1.0, additive: true, dist, soft: 0.1 });
        }
    }
}

/// World effects can be drawn (the pack has them and the GPU pass works).
pub fn effects_active() -> bool {
    active() && matches!(PACK.get(), Some(Some(p)) if p.find("fx:frag_explosion").is_some())
}

/// A projectile (tag name) is drawn in 3D by its Halo 2 contrails / light volumes (pack version 6).
pub fn has_projectile_visuals(proj: &str) -> bool {
    !proj.is_empty() && active() && matches!(PACK.get(), Some(Some(p)) if crate::trails::has_visuals(p, proj))
}

/// The models are loaded (`has_pack_entry` can answer).
pub fn pack_ready() -> bool {
    active() && matches!(PACK.get(), Some(Some(_)))
}

/// True when the pack has this entry (an "fx:..." world effect, say).
pub fn has_pack_entry(key: &str) -> bool {
    !key.is_empty() && active() && matches!(PACK.get(), Some(Some(p)) if p.find(key).is_some())
}

static FX_LAST: Mutex<Option<Instant>> = Mutex::new(None);
/// How long a shot lights Chief's arms and gun, and how strongly.
const FLASH_LIGHT_SECS: f32 = 0.08;
const FLASH_LIGHT_STRENGTH: f32 = 0.55;

/// One flash sprite ready to draw: four vertices in Halo first-person space.
struct FlashQuad {
    vm: usize,
    flash: usize,
    verts: [u8; 4 * vmdata::VERTEX_SIZE],
    emissive: [f32; 3],
    /// Recoloured: the sprite's brightness only, times `emissive` (shader flag 16384).
    mono: bool,
}

/// Halo 4's Forerunner guns. They have no muzzle flash of their own and borrow Halo 2's (Plasma
/// Pistol green, Beam Rifle violet, Plasma Rifle blue); Halo 4's are hard-light orange (user,
/// 2026-11-20: "light rifle fires blue bullets instead of orange", "bolt shot has green charge up
/// like plasma pistol").
const FORERUNNER_GUNS: [&str; 6] = ["h4_light_rifle", "h4_suppressor", "h4_binary_rifle", "h4_scattershot", "h4_boltshot", "h4_incineration_cannon"];
/// Their flashes' colour (the guns' own glow strips: Light Rifle 1, 0.37, 0; Suppressor shot core
/// #FF6C00; Incineration Cannon head #FF8D00).
const FORERUNNER_FLASH: [f32; 3] = [1.0, 0.42, 0.05];

/// Whose borrowed flashes a gun redraws, and in what colour: Forerunner orange over the partner's
/// for Halo 4's Forerunner guns.
fn flash_recolour(pack: &Pack, vm: usize) -> Option<(usize, [f32; 3])> {
    if !FORERUNNER_GUNS.contains(&pack.vms[vm].key.as_str()) {
        return None;
    }
    let src = flash_source(pack, vm);
    (src != vm).then_some((src, FORERUNNER_FLASH))
}

/// A borrowed flash's tint in the recolour, as bright as its own strongest channel.
fn recoloured(tint: [f32; 3], to: Option<[f32; 3]>) -> [f32; 3] {
    to.map_or(tint, |c| v_scale(c, tint[0].max(tint[1]).max(tint[2])))
}

fn rand01() -> f32 {
    static SEED: AtomicU32 = AtomicU32::new(0x9E37_79B9);
    let mut x = SEED.load(Ordering::Relaxed);
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    SEED.store(x, Ordering::Relaxed);
    (x >> 8) as f32 / (1u32 << 24) as f32
}

/// Whose muzzle flashes a gun shows: its own, else its Halo 2 effects partner's (weapon "fx="; the
/// Halo 3 / ODST / Reach guns have none converted yet: user, 2026-10-30 "no bullets come out no
/// effects"). The partner's flashes are placed at the same-named marker on this gun.
fn flash_source(pack: &Pack, vm: usize) -> usize {
    let v = &pack.vms[vm];
    if !v.flashes.is_empty() {
        return vm;
    }
    // A gun with its own beam (Focus Rifle, Sentinel Beam, Spartan Laser) doesn't borrow Halo 2's
    // flash: the Beam Rifle's, re-lit 30 times a second, was a glare over the Focus Rifle.
    // Beams only: Halo 4's bullets have their own tracers now too, and counted as beams they lost
    // their muzzle flash (user, 2026-11-14: "assault rifle doesnt show the little shooting effect at
    // the end of the gun when firing").
    let own_beam = crate::h2data::weapon_index(&v.key)
        .and_then(|w| crate::weapons::def(w).barrel.proj.as_ref().map(|p| p.name.clone()))
        .is_some_and(|p| {
            ["beam", "laser", "sentinel", "focus"].iter().any(|k| p.contains(k)) && pack.find(&format!("pfx:{p}")).is_some()
        });
    if own_beam {
        return vm;
    }
    crate::h2data::weapon_index(&v.key)
        .map(|w| crate::weapons::def(w).fx.as_str())
        .filter(|k| !k.is_empty())
        .and_then(|k| pack.find(k))
        .filter(|&p| !pack.vms[p].flashes.is_empty())
        .unwrap_or(vm)
}

fn new_particles(pack: &Pack, vm: usize, now: Instant) -> Vec<Particle> {
    let src = flash_source(pack, vm);
    pack.vms[src]
        .flashes
        .iter()
        .enumerate()
        .map(|(i, f)| Particle {
            src,
            flash: i,
            sprite: ((rand01() * f.sprites.len() as f32) as usize).min(f.sprites.len().saturating_sub(1)),
            roll: rand01() * std::f32::consts::TAU,
            start: now,
        })
        .collect()
}

fn put_vertex(out: &mut [u8], i: usize, p: [f32; 3], n: [f32; 3], uv: [f32; 2]) {
    let o = i * vmdata::VERTEX_SIZE;
    for (k, x) in p.iter().chain(n.iter()).chain(uv.iter()).enumerate() {
        out[o + k * 4..o + k * 4 + 4].copy_from_slice(&x.to_le_bytes());
    }
    out[o + 32..o + 36].copy_from_slice(&[0, 0, 0, 0]);
    out[o + 36..o + 40].copy_from_slice(&[255, 0, 0, 0]);
}

/// Sprites for a hand's live flashes, at the gun's markers in this frame's pose (Halo's particle
/// billboards: screen facing, or stretched along the marker's direction and turned to the camera).
fn flash_quads(pack: &Pack, vm: usize, world: &[M4], particles: &[Particle], now: Instant, out: &mut Vec<FlashQuad>) {
    let v = &pack.vms[vm];
    let recolour = flash_recolour(pack, vm);
    for p in particles {
        let Some(f) = pack.vms.get(p.src).and_then(|s| s.flashes.get(p.flash)) else { continue };
        let age = now.saturating_duration_since(p.start).as_secs_f32();
        if age >= f.life || out.len() >= MAX_FLASH_QUADS {
            continue;
        }
        // A borrowed flash's marker may be named differently on this gun: the barrel's then.
        let Some(m) = v.markers.iter().find(|m| m.name == f.marker).or_else(|| {
            ["primary_trigger", "primary trigger", "muzzle", "barrel"].iter().find_map(|n| v.markers.iter().find(|m| m.name == *n))
        }) else {
            continue;
        };
        let Some(node) = world.get(m.node) else { continue };
        let mw = vmdata::mul(&vmdata::trs_matrix(&Trs { r: m.r, t: m.t, s: 1.0 }), node);
        let pos = [mw[3][0], mw[3][1], mw[3][2]];
        let dir = v_norm([mw[0][0], mw[0][1], mw[0][2]]).unwrap_or([1.0, 0.0, 0.0]);
        let Some(&(rect, reg)) = f.sprites.get(p.sprite) else { continue };
        let (su, sv) = ((rect[1] - rect[0]).max(1e-4), (rect[3] - rect[2]).max(1e-4));
        let (tw, th) = pack.textures.get(f.texture.max(0) as usize).map_or((1.0, 1.0), |t| (t.w as f32, t.h as f32));
        let k = age / f.life;
        let len = f.size * (f.scale[0] + (f.scale[1] - f.scale[0]) * k);
        let hgt = len * (sv * th) / (su * tw);
        let (fu, fv) = ((reg[0] / su).clamp(0.0, 1.0), (reg[1] / sv).clamp(0.0, 1.0));
        let (a_axis, b_axis) = if f.billboard == 1 {
            (dir, v_norm(v_cross(dir, pos)).unwrap_or([0.0, 0.0, 1.0]))
        } else {
            // Halo first-person space: screen right is -Y, screen up is +Z.
            let (s, c) = p.roll.sin_cos();
            ([0.0, -c, s], [0.0, s, c])
        };
        let normal = v_norm(v_scale(pos, -1.0)).unwrap_or([-1.0, 0.0, 0.0]);
        let mut verts = [0u8; 4 * vmdata::VERTEX_SIZE];
        for (i, (a, b)) in [(0.0f32, 0.0f32), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].into_iter().enumerate() {
            let along = len * (a - fu);
            let across = -hgt * (b - fv);
            let pt = [
                pos[0] + a_axis[0] * along + b_axis[0] * across,
                pos[1] + a_axis[1] * along + b_axis[1] * across,
                pos[2] + a_axis[2] * along + b_axis[2] * across,
            ];
            put_vertex(&mut verts, i, pt, normal, [rect[0] + a * su, rect[2] + b * sv]);
        }
        let fade = 1.0 - age / f.life;
        // The sprite's texture is its source's (a borrowed flash or a charge glow lives on another
        // pack entry; the gun's own list didn't have it, so those never drew).
        let to = recolour.filter(|(s, _)| *s == p.src).map(|(_, c)| c);
        out.push(FlashQuad { vm: p.src, flash: p.flash, verts, emissive: v_scale(recoloured(f.tint, to), fade), mono: to.is_some() });
    }
}

// ---------------------------------------------------------------------------- Chief's legs

/// Chief's legs under the camera (what you see looking down), animated with his own Halo 2 biped
/// animations: idle, the four-way run cycles blended by direction and cycled by distance, airborne
/// and landings, standing or crouched. `legs=0` in halomod_viewmodel.txt turns them off.
struct LegAnim {
    last_feet: Option<([f32; 3], Instant)>,
    vel: [f32; 3],
    phase: f32,
    t0: Instant,
    airborne_since: Option<Instant>,
    landed_at: Option<(Instant, bool)>,
    /// Standing eye height above the feet (m), smoothed: sizes the legs.
    eye_height: f32,
    logged: bool,
    /// Where the hips face (radians in the ground plane); they lag the camera when standing still.
    yaw: Option<f32>,
    /// A turn in place (Halo 2's turn_left / turn_right): hips' yaw at the start, seconds in, left.
    turn: Option<(f32, f32, bool)>,
    /// Crouch, smoothed 0..1, and the velocity the animation follows (smoothed).
    crouch_w: f32,
    vel_s: [f32; 3],
    /// Falling fast while the game moves Chief (its own state isn't readable): since when.
    fall_since: Option<Instant>,
    /// The weapon class whose stance the legs take, last known.
    class: String,
    /// The camera's head target relative to the pelvis in the aim frame (wu), moved toward the
    /// head marker at most CAM_TARGET_RATE (bipeds.cpp function_de190).
    head_target: Option<[f32; 3]>,
}

/// Chief's biped tag (objects\characters\masterchief\masterchief): standing still the legs stay
/// planted until the aim is this far round (Stationary Turning Threshold, cosine 0.1736), then
/// turn in place; moving, they turn after the aim at Moving Turning Speed.
const LEGS_TURN_START: f32 = 80.0 * std::f32::consts::PI / 180.0;
const LEGS_MOVING_TURN_SPEED: f32 = 486.2 * std::f32::consts::PI / 180.0;
/// Most the upper body twists from the legs (the aiming screen covers 90 degrees each way).
const LEGS_TWIST_MAX: f32 = 85.0 * std::f32::consts::PI / 180.0;
/// Halo 2's first-person camera moves toward Chief's head as he looks down (unknown_0de080.cpp
/// function_df380): from Camera Interpolation Start to End (degrees below level, cosine ease), by
/// the forward / side / vertical movement scales of the gap to the head marker (relative to the
/// pelvis, at least the Camera Exclusion Distance in front of it).
const CAM_FOLLOW_START: f32 = 15.0;
const CAM_FOLLOW_END: f32 = 90.0;
const CAM_FOLLOW_SCALE: [f32; 3] = [0.75, 0.5, 0.5];
const CAM_EXCLUSION_WU: f32 = 0.13;
/// The head target moves at most 0.01 wu per 1/30 s tick.
const CAM_TARGET_RATE: f32 = 0.3;
const CROUCH_CAMERA_WU: f32 = 0.45;

fn wrap_angle(a: f32) -> f32 {
    (a + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

static LEGS: Mutex<Option<LegAnim>> = Mutex::new(None);

/// Chief's camera height (wu): his biped tag's standing camera height (movement.txt).
fn chief_camera_wu() -> f32 {
    crate::h2data::movement().filter(|m| m.camera_standing > 0.0).map_or(0.62, |m| m.camera_standing / METRES_PER_WU)
}

fn chief_crouch_camera_wu() -> f32 {
    crate::h2data::movement().filter(|m| m.camera_crouching > 0.0).map_or(CROUCH_CAMERA_WU, |m| m.camera_crouching / METRES_PER_WU)
}

/// The body's animation for a weapon class ("rifle", "pistol", ...), crouched or not; falls back
/// to standing, then to the rifle's.
fn body_anim(v: &vmdata::Viewmodel, class: &str, typ: &str, crouch: bool, label: &str) -> Option<usize> {
    body_entry(v, class, typ, crouch, "actions", label)
}

/// `typ`: the weapon's own variant in the graph (Halo 3's "ftt", "mp", "pgt"), else "any".
fn body_entry(v: &vmdata::Viewmodel, class: &str, typ: &str, crouch: bool, kind: &str, label: &str) -> Option<usize> {
    let modes: &[&str] = if crouch { &["crouch", "combat"] } else { &["combat"] };
    // Reach's graph has no forward run for rifles, pistols or the hammer (move_back / left / right
    // only): the unarmed one (its sword run) stands in, or the legs hovered walking forward (user,
    // 2026-11-07: "halo reaches legs hover instead of play a walking animation").
    for c in [class, "rifle", "unarmed"] {
        for m in modes {
            for t in [typ, "any"] {
                if let Some(i) = v.actions.get(&format!("{m}/{c}/{t}/{kind}:{label}")) {
                    return Some(*i);
                }
            }
        }
    }
    None
}

/// The body's aiming overlay (its aiming screen at the aim's yaw from the hips and its pitch,
/// radians, left and up positive): it bends Chief over as he looks down.
fn apply_body_aim(v: &vmdata::Viewmodel, a: &vmdata::Anim, yaw: f32, pitch: f32, pose: &mut [Trs]) {
    let Some(s) = usize::try_from(a.blend_screen).ok().and_then(|i| v.screens.get(i)) else { return };
    let (r, l) = (s.right_frames as f32, s.left_frames as f32);
    let (dn, up) = (s.down_frames as f32, s.up_frames as f32);
    let yaw_per = if yaw < 0.0 { s.right_yaw } else { s.left_yaw };
    let col = if yaw_per < 1e-4 { 0.0 } else { (yaw / yaw_per).clamp(-r, l) } + r;
    let pitch_per = if pitch < 0.0 { s.down_pitch } else { s.up_pitch };
    let row = if pitch_per < 1e-4 { 0.0 } else { (pitch / pitch_per).clamp(-dn, up) } + dn;
    let columns = r + l + 1.0;
    let (lower, upper) = (row.floor().clamp(0.0, dn + up), row.ceil().clamp(0.0, dn + up));
    a.apply_overlay_rows(columns * lower + col, columns * upper + col, row - lower, 1.0, pose);
}

/// Chief carrying a third-person weapon (thirdperson.rs): his whole body, its animation class
/// and type, the weapon's pack key, and his run speed share (Halo 3's movement penalty).
struct Carry<'a> {
    body: &'a str,
    class: &'a str,
    typ: &'a str,
    weapon: &'a str,
    speed: f32,
}

fn legs_draw(pack: &Pack, cam: &crate::combat::CamSnap, hand: f32) -> Option<HandDraw> {
    if !settings().legs && !cfg!(test) {
        return None;
    }
    body_draw(pack, cam, hand, None)?.into_iter().next()
}

/// Whose legs you see looking down: the armour of the game whose gun is in your right hand (user,
/// 2026-10-31: "when you pick up the games respective gun the character model changes to that
/// characters skin ... that way it can match the legs"). Halo 3's, ODST's and Reach's first-person
/// bodies come with their gun packs. Halo: Combat Evolved has no first-person body, so its guns show
/// no legs (user, 2026-10-31: "can we just despawn the ce legs? since ce does not have a first
/// person model?"; building them from CE Chief's third-person model is left for later).
fn legs_body(pack: &Pack) -> Option<usize> {
    let game = if cfg!(test) {
        std::env::var("VMTEST_LEGS_GAME").unwrap_or_default()
    } else {
        crate::weapons::snapshot().map(|s| crate::weapons::def(s.right.weapon).game.clone()).unwrap_or_default()
    };
    let wanted: &[&str] = match game.as_str() {
        "h3" => &["body:h3"],
        "reach" => &["body:reach"],
        "h4" => &["body:h4"],
        "odst" => &["body:odst", "body:h3"],
        "ce" => return None,
        _ => &[],
    };
    wanted.iter().find_map(|k| pack.find(k)).or_else(|| pack.find("body:masterchief"))
}

/// Chief's body: his first-person legs (`carry` None), or all of him in third person carrying a
/// Halo 3 turret, which is drawn in his hands.
fn body_draw(pack: &Pack, cam: &crate::combat::CamSnap, hand: f32, carry: Option<&Carry>) -> Option<Vec<HandDraw>> {
    let vi = match carry {
        Some(c) => pack.find(c.body)?,
        None => match legs_body(pack) {
            Some(i) => i,
            None => {
                // No legs (a CE gun): start afresh when they come back.
                if let Ok(mut g) = LEGS.lock() {
                    *g = None;
                }
                return None;
            }
        },
    };
    let v = &pack.vms[vi];
    let now = Instant::now();
    let Ok(mut guard) = LEGS.lock() else { return None };
    let la = guard.get_or_insert_with(|| LegAnim {
        last_feet: None,
        vel: [0.0; 3],
        phase: 0.0,
        t0: now,
        airborne_since: None,
        landed_at: None,
        eye_height: 1.55,
        logged: false,
        yaw: None,
        turn: None,
        crouch_w: 0.0,
        vel_s: [0.0; 3],
        fall_since: None,
        class: "rifle".to_string(),
        head_target: None,
    });
    if carry.is_none() && crate::movement::legs_hidden() && !cfg!(test) {
        la.last_feet = None;
        la.yaw = None;
        la.turn = None;
        la.head_target = None;
        return None;
    }

    // The stance follows the weapon in hand (two guns: the dual set).
    if let Some(c) = carry {
        la.class = c.class.to_string();
    } else if let Some(s) = crate::weapons::snapshot() {
        la.class = if s.left.is_some() { "dual".to_string() } else { crate::weapons::def(s.right.weapon).class.clone() };
    }
    let class = la.class.clone();
    let typ = carry.map_or("any", |c| c.typ).to_string();

    // Movement: the controller's state when it drives, else from the feet.
    let feet = cam.feet;
    let mut on_ground = true;
    let mut crouch = 0.0;
    // Offline: VMTEST_LEGS_VEL=<forward m/s> runs the legs that fast along the view.
    let test_vel = if cfg!(test) { std::env::var("VMTEST_LEGS_VEL").ok().and_then(|v| v.parse::<f32>().ok()) } else { None };
    if let Some(v) = test_vel {
        let h = (cam.fwd[0] * cam.fwd[0] + cam.fwd[2] * cam.fwd[2]).sqrt().max(1e-3);
        la.vel = [cam.fwd[0] / h * v, 0.0, cam.fwd[2] / h * v];
        la.vel_s = la.vel;
    } else if let Some((vel, ground, c)) = crate::movement::legs_state() {
        la.vel = vel;
        on_ground = ground;
        crouch = c;
    } else if let Some((last, t)) = la.last_feet {
        let dt = now.duration_since(t).as_secs_f32();
        if dt > 0.0 {
            let v = [(feet[0] - last[0]) / dt, (feet[1] - last[1]) / dt, (feet[2] - last[2]) / dt];
            let ok = (v[0] * v[0] + v[2] * v[2]).sqrt() < 30.0;
            let k = (dt * 10.0).min(1.0);
            for i in 0..3 {
                la.vel[i] += ((if ok { v[i] } else { 0.0 }) - la.vel[i]) * k;
            }
            // Airborne only after a real fall (walking down slopes isn't one).
            if la.vel[1] < -3.0 {
                la.fall_since.get_or_insert(now);
            } else {
                la.fall_since = None;
            }
            on_ground = la.fall_since.map_or(true, |t| now.duration_since(t).as_secs_f32() < 0.2);
        }
    }
    let dt = la.last_feet.map_or(0.0, |(_, t)| now.duration_since(t).as_secs_f32()).min(0.1);
    la.last_feet = Some((feet, now));
    // The animation follows a smoothed velocity and crouch (no pops between cycles and poses).
    let ks = (dt * 12.0).min(1.0);
    for i in 0..3 {
        la.vel_s[i] += (la.vel[i] - la.vel_s[i]) * ks;
    }
    la.crouch_w += (crouch.clamp(0.0, 1.0) - la.crouch_w) * (dt * 8.0).min(1.0);
    let crouched = la.crouch_w > 0.5;
    if crouch < 0.05 && carry.is_none() {
        // The eye height standing level: the mod's own camera tilts the eyes about the neck (lib.rs),
        // which lowers them looking down; that mustn't shrink the legs.
        let eh = cam.eye[1] - feet[1] - crate::neck_tilt_rise(cam.up, cam.fwd);
        if eh > 0.8 && eh < 3.0 {
            la.eye_height += (eh - la.eye_height) * (dt * 2.0).min(1.0);
        }
    }

    // Airborne and landing.
    if !on_ground {
        la.airborne_since.get_or_insert(now);
        la.landed_at = None;
    } else if let Some(t) = la.airborne_since.take() {
        let hard = la.vel[1] < -15.0 || now.duration_since(t).as_secs_f32() > 2.0;
        la.landed_at = Some((now, hard));
    }

    // Where the hips face. Moving (or in the air) they turn after the aim at Chief's moving
    // turning speed; standing still they stay planted until the aim is LEGS_TURN_START round,
    // then turn in place with his turn animation.
    let speed = (la.vel_s[0] * la.vel_s[0] + la.vel_s[2] * la.vel_s[2]).sqrt();
    let cam_yaw = cam.fwd[2].atan2(cam.fwd[0]);
    let body_yaw = *la.yaw.get_or_insert(cam_yaw);
    let diff = wrap_angle(cam_yaw - body_yaw);
    let turn_anim = |left: bool| body_anim(v, &class, &typ, crouched, if left { "turn_left" } else { "turn_right" });
    let new_yaw = if speed > 0.3 || !on_ground {
        la.turn = None;
        body_yaw + (LEGS_MOVING_TURN_SPEED * dt).min(diff.abs()).copysign(diff)
    } else {
        if la.turn.is_none() && diff.abs() > LEGS_TURN_START {
            // Which way is left: the aim's side of the hips' own frame.
            let (_, left_axis, _) = frame_for([body_yaw.cos(), 0.0, body_yaw.sin()], hand)?;
            let left = v_dot(cam.fwd, left_axis) > 0.0;
            la.turn = Some((body_yaw, 0.0, left));
        }
        match la.turn.as_mut() {
            Some((from, el, left)) => {
                *el += dt;
                let dur = turn_anim(*left).map_or(0.6, |i| v.anims[i].duration()).max(0.2);
                let k = (*el / dur).clamp(0.0, 1.0);
                let ease = k * k * (3.0 - 2.0 * k);
                let y = *from + wrap_angle(cam_yaw - *from) * ease;
                if k >= 1.0 {
                    la.turn = None;
                }
                y
            }
            None => body_yaw,
        }
    };
    let twist = wrap_angle(cam_yaw - new_yaw).clamp(-LEGS_TWIST_MAX, LEGS_TWIST_MAX);
    la.yaw = Some(cam_yaw - twist);
    let by = cam_yaw - twist;
    let (fwd, left, up) = frame_for([by.cos(), 0.0, by.sin()], hand)?;
    let f = la.vel_s[0] * fwd[0] + la.vel_s[2] * fwd[2];
    let l = la.vel_s[0] * left[0] + la.vel_s[2] * left[2];

    // Standing: Halo 2's own idle for the weapon class (bladed for rifles); crouched, the crouch idle.
    let t = now.duration_since(la.t0).as_secs_f32();
    let sample = |label: &str, crouch: bool, frame: Option<f32>| -> Option<Vec<Trs>> {
        let a = &v.anims[body_anim(v, &class, &typ, crouch, label)?];
        let mut p = v.default_pose();
        a.apply_base(frame.map_or_else(|| a.frame_at(t, true), |f| f * (a.frames as f32 - 1.0)), &mut p);
        Some(p)
    };
    let mut pose = sample("idle", false, None).unwrap_or_else(|| v.default_pose());
    if la.crouch_w > 0.01 {
        if let Some(p) = sample("idle", true, None) {
            for n in 0..pose.len() {
                pose[n] = vmdata::blend(&pose[n], &p[n], la.crouch_w);
            }
        }
    }
    // Turning in place.
    if let Some((_, el, left)) = la.turn {
        if let Some(i) = turn_anim(left) {
            let a = &v.anims[i];
            let k = (el / a.duration().max(0.2)).clamp(0.0, 1.0);
            let mut p = v.default_pose();
            a.apply_base(k * (a.frames as f32 - 1.0), &mut p);
            // Ease in and out of the turn over its first and last 0.1 s.
            let w = (el / 0.1).min((a.duration() - el) / 0.1).clamp(0.0, 1.0);
            for n in 0..pose.len() {
                pose[n] = vmdata::blend(&pose[n], &p[n], w);
            }
        }
    }
    if on_ground && speed > 0.05 {
        // Four-way run: the two cycles either side of the direction, blended by angle.
        let ang = l.atan2(f); // 0 front, +pi/2 left, -pi/2 right
        let labels = ["move_front", "move_left", "move_back", "move_right"];
        let q = (ang.rem_euclid(std::f32::consts::TAU)) / std::f32::consts::FRAC_PI_2;
        let i0 = q.floor() as usize % 4;
        let i1 = (i0 + 1) % 4;
        let k = q - q.floor();
        let run = crate::h2data::movement().map_or(6.86, |m| if crouched { m.crouch_forward.max(0.5) } else { m.run_forward })
            * carry.map_or(1.0, |c| c.speed.clamp(0.1, 1.0));
        let cycle_secs = body_anim(v, &class, &typ, crouched, "move_front").map_or(0.667, |i| v.anims[i].duration());
        la.phase = (la.phase + dt * speed / (run * cycle_secs).max(0.1)).fract();
        if let (Some(a), Some(b)) = (sample(labels[i0], crouched, Some(la.phase)), sample(labels[i1], crouched, Some(la.phase))) {
            let w = (speed / 1.2).clamp(0.0, 1.0);
            for n in 0..pose.len() {
                let m = vmdata::blend(&a[n], &b[n], k);
                pose[n] = vmdata::blend(&pose[n], &m, w);
            }
        }
    }
    if let Some(since) = la.airborne_since {
        if let Some(i) = body_anim(v, &class, &typ, crouched, "airborne") {
            let a = &v.anims[i];
            let mut p = v.default_pose();
            a.apply_base(a.frame_at(now.duration_since(since).as_secs_f32(), false), &mut p);
            let w = (now.duration_since(since).as_secs_f32() / 0.15).clamp(0.0, 1.0);
            for n in 0..pose.len() {
                pose[n] = vmdata::blend(&pose[n], &p[n], w);
            }
        }
    }
    if let Some((at, hard)) = la.landed_at {
        let label = if hard { "land_hard" } else { "land_soft" };
        if let Some(i) = body_anim(v, &class, &typ, crouched, label) {
            let a = &v.anims[i];
            let el = now.duration_since(at).as_secs_f32();
            let hold = a.duration().min(if hard { 0.8 } else { 0.35 });
            if el < hold + 0.2 {
                let mut p = v.default_pose();
                a.apply_base(a.frame_at(el, false), &mut p);
                let w = if el < hold { 1.0 } else { 1.0 - (el - hold) / 0.2 };
                for n in 0..pose.len() {
                    pose[n] = vmdata::blend(&pose[n], &p[n], w.clamp(0.0, 1.0));
                }
            } else {
                la.landed_at = None;
            }
        }
    }

    // The upper body aims where you look (it bends Chief over looking down; the head marker the
    // camera follows comes from it).
    let pitch = cam.fwd[1].clamp(-1.0, 1.0).asin();
    // The aim in the hips' frame: forward along the hips, left positive.
    let aim_f = v_dot(cam.fwd, fwd);
    let aim_l = v_dot(cam.fwd, left);
    let aim_yaw = aim_l.atan2(aim_f);
    let aim_label = if speed > 0.3 { "aim_move_up" } else { "aim_still_up" };
    if let Some(i) = body_entry(v, &class, &typ, crouched, "overlays", aim_label) {
        apply_body_aim(v, &v.anims[i], aim_yaw, pitch, &mut pose);
    }
    if let Some(c) = carry {
        // Hands on the weapon (grip), the pick-up (ready), and the recoil of each shot (fire_1).
        let (fired, held) = crate::thirdperson::timing();
        let play = |label: &str, t: Option<f32>, pose: &mut Vec<Trs>| {
            let Some(i) = body_entry(v, &class, &typ, false, "overlays", label) else { return };
            let a = &v.anims[i];
            let f = match t {
                None => 0.0,
                Some(t) if t < a.duration() => a.frame_at(t, false),
                Some(_) => return,
            };
            if a.kind == 1 {
                a.apply_overlay(f, 1.0, pose);
            } else {
                a.apply_base(f, pose);
            }
        };
        play("grip", None, &mut pose);
        if held.is_some() {
            play("ready", held, &mut pose);
        }
        if fired.is_some() {
            play("fire_1", fired, &mut pose);
        }
        let world = vmdata::world_matrices(v, &pose, &vmdata::IDENTITY);
        if !la.logged {
            la.logged = true;
            log(&format!("VIEWMODEL: Chief drawn in third person carrying {} ({} {})", c.weapon, c.class, c.typ));
        }
        return Some(carry_draws(pack, vi, &world, la.eye_height, cam, (fwd, left, up), c));
    }
    let world = vmdata::world_matrices(v, &pose, &vmdata::IDENTITY);

    // Halo 2's first-person camera, in the body's model space (wu; X forward, Y left, Z up): above
    // the feet at the camera height, moved toward the head as you look down (function_df380).
    let cam_h = chief_camera_wu() + (chief_crouch_camera_wu() - chief_camera_wu()) * la.crouch_w;
    let mut camera = [0.0, 0.0, cam_h];
    let pelvis = [world[0][3][0], world[0][3][1], world[0][3][2]];
    if let Some(mk) = v.markers.iter().find(|m| m.name == "head") {
        let head = vmdata::transform_point(mk.t, &world[mk.node]);
        // The aim frame on the ground: forward and left of the view.
        let (af, al) = {
            let m = (aim_f * aim_f + aim_l * aim_l).sqrt();
            if m > 1e-4 { ([aim_f / m, aim_l / m], [-aim_l / m, aim_f / m]) } else { ([1.0, 0.0], [0.0, 1.0]) }
        };
        let in_aim = |p: [f32; 3]| {
            let d = [p[0] - pelvis[0], p[1] - pelvis[1]];
            [af[0] * d[0] + af[1] * d[1], al[0] * d[0] + al[1] * d[1], p[2] - pelvis[2]]
        };
        let want = in_aim(head);
        let target = la.head_target.get_or_insert(want);
        for k in 0..3 {
            target[k] += (want[k] - target[k]).clamp(-CAM_TARGET_RATE * dt, CAM_TARGET_RATE * dt);
        }
        let down = (-pitch).to_degrees().max(0.0);
        let s = ((down - CAM_FOLLOW_START) / (CAM_FOLLOW_END - CAM_FOLLOW_START)).clamp(0.0, 1.0);
        let s = (1.0 - (std::f32::consts::PI * s).cos()) * 0.5;
        if s > 0.0 {
            let local = in_aim(camera);
            let d = [
                CAM_FOLLOW_SCALE[0] * (target[0].max(CAM_EXCLUSION_WU) - local[0]) * s,
                CAM_FOLLOW_SCALE[1] * (target[1] - local[1]) * s,
                CAM_FOLLOW_SCALE[2] * (target[2] - local[2]) * s,
            ];
            camera[0] += af[0] * d[0] + al[0] * d[1];
            camera[1] += af[1] * d[0] + al[1] * d[1];
            camera[2] += d[2];
        }
        if cfg!(test) {
            println!("legs: pitch {:.1} pelvis {:.3?} head {:.3?} target {:.3?} camera {:.3?} follow {:.2}", pitch.to_degrees(), pelvis, head, target, camera, s);
        }
    }

    // Place the body so that camera point is the game's eye across the ground; up and down, the
    // feet stay on the game's ground (Halo 2's camera also dips as Chief bends, the game's doesn't).
    // Size: Chief's camera height maps to the camera's height above the feet.
    let k = la.eye_height / chief_camera_wu();
    let back = settings().legs_back;
    let off = [
        -(fwd[0] * camera[0] + left[0] * camera[1]) * k - fwd[0] * back,
        feet[1] - cam.eye[1],
        -(fwd[2] * camera[0] + left[2] * camera[1]) * k - fwd[2] * back,
    ];
    let place: M4 = [
        [fwd[0] * k, fwd[1] * k, fwd[2] * k, 0.0],
        [left[0] * k, left[1] * k, left[2] * k, 0.0],
        [up[0] * k, up[1] * k, up[2] * k, 0.0],
        [off[0], off[1], off[2], 1.0],
    ];
    let palette: Vec<M4> = vmdata::skin_palette(v, &world).iter().map(|s| vmdata::mul(s, &place)).collect();
    if !la.logged {
        la.logged = true;
        log(&format!(
            "VIEWMODEL: Chief's first-person body drawn ({} stance, scale {:.2} m per wu, eye {:.2} m)",
            class, k, la.eye_height
        ));
    }
    // Chief's own legs ignore the game's depth: the game still writes its hidden body there and the
    // camera sits in that body's head, so looking down it covered them (2026-11-10, user: "legs arent
    // drawn anymore"; with the depth test off they showed). Nothing else comes between the eyes and
    // the legs. Active Camo hides them like the arms and gun (user, 2026-11-29: "my gun goes
    // invisible but my legs dont").
    Some(vec![HandDraw { vm: vi, palette, right_arm_only: false, inputs: [0.0; vmdata::INPUT_COUNT], depth: 0, team: None, glow: crate::abilities::camo_glow(), near_cut: 0.0, camo: crate::abilities::cloaked() }])
}

/// Chief's whole body at his feet, and the carried weapon with its right_hand marker on his.
fn carry_draws(
    pack: &Pack,
    vi: usize,
    world: &[M4],
    eye_height: f32,
    cam: &crate::combat::CamSnap,
    (fwd, left, up): ([f32; 3], [f32; 3], [f32; 3]),
    c: &Carry,
) -> Vec<HandDraw> {
    let v = &pack.vms[vi];
    let k = eye_height / chief_camera_wu();
    let base = v_sub(cam.feet, cam.eye);
    let place: M4 = [
        [fwd[0] * k, fwd[1] * k, fwd[2] * k, 0.0],
        [left[0] * k, left[1] * k, left[2] * k, 0.0],
        [up[0] * k, up[1] * k, up[2] * k, 0.0],
        [base[0], base[1], base[2], 1.0],
    ];
    let palette: Vec<M4> = vmdata::skin_palette(v, world).iter().map(|m| vmdata::mul(m, &place)).collect();
    let mut out = vec![HandDraw { vm: vi, palette, right_arm_only: false, inputs: [0.0; vmdata::INPUT_COUNT], depth: 1, team: None, glow: crate::abilities::camo_glow(), near_cut: 0.0, camo: crate::abilities::cloaked() }];
    let marker_at = |vm: &vmdata::Viewmodel, nodes: &[M4], name: &str| -> Option<M4> {
        let m = vm.markers.iter().find(|m| m.name == name)?;
        Some(vmdata::mul(&vmdata::trs_matrix(&Trs { r: m.r, t: m.t, s: 1.0 }), nodes.get(m.node)?))
    };
    let (Some(wi), Some(hand_at)) = (pack.find(&format!("world:{}", c.weapon)), marker_at(v, world, "right_hand")) else {
        return out;
    };
    let w = &pack.vms[wi];
    let wworld = vmdata::world_matrices(w, &w.default_pose(), &vmdata::IDENTITY);
    // Halo 3 attaches a held weapon's origin to the unit's right_hand marker (checked offline: so
    // Chief's left hand lands on each turret's top handle; lining up the turret's own right_hand
    // marker instead left it 0.15-0.25 m off and the guns tilted).
    let mut attach = vmdata::mul(&hand_at, &place);
    // Reach's turrets aren't built around Halo 3's hold: at Chief's right_hand marker one hung
    // pointing at the ground (user, 2026-11-07: "halo reach machine gun turrent is pointed down
    // when held"). Turned about Chief's right hand so the gun's left handle meets his left hand
    // and its barrel points ahead. Halo 4's too (user, 2026-11-13: "halo 4 turrent too low when
    // held": it hung from his right hand, barrel to the ground).
    if w.key.starts_with("world:reach_") || w.key.starts_with("world:h4_") {
        let pt = |m: &M4| [m[3][0], m[3][1], m[3][2]];
        let gun_at = |name: &str| marker_at(w, &wworld, name).map(|m| pt(&vmdata::mul(&m, &attach)));
        let chief_at = |name: &str| v.node(name).map(|n| pt(&vmdata::mul(&world[n], &place)));
        let muzzle = ["primary_trigger", "primary trigger", "muzzle", "barrel"].iter().find_map(|n| gun_at(n));
        if let (Some(grh), Some(glh), Some(gmz), Some(crh), Some(clh)) = (gun_at("right_hand"), gun_at("left_hand"), muzzle, chief_at("r_hand"), chief_at("l_hand")) {
            let frame = |a: [f32; 3], b: [f32; 3]| -> Option<[[f32; 3]; 3]> {
                let u = v_norm(a)?;
                let f = v_norm(v_sub(b, v_scale(u, v_dot(b, u))))?;
                Some([u, f, v_cross(u, f)])
            };
            if let (Some(fg), Some(fc)) = (frame(v_sub(glh, grh), v_sub(gmz, grh)), frame(v_sub(clh, crh), fwd)) {
                let mut rot: M4 = vmdata::IDENTITY;
                for i in 0..3 {
                    for j in 0..3 {
                        rot[i][j] = (0..3).map(|k| fg[k][i] * fc[k][j]).sum();
                    }
                }
                let tr = |t: [f32; 3]| -> M4 { [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [t[0], t[1], t[2], 1.0]] };
                attach = vmdata::mul(&vmdata::mul(&vmdata::mul(&attach, &tr(v_scale(grh, -1.0))), &rot), &tr(crh));
            }
        }
    }
    // The carried gun's muzzle (relative to the camera eye): its shots start there, not at
    // Chief's head (user, 2026-10-30: "plasma turret's shots come from Chief's helmet in 3P").
    if let Some(m) = ["primary_trigger", "primary trigger", "muzzle", "barrel"].iter().find_map(|n| marker_at(w, &wworld, n)) {
        let at = vmdata::mul(&m, &attach);
        if let Ok(mut g) = CARRY_MUZZLE.lock() {
            *g = Some(([at[3][0], at[3][1], at[3][2]], Instant::now()));
        }
    }
    let palette: Vec<M4> = vmdata::skin_palette(w, &wworld).iter().map(|m| vmdata::mul(m, &attach)).collect();
    out.push(HandDraw { vm: wi, palette, right_arm_only: false, inputs: [0.0; vmdata::INPUT_COUNT], depth: 1, team: None, glow: crate::abilities::camo_glow(), near_cut: 0.0, camo: crate::abilities::cloaked() });
    if cfg!(test) {
        let at = |m: &M4| [m[3][0], m[3][1], m[3][2]];
        let lh = v.node("l_hand").map(|n| at(&vmdata::mul(&world[n], &place)));
        let rh = v.node("r_hand").map(|n| at(&vmdata::mul(&world[n], &place)));
        let gl = marker_at(w, &wworld, "left_hand").map(|m| at(&vmdata::mul(&m, &attach)));
        let gr = marker_at(w, &wworld, "right_hand").map(|m| at(&vmdata::mul(&m, &attach)));
        println!("carry: l_hand {lh:.2?} gun left_hand {gl:.2?} | r_hand {rh:.2?} gun right_hand {gr:.2?}");
    }
    out
}

// ---------------------------------------------------------------------------- world models

/// Pickups, thrown grenades and projectiles as Halo 2 models, drawn in Elden Ring's world with the
/// game camera (no game depth buffer: pickups are only listed when nothing blocks the view to them).
const WORLD_NEAR: f32 = 0.05;
const WORLD_FAR: f32 = 1000.0;
const WORLD_DRAW_DISTANCE: f32 = 60.0;
const MAX_WORLD_DRAWS: usize = 40;

static WORLD_VISIBLE: AtomicBool = AtomicBool::new(false);

/// Set by the HUD every frame: true in normal gameplay (also while zoomed).
pub fn set_world_visible(v: bool) {
    WORLD_VISIBLE.store(v, Ordering::Relaxed);
}

/// True when pickups, grenades and projectiles are drawn as models, so the HUD skips its markers.
pub fn world_models_active() -> bool {
    active() && matches!(PACK.get(), Some(Some(p)) if p.find("world:frag_grenade").is_some())
}

/// The last lists from the game thread (they're read without blocking; a busy frame reuses them).
struct WorldCache {
    pickups: Vec<crate::pickups::Marker>,
    grenades: Vec<crate::combat::Marker>,
    bolts: Vec<crate::combat::BoltMarker>,
    cam: Option<crate::combat::CamSnap>,
    /// Model-space bounds (min, max) per viewmodel index, computed once.
    bounds: Vec<Option<([f32; 3], [f32; 3])>>,
}

static WORLD: Mutex<WorldCache> = Mutex::new(WorldCache { pickups: Vec::new(), grenades: Vec::new(), bolts: Vec::new(), cam: None, bounds: Vec::new() });

fn v_sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn v_dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn v_cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn v_norm(a: [f32; 3]) -> Option<[f32; 3]> {
    let l = v_dot(a, a).sqrt();
    (l > 1e-5).then(|| [a[0] / l, a[1] / l, a[2] / l])
}
fn v_add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn v_scale(a: [f32; 3], k: f32) -> [f32; 3] {
    [a[0] * k, a[1] * k, a[2] * k]
}

/// Rotation about a Halo-space axis (row-vector matrix).
fn axis_rotation(axis: [f32; 3], angle: f32) -> M4 {
    let a = v_norm(axis).unwrap_or([0.0, 0.0, 1.0]);
    let (s, c) = (angle * 0.5).sin_cos();
    vmdata::trs_matrix(&Trs { r: [a[0] * s, a[1] * s, a[2] * s, c], t: [0.0; 3], s: 1.0 })
}

/// Halo model space (wu; X forward, Y left, Z up) to camera-relative Elden Ring world space (m):
/// `local` (in Halo space), then the axes onto forward `d`, the physical left of `d`, and up `u`,
/// then the offset from the eye.
fn placement(local: &M4, d: [f32; 3], left: [f32; 3], u: [f32; 3], offset: [f32; 3]) -> M4 {
    let k = METRES_PER_WU;
    let basis: M4 = [
        [d[0] * k, d[1] * k, d[2] * k, 0.0],
        [left[0] * k, left[1] * k, left[2] * k, 0.0],
        [u[0] * k, u[1] * k, u[2] * k, 0.0],
        [offset[0], offset[1], offset[2], 1.0],
    ];
    vmdata::mul(local, &basis)
}

/// Forward, physical left and up for a direction (left from the camera's handedness `hand`).
fn frame_for(dir: [f32; 3], hand: f32) -> Option<([f32; 3], [f32; 3], [f32; 3])> {
    let d = v_norm(dir)?;
    let side = v_norm(v_cross([0.0, 1.0, 0.0], d)).unwrap_or([1.0, 0.0, 0.0]);
    let right = v_scale(side, hand);
    let left = v_scale(right, -1.0);
    let up = v_norm(v_cross(d, left)).map(|u| if u[1] < 0.0 { v_scale(u, -1.0) } else { u }).unwrap_or([0.0, 1.0, 0.0]);
    Some((d, left, up))
}

/// Model-space bounds of a viewmodel's vertices (bind pose).
fn model_bounds(v: &vmdata::Viewmodel) -> ([f32; 3], [f32; 3]) {
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for m in &v.meshes {
        for c in m.vertices.chunks_exact(vmdata::VERTEX_SIZE) {
            for k in 0..3 {
                let x = f32::from_le_bytes(c[k * 4..k * 4 + 4].try_into().unwrap());
                lo[k] = lo[k].min(x);
                hi[k] = hi[k].max(x);
            }
        }
    }
    if lo[0] > hi[0] {
        ([0.0; 3], [0.0; 3])
    } else {
        (lo, hi)
    }
}

fn hash01(p: [f32; 3]) -> f32 {
    let h = (p[0] * 12.9898 + p[2] * 78.233 + p[1] * 37.719).sin() * 43758.547;
    h - h.floor()
}

/// World-space draws for this frame, and the camera's view-projection for them.
fn world_draws(pack: &Pack, width: u32, height: u32) -> Option<(Vec<HandDraw>, [[f32; 4]; 4])> {
    let Ok(mut w) = WORLD.lock() else { return None };
    if let Some(p) = crate::pickups::markers() {
        w.pickups = p;
    }
    if let Some(v) = crate::combat::world_view() {
        w.grenades = v.grenades;
        w.cam = Some(v.cam);
    }
    if let Some(b) = crate::combat::bolt_markers() {
        w.bolts = b;
    }
    let cam = w.cam?;
    if w.bounds.len() != pack.vms.len() {
        w.bounds = vec![None; pack.vms.len()];
    }
    // Which way is the camera's right, relative to up x forward (the world's handedness).
    let hand = if v_dot(v_cross([0.0, 1.0, 0.0], cam.fwd), cam.right) >= 0.0 { 1.0 } else { -1.0 };
    let no_inputs = [0.0; vmdata::INPUT_COUNT];
    let mut out: Vec<(f32, HandDraw)> = Vec::new();
    // Draws through walls (Promethean Vision), added after the others.
    let mut xray: Vec<(f32, HandDraw)> = Vec::new();
    let mut push = |w: &mut WorldCache, key: &str, local: M4, pos: [f32; 3], dir: [f32; 3], lift_axis: Option<usize>, inputs: [f32; vmdata::INPUT_COUNT]| {
        let Some(vi) = pack.find(key) else { return };
        let off = v_sub(pos, cam.eye);
        let dist = v_dot(off, off).sqrt();
        if dist > WORLD_DRAW_DISTANCE || v_dot(off, cam.fwd) < -1.0 {
            return;
        }
        let Some((d, left, up)) = frame_for(dir, hand) else { return };
        let v = &pack.vms[vi];
        let (lo, _) = *w.bounds[vi].get_or_insert_with(|| model_bounds(v));
        // Rest on the ground: lift by the lowest point along the axis that ends up pointing down.
        let lift = lift_axis.map_or(0.0, |a| -lo[a] * METRES_PER_WU);
        let m = placement(&local, d, left, up, [off[0], off[1] + lift, off[2]]);
        out.push((dist, HandDraw { vm: vi, palette: vec![m; v.nodes.len().max(1)], right_arm_only: false, inputs, depth: 1, team: None, glow: None, near_cut: 0.0, camo: false }));
    };

    // Pickups: guns on their side, grenades on the ground.
    let roll: M4 = [[1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, -1.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
    let pickups = std::mem::take(&mut w.pickups);
    for p in &pickups {
        let yaw = hash01(p.pos) * std::f32::consts::TAU;
        let dir = [yaw.cos(), 0.0, yaw.sin()];
        match p.kind {
            crate::pickups::Kind::Weapon { weapon, mag, .. } => {
                let d = crate::weapons::def(weapon);
                let battery = d.uses_battery().then(|| mag as f32 / 1000.0);
                let rounds = if d.uses_battery() { 0 } else { mag };
                let inputs = vmdata::gun_inputs(rounds, d.mag, battery, 0.0);
                push(&mut w, &format!("world:{}", d.key), roll, p.pos, dir, Some(1), inputs);
            }
            // Halo 3 equipment on the ground, at Chief's size.
            crate::pickups::Kind::Equipment { item } => {
                let it = &crate::abilities::ITEMS[item as usize % crate::abilities::ITEMS.len()];
                let k = crate::abilities::M_PER_WU / METRES_PER_WU;
                let local: M4 = [[k, 0.0, 0.0, 0.0], [0.0, k, 0.0, 0.0], [0.0, 0.0, k, 0.0], [0.0, 0.0, 0.0, 1.0]];
                push(&mut w, &format!("world:h3_eq_{}", it.model), local, p.pos, dir, Some(2), no_inputs);
            }
            crate::pickups::Kind::Grenades { frag, plasma } => {
                let side = frame_for(dir, hand).map_or([0.0; 3], |(_, l, _)| v_scale(l, 0.08));
                if frag > 0 {
                    let at = [p.pos[0] + side[0], p.pos[1], p.pos[2] + side[2]];
                    push(&mut w, "world:frag_grenade", vmdata::IDENTITY, at, dir, Some(2), no_inputs);
                }
                if plasma > 0 {
                    let at = [p.pos[0] - side[0], p.pos[1], p.pos[2] - side[2]];
                    push(&mut w, "world:plasma_grenade", vmdata::IDENTITY, at, dir, Some(2), no_inputs);
                }
            }
        }
    }
    w.pickups = pickups;

    // Thrown grenades tumble in flight.
    let grenades = std::mem::take(&mut w.grenades);
    for g in &grenades {
        let spin = axis_rotation([0.3, 1.0, 0.2], g.age * 11.0);
        let key = if g.plasma { "world:plasma_grenade" } else { "world:frag_grenade" };
        push(&mut w, key, spin, g.pos, [1.0, 0.0, 0.0], None, no_inputs);
    }
    w.grenades = grenades;

    // Halo 3's grav lifts on the spirit springs (gravlift.rs), set on the ground.
    let lifts = crate::gravlift::draws();
    // Halo 3's Forge lift is about a metre across: scaled to span about half the spring (its 5 m
    // radius), standing on the ground (it read as a pickup at Halo's size, 2026-11-06).
    if let Some(vi) = pack.find("world:gravlift") {
        let (lo, hi) = static_bounds(pack, vi);
        let half_m = ((hi[0] - lo[0]).max(hi[1] - lo[1]) * 0.5 * METRES_PER_WU).max(0.05);
        for (pos, radius) in &lifts {
            let s = (radius * 0.45 / half_m).clamp(1.0, 8.0);
            let local: M4 = [[s, 0.0, 0.0, 0.0], [0.0, s, 0.0, 0.0], [0.0, 0.0, s, 0.0], [0.0, 0.0, 0.0, 1.0]];
            let at = [pos[0], pos[1] - lo[2] * METRES_PER_WU * s, pos[2]];
            push(&mut w, "world:gravlift", local, at, [1.0, 0.0, 0.0], None, no_inputs);
        }
    }
    {
        static LOGGED: AtomicBool = AtomicBool::new(false);
        if !lifts.is_empty() && !LOGGED.swap(true, Ordering::Relaxed) {
            log(&format!(
                "VIEWMODEL: {} grav lift(s) to draw, model {}, nearest {:.0} m",
                lifts.len(),
                if pack.find("world:gravlift").is_some() { "found" } else { "MISSING" },
                lifts.iter().map(|(p, _)| v_dot(v_sub(*p, cam.eye), v_sub(*p, cam.eye)).sqrt()).fold(f32::MAX, f32::min)
            ));
        }
    }

    // Armor abilities (abilities.rs), at Chief's size (his bodies are 2.67 m per wu, world models
    // 3.048): Reach's Drop Shield bubble where it was dropped, growing in over 0.4 s; Halo 4's
    // Hardlight Shield held up in front of the view (its Visual Activation Time 0.5 s, from 0.4 of
    // its size: Starting Warm Up Object Scale).
    {
        use crate::abilities::Kind;
        let k = crate::abilities::M_PER_WU / METRES_PER_WU;
        let scaled = |s: f32| -> M4 { [[s, 0.0, 0.0, 0.0], [0.0, s, 0.0, 0.0], [0.0, 0.0, s, 0.0], [0.0, 0.0, 0.0, 1.0]] };
        for z in crate::abilities::zones().iter().filter(|z| z.kind == Kind::DropShield) {
            let Some(vi) = pack.find("world:reach_drop_shield") else { break };
            let (lo, hi) = static_bounds(pack, vi);
            let g = k * (z.start.elapsed().as_secs_f32() / 0.4).clamp(0.05, 1.0);
            // Centred a little above his feet, as Reach's (its sphere_center), the lower part in the ground.
            let at = [z.center[0], z.center[1] + DROP_SHIELD_CENTER_UP - (lo[2] + hi[2]) * 0.5 * METRES_PER_WU * g, z.center[2]];
            push(&mut w, "world:reach_drop_shield", scaled(g), at, [1.0, 0.0, 0.0], None, no_inputs);
            static LOGGED: AtomicBool = AtomicBool::new(false);
            if !LOGGED.swap(true, Ordering::Relaxed) {
                log(&format!(
                    "VIEWMODEL: Drop Shield bubble {:.2} x {:.2} x {:.2} m (gameplay radius {:.2} m)",
                    (hi[0] - lo[0]) * METRES_PER_WU * k,
                    (hi[1] - lo[1]) * METRES_PER_WU * k,
                    (hi[2] - lo[2]) * METRES_PER_WU * k,
                    z.radius
                ));
            }
        }
        // Halo 4's Regeneration Field: a gold band at its edge, and one pulsing out from the centre
        // every REGEN_PULSE_SECS (its heal pulses); both sink into the ground over its last 0.5 s.
        for z in crate::abilities::zones().iter().filter(|z| z.kind == Kind::RegenField) {
            if pack.find("world:h4_regen_ring").is_none() {
                break;
            }
            let t = z.start.elapsed().as_secs_f32();
            // Halo 4's healing_field (stasis_shield_shield): its dome, as wide as the field, drawn as an
            // energy field (converter AbilityGlows), sinking away with the rings at the end.
            if let Some(vi) = pack.find("world:h4_regen_field") {
                let (lo, hi) = static_bounds(pack, vi);
                let half = ((hi[0] - lo[0]).max(hi[1] - lo[1]) * 0.5 * METRES_PER_WU).max(0.01);
                let g = z.radius / half * (t / 0.3).clamp(0.05, 1.0) * (1.0 - ((t - (z.secs - 0.5)) / 0.5).clamp(0.0, 1.0));
                let at = [z.center[0], z.center[1] - (lo[2] + hi[2]) * 0.5 * METRES_PER_WU * g, z.center[2]];
                push(&mut w, "world:h4_regen_field", scaled(g.max(0.01)), at, [1.0, 0.0, 0.0], None, no_inputs);
            }
            let edge = z.radius / METRES_PER_WU;
            let sink = ((t - (z.secs - 0.5)) / 0.5).clamp(0.0, 1.0) * 0.5;
            let grow = (t / 0.3).clamp(0.05, 1.0);
            let at = [z.center[0], z.center[1] - 0.15 - sink, z.center[2]];
            push(&mut w, "world:h4_regen_ring", scaled(edge * grow), at, [1.0, 0.0, 0.0], None, no_inputs);
            let phase = (t / REGEN_PULSE_SECS).fract();
            if phase > 0.05 {
                push(&mut w, "world:h4_regen_ring", scaled(edge * phase), at, [1.0, 0.0, 0.0], None, no_inputs);
            }
        }
        // Halo 3 equipment put down (abilities.rs): its deployed model where it stands (the Grav Lift is
        // drawn by gravlift.rs; the Auto Turret turned to its target).
        for d in crate::abilities::deployed_views() {
            let key = format!("world:h3_dep_{}", d.model);
            if pack.find(&key).is_none() {
                continue;
            }
            let lift = if d.model == "bubbleshield" { None } else { Some(2) };
            push(&mut w, &key, scaled(k * d.grow), d.pos, d.dir, lift, no_inputs);
        }
        // Promethean Vision: an orange band around each enemy it shows, drawn through walls (depth 0),
        // as tall as the enemy. Added to the list at the end (the push helper holds it until then).
        if let Some(vi) = pack.find("world:h4_regen_ring") {
            let n = pack.vms[vi].nodes.len().max(1);
            for (feet, radius, height) in crate::abilities::vision_spots() {
                // A pillar of light as tall as the enemy and a little wider (a thin band at 40 m was a few
                // pixels; nothing showed in game, 11-27).
                let r = (radius * 1.6).max(0.8) / METRES_PER_WU;
                let tall = (height.max(1.0) + 0.4) / (0.12 * METRES_PER_WU);
                let local: M4 = [[r, 0.0, 0.0, 0.0], [0.0, r, 0.0, 0.0], [0.0, 0.0, tall, 0.0], [0.0, 0.0, 0.0, 1.0]];
                let Some((d, left, up)) = frame_for([1.0, 0.0, 0.0], hand) else { continue };
                let off = v_sub(feet, cam.eye);
                let m = placement(&local, d, left, up, off);
                // Sort key 0: always kept (the list is cut to the nearest MAX_WORLD_DRAWS).
                xray.push((0.0, HandDraw { vm: vi, palette: vec![m; n], right_arm_only: false, inputs: no_inputs, depth: 0, team: None, glow: Some([1.0, 0.45, 0.1, 1.0]), near_cut: 0.0, camo: false }));
            }
        }
        // The Autosentry: Halo 4's turret where it hovers, turned to its target (a small gold band if
        // the turret model is missing).
        if let Some((at, dir, grow, _)) = crate::abilities::sentry_pos() {
            if pack.find("world:h4_autosentry").is_some() {
                push(&mut w, "world:h4_autosentry", scaled(k * (0.15 + 0.85 * grow)), at, dir, None, no_inputs);
            } else {
                push(&mut w, "world:h4_regen_ring", scaled(0.25 / METRES_PER_WU), at, [1.0, 0.0, 0.0], None, no_inputs);
            }
        }
        if let Some((Kind::Hardlight, _, secs, _)) = crate::abilities::active() {
            if let Some(vi) = pack.find("world:h4_hardlight") {
                let grow = 0.4 + 0.6 * (secs / 0.5).clamp(0.0, 1.0);
                // Seen from behind (Halo 4 goes third person for it): held up in front of Chief's body.
                let (at, dir) = match crate::abilities::hardlight_anchor() {
                    Some((feet, f)) => {
                        // Tilted with the aim like Halo 4's (its Pitch -10..90 degrees).
                        let m = crate::abilities::M_PER_WU;
                        let pitch = cam.fwd[1].clamp(-1.0, 1.0).asin().clamp(-10f32.to_radians(), 60f32.to_radians());
                        let dir = [f[0] * pitch.cos(), pitch.sin(), f[2] * pitch.cos()];
                        (v_add(v_add(feet, v_scale(f, HARDLIGHT_3P_AHEAD_WU * m)), [0.0, HARDLIGHT_3P_UP_WU * m, 0.0]), dir)
                    }
                    None => (v_add(v_add(cam.eye, v_scale(cam.fwd, HARDLIGHT_AHEAD)), v_scale(cam.up, -HARDLIGHT_DOWN)), cam.fwd),
                };
                push(&mut w, "world:h4_hardlight", scaled(k * grow), at, dir, None, no_inputs);
                static LOGGED: AtomicBool = AtomicBool::new(false);
                if !LOGGED.swap(true, Ordering::Relaxed) {
                    let (lo, hi) = static_bounds(pack, vi);
                    log(&format!(
                        "VIEWMODEL: Hardlight Shield {:.2} x {:.2} x {:.2} m, {HARDLIGHT_AHEAD} m ahead",
                        (hi[0] - lo[0]) * METRES_PER_WU * k,
                        (hi[1] - lo[1]) * METRES_PER_WU * k,
                        (hi[2] - lo[2]) * METRES_PER_WU * k
                    ));
                }
            }
        }
    }

    // Halo 4's Cortana terminals at the graces (terminal.rs), at Chief's size: the Domain Terminal at
    // a boss's grace, the Forerunner plinth (a little bigger, so the chip reaches its top) elsewhere.
    let terms = crate::terminal::draws();
    if pack.find("world:h4_terminal").is_some() {
        let s = crate::movement::size_factor().clamp(0.5, 1.2);
        let local: M4 = [[s, 0.0, 0.0, 0.0], [0.0, s, 0.0, 0.0], [0.0, 0.0, s, 0.0], [0.0, 0.0, 0.0, 1.0]];
        let p = s * crate::terminal::PLINTH_SCALE;
        let plinth: M4 = [[p, 0.0, 0.0, 0.0], [0.0, p, 0.0, 0.0], [0.0, 0.0, p, 0.0], [0.0, 0.0, 0.0, 1.0]];
        let has_plinth = pack.find("world:h4_plinth").is_some();
        for t in &terms {
            if t.boss || !has_plinth {
                push(&mut w, "world:h4_terminal", local, t.pos, t.dir, None, no_inputs);
            } else {
                // Its interface (m_control) is on its -X face: that side towards Chief.
                push(&mut w, "world:h4_plinth", plinth, t.pos, [-t.dir[0], -t.dir[1], -t.dir[2]], None, no_inputs);
            }
        }
    }
    // Halo 4 buttons in place of Elden Ring's levers (lever.rs), at Chief's size: the UNSC keypad on a
    // wall, else Cryptum's free-standing button. Turned a quarter about up so the keypad's front (model
    // -Y) goes where `dir` points (the frame's forward); the Forerunner button's front (its green light)
    // is its +Y, so it is turned the other way (user, 2026-11-22: "chief is pressing the back of the
    // button instead of the front").
    {
        let s = crate::movement::size_factor().clamp(0.5, 1.2);
        let quarter: M4 = [[0.0, s, 0.0, 0.0], [-s, 0.0, 0.0, 0.0], [0.0, 0.0, s, 0.0], [0.0, 0.0, 0.0, 1.0]];
        for b in crate::lever::draws() {
            if b.keypad {
                push(&mut w, "world:h4_button", quarter, b.pos, b.dir, None, no_inputs);
            } else {
                push(&mut w, "world:h4_fore_button", quarter, b.pos, [-b.dir[0], -b.dir[1], -b.dir[2]], None, no_inputs);
            }
        }
    }
    // Cortana's hologram over the terminal she's uploaded to (terminal.rs / restmenu.rs).
    let holo = crate::restmenu::hologram().map(|h| cortana_draw(pack, cam.eye, hand, &h)).unwrap_or_default();

    // Projectiles with models fly nose first.
    let bolts = std::mem::take(&mut w.bolts);
    for b in &bolts {
        if b.blast > 0.0 {
            continue;
        }
        if let Some(key) = projectile_model(b.look) {
            push(&mut w, key, vmdata::IDENTITY, b.pos, b.dir, None, no_inputs);
        }
    }
    w.bolts = bolts;
    out.extend(holo.into_iter().map(|d| (0.0, d)));

    // Chief's legs under the camera; carrying a Halo 3 turret, all of him in third person.
    if VISIBLE.load(Ordering::Relaxed) {
        if let Some(w) = crate::thirdperson::weapon().filter(|_| crate::thirdperson::active()) {
            // The gun's own game's body, else Halo 3 Chief's (Reach's own animates its hands by IK,
            // not converted yet).
            let own = format!("body:{}_tp", w.game);
            let body = if pack.find(&own).is_some() { own } else { "body:h3_tp".to_string() };
            let carry = Carry {
                body: &body,
                class: &w.class,
                typ: if w.anim_type.is_empty() { "any" } else { &w.anim_type },
                weapon: &w.key,
                speed: 1.0 - w.move_penalty.0,
            };
            for d in body_draw(pack, &cam, hand, Some(&carry)).unwrap_or_default() {
                out.push((0.0, d));
            }
        } else if let Some(d) = legs_draw(pack, &cam, hand) {
            out.push((0.0, d));
        }
    }

    // The Warthog where Torrent is, with Chief at the wheel.
    if let Some(s) = crate::warthog::snapshot() {
        for d in hog_draws(pack, cam.eye, hand, &s) {
            out.push((0.0, d));
        }
    }
    // The co-op partners' vehicles (net.rs).
    for s in crate::net::remote_vehicles() {
        for d in hog_draws(pack, cam.eye, hand, &s) {
            out.push((0.0, d));
        }
    }

    // Dead: Chief's whole body where he fell (death.rs).
    if let Some(d) = crate::death::view() {
        if let Some(dr) = death_draw(pack, cam.eye, hand, &d) {
            out.push((0.0, dr));
        }
    }

    // Assassinating: Noble Six with his knife (sync.rs).
    if let Some(s) = crate::sync::view() {
        for d in sync_draw(pack, cam.eye, hand, &s) {
            out.push((0.0, d));
        }
    }
    // Armor abilities seen from behind (Armor Lock, Drop Shield, Regeneration Field, Thruster Pack):
    // Noble Six / Halo 4 Chief playing Halo's own animation (abilities.rs).
    if let Some(s) = crate::abilities::view3p() {
        let shell = crate::abilities::shell_glow(&s);
        for mut d in sync_draw(pack, cam.eye, hand, &s) {
            d.glow = shell.or(d.glow);
            out.push((0.0, d));
        }
    }

    // Armor ability Hologram: a copy of Chief running off (abilities.rs).
    if let Some(a) = crate::abilities::hologram_view() {
        for d in actor_draw(pack, cam.eye, hand, &a) {
            out.push((0.0, d));
        }
    }

    // Invaders and the Mimic Tear as Spartans (invaders.rs).
    for a in crate::invaders::views() {
        // A partner driving is drawn at the wheel of their vehicle instead.
        if a.kind.is_player() && crate::invaders::ally_steam_id(a.handle).is_some_and(crate::net::driving) {
            continue;
        }
        for d in actor_draw(pack, cam.eye, hand, &a) {
            out.push((0.0, d));
        }
    }

    // Uploading Cortana at a grace's terminal (terminal.rs): Chief and the chip, from his eyes.
    if let Some(t) = crate::terminal::frame_view() {
        for d in terminal_draw(pack, cam.eye, hand, &t, true) {
            out.push((0.0, d));
        }
    }

    if out.is_empty() {
        return None;
    }
    // Nearest first, so the closest objects keep their constant-buffer slots.
    if !xray.is_empty() {
        static LOGGED: AtomicBool = AtomicBool::new(false);
        if !LOGGED.swap(true, Ordering::Relaxed) {
            log(&format!("VIEWMODEL: Promethean Vision draws {} enemy pillar(s) through walls", xray.len()));
        }
    }
    out.extend(xray);
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.truncate(MAX_WORLD_DRAWS);
    Some((out.into_iter().map(|(_, d)| d).collect(), world_view_projection(&cam, width, height)))
}

/// Metres per Halo world unit for the Warthog and its driver (Chief at Elden Ring's size, as his legs).
const HOG_SCALE: f32 = 2.6;
/// The Warthog's suspension at rest (frame 0 dropped, 1 compressed), and its tire radius (wu).
const HOG_SUSPENSION_REST: f32 = 0.64;
const HOG_TIRE_RADIUS: f32 = 0.19;

/// What Torrent is drawn as (the vehicle menu, warthog.rs): the vehicle, its driver and his
/// animations, and the vehicle's own animations.
struct VehicleLook {
    model: &'static str,
    driver: &'static str,
    /// The driver's seat marker on the vehicle.
    seat: &'static str,
    enter: &'static str,
    idle: &'static str,
    grip: &'static str,
    /// A gun on the vehicle's "turret" marker.
    turret: Option<&'static str>,
    /// The steering overlay (its middle frame straight ahead).
    steering: &'static str,
    /// Suspension overlays, held at `suspension_rest` of their travel.
    suspension: &'static [&'static str],
    suspension_rest: f32,
    /// Wheel spin overlays (one turn over their frames), and the tire radius (wu; None: measured from
    /// the model, its front left tire marker above the lowest point).
    spin: &'static [&'static str],
    tire_radius: Option<f32>,
    /// A looping base animation of the vehicle itself (the Banshee's hover).
    idle_base: Option<&'static str>,
    /// How far above the ground it floats (m; the hovering ones).
    hover: f32,
}

/// Halo 2's Warthog with Halo 2 Chief at the wheel.
const WARTHOG_LOOK: VehicleLook = VehicleLook {
    model: "vehicle:warthog",
    driver: "body:masterchief_driver",
    seat: "driver",
    enter: "warthog_d:enter",
    idle: "warthog_d:unarmed:idle",
    grip: "warthog_d:grip",
    turret: Some("world:warthog_chaingun"),
    steering: "vehicle:steering",
    suspension: &["suspension:left:front", "suspension:right:front", "suspension:left:back", "suspension:right:back"],
    suspension_rest: HOG_SUSPENSION_REST,
    spin: &["vehicle:ground_speed", "vehicle:ground_speed_rear"],
    tire_radius: Some(HOG_TIRE_RADIUS),
    idle_base: None,
    hover: 0.0,
};

/// Halo 3's Mongoose with Halo 3 Chief on it.
const MONGOOSE_LOOK: VehicleLook = VehicleLook {
    model: "vehicle:mongoose",
    driver: "body:h3_driver",
    seat: "driver",
    enter: "mongoose_d:enter",
    idle: "mongoose_d:any:idle",
    grip: "mongoose_d:any:grip",
    turret: None,
    steering: "vehicle:steering",
    suspension: &["suspension:left:front", "suspension:right:front", "suspension:left:back", "suspension:right:back"],
    suspension_rest: 0.5,
    spin: &["vehicle:ground_speed"],
    tire_radius: None,
    idle_base: None,
    hover: 0.0,
};

/// Halo CE's Ghost (its flaps steer), Halo 3 Chief at its controls.
const GHOST_LOOK: VehicleLook = VehicleLook {
    model: "vehicle:ghost",
    driver: "body:h3_driver",
    seat: "driver",
    enter: "ghost_d:enter",
    idle: "ghost_d:any:idle",
    grip: "ghost_d:grip",
    turret: None,
    steering: "vehicle steering",
    suspension: &["suspension"],
    suspension_rest: 0.5,
    spin: &[],
    tire_radius: Some(0.1),
    idle_base: None,
    hover: 0.35,
};

/// Reach's Banshee (it flies: warthog.rs), Halo 3 Chief in its cockpit. No steering overlay: its middle
/// frame isn't straight (the left fins splayed out, user 2026-11-14: "its a bit off"); it banks into
/// turns instead. Its tricks play its own roll animations (Snap::trick).
const BANSHEE_LOOK: VehicleLook = VehicleLook {
    model: "vehicle:banshee",
    driver: "body:h3_driver",
    seat: "banshee_d",
    enter: "banshee_d:enter",
    idle: "banshee_d:any:idle",
    grip: "",
    turret: None,
    steering: "",
    suspension: &[],
    suspension_rest: 0.0,
    spin: &[],
    tire_radius: Some(0.1),
    idle_base: None,
    hover: 0.9,
};

/// The vehicle Torrent is (warthog.rs), its own animations posed from the ride: steering from the
/// turn rate, wheels by the distance driven, suspension at rest; its gun on the turret marker and
/// Chief on its seat: getting in, then his driving idle with his hands on the controls. `eye` is the
/// camera; the draws are in camera-relative world space.
fn hog_draws(pack: &Pack, eye: [f32; 3], hand: f32, s: &crate::warthog::Snap) -> Vec<HandDraw> {
    use crate::warthog::Kind;
    let mut out = Vec::new();
    // The chosen vehicle when its game was set up, else the Warthog.
    let wanted = match s.kind {
        Kind::Ghost => &GHOST_LOOK,
        Kind::Warthog => &WARTHOG_LOOK,
        Kind::Mongoose => &MONGOOSE_LOOK,
        Kind::Banshee => &BANSHEE_LOOK,
    };
    let look = if pack.find(wanted.model).is_some() { wanted } else { &WARTHOG_LOOK };
    let Some(vi) = pack.find(look.model) else { return out };
    let v = &pack.vms[vi];
    let Some((fwd0, left0, _)) = frame_for(s.fwd, hand) else { return out };
    // Lean with the ground: nose up by the pitch, the warthog.rs "side" (world up x heading) up by the roll.
    let side = v_norm(v_cross([0.0, 1.0, 0.0], s.fwd)).unwrap_or(left0);
    let side_is_left = v_dot(side, left0) > 0.0;
    let (sp, cp) = s.pitch.sin_cos();
    let fwd = v_norm(v_add(v_scale(fwd0, cp), v_scale([0.0, 1.0, 0.0], sp))).unwrap_or(fwd0);
    let mut up = v_norm(v_cross(fwd, left0)).unwrap_or([0.0, 1.0, 0.0]);
    if up[1] < 0.0 {
        up = v_scale(up, -1.0);
    }
    let roll = if side_is_left { s.roll } else { -s.roll };
    let (sr, cr) = roll.sin_cos();
    let left = v_add(v_scale(left0, cr), v_scale(up, sr));
    let up = v_add(v_scale(up, cr), v_scale(left0, -sr));

    let turn_left = if side_is_left { s.turn } else { -s.turn };
    let steer = (turn_left / 1.1).clamp(-1.0, 1.0);
    let mut pose = v.default_pose();
    let anim = |name: &str| v.anims.iter().find(|a| a.name == name);
    let test_noidle = cfg!(test) && std::env::var("VMTEST_HOG_NOIDLE").is_ok();
    if let Some(a) = look.idle_base.filter(|_| !test_noidle).and_then(anim) {
        a.apply_base(a.frame_at(s.since_mount, true), &mut pose);
    }
    // A trick (the Banshee's rolls and flip), over the whole vehicle.
    if let Some((name, t)) = s.trick {
        if let Some(a) = anim(name) {
            a.apply_base(a.frame_at(t, false), &mut pose);
        }
    }
    // Offline: VMTEST_HOG_ANIMS=name@frame,... poses the vehicle with its own animations.
    if cfg!(test) {
        for spec in std::env::var("VMTEST_HOG_ANIMS").unwrap_or_default().split(',').filter(|x| !x.is_empty()) {
            let (name, frame) = spec.rsplit_once('@').unwrap_or((spec, "0"));
            if let (Some(a), Ok(f)) = (anim(name), frame.parse::<f32>()) {
                if a.kind == 0 { a.apply_base(f, &mut pose) } else { a.apply_overlay(f, 1.0, &mut pose) }
            }
        }
    }
    let ground = static_bounds(pack, vi).0[2];
    let tire_radius = look.tire_radius.unwrap_or_else(|| {
        let rest = vmdata::world_matrices(v, &v.default_pose(), &vmdata::IDENTITY);
        v.markers
            .iter()
            .find(|m| m.name == "lf_tire")
            .and_then(|m| rest.get(m.node))
            .map_or(0.1, |n| (n[3][2] - ground).clamp(0.03, 0.5))
    });
    let revolutions = s.distance / (std::f32::consts::TAU * tire_radius * HOG_SCALE) * WHEEL_SPIN_TRIM;
    let spin_frame = revolutions.rem_euclid(1.0);
    for name in look.suspension {
        if let Some(a) = anim(name) {
            a.apply_overlay(look.suspension_rest * (a.frames as f32 - 1.0), 1.0, &mut pose);
        }
    }
    for name in look.spin {
        if let Some(a) = anim(name) {
            a.apply_overlay(spin_frame * (a.frames as f32 - 1.0), 1.0, &mut pose);
        }
    }
    if let Some(a) = anim(look.steering).filter(|_| !(cfg!(test) && std::env::var("VMTEST_HOG_NOSTEER").is_ok())) {
        let mid = (a.frames as f32 - 1.0) * 0.5;
        a.apply_overlay(mid + steer * mid, 1.0, &mut pose);
    }
    let k = HOG_SCALE;
    let base = v_add(v_sub(s.pos, eye), [0.0, look.hover, 0.0]);
    let lift = -ground * k;
    let place: M4 = [
        [fwd[0] * k, fwd[1] * k, fwd[2] * k, 0.0],
        [left[0] * k, left[1] * k, left[2] * k, 0.0],
        [up[0] * k, up[1] * k, up[2] * k, 0.0],
        [base[0] + up[0] * lift, base[1] + up[1] * lift, base[2] + up[2] * lift, 1.0],
    ];
    let world = vmdata::world_matrices(v, &pose, &vmdata::IDENTITY);
    let palette: Vec<M4> = vmdata::skin_palette(v, &world).iter().map(|m| vmdata::mul(m, &place)).collect();
    out.push(HandDraw { vm: vi, palette, right_arm_only: false, inputs: [0.0; vmdata::INPUT_COUNT], depth: 1, team: None, glow: None, near_cut: 0.0, camo: false });

    let marker = |name: &str| -> Option<M4> {
        let m = v.markers.iter().find(|m| m.name == name)?;
        let node = world.get(m.node)?;
        Some(vmdata::mul(&vmdata::mul(&vmdata::trs_matrix(&Trs { r: m.r, t: m.t, s: 1.0 }), node), &place))
    };
    // The chaingun, as it sits unmanned.
    if let (Some(ti), Some(at)) = (look.turret.and_then(|t| pack.find(t)), marker("turret")) {
        let n = pack.vms[ti].nodes.len().max(1);
        out.push(HandDraw { vm: ti, palette: vec![at; n], right_arm_only: false, inputs: [0.0; vmdata::INPUT_COUNT], depth: 1, team: None, glow: None, near_cut: 0.0, camo: false });
    }
    // Chief: the enter animation, then his driving idle; hands on the controls (grip).
    if let (Some(ci), Some(at)) = (pack.find(look.driver), marker(look.seat)) {
        let c = &pack.vms[ci];
        let canim = |name: &str| c.anims.iter().find(|a| a.name == name);
        let mut cp = c.default_pose();
        let enter = canim(look.enter);
        let entering = enter.is_some_and(|a| s.since_mount < a.duration());
        if let (true, Some(a)) = (entering, enter) {
            a.apply_base(a.frame_at(s.since_mount, false), &mut cp);
        } else if let Some(a) = canim(look.idle) {
            a.apply_base(a.frame_at(s.since_mount, true), &mut cp);
            if let Some(g) = canim(look.grip) {
                g.apply_base(0.0, &mut cp);
            }
        }
        let cw = vmdata::world_matrices(c, &cp, &vmdata::IDENTITY);
        let palette: Vec<M4> = vmdata::skin_palette(c, &cw).iter().map(|m| vmdata::mul(m, &at)).collect();
        out.push(HandDraw { vm: ci, palette, right_arm_only: false, inputs: [0.0; vmdata::INPUT_COUNT], depth: 1, team: None, glow: None, near_cut: 0.0, camo: false });
    }
    out
}

/// Chief's body after death: Halo 2's airborne_dead while it falls, then landing_dead, held on its
/// last frame (lying on the ground). Same size as his first-person legs; `eye` is the camera.

/// An invader or the Mimic Tear as a Spartan (invaders.rs): Halo 3 Chief's third-person body at the
/// character's feet and facing, idling, or running at its speed; Chief's size.
/// The Spartans an invader can be (user, 2026-11-20: "halo ce, 2, 3, or reach spartans. randomize
/// it", "maybe even a rookie odst"), and the Elites (one in ELITE_ONE_IN: "a random elite here and
/// there"); those whose game is set up. Converter ViewmodelH3: body:<game>_actor / _elite.
const ACTOR_SPARTANS: [&str; 5] = ["body:h3_actor", "body:reach_actor", "body:odst_actor", "body:h2_actor", "body:ce_actor"];
const ACTOR_ELITES: [&str; 3] = ["body:reach_elite", "body:odst_elite", "body:h2_elite"];
const ELITE_ONE_IN: u32 = 5;

fn actor_body(pack: &Pack, a: &crate::invaders::ActorView) -> Option<usize> {
    let have = |keys: &[&str]| keys.iter().filter_map(|k| pack.find(k)).filter(|&i| !pack.vms[i].meshes.is_empty()).collect::<Vec<_>>();
    // A co-op partner is the Spartan of the game their gun comes from, as Chief's own arms change
    // with each gun (user, 2026-11-21: "make the spartan model change with each gun pickup too");
    // Halo 4's guns: Halo 3's Spartan.
    if a.kind.is_player() {
        if let Some(w) = a.held {
            let key = match crate::weapons::def(w).game.as_str() {
                "ce" => "body:ce_actor",
                "h2" | "" => "body:h2_actor",
                "odst" => "body:odst_actor",
                "reach" => "body:reach_actor",
                _ => "body:h3_actor",
            };
            if let Some(i) = have(&[key]).first().copied().or_else(|| have(&["body:h3_actor"]).first().copied()) {
                return Some(i);
            }
        }
    }
    // The Mimic Tear copies the player: Master Chief.
    if a.kind == crate::invaders::Kind::Mimic {
        return pack.find("body:h3_actor").or_else(|| have(&ACTOR_SPARTANS).first().copied());
    }
    let spartans = have(&ACTOR_SPARTANS);
    let elites = have(&ACTOR_ELITES);
    let elite = !elites.is_empty() && (a.pick % ELITE_ONE_IN == 0 || spartans.is_empty());
    let set = if elite { elites } else { spartans };
    set.get((a.pick / ELITE_ONE_IN) as usize % set.len().max(1)).copied().or_else(|| pack.find("body:h3_tp"))
}

/// The guns each body carries (weapons_<game>.txt keys; those with a third-person model are used):
/// a Spartan its own game's rifles and pistols, an Elite Covenant ones (user, 2026-11-20: "invaders
/// ... other spartans that can also shoot at you"). No shotguns or power weapons: they'd kill Chief
/// from one burst.
const ACTOR_GUNS: [(&str, &[&str]); 8] = [
    ("body:ce_actor", &["ce_assault_rifle", "ce_pistol"]),
    ("body:h3_actor", &["h3_assault_rifle", "h3_battle_rifle", "h3_smg", "h3_magnum"]),
    ("body:reach_actor", &["reach_assault_rifle", "reach_dmr", "reach_magnum"]),
    ("body:odst_actor", &["odst_smg", "odst_magnum"]),
    ("body:h2_actor", &["battle_rifle", "smg", "magnum"]),
    // Reach's one-handed Plasma Rifle and Needler hung pointing at the ground in its Elite's hand.
    ("body:reach_elite", &["reach_plasma_repeater", "reach_needle_rifle"]),
    ("body:odst_elite", &["h3_plasma_rifle", "h3_carbine", "h3_needler"]),
    ("body:h2_elite", &["plasma_rifle", "carbine", "needler"]),
];
/// Halo multiplayer's red team: an invader's armour (primary, secondary).
const RED_TEAM: ([f32; 3], [f32; 3]) = ([0.62, 0.09, 0.08], [0.36, 0.05, 0.05]);

fn weapon_index(key: &str) -> Option<usize> {
    crate::weapons::defs().iter().position(|w| w.key == key)
}

/// The gun an actor holds (weapon index): one of its body's guns by its pick; the Mimic Tear copies
/// Chief's own gun when it has a third-person model.
fn actor_gun(pack: &Pack, a: &crate::invaders::ActorView, vi: usize) -> Option<usize> {
    let has_model = |wi: &usize| pack.find(&format!("world:{}", crate::weapons::def(*wi).key)).is_some();
    if a.kind == crate::invaders::Kind::Mimic {
        if let Some(wi) = crate::weapons::held().filter(has_model) {
            return Some(wi);
        }
    }
    let key = pack.vms[vi].key.split('#').next().unwrap_or("");
    let list = ACTOR_GUNS.iter().find(|(b, _)| *b == key).map_or(ACTOR_GUNS[0].1, |(_, g)| *g);
    let guns: Vec<usize> = list.iter().filter_map(|k| weapon_index(k)).filter(has_model).collect();
    guns.get((a.pick / 35) as usize % guns.len().max(1)).copied()
}

/// An actor's body (its model key) and gun, for the game thread (invaders.rs fires that gun):
/// the same choice the drawing makes.
pub fn actor_loadout(a: &crate::invaders::ActorView) -> Option<(String, Option<usize>)> {
    let Some(Some(pack)) = PACK.get() else { return None };
    let vi = actor_body(pack, a)?;
    Some((pack.vms[vi].key.clone(), actor_gun(pack, a, vi)))
}

/// Where each actor's gun muzzle was last drawn (world position) and when.
static ACTOR_MUZZLES: Mutex<Vec<(eldenring::cs::FieldInsHandle, [f32; 3], Instant)>> = Mutex::new(Vec::new());

/// Where an actor's gun muzzle is (world position), while it is being drawn.
pub fn actor_muzzle(h: eldenring::cs::FieldInsHandle) -> Option<[f32; 3]> {
    let m = ACTOR_MUZZLES.try_lock().ok()?;
    m.iter().find(|e| e.0 == h && e.2.elapsed().as_secs_f32() < 0.3).map(|e| e.1)
}

fn actor_draw(pack: &Pack, eye: [f32; 3], hand: f32, a: &crate::invaders::ActorView) -> Vec<HandDraw> {
    let Some(vi) = actor_body(pack, a) else { return Vec::new() };
    // The dead dropped their gun (pickups.rs); a co-op partner holds their own (net.rs).
    let own = a.held.filter(|w| pack.find(&format!("world:{}", crate::weapons::def(*w).key)).is_some());
    let gun = if a.dead.is_some() { None } else { own.or_else(|| actor_gun(pack, a, vi)) };
    actor_draw_body(pack, eye, hand, a, vi, gun)
}

/// Halo's shield colours: a Spartan's gold, an Elite's blue.
const SPARTAN_SHIELD: [f32; 3] = [1.0, 0.78, 0.3];
const ELITE_SHIELD: [f32; 3] = [0.35, 0.6, 1.0];
/// A dead actor without a death animation (older data) falls backward this far (radians) over this
/// long (s), stiff.
const FALL_ANGLE: f32 = 1.52;
const FALL_SECS: f32 = 0.55;

/// A dead actor, `s` seconds after it died: its game's landing_dead (the animation, the time into
/// it, and how far the body has gone from its standing pose into it, 0..1). Halo's dead ragdoll; a
/// corpse here crumples instead: over CRUMPLE_SECS it falls (gravity's ease-in) into landing_dead
/// at SETTLE_FROM of its length, where the body already lies, and the rest of it (the settle) plays
/// and holds. (User, 2026-11-21: "death animation is wrong": it had tipped over stiff as a board.
/// landing_dead from its start is a corpse landing from a fall, legs up then a bounce; airborne_dead
/// is a mid-air tumble.) None without one in the data.
fn actor_death_anim(v: &vmdata::Viewmodel, s: f32) -> Option<(usize, f32, f32)> {
    // Offline: VMTEST_DEATH_ANIM=<label> shows that animation alone.
    if cfg!(test) {
        if let Ok(label) = std::env::var("VMTEST_DEATH_ANIM") {
            return v.actions.get(&format!("combat/any/any/actions:{label}")).map(|&i| (i, s, 1.0));
        }
    }
    let i = ACTOR_DEATHS.iter().find_map(|label| v.actions.get(&format!("combat/any/any/actions:{label}")).copied())?;
    let from = v.anims[i].duration() * SETTLE_FROM;
    let f = (s / CRUMPLE_SECS).clamp(0.0, 1.0);
    Some((i, from + (s - CRUMPLE_SECS).max(0.0), f * f))
}
const ACTOR_DEATHS: [&str; 3] = ["landing_dead", "landing_dead:var1", "landing_dead_back"];
const CRUMPLE_SECS: f32 = 0.6;
const SETTLE_FROM: f32 = 0.5;

fn actor_draw_body(pack: &Pack, eye: [f32; 3], hand: f32, a: &crate::invaders::ActorView, vi: usize, gun: Option<usize>) -> Vec<HandDraw> {
    let mut out = Vec::new();
    let v = &pack.vms[vi];
    let Some((fwd, left, up)) = frame_for([a.yaw.cos(), 0.0, a.yaw.sin()], hand) else { return out };
    let mut pose = v.default_pose();
    // Running the way it moves: forward, back, or strafing, by its velocity against its facing; in
    // the air while it rises or falls fast (a jump, a drop).
    // invaders.rs settles the gait; sideways is along cross(up, facing), which is the model's right
    // when `hand` is positive (frame_for).
    use crate::invaders::{GAIT_AIR, GAIT_BACK, GAIT_FRONT, GAIT_SIDE_NEG, GAIT_SIDE_POS};
    let label = match if a.dead.is_some() { 0 } else { a.gait } {
        GAIT_AIR => "airborne",
        GAIT_FRONT => "move_front",
        GAIT_BACK => "move_back",
        GAIT_SIDE_POS => if hand > 0.0 { "move_right" } else { "move_left" },
        GAIT_SIDE_NEG => if hand > 0.0 { "move_left" } else { "move_right" },
        _ => "idle",
    };
    // The dead lie with their arms loose (their gun dropped).
    let (class, typ) = if a.dead.is_some() { ("unarmed", "any") } else { gun.map_or(("rifle", "any"), |wi| {
        let w = crate::weapons::def(wi);
        (w.class.as_str(), if w.anim_type.is_empty() { "any" } else { w.anim_type.as_str() })
    }) };
    let crouch = a.crouch && a.dead.is_none();
    if let Some(i) = body_anim(v, class, typ, crouch, label).or_else(|| body_anim(v, class, typ, crouch, "idle")) {
        let an = &v.anims[i];
        an.apply_base(an.frame_at(a.t, true), &mut pose);
    }
    // Dead: it crumples from where it stood into the lying pose of its game's landing_dead, then
    // that animation's settle plays out and holds (converter ActorDeathWanted).
    let death = a.dead.and_then(|s| actor_death_anim(v, s));
    if let Some((i, t, k)) = death {
        let an = &v.anims[i];
        let mut lying = v.default_pose();
        an.apply_base(an.frame_at(t, false), &mut lying);
        for (p, l) in pose.iter_mut().zip(lying.iter()) {
            *p = vmdata::blend(p, l, k);
        }
    }
    let eye_height = LEGS.try_lock().ok().and_then(|g| g.as_ref().map(|l| l.eye_height)).unwrap_or(1.55);
    let k = eye_height / chief_camera_wu();
    let base = v_sub(a.feet, eye);
    let place: M4 = [
        [fwd[0] * k, fwd[1] * k, fwd[2] * k, 0.0],
        [left[0] * k, left[1] * k, left[2] * k, 0.0],
        [up[0] * k, up[1] * k, up[2] * k, 0.0],
        [base[0], base[1], base[2], 1.0],
    ];
    // Dead: the body tips over backward about its feet (gravity's ease-in) and lies there; lifted
    // by its back's thickness so it lies on the ground, not in it.
    let mut place = place;
    if let Some(s) = a.dead.filter(|_| death.is_none()) {
        let f = (s / FALL_SECS).clamp(0.0, 1.0);
        let ang = FALL_ANGLE * f * f;
        let tip = axis_rotation([0.0, 1.0, 0.0], -ang);
        place = vmdata::mul(&tip, &place);
        place[3][1] += 0.14 * ang.sin();
    }
    let world = vmdata::world_matrices(v, &pose, &vmdata::IDENTITY);
    let palette: Vec<M4> = vmdata::skin_palette(v, &world).iter().map(|m| vmdata::mul(m, &place)).collect();
    let team = match a.kind {
        crate::invaders::Kind::Invader | crate::invaders::Kind::Rival => Some(RED_TEAM),
        // Co-op partners in their models' own colours (user, 2026-11-21: "can we make the models
        // their original colors rather than blue").
        crate::invaders::Kind::Ally => None,
        crate::invaders::Kind::Mimic => None,
    };
    let glow = (a.flare > 0.01 && a.dead.is_none()).then(|| {
        let c = if v.key.contains("elite") { ELITE_SHIELD } else { SPARTAN_SHIELD };
        [c[0], c[1], c[2], a.flare.min(2.0)]
    });
    out.push(HandDraw { vm: vi, palette, right_arm_only: false, inputs: [0.0; vmdata::INPUT_COUNT], depth: 1, team, glow, near_cut: 0.0, camo: false });
    // The gun: its origin on the body's right_hand marker, as Halo holds weapons (carry_draws).
    let marker_at = |vm: &vmdata::Viewmodel, nodes: &[M4], name: &str| -> Option<M4> {
        let m = vm.markers.iter().find(|m| m.name == name)?;
        Some(vmdata::mul(&vmdata::trs_matrix(&Trs { r: m.r, t: m.t, s: 1.0 }), nodes.get(m.node)?))
    };
    let held = gun.and_then(|wi| pack.find(&format!("world:{}", crate::weapons::def(wi).key)));
    // Elites hold theirs on right_hand_elite, Halo CE's cyborg on "right hand".
    let hand_marker = ["right_hand_elite", "right_hand", "right hand"].iter().find_map(|n| marker_at(v, &world, n));
    if let (Some(gi), Some(hand_at)) = (held, hand_marker) {
        let w = &pack.vms[gi];
        let wworld = vmdata::world_matrices(w, &w.default_pose(), &vmdata::IDENTITY);
        let attach = vmdata::mul(&hand_at, &place);
        if let Some(m) = ["primary_trigger", "primary trigger", "muzzle", "barrel"].iter().find_map(|n| marker_at(w, &wworld, n)) {
            let at = vmdata::mul(&m, &attach);
            let world_at = [eye[0] + at[3][0], eye[1] + at[3][1], eye[2] + at[3][2]];
            if let Ok(mut ms) = ACTOR_MUZZLES.try_lock() {
                ms.retain(|e| e.0 != a.handle && e.2.elapsed().as_secs_f32() < 2.0);
                ms.push((a.handle, world_at, Instant::now()));
            }
        }
        let palette: Vec<M4> = vmdata::skin_palette(w, &wworld).iter().map(|m| vmdata::mul(m, &attach)).collect();
        out.push(HandDraw { vm: gi, palette, right_arm_only: false, inputs: [0.0; vmdata::INPUT_COUNT], depth: 1, team: None, glow: None, near_cut: 0.0, camo: false });
    }
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        log(&format!(
            "VIEWMODEL: a {:?} drawn as {} carrying {} (scale {k:.2})",
            a.kind,
            v.key,
            held.map_or("nothing".to_string(), |gi| pack.vms[gi].key.clone())
        ));
    }
    out
}

fn death_draw(pack: &Pack, eye: [f32; 3], hand: f32, d: &crate::death::View) -> Option<HandDraw> {
    let vi = pack.find("body:masterchief_death")?;
    let v = &pack.vms[vi];
    let (fwd, left, up) = frame_for([d.yaw.cos(), 0.0, d.yaw.sin()], hand)?;
    let anim = |name: &str| v.anims.iter().find(|a| a.name == name);
    let mut pose = v.default_pose();
    let air = anim("combat:airborne_dead");
    let land = anim("combat:landing_dead");
    match (d.landed, land, air) {
        (Some(t), Some(a), _) => a.apply_base(a.frame_at(t, false), &mut pose),
        (_, _, Some(a)) => a.apply_base(a.frame_at(d.t, true), &mut pose),
        (_, Some(a), None) => a.apply_base(a.frame_at(d.t, false), &mut pose),
        _ => {}
    }
    let eye_height = LEGS.try_lock().ok().and_then(|g| g.as_ref().map(|l| l.eye_height)).unwrap_or(1.55);
    let k = eye_height / chief_camera_wu();
    let base = v_sub(d.pos, eye);
    let place: M4 = [
        [fwd[0] * k, fwd[1] * k, fwd[2] * k, 0.0],
        [left[0] * k, left[1] * k, left[2] * k, 0.0],
        [up[0] * k, up[1] * k, up[2] * k, 0.0],
        [base[0], base[1], base[2], 1.0],
    ];
    let world = vmdata::world_matrices(v, &pose, &vmdata::IDENTITY);
    let palette: Vec<M4> = vmdata::skin_palette(v, &world).iter().map(|m| vmdata::mul(m, &place)).collect();
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        log(&format!(
            "VIEWMODEL: Chief's body drawn for the death camera (airborne_dead {}, landing_dead {}, scale {k:.2})",
            air.is_some(),
            land.is_some()
        ));
    }
    Some(HandDraw { vm: vi, palette, right_arm_only: false, inputs: [0.0; vmdata::INPUT_COUNT], depth: 1, team: None, glow: None, near_cut: 0.0, camo: false })
}

/// Halo 4's Cortana terminal sequence (terminal.rs): Chief (terminal:chief, his helmet left off for the
/// view from his eyes) and the chip (terminal:chip) in Requiem's tower scene, the scene moved so his
/// first position is the sequence origin, sized like the assassinations. Reports his eyes (the
/// b_camera node, else the head marker) to the camera.
/// The Cortana models in the data ("cortana:<game>", converter BuildH4Terminal and the like).
pub fn cortana_keys() -> Vec<String> {
    let Some(Some(pack)) = PACK.get() else { return Vec::new() };
    pack.vms.iter().map(|v| v.key.clone()).filter(|k| k.starts_with("cortana:")).collect()
}

/// Cortana's hologram this tall (m), standing on the terminal's chip slot.
const HOLOGRAM_HEIGHT_M: f32 = 0.45;

/// Cortana's hologram (restmenu.rs): her model idling, HOLOGRAM_HEIGHT_M tall, on `h.base`, facing
/// `h.face` (Halo models face +X).
fn cortana_draw(pack: &Pack, eye: [f32; 3], hand: f32, h: &crate::restmenu::Holo) -> Vec<HandDraw> {
    let mut out = Vec::new();
    let Some(vi) = pack.find(&h.key) else { return out };
    let v = &pack.vms[vi];
    let mut pose = v.default_pose();
    if let Some(&ai) = v.actions.get("idle") {
        let a = &v.anims[ai];
        a.apply_base(a.frame_at(h.t, true), &mut pose);
    }
    let world = vmdata::world_matrices(v, &pose, &vmdata::IDENTITY);
    let (lo, hi) = model_bounds(v);
    let k = HOLOGRAM_HEIGHT_M / (hi[2] - lo[2]).max(0.05);
    let Some((fwd, left, up)) = frame_for(h.face, hand) else { return out };
    let base = v_sub(h.base, eye);
    let lift = -lo[2] * k;
    let place: M4 = [
        [fwd[0] * k, fwd[1] * k, fwd[2] * k, 0.0],
        [left[0] * k, left[1] * k, left[2] * k, 0.0],
        [up[0] * k, up[1] * k, up[2] * k, 0.0],
        [base[0], base[1] + lift, base[2], 1.0],
    ];
    let palette: Vec<M4> = vmdata::skin_palette(v, &world).iter().map(|m| vmdata::mul(m, &place)).collect();
    out.push(HandDraw { vm: vi, palette, right_arm_only: false, inputs: [0.0; vmdata::INPUT_COUNT], depth: 1, team: None, glow: None, near_cut: 0.0, camo: false });
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        log(&format!("VIEWMODEL: Cortana's hologram ({}) drawn, {:.2} m per wu", h.key, k));
    }
    out
}

/// Chief's body is cut this close to the camera in the terminal sequences (m): his left arm reaching
/// for the chip behind his helmet (0.3 m hid his hands near his face: they popped). His collar and
/// chest (user, 2026-11-24: "you can see inside chiefs body") are out of Halo 4's narrower view instead.
const TERMINAL_NEAR_CUT_M: f32 = 0.2;

/// The camera's measure of Chief's eyes for the sequence at `s`'s time (terminal.rs camera): his pose
/// alone, no drawing.
pub fn terminal_measure(s: &crate::terminal::View, hand: f32) {
    let Some(Some(pack)) = PACK.get() else { return };
    terminal_draw(pack, [0.0; 3], hand, s, false);
}

fn terminal_draw(pack: &Pack, eye: [f32; 3], hand: f32, s: &crate::terminal::View, skin: bool) -> Vec<HandDraw> {
    let mut out = Vec::new();
    let Some(ci) = pack.find("terminal:chief") else { return out };
    let chief = &pack.vms[ci];
    // Taking Cortana back plays the upload backwards: the chip out of the terminal's slot and back
    // into his helmet. (The scene's own shot 28 isn't seen from Chief's eyes: the camera ended up beside
    // his body; user, 2026-11-11: "the taking cortana animation plays but its bugged".)
    // A new grace: pressing the panel ("touch", then "touch_end" when the pack has it: the tower scene's
    // two shots, placed by the first one's start; Dawn's gameplay push is "touch" alone).
    // Offline (VMTEST_TERMINAL_ACTION=<action>): another press in the pack (research builds with
    // H4_PRESS_VARIANTS=1: press_var3 ...).
    let test_action: Option<String> = if cfg!(test) { std::env::var("VMTEST_TERMINAL_ACTION").ok() } else { None };
    let (base_action, action, t) = if let Some(ta) = test_action.as_deref().filter(|_| s.touch) {
        let d = chief.actions.get(ta).map_or(0.0, |&i| chief.anims[i].duration());
        (ta, ta, s.t.min(d))
    } else if s.button && chief.actions.contains_key("button") {
        let d = chief.actions.get("button").map_or(0.0, |&i| chief.anims[i].duration());
        ("button", "button", s.t.min(d))
    } else if s.touch {
        let d1 = chief.actions.get("touch").map_or(0.0, |&i| chief.anims[i].duration());
        if s.t < d1 || chief.actions.get("touch_end").is_none() { ("touch", "touch", s.t.min(d1)) } else { ("touch", "touch_end", s.t - d1) }
    } else {
        ("insert", "insert", if s.take { (s.secs - s.t).max(0.0) } else { s.t })
    };
    let (Some(&ai), Some(&bi)) = (chief.actions.get(action), chief.actions.get(base_action)) else { return out };
    let a = &chief.anims[ai];
    let frame = a.frame_at(t, false);
    // The scene's origin moved to Chief's pedestal at frame 0.
    let p0 = {
        let mut p = chief.default_pose();
        chief.anims[bi].apply_base(0.0, &mut p);
        p[0].t
    };
    let shift = vmdata::translation([-p0[0], -p0[1], -p0[2]]);
    // Pressing the panel, Chief faces TOUCH_YAW_DEG left of the chip shot's way in the scene: turned back.
    let shift = if s.touch {
        let (sn, c) = (-crate::terminal::TOUCH_YAW_DEG.to_radians()).sin_cos();
        let rot: M4 = [[c, sn, 0.0, 0.0], [-sn, c, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
        vmdata::mul(&shift, &rot)
    } else {
        shift
    };
    let Some((fwd, left, up)) = frame_for(s.fwd, hand) else { return out };
    let k = eye_height().unwrap_or(1.55) / crate::terminal::EYE_WU;
    let base = v_sub(s.origin, eye);
    let place: M4 = [
        [fwd[0] * k, fwd[1] * k, fwd[2] * k, 0.0],
        [left[0] * k, left[1] * k, left[2] * k, 0.0],
        [up[0] * k, up[1] * k, up[2] * k, 0.0],
        [base[0], base[1], base[2], 1.0],
    ];
    let dir_of = |m: &M4, row: usize| {
        let v = [m[row][0], m[row][1], m[row][2]];
        let w = [
            v[0] * place[0][0] + v[1] * place[1][0] + v[2] * place[2][0],
            v[0] * place[0][1] + v[1] * place[1][1] + v[2] * place[2][1],
            v[0] * place[0][2] + v[1] * place[1][2] + v[2] * place[2][2],
        ];
        let l = v_dot(w, w).sqrt().max(1e-6);
        [w[0] / l, w[1] / l, w[2] / l]
    };
    let mut parts = vec![(ci, ai)];
    if s.touch {
        // No chip: Cortana stays with Chief.
    } else if let Some(chip) = pack.find("terminal:chip") {
        if let Some(&i) = pack.vms[chip].actions.get(action) {
            parts.push((chip, i));
        }
    }
    for (vi, anim) in parts {
        if !skin && vi != ci {
            continue;
        }
        let v = &pack.vms[vi];
        let mut pose = v.default_pose();
        v.anims[anim].apply_base(frame.min(v.anims[anim].frames as f32 - 1.0), &mut pose);
        let world = vmdata::world_matrices(v, &pose, &shift);
        if cfg!(test) && vi != ci {
            println!("terminal: chip at {:.3?} wu from Chief's start (frame {frame:.1})", [world[0][3][0], world[0][3][1], world[0][3][2]]);
        }
        if vi == ci {
            // His eyes: the rig's camera bone, else the head marker.
            let cam = v.node("b_camera").map(|n| world[n]).or_else(|| {
                let mk = v.markers.iter().find(|m| m.name == "head")?;
                world.get(mk.node).map(|n| vmdata::mul(&vmdata::trs_matrix(&Trs { r: mk.r, t: mk.t, s: 1.0 }), n))
            });
            if let Some(m) = cam {
                let at = vmdata::transform_point([m[3][0], m[3][1], m[3][2]], &place);
                crate::terminal::set_head(s.id, [at[0] + eye[0], at[1] + eye[1], at[2] + eye[2]], dir_of(&m, 0), dir_of(&m, 2));
                if cfg!(test) && skin {
                    println!("terminal: eyes at {at:.2?} (camera-relative), forward {:.2?}, up {:.2?}", dir_of(&m, 0), dir_of(&m, 2));
                }
            }
        }
        if !skin {
            continue;
        }
        let palette: Vec<M4> = vmdata::skin_palette(v, &world).iter().map(|m| vmdata::mul(m, &place)).collect();
        // His own body isn't drawn right at his eyes: his left arm reaching for Cortana's chip behind his
        // helmet passes through the camera (it was seen from inside).
        let cut = if cfg!(test) { std::env::var("VMTEST_NEAR_CUT").ok().and_then(|c| c.parse().ok()).unwrap_or(TERMINAL_NEAR_CUT_M) } else { TERMINAL_NEAR_CUT_M };
        let near_cut = if vi == ci { cut } else { 0.0 };
        out.push(HandDraw { vm: vi, palette, right_arm_only: false, inputs: [0.0; vmdata::INPUT_COUNT], depth: 1, team: None, glow: None, near_cut, camo: false });
    }
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if skin && !LOGGED.swap(true, Ordering::Relaxed) {
        log(&format!("VIEWMODEL: Chief drawn uploading Cortana ({} draws, scale {k:.2} m per wu)", out.len()));
    }
    out
}

/// The terminal sequence's length (s): Chief's "insert" (uploading Cortana) or "take" (taking her back).
pub fn terminal_anim_secs(action: &str) -> Option<f32> {
    let pack = PACK.get()?.as_ref()?;
    let v = &pack.vms[pack.find("terminal:chief")?];
    Some(v.anims[*v.actions.get(action)?].duration())
}

/// One of the assassinations (sync.rs) on `body` (body:reach_sync, body:h4_sync), if the data has
/// it: its length (s) and, for Halo 4's, when its blow lands (its last sound event: the kill; Halo 4's
/// stabs come at 1.3-1.7 s, Reach's at 0.85 s).
pub fn sync_anim(body: &str, anim: &str) -> Option<(f32, Option<f32>)> {
    let pack = PACK.get()?.as_ref()?;
    let v = &pack.vms[pack.find(body)?];
    let a = &v.anims[*v.actions.get(anim)?];
    let strike = if body == crate::sync::H4.body {
        a.sounds.iter().filter(|(i, f)| *i >= 0 && *f >= 10).map(|&(_, f)| f as f32 / vmdata::FPS).reduce(f32::max)
    } else {
        None
    };
    Some((a.duration(), strike))
}

/// When the assassination knife is in hand (frames): Reach's Drop Weapon keyframes are frames 2 and
/// 69; Halo 4's actions mark their own (0 at the start, then the draw and the stow; none when the
/// action uses no knife: the neck break, the grappler).
fn knife_window(set: crate::sync::Set, a: &vmdata::Anim) -> Option<(f32, f32)> {
    if set != crate::sync::H4 {
        return Some((2.5, 69.0));
    }
    let mut f: Vec<u16> = a.events.iter().filter(|(t, f)| *t == 18 && *f > 0).map(|&(_, f)| f).collect();
    f.sort_unstable();
    (f.len() >= 2).then(|| (f[0] as f32 + 0.5, *f.last().unwrap() as f32))
}

/// Your eye height (m) as Chief's first-person body last measured it.
pub fn eye_height() -> Option<f32> {
    LEGS.try_lock().ok().and_then(|g| g.as_ref().map(|l| l.eye_height))
}

/// Noble Six's side of an assassination (sync.rs): body:reach_sync on the shared origin, playing
/// the action, the knife (or the Energy Sword) on his grip (primary_weapon) while it is out (Reach's
/// Drop Weapon keyframes: frames 2 and 69), and the action's sound events. `eye` is the camera.
fn sync_draw(pack: &Pack, eye: [f32; 3], hand: f32, s: &crate::sync::View) -> Vec<HandDraw> {
    let mut out = Vec::new();
    let Some(vi) = pack.find(s.set.body) else { return out };
    let v = &pack.vms[vi];
    let Some(&ai) = v.actions.get(s.anim) else { return out };
    let a = &v.anims[ai];
    let frame = a.frame_at(s.t, false);
    let mut pose = v.default_pose();
    // A replacement animation (Halo 4's Hardlight Shield: the arms and upper body only) goes over Chief
    // standing (the graph's combat:rifle:idle, "ability:stand"); over the bind pose he floated (user,
    // 2026-11-27: "the hardlight shield the animation chief hovers when its activated").
    if a.kind == 2 {
        // Walking: Halo 4's rifle walk the way he moves, at his pace (its cycle ~1.8 m/s).
        let walk = crate::abilities::show_walk()
            .and_then(|(dir, speed)| v.actions.get(format!("ability:walk_{dir}").as_str()).map(|&i| (&v.anims[i], speed)));
        // Legs and hips only: the rifle poses twist the spine for a rifle, and the shield arm hung off
        // that twisted torso (a shoulder plate stood out by his helmet, in game 11-27).
        let base = match walk {
            Some((b, speed)) => Some((b, b.frame_at(s.t * (speed / 1.8).clamp(0.5, 1.6), true))),
            None => v.actions.get("ability:stand").map(|&i| (&v.anims[i], v.anims[i].frame_at(s.t, true))),
        };
        if let Some((b, frame)) = base {
            let mut legs = v.default_pose();
            b.apply_base(frame, &mut legs);
            for (n, node) in v.nodes.iter().enumerate().take(pose.len().min(legs.len())) {
                let name = node.name.to_ascii_lowercase();
                if ["pedestal", "pelvis", "thigh", "calf", "foot", "toe", "knee", "leg", "ankle"].iter().any(|k| name.contains(k)) {
                    pose[n] = legs[n];
                }
            }
        }
    }
    a.apply_base(frame, &mut pose);
    let Some((fwd, left, up)) = frame_for(s.fwd, hand) else { return out };
    let k = eye_height().unwrap_or(1.55) / s.set.eye_wu;
    let base = v_sub(s.origin, eye);
    let place: M4 = [
        [fwd[0] * k, fwd[1] * k, fwd[2] * k, 0.0],
        [left[0] * k, left[1] * k, left[2] * k, 0.0],
        [up[0] * k, up[1] * k, up[2] * k, 0.0],
        [base[0], base[1], base[2], 1.0],
    ];
    let world = vmdata::world_matrices(v, &pose, &vmdata::IDENTITY);
    let palette: Vec<M4> = vmdata::skin_palette(v, &world).iter().map(|m| vmdata::mul(m, &place)).collect();
    out.push(HandDraw { vm: vi, palette, right_arm_only: false, inputs: [0.0; vmdata::INPUT_COUNT], depth: 1, team: None, glow: None, near_cut: 0.0, camo: false });

    // In his right hand: the sword throughout, the knife between the action's Drop Weapon keyframes.
    let held = match s.sword {
        Some(key) => Some(format!("world:{key}")),
        None => knife_window(s.set, a).filter(|(a, b)| (*a..=*b).contains(&frame)).map(|_| s.set.knife.to_string()),
    };
    // Reach holds things by its grip node (b_r_grip, marker primary_weapon), which the actions
    // animate; the wrist (right_hand) buried the knife in his fist.
    let hand_at = ["primary_weapon", "right_hand"].iter().find_map(|name| {
        let m = v.markers.iter().find(|m| m.name == *name)?;
        world.get(m.node).map(|n| vmdata::mul(&vmdata::trs_matrix(&Trs { r: m.r, t: m.t, s: 1.0 }), n))
    });
    if let (Some(wi), Some(hand_at)) = (held.and_then(|h| pack.find(&h)), hand_at) {
        let w = &pack.vms[wi];
        let wworld = vmdata::world_matrices(w, &w.default_pose(), &vmdata::IDENTITY);
        let attach = vmdata::mul(&hand_at, &place);
        let inputs = if s.sword.is_some() { vmdata::gun_inputs(0, 0, Some(1.0), 0.0) } else { [0.0; vmdata::INPUT_COUNT] };
        let palette: Vec<M4> = vmdata::skin_palette(w, &wworld).iter().map(|m| vmdata::mul(m, &attach)).collect();
        if cfg!(test) {
            let (lo, hi) = model_bounds(w);
            let hand = v.node("b_r_hand").map(|n| vmdata::mul(&world[n], &place));
            println!(
                "sync: held {} bounds {lo:.3?}..{hi:.3?} wu at {:.2?}, b_r_hand at {:.2?}, {} meshes",
                w.key,
                [attach[3][0], attach[3][1], attach[3][2]],
                hand.map(|h| [h[3][0], h[3][1], h[3][2]]),
                w.meshes.len()
            );
        }
        out.push(HandDraw { vm: wi, palette, right_arm_only: false, inputs, depth: 1, team: None, glow: None, near_cut: 0.0, camo: false });
    }

    // The action's sounds (Reach: one per assassination, at frame 0).
    static LAST: Mutex<(u32, f32)> = Mutex::new((0, -1.0));
    if let Ok(mut last) = LAST.try_lock() {
        let prev = if last.0 == s.id { last.1 } else { -1.0 };
        if frame > prev {
            for &(index, at) in &a.sounds {
                let f = at as f32;
                if index >= 0 && f > prev && f <= frame && !cfg!(test) && s.set.body.ends_with("_sync") {
                    let key = if s.set == crate::sync::H4 { "body:h4_sync:anim" } else { "body:reach_sync:anim" };
                    crate::sound::play_index(key, index as usize, crate::sound::At::Head, 1.0);
                }
            }
        }
        *last = (s.id, frame);
    }
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        log(&format!("VIEWMODEL: {} drawn in third person ({}, scale {k:.2} m per wu, {} draws)", s.set.body, s.anim, out.len()));
    }
    out
}

/// Multiplies the wheel spin (1 = rolling without slip).
const WHEEL_SPIN_TRIM: f32 = 1.0;

/// Bind-pose bounds of a pack model, computed once.
fn static_bounds(pack: &Pack, vi: usize) -> ([f32; 3], [f32; 3]) {
    static CACHE: Mutex<Vec<Option<([f32; 3], [f32; 3])>>> = Mutex::new(Vec::new());
    let Ok(mut c) = CACHE.lock() else { return model_bounds(&pack.vms[vi]) };
    if c.len() < pack.vms.len() {
        c.resize(pack.vms.len(), None);
    }
    *c[vi].get_or_insert_with(|| model_bounds(&pack.vms[vi]))
}

/// The game camera's planes for reading its depth (from the last camera snapshot).
fn world_planes() -> Option<(f32, f32)> {
    let w = WORLD.try_lock().ok()?;
    let c = w.cam?;
    (c.near > 0.0 && c.far > c.near).then_some((c.near, c.far))
}

/// The Halo 2 model for a projectile look (combat::look), if it has one.
pub fn projectile_model(look: u8) -> Option<&'static str> {
    match look {
        crate::combat::look::ROCKET => Some("proj:rocket"),
        crate::combat::look::NEEDLE => Some("proj:needle"),
        crate::combat::look::FUEL_ROD => Some("proj:fuel_rod"),
        crate::combat::look::SPIKE_GRENADE => Some("proj:brute_shot"),
        _ => None,
    }
}

/// Camera-relative world (m) -> clip space with the game camera's vertical field of view.
fn world_view_projection(cam: &crate::combat::CamSnap, w: u32, h: u32) -> [[f32; 4]; 4] {
    let aspect = w as f32 / h.max(1) as f32;
    let sy = 1.0 / (cam.fov * 0.5).tan().max(1e-3);
    let sx = sy / aspect;
    let q = WORLD_FAR / (WORLD_FAR - WORLD_NEAR);
    let (r, u, f) = (cam.right, cam.up, cam.fwd);
    let m: M4 = [
        [r[0] * sx, u[0] * sy, f[0] * q, f[0]],
        [r[1] * sx, u[1] * sy, f[1] * q, f[1]],
        [r[2] * sx, u[2] * sy, f[2] * q, f[2]],
        [0.0, 0.0, -WORLD_NEAR * q, 0.0],
    ];
    [
        [m[0][0], m[1][0], m[2][0], m[3][0]],
        [m[0][1], m[1][1], m[2][1], m[3][1]],
        [m[0][2], m[1][2], m[2][2], m[3][2]],
        [m[0][3], m[1][3], m[2][3], m[3][3]],
    ]
}

// ---------------------------------------------------------------------------- the Halo ring

/// Haze colour far sky objects fade toward (a hazy daytime blue).
const SKY_HAZE: [f32; 3] = [0.62, 0.70, 0.82];
/// The ring as Halo shows it from its surface: the band rises from the horizon ahead, arches
/// overhead and comes down behind. Its plane holds the chosen compass direction, tilted a little;
/// its centre is high overhead (only the angles matter: it's drawn as sky).
const RING_RADIUS: f32 = 15_000.0;
const RING_CENTRE_UP: f32 = 0.8;
const RING_CENTRE_AHEAD: f32 = 0.15;
const RING_TILT_DEG: f32 = 12.0;
const RING_NEAR: f32 = 50.0;
const RING_FAR: f32 = 200_000.0;

/// The ring draw (fixed in the sky, like a skybox), and its view-projection.
fn ring_draw(pack: &Pack, cam: &crate::combat::CamSnap, w: u32, h: u32) -> Option<(HandDraw, [[f32; 4]; 4])> {
    if !settings().ring {
        return None;
    }
    let vi = pack.find("sky:ring")?;
    let v = &pack.vms[vi];
    let az = settings().ring_azimuth.to_radians();
    let dir = [az.sin(), 0.0, az.cos()];
    let up = [0.0, 1.0, 0.0];
    let t = RING_TILT_DEG.to_radians();
    // Ring axis (model Y): sideways, tilted; the ring's plane holds the compass direction.
    let side = v_norm(v_cross(up, dir))?;
    let axis = v_norm([side[0] * t.cos(), t.sin(), side[2] * t.cos()])?;
    let third = v_norm(v_cross(dir, axis))?;
    let k = RING_RADIUS;
    let c = [dir[0] * RING_CENTRE_AHEAD * k, RING_CENTRE_UP * k, dir[2] * RING_CENTRE_AHEAD * k];
    let m: M4 = [
        [dir[0] * k, dir[1] * k, dir[2] * k, 0.0],
        [axis[0] * k, axis[1] * k, axis[2] * k, 0.0],
        [third[0] * k, third[1] * k, third[2] * k, 0.0],
        [c[0], c[1], c[2], 1.0],
    ];
    let vp = view_projection_planes(cam, w, h, RING_NEAR, RING_FAR);
    Some((HandDraw { vm: vi, palette: vec![m; v.nodes.len().max(1)], right_arm_only: false, inputs: [0.0; vmdata::INPUT_COUNT], depth: 2, team: None, glow: None, near_cut: 0.0, camo: false }, vp))
}

/// Camera-relative world -> clip space with chosen planes (the ring needs a far one).
fn view_projection_planes(cam: &crate::combat::CamSnap, w: u32, h: u32, near: f32, far: f32) -> [[f32; 4]; 4] {
    let aspect = w as f32 / h.max(1) as f32;
    let sy = 1.0 / (cam.fov * 0.5).tan().max(1e-3);
    let sx = sy / aspect;
    let q = far / (far - near);
    let (r, u, f) = (cam.right, cam.up, cam.fwd);
    let m: M4 = [
        [r[0] * sx, u[0] * sy, f[0] * q, f[0]],
        [r[1] * sx, u[1] * sy, f[1] * q, f[1]],
        [r[2] * sx, u[2] * sy, f[2] * q, f[2]],
        [0.0, 0.0, -near * q, 0.0],
    ];
    [
        [m[0][0], m[1][0], m[2][0], m[3][0]],
        [m[0][1], m[1][1], m[2][1], m[3][1]],
        [m[0][2], m[1][2], m[2][2], m[3][2]],
        [m[0][3], m[1][3], m[2][3], m[3][3]],
    ]
}

// ---------------------------------------------------------------------------- GPU

const SHADER: &str = r#"
cbuffer Frame : register(b0)
{
    float4 vp[4];
    float4 light_dir;
    float4 light_col;
    float4 ambient;
    float4 bones[384];
};
cbuffer Material : register(b1)
{
    float3 primary;   uint flags;
    float3 secondary; float tile_u;
    float3 emissive;  float tile_v;
    uint depth_mode;  float game_near; float game_far; float spare;
    // Halo CE materials: ce0 = (texture offset u, v, meter value, 0), ce1 = (meter background, 0).
    float4 ce0;
    float4 ce1;
    // Halo 3 / ODST / Reach glow (flag 8192, vmdata Gen3): g0 = colour x strength and mode,
    // g1 = glow map transform (scale u, v, offset u, v), g2 = meter on colour and value, g3 = meter off.
    float4 g0;
    float4 g1;
    float4 g2;
    float4 g3;
    float4 g4; // albedo tint (Halo 3: base x detail x albedo_color)
    // Halo 4 surface (flag 4194304, vmdata Surface): s0 = specular colour, power at gloss 0;
    // s1 = reflection tint, strength; s2 = albedo tint, power at gloss 1.
    float4 s0;
    float4 s1;
    float4 s2;
    // Halo 4 Covenant shells: three colour layers by the angle of view (facing, mid, edge), each
    // rgb as bytes and its exponent x 8 in the top byte (0: none).
    uint4 lay;
};
float4 unpack_layer(uint p)
{
    return float4(float3(p & 255u, (p >> 8) & 255u, (p >> 16) & 255u) / 255.0, (p >> 24) / 8.0);
}
Texture2D tex_diffuse : register(t0);
Texture2D tex_cc : register(t1);
Texture2D tex_illum : register(t2);
Texture2D tex_normal : register(t3);
Texture2D<float> tex_depth : register(t4);
// The game's depth can be smaller than the screen (the scene rendered below the screen's resolution):
// screen pixel -> depth pixel, carried in light_col.w and ambient.w (0 = the same size).
float2 depth_scale()
{
    return float2(light_col.w > 0 ? light_col.w : 1, ambient.w > 0 ? ambient.w : 1);
}
SamplerState samp : register(s0);

struct VSIn { float3 pos : POSITION; float3 nrm : NORMAL; float2 uv : TEXCOORD0; uint4 j : BLENDINDICES; float4 w : BLENDWEIGHT; };
struct PSIn { float4 pos : SV_POSITION; float3 nrm : NORMAL; float2 uv : TEXCOORD0; float3 hpos : TEXCOORD1; float vz : TEXCOORD2; };

// Smooth (cubic B-spline) sampling from four bilinear taps: far, magnified textures stay soft.
float3 sample_smooth(Texture2D t, float2 uv)
{
    float w, h;
    t.GetDimensions(w, h);
    float2 size = float2(w, h);
    float2 tc = uv * size - 0.5;
    float2 i0 = floor(tc);
    float2 f = tc - i0;
    float2 f2 = f * f, f3 = f2 * f;
    float2 w0 = (-f3 + 3 * f2 - 3 * f + 1) / 6, w1 = (3 * f3 - 6 * f2 + 4) / 6;
    float2 w2 = (-3 * f3 + 3 * f2 + 3 * f + 1) / 6, w3 = f3 / 6;
    float2 g0 = w0 + w1, g1 = w2 + w3;
    float2 h0 = (i0 - 0.5 + w1 / g0) / size, h1 = (i0 + 1.5 + w3 / g1) / size;
    return g0.y * (g0.x * t.Sample(samp, float2(h0.x, h0.y)).rgb + g1.x * t.Sample(samp, float2(h1.x, h0.y)).rgb)
         + g1.y * (g0.x * t.Sample(samp, float2(h0.x, h1.y)).rgb + g1.x * t.Sample(samp, float2(h1.x, h1.y)).rgb);
}

// A cube map stored as six faces stacked vertically (+X, -X, +Y, -Y, +Z, -Z), in slot t3.
float3 cube_stacked(float3 r)
{
    float3 a = abs(r);
    float face;
    float2 uv;
    if (a.x >= a.y && a.x >= a.z) { face = r.x > 0 ? 0 : 1; uv = float2(r.x > 0 ? -r.z : r.z, -r.y) / a.x; }
    else if (a.y >= a.z) { face = r.y > 0 ? 2 : 3; uv = float2(r.x, r.y > 0 ? r.z : -r.z) / a.y; }
    else { face = r.z > 0 ? 4 : 5; uv = float2(r.z > 0 ? r.x : -r.x, -r.y) / a.z; }
    uv = clamp(uv * 0.5 + 0.5, 0.02, 0.98);
    return tex_normal.SampleLevel(samp, float2(uv.x, (face + uv.y) / 6), 0).rgb;
}

// Halo 4 surfaces: the material's own reflection cube sits in the third slot.
float3 cube_stacked3(float3 r)
{
    float3 a = abs(r);
    float face;
    float2 uv;
    if (a.x >= a.y && a.x >= a.z) { face = r.x > 0 ? 0 : 1; uv = float2(r.x > 0 ? -r.z : r.z, -r.y) / a.x; }
    else if (a.y >= a.z) { face = r.y > 0 ? 2 : 3; uv = float2(r.x, r.y > 0 ? r.z : -r.z) / a.y; }
    else { face = r.z > 0 ? 4 : 5; uv = float2(r.z > 0 ? r.x : -r.x, -r.y) / a.z; }
    uv = clamp(uv * 0.5 + 0.5, 0.02, 0.98);
    return tex_illum.SampleLevel(samp, float2(uv.x, (face + uv.y) / 6), 0).rgb;
}

// No cube of its own (Halo 4's UNSC guns reflect the level's): a soft sky over a dark ground. `up`:
// the key light's direction (it comes from above; first-person space is Z up, the world Y up).
float3 sky_ground(float3 r, float3 up)
{
    float t = saturate(dot(r, up) * 0.6 + 0.5);
    return lerp(float3(0.05, 0.05, 0.05), float3(0.55, 0.6, 0.68), t * t);
}

// The normal map in a frame built from the surface's own screen-space derivatives (no tangents in
// the vertices; Schueler's cotangent frame).
float3 surface_normal(float3 N, float3 p, float2 uv)
{
    float3 dp1 = ddx(p);
    float3 dp2 = ddy(p);
    float2 duv1 = ddx(uv);
    float2 duv2 = ddy(uv);
    float3 dp2perp = cross(dp2, N);
    float3 dp1perp = cross(N, dp1);
    float3 T = dp2perp * duv1.x + dp1perp * duv2.x;
    float3 B = dp2perp * duv1.y + dp1perp * duv2.y;
    float invmax = rsqrt(max(1e-20, max(dot(T, T), dot(B, B))));
    float3 tn = tex_normal.Sample(samp, uv).xyz * 2 - 1;
    tn.z = sqrt(saturate(1 - dot(tn.xy, tn.xy)));
    return normalize(T * invmax * tn.x + B * invmax * tn.y + N * tn.z);
}

float3 skin(float4 p, uint b) { return float3(dot(bones[b * 3 + 0], p), dot(bones[b * 3 + 1], p), dot(bones[b * 3 + 2], p)); }

PSIn vs_main(VSIn i)
{
    PSIn o;
    if (flags & 1048576u)
    {
        // The flashlight: a full-screen quad, already in clip space.
        o.pos = float4(i.pos.xy, 0, 1);
        o.nrm = float3(0, 0, 1);
        o.uv = i.uv;
        o.hpos = 0;
        o.vz = 1;
        return o;
    }
    float3 p = 0, n = 0;
    [unroll] for (int k = 0; k < 4; k++)
    {
        float w = i.w[k];
        p += skin(float4(i.pos, 1), i.j[k]) * w;
        n += skin(float4(i.nrm, 0), i.j[k]) * w;
    }
    float4 h = float4(p, 1);
    o.pos = float4(dot(vp[0], h), dot(vp[1], h), dot(vp[2], h), dot(vp[3], h));
    o.nrm = n;
    o.uv = i.uv;
    o.hpos = p;
    o.vz = o.pos.w;
    return o;
}

float4 ps_main(PSIn i, bool front : SV_IsFrontFace) : SV_Target
{
    if (flags & 1048576u)
    {
        // Halo CE's flashlight: a cone from the eye along the view, lighting what the game drew
        // (drawn twice: scene x (1 + this), then + this for what is near black); the sky (no
        // depth) stays as it is. primary = colour x strength, secondary = (tan x, tan y, range),
        // tile_u = cos of the full-strength angle, emissive.x = cos of the cutoff angle, spare = 1
        // when ce0..g4 hold the gel's rings (28 steps from the centre out to 45 degrees).
        float scene = tex_depth.Load(int3(i.pos.xy * depth_scale(), 0));
        // Debug (settings file "depthview"): the copied depth itself, raw value as grey (additive).
        if (emissive.y > 0.5)
            return float4(scene, scene * 0.5 + (scene <= 0 ? 0.3 : 0), scene >= 1 ? 0.6 : 0, 0);
        if (scene <= 0)
            return float4(0, 0, 0, 0);
        float sv = game_near * game_far / (scene * (game_far - game_near) + game_near);
        float2 ndc = float2(i.uv.x * 2 - 1, 1 - i.uv.y * 2);
        float2 off = ndc * secondary.xy;
        float len = length(float3(off, 1));
        float dist = sv * len;
        float spot = smoothstep(emissive.x, tile_u, 1 / len);
        if (spare > 0)
        {
            float4 gel[7] = { ce0, ce1, g0, g1, g2, g3, g4 };
            float r = saturate(length(off)) * 27;
            int k = min((int)r, 26);
            spot *= lerp(gel[k >> 2][k & 3], gel[(k + 1) >> 2][(k + 1) & 3], r - k);
        }
        float x = saturate(dist / secondary.z);
        float att = 1 - x * x;
        att *= att;
        return float4(primary * spot * att * saturate(dist / 0.75), 0);
    }
    // The game's scene depth (reversed Z): 1 = hidden behind it, 2 = only where the sky shows.
    float soft = 1;
    if (depth_mode != 0)
    {
        float scene = tex_depth.Load(int3(i.pos.xy * depth_scale(), 0));
        if (depth_mode == 2)
        {
            if (scene > 1e-7)
                discard;
        }
        else if (scene > 0)
        {
            float sv = game_near * game_far / (scene * (game_far - game_near) + game_near);
            if (spare > 0)
            {
                // Particles (spare = softness, m): fade out where they meet the scene instead of a
                // hard line, so a glow on a grenade stuck in an enemy still shows.
                soft = saturate((sv - i.vz + 0.5 * spare) / spare);
                if (soft <= 0)
                    discard;
            }
            else if (i.vz > sv * 1.002 + 0.03)
                discard;
        }
    }
    // A near cut (ce1.w, m; mesh draws only: Chief's body around his own eyes): nothing nearer, and no
    // inner faces (where the camera cuts through his arm, its inside showed).
    if (ce1.w > 0 && (flags & 2048u) == 0 && (i.vz < ce1.w || !front))
        discard;
    if (flags & 134217728u)
    {
        // Active Camo (Chief's own arms and gun): see-through, a faint shimmer only where the surface
        // turns away (its silhouette), flickering with the light packed in `spare`.
        uint cp = asuint(spare);
        float4 ct = cp != 0 ? float4(cp & 255, (cp >> 8) & 255, (cp >> 16) & 255, cp >> 24) / 255.0 : float4(0.75, 0.85, 1, 0.3);
        float edge = pow(1 - saturate(abs(dot(normalize(i.nrm), normalize(-i.hpos)))), 3);
        return float4(ct.rgb * edge * (0.12 + 0.5 * ct.a), 0);
    }
    float2 uv = i.uv * float2(tile_u, tile_v);
    if (flags & 67108864u)
        uv += g1.zw; // Halo 4 glow map offset (the Scattershot's energy bar)
    if (flags & 4096)
        uv += ce0.xy; // Halo CE map animated by the gun (Fuel Rod and Flamethrower displays)
    float4 d = tex_diffuse.Sample(samp, uv);
    float3 glow = 0;
    if (flags & 8192)
    {
        // Halo 3's self-illumination: 1 glow map x colour, 2 meter (self_illumination.fx:
        // map.x >= 0.5 ? (value >= map.w ? on : off) : 0), 3 plasma mask x colour, 4 diffuse x colour.
        float4 gm = tex_illum.Sample(samp, i.uv * g1.xy + g1.zw);
        uint mode = (uint)(g0.w + 0.5);
        if (mode == 2)
            glow = gm.x >= 0.5 ? (g2.w >= gm.w ? g2.rgb : g3.rgb) : float3(0, 0, 0);
        else if (mode == 3)
            glow = g0.rgb * gm.a;
        else if (mode == 4)
            glow = d.rgb * g0.rgb;
        else if (mode == 5)
            glow = gm.r * g0.rgb + (gm.g * g2.rgb + gm.b * g3.rgb) * g4.w;
        else if (mode == 1)
            glow = gm.rgb * g0.rgb;
        else if (mode == 6)
        {
            // An energy field (Reach's Drop Shield: halogram, palettized plasma over clouds noise, edge
            // fade; Halo 4's Regeneration Field): a faint tint (g2.rgb), a bright rim at the silhouette
            // (g3.rgb, exponent g2.w) and plasma veins where two drifting noise copies cross (g0.rgb;
            // the palette is black up to ~0.86 and white at the top).
            float ndv = abs(dot(normalize(i.nrm), normalize(-i.hpos)));
            float rim = pow(1 - ndv, max(g2.w, 0.5));
            float2 u0 = i.uv * g1.xy;
            float na = tex_illum.Sample(samp, u0 + g1.zw).r;
            float nb = tex_illum.Sample(samp, u0 * 0.73 - g1.zw * 1.37 + 0.31).r;
            float vein = smoothstep(0.955, 0.995, 1 - abs(na - nb));
            glow = g2.rgb + g3.rgb * rim + g0.rgb * vein * (0.4 + rim);
        }
        // mode 0: no glow (the illum slot holds a white placeholder)
        if (flags & 8)
        {
            // Additive: glow-only parts (blades, needles, screens) add their glow; others their tinted base.
            float3 add = mode != 0 ? glow : d.rgb * g4.rgb;
            return float4(add * soft, 0);
        }
    }
    if (flags & 2048)
    {
        // Halo CE meter (rasterizer_xbox_transparent_geometry.c, its register combiners): blue is the
        // position along the gauge, alpha the shape. Below the value: min..max by position, plus the
        // signed flash colour near the end (emissive); elsewhere the background. Added to the frame.
        float pos = saturate(d.b);
        float flash = 1 - 2 * min(1, 4 * (1 - pos));
        float3 lit = clamp(lerp(primary, secondary, pos) + flash * emissive, -1, 1);
        float3 c = pos < ce0.z ? lit : ce1.rgb;
        return float4(saturate(c) * saturate(d.a), 0);
    }
    if (flags & 128)
    {
        // Halo 2 meter (shader_passes\\transparent\\meter_active_camo): the map's alpha is a threshold
        // gradient; pixels at or above the value take the second colour and alpha, the rest the first.
        // primary/secondary = colours, emissive = (alpha below, alpha above, value).
        float mask = saturate(tex_cc.Sample(samp, uv).a);
        float on = saturate(floor(saturate(d.a) - emissive.z + 1.00196));
        float3 rgb = saturate(d.rgb) * lerp(primary, secondary, on);
        return float4(saturate(rgb), saturate(mask * lerp(emissive.x, emissive.y, on)));
    }
    if (flags & 64)
        return float4(d.rgb * emissive, 1); // self-illuminated (ammo counter digits)
    if (flags & 256)
    {
        // Far sky objects (the ring), hazed: smooth sampling and a little fine detail from the
        // painting itself, so it doesn't look blocky up close or through a scope.
        float3 c = sample_smooth(tex_diffuse, uv);
        float detail = dot(tex_diffuse.Sample(samp, uv * float2(1.0, 5.0) + float2(0.37, 0.11)).rgb, float3(0.3, 0.59, 0.11));
        c *= 0.88 + 0.24 * detail;
        return float4(lerp(c * emissive, secondary, primary.x), 1);
    }
    if (flags & 1024)
        return float4(d.rgb * emissive, saturate(d.a * primary.x) * soft); // alpha-blended particle (smoke)
    if ((flags & 8) && (flags & 512))
    {
        // Halo CE glass (the Needler's needles): its tinted reflection added over the scene, plus
        // a little of its own surface colour.
        float3 gn = normalize(i.nrm);
        float3 gv = normalize(-i.hpos);
        float fr = pow(1 - saturate(dot(gn, gv)), 3);
        float3 tint = lerp(primary, secondary, fr);
        return float4((cube_stacked(reflect(-gv, gn)) * 1.8 + 0.05) * tint + d.rgb * 0.35, 0);
    }
    if (flags & 8)
    {
        // 16384: a recoloured flash (a borrowed Halo 2 flash in a Forerunner gun's orange): only the
        // sprite's brightness, the colour from emissive.
        float3 fc = (flags & 16384) ? max(d.r, max(d.g, d.b)).xxx : d.rgb;
        return float4(fc * emissive * d.a * soft, 0);
    }
    if (flags & 4)
        clip(d.a - 0.5);
    float3 albedo = d.rgb;
    if (flags & 8192)
        albedo *= g4.rgb;
    if (flags & 1)
    {
        float4 m = tex_cc.Sample(samp, uv);
        albedo *= lerp(1, primary, m.r) * lerp(1, secondary, m.g);
    }
    float3 n = normalize(i.nrm);
    float3 v = normalize(-i.hpos);
    float mask = (flags & 16) ? d.a : 0.3;
    float power = 28;
    float3 spec_tint = float3(0.45, 0.45, 0.45);
    float4 ctl = float4(0, 0, 0, 0);
    if (flags & 4194304u)
    {
        // Halo 4: normal map, control map (specular, gloss, reflection), albedo tint.
        albedo *= s2.rgb;
        if (flags & 16777216u)
            n = surface_normal(n, i.hpos, uv);
        ctl = (flags & 33554432u) ? tex_cc.Sample(samp, uv) : float4(0.35, 0.4, 0.3, 1);
        if (lay.x | lay.y | lay.z)
        {
            // Halo 4's Covenant shells (srf_char_cov_*, from its own albedo pass): the colour map's
            // pearl takes on three colours by the angle of view, screened together, where the control
            // map's alpha says. Without it the Plasma Pistol drew white (user, 2026-11-13: "plasma
            // pistol untextured").
            float4 l1 = unpack_layer(lay.x), l2 = unpack_layer(lay.y), l3 = unpack_layer(lay.z);
            float ndv = max(saturate(dot(n, v)), 1e-4);
            float f = max(1 - ndv, 1e-4);
            float p2 = pow(f, l2.w), p3 = pow(f, l3.w);
            float a = (1 - p2 * (1 - p3)) * pow(ndv, l1.w);
            float b = p2 * (1 - p3);
            float3 k = (1 - a * l1.rgb) * (1 - b * l2.rgb) * (1 - p3 * l3.rgb);
            // Halo 4 works in linear light; this renderer in the screen's gamma.
            albedo *= pow(saturate(1 - ctl.a * k), 1 / 2.2);
        }
        mask = ctl.r;
        power = max(1, lerp(s0.w, s2.w, ctl.g));
        spec_tint = s0.rgb * 1.6;
    }
    float3 L = normalize(light_dir.xyz);
    float wrap = saturate(dot(n, L) * 0.75 + 0.25);
    float3 hv = normalize(L + v);
    float spec = pow(saturate(dot(n, hv)), power) * mask;
    // Halo 4 surfaces: the ambient light by the normal (brighter facing up, dark facing down), so the
    // normal map's bevels and panel lines show everywhere, not only where the key light lands.
    float3 amb = ambient.rgb;
    if (flags & 4194304u)
        amb *= lerp(0.45, 1.3, saturate(dot(n, L) * 0.5 + 0.5));
    float3 col = albedo * (amb + light_col.rgb * wrap) + spec * light_col.rgb * spec_tint;
    if (flags & 4194304u)
    {
        // Reflection where the control map's blue says, stronger at grazing angles.
        float3 r = reflect(-v, n);
        float3 env = (flags & 8388608u) ? cube_stacked3(r) : sky_ground(r, L);
        float fr = 0.3 + 0.7 * pow(1 - saturate(dot(n, v)), 3);
        col += env * s1.rgb * (s1.w * ctl.b * fr);
    }
    if (flags & 2)
        col += tex_illum.Sample(samp, uv).rgb;
    col += glow;
    // A shield's light (an invader's, invaders.rs): packed RGBA8 in `spare`, alpha = strength / 2;
    // strongest at the silhouette, as Halo's shield effect.
    uint shp = asuint(spare);
    if (shp != 0)
    {
        float4 sh = float4(shp & 255, (shp >> 8) & 255, (shp >> 16) & 255, shp >> 24) / 255.0;
        float rim = 0.35 + 0.65 * pow(1 - saturate(dot(n, v)), 2);
        col += sh.rgb * (sh.a * 2.2) * rim;
    }
    if (flags & 512)
    {
        // Scope glass: the reflection of the cube map, blue face-on, warmer at grazing angles
        // (Schlick's power 5: with 3 the grazing tint washed the Battle Rifle's lens grey).
        float fr = pow(1 - saturate(dot(n, v)), 5);
        float3 tint = lerp(primary, secondary, fr);
        float3 env = cube_stacked(reflect(-v, n));
        col = col * 0.35 + env * tint * 1.8 + tint * 0.05;
    }
    return float4(col, (flags & 32) ? d.a : 1);
}
"#;

const FRAME_CB_SIZE: usize = 256 * 25; // 6400 >= 4*16 + 3*16 + 384*16 = 6256
/// Constant-buffer slots per frame: one per hand or world model.
const RING_SLOTS: usize = 48;
const RING_PER_FRAME: usize = FRAME_CB_SIZE * RING_SLOTS;

struct MeshGpu {
    mat: usize,
    base_vertex: i32,
    start_index: u32,
    index_count: u32,
    arm_side: Option<String>,
}

struct VmGpu {
    vb: ID3D12Resource,
    ib: ID3D12Resource,
    vb_size: u32,
    ib_size: u32,
    meshes: Vec<MeshGpu>,
    /// First descriptor of each material's 4 SRVs, per texture frame (digit counters have ten).
    mat_srv: Vec<Vec<u32>>,
    /// First descriptor of each muzzle flash's SRVs.
    flash_srv: Vec<u32>,
}

struct Gpu {
    rtv_format: DXGI_FORMAT,
    root: ID3D12RootSignature,
    /// Opaque, blend, additive.
    psos: [ID3D12PipelineState; 4],
    srv_heap: ID3D12DescriptorHeap,
    srv_inc: u32,
    _textures: Vec<ID3D12Resource>,
    vms: Vec<VmGpu>,
    ring: ID3D12Resource,
    ring_ptr: *mut u8,
    dsv_heap: ID3D12DescriptorHeap,
    depth: Option<(ID3D12Resource, u32, u32)>,
    /// Flash sprites: a vertex ring (one region per frame in flight, persistently mapped) and the
    /// six indices of a quad.
    flash_vb: ID3D12Resource,
    flash_vb_ptr: *mut u8,
    flash_ib: ID3D12Resource,
    particle_vb: ID3D12Resource,
    particle_vb_ptr: *mut u8,
    /// Descriptor slot of the game's depth view, and the depth copy it was made for.
    depth_slot: u32,
    depth_gen: u32,
}

/// (Re)writes the depth view: the copy of the game's depth, or a null view.
unsafe fn write_depth_srv(device: &ID3D12Device, heap: &ID3D12DescriptorHeap, inc: u32, slot: u32, copy: Option<(&ID3D12Resource, DXGI_FORMAT)>) {
    let format = copy.map_or(DXGI_FORMAT_R32_FLOAT, |(_, f)| crate::depth::srv_format(f));
    let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, PlaneSlice: 0, ResourceMinLODClamp: 0.0 } },
    };
    let h = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: unsafe { heap.GetCPUDescriptorHandleForHeapStart() }.ptr + (slot * inc) as usize };
    unsafe { device.CreateShaderResourceView(copy.map(|(r, _)| r), Some(&srv), h) };
}

// The render thread is the only user; the raw pointer is a persistently mapped upload buffer.
unsafe impl Send for Gpu {}

static GPU: Mutex<Option<Result<Gpu, String>>> = Mutex::new(None);

pub(crate) fn heap_props(t: D3D12_HEAP_TYPE) -> D3D12_HEAP_PROPERTIES {
    D3D12_HEAP_PROPERTIES {
        Type: t,
        CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_UNKNOWN,
        MemoryPoolPreference: D3D12_MEMORY_POOL_UNKNOWN,
        CreationNodeMask: 0,
        VisibleNodeMask: 0,
    }
}

pub(crate) fn buffer_desc(size: u64) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Alignment: 0,
        Width: size.max(256),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_NONE,
    }
}

unsafe fn upload_buffer(device: &ID3D12Device, data: &[u8]) -> Result<ID3D12Resource, String> {
    let res: ID3D12Resource = try_out_ptr(|v| unsafe {
        device.CreateCommittedResource(
            &heap_props(D3D12_HEAP_TYPE_UPLOAD),
            D3D12_HEAP_FLAG_NONE,
            &buffer_desc(data.len() as u64),
            D3D12_RESOURCE_STATE_GENERIC_READ,
            None,
            v,
        )
    })
    .map_err(|e| format!("upload buffer: {e}"))?;
    let mut p = std::ptr::null_mut();
    unsafe {
        res.Map(0, None, Some(&mut p)).map_err(|e| format!("map: {e}"))?;
        std::ptr::copy_nonoverlapping(data.as_ptr(), p as *mut u8, data.len());
        res.Unmap(0, None);
    }
    Ok(res)
}

pub(crate) unsafe fn compile(src: &str, entry: PCSTR, target: PCSTR) -> Result<ID3DBlob, String> {
    try_out_err_blob(|v, err| unsafe {
        D3DCompile(src.as_ptr() as _, src.len(), None, None, None::<&ID3DInclude>, entry, target, 0, 0, v, Some(err))
    })
    .map_err(|(e, err): (hudhook::windows::core::Error, ID3DBlob)| {
        let msg = unsafe { std::slice::from_raw_parts(err.GetBufferPointer() as *const u8, err.GetBufferSize()) };
        format!("shader compile {e}: {}", String::from_utf8_lossy(msg))
    })
}

unsafe fn create_root(device: &ID3D12Device) -> Result<ID3D12RootSignature, String> {
    let range = D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        NumDescriptors: 4,
        BaseShaderRegister: 0,
        RegisterSpace: 0,
        OffsetInDescriptorsFromTableStart: 0,
    };
    let depth_range = D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        NumDescriptors: 1,
        BaseShaderRegister: 4,
        RegisterSpace: 0,
        OffsetInDescriptorsFromTableStart: 0,
    };
    let params = [
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_CBV,
            Anonymous: D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: 0, RegisterSpace: 0 } },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            // 16 for every draw, 44 more (ce0, ce1, g0..g4, s0..s2, lay) set by model draws only. With
            // the root CBV (2) and two tables (1 + 1): all 64 DWORDs a root signature may hold.
            Anonymous: D3D12_ROOT_PARAMETER_0 { Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 1, RegisterSpace: 0, Num32BitValues: 60 } },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 { DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: &range } },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 { DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: &depth_range } },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
        },
    ];
    let sampler = D3D12_STATIC_SAMPLER_DESC {
        Filter: D3D12_FILTER_ANISOTROPIC,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
        MipLODBias: 0.0,
        MaxAnisotropy: 8,
        ComparisonFunc: D3D12_COMPARISON_FUNC_ALWAYS,
        BorderColor: D3D12_STATIC_BORDER_COLOR_TRANSPARENT_BLACK,
        MinLOD: 0.0,
        MaxLOD: D3D12_FLOAT32_MAX,
        ShaderRegister: 0,
        RegisterSpace: 0,
        ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
    };
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: params.len() as u32,
        pParameters: params.as_ptr(),
        NumStaticSamplers: 1,
        pStaticSamplers: &sampler,
        Flags: D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT,
    };
    let blob: ID3DBlob = try_out_err_blob(|v, err| unsafe { D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1_0, v, Some(err)) })
        .map_err(|(e, err): (hudhook::windows::core::Error, ID3DBlob)| {
            let msg = unsafe { std::slice::from_raw_parts(err.GetBufferPointer() as *const u8, err.GetBufferSize()) };
            format!("root signature {e}: {}", String::from_utf8_lossy(msg))
        })?;
    unsafe {
        device
            .CreateRootSignature(0, std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize()))
            .map_err(|e| format!("CreateRootSignature: {e}"))
    }
}

/// kind: 0 opaque (depth write), 1 alpha blend, 2 additive (both depth-tested, no depth write).
unsafe fn create_pso(device: &ID3D12Device, root: &ID3D12RootSignature, rtv_format: DXGI_FORMAT, vs: &ID3DBlob, ps: &ID3DBlob, kind: u32) -> Result<ID3D12PipelineState, String> {
    let elements = [
        D3D12_INPUT_ELEMENT_DESC { SemanticName: s!("POSITION"), SemanticIndex: 0, Format: DXGI_FORMAT_R32G32B32_FLOAT, InputSlot: 0, AlignedByteOffset: 0, InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA, InstanceDataStepRate: 0 },
        D3D12_INPUT_ELEMENT_DESC { SemanticName: s!("NORMAL"), SemanticIndex: 0, Format: DXGI_FORMAT_R32G32B32_FLOAT, InputSlot: 0, AlignedByteOffset: 12, InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA, InstanceDataStepRate: 0 },
        D3D12_INPUT_ELEMENT_DESC { SemanticName: s!("TEXCOORD"), SemanticIndex: 0, Format: DXGI_FORMAT_R32G32_FLOAT, InputSlot: 0, AlignedByteOffset: 24, InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA, InstanceDataStepRate: 0 },
        D3D12_INPUT_ELEMENT_DESC { SemanticName: s!("BLENDINDICES"), SemanticIndex: 0, Format: DXGI_FORMAT_R8G8B8A8_UINT, InputSlot: 0, AlignedByteOffset: 32, InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA, InstanceDataStepRate: 0 },
        D3D12_INPUT_ELEMENT_DESC { SemanticName: s!("BLENDWEIGHT"), SemanticIndex: 0, Format: DXGI_FORMAT_R8G8B8A8_UNORM, InputSlot: 0, AlignedByteOffset: 36, InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA, InstanceDataStepRate: 0 },
    ];
    let (blend_on, src, dst) = match kind {
        1 => (true, D3D12_BLEND_SRC_ALPHA, D3D12_BLEND_INV_SRC_ALPHA),
        2 => (true, D3D12_BLEND_ONE, D3D12_BLEND_ONE),
        // Light: what is there already, times (1 + the source) (the flashlight).
        3 => (true, D3D12_BLEND_DEST_COLOR, D3D12_BLEND_ONE),
        _ => (false, D3D12_BLEND_ONE, D3D12_BLEND_ZERO),
    };
    let rt = D3D12_RENDER_TARGET_BLEND_DESC {
        BlendEnable: blend_on.into(),
        LogicOpEnable: false.into(),
        SrcBlend: src,
        DestBlend: dst,
        BlendOp: D3D12_BLEND_OP_ADD,
        SrcBlendAlpha: D3D12_BLEND_ZERO,
        DestBlendAlpha: D3D12_BLEND_ONE,
        BlendOpAlpha: D3D12_BLEND_OP_ADD,
        LogicOp: D3D12_LOGIC_OP_NOOP,
        // Keep the back buffer's alpha as the game left it.
        RenderTargetWriteMask: (D3D12_COLOR_WRITE_ENABLE_RED.0 | D3D12_COLOR_WRITE_ENABLE_GREEN.0 | D3D12_COLOR_WRITE_ENABLE_BLUE.0) as u8,
    };
    let mut rtv_formats = [DXGI_FORMAT_UNKNOWN; 8];
    rtv_formats[0] = rtv_format;
    let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root.clone())),
        VS: D3D12_SHADER_BYTECODE { pShaderBytecode: unsafe { vs.GetBufferPointer() }, BytecodeLength: unsafe { vs.GetBufferSize() } },
        PS: D3D12_SHADER_BYTECODE { pShaderBytecode: unsafe { ps.GetBufferPointer() }, BytecodeLength: unsafe { ps.GetBufferSize() } },
        BlendState: D3D12_BLEND_DESC { AlphaToCoverageEnable: false.into(), IndependentBlendEnable: false.into(), RenderTarget: [rt; 8] },
        SampleMask: u32::MAX,
        RasterizerState: D3D12_RASTERIZER_DESC {
            FillMode: D3D12_FILL_MODE_SOLID,
            // Halo models are not all closed and the left gun is mirrored: draw both faces.
            CullMode: D3D12_CULL_MODE_NONE,
            FrontCounterClockwise: false.into(),
            DepthBias: 0,
            DepthBiasClamp: 0.0,
            SlopeScaledDepthBias: 0.0,
            DepthClipEnable: true.into(),
            MultisampleEnable: false.into(),
            AntialiasedLineEnable: false.into(),
            ForcedSampleCount: 0,
            ConservativeRaster: D3D12_CONSERVATIVE_RASTERIZATION_MODE_OFF,
        },
        DepthStencilState: D3D12_DEPTH_STENCIL_DESC {
            DepthEnable: true.into(),
            DepthWriteMask: if kind == 0 { D3D12_DEPTH_WRITE_MASK_ALL } else { D3D12_DEPTH_WRITE_MASK_ZERO },
            DepthFunc: D3D12_COMPARISON_FUNC_LESS_EQUAL,
            StencilEnable: false.into(),
            ..Default::default()
        },
        InputLayout: D3D12_INPUT_LAYOUT_DESC { pInputElementDescs: elements.as_ptr(), NumElements: elements.len() as u32 },
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        NumRenderTargets: 1,
        RTVFormats: rtv_formats,
        DSVFormat: DXGI_FORMAT_D32_FLOAT,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    };
    let pso = unsafe { device.CreateGraphicsPipelineState(&desc) }.map_err(|e| format!("CreateGraphicsPipelineState: {e}"));
    let _ = ManuallyDrop::into_inner(desc.pRootSignature);
    pso
}

/// The Direct3D format for a pack texture format.
fn dxgi_format(format: u8) -> DXGI_FORMAT {
    if format == vmdata::TEX_BC7 { DXGI_FORMAT_BC7_UNORM } else { DXGI_FORMAT_R8G8B8A8_UNORM }
}

/// A texture's view format (the last texture, past the pack's, is the 1x1 white).
fn texture_format(pack: &Pack, ti: usize) -> DXGI_FORMAT {
    pack.textures.get(ti).map_or(DXGI_FORMAT_R8G8B8A8_UNORM, |t| dxgi_format(t.format))
}

/// Creates every texture (full mip chain) and uploads them in one command list, waiting for it.
unsafe fn upload_textures(device: &ID3D12Device, queue: &ID3D12CommandQueue, pack: &Pack) -> Result<Vec<ID3D12Resource>, String> {
    let mut textures = Vec::with_capacity(pack.textures.len() + 1);
    let mut descs = Vec::new();
    let mut all: Vec<(&[&[u8]], u32, u32, u8)> = pack.textures.iter().map(|t| (t.mips.as_slice(), t.w, t.h, t.format)).collect();
    let white: [&[u8]; 1] = [&[255u8; 4]];
    all.push((&white[..], 1, 1, vmdata::TEX_RGBA8)); // last: 1x1 white for missing maps
    let mut total = 0u64;
    let mut layouts: Vec<Vec<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>> = Vec::new();
    let mut rows: Vec<Vec<u32>> = Vec::new();
    for (mips, w, h, format) in &all {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Alignment: 0,
            Width: *w as u64,
            Height: *h,
            DepthOrArraySize: 1,
            MipLevels: mips.len() as u16,
            Format: dxgi_format(*format),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: D3D12_RESOURCE_FLAG_NONE,
        };
        let n = mips.len();
        let mut l = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); n];
        let mut r = vec![0u32; n];
        let mut row_sizes = vec![0u64; n];
        let mut size = 0u64;
        unsafe {
            device.GetCopyableFootprints(&desc, 0, n as u32, total, Some(l.as_mut_ptr()), Some(r.as_mut_ptr()), Some(row_sizes.as_mut_ptr()), Some(&mut size));
        }
        total = (total + size + 511) & !511;
        layouts.push(l);
        rows.push(r);
        descs.push(desc);
    }
    let staging: ID3D12Resource = try_out_ptr(|v| unsafe {
        device.CreateCommittedResource(&heap_props(D3D12_HEAP_TYPE_UPLOAD), D3D12_HEAP_FLAG_NONE, &buffer_desc(total), D3D12_RESOURCE_STATE_GENERIC_READ, None, v)
    })
    .map_err(|e| format!("texture staging ({:.1} MB): {e}", total as f64 / 1048576.0))?;
    let mut base = std::ptr::null_mut();
    unsafe { staging.Map(0, None, Some(&mut base)) }.map_err(|e| format!("map staging: {e}"))?;
    for (ti, (mips, w, _h, format)) in all.iter().enumerate() {
        for (mi, data) in mips.iter().enumerate() {
            let fp = &layouts[ti][mi];
            let mw = (*w >> mi).max(1) as usize;
            // A row is a row of pixels, or of 4x4 blocks (16 bytes each) for BC7.
            let row_bytes = if *format == vmdata::TEX_BC7 { mw.div_ceil(4) * 16 } else { mw * 4 };
            for y in 0..rows[ti][mi] as usize {
                let src = &data[(y * row_bytes).min(data.len())..((y + 1) * row_bytes).min(data.len())];
                unsafe {
                    let dst = (base as *mut u8).add(fp.Offset as usize + y * fp.Footprint.RowPitch as usize);
                    std::ptr::copy_nonoverlapping(src.as_ptr(), dst, src.len());
                }
            }
        }
        let tex: ID3D12Resource = try_out_ptr(|v| unsafe {
            device.CreateCommittedResource(&heap_props(D3D12_HEAP_TYPE_DEFAULT), D3D12_HEAP_FLAG_NONE, &descs[ti], D3D12_RESOURCE_STATE_COPY_DEST, None, v)
        })
        .map_err(|e| format!("texture {ti}: {e}"))?;
        textures.push(tex);
    }
    unsafe { staging.Unmap(0, None) };

    let alloc: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.map_err(|e| format!("allocator: {e}"))?;
    let cl: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None::<&ID3D12PipelineState>) }.map_err(|e| format!("command list: {e}"))?;
    for (ti, tex) in textures.iter().enumerate() {
        for (mi, fp) in layouts[ti].iter().enumerate() {
            let dst = D3D12_TEXTURE_COPY_LOCATION {
                pResource: ManuallyDrop::new(Some(tex.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: mi as u32 },
            };
            let src = D3D12_TEXTURE_COPY_LOCATION {
                pResource: ManuallyDrop::new(Some(staging.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: *fp },
            };
            unsafe { cl.CopyTextureRegion(&dst, 0, 0, 0, &src, None) };
            let _ = ManuallyDrop::into_inner(dst.pResource);
            let _ = ManuallyDrop::into_inner(src.pResource);
        }
        let b = [create_barrier(tex, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE)];
        unsafe { cl.ResourceBarrier(&b) };
        b.into_iter().for_each(drop_barrier);
    }
    unsafe {
        cl.Close().map_err(|e| format!("close: {e}"))?;
        queue.ExecuteCommandLists(&[Some(cl.cast().map_err(|e| format!("cast: {e}"))?)]);
    }
    let fence = Fence::new(device).map_err(|e| format!("fence: {e}"))?;
    let v = fence.incr() + 1;
    unsafe { queue.Signal(fence.fence(), v) }.map_err(|e| format!("signal: {e}"))?;
    fence.wait_for_value(v).map_err(|e| format!("wait: {e}"))?;
    Ok(textures)
}

unsafe fn create_gpu(ctx: &Dx12PassContext, pack: &Pack) -> Result<Gpu, String> {
    let t0 = Instant::now();
    let device = ctx.device;
    let root = unsafe { create_root(device)? };
    let vs = unsafe { compile(SHADER, s!("vs_main"), s!("vs_5_0"))? };
    let ps = unsafe { compile(SHADER, s!("ps_main"), s!("ps_5_0"))? };
    let psos = unsafe {
        [
            create_pso(device, &root, ctx.rtv_format, &vs, &ps, 0)?,
            create_pso(device, &root, ctx.rtv_format, &vs, &ps, 1)?,
            create_pso(device, &root, ctx.rtv_format, &vs, &ps, 2)?,
            create_pso(device, &root, ctx.rtv_format, &vs, &ps, 3)?,
        ]
    };
    let textures = unsafe { upload_textures(device, ctx.command_queue, pack)? };
    let white = textures.len() - 1;

    let mat_count: usize = pack.vms.iter().map(|v| v.mats.len()).sum();
    let table_count: usize = pack.vms.iter().flat_map(|v| &v.mats).map(|m| frame_textures(m).len()).sum::<usize>()
        + pack.vms.iter().map(|v| v.flashes.len()).sum::<usize>();
    let srv_heap: ID3D12DescriptorHeap = unsafe {
        device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: (table_count * 4 + 1).max(5) as u32,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        })
    }
    .map_err(|e| format!("srv heap: {e}"))?;
    let srv_inc = unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) };
    let cpu0 = unsafe { srv_heap.GetCPUDescriptorHandleForHeapStart() };
    let mut next = 0u32;
    let mut vms = Vec::new();
    for v in &pack.vms {
        let mut mat_srv = Vec::new();
        for m in &v.mats {
            let mut tables = Vec::new();
            for diffuse in frame_textures(m) {
            tables.push(next);
            // Meters read their mask through the second slot, glass its cube map through the fourth.
            let second = match (&m.kind, &m.surface) {
                (vmdata::MatKind::Meter { mask, .. }, _) => *mask,
                // Halo 4 surfaces: the control map (specular, gloss, reflection).
                (_, Some(s)) if s.control >= 0 => s.control,
                _ => m.cc,
            };
            // Halo 4 surfaces without a glow map: their own reflection cube in the third slot.
            let third = match &m.surface {
                Some(s) if s.cube >= 0 && m.illum < 0 => s.cube,
                _ => m.illum,
            };
            let fourth = match &m.kind {
                vmdata::MatKind::Env { cube, .. } => *cube,
                _ => m.normal,
            };
            for idx in [diffuse, second, third, fourth] {
                let ti = if idx >= 0 && (idx as usize) < pack.textures.len() { idx as usize } else { white };
                let mips = if ti == white { 1 } else { pack.textures[ti].mips.len() as u32 };
                let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: texture_format(pack, ti),
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: mips, PlaneSlice: 0, ResourceMinLODClamp: 0.0 },
                    },
                };
                let h = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu0.ptr + (next * srv_inc) as usize };
                unsafe { device.CreateShaderResourceView(&textures[ti], Some(&srv), h) };
                next += 1;
            }
            }
            mat_srv.push(tables);
        }
        // Muzzle flash sprites: their texture, white in the other slots.
        let mut flash_srv = Vec::new();
        for f in &v.flashes {
            flash_srv.push(next);
            for idx in [f.texture, -1, -1, -1] {
                let ti = if idx >= 0 && (idx as usize) < pack.textures.len() { idx as usize } else { white };
                let mips = if ti == white { 1 } else { pack.textures[ti].mips.len() as u32 };
                let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: texture_format(pack, ti),
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: mips, PlaneSlice: 0, ResourceMinLODClamp: 0.0 },
                    },
                };
                let h = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu0.ptr + (next * srv_inc) as usize };
                unsafe { device.CreateShaderResourceView(&textures[ti], Some(&srv), h) };
                next += 1;
            }
        }
        // Geometry: all meshes of this viewmodel in one vertex and one index buffer.
        let mut vbytes = Vec::new();
        let mut ibytes: Vec<u8> = Vec::new();
        let mut meshes = Vec::new();
        let mut base_vertex = 0i32;
        let mut start_index = 0u32;
        for m in &v.meshes {
            vbytes.extend_from_slice(m.vertices);
            for i in &m.indices {
                ibytes.extend_from_slice(&i.to_le_bytes());
            }
            meshes.push(MeshGpu {
                mat: m.mat,
                base_vertex,
                start_index,
                index_count: m.indices.len() as u32,
                arm_side: m.arm_side().map(str::to_string),
            });
            base_vertex += m.vertex_count as i32;
            start_index += m.indices.len() as u32;
        }
        // Effects ("fx:") have no geometry; D3D12 buffers can't be empty.
        if vbytes.is_empty() {
            vbytes.resize(vmdata::VERTEX_SIZE, 0);
            ibytes.resize(12, 0);
        }
        let vb = unsafe { upload_buffer(device, &vbytes)? };
        let ib = unsafe { upload_buffer(device, &ibytes)? };
        vms.push(VmGpu { vb, ib, vb_size: vbytes.len() as u32, ib_size: ibytes.len() as u32, meshes, mat_srv, flash_srv });
    }

    // Last slot: the game's depth (a null view until the first copy arrives).
    let depth_slot = next;
    unsafe { write_depth_srv(device, &srv_heap, srv_inc, depth_slot, None) };

    let ring: ID3D12Resource = try_out_ptr(|v| unsafe {
        device.CreateCommittedResource(
            &heap_props(D3D12_HEAP_TYPE_UPLOAD),
            D3D12_HEAP_FLAG_NONE,
            &buffer_desc((RING_PER_FRAME * ctx.frame_count.max(1)) as u64),
            D3D12_RESOURCE_STATE_GENERIC_READ,
            None,
            v,
        )
    })
    .map_err(|e| format!("constant ring: {e}"))?;
    let mut ring_ptr = std::ptr::null_mut();
    unsafe { ring.Map(0, None, Some(&mut ring_ptr)) }.map_err(|e| format!("map ring: {e}"))?;

    let dsv_heap: ID3D12DescriptorHeap = unsafe {
        device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_DSV, NumDescriptors: 1, Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE, NodeMask: 0 })
    }
    .map_err(|e| format!("dsv heap: {e}"))?;

    let flash_vb: ID3D12Resource = try_out_ptr(|v| unsafe {
        device.CreateCommittedResource(
            &heap_props(D3D12_HEAP_TYPE_UPLOAD),
            D3D12_HEAP_FLAG_NONE,
            &buffer_desc((MAX_FLASH_QUADS * 4 * vmdata::VERTEX_SIZE * ctx.frame_count.max(1)) as u64),
            D3D12_RESOURCE_STATE_GENERIC_READ,
            None,
            v,
        )
    })
    .map_err(|e| format!("flash vertex ring: {e}"))?;
    let mut flash_vb_ptr = std::ptr::null_mut();
    unsafe { flash_vb.Map(0, None, Some(&mut flash_vb_ptr)) }.map_err(|e| format!("map flash ring: {e}"))?;
    let quad: Vec<u8> = [0u32, 1, 2, 0, 2, 3].iter().flat_map(|i| i.to_le_bytes()).collect();
    let flash_ib = unsafe { upload_buffer(device, &quad)? };
    let particle_vb: ID3D12Resource = try_out_ptr(|v| unsafe {
        device.CreateCommittedResource(
            &heap_props(D3D12_HEAP_TYPE_UPLOAD),
            D3D12_HEAP_FLAG_NONE,
            &buffer_desc((MAX_PARTICLE_QUADS * 4 * vmdata::VERTEX_SIZE * ctx.frame_count.max(1)) as u64),
            D3D12_RESOURCE_STATE_GENERIC_READ,
            None,
            v,
        )
    })
    .map_err(|e| format!("particle vertex ring: {e}"))?;
    let mut particle_vb_ptr = std::ptr::null_mut();
    unsafe { particle_vb.Map(0, None, Some(&mut particle_vb_ptr)) }.map_err(|e| format!("map particle ring: {e}"))?;

    log(&format!(
        "VIEWMODEL: GPU ready in {:.2} s ({} textures, {} materials, back buffer format {})",
        t0.elapsed().as_secs_f32(),
        textures.len(),
        mat_count,
        ctx.rtv_format.0
    ));
    Ok(Gpu {
        rtv_format: ctx.rtv_format,
        root,
        psos,
        srv_heap,
        srv_inc,
        _textures: textures,
        vms,
        ring,
        ring_ptr: ring_ptr as *mut u8,
        dsv_heap,
        depth: None,
        flash_vb,
        flash_vb_ptr: flash_vb_ptr as *mut u8,
        flash_ib,
        particle_vb,
        particle_vb_ptr: particle_vb_ptr as *mut u8,
        depth_slot,
        depth_gen: 0,
    })
}

/// The diffuse texture of each of a material's descriptor tables: one, or one per digit frame.
fn frame_textures(m: &vmdata::Mat) -> Vec<i32> {
    match &m.kind {
        vmdata::MatKind::Digits { frames, .. } | vmdata::MatKind::CeNumeric { frames, .. } if !frames.is_empty() => frames.clone(),
        _ => vec![m.diffuse],
    }
}

unsafe fn ensure_depth(g: &mut Gpu, device: &ID3D12Device, w: u32, h: u32) -> Result<(), String> {
    if matches!(g.depth, Some((_, dw, dh)) if dw == w && dh == h) {
        return Ok(());
    }
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Alignment: 0,
        Width: w as u64,
        Height: h,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_D32_FLOAT,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
    };
    let clear = D3D12_CLEAR_VALUE {
        Format: DXGI_FORMAT_D32_FLOAT,
        Anonymous: D3D12_CLEAR_VALUE_0 { DepthStencil: D3D12_DEPTH_STENCIL_VALUE { Depth: 1.0, Stencil: 0 } },
    };
    let res: ID3D12Resource = try_out_ptr(|v| unsafe {
        device.CreateCommittedResource(&heap_props(D3D12_HEAP_TYPE_DEFAULT), D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_DEPTH_WRITE, Some(&clear), v)
    })
    .map_err(|e| format!("depth buffer {w}x{h}: {e}"))?;
    unsafe {
        device.CreateDepthStencilView(
            &res,
            Some(&D3D12_DEPTH_STENCIL_VIEW_DESC {
                Format: DXGI_FORMAT_D32_FLOAT,
                ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
                Flags: D3D12_DSV_FLAG_NONE,
                Anonymous: D3D12_DEPTH_STENCIL_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_DSV { MipSlice: 0 } },
            }),
            g.dsv_heap.GetCPUDescriptorHandleForHeapStart(),
        );
    }
    g.depth = Some((res, w, h));
    Ok(())
}

/// The first-person field of view for a game's guns (degrees, horizontal). Halo: Reach drew its
/// first-person models at 78 degrees, the other Halos at 70: at 70 Reach's guns looked about 15%
/// too big (user, 2026-10-31: "sniper rifle halo reach - looks a bit too big"). The fov setting
/// stands for the 70 and Reach's widens with it. Halo 4 drew its guns at 78 too.
fn fp_fov_deg(game: &str) -> f32 {
    let base = settings().fov_deg;
    if game == "reach" || game == "h4" {
        let k = (78f32.to_radians() * 0.5).tan() / (70f32.to_radians() * 0.5).tan();
        2.0 * ((base.to_radians() * 0.5).tan() * k).atan().to_degrees()
    } else {
        base
    }
}

/// The game's depth size over the screen's, (x, y) as f32 bits (set each frame by the pass).
static DEPTH_SCALE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Writes the depth scale into a frame constant buffer (light_col.w, ambient.w).
fn set_depth_scale(cb: &mut [f32]) {
    let v = DEPTH_SCALE.load(Ordering::Relaxed);
    let (sx, sy) = (f32::from_bits((v >> 32) as u32), f32::from_bits(v as u32));
    if sx > 0.0 && sy > 0.0 {
        cb[23] = sx;
        cb[27] = sy;
    }
}

/// Halo first-person space -> clip space, as 4 columns of a row-vector matrix.
fn view_projection(w: u32, h: u32, fov_deg: f32) -> [[f32; 4]; 4] {
    let aspect = w as f32 / h.max(1) as f32;
    let fov = if fov_deg > 0.0 { fov_deg } else { settings().fov_deg };
    let xs = 1.0 / (fov.to_radians() * 0.5).tan();
    let ys = xs * aspect;
    let q = FAR / (FAR - NEAR);
    // Halo (x fwd, y left, z up) -> view (x right, y up, z fwd), then a D3D perspective (depth 0..1).
    let axes: M4 = [[0.0, 0.0, 1.0, 0.0], [-1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
    let proj: M4 = [[xs, 0.0, 0.0, 0.0], [0.0, ys, 0.0, 0.0], [0.0, 0.0, q, 1.0], [0.0, 0.0, -NEAR * q, 0.0]];
    let m = vmdata::mul(&axes, &proj);
    [
        [m[0][0], m[1][0], m[2][0], m[3][0]],
        [m[0][1], m[1][1], m[2][1], m[3][1]],
        [m[0][2], m[1][2], m[2][2], m[3][2]],
        [m[0][3], m[1][3], m[2][3], m[3][3]],
    ]
}

fn pass(ctx: &Dx12PassContext) {
    let _p = crate::prof::span("render");
    crate::depth::new_frame(ctx.width, ctx.height);
    if let Ok(mut g) = RENDER_SIZE.try_lock() {
        *g = (ctx.width, ctx.height);
    }
    let Some(Some(pack)) = PACK.get() else { return };
    let mut frame = if VISIBLE.load(Ordering::Relaxed) { animate(pack) } else { Frame::default() };
    if crate::thirdperson::active() {
        frame.hands.clear();
        frame.flashes.clear();
    }
    let hands = &frame.hands;
    let world = if WORLD_VISIBLE.load(Ordering::Relaxed) { world_draws(pack, ctx.width, ctx.height) } else { None };
    // World effects step every frame (the game doesn't pause), drawn when the world is.
    let now = Instant::now();
    let dt = FX_LAST.lock().ok().map_or(0.0, |mut l| l.replace(now).map_or(0.0, |t| now.duration_since(t).as_secs_f32()));
    let sprites = crate::fx::frame(pack, dt);
    let (strips, glows) = crate::trails::frame(pack, dt);
    let any_fx = !sprites.is_empty() || !strips.is_empty() || !glows.is_empty();
    let fx_cam = if WORLD_VISIBLE.load(Ordering::Relaxed) && any_fx { WORLD.try_lock().ok().and_then(|w| w.cam) } else { None };
    let particles = fx_cam
        .as_ref()
        .map(|cam| {
            let mut q = particle_quads(pack, cam, &sprites);
            if !strips.is_empty() || !glows.is_empty() {
                trail_quads(pack, cam, &strips, &glows, &mut q);
                sort_particles(&mut q);
            }
            q
        })
        .unwrap_or_default();
    if hands.is_empty() && world.is_none() && particles.is_empty() && !(settings().ring && WORLD_VISIBLE.load(Ordering::Relaxed)) {
        return;
    }
    let Ok(mut guard) = GPU.lock() else { return };
    if guard.as_ref().is_some_and(|g| matches!(g, Ok(gpu) if gpu.rtv_format != ctx.rtv_format)) {
        log("VIEWMODEL: back buffer format changed; rebuilding GPU state");
        *guard = None;
    }
    // A failed setup (memory short while the game loads) is tried again every 5 s, 6 times.
    if matches!(guard.as_ref(), Some(Err(_))) && GPU_TRIES.load(Ordering::Relaxed) < 6 {
        let due = GPU_RETRY_AT.lock().ok().and_then(|t| *t).is_some_and(|t| Instant::now() >= t);
        if due {
            *guard = None;
        }
    }
    if guard.is_none() {
        let r = unsafe { create_gpu(ctx, pack) };
        let tries = GPU_TRIES.fetch_add(1, Ordering::Relaxed) + 1;
        match &r {
            Err(e) => {
                log(&format!("VIEWMODEL: GPU setup failed on try {tries} ({e}){}", if tries < 6 { "; trying again in 5 s" } else { "; gun models off" }));
                GPU_FAILED.store(tries >= 6, Ordering::Relaxed);
                if let Ok(mut t) = GPU_RETRY_AT.lock() {
                    *t = Some(Instant::now() + std::time::Duration::from_secs(5));
                }
            }
            Ok(_) => {
                GPU_FAILED.store(false, Ordering::Relaxed);
                GPU_TRIES.store(0, Ordering::Relaxed);
            }
        }
        *guard = Some(r);
    }
    let Some(Ok(g)) = guard.as_mut() else { return };
    let mut sets = Vec::new();
    let ring = if WORLD_VISIBLE.load(Ordering::Relaxed) {
        WORLD.try_lock().ok().and_then(|w| w.cam).and_then(|cam| ring_draw(pack, &cam, ctx.width, ctx.height))
    } else {
        None
    };
    let ring_items: Vec<HandDraw> = ring.as_ref().map(|(d, _)| vec![HandDraw { vm: d.vm, palette: d.palette.clone(), right_arm_only: false, inputs: d.inputs, depth: 2, team: None, glow: None, near_cut: 0.0, camo: false }]).unwrap_or_default();
    if let Some((_, vp)) = &ring {
        sets.push(DrawSet { items: &ring_items, planes: world_planes(), vp: *vp, light_dir: WORLD_LIGHT, ambient: AMBIENT, flashes: &[], particles: &[] });
    }
    let no_items: Vec<HandDraw> = Vec::new();
    match (&world, &fx_cam) {
        (Some((items, vp)), _) => {
            sets.push(DrawSet { items, planes: world_planes(), vp: *vp, light_dir: WORLD_LIGHT, ambient: AMBIENT, flashes: &[], particles: &particles });
        }
        (None, Some(cam)) if !particles.is_empty() => {
            let vp = world_view_projection(cam, ctx.width, ctx.height);
            sets.push(DrawSet { items: &no_items, planes: world_planes(), vp, light_dir: WORLD_LIGHT, ambient: AMBIENT, flashes: &[], particles: &particles });
        }
        _ => {}
    }
    let fp_vp = view_projection(ctx.width, ctx.height, frame.fov_deg);
    if !hands.is_empty() {
        let l = frame.light;
        let ambient = [AMBIENT[0] + l[0], AMBIENT[1] + l[1], AMBIENT[2] + l[2], 0.0];
        sets.push(DrawSet { items: hands, planes: None, vp: fp_vp, light_dir: FP_LIGHT, ambient, flashes: &frame.flashes, particles: &[] });
    }
    if let Err(e) = unsafe { draw(ctx, g, pack, &sets) } {
        log(&format!("VIEWMODEL: draw failed ({e})"));
    }
    if !hands.is_empty() && DRAWN_FRAMES.fetch_add(1, Ordering::Relaxed) == 0 {
        log(&format!("VIEWMODEL: first frame drawn ({}x{}, {} hand(s))", ctx.width, ctx.height, hands.len()));
    }
    if let Some((items, _)) = &world {
        if !WORLD_LOGGED.swap(true, Ordering::Relaxed) {
            log(&format!("VIEWMODEL: world models drawn ({} this frame)", items.len()));
        }
    }
}

static WORLD_LOGGED: AtomicBool = AtomicBool::new(false);
static GPU_TRIES: AtomicU32 = AtomicU32::new(0);
static GPU_RETRY_AT: Mutex<Option<Instant>> = Mutex::new(None);

/// Light from above, a little in front and to the left: in Halo first-person space, and in Elden
/// Ring's world (Y up) for the world models.
const FP_LIGHT: [f32; 4] = [0.35, 0.45, 0.82, 0.0];
const WORLD_LIGHT: [f32; 4] = [0.3, 0.85, 0.42, 0.0];

/// Draws that share a camera: the world models, then the viewmodel over them.
struct DrawSet<'a> {
    items: &'a [HandDraw],
    /// The game camera's near/far planes (for its depth), when the items use it.
    planes: Option<(f32, f32)>,
    vp: [[f32; 4]; 4],
    light_dir: [f32; 4],
    ambient: [f32; 4],
    /// Muzzle flash sprites in this set's space, drawn after its models.
    flashes: &'a [FlashQuad],
    /// World effect sprites (this set must use the world camera), drawn last.
    particles: &'a [ParticleQuad],
}

const AMBIENT: [f32; 4] = [0.34, 0.35, 0.38, 0.0];

unsafe fn draw(ctx: &Dx12PassContext, g: &mut Gpu, pack: &Pack, sets: &[DrawSet]) -> Result<(), String> {
    // (The game's depth copy is shared with depth.rs; see there.)
    unsafe { ensure_depth(g, ctx.device, ctx.width, ctx.height)? };
    let cl = ctx.command_list;
    let dsv = unsafe { g.dsv_heap.GetCPUDescriptorHandleForHeapStart() };
    unsafe {
        cl.OMSetRenderTargets(1, Some(&ctx.rtv), false, Some(&dsv));
        cl.RSSetViewports(&[D3D12_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: ctx.width as f32, Height: ctx.height as f32, MinDepth: 0.0, MaxDepth: 1.0 }]);
        cl.RSSetScissorRects(&[RECT { left: 0, top: 0, right: ctx.width as i32, bottom: ctx.height as i32 }]);
        cl.SetGraphicsRootSignature(&g.root);
        cl.SetDescriptorHeaps(&[Some(g.srv_heap.clone())]);
        cl.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    }
    let ring_base = ctx.frame_index % ctx.frame_count.max(1) * RING_PER_FRAME;
    let gpu_heap = unsafe { g.srv_heap.GetGPUDescriptorHandleForHeapStart() };
    let light_col = [0.66f32, 0.64, 0.6, 0.0];
    let mut slot = 0usize;
    let mut flash_count = 0usize;

    // The game's depth, if a fresh copy exists: refresh its view, bind it (a null view otherwise).
    let depth = crate::depth::fresh_copy();
    let (sx, sy) = depth.as_ref().map_or((1.0, 1.0), |(_, _, _, w, h)| (*w as f32 / ctx.width.max(1) as f32, *h as f32 / ctx.height.max(1) as f32));
    DEPTH_SCALE.store(((sx.to_bits() as u64) << 32) | sy.to_bits() as u64, Ordering::Relaxed);
    if let Some((res, format, generation, _, _)) = &depth {
        if *generation != g.depth_gen {
            unsafe { write_depth_srv(ctx.device, &g.srv_heap, g.srv_inc, g.depth_slot, Some((res, *format))) };
            g.depth_gen = *generation;
        }
    }
    unsafe {
        cl.SetGraphicsRootDescriptorTable(3, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu_heap.ptr + (g.depth_slot * g.srv_inc) as u64 });
    }
    let depth_live = depth.is_some() && g.depth_gen != 0;
    // The flashlight's cone needs the game's depth and camera.
    let flashlight = (depth_live && crate::flashlight::is_on() && !crate::cutscene::playing())
        .then(|| world_planes().zip(crate::combat::camera_snap()))
        .flatten();
    let depth_used = flashlight.is_some()
        || depth_live && sets.iter().any(|s| s.planes.is_some() && (s.items.iter().any(|d| d.depth != 0) || !s.particles.is_empty()));
    if depth_used {
        let (res, _, _, _, _) = depth.as_ref().unwrap();
        let b = [create_barrier(res, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE)];
        unsafe { cl.ResourceBarrier(&b) };
        b.into_iter().for_each(drop_barrier);
    }

    if let Some((planes, cam)) = flashlight {
        let tan_y = (cam.fov * 0.5).tan();
        let tan_x = tan_y * ctx.width as f32 / (ctx.height as f32).max(1.0);
        unsafe { draw_flashlight(ctx, g, ring_base + slot * FRAME_CB_SIZE, gpu_heap, planes, (tan_x, tan_y)) };
        slot += 1;
        crate::flashlight::cone_drawn();
    }
    for set in sets {
        // Each set has its own depth: the viewmodel always draws over the world models.
        unsafe { cl.ClearDepthStencilView(dsv, D3D12_CLEAR_FLAG_DEPTH, 1.0, 0, None) };
        for d in set.items {
            if slot >= RING_SLOTS {
                break;
            }
            // Per-draw constants: view-projection, light, bone palette.
            let off = ring_base + slot * FRAME_CB_SIZE;
            slot += 1;
            let mut cb = vec![0f32; FRAME_CB_SIZE / 4];
            for (c, col) in set.vp.iter().enumerate() {
                cb[c * 4..c * 4 + 4].copy_from_slice(col);
            }
            cb[16..20].copy_from_slice(&set.light_dir);
            cb[20..24].copy_from_slice(&light_col);
            cb[24..28].copy_from_slice(&set.ambient);
            set_depth_scale(&mut cb);
            for (b, m) in d.palette.iter().enumerate().take(MAX_BONES) {
                let o = 28 + b * 12;
                for c in 0..3 {
                    cb[o + c * 4] = m[0][c];
                    cb[o + c * 4 + 1] = m[1][c];
                    cb[o + c * 4 + 2] = m[2][c];
                    cb[o + c * 4 + 3] = m[3][c];
                }
            }
            unsafe {
                std::ptr::copy_nonoverlapping(cb.as_ptr() as *const u8, g.ring_ptr.add(off), FRAME_CB_SIZE);
                cl.SetGraphicsRootConstantBufferView(0, g.ring.GetGPUVirtualAddress() + off as u64);
            }
            // Against the game's depth only when a fresh copy and the camera planes exist; sky-only
            // items (the ring) need it, or they'd cover everything.
            let mode = match (set.planes, depth_live) {
                (Some(p), true) => Some((d.depth, p)),
                _ => None,
            };
            if d.depth == 2 && mode.is_none() {
                continue;
            }
            unsafe { draw_item(cl, g, pack, d, gpu_heap, mode) };
        }
        if !set.flashes.is_empty() && slot < RING_SLOTS {
            unsafe { draw_flashes(ctx, g, set, ring_base + slot * FRAME_CB_SIZE, &mut flash_count, gpu_heap) };
            slot += 1;
        }
        if !set.particles.is_empty() && slot < RING_SLOTS {
            let planes = set.planes.filter(|_| depth_live);
            unsafe { draw_particles(ctx, g, set, ring_base + slot * FRAME_CB_SIZE, gpu_heap, planes) };
            slot += 1;
        }
    }
    if depth_used {
        let (res, _, _, _, _) = depth.as_ref().unwrap();
        let b = [create_barrier(res, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_COPY_DEST)];
        unsafe { cl.ResourceBarrier(&b) };
        b.into_iter().for_each(drop_barrier);
    }
    Ok(())
}

/// Halo CE's flashlight (the cyborg's light, characters\cyborg\flashlight_cyborg): a cone from the
/// eye along the view, on whatever the game drew, against the game's depth (a full-screen quad in
/// the particle buffer's last slot). Setup writes the light's numbers and its gel's rings to
/// flashlight_ce.txt from the player's own CE maps (converter RuntimeCe.Flashlight); without that
/// file, CE's numbers with a plain cone.
struct FlashSpec {
    range: f32,
    cos_full: f32,
    cos_cut: f32,
    color: [f32; 3],
    gel: Option<[f32; GEL_STEPS]>,
}
/// The gel's rings: brightness from the centre out to tan 1 (45 degrees, the cube face's edge).
const GEL_STEPS: usize = 28;
/// Drawn twice: scene x (1 + STRENGTH x light), so it lights surfaces rather than fogging the air,
/// then + FILL x light, so it still shows on what is near black (caves, night).
/// (User, 2026-11-10, at night by Stormveil with 2.0 / 0.10: "maybe a bit brighter but it works".)
const FLASHLIGHT_STRENGTH: f32 = 3.0;
const FLASHLIGHT_FILL: f32 = 0.16;

fn flash_spec() -> &'static FlashSpec {
    static S: OnceLock<FlashSpec> = OnceLock::new();
    S.get_or_init(|| {
        // CE's flashlight_cyborg: radius 6 world units, full strength within 20 degrees, cut off at 45, white.
        let mut s = FlashSpec { range: 6.0 * 3.048, cos_full: 20f32.to_radians().cos(), cos_cut: 45f32.to_radians().cos(), color: [1.0; 3], gel: None };
        let path = std::path::Path::new(&crate::h2data::runtime_dir()).join("flashlight_ce.txt");
        let Ok(text) = std::fs::read_to_string(&path) else {
            log("FLASHLIGHT: no flashlight_ce.txt (Setup builds it with Halo CE's guns): CE's numbers, no gel");
            return s;
        };
        let nums = |v: &str| v.split_whitespace().filter_map(|x| x.parse::<f32>().ok()).collect::<Vec<_>>();
        for line in text.lines().map(str::trim).filter(|l| !l.starts_with('#')) {
            let Some((k, v)) = line.split_once('=') else { continue };
            let n = nums(v);
            match (k.trim(), n.as_slice()) {
                ("range_m", [r, ..]) if *r > 0.0 => s.range = *r,
                ("falloff_deg", [a, ..]) => s.cos_full = a.to_radians().cos(),
                ("cutoff_deg", [a, ..]) => s.cos_cut = a.to_radians().cos(),
                ("color", [r, g, b, ..]) => s.color = [*r, *g, *b],
                ("gel", g) if g.len() == GEL_STEPS => s.gel = Some(std::array::from_fn(|i| g[i])),
                _ => {}
            }
        }
        log(&format!(
            "FLASHLIGHT: Halo CE's light: {:.1} m, full within {:.0} deg, cut off at {:.0} deg, gel {}",
            s.range,
            s.cos_full.acos().to_degrees(),
            s.cos_cut.acos().to_degrees(),
            if s.gel.is_some() { "on" } else { "missing" }
        ));
        s
    })
}

unsafe fn draw_flashlight(ctx: &Dx12PassContext, g: &Gpu, cb_off: usize, gpu_heap: D3D12_GPU_DESCRIPTOR_HANDLE, planes: (f32, f32), tan: (f32, f32)) {
    let cl = ctx.command_list;
    let mut cb = vec![0f32; FRAME_CB_SIZE / 4];
    // (Identity view-projection and bone 0: unused by the flashlight's vertex path.)
    cb[0] = 1.0;
    cb[5] = 1.0;
    cb[10] = 1.0;
    cb[15] = 1.0;
    cb[28] = 1.0;
    cb[33] = 1.0;
    cb[38] = 1.0;
    set_depth_scale(&mut cb);
    let quad_bytes = 4 * vmdata::VERTEX_SIZE;
    let region = ctx.frame_index % ctx.frame_count.max(1) * MAX_PARTICLE_QUADS * quad_bytes;
    let last = MAX_PARTICLE_QUADS - 1;
    // Clip-space corners and their screen uv, in the quad index order (0 1 2, 0 2 3).
    let mut verts = vec![0u8; quad_bytes];
    for (k, (x, y, u, v)) in [(-1.0f32, -1.0f32, 0.0f32, 1.0f32), (-1.0, 1.0, 0.0, 0.0), (1.0, 1.0, 1.0, 0.0), (1.0, -1.0, 1.0, 1.0)].iter().enumerate() {
        let o = k * vmdata::VERTEX_SIZE;
        verts[o..o + 4].copy_from_slice(&x.to_le_bytes());
        verts[o + 4..o + 8].copy_from_slice(&y.to_le_bytes());
        verts[o + 24..o + 28].copy_from_slice(&u.to_le_bytes());
        verts[o + 28..o + 32].copy_from_slice(&v.to_le_bytes());
        verts[o + 36] = 255;
    }
    let spec = flash_spec();
    let (near, far) = planes;
    let consts = |k: f32| -> [u32; 16] {
        let col = spec.color.map(|c| c * k);
        [
            col[0].to_bits(), col[1].to_bits(), col[2].to_bits(), 1_048_576,
            tan.0.to_bits(), tan.1.to_bits(), spec.range.to_bits(), spec.cos_full.to_bits(),
            spec.cos_cut.to_bits(), 0, 0, 0,
            1, near.to_bits(), far.to_bits(), if spec.gel.is_some() { 1f32 } else { 0.0 }.to_bits(),
        ]
    };
    let gel = spec.gel.unwrap_or([1.0; GEL_STEPS]);
    unsafe {
        std::ptr::copy_nonoverlapping(verts.as_ptr(), g.particle_vb_ptr.add(region + last * quad_bytes), quad_bytes);
        std::ptr::copy_nonoverlapping(cb.as_ptr() as *const u8, g.ring_ptr.add(cb_off), FRAME_CB_SIZE);
        cl.SetGraphicsRootConstantBufferView(0, g.ring.GetGPUVirtualAddress() + cb_off as u64);
        cl.IASetIndexBuffer(Some(&D3D12_INDEX_BUFFER_VIEW { BufferLocation: g.flash_ib.GetGPUVirtualAddress(), SizeInBytes: 24, Format: DXGI_FORMAT_R32_UINT }));
        cl.IASetVertexBuffers(
            0,
            Some(&[D3D12_VERTEX_BUFFER_VIEW {
                BufferLocation: g.particle_vb.GetGPUVirtualAddress() + region as u64,
                SizeInBytes: (MAX_PARTICLE_QUADS * quad_bytes) as u32,
                StrideInBytes: vmdata::VERTEX_SIZE as u32,
            }]),
        );
        // (Its shader reads no textures but the depth; any table of the heap serves.)
        cl.SetGraphicsRootDescriptorTable(2, gpu_heap);
        cl.SetGraphicsRoot32BitConstants(1, GEL_STEPS as u32, gel.as_ptr() as *const c_void, 16);
        // Debug (settings file "depthview", checked every 30 frames): draw the depth copy instead.
        static DEPTHVIEW: AtomicBool = AtomicBool::new(false);
        static DEPTHVIEW_CHECK: AtomicU32 = AtomicU32::new(0);
        if DEPTHVIEW_CHECK.fetch_add(1, Ordering::Relaxed) % 30 == 0 {
            DEPTHVIEW.store(std::path::Path::new(&crate::paths::settings("depthview")).exists(), Ordering::Relaxed);
        }
        if DEPTHVIEW.load(Ordering::Relaxed) {
            let mut c = consts(1.0);
            c[9] = 1f32.to_bits();
            cl.SetPipelineState(&g.psos[2]);
            cl.SetGraphicsRoot32BitConstants(1, 16, c.as_ptr() as *const c_void, 0);
            cl.DrawIndexedInstanced(6, 1, 0, (last * 4) as i32, 0);
            return;
        }
        for (pso, k) in [(3, FLASHLIGHT_STRENGTH), (2, FLASHLIGHT_FILL)] {
            let c = consts(k);
            cl.SetPipelineState(&g.psos[pso]);
            cl.SetGraphicsRoot32BitConstants(1, 16, c.as_ptr() as *const c_void, 0);
            cl.DrawIndexedInstanced(6, 1, 0, (last * 4) as i32, 0);
        }
    }
}

/// World effect sprites: smoke alpha-blended back to front, then the additive glow, each hidden
/// behind the game's scenery when its depth is available.
unsafe fn draw_particles(ctx: &Dx12PassContext, g: &Gpu, set: &DrawSet, cb_off: usize, gpu_heap: D3D12_GPU_DESCRIPTOR_HANDLE, planes: Option<(f32, f32)>) {
    let cl = ctx.command_list;
    let mut cb = vec![0f32; FRAME_CB_SIZE / 4];
    for (c, col) in set.vp.iter().enumerate() {
        cb[c * 4..c * 4 + 4].copy_from_slice(col);
    }
    cb[16..20].copy_from_slice(&set.light_dir);
    cb[28] = 1.0;
    cb[33] = 1.0;
    cb[38] = 1.0;
    set_depth_scale(&mut cb);
    let quad_bytes = 4 * vmdata::VERTEX_SIZE;
    let region = ctx.frame_index % ctx.frame_count.max(1) * MAX_PARTICLE_QUADS * quad_bytes;
    let (depth_mode, (near, far)) = match planes {
        Some(p) => (1u32, p),
        None => (0, (0.1, 1000.0)),
    };
    unsafe {
        std::ptr::copy_nonoverlapping(cb.as_ptr() as *const u8, g.ring_ptr.add(cb_off), FRAME_CB_SIZE);
        cl.SetGraphicsRootConstantBufferView(0, g.ring.GetGPUVirtualAddress() + cb_off as u64);
        cl.IASetIndexBuffer(Some(&D3D12_INDEX_BUFFER_VIEW { BufferLocation: g.flash_ib.GetGPUVirtualAddress(), SizeInBytes: 24, Format: DXGI_FORMAT_R32_UINT }));
        cl.IASetVertexBuffers(
            0,
            Some(&[D3D12_VERTEX_BUFFER_VIEW {
                BufferLocation: g.particle_vb.GetGPUVirtualAddress() + region as u64,
                SizeInBytes: (MAX_PARTICLE_QUADS * quad_bytes) as u32,
                StrideInBytes: vmdata::VERTEX_SIZE as u32,
            }]),
        );
    }
    let mut pso: Option<bool> = None;
    for (i, q) in set.particles.iter().enumerate().take(MAX_PARTICLE_QUADS - 1) {
        let Some(&table) = g.vms.get(q.vm).and_then(|v| v.flash_srv.get(q.flash)) else { continue };
        if pso != Some(q.additive) {
            unsafe { cl.SetPipelineState(&g.psos[if q.additive { 2 } else { 1 }]) };
            pso = Some(q.additive);
        }
        unsafe { std::ptr::copy_nonoverlapping(q.verts.as_ptr(), g.particle_vb_ptr.add(region + i * quad_bytes), quad_bytes) };
        let flags: u32 = if q.additive { 8 } else { 1024 };
        let consts: [u32; 16] = [
            q.alpha.to_bits(), 0, 0, flags,
            1f32.to_bits(), 1f32.to_bits(), 1f32.to_bits(), 1f32.to_bits(),
            q.emissive[0].to_bits(), q.emissive[1].to_bits(), q.emissive[2].to_bits(), 1f32.to_bits(),
            depth_mode, near.to_bits(), far.to_bits(), q.soft.to_bits(),
        ];
        unsafe {
            cl.SetGraphicsRoot32BitConstants(1, 16, consts.as_ptr() as *const c_void, 0);
            cl.SetGraphicsRootDescriptorTable(2, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu_heap.ptr + (table * g.srv_inc) as u64 });
            cl.DrawIndexedInstanced(6, 1, 0, (i * 4) as i32, 0);
        }
    }
}

/// Additive flash sprites over the set's models (depth-tested, no depth write).
unsafe fn draw_flashes(ctx: &Dx12PassContext, g: &Gpu, set: &DrawSet, cb_off: usize, used: &mut usize, gpu_heap: D3D12_GPU_DESCRIPTOR_HANDLE) {
    let cl = ctx.command_list;
    // Constants: the set's camera, and bone 0 = identity (the vertices are already in place).
    let mut cb = vec![0f32; FRAME_CB_SIZE / 4];
    for (c, col) in set.vp.iter().enumerate() {
        cb[c * 4..c * 4 + 4].copy_from_slice(col);
    }
    cb[16..20].copy_from_slice(&set.light_dir);
    cb[28] = 1.0;
    cb[33] = 1.0;
    cb[38] = 1.0;
    set_depth_scale(&mut cb);
    let quad_bytes = 4 * vmdata::VERTEX_SIZE;
    let region = ctx.frame_index % ctx.frame_count.max(1) * MAX_FLASH_QUADS * quad_bytes;
    unsafe {
        std::ptr::copy_nonoverlapping(cb.as_ptr() as *const u8, g.ring_ptr.add(cb_off), FRAME_CB_SIZE);
        cl.SetGraphicsRootConstantBufferView(0, g.ring.GetGPUVirtualAddress() + cb_off as u64);
        cl.SetPipelineState(&g.psos[2]);
        cl.IASetIndexBuffer(Some(&D3D12_INDEX_BUFFER_VIEW { BufferLocation: g.flash_ib.GetGPUVirtualAddress(), SizeInBytes: 24, Format: DXGI_FORMAT_R32_UINT }));
        cl.IASetVertexBuffers(
            0,
            Some(&[D3D12_VERTEX_BUFFER_VIEW {
                BufferLocation: g.flash_vb.GetGPUVirtualAddress() + region as u64,
                SizeInBytes: (MAX_FLASH_QUADS * quad_bytes) as u32,
                StrideInBytes: vmdata::VERTEX_SIZE as u32,
            }]),
        );
    }
    for q in set.flashes {
        if *used >= MAX_FLASH_QUADS {
            break;
        }
        let Some(&table) = g.vms.get(q.vm).and_then(|v| v.flash_srv.get(q.flash)) else { continue };
        let i = *used;
        *used += 1;
        unsafe { std::ptr::copy_nonoverlapping(q.verts.as_ptr(), g.flash_vb_ptr.add(region + i * quad_bytes), quad_bytes) };
        let consts: [u32; 16] = [
            1f32.to_bits(), 1f32.to_bits(), 1f32.to_bits(), if q.mono { 8 | 16384 } else { 8 },
            1f32.to_bits(), 1f32.to_bits(), 1f32.to_bits(), 1f32.to_bits(),
            q.emissive[0].to_bits(), q.emissive[1].to_bits(), q.emissive[2].to_bits(), 1f32.to_bits(),
            0, 0, 0, 0,
        ];
        unsafe {
            cl.SetGraphicsRoot32BitConstants(1, 16, consts.as_ptr() as *const c_void, 0);
            cl.SetGraphicsRootDescriptorTable(2, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu_heap.ptr + (table * g.srv_inc) as u64 });
            cl.DrawIndexedInstanced(6, 1, 0, (i * 4) as i32, 0);
        }
    }
}

unsafe fn draw_item(cl: &ID3D12GraphicsCommandList, g: &Gpu, pack: &Pack, d: &HandDraw, gpu_heap: D3D12_GPU_DESCRIPTOR_HANDLE, depth: Option<(u32, (f32, f32))>) {
    let (depth_mode, (near, far)) = depth.unwrap_or((0, (0.1, 1000.0)));
    let v = &pack.vms[d.vm];
    let vg = &g.vms[d.vm];
    unsafe {
        cl.IASetVertexBuffers(0, Some(&[D3D12_VERTEX_BUFFER_VIEW { BufferLocation: vg.vb.GetGPUVirtualAddress(), SizeInBytes: vg.vb_size, StrideInBytes: vmdata::VERTEX_SIZE as u32 }]));
        cl.IASetIndexBuffer(Some(&D3D12_INDEX_BUFFER_VIEW { BufferLocation: vg.ib.GetGPUVirtualAddress(), SizeInBytes: vg.ib_size, Format: DXGI_FORMAT_R32_UINT }));
    }
    // Opaque first, then alpha-blended, then additive glow.
    for pass_kind in 0..3u32 {
        unsafe { cl.SetPipelineState(&g.psos[pass_kind as usize]) };
        for m in &vg.meshes {
            let mat = &v.mats[m.mat];
            // Untextured specials (scope screens) aren't drawn; Halo 4's colour-only materials (the
            // techsuit under Chief's armour: gloves, legs; gen-3 kind, glow off) draw their albedo tint
            // on the white texture: skipped, his hands showed only their armour plates (2026-11-11).
            if mat.diffuse < 0 && !matches!(mat.kind, vmdata::MatKind::Gen3 { mode: 0, .. }) {
                continue;
            }
            // Under Active Camo every surface is drawn in the additive pass (see-through).
            let kind = if d.camo {
                2
            } else {
                match mat.alpha {
                    2 => 1,
                    3 => 2,
                    _ => 0,
                }
            };
            if kind != pass_kind {
                continue;
            }
            if d.right_arm_only && m.arm_side.as_deref() == Some(dual_hidden_side()) {
                continue;
            }
            if hidden_by_test(&mat.name) {
                continue;
            }
            // An invader's Reach Elite: its assassination knives stay sheathed; Halo 3's Spartan:
            // no emblem and no personal decals (both coloured by mask channels the renderer doesn't
            // colour, so drawn as white patches; the decals whitened the upper arms: user, 2026-11-21,
            // "i also saw some of the invaders model was broken").
            if (mat.name.contains("knifeblade") || mat.name == "mc_emblem" || mat.name == "mp_personal_decals") && v.key.starts_with("body:") {
                continue;
            }
            let mut flags = if d.camo { CAMO_FLAG } else { 0u32 };
            let mut table_index = 0usize;
            let (mut c_primary, mut c_secondary, mut c_emissive) = (mat.primary, mat.secondary, mat.emissive);
            if let (Some((p, q)), true) = (d.team, mat.cc >= 0) {
                c_primary = p;
                c_secondary = q;
            }
            let (mut ce0, mut ce1) = ([0.0f32; 4], [0.0f32; 4]);
            let mut g3c = [[0.0f32; 4]; 5];
            let mut surf = [[0.0f32; 4]; 3];
            let mut lay = [0u32; 4];
            match &mat.kind {
                vmdata::MatKind::Digits { frames, .. } | vmdata::MatKind::CeNumeric { frames, .. } => {
                    flags |= 64;
                    let tex = mat.digit_texture(&d.inputs).unwrap_or(mat.diffuse);
                    table_index = frames.iter().position(|f| *f == tex).unwrap_or(0);
                }
                vmdata::MatKind::CeMeter { input, min, max, background } => {
                    flags |= 2048;
                    c_primary = *min;
                    c_secondary = *max;
                    ce0[2] = d.inputs.get(*input as usize).copied().unwrap_or(0.0);
                    ce1[..3].copy_from_slice(background);
                }
                vmdata::MatKind::CeScroll { .. } => {
                    if let Some(o) = mat.uv_offset(&d.inputs) {
                        flags |= 4096;
                        ce0[0] = o[0];
                        ce0[1] = o[1];
                    }
                }
                vmdata::MatKind::Meter { .. } => {
                    if let Some((value, below, above)) = mat.meter_state(&d.inputs) {
                        flags |= 128;
                        c_primary = [below[0], below[1], below[2]];
                        c_secondary = [above[0], above[1], above[2]];
                        c_emissive = [below[3], above[3], value];
                    }
                }
                vmdata::MatKind::Sky { haze } => {
                    flags |= 256;
                    c_primary = [*haze, 0.0, 0.0];
                    c_secondary = SKY_HAZE;
                }
                vmdata::MatKind::Env { perp, parallel, .. } => {
                    flags |= 512;
                    // Halo's "perpendicular" tint is for a view perpendicular to the surface (face-on),
                    // its "parallel" one for grazing views: the Battle Rifle's lens is blue
                    // (perpendicular 0.04 0.09 1.0) with a yellow-green glint at its edge (parallel
                    // 0.76 0.92 0.0). Swapped on 11-06 it turned green (user, 2026-11-07: "the halo 2s
                    // battle rifle scope is green now"); the grey before was the two blended by a
                    // too-soft Fresnel (see the shader: power 5 now).
                    c_primary = *perp;
                    c_secondary = *parallel;
                    // The Needler's needles: a glass shell over the pink crystal. Its reflection is
                    // grey in the tag (0.25) and over Elden Ring's bright sky cube it drew the needles
                    // white (user, 2026-11-08: "halo 3 needler has white needles on the model instead
                    // of pink"): tinted the crystal's pink.
                    if mat.name == "needler_glass" {
                        const PINK: [f32; 3] = [1.0, 0.18, 0.72];
                        for k in 0..3 {
                            c_primary[k] *= PINK[k];
                            c_secondary[k] *= PINK[k];
                        }
                    }
                }
                vmdata::MatKind::Gen3 { mode, .. } => {
                    if let Some(st) = mat.gen3_state(&d.inputs) {
                        flags |= 8192;
                        g3c = [st.glow, st.xform, st.on, st.off, st.albedo];
                        // Energy fields (mode 6: Drop Shield, Regeneration Field): their noise drifts.
                        if *mode == 6 {
                            let t = st_epoch().elapsed().as_secs_f32();
                            g3c[1][2] += (t * 0.031).fract();
                            g3c[1][3] += (t * 0.019).fract();
                        }
                        // Halo 4 glows whose map is offset (the Scattershot's energy bar: its gradient's
                        // lit half sits at u x 0.5 + 1.5; unshifted it drew the dark half: user,
                        // 2026-11-13 "same with scatter shot", no orange glow). Halo 4's only: other
                        // games' mode-4 glows never carry an offset.
                        if *mode == 4 && (v.key.starts_with("h4_") || v.key.starts_with("world:h4_")) && (st.xform[2] != 0.0 || st.xform[3] != 0.0) {
                            flags |= 67108864;
                        }
                    }
                }
                vmdata::MatKind::Normal => {}
            }
            // Halo 4 surface shading (normal map, control map, reflection) on lit materials.
            if let Some(s) = &mat.surface {
                if flags & (64 | 128 | 256 | 512 | 1024 | 2048) == 0 && mat.alpha != 3 {
                    flags |= 4194304;
                    if s.cube >= 0 && mat.illum < 0 {
                        flags |= 8388608;
                    }
                    if mat.normal >= 0 {
                        flags |= 16777216;
                    }
                    if s.control >= 0 {
                        flags |= 33554432;
                    }
                    surf = [
                        [s.spec[0], s.spec[1], s.spec[2], s.power[0]],
                        s.reflect,
                        [s.albedo[0], s.albedo[1], s.albedo[2], s.power[1]],
                    ];
                    for (k, l) in s.layers.iter().enumerate() {
                        let b = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u32;
                        if l.iter().any(|&x| x != 0.0) {
                            lay[k] = b(l[0]) | b(l[1]) << 8 | b(l[2]) << 16 | ((l[3] * 8.0).round().clamp(0.0, 255.0) as u32) << 24;
                        }
                    }
                }
            }
            if mat.cc >= 0 && flags & (64 | 128 | 256 | 512 | 2048) == 0 {
                flags |= 1;
            }
            if mat.illum >= 0 && flags & (64 | 128 | 256 | 2048 | 8192) == 0 {
                flags |= 2;
            }
            if mat.alpha == 1 {
                flags |= 4;
            }
            if mat.alpha == 3 {
                flags |= 8;
            }
            if mat.alpha == 0 {
                flags |= 16;
            }
            if mat.alpha == 2 {
                flags |= 32;
            }
            let mut consts = [0u32; 60];
            let base: [u32; 24] = [
                c_primary[0].to_bits(),
                c_primary[1].to_bits(),
                c_primary[2].to_bits(),
                flags,
                c_secondary[0].to_bits(),
                c_secondary[1].to_bits(),
                c_secondary[2].to_bits(),
                mat.diffuse_tiling[0].to_bits(),
                c_emissive[0].to_bits(),
                c_emissive[1].to_bits(),
                c_emissive[2].to_bits(),
                mat.diffuse_tiling[1].to_bits(),
                depth_mode,
                near.to_bits(),
                far.to_bits(),
                d.glow.map_or(0, |g| {
                    let b = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u32;
                    b(g[0]) | b(g[1]) << 8 | b(g[2]) << 16 | b(g[3] * 0.5) << 24
                }),
                ce0[0].to_bits(),
                ce0[1].to_bits(),
                ce0[2].to_bits(),
                ce0[3].to_bits(),
                ce1[0].to_bits(),
                ce1[1].to_bits(),
                ce1[2].to_bits(),
                if matches!(mat.kind, vmdata::MatKind::CeMeter { .. }) { ce1[3] } else { d.near_cut }.to_bits(),
            ];
            consts[..24].copy_from_slice(&base);
            for (k, v) in g3c.iter().flatten().enumerate() {
                consts[24 + k] = v.to_bits();
            }
            for (k, v) in surf.iter().flatten().enumerate() {
                consts[44 + k] = v.to_bits();
            }
            consts[56..60].copy_from_slice(&lay);
            let tables = &vg.mat_srv[m.mat];
            let table = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu_heap.ptr + (tables[table_index.min(tables.len() - 1)] * g.srv_inc) as u64 };
            unsafe {
                cl.SetGraphicsRoot32BitConstants(1, 60, consts.as_ptr() as *const c_void, 0);
                cl.SetGraphicsRootDescriptorTable(2, table);
                cl.DrawIndexedInstanced(m.index_count, 1, m.start_index, m.base_vertex, 0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hudhook::windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;

    /// One hand posed at a fixed animation frame (bypasses the state machine).
    fn posed(pack: &Pack, key: &str, dual: bool, mirrored: bool, label: &str, frame: f32) -> (HandDraw, Vec<M4>) {
        let vm = pack.find(key).expect(key);
        let v = &pack.vms[vm];
        // "idle+<overlay>": the idle with that overlay on top (Halo 2's leftover sprint overlays).
        let mut pose = v.default_pose();
        if let Some(ov) = label.strip_prefix("idle+") {
            v.anims[v.action(dual, "idle").expect("idle")].apply_base(0.0, &mut pose);
            v.anims[v.overlay(dual, ov).expect(ov)].apply_overlay(frame, 1.0, &mut pose);
        } else {
            v.anims[v.action(dual, label).expect(label)].apply_base(frame, &mut pose);
        }
        // VMTEST_SWAY=<turn>,<pitch radians>,<forward>,<left> for the sway overlays.
        if let Ok(sw) = std::env::var("VMTEST_SWAY") {
            let f: Vec<f32> = sw.split(',').filter_map(|x| x.parse().ok()).collect();
            if f.len() == 4 {
                let sway = Sway { turn: f[0], pitch: f[1], vel_forward: f[2], vel_left: f[3] };
                apply_sway(v, dual, &if mirrored { sway.mirrored() } else { sway }, &mut pose);
            }
        }
        let rounds_env = std::env::var("VMTEST_AMMO").ok().and_then(|x| x.parse::<f32>().ok());
        if let Some(r) = rounds_env {
            apply_ammunition(v, dual, r, &mut pose, None);
        }
        let root = if mirrored { [[1.0, 0.0, 0.0, 0.0], [0.0, -1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]] } else { vmdata::IDENTITY };
        // VMTEST_SPRINT=<k 0..1>: the generated sprint (copied from the Reach gun) at `frame` seconds.
        let root = match std::env::var("VMTEST_SPRINT").ok().and_then(|x| x.parse::<f32>().ok()) {
            Some(k) => {
                let pistol = crate::h2data::weapons().iter().find(|w| w.key == key).is_some_and(|w| w.class == "pistol");
                // VMTEST_SPRINT_SRC=<reach key>: try another Reach gun's sprint.
                let src = match std::env::var("VMTEST_SPRINT_SRC") {
                    Ok(s) => pack.find(&s).expect("VMTEST_SPRINT_SRC not in the pack"),
                    Err(_) => sprint_source(pack, key, pistol).expect("no Reach gun to copy"),
                };
                println!("{key} sprints like {}", pack.vms[src].key);
                let m = sprint_matrix(pack, src, vm, &pose, k, frame, false).expect("sprint matrix");
                vmdata::mul(&m, &root)
            }
            None => root,
        };
        let world = vmdata::world_matrices(v, &pose, &root);
        // VMTEST_AMMO=<rounds loaded>, VMTEST_HEAT=<0..1>, VMTEST_BATTERY=<0..1> for counters and gauges.
        let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<f32>().ok());
        let w = crate::h2data::weapons().iter().find(|w| w.key == key);
        let mag = w.map_or(0, |w| w.mag);
        let rounds = env("VMTEST_AMMO").map_or(mag, |a| a as u32);
        let battery = w.filter(|w| w.uses_battery()).map(|_| env("VMTEST_BATTERY").unwrap_or(1.0));
        let mut inputs = vmdata::gun_inputs(rounds, mag, battery, env("VMTEST_HEAT").unwrap_or(0.0));
        // VMTEST_COMPASS=<0..1> (0.5 = facing north), VMTEST_CHARGE=<0..1> for Halo CE's displays.
        inputs[vmdata::INPUT_COMPASS] = env("VMTEST_COMPASS").unwrap_or(0.5);
        inputs[vmdata::INPUT_CHARGE] = env("VMTEST_CHARGE").unwrap_or(0.0);
        (HandDraw { vm, palette: vmdata::skin_palette(v, &world), right_arm_only: dual || mirrored, inputs, depth: 0, team: None, glow: None, near_cut: 0.0, camo: false }, world)
    }

    /// VMTEST_TERMINAL_LENGTHS=1: the terminal sequences' animations (lengths, and Chief's eyes per
    /// frame: a jump there is a pop in the view).
    #[test]
    fn terminal_anim_lengths() {
        if std::env::var("VMTEST_TERMINAL_LENGTHS").is_err() {
            return;
        }
        let pack = Pack::load(vmdata::path()).expect("pack");
        for key in ["terminal:chief", "terminal:chip"] {
            let Some(vi) = pack.find(key) else { println!("{key}: not in the pack"); continue };
            let v = &pack.vms[vi];
            let mut acts: Vec<_> = v.actions.iter().collect();
            acts.sort();
            for (name, &ai) in acts {
                let a = &v.anims[ai];
                println!("{key} {name}: {} frames, {:.2} s", a.frames, a.duration());
                if key != "terminal:chief" {
                    continue;
                }
                let Some(n) = v.node("b_camera") else { continue };
                let mut prev: Option<[f32; 3]> = None;
                let mut big = Vec::new();
                for f in 0..a.frames {
                    let mut pose = v.default_pose();
                    a.apply_base(f as f32, &mut pose);
                    let w = vmdata::world_matrices(v, &pose, &vmdata::IDENTITY);
                    let p = [w[n][3][0], w[n][3][1], w[n][3][2]];
                    if let Some(q) = prev {
                        let d = ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt();
                        if d > 0.03 {
                            big.push(format!("{f}:{d:.3}"));
                        }
                    }
                    prev = Some(p);
                }
                println!("   eye jumps > 0.03 wu/frame: {}", if big.is_empty() { "none".into() } else { big.join(" ") });
            }
        }
    }

    /// The real D3D12 pass, offscreen on this machine's GPU: VMTEST_OUT=<file.rgba> (1280x720 RGBA8),
    /// VMTEST=<key>:<label>:<frame>[:dual] (default battle_rifle:idle:0).
    #[test]
    fn render_viewmodel_offscreen() {
        let Ok(out) = std::env::var("VMTEST_OUT") else { return };
        let spec = std::env::var("VMTEST").unwrap_or_else(|_| "battle_rifle:idle:0".into());
        let parts: Vec<&str> = spec.split(':').collect();
        // The game's first-person field of view (Reach's guns: 78-degree look).
        let test_fov = fp_fov_deg(if parts[0].starts_with("reach_") { "reach" } else { "" });
        let pack = Pack::load(vmdata::path()).expect("pack");
        let dual = parts.get(3) == Some(&"dual");
        // VMTEST_WORLD=<world model key>: that model on a floor 1 m below a test camera, 1.5 m ahead.
        let world_key = std::env::var("VMTEST_WORLD").ok();
        // VMTEST_LEGS=<pitch degrees down>: Chief's legs seen from his own camera.
        let legs_pitch = std::env::var("VMTEST_LEGS").ok().and_then(|v| v.parse::<f32>().ok());
        let mut draws = Vec::new();
        // VMTEST_FLASH=<seconds>: the gun's muzzle flash that long after the shot.
        let mut flashes = Vec::new();
        let now = Instant::now();
        // VMTEST_RING=<pitch degrees up>: the Halo ring over a fake scene depth (sky above row
        // VMTEST_HORIZON, default 400, terrain below).
        let ring_pitch = std::env::var("VMTEST_RING").ok().and_then(|v| v.parse::<f32>().ok());
        let ring_cam = ring_pitch.map(|deg| {
            let p = deg.to_radians();
            let az = settings().ring_azimuth.to_radians();
            let fwd = [az.sin() * p.cos(), p.sin(), az.cos() * p.cos()];
            let right = v_norm(v_cross([0.0, 1.0, 0.0], fwd)).unwrap();
            let up = v_cross(fwd, right);
            crate::combat::CamSnap { eye: [0.0; 3], feet: [0.0, -1.6, 0.0], near: 0.1, far: 1000.0, right, up, fwd, fov: 1.0 }
        });
        if let Some(cam) = &ring_cam {
            let (d, _) = ring_draw(&pack, cam, 1280, 720).expect("ring");
            draws.push(d);
        }
        // VMTEST_SKY=<key>[:<material filter>]: a sky model from its centre, aimed at the filtered meshes.
        let sky_spec = std::env::var("VMTEST_SKY").ok();
        let mut sky_cam: Option<crate::combat::CamSnap> = None;
        let mut sky_only: Option<String> = None;
        if let Some(spec) = &sky_spec {
            let (key, filt) = match spec.rsplit_once('@') { Some((k, f)) => (k.to_string(), Some(f.to_string())), None => (spec.clone(), None) };
            let vi = pack.find(&key).expect("sky model");
            let v = &pack.vms[vi];
            // Aim at the centroid of the chosen meshes (Halo space: x fwd, y left, z up).
            let mut c = [0.0f64; 3];
            let mut n = 0.0f64;
            for m in v.meshes.iter().filter(|m| filt.as_ref().map_or(true, |f| m.name.contains(f.as_str()))) {
                for ch in m.vertices.chunks_exact(vmdata::VERTEX_SIZE) {
                    for k in 0..3 {
                        c[k] += f32::from_le_bytes(ch[k * 4..k * 4 + 4].try_into().unwrap()) as f64;
                    }
                    n += 1.0;
                }
            }
            let c = [(c[0] / n) as f32, (c[1] / n) as f32, (c[2] / n) as f32];
            println!("sky {key}: {n} vertices in the chosen meshes, centroid {c:?} wu");
            // Halo -> world used by placement(): x -> d, y -> left, z -> up; with d = +Z, left = -X.
            let dir = [-c[1], c[2], c[0]];
            let l = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
            let fwd = [dir[0] / l, dir[1] / l, dir[2] / l];
            let right = v_norm(v_cross([0.0, 1.0, 0.0], fwd)).unwrap_or([1.0, 0.0, 0.0]);
            let up = v_cross(fwd, right);
            sky_cam = Some(crate::combat::CamSnap { eye: [0.0; 3], feet: [0.0, -1.6, 0.0], near: 0.1, far: 1000.0, right, up, fwd, fov: 1.3 });
            sky_only = filt;
            let m = placement(&vmdata::IDENTITY, [0.0, 0.0, 1.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0; 3]);
            // Scale the model so its farthest vertex sits within the world far plane.
            let (lo, hi) = model_bounds(v);
            let ext = (0..3).map(|k| lo[k].abs().max(hi[k].abs())).fold(0.0f32, f32::max) * METRES_PER_WU;
            let k = (500.0 / ext.max(1e-3)).min(1.0e6);
            let mut ms = m;
            for r in 0..3 {
                for c in 0..3 {
                    ms[r][c] *= k;
                }
            }
            println!("sky {key}: extent {ext:.1} m, drawn x{k:.2}");
            draws.push(HandDraw { vm: vi, palette: vec![ms; v.nodes.len().max(1)], right_arm_only: false, inputs: [0.0; vmdata::INPUT_COUNT], depth: 0, team: None, glow: None, near_cut: 0.0, camo: false });
        }
        // VMTEST_FX=<effect key>:<seconds>: that effect 6 m ahead of the camera, that long after it went off.
        let fx_spec = std::env::var("VMTEST_FX").ok();
        let mut fx_quads = Vec::new();
        if let Some(spec) = &fx_spec {
            let (key, secs) = spec.rsplit_once(':').map(|(k, t)| (k.to_string(), t.parse::<f32>().unwrap_or(0.1))).unwrap_or((spec.clone(), 0.1));
            assert!(pack.find(&key).is_some(), "no effect {key}");
            // Glows and trails loop on a held object, 1.5 m ahead; explosions go off 6 m ahead.
            let looping = key.contains("armed") || key.contains("trail");
            // The camera sits away from the origin, as in the game (positions must be made eye-relative).
            let eye = [37.0, 4.0, -12.0];
            let rel = if looping { [0.0, -0.3, 1.5] } else { [0.0, -1.0, 6.0] };
            let pos = v_add(eye, rel);
            let id = if looping { Some(crate::fx::attach(&key, pos, true)) } else { crate::fx::spawn(&key, pos, [0.0, 1.0, 0.0]); None };
            let mut t = 0.0;
            let mut sprites = crate::fx::frame(&pack, 0.0);
            while t + 1e-4 < secs {
                let step = (secs - t).min(1.0 / 60.0);
                if let Some(id) = id {
                    crate::fx::move_to(id, pos);
                }
                sprites = crate::fx::frame(&pack, step);
                t += step;
            }
            let cam = crate::combat::CamSnap { eye, feet: v_add(eye, [0.0, -1.6, 0.0]), near: 0.1, far: 1000.0, right: [1.0, 0.0, 0.0], up: [0.0, 1.0, 0.0], fwd: [0.0, 0.0, 1.0], fov: 0.9 };
            fx_quads = particle_quads(&pack, &cam, &sprites);
            let additive = fx_quads.iter().filter(|q| q.additive).count();
            println!("{key} at {secs:.2} s: {} sprites ({additive} additive, {} blended)", fx_quads.len(), fx_quads.len() - additive);
        }
        // VMTEST_PFX=<projectile>:<speed m/s>:<seconds>:<side|away|tracer>: a projectile's contrails and
        // light volumes (trails.rs). side: it crosses the view left to right 8 m ahead; away: fired from
        // the camera; tracer: a hitscan shot's visual from near the gun to 60 m ahead.
        let pfx_spec = std::env::var("VMTEST_PFX").ok();
        if let Some(spec) = &pfx_spec {
            let p: Vec<&str> = spec.split(':').collect();
            let proj = p[0];
            let speed: f32 = p.get(1).and_then(|x| x.parse().ok()).unwrap_or(40.0);
            let secs: f32 = p.get(2).and_then(|x| x.parse().ok()).unwrap_or(0.2);
            let mode = p.get(3).copied().unwrap_or("side");
            assert!(crate::trails::has_visuals(&pack, proj), "no pfx:{proj}");
            let eye = [37.0, 4.0, -12.0];
            let cam = crate::combat::CamSnap { eye, feet: v_add(eye, [0.0, -1.6, 0.0]), near: 0.1, far: 1000.0, right: [1.0, 0.0, 0.0], up: [0.0, 1.0, 0.0], fwd: [0.0, 0.0, 1.0], fov: 0.9 };
            let step = 1.0 / 60.0;
            let mut out = (Vec::new(), Vec::new());
            if mode == "tracer" {
                crate::trails::tracer(proj, v_add(eye, [0.12, -0.12, 0.6]), v_add(eye, [0.0, 0.0, 60.0]), speed);
                let mut t = 0.0;
                while t < secs {
                    out = crate::trails::frame(&pack, step);
                    t += step;
                }
            } else {
                let (start, dir) = if mode == "away" { ([0.0, -0.05, 0.5], [0.0, 0.0, 1.0]) } else { ([-6.0, 0.0, 8.0], [1.0, 0.0, 0.0]) };
                let id = crate::trails::new_id();
                let vel = v_scale(dir, speed);
                let mut pos = v_add(eye, start);
                let mut t = 0.0;
                while t < secs {
                    crate::trails::bolt(id, proj, pos, vel);
                    out = crate::trails::frame(&pack, step);
                    pos = v_add(pos, v_scale(vel, step));
                    t += step;
                }
            }
            let (strips, glows) = out;
            trail_quads(&pack, &cam, &strips, &glows, &mut fx_quads);
            sort_particles(&mut fx_quads);
            println!("pfx:{proj} {mode} at {secs:.2} s: {} contrails ({} points), {} light volumes, {} quads",
                strips.len(), strips.iter().map(|s| s.points.len()).sum::<usize>(), glows.len(), fx_quads.len());
        }
        // VMTEST_HOG=<side|back|front>:<turn rad/s>:<seconds since getting in>: the Warthog with Chief
        // at the wheel, 7 m from the camera.
        let hog_spec = std::env::var("VMTEST_HOG").ok();
        if let Some(spec) = &hog_spec {
            let p: Vec<&str> = spec.split(':').collect();
            let fwd = match p.first().copied().unwrap_or("side") {
                "back" => [0.0, 0.0, 1.0],
                "front" => [0.0, 0.0, -1.0],
                _ => [1.0, 0.0, 0.0],
            };
            let turn = p.get(1).and_then(|x| x.parse().ok()).unwrap_or(0.0);
            let since = p.get(2).and_then(|x| x.parse().ok()).unwrap_or(5.0);
            let kind = crate::warthog::KINDS.iter().copied().find(|k| spec.contains(k.name())).unwrap_or(crate::warthog::Kind::Warthog);
            let dist = std::env::var("VMTEST_HOG_DIST").ok().and_then(|v| v.parse::<f32>().ok()).unwrap_or(7.0);
            let snap = crate::warthog::Snap { pos: [0.0, -1.7, dist], fwd, pitch: 0.0, roll: 0.0, speed: 0.0, turn, distance: 0.0, since_mount: since, kind, trick: None };
            let hand = if v_dot(v_cross([0.0, 1.0, 0.0], [0.0, 0.0, 1.0]), [1.0, 0.0, 0.0]) >= 0.0 { 1.0 } else { -1.0 };
            let ds = hog_draws(&pack, [0.0; 3], hand, &snap);
            println!("warthog draws: {}", ds.len());
            draws.extend(ds);
        }
        // VMTEST_TERMINAL=<seconds>: the Cortana terminal sequence (terminal.rs) at that time.
        if let Some(t) = std::env::var("VMTEST_TERMINAL").ok().and_then(|t| t.parse::<f32>().ok()) {
            let mut ds = terminal_draw(&pack, [0.0; 3], 1.0, &crate::terminal::test_view(t), true);
            // VMTEST_TERMINAL_FP=1: drawn again around his eyes (the renderer's world is camera-relative).
            if std::env::var("VMTEST_TERMINAL_FP").is_ok() {
                if let Some((e, f, _)) = crate::terminal::test_head() {
                    let back = std::env::var("VMTEST_TERMINAL_BACK").ok().and_then(|b| b.parse::<f32>().ok()).unwrap_or(0.0);
                    ds = terminal_draw(&pack, [e[0] - f[0] * back, e[1] - f[1] * back, e[2] - f[2] * back], 1.0, &crate::terminal::test_view(t), true);
                }
            }
            println!("terminal draws: {}", ds.len());
            draws.extend(ds);
        }
        // VMTEST_SYNC=<action>:<seconds>: Noble Six's side of an assassination (sync.rs), the pair
        // facing left 3 m ahead (e.g. sync:any:svs_ground_close_backstab_attacker:0.9).
        let sync_spec = std::env::var("VMTEST_SYNC").ok();
        if let Some(spec) = &sync_spec {
            let (anim, t) = spec.rsplit_once(':').expect("action:seconds");
            let anim: &'static str = Box::leak(anim.to_string().into_boxed_str());
            let hand = if v_dot(v_cross([0.0, 1.0, 0.0], [0.0, 0.0, 1.0]), [1.0, 0.0, 0.0]) >= 0.0 { 1.0 } else { -1.0 };
            let ds = sync_draw(&pack, [0.0; 3], hand, &crate::sync::test_view(anim, t.parse().expect("seconds")));
            println!("sync draws: {}", ds.len());
            draws.extend(ds);
        }
        // VMTEST_ACTOR=<body key>:<speed m/s>:<seconds>: an invader's Spartan or Elite (invaders.rs),
        // 4 m ahead, facing left.
        if let Ok(spec) = std::env::var("VMTEST_ACTOR") {
            let mut it = spec.split(':');
            let key = format!("{}:{}", it.next().unwrap_or("body"), it.next().unwrap_or("h3_actor"));
            let speed = it.next().and_then(|x| x.parse::<f32>().ok()).unwrap_or(0.0);
            let t = it.next().and_then(|x| x.parse::<f32>().ok()).unwrap_or(0.5);
            let gun_key = it.next().map(str::to_string);
            let hand = if v_dot(v_cross([0.0, 1.0, 0.0], [0.0, 0.0, 1.0]), [1.0, 0.0, 0.0]) >= 0.0 { 1.0 } else { -1.0 };
            // VMTEST_ACTOR_YAW=<degrees>: 180 faces left (default), 270 faces the camera.
            let yaw = std::env::var("VMTEST_ACTOR_YAW").ok().and_then(|x| x.parse::<f32>().ok()).unwrap_or(180.0).to_radians();
            let a = crate::invaders::ActorView {
                handle: unsafe { std::mem::zeroed() },
                kind: if std::env::var("VMTEST_ACTOR_ALLY").is_ok() { crate::invaders::Kind::Ally } else { crate::invaders::Kind::Invader },
                feet: [0.0, -1.55, 4.0],
                yaw,
                speed,
                t,
                pick: 0,
                flare: std::env::var("VMTEST_ACTOR_FLARE").ok().and_then(|x| x.parse().ok()).unwrap_or(0.0),
                vel: [0.0, 0.0, -speed],
                held: None,
                gait: if speed > 0.8 { crate::invaders::GAIT_FRONT } else { crate::invaders::GAIT_IDLE },
                crouch: std::env::var("VMTEST_ACTOR_CROUCH").is_ok(),
                dead: std::env::var("VMTEST_ACTOR_DEAD").ok().and_then(|x| x.parse().ok()),
            };
            match pack.find(&key) {
                Some(vi) => {
                    let v = &pack.vms[vi];
                    println!("actor {key}: {} meshes, actions {:?}", v.meshes.len(), v.actions.keys().take(8).collect::<Vec<_>>());
                    let gun = match &gun_key {
                        Some(k) => weapon_index(k),
                        None => actor_gun(&pack, &a, vi),
                    };
                    println!("actor gun: {:?}", gun.map(|g| crate::weapons::def(g).key.clone()));
                    println!("actor markers: {:?}", v.markers.iter().map(|m| m.name.as_str()).filter(|n| n.contains("hand")).collect::<Vec<_>>());
                    println!("actor materials: {:?}", v.meshes.iter().map(|m| v.mats[m.mat].name.as_str()).collect::<std::collections::BTreeSet<_>>());
                    draws.extend(actor_draw_body(&pack, [0.0; 3], hand, &a, vi, gun));
                }
                None => println!("actor {key}: not in the pack"),
            }
        }
        // VMTEST_TP=<weapon key>[:<pitch degrees up>[:<seconds since the last shot>]]: Chief carrying a
        // third-person weapon, from Halo 3's support camera (level offset 0.69 wu behind, 0.175 right).
        let tp_spec = std::env::var("VMTEST_TP").ok();
        let tp_cam = tp_spec.as_ref().map(|spec| {
            let p = spec.split(':').nth(1).and_then(|x| x.parse::<f32>().ok()).unwrap_or(0.0).to_radians();
            let k = 1.55 / chief_camera_wu();
            let (fwd, up) = ([0.0, p.sin(), p.cos()], [0.0, p.cos(), -p.sin()]);
            // Camera = head + (forward -0.692, left -0.175, up -0.051) wu; left is -X here.
            // Level: camera = head + right 0.175k - up 0.051k - forward 0.692k, so the head is here.
            let head = [-0.175 * k, 0.051 * k, 0.692 * k];
            crate::combat::CamSnap { eye: [0.0; 3], feet: [head[0], head[1] - 1.55, head[2]], near: 0.1, far: 1000.0, right: [1.0, 0.0, 0.0], up, fwd, fov: 1.1 }
        });
        let legs_cam = legs_pitch.map(|deg| {
            let p = deg.to_radians();
            crate::combat::CamSnap { eye: [0.0; 3], feet: [0.0, -1.55, 0.0], near: 0.1, far: 1000.0, right: [1.0, 0.0, 0.0], up: [0.0, p.cos(), p.sin()], fwd: [0.0, -p.sin(), p.cos()], fov: 1.1 }
        });
        let term_spec = std::env::var("VMTEST_TERMINAL").ok();
        if sky_cam.is_some() || ring_cam.is_some() || fx_spec.is_some() || pfx_spec.is_some() || hog_spec.is_some() || sync_spec.is_some() || term_spec.is_some() || std::env::var("VMTEST_ACTOR").is_ok() {
        } else if let (Some(cam), Some(spec)) = (&tp_cam, &tp_spec) {
            let key = spec.split(':').next().unwrap_or("h3_machinegun_turret");
            let w = crate::weapons::defs().iter().find(|w| w.key == key).expect("weapon in weapons_<game>.txt");
            let own = format!("body:{}_tp", w.game);
            let body = if pack.find(&own).is_some() { own } else { "body:h3_tp".to_string() };
            let carry = Carry { body: &body, class: &w.class, typ: if w.anim_type.is_empty() { "any" } else { &w.anim_type }, weapon: &w.key, speed: 0.6 };
            if let Some(t) = spec.split(':').nth(2).and_then(|x| x.parse::<f32>().ok()) {
                crate::thirdperson::test_fired(t);
            }
            // VMTEST_TP_SIDE=1: Chief faces right, 3.5 m ahead of the (unchanged) test camera.
            let side = std::env::var("VMTEST_TP_SIDE").is_ok();
            let body_cam = if side {
                crate::combat::CamSnap { feet: [0.0, -1.55, 3.5], right: [0.0, 0.0, -1.0], up: [0.0, 1.0, 0.0], fwd: [1.0, 0.0, 0.0], ..*cam }
            } else {
                *cam
            };
            let ds = body_draw(&pack, &body_cam, 1.0, Some(&carry)).expect("third person body");
            println!("third person draws: {} (body {body}, class {}, type {})", ds.len(), carry.class, carry.typ);
            draws.extend(ds);
        } else if let Some(cam) = &legs_cam {
            match legs_draw(&pack, cam, 1.0) {
                Some(d) => draws.push(d),
                None => println!("legs: none drawn"),
            }
        } else if let Some(key) = &world_key {
            let vi = pack.find(key).expect("world model");
            let v = &pack.vms[vi];
            let (lo, hi) = model_bounds(v);
            println!("world model {key}: bounds {lo:.3?}..{hi:.3?} wu = {:.2} x {:.2} x {:.2} m", (hi[0] - lo[0]) * METRES_PER_WU, (hi[1] - lo[1]) * METRES_PER_WU, (hi[2] - lo[2]) * METRES_PER_WU);
            let weapon = key.starts_with("world:") && !key.contains("grenade") && !key.contains("terminal");
            let roll: M4 = [[1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, -1.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
            let (local, lift) = if weapon { (roll, -lo[1]) } else if key.starts_with("world:") { (vmdata::IDENTITY, -lo[2]) } else { (vmdata::IDENTITY, 0.0) };
            // VMTEST_WORLD_AT=<metres ahead>:<yaw degrees>: placed further away and turned.
            let at = std::env::var("VMTEST_WORLD_AT").ok();
            let (dist, yaw) = at.as_deref().and_then(|a| a.split_once(':')).map_or((1.4, None), |(d, y)| (d.parse().unwrap_or(1.4), y.parse::<f32>().ok()));
            let dir = yaw.map_or([1.0, 0.0, 0.4], |y: f32| [y.to_radians().cos(), 0.0, y.to_radians().sin()]);
            let (d, left, up) = frame_for(dir, 1.0).unwrap();
            let m = placement(&local, d, left, up, [0.0, if yaw.is_some() { -1.55 } else { -0.45 } + lift * METRES_PER_WU, dist]);
            let inputs = vmdata::gun_inputs(25, 36, None, 0.0);
            draws.push(HandDraw { vm: vi, palette: vec![m; v.nodes.len().max(1)], right_arm_only: false, inputs, depth: 0, team: None, glow: None, near_cut: 0.0, camo: false });
        } else {
            let mut hands = vec![posed(&pack, parts[0], dual, false, parts[1], parts[2].parse().unwrap())];
            if dual {
                hands.push(posed(&pack, parts[0], true, true, parts[1], parts[2].parse().unwrap()));
            }
            for (d, world) in hands {
                if let Some(age) = std::env::var("VMTEST_FLASH").ok().and_then(|a| a.parse::<f32>().ok()) {
                    let mut parts_now = new_particles(&pack, d.vm, now);
                    for p in &mut parts_now {
                        p.start = now - std::time::Duration::from_secs_f32(age);
                    }
                    flash_quads(&pack, d.vm, &world, &parts_now, now, &mut flashes);
                }
                draws.push(d);
            }
        }
        let (w, h) = (1280u32, 720u32);
        unsafe {
            let device: ID3D12Device = try_out_ptr(|v| D3D12CreateDevice(None::<&hudhook::windows::core::IUnknown>, D3D_FEATURE_LEVEL_11_0, v)).expect("device");
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).expect("queue");
            let fmt = DXGI_FORMAT_R8G8B8A8_UNORM;
            let rt_desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Alignment: 0,
                Width: w as u64,
                Height: h,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: fmt,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
                Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            };
            let rt: ID3D12Resource = try_out_ptr(|v| device.CreateCommittedResource(&heap_props(D3D12_HEAP_TYPE_DEFAULT), D3D12_HEAP_FLAG_NONE, &rt_desc, D3D12_RESOURCE_STATE_RENDER_TARGET, None, v)).expect("rt");
            let rtv_heap: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 1, ..Default::default() }).expect("rtv heap");
            let rtv = rtv_heap.GetCPUDescriptorHandleForHeapStart();
            device.CreateRenderTargetView(&rt, None, rtv);
            let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("alloc");
            let cl: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None::<&ID3D12PipelineState>).expect("cl");
            cl.ClearRenderTargetView(rtv, &[0.23, 0.25, 0.28, 1.0], None);
            let ctx = Dx12PassContext { device: &device, command_queue: &queue, command_list: &cl, render_target: &rt, rtv, rtv_format: fmt, width: w, height: h, frame_index: 0, frame_count: 3 };
            let mut g = create_gpu(&ctx, &pack).expect("gpu");
            let cam = crate::combat::CamSnap { eye: [0.0; 3], feet: [0.0, -1.6, 0.0], near: 0.1, far: 1000.0, right: [1.0, 0.0, 0.0], up: [0.0, 1.0, 0.0], fwd: [0.0, 0.0, 1.0], fov: 0.9 };
            let _ = &sky_only;
            if ring_cam.is_some() {
                // A fake scene depth: 0 (sky) above the horizon row, terrain 47 m away below it.
                let horizon: usize = std::env::var("VMTEST_HORIZON").ok().and_then(|v| v.parse().ok()).unwrap_or(400);
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Alignment: 0,
                    Width: w as u64,
                    Height: h,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: DXGI_FORMAT_R32_TYPELESS,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
                    Flags: D3D12_RESOURCE_FLAG_NONE,
                };
                let tex: ID3D12Resource = try_out_ptr(|v| device.CreateCommittedResource(&heap_props(D3D12_HEAP_TYPE_DEFAULT), D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, v)).expect("depth tex");
                let mut fp = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
                let mut total = 0u64;
                device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut fp), None, None, Some(&mut total));
                let mut data = vec![0u8; total as usize];
                for y in 0..h as usize {
                    let v = if y < horizon { 0.0f32 } else { 0.002f32 };
                    for x in 0..w as usize {
                        let o = y * fp.Footprint.RowPitch as usize + x * 4;
                        data[o..o + 4].copy_from_slice(&v.to_le_bytes());
                    }
                }
                let up = upload_buffer(&device, &data).expect("upload");
                let dst = D3D12_TEXTURE_COPY_LOCATION { pResource: ManuallyDrop::new(Some(tex.clone())), Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 } };
                let src = D3D12_TEXTURE_COPY_LOCATION { pResource: ManuallyDrop::new(Some(up.clone())), Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: fp } };
                cl.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
                let _ = ManuallyDrop::into_inner(dst.pResource);
                let _ = ManuallyDrop::into_inner(src.pResource);
                crate::depth::new_frame(w, h);
                crate::depth::set_test_copy(tex, DXGI_FORMAT_R32_TYPELESS, w, h);
                std::mem::forget(up);
            }
            let set = if let Some(rc) = &ring_cam {
                DrawSet { items: &draws, planes: Some((0.1, 1000.0)), vp: view_projection_planes(rc, w, h, RING_NEAR, RING_FAR), light_dir: WORLD_LIGHT, ambient: AMBIENT, flashes: &[], particles: &[] }
            } else if let Some(sc) = &sky_cam {
                DrawSet { items: &draws, planes: None, vp: world_view_projection(sc, w, h), light_dir: WORLD_LIGHT, ambient: AMBIENT, flashes: &[], particles: &[] }
            } else if let Some(lc) = &legs_cam {
                DrawSet { items: &draws, planes: None, vp: world_view_projection(lc, w, h), light_dir: WORLD_LIGHT, ambient: AMBIENT, flashes: &[], particles: &[] }
            } else if let Some(tc) = &tp_cam {
                DrawSet { items: &draws, planes: None, vp: world_view_projection(tc, w, h), light_dir: WORLD_LIGHT, ambient: AMBIENT, flashes: &[], particles: &[] }
            } else if world_key.is_some() {
                DrawSet { items: &draws, planes: None, vp: world_view_projection(&cam, w, h), light_dir: WORLD_LIGHT, ambient: AMBIENT, flashes: &[], particles: &[] }
            } else if term_spec.is_some() && std::env::var("VMTEST_TERMINAL_FP").is_ok() {
                // From Chief's eyes, as the sequence camera puts it.
                // The view of the first pass's eyes (the draws are already around them;
                // VMTEST_TERMINAL_BACK=<m> moves it that far behind).
                let (e, _, _) = crate::terminal::test_head().expect("head");
                let tv = crate::terminal::test_view(std::env::var("VMTEST_TERMINAL").unwrap().parse().unwrap());
                let f = crate::terminal::gaze(&tv, e);
                let r0 = v_cross([0.0, 1.0, 0.0], f);
                let u = v_cross(f, [r0[0], r0[1], r0[2]]);
                let ul = v_dot(u, u).sqrt().max(1e-6);
                let u = [u[0] / ul, u[1] / ul, u[2] / ul];
                println!("terminal camera: eye {e:.2?} looking {f:.2?}");
                let r = v_cross(u, f);
                let rl = v_dot(r, r).sqrt().max(1e-6);
                let eyes = crate::combat::CamSnap { eye: e, feet: [e[0], e[1] - 1.55, e[2]], near: 0.05, far: 1000.0, right: [r[0] / rl, r[1] / rl, r[2] / rl], up: u, fwd: f, fov: 1.1 };
                DrawSet { items: &draws, planes: None, vp: world_view_projection(&eyes, w, h), light_dir: WORLD_LIGHT, ambient: AMBIENT, flashes: &[], particles: &[] }
            } else if fx_spec.is_some() || pfx_spec.is_some() || hog_spec.is_some() || sync_spec.is_some() || term_spec.is_some() || std::env::var("VMTEST_ACTOR").is_ok() {
                DrawSet { items: &draws, planes: None, vp: world_view_projection(&cam, w, h), light_dir: WORLD_LIGHT, ambient: AMBIENT, flashes: &[], particles: &fx_quads }
            } else {
                DrawSet { items: &draws, planes: None, vp: view_projection(w, h, test_fov), light_dir: FP_LIGHT, ambient: AMBIENT, flashes: &flashes, particles: &[] }
            };
            draw(&ctx, &mut g, &pack, &[set]).expect("draw");

            // Read back.
            let mut fp = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let mut total = 0u64;
            device.GetCopyableFootprints(&rt_desc, 0, 1, 0, Some(&mut fp), None, None, Some(&mut total));
            let rb: ID3D12Resource = try_out_ptr(|v| device.CreateCommittedResource(&heap_props(D3D12_HEAP_TYPE_READBACK), D3D12_HEAP_FLAG_NONE, &buffer_desc(total), D3D12_RESOURCE_STATE_COPY_DEST, None, v)).expect("readback");
            let b = [create_barrier(&rt, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_SOURCE)];
            cl.ResourceBarrier(&b);
            b.into_iter().for_each(drop_barrier);
            let dst = D3D12_TEXTURE_COPY_LOCATION { pResource: ManuallyDrop::new(Some(rb.clone())), Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: fp } };
            let src = D3D12_TEXTURE_COPY_LOCATION { pResource: ManuallyDrop::new(Some(rt.clone())), Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 } };
            cl.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
            let _ = ManuallyDrop::into_inner(dst.pResource);
            let _ = ManuallyDrop::into_inner(src.pResource);
            cl.Close().unwrap();
            queue.ExecuteCommandLists(&[Some(cl.cast().unwrap())]);
            let fence = Fence::new(&device).unwrap();
            let v = fence.incr() + 1;
            queue.Signal(fence.fence(), v).unwrap();
            fence.wait_for_value(v).unwrap();
            let mut p = std::ptr::null_mut();
            rb.Map(0, None, Some(&mut p)).unwrap();
            let mut px = vec![0u8; (w * h * 4) as usize];
            for y in 0..h as usize {
                std::ptr::copy_nonoverlapping((p as *const u8).add(fp.Offset as usize + y * fp.Footprint.RowPitch as usize), px.as_mut_ptr().add(y * w as usize * 4), w as usize * 4);
            }
            rb.Unmap(0, None);
            std::fs::write(&out, &px).unwrap();
            let lit = px.chunks(4).filter(|c| (c[0] as i32 - 59).abs() > 6 || (c[1] as i32 - 64).abs() > 6).count();
            assert!(lit > 5000, "only {lit} pixels differ from the background: nothing drawn?");
        }
    }
}

/// Test hook (settings file "vmhide", read twice a second while it exists): materials whose name
/// contains its text aren't drawn (finding which part of a model draws something; delete the file
/// to show everything again).
fn hidden_by_test(mat: &str) -> bool {
    static HIDE: Mutex<Option<(Instant, String)>> = Mutex::new(None);
    let Ok(mut h) = HIDE.try_lock() else { return false };
    let stale = h.as_ref().is_none_or(|(t, _)| t.elapsed().as_secs_f32() > 0.5);
    if stale {
        let text = std::fs::read_to_string(crate::paths::settings("vmhide")).map(|s| s.trim().to_string()).unwrap_or_default();
        *h = Some((Instant::now(), text));
    }
    h.as_ref().is_some_and(|(_, t)| !t.is_empty() && mat.contains(t.as_str()))
}
