#include <shvi/shvi.h>
#include <vicehook/main.h>
#include <vise/compat/vicehook_v010.h>

#include <stddef.h>

_Static_assert(sizeof(VhPad) == 12, "0.9.1 controller layout");
_Static_assert(offsetof(VhPad, thumbRX) == 8, "0.9.1 right stick offset");
_Static_assert(sizeof(DWORD) == 4, "0.9.1 DWORD width");
_Static_assert(sizeof(VhFlow) == 16, "0.10.1 VhFlow layout");
_Static_assert(offsetof(VhFlow, activeNodes) == 12, "0.10.1 VhFlow activeNodes offset");

/* Compile-time C11 verification of clean-room compat headers. */
int vise_compat_c11_header_check(void)
{
    shvi_entity_ref ref = {1u, 2u};
    Entity ent = {3u, 4u};
    Vector3 vec = {1.0f, 2.0f, 3.0f, 0.0f};
    uint64_t hash = shvi_engine_hash("GET_CLOCK_HOURS");
    return (sizeof(ref) == 16 && sizeof(ent) == 16 && sizeof(vec) == 16 &&
            (hash & 0xFFFF000000000000ULL) == SHVI_ENGINE_HASH_TAG)
               ? 0
               : 1;
}
