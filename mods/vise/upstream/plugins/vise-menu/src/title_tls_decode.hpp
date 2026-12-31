#pragma once

#include <cstddef>
#include <cstdint>
#include <cstring>

// The title was built as an executable, so it reaches its thread-local block as
// slot 0: `mov rax, gs:[0x58]`. A host that maps it as a library (VODKA, Tequila,
// VictoryBogdy v2.6.0) rewrites that load — at pin_task+0xDC for the collector
// owner — into `call thunk; nop4` and zeros the PE `_tls_index`. The thunk is
// `mov rax, gs:[0x58]; lea rax, [rax + slot*8]; ret`. On those hosts only the
// rewritten load names the slot.
namespace vise_menu::tls_decode {

inline constexpr std::size_t kTitleTlsLoadSize = 9u;
inline constexpr std::size_t kTitleTlsThunkSize = 17u;
inline constexpr uint32_t kPinTaskOwnerTlsLoadOffset = 0xDCu;

// From the 9 bytes at `at`: 0 when the load is still `mov rax, gs:[0x58]`
// (`out_thunk` is 0), 1 when it was rewritten to `call rel32; nop4`
// (`out_thunk` is the thunk), -1 when the bytes are neither or `load` is null.
[[nodiscard]] inline int32_t decode_title_tls_load(const uint8_t* load,
                                                   uintptr_t at,
                                                   uintptr_t& out_thunk) noexcept {
    out_thunk = 0u;
    if (load == nullptr) {
        return -1;
    }
    constexpr uint8_t original[kTitleTlsLoadSize]{
        0x65, 0x48, 0x8B, 0x04, 0x25, 0x58, 0x00, 0x00, 0x00};
    if (std::memcmp(load, original, sizeof(original)) == 0) {
        return 0;
    }
    // call rel32; nop dword ptr [rax+00h]  (E8 <rel32> 0F 1F 40 00)
    if (load[0] != 0xE8 || load[5] != 0x0F || load[6] != 0x1F || load[7] != 0x40 || load[8] != 0x00) {
        return -1;
    }
    int32_t rel = 0;
    std::memcpy(&rel, load + 1, sizeof(rel));
    out_thunk = at + 5u + static_cast<uintptr_t>(static_cast<intptr_t>(rel));
    return 1;
}

// Slot a redirect thunk adds (its first 17 bytes), or -1 when the bytes are not
// that thunk or the displacement is not an in-range TLS slot (multiple of 8,
// and disp32/8 < 128).
[[nodiscard]] inline int32_t decode_title_tls_thunk(const uint8_t* thunk) noexcept {
    if (thunk == nullptr) {
        return -1;
    }
    constexpr uint8_t head[12]{
        0x65, 0x48, 0x8B, 0x04, 0x25, 0x58, 0x00, 0x00, 0x00, 0x48, 0x8D, 0x80};
    if (std::memcmp(thunk, head, sizeof(head)) != 0 || thunk[16] != 0xC3) {
        return -1;
    }
    uint32_t disp = 0u;
    std::memcpy(&disp, thunk + sizeof(head), sizeof(disp));
    if (disp % 8u != 0u || disp / 8u >= 128u) {
        return -1;
    }
    return static_cast<int32_t>(disp / 8u);
}

} // namespace vise_menu::tls_decode
