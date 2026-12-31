#pragma once

#include <string_view>

namespace vise::luau {

// Resolves a case-insensitive friendly key name (e.g. "F7", "W", "SPACE", "SHIFT",
// "NUMPAD5", "CTRL", "ENTER") to a Win32 virtual-key code in [0, 255], or -1 if unknown.
int resolve_virtual_key(std::string_view name) noexcept;

// Dynamically resolves user32.dll (GetAsyncKeyState + GetForegroundWindow +
// GetWindowThreadProcessId) via KERNEL32.dll on Windows so vise-luau.asi keeps
// strictly KERNEL32.dll-only static imports. On Linux, queries the opt-in
// zero-X11 evdev input backend (controlled by VISE_LINUX_INPUT /
// VISE_LINUX_INPUT_DEV) and safely returns false when disabled or unreadable.
bool is_virtual_key_down_foreground(int vk) noexcept;
// Test keys (vise_luau_set_test_key, for offline test hosts such as vise-mod-test): once
// turned on, is_virtual_key_down_foreground answers from these instead of the keyboard, so a
// key pressed on the real keyboard cannot change a test. reset_test_keys turns them on with
// every key up.
void reset_test_keys() noexcept;
void set_test_key(int vk, bool down) noexcept;

// Polls platform input state once per tick (invalidates the per-tick Windows
// foreground cache so GetForegroundWindow is queried at most once per tick when
// a script actually checks a key; drains pending Linux evdev events when active).
void poll_input_backend() noexcept;

// Optional native VK override callback (e.g. ViceHustling synthetic status VKs).
// Return 1 for down, 0 for up, or -1 to fall through to the normal input backend.
using VkOverrideFn = int (*)(int vk) noexcept;
void register_vk_override(VkOverrideFn fn) noexcept;
void clear_vk_overrides() noexcept;

// Optional host keyboard query (PengVIn HostApi.input.is_key_down + window_focused).
using HostKeyFn = bool (*)(int vk) noexcept;
void set_host_key_fn(HostKeyFn fn) noexcept;

// Marks the end of a tick's input caching window so direct out-of-tick queries
// still observe fresh foreground state.
void end_input_backend_tick() noexcept;

// Releases any platform input resources on plugin shutdown (clears Windows
// foreground cache; closes open Linux evdev file descriptors and clears state).
void shutdown_input_backend() noexcept;

} // namespace vise::luau
