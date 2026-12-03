//! A clean exit instead of the game's shutdown panic.
//!
//! The mod's per-frame work runs as tasks registered with the game's task system (fromsoftware-rs
//! `run_recurring`). That library can't unregister them yet (its TODO), and when the game tears the
//! task system down on exit it panics: the game's own DLPanic (int3, EXCEPTION_BREAKPOINT at
//! eldenring.exe+0xc59276 in 1.17.2), reached from its task teardown. Every quit crashed this way
//! (user, 2026-10-30: "unable to quit game without force quitting"), from the title screen and from
//! the world alike; Windows' crash dialog then sat behind the full-screen window.
//!
//! The panic comes after the game has saved and left its main loop, while it frees memory. This
//! vectored exception handler catches only that panic on that path (its call stack holds the task
//! teardown's return addresses, the same in every crash dump) and ends the process with exit code 0.
//! Any other panic is left alone.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::log;

/// The game's panic instruction and the return addresses of its task teardown above it (RVAs in
/// eldenring.exe 1.17.2, from the crash dumps' stacks, newest first).
const PANIC_INT3: usize = 0xc5_9276;
const TEARDOWN_RETURNS: [usize; 4] = [0x26d_99a1, 0x26a_38b7, 0x26a_3a79, 0x265_9389];
/// How far up the stack to look for them (bytes from the faulting Rsp).
const SCAN_BYTES: usize = 0x400;

const EXCEPTION_BREAKPOINT: u32 = 0x8000_0003;
const EXCEPTION_CONTINUE_SEARCH: i32 = 0;
/// CONTEXT (AMD64): Rsp's offset.
const CONTEXT_RSP: usize = 0x98;

#[repr(C)]
struct ExceptionRecord {
    code: u32,
    flags: u32,
    record: *mut ExceptionRecord,
    address: *mut c_void,
}

#[repr(C)]
struct ExceptionPointers {
    record: *mut ExceptionRecord,
    context: *mut u8,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn AddVectoredExceptionHandler(first: u32, handler: unsafe extern "system" fn(*mut ExceptionPointers) -> i32) -> *mut c_void;
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    fn GetCurrentProcess() -> *mut c_void;
    fn TerminateProcess(process: *mut c_void, code: u32) -> i32;
    fn GetCurrentThreadStackLimits(low: *mut usize, high: *mut usize);
}

static EXE_BASE: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn handler(info: *mut ExceptionPointers) -> i32 {
    unsafe {
        let Some(info) = info.as_ref() else { return EXCEPTION_CONTINUE_SEARCH };
        let Some(rec) = info.record.as_ref() else { return EXCEPTION_CONTINUE_SEARCH };
        let base = EXE_BASE.load(Ordering::Relaxed);
        if rec.code != EXCEPTION_BREAKPOINT || base == 0 || rec.address as usize != base + PANIC_INT3 || info.context.is_null() {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let rsp = std::ptr::read_unaligned(info.context.add(CONTEXT_RSP) as *const usize);
        let (mut low, mut high) = (0usize, 0usize);
        GetCurrentThreadStackLimits(&mut low, &mut high);
        if rsp < low || rsp >= high {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let end = (rsp + SCAN_BYTES).min(high);
        let mut found = [false; TEARDOWN_RETURNS.len()];
        let mut p = rsp & !7;
        while p + 8 <= end {
            let v = std::ptr::read(p as *const usize);
            if let Some(i) = TEARDOWN_RETURNS.iter().position(|r| base + r == v) {
                found[i] = true;
            }
            p += 8;
        }
        if found.iter().all(|f| *f) {
            log("SHUTDOWN: the game's exit panicked tearing down its tasks (the mod's are among them); ending the process cleanly (exit code 0).");
            TerminateProcess(GetCurrentProcess(), 0);
        }
        EXCEPTION_CONTINUE_SEARCH
    }
}

/// Installs the handler (first in line). Call once, early.
pub fn install() {
    unsafe {
        EXE_BASE.store(GetModuleHandleW(std::ptr::null()) as usize, Ordering::Relaxed);
        let h = AddVectoredExceptionHandler(1, handler);
        log(&format!(
            "SHUTDOWN: exit-panic handler {} (game base 0x{:x})",
            if h.is_null() { "NOT installed" } else { "installed" },
            EXE_BASE.load(Ordering::Relaxed)
        ));
    }
}
