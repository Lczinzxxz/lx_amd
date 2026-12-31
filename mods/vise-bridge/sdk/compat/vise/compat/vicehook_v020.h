#ifndef VISE_COMPAT_VICEHOOK_V020_H
#define VISE_COMPAT_VICEHOOK_V020_H

/* ViceHook 0.18.0 - 0.20.0 ABI additions, extending vicehook_v017.h. */
#include "vicehook_v017.h"

#define VH_STREAM_CLIP_DICTIONARY 67u

typedef struct VhAtlasPlace {
    int x, y, w, h;
    float originX, originY, advance;
} VhAtlasPlace;

typedef struct VhStreamFile {
    char name[256];
    uint32_t hash, type;
    uint64_t key;
    uint32_t index, flags;
} VhStreamFile;

VH_API void drawImagePart(int texture, float sx, float sy, float sw, float sh,
                          float x, float y, float w, float h, float opacity);
VH_API int gameAtlas(int* texture, int* width, int* height, float* em);
VH_API int gameAtlasError(char* out, int cap);
VH_API BOOL gameAtlasFont(int index, char* name, int cap, float* ascent, float* descent);
VH_API BOOL gameAtlasGlyph(const char* font, uint32_t code, VhAtlasPlace* out);
VH_API BOOL gameAtlasIcon(const char* name, VhAtlasPlace* out);
VH_API BOOL gameAtlasIconName(int index, char* name, int cap);
VH_API int gameAtlasAt(const char* font, float em, int* texture, int* width, int* height);
VH_API int gameAtlasAtError(const char* font, float em, char* out, int cap);
VH_API BOOL gameAtlasAtGlyph(const char* atlasFont, float em, const char* font,
                             uint32_t code, VhAtlasPlace* out);
VH_API BOOL gameAtlasAtIcon(float em, const char* name, VhAtlasPlace* out);
VH_API int gameAtlasSdf(const char* font, int* texture, int* width, int* height,
                        float* em, float* spread);
VH_API int gameAtlasSdfError(const char* font, char* out, int cap);
VH_API BOOL gameAtlasSdfGlyph(const char* atlasFont, const char* font,
                              uint32_t code, VhAtlasPlace* out);
VH_API void drawImagePartSdf(int texture, float sx, float sy, float sw, float sh,
                             float x, float y, float w, float h, uint32_t rgba, float spread);

VH_API BOOL pedBoneRotationSet(Ped ped, int boneTag, float x, float y, float z);
VH_API void pedBoneRotationClear(Ped ped, int boneTag);

VH_API int pictureDictionaryLoad(const char* dictionary);
VH_API uint32_t mapSpriteAdd(const char* dictionary, const char* texture);
VH_API BOOL mapSpriteSwap(uint32_t sprite, const char* dictionary, const char* texture);
VH_API void mapSpriteRestore(uint32_t sprite);
VH_API BOOL uiPictureSwap(uint64_t key, const char* dictionary, const char* texture);
VH_API void uiPictureRestore(uint64_t key);

VH_API int itemCount(Ped ped, uint32_t itemKey);
VH_API uint32_t itemAwardGrant(uint32_t award);
VH_API BOOL shopItemAdd(uint32_t shop, uint32_t item, uint32_t category);
VH_API BOOL shopItemRemove(uint32_t shop, uint32_t item, uint32_t category);
VH_API int shopItems(uint32_t shop, uint32_t* out, int cap);
VH_API int streamFiles(uint32_t type, VhStreamFile* out, int cap);

VH_API BOOL timecycleVarGet(uint32_t var, float* value);
VH_API BOOL timecycleVarSet(uint32_t var, float value);
VH_API void timecycleVarClear(uint32_t var);

VH_API int scriptList(uint32_t* ids, uint32_t* hashes, int cap);
VH_API void* scriptStatics(uint32_t threadId, uint32_t module);
VH_API BOOL scriptFunctionCall(uint32_t program, uint32_t offset,
                               const uint64_t* args, int argc, uint64_t* ret, int retc);
VH_API BOOL scriptNativeAs(uint32_t threadId, uint64_t native,
                           const uint64_t* args, int argc, uint64_t* ret, int retc);

VH_API void* gameFn(const char* name);
VH_API int gameFieldInfo(const char* name, char* out, int cap);
VH_API BOOL gameFieldGet(Entity e, const char* name, double* value);
VH_API BOOL gameFieldSet(Entity e, const char* name, double value);

VH_API int inputClaim(HMODULE module, const char* owner, const int* keys, int count,
                      const char* label);
VH_API void inputRelease(int id);
VH_API int inputConflicts(int id, char* out, int cap);
VH_API int inputClaimsText(char* out, int cap);

#endif
