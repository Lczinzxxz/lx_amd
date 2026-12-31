// ViceHook 0.38.0's calls that 0.34.0 did not have yet: gravity, and what a menu needs to change ViceHook's own two keys.
// WingVIn's addition. The way gravity is set is ViceHook's (src/gravity.cpp, MIT, Copyright (c) 2026 Ethan Aldrich): the
// physics' own function takes it as a vector and gives every car its share, which counts twice, so the cars get the share
// of normal gravity once more after it.

namespace {

constexpr float kNormalGravity = 9.8f, kLowestGravity = 1.6f;
constexpr uintptr_t kGravitySetRva = 0x59B2640u, kGravityResetRva = 0x59B2620u, kGravityCarsRva = 0x1CA5040u,
                    kGravityCarRva = 0x11D9480u;

struct Gravity {
    HMODULE holder{};           // whose strength is in, null when it is the title's own
    float want{kNormalGravity};
    bool pending{};             // `want` is not in yet
    int faults{};
    uintptr_t strength{}, cars{}; // where the title keeps its strength and the pointer to its cars' pool
    int known{-1};
};
std::recursive_mutex g_gravity_mutex;
Gravity g_gravity; // g_gravity_mutex

// Where the call or jump goes, or the operand is, whose rel32 is at `at`. 0 when it cannot be read.
uintptr_t rel32_target(uintptr_t at) noexcept
{
    int32_t rel = 0;
    return memRead(reinterpret_cast<const void*>(at), &rel, sizeof(rel)) ? at + 4u + static_cast<intptr_t>(rel) : 0u;
}

// Whether the title's four functions are the ones this was tried with, by their first bytes and by who calls whom.
bool gravity_known(Gravity& g) noexcept
{
    if (g.known >= 0)
        return g.known != 0;
    const uintptr_t base = reinterpret_cast<uintptr_t>(getGameBase());
    if (base < 0x10000u || getGameVersion() != kStoryBuild)
        return false;
    const auto starts = [base](uintptr_t rva, std::initializer_list<uint8_t> want) noexcept {
        std::array<uint8_t, 13> now{};
        return want.size() <= now.size() && memRead(reinterpret_cast<const void*>(base + rva), now.data(), want.size()) &&
               std::equal(want.begin(), want.end(), now.begin());
    };
    const uintptr_t set = base + kGravitySetRva, reset = base + kGravityResetRva, cars = base + kGravityCarsRva;
    g.known = starts(kGravitySetRva, {0xC5, 0xF8, 0x28, 0x01, 0xC5, 0xE8, 0x57, 0xD2, 0xC4, 0xE2, 0x79, 0x18, 0x25}) &&
              starts(kGravityResetRva, {0x48, 0x83, 0xEC, 0x38, 0xC5, 0xF8, 0x28, 0x05}) &&
              starts(kGravityCarsRva, {0x56, 0x57, 0x48, 0x83, 0xEC, 0x38, 0xC5, 0xF8, 0x29, 0x74, 0x24, 0x20, 0x48}) &&
              rel32_target(reset + 0x16u) == set && rel32_target(set + 0xC1u) == cars &&
              rel32_target(cars + 0x74u) == base + kGravityCarRva;
    g.strength = rel32_target(set + 0x5Fu);
    g.cars = rel32_target(cars + 0xFu);
    if (g.known == 0)
        log_to_host(VISE_LOG_WARN, "[ViceHook] gravity: the title's code is not the one this was made for");
    return g.known != 0;
}

float gravity_now(const Gravity& g) noexcept
{
    float now = 0.0f;
    return memRead(reinterpret_cast<const void*>(g.strength), &now, sizeof(now)) ? now : 0.0f;
}

// Every car the title's function will visit has a model: it reads it without a look. Its own walk over the slots taken.
bool gravity_cars_ready(const Gravity& g) noexcept
{
    bool ready = false;
    const bool ran = vise::compat::vh_platform::guarded_call([&]() noexcept {
        const auto* pool = *reinterpret_cast<const uint8_t* const*>(g.cars);
        if (!pool)
            return;
        const auto* cars = *reinterpret_cast<const uint8_t* const*>(pool);
        const uint32_t size = *reinterpret_cast<const uint32_t*>(pool + 8), cap = *reinterpret_cast<const uint32_t*>(pool + 0xC);
        const auto* slots = *reinterpret_cast<const uint32_t* const*>(pool + 0x28);
        const uint32_t mask = *reinterpret_cast<const uint32_t*>(pool + 0x30);
        if (cap > 0x20000u || (cap && size <= 0x448u))
            return;
        for (uint32_t i = 0; cars && i < cap; ++i)
            if (!(~slots[i] & mask) &&
                !(*reinterpret_cast<const uint64_t*>(cars + static_cast<uint64_t>(i) * size + 8) & ~uint64_t{0xF}))
                return;
        ready = true;
    });
    return ran && ready;
}

void gravity_try(Gravity& g) noexcept
{
    if (!gravity_cars_ready(g))
        return;
    const uintptr_t base = reinterpret_cast<uintptr_t>(getGameBase());
    const bool ran = vise::compat::vh_platform::guarded_call([&]() noexcept {
        if (g.want == kNormalGravity) {
            reinterpret_cast<void(__fastcall*)()>(base + kGravityResetRva)();
            return;
        }
        alignas(16) const float down[4] = {0.0f, 0.0f, -g.want, 0.0f};
        reinterpret_cast<void(__fastcall*)(const float*)>(base + kGravitySetRva)(down);
        reinterpret_cast<void(__fastcall*)(float)>(base + kGravityCarsRva)(1.0f);
    });
    if (ran || ++g.faults >= 3)
        g.pending = false;
    if (!ran && !g.pending)
        log_to_host(VISE_LOG_WARN, "[ViceHook] gravity: the title's function faulted, given up");
}

BOOL gravity_want(HMODULE holder, float strength) noexcept
{
    auto& g = g_gravity;
    g.holder = holder;
    g.want = strength;
    g.pending = true;
    g.faults = 0;
    gravity_try(g);
    return g.pending || std::fabs(gravity_now(g) - strength) < 0.01f;
}

void gravity_tick() noexcept
{
    std::scoped_lock lock(g_gravity_mutex);
    if (g_gravity.pending && gravity_known(g_gravity))
        gravity_try(g_gravity);
}

// The title's own gravity comes back, in the next tick, with the plugin that changed it gone.
void gravity_drop(HMODULE module, bool all) noexcept
{
    std::scoped_lock lock(g_gravity_mutex);
    if (g_gravity.holder && (all || g_gravity.holder == module)) {
        g_gravity.holder = nullptr;
        g_gravity.want = kNormalGravity;
        g_gravity.pending = true;
        g_gravity.faults = 0;
    }
}

// What a plugin is told when it asks whether a call works here: -2 for a call that is not from this file.
int vh0380_feature(const char* name) noexcept
{
    const std::string_view call = name ? name : "";
    if (call == "gravitySet" || call == "gravityReset" || call == "gravityGet") {
        std::scoped_lock lock(g_gravity_mutex);
        return gravity_known(g_gravity) ? 1 : 0;
    }
    return call == "getHookKeyName" || call == "getHookKeyDefault" || call == "resetHookKeys" || call == "passHookKeys" ? 1 : -2;
}

} // namespace

VH_API BOOL gravitySet(HMODULE module, float strength)
{
    if (!module || !(strength >= kLowestGravity && strength <= kNormalGravity) || !native_on_script_fiber())
        return FALSE;
    std::scoped_lock lock(g_gravity_mutex);
    return gravity_known(g_gravity) ? gravity_want(module, strength) : FALSE;
}

VH_API BOOL gravityReset(HMODULE module)
{
    if (!module || !native_on_script_fiber())
        return FALSE;
    std::scoped_lock lock(g_gravity_mutex);
    return g_gravity.holder == module && gravity_known(g_gravity) ? gravity_want(nullptr, kNormalGravity) : FALSE;
}

VH_API float gravityGet(void)
{
    std::scoped_lock lock(g_gravity_mutex);
    return gravity_known(g_gravity) ? gravity_now(g_gravity) : 0.0f;
}

// There is no console here, so its key is always 0.
VH_API int getHookKeyDefault(int which)
{
    return which < 0 || which >= VH_KEY_COUNT ? -1 : which == VH_KEY_RELOAD ? VK_SCROLL : 0;
}

VH_API int getHookKeyName(int which, char* out, int cap)
{
    const int vk = getHookKey(which);
    if (vk < 0)
        return -1;
    if (vk == VK_SCROLL)
        return copy_utf8("Scroll Lock", out, cap);
    return keyToText(static_cast<DWORD>(vk), out, cap);
}

VH_API BOOL resetHookKeys(void)
{
    return setHookKey(VH_KEY_RELOAD, getHookKeyDefault(VH_KEY_RELOAD));
}

// Until then ViceHook's own keys go to the plugins' handlers and do nothing else: a menu waits for a key to give one of them.
VH_API void passHookKeys(int ms)
{
    g_hook_keys_passed.store(ms > 0 ? GetTickCount64() + static_cast<uint64_t>(std::min(ms, 1000)) : 0u,
                             std::memory_order_release);
}
