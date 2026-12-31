#pragma once

// VISE::_SHOW_SUBTITLE and VISE::_CLEAR_SUBTITLE: drive the game's native
// bottom-center subtitle renderer through its verified 1.0.2.1 SubtitleData
// singleton (`GetSubtitleData` / `AddSubtitle` / `RemoveSubtitle`).
//
// Lua:
//   local handle = vise.native.call("VISE::_SHOW_SUBTITLE", "buf,i32->u32", text, duration_ms)
//   local cleared = vise.native.call("VISE::_CLEAR_SUBTITLE", "u32->b", handle)
//
// `duration_ms` <= 0 defaults to 4000 ms and values above 30000 ms are clamped
// to 30000 ms. Text is validated as printable UTF-8, rejected when null, empty,
// or whitespace-only, and safely capped at 512 bytes on a UTF-8 codepoint
// boundary. Passing handle 0 to `VISE::_CLEAR_SUBTITLE` clears the last handle
// tracked by VISE, if any. The call returns true only for that tracked last
// handle, or for a handle AddSubtitle issued that has not already been removed.
// Unknown or stale non-zero handles return false and are not passed to
// RemoveSubtitle.

#include <vise.h>
#include <vise/fault_guard.hpp>
#include <vise/native_registry.hpp>

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <mutex>

namespace vise::core {

inline constexpr uint64_t subtitle_show_native_hash = 0x5649534553554231ull;  // "VISESUB1"
inline constexpr uint64_t subtitle_clear_native_hash = 0x5649534553554230ull; // "VISESUB0"
inline constexpr const char* subtitle_show_native_name = "VISE::_SHOW_SUBTITLE";
inline constexpr const char* subtitle_clear_native_name = "VISE::_CLEAR_SUBTITLE";
inline constexpr uint32_t subtitle_show_native_args = 2u;  // text, duration_ms
inline constexpr uint32_t subtitle_clear_native_args = 1u; // handle

inline constexpr std::size_t subtitle_max_text = 512u;
inline constexpr int32_t subtitle_default_duration_ms = 4000;
inline constexpr int32_t subtitle_max_duration_ms = 30000;

// Handles returned by AddSubtitle. Oldest entries fall out once the ring is full.
inline constexpr uint32_t subtitle_tracked_handle_cap = 8u;

// Binary-verified 1.0.2.1 (game_scarlett_master.exe, ImageBase = 0x140000000) RVAs.
inline constexpr uintptr_t subtitle_get_data_rva = 0x022D3360u;
inline constexpr uintptr_t subtitle_singleton_rva = 0x0AB83DC8u;
inline constexpr uintptr_t subtitle_add_rva = 0x027F76F0u;
inline constexpr uintptr_t subtitle_remove_rva = 0x027F7D40u;
inline constexpr uintptr_t subtitle_add_speaker_rva = 0x027F78E0u;

// Verified entry bytes at the 1.0.2.1 RVAs above.
// GetSubtitleData: mov rax, [rip + 0x088B0A61]; ret
inline constexpr std::array<uint8_t, 8u> subtitle_get_data_prologue = {
    0x48u, 0x8Bu, 0x05u, 0x61u, 0x0Au, 0x8Bu, 0x08u, 0xC3u,
};
// SubtitleData::AddSubtitle: push r14; push rsi; push rdi; push rbp; push rbx; sub rsp, 0x20;
// mov r14, r8; mov ebp, edx; mov rsi, rcx (first byte)
inline constexpr std::array<uint8_t, 16u> subtitle_add_prologue = {
    0x41u, 0x56u, 0x56u, 0x57u, 0x55u, 0x53u, 0x48u, 0x83u,
    0xECu, 0x20u, 0x4Du, 0x89u, 0xC6u, 0x89u, 0xD5u, 0x48u,
};
// SubtitleData::RemoveSubtitle: mov r8d, [rdx]; test r8d, r8d; je +0x9B; mov eax, [rcx + 0xC8]
inline constexpr std::array<uint8_t, 16u> subtitle_remove_prologue = {
    0x44u, 0x8Bu, 0x02u, 0x45u, 0x85u, 0xC0u, 0x0Fu, 0x84u,
    0x9Bu, 0x00u, 0x00u, 0x00u, 0x8Bu, 0x81u, 0xC8u, 0x00u,
};
// SubtitleData::AddSubtitleSpeaker: push r15..rbx; mov eax, 0x1830; call __chkstk
inline constexpr std::array<uint8_t, 16u> subtitle_add_speaker_prologue = {
    0x41u, 0x57u, 0x41u, 0x56u, 0x41u, 0x54u, 0x56u, 0x57u,
    0x55u, 0x53u, 0xB8u, 0x30u, 0x18u, 0x00u, 0x00u, 0xE8u,
};

#if !defined(_WIN32) && (defined(__x86_64__) || defined(__amd64__))
#    define VISE_SUBTITLE_GAME_CALL __attribute__((ms_abi))
#else
#    define VISE_SUBTITLE_GAME_CALL
#endif

struct SubtitleGame {
    void* (VISE_SUBTITLE_GAME_CALL *get_data)() = nullptr;
    uint32_t (VISE_SUBTITLE_GAME_CALL *add)(void* subtitle_data, uint32_t duration_ms, const char* utf8_text) = nullptr;
    void (VISE_SUBTITLE_GAME_CALL *remove)(void* subtitle_data, uint32_t* handle_ptr) = nullptr;
    uint32_t (VISE_SUBTITLE_GAME_CALL *add_speaker)(void* subtitle_data, uint32_t duration_ms, const char* utf8_text,
                                                    uint32_t speaker_hash, uint32_t speaker_color) = nullptr;
};

// Clamps a caller-supplied duration into [1, subtitle_max_duration_ms], using
// subtitle_default_duration_ms when duration_ms <= 0.
uint32_t clamp_subtitle_duration_ms(int32_t duration_ms) noexcept;

// Checks the verified 1.0.2.1 entry bytes for GetSubtitleData, AddSubtitle, and
// RemoveSubtitle, and verifies that GetSubtitleData's RIP-relative load targets
// expected_singleton_rva. Guarded against unreadable pointers.
bool verify_subtitle_prologues(const uint8_t* get_data_code,
                               const uint8_t* add_code,
                               const uint8_t* remove_code,
                               uintptr_t get_data_rva = subtitle_get_data_rva,
                               uintptr_t expected_singleton_rva = subtitle_singleton_rva) noexcept;

// Returns nullptr when the 1.0.2.1 subtitle code matches and `out` is populated;
// otherwise returns a static reason string explaining why the native is unavailable.
const char* resolve_subtitle(uintptr_t image_base, uint32_t image_size, SubtitleGame& out) noexcept;

struct SubtitleNative {
    SubtitleGame game{};
    bool (*thread_ready)() noexcept = nullptr;
    void (*on_fault)(const char* step, const void* target, const FaultReport& report) noexcept =
        nullptr;
    std::atomic<bool> disabled{false};

    std::mutex mutex;
    uint32_t last_handle = 0u;
    std::array<uint32_t, subtitle_tracked_handle_cap> active_handles{};
    uint32_t active_handle_ring = 0u;
};

// Direct C++ helpers built on the same validation, tracking, and SEH fault guards
// as the built-in natives.
uint32_t show_subtitle(SubtitleNative& native, const char* text, int32_t duration_ms) noexcept;
bool clear_subtitle(SubtitleNative& native, uint32_t handle = 0u) noexcept;

// Built-in native handlers.
vise_status_t subtitle_show_native(void* user, NativeCallContext& ctx) noexcept;
vise_status_t subtitle_clear_native(void* user, NativeCallContext& ctx) noexcept;

} // namespace vise::core
