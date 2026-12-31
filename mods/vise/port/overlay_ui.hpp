#pragma once

// Windows, buttons, checkboxes and sliders for VISE scripts, drawn on PengVIn's overlay surface.
//
// Windows VISE gives scripts Dear ImGui for this. PengVIn's overlay only draws shapes and text, so this is a small
// immediate-mode UI with the same rules: a widget's identity is its window plus its whole label (text from "##" on is
// not shown), a button fires when the press and the release are both on it, and a window keeps the place and size the
// player dragged it to. Everything here runs on the overlay's render thread.
//
// Stacking works like ImGui's: every draw call made during a frame is recorded, a window's into that window and the
// direct vise.ui.draw_* calls into the foreground list (where the Windows bridge puts them, inside a window or not),
// and end_frame draws the windows back to front by z-order, then the foreground. Pressing in a window raises it, and the
// pointer goes to the topmost window under it, which is the one drawn on top.
//
// Keyboard navigation (Tab, arrows, Enter, Space) only goes to a window the player clicked into, and only to that
// window's widgets; a click outside every window gives the keys back. A slider turns into a text field for typing its
// value on Ctrl+click, Enter or Tab, as ImGui's sliders do (ui_text_edit.hpp).

#include "ui_text_edit.hpp"

#include <pengvin_mod.h>

#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <functional>
#include <initializer_list>
#include <string>
#include <string_view>
#include <unordered_map>
#include <unordered_set>
#include <utility>
#include <vector>

namespace vise::port {

// Same values as VISE_LUAU_UI_WINDOW_* and VISE_LUAU_UI_COLOR_*.
inline constexpr uint32_t ui_window_no_title = 1u << 0u;
inline constexpr uint32_t ui_window_no_resize = 1u << 1u;
inline constexpr uint32_t ui_window_no_move = 1u << 2u;
inline constexpr uint32_t ui_window_no_bg = 1u << 3u;
inline constexpr uint32_t ui_window_auto_resize = 1u << 4u;

enum UiColorTarget : uint32_t {
    ui_color_window_bg = 0u,
    ui_color_text = 1u,
    ui_color_button = 2u,
    ui_color_button_hover = 3u,
    ui_color_border = 4u,
    ui_color_title_bg = 5u,
    ui_color_count = 6u,
};

struct UiColor {
    float r = 0.0f;
    float g = 0.0f;
    float b = 0.0f;
    float a = 0.0f;
};

// The pointer as one overlay frame sees it.
struct UiPointer {
    float x = 0.0f;
    float y = 0.0f;
    bool valid = false;   // the position is known
    bool down = false;    // the left button is held now
    bool pressed = false; // it went down since the last frame, even if it is up again
    float wheel = 0.0f;   // notches since the last frame, up is positive
};

// Edge-triggered navigation keys for one overlay frame.
struct UiKeys {
    bool tab = false;
    bool shift_tab = false;
    bool up = false;
    bool down = false;
    bool left = false;
    bool right = false;
    bool enter = false;
    bool space = false;
    // Only while a slider's text field is open (OverlayUi::text_editing).
    bool escape = false;
    bool home = false;
    bool end = false;
    bool del = false;
    bool select_all = false; // Ctrl+A
    // Held now.
    bool ctrl = false;
    bool shift = false;
    bool alt = false;
    // Characters typed since the last frame, only while a slider's text field is open. Backspace, Tab, Enter and
    // Escape come as U+0008, U+0009, U+000D and U+001B.
    std::array<uint32_t, 64> typed{};
    std::size_t typed_count = 0u;
};

// The host gives the pointer in pixels of the title's output. The overlay covers the whole window, where that
// output is scaled to fit and centred, so it can have another size and bars at the sides.
inline void output_to_overlay(UiPointer& pointer, float output_w, float output_h, float overlay_w, float overlay_h)
{
    if (!(output_w > 0.0f && output_h > 0.0f && overlay_w > 0.0f && overlay_h > 0.0f)) return;
    const float scale = std::min(overlay_w / output_w, overlay_h / output_h);
    pointer.x = (overlay_w - output_w * scale) * 0.5f + pointer.x * scale;
    pointer.y = (overlay_h - output_h * scale) * 0.5f + pointer.y * scale;
}

// Draw calls for one overlay frame, kept until end_frame puts them on the real surface in stacking order. Callers
// draw through surface(), a pengvin_overlay_t whose draw functions record and whose other functions (measure,
// canvas and image uploads) go straight to the real surface.
class DrawRecorder {
public:
    using LogFn = std::function<void(std::string_view)>;

    const pengvin_overlay_t* begin(const pengvin_overlay_t* real)
    {
        real_ = real;
        cmds_.clear();
        bytes_.clear();
        floats_.clear();
        verts_.clear();
        indices_.clear();
        layer_ = 0u;
        if (!real)
            return nullptr;
        // Only the part of the table the host filled in; later entries stay null.
        proxy_ = pengvin_overlay_t{};
        std::memcpy(&proxy_, real, std::min<std::size_t>(real->size, sizeof(proxy_)));
        const pengvin_overlay_t host = proxy_;
        real = &host;
        proxy_.size = static_cast<uint32_t>(sizeof(proxy_));
        proxy_.ctx = reinterpret_cast<uintptr_t>(this);
        // Draws record; a null entry stays null so callers still see what the host lacks.
        proxy_.rect = real->rect ? &rec_rect : nullptr;
        proxy_.outline = real->outline ? &rec_outline : nullptr;
        proxy_.line = real->line ? &rec_line : nullptr;
        proxy_.text = real->text ? &rec_text : nullptr;
        proxy_.image = real->image ? &rec_image : nullptr;
        proxy_.push_clip = real->push_clip ? &rec_push_clip : nullptr;
        proxy_.pop_clip = real->pop_clip ? &rec_pop_clip : nullptr;
        proxy_.canvas_draw = real->canvas_draw ? &rec_canvas_draw : nullptr;
        proxy_.image_add = real->image_add ? &rec_image_add : nullptr;
        proxy_.image_draw_memory = real->image_draw_memory ? &rec_image_draw_memory : nullptr;
        proxy_.canvas_draw_add = real->canvas_draw_add ? &rec_canvas_draw_add : nullptr;
        proxy_.circle = real->circle ? &rec_circle : nullptr;
        proxy_.triangle = real->triangle ? &rec_triangle : nullptr;
        proxy_.rect_gradient = real->rect_gradient ? &rec_rect_gradient : nullptr;
        proxy_.draw_mesh = real->draw_mesh ? &rec_draw_mesh : nullptr;
        // Everything else is not a draw.
        proxy_.measure = real->measure ? &pass_measure : nullptr;
        proxy_.canvas_create = real->canvas_create ? &pass_canvas_create : nullptr;
        proxy_.canvas_update = real->canvas_update ? &pass_canvas_update : nullptr;
        proxy_.canvas_destroy = real->canvas_destroy ? &pass_canvas_destroy : nullptr;
        proxy_.image_release = real->image_release ? &pass_image_release : nullptr;
        proxy_.image_load_memory = real->image_load_memory ? &pass_image_load_memory : nullptr;
        proxy_.image_release_memory = real->image_release_memory ? &pass_image_release_memory : nullptr;
        proxy_.canvas_update_rect = real->canvas_update_rect ? &pass_canvas_update_rect : nullptr;
        return &proxy_;
    }

    const pengvin_overlay_t* surface() const { return real_ ? &proxy_ : nullptr; }
    const pengvin_overlay_t* real() const { return real_; }

    // Draws from now on belong to this window (0: the foreground, above every window).
    void set_layer(uint64_t layer) { layer_ = layer; }
    uint64_t layer() const { return layer_; }

    // Draws every layer, lowest rank first, each in the order it was recorded; a layer's clip pushes and pops
    // stay balanced within it. rank(layer) gives the order.
    template <typename RankFn>
    void replay(RankFn&& rank)
    {
        if (!real_)
            return;
        layers_.clear();
        for (const Cmd& c : cmds_) {
            if (std::find(layers_.begin(), layers_.end(), c.layer) == layers_.end())
                layers_.push_back(c.layer);
        }
        std::stable_sort(layers_.begin(), layers_.end(),
                         [&](uint64_t a, uint64_t b) { return rank(a) < rank(b); });
        const bool one_layer = layers_.size() == 1u;
        for (const uint64_t layer : layers_) {
            uint32_t depth = 0u;
            for (const Cmd& c : cmds_) {
                if (one_layer || c.layer == layer)
                    play(c, depth);
            }
            for (; depth > 0u; --depth)
                real_->pop_clip(real_->ctx);
        }
    }

    void end()
    {
        real_ = nullptr;
        cmds_.clear();
    }

    void set_log(LogFn fn) { log_ = std::move(fn); }

private:
    enum Op : uint8_t {
        op_rect, op_outline, op_line, op_text, op_image, op_push_clip, op_pop_clip, op_canvas_draw, op_image_add,
        op_image_draw_memory, op_canvas_draw_add, op_circle, op_triangle, op_rect_gradient, op_draw_mesh,
    };

    struct Cmd {
        Op op = op_rect;
        uint64_t layer = 0u;
        float f[10] = {};
        uint32_t u = 0u;
        int32_t i = 0;
        uint64_t key = 0u;
        std::size_t off = 0u;
        std::size_t len = 0u;
        std::size_t off2 = 0u;
        std::size_t len2 = 0u;
    };

    static DrawRecorder& self(uintptr_t ctx) { return *reinterpret_cast<DrawRecorder*>(ctx); }

    Cmd& add(Op op, std::initializer_list<float> f)
    {
        Cmd& c = cmds_.emplace_back();
        c.op = op;
        c.layer = layer_;
        std::size_t n = 0u;
        for (const float v : f)
            c.f[n++] = v;
        return c;
    }

    void keep_bytes(Cmd& c, pengvin_utf8_t s)
    {
        c.off = bytes_.size();
        c.len = s.data ? s.len : 0u;
        if (c.len)
            bytes_.insert(bytes_.end(), s.data, s.data + s.len);
    }

    pengvin_utf8_t bytes(const Cmd& c) const { return pengvin_utf8_t{bytes_.data() + c.off, c.len}; }

    void play(const Cmd& c, uint32_t& depth)
    {
        const pengvin_overlay_t& s = *real_;
        const float* f = c.f;
        switch (c.op) {
        case op_rect: s.rect(s.ctx, f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7], f[8]); break;
        case op_outline: s.outline(s.ctx, f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7], f[8], f[9]); break;
        case op_line: s.line(s.ctx, f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7], f[8]); break;
        case op_text: s.text(s.ctx, f[0], f[1], bytes(c), f[2], f[3], f[4], f[5], f[6], c.i); break;
        case op_image:
            if (s.image(s.ctx, bytes(c), f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7]) == 0)
                image_failed(c);
            break;
        case op_image_add:
            if (s.image_add(s.ctx, bytes(c), f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7]) == 0)
                image_failed(c);
            break;
        case op_push_clip:
            s.push_clip(s.ctx, f[0], f[1], f[2], f[3]);
            ++depth;
            break;
        case op_pop_clip:
            if (depth > 0u) {
                s.pop_clip(s.ctx);
                --depth;
            }
            break;
        case op_canvas_draw: (void)s.canvas_draw(s.ctx, c.u, f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7]); break;
        case op_canvas_draw_add:
            (void)s.canvas_draw_add(s.ctx, c.u, f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7]);
            break;
        case op_image_draw_memory:
            (void)s.image_draw_memory(s.ctx, c.key, f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7], c.i);
            break;
        case op_circle: s.circle(s.ctx, f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7]); break;
        case op_triangle: s.triangle(s.ctx, f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7], f[8], f[9]); break;
        case op_rect_gradient:
            s.rect_gradient(s.ctx, f[0], f[1], f[2], f[3],
                            reinterpret_cast<const float(*)[4]>(floats_.data() + c.off));
            break;
        case op_draw_mesh:
            s.draw_mesh(s.ctx, c.u, verts_.data() + c.off, c.len, indices_.data() + c.off2, c.len2);
            break;
        }
    }

    // The bridge already checked the file is there; a picture the host still can't draw is said once.
    void image_failed(const Cmd& c)
    {
        if (!log_ || failed_images_.size() >= 64u)
            return;
        std::string path(reinterpret_cast<const char*>(bytes_.data() + c.off), c.len);
        if (failed_images_.insert(path).second)
            log_("draw_image: PengVIn could not draw " + path);
    }

    static void rec_rect(uintptr_t ctx, float x, float y, float w, float h, float r, float g, float b, float a,
                         float round)
    {
        self(ctx).add(op_rect, {x, y, w, h, r, g, b, a, round});
    }
    static void rec_outline(uintptr_t ctx, float x, float y, float w, float h, float r, float g, float b, float a,
                            float round, float thick)
    {
        self(ctx).add(op_outline, {x, y, w, h, r, g, b, a, round, thick});
    }
    static void rec_line(uintptr_t ctx, float x1, float y1, float x2, float y2, float r, float g, float b, float a,
                         float thick)
    {
        self(ctx).add(op_line, {x1, y1, x2, y2, r, g, b, a, thick});
    }
    static void rec_text(uintptr_t ctx, float x, float y, pengvin_utf8_t text, float scale, float r, float g, float b,
                         float a, int32_t align)
    {
        DrawRecorder& me = self(ctx);
        Cmd& c = me.add(op_text, {x, y, scale, r, g, b, a});
        c.i = align;
        me.keep_bytes(c, text);
    }
    static int32_t rec_image(uintptr_t ctx, pengvin_utf8_t path, float x, float y, float w, float h, float r, float g,
                             float b, float a)
    {
        DrawRecorder& me = self(ctx);
        me.keep_bytes(me.add(op_image, {x, y, w, h, r, g, b, a}), path);
        return 1;
    }
    static int32_t rec_image_add(uintptr_t ctx, pengvin_utf8_t path, float x, float y, float w, float h, float r,
                                 float g, float b, float a)
    {
        DrawRecorder& me = self(ctx);
        me.keep_bytes(me.add(op_image_add, {x, y, w, h, r, g, b, a}), path);
        return 1;
    }
    static void rec_push_clip(uintptr_t ctx, float x, float y, float w, float h)
    {
        self(ctx).add(op_push_clip, {x, y, w, h});
    }
    static void rec_pop_clip(uintptr_t ctx) { self(ctx).add(op_pop_clip, {}); }
    static int32_t rec_canvas_draw(uintptr_t ctx, uint32_t id, float x, float y, float w, float h, float r, float g,
                                   float b, float a)
    {
        if (id == 0u)
            return 0;
        self(ctx).add(op_canvas_draw, {x, y, w, h, r, g, b, a}).u = id;
        return 1;
    }
    static int32_t rec_canvas_draw_add(uintptr_t ctx, uint32_t id, float x, float y, float w, float h, float r,
                                       float g, float b, float a)
    {
        if (id == 0u)
            return 0;
        self(ctx).add(op_canvas_draw_add, {x, y, w, h, r, g, b, a}).u = id;
        return 1;
    }
    static int32_t rec_image_draw_memory(uintptr_t ctx, uint64_t key, float x, float y, float w, float h, float r,
                                         float g, float b, float a, int32_t additive)
    {
        Cmd& c = self(ctx).add(op_image_draw_memory, {x, y, w, h, r, g, b, a});
        c.key = key;
        c.i = additive;
        return 1;
    }
    static void rec_circle(uintptr_t ctx, float cx, float cy, float radius, float r, float g, float b, float a,
                           float thick)
    {
        self(ctx).add(op_circle, {cx, cy, radius, r, g, b, a, thick});
    }
    static void rec_triangle(uintptr_t ctx, float x0, float y0, float x1, float y1, float x2, float y2, float r,
                             float g, float b, float a)
    {
        self(ctx).add(op_triangle, {x0, y0, x1, y1, x2, y2, r, g, b, a});
    }
    static void rec_rect_gradient(uintptr_t ctx, float x, float y, float w, float h, const float (*corners)[4])
    {
        if (!corners)
            return;
        DrawRecorder& me = self(ctx);
        Cmd& c = me.add(op_rect_gradient, {x, y, w, h});
        c.off = me.floats_.size();
        for (int i = 0; i < 4; ++i)
            me.floats_.insert(me.floats_.end(), corners[i], corners[i] + 4);
    }
    static void rec_draw_mesh(uintptr_t ctx, uint32_t canvas, const pengvin_mesh_vertex_t* v, std::size_t nv,
                              const uint32_t* idx, std::size_t ni)
    {
        if (!v || !idx || nv == 0u || ni == 0u)
            return;
        DrawRecorder& me = self(ctx);
        Cmd& c = me.add(op_draw_mesh, {});
        c.u = canvas;
        c.off = me.verts_.size();
        c.len = nv;
        c.off2 = me.indices_.size();
        c.len2 = ni;
        me.verts_.insert(me.verts_.end(), v, v + nv);
        me.indices_.insert(me.indices_.end(), idx, idx + ni);
    }

    static void pass_measure(uintptr_t ctx, pengvin_utf8_t text, float scale, float* w, float* h)
    {
        const pengvin_overlay_t& s = *self(ctx).real_;
        s.measure(s.ctx, text, scale, w, h);
    }
    static uint32_t pass_canvas_create(uintptr_t ctx, uint32_t w, uint32_t h)
    {
        const pengvin_overlay_t& s = *self(ctx).real_;
        return s.canvas_create(s.ctx, w, h);
    }
    static int32_t pass_canvas_update(uintptr_t ctx, uint32_t id, const uint8_t* rgba, std::size_t len,
                                      uint32_t stride)
    {
        const pengvin_overlay_t& s = *self(ctx).real_;
        return s.canvas_update(s.ctx, id, rgba, len, stride);
    }
    static void pass_canvas_destroy(uintptr_t ctx, uint32_t id)
    {
        const pengvin_overlay_t& s = *self(ctx).real_;
        s.canvas_destroy(s.ctx, id);
    }
    static int32_t pass_image_release(uintptr_t ctx, pengvin_utf8_t path)
    {
        const pengvin_overlay_t& s = *self(ctx).real_;
        return s.image_release(s.ctx, path);
    }
    static int32_t pass_image_load_memory(uintptr_t ctx, uint64_t key, const uint8_t* bytes, std::size_t len,
                                          uint32_t* w, uint32_t* h)
    {
        const pengvin_overlay_t& s = *self(ctx).real_;
        return s.image_load_memory(s.ctx, key, bytes, len, w, h);
    }
    static int32_t pass_image_release_memory(uintptr_t ctx, uint64_t key)
    {
        const pengvin_overlay_t& s = *self(ctx).real_;
        return s.image_release_memory(s.ctx, key);
    }
    static int32_t pass_canvas_update_rect(uintptr_t ctx, uint32_t id, uint32_t x, uint32_t y, uint32_t w,
                                           uint32_t h, const uint8_t* rgba, std::size_t len, uint32_t stride)
    {
        const pengvin_overlay_t& s = *self(ctx).real_;
        return s.canvas_update_rect(s.ctx, id, x, y, w, h, rgba, len, stride);
    }

    const pengvin_overlay_t* real_ = nullptr;
    pengvin_overlay_t proxy_{};
    uint64_t layer_ = 0u;
    std::vector<Cmd> cmds_;
    std::vector<uint8_t> bytes_;
    std::vector<float> floats_;
    std::vector<pengvin_mesh_vertex_t> verts_;
    std::vector<uint32_t> indices_;
    std::vector<uint64_t> layers_;
    std::unordered_set<std::string> failed_images_;
    LogFn log_;
};

// Text in the font a script pushed (vise.ui.push_font), for widget labels; ImGui widgets follow PushFont.
class UiFontHook {
public:
    virtual ~UiFontHook() = default;
    virtual bool ui_font_active() const = 0;
    virtual void ui_measure(std::string_view text, float* w, float* h) = 0;
    virtual void ui_draw(const pengvin_overlay_t* s, float x, float y, std::string_view text, const UiColor& c) = 0;
    // Changes whenever the current font or its metrics change.
    virtual uint64_t ui_font_key() const = 0;
};

class OverlayUi {
public:
    // `interactive` false: windows are drawn but nothing reacts to the pointer or keys. Returns the surface to draw
    // on until end_frame (the recording one), or null without a surface.
    const pengvin_overlay_t* begin_frame(const pengvin_overlay_t* surface, const UiPointer& pointer, bool interactive,
                                         const UiKeys& keys = {})
    {
        surface_ = recorder_.begin(surface);
        if (surface && (surface->width != surface_w_ || surface->height != surface_h_)) {
            surface_w_ = surface->width;
            surface_h_ = surface->height;
            line_heights_.clear();
        }
        pointer_ = pointer;
        interactive_ = interactive && pointer.valid;
        widget_drawn_ = false;
        implicit_window_open_ = false;
        colors_ = default_colors();
        color_stack_.clear();
        layouts_.clear();
        focus_order_.clear();
        ++frame_;

        // The topmost window (highest z) under the pointer; end_frame draws in the same order.
        hovered_window_ = 0u;
        uint64_t best_z = 0u;
        for (const uint64_t id : last_order_) {
            const auto it = windows_.find(id);
            if (it == windows_.end())
                continue;
            const Window& w = it->second;
            const float hit_h = w.collapsed ? title_height : w.h;
            if (inside(w.x, w.y, w.w, hit_h) && (hovered_window_ == 0u || w.z > best_z)) {
                hovered_window_ = id;
                best_z = w.z;
            }
        }
        // Pressing in a window raises it and gives it the keyboard; pressing outside every window takes the
        // keyboard away again.
        if (!interactive) {
            focused_window_ = 0u;
        } else if (interactive_ && pointer_.pressed) {
            if (hovered_window_ != 0u) {
                windows_[hovered_window_].z = ++z_counter_;
                if (focused_window_ != hovered_window_) {
                    focused_widget_ = 0u;
                    last_focus_order_.clear();
                }
                focused_window_ = hovered_window_;
            } else {
                focused_window_ = 0u;
                focused_widget_ = 0u;
            }
        }
        keys_active_ = interactive && focused_window_ != 0u;
        keys_ = keys_active_ ? keys : UiKeys{};
        // Advance keyboard focus using the previous frame's focus order before widgets render.
        tabbed_ = false;
        if (keys_active_ && !last_focus_order_.empty()) {
            const int delta = (keys_.tab || keys_.down) ? 1 : (keys_.shift_tab || keys_.up) ? -1 : 0;
            if (delta != 0) {
                // Tabbing (not the arrows) also opens a slider's text field, as ImGui's tabbing activates inputable
                // items.
                tabbed_ = keys_.tab || keys_.shift_tab;
                const auto it = std::find(last_focus_order_.begin(), last_focus_order_.end(), focused_widget_);
                if (it == last_focus_order_.end()) {
                    focused_widget_ = delta > 0 ? last_focus_order_.front() : last_focus_order_.back();
                } else {
                    const std::ptrdiff_t n = static_cast<std::ptrdiff_t>(last_focus_order_.size());
                    const std::ptrdiff_t idx = (std::distance(last_focus_order_.begin(), it) + delta + n) % n;
                    focused_widget_ = last_focus_order_[static_cast<std::size_t>(idx)];
                }
            }
        }
        order_.clear();
        if (!interactive_)
            active_ = 0u;
        return surface_;
    }

    // Draws the frame (windows back to front, then the foreground). True when a widget that takes clicks was drawn,
    // so the pointer is wanted.
    bool end_frame()
    {
        if (surface_) {
            unwind(0u);
            implicit_window_open_ = false;
        }
        layouts_.clear();
        recorder_.set_layer(0u);
        recorder_.replay([this](uint64_t layer) -> uint64_t {
            if (layer == 0u)
                return ~0ull; // the foreground goes over every window
            const auto it = windows_.find(layer);
            return it == windows_.end() ? 0u : it->second.z;
        });
        recorder_.end();
        if (!pointer_.down)
            active_ = 0u;
        last_order_ = order_;
        last_focus_order_ = focus_order_;
        if (focused_widget_ != 0u &&
            std::find(focus_order_.begin(), focus_order_.end(), focused_widget_) == focus_order_.end()) {
            focused_widget_ = 0u;
        }
        // A text field whose slider wasn't drawn this frame closes, as ImGui drops an active item that isn't
        // submitted.
        if (edit_id_ != 0u && edit_frame_ != frame_)
            edit_id_ = 0u;
        // A window that wasn't drawn this frame can't keep the keyboard.
        if (focused_window_ != 0u) {
            const auto it = windows_.find(focused_window_);
            if (it == windows_.end() || it->second.frame != frame_)
                focused_window_ = 0u;
        }
        if (windows_.size() > max_windows) {
            for (auto it = windows_.begin(); it != windows_.end();)
                it = it->second.frame == frame_ ? std::next(it) : windows_.erase(it);
        }
        surface_ = nullptr;
        return widget_drawn_;
    }

    // A script window the player clicked into has the navigation keys (Tab, arrows, Enter, Space); VISE Menu
    // leaves them alone meanwhile.
    bool keyboard_focus() const { return keys_active_ && focused_window_ != 0u; }

    // A slider's text field is open: typed characters, Escape, Home, End, Delete and Ctrl+A are wanted, and the
    // game should get no keyboard (ImGui's WantTextInput).
    bool text_editing() const { return edit_id_ != 0u; }

    // Whether the host gives typed text. Without it sliders don't open a text field nobody could type into.
    void set_text_input(bool on) { text_input_ = on; }

    // The window drawn on top of the others (highest z) among those drawn last frame; 0 for none.
    uint64_t top_window() const
    {
        uint64_t top = 0u, best = 0u;
        for (const uint64_t id : last_order_) {
            const auto it = windows_.find(id);
            if (it != windows_.end() && (top == 0u || it->second.z > best)) {
                top = id;
                best = it->second.z;
            }
        }
        return top;
    }

    static uint64_t window_id(std::string_view title) { return hash(title, fnv_offset); }

    // The Windows bridge's vise.ui.draw_* calls go to ImGui's foreground draw list, over every window, even when
    // made inside a window. Between these two, draws are recorded there. Returns what end_foreground restores.
    uint64_t begin_foreground()
    {
        const uint64_t prev = recorder_.layer();
        recorder_.set_layer(0u);
        return prev;
    }
    void end_foreground(uint64_t prev) { recorder_.set_layer(prev); }

    void set_font_hook(UiFontHook* hook) { font_hook_ = hook; }
    void set_log(DrawRecorder::LogFn fn) { recorder_.set_log(std::move(fn)); }

    bool begin_window(const char* title, float x, float y, float w, float h, uint32_t flags)
    {
        if (!surface_)
            return false;
        const std::string_view name = title && *title ? std::string_view(title) : std::string_view("VISE");
        const uint64_t id = hash(name, fnv_offset);
        auto [it, added] = windows_.try_emplace(id);
        Window& win = it->second;
        if (added)
            win.z = ++z_counter_;

        const float want_x = std::isfinite(x) && x >= 0.0f ? x : default_pos;
        const float want_y = std::isfinite(y) && y >= 0.0f ? y : default_pos;
        if (added || want_x != win.asked_x || want_y != win.asked_y) {
            win.x = win.asked_x = want_x;
            win.y = win.asked_y = want_y;
        }
        const bool auto_size = (flags & ui_window_auto_resize) != 0u;
        const bool auto_height = auto_size || !std::isfinite(h) || h <= 0.0f;
        const bool can_resize = !auto_size && (flags & ui_window_no_resize) == 0u;
        const bool has_title = (flags & ui_window_no_title) == 0u;
        if (!has_title)
            win.collapsed = false;

        const float want_w = std::isfinite(w) && w > 0.0f ? w : default_width;
        const float want_h = !auto_height ? h : (win.content_h > 0.0f ? win.content_h : default_height);
        if (added || want_w != win.asked_w || !win.user_resized) {
            win.w = want_w;
            win.asked_w = want_w;
        }
        if (auto_size && win.content_w > 0.0f)
            win.w = std::max(win.content_w, min_width);
        if (auto_height) {
            win.h = win.content_h > 0.0f ? win.content_h : default_height;
        } else if (added || want_h != win.asked_h || !win.user_resized) {
            win.h = want_h;
            win.asked_h = want_h;
        }

        const uint64_t move_id = hash("#move", id);
        if (active_ == move_id) {
            if (pointer_.down) {
                win.x = pointer_.x - drag_x_;
                win.y = pointer_.y - drag_y_;
                win.x = std::clamp(win.x, std::min(0.0f, keep_visible - win.w),
                                   std::max(0.0f, surface_->width - keep_visible));
                win.y = std::clamp(win.y, 0.0f, std::max(0.0f, surface_->height - keep_visible));
            } else {
                active_ = 0u;
            }
        }

        const uint64_t resize_id = hash("#resize", id);
        if (active_ == resize_id) {
            if (pointer_.down && can_resize && !win.collapsed) {
                const float max_w = std::max(min_width, surface_->width - win.x);
                const float max_h = std::max(min_height, surface_->height - win.y);
                win.w = std::clamp(resize_start_w_ + (pointer_.x - drag_x_), min_width, max_w);
                if (!auto_height)
                    win.h = std::clamp(resize_start_h_ + (pointer_.y - drag_y_), min_height, max_h);
                win.user_resized = true;
            } else {
                active_ = 0u;
            }
        }

        win.frame = frame_;
        order_.push_back(id);
        recorder_.set_layer(id);

        // Collapse button on the left of the title bar.
        if (has_title) {
            const float cb_x = win.x + 6.0f;
            const float cb_y = win.y + 4.0f;
            const float cb_w = 20.0f;
            const float cb_h = title_height - 8.0f;
            const uint64_t collapse_id = hash("#collapse", id);
            widget_drawn_ = true;
            if (interactive_ && hovered_window_ == id && inside(cb_x, cb_y, cb_w, cb_h)) {
                if (pointer_.pressed && active_ == 0u)
                    active_ = collapse_id;
            }
            if (active_ == collapse_id && !pointer_.down) {
                if (inside(cb_x, cb_y, cb_w, cb_h))
                    win.collapsed = !win.collapsed;
                active_ = released;
            }
        }

        const float draw_h = win.collapsed ? title_height : win.h;

        Layout lay{};
        lay.win = &win;
        lay.id = id;
        lay.flags = flags;
        lay.auto_size = auto_size;
        lay.auto_height = auto_height;
        lay.can_resize = can_resize;
        lay.collapsed = win.collapsed;
        lay.left = win.x + padding;
        lay.top = win.y + padding;
        lay.widest = win.x;

        if ((flags & ui_window_no_bg) == 0u) {
            fill(win.x, win.y, win.w, draw_h, colors_[ui_color_window_bg], rounding);
            if (has_title)
                fill(win.x, win.y, win.w, title_height, colors_[ui_color_title_bg], rounding);
            const UiColor border = colors_[ui_color_border];
            if (border.a > 0.0f && surface_->outline) {
                surface_->outline(surface_->ctx, win.x, win.y, win.w, draw_h, border.r, border.g, border.b, border.a,
                                  rounding, 1.0f);
            }
        }
        if (has_title) {
            const std::string_view shown = visible_part(name);
            const float title_y = centered_text_y(win.y, title_height, 1.0f);
            print(win.x + 10.0f, title_y, win.collapsed ? ">" : "v", 0.9f);
            print(lay.left + collapse_indent, title_y, shown, 1.0f);
            lay.widest = std::max(lay.widest, lay.left + collapse_indent + width_of(shown, 1.0f));
            lay.top = win.y + title_height + 6.0f;
        }

        lay.view_bottom = auto_height ? surface_->height + win.h : win.y + win.h;
        lay.has_scrollbar = !auto_height && !win.collapsed && win.content_h > win.h + 1.0f;
        lay.content_w_limit = win.w - 2.0f * padding - (lay.has_scrollbar ? (scrollbar_width + 4.0f) : 0.0f);

        if (auto_height || win.collapsed) {
            if (auto_height)
                win.scroll = 0.0f;
        } else {
            const float room = std::max(0.0f, win.content_h - win.h);
            if (interactive_ && hovered_window_ == id && active_ == 0u)
                win.scroll -= pointer_.wheel * scroll_step;
            win.scroll = std::clamp(win.scroll, 0.0f, room);
        }
        lay.next_y = lay.top - win.scroll;
        layouts_.push_back(lay);
        return !win.collapsed;
    }

    void end_window()
    {
        if (layouts_.empty() || !surface_)
            return;
        const Layout lay = layouts_.back();
        layouts_.pop_back();
        Window& win = *lay.win;

        if (!lay.collapsed) {
            win.content_h = lay.next_y + win.scroll - win.y + padding;
            win.content_w = lay.widest - win.x + padding;

            // Scrollbar rendering and dragging.
            if (lay.has_scrollbar) {
                const float track_x = win.x + win.w - scrollbar_width - 3.0f;
                const float track_y = lay.top;
                const float track_h = std::max(1.0f, lay.view_bottom - lay.top - (lay.can_resize ? resize_grip : 4.0f));
                const float room = std::max(1.0f, win.content_h - win.h);
                const float visible_ratio = std::clamp(win.h / win.content_h, 0.05f, 1.0f);
                const float thumb_h = std::max(20.0f, track_h * visible_ratio);
                const float travel = std::max(1.0f, track_h - thumb_h);
                const float scroll_t = std::clamp(win.scroll / room, 0.0f, 1.0f);
                const float thumb_y = track_y + scroll_t * travel;

                const uint64_t sb_id = hash("#scroll", lay.id);
                const bool over_track = interactive_ && hovered_window_ == lay.id &&
                                        inside(track_x - 2.0f, track_y, scrollbar_width + 4.0f, track_h);
                if (over_track && pointer_.pressed && active_ == 0u) {
                    active_ = sb_id;
                    if (pointer_.y >= thumb_y && pointer_.y < thumb_y + thumb_h) {
                        scroll_grab_offset_ = pointer_.y - thumb_y;
                    } else {
                        scroll_grab_offset_ = thumb_h * 0.5f;
                    }
                }
                if (active_ == sb_id) {
                    if (pointer_.down) {
                        const float new_thumb_y = std::clamp(pointer_.y - scroll_grab_offset_, track_y, track_y + travel);
                        win.scroll = ((new_thumb_y - track_y) / travel) * room;
                    } else {
                        active_ = released;
                    }
                }
                const float draw_t = std::clamp(win.scroll / room, 0.0f, 1.0f);
                const float draw_thumb_y = track_y + draw_t * travel;
                fill(track_x, track_y, scrollbar_width, track_h, {0.15f, 0.18f, 0.24f, 0.55f}, 4.0f);
                const UiColor thumb_col = (active_ == sb_id || over_track)
                    ? colors_[ui_color_button_hover] : colors_[ui_color_button];
                fill(track_x, draw_thumb_y, scrollbar_width, thumb_h, thumb_col, 4.0f);
            }

            // Bottom-right resize grip when resizable.
            if (lay.can_resize) {
                const float gx = win.x + win.w - resize_grip;
                const float gy = win.y + win.h - resize_grip;
                const bool over_grip = interactive_ && hovered_window_ == lay.id &&
                                       inside(gx, gy, resize_grip, resize_grip);
                if (over_grip && pointer_.pressed && pointer_.down && active_ == 0u) {
                    active_ = hash("#resize", lay.id);
                    drag_x_ = pointer_.x;
                    drag_y_ = pointer_.y;
                    resize_start_w_ = win.w;
                    resize_start_h_ = win.h;
                }
                if (surface_->line) {
                    const UiColor c = (over_grip || active_ == hash("#resize", lay.id))
                        ? colors_[ui_color_text] : colors_[ui_color_border];
                    const float a = std::max(c.a, 0.5f);
                    surface_->line(surface_->ctx, win.x + win.w - 4.0f, win.y + win.h - 10.0f,
                                   win.x + win.w - 10.0f, win.y + win.h - 4.0f, c.r, c.g, c.b, a, 1.5f);
                    surface_->line(surface_->ctx, win.x + win.w - 4.0f, win.y + win.h - 6.0f,
                                   win.x + win.w - 6.0f, win.y + win.h - 4.0f, c.r, c.g, c.b, a, 1.5f);
                }
            }
        }

        // A press no widget took drags the window, from its title or any empty place.
        if (interactive_ && pointer_.pressed && pointer_.down && active_ == 0u && hovered_window_ == lay.id &&
            (lay.flags & ui_window_no_move) == 0u) {
            active_ = hash("#move", lay.id);
            drag_x_ = pointer_.x - win.x;
            drag_y_ = pointer_.y - win.y;
        }
        // Back to the window this one was begun in, or the foreground.
        recorder_.set_layer(layouts_.empty() ? 0u : layouts_.back().id);
    }

    // Ends windows until only `depth` of them are open.
    void unwind(std::size_t depth)
    {
        while (surface_ && layouts_.size() > depth)
            end_window();
    }

    void text(std::string_view value)
    {
        if (!surface_)
            return;
        ensure_window();
        for (;;) {
            const std::size_t end = value.find('\n');
            const std::string_view line = value.substr(0u, end);
            const Box box = place(width_of(line, text_scale), text_height);
            if (clip_begin(box)) {
                print(box.x, centered_text_y(box.y, text_height, text_scale), line, text_scale);
                clip_end();
            }
            if (end == std::string_view::npos)
                return;
            value.remove_prefix(end + 1u);
        }
    }

    bool button(std::string_view label)
    {
        if (!surface_)
            return false;
        ensure_window();
        const std::string_view shown = visible_part(label);
        const float text_w = width_of(shown, text_scale);
        const Box box = place(text_w + 20.0f, widget_height);
        const Reaction now = react(label, box);
        const bool activated = now.clicked || (now.focused && (keys_.enter || keys_.space));
        if (clip_begin(box)) {
            UiColor color = colors_[now.hovered || now.held ? ui_color_button_hover : ui_color_button];
            if (now.held && now.hovered)
                color.a = std::min(1.0f, color.a * 1.15f);
            fill(box.x, box.y, box.w, face_height, color, 4.0f);
            if (now.focused)
                draw_focus_ring(box.x, box.y, box.w, face_height, 4.0f);
            print(box.x + 10.0f, centered_text_y(box.y, face_height, text_scale), shown, text_scale);
            clip_end();
        }
        return activated;
    }

    // Flips `checked` and returns true when clicked or activated via keyboard.
    bool checkbox(std::string_view label, bool& checked)
    {
        if (!surface_)
            return false;
        ensure_window();
        const std::string_view shown = visible_part(label);
        const float text_w = width_of(shown, text_scale);
        const Box box = place(box_size + (shown.empty() ? 0.0f : 8.0f + text_w), widget_height);
        const Reaction now = react(label, box);
        const bool toggled = now.clicked || (now.focused && (keys_.enter || keys_.space));
        if (toggled)
            checked = !checked;
        if (clip_begin(box)) {
            const float top = box.y + (face_height - box_size) * 0.5f;
            fill(box.x, top, box_size, box_size, colors_[now.hovered ? ui_color_button_hover : ui_color_button], 3.0f);
            if (now.focused)
                draw_focus_ring(box.x, top, box_size, box_size, 3.0f);
            if (checked && surface_->line) {
                const UiColor c = colors_[ui_color_text];
                surface_->line(surface_->ctx, box.x + 4.0f, top + 9.0f, box.x + 7.5f, top + 13.0f, c.r, c.g, c.b, c.a,
                               2.0f);
                surface_->line(surface_->ctx, box.x + 7.5f, top + 13.0f, box.x + 14.0f, top + 5.0f, c.r, c.g, c.b,
                               c.a, 2.0f);
            }
            print(box.x + box_size + 8.0f, centered_text_y(box.y, face_height, text_scale), shown, text_scale);
            clip_end();
        }
        return toggled;
    }

    // ImGui::SliderFloat(label, &value, min_v, max_v): format "%.3f", no flags.
    bool slider(std::string_view label, float& value, float min_v, float max_v)
    {
        char shown[64];
        double v = static_cast<double>(value);
        std::snprintf(shown, sizeof(shown), "%.3f", v);
        double dragged = 0.0;
        if (!slide(label, v, static_cast<double>(min_v), static_cast<double>(max_v), shown, false, dragged))
            return false;
        const float next = static_cast<float>(dragged);
        const bool changed = next != value;
        value = next;
        return changed;
    }

    // ImGui::SliderInt(label, &value, min_v, max_v): format "%d", no flags.
    bool slider(std::string_view label, int& value, int min_v, int max_v)
    {
        char shown[32];
        std::snprintf(shown, sizeof(shown), "%d", value);
        double dragged = 0.0;
        if (!slide(label, static_cast<double>(value), static_cast<double>(min_v), static_cast<double>(max_v), shown,
                   true, dragged))
            return false;
        const int next = static_cast<int>(std::lround(dragged));
        const bool changed = next != value;
        value = next;
        return changed;
    }

    void separator()
    {
        if (!surface_)
            return;
        ensure_window();
        Layout& lay = layouts_.back();
        lay.same_line = false;
        const Box box{lay.left, lay.next_y, lay.content_w_limit, 10.0f};
        lay.next_y += box.h;
        if (clip_begin(box)) {
            if (surface_->line) {
                surface_->line(surface_->ctx, box.x, box.y + 4.0f, box.x + box.w, box.y + 4.0f, 0.4f, 0.45f, 0.52f,
                               0.6f, 1.0f);
            }
            clip_end();
        }
    }

    void same_line()
    {
        if (!layouts_.empty())
            layouts_.back().same_line = layouts_.back().has_item;
    }

    void push_color(uint32_t target, UiColor color)
    {
        if (target >= ui_color_count || color_stack_.size() >= max_colors)
            return;
        color_stack_.emplace_back(target, colors_[target]);
        colors_[target] = color;
    }

    void pop_color(int count)
    {
        for (; count > 0 && !color_stack_.empty(); --count) {
            colors_[color_stack_.back().first] = color_stack_.back().second;
            color_stack_.pop_back();
        }
    }

private:
    static constexpr std::size_t max_windows = 256u;
    static constexpr std::size_t max_colors = 256u;
    static constexpr float default_pos = 40.0f;
    static constexpr float default_width = 360.0f;
    static constexpr float default_height = 280.0f;
    static constexpr float min_width = 80.0f;
    static constexpr float min_height = 60.0f;
    static constexpr float padding = 12.0f;
    static constexpr float title_height = 30.0f;
    static constexpr float collapse_indent = 16.0f;
    static constexpr float scrollbar_width = 10.0f;
    static constexpr float resize_grip = 14.0f;
    static constexpr float rounding = 6.0f;
    static constexpr float text_scale = 0.9f;
    static constexpr float text_height = 20.0f;
    static constexpr float widget_height = 28.0f; // with the gap below it
    static constexpr float face_height = 24.0f;
    static constexpr float box_size = 18.0f;
    static constexpr float item_gap = 8.0f;
    static constexpr float scroll_step = 40.0f;
    static constexpr float keep_visible = 40.0f;
    static constexpr uint64_t fnv_offset = 0xCBF29CE484222325ull;
    static constexpr const char* loose_window_title = "Debug##Default";
    static constexpr float loose_window_pos = 60.0f;
    static constexpr float loose_window_size = 400.0f;

    struct Window {
        float x = 0.0f;
        float y = 0.0f;
        float w = 0.0f;
        float h = 0.0f;
        float asked_x = 0.0f;
        float asked_y = 0.0f;
        float asked_w = 0.0f;
        float asked_h = 0.0f;
        bool user_resized = false;
        bool collapsed = false;
        float content_w = 0.0f; // as the last frame left it
        float content_h = 0.0f;
        float scroll = 0.0f;
        uint64_t z = 0u;
        uint64_t frame = 0u;
    };

    struct Layout {
        Window* win = nullptr;
        uint64_t id = 0u;
        uint32_t flags = 0u;
        bool auto_size = false;
        bool auto_height = false;
        bool can_resize = false;
        bool collapsed = false;
        bool has_scrollbar = false;
        bool same_line = false;
        bool has_item = false;
        float left = 0.0f;
        float top = 0.0f;         // of the scrolled part
        float view_bottom = 0.0f; // of the scrolled part
        float content_w_limit = 0.0f;
        float next_y = 0.0f;
        float widest = 0.0f;
        float item_right = 0.0f;
        float line_y = 0.0f;
        float line_h = 0.0f;
    };

    struct Box {
        float x = 0.0f;
        float y = 0.0f;
        float w = 0.0f;
        float h = 0.0f;
    };

    struct Reaction {
        uint64_t id = 0u;
        bool hovered = false;
        bool held = false;
        bool clicked = false;
        bool focused = false;
    };

    static std::array<UiColor, ui_color_count> default_colors()
    {
        return {{
            {0.06f, 0.07f, 0.10f, 0.85f},
            {0.92f, 0.94f, 0.96f, 1.0f},
            {0.18f, 0.24f, 0.36f, 0.95f},
            {0.27f, 0.38f, 0.58f, 1.0f},
            {0.35f, 0.40f, 0.50f, 0.35f},
            {0.10f, 0.13f, 0.20f, 0.95f},
        }};
    }

    static uint64_t hash(std::string_view text, uint64_t seed)
    {
        for (const char c : text) {
            seed ^= static_cast<uint8_t>(c);
            seed *= 0x100000001B3ull;
        }
        return seed == 0u ? 1u : seed; // 0 means none
    }

    static std::string_view visible_part(std::string_view label) { return label.substr(0u, label.find("##")); }

    static pengvin_utf8_t utf8(std::string_view text)
    {
        return pengvin_utf8_t{reinterpret_cast<const uint8_t*>(text.data()), text.size()};
    }

    // Widgets drawn outside any begin_window() go into ImGui's implicit window, "Debug##Default" (400 x 400 at
    // 60, 60, as NewFrame begins it), the same during normal play as with the menu open.
    void ensure_window()
    {
        if (!layouts_.empty() || !surface_)
            return;
        (void)begin_window(loose_window_title, loose_window_pos, loose_window_pos, loose_window_size,
                           loose_window_size, 0u);
        implicit_window_open_ = true;
    }

    bool inside(float x, float y, float w, float h) const
    {
        return pointer_.valid && pointer_.x >= x && pointer_.x < x + w && pointer_.y >= y && pointer_.y < y + h;
    }

    void fill(float x, float y, float w, float h, const UiColor& c, float round) const
    {
        if (surface_->rect && w > 0.0f && h > 0.0f)
            surface_->rect(surface_->ctx, x, y, w, h, c.r, c.g, c.b, c.a, round);
    }

    void draw_focus_ring(float x, float y, float w, float h, float round) const
    {
        if (surface_->outline && w > 0.0f && h > 0.0f) {
            const UiColor& c = colors_[ui_color_text];
            surface_->outline(surface_->ctx, x - 1.0f, y - 1.0f, w + 2.0f, h + 2.0f,
                              c.r, c.g, c.b, 0.85f, round, 1.5f);
        }
    }

    bool pushed_font() const { return font_hook_ && font_hook_->ui_font_active(); }

    // In the pushed font at its own size, else PengVIn's text at `scale`.
    void print(float x, float y, std::string_view value, float scale) const
    {
        if (value.empty())
            return;
        const UiColor& c = colors_[ui_color_text];
        if (pushed_font()) {
            font_hook_->ui_draw(surface_, x, y, value, c);
            return;
        }
        if (surface_->text)
            surface_->text(surface_->ctx, x, y, utf8(value), scale, c.r, c.g, c.b, c.a, 0);
    }

    float width_of(std::string_view value, float scale) const
    {
        float w = 0.0f;
        float h = 0.0f;
        if (value.empty())
            return 0.0f;
        if (pushed_font())
            font_hook_->ui_measure(value, &w, &h);
        else if (surface_->measure)
            surface_->measure(surface_->ctx, utf8(value), scale, &w, &h);
        return w;
    }

    // The height of a line of text, measured once per font and scale.
    float line_height(float scale)
    {
        const uint64_t key = pushed_font() ? font_hook_->ui_font_key() : 0u;
        for (const LineHeight& lh : line_heights_) {
            if (lh.key == key && lh.scale == scale)
                return lh.h;
        }
        float w = 0.0f;
        float h = 0.0f;
        if (pushed_font())
            font_hook_->ui_measure("Ag", &w, &h);
        else if (surface_->measure)
            surface_->measure(surface_->ctx, utf8("Ag"), scale, &w, &h);
        if (line_heights_.size() >= 32u)
            line_heights_.clear();
        line_heights_.push_back({key, scale, h});
        return h;
    }

    float centered_text_y(float top, float container_h, float scale)
    {
        const float h = line_height(scale);
        if (h > 0.0f && h < container_h)
            return top + (container_h - h) * 0.5f + 1.0f;
        return top + std::max(0.0f, (container_h - 14.0f * scale) * 0.5f + 1.0f);
    }

    Box place(float w, float h)
    {
        Layout& lay = layouts_.back();
        Box box{lay.left, lay.next_y, w, h};
        if (lay.same_line) {
            lay.line_h = std::max(lay.line_h, h);
            box.x = lay.item_right + item_gap;
            box.y = lay.line_y + (lay.line_h - h) * 0.5f;
        } else {
            lay.line_y = lay.next_y;
            lay.line_h = h;
        }
        lay.same_line = false;
        lay.has_item = true;
        lay.item_right = box.x + w;
        lay.next_y = lay.line_y + lay.line_h;
        lay.widest = std::max(lay.widest, lay.item_right);
        return box;
    }

    // False when the item is scrolled or cut off completely; otherwise clip_end must follow.
    bool clip_begin(const Box& box)
    {
        clipped_ = false;
        if (layouts_.empty())
            return true;
        const Layout& lay = layouts_.back();
        if (lay.collapsed || box.y + box.h <= lay.top || box.y >= lay.view_bottom)
            return false;
        const Window& win = *lay.win;
        const float clip_w = lay.has_scrollbar ? std::max(0.0f, win.w - scrollbar_width - 4.0f) : win.w;
        const bool cut = box.y < lay.top || box.y + box.h > lay.view_bottom || box.x + box.w > win.x + clip_w;
        if (cut && !lay.auto_size && surface_->push_clip && surface_->pop_clip) {
            surface_->push_clip(surface_->ctx, win.x, lay.top, clip_w, std::max(0.0f, lay.view_bottom - lay.top));
            clipped_ = true;
        }
        return true;
    }

    void clip_end()
    {
        if (clipped_)
            surface_->pop_clip(surface_->ctx);
        clipped_ = false;
    }

    Reaction react(std::string_view label, const Box& box)
    {
        Reaction out{};
        if (layouts_.empty())
            return out;
        widget_drawn_ = true;
        const Layout& lay = layouts_.back();
        if (lay.collapsed)
            return out;
        const uint64_t id = hash(label, lay.id);
        out.id = id;
        // Tab and the arrows only walk the widgets of the window that has the keyboard.
        if (keys_active_ && lay.id == focused_window_)
            focus_order_.push_back(id);
        out.focused = keys_active_ && lay.id == focused_window_ && focused_widget_ == id;
        if (!interactive_)
            return out;
        const Window& win = *lay.win;
        const float clip_right = win.x + (lay.has_scrollbar ? (win.w - scrollbar_width - 4.0f) : win.w);
        out.hovered = hovered_window_ == lay.id && (active_ == 0u || active_ == id) && pointer_.y >= lay.top &&
                      pointer_.y < lay.view_bottom && pointer_.x < clip_right &&
                      inside(box.x, box.y, box.w, face_height);
        if (out.hovered && pointer_.pressed && active_ == 0u) {
            active_ = id;
            focused_widget_ = id;
        }
        if (active_ != id)
            return out;
        out.held = true;
        if (!pointer_.down) {
            out.clicked = out.hovered;
            active_ = released; // nothing else may take the same press this frame
        }
        return out;
    }

    // Draws a slider; true when the player drags it, steps it with Left/Right keys or types into its text field.
    bool slide(std::string_view label, double value, double min_v, double max_v, const char* value_text,
               bool is_int, double& dragged)
    {
        if (!surface_)
            return false;
        ensure_window();
        const std::string_view shown = visible_part(label);
        const float label_w = width_of(shown, text_scale);
        float track = 200.0f;
        if (!layouts_.empty() && !layouts_.back().auto_size)
            track = std::max(60.0f, layouts_.back().content_w_limit * 0.6f);
        const Box all = place(track + (shown.empty() ? 0.0f : item_gap + label_w), widget_height);
        const Box bar{all.x, all.y, track, widget_height};
        const Reaction now = react(label, bar);

        // SliderScalar: Ctrl+click, Enter on the focused slider or tabbing to it turns it into a text field.
        bool opened = false;
        if (text_input_ && now.id != 0u && edit_id_ != now.id) {
            const bool ctrl_click = now.held && pointer_.pressed && keys_.ctrl;
            if (ctrl_click || (now.focused && (keys_.enter || tabbed_))) {
                if (ctrl_click)
                    active_ = released; // the press opens the field, it doesn't drag
                edit_id_ = now.id;
                edit_.reset(slider_value_text(value, is_int));
                edit_revert_ = edit_.utf8();
                edit_scroll_ = 0.0f;
                edit_mouse_ = false;
                edit_blink_reset();
                opened = true;
            }
        }
        if (edit_id_ != 0u && edit_id_ == now.id)
            return edit_field(now, all, bar, shown, value, is_int, opened, dragged);

        const double range = max_v - min_v;
        const bool usable = std::isfinite(range) && range != 0.0;
        bool moving = now.held && usable;
        if (moving) {
            const double t =
                std::clamp(static_cast<double>(pointer_.x - bar.x - 5.0f) / static_cast<double>(track - 10.0f), 0.0,
                           1.0);
            dragged = t >= 1.0 ? max_v : min_v + range * t;
            value = dragged;
        } else if (now.focused && usable && (keys_.left || keys_.right)) {
            // ImGui's keyboard tweak (SliderBehaviorT): 1% of the range for floats; for ints one step when the
            // range is within +-100, else 1% of it. Ctrl is slower (a tenth for floats, one step for ints),
            // Shift ten times faster.
            double step = !is_int                                  ? std::fabs(range) * 0.01
                          : (std::fabs(range) <= 100.0 || keys_.ctrl) ? 1.0
                                                                     : std::max(1.0, std::round(std::fabs(range) * 0.01));
            if (!is_int && keys_.ctrl)
                step *= 0.1;
            if (keys_.shift)
                step *= 10.0;
            const double dir = keys_.right ? 1.0 : -1.0;
            const double lo = std::min(min_v, max_v);
            const double hi = std::max(min_v, max_v);
            dragged = std::clamp(value + dir * step, lo, hi);
            value = dragged;
            moving = true;
        }
        // A float slider keeps what its format shows (RoundScalarWithFormatT; no NoRoundToFormat flag).
        if (moving && !is_int) {
            dragged = static_cast<double>(round_slider_float(static_cast<float>(dragged)));
            value = dragged;
        }
        if (clip_begin(all)) {
            const double t = usable && std::isfinite(value) ? std::clamp((value - min_v) / range, 0.0, 1.0) : 0.0;
            fill(bar.x, bar.y, track, face_height, colors_[ui_color_button], 4.0f);
            if (now.focused)
                draw_focus_ring(bar.x, bar.y, track, face_height, 4.0f);
            fill(bar.x + static_cast<float>(t) * (track - 10.0f), bar.y + 2.0f, 10.0f, face_height - 4.0f,
                 colors_[ui_color_button_hover], 3.0f);
            const std::string_view number(value_text);
            const float ty = centered_text_y(bar.y, face_height, text_scale);
            print(bar.x + std::max(4.0f, (track - width_of(number, text_scale)) * 0.5f), ty, number, text_scale);
            print(bar.x + track + item_gap, ty, shown, text_scale);
            clip_end();
        }
        return moving;
    }

    // TempInputScalar + InputTextEx for the open text field of the slider `now`. Each frame the text, when it
    // differs from the value in the slider's format, applies to the value if it parses; Enter and a click elsewhere
    // close the field, Escape closes it and puts the value back. `opened`: this frame opened it, so no keys yet
    // (ImGui's ActiveIdIsJustActivated).
    bool edit_field(const Reaction& now, const Box& all, const Box& bar, std::string_view shown, double value,
                    bool is_int, bool opened, double& dragged)
    {
        edit_frame_ = frame_;
        const float text_x = bar.x + edit_pad_x;
        const float visible_w = std::max(0.0f, bar.w - 2.0f * edit_pad_x);
        bool close = false;
        bool revert = false;
        bool input = false;
        // Another widget, window or nothing took the keyboard (Tab, the arrows, a click in another window).
        if (!keys_active_ || !now.focused)
            close = true;
        if (!close && !opened) {
            if (interactive_ && pointer_.pressed) {
                if (inside(bar.x, bar.y, bar.w, face_height)) {
                    edit_.click(edit_index_at(pointer_.x - text_x + edit_scroll_), keys_.shift);
                    edit_mouse_ = true;
                    input = true;
                } else {
                    close = true; // "Release focus when we click outside"
                }
            } else if (edit_mouse_ && pointer_.down) {
                edit_.drag(edit_index_at(pointer_.x - text_x + edit_scroll_));
            }
            if (!pointer_.down)
                edit_mouse_ = false;
        }
        if (!close && !opened) {
            // Characters first, as InputTextEx; Ctrl without Alt keeps them out. Tab, Enter and Escape come as keys.
            const bool ignore_chars = keys_.ctrl && !keys_.alt;
            for (std::size_t i = 0u; i < keys_.typed_count && i < keys_.typed.size(); ++i) {
                const uint32_t c = keys_.typed[i];
                if (c == 0x08u) {
                    edit_.backspace();
                    input = true;
                } else if (!ignore_chars && edit_.type(c)) {
                    input = true;
                }
            }
            // One key a frame, in InputTextEx's order.
            if (keys_.left) {
                edit_.left(keys_.shift);
            } else if (keys_.right) {
                edit_.right(keys_.shift);
            } else if (keys_.home) {
                edit_.home(keys_.shift);
            } else if (keys_.end) {
                edit_.end(keys_.shift);
            } else if (keys_.del) {
                edit_.del();
            } else if (keys_.enter) {
                close = true;
            } else if (keys_.escape) {
                close = revert = true;
            } else if (keys_.select_all) {
                edit_.select_all();
            }
            input = input || keys_.left || keys_.right || keys_.home || keys_.end || keys_.del || keys_.select_all;
        }
        if (input)
            edit_blink_reset();

        // Apply: the live text, or on Escape the text the field opened with, when the value shows otherwise.
        bool changed = false;
        const std::string current = slider_value_text(value, is_int);
        const std::string text = revert ? edit_revert_ : edit_.utf8();
        if (text != current) {
            double parsed = 0.0;
            if (parse_slider_value(text, is_int, parsed)) {
                dragged = parsed;
                changed = true;
            }
        }
        if (close)
            edit_id_ = 0u;

        if (clip_begin(all)) {
            fill(bar.x, bar.y, bar.w, face_height, colors_[ui_color_button], 4.0f);
            draw_focus_ring(bar.x, bar.y, bar.w, face_height, 4.0f);
            const float ty = centered_text_y(bar.y, face_height, text_scale);
            if (!close) {
                const float cursor_x = width_of(edit_.utf8(0u, edit_.cursor()), text_scale);
                // InputTextEx's horizontal scroll: a quarter of the width at a time.
                const float step = visible_w * 0.25f;
                if (cursor_x < edit_scroll_)
                    edit_scroll_ = std::trunc(std::max(0.0f, cursor_x - step));
                else if (cursor_x - visible_w >= edit_scroll_)
                    edit_scroll_ = std::trunc(cursor_x - visible_w + step);
                const bool clip = surface_->push_clip && surface_->pop_clip;
                if (clip)
                    surface_->push_clip(surface_->ctx, bar.x, bar.y, bar.w, face_height);
                const float lh = std::max(1.0f, line_height(text_scale));
                if (edit_.has_selection()) {
                    const float x0 = width_of(edit_.utf8(0u, edit_.sel_begin()), text_scale);
                    const float x1 = width_of(edit_.utf8(0u, edit_.sel_end()), text_scale);
                    // ImGuiCol_TextSelectedBg (dark style).
                    fill(text_x - edit_scroll_ + x0, ty, x1 - x0, lh, UiColor{0.26f, 0.59f, 0.98f, 0.35f}, 0.0f);
                }
                print(text_x - edit_scroll_, ty, edit_.utf8(), text_scale);
                if (edit_cursor_visible() && surface_->line) {
                    const UiColor& c = colors_[ui_color_text];
                    const float cx = std::trunc(text_x - edit_scroll_ + cursor_x) + 0.5f;
                    surface_->line(surface_->ctx, cx, ty - 0.5f, cx, ty + lh - 1.5f, c.r, c.g, c.b, c.a, 1.0f);
                }
                if (clip)
                    surface_->pop_clip(surface_->ctx);
            } else {
                // The frame it closes shows what the value is now.
                print(text_x, ty, changed ? slider_value_text(dragged, is_int) : current, text_scale);
            }
            print(bar.x + bar.w + item_gap, ty, shown, text_scale);
            clip_end();
        }
        return changed;
    }

    // The code point boundary nearest to `x` pixels into the field's text.
    std::size_t edit_index_at(float x)
    {
        const std::size_t n = edit_.text().size();
        float prev = 0.0f;
        for (std::size_t i = 1u; i <= n; ++i) {
            const float w = width_of(edit_.utf8(0u, i), text_scale);
            if (x < (prev + w) * 0.5f)
                return i - 1u;
            prev = w;
        }
        return n;
    }

    // InputTextEx's cursor blink: solid for 0.3 s after input, then 0.8 s on, 0.4 s off.
    void edit_blink_reset() { edit_blink_start_ = std::chrono::steady_clock::now() + std::chrono::milliseconds(300); }
    bool edit_cursor_visible() const
    {
        const auto now = std::chrono::steady_clock::now();
        if (now <= edit_blink_start_)
            return true;
        const double t = std::chrono::duration<double>(now - edit_blink_start_).count();
        return std::fmod(t, 1.2) <= 0.8;
    }

    static constexpr uint64_t released = ~0ull; // active_ for the rest of a frame in which a widget let go
    static constexpr float edit_pad_x = 4.0f;   // ImGui's FramePadding.x

    UiTextEdit edit_;
    uint64_t edit_id_ = 0u;    // the slider whose text field is open
    uint64_t edit_frame_ = 0u; // the last frame it was drawn
    std::string edit_revert_;  // the text it opened with
    float edit_scroll_ = 0.0f;
    bool edit_mouse_ = false; // the press that is selecting began in the field
    std::chrono::steady_clock::time_point edit_blink_start_{};
    bool tabbed_ = false; // Tab moved the keyboard focus this frame
    bool text_input_ = true;

    const pengvin_overlay_t* surface_ = nullptr;
    UiPointer pointer_{};
    UiKeys keys_{};
    bool interactive_ = false;
    bool keys_active_ = false;
    bool widget_drawn_ = false;
    bool implicit_window_open_ = false;
    bool clipped_ = false;
    uint64_t frame_ = 0u;
    uint64_t z_counter_ = 0u;
    uint64_t active_ = 0u; // the widget or window the held button belongs to
    uint64_t hovered_window_ = 0u;
    uint64_t focused_window_ = 0u; // the window the player clicked into; it has the navigation keys
    uint64_t focused_widget_ = 0u;
    DrawRecorder recorder_;
    UiFontHook* font_hook_ = nullptr;
    struct LineHeight {
        uint64_t key = 0u;
        float scale = 0.0f;
        float h = 0.0f;
    };
    std::vector<LineHeight> line_heights_;
    float surface_w_ = 0.0f;
    float surface_h_ = 0.0f;
    float drag_x_ = 0.0f;
    float drag_y_ = 0.0f;
    float resize_start_w_ = 0.0f;
    float resize_start_h_ = 0.0f;
    float scroll_grab_offset_ = 0.0f;
    std::array<UiColor, ui_color_count> colors_ = default_colors();
    std::vector<std::pair<uint32_t, UiColor>> color_stack_;
    std::unordered_map<uint64_t, Window> windows_; // nodes stay put, so Layout may point at them
    std::vector<uint64_t> order_;
    std::vector<uint64_t> last_order_;
    std::vector<uint64_t> focus_order_;
    std::vector<uint64_t> last_focus_order_;
    std::vector<Layout> layouts_;
};

} // namespace vise::port
