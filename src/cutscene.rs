//! Is one of Elden Ring's cutscenes playing? (user, 2026-11-07: "when cutscenes start i want the
//! weapons to disappear for the cutscenes").
//!
//! The game's cutscene player is the CSRemo singleton ("remo" is FromSoftware's name for its
//! cutscenes). First Person Souls (erfps2.dll) turns its camera off the same way: CSRemo's
//! pointer at +8 is set and the state at +0x40 there isn't 1 (1 = nothing playing). Read from its
//! disassembly (2026-11-07); this build's layout, like the rest of the mod's addresses.

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};

use from_singleton::FromSingleton;

use crate::log;

struct CSRemo;

impl FromSingleton for CSRemo {
    fn name() -> Cow<'static, str> {
        Cow::Borrowed("CSRemo")
    }
}

static PLAYING: AtomicBool = AtomicBool::new(false);

/// True while a cutscene plays (as of the last `tick`).
pub fn playing() -> bool {
    PLAYING.load(Ordering::Relaxed)
}

fn read() -> bool {
    let Some(remo) = from_singleton::address_of::<CSRemo>() else { return false };
    unsafe {
        let inner = *((remo.as_ptr() as usize + 8) as *const usize);
        if inner == 0 {
            return false;
        }
        *((inner + 0x40) as *const u32) != 1
    }
}

/// Each frame (game thread): note cutscenes starting and ending.
pub fn tick() {
    static FIRST: AtomicBool = AtomicBool::new(true);
    if FIRST.swap(false, Ordering::Relaxed) {
        match from_singleton::address_of::<CSRemo>() {
            Some(remo) => unsafe {
                let inner = *((remo.as_ptr() as usize + 8) as *const usize);
                let state = if inner == 0 { None } else { Some(*((inner + 0x40) as *const u32)) };
                log(&format!("CUTSCENE: CSRemo found ({:p}); player {inner:#x}, state {state:?} (1 = none playing)", remo.as_ptr()));
            },
            None => log("CUTSCENE: CSRemo not found: cutscenes won't hide the guns"),
        }
    }
    let now = read();
    if PLAYING.swap(now, Ordering::Relaxed) != now {
        log(if now { "CUTSCENE: started: Chief's guns, arms, legs and the HUD are hidden" } else { "CUTSCENE: over" });
    }
}
