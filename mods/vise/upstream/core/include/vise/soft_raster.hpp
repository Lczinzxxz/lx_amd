#ifndef VISE_SOFT_RASTER_HPP
#define VISE_SOFT_RASTER_HPP

// CPU compositor for one tight RGBA8 picture. The Luau plugin only forwards
// the command blob; the math lives here so vise-luau.asi stays KERNEL32-only.

#include <vise.h>
#include <vise/kit_atlas.hpp>

#include <chrono>
#include <cstddef>
#include <cstdint>
#include <vector>

namespace vise::core {

inline constexpr uint32_t kSoftRasterPhoneMaxWidth = 512u;
inline constexpr uint32_t kSoftRasterPhoneMaxHeight = 1024u;
inline constexpr std::size_t kSoftRasterMaxCommandBytes = 1u << 20;
inline constexpr uint32_t kSoftRasterMaxCommands = 8192u;
inline constexpr std::chrono::milliseconds kSoftRasterBudget{8};

struct SoftRasterImage {
    uint16_t id = 0u;
    uint32_t width = 0u;
    uint32_t height = 0u;
    const uint8_t* rgba = nullptr; // width * height * 4, borrowed
};

// Packed alpha, or one channel of an atlas (channels == 4 reads byte 3).
struct SoftGlyph {
    int32_t w = 0;
    int32_t h = 0;
    float xoff = 0.f;
    float advance = 0.f;
    const uint8_t* samples = nullptr;
    int32_t src_w = 0;
    int32_t src_h = 0;
    int32_t pitch = 0;     // samples per row; 0 means src_w
    int32_t channels = 1;  // 1 = alpha, 4 = RGBA (uses A)
};

struct SoftGlyphSource {
    void* user = nullptr;
    bool (*lookup)(void* user, uint8_t weight, uint32_t code, float size_px,
                   SoftGlyph& out) noexcept = nullptr;
};

struct SoftRasterCache {
    uint64_t hash = 0u;
    uint32_t width = 0u;
    uint32_t height = 0u;
    bool has_frame = false;
};

struct SoftRasterRequest {
    uint32_t width = 0u;
    uint32_t height = 0u;
    const uint8_t* commands = nullptr;
    std::size_t command_bytes = 0u;
    const SoftRasterImage* images = nullptr;
    uint32_t image_count = 0u;
    const SoftGlyphSource* glyphs = nullptr;
    std::chrono::nanoseconds budget = kSoftRasterBudget;
};

// Stable FNV-1a 64 over opcodes, raw float bits, colour bytes, text, and
// image dimensions plus image bytes. False when the blob is not drawable.
bool soft_raster_hash(const SoftRasterRequest& request, uint64_t& out_hash) noexcept;

// Clears to opaque black, then runs commands. pixels must hold width*height*4.
vise_status_t soft_raster_render(const SoftRasterRequest& request, uint8_t* pixels,
                                 uint64_t* out_hash) noexcept;

// Same hash, width and height: leaves pixels untouched and sets *out_skipped = 1.
vise_status_t soft_raster_render_cached(SoftRasterCache& cache, const SoftRasterRequest& request,
                                        uint8_t* pixels, int32_t* out_skipped) noexcept;

struct SoftAtlasPage {
    const KitAtlas* atlas = nullptr;
    const uint8_t* alpha = nullptr; // width * height, used when atlas rgba was released
    uint32_t width = 0u;
    uint32_t height = 0u;
};

// Copies the atlas alpha plane. No-op when the atlas has no pixels.
void soft_atlas_copy_alpha(const KitAtlas& atlas, std::vector<uint8_t>& out) noexcept;

// weight: 0 plain, 1 bold, 2 condensed, 3 heavy. Metrics come from KitFont.
bool soft_lookup_kit_glyph(const SoftAtlasPage& page, const SoftAtlasPage* extra,
                           uint8_t weight, uint32_t code, float size_px,
                           SoftGlyph& out) noexcept;

} // namespace vise::core

#endif
