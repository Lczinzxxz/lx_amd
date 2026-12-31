#include "compat_overlay.hpp"

#include <cstdint>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <string>
#include <string_view>
#include <vector>

namespace {

using vise::compat::CompatOverlayState;

int g_failures = 0;

void expect(bool cond, const char* msg)
{
    if (!cond) {
        std::fprintf(stderr, "pixel texture tests failed: %s\n", msg);
        ++g_failures;
    }
}

void test_unpremultiply()
{
    uint8_t rgba[4]{};

    // Alpha 0: stored channels, no divide.
    CompatOverlayState::bgra_premul_to_rgba8(0x00FFFFFFu, rgba);
    expect(rgba[0] == 255 && rgba[1] == 255 && rgba[2] == 255 && rgba[3] == 0, "alpha 0 keeps rgb");
    CompatOverlayState::bgra_premul_to_rgba8(0x00000000u, rgba);
    expect(rgba[0] == 0 && rgba[1] == 0 && rgba[2] == 0 && rgba[3] == 0, "alpha 0 zero");

    // 0xFF804020 -> R=0x80 G=0x40 B=0x20, straight copy.
    CompatOverlayState::bgra_premul_to_rgba8(0xFF804020u, rgba);
    expect(rgba[0] == 0x80 && rgba[1] == 0x40 && rgba[2] == 0x20 && rgba[3] == 255, "alpha 255");

    // Alpha 128, channel 64: (64*255 + 64) / 128 = 128.
    CompatOverlayState::bgra_premul_to_rgba8(0x80404040u, rgba);
    expect(rgba[0] == 128 && rgba[1] == 128 && rgba[2] == 128 && rgba[3] == 128, "alpha 128");

    // Alpha 1, G=2: (2*255 + 0) / 1 = 510 -> 255.
    CompatOverlayState::bgra_premul_to_rgba8(0x01000200u, rgba);
    expect(rgba[0] == 0 && rgba[1] == 255 && rgba[2] == 0 && rgba[3] == 1, "alpha 1 clamps");

    CompatOverlayState::bgra_premul_to_rgba8(0x80C06020u, nullptr);
}

void test_invalid_dims()
{
    CompatOverlayState overlay;
    const uint32_t pixel = 0xFF204060u;
    expect(overlay.create_texture_from_pixels(nullptr, 1, 1) == -1, "null pixels");
    expect(overlay.create_texture_from_pixels(&pixel, 0, 1) == -1, "zero width");
    expect(overlay.create_texture_from_pixels(&pixel, 1, 0) == -1, "zero height");
    expect(overlay.create_texture_from_pixels(&pixel, -1, 1) == -1, "negative width");
    expect(overlay.create_texture_from_pixels(&pixel, 1, -4) == -1, "negative height");
    expect(overlay.create_texture_from_pixels(&pixel, 4097, 1) == -1, "width above 4096");
    expect(overlay.create_texture_from_pixels(&pixel, 1, 4097) == -1, "height above 4096");
    expect(overlay.stats().loaded_textures == 0u, "rejects leave the table empty");
    expect(!overlay.update_memory_texture(1u, nullptr, 1, 1), "update null");
    expect(!overlay.update_memory_texture(1u, &pixel, 0, 1), "update bad dim");
    expect(!overlay.update_memory_texture(0u, &pixel, 1, 1), "update id 0");
    expect(!overlay.release_texture(0u), "release zero");
    expect(!overlay.release_texture(9u), "release missing");
}

void test_roundtrip_and_release()
{
    CompatOverlayState overlay;
    const uint32_t src[2] = {0x80C06020u, 0xFF010203u};
    const int id = overlay.create_texture_from_pixels(src, 2, 1);
    expect(id > 0, "create id");
    const auto uid = static_cast<uint32_t>(id);
    expect(overlay.texture_is_memory(uid), "memory flag");
    expect(overlay.texture_path(uid).empty(), "memory has no path");
    expect(overlay.has_texture(uid), "has texture");

    std::vector<uint8_t> rgba;
    uint32_t w = 0u;
    uint32_t h = 0u;
    expect(overlay.copy_memory_pixels(uid, rgba, w, h), "copy");
    expect(w == 2u && h == 1u && rgba.size() == 8u, "copy size");
    // (192*255 + 64)/128 = 383 -> 255; (96*255 + 64)/128 = 191; (32*255 + 64)/128 = 64.
    expect(rgba[0] == 255 && rgba[1] == 191 && rgba[2] == 64 && rgba[3] == 128, "stored unpremul");
    expect(rgba[4] == 1 && rgba[5] == 2 && rgba[6] == 3 && rgba[7] == 255, "opaque stored");

    const uint32_t replaced = 0x00000000u;
    expect(overlay.update_memory_texture(uid, &replaced, 1, 1), "resize update");
    expect(overlay.copy_memory_pixels(uid, rgba, w, h), "copy after update");
    expect(w == 1u && h == 1u && rgba.size() == 4u, "resized");
    expect(rgba[0] == 0 && rgba[1] == 0 && rgba[2] == 0 && rgba[3] == 0, "cleared pixel");

    const uint32_t bogus = 0xFFFFFFFFu;
    expect(!overlay.update_memory_texture(uid, &bogus, 4097, 1), "bad update keeps pixels");
    expect(overlay.copy_memory_pixels(uid, rgba, w, h), "still present");
    expect(w == 1u && h == 1u && rgba[3] == 0, "pixels unchanged after reject");
    expect(!overlay.update_memory_texture(uid + 50u, &replaced, 1, 1), "update unknown");

    expect(overlay.add_image(uid, 0.0f, 0.0f, 0.2f, 0.2f, 0xFFFFFFFFu), "draw memory");
    expect(overlay.release_texture(uid), "release memory");
    expect(!overlay.has_texture(uid), "gone after release");
    expect(!overlay.texture_is_memory(uid), "flag cleared");
    expect(!overlay.copy_memory_pixels(uid, rgba, w, h), "copy after release");
    expect(!overlay.release_texture(uid), "second release");
    expect(!overlay.update_memory_texture(uid, &replaced, 1, 1), "update after release");
    expect(overlay.stats().loaded_textures == 0u, "table empty after release");
}

void test_file_rejected(const std::filesystem::path& file)
{
    CompatOverlayState overlay;
    const std::u8string u8 = file.u8string();
    const std::string utf8(reinterpret_cast<const char*>(u8.data()), u8.size());
    const uint32_t file_id = overlay.register_texture(nullptr, {}, utf8);
    expect(file_id != 0u, "file texture registers");
    expect(!overlay.texture_is_memory(file_id), "file is not memory");
    const uint32_t pixel = 0xFF112233u;
    expect(!overlay.update_memory_texture(file_id, &pixel, 1, 1), "update file rejected");
    std::vector<uint8_t> rgba;
    uint32_t w = 0u;
    uint32_t h = 99u;
    expect(!overlay.copy_memory_pixels(file_id, rgba, w, h), "file has no pixel copy");
    expect(h == 99u, "out params stay on file reject");
    expect(!overlay.release_texture(file_id), "release leaves file texture");
    expect(overlay.has_texture(file_id), "file id still registered");
    expect(!overlay.texture_path(file_id).empty(), "file path kept");

    const int memory_id = overlay.create_texture_from_pixels(&pixel, 1, 1);
    expect(memory_id > 0, "memory beside file");
    expect(overlay.has_texture(file_id), "file survives memory create");
    expect(overlay.release_texture(static_cast<uint32_t>(memory_id)), "release only the memory id");
    expect(overlay.has_texture(file_id), "file survives memory release");
}

void test_lru()
{
    CompatOverlayState overlay;
    const uint32_t pixel = 0xFF0000FFu;
    std::vector<int> ids;
    ids.reserve(CompatOverlayState::max_memory_textures);
    for (std::size_t i = 0; i < CompatOverlayState::max_memory_textures; ++i) {
        const int id = overlay.create_texture_from_pixels(&pixel, 1, 1);
        expect(id > 0, "fill memory cap");
        ids.push_back(id);
    }
    expect(overlay.stats().loaded_textures == CompatOverlayState::max_memory_textures, "at cap");

    // Refresh the oldest id. The next create must evict the second-oldest.
    expect(overlay.update_memory_texture(static_cast<uint32_t>(ids[0]), &pixel, 1, 1), "touch oldest");
    const int extra = overlay.create_texture_from_pixels(&pixel, 1, 1);
    expect(extra > 0, "create past cap");
    expect(overlay.has_texture(static_cast<uint32_t>(ids[0])), "touched id survives");
    expect(!overlay.has_texture(static_cast<uint32_t>(ids[1])), "lru id evicted");
    expect(overlay.has_texture(static_cast<uint32_t>(ids.back())), "newest of the first wave stays");
    expect(overlay.has_texture(static_cast<uint32_t>(extra)), "new id stays");
    expect(overlay.stats().loaded_textures == CompatOverlayState::max_memory_textures, "cap held");

    // A draw also counts as use: protect the current oldest (ids[2]) and evict ids[3].
    expect(overlay.add_image(static_cast<uint32_t>(ids[2]), 0.1f, 0.1f, 0.2f, 0.2f, 0xFFFFFFFFu),
           "draw refreshes lru");
    const int extra2 = overlay.create_texture_from_pixels(&pixel, 1, 1);
    expect(extra2 > 0, "second overflow");
    expect(overlay.has_texture(static_cast<uint32_t>(ids[2])), "drawn id survives");
    expect(!overlay.has_texture(static_cast<uint32_t>(ids[3])), "undrawn older id evicted");
    std::vector<uint8_t> gone;
    uint32_t gw = 1u;
    uint32_t gh = 1u;
    expect(!overlay.copy_memory_pixels(static_cast<uint32_t>(ids[1]), gone, gw, gh), "evicted copy fails");
    expect(gone.empty() && gw == 1u && gh == 1u, "evicted copy leaves outs");
}

} // namespace

int main()
{
    test_unpremultiply();
    test_invalid_dims();
    test_roundtrip_and_release();
    test_lru();

    std::error_code ec;
    const auto dir = std::filesystem::temp_directory_path(ec);
    if (ec) {
        std::fprintf(stderr, "pixel texture tests failed: temp dir\n");
        return 1;
    }
    const auto file = dir / "vise-pixel-texture-probe.bin";
    {
        std::ofstream out(file, std::ios::binary);
        out << "px";
        if (!out) {
            std::fprintf(stderr, "pixel texture tests failed: temp file\n");
            return 1;
        }
    }
    test_file_rejected(file);
    std::filesystem::remove(file, ec);

    if (g_failures != 0) {
        std::fprintf(stderr, "pixel texture tests: %d failure(s)\n", g_failures);
        return 1;
    }
    std::printf("pixel texture tests passed\n");
    return 0;
}
