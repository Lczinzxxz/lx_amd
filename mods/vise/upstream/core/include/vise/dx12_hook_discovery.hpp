#pragma once

#include <vise/frame_gen_compat.hpp>

#include <cstddef>

#ifdef _WIN32

#include <stop_token>

#ifndef WIN32_LEAN_AND_MEAN
#  define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#  define NOMINMAX
#endif

#include <windows.h>

namespace vise::core {

// Live overlays must let the runner select its D3D12 runtime before probing.
// Wine uses vkd3d and does not load the native D3D12Core.dll.
//
// `boot_settled`, when not null, must also be true. vise_core passes a callback
// that stays false until the game image is attached, the runtime is active,
// and the first script tick plus overlay_init_delay_ms have elapsed. A null
// callback keeps the graphics-only wait (unit tests, and hosts with no gate).
// The dummy D3D12CreateDevice inside probe_dx12_vtables must not run before
// that: on VODKA it deadlocks nvwgf2umx while boot pipelines compile.
bool dx12_overlay_ready() noexcept;
bool wait_for_dx12_overlay_ready(std::stop_token stop,
                                 bool (*install_pending)() noexcept = nullptr,
                                 bool (*boot_settled)() noexcept = nullptr);

// Runtime COM vtable entry points discovered via a temporary DX12 swap chain
// and command queue.
struct Dx12VtableDiscovery {
    static constexpr std::size_t swapchain_present_slot = 8u;
    static constexpr std::size_t swapchain_resize_buffers_slot = 13u;
    static constexpr std::size_t command_queue_execute_lists_slot = 10u;

    HRESULT hr = E_FAIL;
    void* swapchain_present = nullptr;
    void* swapchain_resize_buffers = nullptr;
    void* command_queue_execute_lists = nullptr;
    bool used_warp = false;
};

enum class Dx12ProbeMatch { invalid, shared, wrapped };

Dx12ProbeMatch compare_dx12_probes(const Dx12VtableDiscovery& first,
                                   const Dx12VtableDiscovery& second) noexcept;

// Probes runtime COM vtable pointers for IDXGISwapChain::Present (slot 8),
// IDXGISwapChain::ResizeBuffers (slot 13), and
// ID3D12CommandQueue::ExecuteCommandLists (slot 10) using a temporary hidden
// Win32 window and temporary DX12/DXGI objects. All temporary resources are
// released before returning.
//
// Creates a real IDXGIFactory, device, and swap chain. Callers must not invoke
// this when decide_frame_gen_install() is skip_shared_vtable: CreateDXGIFactory1
// / D3D12CreateDevice / CreateSwapChainForHwnd then either hit sl.interposer.dll
// or, if the imports are the system DLL, produce the shared dxgi.dll vtable
// that a later patch would clobber.
Dx12VtableDiscovery probe_dx12_vtables(bool prefer_warp = false) noexcept;

// Module that owns `address` (dxgi.dll, d3d12.dll / D3D12Core.dll, sl.interposer.dll,
// some other loaded module, or unknown for a heap stub).
Dx12CodeModule classify_dx12_code_module(const void* address) noexcept;

// `fallback` is used when vise.ini is missing. A present vise.ini wins so
// vise_core.dll and vise-menu.asi apply the same mode.
FrameGenCompatMode resolve_frame_gen_mode(FrameGenCompatMode fallback) noexcept;

// Fills module_loaded / module_beside_host / host_is_vodka_runner.
// `in_process_overlay_required` stays false; the caller sets it from the
// overlay config. Does not create a D3D12 device. `signals.mode` is the mode
// argument unchanged.
FrameGenSignals query_frame_gen_signals(FrameGenCompatMode mode) noexcept;

// Remember a shared dxgi.dll / d3d12.dll slot and the real function that was
// in it, so a later frame-generation load can put that function back even if
// another VISE copy chained a detour on top. No-op unless `real_fn` lives in
// dxgi.dll (present/resize slots) or d3d12.dll (the execute slot).
// Returns true when this call published the slot.
bool publish_frame_gen_shared_slot(std::size_t index, void** slot, void* real_fn) noexcept;

// Write every published real function back into its vtable slot.
void restore_frame_gen_shared_slots() noexcept;

// Poll for a frame-generation module and restore published shared slots.
// One thread per module. Does nothing if a watch is already running.
void start_frame_gen_release_watch() noexcept;

// True after an install returned frame_gen_safe_skip_hr in this module.
bool frame_gen_install_skipped() noexcept;
void note_frame_gen_install_skipped() noexcept;

// True after the frame-generation release watch restored previously patched
// shared dxgi.dll / d3d12.dll slots so a late-loaded interposer can run.
bool frame_gen_shared_slots_restored() noexcept;

} // namespace vise::core

#endif // _WIN32
