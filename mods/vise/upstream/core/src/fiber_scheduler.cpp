#include <vise/fiber_scheduler.hpp>

#if defined(_WIN32) || defined(__linux__)

#if defined(_WIN32)
#  ifndef WIN32_LEAN_AND_MEAN
#    define WIN32_LEAN_AND_MEAN
#  endif
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <windows.h>
#elif defined(__linux__)
#  include <vise/fault_guard.hpp>
#  include <atomic>
#  include <cstdint>
#  include <sys/mman.h>
#  if defined(__x86_64__)
#    include <sys/syscall.h>
#  endif
#  include <unistd.h>
#endif

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <limits>

namespace vise::core {

#if defined(__linux__)
extern "C" {
static void vise_fiber_linux_trampoline();
}
#endif

struct FiberSchedulerBridge {
    static thread_local FiberScheduler::Slot* active_slot;

#if defined(_WIN32)
    static VOID WINAPI trampoline(LPVOID param)
    {
        auto* const slot = static_cast<FiberScheduler::Slot*>(param);
        try {
            slot->entry(slot->user);
        } catch (...) {
            // Isolate faulting fiber exceptions so they cannot unwind across the
            // Win32 fiber boundary and terminate the host process.
        }
        slot->state = FiberScheduler::SlotState::finished;

        // Returning from a Win32 fiber exits the thread; always switch back to
        // the host scheduler fiber so the slot can be deleted safely.
        for (;;) {
            SwitchToFiber(slot->scheduler->host_fiber_);
        }
    }

    static bool create_fiber(FiberScheduler::Slot& slot) noexcept
    {
        slot.fiber = CreateFiber(0u, &trampoline, &slot);
        return slot.fiber != nullptr;
    }

    static void destroy_fiber(FiberScheduler::Slot& slot) noexcept
    {
        if (slot.fiber != nullptr) {
            DeleteFiber(slot.fiber);
            slot.fiber = nullptr;
        }
    }

    static vise_status_t prepare_host(FiberScheduler& scheduler) noexcept
    {
        if (IsThreadAFiber() == FALSE) {
            void* const host = ConvertThreadToFiber(nullptr);
            if (host == nullptr)
                return VISE_ERR_INTERNAL;
            scheduler.host_fiber_ = host;
            scheduler.host_thread_id_ = static_cast<uint32_t>(GetCurrentThreadId());
            scheduler.converted_host_thread_ = true;
        } else {
            scheduler.host_fiber_ = GetCurrentFiber();
        }
        return VISE_OK;
    }

    static void cleanup_host(FiberScheduler& scheduler) noexcept
    {
        if (scheduler.converted_host_thread_ &&
            static_cast<uint32_t>(GetCurrentThreadId()) == scheduler.host_thread_id_ &&
            IsThreadAFiber() != FALSE &&
            GetCurrentFiber() == scheduler.host_fiber_) {
            ConvertFiberToThread();
        }

        scheduler.host_fiber_ = nullptr;
        scheduler.host_thread_id_ = 0;
        scheduler.converted_host_thread_ = false;
    }

    static void switch_to_fiber(FiberScheduler& scheduler, FiberScheduler::Slot& slot) noexcept
    {
        (void)scheduler;
        SwitchToFiber(slot.fiber);
    }

    static void switch_to_host(FiberScheduler::Slot& slot) noexcept
    {
        SwitchToFiber(slot.scheduler->host_fiber_);
    }

#elif defined(__linux__)
    static constexpr std::size_t kUsableStackBytes = 256u * 1024u;

    static void trampoline()
    {
        // Active slot is set by tick() before the initial swapcontext(), avoiding
        // 64-bit pointer truncation through makecontext() int varargs.
        auto* const slot = active_slot;
        try {
            slot->entry(slot->user);
        } catch (...) {
            // Isolate faulting fiber exceptions so they cannot unwind across the
            // ucontext/makecontext boundary and terminate the host process.
        }
        slot->state = FiberScheduler::SlotState::finished;

        // Defensively clear any remaining Linux fault guard on this thread before returning
        // to the host context so a terminating fiber can never leak a stale sigjmp_buf.
        const HostCatchesFaults clear_fiber_fault_guard;
        for (;;) {
            (void)::swapcontext(&slot->context, &slot->scheduler->host_context_);
        }
    }

    static bool create_fiber(FiberScheduler::Slot& slot) noexcept
    {
        const long raw_page_size = ::sysconf(_SC_PAGESIZE);
        const std::size_t page_size = (raw_page_size > 0)
            ? static_cast<std::size_t>(raw_page_size)
            : static_cast<std::size_t>(4096u);
        const std::size_t usable_size =
            ((kUsableStackBytes + page_size - 1u) / page_size) * page_size;
        const std::size_t total_size = page_size + usable_size;

        void* const base = ::mmap(
            nullptr, total_size, PROT_READ | PROT_WRITE,
            MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        if (base == MAP_FAILED)
            return false;

        // Place a PROT_NONE guard page at the low end of the downward-growing stack.
        if (::mprotect(base, page_size, PROT_NONE) != 0) {
            (void)::munmap(base, total_size);
            return false;
        }

        if (::getcontext(&slot.context) != 0) {
            (void)::munmap(base, total_size);
            return false;
        }

        slot.context.uc_stack.ss_sp = static_cast<unsigned char*>(base) + page_size;
        slot.context.uc_stack.ss_size = usable_size;
        slot.context.uc_stack.ss_flags = 0;
        slot.context.uc_link = nullptr;
        ::makecontext(&slot.context, &vise_fiber_linux_trampoline, 0);

        slot.stack_base = base;
        slot.stack_mapping_size = total_size;
        return true;
    }

    static void destroy_fiber(FiberScheduler::Slot& slot) noexcept
    {
        if (slot.stack_base != nullptr) {
            (void)::munmap(slot.stack_base, slot.stack_mapping_size);
            slot.stack_base = nullptr;
            slot.stack_mapping_size = 0;
        }
    }

    static vise_status_t prepare_host(FiberScheduler& scheduler) noexcept
    {
        (void)scheduler;
        return VISE_OK;
    }

    static void cleanup_host(FiberScheduler& scheduler) noexcept
    {
        (void)scheduler;
    }

    static void switch_to_fiber(FiberScheduler& scheduler, FiberScheduler::Slot& slot) noexcept
    {
        // Suspend any host-thread fault guard across the fiber turn and restore it on return.
        // Keeping tl_signal_guard null across swapcontext ensures each fiber has an isolated
        // guard chain and never leaks a yielded fiber's SignalGuardFrame onto the host thread.
        const HostCatchesFaults suspend_host_fault_guard;
#if defined(__x86_64__)
        // Swap Win64 TEB NtTib.StackBase (+0x08) / StackLimit (+0x10) onto the fiber stack so
        // title __chkstk probes the fiber stack instead of the OS thread's guard page.
        struct TebStackGuard {
            std::uintptr_t* tib = nullptr;
            std::uintptr_t prev_limit = 0;
            std::uintptr_t prev_base = 0;

            TebStackGuard(std::uintptr_t low, std::uintptr_t high) noexcept
            {
                if (low == 0u || high <= low)
                    return;
                constexpr long kArchGetGs = 0x1004;
                std::uintptr_t teb = 0;
                if (::syscall(SYS_arch_prctl, kArchGetGs, &teb) != 0 || teb == 0u)
                    return;
                auto* const p = reinterpret_cast<std::uintptr_t*>(teb);
                if (p[6] != teb)
                    return;
                tib = p;
                prev_base = p[1];
                prev_limit = p[2];
                p[2] = low;
                p[1] = high;
                std::atomic_signal_fence(std::memory_order_seq_cst);
            }

            ~TebStackGuard() noexcept
            {
                if (tib != nullptr) {
                    std::atomic_signal_fence(std::memory_order_seq_cst);
                    tib[2] = prev_limit;
                    tib[1] = prev_base;
                    std::atomic_signal_fence(std::memory_order_seq_cst);
                }
            }

            TebStackGuard(const TebStackGuard&) = delete;
            TebStackGuard& operator=(const TebStackGuard&) = delete;
        };

        const auto low = reinterpret_cast<std::uintptr_t>(slot.context.uc_stack.ss_sp);
        const auto high = low + slot.context.uc_stack.ss_size;
        TebStackGuard teb_guard(low, high);
#endif
        (void)::swapcontext(&scheduler.host_context_, &slot.context);
    }

    static void switch_to_host(FiberScheduler::Slot& slot) noexcept
    {
        // Detach this fiber's active fault-guard chain (e.g. Core::script_fiber_trampoline's
        // invoke_guarded frame) while yielded so signals on the host thread are never hijacked
        // into this fiber's sigjmp_buf, and reattach it onto whichever OS thread resumes us.
        const HostCatchesFaults suspend_fiber_fault_guard;
        (void)::swapcontext(&slot.context, &slot.scheduler->host_context_);
    }
#endif
};

#if defined(__linux__)
extern "C" {
static void vise_fiber_linux_trampoline()
{
    FiberSchedulerBridge::trampoline();
}
}
#endif

thread_local FiberScheduler::Slot* FiberSchedulerBridge::active_slot = nullptr;

#if defined(__linux__) || defined(PENGVIN_NATIVE)
const void* FiberScheduler::running_fiber() noexcept
{
    return FiberSchedulerBridge::active_slot;
}
#endif

FiberScheduler::~FiberScheduler()
{
    clear();
    FiberSchedulerBridge::cleanup_host(*this);
}

FiberScheduler::Slot* FiberScheduler::find(vise_handle_t handle) noexcept
{
    if (handle.id == 0u || handle.id > slots_.size())
        return nullptr;

    auto& slot = slots_[handle.id - 1u];
    if (slot.state == SlotState::empty || slot.generation != handle.generation)
        return nullptr;
    return &slot;
}

void FiberScheduler::destroy_slot(Slot& slot) noexcept
{
    FiberSchedulerBridge::destroy_fiber(slot);

    const auto id = static_cast<uint32_t>(&slot - slots_.data() + 1);
    const auto end = order_.begin() + static_cast<std::ptrdiff_t>(count_);
    const auto position = std::find_if(
        order_.begin(), end,
        [id](vise_handle_t handle) noexcept { return handle.id == id; });
    if (position != end) {
        std::move(position + 1, end, position);
        --count_;
    }

    const uint32_t generation = slot.generation;
    slot = Slot{};
    slot.generation = generation;
}

vise_status_t FiberScheduler::spawn(FiberEntry entry, void* user,
                                    vise_handle_t* out_handle) noexcept
{
    if (out_handle == nullptr)
        return VISE_ERR_INVALID_ARG;
    *out_handle = vise_handle_t{0u, 0u};

    if (entry == nullptr)
        return VISE_ERR_INVALID_ARG;

    Slot* available = nullptr;
    for (auto& slot : slots_) {
        // Retire an exhausted slot instead of wrapping generation and reusing old handles.
        if (slot.state == SlotState::empty &&
            slot.generation < std::numeric_limits<uint32_t>::max()) {
            available = &slot;
            break;
        }
    }

    if (available == nullptr)
        return VISE_ERR_OUT_OF_MEMORY;

    if (!FiberSchedulerBridge::create_fiber(*available))
        return VISE_ERR_OUT_OF_MEMORY;

    const auto id = static_cast<uint32_t>(available - slots_.data() + 1);
    const uint32_t generation = available->generation + 1u;

    available->scheduler = this;
    available->entry = entry;
    available->user = user;
    available->generation = generation;
    available->wait_ms = 0.0;
    available->state = SlotState::ready;

    const vise_handle_t handle{id, generation};
    order_[count_++] = handle;
    *out_handle = handle;
    return VISE_OK;
}

vise_status_t FiberScheduler::cancel(vise_handle_t handle) noexcept
{
    Slot* const slot = find(handle);
    if (slot == nullptr || slot->state == SlotState::cancel_requested)
        return VISE_ERR_NOT_FOUND;

    if (slot == FiberSchedulerBridge::active_slot || slot->state == SlotState::running) {
        slot->state = SlotState::cancel_requested;
        return VISE_OK;
    }

    destroy_slot(*slot);
    return VISE_OK;
}

vise_status_t FiberScheduler::tick(double dt_seconds) noexcept
{
    if (ticking_)
        return VISE_ERR_UNAVAILABLE;

    if (!std::isfinite(dt_seconds) || dt_seconds < 0.0)
        return VISE_ERR_INVALID_ARG;

    const vise_status_t host_status = FiberSchedulerBridge::prepare_host(*this);
    if (host_status != VISE_OK)
        return host_status;

    ticking_ = true;

    // destroy_slot() compacts order_ while this tick walks it, so keep a
    // copy of the live prefix only (0 .. count_).
    const std::size_t pending_count = count_;
    std::array<vise_handle_t, max_fibers> pending{};
    for (std::size_t i = 0; i < pending_count; ++i)
        pending[i] = order_[i];
    const double dt_ms = dt_seconds * 1000.0;

    for (std::size_t i = 0; i < pending_count; ++i) {
        Slot* const slot = find(pending[i]);
        if (slot == nullptr || slot->state != SlotState::waiting)
            continue;

        if (dt_ms >= slot->wait_ms) {
            slot->wait_ms = 0.0;
            slot->state = SlotState::ready;
        } else {
            slot->wait_ms -= dt_ms;
        }
    }

    for (std::size_t i = 0; i < pending_count; ++i) {
        Slot* const slot = find(pending[i]);
        if (slot == nullptr || slot->state != SlotState::ready)
            continue;

        slot->state = SlotState::running;
        Slot* const previous_active = FiberSchedulerBridge::active_slot;
        FiberSchedulerBridge::active_slot = slot;
        FiberSchedulerBridge::switch_to_fiber(*this, *slot);
        FiberSchedulerBridge::active_slot = previous_active;

        if (slot->state == SlotState::finished || slot->state == SlotState::cancel_requested)
            destroy_slot(*slot);
    }

    ticking_ = false;
    return VISE_OK;
}

vise_status_t FiberScheduler::yield_ms(double ms) noexcept
{
    Slot* const slot = FiberSchedulerBridge::active_slot;
    if (slot == nullptr)
        return VISE_ERR_UNAVAILABLE;

    if (!std::isfinite(ms) || ms < 0.0 || ms > max_wait_ms)
        return VISE_ERR_INVALID_ARG;

    slot->wait_ms = (ms == 0.0) ? 0.0 : ms;
    if (slot->state == SlotState::running)
        slot->state = SlotState::waiting;

    FiberSchedulerBridge::switch_to_host(*slot);
    return VISE_OK;
}

std::size_t FiberScheduler::active_count() const noexcept
{
    return count_;
}

void FiberScheduler::clear() noexcept
{
    for (auto& slot : slots_) {
        if (slot.state == SlotState::empty)
            continue;
        if (&slot == FiberSchedulerBridge::active_slot || slot.state == SlotState::running) {
            slot.state = SlotState::cancel_requested;
            continue;
        }
        destroy_slot(slot);
    }
}

} // namespace vise::core

#else

namespace vise::core {

FiberScheduler::~FiberScheduler() = default;

vise_status_t FiberScheduler::spawn(FiberEntry entry, void* user,
                                    vise_handle_t* out_handle) noexcept
{
    if (out_handle == nullptr)
        return VISE_ERR_INVALID_ARG;
    *out_handle = vise_handle_t{0u, 0u};

    if (entry == nullptr)
        return VISE_ERR_INVALID_ARG;

    (void)user;
    return VISE_ERR_NOT_SUPPORTED;
}

vise_status_t FiberScheduler::cancel(vise_handle_t handle) noexcept
{
    (void)handle;
    return VISE_ERR_NOT_SUPPORTED;
}

vise_status_t FiberScheduler::tick(double dt_seconds) noexcept
{
    (void)dt_seconds;
    return VISE_ERR_NOT_SUPPORTED;
}

vise_status_t FiberScheduler::yield_ms(double ms) noexcept
{
    (void)ms;
    return VISE_ERR_NOT_SUPPORTED;
}

std::size_t FiberScheduler::active_count() const noexcept
{
    return 0u;
}

void FiberScheduler::clear() noexcept
{
}

} // namespace vise::core

#endif
