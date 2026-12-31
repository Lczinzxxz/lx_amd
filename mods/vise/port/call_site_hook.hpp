#pragma once
// PengVIn port: VISE's call-site hooks (an `E8 rel32` call or `E9 rel32` tail-call jump redirected to a VISE detour).
//
// Upstream's CallHook rewrites the call live and can take it out again. PengVIn offers this only as
// hooks.stage_patch, a pre-boot patch that has no call to take it back out:
//   * every site of a group is checked (bytes, then a stub and its rel32 reach) before anything is
//     staged, so a bad site can not leave half a group patched;
//   * a staged site stays patched for the session. Its detour reads the original target from the
//     `original` slot, which is filled before the patch is staged and never cleared, and passes the
//     call through once VISE's runtime is stopped or never published.
// Stubs are built as upstream's ExecutableBlock builds them: a block near the title (ABI 1.6
// code.near_alloc), written, then made read-execute. A stub whose site is never staged is freed, and a
// staged site's stub stays for the session, as upstream retains the block of an installed hook. Older
// hosts give hooks.alloc_near_stub instead, which has no call to free a stub: there a stub of a
// dropped group stays allocated (14 bytes each).

#include <pengvin_mod.h>

#include "pengvin_host.hpp"

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <span>
#include <vector>

namespace vise_port {

enum class CallSiteError : uint8_t {
    none,
    host_api_missing,
    not_a_call,
    unreadable,
    bytes_differ,
    no_near_stub,
    out_of_range,
    stage_refused,
};

inline const char* call_site_error_text(CallSiteError error) noexcept
{
    switch (error) {
    case CallSiteError::none: return "ok";
    case CallSiteError::host_api_missing: return "host has no memory.read/stage_patch/alloc_near_stub";
    case CallSiteError::not_a_call: return "expected bytes are not an E8/E9 call/jump";
    case CallSiteError::unreadable: return "call site is unreadable";
    case CallSiteError::bytes_differ: return "call site bytes differ";
    case CallSiteError::no_near_stub: return "host gave no near stub";
    case CallSiteError::out_of_range: return "stub is out of rel32 range of the call site";
    case CallSiteError::stage_refused: return "host stage_patch refused";
    }
    return "unknown";
}

struct CallSiteSpec {
    uint32_t rva = 0u;
    std::array<uint8_t, 5> expected{};
    void* detour = nullptr;
    std::atomic<void*>* original = nullptr;
};

struct PreparedCallSite {
    uint32_t rva = 0u;
    uintptr_t site = 0u;
    uintptr_t old_target = 0u;
    std::array<uint8_t, 5> expected{};
    std::array<uint8_t, 5> patch{};
    std::atomic<void*>* original = nullptr;
    // The code.near_alloc block holding the stub; 0 when it came from hooks.alloc_near_stub.
    uintptr_t stub_block = 0u;
};

// Frees the stub of a site that was prepared but is not staged. Not for a staged site: the title may
// run through its stub at any time.
inline void release_call_site(PreparedCallSite& prepared) noexcept
{
    if (prepared.stub_block == 0u)
        return;
    if (const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(code))
        (void)host->code.near_free(host->code.ctx, prepared.stub_block);
    prepared.stub_block = 0u;
}

inline void release_call_sites(std::span<PreparedCallSite> prepared) noexcept
{
    for (auto& site : prepared)
        release_call_site(site);
}

struct CallSiteResult {
    CallSiteError error = CallSiteError::none;
    // Index (into the specs / prepared list) of the site that failed; only meaningful on error.
    std::size_t failed = 0u;
    // Sites [0, staged) of the list are patched for the session.
    std::size_t staged = 0u;

    bool ok() const noexcept { return error == CallSiteError::none; }
};

inline CallSiteError check_call_site(const pengvin_memory_api_t& memory, uintptr_t site,
                                     const std::array<uint8_t, 5>& expected) noexcept
{
    if (expected[0] != 0xE8u && expected[0] != 0xE9u)
        return CallSiteError::not_a_call;
    if (!memory.read)
        return CallSiteError::host_api_missing;
    uint8_t live[5] = {};
    if (!memory.read(site, live, sizeof(live)))
        return CallSiteError::unreadable;
    if (std::memcmp(live, expected.data(), sizeof(live)) != 0)
        return CallSiteError::bytes_differ;
    return CallSiteError::none;
}

// Allocates the absolute-jump stub to `detour` and builds the replacement call. Stages nothing.
inline CallSiteError prepare_call_site(const pengvin_hooks_api_t& hooks, uint64_t base,
                                       const CallSiteSpec& spec, PreparedCallSite& out) noexcept
{
    const pengvin_host_api_t* const near_host = PENGVIN_VISE_HOST_WITH(code);
    if ((!near_host && !hooks.alloc_near_stub) || !hooks.stage_patch)
        return CallSiteError::host_api_missing;
    if (spec.expected[0] != 0xE8u && spec.expected[0] != 0xE9u)
        return CallSiteError::not_a_call;
    if (!spec.detour || !spec.original)
        return CallSiteError::host_api_missing;
    const uintptr_t site = static_cast<uintptr_t>(base + spec.rva);
    int32_t old_rel = 0;
    std::memcpy(&old_rel, spec.expected.data() + 1, sizeof(old_rel));
    const uintptr_t old_target =
        static_cast<uintptr_t>(static_cast<int64_t>(site + 5u) + static_cast<int64_t>(old_rel));

    // jmp qword ptr [rip+0]; dq detour
    uint8_t stub[14] = {0xFFu, 0x25u, 0x00u, 0x00u, 0x00u, 0x00u, 0, 0, 0, 0, 0, 0, 0, 0};
    const uint64_t detour_addr = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(spec.detour));
    std::memcpy(stub + 6, &detour_addr, sizeof(detour_addr));
    uintptr_t stub_addr = 0u;
    uintptr_t stub_block = 0u;
    if (near_host) {
        constexpr uint32_t page_readwrite = 0x04u;
        constexpr uint32_t page_execute_read = 0x20u;
        const pengvin_code_api_t& code = near_host->code;
        stub_block = code.near_alloc(code.ctx, sizeof(stub), page_readwrite);
        if (stub_block == 0u)
            return CallSiteError::no_near_stub;
        std::memcpy(reinterpret_cast<void*>(stub_block), stub, sizeof(stub));
        if (!code.near_protect(code.ctx, stub_block, sizeof(stub), page_execute_read)) {
            (void)code.near_free(code.ctx, stub_block);
            return CallSiteError::no_near_stub;
        }
        stub_addr = stub_block;
    } else {
        stub_addr = hooks.alloc_near_stub(stub, sizeof(stub));
        if (stub_addr == 0u)
            return CallSiteError::no_near_stub;
    }
    const int64_t new_rel64 = static_cast<int64_t>(stub_addr) - static_cast<int64_t>(site + 5u);
    if (new_rel64 < INT32_MIN || new_rel64 > INT32_MAX) {
        if (stub_block != 0u)
            (void)near_host->code.near_free(near_host->code.ctx, stub_block);
        return CallSiteError::out_of_range;
    }
    const int32_t new_rel = static_cast<int32_t>(new_rel64);

    out.stub_block = stub_block;
    out.rva = spec.rva;
    out.site = site;
    out.old_target = old_target;
    out.expected = spec.expected;
    out.patch = {spec.expected[0], 0u, 0u, 0u, 0u};
    std::memcpy(out.patch.data() + 1, &new_rel, sizeof(new_rel));
    out.original = spec.original;
    return CallSiteError::none;
}

// A refused site's stub is freed; a staged one's stays for the session.
inline CallSiteError stage_call_site(const pengvin_hooks_api_t& hooks, PreparedCallSite& prepared) noexcept
{
    if (!hooks.stage_patch || !prepared.original) {
        release_call_site(prepared);
        return CallSiteError::host_api_missing;
    }
    // Before the patch can go live, so the detour always has somewhere to pass the call to.
    void* const prev_original =
        prepared.original->exchange(reinterpret_cast<void*>(prepared.old_target), std::memory_order_acq_rel);
    if (!hooks.stage_patch(hooks.ctx, prepared.site, prepared.expected.data(), prepared.patch.data(),
                           prepared.patch.size())) {
        prepared.original->store(prev_original, std::memory_order_release);
        release_call_site(prepared);
        return CallSiteError::stage_refused;
    }
    prepared.stub_block = 0u;
    return CallSiteError::none;
}

// Checks every site's bytes first, then allocates every stub. Stages nothing; on error `out` is
// cleared (its stubs freed) and `failed` names the site. Sites that are then not staged go to
// release_call_sites.
inline CallSiteResult prepare_call_site_group(const pengvin_memory_api_t& memory,
                                              const pengvin_hooks_api_t& hooks, uint64_t base,
                                              std::span<const CallSiteSpec> specs,
                                              std::vector<PreparedCallSite>& out)
{
    out.clear();
    CallSiteResult result;
    for (std::size_t i = 0; i < specs.size(); ++i) {
        const auto err =
            check_call_site(memory, static_cast<uintptr_t>(base + specs[i].rva), specs[i].expected);
        if (err != CallSiteError::none)
            return {err, i, 0u};
    }
    out.reserve(specs.size());
    for (std::size_t i = 0; i < specs.size(); ++i) {
        PreparedCallSite prepared;
        const auto err = prepare_call_site(hooks, base, specs[i], prepared);
        if (err != CallSiteError::none) {
            release_call_sites(out);
            out.clear();
            return {err, i, 0u};
        }
        out.push_back(prepared);
    }
    return result;
}

// Stages prepared sites in order and stops at the first refusal: sites [0, staged) stay patched and
// the stubs of the rest are freed.
inline CallSiteResult stage_call_site_group(const pengvin_hooks_api_t& hooks,
                                            std::span<PreparedCallSite> prepared) noexcept
{
    for (std::size_t i = 0; i < prepared.size(); ++i) {
        const auto err = stage_call_site(hooks, prepared[i]);
        if (err != CallSiteError::none) {
            release_call_sites(prepared.subspan(i + 1u));
            return {err, i, i};
        }
    }
    return {CallSiteError::none, 0u, prepared.size()};
}

// One site: check, prepare, stage.
inline CallSiteError install_call_site(const pengvin_memory_api_t& memory,
                                       const pengvin_hooks_api_t& hooks, uint64_t base,
                                       const CallSiteSpec& spec) noexcept
{
    auto err = check_call_site(memory, static_cast<uintptr_t>(base + spec.rva), spec.expected);
    if (err != CallSiteError::none)
        return err;
    PreparedCallSite prepared;
    err = prepare_call_site(hooks, base, spec, prepared);
    if (err != CallSiteError::none)
        return err;
    return stage_call_site(hooks, prepared);
}

} // namespace vise_port
