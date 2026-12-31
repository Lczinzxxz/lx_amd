#pragma once

#include <vise.h>

#include <chrono>
#include <cstdint>
#include <filesystem>
#include <memory>
#include <mutex>
#include <string>
#include <string_view>
#include <vector>

namespace vise::compat {

// Thread-safe immediate-mode 2D draw list and corner notification stack shared
// by the ViceHook and ScriptHook-VI compatibility layers.
//
// Script fibers append normalized (0..1) commands during a tick; begin_frame()
// publishes the previous frame's commands to the render snapshot and clears the
// pending buffer. render() replays the published snapshot plus active toasts
// through VISE's ABI 1.4 vise_draw_api_v1 callback.
class CompatOverlayState {
public:
    static constexpr std::size_t max_draw_commands = 8192u;
    static constexpr std::size_t max_notifications = 5u;
    static constexpr std::size_t max_textures = 1024u;
    // Live memory-backed images (createTextureFromPixels). Oldest last-use is dropped.
    static constexpr std::size_t max_memory_textures = 64u;
    static constexpr int max_pixel_edge = 4096;
    static constexpr uint64_t max_pixel_count = 16ull * 1024ull * 1024ull;

    using DrawImageFn = int (VISE_CALL *)(void* ctx, vise_str_view_t utf8_path,
                                          float x, float y, float w, float h,
                                          float r, float g, float b, float a);

    enum class CommandKind : uint8_t {
        rect = 0,
        text = 1,
        image = 2,
        // ViceHook overlay extensions (larp-support branch and Leonida Undead).
        image_additive = 3, // rgba = tint; its low byte is the strength, 128 = as is
        polygon = 4,        // points = x0, y0, x1, y1, ...
        line = 5,           // points = x1, y1, x2, y2; w = width in 0..1 of the viewport height
        mask_begin = 6,     // mask = mask_w x mask_h opacities stretched over the viewport
        mask_end = 7,
        image_part = 8,     // sub-rectangle (src_x, src_y, src_w, src_h) in texture pixels
        image_part_sdf = 9, // signed-distance-field sub-rectangle tinted with rgba and sdf_spread
        gradient = 10,      // linear gradient rect/rounded rect/outline from rgba to rgba_secondary
        clip_begin = 11,    // push axis-aligned clip rect (x, y, w, h)
        clip_end = 12,      // pop innermost clip rect (and any masks opened inside it)
        text_styled = 13,   // styled text rendered using textStyleCreate id (text_style_id)
    };

    static constexpr int32_t max_font = 5;
    static constexpr int max_polygon_points = 64;
    static constexpr int max_mask_dim = 512;

    // Premultiplied BGRA, shared by the producer and the raster worker.
    // The bounds limit additive blending to the potentially lit region.
    struct Pixels {
        std::vector<uint32_t> px;
        int w = 0;
        int h = 0;
        int x0 = 0;
        int y0 = 0;
        int x1 = -1;
        int y1 = -1;
    };

    struct DrawCommand {
        CommandKind kind = CommandKind::rect;
        float x = 0.0f;
        float y = 0.0f;
        float w = 0.0f;
        float h = 0.0f;
        float size_or_opacity = 0.0f;
        uint32_t rgba = 0u;
        int32_t align = VISE_TEXT_ALIGN_LEFT;
        uint32_t texture_id = 0u;
        int32_t font = 0;
        // -1 follows the GIF clock (drawImage / drawImageAdd). >= 0 pins that frame.
        int32_t image_frame = -1;
        float src_x = 0.0f;
        float src_y = 0.0f;
        float src_w = 0.0f;
        float src_h = 0.0f;
        float sdf_spread = 0.0f;
        uint32_t rgba_secondary = 0u;
        float corner_radius = 0.0f;
        float stroke_width = 0.0f;
        int32_t gradient_across = 0;
        int32_t text_style_id = -1;
        float text_scale = 1.0f;
        uint16_t mask_w = 0u;
        uint16_t mask_h = 0u;
        std::string text;
        std::vector<float> points;
        std::vector<uint8_t> mask;

        // Each setTexturePixels publishes a new immutable snapshot. Its identity
        // participates in frame comparison even when the draw calls stay identical.
        std::shared_ptr<const Pixels> pixels;

        bool operator==(const DrawCommand&) const = default;
    };

    struct Notification {
        std::string text;
        std::chrono::steady_clock::time_point expires_at{};
    };

    struct ActiveNotification {
        std::string text;
        std::chrono::milliseconds remaining{};
    };

    struct TextureRecord {
        uint32_t id = 0u;
        void* owner_module = nullptr;
        std::filesystem::path resolved_path;
        std::string resolved_utf8;
        std::shared_ptr<const Pixels> pixels;
        uint64_t last_used = 0u;
    };

    struct Stats {
        std::size_t pending_commands = 0u;
        std::size_t published_commands = 0u;
        std::size_t active_notifications = 0u;
        std::size_t loaded_textures = 0u;
    };

    void begin_frame() noexcept;
    void commit_frame() noexcept;
    void clear_all() noexcept;

    void add_rect(float x, float y, float w, float h, uint32_t rgba) noexcept;
    void add_text(std::string_view utf8, float x, float y, float size_fraction,
                  uint32_t rgba, int32_t align, int32_t font = 0) noexcept;
    // frame < 0 follows the GIF clock. frame >= 0 pins that frame (drawImageFrame).
    bool add_image(uint32_t texture_id, float x, float y, float w, float h,
                   uint32_t rgba, int frame = -1) noexcept;
    bool add_image_additive(uint32_t texture_id, float x, float y, float w, float h,
                            uint32_t tint, int frame = -1) noexcept;
    bool add_image_part(uint32_t texture_id, float sx, float sy, float sw, float sh,
                        float x, float y, float w, float h, uint32_t rgba) noexcept;
    bool add_image_part_sdf(uint32_t texture_id, float sx, float sy, float sw, float sh,
                            float x, float y, float w, float h, uint32_t rgba, float spread) noexcept;
    void add_polygon(const float* xy, int count, uint32_t rgba) noexcept;
    void add_line(float x1, float y1, float x2, float y2, float width, uint32_t rgba) noexcept;
    void add_gradient(float x, float y, float w, float h, uint32_t from, uint32_t to,
                      int across, float radius, float line) noexcept;
    void begin_clip(float x, float y, float w, float h) noexcept;
    void end_clip() noexcept;
    void add_text_styled(std::string_view utf8, float x, float y, float w, float h,
                         int32_t style_id, uint32_t fallback_rgba, float fallback_size,
                         int32_t fallback_align = VISE_TEXT_ALIGN_LEFT) noexcept;
    void begin_mask(const uint8_t* alpha, int w, int h) noexcept;
    void end_mask() noexcept;
    void append_transformed(const std::vector<DrawCommand>& commands,
                            float ox, float oy, float sx, float sy) noexcept;

    // Registers a texture path (if the file exists and is a regular file).
    // Returns 0 on failure, or a 1-based texture id on success.
    uint32_t register_texture(void* owner_module,
                              const std::filesystem::path& base_dir,
                              std::string_view utf8_path) noexcept;
    void unregister_module_textures(void* owner_module) noexcept;
    bool has_texture(uint32_t texture_id) const noexcept;
    // Resolved UTF-8 path of a registered texture, or an empty string.
    std::string texture_path(uint32_t texture_id) const;

    // Premultiplied BGRA (0xAARRGGBB) -> straight RGBA8.
    // Un-premultiplies when 0 < A < 255 and clamps each channel to 255.
    static void bgra_premul_to_rgba8(uint32_t bgra, uint8_t rgba[4]) noexcept;

    // Copies the buffer. Returns a 1-based id, or -1 on reject / allocation failure.
    // Ids come from the same counter as file textures and are never 0.
    int create_texture_from_pixels(const uint32_t* bgra, int width, int height) noexcept;
    // Replaces pixels and dimensions. Fails for unknown ids and file-backed ids.
    bool update_memory_texture(uint32_t texture_id, const uint32_t* bgra, int width, int height) noexcept;
    // Drops a memory texture and its pixel copy. File-backed ids are left registered.
    bool release_texture(uint32_t texture_id) noexcept;
    bool texture_is_memory(uint32_t texture_id) const noexcept;
    // Copies straight RGBA8 out. Returns false when the id is missing or file-backed.
    bool copy_memory_pixels(uint32_t texture_id, std::vector<uint8_t>& rgba,
                            uint32_t& width, uint32_t& height) const noexcept;
    // Size of a memory texture without copying its pixels. False for file ids.
    bool memory_texture_size(uint32_t texture_id, uint32_t& width, uint32_t& height) const noexcept;

    void push_notification(std::string_view utf8, int32_t duration_ms = 4500) noexcept;

    void render(const vise_draw_api_v1* draw,
                DrawImageFn draw_image_cb = nullptr,
                void* draw_image_ctx = nullptr) const noexcept;

    Stats stats() const noexcept;
    std::vector<DrawCommand> snapshot_commands() const;
    // Published images carry either a resolved path or an immutable pixel snapshot.
    std::vector<DrawCommand> snapshot_resolved() const;
    std::vector<ActiveNotification> active_notifications(
        std::chrono::steady_clock::time_point now) const;

private:
    bool push(DrawCommand&& cmd) noexcept;
    void resolve_images_locked(std::vector<DrawCommand>& commands) const;
    static void unpack_rgba(uint32_t rgba, float& r, float& g, float& b, float& a) noexcept;
    static std::shared_ptr<const Pixels> copy_bgra(const uint32_t* bgra, int width, int height);
    void evict_memory_textures_locked();
    void touch_memory_locked(std::vector<TextureRecord>::iterator it) noexcept;

    mutable std::mutex mutex_;
    std::vector<DrawCommand> pending_;
    std::vector<DrawCommand> published_;
    std::vector<Notification> notifications_;
    std::vector<TextureRecord> textures_;
    uint32_t next_texture_id_ = 1u;
    uint64_t memory_use_stamp_ = 0u;
};

// vicehook_dll.cpp keeps runtime() in an anonymous namespace. The pixel exports
// in vh_pixel_textures.cpp call this accessor. The DLL must define it:
//   namespace vise::compat {
//   CompatOverlayState& vicehook_live_overlay() noexcept { return runtime().overlay; }
//   }
// and releaseTexture should also call overlay.release_texture(id) so the copy is freed.
CompatOverlayState& vicehook_live_overlay() noexcept;

} // namespace vise::compat
