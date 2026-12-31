// PengVIn port: the function hooks of the clothing natives (upstream core/src/native_items.cpp,
// native_store.cpp, native_counter.cpp). Upstream writes each one itself with a JumpHook; here
// each is a link in PengVIn's detour chain for that function (mod ABI 1.6 detours.*), which checks
// the expected bytes against the function's own and moves its first instructions itself.
#pragma once

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <mutex>
#include <span>
#include <string>
#include <utility>

#include <pengvin_mod.h>

namespace vise::port::native_clothing {

// The link of each installed hook, keyed by the hook's own object (upstream's JumpHook, whose
// header has no room for it).
class HookLinks {
public:
    static constexpr std::size_t capacity = 16u; // the clothing natives have 10 hooks
    // install's answer when every link is taken (not a PENGVIN_HOOK_* code).
    static constexpr uint32_t links_full = 0x100u;

    // Adds `detour` to the chain of `target`; PENGVIN_HOOK_*. A key already linked is left as it
    // is (PENGVIN_HOOK_OK). `out_original` is set before the detour goes live.
    uint32_t install(const pengvin_detours_api_t& api, const void* key, uintptr_t target,
                     std::span<const uint8_t> expected, uintptr_t detour, uintptr_t* out_original) noexcept;
    // True once `key` has no link: taken out now, already gone from the chain, or never installed.
    bool remove(const pengvin_detours_api_t& api, const void* key) noexcept;
    bool installed(const void* key) const noexcept;

private:
    mutable std::mutex mutex_;
    std::array<std::pair<const void*, uint64_t>, capacity> links_{};
};

// A refusal as upstream's install_hook words it: "game code does not match" when the function's
// bytes differ, else why the chain refused.
const char* refusal_text(uint32_t code) noexcept;

// The hooks of the clothing natives (port/native_items_platform.cpp), through the host's chains.
// `original` is set before the detour goes live, also on a second install after a removal: the
// chain's next link is then the one to call, and every earlier one stays callable.
bool hook_install(const void* key, void* target, void* detour, std::span<const uint8_t> expected,
                  std::atomic<void*>& original, std::string& error);
bool hook_remove(const void* key) noexcept;
bool hook_installed(const void* key) noexcept;

} // namespace vise::port::native_clothing
