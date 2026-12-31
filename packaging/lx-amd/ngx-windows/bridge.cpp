// SPDX-License-Identifier: MIT
#include <vulkan/vulkan.h>
#include <nvsdk_ngx_vk.h>

static_assert(sizeof(wchar_t) == 2);
static_assert(sizeof(NVSDK_NGX_FeatureCommonInfo) == 40);
static_assert(sizeof(NVSDK_NGX_FeatureDiscoveryInfo) == 56);
static_assert(sizeof(NVSDK_NGX_FeatureRequirement) == 264);
static_assert(sizeof(NVSDK_NGX_Resource_VK) == 56);

extern "C" __declspec(dllexport) unsigned int LxNgxAbi() {
    return 1;
}

extern "C" __declspec(dllexport) NVSDK_NGX_Result LxNgxInit(
    const char* project, NVSDK_NGX_EngineType engine, const char* version,
    const wchar_t* data, VkInstance instance, VkPhysicalDevice physical,
    VkDevice device, PFN_vkGetInstanceProcAddr instance_proc,
    PFN_vkGetDeviceProcAddr device_proc, NVSDK_NGX_Version sdk,
    const NVSDK_NGX_FeatureCommonInfo* info) {
    return NVSDK_NGX_VULKAN_Init_with_ProjectID(
        project, engine, version, data, instance, physical, device,
        instance_proc, device_proc, info, sdk);
}

extern "C" __declspec(dllexport) NVSDK_NGX_Result LxNgxShutdown(
    VkDevice device, unsigned int* remaining) {
    *remaining = 0;
    return NVSDK_NGX_VULKAN_Shutdown1(device);
}