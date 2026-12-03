//! Halo: Reach's assassinations on Elden Ring's critical spots (user, 2026-10-31: "in elden ring
//! you can stance break and go to their critical spot and riposte them ... incorporate halo
//! reaches assassinations to play if you hold melee on an enemys critical spot and an
//! assassination animation plays and does massive damage").
//!
//! - Stance: Chief's hits wear down the enemy's own stance (its super armor, the game's
//!   CSChrSuperArmorModule sa_durability). When it runs out, an engine hit (aggro.rs break_stance)
//!   lands at once and Elden Ring itself breaks the stance: the enemy staggers (its animation 8700),
//!   and only that counts as broken (combat.rs track_staggers).
//! - Critical spots: Elden Ring's ThrowParam rows for the player against that enemy's model
//!   (distance, the angle window around the enemy): a window behind it is a backstab (any time,
//!   like Reach), one in front a riposte (only while its stance is broken). Any enemy, rows or not
//!   (user, 2026-11-01: "i want to be able to do an animation on ANY enemy"; a knocked-down golem
//!   gave no prompt): within REACH of its body's edge, from behind or, with its stance broken, from
//!   any side. Big enemies (trolls, golems) and big bosses only once their stance is broken; normal
//!   ones and human-sized bosses (the Mimic Tear) from behind any time too (user, 2026-11-01). The
//!   rows only add the enemy's own critically-hit animation.
//! - Hold melee there (HOLD_SECS; a tap is still a bash): Chief's melee plays, the enemy plays its
//!   own "critically hit" animation (the row's defender animation, so it exists for that model),
//!   and STRIKE_SECS later it takes ASSASSINATION_MELEES x the gun's melee damage (non-bosses at
//!   least half their health). Chief holds still meanwhile, the view on the enemy.
//!
//! Not yet seen in game (written while the user was playing): log lines "ASSASSINATE:".

use std::collections::HashMap;
use std::ptr::NonNull;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use eldenring::cs::{ChrIns, FieldInsHandle, SoloParamRepository};
use eldenring::param::THROW_PARAM_ST;
use fromsoftware_shared::FromStatic;

use crate::log;

type V3 = [f32; 3];

/// Hold melee this long at a critical spot to assassinate (a tap bashes).
pub const HOLD_SECS: f32 = 0.3;
/// From the start to the blow landing (Chief's melee swing, the enemy's stagger).
const STRIKE_SECS: f32 = 0.55;
/// Chief holds still and keeps the view on the enemy this long.
const LOCK_SECS: f32 = 1.2;
/// Damage: this many of the gun's melee hits...
pub const ASSASSINATION_MELEES: f32 = 6.0;
/// ...and at least this share of a normal enemy's health.
const MIN_HEALTH_SHARE: f32 = 0.5;
/// Of a boss's health an assassination takes (mini bosses MIN_HEALTH_SHARE, regular enemies all).
const BOSS_HEALTH_SHARE: f32 = 0.3;
/// This much HP makes a mini boss (combat.rs threat_of: the same line).
const MINI_BOSS_HP: i32 = 2500;
/// The prompt outlives its window this long (s): a hold under way isn't lost to the target
/// turning a little (user, 2026-11-07: "assassinations dont go off sometimes when holding b").
const READY_GRACE_SECS: f32 = 0.5;
static READY_SEEN: Mutex<Option<Instant>> = Mutex::new(None);
/// Reach for any enemy, from the edge of its body (metres).
const REACH: f32 = 1.6;
/// Bigger than this (height, half-width from its model box, metres) is a big enemy: stance first.
const BIG_HEIGHT: f32 = 2.6;
const BIG_HALF_WIDTH: f32 = 0.9;
/// Half-angle of the backstab window (degrees off straight behind).
const FALLBACK_HALF_ANGLE: f32 = 60.0;
/// Extra reach over ThrowParam's distances: Chief is a bigger, Halo-moving character.
const DIST_SLACK: f32 = 0.6;
/// Stance damage per point of Halo damage: guns and explosions, melee. Halo guns fire far faster
/// than Elden Ring weapons swing: an Assault Rifle (~13 x 2 per round, 10 rounds/s) wears ~30 a
/// second, about a greatsword's rate; a bash (~270 with the mod's multipliers) ~65. Normal enemies'
/// stance is ~10-60, bosses' ~80-200. Melee doubled 2026-11-01 (user: "increase melee stance break
/// damage"), and again 2026-11-06 (0.5 -> 0.75): a bash now wears ~200, most bosses' stance in one.
pub const STANCE_PER_SHOT: f32 = 0.12;
pub const STANCE_PER_MELEE: f32 = 0.75;

/// One of Elden Ring's player-on-enemy throws (ripostes and backstabs).
#[derive(Clone, Copy, Debug)]
struct Throw {
    row: u32,
    dist: f32,
    /// The attacker's bearing around the defender (degrees, 0 = in front of it).
    ang: (f32, f32),
    def_anim: i32,
    kind: u8,
    enable: u8,
}

impl Throw {
    /// The window as (start, end) in 0..360 (it may wrap past 360), or None when it's all round.
    fn window(&self) -> Option<(f32, f32)> {
        if (self.ang.1 - self.ang.0).abs() >= 359.9 {
            return None;
        }
        Some((self.ang.0.rem_euclid(360.0), self.ang.1.rem_euclid(360.0)))
    }
    /// The window's middle, degrees off the defender's nose (0 front, 180 behind).
    fn centre(&self) -> f32 {
        match self.window() {
            None => 0.0,
            Some((a, b)) => wrap180(if a <= b { (a + b) * 0.5 } else { (a + b + 360.0) * 0.5 }).abs(),
        }
    }
    fn behind(&self) -> bool {
        self.centre() > 90.0
    }
    fn contains(&self, bearing: f32) -> bool {
        let x = bearing.rem_euclid(360.0);
        match self.window() {
            None => true,
            Some((a, b)) if a <= b => x >= a && x <= b,
            Some((a, b)) => x >= a || x <= b,
        }
    }
}

fn wrap180(a: f32) -> f32 {
    let mut a = a % 360.0;
    if a > 180.0 {
        a -= 360.0;
    }
    if a <= -180.0 {
        a += 360.0;
    }
    a
}

/// ThrowParam rows with the player as the attacker, by defender model (character_id).
/// None until the game's params are loaded (read again then).
fn throws() -> Option<&'static HashMap<i32, Vec<Throw>>> {
    static T: OnceLock<HashMap<i32, Vec<Throw>>> = OnceLock::new();
    if let Some(t) = T.get() {
        return Some(t);
    }
    let built = {
        let mut out: HashMap<i32, Vec<Throw>> = HashMap::new();
        let repo = unsafe { SoloParamRepository::instance() }.ok()?;
        let mut kinds: HashMap<(u8, u8, bool), u32> = HashMap::new();
        let mut rows = 0;
        for i in 0..100_000usize {
            let Some(t) = repo.get_row_by_index::<eldenring::cs::ThrowParam>(i) else { break };
            let t: &THROW_PARAM_ST = t;
            rows += 1;
            if t.atk_chr_id() != 0 || t.def_anim_id() <= 0 {
                continue;
            }
            let th = Throw {
                row: i as u32,
                dist: t.dist(),
                ang: (t.diff_ang_min(), t.diff_ang_max()),
                def_anim: t.def_anim_id(),
                kind: t.throw_type(),
                enable: t.atk_enable_state(),
            };
            *kinds.entry((th.kind, th.enable, th.behind())).or_default() += 1;
            out.entry(t.def_chr_id()).or_default().push(th);
        }
        if rows == 0 {
            return None;
        }
        log(&format!(
            "ASSASSINATE: ThrowParam {rows} rows, {} enemy models with player throws; (type, enable state, behind) counts {:?}",
            out.len(),
            kinds
        ));
        out
    };
    Some(T.get_or_init(|| built))
}

/// A character Chief might assassinate (combat.rs passes its list every frame).
pub struct Candidate {
    pub ptr: NonNull<ChrIns>,
    pub handle: FieldInsHandle,
    pub feet: V3,
    pub radius: f32,
    /// Its height (to the top of its model box).
    pub height: f32,
    pub hostile: bool,
    pub boss: bool,
}

#[derive(Clone, Copy)]
struct Ready {
    handle: FieldInsHandle,
    def_anim: Option<i32>,
    riposte: bool,
    boss: bool,
    /// The ThrowParam row (index, defender animation) it came from.
    row: Option<(u32, i32)>,
    /// Its feet and radius when found, and whether it is a big one (sync.rs picks the action).
    feet: V3,
    radius: f32,
    big: bool,
    /// Taller than BIG_HEIGHT: Reach's assassinations against Elites (a soldier with a 1 m wide model
    /// box, "big" by width, got the leap onto an Elite's back).
    tall: bool,
    /// Open only because it is staggered (not snuck up on): the prompt's grace ends with the stagger.
    stagger: bool,
}

struct Active {
    ready: Ready,
    started: Instant,
    struck: bool,
    damage: f32,
    /// When the blow lands and how long Chief is held (Reach's cutaway: its action's length).
    strike: f32,
    lock: f32,
    /// Reach's cutaway plays (sync.rs).
    sync: bool,
    /// The enemy's critically-hit animation was asked for.
    reacted: bool,
}

static READY: Mutex<Option<Ready>> = Mutex::new(None);
static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);
/// Chief's feet at the last update (where the assassination starts from).
static CHIEF: Mutex<Option<V3>> = Mutex::new(None);

/// The enemy's nose (horizontal unit): its orientation applied to local -Z (Torrent's nose
/// measured in game: warthog.rs, "local axis -Z").
fn nose(chr: &ChrIns) -> Option<V3> {
    let q = &chr.modules.physics.orientation;
    nose_of((q.0, q.1, q.2, q.3))
}

fn nose_of((x, y, z, w): (f32, f32, f32, f32)) -> Option<V3> {
    let v = [0.0f32, 0.0, -1.0];
    let u = [x, y, z];
    let cross = |a: V3, b: V3| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let t = cross(u, v).map(|c| c * 2.0);
    let ut = cross(u, t);
    let f = [v[0] + t[0] * w + ut[0], 0.0, v[2] + t[2] * w + ut[2]];
    let n = (f[0] * f[0] + f[2] * f[2]).sqrt();
    (n > 1e-3).then(|| [f[0] / n, 0.0, f[2] / n])
}

/// Chief's bearing around the enemy (degrees, -180..180): 0 in front of its nose, +-180 behind.
fn bearing_deg(n: V3, to_me: V3) -> f32 {
    let d = (to_me[0] * to_me[0] + to_me[2] * to_me[2]).sqrt().max(1e-3);
    let cosb = (to_me[0] * n[0] + to_me[2] * n[2]) / d;
    let crossy = n[2] * to_me[0] - n[0] * to_me[2];
    cosb.clamp(-1.0, 1.0).acos().to_degrees() * if crossy < 0.0 { -1.0 } else { 1.0 }
}

/// True while the enemy is staggered: Elden Ring's own stance break playing (combat.rs
/// track_staggers). Not its stance reading 0 (Malenia sits at 0 of 80 at times) nor the mod's old
/// 3.5 s window after a run-out stance: both let bosses be assassinated without staggering (user,
/// 2026-11-21; the user's log had Malenia "riposte ready" right after one bash "ran out" her 80).
fn stance_broken(chr: &ChrIns) -> bool {
    crate::combat::staggered(chr.field_ins_handle)
}

/// Every frame (combat.rs, game thread): which enemy Chief could assassinate now, if any.
pub fn update(chief_feet: V3, chief_dir: V3, list: &[Candidate]) {
    if let Ok(mut c) = CHIEF.try_lock() {
        *c = Some(chief_feet);
    }
    let mut best: Option<(f32, Ready)> = None;
    for c in list {
        if !c.hostile {
            continue;
        }
        let chr = unsafe { c.ptr.as_ref() };
        let to_me = [chief_feet[0] - c.feet[0], 0.0, chief_feet[2] - c.feet[2]];
        let d = (to_me[0] * to_me[0] + to_me[2] * to_me[2]).sqrt();
        // Big enemies (golems, dragons) are wide and tall: their edge, and up to 3 m of height.
        // Giants: more reach from their edge (Chief stood 13.8 m from the Fire Giant's centre, its
        // radius 10, and never got the prompt: 2026-11-06).
        let reach = REACH + (c.radius * 0.25).min(4.0);
        if d > c.radius + reach + DIST_SLACK || (chief_feet[1] - c.feet[1]).abs() > 3.0 {
            continue;
        }
        // Chief must face it.
        let toward = [-to_me[0] / d.max(1e-3), 0.0, -to_me[2] / d.max(1e-3)];
        let face = toward[0] * chief_dir[0] + toward[2] * chief_dir[2];
        let flat = (chief_dir[0] * chief_dir[0] + chief_dir[2] * chief_dir[2]).sqrt().max(1e-3);
        if face / flat < 0.5 {
            continue;
        }
        let Some(n) = nose(chr) else { continue };
        let bearing = bearing_deg(n, to_me);
        let broken = stance_broken(chr);
        let big = c.height > BIG_HEIGHT || c.radius > BIG_HALF_WIDTH;
        // Tall enemies (golems, giants), mini bosses and bosses: only once staggered (stance broken);
        // regular ones also from behind (user, 2026-11-07: "big enemies (like golems) and bosses
        // should be able to have an assassination ... only when they are staggered. regular npcs ...
        // if stance broken or snuck up on"). Wide-but-short ones (a soldier's 1 m box) are regular.
        let need_break = c.boss || c.height > BIG_HEIGHT || chr.modules.data.max_hp >= MINI_BOSS_HP;
        let rows = throws().and_then(|t| t.get(&(chr.character_id as i32)));
        // Its own critical spot when Elden Ring has one here (with its critically-hit animation)...
        let row = rows.and_then(|rows| {
            rows.iter()
                .find(|t| d <= t.dist + c.radius + DIST_SLACK && t.contains(bearing) && ((t.behind() && !need_break) || broken))
                .map(|t| Ready {
                    handle: c.handle,
                    def_anim: Some(t.def_anim),
                    riposte: !t.behind(),
                    boss: c.boss,
                    row: Some((t.row, t.def_anim)),
                    feet: c.feet,
                    radius: c.radius,
                    big,
                    tall: c.height > BIG_HEIGHT,
                    stagger: !(t.behind() && !need_break),
                })
        });
        // ...else anywhere close: behind it, or any side once its stance is broken.
        let found = row.or_else(|| {
            let behind = 180.0 - bearing.abs() <= FALLBACK_HALF_ANGLE;
            (d <= c.radius + reach && ((behind && !need_break) || broken)).then_some(Ready {
                handle: c.handle,
                def_anim: None,
                riposte: !behind,
                boss: c.boss,
                row: None,
                feet: c.feet,
                radius: c.radius,
                big,
                tall: c.height > BIG_HEIGHT,
                stagger: !(behind && !need_break),
            })
        });
        if let Some(r) = found {
            if best.as_ref().is_none_or(|(bd, _)| d < *bd) {
                best = Some((d, r));
            }
        }
    }
    let mut new = best.map(|(_, r)| r);
    // A moment's grace for the last one found, while it is still in the list.
    if new.is_some() {
        if let Ok(mut t) = READY_SEEN.lock() {
            *t = Some(Instant::now());
        }
    } else {
        let prev = READY.lock().ok().and_then(|r| *r);
        let fresh = READY_SEEN.lock().ok().and_then(|t| *t).is_some_and(|t| t.elapsed().as_secs_f32() < READY_GRACE_SECS);
        if let Some(pr) = prev.filter(|pr| fresh && list.iter().any(|c| c.handle == pr.handle) && (!pr.stagger || crate::combat::staggered(pr.handle))) {
            new = Some(pr);
        }
    }
    // Test hook: the "assassinatetest" settings file (read and deleted; optional range in metres,
    // default 40) assassinates the nearest hostile from wherever Chief is (Reach's cutaway, sync.rs).
    let test = crate::paths::settings("assassinatetest");
    let mut forced = false;
    if let Ok(text) = std::fs::read_to_string(&test) {
        let _ = std::fs::remove_file(&test);
        let range = text.trim().parse::<f32>().unwrap_or(40.0);
        let near = list
            .iter()
            .filter(|c| c.hostile)
            .map(|c| (((c.feet[0] - chief_feet[0]).powi(2) + (c.feet[2] - chief_feet[2]).powi(2)).sqrt(), c))
            .filter(|(d, _)| *d <= range)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        match near {
            Some((d, c)) => {
                let big = c.height > BIG_HEIGHT || c.radius > BIG_HALF_WIDTH;
                log(&format!("ASSASSINATE TEST: {:?} at {d:.1} m (radius {:.2}, height {:.2}{})", c.handle, c.radius, c.height, if big { ", big" } else { "" }));
                new = Some(Ready { handle: c.handle, def_anim: None, riposte: false, boss: c.boss, row: None, feet: c.feet, radius: c.radius, big, tall: c.height > BIG_HEIGHT, stagger: false });
                forced = true;
            }
            None => log(&format!("ASSASSINATE TEST: no hostile within {range:.0} m")),
        }
    }
    if let Ok(mut ready) = READY.lock() {
        let was = ready.map(|r| r.handle);
        if was != new.map(|r| r.handle) {
            if let Some(r) = &new {
                log(&format!(
                    "ASSASSINATE: {} ready on {:?} ({})",
                    if r.riposte { "riposte" } else { "backstab" },
                    r.handle,
                    r.row.map_or("no ThrowParam row: fallback".to_string(), |(row, a)| format!("ThrowParam row index {row}, defender animation {a}"))
                ));
            }
        }
        *ready = new;
    }
    if forced {
        start(300.0);
    }
}

/// True when holding melee now would assassinate.
pub fn ready() -> bool {
    READY.lock().is_ok_and(|r| r.is_some()) && !busy()
}

/// True during an assassination (Chief holds still, no other attacks).
pub fn busy() -> bool {
    ACTIVE.lock().is_ok_and(|a| a.as_ref().is_some_and(|a| a.started.elapsed().as_secs_f32() < a.lock))
}

/// Starts the assassination on the ready enemy (melee held at its critical spot).
/// `melee_damage`: the gun's melee hit. Returns false when nobody is ready.
pub fn start(melee_damage: f32) -> bool {
    let Some(r) = READY.lock().ok().and_then(|r| *r) else { return false };
    // Reach's own: the camera cuts out to Noble Six's assassination (sync.rs), with the Energy
    // Sword's when that is in hand, the pounce ones in the air, the ones against Elites on big
    // enemies. Without the data, the first-person blow as before.
    let chief = CHIEF.lock().ok().and_then(|c| *c).unwrap_or(r.feet);
    let sword = crate::weapons::snapshot().map(|s| crate::weapons::def(s.right.weapon)).filter(|w| w.class == "sword").map(|w| w.key.as_str());
    let airborne = crate::movement::legs_state().is_some_and(|(_, ground, _)| !ground);
    // Reach's or Halo 4's at random; each action lands its blow at its own moment.
    let secs = crate::sync::start(r.feet, r.radius, chief, r.tall, sword, airborne);
    let (strike, lock) = match secs {
        Some((s, at)) => (at, s),
        None => (STRIKE_SECS, LOCK_SECS),
    };
    if let Ok(mut a) = ACTIVE.lock() {
        *a = Some(Active { ready: r, started: Instant::now(), struck: false, damage: melee_damage * ASSASSINATION_MELEES, strike, lock, sync: secs.is_some(), reacted: false });
    }
    log(&format!("ASSASSINATE: {} on {:?}", if r.riposte { "riposte" } else { "backstab" }, r.handle));
    // Its death counts for the medals however the game ends it.
    crate::medals::tag(r.handle, false);
    // One assassination per stagger.
    crate::combat::use_stagger(r.handle);
    true
}

/// Every frame (combat.rs): plays the enemy's side and lands the blow. `find` gives a character's
/// ChrIns from its handle; `hurt` applies damage (returns hp after). Returns (feet of the target,
/// still locked) so combat can hold the view on it.
pub fn tick(find: impl Fn(FieldInsHandle) -> Option<NonNull<ChrIns>>, hurt: impl Fn(NonNull<ChrIns>, f32, bool)) -> Option<V3> {
    let mut guard = ACTIVE.lock().ok()?;
    let a = guard.as_mut()?;
    let t = a.started.elapsed().as_secs_f32();
    if t >= a.lock {
        *guard = None;
        return None;
    }
    let Some(mut ptr) = find(a.ready.handle) else {
        // The blow killed it (dead enemies leave the list): Noble Six's action plays to its end, Chief
        // held meanwhile (it was cut off at the kill, 0.85 s into 2.5 s: user, 2026-11-06, "the
        // animation ended a little early").
        if a.sync && a.struck {
            return None;
        }
        log("ASSASSINATE: the target is gone");
        *guard = None;
        crate::sync::cancel();
        return None;
    };
    let chr = unsafe { ptr.as_mut() };
    // The enemy's own critically-hit animation: at the start, or with Reach's cutaway just
    // before Noble Six's blow lands.
    let react = if a.sync { (a.strike - 0.35).max(0.0) } else { 0.0 };
    // Asked for over 0.1 s (the game takes the request a frame later), logged once.
    if t >= react && t < react + 0.1 {
        if let Some(anim) = a.ready.def_anim {
            if chr.modules.event.request_animation_id != anim {
                chr.modules.event.request_animation_id = anim;
                if !a.reacted {
                    log(&format!("ASSASSINATE: enemy animation {anim} requested"));
                }
                a.reacted = true;
            }
        }
    }
    if a.sync {
        let p = &chr.modules.physics.position;
        crate::sync::follow([p.0, p.1, p.2]);
    }
    if !a.struck && t >= a.strike {
        a.struck = true;
        // Regular enemies die (user, 2026-11-07: "all regular npcs that are assassinated should be
        // 1-hit kills"), mini bosses lose half their health, bosses 30% (the Fire Giant with his
        // boss bar up had lost only a few melee hits' worth).
        let max = chr.modules.data.max_hp as f32;
        let mini = a.ready.tall || chr.modules.data.max_hp >= MINI_BOSS_HP;
        let dmg = if a.ready.boss {
            a.damage.max(max * BOSS_HEALTH_SHARE)
        } else if mini {
            a.damage.max(max * MIN_HEALTH_SHARE)
        } else {
            a.damage.max(chr.modules.data.hp as f32 + 1.0)
        };
        hurt(ptr, dmg, a.ready.riposte);
    }
    let p = &chr.modules.physics.position;
    Some([p.0, p.1, p.2])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn critical_spot_geometry() {
        // Unturned: the nose is -Z (Torrent's, measured in game).
        let n = nose_of((0.0, 0.0, 0.0, 1.0)).unwrap();
        assert!((n[2] + 1.0).abs() < 1e-5);
        // Turned 90 degrees about Y: the nose swings to -X.
        let h = std::f32::consts::FRAC_PI_4;
        let n90 = nose_of((0.0, h.sin(), 0.0, h.cos())).unwrap();
        assert!((n90[0] + 1.0).abs() < 1e-4, "{n90:?}");
        // Chief in front (on the nose side), behind, and to a side.
        assert!(bearing_deg(n, [0.0, 0.0, -2.0]).abs() < 1e-3);
        assert!((bearing_deg(n, [0.0, 0.0, 2.0]).abs() - 180.0).abs() < 1e-3);
        assert!((bearing_deg(n, [2.0, 0.0, 0.0]).abs() - 90.0).abs() < 1e-3);
        // Windows in either convention.
        let back = Throw { row: 0, dist: 1.0, ang: (135.0, 225.0), def_anim: 1, kind: 0, enable: 0 };
        assert!(back.behind() && back.contains(180.0) && back.contains(-170.0) && !back.contains(10.0));
        let back2 = Throw { ang: (150.0, -150.0), ..back };
        assert!(back2.behind() && back2.contains(179.0) && back2.contains(-160.0) && !back2.contains(0.0));
        let front = Throw { ang: (-45.0, 45.0), ..back };
        assert!(!front.behind() && front.contains(0.0) && front.contains(30.0) && !front.contains(180.0));
    }
}
