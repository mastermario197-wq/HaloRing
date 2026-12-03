//! The game's scene depth, copied each frame so our world draws (pickups, Chief's legs, the Halo
//! ring) sit behind walls, terrain and buildings. Method from the CS2 field note: the main depth
//! buffer is D32_FLOAT_S8X24, reversed Z; copy it at the first ClearDepthStencilView of that buffer
//! each frame, which is when it still holds the previous frame's finished scene.
//!
//! Two Direct3D 12 functions are hooked, installed before the game creates its own device (the
//! hooks are on the runtime's code, shared by every device): ID3D12Device::CreateDepthStencilView
//! (remembers which descriptor shows which depth texture) and
//! ID3D12GraphicsCommandList::ClearDepthStencilView (records the copy on the game's own command
//! list just before the clear). The copy is a texture of the same description; the viewmodel pass
//! reads it through a shader view.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use hudhook::util::{create_barrier, drop_barrier, try_out_ptr};
use hudhook::windows::core::Interface;
use hudhook::windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use hudhook::windows::Win32::Graphics::Direct3D12::*;
use hudhook::windows::Win32::Graphics::Dxgi::Common::*;
use retour::GenericDetour;

use crate::log;

type CreateDsvFn = unsafe extern "C" fn(*mut c_void, *mut c_void, *const D3D12_DEPTH_STENCIL_VIEW_DESC, usize);
type ClearDsvFn = unsafe extern "C" fn(*mut c_void, usize, i32, f32, u8, u32, *const c_void);
/// ID3D12Device::CopyDescriptorsSimple(count, dest start, src start, heap type).
type CopySimpleFn = unsafe extern "C" fn(*mut c_void, u32, usize, usize, i32);
/// ID3D12Device::CopyDescriptors(dest ranges, dest starts, dest sizes, src ranges, src starts, src sizes, heap type).
type CopyRangesFn = unsafe extern "C" fn(*mut c_void, u32, *const usize, *const u32, u32, *const usize, *const u32, i32);

/// ID3D12GraphicsCommandList4::BeginRenderPass(count, render targets, depth stencil, flags).
type BeginRenderPassFn = unsafe extern "C" fn(*mut c_void, u32, *const c_void, *const D3D12_RENDER_PASS_DEPTH_STENCIL_DESC, i32);
static RENDER_PASS_HOOK: OnceLock<GenericDetour<BeginRenderPassFn>> = OnceLock::new();
/// Render passes with a depth buffer logged so far (a few, to see how the game starts them).
static RP_LOGGED: AtomicU32 = AtomicU32::new(0);
static CREATE_HOOK: OnceLock<GenericDetour<CreateDsvFn>> = OnceLock::new();
static CLEAR_HOOK: OnceLock<GenericDetour<ClearDsvFn>> = OnceLock::new();
static COPY_SIMPLE_HOOK: OnceLock<GenericDetour<CopySimpleFn>> = OnceLock::new();
static COPY_RANGES_HOOK: OnceLock<GenericDetour<CopyRangesFn>> = OnceLock::new();
/// The DSV descriptor size (0 until first asked).
static DSV_INC: AtomicU32 = AtomicU32::new(0);
/// Depth views that reached the clear by a descriptor copy (logged once).
static COPIED_LOGGED: AtomicBool = AtomicBool::new(false);

/// Depth views the game created: descriptor -> (texture, width, height). The texture is only
/// remembered, not held: holding a reference kept every depth buffer the game threw away (shadow
/// maps on each area load) alive, and after a few teleports the game ran out of memory.
/// Since 1.17.2 the game clears the scene depth through a COPY of its view (CopyDescriptors into
/// a per-frame heap), so copies carry the entry over to their destination too.
#[derive(Clone, Copy)]
struct DsvInfo {
    res: usize,
    w: u32,
    h: u32,
    /// The view's format.
    fmt: i32,
}
/// Diagnostics: descriptor copies of depth views seen (calls) and entries carried by them, and a
/// few descriptors cleared that no view was seen made for, next to the screen-sized ones made.
static DSV_COPY_CALLS: AtomicU32 = AtomicU32::new(0);
static DSV_CARRIED: AtomicU32 = AtomicU32::new(0);
static UNKNOWN_SEEN: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static BIG_MADE: Mutex<Vec<(usize, u32, u32, i32)>> = Mutex::new(Vec::new());
static VIEWS: Mutex<Option<HashMap<usize, DsvInfo>>> = Mutex::new(None);

/// The copy of the scene depth (render-thread readers, game-thread writer).
pub struct Copy {
    pub res: ID3D12Resource,
    pub w: u32,
    pub h: u32,
    pub format: DXGI_FORMAT,
    /// Bumped when the texture is recreated (the shader view must be made again).
    pub generation: u32,
}
static COPY: Mutex<Option<Copy>> = Mutex::new(None);
/// Replaced copies, kept until the GPU can no longer be using them: (copy, frame replaced).
static RETIRED: Mutex<Vec<(ID3D12Resource, u32)>> = Mutex::new(Vec::new());
/// The game texture we copy (its pointer) and the last frame it was cleared: the game clears more
/// than one full-screen depth buffer; we stay on the main scene one.
static LOCKED: Mutex<Option<(usize, u32)>> = Mutex::new(None);

static ENABLED: AtomicBool = AtomicBool::new(false);
/// Back buffer size (set by the viewmodel pass): the scene depth matches it.
static BB_SIZE: AtomicU64 = AtomicU64::new(0);
/// Frame counter from the viewmodel pass, and the frame the last copy was recorded in.
static FRAME: AtomicU32 = AtomicU32::new(0);
static COPIED_FRAME: AtomicU32 = AtomicU32::new(u32::MAX);
static GENERATION: AtomicU32 = AtomicU32::new(0);
static LOGGED_FIRST: AtomicBool = AtomicBool::new(false);

/// Diagnostics while no copy is being made (it stopped after the 1.17.2 update): every depth
/// clear the hook sees, and why each was passed over, (reason, width, height, format) -> count.
static CLEARS: AtomicU32 = AtomicU32::new(0);
static MISSES: Mutex<Option<HashMap<(&'static str, u32, u32, i32), u32>>> = Mutex::new(None);
static MISS_REPORTS: AtomicU32 = AtomicU32::new(0);
/// Depth views logged so far (distinct size + format), at most a few dozen.
static VIEW_KINDS: Mutex<Vec<(u32, u32, i32, i32)>> = Mutex::new(Vec::new());

fn copy_stale(frame: u32) -> bool {
    let last = LAST_COPY.load(Ordering::Relaxed);
    last == u32::MAX || frame.wrapping_sub(last) > 300
}

fn miss(reason: &'static str, w: u32, h: u32, f: i32) {
    if !copy_stale(FRAME.load(Ordering::Relaxed)) {
        return;
    }
    if let Ok(mut m) = MISSES.try_lock() {
        let map = m.get_or_insert_with(HashMap::new);
        if map.len() < 256 {
            *map.entry((reason, w, h, f)).or_insert(0) += 1;
        }
    }
}

/// Once in a while, while no copy is made: what the hook saw instead.
fn report_misses(frame: u32) {
    if frame % 600 != 0 || !copy_stale(frame) || MISS_REPORTS.load(Ordering::Relaxed) >= 6 {
        return;
    }
    MISS_REPORTS.fetch_add(1, Ordering::Relaxed);
    let bb = BB_SIZE.load(Ordering::Relaxed);
    let views = VIEWS.try_lock().ok().and_then(|v| v.as_ref().map(|m| m.len())).unwrap_or(0);
    let mut lines: Vec<((&'static str, u32, u32, i32), u32)> =
        MISSES.try_lock().ok().and_then(|mut m| m.take()).map(|m| m.into_iter().collect()).unwrap_or_default();
    lines.sort_by(|a, b| b.1.cmp(&a.1));
    let list = lines.iter().take(10).map(|((r, w, h, f), n)| format!("{r} {w}x{h} fmt {f}: {n}")).collect::<Vec<_>>().join("; ");
    log(&format!(
        "DEPTH: no scene depth copy (frame {frame}, back buffer {}x{}, {} depth clears hooked so far, {views} views known, {} depth view copies ({} carried)). Passed over: {}",
        (bb >> 32) as u32,
        bb as u32,
        CLEARS.load(Ordering::Relaxed),
        DSV_COPY_CALLS.load(Ordering::Relaxed),
        DSV_CARRIED.load(Ordering::Relaxed),
        if list.is_empty() { "nothing".to_string() } else { list }
    ));
    let unknown = UNKNOWN_SEEN.try_lock().map(|u| u.iter().map(|h| format!("{h:#x}")).collect::<Vec<_>>().join(" ")).unwrap_or_default();
    let big = BIG_MADE
        .try_lock()
        .map(|b| b.iter().map(|(h, w, hh, f)| format!("{h:#x} {w}x{hh} fmt {f}")).collect::<Vec<_>>().join("; "))
        .unwrap_or_default();
    log(&format!("DEPTH: cleared descriptors never seen made: {unknown} | screen-sized views made: {big}"));
}

/// Installs the hooks. Call as early as possible (before the game creates its D3D12 device).
pub fn install() {
    if CREATE_HOOK.get().is_some() {
        return;
    }
    match unsafe { install_inner() } {
        Ok(()) => {
            ENABLED.store(true, Ordering::Relaxed);
            log("DEPTH: depth hooks installed (CreateDepthStencilView, ClearDepthStencilView, CopyDescriptors[Simple])");
        }
        Err(e) => log(&format!("DEPTH: hooks not installed ({e}); world models draw without the game's depth")),
    }
}

unsafe fn install_inner() -> Result<(), String> {
    // A temporary device and command list, only to find the runtime's functions.
    let device: ID3D12Device = try_out_ptr(|v| unsafe { D3D12CreateDevice(None::<&hudhook::windows::core::IUnknown>, D3D_FEATURE_LEVEL_11_0, v) })
        .map_err(|e| format!("D3D12CreateDevice: {e}"))?;
    let alloc: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.map_err(|e| format!("allocator: {e}"))?;
    let cl: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None::<&ID3D12PipelineState>) }.map_err(|e| format!("command list: {e}"))?;
    let create_ptr = device.vtable().CreateDepthStencilView as *const c_void;
    let clear_ptr = cl.vtable().ClearDepthStencilView as *const c_void;
    let copy_simple_ptr = device.vtable().CopyDescriptorsSimple as *const c_void;
    let copy_ranges_ptr = device.vtable().CopyDescriptors as *const c_void;
    // Render passes (command list 4): the game can clear its depth by starting a pass with it.
    let rp_ptr = cl.cast::<ID3D12GraphicsCommandList4>().ok().map(|c4| c4.vtable().BeginRenderPass as *const c_void);
    let _ = unsafe { cl.Close() };
    let create: CreateDsvFn = unsafe { std::mem::transmute(create_ptr) };
    let clear: ClearDsvFn = unsafe { std::mem::transmute(clear_ptr) };
    let copy_simple: CopySimpleFn = unsafe { std::mem::transmute(copy_simple_ptr) };
    let copy_ranges: CopyRangesFn = unsafe { std::mem::transmute(copy_ranges_ptr) };
    let h1 = unsafe { GenericDetour::<CreateDsvFn>::new(create, create_dsv_detour) }.map_err(|e| format!("detour CreateDepthStencilView: {e:?}"))?;
    let h2 = unsafe { GenericDetour::<ClearDsvFn>::new(clear, clear_dsv_detour) }.map_err(|e| format!("detour ClearDepthStencilView: {e:?}"))?;
    let h3 = unsafe { GenericDetour::<CopySimpleFn>::new(copy_simple, copy_simple_detour) }.map_err(|e| format!("detour CopyDescriptorsSimple: {e:?}"))?;
    let h4 = unsafe { GenericDetour::<CopyRangesFn>::new(copy_ranges, copy_ranges_detour) }.map_err(|e| format!("detour CopyDescriptors: {e:?}"))?;
    let _ = CREATE_HOOK.set(h1);
    let _ = CLEAR_HOOK.set(h2);
    let _ = COPY_SIMPLE_HOOK.set(h3);
    let _ = COPY_RANGES_HOOK.set(h4);
    if let Some(p) = rp_ptr {
        let f: BeginRenderPassFn = unsafe { std::mem::transmute(p) };
        match unsafe { GenericDetour::<BeginRenderPassFn>::new(f, begin_render_pass_detour) } {
            Ok(h) => {
                let _ = RENDER_PASS_HOOK.set(h);
            }
            Err(e) => log(&format!("DEPTH: BeginRenderPass hook not made ({e:?})")),
        }
    }
    unsafe {
        CREATE_HOOK.get().unwrap().enable().map_err(|e| format!("enable: {e:?}"))?;
        CLEAR_HOOK.get().unwrap().enable().map_err(|e| format!("enable: {e:?}"))?;
        // (Without these the scene depth is never found on 1.17.2, but the rest still works.)
        if let Err(e) = COPY_SIMPLE_HOOK.get().unwrap().enable() {
            log(&format!("DEPTH: CopyDescriptorsSimple hook failed ({e:?})"));
        }
        if let Err(e) = COPY_RANGES_HOOK.get().unwrap().enable() {
            log(&format!("DEPTH: CopyDescriptors hook failed ({e:?})"));
        }
        if let Some(h) = RENDER_PASS_HOOK.get() {
            match h.enable() {
                Ok(()) => log("DEPTH: BeginRenderPass hooked"),
                Err(e) => log(&format!("DEPTH: BeginRenderPass hook failed ({e:?})")),
            }
        }
    }
    Ok(())
}

fn dsv_inc(device: *mut c_void) -> usize {
    let v = DSV_INC.load(Ordering::Relaxed);
    if v != 0 {
        return v as usize;
    }
    let Some(d) = (unsafe { ID3D12Device::from_raw_borrowed(&device) }) else { return 0 };
    let inc = unsafe { d.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_DSV) };
    DSV_INC.store(inc, Ordering::Relaxed);
    inc as usize
}

/// A depth view copied to new descriptors: the destinations now show the source's texture.
fn carry_views(pairs: &mut dyn Iterator<Item = (usize, usize)>) {
    DSV_COPY_CALLS.fetch_add(1, Ordering::Relaxed);
    let Ok(mut v) = VIEWS.lock() else { return };
    let map = v.get_or_insert_with(HashMap::new);
    let mut carried = None;
    for (dest, src) in pairs {
        match map.get(&src).copied() {
            Some(info) => {
                DSV_CARRIED.fetch_add(1, Ordering::Relaxed);
                map.insert(dest, info);
                carried.get_or_insert(info);
            }
            None => {
                map.remove(&dest);
            }
        }
    }
    if let Some(i) = carried {
        if i.w >= 1280 && !COPIED_LOGGED.swap(true, Ordering::Relaxed) {
            log(&format!("DEPTH: the game copies its depth views ({}x{} seen copied); following the copies", i.w, i.h));
        }
    }
}

unsafe extern "C" fn copy_simple_detour(this: *mut c_void, n: u32, dest: usize, src: usize, heap_type: i32) {
    if let Some(h) = COPY_SIMPLE_HOOK.get() {
        unsafe { h.call(this, n, dest, src, heap_type) };
    }
    if heap_type != D3D12_DESCRIPTOR_HEAP_TYPE_DSV.0 || !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    let _ = std::panic::catch_unwind(|| {
        let inc = dsv_inc(this);
        if inc == 0 {
            return;
        }
        let n = n.min(4096) as usize;
        carry_views(&mut (0..n).map(|i| (dest + i * inc, src + i * inc)));
    });
}

unsafe extern "C" fn copy_ranges_detour(
    this: *mut c_void,
    nd: u32,
    dest_starts: *const usize,
    dest_sizes: *const u32,
    ns: u32,
    src_starts: *const usize,
    src_sizes: *const u32,
    heap_type: i32,
) {
    if let Some(h) = COPY_RANGES_HOOK.get() {
        unsafe { h.call(this, nd, dest_starts, dest_sizes, ns, src_starts, src_sizes, heap_type) };
    }
    if heap_type != D3D12_DESCRIPTOR_HEAP_TYPE_DSV.0 || !ENABLED.load(Ordering::Relaxed) || dest_starts.is_null() || src_starts.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(|| {
        let inc = dsv_inc(this);
        if inc == 0 {
            return;
        }
        // Each side as a flat list of descriptors (a null sizes array means ranges of one).
        let flat = |count: u32, starts: *const usize, sizes: *const u32| -> Vec<usize> {
            let mut out = Vec::new();
            for r in 0..count.min(4096) as usize {
                let start = unsafe { *starts.add(r) };
                let size = if sizes.is_null() { 1 } else { unsafe { *sizes.add(r) } } as usize;
                for i in 0..size.min(4096) {
                    out.push(start + i * inc);
                    if out.len() >= 4096 {
                        return out;
                    }
                }
            }
            out
        };
        let d = flat(nd, dest_starts, dest_sizes);
        let s = flat(ns, src_starts, src_sizes);
        carry_views(&mut d.into_iter().zip(s));
    });
}

/// The main scene depth's format: D32_FLOAT_S8X24 (typeless) as in the CS2 note, or plain
/// D32_FLOAT: the game's screen-sized depth cleared every frame is format 40 since early November
/// (seen 2026-11-10; the flashlight never drew, as the copy waited for format 19).
fn is_scene_depth(f: DXGI_FORMAT) -> bool {
    is_depth32(f)
}

/// The copy's format: typeless, so a shader view can read it (a D32_FLOAT texture can't be
/// viewed as R32_FLOAT; R32_TYPELESS is in the same copy group).
fn copy_format(f: DXGI_FORMAT) -> DXGI_FORMAT {
    if f == DXGI_FORMAT_D32_FLOAT {
        DXGI_FORMAT_R32_TYPELESS
    } else if f == DXGI_FORMAT_D32_FLOAT_S8X24_UINT {
        DXGI_FORMAT_R32G8X24_TYPELESS
    } else {
        f
    }
}

fn is_depth32(f: DXGI_FORMAT) -> bool {
    f == DXGI_FORMAT_D32_FLOAT_S8X24_UINT || f == DXGI_FORMAT_R32G8X24_TYPELESS || f == DXGI_FORMAT_D32_FLOAT || f == DXGI_FORMAT_R32_TYPELESS
}

unsafe extern "C" fn create_dsv_detour(this: *mut c_void, res: *mut c_void, desc: *const D3D12_DEPTH_STENCIL_VIEW_DESC, dest: usize) {
    if let Some(h) = CREATE_HOOK.get() {
        unsafe { h.call(this, res, desc, dest) };
    }
    let _ = std::panic::catch_unwind(|| {
        if res.is_null() {
            return;
        }
        let Some(r) = (unsafe { ID3D12Resource::from_raw_borrowed(&res) }) else { return };
        let d = unsafe { r.GetDesc() };
        let fmt = if desc.is_null() { d.Format } else { unsafe { (*desc).Format } };
        if d.Width >= 1280 {
            if let Ok(mut b) = BIG_MADE.lock() {
                if b.len() < 16 {
                    b.push((dest, d.Width as u32, d.Height, fmt.0));
                }
            }
        }
        if let Ok(mut k) = VIEW_KINDS.lock() {
            let kind = (d.Width as u32, d.Height, fmt.0, d.Format.0);
            if k.len() < 40 && !k.contains(&kind) {
                k.push(kind);
                log(&format!("DEPTH: game made a depth view {}x{} (view format {}, texture format {}, samples {}, mips {}, array {})", kind.0, kind.1, kind.2, kind.3, d.SampleDesc.Count, d.MipLevels, d.DepthOrArraySize));
            }
        }
        if let Ok(mut v) = VIEWS.lock() {
            let map = v.get_or_insert_with(HashMap::new);
            if map.len() > 4096 {
                // Keep the screen-sized views (the scene depth is made once, at start).
                map.retain(|_, i| i.w >= 1280);
                if map.len() > 4096 {
                    map.clear();
                }
            }
            map.insert(dest, DsvInfo { res: res as usize, w: d.Width as u32, h: d.Height, fmt: fmt.0 });
        }
    });
}

/// Diagnostics: the clears of the copied (locked) texture over a few frames: (frame, flags, value,
/// rects, descriptor), logged once after the first copy (which clear holds the main scene?).
static LOCKED_CLEARS: Mutex<Vec<(u32, i32, f32, u32, usize, u32)>> = Mutex::new(Vec::new());
static LOCKED_CLEARS_DONE: AtomicBool = AtomicBool::new(false);
static CLEAR_SEQ: AtomicU32 = AtomicU32::new(0);

fn note_locked_clear(dsv: usize, flags: i32, depth: f32, n: u32) {
    if LOCKED_CLEARS_DONE.load(Ordering::Relaxed) || LOGGED_FIRST.load(Ordering::Relaxed) == false {
        return;
    }
    let Some(ptr) = LOCKED.try_lock().ok().and_then(|l| *l).map(|(p, _)| p) else { return };
    let res = VIEWS.try_lock().ok().and_then(|v| v.as_ref().and_then(|m| m.get(&dsv).map(|i| i.res)));
    if res != Some(ptr) {
        return;
    }
    let frame = FRAME.load(Ordering::Relaxed);
    let seq = CLEAR_SEQ.fetch_add(1, Ordering::Relaxed);
    let Ok(mut v) = LOCKED_CLEARS.try_lock() else { return };
    v.push((frame, flags, depth, n, dsv, seq));
    if v.len() >= 16 {
        LOCKED_CLEARS_DONE.store(true, Ordering::Relaxed);
        let list = v.iter().map(|(f, fl, d, n, h, q)| format!("[frame {f} #{q} flags {fl} value {d} rects {n} dsv {h:#x}]")).collect::<Vec<_>>().join(" ");
        log(&format!("DEPTH: clears of the copied depth texture: {list}"));
    }
}

/// A render pass starting: one that clears a depth buffer is that buffer's clear for the frame (the
/// game's scene depth is cleared this way, not with ClearDepthStencilView: 2026-11-10, the only
/// screen-sized depth cleared that way was a scratch buffer cleared to 1.0, empty when copied).
unsafe extern "C" fn begin_render_pass_detour(this: *mut c_void, n: u32, rts: *const c_void, ds: *const D3D12_RENDER_PASS_DEPTH_STENCIL_DESC, flags: i32) {
    if ENABLED.load(Ordering::Relaxed) && !ds.is_null() {
        let _ = std::panic::catch_unwind(|| unsafe {
            let d = &*ds;
            let access = d.DepthBeginningAccess.Type;
            let dsv = d.cpuDescriptor.ptr;
            let clears = access == D3D12_RENDER_PASS_BEGINNING_ACCESS_TYPE_CLEAR;
            let value = if clears { d.DepthBeginningAccess.Anonymous.Clear.ClearValue.Anonymous.DepthStencil.Depth } else { -1.0 };
            if RP_LOGGED.load(Ordering::Relaxed) < 24 {
                let info = VIEWS.try_lock().ok().and_then(|v| v.as_ref().and_then(|m| m.get(&dsv).copied()));
                if info.is_some_and(|i| i.w >= 640) {
                    RP_LOGGED.fetch_add(1, Ordering::Relaxed);
                    let i = info.unwrap();
                    log(&format!(
                        "DEPTH: render pass with depth {}x{} (view format {}): beginning access {}, clear value {value}",
                        i.w, i.h, i.fmt, access.0
                    ));
                }
            }
            if clears {
                CLEARS.fetch_add(1, Ordering::Relaxed);
                maybe_copy(this, dsv, value);
            }
        });
    }
    if let Some(h) = RENDER_PASS_HOOK.get() {
        unsafe { h.call(this, n, rts, ds, flags) };
    }
}

unsafe extern "C" fn clear_dsv_detour(this: *mut c_void, dsv: usize, flags: i32, depth: f32, stencil: u8, n: u32, rects: *const c_void) {
    if ENABLED.load(Ordering::Relaxed) && flags & D3D12_CLEAR_FLAG_DEPTH.0 != 0 {
        CLEARS.fetch_add(1, Ordering::Relaxed);
        note_locked_clear(dsv, flags, depth, n);
        let _ = std::panic::catch_unwind(|| unsafe { maybe_copy(this, dsv, depth) });
    }
    if let Some(h) = CLEAR_HOOK.get() {
        unsafe { h.call(this, dsv, flags, depth, stencil, n, rects) };
    }
}

/// First clear this frame of a depth texture the size of the back buffer: copy it first.
unsafe fn maybe_copy(this: *mut c_void, dsv: usize, clear_value: f32) {
    let frame = FRAME.load(Ordering::Relaxed);
    // (Later clears this frame are still looked at while the clears are being counted.)
    if COPIED_FRAME.load(Ordering::Relaxed) == frame && SCREEN_CLEARS_FROM.load(Ordering::Relaxed) == u32::MAX - 1 {
        return;
    }
    let bb = BB_SIZE.load(Ordering::Relaxed);
    let (bw, bh) = ((bb >> 32) as u32, bb as u32);
    if bw == 0 {
        miss("no back buffer size yet", 0, 0, 0);
        return;
    }
    // The game is clearing this view right now, so the texture behind it is alive: take a
    // reference just for the copy.
    let raw = {
        let Ok(v) = VIEWS.try_lock() else { return };
        match v.as_ref().and_then(|m| m.get(&dsv)) {
            Some(i) if !is_depth32(DXGI_FORMAT(i.fmt)) => {
                miss("non-32-bit depth view", i.w, i.h, i.fmt);
                return;
            }
            // The screen's size, or smaller with the screen's shape: the game may render the scene
            // below the screen's resolution and upscale it (2026-11-10: 1280x720 under 1920x1080;
            // the only 1080p depth was a scratch buffer, so the beam had nothing to light).
            Some(i) if (i.w == bw && i.h == bh) || (i.w * 2 >= bw && i.h > 0 && ((i.w as f32 / i.h as f32) - (bw as f32 / bh.max(1) as f32)).abs() < 0.02) => {
                i.res as *mut c_void
            }
            Some(i) => {
                miss("other size", i.w, i.h, 0);
                return;
            }
            None => {
                miss("view not seen made", 0, 0, 0);
                if let Ok(mut u) = UNKNOWN_SEEN.try_lock() {
                    if u.len() < 6 && !u.contains(&dsv) {
                        u.push(dsv);
                    }
                }
                return;
            }
        }
    };
    let Some(src) = (unsafe { ID3D12Resource::from_raw_borrowed(&raw) }).cloned() else { return };
    let sd = unsafe { src.GetDesc() };
    // The scene depth is reversed (cleared to 0, near = 1); a buffer cleared to 1.0 is another pass's.
    if clear_value != 0.0 {
        miss("cleared to 1 (not the reversed scene depth)", sd.Width as u32, sd.Height, sd.Format.0);
        return;
    }
    note_screen_clear(src.as_raw() as usize, sd.Format.0, frame);
    if !is_scene_depth(sd.Format) || sd.SampleDesc.Count != 1 || sd.MipLevels > 1 || sd.DepthOrArraySize != 1 {
        miss("other format/samples/mips/array", sd.Width as u32, sd.Height, sd.Format.0);
        return;
    }
    // Stay on one texture; move to another only if ours hasn't been cleared for a while.
    let ptr = src.as_raw() as usize;
    {
        let Ok(mut l) = LOCKED.try_lock() else { return };
        match *l {
            Some((p, seen)) if p != ptr && frame.wrapping_sub(seen) < 120 => {
                miss("second buffer of the same kind", sd.Width as u32, sd.Height, sd.Format.0);
                return;
            }
            _ => *l = Some((ptr, frame)),
        }
    }
    if COPIED_FRAME.swap(frame, Ordering::Relaxed) == frame {
        return;
    }
    let Some(cl) = (unsafe { ID3D12GraphicsCommandList::from_raw_borrowed(&this) }) else { return };
    let Ok(mut guard) = COPY.try_lock() else { return };
    let desc = unsafe { src.GetDesc() };
    let fmt = copy_format(desc.Format);
    let stale = guard.as_ref().map_or(true, |c| c.w != desc.Width as u32 || c.h != desc.Height || c.format != fmt);
    if stale {
        let mut dev: Option<ID3D12Device> = None;
        if unsafe { cl.GetDevice(&mut dev) }.is_err() {
            return;
        }
        let Some(device) = dev else { return };
        let mut cd = desc;
        cd.Format = fmt;
        cd.Flags &= !D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE;
        let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let made: Result<ID3D12Resource, _> =
            try_out_ptr(|v| unsafe { device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &cd, D3D12_RESOURCE_STATE_COPY_DEST, None, v) });
        match made {
            Ok(res) => {
                let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
                log(&format!("DEPTH: copying the scene depth ({}x{}, format {}, copy format {})", desc.Width, desc.Height, desc.Format.0, fmt.0));
                // The old copy may still be in use on the GPU: keep it a few frames.
                if let Some(old) = guard.take() {
                    if let Ok(mut r) = RETIRED.lock() {
                        r.push((old.res, frame));
                    }
                }
                *guard = Some(Copy { res, w: desc.Width as u32, h: desc.Height, format: fmt, generation });
            }
            Err(e) => {
                log(&format!("DEPTH: could not create the depth copy ({e}); turning depth off"));
                ENABLED.store(false, Ordering::Relaxed);
                return;
            }
        }
    }
    let Some(copy) = guard.as_ref() else { return };
    unsafe {
        let b = [create_barrier(&src, D3D12_RESOURCE_STATE_DEPTH_WRITE, D3D12_RESOURCE_STATE_COPY_SOURCE)];
        cl.ResourceBarrier(&b);
        b.into_iter().for_each(drop_barrier);
        cl.CopyResource(&copy.res, &src);
        let b = [create_barrier(&src, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_DEPTH_WRITE)];
        cl.ResourceBarrier(&b);
        b.into_iter().for_each(drop_barrier);
    }
    LAST_COPY.store(frame, Ordering::Relaxed);
    if !LOGGED_FIRST.swap(true, Ordering::Relaxed) {
        log("DEPTH: first scene depth copy recorded");
    }
}

static LAST_COPY: AtomicU32 = AtomicU32::new(u32::MAX);

/// Diagnostics: the screen-sized depth textures cleared over 600 frames, (texture, format, clears),
/// logged once (which one is the scene's, and whether the game alternates two).
static SCREEN_CLEARS: Mutex<Vec<(usize, i32, u32)>> = Mutex::new(Vec::new());
static SCREEN_CLEARS_FROM: AtomicU32 = AtomicU32::new(u32::MAX);

fn note_screen_clear(ptr: usize, fmt: i32, frame: u32) {
    let from = SCREEN_CLEARS_FROM.load(Ordering::Relaxed);
    if from == u32::MAX - 1 {
        return;
    }
    if from == u32::MAX {
        SCREEN_CLEARS_FROM.store(frame, Ordering::Relaxed);
    }
    let Ok(mut v) = SCREEN_CLEARS.try_lock() else { return };
    if from != u32::MAX && frame.wrapping_sub(from) >= 600 {
        SCREEN_CLEARS_FROM.store(u32::MAX - 1, Ordering::Relaxed);
        let locked = LOCKED.try_lock().ok().and_then(|l| *l).map_or(0, |(p, _)| p);
        let list = v.iter().map(|(p, f, n)| format!("{p:#x} fmt {f}: {n}{}", if *p == locked { " (copied)" } else { "" })).collect::<Vec<_>>().join("; ");
        log(&format!("DEPTH: screen-sized depth clears over 600 frames: {list}"));
        return;
    }
    if let Some(e) = v.iter_mut().find(|e| e.0 == ptr) {
        e.2 += 1;
    } else if v.len() < 8 {
        v.push((ptr, fmt, 1));
    }
}

/// Called by the viewmodel pass once per frame with the back buffer size.
pub fn new_frame(w: u32, h: u32) {
    BB_SIZE.store(((w as u64) << 32) | h as u64, Ordering::Relaxed);
    let frame = FRAME.fetch_add(1, Ordering::Relaxed) + 1;
    report_misses(frame);
    if let Ok(mut r) = RETIRED.try_lock() {
        r.retain(|(_, at)| frame.wrapping_sub(*at) < 16);
    }
}

/// The game's depth was copied within the last second or so (the flashlight's beam can draw).
pub fn live() -> bool {
    let last = LAST_COPY.load(Ordering::Relaxed);
    last != u32::MAX && FRAME.load(Ordering::Relaxed).wrapping_sub(last) < 90
}

/// The depth copy if it was refreshed within the last few frames.
pub fn fresh_copy() -> Option<(ID3D12Resource, DXGI_FORMAT, u32, u32, u32)> {
    let frame = FRAME.load(Ordering::Relaxed);
    let last = LAST_COPY.load(Ordering::Relaxed);
    if last == u32::MAX || frame.wrapping_sub(last) > 3 {
        return None;
    }
    let g = COPY.try_lock().ok()?;
    let c = g.as_ref()?;
    Some((c.res.clone(), c.format, c.generation, c.w, c.h))
}

/// Offline tests: a stand-in for the game's depth.
#[cfg(test)]
pub fn set_test_copy(res: ID3D12Resource, format: DXGI_FORMAT, w: u32, h: u32) {
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    *COPY.lock().unwrap() = Some(Copy { res, w, h, format, generation });
    LAST_COPY.store(FRAME.load(Ordering::Relaxed), Ordering::Relaxed);
}

/// The shader-view format for reading the copy's depth.
pub fn srv_format(f: DXGI_FORMAT) -> DXGI_FORMAT {
    if f == DXGI_FORMAT_R32G8X24_TYPELESS || f == DXGI_FORMAT_D32_FLOAT_S8X24_UINT {
        DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS
    } else {
        DXGI_FORMAT_R32_FLOAT
    }
}
