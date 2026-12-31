#include "vicehook_pad.hpp"

#include <vise/compat/vicehook_v010.h>

#include <algorithm>
#include <array>
#include <atomic>
#include <cstdlib>
#include <cstring>
#include <chrono>
#include <condition_variable>
#include <mutex>


namespace vise::compat {
namespace {

constexpr WORD kPadNavigation = 0x300Fu; // A, B and d-pad.

struct PadPacket {
    DWORD sequence;
    VhPad pad;
};
static_assert(sizeof(PadPacket) == 16);

template <typename Function>
Function symbol(HMODULE module, const char* name) noexcept
{
    return module ? reinterpret_cast<Function>(GetProcAddress(module, name)) : nullptr;
}

void merge_pad(VhPad& combined, const VhPad& pad) noexcept
{
    const auto strongest = [](SHORT a, SHORT b) {
        return std::abs(static_cast<int>(a)) >= std::abs(static_cast<int>(b)) ? a : b;
    };
    combined.buttons |= pad.buttons;
    combined.leftTrigger = std::max(combined.leftTrigger, pad.leftTrigger);
    combined.rightTrigger = std::max(combined.rightTrigger, pad.rightTrigger);
    combined.thumbLX = strongest(combined.thumbLX, pad.thumbLX);
    combined.thumbLY = strongest(combined.thumbLY, pad.thumbLY);
    combined.thumbRX = strongest(combined.thumbRX, pad.thumbRX);
    combined.thumbRY = strongest(combined.thumbRY, pad.thumbRY);
}

bool pad_in_use(const VhPad& pad) noexcept
{
    return pad.buttons != 0 || pad.leftTrigger != 0 || pad.rightTrigger != 0 ||
           pad.thumbLX != 0 || pad.thumbLY != 0 || pad.thumbRX != 0 || pad.thumbRY != 0;
}

// Keep an already-loaded provider resident through the driver's last call.
struct Provider {
    HMODULE module{};
    explicit Provider(const wchar_t* name) noexcept { GetModuleHandleExW(0, name, &module); }
    ~Provider() { if (module) FreeLibrary(module); }
};

bool read_xinput(VhPad& combined, bool& active) noexcept
{
    active = false;
    using Read = DWORD (WINAPI*)(DWORD, PadPacket*);
    constexpr const wchar_t* names[] = {L"xinput1_4.dll", L"xinput1_3.dll", L"xinput9_1_0.dll"};
    for (const wchar_t* name : names) {
        const Provider provider(name);
        const auto module = provider.module;
        // Prefer raw physical XInput state so vise-mnk's synthetic virtual pad
        // never loops keyboard bindings back into ViceHook as gamepad input.
        auto state = symbol<Read>(module, "vise_xinput_get_raw_state");
        if (!state)
            state = symbol<Read>(module, "vise_xinput_get_compat_state");
        if (!state)
            state = symbol<Read>(module, "XInputGetState");
        if (!state)
            continue;
        bool connected = false;
        for (DWORD index = 0; index < 4; ++index) {
            PadPacket packet{};
            if (state(index, &packet) == ERROR_SUCCESS) {
                if (pad_in_use(packet.pad))
                    active = true;
                merge_pad(combined, packet.pad);
                connected = true;
            }
        }
        if (connected)
            return true;
    }
    return false;
}

bool read_sdl(VhPad& combined, bool& active, int& sdl_type) noexcept
{
    active = false;
    sdl_type = 0;
    const Provider provider(L"SDL3.dll");
    const auto module = provider.module;
    const auto enumerate = symbol<uint32_t* (*)(int*)>(module, "SDL_GetGamepads");
    const auto find = symbol<void* (*)(uint32_t)>(module, "SDL_GetGamepadFromID");
    const auto button = symbol<bool (*)(void*, int)>(module, "SDL_GetGamepadButton");
    const auto axis = symbol<int16_t (*)(void*, int)>(module, "SDL_GetGamepadAxis");
    const auto release = symbol<void (*)(void*)>(module, "SDL_free");
    const auto type_of = symbol<int (*)(void*)>(module, "SDL_GetGamepadType");
    const auto name_of = symbol<const char* (*)(void*)>(module, "SDL_GetGamepadName");
    // Prevent a concurrent close between looking up a borrowed pad and
    // reading its buttons. SDL's joystick lock is recursive.
    const auto lock = symbol<void (*)()>(module, "SDL_LockJoysticks");
    const auto unlock = symbol<void (*)()>(module, "SDL_UnlockJoysticks");
    if (!enumerate || !find || !button || !axis || !release || !lock || !unlock)
        return false;
    lock();
    struct Unlock { void (*fn)(); ~Unlock() { fn(); } } guard{unlock};
    int count = 0;
    auto* pads = enumerate(&count);
    if (!pads)
        return false;
    constexpr std::array<WORD, 15> buttons{
        0x1000, 0x2000, 0x4000, 0x8000, 0x0020, 0x0400, 0x0010, 0x0040,
        0x0080, 0x0100, 0x0200, 0x0001, 0x0002, 0x0004, 0x0008};
    const auto invert = [](int16_t value) { return static_cast<SHORT>(std::min(-value, 32767)); };
    const auto trigger = [](int16_t value) {
        return static_cast<BYTE>(std::max(static_cast<int>(value), 0) * 255 / 32767);
    };
    bool connected = false;
    for (int index = 0; index < count; ++index) {
        // Use the layer's open controllers without acquiring ownership of them.
        auto* device = find(pads[index]);
        if (!device)
            continue;
        if (name_of) {
            const char* dev_name = name_of(device);
            if (dev_name && std::strcmp(dev_name, "VISE Virtual Controller") == 0)
                continue;
        }
        VhPad pad{};
        for (int key = 0; key < static_cast<int>(buttons.size()); ++key) {
            if (button(device, key))
                pad.buttons |= buttons[key];
        }
        pad.thumbLX = axis(device, 0);
        pad.thumbLY = invert(axis(device, 1));
        pad.thumbRX = axis(device, 2);
        pad.thumbRY = invert(axis(device, 3));
        pad.leftTrigger = trigger(axis(device, 4));
        pad.rightTrigger = trigger(axis(device, 5));
        const int kind = type_of ? type_of(device) : 0;
        if (pad_in_use(pad)) {
            active = true;
            sdl_type = kind;
        } else if (!active) {
            sdl_type = kind;
        }
        merge_pad(combined, pad);
        connected = true;
    }
    release(pads);
    return connected;
}

std::atomic<int> g_pad_kind{0};

bool sample_pad(VhPad& pad) noexcept
{
    pad = {};
    bool xinput_active = false;
    bool sdl_active = false;
    int sdl_type = 0;
    const bool xinput = read_xinput(pad, xinput_active);
    const bool sdl = read_sdl(pad, sdl_active, sdl_type);
    const int next = vh_pad_kind_observe(g_pad_kind.load(std::memory_order_relaxed),
                                         xinput, xinput_active, sdl, sdl_active, sdl_type);
    g_pad_kind.store(next, std::memory_order_relaxed);
    return xinput || sdl;
}

// Driver discovery (especially disconnected XInput slots) and SDL can
// block. Coalesce requests from keyboard dispatch and script fibers. Never
// hold the snapshot lock during a driver call or wait for a sample on tick.
struct PadSampler {
    using Clock = std::chrono::steady_clock;
    std::mutex mutex;
    std::condition_variable wake;
    HANDLE worker{};
    bool requested = false;
    bool stopping = false;
    VhPad latest{};
    bool connected = false;
    Clock::time_point sampled{};

    void run() noexcept
    {
        std::unique_lock lock(mutex);
        for (;;) {
            wake.wait(lock, [&] { return requested || stopping; });
            if (stopping)
                return;
            requested = false;
            lock.unlock();
            VhPad pad{};
            const bool ok = sample_pad(pad);
            lock.lock();
            latest = pad;
            connected = ok;
            sampled = Clock::now();
        }
    }
};

PadSampler sampler;

struct KeySampler {
    std::mutex mutex;
    std::condition_variable wake;
    HANDLE worker{};
    bool requested = false;
    bool stopping = false;
    std::array<std::atomic<bool>, 256> down{};

    void run() noexcept
    {
        for (;;) {
            {
                std::unique_lock lock(mutex);
                wake.wait(lock, [&] { return requested || stopping; });
                if (stopping)
                    return;
                requested = false;
            }
            for (int vk = 1; vk <= 254; ++vk)
                down[static_cast<size_t>(vk)].store((GetAsyncKeyState(vk) & 0x8000) != 0, std::memory_order_relaxed);
        }
    }
};

KeySampler keys;

} // namespace

void live_vicehook_keys(std::array<bool, 256>& down) noexcept
{
    for (size_t vk = 0; vk < down.size(); ++vk)
        down[vk] = keys.down[vk].load(std::memory_order_relaxed);
    std::unique_lock lock(keys.mutex, std::try_to_lock);
    if (!lock.owns_lock() || keys.stopping)
        return;
    if (!keys.worker)
        keys.worker = CreateThread(nullptr, 0, [](void*) -> DWORD {
            keys.run();
            return 0;
        }, nullptr, 0, nullptr);
    keys.requested = true;
    keys.wake.notify_one();
}

bool read_vicehook_pad(VhPad& pad) noexcept
{
    using namespace std::chrono_literals;
    // WingVIn: a reader never waits for the worker; one that finds the lock taken gives its last answer again.
    static thread_local VhPad last{};
    static thread_local bool last_connected = false;
    std::unique_lock lock(sampler.mutex, std::try_to_lock);
    if (!lock.owns_lock()) {
        pad = last;
        return last_connected;
    }
    pad = {};
    last = {};
    last_connected = false;
    if (sampler.stopping)
        return false;
    if (!sampler.worker) {
        sampler.worker = CreateThread(nullptr, 0, [](void*) -> DWORD {
            sampler.run();
            return 0;
        }, nullptr, 0, nullptr);
        if (!sampler.worker)
            return false;
    }
    const auto age = PadSampler::Clock::now() - sampler.sampled;
    if (!sampler.requested && age >= (sampler.connected ? 2ms : 100ms)) {
        sampler.requested = true;
        sampler.wake.notify_one();
    }
    if (!sampler.connected || age > 250ms)
        return false;
    pad = sampler.latest;
    last = pad;
    last_connected = true;
    return true;
}

void stop_vicehook_pad() noexcept
{
    {
        std::lock_guard lock(keys.mutex);
        keys.stopping = true;
        keys.wake.notify_one();
    }
    if (keys.worker) {
        WaitForSingleObject(keys.worker, INFINITE);
        CloseHandle(keys.worker);
    }
    {
        std::lock_guard lock(keys.mutex);
        keys.worker = nullptr;
        keys.stopping = keys.requested = false;
        for (auto& key : keys.down)
            key.store(false, std::memory_order_relaxed);
    }
    {
        std::lock_guard lock(sampler.mutex);
        sampler.stopping = true;
        sampler.wake.notify_one();
    }
    if (sampler.worker) {
        WaitForSingleObject(sampler.worker, INFINITE);
        CloseHandle(sampler.worker);
    }
    std::lock_guard lock(sampler.mutex);
    sampler.worker = nullptr;
    sampler.stopping = sampler.requested = sampler.connected = false;
    sampler.sampled = {};
    g_pad_kind.store(0, std::memory_order_relaxed);
}

int vicehook_pad_kind() noexcept
{
    return g_pad_kind.load(std::memory_order_relaxed);
}

void set_vicehook_pad_suppress_mask(uint16_t mask) noexcept
{
    using SetMask = void (WINAPI*)(WORD);
    const auto set_mask = symbol<SetMask>(GetModuleHandleW(L"xinput1_4.dll"),
                                         "vise_xinput_set_compat_suppress_mask");
    if (set_mask)
        set_mask(static_cast<WORD>(mask));
}

void block_vicehook_pad_navigation(bool block) noexcept
{
    set_vicehook_pad_suppress_mask(block ? kPadNavigation : 0u);
}

} // namespace vise::compat
