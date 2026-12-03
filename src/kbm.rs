//! Keyboard and mouse (user, 2026-10-31: "can we make mouse and keyboard controls? i notice when we
//! use mouse and key it doesnt work at all"; asked again 2026-11-06).
//!
//! The mod's controls are a pad's: input.rs turns XInput buttons into Halo actions and movement.rs
//! reads the sticks. Keys and mouse buttons go in as that pad (`apply`, on top of a real controller
//! or the virtual one), so every Halo control works the same. Elden Ring reads the keyboard through
//! DirectInput 8 and the mouse buttons and wheel as window messages (it opens no DirectInput mouse).
//! While Halo controls are on (normal gameplay), the keys mapped here are taken out of what its
//! keyboard reports (`GetDeviceState` / `GetDeviceData` hooks) and the mapped mouse buttons and the
//! wheel out of its window messages (`wnd_msg`, via hudhook's window procedure), so it doesn't also
//! walk, attack or dodge. The mouse still turns its camera; menus are untouched.
//!
//! Default keys (settings file "kbm": `name=KEY` lines to change them, `enabled=0` to turn it off):
//!   WASD move, Space jump, Left Ctrl crouch, left click fire, right click zoom, G grenade,
//!   Q melee (hold to assassinate), R reload, E pick up (with an Elden Ring prompt: the game's
//!   interact), Tab or the mouse wheel switch weapon (hold Tab: dual wield), F switch grenade,
//!   T flashlight, H the vehicle menu. Esc opens the pause menu (pausemenu.rs), whose Settings >
//!   Controls changes these keys while the game runs (`rebind`: the settings are replaced whole and
//!   saved to the file).

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use retour::GenericDetour;

use crate::log;

#[link(name = "user32")]
unsafe extern "system" {
    fn GetAsyncKeyState(vk: i32) -> i16;
    fn GetForegroundWindow() -> isize;
    fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
    fn MapVirtualKeyW(code: u32, map_type: u32) -> u32;
    fn GetRawInputData(raw: isize, command: u32, data: *mut c_void, size: *mut u32, header_size: u32) -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcessId() -> u32;
    fn GetModuleHandleA(name: *const u8) -> *mut c_void;
    fn LoadLibraryA(name: *const u8) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
}

// XInput button bits (input.rs).
const BTN_DPAD_UP: u16 = 0x0001;
const BTN_DPAD_DOWN: u16 = 0x0002;
const BTN_DPAD_LEFT: u16 = 0x0004;
const BTN_DPAD_RIGHT: u16 = 0x0008;
const BTN_LEFT_THUMB: u16 = 0x0040;
const BTN_RIGHT_THUMB: u16 = 0x0080;
const BTN_LB: u16 = 0x0100;
const BTN_RB: u16 = 0x0200;
const BTN_A: u16 = 0x1000;
const BTN_B: u16 = 0x2000;
const BTN_X: u16 = 0x4000;
const BTN_Y: u16 = 0x8000;

/// What a key does: a pad button, a trigger, or a stick direction.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Out {
    Button(u16),
    LeftTrigger,
    RightTrigger,
    /// Left stick: (x, y) direction.
    Move(i8, i8),
    /// E: X normally, Y while an Elden Ring prompt is up (its interact).
    Use,
}

/// Virtual key codes.
const VK_LBUTTON: i32 = 0x01;
const VK_RBUTTON: i32 = 0x02;
const VK_MBUTTON: i32 = 0x04;
const VK_XBUTTON1: i32 = 0x05;
const VK_XBUTTON2: i32 = 0x06;
const VK_TAB: i32 = 0x09;
const VK_SPACE: i32 = 0x20;
const VK_LSHIFT: i32 = 0xA0;
const VK_LCONTROL: i32 = 0xA2;

/// Keys the controls can be put on (the pause menu's Controls, pausemenu.rs), with the names the
/// settings file uses. Esc stays the menu's.
const KEY_NAMES: &[(i32, &str)] = &[
    (VK_LBUTTON, "LMB"),
    (VK_RBUTTON, "RMB"),
    (VK_MBUTTON, "MMB"),
    (VK_XBUTTON1, "MB4"),
    (VK_XBUTTON2, "MB5"),
    (VK_TAB, "TAB"),
    (0x0D, "ENTER"),
    (VK_SPACE, "SPACE"),
    (VK_LSHIFT, "LSHIFT"),
    (0xA1, "RSHIFT"),
    (VK_LCONTROL, "LCTRL"),
    (0xA3, "RCTRL"),
    (0xA4, "LALT"),
    (0x14, "CAPS"),
    (0x08, "BACKSPACE"),
    (0x25, "LEFT"),
    (0x26, "UP"),
    (0x27, "RIGHT"),
    (0x28, "DOWN"),
    (0x70, "F1"),
    (0x71, "F2"),
    (0x72, "F3"),
    (0x73, "F4"),
    (0x74, "F5"),
    (0x75, "F6"),
    (0x76, "F7"),
    (0x77, "F8"),
    (0x78, "F9"),
    (0x79, "F10"),
    (0x7A, "F11"),
    (0x7B, "F12"),
];

fn key_code(name: &str) -> Option<i32> {
    let n = name.trim().to_ascii_uppercase();
    Some(match n.as_str() {
        "MOUSE1" => VK_LBUTTON,
        "MOUSE2" => VK_RBUTTON,
        "MOUSE3" => VK_MBUTTON,
        "MOUSE4" => VK_XBUTTON1,
        "MOUSE5" => VK_XBUTTON2,
        "SHIFT" => VK_LSHIFT,
        "CTRL" => VK_LCONTROL,
        "ALT" => 0xA4,
        "CAPSLOCK" => 0x14,
        _ if n.len() == 1 && n.as_bytes()[0].is_ascii_alphanumeric() => n.as_bytes()[0] as i32,
        _ => return KEY_NAMES.iter().find(|(_, s)| *s == n).map(|(vk, _)| *vk),
    })
}

/// A key's name, as the settings file and the pause menu show it.
pub(crate) fn key_name(vk: i32) -> String {
    match KEY_NAMES.iter().find(|(v, _)| *v == vk) {
        Some((_, s)) => s.to_string(),
        None if (0x30..=0x39).contains(&vk) || (0x41..=0x5A).contains(&vk) => (vk as u8 as char).to_string(),
        None => format!("KEY {vk:#x}"),
    }
}

/// The keys held now that a control can be put on (the pause menu's capture).
pub(crate) fn bindable_keys_down() -> Vec<i32> {
    let mut v: Vec<i32> = KEY_NAMES.iter().map(|(vk, _)| *vk).chain(0x30..=0x39).chain(0x41..=0x5A).collect();
    v.retain(|vk| down(*vk));
    v
}

#[derive(Clone)]
struct Binding {
    name: &'static str,
    key: i32,
    out: Out,
}

fn defaults() -> Vec<Binding> {
    let b = |name, key, out| Binding { name, key, out };
    vec![
        b("forward", 'W' as i32, Out::Move(0, 1)),
        b("back", 'S' as i32, Out::Move(0, -1)),
        b("left", 'A' as i32, Out::Move(-1, 0)),
        b("right", 'D' as i32, Out::Move(1, 0)),
        b("jump", VK_SPACE, Out::Button(BTN_A)),
        b("crouch", VK_LCONTROL, Out::Button(BTN_LEFT_THUMB)),
        b("fire", VK_LBUTTON, Out::RightTrigger),
        b("zoom", VK_RBUTTON, Out::Button(BTN_RIGHT_THUMB)),
        b("grenade", 'G' as i32, Out::LeftTrigger),
        b("melee", 'Q' as i32, Out::Button(BTN_B)),
        b("reload", 'R' as i32, Out::Button(BTN_X)),
        b("use", 'E' as i32, Out::Use),
        b("switch_weapon", VK_TAB, Out::Button(BTN_Y)),
        b("switch_grenade", 'F' as i32, Out::Button(BTN_LB)),
        b("flashlight", 'T' as i32, Out::Button(BTN_DPAD_DOWN)),
        // Armor abilities (abilities.rs; user, 2026-11-24): Left Shift uses, the arrows cycle.
        b("ability", VK_LSHIFT, Out::Button(BTN_RB)),
        b("ability_prev", 0x25, Out::Button(BTN_DPAD_LEFT)),
        b("ability_next", 0x27, Out::Button(BTN_DPAD_RIGHT)),
        b("warthog", 'H' as i32, Out::Button(BTN_DPAD_UP)),
    ]
}

struct Settings {
    enabled: bool,
    bindings: Vec<Binding>,
    /// Elden Ring's keys taken while Halo controls are on (DirectInput scan codes), and mouse
    /// buttons (0 left, 1 right, 2 middle, 3-4 side).
    blocked_keys: [bool; 256],
    blocked_buttons: [bool; 8],
}

/// A key's DirectInput code (its scan code; extended keys such as the arrows and right Ctrl with
/// 0x80 added, as DIK_LEFT is 0xCB).
fn dik(vk: i32) -> Option<usize> {
    let sc = unsafe { MapVirtualKeyW(vk as u32, 4) }; // MAPVK_VK_TO_VSC_EX
    let code = (sc & 0xff) as usize | if sc & 0xff00 == 0xe000 { 0x80 } else { 0 };
    (code > 0 && code < 256).then_some(code)
}

fn build(enabled: bool, bindings: Vec<Binding>) -> Settings {
    let mut blocked_keys = [false; 256];
    let mut blocked_buttons = [false; 8];
    for b in &bindings {
        match b.key {
            VK_LBUTTON => blocked_buttons[0] = true,
            VK_RBUTTON => blocked_buttons[1] = true,
            VK_MBUTTON => blocked_buttons[2] = true,
            VK_XBUTTON1 => blocked_buttons[3] = true,
            VK_XBUTTON2 => blocked_buttons[4] = true,
            vk => {
                if let Some(code) = dik(vk) {
                    blocked_keys[code] = true;
                }
            }
        }
    }
    // Elden Ring's own dodge / dash (Left Shift) and item / skill keys would act next to Halo's.
    for vk in [VK_LSHIFT] {
        if let Some(code) = dik(vk) {
            blocked_keys[code] = true;
        }
    }
    Settings { enabled, bindings, blocked_keys, blocked_buttons }
}

/// The settings in use: read once, replaced whole when the pause menu changes a key (the old ones
/// are left in place: a hook may still be reading them, and a few changes cost little).
static CURRENT: AtomicPtr<Settings> = AtomicPtr::new(std::ptr::null_mut());

fn settings() -> &'static Settings {
    let p = CURRENT.load(Ordering::Acquire);
    if !p.is_null() {
        return unsafe { &*p };
    }
    static INIT: OnceLock<usize> = OnceLock::new();
    let p = *INIT.get_or_init(|| {
        let mut bindings = defaults();
        let mut enabled = true;
        if let Ok(text) = std::fs::read_to_string(crate::paths::settings("kbm")) {
            for line in text.lines() {
                let line = line.split('#').next().unwrap_or("").trim();
                let Some((k, v)) = line.split_once('=') else { continue };
                let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
                if k == "enabled" {
                    enabled = v != "0";
                } else if let (Some(b), Some(code)) = (bindings.iter_mut().find(|b| b.name == k), key_code(v)) {
                    b.key = code;
                }
            }
        }
        log(&format!(
            "KBM: keyboard and mouse {}: {}",
            if enabled { "on" } else { "off (settings)" },
            bindings.iter().map(|b| format!("{} {}", b.name, key_name(b.key))).collect::<Vec<_>>().join(", ")
        ));
        let p = Box::into_raw(Box::new(build(enabled, bindings)));
        CURRENT.store(p, Ordering::Release);
        p as usize
    });
    unsafe { &*(p as *const Settings) }
}

/// A control's key (the pause menu's Controls).
pub(crate) fn binding(name: &str) -> Option<i32> {
    settings().bindings.iter().find(|b| b.name == name).map(|b| b.key)
}

fn replace(bindings: Vec<Binding>) {
    let next = build(settings().enabled, bindings);
    CURRENT.store(Box::into_raw(Box::new(next)), Ordering::Release);
}

/// Puts a control on a key; a control already on that key takes this one's old key. Saved in the
/// settings file.
pub(crate) fn rebind(name: &str, key: i32) {
    let mut bindings = settings().bindings.clone();
    let Some(i) = bindings.iter().position(|b| b.name == name) else { return };
    let old = bindings[i].key;
    let mut changed = vec![(bindings[i].name, key)];
    for (j, b) in bindings.iter_mut().enumerate() {
        if j != i && b.key == key {
            b.key = old;
            changed.push((b.name, old));
        }
    }
    bindings[i].key = key;
    log(&format!("KBM: {}", changed.iter().map(|(n, k)| format!("{n} -> {}", key_name(*k))).collect::<Vec<_>>().join(", ")));
    replace(bindings);
    crate::paths::set_settings("kbm", &changed.iter().map(|(n, k)| (*n, key_name(*k))).collect::<Vec<_>>());
}

/// Every control back on its default key (saved).
pub(crate) fn reset_bindings() {
    let bindings = defaults();
    log("KBM: default keys");
    crate::paths::set_settings("kbm", &bindings.iter().map(|b| (b.name, key_name(b.key))).collect::<Vec<_>>());
    replace(bindings);
}

pub fn enabled() -> bool {
    settings().enabled
}

/// True while the game's window has the focus (keys pressed elsewhere aren't Chief's).
fn focused() -> bool {
    static CACHE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    if let Ok(mut c) = CACHE.try_lock() {
        if let Some((t, v)) = *c {
            if t.elapsed() < Duration::from_millis(100) {
                return v;
            }
        }
        let v = unsafe {
            let mut pid = 0u32;
            let hwnd = GetForegroundWindow();
            hwnd != 0 && GetWindowThreadProcessId(hwnd, &mut pid) != 0 && pid == GetCurrentProcessId()
        };
        *c = Some((Instant::now(), v));
        return v;
    }
    false
}

/// A mouse button kept from Elden Ring: a mapped one in gameplay, any while the Halo pause menu is up
/// (its clicks had reached the game's own menu under it and closed it: user, 2026-11-27, "mouse clicks
/// seem to be inconsistent with the pause menu").
fn hide_button(i: usize) -> bool {
    crate::pausemenu::has_input() || (blocking() && settings().blocked_buttons.get(i).copied().unwrap_or(false))
}

/// A key's real state (the Halo pause menu reads its keys: pausemenu.rs).
pub(crate) fn key_down(vk: i32) -> bool {
    down(vk)
}

/// The game window has the focus.
pub(crate) fn focused_now() -> bool {
    focused()
}

fn down(vk: i32) -> bool {
    // The real state: GetAsyncKeyState is detoured to hide the mapped buttons from Elden Ring.
    let state = match ASYNC_HOOK.get() {
        Some(h) => unsafe { h.call(vk) },
        None => unsafe { GetAsyncKeyState(vk) },
    };
    (state as u16 & 0x8000) != 0
}

/// Mouse wheel movement Elden Ring's mouse reported (taken from it), and the weapon switch it
/// presses (Y for a moment per notch).
static WHEEL: AtomicI32 = AtomicI32::new(0);
static WHEEL_PRESS: Mutex<Option<Instant>> = Mutex::new(None);
/// Keyboard or mouse used lately: the virtual pad stands in for a controller.
static USED: AtomicBool = AtomicBool::new(false);
static LOGGED_USE: AtomicBool = AtomicBool::new(false);

/// True once the keyboard or mouse has driven Halo controls this session.
pub fn used() -> bool {
    USED.load(Ordering::Relaxed)
}

/// Adds the keyboard and mouse to a pad state (input.rs, for the mod and the game): in normal
/// gameplay with the game focused. Returns true when anything is held.
pub fn apply(buttons: &mut u16, lt: &mut u8, rt: &mut u8, lx: &mut i16, ly: &mut i16) -> bool {
    let s = settings();
    if !s.enabled || !crate::input::in_gameplay() || !focused() {
        WHEEL.store(0, Ordering::Relaxed);
        return false;
    }
    let mut any = false;
    let (mut mx, mut my) = (0i32, 0i32);
    for b in &s.bindings {
        if !down(b.key) {
            continue;
        }
        any = true;
        match b.out {
            Out::Button(bit) => *buttons |= bit,
            Out::LeftTrigger => *lt = 255,
            Out::RightTrigger => *rt = 255,
            Out::Move(x, y) => {
                mx += x as i32;
                my += y as i32;
            }
            Out::Use => *buttons |= if crate::eldenhud::action_prompt_visible() { BTN_Y } else { BTN_X },
        }
    }
    if mx != 0 || my != 0 {
        // Diagonals at full speed like a stick pushed to its edge.
        let l = ((mx * mx + my * my) as f32).sqrt();
        *lx = ((mx as f32 / l) * 32767.0) as i16;
        *ly = ((my as f32 / l) * 32767.0) as i16;
    }
    // The wheel: a weapon switch per turn (a short Y press).
    let w = WHEEL.swap(0, Ordering::Relaxed);
    if let Ok(mut p) = WHEEL_PRESS.try_lock() {
        let now = Instant::now();
        if w != 0 && p.is_none_or(|t| now >= t + Duration::from_millis(250)) {
            *p = Some(now);
        }
        if p.is_some_and(|t| now < t + Duration::from_millis(120)) {
            *buttons |= BTN_Y;
            any = true;
        }
    }
    if any {
        USED.store(true, Ordering::Relaxed);
        if !LOGGED_USE.swap(true, Ordering::Relaxed) {
            log("KBM: keyboard / mouse driving Halo controls");
        }
    }
    any
}

// ---------------------------------------------------------------------------- DirectInput

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);
const IID_IDIRECTINPUT8W: Guid = Guid(0xBF798031, 0x483A, 0x4DA2, [0xAA, 0x99, 0x5D, 0x64, 0xED, 0x36, 0x97, 0x00]);
const GUID_SYSKEYBOARD: Guid = Guid(0x6F1D2B61, 0xD5A0, 0x11CF, [0xBF, 0xC7, 0x44, 0x45, 0x53, 0x54, 0x00, 0x00]);

#[repr(C)]
struct DiDevCaps {
    size: u32,
    flags: u32,
    dev_type: u32,
    axes: u32,
    buttons: u32,
    povs: u32,
    ff_sample_period: u32,
    ff_min_time_resolution: u32,
    firmware_revision: u32,
    hardware_revision: u32,
    ff_driver_version: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DiObjectData {
    ofs: u32,
    data: u32,
    time_stamp: u32,
    sequence: u32,
    app_data: usize,
}

type DirectInput8CreateFn = unsafe extern "system" fn(*mut c_void, u32, *const Guid, *mut *mut c_void, *mut c_void) -> i32;
type GetDeviceStateFn = unsafe extern "system" fn(*mut c_void, u32, *mut c_void) -> i32;
type GetDeviceDataFn = unsafe extern "system" fn(*mut c_void, u32, *mut DiObjectData, *mut u32, u32) -> i32;
type GetCapabilitiesFn = unsafe extern "system" fn(*mut c_void, *mut DiDevCaps) -> i32;

static STATE_HOOK: OnceLock<GenericDetour<GetDeviceStateFn>> = OnceLock::new();
static DATA_HOOK: OnceLock<GenericDetour<GetDeviceDataFn>> = OnceLock::new();
/// Device pointer -> kind (0x12 mouse, 0x13 keyboard, other), learned from GetCapabilities.
static KINDS: Mutex<Option<HashMap<usize, u8>>> = Mutex::new(None);
static BLOCKED: AtomicU32 = AtomicU32::new(0);

fn vtable_fn(obj: *mut c_void, index: usize) -> *mut c_void {
    unsafe { *(*(obj as *const *const *mut c_void)).add(index) }
}

/// The device's kind (DI8DEVTYPE: 0x12 mouse, 0x13 keyboard), once per device.
fn kind(dev: *mut c_void) -> u8 {
    let key = dev as usize;
    if let Ok(mut k) = KINDS.lock() {
        let map = k.get_or_insert_with(HashMap::new);
        if let Some(v) = map.get(&key) {
            return *v;
        }
        let caps_fn: GetCapabilitiesFn = unsafe { std::mem::transmute(vtable_fn(dev, 3)) };
        let mut caps: DiDevCaps = unsafe { std::mem::zeroed() };
        caps.size = std::mem::size_of::<DiDevCaps>() as u32;
        let v = if unsafe { caps_fn(dev, &mut caps) } >= 0 { (caps.dev_type & 0xFF) as u8 } else { 0 };
        map.insert(key, v);
        log(&format!("KBM: Elden Ring reads a DirectInput {} ({dev:p})", match v {
            0x12 => "mouse",
            0x13 => "keyboard",
            _ => "device",
        }));
        return v;
    }
    0
}

/// Halo controls are on: Elden Ring doesn't get the mapped keys.
fn blocking() -> bool {
    settings().enabled && crate::input::in_gameplay()
}

unsafe extern "system" fn state_detour(dev: *mut c_void, cb: u32, data: *mut c_void) -> i32 {
    let Some(h) = STATE_HOOK.get() else { return -1 };
    let rc = unsafe { h.call(dev, cb, data) };
    if rc < 0 || data.is_null() {
        return rc;
    }
    let s = settings();
    match kind(dev) {
        0x13 if cb == 256 => {
            let keys = unsafe { std::slice::from_raw_parts_mut(data as *mut u8, 256) };
            if blocking() || crate::pausemenu::has_input() {
                // The Halo pause menu (and New Game's screens) take every key while up.
                let all = crate::pausemenu::has_input();
                for (i, k) in keys.iter_mut().enumerate() {
                    if (all || s.blocked_keys[i]) && *k != 0 {
                        *k = 0;
                        BLOCKED.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            // New Game: the keys it presses for the game, and the caret keys kept from the name
            // field (newgame.rs).
            crate::newgame::inject_keys(keys);
            for (i, k) in keys.iter_mut().enumerate() {
                if *k != 0 && crate::newgame::naming_blocks_dik(i) {
                    *k = 0;
                }
            }
        }
        0x12 if cb >= 16 => {
            // DIMOUSESTATE(2): lX, lY, lZ, then 4 (or 8) buttons. The wheel switches weapons.
            let z = unsafe { (data as *mut i32).add(2) };
            if blocking() || crate::pausemenu::has_input() {
                let dz = unsafe { *z };
                if dz != 0 {
                    WHEEL.fetch_add(dz, Ordering::Relaxed);
                    unsafe { *z = 0 };
                }
                let n = if cb >= 20 { 8 } else { 4 };
                let buttons = unsafe { std::slice::from_raw_parts_mut((data as *mut u8).add(12), n) };
                for (i, b) in buttons.iter_mut().enumerate() {
                    if hide_button(i) {
                        *b = 0;
                    }
                }
            }
        }
        _ => {}
    }
    rc
}

unsafe extern "system" fn data_detour(dev: *mut c_void, cb: u32, data: *mut DiObjectData, inout: *mut u32, flags: u32) -> i32 {
    let Some(h) = DATA_HOOK.get() else { return -1 };
    let rc = unsafe { h.call(dev, cb, data, inout, flags) };
    let all = crate::pausemenu::has_input();
    if rc < 0 || data.is_null() || inout.is_null() || cb as usize != std::mem::size_of::<DiObjectData>() || !(blocking() || all) {
        return rc;
    }
    let k = kind(dev);
    if k != 0x12 && k != 0x13 {
        return rc;
    }
    let s = settings();
    let n = unsafe { *inout } as usize;
    let items = unsafe { std::slice::from_raw_parts_mut(data, n) };
    let mut kept = 0;
    for i in 0..n {
        let it = items[i];
        let drop = if all {
            true
        } else if k == 0x13 {
            (it.ofs as usize) < 256 && s.blocked_keys[it.ofs as usize]
        } else {
            match it.ofs {
                8 => {
                    WHEEL.fetch_add(it.data as i32, Ordering::Relaxed);
                    true
                }
                12..=19 => s.blocked_buttons[(it.ofs - 12) as usize],
                _ => false,
            }
        };
        if drop {
            BLOCKED.fetch_add(1, Ordering::Relaxed);
        } else {
            items[kept] = it;
            kept += 1;
        }
    }
    unsafe { *inout = kept as u32 };
    rc
}

/// Mouse messages the game window got (logged once each): 1 raw mouse, 2 buttons, 4 wheel.
static SEEN: AtomicU32 = AtomicU32::new(0);
/// Mouse buttons whose press was kept from the game (bit per button): so is their release.
static HELD_BLOCKED: AtomicU32 = AtomicU32::new(0);

/// The game window's messages, before the game sees them (hudhook's window procedure). Elden Ring
/// opens no DirectInput mouse: its clicks and wheel come as window messages (2026-11-06: the wheel
/// never reached the DirectInput hooks). The wheel switches weapons; mapped buttons are kept from it
/// in gameplay. Returns true to keep the message from the game.
fn wnd_msg(msg: u32, wparam: usize, lparam: isize) -> bool {
    const WM_INPUT: u32 = 0x00FF;
    const WM_MOUSEWHEEL: u32 = 0x020A;
    if !settings().enabled {
        return false;
    }
    let seen = |bit: u32, what: &str| {
        if SEEN.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
            log(&format!("KBM: the game window gets {what}"));
        }
    };
    match msg {
        WM_INPUT => {
            // RAWINPUTHEADER (24 bytes on x64), then RAWMOUSE: usFlags, then usButtonFlags at +4 and
            // usButtonData at +6.
            let mut buf = [0u8; 64];
            let mut size = buf.len() as u32;
            let n = unsafe { GetRawInputData(lparam, 0x1000_0003, buf.as_mut_ptr() as *mut c_void, &mut size, 24) };
            if n == u32::MAX || n < 32 || u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) != 0 {
                return false;
            }
            seen(1, "raw mouse input (WM_INPUT)");
            let flags = u16::from_le_bytes([buf[28], buf[29]]);
            if flags & 0x0400 != 0 && blocking() {
                WHEEL.fetch_add(i16::from_le_bytes([buf[30], buf[31]]) as i32, Ordering::Relaxed);
            }
            false
        }
        WM_MOUSEWHEEL => {
            seen(4, "mouse wheel messages");
            if crate::pausemenu::has_input() {
                return true;
            }
            if blocking() {
                WHEEL.fetch_add(((wparam >> 16) & 0xFFFF) as u16 as i16 as i32, Ordering::Relaxed);
                return true;
            }
            false
        }
        0x0201..=0x0209 | 0x020B..=0x020D => {
            seen(2, "mouse button messages");
            let button = match msg {
                0x0201..=0x0203 => 0,
                0x0204..=0x0206 => 1,
                0x0207..=0x0209 => 2,
                _ => if (wparam >> 16) & 0xFFFF == 1 { 3 } else { 4 },
            };
            let bit = 1u32 << button;
            if matches!(msg, 0x0202 | 0x0205 | 0x0208 | 0x020C) {
                return HELD_BLOCKED.fetch_and(!bit, Ordering::Relaxed) & bit != 0;
            }
            if (blocking() && settings().blocked_buttons[button]) || crate::pausemenu::has_input() {
                HELD_BLOCKED.fetch_or(bit, Ordering::Relaxed);
                BLOCKED.fetch_add(1, Ordering::Relaxed);
                return true;
            }
            false
        }
        _ => false,
    }
}

/// Elden Ring's animation each tick (movement.rs): logs what it plays while a mapped mouse button is
/// held, a few times (does the game act on the clicks too?).
pub fn observe_anim(anim: i32) {
    static LOGGED: AtomicU32 = AtomicU32::new(0);
    static LAST: AtomicI32 = AtomicI32::new(i32::MIN);
    if !settings().enabled || !crate::input::in_gameplay() || !(down(VK_LBUTTON) || down(VK_RBUTTON)) {
        return;
    }
    if LAST.swap(anim, Ordering::Relaxed) != anim && LOGGED.fetch_add(1, Ordering::Relaxed) < 6 {
        log(&format!(
            "KBM: mouse button held; Elden Ring's animation {anim} ({} messages kept from it)",
            BLOCKED.load(Ordering::Relaxed)
        ));
    }
}

type GetKeyboardStateFn = unsafe extern "system" fn(*mut u8) -> i32;
type GetKeyStateFn = unsafe extern "system" fn(i32) -> i16;
static KBSTATE_HOOK: OnceLock<GenericDetour<GetKeyboardStateFn>> = OnceLock::new();
static KEYSTATE_HOOK: OnceLock<GenericDetour<GetKeyStateFn>> = OnceLock::new();
/// The mouse buttons' virtual keys, in `blocked_buttons` order.
const BUTTON_VKS: [usize; 5] = [0x01, 0x02, 0x04, 0x05, 0x06];

/// Elden Ring reads the mouse buttons from the thread's key state (GetKeyboardState / GetKeyState),
/// which Windows updates as it takes the messages from the queue, before the window procedure: the
/// clicks kept from `wnd_msg` still reached it (user, 2026-11-07: "mouse and keyboard, when firing
/// the tarnished still punches"; the log showed its punches 42034000/010/020 while LMB was held).
unsafe extern "system" fn keyboard_state_detour(keys: *mut u8) -> i32 {
    let Some(h) = KBSTATE_HOOK.get() else { return 0 };
    let rc = unsafe { h.call(keys) };
    if rc != 0 && !keys.is_null() && (blocking() || crate::pausemenu::has_input()) {
        for (i, vk) in BUTTON_VKS.iter().enumerate() {
            if hide_button(i) && unsafe { *keys.add(*vk) } & 0x80 != 0 {
                unsafe { *keys.add(*vk) &= 0x01 };
                ROUTES[3].fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    rc
}

unsafe extern "system" fn key_state_detour(vk: i32) -> i16 {
    let Some(h) = KEYSTATE_HOOK.get() else { return 0 };
    let rc = unsafe { h.call(vk) };
    if rc < 0 && (blocking() || crate::pausemenu::has_input()) {
        if let Some(i) = BUTTON_VKS.iter().position(|v| *v as i32 == vk) {
            if hide_button(i) {
                ROUTES[2].fetch_add(1, Ordering::Relaxed);
                return rc & 0x0001;
            }
        }
    }
    rc
}

type GetAsyncKeyStateFn = unsafe extern "system" fn(i32) -> i16;
type PeekMessageWFn = unsafe extern "system" fn(*mut Msg, isize, u32, u32, u32) -> i32;
type GetMessageWFn = unsafe extern "system" fn(*mut Msg, isize, u32, u32) -> i32;
static ASYNC_HOOK: OnceLock<GenericDetour<GetAsyncKeyStateFn>> = OnceLock::new();
static PEEK_HOOK: OnceLock<GenericDetour<PeekMessageWFn>> = OnceLock::new();
static GETMSG_HOOK: OnceLock<GenericDetour<GetMessageWFn>> = OnceLock::new();
/// Mapped mouse buttons whose press was taken out of the message queue (bit per button).
static PUMP_HELD: AtomicU32 = AtomicU32::new(0);
/// How Elden Ring asked about the mapped buttons while they were held (logged now and then):
/// queue messages taken, GetAsyncKeyState, GetKeyState, GetKeyboardState.
/// Then raw input: GetRawInputBuffer calls, GetRawInputData calls, button presses stripped there.
static ROUTES: [AtomicU32; 7] = [const { AtomicU32::new(0) }; 7];
type GetRawInputBufferFn = unsafe extern "system" fn(*mut u8, *mut u32, u32) -> u32;
type GetRawInputDataFn = unsafe extern "system" fn(isize, u32, *mut c_void, *mut u32, u32) -> u32;
static RAWBUF_HOOK: OnceLock<GenericDetour<GetRawInputBufferFn>> = OnceLock::new();
static RAWDATA_HOOK: OnceLock<GenericDetour<GetRawInputDataFn>> = OnceLock::new();
/// RAWMOUSE usButtonFlags down/up bits per mapped button (left, right, middle, X1, X2).
const RAW_BUTTON_BITS: [u16; 5] = [0x0003, 0x000C, 0x0030, 0x00C0, 0x0300];

/// Strips the mapped buttons out of one RAWINPUT (a mouse's: RAWINPUTHEADER, 24 bytes on x64, then
/// RAWMOUSE with usButtonFlags at +4) while Halo's controls are on.
unsafe fn strip_raw(raw: *mut u8, size: usize) {
    if raw.is_null() || size < 32 || !(blocking() || crate::pausemenu::has_input()) {
        return;
    }
    unsafe {
        if *(raw as *const u32) != 0 {
            return; // RIM_TYPEMOUSE only
        }
        let flags = raw.add(28) as *mut u16;
        let mut f = *flags;
        for (i, bits) in RAW_BUTTON_BITS.iter().enumerate() {
            if hide_button(i) && f & bits != 0 {
                f &= !bits;
                ROUTES[6].fetch_add(1, Ordering::Relaxed);
            }
        }
        *flags = f;
    }
}

/// Elden Ring's mouse: raw input read in bulk (no WM_INPUT ever reaches its window, and clicks kept
/// from the window and the message queue still punched: user, 2026-11-07, "tarnished still punches
/// when i left click").
unsafe extern "system" fn raw_buffer_detour(data: *mut u8, size: *mut u32, header: u32) -> u32 {
    let Some(h) = RAWBUF_HOOK.get() else { return u32::MAX };
    let n = unsafe { h.call(data, size, header) };
    ROUTES[4].fetch_add(1, Ordering::Relaxed);
    if data.is_null() || n == 0 || n == u32::MAX {
        return n;
    }
    // Consecutive RAWINPUTs, each dwSize long, 8-byte aligned (NEXTRAWINPUTBLOCK).
    let mut p = data;
    for _ in 0..n {
        let len = unsafe { *(p.add(4) as *const u32) } as usize;
        if len < 24 {
            break;
        }
        unsafe { strip_raw(p, len) };
        p = unsafe { p.add((len + 7) & !7) };
    }
    n
}

unsafe extern "system" fn raw_data_detour(raw: isize, command: u32, data: *mut c_void, size: *mut u32, header: u32) -> u32 {
    let Some(h) = RAWDATA_HOOK.get() else { return u32::MAX };
    let n = unsafe { h.call(raw, command, data, size, header) };
    // RID_INPUT with a buffer: the whole RAWINPUT.
    if command == 0x1000_0003 && !data.is_null() && n != u32::MAX && n as usize >= 32 {
        ROUTES[5].fetch_add(1, Ordering::Relaxed);
        unsafe { strip_raw(data as *mut u8, n as usize) };
    }
    n
}

#[repr(C)]
struct Msg {
    hwnd: isize,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt: [i32; 2],
    private: u32,
}

/// The mapped mouse button a window message is about, and whether it's a release.
fn button_msg(msg: u32, wparam: usize) -> Option<(usize, bool)> {
    let b = match msg {
        0x0201 | 0x0203 => (0, false),
        0x0202 => (0, true),
        0x0204 | 0x0206 => (1, false),
        0x0205 => (1, true),
        0x0207 | 0x0209 => (2, false),
        0x0208 => (2, true),
        0x020B | 0x020D => (if (wparam >> 16) & 0xFFFF == 1 { 3 } else { 4 }, false),
        0x020C => (if (wparam >> 16) & 0xFFFF == 1 { 3 } else { 4 }, true),
        _ => return None,
    };
    Some(b)
}

/// A mapped mouse button's message taken from the queue (WM_NULL in its place) in gameplay:
/// Elden Ring's own message loop looks at the clicks before any window procedure does.
fn filter_msg(m: *mut Msg, removed: bool) {
    if m.is_null() {
        return;
    }
    let (msg, wparam) = unsafe { ((*m).message, (*m).wparam) };
    // New Game's name field: typed characters copied (once: messages taken from the queue), caret
    // keys kept from the game (newgame.rs).
    if removed && crate::newgame::naming_message(msg, wparam) {
        unsafe {
            (*m).message = 0;
            (*m).wparam = 0;
            (*m).lparam = 0;
        }
        return;
    }
    let Some((button, release)) = button_msg(msg, wparam) else { return };
    let bit = 1u32 << button;
    let take = if release {
        PUMP_HELD.fetch_and(!bit, Ordering::Relaxed) & bit != 0
    } else if hide_button(button) {
        PUMP_HELD.fetch_or(bit, Ordering::Relaxed);
        true
    } else {
        false
    };
    if take {
        ROUTES[0].fetch_add(1, Ordering::Relaxed);
        unsafe {
            (*m).message = 0;
            (*m).wparam = 0;
            (*m).lparam = 0;
        }
    }
}

unsafe extern "system" fn peek_detour(m: *mut Msg, hwnd: isize, min: u32, max: u32, remove: u32) -> i32 {
    let Some(h) = PEEK_HOOK.get() else { return 0 };
    let rc = unsafe { h.call(m, hwnd, min, max, remove) };
    if rc != 0 {
        // PM_REMOVE: the message leaves the queue now (else it comes again).
        filter_msg(m, remove & 1 != 0);
    }
    rc
}

unsafe extern "system" fn getmsg_detour(m: *mut Msg, hwnd: isize, min: u32, max: u32) -> i32 {
    let Some(h) = GETMSG_HOOK.get() else { return 0 };
    let rc = unsafe { h.call(m, hwnd, min, max) };
    if rc > 0 {
        filter_msg(m, true);
    }
    rc
}

unsafe extern "system" fn async_detour(vk: i32) -> i16 {
    let Some(h) = ASYNC_HOOK.get() else { return 0 };
    let rc = unsafe { h.call(vk) };
    if rc != 0 && (blocking() || crate::pausemenu::has_input()) {
        if let Some(i) = BUTTON_VKS.iter().position(|v| *v as i32 == vk) {
            if hide_button(i) {
                ROUTES[1].fetch_add(1, Ordering::Relaxed);
                return 0;
            }
        }
    }
    rc
}

/// Now and then (input thread): which ways the mapped mouse buttons were kept from Elden Ring.
pub fn log_routes() {
    static LAST: Mutex<Option<(Instant, [u32; 7])>> = Mutex::new(None);
    let Ok(mut g) = LAST.try_lock() else { return };
    let now = Instant::now();
    let cur: [u32; 7] = std::array::from_fn(|i| ROUTES[i].load(Ordering::Relaxed));
    match *g {
        Some((t, _)) if now.duration_since(t) < Duration::from_secs(5) => return,
        Some((_, prev)) if prev == cur => {}
        _ => {
            if cur.iter().any(|c| *c > 0) {
                log(&format!(
                    "KBM: mouse buttons kept from Elden Ring so far: {} queue messages, {} GetAsyncKeyState, {} GetKeyState, {} GetKeyboardState reads; raw input: {} buffer reads, {} data reads, {} presses stripped",
                    cur[0], cur[1], cur[2], cur[3], cur[4], cur[5], cur[6]
                ));
            }
        }
    }
    *g = Some((now, cur));
}

fn hook_key_state() {
    unsafe {
        let user32 = GetModuleHandleA(b"user32.dll\0".as_ptr());
        if user32.is_null() {
            log("KBM: user32 not loaded: Elden Ring may still act on the mouse buttons");
            return;
        }
        let kb = GetProcAddress(user32, b"GetKeyboardState\0".as_ptr());
        let ks = GetProcAddress(user32, b"GetKeyState\0".as_ptr());
        let ok_kb = !kb.is_null()
            && GenericDetour::<GetKeyboardStateFn>::new(std::mem::transmute::<*mut c_void, GetKeyboardStateFn>(kb), keyboard_state_detour)
                .ok()
                .and_then(|h| KBSTATE_HOOK.set(h).ok())
                .and_then(|_| KBSTATE_HOOK.get())
                .is_some_and(|h| h.enable().is_ok());
        let ok_ks = !ks.is_null()
            && GenericDetour::<GetKeyStateFn>::new(std::mem::transmute::<*mut c_void, GetKeyStateFn>(ks), key_state_detour)
                .ok()
                .and_then(|h| KEYSTATE_HOOK.set(h).ok())
                .and_then(|_| KEYSTATE_HOOK.get())
                .is_some_and(|h| h.enable().is_ok());
        let ga = GetProcAddress(user32, b"GetAsyncKeyState\0".as_ptr());
        let pm = GetProcAddress(user32, b"PeekMessageW\0".as_ptr());
        let gm = GetProcAddress(user32, b"GetMessageW\0".as_ptr());
        let ok_ga = !ga.is_null()
            && GenericDetour::<GetAsyncKeyStateFn>::new(std::mem::transmute::<*mut c_void, GetAsyncKeyStateFn>(ga), async_detour)
                .ok()
                .and_then(|h| ASYNC_HOOK.set(h).ok())
                .and_then(|_| ASYNC_HOOK.get())
                .is_some_and(|h| h.enable().is_ok());
        let ok_pm = !pm.is_null()
            && GenericDetour::<PeekMessageWFn>::new(std::mem::transmute::<*mut c_void, PeekMessageWFn>(pm), peek_detour)
                .ok()
                .and_then(|h| PEEK_HOOK.set(h).ok())
                .and_then(|_| PEEK_HOOK.get())
                .is_some_and(|h| h.enable().is_ok());
        let ok_gm = !gm.is_null()
            && GenericDetour::<GetMessageWFn>::new(std::mem::transmute::<*mut c_void, GetMessageWFn>(gm), getmsg_detour)
                .ok()
                .and_then(|h| GETMSG_HOOK.set(h).ok())
                .and_then(|_| GETMSG_HOOK.get())
                .is_some_and(|h| h.enable().is_ok());
        let rb = GetProcAddress(user32, b"GetRawInputBuffer\0".as_ptr());
        let rd = GetProcAddress(user32, b"GetRawInputData\0".as_ptr());
        let ok_rb = !rb.is_null()
            && GenericDetour::<GetRawInputBufferFn>::new(std::mem::transmute::<*mut c_void, GetRawInputBufferFn>(rb), raw_buffer_detour)
                .ok()
                .and_then(|h| RAWBUF_HOOK.set(h).ok())
                .and_then(|_| RAWBUF_HOOK.get())
                .is_some_and(|h| h.enable().is_ok());
        let ok_rd = !rd.is_null()
            && GenericDetour::<GetRawInputDataFn>::new(std::mem::transmute::<*mut c_void, GetRawInputDataFn>(rd), raw_data_detour)
                .ok()
                .and_then(|h| RAWDATA_HOOK.set(h).ok())
                .and_then(|_| RAWDATA_HOOK.get())
                .is_some_and(|h| h.enable().is_ok());
        let on = |ok: bool| if ok { "on" } else { "FAILED" };
        log(&format!("KBM: raw input hooks: GetRawInputBuffer {}, GetRawInputData {}", on(ok_rb), on(ok_rd)));
        log(&format!(
            "KBM: key state hooks: GetKeyboardState {}, GetKeyState {}, GetAsyncKeyState {}, PeekMessageW {}, GetMessageW {} (the mapped mouse buttons are kept from Elden Ring's own reads too)",
            on(ok_kb), on(ok_ks), on(ok_ga), on(ok_pm), on(ok_gm)
        ));
    }
}

/// Hooks DirectInput's device reads (every device shares dinput8.dll's code): a throwaway keyboard
/// device gives the vtable. The window's mouse messages go through `wnd_msg`, the key state reads
/// through `hook_key_state`.
pub fn install() {
    if !settings().enabled || STATE_HOOK.get().is_some() {
        return;
    }
    let _ = hudhook::WND_MSG_HOOK.set(wnd_msg);
    hook_key_state();
    unsafe {
        let mut module = GetModuleHandleA(b"dinput8.dll\0".as_ptr());
        if module.is_null() {
            module = LoadLibraryA(b"dinput8.dll\0".as_ptr());
        }
        let create = if module.is_null() { std::ptr::null_mut() } else { GetProcAddress(module, b"DirectInput8Create\0".as_ptr()) };
        if create.is_null() {
            log("KBM: dinput8.dll not found: Elden Ring will also act on the keys");
            return;
        }
        let create: DirectInput8CreateFn = std::mem::transmute(create);
        let mut di: *mut c_void = std::ptr::null_mut();
        if create(GetModuleHandleA(std::ptr::null()), 0x0800, &IID_IDIRECTINPUT8W, &mut di, std::ptr::null_mut()) < 0 || di.is_null() {
            log("KBM: DirectInput8Create failed");
            return;
        }
        // IDirectInput8W::CreateDevice is vtable slot 3.
        type CreateDeviceFn = unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void, *mut c_void) -> i32;
        let create_device: CreateDeviceFn = std::mem::transmute(vtable_fn(di, 3));
        let mut dev: *mut c_void = std::ptr::null_mut();
        if create_device(di, &GUID_SYSKEYBOARD, &mut dev, std::ptr::null_mut()) < 0 || dev.is_null() {
            log("KBM: CreateDevice(keyboard) failed");
            return;
        }
        let state: GetDeviceStateFn = std::mem::transmute(vtable_fn(dev, 9));
        let data: GetDeviceDataFn = std::mem::transmute(vtable_fn(dev, 10));
        type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;
        let release_dev: ReleaseFn = std::mem::transmute(vtable_fn(dev, 2));
        let release_di: ReleaseFn = std::mem::transmute(vtable_fn(di, 2));
        let ok_state = GenericDetour::<GetDeviceStateFn>::new(state, state_detour)
            .ok()
            .and_then(|h| STATE_HOOK.set(h).ok())
            .and_then(|_| STATE_HOOK.get())
            .is_some_and(|h| h.enable().is_ok());
        let ok_data = GenericDetour::<GetDeviceDataFn>::new(data, data_detour)
            .ok()
            .and_then(|h| DATA_HOOK.set(h).ok())
            .and_then(|_| DATA_HOOK.get())
            .is_some_and(|h| h.enable().is_ok());
        release_dev(dev);
        release_di(di);
        log(&format!("KBM: DirectInput hooks {} / {} (Elden Ring's keys and mouse buttons for Halo's controls are taken from it in gameplay)", if ok_state { "on" } else { "FAILED" }, if ok_data { "on" } else { "FAILED" }));
    }
}

/// How many key events were kept from Elden Ring so far (for the log).
pub fn blocked_count() -> u32 {
    BLOCKED.load(Ordering::Relaxed)
}
