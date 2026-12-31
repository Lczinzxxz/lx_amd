// PengVIn port: the title's code for an expected-bytes check made before a hook.
//
// Upstream compares the bytes in memory, which on Windows are the title's own: nothing else has
// hooked the function yet in the cases it checks. Under PengVIn the same function may already carry
// a jump written by PengVIn itself (its menu's text lookup hook, for one) or by another mod's link on
// the same detour chain, and VISE's hook joins that chain behind or in front of it. So the check
// reads the title's own bytes from its executable (detours_more.original_bytes), which no hook or
// patch changes. A host without that call has only the bytes there now.
#pragma once

#include <cstddef>
#include <cstdint>

#include <pengvin_mod.h>

namespace vise::port {

// Reads `len` bytes at `at` as they are in memory now; false on a fault or an unreadable page.
using LiveCodeRead = bool (*)(uintptr_t at, uint8_t* out, std::size_t len) noexcept;

inline bool host_has_original_bytes(const pengvin_host_api_t* host) noexcept
{
    return host != nullptr &&
           host->size >= offsetof(pengvin_host_api_t, detours_more) + sizeof(pengvin_detours_more_api_t) &&
           host->detours_more.original_bytes != nullptr;
}

// The title's code at `at`..`at + len` into `out`: its own bytes from the executable when the host
// answers them, else what `live` reads there now. false when neither could be read; a range the
// host cannot answer (outside the title's image, the executable unreadable) is not read live
// instead, as a hook there would be refused all the same.
inline bool title_code(const pengvin_host_api_t* host, uintptr_t at, uint8_t* out, std::size_t len,
                       LiveCodeRead live) noexcept
{
    if (out == nullptr || len == 0u)
        return false;
    if (host_has_original_bytes(host))
        return host->detours_more.original_bytes(host->detours_more.ctx, at, out, len);
    return live != nullptr && live(at, out, len);
}

} // namespace vise::port

// core_platform.cpp: title_code on VISE's host, read live through memory.read on an older one.
extern "C" bool pengvin_vise_title_code(const void* site, uint8_t* out, size_t len) noexcept;
