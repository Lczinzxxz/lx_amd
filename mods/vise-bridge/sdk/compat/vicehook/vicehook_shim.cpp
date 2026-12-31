// PengVIn port: link this file into a ViceHook plugin rebuilt as a Linux .so.
//
// It defines every ViceHook export (351, as ViceHook.dll exports them) as a hidden function that
// calls libvise.so through the table VISE binds with vise_vh_shim_bind (see dispatch.h). Hidden,
// so two plugins never take each other's copies and the names never reach other mods.
//
// Before VISE has bound the table, or for an export the running VISE does not list, a call does
// nothing and returns zero (FALSE, 0, 0.0, null).

#if defined(__GNUC__)
#  define VH_API extern "C" __attribute__((visibility("hidden")))
#endif

#include "dispatch.h"

#include <atomic>
#include <cstddef>

namespace {

std::atomic<const vise_vh_dispatch_v1*> g_table{nullptr};

#define VISE_VH_HAS(table, name)                                                              \
    ((table) != nullptr &&                                                                    \
     (table)->size >= offsetof(vise_vh_dispatch_v1, name) + sizeof((table)->name) &&          \
     (table)->name != nullptr)

} // namespace

extern "C" VISE_VH_SHIM_HIDDEN int vise_vh_shim_bind(const vise_vh_dispatch_v1* table)
{
    if (table != nullptr && table->size < offsetof(vise_vh_dispatch_v1, scriptRegister))
        return 0;
    g_table.store(table, std::memory_order_release);
    return 1;
}

#define VISE_VH_THUNK(ret, name, params, args)                                                 \
    VH_API ret name params                                                                     \
    {                                                                                          \
        const vise_vh_dispatch_v1* table = g_table.load(std::memory_order_acquire);            \
        if (VISE_VH_HAS(table, name))                                                          \
            return table->name args;                                                           \
        return static_cast<ret>(0);                                                            \
    }

VISE_VH_DISPATCH_V1(VISE_VH_THUNK)

#undef VISE_VH_THUNK
#undef VISE_VH_HAS
