// ViceHook 0.18.0 - 0.20.0 compatibility implementations.
// Included from vh_0170.inc to share script-context, GameUI, and module-ownership helpers.
namespace {

constexpr uint32_t kStashPathset = 0xA1768710u;
constexpr int64_t kMaxBuckMeDeposit = 16777216;
constexpr size_t kMaxBoneOverrides = 512u;
constexpr size_t kMaxInputClaims = 1024u;
constexpr float kDegToRad = 3.14159265358979323846f / 180.0f;

struct BoneOverrideRec {
    uint64_t ped_a = 0u;
    uint64_t ped_b = 0u;
    int bone_tag = 0;
    uint32_t bone_index = 0u;
    bool has_rotation = false;
    bool has_transform = false;
    float qx = 0.0f, qy = 0.0f, qz = 0.0f, qw = 1.0f;
    float tx = 0.0f, ty = 0.0f, tz = 0.0f;
    float sx = 1.0f, sy = 1.0f, sz = 1.0f;
    HMODULE rot_owner = nullptr;
    HMODULE xform_owner = nullptr;
};

struct InputClaimRec {
    int id = 0;
    HMODULE module = nullptr;
    std::string owner;
    std::string label;
    std::array<int, 3> keys{};
    int count = 0;
};

struct Extended020State {
    std::mutex mutex;
    std::unordered_map<uint32_t, HMODULE> timecycle_vars;
    std::vector<BoneOverrideRec> bone_overrides;
    std::unordered_map<uint64_t, HMODULE> held_dictionaries;
    std::unordered_map<uint64_t, HMODULE> ui_picture_swaps;
    std::vector<InputClaimRec> input_claims;
    int next_claim_id = 1;
};

Extended020State& ext020_state()
{
    static Extended020State state;
    return state;
}

const vise_anim_pose_api_v1* anim_pose_api() noexcept
{
    vise_vh_compat_services_v1 services{};
    {
        auto& rt = runtime();
        std::scoped_lock lock(rt.mutex);
        services = rt.services;
    }
    if (services.size < offsetof(vise_vh_compat_services_v1, get_anim_pose_api) +
                            sizeof(services.get_anim_pose_api) ||
        !services.get_anim_pose_api) {
        return nullptr;
    }
    const vise_anim_pose_api_v1* api = services.get_anim_pose_api(services.ctx);
    if (!api || api->size < sizeof(vise_anim_pose_api_v1) || !api->ctx ||
        !api->set_override || !api->clear_ped || !api->clear_owner || !api->is_hook_active) {
        return nullptr;
    }
    return api;
}

uint64_t bone_owner_tag(HMODULE owner) noexcept
{
    const uint64_t low = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(owner)) & 0xFFFFFFFFull;
    return 0x5648425200000000ull | (low ? low : 1ull);
}

void euler_xyz_deg_to_quat(float dx, float dy, float dz,
                           float& qx, float& qy, float& qz, float& qw) noexcept
{
    const float hx = 0.5f * dx * kDegToRad;
    const float hy = 0.5f * dy * kDegToRad;
    const float hz = 0.5f * dz * kDegToRad;
    const float cx = std::cos(hx), sx = std::sin(hx);
    const float cy = std::cos(hy), sy = std::sin(hy);
    const float cz = std::cos(hz), sz = std::sin(hz);
    // Intrinsic XYZ rotation: q = qx * qy * qz.
    qx = sx * cy * cz + cx * sy * sz;
    qy = cx * sy * cz - sx * cy * sz;
    qz = cx * cy * sz + sx * sy * cz;
    qw = cx * cy * cz - sx * sy * sz;
    const float len = std::sqrt(qx * qx + qy * qy + qz * qz + qw * qw);
    if (len > 0.0f) {
        qx /= len;
        qy /= len;
        qz /= len;
        qw /= len;
    } else {
        qx = qy = qz = 0.0f;
        qw = 1.0f;
    }
}

bool apply_bone_record(const vise_anim_pose_api_v1& api, const BoneOverrideRec& rec) noexcept
{
    if (!rec.has_rotation && !rec.has_transform)
        return true;
    vise_anim_pose_override_v1 ov{};
    ov.size = sizeof(ov);
    ov.bone = rec.bone_index;
    ov.flags = VISE_ANIM_POSE_ADDITIVE;
    ov.weight = 1.0f;
    if (rec.has_rotation) {
        ov.flags |= VISE_ANIM_POSE_WRITE_ROTATION;
        ov.rot_x = rec.qx;
        ov.rot_y = rec.qy;
        ov.rot_z = rec.qz;
        ov.rot_w = rec.qw;
    }
    if (rec.has_transform) {
        ov.flags |= VISE_ANIM_POSE_WRITE_TRANSLATION | VISE_ANIM_POSE_WRITE_SCALE;
        ov.pos_x = rec.tx;
        ov.pos_y = rec.ty;
        ov.pos_z = rec.tz;
        // VISE's additive scale adds (scale_x, scale_y, scale_z) * weight to the bone scale.
        ov.scale_x = rec.sx - 1.0f;
        ov.scale_y = rec.sy - 1.0f;
        ov.scale_z = rec.sz - 1.0f;
    }
    ov.ttl_ms = 0;
    const HMODULE owner = rec.has_rotation ? rec.rot_owner : rec.xform_owner;
    constexpr uint32_t kExtMinSize =
        static_cast<uint32_t>(offsetof(vise::AnimPoseApiExt, clear_ped_handle) +
                              sizeof(decltype(vise::AnimPoseApiExt::clear_ped_handle)));
    if (api.size >= kExtMinSize) {
        const auto* ext = reinterpret_cast<const vise::AnimPoseApiExt*>(&api);
        if (ext->set_override_handle) {
            return ext->set_override_handle(api.ctx, rec.ped_a, rec.ped_b,
                                            bone_owner_tag(owner), &ov) == VISE_OK;
        }
    }
    return api.set_override(api.ctx, rec.ped_a, bone_owner_tag(owner), &ov) == VISE_OK;
}

void clear_bone_ped(const vise_anim_pose_api_v1& api, uint64_t ped_a, uint64_t ped_b) noexcept
{
    constexpr uint32_t kExtMinSize =
        static_cast<uint32_t>(offsetof(vise::AnimPoseApiExt, clear_ped_handle) +
                              sizeof(decltype(vise::AnimPoseApiExt::clear_ped_handle)));
    if (api.size >= kExtMinSize) {
        const auto* ext = reinterpret_cast<const vise::AnimPoseApiExt*>(&api);
        if (ext->clear_ped_handle) {
            (void)ext->clear_ped_handle(api.ctx, ped_a, ped_b);
            return;
        }
    }
    (void)api.clear_ped(api.ctx, ped_a);
}

int normalize_claim_vk(int vk) noexcept
{
    switch (vk) {
    case VK_LSHIFT:
    case VK_RSHIFT:
        return VK_SHIFT;
    case VK_LCONTROL:
    case VK_RCONTROL:
        return VK_CONTROL;
    case VK_LMENU:
    case VK_RMENU:
        return VK_MENU;
    default:
        return vk;
    }
}

bool canonicalize_claim_keys(const int* keys, int count, std::array<int, 3>& out) noexcept
{
    if (!keys || count < 1 || count > 3)
        return false;
    out = {0, 0, 0};
    for (int i = 0; i < count; ++i) {
        const int vk = normalize_claim_vk(keys[i]);
        if (vk <= 0 || vk >= 256)
            return false;
        out[static_cast<size_t>(i)] = vk;
    }
    std::sort(out.begin(), out.begin() + count);
    for (int i = 1; i < count; ++i) {
        if (out[static_cast<size_t>(i)] == out[static_cast<size_t>(i - 1)])
            return false;
    }
    return true;
}

bool same_claim_keys(const std::array<int, 3>& a, int ac, const std::array<int, 3>& b, int bc) noexcept
{
    if (ac != bc)
        return false;
    for (int i = 0; i < ac; ++i) {
        if (a[static_cast<size_t>(i)] != b[static_cast<size_t>(i)])
            return false;
    }
    return true;
}

std::string format_key_combo(const std::array<int, 3>& keys, int count)
{
    std::string out;
    for (int i = 0; i < count; ++i) {
        if (i > 0)
            out += '+';
        char buf[64]{};
        keyToText(keys[static_cast<size_t>(i)], buf, static_cast<int>(sizeof(buf)));
        if (buf[0] != '\0')
            out += buf;
        else {
            char hex[16]{};
            std::snprintf(hex, sizeof(hex), "0x%X", keys[static_cast<size_t>(i)]);
            out += hex;
        }
    }
    return out;
}

std::string module_leaf_utf8(HMODULE mod)
{
    if (!mod)
        return "unknown";
#ifdef VISE_VH_PENGVIN
    try {
        const std::string leaf = vise::compat::vh_platform::module_path(mod).filename().string();
        return leaf.empty() ? std::string("unknown") : leaf;
    } catch (...) {
        return "unknown";
    }
#else
    wchar_t path_buf[MAX_PATH * 2]{};
    const DWORD len = GetModuleFileNameW(mod, path_buf, static_cast<DWORD>(std::size(path_buf)));
    if (len == 0 || len >= std::size(path_buf))
        return "unknown";
    try {
        const auto leaf = std::filesystem::path(path_buf, path_buf + len).filename().wstring();
        const int needed = WideCharToMultiByte(CP_UTF8, 0, leaf.c_str(), static_cast<int>(leaf.size()),
                                               nullptr, 0, nullptr, nullptr);
        if (needed <= 0)
            return "unknown";
        std::string utf8(static_cast<size_t>(needed), '\0');
        WideCharToMultiByte(CP_UTF8, 0, leaf.c_str(), static_cast<int>(leaf.size()),
                            utf8.data(), needed, nullptr, nullptr);
        return utf8;
    } catch (...) {
        return "unknown";
    }
#endif
}

int collect_claim_conflicts_locked(const Extended020State& state, const InputClaimRec& target,
                                   const std::array<int, VH_KEY_COUNT>& hook_keys,
                                   std::string& who)
{
    int count = 0;
    const auto add_who = [&](std::string_view item) {
        if (!who.empty())
            who += ", ";
        who.append(item.data(), item.size());
        ++count;
    };
    if (target.count == 1) {
        const int vk = target.keys[0];
        if (hook_keys[VH_KEY_RELOAD] != 0 && normalize_claim_vk(hook_keys[VH_KEY_RELOAD]) == vk)
            add_who("ViceHook (reload)");
    }
    for (const auto& other : state.input_claims) {
        if (other.id == target.id)
            continue;
        if (same_claim_keys(other.keys, other.count, target.keys, target.count))
            add_who(other.owner + " (" + other.label + ")");
    }
    return count;
}

void extended020_cleanup(HMODULE owner) noexcept
{
    try {
        std::vector<uint32_t> clear_tc;
        std::vector<std::pair<uint64_t, uint64_t>> clear_peds;
        std::vector<BoneOverrideRec> reapply_bones;
        std::vector<uint64_t> release_dicts;
        std::vector<uint64_t> unbind_pics;
        {
            auto& st = ext020_state();
            std::scoped_lock lock(st.mutex);
            for (auto it = st.timecycle_vars.begin(); it != st.timecycle_vars.end();) {
                if (!owner || it->second == owner) {
                    clear_tc.push_back(it->first);
                    it = st.timecycle_vars.erase(it);
                } else {
                    ++it;
                }
            }
            const auto add_clear_ped = [&](uint64_t pa, uint64_t pb) {
                const std::pair<uint64_t, uint64_t> key{pa, pb};
                if (std::ranges::find(clear_peds, key) == clear_peds.end())
                    clear_peds.push_back(key);
            };
            for (auto it = st.bone_overrides.begin(); it != st.bone_overrides.end();) {
                bool touched = false;
                if (it->has_rotation && (!owner || it->rot_owner == owner)) {
                    it->has_rotation = false;
                    it->qx = it->qy = it->qz = 0.0f;
                    it->qw = 1.0f;
                    it->rot_owner = nullptr;
                    touched = true;
                }
                if (it->has_transform && (!owner || it->xform_owner == owner)) {
                    it->has_transform = false;
                    it->tx = it->ty = it->tz = 0.0f;
                    it->sx = it->sy = it->sz = 1.0f;
                    it->xform_owner = nullptr;
                    touched = true;
                }
                if (touched)
                    add_clear_ped(it->ped_a, it->ped_b);
                if (!it->has_rotation && !it->has_transform) {
                    it = st.bone_overrides.erase(it);
                } else {
                    ++it;
                }
            }
            if (owner && !clear_peds.empty()) {
                for (const auto& rec : st.bone_overrides) {
                    if (std::ranges::find(clear_peds, std::pair<uint64_t, uint64_t>{rec.ped_a, rec.ped_b}) !=
                        clear_peds.end()) {
                        reapply_bones.push_back(rec);
                    }
                }
            }
            for (auto it = st.held_dictionaries.begin(); it != st.held_dictionaries.end();) {
                if (!owner || it->second == owner) {
                    release_dicts.push_back(it->first);
                    it = st.held_dictionaries.erase(it);
                } else {
                    ++it;
                }
            }
            for (auto it = st.ui_picture_swaps.begin(); it != st.ui_picture_swaps.end();) {
                if (!owner || it->second == owner) {
                    unbind_pics.push_back(it->first);
                    it = st.ui_picture_swaps.erase(it);
                } else {
                    ++it;
                }
            }
            std::erase_if(st.input_claims, [owner](const InputClaimRec& rec) {
                return !owner || rec.module == owner;
            });
        }
        if (script_context()) {
            for (uint32_t var : clear_tc)
                (void)invoke_bool(vise::core::timecycle_var_clear_native_hash, {var});
        }
        if (const auto* pose = anim_pose_api()) {
            if (!owner) {
                for (const auto& ped : clear_peds)
                    clear_bone_ped(*pose, ped.first, ped.second);
            } else if (!clear_peds.empty()) {
                (void)pose->clear_owner(pose->ctx, bone_owner_tag(owner));
                for (const auto& rec : reapply_bones) {
                    clear_bone_ped(*pose, rec.ped_a, rec.ped_b);
                    (void)apply_bone_record(*pose, rec);
                }
            }
        }
        vise_gameui_api_v1 ui{};
        if ((!release_dicts.empty() || !unbind_pics.empty()) && ui_api(ui)) {
            if (VH_UI_HAS(ui, texture_set_release)) {
                for (uint64_t key : release_dicts)
                    (void)ui.texture_set_release(ui.ctx, key);
            }
            if (VH_UI_HAS(ui, picture_bind)) {
                for (uint64_t key : unbind_pics)
                    (void)ui.picture_bind(ui.ctx, key, 0u);
            }
        }
    } catch (...) {
    }
}

int extended020_feature(const char* name) noexcept
{
    if (!name || !*name)
        return -1;
    if (!std::strcmp(name, "drawImagePart") || !std::strcmp(name, "drawImagePartSdf") ||
        !std::strcmp(name, "inputClaim") || !std::strcmp(name, "inputRelease") ||
        !std::strcmp(name, "inputConflicts") || !std::strcmp(name, "inputClaimsText")) {
        return 1;
    }
    if (!std::strcmp(name, "timecycleVarGet"))
        return nativeExists(vise::core::timecycle_var_get_native_hash) ? 1 : 0;
    if (!std::strcmp(name, "timecycleVarSet"))
        return nativeExists(vise::core::timecycle_var_set_native_hash) ? 1 : 0;
    if (!std::strcmp(name, "timecycleVarClear"))
        return nativeExists(vise::core::timecycle_var_clear_native_hash) ? 1 : 0;
    if (!std::strcmp(name, "pedBoneRotationSet") || !std::strcmp(name, "pedBoneRotationClear")) {
        return anim_pose_api() != nullptr && nativeExists(vise::natives::PED::GET_PED_BONE_INDEX) ? 1 : 0;
    }
    if (!std::strcmp(name, "itemCount")) {
        return nativeExists(vise::natives::INVENTORY::_INVENTORY_GET_INVENTORY_ID_FROM_PED) &&
                       nativeExists(vise::natives::INVENTORY::_INVENTORY_GET_ITEM_QUANTITY_WITH_ITEMID)
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "pictureDictionaryLoad")) {
        vise_gameui_api_v1 api{};
        return ui_api(api) && VH_UI_HAS(api, texture_set_request) && VH_UI_HAS(api, picture_key) && api.available
                   ? 1
                   : 0;
    }
    if (!std::strcmp(name, "uiPictureSwap") || !std::strcmp(name, "uiPictureRestore")) {
        vise_gameui_api_v1 api{};
        return ui_api(api) && VH_UI_HAS(api, picture_bind) && VH_UI_HAS(api, picture_key) && api.available
                   ? 1
                   : 0;
    }
    return -2;
}

} // namespace

// ---- Overlay sub-rectangle & SDF drawing (0.19.0 / 0.20.0) ----------------

VH_API void drawImagePart(int texture, float sx, float sy, float sw, float sh,
                          float x, float y, float w, float h, float opacity)
{
    if (texture <= 0 || !std::isfinite(opacity) || opacity <= 0.0f)
        return;
    const float clamped = std::clamp(opacity, 0.0f, 1.0f);
    const uint32_t alpha = static_cast<uint32_t>(std::lround(clamped * 255.0f)) & 0xFFu;
    const uint32_t rgba = 0xFFFFFF00u | alpha;
    if (layer_record_image_part(static_cast<uint32_t>(texture), sx, sy, sw, sh, x, y, w, h, rgba, false, 0.0f))
        return;
    (void)runtime().overlay.add_image_part(static_cast<uint32_t>(texture), sx, sy, sw, sh, x, y, w, h, rgba);
}

VH_API void drawImagePartSdf(int texture, float sx, float sy, float sw, float sh,
                             float x, float y, float w, float h, uint32_t rgba, float spread)
{
    if (texture <= 0)
        return;
    if (layer_record_image_part(static_cast<uint32_t>(texture), sx, sy, sw, sh, x, y, w, h, rgba, true, spread))
        return;
    (void)runtime().overlay.add_image_part_sdf(static_cast<uint32_t>(texture), sx, sy, sw, sh,
                                               x, y, w, h, rgba, spread);
}

// ---- Game font & button icon atlas (0.19.0 / 0.20.0) ----------------------

VH_API int gameAtlas(int* texture, int* width, int* height, float* em)
{
    if (texture) *texture = -1;
    if (width) *width = 0;
    if (height) *height = 0;
    if (em) *em = 0.0f;
    return -1;
}

VH_API int gameAtlasError(char* out, int cap)
{
    return copy_text("game atlas overlay backend unavailable", out, cap);
}

VH_API BOOL gameAtlasFont(int index, char* name, int cap, float* ascent, float* descent)
{
    (void)index;
    copy_text({}, name, cap);
    if (ascent) *ascent = 0.0f;
    if (descent) *descent = 0.0f;
    return FALSE;
}

VH_API BOOL gameAtlasGlyph(const char* font, uint32_t code, VhAtlasPlace* out)
{
    (void)font;
    (void)code;
    if (out) *out = {};
    return FALSE;
}

VH_API BOOL gameAtlasIcon(const char* name, VhAtlasPlace* out)
{
    (void)name;
    if (out) *out = {};
    return FALSE;
}

VH_API BOOL gameAtlasIconName(int index, char* name, int cap)
{
    (void)index;
    copy_text({}, name, cap);
    return FALSE;
}

VH_API int gameAtlasAt(const char* font, float em, int* texture, int* width, int* height)
{
    (void)font;
    (void)em;
    if (texture) *texture = -1;
    if (width) *width = 0;
    if (height) *height = 0;
    return -1;
}

VH_API int gameAtlasAtError(const char* font, float em, char* out, int cap)
{
    (void)font;
    if (!std::isfinite(em) || em < 8.0f || em > 512.0f)
        return copy_text("em size out of range (8..512)", out, cap);
    return copy_text("game atlas overlay backend unavailable", out, cap);
}

VH_API BOOL gameAtlasAtGlyph(const char* atlasFont, float em, const char* font,
                             uint32_t code, VhAtlasPlace* out)
{
    (void)atlasFont;
    (void)em;
    (void)font;
    (void)code;
    if (out) *out = {};
    return FALSE;
}

VH_API BOOL gameAtlasAtIcon(float em, const char* name, VhAtlasPlace* out)
{
    (void)em;
    (void)name;
    if (out) *out = {};
    return FALSE;
}

VH_API int gameAtlasSdf(const char* font, int* texture, int* width, int* height,
                        float* em, float* spread)
{
    (void)font;
    if (texture) *texture = -1;
    if (width) *width = 0;
    if (height) *height = 0;
    if (em) *em = 0.0f;
    if (spread) *spread = 0.0f;
    return -1;
}

VH_API int gameAtlasSdfError(const char* font, char* out, int cap)
{
    (void)font;
    return copy_text("game SDF atlas overlay backend unavailable", out, cap);
}

VH_API BOOL gameAtlasSdfGlyph(const char* atlasFont, const char* font,
                              uint32_t code, VhAtlasPlace* out)
{
    (void)atlasFont;
    (void)font;
    (void)code;
    if (out) *out = {};
    return FALSE;
}

// ---- Ped bone rotations & transforms (0.20.0 / 0.28.1) --------------------

VH_API BOOL pedBoneRotationSet(Ped ped, int boneTag, float x, float y, float z)
{
    if (!script_context() || !ped.valid() || boneTag <= 0 ||
        !std::isfinite(x) || !std::isfinite(y) || !std::isfinite(z)) {
        return FALSE;
    }
    const auto* pose = anim_pose_api();
    if (!pose)
        return FALSE;
    vise_native_ctx_v1 call{};
    if (!invoke_game_ctx(vise::natives::PED::GET_PED_BONE_INDEX,
                         {ped.a, ped.b, static_cast<uint32_t>(boneTag)}, call) ||
        call.return_count == 0u) {
        return FALSE;
    }
    const int32_t bone_idx = static_cast<int32_t>(call.returns[0]);
    if (bone_idx < 0)
        return FALSE;
    float qx = 0.0f, qy = 0.0f, qz = 0.0f, qw = 1.0f;
    euler_xyz_deg_to_quat(x, y, z, qx, qy, qz, qw);
    const HMODULE owner = caller_owner(_ReturnAddress());
    BoneOverrideRec rec{};
    {
        auto& st = ext020_state();
        std::scoped_lock lock(st.mutex);
        const auto existing = std::ranges::find_if(st.bone_overrides, [&](const BoneOverrideRec& e) {
            return e.ped_a == ped.a && e.ped_b == ped.b && e.bone_tag == boneTag;
        });
        if (existing != st.bone_overrides.end()) {
            rec = *existing;
        } else {
            if (st.bone_overrides.size() >= kMaxBoneOverrides)
                return FALSE;
            rec.ped_a = ped.a;
            rec.ped_b = ped.b;
            rec.bone_tag = boneTag;
        }
        rec.bone_index = static_cast<uint32_t>(bone_idx);
        rec.has_rotation = true;
        rec.qx = qx;
        rec.qy = qy;
        rec.qz = qz;
        rec.qw = qw;
        rec.rot_owner = owner;
    }
    if (!apply_bone_record(*pose, rec))
        return FALSE;
    try {
        auto& st = ext020_state();
        std::scoped_lock lock(st.mutex);
        const auto existing = std::ranges::find_if(st.bone_overrides, [&](const BoneOverrideRec& e) {
            return e.ped_a == ped.a && e.ped_b == ped.b && e.bone_tag == boneTag;
        });
        if (existing != st.bone_overrides.end()) {
            *existing = rec;
        } else if (st.bone_overrides.size() < kMaxBoneOverrides) {
            st.bone_overrides.push_back(rec);
        }
        return TRUE;
    } catch (...) {
        return FALSE;
    }
}

VH_API void pedBoneRotationClear(Ped ped, int boneTag)
{
    if (!script_context() || !ped.valid() || boneTag < 0)
        return;
    const auto* pose = anim_pose_api();
    std::vector<BoneOverrideRec> remaining;
    bool changed = false;
    {
        auto& st = ext020_state();
        std::scoped_lock lock(st.mutex);
        for (auto it = st.bone_overrides.begin(); it != st.bone_overrides.end();) {
            if (it->ped_a == ped.a && it->ped_b == ped.b &&
                (boneTag == 0 || it->bone_tag == boneTag)) {
                if (it->has_rotation) {
                    it->has_rotation = false;
                    it->qx = it->qy = it->qz = 0.0f;
                    it->qw = 1.0f;
                    it->rot_owner = nullptr;
                    changed = true;
                }
                if (!it->has_transform) {
                    it = st.bone_overrides.erase(it);
                    continue;
                }
            }
            ++it;
        }
        if (changed) {
            for (const auto& e : st.bone_overrides) {
                if (e.ped_a == ped.a && e.ped_b == ped.b)
                    remaining.push_back(e);
            }
        }
    }
    if (!pose)
        return;
    if (changed || (boneTag == 0 && remaining.empty())) {
        clear_bone_ped(*pose, ped.a, ped.b);
        for (const auto& rec : remaining)
            (void)apply_bone_record(*pose, rec);
    }
}

VH_API BOOL pedBoneTransformSet(Ped ped, int boneTag,
                                float tx, float ty, float tz,
                                float sx, float sy, float sz)
{
    if (!script_context() || !ped.valid() || boneTag <= 0 ||
        !std::isfinite(tx) || !std::isfinite(ty) || !std::isfinite(tz) ||
        !std::isfinite(sx) || !std::isfinite(sy) || !std::isfinite(sz) ||
        std::fabs(tx) > 1.0f || std::fabs(ty) > 1.0f || std::fabs(tz) > 1.0f ||
        sx < 0.1f || sx > 4.0f || sy < 0.1f || sy > 4.0f || sz < 0.1f || sz > 4.0f) {
        return FALSE;
    }
    const auto* pose = anim_pose_api();
    if (!pose)
        return FALSE;
    vise_native_ctx_v1 call{};
    if (!invoke_game_ctx(vise::natives::PED::GET_PED_BONE_INDEX,
                         {ped.a, ped.b, static_cast<uint32_t>(boneTag)}, call) ||
        call.return_count == 0u) {
        return FALSE;
    }
    const int32_t bone_idx = static_cast<int32_t>(call.returns[0]);
    if (bone_idx < 0)
        return FALSE;
    const HMODULE owner = caller_owner(_ReturnAddress());
    BoneOverrideRec rec{};
    {
        auto& st = ext020_state();
        std::scoped_lock lock(st.mutex);
        const auto existing = std::ranges::find_if(st.bone_overrides, [&](const BoneOverrideRec& e) {
            return e.ped_a == ped.a && e.ped_b == ped.b && e.bone_tag == boneTag;
        });
        if (existing != st.bone_overrides.end()) {
            rec = *existing;
        } else {
            if (st.bone_overrides.size() >= kMaxBoneOverrides)
                return FALSE;
            rec.ped_a = ped.a;
            rec.ped_b = ped.b;
            rec.bone_tag = boneTag;
        }
        rec.bone_index = static_cast<uint32_t>(bone_idx);
        rec.has_transform = true;
        rec.tx = tx;
        rec.ty = ty;
        rec.tz = tz;
        rec.sx = sx;
        rec.sy = sy;
        rec.sz = sz;
        rec.xform_owner = owner;
    }
    if (!apply_bone_record(*pose, rec))
        return FALSE;
    try {
        auto& st = ext020_state();
        std::scoped_lock lock(st.mutex);
        const auto existing = std::ranges::find_if(st.bone_overrides, [&](const BoneOverrideRec& e) {
            return e.ped_a == ped.a && e.ped_b == ped.b && e.bone_tag == boneTag;
        });
        if (existing != st.bone_overrides.end()) {
            *existing = rec;
        } else if (st.bone_overrides.size() < kMaxBoneOverrides) {
            st.bone_overrides.push_back(rec);
        }
        return TRUE;
    } catch (...) {
        return FALSE;
    }
}

VH_API void pedBoneTransformClear(Ped ped, int boneTag)
{
    if (!script_context() || !ped.valid() || boneTag < 0)
        return;
    const auto* pose = anim_pose_api();
    std::vector<BoneOverrideRec> remaining;
    bool changed = false;
    {
        auto& st = ext020_state();
        std::scoped_lock lock(st.mutex);
        for (auto it = st.bone_overrides.begin(); it != st.bone_overrides.end();) {
            if (it->ped_a == ped.a && it->ped_b == ped.b &&
                (boneTag == 0 || it->bone_tag == boneTag)) {
                if (it->has_transform) {
                    it->has_transform = false;
                    it->tx = it->ty = it->tz = 0.0f;
                    it->sx = it->sy = it->sz = 1.0f;
                    it->xform_owner = nullptr;
                    changed = true;
                }
                if (!it->has_rotation) {
                    it = st.bone_overrides.erase(it);
                    continue;
                }
            }
            ++it;
        }
        if (changed) {
            for (const auto& e : st.bone_overrides) {
                if (e.ped_a == ped.a && e.ped_b == ped.b)
                    remaining.push_back(e);
            }
        }
    }
    if (!pose)
        return;
    if (changed || (boneTag == 0 && remaining.empty())) {
        clear_bone_ped(*pose, ped.a, ped.b);
        for (const auto& rec : remaining)
            (void)apply_bone_record(*pose, rec);
    }
}

// ---- Picture dictionaries, map sprites & UI picture swaps (0.20.0) --------

VH_API int pictureDictionaryLoad(const char* dictionary)
{
    if (!script_context() || !valid_text(dictionary, 255u))
        return -1;
    vise_gameui_api_v1 api{};
    if (!ui_api(api) || !VH_UI_HAS(api, texture_set_request) || !VH_UI_HAS(api, picture_key) || !api.available)
        return -1;
    const uint64_t key = api.picture_key(api.ctx, dictionary);
    if (key == 0u)
        return -1;
    int32_t loaded = 0;
    if (api.texture_set_request(api.ctx, key, &loaded) != VISE_OK)
        return -1;
    const HMODULE owner = caller_owner(_ReturnAddress());
    try {
        auto& st = ext020_state();
        std::scoped_lock lock(st.mutex);
        st.held_dictionaries.try_emplace(key, owner);
    } catch (...) {
    }
    return loaded ? 1 : 0;
}

VH_API uint32_t mapSpriteAdd(const char* dictionary, const char* texture)
{
    (void)dictionary;
    (void)texture;
    return 0u;
}

VH_API BOOL mapSpriteSwap(uint32_t sprite, const char* dictionary, const char* texture)
{
    (void)sprite;
    (void)dictionary;
    (void)texture;
    return FALSE;
}

VH_API void mapSpriteRestore(uint32_t sprite)
{
    (void)sprite;
}

VH_API BOOL uiPictureSwap(uint64_t key, const char* dictionary, const char* texture)
{
    if (!script_context() || key == 0u || !valid_text(dictionary, 255u) || !valid_text(texture, 255u))
        return FALSE;
    vise_gameui_api_v1 api{};
    if (!ui_api(api) || !VH_UI_HAS(api, picture_bind) || !VH_UI_HAS(api, picture_key) || !api.available)
        return FALSE;
    const uint64_t pic_key = api.picture_key(api.ctx, texture);
    if (pic_key == 0u)
        return FALSE;
    if (api.picture_bind(api.ctx, key, pic_key) != VISE_OK)
        return FALSE;
    const HMODULE owner = caller_owner(_ReturnAddress());
    try {
        auto& st = ext020_state();
        std::scoped_lock lock(st.mutex);
        st.ui_picture_swaps[key] = owner;
    } catch (...) {
    }
    return TRUE;
}

VH_API void uiPictureRestore(uint64_t key)
{
    if (!script_context())
        return;
    vise_gameui_api_v1 api{};
    if (!ui_api(api) || !VH_UI_HAS(api, picture_bind))
        return;
    if (key != 0u) {
        (void)api.picture_bind(api.ctx, key, 0u);
        auto& st = ext020_state();
        std::scoped_lock lock(st.mutex);
        st.ui_picture_swaps.erase(key);
        return;
    }
    std::vector<uint64_t> all;
    {
        auto& st = ext020_state();
        std::scoped_lock lock(st.mutex);
        for (const auto& pair : st.ui_picture_swaps)
            all.push_back(pair.first);
        st.ui_picture_swaps.clear();
    }
    for (uint64_t k : all)
        (void)api.picture_bind(api.ctx, k, 0u);
}

// ---- Inventory, awards, shops, streamed files (0.19.0) --------------------

VH_API int itemCount(Ped ped, uint32_t itemKey)
{
    if (!script_context() || !ped.valid() || itemKey == 0u)
        return -1;
    if (!nativeExists(vise::natives::INVENTORY::_INVENTORY_GET_INVENTORY_ID_FROM_PED) ||
        !nativeExists(vise::natives::INVENTORY::_INVENTORY_GET_ITEM_QUANTITY_WITH_ITEMID)) {
        return -1;
    }
    vise_native_ctx_v1 inv_call{};
    if (!invoke_game_ctx(vise::natives::INVENTORY::_INVENTORY_GET_INVENTORY_ID_FROM_PED,
                         {ped.a, ped.b}, inv_call) ||
        inv_call.return_count == 0u) {
        return -1;
    }
    const int32_t inv_id = static_cast<int32_t>(inv_call.returns[0]);
    if (inv_id <= 0)
        return -1;
    vise_native_ctx_v1 qty_call{};
    if (!invoke_game_ctx(vise::natives::INVENTORY::_INVENTORY_GET_ITEM_QUANTITY_WITH_ITEMID,
                         {static_cast<uint64_t>(static_cast<uint32_t>(inv_id)), itemKey, 0u}, qty_call) ||
        qty_call.return_count == 0u) {
        return -1;
    }
    int count = static_cast<int>(qty_call.returns[0]);
    if (count == 0 && nativeExists(vise::core::wardrobe_has_item_native_hash)) {
        vise_native_ctx_v1 wrd_call{};
        if (invoke_game_ctx(vise::core::wardrobe_has_item_native_hash, {ped.a, ped.b, itemKey}, wrd_call) &&
            wrd_call.return_count > 0u && wrd_call.returns[0] != 0u) {
            count = 1;
        }
    }
    return count < 0 ? 0 : count;
}

VH_API uint32_t itemAwardGrant(uint32_t award)
{
    (void)award;
    return 0u;
}

VH_API BOOL shopItemAdd(uint32_t shop, uint32_t item, uint32_t category)
{
    (void)shop;
    (void)item;
    (void)category;
    return FALSE;
}

VH_API BOOL shopItemRemove(uint32_t shop, uint32_t item, uint32_t category)
{
    (void)shop;
    (void)item;
    (void)category;
    return FALSE;
}

VH_API int shopItems(uint32_t shop, uint32_t* out, int cap)
{
    (void)shop;
    (void)out;
    (void)cap;
    return -1;
}

VH_API int streamFiles(uint32_t type, VhStreamFile* out, int cap)
{
    (void)type;
    (void)out;
    (void)cap;
    return -1;
}

// ---- Timecycle variable overrides (0.18.0) --------------------------------

VH_API BOOL timecycleVarGet(uint32_t var, float* value)
{
    if (!script_context() || var == 0u || !value)
        return FALSE;
    vise_native_ctx_v1 call{};
    if (!invoke_game_ctx(vise::core::timecycle_var_get_native_hash, {var}, call) ||
        call.return_count == 0u) {
        return FALSE;
    }
    const float v = bits_to_f32(static_cast<uint32_t>(call.returns[0] & 0xFFFFFFFFu));
    if (!std::isfinite(v))
        return FALSE;
    *value = v;
    return TRUE;
}

VH_API BOOL timecycleVarSet(uint32_t var, float value)
{
    if (!script_context() || var == 0u || !std::isfinite(value))
        return FALSE;
    if (!invoke_bool(vise::core::timecycle_var_set_native_hash, {var, f32_to_bits(value)}))
        return FALSE;
    const HMODULE owner = caller_owner(_ReturnAddress());
    try {
        auto& st = ext020_state();
        std::scoped_lock lock(st.mutex);
        st.timecycle_vars[var] = owner;
    } catch (...) {
    }
    return TRUE;
}

VH_API void timecycleVarClear(uint32_t var)
{
    if (!script_context())
        return;
    if (var != 0u) {
        (void)invoke_bool(vise::core::timecycle_var_clear_native_hash, {var});
        auto& st = ext020_state();
        std::scoped_lock lock(st.mutex);
        st.timecycle_vars.erase(var);
        return;
    }
    std::vector<uint32_t> all;
    {
        auto& st = ext020_state();
        std::scoped_lock lock(st.mutex);
        for (const auto& pair : st.timecycle_vars)
            all.push_back(pair.first);
        st.timecycle_vars.clear();
    }
    for (uint32_t v : all)
        (void)invoke_bool(vise::core::timecycle_var_clear_native_hash, {v});
}

// ---- Script access (0.19.0) -----------------------------------------------

VH_API int scriptList(uint32_t* ids, uint32_t* hashes, int cap)
{
    (void)ids;
    (void)hashes;
    (void)cap;
    return -1;
}

VH_API void* scriptStatics(uint32_t threadId, uint32_t module)
{
    (void)threadId;
    (void)module;
    return nullptr;
}

VH_API BOOL scriptFunctionCall(uint32_t program, uint32_t offset,
                               const uint64_t* args, int argc, uint64_t* ret, int retc)
{
    (void)program;
    (void)offset;
    (void)args;
    (void)argc;
    (void)ret;
    (void)retc;
    return FALSE;
}

VH_API BOOL scriptNativeAs(uint32_t threadId, uint64_t native,
                           const uint64_t* args, int argc, uint64_t* ret, int retc)
{
    (void)threadId;
    (void)native;
    (void)args;
    (void)argc;
    (void)ret;
    (void)retc;
    return FALSE;
}

// ---- Engine function & field reflection (0.20.0) --------------------------

VH_API void* gameFn(const char* name)
{
    (void)name;
    return nullptr;
}

VH_API int gameFieldInfo(const char* name, char* out, int cap)
{
    (void)name;
    copy_text({}, out, cap);
    return -1;
}

VH_API BOOL gameFieldGet(Entity e, const char* name, double* value)
{
    (void)e;
    (void)name;
    if (value) *value = 0.0;
    return FALSE;
}

VH_API BOOL gameFieldSet(Entity e, const char* name, double value)
{
    (void)e;
    (void)name;
    (void)value;
    return FALSE;
}

// ---- Input claim & conflict registry (0.20.0) -----------------------------

VH_API int inputClaim(HMODULE module, const char* owner, const int* keys, int count,
                      const char* label)
{
    std::array<int, 3> canon{};
    if (!canonicalize_claim_keys(keys, count, canon) || !valid_text(label, 128u))
        return 0;
    if (owner && *owner && !valid_text(owner, 128u))
        return 0;
    std::array<int, VH_KEY_COUNT> hook_keys{};
    {
        auto& rt = runtime();
        std::scoped_lock lock(rt.mutex);
        hook_keys = rt.hook_keys;
    }
    try {
        std::string owner_str = (owner && *owner) ? std::string(owner) : module_leaf_utf8(module);
        int id = 0;
        std::string conflict_log;
        {
            auto& st = ext020_state();
            std::scoped_lock lock(st.mutex);
            if (st.next_claim_id == INT_MAX || st.input_claims.size() >= kMaxInputClaims)
                return 0;
            id = st.next_claim_id++;
            InputClaimRec rec{id, module, std::move(owner_str), std::string(label), canon, count};
            std::string who;
            if (collect_claim_conflicts_locked(st, rec, hook_keys, who) > 0) {
                conflict_log = "input conflict for " + format_key_combo(canon, count) + ": " +
                               rec.owner + " (" + rec.label + ") conflicts with " + who;
            }
            st.input_claims.push_back(std::move(rec));
        }
        if (!conflict_log.empty())
            logLine(conflict_log.c_str());
        return id;
    } catch (...) {
        return 0;
    }
}

VH_API void inputRelease(int id)
{
    if (id <= 0)
        return;
    auto& st = ext020_state();
    std::scoped_lock lock(st.mutex);
    std::erase_if(st.input_claims, [id](const InputClaimRec& rec) { return rec.id == id; });
}

VH_API int inputConflicts(int id, char* out, int cap)
{
    if (id <= 0) {
        copy_text({}, out, cap);
        return -1;
    }
    std::array<int, VH_KEY_COUNT> hook_keys{};
    {
        auto& rt = runtime();
        std::scoped_lock lock(rt.mutex);
        hook_keys = rt.hook_keys;
    }
    try {
        auto& st = ext020_state();
        std::scoped_lock lock(st.mutex);
        const auto it = std::ranges::find_if(st.input_claims, [id](const InputClaimRec& r) { return r.id == id; });
        if (it == st.input_claims.end()) {
            copy_text({}, out, cap);
            return -1;
        }
        std::string who;
        const int conflicts = collect_claim_conflicts_locked(st, *it, hook_keys, who);
        copy_text(who, out, cap);
        return conflicts;
    } catch (...) {
        copy_text({}, out, cap);
        return -1;
    }
}

VH_API int inputClaimsText(char* out, int cap)
{
    std::array<int, VH_KEY_COUNT> hook_keys{};
    {
        auto& rt = runtime();
        std::scoped_lock lock(rt.mutex);
        hook_keys = rt.hook_keys;
    }
    try {
        std::string text;
        {
            auto& st = ext020_state();
            std::scoped_lock lock(st.mutex);
            for (const auto& rec : st.input_claims) {
                text += format_key_combo(rec.keys, rec.count);
                text += ": ";
                text += rec.owner;
                text += " - ";
                text += rec.label;
                text += '\n';
            }
        }
        text += "--\n";
        if (hook_keys[VH_KEY_RELOAD] != 0) {
            const std::array<int, 3> k{hook_keys[VH_KEY_RELOAD], 0, 0};
            text += format_key_combo(k, 1) + ": ViceHook - Reload plugins\n";
        }
        text += "F4: VISE - Mod menu\n";
        return copy_text(text, out, cap);
    } catch (...) {
        return copy_text({}, out, cap);
    }
}
