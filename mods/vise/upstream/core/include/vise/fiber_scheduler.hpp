#pragma once

#include <vise.h>

#include <array>
#include <cstddef>
#include <cstdint>

#if defined(__linux__)
#  include <ucontext.h>
#endif

namespace vise::core {

using FiberEntry = void (*)(void* user);

// Cooperative native script fiber scheduler for single-host-thread execution.
// Fibers execute in deterministic registration order during tick() and yield
// back to the host fiber via FiberScheduler::yield_ms().
//
// Notes:
// - Not thread-safe; spawn(), cancel(), tick(), clear(), and destruction must
//   occur on the owning host thread.
// - Canceling a suspended fiber destroys its native fiber/context immediately
//   without unwinding C++ stack frames; keep fiber-local state trivial or owned
//   outside the fiber stack when mid-flight cancellation is expected.
// - Supported on Windows (Win32 fibers) and Linux (ucontext + mmap stacks).
//   On other platforms, fiber operations return VISE_ERR_NOT_SUPPORTED.
class FiberScheduler {
public:
    static constexpr std::size_t max_fibers = 128;
    static constexpr double max_wait_ms = 60000.0;
    using FiberEntry = vise::core::FiberEntry;

    FiberScheduler() noexcept = default;
    ~FiberScheduler();

    FiberScheduler(const FiberScheduler&) = delete;
    FiberScheduler& operator=(const FiberScheduler&) = delete;
    FiberScheduler(FiberScheduler&&) = delete;
    FiberScheduler& operator=(FiberScheduler&&) = delete;

    // Allocates a generation-counted handle and creates a ready fiber.
    // On any error, *out_handle is zeroed (when out_handle is non-null).
    vise_status_t spawn(FiberEntry entry, void* user, vise_handle_t* out_handle) noexcept;

    // Cancels an active fiber. If called from inside the fiber's own execution,
    // marks it for deferred cleanup once it yields or returns to the scheduler;
    // otherwise destroys the fiber immediately.
    vise_status_t cancel(vise_handle_t handle) noexcept;

    // Advances waiting fiber timers by dt_seconds * 1000.0 and resumes every
    // ready fiber in registration order. Rejects re-entrant calls with
    // VISE_ERR_UNAVAILABLE and negative or non-finite dt_seconds with
    // VISE_ERR_INVALID_ARG.
    vise_status_t tick(double dt_seconds) noexcept;

    // Yields the currently running scheduled fiber for ms milliseconds
    // (0.0 <= ms <= max_wait_ms). yield_ms(0.0) yields until the next tick().
    // Returns VISE_ERR_UNAVAILABLE when called outside an active scheduled
    // fiber, or VISE_ERR_INVALID_ARG if ms is non-finite or out of range.
    static vise_status_t yield_ms(double ms) noexcept;

    std::size_t active_count() const noexcept;

#if defined(__linux__) || defined(PENGVIN_NATIVE)
    // PengVIn port: the scheduled fiber running on this thread, or null off one. The ViceHook
    // bridge's GetCurrentFiber.
    static const void* running_fiber() noexcept;
#endif

    // Destroys all non-running fibers safely. If called from inside a running
    // fiber, that fiber is marked for cancellation and destroyed once it yields
    // or returns to the scheduler.
    void clear() noexcept;

private:
#if defined(_WIN32) || defined(__linux__)
    friend struct FiberSchedulerBridge;

    enum class SlotState : uint8_t {
        empty = 0,
        ready,
        running,
        waiting,
        cancel_requested,
        finished,
    };

    struct Slot {
        FiberScheduler* scheduler = nullptr;
#if defined(_WIN32)
        void* fiber = nullptr;
#elif defined(__linux__)
        ucontext_t context{};
        void* stack_base = nullptr;
        std::size_t stack_mapping_size = 0;
#endif
        FiberEntry entry = nullptr;
        void* user = nullptr;
        uint32_t generation = 0;
        double wait_ms = 0.0;
        SlotState state = SlotState::empty;
    };

    Slot* find(vise_handle_t handle) noexcept;
    void destroy_slot(Slot& slot) noexcept;

    std::array<Slot, max_fibers> slots_{};
    std::array<vise_handle_t, max_fibers> order_{};
    std::size_t count_ = 0;
#if defined(_WIN32)
    void* host_fiber_ = nullptr;
    uint32_t host_thread_id_ = 0;
    bool converted_host_thread_ = false;
#elif defined(__linux__)
    ucontext_t host_context_{};
#endif
    bool ticking_ = false;
#endif
};

} // namespace vise::core
