//! A Halo main menu behind the HALO RING title (user, 2026-11-13: "everytime the games open you get a
//! random main menu playing in the back of the halo ring title screen").
//!
//! The Master Chief Collection keeps each game's main menu background as a ten-second looping Bink
//! video: MCC\Content\Movies\FMS_h1_bg, _h2_bg, _h3_bg, _h3odst_bg, _hr_bg, _h4_bg (Bink 1, 2560 x
//! 1280, no sound). Setup lists the player's own files in menus.txt ("key<TAB>path" per line); each
//! launch picks one at random and plays it, decoded by the game's own Bink library (bink2w64.dll,
//! which Elden Ring loads for its movies and which plays Bink 1 files too), on a thread of its own.
//!
//! Drawn in the D3D12 pass before the mod's models (viewmodel.rs), after the game drew its title: the
//! game's picture is already there, so the video goes in with a screen blend (result = title + video
//! x (1 - title)): it fills the dark background and the HALO RING logo and the menu stay on top. It
//! plays while the game has no world (the title and its menus, as the menu music) and fades out when
//! the world loads; its GPU memory is freed then.
//!
//! Settings (halomod_title.txt): menu=random (default), h1, h2, h3, odst, reach, h4 (always that
//! one) or off.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eldenring::cs::WorldChrMan;
use fromsoftware_shared::FromStatic;
use hudhook::dx12_pass::Dx12PassContext;
use hudhook::util::{create_barrier, drop_barrier, try_out_err_blob, try_out_ptr};
use hudhook::windows::core::s;
use hudhook::windows::Win32::Graphics::Direct3D::*;
use hudhook::windows::Win32::Graphics::Direct3D12::*;
use hudhook::windows::Win32::Graphics::Dxgi::Common::*;

use crate::log;

const FADE_IN_SECS: f32 = 1.5;
const FADE_OUT_SECS: f32 = 1.0;
/// Bink's 32-bit surface (B, G, R, X bytes) and "copy every pixel".
const BINKSURFACE32: u32 = 3;
const BINKCOPYALL: u32 = 0x8000_0000;

#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn GetModuleHandleA(name: *const u8) -> *mut c_void;
    fn LoadLibraryA(name: *const u8) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
}

type BinkOpen = unsafe extern "C" fn(*const u8, u32) -> *mut c_void;
type BinkHandle = unsafe extern "C" fn(*mut c_void) -> i32;
type BinkVoid = unsafe extern "C" fn(*mut c_void);
type BinkCopy = unsafe extern "C" fn(*mut c_void, *mut c_void, i32, u32, u32, u32, u32) -> i32;
type BinkGoto = unsafe extern "C" fn(*mut c_void, u32, i32);
type BinkError = unsafe extern "C" fn() -> *const u8;

struct Bink {
    open: BinkOpen,
    do_frame: BinkHandle,
    wait: BinkHandle,
    next: BinkVoid,
    close: BinkVoid,
    copy: BinkCopy,
    goto: BinkGoto,
    error: BinkError,
}

/// The game's Bink library's functions.
fn bink() -> Option<Bink> {
    unsafe {
        let mut m = GetModuleHandleA(b"bink2w64.dll\0".as_ptr());
        if m.is_null() {
            m = LoadLibraryA(b"bink2w64.dll\0".as_ptr());
        }
        if m.is_null() {
            return None;
        }
        let f = |n: &[u8]| {
            let p = GetProcAddress(m, n.as_ptr());
            (!p.is_null()).then_some(p)
        };
        Some(Bink {
            open: std::mem::transmute::<*mut c_void, BinkOpen>(f(b"BinkOpen\0")?),
            do_frame: std::mem::transmute::<*mut c_void, BinkHandle>(f(b"BinkDoFrame\0")?),
            wait: std::mem::transmute::<*mut c_void, BinkHandle>(f(b"BinkWait\0")?),
            next: std::mem::transmute::<*mut c_void, BinkVoid>(f(b"BinkNextFrame\0")?),
            close: std::mem::transmute::<*mut c_void, BinkVoid>(f(b"BinkClose\0")?),
            copy: std::mem::transmute::<*mut c_void, BinkCopy>(f(b"BinkCopyToBuffer\0")?),
            goto: std::mem::transmute::<*mut c_void, BinkGoto>(f(b"BinkGoto\0")?),
            error: std::mem::transmute::<*mut c_void, BinkError>(f(b"BinkGetError\0")?),
        })
    }
}

/// The playing video: its size and the newest decoded frame (B, G, R, X rows), numbered.
struct Video {
    w: u32,
    h: u32,
    frame: Mutex<(u64, Vec<u8>)>,
    /// The world loaded: the decoder stops, the picture fades out.
    done: AtomicBool,
}

static VIDEO: Mutex<Option<Arc<Video>>> = Mutex::new(None);
/// The game whose menu plays behind the title now ("h1", "h2", "h3", "odst", "reach", "h4"): its
/// music goes with it (menumusic.rs).
static CURRENT: Mutex<Option<String>> = Mutex::new(None);

pub fn current() -> Option<String> {
    CURRENT.lock().ok().and_then(|c| c.clone())
}
/// When the first frame was drawn, and when the fade-out began.
static SHOWN_AT: Mutex<Option<Instant>> = Mutex::new(None);
static FADE_FROM: Mutex<Option<Instant>> = Mutex::new(None);
static FRAMES_DRAWN: AtomicU64 = AtomicU64::new(0);

fn choice() -> String {
    let text = std::fs::read_to_string(crate::paths::settings("title")).unwrap_or_default();
    text.lines()
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.trim() == "menu")
        .map(|(_, v)| v.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "random".to_string())
}

/// Picks this launch's menu and starts decoding it (call once, early: the title shows at once).
pub fn start() {
    let want = choice();
    if want == "off" {
        log("TITLE: menu video off (halomod_title.txt menu=off)");
        return;
    }
    let list = std::fs::read_to_string(crate::paths::data("menus.txt")).unwrap_or_default();
    // Setup writes it with PowerShell's UTF-8 (a byte-order mark first).
    let menus: Vec<(String, String)> = list
        .trim_start_matches('\u{feff}')
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(k, p)| (k.trim().to_string(), p.trim().to_string()))
        .filter(|(_, p)| std::path::Path::new(p).is_file())
        .collect();
    if menus.is_empty() {
        log("TITLE: no Halo menu videos listed (menus.txt; run the setup again)");
        return;
    }
    let _ = std::thread::Builder::new().name("halomod-titlevideo".into()).spawn(move || loop {
        let pick = choose(&menus, &want);
        if let Ok(mut c) = CURRENT.lock() {
            *c = Some(pick.0.clone());
        }
        if !decode(pick.0, pick.1) {
            return;
        }
        // Back at the title after quitting (the pause menu's Quit, or the game's own): another menu.
        while unsafe { WorldChrMan::instance() }.is_ok() {
            std::thread::sleep(Duration::from_millis(500));
        }
        log("TITLE: back at the title: another Halo menu");
    });
}

fn choose(menus: &[(String, String)], want: &str) -> (String, String) {
    if want == "random" {
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
        // A splitmix step so launches a second apart differ.
        let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        menus[(z % menus.len() as u64) as usize].clone()
    } else {
        match menus.iter().find(|(k, _)| *k == want) {
            Some(m) => m.clone(),
            None => {
                log(&format!("TITLE: no menu video \"{want}\" in menus.txt; a random one"));
                menus[0].clone()
            }
        }
    }
}

/// Plays one menu video until the world loads (true), or fails (false).
fn decode(key: String, path: String) -> bool {
    let Some(b) = bink() else {
        log("TITLE: the game's Bink library (bink2w64.dll) isn't there; no menu video");
        return false;
    };
    let mut cpath = path.clone().into_bytes();
    cpath.push(0);
    let h = unsafe { (b.open)(cpath.as_ptr(), 0) };
    if h.is_null() {
        let e = unsafe { std::ffi::CStr::from_ptr((b.error)() as *const _) }.to_string_lossy().into_owned();
        log(&format!("TITLE: Bink could not open {path}: {e}"));
        return false;
    }
    // BINK: Width, Height, Frames, FrameNum (u32 each at the start).
    let rd = |o: usize| unsafe { std::ptr::read_unaligned((h as *const u8).add(o) as *const u32) };
    let (w, ht, frames) = (rd(0), rd(4), rd(8));
    if w == 0 || ht == 0 || w > 8192 || ht > 8192 {
        log(&format!("TITLE: {path}: odd size {w} x {ht}"));
        unsafe { (b.close)(h) };
        return false;
    }
    log(&format!("TITLE: Halo menu \"{key}\": {} ({w} x {ht}, {frames} frames)", path.rsplit('\\').next().unwrap_or(&path)));
    let video = Arc::new(Video { w, h: ht, frame: Mutex::new((0, Vec::new())), done: AtomicBool::new(false) });
    for t in [&SHOWN_AT, &FADE_FROM] {
        if let Ok(mut t) = t.lock() {
            *t = None;
        }
    }
    if let Ok(mut v) = VIDEO.lock() {
        *v = Some(video.clone());
    }
    let mut buf = vec![0u8; (w * ht * 4) as usize];
    let mut decoded = 0u64;
    loop {
        if unsafe { WorldChrMan::instance() }.is_ok() {
            video.done.store(true, Ordering::Relaxed);
            log(&format!("TITLE: world loaded: menu video stops ({decoded} frames decoded)"));
            break;
        }
        if unsafe { (b.wait)(h) } != 0 {
            std::thread::sleep(Duration::from_millis(2));
            continue;
        }
        unsafe {
            (b.do_frame)(h);
            (b.copy)(h, buf.as_mut_ptr() as *mut c_void, (w * 4) as i32, ht, 0, 0, BINKSURFACE32 | BINKCOPYALL);
        }
        decoded += 1;
        if let Ok(mut f) = video.frame.lock() {
            f.0 = decoded;
            std::mem::swap(&mut f.1, &mut buf);
            if buf.len() != (w * ht * 4) as usize {
                buf = vec![0u8; (w * ht * 4) as usize];
            }
        }
        if rd(12) >= frames {
            unsafe { (b.goto)(h, 1, 0) };
        } else {
            unsafe { (b.next)(h) };
        }
    }
    unsafe { (b.close)(h) };
    true
}

// ---------------------------------------------------------------------------- drawing

struct Gpu {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    heap: ID3D12DescriptorHeap,
    tex: ID3D12Resource,
    /// One upload buffer per frame slot, persistently mapped.
    uploads: Vec<(ID3D12Resource, *mut u8)>,
    pitch: u32,
    w: u32,
    h: u32,
    rtv_format: DXGI_FORMAT,
    shown: u64,
}

// The render thread is the only user; the raw pointers are persistently mapped upload buffers.
unsafe impl Send for Gpu {}

static GPU: Mutex<Option<Gpu>> = Mutex::new(None);
static FAILED: AtomicBool = AtomicBool::new(false);

const SHADER: &str = r#"
cbuffer C : register(b0) { float fade; float u0; float u1; float pad; };
Texture2D tex : register(t0);
SamplerState samp : register(s0);
struct V { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
V vs_main(uint id : SV_VertexID)
{
    V o;
    float2 p = float2((id << 1) & 2, id & 2);
    o.pos = float4(p * float2(2, -2) + float2(-1, 1), 0, 1);
    o.uv = float2(lerp(u0, u1, p.x), p.y);
    return o;
}
float4 ps_main(V i) : SV_Target
{
    return float4(tex.Sample(samp, i.uv).rgb * fade, 0);
}
"#;

unsafe fn create_gpu(ctx: &Dx12PassContext, w: u32, h: u32) -> Result<Gpu, String> {
    let device = ctx.device;
    let range = D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        NumDescriptors: 1,
        BaseShaderRegister: 0,
        RegisterSpace: 0,
        OffsetInDescriptorsFromTableStart: 0,
    };
    let params = [
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER_0 { Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 0, Num32BitValues: 4 } },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 { DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: &range } },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
        },
    ];
    let sampler = D3D12_STATIC_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        MipLODBias: 0.0,
        MaxAnisotropy: 1,
        ComparisonFunc: D3D12_COMPARISON_FUNC_ALWAYS,
        BorderColor: D3D12_STATIC_BORDER_COLOR_TRANSPARENT_BLACK,
        MinLOD: 0.0,
        MaxLOD: D3D12_FLOAT32_MAX,
        ShaderRegister: 0,
        RegisterSpace: 0,
        ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
    };
    let desc = D3D12_ROOT_SIGNATURE_DESC { NumParameters: 2, pParameters: params.as_ptr(), NumStaticSamplers: 1, pStaticSamplers: &sampler, Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE };
    let blob: ID3DBlob = try_out_err_blob(|v, err| unsafe { D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1_0, v, Some(err)) })
        .map_err(|(e, _)| format!("root signature: {e}"))?;
    let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize())) }
        .map_err(|e| format!("CreateRootSignature: {e}"))?;
    let vs = unsafe { crate::viewmodel::compile(SHADER, s!("vs_main"), s!("vs_5_0"))? };
    let ps = unsafe { crate::viewmodel::compile(SHADER, s!("ps_main"), s!("ps_5_0"))? };
    // Screen blend: the game's picture plus the video where the picture is dark.
    let rt = D3D12_RENDER_TARGET_BLEND_DESC {
        BlendEnable: true.into(),
        LogicOpEnable: false.into(),
        SrcBlend: D3D12_BLEND_INV_DEST_COLOR,
        DestBlend: D3D12_BLEND_ONE,
        BlendOp: D3D12_BLEND_OP_ADD,
        SrcBlendAlpha: D3D12_BLEND_ZERO,
        DestBlendAlpha: D3D12_BLEND_ONE,
        BlendOpAlpha: D3D12_BLEND_OP_ADD,
        LogicOp: D3D12_LOGIC_OP_NOOP,
        RenderTargetWriteMask: (D3D12_COLOR_WRITE_ENABLE_RED.0 | D3D12_COLOR_WRITE_ENABLE_GREEN.0 | D3D12_COLOR_WRITE_ENABLE_BLUE.0) as u8,
    };
    let mut rtv_formats = [DXGI_FORMAT_UNKNOWN; 8];
    rtv_formats[0] = ctx.rtv_format;
    let pdesc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root.clone())),
        VS: D3D12_SHADER_BYTECODE { pShaderBytecode: unsafe { vs.GetBufferPointer() }, BytecodeLength: unsafe { vs.GetBufferSize() } },
        PS: D3D12_SHADER_BYTECODE { pShaderBytecode: unsafe { ps.GetBufferPointer() }, BytecodeLength: unsafe { ps.GetBufferSize() } },
        BlendState: D3D12_BLEND_DESC { AlphaToCoverageEnable: false.into(), IndependentBlendEnable: false.into(), RenderTarget: [rt; 8] },
        SampleMask: u32::MAX,
        RasterizerState: D3D12_RASTERIZER_DESC { FillMode: D3D12_FILL_MODE_SOLID, CullMode: D3D12_CULL_MODE_NONE, DepthClipEnable: true.into(), ..Default::default() },
        DepthStencilState: D3D12_DEPTH_STENCIL_DESC { DepthEnable: false.into(), StencilEnable: false.into(), ..Default::default() },
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        NumRenderTargets: 1,
        RTVFormats: rtv_formats,
        DSVFormat: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    };
    let pso = unsafe { device.CreateGraphicsPipelineState(&pdesc) }.map_err(|e| format!("CreateGraphicsPipelineState: {e}"));
    let _ = ManuallyDrop::into_inner(pdesc.pRootSignature);
    let pso = pso?;
    let heap: ID3D12DescriptorHeap = unsafe {
        device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: 1,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        })
    }
    .map_err(|e| format!("descriptor heap: {e}"))?;
    // An sRGB back buffer gets an sRGB view (the video is gamma-encoded).
    let srgb = ctx.rtv_format == DXGI_FORMAT_R8G8B8A8_UNORM_SRGB || ctx.rtv_format == DXGI_FORMAT_B8G8R8A8_UNORM_SRGB;
    let tex_desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Alignment: 0,
        Width: w as u64,
        Height: h,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_B8G8R8A8_TYPELESS,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_NONE,
    };
    let tex: ID3D12Resource = try_out_ptr(|v| unsafe {
        device.CreateCommittedResource(&crate::viewmodel::heap_props(D3D12_HEAP_TYPE_DEFAULT), D3D12_HEAP_FLAG_NONE, &tex_desc, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, None, v)
    })
    .map_err(|e| format!("video texture: {e}"))?;
    let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: if srgb { DXGI_FORMAT_B8G8R8A8_UNORM_SRGB } else { DXGI_FORMAT_B8G8R8A8_UNORM },
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, PlaneSlice: 0, ResourceMinLODClamp: 0.0 } },
    };
    unsafe { device.CreateShaderResourceView(&tex, Some(&srv), heap.GetCPUDescriptorHandleForHeapStart()) };
    let pitch = (w * 4).div_ceil(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT) * D3D12_TEXTURE_DATA_PITCH_ALIGNMENT;
    let mut uploads = Vec::new();
    for _ in 0..ctx.frame_count.max(1) {
        let res: ID3D12Resource = try_out_ptr(|v| unsafe {
            device.CreateCommittedResource(
                &crate::viewmodel::heap_props(D3D12_HEAP_TYPE_UPLOAD),
                D3D12_HEAP_FLAG_NONE,
                &crate::viewmodel::buffer_desc((pitch * h) as u64),
                D3D12_RESOURCE_STATE_GENERIC_READ,
                None,
                v,
            )
        })
        .map_err(|e| format!("upload buffer: {e}"))?;
        let mut p = std::ptr::null_mut();
        unsafe { res.Map(0, None, Some(&mut p)) }.map_err(|e| format!("map: {e}"))?;
        uploads.push((res, p as *mut u8));
    }
    Ok(Gpu { root, pso, heap, tex, uploads, pitch, w, h, rtv_format: ctx.rtv_format, shown: 0 })
}

/// The video's opacity now: fading in from its first frame, out once the world loaded. None: done.
fn fade(video: &Video) -> Option<f32> {
    let now = Instant::now();
    let shown = *SHOWN_AT.lock().ok()?.get_or_insert(now);
    let fin = (now.duration_since(shown).as_secs_f32() / FADE_IN_SECS).min(1.0);
    if !video.done.load(Ordering::Relaxed) {
        return Some(fin);
    }
    let from = *FADE_FROM.lock().ok()?.get_or_insert(now);
    let left = 1.0 - now.duration_since(from).as_secs_f32() / FADE_OUT_SECS;
    (left > 0.0).then_some(fin * left)
}

/// The D3D12 pass (render thread, before the models).
pub fn pass(ctx: &Dx12PassContext) {
    // Not over Elden Ring's character creation: its "Starting game with this character" is the
    // player's to read (newgame.rs; the video lay over it, half see-through).
    // (Diagnostics for the video going black for a second at the title, user 2026-11-24: each time it
    // is hidden or rebuilt, with the seconds since it first showed.)
    static HIDDEN: AtomicBool = AtomicBool::new(false);
    let since = || SHOWN_AT.lock().ok().and_then(|s| *s).map_or(0.0, |s| s.elapsed().as_secs_f32());
    let hide = crate::newgame::creation_up();
    if hide != HIDDEN.swap(hide, Ordering::Relaxed) && VIDEO.lock().is_ok_and(|v| v.is_some()) {
        log(&format!("TITLE: menu video {} at {:.1} s (character creation check)", if hide { "hidden" } else { "shown again" }, since()));
    }
    if hide {
        return;
    }
    let Some(video) = VIDEO.lock().ok().and_then(|v| v.clone()) else { return };
    let Some(alpha) = fade(&video) else {
        // Faded out: free the video and its GPU memory.
        if let Ok(mut v) = VIDEO.lock() {
            *v = None;
        }
        if let Ok(mut g) = GPU.lock() {
            if g.take().is_some() {
                log(&format!("TITLE: menu video gone ({} frames drawn)", FRAMES_DRAWN.load(Ordering::Relaxed)));
            }
        }
        return;
    };
    if FAILED.load(Ordering::Relaxed) {
        return;
    }
    let Ok(mut guard) = GPU.lock() else { return };
    if guard.as_ref().is_some_and(|g| g.rtv_format != ctx.rtv_format || g.w != video.w || g.h != video.h) {
        log(&format!("TITLE: menu video rebuilt at {:.1} s (back buffer format {:?} -> {:?})", since(), guard.as_ref().map(|g| g.rtv_format), ctx.rtv_format));
        *guard = None;
    }
    if guard.is_none() {
        match unsafe { create_gpu(ctx, video.w, video.h) } {
            Ok(g) => *guard = Some(g),
            Err(e) => {
                log(&format!("TITLE: menu video GPU setup failed ({e}); no video"));
                FAILED.store(true, Ordering::Relaxed);
                return;
            }
        }
    }
    let Some(g) = guard.as_mut() else { return };
    let cl = ctx.command_list;
    // A new frame: into this slot's upload buffer, then into the texture.
    let mut fresh = false;
    if let Ok(f) = video.frame.try_lock() {
        if f.0 != g.shown && f.1.len() == (g.w * g.h * 4) as usize {
            let (_, dst) = &g.uploads[ctx.frame_index % g.uploads.len()];
            let row = (g.w * 4) as usize;
            for y in 0..g.h as usize {
                unsafe { std::ptr::copy_nonoverlapping(f.1.as_ptr().add(y * row), dst.add(y * g.pitch as usize), row) };
            }
            g.shown = f.0;
            fresh = true;
        }
    }
    if g.shown == 0 {
        // Nothing decoded yet (and the fade waits for it).
        if let Ok(mut s) = SHOWN_AT.lock() {
            *s = None;
        }
        return;
    }
    // The decoder falling behind (the same frame for over half a second).
    {
        static LAST: Mutex<Option<(u64, Instant, bool)>> = Mutex::new(None);
        if let Ok(mut l) = LAST.try_lock() {
            match l.as_mut() {
                Some((n, at, warned)) if *n == g.shown => {
                    if !*warned && !video.done.load(Ordering::Relaxed) && at.elapsed().as_secs_f32() > 0.5 {
                        *warned = true;
                        log(&format!("TITLE: menu video stalled on frame {n} at {:.1} s", since()));
                    }
                }
                _ => *l = Some((g.shown, Instant::now(), false)),
            }
        }
    }
    unsafe {
        if fresh {
            let (src_res, _) = &g.uploads[ctx.frame_index % g.uploads.len()];
            let b = [create_barrier(&g.tex, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_COPY_DEST)];
            cl.ResourceBarrier(&b);
            b.into_iter().for_each(drop_barrier);
            let dst = D3D12_TEXTURE_COPY_LOCATION {
                pResource: ManuallyDrop::new(Some(g.tex.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let src = D3D12_TEXTURE_COPY_LOCATION {
                pResource: ManuallyDrop::new(Some(src_res.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_B8G8R8A8_UNORM, Width: g.w, Height: g.h, Depth: 1, RowPitch: g.pitch },
                    },
                },
            };
            cl.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
            let _ = ManuallyDrop::into_inner(dst.pResource);
            let _ = ManuallyDrop::into_inner(src.pResource);
            let b = [create_barrier(&g.tex, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE)];
            cl.ResourceBarrier(&b);
            b.into_iter().for_each(drop_barrier);
        }
        // Filling the screen, cropped at the sides (the videos are 2:1).
        let screen = ctx.width as f32 / ctx.height.max(1) as f32;
        let film = g.w as f32 / g.h as f32;
        let span = (screen / film).min(1.0);
        let consts = [alpha, 0.5 - span * 0.5, 0.5 + span * 0.5, 0.0];
        cl.OMSetRenderTargets(1, Some(&ctx.rtv), false, None);
        cl.RSSetViewports(&[D3D12_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: ctx.width as f32, Height: ctx.height as f32, MinDepth: 0.0, MaxDepth: 1.0 }]);
        cl.RSSetScissorRects(&[hudhook::windows::Win32::Foundation::RECT { left: 0, top: 0, right: ctx.width as i32, bottom: ctx.height as i32 }]);
        cl.SetGraphicsRootSignature(&g.root);
        cl.SetPipelineState(&g.pso);
        cl.SetDescriptorHeaps(&[Some(g.heap.clone())]);
        cl.SetGraphicsRoot32BitConstants(0, 4, consts.as_ptr() as *const c_void, 0);
        cl.SetGraphicsRootDescriptorTable(1, g.heap.GetGPUDescriptorHandleForHeapStart());
        cl.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        cl.DrawInstanced(3, 1, 0, 0);
    }
    if FRAMES_DRAWN.fetch_add(1, Ordering::Relaxed) == 0 {
        log(&format!("TITLE: menu video drawn ({} x {} into {} x {})", g.w, g.h, ctx.width, ctx.height));
    }
}
