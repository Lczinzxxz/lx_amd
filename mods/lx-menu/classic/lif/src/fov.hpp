#pragma once
// Field of view, inside the game's own camera (build 1.0.2.1). Port of Cookie Trainer's fovhook.cpp / Cookie Addons
// (sn7d/Cookie-Trainer, MIT; the spot in the camera code was found by ChuangHoward902, first-person-native, MIT).
//
// Every camera frame is copied by one function that stores the frame's FOV with `vmovss [rcx+0x50], xmm0` at RVA
// 0x53AFAC5. Those 5 bytes jump to a small body in a page near the game, which calls filter(fov) through a pointer in
// that page and jumps back. The filter widens like a lens (tan(fov/2) * scale), so the game's own zoom still works.
// Nothing changes until the option is first switched on; the build stamp, image size and the 5 bytes are checked
// first (another mod's change is left alone); the 5 bytes are swapped with one 16-byte compare-exchange; shutdown puts
// them back and clears the pointer. The page is never freed.
#include <windows.h>

#include <atomic>
#include <climits>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <initializer_list>
#include <string>

#include "../sdk/vicehook/main.h"

namespace fov {

constexpr uint32_t kBuild = 1794606036u;  // game_scarlett_master.exe 1.0.2.1 PE timestamp
constexpr uint32_t kImageSize = 0x0B06D000u;
constexpr uint64_t kStoreRva = 0x053AFAC5;
inline const uint8_t kStore[5] = {0xC5, 0xFA, 0x11, 0x41, 0x50};
constexpr int kRecent = 32;
constexpr size_t kSlotOff = 0x100;

inline std::atomic<float> g_scale{1.0f};
inline std::atomic<uint32_t> g_recent[kRecent];
inline std::atomic<uint32_t> g_recentAt{0};
inline uint64_t g_base = 0;
inline uint8_t* g_body = nullptr;
inline uint8_t g_orig[16] = {};
inline int g_state = 0;  // 0 not tried, 1 installed, -1 can't
inline std::string g_why;

inline float widen(float degrees, float scale) {
    const double half = degrees * 3.14159265358979 / 360.0;
    return static_cast<float>(std::atan(std::tan(half) * scale) * 360.0 / 3.14159265358979);
}
inline float filter(float f, const void*) {
    const float s = g_scale.load(std::memory_order_relaxed);
    if (s == 1.0f || !(f > 1.0f && f < 170.0f)) return f;
    uint32_t bits;
    memcpy(&bits, &f, 4);
    for (const auto& r : g_recent) if (r.load(std::memory_order_relaxed) == bits) return f;  // already widened
    const float out = widen(f, s);
    if (!(out > 1.0f && out < 170.0f)) return f;
    memcpy(&bits, &out, 4);
    g_recent[g_recentAt.fetch_add(1, std::memory_order_relaxed) % kRecent].store(bits, std::memory_order_relaxed);
    return out;
}
inline bool peek(uint64_t p, void* out, size_t n) {
    __try { memcpy(out, reinterpret_cast<const void*>(p), n); return true; }
    __except (EXCEPTION_EXECUTE_HANDLER) { return false; }
}
inline uint8_t* allocNear(uint64_t at) {
    SYSTEM_INFO si;
    GetSystemInfo(&si);
    const uint64_t gran = si.dwAllocationGranularity ? si.dwAllocationGranularity : 0x10000;
    const uint64_t lo = at > 0x7FF00000ull ? at - 0x7FF00000ull : gran, hi = at + 0x7FF00000ull;
    for (uint64_t d = gran; d < 0x7FF00000ull; d += gran)
        for (int sgn = 0; sgn < 2; ++sgn) {
            const uint64_t a = sgn ? ((at + d) & ~(gran - 1)) : ((at - d) & ~(gran - 1));
            if (a < lo || a > hi) continue;
            MEMORY_BASIC_INFORMATION mi;
            if (!VirtualQuery(reinterpret_cast<void*>(a), &mi, sizeof(mi)) || mi.State != MEM_FREE) continue;
            void* p = VirtualAlloc(reinterpret_cast<void*>(a), 0x1000, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE);
            if (p) return static_cast<uint8_t*>(p);
        }
    return nullptr;
}
inline bool swapBlockRaw(uint64_t block, const uint8_t* want, const uint8_t* expect) {
    bool ok = false;
    __try {
        alignas(16) LONG64 cmp[2];
        memcpy(cmp, expect, 16);
        LONG64 lo, hi;
        memcpy(&lo, want, 8);
        memcpy(&hi, want + 8, 8);
        ok = InterlockedCompareExchange128(reinterpret_cast<LONG64*>(block), hi, lo, cmp) != 0;
    } __except (EXCEPTION_EXECUTE_HANDLER) { ok = false; }
    return ok;
}
inline bool swapBlock(uint64_t block, const uint8_t* want, const uint8_t* expect) {
    DWORD old;
    if (!VirtualProtect(reinterpret_cast<void*>(block), 16, PAGE_EXECUTE_READWRITE, &old)) return false;
    const bool ok = swapBlockRaw(block, want, expect);
    VirtualProtect(reinterpret_cast<void*>(block), 16, old, &old);
    FlushInstructionCache(GetCurrentProcess(), reinterpret_cast<void*>(block), 16);
    return ok;
}

// The reason in Portuguese (shown through T()), "" when installed.
inline bool install() {
    g_base = reinterpret_cast<uint64_t>(getGameBase());
    uint32_t pe = 0, stamp = 0, size = 0;
    if (!g_base || !peek(g_base + 0x3C, &pe, 4) || pe < 0x40 || pe > 0x1000 || !peek(g_base + pe + 8, &stamp, 4) ||
        !peek(g_base + pe + 0x18 + 0x38, &size, 4)) { g_why = "não deu para ler o jogo"; return false; }
    if (stamp != kBuild || size != kImageSize) { g_why = "precisa do jogo 1.0.2.1"; return false; }
    const uint64_t site = g_base + kStoreRva, block = site & ~15ull;
    if (site + sizeof kStore > block + 16) { g_why = "o código do jogo não é o esperado"; return false; }
    if (!peek(block, g_orig, 16) || memcmp(g_orig + (site - block), kStore, sizeof kStore) != 0) {
        g_why = "outro mod já muda o campo de visão";
        return false;
    }
    g_body = allocNear(site);
    if (!g_body) { g_why = "sem memória perto do jogo"; return false; }
    uint8_t c[0x100];
    size_t n = 0;
    auto put = [&](std::initializer_list<uint8_t> b) { for (uint8_t x : b) c[n++] = x; };
    put({0x9C, 0x50, 0x51, 0x52, 0x41, 0x50, 0x41, 0x51, 0x41, 0x52, 0x41, 0x53});  // pushfq, volatile regs
    put({0x55, 0x48, 0x89, 0xE5, 0x48, 0x83, 0xE4, 0xF0, 0x48, 0x83, 0xEC, 0x70});  // frame, align, room
    put({0xC5, 0xF8, 0x11, 0x4C, 0x24, 0x20, 0xC5, 0xF8, 0x11, 0x54, 0x24, 0x30, 0xC5, 0xF8, 0x11, 0x5C, 0x24, 0x40,
         0xC5, 0xF8, 0x11, 0x64, 0x24, 0x50, 0xC5, 0xF8, 0x11, 0x6C, 0x24, 0x60});  // save xmm1-5
    put({0x48, 0x89, 0xCA});  // mov rdx, rcx
    put({0x48, 0x8B, 0x05});  // mov rax, [rip+slot]
    const int32_t disp = int32_t(kSlotOff - (n + 4));
    memcpy(c + n, &disp, 4);
    n += 4;
    put({0x48, 0x85, 0xC0, 0x74, 0x02, 0xFF, 0xD0});  // test rax; jz; call rax (xmm0 in, xmm0 out)
    put({0xC5, 0xF8, 0x10, 0x4C, 0x24, 0x20, 0xC5, 0xF8, 0x10, 0x54, 0x24, 0x30, 0xC5, 0xF8, 0x10, 0x5C, 0x24, 0x40,
         0xC5, 0xF8, 0x10, 0x64, 0x24, 0x50, 0xC5, 0xF8, 0x10, 0x6C, 0x24, 0x60});  // restore xmm1-5
    put({0x48, 0x89, 0xEC, 0x5D, 0x41, 0x5B, 0x41, 0x5A, 0x41, 0x59, 0x41, 0x58, 0x5A, 0x59, 0x58, 0x9D});
    put({0xC5, 0xFA, 0x11, 0x41, 0x50});  // the store we replaced
    put({0xFF, 0x25, 0, 0, 0, 0});        // jmp [rip]
    const uint64_t back = site + sizeof kStore;
    memcpy(c + n, &back, 8);
    n += 8;
    if (n > kSlotOff) { g_why = "erro interno"; return false; }
    memcpy(g_body, c, n);
    const uint64_t fn = reinterpret_cast<uint64_t>(&filter);
    memcpy(g_body + kSlotOff, &fn, 8);
    FlushInstructionCache(GetCurrentProcess(), g_body, 0x200);
    const int64_t rel = int64_t(reinterpret_cast<uint64_t>(g_body)) - int64_t(site + 5);
    if (rel < INT32_MIN || rel > INT32_MAX) { g_why = "fora de alcance"; return false; }
    uint8_t want[16];
    memcpy(want, g_orig, 16);
    const size_t at = size_t(site - block);
    want[at] = 0xE9;
    const int32_t rel32 = int32_t(rel);
    memcpy(want + at + 1, &rel32, 4);
    if (!swapBlock(block, want, g_orig)) { g_why = "não deu para mudar o código do jogo"; return false; }
    return true;
}

inline bool available() {
    if (!g_state) g_state = install() ? 1 : -1;
    return g_state > 0;
}

// pct: 100 is the game's own.
inline void set(bool on, int pct) {
    if (g_state > 0) g_scale.store(on ? pct / 100.f : 1.0f, std::memory_order_relaxed);
}

inline void shutdown() {
    if (g_state <= 0 || !g_body) return;
    g_scale.store(1.0f);
    const uint64_t site = g_base + kStoreRva, block = site & ~15ull;
    uint8_t now[16];
    if (peek(block, now, 16) && now[site - block] == 0xE9) swapBlock(block, g_orig, now);
    *reinterpret_cast<volatile uint64_t*>(g_body + kSlotOff) = 0;  // a thread still in the body skips the call
    g_state = 0;
}

}  // namespace fov
