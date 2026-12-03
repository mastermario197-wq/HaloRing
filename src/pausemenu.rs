//! A Halo pause menu in place of Elden Ring's (user, 2026-11-13: "can we make the pause menu like how
//! it is in mcc?", "i feel like elden rings equipment, item crafting, inventory, and status is not
//! necessary for our mod. can we have status, messages, multiplayer, and system be in our pause
//! menu?"; 2026-11-14: "instead on "system" can it be "settings"? I want an FOV Slider and the
//! ability for players to change their controls if they have their own way of playing and a custom
//! button of quitting from the pause menu.").
//!
//! Elden Ring's pause menu still opens (UI element 28, HUD state 1); the mod covers it with its own,
//! in the Master Chief Collection's style: a dark panel on the left with RESUME, STATUS, MESSAGES,
//! MULTIPLAYER, SETTINGS, QUIT, the game dimmed beside it. While it is up the mod has the pad
//! (input.rs) and the keyboard and mouse (kbm.rs).
//!
//! - STATUS steers the game's own menu underneath to its row with pad presses and opens it; the
//!   game's screen (Status 33) then has the controls as usual, and backing out of it returns to the
//!   Halo menu.
//! - SETTINGS is the mod's own screen: the field of view (a slider, live; look.rs, saved as fov= in
//!   the look settings), CONTROLS (every Halo control's key and controller button; pick one and press
//!   the new key or button: kbm.rs and input.rs, saved in the kbm and pad settings), and ELDEN RING
//!   OPTIONS, the game's own System screen (37: graphics, sound, its key settings).
//! - QUIT: to the title screen or to the desktop, the game saved first, as its System > Quit Game.
//!   It sets the game's own quit request (`quitout`) rather than steering its System screen, which
//!   reopens on whichever tab was used last (measured 2026-11-14).
//!
//! The game's menu, measured (2026-11-14): seven rows (Equipment, Item Crafting, Inventory, Status,
//! Messages, Multiplayer, System); it opens on Equipment; the cursor wraps and stops on greyed rows
//! too; back from a screen, it stays on that row. So the mod knows where the cursor is and counts the
//! presses. Messages and Multiplayer are greyed as in the game: me3 runs it offline.
//!
//! Settings: pause_menu=0 in halomod_hud.txt keeps Elden Ring's own.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use eldenring::cs::WorldChrMan;
use fromsoftware_shared::FromStatic;

use crate::log;

const PAUSE_UI: usize = 28;
const STATUS_UI: usize = 33;
const SYSTEM_UI: usize = 37;
/// Elden Ring's pause menu rows.
const ER_ROWS: i32 = 7;
const ER_INVENTORY_ROW: i32 = 2;
/// Waits (a press slot each, about 0.18 s) for the inventory to open before picking its first item.
const INVENTORY_OPEN_WAITS: usize = 6;
const ER_STATUS_ROW: i32 = 3;
const ER_SYSTEM_ROW: i32 = 6;
/// The press and the pause after it (the game's menu takes about 0.1 s presses).
const PRESS_MS: u64 = 70;
const GAP_MS: u64 = 110;
/// A screen that didn't open by then: the Halo menu comes back.
const DRIVE_TIMEOUT_MS: u64 = 2500;
/// Left / right held: the slider repeats after this, every REPEAT_MS.
const REPEAT_DELAY_MS: u64 = 380;
const REPEAT_MS: u64 = 45;
/// A key or button capture gives up after this.
const CAPTURE_MS: u64 = 10_000;
/// The quit gives up when the world is still there after this.
const QUIT_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Screen {
    Main,
    Settings,
    Controls,
    Quit,
    /// Co-op (coop.rs): Seamless Co-op's options, the players in the session.
    Multiplayer,
}

#[derive(Clone, Copy, PartialEq)]
enum Act {
    Resume,
    /// Opens the game's screen on this row of its menu.
    Game(i32),
    Disabled,
    To(Screen),
    Fov,
    QuitTitle,
    QuitDesktop,
    /// One of Seamless Co-op's items, used for the player (coop.rs): host, join, invade, leave, rules.
    Coop(u32),
}

struct Item {
    label: &'static str,
    act: Act,
}

const MAIN: [Item; 6] = [
    Item { label: "Resume", act: Act::Resume },
    Item { label: "Status", act: Act::Game(ER_STATUS_ROW) },
    Item { label: "Messages", act: Act::Disabled },
    Item { label: "Multiplayer", act: Act::To(Screen::Multiplayer) },
    Item { label: "Settings", act: Act::To(Screen::Settings) },
    Item { label: "Quit", act: Act::To(Screen::Quit) },
];
const MAIN_MULTIPLAYER: usize = 3;
const MAIN_SETTINGS: usize = 4;
const MAIN_QUIT: usize = 5;

const SETTINGS: [Item; 4] = [
    Item { label: "Field of view", act: Act::Fov },
    Item { label: "Controls", act: Act::To(Screen::Controls) },
    Item { label: "Elden Ring options", act: Act::Game(ER_SYSTEM_ROW) },
    Item { label: "Back", act: Act::To(Screen::Main) },
];
const SETTINGS_CONTROLS: usize = 1;

/// The Multiplayer screen's choices (Seamless Co-op's items; the ids are its own, ERSC FAQ); the
/// session's players are listed under them (not selectable).
/// (No Inventory row: user, 2026-11-21: "with seamless can we remove the inventory button from
/// multiplayer?". The choices above still use the inventory underneath, out of sight.)
const MULTIPLAYER: [Item; 6] = [
    Item { label: "Open my world", act: Act::Coop(crate::coop::ITEM_HOST) },
    Item { label: "Join a friend", act: Act::Coop(crate::coop::ITEM_JOIN) },
    Item { label: "Invade a world", act: Act::Coop(crate::coop::ITEM_INVADE) },
    Item { label: "Leave session", act: Act::Coop(crate::coop::ITEM_LEAVE) },
    Item { label: "Game rules", act: Act::Coop(crate::coop::ITEM_RULES) },
    Item { label: "Back", act: Act::To(Screen::Main) },
];

const QUIT: [Item; 3] = [
    Item { label: "Quit to title screen", act: Act::QuitTitle },
    Item { label: "Quit to desktop", act: Act::QuitDesktop },
    Item { label: "Cancel", act: Act::To(Screen::Main) },
];

/// A Halo control: its keyboard binding (kbm.rs) and its controller binding (input.rs), by the
/// settings files' names.
struct Control {
    label: &'static str,
    key: &'static str,
    pad: Option<&'static str>,
    /// What the controller column shows when the pad's control isn't a button.
    pad_fixed: &'static str,
}

const CONTROLS: [Control; 19] = [
    Control { label: "Move forward", key: "forward", pad: None, pad_fixed: "LEFT STICK" },
    Control { label: "Move back", key: "back", pad: None, pad_fixed: "LEFT STICK" },
    Control { label: "Move left", key: "left", pad: None, pad_fixed: "LEFT STICK" },
    Control { label: "Move right", key: "right", pad: None, pad_fixed: "LEFT STICK" },
    Control { label: "Jump", key: "jump", pad: Some("jump"), pad_fixed: "" },
    Control { label: "Crouch", key: "crouch", pad: Some("crouch"), pad_fixed: "" },
    Control { label: "Fire", key: "fire", pad: Some("fire"), pad_fixed: "" },
    Control { label: "Zoom", key: "zoom", pad: Some("zoom"), pad_fixed: "" },
    Control { label: "Throw grenade", key: "grenade", pad: Some("grenade"), pad_fixed: "" },
    Control { label: "Melee", key: "melee", pad: Some("melee"), pad_fixed: "" },
    Control { label: "Reload / pick up", key: "reload", pad: Some("reload"), pad_fixed: "" },
    Control { label: "Use / interact", key: "use", pad: None, pad_fixed: "HOLD Y / X" },
    Control { label: "Switch weapon", key: "switch_weapon", pad: Some("switch_weapon"), pad_fixed: "" },
    Control { label: "Switch grenade", key: "switch_grenade", pad: Some("switch_grenade"), pad_fixed: "" },
    Control { label: "Flashlight", key: "flashlight", pad: Some("flashlight"), pad_fixed: "" },
    Control { label: "Vehicle menu", key: "warthog", pad: Some("warthog"), pad_fixed: "" },
    Control { label: "Armor ability", key: "ability", pad: Some("ability"), pad_fixed: "" },
    Control { label: "Previous ability", key: "ability_prev", pad: Some("ability_prev"), pad_fixed: "" },
    Control { label: "Next ability", key: "ability_next", pad: Some("ability_next"), pad_fixed: "" },
];
/// The Controls screen's rows: the controls, then these.
const CONTROLS_RESET: usize = CONTROLS.len();
const CONTROLS_BACK: usize = CONTROLS.len() + 1;
const CONTROLS_ROWS: usize = CONTROLS.len() + 2;
/// Rows the Controls screen shows at once.
pub const CONTROLS_VISIBLE: usize = 12;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    Closed,
    /// The Halo menu is up.
    Open,
    /// Steering the game's menu to a row (presses queued), waiting for its screen.
    Driving,
    /// The game's screen is up; the game has the controls.
    Away,
    /// The game is saving and quitting (the menu keeps the controls until the title).
    Quitting,
}

#[derive(Clone, Copy)]
struct Capture {
    row: usize,
    since: u64,
    /// Everything was let go since the capture began (the press that picked the row is no answer).
    armed: bool,
}

struct State {
    phase: Phase,
    screen: Screen,
    sel: usize,
    /// The Controls screen's first row shown.
    scroll: usize,
    /// The game's cursor row.
    cursor: i32,
    /// Queued presses: (from ms, until ms, XInput buttons).
    queue: Vec<(u64, u64, u16)>,
    driving_since: u64,
    /// The game's row being opened (for the log).
    driving_row: i32,
    opened_ms: u64,
    /// Keyboard keys held last frame (rising edges only).
    keys_prev: u8,
    capture: Option<Capture>,
    /// Input ignored until then (just after a capture).
    quiet_until: u64,
    /// Left / right held: which (bits 16 / 32), since when, last repeat.
    hold: (u32, u64, u64),
    fov_dirty: bool,
    /// A line under the menu for a moment (a key changed, the quit failed).
    note: Option<(String, u64)>,
    quit_to_desktop: bool,
    /// Steering the game's inventory for a co-op item: a cover hides it (user, 2026-11-20: "so that the
    /// inventory doesnt have to show"), with this line.
    hidden_drive: bool,
    drive_line: &'static str,
    /// The mouse last frame: where (menu pixels) and whether its left button was down.
    mouse_prev: [f32; 2],
    mouse_was_down: bool,
}

/// The rows as drawn (lib.rs pause_menu_frame): (row, top, bottom) in screen pixels, the panel's right
/// edge and the screen size, for the mouse (user, 2026-11-27: "mouse clicks seem to be inconsistent
/// with the pause menu": the menu had no mouse at all, clicks went to the game's menu under it).
static MOUSE_ROWS: Mutex<(Vec<(usize, f32, f32)>, f32, [f32; 2])> = Mutex::new((Vec::new(), 0.0, [0.0, 0.0]));

pub fn set_mouse_rows(rows: Vec<(usize, f32, f32)>, panel_w: f32, screen: [f32; 2]) {
    if let Ok(mut m) = MOUSE_ROWS.lock() {
        *m = (rows, panel_w, screen);
    }
}

/// The mouse in the menu's pixels (the game window's client area scaled to the drawn screen), and its
/// left button.
fn mouse() -> Option<([f32; 2], bool)> {
    #[repr(C)]
    struct Pt {
        x: i32,
        y: i32,
    }
    #[repr(C)]
    struct Rc {
        l: i32,
        t: i32,
        r: i32,
        b: i32,
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetForegroundWindow() -> isize;
        fn GetCursorPos(p: *mut Pt) -> i32;
        fn ScreenToClient(h: isize, p: *mut Pt) -> i32;
        fn GetClientRect(h: isize, r: *mut Rc) -> i32;
    }
    if !crate::kbm::focused_now() {
        return None;
    }
    let screen = MOUSE_ROWS.lock().ok()?.2;
    unsafe {
        let h = GetForegroundWindow();
        let mut p = Pt { x: 0, y: 0 };
        let mut r = Rc { l: 0, t: 0, r: 0, b: 0 };
        if GetCursorPos(&mut p) == 0 || ScreenToClient(h, &mut p) == 0 || GetClientRect(h, &mut r) == 0 || r.r <= 0 || r.b <= 0 {
            return None;
        }
        let sx = if screen[0] > 0.0 { screen[0] / r.r as f32 } else { 1.0 };
        let sy = if screen[1] > 0.0 { screen[1] / r.b as f32 } else { 1.0 };
        Some(([p.x as f32 * sx, p.y as f32 * sy], crate::kbm::key_down(0x01)))
    }
}

static STATE: Mutex<State> = Mutex::new(State {
    phase: Phase::Closed,
    screen: Screen::Main,
    sel: 0,
    scroll: 0,
    cursor: 0,
    queue: Vec::new(),
    driving_since: 0,
    driving_row: 0,
    opened_ms: 0,
    keys_prev: 0,
    capture: None,
    quiet_until: 0,
    hold: (0, 0, 0),
    fov_dirty: false,
    note: None,
    quit_to_desktop: false,
    hidden_drive: false,
    drive_line: "",
    mouse_prev: [0.0, 0.0],
    mouse_was_down: false,
});
/// The Halo menu has the controls (Open, Driving or Quitting): for the input hooks.
static HAS_INPUT: AtomicBool = AtomicBool::new(false);
/// The pad as the mod read it last (buttons | left trigger << 16 | right trigger << 24): captures.
static PAD_RAW: AtomicU32 = AtomicU32::new(0);
/// The menu's pad directions held (input.rs bits: 1 up, 2 down, 4 A, 8 B, 16 left, 32 right).
static PAD_HELD: AtomicU32 = AtomicU32::new(0);

const BTN_DPAD_UP: u16 = 0x0001;
const BTN_DPAD_DOWN: u16 = 0x0002;
const BTN_START: u16 = 0x0010;
const BTN_BACK: u16 = 0x0020;
const BTN_A: u16 = 0x1000;
const BTN_B: u16 = 0x2000;

const VK_ESCAPE: i32 = 0x1B;

fn clock_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn enabled() -> bool {
    static E: OnceLock<bool> = OnceLock::new();
    *E.get_or_init(|| {
        let text = std::fs::read_to_string(crate::paths::settings("hud")).unwrap_or_default();
        let on = !text.lines().any(|l| l.split_once('=').is_some_and(|(k, v)| k.trim() == "pause_menu" && matches!(v.trim(), "0" | "false")));
        if !on {
            log("PAUSE: Elden Ring's own pause menu (pause_menu=0)");
        }
        on
    })
}

/// The Halo menu has the pad, keyboard and mouse.
pub fn has_input() -> bool {
    // Also New Game's screens (newgame.rs): the same keeping of the pad, keys and mouse.
    HAS_INPUT.load(Ordering::Relaxed) || crate::newgame::has_input()
}

/// The pad as the mod read it (input.rs, every poll).
pub fn pad_raw(buttons: u16, lt: u8, rt: u8) {
    PAD_RAW.store(buttons as u32 | (lt as u32) << 16 | (rt as u32) << 24, Ordering::Relaxed);
}

/// The menu's pad directions held (input.rs, while the menu has the input).
pub fn pad_held(bits: u32) {
    PAD_HELD.store(bits, Ordering::Relaxed);
}

/// Buttons the game's pad reads now (the steering presses) while the menu has the input.
pub fn inject() -> u16 {
    let now = clock_ms();
    let Ok(s) = STATE.try_lock() else { return 0 };
    s.queue.iter().filter(|(a, b, _)| now >= *a && now < *b).fold(0, |acc, (_, _, b)| acc | b)
}

fn queue(s: &mut State, buttons: &[u16]) {
    let mut t = clock_ms().max(s.queue.iter().map(|q| q.1 + GAP_MS).max().unwrap_or(0));
    for &b in buttons {
        s.queue.push((t, t + PRESS_MS, b));
        t += PRESS_MS + GAP_MS;
    }
}

fn set_phase(s: &mut State, p: Phase) {
    if p != Phase::Driving {
        s.hidden_drive = false;
    }
    s.phase = p;
    HAS_INPUT.store(matches!(p, Phase::Open | Phase::Driving | Phase::Quitting), Ordering::Relaxed);
}

fn note(s: &mut State, text: String) {
    log(&format!("PAUSE: {text}"));
    s.note = Some((text, clock_ms()));
}

fn items(screen: Screen) -> &'static [Item] {
    match screen {
        Screen::Main => &MAIN,
        Screen::Settings => &SETTINGS,
        Screen::Quit => &QUIT,
        Screen::Multiplayer => &MULTIPLAYER,
        Screen::Controls => &[],
    }
}

/// An item's action now: Multiplayer is greyed without Seamless Co-op (the plain launch).
fn act_of(it: &Item) -> Act {
    match it.act {
        Act::To(Screen::Multiplayer) if !crate::coop::seamless_loaded() => Act::Disabled,
        // Hosting, joining or invading only outside a session; leaving only in one.
        Act::Coop(id) if !crate::coop::item_usable_now(id) => Act::Disabled,
        a => a,
    }
}

fn rows(screen: Screen) -> usize {
    match screen {
        Screen::Controls => CONTROLS_ROWS,
        other => items(other).len(),
    }
}

fn selectable(screen: Screen, i: usize) -> bool {
    screen == Screen::Controls || items(screen).get(i).is_some_and(|it| act_of(it) != Act::Disabled)
}

/// The field of view, saved once the player leaves its screen.
fn save_fov(s: &mut State) {
    if s.fov_dirty {
        s.fov_dirty = false;
        crate::look::save_fov();
    }
}

fn go(s: &mut State, screen: Screen, sel: usize) {
    if s.screen == Screen::Settings && screen != Screen::Settings {
        save_fov(s);
    }
    s.screen = screen;
    s.sel = sel;
    s.scroll = 0;
}

/// A button of the Halo menu (pad from the input thread; keys from `tick`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Btn {
    Up,
    Down,
    Left,
    Right,
    Select,
    Back,
}

pub fn input(b: Btn) {
    let Ok(mut s) = STATE.lock() else { return };
    if s.phase != Phase::Open || s.capture.is_some() || clock_ms() < s.quiet_until {
        return;
    }
    // A press already on its way to the game: wait for it.
    if s.queue.iter().any(|q| q.1 > clock_ms()) {
        return;
    }
    let screen = s.screen;
    match b {
        Btn::Up | Btn::Down => {
            let n = rows(screen);
            let step = if b == Btn::Up { n - 1 } else { 1 };
            let mut i = s.sel;
            for _ in 0..n {
                i = (i + step) % n;
                if selectable(screen, i) {
                    break;
                }
            }
            s.sel = i;
            if screen == Screen::Controls {
                if s.sel < s.scroll {
                    s.scroll = s.sel;
                } else if s.sel >= s.scroll + CONTROLS_VISIBLE {
                    s.scroll = s.sel + 1 - CONTROLS_VISIBLE;
                }
            }
        }
        Btn::Left | Btn::Right => {
            if screen == Screen::Settings && SETTINGS[s.sel].act == Act::Fov {
                let now = crate::look::fov_degrees();
                let next = (now + if b == Btn::Left { -1.0 } else { 1.0 }).clamp(crate::look::FOV_MIN, crate::look::FOV_MAX);
                if next != now {
                    crate::look::set_fov(next);
                    s.fov_dirty = true;
                }
            }
        }
        Btn::Back => match screen {
            Screen::Main => {
                log("PAUSE: back to the game");
                queue(&mut s, &[BTN_B]);
            }
            Screen::Settings => go(&mut s, Screen::Main, MAIN_SETTINGS),
            Screen::Controls => go(&mut s, Screen::Settings, SETTINGS_CONTROLS),
            Screen::Quit => go(&mut s, Screen::Main, MAIN_QUIT),
            Screen::Multiplayer => go(&mut s, Screen::Main, MAIN_MULTIPLAYER),
        },
        Btn::Select => {
            if screen == Screen::Controls {
                match s.sel {
                    CONTROLS_BACK => go(&mut s, Screen::Settings, SETTINGS_CONTROLS),
                    CONTROLS_RESET => {
                        crate::kbm::reset_bindings();
                        crate::input::pad_reset();
                        note(&mut s, "Default controls restored".into());
                    }
                    row => {
                        log(&format!("PAUSE: waiting for a key or button for {}", CONTROLS[row].label));
                        s.capture = Some(Capture { row, since: clock_ms(), armed: false });
                    }
                }
                return;
            }
            let item = &items(screen)[s.sel];
            match act_of(item) {
                Act::Resume => {
                    log("PAUSE: Resume");
                    queue(&mut s, &[BTN_B]);
                }
                Act::Game(row) => {
                    // The shorter way round the game's wrapping list.
                    let down = (row - s.cursor).rem_euclid(ER_ROWS);
                    let mut presses = if down <= ER_ROWS - down { vec![BTN_DPAD_DOWN; down as usize] } else { vec![BTN_DPAD_UP; (ER_ROWS - down) as usize] };
                    presses.push(BTN_A);
                    log(&format!("PAUSE: {} (the game's row {row}, cursor on {}: {} presses)", item.label, s.cursor, presses.len()));
                    save_fov(&mut s);
                    queue(&mut s, &presses);
                    s.cursor = row;
                    s.driving_row = row;
                    s.driving_since = clock_ms();
                    set_phase(&mut s, Phase::Driving);
                }
                Act::Disabled | Act::Fov => {}
                Act::Coop(id) => {
                    // Elden Ring's inventory, its first Recent Item being this one (coop.rs makes it
                    // the newest), then A (the item) and A ("Use"): Seamless Co-op's own list opens.
                    // The Halo menu stays out of sight meanwhile.
                    s.hidden_drive = true;
                    s.drive_line = match id {
                        crate::coop::ITEM_HOST => "OPENING YOUR WORLD...",
                        crate::coop::ITEM_JOIN => "LOOKING FOR A FRIEND'S WORLD...",
                        crate::coop::ITEM_INVADE => "LOOKING FOR A WORLD TO INVADE...",
                        crate::coop::ITEM_LEAVE => "LEAVING THE SESSION...",
                        _ => "OPENING CO-OP OPTIONS...",
                    };
                    crate::coop::bump_recent(id);
                    let row = ER_INVENTORY_ROW;
                    let down = (row - s.cursor).rem_euclid(ER_ROWS);
                    let mut presses = if down <= ER_ROWS - down { vec![BTN_DPAD_DOWN; down as usize] } else { vec![BTN_DPAD_UP; (ER_ROWS - down) as usize] };
                    presses.push(BTN_A);
                    presses.extend([0; INVENTORY_OPEN_WAITS]);
                    presses.push(BTN_A);
                    presses.extend([0; 3]);
                    presses.push(BTN_A);
                    log(&format!("PAUSE: {} (Seamless Co-op's goods {id}, from the inventory: {} presses)", item.label, presses.len()));
                    save_fov(&mut s);
                    queue(&mut s, &presses);
                    s.cursor = row;
                    s.driving_row = row;
                    s.driving_since = clock_ms();
                    set_phase(&mut s, Phase::Driving);
                }
                Act::To(next) => {
                    let sel = match (screen, next) {
                        (Screen::Settings, Screen::Main) => MAIN_SETTINGS,
                        (Screen::Quit, Screen::Main) => MAIN_QUIT,
                        (Screen::Multiplayer, Screen::Main) => MAIN_MULTIPLAYER,
                        _ => 0,
                    };
                    go(&mut s, next, sel);
                }
                Act::QuitTitle | Act::QuitDesktop => {
                    let desktop = item.act == Act::QuitDesktop;
                    start_quit(&mut s, desktop);
                }
            }
        }
    }
}

/// Elden Ring's own quit request, as its System > Quit Game (the game saves, then goes to the title
/// screen): a flag in the menu manager's menu data (CSMenuManImp + 0x8, then + 0x5d; the address
/// the Elden Ring practice tool's quitout writes).
fn request_quitout() -> bool {
    let Ok(mm) = (unsafe { eldenring::cs::CSMenuManImp::instance_mut() }) else {
        return false;
    };
    let base = mm as *mut _ as *const u8;
    let data = unsafe { std::ptr::read_unaligned(base.add(0x8) as *const usize) };
    if data < 0x1_0000 || data % 8 != 0 {
        log(&format!("PAUSE: the game's menu data looks wrong ({data:#x}); no quit"));
        return false;
    }
    unsafe { std::ptr::write_volatile((data + 0x5d) as *mut u8, 1) };
    true
}

fn start_quit(s: &mut State, desktop: bool) {
    save_fov(s);
    if !request_quitout() {
        note(s, "Could not quit: try Elden Ring options".into());
        return;
    }
    log(&format!("PAUSE: quit to the {} (the game saves first)", if desktop { "desktop" } else { "title screen" }));
    s.quit_to_desktop = desktop;
    s.capture = None;
    set_phase(s, Phase::Quitting);
    let _ = std::thread::Builder::new().name("halomod-quit".into()).spawn(move || {
        let t0 = Instant::now();
        while unsafe { WorldChrMan::instance() }.is_ok() {
            if t0.elapsed() > QUIT_TIMEOUT {
                if let Ok(mut s) = STATE.lock() {
                    if s.phase == Phase::Quitting {
                        note(&mut s, "The game did not quit: try Elden Ring options".into());
                        set_phase(&mut s, Phase::Open);
                    }
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        log(&format!("PAUSE: the world is gone ({:.1} s): the title screen", t0.elapsed().as_secs_f32()));
        if let Ok(mut s) = STATE.lock() {
            s.screen = Screen::Main;
            s.sel = 0;
            set_phase(&mut s, Phase::Closed);
        }
        if desktop {
            // The title screen up, the save written: close the game as its window's X does. (Elden Ring
            // then shows its "Quit Game ... might not have been selected" message at the next start,
            // most times: GameMan's save_requested stays on at the title however long we wait, 15 s
            // tried 2026-11-15. The cure is its own System > Quit Game; not done yet.)
            wait_for_save(t0);
            crate::focus::close_game();
        }
    });
}

/// Waits (quit thread) at the title: 2.5 s, or until GameMan's save_requested is off and its
/// save_state unchanged for 1.5 s, 4 s at most. Logs what it saw.
fn wait_for_save(t0: Instant) {
    let start = Instant::now();
    let mut last: Option<(bool, u32)> = None;
    let mut since = Instant::now();
    let mut seen = Vec::new();
    loop {
        let now = unsafe { eldenring::cs::GameMan::instance() }.ok().map(|g| (g.save_requested, g.save_state));
        if now != last {
            seen.push(format!("{:.1} s: {now:?}", t0.elapsed().as_secs_f32()));
            last = now;
            since = Instant::now();
        }
        let settled = since.elapsed() >= Duration::from_millis(1500) && !now.is_some_and(|n| n.0);
        if (start.elapsed() >= Duration::from_millis(2500) && settled) || start.elapsed() >= Duration::from_secs(4) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    log(&format!("PAUSE: closing after {:.1} s at the title (save request, state: {})", start.elapsed().as_secs_f32(), seen.join("; ")));
}

/// Every frame (game thread): follows the game's menus. `visible`: its UI elements on screen.
pub fn tick(visible: &[usize], hud_state: u8) {
    if !enabled() {
        return;
    }
    let pause = visible.contains(&PAUSE_UI) && hud_state == 1;
    let screen = visible.contains(&STATUS_UI) || visible.contains(&SYSTEM_UI);
    let now = clock_ms();
    let keys = keyboard();
    let mut pressed = Vec::new();
    {
        let Ok(mut s) = STATE.lock() else { return };
        s.queue.retain(|q| q.1 + 50 > now);
        match s.phase {
            Phase::Closed if pause => {
                log("PAUSE: the game's pause menu: the Halo menu over it");
                s.screen = Screen::Main;
                s.sel = 0;
                s.cursor = 0;
                s.capture = None;
                s.opened_ms = now;
                s.keys_prev = keys;
                set_phase(&mut s, Phase::Open);
            }
            Phase::Open if !pause => {
                log("PAUSE: closed");
                save_fov(&mut s);
                s.capture = None;
                set_phase(&mut s, Phase::Closed);
            }
            Phase::Driving if screen && !pause => {
                log(&format!("PAUSE: the game's screen is up (its row {})", s.driving_row));
                set_phase(&mut s, Phase::Away);
            }
            Phase::Driving if !pause && !screen && s.queue.is_empty() => {
                // Something else closed the game's menu.
                set_phase(&mut s, Phase::Closed);
            }
            Phase::Driving if pause && s.queue.is_empty() && now.saturating_sub(s.driving_since) > DRIVE_TIMEOUT_MS => {
                log(&format!("PAUSE: the game's row {} didn't open; the menu is back", s.driving_row));
                set_phase(&mut s, Phase::Open);
            }
            Phase::Away if pause => {
                // Back from the game's screen; its cursor stayed on that row.
                s.keys_prev = keys;
                set_phase(&mut s, Phase::Open);
            }
            Phase::Away if !pause && !screen && hud_state == 3 => {
                log("PAUSE: closed from the game's screen");
                s.screen = Screen::Main;
                set_phase(&mut s, Phase::Closed);
            }
            _ => {}
        }
        if s.phase == Phase::Open {
            if s.capture.is_some() {
                capture_tick(&mut s, now);
                s.keys_prev = keyboard();
            } else {
                // The mouse: moving it over a row picks that row, a left click there chooses it.
                if let Some((p, down)) = mouse() {
                    let hit = MOUSE_ROWS.lock().ok().and_then(|m| {
                        (p[0] >= 0.0 && p[0] <= m.1).then(|| m.0.iter().find(|r| p[1] >= r.1 && p[1] <= r.2).map(|r| r.0)).flatten()
                    });
                    let moved = (p[0] - s.mouse_prev[0]).abs() + (p[1] - s.mouse_prev[1]).abs() > 1.0;
                    if let Some(row) = hit.filter(|&r| selectable(s.screen, r)) {
                        if moved {
                            s.sel = row;
                        }
                        if down && !s.mouse_was_down && now >= s.quiet_until {
                            s.sel = row;
                            pressed.push(Btn::Select);
                        }
                    }
                    s.mouse_prev = p;
                    s.mouse_was_down = down;
                }
                let rising = keys & !s.keys_prev;
                for (bit, b) in [(1u8, Btn::Up), (2, Btn::Down), (4, Btn::Select), (8, Btn::Back), (16, Btn::Left), (32, Btn::Right)] {
                    if rising & bit != 0 {
                        pressed.push(b);
                    }
                }
                // Left / right held: the slider keeps moving.
                let held = (PAD_HELD.load(Ordering::Relaxed) | (keys as u32 & 48)) & 48;
                let dir = if held & 16 != 0 { 16 } else { held & 32 };
                if dir == 0 || dir != s.hold.0 {
                    s.hold = (dir, now, now);
                } else if now.saturating_sub(s.hold.1) > REPEAT_DELAY_MS && now.saturating_sub(s.hold.2) >= REPEAT_MS {
                    s.hold.2 = now;
                    pressed.push(if dir == 16 { Btn::Left } else { Btn::Right });
                }
                s.keys_prev = keys;
            }
        } else {
            s.keys_prev = keys;
        }
    }
    for b in pressed {
        input(b);
    }
}

/// Waits for the new key or button of the control being changed.
fn capture_tick(s: &mut State, now: u64) {
    let Some(mut c) = s.capture else { return };
    let raw = PAD_RAW.load(Ordering::Relaxed);
    let (buttons, lt, rt) = (raw as u16, (raw >> 16) as u8, (raw >> 24) as u8);
    let focused = crate::kbm::focused_now();
    let keys = if focused { crate::kbm::bindable_keys_down() } else { Vec::new() };
    let esc = focused && crate::kbm::key_down(VK_ESCAPE);
    let pad = crate::input::pad_slots_held(buttons, lt, rt);
    let pad_cancel = buttons & (BTN_START | BTN_BACK) != 0;
    let control = &CONTROLS[c.row];
    if !c.armed {
        if keys.is_empty() && pad == 0 && !esc && !pad_cancel {
            c.armed = true;
            s.capture = Some(c);
        } else if now.saturating_sub(c.since) > CAPTURE_MS {
            s.capture = None;
        }
        return;
    }
    let done = |s: &mut State| {
        s.capture = None;
        s.quiet_until = clock_ms() + 250;
    };
    if esc || pad_cancel || now.saturating_sub(c.since) > CAPTURE_MS {
        log(&format!("PAUSE: {}: unchanged", control.label));
        done(s);
    } else if let Some(&key) = keys.first() {
        crate::kbm::rebind(control.key, key);
        note(s, format!("{}: {}", control.label, crate::kbm::key_name(key)));
        done(s);
    } else if pad != 0 {
        let slot = pad.trailing_zeros() as usize;
        match control.pad {
            Some(action) => {
                crate::input::pad_rebind(action, slot);
                let name = crate::input::pad_binding(action).unwrap_or("?");
                note(s, format!("{}: {name}", control.label));
            }
            None => note(s, format!("{}: the controller's is fixed", control.label)),
        }
        done(s);
    }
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
        | ((d(VK_ESCAPE) || d(0x08) || d(0x51)) as u8) << 3
        | ((d(0x25) || d(0x41)) as u8) << 4
        | ((d(0x27) || d(0x44)) as u8) << 5
}

/// A row of the menu as drawn.
pub struct Row {
    pub label: String,
    pub enabled: bool,
    /// Right-hand text (Controls: the key).
    pub value: Option<String>,
    /// Second column (Controls: the controller's button).
    pub value2: Option<String>,
    /// A slider's fill, 0..1.
    pub slider: Option<f32>,
    /// Waiting for this row's new key or button.
    pub capturing: bool,
}

/// What the HUD draws.
pub struct PauseView {
    pub title: &'static str,
    pub rows: Vec<Row>,
    pub selected: usize,
    /// The first row shown (Controls scrolls).
    pub first: usize,
    /// Rows shown at most.
    pub visible: usize,
    /// The Controls screen: a wide panel with key and controller columns.
    pub columns: bool,
    pub hint: String,
    pub note: Option<String>,
    /// The game is quitting.
    pub busy: Option<&'static str>,
    /// 0..1, fading in.
    pub alpha: f32,
    /// The whole screen covered (the game's screens being steered stay out of sight).
    pub cover: bool,
}

pub fn view() -> Option<PauseView> {
    let s = STATE.try_lock().ok()?;
    if !matches!(s.phase, Phase::Open | Phase::Driving | Phase::Quitting) {
        return None;
    }
    if s.phase == Phase::Driving && s.hidden_drive {
        return Some(PauseView {
            title: "MULTIPLAYER",
            rows: Vec::new(),
            selected: 0,
            first: 0,
            visible: 0,
            columns: false,
            hint: String::new(),
            note: None,
            busy: Some(s.drive_line),
            alpha: 1.0,
            cover: true,
        });
    }
    let now = clock_ms();
    let alpha = ((now.saturating_sub(s.opened_ms)) as f32 / 120.0).min(1.0);
    let note = s.note.as_ref().filter(|(_, t)| now.saturating_sub(*t) < 4000).map(|(n, _)| n.clone());
    if s.phase == Phase::Quitting {
        return Some(PauseView {
            title: "QUIT",
            rows: Vec::new(),
            selected: 0,
            first: 0,
            visible: 0,
            columns: false,
            hint: String::new(),
            note: None,
            busy: Some(if s.quit_to_desktop { "SAVING AND QUITTING TO DESKTOP" } else { "SAVING AND QUITTING TO TITLE" }),
            alpha,
            cover: false,
        });
    }
    let plain = |it: &Item| Row { label: it.label.to_string(), enabled: act_of(it) != Act::Disabled, value: None, value2: None, slider: None, capturing: false };
    let (title, rows, hint) = match s.screen {
        Screen::Main => ("PAUSED", MAIN.iter().map(plain).collect(), "A  SELECT        B  BACK".to_string()),
        Screen::Quit => ("QUIT GAME", QUIT.iter().map(plain).collect(), "THE GAME IS SAVED FIRST        B  BACK".to_string()),
        Screen::Multiplayer => {
            let mut rows: Vec<Row> = MULTIPLAYER.iter().map(plain).collect();
            let session = crate::coop::session();
            let players = session.as_ref().map(|s| s.players.clone()).unwrap_or_default();
            for p in &players {
                let tag = match (p.host, p.local) {
                    (true, true) => "HOST, YOU",
                    (true, false) => "HOST",
                    (false, true) => "YOU",
                    _ => "",
                };
                rows.push(Row { label: p.name.clone(), enabled: false, value: Some(tag.to_string()), value2: None, slider: None, capturing: false });
            }
            ("MULTIPLAYER", rows, format!("{}        A  SELECT        B  BACK", crate::coop::status_line(session.as_ref())))
        }
        Screen::Settings => {
            let fov = crate::look::fov_degrees();
            let rows = SETTINGS
                .iter()
                .map(|it| {
                    let mut r = plain(it);
                    if it.act == Act::Fov {
                        r.value = Some(format!("{fov:.0}"));
                        r.slider = Some((fov - crate::look::FOV_MIN) / (crate::look::FOV_MAX - crate::look::FOV_MIN));
                    }
                    r
                })
                .collect();
            let hint = if SETTINGS[s.sel].act == Act::Fov { "LEFT / RIGHT  CHANGE        B  BACK" } else { "A  SELECT        B  BACK" };
            ("SETTINGS", rows, hint.to_string())
        }
        Screen::Controls => {
            let mut rows: Vec<Row> = CONTROLS
                .iter()
                .enumerate()
                .map(|(i, c)| Row {
                    label: c.label.to_string(),
                    enabled: true,
                    value: Some(crate::kbm::binding(c.key).map_or("-".to_string(), crate::kbm::key_name)),
                    value2: Some(match c.pad {
                        Some(p) => crate::input::pad_binding(p).unwrap_or("-").to_string(),
                        None => c.pad_fixed.to_string(),
                    }),
                    slider: None,
                    capturing: s.capture.is_some_and(|cap| cap.row == i),
                })
                .collect();
            for label in ["Restore defaults", "Back"] {
                rows.push(Row { label: label.to_string(), enabled: true, value: None, value2: None, slider: None, capturing: false });
            }
            let hint = match s.capture {
                Some(c) => format!("PRESS THE NEW KEY OR BUTTON FOR {}        ESC / START  CANCEL", CONTROLS[c.row].label.to_uppercase()),
                None => "A  CHANGE        B  BACK".to_string(),
            };
            ("CONTROLS", rows, hint)
        }
    };
    Some(PauseView {
        title,
        rows,
        selected: s.sel,
        first: if s.screen == Screen::Controls { s.scroll } else { 0 },
        visible: if s.screen == Screen::Controls { CONTROLS_VISIBLE } else { usize::MAX },
        columns: s.screen == Screen::Controls,
        hint,
        note,
        busy: None,
        alpha,
        cover: false,
    })
}
