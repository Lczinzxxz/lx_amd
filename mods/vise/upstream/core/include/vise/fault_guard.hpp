#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <string>

// Windows <excpt.h> (pulled in by <windows.h>) defines `exception_code` as an
// alias for `_exception_code`, which collides with `FaultReport::exception_code`.
#ifdef exception_code
#  undef exception_code
#endif

namespace vise::core {

// Access-violation operation kinds matching Windows EXCEPTION_ACCESS_VIOLATION
// ExceptionInformation[0] values.
inline constexpr std::uint32_t fault_access_read = 0u;
inline constexpr std::uint32_t fault_access_write = 1u;
inline constexpr std::uint32_t fault_access_dep = 8u;

// Captures details of an unhandled hardware/OS fault intercepted while
// executing a guarded callback.
struct FaultReport {
    bool faulted = false;
    std::uint32_t exception_code = 0;
    std::uint64_t exception_address = 0;
    std::uint64_t fault_ip = 0;
    std::uint64_t fault_addr = 0;
    std::uint32_t access_type = 0;
    bool has_access_info = false;
    std::uint64_t module_base = 0;
    std::uint64_t module_rva = 0;
    std::array<char, 128> module_name{};
};

using GuardedFn = void (*)(void* user);

// Invokes fn(user) inside a platform fault boundary.
// On Windows (MSVC), catches structured exceptions via SEH while allowing
// debugger exceptions (EXCEPTION_BREAKPOINT, EXCEPTION_SINGLE_STEP) to
// propagate normally, capturing instruction pointer, access-violation details,
// and resolving the faulting module base, RVA, and UTF-8 basename using
// KERNEL32.dll APIs only.
// On Linux, catches synchronous fatal signals (SIGSEGV, SIGBUS, SIGILL, SIGFPE)
// via sigaction + sigsetjmp/siglongjmp (chaining to any prior signal handler
// outside guarded blocks) and resolves module info via dladdr.
// A null fn is a no-op and returns faulted=false.
FaultReport invoke_guarded(GuardedFn fn, void* user) noexcept;

// PengVIn port: put around a call into the host that catches faults itself (port/host_faults.cpp).
// On Linux VISE's signal handler comes before the host's, so inside
// invoke_guarded it would take a fault the host was about to recover from, and jump out of the whole
// callback over the host's frames. While this lives, this thread's faults go to the host. An
// invoke_guarded inside it (a VISE hook the title calls) still catches its own. Does nothing on Windows.
class HostCatchesFaults {
public:
    HostCatchesFaults() noexcept;
    ~HostCatchesFaults();
    HostCatchesFaults(const HostCatchesFaults&) = delete;
    HostCatchesFaults& operator=(const HostCatchesFaults&) = delete;

private:
    void* held_ = nullptr;
};

// Returns a short, stable snake_case identifier for a Windows exception code
// (for example "access_violation" or "int_divide_by_zero"), or
// "unknown_exception" for unrecognized codes.
const char* fault_code_name(std::uint32_t exception_code) noexcept;

// Returns the canonical uppercase exception name (for example
// "EXCEPTION_ACCESS_VIOLATION" or "EXCEPTION_INT_DIVIDE_BY_ZERO"), or
// "EXCEPTION_UNKNOWN" for unrecognized codes.
const char* fault_exception_name(std::uint32_t exception_code) noexcept;

// Formats a FaultReport into a caller-provided buffer without heap allocation.
// Writes a null-terminated string when capacity > 0 and returns the number of
// characters written (excluding the trailing null terminator).
std::size_t format_fault_report_into(const FaultReport& report,
                                     char* out,
                                     std::size_t capacity) noexcept;

// Formats a FaultReport into a single-line human-readable summary such as
// "EXCEPTION_ACCESS_VIOLATION (0xC0000005) reading 0x0000000000000000 at fault-tick.asi+0x12A0 (ip=0x00007FF6000012A0)".
std::string format_fault_report(const FaultReport& report);

} // namespace vise::core
