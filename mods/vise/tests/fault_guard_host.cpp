// Who gets a fault when a guarded callback calls a host function that recovers from faults itself: VISE's signal handler comes before the host's.

#include "host_faults.hpp"

#include <vise/fault_guard.hpp>
#include <vise/fiber_scheduler.hpp>

#include <array>
#include <atomic>
#include <csetjmp>
#include <csignal>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <thread>
#include <ucontext.h>

namespace {

thread_local sigjmp_buf* g_host_guard = nullptr;
thread_local int* g_host_sigill_emulated = nullptr;
thread_local std::size_t g_host_sigill_advance = 0;
thread_local bool g_host_sigill_nested_read = false;
thread_local int* g_host_sigill_nested_recovered = nullptr;

bool host_call(void (*body)(void*)) noexcept;
void read_null(void*);

void host_handler(int sig, siginfo_t*, void* uctx)
{
    if (sig == SIGILL && g_host_sigill_emulated != nullptr) {
        if (g_host_sigill_nested_read) {
            // Simulate PengVIn's console_insn::read_code / zero_lines taking a nested guarded
            // read SIGSEGV inside the SIGILL handler while VISE's invoke_guarded is active.
            if (!host_call(&read_null) && g_host_sigill_nested_recovered != nullptr)
                ++(*g_host_sigill_nested_recovered);
        }
        ++(*g_host_sigill_emulated);
#if defined(__x86_64__)
        if (g_host_sigill_advance != 0u && uctx != nullptr) {
            auto* uc = static_cast<ucontext_t*>(uctx);
            uc->uc_mcontext.gregs[REG_RIP] += static_cast<greg_t>(g_host_sigill_advance);
        }
#else
        (void)uctx;
#endif
        return;
    }
    if (g_host_guard)
        siglongjmp(*g_host_guard, 1);
    std::signal(sig, SIG_DFL);
}

void read_null(void*)
{
    // Prevent the compiler from hoisting this faulting volatile load above preceding non-volatile
    // stores in callers (which would be skipped when siglongjmp unwinds out of the signal handler).
    std::atomic_signal_fence(std::memory_order_seq_cst);
    const volatile int* nowhere = reinterpret_cast<const volatile int*>(8);
    (void)*nowhere;
}

// The host's side: false after a fault in `body`.
bool host_call(void (*body)(void*)) noexcept
{
    sigjmp_buf env;
    sigjmp_buf* const before = g_host_guard;
    g_host_guard = &env;
    const bool ok = sigsetjmp(env, 1) == 0;
    if (ok)
        body(nullptr);
    g_host_guard = before;
    return ok;
}

// The host's table, as PengVIn's: each call is stopped by a fault inside it.
bool host_invoke(uint64_t hash, const uint64_t*, size_t, uint64_t*, size_t)
{
    return host_call(reinterpret_cast<void (*)(void*)>(static_cast<uintptr_t>(hash)));
}
bool host_run_guarded(uintptr_t, pengvin_guarded_fn, uintptr_t, uint32_t*, uintptr_t*) { return host_call(&read_null); }
bool host_read(uintptr_t, uint8_t*, size_t) { return host_call(&read_null); }
bool host_write(uintptr_t, const uint8_t*, size_t) { return host_call(&read_null); }
bool host_is_readable(uintptr_t, size_t) { return host_call(&read_null); }
bool host_patch_live(uintptr_t, uintptr_t, const uint8_t*, const uint8_t*, size_t) { return host_call(&read_null); }

const pengvin_host_api_t* host(uint32_t size = sizeof(pengvin_host_api_t))
{
    pengvin_host_api_t h{};
    h.size = size;
    h.title_base = 0x140000000;
    h.natives.invoke = &host_invoke;
    h.memory.read = &host_read;
    h.memory.write = &host_write;
    h.memory.is_readable = &host_is_readable;
    h.memory_ext.run_guarded = &host_run_guarded;
    h.memory_ext.patch_live = &host_patch_live;
    return pengvin_vise_host_catching_faults(&h);
}
bool call_native(const pengvin_host_api_t* h, void (*native)(void*))
{
    return h->natives.invoke(reinterpret_cast<uintptr_t>(native), nullptr, 0, nullptr, 0);
}

struct Seen {
    int faults_from_host = 0;
    bool went_on = false;
    bool inner_faulted = false;
};

void tick(void* user)
{
    auto& seen = *static_cast<Seen*>(user);
    const pengvin_host_api_t* const h = host();
    uint8_t byte = 0;
    for (int i = 0; i < 2; ++i) {
        seen.faults_from_host += !call_native(h, &read_null);
        seen.faults_from_host += !h->memory.read(8, &byte, 1);
        seen.faults_from_host += !h->memory.write(8, &byte, 1);
        seen.faults_from_host += !h->memory.is_readable(8, 1);
        seen.faults_from_host += !h->memory_ext.run_guarded(0, nullptr, 0, nullptr, nullptr);
        seen.faults_from_host += !h->memory_ext.patch_live(0, 8, nullptr, nullptr, 1);
    }
    seen.went_on = true;
}

void tick_faults_after_a_call(void* user)
{
    tick(user);
    read_null(nullptr);
}

Seen* g_seen = nullptr;

// A native that calls a function VISE hooks, whose detour faults.
void native_with_a_hook(void*) { g_seen->inner_faulted = vise::core::invoke_guarded(&read_null, nullptr).faulted; }

void tick_with_a_hook(void* user)
{
    g_seen = static_cast<Seen*>(user);
    g_seen->went_on = call_native(host(), &native_with_a_hook);
}

// The same, but the detour calls a native that faults, and then faults itself.
void detour_calls_a_native(void*)
{
    g_seen->faults_from_host += !call_native(host(), &read_null);
    read_null(nullptr);
}
void native_with_a_nested_call(void*)
{
    g_seen->inner_faulted = vise::core::invoke_guarded(&detour_calls_a_native, nullptr).faulted;
    read_null(nullptr);
}

void tick_with_a_nested_call(void* user)
{
    g_seen = static_cast<Seen*>(user);
    g_seen->faults_from_host += !call_native(host(), &native_with_a_nested_call);
    g_seen->went_on = true;
    read_null(nullptr);
}

void nothing(void*) {}

struct FiberTestState {
    int id = 0;
    int yields_before_action = 1;
    bool fault_after_yield = false;
    int ticks_seen = 0;
    bool finished_body = false;
    bool guard_caught_fault = false;
    std::uint32_t guard_code = 0;
};

void guarded_fiber_body(void* user)
{
    auto& st = *static_cast<FiberTestState*>(user);
    for (int i = 0; i < st.yields_before_action; ++i) {
        ++st.ticks_seen;
        (void)vise::core::FiberScheduler::yield_ms(0.0);
    }
    ++st.ticks_seen;
    if (st.fault_after_yield)
        read_null(nullptr);
    st.finished_body = true;
}

void guarded_fiber_entry(void* user)
{
    auto& st = *static_cast<FiberTestState*>(user);
    const auto report = vise::core::invoke_guarded(&guarded_fiber_body, user);
    st.guard_caught_fault = report.faulted;
    st.guard_code = report.exception_code;
}

void raise_sigill_trap(void*)
{
#if defined(__x86_64__)
    asm volatile("ud2");
#else
    (void)std::raise(SIGILL);
#endif
}

const char* test_yielded_fibers_do_not_hijack_host_faults()
{
    vise::core::FiberScheduler sched;
    std::array<FiberTestState, 5> states{};
    for (std::size_t i = 0; i < states.size(); ++i) {
        states[i].id = static_cast<int>(i);
        states[i].yields_before_action = 1;
        vise_handle_t handle{};
        if (sched.spawn(&guarded_fiber_entry, &states[i], &handle) != VISE_OK)
            return "failed to spawn guarded fiber";
    }

    if (sched.tick(0.016) != VISE_OK)
        return "first fiber tick failed";
    for (const auto& s : states) {
        if (s.ticks_seen != 1 || s.guard_caught_fault || s.finished_body)
            return "fiber did not yield cleanly on tick 1";
    }

    // Host fault AFTER FiberScheduler::tick() returned must reach the host handler, not any
    // yielded fiber's sigjmp_buf (which would jump back into FiberScheduler::tick's dead frame).
    if (host_call(&read_null))
        return "host SIGSEGV did not fault";
    if (host_call(&raise_sigill_trap))
        return "host SIGILL did not fault";

    for (const auto& s : states) {
        if (s.guard_caught_fault)
            return "yielded fiber hijacked host fault";
    }

    if (sched.tick(0.016) != VISE_OK)
        return "second fiber tick failed";
    if (sched.active_count() != 0u)
        return "fibers did not finish on tick 2";
    for (const auto& s : states) {
        if (s.ticks_seen != 2 || !s.finished_body || s.guard_caught_fault)
            return "fiber did not complete cleanly on tick 2";
    }
    return nullptr;
}

const char* test_fiber_fault_is_isolated()
{
    vise::core::FiberScheduler sched;
    FiberTestState bad{};
    bad.yields_before_action = 1;
    bad.fault_after_yield = true;
    FiberTestState good{};
    good.yields_before_action = 2;

    vise_handle_t h_bad{};
    vise_handle_t h_good{};
    if (sched.spawn(&guarded_fiber_entry, &bad, &h_bad) != VISE_OK ||
        sched.spawn(&guarded_fiber_entry, &good, &h_good) != VISE_OK)
        return "failed to spawn fibers";

    if (sched.tick(0.016) != VISE_OK)
        return "tick 1 failed";
    if (host_call(&read_null))
        return "host fault after tick 1 failed";

    if (sched.tick(0.016) != VISE_OK)
        return "tick 2 failed";
    if (!bad.guard_caught_fault || bad.guard_code != 0xC0000005u || bad.finished_body)
        return "faulting fiber did not isolate its own SIGSEGV";
    if (good.guard_caught_fault || good.ticks_seen != 2 || good.finished_body)
        return "sibling fiber was disturbed by faulting fiber";
    if (host_call(&read_null))
        return "host fault after tick 2 failed";

    if (sched.tick(0.016) != VISE_OK)
        return "tick 3 failed";
    if (!good.finished_body || good.guard_caught_fault || sched.active_count() != 0u)
        return "sibling fiber did not finish on tick 3";
    if (host_call(&read_null))
        return "host fault after tick 3 failed";
    return nullptr;
}

const char* test_fiber_fault_after_thread_migration()
{
    vise::core::FiberScheduler sched;
    FiberTestState st{};
    st.yields_before_action = 1;
    st.fault_after_yield = true;

    const char* err_a = nullptr;
    std::thread thread_a([&]() {
        vise_handle_t h{};
        if (sched.spawn(&guarded_fiber_entry, &st, &h) != VISE_OK) {
            err_a = "spawn failed on thread A";
            return;
        }
        if (sched.tick(0.016) != VISE_OK) {
            err_a = "tick 1 failed on thread A";
            return;
        }
        if (host_call(&read_null)) {
            err_a = "host fault on thread A was not delivered to host";
            return;
        }
    });
    thread_a.join();
    if (err_a)
        return err_a;
    if (st.ticks_seen != 1 || st.guard_caught_fault)
        return "fiber state wrong after thread A tick";

    const char* err_b = nullptr;
    std::thread thread_b([&]() {
        if (sched.tick(0.016) != VISE_OK) {
            err_b = "tick 2 failed on thread B";
            return;
        }
        if (host_call(&read_null)) {
            err_b = "host fault on thread B after fiber fault was not delivered to host";
            return;
        }
    });
    thread_b.join();
    if (err_b)
        return err_b;
    if (!st.guard_caught_fault || st.guard_code != 0xC0000005u || sched.active_count() != 0u)
        return "migrated fiber fault was not caught cleanly on thread B";
    return nullptr;
}

const char* test_canceled_yielded_fiber_leaves_no_dangling_guard()
{
    vise::core::FiberScheduler sched;
    FiberTestState st{};
    st.yields_before_action = 5;
    vise_handle_t h{};
    if (sched.spawn(&guarded_fiber_entry, &st, &h) != VISE_OK)
        return "spawn failed";
    if (sched.tick(0.016) != VISE_OK)
        return "tick failed";
    if (sched.cancel(h) != VISE_OK)
        return "cancel failed";
    // Fiber stack is now unmapped; host fault must not touch the destroyed fiber's guard frame.
    if (host_call(&read_null))
        return "host fault after cancel failed";
    return nullptr;
}

struct OuterTickCtx {
    vise::core::FiberScheduler* sched = nullptr;
    bool tick_ok = false;
};

void tick_inside_outer_guard(void* user)
{
    auto& ctx = *static_cast<OuterTickCtx*>(user);
    ctx.tick_ok = (ctx.sched->tick(0.016) == VISE_OK);
    read_null(nullptr);
}

const char* test_host_guard_preserved_across_fiber_tick()
{
    vise::core::FiberScheduler sched;
    FiberTestState st{};
    st.yields_before_action = 1;
    st.fault_after_yield = true;
    vise_handle_t h{};
    if (sched.spawn(&guarded_fiber_entry, &st, &h) != VISE_OK)
        return "spawn failed";

    OuterTickCtx ctx{&sched, false};
    const auto r1 = vise::core::invoke_guarded(&tick_inside_outer_guard, &ctx);
    if (!ctx.tick_ok)
        return "outer guard: tick 1 returned error";
    if (!r1.faulted)
        return "outer guard: r1 did not fault after fiber yield";
    if (st.guard_caught_fault)
        return "outer guard: fiber guard caught fault during tick 1";

    ctx.tick_ok = false;
    const auto r2 = vise::core::invoke_guarded(&tick_inside_outer_guard, &ctx);
    if (!ctx.tick_ok)
        return "outer guard: tick 2 returned error";
    if (!r2.faulted)
        return "outer guard: r2 did not fault after fiber fault";
    if (!st.guard_caught_fault)
        return "outer guard: fiber guard did not catch its own fault on tick 2";
    return nullptr;
}

#if defined(__x86_64__)
struct SigillProbe {
    const std::uint8_t* bytes = nullptr;
    void (*handler)(int, siginfo_t*, void*) = nullptr;
    int si_code = ILL_ILLOPN;
    int emulated_count = 0;
    bool nested_read = false;
    int nested_recovered = 0;
    bool fault_after = false;
};

void dispatch_synthetic_sigill(void* user)
{
    auto& probe = *static_cast<SigillProbe*>(user);
    siginfo_t info{};
    info.si_signo = SIGILL;
    info.si_code = probe.si_code;
    ucontext_t uc{};
    uc.uc_mcontext.gregs[REG_RIP] =
        static_cast<greg_t>(reinterpret_cast<std::uintptr_t>(probe.bytes));
    g_host_sigill_emulated = &probe.emulated_count;
    g_host_sigill_advance = 0;
    g_host_sigill_nested_read = probe.nested_read;
    g_host_sigill_nested_recovered = &probe.nested_recovered;
    probe.handler(SIGILL, &info, &uc);
    g_host_sigill_emulated = nullptr;
    g_host_sigill_nested_read = false;
    g_host_sigill_nested_recovered = nullptr;
    if (probe.fault_after)
        read_null(nullptr);
}

// Executes a real hardware #UD (`F2 66 0F AE 37`, 5 bytes) that both PengVIn's console_insn
// decoder and is_pengvin_console_insn_sigill recognize as clwb, so the kernel delivers a live
// SIGILL (with its real x86_64 si_code == ILL_ILLOPN) through fault_guard_signal_handler.
__attribute__((noinline)) void exec_live_console_sigill(void* user)
{
    int dummy = 0;
    auto* count = static_cast<int*>(user);
    g_host_sigill_emulated = count;
    g_host_sigill_advance = 5;
    g_host_sigill_nested_read = true;
    int nested = 0;
    g_host_sigill_nested_recovered = &nested;
    asm volatile(".byte 0xF2, 0x66, 0x0F, 0xAE, 0x37" : : "D"(&dummy) : "memory");
    g_host_sigill_emulated = nullptr;
    g_host_sigill_advance = 0;
    g_host_sigill_nested_read = false;
    g_host_sigill_nested_recovered = nullptr;
    if (nested != 1 && *count > 0)
        *count = -1;
}

const char* test_console_insn_sigill_chains_while_ud2_caught()
{
    struct sigaction current{};
    if (sigaction(SIGILL, nullptr, &current) != 0 || !(current.sa_flags & SA_SIGINFO) || !current.sa_sigaction)
        return "VISE SIGILL handler not installed";

    // Every opcode PengVIn's Order::Instructions emulates must pass through to the host handler
    // for both ILL_ILLOPN (what x86_64 Linux actually delivers on hardware #UD) and ILL_ILLOPC.
    const std::array<std::array<std::uint8_t, 8>, 12> console_opcodes = {{
        {0xF2, 0x0F, 0x78, 0xC1, 0x08, 0x04, 0x90, 0x90},       // insertq xmm0, xmm1, 8, 4
        {0xF2, 0x44, 0x0F, 0x78, 0xC1, 0x08, 0x04, 0x90},       // insertq xmm8, xmm1, 8, 4 (REX)
        {0xF2, 0x0F, 0x79, 0xC1, 0x90, 0x90, 0x90, 0x90},       // insertq xmm0, xmm1
        {0x66, 0x0F, 0x78, 0xC0, 0x08, 0x04, 0x90, 0x90},       // extrq xmm0, 8, 4
        {0x66, 0x41, 0x0F, 0x79, 0xC1, 0x90, 0x90, 0x90},       // extrq xmm0, xmm9 (REX)
        {0x0F, 0x01, 0xFC, 0x90, 0x90, 0x90, 0x90, 0x90},       // clzero
        {0x0F, 0x01, 0xFD, 0x90, 0x90, 0x90, 0x90, 0x90},       // rdpru
        {0x0F, 0x01, 0xFA, 0x90, 0x90, 0x90, 0x90, 0x90},       // monitorx
        {0x0F, 0x01, 0xFB, 0x90, 0x90, 0x90, 0x90, 0x90},       // mwaitx
        {0x66, 0x0F, 0xAE, 0x30, 0x90, 0x90, 0x90, 0x90},       // clwb [rax]
        {0x66, 0x41, 0x0F, 0xAE, 0x30, 0x90, 0x90, 0x90},       // clwb [r8]
        {0xF3, 0x41, 0x0F, 0xC7, 0xF8, 0x90, 0x90, 0x90},       // rdpid r8
    }};

    for (const int code : {ILL_ILLOPN, ILL_ILLOPC}) {
        for (const auto& op : console_opcodes) {
            SigillProbe probe{op.data(), current.sa_sigaction, code, 0, false, 0, false};
            const auto report = vise::core::invoke_guarded(&dispatch_synthetic_sigill, &probe);
            g_host_sigill_emulated = nullptr;
            if (report.faulted || probe.emulated_count != 1)
                return "console opcode SIGILL was swallowed instead of chained to host";
        }
    }

    // Chained SIGILL handler that triggers a nested host-recovered read SIGSEGV (as PengVIn's
    // console_insn::read_code does near a page boundary) must not be hijacked by VISE's active
    // invoke_guarded, and VISE's guard must remain intact afterward.
    {
        SigillProbe probe{console_opcodes[0].data(), current.sa_sigaction, ILL_ILLOPN, 0, true, 0, true};
        const auto report = vise::core::invoke_guarded(&dispatch_synthetic_sigill, &probe);
        g_host_sigill_emulated = nullptr;
        g_host_sigill_nested_read = false;
        g_host_sigill_nested_recovered = nullptr;
        if (probe.emulated_count != 1 || probe.nested_recovered != 1)
            return "nested host fault inside chained SIGILL handler was hijacked by VISE";
        if (!report.faulted || report.exception_code != 0xC0000005u)
            return "VISE invoke_guarded was not restored after chained SIGILL returned";
    }

    // Over-long (>15 bytes) 0x78 immediate form must not match.
    {
        const std::array<std::uint8_t, 16> overlong = {
            0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66,
            0x66, 0x66, 0xF2, 0x0F, 0x78, 0xC1, 0x08, 0x04,
        };
        SigillProbe probe{overlong.data(), current.sa_sigaction, ILL_ILLOPN, 0, false, 0, false};
        const auto report = vise::core::invoke_guarded(&dispatch_synthetic_sigill, &probe);
        g_host_sigill_emulated = nullptr;
        if (!report.faulted || report.exception_code != 0xC000001Du || probe.emulated_count != 0)
            return "overlong 0x78 opcode was not caught by fault_guard";
    }

    // Non-console illegal opcodes must still be caught by VISE's fault guard.
    const std::array<std::array<std::uint8_t, 8>, 5> real_illegal = {{
        {0x0F, 0x0B, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90},       // ud2
        {0x66, 0x0F, 0x78, 0xC8, 0x08, 0x04, 0x90, 0x90},       // 66 0F 78 /1 (not extrq /0)
        {0xF3, 0x0F, 0x78, 0xC0, 0x08, 0x04, 0x90, 0x90},       // F3 0F 78 (#UD)
        {0x66, 0x0F, 0xAE, 0xF0, 0x90, 0x90, 0x90, 0x90},       // 66 0F AE /6 reg (not clwb mem)
        {0x06, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90},       // invalid 1-byte opcode
    }};

    for (const auto& op : real_illegal) {
        SigillProbe probe{op.data(), current.sa_sigaction, ILL_ILLOPN, 0, false, 0, false};
        const auto report = vise::core::invoke_guarded(&dispatch_synthetic_sigill, &probe);
        g_host_sigill_emulated = nullptr;
        if (!report.faulted || report.exception_code != 0xC000001Du || probe.emulated_count != 0)
            return "non-console illegal opcode was not caught by fault_guard";
    }

    // Live kernel-delivered #UD for a console-insn encoding (with nested host read fault) inside
    // invoke_guarded must chain to the host handler and resume cleanly.
    int live_emulated = 0;
    const auto live_console = vise::core::invoke_guarded(&exec_live_console_sigill, &live_emulated);
    g_host_sigill_emulated = nullptr;
    g_host_sigill_advance = 0;
    g_host_sigill_nested_read = false;
    g_host_sigill_nested_recovered = nullptr;
    if (live_console.faulted)
        return "live kernel-delivered console-insn SIGILL was swallowed by fault_guard";
    if (live_emulated < 0)
        return "nested host read fault inside live kernel-delivered SIGILL was hijacked";

    // Live executed ud2 inside invoke_guarded must still be caught.
    const auto live = vise::core::invoke_guarded(&raise_sigill_trap, nullptr);
    if (!live.faulted || live.exception_code != 0xC000001Du)
        return "live ud2 was not caught by fault_guard";

    return nullptr;
}
#endif

} // namespace

extern "C" const char* vise_fault_guard_test(const char* name)
{
    // the host is there first
    static const bool installed = [] {
        struct sigaction sa{};
        sa.sa_sigaction = &host_handler;
        sa.sa_flags = SA_SIGINFO | SA_NODEFER | SA_ONSTACK;
        sigemptyset(&sa.sa_mask);
        sigaction(SIGSEGV, &sa, nullptr);
        sigaction(SIGILL, &sa, nullptr);
        (void)vise::core::invoke_guarded(&nothing, nullptr);
        return true;
    }();
    (void)installed;

    Seen seen;
    if (std::strcmp(name, "the_host_recovers_from_its_own_faults") == 0) {
        if (vise::core::invoke_guarded(&tick, &seen).faulted)
            return "VISE took the host's fault";
        return seen.faults_from_host == 12 && seen.went_on ? nullptr : "the callback did not go on after the faults";
    }
    if (std::strcmp(name, "vise_catches_the_callbacks_faults_after_it") == 0)
        return vise::core::invoke_guarded(&tick_faults_after_a_call, &seen).faulted && seen.went_on
                   ? nullptr
                   : "the callback's own fault was not caught";
    if (std::strcmp(name, "a_hook_the_title_calls_catches_its_own") == 0)
        return !vise::core::invoke_guarded(&tick_with_a_hook, &seen).faulted && seen.inner_faulted && seen.went_on
                   ? nullptr
                   : "the hook's fault was not caught where it happened";
    if (std::strcmp(name, "guards_inside_each_other_are_put_back") == 0)
        return vise::core::invoke_guarded(&tick_with_a_nested_call, &seen).faulted && seen.faults_from_host == 2 &&
                       seen.inner_faulted && seen.went_on
                   ? nullptr
                   : "a guard was not put back";
    if (std::strcmp(name, "an_older_hosts_table_stays_short") == 0) {
        const pengvin_host_api_t* const h = host(offsetof(pengvin_host_api_t, memory_ext));
        return h->size == offsetof(pengvin_host_api_t, memory_ext) && h->title_base == 0x140000000 && h->memory.read &&
                       h->memory.read != &host_read && !h->memory_ext.run_guarded && !h->memory_ext.patch_live
                   ? nullptr
                   : "the copy of the table is wrong";
    }
    if (std::strcmp(name, "yielded_fibers_do_not_hijack_host_faults") == 0)
        return test_yielded_fibers_do_not_hijack_host_faults();
    if (std::strcmp(name, "fiber_fault_is_isolated") == 0)
        return test_fiber_fault_is_isolated();
    if (std::strcmp(name, "fiber_fault_after_thread_migration") == 0)
        return test_fiber_fault_after_thread_migration();
    if (std::strcmp(name, "canceled_yielded_fiber_leaves_no_dangling_guard") == 0)
        return test_canceled_yielded_fiber_leaves_no_dangling_guard();
    if (std::strcmp(name, "host_guard_preserved_across_fiber_tick") == 0)
        return test_host_guard_preserved_across_fiber_tick();
#if defined(__x86_64__)
    if (std::strcmp(name, "console_insn_sigill_chains_while_ud2_caught") == 0)
        return test_console_insn_sigill_chains_while_ud2_caught();
#endif
    return "no such case";
}
