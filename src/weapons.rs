//! Halo 2 weapon logic, driven by the weapon data converted from the user's own Halo 2 files
//! (h2data.rs). Right hand, optional left hand (dual wielding) and one holstered weapon; magazines,
//! plasma batteries and heat; auto, semi, burst and charge triggers; reloads timed by Halo's
//! first-person animations. No game memory is touched here: shots go to combat.rs, the HUD reads
//! `snapshot()`, the camera reads `zoom_factor()`.
//!
//! Controls (user's scheme): RT fire, LT grenade (left gun while dual wielding), LB switch grenade,
//! X tap reload, Y tap switch weapon, B melee, R3 zoom. Holds (X pick up, Y dual wield) arrive from
//! pickups.rs through `swap_in` / `dual_in`.

use std::{
    sync::{
        atomic::{AtomicU32, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

use crate::{
    combat::{self, Attack},
    h2data::{self, Barrel, Trigger, Weapon},
    input::{FIRE, GRENADE, MELEE, SWITCH_GRENADE, ZOOM},
    log,
};

fn loadout_path() -> String {
    crate::paths::settings("loadout")
}
const DEFAULT_LOADOUT: [&str; 2] = ["smg", "magnum"];

const START_FRAG: u32 = 2;
const START_PLASMA: u32 = 2;
/// Most grenades of each type you can carry (Halo 2: 4).
pub const MAX_GRENADES: u32 = 4;
/// A sword pull this close to the end of a swing starts the next swing when it ends.
const SWORD_BUFFER_SECS: f32 = 0.35;
/// Energy sword battery used by each hit that lands.
const SWORD_COST_PER_HIT: f32 = 0.1;
/// The charged Plasma Pistol bolt fires once the trigger was held this long past the charge time.
const CHARGE_GRACE_SECS: f32 = 0.05;
/// Share of the grenade-throw animation during which you can't fire.
const THROW_BLOCKS_FIRE: f32 = 0.4;

pub fn defs() -> &'static [Weapon] {
    h2data::weapons()
}

pub fn def(i: usize) -> &'static Weapon {
    let w = defs();
    &w[i.min(w.len() - 1)]
}

/// One gun: what's in it and its firing state.
#[derive(Clone, Copy)]
pub struct Gun {
    pub w: usize,
    pub mag: u32,
    pub reserve: u32,
    /// 0..1, plasma weapons and the sword.
    pub battery: f32,
    /// 0..1 (overheat threshold is usually 1).
    pub heat: f32,
    pub overheated: bool,
    /// Rate-of-fire spin-up and spread bloom, 0..1.
    rof_t: f32,
    err_t: f32,
    next_shot: Option<Instant>,
    /// The current refire wait (start, end), for Halo 4's sniper reticle (it regrows after a shot).
    cycle: Option<(Instant, Instant)>,
    burst_left: u32,
    charge_start: Option<Instant>,
    /// A charging laser's next aiming-laser tracer.
    aim_next: Option<Instant>,
    /// The Plasma Launcher's bolts loaded while its trigger is held.
    volley: u32,
    firing: bool,
    shots_unlogged: u32,
}

impl Gun {
    pub fn new(w: usize, mag: u32, reserve: u32, battery: f32) -> Self {
        let d = def(w);
        Gun {
            w,
            mag: mag.min(d.mag),
            reserve: reserve.min(d.reserve_max),
            battery: battery.clamp(0.0, 1.0),
            heat: 0.0,
            overheated: false,
            rof_t: 0.0,
            err_t: 0.0,
            next_shot: None,
            cycle: None,
            burst_left: 0,
            charge_start: None,
            aim_next: None,
            volley: 0,
            firing: false,
            shots_unlogged: 0,
        }
    }

    pub fn full(w: usize) -> Self {
        let d = def(w);
        Gun::new(w, d.mag, d.reserve_start, 1.0)
    }

    fn def(&self) -> &'static Weapon {
        def(self.w)
    }

    fn can_fire(&self, b: &Barrel) -> bool {
        if self.def().uses_battery() {
            self.battery > 0.0 && !self.overheated
        } else {
            // An overheated gun with a magazine vents first too (user, 2026-10-31: CE's
            // Flamethrower kept firing while overheated).
            self.mag >= b.rounds_per_shot.max(1) && !self.overheated
        }
    }

    fn ready(&self, now: Instant) -> bool {
        self.next_shot.map_or(true, |t| now >= t)
    }

    fn empty(&self) -> bool {
        if self.def().uses_battery() { self.battery <= 0.0 } else { self.mag == 0 }
    }

    /// For drops: (weapon, mag, reserve). Battery weapons store their battery in per-mille as "mag".
    pub fn to_drop(&self) -> (usize, u32, u32) {
        if self.def().uses_battery() {
            (self.w, (self.battery * 1000.0).round() as u32, 0)
        } else {
            (self.w, self.mag, self.reserve)
        }
    }

    pub fn from_drop(w: usize, mag: u32, reserve: u32) -> Self {
        if def(w).uses_battery() {
            Gun::new(w, 0, 0, mag as f32 / 1000.0)
        } else {
            Gun::new(w, mag, reserve, 1.0)
        }
    }
}

enum Reload {
    /// Whole magazine(s) at once.
    Full { until: Instant, dual: bool },
    /// Shotgun: one shell every `per`, after `next`.
    Shells { next: Instant, per: Duration, exit: Duration },
}

struct Loadout {
    right: Gun,
    left: Option<Gun>,
    back: Option<Gun>,
    frag: u32,
    plasma: u32,
    /// 0 = plasma, 1 = frag
    grenade_sel: usize,
    reload: Option<Reload>,
    ready_until: Option<Instant>,
    grenade_ready: Option<Instant>,
    throw_until: Option<Instant>,
    /// Next melee allowed (Halo 2 doesn't let you bash again straight away).
    melee_ready: Option<Instant>,
    /// Melee pressed at an enemy's critical spot: held long enough it's Reach's assassination,
    /// let go sooner it's a bash (assassinate.rs).
    melee_hold: Option<Instant>,
    /// An assassination came from this press of B (no other until it is let go).
    melee_spent: bool,
    zoom: u8,
    last_tick: Option<Instant>,
    /// Guns that hit the ground (pickups.rs collects them).
    dropped: Vec<Gun>,
    /// Halo 3's support weapons (turrets, flamethrower) are carried on top of your two guns: the
    /// gun that was in your hands waits here while one is (`right` is the support weapon then).
    stowed: Option<Gun>,
}

/// Time between melee attacks: Halo 2 has about a second between bashes (user: "usually a 1-1.5
/// second cooldown", 2026-10-24).
const MELEE_COOLDOWN_SECS: f32 = 1.2;

static LOADOUT: Mutex<Option<Loadout>> = Mutex::new(None);
/// The weapon in your hands (index + 1; 0 = none yet), readable without the loadout's lock.
static HELD: AtomicU32 = AtomicU32::new(0);

/// The weapon in your hands (the right one while dual wielding).
pub fn held() -> Option<usize> {
    match HELD.load(Ordering::Relaxed) {
        0 => None,
        i => Some(i as usize - 1).filter(|i| *i < defs().len()),
    }
}

/// Zoom magnification x100, readable from the camera task without locking.
static ZOOM_X100: AtomicU32 = AtomicU32::new(100);

/// Current magnification for the camera (1.0 = not zoomed).
pub fn zoom_factor() -> f32 {
    ZOOM_X100.load(Ordering::Relaxed) as f32 / 100.0
}

fn publish_zoom(l: &Loadout) {
    let z = if l.left.is_none() { l.right.def().zoom_factor(l.zoom) } else { 1.0 };
    ZOOM_X100.store((z * 100.0) as u32, Ordering::Relaxed);
}

// ---------------------------------------------------------------------------
// HUD snapshot
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
pub struct GunSnap {
    pub weapon: usize,
    pub mag: u32,
    pub reserve: u32,
    pub battery: f32,
    pub heat: f32,
    pub overheated: bool,
    /// Plasma Pistol charge, 0..1.
    pub charge: f32,
    /// Spread bloom from continuous fire, 0..1 (Reach's crosshairs open with it).
    pub bloom: f32,
    /// How far the gun is through its refire wait, 0 just after a shot .. 1 ready.
    pub recovery: f32,
}

#[derive(Clone, Copy)]
pub struct Snapshot {
    pub right: GunSnap,
    pub left: Option<GunSnap>,
    pub back: Option<GunSnap>,
    pub frag: u32,
    pub plasma: u32,
    /// 0 = plasma, 1 = frag
    pub grenade_sel: usize,
    /// 0 unzoomed, 1 or 2.
    pub zoom: u8,
    pub reloading: bool,
}

fn gun_snap(g: &Gun, now: Instant) -> GunSnap {
    let d = g.def();
    let charge = match g.charge_start {
        Some(t) if d.charge_time > 0.0 => (now.duration_since(t).as_secs_f32() / d.charge_time).clamp(0.0, 1.0),
        _ => 0.0,
    };
    GunSnap {
        weapon: g.w,
        mag: g.mag,
        reserve: g.reserve,
        battery: g.battery,
        heat: g.heat,
        overheated: g.overheated,
        charge,
        bloom: g.err_t,
        recovery: match g.cycle {
            Some((start, end)) if now < end => {
                let span = end.duration_since(start).as_secs_f32();
                if span > 0.0 { (now.duration_since(start).as_secs_f32() / span).clamp(0.0, 1.0) } else { 1.0 }
            }
            _ => 1.0,
        },
    }
}

/// Non-blocking read for the render thread. None if not ready or busy.
pub fn snapshot() -> Option<Snapshot> {
    let l = LOADOUT.try_lock().ok()?;
    let l = l.as_ref()?;
    let now = Instant::now();
    Some(Snapshot {
        right: gun_snap(&l.right, now),
        left: l.left.as_ref().map(|g| gun_snap(g, now)),
        back: l.back.as_ref().map(|g| gun_snap(g, now)),
        frag: l.frag,
        plasma: l.plasma,
        grenade_sel: l.grenade_sel,
        zoom: l.zoom,
        reloading: l.reload.is_some(),
    })
}

// ---------------------------------------------------------------------------
// Pickup interface (game thread)
// ---------------------------------------------------------------------------

/// Adds grenades, never going above MAX_GRENADES of each. Returns how many (frag, plasma) were taken.
pub fn add_grenades(frag: u32, plasma: u32) -> (u32, u32) {
    let Ok(mut g) = LOADOUT.lock() else { return (0, 0) };
    let Some(l) = g.as_mut() else { return (0, 0) };
    let take_f = frag.min(MAX_GRENADES.saturating_sub(l.frag));
    let take_p = plasma.min(MAX_GRENADES.saturating_sub(l.plasma));
    l.frag += take_f;
    l.plasma += take_p;
    (take_f, take_p)
}

/// Weapons held: right hand, left hand, holstered.
pub fn carried() -> Option<(usize, Option<usize>, Option<usize>)> {
    let g = LOADOUT.lock().ok()?;
    let l = g.as_ref()?;
    Some((l.right.w, l.left.map(|g| g.w), l.back.map(|g| g.w)))
}

/// Takes ammo from a dropped copy of a weapon you carry (walk-over). Plasma weapons don't share
/// batteries in Halo 2; a second sword recharges yours. Returns what's left in the dropped gun, or
/// None if you don't carry that weapon.
pub fn take_ammo(weapon: usize, mag: u32, reserve: u32) -> Option<(u32, u32)> {
    let mut g = LOADOUT.lock().ok()?;
    let l = g.as_mut()?;
    let d = def(weapon);
    let gun = [Some(&mut l.right), l.left.as_mut(), l.back.as_mut()]
        .into_iter()
        .flatten()
        .find(|x| x.w == weapon)?;
    if d.is_melee() {
        let have = mag as f32 / 1000.0;
        if gun.battery >= 1.0 || have <= 0.0 {
            return Some((mag, reserve));
        }
        let take = (1.0 - gun.battery).min(have);
        gun.battery += take;
        log(&format!("PICKUP: {} recharged to {:.0}%", d.name, gun.battery * 100.0));
        return Some((((have - take) * 1000.0) as u32, 0));
    }
    if d.uses_battery() {
        return Some((mag, reserve));
    }
    let space = d.reserve_max.saturating_sub(gun.reserve);
    let from_mag = mag.min(space);
    let from_reserve = reserve.min(space - from_mag);
    gun.reserve += from_mag + from_reserve;
    if from_mag + from_reserve > 0 {
        log(&format!("PICKUP: took {} {} rounds (reserve now {})", from_mag + from_reserve, d.name, gun.reserve));
    }
    Some((mag - from_mag, reserve - from_reserve))
}

fn cancel_actions(l: &mut Loadout) {
    l.reload = None;
    l.zoom = 0;
    for g in [Some(&mut l.right), l.left.as_mut(), l.back.as_mut()].into_iter().flatten() {
        g.burst_left = 0;
        g.charge_start = None;
        g.next_shot = None;
    }
}

/// RB with a gun that vents (Reach's Plasma Repeater): dump its heat now, like an overheat (no
/// firing until it has cooled). False when the gun in hand can't vent (RB is then the flashlight).
/// User, 2026-10-30: "with the ability to press rb to cool it down faster".
pub fn vent() -> bool {
    let Ok(mut g) = LOADOUT.lock() else { return false };
    let Some(l) = g.as_mut() else { return false };
    let d = l.right.def();
    if d.vent_time <= 0.0 {
        return false;
    }
    if l.right.heat > d.heat_recovery && !l.right.overheated {
        l.right.overheated = true;
        log(&format!("HEAT: {} venting (RB) from {:.0}%", d.name, l.right.heat / d.overheat.max(0.01) * 100.0));
    }
    true
}

/// Hold X: the picked-up gun replaces the one in your right hand, which drops (while dual
/// wielding, the left gun drops too). Returns the guns that hit the ground.
pub fn swap_in(weapon: usize, mag: u32, reserve: u32) -> Vec<(usize, u32, u32)> {
    let Ok(mut g) = LOADOUT.lock() else { return Vec::new() };
    let Some(l) = g.as_mut() else { return Vec::new() };
    let now = Instant::now();
    flush(l);
    let mut out = Vec::new();
    if let Some(left) = l.left.take() {
        out.push(left.to_drop());
    }
    if def(weapon).support {
        // Halo 3: a support weapon goes on top of your two guns (another one is swapped for it).
        if l.right.def().support {
            out.push(l.right.to_drop());
        } else {
            l.stowed = Some(l.right);
        }
        l.right = Gun::from_drop(weapon, mag, reserve);
        cancel_actions(l);
        l.ready_until = Some(now + secs(l.right.def().ready_time(false)));
        publish_zoom(l);
        log(&format!(
            "SUPPORT: carrying {} ({}), {} stowed",
            l.right.def().name,
            describe(&l.right),
            l.stowed.map_or("nothing".to_string(), |g| g.def().name.clone())
        ));
        return out;
    }
    if l.right.def().support {
        // Picking up a gun puts the support weapon down; the new gun takes the stowed one's place.
        out.push(l.right.to_drop());
        match l.stowed.take() {
            Some(g) => l.right = g,
            None => {
                l.right = Gun::from_drop(weapon, mag, reserve);
                cancel_actions(l);
                l.ready_until = Some(now + secs(l.right.def().ready_time(false)));
                publish_zoom(l);
                log(&format!("PICKUP: now holding {} ({})", l.right.def().name, describe(&l.right)));
                return out;
            }
        }
    }
    out.push(l.right.to_drop());
    l.right = Gun::from_drop(weapon, mag, reserve);
    cancel_actions(l);
    l.ready_until = Some(now + secs(l.right.def().ready_time(false)));
    publish_zoom(l);
    log(&format!("PICKUP: now holding {} ({})", l.right.def().name, describe(&l.right)));
    out
}

/// Hold Y: a dual-wieldable gun goes in the left hand. Returns false if that isn't possible.
pub fn dual_in(weapon: usize, mag: u32, reserve: u32) -> bool {
    let Ok(mut g) = LOADOUT.lock() else { return false };
    let Some(l) = g.as_mut() else { return false };
    if l.left.is_some() || !def(weapon).dual || !l.right.def().dual {
        return false;
    }
    let now = Instant::now();
    flush(l);
    l.left = Some(Gun::from_drop(weapon, mag, reserve));
    cancel_actions(l);
    l.ready_until = Some(now + secs(def(weapon).ready_time(true)));
    publish_zoom(l);
    log(&format!("DUAL: {} (right) + {} (left)", l.right.def().name, def(weapon).name));
    true
}

/// True if a dual-wieldable `weapon` could go in the left hand right now.
pub fn can_dual(weapon: usize) -> bool {
    let Ok(g) = LOADOUT.lock() else { return false };
    let Some(l) = g.as_ref() else { return false };
    l.left.is_none() && def(weapon).dual && l.right.def().dual
}

/// Guns dropped by the weapon logic itself (switching weapons while dual wielding).
pub fn take_dropped() -> Vec<(usize, u32, u32)> {
    let Ok(mut g) = LOADOUT.lock() else { return Vec::new() };
    let Some(l) = g.as_mut() else { return Vec::new() };
    l.dropped.drain(..).map(|g| g.to_drop()).collect()
}

/// Spends sword battery for hits the game thread confirmed.
fn apply_sword_hits(l: &mut Loadout) {
    let hits = combat::SWORD_HITS.swap(0, Ordering::Relaxed);
    if hits == 0 {
        return;
    }
    if l.right.def().is_melee() {
        l.right.battery = (l.right.battery - SWORD_COST_PER_HIT * hits as f32).max(0.0);
        log(&format!("SWORD: {} hit(s) confirmed, battery {:.0}%", hits, l.right.battery * 100.0));
    }
}

// ---------------------------------------------------------------------------
// Setup
// ---------------------------------------------------------------------------

fn describe(g: &Gun) -> String {
    let d = g.def();
    if d.uses_battery() {
        format!("battery {:.0}%", g.battery * 100.0)
    } else {
        format!("{}/{} + {}", g.mag, d.mag, g.reserve)
    }
}

/// Sets up the loadout from the loadout file (weapon keys) or the defaults (SMG + Magnum).
pub fn init() {
    let Ok(mut g) = LOADOUT.lock() else { return };
    if g.is_some() {
        return;
    }
    *g = Some(fresh_loadout());
}

/// The starting loadout: the loadout file's guns (or SMG + Magnum), full, and two of each grenade.
fn fresh_loadout() -> Loadout {
    let all = defs();
    let mut ids: Vec<usize> = DEFAULT_LOADOUT.iter().filter_map(|k| h2data::weapon_index(k)).collect();
    match std::fs::read_to_string(loadout_path()) {
        Ok(text) => {
            let found: Vec<usize> = text
                .split(|c: char| c == ',' || c.is_whitespace())
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty())
                .filter_map(|s| {
                    // Old loadout files may name the Assault Rifle; Halo 2 has the SMG instead.
                    let s = if s == "assault_rifle" { "smg".to_string() } else { s };
                    h2data::weapon_index(&s)
                })
                .collect();
            if !found.is_empty() {
                ids = found;
            } else {
                log(&format!(
                    "WEAPON: loadout file names no known weapon (valid: {}); using SMG + Magnum.",
                    all.iter().map(|w| w.key.as_str()).collect::<Vec<_>>().join(", ")
                ));
            }
        }
        Err(_) => log("WEAPON: no loadout file found; using SMG + Magnum."),
    }
    if ids.is_empty() {
        ids.push(0);
    }
    let l = Loadout {
        right: Gun::full(ids[0]),
        left: None,
        back: ids.get(1).map(|&i| Gun::full(i)),
        frag: START_FRAG.min(MAX_GRENADES),
        plasma: START_PLASMA.min(MAX_GRENADES),
        grenade_sel: 1,
        reload: None,
        ready_until: None,
        grenade_ready: None,
        throw_until: None,
        melee_ready: None,
        melee_hold: None,
        melee_spent: false,
        zoom: 0,
        last_tick: None,
        dropped: Vec::new(),
        stowed: None,
    };
    log(&format!(
        "WEAPON: holding {} ({}), holstered {}. Grenades: frag {}, plasma {}.",
        l.right.def().name,
        describe(&l.right),
        l.back.map_or("nothing".to_string(), |b| format!("{} ({})", b.def().name, describe(&b))),
        l.frag,
        l.plasma
    ));
    l
}

fn blank_loadout(right: Gun, left: Option<Gun>, back: Option<Gun>, frag: u32, plasma: u32, grenade_sel: usize) -> Loadout {
    Loadout {
        right,
        left,
        back,
        frag: frag.min(MAX_GRENADES),
        plasma: plasma.min(MAX_GRENADES),
        grenade_sel: grenade_sel.min(1),
        reload: None,
        ready_until: None,
        grenade_ready: None,
        throw_until: None,
        melee_ready: None,
        melee_hold: None,
        melee_spent: false,
        zoom: 0,
        last_tick: None,
        dropped: Vec::new(),
        stowed: None,
    }
}

// ---------------------------------------------------------------------------- remembered loadouts

/// Each character's guns, ammo and grenades, kept in the "saved_loadout" settings file (one line
/// per character name) and given back when that character is loaded again, so quitting doesn't
/// reset them. Elden Ring saves all the time, so the file follows every change within a second,
/// and right away when the character leaves the world (quit to the title, or the game closing).
fn saved_path() -> String {
    crate::paths::settings("saved_loadout")
}
const SAVE_EVERY: Duration = Duration::from_secs(1);

struct Persist {
    /// The character the loadout belongs to.
    owner: Option<String>,
    written: String,
    last_write: Option<Instant>,
}
static PERSIST: Mutex<Persist> = Mutex::new(Persist { owner: None, written: String::new(), last_write: None });

fn gun_field(g: Option<&Gun>) -> String {
    g.map_or("-".to_string(), |g| format!("{}:{}:{}:{:.3}", g.def().key, g.mag, g.reserve, g.battery))
}

fn parse_gun(s: &str) -> Option<Gun> {
    let p: Vec<&str> = s.split(':').collect();
    if p.len() != 4 {
        return None;
    }
    let w = h2data::weapon_index(p[0])?;
    Some(Gun::new(w, p[1].parse().ok()?, p[2].parse().ok()?, p[3].parse().ok()?))
}

/// The gun in your hands for saving: the stowed one while a support weapon is carried.
fn hands_gun(l: &Loadout) -> &Gun {
    if l.right.def().support { l.stowed.as_ref().unwrap_or(&l.right) } else { &l.right }
}

/// Puts the carried support weapon down and takes the stowed gun back (Y, or the support weapon
/// ran dry, as in Halo 3).
fn drop_support(l: &mut Loadout, now: Instant, why: &str) {
    let Some(g) = l.stowed.take().or_else(|| l.back.take()) else { return };
    let support = std::mem::replace(&mut l.right, g);
    log(&format!("SUPPORT: dropped {} ({why}); back to {}", support.def().name, l.right.def().name));
    l.dropped.push(support);
    cancel_actions(l);
    l.ready_until = Some(now + secs(l.right.def().ready_time(false)));
}

/// A loadout as one line of the file (tab separated): name, right, left, back, frag, plasma, selection.
fn line_for(name: &str, l: &Loadout) -> String {
    format!(
        "{}\t{}\t{}\t{}\t{}\t{}\t{}",
        name.replace(['\t', '\n', '\r'], " "),
        gun_field(Some(hands_gun(l))),
        gun_field(l.left.as_ref()),
        gun_field(l.back.as_ref()),
        l.frag,
        l.plasma,
        l.grenade_sel
    )
}

/// The file's character lines (not its header comment, which `write_saved` writes once).
fn read_saved() -> Vec<String> {
    std::fs::read_to_string(saved_path())
        .map(|t| t.lines().map(str::to_string).filter(|l| !l.trim().is_empty() && !l.starts_with('#')).collect())
        .unwrap_or_default()
}

fn saved_for(name: &str) -> Option<Loadout> {
    let line = read_saved().into_iter().find(|l| l.split('\t').next() == Some(name))?;
    let f: Vec<&str> = line.split('\t').collect();
    if f.len() != 7 {
        return None;
    }
    let right = parse_gun(f[1])?;
    let left = if f[2] == "-" { None } else { parse_gun(f[2]) };
    let back = if f[3] == "-" { None } else { parse_gun(f[3]) };
    // Dual wielding needs a gun that can be dual wielded in each hand.
    let left = left.filter(|g| g.def().dual && right.def().dual);
    Some(blank_loadout(right, left, back, f[4].parse().ok()?, f[5].parse().ok()?, f[6].parse().ok()?))
}

/// Rewrites this character's line (others kept), through a temporary file so a crash mid-write
/// can't lose the others.
fn write_saved(name: &str, line: &str) -> bool {
    let mut lines: Vec<String> = read_saved().into_iter().filter(|l| l.split('\t').next() != Some(name)).collect();
    lines.push(line.to_string());
    let path = saved_path();
    let tmp = format!("{path}.tmp");
    let body = format!("# HaloRing - each character's guns (key:magazine:reserve:battery), frag, plasma, grenade selected\n{}\n", lines.join("\n"));
    std::fs::write(&tmp, body).and_then(|_| std::fs::rename(&tmp, &path)).is_ok()
}

/// The loaded character's name, if one is in the world.
fn character_name() -> Option<String> {
    let player = unsafe { eldenring::cs::PlayerIns::local_player() }.ok()?;
    let g = unsafe { player.player_game_data.as_ref() };
    let n = g.character_name.iter().position(|&c| c == 0).unwrap_or(g.character_name.len());
    let name = String::from_utf16_lossy(&g.character_name[..n]).trim().to_string();
    (!name.is_empty()).then_some(name)
}

/// Every game tick: give a character their remembered loadout when they enter the world, and keep
/// the file up to date while they play.
pub fn persist_tick() {
    let name = character_name();
    let Ok(mut p) = PERSIST.lock() else { return };
    let Ok(mut g) = LOADOUT.try_lock() else { return };
    let Some(l) = g.as_mut() else { return };
    match (&name, p.owner.clone()) {
        // Left the world: write the final state now.
        (None, Some(owner)) => {
            let line = line_for(&owner, l);
            if line != p.written && write_saved(&owner, &line) {
                log(&format!("WEAPON: remembered {owner}'s loadout on leaving the world ({})", describe_line(l)));
                p.written = line;
            }
            p.owner = None;
        }
        (None, None) => {}
        // A character entered the world: their own loadout back (another character's isn't theirs).
        (Some(n), owner) if owner.as_deref() != Some(n.as_str()) => {
            let had_other = owner.is_some() || !p.written.is_empty();
            if let Some(saved) = saved_for(n) {
                *l = saved;
                log(&format!("WEAPON: {n}'s loadout restored ({})", describe_line(l)));
            } else if let Some(guns) = crate::newgame::take_start_guns(n).and_then(|g| Some([h2data::weapon_index(g[0])?, h2data::weapon_index(g[1])?])) {
                // Made with New Game: the Spartan picked there, full, with the usual grenades.
                *l = blank_loadout(Gun::full(guns[0]), None, Some(Gun::full(guns[1])), START_FRAG.min(MAX_GRENADES), START_PLASMA.min(MAX_GRENADES), 1);
                log(&format!("WEAPON: {n} starts with their Spartan's guns ({})", describe_line(l)));
            } else if had_other {
                *l = fresh_loadout();
                log(&format!("WEAPON: {n} has no remembered loadout; starting loadout"));
            } else {
                log(&format!("WEAPON: {n} has no remembered loadout yet; keeping the starting one"));
            }
            publish_zoom(l);
            p.owner = Some(n.clone());
            p.written = line_for(n, l);
            p.last_write = Some(Instant::now());
            let line = p.written.clone();
            write_saved(n, &line);
        }
        // Playing: keep the file current.
        (Some(n), _) => {
            if p.last_write.is_some_and(|t| t.elapsed() < SAVE_EVERY) {
                return;
            }
            let line = line_for(n, l);
            if line != p.written {
                if write_saved(n, &line) {
                    p.written = line;
                }
                p.last_write = Some(Instant::now());
            }
        }
    }
}

fn describe_line(l: &Loadout) -> String {
    format!(
        "{}{}{}, frag {}, plasma {}",
        format!("{} {}", l.right.def().name, describe(&l.right)),
        l.left.map_or(String::new(), |g| format!(" + {} {}", g.def().name, describe(&g))),
        l.back.map_or(String::new(), |g| format!(", holstered {} {}", g.def().name, describe(&g))),
        l.frag,
        l.plasma
    )
}

fn secs(s: f32) -> Duration {
    Duration::from_secs_f32(s.max(0.0))
}

// ---------------------------------------------------------------------------
// Per-tick logic (input thread, ~8 ms)
// ---------------------------------------------------------------------------

fn flush_gun(g: &mut Gun, hand: &str) {
    if g.shots_unlogged > 0 {
        log(&format!("FIRE: {} ({hand}) x{} ({})", g.def().name, g.shots_unlogged, describe(g)));
        g.shots_unlogged = 0;
    }
}

fn flush(l: &mut Loadout) {
    flush_gun(&mut l.right, "right");
    if let Some(g) = l.left.as_mut() {
        flush_gun(g, "left");
    }
}

/// Seconds between shots right now for this barrel.
fn interval(b: &Barrel, rof_t: f32) -> f32 {
    let rof = b.rof.0 + (b.rof.1 - b.rof.0) * rof_t;
    if rof > 0.01 { 1.0 / rof } else { b.fire_recovery.max(0.03) }
}

/// Fires one shot (all pellets) from `g` and queues it for the game thread.
fn fire(g: &mut Gun, alt: bool, dual: bool) {
    let d = g.def();
    let b = if alt { d.alt.as_ref().unwrap_or(&d.barrel) } else { &d.barrel };
    if d.uses_battery() {
        g.battery = (g.battery - b.age_per_round).max(0.0);
    } else {
        g.mag = g.mag.saturating_sub(b.rounds_per_shot.max(1));
    }
    if b.heat_per_round > 0.0 {
        g.heat += b.heat_per_round;
        if d.overheat > 0.0 && g.heat >= d.overheat {
            g.overheated = true;
            log(&format!("HEAT: {} overheated, venting", d.name));
        }
    }
    let (emin, e) = if dual { (b.dual_error_min, b.dual_error) } else { (b.error_min, b.error) };
    let error_deg = (e.0 + (e.1 - e.0) * g.err_t).max(emin);
    g.firing = true;
    g.shots_unlogged += 1;
    // Halo 2's firing sound, every round (the Battle Rifle's firing effect covers shot counts 1..1,
    // so each of the burst's three rounds plays it).
    // The charged shot has its own sound when the gun lists one (CE's Plasma Pistol).
    let alt_key = format!("weapon:{}:fire_alt", d.key);
    let key = if alt && crate::sound::has(&alt_key) { alt_key } else { format!("weapon:{}:fire", d.key) };
    // A beam gun with its own firing loop and no shot sound (the Focus Rifle) is only that loop:
    // it borrowed Halo 2's Beam Rifle shot 30 times a second (user, 2026-11-07: "focus rifle fires
    // wrong beam, wrong audio").
    let loop_only = !crate::sound::has_own(&key) && crate::sound::has_own(&format!("weapon:{}:fire_loop", d.key));
    if !loop_only {
        crate::sound::play(&key, crate::sound::At::Head, 1.0);
    }
    crate::net::fire(&d.key);
    combat::queue(Attack::Shot { weapon: g.w, alt, error_deg });
}

/// The click of a trigger pulled on an empty gun.
fn dry_fire(d: &Weapon) {
    crate::sound::play(&format!("weapon:{}:dry", d.key), crate::sound::At::Head, 1.0);
}

/// The firing loop playing: (weapon, sound id).
/// The firing loop playing: its gun, its loop (None until its start has played), its start's
/// handle, and when the loop is due.
static FIRE_LOOP: Mutex<Option<(usize, Option<u64>, Option<u64>, Instant)>> = Mutex::new(None);
/// A charging gun's charge sound playing: (weapon, loop id (or its wind-up's when it has no loop),
/// its wind-up's id beside a loop, whether it rises in pitch).
static CHARGE_LOOP: Mutex<Option<(usize, u64, Option<u64>, bool)>> = Mutex::new(None);

/// The Spartan Lasers' charging sound ("weapon:KEY:charge_in" then its "charge_loop", rising in
/// pitch with the charge as in Halo 3) while `charge` (0..1) is Some; stopped when it fires, or with
/// "charge_out" when let go early (`cancelled`). Halo 4's laser has no loop: its wind-up
/// (spartan_laser_charging_start) is the whole charge, played as it is (user, 2026-11-20: "halo4
/// spartan laser has no charge sound").
fn charge_sound(w: usize, charge: Option<f32>, cancelled: bool) {
    let Ok(mut cur) = CHARGE_LOOP.lock() else { return };
    let key = &def(w).key;
    if let Some((cw, id, in_id, _)) = *cur {
        if cw != w || charge.is_none() {
            crate::sound::stop(id);
            // Its "in" (4.8 s, the whole wind-up) goes too: let go early it played out in full
            // (user, 2026-11-07: "spartan laser plays full charge audio if charge is cancelled").
            if let Some(i) = in_id {
                crate::sound::stop(i);
            }
            *cur = None;
            if cw == w && cancelled {
                crate::sound::play(&format!("weapon:{key}:charge_out"), crate::sound::At::Head, 1.0);
            }
        }
    }
    let Some(c) = charge else { return };
    match *cur {
        Some((_, id, _, true)) => crate::sound::set_pitch(id, 1.0 + 0.45 * c.clamp(0.0, 1.0)),
        Some(_) => {}
        None => {
            // Logged a few times per gun (one shared count let the Boltshot's lines hide the laser's).
            static LOGGED: Mutex<Vec<(usize, u32)>> = Mutex::new(Vec::new());
            let first = LOGGED.lock().is_ok_and(|mut l| match l.iter_mut().find(|(lw, _)| *lw == w) {
                Some((_, n)) => {
                    *n += 1;
                    *n <= 2
                }
                None => {
                    l.push((w, 1));
                    true
                }
            });
            let has_loop = crate::sound::has_own(&format!("weapon:{key}:charge_loop"));
            if !has_loop && !crate::sound::has_own(&format!("weapon:{key}:charge_in")) {
                if first {
                    log(&format!("SOUND: {key} charging: no charge_loop or charge_in in the banks"));
                }
                return;
            }
            let in_id = crate::sound::play_one(&format!("weapon:{key}:charge_in"), crate::sound::At::Head, 1.0);
            let id = if has_loop { crate::sound::play_loop(&format!("weapon:{key}:charge_loop"), crate::sound::At::Head, 1.0) } else { in_id };
            if first {
                log(&format!("SOUND: {key} charging sound started ({} {id:?})", if has_loop { "loop" } else { "wind-up only" }));
            }
            if let Some(id) = id {
                *cur = Some((w, id, if has_loop { in_id } else { None }, has_loop));
            }
        }
    }
}

/// Plays the gun's firing loop ("weapon:KEY:fire_loop") while `on`; stops it, or another gun's.
/// A loop with a start ("fire_in") plays that first and the loop after it, and its end
/// ("fire_out") when it stops: Halo's looping sounds (user, 2026-11-07: "focus rifle not playing
/// correct audio"; only its loop played).
fn fire_loop(w: usize, on: bool) {
    let Ok(mut cur) = FIRE_LOOP.lock() else { return };
    let now = Instant::now();
    if let Some((cw, id, in_id, _)) = *cur {
        if cw != w || !on {
            if let Some(id) = id {
                crate::sound::stop(id);
            }
            if let Some(i) = in_id {
                crate::sound::stop(i);
            }
            *cur = None;
            crate::sound::play_one(&format!("weapon:{}:fire_out", def(cw).key), crate::sound::At::Head, 1.0);
        }
    }
    if !on {
        return;
    }
    let key = &def(w).key;
    match cur.as_mut() {
        None => {
            let loop_key = format!("weapon:{key}:fire_loop");
            if !crate::sound::has(&loop_key) {
                return;
            }
            let in_key = format!("weapon:{key}:fire_in");
            let in_id = crate::sound::play_one(&in_key, crate::sound::At::Head, 1.0);
            // The loop comes in just before the start ends (a short overlap, no gap).
            let wait = if in_id.is_some() { (crate::sound::seconds(&in_key).unwrap_or(0.0) - 0.1).max(0.0) } else { 0.0 };
            *cur = Some((w, None, in_id, now + std::time::Duration::from_secs_f32(wait)));
        }
        Some((_, id @ None, _, due)) if now >= *due => {
            *id = crate::sound::play_loop(&format!("weapon:{key}:fire_loop"), crate::sound::At::Head, 1.0);
        }
        _ => {}
    }
}

/// Seconds from a Spartan Laser's shot until it can charge again.
const SPARTAN_LASER_COOLDOWN_SECS: f32 = 3.0;

/// One gun's trigger for one tick. Returns true if the gun wants a reload (pulled on empty).
#[allow(clippy::too_many_arguments)]
fn gun_tick(g: &mut Gun, down: bool, pressed: bool, released: bool, busy: bool, dual: bool, now: Instant, dt: f32) -> bool {
    let d = g.def();
    let b = &d.barrel;
    g.firing = false;
    if let Some(t) = g.next_shot {
        if g.cycle.map_or(true, |(_, end)| end != t) {
            g.cycle = Some((now, t));
        }
    }

    // Heat: vents once overheated, cools while the trigger is up.
    if g.overheated {
        // Reach's guns vent in a set time (Heat Venting Time) rather than at a rate.
        let vent = if d.vent_time > 0.0 { d.overheat.max(0.01) / d.vent_time } else { 0.0 };
        // The Spartan Lasers cool down SPARTAN_LASER_COOLDOWN_SECS after a shot (user, 2026-11-07:
        // "can we make the spartan laser have a 3 seconde cooldown after firing?"): Halo 3's
        // five-beam shot stacked heat 5 and vented 12.5 s at 0.4/s.
        let laser = d.key.contains("spartan_laser");
        if laser {
            g.heat = g.heat.min(d.overheat.max(0.01));
        }
        let rate = if laser {
            (d.overheat.max(0.01) - d.heat_recovery).max(0.01) / SPARTAN_LASER_COOLDOWN_SECS
        } else {
            (d.overheated_loss + vent).max(0.05)
        };
        g.heat = (g.heat - rate * dt).max(0.0);
        if g.heat <= d.heat_recovery {
            g.overheated = false;
            log(&format!("HEAT: {} vented", d.name));
        }
    } else if g.heat > 0.0 && !down {
        let (cold, hot) = d.heat_loss_range;
        let loss = if cold > 0.0 || hot > 0.0 {
            cold + (hot - cold) * (g.heat / d.overheat.max(0.01)).clamp(0.0, 1.0)
        } else {
            d.heat_loss
        };
        g.heat = (g.heat - loss * dt).max(0.0);
    }

    let mut wants_reload = false;
    if busy {
        // A melee weapon's pull during the switch to it is kept: it swings once it's out (the
        // Gravity Hammer's RT right after Y was lost: user, 2026-11-06).
        g.burst_left = if d.trigger == Trigger::Melee && (pressed || g.burst_left > 0) { 1 } else { 0 };
        g.charge_start = None;
    } else {
        match d.trigger {
            Trigger::Melee => {
                // A pull late in a swing is kept for the next one (mashing RT swings at the strike
                // rate instead of losing most pulls; user, 2026-10-24: "the rt swing doesnt work").
                // Any pull while it isn't ready (a swing, or the weapon still coming out: the
                // Gravity Hammer's draw is 1.8 s) swings as soon as it is; pulls before the last
                // SWORD_BUFFER_SECS were lost (user, 2026-11-06: "hammer doesnt allow you to RT
                // unless crosshair is red first").
                if pressed && !g.ready(now) {
                    g.burst_left = 1;
                }
                if (pressed || g.burst_left > 0) && g.ready(now) {
                    g.burst_left = 0;
                    if g.battery <= 0.0 {
                        log("SWORD: no battery left");
                    } else {
                        // The Gravity Hammer's trigger plays its full swing (viewmodel.rs fire).
                        let anim = if d.class == "hammer" && d.anims.contains_key("melee_lunge_unaimed") { "melee_lunge_unaimed" } else { "melee_strike_1" };
                        let swing = d.anims.get(anim).copied().unwrap_or(0.6).max(0.4);
                        g.next_shot = Some(now + secs(swing));
                        combat::queue(Attack::Sword(g.w));
                        // The swing on screen (it only showed for B before).
                        g.firing = true;
                    }
                }
            }
            Trigger::Spew => {
                if down && g.can_fire(b) && g.ready(now) {
                    fire(g, false, dual);
                    g.next_shot = Some(now + secs(interval(b, g.rof_t)));
                } else if pressed && !g.can_fire(b) && !d.uses_battery() {
                    dry_fire(d);
                    wants_reload = true;
                }
            }
            Trigger::Latch => {
                if pressed && g.burst_left == 0 && g.ready(now) {
                    if g.can_fire(b) {
                        g.burst_left = b.shots_per_fire.max(1);
                    } else if !d.uses_battery() {
                        dry_fire(d);
                        wants_reload = true;
                    }
                }
                if g.burst_left > 0 && g.ready(now) {
                    if g.can_fire(b) {
                        fire(g, false, dual);
                        g.burst_left -= 1;
                        let gap = if g.burst_left > 0 {
                            interval(b, 1.0)
                        } else {
                            b.fire_recovery.max(if b.rof.1 > 0.01 { 1.0 / b.rof.1 } else { 0.0 }).max(0.03)
                        };
                        g.next_shot = Some(now + secs(gap));
                    } else {
                        g.burst_left = 0;
                    }
                }
            }
            Trigger::SpewCharge => {
                // The Spartan Laser: hold to charge, the beam fires by itself when full (user,
                // 2026-10-30: the lasers and the Target Locator "don't work"). Let go to charge again.
                let shot = d.alt.as_ref().unwrap_or(b);
                if !down {
                    g.charge_start = None;
                    g.burst_left = 0;
                } else if g.burst_left == 0 && g.ready(now) && g.can_fire(shot) {
                    let t0 = *g.charge_start.get_or_insert(now);
                    // While it charges: its aiming laser (the first barrel's tracer), ten a second.
                    if d.alt.is_some() && g.aim_next.is_none_or(|t| now >= t) {
                        g.aim_next = Some(now + secs(0.1));
                        combat::queue(Attack::Shot { weapon: g.w, alt: false, error_deg: 0.0 });
                    }
                    if now.duration_since(t0).as_secs_f32() >= d.charge_time.max(0.05) {
                        // Halo 3's laser shot is a burst of beams (5 x 17.4 = Reach's one 87).
                        for _ in 0..shot.shots_per_fire.max(1) {
                            fire(g, d.alt.is_some(), dual);
                        }
                        g.charge_start = None;
                        g.burst_left = 1;
                        g.next_shot = Some(now + secs(interval(shot, 0.0).max(0.3)));
                        log(&format!("{}: charged shot", d.name));
                    }
                } else if pressed && !g.can_fire(shot) && !d.uses_battery() {
                    dry_fire(d);
                    wants_reload = true;
                }
            }
            Trigger::ChargeRelease => {
                // Halo 4's Railgun (user, 2026-11-11: Halo 4's guns "super broken"; it fired its
                // empty first barrel): hold to charge for charge_time, let go to fire the rail bolt
                // (the alternate barrel); letting go early cancels; held CHARGED_HOLD_SECS past full
                // it fires by itself (Halo 4: Charged Time 0.5 s, Overcharged Action Discharge).
                const CHARGED_HOLD_SECS: f32 = 0.5;
                let shot = d.alt.as_ref().unwrap_or(b);
                let full = d.charge_time.max(0.05);
                let mut shoot = false;
                if !down {
                    g.burst_left = 0;
                    if let Some(t0) = g.charge_start.take() {
                        if now.duration_since(t0).as_secs_f32() >= full {
                            shoot = true;
                        } else {
                            log(&format!("{}: let go before the charge (cancelled)", d.name));
                        }
                    }
                } else if g.burst_left == 0 && g.ready(now) && g.can_fire(shot) {
                    let t0 = *g.charge_start.get_or_insert(now);
                    if now.duration_since(t0).as_secs_f32() >= full + CHARGED_HOLD_SECS {
                        shoot = true;
                        g.charge_start = None;
                        g.burst_left = 1; // fired while held: no new charge until let go
                    }
                } else if pressed && !g.can_fire(shot) && !d.uses_battery() {
                    dry_fire(d);
                    wants_reload = true;
                }
                if shoot && g.can_fire(shot) {
                    for _ in 0..shot.shots_per_fire.max(1) {
                        fire(g, d.alt.is_some(), dual);
                    }
                    g.next_shot = Some(now + secs(shot.fire_recovery.max(0.3)));
                    log(&format!("{}: charged shot", d.name));
                }
            }
            Trigger::Tether => {
                // Halo 4's Sticky Detonator: a pull fires a grenade that sticks where it lands; the
                // next pull sets it off (it went off on impact, like a grenade launcher's). Setting it
                // off works mid-reload too.
                if pressed && combat::detonate_tethered(g.w) {
                    log(&format!("{}: detonated", d.name));
                } else if pressed && g.ready(now) {
                    if g.can_fire(b) {
                        fire(g, false, dual);
                        g.next_shot = Some(now + secs(b.fire_recovery.max(0.3)));
                    } else if !d.uses_battery() {
                        dry_fire(d);
                        wants_reload = true;
                    }
                }
            }
            Trigger::Volley => {
                // Reach's Plasma Launcher (user, 2026-11-07: "not able to be charged like in
                // reach"; it fired one bolt per pull): holding loads a bolt at once and one more
                // every charge_time / 4 (3 s: 0.75 s each), up to four; letting go fires them in a
                // quick volley, each homing on the target under the reticle (combat.rs: guided
                // projectiles pick it when fired). The volley finishes even when its heat
                // overheats the gun (four bolts do, as in Reach); it vents after.
                const MAX_BOLTS: u32 = 4;
                const VOLLEY_GAP_SECS: f32 = 0.15;
                if down && g.burst_left == 0 && g.ready(now) && g.can_fire(b) {
                    let t0 = *g.charge_start.get_or_insert(now);
                    let per = (d.charge_time.max(0.4)) / MAX_BOLTS as f32;
                    let loaded = (1 + (now.duration_since(t0).as_secs_f32() / per) as u32).min(MAX_BOLTS);
                    if loaded != g.volley {
                        g.volley = loaded;
                        if loaded > 1 {
                            log(&format!("{}: {loaded} bolts loaded", d.name));
                        }
                    }
                } else if pressed && !g.can_fire(b) && g.burst_left == 0 {
                    log(&format!("{}: {}", d.name, if g.overheated { "venting" } else { "battery empty" }));
                }
                if !down && g.charge_start.take().is_some() && g.volley > 0 {
                    g.burst_left = g.volley;
                    log(&format!("{}: firing {} bolt{}", d.name, g.volley, if g.volley == 1 { "" } else { "s" }));
                    g.volley = 0;
                }
                if g.burst_left > 0 && g.ready(now) {
                    if g.battery > 0.0 {
                        fire(g, false, dual);
                        g.burst_left -= 1;
                        let gap = if g.burst_left > 0 { VOLLEY_GAP_SECS } else { b.fire_recovery.max(0.2) };
                        g.next_shot = Some(now + secs(gap));
                    } else {
                        g.burst_left = 0;
                    }
                }
            }
            Trigger::LatchAutofire => {
                // Plasma Pistol: a pull fires a bolt; keep holding to charge, release to fire the charged bolt.
                if pressed && g.ready(now) {
                    if g.can_fire(b) {
                        fire(g, false, dual);
                        g.next_shot = Some(now + secs(interval(b, 0.0)));
                        g.charge_start = Some(now);
                    } else if g.empty() {
                        log(&format!("{}: battery empty", d.name));
                    }
                }
                if released {
                    if let (Some(t), Some(alt)) = (g.charge_start.take(), d.alt.as_ref()) {
                        let held = now.duration_since(t).as_secs_f32();
                        if d.charge_time > 0.0 && held >= d.charge_time + CHARGE_GRACE_SECS && g.can_fire(alt) {
                            fire(g, true, dual);
                            g.next_shot = Some(now + secs(interval(alt, 0.0)));
                            log(&format!("{}: overcharged bolt", d.name));
                        }
                    }
                }
                if !down {
                    g.charge_start = None;
                }
            }
        }
    }

    // Spin-up and spread bloom follow continuous firing.
    let active = g.firing || (down && d.trigger == Trigger::Spew && !busy && g.can_fire(b));
    let step = |t: f32, up: f32, dn: f32| {
        if active { (t + dt / up.max(0.01)).min(1.0) } else { (t - dt / dn.max(0.01)).max(0.0) }
    };
    g.rof_t = if b.rof_heat > 0.0 {
        (g.heat / d.overheat.max(0.01)).clamp(0.0, 1.0).powf(b.rof_heat)
    } else {
        step(g.rof_t, b.rof_accel, b.rof_decel)
    };
    g.err_t = step(g.err_t, b.error_accel, b.error_decel);
    wants_reload
}

fn start_reload(l: &mut Loadout, now: Instant, why: &str) {
    if l.reload.is_some() || l.ready_until.is_some() {
        return;
    }
    let dual = l.left.is_some();
    let needs = |g: &Gun| {
        let d = g.def();
        !d.uses_battery() && g.mag < d.mag && g.reserve > 0
    };
    if !(needs(&l.right) || l.left.as_ref().is_some_and(needs)) {
        if l.right.reserve == 0 && !l.right.def().uses_battery() && l.right.mag == 0 {
            log(&format!("RELOAD: no {} ammo left", l.right.def().name));
        }
        return;
    }
    flush(l);
    l.zoom = 0;
    let d = l.right.def();
    if !dual {
        if let Some((enter, per, exit)) = d.shell_reload() {
            l.reload = Some(Reload::Shells { next: now + secs(enter + per), per: secs(per), exit: secs(exit) });
            crate::viewmodel::event(crate::viewmodel::Ev::ReloadShells);
            log(&format!("RELOAD: {} shell by shell [{}]", d.name, why));
            return;
        }
    }
    let t = d.reload_time(dual);
    l.reload = Some(Reload::Full { until: now + secs(t), dual });
    crate::viewmodel::event(crate::viewmodel::Ev::Reload { empty: l.right.mag == 0 });
    log(&format!("RELOAD: {}{} ({:.2} s) [{}]", d.name, if dual { " + left" } else { "" }, t, why));
}

fn finish_reload(g: &mut Gun) {
    let d = g.def();
    if d.uses_battery() {
        return;
    }
    let take = d.mag.saturating_sub(g.mag).min(g.reserve);
    g.mag += take;
    g.reserve -= take;
}

fn reload_tick(l: &mut Loadout, now: Instant) {
    match l.reload.take() {
        Some(Reload::Full { until, dual }) => {
            if now >= until {
                finish_reload(&mut l.right);
                if dual {
                    if let Some(g) = l.left.as_mut() {
                        finish_reload(g);
                    }
                }
                log(&format!("RELOAD: done ({})", describe(&l.right)));
            } else {
                l.reload = Some(Reload::Full { until, dual });
            }
        }
        Some(Reload::Shells { next, per, exit }) => {
            if now >= next {
                let d = l.right.def();
                let n = d.rounds_reloaded.max(1).min(l.right.reserve).min(d.mag.saturating_sub(l.right.mag));
                l.right.mag += n;
                l.right.reserve -= n;
                if l.right.mag >= d.mag || l.right.reserve == 0 {
                    l.ready_until = Some(now + exit);
                    log(&format!("RELOAD: done ({})", describe(&l.right)));
                } else {
                    l.reload = Some(Reload::Shells { next: now + per, per, exit });
                }
            } else {
                l.reload = Some(Reload::Shells { next, per, exit });
            }
        }
        None => {}
    }
}

fn do_switch(l: &mut Loadout, now: Instant) {
    if l.ready_until.is_some() {
        return;
    }
    flush(l);
    if l.right.def().support {
        drop_support(l, now, "Y");
        return;
    }
    // Halo 2: switching while dual wielding drops the left gun.
    if let Some(left) = l.left.take() {
        log(&format!("DUAL: dropped {} to switch weapons", left.def().name));
        l.dropped.push(left);
    }
    let Some(back) = l.back.take() else {
        log("WEAPON: nothing holstered to switch to");
        cancel_actions(l);
        return;
    };
    l.back = Some(std::mem::replace(&mut l.right, back));
    cancel_actions(l);
    l.ready_until = Some(now + secs(l.right.def().ready_time(false)));
    log(&format!("WEAPON: switched to {} ({})", l.right.def().name, describe(&l.right)));
}

/// Called every ~8 ms by the input thread. `mask`/`prev` are the Halo action bitmasks now and one
/// tick ago; `active` is true only during normal in-world gameplay.
pub fn update(mask: u32, prev: u32, active: bool, x_tap: bool, y_tap: bool) {
    let Ok(mut guard) = LOADOUT.lock() else { return };
    let Some(l) = guard.as_mut() else { return };
    let now = Instant::now();
    let dt = l.last_tick.map_or(0.0, |t| now.duration_since(t).as_secs_f32()).clamp(0.0, 0.1);
    l.last_tick = Some(now);
    HELD.store(l.right.w as u32 + 1, Ordering::Relaxed);

    if l.ready_until.is_some_and(|t| now >= t) {
        l.ready_until = None;
    }
    if l.throw_until.is_some_and(|t| now >= t) {
        l.throw_until = None;
    }
    reload_tick(l, now);
    apply_sword_hits(l);

    if !active {
        for g in [Some(&mut l.right), l.left.as_mut()].into_iter().flatten() {
            g.burst_left = 0;
            g.charge_start = None;
        }
        l.zoom = 0;
        flush(l);
        publish_zoom(l);
        combat::set_aim_weapon(None);
        return;
    }
    combat::set_aim_weapon(Some(l.right.w));
    // Talking with someone close (combat::talk_hold): no shots, grenades or blows.
    let (mask, prev) = if combat::talk_hold() {
        let quiet = !(FIRE | GRENADE | MELEE);
        (mask & quiet, prev & quiet)
    } else {
        (mask, prev)
    };

    let pressed = mask & !prev;
    let released = prev & !mask;
    let dual = l.left.is_some();

    // ---- discrete actions ----
    if y_tap {
        do_switch(l, now);
    }
    if x_tap {
        start_reload(l, now, "X");
    }
    if !dual && pressed & SWITCH_GRENADE != 0 {
        l.grenade_sel = 1 - l.grenade_sel;
        log(&format!("GRENADE: selected {}", if l.grenade_sel == 0 { "PLASMA" } else { "FRAG" }));
    }
    let support = l.right.def().support;
    if !dual && !support && pressed & GRENADE != 0 && l.grenade_ready.map_or(true, |t| now >= t) && l.ready_until.is_none() {
        let plasma = l.grenade_sel == 0;
        let count = if plasma { &mut l.plasma } else { &mut l.frag };
        if *count > 0 {
            *count -= 1;
            let remaining = *count;
            let throw = l.right.def().anims.get("throw_grenade").copied().unwrap_or(1.2);
            l.grenade_ready = Some(now + secs(throw));
            l.throw_until = Some(now + secs(throw * THROW_BLOCKS_FIRE));
            l.reload = None;
            l.zoom = 0;
            log(&format!("GRENADE: threw {} ({remaining} left)", if plasma { "PLASMA" } else { "FRAG" }));
            combat::queue(Attack::Grenade(plasma));
            crate::viewmodel::event(crate::viewmodel::Ev::Throw);
        } else {
            log(&format!("GRENADE: no {} grenades left", if plasma { "plasma" } else { "frag" }));
        }
    }
    if pressed & ZOOM != 0 && !dual {
        let levels = l.right.def().zoom_levels.min(2) as u8;
        if levels > 0 && l.ready_until.is_none() {
            l.zoom = (l.zoom + 1) % (levels + 1);
            log(&format!("ZOOM: level {} ({:.1}x)", l.zoom, l.right.def().zoom_factor(l.zoom)));
            // The scope's click in or out (user, 2026-11-07: "reach focus rifle zoom in ... no audio").
            let what = if l.zoom > 0 { "zoom_in" } else { "zoom_out" };
            crate::sound::play(&format!("weapon:{}:{what}", l.right.def().key), crate::sound::At::Head, 1.0);
            if l.zoom > 0 {
                l.reload = None;
            }
        }
    }
    // Halo 2: with the energy sword out, B is a sword swing like RT (its damage, its energy).
    // B used to do the plain bash: 116 instead of 495 and no energy used (user, 2026-10-24: "its
    // energy doesnt deplete with each hit"). An empty sword still bashes.
    // Not the Gravity Hammers: RT swings them (the slam and its gravity blast), B is a quick bash with
    // the hammer's butt, its melee_strike animation (user, 2026-11-13: "theres the RT that does the
    // hammer swing ... then theres b where you just bash with it (usually with the butt of the hammer)").
    let sword_b = pressed & MELEE != 0 && !dual && l.right.def().is_melee() && l.right.def().class != "hammer" && l.right.battery > 0.0;
    // Reach: melee held at an enemy's critical spot assassinates; a tap there still bashes.
    let mut bash = pressed & MELEE != 0 && !sword_b;
    // Every melee press can parry (combat.rs: a dagger parry's frames).
    if pressed & MELEE != 0 && !dual {
        combat::parry_start();
    }
    // The hold starts whenever B is down with the prompt up, not only on the press: pressed a
    // moment before the prompt showed, holding on did nothing (user, 2026-11-07: "assassinations
    // dont go off sometimes when holding b"). One per press.
    let b_held = mask & MELEE != 0;
    if !b_held {
        l.melee_spent = false;
    }
    let cooled = l.melee_ready.map_or(true, |t| now >= t);
    if !dual && !l.melee_spent && l.melee_hold.is_none() && (bash || (b_held && !l.right.def().is_melee())) && cooled && crate::assassinate::ready() {
        l.melee_hold = Some(now);
        bash = false;
    }
    if let Some(t) = l.melee_hold {
        if mask & MELEE == 0 {
            // Let go early: the bash it would have been.
            l.melee_hold = None;
            bash = true;
        } else if now.duration_since(t).as_secs_f32() >= crate::assassinate::HOLD_SECS {
            l.melee_hold = None;
            l.melee_spent = true;
            // No bash animation here: it played after the assassination's cutaway (user,
            // 2026-11-07: "melee animation plays after assassination is played"); the fallback
            // bash (nobody ready any more) sends its own (combat.rs).
            log("MELEE: held at a critical spot: assassination");
            l.reload = None;
            l.zoom = 0;
            l.melee_ready = Some(now + secs(MELEE_COOLDOWN_SECS));
            combat::queue(Attack::Assassinate);
        }
    }
    if bash {
        if dual {
            // Halo 2: no melee while dual wielding; B lets go of the left gun (user, 2026-10-24).
            if let Some(left) = l.left.take() {
                log(&format!("DUAL: dropped {} (melee while dual wielding)", left.def().name));
                l.dropped.push(left);
                l.reload = None;
            }
        } else if l.melee_ready.map_or(true, |t| now >= t) {
            log("MELEE: bash");
            crate::viewmodel::event(crate::viewmodel::Ev::Melee);
            l.reload = None;
            l.zoom = 0;
            l.melee_ready = Some(now + secs(MELEE_COOLDOWN_SECS));
            combat::queue(Attack::Melee);
        }
    }

    // ---- triggers ----
    let rt = (mask & FIRE != 0, pressed & FIRE != 0, released & FIRE != 0);
    let lt = (mask & GRENADE != 0, pressed & GRENADE != 0, released & GRENADE != 0);
    // A shell-by-shell reload stops as soon as you pull the trigger with something loaded.
    if rt.1 && matches!(l.reload, Some(Reload::Shells { .. })) && l.right.mag > 0 {
        l.reload = None;
        log("RELOAD: interrupted to fire");
    }
    let busy = l.reload.is_some() || l.ready_until.is_some() || l.throw_until.is_some();
    let mut reload_wanted = gun_tick(&mut l.right, rt.0, rt.1 || sword_b, rt.2, busy, dual, now, dt);
    if let Some(left) = l.left.as_mut() {
        reload_wanted |= gun_tick(left, lt.0, lt.1, lt.2, busy, true, now, dt);
    }
    // CE's Flamethrower roars while its trigger is held (a loop instead of a sound per shot).
    fire_loop(l.right.w, rt.0 && !busy && l.right.can_fire(&l.right.def().barrel));
    {
        let d = l.right.def();
        // Charging: the Spartan Lasers and Target Locator (hold to fire), the Plasma Launcher
        // loading its bolts, a Plasma Pistol held past its tap shot (0.2 s: a tap stays a tap).
        let held = l.right.charge_start.map(|t0| now.duration_since(t0).as_secs_f32());
        let charging = !busy
            && match d.trigger {
                Trigger::SpewCharge | Trigger::Volley | Trigger::ChargeRelease => held.is_some(),
                Trigger::LatchAutofire => held.is_some_and(|h| h > 0.2),
                _ => false,
            };
        let charge = held.filter(|_| charging).map(|h| h / d.charge_time.max(0.05));
        // Fired: the shot sets burst_left until the trigger is let go; let go early: it's 0.
        charge_sound(l.right.w, charge, l.right.burst_left == 0 && d.trigger == Trigger::SpewCharge);
    }
    if l.right.firing {
        crate::viewmodel::event(crate::viewmodel::Ev::Fire { left: false });
        if l.right.def().third_person {
            crate::thirdperson::note_fire();
        }
    }
    if l.left.as_ref().is_some_and(|g| g.firing) {
        crate::viewmodel::event(crate::viewmodel::Ev::Fire { left: true });
    }

    // Halo reloads by itself once a magazine runs dry (both guns when dual wielding).
    let dry = |g: &Gun| !g.def().uses_battery() && g.mag == 0 && g.reserve > 0;
    let auto = if dual {
        dry(&l.right) && l.left.as_ref().map_or(true, |g| g.mag == 0 || g.def().uses_battery())
    } else {
        dry(&l.right) && l.right.burst_left == 0
    };
    if (reload_wanted || auto) && !busy {
        start_reload(l, now, if auto { "magazine empty" } else { "trigger on empty" });
    }
    // Halo 3 puts a support weapon down once it's empty (they can't be reloaded).
    if support && l.right.empty() && l.right.reserve == 0 && l.right.burst_left == 0 && !rt.0 {
        flush(l);
        drop_support(l, now, "empty");
    }

    if !rt.0 && l.right.burst_left == 0 {
        flush_gun(&mut l.right, "right");
    }
    if let Some(g) = l.left.as_mut() {
        if !lt.0 {
            flush_gun(g, "left");
        }
    }
    publish_zoom(l);
}
