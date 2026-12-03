//! Controller input via XInput.
//! Stage 10: log mapped button presses.
//! Stage 11: hook XInputGetState; hide RT/LT from the game.
//! Stage 12: hide the Halo buttons from the game during normal gameplay only
//! (tap/hold on X and Y), with a hold-View failsafe toggle.
//! Stage 13: also drive the weapon/grenade logic (see weapons.rs).

use std::{
    ffi::c_void,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        OnceLock,
    },
    thread,
    time::{Duration, Instant},
};

use eldenring::cs::{CSFeManHudState, CSFeManImp};
use fromsoftware_shared::FromStatic;
use retour::GenericDetour;

use crate::log;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct XInputGamepad {
    buttons: u16,
    left_trigger: u8,
    right_trigger: u8,
    thumb_lx: i16,
    thumb_ly: i16,
    thumb_rx: i16,
    thumb_ry: i16,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct XInputState {
    packet_number: u32,
    gamepad: XInputGamepad,
}

#[link(name = "xinput1_4", kind = "raw-dylib")]
unsafe extern "system" {
    fn XInputGetState(user_index: u32, state: *mut XInputState) -> u32;
}

#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn GetModuleHandleA(name: *const u8) -> *mut c_void;
    fn LoadLibraryA(name: *const u8) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
}

#[link(name = "user32", kind = "raw-dylib")]
unsafe extern "system" {
    fn EnumWindows(cb: unsafe extern "system" fn(isize, isize) -> i32, lparam: isize) -> i32;
    fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
    fn PostMessageW(hwnd: isize, msg: u32, w: usize, l: isize) -> i32;
    fn IsWindowVisible(hwnd: isize) -> i32;
}
#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn GetCurrentProcessId() -> u32;
}

/// Tells the game's windows "devices changed" (WM_DEVICECHANGE, DBT_DEVNODES_CHANGED), as Windows
/// does when a pad is plugged in: the game looks for pads again (virtual pad, development only).
fn announce_devices() -> u32 {
    unsafe extern "system" fn each(hwnd: isize, count: isize) -> i32 {
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == GetCurrentProcessId() && IsWindowVisible(hwnd) != 0 {
                PostMessageW(hwnd, 0x0219, 0x0007, 0);
                *(count as *mut u32) += 1;
            }
        }
        1
    }
    let mut n = 0u32;
    unsafe { EnumWindows(each, &mut n as *mut u32 as isize) };
    n
}

static CAPS_CALLS: AtomicU32 = AtomicU32::new(0);

type XInputGetStateFn = unsafe extern "C" fn(u32, *mut XInputState) -> u32;
type XInputGetCapabilitiesFn = unsafe extern "C" fn(u32, u32, *mut XInputCapabilities) -> u32;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct XInputCapabilities {
    kind: u8,
    sub_type: u8,
    flags: u16,
    gamepad: XInputGamepad,
    vibration: [u16; 2],
}

/// The installed hook. `call` on it runs the ORIGINAL XInputGetState.
static HOOK: OnceLock<GenericDetour<XInputGetStateFn>> = OnceLock::new();
static CAPS_HOOK: OnceLock<GenericDetour<XInputGetCapabilitiesFn>> = OnceLock::new();

/// Development only: the settings file "virtualpad" makes pad slot 0 look connected, so the game
/// polls it and an agent's scripted presses (testinput.rs) reach the game too (with no controller
/// on, Elden Ring never reads XInput). Checked at startup.
/// Development only (settings file "hidepads"): neither the game nor the mod sees the controllers
/// plugged in, as for a keyboard-and-mouse player without one.
fn pads_hidden() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::path::Path::new(&crate::paths::settings("hidepads")).exists();
        if on {
            log("INPUT: hidepads: the controllers plugged in are hidden (test)");
        }
        on
    })
}

fn virtual_pad() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        if std::path::Path::new(&crate::paths::settings("virtualpad")).exists() {
            return true;
        }
        if pads_hidden() {
            return crate::kbm::enabled();
        }
        // Keyboard and mouse players (kbm.rs): with no controller on at start the game would never
        // read XInput, and the mod's own presses for it (the whistle, the Warthog's spring jump,
        // the pause menu's Start) wouldn't reach it. Slot 0 then stands in for a controller.
        crate::kbm::enabled() && !(0..4).any(|slot| {
            let mut st = XInputState::default();
            unsafe { XInputGetState(slot, &mut st) == 0 }
        })
    })
}

/// What the game sees when it asks what's in a pad slot.
unsafe extern "C" fn caps_detour(slot: u32, flags: u32, caps: *mut XInputCapabilities) -> u32 {
    let rc = match CAPS_HOOK.get() {
        Some(_) if pads_hidden() => 1167,
        Some(h) => unsafe { h.call(slot, flags, caps) },
        None => 1167,
    };
    CAPS_CALLS.fetch_add(1, Ordering::Relaxed);
    if rc != 0 && slot == 0 && virtual_pad() && !caps.is_null() {
        unsafe {
            *caps = XInputCapabilities {
                kind: 1,     // XINPUT_DEVTYPE_GAMEPAD
                sub_type: 1, // XINPUT_DEVSUBTYPE_GAMEPAD
                flags: 0,
                gamepad: XInputGamepad {
                    buttons: 0xF3FF,
                    left_trigger: 0xFF,
                    right_trigger: 0xFF,
                    thumb_lx: -64,
                    thumb_ly: -64,
                    thumb_rx: -64,
                    thumb_ry: -64,
                },
                vibration: [0xFFFF, 0xFFFF],
            };
        }
        return 0;
    }
    rc
}
/// How many times code other than the mod called XInputGetState.
static GAME_CALLS: AtomicU32 = AtomicU32::new(0);
/// Stage the input module is running at (0 = hook not active).
static MODE: AtomicU32 = AtomicU32::new(0);
/// Master switch for hiding buttons (toggled by holding View).
static MASK_ENABLED: AtomicBool = AtomicBool::new(true);
/// True only during normal in-world gameplay (no menus open).
static IN_GAMEPLAY: AtomicBool = AtomicBool::new(false);

/// The right stick, raw (-1..1, up positive), as f32 bits; 0 when no pad.
static RIGHT_X: AtomicU32 = AtomicU32::new(0);
static RIGHT_Y: AtomicU32 = AtomicU32::new(0);

/// The right stick (raw, -1..1, up positive).
pub(crate) fn right_stick() -> (f32, f32) {
    (f32::from_bits(RIGHT_X.load(Ordering::Relaxed)), f32::from_bits(RIGHT_Y.load(Ordering::Relaxed)))
}

/// The mod's buttons are in effect (the hold-View failsafe hasn't handed everything to the game).
pub(crate) fn masking() -> bool {
    MASK_ENABLED.load(Ordering::Relaxed)
}

/// True during normal in-world gameplay (no menus open).
pub(crate) fn in_gameplay() -> bool {
    IN_GAMEPLAY.load(Ordering::Relaxed)
}
/// Left stick (-1..1, f32 bits), A presses so far, L3 held: for the Halo 2 movement controller.
static STICK_X: AtomicU32 = AtomicU32::new(0);
static STICK_Y: AtomicU32 = AtomicU32::new(0);
static JUMP_PRESSES: AtomicU32 = AtomicU32::new(0);
/// A is held (raw pad).
static A_HELD: AtomicBool = AtomicBool::new(false);

/// A is held on the pad (ladder.rs: sliding down).
pub(crate) fn a_held() -> bool {
    A_HELD.load(Ordering::Relaxed)
}
/// B held (the Banshee's boost).
static B_HELD: AtomicBool = AtomicBool::new(false);
pub(crate) fn b_held() -> bool {
    B_HELD.load(Ordering::Relaxed)
}
/// LT held (the Banshee's boost, as in Halo 3 and Reach).
static LT_HELD: AtomicBool = AtomicBool::new(false);
pub(crate) fn lt_held() -> bool {
    LT_HELD.load(Ordering::Relaxed)
}
static CROUCH_HELD: AtomicBool = AtomicBool::new(false);

pub(crate) struct MovementInput {
    pub forward: f32,
    pub right: f32,
    pub jump_presses: u32,
    pub crouch: bool,
}

pub(crate) fn movement_input() -> MovementInput {
    MovementInput {
        forward: f32::from_bits(STICK_Y.load(Ordering::Relaxed)),
        right: f32::from_bits(STICK_X.load(Ordering::Relaxed)),
        jump_presses: JUMP_PRESSES.load(Ordering::Relaxed),
        crouch: CROUCH_HELD.load(Ordering::Relaxed),
    }
}

/// Y is being held through to the game (interact: doors, levers, items, graces).
pub(crate) fn interact_held() -> bool {
    PASS_Y.load(Ordering::Relaxed)
}

/// Talk mode: after Y hands an interaction to the game (NPC, grace, fog wall), until the player
/// pushes the left stick to walk off. The game keeps the character and A goes to the game (it
/// advances dialogue) instead of jumping: Halo's jump cancelled Melina's dialogue (user, 2026-10-24).
static TALK_MODE: AtomicBool = AtomicBool::new(false);
pub(crate) fn talk_mode() -> bool {
    TALK_MODE.load(Ordering::Relaxed)
}
/// Ends talk mode (Chief got on a ladder: A is Halo's again).
pub(crate) fn end_talk_mode() {
    if TALK_MODE.swap(false, Ordering::Relaxed) {
        log("INPUT: talk mode off (on a ladder)");
    }
}

/// When Y last went through to the game (ms on the input clock; 0 = never).
static INTERACT_AT_MS: AtomicU32 = AtomicU32::new(0);
fn input_clock_ms() -> u32 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u32 + 1
}
/// The white light at a dungeon's end ("Return to entrance", ActionButtonText 9290): the game asks
/// "Return to entrance?" with NO picked, so its YES is pressed for you under the Halo loading screen,
/// which goes up at the press (user, 2026-11-21: "csn we make a prompt that lets players teleport
/// out"; the light seemed broken: A on the dialog answered NO; then "just make it go ahead and do
/// it").
const RETURN_TO_ENTRANCE_TEXT: i32 = 9290;
static RETURN_YES: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);

pub(crate) fn note_interaction() {
    INTERACT_AT_MS.store(input_clock_ms(), Ordering::Relaxed);
    if !TALK_MODE.swap(true, Ordering::Relaxed) {
        log("INPUT: talk mode (A goes to the game until you move the left stick)");
    }
}
/// The game was given an interaction within the last `secs` seconds (its walk-through and event
/// animations, like the fog wall's, run on after the button is let go).
pub(crate) fn interacted_within(secs: f32) -> bool {
    let at = INTERACT_AT_MS.load(Ordering::Relaxed);
    at != 0 && input_clock_ms().saturating_sub(at) as f32 <= secs * 1000.0
}

/// Stick value with a radial dead zone, rescaled to 0..1 outside it.
fn stick(x: i16, y: i16) -> (f32, f32) {
    const DEAD: f32 = 7849.0 / 32767.0; // XINPUT_GAMEPAD_LEFT_THUMB_DEADZONE
    let (fx, fy) = (x as f32 / 32767.0, y as f32 / 32767.0);
    let m = (fx * fx + fy * fy).sqrt();
    if m <= DEAD {
        return (0.0, 0.0);
    }
    let k = ((m - DEAD) / (1.0 - DEAD)).min(1.0) / m;
    (fx * k, fy * k)
}

/// X / Y are passed to the game only while held past the tap threshold.
static PASS_X: AtomicBool = AtomicBool::new(false);

/// Elden Ring's items are off (user, 2026-10-31: "disable item usage"): X never reaches the game's
/// "use item" (flasks, consumables, the whistle) and Y + D-pad never reaches the pouch. Chief heals
/// by his shield; the Warthog comes with D-pad up (warthog.rs presses "use item" itself, with the
/// Spectral Steed Whistle selected, which it keeps in the quick items).
fn flask_goods(id: u32) -> bool {
    matches!(id, 1000..=1025 | 1050..=1075 | 250 | 251)
}

/// A quick slot holding a flask (warthog.rs puts the whistle there when no slot is free).
pub(crate) fn is_flask_slot(h: eldenring::cs::GaitemHandle) -> bool {
    h.category_raw() == 3 && flask_goods(h.selector())
}

/// The flasks can't be used at all, from the inventory menu either (user, 2026-11-07: "disable the
/// flasks completely as you can actually still use them and make their animations play if you
/// select them in your inventory"): their goods rows lose "usable" (alive, as a phantom, in
/// multiplayer). Once, when the params are loaded. Game thread.
pub(crate) fn disable_flasks() {
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.load(Ordering::Relaxed) {
        return;
    }
    let Ok(repo) = (unsafe { eldenring::cs::SoloParamRepository::instance_mut() }) else { return };
    // At the title screen the goods params aren't loaded yet, and the library panics on them (a 1.22
    // package test sat at the title: 857 panics in the log).
    if !crate::param_ready::<eldenring::cs::EquipParamGoods>(repo) {
        return;
    }
    let mut n = 0;
    for id in (1000..=1025).chain(1050..=1075).chain([250, 251]) {
        if let Some(g) = repo.get_mut::<eldenring::cs::EquipParamGoods>(id) {
            g.set_enable_live(false);
            g.set_enable_white(false);
            g.set_enable_black(false);
            g.set_enable_gray(false);
            g.set_enable_multi(false);
            n += 1;
        }
    }
    if n > 0 {
        DONE.store(true, Ordering::Relaxed);
        log(&format!("ITEMS: {n} flask rows made unusable"));
    }
}

/// No item pop-ups (user, 2026-11-21: "remove all item pompts that pop up when something is picked up
/// or given"): every goods, weapon, armour, talisman and Ash of War row's pickup log line and item
/// dialog off (EquipParam* showLogCondType / showDialogCondType). Once, when the params are in.
pub(crate) fn quiet_item_popups() {
    use eldenring::cs::{EquipParamAccessory, EquipParamGem, EquipParamGoods, EquipParamProtector, EquipParamWeapon, SoloParamRepository};
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.load(Ordering::Relaxed) {
        return;
    }
    let Ok(repo) = (unsafe { SoloParamRepository::instance_mut() }) else { return };
    if !crate::param_ready::<EquipParamGoods>(repo)
        || !crate::param_ready::<EquipParamWeapon>(repo)
        || !crate::param_ready::<EquipParamProtector>(repo)
        || !crate::param_ready::<EquipParamAccessory>(repo)
        || !crate::param_ready::<EquipParamGem>(repo)
    {
        return;
    }
    // How many rows had a log line or a dialog (by its condition), for the log.
    let mut logs = 0;
    let mut dialogs = [0u32; 4];
    let mut rows = 0;
    macro_rules! quiet {
        ($p:ty) => {
            for (_, r) in repo.rows_mut::<$p>() {
                rows += 1;
                logs += r.show_log_cond_type() as u32;
                dialogs[(r.show_dialog_cond_type() & 3) as usize] += 1;
                r.set_show_log_cond_type(false);
                r.set_show_dialog_cond_type(0);
            }
        };
    }
    quiet!(EquipParamGoods);
    quiet!(EquipParamWeapon);
    quiet!(EquipParamProtector);
    quiet!(EquipParamAccessory);
    quiet!(EquipParamGem);
    if rows > 0 {
        DONE.store(true, Ordering::Relaxed);
        log(&format!(
            "ITEMS: pickup pop-ups off on {rows} item rows (had a log line: {logs}; dialog conditions 0/1/2/3: {dialogs:?})"
        ));
    }
}

/// Game thread, every frame: logs the selected quick item when it changes.
pub fn update_quick_item() {
    let Ok(player) = (unsafe { eldenring::cs::PlayerIns::local_player_mut() }) else { return };
    let items = unsafe { &player.player_game_data.as_ref().equipment.equip_item_data };
    let sel = items.selected_quick_slot;
    let goods = (0..items.quick_slots.len() as i32).contains(&sel).then(|| items.quick_slots[sel as usize].gaitem_handle)
        .filter(|h| h.category_raw() == 3).map(|h| h.selector());
    static LAST: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(-2);
    let key = goods.map_or(-1, |g| g as i64);
    if LAST.swap(key, Ordering::Relaxed) != key {
        log(&format!("INPUT: quick item {} (slot {sel})", goods.map_or("not goods".to_string(), |g| format!("goods {g}"))));
    }
}
static PASS_Y: AtomicBool = AtomicBool::new(false);
/// A Y handed to the game's prompt reaches it in at least this many of the game's own input reads,
/// however short the tap: with frames running slow, a quick tap fell between two reads and the game
/// never saw it (user, 2026-11-11: the Stranded Graveyard's door "wouldnt work until i spammed it").
const PASS_Y_MIN_READS: u32 = 3;
static PASS_Y_READS: AtomicU32 = AtomicU32::new(0);
static PASS_Y_LATCHED: AtomicBool = AtomicBool::new(false);
/// The latched Y just ended: the game gets a new packet so it sees the release.
static PASS_Y_RELEASE: AtomicBool = AtomicBool::new(false);

const HOLD_THRESHOLD: Duration = Duration::from_millis(400);
const FAILSAFE_HOLD: Duration = Duration::from_secs(1);

pub const FIRE: u32 = 1 << 0;
pub const GRENADE: u32 = 1 << 1;
pub const JUMP: u32 = 1 << 2;
pub const MELEE: u32 = 1 << 3;
pub const SWITCH_WEAPON: u32 = 1 << 4;
pub const RELOAD: u32 = 1 << 5;
pub const SWITCH_GRENADE: u32 = 1 << 6;
pub const ZOOM: u32 = 1 << 7;
pub const FLASHLIGHT: u32 = 1 << 8;
/// Armor abilities (abilities.rs; user, 2026-11-24): RB uses the selected one (or a carried Halo 3
/// item first), D-pad left / right cycle them; the flashlight moved to D-pad down.
pub const ABILITY: u32 = 1 << 9;
pub const ABILITY_PREV: u32 = 1 << 10;
pub const ABILITY_NEXT: u32 = 1 << 11;

const NAMES: [(u32, &str); 12] = [
    (FIRE, "FIRE (RT)"),
    (GRENADE, "GRENADE (LT)"),
    (JUMP, "JUMP (A)"),
    (MELEE, "MELEE (B)"),
    (SWITCH_WEAPON, "SWITCH WEAPON (Y)"),
    (RELOAD, "RELOAD (X)"),
    (SWITCH_GRENADE, "SWITCH GRENADE (LB)"),
    (ZOOM, "ZOOM (R3)"),
    (FLASHLIGHT, "FLASHLIGHT (D-PAD DOWN)"),
    (ABILITY, "ARMOR ABILITY (RB)"),
    (ABILITY_PREV, "PREVIOUS ABILITY (D-PAD LEFT)"),
    (ABILITY_NEXT, "NEXT ABILITY (D-PAD RIGHT)"),
];

const TRIGGER_THRESHOLD: u8 = 60;

const BTN_DPAD_UP: u16 = 0x0001;
const BTN_DPAD_DOWN: u16 = 0x0002;
const BTN_DPAD_LEFT: u16 = 0x0004;
const BTN_DPAD_RIGHT: u16 = 0x0008;
const BTN_DPAD_ALL: u16 = 0x000F;
const BTN_BACK: u16 = 0x0020;
const BTN_START: u16 = 0x0010;
const BTN_LEFT_THUMB: u16 = 0x0040;
const BTN_RIGHT_THUMB: u16 = 0x0080;
const BTN_LEFT_SHOULDER: u16 = 0x0100;
const BTN_RIGHT_SHOULDER: u16 = 0x0200;
const BTN_A: u16 = 0x1000;
const BTN_B: u16 = 0x2000;
const BTN_X: u16 = 0x4000;
const BTN_Y: u16 = 0x8000;

/// The controller's Halo controls can be moved to other buttons (user, 2026-11-14: "the ability for
/// players to change their controls if they have their own way of playing"; the pause menu's
/// Controls, settings file "pad": `jump=RB` lines). In normal play the pad is remapped where it is
/// read, for the mod and for the game alike (the game's interact on Y, its jump on A and so on follow
/// the moved buttons); its menus keep the standard buttons.
///
/// The controls' default buttons (a slot each, the order of `PAD_ACTIONS`).
const PAD_SLOTS: [(&str, u16); 14] = [
    ("A", BTN_A),
    ("B", BTN_B),
    ("X", BTN_X),
    ("Y", BTN_Y),
    ("LB", BTN_LEFT_SHOULDER),
    ("RB", BTN_RIGHT_SHOULDER),
    ("LT", 0),
    ("RT", 0),
    ("LS", BTN_LEFT_THUMB),
    ("RS", BTN_RIGHT_THUMB),
    ("DPAD UP", BTN_DPAD_UP),
    ("DPAD DOWN", BTN_DPAD_DOWN),
    ("DPAD LEFT", BTN_DPAD_LEFT),
    ("DPAD RIGHT", BTN_DPAD_RIGHT),
];
const SLOT_LT: usize = 6;
const SLOT_RT: usize = 7;
/// The settings file's names of the controls on the slots above.
/// (2026-11-26) RB became the armor ability (abilities.rs); the flashlight moved to D-pad down and
/// D-pad left / right cycle the abilities.
pub(crate) const PAD_ACTIONS: [&str; 14] = [
    "jump", "melee", "reload", "switch_weapon", "switch_grenade", "ability", "grenade", "fire", "crouch", "zoom", "warthog", "flashlight",
    "ability_prev", "ability_next",
];
const PAD_SLOT_BITS: u16 = BTN_A
    | BTN_B
    | BTN_X
    | BTN_Y
    | BTN_LEFT_SHOULDER
    | BTN_RIGHT_SHOULDER
    | BTN_LEFT_THUMB
    | BTN_RIGHT_THUMB
    | BTN_DPAD_UP
    | BTN_DPAD_DOWN
    | BTN_DPAD_LEFT
    | BTN_DPAD_RIGHT;
const PAD_COUNT: usize = PAD_SLOTS.len();

/// For each control (slot index), the button that does it now.
static PAD_MAP: [std::sync::atomic::AtomicU8; PAD_COUNT] = [const { std::sync::atomic::AtomicU8::new(0) }; PAD_COUNT];
static PAD_REMAPPED: AtomicBool = AtomicBool::new(false);

fn pad_slot(name: &str) -> Option<usize> {
    let n = name.trim().to_ascii_uppercase().replace(['_', '-'], " ");
    let n = match n.as_str() {
        "L3" => "LS",
        "R3" => "RS",
        "UP" | "DPADUP" => "DPAD UP",
        "DOWN" | "DPADDOWN" => "DPAD DOWN",
        "LEFT" | "DPADLEFT" => "DPAD LEFT",
        "RIGHT" | "DPADRIGHT" => "DPAD RIGHT",
        other => other,
    };
    PAD_SLOTS.iter().position(|(s, _)| *s == n)
}

fn pad_map_publish(map: &[usize; PAD_COUNT]) {
    for (i, m) in map.iter().enumerate() {
        PAD_MAP[i].store(*m as u8, Ordering::Relaxed);
    }
    PAD_REMAPPED.store(map.iter().enumerate().any(|(i, m)| i != *m), Ordering::Relaxed);
}

fn pad_map_now() -> [usize; PAD_COUNT] {
    pad_map_load();
    std::array::from_fn(|i| PAD_MAP[i].load(Ordering::Relaxed) as usize)
}

/// Reads the settings file once.
fn pad_map_load() {
    static DONE: OnceLock<()> = OnceLock::new();
    DONE.get_or_init(|| {
        let mut map: [usize; PAD_COUNT] = std::array::from_fn(|i| i);
        let text = std::fs::read_to_string(crate::paths::settings("pad")).unwrap_or_default();
        let mut set = [false; PAD_COUNT];
        let lines: Vec<(usize, usize)> = text
            .lines()
            .filter_map(|line| {
                let line = line.split('#').next().unwrap_or("").trim();
                let (k, v) = line.split_once('=')?;
                Some((PAD_ACTIONS.iter().position(|n| n.eq_ignore_ascii_case(k.trim()))?, pad_slot(v)?))
            })
            .collect();
        // Files from before the armor abilities (no "ability" line) saved the flashlight on RB, its
        // old default: that line is dropped so the flashlight takes D-pad down and RB the ability.
        let old_file = !lines.iter().any(|(a, _)| PAD_ACTIONS[*a] == "ability");
        for (a, s) in lines {
            if old_file && PAD_ACTIONS[a] == "flashlight" && PAD_SLOTS[s].0 == "RB" {
                continue;
            }
            map[a] = s;
            set[a] = true;
        }
        // A control left on its default button that a saved control now uses takes a button no
        // control has (the controls added later had no line in older files).
        for a in 0..PAD_COUNT {
            if !set[a] && (0..PAD_COUNT).any(|b| b != a && set[b] && map[b] == map[a]) {
                if let Some(free) = (0..PAD_COUNT).find(|s| !map.contains(s)) {
                    log(&format!("INPUT: controller: {} was on {}, taken by a saved control: moved to {}", PAD_ACTIONS[a], PAD_SLOTS[map[a]].0, PAD_SLOTS[free].0));
                    map[a] = free;
                }
            }
        }
        pad_map_publish(&map);
        if PAD_REMAPPED.load(Ordering::Relaxed) {
            log(&format!(
                "INPUT: controller remapped: {}",
                (0..PAD_COUNT).filter(|i| map[*i] != *i).map(|i| format!("{} on {}", PAD_ACTIONS[i], PAD_SLOTS[map[i]].0)).collect::<Vec<_>>().join(", ")
            ));
        }
    });
}

/// A control's button (the pause menu's Controls): None for a control the pad doesn't have.
pub(crate) fn pad_binding(action: &str) -> Option<&'static str> {
    let a = PAD_ACTIONS.iter().position(|n| *n == action)?;
    Some(PAD_SLOTS[pad_map_now()[a]].0)
}

/// Puts a control on a button; the control that was on it takes this one's old button. Saved.
pub(crate) fn pad_rebind(action: &str, slot: usize) {
    let Some(a) = PAD_ACTIONS.iter().position(|n| *n == action) else { return };
    if slot >= PAD_SLOTS.len() {
        return;
    }
    let mut map = pad_map_now();
    let old = map[a];
    let mut changed = vec![a];
    if let Some(other) = (0..PAD_COUNT).find(|i| *i != a && map[*i] == slot) {
        map[other] = old;
        changed.push(other);
    }
    map[a] = slot;
    pad_map_publish(&map);
    let pairs: Vec<(&str, String)> = changed.iter().map(|i| (PAD_ACTIONS[*i], PAD_SLOTS[map[*i]].0.replace(' ', "_"))).collect();
    log(&format!("INPUT: controller: {}", pairs.iter().map(|(k, v)| format!("{k} on {v}")).collect::<Vec<_>>().join(", ")));
    crate::paths::set_settings("pad", &pairs);
}

/// Every control back on its default button (saved).
pub(crate) fn pad_reset() {
    let map: [usize; PAD_COUNT] = std::array::from_fn(|i| i);
    pad_map_publish(&map);
    log("INPUT: controller: default buttons");
    crate::paths::set_settings("pad", &(0..PAD_COUNT).map(|i| (PAD_ACTIONS[i], PAD_SLOTS[i].0.replace(' ', "_"))).collect::<Vec<_>>());
}

/// The buttons (slot indices, as bits) held on a pad state: the pause menu's capture.
pub(crate) fn pad_slots_held(buttons: u16, lt: u8, rt: u8) -> u16 {
    let mut held = 0u16;
    for (i, (_, bit)) in PAD_SLOTS.iter().enumerate() {
        let on = match i {
            SLOT_LT => lt > TRIGGER_THRESHOLD,
            SLOT_RT => rt > TRIGGER_THRESHOLD,
            _ => buttons & bit != 0,
        };
        if on {
            held |= 1 << i;
        }
    }
    held
}

/// Remaps a pad state's Halo controls (normal play: `remap_now`).
fn remap(g: &mut XInputGamepad) {
    if !PAD_REMAPPED.load(Ordering::Relaxed) {
        return;
    }
    let src = *g;
    let value = |slot: usize| -> u8 {
        match slot {
            SLOT_LT => src.left_trigger,
            SLOT_RT => src.right_trigger,
            s if src.buttons & PAD_SLOTS[s].1 != 0 => 255,
            _ => 0,
        }
    };
    let mut buttons = src.buttons & !PAD_SLOT_BITS;
    let (mut lt, mut rt) = (0u8, 0u8);
    for action in 0..PAD_SLOTS.len() {
        let v = value(PAD_MAP[action].load(Ordering::Relaxed) as usize);
        match action {
            SLOT_LT => lt = lt.max(v),
            SLOT_RT => rt = rt.max(v),
            a if v > TRIGGER_THRESHOLD => buttons |= PAD_SLOTS[a].1,
            _ => {}
        }
    }
    g.buttons = buttons;
    g.left_trigger = lt;
    g.right_trigger = rt;
}

/// Normal play with the Halo controls on: the pad is remapped.
fn remap_now() -> bool {
    pad_map_load();
    MODE.load(Ordering::Relaxed) >= 12
        && MASK_ENABLED.load(Ordering::Relaxed)
        && IN_GAMEPLAY.load(Ordering::Relaxed)
        && !crate::restmenu::open()
        && !crate::pausemenu::has_input()
        && !crate::warthog::menu_open()
}

fn map(g: &XInputGamepad) -> u32 {
    let mut m = 0;
    if g.right_trigger > TRIGGER_THRESHOLD {
        m |= FIRE;
    }
    if g.left_trigger > TRIGGER_THRESHOLD {
        m |= GRENADE;
    }
    if g.buttons & BTN_A != 0 {
        m |= JUMP;
    }
    if g.buttons & BTN_B != 0 {
        m |= MELEE;
    }
    if g.buttons & BTN_Y != 0 {
        m |= SWITCH_WEAPON;
    }
    if g.buttons & BTN_X != 0 {
        m |= RELOAD;
    }
    if g.buttons & BTN_LEFT_SHOULDER != 0 {
        m |= SWITCH_GRENADE;
    }
    if g.buttons & BTN_RIGHT_THUMB != 0 {
        m |= ZOOM;
    }
    if g.buttons & BTN_RIGHT_SHOULDER != 0 {
        m |= ABILITY;
    }
    if g.buttons & BTN_DPAD_DOWN != 0 {
        m |= FLASHLIGHT;
    }
    if g.buttons & BTN_DPAD_LEFT != 0 {
        m |= ABILITY_PREV;
    }
    if g.buttons & BTN_DPAD_RIGHT != 0 {
        m |= ABILITY_NEXT;
    }
    m
}

/// What the game sees.
unsafe extern "C" fn detour(slot: u32, st: *mut XInputState) -> u32 {
    let _p = crate::prof::span("input");
    let mut rc = match HOOK.get() {
        Some(_) if pads_hidden() => 1167,
        Some(h) => unsafe { h.call(slot, st) },
        None => 1167, // ERROR_DEVICE_NOT_CONNECTED (not expected)
    };
    GAME_CALLS.fetch_add(1, Ordering::Relaxed);

    // Scripted test presses (testinput.rs) on the pad the mod reads, even with none connected; then
    // the player's own button layout (the test presses are the pad's buttons); then the keyboard,
    // which presses the controls themselves.
    let overlay = !st.is_null() && slot == PAD_SLOT.load(Ordering::Relaxed) && (crate::testinput::active() || virtual_pad() || crate::kbm::used());
    if overlay {
        if rc != 0 {
            unsafe { *st = XInputState::default() };
            rc = 0;
        }
        unsafe { overlay_pad_test(&mut *st) };
    }
    if rc == 0 && !st.is_null() && remap_now() {
        unsafe { remap(&mut (*st).gamepad) };
    }
    if overlay {
        unsafe { overlay_keyboard(&mut *st) };
    }

    if rc == 0 && !st.is_null() {
        let mode = MODE.load(Ordering::Relaxed);
        // The mod's own L3 press for the game: a new packet each read while it is down and just
        // after, or the game takes the state for one it has already seen and never sees the press.
        let mut bump = false;
        if mode == 11 {
            unsafe {
                (*st).gamepad.right_trigger = 0;
                (*st).gamepad.left_trigger = 0;
            }
        } else if mode >= 12
            && MASK_ENABLED.load(Ordering::Relaxed)
            && IN_GAMEPLAY.load(Ordering::Relaxed)
        {
            let g = unsafe { &mut (*st).gamepad };
            let hog = crate::warthog::active();
            g.right_trigger = 0;
            g.left_trigger = 0;
            g.buttons &= !(BTN_LEFT_SHOULDER | BTN_RIGHT_SHOULDER | BTN_RIGHT_THUMB);
            // B is Halo's melee on foot; in the Warthog it's Torrent's dash (the gas).
            if !hog {
                g.buttons &= !BTN_B;
            }
            // D-pad up opens the vehicle menu (it only cycled spells, which Chief doesn't use).
            if crate::warthog::settings().enabled {
                g.buttons &= !BTN_DPAD_UP;
            }
            // D-pad down / left / right are the flashlight and the armor abilities (Elden Ring's
            // quick item and armament cycling would act too).
            g.buttons &= !(BTN_DPAD_DOWN | BTN_DPAD_LEFT | BTN_DPAD_RIGHT);
            // In the Warthog: no jumping, and the left stick click is the horn.
            if hog {
                g.buttons &= !(BTN_A | BTN_LEFT_THUMB);
                // Into a grav lift (a spirit spring): jump pressed for the Warthog, so Elden Ring's
                // spring jump throws it up (gravlift.rs; 2026-11-06).
                if crate::gravlift::force_jump() {
                    g.buttons |= BTN_A;
                }
            }
            // No Elden Ring items: X (use item) never goes through.
            g.buttons &= !BTN_X;
            // Elden Ring's crouch (a toggle) never either: Halo's crouch is the mod's. A press that
            // reached the game while it had Chief left its character crouched under him (the view
            // in the floor, a short jump; movement.rs). The mod presses it only to undo that.
            g.buttons &= !BTN_LEFT_THUMB;
            match crate::movement::game_crouch_press() {
                Some(true) => {
                    g.buttons |= BTN_LEFT_THUMB;
                    bump = true;
                }
                Some(false) => bump = true,
                None => {}
            }
            // Cortana uploaded: the grace's Y goes to the game now (terminal.rs).
            static INJECTING: AtomicBool = AtomicBool::new(false);
            let inject = crate::terminal::inject_y();
            if inject && !INJECTING.swap(true, Ordering::Relaxed) {
                note_interaction();
                log("ACTION: Cortana uploaded -> Y to the game's prompt (the grace)");
            } else if !inject && INJECTING.swap(false, Ordering::Relaxed) {
                bump = true; // the release, as a new packet too
            }
            let latched = PASS_Y_READS
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
                .is_ok();
            if latched && PASS_Y_READS.load(Ordering::Relaxed) == 0 {
                PASS_Y_RELEASE.store(true, Ordering::Relaxed);
            }
            if inject {
                // A new packet each read: with the pad otherwise unchanged the game took the state for
                // one it had seen and never opened the grace menu (user, 2026-11-11: "when trying to
                // rest again the character freezes in place and nothing happens").
                g.buttons |= BTN_Y;
                bump = true;
            } else if latched && !PASS_Y.load(Ordering::Relaxed) {
                // A short tap for the game's prompt, still held for the game (a new packet each read).
                g.buttons |= BTN_Y;
                g.buttons &= !BTN_DPAD_ALL;
                bump = true;
            } else if !PASS_Y.load(Ordering::Relaxed) {
                g.buttons &= !BTN_Y;
                if PASS_Y_RELEASE.swap(false, Ordering::Relaxed) {
                    bump = true;
                }
            } else {
                // Y held through to the game: no pouch (Y + D-pad uses its items).
                g.buttons &= !BTN_DPAD_ALL;
            }
            // The whistle: "use item" pressed for a moment with it selected (after X's masking above).
            // Each read a new packet, and the release too: with the pad otherwise unchanged (the player
            // holding still after the vehicle menu) the game took the state for one it had seen and
            // never blew the whistle (user, 2026-11-15: "i cant summon a vehicle"; every failed call
            // lacked "the game sees use-item").
            static WHISTLE_HELD: AtomicBool = AtomicBool::new(false);
            if crate::warthog::force_use_item() {
                g.buttons |= BTN_X;
                bump = true;
                WHISTLE_HELD.store(true, Ordering::Relaxed);
            } else if WHISTLE_HELD.swap(false, Ordering::Relaxed) {
                bump = true;
            }
            // Halo 2's look drives the camera (look.rs): the game doesn't turn it from the stick.
            if crate::look::active() {
                g.thumb_rx = 0;
                g.thumb_ry = 0;
            }
            // Halo 2 movement drives the character: the game doesn't walk, jump or crouch.
            if crate::movement::driving() {
                g.thumb_lx = 0;
                g.thumb_ly = 0;
                g.buttons &= !(BTN_A | BTN_LEFT_THUMB);
            } else if crate::movement::hold_still() {
                // Into a fog wall: the game's walk-through can't be walked or jumped out of.
                g.thumb_lx = 0;
                g.thumb_ly = 0;
                g.buttons &= !(BTN_A | BTN_LEFT_THUMB);
            } else if crate::movement::hide_stick() {
                // The game is finishing a move of its own (a push, a stagger): it doesn't walk.
                g.thumb_lx = 0;
                g.thumb_ly = 0;
            }
            // The Banshee down: the game walks Torrent a step (warthog.rs, before the get-off whistle).
            if crate::warthog::nudge() {
                g.thumb_lx = 0;
                g.thumb_ly = 16000;
                bump = true; // (a new packet: see the whistle above)
            }
            // Flying the Banshee (warthog.rs moves Torrent): no stick, jump or dash for the game.
            if crate::warthog::flying() {
                g.thumb_lx = 0;
                g.thumb_ly = 0;
                g.buttons &= !(BTN_A | BTN_B | BTN_LEFT_THUMB);
            }
            // On a ladder the mod climbs (ladder.rs): the game gets the stick only to get off.
            if let Some(v) = crate::ladder::stick_override() {
                g.thumb_lx = 0;
                g.thumb_ly = v;
            }
            // Walking into a ladder grabs it (ladder.rs presses the game's interact).
            if crate::ladder::press_y() {
                g.buttons |= BTN_Y;
            }
            // A on a ladder: Elden Ring can't let go, so it slides down (its B).
            if crate::ladder::a_slides() && g.buttons & BTN_A != 0 {
                g.buttons &= !BTN_A;
                g.buttons |= BTN_B;
            }
            // Getting off a vehicle: the game's dismount is its crouch (warthog.rs).
            if crate::warthog::press_dismount() {
                g.buttons |= BTN_LEFT_THUMB;
                bump = true;
            }
        }
        // The terminal's rest menu has the pad (restmenu.rs), in the game's menus too: the game gets
        // only the mod's presses (Y to rest, B to close its grace menu).
        if crate::newgame::has_input() {
            // New Game's screens (newgame.rs), at the title where `mode` is below 12: the game gets
            // no pad at all, only the mod's own keys (the player's D-pad had moved Elden Ring's base
            // list along with the Spartan list: user's 2026-11-21 test started as a Warrior).
            unsafe { (*st).gamepad = XInputGamepad::default() };
            bump = true;
        } else if mode >= 12 && (crate::restmenu::open() || crate::warthog::menu_open()) {
            let g = unsafe { &mut (*st).gamepad };
            let y = crate::terminal::inject_y();
            *g = XInputGamepad::default();
            if y {
                g.buttons |= BTN_Y;
            }
            if crate::restmenu::inject_b() {
                g.buttons |= BTN_B;
            }
            bump = true;
        } else if mode >= 12 && crate::pausemenu::has_input() {
            // The Halo pause menu (pausemenu.rs) has the pad: the game gets only its steering presses.
            let g = unsafe { &mut (*st).gamepad };
            let presses = crate::pausemenu::inject();
            *g = XInputGamepad::default();
            g.buttons |= presses;
            bump = true;
        } else if mode >= 12 && crate::restmenu::inject_b() {
            // After Melina's talk (the menu stepped aside): B closes the grace menu she returned to.
            unsafe { (*st).gamepad.buttons |= BTN_B };
            bump = true;
        }
        if bump {
            unsafe {
                (*st).packet_number = (*st).packet_number.wrapping_add(1 + TEST_PACKETS.fetch_add(1, Ordering::Relaxed));
            }
        }
        // (2026-11-06) Start pressed again for the game's menu (movement.rs menu_tick).
        if crate::movement::start_replay() {
            unsafe {
                (*st).gamepad.buttons |= BTN_START;
                (*st).packet_number = (*st).packet_number.wrapping_add(1 + TEST_PACKETS.fetch_add(1, Ordering::Relaxed));
            }
        }
    }
    rc
}

fn install_hook() -> bool {
    unsafe {
        let name = b"xinput1_4.dll\0";
        let mut module = GetModuleHandleA(name.as_ptr());
        if module.is_null() {
            module = LoadLibraryA(name.as_ptr());
        }
        if module.is_null() {
            log("INPUT: could not find xinput1_4.dll; no hook installed.");
            return false;
        }
        let target = GetProcAddress(module, b"XInputGetState\0".as_ptr());
        if target.is_null() {
            log("INPUT: XInputGetState not found; no hook installed.");
            return false;
        }
        if HOOK.get().is_some() {
            // Installed early (virtual pad).
            return true;
        }
        if virtual_pad() && CAPS_HOOK.get().is_none() {
            let caps = GetProcAddress(module, b"XInputGetCapabilities\0".as_ptr());
            if !caps.is_null() {
                let caps_fn: XInputGetCapabilitiesFn = std::mem::transmute(caps);
                let detour_caps: XInputGetCapabilitiesFn = caps_detour;
                if let Ok(h) = GenericDetour::<XInputGetCapabilitiesFn>::new(caps_fn, detour_caps) {
                    if CAPS_HOOK.set(h).is_ok() {
                        if let Some(h) = CAPS_HOOK.get() {
                            let ok = h.enable().is_ok();
                            let why = if std::path::Path::new(&crate::paths::settings("virtualpad")).exists() {
                                "development test setting"
                            } else {
                                "no controller plugged in: keyboard and mouse"
                            };
                            log(&format!("INPUT: virtual pad in slot 0 ({why}){}", if ok { "" } else { ": hook failed" }));
                        }
                    }
                }
            }
        }
        let target_fn: XInputGetStateFn = std::mem::transmute(target);
        let detour_fn: XInputGetStateFn = detour;
        match GenericDetour::<XInputGetStateFn>::new(target_fn, detour_fn) {
            Ok(hook) => {
                // Store BEFORE enabling, so the detour always has something to call.
                if HOOK.set(hook).is_err() {
                    log("INPUT: hook was already installed.");
                    return false;
                }
                match HOOK.get() {
                    Some(h) => match h.enable() {
                        Ok(()) => true,
                        Err(e) => {
                            log(&format!("INPUT: enabling hook failed: {e:?}"));
                            false
                        }
                    },
                    None => false,
                }
            }
            Err(e) => {
                log(&format!("INPUT: creating hook failed: {e:?}"));
                false
            }
        }
    }
}

/// Development only (settings file "virtualpad"): the pad hooks go in as the DLL loads, before
/// the game looks for pads, so it sees slot 0 as connected and reads the scripted presses.
pub fn early_virtual_pad() {
    if virtual_pad() && install_hook() {
        log("INPUT: virtual pad hooks installed early");
    }
}

/// True if a DLL with this file name is loaded in the game process.
pub(crate) fn module_loaded(name: &str) -> bool {
    let mut z: Vec<u8> = name.bytes().collect();
    z.push(0);
    !unsafe { GetModuleHandleA(z.as_ptr()) }.is_null()
}

fn log_loaded_xinput() {
    let names: [&[u8]; 5] = [
        b"xinput1_4.dll\0",
        b"xinput1_3.dll\0",
        b"xinput9_1_0.dll\0",
        b"xinput1_2.dll\0",
        b"xinput1_1.dll\0",
    ];
    let mut found = String::new();
    for n in names {
        if !unsafe { GetModuleHandleA(n.as_ptr()) }.is_null() {
            found += std::str::from_utf8(&n[..n.len() - 1]).unwrap_or("?");
            found += " ";
        }
    }
    if found.is_empty() {
        found = "(none)".into();
    }
    log(&format!("INPUT: XInput DLLs loaded in the game process: {found}"));
}

/// Reads the real pad state, bypassing our own hook.
fn raw_get_state(slot: u32, st: &mut XInputState) -> u32 {
    if pads_hidden() {
        return 1167;
    }
    unsafe {
        match HOOK.get() {
            Some(h) => h.call(slot, st),
            None => XInputGetState(slot, st),
        }
    }
}

/// The XInput slot the mod reads (scripted test presses go there too).
static PAD_SLOT: AtomicU32 = AtomicU32::new(0);
static TEST_PACKETS: AtomicU32 = AtomicU32::new(0);

/// Adds the scripted test presses to a pad state; a new packet number so the game notices.
fn overlay_pad_test(st: &mut XInputState) {
    let g = &mut st.gamepad;
    let sticks = [&mut g.thumb_lx, &mut g.thumb_ly, &mut g.thumb_rx, &mut g.thumb_ry];
    if crate::testinput::apply(&mut g.buttons, &mut g.left_trigger, &mut g.right_trigger, sticks) {
        st.packet_number = st.packet_number.wrapping_add(TEST_PACKETS.fetch_add(1, Ordering::Relaxed));
    }
}

/// Keyboard and mouse as the same pad (kbm.rs): the controls' own buttons (after the remap).
fn overlay_keyboard(st: &mut XInputState) {
    let g = &mut st.gamepad;
    if crate::kbm::apply(&mut g.buttons, &mut g.left_trigger, &mut g.right_trigger, &mut g.thumb_lx, &mut g.thumb_ly) {
        st.packet_number = st.packet_number.wrapping_add(TEST_PACKETS.fetch_add(1, Ordering::Relaxed));
    }
}

fn read_pad() -> Option<(u32, XInputState)> {
    for slot in 0..4 {
        let mut st = XInputState::default();
        if raw_get_state(slot, &mut st) == 0 {
            PAD_SLOT.store(slot, Ordering::Relaxed);
            overlay_pad_test(&mut st);
            crate::pausemenu::pad_raw(st.gamepad.buttons, st.gamepad.left_trigger, st.gamepad.right_trigger);
            if remap_now() {
                remap(&mut st.gamepad);
            }
            overlay_keyboard(&mut st);
            return Some((slot, st));
        }
    }
    // No controller: scripted presses or the keyboard and mouse (kbm.rs) make the pad.
    if crate::testinput::active() || crate::kbm::enabled() {
        let mut st = XInputState::default();
        overlay_pad_test(&mut st);
        crate::pausemenu::pad_raw(st.gamepad.buttons, st.gamepad.left_trigger, st.gamepad.right_trigger);
        if remap_now() {
            remap(&mut st.gamepad);
        }
        overlay_keyboard(&mut st);
        return Some((PAD_SLOT.load(Ordering::Relaxed), st));
    }
    None
}

/// The game's HUD state: Default means normal gameplay, other values mean a
/// menu is open (pause menu, popup) or the HUD is hidden.
fn hud_state_now() -> Option<CSFeManHudState> {
    match unsafe { CSFeManImp::instance() } {
        Ok(fe) => Some(fe.hud_state),
        Err(_) => None,
    }
}

/// Tap/hold handling for one button (X or Y).
struct TapHold {
    down_at: Option<Instant>,
    /// The hold is being passed to the game.
    passing: bool,
    /// The hold was used by the mod (e.g. a weapon pickup), not the game.
    claimed: bool,
}

impl TapHold {
    fn new() -> Self {
        Self { down_at: None, passing: false, claimed: false }
    }

    /// Returns true on the tick a TAP (short press) completes.
    /// A hold is passed to the game, unless `claim` is given: then the mod
    /// keeps the hold and calls the function instead. `instant`: pass this press to the game
    /// straight away (the game is showing a prompt for this button).
    #[allow(clippy::too_many_arguments)]
    fn update(
        &mut self,
        down: bool,
        active: bool,
        flag: &AtomicBool,
        tap: &str,
        hold: &str,
        claim: Option<(fn(), &str)>,
        instant: Option<&str>,
    ) -> bool {
        if active && down && self.down_at.is_none() {
            if let Some(msg) = instant {
                self.down_at = Some(Instant::now());
                self.passing = true;
                flag.store(true, Ordering::Relaxed);
                log(msg);
                return false;
            }
        }
        if !active {
            self.down_at = None;
            self.claimed = false;
            if self.passing {
                self.passing = false;
                flag.store(false, Ordering::Relaxed);
            }
            return false;
        }
        let mut tapped = false;
        if down {
            match self.down_at {
                None => self.down_at = Some(Instant::now()),
                Some(t) => {
                    if !self.passing && !self.claimed && t.elapsed() >= HOLD_THRESHOLD {
                        match claim {
                            Some((action, msg)) => {
                                self.claimed = true;
                                log(msg);
                                action();
                            }
                            None => {
                                self.passing = true;
                                flag.store(true, Ordering::Relaxed);
                                log(hold);
                            }
                        }
                    }
                }
            }
        } else if self.down_at.is_some() {
            if self.passing {
                self.passing = false;
                flag.store(false, Ordering::Relaxed);
            } else if self.claimed {
                self.claimed = false;
            } else {
                log(tap);
                tapped = true;
            }
            self.down_at = None;
        }
        tapped
    }
}

pub fn start() {
    let stage = crate::stage();
    thread::spawn(move || {
        log(&format!("INPUT: controller probe started (stage {stage})."));
        log_loaded_xinput();

        if stage >= 11 {
            MODE.store(stage, Ordering::Relaxed);
            if install_hook() {
                log("INPUT: XInputGetState hooked.");
            } else {
                MODE.store(0, Ordering::Relaxed);
            }
        }

        if stage >= 13 {
            crate::weapons::init();
        }
        // Keyboard and mouse: Elden Ring's own reading of them is filtered in gameplay.
        if stage >= 12 {
            crate::kbm::install();
        }
        if virtual_pad() {
            thread::spawn(|| {
                for wait in [1u64, 5, 15, 30] {
                    thread::sleep(Duration::from_secs(wait));
                    let n = announce_devices();
                    log(&format!(
                        "INPUT: virtual pad: told {n} game windows the devices changed; the game asked for pad capabilities {} times so far",
                        CAPS_CALLS.load(Ordering::Relaxed)
                    ));
                }
            });
        }

        let mut last_mask = 0u32;
        let mut last_slot: Option<u32> = None;
        let mut warned_missing = false;
        let mut last_report = Instant::now();
        let mut last_calls = 0u32;

        let mut x_th = TapHold::new();
        let mut y_th = TapHold::new();
        let mut back_at: Option<Instant> = None;
        let mut back_fired = false;
        let mut dpad_up_was = false;
        // Start presses in gameplay, to log whether the game opened its menu (user, 2026-10-30:
        // "start menu no longer works"; the mod never hides Start, so the game refused it).
        let mut start_was = false;
        let mut start_pending: Option<Instant> = None;

        let mut last_gate_check = Instant::now();
        let mut last_in_world = false;
        let mut last_gate_log: Option<(bool, Option<CSFeManHudState>)> = None;

        loop {
            thread::sleep(Duration::from_millis(8));
            crate::testinput::poll();

            if stage >= 11 && last_report.elapsed() >= Duration::from_secs(5) {
                let calls = GAME_CALLS.load(Ordering::Relaxed);
                log(&format!(
                    "INPUT: game called XInputGetState {} times in the last 5s.",
                    calls.wrapping_sub(last_calls)
                ));
                last_calls = calls;
                last_report = Instant::now();
            }
            crate::kbm::log_routes();

            // Are we in normal gameplay? Re-check about 30 times a second.
            if stage >= 12 && last_gate_check.elapsed() >= Duration::from_millis(33) {
                last_gate_check = Instant::now();
                let in_world = crate::SHIELD
                    .try_lock()
                    .map(|s| s.in_world)
                    .unwrap_or(last_in_world);
                last_in_world = in_world;
                let hud = hud_state_now();
                // Normal play only: the game reports Default (3) there even with its HUD held off.
                // HideAll (0) also shows up in its system menus (the quit dialog), which must keep
                // the stick and buttons.
                let gameplay = in_world && hud == Some(CSFeManHudState::Default);
                IN_GAMEPLAY.store(gameplay, Ordering::Relaxed);
                // "Return to entrance?" up after Y at the dungeon's white light: YES (D-pad left, A).
                if let Ok(mut r) = RETURN_YES.try_lock() {
                    match *r {
                        Some(_) if hud == Some(CSFeManHudState::PopupMenu) => {
                            *r = None;
                            crate::testinput::queue("200 DLEFT 120\n750 A 150");
                            log("ACTION: Return to entrance? -> YES");
                        }
                        Some(t) if t.elapsed() > Duration::from_secs(4) => *r = None,
                        _ => {}
                    }
                }
                if last_gate_log != Some((gameplay, hud)) {
                    log(&format!(
                        "INPUT: gameplay={gameplay} (in_world={in_world}, hud_state={hud:?})"
                    ));
                    last_gate_log = Some((gameplay, hud));
                }
            }

            match read_pad() {
                Some((slot, st)) => {
                    warned_missing = false;
                    if last_slot != Some(slot) {
                        log(&format!("INPUT: controller found in XInput slot {slot}."));
                        last_slot = Some(slot);
                    }
                    let mask = map(&st.gamepad);
                    let prev = last_mask;
                    RIGHT_X.store((st.gamepad.thumb_rx as f32 / 32767.0).to_bits(), Ordering::Relaxed);
                    RIGHT_Y.store((st.gamepad.thumb_ry as f32 / 32767.0).to_bits(), Ordering::Relaxed);
                    let (sx, sy) = stick(st.gamepad.thumb_lx, st.gamepad.thumb_ly);
                    STICK_X.store(sx.to_bits(), Ordering::Relaxed);
                    STICK_Y.store(sy.to_bits(), Ordering::Relaxed);
                    // Talk mode ends when the player walks off (a deliberate push, not drift), once
                    // the interaction's own moment has passed.
                    if TALK_MODE.load(Ordering::Relaxed)
                        && (sx * sx + sy * sy).sqrt() > 0.5
                        && !interacted_within(0.5)
                        && IN_GAMEPLAY.load(Ordering::Relaxed)
                    {
                        TALK_MODE.store(false, Ordering::Relaxed);
                        log("INPUT: talk mode off (moving)");
                    }
                    // In talk mode A is the game's (dialogue), not Halo's jump.
                    if mask & JUMP != 0 && prev & JUMP == 0 && !TALK_MODE.load(Ordering::Relaxed) && !crate::restmenu::open() && !crate::warthog::menu_open() {
                        JUMP_PRESSES.fetch_add(1, Ordering::Relaxed);
                    }
                    CROUCH_HELD.store(st.gamepad.buttons & BTN_LEFT_THUMB != 0, Ordering::Relaxed);
                    A_HELD.store(st.gamepad.buttons & BTN_A != 0, Ordering::Relaxed);
                    B_HELD.store(st.gamepad.buttons & BTN_B != 0, Ordering::Relaxed);
                    LT_HELD.store(st.gamepad.left_trigger > TRIGGER_THRESHOLD, Ordering::Relaxed);
                    if mask != last_mask {
                        let mut line = String::new();
                        for (bit, name) in NAMES {
                            let was = last_mask & bit != 0;
                            let now = mask & bit != 0;
                            if was != now {
                                line += &format!("{}{} ", if now { "+" } else { "-" }, name);
                            }
                        }
                        log(&format!("INPUT: {line}"));
                        last_mask = mask;
                    }

                    if stage >= 12 {
                        // Failsafe: hold View (Back) to toggle button hiding.
                        let back_down = st.gamepad.buttons & BTN_BACK != 0;
                        if back_down {
                            match back_at {
                                None => back_at = Some(Instant::now()),
                                Some(t) => {
                                    if !back_fired && t.elapsed() >= FAILSAFE_HOLD {
                                        back_fired = true;
                                        let now_on = !MASK_ENABLED.load(Ordering::Relaxed);
                                        MASK_ENABLED.store(now_on, Ordering::Relaxed);
                                        log(&format!(
                                            "INPUT: failsafe toggle -> button hiding is now {}",
                                            if now_on { "ON" } else { "OFF" }
                                        ));
                                    }
                                }
                            }
                        } else {
                            back_at = None;
                            back_fired = false;
                        }

                        // The terminal's rest menu (restmenu.rs) has the pad: up / down (D-pad or stick)
                        // choose, A picks, B leaves; the mod's own actions wait.
                        let menu = crate::restmenu::open();
                        // The vehicle menu (warthog.rs): open when this poll began.
                        let vehicle_menu = crate::warthog::menu_open();
                        {
                            static MENU_PREV: AtomicU32 = AtomicU32::new(0);
                            let b = st.gamepad.buttons;
                            let bits = (b & BTN_DPAD_UP != 0 || sy > 0.6) as u32
                                | ((b & BTN_DPAD_DOWN != 0 || sy < -0.6) as u32) << 1
                                | ((b & BTN_A != 0) as u32) << 2
                                | ((b & BTN_B != 0) as u32) << 3
                                | ((b & 0x0004 != 0 || sx < -0.6) as u32) << 4
                                | ((b & 0x0008 != 0 || sx > 0.6) as u32) << 5;
                            let was = MENU_PREV.swap(bits, Ordering::Relaxed);
                            if crate::newgame::has_input() {
                                // New Game's Spartan list (newgame.rs).
                                use crate::pausemenu::Btn;
                                for (bit, btn) in [(1, Btn::Up), (2, Btn::Down), (4, Btn::Select), (8, Btn::Back), (16, Btn::Left), (32, Btn::Right)] {
                                    if bits & bit != 0 && was & bit == 0 {
                                        crate::newgame::input(btn);
                                    }
                                }
                            } else if crate::pausemenu::has_input() {
                                use crate::pausemenu::Btn;
                                crate::pausemenu::pad_held(bits);
                                for (bit, btn) in [(1, Btn::Up), (2, Btn::Down), (4, Btn::Select), (8, Btn::Back), (16, Btn::Left), (32, Btn::Right)] {
                                    if bits & bit != 0 && was & bit == 0 {
                                        crate::pausemenu::input(btn);
                                    }
                                }
                            } else if menu {
                                use crate::restmenu::Btn;
                                for (bit, btn) in [(1, Btn::Up), (2, Btn::Down), (4, Btn::Select), (8, Btn::Back)] {
                                    if bits & bit != 0 && was & bit == 0 {
                                        crate::restmenu::input(btn);
                                    }
                                }
                            } else if vehicle_menu {
                                // Left / right choose, A calls, B closes (D-pad up closes it below).
                                use crate::pausemenu::Btn;
                                for (bit, btn) in [(4, Btn::Select), (8, Btn::Back), (16, Btn::Left), (32, Btn::Right)] {
                                    if bits & bit != 0 && was & bit == 0 {
                                        crate::warthog::menu_input(btn);
                                    }
                                }
                            }
                        }
                        let active = MASK_ENABLED.load(Ordering::Relaxed)
                            && IN_GAMEPLAY.load(Ordering::Relaxed)
                            && !menu
                            && !vehicle_menu
                            && !crate::warthog::menu_open();
                        // D-pad up: the vehicle menu (again: closes it). The left stick click is the horn.
                        let hog = crate::warthog::active();
                        let dpad_up = st.gamepad.buttons & BTN_DPAD_UP != 0;
                        if dpad_up && !dpad_up_was {
                            if vehicle_menu {
                                crate::warthog::menu_input(crate::pausemenu::Btn::Up);
                            } else if active {
                                log("INPUT: D-pad up -> vehicle menu");
                                crate::warthog::open_menu();
                            }
                        }
                        dpad_up_was = dpad_up;
                        let start = st.gamepad.buttons & BTN_START != 0;
                        if start && !start_was {
                            log(&format!(
                                "INPUT: Start pressed (gameplay={}, warthog={hog}, third person={}, game drives={}, hold still={})",
                                IN_GAMEPLAY.load(Ordering::Relaxed),
                                crate::thirdperson::active(),
                                !crate::movement::driving(),
                                crate::movement::hold_still()
                            ));
                            if IN_GAMEPLAY.load(Ordering::Relaxed) {
                                start_pending = Some(Instant::now());
                                // (2026-11-06) The game ignores the pad while its window isn't focused
                                // (the mod's own controls still work): bring it back; movement.rs
                                // presses Start again if the menu doesn't open.
                                if !crate::focus::focused() {
                                    let ok = crate::focus::refocus();
                                    log(&format!("INPUT: the game window didn't have the focus; brought it back: {ok}"));
                                }
                                crate::movement::start_pressed();
                            }
                        }
                        start_was = start;
                        if let Some(t) = start_pending {
                            if !IN_GAMEPLAY.load(Ordering::Relaxed) {
                                log(&format!("INPUT: the game's menu opened {:.2} s after Start", t.elapsed().as_secs_f32()));
                                start_pending = None;
                            } else if t.elapsed() >= Duration::from_millis(1500) {
                                log("INPUT: Start did NOT open the game's menu within 1.5 s (the game refused it)");
                                start_pending = None;
                            }
                        }
                        crate::warthog::set_horn(active && hog && st.gamepad.buttons & BTN_LEFT_THUMB != 0);
                        // X: tap reloads, hold picks up the weapon in reach (Elden Ring's use-item is off).
                        let x_tap = x_th.update(
                            mask & RELOAD != 0,
                            active,
                            &PASS_X,
                            "ACTION: RELOAD (X tap)",
                            "ACTION: X held (Elden Ring items are off: nothing to use)",
                            if crate::pickups::swap_available() {
                                Some((crate::pickups::request_swap as fn(), "ACTION: X held -> pick up weapon"))
                            } else {
                                None
                            },
                            None,
                        );
                        // Y: tap switches weapons, hold dual wields the gun in reach (else the game's interact).
                        // With the game's interact prompt on screen (grace, NPC, fog wall, door, item),
                        // Y goes straight to the game, like Halo's action button.
                        let y_tap = y_th.update(
                            mask & SWITCH_WEAPON != 0,
                            active,
                            &PASS_Y,
                            "ACTION: SWITCH WEAPON (Y tap)",
                            "ACTION: Y held -> passed to the game (interact)",
                            if crate::pickups::dual_available() {
                                Some((crate::pickups::request_dual as fn(), "ACTION: Y held -> dual wield"))
                            } else {
                                None
                            },
                            crate::eldenhud::action_prompt_visible().then_some("ACTION: Y -> the game's prompt (interact)"),
                        );
                        if PASS_Y.load(Ordering::Relaxed) {
                            // At a grace: Chief uploads Cortana into its terminal first (terminal.rs);
                            // the press goes to the game when he's done (it opened the grace menu over
                            // the sequence).
                            if crate::eldenhud::action_prompt_visible() && crate::terminal::on_interact() {
                                PASS_Y.store(false, Ordering::Relaxed);
                                PASS_Y_READS.store(0, Ordering::Relaxed);
                            } else {
                                // At a lever: Chief presses its Halo 4 button while the game pulls it.
                                if crate::eldenhud::action_prompt_visible() {
                                    crate::lever::on_interact();
                                }
                                note_interaction();
                                if !PASS_Y_LATCHED.swap(true, Ordering::Relaxed) {
                                    PASS_Y_READS.store(PASS_Y_MIN_READS, Ordering::Relaxed);
                                    let id = crate::ladder::action_in_reach();
                                    let text = id.and_then(crate::ladder::original_text);
                                    log(&format!("ACTION: the game's action button {id:?} (its text {text:?})"));
                                    if text == Some(RETURN_TO_ENTRANCE_TEXT) {
                                        if let Ok(mut r) = RETURN_YES.lock() {
                                            *r = Some(Instant::now());
                                        }
                                        // No question on screen: the Halo loading screen at once.
                                        crate::loadscreen::show_now();
                                    }
                                }
                            }
                        } else {
                            PASS_Y_LATCHED.store(false, Ordering::Relaxed);
                        }
                        // D-pad down: the flashlight.
                        if active && mask & FLASHLIGHT != 0 && prev & FLASHLIGHT == 0 {
                            crate::flashlight::toggle();
                        }
                        // RB: vents a gun that can (Reach's Plasma Repeater), else the armor ability
                        // (a carried Halo 3 item first); D-pad left / right cycle the abilities.
                        let ability_ok = active && !hog && !crate::death::active() && !crate::cutscene::playing();
                        let vent = ability_ok && mask & ABILITY != 0 && prev & ABILITY == 0 && crate::weapons::vent();
                        crate::abilities::input(mask, prev, ability_ok && !vent);

                        if stage >= 13 {
                            // Driving: no shooting, grenades or melee.
                            // Armor Lock: no shots, grenades or melee until he is up (abilities.rs).
                            crate::weapons::update(mask, prev, active && !hog && !crate::death::active() && !crate::cutscene::playing() && !crate::abilities::locked(), x_tap, y_tap);
                        }
                    }
                }
                None => {
                    RIGHT_X.store(0, Ordering::Relaxed);
                    RIGHT_Y.store(0, Ordering::Relaxed);
                    if !warned_missing {
                        log("INPUT: no XInput controller detected (slots 0-3).");
                        warned_missing = true;
                        last_slot = None;
                    }
                    thread::sleep(Duration::from_millis(500));
                }
            }
        }
    });
}
