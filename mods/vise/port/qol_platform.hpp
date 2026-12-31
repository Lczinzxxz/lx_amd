#pragma once

// PengVIn port of VISE's built-in QoL worker (upstream core/src/qol_worker.cpp, v0.9.7), started from
// core_dll.cpp's worker_main when vise.ini sets hide_cursor or auto_skip_intro (both off by default)
// and stopped where core_dll.cpp's tick loop ends. upstream's QolWorker is Win32-only and compiles to
// a no-op here, so port/qol_platform.cpp runs the same worker on the host's calls; its decisions live
// in port/qol_logic.hpp.

#include <vise/core_config.hpp>
#include <vise.h>

#include <cstdint>
#include <string>

#include <pengvin_mod.h>

namespace vise::port {

using QolLogFn = void (*)(vise_log_level_t level, const std::string& text) noexcept;

// core_dll.cpp's worker_main: starts the worker thread when either flag is on.
void qol_start(const vise::core::CoreConfig& config, QolLogFn log) noexcept;
// Live toggle from VISE Settings (starts the worker if needed, or restores the cursor when turned off).
void qol_set_hide_cursor(bool on, QolLogFn log) noexcept;
// core_dll.cpp's qol_worker->stop(): joins the worker and shows the cursor again.
void qol_stop() noexcept;

// Keyboard and mouse input the host hands VISE (pengvin_vise_on_key / pengvin_vise_on_mouse).
void qol_note_key(uint8_t vk) noexcept;
void qol_note_mouse(uint8_t buttons, int32_t dx, int32_t dy, int32_t wheel) noexcept;

} // namespace vise::port

// The host's pad filter (pengvin_mod_callbacks_t.on_gamepad), forwarded by src/lib.rs.
extern "C" uint32_t pengvin_vise_on_gamepad(uint32_t slot, bool connected, pengvin_pad_t* pad) noexcept;
