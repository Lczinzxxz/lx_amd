#pragma once

#include <vise.h>

#include <array>
#include <bit>
#include <compare>
#include <cstddef>
#include <cstdint>
#include <functional>
#include <map>
#include <optional>
#include <string>
#include <string_view>
#include <unordered_map>
#include <vector>

namespace vise::core {

// Case-insensitive ASCII Jenkins One-At-A-Time hash (RAGE engine convention).
uint32_t joaat(std::string_view text) noexcept;

// Fixed-capacity, allocation-free invocation context for native and interface calls.
struct NativeCallContext {
    static constexpr std::size_t max_native_args = 32;
    static constexpr std::size_t max_native_returns = 4;

    std::array<uint64_t, max_native_args> args{};
    uint32_t arg_count = 0;
    std::array<uint64_t, max_native_returns> returns{};
    uint32_t return_count = 0;

    bool push_u64(uint64_t value) noexcept
    {
        const auto count = static_cast<std::size_t>(arg_count);
        if (count >= max_native_args)
            return false;
        args[count] = value;
        ++arg_count;
        return true;
    }

    bool push_i64(int64_t value) noexcept
    {
        return push_u64(static_cast<uint64_t>(value));
    }

    bool push_i32(int32_t value) noexcept
    {
        return push_u64(static_cast<uint64_t>(static_cast<uint32_t>(value)));
    }

    bool push_f32(float value) noexcept
    {
        static_assert(sizeof(float) == sizeof(uint32_t));
        return push_u64(static_cast<uint64_t>(std::bit_cast<uint32_t>(value)));
    }

    bool push_ptr(const void* value) noexcept
    {
        return push_u64(static_cast<uint64_t>(reinterpret_cast<std::uintptr_t>(value)));
    }

    uint64_t arg_u64(std::size_t index) const noexcept
    {
        if (index >= static_cast<std::size_t>(arg_count) || index >= max_native_args)
            return 0;
        return args[index];
    }

    int64_t arg_i64(std::size_t index) const noexcept
    {
        return static_cast<int64_t>(arg_u64(index));
    }

    int32_t arg_i32(std::size_t index) const noexcept
    {
        return static_cast<int32_t>(static_cast<uint32_t>(arg_u64(index)));
    }

    float arg_f32(std::size_t index) const noexcept
    {
        static_assert(sizeof(float) == sizeof(uint32_t));
        if (index >= static_cast<std::size_t>(arg_count) || index >= max_native_args)
            return 0.0f;
        return std::bit_cast<float>(static_cast<uint32_t>(args[index]));
    }

    void* arg_ptr(std::size_t index) const noexcept
    {
        return reinterpret_cast<void*>(static_cast<std::uintptr_t>(arg_u64(index)));
    }

    bool set_return_u64(uint64_t value, std::size_t index = 0) noexcept
    {
        if (index >= max_native_returns)
            return false;
        returns[index] = value;
        if (index + 1u > static_cast<std::size_t>(return_count))
            return_count = static_cast<uint32_t>(index + 1u);
        return true;
    }

    bool set_return_i64(int64_t value, std::size_t index = 0) noexcept
    {
        return set_return_u64(static_cast<uint64_t>(value), index);
    }

    bool set_return_i32(int32_t value, std::size_t index = 0) noexcept
    {
        return set_return_u64(static_cast<uint64_t>(static_cast<uint32_t>(value)), index);
    }

    bool set_return_f32(float value, std::size_t index = 0) noexcept
    {
        static_assert(sizeof(float) == sizeof(uint32_t));
        return set_return_u64(static_cast<uint64_t>(std::bit_cast<uint32_t>(value)), index);
    }

    uint64_t return_u64(std::size_t index = 0) const noexcept
    {
        if (index >= static_cast<std::size_t>(return_count) || index >= max_native_returns)
            return 0;
        return returns[index];
    }

    int64_t return_i64(std::size_t index = 0) const noexcept
    {
        return static_cast<int64_t>(return_u64(index));
    }

    int32_t return_i32(std::size_t index = 0) const noexcept
    {
        return static_cast<int32_t>(static_cast<uint32_t>(return_u64(index)));
    }

    float return_f32(std::size_t index = 0) const noexcept
    {
        static_assert(sizeof(float) == sizeof(uint32_t));
        if (index >= static_cast<std::size_t>(return_count) || index >= max_native_returns)
            return 0.0f;
        return std::bit_cast<float>(static_cast<uint32_t>(returns[index]));
    }

    void reset() noexcept
    {
        args.fill(0);
        arg_count = 0;
        returns.fill(0);
        return_count = 0;
    }
};

using NativeHandler = vise_status_t (*)(void* user, NativeCallContext& ctx) noexcept;

// Typed interface virtual-slot identifier alongside hash-addressed natives.
struct InterfaceMethodKey {
    uint32_t type_id = 0;
    uint32_t method_slot = 0;

    bool operator==(const InterfaceMethodKey&) const noexcept = default;
    auto operator<=>(const InterfaceMethodKey&) const noexcept = default;
};

struct NativeDescriptor {
    uint64_t hash = 0;
    std::optional<InterfaceMethodKey> interface_method;
    std::string name;
    NativeHandler handler = nullptr;
    void* user = nullptr;
};

// Host-side dispatch table for hash-addressed natives and typed interface methods.
// Registration and unregistration are expected to occur on the owning host thread;
// invoke / invoke_interface are read-only once populated.
class NativeRegistry {
public:
    struct HostFallback {
        void* user = nullptr;
        bool (*exists)(void* user, uint64_t hash) noexcept = nullptr;
        uint64_t (*resolve)(void* user, std::string_view name) noexcept = nullptr;
        vise_status_t (*invoke)(void* user, uint64_t hash, NativeCallContext& ctx) noexcept = nullptr;
    };

    void set_host_fallback(HostFallback fallback) noexcept { host_fallback_ = fallback; }

    vise_status_t register_native(uint64_t hash, NativeHandler handler, void* user = nullptr,
                                  std::string_view name = {});

    vise_status_t register_interface_method(InterfaceMethodKey key, NativeHandler handler,
                                            void* user = nullptr, uint64_t alias_hash = 0,
                                            std::string_view name = {});

    vise_status_t unregister_native(uint64_t hash);
    vise_status_t unregister_interface_method(InterfaceMethodKey key);

    bool contains(uint64_t hash) const noexcept;
    bool contains_interface(InterfaceMethodKey key) const noexcept;
    std::size_t count() const noexcept;

    vise_status_t invoke(uint64_t hash, NativeCallContext& ctx) const noexcept;
    vise_status_t invoke_interface(InterfaceMethodKey key, NativeCallContext& ctx) const noexcept;

    std::optional<uint64_t> find_hash_by_name(std::string_view name) const noexcept;
    std::optional<uint64_t> find_hash_by_joaat(uint32_t name_joaat) const noexcept;
    const NativeDescriptor* find(uint64_t hash) const noexcept;
    const NativeDescriptor* find_interface(InterfaceMethodKey key) const noexcept;

    void clear() noexcept;

    // PengVIn port: the hash -> name pairs of the registered natives, for the native
    // tracer's names (Windows takes them from its native map files, which PengVIn's
    // registry is filled without).
    template <class Fn>
    void for_each_named_native(Fn&& fn) const
    {
        for (const auto& slot : descriptors_) {
            if (slot && slot->hash != 0u && !slot->name.empty())
                fn(slot->hash, std::string_view(slot->name));
        }
    }

private:
    struct InterfaceKeyHash {
        std::size_t operator()(const InterfaceMethodKey& key) const noexcept
        {
            const uint64_t combined = (static_cast<uint64_t>(key.type_id) << 32u) |
                                      static_cast<uint64_t>(key.method_slot);
            return std::hash<uint64_t>{}(combined);
        }
    };

    void index_joaat_name(std::string_view name, uint64_t hash);
    void unindex_joaat_name(std::string_view name, uint64_t hash);
    void remove_entry(std::size_t slot_index);

    std::vector<std::optional<NativeDescriptor>> descriptors_;
    std::vector<std::size_t> free_slots_;
    std::unordered_map<uint64_t, std::size_t> hash_index_;
    std::unordered_map<InterfaceMethodKey, std::size_t, InterfaceKeyHash> interface_index_;
    std::map<std::string, uint64_t, std::less<>> name_index_;
    std::unordered_map<uint32_t, uint64_t> joaat_name_index_;
    std::size_t active_count_ = 0;
    HostFallback host_fallback_{};
};

struct NativeMapEntry {
    uint64_t hash = 0;
    std::string name;
    std::optional<uint32_t> rva;
    std::optional<uint32_t> interface_type_id;
    std::optional<uint32_t> method_slot;

    std::optional<InterfaceMethodKey> interface_key() const noexcept
    {
        if (interface_type_id.has_value() && method_slot.has_value())
            return InterfaceMethodKey{*interface_type_id, *method_slot};
        return std::nullopt;
    }
};

enum class NativeMapError {
    none,
    json_syntax,
    invalid_schema,
    missing_field,
    invalid_field,
    unknown_field,
    duplicate_entry,
};

struct NativeMapParseResult {
    NativeMapError error = NativeMapError::none;
    std::string schema;
    std::string build;
    std::string source;
    std::string notes;
    std::vector<NativeMapEntry> entries;
    std::string message;

    explicit operator bool() const noexcept { return error == NativeMapError::none; }
};

NativeMapParseResult parse_native_map_json(std::string_view json);

} // namespace vise::core
