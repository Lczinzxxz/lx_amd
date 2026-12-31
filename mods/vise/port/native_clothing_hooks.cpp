#include "native_clothing_hooks.hpp"

namespace vise::port::native_clothing {

uint32_t HookLinks::install(const pengvin_detours_api_t& api, const void* key, uintptr_t target,
                            std::span<const uint8_t> expected, uintptr_t detour, uintptr_t* out_original) noexcept
{
    if (key == nullptr || api.install == nullptr || expected.size() < 5u || expected.size() > 32u)
        return PENGVIN_HOOK_INVALID;
    std::scoped_lock lock(mutex_);
    std::pair<const void*, uint64_t>* free_slot = nullptr;
    for (auto& link : links_) {
        if (link.first == key)
            return PENGVIN_HOOK_OK;
        if (link.first == nullptr && free_slot == nullptr)
            free_slot = &link;
    }
    if (free_slot == nullptr)
        return links_full;
    pengvin_detour_desc_t desc{};
    desc.size = sizeof(desc);
    desc.target = target;
    desc.expected = expected.data();
    desc.expected_len = expected.size();
    desc.detour = detour;
    desc.out_original = out_original;
    uint64_t handle = 0u;
    const uint32_t code = api.install(api.ctx, &desc, &handle);
    if (code == PENGVIN_HOOK_OK)
        *free_slot = {key, handle};
    return code;
}

bool HookLinks::remove(const pengvin_detours_api_t& api, const void* key) noexcept
{
    std::scoped_lock lock(mutex_);
    for (auto& link : links_) {
        if (link.first != key || key == nullptr)
            continue;
        if (api.remove == nullptr)
            return false;
        const uint32_t code = api.remove(api.ctx, link.second);
        if (code != PENGVIN_HOOK_OK && code != PENGVIN_HOOK_NOT_FOUND)
            return false;
        link = {};
        return true;
    }
    return true;
}

bool HookLinks::installed(const void* key) const noexcept
{
    std::scoped_lock lock(mutex_);
    for (const auto& link : links_) {
        if (link.first == key && key != nullptr)
            return true;
    }
    return false;
}

const char* refusal_text(uint32_t code) noexcept
{
    switch (code) {
    case PENGVIN_HOOK_OK:
        return "";
    case PENGVIN_HOOK_BYTES_DIFFER:
        return "game code does not match";
    case PENGVIN_HOOK_INVALID:
        return "the hook target is not the title's code";
    case PENGVIN_HOOK_UNSUPPORTED:
        return "the function's first instructions cannot be moved";
    case PENGVIN_HOOK_NO_MEMORY:
        return "no free memory within 2 GB of the function";
    case PENGVIN_HOOK_BUSY:
        return "the jump could not be written right now";
    case PENGVIN_HOOK_TAKEN:
        return "another mod holds this function alone, or another hook covers its first bytes";
    case HookLinks::links_full:
        return "more clothing hooks than VISE keeps links for";
    default:
        return "PengVIn refused the hook";
    }
}

} // namespace vise::port::native_clothing
