// Regression test for FiberScheduler Win64 TEB stack-bound swapping on Linux x86_64.
// Spawns a dedicated pthread so ARCH_SET_GS never disturbs the Rust test harness thread.
#include <vise/fiber_scheduler.hpp>

#include <cstdint>
#include <cstring>
#include <stdexcept>
#include <string>
#include <thread>

#if defined(__linux__) && defined(__x86_64__)
#  include <sys/syscall.h>
#  include <unistd.h>
#endif

namespace {

#define CHECK(cond)                                                                  \
    do {                                                                             \
        if (!(cond)) {                                                               \
            return std::string(__FILE__ ":") + std::to_string(__LINE__) + ": " #cond; \
        }                                                                            \
    } while (0)

#if defined(__linux__) && defined(__x86_64__)

constexpr long kArchSetGs = 0x1001;
constexpr long kArchGetGs = 0x1004;

struct ProbeState {
    volatile std::uintptr_t* fake_tib = nullptr;
    std::uintptr_t orig_base = 0;
    std::uintptr_t orig_limit = 0;
    int step = 0;
    bool throw_on_resume = false;
    bool saw_swapped_1 = false;
    bool saw_swapped_2 = false;
    bool sp_inside_bounds_1 = false;
    bool sp_inside_bounds_2 = false;
};

void probe_fiber(void* user)
{
    auto* s = static_cast<ProbeState*>(user);
    volatile char stack_marker = 0;
    const std::uintptr_t sp = reinterpret_cast<std::uintptr_t>(&stack_marker);
    const std::uintptr_t base1 = s->fake_tib[1];
    const std::uintptr_t limit1 = s->fake_tib[2];
    s->saw_swapped_1 = (base1 != s->orig_base && limit1 != s->orig_limit && limit1 < base1);
    s->sp_inside_bounds_1 = (sp >= limit1 && sp < base1);
    s->step = 1;

    (void)vise::core::FiberScheduler::yield_ms(0.0);

    volatile char stack_marker2 = 0;
    const std::uintptr_t sp2 = reinterpret_cast<std::uintptr_t>(&stack_marker2);
    const std::uintptr_t base2 = s->fake_tib[1];
    const std::uintptr_t limit2 = s->fake_tib[2];
    s->saw_swapped_2 = (base2 == base1 && limit2 == limit1);
    s->sp_inside_bounds_2 = (sp2 >= limit2 && sp2 < base2);
    s->step = 2;

    if (s->throw_on_resume)
        throw std::runtime_error("test exception");
}

std::string run_on_worker_thread()
{
    constexpr std::uintptr_t kHostBase = 0x7fff00200000ull;
    constexpr std::uintptr_t kHostLimit = 0x7fff00100000ull;

    std::uintptr_t fake_tib[8] = {};
    const std::uintptr_t teb_addr = reinterpret_cast<std::uintptr_t>(fake_tib);
    fake_tib[1] = kHostBase;
    fake_tib[2] = kHostLimit;
    fake_tib[6] = teb_addr;

    if (::syscall(SYS_arch_prctl, kArchSetGs, teb_addr) != 0)
        return "ARCH_SET_GS failed";
    std::uintptr_t check_gs = 0;
    if (::syscall(SYS_arch_prctl, kArchGetGs, &check_gs) != 0 || check_gs != teb_addr)
        return "ARCH_GET_GS mismatch";

    // 1. Normal yield -> resume -> finish restores host bounds on every exit from the fiber.
    {
        vise::core::FiberScheduler sched;
        ProbeState s{};
        s.fake_tib = fake_tib;
        s.orig_base = kHostBase;
        s.orig_limit = kHostLimit;

        vise_handle_t handle{};
        CHECK(sched.spawn(&probe_fiber, &s, &handle) == VISE_OK);
        CHECK(handle.id != 0);

        CHECK(sched.tick(0.016) == VISE_OK);
        CHECK(s.step == 1);
        CHECK(s.saw_swapped_1);
        CHECK(s.sp_inside_bounds_1);
        CHECK(fake_tib[1] == kHostBase);
        CHECK(fake_tib[2] == kHostLimit);

        CHECK(sched.tick(0.016) == VISE_OK);
        CHECK(s.step == 2);
        CHECK(s.saw_swapped_2);
        CHECK(s.sp_inside_bounds_2);
        CHECK(fake_tib[1] == kHostBase);
        CHECK(fake_tib[2] == kHostLimit);
        CHECK(sched.active_count() == 0);
    }

    // 2. Caught C++ exception inside a fiber restores host bounds cleanly before slot destruction.
    {
        vise::core::FiberScheduler sched;
        ProbeState s{};
        s.fake_tib = fake_tib;
        s.orig_base = kHostBase;
        s.orig_limit = kHostLimit;
        s.throw_on_resume = true;

        vise_handle_t handle{};
        CHECK(sched.spawn(&probe_fiber, &s, &handle) == VISE_OK);
        CHECK(sched.tick(0.016) == VISE_OK);
        CHECK(fake_tib[1] == kHostBase && fake_tib[2] == kHostLimit);
        CHECK(sched.tick(0.016) == VISE_OK);
        CHECK(s.step == 2);
        CHECK(fake_tib[1] == kHostBase && fake_tib[2] == kHostLimit);
        CHECK(sched.active_count() == 0);
    }

    // 3. Mismatched TEB Self pointer safely leaves the memory untouched.
    {
        fake_tib[6] = teb_addr + 8;
        vise::core::FiberScheduler sched;
        ProbeState s{};
        s.fake_tib = fake_tib;
        s.orig_base = kHostBase;
        s.orig_limit = kHostLimit;

        vise_handle_t handle{};
        CHECK(sched.spawn(&probe_fiber, &s, &handle) == VISE_OK);
        CHECK(sched.tick(0.016) == VISE_OK);
        CHECK(s.step == 1);
        CHECK(!s.saw_swapped_1);
        CHECK(fake_tib[1] == kHostBase && fake_tib[2] == kHostLimit);
        CHECK(sched.tick(0.016) == VISE_OK);
        CHECK(fake_tib[1] == kHostBase && fake_tib[2] == kHostLimit);
    }

    (void)::syscall(SYS_arch_prctl, kArchSetGs, static_cast<std::uintptr_t>(0));
    return {};
}

#endif

thread_local std::string g_failure;

} // namespace

extern "C" const char* vise_fiber_scheduler_teb_test()
{
#if defined(__linux__) && defined(__x86_64__)
    std::string result;
    std::thread worker([&result]() { result = run_on_worker_thread(); });
    worker.join();
    g_failure = std::move(result);
    return g_failure.empty() ? nullptr : g_failure.c_str();
#else
    return nullptr;
#endif
}
