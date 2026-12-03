//! Invasions between Halo Ring players (user, 2026-11-21: "after all changes i wanna make invading in
//! seamless possible too. you would invade players also playing halo ring and if you manage to kill
//! everyone and win the announcers "game over" sound plays").
//!
//! Seamless Co-op brings the invader (Challenger's Lynchpin, the pause menu's "Invade a world") into
//! the host's session. Each game keeps its own player's health, and the Halo guns' hits are the mod's
//! own (combat.rs), which Elden Ring never sends anywhere. So the mods settle it between themselves
//! (net.rs messages):
//!   - Sides: the invader is whoever's character is an invader type in their own game (each mod says
//!     so in its state); another player is hostile when exactly one of you is the invader. Hostile
//!     players are drawn as red Spartans (invaders.rs Kind::Rival), partners in their own colours.
//!   - A hit of Chief's on a hostile player goes to their mod in Halo points (HIT); their mod takes it
//!     on their Chief's shield and body (lib.rs halo_damage), as the game's own invaders' shots are.
//!     Partners take nothing from Chief (no friendly fire).
//!   - A player whose Chief dies says so, and who killed them (DIED): the killer's medals count it,
//!     every game shows their Spartan falling.
//!   - The invader's mod: once every other player is down at the same time, Halo's "Game Over" for
//!     everyone (GAME_OVER).

use std::sync::Mutex;
use std::time::Instant;

use eldenring::cs::PlayerIns;

use crate::log;

/// The loopback test's stand-in rival and the tester themself (no real Steam ID is this small).
pub const FAKE_ID: u64 = 1;
pub const FAKE_SELF_ID: u64 = 2;

/// A hostile player's hit on Chief counts as their kill if he dies within this long (s).
const KILL_CREDIT_SECS: f32 = 10.0;
/// "Game Over" at most this often (s), however many games call it.
const GAME_OVER_GAP_SECS: f32 = 15.0;

/// What this mod says about its player (net.rs state).
pub struct Status {
    pub invader: bool,
    pub dead: bool,
    /// Shield and body health, 0..255 of full.
    pub shield: u8,
    pub body: u8,
    pub chr_type: i32,
    pub team: u8,
}

struct State {
    /// Chief was dead last frame.
    dead: bool,
    /// The last hostile player to hit Chief: Steam ID, their gun, when.
    last_hit_by: Option<(u64, String, Instant)>,
    /// "Game Over" said for this round (until a defender lives again).
    over_said: bool,
    last_game_over: Option<Instant>,
    /// Characters' invader types as this game sees them, by Steam ID (invaders.rs tells).
    type_invader: Vec<(u64, bool)>,
    /// Each player's side as last logged.
    sides_logged: Vec<(u64, bool)>,
    my_side_logged: Option<(bool, i32, u8)>,
    /// Test: this game's side forced (cooptest "pvp invader on|off").
    test_role: Option<bool>,
    /// Test: the stand-in rival's Halo shield and body (its mod would keep them), when last hit.
    test_vit: (f32, f32, Option<Instant>),
}

static STATE: Mutex<State> = Mutex::new(State {
    dead: false,
    last_hit_by: None,
    over_said: false,
    last_game_over: None,
    type_invader: Vec::new(),
    sides_logged: Vec::new(),
    my_side_logged: None,
    test_role: None,
    test_vit: (TEST_SHIELD, TEST_BODY, None),
});

/// The stand-in's vitality: a Halo 2 Chief's (shield 70, body 30).
const TEST_SHIELD: f32 = 70.0;
const TEST_BODY: f32 = 30.0;

/// This game's player is the invader (their character an invader type here).
pub fn me_invader() -> bool {
    if let Some(r) = STATE.try_lock().ok().and_then(|s| s.test_role) {
        return r;
    }
    unsafe { PlayerIns::local_player() }.is_ok_and(|p| crate::invaders::is_invader(p.chr_ins.chr_type))
}

fn loopback_rival(id: u64) -> bool {
    id == FAKE_ID
}

/// Another player is the invader: their character's type here, or their mod says so.
fn their_invader(id: u64) -> bool {
    if loopback_rival(id) {
        return !me_invader();
    }
    let by_type = STATE.try_lock().ok().and_then(|s| s.type_invader.iter().find(|(x, _)| *x == id).map(|(_, t)| *t)).unwrap_or(false);
    by_type || crate::net::remote_known(id).and_then(|r| r.invader).unwrap_or(false)
}

/// Another player (Steam ID) is on the other side; `their_type_invader`: their character is an
/// invader type in this game (invaders.rs, every frame).
pub fn hostile(id: u64, their_type_invader: bool) -> bool {
    if let Ok(mut s) = STATE.try_lock() {
        match s.type_invader.iter_mut().find(|(x, _)| *x == id) {
            Some(e) => e.1 = their_type_invader,
            None => s.type_invader.push((id, their_type_invader)),
        }
    }
    let h = their_invader(id) != me_invader();
    if let Ok(mut s) = STATE.try_lock() {
        let changed = match s.sides_logged.iter_mut().find(|(x, _)| *x == id) {
            Some(e) if e.1 == h => false,
            Some(e) => {
                e.1 = h;
                true
            }
            None => {
                s.sides_logged.push((id, h));
                true
            }
        };
        if changed {
            log(&format!(
                "PVP: {} is {} (their character an invader type here: {their_type_invader}; their mod says invader: {:?}, type/team there {:?}; you the invader: {})",
                name(id),
                if h { "a RIVAL: hits go to their game" } else { "a partner" },
                crate::net::remote_known(id).and_then(|r| r.invader),
                crate::net::remote_known(id).map(|r| (r.chr_type, r.team)),
                me_invader()
            ));
        }
    }
    h
}

fn name(id: u64) -> String {
    match id {
        FAKE_ID => "the stand-in rival".into(),
        FAKE_SELF_ID => "you".into(),
        0 => "nobody".into(),
        _ => crate::coop::session()
            .and_then(|s| s.players.into_iter().find(|p| p.steam_id == id).map(|p| p.name))
            .unwrap_or_else(|| format!("player {id}")),
    }
}

/// This game's player for the others (net.rs state).
pub fn my_status() -> Status {
    let (chr_type, team, hp) = unsafe { PlayerIns::local_player() }
        .map_or((-1, 0, 1), |p| (p.chr_ins.chr_type as i32, p.chr_ins.team_type, p.chr_ins.modules.data.hp));
    let (shield, body) = crate::SHIELD.try_lock().map_or((255, 255), |s| {
        let f = |v: f32, m: f32| if m > 0.0 { ((v / m).clamp(0.0, 1.0) * 255.0).round() as u8 } else { 255 };
        (f(s.value, s.max), f(s.body, s.body_max))
    });
    Status { invader: me_invader(), dead: crate::death::active() || hp <= 0, shield, body, chr_type, team }
}

/// The loopback test's stand-in: its shield, body (0..255) and whether it's dead.
pub fn test_rival_vitality() -> (u8, u8, bool) {
    let Ok(mut s) = STATE.try_lock() else { return (255, 255, false) };
    // Its shield comes back as a Chief's would (5 s after the last hit, 2 s to fill).
    let since = s.test_vit.2.map_or(f32::MAX, |t| t.elapsed().as_secs_f32());
    if since > 5.0 && s.test_vit.1 > 0.0 {
        s.test_vit.0 = (s.test_vit.0 + TEST_SHIELD * (since - 5.0) / 2.0).min(TEST_SHIELD);
    }
    // Dead a while: whole again (a respawn).
    if s.test_vit.1 <= 0.0 && since > 12.0 {
        s.test_vit = (TEST_SHIELD, TEST_BODY, None);
    }
    let (sh, bo, _) = s.test_vit;
    ((sh / TEST_SHIELD * 255.0) as u8, (bo / TEST_BODY * 255.0) as u8, bo <= 0.0)
}

/// Chief's shot (or blow, or blast) landed on a rival (combat.rs damage): Halo points for their mod.
pub fn hit_player(id: u64, handle: eldenring::cs::FieldInsHandle, points: f32) {
    let points = points.clamp(0.0, 500.0);
    let gun = crate::weapons::held().map_or("gun".to_string(), |w| crate::weapons::def(w).name.clone());
    crate::net::hit(id, points, &gun);
    crate::invaders::rival_hit(handle);
    log(&format!("PVP: hit {} for {points:.1} Halo points ({gun})", name(id)));
    // The stand-in's own mod: the test keeps its vitality here and has it die.
    if loopback_rival(id) {
        let died = {
            let Ok(mut s) = STATE.lock() else { return };
            if s.test_vit.1 <= 0.0 {
                return;
            }
            let to_shield = points.min(s.test_vit.0);
            s.test_vit.0 -= to_shield;
            s.test_vit.1 = (s.test_vit.1 - (points - to_shield)).max(0.0);
            s.test_vit.2 = Some(Instant::now());
            log(&format!("PVP TEST: the stand-in's shield {:.1} body {:.1}", s.test_vit.0, s.test_vit.1));
            s.test_vit.1 <= 0.0
        };
        if died {
            // As its mod would say: dead, killed by you.
            on_died(FAKE_ID, crate::net::my_steam_id().unwrap_or(FAKE_SELF_ID), &gun);
        }
    }
}

/// A hit on someone came in (net.rs): Chief's when `victim` is this player and the shooter is on the
/// other side.
pub fn on_hit(from: u64, victim: u64, points: f32, gun: &str) {
    if crate::net::my_steam_id() != Some(victim) {
        return;
    }
    if their_invader(from) == me_invader() {
        log(&format!("PVP: {} hit you ({points:.1} Halo points, {gun}) but is on your side: ignored", name(from)));
        return;
    }
    if let Ok(mut s) = STATE.lock() {
        s.last_hit_by = Some((from, gun.to_string(), Instant::now()));
    }
    crate::halo_damage(points.clamp(0.0, 500.0), &format!("{}'s {gun}", name(from)));
}

/// A player died (net.rs DIED, or the test's stand-in): their Spartan falls; the killer's medals.
pub fn on_died(from: u64, killer: u64, gun: &str) {
    let me = crate::net::my_steam_id();
    log(&format!("PVP: {} died{}", name(from), if killer != 0 { format!(", killed by {} ({gun})", name(killer)) } else { String::new() }));
    let handle = crate::invaders::player_handle(from);
    crate::invaders::player_died(from);
    if killer != 0 && Some(killer) == me {
        match handle {
            Some(h) => crate::medals::killed(h),
            None => crate::medals::on_kill(),
        }
    }
}

/// The invader won (net.rs GAME_OVER from their game).
pub fn on_game_over(from: u64) {
    log(&format!("PVP: {} says the game is over", name(from)));
    say_game_over();
}

fn say_game_over() {
    let Ok(mut s) = STATE.lock() else { return };
    if s.last_game_over.is_some_and(|t| t.elapsed().as_secs_f32() < GAME_OVER_GAP_SECS) {
        return;
    }
    s.last_game_over = Some(Instant::now());
    drop(s);
    log("PVP: \"Game Over\"");
    crate::coop::announce(&["announcer:game_over"]);
}

/// The other players (Steam IDs): the session's, or the test's stand-in.
fn others() -> Vec<u64> {
    if crate::net::my_steam_id() == Some(FAKE_SELF_ID) {
        return vec![FAKE_ID];
    }
    crate::coop::session().map_or(Vec::new(), |s| s.players.iter().filter(|p| !p.local && p.steam_id != 0).map(|p| p.steam_id).collect())
}

/// Game thread, every frame: Chief's death goes out (with who killed him); the invader's win.
pub fn tick() {
    poll_test();
    let Some(_me) = crate::net::my_steam_id() else { return };
    let st = my_status();
    // This game's side, when it changes (what Seamless makes an invader, for the log).
    if let Ok(mut s) = STATE.try_lock() {
        let mine = (st.invader, st.chr_type, st.team);
        if s.my_side_logged != Some(mine) {
            s.my_side_logged = Some(mine);
            log(&format!("PVP: you are {} (character type {}, team {})", if st.invader { "the INVADER" } else { "on the host's side" }, st.chr_type, st.team));
        }
    }
    // Chief died: say so, and who did it.
    let died = {
        let Ok(mut s) = STATE.try_lock() else { return };
        let edge = st.dead && !s.dead;
        s.dead = st.dead;
        edge.then(|| s.last_hit_by.take().filter(|(_, _, t)| t.elapsed().as_secs_f32() < KILL_CREDIT_SECS))
    };
    if let Some(by) = died {
        let (killer, gun) = by.map_or((0, String::new()), |(id, gun, _)| (id, gun));
        log(&format!("PVP: you died{}", if killer != 0 { format!(" (killed by {} with {gun})", name(killer)) } else { String::new() }));
        crate::net::died(killer, &gun);
    }
    // The invader: everyone else down at once is a win.
    if !me_invader() {
        return;
    }
    let defenders: Vec<u64> = others().into_iter().filter(|id| !their_invader(*id)).collect();
    if defenders.is_empty() {
        return;
    }
    let all_down = defenders.iter().all(|id| crate::invaders::player_down(*id));
    let say = {
        let Ok(mut s) = STATE.try_lock() else { return };
        let say = all_down && !s.over_said;
        if say {
            s.over_said = true;
        } else if !all_down {
            s.over_said = false;
        }
        say
    };
    if say {
        log(&format!("PVP: every defender is down ({}): you win", defenders.iter().map(|id| name(*id)).collect::<Vec<_>>().join(", ")));
        crate::net::game_over();
        say_game_over();
    }
}

/// Test hook (settings file "pvptest", read twice a second): "rival" (the nearest human stands in for
/// another player on the other side; messages loop back, so one game plays both ends), "off",
/// "invader on|off|auto" (this game's side), "status".
fn poll_test() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let Ok(mut last) = LAST.try_lock() else { return };
    if last.is_some_and(|t| t.elapsed().as_secs_f32() < 0.5) {
        return;
    }
    *last = Some(Instant::now());
    let path = crate::paths::settings("pvptest");
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    let _ = std::fs::remove_file(&path);
    let words: Vec<&str> = text.split_whitespace().collect();
    match words.as_slice() {
        ["rival"] => {
            if let Ok(mut s) = STATE.lock() {
                s.test_vit = (TEST_SHIELD, TEST_BODY, None);
                s.over_said = false;
                s.sides_logged.clear();
            }
            crate::net::set_loopback(true);
            crate::invaders::set_test_rival(true);
        }
        ["off"] => {
            crate::net::set_loopback(false);
            crate::invaders::set_test_rival(false);
            if let Ok(mut s) = STATE.lock() {
                s.test_role = None;
            }
        }
        ["invader", which] => {
            if let Ok(mut s) = STATE.lock() {
                s.test_role = match *which {
                    "on" => Some(true),
                    "off" => Some(false),
                    _ => None,
                };
                s.over_said = false;
            }
            log(&format!("PVP TEST: your side forced: {which}"));
        }
        ["status"] => {
            let st = my_status();
            log(&format!(
                "PVP TEST: you invader {} dead {} shield {} body {} type {} team {}; others {:?}",
                st.invader,
                st.dead,
                st.shield,
                st.body,
                st.chr_type,
                st.team,
                others().iter().map(|id| (name(*id), their_invader(*id), crate::invaders::player_down(*id))).collect::<Vec<_>>()
            ));
        }
        _ => log(&format!("PVP TEST: unknown \"{}\"", text.trim())),
    }
}
