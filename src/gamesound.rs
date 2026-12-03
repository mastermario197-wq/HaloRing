//! Elden Ring's own sounds the mod silences or swaps, and its "YOU DIED" banner.
//!
//! Elden Ring plays every sound by name ("Play_c800000100", "Play_f000001000"): Wwise turns the name
//! into its id with AK::SoundEngine::GetIDFromString (FNV-1 of the lowercase name). Both versions of
//! that function (wide and narrow) are detoured: a name the mod doesn't want gets an id no bank has,
//! so Wwise plays nothing; a swapped one gets the other sound's id. With the "wwiselog" settings
//! file, every name is logged too ("WWISE: event play_..."), at most once a second each.
//!
//! CSMenuManImp::DisplayStatusMessage is detoured as well: message 5 ("YOU DIED") is not shown
//! (user, 2026-11-07: "get rid of the 'YOU DIED' message ... in halo when you die the music stops
//! and you just respawn").
//!
//! Addresses are the 1.17.2 exe's (its hash is checked before anything is installed); the bytes
//! there are checked too.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use retour::GenericDetour;

use crate::log;

type IdW = unsafe extern "C" fn(*const u16) -> u32;
type IdA = unsafe extern "C" fn(*const u8) -> u32;
type StatusMsg = unsafe extern "C" fn(usize, i32) -> bool;

/// GetIDFromString(const wchar_t*), GetIDFromString(const char*), DisplayStatusMessage.
const ID_W_RVA: usize = 0x223c620;
const ID_A_RVA: usize = 0x223c500;
const STATUS_RVA: usize = 0x7676a0;
/// What must be there: the two hash functions' entry jumps and bodies, the banner's prologue.
const ID_W_BODY: (usize, &[u8]) = (0x16, &[0x48, 0x89, 0x9c, 0x24, 0x60, 0x01, 0x00, 0x00]);
const ID_A_BODY: (usize, &[u8]) = (0x1c, &[0x48, 0x89, 0x9c, 0x24, 0x40, 0x01, 0x00, 0x00]);
const STATUS_START: &[u8] = &[0x40, 0x53, 0x48, 0x83, 0xec, 0x30];
const STATUS_YOU_DIED: i32 = 5;
const STATUS_LOST_GRACE_DISCOVERED: i32 = 11;

static HOOK_W: OnceLock<GenericDetour<IdW>> = OnceLock::new();
static HOOK_A: OnceLock<GenericDetour<IdA>> = OnceLock::new();
static HOOK_STATUS: OnceLock<GenericDetour<StatusMsg>> = OnceLock::new();
static LOGGING: AtomicBool = AtomicBool::new(false);
/// Names logged recently (each at most once a second).
static SEEN: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
/// Sounds stopped so far (logged now and then).
static SILENCED: AtomicU32 = AtomicU32::new(0);

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
}

/// Wwise's id for a name (FNV-1, 32 bit, of the lowercase name).
fn fnv(name: &[u8]) -> u32 {
    let mut h: u32 = 2166136261;
    for &c in name {
        h = h.wrapping_mul(16777619) ^ c.to_ascii_lowercase() as u32;
    }
    h
}

/// An id no bank has: Wwise plays nothing for it.
fn silent_id() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    *ID.get_or_init(|| fnv(b"halomod_silence"))
}

enum Rule {
    Keep,
    Silence(&'static str),
}

/// What happens to the sound `name` (lowercase).
fn rule(name: &[u8]) -> Rule {
    // Torrent (character 8000) is the Warthog: his hooves, snorts and calls are not wanted (user,
    // 2026-11-07: "torrents 'trollups' sound plays when driving the warthog ... only warthog
    // sounds should play").
    if name.starts_with(b"play_c8000") {
        return Rule::Silence("Torrent");
    }
    // Elden Ring's music player: the Halo tracks play instead (music.rs; the title keeps its own,
    // already silent: menumusic.rs).
    if name.starts_with(b"play_m") && name != b"play_m100000000" && crate::music::active() {
        return Rule::Silence("Halo music instead");
    }
    // His hooves are the shared horse footsteps (play_c0999011xx: only heard while riding).
    if crate::warthog::active() && name.starts_with(b"play_c0999011") {
        return Rule::Silence("Torrent's hooves");
    }
    // Dying: Chief's own death line plays (death.rs), not the Tarnished's death cry (character 1000:
    // play_c100008100, after the "playervoice" switch) nor Elden Ring's death stings
    // (play_s000007801 as you fall, play_s000007800 with the YOU DIED banner). User, 2026-11-07:
    // "get rid of the 'YOU DIED' sound when killed and the you died music", "when you die in the mod
    // you can hear the elden ring character do a 'death cry' i just want chiefs death sound".
    if crate::death::active() && (name.starts_with(b"play_c1000") || name.starts_with(b"play_s0000078")) {
        return Rule::Silence("death");
    }
    Rule::Keep
}

fn note(name: &str, what: &str) {
    if !LOGGING.load(Ordering::Relaxed) {
        return;
    }
    let Ok(mut g) = SEEN.try_lock() else { return };
    let seen = g.get_or_insert_with(HashMap::new);
    let now = Instant::now();
    if seen.get(name).is_some_and(|t| now.duration_since(*t).as_secs_f32() < 1.0) {
        return;
    }
    seen.insert(name.to_string(), now);
    if seen.len() > 4096 {
        seen.retain(|_, t| now.duration_since(*t).as_secs_f32() < 5.0);
    }
    drop(g);
    log(&format!("WWISE: event {name}{what}"));
}

/// The id for `name` (lowercased into `buf[..n]`), or None for the game's own.
fn decide(buf: &[u8]) -> Option<u32> {
    let _p = crate::prof::span("sound_names");
    let name = std::str::from_utf8(buf).unwrap_or("?");
    if !name.starts_with("play_") && !name.starts_with("stop_") {
        crate::music::note(name);
    }
    match rule(buf) {
        Rule::Keep => {
            note(name, "");
            None
        }
        Rule::Silence(why) => {
            let n = SILENCED.fetch_add(1, Ordering::Relaxed) + 1;
            note(name, &format!(" (silenced: {why})"));
            if n == 1 || n % 500 == 0 {
                log(&format!("SOUND: {n} Elden Ring sounds silenced so far (last {name}, {why})"));
            }
            Some(silent_id())
        }
    }
}

unsafe extern "C" fn id_w(name: *const u16) -> u32 {
    unsafe {
        if !name.is_null() {
            let mut buf = [0u8; 96];
            let mut n = 0;
            while n < buf.len() {
                let c = *name.add(n);
                if c == 0 {
                    break;
                }
                buf[n] = if c < 128 { (c as u8).to_ascii_lowercase() } else { b'?' };
                n += 1;
            }
            if n < buf.len() {
                if let Some(id) = decide(&buf[..n]) {
                    return id;
                }
            }
        }
        match HOOK_W.get() {
            Some(h) => h.call(name),
            None => 0,
        }
    }
}

unsafe extern "C" fn id_a(name: *const u8) -> u32 {
    unsafe {
        if !name.is_null() {
            let mut buf = [0u8; 96];
            let mut n = 0;
            while n < buf.len() {
                let c = *name.add(n);
                if c == 0 {
                    break;
                }
                buf[n] = c.to_ascii_lowercase();
                n += 1;
            }
            if n < buf.len() {
                if let Some(id) = decide(&buf[..n]) {
                    return id;
                }
            }
        }
        match HOOK_A.get() {
            Some(h) => h.call(name),
            None => 0,
        }
    }
}

unsafe extern "C" fn status_message(this: usize, message: i32) -> bool {
    if message == STATUS_YOU_DIED {
        log("DEATH: YOU DIED banner skipped");
        return true;
    }
    // A grace found: the HUD shows TERMINAL ACTIVATED over the terminal model (terminal.rs).
    if message == STATUS_LOST_GRACE_DISCOVERED {
        crate::terminal::banner_shown();
        log("TERMINAL: the game's grace-found banner skipped; the HUD shows TERMINAL ACTIVATED");
        return true;
    }
    match HOOK_STATUS.get() {
        Some(h) => unsafe { h.call(this, message) },
        None => false,
    }
}

fn bytes_at(addr: usize, want: &[u8]) -> bool {
    unsafe { std::slice::from_raw_parts(addr as *const u8, want.len()) == want }
}

pub fn install() {
    LOGGING.store(std::path::Path::new(&crate::paths::settings("wwiselog")).exists(), Ordering::Relaxed);
    let base = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    let w = base + ID_W_RVA;
    let a = base + ID_A_RVA;
    if bytes_at(w, &[0xe9]) && bytes_at(w + ID_W_BODY.0, ID_W_BODY.1) && bytes_at(a, &[0xe9]) && bytes_at(a + ID_A_BODY.0, ID_A_BODY.1) {
        unsafe {
            match GenericDetour::<IdW>::new(std::mem::transmute::<usize, IdW>(w), id_w) {
                Ok(h) => match h.enable() {
                    Ok(()) => {
                        let _ = HOOK_W.set(h);
                    }
                    Err(e) => log(&format!("SOUND: enabling the wide name hook failed: {e:?}")),
                },
                Err(e) => log(&format!("SOUND: wide name hook failed: {e:?}")),
            }
            match GenericDetour::<IdA>::new(std::mem::transmute::<usize, IdA>(a), id_a) {
                Ok(h) => match h.enable() {
                    Ok(()) => {
                        let _ = HOOK_A.set(h);
                    }
                    Err(e) => log(&format!("SOUND: enabling the name hook failed: {e:?}")),
                },
                Err(e) => log(&format!("SOUND: name hook failed: {e:?}")),
            }
        }
        log(&format!(
            "SOUND: Elden Ring sound names hooked (wide {}, narrow {}){}",
            HOOK_W.get().is_some(),
            HOOK_A.get().is_some(),
            if LOGGING.load(Ordering::Relaxed) { "; logging them" } else { "" }
        ));
    } else {
        log("SOUND: Wwise's name functions aren't where this build has them; Torrent's sounds stay");
    }
    let s = base + STATUS_RVA;
    if bytes_at(s, STATUS_START) {
        unsafe {
            match GenericDetour::<StatusMsg>::new(std::mem::transmute::<usize, StatusMsg>(s), status_message) {
                Ok(h) => match h.enable() {
                    Ok(()) => {
                        let _ = HOOK_STATUS.set(h);
                        log("DEATH: YOU DIED banner hooked");
                    }
                    Err(e) => log(&format!("DEATH: enabling the banner hook failed: {e:?}")),
                },
                Err(e) => log(&format!("DEATH: banner hook failed: {e:?}")),
            }
        }
    } else {
        log("DEATH: the status message function isn't where this build has it; YOU DIED stays");
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn fnv_matches_wwise() {
        // MODLOG: Play_UI_Select_Item's id in MCC's bank, Play_f000001000's in Elden Ring's.
        assert_eq!(super::fnv(b"Play_f000001000"), super::fnv(b"play_f000001000"));
        assert_ne!(super::silent_id(), 0);
    }
}
