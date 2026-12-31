#pragma once

#include <condition_variable>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <map>
#include <mutex>
#include <optional>
#include <string>
#include <string_view>
#include <thread>
#include <variant>
#include <vector>

namespace vise::luau {

inline constexpr std::size_t max_storage_bytes = 64u * 1024u;
inline constexpr std::size_t max_menu_bridge_bytes = 32u * 1024u;
inline constexpr std::size_t max_storage_keys = 256u;
inline constexpr std::size_t max_storage_key_bytes = 128u;
inline constexpr std::size_t max_storage_stem_bytes = 64u;
inline constexpr std::size_t max_data_depth = 8u;
inline constexpr std::size_t max_data_nodes = 512u;
inline constexpr std::size_t max_storage_value_nodes = 1024u;
inline constexpr std::size_t max_data_string_bytes = 16u * 1024u;
inline constexpr std::size_t max_event_string_bytes = 4u * 1024u;

struct DataValue;
using DataArray = std::vector<DataValue>;
using DataObject = std::map<std::string, DataValue>;

struct DataValue {
    using Storage = std::variant<std::monostate, bool, double, std::string, DataArray, DataObject>;

    Storage value;

    DataValue() = default;
    DataValue(std::nullptr_t) : value(std::monostate{}) {}
    DataValue(bool v) : value(v) {}
    DataValue(double v) : value(v) {}
    DataValue(std::string v) : value(std::move(v)) {}
    DataValue(DataArray v) : value(std::move(v)) {}
    DataValue(DataObject v) : value(std::move(v)) {}

    bool is_null() const noexcept { return std::holds_alternative<std::monostate>(value); }
    bool is_bool() const noexcept { return std::holds_alternative<bool>(value); }
    bool is_number() const noexcept { return std::holds_alternative<double>(value); }
    bool is_string() const noexcept { return std::holds_alternative<std::string>(value); }
    bool is_array() const noexcept { return std::holds_alternative<DataArray>(value); }
    bool is_object() const noexcept { return std::holds_alternative<DataObject>(value); }

    bool operator==(const DataValue& other) const = default;
};

// Serializes a DataValue to compact UTF-8 JSON (strictly capped at max_bytes).
bool serialize_json(const DataValue& root, std::string& out,
                    std::size_t max_bytes = max_storage_bytes) noexcept;

// Parses UTF-8 JSON into a DataValue (enforces max_bytes, max_depth, and max_nodes).
bool parse_json(std::string_view json, DataValue& out,
                std::size_t max_bytes = max_storage_bytes,
                std::size_t max_depth = max_data_depth + 2u,
                std::size_t max_nodes = max_data_nodes * 2u) noexcept;

// Validates a script stem and computes <scripts_dir>/.data/<stem>.json with strict
// path-traversal, reserved-device-name, and symlink protection.
std::optional<std::filesystem::path> resolve_storage_path(
    const std::filesystem::path& scripts_dir, std::string_view script_stem) noexcept;

// Validates a storage key name (non-empty, bounded, no NUL bytes).
bool is_valid_storage_key(std::string_view key) noexcept;
// True when a string in `value` (a value or a table key, at any depth) holds a NUL byte. The
// storage file cannot hold those: its loader refuses \u0000, so they are never written.
bool contains_nul_string(const DataValue& value) noexcept;

// Resolves `%LOCALAPPDATA%\VISE` on Windows (or `<temp>/VISE` fallback / non-Windows),
// matching vise-menu's PluginMenuRegistry JSON bridge directory.
std::optional<std::filesystem::path> resolve_menu_bridge_dir() noexcept;
// Set the owning mod's data directory before starting the embedded runtime.
void set_menu_bridge_dir(std::filesystem::path directory);

// Atomically writes a validated JSON object (<= 32 KiB) to `<bridge_dir>/custom_menu.json`
// with strict symlink protection. Uses resolve_menu_bridge_dir() when bridge_dir_override is empty.
bool write_menu_bridge_json(std::string_view json_text,
                            const std::filesystem::path& bridge_dir_override = {}) noexcept;

// Reads `<bridge_dir>/custom_menu_cmd.json` (<= 32 KiB) with strict symlink protection.
// Returns std::nullopt when absent, empty, symlinked, or oversized.
std::optional<std::string> read_menu_bridge_cmd_json(
    const std::filesystem::path& bridge_dir_override = {}) noexcept;

// Sandboxed per-script KV store backed by an atomic JSON file when path is set,
// or kept purely in-memory when path is empty (queue-source mode).
class ScriptStorage {
public:
    ScriptStorage() = default;
    explicit ScriptStorage(std::filesystem::path file_path,
                           std::size_t max_bytes = max_storage_bytes);
    ~ScriptStorage();

    const std::filesystem::path& file_path() const noexcept { return file_path_; }
    bool disk_backed() const noexcept { return !file_path_.empty(); }
    std::size_t max_bytes() const noexcept { std::lock_guard lock(mutex_); return max_bytes_; }
    void set_max_bytes(std::size_t max_bytes) noexcept;

    // Wait for pending writes. A failed save remains pending for a later retry.
    bool flush() noexcept;

    // A candidate VM runs against a private in-memory copy. Publish only after
    // initialization succeeds, with at most one atomic file replacement.
    ScriptStorage stage() const;
    bool commit(ScriptStorage&& staged) noexcept;

    // Loads entries from file_path_ if present on disk. Returns true if missing or valid JSON;
    // returns false (and leaves store empty) if the existing file is corrupt, symlinked, or oversized.
    bool load() noexcept;

    std::optional<DataValue> get(std::string_view key) const noexcept;
    // Successful mutations are visible immediately and queued for disk persistence.
    bool set(std::string_view key, DataValue value) noexcept;
    bool remove(std::string_view key, bool missing_ok = false) noexcept;
    bool clear() noexcept;
    std::vector<std::string> keys() const;
    std::size_t size() const noexcept { std::lock_guard lock(mutex_); return entries_.size(); }

#ifdef VISE_STORAGE_TEST
    void pause_writer(bool paused);
    std::size_t replacement_count() const noexcept;
#endif

private:
    enum class SaveResult { failed, replaced, synced };

    ScriptStorage(DataObject entries, std::size_t limit, std::size_t bytes);
    SaveResult persist(const DataObject& snapshot, std::size_t limit) noexcept;
    void write_loop() noexcept;
    void ensure_writer();
    void mark_dirty() noexcept;
    bool drain(std::unique_lock<std::mutex>& lock) noexcept;

    mutable std::mutex mutex_;
    std::condition_variable changed_;
    std::thread writer_;
    std::uint64_t dirty_ = 0;
    std::uint64_t written_ = 0;
    bool failed_ = false;
    bool stopping_ = false;
#ifdef VISE_STORAGE_TEST
    bool paused_ = false;
    std::size_t replacements_ = 0;
#endif
    std::filesystem::path file_path_;
    std::size_t max_bytes_ = max_storage_bytes;
    DataObject entries_;
    // Braces, plus one comma per entry (including a virtual trailing comma).
    std::size_t bytes_ = 2;
};

} // namespace vise::luau
