#pragma once

// Custom social feed owned by VISE: profiles, posts, comments, and likes.
//
// The 1.0.2.1 phone feed (social app 0x09D28E26 / post 0x94B462FC) is script
// heap. Those names are not in game_scarlett_master.exe, and the catalog
// natives at 0x03CD27xx are script handlers that take the UI lock at
// 0x0AAD44E0. This feed does not call them. probe_social_catalog only checks
// their entry bytes. A publish hook, when one is installed, runs under the
// fault guard and a fault disables further pushes without dropping the post.
//
// Lua (script tick), ids are 0 on refusal:
//   vise.native.call("VISE::_SOCIAL_REGISTER_PROFILE",
//       "buf,buf,buf,u64,u32,u32,u32,u32,u32->u32",
//       handle, display_name, bio, avatar_key, followers, following,
//       contact_id, contact_hash, flags)
//   vise.native.call("VISE::_SOCIAL_ADD_POST",
//       "u32,u64,buf,buf,buf,u32,u32,buf->u32",
//       profile_id, image_key, caption, location, timestamp, likes, flags, key)
//   vise.native.call("VISE::_SOCIAL_ADD_COMMENT",
//       "u32,u32,buf,buf,buf,u32->u32",
//       post_id, author_profile_id, author_handle, body, timestamp, flags)
//   vise.native.call("VISE::_SOCIAL_SET_LIKE", "u32,u32,b->i32", kind, id, liked)
//   vise.native.call("VISE::_SOCIAL_POLL_EVENT", "->u32,u32,u32")
//   vise.native.call("VISE::_SOCIAL_CLEAR", "->b")
//   vise.native.call("VISE::_SOCIAL_SNAPSHOT", "buf,i32->i32", out, capacity)
//   vise.native.call("VISE::_SOCIAL_REMOVE", "u32,u32->b", kind, id)
//   vise.native.call("VISE::_SOCIAL_SET_IMAGE", "u32,u64,f32,f32,f32,f32->b",
//       post_id, image_key, u, v, w, h)
//   vise.native.call("VISE::_SOCIAL_SET_INTERACT", "u32,buf->b", post_id, metadata)
//
// Profile/post flags: bit0 verified or liked_by_player, bit1 persist (profile)
// or comments closed (post) or player author (comment), bit2 persist (post
// and comment). Like kind and remove kind: 1 profile (remove only), 2 post,
// 3 comment. Snapshot writes JSON when capacity is large enough and always
// returns the required size including the trailing NUL, or -1 on failure.
// DevBridge GET /v1/social serves the same document for the attached feed.

#include <vise.h>
#include <vise/native_registry.hpp>

#include <array>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <string>
#include <string_view>
#include <vector>

namespace vise::core {

inline constexpr uint64_t social_register_profile_hash = 0x56495345534F4331ull; // "VISESOC1"
inline constexpr uint64_t social_add_post_hash = 0x56495345534F4332ull;         // "VISESOC2"
inline constexpr uint64_t social_add_comment_hash = 0x56495345534F4333ull;      // "VISESOC3"
inline constexpr uint64_t social_set_like_hash = 0x56495345534F4334ull;         // "VISESOC4"
inline constexpr uint64_t social_poll_event_hash = 0x56495345534F4335ull;       // "VISESOC5"
inline constexpr uint64_t social_clear_hash = 0x56495345534F4336ull;            // "VISESOC6"
inline constexpr uint64_t social_snapshot_hash = 0x56495345534F4337ull;         // "VISESOC7"
inline constexpr uint64_t social_remove_hash = 0x56495345534F4338ull;           // "VISESOC8"
inline constexpr uint64_t social_set_image_hash = 0x56495345534F4339ull;        // "VISESOC9"
inline constexpr uint64_t social_set_interact_hash = 0x56495345534F4341ull;     // "VISESOCA"

inline constexpr const char* social_register_profile_name = "VISE::_SOCIAL_REGISTER_PROFILE";
inline constexpr const char* social_add_post_name = "VISE::_SOCIAL_ADD_POST";
inline constexpr const char* social_add_comment_name = "VISE::_SOCIAL_ADD_COMMENT";
inline constexpr const char* social_set_like_name = "VISE::_SOCIAL_SET_LIKE";
inline constexpr const char* social_poll_event_name = "VISE::_SOCIAL_POLL_EVENT";
inline constexpr const char* social_clear_name = "VISE::_SOCIAL_CLEAR";
inline constexpr const char* social_snapshot_name = "VISE::_SOCIAL_SNAPSHOT";
inline constexpr const char* social_remove_name = "VISE::_SOCIAL_REMOVE";
inline constexpr const char* social_set_image_name = "VISE::_SOCIAL_SET_IMAGE";
inline constexpr const char* social_set_interact_name = "VISE::_SOCIAL_SET_INTERACT";

inline constexpr uint32_t social_max_profiles = 64u;
inline constexpr uint32_t social_max_posts = 128u;
inline constexpr uint32_t social_max_comments = 256u;
inline constexpr uint32_t social_max_comments_per_post = 32u;
inline constexpr uint32_t social_max_events = 64u;
inline constexpr uint32_t social_max_count = 1000000000u;
inline constexpr std::size_t social_max_handle = 24u;
inline constexpr std::size_t social_max_display = 48u;
inline constexpr std::size_t social_max_bio = 160u;
inline constexpr std::size_t social_max_caption = 280u;
inline constexpr std::size_t social_max_location = 48u;
inline constexpr std::size_t social_max_timestamp = 32u;
inline constexpr std::size_t social_max_key = 24u;
inline constexpr std::size_t social_max_interact = 64u;
inline constexpr std::size_t social_max_comment = 240u;
inline constexpr std::size_t social_snapshot_max_bytes = 256u * 1024u;
inline constexpr const char* social_persist_blob_name = "vise.social.player";

// Binary-verified 1.0.2.1 (game_scarlett_master.exe, ImageBase 0x140000000,
// SHA-256 e95020b2fa4a721db3df59fdecf75621730ac559d8835252f6c3b658d5a08993).
inline constexpr uint32_t social_num_posts_rva = 0x03CD28A0u;
inline constexpr uint32_t social_num_accounts_rva = 0x03CD2850u;
inline constexpr uint32_t social_post_data_rva = 0x03CD3320u;
inline constexpr uint32_t social_next_post_rva = 0x03CD2730u;
inline constexpr uint32_t social_max_local_photos_rva = 0x03C0B9E0u;
inline constexpr uint32_t social_delete_local_photo_rva = 0x028C0DB0u;
inline constexpr uint32_t social_ui_lock_rva = 0x0AAD44E0u;

// MISC::_GET_NUM_SOCIAL_MEDIA_POSTS. The lea at +15 targets social_ui_lock_rva.
inline constexpr std::array<uint8_t, 22> social_num_posts_prologue = {
    0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x83, 0x79, 0x10, 0x00, 0x48,
    0x89, 0xCE, 0x78, 0x2B, 0x48, 0x8D, 0x3D, 0x2A, 0x1C, 0xE0, 0x06,
};
inline constexpr std::array<uint8_t, 16> social_num_accounts_prologue = {
    0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE, 0x78, 0x2B, 0x48,
};
inline constexpr std::array<uint8_t, 16> social_post_data_prologue = {
    0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE, 0x78, 0x32, 0x48,
};
inline constexpr std::array<uint8_t, 16> social_next_post_prologue = {
    0x56, 0x57, 0x48, 0x83, 0xEC, 0x38, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE, 0x78, 0x3B, 0x48,
};
inline constexpr std::array<uint8_t, 16> social_max_local_photos_prologue = {
    0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE, 0x78, 0x28, 0x48,
};
// C++ photo-delete body at social_delete_local_photo_rva. The script native
// GRAPHICS::_REQUEST_DELETE_LOCAL_PHOTO is a different function (0x03C11870).
// The probe only compares these bytes. It never calls either function.
inline constexpr std::array<uint8_t, 16> social_delete_local_photo_prologue = {
    0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x40, 0x89, 0xCF, 0x48, 0x8D, 0x5C, 0x24, 0x30, 0x45, 0x31,
};

enum class SocialStatus : int32_t {
    ok = 0,
    invalid = 1,
    full = 2,
    duplicate = 3,
    missing = 4,
    closed = 5,
    comments_closed = 6,
};

enum class SocialEventKind : uint32_t {
    none = 0,
    profile_added = 1,
    profile_removed = 2,
    post_added = 3,
    post_removed = 4,
    comment_added = 5,
    post_liked = 6,
    comment_liked = 7,
    interacted = 8,
    cleared = 9,
};

enum class SocialRecordKind : uint32_t {
    profile = 1,
    post = 2,
    comment = 3,
};

struct SocialProfile {
    uint32_t id = 0;
    std::string handle;
    std::string display_name;
    std::string bio;
    uint64_t avatar_key = 0;
    bool verified = false;
    uint32_t followers = 0;
    uint32_t following = 0;
    uint32_t contact_id = 0;
    uint32_t contact_hash = 0;
    bool persist = false;
};

struct SocialPost {
    uint32_t id = 0;
    uint32_t profile_id = 0;
    uint64_t image_key = 0;
    bool has_uv = false;
    float uv_u = 0.f;
    float uv_v = 0.f;
    float uv_w = 0.f;
    float uv_h = 0.f;
    std::string caption;
    std::string location;
    std::string timestamp_label;
    uint32_t likes = 0;
    bool liked_by_player = false;
    bool allow_comments = true;
    bool persist = false;
    std::string key;
    std::string on_interact;
};

struct SocialComment {
    uint32_t id = 0;
    uint32_t post_id = 0;
    uint32_t author_profile_id = 0;
    std::string author_handle;
    bool is_player = false;
    std::string body;
    uint32_t likes = 0;
    bool liked_by_player = false;
    std::string timestamp_label;
    bool persist = false;
};

struct SocialEvent {
    SocialEventKind kind = SocialEventKind::none;
    uint32_t primary_id = 0;
    uint32_t secondary_id = 0;
};

struct SocialProfileDesc {
    std::string handle;
    std::string display_name;
    std::string bio;
    uint64_t avatar_key = 0;
    bool verified = false;
    uint32_t followers = 0;
    uint32_t following = 0;
    uint32_t contact_id = 0;
    uint32_t contact_hash = 0;
    bool persist = false;
};

struct SocialPostDesc {
    uint32_t profile_id = 0;
    uint64_t image_key = 0;
    std::string caption;
    std::string location;
    std::string timestamp_label;
    uint32_t likes = 0;
    bool liked_by_player = false;
    bool allow_comments = true;
    bool persist = false;
    std::string key;
    std::string on_interact;
    bool has_uv = false;
    float uv_u = 0.f;
    float uv_v = 0.f;
    float uv_w = 0.f;
    float uv_h = 0.f;
};

struct SocialCommentDesc {
    uint32_t post_id = 0;
    uint32_t author_profile_id = 0;
    std::string author_handle;
    bool is_player = false;
    std::string body;
    std::string timestamp_label;
    bool persist = false;
};

// Optional stand-in for the story-save blob. A null load/store uses
// save_blob when that service is installed, and otherwise stays transient.
struct SocialPersistIo {
    bool (*load)(void* user, std::string& out) noexcept = nullptr;
    bool (*store)(void* user, const void* data, std::size_t size) noexcept = nullptr;
    void* user = nullptr;
};

using SocialByteReader = bool (*)(void* user, uint32_t rva, uint8_t* out, uint32_t length) noexcept;
using SocialPublishHook = bool (*)(void* user, uint32_t post_id, uint64_t image_key) noexcept;

struct SocialCatalogProbe {
    bool catalog_matched = false;
    bool feed_writer = false;
    bool read_faulted = false;
    uint32_t ui_lock_rva = 0;
};

// Decodes the RIP-relative lea at byte +15 (`48 8D 3D disp32`) of a catalog
// wrapper whose instruction ends at site_rva + 22. Returns false when the
// opcode is not that lea.
bool social_prologue_lock_rva(const uint8_t* bytes, std::size_t length, uint32_t site_rva,
                              uint32_t& out_target) noexcept;

class SocialFeed {
public:
    SocialFeed();
    ~SocialFeed();

    SocialFeed(const SocialFeed&) = delete;
    SocialFeed& operator=(const SocialFeed&) = delete;

    void set_persist_io(SocialPersistIo io) noexcept;
    void reload_persist() noexcept;
    void attach_bridge() noexcept;
    void detach_bridge() noexcept;

    // Compares the verified 1.0.2.1 catalog and photo prologues. A fault or a
    // mismatch leaves catalog_matched false and never calls the game.
    SocialCatalogProbe probe_catalog(SocialByteReader read, void* user) noexcept;
    SocialCatalogProbe bind_game_image(uintptr_t image_base, uint32_t image_size) noexcept;
    void set_publish_hook(SocialPublishHook hook, void* user) noexcept;

    uint32_t register_profile(const SocialProfileDesc& desc, SocialStatus* status = nullptr);
    uint32_t add_post(const SocialPostDesc& desc, SocialStatus* status = nullptr);
    uint32_t add_comment(const SocialCommentDesc& desc, SocialStatus* status = nullptr);
    int32_t set_like(SocialRecordKind kind, uint32_t id, bool liked, SocialStatus* status = nullptr);
    bool set_image(uint32_t post_id, uint64_t image_key, float u, float v, float w, float h,
                   SocialStatus* status = nullptr);
    bool set_interact(uint32_t post_id, std::string_view metadata, SocialStatus* status = nullptr);
    bool interact(uint32_t post_id, SocialStatus* status = nullptr);
    bool remove(SocialRecordKind kind, uint32_t id, SocialStatus* status = nullptr);
    bool poll(SocialEvent& out) noexcept;
    void clear() noexcept;
    void shutdown() noexcept;

    bool find_profile(uint32_t id, SocialProfile& out) const;
    bool find_profile_by_handle(std::string_view handle, SocialProfile& out) const;
    bool find_profile_by_contact(uint32_t contact_id, uint32_t contact_hash, SocialProfile& out) const;
    bool find_post(uint32_t id, SocialPost& out) const;
    // Newest post first. Comments are oldest first.
    void copy_posts(std::vector<SocialPost>& out) const;
    void copy_comments(uint32_t post_id, std::vector<SocialComment>& out) const;

    uint32_t profile_count() const noexcept;
    uint32_t post_count() const noexcept;
    uint32_t comment_count() const noexcept;
    uint32_t event_count() const noexcept;
    bool closed() const noexcept;
    bool catalog_matched() const noexcept;
    bool push_disabled() const noexcept;

    std::string export_json() const;

    // Defined in the core translation unit. Callers only ever hold the feed.
    struct Impl;

private:
    Impl& data();
    const Impl& data() const;

    std::shared_ptr<Impl> impl_;
};

// JSON for the feed most recently attached, or an empty open feed.
std::string social_bridge_json();

vise_status_t social_register_profile_native(void* user, NativeCallContext& ctx) noexcept;
vise_status_t social_add_post_native(void* user, NativeCallContext& ctx) noexcept;
vise_status_t social_add_comment_native(void* user, NativeCallContext& ctx) noexcept;
vise_status_t social_set_like_native(void* user, NativeCallContext& ctx) noexcept;
vise_status_t social_poll_event_native(void* user, NativeCallContext& ctx) noexcept;
vise_status_t social_clear_native(void* user, NativeCallContext& ctx) noexcept;
vise_status_t social_snapshot_native(void* user, NativeCallContext& ctx) noexcept;
vise_status_t social_remove_native(void* user, NativeCallContext& ctx) noexcept;
vise_status_t social_set_image_native(void* user, NativeCallContext& ctx) noexcept;
vise_status_t social_set_interact_native(void* user, NativeCallContext& ctx) noexcept;

vise_status_t register_social_natives(NativeRegistry& registry, SocialFeed& feed) noexcept;

} // namespace vise::core
