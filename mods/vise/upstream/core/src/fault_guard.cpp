#if defined(__linux__) && !defined(_GNU_SOURCE)
#  define _GNU_SOURCE
#endif

#include <vise/fault_guard.hpp>

#include <array>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>

#if defined(_WIN32) && defined(_MSC_VER)
#  ifndef WIN32_LEAN_AND_MEAN
#    define WIN32_LEAN_AND_MEAN
#  endif
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <malloc.h>
#  include <windows.h>
#  ifdef exception_code
#    undef exception_code
#  endif
#elif defined(__linux__)
#  include <atomic>
#  include <dlfcn.h>
#  include <mutex>
#  include <setjmp.h>
#  include <signal.h>
#  include <ucontext.h>
#  include <cstddef>
#  include <memory>
#  include <new>
#endif

namespace vise::core {
namespace {

struct CapturedFault {
    std::uint32_t exception_code = 0;
    std::uintptr_t exception_address = 0;
    std::uintptr_t fault_ip = 0;
    std::uint64_t fault_addr = 0;
    std::uint32_t access_type = 0;
    bool has_access_info = false;
};

#if defined(_WIN32) && defined(_MSC_VER)

static_assert(static_cast<std::uint32_t>(EXCEPTION_ACCESS_VIOLATION) == 0xC0000005u);
static_assert(static_cast<std::uint32_t>(EXCEPTION_IN_PAGE_ERROR) == 0xC0000006u);
static_assert(static_cast<std::uint32_t>(EXCEPTION_INT_DIVIDE_BY_ZERO) == 0xC0000094u);
static_assert(static_cast<std::uint32_t>(EXCEPTION_ILLEGAL_INSTRUCTION) == 0xC000001Du);
static_assert(static_cast<std::uint32_t>(EXCEPTION_STACK_OVERFLOW) == 0xC00000FDu);
static_assert(static_cast<std::uint32_t>(EXCEPTION_PRIV_INSTRUCTION) == 0xC0000096u);
static_assert(static_cast<std::uint32_t>(EXCEPTION_BREAKPOINT) == 0x80000003u);
static_assert(static_cast<std::uint32_t>(EXCEPTION_SINGLE_STEP) == 0x80000004u);

LONG seh_filter(EXCEPTION_POINTERS* info, CapturedFault* out) noexcept
{
    if (!info || !info->ExceptionRecord)
        return EXCEPTION_CONTINUE_SEARCH;

    const DWORD code = info->ExceptionRecord->ExceptionCode;
    if (code == EXCEPTION_BREAKPOINT || code == EXCEPTION_SINGLE_STEP)
        return EXCEPTION_CONTINUE_SEARCH;

    if (out) {
        out->exception_code = static_cast<std::uint32_t>(code);
        out->exception_address =
            reinterpret_cast<std::uintptr_t>(info->ExceptionRecord->ExceptionAddress);

        std::uintptr_t ip = out->exception_address;
        if (info->ContextRecord) {
#if defined(_M_AMD64) || defined(_M_X64)
            if (info->ContextRecord->Rip != 0u)
                ip = static_cast<std::uintptr_t>(info->ContextRecord->Rip);
#elif defined(_M_ARM64)
            if (info->ContextRecord->Pc != 0u)
                ip = static_cast<std::uintptr_t>(info->ContextRecord->Pc);
#elif defined(_M_IX86)
            if (info->ContextRecord->Eip != 0u)
                ip = static_cast<std::uintptr_t>(info->ContextRecord->Eip);
#endif
        }
        out->fault_ip = ip;

        if ((code == EXCEPTION_ACCESS_VIOLATION || code == EXCEPTION_IN_PAGE_ERROR) &&
            info->ExceptionRecord->NumberParameters >= 2u) {
            out->has_access_info = true;
            out->access_type =
                static_cast<std::uint32_t>(info->ExceptionRecord->ExceptionInformation[0]);
            out->fault_addr =
                static_cast<std::uint64_t>(info->ExceptionRecord->ExceptionInformation[1]);
        }
    }
    return EXCEPTION_EXECUTE_HANDLER;
}

// Isolated SEH helper containing no objects requiring C++ stack unwinding.
__declspec(noinline) bool invoke_seh_raw(GuardedFn fn, void* user, CapturedFault* out) noexcept
{
    __try {
        fn(user);
        return false;
    } __except (seh_filter(GetExceptionInformation(), out)) {
        return true;
    }
}

// Reserve enough stack below the guard page so KiUserExceptionDispatcher,
// RtlDispatchException (including extended AVX-512/AMX XSTATE contexts),
// seh_filter, and RtlUnwindEx can always run and unwind after
// EXCEPTION_STACK_OVERFLOW without hitting the uncommitted bottom page.
// Mirrors the 64 KiB alternate signal stack used on Linux.
constexpr ULONG kMinThreadStackGuaranteeBytes = 64u * 1024u;

// Cached per-thread (keyed by NT_TIB::StackBase so Win32 fiber switches on the
// same OS thread still validate their own stack) to avoid calling
// SetThreadStackGuarantee on every guarded call. Reset after a caught
// EXCEPTION_STACK_OVERFLOW so the next guarded call re-verifies the guard page.
thread_local const void* tl_stack_guaranteed_base = nullptr;

void ensure_thread_stack_guarantee() noexcept
{
    const auto* tib = reinterpret_cast<const NT_TIB*>(NtCurrentTeb());
    if (tib != nullptr && tib->StackBase == tl_stack_guaranteed_base)
        return;

    ULONG current = 0u;
    if (SetThreadStackGuarantee(&current) == 0)
        return;
    if (current >= kMinThreadStackGuaranteeBytes) {
        if (tib != nullptr)
            tl_stack_guaranteed_base = tib->StackBase;
        return;
    }

    ULONG desired = kMinThreadStackGuaranteeBytes;
    int stack_probe = 0;
    MEMORY_BASIC_INFORMATION mbi{};
    if (tib != nullptr &&
        VirtualQuery(&stack_probe, &mbi, sizeof(mbi)) != 0u) {
        const auto stack_base = reinterpret_cast<std::uintptr_t>(tib->StackBase);
        const auto alloc_base = reinterpret_cast<std::uintptr_t>(mbi.AllocationBase);
        if (stack_base > alloc_base) {
            const std::uintptr_t quarter = (stack_base - alloc_base) / 4u;
            if (quarter < static_cast<std::uintptr_t>(desired))
                desired = static_cast<ULONG>(quarter);
        }
    }

    if (desired == 0u || current >= desired) {
        if (current > 0u && tib != nullptr)
            tl_stack_guaranteed_base = tib->StackBase;
        return;
    }

    static constexpr std::array<ULONG, 3> kFallbacks = {
        64u * 1024u,
        32u * 1024u,
        16u * 1024u,
    };

    ULONG requested = desired;
    bool ok = (SetThreadStackGuarantee(&requested) != 0);
    if (!ok) {
        for (const ULONG fallback : kFallbacks) {
            if (fallback >= desired || fallback <= current)
                continue;
            requested = fallback;
            if (SetThreadStackGuarantee(&requested) != 0) {
                ok = true;
                break;
            }
        }
    }

    if (ok && tib != nullptr)
        tl_stack_guaranteed_base = tib->StackBase;
}

void copy_utf8_basename(const wchar_t* wide_path,
                        std::size_t wide_len,
                        std::array<char, 128>& out_name) noexcept
{
    out_name.fill('\0');
    if (!wide_path || wide_len == 0u)
        return;

    std::size_t base_start = 0u;
    for (std::size_t i = wide_len; i > 0u; --i) {
        const wchar_t ch = wide_path[i - 1u];
        if (ch == L'\\' || ch == L'/') {
            base_start = i;
            break;
        }
    }

    const wchar_t* base_ptr = wide_path + base_start;
    const std::size_t base_len = wide_len - base_start;
    if (base_len == 0u)
        return;

    const int max_direct = static_cast<int>(out_name.size() - 1u);
    const int direct_written = WideCharToMultiByte(
        CP_UTF8,
        0,
        base_ptr,
        static_cast<int>(base_len),
        out_name.data(),
        max_direct,
        nullptr,
        nullptr);
    if (direct_written > 0) {
        out_name[static_cast<std::size_t>(direct_written)] = '\0';
        return;
    }

    if (GetLastError() != ERROR_INSUFFICIENT_BUFFER) {
        out_name[0] = '\0';
        return;
    }

    std::array<char, 512> staging{};
    const int staged_written = WideCharToMultiByte(
        CP_UTF8,
        0,
        base_ptr,
        static_cast<int>(base_len),
        staging.data(),
        static_cast<int>(staging.size() - 1u),
        nullptr,
        nullptr);
    if (staged_written <= 0) {
        out_name[0] = '\0';
        return;
    }

    std::size_t copy_len = out_name.size() - 1u;
    const auto staged_size = static_cast<std::size_t>(staged_written);
    if (copy_len > staged_size)
        copy_len = staged_size;

    // Avoid splitting a multi-byte UTF-8 sequence when truncating.
    while (copy_len > 0u &&
           copy_len < staged_size &&
           (static_cast<unsigned char>(staging[copy_len]) & 0xC0u) == 0x80u) {
        --copy_len;
    }

    if (copy_len > 0u)
        std::memcpy(out_name.data(), staging.data(), copy_len);
    out_name[copy_len] = '\0';
}

void resolve_faulting_module(std::uintptr_t address, FaultReport& report) noexcept
{
    if (address == 0u)
        return;

    HMODULE module = nullptr;
    const BOOL found = GetModuleHandleExW(
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS |
            GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        reinterpret_cast<LPCWSTR>(address),
        &module);
    if (found == 0 || module == nullptr)
        return;

    const auto base = reinterpret_cast<std::uintptr_t>(module);
    report.module_base = static_cast<std::uint64_t>(base);
    if (address >= base)
        report.module_rva = static_cast<std::uint64_t>(address - base);

    std::array<wchar_t, 1024> path_buf{};
    const DWORD path_len = GetModuleFileNameW(
        module,
        path_buf.data(),
        static_cast<DWORD>(path_buf.size()));
    if (path_len == 0u)
        return;

    const std::size_t actual_len =
        (path_len >= path_buf.size()) ? (path_buf.size() - 1u) : static_cast<std::size_t>(path_len);
    path_buf[actual_len] = L'\0';
    copy_utf8_basename(path_buf.data(), actual_len, report.module_name);
}

#elif defined(__linux__)

struct SignalGuardFrame {
    sigjmp_buf env{};
    SignalGuardFrame* prev = nullptr;
    GuardedFn fn = nullptr;
    void* user = nullptr;
    volatile sig_atomic_t armed = 0;
    volatile int caught_signal = 0;
    volatile int caught_si_code = 0;
    volatile std::uintptr_t fault_ip = 0;
    volatile std::uintptr_t fault_addr = 0;
    volatile std::uint32_t access_type = 0;
    volatile bool has_access_info = false;
};

thread_local SignalGuardFrame* tl_signal_guard = nullptr;

std::once_flag g_signal_handlers_once;
struct sigaction g_prev_sigsegv{};
struct sigaction g_prev_sigbus{};
struct sigaction g_prev_sigill{};
struct sigaction g_prev_sigfpe{};

const struct sigaction* previous_sigaction_for(int sig) noexcept
{
    switch (sig) {
    case SIGSEGV: return &g_prev_sigsegv;
    case SIGBUS:  return &g_prev_sigbus;
    case SIGILL:  return &g_prev_sigill;
    case SIGFPE:  return &g_prev_sigfpe;
    default:      return nullptr;
    }
}

std::uint32_t map_posix_signal_to_code(int sig, int si_code) noexcept
{
    switch (sig) {
    case SIGSEGV: return 0xC0000005u;
    case SIGBUS:  return 0xC0000006u;
    case SIGILL:  return 0xC000001Du;
    case SIGFPE:
        switch (si_code) {
        case FPE_INTDIV: return 0xC0000094u;
        case FPE_INTOVF: return 0xC0000095u;
        case FPE_FLTDIV: return 0xC000008Eu;
        case FPE_FLTOVF: return 0xC0000091u;
        case FPE_FLTUND: return 0xC0000093u;
        case FPE_FLTRES: return 0xC000008Fu;
        case FPE_FLTINV: return 0xC0000090u;
        default:         return 0xC0000094u;
        }
    default:
        return static_cast<std::uint32_t>(sig);
    }
}

#if defined(__x86_64__)
// Matches the console-only x86_64 opcodes that PengVIn's Order::Instructions handler emulates on
// SIGILL (clzero, rdpru, monitorx, mwaitx, SSE4a extrq/insertq, clwb, rdpid). Never matches ud2
// (0F 0B) so genuine trap/illegal-opcode faults in plugins are still isolated by invoke_guarded.
// Note: Linux x86_64 delivers hardware #UD with si_code == ILL_ILLOPN (not ILL_ILLOPC), so accept
// any kernel-generated si_code > 0 matching PengVIn's console_insn handler. As with write-watch
// chaining below, if PengVIn declines a chained console opcode (e.g. clzero on an unwritable
// address), execution falls through to PengVIn's fault router rather than returning to this guard.
bool is_pengvin_console_insn_sigill(int sig, const siginfo_t* info, const void* uctx) noexcept
{
    if (sig != SIGILL || info == nullptr || uctx == nullptr || info->si_code <= 0)
        return false;

    const auto* uc = static_cast<const ucontext_t*>(uctx);
    const auto rip = static_cast<std::uintptr_t>(uc->uc_mcontext.gregs[REG_RIP]);
    if (rip == 0u)
        return false;

    const auto* const code = reinterpret_cast<const std::uint8_t*>(rip);
    bool p66 = false;
    bool pf3 = false;
    std::uint8_t rep = 0u;
    std::size_t i = 0u;
    // Bound prefix scan to 12 bytes so code[i..i+2] stays within x86_64's 15-byte instruction limit.
    while (i < 12u) {
        const std::uint8_t b = code[i];
        if (b == 0x66u) {
            p66 = true;
        } else if (b == 0xF2u) {
            rep = 0xF2u;
        } else if (b == 0xF3u) {
            pf3 = true;
            rep = 0xF3u;
        } else if (b == 0x2Eu || b == 0x3Eu || b == 0x26u || b == 0x36u ||
                   b == 0x64u || b == 0x65u || b == 0x67u) {
            // Segment / address-size legacy override prefixes.
        } else if (b >= 0x40u && b <= 0x4Fu) {
            // REX prefix directly preceding the escape byte.
        } else {
            break;
        }
        ++i;
    }

    if (code[i] != 0x0Fu)
        return false;

    const std::uint8_t op = code[i + 1u];
    switch (op) {
    case 0x01u: {
        const std::uint8_t modrm = code[i + 2u];
        return modrm == 0xFAu || modrm == 0xFBu || modrm == 0xFCu || modrm == 0xFDu;
    }
    case 0x78u:
    case 0x79u: {
        // Immediate forms (0x78) take two imm8 bytes (total length i + 5 <= 15).
        if (op == 0x78u && i > 10u)
            return false;
        if (!(rep == 0xF2u || (rep == 0u && p66)))
            return false;
        const std::uint8_t modrm = code[i + 2u];
        if ((modrm >> 6u) != 3u)
            return false;
        if (op == 0x78u && rep != 0xF2u && ((modrm >> 3u) & 7u) != 0u)
            return false;
        return true;
    }
    case 0xAEu: {
        if (!p66)
            return false;
        const std::uint8_t modrm = code[i + 2u];
        return ((modrm >> 3u) & 7u) == 6u && (modrm >> 6u) != 3u;
    }
    case 0xC7u: {
        if (!pf3)
            return false;
        const std::uint8_t modrm = code[i + 2u];
        return ((modrm >> 3u) & 7u) == 7u && (modrm >> 6u) == 3u;
    }
    default:
        return false;
    }
}
#endif

void fault_guard_signal_handler(int sig, siginfo_t* info, void* uctx)
{
    // Never swallow PengVIn's write-watch faults (SIGSEGV/SEGV_ACCERR or SIGBUS/BUS_ADRERR with
    // write bit) or emulated console-instruction SIGILLs: chain straight to PengVIn's signal
    // router so it can record the write / emulate the instruction and resume execution.
    bool chain_to_pengvin = false;
#if defined(__x86_64__)
    if (info != nullptr && uctx != nullptr && info->si_code > 0) {
        const auto* uc = static_cast<const ucontext_t*>(uctx);
        const bool is_write = (static_cast<std::uint64_t>(uc->uc_mcontext.gregs[REG_ERR]) & 0x2u) != 0u;
        if (is_write && ((sig == SIGSEGV && info->si_code == SEGV_ACCERR) ||
                         (sig == SIGBUS && info->si_code == BUS_ADRERR))) {
            chain_to_pengvin = true;
        } else if (is_pengvin_console_insn_sigill(sig, info, uctx)) {
            chain_to_pengvin = true;
        }
    }
#endif
    if (!chain_to_pengvin && tl_signal_guard != nullptr && tl_signal_guard->armed != 0) {
        SignalGuardFrame* frame = tl_signal_guard;
        frame->armed = 0;
        tl_signal_guard = frame->prev;
        frame->caught_signal = sig;
        frame->caught_si_code = info ? info->si_code : 0;

        const std::uintptr_t addr =
            info ? reinterpret_cast<std::uintptr_t>(info->si_addr) : 0u;
        frame->fault_addr = addr;

        std::uintptr_t ip = addr;
        std::uint32_t access = fault_access_read;
        if (uctx != nullptr) {
            const auto* uc = static_cast<const ucontext_t*>(uctx);
#if defined(__x86_64__)
            ip = static_cast<std::uintptr_t>(uc->uc_mcontext.gregs[REG_RIP]);
            const auto err = static_cast<std::uint64_t>(uc->uc_mcontext.gregs[REG_ERR]);
            if ((err & 0x10u) != 0u)
                access = fault_access_dep;
            else if ((err & 0x2u) != 0u)
                access = fault_access_write;
            else
                access = fault_access_read;
#elif defined(__aarch64__)
            ip = static_cast<std::uintptr_t>(uc->uc_mcontext.pc);
#elif defined(__i386__)
            ip = static_cast<std::uintptr_t>(uc->uc_mcontext.gregs[REG_EIP]);
#else
            (void)uc;
#endif
        }
        frame->fault_ip = ip;
        if (sig == SIGSEGV || sig == SIGBUS) {
            frame->has_access_info = true;
            frame->access_type = access;
        } else {
            frame->has_access_info = false;
            frame->access_type = 0u;
        }
        siglongjmp(frame->env, 1);
    }

    // Fault happened outside a guarded block (or must be handled by PengVIn first): chain to any
    // prior handler with VISE's guard suspended so nested guarded reads/writes inside the prior
    // handler (such as PengVIn's console_insn read_code/zero_lines) are never hijacked out of
    // PengVIn's fault router.
    const struct sigaction* prev = previous_sigaction_for(sig);
    if (prev != nullptr) {
        if ((prev->sa_flags & SA_SIGINFO) != 0 && prev->sa_sigaction != nullptr) {
            SignalGuardFrame* const saved_guard = tl_signal_guard;
            tl_signal_guard = nullptr;
            std::atomic_signal_fence(std::memory_order_seq_cst);
            prev->sa_sigaction(sig, info, uctx);
            std::atomic_signal_fence(std::memory_order_seq_cst);
            tl_signal_guard = saved_guard;
            return;
        }
        if (prev->sa_handler == SIG_IGN)
            return;
        if (prev->sa_handler != SIG_DFL && prev->sa_handler != nullptr) {
            SignalGuardFrame* const saved_guard = tl_signal_guard;
            tl_signal_guard = nullptr;
            std::atomic_signal_fence(std::memory_order_seq_cst);
            prev->sa_handler(sig);
            std::atomic_signal_fence(std::memory_order_seq_cst);
            tl_signal_guard = saved_guard;
            return;
        }
    }

    struct sigaction dfl{};
    dfl.sa_handler = SIG_DFL;
    sigemptyset(&dfl.sa_mask);
    (void)sigaction(sig, &dfl, nullptr);
    (void)raise(sig);
}

// A stack overflow leaves no stack to run the handler on, so each guarded thread
// gets one of its own. A thread that already has one (ASan sets one) keeps it.
struct SignalStack {
    static constexpr std::size_t size = 64u * 1024u;
    std::unique_ptr<std::byte[]> memory;

    SignalStack() noexcept
    {
        stack_t current{};
        if (sigaltstack(nullptr, &current) != 0 || (current.ss_flags & SS_DISABLE) == 0)
            return;
        memory.reset(new (std::nothrow) std::byte[size]);
        if (!memory)
            return;
        stack_t mine{};
        mine.ss_sp = memory.get();
        mine.ss_size = size;
        if (sigaltstack(&mine, nullptr) != 0)
            memory.reset();
    }

    ~SignalStack()
    {
        stack_t current{};
        if (memory && sigaltstack(nullptr, &current) == 0 && current.ss_sp == memory.get()) {
            stack_t off{};
            off.ss_flags = SS_DISABLE;
            (void)sigaltstack(&off, nullptr);
        }
    }
};

void install_signal_guard_handlers() noexcept
{
    std::call_once(g_signal_handlers_once, []() noexcept {
        const int sigs[4] = {SIGSEGV, SIGBUS, SIGILL, SIGFPE};
        struct sigaction* prevs[4] = {&g_prev_sigsegv, &g_prev_sigbus, &g_prev_sigill, &g_prev_sigfpe};
        for (int i = 0; i < 4; ++i) {
            struct sigaction old{};
            if (sigaction(sigs[i], nullptr, &old) != 0) continue;
            *prevs[i] = old;
            struct sigaction sa{};
            sa.sa_sigaction = &fault_guard_signal_handler;
            sa.sa_mask = old.sa_mask;
            sa.sa_flags = SA_SIGINFO | SA_ONSTACK | SA_NODEFER | (old.sa_flags & SA_RESTART);
            (void)sigaction(sigs[i], &sa, nullptr);
        }
    });
}

#if defined(__GNUC__) && !defined(__clang__)
#  define VISE_POSIX_NOIPA __attribute__((noinline, noipa))
#else
#  define VISE_POSIX_NOIPA __attribute__((noinline))
#endif

// Access thread_local tl_signal_guard through noinline/noipa helpers so GCC/Clang cannot cache
// the starting OS thread's TLS address across ucontext fiber yields/resumes or sigsetjmp.
VISE_POSIX_NOIPA SignalGuardFrame* current_signal_guard() noexcept
{
#if defined(__clang__)
    asm volatile("" ::: "memory");
#endif
    return tl_signal_guard;
}

VISE_POSIX_NOIPA void set_signal_guard(SignalGuardFrame* frame) noexcept
{
    std::atomic_signal_fence(std::memory_order_seq_cst);
    tl_signal_guard = frame;
    std::atomic_signal_fence(std::memory_order_seq_cst);
#if defined(__clang__)
    asm volatile("" ::: "memory");
#endif
}

// Keep sigsetjmp isolated in a zero-argument, zero-local leaf frame with noipa
// so GCC -O3 cannot hoist locals or perform IPA across sigsetjmp/siglongjmp
// (eliminates both GCC -Wclobbered and C++20 -Wvolatile).
VISE_POSIX_NOIPA bool invoke_posix_trampoline() noexcept
{
    if (sigsetjmp(current_signal_guard()->env, 1) == 0) {
        SignalGuardFrame* const frame = current_signal_guard();
        std::atomic_signal_fence(std::memory_order_seq_cst);
        frame->armed = 1;
        std::atomic_signal_fence(std::memory_order_seq_cst);
        frame->fn(frame->user);
        std::atomic_signal_fence(std::memory_order_seq_cst);
        frame->armed = 0;
        std::atomic_signal_fence(std::memory_order_seq_cst);
        return false;
    }
    return true;
}

VISE_POSIX_NOIPA bool invoke_posix_raw(GuardedFn fn,
                                       void* user,
                                       CapturedFault* out) noexcept
{
    install_signal_guard_handlers();
    thread_local const SignalStack signal_stack;

    SignalGuardFrame frame{};
    frame.prev = current_signal_guard();
    frame.fn = fn;
    frame.user = user;
    set_signal_guard(&frame);

    const bool faulted = invoke_posix_trampoline();
    set_signal_guard(frame.prev);
    if (!faulted)
        return false;

    if (out != nullptr) {
        out->exception_code =
            map_posix_signal_to_code(frame.caught_signal, frame.caught_si_code);
        out->exception_address = frame.fault_ip;
        out->fault_ip = frame.fault_ip;
        out->fault_addr = static_cast<std::uint64_t>(frame.fault_addr);
        out->access_type = frame.access_type;
        out->has_access_info = frame.has_access_info;
    }
    return true;
}

void copy_cstr_basename(const char* path, std::array<char, 128>& out_name) noexcept
{
    out_name.fill('\0');
    if (!path || path[0] == '\0')
        return;

    const char* base = path;
    for (const char* p = path; *p != '\0'; ++p) {
        if (*p == '/' || *p == '\\')
            base = p + 1;
    }

    std::size_t len = std::strlen(base);
    if (len == 0u)
        return;

    const std::size_t max_copy = out_name.size() - 1u;
    if (len > max_copy) {
        len = max_copy;
        while (len > 0u && (static_cast<unsigned char>(base[len]) & 0xC0u) == 0x80u)
            --len;
    }
    if (len > 0u)
        std::memcpy(out_name.data(), base, len);
    out_name[len] = '\0';
}

void resolve_faulting_module(std::uintptr_t address, FaultReport& report) noexcept
{
    if (address == 0u)
        return;

    Dl_info dl_info{};
    if (dladdr(reinterpret_cast<const void*>(address), &dl_info) == 0)
        return;

    if (dl_info.dli_fbase != nullptr) {
        const auto base = reinterpret_cast<std::uintptr_t>(dl_info.dli_fbase);
        report.module_base = static_cast<std::uint64_t>(base);
        if (address >= base)
            report.module_rva = static_cast<std::uint64_t>(address - base);
    }
    if (dl_info.dli_fname != nullptr)
        copy_cstr_basename(dl_info.dli_fname, report.module_name);
}

#endif

class FixedTextWriter {
public:
    FixedTextWriter(char* data, std::size_t capacity) noexcept
        : data_(data), limit_(capacity > 0u ? capacity - 1u : 0u)
    {
    }

    void append(std::string_view text) noexcept
    {
        if (!data_ || text.empty() || len_ >= limit_)
            return;
        const std::size_t avail = limit_ - len_;
        const std::size_t count = text.size() < avail ? text.size() : avail;
        std::memcpy(data_ + len_, text.data(), count);
        len_ += count;
    }

    void push_back(char ch) noexcept
    {
        if (data_ && len_ < limit_)
            data_[len_++] = ch;
    }

    void append_hex_u32_fixed(std::uint32_t value) noexcept
    {
        static constexpr char digits[] = "0123456789ABCDEF";
        append("0x");
        for (std::size_t i = 0u; i < 8u; ++i) {
            const unsigned shift = static_cast<unsigned>((7u - i) * 4u);
            push_back(digits[(value >> shift) & 0x0Fu]);
        }
    }

    void append_hex_u64_fixed(std::uint64_t value) noexcept
    {
        static constexpr char digits[] = "0123456789ABCDEF";
        append("0x");
        for (std::size_t i = 0u; i < 16u; ++i) {
            const unsigned shift = static_cast<unsigned>((15u - i) * 4u);
            push_back(digits[(value >> shift) & 0x0Fu]);
        }
    }

    void append_hex_u64_compact(std::uint64_t value) noexcept
    {
        static constexpr char digits[] = "0123456789ABCDEF";
        append("0x");
        if (value == 0u) {
            push_back('0');
            return;
        }

        char buf[16]{};
        std::size_t count = 0u;
        while (value != 0u) {
            buf[count++] = digits[value & 0x0Fu];
            value >>= 4u;
        }
        while (count > 0u)
            push_back(buf[--count]);
    }

    std::size_t finish() noexcept
    {
        if (data_ && limit_ > 0u) {
            data_[len_] = '\0';
        } else if (data_) {
            data_[0] = '\0';
        }
        return len_;
    }

private:
    char* data_ = nullptr;
    std::size_t limit_ = 0u;
    std::size_t len_ = 0u;
};

const char* access_type_verb(std::uint32_t access_type) noexcept
{
    switch (access_type) {
    case fault_access_read:  return "reading";
    case fault_access_write: return "writing";
    case fault_access_dep:   return "executing (DEP)";
    default:                 return "accessing";
    }
}

} // namespace

#if defined(__linux__)
HostCatchesFaults::HostCatchesFaults() noexcept : held_(current_signal_guard())
{
    set_signal_guard(nullptr);
}

HostCatchesFaults::~HostCatchesFaults()
{
    set_signal_guard(static_cast<SignalGuardFrame*>(held_));
}
#else
HostCatchesFaults::HostCatchesFaults() noexcept = default;
HostCatchesFaults::~HostCatchesFaults() = default;
#endif

FaultReport invoke_guarded(GuardedFn fn, void* user) noexcept
{
    FaultReport report{};
    if (!fn)
        return report;

#if defined(_WIN32) && defined(_MSC_VER)
    ensure_thread_stack_guarantee();

    CapturedFault captured{};
    if (!invoke_seh_raw(fn, user, &captured))
        return report;

    if (captured.exception_code == static_cast<std::uint32_t>(EXCEPTION_STACK_OVERFLOW)) {
        (void)_resetstkoflw();
        tl_stack_guaranteed_base = nullptr;
    }

    report.faulted = true;
    report.exception_code = captured.exception_code;
    report.exception_address = static_cast<std::uint64_t>(captured.exception_address);
    report.fault_ip = static_cast<std::uint64_t>(captured.fault_ip);
    report.fault_addr = captured.fault_addr;
    report.access_type = captured.access_type;
    report.has_access_info = captured.has_access_info;
    const std::uintptr_t lookup_addr =
        (captured.fault_ip != 0u) ? captured.fault_ip : captured.exception_address;
    resolve_faulting_module(lookup_addr, report);
    return report;
#elif defined(__linux__)
    CapturedFault captured{};
    if (!invoke_posix_raw(fn, user, &captured))
        return report;

    report.faulted = true;
    report.exception_code = captured.exception_code;
    report.exception_address = static_cast<std::uint64_t>(captured.exception_address);
    report.fault_ip = static_cast<std::uint64_t>(captured.fault_ip);
    report.fault_addr = captured.fault_addr;
    report.access_type = captured.access_type;
    report.has_access_info = captured.has_access_info;
    const std::uintptr_t lookup_addr =
        (captured.fault_ip != 0u) ? captured.fault_ip : captured.exception_address;
    resolve_faulting_module(lookup_addr, report);
    return report;
#else
    fn(user);
    return report;
#endif
}

const char* fault_code_name(std::uint32_t exception_code) noexcept
{
    switch (exception_code) {
    case 0xC0000005u: return "access_violation";
    case 0xC0000006u: return "in_page_error";
    case 0xC0000008u: return "invalid_handle";
    case 0xC000001Du: return "illegal_instruction";
    case 0xC0000025u: return "noncontinuable_exception";
    case 0xC0000026u: return "invalid_disposition";
    case 0xC000008Cu: return "array_bounds_exceeded";
    case 0xC000008Du: return "flt_denormal_operand";
    case 0xC000008Eu: return "flt_divide_by_zero";
    case 0xC000008Fu: return "flt_inexact_result";
    case 0xC0000090u: return "flt_invalid_operation";
    case 0xC0000091u: return "flt_overflow";
    case 0xC0000092u: return "flt_stack_check";
    case 0xC0000093u: return "flt_underflow";
    case 0xC0000094u: return "int_divide_by_zero";
    case 0xC0000095u: return "int_overflow";
    case 0xC0000096u: return "priv_instruction";
    case 0xC00000FDu: return "stack_overflow";
    case 0x80000001u: return "guard_page";
    case 0x80000002u: return "datatype_misalignment";
    case 0x80000003u: return "breakpoint";
    case 0x80000004u: return "single_step";
    default:          return "unknown_exception";
    }
}

const char* fault_exception_name(std::uint32_t exception_code) noexcept
{
    switch (exception_code) {
    case 0xC0000005u: return "EXCEPTION_ACCESS_VIOLATION";
    case 0xC0000006u: return "EXCEPTION_IN_PAGE_ERROR";
    case 0xC0000008u: return "EXCEPTION_INVALID_HANDLE";
    case 0xC000001Du: return "EXCEPTION_ILLEGAL_INSTRUCTION";
    case 0xC0000025u: return "EXCEPTION_NONCONTINUABLE_EXCEPTION";
    case 0xC0000026u: return "EXCEPTION_INVALID_DISPOSITION";
    case 0xC000008Cu: return "EXCEPTION_ARRAY_BOUNDS_EXCEEDED";
    case 0xC000008Du: return "EXCEPTION_FLT_DENORMAL_OPERAND";
    case 0xC000008Eu: return "EXCEPTION_FLT_DIVIDE_BY_ZERO";
    case 0xC000008Fu: return "EXCEPTION_FLT_INEXACT_RESULT";
    case 0xC0000090u: return "EXCEPTION_FLT_INVALID_OPERATION";
    case 0xC0000091u: return "EXCEPTION_FLT_OVERFLOW";
    case 0xC0000092u: return "EXCEPTION_FLT_STACK_CHECK";
    case 0xC0000093u: return "EXCEPTION_FLT_UNDERFLOW";
    case 0xC0000094u: return "EXCEPTION_INT_DIVIDE_BY_ZERO";
    case 0xC0000095u: return "EXCEPTION_INT_OVERFLOW";
    case 0xC0000096u: return "EXCEPTION_PRIV_INSTRUCTION";
    case 0xC00000FDu: return "EXCEPTION_STACK_OVERFLOW";
    case 0x80000001u: return "EXCEPTION_GUARD_PAGE";
    case 0x80000002u: return "EXCEPTION_DATATYPE_MISALIGNMENT";
    case 0x80000003u: return "EXCEPTION_BREAKPOINT";
    case 0x80000004u: return "EXCEPTION_SINGLE_STEP";
    default:          return "EXCEPTION_UNKNOWN";
    }
}

std::size_t format_fault_report_into(const FaultReport& report,
                                     char* out,
                                     std::size_t capacity) noexcept
{
    if (!out || capacity == 0u)
        return 0u;

    FixedTextWriter writer(out, capacity);
    if (!report.faulted) {
        writer.append("no_fault");
        return writer.finish();
    }

    writer.append(fault_exception_name(report.exception_code));
    writer.append(" (");
    writer.append_hex_u32_fixed(report.exception_code);
    writer.push_back(')');

    const bool is_access_fault =
        (report.exception_code == 0xC0000005u || report.exception_code == 0xC0000006u);
    const bool show_access =
        report.has_access_info ||
        (is_access_fault && (report.fault_addr != 0u || report.access_type != 0u));
    if (show_access) {
        writer.push_back(' ');
        writer.append(access_type_verb(report.access_type));
        writer.push_back(' ');
        writer.append_hex_u64_fixed(report.fault_addr);
    }

    writer.append(" at ");

    const std::uint64_t effective_ip =
        (report.fault_ip != 0u) ? report.fault_ip : report.exception_address;

    std::size_t name_len = 0u;
    while (name_len < report.module_name.size() && report.module_name[name_len] != '\0')
        ++name_len;

    if (name_len > 0u) {
        writer.append(std::string_view(report.module_name.data(), name_len));
        writer.push_back('+');
        writer.append_hex_u64_compact(report.module_rva);
        if (effective_ip != 0u) {
            writer.append(" (ip=");
            writer.append_hex_u64_fixed(effective_ip);
            writer.push_back(')');
        }
    } else if (report.module_base != 0u) {
        writer.append("module(");
        writer.append_hex_u64_compact(report.module_base);
        writer.append(")+");
        writer.append_hex_u64_compact(report.module_rva);
        if (effective_ip != 0u) {
            writer.append(" (ip=");
            writer.append_hex_u64_fixed(effective_ip);
            writer.push_back(')');
        }
    } else {
        writer.append_hex_u64_fixed(effective_ip);
    }

    return writer.finish();
}

std::string format_fault_report(const FaultReport& report)
{
    std::array<char, 384> buffer{};
    const std::size_t len = format_fault_report_into(report, buffer.data(), buffer.size());
    return std::string(buffer.data(), len);
}

} // namespace vise::core
