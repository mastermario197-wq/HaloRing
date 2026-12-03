//! Enemies react to being shot (user, 2026-10-24: "make it to where enemies respond to getting shot").
//! The mod's own damage lowers HP directly, which the game never sees as a hit: no flinch, no
//! aggro, a friendly NPC doesn't turn on you. So each time Chief hits a character (at most every
//! PING_SECS per character), a real engine bullet from the player is spawned just in front of it,
//! aimed at it: the game does that hit itself (the CS2 field note's approach, on this game build).
//!
//! The bullet is the Throwing Dagger's (looked up through the game's own params: goods 1700 ->
//! behaviour -> bullet), so it also deals that small dagger damage on top.

use std::sync::Mutex;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use eldenring::cs::{BulletSpawnData, CSBulletManager, FieldInsHandle, PlayerIns, SoloParamRepository};
use eldenring::param::{BEHAVIOR_PARAM_ST, EQUIP_PARAM_GOODS_ST};
use fromsoftware_shared::{F32Vector4, FromStatic};

use crate::combat::V3;
use crate::log;

/// Throwing Dagger (EquipParamGoods).
const DAGGER_GOODS: u32 = 1700;
/// One engine hit per character this often (the first hit aggroes; more would only add dagger damage).
const PING_SECS: f32 = 4.0;
/// The bullet starts this far in front of the target, flying at it.
const START_BACK: f32 = 0.8;

/// Same layout as the crate's `BulletSpawnData` (its fields are private), field for field.
#[repr(C)]
struct SpawnData {
    owner: FieldInsHandle,
    behavior_id: i32,
    magic_id: i32,
    unk10: u32,
    bullet_id: i32,
    goods_id: i32,
    dummy_poly_id: i32,
    target: FieldInsHandle,
    unk28: u32,
    unk2c: u32,
    unk30: F32Vector4,
    unk40: u32,
    unk44: u32,
    pad48: [u8; 8],
    acceleration_angle: F32Vector4,
    unk60: F32Vector4,
    angle: F32Vector4,
    position: F32Vector4,
    unk90: u64,
    unk98: u64,
    unka0: u64,
    pada8: [u8; 8],
    unkb0_struct: [u8; 0x50],
    unk100: u8,
    pad101: [u8; 15],
}
const _: () = assert!(std::mem::size_of::<SpawnData>() == std::mem::size_of::<BulletSpawnData>());

/// (bullet id, behaviour id), found once.
fn dagger() -> Option<(i32, i32)> {
    static D: OnceLock<Option<(i32, i32)>> = OnceLock::new();
    *D.get_or_init(|| {
        let repo = unsafe { SoloParamRepository::instance() }.ok()?;
        let goods = repo.get::<eldenring::cs::EquipParamGoods>(DAGGER_GOODS).or_else(|| {
            log("AGGRO: no Throwing Dagger in the game's params; enemies won't react to hits");
            None
        })?;
        let goods: &EQUIP_PARAM_GOODS_ST = goods;
        let behavior_id = goods.behavior_id();
        log(&format!(
            "AGGRO: Throwing Dagger: behaviour {behavior_id}, ref {} (category {})",
            goods.ref_id_default(),
            goods.ref_category()
        ));
        // The behaviour row names the bullet (refType 1 = bullet)...
        let mut bullet = repo
            .get::<eldenring::cs::BehaviorParam_PC>(behavior_id as u32)
            .filter(|b: &&BEHAVIOR_PARAM_ST| b.ref_type() == 1 && b.ref_id() > 0)
            .map(|b| b.ref_id());
        // ...or the item refers to its bullet directly (refCategory 1).
        if bullet.is_none() && goods.ref_category() == 1 && goods.ref_id_default() > 0 {
            bullet = Some(goods.ref_id_default());
        }
        let Some(bullet) = bullet else {
            log("AGGRO: couldn't find the Throwing Dagger's bullet; enemies won't react to hits");
            return None;
        };
        if repo.get::<eldenring::cs::Bullet>(bullet as u32).is_none() {
            log(&format!("AGGRO: bullet {bullet} isn't in the Bullet params; enemies won't react to hits"));
            return None;
        }
        log(&format!("AGGRO: hits on characters also land an engine Throwing Dagger bullet {bullet}"));
        // Unseen and unheard: the mod's daggers fly down every shot to break boxes and barrels, and
        // they showed (user, 2026-11-14: "when firing theres bolts that pop up.. can we hide those?",
        // "the bolts/daggers"). Elden Ring's items are off, so no real dagger is thrown with it.
        if let Some(b) = unsafe { SoloParamRepository::instance_mut() }.ok().and_then(|r| r.get_mut::<eldenring::cs::Bullet>(bullet as u32)) {
            b.set_sfx_id_bullet(-1);
            b.set_sfx_id_hit(-1);
            b.set_sfx_id_flick(-1);
            b.set_sfx_id_force_erase(-1);
            b.set_se_id_bullet1(-1);
            b.set_se_id_bullet2(-1);
            b.set_se_id_hit(-1);
            b.set_se_id_flick(-1);
            log(&format!("AGGRO: bullet {bullet}'s effects and sounds off (the daggers fly unseen)"));
        }
        Some((bullet, behavior_id))
    })
}

static LAST: Mutex<Vec<(FieldInsHandle, Instant)>> = Mutex::new(Vec::new());

/// Poise damage the stance-breaking hit carries (Elden Ring breaks a stance only when a hit takes
/// it from above zero to zero or below; the mod leaves a sliver and this hit takes the rest).
const BREAK_POISE: f32 = 1000.0;
/// The breaking hit's stance damage correction (AtkParam atkSuperArmorCorrection, percent). For a
/// player's attack Elden Ring takes the stance damage from the weapon's poise damage times this; the
/// dagger's own is 0, so its hits never wore any stance and BREAK_POISE alone broke nothing ("in the
/// game: NOT broken" on every enemy since 2026-11-06; the mod's own 3.5 s window stood in for the
/// break, so bosses could be assassinated without staggering: user, 2026-11-21). Measured in game
/// 2026-11-21: correction 1000 took 55 off the Tree Sentinel's stance (70 -> 15) and broke a Godrick
/// soldier's (30) outright: it fell into Elden Ring's own stance break (animation 8700).
const BREAK_CORRECTION: f32 = 10_000.0;
/// How long the dagger's attack keeps a boost (the bullet lands within a few frames).
const BREAK_SECS: f32 = 0.5;

/// The dagger's attack as the game has it (what a boosted hit returns to).
#[derive(Clone, Copy, Debug)]
struct DaggerAtk {
    id: u32,
    poise: f32,
    dmg_level: u8,
    knockback: f32,
    atk_obj: u16,
    correction: f32,
}

/// The dagger bullet's attack row (AtkParam_Pc) and its own values, found once.
fn dagger_atk() -> Option<DaggerAtk> {
    static A: OnceLock<Option<DaggerAtk>> = OnceLock::new();
    *A.get_or_init(|| {
        let (bullet, _) = dagger()?;
        let repo = unsafe { SoloParamRepository::instance() }.ok()?;
        let b: &eldenring::param::BULLET_PARAM_ST = repo.get::<eldenring::cs::Bullet>(bullet as u32)?;
        let id = b.atk_id_bullet();
        let atk: &eldenring::param::ATK_PARAM_ST = repo.get::<eldenring::cs::AtkParam_Pc>(id as u32)?;
        let a = DaggerAtk {
            id: id as u32,
            poise: atk.atk_super_armor(),
            dmg_level: atk.dmg_level(),
            knockback: atk.knockback_dist(),
            atk_obj: atk.atk_obj(),
            correction: atk.atk_super_armor_correction(),
        };
        log(&format!(
            "AGGRO: dagger attack {id}: poise damage {} (correction {}), damage level {}, knockback {}, object damage {}",
            a.poise, a.correction, a.dmg_level, a.knockback, a.atk_obj
        ));
        Some(a)
    })
}

/// Since when the dagger's attack carries a boost, and for whom (None: its own values).
static BOOSTED: Mutex<Option<(Instant, FieldInsHandle)>> = Mutex::new(None);

/// True while the dagger carries a boost meant for another character: no other daggers then (a
/// stance-breaking or flinging boost would break or fling whoever else they hit).
fn boosted_for_other(target: FieldInsHandle) -> bool {
    BOOSTED.try_lock().ok().and_then(|b| *b).is_some_and(|(t, h)| t.elapsed().as_secs_f32() < BREAK_SECS && h != target)
}

/// Sets the dagger attack's values (None: leave as they are).
fn set_dagger(poise: Option<f32>, dmg_level: Option<u8>, knockback: Option<f32>, atk_obj: Option<u16>, correction: Option<f32>) {
    let Some(own) = dagger_atk() else { return };
    let Ok(repo) = (unsafe { SoloParamRepository::instance_mut() }) else { return };
    if let Some(atk) = repo.get_mut::<eldenring::cs::AtkParam_Pc>(own.id) {
        if let Some(v) = poise {
            atk.set_atk_super_armor(v);
        }
        if let Some(v) = dmg_level {
            atk.set_dmg_level(v);
        }
        if let Some(v) = knockback {
            atk.set_knockback_dist(v);
        }
        if let Some(v) = atk_obj {
            atk.set_atk_obj(v);
        }
        if let Some(v) = correction {
            atk.set_atk_super_armor_correction(v);
        }
    }
}

/// Puts the dagger's attack back once the boosted hit has landed. Game thread, each frame.
pub fn tick() {
    let Ok(mut b) = BOOSTED.try_lock() else { return };
    if b.is_some_and(|(t, _)| t.elapsed().as_secs_f32() >= BREAK_SECS) {
        if let Some(own) = dagger_atk() {
            set_dagger(Some(own.poise), Some(own.dmg_level), Some(own.knockback), Some(own.atk_obj), Some(own.correction));
        }
        *b = None;
    }
}

/// Elden Ring's "blown away" damage level (AtkParam dmgLevel 4, KnockBackParam damageBlowM: the
/// reaction a giant's sweep throws you with).
const DMG_LEVEL_BLOW: u8 = 4;
/// How far the blow throws (AtkParam knockbackDist, m).
const FLING_KNOCKBACK: f32 = 4.0;

/// A Gravity Hammer blow (user, 2026-11-13: "halo physics (like when an enemy gets hit by a hammer
/// they get flung"): an engine hit now, whatever the last ping, carrying the game's own blown-away
/// reaction, so the enemy flies off its feet (and a body the blow killed is knocked away).
pub fn fling(target: FieldInsHandle, at: V3, back: f32) {
    if let Ok(mut last) = LAST.lock() {
        last.retain(|(h, _)| *h != target);
    }
    if let Ok(mut b) = BOOSTED.lock() {
        set_dagger(Some(BREAK_POISE), Some(DMG_LEVEL_BLOW), Some(FLING_KNOCKBACK), None, None);
        *b = Some((Instant::now(), target));
    }
    hit_from(target, at, back);
}

/// A stance just ran out: an engine hit now, whatever the last ping, carrying enough stance damage
/// to break it in the game (`back`: the body's half-size, so the bullet starts outside it). Whether
/// it broke shows in the enemy's animation (combat.rs track_staggers).
pub fn break_stance(target: FieldInsHandle, at: V3, back: f32) {
    if let Ok(mut last) = LAST.lock() {
        last.retain(|(h, _)| *h != target);
    }
    if let Ok(mut b) = BOOSTED.lock() {
        set_dagger(Some(BREAK_POISE), None, None, None, Some(BREAK_CORRECTION));
        *b = Some((Instant::now(), target));
    }
    hit_from(target, at, back);
}

/// Test hook (combat.rs stance probe): an engine hit now with BREAK_POISE and, if given, that damage
/// level and stance damage correction, the stance left as it is.
pub fn probe_hit(target: FieldInsHandle, at: V3, back: f32, dmg_level: Option<u8>, correction: Option<f32>) {
    if let Ok(mut last) = LAST.lock() {
        last.retain(|(h, _)| *h != target);
    }
    if let Ok(mut b) = BOOSTED.lock() {
        if let Some(c) = correction {
            log(&format!("AGGRO PROBE: dagger stance damage correction -> {c}"));
        }
        set_dagger(Some(BREAK_POISE), dmg_level, None, None, correction);
        *b = Some((Instant::now(), target));
    }
    hit_from(target, at, back);
}


/// The mod's damage stopped a boss at 1 HP: an engine hit now lands the last of it through the
/// game's own damage, so the game's scripts decide what happens (it dies, or its first phase is held
/// and turns into the next: Malenia, Maliketh, Rykard). At most every FINISH_SECS per character.
pub fn finish(target: FieldInsHandle, at: V3, back: f32) {
    static LAST_FINISH: Mutex<Vec<(FieldInsHandle, Instant)>> = Mutex::new(Vec::new());
    let now = Instant::now();
    {
        let Ok(mut f) = LAST_FINISH.try_lock() else { return };
        f.retain(|(_, t)| now.duration_since(*t).as_secs_f32() < FINISH_SECS);
        if f.iter().any(|(h, _)| *h == target) {
            return;
        }
        f.push((target, now));
    }
    if let Ok(mut last) = LAST.lock() {
        last.retain(|(h, _)| *h != target);
    }
    hit_from(target, at, back);
}
const FINISH_SECS: f32 = 0.4;

/// Chief hit `target` (body centre `at`). Game thread.
pub fn hit(target: FieldInsHandle, at: V3) {
    hit_from(target, at, 0.0);
}

fn hit_from(target: FieldInsHandle, at: V3, back: f32) {
    let now = Instant::now();
    {
        let Ok(mut last) = LAST.try_lock() else { return };
        last.retain(|(_, t)| now.duration_since(*t) < Duration::from_secs_f32(PING_SECS));
        if last.iter().any(|(h, _)| *h == target) {
            return;
        }
        last.push((target, now));
    }
    let Ok(player) = (unsafe { PlayerIns::local_player() }) else { return };
    // From Chief's chest to the target.
    let p = &player.chr_ins.modules.physics.position;
    let dir = [at[0] - p.0, at[1] - (p.1 + 1.2), at[2] - p.2];
    let n = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt().max(1e-4);
    let d = [dir[0] / n, dir[1] / n, dir[2] / n];
    let sb = START_BACK + back.max(0.0);
    let start = [at[0] - d[0] * sb, at[1] - d[1] * sb, at[2] - d[2] * sb];
    spawn_dagger(target, start, d);
}

/// No target (FieldInsHandle::is_empty: selector all ones).
fn no_target() -> FieldInsHandle {
    const _: () = assert!(std::mem::size_of::<FieldInsHandle>() == 8);
    unsafe { std::mem::transmute::<[u32; 2], FieldInsHandle>([u32::MAX, u32::MAX]) }
}

/// At most this many world hits a second (automatic guns hit walls many times a second).
const WORLD_PER_SEC: usize = 10;

/// A shot or a blast hit the world at `at`, going `dir`: the dagger bullet into that spot, so what
/// the game breaks with a hit (pots, jars, barrels, crates) breaks (user, 2026-11-13: "if i hit a
/// pot/blow up a pot or barrel they break"). The mod's own shots only hurt characters.
pub fn hit_world(at: V3, dir: V3) {
    let n = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
    if n < 1e-4 {
        return;
    }
    let d = [dir[0] / n, dir[1] / n, dir[2] / n];
    shot_world([at[0] - d[0] * START_BACK, at[1] - d[1] * START_BACK, at[2] - d[2] * START_BACK], d);
}

/// A dagger bullet from `from` along `dir` into the world: it breaks the first breakable thing in
/// its way. Shots send it from just in front of Chief along the whole shot: the boxes and barrels
/// are loose objects the mod's own ray (the level's collision) passes through, so one started at
/// the wall behind them missed them (user, 2026-11-14: "i have a bunch of boxes/barrels in front of
/// me and i cannot break them (melle or bullets)"). At most WORLD_PER_SEC a second.
pub fn shot_world(from: V3, dir: V3) {
    static RECENT: Mutex<Vec<Instant>> = Mutex::new(Vec::new());
    let now = Instant::now();
    {
        let Ok(mut r) = RECENT.try_lock() else { return };
        r.retain(|t| now.duration_since(*t).as_secs_f32() < 1.0);
        if r.len() >= WORLD_PER_SEC {
            return;
        }
        r.push(now);
    }
    let n = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
    if n < 1e-4 {
        return;
    }
    spawn_dagger(no_target(), from, [dir[0] / n, dir[1] / n, dir[2] / n]);
}

/// A blast at `center`: dagger bullets out from it all round (eight a little downward, one down), so
/// the pots and barrels around it break. They take the world hits' allowance for this second.
pub fn burst_world(center: V3) {
    for k in 0..9 {
        let d = if k == 8 {
            [0.0, -1.0, 0.0]
        } else {
            let a = k as f32 * std::f32::consts::TAU / 8.0;
            [a.cos() * 0.94, -0.34, a.sin() * 0.94]
        };
        hit_world([center[0] + d[0] * START_BACK, center[1] + 0.3 + d[1] * START_BACK, center[2] + d[2] * START_BACK], d);
    }
}

/// The dagger bullet from `start` flying `d` (at `target`, or none).
fn spawn_dagger(target: FieldInsHandle, start: V3, d: V3) {
    spawn_dagger_from(None, target, start, d)
}

/// The dagger bullet, owned by `owner` (default Chief): the game takes its hit as that character's attack.
fn spawn_dagger_from(owner: Option<FieldInsHandle>, target: FieldInsHandle, start: V3, d: V3) {
    // Never at another player: the game's own attack would reach them through its netcode (on top of
    // the mod's hit, pvp.rs).
    if crate::invaders::session_player(target) || boosted_for_other(target) {
        return;
    }
    let Some((bullet_id, _behavior)) = dagger() else { return };
    let Ok(player) = (unsafe { PlayerIns::local_player() }) else { return };
    let Ok(bm) = (unsafe { CSBulletManager::instance_mut() }) else { return };
    let data = SpawnData {
        owner: owner.unwrap_or(player.chr_ins.field_ins_handle),
        behavior_id: -1,
        magic_id: -1,
        unk10: 0,
        bullet_id,
        goods_id: -1,
        dummy_poly_id: -1,
        target,
        unk28: 0,
        unk2c: 0,
        unk30: F32Vector4(0.0, 0.0, 0.0, 0.0),
        unk40: 0,
        unk44: 0,
        pad48: [0; 8],
        acceleration_angle: F32Vector4(d[0], d[1], d[2], 0.0),
        unk60: F32Vector4(0.0, 0.0, 0.0, 0.0),
        angle: F32Vector4(d[0], d[1], d[2], 0.0),
        position: F32Vector4(start[0], start[1], start[2], 1.0),
        unk90: 0,
        unk98: 0,
        unka0: 0,
        pada8: [0; 8],
        unkb0_struct: [0; 0x50],
        unk100: 0,
        pad101: [0; 15],
    };
    let spawn: &BulletSpawnData = unsafe { &*(&data as *const SpawnData as *const BulletSpawnData) };
    static LOGGED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    match bm.spawn_bullet(spawn) {
        Ok(()) => {
            if LOGGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 5 {
                log(&format!("AGGRO: engine hit on {target} (bullet {bullet_id})"));
            }
        }
        Err(e) => {
            if LOGGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 5 {
                log(&format!("AGGRO: bullet spawn refused (code {e})"));
            }
        }
    }
}

/// The Hologram's decoy character "hits" `target` (chest point `at`) with the dagger bullet, owned
/// by the decoy, from `from`: the game sees the decoy attack it, and the enemy turns on the decoy
/// (as a Spirit Ash that hits an enemy draws it). Not rate-limited here (abilities.rs paces it).
pub fn provoke_from(owner: FieldInsHandle, target: FieldInsHandle, from: V3, at: V3) {
    let dir = [at[0] - from[0], at[1] - from[1], at[2] - from[2]];
    let n = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt().max(1e-4);
    let d = [dir[0] / n, dir[1] / n, dir[2] / n];
    let start = [at[0] - d[0] * START_BACK, at[1] - d[1] * START_BACK, at[2] - d[2] * START_BACK];
    spawn_dagger_from(Some(owner), target, start, d);
}
