#ifndef VISE_COMPAT_VICEHOOK_DISPATCH_H
#define VISE_COMPAT_VICEHOOK_DISPATCH_H

/*
 * PengVIn port: how a ViceHook plugin rebuilt as a Linux .so reaches libvise.so.
 *
 * On Windows a plugin imports its ViceHook calls from ViceHook.dll. On PengVIn the plugin links
 * vicehook_shim.cpp (next to this header), which defines every ViceHook export as a hidden
 * function that calls through the table below; libvise.so hands the table to the plugin's
 * vise_vh_shim_bind before it calls the plugin's attach entry (what its DllMain does on
 * DLL_PROCESS_ATTACH). The plugin's ViceHook calls stay as they are.
 *
 * The table lists the exports in upstream's order (exports0170.inc, then exports0200.inc). It
 * only grows: a field is used when `size` covers it and it is not null.
 */

#include <vise/compat/vicehook_v030.h>

#include <stddef.h>

#define VISE_VH_DISPATCH_V1(X) \
    X(void, scriptRegister, (HMODULE module, void (*main)(void)), (module, main)) \
    X(void, scriptUnregister, (HMODULE module), (module)) \
    X(void, scriptRegisterAdditionalThread, (HMODULE module, void (*main)(void)), (module, main)) \
    X(void, scriptWait, (DWORD ms), (ms)) \
    X(void, nativeInit, (uint64_t id), (id)) \
    X(void, nativePush64, (uint64_t cell), (cell)) \
    X(uint64_t*, nativeCall, (void), ()) \
    X(BOOL, nativeExists, (uint64_t id), (id)) \
    X(void, keyboardHandlerRegister, (KeyboardHandler handler), (handler)) \
    X(void, keyboardHandlerUnregister, (KeyboardHandler handler), (handler)) \
    X(void, blockGameInput, (uint32_t what), (what)) \
    X(void, blockGameKey, (int vk), (vk)) \
    X(int, keyToText, (DWORD vk, char* out, int cap), (vk, out, cap)) \
    X(BOOL, getPadState, (VhPad* out), (out)) \
    X(int, getPadKind, (void), ()) \
    X(BOOL, getMouseState, (VhMouse* out), (out)) \
    X(void, drawRect, (float x, float y, float w, float h, uint32_t rgba), (x, y, w, h, rgba)) \
    X(void, drawText, (const char* utf8, float x, float y, float size, uint32_t rgba, int align), (utf8, x, y, size, rgba, align)) \
    X(float, getTextWidth, (const char* utf8, float size), (utf8, size)) \
    X(int, createTexture, (const char* utf8Path), (utf8Path)) \
    X(void, drawImage, (int texture, float x, float y, float w, float h, float opacity), (texture, x, y, w, h, opacity)) \
    X(int, createTextureFromPixels, (const uint32_t* bgra, int width, int height), (bgra, width, height)) \
    X(BOOL, setTexturePixels, (int texture, const uint32_t* bgra, int width, int height), (texture, bgra, width, height)) \
    X(void, showNotification, (const char* utf8), (utf8)) \
    X(void, drawTextFont, (const char* utf8, float x, float y, float size, uint32_t rgba, int align, int font), (utf8, x, y, size, rgba, align, font)) \
    X(void, drawPoly, (const float* xy, int n, uint32_t rgba), (xy, n, rgba)) \
    X(void, drawLine, (float x1, float y1, float x2, float y2, float width, uint32_t rgba), (x1, y1, x2, y2, width, rgba)) \
    X(void, beginMask, (const uint8_t* alpha, int w, int h), (alpha, w, h)) \
    X(void, endMask, (void), ()) \
    X(void, drawImageAdd, (int texture, float x, float y, float w, float h, uint32_t tint), (texture, x, y, w, h, tint)) \
    X(void, preloadTextures, (const int* ids, int n), (ids, n)) \
    X(void, releaseTexture, (int texture), (texture)) \
    X(int, createFont, (const char* utf8PathOrFamily, int weight, BOOL italic), (utf8PathOrFamily, weight, italic)) \
    X(float, getTextWidthFont, (const char* utf8, float size, int font), (utf8, size, font)) \
    X(BOOL, getImageInfo, (int texture, int* width, int* height, int* frames, int* durationMs), (texture, width, height, frames, durationMs)) \
    X(void, drawImageFrame, (int texture, int frame, float x, float y, float w, float h, float opacity), (texture, frame, x, y, w, h, opacity)) \
    X(BOOL, spawnObject, (uint64_t modelKey, Vector3 pos, Object* out), (modelKey, pos, out)) \
    X(BOOL, spawnVehicle, (uint64_t modelKey, Vector3 pos, float heading, Vehicle* out), (modelKey, pos, heading, out)) \
    X(BOOL, spawnPed, (uint64_t modelKey, Vector3 pos, float heading, Ped* out), (modelKey, pos, heading, out)) \
    X(int, mapMarkerAdd, (Vector3 pos, uint32_t style), (pos, style)) \
    X(int, mapMarkerAddForEntity, (Entity entity, uint32_t style), (entity, style)) \
    X(BOOL, mapMarkerMove, (int id, Vector3 pos), (id, pos)) \
    X(BOOL, mapMarkerRemove, (int id), (id)) \
    X(BOOL, mapMarkerName, (int id, uint32_t label), (id, label)) \
    X(BOOL, mapMarkerSprite, (int id, uint32_t sprite), (id, sprite)) \
    X(BOOL, mapMarkerColour, (int id, uint32_t colour), (id, colour)) \
    X(BOOL, mapMarkerScale, (int id, float scale), (id, scale)) \
    X(BOOL, mapMarkerInfo, (int id, VhMarkerInfo* out), (id, out)) \
    X(BOOL, giveWeapon, (Ped ped, uint32_t weaponKey), (ped, weaponKey)) \
    X(BOOL, giveItem, (Ped ped, uint32_t itemKey, int count), (ped, itemKey, count)) \
    X(int, worldGetAll, (int kind, Entity* out, int cap), (kind, out, cap)) \
    X(BOOL, spawnPedOutfit, (uint64_t modelKey, Vector3 pos, float heading, uint32_t outfit, Ped* out), (modelKey, pos, heading, outfit, out)) \
    X(BOOL, hudObjective, (const char* text, int ms), (text, ms)) \
    X(BOOL, hudObjectiveClear, (void), ()) \
    X(int, hudObjectiveGet, (char* out, int cap), (out, cap)) \
    X(int, hudHint, (const char* title, const char* body, float seconds), (title, body, seconds)) \
    X(void, hudHintClear, (int id), (id)) \
    X(int, hudMessageStatus, (int id), (id)) \
    X(uint32_t, hudSubtitle, (const char* text, int ms), (text, ms)) \
    X(BOOL, hudSubtitleClear, (uint32_t handle), (handle)) \
    X(int, hudSubtitleCount, (void), ()) \
    X(int, hudNotice, (int kind, const char* text, float seconds), (kind, text, seconds)) \
    X(void, hudNoticeClear, (int kind, int id), (kind, id)) \
    X(int, hudPrompt, (const char* text), (text)) \
    X(BOOL, hudPromptPressed, (int handle), (handle)) \
    X(BOOL, hudPromptShown, (int handle), (handle)) \
    X(void, hudPromptDelete, (int handle), (handle)) \
    X(uint32_t, outfitSave, (Ped ped), (ped)) \
    X(BOOL, outfitApply, (Ped ped, uint32_t outfit), (ped, outfit)) \
    X(void, outfitRelease, (uint32_t outfit), (outfit)) \
    X(BOOL, timecycleSet, (uint32_t modifier, float strength), (modifier, strength)) \
    X(void, timecycleClear, (void), ()) \
    X(int64_t, moneyGet, (int which), (which)) \
    X(BOOL, moneyAdd, (int which, int64_t amount), (which, amount)) \
    X(int, getVehicleParts, (Vehicle vehicle, uint32_t* out, int cap), (vehicle, out, cap)) \
    X(BOOL, addVehiclePart, (Vehicle vehicle, uint32_t part), (vehicle, part)) \
    X(BOOL, removeVehiclePart, (Vehicle vehicle, uint32_t part), (vehicle, part)) \
    X(BOOL, addStoryCash, (void), ()) \
    X(int, flowRun, (const char* line, char* out, int cap), (line, out, cap)) \
    X(BOOL, getFlowState, (VhFlow* out), (out)) \
    X(BOOL, setFlowRunning, (BOOL run), (run)) \
    X(int, getFlowActiveNodes, (uint32_t* out, int cap), (out, cap)) \
    X(int, eventSubscribe, (HMODULE module, const char* name, VhEventHandler handler, void* ctx), (module, name, handler, ctx)) \
    X(BOOL, eventUnsubscribe, (int id), (id)) \
    X(BOOL, eventEmit, (const char* name, const char* json), (name, json)) \
    X(int, menuPageAdd, (HMODULE module, const char* title), (module, title)) \
    X(int, menuItemAdd, (int page, const VhMenuItem* item), (page, item)) \
    X(BOOL, menuItemSet, (int page, int item, int value), (page, item, value)) \
    X(BOOL, menuPageOpen, (int page), (page)) \
    X(uint32_t, menuRegistryVersion, (void), ()) \
    X(int, menuPageList, (int* ids, int cap), (ids, cap)) \
    X(int, menuPageInfo, (int page, char* title, int cap), (page, title, cap)) \
    X(int, menuItemInfo, (int page, int item, VhMenuItem* out, char* label, int labelCap, char* options, int optionsCap), (page, item, out, label, labelCap, options, optionsCap)) \
    X(BOOL, menuItemUse, (int page, int item, int value), (page, item, value)) \
    X(int, menuTakeOpen, (void), ()) \
    X(uint32_t, holdGameSaves, (DWORD ms), (ms)) \
    X(void, dropHeldSaves, (uint32_t bits), (bits)) \
    X(int, autosaveRunning, (void), ()) \
    X(BOOL, nativeWatch, (uint64_t id, NativeWatcher watcher), (id, watcher)) \
    X(BOOL, phoneAppAdd, (uint32_t id, uint64_t icon), (id, icon)) \
    X(BOOL, phoneAppRemove, (uint32_t id), (id)) \
    X(int, phoneAppShown, (uint32_t id), (id)) \
    X(int, audioPlay, (const wchar_t* path, float volume, BOOL loop), (path, volume, loop)) \
    X(int, audioPlayAt, (const wchar_t* path, Vector3 pos, float range, float volume, BOOL loop), (path, pos, range, volume, loop)) \
    X(int, audioError, (char* out, int cap), (out, cap)) \
    X(BOOL, audioStop, (int id), (id)) \
    X(BOOL, audioVolume, (int id, float volume), (id, volume)) \
    X(int, audioPlaying, (int id), (id)) \
    X(BOOL, audioState, (int id, uint64_t* samplesPlayed, float* volume), (id, samplesPlayed, volume)) \
    X(int, presentRegister, (VhPresentFn fn, void* ctx), (fn, ctx)) \
    X(BOOL, presentUnregister, (int id), (id)) \
    X(BOOL, presentSeen, (void), ()) \
    X(uint32_t, getGameVersion, (void), ()) \
    X(int, getGameBuildName, (char* out, int cap), (out, cap)) \
    X(bool, gameStoryKnown, (void), ()) \
    X(int, getHookFeature, (const char* name), (name)) \
    X(uint32_t, getHookVersion, (void), ()) \
    X(void, logLine, (const char* utf8), (utf8)) \
    X(void*, getGameBase, (void), ()) \
    X(BOOL, memRead, (const void* address, void* out, size_t size), (address, out, size)) \
    X(BOOL, memWrite, (void* address, const void* in, size_t size), (address, in, size)) \
    X(int, hookInstall, (HMODULE module, void* target, void* detour, void** original, const void* expected, int expectedSize), (module, target, detour, original, expected, expectedSize)) \
    X(BOOL, hookRemove, (int id), (id)) \
    X(void*, patternFind, (const char* pattern, int* count), (pattern, count)) \
    X(void*, getGameImage, (size_t* size), (size)) \
    X(int, getNativeCount, (void), ()) \
    X(int, getLayerName, (char* out, int cap), (out, cap)) \
    X(int, getLogPath, (char* out, int cap), (out, cap)) \
    X(int, getPatterns, (char* out, int cap), (out, cap)) \
    X(void, pluginsReload, (void), ()) \
    X(void, unloadHandlerRegister, (HMODULE module, void (*handler)(void)), (module, handler)) \
    X(int, getPluginCount, (void), ()) \
    X(float, getPluginTime, (int index, float* most), (index, most)) \
    X(int, getPluginInfo, (int index, char* name, int cap, uint32_t* error), (index, name, cap, error)) \
    X(int, getHookBuild, (char* out, int cap), (out, cap)) \
    X(int, getHookKey, (int which), (which)) \
    X(BOOL, setHookKey, (int which, int vk), (which, vk)) \
    X(void, requestPluginReload, (void), ()) \
    X(void, setPerfLog, (BOOL on), (on)) \
    X(BOOL, gameInView, (void), ()) \
    X(BOOL, gravitySet, (HMODULE module, float strength), (module, strength)) \
    X(BOOL, gravityReset, (HMODULE module), (module)) \
    X(float, gravityGet, (void), ()) \
    X(int, getHookKeyDefault, (int which), (which)) \
    X(int, getHookKeyName, (int which, char* out, int cap), (which, out, cap)) \
    X(BOOL, resetHookKeys, (void), ()) \
    X(void, passHookKeys, (int ms), (ms)) \
    X(int, rpfModInstall, (const char* utf8Path), (utf8Path)) \
    X(int, rpfModUninstall, (const char* utf8Name), (utf8Name)) \
    X(int, rpfModList, (void), ()) \
    X(int, rpfModJobState, (int job), (job)) \
    X(int, rpfModJobOutput, (int job, char* out, int cap), (job, out, cap)) \
    X(int, rpfModInfo, (char* out, int cap), (out, cap)) \
    X(BOOL, textLabelSet, (uint32_t label, const char* text), (label, text)) \
    X(void, textLabelClear, (uint32_t label), (label)) \
    X(int, textLabelGet, (uint32_t label, char* out, int cap), (label, out, cap)) \
    X(BOOL, gameImageSet, (void* base, uint64_t size), (base, size)) \
    X(BOOL, audioMove, (int id, Vector3 pos), (id, pos)) \
    X(int, hudPromptFor, (const char* text, uint32_t controlAction), (text, controlAction)) \
    X(BOOL, timecycleVarGet, (uint32_t var, float* value), (var, value)) \
    X(BOOL, timecycleVarSet, (uint32_t var, float value), (var, value)) \
    X(void, timecycleVarClear, (uint32_t var), (var)) \
    X(void, drawImagePart, (int texture, float sx, float sy, float sw, float sh, float x, float y, float w, float h, float opacity), (texture, sx, sy, sw, sh, x, y, w, h, opacity)) \
    X(int, gameAtlas, (int* texture, int* width, int* height, float* em), (texture, width, height, em)) \
    X(int, gameAtlasError, (char* out, int cap), (out, cap)) \
    X(BOOL, gameAtlasFont, (int index, char* name, int cap, float* ascent, float* descent), (index, name, cap, ascent, descent)) \
    X(BOOL, gameAtlasGlyph, (const char* font, uint32_t code, VhAtlasPlace* out), (font, code, out)) \
    X(BOOL, gameAtlasIcon, (const char* name, VhAtlasPlace* out), (name, out)) \
    X(BOOL, gameAtlasIconName, (int index, char* name, int cap), (index, name, cap)) \
    X(int, itemCount, (Ped ped, uint32_t itemKey), (ped, itemKey)) \
    X(uint32_t, itemAwardGrant, (uint32_t award), (award)) \
    X(BOOL, shopItemAdd, (uint32_t shop, uint32_t item, uint32_t category), (shop, item, category)) \
    X(BOOL, shopItemRemove, (uint32_t shop, uint32_t item, uint32_t category), (shop, item, category)) \
    X(int, shopItems, (uint32_t shop, uint32_t* out, int cap), (shop, out, cap)) \
    X(int, streamFiles, (uint32_t type, VhStreamFile* out, int cap), (type, out, cap)) \
    X(int, scriptList, (uint32_t* ids, uint32_t* hashes, int cap), (ids, hashes, cap)) \
    X(void*, scriptStatics, (uint32_t threadId, uint32_t module), (threadId, module)) \
    X(BOOL, scriptFunctionCall, (uint32_t program, uint32_t offset, const uint64_t* args, int argc, uint64_t* ret, int retc), (program, offset, args, argc, ret, retc)) \
    X(BOOL, scriptNativeAs, (uint32_t threadId, uint64_t native, const uint64_t* args, int argc, uint64_t* ret, int retc), (threadId, native, args, argc, ret, retc)) \
    X(int, gameAtlasAt, (const char* font, float em, int* texture, int* width, int* height), (font, em, texture, width, height)) \
    X(int, gameAtlasAtError, (const char* font, float em, char* out, int cap), (font, em, out, cap)) \
    X(BOOL, gameAtlasAtGlyph, (const char* atlasFont, float em, const char* font, uint32_t code, VhAtlasPlace* out), (atlasFont, em, font, code, out)) \
    X(BOOL, gameAtlasAtIcon, (float em, const char* name, VhAtlasPlace* out), (em, name, out)) \
    X(int, gameAtlasSdf, (const char* font, int* texture, int* width, int* height, float* em, float* spread), (font, texture, width, height, em, spread)) \
    X(int, gameAtlasSdfError, (const char* font, char* out, int cap), (font, out, cap)) \
    X(BOOL, gameAtlasSdfGlyph, (const char* atlasFont, const char* font, uint32_t code, VhAtlasPlace* out), (atlasFont, font, code, out)) \
    X(void, drawImagePartSdf, (int texture, float sx, float sy, float sw, float sh, float x, float y, float w, float h, uint32_t rgba, float spread), (texture, sx, sy, sw, sh, x, y, w, h, rgba, spread)) \
    X(BOOL, pedBoneRotationSet, (Ped ped, int boneTag, float x, float y, float z), (ped, boneTag, x, y, z)) \
    X(void, pedBoneRotationClear, (Ped ped, int boneTag), (ped, boneTag)) \
    X(int, pictureDictionaryLoad, (const char* dictionary), (dictionary)) \
    X(uint32_t, mapSpriteAdd, (const char* dictionary, const char* texture), (dictionary, texture)) \
    X(BOOL, mapSpriteSwap, (uint32_t sprite, const char* dictionary, const char* texture), (sprite, dictionary, texture)) \
    X(void, mapSpriteRestore, (uint32_t sprite), (sprite)) \
    X(BOOL, uiPictureSwap, (uint64_t key, const char* dictionary, const char* texture), (key, dictionary, texture)) \
    X(void, uiPictureRestore, (uint64_t key), (key)) \
    X(void*, gameFn, (const char* name), (name)) \
    X(int, gameFieldInfo, (const char* name, char* out, int cap), (name, out, cap)) \
    X(BOOL, gameFieldGet, (Entity e, const char* name, double* value), (e, name, value)) \
    X(BOOL, gameFieldSet, (Entity e, const char* name, double value), (e, name, value)) \
    X(int, inputClaim, (HMODULE module, const char* owner, const int* keys, int count, const char* label), (module, owner, keys, count, label)) \
    X(void, inputRelease, (int id), (id)) \
    X(int, inputConflicts, (int id, char* out, int cap), (id, out, cap)) \
    X(int, inputClaimsText, (char* out, int cap), (out, cap)) \
    X(int, vehicleModFits, (Vehicle vehicle, uint32_t part), (vehicle, part)) \
    X(int, animSceneMake, (uint32_t scene, const float* origin), (scene, origin)) \
    X(BOOL, animSceneRelease, (int id), (id)) \
    X(BOOL, animSceneBind, (int id, uint32_t entry, Entity entity), (id, entry, entity)) \
    X(BOOL, animSceneStart, (int id), (id)) \
    X(BOOL, animSceneEnter, (int id, Ped ped, uint32_t entry), (id, ped, entry)) \
    X(int, animSceneState, (int id, uint32_t* state), (id, state)) \
    X(BOOL, animSceneSet, (int id, uint32_t var, int kind, double value), (id, var, kind, value)) \
    X(BOOL, animSceneGet, (int id, uint32_t var, int kind, double* out), (id, var, kind, out)) \
    X(int, animSceneList, (int* out, int cap), (out, cap)) \
    X(int, phoneReminders, (VhPhoneReminder* out, int cap), (out, cap)) \
    X(int, layerBegin, (int layer), (layer)) \
    X(void, layerEnd, (void), ()) \
    X(void, layerDraw, (int layer, float dx, float dy), (layer, dx, dy)) \
    X(void, layerFree, (int layer), (layer)) \
    X(int, inputOwnerPush, (HMODULE module, const char* name, uint32_t block), (module, name, block)) \
    X(BOOL, inputOwnerPop, (int id), (id)) \
    X(BOOL, inputOwnerIsTop, (int id), (id)) \
    X(int, inputOwnerTop, (char* name, int cap), (name, cap)) \
    X(BOOL, entityOwnerSet, (Entity entity, const char* owner), (entity, owner)) \
    X(int, entityOwnerGet, (Entity entity, char* out, int cap), (entity, out, cap)) \
    X(int, entitiesOwnedBy, (const char* owner, Entity* out, int cap), (owner, out, cap)) \
    X(uint32_t, radioStationAdd, (const char* id, const char* name, const wchar_t* folder), (id, name, folder)) \
    X(BOOL, radioStationRemove, (uint32_t station), (station)) \
    X(BOOL, radioStationIcon, (uint32_t station, uint64_t icon), (station, icon)) \
    X(BOOL, radioStationTune, (uint32_t station), (station)) \
    X(uint32_t, radioStationNow, (void), ()) \
    X(BOOL, phoneScreenShow, (int layer), (layer)) \
    X(BOOL, phoneScreenOpen, (void), ()) \
    X(int, phoneHomeApps, (uint32_t* out, int cap), (out, cap)) \
    X(uint32_t, phoneFocusedApp, (void), ()) \
    X(int, phoneHomeStatus, (uint32_t* ids, uint32_t* flags, int cap), (ids, flags, cap)) \
    X(int, phoneHomeGeneration, (void), ()) \
    X(BOOL, pedBoneTransformSet, (Ped ped, int boneTag, float tx, float ty, float tz, float sx, float sy, float sz), (ped, boneTag, tx, ty, tz, sx, sy, sz)) \
    X(void, pedBoneTransformClear, (Ped ped, int boneTag), (ped, boneTag)) \
    X(int, pauseRowAdd, (const char* label, const char* text, VhPauseRowFn fn, void* ctx), (label, text, fn, ctx)) \
    X(BOOL, pauseRowRemove, (int id), (id)) \
    X(BOOL, pauseRowInfo, (int id, VhPauseRowInfo* out), (id, out)) \
    X(BOOL, pauseRowPass, (int id, BOOL pass), (id, pass)) \
    X(int, alertOpen, (const char* heading, const char* body, const char* buttons), (heading, body, buttons)) \
    X(BOOL, alertUpdate, (int id, const char* heading, const char* body, const char* buttons), (id, heading, body, buttons)) \
    X(int, alertPoll, (int id), (id)) \
    X(int, alertState, (int id), (id)) \
    X(BOOL, alertClose, (int id), (id)) \
    X(int, settingsSectionAdd, (const char* label), (label)) \
    X(BOOL, settingsSectionRemove, (int id), (id)) \
    X(int, settingsRowAdd, (int section, const char* label, VhSettingsRowFn fn, void* ctx), (section, label, fn, ctx)) \
    X(BOOL, settingsRowRemove, (int id), (id)) \
    X(BOOL, itemInfoAdd, (uint32_t newKey, uint32_t cloneKey), (newKey, cloneKey)) \
    X(BOOL, itemInfoRemove, (uint32_t key), (key)) \
    X(BOOL, itemInfoHas, (uint32_t key), (key)) \
    X(BOOL, itemPriceAdd, (uint32_t item, uint32_t like), (item, like)) \
    X(BOOL, itemPriceRemove, (uint32_t item), (item)) \
    X(BOOL, itemPriceHas, (uint32_t item), (item)) \
    X(int, wardrobeItems, (Ped ped, uint32_t* out, int cap), (ped, out, cap)) \
    X(BOOL, wheelItemAdd, (uint32_t key), (key)) \
    X(BOOL, wheelItemRemove, (uint32_t key), (key)) \
    X(BOOL, wheelItemHas, (uint32_t key), (key)) \
    X(int, phoneThreads, (VhPhoneThread* out, int cap), (out, cap)) \
    X(int, phoneMessages, (uint32_t thread, uint32_t* out, int cap), (thread, out, cap)) \
    X(int, phoneMessageState, (uint32_t message), (message)) \
    X(BOOL, poolCapacity, (int kind, int* used, int* max), (kind, used, max)) \
    X(BOOL, vehicleHandlingSet, (Vehicle vehicle, uint32_t field, float value), (vehicle, field, value)) \
    X(BOOL, vehicleHandlingGet, (Vehicle vehicle, uint32_t field, float* out), (vehicle, field, out)) \
    X(void, vehicleHandlingReset, (Vehicle vehicle), (vehicle)) \
    X(void, drawGradient, (float x, float y, float w, float h, uint32_t from, uint32_t to, int across, float radius, float line), (x, y, w, h, from, to, across, radius, line)) \
    X(void, clipBegin, (float x, float y, float w, float h), (x, y, w, h)) \
    X(void, clipEnd, (void), ()) \
    X(int, textStyleCreate, (const VhTextStyle* style), (style)) \
    X(void, drawTextStyled, (const char* utf8, float x, float y, float w, float h, int style), (utf8, x, y, w, h, style)) \
    X(BOOL, scriptSpawnCount, (int kind, int* count, int* limit), (kind, count, limit)) \
    X(int, scriptSpawnCounts, (VhScriptSpawns* out, int cap), (out, cap)) \
    X(BOOL, vehiclePlateGet, (Vehicle v, char* out, int cap), (v, out, cap)) \
    X(BOOL, vehiclePlateSet, (Vehicle v, const char* text), (v, text)) \
    X(void, drawGameText, (const char* font, const char* utf8, float x, float y, float w, float h, int style), (font, utf8, x, y, w, h, style)) \
    X(int, getPluginNeeds, (int index, char* out, int cap), (index, out, cap)) \
    X(BOOL, supportBundle, (char* outPath, int cap), (outPath, cap)) \
    X(BOOL, paintNearest, (int slot, uint32_t rgb, uint32_t* part, uint32_t* colour, float* distance), (slot, rgb, part, colour, distance)) \
    X(BOOL, vehiclePaintNearest, (Vehicle vehicle, int slot, uint32_t rgb, uint32_t* part, uint32_t* colour, float* distance), (vehicle, slot, rgb, part, colour, distance)) \
    X(int, cameraViewMode, (void), ()) \
    X(BOOL, cameraViewModeSet, (int mode), (mode)) \
    X(BOOL, vehiclePedal, (Ped vehicle, int pedal, float value, int ms), (vehicle, pedal, value, ms)) \
    X(int, captureScreen, (const char* utf8Path, BOOL overlay), (utf8Path, overlay)) \
    X(int, captureScreenState, (int id), (id)) \
    X(float, getTextHeight, (const char* utf8, float size, int font), (utf8, size, font)) \
    X(BOOL, keyIsDown, (int vk), (vk)) \
    X(BOOL, holdGamePad, (HMODULE module, const char* owner, uint32_t mask), (module, owner, mask)) \
    X(BOOL, worldToScreen, (const Vector3* at, float* x, float* y), (at, x, y)) \
    X(int, worldGetNear, (int kind, const Vector3* pos, float radius, Entity* out, int cap), (kind, pos, radius, out, cap)) \
    X(int, raycast, (const Vector3* from, const Vector3* to, int flags, Entity ignore, int options, VhRayHit* hit), (from, to, flags, ignore, options, hit)) \
    X(int, pedBonesSet, (Ped ped, VhBonePose* bones, int n, int stride), (ped, bones, n, stride)) \
    X(uint32_t, gameState, (uint32_t* known), (known)) \
    X(int, configGetInt, (const char* section, const char* key, int def), (section, key, def)) \
    X(float, configGetFloat, (const char* section, const char* key, float def), (section, key, def)) \
    X(BOOL, configGetBool, (const char* section, const char* key, BOOL def), (section, key, def)) \
    X(int, configGetString, (const char* section, const char* key, const char* def, char* out, int cap), (section, key, def, out, cap)) \
    X(BOOL, configSet, (const char* section, const char* key, const char* value), (section, key, value)) \
    X(int, configVersion, (void), ()) \
    X(BOOL, modLog, (const char* utf8), (utf8)) \
    X(int, configGetStringIn, (const char* iniPath, const char* section, const char* key, const char* def, char* out, int cap), (iniPath, section, key, def, out, cap)) \
    X(BOOL, configSetIn, (const char* iniPath, const char* section, const char* key, const char* value), (iniPath, section, key, value)) \
    X(int, configVersionIn, (const char* iniPath), (iniPath)) \
    X(BOOL, modLogIn, (const char* logPath, const char* utf8), (logPath, utf8)) \
    X(BOOL, phoneAppBadge, (uint32_t id, BOOL on), (id, on)) \
    X(int, getModAside, (const char* id, char* why, int cap), (id, why, cap)) \
    X(int, turnPluginOn, (const char* file), (file)) \
    X(BOOL, holdPauseSave, (DWORD ms, const char* why), (ms, why)) \
    X(int, pauseSavesRefused, (void), ()) \
    X(int, savesState, (void), ()) \
    X(int, savesInfo, (char* out, int cap), (out, cap)) \
    X(int, savesList, (char* out, int cap), (out, cap)) \
    X(int, savesBackup, (void), ()) \
    X(int, savesRestore, (const char* id), (id)) \
    X(int, savesCancel, (void), ()) \
    X(void, drawBlur, (float x, float y, float w, float h, float strength, uint32_t tint), (x, y, w, h, strength, tint)) \
    X(int, catalogGet, (const char* kind, char* out, int cap), (kind, out, cap)) \
    X(int, catalogGetError, (char* out, int cap), (out, cap)) \
    X(BOOL, vehiclePartValue, (uint32_t part, uint32_t field, float* out), (part, field, out)) \
    X(int, thumbGet, (const char* kind, const char* key, int size), (kind, key, size)) \
    X(int, thumbGetError, (char* out, int cap), (out, cap)) \
    X(BOOL, vehicleSirenTraffic, (Vehicle vehicle, BOOL on), (vehicle, on)) \
    X(BOOL, weaponStatGet, (uint32_t weapon, const char* stat, float* value), (weapon, stat, value)) \
    X(BOOL, weaponStatSet, (uint32_t weapon, const char* stat, float value), (weapon, stat, value)) \
    X(BOOL, weaponStatClear, (uint32_t weapon, const char* stat), (weapon, stat)) \
    X(int, pedAmmo, (Ped ped, VhAmmo* out, int cap), (ped, out, cap)) \
    X(BOOL, pedAmmoSet, (Ped ped, uint32_t weapon, int rounds, int total), (ped, weapon, rounds, total)) \
    X(BOOL, awardAdd, (uint32_t newKey, uint32_t item, uint32_t like), (newKey, item, like)) \
    X(BOOL, awardRemove, (uint32_t key), (key)) \
    X(BOOL, awardHas, (uint32_t key), (key)) \
    X(int, vehicleWheels, (Ped vehicle, VhWheel* out, int cap), (vehicle, out, cap)) \
    X(int, updatesState, (void), ()) \
    X(void, updatesAnswer, (BOOL yes), (yes)) \
    X(BOOL, updatesCheck, (void), ()) \
    X(int, updatesStatus, (int* requests), (requests)) \
    X(int, updatesList, (VhUpdate* out, int cap), (out, cap)) \
    X(int, hudTextCard, (const char* sender, const char* text, uint64_t picture, float seconds, int layer), (sender, text, picture, seconds, layer)) \
    X(int, hudTextCardStatus, (int id), (id)) \
    X(BOOL, hudTextCardOpened, (int id), (id)) \
    X(void, hudTextCardClear, (int id), (id)) \
    X(int, textureSwapAdd, (const char* store, uint64_t offset, uint32_t storedSize, uint32_t size, const void* bytes), (store, offset, storedSize, size, bytes)) \
    X(BOOL, textureSwapRemove, (int id), (id)) \
    X(int, textureReplace, (const char* store, uint64_t key, const char* png), (store, key, png)) \
    X(int, textureSwapReads, (int id), (id)) \
    X(int, pedsDressed, (Ped* out, int cap), (out, cap)) \
    X(int, pedWorn, (Ped ped, VhWornPiece* out, int cap), (ped, out, cap)) \
    X(BOOL, pedWornRemove, (Ped ped, uint32_t item), (ped, item)) \
    X(BOOL, pedWornRemoveCategories, (Ped ped, const uint32_t* categories, int count), (ped, categories, count)) \
    X(int, pedWornKeys, (Ped ped, VhWornKey* out, int cap), (ped, out, cap)) \
    X(BOOL, pedWornEquip, (Ped ped, const uint8_t* key), (ped, key)) \
    X(int, pedBody, (Ped ped, VhBodyControl* out, int cap), (ped, out, cap)) \
    X(BOOL, pedBodySet, (Ped ped, uint32_t id, float value), (ped, id, value)) \
    X(int, phoneContacts, (VhPhoneContact* out, int cap), (out, cap)) \
    X(int, phoneSims, (VhPhoneSim* out, int cap), (out, cap)) \
    X(int, phoneSimThreads, (uint32_t sim, uint32_t* out, int cap), (sim, out, cap)) \
    X(int, phoneCall, (VhPhoneCall* out), (out))

#define VISE_VH_DISPATCH_V1_COUNT 351u

typedef struct vise_vh_dispatch_v1 {
    uint32_t size;  /* sizeof the table libvise.so filled */
    uint32_t count; /* exports it lists */
#define VISE_VH_DISPATCH_FIELD(ret, name, params, args) ret(*name) params;
    VISE_VH_DISPATCH_V1(VISE_VH_DISPATCH_FIELD)
#undef VISE_VH_DISPATCH_FIELD
} vise_vh_dispatch_v1;

/* Entry points a plugin gives VISE when it registers (vise-bridge's ViseBridgeMod::build_vicehook):
   bind stores the table (vicehook_shim.cpp's vise_vh_shim_bind); attach and detach stand in for
   DllMain's DLL_PROCESS_ATTACH and DLL_PROCESS_DETACH and get the plugin's module token, the load
   base of its .so; on_load is its ViceHookOnLoad, or null. */
typedef int (*vise_vh_bind_fn)(const vise_vh_dispatch_v1* table);
typedef void (*vise_vh_module_fn)(HMODULE module);
typedef void (*vise_vh_on_load_entry_fn)(void);

#if defined(__GNUC__)
#  define VISE_VH_SHIM_HIDDEN __attribute__((visibility("hidden")))
#else
#  define VISE_VH_SHIM_HIDDEN
#endif

#ifdef __cplusplus
extern "C" {
#endif
VISE_VH_SHIM_HIDDEN int vise_vh_shim_bind(const vise_vh_dispatch_v1* table);
#ifdef __cplusplus
}
#endif

#endif /* VISE_COMPAT_VICEHOOK_DISPATCH_H */
