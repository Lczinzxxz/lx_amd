#include <vise/social_feed.hpp>

#include <vise/fault_guard.hpp>
#include <vise/save_blob.hpp>

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <deque>
#include <limits>
#include <mutex>
#include <new>
#include <string>
#include <unordered_map>
#include <utility>
#include <vector>

namespace vise::core {
namespace {

struct SavedLike {
    std::string handle;
    std::string key;
};

struct SavedComment {
    std::string handle;
    std::string key;
    std::string body;
    std::string timestamp;
};

struct ProbeSite {
    uint32_t rva = 0;
    const uint8_t* bytes = nullptr;
    uint32_t length = 0;
};

constexpr uint32_t kPersistMagic = 0x434F5356u; // 'VSOC' little-endian
constexpr uint16_t kPersistVersion = 1u;

void set_status(SocialStatus* status, SocialStatus value) noexcept
{
    if (status != nullptr)
        *status = value;
}

std::string lower_ascii(std::string_view text)
{
    std::string out(text);
    for (char& ch : out) {
        if (ch >= 'A' && ch <= 'Z')
            ch = static_cast<char>(ch - 'A' + 'a');
    }
    return out;
}

bool text_ok(std::string_view text, std::size_t max_len, bool allow_empty)
{
    if (text.size() > max_len)
        return false;
    if (text.empty())
        return allow_empty;

    const auto* cursor = reinterpret_cast<const unsigned char*>(text.data());
    const auto* const end = cursor + text.size();
    while (cursor < end) {
        const unsigned char lead = *cursor;
        if (lead < 0x20u || lead == 0x7Fu)
            return false;
        if (lead < 0x80u) {
            ++cursor;
            continue;
        }

        int need = 0;
        uint32_t code = 0;
        if ((lead & 0xE0u) == 0xC0u) {
            need = 2;
            code = lead & 0x1Fu;
        } else if ((lead & 0xF0u) == 0xE0u) {
            need = 3;
            code = lead & 0x0Fu;
        } else if ((lead & 0xF8u) == 0xF0u) {
            need = 4;
            code = lead & 0x07u;
        } else {
            return false;
        }
        if (cursor + need > end)
            return false;
        for (int extra = 1; extra < need; ++extra) {
            const unsigned char cont = cursor[extra];
            if ((cont & 0xC0u) != 0x80u)
                return false;
            code = (code << 6) | (cont & 0x3Fu);
        }
        if (need == 2 && code < 0x80u)
            return false;
        if (need == 3 && code < 0x800u)
            return false;
        if (need == 4 && (code < 0x10000u || code > 0x10FFFFu))
            return false;
        if (code >= 0xD800u && code <= 0xDFFFu)
            return false;
        if (code < 0x20u || code == 0x7Fu)
            return false;
        cursor += need;
    }
    return true;
}

bool normalize_handle(std::string_view text, std::string& stored)
{
    if (!text.empty() && text.front() == '@')
        text.remove_prefix(1);
    if (text.size() < 2u || text.size() > social_max_handle)
        return false;
    for (const unsigned char ch : text) {
        const bool ok = (ch >= 'A' && ch <= 'Z') || (ch >= 'a' && ch <= 'z') ||
                        (ch >= '0' && ch <= '9') || ch == '_';
        if (!ok)
            return false;
    }
    stored.assign(text);
    return true;
}

bool key_ok(std::string_view key)
{
    if (key.empty())
        return true;
    if (key.size() > social_max_key)
        return false;
    for (const unsigned char ch : key) {
        const bool ok = (ch >= 'A' && ch <= 'Z') || (ch >= 'a' && ch <= 'z') ||
                        (ch >= '0' && ch <= '9') || ch == '_' || ch == '-';
        if (!ok)
            return false;
    }
    return true;
}

uint32_t clamp_count(uint32_t value) noexcept
{
    return value > social_max_count ? social_max_count : value;
}

uint32_t clamp_u64_count(uint64_t value) noexcept
{
    if (value > social_max_count)
        return social_max_count;
    return static_cast<uint32_t>(value);
}

bool as_u32(uint64_t value, uint32_t& out) noexcept
{
    if (value > 0xffffffffull)
        return false;
    out = static_cast<uint32_t>(value);
    return true;
}

bool uv_ok(float u, float v, float w, float h, bool& clear) noexcept
{
    if (!std::isfinite(u) || !std::isfinite(v) || !std::isfinite(w) || !std::isfinite(h))
        return false;
    if (w == 0.f && h == 0.f) {
        clear = true;
        return true;
    }
    clear = false;
    return u >= 0.f && u <= 1.f && v >= 0.f && v <= 1.f && w > 0.f && w <= 1.f && h > 0.f &&
           h <= 1.f;
}

void append_json_string(std::string& out, std::string_view text)
{
    out.push_back('"');
    for (const unsigned char ch : text) {
        if (ch == '"') {
            out += "\\\"";
        } else if (ch == '\\') {
            out += "\\\\";
        } else if (ch < 0x20u) {
            char hex[8];
            std::snprintf(hex, sizeof(hex), "\\u%04X", static_cast<unsigned>(ch));
            out += hex;
        } else {
            out.push_back(static_cast<char>(ch));
        }
    }
    out.push_back('"');
}

void append_hex_u64(std::string& out, uint64_t value)
{
    char buf[32];
    const int wrote =
        std::snprintf(buf, sizeof(buf), "0x%llX", static_cast<unsigned long long>(value));
    if (wrote > 0)
        out.append(buf, static_cast<std::size_t>(wrote));
    else
        out += "0x0";
}

void append_bool(std::string& out, bool value)
{
    out += value ? "true" : "false";
}

struct CStringCopy {
    const char* src = nullptr;
    char* dst = nullptr;
    std::size_t cap = 0;
    bool truncated = false;
};

void copy_cstr_thunk(void* user)
{
    auto* job = static_cast<CStringCopy*>(user);
    if (job->dst == nullptr || job->cap == 0u)
        return;
    if (job->src == nullptr) {
        job->dst[0] = '\0';
        return;
    }
    std::size_t length = 0u;
    while (job->src[length] != '\0') {
        if (length + 1u >= job->cap) {
            job->truncated = true;
            job->dst[0] = '\0';
            return;
        }
        job->dst[length] = job->src[length];
        ++length;
    }
    job->dst[length] = '\0';
}

enum class CopyResult { ok, too_long, fault };

CopyResult copy_native_string(const char* src, char* dst, std::size_t cap) noexcept
{
    CStringCopy job{src, dst, cap, false};
    const FaultReport report = invoke_guarded(&copy_cstr_thunk, &job);
    if (report.faulted) {
        if (cap != 0u)
            dst[0] = '\0';
        return CopyResult::fault;
    }
    if (job.truncated)
        return CopyResult::too_long;
    return CopyResult::ok;
}

struct PublishCall {
    SocialPublishHook hook = nullptr;
    void* user = nullptr;
    uint32_t post_id = 0;
    uint64_t image_key = 0;
};

void publish_thunk(void* user)
{
    auto* call = static_cast<PublishCall*>(user);
    if (call->hook != nullptr)
        (void)call->hook(call->user, call->post_id, call->image_key);
}

struct ProbeJob {
    SocialByteReader read = nullptr;
    void* user = nullptr;
    bool matched = false;
    uint32_t lock_rva = 0;
};

void probe_thunk(void* user)
{
    auto* job = static_cast<ProbeJob*>(user);
    const ProbeSite sites[] = {
        {social_num_posts_rva, social_num_posts_prologue.data(),
         static_cast<uint32_t>(social_num_posts_prologue.size())},
        {social_num_accounts_rva, social_num_accounts_prologue.data(),
         static_cast<uint32_t>(social_num_accounts_prologue.size())},
        {social_post_data_rva, social_post_data_prologue.data(),
         static_cast<uint32_t>(social_post_data_prologue.size())},
        {social_next_post_rva, social_next_post_prologue.data(),
         static_cast<uint32_t>(social_next_post_prologue.size())},
        {social_max_local_photos_rva, social_max_local_photos_prologue.data(),
         static_cast<uint32_t>(social_max_local_photos_prologue.size())},
        {social_delete_local_photo_rva, social_delete_local_photo_prologue.data(),
         static_cast<uint32_t>(social_delete_local_photo_prologue.size())},
    };

    job->matched = true;
    for (const ProbeSite& site : sites) {
        uint8_t got[22]{};
        if (site.length > sizeof(got) || job->read == nullptr ||
            !job->read(job->user, site.rva, got, site.length) ||
            std::memcmp(got, site.bytes, site.length) != 0) {
            job->matched = false;
            return;
        }
        if (site.rva == social_num_posts_rva) {
            uint32_t target = 0u;
            if (!social_prologue_lock_rva(got, site.length, site.rva, target)) {
                job->matched = false;
                return;
            }
            job->lock_rva = target;
        }
    }
}

std::string post_index_key(std::string_view handle, std::string_view key)
{
    std::string index = lower_ascii(handle);
    index.push_back('\n');
    index += lower_ascii(key);
    return index;
}

void push_event(std::deque<SocialEvent>& events, SocialEvent event)
{
    if (events.size() >= social_max_events)
        events.pop_front();
    events.push_back(event);
}

} // namespace

struct SocialFeed::Impl {
    mutable std::mutex mutex;
    bool closed = false;
    bool catalog_matched = false;
    bool feed_writer = false;
    bool persist_dirty = false;
    std::atomic<bool> push_disabled{false};
    SocialPublishHook publish = nullptr;
    void* publish_user = nullptr;
    SocialPersistIo io{};
    uint64_t persist_generation = 0;
    bool persist_known = false;
    bool persist_loaded = false;
    uint32_t next_profile = 1;
    uint32_t next_post = 1;
    uint32_t next_comment = 1;
    std::vector<uint32_t> profile_order;
    std::unordered_map<uint32_t, SocialProfile> profiles;
    std::unordered_map<std::string, uint32_t> handle_index;
    std::unordered_map<uint32_t, uint32_t> contact_id_index;
    std::unordered_map<uint32_t, uint32_t> contact_hash_index;
    std::unordered_map<uint32_t, SocialPost> posts;
    std::vector<uint32_t> post_order;
    std::unordered_map<std::string, uint32_t> post_keys;
    std::unordered_map<uint32_t, SocialComment> comments;
    std::unordered_map<uint32_t, std::vector<uint32_t>> comments_by_post;
    std::deque<SocialEvent> events;
    std::vector<SavedLike> saved_likes;
    std::vector<SavedComment> saved_comments;
};

namespace {

std::mutex g_bridge_mu;
std::weak_ptr<SocialFeed::Impl> g_bridge;

void wipe_records(SocialFeed::Impl& data)
{
    data.profile_order.clear();
    data.profiles.clear();
    data.handle_index.clear();
    data.contact_id_index.clear();
    data.contact_hash_index.clear();
    data.posts.clear();
    data.post_order.clear();
    data.post_keys.clear();
    data.comments.clear();
    data.comments_by_post.clear();
    data.saved_likes.clear();
    data.saved_comments.clear();
    data.next_profile = 1u;
    data.next_post = 1u;
    data.next_comment = 1u;
}

bool body_exists(const SocialFeed::Impl& data, uint32_t post_id, std::string_view body)
{
    const auto list = data.comments_by_post.find(post_id);
    if (list == data.comments_by_post.end())
        return false;
    for (const uint32_t comment_id : list->second) {
        const auto comment = data.comments.find(comment_id);
        if (comment != data.comments.end() && comment->second.body == body)
            return true;
    }
    return false;
}

bool append_comment_record(SocialFeed::Impl& data, SocialComment comment, bool emit)
{
    if (data.next_comment == 0u || data.comments.size() >= social_max_comments)
        return false;
    auto& list = data.comments_by_post[comment.post_id];
    if (list.size() >= social_max_comments_per_post)
        return false;
    comment.id = data.next_comment++;
    const uint32_t id = comment.id;
    const uint32_t post_id = comment.post_id;
    list.push_back(id);
    data.comments.emplace(id, std::move(comment));
    if (emit)
        push_event(data.events, SocialEvent{SocialEventKind::comment_added, id, post_id});
    return true;
}

void consume_saved(SocialFeed::Impl& data, SocialPost& post, std::string_view handle_lower)
{
    if (post.key.empty())
        return;
    const std::string key_lower = lower_ascii(post.key);
    for (auto like = data.saved_likes.begin(); like != data.saved_likes.end(); ++like) {
        if (like->handle == handle_lower && like->key == key_lower) {
            if (!post.liked_by_player) {
                post.liked_by_player = true;
                if (post.likes < social_max_count)
                    ++post.likes;
            }
            data.saved_likes.erase(like);
            break;
        }
    }

    std::vector<SavedComment> keep;
    keep.reserve(data.saved_comments.size());
    for (SavedComment& saved : data.saved_comments) {
        if (saved.handle != handle_lower || saved.key != key_lower) {
            keep.push_back(std::move(saved));
            continue;
        }
        if (body_exists(data, post.id, saved.body))
            continue;
        SocialComment comment;
        comment.post_id = post.id;
        comment.author_handle = "player";
        comment.is_player = true;
        comment.body = saved.body;
        comment.timestamp_label = saved.timestamp;
        comment.persist = true;
        if (!append_comment_record(data, std::move(comment), true))
            keep.push_back(std::move(saved));
    }
    data.saved_comments.swap(keep);
}

void erase_comments_of(SocialFeed::Impl& data, uint32_t post_id)
{
    const auto list = data.comments_by_post.find(post_id);
    if (list == data.comments_by_post.end())
        return;
    for (const uint32_t comment_id : list->second)
        data.comments.erase(comment_id);
    data.comments_by_post.erase(list);
}

void erase_post_record(SocialFeed::Impl& data, uint32_t post_id, bool emit)
{
    const auto post = data.posts.find(post_id);
    if (post == data.posts.end())
        return;
    const auto profile = data.profiles.find(post->second.profile_id);
    if (profile != data.profiles.end() && !post->second.key.empty())
        data.post_keys.erase(post_index_key(profile->second.handle, post->second.key));
    erase_comments_of(data, post_id);
    data.post_order.erase(std::remove(data.post_order.begin(), data.post_order.end(), post_id),
                          data.post_order.end());
    data.posts.erase(post);
    if (emit)
        push_event(data.events, SocialEvent{SocialEventKind::post_removed, post_id, 0u});
}

struct PersistBlob {
    bool too_large = false;
    bool any = false;
    std::string bytes;
};

void append_u8(std::string& out, uint8_t value)
{
    out.push_back(static_cast<char>(value));
}

void append_u16(std::string& out, uint16_t value)
{
    out.push_back(static_cast<char>(value & 0xffu));
    out.push_back(static_cast<char>((value >> 8) & 0xffu));
}

void append_u32(std::string& out, uint32_t value)
{
    for (int shift = 0; shift < 32; shift += 8)
        out.push_back(static_cast<char>((value >> shift) & 0xffu));
}

PersistBlob encode_persist(const SocialFeed::Impl& data)
{
    struct LikeRow {
        std::string handle;
        std::string key;
    };
    struct CommentRow {
        std::string handle;
        std::string key;
        std::string body;
        std::string timestamp;
    };
    std::vector<LikeRow> likes;
    std::vector<CommentRow> comments;
    for (const uint32_t post_id : data.post_order) {
        const auto post = data.posts.find(post_id);
        const auto profile = post == data.posts.end()
                                 ? data.profiles.end()
                                 : data.profiles.find(post->second.profile_id);
        if (post == data.posts.end() || profile == data.profiles.end() || post->second.key.empty())
            continue;
        const std::string handle = lower_ascii(profile->second.handle);
        const std::string key = lower_ascii(post->second.key);
        if (post->second.persist && post->second.liked_by_player)
            likes.push_back(LikeRow{handle, key});
        const auto list = data.comments_by_post.find(post_id);
        if (list == data.comments_by_post.end())
            continue;
        for (const uint32_t comment_id : list->second) {
            const auto comment = data.comments.find(comment_id);
            if (comment == data.comments.end() || !comment->second.is_player)
                continue;
            if (!post->second.persist && !comment->second.persist)
                continue;
            comments.push_back(
                CommentRow{handle, key, comment->second.body, comment->second.timestamp_label});
        }
    }

    PersistBlob blob;
    blob.any = !likes.empty() || !comments.empty();
    if (likes.size() > 0xffffu || comments.size() > 0xffffu) {
        blob.too_large = true;
        return blob;
    }
    append_u32(blob.bytes, kPersistMagic);
    append_u16(blob.bytes, kPersistVersion);
    append_u16(blob.bytes, static_cast<uint16_t>(likes.size()));
    append_u16(blob.bytes, static_cast<uint16_t>(comments.size()));
    append_u16(blob.bytes, 0u);
    for (const LikeRow& like : likes) {
        append_u8(blob.bytes, static_cast<uint8_t>(like.handle.size()));
        blob.bytes += like.handle;
        append_u8(blob.bytes, static_cast<uint8_t>(like.key.size()));
        blob.bytes += like.key;
    }
    for (const CommentRow& comment : comments) {
        append_u8(blob.bytes, static_cast<uint8_t>(comment.handle.size()));
        blob.bytes += comment.handle;
        append_u8(blob.bytes, static_cast<uint8_t>(comment.key.size()));
        blob.bytes += comment.key;
        append_u16(blob.bytes, static_cast<uint16_t>(comment.body.size()));
        blob.bytes += comment.body;
        append_u8(blob.bytes, static_cast<uint8_t>(comment.timestamp.size()));
        blob.bytes += comment.timestamp;
    }
    if (blob.bytes.size() > save_blob_max_bytes)
        blob.too_large = true;
    return blob;
}

struct ByteCursor {
    const uint8_t* cursor = nullptr;
    const uint8_t* end = nullptr;
    bool ok = true;

    uint8_t u8()
    {
        if (cursor >= end) {
            ok = false;
            return 0u;
        }
        return *cursor++;
    }

    uint16_t u16()
    {
        if (end - cursor < 2) {
            ok = false;
            cursor = end;
            return 0u;
        }
        const uint16_t value = static_cast<uint16_t>(cursor[0] | (static_cast<uint16_t>(cursor[1]) << 8));
        cursor += 2;
        return value;
    }

    uint32_t u32()
    {
        if (end - cursor < 4) {
            ok = false;
            cursor = end;
            return 0u;
        }
        const uint32_t value = static_cast<uint32_t>(cursor[0]) |
                               (static_cast<uint32_t>(cursor[1]) << 8) |
                               (static_cast<uint32_t>(cursor[2]) << 16) |
                               (static_cast<uint32_t>(cursor[3]) << 24);
        cursor += 4;
        return value;
    }

    std::string bytes(std::size_t count)
    {
        if (count > static_cast<std::size_t>(end - cursor)) {
            ok = false;
            cursor = end;
            return {};
        }
        std::string value(reinterpret_cast<const char*>(cursor), count);
        cursor += count;
        return value;
    }
};

bool decode_persist(std::string_view raw, std::vector<SavedLike>& likes,
                    std::vector<SavedComment>& comments)
{
    likes.clear();
    comments.clear();
    if (raw.size() < 12u)
        return false;
    ByteCursor cursor{reinterpret_cast<const uint8_t*>(raw.data()),
                      reinterpret_cast<const uint8_t*>(raw.data()) + raw.size(), true};
    if (cursor.u32() != kPersistMagic || cursor.u16() != kPersistVersion)
        return false;
    const uint16_t like_count = cursor.u16();
    const uint16_t comment_count = cursor.u16();
    (void)cursor.u16();
    likes.reserve(like_count);
    for (uint16_t index = 0; index < like_count; ++index) {
        const uint8_t handle_len = cursor.u8();
        std::string handle = cursor.bytes(handle_len);
        const uint8_t key_len = cursor.u8();
        std::string key = cursor.bytes(key_len);
        std::string stored;
        if (!cursor.ok || !normalize_handle(handle, stored) || !key_ok(key) || key.empty())
            return false;
        likes.push_back(SavedLike{lower_ascii(stored), lower_ascii(key)});
    }
    comments.reserve(comment_count);
    for (uint16_t index = 0; index < comment_count; ++index) {
        const uint8_t handle_len = cursor.u8();
        std::string handle = cursor.bytes(handle_len);
        const uint8_t key_len = cursor.u8();
        std::string key = cursor.bytes(key_len);
        const uint16_t body_len = cursor.u16();
        std::string body = cursor.bytes(body_len);
        const uint8_t stamp_len = cursor.u8();
        std::string stamp = cursor.bytes(stamp_len);
        std::string stored;
        if (!cursor.ok || !normalize_handle(handle, stored) || !key_ok(key) || key.empty() ||
            !text_ok(body, social_max_comment, false) ||
            !text_ok(stamp, social_max_timestamp, true))
            return false;
        comments.push_back(
            SavedComment{lower_ascii(stored), lower_ascii(key), std::move(body), std::move(stamp)});
    }
    return cursor.ok && cursor.cursor == cursor.end;
}

void apply_saved_to_existing(SocialFeed::Impl& data)
{
    for (const uint32_t post_id : data.post_order) {
        auto post = data.posts.find(post_id);
        auto profile = post == data.posts.end() ? data.profiles.end()
                                                : data.profiles.find(post->second.profile_id);
        if (post == data.posts.end() || profile == data.profiles.end())
            continue;
        consume_saved(data, post->second, lower_ascii(profile->second.handle));
    }
}

bool load_raw_persist(SocialFeed::Impl& data, std::string& raw, bool& present)
{
    present = false;
    raw.clear();
    if (data.io.load != nullptr) {
        if (!data.io.load(data.io.user, raw))
            return false;
        present = !raw.empty();
        return true;
    }

    if (!save_blob_installed() && data.persist_generation == 0u) {
        // save_blob_current still answers before a story load when generation is 0.
    }
    uint64_t generation = 0u;
    bool known = false;
    bool has_blob = false;
    const SaveBlobStatus status =
        save_blob_current(social_persist_blob_name, generation, raw, has_blob, known);
    if (status != SaveBlobStatus::ok)
        return false;
    data.persist_generation = generation;
    data.persist_known = known;
    present = known && has_blob;
    return known;
}

void store_raw_persist(SocialFeed::Impl& data, const PersistBlob& blob)
{
    if (blob.too_large)
        return;
    if (!blob.any && !data.persist_dirty)
        return;
    if (data.io.store != nullptr) {
        if (data.io.store(data.io.user, blob.bytes.data(), blob.bytes.size()))
            data.persist_dirty = true;
        return;
    }
    if (!data.persist_known) {
        std::string ignored;
        bool present = false;
        if (!load_raw_persist(data, ignored, present) || !data.persist_known)
            return;
    }
    if (blob.bytes.size() > save_blob_max_bytes)
        return;
    const SaveBlobStatus status = save_blob_set(social_persist_blob_name, data.persist_generation,
                                                blob.bytes.data(), blob.bytes.size());
    if (status == SaveBlobStatus::ok)
        data.persist_dirty = true;
}

void flush_persist(SocialFeed::Impl& data)
{
    const PersistBlob blob = encode_persist(data);
    store_raw_persist(data, blob);
}

std::string export_unlocked(const SocialFeed::Impl& data)
{
    std::string out;
    out.reserve(1024u);
    out += "{\"ok\":true,\"closed\":";
    append_bool(out, data.closed);
    out += ",\"profiles\":[";
    bool first_profile = true;
    for (const uint32_t profile_id : data.profile_order) {
        const auto profile = data.profiles.find(profile_id);
        if (profile == data.profiles.end())
            continue;
        const SocialProfile& item = profile->second;
        if (!first_profile)
            out.push_back(',');
        first_profile = false;
        out += "{\"id\":" + std::to_string(item.id) + ",\"handle\":";
        append_json_string(out, item.handle);
        out += ",\"display_name\":";
        append_json_string(out, item.display_name);
        out += ",\"bio\":";
        append_json_string(out, item.bio);
        out += ",\"avatar_key\":\"";
        append_hex_u64(out, item.avatar_key);
        out += "\",\"verified\":";
        append_bool(out, item.verified);
        out += ",\"followers\":" + std::to_string(item.followers);
        out += ",\"following\":" + std::to_string(item.following);
        out += ",\"contact_id\":" + std::to_string(item.contact_id);
        out += ",\"contact_hash\":\"";
        append_hex_u64(out, item.contact_hash);
        out += "\",\"persist\":";
        append_bool(out, item.persist);
        out.push_back('}');
    }
    out += "],\"posts\":[";
    bool first_post = true;
    for (auto post_id = data.post_order.rbegin(); post_id != data.post_order.rend(); ++post_id) {
        const auto post = data.posts.find(*post_id);
        if (post == data.posts.end())
            continue;
        const SocialPost& item = post->second;
        if (!first_post)
            out.push_back(',');
        first_post = false;
        out += "{\"id\":" + std::to_string(item.id);
        out += ",\"profile_id\":" + std::to_string(item.profile_id);
        out += ",\"image_key\":\"";
        append_hex_u64(out, item.image_key);
        out += "\",\"caption\":";
        append_json_string(out, item.caption);
        out += ",\"location\":";
        append_json_string(out, item.location);
        out += ",\"timestamp_label\":";
        append_json_string(out, item.timestamp_label);
        out += ",\"likes\":" + std::to_string(item.likes);
        out += ",\"liked_by_player\":";
        append_bool(out, item.liked_by_player);
        out += ",\"allow_comments\":";
        append_bool(out, item.allow_comments);
        out += ",\"persist\":";
        append_bool(out, item.persist);
        out += ",\"key\":";
        append_json_string(out, item.key);
        out += ",\"on_interact\":";
        append_json_string(out, item.on_interact);
        out += ",\"has_uv\":";
        append_bool(out, item.has_uv);
        char uv[96];
        std::snprintf(uv, sizeof(uv), ",\"uv\":[%.6g,%.6g,%.6g,%.6g],\"comments\":[", item.uv_u,
                      item.uv_v, item.uv_w, item.uv_h);
        out += uv;
        bool first_comment = true;
        const auto list = data.comments_by_post.find(item.id);
        if (list != data.comments_by_post.end()) {
            for (const uint32_t comment_id : list->second) {
                const auto comment = data.comments.find(comment_id);
                if (comment == data.comments.end())
                    continue;
                const SocialComment& row = comment->second;
                if (!first_comment)
                    out.push_back(',');
                first_comment = false;
                out += "{\"id\":" + std::to_string(row.id);
                out += ",\"post_id\":" + std::to_string(row.post_id);
                out += ",\"author_profile_id\":" + std::to_string(row.author_profile_id);
                out += ",\"author_handle\":";
                append_json_string(out, row.author_handle);
                out += ",\"is_player\":";
                append_bool(out, row.is_player);
                out += ",\"body\":";
                append_json_string(out, row.body);
                out += ",\"likes\":" + std::to_string(row.likes);
                out += ",\"liked_by_player\":";
                append_bool(out, row.liked_by_player);
                out += ",\"timestamp_label\":";
                append_json_string(out, row.timestamp_label);
                out += ",\"persist\":";
                append_bool(out, row.persist);
                out.push_back('}');
            }
        }
        out += "]}";
    }
    out += "],\"game\":{\"catalog_matched\":";
    append_bool(out, data.catalog_matched);
    out += ",\"feed_writer\":";
    append_bool(out, data.feed_writer);
    out += ",\"ui_lock_rva\":\"";
    if (data.catalog_matched) {
        char lock_hex[16];
        std::snprintf(lock_hex, sizeof(lock_hex), "0x%08X", data.catalog_matched ? social_ui_lock_rva : 0u);
        out += lock_hex;
    } else {
        out += "0x0";
    }
    out += "\",\"push_disabled\":";
    append_bool(out, data.push_disabled.load(std::memory_order_acquire));
    out += "}}";
    return out;
}

std::string empty_bridge_json()
{
    return "{\"ok\":true,\"closed\":false,\"profiles\":[],\"posts\":[],\"game\":{"
           "\"catalog_matched\":false,\"feed_writer\":false,\"ui_lock_rva\":\"0x0\","
           "\"push_disabled\":false}}";
}

uint32_t register_profile_locked(SocialFeed::Impl& data, const SocialProfileDesc& desc,
                                 SocialStatus* status)
{
    if (data.closed) {
        set_status(status, SocialStatus::closed);
        return 0u;
    }
    std::string handle;
    if (!normalize_handle(desc.handle, handle) ||
        !text_ok(desc.display_name, social_max_display, false) ||
        !text_ok(desc.bio, social_max_bio, true)) {
        set_status(status, SocialStatus::invalid);
        return 0u;
    }
    const std::string handle_key = lower_ascii(handle);
    if (data.handle_index.find(handle_key) != data.handle_index.end() ||
        (desc.contact_id != 0u &&
         data.contact_id_index.find(desc.contact_id) != data.contact_id_index.end()) ||
        (desc.contact_hash != 0u &&
         data.contact_hash_index.find(desc.contact_hash) != data.contact_hash_index.end())) {
        set_status(status, SocialStatus::duplicate);
        return 0u;
    }
    if (data.profiles.size() >= social_max_profiles || data.next_profile == 0u) {
        set_status(status, SocialStatus::full);
        return 0u;
    }

    SocialProfile profile;
    profile.id = data.next_profile++;
    profile.handle = std::move(handle);
    profile.display_name = desc.display_name;
    profile.bio = desc.bio;
    profile.avatar_key = desc.avatar_key;
    profile.verified = desc.verified;
    profile.followers = clamp_count(desc.followers);
    profile.following = clamp_count(desc.following);
    profile.contact_id = desc.contact_id;
    profile.contact_hash = desc.contact_hash;
    profile.persist = desc.persist;
    const uint32_t id = profile.id;
    data.handle_index.emplace(handle_key, id);
    if (profile.contact_id != 0u)
        data.contact_id_index.emplace(profile.contact_id, id);
    if (profile.contact_hash != 0u)
        data.contact_hash_index.emplace(profile.contact_hash, id);
    data.profile_order.push_back(id);
    data.profiles.emplace(id, std::move(profile));
    push_event(data.events, SocialEvent{SocialEventKind::profile_added, id, 0u});
    set_status(status, SocialStatus::ok);
    return id;
}

uint32_t add_post_locked(SocialFeed::Impl& data, const SocialPostDesc& desc, SocialStatus* status)
{
    if (data.closed) {
        set_status(status, SocialStatus::closed);
        return 0u;
    }
    const auto profile = data.profiles.find(desc.profile_id);
    if (profile == data.profiles.end()) {
        set_status(status, SocialStatus::missing);
        return 0u;
    }
    if ((desc.image_key == 0u && desc.caption.empty()) ||
        !text_ok(desc.caption, social_max_caption, true) ||
        !text_ok(desc.location, social_max_location, true) ||
        !text_ok(desc.timestamp_label, social_max_timestamp, true) ||
        !text_ok(desc.on_interact, social_max_interact, true) || !key_ok(desc.key)) {
        set_status(status, SocialStatus::invalid);
        return 0u;
    }
    if (desc.has_uv) {
        bool clear = false;
        if (!uv_ok(desc.uv_u, desc.uv_v, desc.uv_w, desc.uv_h, clear)) {
            set_status(status, SocialStatus::invalid);
            return 0u;
        }
    }
    std::string index;
    if (!desc.key.empty()) {
        index = post_index_key(profile->second.handle, desc.key);
        if (data.post_keys.find(index) != data.post_keys.end()) {
            set_status(status, SocialStatus::duplicate);
            return 0u;
        }
    }
    if (data.posts.size() >= social_max_posts || data.next_post == 0u) {
        set_status(status, SocialStatus::full);
        return 0u;
    }

    SocialPost post;
    post.id = data.next_post++;
    post.profile_id = desc.profile_id;
    post.image_key = desc.image_key;
    post.caption = desc.caption;
    post.location = desc.location;
    post.timestamp_label = desc.timestamp_label;
    post.likes = clamp_count(desc.likes);
    post.liked_by_player = desc.liked_by_player;
    post.allow_comments = desc.allow_comments;
    post.persist = desc.persist;
    post.key = desc.key;
    post.on_interact = desc.on_interact;
    if (desc.has_uv) {
        bool clear = false;
        (void)uv_ok(desc.uv_u, desc.uv_v, desc.uv_w, desc.uv_h, clear);
        post.has_uv = !clear;
        post.uv_u = clear ? 0.f : desc.uv_u;
        post.uv_v = clear ? 0.f : desc.uv_v;
        post.uv_w = clear ? 0.f : desc.uv_w;
        post.uv_h = clear ? 0.f : desc.uv_h;
    }
    const std::string handle_lower = lower_ascii(profile->second.handle);
    const uint32_t id = post.id;
    if (!index.empty())
        data.post_keys.emplace(index, id);
    data.post_order.push_back(id);
    data.posts.emplace(id, std::move(post));
    push_event(data.events, SocialEvent{SocialEventKind::post_added, id, desc.profile_id});
    consume_saved(data, data.posts.at(id), handle_lower);
    set_status(status, SocialStatus::ok);
    return id;
}

uint32_t add_comment_locked(SocialFeed::Impl& data, const SocialCommentDesc& desc,
                            SocialStatus* status)
{
    if (data.closed) {
        set_status(status, SocialStatus::closed);
        return 0u;
    }
    const auto post = data.posts.find(desc.post_id);
    if (post == data.posts.end()) {
        set_status(status, SocialStatus::missing);
        return 0u;
    }
    if (!post->second.allow_comments) {
        set_status(status, SocialStatus::comments_closed);
        return 0u;
    }
    if (!text_ok(desc.body, social_max_comment, false) ||
        !text_ok(desc.timestamp_label, social_max_timestamp, true)) {
        set_status(status, SocialStatus::invalid);
        return 0u;
    }

    std::string handle;
    uint32_t author_profile = 0u;
    if (desc.author_profile_id != 0u) {
        const auto author = data.profiles.find(desc.author_profile_id);
        if (author == data.profiles.end()) {
            set_status(status, SocialStatus::missing);
            return 0u;
        }
        if (desc.author_handle.empty()) {
            handle = author->second.handle;
        } else if (!normalize_handle(desc.author_handle, handle) ||
                   lower_ascii(handle) != lower_ascii(author->second.handle)) {
            set_status(status, SocialStatus::invalid);
            return 0u;
        }
        author_profile = desc.author_profile_id;
    } else if (!desc.author_handle.empty()) {
        if (!normalize_handle(desc.author_handle, handle)) {
            set_status(status, SocialStatus::invalid);
            return 0u;
        }
    } else if (desc.is_player) {
        handle = "player";
    } else {
        set_status(status, SocialStatus::invalid);
        return 0u;
    }

    if (data.comments.size() >= social_max_comments || data.next_comment == 0u) {
        set_status(status, SocialStatus::full);
        return 0u;
    }
    const auto existing = data.comments_by_post.find(desc.post_id);
    if (existing != data.comments_by_post.end() &&
        existing->second.size() >= social_max_comments_per_post) {
        set_status(status, SocialStatus::full);
        return 0u;
    }

    SocialComment comment;
    comment.post_id = desc.post_id;
    comment.author_profile_id = author_profile;
    comment.author_handle = std::move(handle);
    comment.is_player = desc.is_player;
    comment.body = desc.body;
    comment.timestamp_label = desc.timestamp_label;
    comment.persist = desc.persist;
    const uint32_t id = data.next_comment;
    if (!append_comment_record(data, std::move(comment), true)) {
        set_status(status, SocialStatus::full);
        return 0u;
    }
    set_status(status, SocialStatus::ok);
    return id;
}

int32_t set_like_locked(SocialFeed::Impl& data, SocialRecordKind kind, uint32_t id, bool liked,
                        SocialStatus* status)
{
    if (data.closed) {
        set_status(status, SocialStatus::closed);
        return -1;
    }
    uint32_t* count = nullptr;
    bool* flag = nullptr;
    SocialEventKind event_kind = SocialEventKind::none;
    if (kind == SocialRecordKind::post) {
        const auto post = data.posts.find(id);
        if (post == data.posts.end()) {
            set_status(status, SocialStatus::missing);
            return -1;
        }
        count = &post->second.likes;
        flag = &post->second.liked_by_player;
        event_kind = SocialEventKind::post_liked;
    } else if (kind == SocialRecordKind::comment) {
        const auto comment = data.comments.find(id);
        if (comment == data.comments.end()) {
            set_status(status, SocialStatus::missing);
            return -1;
        }
        count = &comment->second.likes;
        flag = &comment->second.liked_by_player;
        event_kind = SocialEventKind::comment_liked;
    } else {
        set_status(status, SocialStatus::invalid);
        return -1;
    }

    if (*flag == liked) {
        set_status(status, SocialStatus::ok);
        return static_cast<int32_t>(*count);
    }
    if (liked) {
        if (*count < social_max_count)
            ++(*count);
    } else if (*count > 0u) {
        --(*count);
    }
    *flag = liked;
    push_event(data.events, SocialEvent{event_kind, id, *count});
    set_status(status, SocialStatus::ok);
    return static_cast<int32_t>(*count);
}

bool remove_locked(SocialFeed::Impl& data, SocialRecordKind kind, uint32_t id, SocialStatus* status)
{
    if (data.closed) {
        set_status(status, SocialStatus::closed);
        return false;
    }
    if (kind == SocialRecordKind::profile) {
        const auto profile = data.profiles.find(id);
        if (profile == data.profiles.end()) {
            set_status(status, SocialStatus::missing);
            return false;
        }
        std::vector<uint32_t> doomed;
        for (const uint32_t post_id : data.post_order) {
            const auto post = data.posts.find(post_id);
            if (post != data.posts.end() && post->second.profile_id == id)
                doomed.push_back(post_id);
        }
        for (const uint32_t post_id : doomed)
            erase_post_record(data, post_id, true);
        data.handle_index.erase(lower_ascii(profile->second.handle));
        if (profile->second.contact_id != 0u)
            data.contact_id_index.erase(profile->second.contact_id);
        if (profile->second.contact_hash != 0u)
            data.contact_hash_index.erase(profile->second.contact_hash);
        data.profile_order.erase(
            std::remove(data.profile_order.begin(), data.profile_order.end(), id),
            data.profile_order.end());
        data.profiles.erase(profile);
        push_event(data.events, SocialEvent{SocialEventKind::profile_removed, id, 0u});
        set_status(status, SocialStatus::ok);
        return true;
    }
    if (kind == SocialRecordKind::post) {
        if (data.posts.find(id) == data.posts.end()) {
            set_status(status, SocialStatus::missing);
            return false;
        }
        erase_post_record(data, id, true);
        set_status(status, SocialStatus::ok);
        return true;
    }
    if (kind == SocialRecordKind::comment) {
        const auto comment = data.comments.find(id);
        if (comment == data.comments.end()) {
            set_status(status, SocialStatus::missing);
            return false;
        }
        const uint32_t post_id = comment->second.post_id;
        data.comments.erase(comment);
        auto list = data.comments_by_post.find(post_id);
        if (list != data.comments_by_post.end()) {
            list->second.erase(std::remove(list->second.begin(), list->second.end(), id),
                               list->second.end());
            if (list->second.empty())
                data.comments_by_post.erase(list);
        }
        set_status(status, SocialStatus::ok);
        return true;
    }
    set_status(status, SocialStatus::invalid);
    return false;
}

void note_publish(SocialFeed::Impl& data, SocialPublishHook hook, void* user, uint32_t post_id,
                  uint64_t image_key) noexcept
{
    PublishCall call{hook, user, post_id, image_key};
    const FaultReport report = invoke_guarded(&publish_thunk, &call);
    if (!report.faulted)
        return;
    std::lock_guard<std::mutex> lock(data.mutex);
    data.push_disabled.store(true, std::memory_order_release);
}

vise_status_t map_refusal(SocialStatus status) noexcept
{
    if (status == SocialStatus::invalid)
        return VISE_ERR_INVALID_ARG;
    if (status == SocialStatus::closed || status == SocialStatus::comments_closed)
        return VISE_ERR_UNAVAILABLE;
    return VISE_OK;
}

SocialFeed* feed_from(void* user) noexcept
{
    return static_cast<SocialFeed*>(user);
}

} // namespace

bool social_prologue_lock_rva(const uint8_t* bytes, std::size_t length, uint32_t site_rva,
                              uint32_t& out_target) noexcept
{
    if (bytes == nullptr || length < 22u)
        return false;
    if (bytes[15] != 0x48u || bytes[16] != 0x8Du || bytes[17] != 0x3Du)
        return false;
    uint32_t displacement = 0u;
    std::memcpy(&displacement, bytes + 18, sizeof(displacement));
    out_target = (site_rva + 22u) + displacement;
    return true;
}

SocialFeed::SocialFeed() : impl_(std::make_shared<Impl>()) {}

SocialFeed::~SocialFeed()
{
    detach_bridge();
    shutdown();
    impl_.reset();
}

SocialFeed::Impl& SocialFeed::data()
{
    return *impl_;
}

const SocialFeed::Impl& SocialFeed::data() const
{
    return *impl_;
}

void SocialFeed::set_persist_io(SocialPersistIo io) noexcept
{
    std::lock_guard<std::mutex> lock(data().mutex);
    data().io = io;
}

void SocialFeed::reload_persist() noexcept
{
    try {
        auto& state = data();
        SocialPersistIo io{};
        {
            std::lock_guard<std::mutex> lock(state.mutex);
            io = state.io;
        }
        std::string raw;
        bool present = false;
        bool loaded = false;
        if (io.load != nullptr) {
            loaded = io.load(io.user, raw);
            present = loaded && !raw.empty();
        } else {
            std::lock_guard<std::mutex> lock(state.mutex);
            loaded = load_raw_persist(state, raw, present);
        }
        std::vector<SavedLike> likes;
        std::vector<SavedComment> comments;
        const bool decoded = present && decode_persist(raw, likes, comments);
        std::lock_guard<std::mutex> lock(state.mutex);
        state.persist_loaded = true;
        if (decoded) {
            state.saved_likes.swap(likes);
            state.saved_comments.swap(comments);
            state.persist_dirty = true;
            apply_saved_to_existing(state);
        } else if (loaded && !present) {
            state.saved_likes.clear();
            state.saved_comments.clear();
        }
    } catch (...) {
    }
}

void SocialFeed::attach_bridge() noexcept
{
    std::lock_guard<std::mutex> lock(g_bridge_mu);
    g_bridge = impl_;
}

void SocialFeed::detach_bridge() noexcept
{
    std::lock_guard<std::mutex> lock(g_bridge_mu);
    const std::shared_ptr<Impl> current = g_bridge.lock();
    if (current && current == impl_)
        g_bridge.reset();
}

SocialCatalogProbe SocialFeed::probe_catalog(SocialByteReader read, void* user) noexcept
{
    SocialCatalogProbe result{};
    if (read == nullptr) {
        try {
            std::lock_guard<std::mutex> lock(data().mutex);
            data().catalog_matched = false;
            data().feed_writer = false;
        } catch (...) {
        }
        return result;
    }

    ProbeJob job{read, user, false, 0u};
    const FaultReport report = invoke_guarded(&probe_thunk, &job);
    result.read_faulted = report.faulted;
    result.feed_writer = false;
    if (!report.faulted && job.matched && job.lock_rva == social_ui_lock_rva) {
        result.catalog_matched = true;
        result.ui_lock_rva = job.lock_rva;
    }
    try {
        std::lock_guard<std::mutex> lock(data().mutex);
        data().catalog_matched = result.catalog_matched;
        data().feed_writer = false;
    } catch (...) {
    }
    return result;
}

SocialCatalogProbe SocialFeed::bind_game_image(uintptr_t image_base, uint32_t image_size) noexcept
{
    struct ImageView {
        uintptr_t base = 0;
        uint32_t size = 0;
    };
    ImageView image{image_base, image_size};
    auto read = [](void* user, uint32_t rva, uint8_t* out, uint32_t length) noexcept -> bool {
        auto* view = static_cast<ImageView*>(user);
        if (view == nullptr || out == nullptr || length == 0u || view->base == 0u)
            return false;
        if (rva > view->size || length > view->size - rva)
            return false;
        const auto* src = reinterpret_cast<const uint8_t*>(view->base + static_cast<uintptr_t>(rva));
        std::memcpy(out, src, length);
        return true;
    };
    return probe_catalog(read, &image);
}

void SocialFeed::set_publish_hook(SocialPublishHook hook, void* user) noexcept
{
    std::lock_guard<std::mutex> lock(data().mutex);
    data().publish = hook;
    data().publish_user = user;
}

uint32_t SocialFeed::register_profile(const SocialProfileDesc& desc, SocialStatus* status)
{
    std::lock_guard<std::mutex> lock(data().mutex);
    return register_profile_locked(data(), desc, status);
}

uint32_t SocialFeed::add_post(const SocialPostDesc& desc, SocialStatus* status)
{
    bool need_lazy_load = false;
    if (!desc.key.empty()) {
        std::lock_guard<std::mutex> lock(data().mutex);
        need_lazy_load = !data().closed && !data().persist_loaded && data().io.load == nullptr;
    }
    if (need_lazy_load)
        reload_persist();

    SocialPublishHook hook = nullptr;
    void* hook_user = nullptr;
    uint64_t image_key = 0u;
    uint32_t id = 0u;
    bool was_disabled = false;
    {
        auto& state = data();
        std::lock_guard<std::mutex> lock(state.mutex);
        was_disabled = state.push_disabled.load(std::memory_order_acquire);
        id = add_post_locked(state, desc, status);
        if (id == 0u)
            return 0u;
        image_key = state.posts.at(id).image_key;
        if (!was_disabled) {
            hook = state.publish;
            hook_user = state.publish_user;
        }
    }
    if (hook != nullptr)
        note_publish(data(), hook, hook_user, id, image_key);
    try {
        std::lock_guard<std::mutex> lock(data().mutex);
        flush_persist(data());
    } catch (...) {
    }
    return id;
}

uint32_t SocialFeed::add_comment(const SocialCommentDesc& desc, SocialStatus* status)
{
    uint32_t id = 0u;
    {
        std::lock_guard<std::mutex> lock(data().mutex);
        id = add_comment_locked(data(), desc, status);
    }
    if (id != 0u) {
        try {
            std::lock_guard<std::mutex> lock(data().mutex);
            flush_persist(data());
        } catch (...) {
        }
    }
    return id;
}

int32_t SocialFeed::set_like(SocialRecordKind kind, uint32_t id, bool liked, SocialStatus* status)
{
    int32_t count = -1;
    {
        std::lock_guard<std::mutex> lock(data().mutex);
        count = set_like_locked(data(), kind, id, liked, status);
    }
    if (count >= 0) {
        try {
            std::lock_guard<std::mutex> lock(data().mutex);
            flush_persist(data());
        } catch (...) {
        }
    }
    return count;
}

bool SocialFeed::set_image(uint32_t post_id, uint64_t image_key, float u, float v, float w, float h,
                           SocialStatus* status)
{
    std::lock_guard<std::mutex> lock(data().mutex);
    auto& state = data();
    if (state.closed) {
        set_status(status, SocialStatus::closed);
        return false;
    }
    const auto post = state.posts.find(post_id);
    if (post == state.posts.end()) {
        set_status(status, SocialStatus::missing);
        return false;
    }
    bool clear = false;
    if (!uv_ok(u, v, w, h, clear)) {
        set_status(status, SocialStatus::invalid);
        return false;
    }
    post->second.image_key = image_key;
    post->second.has_uv = !clear;
    post->second.uv_u = clear ? 0.f : u;
    post->second.uv_v = clear ? 0.f : v;
    post->second.uv_w = clear ? 0.f : w;
    post->second.uv_h = clear ? 0.f : h;
    set_status(status, SocialStatus::ok);
    return true;
}

bool SocialFeed::set_interact(uint32_t post_id, std::string_view metadata, SocialStatus* status)
{
    std::lock_guard<std::mutex> lock(data().mutex);
    auto& state = data();
    if (state.closed) {
        set_status(status, SocialStatus::closed);
        return false;
    }
    const auto post = state.posts.find(post_id);
    if (post == state.posts.end()) {
        set_status(status, SocialStatus::missing);
        return false;
    }
    if (!text_ok(metadata, social_max_interact, true)) {
        set_status(status, SocialStatus::invalid);
        return false;
    }
    post->second.on_interact.assign(metadata);
    set_status(status, SocialStatus::ok);
    return true;
}

bool SocialFeed::interact(uint32_t post_id, SocialStatus* status)
{
    std::lock_guard<std::mutex> lock(data().mutex);
    auto& state = data();
    if (state.closed) {
        set_status(status, SocialStatus::closed);
        return false;
    }
    if (state.posts.find(post_id) == state.posts.end()) {
        set_status(status, SocialStatus::missing);
        return false;
    }
    push_event(state.events, SocialEvent{SocialEventKind::interacted, post_id, 0u});
    set_status(status, SocialStatus::ok);
    return true;
}

bool SocialFeed::remove(SocialRecordKind kind, uint32_t id, SocialStatus* status)
{
    bool removed = false;
    {
        std::lock_guard<std::mutex> lock(data().mutex);
        removed = remove_locked(data(), kind, id, status);
    }
    if (removed) {
        try {
            std::lock_guard<std::mutex> lock(data().mutex);
            flush_persist(data());
        } catch (...) {
        }
    }
    return removed;
}

bool SocialFeed::poll(SocialEvent& out) noexcept
{
    try {
        std::lock_guard<std::mutex> lock(data().mutex);
        if (data().events.empty()) {
            out = {};
            return false;
        }
        out = data().events.front();
        data().events.pop_front();
        return true;
    } catch (...) {
        out = {};
        return false;
    }
}

void SocialFeed::clear() noexcept
{
    try {
        auto& state = data();
        std::lock_guard<std::mutex> lock(state.mutex);
        if (state.closed)
            return;
        wipe_records(state);
        state.events.clear();
        push_event(state.events, SocialEvent{SocialEventKind::cleared, 0u, 0u});
        flush_persist(state);
    } catch (...) {
    }
}

void SocialFeed::shutdown() noexcept
{
    try {
        auto& state = data();
        PersistBlob blob;
        SocialPersistIo io{};
        bool store = false;
        uint64_t generation = 0u;
        bool known = false;
        {
            std::lock_guard<std::mutex> lock(state.mutex);
            if (state.closed)
                return;
            blob = encode_persist(state);
            io = state.io;
            store = blob.any || state.persist_dirty;
            generation = state.persist_generation;
            known = state.persist_known;
            if (!blob.too_large && store && io.store == nullptr && !known) {
                std::string ignored;
                bool present = false;
                if (load_raw_persist(state, ignored, present)) {
                    generation = state.persist_generation;
                    known = state.persist_known;
                }
            }
            wipe_records(state);
            state.events.clear();
            state.closed = true;
            state.publish = nullptr;
            state.publish_user = nullptr;
        }
        if (blob.too_large || !store)
            return;
        if (io.store != nullptr) {
            (void)io.store(io.user, blob.bytes.data(), blob.bytes.size());
            return;
        }
        if (!known || blob.bytes.size() > save_blob_max_bytes)
            return;
        (void)save_blob_set(social_persist_blob_name, generation, blob.bytes.data(), blob.bytes.size());
    } catch (...) {
    }
}

bool SocialFeed::find_profile(uint32_t id, SocialProfile& out) const
{
    std::lock_guard<std::mutex> lock(data().mutex);
    const auto profile = data().profiles.find(id);
    if (profile == data().profiles.end())
        return false;
    out = profile->second;
    return true;
}

bool SocialFeed::find_profile_by_handle(std::string_view handle, SocialProfile& out) const
{
    std::string stored;
    if (!normalize_handle(handle, stored))
        return false;
    std::lock_guard<std::mutex> lock(data().mutex);
    const auto id = data().handle_index.find(lower_ascii(stored));
    if (id == data().handle_index.end())
        return false;
    const auto profile = data().profiles.find(id->second);
    if (profile == data().profiles.end())
        return false;
    out = profile->second;
    return true;
}

bool SocialFeed::find_profile_by_contact(uint32_t contact_id, uint32_t contact_hash,
                                         SocialProfile& out) const
{
    std::lock_guard<std::mutex> lock(data().mutex);
    const SocialProfile* by_id = nullptr;
    const SocialProfile* by_hash = nullptr;
    if (contact_id != 0u) {
        const auto id = data().contact_id_index.find(contact_id);
        if (id != data().contact_id_index.end()) {
            const auto profile = data().profiles.find(id->second);
            if (profile != data().profiles.end())
                by_id = &profile->second;
        }
    }
    if (contact_hash != 0u) {
        const auto id = data().contact_hash_index.find(contact_hash);
        if (id != data().contact_hash_index.end()) {
            const auto profile = data().profiles.find(id->second);
            if (profile != data().profiles.end())
                by_hash = &profile->second;
        }
    }
    if (contact_id != 0u && contact_hash != 0u) {
        if (by_id == nullptr || by_hash == nullptr || by_id->id != by_hash->id)
            return false;
        out = *by_id;
        return true;
    }
    if (by_id != nullptr) {
        out = *by_id;
        return true;
    }
    if (by_hash != nullptr) {
        out = *by_hash;
        return true;
    }
    return false;
}

bool SocialFeed::find_post(uint32_t id, SocialPost& out) const
{
    std::lock_guard<std::mutex> lock(data().mutex);
    const auto post = data().posts.find(id);
    if (post == data().posts.end())
        return false;
    out = post->second;
    return true;
}

void SocialFeed::copy_posts(std::vector<SocialPost>& out) const
{
    std::lock_guard<std::mutex> lock(data().mutex);
    out.clear();
    out.reserve(data().post_order.size());
    for (auto id = data().post_order.rbegin(); id != data().post_order.rend(); ++id) {
        const auto post = data().posts.find(*id);
        if (post != data().posts.end())
            out.push_back(post->second);
    }
}

void SocialFeed::copy_comments(uint32_t post_id, std::vector<SocialComment>& out) const
{
    std::lock_guard<std::mutex> lock(data().mutex);
    out.clear();
    const auto list = data().comments_by_post.find(post_id);
    if (list == data().comments_by_post.end())
        return;
    out.reserve(list->second.size());
    for (const uint32_t id : list->second) {
        const auto comment = data().comments.find(id);
        if (comment != data().comments.end())
            out.push_back(comment->second);
    }
}

uint32_t SocialFeed::profile_count() const noexcept
{
    try {
        std::lock_guard<std::mutex> lock(data().mutex);
        return static_cast<uint32_t>(data().profiles.size());
    } catch (...) {
        return 0u;
    }
}

uint32_t SocialFeed::post_count() const noexcept
{
    try {
        std::lock_guard<std::mutex> lock(data().mutex);
        return static_cast<uint32_t>(data().posts.size());
    } catch (...) {
        return 0u;
    }
}

uint32_t SocialFeed::comment_count() const noexcept
{
    try {
        std::lock_guard<std::mutex> lock(data().mutex);
        return static_cast<uint32_t>(data().comments.size());
    } catch (...) {
        return 0u;
    }
}

uint32_t SocialFeed::event_count() const noexcept
{
    try {
        std::lock_guard<std::mutex> lock(data().mutex);
        return static_cast<uint32_t>(data().events.size());
    } catch (...) {
        return 0u;
    }
}

bool SocialFeed::closed() const noexcept
{
    try {
        std::lock_guard<std::mutex> lock(data().mutex);
        return data().closed;
    } catch (...) {
        return true;
    }
}

bool SocialFeed::catalog_matched() const noexcept
{
    try {
        std::lock_guard<std::mutex> lock(data().mutex);
        return data().catalog_matched;
    } catch (...) {
        return false;
    }
}

bool SocialFeed::push_disabled() const noexcept
{
    try {
        return data().push_disabled.load(std::memory_order_acquire);
    } catch (...) {
        return true;
    }
}

std::string SocialFeed::export_json() const
{
    std::lock_guard<std::mutex> lock(data().mutex);
    return export_unlocked(data());
}

std::string social_bridge_json()
{
    std::shared_ptr<SocialFeed::Impl> impl;
    {
        std::lock_guard<std::mutex> lock(g_bridge_mu);
        impl = g_bridge.lock();
    }
    if (!impl)
        return empty_bridge_json();
    try {
        std::lock_guard<std::mutex> lock(impl->mutex);
        return export_unlocked(*impl);
    } catch (...) {
        return "{\"ok\":false}";
    }
}

vise_status_t social_register_profile_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* feed = feed_from(user);
    if (feed == nullptr)
        return VISE_ERR_INTERNAL;
    if (ctx.arg_count != 9u)
        return VISE_ERR_INVALID_ARG;

    char handle[social_max_handle + 2u]{};
    char display[social_max_display + 1u]{};
    char bio[social_max_bio + 1u]{};
    const CopyResult handle_copy =
        copy_native_string(static_cast<const char*>(ctx.arg_ptr(0)), handle, sizeof(handle));
    const CopyResult display_copy =
        copy_native_string(static_cast<const char*>(ctx.arg_ptr(1)), display, sizeof(display));
    const CopyResult bio_copy =
        copy_native_string(static_cast<const char*>(ctx.arg_ptr(2)), bio, sizeof(bio));
    if (handle_copy == CopyResult::fault || display_copy == CopyResult::fault ||
        bio_copy == CopyResult::fault) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INTERNAL;
    }
    if (handle_copy == CopyResult::too_long || display_copy == CopyResult::too_long ||
        bio_copy == CopyResult::too_long) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INVALID_ARG;
    }

    SocialProfileDesc desc;
    desc.handle = handle;
    desc.display_name = display;
    desc.bio = bio;
    desc.avatar_key = ctx.arg_u64(3);
    desc.followers = clamp_u64_count(ctx.arg_u64(4));
    desc.following = clamp_u64_count(ctx.arg_u64(5));
    if (!as_u32(ctx.arg_u64(6), desc.contact_id) || !as_u32(ctx.arg_u64(7), desc.contact_hash)) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INVALID_ARG;
    }
    uint32_t flags = 0u;
    if (!as_u32(ctx.arg_u64(8), flags)) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INVALID_ARG;
    }
    desc.verified = (flags & 1u) != 0u;
    desc.persist = (flags & 2u) != 0u;

    try {
        SocialStatus status = SocialStatus::ok;
        const uint32_t id = feed->register_profile(desc, &status);
        ctx.set_return_u64(id);
        return id == 0u ? map_refusal(status) : VISE_OK;
    } catch (const std::bad_alloc&) {
        ctx.set_return_u64(0u);
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INTERNAL;
    }
}

vise_status_t social_add_post_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* feed = feed_from(user);
    if (feed == nullptr)
        return VISE_ERR_INTERNAL;
    if (ctx.arg_count != 8u)
        return VISE_ERR_INVALID_ARG;

    char caption[social_max_caption + 1u]{};
    char location[social_max_location + 1u]{};
    char stamp[social_max_timestamp + 1u]{};
    char key[social_max_key + 1u]{};
    const CopyResult caption_copy =
        copy_native_string(static_cast<const char*>(ctx.arg_ptr(2)), caption, sizeof(caption));
    const CopyResult location_copy =
        copy_native_string(static_cast<const char*>(ctx.arg_ptr(3)), location, sizeof(location));
    const CopyResult stamp_copy =
        copy_native_string(static_cast<const char*>(ctx.arg_ptr(4)), stamp, sizeof(stamp));
    const CopyResult key_copy =
        copy_native_string(static_cast<const char*>(ctx.arg_ptr(7)), key, sizeof(key));
    if (caption_copy == CopyResult::fault || location_copy == CopyResult::fault ||
        stamp_copy == CopyResult::fault || key_copy == CopyResult::fault) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INTERNAL;
    }
    if (caption_copy == CopyResult::too_long || location_copy == CopyResult::too_long ||
        stamp_copy == CopyResult::too_long || key_copy == CopyResult::too_long) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INVALID_ARG;
    }

    SocialPostDesc desc;
    if (!as_u32(ctx.arg_u64(0), desc.profile_id)) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INVALID_ARG;
    }
    desc.image_key = ctx.arg_u64(1);
    desc.caption = caption;
    desc.location = location;
    desc.timestamp_label = stamp;
    desc.likes = clamp_u64_count(ctx.arg_u64(5));
    uint32_t flags = 0u;
    if (!as_u32(ctx.arg_u64(6), flags)) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INVALID_ARG;
    }
    desc.liked_by_player = (flags & 1u) != 0u;
    desc.allow_comments = (flags & 2u) == 0u;
    desc.persist = (flags & 4u) != 0u;
    desc.key = key;

    try {
        const bool disabled_before = feed->push_disabled();
        SocialStatus status = SocialStatus::ok;
        const uint32_t id = feed->add_post(desc, &status);
        ctx.set_return_u64(id);
        if (id == 0u)
            return map_refusal(status);
        if (!disabled_before && feed->push_disabled())
            return VISE_ERR_INTERNAL;
        return VISE_OK;
    } catch (const std::bad_alloc&) {
        ctx.set_return_u64(0u);
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INTERNAL;
    }
}

vise_status_t social_add_comment_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* feed = feed_from(user);
    if (feed == nullptr)
        return VISE_ERR_INTERNAL;
    if (ctx.arg_count != 6u)
        return VISE_ERR_INVALID_ARG;

    char handle[social_max_handle + 2u]{};
    char body[social_max_comment + 1u]{};
    char stamp[social_max_timestamp + 1u]{};
    const CopyResult handle_copy =
        copy_native_string(static_cast<const char*>(ctx.arg_ptr(2)), handle, sizeof(handle));
    const CopyResult body_copy =
        copy_native_string(static_cast<const char*>(ctx.arg_ptr(3)), body, sizeof(body));
    const CopyResult stamp_copy =
        copy_native_string(static_cast<const char*>(ctx.arg_ptr(4)), stamp, sizeof(stamp));
    if (handle_copy == CopyResult::fault || body_copy == CopyResult::fault ||
        stamp_copy == CopyResult::fault) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INTERNAL;
    }
    if (handle_copy == CopyResult::too_long || body_copy == CopyResult::too_long ||
        stamp_copy == CopyResult::too_long) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INVALID_ARG;
    }

    SocialCommentDesc desc;
    if (!as_u32(ctx.arg_u64(0), desc.post_id) || !as_u32(ctx.arg_u64(1), desc.author_profile_id)) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INVALID_ARG;
    }
    desc.author_handle = handle;
    desc.body = body;
    desc.timestamp_label = stamp;
    uint32_t flags = 0u;
    if (!as_u32(ctx.arg_u64(5), flags)) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INVALID_ARG;
    }
    desc.is_player = (flags & 2u) != 0u;
    desc.persist = (flags & 4u) != 0u;

    try {
        SocialStatus status = SocialStatus::ok;
        const uint32_t id = feed->add_comment(desc, &status);
        ctx.set_return_u64(id);
        return id == 0u ? map_refusal(status) : VISE_OK;
    } catch (const std::bad_alloc&) {
        ctx.set_return_u64(0u);
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INTERNAL;
    }
}

vise_status_t social_set_like_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* feed = feed_from(user);
    if (feed == nullptr)
        return VISE_ERR_INTERNAL;
    if (ctx.arg_count != 3u)
        return VISE_ERR_INVALID_ARG;
    uint32_t kind = 0u;
    uint32_t id = 0u;
    if (!as_u32(ctx.arg_u64(0), kind) || !as_u32(ctx.arg_u64(1), id) || kind < 1u || kind > 3u) {
        ctx.set_return_i32(-1);
        return VISE_ERR_INVALID_ARG;
    }
    try {
        SocialStatus status = SocialStatus::ok;
        const int32_t count = feed->set_like(static_cast<SocialRecordKind>(kind), id,
                                             ctx.arg_u64(2) != 0u, &status);
        ctx.set_return_i32(count);
        return map_refusal(status);
    } catch (const std::bad_alloc&) {
        ctx.set_return_i32(-1);
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        ctx.set_return_i32(-1);
        return VISE_ERR_INTERNAL;
    }
}

vise_status_t social_poll_event_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* feed = feed_from(user);
    if (feed == nullptr)
        return VISE_ERR_INTERNAL;
    if (ctx.arg_count != 0u)
        return VISE_ERR_INVALID_ARG;
    SocialEvent event{};
    if (!feed->poll(event))
        event = {};
    ctx.set_return_u64(static_cast<uint64_t>(event.kind), 0u);
    ctx.set_return_u64(event.primary_id, 1u);
    ctx.set_return_u64(event.secondary_id, 2u);
    return VISE_OK;
}

vise_status_t social_clear_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* feed = feed_from(user);
    if (feed == nullptr)
        return VISE_ERR_INTERNAL;
    if (ctx.arg_count != 0u)
        return VISE_ERR_INVALID_ARG;
    const bool was_closed = feed->closed();
    feed->clear();
    ctx.set_return_u64(was_closed || feed->closed() ? 0u : 1u);
    return was_closed ? VISE_ERR_UNAVAILABLE : VISE_OK;
}

vise_status_t social_snapshot_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* feed = feed_from(user);
    if (feed == nullptr)
        return VISE_ERR_INTERNAL;
    if (ctx.arg_count != 2u)
        return VISE_ERR_INVALID_ARG;
    const int32_t capacity = ctx.arg_i32(1);
    if (capacity < 0) {
        ctx.set_return_i32(-1);
        return VISE_ERR_INVALID_ARG;
    }
    try {
        const std::string json = feed->export_json();
        if (json.size() >= static_cast<std::size_t>(std::numeric_limits<int32_t>::max())) {
            ctx.set_return_i32(-1);
            return VISE_ERR_INTERNAL;
        }
        const auto need = static_cast<int32_t>(json.size() + 1u);
        auto* out = static_cast<char*>(ctx.arg_ptr(0));
        if (out == nullptr || capacity < need) {
            ctx.set_return_i32(need);
            return VISE_OK;
        }
        std::memcpy(out, json.c_str(), static_cast<std::size_t>(need));
        ctx.set_return_i32(need);
        return VISE_OK;
    } catch (const std::bad_alloc&) {
        ctx.set_return_i32(-1);
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        ctx.set_return_i32(-1);
        return VISE_ERR_INTERNAL;
    }
}

vise_status_t social_remove_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* feed = feed_from(user);
    if (feed == nullptr)
        return VISE_ERR_INTERNAL;
    if (ctx.arg_count != 2u)
        return VISE_ERR_INVALID_ARG;
    uint32_t kind = 0u;
    uint32_t id = 0u;
    if (!as_u32(ctx.arg_u64(0), kind) || !as_u32(ctx.arg_u64(1), id) || kind < 1u || kind > 3u) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INVALID_ARG;
    }
    try {
        SocialStatus status = SocialStatus::ok;
        const bool removed =
            feed->remove(static_cast<SocialRecordKind>(kind), id, &status);
        ctx.set_return_u64(removed ? 1u : 0u);
        return map_refusal(status);
    } catch (const std::bad_alloc&) {
        ctx.set_return_u64(0u);
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INTERNAL;
    }
}

vise_status_t social_set_image_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* feed = feed_from(user);
    if (feed == nullptr)
        return VISE_ERR_INTERNAL;
    if (ctx.arg_count != 6u)
        return VISE_ERR_INVALID_ARG;
    uint32_t post_id = 0u;
    if (!as_u32(ctx.arg_u64(0), post_id)) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INVALID_ARG;
    }
    try {
        SocialStatus status = SocialStatus::ok;
        const bool ok = feed->set_image(post_id, ctx.arg_u64(1), ctx.arg_f32(2), ctx.arg_f32(3),
                                        ctx.arg_f32(4), ctx.arg_f32(5), &status);
        ctx.set_return_u64(ok ? 1u : 0u);
        return map_refusal(status);
    } catch (const std::bad_alloc&) {
        ctx.set_return_u64(0u);
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INTERNAL;
    }
}

vise_status_t social_set_interact_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* feed = feed_from(user);
    if (feed == nullptr)
        return VISE_ERR_INTERNAL;
    if (ctx.arg_count != 2u)
        return VISE_ERR_INVALID_ARG;
    uint32_t post_id = 0u;
    if (!as_u32(ctx.arg_u64(0), post_id)) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INVALID_ARG;
    }
    char metadata[social_max_interact + 1u]{};
    const CopyResult copied =
        copy_native_string(static_cast<const char*>(ctx.arg_ptr(1)), metadata, sizeof(metadata));
    if (copied == CopyResult::fault) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INTERNAL;
    }
    if (copied == CopyResult::too_long) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INVALID_ARG;
    }
    try {
        SocialStatus status = SocialStatus::ok;
        const bool ok = feed->set_interact(post_id, metadata, &status);
        ctx.set_return_u64(ok ? 1u : 0u);
        return map_refusal(status);
    } catch (const std::bad_alloc&) {
        ctx.set_return_u64(0u);
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INTERNAL;
    }
}

vise_status_t register_social_natives(NativeRegistry& registry, SocialFeed& feed) noexcept
{
    const struct Item {
        uint64_t hash;
        NativeHandler handler;
        const char* name;
    } items[] = {
        {social_register_profile_hash, &social_register_profile_native, social_register_profile_name},
        {social_add_post_hash, &social_add_post_native, social_add_post_name},
        {social_add_comment_hash, &social_add_comment_native, social_add_comment_name},
        {social_set_like_hash, &social_set_like_native, social_set_like_name},
        {social_poll_event_hash, &social_poll_event_native, social_poll_event_name},
        {social_clear_hash, &social_clear_native, social_clear_name},
        {social_snapshot_hash, &social_snapshot_native, social_snapshot_name},
        {social_remove_hash, &social_remove_native, social_remove_name},
        {social_set_image_hash, &social_set_image_native, social_set_image_name},
        {social_set_interact_hash, &social_set_interact_native, social_set_interact_name},
    };

    uint64_t added[sizeof(items) / sizeof(items[0])]{};
    std::size_t count = 0u;
    for (const Item& item : items) {
        const vise_status_t status =
            registry.register_native(item.hash, item.handler, &feed, item.name);
        if (status != VISE_OK) {
            for (std::size_t index = 0u; index < count; ++index)
                (void)registry.unregister_native(added[index]);
            return status;
        }
        added[count++] = item.hash;
    }
    return VISE_OK;
}

} // namespace vise::core
