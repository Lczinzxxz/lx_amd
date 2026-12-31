// ViceHook SDK: value types of the GTA VI script VM.
//
// Every native argument and result is made of 8-byte cells. Entities are
// 16-byte script references and a Vector3 is x,y packed in one cell and z in
// the next, so both take two cells.
#pragma once
#include <cstdint>

typedef uint64_t Any;      // one raw cell
typedef uint32_t Hash;     // joaat-style 32-bit hash
typedef int BOOL;

#ifndef TRUE
#define TRUE 1
#define FALSE 0
#endif

#pragma pack(push, 1)
// A script entity reference (ped, vehicle, object, ...). Opaque: compare it,
// store it, pass it back. All zero means "none".
struct Entity {
    uint64_t a = 0, b = 0;
    bool valid() const { return a != 0 || b != 0; }
    bool operator==(const Entity& o) const { return a == o.a && b == o.b; }
    bool operator!=(const Entity& o) const { return !(*this == o); }
};
typedef Entity Ped;
typedef Entity Vehicle;
typedef Entity Object;

struct Vector3 {
    float x = 0, y = 0, z = 0;
    float _w = 0;  // fourth lane of the VM's 16-byte vector; ignored
};
#pragma pack(pop)

static_assert(sizeof(Entity) == 16, "two cells");
static_assert(sizeof(Vector3) == 16, "two cells");
