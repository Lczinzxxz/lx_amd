// Unit tests for vise::compat::vehicle_parts_snapshot (used by ViceHook getVehicleParts on PengVIn).
#include <vh_vehicle_parts.hpp>

#include <array>
#include <cstdint>
#include <cstring>
#include <string>
#include <vector>

namespace {

struct FakeModItem {
    uint8_t pad[0x20]{};
    uint32_t hash = 0;
};

struct FakePendingList {
    uint8_t pad[0x0c]{};
    uint32_t size = 0;
    uintptr_t items[8]{};
};

struct FakeModComponent {
    alignas(16) uint8_t bytes[0x320]{};
};

void write_u32(FakeModComponent& comp, uintptr_t offset, uint32_t value)
{
    std::memcpy(comp.bytes + offset, &value, sizeof(value));
}

void write_ptr(FakeModComponent& comp, uintptr_t offset, uintptr_t value)
{
    std::memcpy(comp.bytes + offset, &value, sizeof(value));
}

#define CHECK(cond)                                                                              \
    do {                                                                                         \
        if (!(cond)) {                                                                           \
            return std::string(__FILE__) + ":" + std::to_string(__LINE__) + ": " #cond;          \
        }                                                                                        \
    } while (0)

std::string small_cap_does_not_overflow_and_returns_total()
{
    FakeModItem items[5]{};
    const uint32_t hashes[5] = {0x11u, 0x22u, 0x33u, 0x44u, 0x55u};
    uintptr_t table[5]{};
    for (int i = 0; i < 5; ++i) {
        items[i].hash = hashes[i];
        table[i] = reinterpret_cast<uintptr_t>(&items[i]);
    }
    FakeModComponent comp{};
    write_u32(comp, 0x304u, 5u);
    write_ptr(comp, 0x308u, reinterpret_cast<uintptr_t>(table));

    // Sentinel-guarded buffer of capacity 2: entries 2..5 must stay untouched.
    constexpr uint32_t kSentinel = 0xDEADBEEFu;
    std::array<uint32_t, 6> buf{};
    buf.fill(kSentinel);
    const int total = vise::compat::vehicle_parts_snapshot(reinterpret_cast<uintptr_t>(&comp), buf.data(), 2);
    CHECK(total == 5);
    CHECK(buf[0] == 0x11u);
    CHECK(buf[1] == 0x22u);
    for (size_t i = 2; i < buf.size(); ++i)
        CHECK(buf[i] == kSentinel);
    return {};
}

std::string null_buffer_size_query_returns_total()
{
    FakeModItem items[3]{};
    uintptr_t table[3]{};
    for (int i = 0; i < 3; ++i) {
        items[i].hash = 0x100u + static_cast<uint32_t>(i);
        table[i] = reinterpret_cast<uintptr_t>(&items[i]);
    }
    FakeModItem pending_add{};
    pending_add.hash = 0x200u;
    FakePendingList add_list{};
    add_list.size = 1u;
    add_list.items[0] = reinterpret_cast<uintptr_t>(&pending_add);

    FakeModItem pending_rem{};
    pending_rem.hash = 0x101u;
    FakePendingList rem_list{};
    rem_list.size = 1u;
    rem_list.items[0] = reinterpret_cast<uintptr_t>(&pending_rem);

    FakeModComponent comp{};
    write_u32(comp, 0x304u, 3u);
    write_ptr(comp, 0x308u, reinterpret_cast<uintptr_t>(table));
    write_ptr(comp, 0x288u, reinterpret_cast<uintptr_t>(&add_list));
    write_ptr(comp, 0x290u, reinterpret_cast<uintptr_t>(&rem_list));

    // Null out + cap 0 must succeed as a size query (3 - 1 removed + 1 added = 3).
    const int count = vise::compat::vehicle_parts_snapshot(reinterpret_cast<uintptr_t>(&comp), nullptr, 0);
    CHECK(count == 3);

    uint32_t out[4]{};
    const int copied = vise::compat::vehicle_parts_snapshot(reinterpret_cast<uintptr_t>(&comp), out, 4);
    CHECK(copied == 3);
    CHECK(out[0] == 0x100u);
    CHECK(out[1] == 0x102u);
    CHECK(out[2] == 0x200u);
    return {};
}

} // namespace

extern "C" const char* vise_vehicle_parts_test(const char* name)
{
    static thread_local std::string err;
    err.clear();
    const std::string wanted = name ? name : "";
    if (wanted == "small_cap_does_not_overflow_and_returns_total")
        err = small_cap_does_not_overflow_and_returns_total();
    else if (wanted == "null_buffer_size_query_returns_total")
        err = null_buffer_size_query_returns_total();
    else
        err = "unknown case: " + wanted;
    return err.empty() ? nullptr : err.c_str();
}
