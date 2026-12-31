#include <vicehook/main.h>

#include "compat_overlay.hpp"

// runtime() is file-local to vicehook_dll.cpp. That TU defines vicehook_live_overlay().

VH_API int createTextureFromPixels(const uint32_t* bgra, int width, int height)
{
    return vise::compat::vicehook_live_overlay().create_texture_from_pixels(bgra, width, height);
}

VH_API BOOL setTexturePixels(int texture, const uint32_t* bgra, int width, int height)
{
    if (texture <= 0)
        return FALSE;
    const bool ok = vise::compat::vicehook_live_overlay().update_memory_texture(
        static_cast<uint32_t>(texture), bgra, width, height);
    return ok ? TRUE : FALSE;
}
