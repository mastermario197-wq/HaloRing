//! halomod patch (CS2 field note, gotcha 10): a hook around hudhook's DirectX 12 ImGui pass, so a mod
//! can draw its own 3D geometry into the game's back buffer under the ImGui HUD.
//!
//! The pre-ImGui callback runs on the render thread inside hudhook's command list, after the back
//! buffer has been moved to RENDER_TARGET and bound, and before ImGui draws. The callback may set any
//! state (root signature, PSO, descriptor heaps, render targets, viewports); hudhook rebinds its own
//! afterwards. Per-frame resources may be keyed on `frame_index`: hudhook waits for that slot's fence
//! before reusing it, so buffers written for slot N are no longer in use by the GPU.
#![allow(missing_docs)]

use parking_lot::Mutex;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

pub struct Dx12PassContext<'a> {
    pub device: &'a ID3D12Device,
    pub command_queue: &'a ID3D12CommandQueue,
    pub command_list: &'a ID3D12GraphicsCommandList,
    pub render_target: &'a ID3D12Resource,
    pub rtv: D3D12_CPU_DESCRIPTOR_HANDLE,
    pub rtv_format: DXGI_FORMAT,
    pub width: u32,
    pub height: u32,
    /// 0..frame_count, cycles every frame.
    pub frame_index: usize,
    pub frame_count: usize,
}

type PassFn = Box<dyn FnMut(&Dx12PassContext) + Send>;

static PRE_IMGUI: Mutex<Option<PassFn>> = Mutex::new(None);

/// Installs (or replaces) the pre-ImGui pass.
pub fn set_pre_imgui_pass(f: impl FnMut(&Dx12PassContext) + Send + 'static) {
    *PRE_IMGUI.lock() = Some(Box::new(f));
}

pub(crate) fn run_pre_imgui(ctx: &Dx12PassContext) {
    if let Some(mut guard) = PRE_IMGUI.try_lock() {
        if let Some(f) = guard.as_mut() {
            f(ctx);
        }
    }
}
