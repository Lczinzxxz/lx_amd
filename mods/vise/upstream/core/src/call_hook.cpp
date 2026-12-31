#include <vise/call_hook.hpp>

#include "hook_memory.hpp"

#include <cstring>

namespace vise::core {
namespace {

bool fail(std::string* out_error, const char* message)
{
    if (out_error != nullptr)
        out_error->assign(message);
    return false;
}

} // namespace

CallHook::~CallHook() noexcept
{
    (void)uninstall();
}

bool CallHook::install(void* site, void* detour,
                       std::span<const uint8_t, patch_len> expected_call,
                       std::atomic<void*>& out_original, std::string* out_error)
{
    if (out_error != nullptr)
        out_error->clear();
    if (installed())
        return fail(out_error, "call hook is already installed");
    if (site == nullptr || detour == nullptr || site == detour)
        return fail(out_error, "call hook needs distinct, non-null site and detour addresses");
    if (expected_call.front() != 0xE8u)
        return fail(out_error, "call hook expected_call must start with E8");

#if VISE_NEAR_HOOK_WIN64
    const auto address = reinterpret_cast<std::uintptr_t>(site);
    auto* site_bytes = static_cast<uint8_t*>(site);
    std::array<uint8_t, patch_len> original{};
    std::memcpy(original.data(), expected_call.data(), original.size());
    if (std::memcmp(site_bytes, original.data(), original.size()) != 0)
        return fail(out_error, "call hook target does not match expected bytes");

    const auto end = address + patch_len;
    const auto original_target = hook_memory::rel32_target(end, original.data() + 1u);
    const auto detour_address = reinterpret_cast<std::uintptr_t>(detour);
    int32_t displacement = 0;
    const bool direct = hook_memory::rel32(end, detour_address, displacement);
    hook_memory::ExecutableBlock stub(direct ? 0u : address);
    if (!direct) {
        if (stub.data() == nullptr)
            return fail(out_error, "no free memory within 2 GB of the call hook site");
        if (!hook_memory::rel32(end, reinterpret_cast<std::uintptr_t>(stub.data()), displacement))
            return fail(out_error, "call hook stub is out of rel32 range");
        hook_memory::write_abs_jmp64(stub.data(), detour_address);
        if (!stub.make_executable())
            return fail(out_error, "could not make the call hook stub executable");
    }

    auto patched = original;
    std::memcpy(patched.data() + 1u, &displacement, sizeof(displacement));
    const auto result = hook_memory::patch_code(
        site_bytes, original, 1u, std::span(patched).subspan(1u),
        &out_original, reinterpret_cast<void*>(original_target));
    if (!result.committed)
        return fail(out_error, result.error);

    stub.retain();
    site_ = site_bytes;
    bytes_.original = original;
    bytes_.patched = patched;
    if (!result.ok() && out_error != nullptr)
        out_error->assign(result.error);
    return true;
#else
    (void)out_original;
    return fail(out_error, "call hook is only supported on Windows x64");
#endif
}

bool CallHook::uninstall() noexcept
{
#if VISE_NEAR_HOOK_WIN64
    if (!installed())
        return false;
    const auto result = hook_memory::patch_code(
        site_, bytes_.patched, 1u, std::span(bytes_.original).subspan(1u));
    if (result.committed)
        site_ = nullptr;
    return result.committed;
#else
    return false;
#endif
}

} // namespace vise::core
