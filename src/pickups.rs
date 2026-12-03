//! Halo-style weapon and grenade pickups (stage 16).
//!
//! Enemies you kill sometimes drop a weapon or grenades; bosses always drop a rare weapon.
//! Walking over a weapon you already carry takes its ammo, walking over grenades picks them up.
//! Hold X near a weapon to swap it into your right hand (your old weapon drops at your feet); hold
//! Y near a dual-wieldable weapon, while holding one, to dual wield it.
//!
//! Everything here runs on the game thread, except `request_swap` / `request_dual`, which the
//! input thread calls when X / Y is held.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Instant,
};

use crate::{
    combat::{self, V3},
    h2data, log,
    weapons::{self, MAX_GRENADES},
};

// ---- Tuning ----

/// Chance that a normal enemy drops a weapon, and (separately) grenades, unless the pickups
/// settings file says otherwise (`weapon_chance=0.6`, `grenade_chance=0.25`, 0..1). User's choice
/// 2026-10-23: weapons drop twice as often as before (0.30).
const WEAPON_DROP_CHANCE: f32 = 0.60;
const GRENADE_DROP_CHANCE: f32 = 0.25;
/// Chance that a normal enemy drops a piece of Halo 3 equipment (abilities.rs; bosses always do).
const EQUIPMENT_DROP_CHANCE: f32 = 0.12;

/// (weapon, grenade) drop chances.
fn drop_chances() -> (f32, f32) {
    static C: std::sync::OnceLock<(f32, f32)> = std::sync::OnceLock::new();
    *C.get_or_init(|| {
        let text = std::fs::read_to_string(crate::paths::settings("pickups")).unwrap_or_default();
        let get = |k: &str, d: f32| {
            text.lines()
                .find_map(|l| l.split_once('=').filter(|(a, _)| a.trim() == k).and_then(|(_, v)| v.trim().parse::<f32>().ok()))
                .map_or(d, |v| v.clamp(0.0, 1.0))
        };
        let c = (get("weapon_chance", WEAPON_DROP_CHANCE), get("grenade_chance", GRENADE_DROP_CHANCE));
        log(&format!("PICKUP: drop chances: weapon {:.0}%, grenades {:.0}% (bosses always drop a weapon)", c.0 * 100.0, c.1 * 100.0));
        c
    })
}
/// Relative odds for a normal enemy's weapon drop, by weapon key: the harder a gun hits, the rarer
/// it drops (user, 2026-10-24: "make the weapons that deal the more damage a lower drop rate"), in
/// tiers by Halo 2's damage (weapons.txt: per hit and per second): pistols and the SMG, the plasma
/// rifles and Needler, the precision rifles, the shotgun and Brute Shot, the snipers, the heavy
/// weapons. The energy sword keeps the rate the user tuned (14%).
const NORMAL_WEIGHTS: &[(&str, f32)] = &[
    ("magnum", 20.0),
    ("plasma_pistol", 20.0),
    ("smg", 18.0),
    ("needler", 14.0),
    ("plasma_rifle", 14.0),
    ("brute_plasma_rifle", 12.0),
    ("battle_rifle", 10.0),
    ("carbine", 10.0),
    ("shotgun", 5.0),
    ("brute_shot", 4.0),
    ("sniper_rifle", 2.5),
    ("beam_rifle", 2.5),
    ("rocket_launcher", 1.2),
    ("fuel_rod", 1.2),
    // Other games' guns (only drop when Setup built them from the player's Master Chief Collection).
    // Halo CE's pistol hits twice as hard as Halo 2's Magnum: the precision rifles' tier.
    ("ce_pistol", 10.0),
    // The rest of CE's at their Halo 2 counterparts' rates (the Flamethrower with the Brute Shot).
    ("ce_plasma_pistol", 20.0),
    ("ce_assault_rifle", 18.0),
    ("ce_needler", 14.0),
    ("ce_plasma_rifle", 14.0),
    ("ce_shotgun", 5.0),
    ("ce_flamethrower", 4.0),
    ("ce_sniper_rifle", 2.5),
    ("ce_rocket_launcher", 1.2),
    ("ce_fuel_rod", 1.2),
    // 1 -> 12 -> 30 -> 22 (user, 2026-10-24: "make the energy sword spawn more often", "i cannot get
    // the energy sword to drop", then "fully charged, balance it with making the sword spawn slightly
    // less"): 13% of weapon drops. 22 -> 34 with CE's guns added, to keep that share; with Halo 3's,
    // Halo 2's 50 + Halo 3's 14 keep "an energy sword" at 13%.
    ("energy_sword", 50.0),
    // Halo 3 (2026-10-25), in the same tiers; its turrets and flamethrower as rare as a shotgun.
    ("h3_magnum", 20.0),
    ("h3_plasma_pistol", 20.0),
    ("h3_assault_rifle", 18.0),
    ("h3_smg", 18.0),
    ("h3_needler", 14.0),
    ("h3_spiker", 14.0),
    ("h3_plasma_rifle", 14.0),
    ("h3_brute_plasma_rifle", 12.0),
    ("h3_battle_rifle", 10.0),
    ("h3_carbine", 10.0),
    ("h3_mauler", 6.0),
    ("h3_sentinel_beam", 6.0),
    ("h3_shotgun", 5.0),
    ("h3_brute_shot", 4.0),
    ("h3_gravity_hammer", 4.0),
    ("h3_machinegun_turret", 3.0),
    ("h3_plasma_cannon", 3.0),
    ("h3_flamethrower", 3.0),
    ("h3_sniper_rifle", 2.5),
    ("h3_beam_rifle", 2.5),
    ("h3_missile_pod", 1.5),
    ("h3_rocket_launcher", 1.2),
    ("h3_fuel_rod", 1.2),
    ("h3_spartan_laser", 1.0),
    ("h3_energy_sword", 14.0),
    // ODST's two (2026-10-25): the silenced SMG like an SMG, the silenced Magnum (headshots) a bit rarer.
    ("odst_smg", 16.0),
    ("odst_magnum", 12.0),
    // Reach (2026-10-30), in the same tiers; its Magnum (a headshot pistol) a bit rarer. Its sword's
    // 27 keeps "an energy sword" at 13% of weapon drops with every game's guns in.
    ("reach_plasma_pistol", 20.0),
    ("reach_assault_rifle", 18.0),
    ("reach_magnum", 14.0),
    ("reach_needler", 14.0),
    ("reach_spiker", 14.0),
    ("reach_plasma_rifle", 14.0),
    ("reach_plasma_repeater", 14.0),
    ("reach_dmr", 10.0),
    ("reach_needle_rifle", 10.0),
    ("reach_shotgun", 5.0),
    ("reach_grenade_launcher", 4.0),
    ("reach_concussion_rifle", 4.0),
    ("reach_gravity_hammer", 4.0),
    ("reach_machinegun_turret", 3.0),
    ("reach_plasma_turret", 3.0),
    ("reach_sniper_rifle", 2.5),
    ("reach_focus_rifle", 2.5),
    ("reach_plasma_launcher", 1.5),
    ("reach_rocket_launcher", 1.2),
    ("reach_fuel_rod", 1.2),
    ("reach_spartan_laser", 1.0),
    ("reach_target_locator", 1.0),
    ("reach_energy_sword", 27.0),
    // Halo 4 (2026-11-11), in the same tiers; its sword's 27 keeps "an energy sword" at 13%.
    ("h4_plasma_pistol", 20.0),
    ("h4_assault_rifle", 18.0),
    ("h4_suppressor", 16.0),
    ("h4_magnum", 14.0),
    ("h4_boltshot", 14.0),
    ("h4_needler", 14.0),
    ("h4_battle_rifle", 10.0),
    ("h4_dmr", 10.0),
    ("h4_covenant_carbine", 10.0),
    ("h4_light_rifle", 10.0),
    ("h4_saw", 6.0),
    ("h4_shotgun", 5.0),
    ("h4_scattershot", 5.0),
    ("h4_concussion_rifle", 4.0),
    ("h4_sticky_detonator", 4.0),
    ("h4_gravity_hammer", 4.0),
    ("h4_machinegun_turret", 3.0),
    ("h4_sniper_rifle", 2.5),
    ("h4_beam_rifle", 2.5),
    ("h4_binary_rifle", 2.5),
    ("h4_railgun", 2.0),
    ("h4_rocket_launcher", 1.2),
    ("h4_fuel_rod", 1.2),
    ("h4_incineration_cannon", 1.0),
    ("h4_spartan_laser", 1.0),
    ("h4_target_designator", 1.0),
    ("h4_energy_sword", 27.0),
];
/// Bosses always drop one of these; the heaviest hitters (Rocket Launcher, Fuel Rod) least often.
const BOSS_WEIGHTS: &[(&str, f32)] = &[
    ("shotgun", 25.0),
    ("sniper_rifle", 20.0),
    ("beam_rifle", 20.0),
    ("energy_sword", 25.0),
    ("rocket_launcher", 10.0),
    ("fuel_rod", 10.0),
    ("h3_shotgun", 12.0),
    ("h3_sniper_rifle", 10.0),
    ("h3_energy_sword", 10.0),
    ("h3_gravity_hammer", 10.0),
    ("h3_rocket_launcher", 5.0),
    ("h3_spartan_laser", 5.0),
    ("h3_missile_pod", 5.0),
    ("h3_machinegun_turret", 5.0),
    ("reach_shotgun", 12.0),
    ("reach_sniper_rifle", 10.0),
    ("reach_energy_sword", 10.0),
    ("reach_gravity_hammer", 10.0),
    ("reach_rocket_launcher", 5.0),
    ("reach_spartan_laser", 5.0),
    ("reach_focus_rifle", 5.0),
    ("reach_plasma_launcher", 5.0),
    ("h4_shotgun", 12.0),
    ("h4_sniper_rifle", 10.0),
    ("h4_energy_sword", 10.0),
    ("h4_gravity_hammer", 10.0),
    ("h4_rocket_launcher", 5.0),
    ("h4_spartan_laser", 5.0),
    ("h4_binary_rifle", 5.0),
    ("h4_railgun", 5.0),
    ("h4_incineration_cannon", 5.0),
];
/// Team number used by bosses.
const BOSS_TEAM: u8 = 7;
/// Dropped weapons hold this share of a full magazine / starting reserve / battery.
const DROP_MAG_SHARE: (f32, f32) = (0.5, 1.0);
const DROP_RESERVE_SHARE: (f32, f32) = (0.25, 0.75);
const DROP_BATTERY_SHARE: (f32, f32) = (0.4, 0.9);
/// Walk-over pickup reach (horizontal, vertical).
const WALK_REACH: (f32, f32) = (1.2, 2.0);
/// Hold-to-pick-up reach and how close to the view centre the pickup must be.
const SWAP_REACH: f32 = 2.5;
const SWAP_CONE_DEG: f32 = 40.0;
/// Pickups disappear after this long.
const LIFETIME_SECS: f32 = 1800.0;
/// Oldest pickup is removed beyond this many.
const MAX_PICKUPS: usize = 128;
/// A drop looks for the ground under it this often until it finds it (the ground under a far
/// drop may not be loaded yet).
const SETTLE_RETRY_SECS: f32 = 0.5;
/// A resting drop checks the ground under it this often (what it lay on can go: it falls again).
const RECHECK_SECS: f32 = 1.0;
/// The ground is looked for from this high over the drop (higher, a branch or a ledge over where an
/// enemy died caught the gun, which then hung in the air).
const PROBE_UP: f32 = 0.5;
const GRAVITY: f32 = 9.8;
/// Pickups farther than this aren't drawn.
const DRAW_DISTANCE: f32 = 40.0;

// ---- State ----

#[derive(Clone, Copy)]
pub enum Kind {
    /// Weapon index, rounds in the magazine (battery weapons: battery in per-mille), reserve.
    Weapon { weapon: usize, mag: u32, reserve: u32 },
    Grenades { frag: u32, plasma: u32 },
    /// Halo 3 equipment (abilities.rs ITEMS index): one use, carried until used.
    Equipment { item: u8 },
}

struct Pickup {
    kind: Kind,
    pos: V3,
    born: Instant,
    /// Resting on the ground.
    settled: bool,
    /// Last look for the ground.
    tried: Option<Instant>,
    /// Falling speed (m/s, down).
    fall: f32,
    /// Its name for both games in co-op (net.rs), and whether this game made it.
    id: u64,
    local: bool,
}

static ENABLED: AtomicBool = AtomicBool::new(false);
static PICKUPS: Mutex<Vec<Pickup>> = Mutex::new(Vec::new());
/// Set by the input thread when X / Y is held near an offered weapon.
static SWAP_REQUESTED: AtomicBool = AtomicBool::new(false);
static DUAL_REQUESTED: AtomicBool = AtomicBool::new(false);
/// Weapon offered by the hold-X prompt / the hold-Y dual-wield prompt, or u32::MAX for none.
static PROMPT_WEAPON: AtomicU32 = AtomicU32::new(u32::MAX);
static PROMPT_DUAL: AtomicU32 = AtomicU32::new(u32::MAX);

/// A pickup for the HUD to draw.
#[derive(Clone, Copy)]
pub struct Marker {
    pub kind: Kind,
    pub pos: V3,
    /// Seconds since it dropped.
    pub age: f32,
}

static MARKERS: Mutex<Vec<Marker>> = Mutex::new(Vec::new());

pub fn enable() {
    drop_chances();
    ENABLED.store(true, Ordering::Relaxed);
    log("PICKUP: weapon and grenade drops enabled.");
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// True while a weapon you could pick up is in reach (hold X picks it up instead of the game's
/// use-item).
pub fn swap_available() -> bool {
    enabled() && PROMPT_WEAPON.load(Ordering::Relaxed) != u32::MAX
}

/// True while a weapon you could dual wield is in reach (hold Y dual wields instead of interact).
pub fn dual_available() -> bool {
    enabled() && PROMPT_DUAL.load(Ordering::Relaxed) != u32::MAX
}

fn prompt(a: &AtomicU32) -> Option<usize> {
    match a.load(Ordering::Relaxed) {
        u32::MAX => None,
        w => Some(w as usize),
    }
}

/// Weapon offered by the hold-X prompt, for the HUD.
pub fn prompt_weapon() -> Option<usize> {
    prompt(&PROMPT_WEAPON)
}

/// Weapon offered by the hold-Y dual-wield prompt, for the HUD.
pub fn prompt_dual() -> Option<usize> {
    prompt(&PROMPT_DUAL)
}

/// Called by the input thread when X has been held long enough.
pub fn request_swap() {
    SWAP_REQUESTED.store(true, Ordering::Relaxed);
}

/// Called by the input thread when Y has been held long enough.
pub fn request_dual() {
    DUAL_REQUESTED.store(true, Ordering::Relaxed);
}

/// Snapshot for the HUD. None if the list is busy this frame.
pub fn markers() -> Option<Vec<Marker>> {
    Some(MARKERS.try_lock().ok()?.clone())
}

// ---- Drops ----

fn pick_weighted(weights: &[(&str, f32)]) -> Option<usize> {
    let known: Vec<(usize, f32)> = weights
        .iter()
        .filter_map(|(k, w)| Some((h2data::weapon_index(k)?, *w)))
        .collect();
    let total: f32 = known.iter().map(|(_, w)| w).sum();
    if total <= 0.0 {
        return None;
    }
    let mut r = combat::rand01() * total;
    for (i, w) in &known {
        if r < *w {
            return Some(*i);
        }
        r -= w;
    }
    known.last().map(|(i, _)| *i)
}

fn share(full: u32, range: (f32, f32)) -> u32 {
    let k = range.0 + (range.1 - range.0) * combat::rand01();
    ((full as f32) * k).round().max(1.0) as u32
}

/// Guns per row of the test range, the gap between guns in a row, and between rows (m).
const RANGE_PER_ROW: usize = 12;
const RANGE_SPACING: f32 = 1.1;
const RANGE_ROW_GAP: f32 = 1.5;

/// The test range: every gun (or one game's), full magazine and reserve, in rows across the view
/// starting 2.5 m ahead, game by game (Halo 2, CE, Halo 3, ODST, Reach) with a wider gap between
/// games. Returns how many were laid out.
fn drop_all(list: &mut Vec<Pickup>, feet: V3, dir: V3, only: Option<&str>, now: Instant) -> usize {
    let l = (dir[0] * dir[0] + dir[2] * dir[2]).sqrt().max(1e-4);
    let (fx, fz) = (dir[0] / l, dir[2] / l);
    let (sx, sz) = (-fz, fx);
    let mut row = 0.0f32;
    let mut count = 0;
    for game in ["h2", "ce", "h3", "odst", "reach", "h4"] {
        if only.is_some_and(|g| g != game) {
            continue;
        }
        let guns: Vec<usize> = weapons::defs().iter().enumerate().filter(|(_, d)| d.game == game).map(|(i, _)| i).collect();
        if guns.is_empty() {
            continue;
        }
        for chunk in guns.chunks(RANGE_PER_ROW) {
            let ahead = 2.5 + row * RANGE_ROW_GAP;
            for (k, &w) in chunk.iter().enumerate() {
                let side = (k as f32 - (chunk.len() - 1) as f32 / 2.0) * RANGE_SPACING;
                let pos = [feet[0] + fx * ahead + sx * side, feet[1] + 0.5, feet[2] + fz * ahead + sz * side];
                let d = weapons::def(w);
                let kind = if d.is_melee() || d.uses_battery() {
                    Kind::Weapon { weapon: w, mag: 1000, reserve: 0 }
                } else {
                    Kind::Weapon { weapon: w, mag: d.mag, reserve: d.reserve_start.max(d.mag) }
                };
                list.push(Pickup { kind, pos, born: now, settled: false, tried: None, fall: 0.0, id: new_id(), local: true });
                count += 1;
            }
            row += 1.0;
        }
        row += 0.6;
    }
    count
}

fn weapon_drop(weapon: usize) -> Kind {
    let d = weapons::def(weapon);
    // The energy sword always drops fully charged (user, 2026-10-24).
    if d.is_melee() {
        return Kind::Weapon { weapon, mag: 1000, reserve: 0 };
    }
    if d.uses_battery() {
        Kind::Weapon { weapon, mag: share(1000, DROP_BATTERY_SHARE), reserve: 0 }
    } else {
        Kind::Weapon {
            weapon,
            mag: share(d.mag, DROP_MAG_SHARE),
            reserve: share(d.reserve_start.max(d.mag), DROP_RESERVE_SHARE),
        }
    }
}

fn add(kind: Kind, pos: V3) {
    let Ok(mut list) = PICKUPS.lock() else { return };
    if list.len() >= MAX_PICKUPS {
        list.remove(0);
    }
    list.push(Pickup { kind, pos, born: Instant::now(), settled: false, tried: None, fall: 0.0, id: new_id(), local: true });
}

/// The physics space moved by `d` (origin.rs): every pickup moves with it.
pub fn shift(d: V3) {
    if let Ok(mut list) = PICKUPS.lock() {
        for p in list.iter_mut() {
            p.pos = [p.pos[0] + d[0], p.pos[1] + d[1], p.pos[2] + d[2]];
        }
    }
}

fn describe(kind: &Kind) -> String {
    match kind {
        Kind::Weapon { weapon, mag, reserve } => {
            let d = weapons::def(*weapon);
            if d.uses_battery() {
                format!("{} (battery {:.0}%)", d.name, *mag as f32 / 10.0)
            } else {
                format!("{} ({} + {})", d.name, mag, reserve)
            }
        }
        Kind::Grenades { frag, plasma } => format!("grenades ({frag} frag, {plasma} plasma)"),
        Kind::Equipment { item } => format!("{} (Halo 3 equipment)", crate::abilities::ITEMS[*item as usize % crate::abilities::ITEMS.len()].name),
    }
}

/// A new pickup's name: random, so the two games' never clash (net.rs).
fn new_id() -> u64 {
    use std::sync::atomic::AtomicU64;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let seed = NEXT.fetch_add(1, Ordering::Relaxed);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    (t ^ (std::process::id() as u64) << 40).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ seed
}

/// Pickups told to the partners (or heard from them), to tell them when they go.
static SHARED: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// A partner's pickup (net.rs): here too, falling to the ground here.
pub fn net_add(id: u64, kind: Kind, pos: V3) {
    let Ok(mut list) = PICKUPS.lock() else { return };
    if list.iter().any(|p| p.id == id) {
        return;
    }
    if list.len() >= MAX_PICKUPS {
        list.remove(0);
    }
    log(&format!("PICKUP: a partner's {}", describe(&kind)));
    list.push(Pickup { kind, pos: [pos[0], pos[1] + 0.3, pos[2]], born: Instant::now(), settled: false, tried: None, fall: 0.0, id, local: false });
    if let Ok(mut s) = SHARED.lock() {
        s.push(id);
    }
}

/// A partner's pickup went (taken by them, or gone): gone here too.
pub fn net_remove(id: u64) {
    if let Ok(mut s) = SHARED.lock() {
        s.retain(|x| *x != id);
    }
    if let Ok(mut list) = PICKUPS.lock() {
        list.retain(|p| p.id != id);
    }
}

/// New pickups made here go to the partners; shared ones that went, too.
fn share_pickups(list: &[Pickup]) {
    let Ok(mut shared) = SHARED.try_lock() else { return };
    let new: Vec<&Pickup> = list.iter().filter(|p| p.local && !shared.contains(&p.id)).collect();
    for p in new {
        match p.kind {
            Kind::Weapon { weapon, mag, reserve } => crate::net::pickup_added(p.id, Some(&weapons::def(weapon).key), 0, 0, mag, reserve, p.pos),
            Kind::Grenades { frag, plasma } => crate::net::pickup_added(p.id, None, frag, plasma, 0, 0, p.pos),
            // Not shared with co-op partners yet.
            Kind::Equipment { .. } => {}
        }
        shared.push(p.id);
    }
    let gone: Vec<u64> = shared.iter().copied().filter(|id| !list.iter().any(|p| p.id == *id)).collect();
    for id in gone {
        crate::net::pickup_gone(id);
        shared.retain(|x| *x != id);
    }
}

/// A gun dropped where an invader died (invaders.rs), as in Halo's multiplayer.
pub fn drop_gun(weapon: usize, at: V3) {
    if !enabled() {
        return;
    }
    let kind = weapon_drop(weapon);
    log(&format!("PICKUP: an invader dropped {}", describe(&kind)));
    add(kind, at);
}

/// Called by combat when one of your attacks kills an enemy.
pub fn on_kill(feet: V3, team: u8) {
    if !enabled() {
        return;
    }
    let boss = team == BOSS_TEAM;
    let base = feet;
    let weights = if boss { BOSS_WEIGHTS } else { NORMAL_WEIGHTS };
    let (weapon_chance, grenade_chance) = drop_chances();
    if boss || combat::rand01() < weapon_chance {
        if let Some(weapon) = pick_weighted(weights) {
            let kind = weapon_drop(weapon);
            log(&format!("PICKUP: enemy dropped {}", describe(&kind)));
            add(kind, base);
        }
    }
    // Halo 3 equipment, now and then (bosses always), one item.
    if boss || combat::rand01() < EQUIPMENT_DROP_CHANCE {
        let item = ((combat::rand01() * crate::abilities::ITEMS.len() as f32) as usize).min(crate::abilities::ITEMS.len() - 1);
        let kind = Kind::Equipment { item: item as u8 };
        log(&format!("PICKUP: enemy dropped {}", describe(&kind)));
        add(kind, [base[0] - 0.5, base[1], base[2] - 0.3]);
    }
    if boss || combat::rand01() < grenade_chance {
        let count = if combat::rand01() < 0.5 { 1 } else { 2 };
        let kind = if combat::rand01() < 0.5 {
            Kind::Grenades { frag: count.min(MAX_GRENADES), plasma: 0 }
        } else {
            Kind::Grenades { frag: 0, plasma: count.min(MAX_GRENADES) }
        };
        log(&format!("PICKUP: enemy dropped {}", describe(&kind)));
        // Slightly apart from any weapon drop so both are visible.
        add(kind, [base[0] + 0.5, base[1], base[2] + 0.3]);
    }
}

// ---- Per-frame work (game thread) ----

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn len(a: V3) -> f32 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

/// `eye` and `dir` are the player's view; `feet` is the player's position.
pub fn tick(eye: V3, dir: V3, feet: V3) {
    if !enabled() {
        return;
    }
    let Ok(mut list) = PICKUPS.lock() else { return };
    let now = Instant::now();
    list.retain(|p| now.duration_since(p.born).as_secs_f32() < LIFETIME_SECS);
    // Drops fall to the ground under them with gravity (an enemy can die in the air, on a slope or
    // as a big creature whose position isn't at its feet), and a resting one falls again when what
    // it lay on goes (user, 2026-11-13: "add gravity to the weapons cause we still have some guns
    // that float in the air a bit"). The ground is looked for from just over the drop; while it
    // hasn't loaded the drop waits where it is.
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let dt = LAST.lock().ok().and_then(|mut l| l.replace(now)).map_or(0.0, |t| now.duration_since(t).as_secs_f32()).min(0.1);
    for p in list.iter_mut() {
        let wait = if p.settled { RECHECK_SECS } else { SETTLE_RETRY_SECS };
        let falling = !p.settled && p.fall > 0.0;
        if !falling && p.tried.is_some_and(|t| now.duration_since(t).as_secs_f32() < wait) {
            continue;
        }
        p.tried = Some(now);
        let Some(g) = combat::cast([p.pos[0], p.pos[1] + PROBE_UP, p.pos[2]], [0.0, -(PROBE_UP + 40.0), 0.0]) else {
            continue;
        };
        let gap = p.pos[1] - g[1];
        if p.settled {
            if gap > 0.05 {
                p.settled = false; // what it lay on is gone: falls
                p.fall = 0.0;
            } else if gap < -0.02 {
                p.pos[1] = g[1]; // the ground under it loaded higher
            }
            continue;
        }
        if gap <= 0.02 {
            p.pos = [p.pos[0], g[1], p.pos[2]];
            p.settled = true;
            p.fall = 0.0;
            continue;
        }
        p.fall = (p.fall + GRAVITY * dt.max(1.0 / 60.0)).min(30.0);
        p.pos[1] = (p.pos[1] - p.fall * dt.max(1.0 / 60.0)).max(g[1]);
        if p.pos[1] <= g[1] + 0.001 {
            p.settled = true;
            p.fall = 0.0;
        }
    }

    // Test hook: the "droptest" settings file drops the gun it names (by key, e.g. ce_pistol; empty:
    // the SMG) 2 m ahead, then is deleted. "all" lays out every gun (user, 2026-10-30: "i want to have
    // every weapon dropped in front of me to test"), "all:h3" one game's.
    let test = crate::paths::request("droptest");
    if std::path::Path::new(&test).exists() {
        let want = std::fs::read_to_string(&test).unwrap_or_default().trim().to_string();
        let _ = std::fs::remove_file(&test);
        if let Some(key) = want.strip_prefix("equip:give:") {
            // "equip:give:<key>": straight into Chief's hands (scripted tests).
            match crate::abilities::ITEMS.iter().position(|i| i.key == key) {
                Some(i) => {
                    crate::abilities::drop_carried();
                    crate::abilities::carry(i);
                }
                None => log(&format!("PICKUP: test give: no item called {key}")),
            }
        } else if let Some(key) = want.strip_prefix("equip:") {
            // "equip:<key>" drops that Halo 3 item 2.5 m ahead. "equip:all" lays out every throwable in a
            // row 2.5 m BEHIND Chief (the guns' rows start 2.5 m ahead: user, 2026-11-27: "can you add the
            // throwables to the drop every weapon bat?"): the 11 Halo 3 items, a pile of frag grenades at
            // one end and plasma grenades at the other.
            let items = &crate::abilities::ITEMS;
            let all = key == "all";
            let picks: Vec<usize> = if all { (0..items.len()).collect() } else { items.iter().position(|i| i.key == key).into_iter().collect() };
            if picks.is_empty() {
                log(&format!("PICKUP: test equip: no item called {key}"));
            }
            let l = (dir[0] * dir[0] + dir[2] * dir[2]).sqrt().max(1e-4);
            let fwd = [dir[0] / l, 0.0, dir[2] / l];
            let side = [fwd[2], 0.0, -fwd[0]];
            let ahead = if all { -2.5 } else { 2.5 };
            let at = |off: f32| [feet[0] + fwd[0] * ahead + side[0] * off, feet[1] + 0.5, feet[2] + fwd[2] * ahead + side[2] * off];
            let n = picks.len() as f32;
            for (k, i) in picks.into_iter().enumerate() {
                let off = (k as f32 - (n - 1.0) / 2.0) * 0.8;
                list.push(Pickup { kind: Kind::Equipment { item: i as u8 }, pos: at(off), born: now, settled: false, tried: None, fall: 0.0, id: new_id(), local: true });
                log(&format!("PICKUP: test drop {}", items[i].name));
            }
            if all {
                let end = (n + 1.0) / 2.0 * 0.8 + 0.4;
                for (off, kind) in [(-end, Kind::Grenades { frag: MAX_GRENADES, plasma: 0 }), (end, Kind::Grenades { frag: 0, plasma: MAX_GRENADES })] {
                    list.push(Pickup { kind, pos: at(off), born: now, settled: false, tried: None, fall: 0.0, id: new_id(), local: true });
                }
                log(&format!("PICKUP: test range: {} Halo 3 items and frag / plasma grenades laid out behind Chief", n));
                crate::tester::say("Throwables dropped behind you");
            }
        } else if let Some(key) = want.strip_prefix("give:") {
            // "give:<key>": straight into the right hand with full ammo, the old gun discarded
            // (for scripted tests; dropped guns at your feet would win the next pickup).
            match h2data::weapon_index(key) {
                Some(w) => {
                    let d = weapons::def(w);
                    let (mag, reserve) = if d.is_melee() || d.uses_battery() { (1000, 0) } else { (d.mag, d.reserve_start.max(d.mag)) };
                    let _ = weapons::swap_in(w, mag, reserve);
                    log(&format!("PICKUP: test give {key}"));
                }
                None => log(&format!("PICKUP: test give: no gun called {key}")),
            }
        } else if want == "all" || want.starts_with("all:") {
            let only = want.strip_prefix("all:");
            let n = drop_all(&mut list, feet, dir, only, now);
            log(&format!("PICKUP: test range: {n} guns laid out ahead ({})", only.unwrap_or("every game")));
            crate::tester::say(format!("{n} guns dropped ahead of you"));
        } else if let Some(w) = h2data::weapon_index(if want.is_empty() { "smg" } else { &want }) {
            let pos = [feet[0] + dir[0] * 2.0, feet[1] + 0.5, feet[2] + dir[2] * 2.0];
            log(&format!("PICKUP: test drop at ({:.1}, {:.1}, {:.1})", pos[0], pos[1], pos[2]));
            list.push(Pickup { kind: weapon_drop(w), pos, born: now, settled: false, tried: None, fall: 0.0, id: new_id(), local: true });
        }
    }

    // Guns the weapon logic let go of (switching weapons while dual wielding).
    for (i, (weapon, mag, reserve)) in weapons::take_dropped().into_iter().enumerate() {
        let k = Kind::Weapon { weapon, mag, reserve };
        log(&format!("PICKUP: dropped {}", describe(&k)));
        list.push(Pickup { kind: k, pos: [feet[0] + 0.4 * i as f32, feet[1], feet[2] + 0.4], born: now, settled: false, tried: None, fall: 0.0, id: new_id(), local: true });
    }

    // Walk-over pickups: ammo for weapons you carry, and grenades.
    let mut i = 0;
    while i < list.len() {
        let d = sub(list[i].pos, feet);
        let flat = (d[0] * d[0] + d[2] * d[2]).sqrt();
        let in_reach = flat <= WALK_REACH.0 && d[1].abs() <= WALK_REACH.1;
        let mut remove = false;
        if in_reach {
            match &mut list[i].kind {
                Kind::Grenades { frag, plasma } => {
                    let (tf, tp) = weapons::add_grenades(*frag, *plasma);
                    if tf + tp > 0 {
                        log(&format!("PICKUP: took {tf} frag, {tp} plasma"));
                    }
                    *frag -= tf;
                    *plasma -= tp;
                    remove = *frag == 0 && *plasma == 0;
                }
                // Halo 3 equipment: taken when Chief carries none (Halo 3: one at a time).
                Kind::Equipment { item } => {
                    remove = crate::abilities::carry(*item as usize);
                }
                Kind::Weapon { weapon, mag, reserve } => {
                    if let Some((m, r)) = weapons::take_ammo(*weapon, *mag, *reserve) {
                        *mag = m;
                        *reserve = r;
                        // An emptied magazine gun is gone; a drained sword too.
                        remove = m == 0 && r == 0;
                    }
                }
            }
        }
        if remove {
            list.remove(i);
        } else {
            i += 1;
        }
    }

    // The prompts: the closest weapon in front of you. Hold X offers anything you don't already
    // carry; hold Y offers a second dual-wieldable gun (even a copy of the one in your hand).
    let carried = weapons::carried();
    let cos_limit = SWAP_CONE_DEG.to_radians().cos();
    let mut offer: Option<(usize, f32)> = None;
    let mut dual: Option<(usize, f32)> = None;
    for (idx, p) in list.iter().enumerate() {
        let Kind::Weapon { weapon, .. } = p.kind else { continue };
        let to = sub(p.pos, eye);
        let dist = len(to);
        if dist > SWAP_REACH + 1.6 {
            continue;
        }
        let flat = len(sub(p.pos, feet));
        if flat > SWAP_REACH + 0.5 {
            continue;
        }
        let facing = if dist > 1e-3 { (to[0] * dir[0] + to[1] * dir[1] + to[2] * dir[2]) / dist } else { 1.0 };
        if facing < cos_limit && flat > 1.0 {
            continue;
        }
        let have = carried.is_some_and(|(r, l, b)| r == weapon || l == Some(weapon) || b == Some(weapon));
        if !have && offer.map_or(true, |(_, d)| flat < d) {
            offer = Some((idx, flat));
        }
        if weapons::can_dual(weapon) && dual.map_or(true, |(_, d)| flat < d) {
            dual = Some((idx, flat));
        }
    }
    let weapon_at = |o: Option<(usize, f32)>| {
        o.map_or(u32::MAX, |(idx, _)| match list[idx].kind {
            Kind::Weapon { weapon, .. } => weapon as u32,
            Kind::Grenades { .. } | Kind::Equipment { .. } => u32::MAX,
        })
    };
    PROMPT_WEAPON.store(weapon_at(offer), Ordering::Relaxed);
    PROMPT_DUAL.store(weapon_at(dual), Ordering::Relaxed);

    // Hold X: swap into the right hand.
    if SWAP_REQUESTED.swap(false, Ordering::Relaxed) {
        if let Some((idx, _)) = offer {
            if let Kind::Weapon { weapon, mag, reserve } = list[idx].kind {
                let pos = list[idx].pos;
                list.remove(idx);
                for (k, (w, m, r)) in weapons::swap_in(weapon, mag, reserve).into_iter().enumerate() {
                    // Your old weapon drops at your feet, Halo-style.
                    list.push(Pickup {
                        kind: Kind::Weapon { weapon: w, mag: m, reserve: r },
                        pos: [pos[0] + 0.4 * k as f32, feet[1], pos[2]],
                        born: now,
                        settled: false,
                        tried: None,
                        fall: 0.0,
                        id: new_id(),
                        local: true,
                    });
                }
                PROMPT_WEAPON.store(u32::MAX, Ordering::Relaxed);
            }
        }
    }
    // Hold Y: dual wield.
    if DUAL_REQUESTED.swap(false, Ordering::Relaxed) {
        if let Some((idx, _)) = dual {
            if let Kind::Weapon { weapon, mag, reserve } = list[idx].kind {
                if weapons::dual_in(weapon, mag, reserve) {
                    list.remove(idx);
                    PROMPT_DUAL.store(u32::MAX, Ordering::Relaxed);
                }
            }
        }
    }

    // Co-op: what appeared or went here, to the partners (net.rs).
    share_pickups(&list);

    // Markers: close enough. The HUD's flat stand-ins also need a clear line of sight; the 3D
    // models are hidden by the game's depth instead (a sight ray made them blink out).
    let models = crate::viewmodel::world_models_active();
    let shown: Vec<Marker> = list
        .iter()
        .filter(|p| {
            let d = len(sub(p.pos, eye));
            d <= DRAW_DISTANCE && (models || !combat::blocked(eye, [p.pos[0], p.pos[1] + 0.3, p.pos[2]]))
        })
        .map(|p| Marker { kind: p.kind, pos: p.pos, age: now.duration_since(p.born).as_secs_f32() })
        .collect();
    if let Ok(mut m) = MARKERS.try_lock() {
        *m = shown;
    }
}

/// Clears the prompts when the player isn't in the world.
pub fn clear_prompt() {
    PROMPT_WEAPON.store(u32::MAX, Ordering::Relaxed);
    PROMPT_DUAL.store(u32::MAX, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The energy sword is in the drop table with the user's data (it never dropped in ~160 drops).
    #[test]
    fn energy_sword_drops() {
        if h2data::weapon_index("energy_sword").is_none() {
            println!("no weapons.txt here; skipped");
            return;
        }
        let sword = h2data::weapon_index("energy_sword").unwrap();
        let n = 20000;
        let swords = (0..n).filter(|_| pick_weighted(NORMAL_WEIGHTS) == Some(sword)).count();
        let share = swords as f32 / n as f32;
        let total: f32 = NORMAL_WEIGHTS.iter().map(|w| w.1).sum();
        let want = NORMAL_WEIGHTS.iter().find(|w| w.0 == "energy_sword").map_or(0.0, |w| w.1) / total;
        println!("energy sword: {swords} of {n} weapon drops ({:.1}%, table says {:.1}%)", share * 100.0, want * 100.0);
        assert!((share - want).abs() < 0.02, "sword share {share}, want {want}");
    }
}
