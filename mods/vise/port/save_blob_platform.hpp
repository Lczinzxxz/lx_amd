// Upstream's save blob (core/src/save_blob.cpp) on PengVIn. The portable state is upstream's;
// where Windows wraps the game save runtime's method table, this watches the title's saves through
// the host's saves API (mod ABI 1.6). install_save_blob, save_blob_installed and
// save_blob_story_write_count are defined in save_blob_platform.cpp.
#pragma once

namespace vise::core {

// Stops watching the title's saves (VISE's shutdown); install_save_blob may then install again.
void save_blob_platform_shutdown() noexcept;

} // namespace vise::core
