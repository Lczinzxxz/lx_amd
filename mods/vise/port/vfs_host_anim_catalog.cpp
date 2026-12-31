// Animation files other PengVIn mods override through the host (the vise-bridge VFS topic, which
// src/lib.rs hands to PengVIn's register_vfs_override). The host serves those files, so built-in
// vise-vfs never sees them and its catalog (vise_vfs_anim.h) lists only VISE's own mods folder. This
// keeps a second catalog of the same kind for the host overrides, announces each one with vise-vfs's
// events, and exports the two catalogs as one through vise_vfs_get_anim_catalog_v1 (src/lib.rs).
#include "stream_index.hpp"

#include <vise_vfs_anim.h>

#include <algorithm>
#include <atomic>
#include <cctype>
#include <cstring>
#include <filesystem>
#include <string>
#include <string_view>

// vise_vfs_anim.h's vise_vfs_get_anim_catalog_v1 is vise-vfs's own export, which build.rs renames to
// vise_vfs_get_anim_catalog_v1_impl in this group.
extern "C" {
// port/pengvin_vise.cpp: a VISE event to Luau scripts and plugins.
void pengvin_vise_emit_event(const char* name, const char* payload_json) noexcept;
}

namespace {

// Its generation only grows (reset bumps it too), so the sum with vise-vfs's changes with either.
vise_vfs::AnimStreamCatalog g_host_catalog{};

uint32_t joaat_lower(std::string_view text) noexcept
{
    uint32_t hash = 0u;
    for (const unsigned char c : text) {
        hash += static_cast<uint32_t>(std::tolower(c));
        hash += hash << 10u;
        hash ^= hash >> 6u;
    }
    hash += hash << 3u;
    hash ^= hash >> 11u;
    hash += hash << 15u;
    return hash;
}

const vise_vfs_anim_catalog_v1* vfs_catalog() noexcept
{
    const vise_vfs_anim_catalog_v1* api = vise_vfs_get_anim_catalog_v1_impl();
    if (api == nullptr || api->size < sizeof(vise_vfs_anim_catalog_v1) ||
        api->abi_major != VISE_VFS_ANIM_CATALOG_ABI_MAJOR || api->generation == nullptr ||
        api->copy_snapshot_json == nullptr)
        return nullptr;
    return api;
}

uint64_t VISE_CALL merged_generation(void)
{
    const auto* vfs = vfs_catalog();
    return (vfs ? vfs->generation() : 0u) + g_host_catalog.generation();
}

// One JSON array: vise-vfs's entries, then the host overrides'. Same contract as the single catalog.
size_t VISE_CALL merged_copy_json(char* out_buf, size_t out_cap)
{
    std::string vfs_json = "[]";
    if (const auto* vfs = vfs_catalog()) {
        const std::size_t len = vfs->copy_snapshot_json(nullptr, 0u);
        std::string buf(len + 1u, '\0');
        const std::size_t got = vfs->copy_snapshot_json(buf.data(), buf.size());
        buf.resize(std::min(got, len));
        if (buf.size() >= 2u && buf.front() == '[' && buf.back() == ']')
            vfs_json = std::move(buf);
    }
    const std::string host_json = g_host_catalog.snapshot_json();
    std::string json;
    const bool vfs_empty = vfs_json.size() <= 2u;
    const bool host_empty = host_json.size() <= 2u;
    if (host_empty)
        json = std::move(vfs_json);
    else if (vfs_empty)
        json = host_json;
    else
        json = vfs_json.substr(0u, vfs_json.size() - 1u) + "," + host_json.substr(1u);
    if (out_buf != nullptr && out_cap > 0u) {
        const std::size_t n = std::min(json.size(), out_cap - 1u);
        if (n > 0u)
            std::memcpy(out_buf, json.data(), n);
        out_buf[n] = '\0';
    }
    return json.size();
}

const vise_vfs_anim_catalog_v1 g_merged_abi = {
    sizeof(vise_vfs_anim_catalog_v1),
    VISE_VFS_ANIM_CATALOG_ABI_MAJOR,
    VISE_VFS_ANIM_CATALOG_ABI_MINOR,
    &merged_generation,
    &merged_copy_json,
};

std::string extension_of(std::string_view path)
{
    const std::size_t slash = path.find_last_of('/');
    const std::size_t dot = path.find_last_of('.');
    if (dot == std::string_view::npos || (slash != std::string_view::npos && dot < slash))
        return {};
    std::string ext(path.substr(dot + 1u));
    for (char& c : ext)
        c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    return ext;
}

std::string stem_of(std::string_view path)
{
    const std::size_t slash = path.find_last_of('/');
    std::string_view name = slash == std::string_view::npos ? path : path.substr(slash + 1u);
    const std::size_t dot = name.find_last_of('.');
    if (dot != std::string_view::npos)
        name = name.substr(0u, dot);
    return std::string(name);
}

} // namespace

extern "C" {

// A file another mod overrides through the host: `local_path` is the file on disk, `game_path` the
// path the title reads (as registered). Animation streams (.zcd, .mrf, .zfd, .zmmd) are parsed and
// recorded as vise-vfs records its own, and announced with vise.vfs.anim_registered (and, for a graph,
// vise.vfs.animgraph_registered: an override is in place when the title mounts the file, as vise-vfs's
// InterceptedAtMount). Other files are ignored. Not an addon: the override replaces a file the title has.
void pengvin_vise_vfs_note_override(const char* local_path, const char* game_path) noexcept
{
    if (local_path == nullptr || game_path == nullptr || *local_path == '\0' || *game_path == '\0')
        return;
    try {
        const std::string_view game(game_path);
        const std::string ext = extension_of(game);
        if (ext != "zcd" && ext != "mrf" && ext != "zfd" && ext != "zmmd")
            return;
        std::string stem = stem_of(game);
        if (stem.empty())
            return;
        const uint32_t hash = joaat_lower(stem);
        const std::string path(local_path);
        g_host_catalog.record(vise_vfs::kInvalidFileTypeId, ext, std::move(stem), hash, vise_vfs::kInvalidStrIndex,
                              false, path);
        for (const auto& item : g_host_catalog.entries()) {
            if (item.path != path)
                continue;
            const std::string payload = g_host_catalog.entry_json(item);
            pengvin_vise_emit_event("vise.vfs.anim_registered", payload.c_str());
            if (vise_vfs::should_emit_animgraph_registered(vise_vfs::StreamEventKind::InterceptedAtMount,
                                                           item.file_type_id, ext))
                pengvin_vise_emit_event(vise_vfs::kAnimGraphRegisteredEvent, payload.c_str());
            break;
        }
    } catch (...) {
    }
}

// The overrides went with the mods that made them (VISE's shutdown).
void pengvin_vise_vfs_clear_overrides() noexcept
{
    try {
        g_host_catalog.reset();
    } catch (...) {
    }
}

// vise_vfs_get_anim_catalog_v1 of libvise.so: vise-vfs's catalog and the host overrides as one.
const vise_vfs_anim_catalog_v1* pengvin_vise_vfs_anim_catalog() noexcept
{
    return &g_merged_abi;
}

} // extern "C"
