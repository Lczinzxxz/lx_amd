#ifndef VISE_COMPAT_VICEHOOK_TYPES_H
#define VISE_COMPAT_VICEHOOK_TYPES_H

/*
 * VISE clean-room MIT compatibility header: ViceHook value types.
 *
 * Matches the binary layout of VI 8-byte script VM cells used by
 * ViceHook plugins (16-byte opaque entity handles and 16-byte 3D vectors).
 */

#ifdef __cplusplus
#  include <cstdint>
#else
#  include <stdint.h>
#endif

typedef uint64_t Any;
typedef uint32_t Hash;
typedef int BOOL;

#ifndef TRUE
#  define TRUE 1
#endif
#ifndef FALSE
#  define FALSE 0
#endif

#pragma pack(push, 1)

typedef struct Entity {
    uint64_t a;
    uint64_t b;
#ifdef __cplusplus
    Entity() noexcept : a(0), b(0) {}
    Entity(uint64_t low, uint64_t high) noexcept : a(low), b(high) {}
    bool valid() const noexcept { return a != 0 || b != 0; }
    bool operator==(const Entity& rhs) const noexcept { return a == rhs.a && b == rhs.b; }
    bool operator!=(const Entity& rhs) const noexcept { return !(*this == rhs); }
#endif
} Entity;

typedef Entity Ped;
typedef Entity Vehicle;
typedef Entity Object;

typedef struct Vector3 {
    float x;
    float y;
    float z;
    float _w;
#ifdef __cplusplus
    Vector3() noexcept : x(0.0f), y(0.0f), z(0.0f), _w(0.0f) {}
    Vector3(float px, float py, float pz, float pw = 0.0f) noexcept
        : x(px), y(py), z(pz), _w(pw) {}
#endif
} Vector3;

#pragma pack(pop)

#ifndef VH_STATIC_ASSERT
#  ifdef __cplusplus
#    define VH_STATIC_ASSERT(cond, msg) static_assert((cond), msg)
#  else
#    define VH_STATIC_ASSERT(cond, msg) _Static_assert((cond), msg)
#  endif
#endif

VH_STATIC_ASSERT(sizeof(Entity) == 16, "ViceHook Entity must span two 8-byte VM cells");
VH_STATIC_ASSERT(sizeof(Vector3) == 16, "ViceHook Vector3 must span two 8-byte VM cells");

#endif /* VISE_COMPAT_VICEHOOK_TYPES_H */
