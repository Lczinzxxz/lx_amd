#include "compat_overlay.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <system_error>

namespace vise::compat {
namespace {

std::filesystem::path utf8_to_path(std::string_view text)
{
    const auto* begin = reinterpret_cast<const char8_t*>(text.data());
    return std::filesystem::path(std::u8string_view(begin, text.size()));
}

int32_t clamp_align(int32_t align) noexcept
{
    if (align == VISE_TEXT_ALIGN_CENTER)
        return VISE_TEXT_ALIGN_CENTER;
    if (align == VISE_TEXT_ALIGN_RIGHT)
        return VISE_TEXT_ALIGN_RIGHT;
    return VISE_TEXT_ALIGN_LEFT;
}

bool copy_rgba(const CompatOverlayState::Pixels& pixels, std::vector<uint8_t>& rgba) noexcept
{
    try {
        rgba.resize(pixels.px.size() * 4u);
    } catch (...) {
        return false;
    }
    for (std::size_t i = 0; i < pixels.px.size(); ++i)
        CompatOverlayState::bgra_premul_to_rgba8(pixels.px[i], rgba.data() + i * 4u);
    return true;
}

} // namespace

void CompatOverlayState::unpack_rgba(uint32_t rgba, float& r, float& g, float& b, float& a) noexcept
{
    r = static_cast<float>((rgba >> 24u) & 0xFFu) / 255.0f;
    g = static_cast<float>((rgba >> 16u) & 0xFFu) / 255.0f;
    b = static_cast<float>((rgba >> 8u) & 0xFFu) / 255.0f;
    a = static_cast<float>(rgba & 0xFFu) / 255.0f;
}

void CompatOverlayState::begin_frame() noexcept
{
    std::scoped_lock lock(mutex_);
    pending_.clear();
}

void CompatOverlayState::commit_frame() noexcept
{
    std::scoped_lock lock(mutex_);
    published_.swap(pending_);
    pending_.clear();
}

void CompatOverlayState::clear_all() noexcept
{
    std::scoped_lock lock(mutex_);
    pending_.clear();
    published_.clear();
    notifications_.clear();
    textures_.clear();
}

void CompatOverlayState::add_rect(float x, float y, float w, float h, uint32_t rgba) noexcept
{
    if ((rgba & 0xFFu) == 0u)
        return;
    if (!std::isfinite(x) || !std::isfinite(y) || !std::isfinite(w) || !std::isfinite(h))
        return;
    if (w <= 0.0f || h <= 0.0f)
        return;

    std::scoped_lock lock(mutex_);
    if (pending_.size() >= max_draw_commands)
        return;
    try {
        DrawCommand cmd{};
        cmd.kind = CommandKind::rect;
        cmd.x = x;
        cmd.y = y;
        cmd.w = w;
        cmd.h = h;
        cmd.rgba = rgba;
        pending_.push_back(std::move(cmd));
    } catch (...) {
    }
}

void CompatOverlayState::add_text(std::string_view utf8, float x, float y, float size_fraction,
                                  uint32_t rgba, int32_t align, int32_t font) noexcept
{
    if (utf8.empty() || (rgba & 0xFFu) == 0u)
        return;
    if (!std::isfinite(x) || !std::isfinite(y) || !std::isfinite(size_fraction) ||
        size_fraction <= 0.0f) {
        return;
    }

    std::scoped_lock lock(mutex_);
    if (pending_.size() >= max_draw_commands)
        return;
    try {
        DrawCommand cmd{};
        cmd.kind = CommandKind::text;
        cmd.x = x;
        cmd.y = y;
        cmd.size_or_opacity = size_fraction;
        cmd.rgba = rgba;
        cmd.align = clamp_align(align);
        // Built-ins are 0..max_font. createFont ids start at 64 and must survive this clamp.
        cmd.font = (font >= 0 && font <= max_font) || font >= 64 ? font : 0;
        cmd.text.assign(utf8.data(), std::min<std::size_t>(utf8.size(), 1024u));
        pending_.push_back(std::move(cmd));
    } catch (...) {
    }
}

bool CompatOverlayState::add_image(uint32_t texture_id, float x, float y, float w, float h,
                                   uint32_t rgba, int frame) noexcept
{
    if (texture_id == 0u || (rgba & 0xFFu) == 0u)
        return false;
    if (!std::isfinite(x) || !std::isfinite(y) || !std::isfinite(w) || !std::isfinite(h) ||
        w <= 0.0f) {
        return false;
    }

    std::scoped_lock lock(mutex_);
    const auto it = std::find_if(textures_.begin(), textures_.end(),
                                 [texture_id](const TextureRecord& rec) { return rec.id == texture_id; });
    if (it == textures_.end())
        return false;
    touch_memory_locked(it);
    if (pending_.size() >= max_draw_commands)
        return false;
    try {
        DrawCommand cmd{};
        cmd.kind = CommandKind::image;
        cmd.texture_id = texture_id;
        cmd.x = x;
        cmd.y = y;
        cmd.w = w;
        cmd.h = h > 0.0f ? h : 0.0f;
        cmd.rgba = rgba;
        cmd.image_frame = frame < 0 ? -1 : frame;
        pending_.push_back(std::move(cmd));
        return true;
    } catch (...) {
        return false;
    }
}

bool CompatOverlayState::push(DrawCommand&& cmd) noexcept
{
    std::scoped_lock lock(mutex_);
    if (pending_.size() >= max_draw_commands)
        return false;
    try {
        pending_.push_back(std::move(cmd));
        return true;
    } catch (...) {
        return false;
    }
}

bool CompatOverlayState::add_image_additive(uint32_t texture_id, float x, float y, float w, float h,
                                            uint32_t tint, int frame) noexcept
{
    if (texture_id == 0u || (tint & 0xFFu) == 0u || (tint & 0xFFFFFF00u) == 0u)
        return false;
    if (!std::isfinite(x) || !std::isfinite(y) || !std::isfinite(w) || !std::isfinite(h) ||
        w <= 0.0f || h <= 0.0f) {
        return false;
    }
    if (!has_texture(texture_id))
        return false;
    DrawCommand cmd{};
    cmd.kind = CommandKind::image_additive;
    cmd.texture_id = texture_id;
    cmd.x = x;
    cmd.y = y;
    cmd.w = w;
    cmd.h = h;
    cmd.rgba = tint;
    cmd.image_frame = frame < 0 ? -1 : frame;
    return push(std::move(cmd));
}

bool CompatOverlayState::add_image_part(uint32_t texture_id, float sx, float sy, float sw, float sh,
                                        float x, float y, float w, float h, uint32_t rgba) noexcept
{
    if (texture_id == 0u || (rgba & 0xFFu) == 0u)
        return false;
    if (!std::isfinite(sx) || !std::isfinite(sy) || !std::isfinite(sw) || !std::isfinite(sh) ||
        !std::isfinite(x) || !std::isfinite(y) || !std::isfinite(w) || !std::isfinite(h) ||
        sw <= 0.0f || sh <= 0.0f || w <= 0.0f) {
        return false;
    }
    std::scoped_lock lock(mutex_);
    const auto it = std::find_if(textures_.begin(), textures_.end(),
                                 [texture_id](const TextureRecord& rec) { return rec.id == texture_id; });
    if (it == textures_.end())
        return false;
    touch_memory_locked(it);
    if (pending_.size() >= max_draw_commands)
        return false;
    try {
        DrawCommand cmd{};
        cmd.kind = CommandKind::image_part;
        cmd.texture_id = texture_id;
        cmd.x = x;
        cmd.y = y;
        cmd.w = w;
        cmd.h = h > 0.0f ? h : 0.0f;
        cmd.src_x = sx;
        cmd.src_y = sy;
        cmd.src_w = sw;
        cmd.src_h = sh;
        cmd.rgba = rgba;
        pending_.push_back(std::move(cmd));
        return true;
    } catch (...) {
        return false;
    }
}

bool CompatOverlayState::add_image_part_sdf(uint32_t texture_id, float sx, float sy, float sw, float sh,
                                            float x, float y, float w, float h, uint32_t rgba,
                                            float spread) noexcept
{
    if (texture_id == 0u || (rgba & 0xFFu) == 0u)
        return false;
    if (!std::isfinite(sx) || !std::isfinite(sy) || !std::isfinite(sw) || !std::isfinite(sh) ||
        !std::isfinite(x) || !std::isfinite(y) || !std::isfinite(w) || !std::isfinite(h) ||
        !std::isfinite(spread) || sw <= 0.0f || sh <= 0.0f || w <= 0.0f || h <= 0.0f ||
        spread <= 0.0f) {
        return false;
    }
    std::scoped_lock lock(mutex_);
    const auto it = std::find_if(textures_.begin(), textures_.end(),
                                 [texture_id](const TextureRecord& rec) { return rec.id == texture_id; });
    if (it == textures_.end())
        return false;
    touch_memory_locked(it);
    if (pending_.size() >= max_draw_commands)
        return false;
    try {
        DrawCommand cmd{};
        cmd.kind = CommandKind::image_part_sdf;
        cmd.texture_id = texture_id;
        cmd.x = x;
        cmd.y = y;
        cmd.w = w;
        cmd.h = h;
        cmd.src_x = sx;
        cmd.src_y = sy;
        cmd.src_w = sw;
        cmd.src_h = sh;
        cmd.sdf_spread = spread;
        cmd.rgba = rgba;
        pending_.push_back(std::move(cmd));
        return true;
    } catch (...) {
        return false;
    }
}

void CompatOverlayState::add_polygon(const float* xy, int count, uint32_t rgba) noexcept
{
    if (!xy || count < 3 || count > max_polygon_points || (rgba & 0xFFu) == 0u)
        return;
    for (int i = 0; i < count * 2; ++i) {
        if (!std::isfinite(xy[i]))
            return;
    }
    DrawCommand cmd{};
    cmd.kind = CommandKind::polygon;
    cmd.rgba = rgba;
    try {
        cmd.points.assign(xy, xy + static_cast<std::size_t>(count) * 2u);
    } catch (...) {
        return;
    }
    (void)push(std::move(cmd));
}

void CompatOverlayState::add_line(float x1, float y1, float x2, float y2, float width,
                                  uint32_t rgba) noexcept
{
    if ((rgba & 0xFFu) == 0u || !std::isfinite(x1) || !std::isfinite(y1) || !std::isfinite(x2) ||
        !std::isfinite(y2) || !std::isfinite(width) || width <= 0.0f) {
        return;
    }
    DrawCommand cmd{};
    cmd.kind = CommandKind::line;
    cmd.w = width;
    cmd.rgba = rgba;
    try {
        cmd.points = {x1, y1, x2, y2};
    } catch (...) {
        return;
    }
    (void)push(std::move(cmd));
}

void CompatOverlayState::add_gradient(float x, float y, float w, float h, uint32_t from, uint32_t to,
                                      int across, float radius, float line) noexcept
{
    if (((from & 0xFFu) == 0u && (to & 0xFFu) == 0u) ||
        !std::isfinite(x) || !std::isfinite(y) || !std::isfinite(w) || !std::isfinite(h) ||
        !std::isfinite(radius) || !std::isfinite(line) || w <= 0.0f || h <= 0.0f) {
        return;
    }
    DrawCommand cmd{};
    cmd.kind = CommandKind::gradient;
    cmd.x = x;
    cmd.y = y;
    cmd.w = w;
    cmd.h = h;
    cmd.rgba = from;
    cmd.rgba_secondary = to;
    cmd.gradient_across = across != 0 ? 1 : 0;
    cmd.corner_radius = radius > 0.0f ? radius : 0.0f;
    cmd.stroke_width = line > 0.0f ? line : 0.0f;
    (void)push(std::move(cmd));
}

void CompatOverlayState::begin_clip(float x, float y, float w, float h) noexcept
{
    DrawCommand cmd{};
    cmd.kind = CommandKind::clip_begin;
    cmd.rgba = 0xFFu;
    if (std::isfinite(x) && std::isfinite(y) && std::isfinite(w) && std::isfinite(h)) {
        cmd.x = x;
        cmd.y = y;
        cmd.w = w > 0.0f ? w : 0.0f;
        cmd.h = h > 0.0f ? h : 0.0f;
    }
    (void)push(std::move(cmd));
}

void CompatOverlayState::end_clip() noexcept
{
    DrawCommand cmd{};
    cmd.kind = CommandKind::clip_end;
    cmd.rgba = 0xFFu;
    (void)push(std::move(cmd));
}

void CompatOverlayState::add_text_styled(std::string_view utf8, float x, float y, float w, float h,
                                         int32_t style_id, uint32_t fallback_rgba, float fallback_size,
                                         int32_t fallback_align) noexcept
{
    if (utf8.empty() || style_id < 0 || !std::isfinite(x) || !std::isfinite(y) ||
        !std::isfinite(w) || !std::isfinite(h)) {
        return;
    }
    DrawCommand cmd{};
    cmd.kind = CommandKind::text_styled;
    cmd.x = x;
    cmd.y = y;
    cmd.w = w > 0.0f ? w : 0.0f;
    cmd.h = h > 0.0f ? h : 0.0f;
    cmd.rgba = fallback_rgba;
    cmd.size_or_opacity = std::isfinite(fallback_size) && fallback_size > 0.0f ? fallback_size : 0.0f;
    cmd.align = clamp_align(fallback_align);
    cmd.text_style_id = style_id;
    cmd.text_scale = 1.0f;
    try {
        cmd.text.assign(utf8.data(), std::min<std::size_t>(utf8.size(), 4096u));
    } catch (...) {
        return;
    }
    (void)push(std::move(cmd));
}

void CompatOverlayState::begin_mask(const uint8_t* alpha, int w, int h) noexcept
{
    if (!alpha || w <= 0 || h <= 0 || w > max_mask_dim || h > max_mask_dim)
        return;
    DrawCommand cmd{};
    cmd.kind = CommandKind::mask_begin;
    cmd.rgba = 0xFFu;
    cmd.mask_w = static_cast<uint16_t>(w);
    cmd.mask_h = static_cast<uint16_t>(h);
    try {
        cmd.mask.assign(alpha, alpha + static_cast<std::size_t>(w) * static_cast<std::size_t>(h));
    } catch (...) {
        return;
    }
    (void)push(std::move(cmd));
}

void CompatOverlayState::end_mask() noexcept
{
    DrawCommand cmd{};
    cmd.kind = CommandKind::mask_end;
    cmd.rgba = 0xFFu;
    (void)push(std::move(cmd));
}

void CompatOverlayState::append_transformed(const std::vector<DrawCommand>& commands,
                                            float ox, float oy, float sx, float sy) noexcept
{
    if (commands.empty() || !std::isfinite(ox) || !std::isfinite(oy) ||
        !std::isfinite(sx) || !std::isfinite(sy) || sx <= 0.0f || sy <= 0.0f) {
        return;
    }
    std::scoped_lock lock(mutex_);
    for (const auto& src : commands) {
        if (pending_.size() >= max_draw_commands)
            break;
        try {
            DrawCommand cmd = src;
            switch (cmd.kind) {
            case CommandKind::rect:
                cmd.x = ox + cmd.x * sx;
                cmd.y = oy + cmd.y * sy;
                cmd.w *= sx;
                cmd.h *= sy;
                break;
            case CommandKind::text:
                cmd.x = ox + cmd.x * sx;
                cmd.y = oy + cmd.y * sy;
                cmd.size_or_opacity *= sy;
                break;
            case CommandKind::image:
            case CommandKind::image_additive:
            case CommandKind::image_part:
            case CommandKind::image_part_sdf: {
                const auto it = std::find_if(textures_.begin(), textures_.end(),
                                             [id = cmd.texture_id](const TextureRecord& rec) {
                                                 return rec.id == id;
                                             });
                if (it == textures_.end())
                    continue;
                touch_memory_locked(it);
                cmd.x = ox + cmd.x * sx;
                cmd.y = oy + cmd.y * sy;
                cmd.w *= sx;
                cmd.h *= sy;
                break;
            }
            case CommandKind::polygon:
                for (std::size_t i = 0; i + 1u < cmd.points.size(); i += 2u) {
                    cmd.points[i] = ox + cmd.points[i] * sx;
                    cmd.points[i + 1u] = oy + cmd.points[i + 1u] * sy;
                }
                break;
            case CommandKind::line:
                for (std::size_t i = 0; i + 1u < cmd.points.size(); i += 2u) {
                    cmd.points[i] = ox + cmd.points[i] * sx;
                    cmd.points[i + 1u] = oy + cmd.points[i + 1u] * sy;
                }
                cmd.w *= sy;
                break;
            case CommandKind::mask_begin:
            case CommandKind::mask_end:
                // Per ViceHook spec: a mask's grid doesn't move with layerDraw offset.
                break;
            case CommandKind::gradient:
                cmd.x = ox + cmd.x * sx;
                cmd.y = oy + cmd.y * sy;
                cmd.w *= sx;
                cmd.h *= sy;
                cmd.corner_radius *= sy;
                cmd.stroke_width *= sy;
                break;
            case CommandKind::clip_begin:
                cmd.x = ox + cmd.x * sx;
                cmd.y = oy + cmd.y * sy;
                cmd.w *= sx;
                cmd.h *= sy;
                break;
            case CommandKind::clip_end:
                break;
            case CommandKind::text_styled:
                cmd.x = ox + cmd.x * sx;
                cmd.y = oy + cmd.y * sy;
                if (cmd.w > 0.0f)
                    cmd.w *= sx;
                if (cmd.h > 0.0f)
                    cmd.h *= sy;
                cmd.size_or_opacity *= sy;
                cmd.text_scale *= sy;
                break;
            }
            pending_.push_back(std::move(cmd));
        } catch (...) {
        }
    }
}

uint32_t CompatOverlayState::register_texture(void* owner_module,
                                              const std::filesystem::path& base_dir,
                                              std::string_view utf8_path) noexcept
{
    if (utf8_path.empty())
        return 0u;
    try {
        std::filesystem::path candidate = utf8_to_path(utf8_path);
        if (candidate.is_relative() && !base_dir.empty())
            candidate = base_dir / candidate;
        std::error_code ec;
        if (!std::filesystem::is_regular_file(candidate, ec) || ec)
            return 0u;

        std::filesystem::path normalized = std::filesystem::weakly_canonical(candidate, ec);
        if (ec || normalized.empty())
            normalized = candidate.lexically_normal();
        const std::u8string u8 = normalized.u8string();
        std::string utf8(reinterpret_cast<const char*>(u8.data()), u8.size());

        std::scoped_lock lock(mutex_);
        for (const auto& existing : textures_) {
            if (existing.owner_module == owner_module && existing.resolved_path == normalized)
                return existing.id;
        }
        if (textures_.size() >= max_textures)
            return 0u;
        const uint32_t id = next_texture_id_++;
        if (next_texture_id_ == 0u)
            next_texture_id_ = 1u;
        TextureRecord record;
        record.id = id;
        record.owner_module = owner_module;
        record.resolved_path = std::move(normalized);
        record.resolved_utf8 = std::move(utf8);
        textures_.push_back(std::move(record));
        return id;
    } catch (...) {
        return 0u;
    }
}

void CompatOverlayState::unregister_module_textures(void* owner_module) noexcept
{
    std::scoped_lock lock(mutex_);
    std::erase_if(textures_, [owner_module](const TextureRecord& rec) {
        return rec.owner_module == owner_module;
    });
}

bool CompatOverlayState::has_texture(uint32_t texture_id) const noexcept
{
    if (texture_id == 0u)
        return false;
    std::scoped_lock lock(mutex_);
    return std::any_of(textures_.begin(), textures_.end(),
                       [texture_id](const TextureRecord& rec) { return rec.id == texture_id; });
}

std::string CompatOverlayState::texture_path(uint32_t texture_id) const
{
    std::scoped_lock lock(mutex_);
    for (const auto& rec : textures_) {
        if (rec.id == texture_id)
            return rec.resolved_utf8;
    }
    return {};
}

void CompatOverlayState::bgra_premul_to_rgba8(uint32_t bgra, uint8_t rgba[4]) noexcept
{
    if (!rgba)
        return;
    const uint32_t b = bgra & 0xFFu;
    const uint32_t g = (bgra >> 8u) & 0xFFu;
    const uint32_t r = (bgra >> 16u) & 0xFFu;
    const uint32_t a = (bgra >> 24u) & 0xFFu;
    auto unpremul = [a](uint32_t channel) noexcept -> uint8_t {
        if (a == 0u || a == 255u)
            return static_cast<uint8_t>(channel);
        const uint32_t scaled = (channel * 255u + a / 2u) / a;
        return static_cast<uint8_t>(scaled > 255u ? 255u : scaled);
    };
    rgba[0] = unpremul(r);
    rgba[1] = unpremul(g);
    rgba[2] = unpremul(b);
    rgba[3] = static_cast<uint8_t>(a);
}

std::shared_ptr<const CompatOverlayState::Pixels>
CompatOverlayState::copy_bgra(const uint32_t* bgra, int width, int height)
{
    if (!bgra || width < 1 || height < 1 || width > max_pixel_edge || height > max_pixel_edge)
        return {};
    const auto count = static_cast<std::size_t>(width) * static_cast<std::size_t>(height);
    if (count > max_pixel_count)
        return {};
    auto pixels = std::make_shared<Pixels>();
    pixels->px.assign(bgra, bgra + count);
    pixels->w = width;
    pixels->h = height;
    pixels->x1 = width - 1;
    pixels->y1 = height - 1;
    return pixels;
}

void CompatOverlayState::touch_memory_locked(std::vector<TextureRecord>::iterator it) noexcept
{
    if (it == textures_.end() || !it->pixels)
        return;
    it->last_used = ++memory_use_stamp_;
}

void CompatOverlayState::evict_memory_textures_locked()
{
    std::size_t memory_count = 0u;
    for (const auto& rec : textures_) {
        if (rec.pixels)
            ++memory_count;
    }
    while (memory_count >= max_memory_textures) {
        auto victim = textures_.end();
        for (auto it = textures_.begin(); it != textures_.end(); ++it) {
            if (!it->pixels)
                continue;
            if (victim == textures_.end() || it->last_used < victim->last_used ||
                (it->last_used == victim->last_used && it->id < victim->id)) {
                victim = it;
            }
        }
        if (victim == textures_.end())
            break;
        textures_.erase(victim);
        --memory_count;
    }
}

int CompatOverlayState::create_texture_from_pixels(const uint32_t* bgra, int width, int height) noexcept
{
    try {
        auto pixels = copy_bgra(bgra, width, height);
        if (!pixels)
            return -1;
        std::scoped_lock lock(mutex_);
        evict_memory_textures_locked();
        if (textures_.size() >= max_textures)
            return -1;
        const uint32_t id = next_texture_id_++;
        if (next_texture_id_ == 0u)
            next_texture_id_ = 1u;
        TextureRecord rec;
        rec.id = id;
        rec.pixels = std::move(pixels);
        rec.last_used = ++memory_use_stamp_;
        textures_.push_back(std::move(rec));
        return static_cast<int>(id);
    } catch (...) {
        return -1;
    }
}

bool CompatOverlayState::update_memory_texture(uint32_t texture_id, const uint32_t* bgra, int width,
                                               int height) noexcept
{
    if (texture_id == 0u)
        return false;
    try {
        auto pixels = copy_bgra(bgra, width, height);
        if (!pixels)
            return false;
        std::scoped_lock lock(mutex_);
        const auto it = std::find_if(textures_.begin(), textures_.end(),
                                     [texture_id](const TextureRecord& rec) { return rec.id == texture_id; });
        if (it == textures_.end() || !it->pixels)
            return false;
        it->pixels = std::move(pixels);
        it->last_used = ++memory_use_stamp_;
        return true;
    } catch (...) {
        return false;
    }
}

bool CompatOverlayState::release_texture(uint32_t texture_id) noexcept
{
    if (texture_id == 0u)
        return false;
    try {
        std::scoped_lock lock(mutex_);
        const auto it = std::find_if(textures_.begin(), textures_.end(),
                                     [texture_id](const TextureRecord& rec) { return rec.id == texture_id; });
        if (it == textures_.end() || !it->pixels)
            return false;
        textures_.erase(it);
        return true;
    } catch (...) {
        return false;
    }
}

bool CompatOverlayState::texture_is_memory(uint32_t texture_id) const noexcept
{
    if (texture_id == 0u)
        return false;
    std::scoped_lock lock(mutex_);
    const auto it = std::find_if(textures_.begin(), textures_.end(),
                                 [texture_id](const TextureRecord& rec) { return rec.id == texture_id; });
    return it != textures_.end() && it->pixels;
}

bool CompatOverlayState::memory_texture_size(uint32_t texture_id, uint32_t& width,
                                             uint32_t& height) const noexcept
{
    if (texture_id == 0u)
        return false;
    try {
        std::scoped_lock lock(mutex_);
        const auto it = std::find_if(textures_.begin(), textures_.end(),
                                     [texture_id](const TextureRecord& rec) { return rec.id == texture_id; });
        if (it == textures_.end() || !it->pixels)
            return false;
        width = static_cast<uint32_t>(it->pixels->w);
        height = static_cast<uint32_t>(it->pixels->h);
        return true;
    } catch (...) {
        return false;
    }
}

bool CompatOverlayState::copy_memory_pixels(uint32_t texture_id, std::vector<uint8_t>& rgba,
                                            uint32_t& width, uint32_t& height) const noexcept
{
    try {
        std::shared_ptr<const Pixels> pixels;
        {
            std::scoped_lock lock(mutex_);
            const auto it = std::find_if(textures_.begin(), textures_.end(),
                                         [texture_id](const TextureRecord& rec) { return rec.id == texture_id; });
            if (it == textures_.end() || !it->pixels)
                return false;
            pixels = it->pixels;
        }
        if (!copy_rgba(*pixels, rgba))
            return false;
        width = static_cast<uint32_t>(pixels->w);
        height = static_cast<uint32_t>(pixels->h);
        return true;
    } catch (...) {
        return false;
    }
}

void CompatOverlayState::push_notification(std::string_view utf8, int32_t duration_ms) noexcept
{
    if (utf8.empty())
        return;
    const int32_t effective_ms = duration_ms > 0 ? std::min<int32_t>(duration_ms, 60000) : 4500;
    const auto expiry = std::chrono::steady_clock::now() + std::chrono::milliseconds(effective_ms);

    std::scoped_lock lock(mutex_);
    try {
        if (notifications_.size() >= max_notifications)
            notifications_.erase(notifications_.begin());
        notifications_.push_back(Notification{
            std::string(utf8.data(), std::min<std::size_t>(utf8.size(), 512u)),
            expiry,
        });
    } catch (...) {
    }
}

void CompatOverlayState::render(const vise_draw_api_v1* draw,
                                DrawImageFn draw_image_cb,
                                void* draw_image_ctx) const noexcept
{
    if (!draw || draw->size < sizeof(vise_draw_api_v1))
        return;
    const float vw = draw->viewport_width > 0.0f ? draw->viewport_width : 1920.0f;
    const float vh = draw->viewport_height > 0.0f ? draw->viewport_height : 1080.0f;

    std::vector<DrawCommand> commands;
    std::vector<std::string> active_toasts;
    const auto now = std::chrono::steady_clock::now();
    {
        std::scoped_lock lock(mutex_);
        commands = published_.empty() ? pending_ : published_;
        resolve_images_locked(commands);
        for (const auto& note : notifications_) {
            if (note.expires_at > now)
                active_toasts.push_back(note.text);
        }
    }

    // When the full layer is unavailable, the file callback cannot draw a
    // pixel buffer. Reuse one canvas per source during this HUD pass.
    struct Canvas {
        const Pixels* source = nullptr;
        uint32_t id = 0u;
    };
    std::array<Canvas, max_memory_textures> canvases{};
    std::vector<uint8_t> rgba;
    const bool draw_text_pixels =
        draw->size >= offsetof(vise_draw_api_v1, draw_text_px) + sizeof(draw->draw_text_px) &&
        draw->draw_text_px != nullptr;
    const bool has_abi110_grad =
        draw->size >= offsetof(vise_draw_api_v1, draw_rect_gradient) + sizeof(draw->draw_rect_gradient) &&
        draw->draw_rect_gradient != nullptr;
    const bool has_abi110_clip =
        draw->size >= offsetof(vise_draw_api_v1, pop_clip_rect) + sizeof(draw->pop_clip_rect) &&
        draw->push_clip_rect != nullptr && draw->pop_clip_rect != nullptr;
    int clip_depth = 0;

    for (const auto& cmd : commands) {
        if (cmd.kind == CommandKind::clip_begin) {
            if (has_abi110_clip) {
                draw->push_clip_rect(draw->ctx, cmd.x * vw, cmd.y * vh, cmd.w * vw, cmd.h * vh);
                ++clip_depth;
            }
            continue;
        }
        if (cmd.kind == CommandKind::clip_end) {
            if (clip_depth > 0 && has_abi110_clip) {
                draw->pop_clip_rect(draw->ctx);
                --clip_depth;
            }
            continue;
        }
        if (cmd.kind == CommandKind::gradient) {
            float r0 = 0.0f, g0 = 0.0f, b0 = 0.0f, a0 = 0.0f;
            float r1 = 0.0f, g1 = 0.0f, b1 = 0.0f, a1 = 0.0f;
            unpack_rgba(cmd.rgba, r0, g0, b0, a0);
            unpack_rgba(cmd.rgba_secondary, r1, g1, b1, a1);
            if (a0 <= 0.0f && a1 <= 0.0f)
                continue;
            const float rx = cmd.x * vw;
            const float ry = cmd.y * vh;
            const float rw = cmd.w * vw;
            const float rh = cmd.h * vh;
            if (cmd.stroke_width > 0.0f && draw->draw_rect_outline) {
                const float r = a0 > 0.0f ? r0 : r1;
                const float g = a0 > 0.0f ? g0 : g1;
                const float b = a0 > 0.0f ? b0 : b1;
                const float a = std::max(a0, a1);
                draw->draw_rect_outline(draw->ctx, rx, ry, rw, rh, r, g, b, a,
                                        cmd.corner_radius * vh, std::max(1.0f, cmd.stroke_width * vh));
            } else if (has_abi110_grad) {
                draw->draw_rect_gradient(
                    draw->ctx, rx, ry, rw, rh, r0, g0, b0, a0, r1, g1, b1, a1,
                    cmd.gradient_across != 0 ? VISE_GRADIENT_HORIZONTAL : VISE_GRADIENT_VERTICAL);
            } else if (draw->draw_rect) {
                draw->draw_rect(draw->ctx, rx, ry, rw, rh, r0, g0, b0, std::max(a0, a1),
                                cmd.corner_radius * vh);
            }
            continue;
        }

        float r = 0.0f, g = 0.0f, b = 0.0f, a = 0.0f;
        unpack_rgba(cmd.rgba, r, g, b, a);
        if (a <= 0.0f)
            continue;

        if (cmd.kind == CommandKind::rect && draw->draw_rect) {
            draw->draw_rect(draw->ctx, cmd.x * vw, cmd.y * vh, cmd.w * vw, cmd.h * vh,
                            r, g, b, a, 0.0f);
        } else if ((cmd.kind == CommandKind::text || cmd.kind == CommandKind::text_styled) &&
                   (draw_text_pixels || draw->draw_text)) {
            const float pixels = std::max(4.0f, cmd.size_or_opacity * vh);
            const vise_str_view_t view{cmd.text.data(), cmd.text.size()};
            float draw_x = cmd.x * vw;
            if (cmd.kind == CommandKind::text_styled && cmd.w > 0.0f) {
                if (cmd.align == VISE_TEXT_ALIGN_CENTER)
                    draw_x += 0.5f * cmd.w * vw;
                else if (cmd.align == VISE_TEXT_ALIGN_RIGHT)
                    draw_x += cmd.w * vw;
            }
            if (draw_text_pixels) {
                const int weight = cmd.font == 1 ? VISE_TEXT_WEIGHT_BOLD : cmd.font == 2
                    ? VISE_TEXT_WEIGHT_SEMIBOLD : VISE_TEXT_WEIGHT_REGULAR;
                draw->draw_text_px(draw->ctx, draw_x, cmd.y * vh, view, pixels, weight,
                                   r, g, b, a, cmd.align);
            } else {
                draw->draw_text(draw->ctx, draw_x, cmd.y * vh, view, pixels / 16.0f,
                                r, g, b, a, cmd.align);
            }
        } else if (cmd.kind == CommandKind::line && draw->draw_line) {
            if (cmd.points.size() == 4u) {
                draw->draw_line(draw->ctx, cmd.points[0] * vw, cmd.points[1] * vh,
                                cmd.points[2] * vw, cmd.points[3] * vh, r, g, b, a,
                                std::max(0.5f, cmd.w * vh));
            }
        } else if (cmd.kind == CommandKind::image && cmd.pixels && draw->create_canvas &&
                   draw->update_canvas && draw->draw_canvas && draw->destroy_canvas) {
            const auto& src = *cmd.pixels;
            auto slot = std::find_if(canvases.begin(), canvases.end(), [&](const Canvas& c) {
                return !c.source || c.source == &src;
            });
            if (slot == canvases.end())
                continue;
            if (!slot->source) {
                slot->source = &src;
                const auto width = static_cast<uint32_t>(src.w);
                const auto height = static_cast<uint32_t>(src.h);
                const uint32_t id = draw->create_canvas(draw->ctx, width, height);
                if (!id)
                    continue;
                if (copy_rgba(src, rgba) && draw->update_canvas(draw->ctx, id, rgba.data(), rgba.size(), width * 4u))
                    slot->id = id;
                else
                    draw->destroy_canvas(draw->ctx, id);
            }
            if (slot->id) {
                const float w = cmd.w * vw;
                const float h = cmd.h > 0 ? cmd.h * vh : w * static_cast<float>(src.h) / static_cast<float>(src.w);
                (void)draw->draw_canvas(draw->ctx, slot->id, cmd.x * vw, cmd.y * vh, w, h, r, g, b, a);
            }
        } else if (cmd.kind == CommandKind::image_additive) {
            // No additive blending here: the light is drawn as a tinted image, its
            // strength (low byte / 128) as opacity.
            if (draw_image_cb && !cmd.text.empty()) {
                const vise_str_view_t path_view{cmd.text.data(), cmd.text.size()};
                (void)draw_image_cb(draw_image_ctx, path_view, cmd.x * vw, cmd.y * vh,
                                    cmd.w * vw, cmd.h * vh, r, g, b,
                                    std::min(1.0f, a * 255.0f / 128.0f));
            }
        } else if (cmd.kind == CommandKind::image || cmd.kind == CommandKind::image_part ||
                   cmd.kind == CommandKind::image_part_sdf) {
            if (draw_image_cb) {
                if (!cmd.text.empty()) {
                    const vise_str_view_t path_view{cmd.text.data(), cmd.text.size()};
                    const float draw_h = cmd.h > 0.0f ? cmd.h * vh : 0.0f;
                    (void)draw_image_cb(draw_image_ctx, path_view,
                                        cmd.x * vw, cmd.y * vh, cmd.w * vw, draw_h,
                                        r, g, b, a);
                }
            } else if (draw->draw_rect_outline) {
                // Offline fallback when no GPU image callback is attached.
                const float fallback_h = (cmd.h > 0.0f ? cmd.h : cmd.w) * vh;
                draw->draw_rect_outline(draw->ctx, cmd.x * vw, cmd.y * vh, cmd.w * vw, fallback_h,
                                        r, g, b, a, 0.0f, 1.0f);
            }
        }
    }

    while (clip_depth-- > 0 && has_abi110_clip)
        draw->pop_clip_rect(draw->ctx);

    for (const auto& canvas : canvases) {
        if (canvas.id)
            draw->destroy_canvas(draw->ctx, canvas.id);
    }

    if (!active_toasts.empty() && draw->draw_rect && draw->draw_text) {
        const float box_w = std::min(420.0f, vw * 0.30f);
        const float box_h = 34.0f;
        const float pad = 12.0f;
        float cursor_y = 20.0f;
        const float box_x = std::max(12.0f, vw - box_w - 20.0f);
        for (const auto& text : active_toasts) {
            draw->draw_rect(draw->ctx, box_x, cursor_y, box_w, box_h, 0.06f, 0.07f, 0.10f, 0.86f, 4.0f);
            const vise_str_view_t view{text.data(), text.size()};
            draw->draw_text(draw->ctx, box_x + pad, cursor_y + 8.0f, view, 1.0f,
                            0.96f, 0.96f, 0.98f, 1.0f, VISE_TEXT_ALIGN_LEFT);
            cursor_y += box_h + 8.0f;
        }
    }
}

CompatOverlayState::Stats CompatOverlayState::stats() const noexcept
{
    std::scoped_lock lock(mutex_);
    const auto now = std::chrono::steady_clock::now();
    std::size_t live_notes = 0u;
    for (const auto& note : notifications_) {
        if (note.expires_at > now)
            ++live_notes;
    }
    return Stats{
        pending_.size(),
        published_.size(),
        live_notes,
        textures_.size(),
    };
}

std::vector<CompatOverlayState::DrawCommand> CompatOverlayState::snapshot_commands() const
{
    std::scoped_lock lock(mutex_);
    return published_.empty() ? pending_ : published_;
}

std::vector<CompatOverlayState::DrawCommand> CompatOverlayState::snapshot_resolved() const
{
    std::scoped_lock lock(mutex_);
    std::vector<DrawCommand> commands = published_;
    resolve_images_locked(commands);
    return commands;
}

void CompatOverlayState::resolve_images_locked(std::vector<DrawCommand>& commands) const
{
    for (auto& cmd : commands) {
        if (cmd.kind != CommandKind::image && cmd.kind != CommandKind::image_additive &&
            cmd.kind != CommandKind::image_part && cmd.kind != CommandKind::image_part_sdf)
            continue;
        const auto it = std::find_if(textures_.begin(), textures_.end(),
                                     [id = cmd.texture_id](const TextureRecord& rec) {
                                         return rec.id == id;
                                     });
        if (it != textures_.end()) {
            cmd.text = it->resolved_utf8;
            cmd.pixels = it->pixels;
        }
    }
}

std::vector<CompatOverlayState::ActiveNotification> CompatOverlayState::active_notifications(
    std::chrono::steady_clock::time_point now) const
{
    std::scoped_lock lock(mutex_);
    std::vector<ActiveNotification> out;
    for (const auto& note : notifications_) {
        if (note.expires_at > now) {
            out.push_back(ActiveNotification{
                note.text,
                std::chrono::duration_cast<std::chrono::milliseconds>(note.expires_at - now)});
        }
    }
    return out;
}

} // namespace vise::compat
