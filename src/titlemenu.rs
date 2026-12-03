//! The title screen's menu in Halo's style (user, 2026-11-14: "i want a custom halo ui for the title
//! screen. all options just in a halo font and style").
//!
//! Elden Ring's own title menu stays in charge: the player's presses (pad, keyboard, mouse) go to it as
//! before, and the mod draws its entries over it in the Halo font, on a dark panel that hides the game's
//! list, with the game's cursor as the lit entry. Nothing is pressed for the player, so every entry
//! does exactly what it did. The panel shows while the title's main list (UI element 0 of
//! CSMenuManImp::ui_states) is up and no message box (43) is; Load Game, System and the rest are the
//! game's own screens.
//!
//! The cursor (mapped 2026-11-14, game 1.17, by scanning memory while pressing up and down):
//! CS::TitleTopDialog +0x50 -> CS::CommandSelectDialog +0x50 -> CS::GridControl, whose +0xd4 is the
//! chosen entry (1-based: 1 Continue, 2 Load Game, 3 New Game, 4 System, 5 Quit Game) and +0xd0 the
//! entry count plus two; it wraps around. Without CONTINUE the entries start at Load Game (cursor()). The title dialog is found by its class name (rtti.rs) and its
//! own calls hand the mod its address; every link is checked by its vtable before it's read, so a
//! game version that moved things just leaves Elden Ring's menu as it is.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

use eldenring::cs::{CSMenuManImp, WorldChrMan};
use fromsoftware_shared::FromStatic;

use crate::log;
use crate::rtti::{self, Caught};

const MAIN_LIST_UI: usize = 0;
const MESSAGE_BOX_UI: usize = 43;
const CSD_OFFSET: usize = 0x50;
const GRID_OFFSET: usize = 0x50;
/// The list's entry count (two more than the entries shown), then the chosen entry.
const COUNT_OFFSET: usize = 0xd0;
const LABELS: [&str; 5] = ["CONTINUE", "LOAD GAME", "NEW GAME", "SYSTEM", "QUIT GAME"];

struct Vtables {
    title: usize,
    command: usize,
    grid: usize,
}

static VTABLES: OnceLock<Vtables> = OnceLock::new();
static CAUGHT: Caught = Caught::new();

/// Off with "title_menu=0" in halomod_hud.txt (Elden Ring's own title menu).
fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let text = std::fs::read_to_string(crate::paths::settings("hud")).unwrap_or_default();
        !text.lines().any(|l| l.split_once('=').is_some_and(|(k, v)| k.trim() == "title_menu" && matches!(v.trim(), "0" | "false")))
    })
}

/// Finds the title menu's classes and starts catching the title dialog (a thread: the search reads
/// the exe's data sections).
pub fn install() {
    if !enabled() {
        log("TITLE MENU: off (title_menu=0); Elden Ring's own");
        return;
    }
    let _ = std::thread::Builder::new().name("halomod-titlemenu".into()).spawn(|| {
        // Soon after start-up, and again until the classes are there: a fixed 4 s wait left Elden
        // Ring's own list up until then (user, 2026-11-24: "the custom main menu ui takes some time to
        // load"). The dialog's calls are caught whenever they come.
        let started = Instant::now();
        // (No wait first: a quick press through PRESS ANY BUTTON beat even a 1 s wait.)
        let (title, command, grid, t) = loop {
            let t = Instant::now();
            if let (Some(title), Some(command), Some(grid)) = (rtti::vtable("TitleTopDialog@CS"), rtti::vtable("CommandSelectDialog@CS"), rtti::vtable("GridControl@CS")) {
                break (title, command, grid, t);
            }
            if started.elapsed().as_secs() >= 30 {
                log("TITLE MENU: the title dialog's classes weren't found; Elden Ring's own title menu stays");
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        };
        let n = rtti::catch_this(title, &CAUGHT);
        let _ = VTABLES.set(Vtables { title, command, grid });
        log(&format!(
            "TITLE MENU: TitleTopDialog's vtable caught ({n} functions), found in {:.0} ms, {:.1} s after start-up",
            t.elapsed().as_secs_f32() * 1000.0,
            started.elapsed().as_secs_f32()
        ));
    });
}

/// The game's title list: the chosen entry (1-based) and how many entries it has.
///
/// The list's entry count is the grid's +0xd0 less two (measured 2026-11-21: 7 with CONTINUE, 6
/// without; the cursor reads 1 on the first entry either way). Elden Ring leaves CONTINUE out when the
/// character it would continue is gone (deleted), and the list starts at LOAD GAME: labelled as if
/// CONTINUE were first, every Halo row opened the game's next one (user, 2026-11-21: "continue brings
/// up load game, new game brings up system, system quits, i cant even select quit").
fn cursor() -> Option<(u32, usize)> {
    let vt = VTABLES.get()?;
    let dialog = CAUGHT.this.load(Ordering::Relaxed);
    if rtti::read_usize(dialog)? != vt.title {
        return None;
    }
    let command = rtti::read_usize(dialog + CSD_OFFSET)?;
    if rtti::read_usize(command)? != vt.command {
        return None;
    }
    let grid = rtti::read_usize(command + GRID_OFFSET)?;
    if rtti::read_usize(grid)? != vt.grid {
        return None;
    }
    let v = rtti::read_u32s(grid + COUNT_OFFSET, 2)?;
    let (count, chosen) = (v[0], v[1]);
    let entries = count.saturating_sub(2) as usize;
    {
        static LAST: std::sync::Mutex<(usize, u32, u32)> = std::sync::Mutex::new((0, 0, 0));
        if let Ok(mut l) = LAST.try_lock() {
            if *l != (grid, count, chosen) {
                *l = (grid, count, chosen);
                log(&format!("TITLE MENU: cursor {chosen} of {entries} entries (list count {count}, grid {grid:#x})"));
            }
        }
    }
    // A list the mod doesn't know (not 3..5 entries): Elden Ring's own menu shows instead.
    ((3..=LABELS.len()).contains(&entries) && (1..=entries as u32).contains(&chosen)).then_some((chosen, entries))
}

pub struct TitleView {
    pub items: Vec<&'static str>,
    pub selected: usize,
    pub alpha: f32,
}

/// The Halo title menu to draw this frame (render thread), or None.
pub fn view() -> Option<TitleView> {
    if !enabled() || VTABLES.get().is_none() {
        return None;
    }
    let at_title = unsafe { WorldChrMan::instance() }.is_err();
    let list_up = at_title
        && unsafe { CSMenuManImp::instance() }.is_ok_and(|mm| {
            let vis = |i: usize| mm.ui_states.get(i).is_some_and(|s| s.visible());
            vis(MAIN_LIST_UI) && !vis(MESSAGE_BOX_UI)
        });
    let cur = if list_up { cursor() } else { None };
    let (chosen, entries) = cur?;
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        log(&format!(
            "TITLE MENU: showing ({entries} entries, cursor {chosen}; dialog caught in its slot {})",
            CAUGHT.slot.load(Ordering::Relaxed)
        ));
    }
    // Entries drop off the top (CONTINUE first, then LOAD GAME): the last `entries` labels.
    let items: Vec<&'static str> = LABELS[LABELS.len() - entries..].to_vec();
    let selected = chosen as usize - 1;
    // Fully there from the first frame: Elden Ring's list fades in at the same moment, and showed
    // through a fading panel (recording, 2026-11-14: "the title screen ui shows elden rings for a
    // second as well").
    Some(TitleView { items, selected, alpha: 1.0 })
}
