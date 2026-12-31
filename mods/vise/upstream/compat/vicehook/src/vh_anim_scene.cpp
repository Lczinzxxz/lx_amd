#include "vh_anim_scene.hpp"
#include <vise/game_call.hpp>
#include <vise_natives.hpp>
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
#include <vicehook_platform.hpp>
#endif

#include <algorithm>
#include <array>
#include <bit>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <limits>
#include <mutex>

namespace {

enum Method : size_t {
    start, loaded, started, playing, state_hash, place, bind_entity, scene_handle,
    write_bool, write_int, write_float, write_hash,
    read_bool, read_int, read_float, read_hash, method_count
};

constexpr std::array<uint32_t, method_count> names{
    0x903552FE, 0xD1C980A8, 0x152D01D0, 0xC5177966, 0x10A7CDD7, 0x5EC0ED81, 0xD54B0BF6, 0x8CECD385,
    0x21CAE173, 0x2DED4D7A, 0x2678B63B, 0x9F72484A,
    0xB1F0B127, 0x990AC877, 0x44293574, 0x0267B6DB
};

struct BuiltinCall {
    uint64_t* arguments;
    uint64_t* results;
    uint64_t reserved[6]{};
};
using Builtin = void (VISE_GAME_CALL *)(BuiltinCall*);
using Methods = std::array<Builtin, method_count>;
using Result = std::array<uint64_t, 4>;

struct EnterRequest {
    uint64_t reserved{};
    uint64_t handle[2]{};
    uint32_t entry{};
    float blend = -1.f;
    uint64_t flags = 9;
    uint32_t timeout_ms = 20000;
    float defaults[3]{-1.f, -1.f, -1.f};
    uint64_t padding{};
};
static_assert(sizeof(EnterRequest) == 0x40 && offsetof(EnterRequest, timeout_ms) == 0x28);

struct Scene {
    int id{};
    HMODULE owner{};
    void* context{};
    decltype(vise_vh_compat_services_v1::scene_target) target{};
    decltype(vise_vh_compat_services_v1::scene_release) release{};
    uintptr_t lease{};
    uintptr_t type{};
    Methods methods{};
    EnterRequest request{};
};

std::mutex scene_mutex;
std::array<Scene, 16> scenes{};
int next_id = 1;

// Keep SEH outside scopes that own locks. All title metadata walks and
// builtin invocations below run inside this boundary.
template<class F>
bool guarded(const F& fn) noexcept
{
#if defined(_WIN32) && defined(_MSC_VER)
    __try {
        return fn();
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#elif !defined(_WIN32) || defined(PENGVIN_NATIVE)
    bool ok = false;
    return vise::compat::vh_platform::guarded_call([&] { ok = fn(); }) && ok;
#else
    return fn();
#endif
}

template<class T = uintptr_t>
T field(uintptr_t base, size_t offset)
{
    T value{};
    if (base >= 0x10000u && base <= UINTPTR_MAX - offset - sizeof(T))
        std::memcpy(&value, reinterpret_cast<const void*>(base + offset), sizeof(T));
    return value;
}

struct Interface {
    uintptr_t record{};
    uint32_t token{};
};

// The 1.0.2.1 VM stores imported types in ranges of 136-byte descriptors.
// Search the active program and its root, preferring the primary interface.
Interface scene_interface(uintptr_t program)
{
    Interface alternate{};
    for (auto scope : {program, field(program, 0x270)}) {
        const auto ranges = field(scope, 0x148);
        const auto count = field<uint32_t>(scope, 0x144);
        if (!ranges || count > 256)
            continue;
        for (uint32_t i = 0; i < count; ++i) {
            const auto range = ranges + i * 24u;
            const auto records = field(field(range, 0), 0x30);
            const auto first = field<uint32_t>(range, 16);
            const auto end = field<uint32_t>(range, 20);
            if (!records || end <= first || end - first > 200000)
                continue;
            for (uint32_t j = 0; j < end - first; ++j) {
                const auto record = records + j * 0x88u;
                const auto hash = field(record, 0x10);
                if (hash == 0x4672013ED3CDCAC8ull)
                    return {record, first + j};
                if (hash == 0xC4C00828E4029999ull && !alternate.record)
                    alternate = {record, first + j};
            }
        }
    }
    return alternate;
}

bool resolve_methods(Scene& scene, const vise_vh_scene_v1& vm)
{
    const auto iface = scene_interface(vm.program);
    const auto declarations = field(iface.record, 0x28);
    const auto count = field<uint32_t>(iface.record, 0x30);
    const auto vtable = field(scene.type, 0x58);
    const auto slots = field<uint16_t>(scene.type, 0x7E);
    const auto map = field(scene.type, 0x60);
    const auto interfaces = field<uint16_t>(scene.type, 0x80);
    if (!declarations || !count || count > 4096 || !map || interfaces > 16 || !vtable || !vm.methods)
        return false;

    std::array<uint16_t, method_count> offsets{};
    offsets.fill(UINT16_MAX);
    uint32_t span = 0;
    for (uint32_t i = 0; i < count; ++i) {
        const auto decl = declarations + i * 32u;
        const auto slot = field<uint16_t>(decl, 0x12);
        span = std::max(span, slot + 1u);
        if ((field<uint16_t>(decl, 0x10) & 0x410u) != 0x410u)
            continue;
        const auto hash = field<uint32_t>(decl, 0);
        for (size_t m = 0; m < names.size(); ++m)
            if (names[m] == hash && offsets[m] == UINT16_MAX)
                offsets[m] = slot;
    }

    // A root import can use a different token space. In that case accept
    // only a unique interface occupying the exact tail of this vtable.
    uint32_t base = slots, tail = slots;
    unsigned matches = 0;
    for (unsigned i = 0; i < interfaces; ++i) {
        const auto token = field<uint32_t>(map, 8u * i);
        const auto first = field<uint32_t>(map, 8u * i + 4u);
        if (token == iface.token) {
            base = first;
            break;
        }
        if (!(token & 0x80000000u) && first < slots && slots - first == span) {
            tail = first;
            ++matches;
        }
    }
    if (base == slots && matches == 1)
        base = tail;
    if (base >= slots)
        return false;
    for (size_t m = 0; m < offsets.size(); ++m) {
        const auto slot = base + offsets[m];
        if (slot >= slots)
            return false;
        const auto entry = field(vtable, slot * 8u);
        const auto index = entry & 0xFFFFu;
        if ((entry >> 32) != 0xFFu || index >= vm.method_count)
            return false;
        const auto code = field(field(vm.methods, index * 8u), 0x20);
        if (!code)
            return false;
        scene.methods[m] = reinterpret_cast<Builtin>(code);
    }
    return true;
}

Scene* find_scene(int id)
{
    for (auto& scene : scenes)
        if (scene.id == id)
            return &scene;
    return nullptr;
}

void discard(Scene& scene)
{
    scene.release(scene.context, scene.lease);
    scene = {};
}

uintptr_t object_type(uintptr_t object)
{
    return field(object, 0) & 0x00FFFFFFFFFFFFFFull;
}

bool invoke(Scene* scene, size_t method, Result& result, std::array<uint64_t, 5> args = {})
{
    if (!scene || !scene->lease)
        return false;
    return guarded([&] {
        const auto object = scene->target(scene->context, scene->lease);
        if (!object || object_type(object) != scene->type)
            return false;
        alignas(16) uint64_t cells[12]{object};
        std::copy(args.begin(), args.end(), cells + 1);
        BuiltinCall call{cells, result.data()};
        scene->methods[method](&call);
        return true;
    });
}

} // namespace

namespace vise::compat {

int make_scene(const vise_vh_compat_services_v1& services, HMODULE owner,
               uint32_t scene, const float* origin) noexcept
{
    if (!services.scene_pin || !services.scene_release || !services.scene_target)
        return 0;
    std::array<uint64_t, 5> placement{};
    if (origin && !guarded([&] {
            std::memcpy(placement.data(), origin, 3 * sizeof(float));
            placement[3] = std::bit_cast<uint32_t>(origin[3]);
            placement[4] = 2;
            return true;
        }))
        return 0;

    std::lock_guard lock(scene_mutex);
    auto* slot = find_scene(0);
    if (!slot)
        return 0;
    nativeInit(natives::ANIMSCENE::CREATE_ANIM_SCENE);
    for (uint32_t cell : {scene, 0u, 0u, 0u, 1u})
        nativePush64(cell);
    const auto object = nativeCall()[0];
    vise_vh_scene_v1 vm{};
    if (!object || !services.scene_pin(services.ctx, object, &vm) || !vm.lease)
        return 0;
    slot->owner = owner;
    slot->context = services.ctx;
    slot->target = services.scene_target;
    slot->release = services.scene_release;
    slot->lease = vm.lease;
    Result result{};
    if (!guarded([&] {
            slot->type = object_type(slot->target(slot->context, slot->lease));
            return slot->type && resolve_methods(*slot, vm);
        }) || (origin && !invoke(slot, place, result, placement))) {
        discard(*slot);
        return 0;
    }
    slot->id = next_id;
    do {
        next_id = next_id == std::numeric_limits<int>::max() ? 1 : next_id + 1;
    } while (find_scene(next_id));
    return slot->id;
}

void drop_scenes(HMODULE owner) noexcept
{
    std::lock_guard lock(scene_mutex);
    for (auto& scene : scenes)
        if (scene.id && (!owner || scene.owner == owner))
            discard(scene);
}

} // namespace vise::compat

VH_API BOOL animSceneRelease(int id)
{
    std::lock_guard lock(scene_mutex);
    auto* scene = find_scene(id);
    if (!id || !scene)
        return FALSE;
    discard(*scene);
    return TRUE;
}

VH_API int animSceneList(int* out, int cap)
{
    if (cap < 0 || (cap && !out))
        return -1;
    std::lock_guard lock(scene_mutex);
    int count = 0;
    for (const auto& scene : scenes) {
        if (!scene.id)
            continue;
        if (count < cap)
            out[count] = scene.id;
        ++count;
    }
    return count;
}

VH_API BOOL animSceneBind(int id, uint32_t entry, Entity entity)
{
    std::lock_guard lock(scene_mutex);
    Result result{};
    return invoke(find_scene(id), bind_entity, result, {entry, entity.a, entity.b}) &&
           static_cast<uint8_t>(result[0]) == 0;
}

VH_API BOOL animSceneStart(int id)
{
    std::lock_guard lock(scene_mutex);
    Result result{};
    return invoke(find_scene(id), start, result);
}

VH_API BOOL animSceneEnter(int id, Ped ped, uint32_t entry)
{
    std::lock_guard lock(scene_mutex);
    auto* scene = find_scene(id);
    Result result{};
    if (!invoke(scene, scene_handle, result))
        return FALSE;
    scene->request = {};
    scene->request.handle[0] = result[0];
    scene->request.handle[1] = result[1];
    scene->request.entry = entry;
    nativeInit(vise::natives::TASK::TASK_ENTER_ANIM_SCENE);
    nativePush64(ped.a);
    nativePush64(ped.b);
    nativePush64(reinterpret_cast<uintptr_t>(&scene->request));
    return nativeCall()[0] != 0;
}

VH_API int animSceneState(int id, uint32_t* state)
{
    if (state)
        *state = 0;
    std::lock_guard lock(scene_mutex);
    auto* scene = find_scene(id);
    Result ready{}, begun{}, active{}, hash{};
    if (!invoke(scene, loaded, ready) || !invoke(scene, started, begun) ||
        !invoke(scene, playing, active) || (state && !invoke(scene, state_hash, hash)))
        return -1;
    if (state)
        *state = static_cast<uint32_t>(hash[0]);
    // The VM can clear its started flag once playback begins.
    return (ready[0] & 255u ? 1 : 0) | (active[0] & 255u ? 6 : begun[0] & 255u ? 2 : 0);
}

VH_API BOOL animSceneSet(int id, uint32_t var, int kind, double value)
{
    if (!std::isfinite(value))
        return FALSE;
    uint32_t bits{};
    switch (kind) {
    case VH_SCENE_BOOL: bits = value != 0; break;
    case VH_SCENE_INT:
        if (value < INT32_MIN || value > INT32_MAX)
            return FALSE;
        bits = static_cast<uint32_t>(static_cast<int32_t>(value));
        break;
    case VH_SCENE_FLOAT:
        if (std::abs(value) > std::numeric_limits<float>::max())
            return FALSE;
        bits = std::bit_cast<uint32_t>(static_cast<float>(value));
        break;
    case VH_SCENE_HASH:
        if (value < INT32_MIN || value > UINT32_MAX)
            return FALSE;
        bits = static_cast<uint32_t>(static_cast<int64_t>(value));
        break;
    default: return FALSE;
    }
    std::lock_guard lock(scene_mutex);
    Result result{};
    return invoke(find_scene(id), write_bool + static_cast<size_t>(kind - 1), result, {var, bits});
}

VH_API BOOL animSceneGet(int id, uint32_t var, int kind, double* out)
{
    if (!out)
        return FALSE;
    *out = 0;
    if (kind < VH_SCENE_BOOL || kind > VH_SCENE_HASH)
        return FALSE;
    std::lock_guard lock(scene_mutex);
    Result result{};
    if (!invoke(find_scene(id), read_bool + static_cast<size_t>(kind - 1), result, {var}))
        return FALSE;
    const auto bits = static_cast<uint32_t>(result[0]);
    switch (kind) {
    case VH_SCENE_BOOL: *out = (bits & 255u) != 0; break;
    case VH_SCENE_INT: *out = std::bit_cast<int32_t>(bits); break;
    case VH_SCENE_FLOAT: *out = std::bit_cast<float>(bits); break;
    case VH_SCENE_HASH: *out = bits; break;
    }
    return TRUE;
}
