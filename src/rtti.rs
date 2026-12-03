//! Elden Ring's classes by name, through the run-time type information MSVC keeps in the exe: a class's
//! type descriptor (".?AVTitleTopDialog@CS@@"), its complete object locator, and the vtable that points
//! at that locator. Found the same way in any game version, so nothing here hard-codes an address.
//!
//! `catch_this` puts a tiny stub in front of every function of a vtable: the stub writes the object it
//! was called on (rcx) to a static, then jumps to the game's function. The game calls its menus' virtual
//! functions every frame, so the static soon holds the live object (titlemenu.rs reads the title menu's
//! cursor through it). Callers must check the object's vtable before trusting it (`read_usize` +
//! compare): it may be gone.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, AtomicUsize};

use crate::log;

#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn GetModuleHandleA(name: *const u8) -> *const u8;
    fn VirtualProtect(addr: *const c_void, size: usize, new: u32, old: *mut u32) -> i32;
    fn VirtualAlloc(addr: *const c_void, size: usize, ty: u32, protect: u32) -> *mut c_void;
    fn GetCurrentProcess() -> isize;
    fn ReadProcessMemory(process: isize, addr: *const c_void, buf: *mut c_void, size: usize, read: *mut usize) -> i32;
    fn VirtualQuery(addr: *const c_void, info: *mut MemoryInfo, size: usize) -> usize;
}

#[repr(C)]
#[derive(Default)]
struct MemoryInfo {
    base: usize,
    allocation_base: usize,
    allocation_protect: u32,
    partition: u16,
    region_size: usize,
    state: u32,
    protect: u32,
    kind: u32,
}

/// The parts of [start, end) that can be read without touching a guard page or an uncommitted one
/// (a launch died of a stack overflow while the first version read whole sections: 2026-11-14), as
/// merged runs.
fn readable(start: usize, end: usize) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut at = start;
    while at < end {
        let mut mi = MemoryInfo::default();
        if unsafe { VirtualQuery(at as *const c_void, &mut mi, std::mem::size_of::<MemoryInfo>()) } == 0 || mi.region_size == 0 {
            break;
        }
        let next = (mi.base + mi.region_size).min(end);
        let ok = mi.state == 0x1000 && mi.protect & 0x101 == 0 && mi.protect & 0xEE != 0;
        if ok {
            match out.last_mut() {
                Some(last) if last.1 == at => last.1 = next,
                _ => out.push((at, next)),
            }
        }
        at = next;
    }
    out
}

struct Section {
    start: usize,
    end: usize,
    exec: bool,
}

fn sections() -> (usize, Vec<Section>) {
    let base = unsafe { GetModuleHandleA(std::ptr::null()) } as usize;
    let rd32 = |o: usize| unsafe { std::ptr::read_unaligned((base + o) as *const u32) };
    let rd16 = |o: usize| unsafe { std::ptr::read_unaligned((base + o) as *const u16) };
    let nt = rd32(0x3C) as usize;
    let count = rd16(nt + 6) as usize;
    let first = nt + 24 + rd16(nt + 20) as usize;
    let list = (0..count)
        .map(|i| {
            let h = first + i * 40;
            let (va, size) = (rd32(h + 12) as usize, rd32(h + 8) as usize);
            Section { start: base + va, end: base + va + size, exec: rd32(h + 36) & 0x2000_0000 != 0 }
        })
        .collect();
    (base, list)
}

/// Reads a pointer-sized value without faulting on memory that is gone.
pub fn read_usize(addr: usize) -> Option<usize> {
    read_u32s(addr, 2).map(|v| v[0] as usize | (v[1] as usize) << 32)
}

/// Reads `n` 32-bit values without faulting on memory that is gone.
pub fn read_u32s(addr: usize, n: usize) -> Option<Vec<u32>> {
    if addr < 0x10000 {
        return None;
    }
    let mut v = vec![0u32; n];
    let mut got = 0usize;
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), addr as *const c_void, v.as_mut_ptr() as *mut c_void, n * 4, &mut got) };
    (ok != 0 && got == n * 4).then_some(v)
}

/// The vtable of a class, by its decorated name without the ".?AV" and "@@" ("TitleTopDialog@CS" for
/// CS::TitleTopDialog). The primary vtable (the locator's offset 0).
pub fn vtable(class: &str) -> Option<usize> {
    let (base, secs) = sections();
    let name = format!(".?AV{class}@@\0");
    let needle = name.as_bytes();
    let data: Vec<&Section> = secs.iter().filter(|s| !s.exec).collect();
    // Readable runs of the data sections, as (start, bytes).
    let runs: Vec<(usize, &[u8])> = data
        .iter()
        .flat_map(|sec| readable(sec.start, sec.end))
        .map(|(a, b)| (a, unsafe { std::slice::from_raw_parts(a as *const u8, b - a) }))
        .collect();
    // The type descriptor: vtable pointer, spare, then the name.
    let mut descriptor = None;
    for (start, b) in &runs {
        if let Some(p) = b.windows(needle.len()).position(|w| w == needle) {
            descriptor = Some(start + p - 0x10);
            break;
        }
    }
    let td_rva = (descriptor? - base) as u32;
    // The complete object locator: signature 1, offset, constructor offset, the descriptor's RVA, the
    // hierarchy's RVA, its own RVA.
    let mut locator = None;
    'find: for (start, b) in &runs {
        let mut i = (4 - start % 4) % 4;
        while i + 24 <= b.len() {
            let at = |k: usize| u32::from_le_bytes([b[i + k], b[i + k + 1], b[i + k + 2], b[i + k + 3]]);
            if at(12) == td_rva && at(0) == 1 && at(4) == 0 && at(20) as usize == start + i - base {
                locator = Some(start + i);
                break 'find;
            }
            i += 4;
        }
    }
    let locator = locator? as u64;
    // The vtable follows the pointer to its locator.
    for (start, b) in &runs {
        let mut i = (8 - start % 8) % 8;
        while i + 16 <= b.len() {
            let v = u64::from_le_bytes(b[i..i + 8].try_into().ok()?);
            if v == locator {
                let vt = start + i + 8;
                let first = u64::from_le_bytes(b[i + 8..i + 16].try_into().ok()?) as usize;
                if secs.iter().any(|x| x.exec && x.start <= first && first < x.end) {
                    return Some(vt);
                }
            }
            i += 8;
        }
    }
    None
}

/// How many functions the vtable lists (entries pointing into the exe's code; at most 96).
fn slot_count(vt: usize) -> usize {
    let (_, secs) = sections();
    (0..96)
        .take_while(|&k| {
            let f = unsafe { std::ptr::read((vt + k * 8) as *const usize) };
            secs.iter().any(|s| s.exec && s.start <= f && f < s.end)
        })
        .count()
}

/// The last object a caught class's function was called on, and which slot (for the log). The stubs
/// write `this` at +0 and the slot at +8.
#[repr(C)]
pub struct Caught {
    pub this: AtomicUsize,
    pub slot: AtomicU64,
}

impl Caught {
    pub const fn new() -> Self {
        Self { this: AtomicUsize::new(0), slot: AtomicU64::new(u64::MAX) }
    }
}

/// Puts a stub in front of every function of the vtable that records `this` in `out`. Returns the
/// number of functions caught.
pub fn catch_this(vt: usize, out: &'static Caught) -> usize {
    let n = slot_count(vt);
    if n == 0 {
        return 0;
    }
    const STUB: usize = 48; // 33 bytes of code
    let mem = unsafe { VirtualAlloc(std::ptr::null(), n * STUB, 0x3000, 0x40) } as usize;
    if mem == 0 {
        log("RTTI: no memory for the stubs");
        return 0;
    }
    let this_at = &out.this as *const AtomicUsize as u64;
    for k in 0..n {
        let slot = vt + k * 8;
        let orig = unsafe { std::ptr::read(slot as *const u64) };
        let mut code: Vec<u8> = Vec::with_capacity(STUB);
        // mov rax, &out.this ; mov [rax], rcx ; mov qword [rax+8], k ; mov rax, orig ; jmp rax
        code.extend_from_slice(&[0x48, 0xB8]);
        code.extend_from_slice(&this_at.to_le_bytes());
        code.extend_from_slice(&[0x48, 0x89, 0x08]);
        code.extend_from_slice(&[0x48, 0xC7, 0x40, 0x08]);
        code.extend_from_slice(&(k as u32).to_le_bytes());
        code.extend_from_slice(&[0x48, 0xB8]);
        code.extend_from_slice(&orig.to_le_bytes());
        code.extend_from_slice(&[0xFF, 0xE0]);
        let stub = mem + k * STUB;
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), stub as *mut u8, code.len()) };
        let mut old = 0u32;
        unsafe {
            if VirtualProtect(slot as *const c_void, 8, 0x04, &mut old) == 0 {
                log(&format!("RTTI: vtable slot {k} not writable"));
                continue;
            }
            std::ptr::write_volatile(slot as *mut u64, stub as u64);
            VirtualProtect(slot as *const c_void, 8, old, &mut old);
        }
    }
    n
}
