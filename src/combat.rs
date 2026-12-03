//! Hit detection and damage for the Halo weapons (stage 14).
//!
//! The input thread queues attacks (see weapons.rs); they are resolved here on
//! the game thread, once per frame. A shot is a ray from the player's eyes
//! along the camera's view direction. The game's physics world says where the
//! first wall is, and every nearby character is tested as an upright capsule
//! using its own hit radius and hit height. The closest character in front of
//! the wall takes the hit.

use std::{
    ptr::NonNull,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Instant,
};

use eldenring::{
    cs::{
        CSBulletManager, CSCamera, CSFeManImp, CSHavokMan, ChrIns, ChrType, FieldInsHandle, PlayerIns,
        WorldChrMan,
    },
    position::{HavokPosition, PositionDelta},
};
use fromsoftware_shared::FromStatic;

use crate::{
    h2data::{Barrel, Damage, Proj, Weapon, PROJ_DISTANCE_SCALES, PROJ_SUPER_COMBINE},
    log, weapons,
};

// ---- Tuning ----

/// Multiplies every weapon's damage when no damage file exists. 0.55 gives
/// Halo-style shots-to-kill on a 219 HP enemy (e.g. 4 Battle Rifle bursts).
const DEFAULT_DAMAGE_SCALE: f32 = 0.55;
/// On top of the damage scale, per kind of attack: guns (bullets, bolts, needles, projectile
/// blasts), grenades, melee (including the energy sword). User's choice 2026-10-23: all 2x.
/// Your own blasts still hurt you at the plain scale.
const DEFAULT_MULTIPLIER: f32 = 2.0;
/// Guns: halved to 1x (user, 2026-10-24: "make the bullets do .5x less damage, it feels a bit too
/// easy"), then up 0.3x to 1.3x (user, later that day: "increase damage by .3x for all guns").
const DEFAULT_GUN_MULTIPLIER: f32 = 1.3;
/// Melee (including the energy sword): 2x times 1.5 (user, 2026-10-24: "increase damage by melee
/// by 1.5x").
const DEFAULT_MELEE_MULTIPLIER: f32 = 3.0;
/// Per game, on top of the gun multiplier (user, 2026-10-25: "make the newly added weapons do 2x
/// more damage"): the Halo 3, ODST and Reach guns added that day 2x; Halo 2's and CE's 1x. Damage
/// file lines `h2=`, `ce=`, `h3=`, `odst=`, `reach=` override them.
const GAMES: [&str; 6] = ["h2", "ce", "h3", "odst", "reach", "h4"];
const DEFAULT_GAME_MULTIPLIERS: [f32; 6] = [1.0, 1.0, 2.0, 2.0, 2.0, 2.0];
static GAME_MULT_BITS: [AtomicU32; 6] = [const { AtomicU32::new(0) }; 6];

/// Damage multiplier for a weapon's game.
fn game_mult(w: &Weapon) -> f32 {
    let i = GAMES.iter().position(|g| *g == w.game).unwrap_or(0);
    // The Spartan Lasers are anti-vehicle weapons: one beam kills infantry and takes a big bite
    // out of a boss (user, 2026-11-07: "spartan lasers do wayy too little damage").
    let power = if w.key.contains("spartan_laser") { 4.0 } else { 1.0 };
    multiplier(&GAME_MULT_BITS[i], DEFAULT_GAME_MULTIPLIERS[i]) * power
}

/// The game multiplier of the weapon in hand (sword and hammer swings).
fn held_game_mult() -> f32 {
    let aim = AIM_WEAPON.load(Ordering::Relaxed) as usize;
    if aim < weapons::defs().len() { game_mult(weapons::def(aim)) } else { 1.0 }
}

/// Optional damage file, read once at startup so it can be retuned without rebuilding, one per
/// line: `scale=0.55` (everything), `guns=2`, `grenades=2`, `melee=2`. A file holding a single
/// number (the old format) sets the scale.
fn damage_path() -> String {
    crate::paths::settings("damage")
}
/// Team types treated as hostile when no teams file exists. Anything not on
/// the list is never damaged and is logged as SKIP, so friendly NPCs and
/// spirit summons are safe.
const DEFAULT_HOSTILE_TEAMS: [u8; 4] = [6, 7, 9, 48];
/// Optional file listing hostile team numbers, e.g. "6, 7, 9, 48". Read once
/// at startup, so add a team number there instead of rebuilding.
fn teams_path() -> String {
    crate::paths::settings("teams")
}
/// Torrent is never a target.
pub(crate) const TORRENT_NPC_ID: i32 = 8000;
/// Nor Melina: every grace has her standing on it (npc 1000, team 0), drawn and fully opaque at some
/// (2026-11-21: a sniper shot from beside a grace struck her at 0 m and killed her, "betrayal"; the
/// unseen-target rule below only covers the graces where she isn't drawn). At Gatefront, giving the
/// whistle, she is npc 2180 on team 26 (user, 2026-11-21: "i was able to kill melina during her talk
/// at gatefront"). Any team.
pub(crate) const MELINA_NPC_ID: i32 = 1000;
pub(crate) const MELINA_NPC_IDS: [i32; 2] = [MELINA_NPC_ID, 2180];
/// Torrent's characters (8000 on one save, 8002 on a new game's): never targets.
fn is_torrent(npc_id: i32) -> bool {
    (8000..8100).contains(&npc_id)
}

/// Talking (input.rs talk mode: a talk, a rest, Melina) with someone not fighting Chief within this
/// many metres: Chief's guns, grenades and melee hold (user, 2026-11-21: "can we make it to where if
/// melina is talking the player is unable to shoot?").
const TALK_HOLD_RANGE: f32 = 4.0;
static TALK_HOLD: AtomicBool = AtomicBool::new(false);

pub(crate) fn talk_hold() -> bool {
    TALK_HOLD.load(Ordering::Relaxed)
}
/// Top part of a character's capsule that counts as the head.
const HEAD_FRACTION: f32 = 0.18;

/// Halo melee bash (B).
/// A Halo melee worth 60 Halo points (most weapons) does this much; heavier weapons scale by
/// their tag's melee damage (Rocket Launcher and Fuel Rod 120 -> twice as much).
const MELEE_DAMAGE: f32 = 90.0;
const MELEE_TAG_BASE: f32 = 60.0;
/// The Energy Sword's lunge (tested value; Halo 2's lunge one-hit-kills most enemies).
const SWORD_DAMAGE: f32 = 450.0;
/// Headshot multiplier for weapons whose damage tag has "Can Cause Headshots".
const HEADSHOT_MULT: f32 = 2.0;
/// The overcharged Plasma Pistol bolt strips shields in Halo; Elden Ring enemies have none, so it
/// does this many Halo points instead (5 normal bolts).
const OVERCHARGE_HALO_DAMAGE: f32 = 35.0;
/// Halo 2's gravity (engine constant), for projectiles with an air gravity scale.
const HALO_GRAVITY: f32 = 12.714;
/// Most projectiles alive at once.
const MAX_BOLTS: usize = 96;
/// Halo's melee reaches a little past arm's length (its lunge closes the gap): 2.5 m from the body's
/// surface, 45 degrees (2026-11-06: was 2.2 m / 40, and big enemies were judged by their capsule).
const MELEE_RANGE: f32 = 2.5;
const MELEE_CONE_DEG: f32 = 45.0;
/// Energy sword swing. Damage comes from the weapon table.
const SWORD_RANGE: f32 = 3.0;
/// The Gravity Hammer's blow: where it lands (m ahead) and how far around it hits.
const HAMMER_AHEAD: f32 = 1.6;
const HAMMER_RADIUS: f32 = 3.5;
const SWORD_CONE_DEG: f32 = 45.0;
/// Halo 2's sword lunge (user, 2026-10-24: "when you use rt you actually lunge at the enemy"): a
/// hostile this close (from its body's surface) under the reticle turns it red, and a swing dashes
/// Chief at it; the blade lands when he's within SWORD_STRIKE_REACH, or when the dash runs out.
const SWORD_LUNGE_RANGE: f32 = 5.0;
const SWORD_STRIKE_REACH: f32 = 1.0;
const SWORD_LUNGE_MAX_SECS: f32 = 0.45;

/// Physics filter for the line-of-sight ray (world geometry).
const RAY_FILTER: u32 = 0x0200_0058;
/// Start the ray this far in front of the eyes so it can't hit the player.
const RAY_START: f32 = 0.4;
/// A character still counts as hit if its surface is at most this far behind
/// the point where the ray hit something.
const WALL_TOLERANCE: f32 = 0.35;
/// Ignore characters farther than this, whatever the weapon.
const MAX_RANGE: f32 = 450.0;

// ---- Grenade tuning (stage 15) ----

/// Throw speed along the view, plus a small upward toss.
const THROW_SPEED: f32 = 15.0;
const THROW_UP: f32 = 2.5;
const GRAVITY: f32 = 9.81;
/// Share of speed a frag keeps after each bounce.
const FRAG_BOUNCE: f32 = 0.45;
/// Frag fuse starts at its first impact...
const FRAG_FUSE: f32 = 1.5;
/// ...but it always goes off this long after the throw.
const FRAG_MAX_LIFE: f32 = 4.0;
/// Plasma fuse starts when it sticks to a character or a surface.
const PLASMA_FUSE: f32 = 2.0;
const PLASMA_MAX_LIFE: f32 = 5.0;
/// Damage at the centre of the blast, before the damage scale.
const FRAG_DAMAGE: f32 = 320.0;
const PLASMA_DAMAGE: f32 = 450.0;
/// Blast reach. Full damage inside BLAST_CORE, then linear falloff to zero.
const FRAG_RADIUS: f32 = 5.0;
const PLASMA_RADIUS: f32 = 4.0;
const BLAST_CORE: f32 = 1.5;
/// Grenades can hurt you, as in Halo. They never take HP below 1 directly;
/// the shield and the two-hit rule decide the rest.
const SELF_DAMAGE: bool = true;
/// Oldest grenade is removed if more than this many are live.
const MAX_LIVE_GRENADES: usize = 8;
/// How long the HUD shows a blast flash.
pub const BLAST_SHOW_SECS: f32 = 0.6;

// ---- Shared state ----

#[derive(Clone, Copy)]
pub enum Attack {
    /// One shot from a gun (all of its pellets). `alt` is the charged barrel (Plasma Pistol).
    Shot { weapon: usize, alt: bool, error_deg: f32 },
    /// B: a Halo melee bash.
    Melee,
    /// An energy sword swing. The value is a weapon index.
    Sword(usize),
    /// A thrown grenade. true = plasma, false = frag.
    Grenade(bool),
    /// Melee held at an enemy's critical spot: Reach's assassination (assassinate.rs).
    Assassinate,
}

static ENABLED: AtomicBool = AtomicBool::new(false);
static GRENADES_ENABLED: AtomicBool = AtomicBool::new(false);
/// Damage scale as f32 bits; 0 means "use the default".
static DAMAGE_SCALE_BITS: AtomicU32 = AtomicU32::new(0);
/// Per-kind damage multipliers as f32 bits; 0 means "use the default".
static GUN_MULT_BITS: AtomicU32 = AtomicU32::new(0);
static GRENADE_MULT_BITS: AtomicU32 = AtomicU32::new(0);
static MELEE_MULT_BITS: AtomicU32 = AtomicU32::new(0);
/// One flag per team number: true means hostile.
static HOSTILE: [AtomicBool; 256] = [const { AtomicBool::new(false) }; 256];
static QUEUE: Mutex<Vec<Attack>> = Mutex::new(Vec::new());
/// Sword hits that landed, for the sword's charge. Consumed by weapons.rs.
pub static SWORD_HITS: AtomicU32 = AtomicU32::new(0);
/// True while the reticle is over a hostile target in range (Halo's red reticle).
pub static RETICLE_RED: AtomicBool = AtomicBool::new(false);
/// The reticle is on a head with a weapon that can headshot (Halo's headshot reticle).
pub static RETICLE_HEAD: AtomicBool = AtomicBool::new(false);
/// Weapon the player is holding (index into WEAPONS), or u32::MAX for none.
static AIM_WEAPON: AtomicU32 = AtomicU32::new(u32::MAX);
static RNG: AtomicU32 = AtomicU32::new(0x9E37_79B9);

pub fn enable() {
    let mut teams: Vec<u8> = Vec::new();
    let mut source = "defaults";
    if let Ok(text) = std::fs::read_to_string(teams_path()) {
        teams = text
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter_map(|t| t.trim().parse::<u8>().ok())
            .collect();
        if teams.is_empty() {
            log("COMBAT: teams file has no valid numbers; using defaults.");
        } else {
            source = "halomod_teams.txt";
        }
    }
    if teams.is_empty() {
        teams = DEFAULT_HOSTILE_TEAMS.to_vec();
    }
    for t in &teams {
        HOSTILE[*t as usize].store(true, Ordering::Relaxed);
    }
    let mut scale_source = "default";
    if let Ok(text) = std::fs::read_to_string(damage_path()) {
        let positive = |s: &str| s.trim().parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.0);
        let set = |bits: &AtomicU32, v: f32| bits.store(v.clamp(0.05, 20.0).to_bits(), Ordering::Relaxed);
        if let Some(v) = positive(&text) {
            set(&DAMAGE_SCALE_BITS, v);
        } else {
            for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
                match line.split_once('=').map(|(k, v)| (k.trim(), positive(v))) {
                    Some(("scale", Some(v))) => set(&DAMAGE_SCALE_BITS, v),
                    Some(("guns", Some(v))) => set(&GUN_MULT_BITS, v),
                    Some(("grenades", Some(v))) => set(&GRENADE_MULT_BITS, v),
                    Some(("melee", Some(v))) => set(&MELEE_MULT_BITS, v),
                    Some((k, Some(v))) if GAMES.contains(&k) => set(&GAME_MULT_BITS[GAMES.iter().position(|g| *g == k).unwrap_or(0)], v),
                    _ => log(&format!("COMBAT: damage file line ignored: {line}")),
                }
            }
        }
        scale_source = "halomod_damage.txt";
    }
    ENABLED.store(true, Ordering::Relaxed);
    log(&format!("COMBAT: hit detection enabled. Hostile teams ({source}): {teams:?}"));
    log(&format!(
        "COMBAT: damage scale {:.2}; guns x{:.2}, grenades x{:.2}, melee x{:.2} ({scale_source})",
        damage_scale(),
        multiplier(&GUN_MULT_BITS, DEFAULT_GUN_MULTIPLIER),
        multiplier(&GRENADE_MULT_BITS, DEFAULT_MULTIPLIER),
        multiplier(&MELEE_MULT_BITS, DEFAULT_MELEE_MULTIPLIER)
    ));
    log(&format!(
        "COMBAT: per game: {}",
        GAMES
            .iter()
            .enumerate()
            .map(|(i, g)| format!("{g} x{:.2}", multiplier(&GAME_MULT_BITS[i], DEFAULT_GAME_MULTIPLIERS[i])))
            .collect::<Vec<_>>()
            .join(", ")
    ));
}

/// Stage 15: real grenades and the bullet ID logger.
pub fn enable_grenades() {
    GRENADES_ENABLED.store(true, Ordering::Relaxed);
    log("COMBAT: grenades and bullet logger enabled.");
}

fn damage_scale() -> f32 {
    match DAMAGE_SCALE_BITS.load(Ordering::Relaxed) {
        0 => DEFAULT_DAMAGE_SCALE,
        bits => f32::from_bits(bits),
    }
}

fn multiplier(bits: &AtomicU32, default: f32) -> f32 {
    match bits.load(Ordering::Relaxed) {
        0 => default,
        b => f32::from_bits(b),
    }
}

/// Damage scale for anything fired from a gun.
fn gun_scale() -> f32 {
    damage_scale() * multiplier(&GUN_MULT_BITS, DEFAULT_GUN_MULTIPLIER)
}
fn grenade_scale() -> f32 {
    damage_scale() * multiplier(&GRENADE_MULT_BITS, DEFAULT_MULTIPLIER)
}
fn melee_scale() -> f32 {
    damage_scale() * multiplier(&MELEE_MULT_BITS, DEFAULT_MELEE_MULTIPLIER)
}

fn is_hostile(team: u8) -> bool {
    HOSTILE[team as usize].load(Ordering::Relaxed)
}

/// An enemy by its team alone (invaders.rs).
pub(crate) fn hostile_team(team: u8) -> bool {
    is_hostile(team) && !FRIENDLY_TEAMS.contains(&team)
}

/// Teams never treated as enemies by their team alone: friendly NPCs seen in play (0) and spirit
/// summons (47: the game's [Spirit Summon] NpcParam rows, per the Sunless field note).
const FRIENDLY_TEAMS: [u8; 2] = [0, 47];

/// Characters that hit Chief: enemies whatever their team.
static ATTACKERS: Mutex<Vec<FieldInsHandle>> = Mutex::new(Vec::new());
/// (npc id, team) pairs already logged as hostile by being a boss or an attacker.
static LEARNED: Mutex<Vec<(i32, u8)>> = Mutex::new(Vec::new());

/// A character by handle: the world's character sets, else the player set and the by-distance
/// list. Invaders and phantoms (players to the game) aren't reached by chr_ins_by_handle: blows from
/// an invader came through as "npc 0", and the invader wasn't a target at all (user, 2026-11-08:
/// "invaders still cannot be damaged"; even point-blank melee "hit nothing").
/// A character's position by handle (the attacker of a blow), if it is loaded.
pub fn chr_pos(h: &FieldInsHandle) -> Option<V3> {
    let wcm = unsafe { WorldChrMan::instance() }.ok()?;
    let p = &find_chr(wcm, h)?.modules.physics.position;
    Some([p.0, p.1, p.2])
}

pub(crate) fn find_chr<'a>(wcm: &'a WorldChrMan, h: &FieldInsHandle) -> Option<&'a ChrIns> {
    if h.is_empty() {
        return None;
    }
    wcm.chr_ins_by_handle(h)
        .or_else(|| wcm.player_chr_set.characters().find(|p| p.chr_ins.field_ins_handle == *h).map(|p| &p.chr_ins))
        .or_else(|| wcm.chr_inses_by_distance.iter().map(|e| unsafe { e.chr_ins.as_ref() }).find(|c| c.field_ins_handle == *h))
}

/// Remembers who last hit the player.
fn note_attacker() {
    let Ok(player) = (unsafe { PlayerIns::local_player() }) else { return };
    let h = player.chr_ins.last_hit_by;
    if h == player.chr_ins.field_ins_handle {
        return;
    }
    if let Ok(mut a) = ATTACKERS.try_lock() {
        if !a.contains(&h) {
            if a.len() >= 64 {
                a.remove(0);
            }
            a.push(h);
            // Who it is, once (the invader hunt: what kind of character struck).
            if !h.is_empty() {
                let found = unsafe { WorldChrMan::instance() }.ok().and_then(|w| find_chr(w, &h).map(|c| (c.chr_type, c.npc_id, c.team_type)));
                log(&format!(
                    "COMBAT: hit by {h}: {}",
                    found.map_or("no character the mod can find".to_string(), |(t, n, team)| format!("type {t:?}, npc {n}, team {team}"))
                ));
            }
        }
    }
}

/// The characters with a boss health bar.
fn boss_handles() -> Vec<FieldInsHandle> {
    match unsafe { CSFeManImp::instance() } {
        Ok(fe) => fe.frontend_values.boss_list_tag_data.iter().map(|t| t.field_ins_handle).collect(),
        Err(_) => Vec::new(),
    }
}

/// How dangerous a character is, for how hard its blows land on Chief (lib.rs) and what an
/// assassination needs and does (assassinate.rs).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Threat {
    Regular,
    /// Big enemies (golems, giants, dragons) and field bosses without a boss bar up.
    MiniBoss,
    /// A boss with its health bar up.
    Boss,
}

/// Taller than this, or this much HP, is a mini boss.
const MINI_BOSS_HEIGHT: f32 = 2.6;
const MINI_BOSS_HP: i32 = 2500;

/// A character's npc id and threat class.
pub fn threat_of(handle: &FieldInsHandle) -> Option<(i32, Threat)> {
    let wcm = unsafe { WorldChrMan::instance() }.ok()?;
    let c = find_chr(wcm, handle)?;
    let p = &c.modules.physics;
    let height = p.hit_height.max(p.chr_hit_height);
    let t = if boss_handles().contains(handle) {
        Threat::Boss
    } else if (height.is_finite() && height > MINI_BOSS_HEIGHT) || c.modules.data.max_hp >= MINI_BOSS_HP {
        Threat::MiniBoss
    } else {
        Threat::Regular
    };
    Some((c.npc_id, t))
}

/// Who struck when the game's attacker handle doesn't lead to a character (2026-11-08: every blow
/// from a Limgrave soldier came through with none, so none was scaled): a boss's blow while a boss
/// bar is up, else a regular enemy's.
pub fn threat_unknown() -> (i32, Threat) {
    if boss_handles().is_empty() { (0, Threat::Regular) } else { (0, Threat::Boss) }
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Called from the input thread when a weapon fires or swings.
pub fn queue(attack: Attack) {
    if !enabled() {
        return;
    }
    if let Ok(mut q) = QUEUE.lock() {
        if q.len() < 64 {
            q.push(attack);
        }
    }
}

/// Which weapon the player is holding, for the red reticle. None in menus.
pub fn set_aim_weapon(weapon: Option<usize>) {
    AIM_WEAPON.store(weapon.map_or(u32::MAX, |w| w as u32), Ordering::Relaxed);
}

// ---- Small vector helpers ----

pub type V3 = [f32; 3];

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn scale(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn length(a: V3) -> f32 {
    dot(a, a).sqrt()
}
fn normalize(a: V3) -> Option<V3> {
    let l = length(a);
    if l > 1e-5 && l.is_finite() {
        Some(scale(a, 1.0 / l))
    } else {
        None
    }
}

/// xorshift32, game thread only. Returns 0.0..1.0.
pub(crate) fn rand01() -> f32 {
    // Seeded from the clock on first use: a fixed seed replayed the same drops every launch.
    static SEEDED: std::sync::Once = std::sync::Once::new();
    SEEDED.call_once(|| {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
        let seed = (t ^ (t >> 32)) as u32 ^ 0x9E37_79B9;
        RNG.store(if seed == 0 { 0x9E37_79B9 } else { seed }, Ordering::Relaxed);
    });
    let mut x = RNG.load(Ordering::Relaxed);
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    RNG.store(x, Ordering::Relaxed);
    (x >> 8) as f32 / (1u32 << 24) as f32
}

/// A random direction inside a cone around `dir`.
fn spread(dir: V3, cone_deg: f32) -> V3 {
    if cone_deg <= 0.0 {
        return dir;
    }
    let right = normalize(cross(dir, [0.0, 1.0, 0.0])).unwrap_or([1.0, 0.0, 0.0]);
    let up = cross(right, dir);
    let r = (cone_deg.to_radians() * rand01().sqrt()).tan();
    let theta = std::f32::consts::TAU * rand01();
    let offset = add(scale(right, r * theta.cos()), scale(up, r * theta.sin()));
    normalize(add(dir, offset)).unwrap_or(dir)
}

// ---- The player's view ----

struct View {
    eye: V3,
    dir: V3,
    player: FieldInsHandle,
}

fn view() -> Option<View> {
    let player = unsafe { PlayerIns::local_player() }.ok()?;
    // Aim from the camera drawn last frame (ours, or First Person Souls'), so shots leave from
    // exactly where the reticle is.
    {
        if let Some(c) = CAMERA.try_lock().ok().and_then(|g| *g) {
            // Third person (a Halo 3 turret): from Chief's head toward what the reticle covers.
            if let Some(head) = crate::thirdperson::head() {
                let d = aim_dir(&c);
                let far = 300.0;
                let target = cast(add(c.eye, scale(d, RAY_START)), scale(d, far)).unwrap_or(add(c.eye, scale(d, far)));
                return Some(View {
                    eye: head,
                    dir: normalize(sub(target, head)).unwrap_or(d),
                    player: player.chr_ins.field_ins_handle,
                });
            }
            return Some(View {
                eye: c.eye,
                dir: aim_dir(&c),
                player: player.chr_ins.field_ins_handle,
            });
        }
    }
    let p = &player.chr_ins.modules.physics.position;
    let cam = unsafe { CSCamera::instance() }.ok()?;
    let c = &cam.pers_cam_1;
    let m = &c.matrix;
    // Rows 0..2 of the camera matrix: right, up, the direction the camera looks.
    let snap = CamSnap {
        eye: [p.0, p.1 + crate::EYE_HEIGHT, p.2],
        feet: [p.0, p.1, p.2],
        near: c.near_plane,
        far: c.far_plane,
        right: normalize([m.0.0, m.0.1, m.0.2])?,
        up: normalize([m.1.0, m.1.1, m.1.2])?,
        fwd: normalize([m.2.0, m.2.1, m.2.2])?,
        fov: c.fov,
    };
    Some(View {
        eye: snap.eye,
        dir: aim_dir(&snap),
        player: player.chr_ins.field_ins_handle,
    })
}

/// Halo 2's reticle sits below the screen centre: the engine projects a point one unit ahead and
/// "Crosshair Location" (matg Player Control, 0.165) units down (halo2.exe 0x223969). Returns that
/// offset in normalised screen units (1.0 = the bottom edge), using the unzoomed field of view so
/// the reticle and scope stay put while zoomed.
pub fn crosshair_ndc(cam: &CamSnap) -> f32 {
    let drop = crosshair_drop();
    if drop <= 0.0 {
        return 0.0;
    }
    let zoom = crate::weapons::zoom_factor().max(1.0);
    let t = ((cam.fov * 0.5).tan() * zoom).max(1e-3);
    (drop / t).clamp(0.0, 0.9)
}

/// How far below the view line every gun's reticle sits: one spot for all of them (user,
/// 2026-11-07: "i dont want the crosshair to move with different weapons but keep them in the same
/// position"). Halo 2's globals Crosshair Location (0.165: about 89 px under the centre at 1080p
/// with a 90 degree view), the mod's main game; `crosshair=center` in halomod_hud.txt puts it at
/// the screen centre. Each game had used its own: CE and Reach at the centre, Halo 3 / ODST 124 px
/// down (Bungie's shots), Halo 2 89 px, so the reticle jumped when switching between games' guns.
/// Scopes and the aim follow the same spot.
fn crosshair_drop() -> f32 {
    static CENTER: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let center = *CENTER.get_or_init(|| {
        std::fs::read_to_string(crate::paths::settings("hud")).unwrap_or_default().lines().any(|l| {
            l.split_once('=').is_some_and(|(k, v)| k.trim() == "crosshair" && matches!(v.trim(), "center" | "centre"))
        })
    });
    if center {
        return 0.0;
    }
    crate::h2data::movement().map_or(0.165, |m| m.crosshair_location.1)
}

/// The direction through the reticle.
fn aim_dir(cam: &CamSnap) -> V3 {
    let k = crosshair_ndc(cam) * (cam.fov * 0.5).tan();
    normalize(sub(cam.fwd, scale(cam.up, k))).unwrap_or(cam.fwd)
}

/// Casts a ray through world geometry from `from` along `delta` (the full
/// travel, not a unit vector). Returns where it hit, if anywhere.
pub(crate) fn cast(from: V3, delta: V3) -> Option<V3> {
    let player = unsafe { PlayerIns::local_player() }.ok()?;
    let havok = unsafe { CSHavokMan::instance() }.ok()?;
    let origin = HavokPosition(from[0], from[1], from[2], 0.0);
    let d = PositionDelta(delta[0], delta[1], delta[2]);
    havok
        .phys_world
        .cast_ray(RAY_FILTER, &origin, d, player)
        .map(|h| [h.0, h.1, h.2])
}

/// The ground under a point: the first surface below it, looking from 1.5 m above down to 40 m below.
pub(crate) fn ground_below(p: V3) -> Option<V3> {
    cast([p[0], p[1] + 1.5, p[2]], [0.0, -41.5, 0.0])
}

/// Like `cast`, with a chosen collision filter (the movement controller).
pub(crate) fn cast_filtered(filter: u32, from: V3, delta: V3) -> Option<V3> {
    let player = unsafe { PlayerIns::local_player() }.ok()?;
    let havok = unsafe { CSHavokMan::instance() }.ok()?;
    let origin = HavokPosition(from[0], from[1], from[2], 0.0);
    let d = PositionDelta(delta[0], delta[1], delta[2]);
    havok.phys_world.cast_ray(filter, &origin, d, player).map(|h| [h.0, h.1, h.2])
}

/// Distance along `dir` to the first thing the game's collision stops the ray on, or `range`, and
/// that point.
fn wall_hit(eye: V3, dir: V3, range: f32) -> (f32, Option<V3>) {
    let start = add(eye, scale(dir, RAY_START));
    let reach = (range - RAY_START).max(0.1);
    match cast(start, scale(dir, reach)) {
        Some(hit) => ((RAY_START + length(sub(hit, start))).min(range), Some(hit)),
        None => (range, None),
    }
}

// ---- Characters ----

struct Body {
    ptr: NonNull<ChrIns>,
    handle: FieldInsHandle,
    feet: V3,
    radius: f32,
    /// Up to the top of the model's box when it has one (a rider on a horse stands far above the
    /// physics capsule's height).
    height: f32,
    /// The physics capsule's own height (the body's core: where the finishing engine hit aims).
    phys_height: f32,
    /// The model's world box (min, max), trimmed at the sides (`BOX_TRIM`), when the game has a
    /// sane one: the whole animated character, horse and rider, tail and wings.
    bounds: Option<(V3, V3)>,
    hostile: bool,
    npc_id: i32,
    team: u8,
    /// Invaders and phantoms: their PlayerIns (their HP also lives in its PlayerGameData).
    player: Option<NonNull<PlayerIns>>,
}

/// Share of the model box's width left off each side for hits (its corners are mostly air).
const BOX_TRIM: f32 = 0.12;
/// A collision-ray hit this close to a character counts as hitting it: the game's own collision
/// stopped the shot at that character's body (2026-10-25: a Shotgun blast at an invader 2 m away
/// logged "hit a wall at 2.4 m", and most shots at the Draconic Tree Sentinel hit "walls" right
/// at the boss).
const ON_BODY_MARGIN: f32 = 0.45;

/// The model's bounding box in world space (CSChrModelIns -> CSFD4ModelItem -> its location
/// exporter's AABB), if the pointers are set and the box is sane around the character's feet.
fn model_bounds(chr: &ChrIns, feet: V3) -> Option<(V3, V3)> {
    use eldenring::cs::{CSFD4LocationGxModelMatricesAndAabbExporter, CSFD4ModelItem, CSModelIns};
    use std::mem::offset_of;
    let ok = |p: usize| p >= 0x10000 && p < 0x7FFF_FFFF_FFFF && p % 8 == 0;
    let (min, max) = unsafe {
        let model = *(std::ptr::addr_of!(chr.chr_model_ins) as *const usize);
        if !ok(model) {
            return None;
        }
        let item = *((model + offset_of!(CSModelIns, model_item)) as *const usize);
        if !ok(item) {
            return None;
        }
        let exporter = *((item + offset_of!(CSFD4ModelItem, location_aabb_exporter)) as *const usize);
        if !ok(exporter) {
            return None;
        }
        let f = (exporter + offset_of!(CSFD4LocationGxModelMatricesAndAabbExporter, aabb)) as *const f32;
        ([*f, *f.add(1), *f.add(2)], [*f.add(4), *f.add(5), *f.add(6)])
    };
    // Giants (the Fire Giant, ~25 m tall; user, 2026-11-06: "fix the fire giant not taking damage")
    // have boxes far past a man's and a root that needn't sit inside them: up to 150 m, the feet
    // within a quarter of the box's size of it.
    let sane = (0..3).all(|k| min[k].is_finite() && max[k].is_finite() && (0.1..=150.0).contains(&(max[k] - min[k])))
        && {
            let slack = |k: usize| 1.5f32.max(0.25 * (max[k] - min[k]));
            feet[0] >= min[0] - slack(0)
                && feet[0] <= max[0] + slack(0)
                && feet[2] >= min[2] - slack(2)
                && feet[2] <= max[2] + slack(2)
                && feet[1] >= min[1] - slack(1).max(3.0)
                && feet[1] <= max[1] + 1.0
        };
    sane.then_some((min, max))
}

/// The part of a model box that can be the character's body: within a reach of its physics capsule
/// (radius `r`, height `h` from `feet`). The box covers every bone the model has, and some reach
/// far past the body: Malenia's is 14.8 x 14.8 m (her folded Scarlet Aeonia flower; user,
/// 2026-11-11: "malenias hitbox seems to be enormous. i shot her with a rocket and the rocket
/// exploded pretty much in my face"), soldiers' 8-12 m tall. Riders, giants and dragons keep theirs
/// (their physics capsules are big too).
fn body_box((mut lo, mut hi): (V3, V3), feet: V3, r: f32, h: f32) -> Option<(V3, V3)> {
    let side = (3.0 * r).max(0.6 * h).max(1.2);
    // Malenia (physics 2.4 m): up to 3 m, so aiming at 65% of it is her chest, not over her head.
    let up = (1.25 * h).max(h + 0.6).max(3.0 * r).max(2.2);
    for k in [0, 2] {
        lo[k] = lo[k].max(feet[k] - side);
        hi[k] = hi[k].min(feet[k] + side);
    }
    hi[1] = hi[1].min(feet[1] + up);
    (0..3).all(|k| hi[k] - lo[k] > 0.1).then_some((lo, hi))
}

/// Halo 4's Autosentry firing once from `from` (abilities.rs; game thread): the nearest hostile it can
/// see within `range` m takes one Halo 4 Assault Rifle round x `share`, with the gun's tracer.
/// Returns where it aimed.
pub fn sentry_fire(from: V3, range: f32, share: f32) -> Option<V3> {
    let wi = weapons::defs().iter().position(|w| w.key == "h4_assault_rifle")?;
    let w = weapons::def(wi);
    let imp = w.barrel.impact().or_else(|| w.barrel.proj.as_ref().and_then(|p| p.det.as_ref()))?;
    let player = unsafe { PlayerIns::local_player() }.ok()?;
    let all = bodies(from, player.chr_ins.field_ins_handle);
    {
        static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
        if let Ok(mut l) = LAST.try_lock() {
            if l.is_none_or(|t| t.elapsed().as_secs_f32() > 1.0) {
                *l = Some(std::time::Instant::now());
                for b in all.iter().filter(|b| b.hostile) {
                    let d = length(sub(body_mid(b), from));
                    if d <= range * 2.0 {
                        log(&format!("SENTRY: {} at {d:.1} m, {}", describe(b), if d > range { "out of range" } else if blocked_toward(from, body_mid(b), b) { "blocked" } else { "clear" }));
                    }
                }
            }
        }
    }
    let (b, d) = all
        .iter()
        .filter(|b| b.hostile)
        .map(|b| (b, length(sub(body_mid(b), from))))
        .filter(|(b, d)| *d <= range && !blocked_toward(from, body_mid(b), b))
        .min_by(|a, b| a.1.total_cmp(&b.1))?;
    let at = body_mid(b);
    let amount = Weapon::mod_damage(imp) * gun_scale() * game_mult(w) * share;
    hurt(b, amount, "Autosentry", "", d);
    npc_tracer(wi, from, at);
    Some(at)
}

/// Hostile characters within `range` m of the eye: feet, radius, height (Promethean Vision,
/// abilities.rs). Game thread.
pub fn hostile_spots(range: f32) -> Vec<(V3, f32, f32)> {
    let Some(cam) = camera_snap() else { return Vec::new() };
    let Ok(player) = (unsafe { PlayerIns::local_player() }) else { return Vec::new() };
    bodies(cam.eye, player.chr_ins.field_ins_handle)
        .into_iter()
        .filter(|b| {
            let d = [b.feet[0] - cam.eye[0], b.feet[1] - cam.eye[1], b.feet[2] - cam.eye[2]];
            b.hostile && (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() <= range
        })
        .map(|b| (b.feet, b.radius, b.height))
        .collect()
}

/// Hostile characters within `range` of `at`: handle and chest point (the Hologram decoy provokes them).
pub fn hostiles_near(at: V3, range: f32) -> Vec<(FieldInsHandle, V3)> {
    let Some(cam) = camera_snap() else { return Vec::new() };
    let Ok(player) = (unsafe { PlayerIns::local_player() }) else { return Vec::new() };
    bodies(cam.eye, player.chr_ins.field_ins_handle)
        .into_iter()
        .filter(|b| {
            let d = [b.feet[0] - at[0], b.feet[1] - at[1], b.feet[2] - at[2]];
            b.hostile && b.player.is_none() && (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() <= range
        })
        .map(|b| (b.handle, [b.feet[0], b.feet[1] + b.phys_height * 0.6, b.feet[2]]))
        .collect()
}

/// Every living NPC near the player, except the player and Torrent.
fn bodies(eye: V3, player: FieldInsHandle) -> Vec<Body> {
    let mut out = Vec::new();
    let Ok(wcm) = (unsafe { WorldChrMan::instance() }) else {
        return out;
    };
    let bosses = boss_handles();
    let attackers = ATTACKERS.try_lock().map(|a| a.clone()).unwrap_or_default();
    // The by-distance list, plus bosses on a health bar that aren't in it: a far-off boss
    // (Rennala's second phase, out in the moon arena) couldn't be hit at all (user, 2026-10-24).
    let mut candidates: Vec<std::ptr::NonNull<eldenring::cs::ChrIns>> = wcm.chr_inses_by_distance.iter().map(|e| e.chr_ins).collect();
    // Whoever hit Chief, wherever the game keeps them (an invader in no list the mod scanned).
    for h in attackers.iter() {
        if let Some(chr) = find_chr(wcm, h) {
            let p = std::ptr::NonNull::from(chr);
            if !candidates.contains(&p) {
                candidates.push(p);
            }
        }
    }
    for h in bosses.iter().filter(|h| !h.is_empty()) {
        if let Some(chr) = wcm.chr_ins_by_handle(h) {
            let p = std::ptr::NonNull::from(chr);
            if !candidates.contains(&p) {
                candidates.push(p);
            }
        }
    }
    // Every other character set within range (each logged once): Bloody Finger Okina was in none of
    // the lists above and took no damage from anything (user, 2026-11-08: "bloody finger okina took
    // no damage"). The world's 196 map sets, plus the summon / ghost / debug sets.
    {
        static EXTRA_SEEN: Mutex<Vec<FieldInsHandle>> = Mutex::new(Vec::new());
        let mut sets: Vec<(String, std::ptr::NonNull<ChrIns>)> = Vec::new();
        for (i, set) in wcm.chr_sets.iter().enumerate() {
            if let Some(set) = set.as_ref() {
                for c in set.characters() {
                    sets.push((format!("map set {i}"), std::ptr::NonNull::from(&*c)));
                }
            }
        }
        for c in wcm.summon_buddy_chr_set.characters() {
            sets.push(("summon set".into(), std::ptr::NonNull::from(&*c)));
        }
        for c in wcm.debug_chr_set.characters() {
            sets.push(("debug set".into(), std::ptr::NonNull::from(&*c)));
        }
        for (set, ptr) in sets {
            if candidates.contains(&ptr) {
                continue;
            }
            let c = unsafe { ptr.as_ref() };
            let pp = &c.modules.physics.position;
            let d = length(sub([pp.0, pp.1, pp.2], eye));
            if d > MAX_RANGE {
                continue;
            }
            if let Ok(mut seen) = EXTRA_SEEN.try_lock() {
                if !seen.contains(&c.field_ins_handle) && seen.len() < 256 {
                    seen.push(c.field_ins_handle);
                    log(&format!(
                        "COMBAT: in no list the mod scanned before ({set}): {} type {:?}, npc {}, team {}, hp {}/{}, {:.1} m away",
                        c.field_ins_handle, c.chr_type, c.npc_id, c.team_type, c.modules.data.hp, c.modules.data.max_hp, d
                    ));
                }
            }
            candidates.push(ptr);
        }
    }
    // Invaders and phantoms (red and white NPC phantoms, Bloody Fingers, Recusants) are players to
    // the game: they live in the player set, not the by-distance list, so they couldn't be hit
    // (user, 2026-11-06: "I cannot damage red phantoms/invaders either").
    let mut players: Vec<(NonNull<ChrIns>, NonNull<PlayerIns>)> = Vec::new();
    for p in wcm.player_chr_set.characters() {
        let c = std::ptr::NonNull::from(&p.chr_ins);
        players.push((c, NonNull::from(p)));
        if !candidates.contains(&c) {
            candidates.push(c);
        }
    }
    // Talking to someone close (Melina, a merchant): the guns hold (talk_hold).
    let talking = crate::input::talk_mode();
    let mut hold_for: Option<(i32, u8)> = None;
    for chr_ptr in candidates {
        let chr = unsafe { chr_ptr.as_ref() };
        if talking && hold_for.is_none() && chr.field_ins_handle != player && chr.modules.data.hp > 0 && !is_torrent(chr.npc_id) {
            let p = &chr.modules.physics.position;
            let (dx, dy, dz) = (p.0 - eye[0], p.1 - (eye[1] - 1.6), p.2 - eye[2]);
            let near = (dx * dx + dz * dz).sqrt() < TALK_HOLD_RANGE && dy.abs() < 2.5;
            let melina = MELINA_NPC_IDS.contains(&chr.npc_id);
            let fighting = attackers.contains(&chr.field_ins_handle) || (is_hostile(chr.team_type) && !FRIENDLY_TEAMS.contains(&chr.team_type));
            let shown = chr.chr_flags1c5.enable_render() && chr.opacity_keyframes_multiplier >= 0.05;
            if near && (melina || (shown && !fighting && !crate::invaders::session_player(chr.field_ins_handle))) {
                hold_for = Some((chr.npc_id, chr.team_type));
            }
        }
        // Nobody unseen is hit: Melina stands invisible at graces (npc 1000, team 0), and a sword
        // swing at the air killed her (user, 2026-11-20: "i randomly started swinging and got a
        // betrayal.. what did i kill").
        if (!chr.chr_flags1c5.enable_render() || chr.opacity_keyframes_multiplier < 0.05) && !crate::invaders::hidden_by_mod(chr.field_ins_handle) {
            static UNSEEN: Mutex<Vec<FieldInsHandle>> = Mutex::new(Vec::new());
            if let Ok(mut u) = UNSEEN.try_lock() {
                if !u.contains(&chr.field_ins_handle) && u.len() < 128 {
                    u.push(chr.field_ins_handle);
                    log(&format!(
                        "COMBAT: npc {} (team {}) isn't drawn (render {}, opacity {:.2}): not a target",
                        chr.npc_id,
                        chr.team_type,
                        chr.chr_flags1c5.enable_render(),
                        chr.opacity_keyframes_multiplier
                    ));
                }
            }
            continue;
        }
        let player_ins = players.iter().find(|(c, _)| *c == chr_ptr).map(|(_, p)| *p);
        // A player-type character (invader, phantom) is alive while either its character or its
        // player data has HP (its HP lives in both).
        let player_hp = player_ins.map(|p| unsafe { p.as_ref().player_game_data.as_ref() }.current_hp as i64);
        let alive = chr.modules.data.hp > 0 || player_hp.is_some_and(|hp| hp > 0);
        let phys = &chr.modules.physics;
        let feet = [phys.position.0, phys.position.1, phys.position.2];
        if player_ins.is_some() && chr.field_ins_handle != player {
            static SEEN: Mutex<Vec<FieldInsHandle>> = Mutex::new(Vec::new());
            if let Ok(mut seen) = SEEN.try_lock() {
                if !seen.contains(&chr.field_ins_handle) && seen.len() < 64 {
                    seen.push(chr.field_ins_handle);
                    log(&format!(
                        "COMBAT: player-type character {}: type {:?}, npc {}, team {}, hp {}/{} (player data {}), {:.1} m away",
                        chr.field_ins_handle,
                        chr.chr_type,
                        chr.npc_id,
                        chr.team_type,
                        chr.modules.data.hp,
                        chr.modules.data.max_hp,
                        player_hp.map_or("?".into(), |h| h.to_string()),
                        length(sub(feet, eye))
                    ));
                }
            }
        }
        // Every character but the player, Torrent, Melina and ghosts (bosses aren't typed as plain
        // NPCs). Another player who is the host of the world is typed Local in your game: a target
        // when they're a rival (an invasion, pvp.rs).
        let rival = crate::invaders::rival_steam_id(chr.field_ins_handle).is_some();
        if chr.field_ins_handle == player
            || (matches!(chr.chr_type, ChrType::Local | ChrType::BloodstainGhost | ChrType::BonfireGhost | ChrType::MessageGhost) && !rival)
            || is_torrent(chr.npc_id)
            || MELINA_NPC_IDS.contains(&chr.npc_id)
            || !alive
        {
            continue;
        }
        if length(sub(feet, eye)) > MAX_RANGE {
            continue;
        }
        // Past the usual sizes (giants, colossal dragons) the capsule is clamped, not reset to a
        // man's: a 1.8 m capsule at a giant's feet left the rest of him a wall.
        let mut radius = phys.hit_radius.max(phys.chr_hit_radius);
        radius = if radius.is_finite() && radius >= 0.05 { radius.min(15.0) } else { 0.5 };
        let mut height = phys.hit_height.max(phys.chr_hit_height);
        height = if height.is_finite() && height >= 0.2 { height.min(60.0) } else { 1.8 };
        let phys_height = height;
        let raw_bounds = model_bounds(chr, feet).map(|(min, max)| {
            let (tx, tz) = ((max[0] - min[0]) * BOX_TRIM, (max[2] - min[2]) * BOX_TRIM);
            ([min[0] + tx, min[1], min[2] + tz], [max[0] - tx, max[1], max[2] - tz])
        });
        let bounds = raw_bounds.and_then(|b| body_box(b, feet, radius, height));
        if let (Some((lo, hi)), Some((clo, chi))) = (raw_bounds, bounds) {
            let size = |lo: V3, hi: V3| format!("{:.1} x {:.1} x {:.1} m", hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]);
            if (0..3).any(|k| (hi[k] - lo[k]) - (chi[k] - clo[k]) > 0.5) {
                static CLAMPED: Mutex<Vec<i32>> = Mutex::new(Vec::new());
                if let Ok(mut c) = CLAMPED.try_lock() {
                    if !c.contains(&chr.npc_id) && c.len() < 128 {
                        c.push(chr.npc_id);
                        log(&format!(
                            "COMBAT: npc {}'s model box ({}) reaches far past its body (physics r {radius:.1} h {height:.1}): hits use {}",
                            chr.npc_id,
                            size(lo, hi),
                            size(clo, chi)
                        ));
                    }
                }
            }
        }
        if let Some((_, max)) = bounds {
            height = height.max((max[1] - feet[1]).min(40.0));
        }
        // Player-type characters (invaders: human c0000, no model box) report a small capsule
        // (0.4 x 1.5 m): at least a man's, or shots at them "hit a wall" beside it (user,
        // 2026-11-07: "invaders still cannot be damaged").
        // Human NPCs built like players (NPC invaders such as Bloody Finger Okina, phantoms,
        // merchants) report a token capsule (0.1 x 0.3 m) and no model box: shots passed beside it
        // and stopped on its collision as "a wall" (user, 2026-11-08: "the invader still is not
        // taking damage").
        let token = radius < 0.3 && height < 1.0;
        if (player_ins.is_some() || token) && bounds.is_none() {
            radius = radius.max(0.5);
            height = height.max(1.8);
        }
        // Giants' sizes, once each (what the hit tests work with).
        if height > 8.0 || bounds.is_some_and(|(lo, hi)| (0..3).any(|k| hi[k] - lo[k] > 12.0)) {
            static BIG: Mutex<Vec<i32>> = Mutex::new(Vec::new());
            if let Ok(mut big) = BIG.try_lock() {
                if !big.contains(&chr.npc_id) && big.len() < 64 {
                    big.push(chr.npc_id);
                    log(&format!(
                        "COMBAT: big npc {} (team {}): capsule r {:.1} h {:.1} (physics r {:.1}/{:.1}, h {:.1}/{:.1}), box {}",
                        chr.npc_id,
                        chr.team_type,
                        radius,
                        height,
                        phys.hit_radius,
                        phys.chr_hit_radius,
                        phys.hit_height,
                        phys.chr_hit_height,
                        bounds.map_or("none".to_string(), |(lo, hi)| format!("{:.1} x {:.1} x {:.1} m", hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]))
                    ));
                }
            }
        }
        out.push(Body {
            ptr: chr_ptr,
            handle: chr.field_ins_handle,
            feet,
            radius,
            height,
            phys_height: if bounds.is_none() { height } else { phys_height },
            bounds,
            // Another player: hostile exactly when they're a rival (pvp.rs), whatever the game says
            // (a partner phantom is no enemy, an invaded host is).
            hostile: if crate::invaders::session_player(chr.field_ins_handle) {
                rival
            } else {
                let team = chr.team_type;
                let boss = bosses.contains(&chr.field_ins_handle);
                let attacker = attackers.contains(&chr.field_ins_handle);
                // Red phantoms are enemies whatever their team number.
                let invader = matches!(
                    chr.chr_type,
                    ChrType::BloodyFinger | ChrType::FesteringBloodyFinger | ChrType::Recusant | ChrType::BloodyFingerNpc | ChrType::RecusantNpc | ChrType::Duelist
                );
                let by_team = (is_hostile(team) && !FRIENDLY_TEAMS.contains(&team)) || invader;
                if (boss || attacker) && !by_team {
                    if let Ok(mut l) = LEARNED.try_lock() {
                        if !l.contains(&(chr.npc_id, team)) && l.len() < 256 {
                            l.push((chr.npc_id, team));
                            log(&format!(
                                "COMBAT: npc {} (team {team}, type {:?}) is an enemy ({})",
                                chr.npc_id,
                                chr.chr_type,
                                if boss { "boss health bar" } else { "it hit you" }
                            ));
                        }
                    }
                }
                by_team || boss || attacker
            },
            npc_id: chr.npc_id,
            team: chr.team_type,
            player: player_ins,
        });
    }
    log_bodies(wcm.chr_inses_by_distance.len(), &out, eye);
    out
}

/// Every 10 s: what the character list holds (checks the WorldChrMan layout after game updates).
fn log_bodies(listed: usize, bodies: &[Body], eye: V3) {
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let Ok(mut last) = LAST.try_lock() else { return };
    if last.is_some_and(|t| t.elapsed().as_secs() < 10) {
        return;
    }
    *last = Some(std::time::Instant::now());
    let hostile = bodies.iter().filter(|b| b.hostile).count();
    let nearest = bodies
        .iter()
        .map(|b| (length(sub(b.feet, eye)), b))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(d, b)| {
            let size = match b.bounds {
                Some((lo, hi)) => format!("box {:.1} x {:.1} x {:.1} m", hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]),
                None => "no model box".to_string(),
            };
            format!("; nearest: {} at {d:.1} m (radius {:.2}, height {:.2}, {size})", describe(b), b.radius, b.height)
        })
        .unwrap_or_default();
    let boxed = bodies.iter().filter(|b| b.bounds.is_some()).count();
    log(&format!(
        "COMBAT: {listed} characters listed, {} alive in range ({hostile} hostile, {boxed} with a model box){nearest}",
        bodies.len()
    ));
}

/// Where a ray first meets a character, if it does.
struct RayHit {
    /// Distance along the ray to the character's surface.
    entry: f32,
    /// 0.0 at the feet, 1.0 at the top of the head.
    height_frac: f32,
}

/// Ray from `o` along unit `d` (length `len`) against a character: its upright capsule, or its
/// model box, whichever the ray enters first.
fn ray_vs_body(o: V3, d: V3, len: f32, b: &Body) -> Option<RayHit> {
    let w0 = sub(o, b.feet);
    let dy = d[1];
    let denom = 1.0 - dy * dy;
    let dw = dot(d, w0);
    // Closest points between the ray and the body's vertical axis.
    let mut s = if denom > 1e-6 {
        (w0[1] - dy * dw) / denom
    } else {
        0.0
    };
    s = s.clamp(0.0, b.height);
    let mut t = (-(dw - s * dy)).clamp(0.0, len);
    s = (o[1] + d[1] * t - b.feet[1]).clamp(0.0, b.height);
    t = (-(dw - s * dy)).clamp(0.0, len);
    let p = add(o, scale(d, t));
    let q = [b.feet[0], b.feet[1] + s, b.feet[2]];
    let dist = length(sub(p, q));
    let back = (b.radius * b.radius - dist * dist).max(0.0).sqrt();
    let capsule = (dist <= b.radius).then(|| RayHit {
        entry: (t - back).max(0.0),
        height_frac: s / b.height,
    });
    let boxed = b.bounds.and_then(|bx| ray_vs_box(o, d, len, bx)).map(|entry| RayHit {
        entry,
        height_frac: ((o[1] + d[1] * entry - b.feet[1]) / b.height).clamp(0.0, 1.0),
    });
    match (capsule, boxed) {
        (Some(c), Some(x)) => Some(if x.entry < c.entry { x } else { c }),
        (c, x) => c.or(x),
    }
}

/// Ray from `o` along unit `d` (length `len`) against a box: distance to where it enters.
fn ray_vs_box(o: V3, d: V3, len: f32, (lo, hi): (V3, V3)) -> Option<f32> {
    let (mut t0, mut t1) = (0.0f32, len);
    for k in 0..3 {
        if d[k].abs() < 1e-8 {
            if o[k] < lo[k] || o[k] > hi[k] {
                return None;
            }
            continue;
        }
        let (a, b) = ((lo[k] - o[k]) / d[k], (hi[k] - o[k]) / d[k]);
        t0 = t0.max(a.min(b));
        t1 = t1.min(a.max(b));
        if t0 > t1 {
            return None;
        }
    }
    Some(t0)
}

/// Whether a point where the collision ray stopped is on a character: inside its box (a little
/// grown), or by its capsule.
fn on_body(p: V3, b: &Body) -> Option<f32> {
    if let Some((lo, hi)) = b.bounds {
        // A big body's collision stands off its trimmed box further (a giant's arm, a dragon's wing).
        let size = (0..3).map(|k| hi[k] - lo[k]).fold(0.0f32, f32::max);
        let m = (ON_BODY_MARGIN * 0.5).max(0.06 * size);
        if (0..3).all(|k| p[k] >= lo[k] - m && p[k] <= hi[k] + m) {
            return Some(length(sub([p[0], 0.0, p[2]], [b.feet[0], 0.0, b.feet[2]])));
        }
    }
    let flat = length(sub([p[0], 0.0, p[2]], [b.feet[0], 0.0, b.feet[2]]));
    let y = p[1] - b.feet[1];
    (flat <= b.radius + ON_BODY_MARGIN && y >= -0.3 && y <= b.height + 0.3).then_some(flat)
}

/// The character a collision hit landed on, if any (the one whose axis is nearest).
fn body_at(p: V3, bodies: &[Body]) -> Option<usize> {
    bodies
        .iter()
        .enumerate()
        .filter_map(|(i, b)| on_body(p, b).map(|d| (i, d)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// The first character along a ray, stopped by walls. A wall that is really a character's body
/// (the game's collision stopped the ray on it) is a hit on that character.
fn trace(eye: V3, dir: V3, range: f32, bodies: &[Body]) -> (Option<(usize, RayHit)>, f32) {
    let (wall, wall_at) = wall_hit(eye, dir, range);
    let mut best: Option<(usize, RayHit)> = None;
    for (i, b) in bodies.iter().enumerate() {
        if let Some(h) = ray_vs_body(eye, dir, range, b) {
            if h.entry > wall + WALL_TOLERANCE || h.entry > range {
                continue;
            }
            if best.as_ref().map_or(true, |(_, bh)| h.entry < bh.entry) {
                best = Some((i, h));
            }
        }
    }
    if best.is_none() {
        if let Some(i) = wall_at.and_then(|p| body_at(p, bodies)) {
            let b = &bodies[i];
            let y = eye[1] + dir[1] * wall - b.feet[1];
            best = Some((i, RayHit { entry: wall, height_frac: (y / b.height).clamp(0.0, 1.0) }));
        }
    }
    (best, wall)
}

/// The closest character in front of the player within reach (melee and sword).
fn melee_target(view: &View, reach: f32, cone_deg: f32, bodies: &[Body]) -> Option<(usize, f32)> {
    let cos_limit = cone_deg.to_radians().cos();
    let mut best: Option<(usize, f32)> = None;
    for (i, b) in bodies.iter().enumerate() {
        // Nearest point on the body's axis to the player's eyes.
        let y = (view.eye[1] - b.feet[1]).clamp(0.0, b.height);
        let to = sub([b.feet[0], b.feet[1] + y, b.feet[2]], view.eye);
        let dist = length(to);
        let surface = dist_to_body(view.eye, b);
        if surface > reach {
            continue;
        }
        let Some(n) = normalize(to) else {
            best = Some((i, 0.0));
            continue;
        };
        // Close up, the body fills more of the view, so widen the cone.
        let widen = if dist > 1e-3 { (reach_radius(b) / dist).min(1.0).asin() } else { 0.0 };
        if dot(n, view.dir) < (cone_deg.to_radians() + widen).cos().min(cos_limit) {
            continue;
        }
        if best.map_or(true, |(_, d)| surface < d) {
            best = Some((i, surface));
        }
    }
    best
}

/// Test hook: the "aggrotest" settings file lands one engine dagger hit (aggro.rs) on the nearest
/// hostile within 40 m and logs its HP then and a second later (deletes the file). Hostiles only:
/// tests must never anger the user's friendly NPCs.
fn aggro_test(view: &View, bodies: &[Body]) {
    static PENDING: Mutex<Option<(FieldInsHandle, i32, std::time::Instant)>> = Mutex::new(None);
    let Ok(mut pending) = PENDING.try_lock() else { return };
    if let Some((h, before, at)) = *pending {
        if at.elapsed().as_secs_f32() >= 1.0 {
            let now = bodies.iter().find(|b| b.handle == h).map(|b| unsafe { b.ptr.as_ref() }.modules.data.hp);
            log(&format!("AGGRO TEST: {h} hp {before} -> {now:?} a second after the engine hit"));
            *pending = None;
        }
        return;
    }
    let file = crate::paths::settings("aggrotest");
    if !std::path::Path::new(&file).exists() {
        return;
    }
    let _ = std::fs::remove_file(&file);
    let target = bodies
        .iter()
        .filter(|b| b.hostile)
        .map(|b| (length(sub(body_mid(b), view.eye)), b))
        .filter(|(d, _)| *d < 40.0)
        .min_by(|a, b| a.0.total_cmp(&b.0));
    match target {
        Some((d, b)) => {
            let hp = unsafe { b.ptr.as_ref() }.modules.data.hp;
            log(&format!("AGGRO TEST: engine hit on {} {} at {d:.1} m (hp {hp})", describe(b), b.handle));
            crate::aggro::hit(b.handle, body_mid(b));
            *pending = Some((b.handle, hp, std::time::Instant::now()));
        }
        None => log("AGGRO TEST: no hostile within 40 m"),
    }
}

/// Test hook (settings file "pfxtest": `<projectile> [speed m/s] [seconds]`): that projectile's
/// flight visuals crossing the view 6 m ahead, left to right, so contrails and light volumes can
/// be seen from the side in game (your own shots fly away from you, seen end-on).
fn pfx_test(view: &View) {
    static ACTIVE: Mutex<Option<(u64, String, V3, V3, Instant, f32)>> = Mutex::new(None);
    let Ok(mut active) = ACTIVE.try_lock() else { return };
    let file = crate::paths::settings("pfxtest");
    if std::path::Path::new(&file).exists() {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let _ = std::fs::remove_file(&file);
        let mut words = text.split_whitespace();
        let proj = words.next().unwrap_or("").to_string();
        let speed = words.next().and_then(|w| w.parse::<f32>().ok()).unwrap_or(15.0);
        let secs = words.next().and_then(|w| w.parse::<f32>().ok()).unwrap_or(1.5);
        let flat = normalize([view.dir[0], 0.0, view.dir[2]]).unwrap_or([0.0, 0.0, 1.0]);
        let right = [flat[2], 0.0, -flat[0]];
        let right = if crate::combat::camera_snap().is_some_and(|c| dot(c.right, right) < 0.0) { scale(right, -1.0) } else { right };
        let start = add(add(view.eye, scale(flat, 6.0)), scale(right, -speed * secs * 0.5));
        let id = crate::trails::new_id();
        log(&format!("PFXTEST: {proj} at {speed} m/s for {secs} s ({})", if crate::viewmodel::has_projectile_visuals(&proj) { "has visuals" } else { "NO visuals" }));
        *active = Some((id, proj, start, scale(right, speed), Instant::now(), secs));
    }
    if let Some((id, proj, start, vel, t0, secs)) = active.clone() {
        let t = t0.elapsed().as_secs_f32();
        let pos = add(start, scale(vel, t));
        if t >= secs {
            crate::trails::end(id, Some(pos));
            *active = None;
        } else {
            crate::trails::bolt_scaled(id, &proj, pos, vel, 1.0);
        }
    }
}

/// Test hook: the "aimtest" settings file ("boss", or a range in metres, then seconds; e.g. "40 5")
/// holds the reticle on the boss or the nearest visible hostile for that long (look::aim_at), so a
/// scripted trigger pull (testinput) shoots at it. Deletes the file.
/// aimtest "at": a world point the reticle is held on, since when, for how long.
static AIM_POINT: Mutex<Option<(V3, Instant, f32)>> = Mutex::new(None);

fn aim_test(view: &View, bodies: &[Body]) {
    static ACTIVE: Mutex<Option<(FieldInsHandle, Instant, f32)>> = Mutex::new(None);
    let Ok(mut active) = ACTIVE.try_lock() else { return };
    let file = crate::paths::settings("aimtest");
    if std::path::Path::new(&file).exists() {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let _ = std::fs::remove_file(&file);
        let mut words = text.split_whitespace();
        let first = words.next().unwrap_or("40");
        // "at <x> <y> <z> [seconds]": a point in the world (a pot to shoot at).
        if first == "at" {
            let v: Vec<f32> = words.filter_map(|w| w.parse::<f32>().ok()).collect();
            if v.len() >= 3 {
                let secs = v.get(3).copied().unwrap_or(5.0);
                log(&format!("AIM TEST: at ({:.2}, {:.2}, {:.2}) for {secs:.1} s", v[0], v[1], v[2]));
                if let Ok(mut p) = AIM_POINT.lock() {
                    *p = Some(([v[0], v[1], v[2]], Instant::now(), secs));
                }
            }
            return;
        }
        let secs = words.next().and_then(|w| w.parse::<f32>().ok()).unwrap_or(5.0);
        let bosses = boss_handles();
        let range = first.parse::<f32>().unwrap_or(200.0);
        // "npc:<id>": that character whoever it is (a boss before its fight starts), seen or not.
        let npc = first.strip_prefix("npc:").and_then(|n| n.parse::<i32>().ok());
        if let Some(id) = npc {
            for b in bodies.iter().filter(|b| b.npc_id == id) {
                let to = sub(b.feet, view.eye);
                log(&format!(
                    "AIM TEST: {} at {:.1} m, bearing {:.0} deg, {:.1} m up, hp {}",
                    describe(b),
                    length(to),
                    to[0].atan2(to[2]).to_degrees(),
                    to[1],
                    unsafe { b.ptr.as_ref() }.modules.data.hp
                ));
            }
        }
        let target = bodies
            .iter()
            .filter(|b| match npc {
                Some(id) => b.npc_id == id,
                None if first == "boss" => bosses.contains(&b.handle),
                None => b.hostile,
            })
            .map(|b| (length(sub(aim_point(b), view.eye)), b))
            .filter(|(d, b)| npc.is_some() || (*d <= range && !blocked_toward(view.eye, aim_point(b), b)))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        match target {
            Some((d, b)) => {
                let size = b.bounds.map_or("no model box".to_string(), |(lo, hi)| {
                    format!("box {:.1} x {:.1} x {:.1} m", hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2])
                });
                log(&format!(
                    "AIM TEST: on {} at {d:.1} m for {secs:.1} s (radius {:.2}, height {:.2}, {size})",
                    describe(b),
                    b.radius,
                    b.height
                ));
                *active = Some((b.handle, Instant::now(), secs));
            }
            None => log(&format!("AIM TEST: no {} in view within {range:.0} m", if first == "boss" { "boss" } else { "hostile" })),
        }
    }
    if let Ok(mut pt) = AIM_POINT.try_lock() {
        if let Some((at, since, secs)) = *pt {
            if since.elapsed().as_secs_f32() < secs {
                if let (Some(dir), Some(cam)) = (normalize(sub(at, view.eye)), camera_snap()) {
                    let offset = (crosshair_ndc(&cam) * (cam.fov * 0.5).tan()).atan();
                    crate::look::aim_at(dir, offset);
                }
            } else {
                *pt = None;
            }
        }
    }
    let Some((h, since, secs)) = *active else { return };
    let body = bodies.iter().find(|b| b.handle == h);
    match body {
        Some(b) if since.elapsed().as_secs_f32() < secs => {
            if let (Some(dir), Some(cam)) = (normalize(sub(aim_point(b), view.eye)), camera_snap()) {
                let offset = (crosshair_ndc(&cam) * (cam.fov * 0.5).tan()).atan();
                crate::look::aim_at(dir, offset);
            }
        }
        _ => {
            log("AIM TEST: done");
            *active = None;
        }
    }
}

/// Elden Ring's own "can't die yet" on a character, and which kind. A boss's first phase is held at
/// the end of its health so its script can play the change to the next phase; the mod's damage wrote
/// HP straight to 0 past that, so Malenia, Maliketh and Rykard died in their first phase (user's
/// playtester, 2026-11-10). Checked: the animation's immortality flag (TAE action 96), a special
/// effect with "no dead", and the character's own debug flags (data module +0x19B, bit 0 "no dead";
/// bit 1 is "no damage").
fn cant_die(chr: &ChrIns) -> Option<String> {
    if chr.modules.action_flag.action_modifiers_flags.set_immortality() {
        return Some("immortal (animation)".to_string());
    }
    let dbg = unsafe { *((&*chr.modules.data as *const eldenring::cs::CSChrDataModule as *const u8).add(0x19B)) };
    if dbg & 1 != 0 {
        return Some(format!("no-dead flag ({dbg:#04x})"));
    }
    let no_dead: Vec<i32> = chr
        .special_effect
        .entries()
        .filter(|e| e.param_data.is_some_and(|p| unsafe { p.as_ref() }.no_dead()))
        .map(|e| e.param_id)
        .collect();
    if !no_dead.is_empty() {
        return Some(format!("no-death effect {no_dead:?}"));
    }
    None
}

/// DIAG (bosses, 2026-11-10): per big character, the last "can't die" state logged and the HP
/// share bucket, so its phase change can be followed in the log.
static BOSS_DIAG: Mutex<Vec<(FieldInsHandle, String, i32)>> = Mutex::new(Vec::new());

fn boss_diag(body: &Body, chr: &ChrIns, hp: i32, max: i32, reason: &Option<String>) {
    let key = body.handle;
    let dbg = unsafe { *((&*chr.modules.data as *const eldenring::cs::CSChrDataModule as *const u8).add(0x19B)) };
    let effects: Vec<i32> = chr.special_effect.entries().map(|e| e.param_id).take(12).collect();
    let state = format!(
        "can't die: {}; debug flags {dbg:#04x}; invincible {}; effects {effects:?}",
        reason.as_deref().unwrap_or("no"),
        chr.chr_flags1c5.is_invincible()
    );
    let share = if max > 0 { hp * 100 / max } else { 0 };
    let bucket = match share {
        0..=1 => 0,
        2..=5 => 1,
        6..=10 => 2,
        11..=25 => 3,
        26..=50 => 4,
        _ => 5,
    };
    let Ok(mut v) = BOSS_DIAG.lock() else { return };
    let entry = v.iter_mut().find(|e| e.0 == key);
    let changed = match entry {
        Some(e) if e.1 == state && e.2 == bucket => false,
        Some(e) => {
            e.1 = state.clone();
            e.2 = bucket;
            true
        }
        None => {
            if v.len() > 32 {
                v.remove(0);
            }
            v.push((key, state.clone(), bucket));
            true
        }
    };
    if changed {
        log(&format!("BOSSDIAG: {} hp {hp}/{max} ({share}%): {state}", describe(body)));
    }
}

/// Removes HP from a character. Returns (new hp, max hp). Never past the game's own "can't die
/// yet": then it stops at 1 HP and the game's script takes it from there.
/// Set around a Gravity Hammer blow: the mod's damage stops at 1 HP and the blow's engine hit (the
/// game's blown-away reaction, aggro::fling) lands the last of it, so the body is thrown as it dies
/// (killed by the mod's damage first, it dropped where it stood).
static KEEP_ONE: AtomicBool = AtomicBool::new(false);
/// A boss held at its last HP this long, through this many hits, with the game's own hit never
/// landing, is finished by the mod's damage.
const FINISH_FALLBACK_SECS: f32 = 6.0;
const FINISH_FALLBACK_HITS: u32 = 8;

fn damage(body: &Body, amount: f32) -> (i32, i32) {
    let mut ptr = body.ptr;
    let chr = unsafe { ptr.as_mut() };
    let reason = cant_die(chr);
    let data = &mut chr.modules.data;
    let dmg = amount.round().max(1.0) as i32;
    let before = data.hp;
    // Another player: their game keeps their health. A partner takes nothing (no friendly fire); a
    // rival's hit goes to their mod in Halo points (pvp.rs), their shield lights up here.
    if crate::invaders::session_player(body.handle) {
        if before > 0 {
            if let Some(id) = crate::invaders::rival_steam_id(body.handle) {
                crate::medals::tag(body.handle, false);
                let points = amount / toughness(body) / (crate::h2data::HALO_TO_MOD_DAMAGE * gun_scale());
                crate::pvp::hit_player(id, body.handle, points);
            }
        }
        return (before.max(0), data.max_hp);
    }
    // Halo's medals: anyone but a friend, whoever finishes them; a friend's death is a betrayal
    // (medals.rs).
    let counts = body.hostile || !FRIENDLY_TEAMS.contains(&body.team);
    if before > 0 {
        crate::medals::tag(body.handle, !counts);
    }
    // Invaders fight as Spartans: Halo shield and body (invaders.rs), the hit in Halo points (a
    // gun's own; melee and blasts by the same measure). Its game HP is left alone until it dies.
    if before > 0 {
        let points = amount / toughness(body) / (crate::h2data::HALO_TO_MOD_DAMAGE * gun_scale());
        if let Some(dead) = crate::invaders::take_hit(body.handle, points) {
            if dead {
                data.hp = 0;
                if let Some(mut p) = body.player {
                    let mut g = unsafe { p.as_mut() }.player_game_data;
                    unsafe { g.as_mut() }.current_hp = 0;
                }
                crate::pickups::on_kill(body.feet, body.team);
                crate::medals::killed(body.handle);
            }
            return (data.hp.max(0), data.max_hp);
        }
    }
    // A later boss phase waiting for its bar (Rykard's body under the serpent's bar) keeps its HP:
    // the hit goes to the bar that is up (bossbar::waiting_phase).
    if before > 0 && crate::bossbar::waiting_phase(body.handle, data.max_hp) {
        let max = data.max_hp;
        crate::bossbar::forward(body.handle, max, dmg);
        return (before, max);
    }
    // Bosses (a bar up for it or around it) and anything the game holds alive end through the game's
    // own damage: the mod stops at 1 HP and an engine hit lands the last point.
    let boss = data.max_hp >= 3000 && crate::bossbar::in_fight(body.handle);
    let keep = KEEP_ONE.load(Ordering::Relaxed);
    let floor = if (reason.is_some() || boss || keep) && before > 0 { 1 } else { 0 };
    data.hp = (data.hp - dmg).max(floor);
    if floor == 1 && data.hp == 1 && before - dmg <= 0 && !keep {
        static FINISH_LOGGED: Mutex<Vec<FieldInsHandle>> = Mutex::new(Vec::new());
        if FINISH_LOGGED.lock().is_ok_and(|mut l| !l.contains(&body.handle) && {
            l.push(body.handle);
            true
        }) {
            log(&format!(
                "COMBAT: {} at its last HP ({}): the game's own hit finishes it",
                describe(body),
                reason.as_deref().unwrap_or("a boss")
            ));
        }
        // The finishing hit aims at the physics capsule's middle, then the model box's centre, then
        // the aim point, by turns: on Flying Dragon Agheel the capsule's middle was nowhere near his
        // body and it never landed (user, 2026-11-20: "agheel dragon would not die when he reached 0
        // hp").
        static TRIES: Mutex<Vec<(FieldInsHandle, u32, Instant)>> = Mutex::new(Vec::new());
        let (n, since) = TRIES.lock().map_or((0, Instant::now()), |mut t| {
            t.retain(|e| e.2.elapsed().as_secs_f32() < 120.0);
            match t.iter_mut().find(|e| e.0 == body.handle) {
                Some(e) => {
                    e.1 += 1;
                    (e.1, e.2)
                }
                None => {
                    t.push((body.handle, 0, Instant::now()));
                    (0, Instant::now())
                }
            }
        });
        let at = match (n % 3, body.bounds) {
            (1, Some((lo, hi))) => [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, (lo[2] + hi[2]) * 0.5],
            (2, _) => aim_point(body),
            _ => core_point(body),
        };
        crate::aggro::finish(body.handle, at, body.radius);
        // Still held after many hits over several seconds, with nothing of the game's holding it (no
        // "can't die", no phase waiting for its bar): the mod's own damage ends it.
        if reason.is_none() && n >= FINISH_FALLBACK_HITS && since.elapsed().as_secs_f32() > FINISH_FALLBACK_SECS {
            data.hp = 0;
            log(&format!(
                "COMBAT: {} stayed at its last HP for {:.0} s ({n} hits, the game's own hit never landed): finished by the mod",
                describe(body),
                since.elapsed().as_secs_f32()
            ));
        }
    }
    let (hp, max) = (data.hp, data.max_hp);
    if max >= 3000 {
        boss_diag(body, unsafe { body.ptr.as_ref() }, hp, max, &reason);
    }
    // A boss bar that is a pool of its own (the Fire Giant's, the Godskin Duo's) takes it too. A body
    // held at its last HP passes on the whole hit: Rykard's serpent sits at 1 HP all through his
    // second phase, and the shots landing on it reached his bar as 0 damage (user, 2026-11-11: "i
    // still cant tell how much damage in 2nd phase").
    let passed = if floor == 1 && hp <= 1 { dmg } else { before.max(0) - hp };
    crate::bossbar::forward(body.handle, max, passed);
    // An invader's HP is also its player data's (written back over the character's otherwise).
    if let Some(mut p) = body.player {
        let pl = unsafe { p.as_mut() };
        let mut g = pl.player_game_data;
        unsafe { g.as_mut() }.current_hp = hp.max(0) as u32;
    }
    if before > 0 && hp == 0 {
        crate::pickups::on_kill(body.feet, body.team);
        crate::medals::killed(body.handle);
    }
    (hp, max)
}

fn describe(b: &Body) -> String {
    format!("npc {} (team {})", b.npc_id, b.team)
}

// ---- Per-frame work (game thread) ----

pub fn tick() {
    if !enabled() {
        return;
    }
    let attacks = match QUEUE.try_lock() {
        Ok(mut q) => std::mem::take(&mut *q),
        Err(_) => Vec::new(),
    };
    let Some(view) = view() else {
        RETICLE_RED.store(false, Ordering::Relaxed);
        crate::pickups::clear_prompt();
        crate::look::tick((0.0, 0.0), false, None, &[], 0.0, 1.0);
        return;
    };
    note_attacker();
    crate::aggro::tick();
    let bodies = bodies(view.eye, view.player);
    track_staggers(&bodies);
    check_stances(&bodies);
    vehicle_hits(&bodies);
    finish_pending(&bodies);
    // Reach's assassinations: who's at a critical spot now, and the one under way.
    {
        let bosses = boss_handles();
        let cands: Vec<crate::assassinate::Candidate> = bodies
            .iter()
            .map(|b| crate::assassinate::Candidate {
                ptr: b.ptr,
                handle: b.handle,
                feet: b.feet,
                // Its body's reach: the model box's half-width when that's wider (golems, dragons).
                radius: reach_radius(b),
                height: b.height,
                hostile: b.hostile,
                boss: bosses.contains(&b.handle),
            })
            .collect();
        let feet = [view.eye[0], view.eye[1] - crate::EYE_HEIGHT, view.eye[2]];
        crate::assassinate::update(feet, view.dir, &cands);
        let target = crate::assassinate::tick(
            |h| bodies.iter().find(|b| b.handle == h).map(|b| b.ptr),
            |ptr, dmg, riposte| {
                if let Some(b) = bodies.iter().find(|b| b.ptr == ptr) {
                    let d = dist_to_body(view.eye, b);
                    hurt(b, dmg, if riposte { "Assassination (riposte)" } else { "Assassination" }, "", d);
                    crate::sound::play("assassination:hit", crate::sound::At::Head, 1.0);
                }
            },
        );
        // The view stays on the enemy meanwhile.
        if let (Some(t), Some(cam)) = (target, camera_snap()) {
            if let Some(dir) = normalize(sub([t[0], t[1] + 1.2, t[2]], view.eye)) {
                let offset = (crosshair_ndc(&cam) * (cam.fov * 0.5).tan()).atan();
                crate::look::aim_at(dir, offset);
            }
        }
    }
    look_tick(&view, &bodies);
    aggro_test(&view, &bodies);
    aim_test(&view, &bodies);
    pfx_test(&view);
    stance_test(&view, &bodies);
    parry_tick(&view, &bodies);

    // Halo's red reticle: a hostile under the reticle within the weapon's autoaim range.
    let aim = AIM_WEAPON.load(Ordering::Relaxed) as usize;
    let mut head = false;
    let red = if aim < weapons::defs().len() {
        let w = weapons::def(aim);
        if w.is_melee() {
            melee_target(&view, SWORD_LUNGE_RANGE, SWORD_CONE_DEG, &bodies).is_some_and(|(i, _)| bodies[i].hostile)
        } else {
            let range = if w.autoaim.1 > 1.0 { w.autoaim.1 } else { barrel_range(&w.barrel) };
            match trace(view.eye, view.dir, range, &bodies).0 {
                Some((i, h)) if bodies[i].hostile => {
                    head = w.barrel.impact().is_some_and(|d| d.headshot) && h.height_frac >= 1.0 - HEAD_FRACTION;
                    true
                }
                _ => false,
            }
        }
    } else {
        false
    };
    RETICLE_RED.store(red, Ordering::Relaxed);
    RETICLE_HEAD.store(head, Ordering::Relaxed);
    tracker_tick(&view, &bodies);

    let mut throws: Vec<bool> = Vec::new();
    let mut spawns: Vec<Spawn> = Vec::new();
    for attack in attacks {
        match attack {
            Attack::Grenade(plasma) => throws.push(plasma),
            Attack::Shot { weapon, alt, error_deg } => shoot(&view, weapon, alt, error_deg, &bodies, &mut spawns),
            // Test hook: the "parrytest" settings file makes the bash harmless (its parry frames
            // still open), so enemies live to swing at Chief.
            Attack::Melee if std::path::Path::new(&crate::paths::settings("parrytest")).exists() => {
                log("MELEE: harmless (parry test)");
            }
            Attack::Melee => {
                let k = if aim < weapons::defs().len() && weapons::def(aim).melee_damage > 0.0 {
                    weapons::def(aim).melee_damage / MELEE_TAG_BASE
                } else {
                    1.0
                };
                // With an enemy close in front the blow lands at the swing's strike, so a parry in
                // between can call it off (the melee was the parry).
                let near = NEAR_FRONT.try_lock().is_ok_and(|n| !n.is_empty());
                if near {
                    if let Ok(mut pb) = PENDING_BASH.lock() {
                        *pb = Some((std::time::Instant::now() + std::time::Duration::from_secs_f32(BASH_STRIKE_SECS), MELEE_DAMAGE * k));
                    }
                } else {
                    swing(&view, "Melee", MELEE_DAMAGE * k, MELEE_RANGE, MELEE_CONE_DEG, &bodies, false)
                }
            }
            Attack::Assassinate => {
                let k = if aim < weapons::defs().len() && weapons::def(aim).melee_damage > 0.0 {
                    weapons::def(aim).melee_damage / MELEE_TAG_BASE
                } else {
                    1.0
                };
                if !crate::assassinate::start(MELEE_DAMAGE * k * melee_scale()) {
                    // Nobody at a critical spot any more: an ordinary bash, with its animation.
                    crate::viewmodel::event(crate::viewmodel::Ev::Melee);
                    swing(&view, "Melee", MELEE_DAMAGE * k, MELEE_RANGE, MELEE_CONE_DEG, &bodies, false)
                }
            }
            Attack::Sword(w) if weapons::def(w).key.contains("hammer") => hammer_swing(&view, &bodies, w),
            Attack::Sword(_) => sword_swing(&view, &bodies),
        }
    }
    lunge_tick(&view, &bodies);
    airstrike_tick(&bodies);

    bolts_tick(&view, &bodies, &spawns);
    if GRENADES_ENABLED.load(Ordering::Relaxed) {
        grenades_tick(&view, &bodies, &throws);
        log_new_bullets(view.eye);
    } else if !throws.is_empty() {
        log("GRENADE: thrown, but real grenades need stage 15");
    }

    let feet = [view.eye[0], view.eye[1] - crate::EYE_HEIGHT, view.eye[2]];
    crate::pickups::tick(view.eye, view.dir, feet);
}

/// Halo 2's look (look.rs) with the held weapon's magnetism: the hostiles it can stick to.
fn look_tick(view: &View, bodies: &[Body]) {
    let aim = AIM_WEAPON.load(Ordering::Relaxed) as usize;
    let (cone, range) = if aim < weapons::defs().len() { weapons::def(aim).magnetism } else { (0.0, 0.0) };
    let wide = (cone * 1.5).to_radians().cos();
    let targets: Vec<crate::look::Target> = bodies
        .iter()
        .filter(|b| b.hostile)
        .filter_map(|b| {
            let mid = aim_point(b);
            let d = sub(mid, view.eye);
            let dist = length(d);
            if dist > range || dist < 0.5 {
                return None;
            }
            let dir = normalize(d)?;
            (dot(dir, view.dir) >= wide && !blocked_toward(view.eye, mid, b)).then_some(crate::look::Target { id: b.ptr.as_ptr() as u64, dir, dist })
        })
        .collect();
    let gameplay = crate::input::in_gameplay() && crate::input::masking();
    crate::look::tick(crate::input::right_stick(), gameplay, Some(view.dir), &targets, cone, weapons::zoom_factor());
}

/// Halo 2's autoaim: the direction to the hostile nearest the aim inside the weapon's autoaim cone
/// and range, at the point of its body closest to where you aim (so aiming at the head keeps the
/// headshot). Off with the look's aim_assist=0.
fn autoaim_dir(view: &View, w: &Weapon, bodies: &[Body]) -> Option<V3> {
    let (angle, range) = w.autoaim;
    if !crate::look::settings().aim_assist || angle <= 0.0 || range <= 0.0 {
        return None;
    }
    let cos_max = angle.to_radians().cos();
    let mut best: Option<(f32, V3)> = None;
    for b in bodies.iter().filter(|b| b.hostile) {
        // Closest point of the body's upright axis to the aim ray.
        let lo = [b.feet[0], b.feet[1] + b.height * 0.1, b.feet[2]];
        let hi = [b.feet[0], b.feet[1] + b.height * 0.95, b.feet[2]];
        let axis = sub(hi, lo);
        let w0 = sub(lo, view.eye);
        let (a, bb, c, d, e) = (dot(axis, axis), dot(axis, view.dir), 1.0, dot(axis, w0), dot(view.dir, w0));
        let den = a * c - bb * bb;
        let s = if den.abs() < 1e-6 { 0.0 } else { ((bb * e - c * d) / den).clamp(0.0, 1.0) };
        let p = add(lo, scale(axis, s));
        let to = sub(p, view.eye);
        let dist = length(to);
        if dist > range || dist < 0.5 {
            continue;
        }
        let Some(dir) = normalize(to) else { continue };
        let cos = dot(dir, view.dir);
        if cos < cos_max || blocked_toward(view.eye, p, b) {
            continue;
        }
        if best.is_none_or(|(bc, _)| cos > bc) {
            best = Some((cos, dir));
        }
    }
    best.map(|(_, d)| d)
}

/// Where the aim assist aims on a character: chest height.
fn aim_point(b: &Body) -> V3 {
    [b.feet[0], b.feet[1] + b.height * 0.65, b.feet[2]]
}

/// The middle of the character's physics capsule: what an engine bullet surely hits. At 65% of a
/// box's height the finishing hit flew over Malenia's head (user, 2026-11-11: "malenia sometimes
/// doesnt die when hit on 1hp in second phase").
fn core_point(b: &Body) -> V3 {
    [b.feet[0], b.feet[1] + b.phys_height.clamp(0.4, 12.0) * 0.55, b.feet[2]]
}

/// How far a hitscan barrel's shots do damage.
fn barrel_range(b: &Barrel) -> f32 {
    b.proj
        .as_ref()
        .map_or(100.0, |p| {
            if p.reach > 0.0 {
                p.reach
            } else if p.air_damage_range.1 > 0.0 {
                p.air_damage_range.1
            } else {
                p.range
            }
        })
        .clamp(1.0, MAX_RANGE)
}

/// Halo's "damage scales based on distance" (Shotgun): full damage up to the first air-damage
/// distance, falling to the damage lower bound at the second.
fn distance_scale(p: Option<&Proj>, d: &Damage, dist: f32) -> f32 {
    let Some(p) = p else { return 1.0 };
    if p.flags & PROJ_DISTANCE_SCALES == 0 || d.upper <= 0.0 {
        return 1.0;
    }
    let (a, b) = p.air_damage_range;
    let low = (d.lower / d.upper).clamp(0.0, 1.0);
    if dist <= a {
        1.0
    } else if dist >= b || b <= a {
        low
    } else {
        1.0 + (low - 1.0) * (dist - a) / (b - a)
    }
}

/// A hitscan shot's contrail: a visual-only projectile from near the gun to where the shot ended.
fn tracer_visual(view: &View, proj: &str, dir: V3, dist: f32, speed: f32) {
    if dist < TRACER_FORWARD + 0.5 || !crate::viewmodel::has_projectile_visuals(proj) {
        return;
    }
    let to = add(view.eye, scale(dir, dist));
    let mut from = add(view.eye, scale(dir, TRACER_FORWARD));
    if let Some(cam) = camera_snap() {
        from = add(from, add(scale(cam.right, TRACER_RIGHT), scale(cam.up, -TRACER_DOWN)));
        // From the barrel you see: along the camera ray through the gun's muzzle on screen (a
        // beam from just ahead of the eye was a short dash at the crosshair: user, 2026-10-31,
        // the Spartan Lasers had "no red laser").
        if let Some(m) = crate::viewmodel::carry_muzzle() {
            // A carried turret: from its barrel.
            from = add(view.eye, m);
        } else if let Some((ndc, aspect)) = crate::viewmodel::muzzle_ndc() {
            let t = (cam.fov * 0.5).tan();
            let ray = add(cam.fwd, add(scale(cam.right, ndc[0] * t * aspect), scale(cam.up, ndc[1] * t)));
            if let Some(r) = normalize(ray) {
                from = add(view.eye, scale(r, TRACER_MUZZLE));
            }
        }
    }
    crate::trails::tracer(proj, from, to, speed.max(30.0));
    // The co-op partners see it too (net.rs).
    crate::net::shot(proj, from, to, speed.max(30.0));
}

/// An invader's shot (invaders.rs): its gun's contrail from `from` to `to`, drawn as Chief's own
/// shots with that gun are.
pub(crate) fn npc_tracer(wi: usize, from: V3, to: V3) {
    let b = &weapons::def(wi).barrel;
    let Some(p) = b.proj.as_ref() else { return };
    let proj = fx_proj(wi, false, look_for(p, false));
    if proj.is_empty() || !crate::viewmodel::has_projectile_visuals(proj) {
        return;
    }
    crate::trails::tracer(proj, from, to, p.speed.0.max(30.0));
}

/// One round of a gun fired at Chief from `dist` m (invaders.rs): Halo points per pellet, and how
/// fast it flies (m/s; None for an instant shot).
pub(crate) fn npc_round(wi: usize, dist: f32) -> Option<(f32, Option<f32>)> {
    let b = &weapons::def(wi).barrel;
    let imp = b.impact().or_else(|| b.proj.as_ref().and_then(|p| p.det.as_ref()))?;
    let points = imp.amount() * distance_scale(b.proj.as_ref(), imp, dist);
    let speed = if b.hitscan() { None } else { b.proj.as_ref().map(|p| p.speed.0.max(10.0)) };
    Some((points, speed))
}

fn shoot(view: &View, wi: usize, alt: bool, error_deg: f32, bodies: &[Body], spawns: &mut Vec<Spawn>) {
    let w = weapons::def(wi);
    let b = if alt { w.alt.as_ref().unwrap_or(&w.barrel) } else { &w.barrel };
    // Halo's autoaim: inside the weapon's autoaim cone and range the shot goes at the target.
    let aim = autoaim_dir(view, w, bodies).unwrap_or(view.dir);
    // Reach's Target Locator: the charged shot marks a spot for an airstrike.
    if b.proj.as_ref().is_some_and(|p| p.name.contains("airstrike")) {
        call_airstrike(view, aim, bodies);
        return;
    }
    if !b.hitscan() {
        for _ in 0..b.pellets.max(1) {
            spawns.push(Spawn { weapon: wi, alt, dir: spread(aim, error_deg) });
        }
        return;
    }
    // Halo 3's Spartan Laser beam deals its damage as "detonation" damage where it lands: an instant
    // shot with only that counts it as the hit.
    let Some(imp) = b.impact().or_else(|| b.proj.as_ref().and_then(|p| p.det.as_ref())) else {
        // No damage: only its tracer (the Spartan Laser's red aiming laser while it charges).
        if let Some(p) = b.proj.as_ref() {
            let dir = spread(aim, error_deg);
            let (hit, wall) = trace(view.eye, dir, barrel_range(b), bodies);
            let end = hit.as_ref().map_or(wall, |(_, h)| h.entry.min(wall)).min(barrel_range(b));
            tracer_visual(view, fx_proj(wi, alt, look_for(p, alt)), dir, end, p.speed.0);
        }
        return;
    };
    let range = barrel_range(b);
    // Damage per body index from this one shot (shotgun pellets add up).
    let mut dealt: Vec<(usize, f32, bool, f32)> = Vec::new();
    let mut wall_seen = range;
    for _ in 0..b.pellets.max(1) {
        let dir = spread(aim, error_deg);
        let (hit, wall) = trace(view.eye, dir, range, bodies);
        wall_seen = wall_seen.min(wall);
        // Into the world: what the game breaks with a hit (pots, barrels) breaks, sent along the
        // whole shot from just in front of Chief (aggro::shot_world) when no one is hit first.
        if hit.as_ref().map_or(true, |(_, h)| h.entry > wall) {
            crate::aggro::shot_world(add(view.eye, scale(dir, 0.6)), dir);
        }
        if let Some(p) = b.proj.as_ref() {
            let end = hit.as_ref().map_or(wall, |(_, h)| h.entry.min(wall)).min(range);
            tracer_visual(view, fx_proj(wi, alt, look_for(p, alt)), dir, end, p.speed.0);
        }
        let Some((i, h)) = hit else { continue };
        let head = imp.headshot && h.height_frac >= 1.0 - HEAD_FRACTION;
        let mult = if head { HEADSHOT_MULT } else { 1.0 };
        let amount = Weapon::mod_damage(imp) * gun_scale() * game_mult(w) * distance_scale(b.proj.as_ref(), imp, h.entry) * mult;
        match dealt.iter_mut().find(|e| e.0 == i) {
            Some(e) => {
                e.1 += amount;
                e.2 |= head;
            }
            None => dealt.push((i, amount, head, h.entry)),
        }
    }

    if dealt.is_empty() {
        if wall_seen < range {
            log(&format!("SHOT: {} missed (hit a wall at {:.1} m)", w.name, wall_seen));
        } else {
            log(&format!("SHOT: {} missed", w.name));
        }
        return;
    }
    for (i, amount, head, dist) in dealt {
        hurt(&bodies[i], amount, &w.name, if head { " [HEAD]" } else { "" }, dist);
    }
}

/// Damages one character and logs it. Everyone can be hurt (user, 2026-10-24: "make it to where
/// you can damage anything and everything"); `hostile` only steers aim assist and homing.
/// Hits on tough characters land harder: a Halo gun's damage is a flat amount of Elden Ring HP,
/// so late-game enemies (1500+ HP) took dozens of Magnum shots and the Fire Giant (22898 HP) ~670
/// (user, 2026-11-07: "i still cannot damage fire giant"). Scaled so the reference shot (the Halo 2
/// Magnum's 34) kills in about this many hits, never below the flat damage: regular enemies 6,
/// mini bosses (golems, giants without a boss bar) 40, bosses 120. Early enemies are unchanged.
fn toughness(b: &Body) -> f32 {
    const REF_SHOT: f32 = 34.0;
    let max = unsafe { b.ptr.as_ref() }.modules.data.max_hp as f32;
    let shots = match threat_of(&b.handle).map(|t| t.1) {
        Some(Threat::Boss) => 120.0,
        Some(Threat::MiniBoss) => 40.0,
        _ => 6.0,
    };
    (max / (REF_SHOT * shots)).max(1.0)
}

/// The most of a boss's or big enemy's stance one hit may wear, as a share of its whole stance:
/// (melee, shot or blast). Once the breaks became real, one bash staggered any boss (user, 2026-11-21:
/// "its a bit too easy to break his stance": a bash wore ~112 of the Tree Sentinel's 80, and the HP
/// toughness multiplier made it ~4.5x that on Malenia). Bosses now take four bashes, mini bosses three;
/// regular enemies are unchanged (a bash still breaks a soldier).
const BOSS_STANCE_SHARE: (f32, f32) = (0.25, 0.05);
const MINI_STANCE_SHARE: (f32, f32) = (0.4, 0.08);

fn stance_cap(b: &Body, melee: bool) -> f32 {
    let max = unsafe { b.ptr.as_ref() }.modules.super_armor.sa_durability_max;
    let share = match threat_of(&b.handle).map(|t| t.1) {
        Some(Threat::Boss) => BOSS_STANCE_SHARE,
        Some(Threat::MiniBoss) => MINI_STANCE_SHARE,
        _ => return f32::INFINITY,
    };
    // A sliver over the share, so N hits of it take the stance all the way.
    max * if melee { share.0 } else { share.1 } * 1.001
}

fn hurt(b: &Body, amount: f32, what: &str, tag: &str, dist: f32) {
    if amount < 0.5 {
        return;
    }
    let amount = if what.starts_with("Assassination") { amount } else { amount * toughness(b) };
    if !what.starts_with("Assassination") && !crate::invaders::session_player(b.handle) {
        wear_stance(b, (amount * crate::assassinate::STANCE_PER_SHOT).min(stance_cap(b, false)));
    }
    let (hp, max) = damage(b, amount);
    if hp > 0 {
        crate::aggro::hit(b.handle, body_mid(b));
    }
    log(&format!(
        "SHOT: {} hit {} for {:.0}{} at {:.1} m -> hp {}/{}{}",
        what,
        describe(b),
        amount,
        tag,
        dist,
        hp,
        max,
        if hp == 0 { "  ** KILL **" } else { "" }
    ));
}

/// The sword lunge under way: who at, since when.
struct Lunge {
    target: FieldInsHandle,
    started: std::time::Instant,
}
static LUNGE: Mutex<Option<Lunge>> = Mutex::new(None);

/// Distance from the eyes to a body's surface (its axis at eye height, less its radius).
fn surface_distance(view: &View, b: &Body) -> f32 {
    dist_to_body(view.eye, b)
}

/// An energy sword swing (RT, or B with the sword out): a hostile in lunge range but out of reach
/// starts Halo 2's lunge (Halo movement dashes Chief at it, lunge_tick lands the blade); anything
/// else in reach is struck at once.
fn sword_swing(view: &View, bodies: &[Body]) {
    if let Ok(l) = LUNGE.try_lock() {
        if l.is_some() {
            return;
        }
    }
    match melee_target(view, SWORD_LUNGE_RANGE, SWORD_CONE_DEG, bodies) {
        Some((i, dist)) if bodies[i].hostile && dist > SWORD_STRIKE_REACH && crate::movement::driving() => {
            log(&format!("ENERGY SWORD: lunge at {} ({dist:.1} m)", describe(&bodies[i])));
            if let Ok(mut l) = LUNGE.try_lock() {
                *l = Some(Lunge { target: bodies[i].handle, started: std::time::Instant::now() });
            }
            crate::movement::set_lunge(Some(bodies[i].feet));
        }
        _ => swing(view, "Energy Sword", SWORD_DAMAGE * held_game_mult(), SWORD_RANGE, SWORD_CONE_DEG, bodies, true),
    }
}

/// Bombs due: (when, where).
static AIRSTRIKE: Mutex<Vec<(std::time::Instant, V3)>> = Mutex::new(Vec::new());
/// Halo 3 equipment (abilities.rs): Trip Mine blasts, Power Drainer pulses (centre, radius m, Elden
/// Ring damage each, name) and special effects put on the enemies around a point (centre, radius,
/// SpEffect id). Done on the next combat tick, which has the characters.
static MINES: Mutex<Vec<V3>> = Mutex::new(Vec::new());
static AREA_HURT: Mutex<Vec<(V3, f32, f32, &'static str)>> = Mutex::new(Vec::new());
static AREA_FX: Mutex<Vec<(V3, f32, i32)>> = Mutex::new(Vec::new());

/// A Trip Mine goes off at `p` (a rocket's blast, as the airstrike's bombs).
pub fn mine_explode(p: V3) {
    if let Ok(mut q) = MINES.lock() {
        q.push(p);
    }
}

/// Every hostile within `radius` m of `center` takes `amount` (Power Drainer).
pub fn area_hurt(center: V3, radius: f32, amount: f32, what: &'static str) {
    if let Ok(mut q) = AREA_HURT.lock() {
        q.push((center, radius, amount, what));
    }
}

/// Every hostile within `radius` m of `center` gets the special effect `id` (Flare: blinded).
pub fn area_speffect(center: V3, radius: f32, id: i32) {
    if let Ok(mut q) = AREA_FX.lock() {
        q.push((center, radius, id));
    }
}

/// Whether a hostile stands within `radius` m of `p` (Trip Mine trigger). Game thread.
pub fn hostile_within(p: V3, radius: f32) -> bool {
    let Ok(player) = (unsafe { PlayerIns::local_player() }) else { return false };
    bodies(p, player.chr_ins.field_ins_handle).iter().any(|b| b.hostile && length(sub(b.feet, p)) <= radius)
}

fn equipment_tick(bodies: &[Body]) {
    let mines: Vec<V3> = MINES.try_lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
    if !mines.is_empty() {
        let dmg = crate::h2data::weapon_index("rocket_launcher")
            .and_then(|w| weapons::def(w).barrel.proj.as_ref().and_then(|p| p.det.clone()))
            .unwrap_or(Damage { lower: 100.0, upper: 125.0, radius: (1.0, 5.0), headshot: false, category: "explosion".into(), accel: 0.0 });
        for p in mines {
            crate::fx::spawn("fx:det:rocket_launcher", p, [0.0, 1.0, 0.0]);
            crate::sound::play("weapon:rocket_launcher:detonate", crate::sound::At::World { pos: p, near: 5.0, far: 120.0 }, 1.0);
            blast(p, &dmg, "Trip Mine", None, bodies, 1.0);
        }
    }
    let hurts: Vec<_> = AREA_HURT.try_lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
    for (c, r, amount, what) in hurts {
        for b in bodies.iter().filter(|b| b.hostile) {
            let d = length(sub(body_mid(b), c));
            if d <= r {
                hurt(b, amount, what, "", d);
            }
        }
    }
    let fx: Vec<_> = AREA_FX.try_lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
    for (c, r, id) in fx {
        use eldenring::cs::ChrInsExt;
        let mut n = 0;
        for b in bodies.iter().filter(|b| b.hostile && length(sub(b.feet, c)) <= r) {
            unsafe { (*b.ptr.as_ptr()).apply_speffect(id, true) };
            n += 1;
        }
        if n > 0 {
            log(&format!("EQUIPMENT: special effect {id} on {n} enemies within {r:.0} m"));
        }
    }
}
/// The airstrike: seconds before the first bomb, between bombs, how many, how far they scatter (m).
const AIRSTRIKE_DELAY: f32 = 2.5;
const AIRSTRIKE_GAP: f32 = 0.3;
const AIRSTRIKE_BOMBS: usize = 6;
const AIRSTRIKE_SCATTER: f32 = 6.0;

/// Reach's Target Locator marks where the shot lands; a few seconds later a line of bombs walks
/// across it (user, 2026-10-30: the Target Locator "doesn't work").
fn call_airstrike(view: &View, aim: V3, bodies: &[Body]) {
    let (hit, wall) = trace(view.eye, aim, 600.0, bodies);
    let end = hit.as_ref().map_or(wall, |(_, h)| h.entry.min(wall));
    if end >= 599.0 {
        log("TARGET LOCATOR: nothing marked (no ground in range)");
        return;
    }
    let p = add(view.eye, scale(aim, end));
    let along = normalize([aim[0], 0.0, aim[2]]).unwrap_or([0.0, 0.0, 1.0]);
    let side = [-along[2], 0.0, along[0]];
    let now = std::time::Instant::now();
    if let Ok(mut q) = AIRSTRIKE.lock() {
        for i in 0..AIRSTRIKE_BOMBS {
            let t = i as f32 / (AIRSTRIKE_BOMBS - 1) as f32 - 0.5;
            let off = add(scale(side, t * AIRSTRIKE_SCATTER * 2.0), scale(along, (rand01() - 0.5) * AIRSTRIKE_SCATTER));
            let when = now + std::time::Duration::from_secs_f32(AIRSTRIKE_DELAY + i as f32 * AIRSTRIKE_GAP);
            q.push((when, add(p, off)));
        }
    }
    log(&format!("TARGET LOCATOR: airstrike called {end:.0} m away"));
}

fn airstrike_tick(bodies: &[Body]) {
    equipment_tick(bodies);
    let now = std::time::Instant::now();
    let due: Vec<V3> = match AIRSTRIKE.try_lock() {
        Ok(mut q) => {
            let (d, keep): (Vec<_>, Vec<_>) = q.drain(..).partition(|(t, _)| *t <= now);
            *q = keep;
            d.into_iter().map(|(_, p)| p).collect()
        }
        Err(_) => return,
    };
    if due.is_empty() {
        return;
    }
    // The bombs hit as hard as Halo 2's rocket.
    let dmg = crate::h2data::weapon_index("rocket_launcher")
        .and_then(|w| weapons::def(w).barrel.proj.as_ref().and_then(|p| p.det.clone()))
        .unwrap_or(Damage { lower: 100.0, upper: 125.0, radius: (1.0, 5.0), headshot: false, category: "explosion".into(), accel: 0.0 });
    for p in due {
        let g = ground_below([p[0], p[1] + 3.0, p[2]]).unwrap_or(p);
        crate::fx::spawn("fx:det:rocket_launcher", g, [0.0, 1.0, 0.0]);
        crate::sound::play("weapon:rocket_launcher:detonate", crate::sound::At::World { pos: g, near: 5.0, far: 120.0 }, 1.0);
        blast(g, &dmg, "Airstrike", None, bodies, 1.0);
    }
}

/// The Gravity Hammer's swing: a blow on the ground ahead that hits every hostile around it (and
/// whatever is right in front), not one target in a narrow cone like the sword (user, 2026-10-30:
/// hammer "RT only works with a red crosshair").
fn hammer_swing(view: &View, bodies: &[Body], w: usize) {
    let flat = normalize([view.dir[0], 0.0, view.dir[2]]).unwrap_or([0.0, 0.0, 1.0]);
    // Where the view meets the ground, within the hammer's reach: at Chief's feet when he looks down.
    let feet = unsafe { PlayerIns::local_player() }.ok().map(|p| {
        let q = &p.chr_ins.modules.physics.position;
        [q.0, q.1, q.2]
    });
    let ahead = match feet {
        Some(f) if view.dir[1] < -0.05 => {
            let h = (view.eye[1] - f[1]).max(0.5);
            let horiz = (view.dir[0] * view.dir[0] + view.dir[2] * view.dir[2]).sqrt();
            (h * horiz / -view.dir[1]).min(HAMMER_AHEAD)
        }
        _ => HAMMER_AHEAD,
    };
    let at = [view.eye[0] + flat[0] * ahead, view.eye[1] - 1.5, view.eye[2] + flat[2] * ahead];
    let ground = ground_below([at[0], at[1] + 1.0, at[2]]).unwrap_or(at);
    // The hammer's energy blast a little above the ground (it sank into it): Tartarus's hammer slam
    // from Halo 2 (distortion ripple, blast ring, electric arcs), as Halo 3's own impact effect.
    // The Brute Shot's grenade explosion stood in for it (user, 2026-11-07: "displays an explosion
    // ... its supposed to be a whoosh sound with a little energy blast"). And its own slam sound:
    // Halo 3's fp_gravity_hammer_impact, Reach's gravity_hammer_impact (sounds_<game>
    // "weapon:<key>:impact"); the swing's whoosh is in its melee animation.
    crate::fx::spawn("fx:hammer_impact", [ground[0], ground[1] + 0.3, ground[2]], [0.0, 1.0, 0.0]);
    crate::sound::play(&format!("weapon:{}:impact", weapons::def(w).key), crate::sound::At::World { pos: ground, near: 3.0, far: 60.0 }, 1.0);
    let front = melee_target(view, SWORD_RANGE, SWORD_CONE_DEG, bodies).map(|(i, _)| i);
    let mut hits = 0;
    for (i, b) in bodies.iter().enumerate() {
        let d = dist_to_body(ground, b);
        if (b.hostile && d <= HAMMER_RADIUS) || front == Some(i) {
            // Flung by the blow, as in Halo (an engine hit with the game's blown-away reaction, which
            // also lands the last HP). Not bosses: the blow has to break the stance to throw, and every
            // swing would stance-break them.
            let max_hp = unsafe { b.ptr.as_ref() }.modules.data.max_hp;
            let fling = max_hp < 3000 && !crate::bossbar::in_fight(b.handle);
            KEEP_ONE.store(fling, Ordering::Relaxed);
            hit_body(b, d, "Gravity Hammer", SWORD_DAMAGE * held_game_mult(), true);
            KEEP_ONE.store(false, Ordering::Relaxed);
            if fling {
                crate::aggro::fling(b.handle, body_mid(b), b.radius);
            }
            hits += 1;
        }
    }
    if hits == 0 {
        log("GRAVITY HAMMER: swing hit nothing");
    }
    // The slam breaks what's around it, as a blast does.
    crate::aggro::burst_world(ground);
    // Hammer jumps (user, 2026-11-12: "like grenade and rocket jumping ... if you hammer at your feet
    // you can jump abit higher (unlike grenades and rockets the hammer doesnt damage you)"): Halo 3's
    // gravity_hammer_explosion pushes what's around the blow, its owner too ("Does Not Hurt Owner": no
    // harm), 3.5 wu/s within 0.75 wu, nothing past 1.5 wu. Only a blow at Chief's feet throws him (an
    // ordinary swing ahead doesn't shove him back).
    if let Some(f) = feet {
        let across = (ground[0] - f[0]).hypot(ground[2] - f[2]);
        // The blow must reach the ground (high in the air it hits nothing, as in Halo).
        let drop = f[1] - ground[1];
        if drop > HAMMER_JUMP_DROP {
            log(&format!("GRAVITY HAMMER: no hammer jump: the ground is {drop:.1} m below Chief's feet"));
        } else if across <= HAMMER_JUMP_REACH {
            // Away from the blow, mostly up (no wall check: it's at his own feet; push_chief's from
            // the ground's surface was refused).
            let mid = [f[0], f[1] + 0.9, f[2]];
            let to = sub(mid, [ground[0], ground[1], ground[2]]);
            let len = length(to).max(0.05);
            let k = if across <= HAMMER_CORE { 1.0 } else { (1.0 - (across - HAMMER_CORE) / (HAMMER_PUSH_RADIUS - HAMMER_CORE)).clamp(0.0, 1.0) };
            let v = [to[0] / len * HAMMER_ACCEL * k, to[1] / len * HAMMER_ACCEL * k, to[2] / len * HAMMER_ACCEL * k];
            crate::movement::push(v);
            log(&format!("GRAVITY HAMMER: hammer jump: blow {across:.1} m from Chief's feet throws him {:.1} m/s (up {:.1})", HAMMER_ACCEL * k, v[1]));
        } else {
            log(&format!("GRAVITY HAMMER: the blow landed {across:.1} m from Chief's feet (a hammer jump needs {HAMMER_JUMP_REACH} m)"));
        }
    }
}

/// Halo 3's gravity_hammer_explosion push (wu/s x 3.048: m/s), its full radius and its edge (m).
const HAMMER_ACCEL: f32 = 3.5 * 3.048;
const HAMMER_CORE: f32 = 0.75 * 3.048;
const HAMMER_PUSH_RADIUS: f32 = 1.5 * 3.048;
/// A blow this close to Chief's feet (m, across the ground) throws him.
const HAMMER_JUMP_REACH: f32 = 1.6;
/// ... with the ground at most this far below his feet (m).
const HAMMER_JUMP_DROP: f32 = 1.2;

/// Steers the lunge at its target each frame; the blade lands on arrival (or when time runs out,
/// if it's in reach by then).
fn lunge_tick(view: &View, bodies: &[Body]) {
    let Ok(mut l) = LUNGE.try_lock() else { return };
    let Some(lunge) = l.as_ref() else { return };
    let elapsed = lunge.started.elapsed().as_secs_f32();
    let Some(b) = bodies.iter().find(|b| b.handle == lunge.target) else {
        log("ENERGY SWORD: lunge target gone");
        *l = None;
        crate::movement::set_lunge(None);
        return;
    };
    let dist = surface_distance(view, b);
    if dist > SWORD_STRIKE_REACH && elapsed < SWORD_LUNGE_MAX_SECS && crate::movement::driving() {
        crate::movement::set_lunge(Some(b.feet));
        return;
    }
    *l = None;
    crate::movement::set_lunge(None);
    if dist <= SWORD_RANGE {
        hit_body(b, dist, "Energy Sword", SWORD_DAMAGE * held_game_mult(), true);
    } else {
        log(&format!("ENERGY SWORD: lunge fell short ({dist:.1} m after {elapsed:.2} s)"));
    }
}

fn swing(view: &View, name: &str, amount: f32, reach: f32, cone: f32, bodies: &[Body], sword: bool) {
    let Some((i, dist)) = melee_target(view, reach, cone, bodies) else {
        log(&format!("{}: swing hit nothing", name.to_uppercase()));
        melee_world(view);
        return;
    };
    hit_body(&bodies[i], dist, name, amount, sword);
}

/// Chief's hits wear down the enemy's own stance (Elden Ring's super armor). When it runs out an
/// engine hit lands at once (aggro.rs break_stance) carrying enough stance damage for Elden Ring to
/// break it: the enemy falls into its own stance break, and only while that plays can it be
/// riposted, or a boss or big enemy assassinated (assassinate.rs; user, 2026-11-21: "sometimes
/// bosses will let you assassinate them without them being staggered"). Until then the engine hit
/// carried no stance damage at all and the mod opened a 3.5 s window of its own at every run-out
/// stance, staggered or not.
///
/// Elden Ring's stance break animation, after the character's animation offset (a Godrick soldier
/// plays 3008700). Seen 2026-11-21 on a Godrick soldier, the Tree Sentinel and a lakeside bulb
/// creature, each right after the breaking hit, its stance reset to full.
const STAGGER_ANIM: i32 = 8700;
/// A stagger counts at most this long (the soldier's lasted 3.5 s).
const STAGGER_MAX_SECS: f32 = 6.0;
/// A stagger animation whose play time stands still this long has ended (a slot of the animation
/// queue keeps its last animation after it stops playing).
const STAGGER_STALL_SECS: f32 = 0.3;

/// What the tracker last saw of a character's animation queue.
struct AnimSeen {
    handle: FieldInsHandle,
    ids: [i32; 10],
    plays: [f32; 10],
    seen: std::time::Instant,
    /// The stagger under way: (since, its furthest play time, when that last moved, an assassination
    /// already used it).
    stagger: Option<(std::time::Instant, f32, std::time::Instant, bool)>,
}

static STAGGERS: Mutex<Vec<AnimSeen>> = Mutex::new(Vec::new());

/// True while a character plays Elden Ring's own stance break (seen starting, not yet over) and no
/// assassination has used it yet.
pub fn staggered(h: FieldInsHandle) -> bool {
    STAGGERS.try_lock().is_ok_and(|s| s.iter().any(|a| a.handle == h && a.stagger.is_some_and(|st| !st.3)))
}

/// An assassination started on `h`: its stagger is used up (one per stagger: the Tree Sentinel was
/// still down after Reach's 2.5 s cutaway and offered a second).
pub fn use_stagger(h: FieldInsHandle) {
    if let Ok(mut all) = STAGGERS.lock() {
        if let Some(st) = all.iter_mut().find(|a| a.handle == h).and_then(|a| a.stagger.as_mut()) {
            st.3 = true;
        }
    }
}

/// A stagger is seen starting only this early in its animation (the end of one left in a slot of
/// the queue as it rotates isn't a new one).
const STAGGER_START_SECS: f32 = 0.5;

fn is_stagger_anim(id: i32) -> bool {
    id > 0 && id % 1_000_000 == STAGGER_ANIM
}

/// Each frame: who starts or stops a stance break. A stagger counts only when it is seen starting
/// (a queue slot turning to the break animation, or restarting it), so an old break animation left
/// in the queue never counts; it lasts while the break animation's play time moves on in any slot
/// (the Tree Sentinel writes its animations to a new slot every frame, horse and rider layers
/// together: 8700, 40100, 9500, 9000 side by side).
fn track_staggers(bodies: &[Body]) {
    let Ok(mut all) = STAGGERS.try_lock() else { return };
    let now = std::time::Instant::now();
    for b in bodies {
        let chr = unsafe { b.ptr.as_ref() };
        let ta = &chr.modules.time_act;
        let ids: [i32; 10] = std::array::from_fn(|i| ta.anim_queue[i].anim_id);
        let plays: [f32; 10] = std::array::from_fn(|i| ta.anim_queue[i].play_time);
        let lengths: [f32; 10] = std::array::from_fn(|i| ta.anim_queue[i].anim_length);
        let Some(a) = all.iter_mut().find(|a| a.handle == b.handle) else {
            all.push(AnimSeen { handle: b.handle, ids, plays, seen: now, stagger: None });
            continue;
        };
        a.seen = now;
        // The break animation furthest along, if any slot holds it: (play time, length, id).
        let playing = (0..10)
            .filter(|&i| is_stagger_anim(ids[i]))
            .map(|i| (plays[i], lengths[i], ids[i]))
            .max_by(|x, y| x.0.total_cmp(&y.0));
        if let Some((since, furthest, moved, used)) = a.stagger {
            let el = now.duration_since(since).as_secs_f32();
            let (furthest, moved) = match playing {
                Some((p, _, _)) if p > furthest + 1e-4 => (p, now),
                _ => (furthest, moved),
            };
            let why = match playing {
                None => Some(format!("its next animations {:?}", ids)),
                _ if chr.modules.data.hp <= 0 => Some("dead".to_string()),
                Some((p, len, _)) if len > 0.0 && p >= len - 0.05 => Some(format!("played out at {p:.2} s")),
                _ if now.duration_since(moved).as_secs_f32() >= STAGGER_STALL_SECS => Some(format!("its play time stopped at {furthest:.2} s")),
                _ if el >= STAGGER_MAX_SECS => Some("the longest a stagger counts".to_string()),
                _ => None,
            };
            a.stagger = match why {
                Some(why) => {
                    log(&format!("STANCE: {} back on its feet after {el:.1} s ({why})", describe(b)));
                    None
                }
                None => Some((since, furthest, moved, used)),
            };
        } else if let Some(i) =
            (0..10).find(|&i| is_stagger_anim(ids[i]) && plays[i] < STAGGER_START_SECS && (ids[i] != a.ids[i] || plays[i] + 0.05 < a.plays[i]))
        {
            let sa = &chr.modules.super_armor;
            log(&format!(
                "STANCE: {} staggered in the game (animation {} in slot {i}, {:.2} of {:.2} s; stance {:.0}/{:.0}): riposte / assassination open",
                describe(b),
                ids[i],
                plays[i],
                lengths[i],
                sa.sa_durability,
                sa.sa_durability_max
            ));
            a.stagger = Some((now, plays[i], now, false));
        }
        a.ids = ids;
        a.plays = plays;
    }
    all.retain(|a| now.duration_since(a.seen).as_secs_f32() < 10.0);
}

fn wear_stance(b: &Body, amount: f32) {
    let mut ptr = b.ptr;
    let sa = &mut unsafe { ptr.as_mut() }.modules.super_armor;
    if sa.sa_durability_max <= 0.0 || amount <= 0.0 {
        return;
    }
    // A break already on its way (its engine hit lands within a few frames).
    let Ok(mut pending) = STANCE_CHECKS.try_lock() else { return };
    if pending.iter().any(|(h, t)| *h == b.handle && t.elapsed().as_secs_f32() < STANCE_CHECK_SECS) {
        return;
    }
    let before = sa.sa_durability;
    if before - amount > 0.0 {
        sa.sa_durability = before - amount;
        return;
    }
    // Run out: Elden Ring breaks a stance only when a hit takes it from above zero, so a sliver is
    // left and the engine hit's stance damage takes it (2026-11-06: zeroed by the mod, the Flying
    // Dragon's stance read "broken" 20 times and never broke in the game).
    sa.sa_durability = STANCE_SLIVER.min(before.max(STANCE_SLIVER));
    let hp = unsafe { b.ptr.as_ref() }.modules.data.hp;
    log(&format!("STANCE: {} runs out ({before:.0} of {:.0} left before this hit, hp {hp}): breaking hit", describe(b), sa.sa_durability_max));
    crate::aggro::break_stance(b.handle, body_mid(b), reach_radius(b));
    pending.retain(|(_, t)| t.elapsed().as_secs_f32() < 10.0);
    pending.push((b.handle, std::time::Instant::now()));
}

/// Test hook: the "stancetest" settings file (range in metres, default 150) runs out the stance of
/// the nearest hostile with one (at least 20) as Chief's hits would, so the breaking hit and the
/// "in the game" check can be seen without walking up to it. Deletes the file.
/// "probe <mode> [range] [npc:<id>]" instead traces the enemy's stance state for PROBE_SECS after
/// one of: `sliver` (as Chief's hits), `zero` (stance set to 0, then the engine hit), `dagger[:dmg
/// level[:poise correction]]` (the engine hit with BREAK poise, stance left as it is), `anim:<id>`
/// (asks the enemy for that animation), `scan:<from>:<to>:<step>` (asks for each animation in turn
/// and logs the ones it has), `trace` (nothing).
fn stance_test(view: &View, bodies: &[Body]) {
    stance_probe_tick(bodies);
    let file = crate::paths::settings("stancetest");
    if !std::path::Path::new(&file).exists() {
        return;
    }
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let _ = std::fs::remove_file(&file);
    let words: Vec<&str> = text.split_whitespace().collect();
    let npc = words.iter().find_map(|w| w.strip_prefix("npc:")).and_then(|n| n.parse::<i32>().ok());
    let range = words.iter().find_map(|w| w.parse::<f32>().ok()).unwrap_or(150.0);
    let probe = match words.as_slice() {
        ["probe", mode, ..] => Some(mode.to_string()),
        _ => None,
    };
    let target = bodies
        .iter()
        .filter(|b| b.hostile && unsafe { b.ptr.as_ref() }.modules.super_armor.sa_durability_max >= 20.0)
        .filter(|b| npc.is_none_or(|n| b.npc_id == n))
        .map(|b| (length(sub(b.feet, view.eye)), b))
        .filter(|(d, _)| *d <= range)
        .min_by(|a, b| a.0.total_cmp(&b.0));
    match target {
        Some((d, b)) => {
            let sa = &unsafe { b.ptr.as_ref() }.modules.super_armor;
            log(&format!(
                "STANCE TEST: {} at {d:.1} m, stance {:.1}/{:.0}{}",
                describe(b),
                sa.sa_durability,
                sa.sa_durability_max,
                probe.as_ref().map_or(String::new(), |m| format!(", probe {m}"))
            ));
            let Some(mode) = probe else {
                wear_stance(b, 100_000.0);
                return;
            };
            let mut scan = None;
            match mode.split(':').collect::<Vec<_>>().as_slice() {
                ["sliver"] => wear_stance(b, 100_000.0),
                ["zero"] => {
                    let mut ptr = b.ptr;
                    unsafe { ptr.as_mut() }.modules.super_armor.sa_durability = 0.0;
                    crate::aggro::probe_hit(b.handle, body_mid(b), reach_radius(b), None, None);
                }
                ["dagger", rest @ ..] => {
                    let lvl = rest.first().and_then(|l| l.parse::<u8>().ok());
                    let corr = rest.get(1).and_then(|c| c.parse::<f32>().ok());
                    crate::aggro::probe_hit(b.handle, body_mid(b), reach_radius(b), lvl, corr);
                }
                ["anim", id] => {
                    if let Ok(id) = id.parse::<i32>() {
                        let mut ptr = b.ptr;
                        unsafe { ptr.as_mut() }.modules.event.request_animation_id = id;
                    }
                }
                ["scan", from, to, step] => {
                    let from = from.parse::<i32>().unwrap_or(0);
                    let to = to.parse::<i32>().unwrap_or(0);
                    let step = step.parse::<i32>().unwrap_or(1).max(1);
                    let ids: Vec<i32> = (0..).map(|k| from + k * step).take_while(|i| *i <= to).collect();
                    if !ids.is_empty() {
                        scan = Some(Scan { ids, i: 0, at: std::time::Instant::now(), seen: false, pbs: false, found: Vec::new() });
                    }
                }
                _ => {}
            }
            if let Ok(mut p) = PROBE.lock() {
                *p = Some(Probe { handle: b.handle, since: std::time::Instant::now(), mode, last: String::new(), scan });
            }
        }
        None => log(&format!(
            "STANCE TEST: no hostile with a stance within {range:.0} m{}",
            npc.map_or(String::new(), |n| format!(" (npc {n})"))
        )),
    }
}

/// An animation scan under way (stance probe "scan").
struct Scan {
    ids: Vec<i32>,
    i: usize,
    at: std::time::Instant,
    seen: bool,
    pbs: bool,
    found: Vec<String>,
}

struct Probe {
    handle: FieldInsHandle,
    since: std::time::Instant,
    mode: String,
    last: String,
    scan: Option<Scan>,
}

/// The stance probe under way.
static PROBE: Mutex<Option<Probe>> = Mutex::new(None);
const PROBE_SECS: f32 = 5.0;
/// Each scanned animation gets this long.
const SCAN_STEP_SECS: f32 = 0.7;

/// Logs the probed enemy's stance state whenever it changes.
fn stance_probe_tick(bodies: &[Body]) {
    let Ok(mut guard) = PROBE.try_lock() else { return };
    let Some(p) = guard.as_mut() else { return };
    let t = p.since.elapsed().as_secs_f32();
    let mode = p.mode.clone();
    let Some(b) = bodies.iter().find(|b| b.handle == p.handle) else {
        log(&format!("STANCE PROBE {mode}: {t:.2} s: target gone"));
        *guard = None;
        return;
    };
    let mut ptr = b.ptr;
    let chr = unsafe { ptr.as_mut() };
    let (newest, read) = {
        let ta = &chr.modules.time_act;
        let n = ta.anim_queue.len();
        (ta.anim_queue[(ta.write_idx as usize + n - 1) % n].anim_id, ta.anim_queue[ta.read_idx as usize % n].anim_id)
    };
    if let Some(scan) = p.scan.as_mut() {
        let st = scan.at.elapsed().as_secs_f32();
        let id = scan.ids[scan.i];
        if st < 0.1 {
            chr.modules.event.request_animation_id = id;
        }
        if newest == id || read == id {
            scan.seen = true;
            scan.pbs |= chr.modules.super_armor.poise_broken_state;
        }
        if st >= SCAN_STEP_SECS {
            if scan.seen {
                scan.found.push(format!("{id}{}", if scan.pbs { " (poise broken)" } else { "" }));
                log(&format!("STANCE PROBE {mode}: {} has animation {id}{}", describe(b), if scan.pbs { ": poise-broken state set" } else { "" }));
            }
            scan.i += 1;
            scan.at = std::time::Instant::now();
            scan.seen = false;
            scan.pbs = false;
            if scan.i >= scan.ids.len() {
                log(&format!("STANCE PROBE {mode}: done, {} has {:?}", describe(b), scan.found));
                *guard = None;
            }
        }
        return;
    }
    if t > PROBE_SECS {
        log(&format!("STANCE PROBE {mode}: done"));
        *guard = None;
        return;
    }
    // Keep asking for a probed animation for the first 0.1 s (the game takes it a frame later).
    if t < 0.1 {
        if let Some(id) = mode.strip_prefix("anim:").and_then(|i| i.parse::<i32>().ok()) {
            chr.modules.event.request_animation_id = id;
        }
    }
    let sa: &eldenring::cs::CSChrSuperArmorModule = &chr.modules.super_armor;
    let raw = unsafe { std::slice::from_raw_parts((sa as *const eldenring::cs::CSChrSuperArmorModule as *const u8).add(0x18), 0x10) };
    let af = &chr.modules.action_flag;
    let line = format!(
        "stance {:.0}/{:.0} pbs {} recover {:.1} raw {:02x?} | anim read {read} newest {newest} | dmg level {} type {} | hp {}",
        sa.sa_durability,
        sa.sa_durability_max,
        sa.poise_broken_state,
        sa.recover_time,
        raw,
        af.damage_level,
        af.received_damage_type,
        chr.modules.data.hp
    );
    if line != p.last {
        log(&format!("STANCE PROBE {mode}: {t:.2} s: {line}"));
        p.last = line;
    }
}


/// Parry (user, 2026-11-07: "if the player melees at the same time as an enemy it should initiate
/// a parry with the ability to follow up with an assassination after", "give the melee the same
/// parry frames as a dagger parry"). Chief's melee opens a window like Elden Ring's dagger parry
/// (active from about frame 3 to 11 at 30 fps after the press). An enemy in front of him, close,
/// whose attack is in its parryable frames then (the game's own flag, set by the attack's TAE
/// SET_PARRYABLE_WINDOW) is parried: its stance breaks (the engine hit, as when Chief's hits wear
/// it down), which opens the riposte, the held-melee assassination from any side; and its blow
/// does Chief no harm (lib.rs).
const PARRY_OPEN_SECS: f32 = 0.1;
const PARRY_CLOSE_SECS: f32 = 0.37;
/// How close (to the enemy's body's edge) and how far off Chief's facing it can be.
const PARRY_RANGE: f32 = 3.0;
const PARRY_CONE_DEG: f32 = 80.0;
/// Chief takes no damage this long after a parry: the parried blow lands in these frames.
const PARRY_GUARD_SECS: f32 = 0.7;
/// When the melee was pressed (the window's start), and until when hits do Chief no harm.
static PARRY_FROM: Mutex<Option<std::time::Instant>> = Mutex::new(None);
static PARRY_GUARD: Mutex<Option<std::time::Instant>> = Mutex::new(None);

/// Chief's melee was pressed (weapons.rs, input thread): a parry window opens.
pub fn parry_start() {
    if let Ok(mut p) = PARRY_FROM.lock() {
        *p = Some(std::time::Instant::now());
    }
}

/// A parry just happened: the blow it caught does no damage (lib.rs, game thread).
pub fn parry_guarded() -> bool {
    PARRY_GUARD.try_lock().ok().and_then(|g| *g).is_some_and(|t| std::time::Instant::now() < t)
}

/// Hostiles close in front of Chief (each frame): who a blow landing in the parry frames can be
/// parried from.
static NEAR_FRONT: Mutex<Vec<FieldInsHandle>> = Mutex::new(Vec::new());
/// A blow caught by the parry frames (lib.rs, at the hit): its stance breaks next frame.
static PARRIED: Mutex<Option<FieldInsHandle>> = Mutex::new(None);

/// The parry frames are on now.
fn parry_open() -> Option<f32> {
    let el = PARRY_FROM.try_lock().ok().and_then(|g| *g)?.elapsed().as_secs_f32();
    (PARRY_OPEN_SECS..=PARRY_CLOSE_SECS).contains(&el).then_some(el)
}

/// Chief was hit (lib.rs, game thread) by `attacker`: true if the parry frames caught it (the blow
/// then does no harm and the attacker's stance breaks). Elden Ring's "parryable" flag isn't needed
/// for this: a blow landing in the frames, from close in front, is parried (user, 2026-11-07: "if
/// the player melees at the same time as an enemy it should initiate a parry").
pub fn parry_on_hit(attacker: &FieldInsHandle) -> bool {
    let Some(el) = parry_open() else { return false };
    if !NEAR_FRONT.try_lock().is_ok_and(|n| n.contains(attacker)) {
        return false;
    }
    if let Ok(mut from) = PARRY_FROM.lock() {
        *from = None;
    }
    if let Ok(mut g) = PARRY_GUARD.lock() {
        *g = Some(std::time::Instant::now() + std::time::Duration::from_secs_f32(PARRY_GUARD_SECS));
    }
    if let Ok(mut p) = PARRIED.lock() {
        *p = Some(*attacker);
    }
    log(&format!("PARRY: a blow landed {el:.2} s into the melee: parried"));
    true
}

/// A bash waiting for its strike (the press + BASH_STRIKE_SECS) while an enemy is close in front:
/// (when, damage). A parry before then calls it off.
static PENDING_BASH: Mutex<Option<(std::time::Instant, f32)>> = Mutex::new(None);
const BASH_STRIKE_SECS: f32 = 0.18;
/// The last bash that landed: (who, its HP before, when). A parry right after gives the HP back, so
/// the parried enemy lives to be riposted (user, 2026-11-08: "i tried testing the parry mechanic in
/// this current run and it wasnt working": the parrying press's own bash had killed them).
static LAST_BASH: Mutex<Option<(FieldInsHandle, i32, std::time::Instant)>> = Mutex::new(None);

fn land_bash(view: &View, bodies: &[Body], amount: f32) {
    let Some((i, dist)) = melee_target(view, MELEE_RANGE, MELEE_CONE_DEG, bodies) else {
        log("MELEE: swing hit nothing");
        melee_world(view);
        return;
    };
    let b = &bodies[i];
    let before = unsafe { b.ptr.as_ref() }.modules.data.hp;
    if let Ok(mut lb) = LAST_BASH.lock() {
        *lb = Some((b.handle, before, std::time::Instant::now()));
    }
    hit_body(b, dist, "Melee", amount, false);
}

/// A parry's stagger, whatever stance is left and whatever break is already on its way: the
/// stance runs out through the engine hit, and Elden Ring's own stance break opens the riposte
/// (track_staggers; no stagger, no riposte).
fn parry_break(b: &Body) {
    if let Ok(mut pending) = STANCE_CHECKS.lock() {
        pending.retain(|(h, _)| *h != b.handle);
    }
    let has_stance = unsafe { b.ptr.as_ref() }.modules.super_armor.sa_durability_max > 0.0;
    if has_stance {
        wear_stance(b, 1.0e9);
    } else {
        crate::aggro::break_stance(b.handle, body_mid(b), reach_radius(b));
    }
}

fn parry_tick(view: &View, bodies: &[Body]) {
    // A waiting bash lands at its strike.
    let due = PENDING_BASH.try_lock().ok().and_then(|mut pb| match *pb {
        Some((when, dmg)) if std::time::Instant::now() >= when => {
            *pb = None;
            Some(dmg)
        }
        _ => None,
    });
    if let Some(dmg) = due {
        land_bash(view, bodies, dmg);
    }
    let Some(fwd) = normalize([view.dir[0], 0.0, view.dir[2]]) else { return };
    // Who is close in front, and of them, whose attack is in its parryable frames now.
    let near: Vec<(f32, &Body)> = bodies
        .iter()
        .filter(|b| b.hostile && b.handle != view.player)
        .filter_map(|b| {
            if unsafe { b.ptr.as_ref() }.modules.data.hp <= 0 {
                return None;
            }
            let to = [b.feet[0] - view.eye[0], 0.0, b.feet[2] - view.eye[2]];
            let d = length(to);
            if d - b.radius > PARRY_RANGE {
                return None;
            }
            let ang = normalize(to).map_or(0.0, |n| dot(n, fwd).clamp(-1.0, 1.0).acos().to_degrees());
            (d < b.radius + 0.5 || ang <= PARRY_CONE_DEG).then_some((d, b))
        })
        .collect();
    if let Ok(mut n) = NEAR_FRONT.try_lock() {
        n.clear();
        n.extend(near.iter().map(|(_, b)| b.handle));
    }
    // A blow the frames caught (parry_on_hit), else an attack in its parryable frames now.
    let caught = PARRIED.try_lock().ok().and_then(|mut p| p.take());
    let target = match caught {
        Some(h) => bodies.iter().find(|b| b.handle == h).map(|b| (0.0, b, "its blow")),
        None => {
            let Some(el) = parry_open() else { return };
            let flagged = near
                .iter()
                .filter(|(_, b)| unsafe { b.ptr.as_ref() }.modules.action_flag.action_modifiers_flags.parryable())
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(d, b)| (*d, *b, "its parryable swing"));
            if flagged.is_some() {
                if let Ok(mut from) = PARRY_FROM.lock() {
                    *from = None;
                }
                if let Ok(mut g) = PARRY_GUARD.lock() {
                    *g = Some(std::time::Instant::now() + std::time::Duration::from_secs_f32(PARRY_GUARD_SECS));
                }
                log(&format!("PARRY: caught {el:.2} s into the melee"));
            }
            flagged
        }
    };
    let Some((_, b, what)) = target else { return };
    // The parrying press's own bash: called off, or (already landed) its damage given back.
    let cancelled = PENDING_BASH.lock().ok().and_then(|mut pb| pb.take()).is_some();
    let mut refunded = 0;
    if let Some((h, before, at)) = LAST_BASH.lock().ok().and_then(|mut lb| lb.take()) {
        let mut ptr = b.ptr;
        let d = &mut unsafe { ptr.as_mut() }.modules.data;
        if h == b.handle && at.elapsed().as_secs_f32() < 0.6 && d.hp > 0 && before > d.hp {
            refunded = before - d.hp;
            d.hp = before;
            if let Some(mut p) = b.player {
                let mut g = unsafe { p.as_mut() }.player_game_data;
                unsafe { g.as_mut() }.current_hp = before.max(0) as u32;
            }
        }
    }
    log(&format!(
        "PARRY: {} parried ({what}): breaking its stance{}{}",
        describe(b),
        if cancelled { "; the bash was called off" } else { "" },
        if refunded > 0 { format!("; the bash's {refunded} damage given back") } else { String::new() }
    ));
    crate::sound::play("assassination:hit", crate::sound::At::Head, 0.8);
    parry_break(b);
}

/// What's left of a stance the mod ran out (the engine hit takes it).
const STANCE_SLIVER: f32 = 0.01;
/// Stances the mod broke, and when: checked in the game after STANCE_CHECK_SECS.
static STANCE_CHECKS: Mutex<Vec<(FieldInsHandle, std::time::Instant)>> = Mutex::new(Vec::new());
const STANCE_CHECK_SECS: f32 = 0.6;

/// Logs whether the game really broke the stances the mod ran out (its stance break animation seen
/// starting: track_staggers), with what it plays otherwise.
fn check_stances(bodies: &[Body]) {
    static CHECKED: Mutex<Vec<FieldInsHandle>> = Mutex::new(Vec::new());
    let Ok(mut pending) = STANCE_CHECKS.try_lock() else { return };
    let Ok(mut checked) = CHECKED.try_lock() else { return };
    checked.retain(|h| pending.iter().any(|(p, _)| p == h));
    pending.retain(|(h, t)| {
        if t.elapsed().as_secs_f32() < STANCE_CHECK_SECS {
            return true;
        }
        // Once, then kept 10 s (a break on its way blocks new ones).
        if !checked.contains(h) {
            checked.push(*h);
            if let Some(b) = bodies.iter().find(|b| b.handle == *h) {
                let chr = unsafe { b.ptr.as_ref() };
                let sa = &chr.modules.super_armor;
                let broke = staggered(*h);
                log(&format!(
                    "STANCE: {} in the game: {} (stance {:.1}/{:.0}, hp {}, animations {:?})",
                    describe(b),
                    if broke { "staggered" } else { "NOT staggered" },
                    sa.sa_durability,
                    sa.sa_durability_max,
                    chr.modules.data.hp,
                    chr.modules.time_act.anim_queue.iter().map(|a| a.anim_id).collect::<Vec<_>>()
                ));
            }
        }
        t.elapsed().as_secs_f32() < 10.0
    });
}

fn hit_body(b: &Body, dist: f32, name: &str, amount: f32, sword: bool) {
    // Everything can be hurt (user, 2026-10-24); `hostile` only steers aim assist and homing.
    let amount = amount * toughness(b);
    if !crate::invaders::session_player(b.handle) {
        wear_stance(b, (amount * melee_scale() * crate::assassinate::STANCE_PER_MELEE).min(stance_cap(b, true)));
    }
    let (hp, max) = damage(b, amount * melee_scale());
    if hp > 0 {
        crate::aggro::hit(b.handle, body_mid(b));
    }
    if sword {
        SWORD_HITS.fetch_add(1, Ordering::Relaxed);
    }
    log(&format!(
        "{}: hit {} for {:.0} at {:.1} m -> hp {}/{}{}",
        name.to_uppercase(),
        describe(b),
        amount * melee_scale(),
        dist,
        hp,
        max,
        if hp == 0 { "  ** KILL **" } else { "" }
    ));
}

// ---- Grenades (stage 15) ----

/// What a plasma grenade is stuck to.
enum Stick {
    World,
    Chr { handle: FieldInsHandle, offset: V3 },
}

struct Grenade {
    plasma: bool,
    pos: V3,
    vel: V3,
    age: f32,
    /// Seconds left once the fuse is lit.
    fuse: Option<f32>,
    resting: bool,
    stuck: Option<Stick>,
    /// The plasma grenade's sizzle, following it.
    hum: Option<u64>,
    /// Halo 2 effects riding on the grenade: its glow or smoke trail, and the stuck plasma's fuse.
    glow: Option<u64>,
    fuse_fx: Option<u64>,
}

struct Blast {
    pos: V3,
    plasma: bool,
    at: Instant,
}

struct GrenadeWorld {
    live: Vec<Grenade>,
    blasts: Vec<Blast>,
    last_tick: Option<Instant>,
}

/// Game thread only.
static GRENADE_WORLD: Mutex<GrenadeWorld> = Mutex::new(GrenadeWorld {
    live: Vec::new(),
    blasts: Vec::new(),
    last_tick: None,
});

/// A world position for the HUD to draw. For blasts, `age` is seconds since
/// the explosion; for live grenades it's seconds since the throw.
#[derive(Clone, Copy)]
pub struct Marker {
    pub pos: V3,
    pub plasma: bool,
    pub age: f32,
}

/// The camera exactly as it was drawn this frame (set by the camera task).
#[derive(Clone, Copy)]
pub struct CamSnap {
    pub eye: V3,
    /// The player's feet (physics position).
    pub feet: V3,
    /// The game camera's near and far planes (m), for reading its depth buffer.
    pub near: f32,
    pub far: f32,
    pub right: V3,
    pub up: V3,
    pub fwd: V3,
    pub fov: f32,
}

#[derive(Clone)]
pub struct WorldView {
    pub cam: CamSnap,
    pub grenades: Vec<Marker>,
    pub blasts: Vec<Marker>,
}

static CAMERA: Mutex<Option<CamSnap>> = Mutex::new(None);
static MARKERS: Mutex<(Vec<Marker>, Vec<Marker>)> = Mutex::new((Vec::new(), Vec::new()));

/// Called by the camera task after it positions the first-person camera.
pub fn publish_camera(eye: V3, right: V3, up: V3, fwd: V3, fov: f32, feet: V3, near: f32, far: f32) {
    let (Some(right), Some(up), Some(fwd)) = (normalize(right), normalize(up), normalize(fwd)) else {
        return;
    };
    if let Ok(mut c) = CAMERA.try_lock() {
        *c = Some(CamSnap { eye, feet, near, far, right, up, fwd, fov });
    }
}

/// The camera as last drawn, if it's free right now.
pub fn camera_snap() -> Option<CamSnap> {
    *CAMERA.try_lock().ok()?
}

/// Snapshot for the HUD. None if nothing is ready this frame.
pub fn world_view() -> Option<WorldView> {
    let cam = (*CAMERA.try_lock().ok()?)?;
    let m = MARKERS.try_lock().ok()?;
    Some(WorldView {
        cam,
        grenades: m.0.clone(),
        blasts: m.1.clone(),
    })
}

/// World position to screen pixels, plus depth in metres. None if behind
/// the camera or well off screen.
pub fn project(cam: &CamSnap, p: V3, w: f32, h: f32) -> Option<([f32; 2], f32)> {
    let d = sub(p, cam.eye);
    let z = dot(d, cam.fwd);
    if z < 0.1 {
        return None;
    }
    let t = (cam.fov * 0.5).tan().max(1e-3);
    let nx = dot(d, cam.right) / (z * t * (w / h.max(1.0)));
    let ny = dot(d, cam.up) / (z * t);
    if nx.abs() > 1.3 || ny.abs() > 1.3 {
        return None;
    }
    Some(([w * 0.5 * (1.0 + nx), h * 0.5 * (1.0 - ny)], z))
}

fn grenades_tick(view: &View, bodies: &[Body], throws: &[bool]) {
    let Ok(mut gw) = GRENADE_WORLD.lock() else { return };
    let now = Instant::now();
    let dt = gw
        .last_tick
        .map_or(0.0, |t| now.duration_since(t).as_secs_f32())
        .clamp(0.0, 0.1);
    gw.last_tick = Some(now);

    for &plasma in throws {
        if gw.live.len() >= MAX_LIVE_GRENADES {
            let old = gw.live.remove(0);
            if let Some(id) = old.hum {
                crate::sound::stop(id);
            }
            for id in [old.glow, old.fuse_fx].into_iter().flatten() {
                crate::fx::end(id);
            }
        }
        // Start a little in front of the eyes, but never through a wall.
        let mut pos = add(view.eye, add(scale(view.dir, 0.6), [0.0, -0.15, 0.0]));
        if let Some(hit) = cast(view.eye, sub(pos, view.eye)) {
            pos = sub(hit, scale(view.dir, 0.1));
        }
        let vel = add(scale(view.dir, THROW_SPEED), [0.0, THROW_UP, 0.0]);
        let hum = if plasma {
            crate::sound::play_loop("grenade:plasma:loop", crate::sound::At::World { pos, near: 2.0, far: 35.0 }, 0.9)
        } else {
            None
        };
        gw.live.push(Grenade {
            plasma,
            pos,
            vel,
            age: 0.0,
            fuse: None,
            resting: false,
            stuck: None,
            hum,
            glow: Some(crate::fx::attach(if plasma { "fx:plasma_armed" } else { "fx:frag_trail" }, pos, true)),
            fuse_fx: None,
        });
        log(&format!(
            "GRENADE: {} thrown",
            if plasma { "plasma" } else { "frag" }
        ));
    }

    let mut i = 0;
    while i < gw.live.len() {
        step_grenade(&mut gw.live[i], dt, bodies);
        let g = &gw.live[i];
        if let Some(id) = g.hum {
            crate::sound::move_to(id, g.pos);
        }
        let (mut pos, plasma, stuck, resting) = (g.pos, g.plasma, g.stuck.is_some(), g.resting);
        // On a character the grenade sits inside its outline: show its effects just in front.
        if matches!(g.stuck, Some(Stick::Chr { .. })) {
            pos = toward(pos, view.eye, 0.35);
        }
        let g = &mut gw.live[i];
        // The frag's smoke trail stops once it comes to rest; a stuck plasma starts its fuse sparks.
        if !plasma && resting {
            if let Some(id) = g.glow.take() {
                crate::fx::end(id);
            }
        }
        if plasma && stuck && g.fuse_fx.is_none() {
            g.fuse_fx = Some(crate::fx::attach("fx:plasma_start", pos, false));
        }
        for id in [g.glow, g.fuse_fx].into_iter().flatten() {
            crate::fx::move_to(id, pos);
        }
        let g = &gw.live[i];
        let max_life = if g.plasma { PLASMA_MAX_LIFE } else { FRAG_MAX_LIFE };
        if g.fuse.is_some_and(|f| f <= 0.0) || g.age >= max_life {
            let g = gw.live.remove(i);
            if let Some(id) = g.hum {
                crate::sound::stop(id);
            }
            for id in [g.glow, g.fuse_fx].into_iter().flatten() {
                crate::fx::end(id);
            }
            let at = if matches!(g.stuck, Some(Stick::Chr { .. })) { toward(g.pos, view.eye, 0.6) } else { add(g.pos, [0.0, 0.1, 0.0]) };
            crate::fx::spawn(if g.plasma { "fx:plasma_explosion" } else { "fx:frag_explosion" }, at, [0.0, 1.0, 0.0]);
            crate::sound::play(
                if g.plasma { "grenade:plasma:explode" } else { "grenade:frag:explode" },
                crate::sound::At::World { pos: g.pos, near: 10.0, far: 160.0 },
                1.0,
            );
            explode(&g, bodies);
            gw.blasts.push(Blast {
                pos: g.pos,
                plasma: g.plasma,
                at: now,
            });
        } else {
            i += 1;
        }
    }
    gw.blasts
        .retain(|b| now.duration_since(b.at).as_secs_f32() < BLAST_SHOW_SECS);

    if let Ok(mut m) = MARKERS.try_lock() {
        m.0 = gw
            .live
            .iter()
            .map(|g| Marker { pos: g.pos, plasma: g.plasma, age: g.age })
            .collect();
        m.1 = gw
            .blasts
            .iter()
            .map(|b| Marker {
                pos: b.pos,
                plasma: b.plasma,
                age: now.duration_since(b.at).as_secs_f32(),
            })
            .collect();
    }
}

/// `p` moved `by` metres toward `to`.
fn toward(p: V3, to: V3, by: f32) -> V3 {
    match normalize(sub(to, p)) {
        Some(d) => add(p, scale(d, by)),
        None => p,
    }
}

/// Feet position of a character by handle, if it still exists.
fn chr_feet(handle: FieldInsHandle) -> Option<V3> {
    let wcm = unsafe { WorldChrMan::instance() }.ok()?;
    let chr = wcm.chr_ins_by_handle(&handle)?;
    let p = &chr.modules.physics.position;
    Some([p.0, p.1, p.2])
}

/// Estimates the surface normal at `hit` by casting two more rays next to
/// the first one. Falls back to "up" or "back the way we came".
fn surface_normal(from: V3, delta: V3, hit: V3, dir: V3) -> V3 {
    let a = normalize(cross(dir, [0.0, 1.0, 0.0])).unwrap_or([1.0, 0.0, 0.0]);
    let b = cross(a, dir);
    let reach = add(delta, scale(dir, 0.5));
    let h1 = cast(add(from, scale(a, 0.1)), reach);
    let h2 = cast(add(from, scale(b, 0.1)), reach);
    if let (Some(h1), Some(h2)) = (h1, h2) {
        if let Some(mut n) = normalize(cross(sub(h1, hit), sub(h2, hit))) {
            if dot(n, dir) > 0.0 {
                n = scale(n, -1.0);
            }
            return n;
        }
    }
    if dir[1] < -0.5 {
        [0.0, 1.0, 0.0]
    } else {
        normalize([-dir[0], 0.0, -dir[2]]).unwrap_or([0.0, 1.0, 0.0])
    }
}

fn step_grenade(g: &mut Grenade, dt: f32, bodies: &[Body]) {
    g.age += dt;
    if let Some(f) = g.fuse.as_mut() {
        *f -= dt;
    }
    // Copy what we need out of `stuck` before changing the grenade.
    let stick = match &g.stuck {
        Some(Stick::Chr { handle, offset }) => Some(Some((*handle, *offset))),
        Some(Stick::World) => Some(None),
        None => None,
    };
    match stick {
        Some(Some((handle, offset))) => {
            // Ride along with the character it's stuck to.
            match chr_feet(handle) {
                Some(feet) => g.pos = add(feet, offset),
                None => g.stuck = Some(Stick::World),
            }
            return;
        }
        Some(None) => return,
        None => {}
    }
    if g.resting || dt <= 0.0 {
        return;
    }

    g.vel[1] -= GRAVITY * dt;
    let delta = scale(g.vel, dt);
    let len = length(delta);
    let Some(dir) = normalize(delta) else { return };
    let wall = cast(g.pos, delta);
    let wall_dist = wall.map(|h| length(sub(h, g.pos)));

    // A plasma sticks to the first character it touches.
    if g.plasma {
        let mut best: Option<(usize, f32)> = None;
        for (i, b) in bodies.iter().enumerate() {
            if let Some(h) = ray_vs_body(g.pos, dir, len, b) {
                if best.map_or(true, |(_, e)| h.entry < e) {
                    best = Some((i, h.entry));
                }
            }
        }
        if best.is_none_or(|(_, e)| wall_dist.is_some_and(|wd| e > wd + 0.1)) {
            if let (Some(at), Some(wd)) = (wall, wall_dist) {
                if let Some(i) = body_at(at, bodies) {
                    best = Some((i, wd));
                }
            }
        }
        if let Some((i, entry)) = best {
            if wall_dist.map_or(true, |w| entry <= w + 0.1) {
                let b = &bodies[i];
                let at = add(g.pos, scale(dir, entry));
                g.pos = at;
                g.stuck = Some(Stick::Chr {
                    handle: b.handle,
                    offset: sub(at, b.feet),
                });
                g.fuse = Some(PLASMA_FUSE);
                log(&format!("GRENADE: plasma stuck to {}", describe(b)));
                return;
            }
        }
    }

    let Some(hit) = wall else {
        g.pos = add(g.pos, delta);
        return;
    };
    let n = surface_normal(g.pos, delta, hit, dir);
    if g.plasma {
        g.pos = add(hit, scale(n, 0.05));
        g.stuck = Some(Stick::World);
        g.fuse.get_or_insert(PLASMA_FUSE);
        return;
    }
    // Frag: bounce off the surface and lose some speed.
    let vn = dot(g.vel, n);
    if vn.abs() > 1.0 {
        let gain = (vn.abs() / 8.0).clamp(0.15, 1.0);
        crate::sound::play("grenade:frag:bounce", crate::sound::At::World { pos: hit, near: 2.0, far: 30.0 }, gain);
    }
    g.vel = scale(sub(g.vel, scale(n, 2.0 * vn)), FRAG_BOUNCE);
    g.pos = add(hit, scale(n, 0.06));
    g.fuse.get_or_insert(FRAG_FUSE);
    if length(g.vel) < 1.0 && n[1] > 0.5 {
        g.resting = true;
        g.vel = [0.0; 3];
    }
}

/// True if world geometry sits between two points.
pub(crate) fn blocked(a: V3, b: V3) -> bool {
    let d = sub(b, a);
    let len = length(d);
    match cast(a, d) {
        Some(hit) => length(sub(hit, a)) < len - 0.3,
        None => false,
    }
}

/// Like `blocked`, toward a point on a character: the ray stopping on that character's own
/// collision body doesn't count (it blocked blasts and aim assist on big characters).
fn blocked_toward(a: V3, p: V3, body: &Body) -> bool {
    let d = sub(p, a);
    let len = length(d);
    match cast(a, d) {
        Some(hit) => length(sub(hit, a)) < len - 0.3 && on_body(hit, body).is_none(),
        None => false,
    }
}

/// Distance from a point to a character's surface: its capsule or its model box, the nearer.
fn dist_to_body(p: V3, b: &Body) -> f32 {
    let y = (p[1] - b.feet[1]).clamp(0.0, b.height);
    let capsule = (length(sub(p, [b.feet[0], b.feet[1] + y, b.feet[2]])) - b.radius).max(0.0);
    match b.bounds {
        Some((lo, hi)) => {
            let q = [p[0].clamp(lo[0], hi[0]), p[1].clamp(lo[1], hi[1]), p[2].clamp(lo[2], hi[2])];
            capsule.min(length(sub(p, q)))
        }
        None => capsule,
    }
}

fn blast_falloff(dist: f32, radius: f32) -> f32 {
    if dist <= BLAST_CORE {
        1.0
    } else {
        (1.0 - (dist - BLAST_CORE) / (radius - BLAST_CORE).max(0.1)).clamp(0.0, 1.0)
    }
}

fn explode(g: &Grenade, bodies: &[Body]) {
    let (base, radius, name) = if g.plasma {
        (PLASMA_DAMAGE, PLASMA_RADIUS, "plasma")
    } else {
        (FRAG_DAMAGE, FRAG_RADIUS, "frag")
    };
    let center = add(g.pos, [0.0, 0.2, 0.0]);
    let stuck_to = match &g.stuck {
        Some(Stick::Chr { handle, .. }) => Some(*handle),
        _ => None,
    };
    let mut hit_any = false;
    for b in bodies.iter() {
        let mid = [b.feet[0], b.feet[1] + b.height * 0.5, b.feet[2]];
        let stuck = stuck_to == Some(b.handle);
        let dist = if stuck { 0.0 } else { dist_to_body(center, b) };
        if dist > radius || (!stuck && blocked_toward(center, mid, b)) {
            continue;
        }
        let amount = base * grenade_scale() * blast_falloff(dist, radius) * toughness(b);
        if amount < 1.0 {
            continue;
        }
        let (hp, max) = damage(b, amount);
        if hp > 0 {
            crate::aggro::hit(b.handle, mid);
        }
        hit_any = true;
        log(&format!(
            "GRENADE: {} hit {} for {:.0} at {:.1} m -> hp {}/{}{}",
            name,
            describe(b),
            amount,
            dist,
            hp,
            max,
            if hp == 0 { "  ** KILL **" } else { "" }
        ));
    }
    if !hit_any {
        log(&format!("GRENADE: {name} exploded, no enemies in range"));
    }

    if SELF_DAMAGE {
        if let Ok(player) = unsafe { PlayerIns::local_player_mut() } {
            let p = &player.chr_ins.modules.physics.position;
            let mid = [p.0, p.1 + 0.9, p.2];
            let dist = (length(sub(mid, center)) - 0.4).max(0.0);
            if dist <= radius && !blocked(center, mid) {
                let amount = base * damage_scale() * blast_falloff(dist, radius);
                if amount >= 1.0 {
                    let data = &mut player.chr_ins.modules.data;
                    data.hp = (data.hp - amount.round() as i32).max(1);
                    log(&format!(
                        "GRENADE: your own {name} hit you for {:.0} at {:.1} m",
                        amount, dist
                    ));
                }
            }
        }
    }
    // Grenade jumps: the blast throws Chief (Halo 2's frag_grenade_explosion 2.25 wu/s, plasma 2.0).
    push_chief(center, if g.plasma { PLASMA_ACCEL } else { FRAG_ACCEL }, BLAST_CORE, radius, name);
}

/// Halo 2's grenade blasts' push (jpt! Instantaneous Acceleration, wu/s x 3.048: m/s).
const FRAG_ACCEL: f32 = 6.858;
const PLASMA_ACCEL: f32 = 6.096;

/// A blast throws Chief away from its centre (Halo's instantaneous acceleration `accel` m/s, full
/// within `r0`, nothing past `r1`, not through walls): grenade and rocket jumps (movement::push).
fn push_chief(center: V3, accel: f32, r0: f32, r1: f32, what: &str) {
    if accel <= 0.0 {
        return;
    }
    let Ok(player) = (unsafe { PlayerIns::local_player() }) else { return };
    let p = &player.chr_ins.modules.physics.position;
    let mid = [p.0, p.1 + 0.9, p.2];
    let to = sub(mid, center);
    let len = length(to);
    let d = (len - 0.4).max(0.0);
    if d > r1 || blocked(center, mid) {
        return;
    }
    let k = if d <= r0 { 1.0 } else { (1.0 - (d - r0) / (r1 - r0).max(0.1)).clamp(0.0, 1.0) };
    // A push too weak to feel (the edge of a blast, an airstrike's) isn't applied.
    if accel * k < 0.3 {
        return;
    }
    // Right on top of it: straight up.
    let dir = if len > 0.05 { [to[0] / len, to[1] / len, to[2] / len] } else { [0.0, 1.0, 0.0] };
    let v = [dir[0] * accel * k, dir[1] * accel * k, dir[2] * accel * k];
    crate::movement::push(v);
    log(&format!("BLAST: {what} at {d:.1} m throws you {:.1} m/s (up {:.1})", accel * k, v[1]));
}

// ---- Bullet ID logger (stage 15) ----

/// Handles of bullets that were alive last frame.
static BULLETS_SEEN: Mutex<Vec<FieldInsHandle>> = Mutex::new(Vec::new());

/// Logs every bullet the game creates (arrows, spells, thrown pots), with
/// its param IDs, so real explosion effects can be found and reused.
fn log_new_bullets(eye: V3) {
    let Ok(bm) = (unsafe { CSBulletManager::instance() }) else {
        return;
    };
    let Ok(mut seen) = BULLETS_SEEN.try_lock() else {
        return;
    };
    let mut live = Vec::new();
    for b in bm.bullets() {
        live.push(b.field_ins_handle);
        if seen.contains(&b.field_ins_handle) {
            continue;
        }
        let p = &b.physics.position;
        log(&format!(
            "BULLET: new bullet, param ids wait={} fly={} explode={}, {:.1} m away",
            b.wait_state.base.param.param_id,
            b.fly_state.base.param.param_id,
            b.exp_state.base.param.param_id,
            length(sub([p.0, p.1, p.2], eye))
        ));
    }
    *seen = live;
}

// ---- Projectiles (Halo 2 data): plasma bolts, needles, rockets, Brute Shot grenades, fuel rod ----

/// A projectile shot queued by `shoot` for this frame.
pub struct Spawn {
    weapon: usize,
    alt: bool,
    dir: V3,
}

/// How a projectile is drawn by the HUD overlay (there are no 3D models for them yet).
pub mod look {
    pub const BULLET: u8 = 0;
    pub const PLASMA_BLUE: u8 = 1;
    pub const PLASMA_RED: u8 = 2;
    pub const PLASMA_GREEN: u8 = 3;
    pub const CHARGED: u8 = 4;
    pub const NEEDLE: u8 = 5;
    pub const ROCKET: u8 = 6;
    pub const FUEL_ROD: u8 = 7;
    pub const SPIKE_GRENADE: u8 = 8;
}

/// A projectile or a blast, for the HUD. `blast` > 0 is a blast of that radius (m); `age` is
/// seconds since it was fired (or since the blast).
#[derive(Clone, Copy)]
pub struct BoltMarker {
    pub pos: V3,
    pub dir: V3,
    pub look: u8,
    pub age: f32,
    pub blast: f32,
    /// Drawn in 3D by its Halo 2 contrails / light volumes (trails.rs): no 2D marker.
    pub fx: bool,
}

/// The projectile tag name (weapons.txt `proj=`) a bolt flies as.
fn proj_name(weapon: usize, alt: bool) -> &'static str {
    barrel_of(weapons::def(weapon), alt).proj.as_ref().map_or("", |p| p.name.as_str())
}

/// The Halo 2 gun whose effects a gun borrows (weapon "fx="), when it names one.
fn fx_partner(weapon: usize) -> Option<usize> {
    let k = weapons::def(weapon).fx.as_str();
    if k.is_empty() { None } else { crate::h2data::weapon_index(k).filter(|&p| p != weapon) }
}

/// The world effect for a gun's detonation: its own "fx:det:<gun>[_alt]", else its effects
/// partner's (the Halo 3 / Reach rockets, grenades and fuel rods had no explosions: user, 2026-10-30).
fn det_effect(weapon: usize, alt: bool) -> String {
    let w = weapons::def(weapon);
    let own = format!("fx:det:{}{}", w.key, if alt { "_alt" } else { "" });
    if crate::viewmodel::has_pack_entry(&own) {
        return own;
    }
    if plasma_grenade_bolt(weapon, alt) && crate::viewmodel::has_pack_entry("fx:plasma_explosion") {
        return "fx:plasma_explosion".to_string();
    }
    if let Some(pw) = fx_partner(weapon) {
        let p = weapons::def(pw);
        for k in [format!("fx:det:{}{}", p.key, if alt { "_alt" } else { "" }), format!("fx:det:{}", p.key)] {
            if crate::viewmodel::has_pack_entry(&k) {
                return k;
            }
        }
    }
    own
}

/// The projectile whose Halo 2 visuals (pfx: contrails, glow sprites) a bolt draws: its own when the
/// pack has them, else its Halo 2 counterpart's by look. CE / Halo 3 / Reach Covenant bolts have no
/// visuals of their own yet, so they were bare 2D dots (user, 2026-10-30: the CE Needler's needles
/// were "just untextured pink dots").
fn fx_proj(weapon: usize, alt: bool, look: u8) -> &'static str {
    let own = proj_name(weapon, alt);
    if own.is_empty() || crate::viewmodel::has_projectile_visuals(own) {
        return own;
    }
    // Flame streams with no visuals of their own (Halo 3's Flamethrower: "flamethrower_stream")
    // burn with Halo CE's flame (user, 2026-11-07: "doesnt spit fire, just untextured orange balls").
    if own.contains("flame") && crate::viewmodel::has_projectile_visuals("ce_flame") {
        return "ce_flame";
    }
    // Halo 4 guns whose other barrel has visuals: the Boltshot's charged blast is particles only in
    // Halo 4; its pellets fly as its own bolts (user, 2026-11-13: "bolt shot doesnt fire anything when
    // charged").
    if weapons::def(weapon).key.starts_with("h4_") {
        let other = proj_name(weapon, !alt);
        if !other.is_empty() && crate::viewmodel::has_projectile_visuals(other) {
            return other;
        }
    }
    // The gun's Halo 2 effects partner's projectile (weapon "fx="): its tracer, bolt colour and glow,
    // when it fires the same kind of thing (the Concussion Rifle's partner is the Brute Shot for its
    // blast, but its bolts are plasma, not grenades).
    if let Some(pw) = fx_partner(weapon) {
        let palt = alt && weapons::def(pw).alt.is_some();
        let p = proj_name(pw, palt);
        let same = barrel_of(weapons::def(pw), palt).proj.as_ref().is_some_and(|pp| look_for(pp, palt) == look);
        if same && crate::viewmodel::has_projectile_visuals(p) {
            return p;
        }
    }
    let h2 = match look {
        look::NEEDLE => "needler_shard",
        look::PLASMA_BLUE => "plasma_rifle_bolt",
        look::PLASMA_RED => "brute_plasma_rifle_bolt",
        look::PLASMA_GREEN => "plasma_pistol_bolt",
        look::CHARGED => "plasma_pistol_charged_bolt",
        look::FUEL_ROD => "flak_bolt",
        look::ROCKET => "rocket",
        look::SPIKE_GRENADE => "grenade",
        // Bullets with no tracer of their own or their partner's (Halo 2's SMG has none): the
        // Battle Rifle's (user, 2026-10-30: "no bullets" from the Halo 3 / Reach Assault Rifles,
        // SMG, turret). Shotgun pellets stay bare, as in Halo.
        look::BULLET if (own.contains("bullet") || own.contains("spike")) && !own.contains("shotgun") && !own.contains("pellet") => "battle_rifle_bullet",
        _ => return own,
    };
    if crate::viewmodel::has_projectile_visuals(h2) { h2 } else { own }
}

/// Where a hitscan shot's visual tracer starts: near the gun rather than in your eye, so it can
/// be seen (Halo 2 shoots from the camera; a tracer from there is seen exactly end-on).
const TRACER_FORWARD: f32 = 0.6;
/// How far along the muzzle's line of sight a tracer starts (m).
const TRACER_MUZZLE: f32 = 0.8;
const TRACER_RIGHT: f32 = 0.12;
const TRACER_DOWN: f32 = 0.12;

struct Bolt {
    /// Its contrails and light volumes (trails.rs).
    vis: u64,
    weapon: usize,
    alt: bool,
    look: u8,
    pos: V3,
    vel: V3,
    age: f32,
    traveled: f32,
    target: Option<FieldInsHandle>,
    fuse: Option<f32>,
    stuck: Option<Stick>,
    /// The projectile's flight sound (rockets, Fuel Rod, Brute Shot, charged plasma), following it.
    hum: Option<u64>,
    /// A glow effect following it (Reach's Plasma Launcher bolts: the plasma grenade's).
    glow: Option<u64>,
    /// Halo 4's Sticky Detonator grenade: it sticks where it lands and waits for the next pull
    /// (detonate_tethered).
    tether: bool,
}

/// How long a tethered grenade waits for its pull (s).
const TETHER_SECS: f32 = 60.0;

/// The next pull of a tether weapon (Halo 4's Sticky Detonator): sets off its grenades still out
/// there. Returns whether there was one.
pub fn detonate_tethered(weapon: usize) -> bool {
    let Ok(mut world) = BOLT_WORLD.try_lock() else { return false };
    let mut any = false;
    for b in world.live.iter_mut().filter(|b| b.tether && b.weapon == weapon) {
        b.fuse = Some(0.0);
        any = true;
    }
    any
}

/// Reach's Plasma Launcher fires sticky plasma grenades ("plasma_launcher_grenade"): drawn with
/// Halo 2's armed plasma grenade glow and blowing up as its explosion. They borrowed the Fuel Rod's
/// (user, 2026-11-07: "plasma launcher also fires wrong bullets").
/// How much wider than its borrowed visuals a projectile is drawn: Halo 3's flame stream (0.61 m
/// wide) in Halo CE's thin flame. From behind Chief (the Flamethrower is carried in third person)
/// the stream is seen end-on: at CE's width it was one small flame at the muzzle.
fn vis_scale(weapon: usize, alt: bool) -> f32 {
    let own = proj_name(weapon, alt);
    if own.contains("flame") && own != "ce_flame" { 3.0 } else { 1.0 }
}

fn plasma_grenade_bolt(weapon: usize, alt: bool) -> bool {
    proj_name(weapon, alt).contains("plasma_launcher")
}

/// One of a projectile's sounds ("detonate", "bounce", "super", "flight"; the Plasma Pistol's
/// charged bolt has its own) at a point; `loud` for explosions heard across the field.
fn bolt_sound(b: &Bolt, what: &str, at: V3, loud: bool) {
    let key = format!("weapon:{}:{what}{}", weapons::def(b.weapon).key, if b.alt { "_alt" } else { "" });
    let (near, far) = if loud { (10.0, 160.0) } else { (3.0, 40.0) };
    crate::sound::play(&key, crate::sound::At::World { pos: at, near, far }, 1.0);
}

struct BoltBlast {
    pos: V3,
    radius: f32,
    look: u8,
    at: Instant,
}

struct BoltWorld {
    live: Vec<Bolt>,
    blasts: Vec<BoltBlast>,
    last_tick: Option<Instant>,
}

static BOLT_WORLD: Mutex<BoltWorld> = Mutex::new(BoltWorld { live: Vec::new(), blasts: Vec::new(), last_tick: None });
static BOLT_MARKERS: Mutex<Vec<BoltMarker>> = Mutex::new(Vec::new());

/// The physics space moved by `d` (origin.rs): grenades, projectiles and blasts move with it
/// (anything stuck to a character keeps its offset from it).
pub fn shift(d: V3) {
    if let Ok(mut g) = GRENADE_WORLD.lock() {
        for x in g.live.iter_mut() {
            x.pos = add(x.pos, d);
        }
        for b in g.blasts.iter_mut() {
            b.pos = add(b.pos, d);
        }
    }
    if let Ok(mut w) = BOLT_WORLD.lock() {
        for b in w.live.iter_mut() {
            b.pos = add(b.pos, d);
        }
        for b in w.blasts.iter_mut() {
            b.pos = add(b.pos, d);
        }
    }
}

/// Projectiles and recent blasts for the HUD. None if busy this frame.
pub fn bolt_markers() -> Option<Vec<BoltMarker>> {
    Some(BOLT_MARKERS.try_lock().ok()?.clone())
}

fn look_for(p: &Proj, alt: bool) -> u8 {
    let n = p.name.as_str();
    if alt || n.contains("charged") {
        look::CHARGED
    } else if n.contains("brute_plasma") || n.contains("plasma_rifle_red") || n.contains("concussion") {
        // Reach's Concussion Rifle fires magenta plasma bolts ("concussion_rifle_grenade"), not
        // grenades (user, 2026-10-31: "uses brute shot sounds and bullets").
        // Halo 3's Brute Plasma Rifle fires "plasma_rifle_red" bolts.
        look::PLASMA_RED
    } else if n.contains("plasma_pistol") {
        look::PLASMA_GREEN
    } else if n.contains("plasma") {
        look::PLASMA_BLUE
    } else if n.contains("needle") {
        look::NEEDLE
    } else if n.contains("rocket") || n.contains("missile") {
        // Halo 3's Missile Pod: "missile_pod_missile".
        look::ROCKET
    } else if n.contains("flak") {
        look::FUEL_ROD
    } else if n.contains("grenade") {
        look::SPIKE_GRENADE
    } else {
        look::BULLET
    }
}

fn barrel_of(w: &'static Weapon, alt: bool) -> &'static Barrel {
    if alt { w.alt.as_ref().unwrap_or(&w.barrel) } else { &w.barrel }
}

fn body_mid(b: &Body) -> V3 {
    [b.feet[0], b.feet[1] + b.height * 0.5, b.feet[2]]
}

/// A body's horizontal reach: its capsule, or its model box's half-width when that's wider (golems,
/// dragons, giants: their physics capsule is often a fraction of what you see).
fn reach_radius(b: &Body) -> f32 {
    b.bounds.map_or(b.radius, |(lo, hi)| b.radius.max(0.5 * (hi[0] - lo[0]).min(hi[2] - lo[2])))
}

/// The hostile closest to the aim direction inside the weapon's autoaim cone (homing projectiles).
fn pick_target(eye: V3, dir: V3, w: &Weapon, range: f32, bodies: &[Body]) -> Option<FieldInsHandle> {
    let cone = w.autoaim.0.max(8.0).to_radians().cos();
    let mut best: Option<(FieldInsHandle, f32)> = None;
    for b in bodies.iter().filter(|b| b.hostile) {
        let to = sub(body_mid(b), eye);
        let d = length(to);
        if d > range || d < 0.5 {
            continue;
        }
        let c = dot(scale(to, 1.0 / d), dir);
        if c >= cone && best.map_or(true, |(_, bc)| c > bc) && !blocked_toward(eye, body_mid(b), b) {
            best = Some((b.handle, c));
        }
    }
    best.map(|(h, _)| h)
}

/// Turns `cur` (unit) toward `want` (unit) by at most `max_rad`.
fn steer(cur: V3, want: V3, max_rad: f32) -> V3 {
    let c = dot(cur, want).clamp(-1.0, 1.0);
    let ang = c.acos();
    if ang <= max_rad || ang < 1e-4 {
        return want;
    }
    let k = max_rad / ang;
    normalize(add(scale(cur, 1.0 - k), scale(want, k))).unwrap_or(cur)
}

fn rand_range(r: (f32, f32)) -> f32 {
    r.0 + (r.1 - r.0).max(0.0) * rand01()
}

/// Damage to everything (hostile) around a point, including you, Halo-style.
fn blast(center: V3, dmg: &Damage, what: &str, stuck_to: Option<FieldInsHandle>, bodies: &[Body], game: f32) {
    let base = Weapon::mod_damage(dmg) * gun_scale() * game;
    // Your own blasts hurt you at the plain scale: the gun multiplier is for enemies.
    let base_self = Weapon::mod_damage(dmg) * damage_scale();
    let (r0, r1) = (dmg.radius.0.max(0.0), dmg.radius.1.max(dmg.radius.0).max(0.3));
    let falloff = |d: f32| if d <= r0 { 1.0 } else { (1.0 - (d - r0) / (r1 - r0).max(0.1)).clamp(0.0, 1.0) };
    let mut hit_any = false;
    for b in bodies.iter() {
        let stuck = stuck_to == Some(b.handle);
        let mid = body_mid(b);
        let d = if stuck { 0.0 } else { dist_to_body(center, b) };
        if d > r1 || (!stuck && blocked_toward(center, mid, b)) {
            continue;
        }
        let amount = base * falloff(d);
        if amount >= 1.0 {
            hit_any = true;
            hurt(b, amount, what, " [BLAST]", d);
        }
    }
    if !hit_any {
        log(&format!("BLAST: {what} exploded, no enemies in range"));
    }
    if SELF_DAMAGE {
        if let Ok(player) = unsafe { PlayerIns::local_player_mut() } {
            let p = &player.chr_ins.modules.physics.position;
            let mid = [p.0, p.1 + 0.9, p.2];
            let d = (length(sub(mid, center)) - 0.4).max(0.0);
            if d <= r1 && !blocked(center, mid) {
                let amount = base_self * falloff(d);
                if amount >= 1.0 {
                    let data = &mut player.chr_ins.modules.data;
                    data.hp = (data.hp - amount.round() as i32).max(1);
                    log(&format!("BLAST: your own {what} hit you for {:.0} at {:.1} m", amount, d));
                }
            }
        }
    }
    // Rocket jumps: the blast throws Chief (the gun's own jpt! push: rockets 8.4-9.1 m/s, Halo CE's 18).
    push_chief(center, dmg.accel, r0, r1, what);
    // Pots and barrels around it break (aggro::burst_world).
    if r1 >= 1.0 {
        crate::aggro::burst_world(center);
    }
}

/// Impact damage of a projectile in mod points (with the overcharged-bolt rule).
fn impact_amount(b: &Bolt, d: &Damage) -> f32 {
    let halo = if b.alt && b.look == look::CHARGED { OVERCHARGE_HALO_DAMAGE.max(d.amount()) } else { d.amount() };
    halo * crate::h2data::HALO_TO_MOD_DAMAGE * gun_scale() * game_mult(weapons::def(b.weapon))
}

enum After {
    Keep,
    Remove,
    Explode(V3, Option<FieldInsHandle>),
}

fn step_bolt(b: &mut Bolt, dt: f32, bodies: &[Body]) -> After {
    let w = weapons::def(b.weapon);
    let br = barrel_of(w, b.alt);
    let Some(p) = br.proj.as_ref() else { return After::Remove };
    b.age += dt;
    if b.age > if b.tether { TETHER_SECS } else { 20.0 } {
        return After::Remove;
    }
    if let Some(f) = b.fuse.as_mut() {
        *f -= dt;
        if *f <= 0.0 {
            return match &b.stuck {
                // A tethered grenade blows up where it is stuck, on a character too.
                Some(Stick::Chr { handle, .. }) if b.tether => After::Explode(b.pos, Some(*handle)),
                _ if b.tether => After::Explode(b.pos, None),
                Some(Stick::Chr { handle, .. }) => {
                    // A needle stuck in someone detonates in place.
                    if let (Some(det), Some(body)) = (p.det.as_ref(), bodies.iter().find(|x| x.handle == *handle)) {
                        hurt(body, Weapon::mod_damage(det) * gun_scale() * game_mult(w), &w.name, " [NEEDLE]", 0.0);
                    }
                    bolt_sound(b, "detonate", b.pos, false);
                    crate::fx::spawn(&det_effect(b.weapon, false), b.pos, [0.0, 1.0, 0.0]);
                    After::Remove
                }
                _ if p.det.as_ref().is_some_and(|d| d.radius.1 > 0.0) => After::Explode(b.pos, None),
                _ => After::Remove,
            };
        }
    }
    match &b.stuck {
        Some(Stick::Chr { handle, offset }) => {
            match chr_feet(*handle) {
                Some(feet) => b.pos = add(feet, *offset),
                None => return After::Remove,
            }
            return After::Keep;
        }
        Some(Stick::World) => return After::Keep,
        None => {}
    }

    // Motion: ballistic if the projectile feels gravity, otherwise steered at its current speed.
    // A falling projectile still follows its speed curve over distance and steers at its target:
    // Halo 3's flame stream slows from 36.6 to 6 m/s over its first 6 m and then drifts and burns
    // out to 13.7 m (at full speed it was gone in 0.37 s: only a flicker at the muzzle; user,
    // 2026-11-07: "doesnt spit fire"), and Reach's Plasma Launcher bolts (gravity 0.1) home.
    if p.gravity > 0.0 {
        let profile = (p.accel_range.1 > p.accel_range.0).then(|| {
            let k = ((b.traveled - p.accel_range.0) / (p.accel_range.1 - p.accel_range.0)).clamp(0.0, 1.0);
            p.speed.0 + (p.speed.1 - p.speed.0) * k
        });
        // Homing only for the Plasma Launcher's bolts: Reach's rockets lock onto vehicles alone.
        let guide = if plasma_grenade_bolt(b.weapon, b.alt) { p.guided.1.max(p.guided.0) } else { 0.0 };
        if profile.is_some() || guide > 0.0 {
            let speed = profile.filter(|s| *s > 0.0).unwrap_or_else(|| length(b.vel));
            let mut dir = normalize(b.vel).unwrap_or([0.0, 0.0, 1.0]);
            if guide > 0.0 {
                if let Some(t) = b.target.and_then(|h| bodies.iter().find(|x| x.handle == h)) {
                    if let Some(want) = normalize(sub(body_mid(t), b.pos)) {
                        dir = steer(dir, want, guide.to_radians() * dt);
                    }
                }
            }
            b.vel = scale(dir, speed);
        }
        b.vel[1] -= HALO_GRAVITY * p.gravity * dt;
    } else {
        let mut speed = if p.accel_range.1 > p.accel_range.0 {
            let k = ((b.traveled - p.accel_range.0) / (p.accel_range.1 - p.accel_range.0)).clamp(0.0, 1.0);
            p.speed.0 + (p.speed.1 - p.speed.0) * k
        } else {
            p.speed.0
        };
        if speed <= 0.0 {
            speed = 30.0;
        }
        let mut dir = normalize(b.vel).unwrap_or([0.0, 0.0, 1.0]);
        let guide = p.guided.1.max(p.guided.0);
        if guide > 0.0 {
            if let Some(t) = b.target.and_then(|h| bodies.iter().find(|x| x.handle == h)) {
                if let Some(want) = normalize(sub(body_mid(t), b.pos)) {
                    dir = steer(dir, want, guide.to_radians() * dt);
                }
            }
        }
        b.vel = scale(dir, speed);
    }

    let delta = scale(b.vel, dt);
    let len = length(delta);
    let Some(dir) = normalize(delta) else { return After::Keep };
    b.traveled += len;
    if p.range > 0.0 && b.traveled > p.range {
        return After::Remove;
    }

    let wall = cast(b.pos, delta);
    let wall_dist = wall.map(|h| length(sub(h, b.pos)));
    let mut best: Option<(usize, f32)> = None;
    for (i, body) in bodies.iter().enumerate() {
        if let Some(h) = ray_vs_body(b.pos, dir, len, body) {
            if best.map_or(true, |(_, e)| h.entry < e) {
                best = Some((i, h.entry));
            }
        }
    }
    // The bolt stopped on a character's own collision body.
    if best.is_none_or(|(_, e)| wall_dist.is_some_and(|wd| e > wd + 0.1)) {
        if let (Some(at), Some(wd)) = (wall, wall_dist) {
            if let Some(i) = body_at(at, bodies) {
                best = Some((i, wd));
            }
        }
    }
    if let Some((i, entry)) = best {
        if wall_dist.map_or(true, |wd| entry <= wd + 0.1) {
            let body = &bodies[i];
            let at = add(b.pos, scale(dir, entry));
            if let Some(imp) = p.impact.as_ref() {
                hurt(body, impact_amount(b, imp), &w.name, "", length(sub(at, b.pos)));
            }
            if p.flags & PROJ_SUPER_COMBINE != 0 {
                b.pos = at;
                b.stuck = Some(Stick::Chr { handle: body.handle, offset: sub(at, body.feet) });
                b.fuse = Some(rand_range(p.timer).max(0.1));
                return After::Keep;
            }
            if b.tether {
                b.pos = at;
                b.stuck = Some(Stick::Chr { handle: body.handle, offset: sub(at, body.feet) });
                bolt_sound(b, "bounce", at, false);
                log(&format!("SHOT: {} stuck to {} (pull again to set it off)", w.name, describe(body)));
                return After::Keep;
            }
            if p.det.is_some() {
                return After::Explode(at, Some(body.handle));
            }
            bolt_sound(b, "detonate", at, false);
            return After::Remove;
        }
    }
    let Some(hit) = wall else {
        b.pos = add(b.pos, delta);
        return After::Keep;
    };
    // Into the world: what the game breaks with a hit (pots, barrels) breaks (aggro::hit_world).
    crate::aggro::hit_world(hit, dir);
    if b.tether {
        b.pos = sub(hit, scale(dir, 0.04));
        b.stuck = Some(Stick::World);
        b.vel = [0.0; 3];
        bolt_sound(b, "bounce", hit, false);
        return After::Keep;
    }
    match p.timer_starts {
        // Bounces: the fuse starts at the first bounce (Brute Shot grenades).
        1 | 3 => {
            let n = surface_normal(b.pos, delta, hit, dir);
            if p.timer_starts == 3 || n[1] > 0.5 {
                if b.fuse.is_none() {
                    if p.timer.0 <= 0.0 {
                        return After::Explode(hit, None);
                    }
                    b.fuse = Some(rand_range(p.timer));
                }
            }
            let vn = dot(b.vel, n);
            if vn.abs() > 1.0 {
                bolt_sound(b, "bounce", hit, false);
            }
            b.vel = scale(sub(b.vel, scale(n, 2.0 * vn)), 0.5);
            b.pos = add(hit, scale(n, 0.06));
            After::Keep
        }
        // Needles stick where they land and go off after their timer.
        2 => {
            b.pos = hit;
            b.stuck = Some(Stick::World);
            if b.fuse.is_none() {
                b.fuse = Some(rand_range(p.timer).max(0.1));
            }
            After::Keep
        }
        _ => {
            if p.det.is_some() {
                After::Explode(sub(hit, scale(dir, 0.1)), None)
            } else {
                bolt_sound(b, "detonate", hit, false);
                After::Remove
            }
        }
    }
}

/// Running people over (user, 2026-11-14: "can we also add physics to vehicles (like running over
/// an enemy/npc actually damages/kills them?"): whoever stands in the vehicle's path (warthog.rs's
/// snapshot: where Torrent is, its heading and speed, the vehicle's size) while it goes faster than
/// SPLAT_MIN_SPEED is hit by it, harder the faster (about 12 m/s kills a soldier), and thrown off
/// their feet as by the Gravity Hammer (not bosses). Each once a second at most.
const SPLAT_MIN_SPEED: f32 = 5.0;
const SPLAT_DAMAGE: f32 = 520.0;

fn vehicle_hits(bodies: &[Body]) {
    static RECENT: Mutex<Vec<(FieldInsHandle, Instant)>> = Mutex::new(Vec::new());
    let Some(s) = crate::warthog::snapshot() else { return };
    let speed = s.speed.abs();
    if speed < SPLAT_MIN_SPEED {
        return;
    }
    let (half_len, half_w) = s.kind.half_size();
    let right = [s.fwd[2], 0.0, -s.fwd[0]];
    let sign = if s.speed >= 0.0 { 1.0 } else { -1.0 };
    let Ok(mut recent) = RECENT.try_lock() else { return };
    recent.retain(|(_, t)| t.elapsed().as_secs_f32() < 1.0);
    let mount = crate::warthog::torrent_handle();
    for b in bodies {
        // Not the vehicle itself: Torrent (its character ids vary: 8002 in the user's game, 2026-11-14,
        // which the splatter hit at 0.1 m), whoever stands right where it is.
        if b.npc_id == TORRENT_NPC_ID || (8000..8100).contains(&b.npc_id) || Some(b.handle) == mount || recent.iter().any(|(h, _)| *h == b.handle) {
            continue;
        }
        let d = sub(b.feet, s.pos);
        if (d[0] * d[0] + d[2] * d[2]).sqrt() < 0.8 {
            continue;
        }
        // Ahead in the direction of travel (the front half and a body's width beyond it).
        let along = (d[0] * s.fwd[0] + d[2] * s.fwd[2]) * sign;
        let lateral = (d[0] * right[0] + d[2] * right[2]).abs();
        if along < -half_len * 0.3 || along > half_len + b.radius || lateral > half_w + b.radius || d[1] < -1.5 || d[1] > 2.2 {
            continue;
        }
        recent.push((b.handle, Instant::now()));
        let amount = SPLAT_DAMAGE * ((speed - SPLAT_MIN_SPEED) / 7.0).clamp(0.2, 1.6);
        let max_hp = unsafe { b.ptr.as_ref() }.modules.data.max_hp;
        let fling = max_hp < 3000 && !crate::bossbar::in_fight(b.handle);
        log(&format!("SPLATTER: the {} hits {} at {speed:.1} m/s", s.kind.label(), describe(b)));
        KEEP_ONE.store(fling, Ordering::Relaxed);
        hit_body(b, along.max(0.0), "Splatter", amount, false);
        KEEP_ONE.store(false, Ordering::Relaxed);
        if fling {
            crate::aggro::fling(b.handle, body_mid(b), b.radius);
            if let Ok(mut p) = PENDING_FINISH.lock() {
                p.retain(|(h, _)| *h != b.handle);
                p.push((b.handle, Instant::now()));
            }
        }
    }
}

/// Run-over victims left at 1 HP for the engine's throw to kill them: if the throw doesn't land
/// (user, 2026-11-20: "vehicles lost thier ability to deal damage to enemies": the Banshee's victims
/// stayed at 1 HP), the mod's own damage ends them after FINISH_PENDING_SECS (no throw).
static PENDING_FINISH: Mutex<Vec<(FieldInsHandle, Instant)>> = Mutex::new(Vec::new());
const FINISH_PENDING_SECS: f32 = 0.8;

fn finish_pending(bodies: &[Body]) {
    let due: Vec<FieldInsHandle> = {
        let Ok(mut p) = PENDING_FINISH.try_lock() else { return };
        if p.is_empty() {
            return;
        }
        let due = p.iter().filter(|(_, t)| t.elapsed().as_secs_f32() >= FINISH_PENDING_SECS).map(|(h, _)| *h).collect();
        p.retain(|(_, t)| t.elapsed().as_secs_f32() < FINISH_PENDING_SECS);
        due
    };
    for h in due {
        let Some(b) = bodies.iter().find(|b| b.handle == h) else { continue };
        let hp = unsafe { b.ptr.as_ref() }.modules.data.hp;
        if hp > 0 && hp <= 1 {
            log(&format!("SPLATTER: {} still at its last HP (the throw didn't land): finished", describe(b)));
            damage(b, 1.0);
        }
    }
}

/// A melee blow that hit no one: the nearest breakable thing in reach in front (a pot, a crate)
/// takes a world hit (ladder::breakables_near; aggro::shot_world aimed at it).
fn melee_world(view: &View) {
    const REACH: f32 = 2.8;
    let Ok(player) = (unsafe { PlayerIns::local_player() }) else { return };
    let fwd = normalize([view.dir[0], 0.0, view.dir[2]]).unwrap_or([0.0, 0.0, 1.0]);
    let feet = [view.eye[0], view.eye[1] - 1.5, view.eye[2]];
    let target = crate::ladder::breakables_near(player, feet, REACH + 1.0).into_iter().find(|b| {
        let to = sub(b.pos, feet);
        let flat = (to[0] * to[0] + to[2] * to[2]).sqrt();
        flat <= REACH && (flat < 0.4 || (to[0] * fwd[0] + to[2] * fwd[2]) / flat > 0.5)
    });
    if let Some(b) = target {
        // At its middle (it stands on its placement point).
        let aim = [b.pos[0], b.pos[1] + 0.45, b.pos[2]];
        let from = add(view.eye, scale(fwd, 0.3));
        if let Some(dir) = normalize(sub(aim, from)) {
            log(&format!("MELEE: {} ({:.1} m) takes the blow", b.name, b.dist));
            crate::aggro::shot_world(from, dir);
        }
    }
}

fn bolts_tick(view: &View, bodies: &[Body], spawns: &[Spawn]) {
    let Ok(mut world) = BOLT_WORLD.lock() else { return };
    let now = Instant::now();
    let dt = world.last_tick.map_or(0.0, |t| now.duration_since(t).as_secs_f32()).clamp(0.0, 0.1);
    world.last_tick = Some(now);

    for s in spawns {
        let w = weapons::def(s.weapon);
        let br = barrel_of(w, s.alt);
        let Some(p) = br.proj.as_ref() else { continue };
        // A carried turret fires from its barrel, toward where the crosshair points.
        let (mut pos, dir) = match crate::viewmodel::carry_muzzle() {
            Some(m) => {
                let from = add(view.eye, m);
                let aim_at = add(view.eye, scale(s.dir, 40.0));
                (from, normalize(sub(aim_at, from)).unwrap_or(s.dir))
            }
            None => (add(view.eye, scale(s.dir, 0.5)), s.dir),
        };
        if let Some(hit) = cast(view.eye, sub(pos, view.eye)) {
            pos = sub(hit, scale(dir, 0.05));
        }
        let s = &Spawn { dir, ..*s };
        let speed = if p.speed.0 > 0.0 { p.speed.0 } else { 30.0 };
        let range = if p.range > 0.0 { p.range } else { 80.0 };
        // A bolt flies through boxes and barrels as the shots' ray does: what it would meet breaks,
        // a world hit sent along it as it leaves (explosives break things with their blast).
        if p.det.is_none() {
            let (hit, wall) = trace(view.eye, dir, range, bodies);
            if hit.as_ref().map_or(true, |(_, h)| h.entry > wall) {
                crate::aggro::shot_world(pos, dir);
            }
        }
        let target = if p.guided.1.max(p.guided.0) > 0.0 { pick_target(view.eye, s.dir, w, range, bodies) } else { None };
        let fuse = if p.timer_starts == 0 && p.timer.1 > 0.0 { Some(rand_range(p.timer)) } else { None };
        if world.live.len() >= MAX_BOLTS {
            let old = world.live.remove(0);
            if let Some(id) = old.hum {
                crate::sound::stop(id);
            }
            if let Some(id) = old.glow {
                crate::fx::end(id);
            }
            crate::trails::end(old.vis, None);
        }
        let flight = format!("weapon:{}:flight{}", w.key, if s.alt { "_alt" } else { "" });
        let hum = crate::sound::play_loop(&flight, crate::sound::At::World { pos, near: 3.0, far: 60.0 }, 0.9);
        let vis = crate::trails::new_id();
        crate::trails::bolt_scaled(vis, fx_proj(s.weapon, s.alt, look_for(p, s.alt)), pos, scale(s.dir, speed), vis_scale(s.weapon, s.alt));
        // The partners see it fly (net.rs: as a contrail along its path).
        crate::net::shot(fx_proj(s.weapon, s.alt, look_for(p, s.alt)), pos, add(pos, scale(s.dir, 60.0)), speed);
        world.live.push(Bolt {
            vis,
            weapon: s.weapon,
            alt: s.alt,
            look: look_for(p, s.alt),
            pos,
            vel: scale(s.dir, speed),
            age: 0.0,
            traveled: 0.0,
            target,
            fuse,
            stuck: None,
            hum,
            glow: plasma_grenade_bolt(s.weapon, s.alt).then(|| crate::fx::attach("fx:plasma_armed", pos, true)),
            tether: w.trigger == crate::h2data::Trigger::Tether && !s.alt,
        });
        if target.is_some() {
            log(&format!("SHOT: {} projectile homing on a target", w.name));
        }
    }

    let mut i = 0;
    while i < world.live.len() {
        let after = step_bolt(&mut world.live[i], dt, bodies);
        if let (After::Keep, Some(id)) = (&after, world.live[i].hum) {
            crate::sound::move_to(id, world.live[i].pos);
        }
        if let (After::Keep, Some(id)) = (&after, world.live[i].glow) {
            crate::fx::move_to(id, world.live[i].pos);
        }
        {
            let b = &world.live[i];
            match &after {
                After::Keep => crate::trails::bolt_scaled(b.vis, fx_proj(b.weapon, b.alt, b.look), b.pos, b.vel, vis_scale(b.weapon, b.alt)),
                After::Remove => crate::trails::end(b.vis, Some(b.pos)),
                After::Explode(at, _) => crate::trails::end(b.vis, Some(*at)),
            }
        }
        if !matches!(after, After::Keep) {
            if let Some(id) = world.live[i].hum {
                crate::sound::stop(id);
            }
            if let Some(id) = world.live[i].glow {
                crate::fx::end(id);
            }
        }
        match after {
            After::Keep => i += 1,
            After::Remove => {
                world.live.remove(i);
            }
            After::Explode(at, stuck_to) => {
                let b = world.live.remove(i);
                let w = weapons::def(b.weapon);
                if let Some(det) = barrel_of(w, b.alt).proj.as_ref().and_then(|p| p.det.as_ref()) {
                    bolt_sound(&b, "detonate", at, det.radius.1 > 1.5);
                    crate::fx::spawn(&det_effect(b.weapon, b.alt), at, [0.0, 1.0, 0.0]);
                    blast(at, det, &w.name, stuck_to, bodies, game_mult(w));
                    world.blasts.push(BoltBlast { pos: at, radius: det.radius.1.max(0.5), look: b.look, at: now });
                }
            }
        }
    }

    // Needler supercombine: enough needles in one target explode together.
    let mut counts: Vec<(FieldInsHandle, usize, u32)> = Vec::new();
    for b in &world.live {
        if let Some(Stick::Chr { handle, .. }) = &b.stuck {
            let need = barrel_of(weapons::def(b.weapon), b.alt).proj.as_ref().map_or(0, |p| p.super_count);
            match counts.iter_mut().find(|c| c.0 == *handle) {
                Some(c) => c.1 += 1,
                None => counts.push((*handle, 1, need)),
            }
        }
    }
    for (handle, n, need) in counts {
        if need == 0 || (n as u32) < need {
            continue;
        }
        let Some(first) = world.live.iter().position(|b| matches!(&b.stuck, Some(Stick::Chr { handle: h, .. }) if *h == handle)) else {
            continue;
        };
        let wi = world.live[first].weapon;
        let w = weapons::def(wi);
        let alt = world.live[first].alt;
        let center = bodies.iter().find(|b| b.handle == handle).map_or(world.live[first].pos, body_mid);
        for b in world.live.iter().filter(|b| matches!(&b.stuck, Some(Stick::Chr { handle: h, .. }) if *h == handle)) {
            crate::trails::end(b.vis, Some(b.pos));
        }
        world.live.retain(|b| !matches!(&b.stuck, Some(Stick::Chr { handle: h, .. }) if *h == handle));
        if let Some(sup) = barrel_of(w, alt).proj.as_ref().and_then(|p| p.sup.as_ref()) {
            log(&format!("NEEDLER: supercombine ({n} needles)"));
            let key = format!("weapon:{}:super{}", w.key, if alt { "_alt" } else { "" });
            crate::sound::play(&key, crate::sound::At::World { pos: center, near: 6.0, far: 100.0 }, 1.0);
            crate::fx::spawn(&det_effect(wi, alt), center, [0.0, 1.0, 0.0]);
            blast(center, sup, "Needler supercombine", Some(handle), bodies, game_mult(w));
            world.blasts.push(BoltBlast { pos: center, radius: sup.radius.1.max(1.0), look: look::NEEDLE, at: now });
        }
    }

    world.blasts.retain(|b| now.duration_since(b.at).as_secs_f32() < BLAST_SHOW_SECS);
    if let Ok(mut m) = BOLT_MARKERS.try_lock() {
        m.clear();
        for b in &world.live {
            m.push(BoltMarker {
                pos: b.pos,
                dir: normalize(b.vel).unwrap_or([0.0, 0.0, 1.0]),
                look: b.look,
                age: b.age,
                blast: 0.0,
                fx: crate::viewmodel::has_projectile_visuals(fx_proj(b.weapon, b.alt, b.look)),
            });
        }
        for x in &world.blasts {
            m.push(BoltMarker { pos: x.pos, dir: [0.0, 1.0, 0.0], look: x.look, age: now.duration_since(x.at).as_secs_f32(), blast: x.radius, fx: false });
        }
    }
}

// ---- Motion tracker (Halo 2: moving characters within range) ----

/// A contact for the HUD: metres to the right and forward of where you look, and whether hostile.
#[derive(Clone, Copy)]
pub struct Blip {
    pub right: f32,
    pub fwd: f32,
    pub hostile: bool,
}

/// Faster than this (m/s) shows on the tracker. Halo's own threshold is 0.09 m/s, but Elden Ring
/// characters sway while idle, so this is a little higher.
const TRACKER_MIN_SPEED: f32 = 0.25;
const TRACKER_RANGE: f32 = 24.4;
const TRACKER_MAX_HEIGHT: f32 = 10.0;
/// A contact stays on the tracker this long after it stops moving.
const TRACKER_HOLD_SECS: f32 = 1.0;

struct Seen {
    handle: FieldInsHandle,
    pos: V3,
    at: Instant,
    moved_at: Option<Instant>,
}

static TRACKER_SEEN: Mutex<Vec<Seen>> = Mutex::new(Vec::new());
static BLIPS: Mutex<Vec<Blip>> = Mutex::new(Vec::new());

/// Tracker contacts for the HUD. None if busy this frame.
pub fn blips() -> Option<Vec<Blip>> {
    Some(BLIPS.try_lock().ok()?.clone())
}

fn tracker_tick(view: &View, bodies: &[Body]) {
    let Ok(mut seen) = TRACKER_SEEN.try_lock() else { return };
    let now = Instant::now();
    let right = CAMERA
        .try_lock()
        .ok()
        .and_then(|c| *c)
        .and_then(|c| normalize([c.right[0], 0.0, c.right[2]]));
    let Some(fwd) = normalize([view.dir[0], 0.0, view.dir[2]]) else { return };
    let right = right.unwrap_or([fwd[2], 0.0, -fwd[0]]);
    let mut out = Vec::new();
    let mut next = Vec::new();
    for b in bodies {
        let rel = sub(b.feet, view.eye);
        let flat = (rel[0] * rel[0] + rel[2] * rel[2]).sqrt();
        if flat > TRACKER_RANGE || rel[1].abs() > TRACKER_MAX_HEIGHT {
            continue;
        }
        // Speed is measured over at least a quarter second so position jitter doesn't count.
        let prev = seen.iter().find(|s| s.handle == b.handle);
        let mut moved_at = prev.and_then(|s| s.moved_at);
        let (mut pos, mut at) = (b.feet, now);
        if let Some(s) = prev {
            let dt = now.duration_since(s.at).as_secs_f32();
            if dt < 0.25 {
                (pos, at) = (s.pos, s.at);
            } else if length(sub(b.feet, s.pos)) / dt > TRACKER_MIN_SPEED {
                moved_at = Some(now);
            }
        }
        if moved_at.is_some_and(|t| now.duration_since(t).as_secs_f32() < TRACKER_HOLD_SECS) {
            out.push(Blip { right: dot(rel, right), fwd: dot(rel, fwd), hostile: b.hostile });
        }
        next.push(Seen { handle: b.handle, pos, at, moved_at });
    }
    *seen = next;
    if let Ok(mut bl) = BLIPS.try_lock() {
        *bl = out;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(feet: V3, radius: f32, height: f32, bounds: Option<(V3, V3)>) -> Body {
        Body {
            ptr: NonNull::dangling(),
            handle: unsafe { std::mem::zeroed() },
            feet,
            radius,
            height,
            phys_height: height,
            bounds,
            hostile: true,
            npc_id: 0,
            team: 7,
            player: None,
        }
    }

    /// A mounted boss: the physics capsule is the horse (2.2 m), the rider sits up to 4.5 m.
    /// A shot at the rider's chest from 20 m passes over the capsule but enters the model box.
    #[test]
    fn rider_above_the_capsule_is_hit_through_the_model_box() {
        let lo = [-1.0, 0.0, -2.0];
        let hi = [1.0, 4.5, 2.0];
        let capsule_only = body([0.0, 0.0, 0.0], 0.9, 2.2, None);
        let boxed = body([0.0, 0.0, 0.0], 0.9, 4.5, Some((lo, hi)));
        let eye = [0.0, 3.6, -20.0];
        let dir = [0.0, 0.0, 1.0];
        let high = [eye[0], 3.6, eye[2]];
        assert!(ray_vs_body(high, dir, 40.0, &capsule_only).is_none(), "capsule alone misses the rider");
        let h = ray_vs_body(eye, dir, 40.0, &boxed).expect("box hit");
        assert!((h.entry - 18.0).abs() < 0.01, "enters the box's front face at 18 m, got {}", h.entry);
        assert!(h.height_frac < 1.0 - HEAD_FRACTION, "chest height isn't the head ({})", h.height_frac);
        let head = ray_vs_body([0.0, 4.2, -20.0], dir, 40.0, &boxed).expect("head hit");
        assert!(head.height_frac >= 1.0 - HEAD_FRACTION, "the rider's head counts as the head ({})", head.height_frac);
        // A shot past the box's side misses.
        assert!(ray_vs_body([1.6, 3.6, -20.0], dir, 40.0, &boxed).is_none());
    }

    /// A collision hit on a human's body just outside the mod's capsule counts as hitting them;
    /// a hit on a wall a few metres away doesn't.
    #[test]
    fn collision_hit_on_a_body_counts() {
        let human = body([0.0, 0.0, 2.0], 0.3, 1.8, None);
        assert!(on_body([0.0, 1.2, 1.4], &human).is_some(), "0.6 m from the axis at chest height");
        assert!(on_body([0.0, 1.2, -1.0], &human).is_none(), "3 m away");
        assert!(on_body([0.0, 2.6, 2.0], &human).is_none(), "well above the head");
        let bodies = vec![human];
        assert_eq!(body_at([0.2, 1.0, 1.6], &bodies), Some(0));
    }

    #[test]
    fn distance_to_a_boxed_body_uses_the_box() {
        let b = body([0.0, 0.0, 0.0], 0.5, 4.0, Some(([-1.0, 0.0, -2.5], [1.0, 4.0, 2.5])));
        // 3 m in front of the horse's nose: 0.5 m from the box, 2.5 m from the capsule.
        let d = dist_to_body([0.0, 1.0, 3.0], &b);
        assert!((d - 0.5).abs() < 1e-4, "{d}");
    }
}
