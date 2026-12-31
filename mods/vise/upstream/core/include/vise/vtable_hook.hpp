#pragma once

#include <vise/dx12_overlay_host.hpp>
#include <vise/offline_core.hpp>

#include <atomic>
#include <cstddef>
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

#endif // _WIN32

namespace vise::core {

enum class VtableUninstallStatus {
    not_installed,
    restored,
    chained_preserved,
    protect_failed,
};

struct VtableSlotUninstallResult {
    VtableUninstallStatus status = VtableUninstallStatus::not_installed;
    void* observed = nullptr;
    void* expected_detour = nullptr;
    void* original = nullptr;
};

struct VtableSlotProtectOps {
    using ProtectFn = bool (*)(void** slot,
                               void* ctx,
                               std::uintptr_t* out_prev_protect) noexcept;
    using RestoreFn = void (*)(void** slot,
                               void* ctx,
                               std::uintptr_t prev_protect) noexcept;

    ProtectFn make_writable = nullptr;
    RestoreFn restore = nullptr;
    void* ctx = nullptr;
};

inline void* atomic_compare_exchange_vtable_slot(void** slot,
                                                 void* exchange,
                                                 void* comparand) noexcept
{
#ifdef _WIN32
    return InterlockedCompareExchangePointer(
        static_cast<PVOID volatile*>(slot), exchange, comparand);
#else
    void* expected = comparand;
    (void)__atomic_compare_exchange_n(
        slot, &expected, exchange, false, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST);
    return expected;
#endif
}

// Portable atomic single-slot vtable detour with compare-and-swap uninstall so
// chained third-party hooks are never clobbered. Platform callers (such as
// Windows VtableHook) supply VtableSlotProtectOps to toggle page permissions.
class VtableSlotHook {
public:
    VtableSlotHook() noexcept = default;

    ~VtableSlotHook() noexcept
    {
        (void)uninstall();
    }

    VtableSlotHook(const VtableSlotHook&) = delete;
    VtableSlotHook& operator=(const VtableSlotHook&) = delete;

    VtableSlotHook(VtableSlotHook&& other) noexcept
        : vtable_(other.vtable_),
          slot_index_(other.slot_index_),
          original_(other.original_),
          detour_(other.detour_),
          installed_(other.installed_),
          protection_(other.protection_)
    {
        other.vtable_ = nullptr;
        other.slot_index_ = 0;
        other.original_ = nullptr;
        other.detour_ = nullptr;
        other.installed_ = false;
    }

    VtableSlotHook& operator=(VtableSlotHook&& other) noexcept
    {
        if (this != &other) {
            (void)uninstall();
            vtable_ = other.vtable_;
            slot_index_ = other.slot_index_;
            original_ = other.original_;
            detour_ = other.detour_;
            installed_ = other.installed_;
            protection_ = other.protection_;
            other.vtable_ = nullptr;
            other.slot_index_ = 0;
            other.original_ = nullptr;
            other.detour_ = nullptr;
            other.installed_ = false;
        }
        return *this;
    }

    bool install(void* object,
                 std::size_t slot_index,
                 void* detour,
                 void** out_original,
                 const VtableSlotProtectOps* protect_ops = nullptr,
                 void* expected = nullptr) noexcept
    {
        if (out_original != nullptr)
            *out_original = nullptr;

        if (installed_ || object == nullptr || detour == nullptr)
            return false;

        void** vtable = *reinterpret_cast<void***>(object);
        if (vtable == nullptr)
            return false;

        void** slot = &vtable[slot_index];
        void* current = std::atomic_ref<void*>(*slot).load(std::memory_order_acquire);
        if (!current || current == detour || (expected && expected != current))
            return false;

        std::uintptr_t prev_protect = 0;
        const bool has_protect =
            (protect_ops != nullptr && protect_ops->make_writable != nullptr);
        if (has_protect && !protect_ops->make_writable(slot, protect_ops->ctx, &prev_protect))
            return false;

        // A wrapper may have patched the slot while we changed protection.
        void* previous = atomic_compare_exchange_vtable_slot(slot, detour, current);
        if (previous != current) {
            if (has_protect && protect_ops->restore != nullptr)
                protect_ops->restore(slot, protect_ops->ctx, prev_protect);
            if (out_original != nullptr)
                *out_original = nullptr;
            return false;
        }

        if (has_protect && protect_ops->restore != nullptr)
            protect_ops->restore(slot, protect_ops->ctx, prev_protect);

        vtable_ = vtable;
        slot_index_ = slot_index;
        original_ = previous;
        detour_ = detour;
        installed_ = true;
        protection_ = protect_ops ? *protect_ops : VtableSlotProtectOps{};
        if (out_original != nullptr)
            *out_original = previous;

        return true;
    }

    VtableSlotUninstallResult uninstall(
        const VtableSlotProtectOps* protect_ops = nullptr) noexcept
    {
        VtableSlotUninstallResult result{};
        if (!installed_ || vtable_ == nullptr) {
            vtable_ = nullptr;
            slot_index_ = 0;
            original_ = nullptr;
            detour_ = nullptr;
            installed_ = false;
            return result;
        }

        if (!protect_ops)
            protect_ops = &protection_;
        result.expected_detour = detour_;
        result.original = original_;

        void** slot = &vtable_[slot_index_];
        std::uintptr_t prev_protect = 0;
        const bool has_protect =
            (protect_ops != nullptr && protect_ops->make_writable != nullptr);
        if (has_protect && !protect_ops->make_writable(slot, protect_ops->ctx, &prev_protect)) {
            result.status = VtableUninstallStatus::protect_failed;
            vtable_ = nullptr;
            slot_index_ = 0;
            original_ = nullptr;
            detour_ = nullptr;
            installed_ = false;
            return result;
        }

        void* const observed = atomic_compare_exchange_vtable_slot(slot, original_, detour_);
        result.observed = observed;

        if (has_protect && protect_ops->restore != nullptr)
            protect_ops->restore(slot, protect_ops->ctx, prev_protect);

        result.status = (observed == detour_)
            ? VtableUninstallStatus::restored
            : VtableUninstallStatus::chained_preserved;

        vtable_ = nullptr;
        slot_index_ = 0;
        original_ = nullptr;
        detour_ = nullptr;
        installed_ = false;
        return result;
    }

    bool installed() const noexcept { return installed_; }
    void* original() const noexcept { return original_; }
    void* detour() const noexcept { return detour_; }
    std::size_t slot_index() const noexcept { return slot_index_; }

private:
    void** vtable_ = nullptr;
    std::size_t slot_index_ = 0;
    void* original_ = nullptr;
    void* detour_ = nullptr;
    bool installed_ = false;
    VtableSlotProtectOps protection_{};
};

// Coordinates paired two-slot vtable installation (e.g. Present + ResizeBuffers)
// with rollback that clears saved original pointers on clean restoration and
// preserves them when a third-party hook chained on top.
struct VtableHookPair {
    struct UninstallResult {
        VtableSlotUninstallResult first{};
        VtableSlotUninstallResult second{};
    };

    VtableSlotHook first_hook{};
    VtableSlotHook second_hook{};
    void* original_first = nullptr;
    void* original_second = nullptr;
    bool installed = false;

    bool install(void* object,
                 std::size_t first_slot,
                 void* first_detour,
                 std::size_t second_slot,
                 void* second_detour,
                 const VtableSlotProtectOps* protect_ops = nullptr) noexcept
    {
        if (installed || object == nullptr || first_detour == nullptr ||
            second_detour == nullptr || first_slot == second_slot) {
            return false;
        }

        void* orig_first = nullptr;
        if (!first_hook.install(object, first_slot, first_detour, &orig_first, protect_ops))
            return false;

        original_first = orig_first;

        void* orig_second = nullptr;
        if (!second_hook.install(object, second_slot, second_detour, &orig_second, protect_ops)) {
            const VtableSlotUninstallResult rollback = first_hook.uninstall(protect_ops);
            if (rollback.status == VtableUninstallStatus::restored)
                original_first = nullptr;
            original_second = nullptr;
            return false;
        }

        original_second = orig_second;
        installed = true;
        return true;
    }

    UninstallResult uninstall(const VtableSlotProtectOps* protect_ops = nullptr) noexcept
    {
        UninstallResult result{};
        if (!installed)
            return result;

        result.first = first_hook.uninstall(protect_ops);
        result.second = second_hook.uninstall(protect_ops);

        if (result.first.status == VtableUninstallStatus::restored)
            original_first = nullptr;
        if (result.second.status == VtableUninstallStatus::restored)
            original_second = nullptr;

        installed = false;
        return result;
    }
};

#ifdef _WIN32

// Atomic single-slot vtable detour with automatic CAS restoration on uninstall
// or destruction. Preserves chained third-party hooks instead of clobbering.
class VtableHook {
public:
    VtableHook() noexcept = default;
    ~VtableHook() noexcept;

    VtableHook(const VtableHook&) = delete;
    VtableHook& operator=(const VtableHook&) = delete;
    VtableHook(VtableHook&& other) noexcept;
    VtableHook& operator=(VtableHook&& other) noexcept;

    bool install(void* object,
                 std::size_t slot_index,
                 void* detour,
                 void** out_original,
                 void* expected = nullptr) noexcept;

    VtableSlotUninstallResult uninstall() noexcept;

    bool installed() const noexcept;
    void* original() const noexcept;
    void* detour() const noexcept;

private:
    VtableSlotHook slot_hook_{};
};

// Hooks IDXGISwapChain::Present (COM slot 8) and IDXGISwapChain::ResizeBuffers
// (COM slot 13) on a live IDXGISwapChain3 and drives an internal
// Dx12OverlayHost against a vise::offline::Core.
class Dx12SwapChainHook {
public:
    static constexpr std::size_t present_vtable_slot = 8u;
    static constexpr std::size_t resize_buffers_vtable_slot = 13u;

    Dx12SwapChainHook() noexcept = default;
    ~Dx12SwapChainHook() noexcept;

    Dx12SwapChainHook(const Dx12SwapChainHook&) = delete;
    Dx12SwapChainHook& operator=(const Dx12SwapChainHook&) = delete;
    Dx12SwapChainHook(Dx12SwapChainHook&&) = delete;
    Dx12SwapChainHook& operator=(Dx12SwapChainHook&&) = delete;

    HRESULT install(IDXGISwapChain3* swap_chain,
                    ID3D12CommandQueue* command_queue,
                    vise::offline::Core& core,
                    vise::offline::Core::UiTabObserver observer = nullptr,
                    void* observer_ctx = nullptr) noexcept;

    void uninstall() noexcept;

    bool installed() const noexcept;
    Dx12FrameStats stats() const noexcept;

private:
    using PresentFn = HRESULT(WINAPI*)(IDXGISwapChain* swap_chain,
                                       UINT sync_interval,
                                       UINT flags);
    using ResizeBuffersFn = HRESULT(WINAPI*)(IDXGISwapChain* swap_chain,
                                             UINT buffer_count,
                                             UINT width,
                                             UINT height,
                                             DXGI_FORMAT new_format,
                                             UINT swap_chain_flags);

    static HRESULT WINAPI detour_present(IDXGISwapChain* swap_chain,
                                         UINT sync_interval,
                                         UINT flags);
    static HRESULT WINAPI detour_resize_buffers(IDXGISwapChain* swap_chain,
                                                UINT buffer_count,
                                                UINT width,
                                                UINT height,
                                                DXGI_FORMAT new_format,
                                                UINT swap_chain_flags);

    Dx12OverlayHost overlay_{};
    VtableHookPair hooks_{};
    IDXGISwapChain3* swap_chain_ = nullptr;
    vise::offline::Core* core_ = nullptr;
    vise::offline::Core::UiTabObserver observer_ = nullptr;
    void* observer_ctx_ = nullptr;
    std::atomic<bool> installed_{false};
};

#endif // _WIN32

} // namespace vise::core
