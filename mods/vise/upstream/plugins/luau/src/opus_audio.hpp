#pragma once

#include <cstddef>
#include <cstdint>
#include <optional>
#include <span>
#include <vector>

// Ogg Opus (.opus, RFC 7845) for vise.audio.play. The container is read here;
// the sound itself is decoded by the Opus decoder that ships with Windows.

namespace vise::luau {

inline constexpr std::size_t max_opus_file_bytes = 4u * 1024u * 1024u;
// Three minutes at Opus's 48 kHz clock.
inline constexpr std::uint64_t max_opus_samples = 48000ull * 180ull;

struct OggOpusStream {
    std::uint8_t channels = 0;        // 1 or 2
    std::uint16_t pre_skip = 0;       // 48 kHz samples a decoder drops from its start
    std::int16_t output_gain_q8 = 0;  // dB in Q7.8; the decoder applies it
    std::vector<std::uint8_t> head;   // the OpusHead packet
    std::vector<std::uint8_t> bytes;  // every sound packet, one after another
    std::vector<std::uint32_t> sizes; // the length of each sound packet
    std::uint64_t samples = 0;        // 48 kHz samples per channel the stream plays
};

// The checksum an Ogg page carries at bytes 22..25, taken over the whole page
// with those four bytes counted as zero.
[[nodiscard]] std::uint32_t ogg_page_crc(std::span<const std::uint8_t> page) noexcept;

// 48 kHz samples one Opus packet holds, read from its first bytes (RFC 6716,
// section 3). 0 for a packet that is not valid: empty, over 120 ms, or with
// frames that do not fit in it.
[[nodiscard]] std::uint32_t opus_packet_samples(std::span<const std::uint8_t> packet) noexcept;

// Reads one mono or stereo Ogg Opus stream. Empty for anything else: a bad
// page checksum, a lost page (pages are numbered), a cut-off file (the last
// page must be marked as the last), bytes or a second stream after it, a
// packet that is not valid, a page that does not say where its sound stands,
// a file over max_opus_file_bytes or a sound over max_opus_samples (counted
// as played, after the last page's trim).
[[nodiscard]] std::optional<OggOpusStream> parse_ogg_opus(std::span<const std::uint8_t> file) noexcept;

// True where decode_ogg_opus_to_wav has a decoder to use: a Windows that ships
// MSOpusDecoder.dll (10 and 11). Always false on other systems.
[[nodiscard]] bool opus_decoder_available() noexcept;

// The stream as a complete 16-bit PCM WAV image at 48 kHz (header and data),
// exactly OggOpusStream::samples long. Empty when the file is not usable or
// the system has no decoder.
[[nodiscard]] std::optional<std::vector<std::uint8_t>>
decode_ogg_opus_to_wav(std::span<const std::uint8_t> file) noexcept;

} // namespace vise::luau
