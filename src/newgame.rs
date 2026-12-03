//! New Game the Halo way (user, 2026-11-21: "when "new game" is selected i want the character base
//! menu to be skipped and instead give players options to start with the Halo CE Assault rifle and
//! magnum, the Halo 2 Battle rifle and smg, the halo 3 assault rifle and magnum, the halo odst
//! silenced smg and silenced magnum, the halo reach assault rifle and magnum, or the halo 4 assault
//! rifle and magnum"; "remove the create character screen. Just have a name: pop up when they select
//! what spartan they wanna start with").
//!
//! Elden Ring's character creation still runs, out of sight: the mod covers it and steps through it
//! with key presses of its own. Mapped 2026-11-21 (game 1.17, keyboard):
//!
//! 1. Title > New Game: "Select Character Base" (CS::ChrMakeBaseSelectDialog; no UI element of its
//!    own, so it is found by its class, rtti.rs). The mod's SPARTAN list covers it; the player
//!    picks there. Enter then takes the first base (Vagabond), its body type pop-up (UI 43), Enter
//!    (Type A).
//! 2. "Create Character" (UI 69), its cursor on Name: Enter opens the name field (UI 68). The
//!    player types into the game's own field (window messages, kbm.rs) while the mod shows a Halo
//!    NAME: pop-up with the same text, kept in step from the typed characters; keys that would move
//!    the field's caret are kept from the game. Enter closes the field.
//! 3. Finish (the list's last row; it wraps: Up from Name), Enter: "Starting game with this character. Is
//!    that okay?" (UI 43, NO chosen). The player answers a Halo CONTINUE? over it, showing the
//!    Spartan and the name to check (user: "so that players can confirm their name is correct",
//!    then "replace it with a halo "continue?" menu"); the mod answers the game's: YES = Left,
//!    Enter (the game starts: its loading screen, the opening); NO = Enter, back on Create
//!    Character on Finish, and the mod goes down (it wraps) to Name and opens the field again.
//!
//! The chosen Spartan's two guns become that character's starting loadout (weapons.rs) when they
//! first enter the world. Off with new_game=0 in halomod_hud.txt (Elden Ring's own creation).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use eldenring::cs::{CSMenuManImp, WorldChrMan};
use fromsoftware_shared::FromStatic;

use crate::log;
use crate::rtti::{self, Caught};

const POPUP_UI: usize = 43;
const NAME_UI: usize = 68;
const CREATE_UI: usize = 69;
const TITLE_LIST_UI: usize = 0;
/// Elden Ring's names: 16 characters.
const MAX_NAME: usize = 16;
/// DirectInput key codes the mod presses for the game (Q is Elden Ring's Back on the keyboard; Esc
/// doesn't leave its creation screens).
const DIK_Q: u8 = 0x10;
const DIK_RETURN: u8 = 0x1C;
const DIK_UP: u8 = 0xC8;
const DIK_DOWN: u8 = 0xD0;
const DIK_LEFT: u8 = 0xCB;
const DIK_END: u8 = 0xCF;
const VK_END: u32 = 0x23;
/// A press, and the pause after it (the game's menus want about 0.1 s).
const PRESS_MS: u64 = 90;
const GAP_MS: u64 = 160;
/// A screen or pop-up just up: the wait before the first press (one sent as the name field closed,
/// or as the body type pop-up opened, was lost: measured 2026-11-21).
const SETTLE_MS: u64 = 450;
/// A step the game didn't answer by then is tried again (then given up).
const STEP_TIMEOUT_MS: u64 = 3000;
/// Create Character still up this long after the confirmation closed: the player said No.
const CONFIRM_NO_MS: u64 = 1200;

/// A Spartan to start as: the game, and its two guns (weapons keys).
pub struct Spartan {
    pub game: &'static str,
    pub guns_label: &'static str,
    pub guns: [&'static str; 2],
}

pub const SPARTANS: [Spartan; 6] = [
    Spartan { game: "HALO: COMBAT EVOLVED", guns_label: "ASSAULT RIFLE + MAGNUM", guns: ["ce_assault_rifle", "ce_pistol"] },
    Spartan { game: "HALO 2", guns_label: "BATTLE RIFLE + SMG", guns: ["battle_rifle", "smg"] },
    Spartan { game: "HALO 3", guns_label: "ASSAULT RIFLE + MAGNUM", guns: ["h3_assault_rifle", "h3_magnum"] },
    Spartan { game: "HALO 3: ODST", guns_label: "SILENCED SMG + SILENCED MAGNUM", guns: ["odst_smg", "odst_magnum"] },
    Spartan { game: "HALO: REACH", guns_label: "ASSAULT RIFLE + MAGNUM", guns: ["reach_assault_rifle", "reach_magnum"] },
    Spartan { game: "HALO 4", guns_label: "ASSAULT RIFLE + MAGNUM", guns: ["h4_assault_rifle", "h4_magnum"] },
];

/// Both guns are in the player's data (that game set up in Setup).
fn available(i: usize) -> bool {
    SPARTANS.get(i).is_some_and(|s| s.guns.iter().all(|k| crate::h2data::weapon_index(k).is_some()))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    Idle,
    /// The SPARTAN list over the base selection.
    Choose,
    /// Pressing through the base, body type and into the name field.
    ToName,
    /// The game's name field is open; the NAME: pop-up over it.
    Name,
    /// Pressing Finish.
    Finish,
    /// The Halo CONTINUE? menu over the game's "Starting game with this character. Is that okay?",
    /// the player's to answer (the mod then answers the game's).
    Ask,
    /// The player said No: the mod answered the game's NO and goes back to the name.
    Declined,
    /// Waiting for the game to start loading.
    Starting,
}

struct State {
    phase: Phase,
    sel: usize,
    /// Step within ToName / Finish, and when it began.
    step: u8,
    step_since: u64,
    tries: u8,
    /// Keys the game reads now: (from, until, DIK code).
    queue: Vec<(u64, u64, u8)>,
    name: String,
    /// The name field closed with Esc (the game keeps what it had).
    cancelled: bool,
    /// The name as last closed with Enter (what the game's field holds after an Esc).
    confirmed: String,
    /// The reopened field's caret is at the start of its text: End is pressed then.
    end_at: Option<u64>,
    keys_prev: u8,
    /// CONTINUE?: 0 YES, 1 NO.
    ask_sel: usize,
    /// The player said Yes but the game stayed on Create Character: Finish again and answer YES.
    auto_yes: bool,
    /// When the base selection was last seen drawing.
    base_seen: u64,
    since: u64,
    /// The game is starting: the base selection's last frames (drawn under the loading) don't
    /// bring the SPARTAN list back until then.
    quiet_until: u64,
}

static STATE: Mutex<State> = Mutex::new(State {
    phase: Phase::Idle,
    sel: 0,
    step: 0,
    step_since: 0,
    tries: 0,
    queue: Vec::new(),
    name: String::new(),
    cancelled: false,
    confirmed: String::new(),
    end_at: None,
    keys_prev: 0,
    ask_sel: 0,
    auto_yes: false,
    base_seen: 0,
    since: 0,
    quiet_until: 0,
});
/// After YES: how long the base selection's leftover frames are ignored (seen 2026-11-21: one more
/// catch as the loading began flashed the SPARTAN list).
const START_QUIET_MS: u64 = 8_000;
static HAS_INPUT: AtomicBool = AtomicBool::new(false);
/// Elden Ring's character creation is up (the title video stays off it: titlevideo.rs).
static CREATION: AtomicBool = AtomicBool::new(false);
/// How long the creation screen must be up before it counts (ms).
const CREATION_HOLD_MS: u64 = 600;
static NAMING: AtomicBool = AtomicBool::new(false);
/// Until then (clock ms) the caret keys reach the name field: the mod's own End.
static CARET_OK_UNTIL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn caret_ok() -> bool {
    clock_ms() < CARET_OK_UNTIL.load(Ordering::Relaxed)
}
static CAUGHT: Caught = Caught::new();
static BASE_VT: OnceLock<usize> = OnceLock::new();
/// The pick waiting for its character to enter the world: (name typed, Spartan).
static PENDING: Mutex<Option<(String, usize)>> = Mutex::new(None);

fn clock_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let text = std::fs::read_to_string(crate::paths::settings("hud")).unwrap_or_default();
        let on = !text.lines().any(|l| l.split_once('=').is_some_and(|(k, v)| k.trim() == "new_game" && matches!(v.trim(), "0" | "false")));
        if !on {
            log("NEW GAME: Elden Ring's own character creation (new_game=0)");
        }
        on
    })
}

/// Finds the base selection's class and starts catching it (a thread: the search reads the exe).
pub fn install() {
    if !enabled() {
        return;
    }
    let _ = std::thread::Builder::new().name("halomod-newgame".into()).spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(5));
        match rtti::vtable("ChrMakeBaseSelectDialog@CS") {
            Some(vt) => {
                let n = rtti::catch_this(vt, &CAUGHT);
                let _ = BASE_VT.set(vt);
                log(&format!("NEW GAME: the base selection's vtable caught ({n} functions)"));
            }
            None => log("NEW GAME: the base selection's class wasn't found; Elden Ring's own character creation stays"),
        }
    });
}

/// The mod's New Game screens have the pad, keyboard and mouse (the game gets only the mod's keys).
pub fn has_input() -> bool {
    HAS_INPUT.load(Ordering::Relaxed)
}

/// Elden Ring's character creation (or the mod's screens over it) is up.
pub fn creation_up() -> bool {
    CREATION.load(Ordering::Relaxed)
}

/// The game's name field is open under the NAME: pop-up (kbm.rs keeps caret keys from it).
pub fn naming() -> bool {
    NAMING.load(Ordering::Relaxed)
}

/// Keys the mod presses for the game now (DirectInput codes), into its keyboard state (kbm.rs).
pub fn inject_keys(keys: &mut [u8]) {
    let now = clock_ms();
    let Ok(s) = STATE.try_lock() else { return };
    for &(a, b, k) in &s.queue {
        if now >= a && now < b {
            if let Some(x) = keys.get_mut(k as usize) {
                *x = 0x80;
            }
        }
    }
}

/// A DirectInput key kept from the game while its name field is open: the caret keys (the mod's
/// copy of the name follows typing and Backspace only).
pub fn naming_blocks_dik(dik: usize) -> bool {
    naming() && !caret_ok() && matches!(dik, 0xC7 | 0xC8 | 0xCB | 0xCD | 0xCF | 0xD0 | 0xD3)
}

/// A window message while the name field is open (kbm.rs, every message the game takes from its
/// queue): typed characters kept in step; true when the game shouldn't get it (caret keys).
pub fn naming_message(msg: u32, wparam: usize) -> bool {
    if !naming() {
        return false;
    }
    match msg {
        // WM_KEYDOWN: Left, Right, Up, Down, Home, End, Delete move the caret or delete ahead of it.
        0x0100 => {
            if matches!(wparam, 0x25..=0x28 | 0x24 | 0x23 | 0x2E) {
                return !caret_ok();
            }
            if wparam == 0x1B {
                if let Ok(mut s) = STATE.lock() {
                    s.cancelled = true;
                }
            }
            false
        }
        // WM_CHAR.
        0x0102 => {
            let Ok(mut s) = STATE.lock() else { return false };
            match wparam as u32 {
                0x08 => {
                    s.name.pop();
                }
                c if c >= 0x20 && c != 0x7F => {
                    if s.name.encode_utf16().count() < MAX_NAME {
                        if let Some(ch) = char::from_u32(c) {
                            s.name.push(ch);
                        }
                    }
                }
                // Other control characters (Ctrl+V and the like) are kept from the field.
                0x0D | 0x1B => {}
                _ => return true,
            }
            false
        }
        _ => false,
    }
}

/// The character entering the world was made here: its Spartan's guns (weapons.rs, the first time
/// a character without a remembered loadout enters the world).
pub fn take_start_guns(name: &str) -> Option<[&'static str; 2]> {
    let mut p = PENDING.lock().ok()?;
    let (typed, i) = p.as_ref()?.clone();
    // The name as typed, or (should the copy have slipped) any new character right after.
    if typed.trim() != name.trim() {
        log(&format!("NEW GAME: {name} enters the world (typed as {typed:?}): its Spartan's guns anyway"));
    }
    *p = None;
    let s = SPARTANS.get(i)?;
    log(&format!("NEW GAME: {name} starts as the {} Spartan ({})", s.game, s.guns_label));
    Some(s.guns)
}

fn queue(s: &mut State, keys: &[u8]) {
    queue_after(s, 0, keys);
}

/// Presses `keys` one after another, the first `delay` ms from now (or after the last queued one).
fn queue_after(s: &mut State, delay: u64, keys: &[u8]) {
    let now = clock_ms();
    let mut t = (now + delay).max(s.queue.iter().map(|q| q.1 + GAP_MS.max(delay)).max().unwrap_or(0));
    for &k in keys {
        s.queue.push((t, t + PRESS_MS, k));
        t += PRESS_MS + GAP_MS;
    }
}

fn queue_idle(s: &State) -> bool {
    let now = clock_ms();
    s.queue.iter().all(|q| q.1 + GAP_MS <= now)
}

fn set_phase(s: &mut State, p: Phase) {
    if s.phase != p {
        log(&format!("NEW GAME: {:?} -> {p:?}", s.phase));
    }
    s.phase = p;
    s.step = 0;
    s.tries = 0;
    s.step_since = clock_ms();
    HAS_INPUT.store(matches!(p, Phase::Choose | Phase::ToName | Phase::Finish | Phase::Ask | Phase::Declined | Phase::Starting), Ordering::Relaxed);
    NAMING.store(p == Phase::Name, Ordering::Relaxed);
}

fn next_step(s: &mut State) {
    s.step += 1;
    s.tries = 0;
    s.step_since = clock_ms();
}

/// The menu's keys on the keyboard (bits: up, down, select, back, left, right): arrows / W S A D,
/// Enter / E / Space, Esc / Backspace / Q.
fn keyboard() -> u8 {
    if !crate::kbm::focused_now() {
        return 0;
    }
    let d = crate::kbm::key_down;
    (d(0x26) || d(0x57)) as u8
        | ((d(0x28) || d(0x53)) as u8) << 1
        | ((d(0x0D) || d(0x45) || d(0x20)) as u8) << 2
        | ((d(0x1B) || d(0x08) || d(0x51)) as u8) << 3
        | ((d(0x25) || d(0x41)) as u8) << 4
        | ((d(0x27) || d(0x44)) as u8) << 5
}

/// A button of the SPARTAN list (pad from the input thread, keys from `tick`).
pub fn input(b: crate::pausemenu::Btn) {
    use crate::pausemenu::Btn;
    let Ok(mut s) = STATE.lock() else { return };
    if s.phase == Phase::Ask && clock_ms() >= s.since + 300 && queue_idle(&s) {
        ask_input(&mut s, b);
        return;
    }
    if s.phase != Phase::Choose || clock_ms() < s.since + 300 || !queue_idle(&s) {
        return;
    }
    let n = SPARTANS.len();
    match b {
        Btn::Up | Btn::Down => {
            let step = if b == Btn::Up { n - 1 } else { 1 };
            let mut i = s.sel;
            for _ in 0..n {
                i = (i + step) % n;
                if available(i) {
                    break;
                }
            }
            s.sel = i;
        }
        Btn::Select if available(s.sel) => {
            log(&format!("NEW GAME: the {} Spartan picked; into the name", SPARTANS[s.sel].game));
            s.name.clear();
            s.confirmed.clear();
            s.cancelled = false;
            set_phase(&mut s, Phase::ToName);
            // The first base, then its body type pop-up's first choice.
            queue(&mut s, &[DIK_RETURN]);
        }
        Btn::Back => {
            log("NEW GAME: back to the title");
            queue(&mut s, &[DIK_Q]);
        }
        _ => {}
    }
}

/// CONTINUE?: up / down / left / right move between YES and NO; select answers; back is NO.
fn ask_input(s: &mut State, b: crate::pausemenu::Btn) {
    use crate::pausemenu::Btn;
    let answer = match b {
        Btn::Up | Btn::Down | Btn::Left | Btn::Right => {
            s.ask_sel = 1 - s.ask_sel.min(1);
            None
        }
        Btn::Select => Some(s.ask_sel == 0),
        Btn::Back => Some(false),
    };
    match answer {
        Some(true) => {
            log(&format!("NEW GAME: CONTINUE? yes ({:?}, the {} Spartan)", s.name, SPARTANS.get(s.sel).map_or("?", |x| x.game)));
            if let Ok(mut p) = PENDING.lock() {
                *p = Some((s.name.clone(), s.sel));
            }
            set_phase(s, Phase::Starting);
            // The game's question has NO chosen: Left to YES, Enter.
            queue(s, &[DIK_LEFT, DIK_RETURN]);
        }
        Some(false) => {
            log("NEW GAME: CONTINUE? no: back to the name");
            if let Ok(mut p) = PENDING.lock() {
                *p = None;
            }
            set_phase(s, Phase::Declined);
            // Enter on the game's NO (its default): Create Character, its cursor on Finish.
            queue(s, &[DIK_RETURN]);
        }
        None => {}
    }
}

/// Every frame at the title (render thread): follows the game's character creation and steps
/// through it.
pub fn tick() {
    if !enabled() {
        return;
    }
    let now = clock_ms();
    let in_world = unsafe { WorldChrMan::instance() }.is_ok_and(|w| w.main_player.is_some());
    let vis: Vec<usize> = match unsafe { CSMenuManImp::instance() } {
        Ok(mm) => mm.ui_states.iter().enumerate().filter(|(_, x)| x.visible()).map(|(i, _)| i).collect(),
        Err(_) => Vec::new(),
    };
    let on = |i: usize| vis.contains(&i);
    // The base selection draws every frame while it's up: its catch is refreshed.
    let base_up = BASE_VT.get().is_some_and(|vt| {
        let this = CAUGHT.this.swap(0, Ordering::Relaxed);
        this != 0 && rtti::read_usize(this) == Some(*vt)
    });
    let keys = keyboard();
    let mut pressed = Vec::new();
    {
        let Ok(mut s) = STATE.lock() else { return };
        s.queue.retain(|q| q.1 + 2000 > now);
        if base_up {
            s.base_seen = now;
        }
        let base_recent = now.saturating_sub(s.base_seen) < 400;
        // Up for CREATION_HOLD_MS first: as the game finishes loading its menus at the title, its
        // creation screen is marked visible for a moment (0.4 s seen 2026-11-24), and the title video
        // went black for it (user: "the background halo screens go black for a second").
        let creation = !in_world && (base_recent || on(CREATE_UI) || s.phase != Phase::Idle);
        static CREATION_SINCE: AtomicU64 = AtomicU64::new(0);
        let since = if creation {
            match CREATION_SINCE.load(Ordering::Relaxed) {
                0 => {
                    CREATION_SINCE.store(now, Ordering::Relaxed);
                    now
                }
                t => t,
            }
        } else {
            CREATION_SINCE.store(0, Ordering::Relaxed);
            now
        };
        CREATION.store(creation && (s.phase != Phase::Idle || now - since >= CREATION_HOLD_MS), Ordering::Relaxed);
        if in_world && s.phase != Phase::Idle {
            log("NEW GAME: in the world");
            set_phase(&mut s, Phase::Idle);
        }
        match s.phase {
            Phase::Idle if base_up && !on(CREATE_UI) && !on(POPUP_UI) && !in_world && now >= s.quiet_until => {
                s.sel = (0..SPARTANS.len()).find(|&i| available(i)).unwrap_or(0);
                s.since = now;
                s.keys_prev = keys;
                set_phase(&mut s, Phase::Choose);
                let have: Vec<&str> = (0..SPARTANS.len()).filter(|&i| available(i)).map(|i| SPARTANS[i].game).collect();
                log(&format!("NEW GAME: the base selection is up: the SPARTAN list over it ({})", have.join(", ")));
            }
            Phase::Choose if !base_recent && queue_idle(&s) => {
                // Gone: backed out to the title, or something else took over.
                log(&format!("NEW GAME: the base selection closed (title list {})", on(TITLE_LIST_UI)));
                set_phase(&mut s, Phase::Idle);
            }
            Phase::Choose => {
                let rising = keys & !s.keys_prev;
                for (bit, b) in [(1u8, crate::pausemenu::Btn::Up), (2, crate::pausemenu::Btn::Down), (4, crate::pausemenu::Btn::Select), (8, crate::pausemenu::Btn::Back)] {
                    if rising & bit != 0 {
                        pressed.push(b);
                    }
                }
            }
            Phase::ToName => to_name(&mut s, now, &on),
            Phase::Name => {
                // A field opened again over a name: its caret is at the start (typing went in
                // front: measured 2026-11-21). End, as a key the game's field reads either way
                // (window message and DirectInput; twice does no harm).
                if s.end_at.is_some_and(|t| now >= t) {
                    s.end_at = None;
                    CARET_OK_UNTIL.store(now + 400, Ordering::Relaxed);
                    let posted = crate::focus::post_key(VK_END);
                    queue(&mut s, &[DIK_END]);
                    log(&format!("NEW GAME: End in the reopened name field (posted {posted})"));
                }
                if !on(NAME_UI) && queue_idle(&s) && s.end_at.is_none() {
                    if s.cancelled || s.name.trim().is_empty() {
                        // No name: the field again (after Esc the game's field holds the name it had).
                        log(&format!("NEW GAME: the name field closed with {} name; open again", if s.cancelled { "a cancelled" } else { "no" }));
                        s.cancelled = false;
                        s.name = s.confirmed.clone();
                        set_phase(&mut s, Phase::ToName);
                        s.step = 2;
                        queue_after(&mut s, SETTLE_MS, &[DIK_RETURN]);
                    } else {
                        log(&format!("NEW GAME: named {:?}; finishing", s.name));
                        s.confirmed = s.name.clone();
                        set_phase(&mut s, Phase::Finish);
                        // Finish is the last row: the list wraps, so Up from Name.
                        queue_after(&mut s, SETTLE_MS, &[DIK_UP, DIK_RETURN]);
                    }
                }
            }
            Phase::Finish => finish(&mut s, now, &on),
            Phase::Ask => {
                let rising = keys & !s.keys_prev;
                use crate::pausemenu::Btn;
                for (bit, b) in [(1u8, Btn::Up), (2, Btn::Down), (4, Btn::Select), (8, Btn::Back), (16, Btn::Left), (32, Btn::Right)] {
                    if rising & bit != 0 {
                        pressed.push(b);
                    }
                }
                if !on(POPUP_UI) && !on(CREATE_UI) {
                    log("NEW GAME: the game's question went away under CONTINUE?; leaving it");
                    set_phase(&mut s, Phase::Idle);
                }
            }
            Phase::Declined => declined(&mut s, now, &on),
            Phase::Starting => {
                let waited = now.saturating_sub(s.step_since);
                // The game's loading takes over (loadscreen.rs), or it started.
                if !on(CREATE_UI) && !on(POPUP_UI) && waited > 500 {
                    log("NEW GAME: the game is starting");
                    s.auto_yes = false;
                    s.quiet_until = now + START_QUIET_MS;
                    set_phase(&mut s, Phase::Idle);
                } else if on(CREATE_UI) && !on(POPUP_UI) && queue_idle(&s) && waited > CONFIRM_NO_MS && !s.auto_yes {
                    // The YES didn't take (still on Create Character, its cursor on Finish): Finish
                    // again, and YES straight away.
                    log("NEW GAME: still on Create Character after YES; Finish again");
                    s.auto_yes = true;
                    set_phase(&mut s, Phase::Finish);
                    queue_after(&mut s, SETTLE_MS, &[DIK_RETURN]);
                } else if waited > 15_000 {
                    log("NEW GAME: the game didn't start; leaving Elden Ring's screen");
                    set_phase(&mut s, Phase::Idle);
                }
            }
            Phase::Idle => {}
        }
        s.keys_prev = keys;
    }
    for b in pressed {
        input(b);
    }
}

/// Base (Enter), body type pop-up (Enter), Create Character, its name field (Enter).
fn to_name(s: &mut State, now: u64, on: &dyn Fn(usize) -> bool) {
    if !queue_idle(s) {
        return;
    }
    let waited = now.saturating_sub(s.step_since);
    match s.step {
        // The body type pop-up.
        0 if on(POPUP_UI) => {
            queue_after(s, SETTLE_MS, &[DIK_RETURN]);
            next_step(s);
        }
        // Straight to Create Character (no pop-up in this version).
        0 if on(CREATE_UI) => {
            s.step = 1;
        }
        // Create Character, its cursor on Name.
        1 if on(CREATE_UI) && !on(POPUP_UI) => {
            queue_after(s, SETTLE_MS, &[DIK_RETURN]);
            next_step(s);
        }
        // The name field.
        2 if on(NAME_UI) => {
            log("NEW GAME: the name field is open: NAME:");
            let reopened = !s.name.is_empty();
            set_phase(s, Phase::Name);
            if reopened {
                s.end_at = Some(now + SETTLE_MS);
            }
        }
        _ if waited > STEP_TIMEOUT_MS => {
            if s.tries < 2 {
                s.tries += 1;
                s.step_since = now;
                log(&format!("NEW GAME: step {} of the way to the name not answered (ui {:?}); pressing again", s.step, [POPUP_UI, NAME_UI, CREATE_UI].map(|i| on(i))));
                queue(s, &[DIK_RETURN]);
            } else {
                log("NEW GAME: the way to the name failed; the SPARTAN list again");
                set_phase(s, if on(CREATE_UI) { Phase::Idle } else { Phase::Choose });
            }
        }
        _ => {}
    }
}

/// Finish (Up, Enter: queued), then the game's "Starting game with this character. Is that okay?"
/// under the Halo CONTINUE?.
fn finish(s: &mut State, now: u64, on: &dyn Fn(usize) -> bool) {
    if !queue_idle(s) {
        return;
    }
    let waited = now.saturating_sub(s.step_since);
    match s.step {
        // "Starting game with this character. Is that okay?": the player's to answer, over the
        // game's Create Character screen with their name on it (user, 2026-11-21: "I wanna keep the
        // continue character screen. so that players can confirm their name is correct").
        // The game's question, already answered once (YES didn't take): YES again.
        0 if on(POPUP_UI) && s.auto_yes => {
            if let Ok(mut p) = PENDING.lock() {
                *p = Some((s.name.clone(), s.sel));
            }
            log("NEW GAME: the game's question again: YES");
            set_phase(s, Phase::Starting);
            queue_after(s, SETTLE_MS, &[DIK_LEFT, DIK_RETURN]);
        }
        // "Starting game with this character. Is that okay?": the Halo CONTINUE? over it, with the
        // Spartan and the name, for the player to check (user, 2026-11-21: "can we change the
        // "starting game with this character" menu and replace it with a halo "continue?" menu").
        0 if on(POPUP_UI) => {
            log(&format!("NEW GAME: CONTINUE? for the player ({:?})", s.name));
            s.ask_sel = 0;
            s.since = now;
            set_phase(s, Phase::Ask);
        }
        // The Up was lost and Enter opened the name field again: close it (the name stays), again.
        0 if on(NAME_UI) && s.tries < 2 => {
            s.tries += 1;
            s.step_since = now;
            log("NEW GAME: the name field opened instead of Finish; closing it and Up, Enter again");
            queue_after(s, SETTLE_MS, &[DIK_RETURN]);
            queue_after(s, SETTLE_MS, &[DIK_UP, DIK_RETURN]);
        }
        0 if waited > STEP_TIMEOUT_MS => {
            log(&format!("NEW GAME: Finish's confirmation didn't come (ui {:?}); Elden Ring's screen is left as it is", [POPUP_UI, NAME_UI, CREATE_UI].map(|i| on(i))));
            set_phase(s, Phase::Idle);
        }
        _ => {}
    }
}

/// The player said No: once the game's question has closed onto Create Character (its cursor on
/// Finish), down (it wraps) to Name and into the field again.
fn declined(s: &mut State, now: u64, on: &dyn Fn(usize) -> bool) {
    if !queue_idle(s) {
        return;
    }
    if on(POPUP_UI) {
        // The NO wasn't taken: Enter again (NO is still chosen).
        if now.saturating_sub(s.step_since) > STEP_TIMEOUT_MS && s.tries < 2 {
            s.tries += 1;
            s.step_since = now;
            log("NEW GAME: the game's question still up after NO; Enter again");
            queue(s, &[DIK_RETURN]);
        }
        return;
    }
    if on(CREATE_UI) {
        set_phase(s, Phase::ToName);
        s.step = 2;
        // Its cursor stays on Finish: Down wraps to Name.
        queue_after(s, SETTLE_MS, &[DIK_DOWN, DIK_RETURN]);
    } else if now.saturating_sub(s.step_since) > STEP_TIMEOUT_MS {
        log("NEW GAME: Create Character didn't come back after NO; leaving it");
        set_phase(s, Phase::Idle);
    }
}

/// What the HUD draws for New Game.
pub struct NewGameView {
    pub rows: Vec<(&'static str, &'static str, bool)>,
    pub selected: usize,
    /// The NAME: pop-up (the text typed, the chosen Spartan's game).
    pub name: Option<(String, &'static str)>,
    /// CONTINUE?: the Spartan's game, the name, YES (0) or NO (1) chosen.
    pub ask: Option<(&'static str, String, usize)>,
    /// Steering the game's screens: a short note instead.
    pub busy: Option<&'static str>,
    pub blink: bool,
}

pub fn view() -> Option<NewGameView> {
    let s = STATE.try_lock().ok()?;
    let rows = || SPARTANS.iter().enumerate().map(|(i, sp)| (sp.game, sp.guns_label, available(i))).collect::<Vec<_>>();
    let blink = (clock_ms() / 450) % 2 == 0;
    let game = SPARTANS.get(s.sel).map_or("", |sp| sp.game);
    match s.phase {
        Phase::Idle => None,
        Phase::Ask => Some(NewGameView { rows: Vec::new(), selected: 0, name: None, ask: Some((game, s.name.clone(), s.ask_sel)), busy: None, blink }),
        Phase::Choose => Some(NewGameView { rows: rows(), selected: s.sel, name: None, ask: None, busy: None, blink }),
        Phase::Name => Some(NewGameView { rows: Vec::new(), selected: 0, name: Some((s.name.clone(), game)), ask: None, busy: None, blink }),
        // On the way (back) to the name field: the pop-up with the name so far.
        Phase::ToName | Phase::Declined => Some(NewGameView { rows: Vec::new(), selected: 0, name: Some((s.name.clone(), game)), ask: None, busy: None, blink: false }),
        Phase::Finish | Phase::Starting => Some(NewGameView { rows: Vec::new(), selected: 0, name: None, ask: None, busy: Some("PREPARING YOUR SPARTAN"), blink }),
    }
}
