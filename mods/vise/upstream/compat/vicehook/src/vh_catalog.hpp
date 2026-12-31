#pragma once

#include <cstdint>
#include <functional>
#include <future>
#include <string>
#include <string_view>
#include <unordered_map>
#include <vector>

namespace vise::compat {

// An absent key means unknown. An explicit empty model list means universal.
using PartCatalog = std::unordered_map<uint32_t, std::vector<uint64_t>>;
PartCatalog read_part_catalog(uint32_t build) noexcept;

// Wheel-step and adjustable part float values keyed by part hash -> (field hash -> value).
using PartValueMap = std::unordered_map<uint32_t, std::unordered_map<uint32_t, float>>;
PartValueMap read_part_values(uint32_t build) noexcept;

// Reads a cached vicerpf catalog JSON array from %LOCALAPPDATA%\ViceHook\cache\catalog\<build>\<kind>.json.
// If resolve_label is provided, fills empty "name" strings from "label" hex hashes on demand.
bool read_cached_catalog_json(uint32_t build,
                              std::string_view kind,
                              const std::function<std::string(uint32_t)>& resolve_label,
                              std::string& out_json,
                              std::string& out_error) noexcept;

// Looks for an already-generated cached thumbnail PNG under %LOCALAPPDATA%\ViceHook\cache\thumbs\.
// Returns a UTF-8 path if found, or an empty string if absent. Never invokes external tools.
std::string find_cached_thumb_png(uint32_t build,
                                  std::string_view kind,
                                  std::string_view key,
                                  int size) noexcept;

} // namespace vise::compat
