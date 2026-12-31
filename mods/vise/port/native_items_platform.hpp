// PengVIn port: the clothing natives' wiring (upstream core_dll.cpp's native clothing block):
// VISE::_ITEM_INFO_ADD and the other item, wardrobe-grant and item-set natives (native_items),
// the store menu natives (native_store) and the store counter natives (native_counter).
#pragma once

#include <cstdint>

#include <vise/native_registry.hpp>

namespace vise::port {

using NativeClothingLog = void (*)(bool warn, const char* line);
using NativeClothingThreadReady = bool (*)() noexcept;

// Registers the three groups as upstream does right after the VISE::_WARDROBE natives, for the same
// game: only when resolve_clothing_inventory took this image (`wardrobe_resolved`).
void native_clothing_init(vise::core::NativeRegistry& registry, uint64_t image_base, uint32_t image_size,
                          bool wardrobe_resolved, NativeClothingThreadReady thread_ready,
                          NativeClothingLog log) noexcept;

// Each script tick, after the dispatch, in core_dll.cpp's order: native_items_keep, the weapon
// bridge's tick, native_store_keep. They put cloned item UI data and price records back after a
// game reload (each at most once a second).
void native_items_keep() noexcept;
void native_store_keep() noexcept;

// Once the script dispatch has stopped: takes the hooks out and puts the game's own list arrays back.
void native_clothing_shutdown() noexcept;

} // namespace vise::port
