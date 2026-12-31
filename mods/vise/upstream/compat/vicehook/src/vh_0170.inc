// Kept in this translation unit to share the host's script-context and ownership checks.
namespace {
void registry_tick() noexcept;
void registry_cleanup(HMODULE owner) noexcept;
void extended020_cleanup(HMODULE owner) noexcept;
int extended020_feature(const char* name) noexcept;
void extended030_tick() noexcept;
void extended030_cleanup(HMODULE owner) noexcept;

struct LabelOverride {
    std::string text;
    HMODULE owner = nullptr;
    bool dirty = true;
    bool clearing = false;
};
struct ExtendedState {
    std::mutex mutex;
    std::unordered_map<uint32_t, LabelOverride> labels;
    std::unordered_map<uint32_t, std::string> originals;
    std::vector<uint32_t> lookup_requests;
    std::vector<uint32_t> pending_prompt_deletes;
    std::unordered_map<int, uint32_t> colours;
    std::unordered_map<uint32_t, HMODULE> prompts;
};
ExtendedState& extended_state() { static ExtendedState state; return state; }
bool valid_text(const char* text, size_t max, bool allow_empty = false, bool controls = false)
{
    if (!text) return false;
    const size_t length = strnlen_s(text, max + 1u);
    if (length > max || (!allow_empty && length == 0)) return false;
    if (!controls) {
        for (size_t i = 0; i < length; ++i)
            if (static_cast<unsigned char>(text[i]) < 32u || text[i] == 127 ||
                (static_cast<unsigned char>(text[i]) == 0xC2u && i + 1u < length &&
                 static_cast<unsigned char>(text[i + 1u]) >= 0x80u && static_cast<unsigned char>(text[i + 1u]) <= 0x9Fu)) return false;
    }
#ifdef VISE_VH_PENGVIN
    return length == 0 || vise::compat::vh_platform::utf8_valid(text, length);
#else
    return length == 0 || MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, text,
        static_cast<int>(length), nullptr, 0) > 0;
#endif
}
HMODULE caller_owner(const void* address)
{
    auto& rt = runtime(); std::scoped_lock lock(rt.mutex);
    return current_script_module(rt, address);
}
bool script_context()
{
    if (g_in_on_load || g_in_native_watcher) return false;
    auto& rt = runtime(); std::scoped_lock lock(rt.mutex);
    return on_script_context(rt);
}
bool ui_api(vise_gameui_api_v1& api)
{
    vise_vh_compat_services_v1 services{};
    { auto& rt = runtime(); std::scoped_lock lock(rt.mutex); services = rt.services; }
    api = {};
    if (services.get_gameui_api)
        return services.get_gameui_api(services.ctx, &api, sizeof(api)) != 0;
#ifdef VISE_VH_PENGVIN // the port always fills get_gameui_api
    return false;
#else
    const HMODULE core = GetModuleHandleW(L"vise_core.dll");
    using Fn = int(VISE_CALL*)(void*, uint32_t);
    const auto fn = core ? reinterpret_cast<Fn>(reinterpret_cast<void*>(GetProcAddress(core, "vise_core_get_gameui_api"))) : nullptr;
    return fn && fn(&api, sizeof(api)) != 0;
#endif
}
#define VH_UI_HAS(api, field) ((api).size >= offsetof(vise_gameui_api_v1, field) + sizeof((api).field) && (api).field)
bool invoke_bool(uint64_t hash, std::initializer_list<uint64_t> args)
{
    vise_native_ctx_v1 call{};
    return invoke_game_ctx(hash, args, call) && (call.return_count == 0 || call.returns[0] != 0);
}
void flush_labels() noexcept
{
    try {
        auto& state = extended_state(); std::scoped_lock lock(state.mutex);
        const auto refresh = [&](uint32_t key) {
            char buffer[512]{};
            vise_native_ctx_v1 call{};
            if (invoke_game_ctx(vise::core::text_label_get_native_hash,
                {key, reinterpret_cast<uint64_t>(buffer), sizeof(buffer)}, call)) {
                if (state.originals.size() < 4096u || state.originals.contains(key))
                    state.originals[key] = buffer;
            }
        };
        for (uint32_t key : state.lookup_requests) refresh(key);
        state.lookup_requests.clear();
        for (auto it = state.labels.begin(); it != state.labels.end();) {
            auto& label = it->second;
            if (label.dirty) {
                refresh(it->first);
                vise_native_ctx_v1 call{};
                const bool ok = label.clearing
                    ? invoke_game_ctx(vise::core::text_label_clear_native_hash, {it->first}, call)
                    : invoke_game_ctx(vise::core::text_label_set_native_hash,
                        {it->first, reinterpret_cast<uint64_t>(label.text.c_str())}, call);
                if (ok && (call.return_count == 0 || call.returns[0] != 0)) label.dirty = false;
            }
            if (label.clearing && !label.dirty) it = state.labels.erase(it);
            else ++it;
        }
    } catch (...) {}
}
void extended_tick() noexcept
{
    extended030_tick();
    registry_tick();
    std::vector<uint32_t> prompts;
    { auto& state = extended_state(); std::scoped_lock lock(state.mutex); prompts.swap(state.pending_prompt_deletes); }
    for (uint32_t id : prompts) {
        hudPromptDelete(static_cast<int>(id));
        auto& state = extended_state(); std::scoped_lock lock(state.mutex);
        if (state.prompts.contains(id)) state.pending_prompt_deletes.push_back(id);
    }
    flush_labels();
    if (!vise::compat::audio_needs_listener()) return;
    vise_native_ctx_v1 call{};
    const bool valid = is_live_game_session() && invoke_game_ctx(vise::natives::CAMERA::GET_GAMEPLAY_CAM_COORD, {}, call) &&
                       call.return_count >= 2u;
    const Vector3 listener = valid ? unpack_vec3(call.returns[0], call.returns[1]) : Vector3{};
    vise::compat::audio_tick(listener, valid && finite_vec3(listener));
}
void extended_cleanup(HMODULE owner) noexcept
{
    registry_cleanup(owner);
    extended020_cleanup(owner);
    extended030_cleanup(owner);
    vise::compat::audio_cleanup(owner);
    try {
        auto& state = extended_state();
        std::vector<uint32_t> prompts;
        {
            std::scoped_lock lock(state.mutex);
            for (auto& pair : state.labels) {
                if (!owner || pair.second.owner == owner) {
                    pair.second.text.clear(); pair.second.clearing = true; pair.second.dirty = true;
                }
            }
            for (const auto& pair : state.prompts)
                if (!owner || pair.second == owner) prompts.push_back(pair.first);
        }
        for (uint32_t id : prompts) {
            hudPromptDelete(static_cast<int>(id));
            std::scoped_lock lock(state.mutex);
            if (state.prompts.contains(id)) state.pending_prompt_deletes.push_back(id);
        }
        if (!owner) {
            std::scoped_lock lock(state.mutex); state.colours.clear(); state.originals.clear(); state.lookup_requests.clear();
        }
    } catch (...) {}
}
void forget_marker_colour(int id) noexcept
{
    auto& state = extended_state(); std::scoped_lock lock(state.mutex); state.colours.erase(id);
}
bool owned_marker(int id)
{
    auto& rt = runtime(); std::scoped_lock lock(rt.mutex);
    return std::ranges::any_of(rt.map_markers, [id](const auto& marker) { return marker.id == id; });
}
int extended_feature(const char* name) noexcept
{
    if (!name || !*name) return -1;
    if (!std::strcmp(name, "eventSubscribe") || !std::strcmp(name, "eventUnsubscribe") || !std::strcmp(name, "eventEmit") ||
        !std::strcmp(name, "menuPageAdd") || !std::strcmp(name, "menuItemAdd") || !std::strcmp(name, "menuItemSet") ||
        !std::strcmp(name, "menuPageOpen") || !std::strcmp(name, "menuRegistryVersion") || !std::strcmp(name, "menuPageList") ||
        !std::strcmp(name, "menuPageInfo") || !std::strcmp(name, "menuItemInfo") || !std::strcmp(name, "menuItemUse") ||
        !std::strcmp(name, "menuTakeOpen") || !std::strcmp(name, "patternFind")) return 1;
    struct NativeFeature { const char* name; uint64_t hash; };
    static constexpr NativeFeature native_features[] = {
        {"giveItem", 0x5649534547495631ull}, {"hudObjective", 0x564953454F424A31ull},
        {"hudObjectiveClear", 0x564953454F424A30ull}, {"hudHint", 0x56495345484E5431ull},
        {"hudSubtitle", 0x5649534553554231ull}, {"hudSubtitleClear", 0x5649534553554230ull},
        {"timecycleSet", vise::natives::GRAPHICS::_SET_TIMECYCLE_MODIFIER_BY_HASH},
        {"timecycleClear", vise::natives::GRAPHICS::CLEAR_TIMECYCLE_MODIFIER},
    };
    for (const auto& feature : native_features)
        if (!std::strcmp(name, feature.name)) return nativeExists(feature.hash) ? 1 : 0;
    if (!std::strcmp(name, "textLabelSet") || !std::strcmp(name, "textLabelClear") || !std::strcmp(name, "textLabelGet"))
        return !is_live_game_session() || nativeExists(vise::core::text_label_set_native_hash) ? 1 : 0;
    if (!std::strcmp(name, "gameImageSet") || !std::strcmp(name, "getGameImage") ||
        !std::strcmp(name, "audioPlay") || !std::strcmp(name, "audioPlayAt") || !std::strcmp(name, "audioError") ||
        !std::strcmp(name, "audioStop") || !std::strcmp(name, "audioVolume") || !std::strcmp(name, "audioState") ||
        !std::strcmp(name, "audioPlaying") || !std::strcmp(name, "audioMove") ||
        !std::strcmp(name, "memRead") || !std::strcmp(name, "memWrite")) return 1;
    if (!std::strcmp(name, "mapMarkerColour"))
        return nativeExists(vise::natives::MAP::BLIP_ADD_MODIFIER) && nativeExists(vise::natives::MAP::BLIP_REMOVE_MODIFIER) ? 1 : 0;
    if (!std::strcmp(name, "mapMarkerSprite")) return nativeExists(vise::natives::MAP::SET_BLIP_SPRITE) ? 1 : 0;
    if (!std::strcmp(name, "mapMarkerScale")) return nativeExists(vise::natives::HUD::SET_BLIP_SCALE) ? 1 : 0;
    if (!std::strcmp(name, "hudPrompt") || !std::strcmp(name, "hudPromptFor") || !std::strcmp(name, "hudPromptShown") ||
        !std::strcmp(name, "hudPromptPressed") || !std::strcmp(name, "hudPromptDelete")) {
        vise_gameui_api_v1 api{};
        return ui_api(api) && VH_UI_HAS(api, prompt_show_for) && api.available ? 1 : 0;
    }
    if (!std::strcmp(name, "moneyGet"))
        return nativeExists(vise::core::cash_native_hash) || nativeExists(vise::core::bank_balance_native_hash) ? 1 : 0;
    if (!std::strcmp(name, "moneyAdd"))
        return nativeExists(vise::core::cash_native_hash) || nativeExists(vise::core::bank_credit_native_hash) ? 1 : 0;
    if (const int ext020 = extended020_feature(name); ext020 != -2)
        return ext020;
    return -2;
}
int game_picture_texture(const char* name)
{
    if (!name || !*name || !valid_text(name, 255)) return -1;
    vise_gameui_api_v1 api{};
    if (!ui_api(api) || !VH_UI_HAS(api, picture_source)) return -1;
    uint64_t key = 0;
    if (*name == '#') {
        const std::string_view digits(name + 1);
        const auto parsed = std::from_chars(digits.data(), digits.data() + digits.size(), key, 16);
        if (digits.size() != 16u || parsed.ec != std::errc{} || parsed.ptr != digits.data() + digits.size() || key == 0) return -1;
    } else {
        // Ask the pipeline to resolve names, using the same canonical hash as its pictures.
        if (!VH_UI_HAS(api, picture_key)) return -1;
        key = api.picture_key(api.ctx, name);
    }
    char path[32768]{};
    if (api.picture_source(api.ctx, key, path, sizeof(path)) == VISE_OK)
        return createTexture(path);
    if (VH_UI_HAS(api, texture_set_request)) {
        int32_t loaded = 0;
        const auto status = api.texture_set_request(api.ctx, key, &loaded);
        if (status == VISE_OK && !loaded) return -2;
    }
    return -1;
}
}

VH_API BOOL textLabelSet(uint32_t label, const char* text)
{
    if (!valid_text(text, 511u)) return FALSE;
    if (is_live_game_session() && !nativeExists(vise::core::text_label_set_native_hash)) return FALSE;
    const HMODULE owner = caller_owner(_ReturnAddress());
    auto& state = extended_state();
    try {
        std::scoped_lock lock(state.mutex);
        const auto found = state.labels.find(label);
        size_t active = 0;
        for (const auto& pair : state.labels) if (!pair.second.clearing) ++active;
        if ((found == state.labels.end() || found->second.clearing) && active >= 256u) return FALSE;
        state.labels[label] = {text, owner, true, false};
        return TRUE;
    } catch (...) { return FALSE; }
}
VH_API void textLabelClear(uint32_t label)
{
    const bool live = is_live_game_session();
    auto& state = extended_state(); std::scoped_lock lock(state.mutex);
    const auto it = state.labels.find(label);
    if (!live) { state.labels.erase(label); return; }
    if (it != state.labels.end()) { it->second.text.clear(); it->second.dirty = true; it->second.clearing = true; }
}
VH_API int textLabelGet(uint32_t label, char* out, int cap)
{
    auto& state = extended_state();
    std::scoped_lock lock(state.mutex);
    const auto it = state.labels.find(label);
    if (it != state.labels.end() && !it->second.clearing) return copy_text(it->second.text, out, cap);
    try {
        if (state.lookup_requests.size() < 256u &&
            std::ranges::find(state.lookup_requests, label) == state.lookup_requests.end())
            state.lookup_requests.push_back(label);
        char buffer[512]{};
        vise_native_ctx_v1 call{};
        if (script_context() && invoke_game_ctx(vise::core::text_label_get_native_hash,
            {label, reinterpret_cast<uint64_t>(buffer), sizeof(buffer)}, call))
            state.originals[label] = buffer;
        const auto cached = state.originals.find(label);
        return copy_text(cached == state.originals.end() ? std::string_view{} : std::string_view(cached->second), out, cap);
    } catch (...) { return copy_text({}, out, cap); }
}
namespace {
bool copy_to_pointer(void* out, const void* in, size_t size) noexcept
{
#ifdef VISE_VH_PENGVIN
    return vise::compat::vh_platform::guarded_call([&]() { std::memcpy(out, in, size); });
#else
    __try { std::memcpy(out, in, size); return true; }
    __except (EXCEPTION_EXECUTE_HANDLER) { return false; }
#endif
}
}
VH_API BOOL memRead(const void* address, void* out, size_t size)
{
    if (size == 0) return TRUE;
    if (!address || !out || size > 64u * 1024u * 1024u) return FALSE;
    SIZE_T read = 0;
    // Read into a temporary buffer: a rejected range never partially overwrites OUT.
    try {
        std::vector<uint8_t> bytes(size);
#ifdef VISE_VH_PENGVIN
        read = vise::compat::vh_platform::read_memory(address, bytes.data(), size) ? size : 0u;
        if (read != size) return FALSE;
#else
        if (!ReadProcessMemory(GetCurrentProcess(), address, bytes.data(), size, &read) || read != size) return FALSE;
#endif
        return copy_to_pointer(out, bytes.data(), size);
    } catch (...) { return FALSE; }
}
VH_API BOOL memWrite(void* address, const void* in, size_t size)
{
    if (size == 0) return TRUE;
    if (!address || !in || size > 64u * 1024u * 1024u) return FALSE;
    const auto begin = reinterpret_cast<uintptr_t>(address);
    if (size > UINTPTR_MAX - begin) return FALSE;
    for (uintptr_t at = begin; at < begin + size;) {
#ifdef VISE_VH_PENGVIN
        // VirtualQuery is the host's regions.query; a host without it cannot vouch for a page.
        vise::compat::vh_platform::Region mbi{};
        if (!vise::compat::vh_platform::query_region(at, mbi) || mbi.state != MEM_COMMIT ||
            (mbi.protect & (PAGE_GUARD | PAGE_NOACCESS)) ||
            ((mbi.protect & 0xFFu) != PAGE_READWRITE && (mbi.protect & 0xFFu) != PAGE_WRITECOPY)) return FALSE;
        const auto region = mbi.base;
        if (mbi.size > UINTPTR_MAX - region || region + mbi.size <= at) return FALSE;
        at = region + mbi.size;
#else
        MEMORY_BASIC_INFORMATION mbi{};
        if (!VirtualQuery(reinterpret_cast<void*>(at), &mbi, sizeof(mbi)) || mbi.State != MEM_COMMIT ||
            (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) ||
            ((mbi.Protect & 0xFFu) != PAGE_READWRITE && (mbi.Protect & 0xFFu) != PAGE_WRITECOPY)) return FALSE;
        const auto region = reinterpret_cast<uintptr_t>(mbi.BaseAddress);
        if (mbi.RegionSize > UINTPTR_MAX - region || region + mbi.RegionSize <= at) return FALSE;
        at = region + mbi.RegionSize;
#endif
    }
    try {
        std::vector<uint8_t> bytes(size);
        if (!memRead(in, bytes.data(), size)) return FALSE;
        return copy_to_pointer(address, bytes.data(), size);
    } catch (...) { return FALSE; }
}
VH_API BOOL gameImageSet(void* base, uint64_t size)
{
    if (!base || size < 64u * 1024u * 1024u || size > UINT32_MAX ||
        size > UINTPTR_MAX - reinterpret_cast<uintptr_t>(base)) return FALSE;
    std::array<uint8_t, 4096> header{};
    if (!memRead(base, header.data(), header.size())) return FALSE;
    IMAGE_DOS_HEADER dos{}; std::memcpy(&dos, header.data(), sizeof(dos));
    if (dos.e_magic != IMAGE_DOS_SIGNATURE || dos.e_lfanew < 0 ||
        static_cast<size_t>(dos.e_lfanew) > header.size() - sizeof(IMAGE_NT_HEADERS64)) return FALSE;
    IMAGE_NT_HEADERS64 nt{}; std::memcpy(&nt, header.data() + dos.e_lfanew, sizeof(nt));
    if (nt.Signature != IMAGE_NT_SIGNATURE || nt.FileHeader.Machine != IMAGE_FILE_MACHINE_AMD64 ||
        nt.FileHeader.SizeOfOptionalHeader < sizeof(IMAGE_OPTIONAL_HEADER64) ||
        nt.OptionalHeader.Magic != IMAGE_NT_OPTIONAL_HDR64_MAGIC || nt.OptionalHeader.SizeOfImage != size) return FALSE;
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    if (rt.hinted_image) return FALSE;
    vise_target_image_info_v1 info{}; info.size = sizeof(info);
    if (rt.host && rt.host->target_image && rt.host->target_image(rt.host->ctx, &info) == VISE_OK && info.base_address) return FALSE;
    rt.hinted_image = base; rt.hinted_image_size = size; rt.hinted_timestamp = nt.FileHeader.TimeDateStamp;
    if (rt.services.set_game_image) rt.services.set_game_image(rt.services.ctx, base, size);
#ifndef VISE_VH_PENGVIN // vise_core.dll's export; the port's services carry set_game_image
    else if (const HMODULE core = GetModuleHandleW(L"vise_core.dll")) {
        using Fn = void(VISE_CALL*)(const void*, uint64_t);
        const auto fn = reinterpret_cast<Fn>(reinterpret_cast<void*>(GetProcAddress(core, "vise_core_set_game_image")));
        if (fn) fn(base, size);
    }
#endif
    return TRUE;
}
VH_API void* getGameImage(size_t* size)
{
    if (size) *size = 0;
    auto& rt = runtime();
    { std::scoped_lock lock(rt.mutex);
      if (rt.hinted_image) { if (size) *size = static_cast<size_t>(rt.hinted_image_size); return rt.hinted_image; } }
    const auto* host = game_host();
    vise_target_image_info_v1 info{}; info.size = sizeof(info);
    if (!host || !host->target_image || host->target_image(host->ctx, &info) != VISE_OK || !info.base_address) return nullptr;
    if (size) *size = static_cast<size_t>(info.image_size);
    return reinterpret_cast<void*>(static_cast<uintptr_t>(info.base_address));
}
VH_API int hudPrompt(const char* text) { return hudPromptFor(text, 0x5181713Du); }
VH_API int hudPromptFor(const char* text, uint32_t action)
{
    if (!script_context() || !valid_text(text, 255) || action == 0u) return 0;
    vise_gameui_api_v1 api{};
    if (!ui_api(api)) return 0;
    uint32_t id = 0;
    vise_status_t status = VISE_ERR_NOT_SUPPORTED;
    if (VH_UI_HAS(api, prompt_show_for)) status = api.prompt_show_for(api.ctx, text, action, &id);
    else if (action == 0x5181713Du && VH_UI_HAS(api, prompt_show)) status = api.prompt_show(api.ctx, text, &id);
    if (status != VISE_OK || !id) return 0;
    const HMODULE owner = caller_owner(_ReturnAddress());
    auto& state = extended_state();
    try { std::scoped_lock lock(state.mutex); state.prompts[id] = owner; }
    catch (...) { if (VH_UI_HAS(api, prompt_hide)) api.prompt_hide(api.ctx, id); return 0; }
    return static_cast<int>(id);
}
VH_API BOOL hudPromptPressed(int id)
{
    if (!script_context() || !id) return FALSE;
    vise_gameui_api_v1 api{}; int32_t pressed = 0;
    return ui_api(api) && VH_UI_HAS(api, prompt_pressed) && api.prompt_pressed(api.ctx, static_cast<uint32_t>(id), &pressed) == VISE_OK && pressed;
}
VH_API BOOL hudPromptShown(int id)
{
    if (!script_context() || !id) return FALSE;
    vise_gameui_api_v1 api{}; int32_t shown = 0;
    if (ui_api(api) && VH_UI_HAS(api, prompt_shown))
        return api.prompt_shown(api.ctx, static_cast<uint32_t>(id), &shown) == VISE_OK && shown;
    vise_native_ctx_v1 call{};
    return invoke_game_ctx(vise::natives::HUD::_UI_PROMPT_IS_VALID, {static_cast<uint32_t>(id)}, call) && call.return_count && call.returns[0];
}
VH_API void hudPromptDelete(int id)
{
    if (!id) return;
    vise_gameui_api_v1 api{};
    if (!ui_api(api) || !VH_UI_HAS(api, prompt_hide) || api.prompt_hide(api.ctx, static_cast<uint32_t>(id)) != VISE_OK) return;
    auto& state = extended_state(); std::scoped_lock lock(state.mutex); state.prompts.erase(static_cast<uint32_t>(id));
}
VH_API int audioPlay(const wchar_t* path, float volume, BOOL loop)
{
    return vise::compat::audio_play(path, {}, 0, volume, loop != 0, caller_owner(_ReturnAddress()));
}
VH_API int audioPlayAt(const wchar_t* path, Vector3 pos, float range, float volume, BOOL loop)
{
    if (!std::isfinite(range) || range <= 0) return vise::compat::audio_play(nullptr, pos, range, volume, loop != 0, nullptr);
    return vise::compat::audio_play(path, pos, range, volume, loop != 0, caller_owner(_ReturnAddress()));
}
VH_API int audioError(char* out, int cap) { return vise::compat::audio_error(out, cap); }
VH_API BOOL audioStop(int id) { return vise::compat::audio_stop(id); }
VH_API BOOL audioVolume(int id, float volume) { return vise::compat::audio_volume(id, volume); }
VH_API int audioPlaying(int id) { return vise::compat::audio_playing(id); }
VH_API BOOL audioState(int id, uint64_t* samples, float* volume) { return vise::compat::audio_state(id, samples, volume); }
VH_API BOOL audioMove(int id, Vector3 pos) { return vise::compat::audio_move(id, pos); }
VH_API BOOL mapMarkerColour(int id, uint32_t colour)
{
    if (!script_context()) return FALSE;
    { auto& rt = runtime(); std::scoped_lock lock(rt.mutex);
      if (std::ranges::none_of(rt.map_markers, [id](const auto& m) { return m.id == id; })) return FALSE; }
    auto& state = extended_state(); std::scoped_lock lock(state.mutex);
    auto& previous = state.colours[id];
    if (previous == colour) return TRUE;
    if (previous && !invoke_bool(vise::natives::MAP::BLIP_REMOVE_MODIFIER, {static_cast<uint32_t>(id), previous})) return FALSE;
    if (colour && !invoke_bool(vise::natives::MAP::BLIP_ADD_MODIFIER, {static_cast<uint32_t>(id), colour})) {
        if (previous) (void)invoke_bool(vise::natives::MAP::BLIP_ADD_MODIFIER, {static_cast<uint32_t>(id), previous});
        return FALSE;
    }
    previous = colour; return TRUE;
}
VH_API BOOL mapMarkerSprite(int id, uint32_t sprite)
{
    if (!script_context() || !owned_marker(id)) return FALSE;
    vise_native_ctx_v1 call{};
    return invoke_game_ctx(vise::natives::MAP::SET_BLIP_SPRITE, {static_cast<uint32_t>(id), sprite, 1}, call);
}
VH_API BOOL mapMarkerScale(int id, float scale)
{
    if (!script_context() || !owned_marker(id) || !std::isfinite(scale) || scale <= 0 || scale > 10) return FALSE;
    return invoke_bool(vise::natives::HUD::SET_BLIP_SCALE, {static_cast<uint32_t>(id), f32_to_bits(scale)});
}

#include "vh_registry.inc"

#include "vh_platform.inc"

#include "vh_0200.inc"

#include "vh_0300.inc"
