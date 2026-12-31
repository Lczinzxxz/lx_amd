cmake_minimum_required(VERSION 3.22)
project(lx-ngx LANGUAGES CXX)

set(NVIDIA_DLSS_SDK "" CACHE PATH "Local NVIDIA DLSS SDK checkout")
find_package(Vulkan REQUIRED)
find_library(NGX_LIBRARY NAMES nvsdk_ngx_s
    PATHS "${NVIDIA_DLSS_SDK}/lib/Windows_x86_64" "${NVIDIA_DLSS_SDK}/lib"
    PATH_SUFFIXES x86_64 dev rel
    REQUIRED NO_DEFAULT_PATH
)

add_library(lx-ngx SHARED bridge.cpp bridge.def)
target_compile_features(lx-ngx PRIVATE cxx_std_17)
target_include_directories(lx-ngx PRIVATE "${NVIDIA_DLSS_SDK}/include")
set_property(TARGET lx-ngx PROPERTY MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")
target_link_libraries(lx-ngx PRIVATE
    Vulkan::Headers
    "${NGX_LIBRARY}"
    advapi32 crypt32 wintrust shlwapi version shell32 ole32 user32
    setupapi cfgmgr32 dxgi dxguid psapi
)
