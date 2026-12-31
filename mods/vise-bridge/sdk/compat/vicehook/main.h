#ifndef VISE_COMPAT_VICEHOOK_MAIN_H
#define VISE_COMPAT_VICEHOOK_MAIN_H

/*
 * VISE clean-room MIT compatibility header: ViceHook.dll C ABI declarations.
 *
 * Plugins targeting ViceHook link against ViceHook.lib (importing ViceHook.dll)
 * and register script fibers and keyboard callbacks from DllMain.
 */

#if defined(_WIN32)
#  ifndef WIN32_LEAN_AND_MEAN
#    define WIN32_LEAN_AND_MEAN
#  endif
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <windows.h>
#else
typedef void* HMODULE;
typedef unsigned int DWORD;
typedef unsigned short WORD;
typedef unsigned char BYTE;
typedef short SHORT;
#endif

#ifdef __cplusplus
#  include <cstddef>
#  include <cstdint>
#else
#  include <stddef.h>
#  include <stdint.h>
#  include <stdbool.h>
#endif

#include "types.h"

#ifdef __cplusplus
#  define VH_EXTERN_C extern "C"
#else
#  define VH_EXTERN_C
#endif

#ifndef VH_API
#  if defined(_WIN32)
#    ifdef VICEHOOK_BUILDING
#      define VH_API VH_EXTERN_C __declspec(dllexport)
#    else
#      define VH_API VH_EXTERN_C __declspec(dllimport)
#    endif
#  else
#    define VH_API VH_EXTERN_C __attribute__((visibility("default")))
#  endif
#endif

/* Cooperative script fibers */
VH_API void scriptRegister(HMODULE module, void (*main)(void));
VH_API void scriptRegisterAdditionalThread(HMODULE module, void (*main)(void));
VH_API void scriptUnregister(HMODULE module);
VH_API void scriptWait(DWORD ms);

#ifndef WAIT
#  define WAIT(ms) scriptWait(ms)
#endif

/* 64-bit native invocation */
VH_API void nativeInit(uint64_t id);
VH_API void nativePush64(uint64_t cell);
VH_API uint64_t* nativeCall(void);
VH_API BOOL nativeExists(uint64_t id);

/* Keyboard and controller input */
typedef void (*KeyboardHandler)(
    DWORD key,
    WORD repeats,
    BYTE scanCode,
    BOOL isExtended,
    BOOL isWithAlt,
    BOOL wasDownBefore,
    BOOL isUpNow);

VH_API void keyboardHandlerRegister(KeyboardHandler handler);
VH_API void keyboardHandlerUnregister(KeyboardHandler handler);

#define VH_BLOCK_KEYBOARD 1u
#define VH_BLOCK_PAD_NAV  2u
VH_API void blockGameInput(uint32_t what);
VH_API void blockGameKey(int vk);

typedef struct VhPad {
    WORD buttons;
    BYTE leftTrigger;
    BYTE rightTrigger;
    SHORT thumbLX;
    SHORT thumbLY;
    SHORT thumbRX;
    SHORT thumbRY;
} VhPad;

VH_API BOOL getPadState(VhPad* out);

/* 2D overlay drawing (0..1 normalized coordinates, 0xRRGGBBAA color) */
VH_API void drawRect(float x, float y, float w, float h, uint32_t rgba);
VH_API void drawText(const char* utf8, float x, float y, float size, uint32_t rgba, int align);
VH_API int createTexture(const char* utf8Path);
VH_API void drawImage(int texture, float x, float y, float w, float h, float opacity);
VH_API void showNotification(const char* utf8);

/* Overlay extensions (ViceHook larp-support branch and Leonida Undead's ViceHook).
 * drawTextFont fonts: 0 Segoe UI semibold (drawText's), 1 Impact, 2 Bahnschrift bold
 * condensed, 3 Bahnschrift semibold semi-condensed, 4 Bahnschrift light, 5 Georgia. */
VH_API void drawTextFont(const char* utf8, float x, float y, float size, uint32_t rgba, int align, int font);
/* Filled polygon, n (3..64) points as x, y pairs in 0..1 of the window. */
VH_API void drawPoly(const float* xy, int n, uint32_t rgba);
/* Line in 0..1 of the window; width in 0..1 of the window's height. */
VH_API void drawLine(float x1, float y1, float x2, float y2, float width, uint32_t rgba);
/* What is drawn up to endMask shows only through the w x h (at most 512 x 512)
 * opacity grid (rows from the top, 0 hidden, 255 shown) stretched over the window. */
VH_API void beginMask(const uint8_t* alpha, int w, int h);
VH_API void endMask(void);
/* Adds the picture's light to what is under it (black adds nothing), its colour
 * multiplied by tint's rgb; tint's low byte is the strength, 128 = as is. */
VH_API void drawImageAdd(int texture, float x, float y, float w, float h, uint32_t tint);
/* Decodes textures ahead of time, so the first frame that draws them doesn't wait. */
VH_API void preloadTextures(const int* ids, int n);
/* Frees a texture's decoded pixels; it is decoded again if drawn later. */
VH_API void releaseTexture(int texture);

/* Cached overlay layers (0.21.0) */
VH_API int layerBegin(int layer);
VH_API void layerEnd(void);
VH_API void layerDraw(int layer, float dx, float dy);
VH_API void layerFree(int layer);

/* Styled text (0.21.0) */
#define VH_TEXT_ONE_LINE 0
#define VH_TEXT_WRAP 1
#define VH_TEXT_SHRINK 2
typedef struct VhTextStyle {
    uint32_t size;
    int font;
    float textSize;
    uint32_t rgba, rgbaBottom;
    float outline;
    uint32_t outlineRgba;
    float shadowX, shadowY, shadowBlur;
    uint32_t shadowRgba;
    float tracking;
    int noKerning, align, fit;
    float lineSpacing;
} VhTextStyle;
VH_API int textStyleCreate(const VhTextStyle* style);
VH_API void drawTextStyled(const char* utf8, float x, float y, float w, float h, int style);

/* Linear gradient rectangles and nested clip rectangles (0.24.0) */
VH_API void drawGradient(float x, float y, float w, float h, uint32_t from, uint32_t to,
                         int across, float radius, float line);
VH_API void clipBegin(float x, float y, float w, float h);
VH_API void clipEnd(void);

/* World spawning and weapon helpers */
VH_API BOOL spawnObject(uint64_t modelKey, Vector3 pos, Object* out);
VH_API BOOL spawnVehicle(uint64_t modelKey, Vector3 pos, float heading, Vehicle* out);
VH_API BOOL spawnPed(uint64_t modelKey, Vector3 pos, float heading, Ped* out);
VH_API BOOL giveWeapon(Ped ped, uint32_t weaponKey);
VH_API int getVehicleParts(Vehicle vehicle, uint32_t* out, int cap);
/* 0.29.2: 1 fits, 0 incompatible, -1 unknown (including unavailable catalogue). */
VH_API int vehicleModFits(Vehicle vehicle, uint32_t part);
VH_API BOOL addVehiclePart(Vehicle vehicle, uint32_t part);
VH_API BOOL removeVehiclePart(Vehicle vehicle, uint32_t part);

/* Per-vehicle handling fields (0.22.0 - 0.30.0) */
#define VH_HANDLING_MASS 0x4BC594CBu
#define VH_HANDLING_TOP_SPEED 0xB52D7A76u
#define VH_HANDLING_SPEED_CAP 0x03F0E258u
#define VH_HANDLING_TURN_CAP 0xA53EB712u
#define VH_HANDLING_UPSHIFT 0x138D6563u
#define VH_HANDLING_GEAR_COUNT 0xF74439D3u
#define VH_HANDLING_GEAR_RATIO(n) (0x1A356EF1u + (uint32_t)(n))
#define VH_HANDLING_GRIP 0x6FAD1258u
#define VH_HANDLING_BRAKE_FORCE 0x16AA4AD2u
#define VH_HANDLING_TRACTION_BIAS 0x5AE5DD39u
#define VH_HANDLING_LOW_SPEED_TRACTION_LOSS 0x320358FFu
#define VH_HANDLING_STEERING_LOCK 0x4E509B0Du
#define VH_HANDLING_HANDBRAKE_FORCE 0x69876089u
#define VH_HANDLING_WHEEL_MASS 0x80EFA1C7u
#define VH_HANDLING_BRAKE_BIAS 0xDE308644u
VH_API BOOL vehicleHandlingSet(Vehicle vehicle, uint32_t field, float value);
VH_API BOOL vehicleHandlingGet(Vehicle vehicle, uint32_t field, float* out);
VH_API void vehicleHandlingReset(Vehicle vehicle);

/* Entity pool capacity and per-script mission entity counts (0.21.0 - 0.22.0) */
#ifndef VH_WORLD_PEDS
#  define VH_WORLD_PEDS 0
#  define VH_WORLD_VEHICLES 1
#  define VH_WORLD_OBJECTS 2
#  define VH_WORLD_PICKUPS 3
#endif
VH_API BOOL poolCapacity(int kind, int* used, int* max);
typedef struct VhScriptSpawns {
    uint32_t thread;
    uint32_t script;
    int vehicles, peds, objects;
} VhScriptSpawns;
VH_API BOOL scriptSpawnCount(int kind, int* count, int* limit);
VH_API int scriptSpawnCounts(VhScriptSpawns* out, int cap);

/* Story helpers */
VH_API BOOL addStoryCash(void);
VH_API int flowRun(const char* line, char* out, int cap);
VH_API uint32_t holdGameSaves(DWORD ms);
VH_API void dropHeldSaves(uint32_t bits);
VH_API int autosaveRunning(void);

/* Host metadata and logging */
VH_API uint32_t getGameVersion(void);
VH_API int getGameBuildName(char* out, int cap);
VH_API bool gameStoryKnown(void);
VH_API uint32_t getHookVersion(void);
VH_API void logLine(const char* utf8);
VH_API void* getGameBase(void);
VH_API int getNativeCount(void);
VH_API int getLayerName(char* out, int cap);
VH_API int getLogPath(char* out, int cap);
VH_API int getPatterns(char* out, int cap);
VH_API int getHookBuild(char* out, int cap);

/* 0.30.0 scene controls run on the script thread. Origin is optional
 * (x, y, z, heading). State bits are loaded (1), started (2), playing (4).
 * List and reminders return the total even if cap is smaller. */
#define VH_SCENE_BOOL 1
#define VH_SCENE_INT 2
#define VH_SCENE_FLOAT 3
#define VH_SCENE_HASH 4
VH_API int animSceneMake(uint32_t scene, const float* origin);
VH_API BOOL animSceneRelease(int id);
VH_API BOOL animSceneBind(int id, uint32_t entry, Entity entity);
VH_API BOOL animSceneStart(int id);
VH_API BOOL animSceneEnter(int id, Ped ped, uint32_t entry);
VH_API int animSceneState(int id, uint32_t* state);
VH_API BOOL animSceneSet(int id, uint32_t var, int kind, double value);
VH_API BOOL animSceneGet(int id, uint32_t var, int kind, double* out);
VH_API int animSceneList(int* out, int cap);

/* Last complete Home card. Unknown kinds are reported as zero. */
#define VH_REMINDER_TEXT 1
#define VH_REMINDER_SOCIAL 2
#define VH_REMINDER_NEWS 3
typedef struct VhPhoneReminder {
    uint32_t source;
    uint32_t title;
    uint32_t action;
    int kind;
} VhPhoneReminder;
VH_API int phoneReminders(VhPhoneReminder* out, int cap);

/* Phone home, screen overlay and text message store (0.24.0 - 0.29.2) */
#define VH_PHONE_TILE_BADGE 1
VH_API int phoneHomeApps(uint32_t* out, int cap);
VH_API int phoneHomeStatus(uint32_t* ids, uint32_t* flags, int cap);
VH_API int phoneHomeGeneration(void);
VH_API uint32_t phoneFocusedApp(void);
VH_API BOOL phoneScreenShow(int layer);
VH_API BOOL phoneScreenOpen(void);

typedef struct VhPhoneThread {
    uint32_t thread;
    int messages;
    uint32_t newest;
    int unread;
} VhPhoneThread;
VH_API int phoneThreads(VhPhoneThread* out, int cap);
VH_API int phoneMessages(uint32_t thread, uint32_t* out, int cap);
VH_API int phoneMessageState(uint32_t message);

/* Radio stations (0.24.0) */
VH_API uint32_t radioStationAdd(const char* id, const char* name, const wchar_t* folder);
VH_API BOOL radioStationRemove(uint32_t station);
VH_API BOOL radioStationIcon(uint32_t station, uint64_t icon);
VH_API BOOL radioStationTune(uint32_t station);
VH_API uint32_t radioStationNow(void);

/* Ped bone translation and scale overrides (0.28.1) */
VH_API BOOL pedBoneTransformSet(Ped ped, int boneTag,
                                float tx, float ty, float tz,
                                float sx, float sy, float sz);
VH_API void pedBoneTransformClear(Ped ped, int boneTag);

/* Pause menu rows, alerts and Settings rows (0.28.1 - 0.29.2) */
typedef void (*VhPauseRowFn)(int id, void* ctx);
typedef struct VhPauseRowInfo {
    int ready, inList, focused, opened, pageOpen;
} VhPauseRowInfo;
VH_API int pauseRowAdd(const char* label, const char* text, VhPauseRowFn fn, void* ctx);
VH_API BOOL pauseRowRemove(int id);
VH_API BOOL pauseRowInfo(int id, VhPauseRowInfo* out);
VH_API BOOL pauseRowPass(int id, BOOL pass);

VH_API int alertOpen(const char* heading, const char* body, const char* buttons);
VH_API BOOL alertUpdate(int id, const char* heading, const char* body, const char* buttons);
VH_API int alertPoll(int id);
VH_API int alertState(int id);
VH_API BOOL alertClose(int id);

VH_API int settingsSectionAdd(const char* label);
VH_API BOOL settingsSectionRemove(int id);
typedef void (*VhSettingsRowFn)(int id, void* ctx);
VH_API int settingsRowAdd(int section, const char* label, VhSettingsRowFn fn, void* ctx);
VH_API BOOL settingsRowRemove(int id);

/* Item info, prices, wardrobe and weapon wheel items (0.29.2) */
VH_API BOOL itemInfoAdd(uint32_t newKey, uint32_t cloneKey);
VH_API BOOL itemInfoRemove(uint32_t key);
VH_API BOOL itemInfoHas(uint32_t key);
VH_API BOOL itemPriceAdd(uint32_t item, uint32_t like);
VH_API BOOL itemPriceRemove(uint32_t item);
VH_API BOOL itemPriceHas(uint32_t item);
VH_API int wardrobeItems(Ped ped, uint32_t* out, int cap);
VH_API BOOL wheelItemAdd(uint32_t key);
VH_API BOOL wheelItemRemove(uint32_t key);
VH_API BOOL wheelItemHas(uint32_t key);

/* Input ownership stack and shared entity ownership tags (0.21.0) */
VH_API int inputOwnerPush(HMODULE module, const char* name, uint32_t block);
VH_API BOOL inputOwnerPop(int id);
VH_API BOOL inputOwnerIsTop(int id);
VH_API int inputOwnerTop(char* name, int cap);
VH_API BOOL entityOwnerSet(Entity entity, const char* owner);
VH_API int entityOwnerGet(Entity entity, char* out, int cap);
VH_API int entitiesOwnedBy(const char* owner, Entity* out, int cap);

/* Plugin inventory, manifest requirements, support bundle and deferred reload */
#define VH_PLUGIN_NEEDS 0x20564802u
VH_API void pluginsReload(void);
VH_API int getPluginCount(void);
VH_API int getPluginInfo(int index, char* name, int cap, uint32_t* error);
VH_API int getPluginNeeds(int index, char* out, int cap);
VH_API BOOL supportBundle(char* outPath, int cap);
VH_API void requestPluginReload(void);

/* Game-font styled text, vehicle plates, nearest paint, camera view mode and pedals (0.21.0 - 0.29.2) */
VH_API void drawGameText(const char* font, const char* utf8,
                         float x, float y, float w, float h, int style);
VH_API BOOL vehiclePlateGet(Vehicle v, char* out, int cap);
VH_API BOOL vehiclePlateSet(Vehicle v, const char* text);
VH_API BOOL paintNearest(int slot, uint32_t rgb,
                         uint32_t* part, uint32_t* colour, float* distance);
VH_API BOOL vehiclePaintNearest(Vehicle vehicle, int slot, uint32_t rgb,
                                uint32_t* part, uint32_t* colour, float* distance);
VH_API int cameraViewMode(void);
VH_API BOOL cameraViewModeSet(int mode);
#define VH_PEDAL_GAS   0
#define VH_PEDAL_BRAKE 1
VH_API BOOL vehiclePedal(Ped vehicle, int pedal, float value, int ms);

/* Host hotkeys and diagnostics */
#define VH_KEY_CONSOLE 0
#define VH_KEY_RELOAD  1
#define VH_KEY_COUNT   2
VH_API int getHookKey(int which);
VH_API BOOL setHookKey(int which, int vk);
VH_API void setPerfLog(BOOL on);
VH_API BOOL gameInView(void);
/* ViceHook 0.38.0 */
VH_API BOOL gravitySet(HMODULE module, float strength);
VH_API BOOL gravityReset(HMODULE module);
VH_API float gravityGet(void);
VH_API int getHookKeyDefault(int which);
VH_API int getHookKeyName(int which, char* out, int cap);
VH_API BOOL resetHookKeys(void);
VH_API void passHookKeys(int ms);

/* Screenshot capture (0.21.0): saves the game frame as a PNG at utf8Path
 * (relative to ViceHook's folder unless absolute). Returns a positive request id
 * or 0 on refusal; captureScreenState reports 0 waiting, 1 written, -1 error/timeout. */
VH_API int captureScreen(const char* utf8Path, BOOL overlay);
VH_API int captureScreenState(int id);

/* Multi-line text height measurement, live key state, and per-frame gamepad holds (0.31.0 - 0.32.0) */
VH_API float getTextHeight(const char* utf8, float size, int font);
VH_API BOOL keyIsDown(int vk);

#define VH_PADMASK_LT          0x10000u
#define VH_PADMASK_RT          0x20000u
#define VH_PADMASK_LEFT_STICK  0x40000u
#define VH_PADMASK_RIGHT_STICK 0x80000u
VH_API BOOL holdGamePad(HMODULE module, const char* owner, uint32_t mask);

/* World projection, nearby entity query, synchronous raycast, batch ped bones and game state (0.32.0) */
VH_API BOOL worldToScreen(const Vector3* at, float* x, float* y);
VH_API int worldGetNear(int kind, const Vector3* pos, float radius, Entity* out, int cap);

#define VH_RAY_ALL           (-1)
#define VH_RAY_GLASS_STOPS   4
#define VH_RAY_THROUGH_GLASS 7
typedef struct VhRayHit {
    Vector3 pos;
    Vector3 normal;
    Entity entity;
} VhRayHit;
VH_STATIC_ASSERT(sizeof(VhRayHit) == 48, "VhRayHit keeps its size for good");
VH_API int raycast(const Vector3* from, const Vector3* to, int flags, Entity ignore, int options, VhRayHit* hit);

#define VH_BONE_ROTATION  1
#define VH_BONE_TRANSFORM 2
#define VH_BONE_CLEAR     4
typedef struct VhBonePose {
    int tag;
    int flags;       /* VH_BONE_* */
    float rot[3];    /* X, Y, Z in degrees */
    float pos[3];    /* metres, at most 1 each way */
    float scale[3];  /* 0.1 to 4; 1 is the bone's own size */
    int result;      /* written by the call */
} VhBonePose;
VH_STATIC_ASSERT(sizeof(VhBonePose) == 48, "VhBonePose keeps its size for good");
VH_API int pedBonesSet(Ped ped, VhBonePose* bones, int n, int stride);

#define VH_STATE_LOADING    1u
#define VH_STATE_FADED_OUT  2u
#define VH_STATE_FADING     4u
#define VH_STATE_MAP        8u
#define VH_STATE_PAUSE_MENU 16u
#define VH_STATE_PAUSED     32u
#define VH_STATE_SWITCHING  64u
#define VH_STATE_CUTSCENE   128u
#define VH_STATE_DEAD       256u
#define VH_STATE_SHOP_MENU  512u
#define VH_STATE_PHONE      1024u
#define VH_STATE_MENU       2048u
#define VH_STATE_NOT_READY  0x80000000u
VH_API uint32_t gameState(uint32_t* known);

/* Per-plugin INI config and rolling log helpers (0.32.0) */
VH_API int configGetInt(const char* section, const char* key, int def);
VH_API float configGetFloat(const char* section, const char* key, float def);
VH_API BOOL configGetBool(const char* section, const char* key, BOOL def);
VH_API int configGetString(const char* section, const char* key, const char* def, char* out, int cap);
VH_API BOOL configSet(const char* section, const char* key, const char* value);
VH_API int configVersion(void);
VH_API BOOL modLog(const char* utf8);
VH_API int configGetStringIn(const char* iniPath, const char* section, const char* key,
                             const char* def, char* out, int cap);
VH_API BOOL configSetIn(const char* iniPath, const char* section, const char* key, const char* value);
VH_API int configVersionIn(const char* iniPath);
VH_API BOOL modLogIn(const char* logPath, const char* utf8);

/* Phone tile notification dot (0.33.0) */
VH_API BOOL phoneAppBadge(uint32_t id, BOOL on);

/* Fault-isolated / held plugin tracking (0.32.0) */
#define VH_PLUGIN_SET_ASIDE 0x20564803u
#define VH_PLUGIN_HELD      0x20564804u
VH_API int turnPluginOn(const char* file);
VH_API int getModAside(const char* id, char* why, int cap);

/* Pause-menu save holds and save backup/restore queue (0.32.0) */
VH_API BOOL holdPauseSave(DWORD ms, const char* why);
VH_API int pauseSavesRefused(void);

#define VH_SAVES_OFF       (-1)
#define VH_SAVES_IDLE      0
#define VH_SAVES_BUSY      1
#define VH_SAVES_PENDING   2
#define VH_SAVES_FINISHING 3
#define VH_SAVES_ASKING    4
VH_API int savesState(void);
VH_API int savesInfo(char* out, int cap);
VH_API int savesList(char* out, int cap);
VH_API int savesBackup(void);
VH_API int savesRestore(const char* id);
VH_API int savesCancel(void);

/* Full ViceHook 0.34.0 parity surfaces (0.21.0 - 0.33.0) */
VH_API void drawBlur(float x, float y, float w, float h, float strength, uint32_t tint);

VH_API int catalogGet(const char* kind, char* out, int cap);
VH_API int catalogGetError(char* out, int cap);

#define VH_PART_RIM_SIZE    0x3D37E0DFu
#define VH_PART_WHEEL_SIZE  0x50A76E0Eu
#define VH_PART_WHEEL_WIDTH 0x96BEECA0u
VH_API BOOL vehiclePartValue(uint32_t part, uint32_t field, float* out);

VH_API int thumbGet(const char* kind, const char* key, int size);
VH_API int thumbGetError(char* out, int cap);

VH_API BOOL vehicleSirenTraffic(Vehicle vehicle, BOOL on);

VH_API BOOL weaponStatGet(uint32_t weapon, const char* stat, float* value);
VH_API BOOL weaponStatSet(uint32_t weapon, const char* stat, float value);
VH_API BOOL weaponStatClear(uint32_t weapon, const char* stat);

typedef struct VhAmmo {
    uint32_t weapon;
    int32_t magazineSize;
    int32_t rounds;
    int32_t total;
} VhAmmo;
VH_STATIC_ASSERT(sizeof(VhAmmo) == 16, "VhAmmo ABI size");
VH_API int pedAmmo(Ped ped, VhAmmo* out, int cap);
VH_API BOOL pedAmmoSet(Ped ped, uint32_t weapon, int rounds, int total);

VH_API BOOL awardAdd(uint32_t newKey, uint32_t item, uint32_t like);
VH_API BOOL awardRemove(uint32_t key);
VH_API BOOL awardHas(uint32_t key);

typedef struct VhWheel {
    float radius;
    float rotationSpeed;
    float load;
    float driveShare;
    uint32_t driven;
} VhWheel;
VH_STATIC_ASSERT(sizeof(VhWheel) == 20, "VhWheel ABI size");
VH_API int vehicleWheels(Ped vehicle, VhWheel* out, int cap);

typedef struct VhUpdate {
    char name[64];
    char current[24];
    char latest[24];
    int newer;
    int answered;
    char file[128];
    char sha256[65];
    char url[200];
} VhUpdate;
VH_STATIC_ASSERT(sizeof(VhUpdate) == 516, "VhUpdate ABI size");
VH_API int updatesState(void);
VH_API void updatesAnswer(BOOL yes);
VH_API BOOL updatesCheck(void);
VH_API int updatesStatus(int* requests);
VH_API int updatesList(VhUpdate* out, int cap);

VH_API int hudTextCard(const char* sender, const char* text, uint64_t picture, float seconds, int layer);
VH_API int hudTextCardStatus(int id);
VH_API BOOL hudTextCardOpened(int id);
VH_API void hudTextCardClear(int id);

VH_API int textureSwapAdd(const char* store, uint64_t offset, uint32_t storedSize, uint32_t size, const void* bytes);
VH_API BOOL textureSwapRemove(int id);
VH_API int textureReplace(const char* store, uint64_t key, const char* png);
VH_API int textureSwapReads(int id);

VH_API int pedsDressed(Ped* out, int cap);

typedef struct VhWornPiece {
    uint32_t item;
    uint32_t category;
} VhWornPiece;
VH_STATIC_ASSERT(sizeof(VhWornPiece) == 8, "VhWornPiece ABI size");
VH_API int pedWorn(Ped ped, VhWornPiece* out, int cap);
VH_API BOOL pedWornRemove(Ped ped, uint32_t item);
VH_API BOOL pedWornRemoveCategories(Ped ped, const uint32_t* categories, int count);

typedef struct VhWornKey {
    uint32_t item;
    uint32_t category;
    uint8_t key[12];
    uint32_t hasKey;
} VhWornKey;
VH_STATIC_ASSERT(sizeof(VhWornKey) == 24, "VhWornKey ABI size");
VH_API int pedWornKeys(Ped ped, VhWornKey* out, int cap);
VH_API BOOL pedWornEquip(Ped ped, const uint8_t* key);

typedef struct VhBodyControl {
    uint32_t id;
    float value;
} VhBodyControl;
VH_STATIC_ASSERT(sizeof(VhBodyControl) == 8, "VhBodyControl ABI size");
VH_API int pedBody(Ped ped, VhBodyControl* out, int cap);
VH_API BOOL pedBodySet(Ped ped, uint32_t id, float value);

typedef struct VhPhoneContact {
    uint32_t contact;
    int simCount;
    uint32_t sims[4];
} VhPhoneContact;
VH_STATIC_ASSERT(sizeof(VhPhoneContact) == 24, "VhPhoneContact ABI size");

typedef struct VhPhoneSim {
    uint32_t sim;
    uint32_t lead;
    uint32_t newest;
} VhPhoneSim;
VH_STATIC_ASSERT(sizeof(VhPhoneSim) == 12, "VhPhoneSim ABI size");

VH_API int phoneContacts(VhPhoneContact* out, int cap);
VH_API int phoneSims(VhPhoneSim* out, int cap);
VH_API int phoneSimThreads(uint32_t sim, uint32_t* out, int cap);

#define VH_CALL_NONE         0
#define VH_CALL_RINGING      1
#define VH_CALL_DIALING      2
#define VH_CALL_TALKING      3
#define VH_CALL_ENDED        4
#define VH_CALL_INCOMING     1
#define VH_CALL_OUTGOING     2
#define VH_CALL_HEARD        1
#define VH_CALL_NOT_ANSWERED 2
#define VH_CALL_HUNG_UP      3
typedef struct VhPhoneCall {
    int state;
    uint32_t contact;
    int direction;
    int end;
    uint32_t set;
    uint32_t conversation;
    int handle;
    int phase;
    uint32_t flags;
    int reserved[4];
} VhPhoneCall;
VH_STATIC_ASSERT(sizeof(VhPhoneCall) == 52, "VhPhoneCall ABI size");
VH_API int phoneCall(VhPhoneCall* out);

/* Optional plugin export: extern "C" __declspec(dllexport) void ViceHookOnLoad(void);
 * Called outside the loader lock. Register a script fiber for native calls. */

#endif /* VISE_COMPAT_VICEHOOK_MAIN_H */
