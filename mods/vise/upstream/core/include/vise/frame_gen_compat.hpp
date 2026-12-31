#pragma once

#include <cstddef>
#include <cstdint>
#include <string_view>

namespace vise::core {

// vise.ini `frame_gen_compat`.
//   automatic: when a frame-generation stack is loaded or sitting next to the
//     host, or the host is the VODKA or Tequila runner, leave the shared dxgi.dll /
//     d3d12.dll vtables alone — unless an in-process overlay is required
//     (a loaded ViceHook .asi such as Kerosene, or a HUD/UI callback registered
//     during plugin init). Those draw through vise_core's DX12 overlay, so
//     automatic keeps the shared hook and frame generation stays off. VISE
//     Menu on its external D3D11 overlay does not set that flag. Set safe to
//     prefer frame generation over the in-process ViceHook overlay.
//   safe: never patch those shared vtables, even when a ViceHook overlay
//     plugin is loaded.
//   off: always patch them. DLSS-G / FSR frame generation then stays off.
enum class FrameGenCompatMode : std::uint8_t {
    automatic = 0,
    safe = 1,
    off = 2,
};

enum class FrameGenModuleKind : std::uint8_t {
    none = 0,
    streamline_interposer,
    dlss_frame_gen,
    fsr_frame_gen,
    xess_frame_gen,
};

enum class FrameGenInstallDecision : std::uint8_t {
    // Patch the COM vtable the probe found, including the process-wide
    // dxgi.dll / d3d12.dll slots.
    hook_shared_vtable,
    // Do not create a dummy device and do not patch dxgi.dll / d3d12.dll.
    // A private proxy vtable (Streamline, ReShade, a heap copy) may still be
    // patched; those are not the functions frame generation integrity-checks.
    skip_shared_vtable,
};

// Which module owns an executable pointer. `unknown` is a heap stub or a
// lookup failure — treated as unsafe to patch when shared hooks are skipped.
enum class Dx12CodeModule : std::uint8_t {
    unknown = 0,
    dxgi,
    d3d12,
    streamline_proxy,
    other_module,
};

struct FrameGenSignals {
    FrameGenCompatMode mode = FrameGenCompatMode::automatic;
    bool module_loaded = false;
    bool module_beside_host = false;
    bool host_is_vodka_runner = false;
    // A ViceHook .asi (Kerosene) or a HUD/UI callback needs vise_core's
    // in-process DX12 overlay. automatic then patches the shared vtables even
    // when frame generation is present. safe ignores this flag.
    bool in_process_overlay_required = false;
};

// A preloaded compatibility bridge registers a HUD forwarder even without an
// .asi consumer. That plumbing must not force a dummy DX12 probe on VODKA.
[[nodiscard]] constexpr bool frame_gen_overlay_required(bool vicehook_plugins,
                                                         std::size_t hud_callbacks,
                                                         std::size_t bridge_hud_callbacks,
                                                         std::size_t ui_callbacks) noexcept
{
    return vicehook_plugins || hud_callbacks > bridge_hud_callbacks || ui_callbacks > 0u;
}

// Pause menu entries (including the built-in VISE Settings screen) draw through
// vise-menu's external D3D11 overlay whenever it is loaded, so they must not
// force an in-process DX12 Present hook under DLSS/FSR Frame Generation.
[[nodiscard]] constexpr bool frame_gen_pause_overlay_required(
    std::size_t pause_entries, bool external_d3d11_overlay_loaded) noexcept
{
    return !external_d3d11_overlay_loaded && pause_entries > 0u;
}

// FACILITY_ITF | code 0x0319. Severity bit set so SUCCEEDED() is false and the
// installer stops instead of retrying, but it is not a device failure.
inline constexpr std::uint32_t frame_gen_safe_skip_hr = 0x80040319u;

inline constexpr std::size_t frame_gen_slot_present = 0u;
inline constexpr std::size_t frame_gen_slot_present1 = 1u;
inline constexpr std::size_t frame_gen_slot_resize = 2u;
inline constexpr std::size_t frame_gen_slot_resize1 = 3u;
inline constexpr std::size_t frame_gen_slot_execute = 4u;
inline constexpr std::size_t frame_gen_slot_count = 5u;

[[nodiscard]] constexpr bool is_frame_gen_safe_skip(std::uint32_t hr) noexcept
{
    return hr == frame_gen_safe_skip_hr;
}

[[nodiscard]] constexpr const char* frame_gen_safe_skip_message() noexcept
{
    return "Frame generation safe mode: VISE did not patch IDXGISwapChain::Present/"
           "Present1 or ID3D12CommandQueue::ExecuteCommandLists on the shared "
           "dxgi.dll/d3d12.dll vtables (VODKA Page Up upscaler, sl.interposer.dll, "
           "DLSS-G, FSR3 frame generation, or XeSS-FG). VISE Menu keeps drawing on "
           "the external D3D11 overlay. Set frame_gen_compat = off in vise.ini to "
           "force the in-process DX12 hook (that turns frame generation off).";
}

// Logged when automatic keeps the shared hook because an in-process overlay
// is required and frame generation is also present.
[[nodiscard]] constexpr const char* frame_gen_overlay_keeps_hook_message() noexcept
{
    return "Frame generation or the VODKA/Tequila runner is present, and an in-process "
           "overlay is required (ViceHook plugin such as Kerosene, or a registered "
           "HUD/UI callback). VISE will patch the shared dxgi.dll/d3d12.dll vtables "
           "so that overlay can draw. Frame generation stays off. Set "
           "frame_gen_compat = safe in vise.ini to keep frame generation and skip "
           "the in-process ViceHook overlay.";
}

[[nodiscard]] constexpr const char* frame_gen_compat_mode_name(FrameGenCompatMode mode) noexcept
{
    if (mode == FrameGenCompatMode::safe)
        return "safe";
    if (mode == FrameGenCompatMode::off)
        return "off";
    return "auto";
}

[[nodiscard]] constexpr unsigned char frame_gen_ascii_lower(unsigned char c) noexcept
{
    if (c >= static_cast<unsigned char>('A') && c <= static_cast<unsigned char>('Z'))
        return static_cast<unsigned char>(c - static_cast<unsigned char>('A') +
                                           static_cast<unsigned char>('a'));
    return c;
}

[[nodiscard]] constexpr bool frame_gen_ascii_ieq(std::string_view a, std::string_view b) noexcept
{
    if (a.size() != b.size())
        return false;
    for (std::size_t i = 0u; i < a.size(); ++i) {
        if (frame_gen_ascii_lower(static_cast<unsigned char>(a[i])) !=
            frame_gen_ascii_lower(static_cast<unsigned char>(b[i])))
            return false;
    }
    return true;
}

[[nodiscard]] constexpr std::string_view frame_gen_base_name(std::string_view path) noexcept
{
    const std::size_t slash = path.find_last_of("/\\");
    if (slash == std::string_view::npos)
        return path;
    return path.substr(slash + 1u);
}

// File name only, or a path. Case-insensitive. Not a match for nvngx_dlss.dll
// (upscale without frame generation) or libxess.dll.
[[nodiscard]] constexpr FrameGenModuleKind frame_gen_module_kind(std::string_view file_name) noexcept
{
    const std::string_view base = frame_gen_base_name(file_name);
    if (frame_gen_ascii_ieq(base, "sl.interposer.dll"))
        return FrameGenModuleKind::streamline_interposer;
    if (frame_gen_ascii_ieq(base, "sl.dlss_g.dll") || frame_gen_ascii_ieq(base, "sl.dlssg.dll") ||
        frame_gen_ascii_ieq(base, "nvngx_dlssg.dll"))
        return FrameGenModuleKind::dlss_frame_gen;
    if (frame_gen_ascii_ieq(base, "amd_fidelityfx_dx12.dll") ||
        frame_gen_ascii_ieq(base, "amd_fidelityfx_framegeneration_dx12.dll") ||
        frame_gen_ascii_ieq(base, "ffx_framegeneration_dx12.dll") ||
        frame_gen_ascii_ieq(base, "ffx_frameinterpolation_x64.dll"))
        return FrameGenModuleKind::fsr_frame_gen;
    if (frame_gen_ascii_ieq(base, "libxess_fg.dll"))
        return FrameGenModuleKind::xess_frame_gen;
    return FrameGenModuleKind::none;
}

[[nodiscard]] constexpr Dx12CodeModule dx12_code_module_from_filename(std::string_view file_name) noexcept
{
    const std::string_view base = frame_gen_base_name(file_name);
    if (base.empty())
        return Dx12CodeModule::unknown;
    if (frame_gen_ascii_ieq(base, "dxgi.dll"))
        return Dx12CodeModule::dxgi;
    if (frame_gen_ascii_ieq(base, "d3d12.dll") || frame_gen_ascii_ieq(base, "d3d12core.dll"))
        return Dx12CodeModule::d3d12;
    if (frame_gen_ascii_ieq(base, "sl.interposer.dll"))
        return Dx12CodeModule::streamline_proxy;
    return Dx12CodeModule::other_module;
}

[[nodiscard]] constexpr bool frame_gen_exe_has_prefix(std::string_view base, std::string_view prefix) noexcept
{
    constexpr std::string_view kSuffix{".exe"};
    if (base.size() < prefix.size() + kSuffix.size())
        return false;
    if (!frame_gen_ascii_ieq(base.substr(0u, prefix.size()), prefix))
        return false;
    return frame_gen_ascii_ieq(base.substr(base.size() - kSuffix.size()), kSuffix);
}

// `vodka.exe` and `vodka-0.7.7.exe`, and the same names of its fork Tequila
// (`tequila.exe`), which keeps VODKA's boot pipeline compile and its frame
// generation. Not `*-launcher.exe` or `*-setup.exe`.
[[nodiscard]] constexpr bool frame_gen_host_is_vodka_runner(std::string_view exe_file_name) noexcept
{
    const std::string_view base = frame_gen_base_name(exe_file_name);
    if (frame_gen_ascii_ieq(base, "vodka-launcher.exe") || frame_gen_ascii_ieq(base, "vodka-setup.exe") ||
        frame_gen_ascii_ieq(base, "tequila-launcher.exe") || frame_gen_ascii_ieq(base, "tequila-setup.exe"))
        return false;
    return frame_gen_exe_has_prefix(base, "vodka") || frame_gen_exe_has_prefix(base, "tequila");
}

// Accepts auto, automatic, safe, off. On failure `out` is left unchanged.
[[nodiscard]] constexpr bool frame_gen_compat_from_text(std::string_view text,
                                                       FrameGenCompatMode& out) noexcept
{
    while (!text.empty() && (text.front() == ' ' || text.front() == '\t'))
        text.remove_prefix(1u);
    while (!text.empty() &&
           (text.back() == ' ' || text.back() == '\t' || text.back() == '\r'))
        text.remove_suffix(1u);
    if (frame_gen_ascii_ieq(text, "auto") || frame_gen_ascii_ieq(text, "automatic")) {
        out = FrameGenCompatMode::automatic;
        return true;
    }
    if (frame_gen_ascii_ieq(text, "safe")) {
        out = FrameGenCompatMode::safe;
        return true;
    }
    if (frame_gen_ascii_ieq(text, "off")) {
        out = FrameGenCompatMode::off;
        return true;
    }
    return false;
}

// Frame generation is loaded, sitting next to the host, or the host is VODKA or Tequila
// (Page Up enables DLSS-G / FSR FG later).
[[nodiscard]] constexpr bool frame_gen_stack_detected(FrameGenSignals signals) noexcept
{
    return signals.module_loaded || signals.module_beside_host || signals.host_is_vodka_runner;
}

[[nodiscard]] constexpr FrameGenInstallDecision decide_frame_gen_install(FrameGenSignals signals) noexcept
{
    // The user asked for the shared vtables. ViceHook plugins stay visible and
    // frame generation stays off.
    if (signals.mode == FrameGenCompatMode::off)
        return FrameGenInstallDecision::hook_shared_vtable;
    // The user asked for frame generation, including over Kerosene.
    if (signals.mode == FrameGenCompatMode::safe)
        return FrameGenInstallDecision::skip_shared_vtable;
    // automatic: skip only when frame generation is in play and nothing needs
    // vise_core's in-process DX12 overlay. A ViceHook plugin keeps the hook.
    if (frame_gen_stack_detected(signals) && !signals.in_process_overlay_required)
        return FrameGenInstallDecision::skip_shared_vtable;
    return FrameGenInstallDecision::hook_shared_vtable;
}

// `skip_shared_vtable` may patch a Streamline/other private vtable. It must
// not patch dxgi.dll, d3d12.dll, or an unknown target.
[[nodiscard]] constexpr bool frame_gen_may_patch_code(FrameGenInstallDecision decision,
                                                     Dx12CodeModule module) noexcept
{
    if (decision == FrameGenInstallDecision::hook_shared_vtable)
        return true;
    return module == Dx12CodeModule::streamline_proxy || module == Dx12CodeModule::other_module;
}

// Present-family slots sit on the swap-chain vtable. ExecuteCommandLists sits
// on the command-queue vtable.
enum class FrameGenSlotId : std::uint8_t {
    present = 0,
    present1,
    resize,
    resize1,
    execute,
};

// True when `vtable` is the raw image that frame generation integrity-checks.
// A heap copy is `unknown` and is not this image.
[[nodiscard]] constexpr bool frame_gen_slot_is_shared_image(FrameGenSlotId slot,
                                                           Dx12CodeModule vtable) noexcept
{
    if (slot == FrameGenSlotId::execute)
        return vtable == Dx12CodeModule::d3d12;
    return vtable == Dx12CodeModule::dxgi;
}

// `code` owns the function currently stored in the slot. `vtable` owns the
// vtable bytes. skip_shared_vtable never writes dxgi.dll or d3d12.dll, and it
// never replaces a dxgi / d3d12 / unknown function. A Streamline or other
// private target may still be patched.
[[nodiscard]] constexpr bool frame_gen_may_patch_slot(FrameGenInstallDecision decision,
                                                     FrameGenSlotId slot,
                                                     Dx12CodeModule code,
                                                     Dx12CodeModule vtable) noexcept
{
    if (decision == FrameGenInstallDecision::hook_shared_vtable)
        return true;
    if (frame_gen_slot_is_shared_image(slot, vtable))
        return false;
    return frame_gen_may_patch_code(decision, code);
}

} // namespace vise::core
