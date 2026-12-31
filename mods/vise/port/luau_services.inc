// Host adapters for the VISE 0.9.1 pose, shop, and wheel catalog services.
using TitleNativeHandler = void (VISE_GAME_CALL *)(TitleNativeContext*);

struct ServiceDetour {
    uintptr_t site = 0;

    bool install(void* target, void* detour, std::span<const uint8_t> expected,
                 std::string* error, uintptr_t* original) noexcept
    {
        const auto addr = reinterpret_cast<uintptr_t>(target);
        if (!pengvin_vise_install_detour(target, expected.data(), 6u, detour,
                                         reinterpret_cast<void**>(original))) {
            const char* const reason = pengvin_vise_last_detour_refusal();
            *error = std::string("PengVIn refused the verified detour") + (reason ? ": " : "") +
                     (reason ? reason : "");
            return false;
        }
        site = addr;
        return true;
    }

    bool installed() const noexcept { return site != 0; }

    bool uninstall() noexcept
    {
        if (!site)
            return true;
        if (!pengvin_vise_remove_detour(reinterpret_cast<void*>(site)))
            return false;
        site = 0;
        return true;
    }
};

bool is_readable_addr(uintptr_t address, size_t size) noexcept
{
    return g_host && g_host->memory.is_readable && g_host->memory.is_readable(address, size);
}

bool is_exec_in_image_bounds(uintptr_t addr, uint64_t base, uint32_t size) noexcept
{
    if (!base || addr < base || addr - base >= size)
        return false;
    const auto image = std::span(reinterpret_cast<const std::byte*>(base), size);
    for (const auto& range : vise::core::executable_code_ranges(image, size)) {
        const auto offset = addr - base;
        if (offset >= range.rva && offset - range.rva < range.size)
            return true;
    }
    return false;
}

void log_runtime_message(vise_log_level_t level, std::string_view message) noexcept
{
    if (g_core)
        g_core->log(level, message);
}

void log_runtime_info(std::string_view message) noexcept
{
    log_runtime_message(VISE_LOG_INFO, message);
}

void log_runtime_fault(std::string_view prefix, const void* target,
                       const vise::core::FaultReport& fault) noexcept
{
    char message[256];
    std::snprintf(message, sizeof(message), "%.*s (target %p, exception 0x%x)",
                  static_cast<int>(prefix.size()), prefix.data(), target, fault.exception_code);
    log_msg(VISE_LOG_WARN, message);
}

using PoseFkFn = void (VISE_GAME_CALL *)(void* state, float* frame, const vise::ChannelRecord* records);
using PedFromHandleFn = void* (VISE_GAME_CALL *)(const uint64_t* handle_16b);
using PedSkeletonOfFn = void* (VISE_GAME_CALL *)(void* ped);

struct AnimPoseHookState {
    ServiceDetour hook;
    uintptr_t original = 0;
    std::atomic<bool> disabled{false};
    std::atomic<bool> has_overrides{false};
    vise::AnimPoseManager manager{};
};

// Never freed after hook installation so any FK worker exiting the detour stays valid.
std::atomic<AnimPoseHookState*> g_anim_pose_hook{nullptr};

struct PoseFkApplyCtx {
    AnimPoseHookState* bridge = nullptr;
    void* state = nullptr;
    float* frame = nullptr;
    const vise::ChannelRecord* records = nullptr;
};

void pose_fk_apply_thunk(void* raw)
{
    auto& ctx = *static_cast<PoseFkApplyCtx*>(raw);
    if (ctx.bridge == nullptr || ctx.state == nullptr || ctx.frame == nullptr || ctx.records == nullptr)
        return;
    const auto state_addr = reinterpret_cast<uint64_t>(ctx.state);
    if (!ctx.bridge->manager.acquire().contains_ped(state_addr))
        return;

    // +0x14 group count, then an inline array of group pointers at +0x18.
    // group+0x6C is a u16 bone count. A cutscene, streamed, or non-human
    // skeleton that does not match this layout must miss. Channel indices
    // must not invent a write window of their own.
    const uint32_t bone_count = vise::pose_skeleton_bone_count(ctx.state, &is_readable_addr);
    if (bone_count == 0u)
        return;
    const std::size_t record_bytes = bone_count * sizeof(vise::ChannelRecord);
    if (!is_readable_addr(reinterpret_cast<uintptr_t>(ctx.records), record_bytes))
        return;

    const std::size_t readable_bytes = readable_run_from(
        reinterpret_cast<uint64_t>(ctx.frame), vise::kPoseMaxFrameFloats * sizeof(float));
    const std::size_t readable_floats = readable_bytes / sizeof(float);
    const std::size_t frame_floats =
        vise::pose_fk_frame_span(ctx.records, bone_count, readable_floats);
    if (frame_floats == 0u)
        return;

    (void)ctx.bridge->manager.apply_to_frame(ctx.frame, frame_floats, ctx.records, bone_count,
                                             state_addr, /*skip_shared_standin=*/true);
}

void VISE_GAME_CALL pose_fk_detour(void* state, float* frame, const vise::ChannelRecord* records)
{
    auto* const bridge = g_anim_pose_hook.load(std::memory_order_acquire);
    if (!bridge)
        return;
    auto* const original = reinterpret_cast<PoseFkFn>(std::atomic_ref(bridge->original).load(std::memory_order_acquire));
    if (!original)
        return;
    if (!bridge->disabled.load(std::memory_order_acquire) &&
        bridge->has_overrides.load(std::memory_order_acquire) &&
        state != nullptr && frame != nullptr && records != nullptr) {
        PoseFkApplyCtx ctx{bridge, state, frame, records};
        const auto fault = vise::core::invoke_guarded(&pose_fk_apply_thunk, &ctx);
        if (fault.faulted) {
            bridge->disabled.store(true, std::memory_order_release);
            log_runtime_fault("anim pose FK detour faulted; disabled: ", state, fault);
        }
    }
    original(state, frame, records);
}

struct AnimPoseBridge {
    static constexpr uint32_t kPedSkeletonOfRva = 0x04E258A0u;
    static constexpr uint32_t kPedFromHandleRva = 0x0526E340u;
    static constexpr std::array<uint8_t, 16> kPedSkeletonPrologue = {
        0x56u, 0x48u, 0x83u, 0xECu, 0x20u, 0x48u, 0x89u, 0xCEu,
        0xE8u, 0x43u, 0x00u, 0x00u, 0x00u, 0x48u, 0x85u, 0xC0u,
    };

    struct PedResolveCtx {
        PedFromHandleFn ped_from_handle = nullptr;
        PedSkeletonOfFn ped_skeleton_of = nullptr;
        uint64_t ped_lo = 0u;
        uint64_t ped_hi = 0u;
        uint64_t out_state = 0u;
        uint32_t out_bone_count = 0u;
    };

    static void resolve_pose_state_thunk(void* raw)
    {
        auto& ctx = *static_cast<PedResolveCtx*>(raw);
        vise::PoseResolveFns fns;
        // PengVIn: a lone readable CPed* is used as it is, without asking the handle table first.
        const bool raw_ped = ctx.ped_hi == 0u && ctx.ped_lo >= 0x100000000ULL &&
                             is_readable_addr(static_cast<uintptr_t>(ctx.ped_lo), 0x100u);
        fns.ped_from_handle = raw_ped ? nullptr : ctx.ped_from_handle;
        fns.ped_skeleton_of = ctx.ped_skeleton_of;
        fns.readable = &is_readable_addr;
        const vise::PoseResolveResult resolved = vise::resolve_pose_ped(ctx.ped_lo, ctx.ped_hi, fns);
        if (resolved.state != nullptr)
            ctx.out_state = reinterpret_cast<uint64_t>(resolved.state);
        ctx.out_bone_count = resolved.bone_count;
    }

    static PedResolveCtx resolve_handle_locked(const AnimPoseBridge& self, uint64_t ped_lo, uint64_t ped_hi)
    {
        PedResolveCtx rctx;
        rctx.ped_from_handle = self.ped_from_handle;
        rctx.ped_skeleton_of = self.ped_skeleton_of;
        rctx.ped_lo = ped_lo;
        rctx.ped_hi = ped_hi;
        const auto fault = vise::core::invoke_guarded(&resolve_pose_state_thunk, &rctx);
        if (fault.faulted)
            rctx.out_state = 0u;
        return rctx;
    }

    // weight, blend, and ttl_ms are one value for every bone on this owner+ped.
    // set_override_handle writes them from that call. A batch writes them once;
    // every row must already agree. Bones differ only in rot, pos, and scale.
    struct OwnerPedEntry {
        uint64_t owner = 0u;
        uint64_t ped_lo = 0u;
        uint64_t ped_hi = 0u;
        uint64_t state_addr = 0u;
        float weight = 1.0f;
        vise::PoseBlend blend = vise::PoseBlend::replace;
        int64_t ttl_ms = 0;
        std::vector<vise::BoneOverride> bones;
    };

    struct BatchApplyUser {
        AnimPoseBridge* self = nullptr;
        uint64_t ped_lo = 0u;
        uint64_t ped_hi = 0u;
        uint64_t owner = 0u;
        OwnerPedEntry* entry = nullptr;
    };

    void* fk_target = nullptr;
    PedFromHandleFn ped_from_handle = nullptr;
    PedSkeletonOfFn ped_skeleton_of = nullptr;
    AnimPoseHookState* hook_state = nullptr;
    std::mutex mutex{};
    std::vector<OwnerPedEntry> entries{};
    vise::AnimPoseApiExt api_table{};

    AnimPoseBridge() noexcept
    {
        api_table.base.size = static_cast<uint32_t>(sizeof(api_table));
        api_table.base.reserved = 0u;
        api_table.base.ctx = this;
        api_table.base.set_override = &AnimPoseBridge::c_set_override;
        api_table.base.clear_ped = &AnimPoseBridge::c_clear_ped;
        api_table.base.clear_owner = &AnimPoseBridge::c_clear_owner;
        api_table.base.is_hook_active = &AnimPoseBridge::c_is_hook_active;
        api_table.set_override_handle = &AnimPoseBridge::c_set_override_handle;
        api_table.clear_ped_handle = &AnimPoseBridge::c_clear_ped_handle;
        api_table.clear_bone_handle = &AnimPoseBridge::c_clear_bone_handle;
        api_table.bone_count = &AnimPoseBridge::c_bone_count;
        api_table.resolve_bone_name = &AnimPoseBridge::c_resolve_bone_name;
        api_table.set_overrides_batch = &AnimPoseBridge::c_set_overrides_batch;
        api_table.base.resolve_ped_handle = &AnimPoseBridge::c_resolve_ped_handle;
    }

    static vise_status_t VISE_CALL c_resolve_ped_handle(
        void* ctx, uint64_t lo, uint64_t hi, uint64_t* out) noexcept
    {
        if (!ctx || !out || (!lo && !hi))
            return VISE_ERR_INVALID_ARG;
        const auto fn = static_cast<const AnimPoseBridge*>(ctx)->ped_from_handle;
        if (!fn || !has_valid_title_thread())
            return VISE_ERR_UNAVAILABLE;
        struct Resolve {
            PedFromHandleFn fn;
            uint64_t handle[2];
            void* ped = nullptr;
        } resolve{fn, {lo, hi}};
        const auto fault = vise::core::invoke_guarded([](void* raw) {
            auto& call = *static_cast<Resolve*>(raw);
            call.ped = call.fn(call.handle);
        }, &resolve);
        if (fault.faulted || !resolve.ped)
            return VISE_ERR_NOT_FOUND;
        *out = reinterpret_cast<uintptr_t>(resolve.ped);
        return VISE_OK;
    }

    void locate(uint64_t image_base, uint32_t image_size) noexcept
    {
        const auto verified = [=](uintptr_t address, std::span<const uint8_t> prologue) -> void* {
            if (!is_exec_in_image_bounds(address, image_base, image_size) ||
                prologue.size() > image_base + image_size - address ||
                !is_readable_addr(address, prologue.size())) {
                return nullptr;
            }
            auto* const code = reinterpret_cast<void*>(address);
            return std::memcmp(code, prologue.data(), prologue.size()) == 0 ? code : nullptr;
        };
        fk_target = verified(image_base + vise::kPoseFkRva,
                             std::span<const uint8_t>(vise::kPoseFkPrologue, vise::kPoseFkPrologueSize));
        ped_from_handle = reinterpret_cast<PedFromHandleFn>(
            verified(image_base + kPedFromHandleRva, vise::core::clothing_ped_from_handle_prologue_1_0_2_1));
        ped_skeleton_of = reinterpret_cast<PedSkeletonOfFn>(
            verified(image_base + kPedSkeletonOfRva, kPedSkeletonPrologue));
    }

    [[nodiscard]] bool ready() const noexcept
    {
        return fk_target != nullptr && ped_from_handle != nullptr && ped_skeleton_of != nullptr;
    }

    [[nodiscard]] bool ensure_installed_locked() noexcept
    {
        if (hook_state != nullptr)
            return !hook_state->disabled.load(std::memory_order_acquire);
        if (!ready())
            return false;
        auto state = std::unique_ptr<AnimPoseHookState>(new (std::nothrow) AnimPoseHookState());
        if (!state)
            return false;
        auto* const prev = g_anim_pose_hook.exchange(state.get(), std::memory_order_acq_rel);
        std::string err;
        // First 6 bytes of 0x04DA5740 are push r15; push r14; push r13 (position-independent).
        if (!state->hook.install(
                fk_target, reinterpret_cast<void*>(&pose_fk_detour),
                std::span<const uint8_t>(vise::kPoseFkPrologue, vise::kPoseFkPrologueSize),
                &err, &state->original)) {
            g_anim_pose_hook.store(prev, std::memory_order_release);
            log_runtime_message(VISE_LOG_WARN,
                                std::string("anim pose FK hook install failed: ") + err);
            return false;
        }
        hook_state = state.release();
        log_runtime_info("anim pose FK hook installed at 0x04DA5740");
        return true;
    }

    void sync_has_overrides_locked() noexcept
    {
        if (hook_state) {
            hook_state->has_overrides.store(!entries.empty(), std::memory_order_release);
        }
    }

    static bool entry_matches(const OwnerPedEntry& entry, uint64_t ped_lo, uint64_t ped_hi,
                              uint64_t state_addr) noexcept
    {
        if (entry.ped_lo == ped_lo && entry.ped_hi == ped_hi)
            return true;
        return state_addr != 0u && entry.state_addr == state_addr;
    }

    static vise_status_t set_override_impl(void* ctx, uint64_t ped_lo, uint64_t ped_hi, uint64_t owner_tag,
                                           const vise_anim_pose_override_v1* ov) noexcept
    {
        if (!ctx || !ov || owner_tag == 0u || (ped_lo == 0u && ped_hi == 0u))
            return VISE_ERR_INVALID_ARG;
        constexpr uint32_t kKnownPoseFlags =
            VISE_ANIM_POSE_WRITE_ROTATION | VISE_ANIM_POSE_WRITE_TRANSLATION |
            VISE_ANIM_POSE_WRITE_SCALE | VISE_ANIM_POSE_ADDITIVE;
        if ((ov->flags & ~kKnownPoseFlags) != 0u)
            return VISE_ERR_INVALID_ARG;
        constexpr uint32_t kLegacyOverrideSize =
            static_cast<uint32_t>(offsetof(vise_anim_pose_override_v1, scale_x));
#if UINTPTR_MAX == UINT64_MAX
        static_assert(offsetof(vise_anim_pose_override_v1, scale_x) == 56u,
                      "legacy pose override ends at scale_x");
        static_assert(sizeof(vise_anim_pose_override_v1) == 72u, "pose override with scale is 72 bytes");
#endif
        const bool wants_scale = (ov->flags & VISE_ANIM_POSE_WRITE_SCALE) != 0u;
        const uint32_t min_size = wants_scale
                                      ? static_cast<uint32_t>(sizeof(vise_anim_pose_override_v1))
                                      : kLegacyOverrideSize;
        if (ov->size < min_size)
            return VISE_ERR_INVALID_ARG;
        if (wants_scale &&
            (!std::isfinite(ov->scale_x) || !std::isfinite(ov->scale_y) || !std::isfinite(ov->scale_z)))
            return VISE_ERR_INVALID_ARG;
        auto& self = *static_cast<AnimPoseBridge*>(ctx);
        std::lock_guard<std::mutex> lock(self.mutex);
        if (!self.ensure_installed_locked())
            return VISE_ERR_UNAVAILABLE;

        const PedResolveCtx rctx = resolve_handle_locked(self, ped_lo, ped_hi);
        if (rctx.out_state == 0u)
            return VISE_ERR_NOT_FOUND;
        if (rctx.out_bone_count > 0u && ov->bone >= rctx.out_bone_count)
            return VISE_ERR_NOT_FOUND;

        vise::BoneOverride bone{};
        bone.bone = ov->bone;
        bone.write_rotation = (ov->flags & VISE_ANIM_POSE_WRITE_ROTATION) != 0u;
        bone.write_translation = (ov->flags & VISE_ANIM_POSE_WRITE_TRANSLATION) != 0u;
        bone.write_scale = wants_scale;
        bone.rotation = {ov->rot_x, ov->rot_y, ov->rot_z, ov->rot_w};
        bone.translation = {ov->pos_x, ov->pos_y, ov->pos_z};
        if (wants_scale)
            bone.scale = {ov->scale_x, ov->scale_y, ov->scale_z};

        OwnerPedEntry* target_entry = nullptr;
        for (auto& entry : self.entries) {
            if (entry.owner == owner_tag && entry_matches(entry, ped_lo, ped_hi, rctx.out_state)) {
                entry.ped_lo = ped_lo;
                entry.ped_hi = ped_hi;
                entry.state_addr = rctx.out_state;
                target_entry = &entry;
                break;
            }
        }
        if (!target_entry) {
            OwnerPedEntry created;
            created.owner = owner_tag;
            created.ped_lo = ped_lo;
            created.ped_hi = ped_hi;
            created.state_addr = rctx.out_state;
            created.weight = ov->weight;
            created.blend = (ov->flags & VISE_ANIM_POSE_ADDITIVE) != 0u ? vise::PoseBlend::additive
                                                                        : vise::PoseBlend::replace;
            created.ttl_ms = ov->ttl_ms;
            self.entries.push_back(std::move(created));
            target_entry = &self.entries.back();
        } else {
            target_entry->weight = ov->weight;
            target_entry->blend = (ov->flags & VISE_ANIM_POSE_ADDITIVE) != 0u ? vise::PoseBlend::additive
                                                                              : vise::PoseBlend::replace;
            target_entry->ttl_ms = ov->ttl_ms;
        }
        bool updated = false;
        for (auto& stored : target_entry->bones) {
            if (stored.bone == bone.bone) {
                stored = bone;
                updated = true;
                break;
            }
        }
        if (!updated)
            target_entry->bones.push_back(bone);

        vise::PoseOverrideDesc desc{};
        desc.ped = target_entry->state_addr;
        desc.owner = owner_tag;
        desc.weight = target_entry->weight;
        desc.blend = target_entry->blend;
        desc.mask = vise::PoseMask::full;
        desc.ttl_ms = target_entry->ttl_ms;
        desc.bones = target_entry->bones.data();
        desc.bone_count = target_entry->bones.size();
        const auto st = self.hook_state->manager.set_override(desc);
        if (st != vise::PoseStatus::ok)
            return VISE_ERR_INVALID_ARG;
        self.sync_has_overrides_locked();
        return VISE_OK;
    }

    static vise_status_t VISE_CALL c_set_override(void* ctx, uint64_t ped, uint64_t owner_tag,
                                                  const vise_anim_pose_override_v1* ov) noexcept
    {
        return set_override_impl(ctx, ped, 0u, owner_tag, ov);
    }

    static vise_status_t VISE_CALL c_set_override_handle(void* ctx, uint64_t ped_lo, uint64_t ped_hi,
                                                        uint64_t owner_tag,
                                                        const vise_anim_pose_override_v1* ov) noexcept
    {
        return set_override_impl(ctx, ped_lo, ped_hi, owner_tag, ov);
    }

    static vise::PoseResolveResult batch_resolve_ped(uint64_t ped_lo, uint64_t ped_hi, void* user)
    {
        auto& self = *static_cast<AnimPoseBridge*>(user);
        const PedResolveCtx rctx = resolve_handle_locked(self, ped_lo, ped_hi);
        vise::PoseResolveResult out;
        if (rctx.out_state != 0u)
            out.state = reinterpret_cast<void*>(static_cast<uintptr_t>(rctx.out_state));
        out.bone_count = rctx.out_bone_count;
        return out;
    }

    static void batch_existing(uint64_t state_addr, const vise::BoneOverride** out_bones, size_t* out_count,
                               void* user)
    {
        auto& ctx = *static_cast<BatchApplyUser*>(user);
        ctx.entry = nullptr;
        *out_bones = nullptr;
        *out_count = 0u;
        for (auto& entry : ctx.self->entries) {
            if (entry.owner != ctx.owner || !entry_matches(entry, ctx.ped_lo, ctx.ped_hi, state_addr))
                continue;
            ctx.entry = &entry;
            *out_bones = entry.bones.data();
            *out_count = entry.bones.size();
            return;
        }
    }

    static vise::PoseStatus batch_publish(uint64_t state_addr, float weight, vise::PoseBlend blend, int64_t ttl_ms,
                                          const vise::BoneOverride* bones, size_t bone_count, void* user)
    {
        auto& ctx = *static_cast<BatchApplyUser*>(user);
        auto& self = *ctx.self;
        if (bones == nullptr || bone_count == 0u || self.hook_state == nullptr)
            return vise::PoseStatus::invalid_argument;
        vise::PoseOverrideDesc desc{};
        desc.ped = state_addr;
        desc.owner = ctx.owner;
        desc.weight = weight;
        desc.blend = blend;
        desc.mask = vise::PoseMask::full;
        desc.ttl_ms = ttl_ms;
        desc.bones = bones;
        desc.bone_count = bone_count;
        if (self.hook_state->manager.set_override(desc) != vise::PoseStatus::ok)
            return vise::PoseStatus::invalid_argument;
        if (ctx.entry == nullptr) {
            OwnerPedEntry created;
            created.owner = ctx.owner;
            created.ped_lo = ctx.ped_lo;
            created.ped_hi = ctx.ped_hi;
            created.state_addr = state_addr;
            created.weight = weight;
            created.blend = blend;
            created.ttl_ms = ttl_ms;
            created.bones.assign(bones, bones + bone_count);
            self.entries.push_back(std::move(created));
        } else {
            ctx.entry->ped_lo = ctx.ped_lo;
            ctx.entry->ped_hi = ctx.ped_hi;
            ctx.entry->state_addr = state_addr;
            ctx.entry->weight = weight;
            ctx.entry->blend = blend;
            ctx.entry->ttl_ms = ttl_ms;
            ctx.entry->bones.assign(bones, bones + bone_count);
        }
        self.sync_has_overrides_locked();
        return vise::PoseStatus::ok;
    }

    // Holds the mutex once, installs the FK hook once, resolves the ped once,
    // and publishes one snapshot. commit_pose_override_batch rejects the whole
    // table before that resolve when a row is invalid, and it does not publish
    // when a bone index is past the skeleton.
    static vise_status_t VISE_CALL c_set_overrides_batch(void* ctx, uint64_t ped_lo, uint64_t ped_hi,
                                                        uint64_t owner_tag,
                                                        const vise_anim_pose_override_v1* overrides,
                                                        uint32_t count) noexcept
    {
        if (!ctx || owner_tag == 0u || (ped_lo == 0u && ped_hi == 0u))
            return VISE_ERR_INVALID_ARG;
        auto& self = *static_cast<AnimPoseBridge*>(ctx);
        std::lock_guard<std::mutex> lock(self.mutex);
        if (!self.ensure_installed_locked())
            return VISE_ERR_UNAVAILABLE;
        BatchApplyUser user;
        user.self = &self;
        user.ped_lo = ped_lo;
        user.ped_hi = ped_hi;
        user.owner = owner_tag;
        const vise::PoseBatchPrep prep = vise::commit_pose_override_batch(
            ped_lo, ped_hi, overrides, count, &AnimPoseBridge::batch_resolve_ped, &self,
            &AnimPoseBridge::batch_existing, &user, &AnimPoseBridge::batch_publish, &user);
        if (prep == vise::PoseBatchPrep::ok)
            return VISE_OK;
        if (prep == vise::PoseBatchPrep::not_found)
            return VISE_ERR_NOT_FOUND;
        return VISE_ERR_INVALID_ARG;
    }

    static vise_status_t clear_ped_impl(void* ctx, uint64_t ped_lo, uint64_t ped_hi) noexcept
    {
        if (!ctx || (ped_lo == 0u && ped_hi == 0u))
            return VISE_ERR_INVALID_ARG;
        auto& self = *static_cast<AnimPoseBridge*>(ctx);
        std::lock_guard<std::mutex> lock(self.mutex);
        uint64_t state_addr = 0u;
        if (self.ready()) {
            const PedResolveCtx rctx = resolve_handle_locked(self, ped_lo, ped_hi);
            state_addr = rctx.out_state;
        }
        for (auto it = self.entries.begin(); it != self.entries.end();) {
            if (entry_matches(*it, ped_lo, ped_hi, state_addr)) {
                if (self.hook_state)
                    (void)self.hook_state->manager.clear_ped(it->state_addr);
                it = self.entries.erase(it);
            } else {
                ++it;
            }
        }
        if (self.hook_state && state_addr != 0u)
            (void)self.hook_state->manager.clear_ped(state_addr);
        self.sync_has_overrides_locked();
        return VISE_OK;
    }

    static vise_status_t VISE_CALL c_clear_ped(void* ctx, uint64_t ped) noexcept
    {
        return clear_ped_impl(ctx, ped, 0u);
    }

    static vise_status_t VISE_CALL c_clear_ped_handle(void* ctx, uint64_t ped_lo, uint64_t ped_hi) noexcept
    {
        return clear_ped_impl(ctx, ped_lo, ped_hi);
    }

    static vise_status_t VISE_CALL c_clear_bone_handle(void* ctx, uint64_t ped_lo, uint64_t ped_hi,
                                                      uint32_t bone) noexcept
    {
        if (!ctx || (ped_lo == 0u && ped_hi == 0u))
            return VISE_ERR_INVALID_ARG;
        auto& self = *static_cast<AnimPoseBridge*>(ctx);
        std::lock_guard<std::mutex> lock(self.mutex);
        uint64_t state_addr = 0u;
        uint32_t bone_count = 0u;
        if (self.ped_from_handle != nullptr || self.ped_skeleton_of != nullptr) {
            const PedResolveCtx rctx = resolve_handle_locked(self, ped_lo, ped_hi);
            state_addr = rctx.out_state;
            bone_count = rctx.out_bone_count;
        }
        if (bone_count > 0u && bone >= bone_count)
            return VISE_ERR_NOT_FOUND;
        for (auto it = self.entries.begin(); it != self.entries.end();) {
            if (!entry_matches(*it, ped_lo, ped_hi, state_addr)) {
                ++it;
                continue;
            }
            bool removed = false;
            for (auto bone_it = it->bones.begin(); bone_it != it->bones.end();) {
                if (bone_it->bone == bone) {
                    bone_it = it->bones.erase(bone_it);
                    removed = true;
                } else {
                    ++bone_it;
                }
            }
            if (removed && self.hook_state)
                (void)self.hook_state->manager.clear_bone(it->state_addr, bone);
            if (it->bones.empty())
                it = self.entries.erase(it);
            else
                ++it;
        }
        if (self.hook_state && state_addr != 0u)
            (void)self.hook_state->manager.clear_bone(state_addr, bone);
        self.sync_has_overrides_locked();
        return VISE_OK;
    }

    static vise_status_t VISE_CALL c_bone_count(void* ctx, uint64_t ped_lo, uint64_t ped_hi,
                                                uint32_t* out_count) noexcept
    {
        if (!ctx || out_count == nullptr || (ped_lo == 0u && ped_hi == 0u))
            return VISE_ERR_INVALID_ARG;
        auto& self = *static_cast<AnimPoseBridge*>(ctx);
        std::lock_guard<std::mutex> lock(self.mutex);
        const PedResolveCtx rctx = resolve_handle_locked(self, ped_lo, ped_hi);
        if (rctx.out_state == 0u)
            return VISE_ERR_NOT_FOUND;
        *out_count = rctx.out_bone_count;
        return VISE_OK;
    }

    static vise_status_t VISE_CALL c_resolve_bone_name(void* ctx, uint64_t ped_lo, uint64_t ped_hi,
                                                      uint32_t name_hash, uint32_t* out_index) noexcept
    {
        if (!ctx || out_index == nullptr || (ped_lo == 0u && ped_hi == 0u))
            return VISE_ERR_INVALID_ARG;
        auto& self = *static_cast<AnimPoseBridge*>(ctx);
        std::lock_guard<std::mutex> lock(self.mutex);
        const PedResolveCtx rctx = resolve_handle_locked(self, ped_lo, ped_hi);
        if (rctx.out_state == 0u)
            return VISE_ERR_NOT_FOUND;
        const int index = vise::pose_bone_index_from_state(
            reinterpret_cast<const void*>(static_cast<uintptr_t>(rctx.out_state)), &is_readable_addr,
            name_hash);
        if (index < 0)
            return VISE_ERR_NOT_FOUND;
        *out_index = static_cast<uint32_t>(index);
        return VISE_OK;
    }

    static vise_status_t VISE_CALL c_clear_owner(void* ctx, uint64_t owner_tag) noexcept
    {
        if (!ctx || owner_tag == 0u)
            return VISE_ERR_INVALID_ARG;
        auto& self = *static_cast<AnimPoseBridge*>(ctx);
        std::lock_guard<std::mutex> lock(self.mutex);
        for (auto it = self.entries.begin(); it != self.entries.end();) {
            if (it->owner == owner_tag)
                it = self.entries.erase(it);
            else
                ++it;
        }
        if (self.hook_state)
            (void)self.hook_state->manager.clear_owner(owner_tag);
        self.sync_has_overrides_locked();
        return VISE_OK;
    }

    static int32_t VISE_CALL c_is_hook_active(void* ctx) noexcept
    {
        if (!ctx)
            return 0;
        const auto& self = *static_cast<const AnimPoseBridge*>(ctx);
        if (!self.ready())
            return 0;
        if (self.hook_state && self.hook_state->disabled.load(std::memory_order_acquire))
            return 0;
        return 1;
    }

    static vise_status_t c_count_ped_overrides(void* ctx, uint64_t ped_lo, uint64_t ped_hi,
                                               uint32_t* out_count) noexcept
    {
        if (!ctx || out_count == nullptr || (ped_lo == 0u && ped_hi == 0u))
            return VISE_ERR_INVALID_ARG;
        try {
            auto& self = *static_cast<AnimPoseBridge*>(ctx);
            std::lock_guard<std::mutex> lock(self.mutex);
            uint64_t state_addr = 0u;
            if (self.ready()) {
                const PedResolveCtx rctx = resolve_handle_locked(self, ped_lo, ped_hi);
                state_addr = rctx.out_state;
            }
            std::vector<uint32_t> bones;
            bool matched_any = false;
            for (const auto& entry : self.entries) {
                if (!entry_matches(entry, ped_lo, ped_hi, state_addr))
                    continue;
                matched_any = true;
                for (const auto& b : entry.bones)
                    bones.push_back(b.bone);
            }
            if (!matched_any && state_addr == 0u)
                return VISE_ERR_NOT_FOUND;
            std::sort(bones.begin(), bones.end());
            bones.erase(std::unique(bones.begin(), bones.end()), bones.end());
            *out_count = static_cast<uint32_t>(bones.size());
            return VISE_OK;
        } catch (...) {
            return VISE_ERR_OUT_OF_MEMORY;
        }
    }

    const vise_anim_pose_api_v1* api() const noexcept { return &api_table.base; }
    const vise::AnimPoseApiExt* api_ext() const noexcept { return &api_table; }

    void shutdown() noexcept
    {
        std::lock_guard<std::mutex> lock(mutex);
        entries.clear();
        if (hook_state) {
            hook_state->has_overrides.store(false, std::memory_order_release);
            hook_state->disabled.store(true, std::memory_order_release);
            (void)hook_state->hook.uninstall();
            hook_state = nullptr;
        }
    }
};

// Never freed after either hook goes live, so a game thread still inside a
// detour keeps a valid state after uninstall.
struct ShopCatalogHookState {
    ServiceDetour create_hook;
    ServiceDetour blocked_hook;
    ServiceDetour cost_hook;
    uintptr_t create_original = 0;
    uintptr_t blocked_original = 0;
    uintptr_t cost_original = 0;
    std::atomic<bool> disabled{false};
    vise::core::ShopCatalogManager* manager = nullptr;
    uint64_t image_base = 0u;
};

std::atomic<ShopCatalogHookState*> g_shop_catalog_hook{nullptr};

// Impl ABI at 0x03E9F360 verified directly from game_scarlett_master.exe 1.0.2.1:
//   RCX = const void* filter48, RDX = const uint8_t* flags9, R8 = int32_t* out_size,
//   R9D = int32_t arg3, [rsp+0x28] = int32_t arg4.
using ShopCreateCollectionFn = int32_t (VISE_GAME_CALL *)(const void* filter48,
                                           const uint8_t* flags9,
                                           int32_t* out_size,
                                           int32_t arg3,
                                           int32_t arg4);

// Nine flag bytes at flags9[0..8] pack into bits 0..8 matching 0x03E9F480:
// +1, +2, +4, +8, +0x10, +0x20, +0x40, +0x80, +0x100.
uint32_t shop_filter_mask_from_flags(const uint8_t* flags9) noexcept
{
    if (!flags9 || !is_readable_addr(reinterpret_cast<uintptr_t>(flags9), 9u))
        return 0u;
    uint8_t bytes[9]{};
    std::memcpy(bytes, flags9, sizeof(bytes));
    uint32_t mask = 0u;
    for (uint32_t i = 0u; i < 9u; ++i) {
        if (bytes[i] != 0u)
            mask |= (1u << i);
    }
    return mask;
}

void* shop_pool_base(uint64_t image_base) noexcept
{
    if (image_base == 0u)
        return nullptr;
    const uint64_t pool = image_base + vise::core::kItemDbCollectionPoolRva;
    constexpr uint64_t kPoolBytes = static_cast<uint64_t>(vise::core::kItemDbCollectionSlotCount) *
                                    static_cast<uint64_t>(vise::core::kItemDbCollectionSlotStride);
    if (pool > (std::numeric_limits<uint64_t>::max)() - kPoolBytes)
        return nullptr;
    const auto addr = static_cast<uintptr_t>(pool);
    if (!is_readable_addr(addr, static_cast<std::size_t>(kPoolBytes)))
        return nullptr;
    return reinterpret_cast<void*>(addr);
}

struct ShopRestoreCtx {
    ShopCatalogHookState* state = nullptr;
    bool released_only = false;
};

void shop_restore_thunk(void* raw)
{
    auto& ctx = *static_cast<ShopRestoreCtx*>(raw);
    if (!ctx.state || !ctx.state->manager)
        return;
    void* const pool = shop_pool_base(ctx.state->image_base);
    if (!pool)
        return;
    if (!ctx.released_only) {
        (void)ctx.state->manager->restore_pool(pool);
        return;
    }
    auto* const base = static_cast<uint8_t*>(pool);
    for (std::size_t i = 0u; i < vise::core::kItemDbCollectionSlotCount; ++i) {
        uint8_t* const slot_base = base + i * vise::core::kItemDbCollectionSlotStride;
        int32_t slot_id = 0;
        std::memcpy(&slot_id, slot_base + vise::core::kItemDbCollectionSlotIdOffset,
                    sizeof(slot_id));
        if (slot_id == -1)
            (void)ctx.state->manager->restore_collection_slot(slot_base, i);
    }
}

struct ShopCreatePostCtx {
    ShopCatalogHookState* state = nullptr;
    const void* filter48 = nullptr;
    const uint8_t* flags9 = nullptr;
    int32_t* out_size = nullptr;
    int32_t slot = -1;
};

void shop_create_post_thunk(void* raw)
{
    auto& ctx = *static_cast<ShopCreatePostCtx*>(raw);
    if (!ctx.state || !ctx.state->manager)
        return;
    if (ctx.slot < 0 ||
        static_cast<std::size_t>(ctx.slot) >= vise::core::kItemDbCollectionSlotCount) {
        return;
    }

    const auto slot_index = static_cast<std::size_t>(ctx.slot);
    void* const pool = shop_pool_base(ctx.state->image_base);
    if (!pool)
        return;
    auto* const slot_base = static_cast<uint8_t*>(pool) +
                            slot_index * vise::core::kItemDbCollectionSlotStride;

    uint32_t* hashes = nullptr;
    uint16_t stock_count = 0u;
    std::memcpy(&hashes, slot_base + vise::core::kItemDbCollectionSlotHashesOffset, sizeof(hashes));
    std::memcpy(&stock_count, slot_base + vise::core::kItemDbCollectionSlotCountOffset,
                sizeof(stock_count));

    std::array<uint8_t, vise::core::kItemDbFilterBytesSize> filter{};
    const uint8_t* filter_ptr = nullptr;
    if (ctx.filter48 != nullptr &&
        is_readable_addr(reinterpret_cast<uintptr_t>(ctx.filter48), filter.size())) {
        std::memcpy(filter.data(), ctx.filter48, filter.size());
        filter_ptr = filter.data();
    }

    std::array<uint32_t, vise::core::ShopCatalogManager::max_sample_hashes> samples{};
    std::size_t sample_count = 0u;
    if (hashes != nullptr && stock_count != 0u) {
        sample_count = std::min<std::size_t>(stock_count, samples.size());
        const std::size_t sample_bytes = sample_count * sizeof(uint32_t);
        if (is_readable_addr(reinterpret_cast<uintptr_t>(hashes), sample_bytes))
            std::memcpy(samples.data(), hashes, sample_bytes);
        else
            sample_count = 0u;
    }

    const uint32_t filter_mask = shop_filter_mask_from_flags(ctx.flags9);
    ctx.state->manager->record_observed_collection(slot_index, filter_ptr, stock_count,
                                                   samples.data(), sample_count, filter_mask);
    const auto applied =
        ctx.state->manager->apply_to_collection_slot(slot_base, slot_index, filter_mask);
    if (applied.applied && ctx.out_size != nullptr &&
        is_readable_addr(reinterpret_cast<uintptr_t>(ctx.out_size), sizeof(int32_t))) {
        *ctx.out_size = static_cast<int32_t>(applied.final_count);
    }
}

int32_t VISE_GAME_CALL shop_create_collection_detour(const void* filter48, const uint8_t* flags9,
                                      int32_t* out_size, int32_t arg3, int32_t arg4)
{
    auto* const state = g_shop_catalog_hook.load(std::memory_order_acquire);
    if (!state)
        return 0;
    auto* const original = reinterpret_cast<ShopCreateCollectionFn>(
        std::atomic_ref(state->create_original).load(std::memory_order_acquire));
    if (!original)
        return 0;

    if (!state->disabled.load(std::memory_order_acquire)) {
        // Only restore released slots (slot+0x78 == -1) so active shop menus
        // keep their injected buffers while RAGE never frees a VISE buffer on reuse.
        ShopRestoreCtx restore{state, true};
        const auto fault = vise::core::invoke_guarded(&shop_restore_thunk, &restore);
        if (fault.faulted) {
            state->disabled.store(true, std::memory_order_release);
            if (state->manager)
                state->manager->set_available(false);
            log_runtime_fault("shop catalog restore faulted; disabled: ", filter48, fault);
        }
    }

    const int32_t slot = original(filter48, flags9, out_size, arg3, arg4);
    if (!state->disabled.load(std::memory_order_acquire) && slot >= 0 &&
        static_cast<std::size_t>(slot) < vise::core::kItemDbCollectionSlotCount) {
        ShopCreatePostCtx post{state, filter48, flags9, out_size, slot};
        const auto fault = vise::core::invoke_guarded(&shop_create_post_thunk, &post);
        if (fault.faulted) {
            state->disabled.store(true, std::memory_order_release);
            if (state->manager)
                state->manager->set_available(false);
            log_runtime_fault("shop catalog create detour faulted; disabled: ", filter48, fault);
        }
    }
    return slot;
}

struct ShopBlockedPostCtx {
    ShopCatalogHookState* state = nullptr;
    TitleNativeContext* call = nullptr;
};

void shop_blocked_post_thunk(void* raw)
{
    auto& ctx = *static_cast<ShopBlockedPostCtx*>(raw);
    if (!ctx.state || !ctx.state->manager || !ctx.call || !ctx.call->args || !ctx.call->ret)
        return;
    const auto hash = static_cast<uint32_t>(ctx.call->args[0]);
    if (ctx.state->manager->is_force_unlocked(hash))
        ctx.call->ret[0] = 0;
}

void VISE_GAME_CALL shop_item_blocked_detour(TitleNativeContext* ctx)
{
    auto* const state = g_shop_catalog_hook.load(std::memory_order_acquire);
    if (!state)
        return;
    auto* const original = reinterpret_cast<TitleNativeHandler>(
        std::atomic_ref(state->blocked_original).load(std::memory_order_acquire));
    if (!original)
        return;
    original(ctx);
    if (state->disabled.load(std::memory_order_acquire))
        return;
    ShopBlockedPostCtx post{state, ctx};
    const auto fault = vise::core::invoke_guarded(&shop_blocked_post_thunk, &post);
    if (fault.faulted) {
        state->disabled.store(true, std::memory_order_release);
        if (state->manager)
            state->manager->set_available(false);
        log_runtime_fault("shop catalog blocked detour faulted; disabled: ", ctx, fault);
    }
}

using ShopCostImplFn = uint8_t (VISE_GAME_CALL *)(uint32_t, int32_t, uint8_t*, uint32_t, uint32_t, uint32_t);

struct ShopCostPatchCtx {
    uint8_t* out = nullptr;
    uint32_t price = 0u;
};

// Common 1.0.2.1 shop cost implementation (0x01906B90) populates a currency array
// at *(out + 0x10): count (+0x08), stride (+0x10), currency hash (+0x28), amount (+0x2C).
void shop_cost_patch_cash_thunk(void* raw)
{
    auto& p = *static_cast<ShopCostPatchCtx*>(raw);
    if (!p.out)
        return;
    uint8_t* arr = nullptr;
    std::memcpy(&arr, p.out + 0x10u, sizeof(arr));
    if (!arr)
        return;
    uint32_t count = 0u;
    uint32_t stride = 0u;
    uint32_t currency = 0u;
    std::memcpy(&count, arr + 0x08u, sizeof(count));
    std::memcpy(&stride, arr + 0x10u, sizeof(stride));
    if (count != 1u || stride != 8u)
        return;
    std::memcpy(&currency, arr + 0x28u, sizeof(currency));
    if (currency == vise::core::kShopCashCurrencyHash)
        std::memcpy(arr + vise::core::kItemDbShopCostPriceOffset, &p.price, sizeof(p.price));
}

uint8_t VISE_GAME_CALL shop_item_cost_detour(uint32_t hash, int32_t index, uint8_t* out,
                              uint32_t a, uint32_t b, uint32_t c)
{
    auto* const state = g_shop_catalog_hook.load(std::memory_order_acquire);
    if (!state)
        return 0u;
    auto* const original = reinterpret_cast<ShopCostImplFn>(
        std::atomic_ref(state->cost_original).load(std::memory_order_acquire));
    if (!original)
        return 0u;
    const uint8_t ok = original(hash, index, out, a, b, c);
    if (ok == 0u || !out || state->disabled.load(std::memory_order_acquire) || !state->manager)
        return ok;
    int32_t price = -1;
    if (state->manager->lookup_price_override(hash, price) && price >= 0) {
        ShopCostPatchCtx patch{out, static_cast<uint32_t>(price)};
        const auto fault = vise::core::invoke_guarded(&shop_cost_patch_cash_thunk, &patch);
        if (fault.faulted) {
            state->disabled.store(true, std::memory_order_release);
            state->manager->set_available(false);
            log_runtime_fault("shop catalog price detour faulted; disabled: ", out, fault);
        }
    }
    return ok;
}

struct ShopCatalogBridge {
    void* create_target = nullptr;
    void* blocked_target = nullptr;
    void* cost_target = nullptr;
    uint64_t image_base = 0u;
    uint32_t image_size = 0u;
    std::atomic<ShopCatalogHookState*> hook_state{nullptr};
    // The blocked hook was refused: items cannot be added, collections are still observed.
    std::atomic<bool> items_refused{false};
    std::mutex mutex{};
    vise::core::ShopCatalogManager manager{};
    vise_shop_catalog_api_v1 api_table{};

    ShopCatalogBridge() noexcept
    {
        api_table.size = static_cast<uint32_t>(sizeof(vise_shop_catalog_api_v1));
        api_table.version = VISE_SHOP_CATALOG_API_VERSION;
        api_table.ctx = this;
        api_table.add_item = &ShopCatalogBridge::c_add_item;
        api_table.remove_item = &ShopCatalogBridge::c_remove_item;
        api_table.clear_owner = &ShopCatalogBridge::c_clear_owner;
        api_table.is_available = &ShopCatalogBridge::c_is_available;
        api_table.get_observed_count = &ShopCatalogBridge::c_observed_count;
        api_table.observed_collections = &ShopCatalogBridge::c_observed_collections;
    }

    void locate(uint64_t base, uint32_t size) noexcept
    {
        image_base = base;
        image_size = size;
        create_target = verified_prologue(vise::core::kItemDbCreateCollectionImplRva,
                                          vise::core::kItemDbCreateCollectionImplPrologue);
        blocked_target = verified_prologue(vise::core::kItemDbIsItemBlockedHandlerRva,
                                           vise::core::kItemDbIsItemBlockedHandlerPrologue);
        cost_target = verified_prologue(vise::core::kShopCostImplRva,
                                        vise::core::kShopCostImplPrologue);
        manager.set_available(ready());
        log_runtime_message(ready() ? VISE_LOG_INFO : VISE_LOG_WARN,
                            ready() ? "shop catalog: 1.0.2.1 prologues verified"
                                    : "shop catalog: 1.0.2.1 prologues did not match");
        if (ready() && cost_target == nullptr) {
            log_runtime_message(VISE_LOG_WARN,
                                "shop catalog: item shop cost prologue did not match; "
                                "price override stays stored");
        }
        // Install the observe-only create hook at startup so vise.shop.observed_count()
        // and observed_collections() record shop collections even before any script calls
        // vise.shop.add_item(). Runs only when the title builds a shop collection.
        if (ready()) {
            std::lock_guard<std::mutex> lock(mutex);
            (void)ensure_create_installed_locked();
        }
    }

    [[nodiscard]] bool ready() const noexcept
    {
        return create_target != nullptr && blocked_target != nullptr;
    }

    // locate() installs the create hook. The first add_item, or an explicit
    // observe request, installs the blocked and price hooks.
    vise_status_t enable_observe() noexcept
    {
        std::lock_guard<std::mutex> lock(mutex);
        return ensure_installed_locked() ? VISE_OK : VISE_ERR_UNAVAILABLE;
    }

    void shutdown() noexcept
    {
        std::lock_guard<std::mutex> lock(mutex);
        auto* const state = hook_state.load(std::memory_order_acquire);
        if (state) {
            void* const pool = shop_pool_base(state->image_base);
            if (pool)
                (void)manager.restore_pool(pool);
            state->disabled.store(true, std::memory_order_release);
            if (pool)
                (void)manager.restore_pool(pool);
            (void)state->create_hook.uninstall();
            (void)state->blocked_hook.uninstall();
            (void)state->cost_hook.uninstall();
            if (pool)
                (void)manager.restore_pool(pool);
        }
        manager.set_available(false);
    }

    const vise_shop_catalog_api_v1* api() noexcept { return &api_table; }


private:
    [[nodiscard]] void* verified_prologue(uint32_t rva,
                                          const std::array<uint8_t, 16>& prologue) const noexcept
    {
        if (image_base == 0u || image_size == 0u ||
            static_cast<uint64_t>(rva) >= image_size ||
            prologue.size() > static_cast<std::size_t>(image_size - rva)) {
            return nullptr;
        }
        const auto address = static_cast<uintptr_t>(image_base + rva);
        if (!is_exec_in_image_bounds(address, image_base, image_size) ||
            !is_readable_addr(address, prologue.size())) {
            return nullptr;
        }
        auto* const code = reinterpret_cast<void*>(address);
        return vise::core::shop_catalog_prologue_matches(code, prologue.size(), prologue) ? code
                                                                                          : nullptr;
    }

    [[nodiscard]] bool ensure_create_installed_locked() noexcept
    {
        auto* const existing = hook_state.load(std::memory_order_acquire);
        if (existing != nullptr)
            return !existing->disabled.load(std::memory_order_acquire);
        if (!ready())
            return false;

        auto state = std::unique_ptr<ShopCatalogHookState>(new (std::nothrow) ShopCatalogHookState());
        if (!state)
            return false;
        state->manager = &manager;
        state->image_base = image_base;

        auto* const prev = g_shop_catalog_hook.exchange(state.get(), std::memory_order_acq_rel);
        std::string create_error;
        if (!state->create_hook.install(
                create_target, reinterpret_cast<void*>(&shop_create_collection_detour),
                std::span<const uint8_t>(vise::core::kItemDbCreateCollectionImplPrologue.data(),
                                         vise::core::kItemDbCreateCollectionImplPrologue.size()),
                &create_error, &state->create_original)) {
            g_shop_catalog_hook.store(prev, std::memory_order_release);
            log_runtime_message(VISE_LOG_WARN,
                                std::string("shop catalog create hook install failed: ") + create_error);
            return false;
        }
        hook_state.store(state.release(), std::memory_order_release);
        return true;
    }

    [[nodiscard]] bool ensure_installed_locked() noexcept
    {
        if (!ensure_create_installed_locked())
            return false;
        auto* const state = hook_state.load(std::memory_order_acquire);
        if (!state || state->disabled.load(std::memory_order_acquire))
            return false;
        if (state->blocked_hook.installed())
            return true;
        if (items_refused.load(std::memory_order_acquire))
            return false;

        std::string blocked_error;
        if (!state->blocked_hook.install(
                blocked_target, reinterpret_cast<void*>(&shop_item_blocked_detour),
                std::span<const uint8_t>(vise::core::kItemDbIsItemBlockedHandlerPrologue.data(),
                                         vise::core::kItemDbIsItemBlockedHandlerPrologue.size()),
                &blocked_error, &state->blocked_original)) {
            items_refused.store(true, std::memory_order_release);
            log_runtime_message(VISE_LOG_WARN,
                                std::string("shop catalog blocked hook install failed: ") + blocked_error);
            return false;
        }

        if (cost_target != nullptr && !state->cost_hook.installed()) {
            std::string cost_error;
            if (!state->cost_hook.install(
                    cost_target, reinterpret_cast<void*>(&shop_item_cost_detour),
                    std::span<const uint8_t>(vise::core::kShopCostImplPrologue.data(),
                                             vise::core::kShopCostImplPrologue.size()),
                    &cost_error, &state->cost_original)) {
                log_runtime_message(VISE_LOG_WARN,
                                    std::string("shop catalog price hook install failed; "
                                                "price override stays stored: ") +
                                        cost_error);
            }
        }

        const bool price_hook = state->cost_hook.installed();
        log_runtime_info(price_hook
                             ? "shop catalog hooks installed; price override hook armed (0x01906B90)"
                             : "shop catalog hooks installed; price hook not armed");
        return true;
    }

    static vise::core::ShopItemRegistration registration_from(uint64_t owner_tag,
                                                              const vise_shop_item_v1* item) noexcept
    {
        vise::core::ShopItemRegistration reg{};
        reg.item_hash = item->item_hash;
        reg.owner_tag = owner_tag;
        reg.filter_mask_match = item->filter_mask_match;
        reg.price_override = item->price_override;
        reg.force_unlock = item->force_unlock != 0u;
        reg.category_hash = item->category_hash;
        return reg;
    }

    static vise_status_t VISE_CALL c_add_item(void* ctx, uint64_t owner_tag,
                                              const vise_shop_item_v1* item) noexcept
    {
        if (!ctx || !item || item->size < sizeof(vise_shop_item_v1) || item->item_hash == 0u ||
            owner_tag == 0u) {
            return VISE_ERR_INVALID_ARG;
        }
        auto& self = *static_cast<ShopCatalogBridge*>(ctx);
        if (self.enable_observe() != VISE_OK)
            return VISE_ERR_UNAVAILABLE;
        return self.manager.add_item(registration_from(owner_tag, item));
    }

    static vise_status_t VISE_CALL c_remove_item(void* ctx, uint64_t owner_tag,
                                                 uint32_t item_hash) noexcept
    {
        if (!ctx || owner_tag == 0u)
            return VISE_ERR_INVALID_ARG;
        auto& self = *static_cast<ShopCatalogBridge*>(ctx);
        return self.manager.remove_item(owner_tag, item_hash);
    }

    static uint32_t VISE_CALL c_clear_owner(void* ctx, uint64_t owner_tag) noexcept
    {
        if (!ctx || owner_tag == 0u)
            return 0u;
        auto& self = *static_cast<ShopCatalogBridge*>(ctx);
        return self.manager.clear_owner(owner_tag);
    }

    static int32_t VISE_CALL c_is_available(void* ctx) noexcept
    {
        if (!ctx)
            return 0;
        const auto& self = *static_cast<const ShopCatalogBridge*>(ctx);
        if (!self.ready() || self.items_refused.load(std::memory_order_acquire))
            return 0;
        const auto* state = self.hook_state.load(std::memory_order_acquire);
        if (state && state->disabled.load(std::memory_order_acquire))
            return 0;
        return 1;
    }

    static uint32_t VISE_CALL c_observed_count(void* ctx) noexcept
    {
        if (!ctx)
            return 0u;
        auto& self = *static_cast<ShopCatalogBridge*>(ctx);
        return static_cast<uint32_t>(self.manager.observed_count());
    }

    static vise_status_t VISE_CALL c_observed_collections(
        void* ctx,
        vise_shop_observed_collection_v1* out,
        uint32_t cap,
        uint32_t* out_count) noexcept
    {
        if (!ctx)
            return VISE_ERR_INVALID_ARG;
        auto& self = *static_cast<ShopCatalogBridge*>(ctx);
        return self.manager.copy_observed_collections(out, cap, out_count);
    }
};

// Weapon-wheel rows. The four array headers live inside two .bss singletons
// (stinkysmegma, 1.0.2.1). Stock bytes are only read. A custom name is also
// published through VISE text labels: a synthetic entry for VISE_WHEEL_<id>
// so the lookup finds it, then VISE::_SET_TEXT_LABEL so keep_text_labels
// puts the words back after a table reload.
struct ItemCatalogBridge {
    struct RegisterWork {
        vise::core::ItemCatalog* catalog = nullptr;
        vise::core::WheelCatalogView* view = nullptr;
        vise::core::WheelItemRequest request{};
        uint32_t out_id = 0u;
        vise_status_t status = VISE_ERR_INTERNAL;
    };

    struct LockCall {
        void (VISE_GAME_CALL *fn)(void*) = nullptr;
        void* lock = nullptr;
    };

    struct CtorCall {
        using Ctor = vise::core::TextEntry* (VISE_GAME_CALL *)(vise::core::TextEntry*);
        Ctor ctor = nullptr;
        vise::core::TextEntry* entry = nullptr;
        const void* get_words = nullptr;
        const char* words = nullptr;
        bool ok = false;
    };

    struct LabelSlot {
        uint32_t key = 0u;
        vise::core::TextEntry entry{};
    };

    struct LabelState {
        std::array<LabelSlot, vise::core::kWheelMaxCustom> slots{};
        std::atomic<uint32_t> count{0u};
        std::mutex writer{};
        bool installed = false;
        bool refused = false;
    };

    uint64_t image_base = 0u;
    uint32_t image_size = 0u;
    vise::core::TextLabelsNative* labels = nullptr;
    vise::core::ItemCatalog catalog{};
    vise_item_catalog_api_v1 api_table{};
    std::atomic<bool> mapped_logged{false};

    ItemCatalogBridge() noexcept
    {
        api_table.size = static_cast<uint32_t>(sizeof(vise_item_catalog_api_v1));
        api_table.version = VISE_ITEM_CATALOG_API_VERSION;
        api_table.ctx = this;
        api_table.register_item = &ItemCatalogBridge::c_register_item;
        api_table.is_registered = &ItemCatalogBridge::c_is_registered;
        api_table.registered_count = &ItemCatalogBridge::c_registered_count;
        api_table.list_registered = &ItemCatalogBridge::c_list_registered;
        api_table.is_available = &ItemCatalogBridge::c_is_available;
    }

    void locate(uint64_t base, uint32_t size, vise::core::TextLabelsNative* text_labels) noexcept
    {
        image_base = base;
        image_size = size;
        labels = text_labels;
        const bool fits = rva_in_image(vise::core::kWheelItemsSingletonRva) &&
                          rva_in_image(vise::core::kWheelRecordsSingletonRva);
        log_runtime_message(fits ? VISE_LOG_INFO : VISE_LOG_WARN,
                            fits ? "item catalog: watching 1.0.2.1 wheel singletons"
                                 : "item catalog: wheel singleton RVAs are outside the image");
    }

    void shutdown() noexcept
    {
        try {
            if (!catalog.enter())
                return;
            struct Held {
                vise::core::ItemCatalog* catalog = nullptr;
                ~Held()
                {
                    if (catalog)
                        catalog->leave();
                }
            } held{&catalog};
            const auto fault = vise::core::invoke_guarded(&ItemCatalogBridge::restore_all_thunk, &catalog);
            if (fault.faulted)
                log_runtime_fault("item catalog restore faulted: ", nullptr, fault);
        } catch (...) {
        }
    }

    const vise_item_catalog_api_v1* api() noexcept { return &api_table; }


private:
    struct CatalogHold {
        vise::core::ItemCatalog* catalog = nullptr;
        bool held = false;

        explicit CatalogHold(vise::core::ItemCatalog& owner) noexcept
            : catalog(&owner), held(owner.enter())
        {
        }

        ~CatalogHold()
        {
            if (held && catalog)
                catalog->leave();
        }

        CatalogHold(const CatalogHold&) = delete;
        CatalogHold& operator=(const CatalogHold&) = delete;
    };

    [[nodiscard]] bool rva_in_image(uint32_t rva) const noexcept
    {
        return image_base != 0u && image_size > sizeof(uint64_t) &&
               static_cast<uint64_t>(rva) <= static_cast<uint64_t>(image_size) - sizeof(uint64_t) &&
               image_base <= (std::numeric_limits<uint64_t>::max)() - rva;
    }

    [[nodiscard]] static bool wheel_bytes_readable(const void* bytes, std::size_t size, void*) noexcept
    {
        if (size == 0u)
            return true;
        return is_readable_addr(reinterpret_cast<uintptr_t>(bytes), size);
    }

    static void read_u64_thunk(void* raw)
    {
        auto& slot = *static_cast<uintptr_t*>(raw);
        const auto address = slot;
        std::memcpy(&slot, reinterpret_cast<const void*>(address), sizeof(slot));
    }

    static void restore_all_thunk(void* raw)
    {
        static_cast<vise::core::ItemCatalog*>(raw)->restore_all_entered();
    }

    static void register_thunk(void* raw)
    {
        auto& work = *static_cast<RegisterWork*>(raw);
        work.status = work.catalog->register_entered(*work.view, work.request, work.out_id);
    }

    static void restore_view_thunk(void* raw)
    {
        auto& work = *static_cast<RegisterWork*>(raw);
        work.catalog->restore_entered(*work.view);
    }

    static void call_lock_thunk(void* raw)
    {
        const auto& call = *static_cast<const LockCall*>(raw);
        call.fn(call.lock);
    }

    static void ctor_thunk(void* raw)
    {
        auto& call = *static_cast<CtorCall*>(raw);
        if (!call.ctor || !call.entry || call.ctor(call.entry) != call.entry)
            return;
        if (!call.entry->vtable || call.entry->vtable[1] != call.get_words)
            return;
        call.entry->words = call.words;
        call.ok = true;
    }

    [[nodiscard]] static LabelState& label_state()
    {
        static LabelState state;
        return state;
    }

public:
    static vise::core::TextEntry* wheel_label(uint32_t key)
    {
        auto& state = label_state();
        const uint32_t n = state.count.load(std::memory_order_acquire);
        const uint32_t limit = n < state.slots.size() ? n : static_cast<uint32_t>(state.slots.size());
        for (uint32_t i = 0u; i < limit; ++i) {
            if (state.slots[i].key == key)
                return &state.slots[i].entry;
        }
        return nullptr;
    }

    [[nodiscard]] bool read_singleton(uint32_t rva, uintptr_t& out) const noexcept
    {
        if (!rva_in_image(rva))
            return false;
        const auto address = static_cast<uintptr_t>(image_base + rva);
        if (!is_readable_addr(address, sizeof(uintptr_t)))
            return false;
        auto slot = address;
        const auto fault = vise::core::invoke_guarded(&ItemCatalogBridge::read_u64_thunk, &slot);
        if (fault.faulted || slot < 0x10000u || (slot % alignof(void*)) != 0u)
            return false;
        out = slot;
        return true;
    }

    [[nodiscard]] static bool header_at(uintptr_t object,
                                        uint32_t offset,
                                        vise::core::WheelArrayHeader*& out) noexcept
    {
        if (object < 0x10000u || offset > (std::numeric_limits<uintptr_t>::max)() - object)
            return false;
        const auto address = object + static_cast<uintptr_t>(offset);
        if ((address % alignof(vise::core::WheelArrayHeader)) != 0u)
            return false;
        if (!is_readable_addr(address, sizeof(vise::core::WheelArrayHeader)))
            return false;
        out = reinterpret_cast<vise::core::WheelArrayHeader*>(address);
        return true;
    }

    [[nodiscard]] bool resolve(vise::core::WheelCatalogView& view) noexcept
    {
        view = {};
        uintptr_t items_obj = 0u;
        uintptr_t records_obj = 0u;
        if (!read_singleton(vise::core::kWheelItemsSingletonRva, items_obj) ||
            !read_singleton(vise::core::kWheelRecordsSingletonRva, records_obj)) {
            return false;
        }
        if (!header_at(items_obj, vise::core::kWheelItemsHeaderOffset, view.items.header) ||
            !header_at(items_obj, vise::core::kWheelExtrasHeaderOffset, view.extras.header) ||
            !header_at(records_obj, vise::core::kWheelRecordsHeaderOffset, view.records.header) ||
            !header_at(records_obj, vise::core::kWheelLooksHeaderOffset, view.looks.header)) {
            return false;
        }
        view.items.stride = vise::core::kWheelItemsStride;
        view.extras.stride = vise::core::kWheelExtrasStride;
        view.records.stride = vise::core::kWheelRecordsStride;
        view.looks.stride = vise::core::kWheelLooksStride;
        view.readable = &ItemCatalogBridge::wheel_bytes_readable;
        if (!mapped_logged.exchange(true, std::memory_order_acq_rel))
            log_runtime_info("item catalog: 1.0.2.1 wheel tables readable");
        return true;
    }

    [[nodiscard]] bool labels_live() const noexcept
    {
        const auto* native = labels;
        return native && native->thread_ready && native->game.text_lock && native->game.lock &&
               native->game.unlock && native->game.find_entry && native->game.get_words &&
               !native->disabled.load(std::memory_order_acquire) && native->thread_ready();
    }

    [[nodiscard]] bool ensure_label_hook(LabelState& state)
    {
        if (state.installed)
            return true;
        if (state.refused || !labels_live())
            return false;
        const auto find_entry = reinterpret_cast<uintptr_t>(labels->game.find_entry);
        constexpr uintptr_t kFindRva = 0x37580d0u;
        if (find_entry < kFindRva || !is_exec_in_image_bounds(find_entry, image_base, image_size)) {
            state.refused = true;
            return false;
        }
        const auto base = find_entry - kFindRva;
        if (reinterpret_cast<uintptr_t>(labels->game.get_words) != base + 0x3756770u ||
            reinterpret_cast<uintptr_t>(labels->game.lock) != base + 0x4b40u ||
            reinterpret_cast<uintptr_t>(labels->game.unlock) != base + 0x4d9dab0u) {
            state.refused = true;
            return false;
        }
        constexpr uint8_t kCtor[] = {
            0x48u, 0x89u, 0xc8u, 0x48u, 0x8du, 0x15u, 0xd6u, 0xadu, 0xbbu, 0x00u, 0x48u, 0x89u, 0x10u,
            0x48u, 0xc7u, 0x40u, 0x08u, 0x00u, 0x00u, 0x00u, 0x00u, 0xc3u};
        const auto ctor_addr = base + 0x5946c40u;
        if (!is_exec_in_image_bounds(ctor_addr, image_base, image_size) ||
            !is_readable_addr(ctor_addr, sizeof(kCtor)) ||
            std::memcmp(reinterpret_cast<const void*>(ctor_addr), kCtor, sizeof(kCtor)) != 0) {
            state.refused = true;
            return false;
        }
        if (!g_text_lookup_trampoline.load(std::memory_order_acquire))
            return false;
        state.installed = true;
        log_runtime_info("item catalog: wheel name labels hooked into text lookup");
        return true;
    }

private:
    void publish_label(uint32_t item_id) noexcept
    {
        if (!labels_live())
            return;
        const uint32_t key = catalog.label_of(item_id);
        const char* const name = catalog.name_of(item_id);
        if (key == 0u || name == nullptr || name[0] == '\0')
            return;

        const char* kept = nullptr;
        try {
            std::lock_guard<std::mutex> guard(labels->mutex);
            kept = labels->words.keep(std::string_view(name));
        } catch (...) {
            return;
        }

        bool hooked = false;
        if (kept != nullptr) {
            try {
                auto& state = label_state();
                std::lock_guard<std::mutex> writer(state.writer);
                hooked = ensure_label_hook(state);
                if (hooked) {
                    const uint32_t n = state.count.load(std::memory_order_relaxed);
                    bool found = false;
                    for (uint32_t i = 0u; i < n && i < state.slots.size(); ++i)
                        found = found || state.slots[i].key == key;
                    if (!found && n < state.slots.size()) {
                        CtorCall ctor{};
                        ctor.ctor = reinterpret_cast<CtorCall::Ctor>(
                            reinterpret_cast<uintptr_t>(labels->game.find_entry) - 0x37580d0u + 0x5946c40u);
                        ctor.entry = &state.slots[n].entry;
                        ctor.get_words = labels->game.get_words;
                        ctor.words = kept;
                        const auto fault =
                            vise::core::invoke_guarded(&ItemCatalogBridge::ctor_thunk, &ctor);
                        if (!fault.faulted && ctor.ok) {
                            state.slots[n].key = key;
                            state.count.store(n + 1u, std::memory_order_release);
                        }
                    }
                }
            } catch (...) {
                hooked = false;
            }
        }

        vise::core::NativeCallContext call;
        const char* const published = kept != nullptr ? kept : name;
        if (!call.push_u64(key) || !call.push_ptr(published))
            return;
        const vise_status_t status = vise::core::text_label_set_native(labels, call);
        if (status == VISE_OK && call.return_u64() != 0u)
            return;
        if (!hooked) {
            static std::atomic<bool> noted{false};
            if (!noted.exchange(true, std::memory_order_acq_rel)) {
                log_runtime_message(VISE_LOG_INFO,
                                    "item catalog: display name is on the wheel row; "
                                    "text lookup has no VISE_WHEEL label yet");
            }
        }
    }

    [[nodiscard]] vise_status_t register_live(const vise_wheel_item_v1& item, uint32_t& out_id)
    {
        vise::core::WheelCatalogView view{};
        if (!resolve(view))
            return VISE_ERR_UNAVAILABLE;

        RegisterWork work{};
        work.catalog = &catalog;
        work.view = &view;
        work.request.item_id = item.item_id;
        work.request.template_id = item.template_id;
        work.request.icon_hash = item.icon_hash;
        work.request.model_hash = item.model_hash;
        work.request.name = item.name;

        CatalogHold hold(catalog);
        if (!hold.held)
            return VISE_ERR_INTERNAL;
        const auto fault = vise::core::invoke_guarded(&ItemCatalogBridge::register_thunk, &work);
        if (fault.faulted) {
            const auto restore_fault =
                vise::core::invoke_guarded(&ItemCatalogBridge::restore_view_thunk, &work);
            if (restore_fault.faulted) {
                log_runtime_fault("item catalog restore after register faulted: ", item.name,
                                  restore_fault);
            }
            log_runtime_fault("item catalog register faulted; row rolled back: ", item.name, fault);
            return VISE_ERR_INTERNAL;
        }
        hold.held = false;
        catalog.leave();
        if (work.status != VISE_OK)
            return work.status;
        out_id = work.out_id;
        publish_label(work.out_id);
        return VISE_OK;
    }

    static vise_status_t VISE_CALL c_register_item(void* ctx,
                                                   const vise_wheel_item_v1* item,
                                                   uint32_t* out_id) noexcept
    {
        if (!ctx || !item || !out_id)
            return VISE_ERR_INVALID_ARG;
        if (item->size < sizeof(vise_wheel_item_v1) || item->item_id == 0u)
            return item->size < sizeof(vise_wheel_item_v1) ? VISE_ERR_ABI_MISMATCH
                                                           : VISE_ERR_INVALID_ARG;
        auto& self = *static_cast<ItemCatalogBridge*>(ctx);
        try {
            return self.register_live(*item, *out_id);
        } catch (const std::bad_alloc&) {
            return VISE_ERR_OUT_OF_MEMORY;
        } catch (...) {
            return VISE_ERR_INTERNAL;
        }
    }

    static int32_t VISE_CALL c_is_registered(void* ctx, uint32_t item_id) noexcept
    {
        if (!ctx)
            return 0;
        return static_cast<ItemCatalogBridge*>(ctx)->catalog.is_registered(item_id) ? 1 : 0;
    }

    static uint32_t VISE_CALL c_registered_count(void* ctx) noexcept
    {
        if (!ctx)
            return 0u;
        return static_cast<ItemCatalogBridge*>(ctx)->catalog.registered_count();
    }

    static vise_status_t VISE_CALL c_list_registered(void* ctx,
                                                    vise_wheel_item_info_v1* out,
                                                    uint32_t cap,
                                                    uint32_t* out_count) noexcept
    {
        if (!ctx || !out_count)
            return VISE_ERR_INVALID_ARG;
        if (cap == 0u) {
            *out_count = 0u;
            return VISE_OK;
        }
        if (!out)
            return VISE_ERR_INVALID_ARG;
        const uint32_t limit = std::min(cap, vise::core::kWheelMaxCustom);
        for (uint32_t i = 0u; i < limit; ++i) {
            if (out[i].size < sizeof(vise_wheel_item_info_v1))
                return VISE_ERR_ABI_MISMATCH;
        }
        try {
            std::array<vise::core::WheelItemRecord, vise::core::kWheelMaxCustom> records{};
            uint32_t count = 0u;
            const auto status = static_cast<ItemCatalogBridge*>(ctx)->catalog.list_registered(
                records.data(), limit, &count);
            if (status != VISE_OK)
                return status;
            if (count > limit)
                count = limit;
            for (uint32_t i = 0u; i < count; ++i) {
                const uint32_t size = out[i].size;
                out[i].item_id = records[i].item_id;
                out[i].template_id = records[i].template_id;
                out[i].icon_hash = records[i].icon_hash;
                out[i].model_hash = records[i].model_hash;
                out[i].name_label = records[i].name_label;
                out[i].name = records[i].name;
                out[i].size = size;
            }
            *out_count = count;
            return VISE_OK;
        } catch (const std::bad_alloc&) {
            return VISE_ERR_OUT_OF_MEMORY;
        } catch (...) {
            return VISE_ERR_INTERNAL;
        }
    }

    static int32_t VISE_CALL c_is_available(void* ctx) noexcept
    {
        if (!ctx)
            return 0;
        try {
            vise::core::WheelCatalogView view{};
            return static_cast<ItemCatalogBridge*>(ctx)->resolve(view) ? 1 : 0;
        } catch (...) {
            return 0;
        }
    }
};

AnimPoseBridge g_pose_bridge;
ShopCatalogBridge g_shop_bridge;
ItemCatalogBridge g_item_bridge;

void* VISE_GAME_CALL vise_text_lookup(void* table, uint32_t hash, uint8_t exact,
                                     void* table_found) noexcept
{
    if (void* found = vise::core::game_ui_text_lookup(table, hash, exact, table_found))
        return found;
    return ItemCatalogBridge::wheel_label(hash);
}
