#pragma once

// Blobs of the scripts' own in the title's story saves, one per name.
//
// A story save is an XGameSave container `SARC<nnnn>` whose blobs the title
// reads by name ("Save Game Data", "Save Game Header"); it ignores and keeps
// any other blob. The title reaches the game save API through the runtime:
// LoadLibraryExA("xgameruntime.dll") and GetProcAddress("QueryApiImpl") from
// its import table, then one object per (provider, interface id) whose method
// table follows the public API. VISE takes the object the same way and wraps
// nine of its slots (Windows only): when the title reads a story save's data
// VISE reads the blob of every name scripts asked for from the same container
// and starts a new generation; on each update of a story save it writes each
// name's payload, or deletes its blob when it holds none.
//
// A script reads the current generation and its name's payload, and may
// replace the payload only for the generation it has seen, so a load that
// happened meanwhile is never overwritten by older data. A name first asked
// for after a load (the title reads the first save before scripts start) is
// read then from the loaded container: VISE writes no name it does not know,
// so that blob is still the one the load had. A name whose read failed, or
// first asked for while the title reads a story save, stays unknown for that
// load: it can be set, and its blob is written or deleted, only from the next
// load on. Whether a name is known never changes within a generation.
//
// A failed blob write or delete never fails the title's save: that save keeps
// the blob it had, and VISE logs a warning.
//
// Starting a story over (pause-menu New Game) does not read a save, so the
// blobs of the loaded playthrough would otherwise be written into every save
// the new story makes. reset_for_new_game drops those payloads, forgets which
// container the late read would open, and advances the generation. The title
// has no verified signal that this happened, so a script calls it.

#include <array>
#include <cstddef>
#include <cstdint>
#include <map>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

namespace vise::core {

using SaveBlobLog = void (*)(bool warn, const char* line);

inline constexpr std::size_t save_blob_max_bytes = 4096u;
inline constexpr std::size_t save_blob_max_names = 16u;
inline constexpr std::size_t save_blob_max_name = 64u;

// How long install_save_blob waits for the title's imports to be bound.
inline constexpr std::uint32_t save_blob_import_wait_ms = 15000u;

// Finds the runtime through the title's imports and wraps the slots. Returns
// nullptr on success, else why not (nothing installed). Windows only.
// A runner that maps the title itself may bind the title's imports some time
// after VISE starts: an unbound import is never called, it is waited for
// (`import_wait_ms` at most) on the calling thread.
const char* install_save_blob(std::uint64_t image_base, SaveBlobLog log,
                              std::uint32_t import_wait_ms = save_blob_import_wait_ms) noexcept;

// The title's own save functions, in this order: close provider, create
// container, close container, read blobs, read async, create update, close
// update, write blob, submit async.
inline constexpr std::size_t save_blob_title_function_count = 9u;
using SaveBlobTitleFunctions = std::array<std::uint32_t, save_blob_title_function_count>;

// Build 1.0.2.1 (COFF timestamp 0x6AF783D4). Check the build before use.
inline constexpr SaveBlobTitleFunctions save_blob_title_functions_1021 = {
    0x055DF32Cu, 0x055DF6C0u, 0x055DF754u, 0x055DF864u, 0x055DF918u,
    0x055DFA60u, 0x055DFAF4u, 0x055DFB5Cu, 0x055DFC04u,
};

// Title's cached QueryApiImpl pointer used by the stock save wrappers via
// +0x055DE048 on build 1.0.2.1 (populated on runners like LMB 0.9.1 that keep
// the nine stock wrappers instead of patching jumps over them).
inline constexpr std::uint32_t save_blob_query_api_impl_rva_1021 = 0x06E04EB0u;

// Native wrappers can replace the title's save API after shader compilation, or
// keep the stock wrappers and bind QueryApiImpl at `query_api_impl_rva` later.
// Decide before touching the imports, even when a system runtime is available.
// main_module is the host executable, native_module the runner's service DLL
// when it has one. Call only on the verified 1.0.2.1 image.
const char* install_save_blob_1021(
    std::uint64_t image_base, const SaveBlobTitleFunctions& rvas, void* main_module,
    void* native_module, SaveBlobLog log,
    std::uint32_t query_api_impl_rva = save_blob_query_api_impl_rva_1021) noexcept;

// For a runner that has no console runtime and puts a jump to its own code at
// the start of each of these functions (Anachronic / Hustler / Darner / etc.),
// or keeps the stock title functions and populates `query_api_impl_rva` once
// its runtime binds (LMB 0.9.1). Returns nullptr when the wait has begun on a
// thread of its own, else why not. save_blob_installed() turns true once the
// runner's save calls lead through VISE. A jump counts when it leads into
// `runner_module` or `host_module` (each an HMODULE). A jump into the host EXE
// counts: native runners link their save code into that image. Windows x64 only.
const char* install_save_blob_over_title_functions(std::uint64_t image_base,
                                                   const SaveBlobTitleFunctions& rvas,
                                                   void* runner_module, SaveBlobLog log,
                                                   std::uint32_t query_api_impl_rva = 0u,
                                                   void* host_module = nullptr) noexcept;

// How often that thread has looked at all the functions so far, for the tests.
std::uint64_t save_blob_title_function_polls() noexcept;

bool save_blob_installed() noexcept;

// Monotonic session boundary, including repeated reads of the same save.
std::uint64_t save_blob_session_epoch() noexcept;

// Number of accepted asynchronous submissions containing the game's story data.
std::uint64_t save_blob_story_write_count() noexcept;

// 1..64 printable ASCII characters, not one of the title's own blob names.
bool save_blob_name_ok(std::string_view name) noexcept;

enum class SaveBlobStatus {
    ok,
    bad_name,  // see save_blob_name_ok
    too_many,  // save_blob_max_names names asked for already
    too_large, // more than save_blob_max_bytes
    stale,     // not the current generation, or the name was not read in it
};

// Generation 0 until the first story save is read. `present` is false when
// the loaded save had no blob of that name (and nothing was set since).
// `known` is false when the name could not be read for this generation's load
// (its read failed, or it was first asked for while the title read a story
// save): `present` and `data` say nothing then, and save_blob_set refuses the
// name until the next load. Asks for the name from now on.
SaveBlobStatus save_blob_current(std::string_view name, std::uint64_t& generation,
                                 std::string& data, bool& present, bool& known);

SaveBlobStatus save_blob_set(std::string_view name, std::uint64_t generation, const void* data,
                             std::size_t size);

enum class SaveBlobLateRead { found, absent, failed };

// Reads `name`'s blob from the story save container `container` for a name
// first asked for after that container's load. May block on file access; runs
// under the state's mutex, so it must not call back into save_blob.
using SaveBlobLateReader = SaveBlobLateRead (*)(const std::string& container,
                                                const std::string& name, std::string& data);

// The state the Windows detours drive, open for the test host.
namespace save_blob_state {

// Set once by install_save_blob; the test host sets its own. reset() keeps it.
void set_late_reader(SaveBlobLateReader reader);

// Set once by install_save_blob. reset() keeps it.
void set_log(SaveBlobLog log);

// The names asked for, each with whether it is known for the current
// generation (read at its load, or asked for before any load).
std::map<std::string, bool> names();

// What a story save's read gave per name: its payload, or nullopt when the
// save has no blob of that name. A name left out was not read.
using SaveBlobRead = std::map<std::string, std::optional<std::string>>;

// The title began to read a story save: payloads set until `loaded` or
// `read_aborted` are refused (stale), since the read's outcome decides what
// they belong to.
void read_begins();

// Cancels an in-progress `read_begins()` when the title's own read fails
// before producing a load, leaving generation and payloads unchanged.
void read_aborted();

// A story save's blobs were read. False when it is the same load read again:
// the same save within a minute of the last read, with no payload set since
// and the names known so far read as they were (no new generation).
bool loaded(const std::string& container, const SaveBlobRead& read, std::uint64_t now_ms);

// What to write into a story save now: a payload per name to write, and the
// names whose blob to delete.
std::uint64_t to_write(std::map<std::string, std::string>& write, std::vector<std::string>& erase);

// Record a successfully staged delete once per generation, blob and slot.
bool report_delete(std::uint64_t generation, const std::string& name, const std::string& container);

// Drops every payload held for the current playthrough and the container a
// late read would use, then advances the generation by one. Names already
// asked for stay known and empty, so a script can set them for the new story
// and a following save writes none of the previous playthrough. Does not
// touch a save file. Returns the generation now current.
std::uint64_t reset_for_new_game();

void reset();

} // namespace save_blob_state

} // namespace vise::core
