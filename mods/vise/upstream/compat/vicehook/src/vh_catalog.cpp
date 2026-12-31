#include "vh_catalog.hpp"

#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
namespace vise::compat {
PartCatalog read_part_catalog(uint32_t) noexcept
{
    return {};
}

PartValueMap read_part_values(uint32_t) noexcept
{
    return {};
}

bool read_cached_catalog_json(uint32_t,
                              std::string_view,
                              const std::function<std::string(uint32_t)>&,
                              std::string& out_json,
                              std::string& out_error) noexcept
{
    out_json.clear();
    try {
        out_error = "catalog cache path unavailable";
    } catch (...) {
        out_error.clear();
    }
    return false;
}

std::string find_cached_thumb_png(uint32_t,
                                  std::string_view,
                                  std::string_view,
                                  int) noexcept
{
    return {};
}
} // namespace vise::compat
#else
#include <windows.h>
#include <vise_game.hpp>
#include <winrt/Windows.Data.Json.h>
#include <winrt/Windows.Foundation.Collections.h>

#include <charconv>
#include <cmath>
#include <filesystem>
#include <fstream>
#include <string>

namespace vise::compat {

namespace {

bool parse_hex_u32(std::string_view text, uint32_t& out) noexcept
{
    if (text.starts_with("0x") || text.starts_with("0X"))
        text.remove_prefix(2);
    if (text.empty() || text.size() > 8u)
        return false;
    uint32_t value = 0u;
    const auto end = text.data() + text.size();
    const auto res = std::from_chars(text.data(), end, value, 16);
    if (res.ec != std::errc{} || res.ptr != end)
        return false;
    out = value;
    return true;
}

std::filesystem::path local_appdata_root()
{
    wchar_t root[32768]{};
    const auto len = GetEnvironmentVariableW(L"LOCALAPPDATA", root, 32768u);
    if (!len || len >= 32768u)
        return {};
    return std::filesystem::path(root);
}

std::string wide_path_to_utf8(const std::filesystem::path& path)
{
    const std::wstring ws = path.wstring();
    if (ws.empty())
        return {};
    const int n = WideCharToMultiByte(CP_UTF8, 0, ws.data(), static_cast<int>(ws.size()),
                                      nullptr, 0, nullptr, nullptr);
    if (n <= 0)
        return {};
    std::string out(static_cast<size_t>(n), '\0');
    WideCharToMultiByte(CP_UTF8, 0, ws.data(), static_cast<int>(ws.size()), out.data(), n, nullptr, nullptr);
    return out;
}

struct ScopedWinRtApartment {
    bool initialized = false;
    ScopedWinRtApartment() noexcept
    {
        try {
            winrt::init_apartment();
            initialized = true;
        } catch (...) {
            // Thread may already have an incompatible COM apartment (STA/MTA); WinRT JSON still works.
            initialized = false;
        }
    }
    ~ScopedWinRtApartment() noexcept
    {
        if (initialized) {
            // The last apartment can unload Windows.Web.dll. Drop C++/WinRT's
            // cached JSON factories before their vtables become invalid.
            winrt::clear_factory_cache();
            winrt::uninit_apartment();
        }
    }
};

} // namespace

PartCatalog read_part_catalog(uint32_t build) noexcept
{
    // Read only an existing vicerpf export. Never launch a tool from a mod.
    using namespace winrt::Windows::Data::Json;
    try {
        const auto root = local_appdata_root();
        if (root.empty() || !build)
            return {};
        const auto path = root / L"ViceHook/cache/catalog" /
                          std::to_wstring(build) / L"part.json";
        std::ifstream input(path, std::ios::binary | std::ios::ate);
        const std::streamoff size = input.tellg();
        if (size <= 0 || size > 32 * 1024 * 1024)
            return {};
        std::string text(static_cast<size_t>(size), '\0');
        if (!input.seekg(0).read(text.data(), size))
            return {};

        ScopedWinRtApartment apartment;
        PartCatalog parts;
        for (const auto& row : JsonArray::Parse(winrt::to_hstring(text))) {
            const auto obj = row.GetObject();
            if (!obj.HasKey(L"key") || !obj.HasKey(L"models"))
                continue;
            uint32_t hash = 0u;
            if (!parse_hex_u32(winrt::to_string(obj.GetNamedString(L"key")), hash))
                continue;
            const auto models = obj.GetNamedValue(L"models");
            if (models.ValueType() != JsonValueType::Array)
                continue;
            std::vector<uint64_t> allowed;
            for (const auto& model : models.GetArray())
                allowed.push_back(vise::game::model_hash64(winrt::to_string(model.GetString())));
            parts.emplace(hash, std::move(allowed));
        }
        return parts;
    } catch (...) {
        return {};
    }
}

PartValueMap read_part_values(uint32_t build) noexcept
{
    using namespace winrt::Windows::Data::Json;
    try {
        const auto root = local_appdata_root();
        if (root.empty() || !build)
            return {};
        const auto path = root / L"ViceHook/cache/catalog" /
                          std::to_wstring(build) / L"part.json";
        std::ifstream input(path, std::ios::binary | std::ios::ate);
        const std::streamoff size = input.tellg();
        if (size <= 0 || size > 32 * 1024 * 1024)
            return {};
        std::string text(static_cast<size_t>(size), '\0');
        if (!input.seekg(0).read(text.data(), size))
            return {};

        ScopedWinRtApartment apartment;
        PartValueMap values;
        const auto parse_fields = [](const JsonObject& src, std::unordered_map<uint32_t, float>& dst) {
            for (const auto& kv : src) {
                const auto val = kv.Value();
                if (val.ValueType() != JsonValueType::Number)
                    continue;
                uint32_t field_hash = 0u;
                const std::string field_name = winrt::to_string(kv.Key());
                if (!parse_hex_u32(field_name, field_hash))
                    continue;
                const double num = val.GetNumber();
                if (std::isfinite(num))
                    dst[field_hash] = static_cast<float>(num);
            }
        };

        for (const auto& row : JsonArray::Parse(winrt::to_hstring(text))) {
            if (row.ValueType() != JsonValueType::Object)
                continue;
            const auto obj = row.GetObject();
            if (!obj.HasKey(L"key"))
                continue;
            uint32_t part_hash = 0u;
            if (!parse_hex_u32(winrt::to_string(obj.GetNamedString(L"key")), part_hash) || part_hash == 0u)
                continue;
            std::unordered_map<uint32_t, float> entry_fields;
            if (obj.HasKey(L"values") && obj.GetNamedValue(L"values").ValueType() == JsonValueType::Object)
                parse_fields(obj.GetNamedObject(L"values"), entry_fields);
            if (obj.HasKey(L"fields") && obj.GetNamedValue(L"fields").ValueType() == JsonValueType::Object)
                parse_fields(obj.GetNamedObject(L"fields"), entry_fields);
            // Also accept direct named or hex numeric properties on the row object itself.
            parse_fields(obj, entry_fields);
            if (!entry_fields.empty())
                values.emplace(part_hash, std::move(entry_fields));
        }
        return values;
    } catch (...) {
        return {};
    }
}

bool read_cached_catalog_json(uint32_t build,
                              std::string_view kind,
                              const std::function<std::string(uint32_t)>& resolve_label,
                              std::string& out_json,
                              std::string& out_error) noexcept
{
    using namespace winrt::Windows::Data::Json;
    out_json.clear();
    out_error.clear();
    try {
        const auto root = local_appdata_root();
        if (root.empty() || !build || kind.empty()) {
            out_error = "catalog cache path unavailable";
            return false;
        }
        std::wstring wide_kind(kind.begin(), kind.end());
        const auto path = root / L"ViceHook/cache/catalog" /
                          std::to_wstring(build) / (wide_kind + L".json");
        std::error_code ec;
        if (!std::filesystem::is_regular_file(path, ec) || ec) {
            out_error = "cached catalog file not found";
            return false;
        }
        std::ifstream input(path, std::ios::binary | std::ios::ate);
        const std::streamoff size = input.tellg();
        if (size <= 0 || size > 32 * 1024 * 1024) {
            out_error = "cached catalog file is empty or too large";
            return false;
        }
        std::string text(static_cast<size_t>(size), '\0');
        if (!input.seekg(0).read(text.data(), size)) {
            out_error = "could not read cached catalog file";
            return false;
        }

        ScopedWinRtApartment apartment;
        JsonArray arr = JsonArray::Parse(winrt::to_hstring(text));
        bool modified = false;
        if (resolve_label) {
            for (const auto& item : arr) {
                if (item.ValueType() != JsonValueType::Object)
                    continue;
                const auto obj = item.GetObject();
                std::string cur_name;
                if (obj.HasKey(L"name") && obj.GetNamedValue(L"name").ValueType() == JsonValueType::String)
                    cur_name = winrt::to_string(obj.GetNamedString(L"name"));
                if (!cur_name.empty())
                    continue;
                if (!obj.HasKey(L"label") || obj.GetNamedValue(L"label").ValueType() != JsonValueType::String)
                    continue;
                uint32_t label_hash = 0u;
                if (!parse_hex_u32(winrt::to_string(obj.GetNamedString(L"label")), label_hash) || label_hash == 0u)
                    continue;
                const std::string resolved = resolve_label(label_hash);
                if (!resolved.empty()) {
                    obj.SetNamedValue(L"name", JsonValue::CreateStringValue(winrt::to_hstring(resolved)));
                    modified = true;
                }
            }
        }
        out_json = modified ? winrt::to_string(arr.Stringify()) : std::move(text);
        return true;
    } catch (...) {
        out_error = "cached catalog JSON is invalid";
        return false;
    }
}

std::string find_cached_thumb_png(uint32_t build,
                                  std::string_view kind,
                                  std::string_view key,
                                  int size) noexcept
{
    try {
        const auto root = local_appdata_root();
        if (root.empty() || kind.empty() || key.empty() || size < 16 || size > 1024)
            return {};
        const auto base = root / L"ViceHook/cache/thumbs";
        const std::wstring wkind(kind.begin(), kind.end());
        const std::wstring wkey(key.begin(), key.end());
        const std::wstring wsize = std::to_wstring(size);
        const std::filesystem::path candidates[] = {
            base / wkind / (wkey + L"_" + wsize + L".png"),
            base / wkind / (wkey + L".png"),
            build ? (base / std::to_wstring(build) / wkind / (wkey + L"_" + wsize + L".png")) : std::filesystem::path{},
            build ? (base / std::to_wstring(build) / wkind / (wkey + L".png")) : std::filesystem::path{},
        };
        std::error_code ec;
        for (const auto& candidate : candidates) {
            if (candidate.empty())
                continue;
            if (std::filesystem::is_regular_file(candidate, ec) && !ec)
                return wide_path_to_utf8(candidate);
            ec.clear();
        }
        return {};
    } catch (...) {
        return {};
    }
}

} // namespace vise::compat
#endif
