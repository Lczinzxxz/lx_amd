#pragma once
#include <vicehook/main.h>
#include <cstdint>
namespace vise::compat {
int audio_play(const wchar_t* path, Vector3 pos, float range, float volume, bool loop, HMODULE owner);
int audio_error(char* out, int cap);
bool audio_stop(int id);
bool audio_volume(int id, float volume);
int audio_playing(int id);
bool audio_state(int id, uint64_t* samples, float* volume);
bool audio_move(int id, Vector3 pos);
bool audio_needs_listener() noexcept;
void audio_tick(Vector3 listener, bool valid) noexcept;
void audio_cleanup(HMODULE owner) noexcept;
}
