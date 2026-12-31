// ViceHook API (what the LIF menu is written against) on top of ScriptHook VI (what our motor offers).
// The LIF sources are used as they are; only this file connects them to the motor.
#define VICEHOOK_BUILDING
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <shvi/shvi.h>
#include "../lif/sdk/vicehook/main.h"

#include <cstdio>
#include <mutex>
#include <unordered_set>
#include <vector>

namespace {
const shvi_api* g_api = nullptr;
struct Reg { HMODULE module; void (*fn)(); };
std::vector<Reg> g_scripts;
std::vector<KeyboardHandler> g_keyHandlers;
std::mutex g_keyLock;  // handlers are added from the script fiber and called from the window thread and the pad thread
bool g_down[256] = {};
uint32_t g_stamp = 0;
HMODULE g_self = nullptr;

void runScript(void* user) { reinterpret_cast<void (*)()>(user)(); }

void fireKey(uint32_t vk, bool was, bool isDown) {
    const WORD scan = static_cast<WORD>(MapVirtualKeyW(vk, MAPVK_VK_TO_VSC));
    const BOOL alt = (GetAsyncKeyState(VK_MENU) & 0x8000) != 0;
    const BOOL ext = vk == VK_INSERT || vk == VK_DELETE || vk == VK_HOME || vk == VK_END || vk == VK_PRIOR || vk == VK_NEXT ||
                     vk == VK_LEFT || vk == VK_RIGHT || vk == VK_UP || vk == VK_DOWN;
    std::vector<KeyboardHandler> hs;
    { std::lock_guard<std::mutex> l(g_keyLock); hs = g_keyHandlers; }
    for (KeyboardHandler h : hs) h(vk, 1, static_cast<BYTE>(scan), ext, alt, was, isDown ? FALSE : TRUE);
}

void onKey(uint32_t vk, int isDown, void*) {
    if (vk >= 256) return;
    const bool was = g_down[vk];
    g_down[vk] = isDown != 0;
    fireKey(vk, was, isDown != 0);
}

uint64_t hRect() { static uint64_t h = shvi_engine_hash("UI_DRAW_RECT"); return h; }
uint64_t hText() { static uint64_t h = shvi_engine_hash("UI_DRAW_TEXT"); return h; }
uint64_t hDisable() { static uint64_t h = shvi_engine_hash("UI_DISABLE_MENU_CONTROLS"); return h; }

void callNative(uint64_t hash, const uint64_t* cells, int n) {
    g_api->native_init(hash);
    for (int i = 0; i < n; ++i) g_api->native_push64(cells[i]);
    g_api->native_call();
}
// ---- Pad -------------------------------------------------------------------
// Under the motor the game window gets no key message from a pad, so the menu never heard one. This reads the pads the
// way the motor does (XInput, and SDL 3 for the DualShock 4 and the DualSense, which XInput does not see) and feeds
// VK_GAMEPAD_* to the key handlers, as ViceHook does. Only reads: nothing is sent to the game and the game's own pad
// input is left alone.
}  // namespace
extern "C" VH_API void logLine(const char* utf8);
namespace {
constexpr WORD kPadDpadUp = 0x0001, kPadDpadDown = 0x0002, kPadDpadLeft = 0x0004, kPadDpadRight = 0x0008, kPadStart = 0x0010,
               kPadBack = 0x0020, kPadLThumb = 0x0040, kPadRThumb = 0x0080, kPadLb = 0x0100, kPadRb = 0x0200, kPadA = 0x1000,
               kPadB = 0x2000, kPadX = 0x4000, kPadY = 0x8000;
struct PadVk { WORD bit; DWORD vk; };
const PadVk kPadVk[] = {
    {kPadDpadUp, VK_GAMEPAD_DPAD_UP}, {kPadDpadDown, VK_GAMEPAD_DPAD_DOWN}, {kPadDpadLeft, VK_GAMEPAD_DPAD_LEFT},
    {kPadDpadRight, VK_GAMEPAD_DPAD_RIGHT}, {kPadStart, VK_GAMEPAD_MENU}, {kPadBack, VK_GAMEPAD_VIEW},
    {kPadLThumb, VK_GAMEPAD_LEFT_THUMBSTICK_BUTTON}, {kPadRThumb, VK_GAMEPAD_RIGHT_THUMBSTICK_BUTTON},
    {kPadLb, VK_GAMEPAD_LEFT_SHOULDER}, {kPadRb, VK_GAMEPAD_RIGHT_SHOULDER}, {kPadA, VK_GAMEPAD_A}, {kPadB, VK_GAMEPAD_B},
    {kPadX, VK_GAMEPAD_X}, {kPadY, VK_GAMEPAD_Y}};

struct XiState { WORD b; BYTE lt, rt; SHORT lx, ly, rx, ry; };
struct XiPacket { DWORD packet; XiState pad; };

struct SdlApi {
    uint32_t (*wasInit)(uint32_t) = nullptr;
    uint32_t* (*getGamepads)(int*) = nullptr;   // SDL_JoystickID list, freed with SDL_free
    void* (*open)(uint32_t) = nullptr;          // SDL_OpenGamepad: ours is a counted reference, the motor's own stays valid
    void (*close)(void*) = nullptr;
    bool (*connected)(void*) = nullptr;
    bool (*button)(void*, int) = nullptr;
    int16_t (*axis)(void*, int) = nullptr;
    void (*release)(void*) = nullptr;           // SDL_free
    bool ready = false;
};
SdlApi g_sdl;
struct SdlPad { uint32_t id; void* pad; };
std::vector<SdlPad> g_sdlPads;
constexpr uint32_t kSdlInitGamepad = 0x00002000u;

void sdlResolve() {
    static ULONGLONG nextTry = 0;
    if (g_sdl.ready || GetTickCount64() < nextTry) return;
    nextTry = GetTickCount64() + 2000;
    HMODULE m = GetModuleHandleW(L"SDL3.dll");  // the motor loads it from its own folder (LARP_SDL_PATH)
    if (!m) return;
    SdlApi a;
    a.wasInit = reinterpret_cast<decltype(a.wasInit)>(GetProcAddress(m, "SDL_WasInit"));
    a.getGamepads = reinterpret_cast<decltype(a.getGamepads)>(GetProcAddress(m, "SDL_GetGamepads"));
    a.open = reinterpret_cast<decltype(a.open)>(GetProcAddress(m, "SDL_OpenGamepad"));
    a.close = reinterpret_cast<decltype(a.close)>(GetProcAddress(m, "SDL_CloseGamepad"));
    a.connected = reinterpret_cast<decltype(a.connected)>(GetProcAddress(m, "SDL_GamepadConnected"));
    a.button = reinterpret_cast<decltype(a.button)>(GetProcAddress(m, "SDL_GetGamepadButton"));
    a.axis = reinterpret_cast<decltype(a.axis)>(GetProcAddress(m, "SDL_GetGamepadAxis"));
    a.release = reinterpret_cast<decltype(a.release)>(GetProcAddress(m, "SDL_free"));
    a.ready = a.wasInit && a.getGamepads && a.open && a.close && a.connected && a.button && a.axis && a.release;
    g_sdl = a;
    if (a.ready) logLine("LX: controle: SDL 3 do motor encontrado");
}

// SDL's pads, in XInput's layout. False when SDL has none to give.
bool readSdlPad(XiState* out, bool* any) {
    sdlResolve();
    if (!g_sdl.ready) return false;
    if (!(g_sdl.wasInit(kSdlInitGamepad) & kSdlInitGamepad)) {
        g_sdlPads.clear();  // the motor stopped SDL: those handles went with it
        return false;
    }
    int n = 0;
    uint32_t* ids = g_sdl.getGamepads(&n);
    // drop the pads that left, take the ones that came
    for (size_t i = 0; i < g_sdlPads.size();) {
        bool still = false;
        for (int k = 0; k < n && ids; ++k) if (ids[k] == g_sdlPads[i].id) { still = true; break; }
        if (!still || !g_sdl.connected(g_sdlPads[i].pad)) { g_sdl.close(g_sdlPads[i].pad); g_sdlPads.erase(g_sdlPads.begin() + long(i)); }
        else ++i;
    }
    for (int k = 0; k < n && ids; ++k) {
        bool have = false;
        for (const SdlPad& s : g_sdlPads) if (s.id == ids[k]) { have = true; break; }
        if (have || g_sdlPads.size() >= 4) continue;
        if (void* p = g_sdl.open(ids[k])) g_sdlPads.push_back({ids[k], p});
    }
    if (ids) g_sdl.release(ids);
    // SDL_GAMEPAD_BUTTON_: SOUTH 0 EAST 1 WEST 2 NORTH 3 BACK 4 START 6 LEFT_STICK 7 RIGHT_STICK 8 LEFT_SHOULDER 9 RIGHT_SHOULDER 10 DPAD 11..14
    static const struct { int b; WORD bit; } map[] = {{0, kPadA}, {1, kPadB}, {2, kPadX}, {3, kPadY}, {4, kPadBack}, {6, kPadStart},
        {7, kPadLThumb}, {8, kPadRThumb}, {9, kPadLb}, {10, kPadRb}, {11, kPadDpadUp}, {12, kPadDpadDown}, {13, kPadDpadLeft}, {14, kPadDpadRight}};
    for (const SdlPad& s : g_sdlPads) {
        *any = true;
        for (const auto& m : map) if (g_sdl.button(s.pad, m.b)) out->b |= m.bit;
        const int lt = g_sdl.axis(s.pad, 4) >> 7, rt = g_sdl.axis(s.pad, 5) >> 7;  // 0..32767 -> 0..255
        if (lt > out->lt) out->lt = BYTE(lt);
        if (rt > out->rt) out->rt = BYTE(rt);
        if (!out->lx && !out->ly) {
            out->lx = g_sdl.axis(s.pad, 0); out->rx = g_sdl.axis(s.pad, 2);
            const int ly = -int(g_sdl.axis(s.pad, 1)), ry = -int(g_sdl.axis(s.pad, 3));  // SDL: down is positive, XInput: up
            out->ly = SHORT(ly > 32767 ? 32767 : ly); out->ry = SHORT(ry > 32767 ? 32767 : ry);
        }
    }
    return *any;
}

// Every pad, merged: XInput's and SDL's. False without any.
bool readPad(VhPad* out) {
    typedef DWORD (WINAPI *Fn)(DWORD, XiPacket*);
    static Fn fn = [] { HMODULE m = LoadLibraryW(L"xinput1_4.dll"); return m ? reinterpret_cast<Fn>(GetProcAddress(m, "XInputGetState")) : nullptr; }();
    XiState s{};
    bool any = false;
    if (fn) {
        for (DWORD i = 0; i < 4; ++i) {
            XiPacket x{};
            if (fn(i, &x) != 0) continue;
            any = true;
            s.b |= x.pad.b;
            if (x.pad.lt > s.lt) s.lt = x.pad.lt;
            if (x.pad.rt > s.rt) s.rt = x.pad.rt;
            if (!s.lx && !s.ly) { s.lx = x.pad.lx; s.ly = x.pad.ly; s.rx = x.pad.rx; s.ry = x.pad.ry; }
        }
    }
    readSdlPad(&s, &any);
    if (!any) return false;
    out->buttons = s.b; out->leftTrigger = s.lt; out->rightTrigger = s.rt;
    out->thumbLX = s.lx; out->thumbLY = s.ly; out->thumbRX = s.rx; out->thumbRY = s.ry;
    return true;
}

volatile LONG g_padQuit = 0;
HANDLE g_padThread = nullptr;
DWORD WINAPI padThread(LPVOID) {
    WORD prev = 0;
    int logged = 0;
    while (!g_padQuit) {
        Sleep(8);
        // Only while the game window has the focus, as for the keyboard.
        DWORD pid = 0;
        GetWindowThreadProcessId(GetForegroundWindow(), &pid);
        VhPad p{};
        WORD now = 0;
        if (pid == GetCurrentProcessId() && readPad(&p)) now = p.buttons;
        const WORD diff = WORD(now ^ prev);
        if (diff) {
            for (const PadVk& m : kPadVk) {
                if (!(diff & m.bit)) continue;
                const bool down = (now & m.bit) != 0;
                if (logged < 12) { char b[64]; wsprintfA(b, "LX: controle: vk=0x%02x %s", unsigned(m.vk), down ? "baixo" : "cima"); logLine(b); ++logged; }
                fireKey(m.vk, !down, down);
            }
            prev = now;
        }
    }
    return 0;
}
}  // namespace

const wchar_t* lxDataDir() {
    static wchar_t dir[MAX_PATH];
    if (!dir[0]) {
        GetModuleFileNameW(g_self, dir, MAX_PATH);
        wchar_t* s = wcsrchr(dir, L'\\');
        if (s) *s = 0;
        // VISE keeps the ASI under natives/; menu settings live next to that managed folder.
        if (s && _wcsicmp(wcsrchr(dir, L'\\') ? wcsrchr(dir, L'\\') + 1 : dir, L"natives") == 0) {
            *wcsrchr(dir, L'\\') = 0;
        }
        wcscat_s(dir, L"\\lx_menu_dados");
        CreateDirectoryW(dir, nullptr);
    }
    return dir;
}

extern "C" {
VH_API void scriptRegister(HMODULE module, void (*main)()) { g_scripts.push_back({module, main}); }
VH_API void scriptUnregister(HMODULE) {}
VH_API void scriptWait(DWORD ms) { if (g_api) g_api->script_wait(ms); }
#include "natives_map.inc"
// The game's natives are bound in the core by name (tag | atStringHash(name)); the menu asks by the game's own id.
static uint64_t mapNative(uint64_t id) {
#ifdef LX_MENU_PENGVIN
    return id;  // PengVIn resolves the title's original IDs in its own registry.
#else
    unsigned lo = 0, hi = kNativeMapCount;
    while (lo < hi) {
        unsigned mid = (lo + hi) / 2;
        if (kNativeMap[mid].raw < id) lo = mid + 1; else hi = mid;
    }
    return (lo < kNativeMapCount && kNativeMap[lo].raw == id) ? kNativeMap[lo].engine : id;
#endif
}
VH_API void logLine(const char* utf8);
VH_API void nativeInit(uint64_t id) {
    const uint64_t h = mapNative(id);
    // Each native id is checked once; a missing one is logged, so "nothing happens" has a reason on record.
    static std::unordered_set<uint64_t> seen;
    if (seen.size() < 4096 && seen.insert(id).second) {
        if (SHVI_API_HAS(g_api, native_exists) && g_api->native_exists && !g_api->native_exists(h)) {
            char b[96]; wsprintfA(b, "LX: native NAO existe neste motor: %08x%08x (motor %08x%08x)", unsigned(id >> 32), unsigned(id), unsigned(h >> 32), unsigned(h));
            logLine(b);
        }
    }
    g_api->native_init(h);
}
VH_API void nativePush64(uint64_t cell) { g_api->native_push64(cell); }
VH_API uint64_t* nativeCall() { return g_api->native_call(); }
VH_API BOOL nativeExists(uint64_t id) { const uint64_t h = mapNative(id); return g_api && SHVI_API_HAS(g_api, native_exists) && g_api->native_exists && g_api->native_exists(h); }
VH_API void keyboardHandlerRegister(KeyboardHandler h) { std::lock_guard<std::mutex> l(g_keyLock); g_keyHandlers.push_back(h); }
VH_API void keyboardHandlerUnregister(KeyboardHandler h) {
    std::lock_guard<std::mutex> l(g_keyLock);
    for (size_t i = 0; i < g_keyHandlers.size(); ++i) if (g_keyHandlers[i] == h) { g_keyHandlers.erase(g_keyHandlers.begin() + long(i)); break; }
}
VH_API void blockGameInput(uint32_t) {
    if (g_api) callNative(hDisable(), nullptr, 0);  // once per frame while the menu is open (the menu loop calls this)
}
VH_API BOOL getPadState(VhPad* out) { return out && readPad(out) ? TRUE : FALSE; }
VH_API void drawRect(float x, float y, float w, float h, uint32_t rgba) {
    if (!g_api) return;
    uint64_t c[5] = {shvi_f2u(x), shvi_f2u(y), shvi_f2u(w), shvi_f2u(h), rgba};
    callNative(hRect(), c, 5);
}
VH_API void drawTextFont(const char* utf8, float x, float y, float size, uint32_t rgba, int align, int font) {
    if (!g_api || !utf8 || !*utf8) return;
    if (font < 0 || font > 2) font = 0;  // the overlay knows three faces; anything else is the regular one
    // VISE accepts a fraction of the viewport height. The older host accepts its own font scale.
#ifdef LX_MENU_PENGVIN
    constexpr bool viewportSize = true;
#else
    static const bool viewportSize = GetModuleHandleW(L"vise_core.dll") != nullptr;
#endif
    const float scale = viewportSize ? size : size * 1.33f / 0.06f;
    uint64_t c[7] = {shvi_p2u(utf8), shvi_f2u(x), shvi_f2u(y), shvi_f2u(scale), static_cast<uint64_t>(static_cast<int64_t>(font)), rgba, static_cast<uint64_t>(align)};
    callNative(hText(), c, 7);
}
VH_API void drawText(const char* utf8, float x, float y, float size, uint32_t rgba, int align) { drawTextFont(utf8, x, y, size, rgba, align, 0); }
VH_API int createTexture(const char*) { return -1; }  // the overlay has no image path: round corners fall back to square
VH_API void drawImage(int, float, float, float, float, float) {}
VH_API void showNotification(const char* utf8) {
    if (g_api && SHVI_API_HAS(g_api, hud_subtitle_show) && g_api->hud_subtitle_show) g_api->hud_subtitle_show(utf8, 3000);
}
VH_API BOOL spawnObject(uint64_t, Vector3, Object*) { return FALSE; }
VH_API BOOL spawnVehicle(uint64_t, Vector3, float, Vehicle*) { return FALSE; }  // the menu spawns through the game itself
VH_API BOOL spawnPed(uint64_t, Vector3, float, Ped*) { return FALSE; }
static void* titleImageAt(uintptr_t address) {
    MEMORY_BASIC_INFORMATION info{};
    if (!VirtualQuery(reinterpret_cast<void*>(address), &info, sizeof(info)) || info.State != MEM_COMMIT ||
        (info.Protect & (PAGE_NOACCESS | PAGE_GUARD)) || info.AllocationBase != reinterpret_cast<void*>(address) ||
        info.RegionSize < 0x400) return nullptr;
    const auto* dos = reinterpret_cast<const IMAGE_DOS_HEADER*>(address);
    if (dos->e_magic != IMAGE_DOS_SIGNATURE || dos->e_lfanew <= 0 ||
        size_t(dos->e_lfanew) > info.RegionSize - sizeof(IMAGE_NT_HEADERS64)) return nullptr;
    const auto* nt = reinterpret_cast<const IMAGE_NT_HEADERS64*>(address + dos->e_lfanew);
    constexpr uint32_t titleStamp = 1794606036u;
    if (nt->Signature != IMAGE_NT_SIGNATURE || nt->OptionalHeader.Magic != IMAGE_NT_OPTIONAL_HDR64_MAGIC ||
        nt->FileHeader.TimeDateStamp != titleStamp || nt->OptionalHeader.SizeOfImage < 0x01000000u) return nullptr;
    g_stamp = titleStamp;
    return reinterpret_cast<void*>(address);
}

VH_API void* getGameBase() {
    static void* base = [] {
        if (const auto module = GetModuleHandleW(L"game_scarlett_master.exe")) {
            if (auto* title = titleImageAt(reinterpret_cast<uintptr_t>(module))) return title;
        }
        // The Vulkan loader usually maps the title at its preferred PE image base.
        if (auto* title = titleImageAt(0x140000000ull)) return title;
        MEMORY_BASIC_INFORMATION mbi{};
        uintptr_t lastAlloc = 0;
        for (uintptr_t a = 0x10000; a < 0x00007FFFFFFE0000ull;) {
            if (!VirtualQuery(reinterpret_cast<void*>(a), &mbi, sizeof mbi)) break;
            const uintptr_t ab = reinterpret_cast<uintptr_t>(mbi.AllocationBase);
            const bool readable = mbi.State == MEM_COMMIT && !(mbi.Protect & (PAGE_NOACCESS | PAGE_GUARD));
            if (ab && ab != lastAlloc && readable && mbi.RegionSize >= 0x1000) {
                lastAlloc = ab;
                if (auto* title = titleImageAt(ab)) return title;
            }
            a = reinterpret_cast<uintptr_t>(mbi.BaseAddress) + mbi.RegionSize;
        }
        logLine("LX: base do jogo NAO encontrada");
        return static_cast<void*>(nullptr);
    }();
    return base;
}
VH_API uint32_t getGameVersion() { getGameBase(); return g_stamp; }
VH_API uint32_t getHookVersion() { return 1; }
// Async natives (vehicle, ped, item) go through the core: it supplies the script type and the calling script.
int lxNativeTask(uint64_t id, uint64_t typeHash, const uint64_t* args, uint32_t argc, uint64_t* task) {
    if (!g_api || !SHVI_API_HAS(g_api, script_native_task) || !g_api->script_native_task) return SHVI_E_UNSUPPORTED;
    return g_api->script_native_task(mapNative(id), typeHash, args, argc, task);
}
int lxTaskPin(uint64_t task, uint64_t* pin) {
    if (!g_api || !SHVI_API_HAS(g_api, script_object_pin) || !g_api->script_object_pin) return SHVI_E_UNSUPPORTED;
    return g_api->script_object_pin(task, pin);
}
int lxTaskUnpin(uint64_t pin) {
    if (!g_api || !SHVI_API_HAS(g_api, script_object_unpin) || !g_api->script_object_unpin) return SHVI_E_UNSUPPORTED;
    return g_api->script_object_unpin(pin);
}
int lxTaskDone(uint64_t task, int32_t* done) {
    if (!g_api || !SHVI_API_HAS(g_api, script_task_is_completed) || !g_api->script_task_is_completed) return SHVI_E_UNSUPPORTED;
    return g_api->script_task_is_completed(task, done);
}
int lxOwnerTick() {
    if (!g_api || !SHVI_API_HAS(g_api, script_owner_tick) || !g_api->script_owner_tick) return 0;
    return g_api->script_owner_tick();
}

VH_API void logLine(const char* utf8) {
    if (!utf8) return;
    if (g_api && g_api->log) g_api->log(utf8);
    // Own log next to the menu's settings, so a failure can be read after a session.
    static wchar_t path[MAX_PATH];
    if (!path[0]) { wcscpy_s(path, lxDataDir()); wcscat_s(path, L"\\menu.log"); }
    HANDLE f = CreateFileW(path, FILE_APPEND_DATA, FILE_SHARE_READ | FILE_SHARE_WRITE, nullptr, OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (f != INVALID_HANDLE_VALUE) {
        SYSTEMTIME t; GetLocalTime(&t);
        char head[48]; int n = wsprintfA(head, "%02d:%02d:%02d ", t.wHour, t.wMinute, t.wSecond);
        DWORD w; WriteFile(f, head, DWORD(n), &w, nullptr); WriteFile(f, utf8, DWORD(strlen(utf8)), &w, nullptr); WriteFile(f, "\r\n", 2, &w, nullptr);
        CloseHandle(f);
    }
}
}

extern "C" __declspec(dllexport) int shvi_plugin_load(const shvi_api* a) {
    if (!shvi_api_compatible(a)) return SHVI_E_ABI_MISMATCH;
    g_api = a;
    int rc = a->keyboard_register(&onKey, nullptr);
    if (rc != SHVI_OK) return rc;
    for (const Reg& r : g_scripts) {
        rc = a->script_register(&shvi_module_anchor, runScript, reinterpret_cast<void*>(r.fn));
        if (rc != SHVI_OK) return rc;
    }
#ifndef LX_MENU_PENGVIN
    g_padQuit = 0;
    g_padThread = CreateThread(nullptr, 0, padThread, nullptr, 0, nullptr);
#endif
    return SHVI_OK;
}
extern "C" __declspec(dllexport) void shvi_plugin_unload(void) {
    if (g_padThread) {
        InterlockedExchange(&g_padQuit, 1);
        WaitForSingleObject(g_padThread, 500);
        CloseHandle(g_padThread);
        g_padThread = nullptr;
    }
    if (g_api) g_api->module_unregister(&shvi_module_anchor);
}
