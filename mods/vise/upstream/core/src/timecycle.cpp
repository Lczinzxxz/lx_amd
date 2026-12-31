#include <vise/timecycle.hpp>
#include <vise/game_call.hpp>

#include <vise/mod_package.hpp>

#include <algorithm>
#include <array>
#include <cerrno>
#include <charconv>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <limits>
#include <set>
#include <string>
#include <system_error>
#include <thread>
#include <utility>

#ifdef _WIN32
#  ifndef WIN32_LEAN_AND_MEAN
#    define WIN32_LEAN_AND_MEAN
#  endif
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <windows.h>
#endif
#if defined(PENGVIN_NATIVE)
extern "C" {
bool pengvin_vise_memory_readable(std::uintptr_t at, std::size_t size) noexcept;
bool pengvin_vise_memory_writable(std::uintptr_t at, std::size_t size) noexcept;
bool pengvin_vise_memory_executable(std::uintptr_t at, std::size_t size) noexcept;
bool pengvin_vise_title_code(const void* site, uint8_t* out, size_t len) noexcept;
bool pengvin_vise_install_detour(void* site, const uint8_t* expected, size_t expected_len, void* detour,
                                 void** out_trampoline) noexcept;
bool pengvin_vise_remove_detour(void* site) noexcept;
const char* pengvin_vise_last_detour_refusal() noexcept;
}
#endif

namespace vise::core {
namespace {

constexpr uintptr_t kMinValidPtr = 0x10000u;
#ifdef _WIN32
constexpr uintptr_t kMaxUserAddr = 0x00007FFFFFFEFFFFull;
#endif
constexpr float kMinFrameDt = 0.0f;
constexpr float kMaxFrameDt = 0.25f;
constexpr std::size_t kMaxJsonValues = 4096u;
constexpr std::size_t kMaxTimecycleFilesPerPackage = 32u;

// ---------------------------------------------------------------------------
// Binary-verified VI 1.0.2.1 well-known atmosphere/visual variable table
// (every hash, index, default value, and blend type verified from
// game_scarlett_master.exe .rdata tcVarInfo[1407] @ RVA 0x065D9A20).
// ---------------------------------------------------------------------------
constexpr std::array<TimeCycleKnownVar, 44> kKnownVars = {{
    // Directional light / Sun / Moon
    {"sun_col_r",           "light_dir_col_r",                                   0xEB32E536u,    0u,    0.890f, 3u},
    {"sun_col_g",           "light_dir_col_g",                                   0x53D5B682u,    1u,    0.675f, 3u},
    {"sun_col_b",           "light_dir_col_b",                                   0x0E172B06u,    2u,    0.392f, 3u},
    {"light_dir_mult",      "light_dir_mult",                                    0x87B26548u,    3u,   14.750f, 3u},
    {"sun_intensity",       "light_dir_sun_mult",                                0x83C772E2u,    4u,    1.000f, 3u},
    {"moon_intensity",      "light_dir_moon_mult",                               0x08193ED8u,    5u,    1.000f, 3u},

    // Ambient & Sky Scattering
    {"ambient_sky",         "ambient_sky_intensity",                             0x33C35214u,  204u,    1.000f, 2u},
    {"sun_illuminance",     "sky_scattering_sun_illuminance",                    0xA9C33D4Fu,  427u, 100000.0f, 2u},
    {"sun_scatter_mult",    "sky_scattering_sun_intensity_multiplier",           0xF00B26BBu,  428u,    1.000f, 2u},
    {"moon_illuminance",    "sky_scattering_moon_illuminance",                   0xEE616637u,  429u,    1.000f, 2u},
    {"sun_scatter_r",       "sky_scattering_sun_col_r",                          0x7ABB393Du,  433u,    1.000f, 2u},
    {"sun_scatter_g",       "sky_scattering_sun_col_g",                          0x0E1BE000u,  434u,    1.000f, 2u},
    {"sun_scatter_b",       "sky_scattering_sun_col_b",                          0xA9439651u,  435u,    1.000f, 2u},
    {"sky_scatter_r",       "sky_scattering_sky_col_r",                          0xE5187337u,  436u,    1.000f, 2u},
    {"sky_scatter_g",       "sky_scattering_sky_col_g",                          0xA6977632u,  437u,    1.000f, 2u},
    {"sky_scatter_b",       "sky_scattering_sky_col_b",                          0xCA05BD0Eu,  438u,    1.000f, 2u},
    {"sun_disc_size",       "sky_sun_disc_size",                                 0xCC8171FCu,  459u,    2.500f, 2u},

    // Fog, Haze & Local Atmosphere
    {"fog_density",         "local_atmosphere_fog_density",                      0x1FB58908u,  486u,    0.000f, 2u},
    {"fog_height",          "local_atmosphere_fog_height",                       0x6BBDA9C6u,  487u,    0.000f, 2u},
    {"fog_falloff",         "local_atmosphere_fog_falloff",                      0x367C09A2u,  488u,   50.000f, 2u},
    {"fog_density_layer_1", "local_atmosphere_fog_density_layer_1",              0x55CD3591u,  489u,    0.000f, 2u},
    {"fog_volume_mult",     "local_atmosphere_fog_volume_global_density_mult",   0xCBDCD988u,  499u,    1.000f, 2u},
    {"sky_col_r",           "local_atmosphere_sky_col_r",                        0x8C2A20CCu,  579u,    1.000f, 3u},
    {"sky_col_g",           "local_atmosphere_sky_col_g",                        0x9BE44044u,  580u,    1.000f, 3u},
    {"sky_col_b",           "local_atmosphere_sky_col_b",                        0xE4475109u,  581u,    1.000f, 3u},
    {"sky_intensity",       "local_atmosphere_sky_intensity",                    0x101842DDu,  582u,    1.000f, 2u},
    {"haze",                "local_atmosphere_haze_intensity",                   0x49344759u,  609u,    1.000f, 2u},
    {"fog_shadow",          "local_atmosphere_fog_shadow_intensity",             0xCB6558B5u,  612u,    1.000f, 2u},
    {"light_pollution",     "local_atmosphere_light_pollution_intensity",        0x810C9AF5u,  616u,    0.000f, 2u},
    {"light_pollution_r",   "local_atmosphere_light_pollution_color_r",          0x243C8A0Cu,  617u,    1.000f, 2u},
    {"light_pollution_g",   "local_atmosphere_light_pollution_color_g",          0xF81431D8u,  618u,    1.000f, 2u},
    {"light_pollution_b",   "local_atmosphere_light_pollution_color_b",          0xB57BAC98u,  619u,    1.000f, 2u},

    // Bloom, PostFX, Vignette, Exposure, Chromatic Aberration & Color Grading
    {"bloom",               "postfx_intensity_bloom",                            0x5023E4B8u,  648u,    2.880f, 2u},
    {"desaturation",        "postfx_desaturation",                               0x66C4FCF2u,  654u,    0.700f, 2u},
    {"film_grain",          "postfx_noise",                                      0xAA4D2860u,  655u,    0.000f, 2u},
    {"vignette",            "postfx_vignette_intensity",                         0xC51C8494u,  741u,    1.000f, 2u},
    {"exposure",            "postfx_exposure",                                   0xE23A8279u,  794u,    0.000f, 2u},
    {"exposure_tweak",      "postfx_exposure_tweak",                             0x34A0C760u,  795u,    0.000f, 2u},
    {"chromatic_aberration","chrom_aberration_coeff",                            0xB0709481u,  822u,    0.000f, 2u},
    {"contrast",            "postfx_contrast_amount",                            0xAD957EFFu,  876u,    1.000f, 2u},

    // Wind, Color Temperature & Wetness
    {"wind_speed_mult",     "wind_speed_mult",                                   0x8DA65FA3u, 1105u,    1.000f, 2u},
    {"color_temp",          "color_temperature_target",                          0x9130F059u, 1137u,    0.000f, 2u},
    {"color_tint",          "color_temperature_tint",                            0x9C27E2F7u, 1139u,    0.000f, 2u},
    {"wetness_max",         "maximum_wetness",                                   0x6BE7BF59u, 1168u,    1.000f, 5u},
}};

// Compile-time verification that timecycle_joaat matches binary-extracted hashes.
static_assert(timecycle_joaat("light_dir_col_r") == 0xEB32E536u);
static_assert(timecycle_joaat("local_atmosphere_fog_density") == 0x1FB58908u);
static_assert(timecycle_joaat("local_atmosphere_sky_col_r") == 0x8C2A20CCu);
static_assert(timecycle_joaat("postfx_intensity_bloom") == 0x5023E4B8u);
static_assert(timecycle_joaat("postfx_vignette_intensity") == 0xC51C8494u);
static_assert(timecycle_joaat("postfx_exposure") == 0xE23A8279u);
static_assert(timecycle_joaat("wind_speed_mult") == 0x8DA65FA3u);
static_assert(timecycle_joaat("maximum_wetness") == 0x6BE7BF59u);

// ---------------------------------------------------------------------------
// Utility & strict string / numeric helpers
// ---------------------------------------------------------------------------

void set_error(std::string* out_error, std::string_view message)
{
    if (out_error != nullptr)
        out_error->assign(message);
}

void copy_cstr_truncated(char* dst, std::size_t cap, std::string_view src) noexcept
{
    if (dst == nullptr || cap == 0u)
        return;
    const std::size_t n = (std::min)(cap - 1u, src.size());
    if (n > 0u)
        std::memcpy(dst, src.data(), n);
    dst[n] = '\0';
}

inline char ascii_lower_char(char ch) noexcept
{
    return (ch >= 'A' && ch <= 'Z') ? static_cast<char>(ch + 32) : ch;
}

inline bool iequals_ascii(std::string_view a, std::string_view b) noexcept
{
    if (a.size() != b.size())
        return false;
    for (std::size_t i = 0u; i < a.size(); ++i) {
        if (ascii_lower_char(a[i]) != ascii_lower_char(b[i]))
            return false;
    }
    return true;
}

inline bool ends_with_ci(std::string_view text, std::string_view suffix) noexcept
{
    return text.size() >= suffix.size() &&
           iequals_ascii(text.substr(text.size() - suffix.size()), suffix);
}

inline int hex_nibble(char ch) noexcept
{
    if (ch >= '0' && ch <= '9')
        return ch - '0';
    if (ch >= 'a' && ch <= 'f')
        return ch - 'a' + 10;
    if (ch >= 'A' && ch <= 'F')
        return ch - 'A' + 10;
    return -1;
}

bool parse_hex_u32(std::string_view text, uint32_t& out) noexcept
{
    if (text.size() < 3u || text[0] != '0' || (text[1] != 'x' && text[1] != 'X'))
        return false;
    const std::string_view digits = text.substr(2u);
    if (digits.empty() || digits.size() > 8u)
        return false;
    uint32_t val = 0u;
    for (const char ch : digits) {
        const int nib = hex_nibble(ch);
        if (nib < 0)
            return false;
        val = (val << 4u) | static_cast<uint32_t>(nib);
    }
    out = val;
    return true;
}

bool valid_utf8_strict(std::string_view text) noexcept
{
    std::size_t i = 0u;
    while (i < text.size()) {
        const auto lead = static_cast<unsigned char>(text[i]);
        if (lead < 0x80u) {
            ++i;
            continue;
        }
        std::size_t cont = 0u;
        uint32_t cp = 0u;
        uint32_t min_cp = 0u;
        if ((lead & 0xE0u) == 0xC0u) {
            cont = 1u;
            cp = lead & 0x1Fu;
            min_cp = 0x80u;
        } else if ((lead & 0xF0u) == 0xE0u) {
            cont = 2u;
            cp = lead & 0x0Fu;
            min_cp = 0x800u;
        } else if ((lead & 0xF8u) == 0xF0u) {
            cont = 3u;
            cp = lead & 0x07u;
            min_cp = 0x10000u;
        } else {
            return false;
        }
        if (i + cont >= text.size())
            return false;
        for (std::size_t k = 1u; k <= cont; ++k) {
            const auto b = static_cast<unsigned char>(text[i + k]);
            if ((b & 0xC0u) != 0x80u)
                return false;
            cp = (cp << 6u) | (b & 0x3Fu);
        }
        if (cp < min_cp || cp > 0x10FFFFu || (cp >= 0xD800u && cp <= 0xDFFFu))
            return false;
        i += cont + 1u;
    }
    return true;
}

bool valid_layer_id(std::string_view id) noexcept
{
    if (id.empty() || id.size() >= VISE_TIMECYCLE_ID_MAX)
        return false;
    for (const char ch : id) {
        const auto c = static_cast<unsigned char>(ch);
        const bool ok = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') ||
                        (c >= '0' && c <= '9') || c == '_' || c == '-' ||
                        c == ':' || c == '.';
        if (!ok)
            return false;
    }
    return true;
}

bool valid_cstr_layer_id(const char* id, std::string_view& out) noexcept
{
    out = {};
    if (id == nullptr)
        return false;
    std::size_t len = 0u;
    while (len < VISE_TIMECYCLE_ID_MAX && id[len] != '\0')
        ++len;
    if (len == 0u || len >= VISE_TIMECYCLE_ID_MAX)
        return false;
    const std::string_view sv(id, len);
    if (!valid_layer_id(sv))
        return false;
    out = sv;
    return true;
}

bool valid_blend_mode(uint32_t mode) noexcept
{
    return mode <= VISE_TC_BLEND_MAX;
}

std::string make_indexed_layer_id(std::string_view base, std::size_t index, std::size_t total)
{
    if (total <= 1u)
        return std::string(base.substr(0u, VISE_TIMECYCLE_ID_MAX - 1u));
    const std::string suffix = ":" + std::to_string(index);
    const std::size_t max_base =
        (VISE_TIMECYCLE_ID_MAX - 1u > suffix.size()) ? (VISE_TIMECYCLE_ID_MAX - 1u - suffix.size()) : 0u;
    return std::string(base.substr(0u, max_base)) + suffix;
}

template <typename T>
inline T load_pod(const uint8_t* src) noexcept
{
    T value{};
    std::memcpy(&value, src, sizeof(value));
    return value;
}

// ---------------------------------------------------------------------------
// Fault-guarded memory access (Windows VirtualQuery + SEH, POSIX guarded)
// ---------------------------------------------------------------------------

struct GuardedMemcpyArgs {
    void*       dst = nullptr;
    const void* src = nullptr;
    std::size_t size = 0u;
};

void guarded_memcpy_thunk(void* user)
{
    auto& args = *static_cast<GuardedMemcpyArgs*>(user);
    std::memcpy(args.dst, args.src, args.size);
}

struct CustomReadArgs {
    TimeCycleReadBytesFn fn = nullptr;
    uintptr_t            addr = 0u;
    void*                dst = nullptr;
    std::size_t          size = 0u;
    void*                user = nullptr;
    bool                 ok = false;
};

void custom_read_thunk(void* user)
{
    auto& args = *static_cast<CustomReadArgs*>(user);
    args.ok = args.fn(args.addr, args.dst, args.size, args.user);
}

struct CustomWriteArgs {
    TimeCycleWriteBytesFn fn = nullptr;
    uintptr_t             addr = 0u;
    const void*           src = nullptr;
    std::size_t           size = 0u;
    void*                 user = nullptr;
    bool                  ok = false;
};

void custom_write_thunk(void* user)
{
    auto& args = *static_cast<CustomWriteArgs*>(user);
    args.ok = args.fn(args.addr, args.src, args.size, args.user);
}

struct PushModCallArgs {
    TimeCyclePushModFn fn = nullptr;
    uintptr_t          mod_ptr = 0u;
    float              strength = 0.0f;
    int32_t            priority = -1;
    void*              user = nullptr;
};

void push_mod_call_thunk(void* user)
{
    auto& args = *static_cast<PushModCallArgs*>(user);
    args.fn(args.mod_ptr, args.strength, args.priority, args.user);
}

#ifdef _WIN32
bool range_has_protection(uintptr_t addr, std::size_t size, DWORD required_mask) noexcept
{
    if (addr < kMinValidPtr || addr > kMaxUserAddr || size == 0u ||
        addr > (std::numeric_limits<uintptr_t>::max)() - size ||
        (addr + size) > (kMaxUserAddr + 1u)) {
        return false;
    }
    uintptr_t cursor = addr;
    const uintptr_t end = addr + size;
    while (cursor < end) {
        MEMORY_BASIC_INFORMATION mbi{};
        if (!::VirtualQuery(reinterpret_cast<const void*>(cursor), &mbi, sizeof(mbi)))
            return false;
        if (mbi.State != MEM_COMMIT ||
            (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u ||
            (mbi.Protect & required_mask) == 0u) {
            return false;
        }
        const uintptr_t region_end =
            reinterpret_cast<uintptr_t>(mbi.BaseAddress) + mbi.RegionSize;
        if (region_end <= cursor)
            return false;
        cursor = region_end;
    }
    return true;
}
#endif

#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
bool verify_prologue_at(uintptr_t addr, std::span<const uint8_t> expected) noexcept
{
    if (expected.empty())
        return false;
    std::array<uint8_t, kTimeCyclePrologueBytes> buf{};
    if (expected.size() > buf.size())
        return false;
#ifdef _WIN32
    constexpr DWORD kExecReadMask =
        PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
    if (!range_has_protection(addr, expected.size(), kExecReadMask))
        return false;
    GuardedMemcpyArgs args{buf.data(), reinterpret_cast<const void*>(addr), expected.size()};
    const FaultReport report = invoke_guarded(guarded_memcpy_thunk, &args);
    if (report.faulted)
        return false;
#else
    if (!pengvin_vise_title_code(reinterpret_cast<const void*>(addr), buf.data(), expected.size()))
        return false;
#endif
    return std::memcmp(buf.data(), expected.data(), expected.size()) == 0;
}

void live_push_active_modifier_cb(uintptr_t mod_ptr,
                                  float strength,
                                  int32_t priority,
                                  void* user)
{
    using PushFn = void (VISE_GAME_CALL *)(void*, float, int32_t);
    auto* const fn = reinterpret_cast<PushFn>(reinterpret_cast<uintptr_t>(user));
    if (fn != nullptr && mod_ptr >= kMinValidPtr)
        fn(reinterpret_cast<void*>(mod_ptr), strength, priority);
}

void live_apply_original_thunk(void* user)
{
    using ApplyFn = void (VISE_GAME_CALL *)();
    auto* const fn = reinterpret_cast<ApplyFn>(user);
    if (fn != nullptr)
        fn();
}

#if VISE_NEAR_HOOK_WIN64
void timecycle_apply_detour(void* /*rcx*/, TimeCycleManager* mgr) noexcept
{
    if (mgr != nullptr)
        mgr->on_live_apply_queued();
}
#else
std::atomic<TimeCycleManager*> g_active_timecycle_manager{nullptr};
void VISE_GAME_CALL timecycle_apply_detour_pengvin() noexcept
{
    if (auto* mgr = g_active_timecycle_manager.load(std::memory_order_acquire))
        mgr->on_live_apply_queued();
}
#endif
#endif

struct InFlightScope {
    std::atomic<uint32_t>& counter;
    explicit InFlightScope(std::atomic<uint32_t>& c) noexcept : counter(c)
    {
        counter.fetch_add(1u, std::memory_order_acq_rel);
    }
    ~InFlightScope() noexcept
    {
        counter.fetch_sub(1u, std::memory_order_acq_rel);
    }
    InFlightScope(const InFlightScope&) = delete;
    InFlightScope& operator=(const InFlightScope&) = delete;
};

// ---------------------------------------------------------------------------
// Strict JSON parser for *.timecycle.json & package manifest timecycle array
// ---------------------------------------------------------------------------

struct StrictJsonValue {
    enum class Type { null_val, boolean, number, string, array, object };

    Type type = Type::null_val;
    bool boolean = false;
    std::string text;
    std::vector<StrictJsonValue> array;
    std::vector<std::pair<std::string, StrictJsonValue>> object;
};

void append_utf8_cp(std::string& out, uint32_t cp)
{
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
        out.push_back(static_cast<char>(0xF0u | (cp >> 18u)));
        out.push_back(static_cast<char>(0x80u | ((cp >> 12u) & 0x3Fu)));
        out.push_back(static_cast<char>(0x80u | ((cp >> 6u) & 0x3Fu)));
        out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
    }
}

class StrictJsonParser {
public:
    explicit StrictJsonParser(std::string_view input, std::size_t max_depth) noexcept
        : input_(input), max_depth_(max_depth)
    {
    }

    bool parse(StrictJsonValue& out, std::string& error)
    {
        if (input_.size() > kTimeCycleMaxJsonBytes) {
            error = "JSON exceeds 64 KiB cap";
            return false;
        }
        if (input_.size() >= 3u &&
            static_cast<unsigned char>(input_[0]) == 0xEFu &&
            static_cast<unsigned char>(input_[1]) == 0xBBu &&
            static_cast<unsigned char>(input_[2]) == 0xBFu) {
            error = "UTF-8 BOM is not permitted";
            return false;
        }
        if (input_.find('\0') != std::string_view::npos) {
            error = "raw NUL byte in JSON";
            return false;
        }
        if (!valid_utf8_strict(input_)) {
            error = "invalid UTF-8 encoding";
            return false;
        }
        skip_ws();
        if (!parse_value(out, 0u)) {
            error = error_;
            return false;
        }
        skip_ws();
        if (pos_ != input_.size()) {
            error = "unexpected trailing content at offset " + std::to_string(pos_);
            return false;
        }
        return true;
    }

private:
    bool fail(std::string msg)
    {
        if (error_.empty())
            error_ = "offset " + std::to_string(pos_) + ": " + std::move(msg);
        return false;
    }

    void skip_ws() noexcept
    {
        while (pos_ < input_.size()) {
            const char ch = input_[pos_];
            if (ch != ' ' && ch != '\t' && ch != '\n' && ch != '\r')
                break;
            ++pos_;
        }
    }

    bool consume(char expected)
    {
        if (pos_ >= input_.size() || input_[pos_] != expected)
            return fail(std::string("expected '") + expected + "'");
        ++pos_;
        return true;
    }

    bool parse_value(StrictJsonValue& out, std::size_t depth)
    {
        if (depth > max_depth_)
            return fail("JSON nesting depth exceeds limit");
        if (++values_ > kMaxJsonValues)
            return fail("JSON value count exceeds limit");
        if (pos_ >= input_.size())
            return fail("unexpected end of JSON");

        const char ch = input_[pos_];
        switch (ch) {
        case '{': return parse_object(out, depth);
        case '[': return parse_array(out, depth);
        case '"':
            out.type = StrictJsonValue::Type::string;
            return parse_string(out.text, false);
        case 't':
            out.type = StrictJsonValue::Type::boolean;
            out.boolean = true;
            return parse_literal("true");
        case 'f':
            out.type = StrictJsonValue::Type::boolean;
            out.boolean = false;
            return parse_literal("false");
        case 'n':
            out.type = StrictJsonValue::Type::null_val;
            return parse_literal("null");
        default:
            if (ch == '-' || (ch >= '0' && ch <= '9')) {
                out.type = StrictJsonValue::Type::number;
                return parse_number(out.text);
            }
            return fail("unexpected character");
        }
    }

    bool parse_literal(std::string_view lit)
    {
        if (input_.substr(pos_, lit.size()) != lit)
            return fail("invalid literal");
        pos_ += lit.size();
        return true;
    }

    bool parse_object(StrictJsonValue& out, std::size_t depth)
    {
        out.type = StrictJsonValue::Type::object;
        out.object.clear();
        if (!consume('{'))
            return false;
        skip_ws();
        if (pos_ < input_.size() && input_[pos_] == '}') {
            ++pos_;
            return true;
        }
        for (;;) {
            skip_ws();
            if (pos_ >= input_.size() || input_[pos_] != '"')
                return fail("expected object key");
            std::string key;
            if (!parse_string(key, true))
                return false;
            if (key == "__proto__" || key == "constructor" || key == "prototype")
                return fail("forbidden object key '" + key + "'");
            for (const auto& kv : out.object) {
                if (kv.first == key)
                    return fail("duplicate object key '" + key + "'");
            }
            skip_ws();
            if (!consume(':'))
                return false;
            skip_ws();
            StrictJsonValue val;
            if (!parse_value(val, depth + 1u))
                return false;
            out.object.emplace_back(std::move(key), std::move(val));
            skip_ws();
            if (pos_ < input_.size() && input_[pos_] == ',') {
                ++pos_;
                continue;
            }
            return consume('}');
        }
    }

    bool parse_array(StrictJsonValue& out, std::size_t depth)
    {
        out.type = StrictJsonValue::Type::array;
        out.array.clear();
        if (!consume('['))
            return false;
        skip_ws();
        if (pos_ < input_.size() && input_[pos_] == ']') {
            ++pos_;
            return true;
        }
        for (;;) {
            skip_ws();
            StrictJsonValue val;
            if (!parse_value(val, depth + 1u))
                return false;
            out.array.push_back(std::move(val));
            skip_ws();
            if (pos_ < input_.size() && input_[pos_] == ',') {
                ++pos_;
                continue;
            }
            return consume(']');
        }
    }

    bool parse_string(std::string& out, bool is_key)
    {
        out.clear();
        if (!consume('"'))
            return false;
        while (pos_ < input_.size()) {
            const auto ch = static_cast<unsigned char>(input_[pos_++]);
            if (ch == '"')
                return true;
            if (ch < 0x20u)
                return fail("unescaped control character in string");
            if (ch != '\\') {
                out.push_back(static_cast<char>(ch));
                continue;
            }
            if (pos_ >= input_.size())
                return fail("truncated escape sequence");
            const char esc = input_[pos_++];
            switch (esc) {
            case '"': out.push_back('"'); break;
            case '\\': out.push_back('\\'); break;
            case '/': out.push_back('/'); break;
            case 'b': out.push_back('\b'); break;
            case 'f': out.push_back('\f'); break;
            case 'n': out.push_back('\n'); break;
            case 'r': out.push_back('\r'); break;
            case 't': out.push_back('\t'); break;
            case 'u': {
                uint32_t cp = 0u;
                if (!parse_hex4(cp))
                    return false;
                if (cp == 0u && is_key)
                    return fail("NUL escape not allowed in object key");
                if (cp == 0u)
                    return fail("NUL escape not allowed in string");
                if (cp >= 0xD800u && cp <= 0xDBFFu) {
                    if (pos_ + 1u >= input_.size() || input_[pos_] != '\\' ||
                        input_[pos_ + 1u] != 'u') {
                        return fail("unpaired high surrogate");
                    }
                    pos_ += 2u;
                    uint32_t low = 0u;
                    if (!parse_hex4(low))
                        return false;
                    if (low < 0xDC00u || low > 0xDFFFu)
                        return fail("invalid low surrogate");
                    cp = 0x10000u + ((cp - 0xD800u) << 10u) + (low - 0xDC00u);
                } else if (cp >= 0xDC00u && cp <= 0xDFFFu) {
                    return fail("isolated low surrogate");
                }
                append_utf8_cp(out, cp);
                break;
            }
            default:
                return fail("invalid escape sequence");
            }
        }
        return fail("unterminated string");
    }

    bool parse_hex4(uint32_t& out)
    {
        if (pos_ + 4u > input_.size())
            return fail("truncated unicode escape");
        out = 0u;
        for (int i = 0; i < 4; ++i) {
            const int nib = hex_nibble(input_[pos_++]);
            if (nib < 0)
                return fail("invalid hex digit in unicode escape");
            out = (out << 4u) | static_cast<uint32_t>(nib);
        }
        return true;
    }

    bool parse_number(std::string& out)
    {
        const std::size_t start = pos_;
        if (pos_ < input_.size() && input_[pos_] == '-')
            ++pos_;
        if (pos_ >= input_.size())
            return fail("truncated number");
        if (input_[pos_] == '0') {
            ++pos_;
        } else if (input_[pos_] >= '1' && input_[pos_] <= '9') {
            while (pos_ < input_.size() && input_[pos_] >= '0' && input_[pos_] <= '9')
                ++pos_;
        } else {
            return fail("invalid number");
        }
        if (pos_ < input_.size() && input_[pos_] == '.') {
            ++pos_;
            const std::size_t digits = pos_;
            while (pos_ < input_.size() && input_[pos_] >= '0' && input_[pos_] <= '9')
                ++pos_;
            if (pos_ == digits)
                return fail("fraction without digits");
        }
        if (pos_ < input_.size() && (input_[pos_] == 'e' || input_[pos_] == 'E')) {
            ++pos_;
            if (pos_ < input_.size() && (input_[pos_] == '+' || input_[pos_] == '-'))
                ++pos_;
            const std::size_t digits = pos_;
            while (pos_ < input_.size() && input_[pos_] >= '0' && input_[pos_] <= '9')
                ++pos_;
            if (pos_ == digits)
                return fail("exponent without digits");
        }
        out.assign(input_.substr(start, pos_ - start));
        return true;
    }

    std::string_view input_;
    std::size_t      max_depth_ = kTimeCycleMaxJsonDepth;
    std::size_t      pos_ = 0u;
    std::size_t      values_ = 0u;
    std::string      error_;
};

const StrictJsonValue* find_member(const StrictJsonValue& obj, std::string_view key) noexcept
{
    if (obj.type != StrictJsonValue::Type::object)
        return nullptr;
    for (const auto& kv : obj.object) {
        if (kv.first == key)
            return &kv.second;
    }
    return nullptr;
}

bool parse_json_float(const StrictJsonValue& val, float& out) noexcept
{
    if (val.type != StrictJsonValue::Type::number || val.text.empty())
        return false;
    char* end = nullptr;
    errno = 0;
    const double parsed = std::strtod(val.text.c_str(), &end);
    if (errno == ERANGE || end != val.text.c_str() + val.text.size() || !std::isfinite(parsed))
        return false;
    const float f = static_cast<float>(parsed);
    if (!std::isfinite(f))
        return false;
    out = f;
    return true;
}

bool parse_json_i32(const StrictJsonValue& val, int32_t& out) noexcept
{
    if (val.type != StrictJsonValue::Type::number || val.text.empty())
        return false;
    int32_t parsed = 0;
    const char* begin = val.text.data();
    const char* end = begin + val.text.size();
    const auto res = std::from_chars(begin, end, parsed);
    if (res.ec != std::errc{} || res.ptr != end)
        return false;
    out = parsed;
    return true;
}

bool parse_json_u32_hash(const StrictJsonValue& val, uint32_t& out) noexcept
{
    if (val.type == StrictJsonValue::Type::number) {
        uint32_t parsed = 0u;
        const char* begin = val.text.data();
        const char* end = begin + val.text.size();
        const auto res = std::from_chars(begin, end, parsed);
        if (res.ec != std::errc{} || res.ptr != end || parsed == 0u)
            return false;
        out = parsed;
        return true;
    }
    if (val.type == StrictJsonValue::Type::string) {
        if (parse_hex_u32(val.text, out))
            return out != 0u;
        return false;
    }
    return false;
}

bool parse_blend_mode_string(std::string_view text, uint32_t& out) noexcept
{
    if (iequals_ascii(text, "replace") || iequals_ascii(text, "lerp") ||
        iequals_ascii(text, "set")) {
        out = VISE_TC_BLEND_REPLACE;
        return true;
    }
    if (iequals_ascii(text, "add") || iequals_ascii(text, "offset")) {
        out = VISE_TC_BLEND_ADD;
        return true;
    }
    if (iequals_ascii(text, "multiply") || iequals_ascii(text, "mul") ||
        iequals_ascii(text, "scale")) {
        out = VISE_TC_BLEND_MULTIPLY;
        return true;
    }
    if (iequals_ascii(text, "min")) {
        out = VISE_TC_BLEND_MIN;
        return true;
    }
    if (iequals_ascii(text, "max")) {
        out = VISE_TC_BLEND_MAX;
        return true;
    }
    return false;
}

bool parse_var_object_fields(const StrictJsonValue& obj,
                             TimeCyclePresetVar& var,
                             std::string& error)
{
    const auto* val_m = find_member(obj, "value");
    if (val_m == nullptr || !parse_json_float(*val_m, var.value)) {
        error = "var entry requires a finite numeric 'value'";
        return false;
    }
    if (const auto* alpha_m = find_member(obj, "alpha")) {
        if (!parse_json_float(*alpha_m, var.alpha) || var.alpha < 0.0f || var.alpha > 1.0f) {
            error = "var 'alpha' must be a finite float in [0, 1]";
            return false;
        }
    }
    if (const auto* blend_m = find_member(obj, "blend")) {
        if (blend_m->type != StrictJsonValue::Type::string ||
            !parse_blend_mode_string(blend_m->text, var.blend_mode)) {
            error = "var 'blend' must be one of replace|add|multiply|min|max";
            return false;
        }
    }
    if (const auto* prio_m = find_member(obj, "priority")) {
        if (!parse_json_i32(*prio_m, var.priority)) {
            error = "var 'priority' must be an integer";
            return false;
        }
        var.has_priority = true;
    }
    return true;
}

bool read_file_capped(const std::filesystem::path& path,
                      std::size_t max_bytes,
                      std::string& out,
                      std::string& error)
{
    std::error_code ec;
    const auto fsize = std::filesystem::file_size(path, ec);
    if (ec) {
        error = "failed to stat file: " + ec.message();
        return false;
    }
    if (fsize > max_bytes) {
        error = "file exceeds 64 KiB cap";
        return false;
    }
    std::ifstream in(path, std::ios::binary);
    if (!in) {
        error = "failed to open file";
        return false;
    }
    out.resize(static_cast<std::size_t>(fsize));
    if (fsize > 0u) {
        in.read(out.data(), static_cast<std::streamsize>(fsize));
        if (!in || static_cast<std::size_t>(in.gcount()) != static_cast<std::size_t>(fsize)) {
            error = "failed to read complete file";
            return false;
        }
    }
    return true;
}

// ---------------------------------------------------------------------------
// C-ABI v1 trampoline callbacks
// ---------------------------------------------------------------------------

int32_t VISE_CALL api_is_available(void* ctx)
{
    auto* const mgr = static_cast<TimeCycleManager*>(ctx);
    return (mgr != nullptr && mgr->is_available()) ? 1 : 0;
}

vise_status_t VISE_CALL api_status(void* ctx, char* out_buf, uint32_t buf_cap)
{
    auto* const mgr = static_cast<TimeCycleManager*>(ctx);
    if (mgr == nullptr || out_buf == nullptr || buf_cap == 0u)
        return VISE_ERR_INVALID_ARG;
    copy_cstr_truncated(out_buf, buf_cap, mgr->status_string());
    return VISE_OK;
}

vise_status_t VISE_CALL api_get_script_state(void* ctx, vise_timecycle_script_state_v1* out)
{
    auto* const mgr = static_cast<TimeCycleManager*>(ctx);
    if (mgr == nullptr || out == nullptr || out->size < sizeof(vise_timecycle_script_state_v1))
        return VISE_ERR_INVALID_ARG;
    return mgr->get_script_state(*out);
}

vise_status_t VISE_CALL api_find_modifier(void* ctx,
                                          uint32_t name_hash,
                                          const char* name_or_null,
                                          vise_timecycle_modifier_info_v1* out)
{
    auto* const mgr = static_cast<TimeCycleManager*>(ctx);
    if (mgr == nullptr || out == nullptr || out->size < sizeof(vise_timecycle_modifier_info_v1))
        return VISE_ERR_INVALID_ARG;
    return mgr->find_modifier(name_hash, name_or_null, *out);
}

vise_status_t VISE_CALL api_list_modifiers(void* ctx,
                                           vise_timecycle_modifier_info_v1* out,
                                           uint32_t cap,
                                           uint32_t* out_count)
{
    auto* const mgr = static_cast<TimeCycleManager*>(ctx);
    if (mgr == nullptr || out_count == nullptr)
        return VISE_ERR_INVALID_ARG;
    if (cap > 0u && out == nullptr)
        return VISE_ERR_INVALID_ARG;
    for (uint32_t i = 0u; i < cap; ++i) {
        if (out[i].size < sizeof(vise_timecycle_modifier_info_v1))
            return VISE_ERR_INVALID_ARG;
    }
    return mgr->list_modifiers(out, cap, *out_count);
}

vise_status_t VISE_CALL api_list_active_modifiers(void* ctx,
                                                  vise_timecycle_active_entry_v1* out,
                                                  uint32_t cap,
                                                  uint32_t* out_count)
{
    auto* const mgr = static_cast<TimeCycleManager*>(ctx);
    if (mgr == nullptr || out_count == nullptr)
        return VISE_ERR_INVALID_ARG;
    if (cap > 0u && out == nullptr)
        return VISE_ERR_INVALID_ARG;
    for (uint32_t i = 0u; i < cap; ++i) {
        if (out[i].size < sizeof(vise_timecycle_active_entry_v1))
            return VISE_ERR_INVALID_ARG;
    }
    return mgr->list_active_modifiers(out, cap, *out_count);
}

vise_status_t VISE_CALL api_get_var(void* ctx,
                                    uint32_t var_hash,
                                    const char* name_or_null,
                                    vise_timecycle_var_info_v1* out)
{
    auto* const mgr = static_cast<TimeCycleManager*>(ctx);
    if (mgr == nullptr || out == nullptr || out->size < sizeof(vise_timecycle_var_info_v1))
        return VISE_ERR_INVALID_ARG;
    return mgr->get_var(var_hash, name_or_null, *out);
}

vise_status_t VISE_CALL api_push_modifier(void* ctx,
                                          uint64_t owner_tag,
                                          const vise_timecycle_modifier_push_v1* req)
{
    auto* const mgr = static_cast<TimeCycleManager*>(ctx);
    if (mgr == nullptr || req == nullptr || req->size < sizeof(vise_timecycle_modifier_push_v1))
        return VISE_ERR_INVALID_ARG;
    return mgr->push_modifier(owner_tag, *req);
}

vise_status_t VISE_CALL api_remove_modifier(void* ctx,
                                            uint64_t owner_tag,
                                            const char* id,
                                            float fade_out_seconds)
{
    auto* const mgr = static_cast<TimeCycleManager*>(ctx);
    if (mgr == nullptr || id == nullptr)
        return VISE_ERR_INVALID_ARG;
    return mgr->remove_modifier(owner_tag, id, fade_out_seconds);
}

vise_status_t VISE_CALL api_set_var_override(void* ctx,
                                             uint64_t owner_tag,
                                             const vise_timecycle_var_override_v1* req)
{
    auto* const mgr = static_cast<TimeCycleManager*>(ctx);
    if (mgr == nullptr || req == nullptr || req->size < sizeof(vise_timecycle_var_override_v1))
        return VISE_ERR_INVALID_ARG;
    return mgr->set_var_override(owner_tag, *req);
}

vise_status_t VISE_CALL api_remove_var_override(void* ctx,
                                                uint64_t owner_tag,
                                                const char* id,
                                                uint32_t var_hash,
                                                const char* var_name_or_null,
                                                float fade_out_seconds)
{
    auto* const mgr = static_cast<TimeCycleManager*>(ctx);
    if (mgr == nullptr || id == nullptr)
        return VISE_ERR_INVALID_ARG;
    return mgr->remove_var_override(owner_tag, id, var_hash, var_name_or_null, fade_out_seconds);
}

vise_status_t VISE_CALL api_apply_preset_json(void* ctx,
                                              uint64_t owner_tag,
                                              const char* json_utf8,
                                              uint32_t json_len,
                                              float fade_seconds,
                                              char* out_error,
                                              uint32_t error_cap)
{
    if (out_error != nullptr && error_cap > 0u)
        out_error[0] = '\0';
    auto* const mgr = static_cast<TimeCycleManager*>(ctx);
    if (mgr == nullptr || json_utf8 == nullptr || json_len == 0u ||
        json_len > kTimeCycleMaxJsonBytes) {
        copy_cstr_truncated(out_error, error_cap, "invalid preset JSON buffer");
        return VISE_ERR_INVALID_ARG;
    }
    std::string err;
    const vise_status_t status =
        mgr->apply_preset_json(owner_tag, std::string_view(json_utf8, json_len),
                               fade_seconds, &err);
    if (status != VISE_OK && !err.empty())
        copy_cstr_truncated(out_error, error_cap, err);
    return status;
}

uint32_t VISE_CALL api_clear_owner(void* ctx, uint64_t owner_tag)
{
    auto* const mgr = static_cast<TimeCycleManager*>(ctx);
    return mgr != nullptr ? mgr->clear_owner(owner_tag) : 0u;
}

vise_status_t VISE_CALL api_stats(void* ctx, vise_timecycle_stats_v1* out)
{
    auto* const mgr = static_cast<TimeCycleManager*>(ctx);
    if (mgr == nullptr || out == nullptr || out->size < sizeof(vise_timecycle_stats_v1))
        return VISE_ERR_INVALID_ARG;
    return mgr->get_stats(*out);
}

} // namespace

// ---------------------------------------------------------------------------
// Public pure helper functions
// ---------------------------------------------------------------------------

std::span<const TimeCycleKnownVar> known_timecycle_vars() noexcept
{
    return kKnownVars;
}

uint32_t resolve_timecycle_var_hash(std::string_view name_or_alias) noexcept
{
    if (name_or_alias.empty())
        return 0u;
    uint32_t hex_val = 0u;
    if (parse_hex_u32(name_or_alias, hex_val))
        return hex_val;
    for (const auto& entry : kKnownVars) {
        if (iequals_ascii(name_or_alias, entry.alias) ||
            iequals_ascii(name_or_alias, entry.rage_name)) {
            return entry.hash;
        }
    }
    return timecycle_joaat(name_or_alias);
}

const TimeCycleKnownVar* find_known_timecycle_var(uint32_t hash) noexcept
{
    if (hash == 0u)
        return nullptr;
    for (const auto& entry : kKnownVars) {
        if (entry.hash == hash)
            return &entry;
    }
    return nullptr;
}

float apply_timecycle_var_blend(float current,
                                float target,
                                float alpha,
                                uint32_t blend_mode) noexcept
{
    if (!std::isfinite(current) || !std::isfinite(target) || !std::isfinite(alpha))
        return current;
    const float a = std::clamp(alpha, 0.0f, 1.0f);
    if (a <= 0.0f)
        return current;

    float result = current;
    switch (blend_mode) {
    case VISE_TC_BLEND_REPLACE:
        result = current + (target - current) * a;
        break;
    case VISE_TC_BLEND_ADD:
        result = current + target * a;
        break;
    case VISE_TC_BLEND_MULTIPLY:
        result = current * (1.0f + (target - 1.0f) * a);
        break;
    case VISE_TC_BLEND_MIN: {
        const float target_min = (std::min)(current, target);
        result = current + (target_min - current) * a;
        break;
    }
    case VISE_TC_BLEND_MAX: {
        const float target_max = (std::max)(current, target);
        result = current + (target_max - current) * a;
        break;
    }
    default:
        return current;
    }
    return std::isfinite(result) ? result : current;
}

bool validate_timecycle_relative_path(std::string_view rel_path, std::string* error)
{
    return mod_package::valid_relative_file(rel_path, ".timecycle.json", error);
}

bool parse_timecycle_preset_json(std::string_view json,
                                 TimeCyclePreset& out,
                                 std::string& error,
                                 std::string_view fallback_id)
{
    out = {};
    error.clear();

    StrictJsonValue root;
    StrictJsonParser parser(json, kTimeCycleMaxJsonDepth);
    if (!parser.parse(root, error))
        return false;
    if (root.type != StrictJsonValue::Type::object) {
        error = "root JSON value must be an object";
        return false;
    }

    const auto* schema_m = find_member(root, "schema");
    if (schema_m == nullptr || schema_m->type != StrictJsonValue::Type::string) {
        error = "missing string 'schema' field";
        return false;
    }
    if (schema_m->text != "vise.timecycle.v1") {
        error = "unsupported schema '" + schema_m->text + "' (expected 'vise.timecycle.v1')";
        return false;
    }

    TimeCyclePreset preset{};
    if (const auto* id_m = find_member(root, "id")) {
        if (id_m->type != StrictJsonValue::Type::string || !valid_layer_id(id_m->text)) {
            error = "invalid 'id' (expected 1..63 ASCII [A-Za-z0-9._:-])";
            return false;
        }
        preset.id = id_m->text;
    } else if (!fallback_id.empty() && valid_layer_id(fallback_id)) {
        preset.id = std::string(fallback_id);
    } else {
        error = "missing valid 'id'";
        return false;
    }

    if (const auto* name_m = find_member(root, "name")) {
        if (name_m->type != StrictJsonValue::Type::string || name_m->text.size() > 128u) {
            error = "invalid 'name' field";
            return false;
        }
        preset.name = name_m->text;
    } else {
        preset.name = preset.id;
    }

    if (const auto* prio_m = find_member(root, "priority")) {
        if (!parse_json_i32(*prio_m, preset.priority)) {
            error = "'priority' must be an integer";
            return false;
        }
    }

    if (const auto* fi_m = find_member(root, "fade_in")) {
        if (!parse_json_float(*fi_m, preset.fade_in) ||
            preset.fade_in < 0.0f || preset.fade_in > kTimeCycleMaxFadeSeconds) {
            error = "'fade_in' must be in [0, 3600] seconds";
            return false;
        }
    }

    if (const auto* fo_m = find_member(root, "fade_out")) {
        if (!parse_json_float(*fo_m, preset.fade_out) ||
            preset.fade_out < 0.0f || preset.fade_out > kTimeCycleMaxFadeSeconds) {
            error = "'fade_out' must be in [0, 3600] seconds";
            return false;
        }
    }

    if (const auto* en_m = find_member(root, "enabled")) {
        if (en_m->type != StrictJsonValue::Type::boolean) {
            error = "'enabled' must be a boolean";
            return false;
        }
        preset.enabled = en_m->boolean;
    }

    if (const auto* mods_m = find_member(root, "modifiers")) {
        if (mods_m->type != StrictJsonValue::Type::array) {
            error = "'modifiers' must be an array";
            return false;
        }
        if (mods_m->array.size() > kTimeCycleMaxPresetModifiers) {
            error = "'modifiers' exceeds max limit (" +
                    std::to_string(kTimeCycleMaxPresetModifiers) + ")";
            return false;
        }
        for (const auto& entry : mods_m->array) {
            if (entry.type != StrictJsonValue::Type::object) {
                error = "modifier entry must be an object";
                return false;
            }
            TimeCyclePresetModifier mod{};
            const auto* name_f = find_member(entry, "name");
            const auto* hash_f = find_member(entry, "hash");
            if (name_f != nullptr) {
                if (name_f->type != StrictJsonValue::Type::string || name_f->text.empty() ||
                    name_f->text.size() > 128u) {
                    error = "modifier 'name' must be a non-empty string";
                    return false;
                }
                mod.name = name_f->text;
                uint32_t hex_h = 0u;
                mod.hash = parse_hex_u32(mod.name, hex_h) ? hex_h : timecycle_joaat(mod.name);
            }
            if (hash_f != nullptr) {
                uint32_t explicit_hash = 0u;
                if (!parse_json_u32_hash(*hash_f, explicit_hash)) {
                    error = "modifier 'hash' must be a non-zero u32 or '0x...' hex string";
                    return false;
                }
                if (mod.hash != 0u && mod.hash != explicit_hash) {
                    error = "modifier 'name' and 'hash' disagree";
                    return false;
                }
                mod.hash = explicit_hash;
            }
            if (mod.hash == 0u) {
                error = "modifier entry requires 'name' or 'hash'";
                return false;
            }
            if (const auto* str_f = find_member(entry, "strength")) {
                if (!parse_json_float(*str_f, mod.strength) ||
                    mod.strength < 0.0f || mod.strength > kTimeCycleMaxModifierStrength) {
                    error = "modifier 'strength' must be in [0, 10]";
                    return false;
                }
            }
            if (const auto* pr_f = find_member(entry, "priority")) {
                if (!parse_json_i32(*pr_f, mod.priority) || mod.priority < -1) {
                    error = "modifier 'priority' must be >= -1";
                    return false;
                }
            }
            if (const auto* ord_f = find_member(entry, "layer_order")) {
                if (!parse_json_i32(*ord_f, mod.layer_order)) {
                    error = "modifier 'layer_order' must be an integer";
                    return false;
                }
            }
            preset.modifiers.push_back(std::move(mod));
        }
    }

    if (const auto* vars_m = find_member(root, "vars")) {
        std::set<uint32_t> seen_var_hashes;
        if (vars_m->type == StrictJsonValue::Type::object) {
            if (vars_m->object.size() > kTimeCycleMaxPresetVars) {
                error = "'vars' exceeds max limit (" +
                        std::to_string(kTimeCycleMaxPresetVars) + ")";
                return false;
            }
            for (const auto& [k, v] : vars_m->object) {
                TimeCyclePresetVar var{};
                var.name = k;
                var.hash = resolve_timecycle_var_hash(k);
                if (var.hash == 0u) {
                    error = "invalid var key '" + k + "'";
                    return false;
                }
                if (!seen_var_hashes.insert(var.hash).second) {
                    error = "duplicate var hash for key '" + k + "'";
                    return false;
                }
                if (v.type == StrictJsonValue::Type::number) {
                    if (!parse_json_float(v, var.value)) {
                        error = "var '" + k + "' value must be a finite float";
                        return false;
                    }
                } else if (v.type == StrictJsonValue::Type::object) {
                    if (!parse_var_object_fields(v, var, error))
                        return false;
                } else {
                    error = "var '" + k + "' must be a number or {value, blend, alpha, priority}";
                    return false;
                }
                preset.vars.push_back(std::move(var));
            }
        } else if (vars_m->type == StrictJsonValue::Type::array) {
            if (vars_m->array.size() > kTimeCycleMaxPresetVars) {
                error = "'vars' exceeds max limit (" +
                        std::to_string(kTimeCycleMaxPresetVars) + ")";
                return false;
            }
            for (const auto& entry : vars_m->array) {
                if (entry.type != StrictJsonValue::Type::object) {
                    error = "var array entry must be an object";
                    return false;
                }
                TimeCyclePresetVar var{};
                const auto* name_f = find_member(entry, "name");
                const auto* hash_f = find_member(entry, "hash");
                if (name_f != nullptr) {
                    if (name_f->type != StrictJsonValue::Type::string || name_f->text.empty() ||
                        name_f->text.size() > 128u) {
                        error = "var 'name' must be a non-empty string";
                        return false;
                    }
                    var.name = name_f->text;
                    var.hash = resolve_timecycle_var_hash(var.name);
                }
                if (hash_f != nullptr) {
                    uint32_t explicit_hash = 0u;
                    if (!parse_json_u32_hash(*hash_f, explicit_hash)) {
                        error = "var 'hash' must be a non-zero u32 or '0x...' hex string";
                        return false;
                    }
                    if (var.hash != 0u && var.hash != explicit_hash) {
                        error = "var 'name' and 'hash' disagree";
                        return false;
                    }
                    var.hash = explicit_hash;
                }
                if (var.hash == 0u) {
                    error = "var entry requires 'name' or 'hash'";
                    return false;
                }
                if (!seen_var_hashes.insert(var.hash).second) {
                    error = "duplicate var hash in preset";
                    return false;
                }
                if (!parse_var_object_fields(entry, var, error))
                    return false;
                preset.vars.push_back(std::move(var));
            }
        } else {
            error = "'vars' must be an object or array";
            return false;
        }
    }

    if (preset.modifiers.empty() && preset.vars.empty()) {
        error = "preset must declare at least one modifier or var override";
        return false;
    }

    out = std::move(preset);
    return true;
}

// ---------------------------------------------------------------------------
// TimeCycleManager implementation
// ---------------------------------------------------------------------------

TimeCycleManager::TimeCycleManager() = default;

TimeCycleManager::~TimeCycleManager()
{
    shutdown();
}

void TimeCycleManager::record_fault(const char* stage,
                                    uintptr_t addr,
                                    const FaultReport& report) noexcept
{
    faulted_.store(true, std::memory_order_release);
    faults_.fetch_add(1u, std::memory_order_relaxed);
    if (on_fault_ != nullptr)
        on_fault_(stage, reinterpret_cast<const void*>(addr), report);
}

bool TimeCycleManager::read_mem(const char* stage,
                                uintptr_t addr,
                                void* dst,
                                std::size_t size) noexcept
{
    if (faulted_.load(std::memory_order_acquire))
        return false;
    if (dst == nullptr || size == 0u || addr < kMinValidPtr ||
        addr > (std::numeric_limits<uintptr_t>::max)() - size) {
        return false;
    }
    if (binding_.read_bytes != nullptr) {
        CustomReadArgs args{binding_.read_bytes, addr, dst, size, binding_.callback_user, false};
        const FaultReport report = invoke_guarded(custom_read_thunk, &args);
        if (report.faulted) {
            record_fault(stage, addr, report);
            return false;
        }
        return args.ok;
    }
#ifdef _WIN32
    constexpr DWORD kReadMask = PAGE_READONLY | PAGE_READWRITE | PAGE_WRITECOPY |
                                PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE |
                                PAGE_EXECUTE_WRITECOPY;
    if (!range_has_protection(addr, size, kReadMask))
        return false;
#elif defined(PENGVIN_NATIVE)
    if (!pengvin_vise_memory_readable(addr, size))
        return false;
#endif
    GuardedMemcpyArgs args{dst, reinterpret_cast<const void*>(addr), size};
    const FaultReport report = invoke_guarded(guarded_memcpy_thunk, &args);
    if (report.faulted) {
        record_fault(stage, addr, report);
        return false;
    }
    return true;
}

bool TimeCycleManager::write_mem(const char* stage,
                                 uintptr_t addr,
                                 const void* src,
                                 std::size_t size) noexcept
{
    if (faulted_.load(std::memory_order_acquire))
        return false;
    if (src == nullptr || size == 0u || addr < kMinValidPtr ||
        addr > (std::numeric_limits<uintptr_t>::max)() - size) {
        return false;
    }
    if (binding_.write_bytes != nullptr) {
        CustomWriteArgs args{binding_.write_bytes, addr, src, size, binding_.callback_user, false};
        const FaultReport report = invoke_guarded(custom_write_thunk, &args);
        if (report.faulted) {
            record_fault(stage, addr, report);
            return false;
        }
        return args.ok;
    }
#ifdef _WIN32
    constexpr DWORD kWriteMask =
        PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
    if (!range_has_protection(addr, size, kWriteMask))
        return false;
#elif defined(PENGVIN_NATIVE)
    if (!pengvin_vise_memory_writable(addr, size))
        return false;
#endif
    GuardedMemcpyArgs args{reinterpret_cast<void*>(addr), src, size};
    const FaultReport report = invoke_guarded(guarded_memcpy_thunk, &args);
    if (report.faulted) {
        record_fault(stage, addr, report);
        return false;
    }
    return true;
}

bool TimeCycleManager::attach_game_image(uintptr_t image_base,
                                         std::size_t image_size,
                                         uint32_t coff_timestamp,
                                         TimeCycleFaultCallback on_fault,
                                         std::string* out_error)
{
    std::lock_guard<std::mutex> lock(mutex_);
    if (attached_) {
        set_error(out_error, "TimeCycleManager is already attached");
        return false;
    }
    prologue_mismatch_ = false;
    if (image_base < kMinValidPtr || image_size < kTimeCycleImageSize ||
        image_base > (std::numeric_limits<uintptr_t>::max)() - image_size) {
        set_error(out_error, "game image bounds do not cover VI 1.0.2.1");
        return false;
    }
    if (coff_timestamp != 0u && coff_timestamp != kTimeCycleCoffTimestamp) {
        set_error(out_error, "COFF timestamp mismatch (expected 1.0.2.1 0x6AF783D4)");
        return false;
    }

#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
    const uintptr_t apply_addr = image_base + kTimeCycleApplyQueuedRva;
    const uintptr_t push_addr = image_base + kTimeCyclePushActiveModRva;
    const uintptr_t find_addr = image_base + kTimeCycleFindModifierRva;
    const uintptr_t find_idx_addr = image_base + kTimeCycleFindModifierIdxRva;

    if (!verify_prologue_at(apply_addr, kTimeCycleApplyQueuedPrologue) ||
        !verify_prologue_at(push_addr, kTimeCyclePushActiveModPrologue) ||
        !verify_prologue_at(find_addr, kTimeCycleFindModifierPrologue) ||
        !verify_prologue_at(find_idx_addr, kTimeCycleFindModifierIdxPrologue)) {
        prologue_mismatch_ = true;
        set_error(out_error, "1.0.2.1 CTimeCycle prologue verification failed");
        return false;
    }

    binding_ = {};
    binding_.singleton_addr = image_base + kTimeCycleSingletonRva;
    binding_.frame_vars_addr = image_base + kTimeCycleFrameVarsRva;
    binding_.frame_var_capacity = kTimeCycleVarCount;
    binding_.var_name_map_ptr_addr = image_base + kTimeCycleVarNameMapPtrRva;
    binding_.var_name_map_cnt_addr = image_base + kTimeCycleVarNameMapCountRva;
    binding_.var_info_ptr_addr = image_base + kTimeCycleVarInfoPtrRva;
    binding_.var_info_static_addr = image_base + kTimeCycleVarInfoStaticRva;
    binding_.frame_time_addr = image_base + kTimeCycleFrameTimeRva;
    binding_.var_info_count = kTimeCycleVarCount;
    binding_.push_active_modifier = &live_push_active_modifier_cb;
    binding_.callback_user = reinterpret_cast<void*>(push_addr);

    image_base_ = image_base;
    image_size_ = image_size;
    apply_queued_addr_ = apply_addr;
    push_active_mod_addr_ = push_addr;
    on_fault_ = on_fault;
    attached_ = true;
    synthetic_ = false;
    shutting_down_.store(false, std::memory_order_release);
    faulted_.store(false, std::memory_order_release);
    return true;
#else
    (void)on_fault;
    set_error(out_error, "live game image attach requires Windows x64");
    return false;
#endif
}

bool TimeCycleManager::attach_synthetic(const TimeCycleMemoryBinding& binding,
                                        TimeCycleFaultCallback on_fault,
                                        std::string* out_error)
{
    std::lock_guard<std::mutex> lock(mutex_);
    if (attached_) {
        set_error(out_error, "TimeCycleManager is already attached");
        return false;
    }
    if (binding.singleton_addr < kMinValidPtr || binding.frame_vars_addr < kMinValidPtr ||
        binding.frame_var_capacity == 0u || binding.frame_var_capacity > kTimeCycleMaxVarsBound) {
        set_error(out_error, "invalid synthetic TimeCycleMemoryBinding");
        return false;
    }
    if ((binding.frame_vars_addr & 3u) != 0u) {
        set_error(out_error, "frame_vars_addr must be 4-byte aligned");
        return false;
    }
    binding_ = binding;
    on_fault_ = on_fault;
#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
    image_base_ = 0u;
    image_size_ = 0u;
    apply_queued_addr_ = 0u;
    push_active_mod_addr_ = 0u;
#endif
    attached_ = true;
    synthetic_ = true;
    prologue_mismatch_ = false;
    shutting_down_.store(false, std::memory_order_release);
    faulted_.store(false, std::memory_order_release);
    return true;
}

bool TimeCycleManager::ensure_hook_installed_locked(std::string* out_error)
{
    if (!attached_ || shutting_down_.load(std::memory_order_acquire) ||
        faulted_.load(std::memory_order_acquire)) {
        set_error(out_error, "TimeCycleManager is not available");
        return false;
    }
    if (synthetic_)
        return true;
    if (hook_installed_.load(std::memory_order_acquire))
        return true;

#if VISE_NEAR_HOOK_WIN64
    std::string err;
    const bool ok = apply_hook_.install(
        reinterpret_cast<void*>(apply_queued_addr_),
        reinterpret_cast<void*>(&timecycle_apply_detour),
        this,
        std::span<const uint8_t>(kTimeCycleApplyQueuedPrologue.data(),
                                 kTimeCycleApplyQueuedPrologue.size()),
        kTimeCycleApplyQueuedMoveLen,
        &err,
        &apply_original_);
    if (!ok) {
        set_error(out_error, err.empty() ? "NearHook install failed on 0x00494CA0" : err);
        return false;
    }
    hook_installed_.store(true, std::memory_order_release);
    return true;
#elif defined(PENGVIN_NATIVE)
    static_assert(sizeof(std::atomic<void*>) == sizeof(void*) &&
                  std::atomic<void*>::is_always_lock_free);
    g_active_timecycle_manager.store(this, std::memory_order_release);
    const std::size_t exp_len = std::min<std::size_t>(kTimeCycleApplyQueuedPrologue.size(), 32u);
    if (!pengvin_vise_install_detour(reinterpret_cast<void*>(apply_queued_addr_),
                                     kTimeCycleApplyQueuedPrologue.data(), exp_len,
                                     reinterpret_cast<void*>(&timecycle_apply_detour_pengvin),
                                     reinterpret_cast<void**>(&apply_original_))) {
        const char* why = pengvin_vise_last_detour_refusal();
        set_error(out_error, why ? why : "detour install failed on 0x00494CA0");
        return false;
    }
    hook_installed_.store(true, std::memory_order_release);
    return true;
#else
    set_error(out_error, "live hook installation requires Windows x64");
    return false;
#endif
}

bool TimeCycleManager::install_hook(std::string* out_error)
{
    std::lock_guard<std::mutex> lock(mutex_);
    return ensure_hook_installed_locked(out_error);
}

void TimeCycleManager::shutdown() noexcept
{
    shutting_down_.store(true, std::memory_order_release);

    {
        std::lock_guard<std::mutex> lock(mutex_);
#if defined(PENGVIN_NATIVE)
        if (hook_installed_.load(std::memory_order_acquire) && apply_queued_addr_ != 0u)
            (void)pengvin_vise_remove_detour(reinterpret_cast<void*>(apply_queued_addr_));
#else
        if (apply_hook_.installed())
            (void)apply_hook_.uninstall();
#endif
        hook_installed_.store(false, std::memory_order_release);
    }

    // Drain any in-flight detour invocation safely (bounded wait).
    for (int i = 0; i < 100 && in_flight_.load(std::memory_order_acquire) != 0u; ++i)
        std::this_thread::sleep_for(std::chrono::milliseconds(1));

    std::lock_guard<std::mutex> lock(mutex_);
    attached_ = false;
    synthetic_ = false;
    binding_ = {};
#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
    image_base_ = 0u;
    image_size_ = 0u;
    apply_queued_addr_ = 0u;
    push_active_mod_addr_ = 0u;
#if defined(PENGVIN_NATIVE)
    TimeCycleManager* expected = this;
    (void)g_active_timecycle_manager.compare_exchange_strong(expected, nullptr, std::memory_order_acq_rel);
#endif
#endif
    modifier_layers_.clear();
    var_overrides_.clear();
    declarative_preset_ids_.clear();
    last_active_snapshot_.clear();
    last_active_game_count_ = 0u;
    last_var_samples_.clear();
}

bool TimeCycleManager::is_available() const noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    return attached_ && !faulted_.load(std::memory_order_acquire) &&
           !shutting_down_.load(std::memory_order_acquire);
}

bool TimeCycleManager::hook_installed() const noexcept
{
    return hook_installed_.load(std::memory_order_acquire);
}

const char* TimeCycleManager::status_string() const noexcept
{
    if (shutting_down_.load(std::memory_order_acquire))
        return "shutdown";
    if (faulted_.load(std::memory_order_acquire))
        return "faulted";
    std::lock_guard<std::mutex> lock(mutex_);
    if (prologue_mismatch_)
        return "prologue_mismatch";
    if (!attached_)
        return "offline";
    if (hook_installed_.load(std::memory_order_acquire))
        return "armed";
    return "ready";
}

// ---------------------------------------------------------------------------
// Verified g_timeCycle table resolution & introspection
// ---------------------------------------------------------------------------

bool TimeCycleManager::resolve_modifier_ptr_unlocked(uint32_t hash,
                                                     uintptr_t& out_mod_ptr,
                                                     int32_t& out_index) noexcept
{
    out_mod_ptr = 0u;
    out_index = -1;
    if (hash == 0u || binding_.singleton_addr < kMinValidPtr)
        return false;

    // Step 1: check verified 4-slot alias remap table at g_tc+0x48 / count i32 @ g_tc+0x68
    // (mirrors tcManager::FindModifier @ 0x00494D29..0x00494D4A).
    int32_t alias_count = 0;
    if (!read_mem("alias_count", binding_.singleton_addr + kTcOffAliasCount, &alias_count,
                  sizeof(alias_count))) {
        return false;
    }
    if (alias_count > 0) {
        const uint32_t clamped =
            (std::min)(static_cast<uint32_t>(alias_count), kTimeCycleMaxAliases);
        std::array<TcAliasEntryRaw, kTimeCycleMaxAliases> aliases{};
        if (!read_mem("alias_entries", binding_.singleton_addr + kTcOffAliasEntries,
                      aliases.data(), clamped * sizeof(TcAliasEntryRaw))) {
            return false;
        }
        for (uint32_t i = 0u; i < clamped; ++i) {
            if (aliases[i].from_hash == hash) {
                hash = aliases[i].to_hash;
                break;
            }
        }
    }

    // Step 2: lookup in atBinaryMap<tcModifier*, u32> at g_tc+0x88 / count u16 @ g_tc+0x90.
    uint16_t map_count = 0u;
    uintptr_t map_ptr = 0u;
    uint8_t map_sorted = 1u;
    if (!read_mem("mod_map_count", binding_.singleton_addr + kTcOffModifierMapCount,
                  &map_count, sizeof(map_count)) ||
        !read_mem("mod_map_ptr", binding_.singleton_addr + kTcOffModifierMapPtr,
                  &map_ptr, sizeof(map_ptr)) ||
        !read_mem("mod_map_sorted", binding_.singleton_addr + kTcOffModifierMapSorted,
                  &map_sorted, sizeof(map_sorted))) {
        return false;
    }

    if (map_count > 0u && map_count <= kTimeCycleMaxModifiersBound && map_ptr >= kMinValidPtr) {
        if (map_sorted != 0u) {
            uint32_t lo = 0u;
            uint32_t hi = map_count;
            while (lo < hi) {
                const uint32_t mid = lo + ((hi - lo) >> 1u);
                TcModifierMapEntryRaw entry{};
                if (!read_mem("mod_map_bsearch",
                              map_ptr + static_cast<uintptr_t>(mid) * sizeof(TcModifierMapEntryRaw),
                              &entry, sizeof(entry))) {
                    return false;
                }
                if (entry.hash < hash) {
                    lo = mid + 1u;
                } else {
                    hi = mid;
                }
            }
            if (lo < map_count) {
                TcModifierMapEntryRaw entry{};
                if (!read_mem("mod_map_hit",
                              map_ptr + static_cast<uintptr_t>(lo) * sizeof(TcModifierMapEntryRaw),
                              &entry, sizeof(entry))) {
                    return false;
                }
                if (entry.hash == hash && entry.modifier_ptr >= kMinValidPtr)
                    out_mod_ptr = entry.modifier_ptr;
            }
        } else {
            for (uint32_t i = 0u; i < map_count; ++i) {
                TcModifierMapEntryRaw entry{};
                if (!read_mem("mod_map_scan",
                              map_ptr + static_cast<uintptr_t>(i) * sizeof(TcModifierMapEntryRaw),
                              &entry, sizeof(entry))) {
                    return false;
                }
                if (entry.hash == hash && entry.modifier_ptr >= kMinValidPtr) {
                    out_mod_ptr = entry.modifier_ptr;
                    break;
                }
            }
        }
    }

    // Step 3: resolve index in g_tc+0x70 pointer array (mirrors tcManager::FindModifierIndex
    // @ 0x0068204D..0x00682083). Also falls back to scanning g_tc+0x70 by [mod+0x38] if
    // the binary map is empty (e.g. minimal synthetic fixtures).
    uint16_t mod_count = 0u;
    uintptr_t mods_ptr = 0u;
    if (!read_mem("mods_count", binding_.singleton_addr + kTcOffModifiersCount,
                  &mod_count, sizeof(mod_count)) ||
        !read_mem("mods_ptr", binding_.singleton_addr + kTcOffModifiersPtr,
                  &mods_ptr, sizeof(mods_ptr))) {
        return out_mod_ptr >= kMinValidPtr;
    }

    if (mod_count > 0u && mod_count <= kTimeCycleMaxModifiersBound && mods_ptr >= kMinValidPtr) {
        for (uint32_t i = 0u; i < mod_count; ++i) {
            uintptr_t ptr = 0u;
            if (!read_mem("mods_elem", mods_ptr + static_cast<uintptr_t>(i) * sizeof(uintptr_t),
                          &ptr, sizeof(ptr))) {
                return false;
            }
            if (out_mod_ptr >= kMinValidPtr) {
                if (ptr == out_mod_ptr) {
                    out_index = static_cast<int32_t>(i);
                    return true;
                }
            } else if (ptr >= kMinValidPtr) {
                uint32_t mh = 0u;
                if (read_mem("mod_hash_fallback", ptr + kTcModOffNameHash, &mh, sizeof(mh)) &&
                    mh == hash) {
                    out_mod_ptr = ptr;
                    out_index = static_cast<int32_t>(i);
                    return true;
                }
            }
        }
    }

    return out_mod_ptr >= kMinValidPtr;
}

bool TimeCycleManager::read_modifier_info_unlocked(uintptr_t mod_ptr,
                                                   int32_t index,
                                                   vise_timecycle_modifier_info_v1& out) noexcept
{
    std::array<uint8_t, kTcModSize> raw{};
    if (!read_mem("tc_modifier", mod_ptr, raw.data(), raw.size()))
        return false;

    const uint32_t orig_size = out.size;
    out = {};
    out.size = orig_size >= sizeof(vise_timecycle_modifier_info_v1)
                   ? sizeof(vise_timecycle_modifier_info_v1)
                   : orig_size;
    out.name_hash = load_pod<uint32_t>(raw.data() + kTcModOffNameHash);
    out.index = index;
    out.var_count = load_pod<uint32_t>(raw.data() + kTcModOffVarModCount);
    out.flags = load_pod<uint32_t>(raw.data() + kTcModOffFlags);
    out.priority = load_pod<int32_t>(raw.data() + kTcModOffPriority);
    out.curve_index = load_pod<int32_t>(raw.data() + kTcModOffCurveIndex);
    out.strength_scale = load_pod<float>(raw.data() + kTcModOffStrengthScale);
    out.child_count = load_pod<uint16_t>(raw.data() + kTcModOffChildCount);
    return true;
}

bool TimeCycleManager::resolve_var_index_unlocked(uint32_t hash,
                                                  uint32_t& out_index,
                                                  uint32_t& out_blend_type,
                                                  float& out_default_value) noexcept
{
    out_index = 0u;
    out_blend_type = 0u;
    out_default_value = 0.0f;
    if (hash == 0u)
        return false;

    bool found = false;
    uint32_t found_idx = 0u;

    // 1. Primary path: game's live name map (g_tcVarNameMap @ 0x0764B2C8 / 0x0764B2D0).
    if (binding_.var_name_map_ptr_addr >= kMinValidPtr &&
        binding_.var_name_map_cnt_addr >= kMinValidPtr) {
        uintptr_t names_ptr = 0u;
        uint16_t count = 0u;
        if (read_mem("var_names_ptr", binding_.var_name_map_ptr_addr, &names_ptr,
                     sizeof(names_ptr)) &&
            read_mem("var_names_cnt", binding_.var_name_map_cnt_addr, &count, sizeof(count)) &&
            names_ptr >= kMinValidPtr && count > 0u && count <= kTimeCycleMaxVarsBound) {
            for (uint32_t i = 0u; i < count; ++i) {
                TcVarNameEntryRaw entry{};
                if (!read_mem("var_name_entry",
                              names_ptr + static_cast<uintptr_t>(i) * sizeof(TcVarNameEntryRaw),
                              &entry, sizeof(entry))) {
                    return false;
                }
                if (entry.hash == hash) {
                    if (entry.index < binding_.frame_var_capacity) {
                        found = true;
                        found_idx = entry.index;
                    }
                    break;
                }
            }
        }
    }

    // 2. Enrich metadata (or fallback lookup) from TcVarInfo table (runtime 0x0AB7ED20 or static 0x065D9A20).
    uintptr_t info_table = 0u;
    if (binding_.var_info_ptr_addr >= kMinValidPtr) {
        uintptr_t runtime_ptr = 0u;
        if (read_mem("var_info_ptr", binding_.var_info_ptr_addr, &runtime_ptr,
                     sizeof(runtime_ptr)) &&
            runtime_ptr >= kMinValidPtr) {
            info_table = runtime_ptr;
        }
    }
    if (info_table < kMinValidPtr && binding_.var_info_static_addr >= kMinValidPtr)
        info_table = binding_.var_info_static_addr;

    const uint32_t info_count =
        binding_.var_info_count > 0u ? (std::min)(binding_.var_info_count, kTimeCycleMaxVarsBound)
                                     : kTimeCycleVarCount;

    if (found && info_table >= kMinValidPtr && found_idx < info_count) {
        TcVarInfoRaw info{};
        if (read_mem("var_info_entry",
                     info_table + static_cast<uintptr_t>(found_idx) * sizeof(TcVarInfoRaw),
                     &info, sizeof(info)) &&
            info.name_hash == hash) {
            out_blend_type = info.blend_type;
            out_default_value = info.default_value;
        }
    } else if (!found && info_table >= kMinValidPtr) {
        for (uint32_t i = 0u; i < info_count && i < binding_.frame_var_capacity; ++i) {
            TcVarInfoRaw info{};
            if (!read_mem("var_info_scan",
                          info_table + static_cast<uintptr_t>(i) * sizeof(TcVarInfoRaw),
                          &info, sizeof(info))) {
                return false;
            }
            if (info.name_hash == hash) {
                found = true;
                found_idx = i;
                out_blend_type = info.blend_type;
                out_default_value = info.default_value;
                break;
            }
        }
    }

    if (!found)
        return false;

    if (out_blend_type == 0u) {
        if (const auto* known = find_known_timecycle_var(hash)) {
            out_blend_type = known->blend_type;
            out_default_value = known->default_value;
        }
    }
    out_index = found_idx;
    return true;
}

void TimeCycleManager::capture_active_queue_unlocked(
    uintptr_t queue_ptr_addr,
    uintptr_t queue_cnt_addr,
    uint8_t pass,
    std::vector<vise_timecycle_active_entry_v1>& dst) noexcept
{
    uintptr_t q_ptr = 0u;
    uint16_t q_cnt = 0u;
    if (!read_mem("active_q_ptr", queue_ptr_addr, &q_ptr, sizeof(q_ptr)) ||
        !read_mem("active_q_cnt", queue_cnt_addr, &q_cnt, sizeof(q_cnt))) {
        return;
    }
    if (q_ptr < kMinValidPtr || q_cnt == 0u)
        return;

    uint16_t mod_count = 0u;
    uintptr_t mods_ptr = 0u;
    (void)read_mem("active_mods_cnt", binding_.singleton_addr + kTcOffModifiersCount,
                   &mod_count, sizeof(mod_count));
    (void)read_mem("active_mods_ptr", binding_.singleton_addr + kTcOffModifiersPtr,
                   &mods_ptr, sizeof(mods_ptr));
    if (mod_count > kTimeCycleMaxModifiersBound)
        mod_count = 0u;

    const std::size_t n = (std::min)(static_cast<std::size_t>(q_cnt), kTimeCycleMaxActiveSnapshot);
    for (std::size_t i = 0u; i < n && dst.size() < kTimeCycleMaxActiveSnapshot; ++i) {
        TcActiveModifierRaw raw{};
        if (!read_mem("active_q_elem",
                      q_ptr + i * sizeof(TcActiveModifierRaw), &raw, sizeof(raw))) {
            break;
        }
        if (raw.modifier_ptr < kMinValidPtr)
            continue;
        vise_timecycle_active_entry_v1 entry{};
        entry.size = sizeof(entry);
        entry.strength = raw.strength;
        entry.priority = raw.priority;
        entry.pass = pass;
        entry.is_vise_layer = 0u;
        entry.modifier_index = -1;

        uint32_t mh = 0u;
        uint32_t mflags = 0u;
        if (read_mem("active_mod_hash", raw.modifier_ptr + kTcModOffNameHash, &mh, sizeof(mh)))
            entry.name_hash = mh;
        if (read_mem("active_mod_flags", raw.modifier_ptr + kTcModOffFlags, &mflags, sizeof(mflags)))
            entry.flags = mflags;

        if (mods_ptr >= kMinValidPtr && mod_count > 0u) {
            for (uint32_t m = 0u; m < mod_count; ++m) {
                uintptr_t p = 0u;
                if (!read_mem("active_mod_idx",
                              mods_ptr + static_cast<uintptr_t>(m) * sizeof(uintptr_t),
                              &p, sizeof(p))) {
                    break;
                }
                if (p == raw.modifier_ptr) {
                    entry.modifier_index = static_cast<int32_t>(m);
                    break;
                }
            }
        }
        dst.push_back(entry);
    }
}

float TimeCycleManager::read_frame_dt_unlocked(float dt_override) noexcept
{
    if (dt_override >= 0.0f) {
        if (!std::isfinite(dt_override))
            return 0.0f;
        return std::clamp(dt_override, kMinFrameDt, kMaxFrameDt);
    }
    if (binding_.frame_time_addr >= kMinValidPtr) {
        float dt = 0.0f;
        if (read_mem("frame_time", binding_.frame_time_addr, &dt, sizeof(dt)) &&
            std::isfinite(dt) && dt > 0.0f) {
            return std::clamp(dt, kMinFrameDt, kMaxFrameDt);
        }
    }
    return 1.0f / 60.0f;
}

vise_status_t TimeCycleManager::get_script_state(vise_timecycle_script_state_v1& out) noexcept
{
    if (out.size < sizeof(vise_timecycle_script_state_v1))
        return VISE_ERR_INVALID_ARG;
    if (!is_available())
        return VISE_ERR_UNAVAILABLE;

    std::lock_guard<std::mutex> lock(mutex_);
    if (!attached_ || faulted_.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;

    vise_timecycle_script_state_v1 state{};
    state.size = sizeof(state);
    state.script_modifier_index = -1;
    state.transition_modifier_index = -1;

    const uintptr_t base = binding_.singleton_addr;
    if (!read_mem("script_mod_idx", base + kTcOffScriptModIndex,
                  &state.script_modifier_index, sizeof(state.script_modifier_index)) ||
        !read_mem("script_mod_str", base + kTcOffScriptModStrength,
                  &state.script_modifier_strength, sizeof(state.script_modifier_strength)) ||
        !read_mem("trans_mod_idx", base + kTcOffTransitionModIndex,
                  &state.transition_modifier_index, sizeof(state.transition_modifier_index)) ||
        !read_mem("trans_str", base + kTcOffTransitionStrength,
                  &state.transition_strength, sizeof(state.transition_strength)) ||
        !read_mem("trans_rate", base + kTcOffTransitionRate,
                  &state.transition_rate, sizeof(state.transition_rate)) ||
        !read_mem("trans_out", base + kTcOffTransitioningOut,
                  &state.transitioning_out, sizeof(state.transitioning_out))) {
        return VISE_ERR_INTERNAL;
    }

    (void)read_mem("interior_blend", base + kTcOffInteriorBlend,
                   &state.interior_blend, sizeof(state.interior_blend));
    (void)read_mem("global_mod_scale", base + kTcOffGlobalModifierScale,
                   &state.global_modifier_scale, sizeof(state.global_modifier_scale));

    uint16_t mod_count = 0u;
    uintptr_t mods_ptr = 0u;
    if (read_mem("script_mods_cnt", base + kTcOffModifiersCount, &mod_count, sizeof(mod_count)) &&
        read_mem("script_mods_ptr", base + kTcOffModifiersPtr, &mods_ptr, sizeof(mods_ptr)) &&
        mods_ptr >= kMinValidPtr && mod_count <= kTimeCycleMaxModifiersBound) {
        const auto resolve_idx_hash = [&](int32_t idx) noexcept -> uint32_t {
            if (idx < 0 || static_cast<uint32_t>(idx) >= mod_count)
                return 0u;
            uintptr_t mptr = 0u;
            uint32_t mh = 0u;
            if (!read_mem("script_mod_ptr",
                          mods_ptr + static_cast<uintptr_t>(idx) * sizeof(uintptr_t),
                          &mptr, sizeof(mptr)) ||
                mptr < kMinValidPtr) {
                return 0u;
            }
            if (!read_mem("script_mod_hash", mptr + kTcModOffNameHash, &mh, sizeof(mh)))
                return 0u;
            return mh;
        };
        state.script_modifier_hash = resolve_idx_hash(state.script_modifier_index);
        state.transition_modifier_hash = resolve_idx_hash(state.transition_modifier_index);
    }

    out = state;
    return VISE_OK;
}

vise_status_t TimeCycleManager::find_modifier(uint32_t name_hash,
                                              const char* name_or_null,
                                              vise_timecycle_modifier_info_v1& out) noexcept
{
    if (out.size < sizeof(vise_timecycle_modifier_info_v1))
        return VISE_ERR_INVALID_ARG;
    uint32_t hash = name_hash;
    if (hash == 0u && name_or_null != nullptr && name_or_null[0] != '\0') {
        uint32_t hex_val = 0u;
        const std::string_view sv(name_or_null);
        hash = parse_hex_u32(sv, hex_val) ? hex_val : timecycle_joaat(sv);
    }
    if (hash == 0u)
        return VISE_ERR_INVALID_ARG;
    if (!is_available())
        return VISE_ERR_UNAVAILABLE;

    std::lock_guard<std::mutex> lock(mutex_);
    if (!attached_ || faulted_.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;

    uintptr_t mod_ptr = 0u;
    int32_t idx = -1;
    if (!resolve_modifier_ptr_unlocked(hash, mod_ptr, idx))
        return faulted_.load(std::memory_order_acquire) ? VISE_ERR_INTERNAL : VISE_ERR_NOT_FOUND;

    if (!read_modifier_info_unlocked(mod_ptr, idx, out))
        return VISE_ERR_INTERNAL;
    return VISE_OK;
}

vise_status_t TimeCycleManager::list_modifiers(vise_timecycle_modifier_info_v1* out,
                                               uint32_t cap,
                                               uint32_t& out_count) noexcept
{
    out_count = 0u;
    if (cap > 0u && out == nullptr)
        return VISE_ERR_INVALID_ARG;
    if (!is_available())
        return VISE_ERR_UNAVAILABLE;

    std::lock_guard<std::mutex> lock(mutex_);
    if (!attached_ || faulted_.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;

    uint16_t mod_count = 0u;
    uintptr_t mods_ptr = 0u;
    if (!read_mem("list_mods_cnt", binding_.singleton_addr + kTcOffModifiersCount,
                  &mod_count, sizeof(mod_count)) ||
        !read_mem("list_mods_ptr", binding_.singleton_addr + kTcOffModifiersPtr,
                  &mods_ptr, sizeof(mods_ptr))) {
        return VISE_ERR_INTERNAL;
    }

    if (mod_count == 0u || mod_count > kTimeCycleMaxModifiersBound || mods_ptr < kMinValidPtr)
        return VISE_OK;

    if (cap == 0u) {
        out_count = mod_count;
        return VISE_OK;
    }

    uint32_t written = 0u;
    const uint32_t limit = (std::min)(static_cast<uint32_t>(mod_count), cap);
    for (uint32_t i = 0u; i < limit; ++i) {
        uintptr_t mptr = 0u;
        if (!read_mem("list_mods_elem",
                      mods_ptr + static_cast<uintptr_t>(i) * sizeof(uintptr_t),
                      &mptr, sizeof(mptr))) {
            return VISE_ERR_INTERNAL;
        }
        if (mptr < kMinValidPtr)
            continue;
        if (!read_modifier_info_unlocked(mptr, static_cast<int32_t>(i), out[written]))
            return VISE_ERR_INTERNAL;
        ++written;
    }
    out_count = written;
    return VISE_OK;
}

vise_status_t TimeCycleManager::list_active_modifiers(vise_timecycle_active_entry_v1* out,
                                                      uint32_t cap,
                                                      uint32_t& out_count) noexcept
{
    out_count = 0u;
    if (cap > 0u && out == nullptr)
        return VISE_ERR_INVALID_ARG;
    if (!is_available())
        return VISE_ERR_UNAVAILABLE;

    std::lock_guard<std::mutex> lock(mutex_);
    const uint32_t total = static_cast<uint32_t>(last_active_snapshot_.size());
    if (cap == 0u) {
        out_count = total;
        return VISE_OK;
    }
    const uint32_t n = (std::min)(total, cap);
    for (uint32_t i = 0u; i < n; ++i)
        out[i] = last_active_snapshot_[i];
    out_count = n;
    return VISE_OK;
}

vise_status_t TimeCycleManager::get_var(uint32_t var_hash,
                                        const char* name_or_null,
                                        vise_timecycle_var_info_v1& out) noexcept
{
    if (out.size < sizeof(vise_timecycle_var_info_v1))
        return VISE_ERR_INVALID_ARG;
    uint32_t hash = var_hash;
    if (hash == 0u && name_or_null != nullptr && name_or_null[0] != '\0')
        hash = resolve_timecycle_var_hash(name_or_null);
    if (hash == 0u)
        return VISE_ERR_INVALID_ARG;
    if (!is_available())
        return VISE_ERR_UNAVAILABLE;

    std::lock_guard<std::mutex> lock(mutex_);
    if (!attached_ || faulted_.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;

    uint32_t index = 0u;
    uint32_t blend_type = 0u;
    float default_val = 0.0f;
    if (!resolve_var_index_unlocked(hash, index, blend_type, default_val))
        return faulted_.load(std::memory_order_acquire) ? VISE_ERR_INTERNAL : VISE_ERR_NOT_FOUND;

    float frame_val = 0.0f;
    if (!read_mem("get_var_frame",
                  binding_.frame_vars_addr + static_cast<uintptr_t>(index) * sizeof(float),
                  &frame_val, sizeof(frame_val))) {
        return VISE_ERR_INTERNAL;
    }

    vise_timecycle_var_info_v1 info{};
    info.size = sizeof(info);
    info.name_hash = hash;
    info.index = index;
    info.blend_type = blend_type;
    info.default_value = default_val;
    info.game_value = frame_val;
    info.effective_value = frame_val;
    info.overridden = 0u;

    for (const auto& sample : last_var_samples_) {
        if (sample.index == index) {
            info.game_value = sample.game_value;
            info.effective_value = sample.effective_value;
            info.overridden = sample.overridden ? 1u : 0u;
            break;
        }
    }

    out = info;
    return VISE_OK;
}

// ---------------------------------------------------------------------------
// Layered per-owner modifier stack & variable override management
// ---------------------------------------------------------------------------

vise_status_t TimeCycleManager::push_modifier(uint64_t owner_tag,
                                              const vise_timecycle_modifier_push_v1& req,
                                              std::string* out_error)
{
    if (req.size < sizeof(vise_timecycle_modifier_push_v1)) {
        set_error(out_error, "request size too small");
        return VISE_ERR_INVALID_ARG;
    }
    std::string_view id_sv;
    if (!valid_cstr_layer_id(req.id, id_sv)) {
        set_error(out_error, "invalid layer id");
        return VISE_ERR_INVALID_ARG;
    }
    uint32_t hash = req.modifier_hash;
    if (hash == 0u && req.modifier_name != nullptr && req.modifier_name[0] != '\0') {
        const std::string_view sv(req.modifier_name);
        uint32_t hex_val = 0u;
        hash = parse_hex_u32(sv, hex_val) ? hex_val : timecycle_joaat(sv);
    }
    if (hash == 0u) {
        set_error(out_error, "missing modifier hash or name");
        return VISE_ERR_INVALID_ARG;
    }
    if (!std::isfinite(req.strength) || req.strength < 0.0f ||
        req.strength > kTimeCycleMaxModifierStrength) {
        set_error(out_error, "strength must be finite and in [0, 10]");
        return VISE_ERR_INVALID_ARG;
    }
    if (!std::isfinite(req.fade_seconds) || req.fade_seconds < 0.0f ||
        req.fade_seconds > kTimeCycleMaxFadeSeconds) {
        set_error(out_error, "fade_seconds must be finite and in [0, 3600]");
        return VISE_ERR_INVALID_ARG;
    }
    if (req.priority < -1) {
        set_error(out_error, "priority must be >= -1");
        return VISE_ERR_INVALID_ARG;
    }

    std::lock_guard<std::mutex> lock(mutex_);
    if (shutting_down_.load(std::memory_order_acquire) ||
        faulted_.load(std::memory_order_acquire)) {
        set_error(out_error, "TimeCycleManager unavailable");
        return VISE_ERR_UNAVAILABLE;
    }

    if (attached_ && !synthetic_) {
        if (!ensure_hook_installed_locked(out_error))
            return VISE_ERR_UNAVAILABLE;
    }

    for (auto& layer : modifier_layers_) {
        if (layer.owner_tag == owner_tag && layer.id == id_sv) {
            layer.modifier_hash = hash;
            layer.priority = req.priority;
            layer.layer_order = req.layer_order;
            layer.target_strength = req.strength;
            layer.removing = false;
            if (req.fade_seconds <= 0.0f) {
                layer.current_strength = req.strength;
                layer.fade_rate = 0.0f;
            } else {
                const float delta = std::fabs(req.strength - layer.current_strength);
                layer.fade_rate = delta > 0.0f ? (delta / req.fade_seconds) : 0.0f;
            }
            return VISE_OK;
        }
    }

    if (modifier_layers_.size() >= kTimeCycleMaxViseModifiers) {
        set_error(out_error, "maximum VISE modifier layers reached");
        return VISE_ERR_OUT_OF_MEMORY;
    }

    ModifierLayer layer{};
    layer.owner_tag = owner_tag;
    layer.seq = next_seq_++;
    layer.id.assign(id_sv);
    layer.modifier_hash = hash;
    layer.priority = req.priority;
    layer.layer_order = req.layer_order;
    layer.target_strength = req.strength;
    if (req.fade_seconds <= 0.0f) {
        layer.current_strength = req.strength;
        layer.fade_rate = 0.0f;
    } else {
        layer.current_strength = 0.0f;
        layer.fade_rate = req.strength / req.fade_seconds;
    }
    modifier_layers_.push_back(std::move(layer));
    return VISE_OK;
}

vise_status_t TimeCycleManager::remove_modifier(uint64_t owner_tag,
                                                const char* id,
                                                float fade_out_seconds) noexcept
{
    std::string_view id_sv;
    if (!valid_cstr_layer_id(id, id_sv))
        return VISE_ERR_INVALID_ARG;
    if (!std::isfinite(fade_out_seconds) || fade_out_seconds < 0.0f ||
        fade_out_seconds > kTimeCycleMaxFadeSeconds) {
        return VISE_ERR_INVALID_ARG;
    }

    std::lock_guard<std::mutex> lock(mutex_);
    for (auto it = modifier_layers_.begin(); it != modifier_layers_.end(); ++it) {
        if (it->owner_tag == owner_tag && it->id == id_sv) {
            if (fade_out_seconds <= 0.0f || it->current_strength <= 0.0f) {
                modifier_layers_.erase(it);
            } else {
                it->target_strength = 0.0f;
                it->fade_rate = it->current_strength / fade_out_seconds;
                it->removing = true;
            }
            return VISE_OK;
        }
    }
    return VISE_ERR_NOT_FOUND;
}

vise_status_t TimeCycleManager::set_var_override(uint64_t owner_tag,
                                                 const vise_timecycle_var_override_v1& req,
                                                 std::string* out_error)
{
    if (req.size < sizeof(vise_timecycle_var_override_v1)) {
        set_error(out_error, "request size too small");
        return VISE_ERR_INVALID_ARG;
    }
    std::string_view id_sv;
    if (!valid_cstr_layer_id(req.id, id_sv)) {
        set_error(out_error, "invalid override layer id");
        return VISE_ERR_INVALID_ARG;
    }
    uint32_t hash = req.var_hash;
    if (hash == 0u && req.var_name != nullptr && req.var_name[0] != '\0')
        hash = resolve_timecycle_var_hash(req.var_name);
    if (hash == 0u) {
        set_error(out_error, "missing variable hash or name");
        return VISE_ERR_INVALID_ARG;
    }
    if (!std::isfinite(req.value)) {
        set_error(out_error, "override value must be finite");
        return VISE_ERR_INVALID_ARG;
    }
    if (!std::isfinite(req.alpha) || req.alpha < 0.0f || req.alpha > 1.0f) {
        set_error(out_error, "alpha must be finite and in [0, 1]");
        return VISE_ERR_INVALID_ARG;
    }
    if (!std::isfinite(req.fade_seconds) || req.fade_seconds < 0.0f ||
        req.fade_seconds > kTimeCycleMaxFadeSeconds) {
        set_error(out_error, "fade_seconds must be finite and in [0, 3600]");
        return VISE_ERR_INVALID_ARG;
    }
    if (!valid_blend_mode(req.blend_mode)) {
        set_error(out_error, "invalid blend_mode");
        return VISE_ERR_INVALID_ARG;
    }

    std::lock_guard<std::mutex> lock(mutex_);
    if (shutting_down_.load(std::memory_order_acquire) ||
        faulted_.load(std::memory_order_acquire)) {
        set_error(out_error, "TimeCycleManager unavailable");
        return VISE_ERR_UNAVAILABLE;
    }

    if (attached_ && !synthetic_) {
        if (!ensure_hook_installed_locked(out_error))
            return VISE_ERR_UNAVAILABLE;
    }

    for (auto& ov : var_overrides_) {
        if (ov.owner_tag == owner_tag && ov.id == id_sv && ov.var_hash == hash) {
            ov.value = req.value;
            ov.blend_mode = req.blend_mode;
            ov.priority = req.priority;
            ov.target_alpha = req.alpha;
            ov.removing = false;
            if (req.fade_seconds <= 0.0f) {
                ov.current_alpha = req.alpha;
                ov.fade_rate = 0.0f;
            } else {
                const float delta = std::fabs(req.alpha - ov.current_alpha);
                ov.fade_rate = delta > 0.0f ? (delta / req.fade_seconds) : 0.0f;
            }
            return VISE_OK;
        }
    }

    if (var_overrides_.size() >= kTimeCycleMaxViseVarOverrides) {
        set_error(out_error, "maximum VISE variable overrides reached");
        return VISE_ERR_OUT_OF_MEMORY;
    }

    VarOverrideLayer ov{};
    ov.owner_tag = owner_tag;
    ov.seq = next_seq_++;
    ov.id.assign(id_sv);
    ov.var_hash = hash;
    ov.value = req.value;
    ov.blend_mode = req.blend_mode;
    ov.priority = req.priority;
    ov.target_alpha = req.alpha;
    if (req.fade_seconds <= 0.0f) {
        ov.current_alpha = req.alpha;
        ov.fade_rate = 0.0f;
    } else {
        ov.current_alpha = 0.0f;
        ov.fade_rate = req.alpha / req.fade_seconds;
    }
    var_overrides_.push_back(std::move(ov));
    return VISE_OK;
}

vise_status_t TimeCycleManager::remove_var_override(uint64_t owner_tag,
                                                    const char* id,
                                                    uint32_t var_hash,
                                                    const char* var_name_or_null,
                                                    float fade_out_seconds) noexcept
{
    std::string_view id_sv;
    if (!valid_cstr_layer_id(id, id_sv))
        return VISE_ERR_INVALID_ARG;
    if (!std::isfinite(fade_out_seconds) || fade_out_seconds < 0.0f ||
        fade_out_seconds > kTimeCycleMaxFadeSeconds) {
        return VISE_ERR_INVALID_ARG;
    }

    uint32_t target_hash = var_hash;
    if (target_hash == 0u && var_name_or_null != nullptr && var_name_or_null[0] != '\0')
        target_hash = resolve_timecycle_var_hash(var_name_or_null);

    std::lock_guard<std::mutex> lock(mutex_);
    bool matched = false;
    for (auto it = var_overrides_.begin(); it != var_overrides_.end();) {
        const bool same_layer = (it->owner_tag == owner_tag && it->id == id_sv);
        const bool same_var = (target_hash == 0u || it->var_hash == target_hash);
        if (same_layer && same_var) {
            matched = true;
            if (fade_out_seconds <= 0.0f || it->current_alpha <= 0.0f) {
                it = var_overrides_.erase(it);
                continue;
            }
            it->target_alpha = 0.0f;
            it->fade_rate = it->current_alpha / fade_out_seconds;
            it->removing = true;
        }
        ++it;
    }
    return matched ? VISE_OK : VISE_ERR_NOT_FOUND;
}

vise_status_t TimeCycleManager::apply_preset(uint64_t owner_tag,
                                             const TimeCyclePreset& preset,
                                             float fade_seconds_override,
                                             std::string* out_error)
{
    if (!valid_layer_id(preset.id)) {
        set_error(out_error, "invalid preset id");
        return VISE_ERR_INVALID_ARG;
    }
    if (preset.modifiers.empty() && preset.vars.empty()) {
        set_error(out_error, "preset has no modifiers or vars");
        return VISE_ERR_INVALID_ARG;
    }
    const float fade = (fade_seconds_override >= 0.0f) ? fade_seconds_override : preset.fade_in;
    if (!std::isfinite(fade) || fade < 0.0f || fade > kTimeCycleMaxFadeSeconds) {
        set_error(out_error, "invalid fade duration");
        return VISE_ERR_INVALID_ARG;
    }

    // Validate capacity upfront so a preset applies transactionally (all-or-nothing).
    std::vector<vise_timecycle_modifier_push_v1> mod_reqs;
    mod_reqs.reserve(preset.modifiers.size());
    for (std::size_t i = 0u; i < preset.modifiers.size(); ++i) {
        const auto& m = preset.modifiers[i];
        vise_timecycle_modifier_push_v1 req{};
        req.size = sizeof(req);
        req.modifier_hash = m.hash;
        req.strength = m.strength;
        req.fade_seconds = fade;
        req.priority = m.priority;
        req.layer_order = m.layer_order;
        const std::string lid = make_indexed_layer_id(preset.id, i, preset.modifiers.size());
        copy_cstr_truncated(req.id, sizeof(req.id), lid);
        mod_reqs.push_back(req);
    }

    std::vector<vise_timecycle_var_override_v1> var_reqs;
    var_reqs.reserve(preset.vars.size());
    for (const auto& v : preset.vars) {
        vise_timecycle_var_override_v1 req{};
        req.size = sizeof(req);
        req.var_hash = v.hash;
        req.value = v.value;
        req.alpha = v.alpha;
        req.fade_seconds = fade;
        req.blend_mode = v.blend_mode;
        req.priority = v.has_priority ? v.priority : preset.priority;
        copy_cstr_truncated(req.id, sizeof(req.id), preset.id);
        var_reqs.push_back(req);
    }

    {
        std::lock_guard<std::mutex> lock(mutex_);
        if (shutting_down_.load(std::memory_order_acquire) ||
            faulted_.load(std::memory_order_acquire)) {
            set_error(out_error, "TimeCycleManager unavailable");
            return VISE_ERR_UNAVAILABLE;
        }
        // Count how many new modifier & var slots would be added.
        std::size_t new_mods = 0u;
        for (const auto& req : mod_reqs) {
            const bool exists = std::any_of(
                modifier_layers_.begin(), modifier_layers_.end(),
                [&](const ModifierLayer& l) {
                    return l.owner_tag == owner_tag && l.id == req.id;
                });
            if (!exists)
                ++new_mods;
        }
        if (modifier_layers_.size() + new_mods > kTimeCycleMaxViseModifiers) {
            set_error(out_error, "preset exceeds modifier layer capacity");
            return VISE_ERR_OUT_OF_MEMORY;
        }
        std::size_t new_vars = 0u;
        for (const auto& req : var_reqs) {
            const bool exists = std::any_of(
                var_overrides_.begin(), var_overrides_.end(),
                [&](const VarOverrideLayer& o) {
                    return o.owner_tag == owner_tag && o.id == req.id && o.var_hash == req.var_hash;
                });
            if (!exists)
                ++new_vars;
        }
        if (var_overrides_.size() + new_vars > kTimeCycleMaxViseVarOverrides) {
            set_error(out_error, "preset exceeds variable override capacity");
            return VISE_ERR_OUT_OF_MEMORY;
        }
    }

    for (const auto& req : mod_reqs) {
        const vise_status_t st = push_modifier(owner_tag, req, out_error);
        if (st != VISE_OK)
            return st;
    }
    for (const auto& req : var_reqs) {
        const vise_status_t st = set_var_override(owner_tag, req, out_error);
        if (st != VISE_OK)
            return st;
    }
    return VISE_OK;
}

vise_status_t TimeCycleManager::apply_preset_json(uint64_t owner_tag,
                                                  std::string_view json,
                                                  float fade_seconds_override,
                                                  std::string* out_error)
{
    TimeCyclePreset preset{};
    std::string parse_err;
    if (!parse_timecycle_preset_json(json, preset, parse_err)) {
        set_error(out_error, parse_err);
        return VISE_ERR_INVALID_ARG;
    }
    return apply_preset(owner_tag, preset, fade_seconds_override, out_error);
}

uint32_t TimeCycleManager::clear_owner(uint64_t owner_tag) noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    uint32_t removed = 0u;
    const auto old_mods = modifier_layers_.size();
    std::erase_if(modifier_layers_,
                  [owner_tag](const ModifierLayer& l) { return l.owner_tag == owner_tag; });
    removed += static_cast<uint32_t>(old_mods - modifier_layers_.size());

    const auto old_vars = var_overrides_.size();
    std::erase_if(var_overrides_,
                  [owner_tag](const VarOverrideLayer& o) { return o.owner_tag == owner_tag; });
    removed += static_cast<uint32_t>(old_vars - var_overrides_.size());

    if (owner_tag == 0u)
        declarative_preset_ids_.clear();

    return removed;
}

vise_status_t TimeCycleManager::get_stats(vise_timecycle_stats_v1& out) noexcept
{
    if (out.size < sizeof(vise_timecycle_stats_v1))
        return VISE_ERR_INVALID_ARG;

    vise_timecycle_stats_v1 st{};
    st.size = sizeof(st);

    std::lock_guard<std::mutex> lock(mutex_);
    st.active_game_modifiers = last_active_game_count_;
    st.active_vise_modifiers = static_cast<uint32_t>(modifier_layers_.size());
    st.active_var_overrides = static_cast<uint32_t>(var_overrides_.size());
    st.declarative_presets = static_cast<uint32_t>(declarative_preset_ids_.size());
    st.hook_installed = hook_installed_.load(std::memory_order_acquire) ? 1u : 0u;
    st.frames_processed = frames_processed_.load(std::memory_order_relaxed);
    st.modifiers_pushed = modifiers_pushed_.load(std::memory_order_relaxed);
    st.var_writes = var_writes_.load(std::memory_order_relaxed);
    st.faults = faults_.load(std::memory_order_relaxed);

    if (attached_ && !faulted_.load(std::memory_order_acquire)) {
        uint16_t mod_cnt = 0u;
        if (read_mem("stats_mod_cnt", binding_.singleton_addr + kTcOffModifiersCount,
                     &mod_cnt, sizeof(mod_cnt)) &&
            mod_cnt <= kTimeCycleMaxModifiersBound) {
            st.loaded_modifiers = mod_cnt;
        }
        uint16_t var_cnt = 0u;
        if (binding_.var_name_map_cnt_addr >= kMinValidPtr &&
            read_mem("stats_var_cnt", binding_.var_name_map_cnt_addr,
                     &var_cnt, sizeof(var_cnt)) &&
            var_cnt <= kTimeCycleMaxVarsBound) {
            st.loaded_vars = var_cnt;
        } else {
            st.loaded_vars = binding_.var_info_count;
        }
    }

    out = st;
    return VISE_OK;
}

// ---------------------------------------------------------------------------
// Declarative mods/timecycle/ & package "timecycle" manifest scanner
// ---------------------------------------------------------------------------

TimeCycleScanReport TimeCycleManager::scan_and_load(const std::filesystem::path& runner_root,
                                                    const std::filesystem::path& packages_root)
{
    TimeCycleScanReport report{};

    struct Candidate {
        int64_t load_order = 0;
        std::string sort_key;
        std::filesystem::path path;
        std::string fallback_id;
    };
    std::vector<Candidate> candidates;

    // 1. Loose presets in `<runner_root>/mods/timecycle/*.timecycle.json`.
    const std::filesystem::path loose_dir = mod_package::loose_folder(runner_root, "timecycle");
    std::error_code ec;
    if (std::filesystem::exists(loose_dir, ec) && !ec &&
        std::filesystem::is_directory(loose_dir, ec) && !ec &&
        !mod_package::is_link_or_reparse_point(loose_dir)) {
        for (std::filesystem::directory_iterator it(loose_dir, ec), end; it != end && !ec;
             it.increment(ec)) {
            const auto& entry = *it;
            const std::string fname = mod_package::detail::path_to_utf8(entry.path().filename());
            if (!ends_with_ci(fname, ".timecycle.json"))
                continue;
            std::string reason;
            if (!mod_package::contained_regular_file(entry.path(), loose_dir, reason)) {
                report.issues.push_back({mod_package::detail::path_to_utf8(entry.path()), reason});
                continue;
            }
            const std::string stem = fname.substr(0u, fname.size() - std::strlen(".timecycle.json"));
            candidates.push_back({0, "0:" + fname, entry.path(), stem});
        }
    }

    // 2. Package-declared presets in `<packages_root>/<id>/vise.mod.json` ("timecycle": [...]).
    if (!packages_root.empty() && std::filesystem::exists(packages_root, ec) && !ec &&
        std::filesystem::is_directory(packages_root, ec) && !ec &&
        !mod_package::is_link_or_reparse_point(packages_root)) {
        std::vector<std::filesystem::path> pkg_dirs;
        for (std::filesystem::directory_iterator it(packages_root, ec), end; it != end && !ec;
             it.increment(ec)) {
            const auto& entry = *it;
            if (!entry.is_directory(ec) || ec)
                continue;
            const std::string dname = mod_package::detail::path_to_utf8(entry.path().filename());
            if (dname == ".disabled" || dname.starts_with('.'))
                continue;
            if (mod_package::is_link_or_reparse_point(entry.path()))
                continue;
            pkg_dirs.push_back(entry.path());
        }
        std::sort(pkg_dirs.begin(), pkg_dirs.end());

        for (const auto& pkg_dir : pkg_dirs) {
            const std::filesystem::path manifest_path = pkg_dir / "vise.mod.json";
            std::string reason;
            if (!mod_package::contained_regular_file(manifest_path, pkg_dir, reason))
                continue;
            std::string mjson;
            if (!read_file_capped(manifest_path, mod_package::max_manifest_bytes, mjson, reason)) {
                report.issues.push_back({mod_package::detail::path_to_utf8(manifest_path), reason});
                continue;
            }
            StrictJsonValue mroot;
            StrictJsonParser mparser(mjson, kTimeCycleMaxJsonDepth);
            if (!mparser.parse(mroot, reason) || mroot.type != StrictJsonValue::Type::object) {
                report.issues.push_back({mod_package::detail::path_to_utf8(manifest_path), reason});
                continue;
            }
            const auto* tc_field = find_member(mroot, "timecycle");
            if (tc_field == nullptr)
                continue;
            if (tc_field->type != StrictJsonValue::Type::array) {
                report.issues.push_back({mod_package::detail::path_to_utf8(manifest_path),
                                         "'timecycle' manifest field must be an array"});
                continue;
            }
            if (tc_field->array.size() > kMaxTimecycleFilesPerPackage) {
                report.issues.push_back({mod_package::detail::path_to_utf8(manifest_path),
                                         "'timecycle' array exceeds max package limit"});
                continue;
            }
            int64_t load_order = 0;
            if (const auto* lo = find_member(mroot, "load_order")) {
                int32_t lo32 = 0;
                if (parse_json_i32(*lo, lo32))
                    load_order = lo32;
            }
            const std::string pkg_id = mod_package::detail::path_to_utf8(pkg_dir.filename());
            for (const auto& item : tc_field->array) {
                if (item.type != StrictJsonValue::Type::string) {
                    report.issues.push_back({pkg_id, "'timecycle' entry must be a string path"});
                    continue;
                }
                if (!validate_timecycle_relative_path(item.text, &reason)) {
                    report.issues.push_back({pkg_id + "/" + item.text, reason});
                    continue;
                }
                const std::filesystem::path full =
                    pkg_dir / mod_package::detail::path_from_utf8(item.text);
                if (!mod_package::contained_regular_file(full, pkg_dir, reason)) {
                    report.issues.push_back({pkg_id + "/" + item.text, reason});
                    continue;
                }
                candidates.push_back({load_order, "1:" + pkg_id + "/" + item.text, full, pkg_id});
            }
        }
    }

    std::sort(candidates.begin(), candidates.end(), [](const Candidate& a, const Candidate& b) {
        if (a.load_order != b.load_order)
            return a.load_order < b.load_order;
        return a.sort_key < b.sort_key;
    });

    std::set<std::string> seen_ids;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        for (const auto& id : declarative_preset_ids_)
            seen_ids.insert(id);
    }

    for (const auto& cand : candidates) {
        std::string content;
        std::string err;
        const std::string src_utf8 = mod_package::detail::path_to_utf8(cand.path);
        if (!read_file_capped(cand.path, kTimeCycleMaxJsonBytes, content, err)) {
            report.issues.push_back({src_utf8, err});
            continue;
        }
        TimeCyclePreset preset{};
        if (!parse_timecycle_preset_json(content, preset, err, cand.fallback_id)) {
            report.issues.push_back({src_utf8, err});
            continue;
        }
        preset.source_path = src_utf8;
        if (!preset.enabled) {
            ++report.skipped_disabled;
            continue;
        }
        if (!seen_ids.insert(preset.id).second) {
            ++report.skipped_duplicates;
            continue;
        }
        const vise_status_t st = apply_preset(0u, preset, -1.0f, &err);
        if (st != VISE_OK) {
            report.issues.push_back({src_utf8, err.empty() ? "failed to activate preset" : err});
            seen_ids.erase(preset.id);
            continue;
        }
        {
            std::lock_guard<std::mutex> lock(mutex_);
            declarative_preset_ids_.push_back(preset.id);
        }
        ++report.loaded_presets;
    }

    return report;
}

// ---------------------------------------------------------------------------
// Per-frame execution cycle (0x00494CA0 pre-apply -> original -> post-apply)
// ---------------------------------------------------------------------------

void TimeCycleManager::run_frame_cycle(void (*original_apply)(void* user),
                                       void* original_user,
                                       float dt_override) noexcept
{
    InFlightScope scope(in_flight_);
    if (!attached_ || shutting_down_.load(std::memory_order_acquire) ||
        faulted_.load(std::memory_order_acquire)) {
        if (original_apply != nullptr)
            original_apply(original_user);
        return;
    }

    const float dt = read_frame_dt_unlocked(dt_override);

    struct ResolvedModPush {
        uint32_t modifier_hash = 0u;
        float    strength = 0.0f;
        int32_t  priority = -1;
        int32_t  layer_order = 0;
        uint64_t seq = 0u;
    };
    struct ResolvedVarLayer {
        uint32_t var_hash = 0u;
        float    value = 0.0f;
        float    alpha = 0.0f;
        uint32_t blend_mode = VISE_TC_BLEND_REPLACE;
        int32_t  priority = 0;
        uint64_t seq = 0u;
    };

    std::vector<ResolvedModPush> mod_pushes;
    std::vector<ResolvedVarLayer> var_layers;
    TimeCyclePushModFn push_fn = nullptr;
    void* push_user = nullptr;

    // Phase 1: advance smooth fade transitions & snapshot active VISE layers under lock.
    {
        std::lock_guard<std::mutex> lock(mutex_);
        push_fn = binding_.push_active_modifier;
        push_user = binding_.callback_user;

        for (auto it = modifier_layers_.begin(); it != modifier_layers_.end();) {
            if (it->fade_rate > 0.0f && dt > 0.0f) {
                const float step = it->fade_rate * dt;
                if (it->current_strength < it->target_strength) {
                    it->current_strength =
                        (std::min)(it->target_strength, it->current_strength + step);
                } else if (it->current_strength > it->target_strength) {
                    it->current_strength =
                        (std::max)(it->target_strength, it->current_strength - step);
                }
                if (it->current_strength == it->target_strength)
                    it->fade_rate = 0.0f;
            }
            if (it->removing && it->current_strength <= 0.0f) {
                it = modifier_layers_.erase(it);
                continue;
            }
            if (it->current_strength > 0.0f) {
                mod_pushes.push_back({it->modifier_hash, it->current_strength, it->priority,
                                      it->layer_order, it->seq});
            }
            ++it;
        }

        for (auto it = var_overrides_.begin(); it != var_overrides_.end();) {
            if (it->fade_rate > 0.0f && dt > 0.0f) {
                const float step = it->fade_rate * dt;
                if (it->current_alpha < it->target_alpha) {
                    it->current_alpha = (std::min)(it->target_alpha, it->current_alpha + step);
                } else if (it->current_alpha > it->target_alpha) {
                    it->current_alpha = (std::max)(it->target_alpha, it->current_alpha - step);
                }
                if (it->current_alpha == it->target_alpha)
                    it->fade_rate = 0.0f;
            }
            if (it->removing && it->current_alpha <= 0.0f) {
                it = var_overrides_.erase(it);
                continue;
            }
            if (it->current_alpha > 0.0f) {
                var_layers.push_back({it->var_hash, it->value, it->current_alpha,
                                      it->blend_mode, it->priority, it->seq});
            }
            ++it;
        }
    }

    std::sort(mod_pushes.begin(), mod_pushes.end(),
              [](const ResolvedModPush& a, const ResolvedModPush& b) {
                  if (a.layer_order != b.layer_order)
                      return a.layer_order < b.layer_order;
                  return a.seq < b.seq;
              });

    std::sort(var_layers.begin(), var_layers.end(),
              [](const ResolvedVarLayer& a, const ResolvedVarLayer& b) {
                  if (a.priority != b.priority)
                      return a.priority < b.priority;
                  return a.seq < b.seq;
              });

    // Phase 2 (Pre-Apply): snapshot game active modifier queues BEFORE 0x00494CA0 clears them,
    // and push VISE's modifier layers into RAGE's native active stack.
    std::vector<vise_timecycle_active_entry_v1> frame_active;
    uint32_t game_active_count = 0u;
    if (!faulted_.load(std::memory_order_acquire)) {
        capture_active_queue_unlocked(binding_.singleton_addr + kTcOffActiveMainPtr,
                                      binding_.singleton_addr + kTcOffActiveMainCount,
                                      1u, frame_active);
        capture_active_queue_unlocked(binding_.singleton_addr + kTcOffActiveExtraPtr,
                                      binding_.singleton_addr + kTcOffActiveExtraCount,
                                      0u, frame_active);
        game_active_count = static_cast<uint32_t>(frame_active.size());

        for (const auto& mp : mod_pushes) {
            if (faulted_.load(std::memory_order_acquire))
                break;
            uintptr_t mod_ptr = 0u;
            int32_t mod_idx = -1;
            if (!resolve_modifier_ptr_unlocked(mp.modifier_hash, mod_ptr, mod_idx))
                continue;

            uint32_t mhash = mp.modifier_hash;
            uint32_t mflags = 0u;
            int32_t native_prio = 0;
            (void)read_mem("push_mod_hash", mod_ptr + kTcModOffNameHash, &mhash, sizeof(mhash));
            (void)read_mem("push_mod_flags", mod_ptr + kTcModOffFlags, &mflags, sizeof(mflags));
            (void)read_mem("push_mod_prio", mod_ptr + kTcModOffPriority, &native_prio,
                           sizeof(native_prio));

            if ((mflags & kTcModFlagDisabled) != 0u)
                continue;

            if (push_fn != nullptr) {
                PushModCallArgs call{push_fn, mod_ptr, mp.strength, mp.priority, push_user};
                const FaultReport report = invoke_guarded(push_mod_call_thunk, &call);
                if (report.faulted) {
                    record_fault("push_active_modifier", mod_ptr, report);
                    break;
                }
                modifiers_pushed_.fetch_add(1u, std::memory_order_relaxed);
            }

            if (frame_active.size() < kTimeCycleMaxActiveSnapshot) {
                vise_timecycle_active_entry_v1 entry{};
                entry.size = sizeof(entry);
                entry.name_hash = (mhash != 0u) ? mhash : mp.modifier_hash;
                entry.modifier_index = mod_idx;
                entry.strength = mp.strength;
                entry.priority = (mp.priority == -1) ? native_prio : mp.priority;
                entry.flags = mflags;
                entry.pass = ((mflags & kTcModFlagExtraPass) != 0u) ? 0u : 1u;
                entry.is_vise_layer = 1u;
                frame_active.push_back(entry);
            }
        }
    }

    // Phase 3: run game's ApplyQueuedModifiersAndClear (0x00494CA0).
    if (original_apply != nullptr)
        original_apply(original_user);

    // Phase 4 (Post-Apply): capture post-modifier game floats and composite layered var overrides.
    std::vector<CapturedVarSample> samples;
    if (!faulted_.load(std::memory_order_acquire) && !var_layers.empty()) {
        struct ResolvedIndexedOverride {
            uint32_t index = 0u;
            float    value = 0.0f;
            float    alpha = 0.0f;
            uint32_t blend_mode = VISE_TC_BLEND_REPLACE;
        };

        std::vector<ResolvedIndexedOverride> resolved;
        resolved.reserve(var_layers.size());
        for (const auto& vl : var_layers) {
            uint32_t idx = 0u;
            uint32_t bt = 0u;
            float dv = 0.0f;
            if (resolve_var_index_unlocked(vl.var_hash, idx, bt, dv) &&
                idx < binding_.frame_var_capacity) {
                resolved.push_back({idx, vl.value, vl.alpha, vl.blend_mode});
            }
            if (faulted_.load(std::memory_order_acquire))
                break;
        }

        // Preserve priority/seq order per unique variable index while computing final blend.
        for (const auto& ov : resolved) {
            if (faulted_.load(std::memory_order_acquire))
                break;
            CapturedVarSample* sample = nullptr;
            for (auto& existing : samples) {
                if (existing.index == ov.index) {
                    sample = &existing;
                    break;
                }
            }
            if (sample == nullptr) {
                float game_val = 0.0f;
                const uintptr_t cell_addr =
                    binding_.frame_vars_addr + static_cast<uintptr_t>(ov.index) * sizeof(float);
                if (!read_mem("frame_var_read", cell_addr, &game_val, sizeof(game_val)))
                    break;
                samples.push_back({ov.index, game_val, game_val, false});
                sample = &samples.back();
            }
            sample->effective_value = apply_timecycle_var_blend(
                sample->effective_value, ov.value, ov.alpha, ov.blend_mode);
            sample->overridden = true;
        }

        for (const auto& sample : samples) {
            if (faulted_.load(std::memory_order_acquire))
                break;
            if (!sample.overridden || !std::isfinite(sample.effective_value))
                continue;
            const uintptr_t cell_addr =
                binding_.frame_vars_addr + static_cast<uintptr_t>(sample.index) * sizeof(float);
            if (write_mem("frame_var_write", cell_addr, &sample.effective_value, sizeof(float)))
                var_writes_.fetch_add(1u, std::memory_order_relaxed);
        }
    }

    // Phase 5: publish frame snapshots under lock.
    {
        std::lock_guard<std::mutex> lock(mutex_);
        last_active_snapshot_ = std::move(frame_active);
        last_active_game_count_ = game_active_count;
        last_var_samples_ = std::move(samples);
    }
    frames_processed_.fetch_add(1u, std::memory_order_relaxed);
}

void TimeCycleManager::on_live_apply_queued() noexcept
{
#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
    InFlightScope scope(in_flight_);
    void* const orig = apply_original_.load(std::memory_order_acquire);
    if (shutting_down_.load(std::memory_order_acquire) ||
        faulted_.load(std::memory_order_acquire)) {
        live_apply_original_thunk(orig);
        return;
    }
    run_frame_cycle(&live_apply_original_thunk, orig, -1.0f);
#endif
}

// ---------------------------------------------------------------------------
// C-ABI v1 export & process-wide singleton
// ---------------------------------------------------------------------------

vise_timecycle_api_v1 TimeCycleManager::api() noexcept
{
    vise_timecycle_api_v1 table{};
    table.size = sizeof(vise_timecycle_api_v1);
    table.version = VISE_TIMECYCLE_API_VERSION;
    table.ctx = this;
    table.is_available = &api_is_available;
    table.status = &api_status;
    table.get_script_state = &api_get_script_state;
    table.find_modifier = &api_find_modifier;
    table.list_modifiers = &api_list_modifiers;
    table.list_active_modifiers = &api_list_active_modifiers;
    table.get_var = &api_get_var;
    table.push_modifier = &api_push_modifier;
    table.remove_modifier = &api_remove_modifier;
    table.set_var_override = &api_set_var_override;
    table.remove_var_override = &api_remove_var_override;
    table.apply_preset_json = &api_apply_preset_json;
    table.clear_owner = &api_clear_owner;
    table.stats = &api_stats;
    return table;
}

int TimeCycleManager::copy_api(void* out_api, uint32_t api_size) noexcept
{
    constexpr uint32_t kMinHeaderSize =
        static_cast<uint32_t>(offsetof(vise_timecycle_api_v1, is_available));
    if (out_api == nullptr || api_size < kMinHeaderSize)
        return 0;
    const vise_timecycle_api_v1 full = api();
    const uint32_t to_copy =
        (std::min)(api_size, static_cast<uint32_t>(sizeof(vise_timecycle_api_v1)));
    std::memcpy(out_api, &full, to_copy);
    std::memcpy(out_api, &to_copy, sizeof(to_copy));
    return 1;
}

TimeCycleManager& timecycle_manager() noexcept
{
    // Immortal singleton on process exit so DLL_PROCESS_DETACH never acquires
    // locks or suspends threads under the OS loader lock. Explicit shutdown()
    // runs on the core worker teardown path.
    static auto* instance = new TimeCycleManager();
    return *instance;
}

} // namespace vise::core
