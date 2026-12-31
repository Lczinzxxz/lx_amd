#pragma once

#include "planner.hpp"

#include <filesystem>
#include <string>

namespace vise_textures {

// Converts an ASCII relative path from a .dgtex file to a native filesystem path.
std::filesystem::path ascii_path(const std::string& ascii);

// Reads the directory of a stock .ttpf pool under <game_root>/<rel> (header, records,
// keys and chunk table only; texture pixels stay on disk). Returns an empty string on
// success, or why the pool cannot be used with this layout.
std::string read_stock_pool_file(const std::filesystem::path& game_root, const std::string& rel,
                                  StockPool& out);

}  // namespace vise_textures
