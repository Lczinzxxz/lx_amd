#pragma once

#include "menu_ui.hpp"

#include <utility>

namespace vise_menu {

inline MenuRow make_action(std::string label, std::string desc, std::function<void()> fn, std::string right_text = {}) {
    MenuRow r{};
    r.kind = RowKind::Action;
    r.label = std::move(label);
    r.description = std::move(desc);
    r.right_text = std::move(right_text);
    r.on_activate = std::move(fn);
    return r;
}

inline MenuRow make_submenu(std::string label, std::string desc, std::string target) {
    MenuRow r{};
    r.kind = RowKind::Submenu;
    r.label = std::move(label);
    r.description = std::move(desc);
    r.target_menu = std::move(target);
    return r;
}

inline MenuRow make_toggle(std::string label, std::string desc, bool val, std::function<void(bool)> fn) {
    MenuRow r{};
    r.kind = RowKind::Toggle;
    r.label = std::move(label);
    r.description = std::move(desc);
    r.bool_val = val;
    r.on_toggle = std::move(fn);
    return r;
}

inline MenuRow make_section(std::string label) {
    MenuRow r{};
    r.kind = RowKind::SectionHeader;
    r.label = std::move(label);
    return r;
}

inline MenuRow make_text_input(std::string label, std::string desc, std::string prompt,
                        std::function<void(const std::string&)> on_submit,
                        std::string right_text = "TYPE...") {
    MenuRow r{};
    r.kind = RowKind::TextInput;
    r.label = std::move(label);
    r.description = std::move(desc);
    r.input_prompt = std::move(prompt);
    r.right_text = std::move(right_text);
    r.on_text_submit = std::move(on_submit);
    return r;
}

inline MenuRow make_int_slider(std::string label, std::string desc, int val, int lo, int hi, int step,
                        std::function<void(int)> fn, std::function<void()> on_act = {},
                        std::string right_text = {}) {
    MenuRow r{};
    r.kind = RowKind::IntSlider;
    r.label = std::move(label);
    r.description = std::move(desc);
    r.right_text = std::move(right_text);
    r.int_val = val;
    r.int_min = lo;
    r.int_max = hi;
    r.int_step = step;
    r.on_int = std::move(fn);
    r.on_activate = std::move(on_act);
    return r;
}

inline MenuRow make_float_slider(std::string label, std::string desc, float val, float lo, float hi, float step,
                          std::string fmt, std::function<void(float)> fn) {
    MenuRow r{};
    r.kind = RowKind::FloatSlider;
    r.label = std::move(label);
    r.description = std::move(desc);
    r.float_val = val;
    r.float_min = lo;
    r.float_max = hi;
    r.float_step = step;
    r.float_fmt = std::move(fmt);
    r.on_float = std::move(fn);
    return r;
}

inline MenuRow make_choice(std::string label, std::string desc, std::vector<std::string> choices, int idx,
                    std::function<void(int)> fn) {
    MenuRow r{};
    r.kind = RowKind::Choice;
    r.label = std::move(label);
    r.description = std::move(desc);
    r.choices = std::move(choices);
    r.choice_index = idx;
    r.on_choice = std::move(fn);
    return r;
}

} // namespace vise_menu
