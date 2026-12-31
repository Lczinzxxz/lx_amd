#pragma once

#include <cstddef>
#include <cstdint>
#include <string>
#include <unordered_map>
#include <utility>
#include <vector>

struct lua_State;

namespace vise::luau {

// Limits on what a script may hand to its next version across a hot reload.
inline constexpr std::size_t max_hot_state_bytes = 4u * 1024u * 1024u;
inline constexpr std::size_t max_hot_state_values = 262144u;
inline constexpr std::size_t max_hot_state_depth = 64u;

// A copy of a Luau value built from nil, booleans, numbers, strings, buffers and tables,
// that can be rebuilt in another VM. Tables keep any key type those values allow, shared
// tables and buffers stay shared and cycles stay cycles; metatables are not copied.
class HotState {
public:
    // Copies the value at `idx` of `vm`. Returns false with `error` naming the first value that
    // cannot be kept and where it is. Call inside a protected call: a full stack or failed
    // allocation raises a Luau error.
    bool capture(lua_State* vm, int idx, std::string& error);

    // Pushes a rebuilt copy onto `vm`. Raises a Luau error if `vm` cannot allocate it.
    void push(lua_State* vm) const;

    std::size_t bytes() const noexcept { return bytes_; }

private:
    enum class Kind : std::uint8_t { nil, boolean, number, string, buffer, table };

    struct Value {
        Kind kind = Kind::nil;
        bool boolean = false;
        double number = 0.0;
        std::uint32_t index = 0; // into strings_, buffers_ or tables_
    };

    struct Table {
        std::vector<std::pair<Value, Value>> entries;
    };

    bool copy(lua_State* vm, int idx, Value& out, std::size_t depth, std::string& path,
              std::string& error);
    bool add_bytes(std::size_t count, const std::string& path, std::string& error);
    void push_value(lua_State* vm, const Value& value, int all, int bufs) const;

    std::vector<Table> tables_;
    std::vector<std::string> strings_;
    std::vector<std::string> buffers_;
    std::unordered_map<const void*, std::uint32_t> seen_;         // tables
    std::unordered_map<const void*, std::uint32_t> seen_buffers_; // buffers
    Value root_;
    std::size_t bytes_ = 0;
    std::size_t values_ = 0;
};

} // namespace vise::luau
