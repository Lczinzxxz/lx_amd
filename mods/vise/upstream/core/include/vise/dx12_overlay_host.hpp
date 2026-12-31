#pragma once

#include <vise/offline_core.hpp>

#include <array>
#include <cstdint>

#ifdef _WIN32

#ifndef WIN32_LEAN_AND_MEAN
#  define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#  define NOMINMAX
#endif

#include <windows.h>
#include <d3d12.h>
#include <dxgi1_4.h>
#include <wrl/client.h>

namespace vise::core {

struct Dx12FrameStats {
    uint64_t frames_presented = 0;
    uint32_t width = 0;
    uint32_t height = 0;
    uint32_t buffer_count = 0;
    uint32_t resize_count = 0;
    HRESULT last_hr = S_OK;
};

// Owns renderer-side DX12 overlay resources on top of an externally created
// IDXGISwapChain3 and ID3D12CommandQueue. Usable by standalone DX12 fixtures
// and in-process Present / ResizeBuffers hooks alike.
class Dx12OverlayHost {
public:
    static constexpr uint32_t max_buffers = 16u;

    Dx12OverlayHost() noexcept = default;
    ~Dx12OverlayHost() noexcept;

    Dx12OverlayHost(const Dx12OverlayHost&) = delete;
    Dx12OverlayHost& operator=(const Dx12OverlayHost&) = delete;
    Dx12OverlayHost(Dx12OverlayHost&&) = delete;
    Dx12OverlayHost& operator=(Dx12OverlayHost&&) = delete;

    HRESULT attach(IDXGISwapChain3* swap_chain,
                   ID3D12CommandQueue* command_queue) noexcept;

    // Waits for GPU idle and releases all swap-chain backbuffer references so
    // IDXGISwapChain::ResizeBuffers can succeed.
    void before_resize() noexcept;

    // Re-queries swap-chain dimensions and re-acquires backbuffer RTVs after
    // IDXGISwapChain::ResizeBuffers completes.
    HRESULT after_resize() noexcept;

    // Records and submits one overlay frame against the current backbuffer
    // without calling IDXGISwapChain::Present, allowing a Present hook to
    // composite before forwarding to the original Present.
    HRESULT render_frame(vise::offline::Core& core,
                         const float clear_color[4],
                         bool clear_target,
                         vise::offline::Core::UiTabObserver observer = nullptr,
                         void* observer_ctx = nullptr) noexcept;

    // Convenience helper for standalone hosts: presents the swap chain and
    // synchronizes the GPU queue.
    HRESULT present_and_wait(UINT sync_interval = 0,
                             UINT present_flags = 0) noexcept;

    HRESULT wait_for_gpu() noexcept;
    void detach() noexcept;

    bool attached() const noexcept;
    Dx12FrameStats stats() const noexcept;

private:
    struct BufferSlot {
        Microsoft::WRL::ComPtr<ID3D12Resource> render_target;
        Microsoft::WRL::ComPtr<ID3D12CommandAllocator> command_allocator;
        UINT64 fence_value = 0;
    };

    HRESULT create_render_targets(uint32_t new_buffer_count) noexcept;
    HRESULT wait_for_fence_value(UINT64 target_value) noexcept;

    Microsoft::WRL::ComPtr<IDXGISwapChain3> swap_chain_;
    Microsoft::WRL::ComPtr<ID3D12CommandQueue> command_queue_;
    Microsoft::WRL::ComPtr<ID3D12Device> device_;
    Microsoft::WRL::ComPtr<ID3D12DescriptorHeap> rtv_heap_;
    Microsoft::WRL::ComPtr<ID3D12GraphicsCommandList> command_list_;
    Microsoft::WRL::ComPtr<ID3D12Fence> fence_;
    HANDLE fence_event_ = nullptr;
    UINT64 next_fence_value_ = 0;
    UINT rtv_descriptor_size_ = 0;
    std::array<BufferSlot, max_buffers> buffers_{};
    uint32_t buffer_count_ = 0;
    bool attached_ = false;
    bool resize_pending_ = false;
    Dx12FrameStats stats_{};
};

} // namespace vise::core

#endif // _WIN32
