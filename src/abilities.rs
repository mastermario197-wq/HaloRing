//! Armor abilities (user, 2026-11-24: "all of halo reach's and halo 4s armor abilities. with them
//! always showing on the HUD", cycled on the D-pad, "with the 3rd person animation playing for each
//! ability too").
//!
//! Controls: RB / Left Shift uses the selected ability (a carried Halo 3 item first, stage 5), D-pad
//! left / right (arrow keys) cycle them. The selection is saved (settings file "abilities").
//!
//! Energy follows each ability's equipment tag (dumps in docs/armor_abilities, aa_dump.py):
//! - "Minimum Activation Energy": needed to start it;
//! - "Activation Energy Cost": taken at the start (the tags store it negative);
//! - "Active Energy Rate": drained per second while it is on;
//! - "Energy Recovery Time": seconds after the last use before it refills;
//! - Halo 4 "Inactive Energy Rate": refilled per second. Reach's tags keep no refill rate in the
//!   eqip (the dump has none), so Reach's are estimates (REACH_RECHARGE notes) to tune in play.
//!
//! Third person ONLY where Halo's tag has an Override Camera / "3rd Person Camera While Active":
//! Reach Armor Lock and Drop Shield, Halo 4 Regeneration Field and Thruster Pack.
//!
//! Stages (MODLOG "ARMOR ABILITIES"): 1 controls + HUD + energy (this file); 2 movement (Sprint,
//! Evade, Thruster Pack, Jet Packs); 3 defensive (Armor Lock, Camo, Hardlight Shield, Drop Shield,
//! Regeneration Field); 4 Hologram, Autosentry, Promethean Vision; 5 Halo 3 equipment.

use std::sync::Mutex;
use std::time::Instant;

use crate::input::{ABILITY, ABILITY_NEXT, ABILITY_PREV, FIRE, GRENADE, MELEE};
use crate::log;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Sprint,
    JetPack,
    Hologram,
    Camo,
    ArmorLock,
    DropShield,
    Evade,
    Vision,
    Hardlight,
    RegenField,
    Autosentry,
    Thruster,
}

/// How the button drives it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Use {
    /// On while the button is held (and energy lasts).
    Hold,
    /// A press turns it on, the next press (or no energy) off.
    Toggle,
    /// One press, one use lasting `once_secs`.
    Once,
}

pub struct Def {
    pub key: &'static str,
    pub name: &'static str,
    /// "reach" or "h4".
    pub game: &'static str,
    pub kind: Kind,
    pub use_: Use,
    pub min_energy: f32,
    /// Taken at the start (positive here).
    pub cost: f32,
    /// Per second while on.
    pub drain: f32,
    /// Seconds after the last use before it refills.
    pub recovery: f32,
    /// Refilled per second.
    pub recharge: f32,
    /// How long a one-press use counts as active (s).
    pub once_secs: f32,
    /// Halo's own camera goes third person while it is on.
    pub third_person: bool,
    /// Halo's enter / idle / exit animations (body:<game>_ability's "ability:<name>"), "" for none.
    pub anims: [&'static str; 3],
}

/// Reach refill rates (per second): estimates, the eqip tags hold none.
const REACH_RECHARGE: [f32; 7] = [
    0.20, // Sprint: ~5 s empty to full
    0.125, // Jet Pack: ~8 s
    0.10, // Hologram: ~10 s
    0.08, // Active Camo: ~12 s
    0.10, // Armor Lock: ~10 s
    0.04, // Drop Shield: ~25 s
    0.17, // Evade: two dodges, ~3 s each
];

pub static DEFS: [Def; 12] = [
    // ---- Halo: Reach (objects\equipment\<name>, forge_halo) ----
    Def { key: "reach_sprint", name: "Sprint", game: "reach", kind: Kind::Sprint, use_: Use::Hold, min_energy: 0.01, cost: 0.0, drain: 0.25, recovery: 4.0, recharge: REACH_RECHARGE[0], once_secs: 0.0, third_person: false, anims: ["", "", ""] },
    Def { key: "reach_jet_pack", name: "Jet Pack", game: "reach", kind: Kind::JetPack, use_: Use::Hold, min_energy: 0.1, cost: 0.05, drain: 0.24, recovery: 0.0, recharge: REACH_RECHARGE[1], once_secs: 0.0, third_person: false, anims: ["", "", ""] },
    Def { key: "reach_hologram", name: "Hologram", game: "reach", kind: Kind::Hologram, use_: Use::Once, min_energy: 1.0, cost: 1.0, drain: 0.0, recovery: 0.0, recharge: REACH_RECHARGE[2], once_secs: 10.0, third_person: false, anims: ["", "", ""] },
    Def { key: "reach_camo", name: "Active Camo", game: "reach", kind: Kind::Camo, use_: Use::Toggle, min_energy: 0.01, cost: 0.02, drain: 0.1, recovery: 1.8, recharge: REACH_RECHARGE[3], once_secs: 0.0, third_person: false, anims: ["", "", ""] },
    Def { key: "reach_armor_lock", name: "Armor Lock", game: "reach", kind: Kind::ArmorLock, use_: Use::Hold, min_energy: 0.166, cost: 0.05, drain: 0.2, recovery: 3.0, recharge: REACH_RECHARGE[4], once_secs: 0.0, third_person: true, anims: ["ability:armor_lock_enter", "ability:armor_lock_idle", "ability:armor_lock_exit"] },
    Def { key: "reach_drop_shield", name: "Drop Shield", game: "reach", kind: Kind::DropShield, use_: Use::Once, min_energy: 1.0, cost: 1.0, drain: 0.0, recovery: 2.0, recharge: REACH_RECHARGE[5], once_secs: 1.2, third_person: true, anims: ["ability:drop_shield_enter", "ability:drop_shield_idle", "ability:drop_shield_exit"] },
    Def { key: "reach_evade", name: "Evade", game: "reach", kind: Kind::Evade, use_: Use::Once, min_energy: 0.5, cost: 0.5, drain: 0.0, recovery: 3.0, recharge: REACH_RECHARGE[6], once_secs: 0.6, third_person: false, anims: ["", "", ""] },
    // ---- Halo 4 (objects\equipment\storm_<name>, ca_forge_erosion) ----
    Def { key: "h4_vision", name: "Promethean Vision", game: "h4", kind: Kind::Vision, use_: Use::Toggle, min_energy: 0.22, cost: 0.02, drain: 0.2, recovery: 2.0, recharge: 0.1, once_secs: 0.0, third_person: false, anims: ["", "", ""] },
    Def { key: "h4_hardlight", name: "Hardlight Shield", game: "h4", kind: Kind::Hardlight, use_: Use::Hold, min_energy: 0.21, cost: 0.05, drain: 0.2, recovery: 2.0, recharge: 0.1, once_secs: 0.0, third_person: true, anims: ["ability:armor_active_shield_enter", "ability:armor_active_shield_idle", "ability:armor_active_shield_exit"] },
    Def { key: "h4_regen_field", name: "Regeneration Field", game: "h4", kind: Kind::RegenField, use_: Use::Once, min_energy: 1.0, cost: 1.0, drain: 0.0, recovery: 0.0, recharge: 0.033, once_secs: 1.1, third_person: true, anims: ["ability:regen_field_enter", "ability:regen_field_idle", "ability:regen_field_exit"] },
    Def { key: "h4_autosentry", name: "Autosentry", game: "h4", kind: Kind::Autosentry, use_: Use::Toggle, min_energy: 0.2, cost: 0.0, drain: 0.125, recovery: 2.0, recharge: 0.05555, once_secs: 0.0, third_person: true, anims: ["ability:regen_field_enter", "", ""] },
    Def { key: "h4_thruster", name: "Thruster Pack", game: "h4", kind: Kind::Thruster, use_: Use::Once, min_energy: 1.0, cost: 1.0, drain: 0.0, recovery: 2.0, recharge: 0.33, once_secs: 0.5, third_person: true, anims: ["ability:thruster_front", "", ""] },
];

const N: usize = DEFS.len();

struct State {
    selected: usize,
    energy: [f32; N],
    /// Seconds since each was last used (for the refill delay).
    idle: [f32; N],
    /// The ability on now and since when.
    active: Option<(usize, Instant)>,
    /// When the selection last changed (the HUD shows its neighbours for a moment).
    changed_at: Option<Instant>,
    /// A press refused (not enough energy): the HUD flashes the bar.
    refused_at: Option<Instant>,
    last_tick: Option<Instant>,
    loaded: bool,
    /// Uses started (each use's id).
    uses: u64,
}

static STATE: Mutex<State> = Mutex::new(State {
    selected: 0,
    energy: [1.0; N],
    idle: [1000.0; N],
    active: None,
    changed_at: None,
    refused_at: None,
    last_tick: None,
    loaded: false,
    uses: 0,
});

/// Halo's "Cannot Activate While Airborne" (Reach's tags): Sprint, Evade, Armor Lock, Drop Shield.
fn needs_ground(d: &Def) -> bool {
    d.game == "reach" && matches!(d.kind, Kind::Sprint | Kind::Evade | Kind::ArmorLock | Kind::DropShield)
}

/// Firing, melee or a grenade ends Reach's Sprint, and Active Camo (user, 2026-11-27: enemies lose
/// Chief "until i attack and it cancels or it runs out"). Not Armor Lock: its tag has no such flag,
/// and in Reach the trigger simply does nothing while locked (in game 11-27 the trigger had ended it).
fn ended_by_attacks(d: &Def) -> bool {
    matches!(d.kind, Kind::Sprint | Kind::Camo)
}

// ---- Sounds (user, 2026-11-27: "the sound effects for each armor ability is missing") ----
//
// Each ability's own sounds from its game (converter SoundsGen3 "ability:<key>:<part>", Halo 3's items
// "item:<key>:<part>"): on (its activation), loop (while it's on), off (its end), and a few extras
// (Drop Shield's bubble, Hardlight's hits, Vision's ping, the Trip Mine's arming and blast).

fn sound_key(kind: &str, key: &str, part: &str) -> String {
    format!("{kind}:{key}:{part}")
}

/// Plays one if the pack has it: first person (`at` None) or at a spot.
fn play_part(kind: &str, key: &str, part: &str, at: Option<V3>) {
    let k = sound_key(kind, key, part);
    if !crate::sound::has(&k) {
        return;
    }
    static PLAYED: Mutex<Vec<String>> = Mutex::new(Vec::new());
    if let Ok(mut p) = PLAYED.lock() {
        if !p.contains(&k) {
            log(&format!("ABILITIES: sound {k} ({})", if at.is_some() { "in the world" } else { "first person" }));
            p.push(k.clone());
        }
    }
    let at = match at {
        Some(pos) => crate::sound::At::World { pos, near: 4.0, far: 50.0 },
        None => crate::sound::At::Head,
    };
    crate::sound::play(&k, at, 1.0);
}

/// Starts its loop if the pack has one: its id (0 when none).
fn start_loop(kind: &str, key: &str, at: Option<V3>) -> u64 {
    let k = sound_key(kind, key, "loop");
    if !crate::sound::has(&k) {
        return 0;
    }
    let at = match at {
        Some(pos) => crate::sound::At::World { pos, near: 4.0, far: 40.0 },
        None => crate::sound::At::Head,
    };
    crate::sound::play_loop(&k, at, 0.8).unwrap_or(0)
}

/// The loop of the ability on now (its id).
static ABILITY_LOOP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn load(st: &mut State) {
    if st.loaded {
        return;
    }
    st.loaded = true;
    let text = std::fs::read_to_string(crate::paths::settings("abilities")).unwrap_or_default();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if let Some(("selected", v)) = line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) {
            // Halo 4's Jet Pack, Hologram and Active Camo were taken out as duplicates of Reach's
            // (user, 2026-11-27: "remove duplicates"): a saved one selects Reach's.
            let v = match v {
                "h4_jet_pack" => "reach_jet_pack",
                "h4_hologram" => "reach_hologram",
                "h4_camo" => "reach_camo",
                v => v,
            };
            if let Some(i) = DEFS.iter().position(|d| d.key.eq_ignore_ascii_case(v)) {
                st.selected = i;
            }
        }
    }
    log(&format!("ABILITIES: {} abilities, selected {} ({})", N, DEFS[st.selected].name, game_label(DEFS[st.selected].game)));
}

pub fn game_label(game: &str) -> &'static str {
    match game {
        "reach" => "HALO: REACH",
        "h4" => "HALO 4",
        "h3" => "HALO 3",
        _ => "",
    }
}

fn stop(st: &mut State, why: &str) {
    if let Some((i, t)) = st.active.take() {
        st.idle[i] = 0.0;
        if let Ok(mut show) = SHOW.lock() {
            if let Some(sh) = show.as_mut().filter(|sh| sh.i == i && sh.ended.is_none()) {
                sh.ended = Some(Instant::now());
            }
        }
        let id = ABILITY_LOOP.swap(0, std::sync::atomic::Ordering::Relaxed);
        if id != 0 {
            crate::sound::stop(id);
        }
        // Zone abilities sound their end when the zone goes (zones()).
        if !matches!(DEFS[i].kind, Kind::DropShield | Kind::RegenField) {
            play_part("ability", DEFS[i].key, "off", None);
        }
        log(&format!("ABILITIES: {} off after {:.2} s ({why}), energy {:.2}", DEFS[i].name, t.elapsed().as_secs_f32(), st.energy[i]));
    }
}

/// Input thread, every poll: the Halo control bits now and last poll; `ok`: normal play on foot.
pub fn input(mask: u32, prev: u32, ok: bool) {
    let Ok(mut st) = STATE.lock() else { return };
    load(&mut st);
    let now = Instant::now();
    let dt = st.last_tick.map_or(0.0, |t| now.duration_since(t).as_secs_f32()).min(0.25);
    st.last_tick = Some(now);
    let pressed = |bit: u32| mask & bit != 0 && prev & bit == 0;

    // Energy: drain the one on, refill the others after their delay.
    for i in 0..N {
        let on = st.active.is_some_and(|(a, _)| a == i);
        if on {
            st.energy[i] = (st.energy[i] - DEFS[i].drain * dt).max(0.0);
            st.idle[i] = 0.0;
        } else {
            st.idle[i] += dt;
            if st.idle[i] >= DEFS[i].recovery {
                st.energy[i] = (st.energy[i] + DEFS[i].recharge * dt).min(1.0);
            }
        }
    }

    // The one on ends: out of energy, button let go (hold), its time up (once), or no longer allowed.
    if let Some((i, t)) = st.active {
        let d = &DEFS[i];
        let why = if !ok {
            Some("not in normal play")
        } else if d.drain > 0.0 && st.energy[i] <= 0.0 {
            Some("out of energy")
        } else if d.use_ == Use::Hold && mask & ABILITY == 0 {
            Some("released")
        } else if d.use_ == Use::Once && t.elapsed().as_secs_f32() >= d.once_secs {
            Some("done")
        } else if d.use_ == Use::Toggle && pressed(ABILITY) {
            Some("pressed again")
        } else if ended_by_attacks(d) && (pressed(FIRE) || pressed(MELEE) || pressed(GRENADE)) {
            Some("attacked")
        } else {
            None
        };
        if let Some(why) = why {
            stop(&mut st, why);
            if why == "pressed again" {
                return;
            }
        }
    }
    if !ok {
        return;
    }

    // Cycling: not while one is on (Halo swaps abilities only when it's off).
    let step = pressed(ABILITY_NEXT) as i32 - pressed(ABILITY_PREV) as i32;
    if step != 0 {
        if st.active.is_some() {
            stop(&mut st, "switched");
        }
        st.selected = (st.selected as i32 + step).rem_euclid(N as i32) as usize;
        st.changed_at = Some(now);
        let d = &DEFS[st.selected];
        log(&format!("ABILITIES: selected {} ({}), energy {:.2}", d.name, game_label(d.game), st.energy[st.selected]));
        crate::paths::set_settings("abilities", &[("selected", d.key.to_string())]);
    }

    // A carried Halo 3 item is used first (user, 2026-11-24: "while carried, RB/Shift uses the item
    // first, then back to the ability").
    // Halo 3's Active Camo ends on an attack too.
    if pressed(FIRE) || pressed(MELEE) || pressed(GRENADE) {
        end_item(ItemKind::ActiveCamo, "attacked");
    }
    if pressed(ABILITY) && st.active.is_none() {
        if let Some(item) = CARRIED.lock().ok().and_then(|mut c| c.take()) {
            use_item(item);
            return;
        }
    }
    if pressed(ABILITY) && st.active.is_none() {
        let i = st.selected;
        let d = &DEFS[i];
        if st.energy[i] + 1e-4 < d.min_energy {
            st.refused_at = Some(now);
            log(&format!("ABILITIES: {} refused: energy {:.2} < {:.2}", d.name, st.energy[i], d.min_energy));
        } else if needs_ground(d) && !crate::movement::on_ground() {
            st.refused_at = Some(now);
            log(&format!("ABILITIES: {} refused: in the air", d.name));
        } else {
            st.energy[i] = (st.energy[i] - d.cost).max(0.0);
            st.idle[i] = 0.0;
            st.active = Some((i, now));
            st.uses += 1;
            if matches!(d.kind, Kind::DropShield | Kind::RegenField) {
                place_zone(d);
            }
            // "start": a loop's own opening piece (Reach's armor_lock_loop In, the lock's charge-up: user,
            // 2026-11-27: "armor lock is missing its first piece of sound"), then the activation.
            play_part("ability", d.key, "start", None);
            play_part("ability", d.key, "on", None);
            if !matches!(d.kind, Kind::DropShield | Kind::RegenField) {
                ABILITY_LOOP.store(start_loop("ability", d.key, None), std::sync::atomic::Ordering::Relaxed);
            }
            if d.third_person {
                // The Autosentry's slam plays once as it deploys (Halo 4's tag: an activation animation
                // only, "3rd Person Camera During Activation Animation"), then first person while it's up.
                let ended = (d.kind == Kind::Autosentry).then_some(now);
                if let Ok(mut show) = SHOW.lock() {
                    *show = Some(Show { i, start: now, ended, fwd: None, feet: None, id: st.uses as u32, vel: [0.0; 3], last: None });
                }
            }
            log(&format!("ABILITIES: {} on ({:?}), energy {:.2}", d.name, d.use_, st.energy[i]));
        }
    }
}

/// The ability on now, for how long (s) and its use's id: what the effects (stages 2-4) read.
pub fn active() -> Option<(Kind, &'static Def, f32, u64)> {
    let st = STATE.lock().ok()?;
    st.active.map(|(i, t)| (DEFS[i].kind, &DEFS[i], t.elapsed().as_secs_f32(), st.uses))
}

/// What the HUD shows.
pub struct View {
    pub name: &'static str,
    pub energy: f32,
    /// Enough energy to start it.
    pub ready: bool,
    pub on: bool,
    /// 0..1: a refused press's flash.
    pub refused: f32,
    /// The neighbours' names while the selection was just changed, and the fade (0..1).
    pub prev_next: Option<(&'static str, &'static str, f32)>,
    /// The selection's place in the list (1-based) and the count.
    pub index: (usize, usize),
    /// A carried Halo 3 item (used first) and the one in use now with its time left.
    pub item: Option<&'static str>,
    pub item_on: Option<(&'static str, f32)>,
}

pub fn view() -> Option<View> {
    let mut st = STATE.lock().ok()?;
    load(&mut st);
    let i = st.selected;
    let d = &DEFS[i];
    let fade = |t: Option<Instant>, hold: f32, out: f32| {
        t.map_or(0.0, |t| {
            let s = t.elapsed().as_secs_f32();
            if s < hold { 1.0 } else { (1.0 - (s - hold) / out).max(0.0) }
        })
    };
    let shown = fade(st.changed_at, 1.5, 0.5);
    Some(View {
        name: d.name,
        energy: st.energy[i],
        ready: st.energy[i] + 1e-4 >= d.min_energy,
        on: st.active.is_some_and(|(a, _)| a == i),
        refused: fade(st.refused_at, 0.0, 0.4),
        prev_next: (shown > 0.0).then(|| (DEFS[(i + N - 1) % N].name, DEFS[(i + 1) % N].name, shown)),
        index: (i + 1, N),
        item: CARRIED.lock().ok().and_then(|c| c.map(|i| ITEMS[i].name)),
        item_on: personal_item_on().map(|(it, left)| (it.name, left)),
    })
}

// ---- Third person (Halo's "Override Camera" abilities) ----

type V3 = [f32; 3];

/// An ability seen from behind: Chief's whole body playing its enter, idle (while on) and exit.
struct Show {
    i: usize,
    start: Instant,
    /// When its use ended (the exit animation plays from then, after the enter has finished).
    ended: Option<Instant>,
    /// Chief's facing, fixed at the start (from the camera), and his feet (each frame).
    fwd: Option<V3>,
    feet: Option<V3>,
    id: u32,
    /// His ground speed (m/s, smoothed) and when the feet were last taken.
    vel: V3,
    last: Option<Instant>,
}
static SHOW: Mutex<Option<Show>> = Mutex::new(None);

/// The camera eases out of (and back into) Chief's eyes over this long.
const CAM_EASE_SECS: f32 = 0.3;
/// Behind and above his eyes (m, at a 1.55 m eye height), looking where you look.
/// In game 11-27 (2.6 m back, 0.35 up, level) Noble Six was cut off at the bottom of the screen: further
/// back, higher, and the view tilted down by CAM_TILT_DEG.
const CAM_BACK: f32 = 3.4;
const CAM_UP: f32 = 0.7;
const CAM_TILT_DEG: f32 = 16.0;
const CAM_WALL_GAP: f32 = 0.25;

fn body_of(d: &Def) -> (&'static str, f32) {
    if d.game == "h4" { ("body:h4_ability", crate::sync::H4_EYE_WU) } else { ("body:reach_ability", crate::sync::REACH_EYE_WU) }
}

fn anim_secs(body: &str, anim: &str) -> Option<f32> {
    if anim.is_empty() {
        return None;
    }
    crate::viewmodel::sync_anim(body, anim).map(|(d, _)| d).filter(|d| *d > 0.01)
}

/// What to draw now: the animation, its time and length; None once it has played out.
fn show_anim(sh: &Show) -> Option<(&'static str, f32, f32)> {
    let d = &DEFS[sh.i];
    let (body, _) = body_of(d);
    let [enter, idle, exit] = d.anims;
    let e = anim_secs(body, enter).unwrap_or(0.0);
    let t = sh.start.elapsed().as_secs_f32();
    // The exit starts when the use ended, but never before the enter is through.
    let exit_from = sh.ended.map(|te| te.duration_since(sh.start).as_secs_f32().max(e));
    if exit_from.is_none_or(|x| t < x) {
        if t < e {
            return Some((enter, t, e));
        }
        if let Some(i) = anim_secs(body, idle) {
            return Some((idle, (t - e) % i, i));
        }
        if e > 0.0 {
            return Some((enter, e - 0.001, e));
        }
        return None;
    }
    let s = t - exit_from.unwrap_or(t);
    let x = anim_secs(body, exit)?;
    (s < x).then_some((exit, s, x))
}

/// How far into third person the camera is (0..1): eased in at the start, out at the end.
fn cam_weight(sh: &Show) -> f32 {
    let ease = |x: f32| {
        let x = x.clamp(0.0, 1.0);
        x * x * (3.0 - 2.0 * x)
    };
    let inn = ease(sh.start.elapsed().as_secs_f32() / CAM_EASE_SECS);
    let out = match show_anim(sh) {
        Some((anim, t, len)) if sh.ended.is_some() && anim == DEFS[sh.i].anims[2] => ease((len - t) / CAM_EASE_SECS),
        Some(_) => 1.0,
        None => 0.0,
    };
    inn.min(out)
}

/// Chief is seen from behind now (his gun and legs in first person are hidden).
pub fn third_person() -> bool {
    let Ok(mut show) = SHOW.lock() else { return false };
    let Some(sh) = show.as_ref() else { return false };
    if show_anim(sh).is_none() {
        log(&format!("ABILITIES: {} third person over ({:.2} s)", DEFS[sh.i].name, sh.start.elapsed().as_secs_f32()));
        *show = None;
        return false;
    }
    true
}

/// Game thread, before drawing (lib.rs): moves the camera behind Chief while it lasts. `rows` is
/// the camera (right, up, forward, position), `feet` his. The view still turns with the stick.
pub fn camera(rows: &mut [V3; 4], feet: V3) {
    if !third_person() {
        return;
    }
    let Ok(mut show) = SHOW.lock() else { return };
    let Some(sh) = show.as_mut() else { return };
    let f = rows[2];
    let l = (f[0] * f[0] + f[2] * f[2]).sqrt();
    // Hardlight Shield: Chief turns with the view while he holds it up (Halo 4 lets you turn slowly).
    if (sh.fwd.is_none() || DEFS[sh.i].kind == Kind::Hardlight) && l > 1e-4 {
        sh.fwd = Some([f[0] / l, 0.0, f[2] / l]);
    }
    let now = Instant::now();
    if let (Some(prev), Some(t)) = (sh.feet, sh.last) {
        let dt = now.duration_since(t).as_secs_f32();
        if dt > 1e-3 && dt < 0.2 {
            let k = (dt / 0.15).min(1.0);
            for i in [0, 2] {
                sh.vel[i] += ((feet[i] - prev[i]) / dt - sh.vel[i]) * k;
            }
        }
    }
    sh.last = Some(now);
    sh.feet = Some(feet);
    let w = cam_weight(sh);
    let head = rows[3];
    let k = ((head[1] - feet[1]).clamp(1.0, 2.6)) / 1.55;
    let fl = (f[0] * f[0] + f[1] * f[1] + f[2] * f[2]).sqrt().max(1e-4);
    let back = [-f[0] / fl * CAM_BACK * k, -f[1] / fl * CAM_BACK * k + CAM_UP * k, -f[2] / fl * CAM_BACK * k];
    let mut want = [head[0] + back[0] * w, head[1] + back[1] * w, head[2] + back[2] * w];
    let span = [want[0] - head[0], want[1] - head[1], want[2] - head[2]];
    let len = (span[0] * span[0] + span[1] * span[1] + span[2] * span[2]).sqrt();
    if len > 0.05 {
        if let Some(hit) = crate::combat::cast(head, span) {
            let hd = ((hit[0] - head[0]).powi(2) + (hit[1] - head[1]).powi(2) + (hit[2] - head[2]).powi(2)).sqrt();
            let keep = ((hd - CAM_WALL_GAP) / len).clamp(0.0, 1.0);
            want = [head[0] + span[0] * keep, head[1] + span[1] * keep, head[2] + span[2] * keep];
        }
    }
    rows[3] = want;
    // Tilted down toward him (about the camera's right axis).
    let (sn, cs) = (CAM_TILT_DEG.to_radians() * w).sin_cos();
    let (up, fw) = (rows[1], rows[2]);
    rows[2] = [fw[0] * cs - up[0] * sn, fw[1] * cs - up[1] * sn, fw[2] * cs - up[2] * sn];
    rows[1] = [up[0] * cs + fw[0] * sn, up[1] * cs + fw[1] * sn, up[2] * cs + fw[2] * sn];
}

/// Chief's body for viewmodel.rs (drawn like an assassination: sync_draw).
pub fn view3p() -> Option<crate::sync::View> {
    let show = SHOW.lock().ok()?;
    let sh = show.as_ref()?;
    let (anim, t, secs) = show_anim(sh)?;
    let (body, eye_wu) = body_of(&DEFS[sh.i]);
    Some(crate::sync::View {
        origin: sh.feet?,
        fwd: sh.fwd?,
        t,
        secs,
        anim,
        set: crate::sync::Set { body, eye_wu, knife: "" },
        strike: 0.0,
        sword: None,
        radius: 0.0,
        id: sh.id,
    })
}

/// Armor Lock's energy shell over Noble Six (the shield-flare light invaders use): up with the enter,
/// a slow throb while locked, gone with the exit. Reach's lock is a bright blue-white sheath.
pub fn shell_glow(v: &crate::sync::View) -> Option<[f32; 4]> {
    if !v.anim.starts_with("ability:armor_lock") {
        return None;
    }
    let k = if v.anim.ends_with("_enter") {
        (v.t / v.secs.max(0.1)).clamp(0.0, 1.0)
    } else if v.anim.ends_with("_exit") {
        1.0 - (v.t / v.secs.max(0.1)).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let throb = 0.85 + 0.15 * (v.t * std::f32::consts::TAU * 1.5).sin();
    Some([0.55, 0.8, 1.0, 1.4 * k * throb])
}

/// Active Camo's shimmer on Chief's first-person hands and gun (Halo shows its own camo there):
/// a faint, flickering pale light while it's on.
pub fn camo_glow() -> Option<[f32; 4]> {
    // Halo 3's Invincibility (Overshield-like): a golden glow.
    if let Some((it, left)) = personal_item_on() {
        let t = it.secs - left;
        if it.kind == ItemKind::Invincibility {
            return Some([1.0, 0.75, 0.25, 0.6 + 0.2 * (t * 6.0).sin()]);
        }
        let flick = 0.5 + 0.25 * (t * 9.0).sin() * (t * 2.3).cos();
        return Some([0.75, 0.85, 1.0, flick.clamp(0.2, 0.8)]);
    }
    let (_, _, secs, _) = active().filter(|(k, ..)| *k == Kind::Camo)?;
    let flick = 0.5 + 0.25 * (secs * 9.0).sin() * (secs * 2.3).cos();
    Some([0.75, 0.85, 1.0, flick.clamp(0.2, 0.8)])
}

/// Active Camo on (the ability or Halo 3's item): Chief is see-through and enemies lose him.
pub fn cloaked() -> bool {
    active().is_some_and(|(k, ..)| k == Kind::Camo) || item_on(ItemKind::ActiveCamo)
}

/// Seen from behind and walking (Hardlight Shield): the walk to play under the upper body ("front",
/// "back", "left", "right") and how fast (m/s).
pub fn show_walk() -> Option<(&'static str, f32)> {
    let show = SHOW.lock().ok()?;
    let sh = show.as_ref()?;
    let f = sh.fwd?;
    let v = sh.vel;
    let speed = (v[0] * v[0] + v[2] * v[2]).sqrt();
    if speed < 0.4 {
        return None;
    }
    let ahead = v[0] * f[0] + v[2] * f[2];
    // His right, in the world's Y-up frame (the same turn as viewmodel's Hardlight placement's left, negated).
    let right = -(v[0] * f[2] - v[2] * f[0]);
    let dir = if ahead.abs() >= right.abs() {
        if ahead >= 0.0 { "front" } else { "back" }
    } else if right >= 0.0 {
        "right"
    } else {
        "left"
    };
    Some((dir, speed))
}

/// Hardlight Shield seen from behind: Chief's feet and facing, to hold the shield up in front of him
/// (on his left forearm in Halo 4's armor_active_shield pose).
pub fn hardlight_anchor() -> Option<(V3, V3)> {
    let show = SHOW.lock().ok()?;
    let sh = show.as_ref()?;
    if DEFS[sh.i].kind != Kind::Hardlight {
        return None;
    }
    show_anim(sh)?;
    Some((sh.feet?, sh.fwd?))
}

/// Armor Lock: on (or still getting up out of it). Chief can't move, shoot or be hurt.
pub fn locked() -> bool {
    if active().is_some_and(|(k, ..)| k == Kind::ArmorLock) {
        return true;
    }
    SHOW.lock().ok().and_then(|s| s.as_ref().map(|sh| DEFS[sh.i].kind == Kind::ArmorLock && show_anim(sh).is_some())).unwrap_or(false)
}

/// Blows do Chief no harm (Armor Lock).
pub fn invulnerable() -> bool {
    active().is_some_and(|(k, ..)| k == Kind::ArmorLock) || item_on(ItemKind::Invincibility)
}

// ---- Effects (stage 3) ----

/// Drop Shield's bubble (Reach drop_shield_shield: Proximity Mine "Self Destruct Time" 15 s, Tree Of
/// Life radius 1.1 wu) and Halo 4's Regeneration Field (the field's own length isn't in the eqip:
/// ~6 s, an estimate; its radius taken as the Drop Shield's).
#[derive(Clone, Copy, Debug)]
pub struct Zone {
    pub kind: Kind,
    pub center: V3,
    pub radius: f32,
    pub start: Instant,
    pub secs: f32,
    /// Its hum (sound id, 0 none).
    pub hum: u64,
}
static ZONES: Mutex<Vec<Zone>> = Mutex::new(Vec::new());

/// Halo world units to metres at Chief's size (the mod's bodies: 1.55 m eyes = Reach's 0.58 wu).
pub const M_PER_WU: f32 = 1.55 / crate::sync::REACH_EYE_WU;
const DROP_SHIELD_SECS: f32 = 15.0;
/// The drawn bubble's radius (6.5 m across at Chief's size, in game 11-27); the Tree Of Life heal
/// radius is 1.1.
const DROP_SHIELD_RADIUS_WU: f32 = 1.21;
/// Halo 4's healing_field (the object storm_regen_field's discharge spawns): Self Destruct Time 10 s.
const REGEN_FIELD_SECS: f32 = 10.0;
const REGEN_FIELD_RADIUS_WU: f32 = 1.1;
/// Healing inside, per second, as a share of full: (shield, body health).
const DROP_SHIELD_HEAL: (f32, f32) = (0.35, 0.25);
const REGEN_FIELD_HEAL: (f32, f32) = (0.7, 0.35);
/// Hardlight Shield: hits from within this angle of where Chief looks are stopped.
const HARDLIGHT_HALF_ANGLE_DEG: f32 = 70.0;
/// Its Movement Traits (h4 storm_active_shield): Speed 0.4517.
pub const HARDLIGHT_SPEED: f32 = 0.4517;

fn place_zone(d: &Def) {
    let Some(cam) = crate::combat::camera_snap() else { return };
    let (radius, secs) = if d.kind == Kind::DropShield {
        (DROP_SHIELD_RADIUS_WU * M_PER_WU, DROP_SHIELD_SECS)
    } else {
        (REGEN_FIELD_RADIUS_WU * M_PER_WU, REGEN_FIELD_SECS)
    };
    play_part("ability", d.key, "field", Some(cam.feet));
    let hum = start_loop("ability", d.key, Some(cam.feet));
    let z = Zone { kind: d.kind, center: cam.feet, radius, start: Instant::now(), secs, hum };
    log(&format!("ABILITIES: {} placed at ({:.1}, {:.1}, {:.1}), radius {radius:.2} m, {secs:.0} s", d.name, z.center[0], z.center[1], z.center[2]));
    if let Ok(mut zs) = ZONES.lock() {
        // One of each kind at a time (a new one replaces the old).
        zs.retain(|o| {
            let keep = o.kind != d.kind;
            if !keep && o.hum != 0 {
                crate::sound::stop(o.hum);
            }
            keep
        });
        zs.push(z);
    }
}

/// The zones still up (for drawing and the effects).
pub fn zones() -> Vec<Zone> {
    let Ok(mut zs) = ZONES.lock() else { return Vec::new() };
    zs.retain(|z| {
        let on = z.start.elapsed().as_secs_f32() < z.secs;
        if !on {
            log(&format!("ABILITIES: {:?} zone gone after {:.0} s", z.kind, z.secs));
            if z.hum != 0 {
                crate::sound::stop(z.hum);
            }
            if let Some(d) = DEFS.iter().find(|d| d.kind == z.kind) {
                play_part("ability", d.key, "off", Some(z.center));
            }
        }
        on
    });
    zs.clone()
}

fn dist_h(a: V3, b: V3) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn inside(z: &Zone, p: V3) -> bool {
    dist_h(z.center, p) <= z.radius && (p[1] - z.center[1]).abs() < z.radius + 1.0
}

/// Healing now (share of full per second: shield, body), from the zones Chief stands in.
pub fn heal_rate() -> (f32, f32) {
    let Some(cam) = crate::combat::camera_snap() else { return (0.0, 0.0) };
    let mut r = (0.0f32, 0.0f32);
    for z in zones().iter().filter(|z| inside(z, cam.feet)) {
        let h = if z.kind == Kind::DropShield { DROP_SHIELD_HEAL } else { REGEN_FIELD_HEAL };
        r = (r.0.max(h.0), r.1.max(h.1));
    }
    for (i, pos, _, _) in deployed_live() {
        if ITEMS[i].kind == ItemKind::Regenerator && dist_h(pos, cam.feet) <= REGENERATOR_RADIUS_WU * M_PER_WU {
            r = (r.0.max(REGENERATOR_HEAL.0), r.1.max(REGENERATOR_HEAL.1));
        }
    }
    r
}

/// A blow from `attacker` (its position, when known) that an ability stops, and which one.
pub fn blocks_hit(attacker: Option<V3>) -> Option<&'static str> {
    let cam = crate::combat::camera_snap()?;
    let a = attacker?;
    if active().is_some_and(|(k, ..)| k == Kind::Hardlight) {
        let to = [a[0] - cam.feet[0], a[2] - cam.feet[2]];
        let f = [cam.fwd[0], cam.fwd[2]];
        let (lt, lf) = ((to[0] * to[0] + to[1] * to[1]).sqrt(), (f[0] * f[0] + f[1] * f[1]).sqrt());
        if lt > 1e-3 && lf > 1e-3 {
            let cos = (to[0] * f[0] + to[1] * f[1]) / (lt * lf);
            if cos >= HARDLIGHT_HALF_ANGLE_DEG.to_radians().cos() {
                play_part("ability", "h4_hardlight", "hit", None);
                return Some("Hardlight Shield");
            }
        }
    }
    if let Some(by) = items_block(cam.feet, a) {
        return Some(by);
    }
    // Drop Shield: Chief inside, the attacker outside (enemies that walk in still hit him, as in Reach).
    if zones().iter().any(|z| z.kind == Kind::DropShield && inside(z, cam.feet) && !inside(z, a)) {
        return Some("Drop Shield");
    }
    None
}

/// Active Camo's Elden Ring side: a special effect that makes enemies see and hear Chief far less
/// (SpEffectParam sight / hearing search enemy rates, as Unseen Form). The row with the lowest
/// sight rate, found once.
fn camo_speffect() -> Option<i32> {
    static ROW: std::sync::OnceLock<Option<i32>> = std::sync::OnceLock::new();
    *ROW.get_or_init(|| {
        use eldenring::cs::{SoloParamRepository, SpEffectParam};
        use fromsoftware_shared::FromStatic;
        let repo = unsafe { SoloParamRepository::instance() }.ok()?;
        let mut rows: Vec<(u32, f32, f32, f32)> = repo
            .rows::<SpEffectParam>()
            .map(|(id, r)| (id, r.sight_search_enemy_rate(), r.hearing_search_enemy_rate(), r.effect_endurance()))
            // Rates of exactly 0 are rows that leave the field unset (99006 etc. came first, 11-27): real
            // stealth rows set a rate (8990: x0.2 sight and hearing).
            .filter(|(_, s, h, _)| *s > 0.0 && *s < 0.5 && *h > 0.0 && *h <= 1.0)
            .collect();
        rows.sort_by(|a, b| (a.1 + a.2 * 0.5).total_cmp(&(b.1 + b.2 * 0.5)));
        for (id, s, h, e) in rows.iter().take(8) {
            log(&format!("ABILITIES: camo candidate SpEffect {id}: sight x{s:.2}, hearing x{h:.2}, lasts {e:.0} s"));
        }
        let id = rows.first().map(|r| r.0)?;
        // Total camo: enemies all but can't see or hear him (Halo's camo hides you until you attack).
        if let Some(row) = unsafe { SoloParamRepository::instance_mut() }.ok().and_then(|r| r.get_mut::<SpEffectParam>(id)) {
            row.set_sight_search_enemy_rate(CAMO_SENSE);
            row.set_hearing_search_enemy_rate(CAMO_SENSE);
            log(&format!("ABILITIES: camo effect {id} set to sight and hearing x{CAMO_SENSE}"));
        }
        Some(id as i32)
    })
}

/// Active Camo: how much enemies see and hear of Chief (x), and how far enemies get dimmed sight (m).
const CAMO_SENSE: f32 = 0.01;
const CAMO_BLIND_M: f32 = 30.0;

// ---- Halo 3 equipment (stage 5) ----

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ItemKind {
    BubbleShield,
    Regenerator,
    TripMine,
    PowerDrainer,
    Flare,
    RadarJammer,
    GravLift,
    DeployableCover,
    AutoTurret,
    Invincibility,
    ActiveCamo,
}

pub struct Item {
    pub key: &'static str,
    pub name: &'static str,
    /// Its converted models: world:h3_eq_<model> on the ground, world:h3_dep_<model> put down.
    pub model: &'static str,
    pub kind: ItemKind,
    /// How long it lasts (s): Halo 3's spawned objects' Self Destruct Time, the eqip Duration for
    /// Invincibility and Active Camo; Deployable Cover and the Auto Turret have none in their tags
    /// (they last until destroyed there): 30 and 20 s here.
    pub secs: f32,
}

pub static ITEMS: [Item; 11] = [
    Item { key: "bubble_shield", name: "Bubble Shield", model: "bubbleshield", kind: ItemKind::BubbleShield, secs: 20.0 },
    Item { key: "regenerator", name: "Regenerator", model: "regenerator", kind: ItemKind::Regenerator, secs: 15.0 },
    Item { key: "trip_mine", name: "Trip Mine", model: "tripmine", kind: ItemKind::TripMine, secs: 90.0 },
    Item { key: "power_drainer", name: "Power Drainer", model: "powerdrain", kind: ItemKind::PowerDrainer, secs: 6.5 },
    Item { key: "flare", name: "Flare", model: "superflare", kind: ItemKind::Flare, secs: 5.0 },
    Item { key: "radar_jammer", name: "Radar Jammer", model: "jammer", kind: ItemKind::RadarJammer, secs: 20.0 },
    Item { key: "grav_lift", name: "Grav Lift", model: "gravlift", kind: ItemKind::GravLift, secs: 30.0 },
    Item { key: "deployable_cover", name: "Deployable Cover", model: "instantcover", kind: ItemKind::DeployableCover, secs: 30.0 },
    Item { key: "auto_turret", name: "Auto Turret", model: "autoturret", kind: ItemKind::AutoTurret, secs: 20.0 },
    Item { key: "invincibility", name: "Invincibility", model: "invincibility", kind: ItemKind::Invincibility, secs: 10.0 },
    Item { key: "active_camo", name: "Active Camo", model: "invisibility", kind: ItemKind::ActiveCamo, secs: 10.0 },
];

/// The item carried (ITEMS index): one at a time, as Halo 3.
static CARRIED: Mutex<Option<usize>> = Mutex::new(None);

/// Test hook: lets go of the carried item (it is gone).
pub fn drop_carried() {
    if let Ok(mut c) = CARRIED.lock() {
        *c = None;
    }
}

/// Walking over an item (pickups.rs): taken when Chief carries none.
pub fn carry(item: usize) -> bool {
    let Ok(mut c) = CARRIED.lock() else { return false };
    if c.is_some() || item >= ITEMS.len() {
        return false;
    }
    *c = Some(item);
    log(&format!("ABILITIES: picked up {} (Halo 3 equipment; RB uses it)", ITEMS[item].name));
    true
}

struct Deployed {
    item: usize,
    pos: V3,
    dir: V3,
    start: Instant,
    /// Next pulse / shot / check.
    next: Instant,
    armed: bool,
    done: bool,
    /// Its hum (sound id, 0 none).
    hum: u64,
}
static DEPLOYED: Mutex<Vec<Deployed>> = Mutex::new(Vec::new());

/// Halo 3 world units: its Bubble Shield is ~2 wu across, the Regenerator heals ~1.5 wu around it.
const BUBBLE_RADIUS_WU: f32 = 1.0;
const REGENERATOR_RADIUS_WU: f32 = 1.5;
const REGENERATOR_HEAL: (f32, f32) = (0.8, 0.25);
/// Trip Mine: its Danger Radius 1.5 wu, armed after 1 s (Arm Time).
const MINE_TRIGGER_WU: f32 = 1.5;
/// Power Drainer: pulses every 0.5 s within its radius (the mod's damage per pulse).
const DRAIN_RADIUS_WU: f32 = 3.0;
const DRAIN_PULSE: f32 = 20.0;
/// Flare: enemies within this many wu are blinded (Danger Radius 4.5), the effect renewed every 0.1 s.
const FLARE_RADIUS_WU: f32 = 4.5;
/// Radar Jammer: Chief within its Flash Radius (10 wu) is hard for enemies to make out (the camo
/// effect), as its motion-tracker noise hides players in Halo 3.
const JAMMER_RADIUS_WU: f32 = 10.0;

fn use_item(i: usize) {
    let it = &ITEMS[i];
    let Some(cam) = crate::combat::camera_snap() else { return };
    let l = (cam.fwd[0] * cam.fwd[0] + cam.fwd[2] * cam.fwd[2]).sqrt().max(1e-3);
    let fwd = [cam.fwd[0] / l, 0.0, cam.fwd[2] / l];
    let now = Instant::now();
    // Thrown a little ahead, as Halo 3's equipment; the cover stands 1.2 m ahead facing away.
    let ahead = match it.kind {
        ItemKind::DeployableCover => 1.2,
        ItemKind::Invincibility | ItemKind::ActiveCamo | ItemKind::BubbleShield | ItemKind::Regenerator => 0.0,
        _ => 1.5,
    };
    let mut pos = [cam.feet[0] + fwd[0] * ahead, cam.feet[1], cam.feet[2] + fwd[2] * ahead];
    if let Some(g) = crate::combat::cast([pos[0], pos[1] + 1.0, pos[2]], [0.0, -3.0, 0.0]) {
        pos[1] = g[1];
    }
    if it.kind == ItemKind::GravLift {
        crate::gravlift::place(pos, it.secs);
    }
    log(&format!("ABILITIES: used {} (Halo 3) at ({:.1}, {:.1}, {:.1}), {:.0} s", it.name, pos[0], pos[1], pos[2], it.secs));
    // Its sounds (Halo 3's): personal ones (Invincibility, Active Camo) in Chief's ears, the others where
    // they stand.
    let personal = matches!(it.kind, ItemKind::Invincibility | ItemKind::ActiveCamo);
    let at = (!personal).then_some(pos);
    play_part("item", it.key, "on", at);
    let hum = start_loop("item", it.key, at);
    if let Ok(mut d) = DEPLOYED.lock() {
        d.push(Deployed { item: i, pos, dir: fwd, start: now, next: now, armed: false, done: false, hum });
    }
}

/// Ends a personal item early (Active Camo on an attack).
fn end_item(kind: ItemKind, why: &str) {
    let Ok(mut list) = DEPLOYED.lock() else { return };
    for d in list.iter_mut().filter(|d| !d.done && ITEMS[d.item].kind == kind) {
        // Its time runs out now: items_tick sounds the end and drops it.
        d.start = Instant::now() - std::time::Duration::from_secs_f32(ITEMS[d.item].secs);
        log(&format!("ABILITIES: {} (Halo 3) ended ({why})", ITEMS[d.item].name));
    }
}

fn deployed_live() -> Vec<(usize, V3, V3, f32)> {
    DEPLOYED.lock().map(|d| d.iter().filter(|x| !x.done).map(|x| (x.item, x.pos, x.dir, x.start.elapsed().as_secs_f32())).collect()).unwrap_or_default()
}

/// Invincibility or Active Camo in use, and its seconds left.
fn personal_item_on() -> Option<(&'static Item, f32)> {
    deployed_live().into_iter().find_map(|(i, _, _, t)| {
        let it = &ITEMS[i];
        matches!(it.kind, ItemKind::Invincibility | ItemKind::ActiveCamo).then_some((it, it.secs - t))
    })
}

fn item_on(kind: ItemKind) -> bool {
    personal_item_on().is_some_and(|(it, _)| it.kind == kind)
}

/// Game thread (fx_tick): what the items put down do.
fn items_tick() {
    let Ok(mut list) = DEPLOYED.lock() else { return };
    let now = Instant::now();
    let m = M_PER_WU;
    for d in list.iter_mut() {
        let it = &ITEMS[d.item];
        let t = d.start.elapsed().as_secs_f32();
        if t >= it.secs {
            if !d.done {
                log(&format!("ABILITIES: {} (Halo 3) gone after {:.0} s", it.name, it.secs));
                let personal = matches!(it.kind, ItemKind::Invincibility | ItemKind::ActiveCamo);
                play_part("item", it.key, "off", (!personal).then_some(d.pos));
            }
            d.done = true;
            continue;
        }
        if now < d.next {
            continue;
        }
        match it.kind {
            ItemKind::TripMine => {
                d.next = now + std::time::Duration::from_secs_f32(0.1);
                if t >= 1.0 {
                    if !d.armed {
                        d.armed = true;
                        log("ABILITIES: Trip Mine armed");
                        play_part("item", it.key, "armed", Some(d.pos));
                    }
                    if crate::combat::hostile_within(d.pos, MINE_TRIGGER_WU * m) {
                        log("ABILITIES: Trip Mine triggered");
                        play_part("item", it.key, "boom", Some(d.pos));
                        crate::combat::mine_explode([d.pos[0], d.pos[1] + 0.3, d.pos[2]]);
                        d.done = true;
                    }
                }
            }
            ItemKind::PowerDrainer => {
                d.next = now + std::time::Duration::from_secs_f32(0.5);
                crate::combat::area_hurt([d.pos[0], d.pos[1] + 1.0, d.pos[2]], DRAIN_RADIUS_WU * m, DRAIN_PULSE, "Power Drainer");
            }
            ItemKind::Flare => {
                // Renewed every 0.1 s: the blinding rows last only a moment (10107, in game 11-27).
                d.next = now + std::time::Duration::from_secs_f32(0.1);
                if let Some(id) = blind_speffect() {
                    crate::combat::area_speffect(d.pos, FLARE_RADIUS_WU * m, id);
                }
            }
            ItemKind::AutoTurret => {
                d.next = now + std::time::Duration::from_secs_f32(1.0 / SENTRY_RATE);
                let muzzle = [d.pos[0], d.pos[1] + 0.9, d.pos[2]];
                if let Some(at) = crate::combat::sentry_fire(muzzle, SENTRY_RANGE, SENTRY_SHARE) {
                    d.dir = [at[0] - muzzle[0], 0.0, at[2] - muzzle[2]];
                }
            }
            _ => d.next = now + std::time::Duration::from_secs_f32(0.25),
        }
    }
    list.retain(|d| {
        if d.done && d.hum != 0 {
            crate::sound::stop(d.hum);
        }
        !d.done
    });
}

/// A special effect that shrinks a character's own sight (SpEffectParam sight search rate): put on
/// enemies by the Flare. The row with the lowest rate that lasts a few seconds, found once.
fn blind_speffect() -> Option<i32> {
    static ROW: std::sync::OnceLock<Option<i32>> = std::sync::OnceLock::new();
    *ROW.get_or_init(|| {
        use eldenring::cs::{SoloParamRepository, SpEffectParam};
        use fromsoftware_shared::FromStatic;
        let repo = unsafe { SoloParamRepository::instance() }.ok()?;
        let mut rows: Vec<(u32, f32, f32)> = repo
            .rows::<SpEffectParam>()
            .map(|(id, r)| (id, r.sight_search_rate(), r.effect_endurance()))
            // (In game 11-27 no row had x0.5 or less lasting 1-30 s: any shrink, any finite length;
            // rows lasting a few seconds first among equal rates.)
            .filter(|(_, s, e)| *s > 0.0 && *s < 0.95 && *e > 0.0)
            .collect();
        rows.sort_by(|a, b| a.1.total_cmp(&b.1).then(((a.2 - 5.0).abs()).total_cmp(&(b.2 - 5.0).abs())));
        if rows.is_empty() {
            log("ABILITIES: no special effect that shrinks sight: the Flare only shines");
        }
        for (id, s, e) in rows.iter().take(5) {
            log(&format!("ABILITIES: flare candidate SpEffect {id}: own sight x{s:.2}, lasts {e:.0} s"));
        }
        rows.first().map(|r| r.0 as i32)
    })
}

/// Bubble Shield: Chief inside and the attacker outside. Deployable Cover: the attacker on its far
/// side and Chief behind it.
fn items_block(cam_feet: V3, a: V3) -> Option<&'static str> {
    for (i, pos, dir, _) in deployed_live() {
        match ITEMS[i].kind {
            ItemKind::BubbleShield => {
                let r = BUBBLE_RADIUS_WU * M_PER_WU;
                if dist_h(pos, cam_feet) <= r && dist_h(pos, a) > r {
                    return Some("Bubble Shield");
                }
            }
            ItemKind::DeployableCover => {
                let rel = |p: V3| [p[0] - pos[0], p[2] - pos[2]];
                let (c, at) = (rel(cam_feet), rel(a));
                let along = |v: [f32; 2]| v[0] * dir[0] + v[1] * dir[2];
                let side = |v: [f32; 2]| v[0] * -dir[2] + v[1] * dir[0];
                if along(c) < 0.0 && along(c) > -3.0 && side(c).abs() < 1.6 && along(at) > 0.0 {
                    return Some("Deployable Cover");
                }
            }
            _ => {}
        }
    }
    None
}

/// What to draw of the items put down.
pub struct DeployedView {
    pub model: &'static str,
    pub pos: V3,
    pub dir: V3,
    /// 0..1: grows in over its first 0.3 s.
    pub grow: f32,
}

pub fn deployed_views() -> Vec<DeployedView> {
    deployed_live()
        .into_iter()
        .filter(|(i, ..)| !matches!(ITEMS[*i].kind, ItemKind::Invincibility | ItemKind::ActiveCamo | ItemKind::GravLift))
        .map(|(i, pos, dir, t)| DeployedView { model: ITEMS[i].model, pos, dir, grow: (t / 0.3).clamp(0.05, 1.0) })
        .collect()
}

/// Hologram (Reach hologram, Halo 4 storm_hologram): a copy of Chief that runs toward where he aims,
/// up to HOLO_RUN_M, then stands until the use's time is up (Reach 10 s, Halo 4 6.67 s). Drawn as
/// the invaders' Mimic (Chief's own body and gun) with a faint holographic light. It is only drawn:
/// Elden Ring's enemies don't see it (not a game character).
struct Holo {
    id: u64,
    pos: V3,
    dir: V3,
    run_left: f32,
    since: Instant,
    secs: f32,
    last: Instant,
    speed: f32,
}
static HOLO: Mutex<Option<Holo>> = Mutex::new(None);
const HOLO_RUN_M: f32 = 15.0;
const HOLO_SPEED: f32 = 5.6;
/// The wall ray starts this far ahead of the hologram's feet: past the decoy character's capsule.
const HOLO_RAY_START: f32 = 0.65;
/// The highest step the hologram climbs (its ground ray starts this far above its feet).
const HOLO_STEP_M: f32 = 0.5;

fn holo_tick() {
    let now = Instant::now();
    let on = active().filter(|(k, ..)| *k == Kind::Hologram);
    let Ok(mut h) = HOLO.lock() else { return };
    if let Some((_, d, _, id)) = on {
        if h.as_ref().is_none_or(|x| x.id != id) {
            let Some(cam) = crate::combat::camera_snap() else { return };
            let l = (cam.fwd[0] * cam.fwd[0] + cam.fwd[2] * cam.fwd[2]).sqrt().max(1e-3);
            let dir = [cam.fwd[0] / l, 0.0, cam.fwd[2] / l];
            let pos = [cam.feet[0] + dir[0] * 1.0, cam.feet[1], cam.feet[2] + dir[2] * 1.0];
            log(&format!("ABILITIES: Hologram sent toward [{:.2}, {:.2}] for {:.1} s", dir[0], dir[2], d.once_secs));
            *h = Some(Holo { id, pos, dir, run_left: HOLO_RUN_M, since: now, secs: d.once_secs, last: now, speed: 0.0 });
        }
    }
    let Some(x) = h.as_mut() else { return };
    let t = x.since.elapsed().as_secs_f32();
    if t >= x.secs {
        log(&format!("ABILITIES: Hologram faded after {t:.1} s"));
        *h = None;
        return;
    }
    let dt = now.duration_since(x.last).as_secs_f32().min(0.1);
    x.last = now;
    if x.run_left > 0.0 {
        let step = (HOLO_SPEED * dt).min(x.run_left);
        // From just past the decoy's own body (it stands on the hologram, radius 0.5): from the
        // hologram's centre the ray hit the decoy at once and the hologram never left the spot
        // (user, 2026-11-29: "the hologram is not walking forward anymore").
        let head = [x.pos[0] + x.dir[0] * HOLO_RAY_START, x.pos[1] + 1.0, x.pos[2] + x.dir[2] * HOLO_RAY_START];
        let ahead = [x.dir[0] * (step + 0.5), 0.0, x.dir[2] * (step + 0.5)];
        if crate::combat::cast(head, ahead).is_some() {
            // A wall: it stops there.
            x.run_left = 0.0;
        } else {
            x.pos = [x.pos[0] + x.dir[0] * step, x.pos[1], x.pos[2] + x.dir[2] * step];
            x.run_left -= step;
            // Onto the ground under it (slopes, steps).
            // From 0.5 m up (steps up to that), not 1.5: the decoy character stands here, and a ray
            // from above landed on its head, so the hologram climbed onto it frame after frame and
            // flew up into the sky (user, 2026-11-29). Hits above the step height are ignored.
            let from = [x.pos[0], x.pos[1] + HOLO_STEP_M, x.pos[2]];
            if let Some(g) = crate::combat::cast(from, [0.0, -4.0, 0.0]) {
                if g[1] <= x.pos[1] + HOLO_STEP_M {
                    x.pos[1] = g[1];
                }
            }
        }
        x.speed = if x.run_left > 0.0 { HOLO_SPEED } else { 0.0 };
    } else {
        x.speed = 0.0;
    }
}

/// The hologram to draw (an invaders::ActorView of the Mimic kind: Chief's body and gun).
pub fn hologram_view() -> Option<crate::invaders::ActorView> {
    let h = HOLO.lock().ok()?;
    let x = h.as_ref()?;
    let t = x.since.elapsed().as_secs_f32();
    // Flickers a little, and fades out over its last half second.
    let fade = ((x.secs - t) / 0.5).clamp(0.0, 1.0);
    let flare = (0.35 + 0.1 * (t * 7.0).sin()) * fade + (1.0 - fade) * 1.2;
    Some(crate::invaders::ActorView {
        handle: unsafe { std::mem::zeroed() },
        kind: crate::invaders::Kind::Mimic,
        feet: x.pos,
        yaw: x.dir[2].atan2(x.dir[0]),
        speed: x.speed,
        vel: [x.dir[0] * x.speed, 0.0, x.dir[2] * x.speed],
        held: None,
        gait: if x.speed > 0.1 { crate::invaders::GAIT_FRONT } else { crate::invaders::GAIT_IDLE },
        crouch: false,
        t,
        pick: 0,
        flare,
        dead: None,
    })
}

/// Autosentry (Halo 4 storm_auto_turret): a turret hovering by Chief's shoulder while it's on, firing
/// Assault Rifle rounds (SENTRY_SHARE of the rifle's) at the nearest enemy it sees within
/// SENTRY_RANGE, SENTRY_RATE a second (rate, range and share are the mod's choices, not Halo's).
const SENTRY_RANGE: f32 = 30.0;
const SENTRY_RATE: f32 = 4.0;
const SENTRY_SHARE: f32 = 0.5;
struct Sentry {
    pos: V3,
    next: Instant,
    shots: u32,
    /// Which way it points (its last target, else ahead).
    dir: V3,
    start: Instant,
}
/// Halo 4's turret Spawn In Time.
const SENTRY_SPAWN_SECS: f32 = 1.0;
static SENTRY: Mutex<Option<Sentry>> = Mutex::new(None);

fn sentry_tick() {
    let on = active().is_some_and(|(k, ..)| k == Kind::Autosentry);
    let Ok(mut s) = SENTRY.lock() else { return };
    if !on {
        if let Some(x) = s.take() {
            log(&format!("ABILITIES: Autosentry packed up after {} shots", x.shots));
        }
        return;
    }
    let Some(cam) = crate::combat::camera_snap() else { return };
    // Halo 4: Chief slams the ground and the turret spawns there (Spawn Radius 0.05, Spawn In Time 1 s),
    // then hovers in place, ahead and to the right of where he slammed, at head height.
    let x = s.get_or_insert_with(|| {
        let l = (cam.right[0] * cam.right[0] + cam.right[2] * cam.right[2]).sqrt().max(1e-3);
        let lf = (cam.fwd[0] * cam.fwd[0] + cam.fwd[2] * cam.fwd[2]).sqrt().max(1e-3);
        let side = [cam.right[0] / l * 0.9 + cam.fwd[0] / lf * 1.4, 0.0, cam.right[2] / l * 0.9 + cam.fwd[2] / lf * 1.4];
        let pos = [cam.feet[0] + side[0], cam.eye[1] + 0.15, cam.feet[2] + side[2]];
        log(&format!("ABILITIES: Autosentry deployed at ({:.1}, {:.1}, {:.1})", pos[0], pos[1], pos[2]));
        play_part("ability", "h4_autosentry", "spawn", Some(pos));
        Sentry { pos, next: Instant::now() + std::time::Duration::from_secs_f32(SENTRY_SPAWN_SECS), shots: 0, dir: [cam.fwd[0], 0.0, cam.fwd[2]], start: Instant::now() }
    });
    if Instant::now() >= x.next {
        x.next = Instant::now() + std::time::Duration::from_secs_f32(1.0 / SENTRY_RATE);
        match crate::combat::sentry_fire(x.pos, SENTRY_RANGE, SENTRY_SHARE) {
            Some(at) => {
                x.shots += 1;
                x.dir = [at[0] - x.pos[0], at[1] - x.pos[1], at[2] - x.pos[2]];
            }
            None => {}
        }
    }
}

/// Where the Autosentry hovers, which way it points and how far it has spawned in (0..1), plus its
/// age (s) for its hover (for drawing). It rises from the ground where Chief slammed it as it spawns.
pub fn sentry_pos() -> Option<(V3, V3, f32, f32)> {
    SENTRY.lock().ok()?.as_ref().map(|x| {
        let t = x.start.elapsed().as_secs_f32();
        let k = (t / SENTRY_SPAWN_SECS).clamp(0.0, 1.0);
        let ease = k * k * (3.0 - 2.0 * k);
        let bob = 0.04 * (t * 2.2).sin();
        let pos = [x.pos[0], x.pos[1] - 1.2 * (1.0 - ease) + bob * ease, x.pos[2]];
        (pos, x.dir, ease, t)
    })
}

/// Promethean Vision (Halo 4 storm_forerunner_vision): enemies seen through walls this far (m).
const VISION_RANGE: f32 = 45.0;
/// The enemies it shows (feet, radius, height), refreshed by fx_tick on the game thread.
static VISION: Mutex<Vec<(V3, f32, f32)>> = Mutex::new(Vec::new());

/// What Promethean Vision shows now (empty when it's off).
pub fn vision_spots() -> Vec<(V3, f32, f32)> {
    VISION.lock().map(|v| v.clone()).unwrap_or_default()
}

static CAMO_APPLIED: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// Game thread, every frame: the effects that touch the game (camo's special effect).
pub fn fx_tick() {
    use eldenring::cs::ChrInsExt;
    use fromsoftware_shared::FromStatic;
    use std::sync::atomic::Ordering;
    holo_tick();
    decoy_tick();
    sentry_tick();
    let vision = active().is_some_and(|(k, ..)| k == Kind::Vision);
    if let Ok(mut v) = VISION.lock() {
        let was = v.len();
        *v = if vision { crate::combat::hostile_spots(VISION_RANGE) } else { Vec::new() };
        if vision && v.len() != was {
            log(&format!("ABILITIES: Promethean Vision shows {} enemies within {VISION_RANGE:.0} m", v.len()));
            if let Some(cam) = crate::combat::camera_snap() {
                for (f, r, h) in v.iter() {
                    let d = [f[0] - cam.eye[0], f[1] - cam.eye[1], f[2] - cam.eye[2]];
                    let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                    let ahead = (d[0] * cam.fwd[0] + d[1] * cam.fwd[1] + d[2] * cam.fwd[2]) / dist.max(1e-3);
                    log(&format!("ABILITIES:   enemy at {dist:.1} m (facing {ahead:.2}), {:.1} m below the eye, radius {r:.2}, height {h:.2}", -d[1]));
                }
            }
        }
    }
    items_tick();
    let near_jammer = crate::combat::camera_snap().is_some_and(|cam| {
        deployed_live().iter().any(|(i, pos, _, _)| ITEMS[*i].kind == ItemKind::RadarJammer && dist_h(*pos, cam.feet) <= JAMMER_RADIUS_WU * M_PER_WU)
    });
    let cloaked = active().is_some_and(|(k, ..)| k == Kind::Camo) || item_on(ItemKind::ActiveCamo);
    let camo = cloaked || near_jammer;
    // True camo: enemies lose him. The camo effect is made total (camo_speffect: sight and hearing of
    // him x0.01, from x0.2 that still let a soldier at arm's length see him), and enemies close by have
    // their own sight dimmed as by the Flare, renewed while it lasts. (Team 0 had made him unhurtable,
    // not unseen: the soldier kept swinging, user 2026-11-27: "it should just make me invisible".)
    crate::set_player_hidden(cloaked);
    // ... and he can't be locked on to (the game's DISABLE_LOCK_ON action flag, held every frame while
    // cloaked): with only Player Hide the enemies stopped hitting but kept following him (user,
    // 2026-11-27).
    if cloaked {
        if let Ok(player) = unsafe { eldenring::cs::PlayerIns::local_player_mut() } {
            player.chr_ins.chr_ctrl.modifier.data.action_flags.set_disable_lock_on(true);
        }
    }
    // Mimic's Veil's state (ChrIns flags 0x1c7 bit 5, the game's own "hidden as an object" that makes
    // enemies lose you): on while cloaked, off after (only if the camo turned it on).
    {
        static MIMIC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if let Ok(player) = unsafe { eldenring::cs::PlayerIns::local_player_mut() } {
            if cloaked {
                if !player.chr_ins.chr_flags1c7.mimicry_enabled() {
                    MIMIC.store(true, Ordering::Relaxed);
                }
                player.chr_ins.chr_flags1c7.set_mimicry_enabled(true);
            } else if MIMIC.swap(false, Ordering::Relaxed) {
                player.chr_ins.chr_flags1c7.set_mimicry_enabled(false);
            }
        }
    }
    {
        static WAS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if WAS.swap(cloaked, Ordering::Relaxed) != cloaked {
            log(&format!("ABILITIES: player hide + silence {}", if cloaked { "on" } else { "off" }));
        }
    }
    if cloaked {
        static NEXT: Mutex<Option<Instant>> = Mutex::new(None);
        if let Ok(mut n) = NEXT.lock() {
            if n.is_none_or(|t| Instant::now() >= t) {
                *n = Some(Instant::now() + std::time::Duration::from_secs_f32(0.1));
                if let (Some(id), Some(cam)) = (blind_speffect(), crate::combat::camera_snap()) {
                    crate::combat::area_speffect(cam.feet, CAMO_BLIND_M, id);
                }
            }
        }
    }
    let want = if camo { camo_speffect().unwrap_or(0) } else { 0 };
    let have = CAMO_APPLIED.load(Ordering::Relaxed);
    if want == have {
        return;
    }
    let Ok(player) = (unsafe { eldenring::cs::PlayerIns::local_player_mut() }) else { return };
    if have != 0 {
        player.chr_ins.remove_speffect(have);
        log(&format!("ABILITIES: camo effect {have} removed"));
    }
    if want != 0 {
        player.chr_ins.apply_speffect(want, true);
        log(&format!("ABILITIES: camo effect {want} applied"));
    }
    CAMO_APPLIED.store(want, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defs_sane() {
        for d in &DEFS {
            assert!(d.min_energy > 0.0 && d.min_energy <= 1.0, "{}", d.key);
            assert!(d.cost >= 0.0 && d.cost <= 1.0, "{}", d.key);
            assert!(d.recharge > 0.0, "{}", d.key);
            assert!(d.use_ != Use::Once || d.once_secs > 0.0, "{}", d.key);
        }
        let mut keys: Vec<_> = DEFS.iter().map(|d| d.key).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), DEFS.len());
    }
}

/// Test hook (laddertest "holo ..."), research for a Hologram that enemies really attack:
/// `holo buddies` lists the Spirit Ash rows (BuddyParam -> NpcParam team / think / init),
/// `holo spawn <chr> <npc> <think> [init]` makes a debug character 3 m ahead,
/// `holo list` lists the debug set, `holo kill` sets their HP to 0.
pub fn holo_test(args: &[&str]) {
    use eldenring::cs::{BuddyParam, NpcParam, SoloParamRepository, WorldChrMan, ChrDebugSpawnRequest};
    use fromsoftware_shared::FromStatic;
    match args {
        ["buddies", ..] => {
            let Ok(repo) = (unsafe { SoloParamRepository::instance() }) else { return };
            let mut n = 0;
            for (id, b) in repo.rows::<BuddyParam>() {
                let npc = b.npc_param_id();
                let (team, soul) = repo.get::<NpcParam>(npc as u32).map(|r| (r.team_type() as i32, r.get_soul() as i32)).unwrap_or((-1, -1));
                log(&format!(
                    "HOLOTEST: buddy {id} trigger {} npc {npc} think {} init {} team {team} soul {soul}",
                    b.trigger_sp_effect_id(), b.npc_think_param_id(), b.npc_player_init_param_id()
                ));
                n += 1;
            }
            log(&format!("HOLOTEST: {n} buddy rows"));
        }
        ["spawn", chr, npc, think, rest @ ..] => {
            let (Ok(chr), Ok(npc), Ok(think)) = (chr.parse::<i32>(), npc.parse::<i32>(), think.parse::<i32>()) else { return };
            let init = rest.first().and_then(|s| s.parse::<i32>().ok()).unwrap_or(-1);
            let Some(cam) = crate::combat::camera_snap() else { return };
            let l = (cam.fwd[0] * cam.fwd[0] + cam.fwd[2] * cam.fwd[2]).sqrt().max(1e-3);
            let p = [cam.feet[0] + cam.fwd[0] / l * 3.0, cam.feet[1] + 0.2, cam.feet[2] + cam.fwd[2] / l * 3.0];
            let Ok(wcm) = (unsafe { WorldChrMan::instance_mut() }) else { return };
            wcm.spawn_debug_character(&ChrDebugSpawnRequest {
                chr_id: chr, chara_init_param_id: init, npc_param_id: npc, npc_think_param_id: think,
                event_entity_id: 0, talk_id: 0, pos_x: p[0], pos_y: p[1], pos_z: p[2],
            });
            log(&format!("HOLOTEST: spawn c{chr:04} npc {npc} think {think} init {init} at ({:.1}, {:.1}, {:.1})", p[0], p[1], p[2]));
        }
        ["list", ..] => {
            let Ok(wcm) = (unsafe { WorldChrMan::instance() }) else { return };
            let last = wcm.debug_chr_creator.last_created_chr.map(|p| p.as_ptr() as usize).unwrap_or(0);
            log(&format!("HOLOTEST: last created {last:#x}"));
            for c in wcm.debug_chr_set.characters() {
                let p = &c.modules.physics.position;
                log(&format!(
                    "HOLOTEST: debug chr {:?} npc {} param {} team {} hp {}/{} at ({:.1}, {:.1}, {:.1}) ptr {:#x} render {} opacity {:.2} type {:?}",
                    c.field_ins_handle, c.npc_id, c.npc_param_id, c.team_type, c.modules.data.hp, c.modules.data.max_hp, p.0, p.1, p.2, c as *const _ as usize,
                    c.chr_flags1c5.enable_render(), c.opacity_keyframes_multiplier, c.chr_type
                ));
            }
        }
        ["near", ..] => {
            let Ok(wcm) = (unsafe { WorldChrMan::instance() }) else { return };
            for e in wcm.chr_inses_by_distance.iter().take(12) {
                let c = unsafe { e.chr_ins.as_ref() };
                // EnemyIns.npc_think_param sits right after ChrIns + four pointers (fromsoftware-rs).
                let think = unsafe { *((c as *const _ as *const u8).add(std::mem::size_of::<eldenring::cs::ChrIns>() + 0x20) as *const i32) };
                log(&format!(
                    "HOLOTEST: near {:.1} m: c{:04} param {} think? {} team {} hp {} type {:?} render {}",
                    e.distance, c.npc_id, c.npc_param_id, think, c.team_type, c.modules.data.hp, c.chr_type, c.chr_flags1c5.enable_render()
                ));
            }
        }
        ["show", ..] => {
            let Ok(wcm) = (unsafe { WorldChrMan::instance_mut() }) else { return };
            for c in wcm.debug_chr_set.characters() {
                let c = unsafe { &mut *(c as *const _ as *mut eldenring::cs::ChrIns) };
                c.chr_flags1c5.set_enable_render(true);
                c.opacity_keyframes_multiplier = 1.0;
            }
            log("HOLOTEST: debug characters shown");
        }
        ["team", t, ..] => {
            let Ok(t) = t.parse::<u8>() else { return };
            let Ok(wcm) = (unsafe { WorldChrMan::instance_mut() }) else { return };
            for c in wcm.debug_chr_set.characters() {
                let c = unsafe { &mut *(c as *const _ as *mut eldenring::cs::ChrIns) };
                c.team_type = t;
                c.debug_flags.set_disabled_secondary_actions(true);
            }
            log(&format!("HOLOTEST: debug characters' team -> {t}, no attacks"));
        }
        ["kill", ..] => {
            let Ok(wcm) = (unsafe { WorldChrMan::instance_mut() }) else { return };
            for c in wcm.debug_chr_set.characters() {
                let c = unsafe { &mut *(c as *const _ as *mut eldenring::cs::ChrIns) };
                c.modules.data.hp = 0;
            }
            log("HOLOTEST: debug characters' hp -> 0");
        }
        _ => log(&format!("HOLOTEST: unknown {args:?}")),
    }
}

/// The Hologram's stand-in game character, so Elden Ring's enemies really go for it (user, 2026-11-27:
/// "Hologram that enemies attack"). A debug-spawned Spirit Ash character (WorldChrMan's debug
/// character creator; team 47 like every [Spirit Summon] row) that the mod places on the hologram
/// each frame. Debug flags: no attacks (disabled_secondary_actions), no walking of its own
/// (disabled_movement); its own model hidden (the hologram is drawn as Chief); HP topped up so it
/// lasts the hologram's time. Between uses it is parked (character_disabled) and reused.
/// Settings file "hologram" (optional): `chr= npc= think= init= team=`.
struct Decoy {
    handle: Option<eldenring::cs::FieldInsHandle>,
    /// A spawn was asked for; the creator's last_created_chr before it (to spot the new one).
    asked: Option<(Instant, usize)>,
    hp: i32,
    hits: u32,
    provoked: Option<Instant>,
}
static DECOY: Mutex<Decoy> = Mutex::new(Decoy { handle: None, asked: None, hp: 0, hits: 0, provoked: None });
const DECOY_PROVOKE_SECS: f32 = 2.0;
const DECOY_RANGE_M: f32 = 30.0;

fn decoy_config() -> [i32; 5] {
    // c0000 = the human model (always loaded); Spirit Ash row 20700001's NPC, AI and outfit.
    let mut c = [0, 100000010, 100000010, 26050, 47];
    if let Ok(t) = std::fs::read_to_string(crate::paths::settings("hologram")) {
        for l in t.lines() {
            let Some((k, v)) = l.split_once('=') else { continue };
            let Ok(v) = v.trim().parse::<i32>() else { continue };
            let i = match k.trim() { "chr" => 0, "npc" => 1, "think" => 2, "init" => 3, "team" => 4, _ => continue };
            c[i] = v;
        }
    }
    c
}

fn decoy_tick() {
    use eldenring::cs::{ChrDebugSpawnRequest, ChrIns, WorldChrMan};
    use fromsoftware_shared::FromStatic;
    let holo = HOLO.lock().ok().and_then(|h| h.as_ref().map(|x| (x.pos, x.dir)));
    let Ok(mut d) = DECOY.lock() else { return };
    let Ok(wcm) = (unsafe { WorldChrMan::instance_mut() }) else { return };
    // Our character, if it still exists (an area load clears the debug set).
    let find = |wcm: &WorldChrMan, h: &eldenring::cs::FieldInsHandle| -> Option<*mut ChrIns> {
        wcm.debug_chr_set.characters().find(|c| c.field_ins_handle == *h).map(|c| c as *const ChrIns as *mut ChrIns)
    };
    let mut chr = d.handle.as_ref().and_then(|h| find(wcm, h));
    if chr.is_none() && d.handle.is_some() {
        log("ABILITIES: Hologram decoy character gone (area load?)");
        d.handle = None;
    }
    let cfg = decoy_config();
    // A spawn in flight: the creator's newest character once it changes.
    if let Some((at, before)) = d.asked {
        let last = wcm.debug_chr_creator.last_created_chr.map(|p| p.as_ptr() as usize).unwrap_or(0);
        if last != 0 && last != before {
            let c = unsafe { &mut *(last as *mut ChrIns) };
            d.handle = Some(c.field_ins_handle.clone());
            d.asked = None;
            d.hp = c.modules.data.max_hp;
            log(&format!(
                "ABILITIES: Hologram decoy spawned: c{:04} param {} team {} hp {} after {:.2} s",
                c.npc_id, c.npc_param_id, c.team_type, c.modules.data.hp, at.elapsed().as_secs_f32()
            ));
            chr = Some(c);
        } else if at.elapsed().as_secs_f32() > 3.0 {
            log("ABILITIES: Hologram decoy spawn never came (3 s)");
            d.asked = None;
        }
    }
    match (holo, chr) {
        (Some((pos, dir)), Some(c)) => {
            let c = unsafe { &mut *c };
            if c.debug_flags.character_disabled() {
                c.debug_flags.set_character_disabled(false);
                d.hp = c.modules.data.max_hp;
                d.hits = 0;
                d.provoked = None;
                log("ABILITIES: Hologram decoy back in play");
            }
            c.debug_flags.set_disabled_secondary_actions(true);
            c.debug_flags.set_disabled_movement(true);
            c.team_type = cfg[4] as u8;
            c.chr_flags1c5.set_enable_render(false);
            let phys = &mut c.modules.physics;
            phys.position.0 = pos[0];
            phys.position.1 = pos[1];
            phys.position.2 = pos[2];
            phys.chr_proxy_pos_update_requested = true;
            let _ = dir;
            // Hits: logged (the proof enemies go for it), then topped up.
            let hp = c.modules.data.hp;
            if hp < d.hp {
                d.hits += 1;
                log(&format!("ABILITIES: Hologram decoy hit ({} -> {hp}), hit {}", d.hp, d.hits));
            }
            c.modules.data.hp = c.modules.data.max_hp;
            d.hp = c.modules.data.max_hp;
            // Enemies already on Chief keep their target unless provoked: every DECOY_PROVOKE_SECS
            // the decoy "hits" each hostile within DECOY_RANGE_M (an engine dagger bullet it owns).
            let due = d.provoked.is_none_or(|t| t.elapsed().as_secs_f32() >= DECOY_PROVOKE_SECS);
            if due {
                d.provoked = Some(Instant::now());
                let owner = c.field_ins_handle.clone();
                let from = [pos[0], pos[1] + 1.2, pos[2]];
                let list = crate::combat::hostiles_near(pos, DECOY_RANGE_M);
                for (h, at) in list.iter() {
                    crate::aggro::provoke_from(owner.clone(), h.clone(), from, *at);
                }
                if !list.is_empty() {
                    log(&format!("ABILITIES: Hologram decoy provoked {} enemies within {DECOY_RANGE_M:.0} m", list.len()));
                }
            }
        }
        (Some((pos, _)), None) if d.asked.is_none() => {
            let before = wcm.debug_chr_creator.last_created_chr.map(|p| p.as_ptr() as usize).unwrap_or(0);
            wcm.spawn_debug_character(&ChrDebugSpawnRequest {
                chr_id: cfg[0], npc_param_id: cfg[1], npc_think_param_id: cfg[2], chara_init_param_id: cfg[3],
                event_entity_id: 0, talk_id: 0, pos_x: pos[0], pos_y: pos[1] + 0.2, pos_z: pos[2],
            });
            d.asked = Some((Instant::now(), before));
            log(&format!("ABILITIES: Hologram decoy asked for: c{:04} npc {} think {} init {}", cfg[0], cfg[1], cfg[2], cfg[3]));
        }
        (None, Some(c)) => {
            let c = unsafe { &mut *c };
            if !c.debug_flags.character_disabled() {
                c.chr_flags1c5.set_enable_render(false);
                c.debug_flags.set_character_disabled(true);
                log(&format!("ABILITIES: Hologram decoy parked ({} hits taken)", d.hits));
            }
        }
        _ => {}
    }
}
