// Reading a file out of an archive the game has open (VI 1.0.2.1).
//
// The game keeps its archives (RPF) in a table; each archive can open one of
// its files by name and read it unpacked. read_game_file() walks that table
// through GameArchiveCalls, which the game UI fills with the live calls and
// tests fill with fakes. Nothing is written anywhere; the bytes stay in
// memory for the caller.

#ifndef VISE_GAME_FILES_HPP
#define VISE_GAME_FILES_HPP

#include <cstdint>
#include <filesystem>
#include <initializer_list>
#include <string>
#include <string_view>
#include <vector>

namespace vise::core {

struct GameArchiveCalls {
    // The index-th slot of the game's archive table: false past the end; an
    // empty slot (or one that is not an archive VISE can read) gives nullptr.
    bool (*archive_at)(void* user, uint32_t index, void** out_archive) = nullptr;
    const char* (*archive_name)(void* user, void* archive) = nullptr;
    // A handle (>= 0), or < 0 when the archive has no such file.
    int64_t (*open)(void* user, void* archive, const char* entry) = nullptr;
    int64_t (*size)(void* user, void* archive, int64_t handle) = nullptr;
    // Bytes read (0 at the end), < 0 on an error.
    int32_t (*read)(void* user, void* archive, int64_t handle, void* buffer, int32_t count) = nullptr;
    // False when the file could not be closed (the call faulted or was not made).
    bool (*close)(void* user, void* archive, int64_t handle) = nullptr;
    // True while the game's archive table holds this archive (it is open);
    // optional.
    bool (*listed)(void* user, void* archive) = nullptr;
    // Optional, for files the game can't find by name: how many files the
    // archive holds, and a handle to the index-th (< 0 when it can't be
    // opened).
    int64_t (*file_count)(void* user, void* archive) = nullptr;
    int64_t (*open_index)(void* user, void* archive, uint32_t index) = nullptr;
    void* user = nullptr;
};

inline constexpr uint64_t game_file_max_size = 16ull << 20;
inline constexpr uint32_t game_archive_max_slots = 8192u;

// The archive matches when its name, after the last '/' or '\', equals
// `archive` (ASCII case ignored). On failure `out` is empty and `reason` says
// what was missing.
bool read_game_file(const GameArchiveCalls& calls,
                    std::string_view archive,
                    std::string_view entry,
                    std::vector<uint8_t>& out,
                    std::string& reason,
                    uint64_t max_size = game_file_max_size);

// The archive the game has open whose name is `archive` (its last path part,
// ASCII case ignored), or nullptr.
void* find_game_archive(const GameArchiveCalls& calls, std::string_view archive);

// Reads the smallest uncompressed Scaleform movie (a file starting GFX or FWS)
// among `archive`'s files, opening them by their place: for an archive whose
// files the game won't give by name. `seen` lists each place for the log
// ("2: 3000 GFX", "4: refused").
bool read_smallest_movie(const GameArchiveCalls& calls,
                         void* archive,
                         std::vector<uint8_t>& out,
                         std::string& reason,
                         std::string& seen,
                         uint64_t max_size = game_file_max_size);

// Late injection fallback: inspect only the named archive or loose movie under
// root/pack (bounded traversal). Reads uncompressed, structurally valid GFX/FWS
// bytes; never mounts an archive or calls a different fiCollection subclass.
bool read_disk_fontlib(const std::filesystem::path& root,
                       std::vector<uint8_t>& out, std::string& reason);

// True when an archive's name (a path or a bare name) is `wanted`: its last
// path part, ASCII case ignored.
bool game_archive_is(std::string_view name, std::string_view wanted) noexcept;

// True when `text` holds `word`, ASCII case ignored.
bool game_name_holds(std::string_view text, std::string_view word) noexcept;

// One line on what the game has open: how many archives have a name, and the
// names (up to `most`) holding any of `words` (ASCII case ignored), for the
// log when a file is not found.
std::string describe_game_archives(const GameArchiveCalls& calls,
                                   std::initializer_list<std::string_view> words,
                                   std::size_t most = 16u);

} // namespace vise::core

#endif // VISE_GAME_FILES_HPP
