//! Elden Ring's own HUD off while Chief's HUD draws: the game's Display > HUD option is forced to
//! Off in memory (only the Halo save keeps it; the profile uses a separate save file). Menus, the
//! pause menu and messages are untouched. `hide_elden_hud=0` in halomod_hud.txt keeps the game's HUD.
//!
//! Also logs which of the game's UI elements are visible whenever that changes (CSMenuManImp
//! ui_states), so the menus can be mapped from a play session.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::sync::OnceLock;

use eldenring::cs::{CSFeManImp, GameSettings, HudType};
use fromsoftware_shared::FromStatic;

use crate::log;

fn settings_path() -> String {
    crate::paths::settings("hud")
}

#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn GetModuleHandleA(name: *const u8) -> *const u8;
}

/// The game's own "get game settings" function, as Cheat Engine tables find GameDataMan:
/// `mov rax, [rip+GameDataMan]; test rax, rax; je +5; mov rax, [rax+58h]; ret; ret`. GameDataMan
/// isn't in the game's reflection data, and 0x58 is `game_settings` in the crate's layout.
const GET_SETTINGS: [Option<u8>; 18] = [
    Some(0x48), Some(0x8B), Some(0x05), None, None, None, None, Some(0x48), Some(0x85), Some(0xC0),
    Some(0x74), Some(0x05), Some(0x48), Some(0x8B), Some(0x40), Some(0x58), Some(0xC3), Some(0xC3),
];
const SETTINGS_OFFSET: usize = 0x58;

/// Address of the static GameDataMan pointer, found once in the exe's code.
fn game_data_man_static() -> Option<usize> {
    static ADDR: OnceLock<Option<usize>> = OnceLock::new();
    *ADDR.get_or_init(|| {
        let found = unsafe { scan_text(&GET_SETTINGS) };
        match found {
            Some(at) => {
                let disp = unsafe { std::ptr::read_unaligned((at + 3) as *const i32) };
                let addr = (at as isize + 7 + disp as isize) as usize;
                log(&format!("EHUD: found GameDataMan at exe+{:#x}", addr - unsafe { GetModuleHandleA(std::ptr::null()) } as usize));
                Some(addr)
            }
            None => {
                log("EHUD: GameDataMan pattern not found; Elden Ring's HUD stays");
                None
            }
        }
    })
}

/// First match of a byte pattern in the exe's executable sections.
unsafe fn scan_text(pattern: &[Option<u8>]) -> Option<usize> {
    let base = unsafe { GetModuleHandleA(std::ptr::null()) };
    if base.is_null() {
        return None;
    }
    let rd32 = |o: usize| unsafe { std::ptr::read_unaligned(base.add(o) as *const u32) };
    let rd16 = |o: usize| unsafe { std::ptr::read_unaligned(base.add(o) as *const u16) };
    let nt = rd32(0x3C) as usize;
    let sections = rd16(nt + 6) as usize;
    let opt_size = rd16(nt + 20) as usize;
    let first = nt + 24 + opt_size;
    for i in 0..sections {
        let h = first + i * 40;
        let characteristics = rd32(h + 36);
        if characteristics & 0x2000_0000 == 0 {
            continue; // not executable
        }
        let (va, size) = (rd32(h + 12) as usize, rd32(h + 8) as usize);
        let bytes = unsafe { std::slice::from_raw_parts(base.add(va), size) };
        if let Some(pos) = bytes.windows(pattern.len()).position(|w| w.iter().zip(pattern).all(|(b, p)| p.map_or(true, |p| p == *b))) {
            return Some(base as usize + va + pos);
        }
    }
    None
}

/// The game's settings, through GameDataMan.
/// Test (cooptest "hud auto" / "hud off"): Elden Ring's own HUD option (with hide_elden_hud=0 the
/// mod leaves it so; a save the mod played keeps "Off").
pub fn set_game_hud(auto: bool) -> bool {
    match game_settings() {
        Some(gs) => {
            gs.hud_type = if auto { HudType::Auto } else { HudType::Off };
            true
        }
        None => false,
    }
}

fn game_settings() -> Option<&'static mut GameSettings> {
    let stat = game_data_man_static()?;
    let gdm = unsafe { std::ptr::read(stat as *const usize) };
    if gdm == 0 {
        return None;
    }
    let settings = unsafe { std::ptr::read((gdm + SETTINGS_OFFSET) as *const usize) };
    if settings == 0 {
        return None;
    }
    unsafe { (settings as *mut GameSettings).as_mut() }
}

/// The game's master volume times its effects volume (both 0..10 in the options), 0..1.
pub(crate) fn effects_volume() -> Option<f32> {
    let gs = game_settings()?;
    let (master, effects) = (gs.master_volume, gs.sfx_volume);
    (master <= 10 && effects <= 10).then(|| master as f32 / 10.0 * effects as f32 / 10.0)
}

/// The game's music volume (master x music, 0..1), for Halo 2's menu music.
pub(crate) fn music_volume() -> Option<f32> {
    let gs = game_settings()?;
    let (master, music) = (gs.master_volume, gs.music_volume);
    (master <= 10 && music <= 10).then(|| master as f32 / 10.0 * music as f32 / 10.0)
}

fn hide_setting() -> bool {
    static S: OnceLock<bool> = OnceLock::new();
    *S.get_or_init(|| {
        let text = std::fs::read_to_string(settings_path()).unwrap_or_default();
        !text.lines().any(|l| {
            l.split_once('=').is_some_and(|(k, v)| k.trim() == "hide_elden_hud" && matches!(v.trim(), "0" | "false"))
        })
    })
}

static FORCED: AtomicBool = AtomicBool::new(false);
/// A full-screen game menu is open (the pause menu's UI element 28, the map's / system menus' 61:
/// seen in the UI log going pause -> map -> warp). World models aren't drawn over it.
static FULL_MENU: AtomicBool = AtomicBool::new(false);
pub fn full_menu_open() -> bool {
    FULL_MENU.load(Ordering::Relaxed)
}

/// A loading screen (UI elements 25, and 6: its art, still fading out after the load) or the game's
/// fade (23: a load fading in and out, a menu closing) is on screen: Chief's guns and the HUD wait for it (user, 2026-11-13: "guns show during
/// transition"; the HUD and sword were drawn over the loading screen's art).
static TRANSITION: AtomicBool = AtomicBool::new(false);
pub fn transition() -> bool {
    TRANSITION.load(Ordering::Relaxed)
}

/// True while the game's HUD option is held at Off (the game then reports its HUD as hidden in
/// normal play, which the gameplay check must accept).
pub fn forced() -> bool {
    FORCED.load(Ordering::Relaxed)
}

struct State {
    forced: bool,
    error_logged: bool,
    last_ui: Option<(u8, Vec<usize>)>,
}

static STATE: Mutex<State> = Mutex::new(State { forced: false, error_logged: false, last_ui: None });

/// The game's interact prompt ("Touch grace", "Talk", "Traverse the mist", ...): UI element 19 of
/// CSMenuManImp::ui_states. In the play logs it shows when the character stands at a grace (after
/// loading there) and goes once Y is used or the character walks off (2026-10-24).
const ACTION_PROMPT_UI: usize = 19;

/// The interact prompt is on screen, or a ladder or a grace is in reach (the mod hides their prompts:
/// ladder.rs, terminal.rs). Y then goes straight to the game: input.rs.
pub fn action_prompt_visible() -> bool {
    let Ok(fe) = (unsafe { CSFeManImp::instance() }) else { return false };
    let mm = unsafe { fe.menu_man.as_ref() };
    mm.ui_states.get(ACTION_PROMPT_UI).is_some_and(|s| s.visible())
        || crate::ladder::ladder_in_reach()
        || crate::terminal::grace_in_reach()
        // The game's prompts are hidden (ladder::hide_all_prompts): its action in reach counts.
        || (!elden_prompts() && crate::ladder::action_in_reach().is_some())
}

/// The item pick-up list (UI element 9) still showed with its lines' time at 0 (user, 2026-11-14:
/// "still pops up", "can i get the prompt telling me i picked something up to disappear too?").
/// Measured (a probe logged the words of CSFeManImp::get_item_log_view_model that changed as the list
/// appeared, three pick-ups): its lines are 0x128 bytes apart; line k's "showing" byte is at
/// 0x151 + k*0x128 (1 while shown) and its timer at 0x154 + k*0x128 (6.0 s when it comes; both 0 when
/// it goes; the item's name string at 0x60..0x78, its count at 0x88). Each frame a line that came on
/// is ended at once (both 0), as the game ends it after its 6 s.
const ITEM_LOG_LINES: usize = 24;
const ITEM_LOG_STRIDE: usize = 0x128;
const ITEM_LOG_SHOWING: usize = 0x151;
const ITEM_LOG_TIMER: usize = 0x154;

fn hide_item_log() {
    static HIDDEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let Ok(fe) = (unsafe { CSFeManImp::instance_mut() }) else { return };
    let vm = &mut fe.get_item_log_view_model;
    for k in 0..ITEM_LOG_LINES {
        let flag = ITEM_LOG_SHOWING + k * ITEM_LOG_STRIDE;
        let timer = ITEM_LOG_TIMER + k * ITEM_LOG_STRIDE;
        if timer + 4 > vm.len() || vm[flag] != 1 {
            continue;
        }
        let t = f32::from_le_bytes(vm[timer..timer + 4].try_into().unwrap_or([0; 4]));
        // Only a line that looks like one (its timer a few seconds or less).
        if !(t > 0.0 && t <= 60.0) {
            continue;
        }
        vm[flag] = 0;
        vm[timer..timer + 4].copy_from_slice(&0.0f32.to_le_bytes());
        if HIDDEN.fetch_add(1, Ordering::Relaxed) < 3 {
            log(&format!("EHUD: item pick-up line {k} hidden (it had {t:.1} s)"));
        }
    }
}

/// The game's tutorial and item pick-up pop-ups kept (elden_popups=1 in halomod_hud.txt); off by default.
pub fn elden_popups() -> bool {
    static P: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *P.get_or_init(|| {
        let text = std::fs::read_to_string(settings_path()).unwrap_or_default();
        text.lines().any(|l| l.split_once('=').is_some_and(|(k, v)| k.trim() == "elden_popups" && v.trim() == "1"))
    })
}

/// The game's own "Y" prompts kept (elden_prompts=1 in halomod_hud.txt); off by default.
pub fn elden_prompts() -> bool {
    static P: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *P.get_or_init(|| {
        let text = std::fs::read_to_string(settings_path()).unwrap_or_default();
        text.lines().any(|l| l.split_once('=').is_some_and(|(k, v)| k.trim() == "elden_prompts" && v.trim() == "1"))
    })
}

/// At the title (no world: the HUD tick doesn't run), its UI elements on screen, logged when they
/// change (menumusic.rs's thread, 4 times a second): for mapping the title menu.
pub fn log_title_ui() {
    static LAST: std::sync::Mutex<Option<(u8, Vec<usize>)>> = std::sync::Mutex::new(None);
    // The front end manager isn't there before a world: the menu manager is.
    let Ok(mm) = (unsafe { eldenring::cs::CSMenuManImp::instance() }) else { return };
    let hud = 255u8;
    let visible: Vec<usize> = mm.ui_states.iter().enumerate().filter(|(_, s)| s.visible()).map(|(i, _)| i).collect();
    let now = Some((hud, visible));
    if let Ok(mut last) = LAST.lock() {
        if *last != now {
            if let Some((h, v)) = &now {
                log(&format!("UI (title): hud_state={h} visible={v:?}"));
            }
            *last = now;
        }
    }
}

/// Test hook (settings file "titleprobe"): "snap" keeps the menu manager's memory (itself, its menu
/// data, what its window job and pop-up menu point at); "diff" logs the 32-bit words that changed since
/// (for mapping the title menu's state and cursor). Read from menumusic.rs's thread at the title.
pub fn title_probe() {
    static SNAP: std::sync::Mutex<Vec<(&'static str, usize, Vec<u8>)>> = std::sync::Mutex::new(Vec::new());
    let path = crate::paths::settings("titleprobe");
    let Ok(cmd) = std::fs::read_to_string(&path) else { return };
    let _ = std::fs::remove_file(&path);
    let Ok(mm) = (unsafe { eldenring::cs::CSMenuManImp::instance() }) else { return };
    let base = mm as *const _ as usize;
    let read = |addr: usize, len: usize| -> Option<Vec<u8>> {
        use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
        use windows::Win32::System::Threading::GetCurrentProcess;
        if addr < 0x10000 {
            return None;
        }
        let mut v = vec![0u8; len];
        let mut n = 0usize;
        unsafe { ReadProcessMemory(GetCurrentProcess(), addr as *const _, v.as_mut_ptr() as *mut _, len, Some(&mut n)) }.ok()?;
        (n == len).then_some(v)
    };
    let ptr = |off: usize| read(base + off, 8).map(|b| usize::from_le_bytes(b.try_into().unwrap_or([0; 8]))).unwrap_or(0);
    let regions: Vec<(&'static str, usize, usize)> = vec![
        ("menu_man", base, 0x8a0),
        ("menu_data", ptr(0x8), 0x100),
        ("popup", ptr(0x80), 0x300),
        ("window_job", ptr(0x88), 0x400),
    ];
    let now: Vec<(&'static str, usize, Vec<u8>)> = regions.iter().filter_map(|(n, a, l)| read(*a, *l).map(|v| (*n, *a, v))).collect();
    let Ok(mut snap) = SNAP.lock() else { return };
    match cmd.trim() {
        "snap" => {
            log(&format!("TITLE PROBE: snapshot ({})", now.iter().map(|(n, a, _)| format!("{n} {a:#x}")).collect::<Vec<_>>().join(", ")));
            *snap = now;
        }
        "diff" => {
            for (n, a, v) in &now {
                let Some((_, a0, old)) = snap.iter().find(|(m, _, _)| m == n) else { continue };
                if a0 != a {
                    log(&format!("TITLE PROBE: {n} moved {a0:#x} -> {a:#x}"));
                    continue;
                }
                let mut d = Vec::new();
                for i in (0..v.len().min(old.len())).step_by(4) {
                    let x = u32::from_le_bytes(old[i..i + 4].try_into().unwrap_or([0; 4]));
                    let y = u32::from_le_bytes(v[i..i + 4].try_into().unwrap_or([0; 4]));
                    if x != y {
                        d.push(format!("+{i:#x}: {x:#x}->{y:#x}"));
                    }
                }
                log(&format!("TITLE PROBE: {n}: {} changed: {}", d.len(), d.iter().take(40).cloned().collect::<Vec<_>>().join(", ")));
            }
            *snap = now;
        }
        _ => {}
    }
}

/// Game thread, every frame.
pub fn tick() {
    // The game's "Y" prompts off (every few seconds: its parameters are in memory only).
    if !elden_prompts() {
        static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
        static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if let Ok(mut last) = LAST.try_lock() {
            if last.is_none_or(|t| t.elapsed().as_secs_f32() > 3.0) {
                *last = Some(std::time::Instant::now());
                let n = crate::ladder::hide_all_prompts();
                if n > 0 && !LOGGED.swap(true, Ordering::Relaxed) {
                    log(&format!("EHUD: Elden Ring's Y prompts hidden ({n} action buttons; the actions still answer Y)"));
                }
            }
        }
    }
    // Its pop-ups off too (user, 2026-11-14: "tutorial pop-ups, item pick-ups"): the game's own
    // "show tutorials" option off, and each picked-up item's line in the item log gone at once
    // (MenuCommonParam item_get_log_alive_time 0). elden_popups=1 in halomod_hud.txt keeps them.
    if !elden_popups() {
        static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
        static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if let Ok(mut last) = LAST.try_lock() {
            if last.is_none_or(|t| t.elapsed().as_secs_f32() > 3.0) {
                *last = Some(std::time::Instant::now());
                let mut tutorials = false;
                if let Some(gs) = game_settings() {
                    // A bool: only touch it while it reads as one.
                    let raw = unsafe { std::ptr::read(std::ptr::addr_of!(gs.show_tutorials) as *const u8) };
                    if raw <= 1 {
                        gs.show_tutorials = false;
                        tutorials = true;
                    }
                }
                let mut items = false;
                if let Ok(repo) = unsafe { eldenring::cs::SoloParamRepository::instance_mut() } {
                    if let Some(row) = repo.get_mut::<eldenring::cs::MenuCommonParam>(0) {
                        row.set_item_get_log_alive_time(0.0);
                        items = true;
                    }
                }
                if (tutorials || items) && !LOGGED.swap(true, Ordering::Relaxed) {
                    log(&format!("EHUD: Elden Ring's pop-ups off (tutorials {tutorials}, item pick-up log {items})"));
                }
            }
        }
        hide_item_log();
    }
    let Ok(mut st) = STATE.lock() else { return };
    if hide_setting() {
        match game_settings() {
            Some(gs) => {
                // Only touch a value that looks like the HUD option (Off, On, Auto).
                let raw = unsafe { std::ptr::read(std::ptr::addr_of!(gs.hud_type) as *const u8) };
                if raw > 2 {
                    if !st.error_logged {
                        st.error_logged = true;
                        log(&format!("EHUD: unexpected HUD option value {raw}; leaving Elden Ring's HUD alone"));
                    }
                    return;
                }
                if gs.hud_type != HudType::Off {
                    if !st.forced {
                        log(&format!("EHUD: Elden Ring's HUD off (was {:?}); Chief's HUD only", gs.hud_type));
                    }
                    gs.hud_type = HudType::Off;
                }
                st.forced = true;
                FORCED.store(true, Ordering::Relaxed);
            }
            None => {}
        }
    }

    // Which of the game's UI elements are on screen (for mapping the menus).
    if let Ok(fe) = unsafe { CSFeManImp::instance() } {
        let hud = fe.hud_state as u8;
        let mm = unsafe { fe.menu_man.as_ref() };
        let visible: Vec<usize> = mm.ui_states.iter().enumerate().filter(|(_, s)| s.visible()).map(|(i, _)| i).collect();
        FULL_MENU.store(visible.iter().any(|&i| i == 28 || i == 61), Ordering::Relaxed);
        // The Halo pause menu follows the game's (pausemenu.rs).
        crate::pausemenu::tick(&visible, hud);
        TRANSITION.store(visible.iter().any(|&i| i == 6 || i == 23 || i == 25), Ordering::Relaxed);
        let now = Some((hud, visible));
        if st.last_ui != now {
            if let Some((h, v)) = &now {
                log(&format!("UI: hud_state={h} visible={v:?}"));
            }
            st.last_ui = now;
        }
    }
}
