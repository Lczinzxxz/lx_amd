#pragma once

#include <filesystem>
#include "../../runner_paths.hpp"

namespace vise_textures {

inline bool has_game_data(const std::filesystem::path& folder) {
    std::error_code ec;
    return folder.is_absolute() && std::filesystem::is_directory(folder / "data" / "ttdb", ec);
}

using vise::launcher::read_game_dir_txt;

}  // namespace vise_textures
