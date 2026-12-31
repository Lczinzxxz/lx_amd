// ScriptHook VI - header-only C++ convenience layer over the C ABI (shvi.h).
// Nothing here crosses the DLL boundary, so it can evolve freely.
#pragma once
#include "shvi.h"

#include <chrono>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string_view>
#include <type_traits>

namespace shvi {

struct Vector3 {  // script vector: each component sits in its own 8-byte slot
    float x; std::uint32_t _px;
    float y; std::uint32_t _py;
    float z; std::uint32_t _pz;
};
static_assert(sizeof(Vector3) == 24);

namespace sdk {
// constexpr twin of shvi_engine_hash(): engine function names -> invoke hash.
constexpr std::uint64_t EngineHash(std::string_view name) {
    std::uint32_t h = 0;
    std::size_t i = 0, n = name.size();
    bool quoted = n && name[0] == '"';
    if (quoted) ++i;
    for (; i < n && !(quoted && name[i] == '"'); ++i) {
        char c = name[i];
        if (c >= 'A' && c <= 'Z') c = static_cast<char>(c - 'A' + 'a');
        else if (c == '\\') c = '/';
        h += static_cast<std::uint8_t>(c);
        h += h << 10;
        h ^= h >> 6;
    }
    h += h << 3;
    h ^= h >> 11;
    h += h << 15;
    return SHVI_ENGINE_HASH_TAG | h;
}
}  // namespace sdk

inline const shvi_api*& api() { static const shvi_api* p = nullptr; return p; }

template <class T>
inline std::uint64_t to_slot(T v) {
    static_assert(sizeof(T) <= 8, "native arguments are at most 8 bytes");
    if constexpr (std::is_same_v<T, float>) {
        return shvi_f2u(v);
    } else if constexpr (std::is_same_v<T, bool>) {
        return v ? 1u : 0u;
    } else if constexpr (std::is_pointer_v<T>) {
        return reinterpret_cast<std::uintptr_t>(v);
    } else if constexpr (std::is_enum_v<T>) {
        return static_cast<std::uint64_t>(static_cast<std::underlying_type_t<T>>(v));
    } else if constexpr (std::is_signed_v<T>) {
        return static_cast<std::uint64_t>(static_cast<std::int64_t>(v));  // sign-extend like the VM
    } else {
        return static_cast<std::uint64_t>(v);
    }
}

template <class R>
inline R from_slots(const std::uint64_t* slots) {
    if constexpr (std::is_void_v<R>) {
        return;
    } else if constexpr (std::is_same_v<R, bool>) {
        return (slots[0] & 0xFF) != 0;
    } else {
        static_assert(std::is_trivially_copyable_v<R> && sizeof(R) <= 32);
        R r;
        std::memcpy(&r, slots, sizeof(R));
        return r;
    }
}

// invoke<std::uint32_t>(sdk::EngineHash("STRING_HASH"), "name", 0u)
template <class R = void, class... Args>
inline R invoke(std::uint64_t hash, Args... args) {
    const shvi_api* a = api();
    a->native_init(hash);
    (a->native_push64(to_slot(args)), ...);
    return from_slots<R>(a->native_call());
}

inline void wait(std::uint32_t ms = 0) { api()->script_wait(ms); }

// ABI 1.2 entity calls. Older hosts report SHVI_E_UNSUPPORTED / nullptr.
inline int world_get_all(std::uint32_t kind, shvi_entity_ref* out, int max) {
    const shvi_api* a = api();
    return SHVI_API_HAS(a, world_get_all) ? a->world_get_all(kind, out, max) : SHVI_E_UNSUPPORTED;
}
inline void* entity_ptr(const shvi_entity_ref& ref) {
    const shvi_api* a = api();
    return SHVI_API_HAS(a, entity_ptr) ? a->entity_ptr(&ref) : nullptr;
}

// ABI 1.3 module statics (VI's getGlobalPtr). nullptr on older hosts.
template <class T = void>
inline T* static_ptr(std::uint32_t program, std::uint32_t module, std::uint32_t field) {
    const shvi_api* a = api();
    return SHVI_API_HAS(a, static_ptr) ? static_cast<T*>(a->static_ptr(program, module, field)) : nullptr;
}

// ABI 1.4 present callbacks. Older hosts report SHVI_E_UNSUPPORTED.
inline int present_register(shvi_present_fn fn, void* user = nullptr) {
    const shvi_api* a = api();
    return SHVI_API_HAS(a, present_register) ? a->present_register(fn, user) : SHVI_E_UNSUPPORTED;
}
inline int present_unregister(shvi_present_fn fn, void* user = nullptr) {
    const shvi_api* a = api();
    return SHVI_API_HAS(a, present_unregister) ? a->present_unregister(fn, user) : SHVI_E_UNSUPPORTED;
}

// ABI 1.5: is this native name bound in the running build? false on older hosts.
inline bool native_exists(std::uint64_t hash) {
    const shvi_api* a = api();
    return SHVI_API_HAS(a, native_exists) && a->native_exists(hash) != 0;
}
inline bool native_exists(std::string_view name) { return native_exists(sdk::EngineHash(name)); }

// ABI 1.6: call a function of a linked script program. SHVI_E_UNSUPPORTED on older hosts.
inline int script_function_call(std::uint32_t program, std::uint32_t offset, const std::uint64_t* args, std::uint32_t argc,
                                std::uint64_t* ret, std::uint32_t retc) {
    const shvi_api* a = api();
    return SHVI_API_HAS(a, script_function_call) ? a->script_function_call(program, offset, args, argc, ret, retc)
                                                 : SHVI_E_UNSUPPORTED;
}

// ABI 1.7: keep a script object (a Task) alive until unpinned. SHVI_E_UNSUPPORTED on older hosts.
inline int script_object_pin(std::uint64_t object, std::uint64_t* pin) {
    const shvi_api* a = api();
    return a && SHVI_API_HAS(a, script_object_pin) && a->script_object_pin ? a->script_object_pin(object, pin) : SHVI_E_UNSUPPORTED;
}
inline int script_object_unpin(std::uint64_t pin) {
    const shvi_api* a = api();
    return a && SHVI_API_HAS(a, script_object_unpin) && a->script_object_unpin ? a->script_object_unpin(pin) : SHVI_E_UNSUPPORTED;
}

// ABI 1.9: start an async native with a closed Task type (see shvi.h). SHVI_E_UNSUPPORTED on older hosts.
inline int script_native_task(std::uint64_t native, std::uint64_t taskType, const std::uint64_t* args, std::uint32_t argc,
                              std::uint64_t* task) {
    const shvi_api* a = api();
    return a && SHVI_API_HAS(a, script_native_task) && a->script_native_task
               ? a->script_native_task(native, taskType, args, argc, task)
               : SHVI_E_UNSUPPORTED;
}
inline int script_native_task(std::string_view native, std::uint64_t taskType, const std::uint64_t* args,
                              std::uint32_t argc, std::uint64_t* task) {
    return script_native_task(sdk::EngineHash(native), taskType, args, argc, task);
}
// ABI 1.9: true in *done once the task has finished (the game's Task.IsCompleted). SHVI_E_UNSUPPORTED on older hosts.
inline int script_task_is_completed(std::uint64_t task, bool* done) {
    const shvi_api* a = api();
    std::int32_t d = 0;
    const int rc = a && SHVI_API_HAS(a, script_task_is_completed) && a->script_task_is_completed
                       ? a->script_task_is_completed(task, &d)
                       : SHVI_E_UNSUPPORTED;
    if (done) *done = rc == SHVI_OK && d != 0;
    return rc;
}

// ABI 1.9: natives called while this object lives run as the running script `program`
// (see shvi.h script_context_enter). Ok() is false when no such script runs.
// A wait (shvi::wait, the game's WAIT, NativeTask::Wait) ends the context: natives after it run as the
// plugin's own script again, and Ok() no longer says otherwise. Make a new ScriptContext after a wait.
class ScriptContext {
public:
    explicit ScriptContext(std::uint32_t program) : a_(api()) {
        ok_ = a_ && SHVI_API_HAS(a_, script_context_leave) && a_->script_context_enter && a_->script_context_leave &&
              a_->script_context_enter(program) == SHVI_OK;
    }
    // After a wait the host has already ended the context; its leave then returns SHVI_E_INVALID_ARG.
    ~ScriptContext() {
        if (ok_) a_->script_context_leave();
    }
    ScriptContext(const ScriptContext&) = delete;
    ScriptContext& operator=(const ScriptContext&) = delete;
    bool Ok() const { return ok_; }

private:
    const shvi_api* a_;
    bool ok_ = false;
};

namespace sdk {
// Copies game memory. Returns false for a null or low address. MSVC builds also return false
// instead of crashing when the read faults; other compilers have no such guard.
inline bool ReadMemory(void* out, std::uint64_t at, std::size_t size) {
    if (!out || at < 0x10000 || at + size < at) return false;
#if defined(_MSC_VER)
    __try {
        std::memcpy(out, reinterpret_cast<const void*>(at), size);
        return true;
    } __except (1) {
        return false;
    }
#else
    std::memcpy(out, reinterpret_cast<const void*>(at), size);
    return true;
#endif
}
}  // namespace sdk

// A script array returned by a native. Read it inside the ScriptContext the native needed.
class ScriptArray {
public:
    static constexpr std::uint64_t kCount = 0x08, kStride = 0x10, kData = 0x28;
    static constexpr std::uint32_t kMaxCount = 0x10000;

    explicit ScriptArray(std::uint64_t address) : at_(address) {
        ok_ = sdk::ReadMemory(&count_, at_ + kCount, 4) && sdk::ReadMemory(&stride_, at_ + kStride, 4) &&
              count_ <= kMaxCount && (count_ == 0 || stride_ != 0);
        if (!ok_) count_ = stride_ = 0;
    }
    bool Ok() const { return ok_; }
    std::uint32_t Count() const { return count_; }
    std::uint32_t Stride() const { return stride_; }
    // Copies the first `size` bytes of element i. False when i is out of range, size is larger than an element, or the read faults.
    bool Read(std::uint32_t i, void* out, std::size_t size) const {
        return ok_ && i < count_ && size <= stride_ &&
               sdk::ReadMemory(out, at_ + kData + static_cast<std::uint64_t>(i) * stride_, size);
    }
    template <class T>
    bool Read(std::uint32_t i, T* out) const {
        static_assert(std::is_trivially_copyable_v<T>);
        return Read(i, out, sizeof(T));
    }

private:
    std::uint64_t at_ = 0;
    std::uint32_t count_ = 0, stride_ = 0;
    bool ok_ = false;
};

// An async native started with script_native_task. The task stays pinned while this object lives.
class NativeTask {
public:
    NativeTask(std::uint64_t native, std::uint64_t taskType, const std::uint64_t* args, std::uint32_t argc) {
        rc_ = script_native_task(native, taskType, args, argc, &task_);
        if (rc_ == SHVI_OK && !task_) rc_ = SHVI_E_NOT_READY;
        if (rc_ == SHVI_OK) rc_ = script_object_pin(task_, &pin_);
        pinned_ = rc_ == SHVI_OK;
    }
    ~NativeTask() {
        if (pinned_) script_object_unpin(pin_);
    }
    NativeTask(const NativeTask&) = delete;
    NativeTask& operator=(const NativeTask&) = delete;

    // SHVI_OK once the task is started and pinned, else the failing call's code.
    int Result() const { return rc_; }
    bool Started() const { return pinned_; }
    std::uint64_t Handle() const { return task_; }
    bool Done() const {
        bool done = false;
        return pinned_ && script_task_is_completed(task_, &done) == SHVI_OK && done;
    }
    // Waits until the task is done or timeoutMs of real time passes. Script callbacks only. Its waits end open ScriptContexts.
    bool Wait(std::uint32_t timeoutMs, std::uint32_t pollMs = 50) const {
        const auto until = std::chrono::steady_clock::now() + std::chrono::milliseconds(timeoutMs);
        while (pinned_) {
            if (Done()) return true;
            if (std::chrono::steady_clock::now() >= until) return false;
            wait(pollMs);
        }
        return false;
    }

private:
    std::uint64_t task_ = 0, pin_ = 0;
    int rc_ = SHVI_E_UNSUPPORTED;
    bool pinned_ = false;
};

// ABI 1.8: the game's own HUD text (subtitle line, help box). SHVI_E_UNSUPPORTED on older hosts.
inline int hud_subtitle_show(const char* text, std::int32_t duration_ms = -1) {
    const shvi_api* a = api();
    return SHVI_API_HAS(a, hud_subtitle_show) ? a->hud_subtitle_show(text, duration_ms) : SHVI_E_UNSUPPORTED;
}
inline int hud_subtitle_clear() {
    const shvi_api* a = api();
    return SHVI_API_HAS(a, hud_subtitle_clear) ? a->hud_subtitle_clear() : SHVI_E_UNSUPPORTED;
}
inline int hud_help_show(const char* text, std::int32_t duration_ms = -1, std::uint64_t* id = nullptr) {
    const shvi_api* a = api();
    std::uint64_t ignored = 0;
    return SHVI_API_HAS(a, hud_help_show) ? a->hud_help_show(text, duration_ms, id ? id : &ignored)
                                          : SHVI_E_UNSUPPORTED;
}
inline int hud_help_clear(std::uint64_t id) {
    const shvi_api* a = api();
    return SHVI_API_HAS(a, hud_help_clear) ? a->hud_help_clear(id) : SHVI_E_UNSUPPORTED;
}
// ABI 1.10. SHVI_OK: natives that act for the running script work on this tick. SHVI_E_NOT_READY: ask again on
// the next ticks (the core sends a tick where they do). A host without the function answers SHVI_OK: try anyway.
inline int script_owner_tick() {
    const shvi_api* a = api();
    return SHVI_API_HAS(a, script_owner_tick) ? a->script_owner_tick() : SHVI_OK;
}

}  // namespace shvi
