#include "console_engine.hpp"

#include <vise/native_registry.hpp>
#include <vise_game.hpp>

#include <algorithm>
#include <array>
#include <charconv>
#include <cmath>
#include <iomanip>
#include <sstream>
#include <stdexcept>
#include <utility>

namespace vise::console {
namespace {
using namespace std::string_view_literals;
using Error = std::runtime_error;
namespace fs = std::filesystem;

std::string upper(std::string_view text)
{
    std::string result(text);
    for (char& c : result)
        if (c >= 'a' && c <= 'z')
            c = static_cast<char>(c - 'a' + 'A');
    return result;
}

std::string hex(uint64_t value, int width = 16)
{
    std::ostringstream s;
    s << "0x" << std::uppercase << std::hex << std::setfill('0') << std::setw(width) << value;
    return s.str();
}

std::string result(uint64_t value)
{
    std::ostringstream s;
    s << hex(value) << " (i64=" << std::bit_cast<int64_t>(value)
      << ", f32=" << std::bit_cast<float>(static_cast<uint32_t>(value)) << ')';
    return s.str();
}

template<class T>
T number(std::string_view text, int base = 10)
{
    if (text.empty())
        throw Error("missing number");
    T value{};
    if constexpr (std::is_floating_point_v<T>) {
        std::istringstream input{std::string(text)};
        input.imbue(std::locale::classic());
        if (input >> std::noskipws >> value && input.eof() && std::isfinite(value))
            return value;
    } else {
        const auto end = text.data() + text.size();
        const auto parsed = std::from_chars(text.data(), end, value, base);
        if (parsed.ec == std::errc{} && parsed.ptr == end)
            return value;
    }
    throw Error("invalid number or variable: " + std::string(text));
}

uint64_t integer(std::string_view text)
{
    if (text.starts_with("0x") || text.starts_with("0X"))
        return number<uint64_t>(text.substr(2), 16);
    return number<uint64_t>(text);
}

std::string_view trim(std::string_view s)
{
    const auto start = s.find_first_not_of(" \t\r\n");
    return start == s.npos ? ""sv : s.substr(start, s.find_last_not_of(" \t\r\n") - start + 1);
}

std::string unquote(std::string_view s)
{
    if (s.size() < 2 || s.front() != '"' || s.back() != '"')
        throw Error("expected quoted string");
    std::string value;
    for (size_t i = 1; i < s.size() - 1; ++i) {
        if (s[i] == '"')
            throw Error("unexpected quote");
        if (s[i] == '\\' && (s[i+1] == '"' || s[i+1] == '\\'))
            ++i;
        value += s[i];
    }
    return value;
}

// Only split at top level. Quoted spaces and vector commas belong to the expression.
std::vector<std::string> tokens(std::string_view line)
{
    std::vector<std::string> words;
    bool quoted = false, grouped = false;
    size_t start = 0;
    for (size_t i = 0; i < line.size(); ++i) {
        const char c = line[i];
        if (quoted && c == '\\') {
            ++i;
        } else if (c == '"') {
            quoted = !quoted;
        } else if (!quoted && (c == '(' || c == ')')) {
            if (grouped == (c == '('))
                throw Error("invalid parentheses");
            grouped = c == '(';
        } else if (!quoted && !grouped && (c == ' ' || c == '\t' || c == '=')) {
            if (i > start)
                words.emplace_back(line.substr(start, i - start));
            if (c == '=')
                words.emplace_back("=");
            start = i + 1;
        }
    }
    if (quoted || grouped)
        throw Error("unclosed quote or parenthesis");
    if (start < line.size())
        words.emplace_back(line.substr(start));
    return words;
}

// The registry validates verified_x64_sig but discards it. Retain the optional
// display hints from flat, validated native records in the generated map.
std::map<std::string, std::string> hints(std::string_view json)
{
    std::map<std::string, std::string> found;
    constexpr auto key = "\"verified_x64_sig\""sv;
    for (auto pos = json.find(key); pos != json.npos; pos = json.find(key, pos + key.size())) {
        const auto start = json.rfind('{', pos);
        if (start == json.npos)
            continue;
        auto record = json.substr(start, json.find('}', pos) - start);
        auto field = [record](std::string_view name) {
            auto i = record.find(name);
            if (i == record.npos || (i = record.find('"', i + name.size())) == record.npos)
                return std::string{};
            return std::string(record.substr(i + 1, record.find('"', i + 1) - i - 1));
        };
        found[upper(field("\"name\""))] = field(key);
    }
    return found;
}
struct ViseBuiltin {
    std::string_view name;
    uint64_t hash;
};

// Exact 64-bit hashes from core/include/vise/*.hpp and sdk/include/vise_story.hpp.
constexpr ViseBuiltin kViseBuiltins[] = {
    {"VISE::_SHOW_HINT", 0x56495345484E5431ull},
    {"VISE::_SET_INTERACTION_PROMPT_TEXT", 0x5649534549505431ull},
    {"VISE::_SET_TEXT_LABEL", 0x5649534554584C31ull},
    {"VISE::_CLEAR_TEXT_LABEL", 0x5649534554584C30ull},
    {"VISE::_GET_TEXT_LABEL", 0x5649534554584C47ull},
    {"VISE::_ADD_TEXT_MESSAGE", 0x5649534554584D31ull},
    {"VISE::_LOAD_OUTFIT_COLLECTION", 0x564953454F434C31ull},
    {"VISE::_REQUEST_MODEL_OUTFIT", 0x564953454D4F5231ull},
    {"VISE::_GET_OUTFIT_COLLECTION_ITEM", 0x564953454F434931ull},
    {"VISE::_CREATE_VEHICLE", 0x5649534543525631ull},
    {"VISE::_CREATE_PED", 0x5649534550454431ull},
    {"VISE::_CREATE_OBJECT", 0x5649534543524F31ull},
    {"VISE::_CREATE_PED_TRACKED", 0x5649534554525031ull},
    {"VISE::_CREATE_VEHICLE_TRACKED", 0x5649534554525631ull},
    {"VISE::_CREATE_OBJECT_TRACKED", 0x5649534554524F31ull},
    {"VISE::_CREATE_RESULT", 0x5649534554525231ull},
    {"VISE::_CREATE_RELEASE", 0x5649534554525831ull},
    {"VISE::_GET_VEHICLE_PART_PARAM_F32", 0x5649534556504746ull},
    {"VISE::_SET_VEHICLE_PART_PARAM_F32", 0x5649534556505346ull},
    {"VISE::_GET_VEHICLE_PART_PARAM_I32", 0x5649534556504749ull},
    {"VISE::_SET_VEHICLE_PART_PARAM_I32", 0x5649534556505349ull},
    {"VISE::_GET_VEHICLE_PART_PARAM_BOOL", 0x5649534556504742ull},
    {"VISE::_SET_VEHICLE_PART_PARAM_BOOL", 0x5649534556505342ull},
    {"VISE::_RESET_VEHICLE_PART_PARAM", 0x5649534556505254ull},
    {"VISE::_GET_VEHICLE_PART_COUNT", 0x5649534556505043ull},
    {"VISE::_GET_VEHICLE_PART_ID_AT", 0x5649534556505049ull},
    {"VISE::_GET_VEHICLE_PARAM_COUNT", 0x5649534556504D43ull},
    {"VISE::_GET_VEHICLE_PARAM_AT", 0x5649534556504D49ull},
    {"VISE::_PED_BONE_SET_ROTATION", 0x5649534550425352ull},
    {"VISE::_PED_BONE_SET_OFFSET", 0x564953455042534Full},
    {"VISE::_PED_BONE_SET_SCALE", 0x5649534550425353ull},
    {"VISE::_PED_BONE_CLEAR", 0x564953455042434Cull},
    {"VISE::_PED_BONE_CLEAR_ALL", 0x5649534550424341ull},
    {"VISE::_PED_BONE_OVERRIDE_COUNT", 0x5649534550424F43ull},
    {"VISE::_PED_BONE_COUNT", 0x5649534550424354ull},
    {"VISE::_WEAPON_INFO_COUNT", 0x5649534557494354ull},
    {"VISE::_WEAPON_INFO_HASH_AT", 0x5649534557494841ull},
    {"VISE::_WEAPON_INFO_GET_U32", 0x5649534557494755ull},
    {"VISE::_WEAPON_INFO_SET_U32", 0x5649534557495355ull},
    {"VISE::_WEAPON_INFO_RESET", 0x5649534557495253ull},
    {"VISE::_WEAPON_INFO_RESET_ALL", 0x5649534557495241ull},
    {"VISE::_GET_VEHICLE_HANDLING_F32", 0x5649534556484746ull},
    {"VISE::_SET_VEHICLE_HANDLING_F32", 0x5649534556485346ull},
    {"VISE::_RESET_VEHICLE_HANDLING_FIELD", 0x5649534556485246ull},
    {"VISE::_RESET_VEHICLE_HANDLING", 0x5649534556485241ull},
    {"VISE::_GET_VEHICLE_HANDLING_FIELD_COUNT", 0x5649534556484643ull},
    {"VISE::_GET_VEHICLE_HANDLING_FIELD_AT", 0x5649534556484641ull},
    {"VISE::_GET_VEHICLE_HANDLING_FIELD_NAME_AT", 0x564953455648464Eull},
    {"VISE::_GET_VEHICLE_MOD_KIT_HASH", 0x56495345564D4B48ull},
    {"VISE::_GET_VEHICLE_MOD_KIT_GROUP_COUNT", 0x56495345564D4743ull},
    {"VISE::_GET_VEHICLE_MOD_KIT_ITEM_COUNT", 0x56495345564D4943ull},
    {"VISE::_GET_VEHICLE_MOD_KIT_ITEM_HASH", 0x56495345564D4948ull},
    {"VISE::_SET_VEHICLE_PLATE_TEXT", 0x5649534556504C53ull},
    {"VISE::_GET_VEHICLE_PLATE_TEXT", 0x5649534556504C47ull},
    {"VISE::_GET_PAINT_COUNT", 0x5649534556504E43ull},
    {"VISE::_GET_PAINT_INFO_AT", 0x5649534556504E41ull},
    {"VISE::_GET_PAINT_RGB", 0x5649534556504E52ull},
    {"VISE::_GET_VEHICLE_PRESET_COUNT", 0x5649534556505243ull},
    {"VISE::_GET_VEHICLE_PRESET_AT", 0x5649534556505241ull},
    {"VISE::_GET_VEHICLE_LIGHT_GROUP_COUNT", 0x56495345564C4743ull},
    {"VISE::_GET_VEHICLE_LIGHT_GROUP_AT", 0x56495345564C4741ull},
    {"VISE::_POOL_GET_CAPACITY", 0x56495345504C4350ull},
    {"VISE::_POOL_GET_COUNT", 0x56495345504C4354ull},
    {"VISE::_POOL_SNAPSHOT", 0x56495345504C534Eull},
    {"VISE::_POOL_SNAPSHOT_AT", 0x56495345504C5341ull},
    {"VISE::_POOL_FIND_NEAREST", 0x56495345504C464Eull},
    {"VISE::_POOL_COUNT_IN_RADIUS", 0x56495345504C4352ull},
    {"VISE::_WEATHER_TYPE_COUNT", 0x5649534557544354ull},
    {"VISE::_WEATHER_TYPE_AT", 0x5649534557544154ull},
    {"VISE::_WEATHER_GET_SNOW_OVERRIDE", 0x5649534557534E47ull},
    {"VISE::_WEATHER_SET_SNOW_OVERRIDE", 0x5649534557534E53ull},
    {"VISE::_WEATHER_CLEAR_SNOW_OVERRIDE", 0x5649534557534E43ull},
    {"VISE::_WEATHER_GET_WETNESS", 0x5649534557575447ull},
    {"VISE::_WEATHER_SET_WETNESS_OVERRIDE", 0x5649534557575453ull},
    {"VISE::_WEATHER_CLEAR_WETNESS_OVERRIDE", 0x5649534557575443ull},
    {"VISE::_WIND_SET_DIRECTION_OVERRIDE", 0x56495345574E4453ull},
    {"VISE::_WIND_CLEAR_DIRECTION_OVERRIDE", 0x56495345574E4443ull},
    {"VISE::_CLOCK_GET_MS_PER_MINUTE", 0x56495345434C4D47ull},
    {"VISE::_CLOCK_SET_MS_PER_MINUTE", 0x56495345434C4D53ull},
    {"VISE::_LAW_GET_PED_STATE", 0x564953454C415753ull},
    {"VISE::_LAW_GET_PED_FLAGS", 0x564953454C415746ull},
    {"VISE::_LAW_SET_PED_FLAG", 0x564953454C415742ull},
    {"VISE::_LAW_GET_MAX_WANTED", 0x564953454C41574Dull},
    {"VISE::_LAW_GET_THREAT_STATE", 0x564953454C415754ull},
    {"VISE::_LAW_GET_PED_INCIDENT_ID", 0x564953454C415749ull},
    {"VISE::_DOOR_GET_COUNT", 0x5649534544524354ull},
    {"VISE::_DOOR_SNAPSHOT", 0x564953454452534Eull},
    {"VISE::_DOOR_SNAPSHOT_AT", 0x5649534544525341ull},
    {"VISE::_DOOR_GET_INFO", 0x564953454452494Eull},
    {"VISE::_DOOR_GET_POS", 0x5649534544525053ull},
    {"VISE::_DOOR_FIND_NEAREST", 0x564953454452464Eull},
    {"VISE::_GIVE_ITEM_TO_PED", 0x5649534547495631ull},
    {"VISE::_SHOW_OBJECTIVE", 0x564953454F424A31ull},
    {"VISE::_CLEAR_OBJECTIVE", 0x564953454F424A30ull},
    {"VISE::_START_GPS_ROUTE", 0x5649534547505331ull},
    {"VISE::_START_GPS_ROUTE_TO_BLIP", 0x5649534547505332ull},
    {"VISE::_SET_ENTITY_CAN_BREAK", 0x5649534546524731ull},
    {"VISE::_ADD_CASH", 0x5649534543415331ull},
    {"VISE::_GET_BANK_BALANCE", 0x5649534542414E4Bull},
    {"VISE::_LX_BANK", 0x4C5842414E4B3031ull},
    {"VISE::_BANK_CREDIT", 0x56495345424B4352ull},
    {"VISE::_BANK_ROOM", 0x56495345424B524Dull},
    {"VISE::_BANK_DEBIT", 0x56495345424B4442ull},
    {"VISE::_ITEM_COST_SET", 0x5649534549435354ull},
    {"VISE::_ITEM_COST_CLEAR", 0x564953454943434Cull},
    {"VISE::_SET_TIMECYCLE_VAR_OVERRIDE", 0x5649534554435631ull},
    {"VISE::_CLEAR_TIMECYCLE_VAR_OVERRIDE", 0x5649534554435630ull},
    {"VISE::_GET_TIMECYCLE_VAR", 0x5649534554435647ull},
    {"VISE::_FLOW_RUN", 0x5649534553544F01ull},
    {"VISE::_IS_MISSION_ACTIVE", 0x5649534553544F02ull},
    {"VISE::_FLOW_STATUS", 0x5649534553544F03ull},
    {"VISE::_STORY_SAVE_WRITE_COUNT", 0x5649534553544F04ull},
    {"VISE::_FLOW_IS_RUNNING", 0x5649534553544F05ull},
    {"VISE::_FLOW_ACTIVE_COUNT", 0x5649534553544F06ull},
    {"VISE::_FLOW_ACTIVE_NODE", 0x5649534553544F07ull},
    {"VISE::_FLOW_REFRESH", 0x5649534553544F08ull},
    {"VISE::_FLOW_PASS_NODE", 0x5649534553544F09ull},
    {"VISE::_SHOW_SUBTITLE", 0x5649534553554231ull},
    {"VISE::_CLEAR_SUBTITLE", 0x5649534553554230ull},
    {"VISE::_VEHICLE_KIT_ADD", 0x56495345564B4144ull},
    {"VISE::_WARDROBE_ITEM_COUNT", 0x5649534557524443ull},
    {"VISE::_WARDROBE_GET_ITEM", 0x5649534557524447ull},
    {"VISE::_WARDROBE_HAS_ITEM", 0x5649534557524448ull},
    {"VISE::_WARDROBE_ADD_ITEM", 0x5649534557524441ull},
    {"VISE::_ITEM_INFO_FIND", 0x564953454954464Eull},
    {"VISE::_ITEM_INFO_COUNT", 0x5649534549544354ull},
    {"VISE::_ITEM_INFO_HASH_AT", 0x5649534549544841ull},
    {"VISE::_GAME_IMAGE_BASE", 0x5649534547424153ull},
    {"VISE::_ITEM_INFO_ADD", 0x5649534549494144ull},
    {"VISE::_WARDROBE_GRANT", 0x5649534557475254ull},
    {"VISE::_WARDROBE_GRANT_V", 0x5649534557475256ull},
    {"VISE::_ITEM_INFO_PRELOAD", 0x5649534549505245ull},
    {"VISE::_WARDROBE_SLOT_OF", 0x5649534557534C54ull},
    {"VISE::_ITEM_SET_ADD_LIKE", 0x564953455341444Cull},
    {"VISE::_ITEM_SET_ADD_SECTION", 0x5649534553414453ull},
    {"VISE::_TEXT_SET", 0x5649534554585354ull},
    {"VISE::_ITEM_SET_NAME", 0x56495345494E414Dull},
    {"VISE::_STORE_ITEM_ADD", 0x5649534553544941ull},
    {"VISE::_ITEM_SET_ADD_TO_NODE", 0x564953455341544Eull},
    {"VISE::_STORE_ITEM_INFO", 0x5649534553544946ull},
    {"VISE::_STORE_OPEN_SECTION", 0x564953454F50534Eull},
    {"VISE::_STORE_KIT_LOADED", 0x56495345534B4954ull},
    {"VISE::_STORE_RACKS_WATCH", 0x56495345524B5754ull},
    {"VISE::_STORE_COUNTER_OPEN", 0x56495345434E5452ull},
    {"VISE::_PHONE_NOTIFY", 0x5649534550484E31ull},
    {"VISE::_SMS_SEND", 0x56495345534D5331ull},
    {"VISE::_SMS_SET_REPLIES", 0x56495345534D5332ull},
    {"VISE::_SMS_POLL_REPLY", 0x56495345534D5333ull},
    {"VISE::_SMS_CLEAR_THREAD", 0x56495345534D5330ull},
    {"VISE::_PHONE_INCOMING_CALL", 0x5649534550484331ull},
    {"VISE::_PHONE_CALL_STATE", 0x5649534550484332ull},
    {"VISE::_PHONE_END_CALL", 0x5649534550484330ull},
    {"VISE::_PHONE_PLAY_SOUND", 0x5649534550485331ull},
    {"VISE::_SOCIAL_REGISTER_PROFILE", 0x56495345534F4331ull},
    {"VISE::_SOCIAL_ADD_POST", 0x56495345534F4332ull},
    {"VISE::_SOCIAL_ADD_COMMENT", 0x56495345534F4333ull},
    {"VISE::_SOCIAL_SET_LIKE", 0x56495345534F4334ull},
    {"VISE::_SOCIAL_POLL_EVENT", 0x56495345534F4335ull},
    {"VISE::_SOCIAL_CLEAR", 0x56495345534F4336ull},
    {"VISE::_SOCIAL_SNAPSHOT", 0x56495345534F4337ull},
    {"VISE::_SOCIAL_REMOVE", 0x56495345534F4338ull},
    {"VISE::_SOCIAL_SET_IMAGE", 0x56495345534F4339ull},
    {"VISE::_SOCIAL_SET_INTERACT", 0x56495345534F4341ull},
    {"VISE::_ITEM_OWN_KIT", 0x56495345494B4954ull},
    {"VISE::_STORE_ITEM_SHOW", 0x5649534553545348ull},
    {"VISE::_GAME_MEMORY", 0x564953454D454D47ull},
};
} // namespace

Catalog::Catalog()
{
    seed_vise_builtins();
}

void Catalog::seed_vise_builtins()
{
    for (const auto& builtin : kViseBuiltins) {
        const auto key = upper(builtin.name);
        const auto [it, inserted] = entries_.emplace(key, Native{builtin.hash, {}});
        if (!inserted)
            it->second.hash = builtin.hash;
        const auto suffix = key.substr(key.rfind(':') + 1);
        auto& alias = aliases_[suffix];
        if (std::find(alias.begin(), alias.end(), key) == alias.end())
            alias.push_back(key);
    }
}

bool Catalog::load(const fs::path& profile)
{
    const auto dir = profile.parent_path();
    std::vector<fs::path> paths{dir / ("natives." + profile.filename().string()), profile};
    std::error_code ec;
    for (const auto& entry : fs::directory_iterator(dir, ec)) {
        const auto& file = entry.path();
        if (file.extension() == ".json" && file.filename() != "natives.example.json")
            paths.push_back(file);
    }
    std::sort(paths.begin() + 2, paths.end());
    for (const auto& path : paths) {
        if (fs::file_size(path, ec) > 16u * 1024u * 1024u || ec)
            continue;
        std::ifstream in(path, std::ios::binary);
        const std::string json(std::istreambuf_iterator<char>{in}, {});
        auto map = core::parse_native_map_json(json);
        if (!map)
            continue;
        auto signatures = hints(json);
        Catalog next;
        std::size_t loaded = 0;
        for (const auto& entry : map.entries) {
            if (!entry.hash || entry.name.empty())
                continue;
            const auto name = upper(entry.name);
            auto it = signatures.find(name);
            const std::string hint = it == signatures.end() ? "" : it->second;
            const auto [placed, inserted] = next.entries_.emplace(name, Native{entry.hash, hint});
            if (inserted)
                next.aliases_[name.substr(name.rfind(':') + 1)].push_back(name);
            else if (placed->second.hint.empty() && !hint.empty())
                placed->second.hint = hint;
            ++loaded;
        }
        if (loaded != 0) {
            *this = std::move(next);
            return true;
        }
    }
    return false;
}

bool Catalog::contains(std::string_view qualified) const
{
    return entries_.contains(upper(qualified));
}

Native Catalog::resolve(std::string_view name) const
{
    const auto key = upper(name);
    if (key.starts_with("0X") && key.size() == 18)
        return {integer(key), {}};
    if (auto it = entries_.find(key); it != entries_.end())
        return it->second;
    if (auto it = aliases_.find(key); it != aliases_.end()) {
        if (it->second.size() == 1)
            return entries_.at(it->second.front());
        std::string message = "ambiguous:";
        for (const auto& match : it->second)
            message += " " + match;
        throw Error(message);
    }
    throw Error("unknown native: " + key);
}

std::vector<std::string> Catalog::complete(std::string_view prefix) const
{
    const auto key = upper(prefix);
    std::vector<std::string> first, rest;
    for (const auto& entry : entries_) {
        const auto& name = entry.first;
        if (name.starts_with(key) || std::string_view(name).substr(name.rfind(':') + 1).starts_with(key))
            first.push_back(name);
        else if (name.find(key) != name.npos)
            rest.push_back(name);
    }
    first.insert(first.end(), rest.begin(), rest.end());
    return first;
}

void Completion::update(const Catalog& catalog, std::string_view text)
{
    next = 0;
    matches.clear();
    if (!text.empty() && text.find(' ') == text.npos)
        matches = catalog.complete(text);
}

void Completion::cycle(std::string& input)
{
    if (!matches.empty()) {
        input = matches[next];
        next = (next + 1) % matches.size();
    }
}

Engine::Engine(Invoke invoke, Reader read, Module module, size_t limit)
    : invoke_(std::move(invoke)), read_(std::move(read)), module_(std::move(module)),
      limit_(std::clamp<size_t>(limit, 1, 256))
{
}

bool Engine::open_log(const fs::path& file)
{
    log_.open(file, std::ios::app);
    return log_.is_open();
}

void Engine::submit(std::string line)
{
    if (trim(line).empty())
        return;
    std::lock_guard lock(mutex_);
    queue_.push_back(line);
    history_.push_back(std::move(line));
    if (history_.size() > 64)
        history_.pop_front();
    index_ = history_.size();
    draft_.clear();
    offset_ = 0;
}

void Engine::drain()
{
    std::deque<std::string> pending;
    {
        std::lock_guard lock(mutex_);
        pending.swap(queue_);
    }
    for (const auto& line : pending) {
        me_.reset();
        print("> " + line);
        try {
            execute(line);
        } catch (const std::exception& e) {
            print(std::string("! ") + e.what());
        }
    }
    if (!pending.empty() && log_.is_open())
        log_.flush();
}

void Engine::print(const std::string& text)
{
    if (log_.is_open())
        log_ << text << '\n';
    append(text);
}

void Engine::append(std::string text)
{
    std::lock_guard lock(mutex_);
    output_.push_back(std::move(text));
    if (output_.size() > limit_)
        output_.pop_front();
    if (offset_)
        offset_ = std::min(offset_ + 1, output_.size() - 1);
}

void Engine::log(vise_log_level_t level, std::string_view message)
{
    if (!show_log_)
        return;
    static constexpr std::string_view labels[] = {"[TRACE] ", "[DEBUG] ", "[INFO] ", "[WARN] ", "[ERROR] "};
    const auto index = static_cast<size_t>(level);
    std::string text(index < std::size(labels) ? labels[index] : "[LOG] "sv);
    text.reserve(text.size() + message.size());
    for (const char c : message)
        text += c == '\t' ? ' ' : (static_cast<unsigned char>(c) < 0x20 || c == 0x7F) ? '?' : c;
    append(std::move(text));
}

std::string Engine::navigate(int direction, const std::string& current)
{
    std::lock_guard lock(mutex_);
    if (index_ == history_.size())
        draft_ = current;
    if (direction < 0 && index_)
        --index_;
    else if (direction > 0 && index_ < history_.size())
        ++index_;
    return index_ == history_.size() ? draft_ : history_[index_];
}

void Engine::scroll(int lines)
{
    std::lock_guard lock(mutex_);
    const int maxOffset = std::max(0, static_cast<int>(output_.size()) - 1);
    offset_ = static_cast<size_t>(std::clamp(static_cast<int64_t>(offset_) + lines,
                                            int64_t{0}, int64_t{maxOffset}));
}

std::vector<std::string> Engine::visible(size_t rows) const
{
    std::lock_guard lock(mutex_);
    const auto end = output_.end() - static_cast<ptrdiff_t>(offset_);
    return {end - static_cast<ptrdiff_t>(std::min(rows, output_.size() - offset_)), end};
}

std::string Engine::display(const Value& value)
{
    if (auto p = std::get_if<uint64_t>(&value))
        return result(*p);
    if (auto p = std::get_if<float>(&value))
        return std::to_string(*p);
    if (auto p = std::get_if<std::string>(&value))
        return "\"" + *p + "\"";
    if (auto p = std::get_if<NativeHandle>(&value))
        return hex(p->lo) + " " + hex(p->hi);
    const auto v = std::get<Vec3>(value);
    std::ostringstream s;
    s << "vec3(" << v.x << ", " << v.y << ", " << v.z << ')';
    return s.str();
}

NativeCall Engine::call(const std::string& name, NativeCall args, bool implicit)
{
    const auto native = catalog.resolve(name);
    const auto status = invoke_(native.hash, args);
    if (status != VISE_OK)
        throw Error(name + ": " + vise_status_name(status));
    if (implicit) {
        if (log_.is_open())
            log_ << name << " => " << result(args.return_u64()) << '\n';
        if (!args.ctx.return_count)
            throw Error(name + ": missing result");
    } else {
        last_ = args.return_u64();
        print("= " + result(last_));
    }
    return args;
}

Engine::Value Engine::expression(const std::string& token)
{
    const auto key = upper(token);
    const std::string_view text(token);
    if (key == "$LAST" || key == "$_")
        return last_;
    if (key == "TRUE" || key == "FALSE")
        return uint64_t(key == "TRUE");
    if (key == "ME" || key == "VEH" || key == "POS") {
        auto handle = [](const NativeCall& c) -> Value {
            if (c.ctx.return_count == 1)
                return c.return_u64();
            return c.return_handle();
        };
        if (!me_)
            me_ = handle(call("PLAYER::PLAYER_PED_ID", {}, true));
        if (key == "ME")
            return *me_;
        NativeCall args;
        if (auto h = std::get_if<NativeHandle>(&*me_))
            args.push_handle(*h);
        else
            args.push_u64(std::get<uint64_t>(*me_));
        if (key == "VEH") {
            args.push_bool(false);
            constexpr auto name = "PED::GET_VEHICLE_PED_IS_IN";
            return handle(call(catalog.contains(name) ? name : "PED::GET_VEHICLE_PED_IS_USING",
                               args, true));
        }
        if (args.ctx.arg_count == 2)
            args.push_bool(true); // SDK coords(alive) for the two-cell Scarlett handle.
        auto coords = call("ENTITY::GET_ENTITY_COORDS", args, true);
        if (coords.ctx.return_count == 3)
            return Vec3{coords.return_f32(0), coords.return_f32(1), coords.return_f32(2)};
        if (coords.ctx.return_count < 2)
            throw Error("missing vector result");
        return coords.return_vec3();
    }
    if (auto it = vars_.find(token); it != vars_.end())
        return it->second;
    if (text.starts_with('"'))
        return unquote(text);
    if (text.ends_with(')')) {
        auto body = trim(text.substr(0, text.size() - 1).substr(text.find('(') + 1));
        if (key.starts_with("JOAAT("))
            return uint64_t(game::joaat32(unquote(body)));
        if (key.starts_with("MM3("))
            return game::model_hash64(unquote(body));
        if (key.starts_with("VEC3(")) {
            const auto x = body.find(',');
            const auto y = body.find(',', x + 1);
            if (x == body.npos || y == body.npos)
                throw Error("expected vec3(x, y, z)");
            return Vec3{number<float>(trim(body.substr(0, x))),
                        number<float>(trim(body.substr(x + 1, y - x - 1))),
                        number<float>(trim(body.substr(y + 1)))};
        }
    }
    if (key.starts_with("0X"))
        return integer(text);
    if (text.find_first_of(".eE") != text.npos)
        return number<float>(text);
    if (text.starts_with('-'))
        return static_cast<uint64_t>(number<int64_t>(text));
    return integer(text);
}

void Engine::peek(const std::vector<std::string>& words)
{
    if (words.size() < 2 || words.size() > 3)
        throw Error("peek address|module+rva [bytes]");
    auto addr = std::string_view(words[1]);
    uint64_t base = 0;
    if (auto plus = addr.find('+'); plus != addr.npos) {
        if (!module_ || !(base = module_(words[1].substr(0, plus))))
            throw Error("unknown module");
        addr.remove_prefix(plus + 1);
    }
    const auto rva = integer(addr);
    const auto count = words.size() == 3 ? std::clamp<uint64_t>(integer(words[2]), 1, 256) : 64;
    if (rva > UINT64_MAX - base || count - 1 > UINT64_MAX - (base + rva))
        throw Error("address overflow");
    const auto start = base + rva;
    std::array<uint8_t, 256> data{};
    if (!start || !read_ || !read_(start, std::span(data).first(static_cast<size_t>(count))))
        throw Error("unreadable range");
    for (size_t i = 0; i < count; i += 16) {
        std::string row = hex(start + i) + "  ", ascii;
        for (size_t j = i; j < i + 16; ++j) {
            if (j >= count) {
                row += "   ";
                continue;
            }
            const auto c = data[j];
            row += hex(c, 2).substr(2) + " ";
            ascii += c >= 32 && c < 127 ? static_cast<char>(c) : '.';
        }
        print(row + " |" + ascii + "|");
    }
}

void Engine::execute(const std::string& line)
{
    const auto words = tokens(line);
    if (words.empty())
        return;
    const auto cmd = upper(words[0]);
    const auto rest = trim(trim(line).substr(cmd.size()));
    if (cmd == "HELP") {
        print("NAME | NS::NAME | 0x<16 hex>  [me veh pos $last number true \"text\" vec3(x,y,z)]");
        print("joaat(\"text\")  mm3(\"text\")  out:int  out:float  out:vec3");
        print("find query   hash text   peek address|module+rva [bytes]   set name = expr   vars   history   clear");
        print("log [on|off]   show or hide vise.log lines");
    } else if (cmd == "LOG") {
        const auto mode = upper(rest);
        if (mode == "ON" || mode == "OFF")
            show_log(mode == "ON");
        else if (!mode.empty())
            throw Error("log [on|off]");
        print(std::string("= vise.log lines ") + (showing_log() ? "shown" : "hidden"));
    } else if (cmd == "CLEAR") {
        std::lock_guard lock(mutex_);
        output_.clear();
        offset_ = 0;
    } else if (cmd == "HISTORY") {
        std::deque<std::string> copy;
        {
            std::lock_guard lock(mutex_);
            copy = history_;
        }
        for (const auto& entry : copy)
            print(entry);
    } else if (cmd == "FIND") {
        if (rest.empty())
            throw Error("find pattern");
        auto matches = catalog.complete(rest);
        for (const auto& name : matches) {
            const auto native = catalog.resolve(name);
            print(name + " (" + hex(native.hash) + ")" + (native.hint.empty() ? "" : " " + native.hint));
        }
        print(std::to_string(matches.size()) + " matches");
    } else if (cmd == "HASH") {
        const auto text = rest.starts_with('"') ? unquote(rest) : std::string(rest);
        print("joaat=" + hex(game::joaat32(text), 8) + "  mm3_64=" + hex(game::model_hash64(text)));
    } else if (cmd == "PEEK") {
        peek(words);
    } else if (cmd == "SET") {
        constexpr auto letters = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ_"sv;
        if (words.size() != 4 || words[2] != "=" || letters.find(words[1][0]) == letters.npos ||
            words[1].find_first_not_of("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ_0123456789") != std::string::npos)
            throw Error("set name = expression");
        auto name = upper(words[1]);
        if (name == "ME" || name == "VEH" || name == "POS" || name == "TRUE" || name == "FALSE")
            throw Error("reserved variable");
        vars_[words[1]] = expression(words[3]);
        print(words[1] + " = " + display(vars_.at(words[1])));
    } else if (cmd == "VARS") {
        print("$last = " + result(last_));
        for (const auto& [name, value] : vars_)
            print(name + " = " + display(value));
    } else if (cmd == "ME" || cmd == "VEH" || cmd == "POS" || cmd == "$LAST" || cmd == "$_" ||
               vars_.contains(words[0])) {
        print(display(expression(words[0])));
    } else {
        // Keep all pointed-to storage stable until the synchronous host call returns.
        struct alignas(16) OutputBuf {
            std::array<std::byte, 16> bytes{};
        };
        std::array<OutputBuf, VISE_NATIVE_MAX_ARGS> output_bufs{};
        std::array<std::string, VISE_NATIVE_MAX_ARGS> output_types{};
        size_t used = 0;
        std::deque<std::string> strings;
        NativeCall args;
        auto push = [&](uint64_t slot) {
            if (!args.push_u64(slot))
                throw Error("too many argument slots");
        };
        auto pushFloat = [&](float f) { push(std::bit_cast<uint32_t>(f)); };
        for (size_t i = 1; i < words.size(); ++i) {
            const auto& word = words[i];
            if (word == "out:int" || word == "out:float" || word == "out:vec3") {
                if (used == output_bufs.size())
                    throw Error("too many outputs");
                output_types[used] = word;
                push(reinterpret_cast<uintptr_t>(output_bufs[used].bytes.data()));
                ++used;
                continue;
            }
            auto v = expression(word);
            if (auto n = std::get_if<uint64_t>(&v)) {
                push(*n);
            } else if (auto f = std::get_if<float>(&v)) {
                pushFloat(*f);
            } else if (auto s = std::get_if<std::string>(&v)) {
                strings.push_back(std::move(*s));
                push(reinterpret_cast<uintptr_t>(strings.back().c_str()));
            } else if (auto h = std::get_if<NativeHandle>(&v)) {
                push(h->lo);
                push(h->hi);
            } else {
                const auto vec = std::get<Vec3>(v);
                pushFloat(vec.x);
                pushFloat(vec.y);
                pushFloat(vec.z);
            }
        }
        call(words[0], args, false);
        for (size_t i = 0; i < used; ++i) {
            const auto& out_type = output_types[i];
            const auto prefix = out_type + " = ";
            const auto bits = std::bit_cast<std::array<uint32_t, 4>>(output_bufs[i].bytes);
            if (out_type == "out:int")
                print(prefix + std::to_string(std::bit_cast<int32_t>(bits[0])));
            else if (out_type == "out:float")
                print(prefix + display(std::bit_cast<float>(bits[0])));
            else
                print(prefix + display(Vec3{std::bit_cast<float>(bits[0]), std::bit_cast<float>(bits[1]),
                                            std::bit_cast<float>(bits[2])}));
        }
    }
}
} // namespace vise::console
