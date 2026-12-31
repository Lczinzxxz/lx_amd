#ifndef VISE_COMPAT_VICEHOOK_V017_H
#define VISE_COMPAT_VICEHOOK_V017_H

/* ViceHook 0.17.0 ABI, including optional surfaces from earlier releases. */
#include "vicehook_v015.h"
#include <stddef.h>

#define VH_MARKER_COLOUR_RED 0x4A03AC42u
#define VH_MARKER_COLOUR_GREEN 0x0493C56Cu
#define VH_MARKER_COLOUR_LIGHT_BLUE 0xBAA4FFB4u
#define VH_MARKER_COLOUR_YELLOW 0x020EAFA0u
#define VH_MARKER_COLOUR_GOLD 0x1AD05544u
#define VH_MARKER_COLOUR_ORANGE 0x5496DDC0u
#define VH_MARKER_COLOUR_PURPLE 0x3B249995u
#define VH_MARKER_COLOUR_PINK 0x550E9B04u
#define VH_MARKER_COLOUR_WHITE 0x3E772F40u
#define VH_MARKER_COLOUR_GREY 0x4BDC0561u
#ifndef VH_WORLD_PEDS
#  define VH_WORLD_PEDS 0
#  define VH_WORLD_VEHICLES 1
#  define VH_WORLD_OBJECTS 2
#  define VH_WORLD_PICKUPS 3
#endif
#define VH_NOTICE_TIP 4
#define VH_NOTICE_TOAST 11
#define VH_MONEY_WALLET 0
#define VH_MONEY_STASH 1
#define VH_MONEY_CHECKING 2
#define VH_MONEY_SAVINGS 3
#define VH_ITEM_ACTION 0
#define VH_ITEM_TOGGLE 1
#define VH_ITEM_CHOICE 2
#define VH_ITEM_SLIDER 3
#define VH_ITEM_LINK 4
#define VH_ITEM_INFO 5
#define VH_PLUGIN_SWITCHED_OFF 0x20564801u
#define VH_RPFMOD_UNKNOWN -2
#define VH_RPFMOD_FAILED -1
#define VH_RPFMOD_QUEUED 0
#define VH_RPFMOD_RUNNING 1
#define VH_RPFMOD_DONE 2

typedef struct VhMarkerInfo {
    uint32_t style, sprite, category;
    float scale;
} VhMarkerInfo;

typedef void (*VhEventHandler)(const char* name, const char* json, void* ctx);

typedef void (*VhMenuCallback)(int page, int item, int value, void* ctx);

typedef struct VhMenuItem {
    uint32_t size;
    int kind;
    const char* label;
    const char* options;
    int value, min, max, step;
    int link;
    VhMenuCallback callback;
    void* ctx;
} VhMenuItem;

typedef struct VhPresent {
    uint32_t size;
    void* swapChain;
    void* queue;
    void* device;
    void* commandList;
    void* backBuffer;
    uint64_t rtv;
    int width, height;
    uint32_t format;
} VhPresent;

typedef void (*VhPresentFn)(const VhPresent* info, void* ctx);
VH_API BOOL mapMarkerSprite(int id, uint32_t sprite);
VH_API BOOL mapMarkerColour(int id, uint32_t colour);
VH_API BOOL mapMarkerScale(int id, float scale);
VH_API BOOL mapMarkerInfo(int id, VhMarkerInfo* out);
VH_API BOOL giveItem(Ped ped, uint32_t itemKey, int count);
VH_API int worldGetAll(int kind, Entity* out, int cap);
VH_API BOOL spawnPedOutfit(uint64_t modelKey, Vector3 pos, float heading, uint32_t outfit, Ped* out);
VH_API BOOL hudObjective(const char* text, int ms);
VH_API BOOL hudObjectiveClear(void);
VH_API int hudObjectiveGet(char* out, int cap);
VH_API int hudHint(const char* title, const char* body, float seconds);
VH_API void hudHintClear(int id);
VH_API int hudMessageStatus(int id);
VH_API uint32_t hudSubtitle(const char* text, int ms);
VH_API BOOL hudSubtitleClear(uint32_t handle);
VH_API int hudSubtitleCount(void);
VH_API int hudNotice(int kind, const char* text, float seconds);
VH_API void hudNoticeClear(int kind, int id);
VH_API int hudPrompt(const char* text);
VH_API int hudPromptFor(const char* text, uint32_t controlAction);
VH_API BOOL hudPromptPressed(int handle);
VH_API BOOL hudPromptShown(int handle);
VH_API void hudPromptDelete(int handle);
VH_API BOOL textLabelSet(uint32_t label, const char* text);
VH_API void textLabelClear(uint32_t label);
VH_API int textLabelGet(uint32_t label, char* out, int cap);
VH_API BOOL gameImageSet(void* base, uint64_t size);
VH_API uint32_t outfitSave(Ped ped);
VH_API BOOL outfitApply(Ped ped, uint32_t outfit);
VH_API void outfitRelease(uint32_t outfit);
VH_API BOOL timecycleSet(uint32_t modifier, float strength);
VH_API void timecycleClear(void);
VH_API int64_t moneyGet(int which);
VH_API BOOL moneyAdd(int which, int64_t amount);
VH_API int eventSubscribe(HMODULE module, const char* name, VhEventHandler handler, void* ctx);
VH_API BOOL eventUnsubscribe(int id);
VH_API BOOL eventEmit(const char* name, const char* json);
VH_API int menuPageAdd(HMODULE module, const char* title);
VH_API int menuItemAdd(int page, const VhMenuItem* item);
VH_API BOOL menuItemSet(int page, int item, int value);
VH_API BOOL menuPageOpen(int page);
VH_API uint32_t menuRegistryVersion(void);
VH_API int menuPageList(int* ids, int cap);
VH_API int menuPageInfo(int page, char* title, int cap);
VH_API int menuItemInfo(int page, int item, VhMenuItem* out, char* label, int labelCap, char* options, int optionsCap);
VH_API BOOL menuItemUse(int page, int item, int value);
VH_API int menuTakeOpen(void);
VH_API int audioPlay(const wchar_t* path, float volume, BOOL loop);
VH_API int audioPlayAt(const wchar_t* path, Vector3 pos, float range, float volume, BOOL loop);
VH_API int audioError(char* out, int cap);
VH_API BOOL audioStop(int id);
VH_API BOOL audioVolume(int id, float volume);
VH_API int audioPlaying(int id);
VH_API BOOL audioState(int id, uint64_t* samplesPlayed, float* volume);
VH_API BOOL audioMove(int id, Vector3 pos);
VH_API int presentRegister(VhPresentFn fn, void* ctx);
VH_API BOOL presentUnregister(int id);
VH_API BOOL presentSeen(void);
VH_API BOOL memRead(const void* address, void* out, size_t size);
VH_API BOOL memWrite(void* address, const void* in, size_t size);
VH_API int hookInstall(HMODULE module, void* target, void* detour, void** original, const void* expected, int expectedSize);
VH_API BOOL hookRemove(int id);
VH_API void* patternFind(const char* pattern, int* count);
VH_API void* getGameImage(size_t* size);
VH_API float getPluginTime(int index, float* most);
VH_API int rpfModInstall(const char* utf8Path);
VH_API int rpfModUninstall(const char* utf8Name);
VH_API int rpfModList(void);
VH_API int rpfModJobState(int job);
VH_API int rpfModJobOutput(int job, char* out, int cap);
VH_API int rpfModInfo(char* out, int cap);

#endif
