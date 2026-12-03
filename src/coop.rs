//! Co-op through Seamless Co-op (user, 2026-11-20: "incorporate seamless coop into the mod and allow
//! others to join the mod and play it together"; "can we make our own way to activate multiplayer?";
//! "in the pause menu can we make a turn multiplayer on/off? remove players in session? whatever we
//! need").
//!
//! Seamless Co-op (LukeYui's ersc.dll, the player's own install: the mod never ships it) is loaded by
//! the co-op launch profile next to the mod. It hosts, joins and leaves sessions when its own item is
//! used; the mod uses that item for the player from the pause menu (warthog::use_goods, as the
//! whistle is used). Measured (Seamless Co-op 2.0.3, 2026-11-20): it adds one goods row, 166 (type
//! 13, ref 539, the Furled Finger's icon), given to the character on load.
//!
//! This module reads the game's session (CSSessionManager: lobby state, players with their Steam
//! names) each frame on the game thread, logs every change and keeps a snapshot for the menu and the
//! HUD (the allies' names over their heads).

use std::sync::Mutex;

use eldenring::cs::{CSSessionManager, LobbyState};
use fromsoftware_shared::FromStatic;

use crate::log;

/// Seamless Co-op's items (goods ids, ERSC docs FAQ; given when the character rests at a grace, a
/// terminal here). They aren't rows of EquipParamGoods: Seamless Co-op handles them itself.
pub const ITEM_HOST: u32 = 8380001; // Tiny Great Pot: open your world
pub const ITEM_JOIN: u32 = 8380002; // Effigy of Malenia: join as a cooperator
pub const ITEM_INVADE: u32 = 8380003; // Challenger's Lynchpin: join as an invader
pub const ITEM_LEAVE: u32 = 8380004; // Separation Mist: leave the session
pub const ITEM_RULES: u32 = 8380005; // Judicator's Rulebook: PvP / friendly fire
/// (Goods 166, added too, is another of its items: not the host one.)

#[derive(Clone, Debug, PartialEq)]
pub struct Player {
    pub name: String,
    pub steam_id: u64,
    pub host: bool,
    pub local: bool,
    /// Index in the game's networked player data (-1 for the host).
    pub game_data_index: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub lobby: LobbyState,
    pub players: Vec<Player>,
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);

/// Seamless Co-op is loaded in this game (the co-op launch).
pub fn seamless_loaded() -> bool {
    use windows::core::w;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    unsafe { GetModuleHandleW(w!("ersc.dll")) }.is_ok()
}

/// A Seamless Co-op item asked for from the pause menu (which, when): used once the menus are
/// closed and Chief is in play.
static ITEM_ASKED: Mutex<Option<(u32, std::time::Instant)>> = Mutex::new(None);
const ITEM_WAIT_SECS: f32 = 5.0;

/// Uses one of Seamless Co-op's items for the player (from the pause menu's Multiplayer page).
pub fn use_item(id: u32) {
    if let Ok(mut o) = ITEM_ASKED.lock() {
        *o = Some((id, std::time::Instant::now()));
    }
}

/// In a session (hosting, joined, or on the way).
pub fn in_session() -> bool {
    session().is_some_and(|s| !matches!(s.lobby, LobbyState::None | LobbyState::FailedToCreateSession | LobbyState::FailedToJoinSesion))
}

/// The Multiplayer page's rows: hosting, joining or invading outside a session; leaving in one.
pub fn item_usable_now(id: u32) -> bool {
    // Not held (Seamless Co-op hands its items out at a grace): the pause menu would use whatever
    // item is first in the inventory.
    if !holds(id) {
        return false;
    }
    // Seamless Co-op's sessions show in the game's lobby state (measured 2026-11-20: Host).
    match id {
        ITEM_HOST | ITEM_JOIN | ITEM_INVADE => !in_session(),
        ITEM_LEAVE => in_session(),
        _ => true,
    }
}

/// The pause menu's line for the session.
pub fn status_line(s: Option<&Session>) -> String {
    let Some(s) = s else { return "NOT IN A SESSION".into() };
    let others = s.players.iter().filter(|p| !p.local).count();
    match s.lobby {
        LobbyState::Host => format!("HOSTING, {} OTHER PLAYER{}", others, if others == 1 { "" } else { "S" }),
        LobbyState::Client => {
            let host = s.players.iter().find(|p| p.host).map_or("THE HOST".to_string(), |p| p.name.to_uppercase());
            format!("IN THE WORLD OF {host}")
        }
        LobbyState::TryToCreateSession => "OPENING YOUR WORLD...".into(),
        LobbyState::TryToJoinSession => "JOINING...".into(),
        LobbyState::OnLeaveSession => "LEAVING...".into(),
        _ => "NOT IN A SESSION".into(),
    }
}

/// The asked-for item, once the menus are closed (game thread).
fn item_tick() {
    let Ok(mut o) = ITEM_ASKED.try_lock() else { return };
    let Some((id, at)) = *o else { return };
    if at.elapsed().as_secs_f32() > ITEM_WAIT_SECS {
        *o = None;
        log(&format!("COOP: goods {id} not used (the game wasn't back in play)"));
        return;
    }
    if !crate::input::in_gameplay() || crate::pausemenu::has_input() || at.elapsed().as_secs_f32() < 0.3 {
        return;
    }
    *o = None;
    log(&format!("COOP: Seamless Co-op's goods {id} used for the player"));
    crate::warthog::use_goods(id);
}

/// The session as last read (None before the first read or without a session manager).
pub fn session() -> Option<Session> {
    SESSION.try_lock().ok().and_then(|s| s.clone())
}

/// Test hook (settings file "cooptest", read twice a second): "announce <line>" plays an announcer
/// line; "kill [n]" counts n kills for the medals (n quick kills: a multi-kill); "session" logs the
/// session.
fn poll_test() {
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let Ok(mut last) = LAST.try_lock() else { return };
    if last.is_some_and(|t| t.elapsed().as_secs_f32() < 0.5) {
        return;
    }
    *last = Some(std::time::Instant::now());
    let path = crate::paths::settings("cooptest");
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    let _ = std::fs::remove_file(&path);
    let words: Vec<&str> = text.split_whitespace().collect();
    match words.as_slice() {
        ["announce", line] => announce(&[&format!("announcer:{line}")]),
        ["kill", rest @ ..] => {
            let n = rest.first().and_then(|v| v.parse::<u32>().ok()).unwrap_or(1);
            for _ in 0..n {
                crate::medals::on_kill();
            }
        }
        ["invader", rest @ ..] => crate::invaders::test(rest),
        ["host"] => use_item(ITEM_HOST),
        ["join"] => use_item(ITEM_JOIN),
        ["leave"] => use_item(ITEM_LEAVE),
        ["hud", which] => log(&format!("COOP TEST: Elden Ring's HUD option {which}: {}", crate::eldenhud::set_game_hud(*which == "auto"))),
        ["session"] => log(&format!("COOP TEST: Seamless Co-op loaded: {}; session {:?}", seamless_loaded(), session())),
        _ => log(&format!("COOP TEST: unknown \"{}\"", text.trim())),
    }
}

/// Seamless Co-op's items work from Elden Ring's inventory (its "Use"), not from a quick slot in play:
/// while Halo movement has Chief the game allows him no actions (measured 2026-11-20: the quick
/// slot's use seen but refused; from the inventory the Tiny Great Pot opened Seamless's list and the
/// session went Host). The pause menu opens the inventory on its Recent Items, cursor on the first
/// item, and those go newest first: the item is made the newest just before (its sort id), so it is
/// that first item (pausemenu.rs then presses A, A: the item, "Use").
static BUMP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Makes goods `id` the inventory's newest item (game thread, next frame).
pub fn bump_recent(id: u32) {
    BUMP.store(id, std::sync::atomic::Ordering::Relaxed);
}

/// Seamless Co-op's items held (bit n: goods 8380001 + n), read once a second on the game thread.
static HELD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The character holds Seamless Co-op's item `id`.
pub fn holds(id: u32) -> bool {
    let n = id.wrapping_sub(ITEM_HOST);
    n < 32 && HELD.load(std::sync::atomic::Ordering::Relaxed) & (1 << n) != 0
}

fn held_tick() {
    use eldenring::cs::{ItemCategory, PlayerIns};
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let Ok(mut last) = LAST.try_lock() else { return };
    if last.is_some_and(|t| t.elapsed().as_secs_f32() < 1.0) {
        return;
    }
    *last = Some(std::time::Instant::now());
    let Ok(player) = (unsafe { PlayerIns::local_player() }) else { return };
    let data = unsafe { &player.player_game_data.as_ref().equipment.equip_item_data.inventory.items_data };
    let mut mask = 0u32;
    for e in data.items() {
        if e.item_id.category() == ItemCategory::Goods {
            let n = e.item_id.param_id().wrapping_sub(ITEM_HOST);
            if n < 32 {
                mask |= 1 << n;
            }
        }
    }
    let old = HELD.swap(mask, std::sync::atomic::Ordering::Relaxed);
    if old != mask {
        log(&format!("COOP: Seamless Co-op's items held: {mask:#b} (bit 0 = Tiny Great Pot)"));
    }
}

fn bump_tick() {
    use eldenring::cs::{ItemCategory, PlayerIns};
    let id = BUMP.swap(0, std::sync::atomic::Ordering::Relaxed);
    if id == 0 {
        return;
    }
    let Ok(player) = (unsafe { PlayerIns::local_player_mut() }) else { return };
    let data = unsafe { &mut player.player_game_data.as_mut().equipment.equip_item_data.inventory.items_data };
    let newest = data.items().map(|e| e.sort_id).max().unwrap_or(0);
    let mut found = false;
    for e in data.items_mut() {
        if e.item_id.category() == ItemCategory::Goods && e.item_id.param_id() == id {
            if e.sort_id != newest {
                e.sort_id = newest + 1;
            }
            found = true;
        }
    }
    if found {
        log(&format!("COOP: goods {id} made the newest item (first in Recent Items)"));
    } else {
        crate::warthog::say_public("Rest at a terminal first: Seamless Co-op hands out its co-op items there");
        log(&format!("COOP: goods {id} isn't in the inventory (not rested at a grace with Seamless Co-op yet)"));
    }
}

/// Game thread, every frame.
pub fn tick() {
    poll_test();
    held_tick();
    bump_tick();
    item_tick();
    let Ok(sm) = (unsafe { CSSessionManager::instance() }) else { return };
    let players = sm
        .players
        .iter()
        .map(|p| Player {
            name: p.base.steam_name.to_string().unwrap_or_default(),
            steam_id: p.base.steam_id,
            host: p.is_host,
            local: p.is_local_player,
            game_data_index: p.game_data_index,
        })
        .collect::<Vec<_>>();
    let now = Session { lobby: sm.lobby_state, players };
    let Ok(mut s) = SESSION.try_lock() else { return };
    if s.as_ref() != Some(&now) {
        // Someone new in the session (not you): Halo's announcer, "Teammate gained" (user, 2026-11-20:
        // "in halo multiplayer the announcer says 'teammate gained' when someone joins the game").
        let before: Vec<u64> = s.as_ref().map(|o| o.players.iter().map(|p| p.steam_id).collect()).unwrap_or_default();
        let joined: Vec<&Player> = now.players.iter().filter(|p| !p.local && p.steam_id != 0 && !before.contains(&p.steam_id)).collect();
        if !joined.is_empty() && s.is_some() {
            announce(&["announcer:teamate_gained", "announcer:teamate_joined"]);
            log(&format!("COOP: joined: {}", joined.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")));
        }
        log(&format!(
            "COOP: session {:?}, {} player(s): {}",
            now.lobby,
            now.players.len(),
            now.players
                .iter()
                .map(|p| format!("{}{}{} (data {})", p.name, if p.host { " [host]" } else { "" }, if p.local { " [you]" } else { "" }, p.game_data_index))
                .collect::<Vec<_>>()
                .join(", ")
        ));
        *s = Some(now);
    }
}

/// Plays the first of `keys` the sound banks have (the announcer's lines come with the quotes bank:
/// Setup's quotes step, from Halo 3's sfx.fsb).
pub fn announce(keys: &[&str]) {
    match keys.iter().find(|k| crate::sound::has(k)) {
        Some(k) => crate::sound::play(k, crate::sound::At::Head, 1.0),
        None => log(&format!("COOP: no announcer line among {keys:?} (run Setup's quotes step)")),
    }
}
