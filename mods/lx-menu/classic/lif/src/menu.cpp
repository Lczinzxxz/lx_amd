// larping menu: an in-game menu for GTA VI story mode under LarpCity, on ViceHook.
//
// Features come from ViceMenu (ViceHook's menu, MIT) and Kerosene (MIT, github.com/ACDevkit/Kerosene), where
// each was worked out in game on build 1.0.2.1; game.hpp holds the ported game code. The look is the larping
// launcher's: a dark panel, a sidebar of pages, rows as cards, toggles as pills.
//
// Keys (game window focused): F5 opens and closes (Menu > Tecla changes it). Arrows or numpad 8/2/4/6 move,
// Enter or numpad 5 selects, Backspace or numpad 0 goes back. F4 (or the chosen key) or Home opens. Pad: RB + d-pad up opens; d-pad, A, B.
// Mouse: while open the cursor is free and clicks go to the menu, not the game (mouse.hpp). The keyboard still
// reaches the game, so you can walk with the menu open.
extern const wchar_t* lxDataDir();
#include <windows.h>

#include <algorithm>
#include <atomic>
#include <charconv>
#include <climits>
#include <cmath>
#include <cstdarg>
#include <cstdio>
#include <functional>
#include <map>
#include <mutex>
#include <numeric>
#include <string>
#include <string_view>
#include <vector>

#include <shvi/lx_wallet.hpp>
#include <shvi/shvi.hpp>

#include "../sdk/vicehook/natives.h"
#include "gfx.hpp"
#include "pengvin_ui.hpp"
#include "game.hpp"
#include "mouse.hpp"
#include "wallet.hpp"
#include "metaped.hpp"
#include "wardrobe.hpp"
#include "looks.hpp"
#include "fov.hpp"
#include "bodyshape.hpp"
#include "vehlooks.hpp"
#include "missions.hpp"
#include "training_data.hpp"
#include "lx_engine.hpp"

using namespace gfx;
using namespace game;

namespace {
// Declared ahead: defined further down.
struct Row;
void noKeyWatch(const Vehicle& v);
void noKeyUnlock(const Vehicle& v);
const char* presetName(uint32_t h);
namespace saveLook { uint64_t poll(); }
std::vector<std::pair<std::string, int>> g_binds;  // key binds: "page/label", key
const Row* findTopRow(const std::string& key);
void removeBind(const std::string& key);
std::string keyName(int vk);
void saveBinds();
std::atomic_bool g_open;    // read by the window and controller callbacks
std::atomic_bool g_typing;
std::atomic_int g_openKey{VK_F5};

constexpr const char* kVersion = "v1.0.2";

// ---------------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------------
std::wstring wide(const std::string& s) {
    int n = MultiByteToWideChar(CP_UTF8, 0, s.c_str(), -1, nullptr, 0);
    std::wstring w(n > 0 ? n - 1 : 0, L' ');
    if (n > 1) MultiByteToWideChar(CP_UTF8, 0, s.c_str(), -1, w.data(), n);
    return w;
}

// Upper case with accents (SAÚDE, DIREÇÃO): through the wide API, not toupper on UTF-8 bytes.
std::string upper(const std::string& s) {
    std::wstring w = wide(s);
    CharUpperBuffW(w.data(), DWORD(w.size()));
    return utf8(w);
}

std::string lower(std::string s) {
    for (char& c : s) c = char(tolower(static_cast<uint8_t>(c)));
    return s;
}

// Search text: lower case, '_' as space.
std::string norm(const std::string& s) {
    std::string o = lower(s);
    for (char& c : o)
        if (c == '_') c = ' ';
    return o;
}

bool keyDown(int vk) {
    HWND fg = GetForegroundWindow();
    DWORD pid = 0;
    GetWindowThreadProcessId(fg, &pid);
    return pid == GetCurrentProcessId() && GetAsyncKeyState(vk) < 0;
}

std::string clip(const std::string& s, size_t n) {
    std::wstring w = wide(s);
    return w.size() <= n ? s : utf8(w.substr(0, n)) + "…";
}

// ---------------------------------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------------------------------
struct {
    bool god, neverWanted, policeIgnore, everyoneIgnore, noRagdoll, invisible, stamina, fastRun, freeze, focus;
    int runRate = 2;  // x1.15: the most the game itself does
    bool infAmmo, noReload, oneShot;
    int impact;
    bool vehGod, vehAutoRepair, seatbelt, vehInvisible, bulletTyres;
    bool stayUndressed, forceStrip;
    bool fastRegen, drunk, noPedGravity, keepWeapons, infFuel, autoFlip, fullBeam, alarm, handbrake, blackout;
    int maxHealth, alpha;
    int topSpeed;
    bool noclip;
    bool clockFrozen, clockSync;
    int timeScale;
    int weather;
    bool holdWeather;
    int rain, wind, snow;
    int traffic = 4, peds = 4;
    bool noCops, noTrains, noBoats, fleePeds, riot, keepClear;
    int gravity;
    bool showCoords, showSpeed, showClock;
    bool espPeds, espVehicles, espBoxes = true, espLines;
    int espRange = 1;
    int savedWanted = -1;
    int wanted;
    bool superJump;
    int power;
    bool spawnInside = true, despawnPrev = true;
    bool pedDespawnPrev;
    bool fovOn;
    int fovPct = 2;                 // index into kFovPcts
    int driveKmh = 2, driveStyle = 1;
    // From other trainers (see CREDITS-AND-LICENSES.md)
    bool autoWalk, breath, magicBullets, flyCar, vehNoGravity, trafficNoGravity, aggroTraffic, anyoneDies, autoDoors,
        skipFail, espAnimals;
    int filter;
} S;

// Field of view: % of the game's own (fov.hpp).
const int kFovPcts[] = {80, 100, 120, 140, 160, 180, 200};
const float kRates[] = {1.05f, 1.10f, 1.15f, 1.25f, 1.5f, 2.0f, 2.5f, 3.0f, 4.0f, 5.0f};
const float kScales[] = {1.0f, 0.75f, 0.5f, 0.25f};
const float kDensity[] = {0.0f, 0.25f, 0.5f, 0.75f, 1.0f, 1.5f, 2.0f};
const float kPower[] = {1.0f, 2.0f, 5.0f, 10.0f, 25.0f, 50.0f};
const float kTopSpeed[] = {0.f, 20.f, 40.f, 80.f, 150.f};
const char* const kRainMods[] = {nullptr, "w_mod_precip_0", "w_mod_precip_100_drizzle", "w_mod_precip_40_rain",
                                 "w_mod_precip_100_rain", "w_mod_precip_100_heavyrain"};
const float kWind[] = {-1.0f, 0.0f, 3.0f, 6.0f, 9.0f, 12.0f};
struct SnowLevel {
    const char* weather;
    float hail, level, wind;
};
const SnowLevel kSnow[] = {
    {nullptr, 0.f, -0.01f, -1.f},  {"am_drizzle", 0.6f, 0.4f, -1.f},   {"am_drizzle", 1.0f, 0.6f, -1.f},
    {"am_rain", 1.0f, 0.8f, -1.f}, {"am_heavyrain", 1.0f, 1.0f, -1.f}, {"am_heavyrain", 1.0f, 1.0f, 12.f},
};

Vector3 g_slots[3];
bool g_slotSet[3];
Vector3 g_lastSpot;  // where you were before the last teleport
bool g_hasLastSpot;

// Menu settings, kept in menu.ini beside the textures.
struct {
    int key = 0;    // index into kKeys: F4 (LarpCity 1.3.0 took F5)
    int scale = 2;  // index into kUiScales: 100%
    int pos = 0;    // index into kPositions (the last: where you dragged it)
    int px = 0, py = 500;  // the panel's place, 0..1000 of the free space
    bool autoload = false;
    bool remember = true;  // safe options saved on their own and put back at start
    bool watermark = false;  // "LX MENU" at the top left
    int profile = 0;
    int lang = 0;  // 0 English, 1 Português
} C;
// Not F2, F5, F6, F7, F9 or F10: LarpCity uses those (F5 since 1.3.0). Not Insert or ` either: ViceHook
// reloads the mods on Insert and opens its console on `. Home always opens too.
const int kKeys[] = {VK_F5, VK_F8, VK_F11, VK_HOME, VK_END, VK_DELETE};
const char* kKeyNames[] = {"F5", "F8", "F11", "Home", "End", "Delete"};
constexpr int kKeyCount = 6;
// 100% is the old 90%; 130% is the largest.
const float kUiScales[] = {0.72f, 0.81f, 0.9f, 1.035f, 1.17f};
struct Pos {
    const char* name;
    int x, y;
};
const Pos kPositions[] = {{"Esquerda", 0, 500},          {"Centro", 500, 500},         {"Direita", 1000, 500},
                          {"Sup. esquerdo", 0, 0},       {"Sup. direito", 1000, 0},    {"Inf. esquerdo", 0, 1000},
                          {"Inf. direito", 1000, 1000},  {"Arrastada", -1, -1}};
constexpr int kPosCount = 8;
std::wstring g_ini;

void loadConfig() {
    auto get = [](const wchar_t* k, int def, int lo, int hi) {
        int v = GetPrivateProfileIntW(L"menu", k, def, g_ini.c_str());
        return v < lo || v > hi ? def : v;
    };
    // The key is kept by name (v1 kept an index into a list that had F6, which LarpCity uses).
    wchar_t name[32] = {};
    GetPrivateProfileStringW(L"menu", L"open", L"F5", name, 32, g_ini.c_str());
    for (int i = 0; i < kKeyCount; i++)
        if (wide(kKeyNames[i]) == name) C.key = i;
    g_openKey.store(kKeys[C.key], std::memory_order_relaxed);
    // v1 had 4 sizes (90 100 115 130%) under "scale"; "size" is the index into the 5 of now.
    C.scale = get(L"size", -1, 0, 4);
    if (C.scale < 0) C.scale = std::min(4, get(L"scale", 1, 0, 3) + 1);
    C.pos = get(L"position", C.pos, 0, kPosCount - 1);
    C.px = get(L"x", C.px, 0, 1000);
    C.py = get(L"y", C.py, 0, 1000);
    C.autoload = get(L"autoload", 0, 0, 1) != 0;
    C.remember = get(L"remember", 1, 0, 1) != 0;
    C.watermark = get(L"watermark", 0, 0, 1) != 0;
    C.profile = get(L"profile", 0, 0, 2);
    wchar_t lang[8] = {};
    GetPrivateProfileStringW(L"menu", L"language", L"pt", lang, 8, g_ini.c_str());
    C.lang = std::wstring(lang) == L"pt" ? 1 : 0;
    i18n::g_lang = C.lang;
}

void saveConfig() {
    g_openKey.store(kKeys[C.key], std::memory_order_relaxed);
    auto put = [](const wchar_t* k, int v) {
        WritePrivateProfileStringW(L"menu", k, std::to_wstring(v).c_str(), g_ini.c_str());
    };
    WritePrivateProfileStringW(L"menu", L"open", wide(kKeyNames[C.key]).c_str(), g_ini.c_str());
    put(L"size", C.scale);
    put(L"position", C.pos);
    put(L"x", C.px);
    put(L"y", C.py);
    put(L"autoload", C.autoload);
    put(L"remember", C.remember);
    put(L"watermark", C.watermark);
    put(L"profile", C.profile);
    WritePrivateProfileStringW(L"menu", L"language", C.lang ? L"pt" : L"en", g_ini.c_str());
}

// ---------------------------------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------------------------------
void heal() {
    Ped p = me();
    ENTITY::SET_ENTITY_HEALTH(p, ENTITY::GET_ENTITY_MAX_HEALTH(p, FALSE), Entity{}, FALSE, FALSE);
    FIRE::STOP_ENTITY_FIRE(p, FALSE, TRUE);  // put out the fire too (gta6master-vodka)
    for (int i = 0; i < 6; i++) {
        float max = PED::VI_GET_PED_VITAL_MAX(p, i);
        if (max > 0) PED::VI_SET_PED_VITAL(p, max, i);
    }
}

void clearWanted() { PLAYER::CLEAR_PLAYER_WANTED_LEVEL(me()); }

void setWanted(int level) {
    clearWanted();
    if (level > 0) PLAYER::VI_RAISE_PLAYER_WANTED_LEVEL(me(), level);
}

void launch(Entity e, float forward, float up) {
    Vector3 f = ENTITY::GET_ENTITY_FORWARD_VECTOR(e);
    ENTITY::SET_ENTITY_VELOCITY(e, vec(f.x * forward, f.y * forward, up));
}

bool needVehicle(Vehicle& v) {
    v = vehicle();
    if (!v.valid()) notify("Entre em um veículo primeiro");
    return v.valid();
}

void rememberSpot() {
    g_lastSpot = coords(mover());
    g_hasLastSpot = true;
}

void enterNearestVehicle() {
    std::vector<Vehicle> vs;
    nearby(60.f, nullptr, &vs);
    Vector3 c = coords(me());
    Vehicle best;
    float bd = 1e9f;
    for (const Vehicle& v : vs) {
        float d = dist(coords(v), c);
        if (d < bd) bd = d, best = v;
    }
    if (!best.valid()) return notify("Nenhum veículo por perto");
    noKeyUnlock(best);  // unlocked and no key needed, as "Destrancar (sem chave)"
    noKeyWatch(best);
    PED::SET_PED_INTO_VEHICLE(me(), best, -1);
}

void repairVehicle(bool quiet = false) {
    Vehicle v = vehicle();
    if (!v.valid()) {
        if (!quiet) notify("Entre em um veículo primeiro");
        return;
    }
    VEHICLE::SET_VEHICLE_FIXED(v);
    VEHICLE::SET_VEHICLE_UNDRIVEABLE(v, FALSE);
    VEHICLE::SET_VEHICLE_ENGINE_HEALTH(v, 1000.f);
    VEHICLE::SET_VEHICLE_BODY_HEALTH(v, 1000.f);
    VEHICLE::SET_VEHICLE_PETROL_TANK_HEALTH(v, 1000.f);
    VEHICLE::SET_VEHICLE_DIRT_LEVEL(v, 0.f);
    if (!quiet) notify("Veículo reparado");
}

void boost(float add) {
    Vehicle v;
    if (!needVehicle(v)) return;
    float speed = add == 0 ? 0 : ENTITY::GET_ENTITY_SPEED(v) + add;
    VEHICLE::SET_VEHICLE_FORWARD_SPEED(v, speed, FALSE);
}

void step(float fwd, float up) {
    Entity e = mover();
    teleport(e, offset(e, 0, fwd, up));
}

// Move once so the scene can stream around the player. Only query the ground
// once the collision native says it is ready (ViceHook 0.6.0). The low probes
// and the short check after release are adapted from Kerosene (MIT), a4721fd.
enum class TeleportPhase { Idle, Prefetching, FindingGround, Settling, Watching };
struct GroundProbe { float height; ULONGLONG wait; };
constexpr GroundProbe kGroundProbes[] = {{40.f, 1500}, {140.f, 900}, {8.f, 900}, {280.f, 900}, {450.f, 900}};
struct {
    TeleportPhase phase = TeleportPhase::Idle;
    Ped ped;
    Entity mover;
    Entity held;
    Vector3 origin;
    Vector3 dest;
    float originHeading = 0.f;
    bool findGround = false;
    bool returning = false;
    bool water = false;
    bool prefetching = false;
    bool ownsStreamingFocus = false;
    size_t probe = 0;
    unsigned rescues = 0;
    ULONGLONG requested = 0;
    ULONGLONG started = 0;
    ULONGLONG nextProbe = 0;
} g_tp;

bool groundStreamingNatives(bool findGround) {
    return nativeExists(0x9D5FCC36F5C8DF0Eull) && nativeExists(0x294E68AB82610485ull) &&
           (!findGround || nativeExists(0x9CE61954D5D63565ull));
}

void tpUnfreeze() {
    const auto held = g_tp.held;
    g_tp.held = {};
    if (!exists(held)) return;
    ENTITY::SET_ENTITY_VELOCITY(held, vec(0.f, 0.f, 0.f));
    ENTITY::FREEZE_ENTITY_POSITION(held, S.noclip || (held == me() && S.freeze));
}

void tpStopPrefetch() {
    if (!g_tp.prefetching) return;
    g_tp.prefetching = false;
    STREAMING::NEW_LOAD_SCENE_STOP();
    if (g_tp.ownsStreamingFocus) {
        g_tp.ownsStreamingFocus = false;
        STREAMING::CLEAR_FOCUS();
    }
}

void tpRelease() {
    g_tp.phase = TeleportPhase::Idle;
    tpStopPrefetch();
    tpUnfreeze();
}

// The pause menu's mission commands (missions.hpp, from yasmani-menu).
void missionCommand(missions::Command c, const char* done) {
    const int r = missions::command(c);
    notify(r > 0 ? std::string(done) : r == 0 ? std::string("Nenhuma missão em andamento") : std::string("Só na versão 1.0.2.1 do jogo"));
}

float teleportDistanceSquared(Vector3 a, Vector3 b) {
    const float dx = a.x - b.x;
    const float dy = a.y - b.y;
    return dx * dx + dy * dy;
}

bool tpWaterAt(Vector3 p, float ground, float* surface) {
    if (!nativeExists(0x5D9D3FC0230C96F5ull)) return false;
    for (float height : {ground + 3.f, std::max(0.f, ground) + 40.f}) {
        alignas(16) float water[4] = {};
        p.z = height;
        if (WATER::GET_WATER_HEIGHT_NO_WAVES(p, reinterpret_cast<Any>(water)) &&
            std::isfinite(water[0]) && water[0] > ground + 0.3f && water[0] <= height) {
            *surface = water[0];
            return true;
        }
    }
    return false;
}

void tpPlace(Vector3 point, TeleportPhase phase, ULONGLONG now) {
    const auto e = g_tp.mover;
    if (g_tp.held != e) {
        ENTITY::FREEZE_ENTITY_POSITION(e, TRUE);
        g_tp.held = e;
    }
    STREAMING::REQUEST_COLLISION_AT_COORD(point);
    teleport(e, point);
    g_tp.phase = phase;
    g_tp.started = now;
}

float tpApproach(Vector3 d) {
    return d.z > 1.f ? d.z + 18.f : kGroundProbes[0].height;
}

void tpBeginMove(ULONGLONG now) {
    const auto d = g_tp.dest;
    g_tp.nextProbe = now + kGroundProbes[0].wait;
    const auto phase = g_tp.findGround ? TeleportPhase::FindingGround : TeleportPhase::Settling;
    logLine(fmt("LX teleporte direto: %.1f %.1f %.1f, terreno=%d", d.x, d.y, d.z, g_tp.findGround ? 1 : 0).c_str());
    tpPlace(vec(d.x, d.y, g_tp.findGround ? tpApproach(d) : d.z), phase, now);
}

void teleportTo(Vector3 d, bool findGround, bool preloadReturn = false) {
    if (g_tp.phase != TeleportPhase::Idle && g_tp.phase != TeleportPhase::Watching)
        return notify("Aguarde o teleporte em andamento");
    if (S.noclip || S.freeze) return notify("Desligue o no-clip e o congelamento para teleportar");
    const Ped ped = me();
    if (!playerReady(ped)) return notify("Aguarde o controle do personagem para teleportar");
    const Entity e = mover();
    if (!exists(e)) return notify("O personagem ainda não está disponível");
    if (!std::isfinite(d.x) || !std::isfinite(d.y) || !std::isfinite(d.z)) return;

    if (!groundStreamingNatives(findGround)) return notify("Teleporte indisponível nesta build");

    g_tp = {};
    g_tp.findGround = findGround;
    g_tp.ped = ped;
    g_tp.mover = e;
    g_tp.origin = coords(e);
    g_tp.dest = d;
    g_tp.originHeading = heading(e);
    const auto now = GetTickCount64();
    g_tp.requested = now;
    // Ask for nearby data before a long jump while the origin stays visible.
    // This scene request is ours only if the game accepted it.
    constexpr float kFar = 1500.f;
    const bool longJump = teleportDistanceSquared(d, g_tp.origin) > kFar * kFar;
    if ((findGround || preloadReturn) && longJump &&
        nativeExists(0x40D0E830AEC0755Aull) && nativeExists(0x63C1863CA574FEE6ull) &&
        nativeExists(0x3888A0D530BA20AFull) && nativeExists(0xA3F8F868F6F608E4ull) &&
        !STREAMING::IS_LOAD_SCENE_ACTIVE()) {
        const auto approach = findGround ? vec(d.x, d.y, tpApproach(d)) : d;
        STREAMING::REQUEST_COLLISION_AT_COORD(approach);
        if (STREAMING::NEW_LOAD_SCENE_START_SPHERE(approach, 96.f, 0)) {
            g_tp.prefetching = true;
            if (nativeExists(0x99BABF1DDA091077ull) && nativeExists(0x1B6C104179335083ull)) {
                STREAMING::SET_FOCUS_POS_AND_VEL(approach, vec(0.f, 0.f, 0.f));
                g_tp.ownsStreamingFocus = true;
            }
            if (nativeExists(0xAF2E76B07C5728E9ull)) {
                STREAMING::REQUEST_ADDITIONAL_COLLISION_AT_COORD(approach);
            }
            g_tp.phase = TeleportPhase::Prefetching;
            g_tp.started = now;
            logLine("LX teleporte: solicitou a região antes do salto");
            return;
        }
    }
    if (preloadReturn && longJump) return notify("Região de retorno ainda indisponível");
    tpBeginMove(now);
}

void startWaypointTeleport() {
    if (!HUD::IS_WAYPOINT_ACTIVE()) return notify("Nenhum waypoint marcado no mapa");
    teleportTo(MAP::_GET_WAYPOINT_COORDS(), true);
}

void tpReturn(ULONGLONG now, const char* reason) {
    logLine(reason);
    tpStopPrefetch();
    g_tp.returning = true;
    g_tp.findGround = false;
    g_tp.water = false;
    g_tp.dest = g_tp.origin;
    tpPlace(g_tp.origin, TeleportPhase::Settling, now);
    ENTITY::SET_ENTITY_HEADING(g_tp.mover, g_tp.originHeading);
    notify("O terreno não ficou firme. Voltando ao ponto de partida");
}

void tpConfirm(Vector3 here, ULONGLONG now) {
    if (!g_tp.returning) {
        g_lastSpot = g_tp.origin;
        g_hasLastSpot = true;
    }
    logLine(fmt("LX teleporte confirmado: %.1f %.1f %.1f em %llu ms, retorno=%d", here.x, here.y, here.z, now - g_tp.requested,
                g_tp.returning ? 1 : 0).c_str());
    tpUnfreeze();
    tpStopPrefetch();
    g_tp.phase = g_tp.findGround && !g_tp.water ? TeleportPhase::Watching : TeleportPhase::Idle;
    g_tp.started = now;
}

void tickTeleport() {
    if (g_tp.phase == TeleportPhase::Idle) return;
    const auto ped = me();
    if (ped != g_tp.ped || !exists(ped) || ENTITY::IS_ENTITY_DEAD(ped) ||
        DLC::GET_IS_LOADING_SCREEN_ACTIVE() || STREAMING::IS_PLAYER_SWITCH_IN_PROGRESS() || S.noclip) {
        tpRelease();
        return;
    }
    const auto now = GetTickCount64();
    const auto elapsed = now - g_tp.started;
    const auto e = mover();
    if (e != g_tp.mover || !exists(e)) {
        tpRelease();
        return;
    }

    if (g_tp.phase == TeleportPhase::Prefetching) {
        constexpr ULONGLONG kSceneTimeoutMs = 8000;
        const auto d = g_tp.dest;
        const bool active = STREAMING::IS_LOAD_SCENE_ACTIVE();
        const bool ready = active && STREAMING::IS_LOAD_SCENE_LOADED();
        float surface;
        if (ready && !g_tp.findGround) {
            logLine(fmt("LX teleporte: cena de retorno confirmada em %llu ms", elapsed).c_str());
            tpPlace(d, TeleportPhase::Settling, now);
        } else if (ready && groundZ(d, &surface)) {
            float water;
            g_tp.water = tpWaterAt(d, surface, &water);
            if (g_tp.water) surface = water;
            g_tp.dest.z = surface + 0.35f;
            logLine(fmt("LX teleporte: cena e solo confirmados em %llu ms, solo=%.1f", elapsed, surface).c_str());
            tpPlace(g_tp.dest, TeleportPhase::Settling, now);
        } else if (!active || elapsed >= kSceneTimeoutMs) {
            logLine(fmt("LX teleporte: espera encerrada em %llu ms, ativa=%d, pronta=%d", elapsed, active, ready).c_str());
            tpRelease();
            notify("O destino ainda está sem solo disponível");
        }
        return;
    }
    const auto here = coords(e);
    const bool close = teleportDistanceSquared(here, g_tp.dest) < 9.f;
    if (g_tp.phase == TeleportPhase::Watching) {
        if (elapsed > 2500 || !close) return tpRelease();
        if (here.z >= g_tp.dest.z - 2.f) return;
        if (g_tp.rescues++ >= 2) return tpReturn(now, "LX teleporte: o chão cedeu após soltar o personagem");
        tpPlace(g_tp.dest, TeleportPhase::Settling, now);
        return;
    }

    STREAMING::REQUEST_COLLISION_AT_COORD(here);
    const bool collision = elapsed >= 120 && ENTITY::HAS_COLLISION_LOADED_AROUND_ENTITY(e);
    if (g_tp.phase == TeleportPhase::FindingGround) {
        const auto d = g_tp.dest;
        float surface;
        const bool solid = close && collision && groundZ(d, &surface);
        if (!solid) surface = -30.f;
        float water;
        const bool lastProbe = now >= g_tp.nextProbe && g_tp.probe + 1 == std::size(kGroundProbes);
        const bool hasWater = close && (solid || lastProbe) && tpWaterAt(d, surface, &water);
        if (solid || hasWater) {
            if (hasWater) surface = water;
            g_tp.water = hasWater;
            g_tp.dest.z = surface + 0.35f;
            tpPlace(g_tp.dest, TeleportPhase::Settling, now);
            logLine(fmt("LX terreno confirmado: %.1f %.1f %.1f em %llu ms", d.x, d.y, surface, elapsed).c_str());
        } else if (now >= g_tp.nextProbe) {
            if (++g_tp.probe == std::size(kGroundProbes)) return tpReturn(now, "LX teleporte: terreno não encontrado");
            const auto step = kGroundProbes[g_tp.probe];
            tpPlace(vec(d.x, d.y, step.height), TeleportPhase::FindingGround, now);
            g_tp.nextProbe = now + step.wait;
        }
        return;
    }

    if (elapsed >= 300 && close && std::fabs(here.z - g_tp.dest.z) < 4.f && (g_tp.water || collision))
        return tpConfirm(here, now);
    if (elapsed < 4500) return;
    if (!g_tp.returning) return tpReturn(now, "LX teleporte: colisão no piso não confirmada");
    tpRelease();
    logLine("LX teleporte: não foi possível confirmar a colisão no retorno");
}

void addHours(int h) {
    int hour = ((CLOCK::GET_CLOCK_HOURS() + h) % 24 + 24) % 24;
    CLOCK::SET_CLOCK_TIME(hour, CLOCK::GET_CLOCK_MINUTES(), 0, FALSE);
}

// ---- weather ----
void applyWeather(int i) {
    if (i < 0 || i >= kWeatherCount) return;
    forceWeather(joaat(kWeatherDefs[i].id));
    if (S.holdWeather) freezeWeather(true);
    if (S.rain && kRainMods[S.rain]) timecycle(kRainMods[S.rain], 1.f);  // a weather change can drop it
}

void applyRain(int i) {
    if (i == 0 || !kRainMods[i]) return timecycleClear();
    S.snow = 0;
    timecycle(kRainMods[i], 1.f);
}

void applySnow(int i) {
    const SnowLevel& sn = kSnow[i];
    if (float* lvl = snowLevelPtr()) *lvl = sn.level;
    if (i == 0) return timecycleClear();
    S.rain = 0;
    forceWeather(joaat(sn.weather));
    timecycle("w_mod_misc_hail", sn.hail);
    if (sn.wind >= 0) MISC::SET_WIND_SPEED(sn.wind);
    if (!snowLevelPtr()) notify("Neve no chão só na versão 1.0.2.1; caindo, funciona");
}

// ---- weapons ----
void giveAndNotify(uint32_t hash, std::string name) {
    post("Pegando " + name, [hash, name] {
        if (giveWeapon(me(), hash, true)) notify(name + " na mão");
        else notify("O jogo não entregou " + name);
    });
}

void giveGroup(int g) {
    validateWeapons();
    std::vector<std::pair<uint32_t, std::string>> list;
    for (const Weapon& w : g_weapons)
        if (w.group == g) list.push_back({w.hash, w.name});
    post(std::string("Pegando ") + weaponGroupName(g), [list] {
        int n = 0;
        for (auto& [h, name] : list) n += giveWeapon(me(), h, false) ? 1 : 0;
        notify(fmt("%d de %d armas entregues", n, int(list.size())));
    });
}

void refillAll() {
    validateWeapons();
    Ped p = me();
    int n = 0;
    for (const Weapon& w : g_weapons)
        if (carried(p, w.hash)) fillAmmo(p, w.hash), n++;
    notify(fmt("Munição cheia (%d armas)", n));
}

// Vehicle gun (an idea from ScriptHookVI 0.9 by nanoeray, MIT; our own spawning): each shot throws a random vehicle
// from in front of you along where the camera looks, at 70 m/s. The last 6 stay, older ones are deleted.
std::vector<Vehicle> g_gunCars;
ULONGLONG g_lastGunCar;
bool g_gunBusy;

void fireVehicle() {
    const ULONGLONG now = GetTickCount64();
    if (g_gunBusy || now - g_lastGunCar < 400) return;
    std::vector<int> ok;
    for (int i = 0; i < kVehicleCount; ++i)
        if (g_vehState[i] > 0) ok.push_back(i);
    if (ok.empty()) return;
    g_lastGunCar = now;
    const uint64_t key = kVehicles[ok[size_t(rand()) % ok.size()]].key;
    g_gunBusy = post("Arma de veículos", [key] {
        struct EndJob { ~EndJob() { g_gunBusy = false; } } end;
        const Ped ped = me();
        if (!playerReady(ped)) return;
        const Vector3 c = CAM::GET_GAMEPLAY_CAM_COORD(), me0 = coords(ped);
        const Vector3 d = rotToDir(CAM::GET_GAMEPLAY_CAM_ROT(2));
        const Vector3 pos = vec(me0.x + d.x * 7.f, me0.y + d.y * 7.f, std::max(me0.z + 1.f, c.z + d.z * 7.f));
        Vehicle v;
        const bool made = loadModel(key, 3000) && playerReady(ped) && createVehicle(key, pos, heading(ped), &v);
        releaseModel(key);
        if (made && playerReady(ped) && exists(v)) {
            ENTITY::SET_ENTITY_VELOCITY(v, vec(d.x * 70.f, d.y * 70.f, d.z * 70.f));
            g_gunCars.push_back(v);
            while (g_gunCars.size() > 6) {
                if (exists(g_gunCars.front())) deleteEntity(g_gunCars.front());
                g_gunCars.erase(g_gunCars.begin());
            }
        }
    });
}

void onShot() {
    if (S.impact == 6) {
        fireVehicle();
        if (!S.oneShot) return;
    }
    Vector3 at;
    Entity e;
    if (!aimHit(&at, &e)) return;
    Ped self = me();
    if (S.oneShot && e.valid() && ENTITY::IS_ENTITY_A_PED(e) && e != self)
        ENTITY::SET_ENTITY_HEALTH(e, 0, self, FALSE, FALSE);
    const bool tooClose = dist(at, coords(self)) < 3.0f;
    switch (S.impact) {
        case 1:
            if (!tooClose) FIRE::ADD_EXPLOSION(at, 2, 1.0f, TRUE, FALSE, 1.0f);
            break;
        case 2:
            if (!tooClose) FIRE::START_SCRIPT_FIRE(at, 25.f, Any(0), 1.0f, 0);
            break;
        case 3:
            rememberSpot();
            teleport(mover(), vec(at.x, at.y, at.z + 1.0f));
            break;
        case 4:
            if (e.valid() && e != self && e != vehicle()) {
                post("Removendo objeto da mira", [e, self] {
                    if (vspawn::ownerReady() && playerReady(self)) deleteEntity(e);
                });
            }
            break;
        case 5:
            if (e.valid() && e != self) {
                Vector3 from = CAM::GET_GAMEPLAY_CAM_COORD();
                float dx = at.x - from.x, dy = at.y - from.y, dz = at.z - from.z;
                float l = std::sqrt(dx * dx + dy * dy + dz * dz);
                if (l > 0.01f) {
                    const float f = 60.f / l;
                    ENTITY::APPLY_FORCE_TO_ENTITY(e, 1, vec(dx * f, dy * f, dz * f + 10.f), vec(0, 0, 0), 0, FALSE, TRUE,
                                                  TRUE, FALSE, TRUE);
                }
            }
            break;
        default:
            break;
    }
}

// ---- vehicles ----
std::vector<Vehicle> g_myVehicles;

// A spot near you (beside the car you're in), on the ground.
Vector3 spotAhead(float ahead, float side) {
    Entity m = mover();
    Vector3 p = offset(m, side, ahead, 0.f);
    float z = 0;
    if (groundZ(p, &z) && std::fabs(z - p.z) < 6.f) p.z = z + 0.6f;
    return p;
}

void pruneMine() {
    g_myVehicles.erase(std::remove_if(g_myVehicles.begin(), g_myVehicles.end(), [](const Vehicle& x) { return !exists(x); }),
                       g_myVehicles.end());
    std::erase_if(g_ours, [](const Entity& e) { return !exists(e); });
}

void removeCreatedEntities(std::vector<Entity>& list) {
    std::erase_if(list, [](const Entity& entity) { return !exists(entity); });
    if (list.empty()) return notify("Nenhuma entidade criada para remover");
    const Ped ped = me();
    if (!playerReady(ped) || !vspawn::ownerReady() || !playerReady(ped))
        return notify("O jogo ainda não liberou a remoção. Tente de novo na partida");
    const std::vector<Entity> requested = list;
    for (const Entity& entity : requested) deleteEntity(entity);
    // Native deletion can take effect after the following simulation ticks.
    WAIT(150);
    size_t remaining = 0;
    for (const Entity& entity : requested) remaining += exists(entity);
    std::erase_if(list, [](const Entity& entity) { return !exists(entity); });
    std::erase_if(g_ours, [](const Entity& entity) { return !exists(entity); });
    notify(fmt("%zu apagados, %zu preservados", requested.size() - remaining, remaining));
}

void removeTrackers(Vehicle v);

// The factory preset each car got from the menu (spawned with one, or Next / Previous / Random), for the Garage.
std::vector<std::pair<Vehicle, uint32_t>> g_vehPresets;
void notePreset(const Vehicle& v, uint32_t preset) {
    g_vehPresets.erase(std::remove_if(g_vehPresets.begin(), g_vehPresets.end(),
                                      [&](const std::pair<Vehicle, uint32_t>& e) { return e.first == v || !exists(e.first); }),
                       g_vehPresets.end());
    if (preset) g_vehPresets.push_back({v, preset});
}
uint32_t presetOfCar(const Vehicle& v) {
    for (const auto& e : g_vehPresets)
        if (e.first == v) return e.second;
    return 0;
}

void spawnVehicleModel(uint64_t key, std::string label, uint32_t preset) {
    post("Criando " + label, [key, label, preset] {
        const Ped ped = me();
        if (!playerReady(ped)) return notify("Aguarde o controle do personagem para criar o veículo");
        if (!key || !loadModel(key, 6000) || !playerReady(ped)) {
            releaseModel(key);
            return notify("O veículo não ficou pronto: " + label);
        }
        const Vehicle old = vehicle();
        const bool wasIn = exists(old);
        // On foot with "Apagar o anterior": the new car takes the previous one's spot, facing the same way, even if
        // you walked away from it (Cookie Trainer 1.1.0).
        bool takeSpot = false;
        Vector3 spot{};
        float spotH = 0.f;
        if (S.despawnPrev && !wasIn)
            for (auto it = g_myVehicles.rbegin(); it != g_myVehicles.rend(); ++it)
                if (exists(*it) && !ENTITY::IS_ENTITY_DEAD(*it)) {
                    spot = coords(*it);
                    spotH = heading(*it);
                    takeSpot = true;
                    break;
                }
        const Vector3 pos = wasIn ? spotAhead(0.f, 4.5f) : takeSpot ? vec(spot.x, spot.y, spot.z + 0.3f) : spotAhead(5.f, 0.f);
        if (!takeSpot) {
            const Entity anchor = wasIn ? old : ped;
            Vector3 from = coords(anchor);
            from.z += 1.0f;
            constexpr int worldGeometry = 1;
            if (rayHit(from, vec(pos.x, pos.y, pos.z + 1.0f), worldGeometry, anchor, nullptr, nullptr)) {
                releaseModel(key);
                return notify("Há um obstáculo no ponto de criação. Tente em uma área livre");
            }
        }
        Vehicle v;
        const bool ok = createVehicle(key, pos, takeSpot ? spotH : heading(wasIn ? old : ped), &v);
        releaseModel(key);
        if (!ok || !exists(v)) return notify("Não deu para criar " + label);
        pruneMine();
        g_myVehicles.push_back(v);
        if (!vspawn::claimCreated(v, ped)) return notify("O veículo apareceu, mas o jogo não liberou o controle");
        if (preset) applyPreset(v, preset);
        notePreset(v, preset);
        removeTrackers(v);  // a spawned car would otherwise be flagged as stolen
        VEHICLE::SET_VEHICLE_ENGINE_ON(v, TRUE, TRUE, FALSE);
        if ((S.spawnInside || wasIn) && vehicle() == old) PED::SET_PED_INTO_VEHICLE(ped, v, -1);
        // Some cars (supercars among them) switch the engine off when you're put in the seat: start it again after.
        for (int t = 0; t < 4; ++t) {
            WAIT(250);
            if (!playerReady(ped) || !exists(v)) return;
            VEHICLE::SET_VEHICLE_ENGINE_ON(v, TRUE, TRUE, FALSE);
        }
        const bool hasPrevious = g_myVehicles.size() > 1;
        if (S.despawnPrev && hasPrevious && vspawn::ownerReady() && playerReady(ped)) {
            for (const Vehicle& previous : g_myVehicles)
                if (previous != v && exists(previous)) deleteEntity(previous);
        }
        if (!playerReady(ped) || !exists(v)) return;
        noKeyWatch(v);
        notify(label + " criado");
    });
}

int g_presetIdx = -1;
Vehicle g_presetVeh;
void cyclePreset(int dir) {
    Vehicle v;
    if (!needVehicle(v)) return;
    if (v != g_presetVeh) g_presetIdx = -1, g_presetVeh = v;
    std::vector<uint32_t> list = presetsOf(v);
    if (list.empty()) return notify("O jogo não tem visuais para este veículo");
    int n = int(list.size());
    g_presetIdx = g_presetIdx < 0 ? (dir > 0 ? 0 : n - 1) : ((g_presetIdx + dir) % n + n) % n;
    applyPreset(v, list[g_presetIdx]);
    notePreset(v, list[g_presetIdx]);
    const char* nm = presetName(list[g_presetIdx]);
    notify(nm ? fmt("Visual %d de %d: %s", g_presetIdx + 1, n, nm) : fmt("Visual %d de %d", g_presetIdx + 1, n));
}

// ---- tuning: what the game exposes to a plugin on this version (Kerosene / VISE research) ----
const uint32_t kTrackerSlot = 0x8C570222u;
const uint32_t kTrackers[] = {0x8BC8BE8Du, 0x3A402C7Eu, 0xBCD8A25Fu, 0x6CFDDD3Eu, 0x2147F71Cu};
const uint32_t kNitrous = 0x587B20F4u;  // NITROUS_BOOST_BASIC, for the BOOST slot

void removeTrackers(Vehicle v) {
    for (uint32_t t : kTrackers) vh::invoke<void>(0xBAF45734DD937C4Eull, v, t);
}

void fitNitrous(Vehicle v) { vh::invoke<void>(0xF8D9720AB9633C40ull, v, kNitrous, FALSE); }

void randomPreset() {
    Vehicle v;
    if (!needVehicle(v)) return;
    std::vector<uint32_t> list = presetsOf(v);
    if (list.empty()) return notify("O jogo não tem visuais para este veículo");
    int i = int(GetTickCount64() % list.size());
    if (v != g_presetVeh) g_presetVeh = v;
    g_presetIdx = i;
    applyPreset(v, list[i]);
    notePreset(v, list[i]);
    const char* nm = presetName(list[i]);
    notify(nm ? fmt("Visual %d de %d: %s", i + 1, int(list.size()), nm) : fmt("Visual %d de %d (aleatório)", i + 1, int(list.size())));
}

void maxTune() {
    Vehicle v;
    if (!needVehicle(v)) return;
    S.power = int(sizeof(kPower) / sizeof(kPower[0])) - 1;
    S.topSpeed = 4;
    repairVehicle(true);
    removeTrackers(v);
    fitNitrous(v);
    S.bulletTyres = true;
    VEHICLE::SET_VEHICLE_TYRES_CAN_BURST(v, FALSE);
    notify("Tunagem máxima: potência, velocidade, reparo, sem rastreador");
}

// No Key Needed (Kerosene 0.10.1, Gamen0ut, PR #54; the calls as oakboat/gta6master and VISE make them, MIT): a modern car
// you didn't buy asks for "Clone Key" and won't start, because of its lock state and two immobilizer bits. Unlocked,
// both bits cleared: on every car you spawn (at once, 1 s and 4 s later, in case the game locks it again), and by
// "Destrancar" on the car you're in.
void noKeyUnlock(const Vehicle& v) {
    if (!exists(v)) return;
    VEHICLE::SET_VEHICLE_DOORS_LOCKED(v, 1);
    vh::invoke<void>(0xE0EF4FFB6A7C23C7ull, v, FALSE);  // immobilizer bit 13 off
    vh::invoke<void>(0xEF7185CF3B34C7C6ull, v, FALSE);  // bit 12 off
}
struct NoKeyJob { Vehicle v; ULONGLONG born; int next; };
std::vector<NoKeyJob> g_noKey;
void noKeyWatch(const Vehicle& v) {
    g_noKey.erase(std::remove_if(g_noKey.begin(), g_noKey.end(), [&](const NoKeyJob& j) { return j.v == v; }), g_noKey.end());
    if (g_noKey.size() >= 32) g_noKey.erase(g_noKey.begin());
    g_noKey.push_back({v, GetTickCount64(), 0});
}
void tickNoKey(ULONGLONG now) {
    static const ULONGLONG kAgain[] = {0, 1000, 4000};
    for (size_t i = 0; i < g_noKey.size();) {
        NoKeyJob& j = g_noKey[i];
        bool done = !exists(j.v);
        if (!done && now >= j.born + kAgain[j.next]) {
            noKeyUnlock(j.v);
            done = ++j.next >= 3;
        }
        if (done) g_noKey.erase(g_noKey.begin() + long(i));
        else ++i;
    }
}

// Infinite fuel (Kerosene 0.10.1 fuel.cpp, from VISE): the tank's minimum level at full on the car you're in, back to 0
// on the one you left or when it's turned off; set again every 5 s in case the game resets it.
Vehicle g_fuelHeld;
void tickFuel(ULONGLONG now) {
    static ULONGLONG next = 0, reassert = 0;
    if ((!S.infFuel && !g_fuelHeld.valid()) || now < next) return;
    next = now + 500;
    const Vehicle v = vehicle();
    if (g_fuelHeld.valid() && (!S.infFuel || g_fuelHeld != v)) {
        if (exists(g_fuelHeld)) vh::invoke<void>(0x6B5AE56CDDA2D72Aull, g_fuelHeld, 0.f);  // _SET_MIN_PETROL_LEVEL_FRACTION
        g_fuelHeld = Vehicle{};
    }
    if (!S.infFuel || !v.valid()) return;
    if (g_fuelHeld != v || now >= reassert) {
        vh::invoke<void>(0x6B5AE56CDDA2D72Aull, v, 1.0f);
        g_fuelHeld = v;
        reassert = now + 5000;
    }
}

bool g_siren, g_muteSiren, g_hazard, g_interior, g_noHorn;
void tickDrive(ULONGLONG now);  // auto-drive, with the Garage and Shops further down

// Run speed, from Kerosene 0.10.0 (player.cpp runBoost, MIT). The game moves a ped on foot by its animation, and
// SET_PED_MOVE_RATE_OVERRIDE drops any rate above 1.15: before this, "x2" was +15%. A relative force of type 1 every
// frame on the ground adds about 0.8 m/s per unit (measured by Kerosene); a controller (feed-forward plus an integral
// term, ramped in over 0.3 s) holds mult x the normal speed, the way you're moving. No push in the air, and just after
// leaving the ground any speed above the ground speed is taken off (a push there adds up frame after frame).
struct RunBoost {
    Ped ped;
    float integ = 0.f, ramp = 0.f, groundSpeed = 0.f, sincePush = 99.f;
};
RunBoost g_run;
void runBoost(const Ped& p, float mult, float dt) {
    constexpr float kPerUnit = 0.8f, kMaxForce = 70.f, kIntegral = 2.5f, kRampTime = 0.3f, kGameRate = 1.15f;
    RunBoost& b = g_run;
    if (p != b.ped) { b = RunBoost{}; b.ped = p; }
    dt = std::max(0.f, std::min(0.1f, dt));
    b.sincePush += dt;
    // Up to +15% the game's own animation rate does it all (no push: a push at these speeds makes the ped slide).
    PED::SET_PED_MOVE_RATE_OVERRIDE(p, std::min(mult, kGameRate));
    if (mult <= kGameRate + 0.001f) { b.integ = 0.f; b.ramp = 0.f; return; }
    const Vector3 v = vh::invoke<Vector3>(0x95BE623A0D24F67Eull, p, FALSE);  // GET_ENTITY_SPEED_VECTOR, world space
    const float hs = std::sqrt(v.x * v.x + v.y * v.y);
    const bool air = ENTITY::IS_ENTITY_IN_AIR(p) || PED::IS_PED_FALLING(p) || PED::IS_PED_JUMPING(p);
    auto idle = [&] { b.integ = 0.f; b.ramp = 0.f; };
    if (air || !PED::IS_PED_ON_FOOT(p) || PED::IS_PED_RAGDOLL(p) || PED::IS_PED_SWIMMING(p) || PED::IS_PED_CLIMBING(p) ||
        PED::IS_PED_VAULTING(p) || PED::IS_PED_DIVING(p) || TASK::IS_PED_GETTING_UP(p) || S.noclip) {
        idle();
        if (air && b.sincePush < 0.6f && hs > b.groundSpeed + 0.5f && hs > 0.1f) {
            const float k = b.groundSpeed / hs;
            ENTITY::SET_ENTITY_VELOCITY(p, vec(v.x * k, v.y * k, v.z));
        }
        return;
    }
    b.groundSpeed = hs;
    const float base = TASK::IS_PED_SPRINTING(p) ? 7.0f : TASK::IS_PED_RUNNING(p) ? 4.5f : TASK::IS_PED_WALKING(p) ? 1.6f : 0.f;
    if (mult <= 1.001f || base <= 0.f || hs < 0.5f * base) { idle(); return; }  // standing, stopping, or blocked
    const float target = base * mult;
    b.groundSpeed = std::min(hs, target);
    const float ff = std::max(0.f, target - base * kGameRate) / kPerUnit;
    b.integ = std::max(-ff, std::min(kMaxForce, b.integ + kIntegral * (target - hs) * dt / kPerUnit));
    b.ramp = std::min(1.f, b.ramp + dt / kRampTime);
    const float force = std::max(0.f, std::min(kMaxForce, (ff + b.integ) * b.ramp));
    if (force <= 0.f) return;
    const Vector3 fw = ENTITY::GET_ENTITY_FORWARD_VECTOR(p);
    const float lx = (v.x * fw.y - v.y * fw.x) / hs, ly = (v.x * fw.x + v.y * fw.y) / hs;
    ENTITY::APPLY_FORCE_TO_ENTITY(p, 1, vec(lx * force, ly * force, 0.f), vec(0, 0, 0), 0, TRUE, TRUE, TRUE, FALSE, TRUE);
    b.sincePush = 0.f;
}

// No Ragdoll is held on one ped; a character switch gives the one left behind its ragdoll back (Kerosene 0.10.0,
// "let go on a character switch", e9ba620).
Ped g_ragdollHeld;
void ragdollLetGo(const Ped& p) {
    PED::SET_PED_CAN_RAGDOLL(p, TRUE);
    PED::SET_PED_CAN_RAGDOLL_FROM_PLAYER_IMPACT(p, TRUE);
    PED::CLEAR_RAGDOLL_BLOCKING_FLAGS(p, 0x3EFFF);
}

// Engine power and top speed belong to the car you're in. The car they were put on goes back to stock when you
// leave it, switch car, or set them to Normal; leaving it on foot also sets the options back to Normal.
// Top speed is set once per car and value (Kerosene: the native isn't meant to be called every frame).
Vehicle g_tunedVeh;
int g_tunedTop = -1;
Vehicle g_noGravVeh;  // the car "Veículo sem gravidade" is on
void tickTuning() {
    const Vehicle v = vehicle();
    if (S.vehNoGravity && v.valid()) g_noGravVeh = v;
    if (g_noGravVeh.valid() && g_noGravVeh != v) {  // left it: it falls again, and the option goes off on foot
        if (exists(g_noGravVeh)) VEHICLE::SET_VEHICLE_GRAVITY(g_noGravVeh, TRUE);
        g_noGravVeh = Vehicle{};
        if (!v.valid()) S.vehNoGravity = false;
    }
    const bool on = S.power || S.topSpeed;
    if (g_tunedVeh.valid() && (g_tunedVeh != v || !on)) {
        if (exists(g_tunedVeh)) {
            VEHICLE::SET_VEHICLE_CHEAT_POWER_INCREASE(g_tunedVeh, 1.0f);
            VEHICLE::MODIFY_VEHICLE_TOP_SPEED(g_tunedVeh, 0.f);
        }
        g_tunedVeh = Vehicle{};
        g_tunedTop = -1;
        // Tuning is per car: getting out puts the options back to Normal too, so the next car starts stock.
        // (Going straight from one car into another, as the garage does, keeps them.)
        if (!v.valid()) S.power = S.topSpeed = 0;
    }
    if (!on || !v.valid()) return;
    g_tunedVeh = v;
    VEHICLE::SET_VEHICLE_CHEAT_POWER_INCREASE(v, S.power ? kPower[S.power] : 1.0f);
    if (g_tunedTop != S.topSpeed) {
        VEHICLE::MODIFY_VEHICLE_TOP_SPEED(v, kTopSpeed[S.topSpeed]);
        g_tunedTop = S.topSpeed;
    }
}

// ---- peds ----
std::vector<Ped> g_myPeds;
std::vector<Ped> g_guards;

// Some models come out of createPed protected (story characters, mission crews: invincible, proofs, damaged only by
// the player). An NPC you make is an ordinary one: all of that is dropped, and again every half second
// (tickSlow) because the game's scripts put it back.
void unprotect(const Ped& p) {
    if (!exists(p)) return;
    ENTITY::SET_ENTITY_INVINCIBLE(p, FALSE);
    ENTITY::SET_ENTITY_CAN_BE_DAMAGED(p, TRUE);
    ENTITY::SET_ENTITY_PROOFS(p, 0, FALSE);
    ENTITY::SET_ENTITY_ONLY_DAMAGED_BY_PLAYER(p, FALSE);
    PED::SET_PED_CAN_RAGDOLL(p, TRUE);
}

// An ordinary NPC you make comes with nothing to shoot: some models carry the game's own weapons, and no native here
// takes an item out of a ped's inventory, so its ammo goes and its hands are emptied (again in the slow tick).
void disarm(const Ped& p) {
    if (!exists(p)) return;
    // _REMOVE_PED_WEAPONS_OF_TYPE(ped, carry class 1..3): the game's own remove of the first carried weapon of that
    // class (Kerosene 0.10.0 weapons.cpp clearKind). Two per class covers what a ped carries.
    for (int cls = 1; cls <= 3; ++cls)
        for (int k = 0; k < 2; ++k) vh::invoke<uint64_t>(0xEA2BB98924C11E6Cull, p, cls);
    WEAPON::_REMOVE_ALL_PED_AMMO(p);
    WEAPON::SET_CURRENT_PED_WEAPON(p, joaat("weapon_unarmed"), TRUE, 0, FALSE, FALSE, 0);
}

// Story characters are kept invincible by the game's own scripts. The game keeps SET_ENTITY_INVINCIBLE per calling
// script (VIMenu's finding, Geckomacabre/VIMenu asi/vimenu_asi.cpp), so the menu's "off" can't take another script's
// "on" away. An NPC you made that you hit and that loses no health takes the hit from here instead: a share of its
// health per hit, and death once it's low.
struct HitWatch { Ped p; int hp; ULONGLONG checkAt = 0; int hpAtHit = 0; };
std::vector<HitWatch> g_hitWatch;
void tickProtectedHits(const std::vector<Ped>& mine) {
    const Ped self = me();
    const ULONGLONG t = GetTickCount64();
    // Your shot at one of them counts as a hit too (a protected ped may not even register the damage).
    Entity shotAt;
    static ULONGLONG lastShot = 0;
    if (!mine.empty() && PED::IS_PED_SHOOTING(self) && t - lastShot > 150) {
        Vector3 at;
        if (aimHit(&at, &shotAt)) lastShot = t;
    }
    for (const Ped& p : mine) {
        if (!exists(p) || PED::IS_PED_DEAD_OR_DYING(p, TRUE)) continue;
        const int hp = ENTITY::GET_ENTITY_HEALTH(p);
        auto it = std::find_if(g_hitWatch.begin(), g_hitWatch.end(), [&](const HitWatch& w) { return w.p == p; });
        if (it == g_hitWatch.end()) { g_hitWatch.push_back({p, hp}); continue; }
        const bool damaged = ENTITY::HAS_ENTITY_BEEN_DAMAGED_BY_ENTITY(p, self, TRUE, FALSE) != FALSE;
        if (damaged) ENTITY::CLEAR_ENTITY_LAST_DAMAGE_ENTITY(p);
        if ((damaged || (shotAt.valid() && shotAt == p)) && !it->checkAt) it->checkAt = t + 300, it->hpAtHit = std::max(hp, it->hp);
        // 300 ms after the hit: no health lost means the game protects it
        if (it->checkAt && t >= it->checkAt) {
            it->checkAt = 0;
            if (hp >= it->hpAtHit) {
                const int mx = std::max(200, ENTITY::GET_ENTITY_MAX_HEALTH(p, FALSE));
                const int left = hp - mx / 3;
                ENTITY::SET_ENTITY_HEALTH(p, left <= 100 ? 0 : left, self, FALSE, FALSE);
            }
        }
        it->hp = ENTITY::GET_ENTITY_HEALTH(p);
    }
    g_hitWatch.erase(std::remove_if(g_hitWatch.begin(), g_hitWatch.end(), [](const HitWatch& w) { return !exists(w.p); }),
                     g_hitWatch.end());
}

// A pistol in hand: the first of the game's pistols it takes, else the game's basic cheat loadout (the
// synchronous collection native, as Cookie Trainer arms its guards) and a pistol from it. Worker fiber.
bool armWithPistol(const Ped& p) {
    validateWeapons();
    int tries = 0;
    for (const Weapon& w : g_weapons) {
        if (w.group != 0) continue;  // GROUP_PISTOL
        if (giveWeapon(p, w.hash, true)) return true;
        if (++tries >= 3) break;
    }
    WEAPON::_GIVE_WEAPON_COLLECTION_TO_PED(p, joaat("LOADOUT_CHEAT_BASIC_WEAPONS"), joaat("loadout"));
    WAIT(100);
    for (const Weapon& w : g_weapons)
        if (w.group == 0 && hasWeapon(p, w.hash)) {
            fillAmmo(p, w.hash);
            WEAPON::SET_CURRENT_PED_WEAPON(p, w.hash, TRUE, 0, FALSE, FALSE, 0);
            return true;
        }
    return false;
}

void spawnPedModel(uint64_t key, std::string label, bool guard) {
    post("Criando " + label, [key, label, guard] {
        const Ped owner = me();
        if (!playerReady(owner)) return notify("Aguarde o controle do personagem para criar o NPC");
        const Model* model = findPed(key);
        if (!key || (model && unsafePedName(model->name))) return notify(label + " não é um NPC compatível");
        if (!loadModel(key, 6000) || !playerReady(owner)) {
            releaseModel(key);
            return notify("O NPC não ficou pronto: " + label);
        }
        Vector3 pos = spotAhead(3.f, guard ? float(int(g_guards.size() % 3) - 1) * 1.5f : 0.f);
        Ped p;
        bool ok = createPed(key, pos, heading(owner) + 3.14159265f, &p);
        releaseModel(key);
        if (!ok || !exists(p)) return notify("Não deu para criar " + label);
        if (!vspawn::claimCreated(p, owner)) {
            if (worldReady()) deleteEntity(p);
            return notify("O jogo ainda não liberou o NPC");
        }
        if (guard) {
            Entity group = PED::GET_PED_GROUP_INDEX(me());
            if (group.valid()) PED::SET_PED_AS_GROUP_MEMBER(p, group);
            PED::SET_PED_RELATIONSHIP_GROUP_HASH(p, PED::GET_PED_RELATIONSHIP_GROUP_HASH(me()));
            PED::SET_PED_COMBAT_ABILITY(p, 2);
            PED::SET_PED_ACCURACY(p, 70);
            PED::SET_PED_KEEP_TASK(p, TRUE);
            armWithPistol(p);
            g_guards.push_back(p);
            notify(label + " é seu guarda-costas");
        } else {
            if (S.pedDespawnPrev && !g_myPeds.empty() && vspawn::ownerReady() && playerReady(owner))
                for (Ped& o : g_myPeds) deleteEntity(o);
            if (!playerReady(owner) || !exists(p)) return;
            g_myPeds.erase(std::remove_if(g_myPeds.begin(), g_myPeds.end(), [](const Ped& x) { return !exists(x); }),
                           g_myPeds.end());
            unprotect(p);
            disarm(p);
            g_myPeds.push_back(p);
            notify(label + " criado");
        }
    });
}

// A new model is a new ped, with nothing in its hands: the weapons you carry go over to it (and the one in your
// hand stays in your hand). Worker fiber.
bool changeModelKeepingWeapons(uint64_t key, bool force = false) {
    const Ped before = me();
    if (!playerReady(before)) return false;
    if (vehicle().valid()) {
        notify("Saia do veículo para trocar de personagem");
        return false;
    }
    validateWeapons();
    const uint32_t inHand = currentWeapon(before);
    std::vector<uint32_t> kept;
    for (const Weapon& w : g_weapons)
        if (carried(before, w.hash)) kept.push_back(w.hash);
    if (!setPlayerModel(key, force)) return false;
    const Ped now = me();
    if (!playerReady(now)) return false;
    if (now == before) return true;
    for (uint32_t w : kept) {
        if (!playerReady(now)) return false;
        giveWeapon(now, w, false);
    }
    if (!playerReady(now)) return false;
    if (inHand && std::find(kept.begin(), kept.end(), inHand) != kept.end())
        WEAPON::SET_CURRENT_PED_WEAPON(now, inHand, TRUE, 0, FALSE, FALSE, 0);
    return true;
}

void becomeModel(uint64_t key, std::string label) {
    post("Virando " + label, [key, label] {
        if (!key) return notify(label + " não é um NPC compatível");
        if (changeModelKeepingWeapons(key)) {
            const int n = looks::count(me(), key);
            notify(n > 1 ? fmt("Agora você é %s (%d visuais)", label.c_str(), n) : "Agora você é " + label);
        }
        else notify("O jogo não trocou para " + label);
    });
}

void playAsStory(uint32_t hash, std::string name) {
    post("Trocando para " + name, [hash, name] {
        const std::string why = game::playAsStory(hash);
        notify(why.empty() ? "Agora você é " + name : name + ": " + T(why));
    });
}

void moveProtagonist(bool bring) {
    post(bring ? "Trazendo o outro protagonista" : "Buscando o outro protagonista", [bring] {
        const Ped playerPed = me();
        const uint32_t current = storyCharOf(basePed());
        if (current != kJasonStory && current != kLuciaStory) return notify("Use Jason ou Lucia primeiro");
        const uint32_t partner = current == kJasonStory ? kLuciaStory : kJasonStory;
        const char* name = partner == kJasonStory ? "Jason" : "Lucia";
        Ped other = loadedProtagonist(partner);
        const bool wasLoaded = exists(other);
        if (!wasLoaded && bring) other = storyPed(partner);
        if (!exists(other) || other == playerPed || other == basePed() || PED::IS_PED_DEAD_OR_DYING(other, TRUE))
            return notify(fmt("%s não está disponível nesta parte da história", name));
        if (me() != playerPed || !exists(playerPed)) return notify("O personagem mudou. Tente de novo");

        if (!bring) {
            const Vector3 target = offset(other, 0, -2.5f, 0);
            if (!std::isfinite(target.z) || target.z < -100.f || target.z > 3000.f)
                return notify("Outro personagem fora do mapa");
            rememberSpot();
            return teleportTo(target, false, true);
        }

        if (PED::IS_PED_IN_ANY_VEHICLE(other, FALSE, FALSE, FALSE)) {
            TASK::TASK_LEAVE_ANY_VEHICLE(other, 0, 0);
            for (int i = 0; i < 20 && exists(other) && PED::IS_PED_IN_ANY_VEHICLE(other, FALSE, FALSE, FALSE); ++i)
                WAIT(50);
            if (!exists(other) || PED::IS_PED_IN_ANY_VEHICLE(other, FALSE, FALSE, FALSE))
                return notify(fmt("%s ainda está no veículo", name));
        }
        if (me() != playerPed || !exists(playerPed)) return notify("O personagem mudou. Tente de novo");
        const Vector3 target = offset(playerPed, 0.f, 2.5f, 0.f);
        if (!std::isfinite(target.x) || !std::isfinite(target.y) || !std::isfinite(target.z))
            return notify("O local do personagem ainda não está pronto");
        if (!wasLoaded) hide(other, false);
        teleport(other, target);
        ENTITY::SET_ENTITY_VISIBLE(other, TRUE);
        WAIT(250);
        if (!exists(other) || !(dist(coords(other), target) < 4.f))
            return notify(fmt("O jogo não conseguiu trazer %s", name));
        notify(fmt("%s está aqui perto", name));
    });
}

// The model's own whole looks (looks.hpp, Kerosene 0.10.0): Mandy's bikini and the rest.
// An NPC's looks: the last one you made, or the nearest; the look number is kept per ped.
int g_looksTarget;
std::vector<std::pair<Ped, int>> g_npcLook;
Ped nearestNpc(float r) {
    std::vector<Ped> peds;
    nearby(r, &peds, nullptr);
    const Vector3 c = coords(me());
    Ped best;
    float bd = r * r;
    for (const Ped& p : peds) {
        if (p == me() || PED::IS_PED_DEAD_OR_DYING(p, TRUE)) continue;
        const Vector3 q = coords(p);
        const float d = (q.x - c.x) * (q.x - c.x) + (q.y - c.y) * (q.y - c.y) + (q.z - c.z) * (q.z - c.z);
        if (d < bd) bd = d, best = p;
    }
    return best;
}
void npcLook(int dir) {
    Ped p;
    if (g_looksTarget == 0) {
        for (auto it = g_myPeds.rbegin(); it != g_myPeds.rend() && !p.valid(); ++it)
            if (exists(*it)) p = *it;
        if (!p.valid()) return notify("Crie um NPC primeiro");
    } else {
        p = nearestNpc(15.f);
        if (!p.valid()) return notify("Nenhum NPC por perto");
    }
    post("Trocando o visual do NPC", [p, dir] {
        if (!exists(p)) return notify("O NPC sumiu");
        const uint64_t key = modelOf(p);
        const int n = looks::count(p, key);
        if (n < 0) return notify("Visuais só funcionam no jogo 1.0.2.1");
        if (n <= 1) return notify("Esse NPC não tem outros visuais");
        auto it = std::find_if(g_npcLook.begin(), g_npcLook.end(), [&](const std::pair<Ped, int>& e) { return e.first == p; });
        if (it == g_npcLook.end()) g_npcLook.push_back({p, 0}), it = g_npcLook.end() - 1;
        const int i = ((it->second + dir) % n + n) % n;
        const std::string why = looks::wear(p, key, i);
        if (!why.empty()) return notify("Visual não trocado: " + why);
        it->second = i;
        notify(fmt("Visual %d de %d", i + 1, n));
    });
}
Ped g_outfitPed;
int g_outfitNum = -1;
Ped g_undressedPed;

void stopStripping() {
    g_undressedPed = Ped{};
    if (!S.stayUndressed) return;
    S.stayUndressed = false;
    saveConfig();
}

void wearOutfitNumber(int number, int direction, Ped target = Ped{}) {
    post("Trocando o visual", [number, direction, target] {
        const Ped p = me();
        if (!exists(p) || (target.valid() && target != p)) return notify("O personagem mudou. Tente de novo");
        const uint64_t key = modelOf(p);
        const int n = looks::count(p, key);
        if (n < 0) return notify("Visuais só funcionam no jogo 1.0.2.1");
        if (n == 0) return notify("Esse modelo não tem visuais próprios");
        int i = number;
        if (direction) {
            const bool same = g_outfitPed == p && g_outfitNum >= 0 && g_outfitNum < n;
            i = same ? (g_outfitNum + direction + n) % n : (direction > 0 ? 0 : n - 1);
        }
        if (i < 0 || i >= n) return notify("Visual indisponível para este personagem");
        const std::string why = looks::wear(p, key, i);
        if (!why.empty()) return notify("Visual não trocado: " + why);
        stopStripping();
        g_outfitPed = p;
        g_outfitNum = i;
        notify(fmt("Visual %d de %d", i + 1, n));
    });
}

// Another model of the same NPC (_00 -> _01), else a new ped of the same model: the game picks a fresh look.
void cycleOutfit(int dir) {
    const Model* m = outfitVariant(modelOf(me()), dir);
    if (m) return becomeModel(m->key, m->label);
    const uint64_t key = modelOf(me());
    if (!transformed()) return notify("Vire um NPC primeiro");
    post("Sorteando a roupa", [key] { notify(changeModelKeepingWeapons(key, true) ? "Roupa sorteada" : "O jogo não recriou o NPC"); });
}

// ---- clothes off (metaped.hpp, Kerosene) ----
// Only a known borrowed NPC may use the direct MetaPed path. An unidentified live
// story ped must never fall through to it when the persistence natives are absent.
bool borrowedNpc(const Ped& p) {
    if (me() != p || !exists(p) || p == basePed()) return false;
    const Model* model = findPed(modelOf(p));
    return model && strcmp(model->cat, "Protagonistas") != 0;
}

void stripMe() {
    const Ped p = me();
    if (wardrobe::playingStory()) {  // Jason / Lucia: through the wardrobe, so the body is rebuilt whole (no holes)
        const int male = wardrobe::activeStoryMale();
        stopStripping();
        post("Tirando a roupa", [male, p] {
            if (p != me() || !playerReady(p) || wardrobe::activeStoryMale() != male)
                return notify("O personagem mudou. Tente de novo");
            const wardrobe::JobTarget target(male);
            notify(wardrobe::takeAll());
        });
        return;
    }
    if (!borrowedNpc(p)) {
        stopStripping();
        logLine("LX F5: remocao de roupas bloqueada: personagem sem guarda-roupa confirmado");
        return notify("Guarda-roupa indisponível neste motor para o personagem atual");
    }
    if (!post("Tirando a roupa", [p] {
        if (!playerReady(p) || !borrowedNpc(p)) {
            stopStripping();
            return notify("O personagem mudou. Tente de novo");
        }
        std::vector<uint32_t> cats;
        if (!metaped::supported() || !metaped::read(p, &cats)) {
            stopStripping();
            return notify("Este modelo não tem roupas que dê para tirar");
        }
        bool bodyless = false;
        std::vector<uint32_t> req = metaped::plan(cats, false, S.forceStrip, &bodyless);
        if (req.empty()) return notify("Nada para tirar");
        if (!metaped::remove(p, req)) {
            stopStripping();
            return notify("O jogo recusou (desligado nesta sessão)");
        }
        if (S.stayUndressed) g_undressedPed = p;
        // The game rebuilds the look over the next frames; what comes back gets one more call.
        std::vector<uint32_t> now;
        for (int i = 0; i < 3; ++i) {
            WAIT(i == 0 ? 300 : 700);
            if (!playerReady(p) || !borrowedNpc(p) || !metaped::read(p, &now)) {
                stopStripping();
                return;
            }
            std::vector<uint32_t> back;
            for (uint32_t c : req)
                if (std::find(now.begin(), now.end(), c) != now.end()) back.push_back(c);
            if (back.empty()) break;
            if (!metaped::remove(p, back)) {
                stopStripping();
                return notify("O jogo recusou (desligado nesta sessão)");
            }
        }
        if (bodyless && !S.forceStrip)
            notify(fmt("%d acessórios tirados; este NPC não tem corpo sob a roupa (ligue \"Forçar\")", int(req.size())));
        else
            notify(fmt("%d peças tiradas", int(req.size())));
    })) stopStripping();
}

void dressMe() {
    stopStripping();
    if (wardrobe::playingStory()) {
        const int male = wardrobe::activeStoryMale();
        post("Vestindo", [male] {
            const wardrobe::JobTarget target(male);
            if (!wardrobe::reload()) return notify("Guarda-roupa indisponível");
            const std::string orig = wardrobe::iniGet(wardrobe::who() + "_original");
            notify(orig.empty() ? (metaped::dress(me()) ? "Roupa de volta" : "O jogo não vestiu de novo") : wardrobe::applyList(orig));
        });
        return;
    }
    const Ped p = me();
    if (!borrowedNpc(p)) return notify("Guarda-roupa indisponível neste motor para o personagem atual");
    post("Vestindo", [p] {
        if (!playerReady(p) || !borrowedNpc(p)) return notify("O personagem mudou. Tente de novo");
        if (metaped::dress(p)) return notify("Roupa de volta");
        if (!transformed()) return notify("O jogo não vestiu de novo");
        notify(changeModelKeepingWeapons(modelOf(p), true) ? "Roupa de volta" : "O jogo não vestiu de novo");
    });
}

void tickUndressed() {
    std::vector<uint32_t> cats;
    const Ped p = g_undressedPed;
    if (!playerReady(p) || !borrowedNpc(p) || !metaped::read(p, &cats)) return stopStripping();
    std::vector<uint32_t> req = metaped::plan(cats, false, S.forceStrip);
    if (!req.empty() && !metaped::remove(p, req)) stopStripping();
}

// ---- animations: the game's scenario sets (LeonidaTools, MIT: src/animations.cpp and its generated list) ----
struct AnimEntry { uint32_t hash; uint8_t group; const char* name; };
#include "data/animations.inc"
constexpr int kAnimCount = int(sizeof(kAnims) / sizeof(kAnims[0]));
const char* const kAnimGroupsPt[] = {"Em pé", "Sentado", "Encostado", "Deitado", "Dança", "Fumar e beber",
                                     "Celular e câmera", "Exercício", "Trabalho e tarefas", "Jason", "Lucia", "Amigos",
                                     "Ajoelhado e agachado", "Com medo", "Objetos", "Veículos", "Nadando", "Animais", "Outros"};
static_assert(sizeof(kAnimGroupsPt) / sizeof(kAnimGroupsPt[0]) == sizeof(kGroups) / sizeof(kGroups[0]), "anim groups");
int g_animTarget;  // 0 you, 1 nearest ped, 2 everyone nearby
bool g_animEnter = true;
uint32_t g_animLast;
std::string g_animLastName;
std::vector<std::pair<Ped, uint32_t>> g_menuScenarios;
uint64_t g_scenarioEpoch;
bool g_animationPending;

bool animPedReady(const Ped& ped, const Ped& self, bool allowVehicle = false) {
    return exists(ped) && PED::IS_PED_HUMAN(ped) && !PED::IS_PED_DEAD_OR_DYING(ped, TRUE) &&
           ((ped == self && allowVehicle) || !PED::IS_PED_IN_ANY_VEHICLE(ped, TRUE, FALSE, FALSE)) &&
           (ped == self || ownsEntity(ped) || !ENTITY::IS_ENTITY_A_MISSION_ENTITY(ped));
}

std::vector<Ped> animTargets(const Ped& self, int target) {
    if (target == 0) return {self};
    std::vector<Ped> around;
    nearby(25.f, &around, nullptr);
    const Vector3 center = coords(self);
    std::vector<std::pair<float, Ped>> ranked;
    ranked.reserve(around.size());
    for (const Ped& p : around) {
        if (p != self && animPedReady(p, self)) ranked.emplace_back(dist(coords(p), center), p);
    }
    const auto count = std::min(ranked.size(), target == 1 ? size_t{1} : size_t{32});
    std::partial_sort(ranked.begin(), ranked.begin() + count, ranked.end(),
        [](const auto& a, const auto& b) { return a.first < b.first; });
    std::vector<Ped> out;
    out.reserve(count);
    for (size_t i = 0; i < count; ++i) out.push_back(ranked[i].second);
    return out;
}

bool animationContext(const Ped& who, uint64_t epoch, bool stopping = false) {
    return playerReady(who, stopping) && saveLook::poll() == epoch;
}

void playAnim(uint32_t h, const std::string& name) {
    if (g_animationPending) return notify("Aguarde a animação anterior");
    const Ped who = me();
    const auto epoch = saveLook::poll();
    const bool vehicleScenario = std::any_of(std::begin(kAnims), std::end(kAnims),
        [h](const AnimEntry& entry) { return entry.hash == h && entry.group == 15; });
    g_animationPending = post("Iniciando animação", [who, epoch, h, name, target = g_animTarget,
                                                  enter = g_animEnter, vehicleScenario] {
        struct ResetPending { ~ResetPending() { g_animationPending = false; } } reset;
        if (!animationContext(who, epoch) || !vspawn::ownerReady() || !animationContext(who, epoch))
            return notify("Aguarde o controle do personagem para iniciar a animação");
        if (g_scenarioEpoch != epoch) {
            g_menuScenarios.clear();
            g_scenarioEpoch = epoch;
        }
        std::erase_if(g_menuScenarios, [](const auto& scenario) {
            return !exists(scenario.first) || !PED::IS_PED_USING_SCENARIO_HASH(scenario.first, scenario.second);
        });
        const auto targets = animTargets(who, target);
        if (targets.empty()) return notify("Nenhum NPC disponível por perto");

        std::vector<Ped> pending;
        size_t dispatched = 0;
        for (const Ped& ped : targets) {
            if (!animPedReady(ped, who, vehicleScenario)) continue;
            const auto current = std::find_if(g_menuScenarios.begin(), g_menuScenarios.end(),
                [&](const auto& entry) { return entry.first == ped; });
            if (current == g_menuScenarios.end() && g_menuScenarios.size() + pending.size() >= 64) continue;
            if ((ped == who || current != g_menuScenarios.end()) && !PED::IS_PED_IN_ANY_VEHICLE(ped, TRUE, FALSE, FALSE))
                TASK::CLEAR_PED_TASKS(ped, TRUE, FALSE);
            TASK::TASK_START_SCENARIO_IN_PLACE_HASH(ped, h, -1, enter ? TRUE : FALSE, 0, -1.0f, FALSE);
            pending.push_back(ped);
            if (++dispatched % 4 == 0) {
                WAIT(0);
                if (!animationContext(who, epoch) || !vspawn::ownerReady() || !animationContext(who, epoch)) break;
            }
        }
        size_t started = 0;
        const auto until = GetTickCount64() + 2400;
        while (!pending.empty() && GetTickCount64() < until && animationContext(who, epoch)) {
            WAIT(60);
            if (!animationContext(who, epoch)) break;
            std::erase_if(pending, [&](const Ped& ped) {
                if (!exists(ped)) return true;
                if (!PED::IS_PED_USING_SCENARIO_HASH(ped, h)) return false;
                std::erase_if(g_menuScenarios, [&](const auto& entry) { return entry.first == ped; });
                g_menuScenarios.emplace_back(ped, h);
                ++started;
                return true;
            });
        }
        logLine(fmt("LX animação: 0x%08X iniciada em %zu/%zu", h, started, targets.size()).c_str());
        if (!started) return notify("O jogo não iniciou a animação nesse alvo");
        g_animLast = h;
        g_animLastName = name;
        notify(started == targets.size() ? name : name + fmt(" (%zu de %zu)", started, targets.size()));
    });
}

void stopAnim() {
    const Ped who = me();
    const auto epoch = saveLook::poll();
    post("Parando animação", [who, epoch] {
        if (g_scenarioEpoch != epoch || g_menuScenarios.empty()) return notify("Nenhuma animação do F5 está ativa");
        const auto canStop = [&] { return animationContext(who, epoch, true); };
        if (!canStop() || !vspawn::ownerReady() || !canStop())
            return notify("Aguarde o controle do personagem para parar a animação");
        std::vector<std::pair<Ped, uint32_t>> pending;
        auto it = g_menuScenarios.begin();
        while (it != g_menuScenarios.end()) {
            const auto [ped, scenario] = *it;
            if (!exists(ped) || !PED::IS_PED_USING_SCENARIO_HASH(ped, scenario)) {
                it = g_menuScenarios.erase(it);
                continue;
            }
            if ((ped != who && CAM::IS_CINEMATIC_CAM_RENDERING()) || !animPedReady(ped, who)) { ++it; continue; }
            TASK::CLEAR_PED_TASKS(ped, TRUE, FALSE);
            pending.push_back(*it++);
            if (pending.size() % 4 == 0) {
                WAIT(0);
                if (!canStop() || !vspawn::ownerReady() || !canStop()) break;
            }
        }
        const auto requested = pending.size();
        const auto until = GetTickCount64() + 4500;
        while (!pending.empty() && GetTickCount64() < until) {
            WAIT(60);
            if (!canStop()) break;
            std::erase_if(pending, [](const auto& scenario) {
                const auto [ped, hash] = scenario;
                if (exists(ped) && PED::IS_PED_USING_SCENARIO_HASH(ped, hash)) return false;
                std::erase(g_menuScenarios, scenario);
                return true;
            });
        }
        logLine(fmt("LX animação: parada confirmada em %zu/%zu", requested - pending.size(), requested).c_str());
        if (requested == 0) notify("Nenhuma animação do F5 pôde ser parada");
        else if (!pending.empty()) notify("O jogo ainda não confirmou o fim de todas as animações");
        else notify("Animação encerrada");
    });
}

void bringCharacter(const Character& c) {
    Character cc = c;
    post(std::string("Trazendo ") + c.name, [cc] {
        Ped p = storyPed(cc.hash);
        if (!exists(p)) return notify(std::string(cc.name) + " não está disponível agora na história");
        if (p == me()) return notify(std::string("Você já é ") + cc.name);
        teleport(p, offset(me(), 0.f, 2.5f, 0.f));
        notify(std::string(cc.name) + " chegou");
    });
}

// ---- cash (wallet.hpp) ----
namespace storyWallet = shvi::lx_wallet;
constexpr auto kStoryCashBalance = shvi::sdk::EngineHash(storyWallet::kBalanceNative);
constexpr auto kStoryCashAdd = shvi::sdk::EngineHash(storyWallet::kAddNative);

bool expandedWalletAvailable() {
    return nativeExists(kStoryCashBalance) && nativeExists(kStoryCashAdd);
}

int g_cashIdx = 2, g_bankIdx = 1;
bool g_moneyPending;
const int64_t kCash[] = {1000, 5000, 10000, 20000, 100000, 1000000, storyWallet::kMaxCredit};
const int64_t kBank[] = {10000, 100000, 1000000, 10000000};

std::string dollars(int64_t v) {
    std::string d = std::to_string(v), o;
    for (size_t i = 0; i < d.size(); i++) {
        if (i && (d.size() - i) % 3 == 0) o += '.';
        o += d[i];
    }
    return "$" + o;
}

std::string moneyText(wallet::Bucket b) {
    static ULONGLONG next[2] = {};
    static std::string cache[2];
    int i = int(b);
    if (GetTickCount64() >= next[i]) {
        next[i] = GetTickCount64() + 500;
        int64_t v = 0;
        if (b == wallet::Bucket::Wallet && expandedWalletAvailable()) {
            v = vh::invoke<int64_t>(kStoryCashBalance);
            cache[i] = v >= 0 ? dollars(v) : std::string();
        } else if (b == wallet::Bucket::Wallet && wallet::cashOf(me(), &v) == wallet::Result::Ok) {
            cache[i] = dollars(v);
        } else {
            cache[i] = wallet::balance(b, &v) ? dollars(v) : std::string();
        }
    }
    return cache[i];
}

// The engine queues the inventory transaction on the story script. Check
// the balance before submitting another credit, even when filling the whole wallet.
void creditStoryWallet(Ped who, uint64_t epoch, bool fill, int64_t amount) {
    const auto before = vh::invoke<int64_t>(kStoryCashBalance);
    if (before < 0) return notify("A carteira do personagem ainda não está disponível");
    if (before >= storyWallet::kExpandedCapacity) return notify("A carteira já está cheia");

    const auto target = fill ? int64_t(storyWallet::kExpandedCapacity) :
        std::min(before + amount, int64_t(storyWallet::kExpandedCapacity));
    auto balance = before;
    const auto interrupted = [&](const char* message) {
        notify(std::string(message) + (balance > before ? " Saldo confirmado: " + dollars(balance) : ""));
    };
    while (balance < target) {
        const auto step = static_cast<int32_t>(std::min(target - balance, int64_t(storyWallet::kMaxCredit)));
        const auto queueUntil = GetTickCount64() + 8000;
        int32_t queued = storyWallet::kWaitForStory;
        while (queued == storyWallet::kWaitForStory && GetTickCount64() < queueUntil) {
            if (!playerReady(who) || saveLook::poll() != epoch) return interrupted("O personagem ou a partida mudou");
            queued = vh::invoke<int32_t>(kStoryCashAdd, step);
            // The core requests one tick on the story VM. Resume on that
            // tick, even if regular ticks have not run for 125 ms yet.
            if (queued == storyWallet::kWaitForStory) WAIT(0);
        }
        if (queued <= 0) {
            if (queued == storyWallet::kLimitUnavailable) return interrupted("O jogo não liberou a carteira ampliada");
            if (queued == storyWallet::kWaitForStory) {
                logLine("LX carteira: o contexto da história não chegou antes do limite");
                return interrupted("A carteira só aceita crédito com a história ativa");
            }
            return interrupted("O jogo não aceitou a adição na carteira");
        }

        const auto expected = balance + queued;
        const auto checkUntil = GetTickCount64() + 5000;
        do {
            WAIT(125);
            if (!playerReady(who) || saveLook::poll() != epoch) return interrupted("O personagem ou a partida mudou");
            const auto observed = vh::invoke<int64_t>(kStoryCashBalance);
            if (observed >= 0) balance = observed;
        } while (balance < expected && GetTickCount64() < checkUntil);
        if (balance < expected) return interrupted("O jogo ainda não confirmou o último crédito");
    }
    logLine(fmt("LX carteira confirmada: %lld -> %lld", static_cast<long long>(before),
                static_cast<long long>(balance)).c_str());
    notify("Carteira: " + dollars(before) + " → " + dollars(balance));
}

void applyMoney(wallet::Bucket b, bool absolute, int64_t v, Ped who, uint64_t epoch) {
    if (!playerReady(who) || saveLook::poll() != epoch)
        return notify("Aguarde o controle do personagem para mexer no dinheiro");
    if (b == wallet::Bucket::Wallet && expandedWalletAvailable()) {
        creditStoryWallet(who, epoch, absolute, v);
        return;
    }
    if (b == wallet::Bucket::Wallet && !absolute && v > wallet::kWalletCap)
        return notify("A carteira ampliada está indisponível neste motor");
    if (!vspawn::ownerReady() || !playerReady(who) || saveLook::poll() != epoch)
        return notify("Aguarde a história ficar ativa para mexer no dinheiro");
    // Adding to the wallet: the game pays the character you control (Kerosene 0.10.1), from $0 too.
    if (b == wallet::Bucket::Wallet && !absolute && wallet::creditSupported()) {
        int64_t before = 0, after = 0;
        const wallet::Result r = wallet::credit(who, v, &before, &after);
        if (r == wallet::Result::Ok) notify("Carteira: " + dollars(before) + " → " + dollars(after) + " (o HUD atualiza na próxima compra)");
        else if (r == wallet::Result::AtLimit) notify("A carteira já está no máximo (" + dollars(wallet::kWalletCap) + ")");
        else notify(std::string("Dinheiro: ") + wallet::text(r));
        return;
    }
    int64_t after = 0;
    wallet::Result r = wallet::apply(b, absolute, v, &after);
    if (r == wallet::Result::Ok) {
        logLine(fmt("LX %s: saldo confirmado %lld", b == wallet::Bucket::Wallet ? "carteira" : "BuckMe",
                    static_cast<long long>(after)).c_str());
        notify((b == wallet::Bucket::Wallet ? "Carteira: " : "BuckMe: ") + dollars(after) + " (o HUD atualiza na próxima compra)");
    } else notify(std::string("Dinheiro: ") + wallet::text(r));
}

void money(wallet::Bucket b, bool absolute, int64_t v) {
    if (g_moneyPending) return notify("Aguarde a movimentação de dinheiro em andamento");
    const Ped who = me();
    const auto epoch = saveLook::poll();
    g_moneyPending = post("Movimentando dinheiro", [b, absolute, v, who, epoch] {
        applyMoney(b, absolute, v, who, epoch);
        g_moneyPending = false;
    });
}

// ---- world ----
bool isOurs(const Entity& e) {
    if (e == me() || e == g_original) return true;
    for (const Ped& g : g_guards)
        if (g == e) return true;
    return false;
}

int clearArea(float r) {
    Vector3 c = coords(me());
    MISC::CLEAR_AREA(c, r, 0x0B5C0583);  // Kerosene: the flags gta6master passes (ambient population, projectiles)
    FIRE::STOP_FIRE_IN_RANGE(c, r);
    GRAPHICS::REMOVE_DECALS_IN_RANGE(c, r);
    std::vector<Ped> peds;
    std::vector<Vehicle> vehs;
    nearby(r, &peds, &vehs);
    Vehicle mine = vehicle(), last = PLAYER::GET_PLAYERS_LAST_VEHICLE();
    int n = 0;
    for (Vehicle& v : vehs) {
        if (v == mine || v == last) continue;
        bool keep = false;
        for (int s = -1; s < 8; ++s) keep |= isOurs(VEHICLE::GET_PED_IN_VEHICLE_SEAT(v, s));
        if (keep) continue;
        for (int s = -1; s < 8; ++s) {
            Ped occ = VEHICLE::GET_PED_IN_VEHICLE_SEAT(v, s);
            if (occ.valid() && exists(occ)) deleteEntity(occ);
        }
        n += deleteEntity(v);
    }
    for (Ped& p : peds)
        if (!isOurs(p)) n += deleteEntity(p);
    return n;
}

void forNearbyPeds(float r, const std::function<void(const Ped&)>& f) {
    std::vector<Ped> peds;
    nearby(r, &peds, nullptr);
    for (const Ped& p : peds)
        if (!isOurs(p) && !PED::IS_PED_DEAD_OR_DYING(p, TRUE)) f(p);
}


// How crazy the people around you act: 0 normal (untouched), 1 peaceful, 2 professional (disciplined, uses cover,
// only fights when provoked), 3 hostile (attacks you), 4 insane (attacks you, suicidal, perfect aim).
int g_npcMood = 0;
void applyMood(const Ped& p, int m) {
    if (m <= 0) return;
    PED::SET_PED_COMBAT_ATTRIBUTES(p, 17, m == 1);            // always flee
    PED::SET_PED_COMBAT_ATTRIBUTES(p, 46, m >= 3);            // always fight
    PED::SET_PED_COMBAT_ATTRIBUTES(p, 5, m >= 3);             // fights armed peds when unarmed
    PED::SET_PED_COMBAT_ATTRIBUTES(p, 0, m == 2 || m == 1);   // use cover
    PED::SET_PED_COMBAT_ATTRIBUTES(p, 2, m == 4);             // drive-bys
    PED::SET_PED_COMBAT_ABILITY(p, m == 1 ? 0 : m == 2 ? 2 : 2);
    PED::SET_PED_ACCURACY(p, m == 1 ? 5 : m == 2 ? 85 : m == 3 ? 55 : 100);
    PED::SET_PED_COMBAT_MOVEMENT(p, m == 1 ? 0 : m == 2 ? 1 : m == 3 ? 2 : 3);
    PED::SET_PED_COMBAT_RANGE(p, m == 4 ? 2 : 1);
    if (m == 1) TASK::TASK_WANDER_STANDARD(p, 10.f, 10);
    if (m >= 3) TASK::TASK_COMBAT_PED(p, me(), 0, 0, 0, 0);
}
void applyMoodNearby() {
    int n = 0;
    forNearbyPeds(60.f, [&n](const Ped& p) { applyMood(p, g_npcMood); ++n; });
    notify(fmt("Comportamento aplicado em %d NPCs", n));
}

void tickRiot() {
    std::vector<Ped> peds;
    nearby(80.f, &peds, nullptr);
    std::vector<Ped> alive;
    for (const Ped& p : peds)
        if (!isOurs(p) && !PED::IS_PED_DEAD_OR_DYING(p, TRUE)) alive.push_back(p);
    if (alive.size() > 30) alive.resize(30);
    if (alive.size() < 2) return;
    // New orders only every 7 s or for peds not ordered yet: re-tasking everyone each pass made them stutter.
    static std::vector<Ped> tasked;
    static ULONGLONG riotRound = 0;
    const ULONGLONG r = GetTickCount64() / 7000;
    if (r != riotRound) riotRound = r, tasked.clear();
    size_t shift = 1 + size_t(r) % (alive.size() - 1);
    for (size_t i = 0; i < alive.size(); ++i) {
        const Ped& p = alive[i];
        const Ped& target = alive[(i + shift) % alive.size()];
        if (std::find(tasked.begin(), tasked.end(), p) != tasked.end()) continue;
        tasked.push_back(p);
        if (target != p && !PED::IS_PED_IN_COMBAT(p, target)) {
            PED::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS(p, TRUE);
            TASK::TASK_COMBAT_PED(p, target, 0, 0, 0, 0);
        }
    }
}

// ---------------------------------------------------------------------------------------------------
// Held features: re-applied while on, because the game's scripts set them back
// ---------------------------------------------------------------------------------------------------
ULONGLONG g_lastSlow, g_lastRiot, g_lastAmmo, g_lastShot;

// Where the no-clip holds you. Kept here, not read back each frame: reading the game's position and writing it again
// adds its pivot offset every frame, so you drifted up and going down was cancelled (Kerosene noclip.cpp keeps it too).
Vector3 g_ncPos, g_ncLast;
bool g_ncHas;

void tickNoclip() {
    Entity e = mover();
    if (!exists(e)) return;  // between ped/vehicle changes or while the world streams in
    const Vector3 at = coords(e);
    if (!g_ncHas || dist(at, g_ncLast) > 3.f) g_ncPos = at, g_ncHas = true;  // first frame, or something else moved you
    ENTITY::FREEZE_ENTITY_POSITION(e, TRUE);
    ENTITY::SET_ENTITY_COLLISION(e, FALSE, FALSE, FALSE);
    // Nothing moves while you type in the menu (the search box took W/S/Space as movement before).
    if (g_typing) return;
    // Forward follows where the camera looks, pitch included; A/D strafe level (Kerosene noclip.cpp, worldsmith fly).
    float yaw, pitch;
    camYawPitch(&yaw, &pitch);
    const float f = (keyDown('W') ? 1.f : 0.f) - (keyDown('S') ? 1.f : 0.f);
    const float side = (keyDown('D') ? 1.f : 0.f) - (keyDown('A') ? 1.f : 0.f);
    const float u = (keyDown(VK_SPACE) || keyDown('E') ? 1.f : 0.f) - (keyDown(VK_CONTROL) || keyDown('Q') ? 1.f : 0.f);
    ENTITY::SET_ENTITY_HEADING(e, yaw);  // face where the camera looks (radians, as Kerosene's noclip)
    if (f == 0 && side == 0 && u == 0) return;
    const float speed = (keyDown(VK_SHIFT) ? 60.f : 15.f) * (keyDown(VK_MENU) ? 0.25f : 1.f) * MISC::GET_FRAME_TIME();
    const Vector3 fw = vec(-std::sin(yaw) * std::cos(pitch), std::cos(yaw) * std::cos(pitch), std::sin(pitch));
    const Vector3 rt = vec(std::cos(yaw), std::sin(yaw), 0.f);
    g_ncPos.x += (fw.x * f + rt.x * side) * speed;
    g_ncPos.y += (fw.y * f + rt.y * side) * speed;
    g_ncPos.z += (fw.z * f + u) * speed;
    teleport(e, g_ncPos);
    g_ncLast = coords(e);
}

void stopNoclip() {
    g_ncHas = false;
    Entity e = mover();
    if (!exists(e)) return;
    ENTITY::FREEZE_ENTITY_POSITION(e, FALSE);
    ENTITY::SET_ENTITY_COLLISION(e, TRUE, TRUE, FALSE);
}

bool g_jumpBoosted;
void tickSuperJump(Ped p) {
    bool jumping = PED::IS_PED_JUMPING(p);
    if (jumping && !g_jumpBoosted) launch(p, 8.f, 16.f);
    g_jumpBoosted = jumping;
}

// Traffic and pedestrians: the density natives only change what the game spawns next. Lowering one also takes away
// that share of the ambient cars or people around you at once; at x0 the area is kept empty of them (every 3 s).
// Raising above Normal fills the population at once. Never your cars, your NPCs, mission ones or anyone in a car of
// yours.
void thinAmbient(bool cars, float keep, float r) {
    std::vector<Ped> peds;
    std::vector<Vehicle> vehs;
    nearby(r, cars ? nullptr : &peds, cars ? &vehs : nullptr);
    const Vehicle mine = vehicle(), last = PLAYER::GET_PLAYERS_LAST_VEHICLE();
    int i = 0;
    const int every = keep <= 0.f ? 1 : std::max(1, int(std::round(1.f / std::max(0.01f, 1.f - keep))));
    if (cars) {
        for (Vehicle& v : vehs) {
            if (v == mine || v == last || ENTITY::IS_ENTITY_A_MISSION_ENTITY(v)) continue;
            bool skip = false;
            for (int st = -1; st < 8 && !skip; ++st) {
                const Ped occ = VEHICLE::GET_PED_IN_VEHICLE_SEAT(v, st);
                skip = occ.valid() && (occ == me() || isOurs(occ) || ENTITY::IS_ENTITY_A_MISSION_ENTITY(occ));
            }
            if (skip || (i++ % every) != 0) continue;
            for (int st = -1; st < 8; ++st) {
                const Ped occ = VEHICLE::GET_PED_IN_VEHICLE_SEAT(v, st);
                if (occ.valid() && exists(occ)) deleteEntity(occ);
            }
            deleteEntity(v);
        }
    } else {
        for (Ped& p : peds) {
            if (isOurs(p) || ENTITY::IS_ENTITY_A_MISSION_ENTITY(p) || PED::IS_PED_IN_ANY_VEHICLE(p, FALSE, FALSE, FALSE)) continue;
            if ((i++ % every) == 0) deleteEntity(p);
        }
    }
}
void tickDensity(ULONGLONG now) {
    static int lastTraffic = -1, lastPeds = -1;
    static ULONGLONG nextEmpty = 0;
    if (lastTraffic < 0) lastTraffic = S.traffic, lastPeds = S.peds;
    if (S.traffic != lastTraffic) {
        if (S.traffic < lastTraffic && S.traffic < 4) thinAmbient(true, kDensity[S.traffic] / kDensity[std::min(lastTraffic, 4)], 150.f);
        if (S.traffic > 4) VEHICLE::INSTANTLY_FILL_VEHICLE_POPULATION();
        lastTraffic = S.traffic;
    }
    if (S.peds != lastPeds) {
        if (S.peds < lastPeds && S.peds < 4) thinAmbient(false, kDensity[S.peds] / kDensity[std::min(lastPeds, 4)], 100.f);
        if (S.peds > 4) PED::INSTANTLY_FILL_PED_POPULATION();
        lastPeds = S.peds;
    }
    if ((S.traffic == 0 || S.peds == 0) && now >= nextEmpty) {
        nextEmpty = now + 3000;
        if (S.traffic == 0) thinAmbient(true, 0.f, 150.f);
        if (S.peds == 0) thinAmbient(false, 0.f, 100.f);
    }
}

// Focus (Kerosene 0.10.1; woxa99 PR #20, Gamen0ut PR #56): the meter behind slow motion while you aim is the player's
// special ability, slot 0. Topped up 4 times a second through the game's own natives; a character whose Focus is off
// (locked by the story) is left alone.
bool focusOn(const Ped& p) { return exists(p) && PLAYER::IS_SPECIAL_ABILITY_ENABLED(p, 0); }
bool refillFocus() {
    const Ped p = me();
    if (!focusOn(p)) return false;
    float was = PLAYER::VI_GET_PLAYER_SPECIAL_ABILITY_AMOUNT(p, 0);
    for (int i = 0; i < 12; ++i) {
        PLAYER::VI_CHARGE_SPECIAL_ABILITY(p, 0, 100.f, TRUE, FALSE);
        const float now = PLAYER::VI_GET_PLAYER_SPECIAL_ABILITY_AMOUNT(p, 0);
        if (now <= was + 0.01f) break;
        was = now;
    }
    return true;
}

// Reveal Map (Kerosene 0.10.1, Kyuhl PR #48): the game's one fog map is 0x36548962; points 25 m apart over the whole
// map, a few ms of calls a frame. Saved with the game and can't be undone (the game's reset fogs everything): two presses.
bool g_revealing;
ULONGLONG g_revealAsked;
void revealMap() {
    if (g_revealing) return notify("Já revelando o mapa");
    const ULONGLONG t = GetTickCount64();
    if (!g_revealAsked || t - g_revealAsked > 4000) {
        g_revealAsked = t;
        return notify("Aperte de novo para revelar o mapa inteiro (não dá para desfazer)");
    }
    g_revealAsked = 0;
    g_revealing = true;
    post("Revelando o mapa", [] {
        LARGE_INTEGER f, c;
        QueryPerformanceFrequency(&f);
        auto ms = [&] { QueryPerformanceCounter(&c); return double(c.QuadPart) * 1000.0 / double(f.QuadPart); };
        double sliceEnd = ms() + 4.0;
        int sent = 0;
        for (float y = -8700.f; y <= 9600.f; y += 25.f)
            for (float x = -10500.f; x <= 3800.f; x += 25.f) {
                HUD::SET_MINIMAP_FOW_REVEAL_COORDINATE(vec(x, y, 0.f), 0x36548962u);
                if ((++sent & 63) == 0 && ms() >= sliceEnd) {
                    WAIT(0);
                    sliceEnd = ms() + 4.0;
                }
            }
        MAP::_SET_MINIMAP_FOW_SHOULD_UPDATE(TRUE, 0x36548962u);
        g_revealing = false;
        notify("Mapa revelado: abra o mapa de pausa");
    });
}

// =====================================================================================================
// From other trainers (credits in CREDITS-AND-LICENSES.md): magic bullets (VIMenu's bullet shape), flying car
// (FlyingCars, MIT), aggressive traffic, anyone can die and skipping the fail screen (worldsmith by worldsmithh,
// GPL-3.0), doors (open-all-interiors, GPL-3.0), prone (worldsmith-prone-firing, GPL-3.0), auto-walk, breath and
// putting out fire (gta6master-vodka, MIT), screen filters and traffic without gravity (yasmani-menu, GPL-3.0).
// =====================================================================================================

// Magic bullets: on each shot, the ped nearest your crosshair (about 5 degrees, up to 150 m, through walls) takes
// a bullet of your weapon fired from just in front of it: SHOOT_SINGLE_BULLET_BETWEEN_COORDS(from, to, damage, 1,
// weapon, owner, 1, -1.0, 1), the scripts' own shape (VIMenu's triggerbot).
void magicBullet(const Ped& self) {
    const uint32_t w = currentWeapon(self);
    if (!w || w == joaat("weapon_unarmed")) return;
    const Vector3 cam = CAM::GET_GAMEPLAY_CAM_COORD();
    const Vector3 d = rotToDir(CAM::GET_GAMEPLAY_CAM_ROT(2));
    std::vector<Ped> peds;
    nearby(150.f, &peds, nullptr);
    Ped best;
    float bestCos = 0.996f;
    Vector3 at{};
    for (const Ped& p : peds) {
        if (isOurs(p) || PED::IS_PED_DEAD_OR_DYING(p, TRUE)) continue;
        Vector3 t = coords(p);
        t.z += 0.5f;  // the chest (a ped's position is its hips)
        const float dx = t.x - cam.x, dy = t.y - cam.y, dz = t.z - cam.z, l = std::sqrt(dx * dx + dy * dy + dz * dz);
        if (l < 1.f) continue;
        const float c = (dx * d.x + dy * d.y + dz * d.z) / l;
        if (c > bestCos) bestCos = c, best = p, at = t;
    }
    if (!best.valid()) return;
    const float dx = at.x - cam.x, dy = at.y - cam.y, dz = at.z - cam.z, l = std::sqrt(dx * dx + dy * dy + dz * dz);
    const Vector3 from = vec(at.x - dx / l * 0.8f, at.y - dy / l * 0.8f, at.z - dz / l * 0.8f);
    MISC::SHOOT_SINGLE_BULLET_BETWEEN_COORDS(from, at, 150, TRUE, w, self, TRUE, -1.0f, TRUE);
}

// Flying car (FlyingCars by iMex6K, MIT): the San Andreas cheat. Past 58 km/h with the nose up the car leaves the
// ground and flies where its nose points; W/S throttle and brake, A/D turn, Down/Up arrows (or the stick) nose
// up/down. On all four wheels for 0.6 s it drives again. Entity rotations are radians here (FlyingCars, 1.0.2.1).
struct {
    bool flying;
    float pitchVel, landT, drag = 0.008f;
} g_fly;
float flyKey(int vk) { return !g_open && !g_typing && keyDown(vk) ? 1.f : 0.f; }
float stronger(float a, float b) { return std::fabs(a) >= std::fabs(b) ? a : b; }
void tickFlyCar(const Vehicle& v) {
    if (!S.flyCar || !v.valid()) { g_fly.flying = false; return; }
    const float dt = std::clamp(MISC::GET_FRAME_TIME(), 0.001f, 0.1f);
    constexpr float kTakeoff = 16.f, kHover = 22.f, kMaxLiftG = 1.6f, kAoaLift = 2.f, kAccel = 11.f, kBrake = 16.f;
    constexpr float kGrip = 1.1f, kVane = 1.2f, kPitchRate = 1.1f, kPitchSmooth = 3.f, kMaxPitch = 1.1f, kYawRate = 1.4f;
    constexpr float kBank = 0.5f, kLandDelay = 0.6f, kG = 9.81f;
    const float steer = std::clamp(stronger(flyKey('D') - flyKey('A'), PAD::GET_CONTROL_NORMAL(0, joaat("INPUT_VEH_MOVE_LR"))), -1.f, 1.f);
    const float noseUp = stronger(std::max(flyKey(VK_NUMPAD5), flyKey(VK_DOWN)) - std::max(flyKey(VK_NUMPAD8), flyKey(VK_UP)),
                                  PAD::GET_CONTROL_NORMAL(0, joaat("INPUT_VEH_MOVE_UD")));
    const float throttle = std::max(flyKey('W'), PAD::GET_CONTROL_NORMAL(0, joaat("INPUT_VEH_ACCELERATE")));
    const float brake = std::max(flyKey('S'), PAD::GET_CONTROL_NORMAL(0, joaat("INPUT_VEH_BRAKE")));
    const float speedNow = ENTITY::GET_ENTITY_SPEED(v);
    if (!g_fly.flying) {
        const bool inAir = ENTITY::IS_ENTITY_IN_AIR(v) || ENTITY::GET_ENTITY_HEIGHT_ABOVE_GROUND(v, FALSE) > 2.5f;
        if (!(speedNow >= kTakeoff && noseUp > 0.3f) && !inAir) return;  // normal driving: the game is in charge
        g_fly.flying = true;
        g_fly.pitchVel = g_fly.landT = 0.f;
        const float vmax = VEHICLE::GET_VEHICLE_ESTIMATED_MAX_SPEED(v);
        g_fly.drag = vmax > 10.f && vmax < 200.f ? kAccel / ((vmax * 1.15f) * (vmax * 1.15f)) : 0.008f;
    }
    if (VEHICLE::IS_VEHICLE_ON_ALL_WHEELS(v) && noseUp <= 0.1f) {
        if ((g_fly.landT += dt) >= kLandDelay) { g_fly.flying = false; return; }
    } else {
        g_fly.landT = 0.f;
    }
    const Vector3 fv = ENTITY::GET_ENTITY_FORWARD_VECTOR(v);
    float pitch = std::asin(std::clamp(fv.z, -1.f, 1.f)), yaw = std::atan2(-fv.x, fv.y);
    float roll = ENTITY::GET_ENTITY_ROTATION(v, 2).y;
    Vector3 vel = vh::invoke<Vector3>(0x95BE623A0D24F67Eull, v, FALSE);  // GET_ENTITY_SPEED_VECTOR(entity, relative)
    const float speed = std::sqrt(vel.x * vel.x + vel.y * vel.y + vel.z * vel.z);
    const float pathPitch = speed > 1.f ? std::asin(std::clamp(vel.z / speed, -1.f, 1.f)) : pitch;
    g_fly.pitchVel += (noseUp * kPitchRate - g_fly.pitchVel) * std::min(1.f, kPitchSmooth * dt);
    pitch += g_fly.pitchVel * dt;
    pitch += (pathPitch - pitch) * std::min(1.f, kVane * (1.f - 0.75f * std::fabs(noseUp)) * dt);
    pitch = std::clamp(pitch, -kMaxPitch, kMaxPitch);
    float fx = -std::sin(yaw) * std::cos(pitch), fy = std::cos(yaw) * std::cos(pitch), fz = std::sin(pitch);
    const float fwdSpeed = vel.x * fx + vel.y * fy + vel.z * fz;
    yaw -= steer * kYawRate * std::clamp(fwdSpeed / kHover, 0.6f, 1.f) * dt;
    if (yaw > 3.14159265f) yaw -= 6.2831853f;
    if (yaw < -3.14159265f) yaw += 6.2831853f;
    roll += (steer * kBank - roll) * std::min(1.f, 3.f * dt);
    ENTITY::SET_ENTITY_ROTATION(v, vec(pitch, roll, yaw), 2, FALSE);
    ENTITY::SET_ENTITY_ANGULAR_VELOCITY(v, vec(0, 0, 0));
    fx = -std::sin(yaw) * std::cos(pitch), fy = std::cos(yaw) * std::cos(pitch), fz = std::sin(pitch);
    const float gr = std::min(1.f, kGrip * dt);
    vel.x += (fx * speed - vel.x) * gr, vel.y += (fy * speed - vel.y) * gr, vel.z += (fz * speed - vel.z) * gr;
    const float thrust = throttle * kAccel - brake * kBrake * (fwdSpeed > 0 ? 1.f : 0.f);
    vel.x += fx * thrust * dt, vel.y += fy * thrust * dt, vel.z += fz * thrust * dt;
    const float aoa = std::clamp(pitch - pathPitch, -0.5f, 0.5f);
    float lift = std::max(0.f, fwdSpeed) * std::max(0.f, fwdSpeed) * (kG / (kHover * kHover)) *
                 std::clamp(1.f + kAoaLift * aoa, 0.f, 2.f);
    lift = std::min(lift, kMaxLiftG * kG) * std::cos(roll);
    vel.z += lift * dt;
    const float k = 1.f - std::min(0.5f, g_fly.drag * speed * dt);
    ENTITY::SET_ENTITY_VELOCITY(v, vec(vel.x * k, vel.y * k, vel.z * k));
}

// Traffic (worldsmith world.rs, yasmani): drivers within 150 m made aggressive, or cars without gravity. Every 2 s;
// the ones touched go back to normal when the option goes off.
std::vector<Ped> g_aggroDrivers;
std::vector<Vehicle> g_floatCars;
void tickTraffic(ULONGLONG now) {
    static ULONGLONG next = 0;
    if (now < next) return;
    next = now + 2000;
    if (!S.aggroTraffic && !g_aggroDrivers.empty()) {
        for (const Ped& d : g_aggroDrivers)
            if (exists(d)) {
                PED::SET_DRIVER_AGGRESSIVENESS(d, 0.f);
                PED::SET_DRIVER_ABILITY(d, 0.5f);
                TASK::SET_DRIVE_TASK_CRUISE_SPEED(d, 20.f);
            }
        g_aggroDrivers.clear();
    }
    if (!S.trafficNoGravity && !g_floatCars.empty()) {
        for (const Vehicle& c : g_floatCars)
            if (exists(c)) VEHICLE::SET_VEHICLE_GRAVITY(c, TRUE);
        g_floatCars.clear();
    }
    if (!S.aggroTraffic && !S.trafficNoGravity) return;
    std::vector<Vehicle> cars;
    nearby(150.f, nullptr, &cars);
    const Vehicle mine = vehicle();
    for (const Vehicle& c : cars) {
        if (c == mine) continue;
        if (S.trafficNoGravity) {
            VEHICLE::SET_VEHICLE_GRAVITY(c, FALSE);
            if (std::find(g_floatCars.begin(), g_floatCars.end(), c) == g_floatCars.end() && g_floatCars.size() < 300)
                g_floatCars.push_back(c);
        }
        if (!S.aggroTraffic) continue;
        const Ped d = VEHICLE::GET_DRIVER_OF_VEHICLE(c);
        if (!d.valid() || isOurs(d)) continue;
        PED::SET_DRIVER_AGGRESSIVENESS(d, 1.f);
        PED::SET_DRIVER_ABILITY(d, 1.f);
        TASK::SET_DRIVE_TASK_CRUISE_SPEED(d, 40.f);
        if (std::find(g_aggroDrivers.begin(), g_aggroDrivers.end(), d) == g_aggroDrivers.end() && g_aggroDrivers.size() < 300)
            g_aggroDrivers.push_back(d);
    }
}

// Anyone can die (worldsmith world.rs): story characters within 60 m are made killable by their persistent
// character hash (_SET_PERSCHAR_CAN_BE_KILLED); protected again when the option goes off. Not Jason or Lucia.
std::vector<uint32_t> g_killable;
void setPerscharKillable(uint32_t h, bool on) { vh::invoke<void>(0x74F8B4CEE63F4C87ull, h, on ? TRUE : FALSE); }
void tickAnyoneDies(ULONGLONG now) {
    static ULONGLONG next = 0;
    if (now < next) return;
    next = now + 2000;
    if (!S.anyoneDies) {
        for (uint32_t h : g_killable) setPerscharKillable(h, false);
        g_killable.clear();
        return;
    }
    std::vector<Ped> peds;
    nearby(60.f, &peds, nullptr);
    for (const Ped& p : peds) {
        if (isOurs(p) || PED::IS_PED_DEAD_OR_DYING(p, TRUE) || !PED::IS_PED_HUMAN(p)) continue;
        const uint32_t h = storyCharOf(p);
        if (!h || h == 0x072B3FF4u || h == 0xD058819Fu) continue;  // Jason and Lucia stay as the story wants
        if (std::find(g_killable.begin(), g_killable.end(), h) != g_killable.end()) continue;
        setPerscharKillable(h, true);
        g_killable.push_back(h);
    }
}

// Doors (open-all-interiors by AvixWinner): objects near a point through an item set, each asked "object?" and
// "door?" before the door is read (reading a non-door crashes), then unlocked the game's ways in turn: the
// door-flags request, lock state 0, the "unlocked" access type; one that stays locked is held open.
uint64_t g_doorSet;
int unlockDoors(Vector3 c, float r) {
    if (!g_doorSet || !vh::invoke<BOOL>(0xAC10A3892CF89A2Eull, g_doorSet)) g_doorSet = vh::invoke<uint64_t>(0xCCDFF9A55E50E9F7ull, TRUE);
    if (!g_doorSet) return 0;
    vh::invoke<void>(0xF6411EB9DF5B40F1ull, g_doorSet);                    // _CLEAR_ITEMSET
    vh::invoke<int>(0xF9ACE1E1A64A83B4ull, c, r, g_doorSet, 3);             // _GET_ENTITIES_NEAR_POINT, objects
    const int n = std::min(vh::invoke<int>(0x539FE756AA0D1C8Aull, g_doorSet), 256);  // GET_ITEMSET_SIZE
    int opened = 0;
    for (int i = 0; i < n; ++i) {
        const uint64_t item = vh::invoke<uint64_t>(0xF05489EDD8A5D1D3ull, i, g_doorSet);  // GET_INDEXED_ITEM_IN_ITEMSET
        if (!item) continue;
        const Entity e = vh::invoke<Entity>(0x2B1050F111FB3F50ull, item);  // _GET_ENTITY_FROM_ITEM
        if (!e.valid() || !ENTITY::DOES_ENTITY_EXIST(e) || !ENTITY::IS_ENTITY_AN_OBJECT(e)) continue;
        if (!vh::invoke<BOOL>(0xB462B7D1CCF5FD3Eull, e)) continue;  // _IS_PROP_A_DOOR
        const uint64_t door = vh::invoke<uint64_t>(0x00D31BCE46639701ull, e);  // _GET_DOOR_FROM_ENTITY
        if (!door) continue;
        auto locked = [&] { return vh::invoke<BOOL>(0x3ADEA79DDF95AD81ull, door) != 0; };  // _IS_LOCKED_DOOR
        if (!locked()) continue;
        vh::invoke<void>(0x395269F19E3F424Eull, door, TRUE, 1, 0, 0);  // _REQUEST_SET_DOOR_FLAGS
        if (locked()) vh::invoke<void>(0x395269F19E3F424Eull, door, TRUE, 0, 1, 0);
        if (locked()) vh::invoke<void>(0x1DE879FD25AF2169ull, door, 0);              // _SET_DOOR_LOCK_STATE
        if (locked()) vh::invoke<void>(0x0D3F1ADC72DBF7CBull, door, 0xB2B8414Bu);    // _SET_DOOR_ACCESS_TYPE unlocked
        if (locked()) vh::invoke<void>(0xD86113579EC79365ull, door, 1.0f, FALSE, 1);  // _SET_DOOR_OPEN_RATIO: held open
        ++opened;
    }
    return opened;
}

// Prone and crouch (worldsmith-prone-firing): the stance call (0 standing, 1 crouching, 2 prone). From standing
// the game lies down its own way every time only from a crouch, so it is a crouch first and prone 0.6 s later.
ULONGLONG g_proneAt;
int stanceOf(const Ped& p) { return vh::invoke<int>(0xC70D608404473FE8ull, p); }
void setStance(const Ped& p, int s) { vh::invoke<void>(0xD1E1C64DF6DEA04Full, p, s, FALSE); }
bool canChangeStance(const Ped& p) {
    return PED::IS_PED_ON_FOOT(p) && !PED::IS_PED_SWIMMING(p) && !PED::IS_PED_DEAD_OR_DYING(p, TRUE) && !vehicle().valid();
}
void toggleProne() {
    const Ped p = me();
    if (!canChangeStance(p)) { notify("Agora não dá para deitar"); return; }
    if (stanceOf(p) == 2) { setStance(p, 0); g_proneAt = 0; return; }
    setStance(p, 1);
    g_proneAt = GetTickCount64() + 600;
}
void toggleCrouch() {
    const Ped p = me();
    if (!canChangeStance(p)) { notify("Agora não dá para agachar"); return; }
    g_proneAt = 0;
    setStance(p, stanceOf(p) == 1 ? 0 : 1);
}

// Skip the fail screen (worldsmith mission.rs): after you die or are arrested and the screen has faded out, the
// "menu option" input is pulsed (the fail screen's skip), for up to 30 s.
void tickSkipFail(const Ped& p, ULONGLONG now) {
    static ULONGLONG since = 0;
    static bool faded = false;
    if (since && now - since > 30000) since = 0, faded = false;
    if (!since) {
        if (PED::IS_PED_DEAD_OR_DYING(p, TRUE) || PLAYER::IS_PLAYER_BEING_ARRESTED(p, TRUE)) since = now, faded = false;
        return;
    }
    if (!faded && CAM::IS_SCREEN_FADED_OUT()) faded = true;
    if (!faded) return;
    const ULONGLONG t = (now - since) % 1000;
    if (t % 500 < 200) PAD::SET_CONTROL_VALUE_NEXT_FRAME(t < 500 ? 0 : 2, 0xFBD7B3E6u, 1.0f);  // INPUT_GAME_MENU_OPTION
}

// Screen filters (yasmani-menu): the game's timecycle modifiers, through the same slot the rain uses.
const char* const kFilters[] = {nullptr, "MISSION_Prolgue_intro19", "TC_MOD_Volume_Test", "MISSION_Prolgue_intro24",
                                "MISSION_Prolgue_intro18", "Game_MeditationEndFail_Dark", "Overlay_DroneDesat",
                                "EquipmentNightVision_Dark"};

void tickHeld() {
    tickTeleport();
    Ped p = me();
    if (!p.valid() || !exists(p)) return;  // loading screens and world changes: nothing to hold yet
    ULONGLONG now = GetTickCount64();
    transformTick(S.invisible);
    {
        static ULONGLONG lastRun = 0;
        const float dt = lastRun ? float(now - lastRun) / 1000.f : 0.f;
        lastRun = now;
        if (S.fastRun) runBoost(p, kRates[S.runRate], dt);
    }
    if (S.noRagdoll) {  // every frame and every cause (Kerosene 0.10.0, PR #16): explosions too
        if (p != g_ragdollHeld) {  // another ped now (an NPC, the story character back): the one left can fall again
            if (g_ragdollHeld.valid() && exists(g_ragdollHeld)) ragdollLetGo(g_ragdollHeld);
            g_ragdollHeld = p;
        }
        PED::SET_PED_CAN_RAGDOLL(p, FALSE);
        PED::SET_PED_CAN_RAGDOLL_FROM_PLAYER_IMPACT(p, FALSE);
        PED::SET_RAGDOLL_BLOCKING_FLAGS(p, 0x3EFFF);
    }
    if (S.noclip) tickNoclip();
    if (S.traffic != 4) {
        VEHICLE::SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME(kDensity[S.traffic]);
        VEHICLE::SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME(kDensity[S.traffic]);
        VEHICLE::SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME(kDensity[S.traffic]);
    }
    if (S.peds != 4) {
        PED::SET_PED_DENSITY_MULTIPLIER_THIS_FRAME(kDensity[S.peds]);
        PED::SET_SCENARIO_PED_DENSITY_MULTIPLIER_THIS_FRAME(kDensity[S.peds]);
        PED::_SET_AMBIENT_PED_DENSITY_MULTIPLIER_THIS_FRAME(kDensity[S.peds]);
    }
    tickProtectedHits(g_myPeds);
    tickProtectedHits(g_guards);
    tickDensity(now);
    tickNoKey(now);
    {
        static ULONGLONG nextFocus = 0;
        if (S.focus && now >= nextFocus) {
            nextFocus = now + 250;
            if (focusOn(p)) PLAYER::VI_CHARGE_SPECIAL_ABILITY(p, 0, 100.f, TRUE, FALSE);
        }
    }
    tickFuel(now);
    if (S.timeScale) MISC::SET_TIME_SCALE(kScales[S.timeScale]);
    if (S.neverWanted) {
        PLAYER::CLEAR_PLAYER_WANTED_LEVEL(p);
        PLAYER::_SET_DISABLE_PLAYER_WANTED_LEVEL(p, TRUE);
    }
    if (S.fleePeds) PLAYER::SET_ALL_RANDOM_PEDS_FLEE_THIS_FRAME(p);
    if (S.superJump) tickSuperJump(p);
    learnRotationUnits();
    if ((S.impact || S.oneShot || S.magicBullets) && now - g_lastShot > 120 && PED::IS_PED_SHOOTING(p)) {
        g_lastShot = now;
        if (S.impact || S.oneShot) onShot();
        if (S.magicBullets) magicBullet(p);
    }
    if (S.flyCar) tickFlyCar(vehicle());
    tickTraffic(now);
    tickAnyoneDies(now);
    if (S.skipFail) tickSkipFail(p, now);
    if (g_proneAt && now >= g_proneAt) {
        g_proneAt = 0;
        if (canChangeStance(p)) setStance(p, 2);
    }
    {
        static ULONGLONG nextWalk = 0, nextDoors = 0;
        if (S.autoWalk && now >= nextWalk && !vehicle().valid()) {
            nextWalk = now + 750;
            PLAYER::SIMULATE_PLAYER_INPUT_GAIT(player(), 1.0f, 1000, 0.f, FALSE, FALSE);
        }
        if (S.autoDoors && now >= nextDoors) {
            nextDoors = now + 1000;
            unlockDoors(coords(p), 4.f);
        }
    }
    tickTuning();
    tickDrive(now);
    fov::set(S.fovOn && fov::available(), kFovPcts[S.fovPct]);
    if (S.riot && now - g_lastRiot > 1500) {
        g_lastRiot = now;
        tickRiot();
    }
    if (S.infAmmo && now - g_lastAmmo > 1000) {
        g_lastAmmo = now;
        uint32_t w = currentWeapon(p);
        if (w && w != joaat("weapon_unarmed")) fillAmmo(p, w);
    }

    if (now - g_lastSlow < 500) return;
    g_lastSlow = now;
    if (S.god) {
        ENTITY::SET_ENTITY_INVINCIBLE(p, TRUE);
        ENTITY::SET_ENTITY_CAN_BE_DAMAGED(p, FALSE);
        ENTITY::SET_ENTITY_PROOFS(p, 1 | 2 | 4, FALSE);  // bullet, fire, explosion (worldsmith toggles.rs)
        FIRE::STOP_ENTITY_FIRE(p, FALSE, TRUE);
    }
    if (S.breath) PED::SET_PED_MAX_TIME_UNDERWATER(p, 100000.f);
    if (S.neverWanted) PLAYER::SET_MAX_WANTED_LEVEL(0);
    if (S.policeIgnore) PLAYER::SET_POLICE_IGNORE_PLAYER(p, TRUE);
    if (S.everyoneIgnore) PLAYER::SET_EVERYONE_IGNORE_PLAYER(p, TRUE);
    if (S.noRagdoll) PED::SET_PED_CAN_RAGDOLL(p, FALSE);
    if (S.invisible) ENTITY::SET_ENTITY_VISIBLE(p, FALSE);
    if (S.stamina) PED::_RESTORE_PED_STAMINA(p, 100.f);
    if (S.freeze) ENTITY::FREEZE_ENTITY_POSITION(p, TRUE);
    if (S.noReload) WEAPON::SET_PED_INFINITE_AMMO_CLIP(p, TRUE);
    if (S.seatbelt) PED::SET_PED_CAN_BE_KNOCKED_OFF_VEHICLE(p, 1);
    if (S.stayUndressed && g_jobs.empty() && g_busy.empty()) tickUndressed();
    if (S.noPedGravity) PED::SET_PED_GRAVITY(p, FALSE);
    if (S.keepWeapons) WEAPON::SET_PED_DROPS_WEAPONS_WHEN_DEAD(p, 0, FALSE);
    if (S.fastRegen) {
        PLAYER::SET_PLAYER_HEALTH_RECHARGE_MULTIPLIER(player(), 10.f);
        // The game's own recharge stops at half health, so we top it up ourselves: 4% every half second (full in ~12 s).
        const int hp = ENTITY::GET_ENTITY_HEALTH(p), mx = ENTITY::GET_ENTITY_MAX_HEALTH(p, FALSE);
        if (hp > 0 && hp < mx && !ENTITY::IS_ENTITY_DEAD(p))
            ENTITY::SET_ENTITY_HEALTH(p, std::min(mx, hp + std::max(2, mx / 25)), Entity{}, FALSE, FALSE);
    }
    if (S.blackout) GRAPHICS::_DISABLE_FAR_ARTIFICIAL_LIGHTS(TRUE);
    Vehicle v = vehicle();
    if (v.valid()) {
        if (S.vehGod) {
            ENTITY::SET_ENTITY_INVINCIBLE(v, TRUE);
            VEHICLE::SET_VEHICLE_CAN_BE_VISIBLY_DAMAGED(v, FALSE);
            VEHICLE::SET_VEHICLE_TYRES_CAN_BURST(v, FALSE);
        }
        if (S.vehAutoRepair && (VEHICLE::GET_VEHICLE_ENGINE_HEALTH(v) < 999.f || VEHICLE::GET_VEHICLE_BODY_HEALTH(v) < 999.f))
            repairVehicle(true);  // only when damaged: fixing every half second made the car hitch
        if (S.vehInvisible) ENTITY::SET_ENTITY_VISIBLE(v, FALSE);
        if (S.bulletTyres) VEHICLE::SET_VEHICLE_TYRES_CAN_BURST(v, FALSE);
        if (S.vehNoGravity) VEHICLE::SET_VEHICLE_GRAVITY(v, FALSE);
        if (S.autoFlip && ENTITY::IS_ENTITY_UPSIDEDOWN(v)) VEHICLE::SET_VEHICLE_ON_GROUND_PROPERLY(v, TRUE, 0, FALSE);
    }
    if (S.clockSync) {
        SYSTEMTIME t;
        GetLocalTime(&t);
        CLOCK::SET_CLOCK_TIME(t.wHour, t.wMinute, t.wSecond, FALSE);
    }
    if (S.holdWeather && g_weatherHash && MISC::GET_NEXT_WEATHER_TYPE_HASH_NAME() != g_weatherHash)
        forceWeather(g_weatherHash);
    if (g_tcHash && GRAPHICS::GET_TIMECYCLE_MODIFIER_INDEX() != g_tcIndex) {
        vh::invoke<void>(0x0B7E27F3006D85F6ull, g_tcHash, 0.5f);  // a weather change dropped our modifier
        g_tcIndex = GRAPHICS::GET_TIMECYCLE_MODIFIER_INDEX();
    }
    if (S.wind) MISC::SET_WIND_SPEED(kWind[S.wind]);
    if (S.noCops) PED::SET_CREATE_RANDOM_COPS(FALSE);
    if (S.noTrains) VEHICLE::SET_RANDOM_TRAINS(FALSE);
    if (S.noBoats) VEHICLE::SET_RANDOM_BOATS(FALSE);
    for (const Ped& m : g_myPeds)
        if (exists(m) && !PED::IS_PED_DEAD_OR_DYING(m, TRUE)) unprotect(m), disarm(m);
    if (S.keepClear) {
        static ULONGLONG nextClear = 0;
        if (now > nextClear) nextClear = now + 3000, clearArea(60.f);
    }
    g_guards.erase(std::remove_if(g_guards.begin(), g_guards.end(),
                                  [](const Ped& g) { return !exists(g) || PED::IS_PED_DEAD_OR_DYING(g, TRUE); }),
                   g_guards.end());
}

// ---------------------------------------------------------------------------------------------------
// Menu model
// ---------------------------------------------------------------------------------------------------
enum Kind { SECTION, TOGGLE, CHOICE, ACTION, LINK, INPUT };

struct Page;
struct Row {
    Kind kind;
    std::string label;
    bool* flag = nullptr;
    std::function<void(bool)> onToggle;
    int* value = nullptr;
    std::vector<std::string> options;
    std::function<void(int)> onChoice;  // when the value changes
    std::function<void()> act;          // Enter: an action, or "apply" on a choice
    std::function<Page()> open;         // LINK: the page it opens
    std::function<std::string()> note;  // text on the right (ACTION, LINK)
    std::string btn;                    // ACTION button text
    std::string* text = nullptr;        // INPUT
    bool persist = true;
    std::string favKey;  // a copy on the Favoritos page: "page/label" of the original
    int def = 0;  // value at start (profiles: "back to defaults")
    float anim = 0;
};

struct Page {
    std::string group;
    std::string name;
    std::vector<Row> rows;
    int cursor = -1;
    int first = 0;
    float scroll = 0;
    bool follow = true;  // the list follows the cursor (keys) or stays where the wheel put it
    bool persist = true;
};

std::vector<Page> g_pages;
std::vector<Page> g_stack;  // sub-pages opened from the current page
int g_page;
bool g_inRows;

Page& view() { return g_stack.empty() ? g_pages[g_page] : g_stack.back(); }

Row section(std::string l) { return Row{SECTION, std::move(l)}; }
Row action(std::string l, std::function<void()> f, std::string btn = "Executar") {
    Row r{ACTION, std::move(l)};
    r.act = std::move(f);
    r.btn = std::move(btn);
    return r;
}
Row toggle(std::string l, bool* b, std::function<void(bool)> f = nullptr) {
    Row r{TOGGLE, std::move(l)};
    r.flag = b;
    r.onToggle = std::move(f);
    return r;
}
Row choice(std::string l, int* v, std::vector<std::string> o, std::function<void(int)> change = nullptr,
           std::function<void()> apply = nullptr) {
    Row r{CHOICE, std::move(l)};
    r.value = v;
    r.options = std::move(o);
    r.onChoice = std::move(change);
    r.act = std::move(apply);
    return r;
}
Row link(std::string l, std::function<Page()> open, std::function<std::string()> note = nullptr) {
    Row r{LINK, std::move(l)};
    r.open = std::move(open);
    r.note = std::move(note);
    return r;
}
Row withNote(Row r, std::function<std::string()> note) {
    r.note = std::move(note);
    return r;
}
Row noSave(Row r) {
    r.persist = false;
    return r;
}
Row input(std::string l, std::string* text) {
    Row r{INPUT, std::move(l)};
    r.text = text;
    r.persist = false;
    return r;
}

template <size_t N>
std::vector<std::string> floats(const float (&a)[N], const char* f) {
    std::vector<std::string> o;
    for (float v : a) o.push_back(fmt(f, v));
    return o;
}

// A long list: as is up to 80 entries. Longer ones open by named group (when the items carry one; groups of
// fewer than 3 go together under "Outros"), else by initial letter ("A – C", about 40 a page).
struct Item {
    std::string label;
    std::function<void()> fn;
    std::string group;
};

void addList(Page& p, std::vector<Item> items, const std::string& btn);

static Page listPage(const std::string& title, std::vector<Item> items, const std::string& btn) {
    Page sub{"", title};
    for (auto& it : items) it.group.clear();
    addList(sub, std::move(items), btn);
    return sub;
}

static char initial(const std::string& s) {
    for (char c : s) {
        if (c >= 'a' && c <= 'z') return char(c - 32);
        if ((c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9')) return c;
    }
    return '#';
}

void addList(Page& p, std::vector<Item> items, const std::string& btn) {
    if (items.empty()) {
        p.rows.push_back(section("Nada aqui (ou o jogo ainda está verificando os modelos)"));
        return;
    }
    auto count = [](size_t n) { return [n] { return std::to_string(n); }; };
    bool grouped = false;
    for (auto& it : items) grouped |= !it.group.empty();
    if (grouped && items.size() > 25) {
        std::map<std::string, std::vector<Item>> groups;
        for (auto& it : items) groups[it.group.empty() ? "Outros" : it.group].push_back(it);
        std::vector<Item> rest;
        for (auto g = groups.begin(); g != groups.end();) {
            if (g->first == "Outros" || g->second.size() < 3) {
                rest.insert(rest.end(), g->second.begin(), g->second.end());
                g = groups.erase(g);
            } else ++g;
        }
        if (groups.size() >= 2) {
            for (auto& [name, list] : groups)
                p.rows.push_back(link(name, [name, list, btn] { return listPage(name, list, btn); }, count(list.size())));
            if (!rest.empty())
                p.rows.push_back(link("Outros", [rest, btn] { return listPage("Outros", rest, btn); }, count(rest.size())));
            return;
        }
    }
    if (items.size() <= 80) {
        for (auto& it : items) p.rows.push_back(action(it.label, it.fn, btn));
        return;
    }
    std::stable_sort(items.begin(), items.end(), [](const Item& a, const Item& b) { return norm(a.label) < norm(b.label); });
    size_t i = 0;
    while (i < items.size()) {
        size_t end = i;
        char first = initial(items[i].label), last = first;
        while (end < items.size()) {  // take whole letters while the page stays near 40
            char c = initial(items[end].label);
            size_t stop = end;
            while (stop < items.size() && initial(items[stop].label) == c) ++stop;
            if (end > i && stop - i > 45) break;
            last = c;
            end = stop;
        }
        std::vector<Item> part(items.begin() + i, items.begin() + end);
        std::string label = first == last ? std::string(1, first) : std::string(1, first) + " – " + std::string(1, last);
        p.rows.push_back(link(label, [label, part, btn] { return listPage(label, part, btn); }, count(part.size())));
        i = end;
    }
}

// ---- model pages ----
enum ModelUse { USE_SPAWN_VEHICLE, USE_SPAWN_PED, USE_BECOME, USE_GUARD };

std::vector<Item> modelItems(bool peds, const std::string& cat, const std::string& filter, ModelUse use) {
    std::vector<Item> items;
    const Model* list = peds ? kPeds : kVehicles;
    const int8_t* state = peds ? g_pedState : g_vehState;
    int n = peds ? kPedCount : kVehicleCount;
    std::string f = norm(filter);
    for (int i = 0; i < n; ++i) {
        const Model& m = list[i];
        if (state[i] < 0) continue;
        if (!cat.empty() && cat != m.cat) continue;
        if (!f.empty() && norm(m.label).find(f) == std::string::npos && norm(T(m.label)).find(f) == std::string::npos &&
            norm(m.name).find(f) == std::string::npos) continue;
        uint64_t key = m.key;
        uint32_t preset = m.preset;
        std::string label = m.label;
        std::function<void()> fn;
        switch (use) {
            case USE_SPAWN_VEHICLE: fn = [key, label, preset] { spawnVehicleModel(key, label, preset); }; break;
            case USE_SPAWN_PED: fn = [key, label] { spawnPedModel(key, label, false); }; break;
            case USE_GUARD: fn = [key, label] { spawnPedModel(key, label, true); }; break;
            case USE_BECOME: fn = [key, label] { becomeModel(key, label); }; break;
        }
        items.push_back({label, fn, m.group});
    }
    return items;
}

const char* useButton(ModelUse u) {
    switch (u) {
        case USE_BECOME: return "Virar";
        case USE_GUARD: return "Contratar";
        default: return "Criar";
    }
}

// The search being typed: its text, and the list it rebuilds.
struct Search {
    std::string text;
    bool peds;
    ModelUse use;
    bool menu = false;  // searching the menu's options, not models
    int scope = 0;      // 1: only the story models (Visual), 2: the story characters to bring (NPCs)
};
Search g_search;
std::mutex g_typeLock;
std::string g_typed;  // characters from the keyboard handler, taken by the script


Page searchPage(bool peds, ModelUse use, int scope = 0) {
    if (g_search.menu || g_search.peds != peds || g_search.use != use || g_search.scope != scope)
        g_search = {"", peds, use, false, scope};
    Page p{"", "Buscar"};
    p.persist = false;
    p.rows.push_back(input("Nome", &g_search.text));
    if (g_search.text.empty()) {
        p.rows.push_back(section("Clique no campo (ou Enter) e digite parte do nome"));
    } else if (scope == 2) {
        const std::string q = lower(g_search.text);
        int n = 0;
        for (const Character& c : kCharacters)
            if (lower(c.name).find(q) != std::string::npos) p.rows.push_back(action(c.name, [c] { bringCharacter(c); }, "Trazer")), n++;
        if (!n) p.rows.push_back(section("Nada encontrado"));
    } else if (scope == 1) {
        std::vector<Item> items = modelItems(true, "Protagonistas", g_search.text, use);
        std::vector<Item> more = modelItems(true, "Personagens da história", g_search.text, use);
        items.insert(items.end(), more.begin(), more.end());
        addList(p, std::move(items), useButton(use));
    } else {
        addList(p, modelItems(peds, "", g_search.text, use), useButton(use));
    }
    return p;
}

Page categoriesPage(bool peds, ModelUse use, std::string name) {
    Page p{"", std::move(name)};
    p.rows.push_back(link("Buscar pelo nome", [peds, use] { return searchPage(peds, use); }));
    std::vector<std::string> cats;
    const Model* list = peds ? kPeds : kVehicles;
    int n = peds ? kPedCount : kVehicleCount;
    for (int i = 0; i < n; ++i)
        if (std::find(cats.begin(), cats.end(), list[i].cat) == cats.end()) cats.push_back(list[i].cat);
    p.rows.push_back(section("Categorias"));
    for (const std::string& c : cats) {
        p.rows.push_back(link(c, [peds, use, c] {
            Page sub{"", c};
            addList(sub, modelItems(peds, c, "", use), useButton(use));
            return sub;
        }, [peds, c] {
            const Model* l = peds ? kPeds : kVehicles;
            const int8_t* st = peds ? g_pedState : g_vehState;
            int m = peds ? kPedCount : kVehicleCount, k = 0;
            for (int i = 0; i < m; ++i) k += l[i].cat == c && st[i] >= 0;
            return std::to_string(k);
        }));
    }
    return p;
}

Page weaponsPage() {
    validateWeapons();
    Page p{"", "Pegar armas"};
    if (g_weapons.empty()) {
        p.rows.push_back(section("O jogo ainda não carregou as armas"));
        return p;
    }
    for (int g = 0; g < kWeaponGroupCount; ++g) {
        int count = 0;
        for (const Weapon& w : g_weapons) count += w.group == g;
        if (!count) continue;
        p.rows.push_back(link(weaponGroupName(g), [g] {
            Page sub{"", weaponGroupName(g)};
            sub.rows.push_back(action("Todas desta categoria", [g] { giveGroup(g); }, "Pegar"));
            sub.rows.push_back(section("Armas"));
            for (const Weapon& w : g_weapons) {
                if (w.group != g) continue;
                uint32_t h = w.hash;
                std::string name = w.name;
                sub.rows.push_back(action(name, [h, name] { giveAndNotify(h, name); }, "Pegar"));
            }
            return sub;
        }, [count] { return std::to_string(count); }));
    }
    return p;
}

struct LocationDef {
    const char* region;
    const char* district;
    const char* name;
    float x, y, z;
};
#include "data/locations.inc"
constexpr int kLocationCount = int(sizeof(kLocations) / sizeof(kLocations[0]));

Page locationsPage() {
    Page p{"", "Locais"};
    std::vector<std::string> regions;
    for (const LocationDef& l : kLocations)
        if (std::find(regions.begin(), regions.end(), l.region) == regions.end()) regions.push_back(l.region);
    p.rows.push_back(section("Posições da comunidade (gtadb.org): aproximadas"));
    for (const std::string& r : regions) {
        int count = 0;
        for (const LocationDef& l : kLocations) count += r == l.region;
        p.rows.push_back(link(r, [r] {
            Page sub{"", r};
            std::vector<std::string> districts;
            for (const LocationDef& l : kLocations)
                if (r == l.region && std::find(districts.begin(), districts.end(), l.district) == districts.end())
                    districts.push_back(l.district);
            for (const std::string& d : districts) {
                int n = 0;
                for (const LocationDef& l : kLocations) n += r == l.region && d == l.district;
                sub.rows.push_back(link(d, [r, d] {
                    Page pl{"", d};
                    std::vector<Item> items;
                    for (const LocationDef& l : kLocations) {
                        if (r != l.region || d != l.district) continue;
                        Vector3 at = vec(l.x, l.y, l.z);
                        bool ground = l.z == 0.f;
                        items.push_back({l.name, [at, ground] { teleportTo(at, ground); }});
                    }
                    addList(pl, items, "Ir");
                    return pl;
                }, [n] { return std::to_string(n); }));
            }
            return sub;
        }, [count] { return std::to_string(count); }));
    }
    return p;
}

// ---- Garage (Cookie Trainer 1.0.2, MIT): your saved cars, in garagem.ini next to menu.ini ----
// name|0xMODEL|0xPRESET|power|top speed. Spawning one goes through the normal spawn (no trackers, previous car's spot)
// and puts back its factory preset and the performance it was saved with.
struct GarageCar {
    std::string name;
    uint64_t key = 0;
    uint32_t preset = 0;
    int power = 0, top = 0;
};
std::vector<GarageCar> g_garage;
std::string g_garageName;
std::function<void()> g_afterUi;  // run by the UI loop after the input (a page can't replace itself from its own row)
bool g_garageLoaded;

std::wstring garageFile() { return gfx::g_dir + L"\\garagem.ini"; }
std::string cleanName(std::string n) {
    for (char& c : n) if (c == '|' || c == '\r' || c == '\n') c = ' ';
    while (!n.empty() && n.back() == ' ') n.pop_back();
    while (!n.empty() && n.front() == ' ') n.erase(0, 1);
    return n.substr(0, 40);
}
void garageLoad() {
    g_garageLoaded = true;
    g_garage.clear();
    FILE* f = nullptr;
    if (_wfopen_s(&f, garageFile().c_str(), L"rb") || !f) return;
    char line[512];
    while (fgets(line, sizeof line, f)) {
        std::string l(line);
        while (!l.empty() && (l.back() == '\n' || l.back() == '\r')) l.pop_back();
        if (l.empty() || l[0] == '#') continue;
        std::vector<std::string> p;
        size_t a = 0;
        for (size_t b; (b = l.find('|', a)) != std::string::npos; a = b + 1) p.push_back(l.substr(a, b - a));
        p.push_back(l.substr(a));
        if (p.size() < 2) continue;
        GarageCar c;
        c.name = cleanName(p[0]);
        c.key = strtoull(p[1].c_str(), nullptr, 16);
        if (p.size() > 2) c.preset = uint32_t(strtoul(p[2].c_str(), nullptr, 16));
        if (p.size() > 3) c.power = atoi(p[3].c_str());
        if (p.size() > 4) c.top = atoi(p[4].c_str());
        if (c.key) g_garage.push_back(c);
    }
    fclose(f);
}
void garageSave() {
    FILE* f = nullptr;
    if (_wfopen_s(&f, garageFile().c_str(), L"wb") || !f) return notify("Não deu para gravar garagem.ini");
    fputs("# LIF: garagem (nome|modelo|visual|potência|velocidade)\n", f);
    for (const GarageCar& c : g_garage)
        fprintf(f, "%s|0x%016llX|0x%08X|%d|%d\n", c.name.c_str(), (unsigned long long)c.key, c.preset, c.power, c.top);
    fclose(f);
}
std::string carModelName(uint64_t key) {
    const Model* m = findVehicle(key);
    return m ? std::string(m->label) : fmt("0x%016llX", (unsigned long long)key);
}
bool garageFill(GarageCar& c, const Vehicle& v) {
    c.key = modelOf(v);
    if (!c.key) return false;
    c.preset = presetOfCar(v);
    c.power = S.power;
    c.top = S.topSpeed;
    return true;
}
void garageSpawn(const GarageCar& c) {
    S.power = std::min(c.power, int(sizeof(kPower) / sizeof(kPower[0])) - 1);
    S.topSpeed = std::min(c.top, 4);
    spawnVehicleModel(c.key, c.name, c.preset);
}

Page garagePage();
Page garageCarPage(size_t i);
// Replace the open Garage page (or a car's page) with a fresh one, after the row that asked has returned.
void garageRefresh(bool closeCar) {
    g_afterUi = [closeCar] {
        if (closeCar && !g_stack.empty() && g_stack.back().group == "garage-car") g_stack.pop_back();
        for (Page& pg : g_stack)
            if (pg.group == "garage") {
                const int cur = pg.cursor;
                pg = garagePage();
                pg.cursor = std::min(cur, int(pg.rows.size()) - 1);
            }
    };
}

Page garageCarPage(size_t i) {
    Page p{"garage-car", g_garage[i].name};
    p.persist = false;
    const GarageCar c = g_garage[i];
    p.rows.push_back(section(carModelName(c.key)));
    p.rows.push_back(action("Criar", [i] { if (i < g_garage.size()) garageSpawn(g_garage[i]); }, "Criar"));
    p.rows.push_back(input("Nome", &g_garageName));
    p.rows.push_back(action("Renomear com o nome acima", [i] {
        const std::string n = cleanName(g_garageName);
        if (n.empty() || i >= g_garage.size()) return notify("Digite um nome primeiro");
        g_garage[i].name = n;
        garageSave();
        garageRefresh(true);
        notify("Renomeado: " + n);
    }, "Renomear"));
    p.rows.push_back(action("Trocar pelo carro atual", [i] {
        Vehicle v;
        if (!needVehicle(v) || i >= g_garage.size()) return;
        garageFill(g_garage[i], v);
        garageSave();
        garageRefresh(true);
        notify(g_garage[i].name + ": " + carModelName(g_garage[i].key));
    }, "Trocar"));
    p.rows.push_back(action("Apagar (aperte duas vezes)", [i] {
        static ULONGLONG armed = 0;
        const ULONGLONG now = GetTickCount64();
        if (now > armed) { armed = now + 3000; return notify("Aperte de novo para apagar"); }
        armed = 0;
        if (i >= g_garage.size()) return;
        const std::string n = g_garage[i].name;
        g_garage.erase(g_garage.begin() + long(i));
        garageSave();
        garageRefresh(true);
        notify("Apagado: " + n);
    }, "Apagar"));
    for (Row& r : p.rows) r.persist = false;
    return p;
}

Page garagePage() {
    if (!g_garageLoaded) garageLoad();
    Page p{"garage", "Garagem"};
    p.persist = false;
    p.rows.push_back(input("Nome", &g_garageName));
    p.rows.push_back(action("Salvar o carro atual", [] {
        Vehicle v;
        if (!needVehicle(v)) return;
        GarageCar c;
        if (!garageFill(c, v)) return notify("Não deu para ler o modelo do carro");
        c.name = cleanName(g_garageName);
        if (c.name.empty()) c.name = carModelName(c.key);
        g_garage.push_back(c);
        garageSave();
        garageRefresh(false);
        notify("Salvo na garagem: " + c.name);
    }, "Salvar"));
    p.rows.push_back(section(g_garage.empty() ? "Nenhum carro salvo" : "Carros salvos"));
    for (size_t i = 0; i < g_garage.size(); ++i) {
        const uint64_t key = g_garage[i].key;
        p.rows.push_back(link(g_garage[i].name, [i] { return garageCarPage(i); }, [key] { return carModelName(key); }));
    }
    for (Row& r : p.rows) r.persist = false;
    return p;
}

// ---- Auto-drive (Cookie Trainer 1.0.2, MIT; EXP): the game's driving AI drives your car ----
// TASK_VEHICLE_DRIVE_TO_COORD / _WANDER with GTA V's driving-style flags. Stops when you press W / S or a trigger,
// leave the car, arrive, or the waypoint goes.
enum DriveMode { DRIVE_OFF, DRIVE_WAYPOINT, DRIVE_WANDER };
DriveMode g_drive = DRIVE_OFF;
const int kDriveKmh[] = {40, 60, 80, 120, 160, 200};
const int kDriveStyles[] = {786468, 786603, 1074528293, 2883621};
Vector3 g_driveTo{};
ULONGLONG g_driveSince = 0, g_driveNext = 0;
Vehicle g_driveCar;

bool pedalsTouched() {
    if ((GetAsyncKeyState('W') & 0x8000) || (GetAsyncKeyState('S') & 0x8000)) return true;
    VhPad pad{};
    return getPadState(&pad) && (pad.leftTrigger > 60 || pad.rightTrigger > 60);
}
void driveIssue(const Vehicle& v) {
    const float mps = kDriveKmh[S.driveKmh] / 3.6f;
    const int style = kDriveStyles[std::max(0, std::min(3, S.driveStyle))];
    if (g_drive == DRIVE_WAYPOINT) TASK::TASK_VEHICLE_DRIVE_TO_COORD(me(), v, g_driveTo, mps, style, 0, 0, 15.f, 0.f);
    else TASK::TASK_VEHICLE_DRIVE_WANDER(me(), v, mps, Hash(uint32_t(style)), FALSE);
}
void driveStop(const char* why) {
    if (g_drive == DRIVE_OFF) return;
    g_drive = DRIVE_OFF;
    TASK::CLEAR_PED_TASKS(me(), FALSE, FALSE);
    if (why) notify(std::string("Piloto automático: ") + why);
}
void driveStart(DriveMode mode) {
    Vehicle v;
    if (!needVehicle(v)) return;
    if (VEHICLE::GET_PED_IN_VEHICLE_SEAT(v, -1) != me()) return notify("Sente no banco do motorista");
    if (mode == DRIVE_WAYPOINT) {
        if (!HUD::IS_WAYPOINT_ACTIVE()) return notify("Nenhum waypoint marcado no mapa");
        g_driveTo = MAP::_GET_WAYPOINT_COORDS();
    }
    g_drive = mode;
    g_driveCar = v;
    g_driveSince = GetTickCount64();
    driveIssue(v);
    notify(mode == DRIVE_WAYPOINT ? "Piloto automático: indo para o waypoint" : "Piloto automático: passeando");
}
void tickDrive(ULONGLONG now) {
    if (g_drive == DRIVE_OFF || now < g_driveNext) return;
    g_driveNext = now + 250;
    const Vehicle v = vehicle();
    if (!v.valid() || v != g_driveCar) return driveStop("você saiu do carro");
    if (now - g_driveSince > 1000 && pedalsTouched()) return driveStop("você assumiu o volante");
    if (g_drive != DRIVE_WAYPOINT) return;
    if (!HUD::IS_WAYPOINT_ACTIVE()) return driveStop("o waypoint sumiu");
    const Vector3 w = MAP::_GET_WAYPOINT_COORDS();
    const Vector3 at = coords(v);
    if (std::hypot(at.x - g_driveTo.x, at.y - g_driveTo.y) < 15.f) return driveStop("chegou");
    if (std::hypot(w.x - g_driveTo.x, w.y - g_driveTo.y) > 30.f) {  // the waypoint moved
        g_driveTo = w;
        driveIssue(v);
    }
}

// ---- Shops (Cookie Trainer 1.0.2, MIT): repair and specialist shops, nearest first ----
struct ShopDef { const char* id; float x, y, z; const char* town; const char* kind; const char* name; };
#include "data/shops.inc"
constexpr int kShopCount = int(sizeof(kShops) / sizeof(kShops[0]));
float shopDistance(int i) {
    const Vector3 p = coords(mover());
    return std::hypot(p.x - kShops[i].x, p.y - kShops[i].y);
}
void goShop(int i) {
    teleportTo(vec(kShops[i].x, kShops[i].y, kShops[i].z), true);
    notify(std::string(kShops[i].name) + " - " + kShops[i].town);
}
int nearestShop(const char* kind) {
    int best = -1;
    float bestD = 1e30f;
    for (int i = 0; i < kShopCount; ++i)
        if (!strcmp(kShops[i].kind, kind) && shopDistance(i) < bestD) bestD = shopDistance(i), best = i;
    return best;
}
// The right kind for the car you're in, from its category.
const char* shopKindFor(const Vehicle& v) {
    const Model* m = findVehicle(modelOf(v));
    const std::string c = m ? m->cat : "";
    if (c == "Motos e bicicletas") return "shop-bike";
    if (c == "Barcos") return "shop-boat";
    if (c == "Aviões" || c == "Helicópteros") return "shop-air";
    if (c == "Reboques e trens") return nullptr;
    return "shop-car";
}
Page shopsPage() {
    Page p{"", "Lojas"};
    p.rows.push_back(action("Loja para este veículo", [] {
        Vehicle v;
        if (!needVehicle(v)) return;
        const char* kind = shopKindFor(v);
        const int i = kind ? nearestShop(kind) : -1;
        if (i < 0) return notify("Não há loja para este veículo");
        goShop(i);
    }, "Ir"));
    p.rows.push_back(action("Oficina mais próxima", [] {
        const int i = nearestShop("shop-repair");
        if (i >= 0) goShop(i);
    }, "Ir"));
    static const char* const kKinds[][2] = {{"shop-repair", "Oficinas"}, {"shop-car", "Customização de carros"},
                                            {"shop-bike", "Motos"}, {"shop-boat", "Marinas"}, {"shop-air", "Hangares"}};
    for (const auto& k : kKinds) {
        std::vector<std::pair<float, int>> list;
        for (int i = 0; i < kShopCount; ++i)
            if (!strcmp(kShops[i].kind, k[0])) list.push_back({shopDistance(i), i});
        if (list.empty()) continue;
        std::sort(list.begin(), list.end());
        p.rows.push_back(section(k[1]));
        for (const auto& e : list) {
            const int i = e.second;
            const float km = e.first / 1000.f;
            p.rows.push_back(withNote(action(std::string(kShops[i].name) + " - " + kShops[i].town, [i] { goShop(i); }, "Ir"),
                                      [km] { return fmt("%.1f km", km); }));
        }
    }
    for (Row& r : p.rows) r.persist = false;
    return p;
}

// ---- Jason and Lucia's wardrobe (wardrobe.hpp) ----
namespace saveLook {
uint64_t poll();
void capture(int male, uint64_t epoch);
}

void wardrobeJob(std::string what, std::function<std::string()> f, bool dressing = false) {
    const int male = wardrobe::whoMale();
    post(what, [f, male, dressing] {
        const uint64_t epoch = saveLook::poll();
        const wardrobe::JobTarget target(male);
        if (dressing && !worldReady()) return notify("Aguarde o fim da transição para mudar o visual");
        if (dressing && male >= 0 && male == wardrobe::activeStoryMale()) stopStripping();
        const std::string message = f();
        if (saveLook::poll() == epoch && worldReady()) saveLook::capture(male, epoch);
        notify(message);
    });
}

Page numberedLooksPage() {
    Page page{"", "Visuais do modelo"};
    const Ped p = me();
    if (!exists(p)) {
        page.rows.push_back(section("O personagem ainda não está disponível"));
        return page;
    }
    const int count = looks::count(p, modelOf(p));
    if (count <= 0) {
        page.rows.push_back(section(count == 0 ? "Esse modelo não tem visuais próprios" : "Visuais só funcionam no jogo 1.0.2.1"));
        return page;
    }
    for (int i = 0; i < count; ++i)
        page.rows.push_back(action(fmt("Visual %d", i + 1), [i, p] { wearOutfitNumber(i, 0, p); }, "Vestir"));
    return page;
}

std::string wearLivePiece(const Ped& p, uint32_t id, const std::string& name, bool story, bool* applied = nullptr,
                          const std::vector<uint32_t>* keep = nullptr);

Page wardrobeCategory(int cat) {
    const std::string name = wardrobe::kCatsPt[cat];
    Page p{"", name};
    if (!wardrobe::g_ok) {
        p.rows.push_back(section("Guarda-roupa indisponível"));
        return p;
    }
    std::vector<Item> items;
    for (int i = 0; i < wardrobe::kItemCount; ++i) {
        const wardrobe::CatItem& c = wardrobe::kItems[i];
        if (std::string(wardrobe::kCatsPt[c.cat]) != name || !wardrobe::fits(c)) continue;
        const wardrobe::Owned* o = wardrobe::owned(c.id);
        if (wardrobe::g_ownedOnly && !o) continue;
        const std::string l = wardrobe::label(c);
        const uint32_t id = c.id;
        items.push_back({l, [id, l] {
            wardrobeJob("Vestindo " + l, [id, l] {
                if (!wardrobe::reload()) return std::string("Guarda-roupa indisponível");
                if (wardrobe::owned(id) || wardrobe::g_ownedOnly || wardrobe::ensureOwned(id))
                    return wardrobe::setPiece(id, l, true, [](const Ped& ped, uint32_t item, const std::string& name) {
                        bool applied;
                        wearLivePiece(ped, item, name, true, &applied);
                        return applied;
                    });
                return wearLivePiece(wardrobe::storyPedNow(), id, l, true);
            }, true);
        }, o ? "" : "Fora do guarda-roupa"});
    }
    addList(p, std::move(items), "Vestir");
    return p;
}

Page wardrobeGroup(int group) {
    Page p{"", group ? "Cabelo e corpo" : "Roupas"};
    if (!wardrobe::reload()) {
        p.rows.push_back(section("Guarda-roupa indisponível"));
        return p;
    }
    for (int c = 0; c < wardrobe::kCatCount; ++c) {
        if (wardrobe::kCats[c].group != group) continue;
        bool dup = false;
        for (int d = 0; d < c; ++d) dup |= std::string(wardrobe::kCatsPt[d]) == wardrobe::kCatsPt[c];
        if (dup) continue;
        int n = 0;
        for (int i = 0; i < wardrobe::kItemCount; ++i) {
            const wardrobe::CatItem& it = wardrobe::kItems[i];
            if (std::string(wardrobe::kCatsPt[it.cat]) == wardrobe::kCatsPt[c] && wardrobe::fits(it) &&
                (!wardrobe::g_ownedOnly || wardrobe::owned(it.id)))
                ++n;
        }
        if (!n) continue;
        p.rows.push_back(link(wardrobe::kCatsPt[c], [c] { wardrobe::reload(); return wardrobeCategory(c); },
                              [n] { return std::to_string(n); }));
    }
    if (p.rows.empty()) p.rows.push_back(section(wardrobe::g_ok ? "Nada aqui (desligue \"Só o que já tem\")" : "Guarda-roupa indisponível"));
    return p;
}

// ---- Clothes for any ped you control (Kerosene 0.10.0 "wardrobe for any ped", nvianin's path, issue #1; MIT) ----
// Any piece of the 6,311-item catalog that has a version for this body goes on in place through the game's loader
// and its equip command; what was in the same categories comes off. Pieces worn can be taken off one by one.
std::string pieceName(uint32_t item) {
    const wardrobe::CatItem* c = wardrobe::catalog(item);
    return c ? wardrobe::label(*c) : fmt("Peça %08X", item);
}
std::string wearLivePiece(const Ped& p, uint32_t id, const std::string& name, bool story, bool* applied,
                          const std::vector<uint32_t>* keep) {
    if (applied) *applied = false;
    if (!exists(p) || !worldReady()) return "O personagem ainda não está disponível";
    const uint64_t epoch = story ? saveLook::poll() : 0;
    const auto sameTarget = [&] {
        return exists(p) && worldReady() &&
               (story ? saveLook::poll() == epoch && wardrobe::storyPedNow() == p : me() == p);
    };
    if (!metaped::canWear()) return "Roupas só funcionam no jogo 1.0.2.1";
    std::vector<metaped::Worn> w;
    const auto visible = [id](const metaped::Worn& piece) { return piece.item == id; };
    const bool alreadyVisible = metaped::worn(p, &w) && std::any_of(w.begin(), w.end(), visible);
    bool read = alreadyVisible;
    if (!alreadyVisible) {
        metaped::PieceKey k;
        if (!metaped::pieceKey(p, id, &k)) return name + " não existe para este corpo";
        bool loaded = false;
        for (int i = 0; i < 100 && !loaded; ++i) {  // up to 5 s
            const int r = metaped::pieceLoaded(k);
            if (r < 0) return "O carregador de roupas do jogo falhou";
            loaded = r == 1;
            if (!loaded) {
                if (i % 10 == 0) {
                    if (!sameTarget()) return "O personagem mudou. Tente de novo";
                    metaped::requestPiece(k);
                }
                WAIT(50);
            }
        }
        if (!loaded) return name + " não carregou. Tente de novo";
        if (!sameTarget()) return "O personagem mudou. Tente de novo";
        if (!vh::invoke<BOOL>(0x33E80177B03DA5B6ull, p, k.lo, k.hi, TRUE)) return "O jogo não vestiu " + name;
        if (story) {
            for (int i = 0; i < 24; ++i) {
                WAIT(50);
                if (!sameTarget()) return "O personagem mudou. Tente de novo";
                read = metaped::worn(p, &w);
                if (read && std::any_of(w.begin(), w.end(), visible)) break;
            }
            if (!read || std::none_of(w.begin(), w.end(), visible)) return "O jogo não confirmou " + name + " no visual atual";
        } else {
            for (int i = 0; i < 3; ++i) WAIT(0);
            if (!sameTarget()) return "O personagem mudou. Tente de novo";
            read = metaped::worn(p, &w);
        }
    }
    if (me() == p) stopStripping();
    if (read) {
        std::vector<uint32_t> into, cats, old;
        for (const metaped::Worn& x : w) {
            cats.push_back(x.cat);
            if (x.item == id) into.push_back(x.cat);
        }
        const bool body = (std::find(cats.begin(), cats.end(), metaped::detail::kBaseTops) != cats.end() &&
                           std::find(cats.begin(), cats.end(), metaped::detail::kBaseBottoms) != cats.end()) ||
                          (std::find(cats.begin(), cats.end(), metaped::detail::kBodyUppers) != cats.end() &&
                           std::find(cats.begin(), cats.end(), metaped::detail::kBodyLowers) != cats.end());
        const uint32_t replaces = wardrobe::placesOf(id).replaces;
        for (const metaped::Worn& x : w) {
            if (!x.item || x.item == id) continue;
            // A new tint is already mounted. Drop the previous tint for this
            // same slot so it cannot keep coloring the hair as before.
            const bool replacingTint = x.cat == metaped::detail::kHairColor &&
                std::find(into.begin(), into.end(), x.cat) != into.end();
            if (metaped::bodyPart(x.cat) && !replacingTint) continue;
            if (keep && std::find(keep->begin(), keep->end(), x.item) != keep->end()) continue;
            const uint32_t places = wardrobe::placesOf(x.item).places;
            const bool overlaps = replaces && places ? (replaces & places) != 0
                : std::find(into.begin(), into.end(), x.cat) != into.end();
            if (!overlaps) continue;
            if (metaped::covers(x.cat) && !body) continue;
            if (std::find(old.begin(), old.end(), x.item) == old.end()) old.push_back(x.item);
        }
        for (uint32_t it : old) metaped::removeItem(p, it);
        if (story && !old.empty()) {
            for (int i = 0; i < 24; ++i) {
                WAIT(50);
                if (!exists(p) || wardrobe::storyPedNow() != p) return "O personagem mudou. Tente de novo";
                if (!metaped::worn(p, &w) || std::none_of(w.begin(), w.end(), visible)) continue;
                if (std::none_of(w.begin(), w.end(), [&old](const metaped::Worn& piece) {
                        return std::find(old.begin(), old.end(), piece.item) != old.end();
                    })) {
                    if (applied) *applied = true;
                    bodyshape::appearanceChanged(p);
                    return name + " aplicado no visual atual";
                }
            }
            return "O jogo manteve uma peça da mesma camada";
        }
    }
    if (applied) *applied = read && std::any_of(w.begin(), w.end(), visible);
    if (!alreadyVisible) bodyshape::appearanceChanged(p);
    return name + (story ? " aplicado no visual atual" : " vestido");
}

Page pedWardrobeCategory(int cat, int gender) {
    Page p{"", wardrobe::kCatsPt[cat]};
    std::vector<Item> items;
    const std::string name = wardrobe::kCatsPt[cat];
    for (int i = 0; i < wardrobe::kItemCount; ++i) {
        const wardrobe::CatItem& c = wardrobe::kItems[i];
        if (std::string(wardrobe::kCatsPt[c.cat]) != name || metaped::itemFits(c.id, gender) != 1) continue;
        const uint32_t id = c.id;
        const std::string l = wardrobe::label(c);
        items.push_back({l, [id, l] { post("Vestindo " + l, [id, l] { notify(wearLivePiece(me(), id, l, false)); }); }, ""});
    }
    addList(p, items, "Vestir");
    return p;
}

Page pedWardrobePage() {
    Page p{"", "Roupa de qualquer NPC"};
    const int gender = metaped::bodyGender(me());
    if (!metaped::canWear() || gender < 0) {
        p.rows.push_back(section("Só no jogo 1.0.2.1, com um NPC ou modelo"));
        return p;
    }
    p.rows.push_back(link("Usando agora", [] {
        Page u{"", "Usando agora"};
        std::vector<metaped::Worn> w;
        std::vector<Item> items;
        std::vector<uint32_t> seen;
        if (metaped::worn(me(), &w))
            for (const metaped::Worn& x : w) {
                if (!x.item || !metaped::listable(x.cat) || std::find(seen.begin(), seen.end(), x.item) != seen.end()) continue;
                seen.push_back(x.item);
                const uint32_t it = x.item;
                const std::string l = pieceName(it);
                items.push_back({l, [it, l] {
                    post("Tirando " + l, [it, l] { notify(metaped::removeItem(me(), it) ? l + " tirado" : "Não deu para tirar " + l); });
                }, ""});
            }
        addList(u, items, "Tirar");
        return u;
    }));
    for (int group = 0; group < 2; ++group) {
        p.rows.push_back(section(group ? "Cabelo e corpo" : "Roupas"));
        for (int c = 0; c < wardrobe::kCatCount; ++c) {
            if (wardrobe::kCats[c].group != group) continue;
            bool dup = false;
            for (int d = 0; d < c; ++d) dup |= std::string(wardrobe::kCatsPt[d]) == wardrobe::kCatsPt[c];
            if (dup) continue;
            p.rows.push_back(link(wardrobe::kCatsPt[c], [c, gender] { return pedWardrobeCategory(c, gender); }));
        }
    }
    return p;
}

// ---- Body Shape (bodyshape.hpp, Kerosene 0.10.0 after the Modmee Character Editor): Jason's and Lucia's body ----
// A slider is a choice row over the slider's steps; its float is set from the step picked. The labels are Kerosene's
// (English), shown in Portuguese through the table.
std::map<float*, int> g_sliderIdx;
Row slider(std::string l, float* f, float lo, float hi, float step, const char* format, std::function<void()> changed) {
    std::vector<std::string> opts;
    const int n = int(std::round((hi - lo) / step)) + 1;
    for (int i = 0; i < n; ++i) opts.push_back(fmt(format, lo + i * step));
    int& idx = g_sliderIdx[f];
    idx = std::max(0, std::min(n - 1, int(std::round((*f - lo) / step))));
    Row r = choice(std::move(l), &idx, opts, [f, lo, step, changed](int i) {
        *f = lo + i * step;
        if (changed) changed();
    });
    r.persist = false;
    return r;
}

namespace bsui {
using namespace bodyshape;
void dirtyBody() { g_bodyDirty = true; touch(); }
// Not Jason or Lucia, or not this game: the page says why and has nothing else.
bool header(Page& p) {
    // The preview simulator (LARPING_BS_SIM set): pages as if Lucia were played, nothing touches a game.
    if (GetEnvironmentVariableA("LARPING_BS_SIM", nullptr, 0)) { g_who = LUCIA; return true; }
    std::string why;
    if (!supported(&why)) {
        p.rows.push_back(section(why == "needs game build 1.0.2.1" ? "Só no jogo 1.0.2.1" : "Indisponível neste jogo"));
        return false;
    }
    refreshWho();
    if (g_who < 0) {
        p.rows.push_back(section("Só com Jason ou Lucia (volte ao seu personagem)"));
        return false;
    }
    return true;
}
Page refreshed(std::function<Page()> f) { return f(); }
// After a row resets or randomizes: the page is built again so its sliders show the new values.
void rebuildTop(std::function<Page()> make) {
    g_afterUi = [make] {
        if (g_stack.empty()) return;
        const int cur = g_stack.back().cursor;
        g_stack.back() = make();
        g_stack.back().cursor = cur;
    };
}

Page groupPage(int g) {
    Page p{"", kGroupName[g]};
    p.persist = false;
    if (!header(p)) return p;
    bodyshape::Shape& sh = cur();
    const std::set<uint32_t> have = presentControls();  // empty: not known yet, every row shows
    for (int i = 0; i < NC; ++i) {
        const Control& c = kControls[i];
        if (c.group != g || (!have.empty() && !have.count(c.more))) continue;
        p.rows.push_back(slider(c.label, &sh.body[i], c.less ? -100.f : -50.f, 150.f, 5.f, "%+.0f%%", dirtyBody));
    }
    p.rows.push_back(noSave(action("Reset This Page", [g] {
        bodyshape::Shape& s2 = cur();
        for (int i = 0; i < NC; ++i)
            if (kControls[i].group == g) s2.body[i] = 0;
        dirtyBody();
        rebuildTop([g] { return groupPage(g); });
    }, "Reset")));
    return p;
}

Page facePage(int sect) {
    Page p{"", kFaceSection[sect]};
    p.persist = false;
    if (!header(p)) return p;
    bodyshape::Shape& sh = cur();
    for (int i = 0; i < NF; ++i)
        if (kFace[i].section == sect)
            p.rows.push_back(slider(kFace[i].label, &sh.face[i], -100.f, 100.f, 5.f, "%+.0f%%", [] { g_faceDirty = true; touch(); }));
    return p;
}

Page faceRoot() {
    Page p{"", "Face Shape"};
    p.persist = false;
    if (!header(p)) return p;
    for (int f = 0; f < S_COUNT; ++f) p.rows.push_back(link(kFaceSection[f], [f] { return facePage(f); }));
    p.rows.push_back(noSave(action("Random Face", [] {
        randomFace(cur());
        g_faceDirty = true;
        touch();
    }, "Random")));
    p.rows.push_back(noSave(action("Reset Face", [] {
        for (float& v : cur().face) v = 0;
        g_faceDirty = true;
        touch();
    }, "Reset")));
    return p;
}

Page fitPage() {
    Page p{"", "Clothes Fit"};
    p.persist = false;
    if (!header(p)) return p;
    bodyshape::Shape& sh = cur();
    for (int i = 0; i < NFIT; ++i)
        p.rows.push_back(slider(kFit[i].label, &sh.fit[i], kFit[i].lo, kFitHi, 0.5f, "%+.1f cm", [] { g_fitDirty = true; touch(); }));
    p.rows.push_back(noSave(action("Reset Clothes Fit", [] {
        for (float& v : cur().fit) v = 0;
        g_fitDirty = true;
        touch();
        rebuildTop(fitPage);
    }, "Reset")));
    return p;
}

Page bouncePage() {
    Page p{"", "Bounce"};
    p.persist = false;
    if (!header(p)) return p;
    bodyshape::Shape& sh = cur();
    for (int i = 0; i < 4; ++i)
        p.rows.push_back(slider(kBounce[i].label, &sh.bounce[i], 0.f, kBounce[i].hi, i < 2 ? 10.f : 5.f, "%.0f%%",
                                [] { g_bounceDirty = true; touch(); }));
    p.rows.push_back(noSave(action("Bounce Off", [] {
        bodyshape::Shape& s2 = cur();
        for (int i = 0; i < 4; ++i) s2.bounce[i] = kBounce[i].def;
        g_bounceDirty = true;
        touch();
        rebuildTop(bouncePage);
    }, "Off")));
    return p;
}

Page rootPage() {
    load();
    Page p{"", "Body Shape"};
    p.persist = false;
    if (!header(p)) return p;
    bodyshape::Shape& sh = cur();
    p.rows.push_back(section(whoName(g_who)));
    g_macro[0] = avgOf(sh, 1);
    g_macro[1] = avgOf(sh, 2);
    p.rows.push_back(slider("Body Fat", &g_macro[0], -100.f, 120.f, 5.f, "%+.0f%%", [] { setAll(cur(), 1, g_macro[0]); dirtyBody(); }));
    p.rows.push_back(slider("Body Muscle", &g_macro[1], -40.f, 120.f, 5.f, "%+.0f%%", [] { setAll(cur(), 2, g_macro[1]); dirtyBody(); }));
    const float ownSize = sh.own > 0 ? sh.own : 1.f;
    const float maxPct = std::floor(kMaxSize / ownSize * 100.f);
    p.rows.push_back(slider("Body Size", &sh.size, 100.f, maxPct, 1.f, "%.0f%%", dirtyBody));
    Row st = toggle("Stand Straight When Taller", &sh.stand, [](bool) { dirtyBody(); });
    st.persist = false;
    p.rows.push_back(st);
    p.rows.push_back(section("Body Parts"));
    for (int g = 0; g < G_COUNT; ++g) p.rows.push_back(link(kGroupName[g], [g] { return groupPage(g); }));
    p.rows.push_back(section("More"));
    p.rows.push_back(link("Face Shape", faceRoot));
    p.rows.push_back(link("Clothes Fit", fitPage));
    p.rows.push_back(link("Bounce", bouncePage));
    p.rows.push_back(noSave(action("Random Body", [] {
        randomBody(cur());
        dirtyBody();
        rebuildTop(rootPage);
    }, "Random")));
    p.rows.push_back(noSave(action("Reset Body", [] {
        bodyshape::Shape& s2 = cur();
        for (float& v : s2.body) v = 0;
        s2.size = 100.f;
        dirtyBody();
        rebuildTop(rootPage);
    }, "Reset")));
    p.rows.push_back(noSave(action("Reset Everything", [] {
        bodyshape::Shape& s2 = cur();
        const auto base = s2.base;
        const float ownSize = s2.own;
        s2 = bodyshape::Shape{};
        s2.base = base, s2.own = ownSize;
        g_bodyDirty = g_faceDirty = g_fitDirty = g_bounceDirty = true;
        touch();
        rebuildTop(rootPage);
        notify("Body Shape: corpo original de volta");
    }, "Reset")));
    return p;
}
}  // namespace bsui

struct SavedWardrobe {
    std::string inventory;
    std::vector<uint32_t> visual;
};

bool captureWardrobe(SavedWardrobe* out) {
    out->inventory = wardrobe::wornList();
    out->visual.clear();
    if (out->inventory.empty()) return false;
    if (!metaped::canWear()) return true;

    std::vector<metaped::Worn> visible;
    if (!metaped::worn(wardrobe::storyPedNow(), &visible) || visible.empty()) return false;
    for (const metaped::Worn& piece : visible) {
        const wardrobe::CatItem* item = wardrobe::catalog(piece.item);
        if (!item || !item->name || !wardrobe::fits(*item) || wardrobe::isBody(piece.item)) continue;
        if (std::find(out->visual.begin(), out->visual.end(), piece.item) == out->visual.end())
            out->visual.push_back(piece.item);
    }
    return true;
}

std::string encodeWardrobe(const SavedWardrobe& look) {
    std::string value = look.inventory + '|';
    for (size_t i = 0; i < look.visual.size(); ++i) {
        if (i) value += ',';
        value += fmt("%08X", look.visual[i]);
    }
    return value;
}

bool decodePieceIds(std::string_view value, std::vector<uint32_t>* pieces) {
    pieces->clear();
    while (!value.empty()) {
        const size_t count = value.find(',');
        const std::string_view field = value.substr(0, count);
        if (field.size() != 8) return false;
        uint32_t id = 0;
        const char* end = field.data() + field.size();
        const auto parsed = std::from_chars(field.data(), end, id, 16);
        if (parsed.ec != std::errc{} || parsed.ptr != end || !id) return false;
        if (std::find(pieces->begin(), pieces->end(), id) == pieces->end()) pieces->push_back(id);
        if (count == std::string_view::npos) break;
        value.remove_prefix(count + 1);
        if (value.empty()) return false;
    }
    return true;
}

bool decodeWardrobe(std::string_view value, SavedWardrobe* out) {
    const size_t divider = value.find('|');
    if (divider == 0) return false;
    out->inventory = value.substr(0, divider);
    return decodePieceIds(divider == std::string_view::npos ? std::string_view{} : value.substr(divider + 1),
                          &out->visual);
}

bool applySavedWardrobe(const SavedWardrobe& look) {
    if (!worldReady()) return false;
    const uint64_t epoch = saveLook::poll();
    bool dressed;
    wardrobe::applyList(look.inventory, &dressed);
    if (saveLook::poll() != epoch || !worldReady()) return false;
    if (!dressed || look.visual.empty()) return dressed;

    const Ped ped = wardrobe::storyPedNow();
    std::vector<metaped::Worn> visible;
    const auto shows = [&visible](uint32_t id) {
        return std::any_of(visible.begin(), visible.end(), [id](const metaped::Worn& piece) { return piece.item == id; });
    };
    for (uint32_t id : look.visual) {
        if (saveLook::poll() != epoch) return false;
        if (metaped::worn(ped, &visible) && shows(id)) continue;
        bool applied;
        wearLivePiece(ped, id, pieceName(id), true, &applied, &look.visual);
        if (!applied) return false;
    }
    return wardrobe::storyPedNow() == ped && metaped::worn(ped, &visible) &&
           std::all_of(look.visual.begin(), look.visual.end(), shows);
}

std::string wearWardrobeRecord(std::string_view record, const std::string& success) {
    if (!wardrobe::reload()) return "Guarda-roupa indisponível";
    const uint64_t epoch = saveLook::poll();

    SavedWardrobe look, before, ready;
    if (!decodeWardrobe(record, &look)) return "O conjunto salvo está ilegível";
    if (!captureWardrobe(&before)) return "O visual atual ainda está carregando. Tente de novo";
    const Ped ped = wardrobe::storyPedNow();
    std::vector<uint32_t> inventory;
    if (!decodePieceIds(look.inventory, &inventory) || inventory.empty()) return "O conjunto salvo está ilegível";
    int missing = 0, available = 0;
    const auto addVisual = [&](uint32_t id) {
        if (std::find(ready.visual.begin(), ready.visual.end(), id) != ready.visual.end()) return;
        const wardrobe::CatItem* item = wardrobe::catalog(id);
        metaped::PieceKey piece;
        if (item && item->name && wardrobe::fits(*item) && !wardrobe::isBody(id) &&
            (wardrobe::owned(id) || metaped::pieceKey(ped, id, &piece))) {
            ready.visual.push_back(id);
            ++available;
        } else {
            ++missing;
        }
    };
    for (uint32_t id : inventory) {
        if (wardrobe::owned(id)) {
            if (!ready.inventory.empty()) ready.inventory += ',';
            ready.inventory += fmt("%08X", id);
            if (!wardrobe::isBody(id)) ++available;
        } else if (!wardrobe::isBody(id)) {
            addVisual(id);
        }
    }
    for (uint32_t id : look.visual) addVisual(id);
    if (missing && !available) return "As peças deste conjunto estão indisponíveis";
    if (ready.inventory.empty()) ready.inventory = before.inventory;
    if (applySavedWardrobe(ready)) {
        bodyshape::appearanceChanged(wardrobe::storyPedNow());
        return missing ? success + fmt(" (%d peças indisponíveis)", missing) : success;
    }
    if (saveLook::poll() != epoch || !worldReady()) return "A partida mudou durante a troca de visual";
    return applySavedWardrobe(before) ? "O conjunto ficou incompleto. Restaurei o visual anterior"
                                     : "O jogo só conseguiu vestir parte do conjunto";
}

std::string wearWardrobeSlot(const std::string& key, int slot) {
    const std::string qualified = wardrobe::who() + key;
    std::string record = wardrobe::iniGet(qualified + "_visual");
    if (record.empty()) record = wardrobe::iniGet(qualified);
    if (record.empty()) return fmt("Conjunto %d vazio", slot);
    return wearWardrobeRecord(record, fmt("Conjunto %d vestido", slot));
}

namespace saveLook {
using Read = uint64_t (WINAPI*)(uint64_t, char*, uint32_t, uint32_t*);
using Set = uint32_t (WINAPI*)(uint64_t, uint32_t, const char*, uint32_t);
constexpr uint32_t kCapacity = 16400;
constexpr std::string_view kHeader = "LX-APPEARANCE-1\n";
uint64_t g_epoch = 0;
std::string g_pending[2];
Ped g_readyPed;
ULONGLONG g_readySince = 0;

Read reader() {
    static const auto get = reinterpret_cast<Read>(GetProcAddress(GetModuleHandleW(nullptr), "lx_save_appearance_read_v1"));
    return get;
}

uint64_t poll() {
    if (!reader()) return g_epoch;
    static char data[kCapacity];
    uint32_t size = 0;
    const uint64_t epoch = reader()(g_epoch, data, kCapacity, &size);
    if (epoch == g_epoch) return epoch;
    g_epoch = epoch;
    g_pending[0].clear();
    g_pending[1].clear();
    g_readyPed = Ped{};
    g_readySince = 0;
    if (size > sizeof(data) || size <= kHeader.size()) return epoch;
    const std::string_view snapshot(data, size);
    if (!snapshot.starts_with(kHeader) || !snapshot.ends_with('\n')) return epoch;
    const auto records = snapshot.substr(kHeader.size(), size - kHeader.size() - 1);
    const auto end = records.find('\n');
    if (end != std::string_view::npos) {
        g_pending[0] = records.substr(0, end);
        g_pending[1] = records.substr(end + 1);
    }
    return epoch;
}

void capture(int male, uint64_t epoch) {
    static const auto set = reinterpret_cast<Set>(GetProcAddress(GetModuleHandleW(nullptr), "lx_save_appearance_set_v1"));
    if (!set || male < 0 || male >= 2 || epoch != g_epoch || !wardrobe::reload()) return;
    SavedWardrobe appearance;
    if (!captureWardrobe(&appearance)) return;
    const std::string bytes = encodeWardrobe(appearance);
    if (set(epoch, uint32_t(male), bytes.data(), uint32_t(bytes.size()))) g_pending[male].clear();
}

void tick() {
    if (!reader()) return;
    const auto now = GetTickCount64();
    static ULONGLONG next = 0;
    if (now < next) return;
    next = now + 200;
    const auto epoch = poll();
    if ((g_pending[0].empty() && g_pending[1].empty()) || !g_busy.empty() || !g_jobs.empty()) return;
    if (!worldReady() || !wardrobe::playingStory()) {
        g_readyPed = Ped{};
        return;
    }
    const Ped ped = me();
    if (g_readyPed != ped) {
        g_readyPed = ped;
        g_readySince = now;
        return;
    }
    const int male = wardrobe::activeStoryMale();
    if (male < 0 || g_pending[male].empty() || now - g_readySince < 800) return;
    std::string look = g_pending[male];
    if (post("Restaurando o visual da partida", [epoch, male, ped, look = std::move(look)] {
        if (poll() != epoch) return;
        if (!playerReady(ped) || wardrobe::activeStoryMale() != male) {
            g_pending[male] = look;
            g_readyPed = Ped{};
            return;
        }
        const wardrobe::JobTarget target(male);
        const std::string result = wearWardrobeRecord(look, "Visual da partida restaurado");
        notify(result);
    })) g_pending[male].clear();
}
}  // namespace saveLook

std::string removeWardrobePiece(uint32_t id, const std::string& name) {
    if (!worldReady() || !wardrobe::reload()) return "Guarda-roupa indisponível";
    if (!metaped::canWear()) return wardrobe::setPiece(id, name, false);

    const Ped ped = wardrobe::storyPedNow();
    const uint64_t epoch = saveLook::poll();
    std::vector<metaped::Worn> visible;
    const auto matches = [id](const metaped::Worn& piece) { return piece.item == id; };
    if (!metaped::worn(ped, &visible) || visible.empty()) return "O visual ainda está carregando. Tente de novo";
    if (std::none_of(visible.begin(), visible.end(), matches)) return name + " já saiu";
    if (std::any_of(visible.begin(), visible.end(), [id](const metaped::Worn& piece) {
            return piece.item == id && metaped::bodyPart(piece.cat);
        })) return "Esse componente faz parte do corpo";

    wardrobe::rememberOriginal();
    if (const wardrobe::Owned* item = wardrobe::owned(id); item && item->worn)
        wardrobe::equip(wardrobe::g_c.inv, item->guid, false);
    const bool requested = metaped::removeItem(ped, id);

    for (int i = 0; i < 24; ++i) {
        WAIT(50);
        if (!exists(ped) || !worldReady() || saveLook::poll() != epoch || wardrobe::storyPedNow() != ped)
            return "O personagem mudou. Tente de novo";
        if (metaped::worn(ped, &visible) && !visible.empty() && std::none_of(visible.begin(), visible.end(), matches)) {
            bodyshape::appearanceChanged(ped);
            return name + " tirado do visual atual";
        }
    }
    return requested ? "O jogo manteve " + name + " no visual atual" : "O jogo não deixou tirar " + name;
}

Page wornWardrobePage() {
    Page page{"wardrobe-worn", "Usando agora"};
    page.rows.push_back(section(page.name));
    if (!wardrobe::reload()) {
        page.rows.push_back(section("Guarda-roupa indisponível"));
        return page;
    }
    std::vector<Item> items;
    std::vector<uint32_t> listed;
    const auto addPiece = [&](uint32_t id) {
        const wardrobe::CatItem* item = wardrobe::catalog(id);
        if (!item || !item->name || std::find(listed.begin(), listed.end(), id) != listed.end()) return;
        listed.push_back(id);
        const std::string name = wardrobe::label(*item);
        items.push_back({name, [id, name] {
            wardrobeJob("Tirando " + name, [id, name] {
                const std::string result = removeWardrobePiece(id, name);
                g_afterUi = [] {
                    if (g_stack.empty() || g_stack.back().group != "wardrobe-worn") return;
                    const int cursor = g_stack.back().cursor;
                    g_stack.back() = wornWardrobePage();
                    if (g_stack.back().rows.size() > 1 && g_stack.back().rows[1].kind != SECTION)
                        g_stack.back().cursor = std::clamp(cursor, 1, int(g_stack.back().rows.size()) - 1);
                };
                return result;
            }, true);
        }, ""});
    };
    if (metaped::canWear()) {
        std::vector<metaped::Worn> visible;
        if (!metaped::worn(wardrobe::storyPedNow(), &visible) || visible.empty()) {
            page.rows.push_back(section("O visual ainda está carregando. Tente de novo"));
            return page;
        }
        for (const metaped::Worn& piece : visible)
            if (metaped::listable(piece.cat)) addPiece(piece.item);
    } else {
        for (const wardrobe::Owned& item : wardrobe::g_c.items)
            if (item.worn && !wardrobe::isBody(item.item)) addPiece(item.item);
    }
    if (items.empty()) page.rows.push_back(section("Nenhuma peça removível no visual atual"));
    else addList(page, std::move(items), "Tirar");
    return page;
}

Page wardrobePage() {
    wardrobe::reload();
    wardrobe::rememberOriginal();
    Page p{"", "Guarda-roupa de Jason e Lucia"};
    if (!wardrobe::g_ok) p.rows.push_back(section("Não deu para ler o guarda-roupa (só Jason e Lucia têm)"));
    p.rows.push_back(withNote(noSave(choice("Personagem", &wardrobe::g_who, {"Automático", "Jason", "Lucia"})),
                              [] { return std::string(); }));
    p.rows.push_back(link("Usando agora", wornWardrobePage));
    p.rows.push_back(action("Tirar tudo", [] { wardrobeJob("Tirando a roupa", [] { return wardrobe::takeAll(); }); }, "Tirar"));
    p.rows.push_back(link("Roupas", [] { return wardrobeGroup(0); }));
    p.rows.push_back(link("Cabelo e corpo", [] { return wardrobeGroup(1); }));
    p.rows.push_back(noSave(toggle("Só o que já tem", &wardrobe::g_ownedOnly)));
    p.rows.push_back(section("Conjuntos"));
    p.rows.push_back(action("Roupa original", [] {
        wardrobeJob("Vestindo a roupa original", [] {
            wardrobe::reload();
            const std::string l = wardrobe::iniGet(wardrobe::who() + "_original");
            return l.empty() ? std::string("Nenhuma roupa original salva ainda") : wardrobe::applyList(l);
        }, true);
    }, "Vestir"));
    p.rows.push_back(action("Roupa da história (missão)", [] { wardrobeJob("Roupa da história", [] { return wardrobe::restoreStoryOutfit(); }, true); }, "Vestir"));
    for (int i = 1; i <= 3; ++i) {
        const std::string k = "_" + std::to_string(i);
        p.rows.push_back(action("Vestir o conjunto " + std::to_string(i), [k, i] {
            wardrobeJob("Vestindo o conjunto", [k, i] { return wearWardrobeSlot(k, i); }, true);
        }, "Vestir"));
        p.rows.push_back(action("Salvar o atual como conjunto " + std::to_string(i), [k, i] {
            wardrobeJob("Salvando o conjunto", [k, i] {
                if (!wardrobe::reload()) return std::string("Guarda-roupa indisponível");
                SavedWardrobe look;
                if (!captureWardrobe(&look)) return std::string("O visual atual ainda está carregando. Tente de novo");
                const std::string value = encodeWardrobe(look);
                if (value.size() >= 8191 || !wardrobe::iniSet(wardrobe::who() + k + "_visual", value))
                    return std::string("Não deu para gravar o conjunto");
                return fmt("Conjunto %d salvo", i);
            });
        }, "Salvar"));
    }
    return p;
}

// Vehicle → Customize: ViceHook's ready looks and Kerosene's custom paint (vehlooks.hpp). Kept simple: the colour
// and the finishing touches change live as you pick them; the exact colour and the other paint layers are a page away.
int g_look[vehlooks::kSlotCount];
int g_rgb[6] = {51, 12, 33, 9, 46, 51};  // primary R G B, secondary R G B, in steps of 5 (Kerosene's defaults)
int g_colMain, g_colSecond = 9;           // quick colours: red, white
bool g_paintRead;

std::vector<std::string> rgbSteps() {
    std::vector<std::string> o;
    for (int i = 0; i <= 255; i += 5) o.push_back(std::to_string(i));
    return o;
}

// The nearest paint the game has; the first time, it reads the game's paints (about a second).
void paintCar(bool primary, int r, int g, int b) {
    Vehicle v;
    if (!needVehicle(v)) return;
    if (!g_paintRead) g_paintRead = true, notify("Lendo as tintas do jogo...");
    if (!vehlooks::paint(v, primary, r, g, b)) notify("Cores só na versão 1.0.2.1 do jogo");
}

Row lookRow(const char* label, int slot) {
    const vehlooks::Slot& sl = vehlooks::kSlots[slot];
    std::vector<std::string> o;
    for (int k = 0; k < sl.count; ++k) o.push_back(sl.names ? sl.names[k] : std::to_string(k + 1));
    return noSave(choice(label, &g_look[slot], o, [slot](int k) {
        Vehicle v;
        if (needVehicle(v)) vehlooks::apply(v, slot, k);
    }));
}

// Rims and widebody from the game's catalogue (vehlooks::slotItems), numbered: the game has no names for them here.
int g_rims, g_wide;
Row catalogRow(const char* label, uint32_t slot, int* value) {
    const std::vector<uint32_t> items = vehlooks::slotItems(slot);
    std::vector<std::string> o;
    for (size_t k = 0; k < items.size(); ++k) o.push_back(std::to_string(k + 1));
    if (o.empty()) o.push_back("—");
    if (*value >= int(o.size())) *value = 0;
    return noSave(choice(label, value, o, [items](int k) {
        Vehicle v;
        if (!needVehicle(v)) return;
        if (items.empty()) return notify("Só na versão 1.0.2.1 do jogo");
        vehlooks::addItem(v, items[size_t(k)]);
    }));
}

Page exactColourPage() {
    Page p{"", "Cor exata"};
    p.persist = false;
    const char* names[6] = {"Principal: vermelho", "Principal: verde", "Principal: azul",
                            "Secundária: vermelho", "Secundária: verde", "Secundária: azul"};
    p.rows.push_back(section("Escolha a cor e aplique"));
    for (int i = 0; i < 6; ++i) p.rows.push_back(noSave(choice(names[i], &g_rgb[i], rgbSteps())));
    p.rows.push_back(action("Aplicar as duas cores", [] {
        paintCar(true, g_rgb[0] * 5, g_rgb[1] * 5, g_rgb[2] * 5);
        paintCar(false, g_rgb[3] * 5, g_rgb[4] * 5, g_rgb[5] * 5);
    }, "Aplicar"));
    return p;
}

Page paintLayersPage() {
    Page p{"", "Camadas de pintura"};
    p.persist = false;
    p.rows.push_back(section("Cores de fábrica, por camada"));
    for (int i = 0; i < 5; ++i) p.rows.push_back(lookRow(vehlooks::kSlots[i].title, i));
    return p;
}

Page customizePage() {
    Page p{"", "Personalizar"};
    p.persist = false;
    std::vector<std::string> cols;
    for (const auto& c : vehlooks::kPresets) cols.push_back(c.name);
    p.rows.push_back(section("Cor"));
    p.rows.push_back(noSave(choice("Cor principal", &g_colMain, cols, [](int k) {
        const auto& c = vehlooks::kPresets[k];
        paintCar(true, c.r, c.g, c.b);
    })));
    p.rows.push_back(noSave(choice("Cor secundária", &g_colSecond, cols, [](int k) {
        const auto& c = vehlooks::kPresets[k];
        paintCar(false, c.r, c.g, c.b);
    })));
    p.rows.push_back(link("Cor exata (RGB)", exactColourPage));
    p.rows.push_back(link("Outras camadas de pintura", paintLayersPage));
    p.rows.push_back(section("Acabamento"));
    p.rows.push_back(lookRow("Insulfilm", 5));
    p.rows.push_back(lookRow("Neon", 6));
    p.rows.push_back(catalogRow("Rodas", vehlooks::kSlotRims, &g_rims));
    p.rows.push_back(catalogRow("Kit largo (widebody)", vehlooks::kSlotWidebody, &g_wide));
    return p;
}

// The names of the game's factory presets (data/special_presets.inc), shown when you switch them.
#include "data/special_presets.inc"

// The name of a factory preset, when the game has one for it ("Venturas BLVD Elegy").
const char* presetName(uint32_t h) {
    for (const SpecialPreset& sp : kSpecialPresets)
        if (sp.hash == h) return sp.name;
    return nullptr;
}

Page charactersPage() {
    Page p{"", "Personagens da história"};
    p.rows.push_back(link("Buscar pelo nome", [] { return searchPage(true, USE_BECOME, 1); }));
    p.rows.push_back(link("Protagonistas", [] {
        Page sub{"", "Protagonistas"};
        addList(sub, modelItems(true, "Protagonistas", "", USE_BECOME), "Virar");
        return sub;
    }));
    p.rows.push_back(link("Personagens", [] {
        Page sub{"", "Personagens"};
        addList(sub, modelItems(true, "Personagens da história", "", USE_BECOME), "Virar");
        return sub;
    }));
    return p;
}

// NPCs page: bring a story character next to you (spawning; the Visual page only changes your model).
Page bringPage() {
    Page p{"", "Personagens da história"};
    p.rows.push_back(link("Buscar pelo nome", [] { return searchPage(true, USE_SPAWN_PED, 2); }));
    p.rows.push_back(section("Trazer para perto (quando a história permite)"));
    for (const Character& c : kCharacters) p.rows.push_back(action(c.name, [c] { bringCharacter(c); }, "Trazer"));
    return p;
}

// ---------------------------------------------------------------------------------------------------
// Profiles: every toggle and choice of the pages, saved by page and label
// ---------------------------------------------------------------------------------------------------
std::wstring profilePath(int i) { return gfx::g_dir + L"\\perfil" + std::to_wstring(i + 1) + L".ini"; }

std::wstring rowKey(const Page& p, const Row& r) { return wide(p.group + "." + p.name + "." + r.label); }

bool saveable(const Row& r) {
    return r.persist && ((r.kind == TOGGLE && r.flag) || (r.kind == CHOICE && r.value && !r.options.empty()));
}

bool writeOptions(const std::wstring& path, const std::wstring& rows) {
    const std::wstring data = L"\uFEFF[opcoes]\r\n" + rows;
    const std::wstring temporary = path + L".tmp";
    const HANDLE file = CreateFileW(temporary.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (file == INVALID_HANDLE_VALUE) return false;
    const DWORD bytes = DWORD(data.size() * sizeof(wchar_t));
    DWORD written = 0;
    const bool complete = WriteFile(file, data.data(), bytes, &written, nullptr) && written == bytes;
    CloseHandle(file);
    if (complete && MoveFileExW(temporary.c_str(), path.c_str(), MOVEFILE_REPLACE_EXISTING)) return true;
    DeleteFileW(temporary.c_str());
    return false;
}

std::wstring optionLine(const Page& p, const Row& r) {
    const int value = r.kind == TOGGLE ? int(*r.flag) : *r.value;
    return rowKey(p, r) + L"=" + std::to_wstring(value) + L"\r\n";
}

void saveProfile(int i) {
    std::wstring rows;
    int n = 0;
    for (const Page& p : g_pages) {
        if (!p.persist) continue;
        for (const Row& r : p.rows) {
            if (!saveable(r)) continue;
            rows += optionLine(p, r);
            n++;
        }
    }
    notify(writeOptions(profilePath(i), rows) ? fmt("Perfil %d salvo (%d opções)", i + 1, n)
                                             : fmt("Não foi possível salvar o perfil %d", i + 1));
}

void setRow(Row& r, int v) {
    if (r.kind == TOGGLE) {
        bool b = v != 0;
        if (*r.flag == b) return;
        *r.flag = b;
        if (r.onToggle) r.onToggle(b);
    } else if (r.kind == CHOICE) {
        v = std::clamp(v, 0, int(r.options.size()) - 1);
        if (*r.value == v) return;
        *r.value = v;
        if (r.onChoice) r.onChoice(v);
    }
}

bool loadProfile(int i, bool quiet) {
    std::wstring path = profilePath(i);
    if (GetFileAttributesW(path.c_str()) == INVALID_FILE_ATTRIBUTES) {
        if (!quiet) notify(fmt("Perfil %d está vazio: salve antes", i + 1));
        return false;
    }
    for (Page& p : g_pages) {
        if (!p.persist) continue;
        for (Row& r : p.rows) {
            if (!saveable(r)) continue;
            int v = GetPrivateProfileIntW(L"opcoes", rowKey(p, r).c_str(), INT_MIN, path.c_str());
            if (v != INT_MIN) setRow(r, v);
        }
    }
    notify(fmt("Perfil %d carregado", i + 1));
    return true;
}

// Remembered options: the safe ones (nothing that changes the world in a way you'd not expect after a restart, nothing
// that hides, freezes or explodes) are saved on their own and put back when the game or the menu starts again. A
// profile loaded at start ("Carregar perfil ao iniciar") takes their place.
const char* const kRemember[] = {
    "Modo deus", "Sem ragdoll", "Vida máxima", "Regeneração rápida", "Nunca procurado", "Polícia ignora", "Todos ignoram",
    "Estamina infinita", "Foco infinito", "Corrida rápida", "Velocidade da corrida", "Super pulo",
    "Munição infinita", "Sem recarregar", "Manter as armas ao morrer", "Fôlego infinito na água",
    "Pular a tela de falha", "ESP de animais",
    "Entrar no veículo criado", "Apagar o anterior",
    "Indestrutível", "Reparo automático", "Cinto (nunca cai)", "Combustível infinito", "Desvirar sozinho",
    "Pneus à prova de bala", "Velocidade do piloto", "Jeito de dirigir",
    "Seguir o relógio do PC",
    "Tráfego", "Pedestres", "Sem polícia aleatória", "Sem trens", "Sem barcos",
    "ESP de NPCs", "ESP de veículos", "Caixas", "Linhas até eles", "Distância do ESP", "Campo de visão",
    "Abertura da câmera", "Mostrar posição", "Velocímetro", "Relógio do jogo",
};
bool remembered(const Row& r) {
    if (!saveable(r)) return false;
    for (const char* k : kRemember)
        if (r.label == k) return true;
    return false;
}
std::wstring rememberPath() { return gfx::g_dir + L"\\lembrar.ini"; }
std::wstring g_rememberedNow;
bool g_rememberReady = false;
std::wstring rememberSnapshot() {
    std::wstring out;
    for (const Page& p : g_pages) {
        if (!p.persist) continue;
        for (const Row& r : p.rows)
            if (remembered(r)) out += optionLine(p, r);
    }
    return out;
}
void loadRemembered() {
    const std::wstring path = rememberPath();
    g_rememberReady = true;
    if (GetFileAttributesW(path.c_str()) == INVALID_FILE_ATTRIBUTES) { g_rememberedNow = rememberSnapshot(); return; }
    int n = 0;
    for (Page& p : g_pages) {
        if (!p.persist) continue;
        for (Row& r : p.rows) {
            if (!remembered(r)) continue;
            const int v = GetPrivateProfileIntW(L"opcoes", rowKey(p, r).c_str(), INT_MIN, path.c_str());
            if (v == INT_MIN || v == r.def) continue;
            setRow(r, v);
            n++;
        }
    }
    g_rememberedNow = rememberSnapshot();
    if (n) notify(fmt("%d opções lembradas", n));
}
// Once a second: when a remembered option changed, the file is written again.
void tickRemember() {
    if (!g_rememberReady || !C.remember) return;
    static ULONGLONG next = 0;
    const ULONGLONG now = GetTickCount64();
    if (now < next) return;
    next = now + 1000;
    std::wstring snap = rememberSnapshot();
    if (snap == g_rememberedNow) return;
    if (writeOptions(rememberPath(), snap)) g_rememberedNow = std::move(snap);
    else next = now + 5000;
}

void resetAll() {
    for (Page& p : g_pages) {
        if (!p.persist) continue;
        for (Row& r : p.rows)
            if (saveable(r)) setRow(r, r.def);
    }
    notify("Opções de volta ao padrão");
}

// ---------------------------------------------------------------------------------------------------
// Pages
// ---------------------------------------------------------------------------------------------------
// Temperament and physique natives from Kerosene (MIT); see the source credits.
constexpr uint64_t kGetTemperament = 0xDBC5FD94E329B1B7ull;
constexpr uint64_t kSetTemperament = 0x4FA3A918D3A62600ull;
constexpr uint64_t kGetProfile = 0x6FD083FFCF8D1155ull;
constexpr uint64_t kGetCondition = 0x8E7E5529D775CC9Full;
constexpr uint64_t kSetCondition = 0xB99BA0E3611EFFBBull;
constexpr uint64_t kGetPhysique = 0x5BEA2E0B99571F5Aull;
constexpr uint64_t kSetPhysique = 0xC9441974E6FA0BD7ull;
constexpr int kIrredeemable = 3;
constexpr int kMuscle = 29;
constexpr int kWeight = 14;
constexpr uint32_t kStoryCharacter[] = {0x257E5BACu, 0x2FE5AF54u};  // Jason, Lucia
const char* const kStoryName[] = {"Jason", "Lucia"};
const char* const kCriminalNames[] = {"Profissional", "Endurecido", "Violento", "Psicopata", "Irrecuperável"};
constexpr float kCriminalScores[] = {0.f, -26.f, -56.f, -85.f};
constexpr int kCriminalValues[] = {7, 5, 4, 2};

bool criminalAvailable() {
    return nativeExists(kGetTemperament) && nativeExists(kSetTemperament) && nativeExists(kGetProfile)
        && nativeExists(kGetCondition) && nativeExists(kSetCondition);
}

int readCriminalProfile(int who) {
    const auto key = kStoryCharacter[who];
    const auto score = vh::invoke<float>(kGetTemperament, key);
    if (!std::isfinite(score) || score < -100.f || score > 10.f) return -1;
    if (vh::invoke<int>(kGetCondition, key) == kIrredeemable) return 4;
    const int raw = vh::invoke<int>(kGetProfile, key);
    for (int index = 0; index < 4; ++index) {
        if (raw == kCriminalValues[index]) return index;
    }
    return -1;
}

void applyCriminalProfile(int who, int index) {
    if (!criminalAvailable() || !exists(me())) return notify("O perfil criminal precisa do modo história carregado");
    if (index < 0 || index > 4 || readCriminalProfile(who) < 0)
        return notify("O jogo ainda não disponibilizou o perfil desse personagem");

    const auto key = kStoryCharacter[who];
    if (index == 4) {
        vh::invoke<void>(kSetCondition, key, kIrredeemable);
    } else {
        if (vh::invoke<int>(kGetCondition, key) == kIrredeemable)
            vh::invoke<void>(kSetCondition, key, 0);
        vh::invoke<void>(kSetTemperament, key, kCriminalScores[index]);
    }
    const int actual = readCriminalProfile(who);
    if (actual != index) return notify("O jogo ainda não confirmou a alteração");
    const auto message = fmt("%s · %s", kStoryName[who], kCriminalNames[actual]);
    logLine(("LX perfil criminal confirmado: " + message).c_str());
    notify(message);
}

Page criminalPage() {
    static int choiceFor[2] = {};
    Page page{"Jogador", "Perfil criminal", {}};
    if (!criminalAvailable() || !exists(me())) {
        page.rows.push_back(action("Carregue uma partida no modo história", [] { notify("As funções de perfil estão indisponíveis agora"); }));
        return page;
    }
    const std::vector<std::string> profiles(std::begin(kCriminalNames), std::end(kCriminalNames));
    for (int who = 0; who < 2; ++who) {
        const int read = readCriminalProfile(who);
        page.rows.push_back(section(kStoryName[who]));
        if (read < 0) continue;
        choiceFor[who] = read;
        page.rows.push_back(noSave(choice("Perfil", &choiceFor[who], profiles, nullptr,
            [who] { applyCriminalProfile(who, choiceFor[who]); })));
        page.rows.push_back(action("Consultar perfil atual", [who] {
            const int actual = readCriminalProfile(who);
            if (actual < 0) return notify("Perfil indisponível");
            notify(fmt("%s · %s", kStoryName[who], kCriminalNames[actual]));
        }, "Ver"));
    }
    return page;
}

bool physiqueAvailable() {
    return nativeExists(kGetPhysique) && nativeExists(kSetPhysique);
}

void applyPhysique(int who, int field, int value) {
    if (!physiqueAvailable() || !exists(me()) || value < 0 || value > 100) return;
    const auto key = kStoryCharacter[who];
    const int before = vh::invoke<int>(kGetPhysique, key, field);
    if (before < 0 || before > 100) return notify("O jogo ainda não disponibilizou esse atributo");
    vh::invoke<void>(kSetPhysique, key, field, value);
    if (vh::invoke<int>(kGetPhysique, key, field) != value) return notify("O jogo ainda não confirmou a alteração");
    const auto message = fmt("%s · %s %d%%", kStoryName[who], field == kMuscle ? "Músculo" : "Peso", value);
    logLine(("LX academia confirmada: " + message).c_str());
    notify(message);
}

constexpr char kTrainingPageGroup[] = "Níveis de treino";
constexpr const char* kSkillNames[] = {"Força", "Cardio", "Foco"};

std::string trainingSummary(const training::Value& progress, int who, training::Skill skill) {
    return fmt("Nível %d/%d · %d pts", progress.level + 1, training::highest(who, skill) + 1, progress.points);
}

Page trainingSkillPage(int who, training::Skill skill) {
    static int levels[2][3] = {};
    Page page{kTrainingPageGroup, fmt("%s · %s", kStoryName[who], kSkillNames[skill]), {}};
    page.persist = false;
    training::Value progress;
    if (!training::read(who, skill, progress)) {
        page.rows.push_back(section("O personagem ainda não carregou os níveis de treino"));
        return page;
    }

    auto& selected = levels[who][skill];
    selected = progress.level;
    std::vector<std::string> options;
    for (int level = 0; level <= training::highest(who, skill); ++level) {
        options.push_back(std::to_string(level + 1));
    }
    page.rows.push_back(section(trainingSummary(progress, who, skill)));
    page.rows.push_back(noSave(choice("Nível de treino", &selected, std::move(options), nullptr, [who, skill] {
        training::Value actual;
        if (!training::read(who, skill, actual)
            || (actual.level != levels[who][skill] && !training::write(who, skill, {levels[who][skill], 0, 0}))
            || !training::read(who, skill, actual)
            || actual.level != levels[who][skill]) {
            notify("O jogo ainda não confirmou o nível de treino");
            return;
        }
        const auto text = fmt("%s · %s · %s", kStoryName[who], kSkillNames[skill], trainingSummary(actual, who, skill).c_str());
        logLine(("LX treino confirmado: " + text).c_str());
        notify(text);
        bsui::rebuildTop([who, skill] { return trainingSkillPage(who, skill); });
    })));
    if (skill != training::Focus) {
        page.rows.push_back(section(fmt("Treinos neste nível: %d", progress.sessions)));
    }
    return page;
}

Page trainingPage() {
    Page page{kTrainingPageGroup, "Níveis de treino", {}};
    page.persist = false;
    for (int who = 0; who < 2; ++who) {
        page.rows.push_back(section(kStoryName[who]));
        for (auto skill : {training::Strength, training::Cardio, training::Focus}) {
            page.rows.push_back(link(kSkillNames[skill], [who, skill] { return trainingSkillPage(who, skill); }));
        }
    }
    return page;
}

Page fitnessPage() {
    static int picks[2][2] = {};
    Page page{"Jogador", "Academia", {}};
    page.rows.push_back(link("Níveis de treino", trainingPage));
    if (!physiqueAvailable() || !exists(me())) {
        page.rows.push_back(action("Carregue uma partida no modo história", [] { notify("As funções de academia estão indisponíveis agora"); }));
        return page;
    }
    std::vector<std::string> values;
    for (int i = 0; i <= 100; ++i) values.push_back(std::to_string(i) + "%");
    for (int who = 0; who < 2; ++who) {
        page.rows.push_back(section(kStoryName[who]));
        for (int row = 0; row < 2; ++row) {
            const int field = row == 0 ? kMuscle : kWeight;
            const int current = vh::invoke<int>(kGetPhysique, kStoryCharacter[who], field);
            if (current < 0 || current > 100) continue;
            picks[who][row] = current;
            page.rows.push_back(noSave(choice(row == 0 ? "Músculo" : "Peso", &picks[who][row], values, nullptr,
                [who, row, field] { applyPhysique(who, field, picks[who][row]); })));
        }
    }
    return page;
}

extern int g_favPage;
void build() {
    std::vector<std::string> density = floats(kDensity, "x%.2f");
    density[4] = "Normal";

    g_pages.push_back({"Jogador", "Geral", {
        section("Saúde"),
        toggle("Modo deus", &S.god, [](bool on) {
            if (!on) {
                ENTITY::SET_ENTITY_INVINCIBLE(me(), FALSE);
                ENTITY::SET_ENTITY_CAN_BE_DAMAGED(me(), TRUE);
                ENTITY::SET_ENTITY_PROOFS(me(), 0, FALSE);
            }
        }),
        action("Curar", [] { heal(); notify("Curado"); }),
        toggle("Sem ragdoll", &S.noRagdoll, [](bool on) {
            if (on) return;
            ragdollLetGo(me());
            if (g_ragdollHeld.valid() && g_ragdollHeld != me() && exists(g_ragdollHeld)) ragdollLetGo(g_ragdollHeld);
            g_ragdollHeld = Ped{};
        }),
        choice("Vida máxima", &S.maxHealth, {"Normal", "500", "1.000", "5.000"}, [](int i) {
            static const int kHp[] = {0, 500, 1000, 5000};
            if (!i) return;
            PED::SET_PED_MAX_HEALTH(me(), kHp[i]);
            ENTITY::SET_ENTITY_HEALTH(me(), kHp[i], Entity{}, FALSE, FALSE);
        }),
        toggle("Regeneração rápida", &S.fastRegen, [](bool on) { if (!on) PLAYER::SET_PLAYER_HEALTH_RECHARGE_MULTIPLIER(player(), 1.f); }),
        toggle("Fôlego infinito na água", &S.breath, [](bool on) { if (!on) PED::SET_PED_MAX_TIME_UNDERWATER(me(), 10.f); }),
        action("Limpar sangue e roupa molhada", [] { PED::CLEAR_PED_BLOOD_DAMAGE(me()); PED::CLEAR_PED_WETNESS(me()); }, "Limpar"),
        section("Movimento"),
        toggle("Corrida rápida", &S.fastRun, [](bool on) { if (!on) PED::SET_PED_MOVE_RATE_OVERRIDE(me(), 1.0f); }),
        choice("Velocidade da corrida", &S.runRate, floats(kRates, "x%.2f")),
        toggle("Estamina infinita", &S.stamina),
        toggle("Super pulo", &S.superJump),
        toggle("Andar sozinho", &S.autoWalk),
        action("Deitar / levantar", [] { toggleProne(); }, "Deitar"),
        action("Agachar / levantar", [] { toggleCrouch(); }, "Agachar"),
        section("Física"),
        toggle("Congelar", &S.freeze, [](bool on) { if (!on) ENTITY::FREEZE_ENTITY_POSITION(me(), FALSE); }),
        toggle("Sem gravidade", &S.noPedGravity, [](bool on) { if (!on) PED::SET_PED_GRAVITY(me(), TRUE); }),
        action("Lançar para cima", [] { launch(me(), 0.f, 25.f); }),
        section("Polícia"),
        toggle("Nunca procurado", &S.neverWanted, [](bool on) {
            if (on) { S.savedWanted = PLAYER::GET_MAX_WANTED_LEVEL(); PLAYER::SET_MAX_WANTED_LEVEL(0); clearWanted(); }
            else {
                PLAYER::_SET_DISABLE_PLAYER_WANTED_LEVEL(me(), FALSE);
                PLAYER::SET_MAX_WANTED_LEVEL(S.savedWanted > 0 ? S.savedWanted : 5);
            }
        }),
        action("Limpar procurado", [] { clearWanted(); notify("Procurado limpo"); }),
        noSave(choice("Nível de procurado", &S.wanted, {"0", "1", "2", "3", "4", "5"}, nullptr, [] {
            setWanted(S.wanted);
            notify("Procurado: " + std::to_string(PLAYER::GET_PLAYER_WANTED_LEVEL(me())));
        })),
        toggle("Polícia ignora", &S.policeIgnore, [](bool on) { if (!on) PLAYER::SET_POLICE_IGNORE_PLAYER(me(), FALSE); }),
        toggle("Todos ignoram", &S.everyoneIgnore, [](bool on) { if (!on) PLAYER::SET_EVERYONE_IGNORE_PLAYER(me(), FALSE); }),
        section("Aparência e efeitos"),
        toggle("Invisível", &S.invisible, [](bool on) { if (!on) ENTITY::SET_ENTITY_VISIBLE(me(), TRUE); }),
        choice("Transparência", &S.alpha, {"Normal", "75%", "50%", "25%"}, [](int i) {
            static const int kA[] = {255, 191, 128, 64};
            if (i == 0) ENTITY::RESET_ENTITY_ALPHA(me());
            else ENTITY::SET_ENTITY_ALPHA(me(), kA[i], FALSE);
        }),
        toggle("Bêbado", &S.drunk, [](bool on) { PED::_SET_PED_DRUNKNESS(me(), on, 1.0f); }),
        section("Progresso do personagem"),
        link("Perfil criminal", criminalPage),
        link("Academia", fitnessPage),
        section("Dinheiro"),
        noSave(choice("Valor", &g_cashIdx, {"$1.000", "$5.000", "$10.000", "$20.000", "$100.000",
                                                "$1.000.000", "$10.000.000"})),
        withNote(action("Pôr na carteira", [] { money(wallet::Bucket::Wallet, false, kCash[g_cashIdx]); }, "Adicionar"),
                 [] { return moneyText(wallet::Bucket::Wallet); }),
        action("Encher carteira", [] { money(wallet::Bucket::Wallet, true, wallet::kWalletCap); }, "Encher"),
        noSave(choice("Valor no BuckMe", &g_bankIdx, {"$10.000", "$100.000", "$1.000.000", "$10.000.000"})),
        withNote(action("Pôr no BuckMe", [] { money(wallet::Bucket::Bank, false, kBank[g_bankIdx]); }, "Adicionar"),
                 [] { return moneyText(wallet::Bucket::Bank); }),
    }});

    g_pages.push_back({"Jogador", "Armas", {
        section("Armas"),
        link("Pegar armas", weaponsPage, [] { return g_weapons.empty() ? std::string() : std::to_string(g_weapons.size()); }),
        action("Arma na mão", [] {
            uint32_t w = currentWeapon(me());
            validateWeapons();
            for (const Weapon& x : g_weapons)
                if (x.hash == w) return notify(x.name);
            notify(w == joaat("weapon_unarmed") ? std::string("Desarmado") : fmt("0x%08X", w));
        }, "Ver"),
        action("Largar a arma da mão", [] { WEAPON::MAKE_PED_DROP_WEAPON(me(), TRUE, 0, FALSE, FALSE); }, "Largar"),
        action("Guardar a arma (mãos livres)", [] { WEAPON::_HIDE_PED_WEAPONS(me(), 2, TRUE); }, "Guardar"),
        toggle("Manter as armas ao morrer", &S.keepWeapons, [](bool on) { if (!on) WEAPON::SET_PED_DROPS_WEAPONS_WHEN_DEAD(me(), 0, TRUE); }),
        section("Tiros"),
        toggle("Balas mágicas (atravessam paredes)", &S.magicBullets),
        toggle("Um tiro mata", &S.oneShot),
        choice("Efeito do tiro", &S.impact, {"Normal", "Explosivo", "Incendiário", "Teleporte", "Apagar alvo", "Empurrar", "Atira veículos"}),
        toggle("Foco infinito", &S.focus),
        action("Encher o foco", [] { notify(refillFocus() ? "Foco cheio" : "Esse personagem não tem foco agora"); }, "Encher"),
        section("Munição"),
        action("Encher munição", [] { refillAll(); }, "Encher"),
        toggle("Munição infinita", &S.infAmmo),
        toggle("Sem recarregar", &S.noReload, [](bool on) { if (!on) WEAPON::SET_PED_INFINITE_AMMO_CLIP(me(), FALSE); }),
        action("Remover toda a munição", [] { WEAPON::_REMOVE_ALL_PED_AMMO(me()); notify("Munição removida"); }, "Remover"),
    }});

    g_pages.push_back({"Jogador", "Visual", {
        withNote(action("Voltar ao meu personagem", [] {
            post("Voltando ao personagem", [] {
                if (!transformed()) return notify("Você já é o seu personagem");
                notify(restoreOriginal() ? "De volta ao seu personagem" : "Não deu para voltar (veja ViceHook.log)");
            });
        }, "Voltar"), [] {
            if (!transformed()) return std::string("você é você");
            const Model* m = findPed(modelOf(me()));
            return m ? clip(m->label, 20) : std::string();
        }),
        action("Jogar com Jason", [] { playAsStory(kJasonStory, "Jason"); }, "Jogar"),
        action("Jogar com Lucia", [] { playAsStory(kLuciaStory, "Lucia"); }, "Jogar"),
        section("Outro protagonista"),
        action("Trazer para perto", [] { moveProtagonist(true); }, "Trazer"),
        action("Ir até ele", [] { moveProtagonist(false); }, "Ir"),
        section("Trocar de modelo"),
        link("Virar personagem da história", charactersPage),
        link("Virar um NPC", [] { return categoriesPage(true, USE_BECOME, "Virar um NPC"); }),
        section("Visuais do modelo"),
        action("Próximo visual", [] { wearOutfitNumber(0, 1); }, "Trocar"),
        action("Visual anterior", [] { wearOutfitNumber(0, -1); }, "Trocar"),
        link("Vestir esse visual", numberedLooksPage),
        action("Sortear roupa (NPC)", [] { cycleOutfit(1); }, "Sortear"),
        link("Guarda-roupa (Jason e Lucia)", wardrobePage),
        link("Roupa de qualquer NPC", pedWardrobePage),
        link("Body Shape (Jason e Lucia)", bsui::rootPage),
        section("Tirar a roupa"),
        action("Tirar tudo (até a roupa de baixo)", [] { stripMe(); }, "Tirar"),
        toggle("Continuar sem roupa", &S.stayUndressed, [](bool on) { if (on) stripMe(); }),
        toggle("Forçar em NPC sem corpo por baixo", &S.forceStrip),
        action("Vestir de novo", [] { dressMe(); }, "Vestir"),
    }});

    {
        Page an{"Jogador", "Animações", {
            action("Parar a animação", [] { stopAnim(); }, "Parar"),
            noSave(choice("Em quem", &g_animTarget, {"Você", "NPC mais perto", "Todos por perto"})),
            noSave(toggle("Fazer a entrada (sentar, acender...)", &g_animEnter)),
            withNote(action("Repetir a última", [] {
                if (!g_animLast) return notify("Nenhuma animação ainda");
                playAnim(g_animLast, g_animLastName);
            }, "Repetir"), [] { return clip(g_animLastName, 22); }),
            action("Animação aleatória", [] {
                int i = 0;
                for (int t = 0; t < 50; ++t) {
                    i = int((GetTickCount64() * 2654435761ull + t * 40503ull) % kAnimCount);
                    if (kAnims[i].group != 17) break;  // not the animals' ones
                }
                playAnim(kAnims[i].hash, kAnims[i].name);
            }, "Tocar"),
            section("Por tipo"),
        }};
        for (int g = 0; g < int(sizeof(kAnimGroupsPt) / sizeof(kAnimGroupsPt[0])); ++g) {
            int n = 0;
            for (int i = 0; i < kAnimCount; ++i) n += kAnims[i].group == g;
            if (!n) continue;
            an.rows.push_back(link(kAnimGroupsPt[g], [g] {
                std::vector<Item> items;
                for (int i = 0; i < kAnimCount; ++i)
                    if (kAnims[i].group == g) {
                        uint32_t h = kAnims[i].hash;
                        std::string name = kAnims[i].name;
                        items.push_back({name, [h, name] { playAnim(h, name); }, ""});
                    }
                Page sub{"", kAnimGroupsPt[g]};
                addList(sub, items, "Tocar");
                return sub;
            }, [n] { return std::to_string(n); }));
        }
        g_pages.push_back(std::move(an));
    }

    g_pages.push_back({"Veículos", "Criar", {
        link("Por categoria", [] { return categoriesPage(false, USE_SPAWN_VEHICLE, "Veículos"); },
             [] { return g_calibrated ? std::to_string(g_vehOk) : std::string(); }),
        link("Buscar pelo nome", [] { return searchPage(false, USE_SPAWN_VEHICLE); }),
        link("Garagem", garagePage, [] {
            if (!g_garageLoaded) garageLoad();
            return g_garage.empty() ? std::string() : std::to_string(g_garage.size());
        }),
        section("Opções"),
        toggle("Entrar no veículo criado", &S.spawnInside),
        toggle("Apagar o anterior", &S.despawnPrev),
        withNote(action("Apagar veículos criados", [] {
            post("Removendo veículos criados", [] { removeCreatedEntities(g_myVehicles); });
        }, "Apagar"), [] {
            int n = 0;
            for (const Vehicle& v : g_myVehicles) n += exists(v);
            return n ? std::to_string(n) : std::string();
        }),
    }});

    g_pages.push_back({"Veículos", "Veículo", {
        section("Rápido"),
        action("Ligar o motor", [] {
            Vehicle v;
            if (needVehicle(v)) VEHICLE::SET_VEHICLE_ENGINE_ON(v, TRUE, TRUE, FALSE);
        }),
        action("Entrar no veículo mais próximo", [] { enterNearestVehicle(); }, "Entrar"),
        action("Reparar e limpar", [] { repairVehicle(); }, "Reparar"),
        action("Consertar pneus", [] {
            Vehicle v;
            if (needVehicle(v)) for (int t = 0; t < 8; t++) VEHICLE::SET_VEHICLE_TYRE_FIXED(v, t);
        }),
        action("Apagar o fogo", [] { Vehicle v; if (needVehicle(v)) FIRE::STOP_ENTITY_FIRE(v, FALSE, TRUE); }),
        action("Desvirar", [] {
            Vehicle v;
            if (!needVehicle(v)) return;
            Vector3 r = ENTITY::GET_ENTITY_ROTATION(v, 2);
            ENTITY::SET_ENTITY_ROTATION(v, vec(0, 0, r.z), 2, TRUE);
        }),
        action("Destrancar (sem chave)", [] { Vehicle v; if (needVehicle(v)) noKeyUnlock(v), notify("Destrancado: liga sem clonar a chave"); }),
        action("Tornar meu (não roubado)", [] {
            Vehicle v;
            if (!needVehicle(v)) return;
            VEHICLE::SET_VEHICLE_HAS_BEEN_OWNED_BY_PLAYER(v, TRUE);
            VEHICLE::SET_VEHICLE_IS_STOLEN(v, FALSE);
            notify("O veículo é seu");
        }),
        action("Encher o tanque", [] { Vehicle v; if (needVehicle(v)) vh::invoke<void>(0x27AF2B2CB362AC7Bull, v, 1.0f), notify("Tanque cheio"); }, "Encher"),
        section("Proteção"),
        toggle("Indestrutível", &S.vehGod, [](bool on) {
            Vehicle v = vehicle();
            if (!on && v.valid()) {
                ENTITY::SET_ENTITY_INVINCIBLE(v, FALSE);
                VEHICLE::SET_VEHICLE_CAN_BE_VISIBLY_DAMAGED(v, TRUE);
                VEHICLE::SET_VEHICLE_TYRES_CAN_BURST(v, TRUE);
            }
        }),
        toggle("Reparo automático", &S.vehAutoRepair),
        toggle("Pneus à prova de bala", &S.bulletTyres, [](bool on) {
            Vehicle v = vehicle();
            if (v.valid()) VEHICLE::SET_VEHICLE_TYRES_CAN_BURST(v, !on);
        }),
        toggle("Desvirar sozinho", &S.autoFlip),
        toggle("Cinto (nunca cai)", &S.seatbelt, [](bool on) { if (!on) PED::SET_PED_CAN_BE_KNOCKED_OFF_VEHICLE(me(), 0); }),
        toggle("Combustível infinito", &S.infFuel),
        section("Desempenho"),
        choice("Potência do motor", &S.power, floats(kPower, "x%.0f")),     // tickTuning applies and undoes them,
        choice("Velocidade máxima", &S.topSpeed, {"Normal", "+20", "+40", "+80", "+150"}),
        action("Impulso", [] { boost(15.f); }),
        action("Parar na hora", [] { boost(0.f); }),
        toggle("Freio de mão", &S.handbrake, [](bool on) { Vehicle v; if (needVehicle(v)) VEHICLE::SET_VEHICLE_HANDBRAKE(v, on); }),
        section("Voar e gravidade"),
        action("Pular", [] {
            Vehicle v;
            if (needVehicle(v)) launch(v, ENTITY::GET_ENTITY_SPEED(v), 9.f);
        }),
        toggle("Carro voador (San Andreas)", &S.flyCar, [](bool on) { if (!on) g_fly.flying = false; }),
        toggle("Veículo sem gravidade", &S.vehNoGravity, [](bool on) {
            Vehicle v = vehicle();
            if (!on && v.valid()) VEHICLE::SET_VEHICLE_GRAVITY(v, TRUE);
        }),
        section("Piloto automático"),
        action("Dirigir até o waypoint", [] { driveStart(DRIVE_WAYPOINT); }, "Ir"),
        action("Passear pela cidade", [] { driveStart(DRIVE_WANDER); }, "Ir"),
        action("Parar o piloto", [] { driveStop("parado"); }, "Parar"),
        choice("Velocidade do piloto", &S.driveKmh, {"40 km/h", "60 km/h", "80 km/h", "120 km/h", "160 km/h", "200 km/h"},
               [](int) { Vehicle v = vehicle(); if (g_drive != DRIVE_OFF && v.valid()) driveIssue(v); }),
        choice("Jeito de dirigir", &S.driveStyle, {"Cuidadoso", "Normal", "Apressado", "Ignora semáforos"},
               [](int) { Vehicle v = vehicle(); if (g_drive != DRIVE_OFF && v.valid()) driveIssue(v); }),
        section("Tunagem e visual"),
        link("Personalizar (pintura, insulfilm, neon, rodas)", customizePage),
        action("Tunagem máxima", [] { maxTune(); }, "Aplicar"),
        action("Próxima versão de fábrica", [] { cyclePreset(1); }, "Trocar"),
        action("Versão de fábrica anterior", [] { cyclePreset(-1); }, "Trocar"),
        action("Visual aleatório", [] { randomPreset(); }, "Trocar"),
        action("Sujar", [] { Vehicle v; if (needVehicle(v)) VEHICLE::SET_VEHICLE_DIRT_LEVEL(v, 15.f); }),
        toggle("Veículo invisível", &S.vehInvisible, [](bool on) {
            Vehicle v = vehicle();
            if (!on && v.valid()) ENTITY::SET_ENTITY_VISIBLE(v, TRUE);
        }),
        action("Remover rastreadores", [] {
            Vehicle v;
            if (needVehicle(v)) removeTrackers(v), notify("Rastreadores removidos");
        }, "Remover"),
        action("Instalar nitro (experimental)", [] {
            Vehicle v;
            if (needVehicle(v)) fitNitrous(v), notify("Nitro pedido ao jogo; se não aparecer, esta versão não aceita");
        }, "Instalar"),
        section("Portas e vidros"),
        action("Abrir portas", [] {
            Vehicle v;
            if (needVehicle(v)) for (int d = 0; d < 6; d++) VEHICLE::SET_VEHICLE_DOOR_OPEN(v, d, FALSE, FALSE);
        }),
        action("Fechar portas", [] { Vehicle v; if (needVehicle(v)) VEHICLE::SET_VEHICLE_DOORS_SHUT(v, FALSE); }),
        action("Trancar", [] { Vehicle v; if (needVehicle(v)) VEHICLE::SET_VEHICLE_DOORS_LOCKED(v, 2); }),
        action("Abaixar os vidros", [] { Vehicle v; if (needVehicle(v)) VEHICLE::ROLL_DOWN_WINDOWS(v); }),
        action("Subir os vidros", [] { Vehicle v; if (needVehicle(v)) for (int w = 0; w < 8; w++) VEHICLE::ROLL_UP_WINDOW(v, w); }),
        section("Luzes, sirene e rádio"),
        action("Faróis ligados", [] { Vehicle v; if (needVehicle(v)) VEHICLE::SET_VEHICLE_LIGHTS(v, 3); }),
        action("Faróis normais", [] { Vehicle v; if (needVehicle(v)) VEHICLE::SET_VEHICLE_LIGHTS(v, 0); }),
        toggle("Farol alto", &S.fullBeam, [](bool on) { Vehicle v; if (needVehicle(v)) VEHICLE::SET_VEHICLE_FULLBEAM(v, on); }),
        toggle("Pisca-alerta", &g_hazard, [](bool on) {
            Vehicle v;
            if (!needVehicle(v)) return;
            VEHICLE::SET_VEHICLE_INDICATOR_LIGHTS(v, FALSE, on);
            VEHICLE::SET_VEHICLE_INDICATOR_LIGHTS(v, TRUE, on);
        }),
        toggle("Luz interna", &g_interior, [](bool on) {
            Vehicle v;
            if (needVehicle(v)) VEHICLE::SET_VEHICLE_INTERIORLIGHT(v, on);
        }),
        toggle("Alarme", &S.alarm, [](bool on) { Vehicle v; if (needVehicle(v)) VEHICLE::SET_VEHICLE_ALARM(v, on); }),
        toggle("Sirene ligada", &g_siren, [](bool on) {
            Vehicle v;
            if (needVehicle(v)) VEHICLE::SET_VEHICLE_ACT_AS_IF_HAS_SIREN_ON(v, on);
        }),
        toggle("Sirene sem som", &g_muteSiren, [](bool on) {
            Vehicle v;
            if (needVehicle(v)) VEHICLE::SET_VEHICLE_HAS_MUTED_SIRENS(v, on);
        }),
        toggle("Buzina desativada", &g_noHorn, [](bool on) {
            Vehicle v;
            if (needVehicle(v)) AUDIO::SET_HORN_ENABLED(v, !on);
        }),
        action("Próxima música do rádio", [] { AUDIO::SKIP_RADIO_FORWARD(); }, "Pular"),
        section("Destruir"),
        action("Arrancar as portas", [] { Vehicle v; if (needVehicle(v)) for (int d = 0; d < 6; d++) VEHICLE::SET_VEHICLE_DOOR_BROKEN(v, d, FALSE); }),
        action("Estourar os pneus", [] { Vehicle v; if (needVehicle(v)) for (int t = 0; t < 8; t++) VEHICLE::SET_VEHICLE_TYRE_BURST(v, t, TRUE, 1000.f); }),
        action("Explodir", [] { Vehicle v; if (needVehicle(v)) VEHICLE::EXPLODE_VEHICLE(v, TRUE, FALSE, Entity{}); }),
    }});

    Page tp{"Mundo", "Teleporte", {
        action("Para o waypoint", [] { startWaypointTeleport(); }, "Ir"),
        link("Locais do mapa", locationsPage, [] { return std::to_string(kLocationCount); }),
        link("Lojas de veículos", shopsPage, [] { return std::to_string(kShopCount); }),
        action("Voltar para onde estava", [] {
            if (!g_hasLastSpot) return notify("Nenhum teleporte ainda");
            teleportTo(g_lastSpot, false, true);
        }, "Ir"),
        toggle("No-clip  (W/S, Espaço/Ctrl, Shift)", &S.noclip, [](bool on) { if (!on) stopNoclip(); }),
        section("Passos"),
        action("5 m à frente", [] { step(5, 0); }, "Ir"),
        action("5 m para cima", [] { step(0, 5); }, "Ir"),
        action("5 m para baixo", [] { step(0, -5); }, "Ir"),
        section("Posições salvas"),
    }};
    for (Row& r : tp.rows)  // no-clip: not from a profile
        if (r.flag == &S.noclip) r.persist = false;
    for (int i = 0; i < 3; i++) {
        std::string n = std::to_string(i + 1);
        tp.rows.push_back(action("Salvar posição " + n, [i, n] {
            g_slots[i] = coords(mover());
            g_slotSet[i] = true;
            notify("Posição " + n + " salva");
        }, "Salvar"));
        tp.rows.push_back(action("Ir para a posição " + n, [i, n] {
            if (!g_slotSet[i]) return notify("Posição " + n + " vazia");
            teleportTo(g_slots[i], false);
        }, "Ir"));
    }
    g_pages.push_back(std::move(tp));

    g_pages.push_back({"Mundo", "NPCs", {
        link("Criar NPC", [] { return categoriesPage(true, USE_SPAWN_PED, "Criar NPC"); },
             [] { return g_calibrated ? std::to_string(g_pedOk) + (g_pedNext < kPedCount ? "…" : "") : std::string(); }),
        link("Trazer personagem da história", bringPage),
        toggle("Apagar o anterior", &S.pedDespawnPrev),
        withNote(action("Apagar NPCs criados", [] {
            post("Removendo NPCs criados", [] { removeCreatedEntities(g_myPeds); });
        }, "Apagar"), [] {
            int n = 0;
            for (const Ped& p : g_myPeds) n += exists(p);
            return n ? std::to_string(n) : std::string();
        }),
        section("Aparência do NPC"),
        noSave(choice("Em quem", &g_looksTarget, {"Último criado", "NPC mais perto"})),
        action("Próximo visual", [] { npcLook(1); }, "Trocar"),
        action("Visual anterior", [] { npcLook(-1); }, "Trocar"),
        section("Guarda-costas"),
        link("Contratar guarda-costas", [] { return categoriesPage(true, USE_GUARD, "Guarda-costas"); }),
        withNote(action("Dispensar todos", [] {
            post("Dispensando guarda-costas", [] { removeCreatedEntities(g_guards); });
        }, "Dispensar"), [] { return g_guards.empty() ? std::string() : std::to_string(g_guards.size()); }),
        action("Trazer para perto", [] {
            int i = 0;
            for (Ped& g : g_guards) teleport(g, offset(me(), float(i % 3 - 1) * 1.5f, -2.f - float(i / 3), 0)), i++;
        }, "Trazer"),
        section("NPCs por perto (60 m)"),
        choice("Atitude dos NPCs", &g_npcMood, {"Normal", "Pacífico", "Profissional", "Hostil", "Insano"}, [](int) { applyMoodNearby(); }),
        action("Mãos para cima", [] { forNearbyPeds(60.f, [](const Ped& p) { TASK::TASK_HANDS_UP(p, 8000, me(), -1, 0); }); }),
        action("Atacar você", [] { forNearbyPeds(60.f, [](const Ped& p) { TASK::TASK_COMBAT_PED(p, me(), 0, 0, 0, 0); }); }),
        action("Andar à toa", [] { forNearbyPeds(60.f, [](const Ped& p) { TASK::TASK_WANDER_STANDARD(p, 10.f, 10); }); }),
        action("Matar", [] { forNearbyPeds(60.f, [](const Ped& p) { ENTITY::SET_ENTITY_HEALTH(p, 0, me(), FALSE, FALSE); }); }),
        action("Apagar", [] {
            post("Removendo NPCs próximos", [] {
                const Ped ped = me();
                if (!playerReady(ped) || !vspawn::ownerReady() || !playerReady(ped))
                    return notify("O jogo ainda não liberou a remoção");
                int n = 0;
                forNearbyPeds(60.f, [&n](const Ped& p) { n += deleteEntity(p); });
                notify(fmt("%d apagados", n));
            });
        }, "Apagar"),
    }});

    std::vector<std::string> weathers;
    for (const WeatherDef& w : kWeatherDefs) weathers.push_back(w.label);
    g_pages.push_back({"Mundo", "Tempo e clima", {
        section("Hora"),
        action("Hora +1", [] { addHours(1); }),
        action("Hora -1", [] { addHours(-1); }),
        action("Manhã (07:00)", [] { CLOCK::SET_CLOCK_TIME(7, 0, 0, FALSE); }),
        action("Meio-dia (12:00)", [] { CLOCK::SET_CLOCK_TIME(12, 0, 0, FALSE); }),
        action("Pôr do sol (19:00)", [] { CLOCK::SET_CLOCK_TIME(19, 0, 0, FALSE); }),
        action("Meia-noite (00:00)", [] { CLOCK::SET_CLOCK_TIME(0, 0, 0, FALSE); }),
        toggle("Congelar relógio", &S.clockFrozen, [](bool on) {
            const bool queued = post("Ajustando o relógio", [on] {
                if (S.clockFrozen != on) return;
                if (vspawn::ownerReady() && worldReady()) {
                    if (S.clockFrozen == on) CLOCK::PAUSE_CLOCK(on ? TRUE : FALSE, FALSE);
                } else if (S.clockFrozen == on) {
                    S.clockFrozen = !on;
                    notify("O jogo ainda não liberou o relógio");
                }
            });
            if (!queued) S.clockFrozen = !on;
        }),
        toggle("Seguir o relógio do PC", &S.clockSync),
        choice("Velocidade do jogo", &S.timeScale, {"Normal", "x0.75", "x0.50", "x0.25"},
               [](int i) { if (i == 0) MISC::SET_TIME_SCALE(1.0f); }),
        section("Clima"),
        choice("Clima", &S.weather, weathers, [](int i) { applyWeather(i); }, [] { applyWeather(S.weather); }),
        toggle("Manter este clima", &S.holdWeather, [](bool on) {
            freezeWeather(on);
            if (on && !g_weatherHash) applyWeather(S.weather);
        }),
        choice("Chuva", &S.rain, {"O clima decide", "Nenhuma", "Garoa", "Fraca", "Chuva", "Forte"}, [](int i) { applyRain(i); }),
        choice("Vento", &S.wind, {"O clima decide", "Calmo", "Brisa", "Ventando", "Forte", "Vendaval"},
               [](int i) { if (i) MISC::SET_WIND_SPEED(kWind[i]); }),
        choice("Neve", &S.snow, {"Desligada", "Flocos", "Leve", "Média", "Forte", "Nevasca"}, [](int i) { applySnow(i); }),
        action("Relâmpago", [] { MISC::FORCE_LIGHTNING_FLASH(); }, "Agora"),
        action("Clima do jogo de volta", [] {
            S.holdWeather = false;
            S.rain = S.snow = S.wind = 0;
            timecycleClear();
            if (float* lvl = snowLevelPtr()) *lvl = -0.01f;
            releaseWeather();
            notify("Clima normal");
        }, "Voltar"),
    }});

    g_pages.push_back({"Mundo", "Mundo", {
        section("Tráfego e pedestres"),
        choice("Tráfego", &S.traffic, density),
        choice("Pedestres", &S.peds, density),
        toggle("Tráfego agressivo", &S.aggroTraffic),
        toggle("Tráfego sem gravidade", &S.trafficNoGravity),
        toggle("Sem polícia aleatória", &S.noCops, [](bool on) { if (!on) PED::SET_CREATE_RANDOM_COPS(TRUE); }),
        toggle("Sem trens", &S.noTrains, [](bool on) { if (!on) VEHICLE::SET_RANDOM_TRAINS(TRUE); }),
        toggle("Sem barcos", &S.noBoats, [](bool on) { if (!on) VEHICLE::SET_RANDOM_BOATS(TRUE); }),
        toggle("Pedestres fogem de você", &S.fleePeds),
        section("Caos"),
        toggle("Caos (todos brigam)", &S.riot),
        toggle("Qualquer um pode morrer", &S.anyoneDies),
        action("Explosão à frente", [] { FIRE::ADD_EXPLOSION(offset(me(), 0, 12, 0), 2, 1.0f, TRUE, FALSE, 1.0f); }),
        section("Ambiente"),
        choice("Gravidade", &S.gravity, {"Normal", "Baixa", "Muito baixa", "Nenhuma"},
               [](int i) { MISC::SET_GRAVITY_LEVEL(i); }),
        toggle("Apagão (luzes da cidade)", &S.blackout, [](bool on) { if (!on) GRAPHICS::_DISABLE_FAR_ARTIFICIAL_LIGHTS(FALSE); }),
        section("Limpar"),
        action("Limpar a área (60 m)", [] {
            post("Limpando a área", [] {
                const Ped ped = me();
                if (!playerReady(ped) || !vspawn::ownerReady() || !playerReady(ped))
                    return notify("O jogo ainda não liberou a remoção");
                notify(fmt("Área limpa: %d removidos", clearArea(60.f)));
            });
        }, "Limpar"),
        toggle("Manter a área limpa", &S.keepClear),
        section("Mapa, portas e missões"),
        action("Revelar o mapa", [] { revealMap(); }, "Revelar"),
        action("Destrancar portas por perto (10 m)", [] {
            const int n = unlockDoors(coords(me()), 10.f);
            notify(n ? fmt("%d portas destrancadas", n) : std::string("Nenhuma porta trancada por perto"));
        }, "Destrancar"),
        toggle("Destrancar portas ao chegar perto", &S.autoDoors),
        toggle("Pular a tela de falha", &S.skipFail),
        action("Pular etapa da missão", [] { missionCommand(missions::SKIP_STAGE, "Etapa pulada"); }, "Passar"),
        action("Reiniciar a etapa", [] { missionCommand(missions::RESTART_STAGE, "Etapa reiniciada"); }, "Reiniciar"),
        action("Reiniciar a missão", [] { missionCommand(missions::RESTART_MISSION, "Missão reiniciada"); }, "Reiniciar"),
        action("Sair da missão", [] { missionCommand(missions::QUIT_MISSION, "Missão encerrada"); }, "Sair"),
    }});

    g_pages.push_back({"Outros", "Tela", {
        section("ESP"),
        toggle("ESP de NPCs", &S.espPeds),
        toggle("ESP de animais", &S.espAnimals),
        toggle("ESP de veículos", &S.espVehicles),
        toggle("Caixas", &S.espBoxes),
        toggle("Linhas até eles", &S.espLines),
        choice("Distância do ESP", &S.espRange, {"50 m", "100 m", "200 m"}),
        section("Câmera e efeitos"),
        toggle("Campo de visão", &S.fovOn, [](bool on) {
            if (on && !fov::available()) {
                S.fovOn = false;
                notify("Campo de visão: " + fov::g_why);
            }
        }),
        choice("Abertura da câmera", &S.fovPct, {"80%", "100%", "120%", "140%", "160%", "180%", "200%"}),
        choice("Filtro de tela", &S.filter, {"Nenhum", "Neon", "Rosa", "Hora dourada", "Synthwave", "Escuro", "Filme antigo",
                                             "Visão noturna"}, [](int i) {
            if (i) timecycle(kFilters[i], 1.0f);
            else timecycleClear();
        }),
        action("Limpar efeitos de tela", [] { GRAPHICS::CLEAR_TIMECYCLE_MODIFIER(); }, "Limpar"),
        action("Parar tremor da câmera", [] { CAM::STOP_GAMEPLAY_CAM_SHAKING(TRUE); }, "Parar"),
        section("Informações"),
        noSave(toggle("Marca d'água", &C.watermark, [](bool) { saveConfig(); })),
        toggle("Mostrar posição", &S.showCoords),
        toggle("Velocímetro", &S.showSpeed),
        toggle("Relógio do jogo", &S.showClock),
        action("Minha posição", [] {
            Vector3 p = coords(mover());
            notify(fmt("%.2f %.2f %.2f", p.x, p.y, p.z));
        }, "Mostrar"),
    }});

    Page lx{"Outros", "Motor LX", {}};
    lx.persist = false;  // the engine keeps these, in its settings.ini
    if (lxengine::path().empty()) {
        lx.rows.push_back(section("Este motor não aceita mudanças pelo menu"));
    } else {
        lxengine::refresh();
        for (size_t i = 0; i < lxengine::options().size(); i++) {
            lxengine::Option& o = lxengine::options()[i];
            if (i == 0) lx.rows.push_back(section("Campo de visão por câmera"));
            if (i == 4) lx.rows.push_back(section("Mundo (menos alivia o processador)"));
            std::vector<std::string> shown = o.values;
            shown[0] = "Padrão do jogo";
            lx.rows.push_back(noSave(choice(o.label, &o.chosen, shown, [&o](int v) {
                if (!lxengine::write(o.key, o.values[size_t(v)])) notify("Não deu para gravar settings.ini");
            })));
        }
    }
    g_pages.push_back(std::move(lx));

    g_favPage = int(g_pages.size());
    g_pages.push_back({"Outros", "Favoritos", {}});

    std::vector<std::string> positions;
    for (const Pos& p : kPositions) positions.push_back(p.name);
    Page cfg{"Outros", "Configuração", {
        section("Menu"),
        choice("Idioma / Language", &C.lang, {"English", "Português"}, [](int i) { i18n::g_lang = i; saveConfig(); }),
        choice("Tecla para abrir", &C.key, {kKeyNames, kKeyNames + kKeyCount}, [](int) { saveConfig(); }),
        choice("Tamanho", &C.scale, {"80%", "90%", "100%", "115%", "130%"}, [](int) { saveConfig(); }),
        choice("Posição", &C.pos, positions, [](int i) {
            if (kPositions[i].x >= 0) C.px = kPositions[i].x, C.py = kPositions[i].y;
            saveConfig();
        }),
        section("Perfil"),
        choice("Perfil", &C.profile, {"1", "2", "3"}, [](int) { saveConfig(); }),
        action("Salvar as opções no perfil", [] { saveProfile(C.profile); }, "Salvar"),
        action("Carregar o perfil", [] { loadProfile(C.profile, false); }, "Carregar"),
        toggle("Carregar perfil ao iniciar", &C.autoload, [](bool) { saveConfig(); }),
        toggle("Lembrar opções seguras", &C.remember, [](bool on) {
            saveConfig();
            if (!on) DeleteFileW(rememberPath().c_str());
            else g_rememberedNow.clear();  // written again on the next check
        }),
        action("Opções de volta ao padrão", [] { resetAll(); }, "Restaurar"),
        section("Teclas de atalho"),
        withNote(link("Teclas definidas", [] {
            Page b{"", "Teclas de atalho"};
            b.persist = false;
            b.rows.push_back(section("B numa opção liga uma tecla"));
            for (const auto& kv : g_binds) {
                const Row* r = findTopRow(kv.first);
                const std::string key = kv.first;
                b.rows.push_back(noSave(action((r ? r->label : key), [key] {
                    removeBind(key);
                    notify("Tecla tirada");
                }, "Tirar")));
                b.rows.back().note = [vk = kv.second] { return keyName(vk); };
            }
            if (g_binds.empty()) b.rows.push_back(section("Nenhuma tecla ainda"));
            return b;
        }), [] { return g_binds.empty() ? std::string() : std::to_string(g_binds.size()); }),
        action("Tirar todas as teclas", [] { g_binds.clear(); saveBinds(); notify("Teclas tiradas"); }, "Tirar"),
    }};
    cfg.persist = false;
    g_pages.push_back(std::move(cfg));

    // Every box has a title above it (uniform look): the main pages whose rows don't start with one get one.
    for (Page& p : g_pages) {
        if (p.rows.empty() || p.rows[0].kind == SECTION || p.name == "Favoritos") continue;
        const std::string t = p.name == "Visual" ? "Personagem" : p.name == "Criar" ? "Criar veículo" : p.name == "Teleporte" ? "Ir para"
                            : p.name == "NPCs" ? "Criar NPC" : p.name;
        p.rows.insert(p.rows.begin(), section(t));
    }
    for (Page& p : g_pages)
        for (Row& r : p.rows) {
            if (r.kind == TOGGLE) r.def = *r.flag, r.anim = *r.flag ? 1.f : 0.f;
            if (r.kind == CHOICE) r.def = *r.value;
        }
}

// ---------------------------------------------------------------------------------------------------
// Input: keys arrive from ViceHook's keyboard handler (window thread); the script takes them
// ---------------------------------------------------------------------------------------------------
enum Key { K_NONE, K_OPEN, K_UP, K_DOWN, K_LEFT, K_RIGHT, K_SELECT, K_BACK, K_FAV, K_BIND, K_COUNT };
volatile LONG g_pressed[K_COUNT];
std::atomic_bool g_held[K_COUNT];
std::atomic_bool g_rbHeld;
std::atomic_bool g_padUpOpens;

Key keyOf(DWORD vk) {
    // Home opens it too, whatever key is chosen: a way in if that key is taken in game.
    if (int(vk) == g_openKey.load(std::memory_order_relaxed) || vk == VK_HOME) return K_OPEN;
    switch (vk) {
        case VK_UP: case VK_NUMPAD8: case VK_GAMEPAD_DPAD_UP: return K_UP;
        case VK_DOWN: case VK_NUMPAD2: case VK_GAMEPAD_DPAD_DOWN: return K_DOWN;
        case VK_LEFT: case VK_NUMPAD4: case VK_GAMEPAD_DPAD_LEFT: return K_LEFT;
        case VK_RIGHT: case VK_NUMPAD6: case VK_GAMEPAD_DPAD_RIGHT: return K_RIGHT;
        case VK_RETURN: case VK_NUMPAD5: case VK_GAMEPAD_A: return K_SELECT;
        case VK_BACK: case VK_NUMPAD0: case VK_GAMEPAD_B: return K_BACK;
        case 'F': case VK_GAMEPAD_Y: return K_FAV;
        case 'B': return K_BIND;
        default: return K_NONE;
    }
}

// Key binds: a key that switches a toggle or runs an action of the main pages, from anywhere (menu open or not).
// B on a row asks for the key; Esc cancels, Backspace removes it. Kept in menu.ini [teclas].
volatile LONG g_bindCapture;       // 1: the next key pressed is the bind
volatile LONG g_bindVk;            // that key
std::atomic_bool g_boundVk[256];  // read on the window thread
std::mutex g_bindLock;
std::vector<DWORD> g_bindFired;    // keys pressed that have a bind, for the script

void onKey(DWORD vk, WORD, BYTE, BOOL, BOOL, BOOL wasDown, BOOL isUpNow) {
    if (vk == VK_GAMEPAD_RIGHT_SHOULDER) g_rbHeld = !isUpNow;
    if (InterlockedCompareExchange(&g_bindCapture, 0, 0) && !g_typing) {
        if (!isUpNow && !wasDown) InterlockedExchange(&g_bindVk, LONG(vk)), InterlockedExchange(&g_bindCapture, 0);
        return;
    }
    if (!isUpNow && !wasDown && !g_typing && vk < 256 && g_boundVk[vk] && !(g_open && keyOf(vk) != K_NONE)) {
        std::lock_guard<std::mutex> l(g_bindLock);
        if (g_bindFired.size() < 16) g_bindFired.push_back(vk);
    }
    if (g_typing) {
        // Typing in a search box: the keyboard doesn't reach the game meanwhile (blockGameInput).
        if (isUpNow) return;
        char c = 0;
        if (vk >= 'A' && vk <= 'Z') c = char(vk - 'A' + 'a');
        else if (vk >= '0' && vk <= '9') c = char(vk);
        else if (vk >= VK_NUMPAD0 && vk <= VK_NUMPAD9) c = char('0' + vk - VK_NUMPAD0);
        else if (vk == VK_SPACE || vk == VK_OEM_MINUS || vk == VK_SUBTRACT) c = ' ';
        else if (vk == VK_BACK) c = '\b';
        else if (vk == VK_RETURN || vk == VK_ESCAPE || int(vk) == g_openKey.load(std::memory_order_relaxed) || vk == VK_HOME) c = '\n';
        if (c) {
            std::lock_guard<std::mutex> l(g_typeLock);
            if (g_typed.size() < 256) g_typed += c;
        }
        return;
    }
    Key k = keyOf(vk);
    if (vk == VK_GAMEPAD_DPAD_UP) {
        if (!isUpNow && !wasDown) g_padUpOpens = g_rbHeld.load();
        if (isUpNow ? g_padUpOpens.exchange(false) : g_padUpOpens.load()) k = K_OPEN;
    }
    if (k == K_NONE) return;
    g_held[k] = !isUpNow;
    if (!isUpNow && !wasDown) InterlockedExchange(&g_pressed[k], 1);
}

ULONGLONG g_repeatAt[K_COUNT];
bool take(Key k) {
    if (InterlockedExchange(&g_pressed[k], 0)) {
        g_repeatAt[k] = GetTickCount64() + 350;
        return true;
    }
    if (g_held[k] && k >= K_UP && k <= K_RIGHT && GetTickCount64() >= g_repeatAt[k]) {
        g_repeatAt[k] = GetTickCount64() + 70;
        return true;
    }
    return false;
}

void setOpen(bool open) {
    g_open = open;
    if (open) lxengine::refresh();  // the F10 menu writes the same file
    if (!open) g_typing = false;
    mouse::setCapture(open);
}

bool selectable(const Row& r) { return r.kind != SECTION; }

void moveCursor(int dir) {
    Page& p = view();
    int n = int(p.rows.size());
    if (!n) return;
    p.follow = true;
    for (int i = 0; i < n; i++) {
        p.cursor = (p.cursor + dir + n) % n;
        if (selectable(p.rows[p.cursor])) return;
    }
    p.cursor = -1;
}

void fixCursor() {
    Page& p = view();
    if (p.cursor < 0 || p.cursor >= int(p.rows.size()) || !selectable(p.rows[p.cursor])) {
        p.cursor = -1;
        moveCursor(1);
    }
}

// Every box of rows has a title above it: a page whose rows don't start with one gets one (uniform look).
void ensureHeader(Page& p, const std::string& title) {
    if (p.rows.empty() || p.rows[0].kind == SECTION) return;
    p.rows.insert(p.rows.begin(), section(title.empty() ? p.name : title));
    if (p.cursor >= 0) ++p.cursor;
}

void openPage(Page p) {
    // A list with nothing to pick (only its notice) doesn't open: the notice shows and you stay where you are.
    // Opening it left the cursor nowhere, and an Enter pressed there reopened it from the page behind, again and again.
    if (std::none_of(p.rows.begin(), p.rows.end(), [](const Row& r) { return selectable(r); })) {
        notify(p.rows.empty() ? std::string("Nada aqui") : p.rows.back().label);
        return;
    }
    ensureHeader(p, "");
    g_stack.push_back(std::move(p));
    g_inRows = true;
    fixCursor();
}

void goBack() {
    g_typing = false;
    if (!g_stack.empty()) g_stack.pop_back();
    else g_inRows = false;
}

void startTyping() {
    g_typing = true;
    std::lock_guard<std::mutex> l(g_typeLock);
    g_typed.clear();
}

void activate(Row& r) {
    if (r.kind == ACTION || r.kind == TOGGLE || r.kind == CHOICE)
        logLine(("LX F5: selecionado " + r.label).c_str());
    switch (r.kind) {
        case TOGGLE: {
            if (!r.flag) break;
            *r.flag = !*r.flag;
            const auto onToggle = r.onToggle;
            if (onToggle) onToggle(*r.flag);
            break;
        }
        case CHOICE:
            if (r.act) {
                const auto run = r.act;
                run();
            } else {
                if (!r.value || r.options.empty()) break;
                const int count = int(r.options.size());
                *r.value = (std::clamp(*r.value, 0, count - 1) + 1) % count;
                const auto onChoice = r.onChoice;
                if (onChoice) onChoice(*r.value);
            }
            break;
        case ACTION: {
            const auto run = r.act;
            if (run) run();
            break;
        }
        case LINK: {
            const auto open = r.open;
            if (open) openPage(open());
            break;
        }
        case INPUT:
            startTyping();
            break;
        default:
            break;
    }
}

void stepChoice(Row& r, int dir) {
    if (r.kind != CHOICE || !r.value || r.options.empty()) return;
    const int m = int(r.options.size());
    *r.value = (std::clamp(*r.value, 0, m - 1) + dir + m) % m;
    const auto onChoice = r.onChoice;
    if (onChoice) onChoice(*r.value);
}

// Search every option of every page by its shown name (the top bar's search box).
Page menuSearchPage() {
    Page p{"", "Buscar"};
    p.persist = false;
    const std::string q = lower(g_search.text);
    p.rows.push_back(section(q.empty() ? "Digite parte do nome de uma opção" : "Resultados"));
    if (q.empty()) return p;
    int n = 0;
    for (int i = 0; i < int(g_pages.size()) && n < 80; ++i) {
        if (i == g_favPage) continue;
        for (const Row& r : g_pages[i].rows) {
            if (r.kind == SECTION || r.kind == INPUT) continue;
            if (lower(T(r.label)).find(q) == std::string::npos && lower(r.label).find(q) == std::string::npos) continue;
            Row c = r;
            c.persist = false;
            c.favKey = g_pages[i].name + "/" + r.label;
            p.rows.push_back(std::move(c));
            if (++n >= 80) break;
        }
    }
    if (!n) p.rows.push_back(section("Nada encontrado"));
    return p;
}

void openMenuSearch() {
    if (!(g_search.menu && !g_stack.empty() && g_stack.back().name == "Buscar")) {
        g_search = {"", false, USE_SPAWN_VEHICLE, true};
        g_stack.clear();
        openPage(menuSearchPage());
    }
    startTyping();
}

// Typing rebuilds the search page as you go.
void handleTyping() {
    std::string typed;
    {
        std::lock_guard<std::mutex> l(g_typeLock);
        typed.swap(g_typed);
    }
    bool changed = false;
    for (char c : typed) {
        if (c == '\n') {
            g_typing = false;
            break;
        }
        if (c == '\b') {
            if (!g_search.text.empty()) g_search.text.pop_back(), changed = true;
        } else if (g_search.text.size() < 24) {
            g_search.text += c;
            changed = true;
        }
    }
    if (!changed || g_stack.empty()) return;
    if (g_search.menu) {
        g_stack.back() = menuSearchPage();
        g_stack.back().cursor = g_stack.back().rows.size() > 1 ? 1 : -1;
        return;
    }
    g_stack.back() = searchPage(g_search.peds, g_search.use, g_search.scope);
    g_stack.back().cursor = 0;
}

// ---- favourites (an idea from ViceX; our own code): F on a row pins it to the Favoritos page ----
std::vector<std::string> g_favKeys;
std::map<std::string, Row> g_favRows;  // pinned this session (rows of sub-pages, which can't be found again later)
int g_favPage = -1;

const Row* findTopRow(const std::string& key) {
    for (int i = 0; i < int(g_pages.size()); ++i) {
        if (i == g_favPage) continue;
        for (const Row& r : g_pages[i].rows)
            if (g_pages[i].name + "/" + r.label == key) return &r;
    }
    return nullptr;
}

void rebuildFavs() {
    if (g_favPage < 0) return;
    Page& f = g_pages[g_favPage];
    f.rows.clear();
    for (const std::string& k : g_favKeys) {
        const Row* r = findTopRow(k);
        auto it = g_favRows.find(k);
        if (!r && it != g_favRows.end()) r = &it->second;
        if (!r) continue;
        Row c = *r;
        c.persist = false;
        c.favKey = k;
        f.rows.push_back(std::move(c));
    }
    if (f.rows.empty()) f.rows.push_back(section("Aperte F (ou Y no controle) numa opção para fixá-la aqui"));
    if (f.cursor >= int(f.rows.size())) f.cursor = -1;
}

void saveFavs() {
    WritePrivateProfileStringW(L"favoritos", nullptr, nullptr, g_ini.c_str());  // the section, emptied
    for (size_t i = 0; i < g_favKeys.size(); ++i)
        WritePrivateProfileStringW(L"favoritos", (L"f" + std::to_wstring(i)).c_str(), wide(g_favKeys[i]).c_str(), g_ini.c_str());
}

void loadFavs() {
    g_favKeys.clear();
    for (int i = 0; i < 64; ++i) {
        wchar_t buf[256] = {};
        GetPrivateProfileStringW(L"favoritos", (L"f" + std::to_wstring(i)).c_str(), L"", buf, 256, g_ini.c_str());
        if (!buf[0]) break;
        g_favKeys.push_back(gfx::utf8(buf));
    }
    rebuildFavs();
}

void toggleFav() {
    Page& p = view();
    if (p.cursor < 0 || p.cursor >= int(p.rows.size())) return;
    const Row& r = p.rows[p.cursor];
    if (r.kind == SECTION || r.kind == INPUT) return;
    const std::string key = r.favKey.empty() ? p.name + "/" + r.label : r.favKey;
    auto it = std::find(g_favKeys.begin(), g_favKeys.end(), key);
    if (it != g_favKeys.end()) {
        g_favKeys.erase(it);
        g_favRows.erase(key);
        notify("Tirado dos favoritos: " + r.label);
    } else {
        if (g_favKeys.size() >= 64) return notify("Favoritos cheios (64)");
        g_favKeys.push_back(key);
        g_favRows[key] = r;
        notify("Nos favoritos: " + r.label);
    }
    saveFavs();
    rebuildFavs();
}

std::string g_bindTarget;

std::string keyName(int vk) {
    wchar_t b[64] = {};
    UINT sc = MapVirtualKeyW(UINT(vk), MAPVK_VK_TO_VSC);
    const bool ext = vk == VK_INSERT || vk == VK_DELETE || vk == VK_HOME || vk == VK_END || vk == VK_PRIOR || vk == VK_NEXT ||
                     (vk >= VK_LEFT && vk <= VK_DOWN) || vk == VK_DIVIDE || vk == VK_RCONTROL || vk == VK_RMENU;
    if (sc && GetKeyNameTextW(LONG(sc << 16) | (ext ? (1 << 24) : 0), b, 64) > 0) return gfx::utf8(b);
    if (vk >= VK_GAMEPAD_A && vk <= 0xDF) return fmt("Pad %d", vk);
    return fmt("Tecla %d", vk);
}
std::string bindOf(const std::string& key) {
    for (const auto& b : g_binds)
        if (b.first == key) return keyName(b.second);
    return std::string();
}
void saveBinds() {
    WritePrivateProfileStringW(L"teclas", nullptr, nullptr, g_ini.c_str());
    for (size_t i = 0; i < g_binds.size(); ++i)
        WritePrivateProfileStringW(L"teclas", (L"k" + std::to_wstring(i)).c_str(),
                                   wide(std::to_string(g_binds[i].second) + "|" + g_binds[i].first).c_str(), g_ini.c_str());
    for (auto& v : g_boundVk) v = false;
    for (const auto& b : g_binds)
        if (b.second > 0 && b.second < 256) g_boundVk[b.second] = true;
}
void loadBinds() {
    g_binds.clear();
    for (int i = 0; i < 64; ++i) {
        wchar_t buf[300] = {};
        GetPrivateProfileStringW(L"teclas", (L"k" + std::to_wstring(i)).c_str(), L"", buf, 300, g_ini.c_str());
        if (!buf[0]) break;
        const std::string v = gfx::utf8(buf);
        const size_t bar = v.find('|');
        if (bar == std::string::npos) continue;
        const int vk = atoi(v.substr(0, bar).c_str());
        if (vk > 0 && vk < 256) g_binds.push_back({v.substr(bar + 1), vk});
    }
    saveBinds();
}
void removeBind(const std::string& key) {
    g_binds.erase(std::remove_if(g_binds.begin(), g_binds.end(), [&](const auto& b) { return b.first == key; }), g_binds.end());
    saveBinds();
}
bool reservedKey(int vk) {
    return vk == kKeys[C.key] || vk == VK_HOME || vk == VK_INSERT || vk == VK_OEM_3 || vk == VK_RETURN || vk == VK_ESCAPE || vk == VK_BACK || vk == VK_UP ||
           vk == VK_DOWN || vk == VK_LEFT || vk == VK_RIGHT || vk == 'F' || vk == 'B' || vk == VK_LBUTTON || vk == VK_RBUTTON;
}
void startBind() {
    Page& p = view();
    if (p.cursor < 0 || p.cursor >= int(p.rows.size())) return;
    const Row& r = p.rows[p.cursor];
    if (r.kind != TOGGLE && r.kind != ACTION) return notify("Teclas só em opções de ligar ou de clicar");
    const std::string key = r.favKey.empty() ? p.name + "/" + r.label : r.favKey;
    if (!findTopRow(key)) return notify("Teclas só nas opções das abas principais");
    g_bindTarget = key;
    InterlockedExchange(&g_bindVk, 0);
    InterlockedExchange(&g_bindCapture, 1);
    notify("Aperte a tecla para " + T(r.label) + " (Esc cancela, Backspace tira)");
}
// The script: a key captured for a bind, and bound keys pressed.
void tickBinds() {
    if (!g_bindTarget.empty() && !g_bindCapture) {
        const int vk = int(InterlockedExchange(&g_bindVk, 0));
        const std::string key = g_bindTarget;
        g_bindTarget.clear();
        const Row* r = findTopRow(key);
        const std::string name = r ? T(r->label) : key;
        if (vk == VK_ESCAPE) notify("Tecla não alterada");
        else if (vk == VK_BACK) removeBind(key), notify("Tecla tirada de " + name);
        else if (vk <= 0 || vk >= 256 || reservedKey(vk)) notify("Essa tecla é do menu: escolha outra");
        else {
            g_binds.erase(std::remove_if(g_binds.begin(), g_binds.end(), [&](const auto& b) { return b.first == key || b.second == vk; }),
                          g_binds.end());
            g_binds.push_back({key, vk});
            saveBinds();
            notify(keyName(vk) + ": " + name);
        }
        for (auto& pr : g_pressed) InterlockedExchange(&pr, 0);
    }
    std::vector<DWORD> fired;
    {
        std::lock_guard<std::mutex> l(g_bindLock);
        fired.swap(g_bindFired);
    }
    for (DWORD vk : fired)
        for (const auto& b : g_binds) {
            if (b.second != int(vk)) continue;
            Row* r = const_cast<Row*>(findTopRow(b.first));
            if (!r) continue;
            if (r->kind == TOGGLE) {
                activate(*r);
                notify(T(r->label) + (*r->flag ? T(": ligado") : T(": desligado")));
            } else if (r->kind == ACTION) {
                activate(*r);
            }
        }
}

void handleInput() {
    tickBinds();
    if (take(K_OPEN)) setOpen(!g_open);
    if (!g_open) {
        for (auto& p : g_pressed) InterlockedExchange(&p, 0);
        return;
    }
    if (g_typing) {
        handleTyping();
        for (auto& p : g_pressed) InterlockedExchange(&p, 0);
        return;
    }
    int np = int(g_pages.size());
    if (!g_inRows && g_stack.empty()) {
        if (take(K_UP)) g_page = (g_page + np - 1) % np;
        if (take(K_DOWN)) g_page = (g_page + 1) % np;
        if (take(K_RIGHT) || take(K_SELECT)) {
            g_inRows = true;
            fixCursor();
        }
        if (take(K_BACK)) setOpen(false);
        take(K_LEFT);
        return;
    }
    fixCursor();
    Page& p = view();
    if (p.cursor < 0) {
        const bool back = take(K_BACK) || take(K_LEFT);
        for (auto& k : g_pressed) InterlockedExchange(&k, 0);  // keys pressed here must not act on the page behind
        if (back) goBack();
        return;
    }
    if (take(K_FAV)) {
        toggleFav();
        fixCursor();
        if (view().cursor < 0) return;
    }
    if (take(K_BIND)) startBind();
    if (take(K_UP)) moveCursor(-1);
    if (take(K_DOWN)) moveCursor(1);
    Page& current = view();
    if (current.cursor < 0 || current.cursor >= int(current.rows.size())) return;
    Row& r = current.rows[current.cursor];
    bool left = take(K_LEFT), right = take(K_RIGHT);
    if (r.kind == CHOICE && (left || right)) {
        stepChoice(r, right ? 1 : -1);
        return;
    } else if (left) {
        goBack();
        return;
    } else if (right && r.kind == LINK) {
        activate(r);
        return;
    } else if (right && r.kind == TOGGLE && !*r.flag) {
        activate(r);
    }
    if (take(K_SELECT)) {
        activate(r);
        return;
    }
    if (take(K_BACK)) goBack();
}

// ---------------------------------------------------------------------------------------------------
// Drawing, and the mouse on what was drawn
// ---------------------------------------------------------------------------------------------------
enum HitKind { H_SIDE, H_ROW, H_LEFT, H_RIGHT, H_BACK, H_CLOSE, H_DRAG, H_SEARCH, H_PATH };
struct Hit {
    float x, y, w, h;
    HitKind kind;
    int index;
};
std::vector<Hit> g_hits;
float g_mx = -1, g_my = -1;
bool g_mouseMoved;
bool g_dragging;
float g_dragDX, g_dragDY;
float g_panelX, g_panelY, g_panelW, g_panelH;

void hit(float x, float y, float w, float h, HitKind k, int i = -1) { g_hits.push_back({x, y, w, h, k, i}); }
bool hovered(float x, float y, float w, float h) { return g_mx >= x && g_my >= y && g_mx < x + w && g_my < y + h; }

constexpr float kPW = 424, kHeadH = 54, kPathH = 27, kRowH = 27, kGroupH = 21, kFootH = 38;
constexpr int kVis = 10;

float uiScale() {
    const float preferred = std::max(0.82f, H / 1080.f) * (kUiScales[C.scale] / 0.9f);
    return std::min({preferred, W / (kPW + 52.f), H / 570.f});
}

float marginX(float s) { return std::min(W / 32.f, 64.f * s); }
constexpr float marginY(float s) { return 24 * s; }

// Roughly how wide a line of text is (Segoe UI: narrow, normal, capital and wide letters), for laying out the path.
float textWidth(const std::string& t, float size) {
    float w = 0;
    for (wchar_t c : wide(t)) {
        if (wcschr(L" il.,:;'!|ijtfr()[]", c)) w += 0.3f;
        else if (wcschr(L"mwMW", c)) w += 0.85f;
        else if (c == L'→' || c == L'…') w += 1.0f;
        else if (c >= L'A' && c <= L'Z') w += 0.64f;
        else w += 0.52f;
    }
    return w * size;
}

std::string fit(const std::string& t, float px, float size) {
    if (textWidth(t, size) <= px) return t;
    const float suffix = textWidth("…", size);
    if (px <= suffix) return {};
    const std::wstring words = wide(t);
    size_t lo = 0, hi = words.size();
    while (lo < hi) {
        const size_t mid = lo + (hi - lo + 1) / 2;
        if (textWidth(utf8(words.substr(0, mid)), size) + suffix <= px) lo = mid;
        else hi = mid - 1;
    }
    return utf8(words.substr(0, lo)) + "…";
}

// A chevron from small squares (the overlay has no glyph to rely on): dir 0 right, 1 up, 2 down, 3 left; tip at (cx, cy).
void chevron(float cx, float cy, int n, float u, int dir, uint32_t c) {
    const float t = std::max(2.f, std::round(u * 1.5f));
    for (int k = 0; k <= n; ++k) {
        const float a = k * u;
        for (int sgn = -1; sgn <= 1; sgn += 2) {
            float px = cx, py = cy;
            if (dir == 0) px = cx - a, py = cy + sgn * a;
            else if (dir == 3) px = cx + a, py = cy + sgn * a;
            else if (dir == 1) px = cx + sgn * a, py = cy + a;
            else px = cx + sgn * a, py = cy - a;
            rect(px - t / 2, py - t / 2, t, t, c);
        }
    }
}

int g_mainFirst;
int g_mainSeen = -1;

int firstVisible(Page& current, bool main, int n, int visible, int cursor) {
    int& first = main ? g_mainFirst : current.first;
    const bool follow = main ? g_mainSeen != cursor : current.follow;
    if (main) g_mainSeen = cursor;
    if (follow && cursor >= 0 && cursor < n) {
        int withCaption = cursor;
        if (!main && cursor > 0 && current.rows[cursor - 1].kind == SECTION) --withCaption;
        first = std::min(first, withCaption);
        first = std::max(first, cursor - visible + 1);
    }
    first = std::clamp(first, 0, std::max(0, n - visible));
    return first;
}

void drawPath(float x, float y, float w, float h, float s) {
    const float b = 25 * s, fs = 12 * s;
    pengvinUi::badge("", x, y + 3 * s, b, h - 6 * s, s, false, hovered(x, y, b, h));
    chevron(x + 10 * s, y + h / 2, 3, 1.35f * s, 3, pengvinUi::muted);
    hit(x, y, b, h, H_BACK);
    x += b + 9 * s;
    w -= b + 9 * s;
    std::vector<std::pair<std::string, int>> parts{{T(g_pages[g_page].name), 0}};
    for (int i = 0; i < int(g_stack.size()); ++i) parts.emplace_back(T(g_stack[i].name), i + 1);
    if (parts.size() > 3) {
        parts.erase(parts.begin() + 1, parts.end() - 2);
        parts.insert(parts.begin() + 1, {"…", -1});
    }
    const float gap = 15 * s;
    const float share = (w - gap * (parts.size() - 1)) / parts.size();
    const float total = std::accumulate(parts.begin(), parts.end(), gap * (parts.size() - 1),
        [&](float sum, const auto& part) { return sum + textWidth(part.first, fs); });
    for (size_t i = 0; i < parts.size(); ++i) {
        const auto& [label, depth] = parts[i];
        const bool last = i + 1 == parts.size();
        const std::string shown = total > w ? fit(label, share, fs) : label;
        const float width = textWidth(shown, fs);
        const bool click = !last && depth >= 0;
        const bool hot = click && hovered(x - 2 * s, y, width + 4 * s, h);
        textMid(shown, x, y, h, fs, last ? pengvinUi::text : hot ? pengvinUi::accentSoft : pengvinUi::muted);
        if (click) hit(x - 2 * s, y, width + 4 * s, h, H_PATH, depth);
        x += width;
        if (!last) {
            chevron(x + 9 * s, y + h / 2, 2, 1.15f * s, 0, pengvinUi::caption);
            x += gap;
        }
    }
}

void drawCaption(const std::string& label, float x, float y, float right, float h, float s) {
    const float size = 11.f * s;
    const auto shown = fit(upper(label), right - x - 8 * s, size);
    const float rule = x + textWidth(shown, size) * 1.06f + 10 * s;
    textMid(shown, x, y, h, size, pengvinUi::caption, 0, 1);
    if (rule < right) rect(rule, y + h / 2, right - rule, std::max(1.f, s), pengvinUi::line);
}

void drawFooter(float x, float y, float right, float s, bool main, int current, int count) {
    const float h = kFootH * s, fs = 11.5f * s;
    const std::string position = fmt("%d / %d", current, count);
    const float room = right - textWidth(position, fs) - 14 * s;
    const auto hint = [&](const char* key, const char* pt, const char* en, int arrows = 0) {
        const std::string label = C.lang ? pt : en;
        const float kw = std::max(23 * s, textWidth(key, fs) + 11 * s), lw = textWidth(label, fs);
        if (x + kw + lw + 5 * s > room) return;
        pengvinUi::badge(key, x, y + (h - 19 * s) / 2, kw, 19 * s, s);
        const float cx = x + kw / 2, cy = y + h / 2;
        if (arrows == 1) {
            chevron(cx, cy - 4 * s, 2, 1.15f * s, 1, pengvinUi::muted);
            chevron(cx, cy + 4 * s, 2, 1.15f * s, 2, pengvinUi::muted);
        } else if (arrows == 2) {
            chevron(cx - 5 * s, cy, 2, 1.15f * s, 3, pengvinUi::muted);
            chevron(cx + 5 * s, cy, 2, 1.15f * s, 0, pengvinUi::muted);
        }
        x += kw + 5 * s;
        textMid(label, x, y, h, fs, pengvinUi::caption);
        x += lw + 11 * s;
    };
    hint("", "Mover", "Move", 1);
    hint("Enter", main ? "Abrir" : "Selecionar", main ? "Open" : "Select");
    if (!main) hint("", "Ajustar", "Change", 2);
    if (!main) hint("BS", "Voltar", "Back");
    if (!main) hint("F", "Fixar", "Pin");
    textMid(position, right, y, h, fs, pengvinUi::muted, 2);
}

float drawRowControl(const Row& r, int idx, float right, float y, float width, float h, float s, bool focused, bool hot) {
    const float bh = 20 * s, by = y + (h - bh) / 2;
    const float fs = 12.5f * s;
    const auto ink = focused ? pengvinUi::accentSoft : pengvinUi::muted;
    if (r.kind == TOGGLE) {
        const bool on = r.flag && *r.flag;
        pengvinUi::toggle(right, y, h, s, on, focused);
        const std::string label = C.lang ? (on ? "Ligado" : "Desligado") : (on ? "On" : "Off");
        textMid(label, right - 39 * s, y, h, 11.5f * s, on ? pengvinUi::text : pengvinUi::muted, 2);
        return right - 39 * s - textWidth(label, 11.5f * s);
    }
    if (r.kind == CHOICE) {
        if (r.act && (focused || hot)) {
            pengvinUi::badge("OK", right - 32 * s, by, 32 * s, bh, s, focused, hot);
            right -= 38 * s;
        }
        const int last = int(r.options.size()) - 1;
        const std::string value = last >= 0 && r.value ? T(r.options[std::clamp(*r.value, 0, last)]) : "—";
        const float box = std::clamp(textWidth(value, fs) + 35 * s, 62 * s, width * 0.40f);
        const float bx = right - box;
        pengvinUi::outlined(bx, by, box, bh, 5 * s, s, focused ? pengvinUi::control : pengvinUi::raised,
                            focused ? pengvinUi::selectedLine : pengvinUi::line);
        chevron(bx + 7 * s, y + h / 2, 2, 1.4f * s, 3, ink);
        chevron(right - 7 * s, y + h / 2, 2, 1.4f * s, 0, ink);
        textMid(fit(value, box - 28 * s, fs), bx + box / 2, y, h, fs, pengvinUi::text, 1);
        if (r.value && last >= 4) {
            const float amount = float(std::clamp(*r.value, 0, last)) / last;
            rect(bx + 13 * s, by + bh - 3 * s, (box - 26 * s) * amount, std::max(1.f, s), pengvinUi::accent);
        }
        hit(bx, y, box / 2, h, H_LEFT, idx);
        hit(bx + box / 2, y, box / 2, h, H_RIGHT, idx);
        return bx;
    }
    if (r.kind == INPUT) {
        const bool typing = g_typing && !g_search.menu && focused;
        const auto value = r.text && !r.text->empty() ? *r.text : T("Clique para digitar");
        const float box = width * 0.47f;
        pengvinUi::outlined(right - box, by, box, bh, 5 * s, s, pengvinUi::well,
                            typing ? pengvinUi::accent : pengvinUi::line);
        textMid(fit(value, box - 15 * s, fs) + (typing ? "|" : ""), right - box + 7 * s,
                by, bh, fs, typing ? pengvinUi::text : pengvinUi::muted);
        return right - box;
    }
    if (focused || hot) {
        const auto label = fit(r.kind == LINK ? T("Abrir") : T(r.btn), width * 0.29f, 11.5f * s);
        const float button = std::max(49 * s, textWidth(label, 11.5f * s) + 16 * s);
        pengvinUi::badge(label, right - button, by, button, bh, s, focused, hot);
        right -= button + 8 * s;
    } else {
        chevron(right - 4 * s, y + h / 2, 2, 1.4f * s, 0, ink);
        right -= 15 * s;
    }
    if (r.note) {
        const std::string note = fit(T(r.note()), width * 0.23f, fs);
        if (!note.empty()) {
            textMid(note, right, y, h, fs, ink, 2);
            right -= textWidth(note, fs) + 8 * s;
        }
    }
    return right;
}

void drawMenu() {
    g_hits.clear();
    const float s = uiScale(), w = std::round(kPW * s), head = kHeadH * s;
    const bool main = !g_inRows && g_stack.empty();
    Page& current = view();
    const int n = int(main ? g_pages.size() : current.rows.size());
    const int cursor = main ? g_page : current.cursor, vis = std::min(kVis, n);
    const int first = firstVisible(current, main, n, vis, cursor);
    const auto startsGroup = [&](int i) {
        return main && !g_pages[i].group.empty() && (i == first || g_pages[i].group != g_pages[i - 1].group);
    };
    int groups = 0;
    for (int i = first; i < first + vis; ++i) groups += startsGroup(i);
    const bool searching = g_typing && g_search.menu;
    const auto now = GetTickCount64();
    const bool busy = !g_busy.empty();
    const bool toast = !g_toasts.empty() && g_toasts.back().until > now;
    const std::string status = searching ? (g_search.text.empty() ? T("Buscar opção") : g_search.text + "|")
        : busy ? T(g_busy) + "…" : toast ? T(g_toasts.back().text) : std::string{};
    const float pathH = main ? 0 : kPathH * s, statusH = status.empty() ? 0 : 34 * s;
    const float h = (kHeadH + 16 + kGroupH * groups + kRowH * vis + kFootH) * s + pathH + statusH;
    const float mx = marginX(s), my = marginY(s);
    const float x = std::round(mx + std::max(0.f, W - w - 2 * mx) * C.px / 1000.f);
    const float y = std::round(my + std::max(0.f, H - h - 2 * my) * C.py / 1000.f);
    g_panelX = x; g_panelY = y; g_panelW = w; g_panelH = h;
    const float lx = x + 16 * s, right = x + w - 16 * s;
    const float band = std::max(1.f, s);
    const bool scrolling = vis < n;
    const float rr = right - (scrolling ? 11 * s : 0);
    pengvinUi::frame(x, y, w, h, s);
    hit(x, y, w, head + pathH, H_DRAG);
    pengvinUi::emblem(lx, y + 12 * s, s);
    const float tx = lx + 44 * s, kl = right - 39 * s, search = kl - 34 * s;
    textMid("LX AMD", tx, y + 13 * s, 15 * s, 11 * s, pengvinUi::accentSoft, 0, 1);
    const auto title = main ? (C.lang ? "Menu da história" : "Story menu") : T(current.name);
    textMid(fit(title, search - tx - 12 * s, 17 * s), tx, y + 27 * s, 20 * s, 17 * s, pengvinUi::text, 0, 1);
    pengvinUi::badge(kKeyNames[C.key], kl, y + 18 * s, 39 * s, 22 * s, s, false,
                    hovered(kl, y + 18 * s, 39 * s, 22 * s));
    hit(kl, y + 18 * s, 39 * s, 22 * s, H_CLOSE);
    const bool searchHot = hovered(search, y + 17 * s, 27 * s, 24 * s);
    pengvinUi::badge("", search, y + 17 * s, 27 * s, 24 * s, s, searching, searchHot);
    const float cx = search + 12 * s, cy = y + 27 * s;
    disc(cx, cy, 5 * s, pengvinUi::muted);
    disc(cx, cy, 3.5f * s, searching ? pengvinUi::accent : searchHot ? pengvinUi::hover : pengvinUi::raised);
    for (int i = 0; i < 4; ++i) rect(cx + (2 + i) * s, cy + (2 + i) * s, 1.5f * s, 1.5f * s, pengvinUi::muted);
    hit(search, y + 17 * s, 27 * s, 24 * s, H_SEARCH);
    rect(x + band, y + head, w - 2 * band, band, pengvinUi::line);

    float rowY = y + head + 8 * s;
    if (!main) {
        drawPath(lx, rowY, right - lx, pathH - 3 * s, s);
        rowY += pathH;
    }
    if (!status.empty()) {
        const float boxH = statusH - 6 * s;
        pengvinUi::outlined(lx, rowY, right - lx, boxH, 6 * s, s, pengvinUi::well,
                            searching ? pengvinUi::selectedLine : pengvinUi::line);
        disc(lx + 12 * s, rowY + boxH / 2, 3 * s, searching || busy ? pengvinUi::accent : GREEN);
        textMid(fit(status, right - lx - 31 * s, 13 * s), lx + 22 * s, rowY, boxH, 13 * s, pengvinUi::text);
        rowY += statusH;
    }
    const float scrollTop = rowY;
    const float rowH = kRowH * s, lxHit = x + 8 * s, rightHit = rr + 6 * s;
    const float rw = rightHit - lxHit, fs = 14.5f * s;
    int pos = 0, count = n;
    if (main) pos = g_page + 1;
    else {
        count = 0;
        for (int i = 0; i < n; ++i) if (current.rows[i].kind != SECTION) { ++count; if (i <= cursor) pos = count; }
    }
    for (int i = first; i < first + vis; ++i) {
        if (startsGroup(i)) {
            drawCaption(T(g_pages[i].group), lx, rowY, rr, kGroupH * s, s);
            rowY += kGroupH * s;
        }
        const float hy = rowY;
        rowY += rowH;
        if (!main && current.rows[i].kind == SECTION) {
            drawCaption(T(current.rows[i].label), lx, hy, rr, rowH, s);
            continue;
        }
        const bool selected = i == cursor, hot = hovered(lxHit, hy, rw, rowH);
        pengvinUi::row(lxHit, hy, rw, rowH - s, s, selected, hot);
        hit(lxHit, hy, rw, rowH, main ? H_SIDE : H_ROW, i);
        const auto ink = selected ? pengvinUi::text : pengvinUi::rowText;
        if (main) {
            const Page& pg = g_pages[i];
            const std::string open = C.lang ? "Abrir" : "Open";
            if (selected || hot) pengvinUi::badge(open, rr - 53 * s, hy + 3 * s, 53 * s, rowH - 6 * s, s, selected, hot);
            else chevron(rr - 4 * s, hy + rowH / 2, 2, 1.4f * s, 0, pengvinUi::muted);
            textMid(fit(T(pg.name), rr - lx - 60 * s, fs), lx, hy, rowH, fs, ink);
            continue;
        }
        const Row& r = current.rows[i];
        float controlLeft = drawRowControl(r, i, rr, hy, w, rowH, s, selected, hot);
        if (r.kind == TOGGLE || r.kind == ACTION) {
            const auto bound = bindOf(r.favKey.empty() ? current.name + "/" + r.label : r.favKey);
            if (!bound.empty()) {
                const float kw = std::min(60 * s, textWidth(bound, 11 * s) + 12 * s);
                controlLeft -= kw + 9 * s;
                pengvinUi::badge(fit(bound, kw - 8 * s, 11 * s), controlLeft, hy + 4 * s, kw, rowH - 8 * s, s);
            }
        }
        textMid(fit(T(r.label), controlLeft - lx - 9 * s, fs), lx, hy, rowH, fs, ink);
    }
    if (scrolling) {
        const float sh = rowY - scrollTop, sw = std::max(2.f, 3 * s);
        const float thumb = std::min(sh, std::max(14 * s, sh * vis / n));
        const float at = scrollTop + (sh - thumb) * first / (n - vis);
        round(right - sw, scrollTop, sw, sh, sw / 2, pengvinUi::well);
        round(right - sw, at, sw, thumb, sw / 2, pengvinUi::accent);
    }
    const float fy = rowY + 8 * s;
    rect(x + band, fy, w - 2 * band, band, pengvinUi::line);
    drawFooter(lx, fy, right, s, main, pos, count);
}

void handleMouse() {
    const LONG down = InterlockedExchange(&mouse::g_down, 0);
    const LONG up = InterlockedExchange(&mouse::g_up, 0);
    const LONG rdown = InterlockedExchange(&mouse::g_rdown, 0);
    const LONG wheel = InterlockedExchange(&mouse::g_wheel, 0);
    if (!g_open) {
        g_dragging = false;
        return;
    }
    float x, y;
    const bool have = mouse::pos(&x, &y);
    if (have && (x != g_mx || y != g_my)) {
        g_mouseMoved = true;
        g_mx = x, g_my = y;
    }
    if (!have) return;

    if (g_dragging) {
        const float s = uiScale();
        const float mx = marginX(s), my = marginY(s);
        const float nx = g_mx - g_dragDX, ny = g_my - g_dragDY;
        const float fx = (nx - mx) / std::max(1.f, W - g_panelW - 2 * mx);
        const float fy = (ny - my) / std::max(1.f, H - g_panelH - 2 * my);
        C.px = int(std::clamp(fx, 0.f, 1.f) * 1000.f);
        C.py = int(std::clamp(fy, 0.f, 1.f) * 1000.f);
        C.pos = kPosCount - 1;
        if (up || !mouse::g_held) {
            g_dragging = false;
            saveConfig();
        }
        return;
    }

    if (rdown && !g_typing) {
        goBack();
        return;  // The hit rectangles still belong to the page we just closed.
    }
    if (wheel) {
        if (!g_inRows && g_stack.empty()) {  // the list of pages: 3 rows a notch
            int d = int(std::lround(float(wheel) / 120.f * 3.f));
            if (!d) d = wheel > 0 ? 1 : -1;
            g_mainFirst = std::max(0, g_mainFirst - d);  // drawing clamps the end
        } else {
            Page& p = view();
            p.follow = false;
            int d = int(std::lround(float(wheel) / 120.f * 3.f));  // 3 rows a notch
            if (!d) d = wheel > 0 ? 1 : -1;                       // fine wheels still move a row
            p.first = std::max(0, p.first - d);                   // drawing clamps the end
        }
    }

    // The topmost thing under the cursor (later hits are drawn over earlier ones).
    const Hit* over = nullptr;
    for (auto it = g_hits.rbegin(); it != g_hits.rend(); ++it)
        if (hovered(it->x, it->y, it->w, it->h)) {
            over = &*it;
            break;
        }
    // Hover moves the focus (only when the mouse moved, so the keys keep working).
    if (g_mouseMoved && over && (over->kind == H_ROW || over->kind == H_LEFT || over->kind == H_RIGHT) && !g_typing) {
        Page& p = view();
        if (over->index != p.cursor) p.cursor = over->index, p.follow = false;
        g_inRows = true;
    }
    g_mouseMoved = false;
    if (!down || !over) return;

    Page& p = view();
    const bool rowInRange = over->index >= 0 && over->index < int(p.rows.size());
    const bool onInput = over->kind == H_ROW && rowInRange && p.rows[over->index].kind == INPUT;
    if (g_typing && !onInput) g_typing = false;
    switch (over->kind) {
        case H_DRAG:
            g_dragging = true;
            g_dragDX = g_mx - g_panelX;
            g_dragDY = g_my - g_panelY;
            break;
        case H_SIDE:
            g_stack.clear();
            g_page = over->index;
            g_inRows = true;
            view().follow = true;
            fixCursor();
            break;
        case H_BACK:
            goBack();
            break;
        case H_PATH:  // back to that step of the path: the sub-pages after it close
            g_typing = false;
            while (int(g_stack.size()) > over->index) g_stack.pop_back();
            g_inRows = true;
            view().follow = true;
            fixCursor();
            break;
        case H_SEARCH:
            openMenuSearch();
            break;
        case H_CLOSE:
            setOpen(false);
            break;
        case H_LEFT:
        case H_RIGHT:
            if (rowInRange) stepChoice(p.rows[over->index], over->kind == H_RIGHT ? 1 : -1);
            break;
        case H_ROW:
            if (!rowInRange) break;
            p.cursor = over->index;
            g_inRows = true;
            activate(p.rows[over->index]);
            break;
    }
}

void drawToasts() {
    const ULONGLONG now = GetTickCount64();
    g_toasts.erase(std::remove_if(g_toasts.begin(), g_toasts.end(), [&](const Toast& t) { return t.until <= now; }),
                   g_toasts.end());
    if (g_open) return;
    const float s = uiScale();
    // centre left: the newest on top, the stack centred on the screen's middle
    const int n = int(g_toasts.size()) + (g_busy.empty() ? 0 : 1);
    float y = H / 2 - n * 46 * s / 2 + float(n - 1) * 46 * s;
    for (auto it = g_toasts.rbegin(); it != g_toasts.rend(); ++it, y -= 46 * s) {
        const std::string t = T(it->text);
        const float w = 30 * s + 8.5f * s * float(wide(t).size());
        round(48 * s, y, w, 38 * s, 10 * s, BG);
        disc(48 * s + 16 * s, y + 19 * s, 4 * s, ACCENT);
        textMid(t, 48 * s + 28 * s, y, 38 * s, 14 * s, TEXT);
    }
    if (!g_busy.empty()) {
        const std::string b = T(g_busy);
        const float w = 40 * s + 8.5f * s * float(wide(b).size());
        round(48 * s, y, w, 38 * s, 10 * s, BG);
        disc(48 * s + 16 * s, y + 19 * s, 4 * s, (now / 300) % 2 ? ACCENT : ACCENT_HI);
        textMid(b + "…", 48 * s + 28 * s, y, 38 * s, 14 * s, TEXT);
    }
}

// ---- ESP (the idea and the projection from Kerosene's visuals.cpp, MIT): boxes, names and distance ----
struct EspTarget { Entity e; bool ped, animal; std::string label; };
std::vector<EspTarget> g_esp;
ULONGLONG g_espNext;

bool project(Vector3 w, float* x, float* y) {
    alignas(16) float sx[4] = {}, sy[4] = {};
    if (!GRAPHICS::GET_SCREEN_COORD_FROM_WORLD_COORD(w, reinterpret_cast<Any>(sx), reinterpret_cast<Any>(sy))) return false;
    if (sx[0] < 0.f || sx[0] > 1.f || sy[0] < 0.f || sy[0] > 1.f) return false;
    *x = sx[0] * W, *y = sy[0] * H;
    return true;
}

// Text with a 1 px black outline (ESP labels, watermark).
void outlined(const std::string& t, float x, float y, float size, uint32_t c, int align) {
    for (int k = 0; k < 4; ++k) text(t, x + (k == 0 ? -1.f : k == 1 ? 1.f : 0.f), y + (k == 2 ? -1.f : k == 3 ? 1.f : 0.f), size, 0x000000D0, align);
    text(t, x, y, size, c, align);
}

// A solid line from rectangles (the overlay draws nothing else): a staircase along the longer axis, each step one
// pixel sideways at most every `th`, so it reads as a line of width th. The outline uses the same steps, 1 px wider
// on each side, so the two always line up. At most 480 steps (a line across a 4K screen).
void solidLine(float x0, float y0, float x1, float y1, float th, uint32_t c, uint32_t outline) {
    const float dx = x1 - x0, dy = y1 - y0;
    const bool tall = std::fabs(dy) >= std::fabs(dx);
    const float minor = std::fabs(tall ? dx : dy), major = tall ? dy : dx;
    const int n = std::clamp(int(minor / std::max(1.f, th * 0.75f)) + 1, 1, 480);
    const float side = std::max(th, minor / n);
    for (int pass = 0; pass < 2; ++pass) {
        const float grow = pass == 0 ? 1.f : 0.f;  // outline first, then the colour on top
        const uint32_t col = pass == 0 ? outline : c;
        for (int i = 0; i < n; ++i) {
            const float a = major * i / n, b = major * (i + 1) / n, m = (i + 0.5f) / n;
            const float lo = std::min(a, b) - grow, len = std::fabs(b - a) + 1.f + 2 * grow;
            if (tall) rect(x0 + dx * m - side / 2 - grow, y0 + lo, side + 2 * grow, len, col);
            else rect(x0 + lo, y0 + dy * m - side / 2 - grow, len, side + 2 * grow, col);
        }
    }
}

void drawEsp(float s) {
    if (!S.espPeds && !S.espAnimals && !S.espVehicles) { g_esp.clear(); return; }
    const float range = S.espRange == 0 ? 50.f : S.espRange == 1 ? 100.f : 200.f;
    const ULONGLONG now = GetTickCount64();
    if (now >= g_espNext) {  // the list about 8 times a second (new peds show up sooner); positions every frame
        g_espNext = now + 120;
        std::vector<Ped> peds;
        std::vector<Vehicle> vehs;
        nearby(range, S.espPeds || S.espAnimals ? &peds : nullptr, S.espVehicles ? &vehs : nullptr);
        g_esp.clear();
        for (const Ped& p : peds) {
            if (PED::IS_PED_DEAD_OR_DYING(p, TRUE)) continue;
            const bool animal = !PED::IS_PED_HUMAN(p);
            if (animal ? !S.espAnimals : !S.espPeds) continue;
            const Model* m = findPed(modelOf(p));
            g_esp.push_back({p, true, animal, m ? m->label : std::string(animal ? "Animal" : "NPC")});
        }
        for (const Vehicle& v : vehs) {
            const Model* m = findVehicle(modelOf(v));
            g_esp.push_back({v, false, false, m ? m->label : std::string()});
        }
    }
    const Vector3 me_ = coords(mover());
    for (const EspTarget& t : g_esp) {
        if (!exists(t.e)) continue;
        const Vector3 p = coords(t.e);
        const float d = dist(p, me_);
        if (d > range) continue;
        float hx, hy, fx, fy;
        // a ped's position is its hips; animals are low and long
        const float top = t.animal ? 0.45f : t.ped ? 0.78f : 1.2f, foot = t.animal ? -0.55f : t.ped ? -1.02f : -0.6f;
        if (!project({p.x, p.y, p.z + top}, &hx, &hy) || !project({p.x, p.y, p.z + foot}, &fx, &fy)) continue;
        const bool hostile = t.ped && PED::IS_PED_IN_COMBAT(t.e, me());
        const uint32_t c = hostile ? 0xF87171FF : t.animal ? 0x86EFACE6 : t.ped ? 0xECECF1E6 : 0x7DD3FCE6;
        const float h = std::max(8.f, fy - hy), w = t.animal ? h * 1.3f : t.ped ? h * 0.45f : h * 1.6f;
        const float x = (hx + fx) / 2 - w / 2, y = hy, th = std::max(1.f, 1.5f * s) + 1.f;
        constexpr uint32_t kOutline = 0x000000D0;
        auto frame = [](float fx0, float fy0, float fw, float fh, float t, uint32_t col) {
            rect(fx0, fy0, fw, t, col), rect(fx0, fy0 + fh - t, fw, t, col);
            rect(fx0, fy0, t, fh, col), rect(fx0 + fw - t, fy0, t, fh, col);
        };
        if (S.espBoxes) {
            frame(x - 1, y - 1, w + 2, h + 2, th + 2, kOutline);  // black on both sides of the line
            frame(x, y, w, th > h ? h : h, th, c);
        }
        if (S.espLines) {  // a solid line from the bottom centre of the screen to the feet, outlined
            solidLine(W / 2, H, (hx + fx) / 2, fy, std::max(2.f, th - 1.f), c, kOutline);
        }
        // A long name is cut, never the distance after it.
        std::string label = t.label.empty() ? fmt("%.0f m", d) : clip(T(t.label), 22) + fmt("  %.0f m", d);
        outlined(label, (hx + fx) / 2, y - 18 * s, 12.5f * s, c, 1);
    }
}

void drawHud() {
    const float s = uiScale();
    if (C.watermark) {
        outlined("LX MENU", 18 * s, 12 * s, 17 * s, WHITE, 0);
    }
    if (S.showCoords) {
        Vector3 p = coords(mover());
        const float w = 300 * s;
        round((W - w) / 2, 12 * s, w, 34 * s, 9 * s, BG);
        textMid(fmt("X %.1f   Y %.1f   Z %.1f", p.x, p.y, p.z), W / 2, 12 * s, 34 * s, 14 * s, TEXT, 1);
    }
    if (S.showClock) {
        const float w = 96 * s, x = W - w - 48 * s;
        round(x, 12 * s, w, 34 * s, 9 * s, BG);
        textMid(fmt("%02d:%02d", CLOCK::GET_CLOCK_HOURS(), CLOCK::GET_CLOCK_MINUTES()), x + w / 2, 12 * s, 34 * s, 15 * s,
                TEXT, 1);
    }
    if (S.showSpeed) {
        const float kmh = ENTITY::GET_ENTITY_SPEED(mover()) * 3.6f;
        const float w = 150 * s, h = 58 * s, x = W - w - 48 * s, y = H - h - 140 * s;
        round(x, y, w, h, 12 * s, BG);
        text(fmt("%.0f", kmh), x + w - 52 * s, y + 8 * s, 30 * s, TEXT, 2);
        text("km/h", x + w - 14 * s, y + 24 * s, 12 * s, FAINT, 2);
    }
}

// ---------------------------------------------------------------------------------------------------
// Scripts
// ---------------------------------------------------------------------------------------------------
std::wstring menuDir() { return lxDataDir(); }

// A fault (a bad read of game memory, mostly) in one part of a frame no longer stops the whole menu script, which
// left the menu gone and the mouse free: the part that faulted is logged, the menu closes and gives the mouse back,
// and a part that keeps faulting is switched off until the next start.
enum Stage { ST_WINDOW, ST_INPUT, ST_HELD, ST_BODY, ST_ESP, ST_MENU, ST_MOUSE, ST_AFTER, ST_HUD, ST_REMEMBER, ST_JOB, ST_COUNT };
const char* const kStageName[ST_COUNT] = {"window", "keys", "held options", "body shape", "esp", "menu",
                                          "mouse", "row action", "hud", "remembered options", "job"};
int g_faults[ST_COUNT] = {};
std::function<void()> g_afterRun, g_jobRun;
void callStage(void (*f)()) { f(); }
// What faulted and where (offset in this module), for ViceHook.log.
int faultNote(EXCEPTION_POINTERS* ep) {
    HMODULE self = nullptr;
    GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                       reinterpret_cast<LPCWSTR>(&faultNote), &self);
    const uint64_t at = reinterpret_cast<uint64_t>(ep->ExceptionRecord->ExceptionAddress);
    char m[160];
    snprintf(m, sizeof m, "LIF: exception 0x%08lX at lif-trainer.asi+0x%llX (absolute 0x%llX)", ep->ExceptionRecord->ExceptionCode,
             static_cast<unsigned long long>(at - reinterpret_cast<uint64_t>(self)), static_cast<unsigned long long>(at));
    logLine(m);
    return EXCEPTION_EXECUTE_HANDLER;
}

bool sehCall(void (*f)()) {
    __try {
        callStage(f);
        return true;
    } __except (faultNote(GetExceptionInformation())) {
        return false;
    }
}
double g_stageMs[ST_COUNT], g_stageMax[ST_COUNT];
int g_stageFrames;
double qpcMs() {
    static LARGE_INTEGER f{};
    if (!f.QuadPart) QueryPerformanceFrequency(&f);
    LARGE_INTEGER c;
    QueryPerformanceCounter(&c);
    return double(c.QuadPart) * 1000.0 / double(f.QuadPart);
}
// Every 30 s: what each part of the frame cost (average and worst, in ms), in ViceHook.log.
void perfReport() {
    static double next = 0;
    const double now = qpcMs();
    if (!next) next = now + 30000;
    if (now < next || !g_stageFrames) return;
    next = now + 30000;
    std::string out = fmt("LIF: frame cost over %d frames (avg/worst ms):", g_stageFrames);
    for (int i = 0; i < ST_COUNT; ++i)
        if (g_stageMax[i] > 0.05) out += fmt(" %s %.2f/%.1f", kStageName[i], g_stageMs[i] / g_stageFrames, g_stageMax[i]);
    logLine(out.c_str());
    for (int i = 0; i < ST_COUNT; ++i) g_stageMs[i] = g_stageMax[i] = 0;
    g_stageFrames = 0;
}
void guarded(Stage st, void (*f)()) {
    if (g_faults[st] >= 3 && st != ST_MENU && st != ST_MOUSE && st != ST_INPUT && st != ST_WINDOW) return;
    const double t0 = qpcMs();
    const bool ok = sehCall(f);
    const double dt = qpcMs() - t0;
    g_stageMs[st] += dt;
    g_stageMax[st] = std::max(g_stageMax[st], dt);
    if (ok) return;
    const int n = ++g_faults[st];
    if (g_tp.phase != TeleportPhase::Idle) sehCall(tpRelease);  // release the held entity after a menu fault
    logLine(fmt("LIF: fault in %s (%d)%s", kStageName[st], n, n >= 3 ? ": switched off until restart" : "").c_str());
    if (st == ST_BODY) bodyshape::off();
    g_open = false;
    g_typing = false;
    g_afterUi = nullptr;
    mouse::setCapture(false);
    notify(n >= 3 ? fmt("Falha em %s: desligado até reiniciar", kStageName[st]) : fmt("Falha em %s (veja ViceHook.log)", kStageName[st]));
}

void scriptMain() {
    gfx::g_dir = menuDir();
    g_ini = gfx::g_dir + L"\\menu.ini";
    wardrobe::g_file = gfx::g_dir + L"\\roupas.ini";
    loadConfig();
    prepareCatalog();
    build();
    loadFavs();
    loadBinds();
    notify(std::string("LX Menu pronto: ") + kKeyNames[C.key] + " abre o menu");
    // At start (the game's, or a reload of the menu): the profile when "Carregar perfil ao iniciar" is on, else the
    // remembered options.
    ULONGLONG startAt = GetTickCount64() + 8000;
    for (;;) {
        guarded(ST_WINDOW, [] { measureWindow(); mouse::install(gfx::g_hwnd); });
        if (startAt && GetTickCount64() > startAt && me().valid()) {
            startAt = 0;
            if (C.autoload && loadProfile(C.profile, true)) g_rememberReady = true, g_rememberedNow = rememberSnapshot();
            else if (C.remember) loadRemembered();
            else g_rememberReady = true;
        }
        guarded(ST_INPUT, [] { handleInput(); });
        guarded(ST_HELD, [] { tickHeld(); });
        guarded(ST_BODY, [] {
            bodyshape::tick(double(GetTickCount64()) / 1000.0, wardrobe::g_jobTarget != -2 && !g_busy.empty());
        });
        guarded(ST_ESP, [] { drawEsp(uiScale()); });  // under the menu
        if (g_open) {
            guarded(ST_MENU, [] {
                if (view().group == kTrainingPageGroup) {
                    training::ready(double(GetTickCount64()) / 1000.0, 3);
                }
                drawMenu();
            });
            // The pad's d-pad/A/B always; the keyboard only while typing a search (walking stays possible).
            blockGameInput(g_typing ? (VH_BLOCK_KEYBOARD | VH_BLOCK_PAD_NAV) : VH_BLOCK_PAD_NAV);
        }
        guarded(ST_MOUSE, [] { handleMouse(); });
        if (g_afterUi) {  // after the keys and the mouse: a row may have asked to rebuild its own page
            g_afterRun = std::move(g_afterUi);
            g_afterUi = nullptr;
            guarded(ST_AFTER, [] { g_afterRun(); });
            g_afterRun = nullptr;
        }
        guarded(ST_HUD, [] { drawHud(); drawToasts(); });
        guarded(ST_REMEMBER, [] { tickRemember(); saveLook::tick(); });
        ++g_stageFrames;
        perfReport();
        WAIT(0);
    }
}

// Work that waits for the game, one job at a time; model checks when idle.
void workerMain() {
    for (;;) {
        if (vspawn::g_pinnedCount) guarded(ST_JOB, [] { vspawn::reapTasks(); });
        if (!g_jobs.empty()) {
            Job j = std::move(g_jobs.front());
            g_jobs.pop_front();
            g_busy = j.label;
            logLine(("LX F5: " + j.label).c_str());
            g_jobRun = std::move(j.fn);
            if (!sehCall([] { g_jobRun(); })) {
                g_changing = false;
                wardrobe::g_jobTarget = -2;
                logLine(("LIF: fault in job: " + j.label).c_str());
                if (j.label == "Arma de veículos") g_gunBusy = false;
                if (j.label == "Iniciando animação") g_animationPending = false;
                if (j.label == "Movimentando dinheiro") g_moneyPending = false;
                notify("Falha: " + j.label);
            }
            g_jobRun = nullptr;
            g_busy.clear();
        }
        WAIT(0);
    }
}

}  // namespace

// One menu per game: some forks (Clancy, through OptiScaler's ASI loader) load mods\*.asi themselves, and ViceHook
// loads its own copy from %TEMP% too. The first copy to start owns this mutex; any other stays idle. ViceHook's
// Insert reload unloads the old copy (closing the mutex) before it loads the new one.
HANDLE g_instance = nullptr;

// Link the menu translation unit when Cargo links the native objects.
extern "C" void lx_link_menu() {}

BOOL APIENTRY DllMain(HMODULE module, DWORD reason, LPVOID reserved) {
    if (reason == DLL_PROCESS_ATTACH) {
        wchar_t name[64];
        swprintf(name, 64, L"Local\\LIF-trainer-%lu", GetCurrentProcessId());
        g_instance = CreateMutexW(nullptr, FALSE, name);
        if (g_instance && GetLastError() == ERROR_ALREADY_EXISTS) {
            CloseHandle(g_instance);
            g_instance = nullptr;
            logLine("LIF: another copy of the menu is already running; this one stays off");
            return TRUE;
        }
        scriptRegister(module, scriptMain);
        scriptRegister(module, workerMain);
        keyboardHandlerRegister(onKey);
    } else if (reason == DLL_PROCESS_DETACH) {
        if (!g_instance) return TRUE;  // the idle copy: nothing registered, nothing hooked
        CloseHandle(g_instance);
        g_instance = nullptr;
        scriptUnregister(module);
        keyboardHandlerUnregister(onKey);
        mouse::setCapture(false);
        mouse::uninstall();
        // Body Shape: the hooks' callbacks go (the stubs stay); fov: the game's camera code back as it was.
        bodyshape::shutdown(reserved != nullptr);
        fov::shutdown();
    }
    return TRUE;
}
