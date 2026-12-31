// larping menu - the game layer: entities, spawning, weapons, model change, weather.
//
// Much of this is ported from Kerosene (MIT, github.com/ACDevkit/Kerosene), where each piece was worked out in
// game on GTA VI 1.0.2.1: the creation tasks and the inventory give (spawn.cpp), the model changer (game.cpp),
// weapons as inventory items (weapons.cpp), the weather call and the rain/snow modules (weather.cpp) and the
// factory presets that are this build's paint and parts (vehpresets.cpp). Comments say where each came from.
#pragma once

#include <cstdio>
#include <intrin.h>

#include <array>
#include <deque>
#include <functional>
#include <shvi/shvi.h>

#include "i18n.hpp"

// Provided by the ScriptHook VI shim (lx_vh_shim.cpp).
extern "C" {
int lxNativeTask(uint64_t id, uint64_t typeHash, const uint64_t* args, uint32_t argc, uint64_t* task);
int lxTaskPin(uint64_t task, uint64_t* pin);
int lxTaskUnpin(uint64_t pin);
int lxTaskDone(uint64_t task, int32_t* done);
int lxOwnerTick();
}

namespace game {

// ---------------------------------------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------------------------------------
struct Toast {
    std::string text;
    ULONGLONG until;
};
inline std::vector<Toast> g_toasts;

inline void notify(const std::string& s) {
    if (g_toasts.size() >= 3) g_toasts.erase(g_toasts.begin());
    g_toasts.push_back({s, GetTickCount64() + 2800});
    logLine(("LIF: " + s).c_str());
}

inline std::string fmt(const char* f, ...) {
    char b[256];
    va_list a;
    va_start(a, f);
    vsnprintf(b, sizeof(b), i18n::format(f), a);
    va_end(a);
    return b;
}

inline uint32_t joaat(const char* s) {
    uint32_t h = 0;
    for (; *s; s++) {
        h += static_cast<uint8_t>(tolower(static_cast<uint8_t>(*s)));
        h += h << 10;
        h ^= h >> 6;
    }
    h += h << 3;
    h ^= h >> 11;
    h += h << 15;
    return h;
}

// ---------------------------------------------------------------------------------------------------------
// Jobs: work that waits for the game (spawning, giving, changing model) runs on a second script fiber, so the
// menu keeps drawing meanwhile. Both fibers run on the game's script tick, one after the other: no locks.
// ---------------------------------------------------------------------------------------------------------
struct Job {
    std::string label;
    std::function<void()> fn;
};
inline std::deque<Job> g_jobs;
inline std::string g_busy;  // what the worker is doing now ("" when idle)

inline bool post(std::string label, std::function<void()> fn) {
    if (g_jobs.size() >= 16) {
        notify("Aguarde: muitas tarefas na fila");
        return false;
    }
    g_jobs.push_back({std::move(label), std::move(fn)});
    return true;
}

// ---------------------------------------------------------------------------------------------------------
// Entities
// ---------------------------------------------------------------------------------------------------------
inline Vector3 vec(float x, float y, float z) { return Vector3{x, y, z, 0}; }
inline Ped me() { return PLAYER::PLAYER_PED_ID(); }
inline int player() { return PLAYER::GET_PLAYER_INDEX(); }
inline Vehicle vehicle() { return PED::GET_VEHICLE_PED_IS_USING(me(), FALSE); }
inline Entity mover() {
    Vehicle v = vehicle();
    return v.valid() ? v : me();
}
inline bool exists(const Entity& e) { return e.valid() && ENTITY::DOES_ENTITY_EXIST(e); }
inline std::vector<Entity> g_ours;  // entities created by the menu

inline bool worldReady(bool allowCinematicCamera = false) {
    return !DLC::GET_IS_LOADING_SCREEN_ACTIVE() && !CAM::IS_SCREEN_FADED_OUT() &&
           !CAM::IS_SCREEN_FADING_OUT() && !STREAMING::IS_PLAYER_SWITCH_IN_PROGRESS() &&
           (allowCinematicCamera || !CAM::IS_CINEMATIC_CAM_RENDERING());
}

inline bool playerReady(const Ped& ped, bool allowCinematicCamera = false) {
    return exists(ped) && me() == ped && !ENTITY::IS_ENTITY_DEAD(ped) && worldReady(allowCinematicCamera);
}

inline bool ownsEntity(const Entity& e) {
    return std::find(g_ours.begin(), g_ours.end(), e) != g_ours.end();
}
inline Vector3 coords(const Entity& e) { return ENTITY::GET_ENTITY_COORDS(e, FALSE); }
inline float heading(const Entity& e) { return ENTITY::GET_ENTITY_HEADING(e); }
inline Vector3 offset(const Entity& e, float x, float y, float z) {
    return ENTITY::GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS(e, vec(x, y, z));
}
inline void teleport(const Entity& e, Vector3 p) { ENTITY::SET_ENTITY_COORDS(e, p, FALSE, FALSE, FALSE, FALSE, -1.0f); }
inline float dist(Vector3 a, Vector3 b) {
    float dx = a.x - b.x, dy = a.y - b.y, dz = a.z - b.z;
    return std::sqrt(dx * dx + dy * dy + dz * dz);
}

inline bool groundZ(Vector3 at, float* z) {
    alignas(16) float found[4] = {};
    alignas(16) float normal[4] = {};
    at.z = 1000.f;
    if (!MISC::GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD(at, reinterpret_cast<Any>(found), reinterpret_cast<Any>(normal)))
        return false;
    *z = found[0];
    return std::isfinite(*z);
}

// Model natives take 64-bit keys; natives.h types them as 32-bit hashes, so they go through invoke (Kerosene).
inline bool cell8(uint64_t c) { return (c & 0xFF) != 0; }
inline uint64_t modelOf(const Entity& e) { return e.valid() ? vh::invoke<uint64_t>(0x6DEF2C9A2589560Cull, e) : 0; }
inline void releaseModel(uint64_t k) {
    if (k) vh::invoke<void>(0xD742B065B5269106ull, k);
}
inline bool loadModel(uint64_t k, int timeoutMs) {
    if (!k) return false;
    vh::invoke<void>(0x9DB903CF05D701C5ull, k, FALSE);
    for (int waited = 0; waited < timeoutMs; waited += 50) {
        if (cell8(vh::invoke<uint64_t>(0x622A2E49ED7C4747ull, k))) return true;
        WAIT(50);
        vh::invoke<void>(0x9DB903CF05D701C5ull, k, FALSE);
    }
    return cell8(vh::invoke<uint64_t>(0x622A2E49ED7C4747ull, k));
}

// Kerosene game.cpp: the DELETE_* natives take the address of a reference and clear it.
inline bool deleteEntity(Entity e) {
    if (!exists(e)) return true;
    if (e == me() || e == vehicle()) return false;
    const bool ours = ownsEntity(e);
    if (!ours && ENTITY::IS_ENTITY_A_MISSION_ENTITY(e)) return false;
    const bool ped = ENTITY::IS_ENTITY_A_PED(e);
    const bool car = ENTITY::IS_ENTITY_A_VEHICLE(e);
    if (ped && PED::IS_PED_IN_ANY_VEHICLE(e, FALSE, FALSE, FALSE)) return false;
    if (car && (exists(VEHICLE::GET_PED_IN_VEHICLE_SEAT(e, -1)) ||
                VEHICLE::GET_VEHICLE_NUMBER_OF_PASSENGERS(e) > 0)) return false;
    // The active script must own the entity. Only reclaim entities made by this menu.
    if (lxOwnerTick() != SHVI_OK) return false;
    ENTITY::SET_ENTITY_AS_MISSION_ENTITY(e, TRUE, ours);
    Entity ref = e;
    if (ped) PED::DELETE_PED(reinterpret_cast<Any>(&ref));
    else if (car) VEHICLE::DELETE_VEHICLE(reinterpret_cast<Any>(&ref));
    else ENTITY::DELETE_ENTITY(reinterpret_cast<Any>(&ref));
    if (exists(e)) return false;
    std::erase(g_ours, e);
    return true;
}

// The ped in a seat (-1 driver), and which seat a ped is in (-2: not in that vehicle).
inline int seatOf(const Ped& p, const Vehicle& v) {
    if (!exists(v)) return -2;
    for (int s = -1; s < 16; ++s)
        if (VEHICLE::GET_PED_IN_VEHICLE_SEAT(v, s) == p) return s;
    return -2;
}

// ---------------------------------------------------------------------------------------------------------
// What is around you (Kerosene game.cpp / world.cpp): the game's nearby lists are managed arrays (count at
// +0x10, 16-byte references from +0x28) and short (about 16), so the lists of the peds found are read too.
// ---------------------------------------------------------------------------------------------------------
namespace vspawn {
inline bool readable(uint64_t p, size_t n);
}
template <typename Fill, typename Accept>
inline void scanManaged(Fill fill, Accept accept) {
    alignas(16) uint64_t buf[8] = {};
    fill(reinterpret_cast<Any>(buf));
    uint64_t arr = buf[0];
    if (!vspawn::readable(arr, 0x30)) return;
    const uint64_t* q = reinterpret_cast<const uint64_t*>(arr);
    uint64_t count = q[2];
    if (count == 0 || count > 512 || !vspawn::readable(arr + 0x28, size_t(count) * 16)) return;
    for (uint64_t i = 0; i < count; ++i) {
        Entity e;
        e.a = q[5 + i * 2];
        e.b = q[6 + i * 2];
        if (e.valid()) accept(e);
    }
}

inline void nearby(float radius, std::vector<Ped>* peds, std::vector<Vehicle>* vehs) {
    Ped self = me();
    if (!self.valid()) return;
    Vector3 c = coords(self);
    Vehicle mine = vehicle();
    auto addPed = [&](const Entity& e) {
        if (!peds || e == self || peds->size() >= 120) return;
        for (const Ped& o : *peds)
            if (o == e) return;
        if (!ENTITY::DOES_ENTITY_EXIST(e) || !ENTITY::IS_ENTITY_A_PED(e) || PED::IS_PED_A_PLAYER(e)) return;
        if (dist(coords(e), c) <= radius) peds->push_back(e);
    };
    auto addVeh = [&](const Entity& e) {
        if (!vehs || e == mine || vehs->size() >= 80) return;
        for (const Vehicle& o : *vehs)
            if (o == e) return;
        if (!ENTITY::DOES_ENTITY_EXIST(e) || !ENTITY::IS_ENTITY_A_VEHICLE(e)) return;
        if (dist(coords(e), c) <= radius) vehs->push_back(e);
    };
    std::vector<Ped> found;
    auto collect = [&](const Entity& e) {
        if (found.size() < 40 && ENTITY::DOES_ENTITY_EXIST(e) && ENTITY::IS_ENTITY_A_PED(e)) found.push_back(e);
        addPed(e);
    };
    scanManaged([&](Any b) { PED::GET_PED_NEARBY_PEDS(self, b, -1); }, collect);
    if (vehs) scanManaged([&](Any b) { PED::GET_PED_NEARBY_VEHICLES(self, b); }, addVeh);
    const size_t first = found.size();
    for (size_t i = 0; i < first && i < 12; ++i) {  // one hop: the lists of the peds found
        scanManaged([&](Any b) { PED::GET_PED_NEARBY_PEDS(found[i], b, -1); }, addPed);
        if (vehs) scanManaged([&](Any b) { PED::GET_PED_NEARBY_VEHICLES(found[i], b); }, addVeh);
    }
}

// ---------------------------------------------------------------------------------------------------------
// Creation tasks and the inventory give: Kerosene spawn.cpp (MIT), itself ViceHook's sequence with the game's
// TLS slot found at run time. Build 1.0.2.1 only; ViceHook's own spawn* are the fallback.
// ---------------------------------------------------------------------------------------------------------
namespace vspawn {
constexpr uint32_t kBuild = 1794606036u;
constexpr uint64_t kPinRva = 0x381A110, kUnpinRva = 0x205D410;
constexpr uint64_t kVehicleTask = 0xB160382E3F59FF92ull, kPedTask = 0x50C400F33D4A0D55ull;
constexpr uint64_t kCreateVehicle = 0xE964952958DEF7B3ull, kCreatePed = 0x84FAC91ED5FE7B56ull;
// VISE owns the script tokens and holds these requests until the title completes them.
constexpr uint64_t kTrackedVehicle = 0x5649534554525631ull, kTrackedPed = 0x5649534554525031ull;
constexpr uint64_t kTrackedResult = 0x5649534554525231ull, kTrackedRelease = 0x5649534554525831ull;
constexpr uint64_t kTrackedCancel = 0x5649534554524331ull;
constexpr uint64_t kGiveInventoryItem = 0x5649534547495631ull;
constexpr uint32_t kFitReplace = 2, kFitStore = 3;
inline uint64_t g_imgLo = 0, g_imgHi = 0;
inline int g_slot = -1;

inline bool readable(uint64_t p, size_t n) {
    if (p < 0x10000 || p + n < p) return false;
    MEMORY_BASIC_INFORMATION mi;
    for (uint64_t q = p & ~0xFFFull; q < p + n; q += 0x1000) {
        if (!VirtualQuery(reinterpret_cast<void*>(q), &mi, sizeof(mi)) || mi.State != MEM_COMMIT ||
            (mi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) || !(mi.Protect & 0xEE))
            return false;
    }
    return true;
}
inline uint64_t rd64(uint64_t p) { return readable(p, 8) ? *reinterpret_cast<uint64_t*>(p) : 0; }
inline uint32_t rd32(uint64_t p) { return readable(p, 4) ? *reinterpret_cast<uint32_t*>(p) : 0; }

inline bool imageRange() {
    if (g_imgHi) return true;
    uint64_t base = reinterpret_cast<uint64_t>(getGameBase());
    if (!readable(base, 0x400)) return false;
    uint32_t pe = rd32(base + 0x3C);
    uint32_t size = rd32(base + pe + 0x18 + 0x38);
    if (!size) return false;
    g_imgLo = base;
    g_imgHi = base + size;
    return true;
}
inline bool inImage(uint64_t p) { return p >= g_imgLo && p < g_imgHi; }
inline uint64_t blockAt(int slot) { return rd64(__readgsqword(0x58) + uint64_t(slot) * 8); }

inline uint64_t programVia(int slot) {
    uint64_t blk = blockAt(slot);
    uint64_t ctx = blk ? rd64(blk + 0x1478) : 0;
    uint64_t vt = ctx && readable(ctx, 8) ? rd64(ctx) : 0;
    uint64_t f4 = vt && inImage(vt) ? rd64(vt + 0x20) : 0;
    if (!f4 || !inImage(f4)) return 0;
    uint64_t prog = reinterpret_cast<uint64_t (*)(uint64_t)>(f4)(ctx);
    uint32_t count = prog ? rd32(prog + 0x144) : 0;
    return (count > 0 && count <= 64 && readable(rd64(prog + 0x148), 24)) ? prog : 0;
}

inline uint64_t currentProgram() {
    if (!imageRange()) return 0;
    if (g_slot >= 0)
        if (uint64_t p = programVia(g_slot)) return p;
    for (int k = 0; k < 128; ++k)
        if (uint64_t p = programVia(k)) {
            g_slot = k;
            return p;
        }
    return 0;
}

inline uint32_t tokenFor(uint64_t prog, uint64_t typeHash) {
    static uint64_t cProg = 0, cHash = 0;
    static uint32_t cTok = 0;
    if (prog == cProg && typeHash == cHash) return cTok;
    uint64_t tab = rd64(prog + 0x148);
    uint32_t count = rd32(prog + 0x144);
    for (uint32_t i = 0; i < count && i < 64; ++i) {
        uint64_t e = tab + i * 24ull;
        if (!readable(e, 24)) break;
        uint64_t recs = rd64(rd64(e) + 0x30);
        uint32_t base = rd32(e + 0x10), end = rd32(e + 0x14);
        if (!recs || end <= base || end - base > 200000) continue;
        for (uint32_t first = base; first < end; first += 1024) {
            uint32_t n = std::min<uint32_t>(1024, end - first);
            uint64_t blk = recs + uint64_t(first - base) * 136;
            if (!readable(blk, size_t(n) * 136)) break;
            for (uint32_t t = 0; t < n; ++t)
                if (*reinterpret_cast<uint64_t*>(blk + uint64_t(t) * 136 + 0x10) == typeHash) {
                    cProg = prog, cHash = typeHash, cTok = first + t;
                    return cTok;
                }
        }
    }
    return 0;
}

inline uint64_t resolveStrong(uint32_t handle) {
    uint64_t blk = blockAt(g_slot);
    uint64_t heap = blk ? rd64(blk + 0x1470) : 0;
    if (!heap) return 0;
    uint64_t slots = rd64(heap + 0x1610);
    uint32_t stride = rd32(heap + 0x161C);
    if (!slots || !stride) return 0;
    return rd64(slots + uint64_t((handle >> 4) & 0xFFFFFF) * stride) & 0x00FFFFFFFFFFFFFFull;
}

inline bool ready() { return getGameVersion() == kBuild && imageRange(); }

// Waits until the running tick may own entities (ped and vehicle creation act for the calling script).
inline bool ownerReady() {
    for (int i = 0; i < 300; ++i) {
        if (lxOwnerTick() == SHVI_OK) return true;
        WAIT(0);
    }
    logLine("LX: nenhum script dono de entidades neste tick");
    return false;
}

inline bool claimCreated(const Entity& entity, const Ped& player) {
    if (!playerReady(player) || !ownerReady() || !playerReady(player) || !exists(entity)) return false;
    ENTITY::SET_ENTITY_AS_MISSION_ENTITY(entity, TRUE, TRUE);
    return true;
}

// Keep a timed-out request pinned until the host confirms completion. Bound the
// number of requests before starting more work, even if none of them finish.
struct PinnedTask {
    uint64_t task;
    uint64_t pin;
};
inline std::array<PinnedTask, 8> g_pinnedTasks{};
inline size_t g_pinnedCount = 0;

inline bool taskComplete(uint64_t task) {
    int32_t done = 0;
    return (readable(task, 0x40) &&
            ((reinterpret_cast<const uint64_t*>(task)[2] >> 16) & 0xFF) >= 5) ||
           (lxTaskDone(task, &done) == 0 && done);
}

inline bool releaseTask(size_t index) {
    if (lxTaskUnpin(g_pinnedTasks[index].pin) != 0) return false;
    g_pinnedTasks[index] = g_pinnedTasks[--g_pinnedCount];
    return true;
}

inline void reapTasks() {
    static ULONGLONG next = 0;
    if (!g_pinnedCount) return;
    const auto now = GetTickCount64();
    if (now < next) return;
    next = now + 250;
    for (size_t i = 0; i < g_pinnedCount;) {
        if (taskComplete(g_pinnedTasks[i].task) && releaseTask(i)) continue;
        ++i;
    }
}

inline bool pinCapacity() {
    if (g_pinnedCount < g_pinnedTasks.size()) return true;
    logLine("LX F5: limite de tarefas do jogo ainda pendentes");
    return false;
}

inline bool waitTask(uint64_t task, unsigned frames, std::array<uint64_t, 8>& result) {
    if (!readable(task, 0x40) || !pinCapacity()) return false;
    uint64_t pin = 0;
    if (lxTaskPin(task, &pin) != 0) {
        logLine("LX F5: não foi possível manter a tarefa do jogo");
        return false;
    }
    const size_t index = g_pinnedCount++;
    g_pinnedTasks[index] = {task, pin};
    for (unsigned frame = 0; frame < frames; ++frame) {
        if (taskComplete(task)) {
            const bool accessible = readable(task, sizeof(result));
            if (accessible) memcpy(result.data(), reinterpret_cast<const void*>(task), sizeof(result));
            releaseTask(index);
            return accessible && ((result[2] >> 16) & 0xFF) == 5;
        }
        WAIT(0);
    }
    logLine("LX F5: tarefa excedeu o prazo, aguardando conclusão em segundo plano");
    return false;
}

inline bool finish(uint64_t task, Entity* out) {
    *out = Entity{};
    std::array<uint64_t, 8> result{};
    if (!waitTask(task, 300, result) || result[4]) return false;
    out->a = result[5];
    out->b = result[6];
    return exists(*out);
}

inline int startTask(uint64_t native, uint64_t type, const uint64_t* cells, uint32_t count, uint64_t* task) {
    const Ped owner = me();
    const auto deadline = GetTickCount64() + 2000;
    while (playerReady(owner)) {
        const int rc = lxNativeTask(native, type, cells, count, task);
        if (rc != SHVI_E_NOT_READY || GetTickCount64() >= deadline) return rc;
        WAIT(0);
    }
    return SHVI_E_NOT_READY;
}

inline bool createWith(uint64_t native, uint64_t type, const uint64_t* cells, uint32_t n, Entity* out, const char* what) {
    if (!ready()) { logLine("LX: jogo nao pronto para criar"); return false; }
    const Ped owner = me();
    if (!pinCapacity() || !exists(owner) || !ownerReady() || me() != owner || !exists(owner) || !worldReady()) return false;
    uint64_t task = 0;
    const int rc = startTask(native, type, cells, n, &task);
    if (rc != 0 || !task) { char b[96]; snprintf(b, sizeof b, "LX: criar %s: a tarefa nao saiu (rc=%d)", what, rc); logLine(b); return false; }
    const bool ok = finish(task, out);
    if (!ok) { char b[96]; snprintf(b, sizeof b, "LX: criar %s: terminou sem entidade", what); logLine(b); }
    return ok;
}

inline bool createTracked(uint64_t native, uint64_t key, Vector3 pos, float heading, Entity* out) {
    *out = Entity{};
    const Ped owner = me();
    if (!playerReady(owner) || !ownerReady() || !playerReady(owner)) return false;
    const auto ticket = vh::invoke<uint32_t>(native, key, pos, heading);
    if (!ticket) return false;
    struct Result { uint64_t state; Entity entity; };
    constexpr uint64_t pending = 1, ready = 2;
    const auto deadline = GetTickCount64() + 12000;
    while (GetTickCount64() < deadline && playerReady(owner)) {
        const auto result = vh::invoke<Result>(kTrackedResult, ticket);
        if (result.state == ready && exists(result.entity)) *out = result.entity;
        if (result.state != pending) break;
        WAIT(0);
    }
    if (!out->valid() && nativeExists(kTrackedCancel)) vh::invoke<void>(kTrackedCancel, ticket);
    vh::invoke<void>(kTrackedRelease, ticket);
    return out->valid();
}

inline bool vehicle(uint64_t key, Vector3 pos, float heading, Vehicle* out) {
    if (nativeExists(kTrackedVehicle) && nativeExists(kTrackedResult) && nativeExists(kTrackedRelease))
        return createTracked(kTrackedVehicle, key, pos, heading, out);
    uint64_t cells[13] = {key, 0, 0, 0xFFFFFFFF00000000ull};
    memcpy(&cells[4], &pos, 12);
    memcpy(&cells[6], &heading, 4);
    cells[7] = 0x10100;
    cells[10] = 0xBF80000000000000ull;
    return createWith(kCreateVehicle, kVehicleTask, cells, 13, out, "veiculo");
}

inline bool ped(uint64_t key, Vector3 pos, float heading, Ped* out) {
    if (nativeExists(kTrackedPed) && nativeExists(kTrackedResult) && nativeExists(kTrackedRelease))
        return createTracked(kTrackedPed, key, pos, heading, out);
    uint64_t cells[13] = {key, 0, 0, 0, 1, 0, 1, 0, 0, static_cast<uint32_t>(-15793149), 1, 0, 0};
    memcpy(&cells[1], &pos, 16);
    memcpy(&cells[3], &heading, 4);
    return createWith(kCreatePed, kPedTask, cells, 13, out, "ped");
}

// VI_GIVE_ITEM_TO_PED_ASYNC (ped, 48-byte item block, cancel token, type token): weapons are inventory items.
inline bool giveItemRaw(const Ped& p, uint32_t item, uint64_t c3, uint64_t c4, uint64_t c5) {
    if (!ready() || !exists(p) || !worldReady() || !pinCapacity()) return false;
    uint64_t args[9] = {p.a, p.b, 0, 0, item, c3, c4, c5, 0};
    uint64_t task = 0;
    const int rc = startTask(0xF6B90B9A3B4F8493ull, kVehicleTask, args, 9, &task);
    if (rc != 0 || !task || !readable(task, 0x40)) { char b[96]; snprintf(b, sizeof b, "LX: dar item: tarefa nao saiu (rc=%d)", rc); logLine(b); return false; }
    std::array<uint64_t, 8> result{};
    return waitTask(task, 90, result);
}

inline bool giveInventoryItem(const Ped& p, uint32_t item, uint32_t fit) {
    if (!exists(p) || !worldReady()) return false;
    return vh::invoke<int>(kGiveInventoryItem, p, item, 1u, fit) == 1;
}
}  // namespace vspawn

// Peds and vehicles made by the creation task come out invisible until a script shows them (Kerosene).
inline bool createVehicle(uint64_t key, Vector3 pos, float h, Vehicle* out) {
    if (!vspawn::vehicle(key, pos, h, out) || !exists(*out)) return false;
    ENTITY::SET_ENTITY_VISIBLE(*out, TRUE);
    g_ours.push_back(*out);
    return true;
}

inline bool createPed(uint64_t key, Vector3 pos, float h, Ped* out) {
    if (!vspawn::ped(key, pos, h, out) || !exists(*out)) return false;
    ENTITY::SET_ENTITY_VISIBLE(*out, TRUE);
    g_ours.push_back(*out);
    return true;
}

// ---------------------------------------------------------------------------------------------------------
// The catalog supplies the model type. The game checks readiness when loading a selected model.
// ---------------------------------------------------------------------------------------------------------
struct Model {
    const char* cat;
    const char* name;
    uint64_t key;
    const char* label;
    uint32_t preset;  // vehicles: the factory preset of this version (police, taxi, wrapped), 0 for the plain one
    const char* group;  // peds: a sub-group inside the category (style, gang, animal kind), "" when none
};
#include "data/peds.inc"
#include "data/vehicles.inc"
constexpr int kPedCount = int(sizeof(kPeds) / sizeof(kPeds[0]));
constexpr int kVehicleCount = int(sizeof(kVehicles) / sizeof(kVehicles[0]));
inline int8_t g_pedState[kPedCount];      // 0 unchecked, 1 accepted, -1 rejected
inline int8_t g_vehState[kVehicleCount];
inline int g_pedNext, g_vehNext, g_pedOk, g_vehOk;
inline bool g_calibrated;

// Character-creator test models (Beu/Tss Player0x) hang the game for 20 s when played: never offer them.
inline bool unsafePedName(const char* n) { return n && strstr(n, "Player0"); }

inline void prepareCatalog() {
    for (; g_vehNext < kVehicleCount; ++g_vehNext) {
        const bool ok = kVehicles[g_vehNext].key != 0;
        g_vehState[g_vehNext] = ok ? 1 : -1;
        g_vehOk += ok;
    }
    for (; g_pedNext < kPedCount; ++g_pedNext) {
        const bool ok = kPeds[g_pedNext].key && !unsafePedName(kPeds[g_pedNext].name);
        g_pedState[g_pedNext] = ok ? 1 : -1;
        g_pedOk += ok;
    }
    g_calibrated = true;
}

inline const Model* findPed(uint64_t key) {
    for (const Model& m : kPeds)
        if (m.key == key) return &m;
    return nullptr;
}
inline const Model* findVehicle(uint64_t key) {
    for (const Model& m : kVehicles)
        if (m.key == key) return &m;
    return nullptr;
}

// ---------------------------------------------------------------------------------------------------------
// Becoming another ped: Kerosene game.cpp. SET_PLAYER_MODEL only queues a request nothing applies in free roam,
// so the menu creates the ped where you stand, moves control into it (CHANGE_PLAYER_PED, 0x0AB768C90340657C),
// and keeps your story character hidden, frozen and following you, so "back to my character" is instant.
// ---------------------------------------------------------------------------------------------------------
inline Ped g_original;
inline uint32_t g_originalChar;
inline bool g_changing;
inline ULONGLONG g_showUntil;
inline constexpr uint32_t kJasonStory = 0x072B3FF4u;
inline constexpr uint32_t kLuciaStory = 0xD058819Fu;

inline Ped loadedStoryPed(uint32_t hash) {
    if (!nativeExists(0xCFF4391AEED220A9ull)) return Ped{};
    const Entity record = PERSCHAR::VI_GET_PERSISTENT_CHARACTER(hash);
    if (!record.valid() || !PERSCHAR::_IS_PERSISTENT_CHARACTER_VALID(record)) return Ped{};
    const Ped ped = PERSCHAR::_GET_PERSCHAR_PED_INDEX(record);
    return exists(ped) ? ped : Ped{};
}

// Reads the persistent character associated with a live ped without creating a record.
inline uint32_t storyCharOf(const Ped& p) {
    if (!exists(p)) return 0;
    if (nativeExists(0xE14D40F7F7B2B95Dull)) {
        const uint32_t hash = uint32_t(PERSCHAR::VI_GET_PERSCHAR_CHARACTER_HASH(p));
        if (hash) return hash;
    }
    for (const uint32_t protagonist : {kJasonStory, kLuciaStory})
        if (loadedStoryPed(protagonist) == p) return protagonist;
    return 0;
}

inline Ped loadedProtagonist(uint32_t hash) {
    const Ped live = loadedStoryPed(hash);
    if (live.valid()) return live;
    const Ped secondary = PLAYER::VI_GET_SECONDARY_PLAYER_PED();
    return storyCharOf(secondary) == hash ? secondary : Ped{};
}

inline void hide(const Ped& p, bool h) {
    ENTITY::SET_ENTITY_VISIBLE(p, h ? FALSE : TRUE);
    ENTITY::SET_ENTITY_COLLISION(p, h ? FALSE : TRUE, h ? FALSE : TRUE, FALSE);
    ENTITY::FREEZE_ENTITY_POSITION(p, h ? TRUE : FALSE);
    ENTITY::SET_ENTITY_INVINCIBLE(p, h ? TRUE : FALSE);
}

inline bool takeControl(const Ped& p) {
    if (!worldReady() || !exists(p)) return false;
    vh::invoke<uint64_t>(0x0AB768C90340657Cull, player(), p, TRUE, FALSE, FALSE);
    for (int i = 0; i < 30; ++i) {
        if (!worldReady() || !exists(p)) return false;
        if (me() == p) return true;
        WAIT(50);
    }
    return worldReady() && exists(p) && me() == p;
}

// A former player ped can still be referenced by the camera or another game
// thread after the new player becomes visible to the script. Let the game retire it.
inline void releaseFormerAvatar(const Ped& previous, const Ped& current) {
    if (!ownsEntity(previous) || !exists(previous)) return;
    WAIT(200);
    if (!playerReady(current) || !vspawn::ownerReady() || !playerReady(current) ||
        !exists(previous) || PED::IS_PED_A_PLAYER(previous)) return;
    Ped ref = previous;
    ENTITY::SET_PED_AS_NO_LONGER_NEEDED(reinterpret_cast<Any>(&ref));
    if (!ref.valid() || !exists(previous)) std::erase(g_ours, previous);
}

inline void placeLike(const Ped& np, Vector3 pos, float h, const Vehicle& veh, int seat) {
    if (seat >= -1 && exists(veh)) {
        PED::SET_PED_INTO_VEHICLE(np, veh, seat);
    } else {
        teleport(np, pos);
        ENTITY::SET_ENTITY_HEADING(np, h);
    }
}

inline bool transformed() { return g_original.valid() && me() != g_original; }

inline Entity storyRecord(uint32_t hash) {
    const Entity existing = PERSCHAR::VI_GET_PERSISTENT_CHARACTER(hash);
    if (existing.valid() && PERSCHAR::_IS_PERSISTENT_CHARACTER_VALID(existing)) return existing;
    const Entity record = PERSCHAR::_CREATE_PERSISTENT_CHARACTER(hash);
    return record.valid() && PERSCHAR::_IS_PERSISTENT_CHARACTER_VALID(record) ? record : Entity{};
}

inline Ped storyPed(uint32_t hash) {
    if (!hash) return Ped{};
    const Ped live = loadedProtagonist(hash);
    if (live.valid()) return live;
    const Entity pc = storyRecord(hash);
    if (!pc.valid()) return Ped{};
    Ped ped = PERSCHAR::_GET_PERSCHAR_PED_INDEX(pc);
    if (exists(ped)) return ped;
    PERSCHAR::_FORCE_SPAWN_PERSCHAR(pc);
    for (int i = 0; i < 60; ++i) {
        ped = PERSCHAR::_GET_PERSCHAR_PED_INDEX(pc);
        if (exists(ped)) return ped;
        WAIT(50);
    }
    return Ped{};
}

inline bool restoreOriginal() {
    struct Busy { Busy() { g_changing = true; } ~Busy() { g_changing = false; } } busy;
    Ped cur = me();
    if (!g_original.valid() || !exists(cur) || !worldReady()) return false;
    if (cur == g_original) {
        hide(g_original, false);
        return true;
    }
    if (!exists(g_original)) {
        Ped back = storyPed(g_originalChar);
        if (!exists(back) || me() != cur || !worldReady()) return false;
        g_original = back;
    }
    const Vector3 pos = coords(cur);
    const float h = heading(cur);
    const Vehicle veh = PED::GET_VEHICLE_PED_IS_USING(cur, FALSE);
    const int seat = seatOf(cur, veh);
    const Ped restored = g_original;
    if (!vspawn::ownerReady() || !worldReady() || !exists(restored) || me() != cur) return false;
    logLine("LX F5: preparando o retorno ao personagem original");
    if (dist(coords(restored), pos) > 1.0f)
        ENTITY::SET_ENTITY_COORDS_NO_OFFSET(restored, pos, TRUE, TRUE, FALSE, -1.0f);
    ENTITY::SET_ENTITY_HEADING(restored, h);
    if (!takeControl(restored)) {
        return false;
    }
    logLine("LX F5: jogo confirmou o personagem original");
    hide(restored, false);
    if (seat >= -1) placeLike(restored, pos, h, veh, seat);
    g_original = Ped{};
    g_originalChar = 0;
    releaseFormerAvatar(cur, restored);
    return true;
}

// force: make a new ped even when you already are this model (the game picks a fresh look for it).
inline bool setPlayerModel(uint64_t k, bool force = false) {
    struct Busy { Busy() { g_changing = true; } ~Busy() { g_changing = false; } } busy;
    Ped cur = me();
    if (!k || !playerReady(cur)) return false;
    if (const Model* mm = findPed(k)) if (unsafePedName(mm->name)) return false;
    if (g_original.valid() && exists(g_original) && modelOf(g_original) == k && cur != g_original) {
        g_changing = false;
        return restoreOriginal();
    }
    if (modelOf(cur) == k && !force) return true;
    if (!loadModel(k, 8000) || !playerReady(cur)) {
        releaseModel(k);
        return false;
    }
    const Vector3 pos = coords(cur);
    const float h = heading(cur);
    const Vehicle veh = PED::GET_VEHICLE_PED_IS_USING(cur, FALSE);
    const int seat = seatOf(cur, veh);
    const int hp = ENTITY::GET_ENTITY_HEALTH(cur);
    Ped np;
    bool made = createPed(k, vec(pos.x, pos.y, pos.z + 0.5f), h, &np);
    releaseModel(k);
    if (!made || !exists(np)) return false;
    if (!vspawn::claimCreated(np, cur)) {
        if (worldReady()) deleteEntity(np);
        return false;
    }
    const bool first = !g_original.valid() || !exists(g_original);
    const uint32_t originalChar = first ? storyCharOf(cur) : 0;
    if (!takeControl(np)) {
        releaseFormerAvatar(np, cur);
        return false;
    }
    if (first) {
        g_original = cur;
        g_originalChar = originalChar;
    }
    if (cur == g_original) hide(cur, true);
    placeLike(np, pos, h, veh, seat);
    ENTITY::SET_ENTITY_VISIBLE(np, TRUE);
    if (hp > 0)
        ENTITY::SET_ENTITY_HEALTH(np, std::max(hp, ENTITY::GET_ENTITY_MAX_HEALTH(np, FALSE)), Entity{}, FALSE, FALSE);
    if (cur != g_original) releaseFormerAvatar(cur, np);
    g_showUntil = GetTickCount64() + 2000;
    return true;
}

// A model's numbered outfit ("outfit_00", "outfit_01"...: the looks the game gives it in missions and on the street),
// put on a live ped. The way the game's own scripts do it (seen in VI Menu's notes; our code): the outfit loads as a
// task (_0x0D705C30D6E46F42: ped, outfit hash, 0, call-site id), the loaded look appears at task+0x28 (12 bytes), then
// _0x33E80177B03DA5B6 (ped, look, 0) puts it on and _0x73D9CF64D8561193 (look) releases it. A model that doesn't have
// that number loads nothing. Worker fiber (waits up to timeoutMs).
inline bool wearOutfit(const Ped& p, uint32_t outfit, int timeoutMs = 3000) {
    if (!exists(p)) return false;
    const uint64_t task = vh::invoke<uint64_t>(0x0D705C30D6E46F42ull, p, outfit, 0, 34231);
    if (!vspawn::readable(task, 0x40)) return false;
    for (int waited = 0; waited < timeoutMs; waited += 50) {
        WAIT(50);
        if (!exists(p) || !vspawn::readable(task + 0x28, 16)) return false;
        uint64_t look[2];
        memcpy(look, reinterpret_cast<const void*>(task + 0x28), 16);
        look[1] &= 0xFFFFFFFFull;
        if (look[0] | look[1]) {
            vh::invoke<uint64_t>(0x33E80177B03DA5B6ull, p, look[0], look[1], 0);
            vh::invoke<void>(0x73D9CF64D8561193ull, look[0], look[1]);
            return true;
        }
    }
    return false;
}

// Switch to the other story character without destroying either persistent character.
// The game can still reference the old protagonist after it hands over control.
inline std::string playAsStory(uint32_t hash) {
    struct Busy { Busy() { g_changing = true; } ~Busy() { g_changing = false; } } busy;
    const Ped cur = me();
    if (!playerReady(cur)) return "sem personagem agora";
    if (PED::IS_PED_IN_ANY_VEHICLE(cur, TRUE, FALSE, FALSE)) return "saia do veículo para trocar de personagem";
    const bool wasModel = g_original.valid() && cur != g_original;
    const Ped story = wasModel ? g_original : cur;
    const uint32_t before = wasModel ? g_originalChar : storyCharOf(cur);
    if (!wasModel && before == hash) return "já é esse personagem";
    if (wasModel && before == hash) return restoreOriginal() ? "" : "o personagem original ainda não está disponível";
    const Ped np = storyPed(hash);
    if (!exists(np) || !playerReady(cur) || !vspawn::ownerReady() || !playerReady(cur) || !exists(np))
        return "o personagem mudou ou ainda está carregando";
    if (PED::IS_PED_IN_ANY_VEHICLE(cur, TRUE, FALSE, FALSE) || PED::IS_PED_IN_ANY_VEHICLE(np, TRUE, FALSE, FALSE))
        return "aguarde os personagens estarem fora do veículo";
    const Vector3 origin = coords(cur);
    const Vector3 pos = offset(cur, 0.f, 1.4f, 0.f);
    const float h = heading(cur);
    logLine("LX F5: solicitando a troca de protagonista");
    if (!takeControl(np)) return "o jogo não passou o controle";
    ENTITY::SET_ENTITY_VISIBLE(np, TRUE);
    if (dist(coords(np), origin) > 3.0f) {
        ENTITY::SET_ENTITY_COORDS_NO_OFFSET(np, pos, TRUE, TRUE, FALSE, -1.0f);
        ENTITY::SET_ENTITY_HEADING(np, h);
    }
    if (wasModel && exists(story) && story != np) hide(story, false);
    g_original = Ped{};
    g_originalChar = 0;
    logLine("LX F5: troca confirmada com os dois protagonistas preservados");
    if (wasModel) releaseFormerAvatar(cur, np);
    return "";
}

// The ped you are, or the story character you were before a model change.
inline Ped basePed() { return g_original.valid() && exists(g_original) && me() != g_original ? g_original : me(); }

// The wardrobe's equip native only flips worn flags; spawning the persistent character again is what makes the game
// dress it from the wardrobe (LeonidaTools game.cpp rebuildStoryCharacter, MIT). Control goes to a stand-in of the
// same model first, then to the new ped, which is put where you were. Worker fiber (waits).
inline bool rebuildStoryCharacter(uint32_t hash) {
    if (!hash) return false;
    struct Busy { Busy() { g_changing = true; } ~Busy() { g_changing = false; } } busy;
    const Entity pc = storyRecord(hash);
    if (!pc.valid()) return false;
    Ped old = PERSCHAR::_GET_PERSCHAR_PED_INDEX(pc);
    const bool existed = exists(old);
    const bool playing = existed && me() == old;
    const bool hidden = g_original.valid() && existed && old == g_original && me() != g_original;
    Ped cur = me();
    const Vector3 pos = coords(playing ? cur : (existed ? old : cur));
    const float h = heading(playing ? cur : (existed ? old : cur));
    const Vehicle veh = playing ? PED::GET_VEHICLE_PED_IS_USING(cur, FALSE) : Vehicle{};
    const int seat = playing ? seatOf(cur, veh) : -2;
    const int hp = playing ? ENTITY::GET_ENTITY_HEALTH(cur) : 0;
    const uint64_t model = playing ? modelOf(cur) : 0;
    Ped temp;
    if (playing) {
        const bool loaded = model && loadModel(model, 8000);
        const bool made = loaded && playerReady(old) && createPed(model, vec(pos.x, pos.y, pos.z + 0.5f), h, &temp);
        if (model) releaseModel(model);
        if (!made) return false;
        if (!vspawn::claimCreated(temp, old)) return false;
        if (!takeControl(temp)) {
            releaseFormerAvatar(temp, old);
            return false;
        }
    }
    vh::invoke<void>(0x093C2D7884DFB077ull, pc);  // _FORCE_DESPAWN_PERSCHAR
    bool cleared = false;
    for (int i = 0; i < 40 && !cleared; ++i) {
        cleared = !exists(PERSCHAR::_GET_PERSCHAR_PED_INDEX(pc));
        if (!cleared) WAIT(50);
    }
    auto standIn = [&] {
        placeLike(temp, pos, h, veh, seat);
        ENTITY::SET_ENTITY_VISIBLE(temp, TRUE);
    };
    if (!cleared) {
        if (playing && exists(old)) {
            if (takeControl(old)) releaseFormerAvatar(temp, old);
            else standIn();
        }
        return false;
    }
    PERSCHAR::_FORCE_SPAWN_PERSCHAR(pc);
    Ped np;
    for (int i = 0; i < 60; ++i) {
        np = PERSCHAR::_GET_PERSCHAR_PED_INDEX(pc);
        if (exists(np)) break;
        WAIT(50);
    }
    if (!exists(np)) {
        if (playing && temp.valid()) standIn();
        return false;
    }
    ENTITY::SET_ENTITY_VISIBLE(np, TRUE);
    if (playing) {
        if (!takeControl(np)) {
            standIn();
            return false;
        }
        placeLike(np, pos, h, veh, seat);
        if (hp > 0) ENTITY::SET_ENTITY_HEALTH(np, std::max(hp, ENTITY::GET_ENTITY_MAX_HEALTH(np, FALSE)), Entity{}, FALSE, FALSE);
        releaseFormerAvatar(temp, np);
        g_showUntil = GetTickCount64() + 2000;
        // The game puts a respawned story character at its safe house's wardrobe, sometimes after our move: for
        // 3 s, anything that pulls it more than 4 m away puts it back where you were (not in a vehicle).
        if (!(seat >= -1 && exists(veh)))
            for (int i = 0; i < 60; ++i) {
                WAIT(50);
                if (!exists(np) || me() != np) break;
                const Vector3 c = coords(np);
                const float dx = c.x - pos.x, dy = c.y - pos.y, dz = c.z - pos.z;
                if (dx * dx + dy * dy + dz * dz > 16.f) {
                    teleport(np, pos);
                    ENTITY::SET_ENTITY_HEADING(np, h);
                }
            }
    } else if (hidden) {
        g_original = np;
        hide(np, true);
    }
    return true;
}

// Every frame: keep the new ped visible right after a change, keep the hidden story character nearby, and
// bring it back if the borrowed ped dies (the story's death flow expects a story ped).
inline void transformTick(bool invisibleWanted) {
    static ULONGLONG nextFollow = 0, deadSince = 0;
    if (!g_original.valid() || g_changing) return;
    Ped p = me();
    if (!p.valid()) return;
    if (p == g_original) {  // control came back some other way (a cutscene)
        hide(g_original, false);
        g_original = Ped{};
        return;
    }
    ULONGLONG now = GetTickCount64();
    if (now < g_showUntil && !invisibleWanted && !ENTITY::IS_ENTITY_VISIBLE(p)) ENTITY::SET_ENTITY_VISIBLE(p, TRUE);
    if (now >= nextFollow && exists(g_original)) {
        nextFollow = now + 1000;
        const Vector3 c = coords(p);
        if (dist(coords(g_original), c) > 12.0f)
            ENTITY::SET_ENTITY_COORDS_NO_OFFSET(g_original, c, TRUE, TRUE, FALSE, -1.0f);
        if (ENTITY::IS_ENTITY_VISIBLE(g_original)) hide(g_original, true);
    }
    if (ENTITY::IS_ENTITY_DEAD(p)) {
        if (!deadSince) deadSince = now;
        if (now - deadSince > 2500 && g_busy.empty() && g_jobs.empty()) {
            deadSince = 0;
            post("Voltando ao personagem", [] {
                if (restoreOriginal()) notify("Morreu: de volta ao seu personagem");
            });
        }
    } else {
        deadSince = 0;
    }
}

// Outfits of the same ped (Kerosene peds.cpp): the numbered siblings (x_00, x_01...), else the same family
// (the first five name parts).
inline const Model* outfitVariant(uint64_t key, int dir) {
    const Model* cur = findPed(key);
    if (!cur) return nullptr;
    const std::string n = cur->name;
    auto collect = [&](auto match) {
        std::vector<int> v;
        for (int i = 0; i < kPedCount; ++i) {
            if (g_pedState[i] < 0 || !match(std::string(kPeds[i].name))) continue;
            bool dup = false;
            for (int j : v) dup |= kPeds[j].key == kPeds[i].key;
            if (!dup) v.push_back(i);
        }
        std::sort(v.begin(), v.end(), [](int a, int b) { return strcmp(kPeds[a].name, kPeds[b].name) < 0; });
        return v;
    };
    size_t d = n.size();
    while (d > 0 && n[d - 1] >= '0' && n[d - 1] <= '9') --d;
    std::vector<int> fam;
    if (d < n.size() && d > 0) {
        const std::string base = n.substr(0, d);
        fam = collect([&](const std::string& m) {
            if (m.size() <= base.size() || m.compare(0, base.size(), base) != 0) return false;
            for (size_t i = base.size(); i < m.size(); ++i)
                if (m[i] < '0' || m[i] > '9') return false;
            return true;
        });
    }
    if (fam.size() < 2) {
        size_t cut = 0;
        int parts = 0;
        for (size_t i = 0; i < n.size() && parts < 5; ++i)
            if (n[i] == '_') ++parts, cut = i + 1;
        if (parts == 5) {
            const std::string prefix = n.substr(0, cut);
            fam = collect([&](const std::string& m) { return m.compare(0, prefix.size(), prefix) == 0; });
        }
    }
    if (fam.size() < 2) return nullptr;
    size_t i = 0;
    while (i < fam.size() && kPeds[fam[i]].key != key) ++i;
    if (i == fam.size()) i = 0;
    return &kPeds[fam[(i + fam.size() + (dir > 0 ? 1 : fam.size() - 1)) % fam.size()]];
}

// Story characters: the joaat hashes the shipped scripts pass to the persistent-character natives (Kerosene).
struct Character {
    uint32_t hash;
    const char* name;
};
inline const Character kCharacters[] = {
    {0x072B3FF4u, "Jason"}, {0xD058819Fu, "Lucia"}, {0x89F3B0F2u, "Chester"}, {0xBF1039AFu, "Shanese"},
    {0xE71C90BBu, "Vicki"}, {0x48AF935Au, "Vinny"}, {0x0862229Au, "DJ BD"}, {0x7793429Du, "DJ Tip Dollaz"},
};

// ---------------------------------------------------------------------------------------------------------
// Weapons: inventory items given with VI_GIVE_ITEM_TO_PED_ASYNC (Kerosene weapons.cpp). The weapon-only give and
// _GIVE_WEAPON_COLLECTION_TO_PED leave a story character's inventory unchanged: that's why kits did nothing.
// ---------------------------------------------------------------------------------------------------------
struct WeaponDef {
    uint32_t hash;
    const char* name;
};
#include "data/weapons.inc"

struct Weapon {
    uint32_t hash;
    std::string name;
    int group;
};
inline std::vector<Weapon> g_weapons;
inline const char* const kWeaponGroups[][2] = {
    {"GROUP_PISTOL", "Pistolas"},       {"GROUP_REVOLVER", "Revólveres"},   {"GROUP_SMG", "Submetralhadoras"},
    {"GROUP_RIFLE", "Fuzis"},           {"GROUP_REPEATER", "Rifles"},       {"GROUP_MG", "Metralhadoras"},
    {"GROUP_SHOTGUN", "Escopetas"},     {"GROUP_SNIPER", "Rifles de precisão"}, {"GROUP_HEAVY", "Pesadas"},
    {"GROUP_THROWN", "Arremessáveis"},  {"GROUP_MELEE", "Corpo a corpo"},
};
constexpr int kWeaponGroupCount = 12;  // the last: "Outras"
inline const char* weaponGroupName(int g) { return g < 11 ? kWeaponGroups[g][1] : "Outras"; }

inline void validateWeapons() {
    if (!g_weapons.empty()) return;
    const uint32_t unarmed = joaat("weapon_unarmed");
    for (const WeaponDef& w : kWeaponDefs) {
        if (w.hash == unarmed || !WEAPON::IS_WEAPON_VALID(w.hash)) continue;
        uint32_t g = WEAPON::GET_WEAPONTYPE_GROUP(w.hash);
        int gi = 11;
        for (int i = 0; i < 11; ++i)
            if (joaat(kWeaponGroups[i][0]) == g) gi = i;
        g_weapons.push_back({w.hash, w.name, gi});
    }
    std::stable_sort(g_weapons.begin(), g_weapons.end(), [](const Weapon& a, const Weapon& b) { return a.group < b.group; });
}

inline uint32_t currentWeapon(const Ped& p) {
    alignas(16) uint64_t out[2] = {};
    vh::invoke<uint64_t>(0x465FE2ABC5781BB4ull, p, out, 0, FALSE);
    return uint32_t(out[0]);
}

inline void fillAmmo(const Ped& p, uint32_t w) {
    uint32_t ammo = WEAPON::GET_PED_AMMO_TYPE_FROM_WEAPON(p, w);
    if (!ammo) return;
    int mx = 0;
    vh::invoke<uint64_t>(0x85DF36CC23E9EDD3ull, p, &mx, w);
    if (mx <= 0) mx = 9999;
    WEAPON::SET_PED_AMMO_BY_TYPE(p, ammo, mx, 0);
}

inline bool carried(const Ped& p, uint32_t w) { return WEAPON::IS_PED_CARRYING_WEAPON(p, w) != FALSE; }
inline bool hasWeapon(const Ped& p, uint32_t w) {
    if (carried(p, w) || WEAPON::HAS_PED_GOT_WEAPON(p, w, 0, FALSE)) return true;
    if (!nativeExists(0x0368842118780FA2ull)) return false;
    const int inv = INVENTORY::_INVENTORY_GET_INVENTORY_ID_FROM_PED(p);
    if (inv == 0 || inv == -1) return false;
    return INVENTORY::_INVENTORY_GET_INVENTORY_ITEM_COUNT_WITH_ITEMID(inv, w, FALSE) > 0;
}

constexpr uint64_t kGiveCount1 = 1ull | (0xFFFFFFFFull << 32);
constexpr uint64_t kGiveReason = 0xE4DF46D5ull << 32;
constexpr uint64_t kFitKeep = 0, kFitSwapRemove = 1ull | (2ull << 32);

inline bool giveOne(const Ped& p, uint32_t w, uint64_t fit) {
    if (!vspawn::giveItemRaw(p, w, kGiveCount1, kGiveReason, fit)) return false;
    for (int i = 0; i < 30 && exists(p) && !hasWeapon(p, w); ++i) WAIT(0);
    return exists(p) && hasWeapon(p, w);
}

// Into your hands: without swapping first; when that kind is full (2 long guns, 2 handguns, 1 melee) the game
// replaces one and removes it instead of dropping it.
inline bool giveWeapon(const Ped& p, uint32_t w, bool equip) {
    if (!exists(p) || !worldReady()) return false;
    if (nativeExists(vspawn::kGiveInventoryItem)) {
        if (!hasWeapon(p, w)) {
            if (!vspawn::giveInventoryItem(p, w, vspawn::kFitReplace)) return false;
            const auto deadline = GetTickCount64() + 6500;
            while (GetTickCount64() < deadline && exists(p) && worldReady() && !hasWeapon(p, w)) WAIT(0);
            if (!exists(p) || !worldReady() || !hasWeapon(p, w)) return false;
        }
    } else if (!carried(p, w)) {
        giveOne(p, w, kFitKeep);
        for (int i = 0; i < 30 && exists(p) && !carried(p, w); ++i) WAIT(0);
        if (!exists(p) || !worldReady()) return false;
        if (!carried(p, w)) {
            if (vspawn::g_pinnedCount) return false;  // an earlier grant can still finish
            giveOne(p, w, kFitSwapRemove);
            for (int i = 0; i < 30 && exists(p) && !carried(p, w); ++i) WAIT(0);
        }
        if (!exists(p) || !worldReady()) return false;
        if (!carried(p, w) && !hasWeapon(p, w)) return false;
    }
    fillAmmo(p, w);
    if (equip) WEAPON::SET_CURRENT_PED_WEAPON(p, w, TRUE, 0, FALSE, FALSE, 0);
    return true;
}

// Camera rotations: degrees or radians? References disagree (Kerosene's first ports used degrees, worldsmith and
// FlyingCars radians), so it is learnt in play as Kerosene game.cpp does now: the camera looks at the player, so
// whichever reading points at the player wins 12 votes in a row. Degrees until then.
inline int g_rotUnits;  // 0 unknown, 1 degrees, 2 radians
inline int g_degVotes, g_radVotes;
inline Vector3 dirFrom(Vector3 rot, bool degrees) {
    const float k = degrees ? 0.01745329252f : 1.0f;
    const float px = rot.x * k, yz = rot.z * k;
    return vec(-std::sin(yz) * std::cos(px), std::cos(yz) * std::cos(px), std::sin(px));
}
inline bool rotIsDegrees() { return g_rotUnits != 2; }
inline void learnRotationUnits() {
    if (g_rotUnits != 0 || !CAM::IS_GAMEPLAY_CAM_RENDERING()) return;
    const Ped p = me();
    if (!p.valid()) return;
    const Vector3 cam = CAM::GET_GAMEPLAY_CAM_COORD(), rot = CAM::GET_GAMEPLAY_CAM_ROT(2), t = coords(p);
    Vector3 d = vec(t.x - cam.x, t.y - cam.y, t.z + 0.4f - cam.z);
    const float l = std::sqrt(d.x * d.x + d.y * d.y + d.z * d.z);
    if (l < 0.3f) return;
    d = vec(d.x / l, d.y / l, d.z / l);
    auto dotv = [](Vector3 a, Vector3 b) { return a.x * b.x + a.y * b.y + a.z * b.z; };
    const float dd = dotv(dirFrom(rot, true), d), dr = dotv(dirFrom(rot, false), d);
    if (std::fabs(dd - dr) < 0.4f) return;  // this angle can't tell them apart
    if (dd > 0.8f && dd > dr) ++g_degVotes;
    if (dr > 0.8f && dr > dd) ++g_radVotes;
    if (g_degVotes >= 12 && g_degVotes > g_radVotes * 4) g_rotUnits = 1, logLine("LIF: camera rotations are degrees");
    if (g_radVotes >= 12 && g_radVotes > g_degVotes * 4) g_rotUnits = 2, logLine("LIF: camera rotations are radians");
}
// Yaw and pitch of the gameplay camera, in radians.
inline void camYawPitch(float* yaw, float* pitch) {
    const Vector3 r = CAM::GET_GAMEPLAY_CAM_ROT(2);
    const float k = rotIsDegrees() ? 0.01745329252f : 1.0f;
    *yaw = r.z * k, *pitch = r.x * k;
}

// Where your aim lands (a ray from the gameplay camera): Kerosene weapons.cpp.
inline Vector3 rotToDir(Vector3 r) { return dirFrom(r, rotIsDegrees()); }
inline bool rayHit(Vector3 from, Vector3 to, int flags, const Entity& ignore, Vector3* at, Entity* hitEnt) {
    const int h = SHAPETEST::START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE(from, to, flags, ignore, 7);
    if (h <= 0) return false;
    alignas(16) uint64_t hit[2] = {}, end[2] = {}, normal[2] = {}, ent[2] = {};
    const uint32_t st = vh::invoke<uint32_t>(0xAEF704E212175383ull, h, hit, end, normal, ent, FALSE);
    if (st != 2 || !(hit[0] & 0xFF)) return false;
    if (at) memcpy(at, end, sizeof(Vector3));
    if (hitEnt) hitEnt->a = ent[0], hitEnt->b = ent[1];
    return true;
}

inline bool aimHit(Vector3* at, Entity* hitEnt) {
    const Vector3 from = CAM::GET_GAMEPLAY_CAM_COORD();
    const Vector3 d = rotToDir(CAM::GET_GAMEPLAY_CAM_ROT(2));
    const Vector3 to = vec(from.x + d.x * 1000.f, from.y + d.y * 1000.f, from.z + d.z * 1000.f);
    return rayHit(from, to, -1, me(), at, hitEnt);
}

// ---------------------------------------------------------------------------------------------------------
// Weather (Kerosene weather.cpp): SET_WEATHER_TYPE(hash, now, persistent, 0, 0.0, clouds 2, 0). Rain falls only
// through the timecycle's precipitation modules, so Rain and Snow apply those as the script modifier.
// ---------------------------------------------------------------------------------------------------------
struct WeatherDef {
    const char* id;
    const char* label;
};
#include "data/weather.inc"
constexpr int kWeatherCount = int(sizeof(kWeatherDefs) / sizeof(kWeatherDefs[0]));

inline uint32_t g_weatherHash;
inline void forceWeather(uint32_t hash) {
    g_weatherHash = hash;
    vh::invoke<void>(0x01F6A4A5A6E8B0E5ull, hash, 1, 1, 0, 0.0f, 2, 0);
}
inline void freezeWeather(bool on) { vh::invoke<void>(0x247EEB5028B53208ull, on ? 1 : 0); }
inline void releaseWeather() {
    g_weatherHash = 0;
    freezeWeather(false);
    MISC::CLEAR_OVERRIDE_WEATHER();
    MISC::CLEAR_WEATHER_TYPE_PERSIST();
    // A forced weather outside the cycle stays persistent after the clear: setting one in the cycle the
    // cycle's way (now, not persistent) ends it.
    uint32_t next = MISC::GET_NEXT_WEATHER_TYPE_HASH_NAME();
    if (next) vh::invoke<void>(0x01F6A4A5A6E8B0E5ull, next, 1, 0, 0, 0.0f, 2, 0);
}

inline uint32_t g_tcHash;
inline int g_tcIndex = -1;
inline void timecycle(const char* name, float strength) {
    g_tcHash = joaat(name);
    vh::invoke<void>(0x0B7E27F3006D85F6ull, g_tcHash, 1.0f);
    GRAPHICS::SET_TIMECYCLE_MODIFIER_STRENGTH(strength);
    g_tcIndex = GRAPHICS::GET_TIMECYCLE_MODIFIER_INDEX();
}
inline void timecycleClear() {
    if (!g_tcHash) return;
    if (GRAPHICS::GET_TIMECYCLE_MODIFIER_INDEX() == g_tcIndex) GRAPHICS::CLEAR_TIMECYCLE_MODIFIER();
    g_tcHash = 0;
    g_tcIndex = -1;
}

// The snow level: a float the game reads every frame and no native sets (Kerosene, 1.0.2.1 only, after checking
// the code that reads it). Snow on cars and specks on the grass.
inline float* snowLevelPtr() {
    static int state = 0;
    static float* ptr = nullptr;
    if (state) return ptr;
    state = -1;
    const uint8_t* base = static_cast<const uint8_t*>(getGameBase());
    static const uint8_t reader[] = {0x48, 0x83, 0xEC, 0x28, 0xC5, 0xFA, 0x10, 0x05, 0xDC, 0x93, 0xBD, 0x08};
    if (!base || getGameVersion() != vspawn::kBuild || !vspawn::readable(uint64_t(base) + 0x01F6D020, sizeof reader) ||
        memcmp(base + 0x01F6D020, reader, sizeof reader) != 0)
        return nullptr;
    MEMORY_BASIC_INFORMATION mi;
    if (!VirtualQuery(base + 0x0AB46408, &mi, sizeof mi) || mi.State != MEM_COMMIT || !(mi.Protect & 0xCC)) return nullptr;
    ptr = reinterpret_cast<float*>(const_cast<uint8_t*>(base) + 0x0AB46408);
    state = 1;
    return ptr;
}

// ---------------------------------------------------------------------------------------------------------
// Vehicle presets (Kerosene vehpresets.cpp): GTA VI 1.0.2.1 has no colour setter; paint, trim and parts come
// from the factory presets of the car's mod kit (a police Lowline is a Lowline on its police kit's preset).
// ---------------------------------------------------------------------------------------------------------
inline std::vector<uint32_t> presetsOf(const Vehicle& v) {
    std::vector<uint32_t> out;
    if (!exists(v) || !nativeExists(0xC16C62D9131B10A7ull)) return out;
    alignas(16) uint64_t buf[8] = {};
    vh::invoke<void>(0xC16C62D9131B10A7ull, v, reinterpret_cast<Any>(buf));
    uint64_t arr = buf[0];
    if (!vspawn::readable(arr, 0x28)) return out;
    uint64_t count = reinterpret_cast<const uint64_t*>(arr)[2];
    if (count == 0 || count > 1024 || !vspawn::readable(arr + 0x28, size_t(count) * 4)) return out;
    const uint32_t* d = reinterpret_cast<const uint32_t*>(arr + 0x28);
    for (uint64_t i = 0; i < count; ++i)
        if (d[i]) out.push_back(d[i]);
    return out;
}
inline bool applyPreset(const Vehicle& v, uint32_t preset) {
    if (!exists(v) || !preset || !nativeExists(0x6641A3E95C5A9BCFull)) return false;
    vh::invoke<void>(0x6641A3E95C5A9BCFull, v, uint64_t(preset));
    return true;
}

}  // namespace game
