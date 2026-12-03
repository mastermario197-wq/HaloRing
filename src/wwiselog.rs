//! Development: logs the sound files Elden Ring's Wwise opens by name ("WWISE: open sd:/....wem"),
//! to find which file is the title music (replaced with silence so Halo 2's menu music can play,
//! menumusic.rs). On only while the "wwiselog" settings file exists.
//!
//! The game opens Wwise files through DLMOW::IOHookBlocking's open-by-name, the function me3 hooks
//! for its sound overrides (called directly too, so it is detoured rather than its vtable slot
//! patched). It is found the way me3 finds it without RTTI: its call site (call; cmp eax,1; je;
//! add reg,0x38; cmp qword [rbp..],8).

use std::ffi::c_void;
use std::sync::OnceLock;

use retour::GenericDetour;

use crate::log;

type OpenByName = unsafe extern "C" fn(usize, *const u16, u64, usize, usize, usize) -> usize;

static HOOK: OnceLock<GenericDetour<OpenByName>> = OnceLock::new();

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
}

unsafe extern "C" fn logged(this: usize, path: *const u16, mode: u64, a: usize, b: usize, c: usize) -> usize {
    unsafe {
        if !path.is_null() {
            let mut n = 0;
            while n < 512 && *path.add(n) != 0 {
                n += 1;
            }
            let name = String::from_utf16_lossy(std::slice::from_raw_parts(path, n));
            log(&format!("WWISE: open {name} (mode {mode})"));
        }
        match HOOK.get() {
            Some(h) => h.call(this, path, mode, a, b, c),
            None => 0,
        }
    }
}

/// (start, bytes) of a section of the loaded exe.
unsafe fn section(base: usize, name: &[u8]) -> Option<(usize, usize)> {
    unsafe {
        let pe = base + *((base + 0x3C) as *const u32) as usize;
        let count = *((pe + 6) as *const u16) as usize;
        let opt = *((pe + 20) as *const u16) as usize;
        let first = pe + 24 + opt;
        for i in 0..count {
            let h = first + i * 40;
            let n = std::slice::from_raw_parts(h as *const u8, 8);
            if n.starts_with(name) && n.get(name.len()).is_none_or(|&c| c == 0) {
                let size = *((h + 8) as *const u32) as usize;
                let va = *((h + 12) as *const u32) as usize;
                return Some((base + va, size));
            }
        }
        None
    }
}

/// me3's pattern: E8 rel32, 83 F8 01, (74 xx | 0F 84 rel32), 4x 83 Cx 38, 4x 83 (7D xx | BD rel32) 08.
fn find_call(text: &[u8]) -> Option<usize> {
    let n = text.len();
    let mut i = 0;
    while i + 24 < n {
        if text[i] == 0xE8 && text[i + 5] == 0x83 && text[i + 6] == 0xF8 && text[i + 7] == 0x01 {
            let mut j = i + 8;
            if text[j] == 0x74 {
                j += 2;
            } else if text[j] == 0x0F && text[j + 1] == 0x84 {
                j += 6;
            } else {
                i += 1;
                continue;
            }
            if (0x48..=0x4F).contains(&text[j]) && text[j + 1] == 0x83 && (0xC0..=0xC7).contains(&text[j + 2]) && text[j + 3] == 0x38 {
                j += 4;
                if (0x48..=0x4F).contains(&text[j]) && text[j + 1] == 0x83 {
                    let k = match text[j + 2] {
                        0x7D => j + 4,
                        0xBD => j + 7,
                        _ => 0,
                    };
                    if k != 0 && k < n && text[k] == 0x08 {
                        return Some(i);
                    }
                }
            }
        }
        i += 1;
    }
    None
}

pub fn install() {
    if !std::path::Path::new(&crate::paths::settings("wwiselog")).exists() {
        return;
    }
    unsafe {
        let base = GetModuleHandleW(std::ptr::null()) as usize;
        let Some((text, text_len)) = section(base, b".text") else {
            log("WWISE: no .text section");
            return;
        };
        let code = std::slice::from_raw_parts(text as *const u8, text_len);
        let Some(at) = find_call(code) else {
            log("WWISE: open-by-name call not found");
            return;
        };
        let rel = i32::from_le_bytes([code[at + 1], code[at + 2], code[at + 3], code[at + 4]]);
        let func = (text + at + 5).wrapping_add_signed(rel as isize);
        let f: OpenByName = std::mem::transmute(func);
        let hook = match GenericDetour::<OpenByName>::new(f, logged) {
            Ok(h) => h,
            Err(e) => {
                log(&format!("WWISE: detour failed: {e:?}"));
                return;
            }
        };
        if let Err(e) = hook.enable() {
            log(&format!("WWISE: enabling the detour failed: {e:?}"));
            return;
        }
        let _ = HOOK.set(hook);
        log(&format!("WWISE: logging opens (function +0x{:x})", func - base));
    }
}
