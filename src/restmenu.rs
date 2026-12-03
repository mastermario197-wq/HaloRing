//! The rest menu at a terminal (user, 2026-11-11: "a custom halo themed menu when resting. I want the
//! bosses name centered on top with options 'Pass time', 'Listen to random halo quote', and 'Leave'
//! which when they leave the terminal the animation of chief pulling cortana out and putting her back
//! in playing"; it replaces Elden Ring's grace menu fully).
//!
//! After Chief uploads Cortana at a grace the game rests as usual (it sits the character down: the
//! respawn point, enemies and flasks reset), under a cover that hides the sitting and the game's own
//! grace menu, which the mod closes at once (B). Then this menu: the grace's name on top (boss graces
//! are named after their boss), "Pass time" (morning, noon or nightfall, by the game's own fade:
//! CSEventWorldAreaTimeCtrl), "Listen to random Halo quote" and "Leave" (Chief takes Cortana's chip
//! back: terminal.rs). Up / down choose, A picks, B leaves (or goes back from Pass time).
//!
//! Melina (or any talk at the grace: her accord, which gives Torrent, the Warthog): her visit plays
//! Chief's 682xx animations instead of the plain 680xx rest. Then the menu and its cover step aside
//! and the game has the pad until Chief stands up (user, 2026-11-11: "when melina pops up ... make
//! the menu disappear until shes done talking"); the grace menu she returns to is closed as usual.
//!
//! Game thread: `tick`. Input thread: `input`, `inject_b`. HUD: `view`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use crate::combat::V3;
use crate::log;

/// Chief has sat down this long before the mod closes the game's grace menu (s).
const SIT_BEFORE_CLOSE_SECS: f32 = 1.2;
/// The game hasn't sat Chief down after this long: the menu opens anyway (s).
const SIT_TIMEOUT_SECS: f32 = 4.0;
/// B for the game's grace menu is held this long (s), and tried again after this long (s).
const B_SECS: f32 = 0.25;
/// (2.5 s left the screen black ~8 s when the first B came too early, user 2026-11-24.)
const B_RETRY_SECS: f32 = 1.0;
const B_TRIES: u32 = 6;
/// The cover fades out over this long once the menu opens (s), down to this darkness.
const UNCOVER_SECS: f32 = 0.45;
const MENU_DIM: f32 = 0.45;
/// The game's own fade while time passes (fade out 0.75 + black 1.5 + fade in 0.5, and a margin).
const PASS_TIME_SECS: f32 = 3.4;

const PASS_TIME: &str = "Pass time";
const QUOTE: &str = "Listen to random Halo quote";
const LEAVE: &str = "Leave";

/// The main menu's options: the quote only once Setup has built the quotes (quotes.rs).
fn main_items() -> Vec<&'static str> {
    if crate::quotes::available() { vec![PASS_TIME, QUOTE, LEAVE] } else { vec![PASS_TIME, LEAVE] }
}
const PASS: [&str; 4] = ["Until morning", "Until noon", "Until nightfall", "Back"];
/// Morning, noon, nightfall (Elden Ring's own: 6:00, 12:00, 18:00).
const PASS_HOURS: [u32; 3] = [6, 12, 18];

/// Chief's animations at a grace: all of a000_068xxx; the plain rest is 680xx, the rest (682xx)
/// Melina's visits.
const GRACE_ANIMS: std::ops::Range<i32> = 68000..69000;
const PLAIN_REST_ANIMS: std::ops::Range<i32> = 68000..68100;
/// Back at the plain rest this long after a talk: the game's grace menu is up again (s).
const TALK_DONE_SECS: f32 = 1.5;
/// Away from the grace animations this long: Chief has stood up (s).
const STOOD_SECS: f32 = 0.4;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    /// The game sits Chief down; the cover hides it.
    Sitting,
    /// Melina (or another talk at the grace): the game has the pad, nothing is drawn.
    GameTalk,
    Open,
    /// The game's fade while time passes.
    PassingTime,
}

struct Rest {
    started: Instant,
    phase: Phase,
    sat_at: Option<Instant>,
    b_at: Option<Instant>,
    b_tries: u32,
    opened_at: Option<Instant>,
    pass_at: Option<Instant>,
    /// GameTalk: since when Chief has been back at the plain rest / away from the grace.
    plain_since: Option<Instant>,
    away_since: Option<Instant>,
    title: Option<String>,
    sub: bool,
    sel: usize,
    /// Where the take-back sequence plays (the upload's).
    origin: V3,
    fwd: V3,
    slot: V3,
    /// Where Cortana's hologram stands.
    holo: V3,
    /// Cortana's hologram this time (a random one of the games' Cortanas in the data).
    cortana: Option<String>,
}

/// Cortana's hologram over the terminal: which model, where she stands, the way she faces, and how
/// long she's been there (her idle loops).
pub struct Holo {
    pub key: String,
    pub base: V3,
    pub face: V3,
    pub t: f32,
}

/// The hologram to draw now: while the menu is open (not under the cover or the game's fade) and
/// while Melina talks.
pub fn hologram() -> Option<Holo> {
    let g = REST.try_lock().ok()?;
    let r = g.as_ref()?;
    let key = r.cortana.clone()?;
    let since = match r.phase {
        Phase::Open | Phase::GameTalk => r.opened_at.unwrap_or(r.started),
        _ => return None,
    };
    Some(Holo { key, base: r.holo, face: [-r.fwd[0], 0.0, -r.fwd[2]], t: since.elapsed().as_secs_f32() })
}

static REST: Mutex<Option<Rest>> = Mutex::new(None);
static OPEN: AtomicBool = AtomicBool::new(false);
/// B to the game's grace menu until then (ms on the clock below).
static B_UNTIL_MS: AtomicU64 = AtomicU64::new(0);

fn clock_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// The menu (or the rest under its cover) has the pad: Chief holds still, the game gets nothing but
/// the mod's own presses.
pub fn open() -> bool {
    OPEN.load(Ordering::Relaxed)
}

/// Chief is at the terminal's rest (any phase, Melina's talks too): he doesn't walk off.
pub fn busy() -> bool {
    REST.try_lock().map_or(OPEN.load(Ordering::Relaxed), |g| g.is_some())
}

/// The game is fading the screen for Pass time: nothing of the mod's is drawn over it.
pub fn fading() -> bool {
    REST.try_lock().is_ok_and(|g| g.as_ref().is_some_and(|r| r.phase == Phase::PassingTime))
}

/// The input hook presses B for the game now (closing its grace menu).
pub fn inject_b() -> bool {
    clock_ms() < B_UNTIL_MS.load(Ordering::Relaxed)
}

/// Cortana is uploaded at a grace Chief rests at (terminal.rs): the game sits him down next.
pub fn begin(origin: V3, fwd: V3, slot: V3, holo: V3) {
    log("REST: resting at the terminal (the game sits Chief down under the cover; its menu closes)");
    if let Ok(mut r) = REST.lock() {
        *r = Some(Rest {
            started: Instant::now(),
            phase: Phase::Sitting,
            sat_at: None,
            b_at: None,
            b_tries: 0,
            opened_at: None,
            pass_at: None,
            plain_since: None,
            away_since: None,
            title: None,
            sub: false,
            sel: 0,
            origin,
            fwd,
            slot,
            holo,
            cortana: {
                let keys = crate::viewmodel::cortana_keys();
                let pick = keys.get(crate::quotes::random_below(keys.len())).cloned();
                log(&format!("REST: Cortana's hologram: {} (of {:?})", pick.as_deref().unwrap_or("none in the data"), keys));
                pick
            },
        });
    }
    OPEN.store(true, Ordering::Relaxed);
}

/// Every frame (game thread).
pub fn tick() {
    let Ok(mut g) = REST.try_lock() else { return };
    let Some(r) = g.as_mut() else { return };
    let now = Instant::now();
    if r.title.is_none() {
        r.title = grace_title();
        if let Some(t) = &r.title {
            log(&format!("REST: the grace is \"{t}\""));
        }
    }
    let anim = crate::movement::current_anim_id();
    let sitting = GRACE_ANIMS.contains(&anim);
    match r.phase {
        Phase::Sitting if sitting && !PLAIN_REST_ANIMS.contains(&anim) => {
            log(&format!("REST: Melina (or a talk) at the grace (animation {anim}): the game has the pad until Chief stands"));
            r.phase = Phase::GameTalk;
            r.plain_since = None;
            r.away_since = None;
            OPEN.store(false, Ordering::Relaxed);
        }
        Phase::GameTalk => {
            r.away_since = if sitting { None } else { r.away_since.or(Some(now)) };
            r.plain_since = if PLAIN_REST_ANIMS.contains(&anim) { r.plain_since.or(Some(now)) } else { None };
            if r.away_since.is_some_and(|t| now.duration_since(t).as_secs_f32() >= STOOD_SECS) {
                log("REST: the talk is over and Chief stood up: menu open");
                r.phase = Phase::Open;
                r.opened_at = Some(now);
                OPEN.store(true, Ordering::Relaxed);
            } else if r.plain_since.is_some_and(|t| now.duration_since(t).as_secs_f32() >= TALK_DONE_SECS)
                && !crate::input::in_gameplay()
                && r.b_at.is_none_or(|b| now.duration_since(b).as_secs_f32() >= B_RETRY_SECS)
            {
                r.b_at = Some(now);
                B_UNTIL_MS.store(clock_ms() + (B_SECS * 1000.0) as u64, Ordering::Relaxed);
                log("REST: the talk is over: closing the game's grace menu (B)");
            }
        }
        Phase::Sitting => {
            if sitting && r.sat_at.is_none() {
                r.sat_at = Some(now);
            }
            // B only while the game's grace menu is up (the game out of gameplay): a B after it
            // closed was Elden Ring's backstep, and Chief hopped away from the terminal (2026-11-11).
            let menu_up = !crate::input::in_gameplay();
            let close_due = menu_up
                && match (r.sat_at, r.b_at) {
                    (Some(s), None) => now.duration_since(s).as_secs_f32() >= SIT_BEFORE_CLOSE_SECS,
                    (Some(_), Some(b)) => sitting && now.duration_since(b).as_secs_f32() >= B_RETRY_SECS && r.b_tries < B_TRIES,
                    _ => false,
                };
            if close_due {
                r.b_at = Some(now);
                r.b_tries += 1;
                B_UNTIL_MS.store(clock_ms() + (B_SECS * 1000.0) as u64, Ordering::Relaxed);
                log(&format!("REST: closing the game's grace menu (B, try {})", r.b_tries));
            }
            // Every B tried and the game's grace menu still up: the cover and the pad were held for good
            // (user, 2026-11-24: "the elden ring grace menu popped up for a second. now im on a black
            // screen"). The game gets the pad back with its own grace menu.
            if r.b_tries >= B_TRIES && r.b_at.is_some_and(|b| now.duration_since(b).as_secs_f32() >= B_RETRY_SECS) {
                log(&format!("REST: the game's grace menu didn't close after {} B presses (animation {anim}): the game's own grace menu stays, the pad is the player's", r.b_tries));
                *g = None;
                OPEN.store(false, Ordering::Relaxed);
                B_UNTIL_MS.store(0, Ordering::Relaxed);
                return;
            }
            let stood = r.b_at.is_some() && !sitting;
            let gave_up = r.sat_at.is_none() && now.duration_since(r.started).as_secs_f32() > SIT_TIMEOUT_SECS;
            if stood || gave_up {
                if gave_up {
                    log("REST: the game didn't sit Chief down; the menu opens anyway");
                }
                log("REST: menu open");
                r.phase = Phase::Open;
                r.opened_at = Some(now);
            }
        }
        Phase::PassingTime => {
            if r.pass_at.is_none_or(|t| now.duration_since(t).as_secs_f32() >= PASS_TIME_SECS) {
                r.phase = Phase::Open;
                r.opened_at = Some(now);
            }
        }
        Phase::Open => {}
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Btn {
    Up,
    Down,
    Select,
    Back,
}

/// A press on the pad while the menu is open (input thread).
pub fn input(b: Btn) {
    let Ok(mut g) = REST.lock() else { return };
    let Some(r) = g.as_mut() else { return };
    if r.phase != Phase::Open {
        return;
    }
    let main = main_items();
    let n = if r.sub { PASS.len() } else { main.len() };
    match b {
        Btn::Up => r.sel = (r.sel + n - 1) % n,
        Btn::Down => r.sel = (r.sel + 1) % n,
        Btn::Back if r.sub => {
            r.sub = false;
            r.sel = 0;
        }
        Btn::Back => leave(&mut g),
        Btn::Select if r.sub => {
            if r.sel < PASS_HOURS.len() {
                let hour = PASS_HOURS[r.sel];
                if pass_time(hour) {
                    r.phase = Phase::PassingTime;
                    r.pass_at = Some(Instant::now());
                }
            }
            r.sub = false;
            r.sel = 0;
        }
        Btn::Select => match main.get(r.sel).copied() {
            Some(PASS_TIME) => {
                r.sub = true;
                r.sel = 0;
            }
            Some(QUOTE) => crate::quotes::play_random(),
            _ => leave(&mut g),
        },
    }
}

/// Leave: the menu closes and Chief takes Cortana's chip back (terminal.rs).
fn leave(g: &mut Option<Rest>) {
    let Some(r) = g.take() else { return };
    OPEN.store(false, Ordering::Relaxed);
    crate::quotes::stop();
    log("REST: leaving the terminal (Chief takes Cortana back)");
    crate::terminal::start_take(r.origin, r.fwd, r.slot);
}

/// Time passes to `hour`:00 by the game's own fade (as its grace menu's Pass Time does).
fn pass_time(hour: u32) -> bool {
    use eldenring::cs::{CSEventManImp, TimeTransitionParams, WorldAreaTime};
    use fromsoftware_shared::FromStatic;
    let Ok(wat) = (unsafe { WorldAreaTime::instance() }) else { return false };
    let now_min = wat.clock.hours() as i32 * 60 + wat.clock.minutes() as i32;
    let mut delta = (hour as i32 * 60 - now_min).rem_euclid(24 * 60);
    if delta < 30 {
        delta += 24 * 60; // already there: the next day's
    }
    let Ok(em) = (unsafe { CSEventManImp::instance_mut() }) else { return false };
    em.world_area_time.fade_out_and_pass_time(TimeTransitionParams::time_skip(delta / 60, delta % 60, 0));
    log(&format!("REST: passing time to {hour}:00 ({}h {}m)", delta / 60, delta % 60));
    true
}

/// The grace's name: the game's grace being rested at (its BonfireWarpParam row's name id), named by
/// Setup's grace_names.txt (from the player's own game text).
fn grace_title() -> Option<String> {
    use eldenring::cs::{CSLuaEventManImp, SoloParamRepository};
    use fromsoftware_shared::FromStatic;
    let lem = unsafe { CSLuaEventManImp::instance() }.ok()?;
    let imit = lem.lua_event_script_imitation.as_ref()?;
    let entity = imit.bonfire_entity_id;
    if entity == 0 {
        return None;
    }
    let repo = unsafe { SoloParamRepository::instance() }.ok()?;
    let row = repo.get_by_bonfire_warp_param_by_entity_id(entity)?;
    let id = row.text_id1();
    let name = names().get(&id).cloned();
    if name.is_none() {
        log(&format!("REST: grace {entity} (name id {id}) not in grace_names.txt"));
    }
    name
}

fn names() -> &'static HashMap<i32, String> {
    static N: OnceLock<HashMap<i32, String>> = OnceLock::new();
    N.get_or_init(|| {
        let path = crate::paths::data("grace_names.txt");
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let map: HashMap<i32, String> = text
            .lines()
            .filter_map(|l| {
                let (id, name) = l.split_once('\t')?;
                Some((id.trim().parse().ok()?, name.trim().to_string()))
            })
            .collect();
        log(&format!("REST: {} grace names ({path})", map.len()));
        map
    })
}

/// What the HUD draws.
pub struct MenuView {
    /// Black over the screen, 0..1 (1 while the game sits Chief down).
    pub cover: f32,
    pub title: String,
    pub items: Vec<&'static str>,
    pub selected: usize,
    /// The menu itself shows (not while time passes or under the cover).
    pub menu: bool,
    pub quote: Option<String>,
}

pub fn view() -> Option<MenuView> {
    let g = REST.try_lock().ok()?;
    let r = g.as_ref()?;
    let now = Instant::now();
    let (cover, menu) = match r.phase {
        Phase::GameTalk => return None,
        Phase::Sitting => ((now.duration_since(r.started).as_secs_f32() / 0.25).min(1.0), false),
        Phase::PassingTime => (0.0, false),
        Phase::Open => {
            let k = r.opened_at.map_or(1.0, |t| (now.duration_since(t).as_secs_f32() / UNCOVER_SECS).min(1.0));
            (1.0 + (MENU_DIM - 1.0) * k, true)
        }
    };
    Some(MenuView {
        cover,
        title: r.title.clone().unwrap_or_else(|| "FORERUNNER TERMINAL".to_string()).to_uppercase(),
        items: if r.sub { PASS.to_vec() } else { main_items() },
        selected: r.sel,
        menu,
        quote: crate::quotes::subtitle(),
    })
}
