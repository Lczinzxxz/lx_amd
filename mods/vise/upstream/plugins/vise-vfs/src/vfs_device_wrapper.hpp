#pragma once

#include "vfs_index.hpp"

// PengVIn port: the title calls the slots below through the cloned vtable.
#include <vise/game_call.hpp>

#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstdint>
#include <cstring>
#include <memory>
#include <mutex>
#include <string>
#include <type_traits>
#include <vector>

namespace vise_vfs {

namespace atomic_detail {

#if !(defined(__cpp_lib_atomic_ref) && __cpp_lib_atomic_ref >= 201806L) && \
    (defined(__clang__) || defined(__GNUC__))
inline constexpr int to_builtin_memory_order(std::memory_order order) noexcept {
    switch (order) {
        case std::memory_order_relaxed: return __ATOMIC_RELAXED;
        case std::memory_order_consume: return __ATOMIC_CONSUME;
        case std::memory_order_acquire: return __ATOMIC_ACQUIRE;
        case std::memory_order_release: return __ATOMIC_RELEASE;
        case std::memory_order_acq_rel: return __ATOMIC_ACQ_REL;
        case std::memory_order_seq_cst: return __ATOMIC_SEQ_CST;
    }
    return __ATOMIC_SEQ_CST;
}
#endif

template <typename T>
[[nodiscard]] inline T atomic_load(T& obj,
                                   std::memory_order order = std::memory_order_seq_cst) noexcept {
    static_assert(std::is_trivially_copyable_v<T>, "atomic_load requires trivially copyable T");
#if defined(__cpp_lib_atomic_ref) && __cpp_lib_atomic_ref >= 201806L
    return std::atomic_ref<T>(obj).load(order);
#elif defined(__clang__) || defined(__GNUC__)
    return __atomic_load_n(&obj, to_builtin_memory_order(order));
#else
#   error "Neither std::atomic_ref nor GCC/Clang __atomic builtins are available"
#endif
}

template <typename T>
inline void atomic_store(T& obj,
                         T value,
                         std::memory_order order = std::memory_order_seq_cst) noexcept {
    static_assert(std::is_trivially_copyable_v<T>, "atomic_store requires trivially copyable T");
#if defined(__cpp_lib_atomic_ref) && __cpp_lib_atomic_ref >= 201806L
    std::atomic_ref<T>(obj).store(value, order);
#elif defined(__clang__) || defined(__GNUC__)
    __atomic_store_n(&obj, value, to_builtin_memory_order(order));
#else
#   error "Neither std::atomic_ref nor GCC/Clang __atomic builtins are available"
#endif
}

template <typename T>
[[nodiscard]] inline bool atomic_compare_exchange_strong(
    T& obj,
    T& expected,
    T desired,
    std::memory_order success_order = std::memory_order_seq_cst,
    std::memory_order failure_order = std::memory_order_seq_cst) noexcept {
    static_assert(std::is_trivially_copyable_v<T>,
                  "atomic_compare_exchange_strong requires trivially copyable T");
#if defined(__cpp_lib_atomic_ref) && __cpp_lib_atomic_ref >= 201806L
    return std::atomic_ref<T>(obj).compare_exchange_strong(
        expected, desired, success_order, failure_order);
#elif defined(__clang__) || defined(__GNUC__)
    return __atomic_compare_exchange_n(
        &obj, &expected, desired, false,
        to_builtin_memory_order(success_order),
        to_builtin_memory_order(failure_order));
#else
#   error "Neither std::atomic_ref nor GCC/Clang __atomic builtins are available"
#endif
}

} // namespace atomic_detail

// Optional diagnostic callback fired when a VFS path is redirected.
using RedirectLogFn = void (*)(const char* vfs_path, const char* local_path, void* user);

// RAGE9 fiDeviceLoose wrapper: clones all 81 virtual slots from
// `fiDeviceLocal` (0x062FDAE0) and overrides only the 17 path-taking slots
// plus GetDebugName (slot 62). Every handle-based / async / DirectStorage slot
// inherits fiDeviceLocal's native implementation verbatim.
class LooseFileDevice {
public:
    static constexpr std::chrono::milliseconds kDefaultDrainTimeout{200};

    LooseFileDevice() noexcept {
        (void)registry();
        device_.vtable = unbound_vtable();
    }

    ~LooseFileDevice() noexcept {
        (void)unbind();
    }

    LooseFileDevice(const LooseFileDevice&) = delete;
    LooseFileDevice& operator=(const LooseFileDevice&) = delete;
    LooseFileDevice(LooseFileDevice&&) = delete;
    LooseFileDevice& operator=(LooseFileDevice&&) = delete;

    bool bind(FiDeviceObject* local_device,
              VfsIndex* index,
              RedirectLogFn log_fn = nullptr,
              void* log_user = nullptr) noexcept {
        if (local_device == nullptr || local_device == &device_ ||
            local_device->vtable == nullptr || index == nullptr) {
            return false;
        }

        // If currently bound, unbind and drain active slot calls first.
        if (bound_.load(std::memory_order_acquire)) {
            if (!unbind()) {
                return false;
            }
        }

        // Unconditionally reject rebind while any prior slot call is still in flight
        // (even after a previous unbind() drain timeout where bound_ is already false).
        {
            std::lock_guard<std::mutex> lock(instance_mutex_);
            if (draining_state_ != nullptr) {
                if (draining_state_->in_flight.load(std::memory_order_acquire) != 0u) {
                    return false;
                }
                draining_state_.reset();
            }
        }

        // Allocate an immutable BindingState snapshot so active calls never share
        // mutable orig_vtable/local_device/index storage with a future rebind.
        std::shared_ptr<BindingState> new_state;
        try {
            new_state = std::make_shared<BindingState>();
        } catch (...) {
            return false;
        }

        new_state->wrapper_device = &device_;
        new_state->local_device = local_device;
        new_state->index = index;
        new_state->log = LogCallback{log_fn, log_fn != nullptr ? log_user : nullptr};

        VtableArray candidate_vt{};
        for (std::size_t i = 0u; i < kFiDeviceVtableSlotCount; ++i) {
            new_state->orig_vtable[i] = local_device->vtable[i];
            candidate_vt[i] = local_device->vtable[i];
        }
        install_override_slots(candidate_vt);

        {
            std::lock_guard<std::mutex> lock(instance_mutex_);
            if (bound_.load(std::memory_order_acquire)) {
                return false;
            }
            if (draining_state_ != nullptr) {
                if (draining_state_->in_flight.load(std::memory_order_acquire) != 0u) {
                    return false;
                }
                draining_state_.reset();
            }

            // Published vtables are strictly immutable for the lifetime of this
            // LooseFileDevice so a caller paused after loading device_.vtable
            // before entering SlotGuard can never observe a mutated or freed table.
            void** published_vt_ptr = nullptr;
            for (const auto& existing : published_vtables_) {
                if (*existing == candidate_vt) {
                    published_vt_ptr = existing->data();
                    break;
                }
            }
            if (published_vt_ptr == nullptr) {
                try {
                    auto immutable_vt = std::make_unique<VtableArray>(candidate_vt);
                    published_vt_ptr = immutable_vt->data();
                    published_vtables_.push_back(std::move(immutable_vt));
                } catch (...) {
                    return false;
                }
            }

            auto& reg = registry();
            std::lock_guard<std::mutex> reg_lock(reg.mutex);
            if (reg.owner != nullptr && reg.owner != this) {
                return false;
            }
            // Atomically publish the immutable vtable pointer.
            atomic_detail::atomic_store(device_.vtable, published_vt_ptr, std::memory_order_release);
            active_state_ = new_state;
            bound_.store(true, std::memory_order_release);
            reg.owner = this;
            reg.state = new_state;
        }

        return true;
    }

    // Unbinds the wrapper and waits up to `timeout` for in-flight slot calls to exit.
    // Returns true if all in-flight calls drained cleanly, false if any remain active.
    // Even on timeout, in-flight callers hold their own shared_ptr<BindingState> and
    // device_.vtable stays non-null and safe to dispatch.
    bool unbind(std::chrono::milliseconds timeout = kDefaultDrainTimeout) noexcept {
        std::shared_ptr<BindingState> state_to_drain;
        {
            std::lock_guard<std::mutex> lock(instance_mutex_);
            auto& reg = registry();
            std::lock_guard<std::mutex> reg_lock(reg.mutex);

            if (active_state_ != nullptr) {
                state_to_drain = std::move(active_state_);
                state_to_drain->active.store(false, std::memory_order_seq_cst);
                bound_.store(false, std::memory_order_release);
                atomic_detail::atomic_store(
                    device_.vtable, unbound_vtable(), std::memory_order_release);
                if (reg.owner == this) {
                    reg.owner = nullptr;
                    reg.state.reset();
                }
                draining_state_ = state_to_drain;
            } else {
                bound_.store(false, std::memory_order_release);
                atomic_detail::atomic_store(
                    device_.vtable, unbound_vtable(), std::memory_order_release);
                if (reg.owner == this) {
                    reg.owner = nullptr;
                    reg.state.reset();
                }
                state_to_drain = draining_state_;
            }
        }

        if (state_to_drain == nullptr) {
            return true;
        }

        bool drained = (state_to_drain->in_flight.load(std::memory_order_seq_cst) == 0u);
        if (!drained && timeout > std::chrono::milliseconds::zero()) {
            struct DrainWaiterGuard {
                BindingState& state;
                explicit DrainWaiterGuard(BindingState& s) noexcept : state(s) {
                    state.drain_waiters.fetch_add(1u, std::memory_order_acq_rel);
                }
                ~DrainWaiterGuard() noexcept {
                    state.drain_waiters.fetch_sub(1u, std::memory_order_acq_rel);
                }
            } waiter_guard(*state_to_drain);

            const auto now = std::chrono::steady_clock::now();
            const auto max_wait = std::chrono::duration_cast<std::chrono::milliseconds>(
                std::chrono::steady_clock::time_point::max() - now);
            const auto clamped_timeout = std::min(timeout, max_wait);
            const auto deadline = now + clamped_timeout;
            std::unique_lock<std::mutex> drain_lock(state_to_drain->drain_mutex);
            drained = state_to_drain->drain_cv.wait_until(
                drain_lock,
                deadline,
                [&state_to_drain]() noexcept {
                    return state_to_drain->in_flight.load(std::memory_order_seq_cst) == 0u;
                });
        }

        if (drained) {
            std::lock_guard<std::mutex> lock(instance_mutex_);
            if (draining_state_ == state_to_drain) {
                draining_state_.reset();
            }
        }

        return drained;
    }

    [[nodiscard]] bool is_bound() const noexcept {
        return bound_.load(std::memory_order_acquire);
    }

    [[nodiscard]] bool is_draining() const noexcept {
        std::shared_ptr<BindingState> draining;
        {
            std::lock_guard<std::mutex> lock(instance_mutex_);
            draining = draining_state_;
        }
        return draining != nullptr &&
               draining->drain_waiters.load(std::memory_order_acquire) > 0u;
    }

    [[nodiscard]] uint32_t in_flight_count() const noexcept {
        std::shared_ptr<BindingState> active;
        std::shared_ptr<BindingState> draining;
        {
            std::lock_guard<std::mutex> lock(instance_mutex_);
            active = active_state_;
            draining = draining_state_;
        }
        uint32_t total = 0u;
        if (active != nullptr) {
            total += active->in_flight.load(std::memory_order_acquire);
        }
        if (draining != nullptr && draining != active) {
            total += draining->in_flight.load(std::memory_order_acquire);
        }
        return total;
    }

    [[nodiscard]] FiDeviceObject* as_device() noexcept {
        return &device_;
    }

    [[nodiscard]] void* original_slot(std::size_t idx) const noexcept {
        if (idx >= kFiDeviceVtableSlotCount) {
            return nullptr;
        }
        std::shared_ptr<BindingState> state;
        {
            std::lock_guard<std::mutex> lock(instance_mutex_);
            state = active_state_ != nullptr ? active_state_ : draining_state_;
        }
        return state != nullptr ? state->orig_vtable[idx] : nullptr;
    }

    void set_log_callback(RedirectLogFn fn, void* user) noexcept {
        std::shared_ptr<BindingState> current;
        {
            std::lock_guard<std::mutex> lock(instance_mutex_);
            current = active_state_;
        }
        if (current != nullptr) {
            std::lock_guard<std::mutex> log_lock(current->log_mutex);
            current->log = LogCallback{fn, fn != nullptr ? user : nullptr};
        }
    }

private:
    using VtableArray = std::array<void*, kFiDeviceVtableSlotCount>;

    struct LogCallback {
        RedirectLogFn fn = nullptr;
        void* user = nullptr;
    };

    struct BindingState {
        const void* wrapper_device = nullptr;
        FiDeviceObject* local_device = nullptr;
        VfsIndex* index = nullptr;
        VtableArray orig_vtable{};
        std::atomic<uint32_t> in_flight{0u};
        std::atomic<uint32_t> drain_waiters{0u};
        std::atomic<bool> active{true};
        mutable std::mutex drain_mutex;
        std::condition_variable drain_cv;
        mutable std::mutex log_mutex;
        LogCallback log{};
    };

    struct GlobalSlotRegistry {
        std::mutex mutex;
        LooseFileDevice* owner = nullptr;
        std::shared_ptr<BindingState> state;
    };

    // Immortal registry pointer so static LooseFileDevice destructors (such as
    // g_hook.loose_device during process/DLL teardown) can never touch a
    // destroyed registry mutex or shared_ptr.
    static GlobalSlotRegistry& registry() noexcept {
        static GlobalSlotRegistry* const reg = new GlobalSlotRegistry();
        return *reg;
    }

    // Single immutable unbound vtable: all 18 overridden slots point to safe
    // static thunks and non-overridden slots are null. Never mutated after init.
    static void** unbound_vtable() noexcept {
        static VtableArray vt = []() noexcept {
            VtableArray arr{};
            arr.fill(nullptr);
            install_override_slots(arr);
            return arr;
        }();
        return vt.data();
    }

    static void install_override_slots(VtableArray& vt) noexcept {
        vt[fi_slot::kOpenEx]          = reinterpret_cast<void*>(&slot_open_ex);
        vt[fi_slot::kOpenBulk]        = reinterpret_cast<void*>(&slot_open_bulk);
        vt[fi_slot::kCreateBulk]      = reinterpret_cast<void*>(&slot_create_bulk);
        vt[fi_slot::kCreateEx]        = reinterpret_cast<void*>(&slot_create_ex);
        vt[fi_slot::kDelete]          = reinterpret_cast<void*>(&slot_delete);
        vt[fi_slot::kRename]          = reinterpret_cast<void*>(&slot_rename);
        vt[fi_slot::kMakeDirectory]   = reinterpret_cast<void*>(&slot_make_directory);
        vt[fi_slot::kUnmakeDirectory] = reinterpret_cast<void*>(&slot_unmake_directory);
        vt[fi_slot::kDiskFreeSpace]   = reinterpret_cast<void*>(&slot_disk_free_space);
        vt[fi_slot::kGetFileSize]     = reinterpret_cast<void*>(&slot_get_file_size);
        vt[fi_slot::kGetFileTime]     = reinterpret_cast<void*>(&slot_get_file_time);
        vt[fi_slot::kSetFileTime]     = reinterpret_cast<void*>(&slot_set_file_time);
        vt[fi_slot::kFindFileBeginEx] = reinterpret_cast<void*>(&slot_find_file_begin_ex);
        vt[fi_slot::kFindFileBegin]   = reinterpret_cast<void*>(&slot_find_file_begin);
        vt[fi_slot::kFixRelativeName] = reinterpret_cast<void*>(&slot_fix_relative_name);
        vt[fi_slot::kGetAttributes]   = reinterpret_cast<void*>(&slot_get_attributes);
        vt[fi_slot::kSetAttributes]   = reinterpret_cast<void*>(&slot_set_attributes);
        vt[fi_slot::kGetDebugName]    = reinterpret_cast<void*>(&slot_get_debug_name);
    }

    // RAII guard that atomically acquires a shared_ptr<BindingState> and increments
    // in_flight under the static global registry mutex after verifying that `self`
    // matches the bound wrapper device pointer. Because SlotGuard never dereferences
    // `self` or LooseFileDevice*, teardown and destruction cannot race with slot
    // entry or exit, and a stale call on device A can never dispatch to device B.
    class SlotGuard {
    public:
        explicit SlotGuard(const void* self) noexcept {
            if (self == nullptr) {
                return;
            }
            auto& reg = registry();
            std::lock_guard<std::mutex> lock(reg.mutex);
            if (reg.state != nullptr &&
                reg.state->active.load(std::memory_order_acquire) &&
                reg.state->local_device != nullptr &&
                reg.state->wrapper_device == self) {
                state_ = reg.state;
                state_->in_flight.fetch_add(1u, std::memory_order_acq_rel);
            }
        }

        ~SlotGuard() noexcept {
            if (state_ != nullptr) {
                const uint32_t prev = state_->in_flight.fetch_sub(1u, std::memory_order_seq_cst);
                if (prev == 1u && !state_->active.load(std::memory_order_seq_cst)) {
                    std::lock_guard<std::mutex> drain_lock(state_->drain_mutex);
                    state_->drain_cv.notify_all();
                }
            }
        }

        SlotGuard(const SlotGuard&) = delete;
        SlotGuard& operator=(const SlotGuard&) = delete;

        [[nodiscard]] bool valid() const noexcept {
            return state_ != nullptr && state_->local_device != nullptr;
        }

        [[nodiscard]] const BindingState* state() const noexcept {
            return state_.get();
        }

        [[nodiscard]] FiDeviceObject* local_device() const noexcept {
            return state_ != nullptr ? state_->local_device : nullptr;
        }

    private:
        std::shared_ptr<BindingState> state_;
    };

    static const char* translate_path(const BindingState* state,
                                      const char* input,
                                      std::string& scratch,
                                      bool notify_log = false,
                                      bool* out_rewritten = nullptr) noexcept {
        if (out_rewritten != nullptr) {
            *out_rewritten = false;
        }
        if (state == nullptr || input == nullptr || state->index == nullptr) {
            return input;
        }
        try {
            if (state->index->resolve(input, scratch)) {
                state->index->record_device_rewrite();
                if (out_rewritten != nullptr) {
                    *out_rewritten = true;
                }
                if (notify_log) {
                    LogCallback cb{};
                    {
                        std::lock_guard<std::mutex> log_lock(state->log_mutex);
                        cb = state->log;
                    }
                    if (cb.fn != nullptr) {
                        cb.fn(input, scratch.c_str(), cb.user);
                    }
                }
                return scratch.c_str();
            }
        } catch (...) {
            return input;
        }
        return input;
    }

    // Slot 01 (+0x008): uint64_t OpenEx(this, const char* filename, bool readOnly, uint32_t share, uint32_t flags)
    static uint64_t VISE_GAME_CALL slot_open_ex(FiDeviceObject* self,
                                 const char* filename,
                                 uint8_t read_only,
                                 uint32_t share_mode,
                                 uint32_t flags) {
        SlotGuard guard(self);
        if (!guard.valid()) {
            return ~uint64_t{0u};
        }
        std::string resolved;
        const char* path = translate_path(guard.state(), filename, resolved, false);
        using Fn = uint64_t (VISE_GAME_CALL *)(FiDeviceObject*, const char*, uint8_t, uint32_t, uint32_t);
        auto fn = reinterpret_cast<Fn>(guard.state()->orig_vtable[fi_slot::kOpenEx]);
        if (fn == nullptr) {
            return ~uint64_t{0u};
        }
        const auto handle = fn(guard.local_device(), path, read_only, share_mode, flags);
        if (handle != ~uint64_t{0u} && path != filename) {
            LogCallback cb{};
            {
                std::lock_guard<std::mutex> log_lock(guard.state()->log_mutex);
                cb = guard.state()->log;
            }
            if (cb.fn != nullptr) {
                cb.fn(filename, path, cb.user);
            }
        }
        return handle;
    }

    // Slot 05 (+0x028): uint64_t OpenBulk(this, const char* filename, uint64_t* outPtr)
    static uint64_t VISE_GAME_CALL slot_open_bulk(FiDeviceObject* self,
                                   const char* filename,
                                   uint64_t* out_ptr) {
        SlotGuard guard(self);
        if (!guard.valid()) {
            return ~uint64_t{0u};
        }
        std::string resolved;
        const char* path = translate_path(guard.state(), filename, resolved, false);
        using Fn = uint64_t (VISE_GAME_CALL *)(FiDeviceObject*, const char*, uint64_t*);
        auto fn = reinterpret_cast<Fn>(guard.state()->orig_vtable[fi_slot::kOpenBulk]);
        if (fn == nullptr) {
            return ~uint64_t{0u};
        }
        const auto handle = fn(guard.local_device(), path, out_ptr);
        if (handle != ~uint64_t{0u} && path != filename) {
            LogCallback cb{};
            {
                std::lock_guard<std::mutex> log_lock(guard.state()->log_mutex);
                cb = guard.state()->log;
            }
            if (cb.fn != nullptr) {
                cb.fn(filename, path, cb.user);
            }
        }
        return handle;
    }

    // Slot 07 (+0x038): uint64_t CreateBulk(this, const char* filename)
    static uint64_t VISE_GAME_CALL slot_create_bulk(FiDeviceObject* self,
                                     const char* filename) {
        SlotGuard guard(self);
        if (!guard.valid()) {
            return ~uint64_t{0u};
        }
        std::string resolved;
        const char* path = translate_path(guard.state(), filename, resolved, false);
        using Fn = uint64_t (VISE_GAME_CALL *)(FiDeviceObject*, const char*);
        auto fn = reinterpret_cast<Fn>(guard.state()->orig_vtable[fi_slot::kCreateBulk]);
        return fn ? fn(guard.local_device(), path) : ~uint64_t{0u};
    }

    // Slot 08 (+0x040): uint64_t CreateEx(this, const char* filename, uint32_t share, uint32_t flags)
    static uint64_t VISE_GAME_CALL slot_create_ex(FiDeviceObject* self,
                                   const char* filename,
                                   uint32_t share_mode,
                                   uint32_t flags) {
        SlotGuard guard(self);
        if (!guard.valid()) {
            return ~uint64_t{0u};
        }
        std::string resolved;
        const char* path = translate_path(guard.state(), filename, resolved, false);
        using Fn = uint64_t (VISE_GAME_CALL *)(FiDeviceObject*, const char*, uint32_t, uint32_t);
        auto fn = reinterpret_cast<Fn>(guard.state()->orig_vtable[fi_slot::kCreateEx]);
        return fn ? fn(guard.local_device(), path, share_mode, flags) : ~uint64_t{0u};
    }

    // Slot 23 (+0x0B8): bool Delete(this, const char* filename)
    static uint8_t VISE_GAME_CALL slot_delete(FiDeviceObject* self, const char* filename) {
        SlotGuard guard(self);
        if (!guard.valid()) {
            return 0u;
        }
        std::string resolved;
        const char* path = translate_path(guard.state(), filename, resolved, false);
        using Fn = uint8_t (VISE_GAME_CALL *)(FiDeviceObject*, const char*);
        auto fn = reinterpret_cast<Fn>(guard.state()->orig_vtable[fi_slot::kDelete]);
        return fn ? fn(guard.local_device(), path) : 0u;
    }

    // Slot 24 (+0x0C0): bool Rename(this, const char* from, const char* to)
    static uint8_t VISE_GAME_CALL slot_rename(FiDeviceObject* self,
                               const char* from_path,
                               const char* to_path) {
        SlotGuard guard(self);
        if (!guard.valid()) {
            return 0u;
        }
        std::string resolved_from;
        std::string resolved_to;
        const char* p_from = translate_path(guard.state(), from_path, resolved_from, false);
        const char* p_to = translate_path(guard.state(), to_path, resolved_to, false);
        using Fn = uint8_t (VISE_GAME_CALL *)(FiDeviceObject*, const char*, const char*);
        auto fn = reinterpret_cast<Fn>(guard.state()->orig_vtable[fi_slot::kRename]);
        return fn ? fn(guard.local_device(), p_from, p_to) : 0u;
    }

    // Slot 26 (+0x0D0): bool MakeDirectory(this, const char* path)
    static uint8_t VISE_GAME_CALL slot_make_directory(FiDeviceObject* self, const char* path_in) {
        SlotGuard guard(self);
        if (!guard.valid()) {
            return 0u;
        }
        std::string resolved;
        const char* path = translate_path(guard.state(), path_in, resolved, false);
        using Fn = uint8_t (VISE_GAME_CALL *)(FiDeviceObject*, const char*);
        auto fn = reinterpret_cast<Fn>(guard.state()->orig_vtable[fi_slot::kMakeDirectory]);
        return fn ? fn(guard.local_device(), path) : 0u;
    }

    // Slot 27 (+0x0D8): bool UnmakeDirectory(this, const char* path)
    static uint8_t VISE_GAME_CALL slot_unmake_directory(FiDeviceObject* self, const char* path_in) {
        SlotGuard guard(self);
        if (!guard.valid()) {
            return 0u;
        }
        std::string resolved;
        const char* path = translate_path(guard.state(), path_in, resolved, false);
        using Fn = uint8_t (VISE_GAME_CALL *)(FiDeviceObject*, const char*);
        auto fn = reinterpret_cast<Fn>(guard.state()->orig_vtable[fi_slot::kUnmakeDirectory]);
        return fn ? fn(guard.local_device(), path) : 0u;
    }

    // Slot 28 (+0x0E0): uint64_t GetDiskFreeSpace(this, const char* path)
    static uint64_t VISE_GAME_CALL slot_disk_free_space(FiDeviceObject* self, const char* path_in) {
        SlotGuard guard(self);
        if (!guard.valid()) {
            return 0u;
        }
        std::string resolved;
        const char* path = translate_path(guard.state(), path_in, resolved, false);
        using Fn = uint64_t (VISE_GAME_CALL *)(FiDeviceObject*, const char*);
        auto fn = reinterpret_cast<Fn>(guard.state()->orig_vtable[fi_slot::kDiskFreeSpace]);
        return fn ? fn(guard.local_device(), path) : 0u;
    }

    // Slot 31 (+0x0F8): uint64_t GetFileSize(this, const char* filename)
    static uint64_t VISE_GAME_CALL slot_get_file_size(FiDeviceObject* self, const char* filename) {
        SlotGuard guard(self);
        if (!guard.valid()) {
            return 0u;
        }
        std::string resolved;
        const char* path = translate_path(guard.state(), filename, resolved, false);
        using Fn = uint64_t (VISE_GAME_CALL *)(FiDeviceObject*, const char*);
        auto fn = reinterpret_cast<Fn>(guard.state()->orig_vtable[fi_slot::kGetFileSize]);
        return fn ? fn(guard.local_device(), path) : 0u;
    }

    // Slot 33 (+0x108): uint64_t GetFileTime(this, const char* filename)
    static uint64_t VISE_GAME_CALL slot_get_file_time(FiDeviceObject* self, const char* filename) {
        SlotGuard guard(self);
        if (!guard.valid()) {
            return 0u;
        }
        std::string resolved;
        const char* path = translate_path(guard.state(), filename, resolved, false);
        using Fn = uint64_t (VISE_GAME_CALL *)(FiDeviceObject*, const char*);
        auto fn = reinterpret_cast<Fn>(guard.state()->orig_vtable[fi_slot::kGetFileTime]);
        return fn ? fn(guard.local_device(), path) : 0u;
    }

    // Slot 34 (+0x110): bool SetFileTime(this, const char* filename, uint64_t filetime)
    static uint8_t VISE_GAME_CALL slot_set_file_time(FiDeviceObject* self,
                                      const char* filename,
                                      uint64_t filetime) {
        SlotGuard guard(self);
        if (!guard.valid()) {
            return 0u;
        }
        std::string resolved;
        const char* path = translate_path(guard.state(), filename, resolved, false);
        using Fn = uint8_t (VISE_GAME_CALL *)(FiDeviceObject*, const char*, uint64_t);
        auto fn = reinterpret_cast<Fn>(guard.state()->orig_vtable[fi_slot::kSetFileTime]);
        return fn ? fn(guard.local_device(), path, filetime) : 0u;
    }

    // Slot 35 (+0x118): uint64_t FindFileBeginEx(this, const char* path, void* outData, void* filter)
    static uint64_t VISE_GAME_CALL slot_find_file_begin_ex(FiDeviceObject* self,
                                            const char* path_in,
                                            void* out_data,
                                            void* filter) {
        SlotGuard guard(self);
        if (!guard.valid()) {
            return ~uint64_t{0u};
        }
        std::string resolved;
        const char* path = translate_path(guard.state(), path_in, resolved, false);
        using Fn = uint64_t (VISE_GAME_CALL *)(FiDeviceObject*, const char*, void*, void*);
        auto fn = reinterpret_cast<Fn>(guard.state()->orig_vtable[fi_slot::kFindFileBeginEx]);
        return fn ? fn(guard.local_device(), path, out_data, filter) : ~uint64_t{0u};
    }

    // Slot 36 (+0x120): uint64_t FindFileBegin(this, const char* path, void* outData)
    static uint64_t VISE_GAME_CALL slot_find_file_begin(FiDeviceObject* self,
                                         const char* path_in,
                                         void* out_data) {
        SlotGuard guard(self);
        if (!guard.valid()) {
            return ~uint64_t{0u};
        }
        std::string resolved;
        const char* path = translate_path(guard.state(), path_in, resolved, false);
        using Fn = uint64_t (VISE_GAME_CALL *)(FiDeviceObject*, const char*, void*);
        auto fn = reinterpret_cast<Fn>(guard.state()->orig_vtable[fi_slot::kFindFileBegin]);
        return fn ? fn(guard.local_device(), path, out_data) : ~uint64_t{0u};
    }

    // Slot 40 (+0x140): const char* FixRelativeName(this, char* dest, int destSize, const char* src)
    static const char* VISE_GAME_CALL slot_fix_relative_name(FiDeviceObject* self,
                                              char* dest,
                                              int32_t dest_size,
                                              const char* src) {
        SlotGuard guard(self);
        if (!guard.valid()) {
            return dest;
        }
        std::string resolved;
        bool rewritten = false;
        const char* path = translate_path(guard.state(), src, resolved, false, &rewritten);
        if (rewritten && dest != nullptr && dest_size > 0 && path != nullptr) {
            const std::size_t cap = static_cast<std::size_t>(dest_size - 1);
            const std::size_t len = std::min(std::strlen(path), cap);
            std::memmove(dest, path, len);
            dest[len] = '\0';
            return dest;
        }
        using Fn = const char* (VISE_GAME_CALL *)(FiDeviceObject*, char*, int32_t, const char*);
        auto fn = reinterpret_cast<Fn>(guard.state()->orig_vtable[fi_slot::kFixRelativeName]);
        return fn ? fn(guard.local_device(), dest, dest_size, path) : dest;
    }

    // Slot 45 (+0x168): uint32_t GetAttributes(this, const char* filename)
    static uint32_t VISE_GAME_CALL slot_get_attributes(FiDeviceObject* self, const char* filename) {
        SlotGuard guard(self);
        if (!guard.valid()) {
            return 0xFFFFFFFFu;
        }
        std::string resolved;
        const char* path = translate_path(guard.state(), filename, resolved, false);
        using Fn = uint32_t (VISE_GAME_CALL *)(FiDeviceObject*, const char*);
        auto fn = reinterpret_cast<Fn>(guard.state()->orig_vtable[fi_slot::kGetAttributes]);
        return fn ? fn(guard.local_device(), path) : 0xFFFFFFFFu;
    }

    // Slot 46 (+0x170): bool SetAttributes(this, const char* filename, uint32_t attrs)
    static uint8_t VISE_GAME_CALL slot_set_attributes(FiDeviceObject* self,
                                       const char* filename,
                                       uint32_t attrs) {
        SlotGuard guard(self);
        if (!guard.valid()) {
            return 0u;
        }
        std::string resolved;
        const char* path = translate_path(guard.state(), filename, resolved, false);
        using Fn = uint8_t (VISE_GAME_CALL *)(FiDeviceObject*, const char*, uint32_t);
        auto fn = reinterpret_cast<Fn>(guard.state()->orig_vtable[fi_slot::kSetAttributes]);
        return fn ? fn(guard.local_device(), path, attrs) : 0u;
    }

    // Slot 62 (+0x1F0): const char* GetDebugName(this)
    static const char* VISE_GAME_CALL slot_get_debug_name(FiDeviceObject* /*self*/) noexcept {
        return "ViseVfs";
    }

    FiDeviceObject device_{};
    mutable std::mutex instance_mutex_;
    std::vector<std::unique_ptr<VtableArray>> published_vtables_;
    std::shared_ptr<BindingState> active_state_;
    std::shared_ptr<BindingState> draining_state_;
    std::atomic<bool> bound_{false};
};

} // namespace vise_vfs
