#pragma once

// Fonts scripts load with vise.ui.load_font, the way the Windows overlay keeps them (Dx12ImGuiOverlay::load_font,
// rebuild_custom_fonts, push_font, measure_text, draw_text_ex): load_font only checks the file and hands out a
// handle; the next overlay frame rebuilds one Dear ImGui font atlas with every loaded font (Basic Latin,
// Latin-1, Latin Extended-A, general punctuation, euro and arrows; UTF-8 text) and the font draws from then on. Until then, or when the rebuild fails, the handle
// has no font: push_font refuses it, measure_text gives 0 x 0 and draw_text_ex draws in the current font, as there.
//
// The atlas goes to the GPU as one PengVIn canvas; text is laid out glyph by glyph like ImFont::RenderText and drawn
// as one mesh with that canvas as texture.
//
// The same atlas holds the overlay's default typeface for vise_draw_api_v1::draw_text_px / measure_text_px, as the
// Windows overlay's add_crisp_default_font does: regular, semibold and bold at every kDrawTextSizesPx size, plus the
// 16 px default font text falls back to. Windows reads Segoe UI from the system; here it is Selawik, Microsoft's
// open Segoe UI substitute, shipped in menu/fonts, with Liberation Sans merged in under it for the Latin Extended-A,
// punctuation and Cyrillic glyphs Selawik lacks and Segoe UI has. A weight is baked the first time text asks for it
// and draws from the next frame, as on Windows; regular is only baked once text asks for any weight.
//
// Threads: load_font may come from any thread. Everything else runs on the overlay's render thread inside a frame
// (the bridge checks that), like ImGui on Windows, which only answers inside its frame.

#include "overlay_ui.hpp"

#include <imgui.h>
#include <imgui_internal.h>

#include <vise/overlay_asset_validation.hpp>

#include <pengvin_mod.h>

#include "pengvin_host.hpp"

#include <algorithm>
#include <array>
#include <atomic>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <functional>
#include <memory>
#include <mutex>
#include <span>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

namespace vise::port {

class ScriptFonts final : public UiFontHook {
public:
    // Dx12ImGuiOverlay::max_custom_fonts.
    static constexpr std::size_t max_fonts = 32u;
    // ImGui's own limit on the font stack depth is the Luau side's font_stack_limit; this only bounds memory.
    static constexpr std::size_t max_stack = 64u;

    using LogFn = std::function<void(std::string_view)>;

    void set_log(LogFn fn) { log_ = std::move(fn); }

    // The folder with the default typeface's files (VISE's menu/fonts).
    void set_typeface_dir(std::filesystem::path dir)
    {
        std::lock_guard lock(mutex_);
        typeface_dir_ = std::move(dir);
    }

    // weighted_text_font: the baked font for `size_px` in VISE_TEXT_WEIGHT_* `weight` (anything else is regular)
    // when it has every glyph of `text`, else regular at that size, else the 16 px default font. Asking for a
    // weight not baked yet bakes it for the next frame. Null until the first atlas with the typeface is built.
    ImFont* text_font(float size_px, int32_t weight, std::string_view text)
    {
        const std::size_t index = vise::core::text_weight_index(weight);
        // Regular is always baked with any other weight: text falls back to it.
        const uint32_t bits = (1u << index) | 1u;
        if ((weights_wanted_.fetch_or(bits, std::memory_order_acq_rel) & bits) != bits) {
            dirty_.store(true, std::memory_order_release);
            any_.store(true, std::memory_order_release);
        }
        if (ImFont* font = baked_text_font(index, size_px, text))
            return font;
        if (ImFont* font = baked_text_font(0u, size_px, text))
            return font;
        return default_font_;
    }

    // `target` already passed resolve_script_asset and script_font_file_ok. Returns the font's handle, or 0.
    uint32_t load_font(const std::filesystem::path& target, float size_px)
    {
        const float rounded = vise::core::normalize_font_size_px(size_px);
        if (rounded == 0.0f || target.empty())
            return 0u;
        const std::u8string key_u8 = target.u8string();
        std::string key(reinterpret_cast<const char*>(key_u8.data()), key_u8.size());
        std::lock_guard lock(mutex_);
        for (const Entry& e : entries_) {
            if (e.path == key && std::fabs(e.size_px - rounded) < 0.01f)
                return e.handle;
        }
        if (entries_.size() >= max_fonts)
            return 0u;
        Entry e{};
        e.handle = static_cast<uint32_t>(entries_.size() + 1u);
        e.path = std::move(key);
        e.size_px = rounded;
        entries_.push_back(std::move(e));
        dirty_.store(true, std::memory_order_release);
        any_.store(true, std::memory_order_release);
        return entries_.back().handle;
    }

    // Start of an overlay frame. Rebuilds the atlas when a font was added since the last one; nothing at all
    // while no script loaded a font.
    void begin_frame(const pengvin_overlay_t* surface)
    {
        stack_.clear();
        if (!surface)
            return;
        destroy_retired(surface);
        if (!any_.load(std::memory_order_acquire))
            return;
        if (dirty_.exchange(false, std::memory_order_acq_rel))
            rebuild(surface);
    }

    // End of an overlay frame: like the Windows overlay, pushes a script left behind don't outlive the frame.
    void end_frame() { stack_.clear(); }

    // The overlay surface is going away for good (shutdown). Frees the atlas; the caller passes the surface
    // when it is inside an overlay pass, else the canvas goes through session.canvas_release where the host
    // has it.
    void clear(const pengvin_overlay_t* surface)
    {
        {
            std::lock_guard lock(mutex_);
            entries_.clear();
        }
        any_.store(false, std::memory_order_release);
        dirty_.store(false, std::memory_order_release);
        weights_wanted_.store(0u, std::memory_order_release);
        stack_.clear();
        fonts_.clear();
        text_fonts_ = {};
        default_font_ = nullptr;
        atlas_.reset();
        ++generation_;
        if (canvas_ != 0u)
            retired_.push_back(canvas_);
        canvas_ = 0u;
        destroy_retired(surface);
    }

    // Canvases still owed a canvas_destroy (no surface was there to do it).
    [[nodiscard]] std::size_t undestroyed_canvases() const noexcept { return retired_.size(); }

    // Null until the atlas holding the font is built.
    ImFont* find(uint32_t handle) const
    {
        if (handle == 0u || handle > fonts_.size())
            return nullptr;
        return fonts_[handle - 1u];
    }

    bool push_font(uint32_t handle)
    {
        ImFont* f = find(handle);
        if (!f || stack_.size() >= max_stack)
            return false;
        stack_.push_back(f);
        return true;
    }

    void pop_font()
    {
        if (!stack_.empty())
            stack_.pop_back();
    }

    // The font push_font made current, or null for the default font.
    ImFont* current() const { return stack_.empty() ? nullptr : stack_.back(); }

    // ImFont::CalcTextSizeA at the font's own size, as measure_text on Windows.
    static void measure(ImFont* font, std::string_view text, float* out_w, float* out_h)
    {
        measure(font, font->FontSize, text, out_w, out_h);
    }

    // ImFont::CalcTextSizeA at `size` pixels.
    static void measure(ImFont* font, float size, std::string_view text, float* out_w, float* out_h)
    {
        const ImVec2 sz = font->CalcTextSizeA(size, FLT_MAX, 0.0f, text.data(), text.data() + text.size());
        if (out_w) *out_w = sz.x;
        if (out_h) *out_h = sz.y;
    }

    // ImDrawList::AddText(font, font->FontSize, pos, col, text): ImFont::RenderText's layout, no wrapping.
    bool draw(const pengvin_overlay_t* surface, ImFont* font, float x, float y, std::string_view text, float r,
              float g, float b, float a)
    {
        return font && draw(surface, font, font->FontSize, x, y, text, r, g, b, a);
    }

    // ImDrawList::AddText(font, size, pos, col, text).
    bool draw(const pengvin_overlay_t* surface, ImFont* font, float size, float x, float y, std::string_view text,
              float r, float g, float b, float a)
    {
        if (!surface || !font || canvas_ == 0u || !surface->draw_mesh || text.empty() || !(size > 0.0f))
            return false;
        verts_.clear();
        indices_.clear();
        const float scale = size / font->FontSize;
        const float line_height = font->FontSize * scale;
        x = std::trunc(x);
        y = std::trunc(y);
        const float origin_x = x;
        const char* s = text.data();
        const char* const end = text.data() + text.size();
        const float cr = std::clamp(r, 0.0f, 1.0f), cg = std::clamp(g, 0.0f, 1.0f), cb = std::clamp(b, 0.0f, 1.0f),
                    ca = std::clamp(a, 0.0f, 1.0f);
        while (s < end) {
            unsigned int c = static_cast<unsigned char>(*s);
            if (c < 0x80u)
                s += 1;
            else
                s += ImTextCharFromUtf8(&c, s, end);
            if (c < 32u) {
                if (c == '\n') {
                    x = origin_x;
                    y += line_height;
                    continue;
                }
                if (c == '\r')
                    continue;
            }
            const ImFontGlyph* glyph = font->FindGlyph(static_cast<ImWchar>(c));
            if (!glyph)
                continue;
            if (glyph->Visible) {
                const float x1 = x + glyph->X0 * scale, x2 = x + glyph->X1 * scale;
                const float y1 = y + glyph->Y0 * scale, y2 = y + glyph->Y1 * scale;
                // Colored glyphs keep their own colour, only the alpha tints them.
                const bool tint = !glyph->Colored;
                const float vr = tint ? cr : 1.0f, vg = tint ? cg : 1.0f, vb = tint ? cb : 1.0f;
                const auto base = static_cast<uint32_t>(verts_.size());
                verts_.push_back({x1, y1, glyph->U0, glyph->V0, vr, vg, vb, ca});
                verts_.push_back({x2, y1, glyph->U1, glyph->V0, vr, vg, vb, ca});
                verts_.push_back({x2, y2, glyph->U1, glyph->V1, vr, vg, vb, ca});
                verts_.push_back({x1, y2, glyph->U0, glyph->V1, vr, vg, vb, ca});
                for (const uint32_t i : {0u, 1u, 2u, 0u, 2u, 3u})
                    indices_.push_back(base + i);
            }
            x += glyph->AdvanceX * scale;
        }
        if (!verts_.empty())
            surface->draw_mesh(surface->ctx, canvas_, verts_.data(), verts_.size(), indices_.data(), indices_.size());
        return true;
    }

    // UiFontHook: OverlayUi's widget text follows push_font, as ImGui widgets follow PushFont.
    bool ui_font_active() const override { return !stack_.empty(); }
    void ui_measure(std::string_view text, float* w, float* h) override { measure(current(), text, w, h); }
    void ui_draw(const pengvin_overlay_t* s, float x, float y, std::string_view text, const UiColor& c) override
    {
        (void)draw(s, current(), x, y, text, c.r, c.g, c.b, c.a);
    }
    uint64_t ui_font_key() const override
    {
        return (generation_ << 32u) ^ static_cast<uint64_t>(reinterpret_cast<uintptr_t>(current()));
    }

private:
    struct Entry {
        uint32_t handle = 0u;
        std::string path; // canonical, UTF-8
        float size_px = 0.0f;
    };

    void log(std::string_view msg) const
    {
        if (log_)
            log_(msg);
    }

    static std::vector<uint8_t> read_file(const std::string& path_utf8)
    {
        std::vector<uint8_t> bytes;
        const std::filesystem::path path(std::u8string(reinterpret_cast<const char8_t*>(path_utf8.data()),
                                                       path_utf8.size()));
        std::ifstream file(path, std::ios::binary);
        if (!file)
            return bytes;
        file.seekg(0, std::ios::end);
        const std::streamoff length = file.tellg();
        file.seekg(0, std::ios::beg);
        if (length <= 0 || static_cast<uint64_t>(length) > vise::core::kMaxFontFileBytes)
            return bytes;
        bytes.resize(static_cast<std::size_t>(length));
        file.read(reinterpret_cast<char*>(bytes.data()), length);
        if (!file)
            bytes.clear();
        return bytes;
    }

    using TextFonts = std::array<std::array<ImFont*, std::size(vise::core::kDrawTextSizesPx)>,
                                 vise::core::kTextWeightCount>;

    // baked_text_font: null unless the baked font is built and has every glyph of `text` from U+0020 up.
    ImFont* baked_text_font(std::size_t weight, float size_px, std::string_view text) const
    {
        ImFont* baked = text_fonts_[weight][vise::core::nearest_draw_text_size(size_px)];
        if (baked == nullptr || !baked->IsLoaded())
            return nullptr;
        const char* at = text.data();
        const char* const end = text.data() + text.size();
        while (at < end) {
            unsigned int c = 0u;
            const int used = ImTextCharFromUtf8(&c, at, end);
            if (used <= 0)
                break;
            at += used;
            if (c >= 0x20u && baked->FindGlyphNoFallback(static_cast<ImWchar>(c)) == nullptr)
                return nullptr;
        }
        return baked;
    }

    // The typeface's files, read once. Index 0..2 by weight; Liberation Sans fills Selawik's gaps (regular under
    // regular, bold under semibold and bold).
    struct Typeface {
        std::array<std::vector<uint8_t>, vise::core::kTextWeightCount> face;
        std::array<std::vector<uint8_t>, 2> fill; // regular, bold
        bool read = false;
    };

    void read_typeface()
    {
        if (typeface_.read)
            return;
        typeface_.read = true;
        std::filesystem::path dir;
        {
            std::lock_guard lock(mutex_);
            dir = typeface_dir_;
        }
        static constexpr const char* face_files[vise::core::kTextWeightCount] = {"selawk.ttf", "selawksb.ttf",
                                                                                 "selawkb.ttf"};
        static constexpr const char* fill_files[2] = {"LiberationSans-Regular.ttf", "LiberationSans-Bold.ttf"};
        const auto load = [&](const char* name) {
            const std::u8string p = (dir / name).u8string();
            std::vector<uint8_t> bytes = read_file(std::string(reinterpret_cast<const char*>(p.data()), p.size()));
            if (bytes.empty() || !vise::core::inspect_sfnt_font_header(std::span<const uint8_t>(bytes))) {
                log(std::string("default typeface: cannot read ") + reinterpret_cast<const char*>(p.c_str()) +
                    "; draw_text_px draws in PengVIn's text instead");
                bytes.clear();
            }
            return bytes;
        };
        for (std::size_t i = 0u; i < typeface_.face.size(); ++i)
            typeface_.face[i] = load(face_files[i]);
        for (std::size_t i = 0u; i < typeface_.fill.size(); ++i)
            typeface_.fill[i] = load(fill_files[i]);
    }

    // One font of the typeface: the weight's Selawik face with its Liberation fill merged under it.
    ImFont* add_typeface_font(ImFontAtlas& atlas, std::size_t weight, float size_px, float density,
                              const ImWchar* ranges)
    {
        std::vector<uint8_t>& face = typeface_.face[weight];
        if (face.empty())
            return nullptr;
        ImFontConfig cfg{};
        cfg.FontDataOwnedByAtlas = false; // typeface_ keeps the bytes
        cfg.RasterizerDensity = density;
        ImFont* font = atlas.AddFontFromMemoryTTF(face.data(), static_cast<int>(face.size()), size_px, &cfg, ranges);
        std::vector<uint8_t>& fill = typeface_.fill[weight == 0u ? 0u : 1u];
        if (font && !fill.empty()) {
            ImFontConfig merge{};
            merge.FontDataOwnedByAtlas = false;
            merge.MergeMode = true; // only glyphs the face doesn't have
            merge.RasterizerDensity = density;
            (void)atlas.AddFontFromMemoryTTF(fill.data(), static_cast<int>(fill.size()), size_px, &merge, ranges);
        }
        return font;
    }

    // add_crisp_default_font: the 16 px default font, then each wanted weight at every draw_text size. Pixel scale
    // 1: PengVIn's overlay is drawn in output pixels.
    void add_typeface(ImFontAtlas& atlas, uint32_t wanted, TextFonts& sized, ImFont*& fallback)
    {
        static constexpr ImWchar default_ranges[] = {
            0x0020, 0x024F, // Basic Latin + Latin Supplement + Latin Extended-A/B
            0x0400, 0x04FF, // Cyrillic
            0x2000, 0x206F, // General Punctuation
            0,
        };
        static constexpr ImWchar sized_ranges[] = {
            0x0020, 0x017F, // Basic Latin + Latin Supplement + Latin Extended-A
            0x2000, 0x206F, // General Punctuation
            0,
        };
        read_typeface();
        fallback = add_typeface_font(atlas, 0u, 16.0f, vise::core::scaled_font_density(2.0f, 1.0f), default_ranges);
        if (!fallback)
            return;
        for (std::size_t weight = 0u; weight < vise::core::kTextWeightCount; ++weight) {
            if ((wanted & (1u << weight)) == 0u)
                continue;
            for (std::size_t i = 0u; i < std::size(vise::core::kDrawTextSizesPx); ++i) {
                sized[weight][i] = add_typeface_font(atlas, weight, vise::core::kDrawTextSizesPx[i],
                                                     vise::core::scaled_font_density(1.0f, 1.0f), sized_ranges);
            }
        }
    }

    // rebuild_custom_fonts: every loaded font into one new atlas, then the atlas to a canvas.
    void rebuild(const pengvin_overlay_t* surface)
    {
        std::vector<Entry> entries;
        {
            std::lock_guard lock(mutex_);
            entries = entries_;
        }
        if (!surface->canvas_create || !surface->canvas_update || !surface->draw_mesh) {
            if (!missing_api_logged_) {
                missing_api_logged_ = true;
                log("custom fonts unavailable: PengVIn's overlay has no canvas_create/canvas_update/draw_mesh");
            }
            return;
        }
        auto atlas = std::make_unique<ImFontAtlas>();
        atlas->Flags |= ImFontAtlasFlags_NoMouseCursors | ImFontAtlasFlags_NoBakedLines;
        TextFonts text_fonts{};
        ImFont* default_font = nullptr;
        if (const uint32_t wanted = weights_wanted_.load(std::memory_order_acquire); wanted != 0u)
            add_typeface(*atlas, wanted, text_fonts, default_font);
        static constexpr ImWchar custom_ranges[] = {
            0x0020, 0x017F, // Basic Latin + Latin Supplement + Latin Extended-A
            0x2000, 0x206F, // General Punctuation
            0x20AC, 0x20AC, // Euro Sign
            0x2190, 0x2193, // Arrows
            0,
        };
        std::vector<ImFont*> fonts(entries.size(), nullptr);
        for (std::size_t i = 0u; i < entries.size(); ++i) {
            std::vector<uint8_t> bytes = read_file(entries[i].path);
            if (bytes.empty() || !vise::core::inspect_sfnt_font_header(std::span<const uint8_t>(bytes))) {
                log("load_font: " + entries[i].path + " is not a readable TrueType/OpenType font");
                continue;
            }
            void* owned = IM_ALLOC(bytes.size());
            if (!owned)
                continue;
            std::copy(bytes.begin(), bytes.end(), static_cast<uint8_t*>(owned));
            ImFontConfig cfg{};
            fonts[i] = atlas->AddFontFromMemoryTTF(owned, static_cast<int>(bytes.size()), entries[i].size_px, &cfg,
                                                   custom_ranges);
            if (!fonts[i])
                log("load_font: Dear ImGui refused " + entries[i].path);
        }
        unsigned char* pixels = nullptr;
        int w = 0, h = 0;
        if (!atlas->Build()) {
            log("custom fonts: the font atlas did not build");
            return;
        }
        for (ImFont*& f : fonts) {
            if (f && !f->IsLoaded())
                f = nullptr;
        }
        if (default_font && !default_font->IsLoaded())
            default_font = nullptr;
        atlas->GetTexDataAsRGBA32(&pixels, &w, &h);
        if (!pixels || w <= 0 || h <= 0)
            return;
        const uint32_t id = surface->canvas_create(surface->ctx, static_cast<uint32_t>(w), static_cast<uint32_t>(h));
        const uint32_t stride = static_cast<uint32_t>(w) * 4u;
        if (id == 0u ||
            surface->canvas_update(surface->ctx, id, pixels, static_cast<std::size_t>(h) * stride, stride) == 0) {
            if (id != 0u && surface->canvas_destroy)
                surface->canvas_destroy(surface->ctx, id);
            char msg[160];
            std::snprintf(msg, sizeof(msg),
                          "custom fonts: PengVIn refused the %dx%d font atlas canvas; loaded fonts draw in the "
                          "default font",
                          w, h);
            log(msg);
            return;
        }
        atlas->ClearTexData(); // the canvas has the pixels now
        if (canvas_ != 0u)
            retired_.push_back(canvas_);
        destroy_retired(surface);
        canvas_ = id;
        atlas_ = std::move(atlas);
        fonts_ = std::move(fonts);
        text_fonts_ = text_fonts;
        default_font_ = default_font;
        ++generation_;
        std::size_t ok = 0u;
        for (ImFont* f : fonts_)
            ok += f != nullptr ? 1u : 0u;
        char msg[160];
        std::snprintf(msg, sizeof(msg), "custom fonts: atlas %dx%d built with %zu of %zu fonts; text weights %#x",
                      w, h, ok, fonts_.size(),
                      default_font_ ? weights_wanted_.load(std::memory_order_acquire) : 0u);
        log(msg);
    }

    // Inside an overlay pass through the surface; without one through session.canvas_release on hosts that
    // have it. Older hosts keep the canvases owed until the next pass.
    void destroy_retired(const pengvin_overlay_t* surface)
    {
        if (retired_.empty())
            return;
        if (surface && surface->canvas_destroy) {
            for (const uint32_t id : retired_)
                surface->canvas_destroy(surface->ctx, id);
        } else if (const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(session)) {
            for (const uint32_t id : retired_)
                (void)host->session.canvas_release(host->session.ctx, id);
        } else {
            return;
        }
        retired_.clear();
    }

    LogFn log_;
    std::mutex mutex_; // entries_, typeface_dir_
    std::vector<Entry> entries_;
    std::filesystem::path typeface_dir_;
    std::atomic<bool> any_{false};
    std::atomic<bool> dirty_{false};
    std::atomic<uint32_t> weights_wanted_{0u}; // bit per VISE_TEXT_WEIGHT_*

    // Render thread only.
    std::unique_ptr<ImFontAtlas> atlas_;
    std::vector<ImFont*> fonts_; // by handle - 1
    TextFonts text_fonts_{};
    ImFont* default_font_ = nullptr;
    Typeface typeface_;
    std::vector<ImFont*> stack_;
    uint32_t canvas_ = 0u;
    std::vector<uint32_t> retired_;
    uint64_t generation_ = 0u;
    bool missing_api_logged_ = false;
    std::vector<pengvin_mesh_vertex_t> verts_;
    std::vector<uint32_t> indices_;
};

} // namespace vise::port
