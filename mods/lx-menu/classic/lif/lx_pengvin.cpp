// Hosts the classic LX Menu on the native PengVIn ABI. No ScriptHook or VISE DLL is loaded here.
#include <windows.h>
#include <pengvin_mod.h>
#include <shvi/shvi.h>

#include "script_tasks.hpp"
#include "lx_pengvin_text.hpp"

#include <array>
#include <atomic>
#include <bit>
#include <cstring>

extern "C" int shvi_plugin_load(const shvi_api* api);
extern "C" void shvi_plugin_unload();
extern "C" void lx_link_menu();

namespace {
namespace tasks = vise::port::script_tasks;

constexpr uint32_t kTitleBuild = 1794606036u;
constexpr uint64_t kCheckOwnerRva = 0x4F61E80;
constexpr uint64_t kPinRva = 0x381A110, kUnpinRva = 0x205D410;

const pengvin_host_api_t* host = nullptr;
tasks::Bridge taskBridge;
shvi_keyboard_fn keyCallback = nullptr;
void* keyUser = nullptr;
std::atomic<bool> capturesKeys{false};
std::atomic<uint32_t> viewWidth{0}, viewHeight{0};
lxtext::FontCache letters;

struct Script {
    shvi_script_fn entry = nullptr;
    void* user = nullptr;
    uint64_t handle = 0;
};
std::array<Script, 2> scripts{};

struct Pin {
    alignas(16) std::array<uint32_t, 8> storage{};
    uintptr_t owner = 0;
    uint64_t task = 0;
};
std::array<Pin, 8> pins{};

struct NativeCall {
    uint64_t hash = 0;
    std::array<uint64_t, 32> args{};
    std::array<uint64_t, 16> results{};
    size_t count = 0;
    bool overflow = false;
};
thread_local NativeCall native;

pengvin_utf8_t textView(const char* text) {
    return {reinterpret_cast<const uint8_t*>(text), std::strlen(text)};
}

void logLine(const char* line) {
    host->log(host->ctx, PENGVIN_LOG_INFO, textView(line));
}

void startScript(uintptr_t user) {
    auto& script = *reinterpret_cast<Script*>(user);
    script.entry(script.user);
}

int registerScript(void*, shvi_script_fn entry, void* user) {
    for (auto& script : scripts) {
        if (script.handle) continue;
        script = {entry, user, 0};
        script.handle = host->fibers.spawn(host->fibers.ctx, startScript, reinterpret_cast<uintptr_t>(&script));
        return script.handle ? SHVI_OK : SHVI_E_NOT_READY;
    }
    return SHVI_E_INVALID_ARG;
}

void unregisterScripts(void*) {
    for (auto& script : scripts) {
        if (script.handle) host->fibers.cancel(host->fibers.ctx, script.handle);
        script = {};
    }
    host->input_ext.set_pad_keys(host->input_ext.ctx, false);
    keyCallback = nullptr;
    keyUser = nullptr;
}

int registerKeyboard(shvi_keyboard_fn callback, void* user) {
    keyCallback = callback;
    keyUser = user;
    host->input_ext.set_pad_keys(host->input_ext.ctx, true);
    return SHVI_OK;
}

bool onKey(uintptr_t, uint8_t key, bool down, uint16_t, uint8_t) {
    if (keyCallback) keyCallback(key, down ? 1 : 0, keyUser);
    return key == VK_F5 || (capturesKeys.load(std::memory_order_relaxed) &&
        (key == VK_RETURN || key == VK_ESCAPE || key == VK_BACK || (key >= VK_LEFT && key <= VK_DOWN)));
}

void scriptWait(uint32_t ms) { host->fibers.wait(host->fibers.ctx, ms); }

void nativeInit(uint64_t hash) {
    native.hash = hash;
    native.count = 0;
    native.overflow = false;
}

void nativePush(uint64_t cell) {
    if (native.count < native.args.size()) native.args[native.count++] = cell;
    else native.overflow = true;
}

uint64_t* nativeCall() {
    native.results.fill(0);
    if (native.overflow) return native.results.data();
    const auto& draw = host->draw2d;
    static const uint64_t rect = shvi_engine_hash("UI_DRAW_RECT");
    static const uint64_t text = shvi_engine_hash("UI_DRAW_TEXT");
    static const uint64_t disable = shvi_engine_hash("UI_DISABLE_MENU_CONTROLS");
    const float w = static_cast<float>(viewWidth.load(std::memory_order_relaxed));
    const float h = static_cast<float>(viewHeight.load(std::memory_order_relaxed));
    const auto asFloat = [](uint64_t cell) { return std::bit_cast<float>(static_cast<uint32_t>(cell)); };
    const auto& a = native.args;
    if (native.hash == rect && native.count == 5) {
        const float rw = asFloat(a[2]) * w, rh = asFloat(a[3]) * h;
        draw.rect(draw.ctx, asFloat(a[0]) * w, asFloat(a[1]) * h, rw, rh, uint32_t(a[4]));
    } else if (native.hash == text && native.count == 7) {
        const auto* label = reinterpret_cast<const char*>(a[0]);
        const float x = asFloat(a[1]) * w, y = asFloat(a[2]) * h, height = asFloat(a[3]) * h;
        if (label && !letters.paint(draw, label, x, y, height, uint32_t(a[5]), int32_t(a[6]), int32_t(a[4]))) {
            draw.text(draw.ctx, textView(label), x, y, height / 16.0f, uint32_t(a[5]), int32_t(a[6]));
        }
    } else if (native.hash == disable) {
        capturesKeys.store(true, std::memory_order_relaxed);
        host->input.block_title(host->input.ctx, PENGVIN_BLOCK_KEYBOARD | PENGVIN_BLOCK_PAD_NAV);
    } else {
        host->natives.invoke(native.hash, a.data(), native.count, native.results.data(), native.results.size());
    }
    return native.results.data();
}

int nativeExists(uint64_t hash) { return host->natives.exists(hash) ? 1 : 0; }

bool readMemory(uintptr_t addr, void* out, size_t size) noexcept {
    return host->memory.read(addr, static_cast<uint8_t*>(out), size);
}

bool queryMemory(uintptr_t addr, vise::core::ScriptMemoryRegion& region) noexcept {
    pengvin_memory_region_t info{};
    info.size = sizeof(info);
    if (!host->regions.query(host->regions.ctx, addr, &info) || info.state != PENGVIN_MEM_COMMIT ||
        (info.protect & (PAGE_NOACCESS | PAGE_GUARD)) || info.region_size > UINTPTR_MAX - info.base) return false;
    region = {info.base, info.base + info.region_size, (info.protect & 0xEEu) != 0,
              (info.protect & 0xF0u) != 0, info.allocation_base};
    return true;
}

const tasks::Memory memory{readMemory, queryMemory, nullptr};
tasks::SpawnMemoryState& taskMemory() {
    thread_local tasks::SpawnMemoryState current;
    return tasks::sync(current, taskBridge);
}

bool callTitle(uintptr_t address, const uint64_t* args, size_t count, uint64_t* result = nullptr) {
    uint64_t value = 0;
    uint32_t fault = 0;
    if (!host->memory.call_win64(address, args, count, &value, &fault)) return false;
    if (result) *result = value;
    return true;
}

int ownerTick() {
    if (!host->natives.on_script_thread() || host->title_timestamp != kTitleBuild) return SHVI_E_NOT_READY;
    uint32_t owner = 0;
    const uint64_t args[]{reinterpret_cast<uintptr_t>(&owner)};
    return callTitle(host->title_base + kCheckOwnerRva, args, 1) && owner ? SHVI_OK : SHVI_E_NOT_READY;
}

uint32_t taskToken(size_t type) {
    auto& state = taskMemory();
    uintptr_t context = 0, getter = 0;
    bool faulted = false;
    const uintptr_t thread = host->natives.script_thread();
    if (!tasks::program_getter(state, memory, host->memory.title_tls_block(), thread, context, getter, faulted)) return 0;
    uint64_t program = 0;
    if (!callTitle(getter, &context, 1, &program)) return 0;
    uintptr_t table = 0;
    uint32_t count = 0;
    if (!tasks::program_task_table(state, memory, program, table, count, faulted)) return 0;
    return tasks::task_token(taskBridge, state, memory, program, table, count, type, thread != 0, tasks::Clock::now());
}

int nativeTask(uint64_t hash, uint64_t type, const uint64_t* args, uint32_t argc, uint64_t* task) {
    if (!task || !args) return SHVI_E_INVALID_ARG;
    *task = 0;
    constexpr uint64_t ped = 0x50C400F33D4A0D55ull, vehicle = 0xB160382E3F59FF92ull;
    const bool createPed = hash == 0x84FAC91ED5FE7B56ull && type == ped && argc == 13;
    const bool createVehicle = hash == 0xE964952958DEF7B3ull && type == vehicle && argc == 13;
    const bool giveItem = hash == 0xF6B90B9A3B4F8493ull && type == vehicle && argc == 9;
    if (!createPed && !createVehicle && !giveItem) return SHVI_E_UNSUPPORTED;
    if (!host->natives.exists(hash)) {
        logLine("LX F5: o motor não expõe a função de tarefa para este item");
        return SHVI_E_UNSUPPORTED;
    }
    if (ownerTick() != SHVI_OK) return SHVI_E_NOT_READY;
    const uint32_t token = taskToken(createPed ? 0 : 2);
    if (!token) return SHVI_E_NOT_READY;
    uint64_t cells[16]{};
    std::memcpy(cells, args, argc * sizeof(*args));
    cells[argc] = token;
    if (!host->natives.invoke(hash, cells, argc + 1, task, 1) || !host->memory.is_readable(*task, 0x40)) {
        *task = 0;
        return SHVI_E_INVALID_ARG;
    }
    return SHVI_OK;
}

uintptr_t collector() {
    return tasks::collector(taskMemory(), memory, host->memory.title_tls_block(), host->natives.script_thread());
}

int pinObject(uint64_t task, uint64_t* handle) {
    if (!handle || !host->natives.on_script_thread() || !host->memory.is_readable(task, 0x40)) return SHVI_E_INVALID_ARG;
    const auto owner = collector();
    if (!owner) return SHVI_E_NOT_READY;
    for (size_t i = 0; i < pins.size(); ++i) {
        auto& pin = pins[i];
        if (pin.task) continue;
        const uint64_t args[]{reinterpret_cast<uintptr_t>(pin.storage.data()), task};
        if (!callTitle(host->title_base + kPinRva, args, 2) || !pin.storage[0]) return SHVI_E_NOT_READY;
        pin.owner = owner;
        pin.task = task;
        *handle = i + 1;
        return SHVI_OK;
    }
    return SHVI_E_NOT_READY;
}

int unpinObject(uint64_t handle) {
    if (handle == 0 || handle > pins.size()) return SHVI_E_INVALID_ARG;
    auto& pin = pins[handle - 1];
    if (!host->natives.on_script_thread() || !pin.task || pin.owner != collector()) return SHVI_E_NOT_READY;
    const uint64_t args[]{reinterpret_cast<uintptr_t>(pin.storage.data()), 0};
    if (!callTitle(host->title_base + kUnpinRva, args, 2)) return SHVI_E_NOT_READY;
    pin = {};
    return SHVI_OK;
}

int taskDone(uint64_t task, int32_t* done) {
    if (!done || !host->natives.on_script_thread()) return SHVI_E_INVALID_ARG;
    for (const auto& pin : pins) {
        uint64_t status = 0;
        if (pin.task == task && task && readMemory(task + 16, &status, sizeof(status))) {
            *done = ((status >> 16) & 0xFF) >= 5 ? 1 : 0;
            return SHVI_OK;
        }
    }
    return SHVI_E_NOT_READY;
}

void onTick(uintptr_t, uint32_t, double, bool) { capturesKeys.store(false, std::memory_order_relaxed); }

void onOverlay(uintptr_t, const pengvin_overlay_t* surface) {
    viewWidth.store(static_cast<uint32_t>(surface->width), std::memory_order_relaxed);
    viewHeight.store(static_cast<uint32_t>(surface->height), std::memory_order_relaxed);
}

void shutdown(uintptr_t) { shvi_plugin_unload(); }

const shvi_api menuApi{
    .size = sizeof(shvi_api),
    .abi_major = SHVI_ABI_MAJOR,
    .abi_minor = SHVI_ABI_MINOR,
    .log = logLine,
    .script_register = registerScript,
    .module_unregister = unregisterScripts,
    .script_wait = scriptWait,
    .native_init = nativeInit,
    .native_push64 = nativePush,
    .native_call = nativeCall,
    .keyboard_register = registerKeyboard,
    .native_exists = nativeExists,
    .script_object_pin = pinObject,
    .script_object_unpin = unpinObject,
    .script_native_task = nativeTask,
    .script_task_is_completed = taskDone,
    .script_owner_tick = ownerTick,
};
}  // namespace

#ifdef LX_MENU_CARGO
extern "C" bool lx_pengvin_entry(const pengvin_host_api_t* api, pengvin_mod_callbacks_t* callbacks) {
#else
extern "C" __declspec(dllexport) bool pengvin_mod_entry(const pengvin_host_api_t* api, pengvin_mod_callbacks_t* callbacks) {
#endif
    if (!api || !callbacks || api->abi_version != PENGVIN_MOD_ABI_VERSION ||
        api->size < offsetof(pengvin_host_api_t, detours) || callbacks->size < sizeof(*callbacks) ||
        !api->regions.query || !api->fibers.spawn || !api->input_ext.set_pad_keys) return false;
    host = api;
    lx_link_menu();
    taskBridge.reset(api->title_base, api->title_image_size);
    if (shvi_plugin_load(&menuApi) != SHVI_OK) {
        shvi_plugin_unload();
        return false;
    }
    callbacks->tick = onTick;
    callbacks->overlay = onOverlay;
    callbacks->on_key = onKey;
    callbacks->shutdown = shutdown;
    logLine("LX Menu nativo carregado: F5 disponível com VISE desligado");
    return true;
}
