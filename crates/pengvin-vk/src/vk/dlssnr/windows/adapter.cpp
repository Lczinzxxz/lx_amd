// The adapter (../bridge.cpp) as a Windows library. After KittenSX's neural/adapter.cpp (GPL-3.0-or-later).
#include "nr_vulkan.hpp"
// Fills the driver's functions: the program opened the driver itself. Answers the name of one that is absent, or null.
extern "C" __declspec(dllexport) const char* pengvin_dlssnr_vulkan_v1(PFN_vkGetInstanceProcAddr get, VkInstance instance) {
    vkGetInstanceProcAddr = get;
    const char* absent = nullptr;
    // vkCreateInstance belongs to no instance: asked of one, the loader and the driver both answer null.
#define X(f) f = reinterpret_cast<PFN_##f>(get(instance, #f)); if (!f) f = reinterpret_cast<PFN_##f>(get(nullptr, #f)); if (!f) absent = #f;
    NR_VULKAN(X)
#undef X
    return absent;
}
#include "bridge.cpp"
