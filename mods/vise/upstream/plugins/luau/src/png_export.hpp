#pragma once

#include <cstdint>
#include <filesystem>
#include <string_view>

namespace vise::luau::png {

struct Options {
    unsigned x{}, y{}, w{}, h{}, max_width{}, max_height{};
};

struct Result {
    const char* error{};
    unsigned width{}, height{};
};

// With no RGBA source, capture the foreground window of the live host.
Result save(const std::filesystem::path& scripts, std::string_view name, Options options,
            const std::uint8_t* rgba, unsigned width, unsigned height, bool live) noexcept;

} // namespace vise::luau::png
