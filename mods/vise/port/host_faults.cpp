#include "host_faults.hpp"

#include <vise/fault_guard.hpp>

#include <algorithm>
#include <cstddef>
#include <cstring>

namespace {

pengvin_host_api_t g_real{};
pengvin_host_api_t g_table{};

// natives.invoke puts the title's script lock back after a fault and returns false.
bool invoke(uint64_t hash, const uint64_t* args, size_t arg_count, uint64_t* ret, size_t ret_cap)
{
    const vise::core::HostCatchesFaults host_catches;
    return g_real.natives.invoke(hash, args, arg_count, ret, ret_cap);
}

// PengVIn finds out what can be read by reading it.
bool read(uintptr_t addr, uint8_t* out, size_t len)
{
    const vise::core::HostCatchesFaults host_catches;
    return g_real.memory.read(addr, out, len);
}

bool write(uintptr_t addr, const uint8_t* data, size_t len)
{
    const vise::core::HostCatchesFaults host_catches;
    return g_real.memory.write(addr, data, len);
}

bool is_readable(uintptr_t addr, size_t len)
{
    const vise::core::HostCatchesFaults host_catches;
    return g_real.memory.is_readable(addr, len);
}

bool run_guarded(uintptr_t ctx, pengvin_guarded_fn func, uintptr_t arg, uint32_t* out_signal, uintptr_t* out_addr)
{
    const vise::core::HostCatchesFaults host_catches;
    return g_real.memory_ext.run_guarded(ctx, func, arg, out_signal, out_addr);
}

bool patch_live(uintptr_t ctx, uintptr_t addr, const uint8_t* expected, const uint8_t* new_bytes, size_t len)
{
    const vise::core::HostCatchesFaults host_catches;
    return g_real.memory_ext.patch_live(ctx, addr, expected, new_bytes, len);
}

template <typename Fn>
void stand_aside(Fn*& call, Fn* ours)
{
    if (call)
        call = ours;
}

}  // namespace

const pengvin_host_api_t* pengvin_vise_host_catching_faults(const pengvin_host_api_t* host) noexcept
{
    if (!host)
        return nullptr;
    // An older host's table is shorter: what it lacks stays null, and `size` still says so.
    pengvin_host_api_t copy{};
    const size_t size = std::min<size_t>(host->size, sizeof(copy));
    std::memcpy(&copy, host, size);
    copy.size = static_cast<uint32_t>(size);
    g_real = copy;
    stand_aside(copy.natives.invoke, &invoke);
    stand_aside(copy.memory.read, &read);
    stand_aside(copy.memory.write, &write);
    stand_aside(copy.memory.is_readable, &is_readable);
    stand_aside(copy.memory_ext.run_guarded, &run_guarded);
    stand_aside(copy.memory_ext.patch_live, &patch_live);
    g_table = copy;
    return &g_table;
}
