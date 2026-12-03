//! Invaders and the Mimic Tear as Spartans (user, 2026-11-20: "invaders that can invade you. can we
//! make them other spartans that can also shoot at you?", "when an invader comes for the halo 3
//! multiplayer announcer to say the 'slayer' sound", "mimic tear boss too").
//!
//! Each frame on the game thread: the invaders and the Mimic Tear (the boss whose health bar is named
//! so) are tracked: where they stand, which way they face, how fast they move. Just before drawing,
//! their Elden Ring models are hidden (as Torrent's for the Warthog); the viewmodel pass draws a Halo
//! Spartan or Elite in their place, in red, holding a gun of its own game (viewmodel.rs actor_draw).
//! A new invader brings the Halo 3 announcer's "Slayer". They stay targets: the mod's own hiding
//! doesn't count as unseen (combat.rs).
//!
//! Who is an invader: Elden Ring's invader character types (Bloody Fingers, Recusants, Duelists, their
//! NPC kinds) in any character list, and whoever carries a red name tag (the game's tag over a hostile
//! phantom). Two NPC invaders the user fought were drawn as themselves (user, 2026-11-20: "i also
//! fought two different invaders and they were still regular npcs"): the mod looked in the player
//! list only, and nothing else was ever in it. Characters that look like phantoms are logged once
//! ("INVADERS: seen ...") to learn more.
//!
//! They shoot at Chief (fire_tick): in range, with a clear line from the gun to him, in bursts at
//! their gun's rate of fire; each round a roll to hit (better up close, worse far away or while he
//! moves fast); hits do the gun's own Halo damage (shield first) when the shot gets there.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use eldenring::cs::{CSFeManImp, ChrIns, ChrType, FieldInsHandle, PlayerIns, WorldChrMan};
use fromsoftware_shared::FromStatic;

use crate::log;

type V3 = [f32; 3];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Invader,
    Mimic,
    /// A co-op partner (Seamless Co-op: another player in the world, not an invader): a Spartan in
    /// blue with Halo's green ally arrow and their name over their head (user, 2026-11-21: "we're
    /// testing multiplayer right now and no spartan models loaded"; 2026-11-20: "make the others appear
    /// with the green arrow that allies in halo have").
    Ally,
    /// Another Halo Ring player on the other side of an invasion (pvp.rs): drawn in red like an
    /// invader, moving, aiming and shooting as their own mod says (net.rs, as a partner); hits on them
    /// go to their mod (their Chief's Halo shield and body), not to a shield kept here.
    Rival,
}

impl Kind {
    /// A person in the session (a partner or a rival), not one of the game's characters.
    pub fn is_player(self) -> bool {
        matches!(self, Kind::Ally | Kind::Rival)
    }
}

/// One Spartan to draw.
#[derive(Clone, Copy, Debug)]
pub struct ActorView {
    pub handle: FieldInsHandle,
    pub kind: Kind,
    /// Feet (physics position).
    pub feet: [f32; 3],
    /// Facing for the renderer: Halo models face +X, so the angle of [cos, 0, sin].
    pub yaw: f32,
    /// Ground speed (m/s), smoothed.
    pub speed: f32,
    /// Its velocity (m/s, smoothed): which way it runs (forward, back, strafing) and whether it's in
    /// the air.
    pub vel: [f32; 3],
    /// The gun to draw in its hands when known (a co-op partner's own, net.rs).
    pub held: Option<usize>,
    /// How it moves, settled (GAIT_*): which animation plays. Sideways is along cross(up, facing).
    pub gait: u8,
    /// Crouching (a co-op partner, net.rs): the crouched animations.
    pub crouch: bool,
    /// Seconds since it was first seen (the animations' clock).
    pub t: f32,
    /// Which Spartan or Elite it is drawn as (random, kept while it lives: viewmodel.rs actor_draw).
    pub pick: u32,
    /// Its shield lighting up (0 none .. 2 the shield breaking): hit, broken, recharging.
    pub flare: f32,
    /// Dead: seconds since (its body falls and lies there; no gun).
    pub dead: Option<f32>,
}

struct Track {
    handle: FieldInsHandle,
    pick: u32,
    last: [f32; 3],
    at: Instant,
    speed: f32,
    since: Instant,
    /// Its gun (weapon index), once the models are loaded; `gun_known` once asked.
    gun: Option<usize>,
    gun_known: bool,
    /// Facing Chief while it fights him (renderer angle), turned smoothly.
    aim_yaw: Option<f32>,
    /// A clear line from its gun to Chief, and when that was last checked.
    sees: bool,
    sight_at: Option<Instant>,
    /// Blocked checks in a row.
    blocked: u8,
    /// Since it saw Chief this time (it takes a moment to open fire).
    engaged: bool,
    next_shot: Option<Instant>,
    burst_left: u32,
    /// Smoothed velocity (m/s).
    vel: V3,
    /// The gait playing, the one waiting to, since when; the animation clock (its own pace by speed,
    /// so a changing speed doesn't jump the cycle).
    gait: u8,
    gait_next: u8,
    gait_since: Instant,
    anim_t: f32,
    /// Halo vitality in Halo points, as a multiplayer Spartan's: shield first, then body.
    shield: f32,
    body: f32,
    /// The last hit (the shield waits after it), the last shield hit (its flare), when the shield
    /// broke (the pop).
    last_hit: Option<Instant>,
    flare_at: Option<Instant>,
    popped_at: Option<Instant>,
    /// Facing as last drawn (a body falls from there).
    yaw: f32,
    /// Drawn as an Elite (its war cry), and when it may cry next.
    elite: bool,
    /// The Mimic Tear: a boss, its own health (not a Spartan's shield and body).
    mimic: bool,
    /// What it is (allies neither shoot nor take a Spartan's damage).
    kind: Kind,
    next_cry: Option<Instant>,
}

/// A dead invader's body on the ground (user, 2026-11-21: "when they die they just disappear", "i
/// would ideally like a body on the ground ... like multiplayer").
#[derive(Clone, Copy)]
struct Corpse {
    handle: FieldInsHandle,
    kind: Kind,
    pick: u32,
    feet: V3,
    yaw: f32,
    /// The pose's clock when it died (frozen there).
    t: f32,
    since: Instant,
}
static CORPSES: Mutex<Vec<Corpse>> = Mutex::new(Vec::new());
/// Bodies stay this long, the newest this many.
const CORPSE_SECS: f32 = 120.0;
const MAX_CORPSES: usize = 8;

/// Halo 3 multiplayer vitality (user, 2026-11-21: "i feel like they die really fast ... i would
/// ideally like ... an accurate fight.. like where you can see the shield break"): shield 70, body
/// 45; the shield recharges as Chief's does (5 s after the last hit, empty to full in 2 s), body
/// health after 10 s, in 5 s.
const SHIELD_MAX: f32 = 70.0;
const BODY_MAX: f32 = 45.0;
const SHIELD_STUN_SECS: f32 = 5.0;
const SHIELD_RECHARGE_SECS: f32 = 2.0;
const BODY_STUN_SECS: f32 = 10.0;
const BODY_RECHARGE_SECS: f32 = 5.0;
/// Gaits (ActorView::gait): standing, running forward, backward, sideways (along cross(up, facing)
/// and against it), in the air.
pub const GAIT_IDLE: u8 = 0;
pub const GAIT_FRONT: u8 = 1;
pub const GAIT_BACK: u8 = 2;
pub const GAIT_SIDE_POS: u8 = 3;
pub const GAIT_SIDE_NEG: u8 = 4;
pub const GAIT_AIR: u8 = 5;
/// A new gait plays once it has held this long (network positions arrive in steps: the run flickered
/// on and off; user, 2026-11-21: "fix the walking animations"); running starts above the first
/// speed and stops below the second (m/s).
const GAIT_SETTLE_SECS: f32 = 0.18;
const RUN_START: f32 = 1.0;
const RUN_STOP: f32 = 0.5;
/// The run cycle plays at its own pace at this speed (m/s).
const RUN_REF: f32 = 5.0;

/// How long a hit's flare and the break's pop light the shield.
const FLARE_SECS: f32 = 0.35;
const POP_SECS: f32 = 0.6;

static TRACKS: Mutex<Vec<Track>> = Mutex::new(Vec::new());
/// The co-op partners' names by character (Steam names from the session), and the Steam IDs of
/// every other player's character (partners and rivals).
static ALLY_NAMES: Mutex<Vec<(FieldInsHandle, String)>> = Mutex::new(Vec::new());
static ALLY_IDS: Mutex<Vec<(FieldInsHandle, u64)>> = Mutex::new(Vec::new());
/// Players whose mod said they died (pvp.rs): not drawn standing until they live again (their game
/// can still show them a moment), and when.
static DOWN: Mutex<Vec<(u64, Instant)>> = Mutex::new(Vec::new());
/// Test (cooptest "pvp rival"): one of the game's characters stands in for another player (Steam ID
/// pvp::FAKE_ID, net.rs's loopback answers for them).
static TEST_RIVAL: Mutex<Option<FieldInsHandle>> = Mutex::new(None);

/// Where another player stands here (feet), by Steam ID: their mod's positions are relative to it
/// (net.rs).
pub fn ally_feet(steam_id: u64) -> Option<V3> {
    let views = VIEWS.try_lock().ok()?;
    let by_id = ALLY_IDS.try_lock().ok().and_then(|ids| ids.iter().find(|(_, id)| *id == steam_id).map(|(h, _)| *h));
    if let Some(h) = by_id {
        if let Some(a) = views.iter().find(|a| a.handle == h && a.dead.is_none()) {
            return Some(a.feet);
        }
    }
    // A single other player: theirs (the session's IDs and the game's characters didn't pair up).
    let mut players = views.iter().filter(|a| a.kind.is_player() && a.dead.is_none());
    match (players.next(), players.next()) {
        (Some(a), None) => Some(a.feet),
        _ => None,
    }
}

/// The Steam ID of another player's character (partner or rival).
pub fn ally_steam_id(h: FieldInsHandle) -> Option<u64> {
    ALLY_IDS.try_lock().ok()?.iter().find(|(x, _)| *x == h).map(|(_, id)| *id)
}

/// Another player's character by their Steam ID.
pub fn player_handle(steam_id: u64) -> Option<FieldInsHandle> {
    ALLY_IDS.try_lock().ok()?.iter().find(|(_, id)| *id == steam_id).map(|(h, _)| *h)
}

fn kind_of(h: FieldInsHandle) -> Option<Kind> {
    VIEWS.try_lock().ok()?.iter().find(|a| a.handle == h && a.dead.is_none()).map(|a| a.kind)
}

/// This character is another player on the other side (their Steam ID): the mod's hits on them go
/// to their mod (combat.rs).
pub fn rival_steam_id(h: FieldInsHandle) -> Option<u64> {
    (kind_of(h)? == Kind::Rival).then(|| ally_steam_id(h)).flatten()
}

/// This character is another person in the session (partner or rival): never the target of the
/// game's own attacks from this mod (aggro.rs), never hurt here (their game keeps their health).
pub fn session_player(h: FieldInsHandle) -> bool {
    ALLY_IDS.try_lock().is_ok_and(|ids| ids.iter().any(|(x, _)| *x == h)) || kind_of(h).is_some_and(Kind::is_player)
}

/// A hit of Chief's landed on a rival: their shield lights up here (their mod takes the damage).
pub fn rival_hit(h: FieldInsHandle) {
    let now = Instant::now();
    let Ok(mut tracks) = TRACKS.try_lock() else { return };
    if let Some(tr) = tracks.iter_mut().find(|t| t.handle == h && t.kind == Kind::Rival) {
        tr.last_hit = Some(now);
        if tr.shield > 0.0 {
            tr.flare_at = Some(now);
        }
    }
}

/// Another player's mod said they died (pvp.rs): their Spartan falls where it stood.
pub fn player_died(steam_id: u64) {
    let now = Instant::now();
    if let Ok(mut d) = DOWN.lock() {
        d.retain(|(id, _)| *id != steam_id);
        d.push((steam_id, now));
    }
    let Some(h) = player_handle(steam_id) else { return };
    let Ok(mut tracks) = TRACKS.lock() else { return };
    if let Some(i) = tracks.iter().position(|t| t.handle == h) {
        let tr = tracks.remove(i);
        log(&format!("INVADERS: player {steam_id} died: their Spartan falls"));
        lay_down(&tr, tr.kind, now);
    }
}

/// Down: their mod said they died, and hasn't said they live since (or a moment hasn't passed).
pub fn player_down(steam_id: u64) -> bool {
    let Ok(mut d) = DOWN.try_lock() else { return false };
    d.retain(|(id, t)| {
        let alive_again = t.elapsed().as_secs_f32() > 3.0 && crate::net::remote(*id).is_some_and(|r| !r.dead);
        !alive_again && t.elapsed().as_secs_f32() < 120.0
    });
    d.iter().any(|(id, _)| *id == steam_id)
}

/// Another player's character's Steam ID, from its session entry (PlayerIns.session_manager_player
/// _entry: two pointers, then the Steam ID), when that ID is one of the session's other players.
fn session_steam_id(p: &PlayerIns, others: &[u64]) -> Option<u64> {
    let field = std::ptr::addr_of!(p.session_manager_player_entry) as usize;
    let entry = crate::rtti::read_usize(field)?;
    let id = crate::rtti::read_usize(entry + 0x10)? as u64;
    others.contains(&id).then_some(id)
}

/// Co-op partners to mark on the HUD: over their head (world position) and their name.
pub fn allies() -> Vec<(V3, String)> {
    let Ok(v) = VIEWS.try_lock() else { return Vec::new() };
    let names = ALLY_NAMES.try_lock().map(|n| n.clone()).unwrap_or_default();
    v.iter()
        .filter(|a| a.kind == Kind::Ally && a.dead.is_none())
        .map(|a| {
            let name = names.iter().find(|(h, _)| *h == a.handle).map_or_else(String::new, |(_, n)| n.clone());
            ([a.feet[0], a.feet[1] + 2.15, a.feet[2]], name)
        })
        .collect()
}

/// A stable pick from a name (the same Spartan for the same friend every time; never an Elite).
fn name_pick(name: &str) -> u32 {
    let mut h: u32 = 2166136261;
    for b in name.bytes() {
        h = (h ^ b as u32).wrapping_mul(16777619);
    }
    let h = h % 1_000_000;
    if h % 5 == 0 { h + 1 } else { h }
}
static VIEWS: Mutex<Vec<ActorView>> = Mutex::new(Vec::new());
/// Invaders the announcer has called, and when it last did.
static ANNOUNCED: Mutex<Vec<FieldInsHandle>> = Mutex::new(Vec::new());
static LAST_SLAYER: Mutex<Option<Instant>> = Mutex::new(None);
/// Test (cooptest "invader"): characters treated as invaders.
static TEST: Mutex<Vec<FieldInsHandle>> = Mutex::new(Vec::new());
/// Shots on their way to Chief: when they land, Halo points, what fired them.
static INCOMING: Mutex<Vec<(Instant, f32, String)>> = Mutex::new(Vec::new());
/// Chief's last position, when, and his smoothed speed.
static CHIEF_LAST: Mutex<Option<(V3, Instant, f32)>> = Mutex::new(None);
/// The announcer at most this often (s): a party of invaders is one "Slayer".
const SLAYER_GAP_SECS: f32 = 20.0;

/// How far an invader shoots at Chief from (m).
const ENGAGE_RANGE: f32 = 45.0;
/// Its guns' Halo damage on Chief, scaled (Halo's AI hits softer than a player).
const INVADER_DAMAGE_SCALE: f32 = 0.75;
/// Seconds between seeing Chief and the first shot.
const REACTION_SECS: (f32, f32) = (0.7, 1.4);
/// Seconds between bursts.
const BURST_PAUSE_SECS: (f32, f32) = (0.9, 2.0);
/// How often the line of sight is checked (s).
const SIGHT_CHECK_SECS: f32 = 0.25;
/// How fast it turns to face Chief (radians per second).
const AIM_TURN_RATE: f32 = 7.0;
/// It fires only when facing Chief within this (radians).
const FIRE_CONE: f32 = 0.35;

pub fn is_invader(t: ChrType) -> bool {
    matches!(
        t,
        ChrType::BloodyFinger | ChrType::FesteringBloodyFinger | ChrType::Recusant | ChrType::BloodyFingerNpc | ChrType::RecusantNpc | ChrType::Duelist
    )
}

/// The Spartans to draw now (render thread).
pub fn views() -> Vec<ActorView> {
    VIEWS.try_lock().map(|v| v.clone()).unwrap_or_default()
}

/// The mod hides this character's own model (it is drawn as a Spartan): still a target.
pub fn hidden_by_mod(h: FieldInsHandle) -> bool {
    VIEWS.try_lock().is_ok_and(|v| v.iter().any(|a| a.handle == h))
}

/// Test (cooptest "invader dummy [metres]"): a stand-in invader on the ground that far ahead of Chief
/// (default 8), facing him; "invader off" removes it and the marked ones.
static DUMMY: Mutex<Option<(V3, f32)>> = Mutex::new(None);
/// The stand-in's pick (which body and gun: viewmodel.rs actor_body), when the test gives one.
static DUMMY_PICK: Mutex<Option<u32>> = Mutex::new(None);

/// The stand-in's handle (all zero: no character has it).
fn dummy_handle() -> FieldInsHandle {
    unsafe { std::mem::zeroed() }
}

pub fn test(args: &[&str]) {
    match args {
        ["dummy", rest @ ..] => {
            let ahead = rest.first().and_then(|x| x.parse::<f32>().ok()).unwrap_or(8.0);
            if let Ok(mut p) = DUMMY_PICK.lock() {
                *p = rest.get(1).and_then(|x| x.parse::<u32>().ok());
            }
            if let Ok(mut t) = TRACKS.lock() {
                t.retain(|t| t.handle != dummy_handle());
            }
            let Ok(player) = (unsafe { PlayerIns::local_player() }) else { return };
            let feet = pos_of(&player.chr_ins);
            let Some(cam) = crate::combat::camera_snap() else { return };
            let l = (cam.fwd[0] * cam.fwd[0] + cam.fwd[2] * cam.fwd[2]).sqrt().max(1e-3);
            let f = [cam.fwd[0] / l, 0.0, cam.fwd[2] / l];
            let at = add_v(feet, scale(f, ahead));
            let ground = crate::combat::ground_below([at[0], feet[1] + 2.0, at[2]]).unwrap_or(at);
            // Facing back at Chief (renderer angle: Halo models face +X).
            let yaw = (-f[2]).atan2(-f[0]);
            if let Ok(mut d) = DUMMY.lock() {
                *d = Some((ground, yaw));
            }
            log(&format!("INVADERS TEST: a stand-in invader {ahead:.1} m ahead at {ground:.1?}"));
        }
        ["off"] => {
            if let Ok(mut d) = DUMMY.lock() {
                *d = None;
            }
            if let Ok(mut t) = TEST.lock() {
                t.clear();
            }
            log("INVADERS TEST: stand-in and marked invaders cleared");
        }
        ["human"] => mark_nearest(true),
        _ => mark_nearest(false),
    }
}

/// Test (cooptest "pvp rival" / "pvp off"): the nearest human character stands in for another
/// player on the other side (Steam ID pvp::FAKE_ID), or none.
pub fn set_test_rival(on: bool) {
    let pick = on.then(|| {
        let player = unsafe { PlayerIns::local_player() }.ok()?;
        let wcm = unsafe { WorldChrMan::instance() }.ok()?;
        let me = player.chr_ins.field_ins_handle;
        let here = pos_of(&player.chr_ins);
        wcm.chr_inses_by_distance
            .iter()
            .map(|e| unsafe { e.chr_ins.as_ref() })
            .filter(|c| c.field_ins_handle != me && c.modules.data.hp > 0 && !(8000..8100).contains(&c.npc_id))
            .filter(|c| !crate::combat::MELINA_NPC_IDS.contains(&c.npc_id) && c.npc_id != 100)
            // A human first (built like a player), else whoever is nearest.
            .map(|c| (length(sub(pos_of(c), here)) + if c.npc_id == 0 { 0.0 } else { 1000.0 }, c.field_ins_handle, c.team_type))
            .filter(|(d, ..)| d % 1000.0 < 60.0)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(d, h, t)| (d % 1000.0, h, t))
    });
    let pick = pick.flatten();
    if let Ok(mut t) = TEST_RIVAL.lock() {
        *t = pick.map(|p| p.1);
    }
    if let Ok(mut d) = DOWN.lock() {
        d.clear();
    }
    match (on, pick) {
        (true, Some((d, h, team))) => log(&format!("PVP TEST: the character {d:.1} m away (team {team}, {h}) stands in for a rival player")),
        (true, None) => log("PVP TEST: nobody within 60 m to stand in for a rival"),
        _ => log("PVP TEST: stand-in rival cleared"),
    }
}

/// Test: the nearest hostile-looking character (not the player, not Torrent; a human when `human`)
/// becomes an invader.
fn mark_nearest(human: bool) {
    let Ok(player) = (unsafe { PlayerIns::local_player() }) else { return };
    let Ok(wcm) = (unsafe { WorldChrMan::instance() }) else { return };
    let me = player.chr_ins.field_ins_handle;
    let here = pos_of(&player.chr_ins);
    let best = wcm
        .chr_inses_by_distance
        .iter()
        .map(|e| unsafe { e.chr_ins.as_ref() })
        .filter(|c| c.field_ins_handle != me && c.modules.data.hp > 0 && c.npc_id != 8000 && c.npc_id != 1000 && c.npc_id != 100)
        .filter(|c| !human || c.npc_id == 0)
        .map(|c| (length(sub(pos_of(c), here)), c.field_ins_handle, c.npc_id, c.team_type))
        .filter(|(d, ..)| *d < 60.0)
        .min_by(|a, b| a.0.total_cmp(&b.0));
    match best {
        Some((d, h, npc, team)) => {
            if let Ok(mut t) = TEST.lock() {
                t.push(h);
            }
            log(&format!("INVADERS TEST: npc {npc} (team {team}) {d:.1} m away treated as an invader ({h})"));
        }
        None => log("INVADERS TEST: nobody within 60 m"),
    }
}

/// Facing from the physics orientation: the nose is local -Z, its yaw 2 atan2(q.y, q.w)
/// (movement.rs face_view); as the renderer's angle (models face +X).
fn draw_yaw(c: &ChrIns) -> f32 {
    let q = &c.modules.physics.orientation;
    let h = 2.0 * q.1.atan2(q.3);
    (-h.cos()).atan2(-h.sin())
}

fn pos_of(c: &ChrIns) -> V3 {
    let p = &c.modules.physics.position;
    [p.0, p.1, p.2]
}

/// Characters that look like phantoms or players (an unusual character type, a phantom look, a name
/// tag), once each: what a real NPC invader looks like to the mod.
fn note_seen(c: &ChrIns, why: &str) {
    static SEEN: Mutex<Vec<FieldInsHandle>> = Mutex::new(Vec::new());
    let Ok(mut seen) = SEEN.try_lock() else { return };
    if seen.contains(&c.field_ins_handle) || seen.len() >= 96 {
        return;
    }
    seen.push(c.field_ins_handle);
    log(&format!(
        "INVADERS: seen {} ({why}): type {:?}, npc {}, param {}, team {}, phantom look {}, hp {}/{}",
        c.field_ins_handle,
        c.chr_type,
        c.npc_id,
        c.npc_param_id,
        c.team_type,
        c.phantom_param_override,
        c.modules.data.hp,
        c.modules.data.max_hp
    ));
}

/// Adds a character once (the list holds pointers into the game's sets, valid this frame).
fn add(found: &mut Vec<(*const ChrIns, Kind)>, c: &ChrIns, kind: Kind, me: Option<FieldInsHandle>) {
    if Some(c.field_ins_handle) == me || found.iter().any(|(f, _)| unsafe { (**f).field_ins_handle } == c.field_ins_handle) {
        return;
    }
    found.push((c as *const ChrIns, kind));
}

/// Game thread, every frame.
pub fn tick() {
    let Ok(wcm) = (unsafe { WorldChrMan::instance() }) else {
        if let Ok(mut v) = VIEWS.lock() {
            v.clear();
        }
        return;
    };
    let me = unsafe { PlayerIns::local_player() }.ok().map(|p| p.chr_ins.field_ins_handle);
    let mut found: Vec<(*const ChrIns, Kind)> = Vec::new();
    // Invader types, wherever the game keeps them: player-type invaders in the player set, NPC
    // invaders in the map sets.
    // The session's other players (Steam names and IDs), by their place in the game's player data.
    let others: Vec<crate::coop::Player> = crate::coop::session().map_or(Vec::new(), |s| {
        let mut p: Vec<_> = s.players.into_iter().filter(|p| !p.local && p.steam_id != 0).collect();
        p.sort_by_key(|p| p.game_data_index);
        p
    });
    let other_ids: Vec<u64> = others.iter().map(|p| p.steam_id).collect();
    // Other players' characters: each by the Steam ID on its session entry; those without one are
    // paired with the session's players left over, in order.
    let mut paired: Vec<(FieldInsHandle, u64)> = Vec::new();
    let mut unpaired: Vec<FieldInsHandle> = Vec::new();
    for p in wcm.player_chr_set.characters() {
        let c = &p.chr_ins;
        let h = c.field_ins_handle;
        if Some(h) == me {
            continue;
        }
        note_seen(c, "player set");
        match session_steam_id(p, &other_ids) {
            Some(id) => paired.push((h, id)),
            // Not a session player: an invader type is one of the game's own (as before).
            None if is_invader(c.chr_type) => add(&mut found, c, Kind::Invader, me),
            None => unpaired.push(h),
        }
    }
    let mut left: Vec<u64> = other_ids.iter().copied().filter(|id| !paired.iter().any(|(_, x)| x == id)).collect();
    for h in unpaired {
        if !left.is_empty() {
            paired.push((h, left.remove(0)));
        } else if let Some(c) = wcm.player_chr_set.characters().map(|p| &p.chr_ins).find(|c| c.field_ins_handle == h) {
            // No session (or more characters than players): a partner as before.
            if c.modules.data.hp > 0 {
                add(&mut found, c, Kind::Ally, me);
            }
        }
    }
    // Test (cooptest "pvp rival"): a character of the game's stands in for a rival player.
    let test_rival = TEST_RIVAL.try_lock().ok().and_then(|t| *t);
    if let Some(h) = test_rival {
        paired.retain(|(x, _)| *x != h);
        paired.push((h, crate::pvp::FAKE_ID));
    }
    for (h, id) in &paired {
        let c = wcm
            .player_chr_set
            .characters()
            .map(|p| &p.chr_ins)
            .find(|c| c.field_ins_handle == *h)
            .or_else(|| (Some(*h) == test_rival).then(|| wcm.chr_ins_by_handle(h)).flatten());
        let Some(c) = c else { continue };
        if c.modules.data.hp > 0 && !player_down(*id) {
            // Rival: one of you is the invader (pvp.rs); partners otherwise.
            let kind = if crate::pvp::hostile(*id, is_invader(c.chr_type)) { Kind::Rival } else { Kind::Ally };
            add(&mut found, c, kind, me);
        }
    }
    if let Ok(mut n) = ALLY_NAMES.try_lock() {
        *n = paired
            .iter()
            .enumerate()
            .map(|(i, (h, id))| (*h, others.iter().find(|p| p.steam_id == *id).map_or_else(|| format!("Player {}", i + 2), |p| p.name.clone())))
            .collect();
    }
    if let Ok(mut ids) = ALLY_IDS.try_lock() {
        *ids = paired;
    }
    let look = |c: &ChrIns, found: &mut Vec<(*const ChrIns, Kind)>| {
        let odd = !matches!(c.chr_type, ChrType::Npc | ChrType::Local | ChrType::Unk7 | ChrType::BloodstainGhost | ChrType::BonfireGhost | ChrType::MessageGhost);
        if odd || c.phantom_param_override >= 0 {
            note_seen(c, if odd { "character type" } else { "phantom look" });
        }
        // A hostile human with a phantom's look: an NPC invader whatever its character type.
        let phantom_foe = c.phantom_param_override >= 0 && c.npc_id == 0 && crate::combat::hostile_team(c.team_type);
        if (is_invader(c.chr_type) || phantom_foe) && c.modules.data.hp > 0 {
            add(found, c, Kind::Invader, me);
        }
    };
    for e in wcm.chr_inses_by_distance.iter() {
        look(unsafe { e.chr_ins.as_ref() }, &mut found);
    }
    for set in wcm.chr_sets.iter().flatten() {
        for c in set.characters() {
            look(c, &mut found);
        }
    }
    for c in wcm.summon_buddy_chr_set.characters() {
        look(c, &mut found);
    }
    let find = |h: &FieldInsHandle| -> Option<&ChrIns> {
        wcm.chr_ins_by_handle(h)
            .or_else(|| wcm.chr_inses_by_distance.iter().map(|e| unsafe { e.chr_ins.as_ref() }).find(|c| c.field_ins_handle == *h))
            .or_else(|| wcm.player_chr_set.characters().map(|p| &p.chr_ins).find(|c| c.field_ins_handle == *h))
    };
    if let Ok(t) = TEST.try_lock() {
        for h in t.iter() {
            if let Some(c) = find(h) {
                add(&mut found, c, Kind::Invader, me);
            }
        }
    }
    if let Ok(fe) = unsafe { CSFeManImp::instance() } {
        // The game's red name tags (a hostile phantom's name over its head).
        for t in fe.friendly_chr_tag_displays.iter() {
            if t.role_name_color == 2 && !t.field_ins_handle.is_empty() {
                if let Some(c) = find(&t.field_ins_handle) {
                    note_seen(c, "red name tag");
                    if c.modules.data.hp > 0 {
                        add(&mut found, c, Kind::Invader, me);
                    }
                }
            }
        }
        for tag in fe.frontend_values.friendly_chr_tag_data.iter() {
            if tag.role_name_color == 2 && !tag.field_ins_handle.is_empty() {
                if let Some(c) = find(&tag.field_ins_handle) {
                    note_seen(c, "red name tag (shown)");
                    if c.modules.data.hp > 0 {
                        add(&mut found, c, Kind::Invader, me);
                    }
                }
            }
        }
        for tag in fe.frontend_values.boss_list_tag_data.iter() {
            if tag.chr_name.to_string().contains("Mimic Tear") {
                if let Some(c) = find(&tag.field_ins_handle) {
                    let h = c.field_ins_handle;
                    found.retain(|(f, _)| unsafe { (**f).field_ins_handle } != h);
                    found.push((c as *const ChrIns, Kind::Mimic));
                }
            }
        }
    }

    // Who to draw this frame: handle, kind, feet, facing, character id, description.
    let mut seen: Vec<(FieldInsHandle, Kind, V3, f32, i32, String)> = Vec::new();
    for (cp, kind) in found {
        let c = unsafe { &*cp };
        if c.modules.data.hp > 0 && (kind != Kind::Invader || appeared(c)) {
            let desc = format!("npc {} (type {:?}, param {}, team {})", c.npc_id, c.chr_type, c.npc_param_id, c.team_type);
            seen.push((c.field_ins_handle, kind, pos_of(c), draw_yaw(c), c.npc_id, desc));
        }
    }
    // Test (cooptest "invader dummy"): a stand-in invader where the test put it.
    if let Some((feet, yaw)) = DUMMY.try_lock().ok().and_then(|d| *d) {
        seen.push((dummy_handle(), Kind::Invader, feet, yaw, -1, "test dummy".into()));
    }

    let now = Instant::now();
    let chief = chief_state(now);
    let Ok(mut tracks) = TRACKS.try_lock() else { return };
    let mut views = Vec::new();
    for (h, kind, feet, yaw0, npc, desc) in seen {
        let tr = match tracks.iter_mut().position(|t| t.handle == h) {
            Some(i) => &mut tracks[i],
            None => {
                log(&format!("INVADERS: {kind:?} {desc} drawn as a Spartan"));
                let ally_name = kind.is_player().then(|| ALLY_NAMES.try_lock().ok().and_then(|n| n.iter().find(|(x, _)| *x == h).map(|(_, s)| s.clone()))).flatten();
                let pick = match (DUMMY_PICK.try_lock().ok().and_then(|p| *p), ally_name) {
                    (Some(p), _) if h == dummy_handle() => p,
                    (_, Some(name)) => name_pick(&name),
                    _ if kind.is_player() => name_pick(&desc),
                    _ => (crate::combat::rand01() * 1_000_000.0) as u32,
                };
                tracks.push(Track {
                    handle: h,
                    pick,
                    last: feet,
                    at: now,
                    speed: 0.0,
                    since: now,
                    gun: None,
                    gun_known: false,
                    aim_yaw: None,
                    sees: false,
                    sight_at: None,
                    blocked: 0,
                    engaged: false,
                    next_shot: None,
                    burst_left: 0,
                    vel: [0.0; 3],
                    gait: GAIT_IDLE,
                    gait_next: GAIT_IDLE,
                    gait_since: now,
                    anim_t: 0.0,
                    shield: SHIELD_MAX,
                    body: BODY_MAX,
                    last_hit: None,
                    flare_at: None,
                    popped_at: None,
                    yaw: yaw0,
                    elite: false,
                    next_cry: None,
                    mimic: kind == Kind::Mimic,
                    kind,
                });
                tracks.last_mut().unwrap()
            }
        };
        // A player can change sides (they invade, or leave an invasion): the kind follows.
        if tr.kind != kind && tr.kind.is_player() && kind.is_player() {
            log(&format!("INVADERS: {desc} is now {kind:?}"));
            tr.kind = kind;
        }
        let dt = now.duration_since(tr.at).as_secs_f32();
        if dt > 0.0 {
            let inst = if dt < 0.5 { scale(sub(feet, tr.last), 1.0 / dt) } else { [0.0; 3] };
            let k = (dt * 4.0).min(1.0);
            for i in 0..3 {
                tr.vel[i] += (inst[i].clamp(-30.0, 30.0) - tr.vel[i]) * k;
            }
            tr.speed = (tr.vel[0] * tr.vel[0] + tr.vel[2] * tr.vel[2]).sqrt();
        }
        tr.last = feet;
        tr.at = now;
        let mut view = ActorView {
            handle: h,
            kind,
            feet,
            yaw: yaw0,
            speed: tr.speed,
            vel: tr.vel,
            held: None,
            gait: GAIT_IDLE,
            crouch: false,
            t: now.duration_since(tr.since).as_secs_f32(),
            pick: tr.pick,
            flare: 0.0,
            dead: None,
        };
        // Another player: the gun in their hands and where they aim, from their mod (net.rs).
        if kind.is_player() {
            if let Some(r) = ally_steam_id(h).and_then(crate::net::remote) {
                view.held = crate::h2data::weapon_index(&r.weapon);
                view.crouch = r.crouch;
                if r.aim[0].abs() + r.aim[2].abs() > 0.05 {
                    let want = r.aim[2].atan2(r.aim[0]);
                    let from = tr.aim_yaw.unwrap_or(view.yaw);
                    let step = 12.0 * dt.clamp(0.0, 0.1);
                    let y = from + angle_to(from, want).clamp(-step, step);
                    tr.aim_yaw = Some(y);
                    view.yaw = y;
                }
            }
        }
        if kind == Kind::Rival {
            // Their shield and body as their mod last said (it takes the hits): the break's pop and
            // sound here when it goes down.
            if let Some(r) = ally_steam_id(h).and_then(crate::net::remote) {
                let shield = r.shield * SHIELD_MAX;
                if tr.shield > 0.0 && shield <= 0.0 {
                    tr.popped_at = Some(now);
                    crate::sound::play("ui:shield_depleted", crate::sound::At::World { pos: add_v(feet, [0.0, 1.2, 0.0]), near: 3.0, far: 40.0 }, 0.8);
                    log(&format!("INVADERS: rival {desc}'s shield is down"));
                }
                tr.shield = shield;
                tr.body = r.body * BODY_MAX;
            }
        } else {
            recharge(tr, now, dt);
        }
        view.flare = flare(tr, now);
        // Its gun, once the models are loaded; the Mimic Tear's follows Chief's as he switches.
        if !tr.gun_known || kind == Kind::Mimic {
            if let Some((body, gun)) = crate::viewmodel::actor_loadout(&view) {
                if !tr.gun_known || tr.gun != gun {
                    log(&format!("INVADERS: {desc} is {body} with {}", gun.map_or("no gun".to_string(), |g| crate::weapons::def(g).name.clone())));
                }
                tr.gun = gun;
                tr.gun_known = true;
                tr.elite = body.contains("elite");
            }
        }
        // The game's invaders and the Mimic Tear shoot here; players shoot from their own game.
        if let (Some(ch), true) = (chief, matches!(kind, Kind::Invader | Kind::Mimic)) {
            fire_tick(tr, &mut view, ch, now, dt);
        }
        tr.yaw = view.yaw;
        settle_gait(tr, &mut view, now, dt);
        views.push(view);
        if matches!(kind, Kind::Invader | Kind::Rival) {
            announce_invader(h, npc);
        }
    }
    // Killed some other way (the game's own damage, a fall): their body too.
    let gone: Vec<FieldInsHandle> = tracks
        .iter()
        .filter(|t| matches!(t.kind, Kind::Invader | Kind::Rival | Kind::Ally) && !views.iter().any(|v| v.handle == t.handle) && now.duration_since(t.at).as_secs_f32() < 1.0)
        .filter(|t| find(&t.handle).is_some_and(|c| c.modules.data.hp <= 0))
        .map(|t| t.handle)
        .collect();
    for h in gone {
        if let Some(i) = tracks.iter().position(|t| t.handle == h) {
            let tr = tracks.remove(i);
            log(&format!("INVADERS: {h} ({:?}) died (not from the mod's damage): its body stays", tr.kind));
            lay_down(&tr, tr.kind, now);
        }
    }
    tracks.retain(|t| views.iter().any(|v| v.handle == t.handle) || now.duration_since(t.at).as_secs_f32() < 5.0);
    drop(tracks);
    // The bodies on the ground.
    if let Ok(mut c) = CORPSES.try_lock() {
        c.retain(|b| b.since.elapsed().as_secs_f32() < CORPSE_SECS);
        for b in c.iter() {
            views.push(ActorView {
                handle: b.handle,
                kind: b.kind,
                feet: b.feet,
                yaw: b.yaw,
                speed: 0.0,
                vel: [0.0; 3],
                held: None,
                gait: GAIT_IDLE,
                crouch: false,
                t: b.t,
                pick: b.pick,
                flare: 0.0,
                dead: Some(b.since.elapsed().as_secs_f32()),
            });
        }
    }
    if let Ok(mut v) = VIEWS.try_lock() {
        *v = views;
    }
    land_shots(now);
}

/// An invader has fully arrived: Elden Ring fades it in with its summoning effect; the Spartan
/// takes over once the game shows it whole (or after APPEAR_MAX_SECS), not over the arrival (user,
/// 2026-11-21: "invader spawns but its super buggy").
const APPEAR_MAX_SECS: f32 = 6.0;
static APPEARED: Mutex<Vec<FieldInsHandle>> = Mutex::new(Vec::new());
static ARRIVING: Mutex<Vec<(FieldInsHandle, Instant)>> = Mutex::new(Vec::new());

fn appeared(c: &ChrIns) -> bool {
    let h = c.field_ins_handle;
    let Ok(mut done) = APPEARED.try_lock() else { return false };
    if done.contains(&h) {
        return true;
    }
    let Ok(mut arriving) = ARRIVING.try_lock() else { return false };
    let since = match arriving.iter().find(|(x, _)| *x == h) {
        Some((_, t)) => *t,
        None => {
            arriving.push((h, Instant::now()));
            Instant::now()
        }
    };
    let whole = c.chr_flags1c5.enable_render() && c.opacity_keyframes_multiplier >= 0.95;
    let waited = since.elapsed().as_secs_f32();
    if whole || waited > APPEAR_MAX_SECS {
        log(&format!("INVADERS: {h} has arrived ({}): drawn as a Spartan now", if whole { format!("shown whole after {waited:.1} s") } else { "still fading after the wait".to_string() }));
        done.push(h);
        arriving.retain(|(x, _)| *x != h);
        if done.len() > 64 {
            done.remove(0);
        }
        return true;
    }
    false
}

/// Which way it moves against its facing (with hysteresis), held a moment before it plays; the run
/// cycle's clock advanced by its speed.
fn settle_gait(tr: &mut Track, view: &mut ActorView, now: Instant, dt: f32) {
    let v = tr.vel;
    let fwd = [view.yaw.cos(), 0.0, view.yaw.sin()];
    // cross(up, fwd) = (fwd.z, 0, -fwd.x)
    let side = [fwd[2], 0.0, -fwd[0]];
    let vf = v[0] * fwd[0] + v[2] * fwd[2];
    let vs = v[0] * side[0] + v[2] * side[2];
    let moving = tr.gait != GAIT_IDLE && tr.gait != GAIT_AIR;
    let run = tr.speed > if moving { RUN_STOP } else { RUN_START };
    let want = if v[1].abs() > 3.0 {
        GAIT_AIR
    } else if !run {
        GAIT_IDLE
    } else if vf.abs() >= vs.abs() * 0.8 {
        if vf >= 0.0 { GAIT_FRONT } else { GAIT_BACK }
    } else if vs >= 0.0 {
        GAIT_SIDE_POS
    } else {
        GAIT_SIDE_NEG
    };
    if want != tr.gait_next {
        tr.gait_next = want;
        tr.gait_since = now;
    }
    if want != tr.gait && (want == GAIT_AIR || now.duration_since(tr.gait_since).as_secs_f32() >= GAIT_SETTLE_SECS) {
        tr.gait = want;
    }
    let rate = if matches!(tr.gait, GAIT_FRONT | GAIT_BACK | GAIT_SIDE_POS | GAIT_SIDE_NEG) { (tr.speed / RUN_REF).clamp(0.5, 1.6) } else { 1.0 };
    tr.anim_t += dt.clamp(0.0, 0.1) * rate;
    view.gait = tr.gait;
    view.t = tr.anim_t;
}

/// The shield and body come back after a while without hits, as Chief's do.
fn recharge(tr: &mut Track, now: Instant, dt: f32) {
    let since = tr.last_hit.map_or(f32::MAX, |t| now.duration_since(t).as_secs_f32());
    let dt = dt.clamp(0.0, 0.25);
    if since > SHIELD_STUN_SECS && tr.shield < SHIELD_MAX {
        if tr.shield <= 0.0 {
            crate::sound::play("ui:shield_charge", crate::sound::At::World { pos: add_v(tr.last, [0.0, 1.2, 0.0]), near: 3.0, far: 30.0 }, 0.7);
        }
        tr.shield = (tr.shield + SHIELD_MAX / SHIELD_RECHARGE_SECS * dt).min(SHIELD_MAX);
    }
    if since > BODY_STUN_SECS && tr.body < BODY_MAX {
        tr.body = (tr.body + BODY_MAX / BODY_RECHARGE_SECS * dt).min(BODY_MAX);
    }
}

/// How brightly its shield shows: a hit's flare, the break's pop, a faint shimmer while it charges.
fn flare(tr: &Track, now: Instant) -> f32 {
    let ago = |t: Option<Instant>| t.map_or(f32::MAX, |t| now.duration_since(t).as_secs_f32());
    let pop = ago(tr.popped_at);
    let hit = ago(tr.flare_at);
    let since = ago(tr.last_hit);
    let mut f: f32 = 0.0;
    if pop < POP_SECS {
        f = f.max(2.0 * (1.0 - pop / POP_SECS));
    }
    if hit < FLARE_SECS && tr.shield > 0.0 {
        f = f.max(0.9 * (1.0 - hit / FLARE_SECS));
    }
    if since > SHIELD_STUN_SECS && tr.shield > 0.0 && tr.shield < SHIELD_MAX {
        f = f.max(0.35 + 0.15 * (since * 12.0).sin());
    }
    f
}

/// A hit on an invader drawn as a Spartan (combat.rs damage: Halo points). None if it isn't one
/// (the game's own HP then); else whether it died.
pub fn take_hit(h: FieldInsHandle, points: f32) -> Option<bool> {
    let now = Instant::now();
    let Ok(mut tracks) = TRACKS.try_lock() else { return None };
    let i = tracks.iter().position(|t| t.handle == h && t.kind == Kind::Invader)?;
    let tr = &mut tracks[i];
    let points = points.max(0.0);
    let before = tr.shield;
    let to_shield = points.min(tr.shield);
    tr.shield -= to_shield;
    tr.body = (tr.body - (points - to_shield)).max(0.0);
    tr.last_hit = Some(now);
    if before > 0.0 {
        tr.flare_at = Some(now);
    }
    let at = add_v(tr.last, [0.0, 1.2, 0.0]);
    if before > 0.0 && tr.shield <= 0.0 {
        tr.popped_at = Some(now);
        crate::sound::play("ui:shield_depleted", crate::sound::At::World { pos: at, near: 3.0, far: 40.0 }, 0.8);
        log(&format!("INVADERS: {h}'s shield is down"));
    }
    let dead = tr.body <= 0.0;
    log(&format!(
        "INVADERS: {h} hit for {points:.1} Halo points -> shield {:.1} body {:.1}{}",
        tr.shield,
        tr.body,
        if dead { "  ** dead **" } else { "" }
    ));
    if dead {
        let tr = tracks.remove(i);
        // Its gun on the ground, as in multiplayer.
        if let Some(gun) = tr.gun {
            crate::pickups::drop_gun(gun, [tr.last[0], tr.last[1] + 0.3, tr.last[2]]);
        }
        let kind = VIEWS.try_lock().ok().and_then(|v| v.iter().find(|a| a.handle == h).map(|a| a.kind)).unwrap_or(Kind::Invader);
        lay_down(&tr, kind, now);
    }
    Some(dead)
}

/// Its body falls where it stood and stays.
fn lay_down(tr: &Track, kind: Kind, now: Instant) {
    // At its feet. Only one killed in the air looks for the ground, from just above its feet: a ray
    // from 1.5 m up met its own body and the corpse lay in the air at head height (user, 2026-11-21:
    // "dying is super buggy too").
    let feet = if tr.vel[1].abs() < 2.0 {
        tr.last
    } else {
        let from = add_v(tr.last, [0.0, 0.2, 0.0]);
        crate::combat::cast(from, [0.0, -30.0, 0.0]).unwrap_or(tr.last)
    };
    if let Ok(mut c) = CORPSES.try_lock() {
        c.push(Corpse { handle: tr.handle, kind, pick: tr.pick, feet, yaw: tr.yaw, t: now.duration_since(tr.since).as_secs_f32(), since: now });
        while c.len() > MAX_CORPSES {
            c.remove(0);
        }
    }
}

/// Chief: his chest and how fast he moves (m/s).
#[derive(Clone, Copy)]
struct Chief {
    chest: V3,
    speed: f32,
}

/// Chief while he can be shot (alive, in the world).
fn chief_state(now: Instant) -> Option<Chief> {
    let player = unsafe { PlayerIns::local_player() }.ok()?;
    if player.chr_ins.modules.data.hp <= 0 || crate::death::view().is_some() {
        return None;
    }
    let feet = pos_of(&player.chr_ins);
    let mut last = CHIEF_LAST.try_lock().ok()?;
    let speed = match *last {
        Some((p, t, s)) => {
            let dt = now.duration_since(t).as_secs_f32();
            if dt > 0.0 && dt < 0.5 {
                let v = (((feet[0] - p[0]).powi(2) + (feet[2] - p[2]).powi(2)).sqrt() / dt).min(40.0);
                s + (v - s) * (dt * 6.0).min(1.0)
            } else {
                s
            }
        }
        None => 0.0,
    };
    *last = Some((feet, now, speed));
    Some(Chief { chest: [feet[0], feet[1] + 1.2, feet[2]], speed })
}

fn rand_in((a, b): (f32, f32)) -> f32 {
    a + (b - a) * crate::combat::rand01()
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add_v(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: V3, k: f32) -> V3 {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn length(a: V3) -> f32 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

/// Where its shots start: the drawn gun's muzzle, else in front of its chest.
fn muzzle(v: &ActorView) -> V3 {
    if let Some(m) = crate::viewmodel::actor_muzzle(v.handle) {
        return m;
    }
    [v.feet[0] + v.yaw.cos() * 0.5, v.feet[1] + 1.35, v.feet[2] + v.yaw.sin() * 0.5]
}

/// The signed turn (radians, within half a turn) from `from` to `to`.
fn angle_to(from: f32, to: f32) -> f32 {
    let mut d = (to - from) % std::f32::consts::TAU;
    if d > std::f32::consts::PI {
        d -= std::f32::consts::TAU;
    } else if d < -std::f32::consts::PI {
        d += std::f32::consts::TAU;
    }
    d
}

/// One invader's fighting this frame: it faces Chief while it sees him, and fires bursts at him.
fn fire_tick(tr: &mut Track, view: &mut ActorView, ch: Chief, now: Instant, dt: f32) {
    let Some(wi) = tr.gun else { return };
    let to = sub(ch.chest, add_v(view.feet, [0.0, 1.3, 0.0]));
    let dist = length(to);
    let lose = |tr: &mut Track| {
        tr.engaged = false;
        tr.aim_yaw = None;
    };
    if dist > ENGAGE_RANGE {
        tr.sees = false;
        lose(tr);
        return;
    }
    // A clear line from its head to Chief (checked a few times a second; lost after two blocked
    // checks in a row). Not from the drawn gun: turning to face him moved the muzzle behind a ledge,
    // then it turned back and saw him again, every check.
    if tr.sight_at.map_or(true, |t| now.duration_since(t).as_secs_f32() >= SIGHT_CHECK_SECS) {
        tr.sight_at = Some(now);
        let flat = {
            let l = (to[0] * to[0] + to[2] * to[2]).sqrt().max(1e-3);
            [to[0] / l, 0.0, to[2] / l]
        };
        let from = add_v(add_v(view.feet, [0.0, 1.5, 0.0]), scale(flat, 0.8));
        let line = sub(ch.chest, from);
        let len = length(line);
        let clear = match crate::combat::cast(from, line) {
            Some(hit) => length(sub(hit, from)) >= len - 0.7,
            None => true,
        };
        tr.blocked = if clear { 0 } else { tr.blocked.saturating_add(1) };
        let was = tr.sees;
        tr.sees = clear || (was && tr.blocked < 2);
        if tr.sees != was {
            log(&format!("INVADERS: {} {} Chief ({dist:.1} m)", tr.handle, if tr.sees { "sees" } else { "lost sight of" }));
        }
    }
    if !tr.sees {
        lose(tr);
        return;
    }
    // It faces him.
    let want = to[2].atan2(to[0]);
    let from_yaw = tr.aim_yaw.unwrap_or(view.yaw);
    let yaw = from_yaw + angle_to(from_yaw, want).clamp(-AIM_TURN_RATE * dt.clamp(0.0, 0.1), AIM_TURN_RATE * dt.clamp(0.0, 0.1));
    tr.aim_yaw = Some(yaw);
    view.yaw = yaw;
    // An Elite's war cry when it sees Chief, and now and then while it fights him.
    if tr.elite && tr.next_cry.is_none_or(|t| now >= t) {
        if !tr.engaged || tr.next_cry.is_some() {
            elite_cry(view.feet);
        }
        tr.next_cry = Some(now + Duration::from_secs_f32(rand_in(ELITE_CRY_SECS)));
    }
    if !tr.engaged {
        tr.engaged = true;
        tr.next_shot = Some(now + Duration::from_secs_f32(rand_in(REACTION_SECS)));
        tr.burst_left = 0;
    }
    if tr.next_shot.is_some_and(|t| now < t) || angle_to(yaw, want).abs() > FIRE_CONE {
        return;
    }
    let w = crate::weapons::def(wi);
    let b = &w.barrel;
    let rof = b.rof.1.max(b.rof.0).max(0.5);
    let auto = rof >= 4.0;
    if tr.burst_left == 0 {
        tr.burst_left = if auto { 3 + (crate::combat::rand01() * 6.0) as u32 } else { 1 + (crate::combat::rand01() * 3.0) as u32 };
    }
    shoot(view, wi, ch, dist, now);
    tr.burst_left -= 1;
    let gap = if tr.burst_left == 0 {
        rand_in(BURST_PAUSE_SECS)
    } else if auto {
        1.0 / rof
    } else {
        (1.0 / rof).max(0.45) + crate::combat::rand01() * 0.25
    };
    tr.next_shot = Some(now + Duration::from_secs_f32(gap));
}

/// Seconds between an Elite's war cries while it fights.
const ELITE_CRY_SECS: (f32, f32) = (14.0, 26.0);

/// The Elites' "Wort! Wort! Wort!" (user, 2026-11-21: "can we make elites say the famous 'wort wort
/// wort' when the invader is an elite"): one of Reach's two takes (sounds_quotes.bin, converter
/// Quotes.EliteWort), from where it stands.
fn elite_cry(feet: V3) {
    let key = if crate::combat::rand01() < 0.5 { "elite:wort_1" } else { "elite:wort_2" };
    let key = if crate::sound::has(key) { key } else { "elite:wort_1" };
    if crate::sound::has(key) {
        crate::sound::play(key, crate::sound::At::World { pos: add_v(feet, [0.0, 1.8, 0.0]), near: 8.0, far: 70.0 }, 1.0);
        log("INVADERS: an Elite: \"Wort! Wort! Wort!\"");
    }
}

/// One round (all its pellets) at Chief: the gun's sound and contrail from the muzzle; each pellet
/// a roll to hit, hits landing when the shot gets there.
fn shoot(view: &ActorView, wi: usize, ch: Chief, dist: f32, now: Instant) {
    let w = crate::weapons::def(wi);
    let from = muzzle(view);
    crate::sound::play(&format!("weapon:{}:fire", w.key), crate::sound::At::World { pos: from, near: 5.0, far: 90.0 }, 0.9);
    let Some((points, speed)) = crate::combat::npc_round(wi, dist) else { return };
    // Better up close, worse far away or while Chief runs or drives.
    let mut p = (0.85 - dist / 40.0).clamp(0.15, 0.7);
    if ch.speed > 4.0 {
        p *= 0.7;
    }
    if ch.speed > 10.0 {
        p *= 0.6;
    }
    let line = sub(ch.chest, from);
    let len = length(line).max(0.1);
    let dir = scale(line, 1.0 / len);
    let side = {
        let l = (dir[0] * dir[0] + dir[2] * dir[2]).sqrt().max(1e-4);
        [-dir[2] / l, 0.0, dir[0] / l]
    };
    let mut hits = 0u32;
    for k in 0..w.barrel.pellets.max(1) {
        let hit = crate::combat::rand01() < p;
        hits += hit as u32;
        // The first pellets' contrails (a shotgun's many would be a wall of them).
        if k < 3 {
            let r = |s: f32| (crate::combat::rand01() - 0.5) * s;
            let end = if hit {
                add_v(ch.chest, [r(0.3), r(0.4), r(0.3)])
            } else {
                // Past him: to one side or over, and on beyond.
                let miss = rand_in((0.6, 1.6)) * if crate::combat::rand01() < 0.5 { -1.0 } else { 1.0 };
                add_v(add_v(ch.chest, add_v(scale(side, miss), [0.0, rand_in((-0.4, 0.9)), 0.0])), scale(dir, 12.0))
            };
            crate::combat::npc_tracer(wi, from, end);
        }
    }
    if hits == 0 {
        return;
    }
    let travel = speed.map_or(0.0, |s| len / s);
    let total = points * hits as f32 * INVADER_DAMAGE_SCALE;
    if let Ok(mut inc) = INCOMING.try_lock() {
        inc.push((now + Duration::from_secs_f32(travel.min(3.0)), total, format!("invader's {}", w.name)));
    }
}

/// Shots that have reached Chief hurt him.
fn land_shots(now: Instant) {
    let due: Vec<(f32, String)> = {
        let Ok(mut inc) = INCOMING.try_lock() else { return };
        if inc.is_empty() {
            return;
        }
        let due = inc.iter().filter(|(t, ..)| *t <= now).map(|(_, p, w)| (*p, w.clone())).collect();
        inc.retain(|(t, ..)| *t > now);
        due
    };
    for (points, why) in due {
        crate::halo_damage(points, &why);
    }
}

/// "Slayer": a new invader (once per invader; at most once in SLAYER_GAP_SECS).
fn announce_invader(h: FieldInsHandle, npc: i32) {
    let Ok(mut a) = ANNOUNCED.try_lock() else { return };
    if a.contains(&h) {
        return;
    }
    a.push(h);
    let Ok(mut last) = LAST_SLAYER.try_lock() else { return };
    if last.is_some_and(|t| t.elapsed().as_secs_f32() < SLAYER_GAP_SECS) {
        return;
    }
    *last = Some(Instant::now());
    log(&format!("INVADERS: npc {npc} invaded: \"Slayer\""));
    crate::coop::announce(&["announcer:slayer"]);
}

/// Game thread, just before drawing: their own models out of sight (the game may turn them back on
/// during the frame).
pub fn hide_models() {
    let Ok(views) = VIEWS.try_lock() else { return };
    if views.is_empty() {
        return;
    }
    let Ok(wcm) = (unsafe { WorldChrMan::instance_mut() }) else { return };
    let hide = |c: &mut ChrIns| {
        c.chr_flags1c5.set_enable_render(false);
        c.opacity_keyframes_multiplier = 0.0;
        c.opacity_keyframes_multiplier_previous = 0.0;
    };
    for p in wcm.player_chr_set.characters() {
        if views.iter().any(|a| a.handle == p.chr_ins.field_ins_handle) {
            hide(&mut p.chr_ins);
        }
    }
    for a in views.iter() {
        if let Some(c) = wcm.chr_ins_by_handle_mut(&a.handle) {
            hide(c);
        }
    }
    // A co-op partner driving one of the mod's vehicles: their Torrent (net.rs draws the vehicle).
    let riders: Vec<V3> = views
        .iter()
        .filter(|a| a.kind.is_player() && ally_steam_id(a.handle).is_some_and(crate::net::driving))
        .map(|a| a.feet)
        .collect();
    if riders.is_empty() {
        return;
    }
    let mine = crate::warthog::torrent_handle();
    // The horse each driving partner last got on (their ride link), as for Chief's own (warthog.rs).
    for p in wcm.player_chr_set.characters() {
        let h = p.chr_ins.field_ins_handle;
        if views.iter().any(|a| a.handle == h && a.kind.is_player()) && ally_steam_id(h).is_some_and(crate::net::driving) {
            if let Some(m) = p.chr_ins.modules.ride.last_mounted {
                let c = unsafe { &mut *m.as_ptr() };
                if c.field_ins_handle != h && Some(c.field_ins_handle) != mine {
                    hide(c);
                }
            }
        }
    }
    // And any Torrent under one of them, in whichever character set the game keeps it.
    let under = |c: &ChrIns| (8000..8100).contains(&c.npc_id) && Some(c.field_ins_handle) != mine && riders.iter().any(|r| length(sub(*r, pos_of(c))) < 4.0);
    for e in wcm.chr_inses_by_distance.iter() {
        let c = unsafe { &mut *e.chr_ins.as_ptr() };
        if under(c) {
            hide(c);
        }
    }
    for set in wcm.chr_sets.iter().flatten() {
        for c in set.characters() {
            let c = unsafe { &mut *(c as *const ChrIns as *mut ChrIns) };
            if under(c) {
                hide(c);
            }
        }
    }
    for c in wcm.summon_buddy_chr_set.characters() {
        let c = unsafe { &mut *(c as *const ChrIns as *mut ChrIns) };
        if under(c) {
            hide(c);
        }
    }
}
