#pragma once

#include <vise/game_call.hpp>

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <span>

namespace vise_textures {

// Internal key range used at 1.0.2.1 RVA 0x4FCECB7. The game copies the
// keys synchronously and returns a reference-counted 32-bit set handle.
struct TextureKeys {
    const std::uint64_t* data;
    std::uint32_t count;
};
static_assert(offsetof(TextureKeys, count) == 8);

// The start of TextureSetApi::find. Its thread-block load (`mov rax, gs:[0x58]`) becomes
// `call thunk; nop4` on runners that map the game as a library, such as VODKA. WingVIn
// keeps the instruction and moves its offset to one of the TEB's 64 TLS slots (0x1480 on),
// as gs:[0x58] is its own program's there.
inline constexpr std::size_t kFindEntryBytes = 23;
inline bool is_find_entry(const std::uint8_t* code) {
    constexpr std::uint8_t stock[kFindEntryBytes]{0x56, 0x48, 0x83, 0xEC, 0x20,
                                                  0x65, 0x48, 0x8B, 0x04, 0x25, 0x58, 0x00, 0x00, 0x00,  // the load
                                                  0x48, 0x89, 0xCE, 0x48, 0x8B, 0x00, 0x83, 0xB8, 0x20};
    constexpr std::uint8_t nop4[]{0x0F, 0x1F, 0x40, 0x00};
    const bool redirected = code[5] == 0xE8 && std::memcmp(code + 10, nop4, 4) == 0;
    std::uint32_t offset = 0;
    std::memcpy(&offset, code + 10, sizeof(offset));
    const bool own_load = std::memcmp(code + 5, stock + 5, 5) == 0 &&
                          (offset == 0x58 || (offset >= 0x1480 && offset < 0x1680 && offset % 8 == 0));
    return std::memcmp(code, stock, 5) == 0 && (redirected || own_load) &&
           std::memcmp(code + 14, stock + 14, 9) == 0;
}

// VI 1.0.2.1 texture sets: entry points and pools (RVAs), and the first eight bytes
// each entry point holds. vise-vfs makes the same calls for `.needs` lists.
namespace texture_sets_1021 {
inline constexpr std::uintptr_t kFind = 0x4F66960;
inline constexpr std::uintptr_t kRequest = 0x2EAEB0;
inline constexpr std::uint64_t kRequestFirst = 0x8348535557565641ull;
inline constexpr std::uintptr_t kLoaded = 0x4E3EE00;
inline constexpr std::uint64_t kLoadedFirst = 0x4804A8D4C1058B48ull;
inline constexpr std::uintptr_t kRelease = 0x4E3AF50;
inline constexpr std::uint64_t kReleaseFirst = 0x4C118B20EC834856ull;
inline constexpr std::uintptr_t kSetPool = 0x98CC208;
inline constexpr std::uintptr_t kNodePool = 0x98CC210;
inline constexpr std::uintptr_t kEntryPool = 0x98D26A0;
inline constexpr std::uintptr_t kSetQueue = 0x98CC258;
inline constexpr std::uintptr_t kSetStorage = 0x98CC2C8;
inline constexpr std::uintptr_t kNodeStorage = 0x98CC2D8;

// The set and key-node pools are initialized separately from the texture
// directory (0x5B13A00). The allocator traps on exhaustion. Leave room for
// the whole batch before handing it to the game. `word(address)` reads a
// 64-bit word, 0 when it cannot.
template <typename Word>
bool has_room(std::uintptr_t game, std::size_t count, Word&& word) {
    const auto available = [&](std::uintptr_t rva, std::size_t needed) {
        const auto pool = word(game + rva);
        if (pool == 0) {
            return false;
        }
        const auto capacity = word(pool + 8) >> 32;
        const auto used = static_cast<std::uint32_t>(word(pool + 16));
        return capacity >= used + needed;
    };
    // Bits 32..47 of the queue's free-list head hold the next slot.
    return word(game + kSetStorage) && word(game + kNodeStorage) &&
           word(game + kSetQueue + 8) && word(game + kSetQueue + 0x20) &&
           ((word(game + kSetQueue) >> 32) & 0xFFFFu) != 0xFFFFu &&
           available(kSetPool, 1) && available(kNodePool, count) && available(kEntryPool, count);
}
}  // namespace texture_sets_1021

struct TextureSetApi {
    const void* (VISE_GAME_CALL *find)(std::uint64_t);
    void (VISE_GAME_CALL *request)(std::uint32_t*, const TextureKeys*, std::uint8_t, std::uint8_t, std::uint8_t);
    bool (VISE_GAME_CALL *loaded)(std::uint32_t);
    void (VISE_GAME_CALL *release)(std::uint32_t*);
};

struct BaseMipSet {
    // The game makes a stack copy and packs the count into 14 bits.
    static constexpr std::size_t max_keys = 256;
    static constexpr std::uint32_t invalid = 0x80000000u;
    std::span<const std::uint64_t> keys;
    std::uint32_t handle = invalid;
    bool resident = false;

    bool requested() const { return (handle & 0x1FFFFFFFu) != 0; }

    void update(const TextureSetApi& api) {
        if (resident || keys.empty()) {
            return;
        }
        if (requested()) {
            resident = api.loaded(handle);
            return;
        }
        // Enqueueing the keys precedes publication of the index. An early
        // lookup by the set builder would bind the game's fallback instead.
        for (const auto key : keys) {
            if (!api.find(key)) {
                return;
            }
        }
        // Tier zero owns the base group, including a one-mip texture.
        // Higher tiers can still be requested and dropped by the drawable.
        const TextureKeys range{keys.data(), static_cast<std::uint32_t>(keys.size())};
        api.request(&handle, &range, 0, 0, 0);
    }

    void release(const TextureSetApi& api) {
        if (requested()) {
            api.release(&handle);
            handle = invalid;
            resident = false;
        }
    }
};

}  // namespace vise_textures
