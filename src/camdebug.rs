//! Development aid: while the "camdebug" settings file exists, logs which floats of the game's
//! follow camera (ChrCam + 0x60 -> ChrExFollowCam) changed since the last dump, next to the view's
//! yaw and pitch, so its angle fields can be found by turning the camera.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use eldenring::cs::WorldChrMan;
use fromsoftware_shared::FromStatic;

use crate::log;

const DUMP_BYTES: usize = 0x340;

static WATCHED: AtomicBool = AtomicBool::new(false);

/// Hardware write watchpoints (debug registers DR0/DR1) on every thread of the game for a few
/// seconds; logs each distinct instruction that wrote there (module + offset) and how often.
mod watch {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
    use std::time::Duration;

    use crate::log;

    #[repr(C)]
    struct ThreadEntry32 {
        size: u32,
        usage: u32,
        tid: u32,
        owner_pid: u32,
        base_pri: i32,
        delta_pri: i32,
        flags: u32,
    }
    /// x64 CONTEXT (1232 bytes): ContextFlags +0x30, Dr0..Dr3 +0x48.., Dr6 +0x68, Dr7 +0x70, Rip +0xf8.
    #[repr(C, align(16))]
    struct Context([u8; 1232]);
    #[repr(C)]
    struct ExceptionPointers {
        record: *mut u8,
        context: *mut u8,
    }

    #[link(name = "kernel32", kind = "raw-dylib")]
    unsafe extern "system" {
        fn AddVectoredExceptionHandler(first: u32, handler: unsafe extern "system" fn(*mut ExceptionPointers) -> i32) -> *mut c_void;
        fn RemoveVectoredExceptionHandler(h: *mut c_void) -> u32;
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
        fn Thread32First(snap: isize, te: *mut ThreadEntry32) -> i32;
        fn Thread32Next(snap: isize, te: *mut ThreadEntry32) -> i32;
        fn OpenThread(access: u32, inherit: i32, tid: u32) -> isize;
        fn SuspendThread(h: isize) -> u32;
        fn ResumeThread(h: isize) -> u32;
        fn GetThreadContext(h: isize, ctx: *mut Context) -> i32;
        fn SetThreadContext(h: isize, ctx: *const Context) -> i32;
        fn CloseHandle(h: isize) -> i32;
        fn GetCurrentProcessId() -> u32;
        fn GetCurrentThreadId() -> u32;
        fn GetModuleHandleExW(flags: u32, addr: *const c_void, out: *mut isize) -> i32;
        fn GetModuleFileNameW(m: isize, buf: *mut u16, n: u32) -> u32;
    }

    const SLOTS: usize = 16;
    static RIPS: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
    /// Hits per slot; bit 31 set when DR1 (the second address) fired.
    static COUNTS: [AtomicU32; SLOTS] = [const { AtomicU32::new(0) }; SLOTS];

    unsafe extern "system" fn handler(ep: *mut ExceptionPointers) -> i32 {
        unsafe {
            let rec = (*ep).record;
            let ctx = (*ep).context;
            if std::ptr::read_unaligned(rec as *const u32) != 0x8000_0004 {
                return 0; // not a single step: keep searching
            }
            let dr6 = std::ptr::read_unaligned(ctx.add(0x68) as *const u64);
            if dr6 & 3 == 0 {
                return 0;
            }
            let rip = std::ptr::read_unaligned(ctx.add(0xf8) as *const u64);
            let key = rip | if dr6 & 2 != 0 { 1 << 63 } else { 0 };
            for i in 0..SLOTS {
                let cur = RIPS[i].load(Ordering::Relaxed);
                if cur == key || (cur == 0 && RIPS[i].compare_exchange(0, key, Ordering::Relaxed, Ordering::Relaxed).is_ok()) {
                    COUNTS[i].fetch_add(1, Ordering::Relaxed);
                    break;
                }
            }
            std::ptr::write_unaligned(ctx.add(0x68) as *mut u64, 0);
            -1 // continue execution
        }
    }

    /// Sets (or with `None` clears) DR0/DR1 as 4-byte write watchpoints on every other thread.
    fn set_all(addrs: Option<(usize, usize)>) -> u32 {
        let mut n = 0;
        unsafe {
            let snap = CreateToolhelp32Snapshot(0x4, 0);
            if snap == -1 {
                return 0;
            }
            let (me, pid) = (GetCurrentThreadId(), GetCurrentProcessId());
            let mut te = ThreadEntry32 { size: std::mem::size_of::<ThreadEntry32>() as u32, usage: 0, tid: 0, owner_pid: 0, base_pri: 0, delta_pri: 0, flags: 0 };
            let mut ok = Thread32First(snap, &mut te);
            while ok != 0 {
                if te.owner_pid == pid && te.tid != me {
                    let h = OpenThread(0x2 | 0x8 | 0x10 | 0x40, 0, te.tid);
                    if h != 0 {
                        SuspendThread(h);
                        let mut c = Context([0; 1232]);
                        std::ptr::write_unaligned(c.0.as_mut_ptr().add(0x30) as *mut u32, 0x0010_0010);
                        if GetThreadContext(h, &mut c) != 0 {
                            let p = c.0.as_mut_ptr();
                            let mut dr7 = std::ptr::read_unaligned(p.add(0x70) as *const u64);
                            // DR0, DR1: local enable, write-only, 4 bytes.
                            dr7 &= !(0b11 | 0b1100 | (0xff << 16));
                            if let Some((a0, a1)) = addrs {
                                std::ptr::write_unaligned(p.add(0x48) as *mut u64, a0 as u64);
                                std::ptr::write_unaligned(p.add(0x50) as *mut u64, a1 as u64);
                                dr7 |= 0b0101 | (0b1101 << 16) | (0b1101 << 20);
                            }
                            std::ptr::write_unaligned(p.add(0x70) as *mut u64, dr7);
                            if SetThreadContext(h, &c) != 0 {
                                n += 1;
                            }
                        }
                        ResumeThread(h);
                        CloseHandle(h);
                    }
                }
                ok = Thread32Next(snap, &mut te);
            }
            CloseHandle(snap);
        }
        n
    }

    fn module_of(addr: u64) -> String {
        unsafe {
            let mut m: isize = 0;
            // FROM_ADDRESS | UNCHANGED_REFCOUNT
            if GetModuleHandleExW(0x4 | 0x2, addr as *const c_void, &mut m) == 0 {
                return format!("{addr:#x}");
            }
            let mut buf = [0u16; 260];
            let len = GetModuleFileNameW(m, buf.as_mut_ptr(), 260) as usize;
            let path = String::from_utf16_lossy(&buf[..len]);
            let name = path.rsplit('\\').next().unwrap_or(&path).to_string();
            format!("{name}+{:#x}", addr - m as u64)
        }
    }

    pub fn run(a0: usize, a1: usize, secs: Duration) {
        for i in 0..SLOTS {
            RIPS[i].store(0, Ordering::Relaxed);
            COUNTS[i].store(0, Ordering::Relaxed);
        }
        let veh = unsafe { AddVectoredExceptionHandler(1, handler) };
        let n = set_all(Some((a0, a1)));
        log(&format!("CAMDEBUG: watching writes to {a0:#x} (yaw) and {a1:#x} (pitch) on {n} threads for {secs:?}"));
        std::thread::sleep(secs);
        set_all(None);
        std::thread::sleep(Duration::from_millis(100));
        unsafe { RemoveVectoredExceptionHandler(veh) };
        for i in 0..SLOTS {
            let k = RIPS[i].load(Ordering::Relaxed);
            if k == 0 {
                break;
            }
            let what = if k >> 63 != 0 { "pitch" } else { "yaw" };
            log(&format!("CAMDEBUG: {what} written by {} ({} times)", module_of(k & !(1 << 63)), COUNTS[i].load(Ordering::Relaxed)));
        }
        log("CAMDEBUG: watch done");
    }
}

struct State {
    last: Option<Instant>,
    prev: Vec<f32>,
}
static STATE: Mutex<State> = Mutex::new(State { last: None, prev: Vec::new() });

/// The follow camera's address (ChrCam + 0x60), if the world has a camera.
pub fn follow_cam() -> Option<*mut u8> {
    let wcm = unsafe { WorldChrMan::instance() }.ok()?;
    let chr_cam = wcm.chr_cam?.as_ptr() as *mut u8;
    let p = unsafe { std::ptr::read_unaligned(chr_cam.add(0x60) as *const *mut u8) };
    (!p.is_null()).then_some(p)
}

pub fn tick() {
    let Ok(mut s) = STATE.try_lock() else { return };
    if s.last.is_some_and(|t| t.elapsed() < Duration::from_millis(300)) {
        return;
    }
    s.last = Some(Instant::now());
    // Development: where the game's interact system lives, for reading it from outside.
    {
        static LOGGED: AtomicBool = AtomicBool::new(false);
        if !LOGGED.load(Ordering::Relaxed) {
            if let Ok(abm) = unsafe { eldenring::cs::CSActionButtonManImp::instance() } {
                LOGGED.store(true, Ordering::Relaxed);
                log(&format!("CAMDEBUG: CSActionButtonMan at {:p}", abm as *const _));
            }
        }
    }
    let file = crate::paths::settings("camdebug");
    if !std::path::Path::new(&file).exists() {
        s.prev.clear();
        WATCHED.store(false, Ordering::Relaxed);
        return;
    }
    let Some(fc) = follow_cam() else { return };
    // "watch" in the file: find the code that writes the camera's yaw (hardware watchpoint).
    if !WATCHED.swap(true, Ordering::Relaxed) && std::fs::read_to_string(&file).is_ok_and(|t| t.contains("watch")) {
        let addr = fc as usize;
        std::thread::spawn(move || watch::run(addr + 0x154, addr + 0x150, Duration::from_secs(3)));
    }
    let now: Vec<f32> = (0..DUMP_BYTES / 4).map(|i| unsafe { std::ptr::read_unaligned(fc.add(i * 4) as *const f32) }).collect();
    // The view: the follow camera's own matrix (CSCam: matrix at 0x10, rows right/up/forward).
    let fwd = [now[0x30 / 4], now[0x34 / 4], now[0x38 / 4]];
    let yaw = fwd[0].atan2(fwd[2]).to_degrees();
    let pitch = fwd[1].clamp(-1.0, 1.0).asin().to_degrees();
    if s.prev.len() == now.len() {
        let mut changed = Vec::new();
        for (i, (&a, &b)) in s.prev.iter().zip(now.iter()).enumerate() {
            if i * 4 < 0x60 {
                continue; // the matrix itself
            }
            if a.is_finite() && b.is_finite() && (a - b).abs() > 1e-4 && b.abs() < 100.0 {
                changed.push(format!("{:#05x}:{:.4}", i * 4, b));
            }
        }
        if !changed.is_empty() {
            changed.truncate(48);
            log(&format!("CAMDEBUG: view yaw {yaw:.2} pitch {pitch:.2} | {}", changed.join(" ")));
        }
    } else {
        log(&format!("CAMDEBUG: follow cam at {fc:p}, view yaw {yaw:.2} pitch {pitch:.2}"));
    }
    s.prev = now;
}
