#include "anim_runtime.hpp"

#include <cstdlib>
#include <cstring>
#include <mutex>
#include <new>
#include <utility>

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#else
// PengVIn port: vise-vfs is built into libvise, whose src/lib.rs exports this.
extern "C" const vise::luau::anim::VfsAnimCatalogV1* vise_vfs_get_anim_catalog_v1();
#endif

namespace vise::luau::anim {
namespace {

constexpr std::size_t kMaxJsonBytes = 1u << 20;
constexpr std::size_t kMaxStringBytes = 1024u;
constexpr std::size_t kMaxClips = 512u;
// Above any definition table that still fits in kMaxJsonBytes.
constexpr std::size_t kMaxSignals = 65536u;
constexpr std::size_t kMaxAssets = 1024u;
constexpr int kMaxDepth = 8;

struct Parser {
    std::string_view in;
    std::size_t i = 0;
    int depth = 0;

    [[nodiscard]] bool ok_bounds() const noexcept { return i <= in.size(); }

    void skip_ws() noexcept
    {
        while (i < in.size()) {
            const char ch = in[i];
            if (ch != ' ' && ch != '\t' && ch != '\n' && ch != '\r')
                break;
            ++i;
        }
    }

    [[nodiscard]] bool eat(char ch) noexcept
    {
        skip_ws();
        if (i >= in.size() || in[i] != ch)
            return false;
        ++i;
        return true;
    }

    [[nodiscard]] bool parse_hex4(uint32_t& out) noexcept
    {
        if (i + 4u > in.size())
            return false;
        uint32_t value = 0u;
        for (int n = 0; n < 4; ++n) {
            const unsigned char ch = static_cast<unsigned char>(in[i + static_cast<std::size_t>(n)]);
            uint32_t nib = 0u;
            if (ch >= '0' && ch <= '9')
                nib = static_cast<uint32_t>(ch - '0');
            else if (ch >= 'a' && ch <= 'f')
                nib = static_cast<uint32_t>(10 + (ch - 'a'));
            else if (ch >= 'A' && ch <= 'F')
                nib = static_cast<uint32_t>(10 + (ch - 'A'));
            else
                return false;
            value = (value << 4u) | nib;
        }
        i += 4u;
        out = value;
        return true;
    }

    [[nodiscard]] bool append_utf8(std::string& out, uint32_t cp)
    {
        try {
            if (cp <= 0x7Fu) {
                out.push_back(static_cast<char>(cp));
            } else if (cp <= 0x7FFu) {
                out.push_back(static_cast<char>(0xC0u | (cp >> 6u)));
                out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
            } else if (cp <= 0xFFFFu) {
                out.push_back(static_cast<char>(0xE0u | (cp >> 12u)));
                out.push_back(static_cast<char>(0x80u | ((cp >> 6u) & 0x3Fu)));
                out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
            } else {
                return false;
            }
        } catch (...) {
            return false;
        }
        return out.size() <= kMaxStringBytes;
    }

    [[nodiscard]] bool parse_string(std::string& out)
    {
        skip_ws();
        if (i >= in.size() || in[i] != '"')
            return false;
        ++i;
        out.clear();
        try {
            out.reserve(16u);
        } catch (...) {
            return false;
        }
        while (i < in.size()) {
            const unsigned char ch = static_cast<unsigned char>(in[i]);
            if (ch == '"') {
                ++i;
                return true;
            }
            if (ch < 0x20u)
                return false;
            if (ch == '\\') {
                ++i;
                if (i >= in.size())
                    return false;
                const char esc = in[i++];
                char decoded = 0;
                switch (esc) {
                case '"':
                case '\\':
                case '/':
                    decoded = esc;
                    break;
                case 'b':
                    decoded = '\b';
                    break;
                case 'f':
                    decoded = '\f';
                    break;
                case 'n':
                    decoded = '\n';
                    break;
                case 'r':
                    decoded = '\r';
                    break;
                case 't':
                    decoded = '\t';
                    break;
                case 'u': {
                    uint32_t cp = 0u;
                    if (!parse_hex4(cp))
                        return false;
                    if (cp >= 0xD800u && cp <= 0xDFFFu)
                        return false;
                    if (!append_utf8(out, cp))
                        return false;
                    continue;
                }
                default:
                    return false;
                }
                try {
                    out.push_back(decoded);
                } catch (...) {
                    return false;
                }
                if (out.size() > kMaxStringBytes)
                    return false;
                continue;
            }
            try {
                out.push_back(static_cast<char>(ch));
            } catch (...) {
                return false;
            }
            if (out.size() > kMaxStringBytes)
                return false;
            ++i;
        }
        return false;
    }

    [[nodiscard]] bool parse_number(double& out, bool& integral, uint64_t& as_u64)
    {
        skip_ws();
        if (i >= in.size())
            return false;
        const std::size_t start = i;
        if (in[i] == '-')
            ++i;
        if (i >= in.size() || in[i] < '0' || in[i] > '9')
            return false;
        if (in[i] == '0') {
            ++i;
        } else {
            while (i < in.size() && in[i] >= '0' && in[i] <= '9')
                ++i;
        }
        bool frac = false;
        if (i < in.size() && in[i] == '.') {
            frac = true;
            ++i;
            if (i >= in.size() || in[i] < '0' || in[i] > '9')
                return false;
            while (i < in.size() && in[i] >= '0' && in[i] <= '9')
                ++i;
        }
        if (i < in.size() && (in[i] == 'e' || in[i] == 'E')) {
            frac = true;
            ++i;
            if (i < in.size() && (in[i] == '+' || in[i] == '-'))
                ++i;
            if (i >= in.size() || in[i] < '0' || in[i] > '9')
                return false;
            while (i < in.size() && in[i] >= '0' && in[i] <= '9')
                ++i;
        }
        if (i - start > 64u)
            return false;
        const std::string_view token = in.substr(start, i - start);
        std::size_t pos = 0u;
        const bool neg = token[pos] == '-';
        if (neg)
            ++pos;
        double magnitude = 0.0;
        while (pos < token.size() && token[pos] >= '0' && token[pos] <= '9') {
            magnitude = magnitude * 10.0 + static_cast<double>(token[pos] - '0');
            ++pos;
        }
        if (pos < token.size() && token[pos] == '.') {
            ++pos;
            double scale = 0.1;
            while (pos < token.size() && token[pos] >= '0' && token[pos] <= '9') {
                magnitude += scale * static_cast<double>(token[pos] - '0');
                scale *= 0.1;
                ++pos;
            }
        }
        if (pos < token.size() && (token[pos] == 'e' || token[pos] == 'E')) {
            ++pos;
            bool exp_neg = false;
            if (pos < token.size() && (token[pos] == '+' || token[pos] == '-')) {
                exp_neg = token[pos] == '-';
                ++pos;
            }
            int exp = 0;
            if (pos >= token.size())
                return false;
            while (pos < token.size() && token[pos] >= '0' && token[pos] <= '9') {
                exp = exp * 10 + (token[pos] - '0');
                if (exp > 400)
                    return false;
                ++pos;
            }
            double scale = 1.0;
            for (int n = 0; n < exp; ++n)
                scale *= 10.0;
            magnitude = exp_neg ? magnitude / scale : magnitude * scale;
        }
        if (pos != token.size() || !std::isfinite(magnitude))
            return false;
        out = neg ? -magnitude : magnitude;
        integral = !frac;
        as_u64 = 0u;
        if (!frac && !neg) {
            uint64_t acc = 0u;
            for (std::size_t n = 0; n < token.size(); ++n) {
                const uint64_t digit = static_cast<uint64_t>(token[n] - '0');
                if (acc > ((std::numeric_limits<uint64_t>::max)() - digit) / 10u)
                    return false;
                acc = acc * 10u + digit;
            }
            as_u64 = acc;
        }
        return true;
    }

    [[nodiscard]] bool parse_bool(bool& out)
    {
        skip_ws();
        if (in.substr(i).starts_with("true")) {
            i += 4u;
            out = true;
            return true;
        }
        if (in.substr(i).starts_with("false")) {
            i += 5u;
            out = false;
            return true;
        }
        return false;
    }

    [[nodiscard]] bool skip_value();

    [[nodiscard]] bool parse_clip(AnimClipInfo& clip)
    {
        if (!eat('{'))
            return false;
        bool saw = false;
        while (true) {
            skip_ws();
            if (i < in.size() && in[i] == '}') {
                ++i;
                return true;
            }
            if (saw && !eat(','))
                return false;
            saw = true;
            std::string key;
            if (!parse_string(key))
                return false;
            if (!eat(':'))
                return false;
            if (key == "name") {
                if (!parse_string(clip.name))
                    return false;
            } else if (key == "hash32") {
                double number = 0.0;
                bool integral = false;
                uint64_t bits = 0u;
                if (!parse_number(number, integral, bits) || !integral || bits > 0xFFFFFFFFull)
                    return false;
                clip.hash32 = static_cast<uint32_t>(bits);
            } else if (key == "duration") {
                double number = 0.0;
                bool integral = false;
                uint64_t bits = 0u;
                if (!parse_number(number, integral, bits))
                    return false;
                clip.duration = number;
            } else if (!skip_value()) {
                return false;
            }
        }
    }

    [[nodiscard]] bool parse_u32_field(uint32_t& out)
    {
        double number = 0.0;
        bool integral = false;
        uint64_t bits = 0u;
        if (!parse_number(number, integral, bits) || !integral || number < 0.0 || bits > 0xFFFFFFFFull)
            return false;
        out = static_cast<uint32_t>(bits);
        return true;
    }

    [[nodiscard]] bool parse_signal(AnimGraphSignal& sig)
    {
        if (!eat('{'))
            return false;
        bool saw = false;
        while (true) {
            skip_ws();
            if (i < in.size() && in[i] == '}') {
                ++i;
                return sig.has_hash;
            }
            if (saw && !eat(','))
                return false;
            saw = true;
            std::string key;
            if (!parse_string(key) || !eat(':'))
                return false;
            if (key == "hash") {
                if (!parse_u32_field(sig.hash))
                    return false;
                sig.has_hash = true;
            } else if (key == "kind") {
                if (!parse_string(sig.kind))
                    return false;
                sig.has_kind = true;
            } else if (key == "name") {
                if (!parse_string(sig.name))
                    return false;
            } else if (!skip_value()) {
                return false;
            }
        }
    }

    [[nodiscard]] bool parse_asset(CustomAnimAsset& asset)
    {
        if (depth >= kMaxDepth)
            return false;
        ++depth;
        struct DepthGuard {
            int& depth;
            ~DepthGuard() { --depth; }
        } guard{depth};
        if (!eat('{'))
            return false;
        bool saw = false;
        while (true) {
            skip_ws();
            if (i < in.size() && in[i] == '}') {
                ++i;
                return true;
            }
            if (saw && !eat(','))
                return false;
            saw = true;
            std::string key;
            if (!parse_string(key) || !eat(':'))
                return false;
            if (key == "kind") {
                if (!parse_string(asset.kind))
                    return false;
            } else if (key == "name") {
                if (!parse_string(asset.name))
                    return false;
            } else if (key == "path") {
                if (!parse_string(asset.path))
                    return false;
            } else if (key == "hash32" || key == "str_index") {
                double number = 0.0;
                bool integral = false;
                uint64_t bits = 0u;
                if (!parse_number(number, integral, bits) || !integral || bits > 0xFFFFFFFFull)
                    return false;
                if (key == "hash32")
                    asset.hash32 = static_cast<uint32_t>(bits);
                else
                    asset.str_index = static_cast<uint32_t>(bits);
            } else if (key == "addon") {
                if (!parse_bool(asset.addon))
                    return false;
            } else if (key == "name_hash") {
                if (!parse_u32_field(asset.name_hash))
                    return false;
                asset.has_name_hash = true;
            } else if (key == "version") {
                if (!parse_u32_field(asset.version))
                    return false;
                asset.has_version = true;
            } else if (key == "state_count") {
                if (!parse_u32_field(asset.state_count))
                    return false;
                asset.has_state_count = true;
            } else if (key == "signal_count") {
                if (!parse_u32_field(asset.signal_count))
                    return false;
                asset.has_signal_count = true;
            } else if (key == "signals") {
                if (!eat('['))
                    return false;
                asset.signals.clear();
                asset.has_signals = true;
                bool any = false;
                while (true) {
                    skip_ws();
                    if (i < in.size() && in[i] == ']') {
                        ++i;
                        break;
                    }
                    if (any && !eat(','))
                        return false;
                    any = true;
                    if (asset.signals.size() >= kMaxSignals)
                        return false;
                    AnimGraphSignal sig;
                    if (!parse_signal(sig))
                        return false;
                    try {
                        asset.signals.push_back(std::move(sig));
                    } catch (...) {
                        return false;
                    }
                }
            } else if (key == "clips") {
                if (!eat('['))
                    return false;
                asset.clips.clear();
                bool any = false;
                while (true) {
                    skip_ws();
                    if (i < in.size() && in[i] == ']') {
                        ++i;
                        break;
                    }
                    if (any && !eat(','))
                        return false;
                    any = true;
                    if (asset.clips.size() >= kMaxClips)
                        return false;
                    AnimClipInfo clip;
                    if (!parse_clip(clip))
                        return false;
                    try {
                        asset.clips.push_back(std::move(clip));
                    } catch (...) {
                        return false;
                    }
                }
            } else if (!skip_value()) {
                return false;
            }
        }
    }
};

bool Parser::skip_value()
{
    if (depth >= kMaxDepth)
        return false;
    ++depth;
    struct DepthGuard {
        int& depth;
        ~DepthGuard() { --depth; }
    } guard{depth};
    skip_ws();
    if (i >= in.size())
        return false;
    const char ch = in[i];
    if (ch == '"') {
        std::string dump;
        return parse_string(dump);
    }
    if (ch == '{') {
        ++i;
        bool saw = false;
        while (true) {
            skip_ws();
            if (i < in.size() && in[i] == '}') {
                ++i;
                return true;
            }
            if (saw && !eat(','))
                return false;
            saw = true;
            std::string key;
            if (!parse_string(key) || !eat(':') || !skip_value())
                return false;
        }
    }
    if (ch == '[') {
        ++i;
        bool saw = false;
        while (true) {
            skip_ws();
            if (i < in.size() && in[i] == ']') {
                ++i;
                return true;
            }
            if (saw && !eat(','))
                return false;
            saw = true;
            if (!skip_value())
                return false;
        }
    }
    if (ch == 't') {
        bool value = false;
        return parse_bool(value);
    }
    if (ch == 'f') {
        bool value = false;
        return parse_bool(value);
    }
    if (ch == 'n' && in.substr(i).starts_with("null")) {
        i += 4u;
        return true;
    }
    if (ch == '-' || (ch >= '0' && ch <= '9')) {
        double number = 0.0;
        bool integral = false;
        uint64_t bits = 0u;
        return parse_number(number, integral, bits);
    }
    return false;
}

struct Catalog {
    std::mutex mutex;
    std::vector<CustomAnimAsset> events;
    std::vector<CustomAnimAsset> snapshot;
    uint64_t snapshot_generation = 0u;
    bool snapshot_ready = false;
};

Catalog& catalog()
{
    static Catalog state;
    return state;
}

[[nodiscard]] std::string asset_key(const CustomAnimAsset& asset)
{
    if (asset.hash32 != 0u)
        return asset.kind + ":h" + std::to_string(asset.hash32);
    return asset.kind + ":n" + asset.name;
}

void upsert(std::vector<CustomAnimAsset>& items, CustomAnimAsset asset)
{
    const std::string key = asset_key(asset);
    for (auto& item : items) {
        if (asset_key(item) == key) {
            item = std::move(asset);
            return;
        }
    }
    if (items.size() >= kMaxAssets)
        items.erase(items.begin());
    items.push_back(std::move(asset));
}

void refresh_snapshot(Catalog& state)
{
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    const HMODULE module = ::GetModuleHandleA("vise-vfs.asi");
    if (module == nullptr)
        return;
    const FARPROC raw_get = ::GetProcAddress(module, "vise_vfs_get_anim_catalog_v1");
#else
    // PengVIn: vise-vfs is built into libvise, this library.
    auto* raw_get = &vise_vfs_get_anim_catalog_v1;
#endif
    using GetCatalogFn = const VfsAnimCatalogV1*(VISE_CALL*)();
    GetCatalogFn get_catalog = nullptr;
    static_assert(sizeof(get_catalog) == sizeof(raw_get));
    if (raw_get != nullptr)
        std::memcpy(&get_catalog, &raw_get, sizeof(get_catalog));
    if (get_catalog == nullptr)
        return;
    const VfsAnimCatalogV1* abi = get_catalog();
    constexpr uint32_t kMinSize = static_cast<uint32_t>(offsetof(VfsAnimCatalogV1, copy_snapshot_json) +
                                                        sizeof(void*));
    if (abi == nullptr || abi->size < kMinSize || abi->abi_major != 1u || abi->generation == nullptr ||
        abi->copy_snapshot_json == nullptr) {
        return;
    }
    uint64_t generation = 0u;
    try {
        generation = abi->generation();
    } catch (...) {
        return;
    }
    if (state.snapshot_ready && generation == state.snapshot_generation)
        return;
    std::size_t need = 0u;
    try {
        need = abi->copy_snapshot_json(nullptr, 0u);
    } catch (...) {
        return;
    }
    if (need > kMaxJsonBytes)
        return;
    std::vector<char> buffer;
    try {
        buffer.resize(need + 1u);
    } catch (...) {
        return;
    }
    std::size_t wrote = 0u;
    try {
        wrote = abi->copy_snapshot_json(buffer.data(), buffer.size());
    } catch (...) {
        return;
    }
    if (wrote > buffer.size())
        return;
    if (wrote > 0u && buffer[wrote - 1u] == '\0')
        --wrote;
    std::vector<CustomAnimAsset> parsed;
    if (wrote == 0u) {
        state.snapshot.clear();
        state.snapshot_generation = generation;
        state.snapshot_ready = true;
        return;
    }
    if (!parse_custom_anim_array_json(std::string_view(buffer.data(), wrote), parsed))
        return;
    state.snapshot = std::move(parsed);
    state.snapshot_generation = generation;
    state.snapshot_ready = true;
}

[[nodiscard]] bool invoke_ok(vise::Host& host, uint64_t hash, vise::NativeCall& call) noexcept
{
    if (!host)
        return false;
    return host.invoke_native(hash, call) == VISE_OK;
}

} // namespace

bool parse_custom_anim_json(std::string_view json, CustomAnimAsset& out) noexcept
{
    if (json.size() > kMaxJsonBytes)
        return false;
    try {
        Parser parser{json, 0u, 0};
        CustomAnimAsset asset;
        if (!parser.parse_asset(asset))
            return false;
        parser.skip_ws();
        if (parser.i != parser.in.size())
            return false;
        out = std::move(asset);
        return true;
    } catch (...) {
        return false;
    }
}

bool parse_custom_anim_array_json(std::string_view json, std::vector<CustomAnimAsset>& out) noexcept
{
    if (json.size() > kMaxJsonBytes)
        return false;
    try {
        Parser parser{json, 0u, 0};
        if (!parser.eat('['))
            return false;
        std::vector<CustomAnimAsset> items;
        bool any = false;
        while (true) {
            parser.skip_ws();
            if (parser.i < parser.in.size() && parser.in[parser.i] == ']') {
                ++parser.i;
                break;
            }
            if (any && !parser.eat(','))
                return false;
            any = true;
            if (items.size() >= kMaxAssets)
                return false;
            CustomAnimAsset asset;
            if (!parser.parse_asset(asset))
                return false;
            items.push_back(std::move(asset));
        }
        parser.skip_ws();
        if (parser.i != parser.in.size())
            return false;
        out = std::move(items);
        return true;
    } catch (...) {
        return false;
    }
}

bool ingest_registered_payload(std::string_view json) noexcept
{
    CustomAnimAsset asset;
    if (!parse_custom_anim_json(json, asset))
        return false;
    try {
        auto& state = catalog();
        std::lock_guard<std::mutex> lock(state.mutex);
        upsert(state.events, std::move(asset));
        return true;
    } catch (...) {
        return false;
    }
}

void clear_custom_catalog() noexcept
{
    try {
        auto& state = catalog();
        std::lock_guard<std::mutex> lock(state.mutex);
        state.events.clear();
        state.snapshot.clear();
        state.snapshot_ready = false;
        state.snapshot_generation = 0u;
    } catch (...) {
    }
}

std::vector<CustomAnimAsset> list_custom_assets()
{
    auto& state = catalog();
    std::lock_guard<std::mutex> lock(state.mutex);
    refresh_snapshot(state);
    std::vector<CustomAnimAsset> merged = state.snapshot;
    for (const auto& item : state.events)
        upsert(merged, item);
    return merged;
}

namespace {

[[nodiscard]] bool ascii_iequals(std::string_view left, std::string_view right) noexcept
{
    if (left.size() != right.size())
        return false;
    for (std::size_t i = 0; i < left.size(); ++i) {
        unsigned char a = static_cast<unsigned char>(left[i]);
        unsigned char b = static_cast<unsigned char>(right[i]);
        if (a >= 'A' && a <= 'Z')
            a = static_cast<unsigned char>(a - 'A' + 'a');
        if (b >= 'A' && b <= 'Z')
            b = static_cast<unsigned char>(b - 'A' + 'a');
        if (a != b)
            return false;
    }
    return true;
}

} // namespace

std::vector<CustomAnimAsset> list_network_defs()
{
    std::vector<CustomAnimAsset> all = list_custom_assets();
    std::vector<CustomAnimAsset> defs;
    defs.reserve(all.size());
    for (auto& asset : all) {
        if (asset.kind == kNetworkDefKind)
            defs.push_back(std::move(asset));
    }
    return defs;
}

bool has_network_def(uint32_t hash, std::string_view name, bool match_name)
{
    try {
        const std::vector<CustomAnimAsset> defs = list_network_defs();
        for (const auto& asset : defs) {
            if (asset.hash32 == hash)
                return true;
            if (match_name && ascii_iequals(asset.name, name))
                return true;
        }
    } catch (...) {
        return false;
    }
    return false;
}

bool find_network_def(uint32_t hash, std::string_view name, bool match_name, CustomAnimAsset& out)
{
    try {
        const std::vector<CustomAnimAsset> defs = list_network_defs();
        for (const auto& asset : defs) {
            const bool hash_hit = asset.hash32 == hash || (asset.has_name_hash && asset.name_hash == hash);
            const bool name_hit = match_name && ascii_iequals(asset.name, name);
            if (!hash_hit && !name_hit)
                continue;
            CustomAnimAsset copy = asset;
            out = std::move(copy);
            return true;
        }
    } catch (...) {
        return false;
    }
    return false;
}

bool natives_ready(const vise::Host& host) noexcept
{
    return static_cast<bool>(host) && host.has_natives();
}

bool native_request_dict(vise::Host& host, uint32_t dict_hash) noexcept
{
    if (!natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_u32(dict_hash))
        return false;
    return invoke_ok(host, kRequestAnimDict, call);
}

bool native_has_dict_loaded(vise::Host& host, uint32_t dict_hash, bool& loaded) noexcept
{
    loaded = false;
    if (!natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_u32(dict_hash))
        return false;
    if (!invoke_ok(host, kHasAnimDictLoaded, call))
        return false;
    loaded = call.return_bool();
    return true;
}

bool native_remove_dict(vise::Host& host, uint32_t dict_hash) noexcept
{
    if (!natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_u32(dict_hash))
        return false;
    return invoke_ok(host, kRemoveAnimDict, call);
}

bool native_dict_exists(vise::Host& host, uint32_t dict_hash, bool& exists) noexcept
{
    exists = false;
    if (!natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_u32(dict_hash))
        return false;
    if (!invoke_ok(host, kDoesAnimDictExist, call))
        return false;
    exists = call.return_bool();
    return true;
}

bool native_play(vise::Host& host, vise::NativeHandle entity, const ScriptedAnimParams& params) noexcept
{
    if (!natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_handle(entity))
        return false;
    if (!call.push_u64(static_cast<uint64_t>(reinterpret_cast<std::uintptr_t>(&params))))
        return false;
    return invoke_ok(host, kPlayEntityScriptedAnim, call);
}

bool native_stop_task(vise::Host& host, vise::NativeHandle entity, uint32_t dict_hash, uint32_t clip_hash,
                      float blend_out) noexcept
{
    if (!natives_ready(host))
        return false;
    const float rate = sanitize_unit_float(blend_out, 4.0f, 0.1f, 32.0f);
    vise::NativeCall call;
    if (!call.push_handle(entity) || !call.push_u32(dict_hash) || !call.push_u32(clip_hash) ||
        !call.push_f32(rate)) {
        return false;
    }
    return invoke_ok(host, kStopAnimTask, call);
}

bool native_stop_playback(vise::Host& host, vise::NativeHandle entity, bool secondary) noexcept
{
    if (!natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_handle(entity) || !call.push_u64(0u) || !call.push_bool(secondary))
        return false;
    return invoke_ok(host, kStopAnimPlayback, call);
}

bool native_is_playing(vise::Host& host, vise::NativeHandle entity, uint32_t dict_hash, uint32_t clip_hash,
                       int32_t task_flag, bool& playing) noexcept
{
    playing = false;
    if (!natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_handle(entity) || !call.push_u32(dict_hash) || !call.push_u32(clip_hash) ||
        !call.push_i32(task_flag)) {
        return false;
    }
    if (!invoke_ok(host, kIsEntityPlayingAnim, call))
        return false;
    playing = call.return_bool();
    return true;
}

bool native_send_signal(vise::Host& host, vise::NativeHandle ped, uint32_t signal) noexcept
{
    if (!natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_handle(ped) || !call.push_u32(signal))
        return false;
    return invoke_ok(host, kSendSignalToPed, call);
}

bool native_trigger_blackboard_event(vise::Host& host, vise::NativeHandle ped, uint32_t event_hash) noexcept
{
    if (!natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_handle(ped) || !call.push_u32(event_hash))
        return false;
    return invoke_ok(host, kPedBlackboardTriggerEvent, call);
}

bool native_set_blackboard_bool(vise::Host& host, vise::NativeHandle ped, uint32_t key, bool value,
                                int32_t scope) noexcept
{
    if (!natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_handle(ped) || !call.push_u32(key) || !call.push_bool(value) || !call.push_i32(scope))
        return false;
    return invoke_ok(host, kSetPedBlackboardBool, call);
}

bool native_set_blackboard_float(vise::Host& host, vise::NativeHandle ped, uint32_t key, float value,
                                 int32_t scope) noexcept
{
    if (!natives_ready(host) || !std::isfinite(value))
        return false;
    vise::NativeCall call;
    if (!call.push_handle(ped) || !call.push_u32(key) || !call.push_f32(value) || !call.push_i32(scope))
        return false;
    return invoke_ok(host, kSetPedBlackboardFloat, call);
}

bool native_set_blackboard_int(vise::Host& host, vise::NativeHandle ped, uint32_t key, int32_t value,
                               int32_t scope) noexcept
{
    if (!natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_handle(ped) || !call.push_u32(key) || !call.push_i32(value) || !call.push_i32(scope))
        return false;
    return invoke_ok(host, kSetPedBlackboardInt, call);
}

bool native_set_blackboard_hash(vise::Host& host, vise::NativeHandle ped, uint32_t key, uint32_t value,
                                int32_t scope) noexcept
{
    if (!natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_handle(ped) || !call.push_u32(key) || !call.push_u32(value) || !call.push_i32(scope))
        return false;
    return invoke_ok(host, kSetPedBlackboardHash, call);
}

bool native_get_blackboard_bool(vise::Host& host, vise::NativeHandle ped, uint32_t key, bool& out) noexcept
{
    out = false;
    if (!natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_handle(ped) || !call.push_u32(key))
        return false;
    if (!invoke_ok(host, kGetPedBlackboardBool, call))
        return false;
    out = call.return_bool();
    return true;
}

bool native_get_blackboard_float(vise::Host& host, vise::NativeHandle ped, uint32_t key, float& out) noexcept
{
    out = 0.0f;
    if (!natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_handle(ped) || !call.push_u32(key))
        return false;
    if (!invoke_ok(host, kGetPedBlackboardFloat, call))
        return false;
    out = call.return_f32();
    return true;
}

bool native_get_blackboard_int(vise::Host& host, vise::NativeHandle ped, uint32_t key, int32_t& out) noexcept
{
    out = 0;
    if (!natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_handle(ped) || !call.push_u32(key))
        return false;
    if (!invoke_ok(host, kGetPedBlackboardInt, call))
        return false;
    out = call.return_i32();
    return true;
}

bool native_get_blackboard_hash(vise::Host& host, vise::NativeHandle ped, uint32_t key, uint32_t& out) noexcept
{
    out = 0u;
    if (!natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_handle(ped) || !call.push_u32(key))
        return false;
    if (!invoke_ok(host, kGetPedBlackboardHash, call))
        return false;
    out = call.return_u32();
    return true;
}

bool native_request_transition(vise::Host& host, vise::NativeHandle ped, uint32_t state, bool p3,
                               bool& accepted) noexcept
{
    accepted = false;
    if (!natives_ready(host))
        return false;
    vise::NativeCall call;
    if (!call.push_handle(ped) || !call.push_u32(state) || !call.push_bool(p3))
        return false;
    if (!invoke_ok(host, kRequestTaskInteractionStateTransition, call))
        return false;
    accepted = call.return_bool();
    return true;
}

bool track_owned_dict(AnimScriptResources& resources, uint32_t dict_hash) noexcept
{
    try {
        for (uint32_t owned : resources.owned_dicts) {
            if (owned == dict_hash)
                return true;
        }
        resources.owned_dicts.push_back(dict_hash);
        return true;
    } catch (...) {
        return false;
    }
}

bool untrack_owned_dict(AnimScriptResources& resources, uint32_t dict_hash) noexcept
{
    try {
        for (auto it = resources.owned_dicts.begin(); it != resources.owned_dicts.end(); ++it) {
            if (*it == dict_hash) {
                resources.owned_dicts.erase(it);
                break;
            }
        }
        return true;
    } catch (...) {
        return false;
    }
}

void cancel_pending_for_entity(AnimScriptResources& resources, vise::NativeHandle entity) noexcept
{
    try {
        std::erase_if(resources.pending, [&](const PendingAnimPlay& play) {
            return play.entity == entity;
        });
    } catch (...) {
        resources.pending.clear();
    }
}

void pump_pending_plays(vise::Host& host, AnimScriptResources& resources, double dt) noexcept
{
    if (resources.pending.empty())
        return;
    if (!natives_ready(host)) {
        resources.pending.clear();
        return;
    }
    const double step = (std::isfinite(dt) && dt > 0.0) ? dt : 0.0;
    try {
        std::size_t index = 0u;
        while (index < resources.pending.size()) {
            PendingAnimPlay& play = resources.pending[index];
            play.elapsed_sec += step;
            if (play.elapsed_sec >= play.timeout_sec) {
                resources.pending.erase(resources.pending.begin() +
                                        static_cast<std::ptrdiff_t>(index));
                continue;
            }
            bool loaded = false;
            if (!native_has_dict_loaded(host, play.dict_hash, loaded)) {
                resources.pending.erase(resources.pending.begin() +
                                        static_cast<std::ptrdiff_t>(index));
                continue;
            }
            if (!loaded) {
                ++index;
                continue;
            }
            const PendingAnimPlay ready = play;
            resources.pending.erase(resources.pending.begin() + static_cast<std::ptrdiff_t>(index));
            (void)native_play(host, ready.entity, ready.params);
        }
    } catch (...) {
        resources.pending.clear();
    }
}

void release_script_anims(vise::Host& host, AnimScriptResources& resources) noexcept
{
    resources.pending.clear();
    if (!natives_ready(host)) {
        resources.owned_dicts.clear();
        return;
    }
    for (uint32_t dict_hash : resources.owned_dicts)
        (void)native_remove_dict(host, dict_hash);
    resources.owned_dicts.clear();
}

} // namespace vise::luau::anim
