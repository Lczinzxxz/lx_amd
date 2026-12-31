#pragma once

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <span>
#include <string>

namespace vise::core {

// Windows x64 hook for a single E8 rel32 call. Only its four displacement
// bytes change. A detour outside rel32 range gets a nearby jump stub.
//
// Install and uninstall write the four displacement bytes with one or two
// aligned 8-byte compare-exchanges while keeping the other
// threads in the process snapshot suspended, retrying up to 50 times if any is
// inside the five bytes. Threads started after the snapshot are outside the
// suspension guarantee. The caller must serialize hook changes and keep the
// code mapped.
class CallHook {
public:
    static constexpr std::size_t patch_len = 5u;

    CallHook() noexcept = default;
    // Attempts uninstall() and ignores a refusal. Before releasing the detour
    // or the output, call uninstall() and check that it returned true. A call
    // already on its way into or inside the detour still uses the detour and
    // the output after that.
    ~CallHook() noexcept;

    CallHook(const CallHook&) = delete;
    CallHook& operator=(const CallHook&) = delete;

    // All five expected bytes must match. Publishes the original call target
    // before patching so the detour can call it. A refused install leaves the
    // output alone. Once the new displacement is written the hook is installed
    // and install() returns true; if restoring page protection or flushing the
    // instruction cache then fails, out_error says so. Keep the output and
    // detour alive for in-flight calls. While a detour of this installation
    // may still read the output, leave its value alone: give it to no other
    // hook and not to this object's next install().
    bool install(void* site, void* detour, std::span<const uint8_t, patch_len> expected_call,
                 std::atomic<void*>& out_original, std::string* out_error = nullptr);

    // Restores the operand only while the whole call still matches this hook,
    // and returns true once it is restored, even if restoring page protection
    // or flushing the instruction cache then fails. The original target stays
    // published and any live stub stays mapped.
    bool uninstall() noexcept;

    bool installed() const noexcept { return site_ != nullptr; }

private:
    uint8_t* site_ = nullptr;
    struct {
        std::array<uint8_t, patch_len> original{};
        std::array<uint8_t, patch_len> patched{};
    } bytes_;
};

} // namespace vise::core
