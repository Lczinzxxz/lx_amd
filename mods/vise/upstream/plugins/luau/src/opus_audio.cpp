#include "opus_audio.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstring>
#include <limits>

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>

#include <mfobjects.h>
#include <mftransform.h>
#include <unknwn.h>
#else
// PengVIn Linux port: Opus packets are decoded by libvise's Rust side (vise/src/opus.rs).
extern "C" std::ptrdiff_t vise_opus_decode_s16(std::uint32_t channels, const std::uint8_t* bytes,
                                               std::size_t bytes_len, const std::uint32_t* sizes,
                                               std::size_t sizes_len, std::uint32_t pre_skip,
                                               std::int16_t output_gain_q8, std::int16_t* out,
                                               std::size_t out_frames) noexcept;
#endif

namespace vise::luau {
namespace {

constexpr std::array<std::uint32_t, 256> make_crc_table() noexcept
{
    std::array<std::uint32_t, 256> table{};
    for (std::uint32_t i = 0; i < 256u; ++i) {
        std::uint32_t r = i << 24;
        for (int bit = 0; bit < 8; ++bit)
            r = (r & 0x80000000u) != 0u ? (r << 1) ^ 0x04C11DB7u : r << 1;
        table[i] = r;
    }
    return table;
}

inline constexpr std::array<std::uint32_t, 256> crc_table = make_crc_table();

constexpr std::size_t page_header_bytes = 27u;
constexpr std::uint8_t page_continued = 0x01u;
constexpr std::uint8_t page_first = 0x02u;
constexpr std::uint8_t page_last = 0x04u;
// RFC 6716: one packet holds at most 120 ms, one frame at most 1275 bytes.
constexpr std::uint32_t max_packet_samples = 5760u;
constexpr std::size_t max_frame_bytes = 1275u;

std::uint32_t read_u32(const std::uint8_t* p) noexcept
{
    return static_cast<std::uint32_t>(p[0]) | (static_cast<std::uint32_t>(p[1]) << 8) |
           (static_cast<std::uint32_t>(p[2]) << 16) | (static_cast<std::uint32_t>(p[3]) << 24);
}

std::uint64_t read_u64(const std::uint8_t* p) noexcept
{
    return static_cast<std::uint64_t>(read_u32(p)) | (static_cast<std::uint64_t>(read_u32(p + 4)) << 32);
}

// A frame length as a packet writes it: one byte, or two from 252 up.
bool read_frame_length(std::span<const std::uint8_t> packet, std::size_t& at, std::size_t& length) noexcept
{
    if (at >= packet.size())
        return false;
    length = packet[at++];
    if (length < 252u)
        return true;
    if (at >= packet.size())
        return false;
    length += 4u * static_cast<std::size_t>(packet[at++]);
    return true;
}

// RFC 6716, section 3.2: how many frames a packet (not empty) says it holds,
// and whether they fit in it.
bool frames_fit(std::span<const std::uint8_t> packet, std::uint32_t& frames) noexcept
{
    const std::size_t size = packet.size();
    switch (packet[0] & 3u) {
    case 0u: // one frame
        frames = 1u;
        return size - 1u <= max_frame_bytes;
    case 1u: // two frames of one size
        frames = 2u;
        return (size - 1u) % 2u == 0u && (size - 1u) / 2u <= max_frame_bytes;
    case 2u: { // two frames, the first with its length written
        frames = 2u;
        std::size_t at = 1u;
        std::size_t first = 0;
        if (!read_frame_length(packet, at, first) || first > size - at)
            return false;
        return size - at - first <= max_frame_bytes;
    }
    default: { // a counted number of frames
        if (size < 2u)
            return false;
        const std::uint8_t count = packet[1];
        frames = count & 0x3Fu;
        if (frames == 0u)
            return false;
        std::size_t at = 2u;
        std::size_t padding = 0;
        if ((count & 0x40u) != 0u) {
            std::uint8_t byte = 255u;
            while (byte == 255u) {
                if (at >= size || padding >= size - at)
                    return false;
                byte = packet[at++];
                const std::size_t add = byte == 255u ? 254u : byte;
                if (add > size - at - padding)
                    return false;
                padding += add;
            }
        }
        if (padding > size - at)
            return false;
        const std::size_t rest = size - at - padding;
        if ((count & 0x80u) == 0u) // frames of one size
            return rest % frames == 0u && rest / frames <= max_frame_bytes;
        // Every frame but the last has its length written.
        std::size_t written = 0;
        for (std::uint32_t i = 1u; i < frames; ++i) {
            std::size_t length = 0;
            if (!read_frame_length(packet, at, length))
                return false;
            written += length;
        }
        if (padding > size - at || written > size - at - padding)
            return false;
        return size - at - padding - written <= max_frame_bytes;
    }
    }
}

constexpr std::size_t max_opus_head_bytes = 255u;
constexpr std::uint8_t page_flag_mask = page_continued | page_first | page_last;

bool starts_with(const std::vector<std::uint8_t>& packet, const char* magic) noexcept
{
    return packet.size() >= 8u && std::memcmp(packet.data(), magic, 8u) == 0;
}

// RFC 7845, section 5.2: "OpusTags", u32 vendor length + vendor string,
// u32 comment count + (u32 length + comment bytes) per entry. Trailing
// padding after the comment list is permitted (section 5.2.1).
bool valid_opus_tags(std::span<const std::uint8_t> packet) noexcept
{
    if (packet.size() < 16u || std::memcmp(packet.data(), "OpusTags", 8u) != 0)
        return false;
    std::size_t at = 8u;
    const std::uint32_t vendor_length = read_u32(packet.data() + at);
    at += 4u;
    if (vendor_length > packet.size() - at)
        return false;
    at += vendor_length;
    if (packet.size() - at < 4u)
        return false;
    const std::uint32_t comment_count = read_u32(packet.data() + at);
    at += 4u;
    if (comment_count > (packet.size() - at) / 4u)
        return false;
    for (std::uint32_t i = 0; i < comment_count; ++i) {
        if (packet.size() - at < 4u)
            return false;
        const std::uint32_t comment_length = read_u32(packet.data() + at);
        at += 4u;
        if (comment_length > packet.size() - at)
            return false;
        at += comment_length;
    }
    return true;
}

std::optional<OggOpusStream> parse(std::span<const std::uint8_t> file)
{
    if (file.size() > max_opus_file_bytes)
        return std::nullopt;

    OggOpusStream stream;
    std::vector<std::uint8_t> packet;
    std::size_t at = 0;
    std::size_t packet_index = 0;
    std::size_t page_index = 0;
    std::uint32_t serial = 0;
    std::uint32_t sequence = 0;
    std::uint64_t granule = 0;
    std::uint64_t held = 0;   // 48 kHz samples in the sound packets, pre-skip included
    std::uint64_t origin = 0; // where the stream's first sample stands; not zero in a stream cut from a longer one
    bool origin_known = false;
    bool has_audio_granule = false;
    bool open = false;        // the packet being read goes on in the next page
    bool ended = false;

    while (!ended && at < file.size()) {
        if (file.size() - at < page_header_bytes)
            return std::nullopt;
        const std::uint8_t* header = file.data() + at;
        if (std::memcmp(header, "OggS", 4u) != 0 || header[4] != 0u)
            return std::nullopt;
        const std::uint8_t flags = header[5];
        if ((flags & ~page_flag_mask) != 0u)
            return std::nullopt;
        const std::size_t segments = header[26];
        if (file.size() - at - page_header_bytes < segments)
            return std::nullopt;
        std::size_t body = 0;
        for (std::size_t i = 0; i < segments; ++i)
            body += header[page_header_bytes + i];
        const std::size_t page_bytes = page_header_bytes + segments + body;
        if (file.size() - at < page_bytes)
            return std::nullopt;
        if (ogg_page_crc(file.subspan(at, page_bytes)) != read_u32(header + 22))
            return std::nullopt;

        // One stream only: its first page says so, and every page carries its number.
        const bool first = (flags & page_first) != 0u;
        if (first != (page_index == 0u))
            return std::nullopt;
        if (page_index == 0u)
            serial = read_u32(header + 14);
        else if (read_u32(header + 14) != serial)
            return std::nullopt;
        // Pages are numbered one after another. A gap is a lost page: its sound is
        // gone, and the two ends of a packet around it would be joined into one.
        const std::uint32_t page_sequence = read_u32(header + 18);
        if (page_index != 0u && page_sequence != sequence + 1u)
            return std::nullopt;
        sequence = page_sequence;
        if (((flags & page_continued) != 0u) != open)
            return std::nullopt;

        // RFC 7845, section 3: the comment header begins immediately on the second page.
        if (page_index == 1u && segments == 0u)
            return std::nullopt;

        const std::size_t page_start_packet = packet_index;
        const std::uint8_t* data = header + page_header_bytes + segments;
        bool head_ended = false;
        bool tags_ended = false;
        bool sound_ended = false; // a sound packet ends on this page
        for (std::size_t i = 0; i < segments; ++i) {
            const std::uint8_t length = header[page_header_bytes + i];
            packet.insert(packet.end(), data, data + length);
            data += length;
            open = length == 255u;
            if (open)
                continue;

            if (packet_index == 0u) {
                // OpusHead: magic, version, channels, pre-skip, input rate, gain, mapping family.
                // RFC 7845, section 5.1: major version 0 (minor 1..15); version 1 mapping family 0
                // is exactly 19 bytes, and minor extensions stay bounded.
                if (packet.size() < 19u || packet.size() > max_opus_head_bytes ||
                    !starts_with(packet, "OpusHead") || packet[8] == 0u || (packet[8] & 0xF0u) != 0u)
                    return std::nullopt;
                stream.channels = packet[9];
                stream.pre_skip = static_cast<std::uint16_t>(packet[10] | (packet[11] << 8));
                stream.output_gain_q8 = static_cast<std::int16_t>(
                    static_cast<std::uint16_t>(packet[16] | (packet[17] << 8)));
                // Mapping family 0 is plain mono or stereo, the only kind played here.
                if (packet[18] != 0u || stream.channels < 1u || stream.channels > 2u)
                    return std::nullopt;
                if (packet[8] == 1u && packet.size() != 19u)
                    return std::nullopt;
                stream.head = packet;
                head_ended = true;
                // RFC 7845, section 3: OpusHead must be the sole packet on the BOS page.
                if (page_index != 0u || i + 1u != segments)
                    return std::nullopt;
            } else if (packet_index == 1u) {
                if (!valid_opus_tags(packet))
                    return std::nullopt;
                tags_ended = true;
                // RFC 7845, section 3: OpusTags must complete on a page with no audio packets.
                if (i + 1u != segments)
                    return std::nullopt;
            } else {
                const std::uint32_t samples = opus_packet_samples(packet);
                if (samples == 0u)
                    return std::nullopt;
                held += samples;
                // The longest sound, its pre-skip, and what the last packet may hold
                // beyond the end: the last page trims that, and the length is checked there.
                if (held > max_opus_samples + stream.pre_skip + max_packet_samples)
                    return std::nullopt;
                stream.bytes.insert(stream.bytes.end(), packet.begin(), packet.end());
                stream.sizes.push_back(static_cast<std::uint32_t>(packet.size()));
                sound_ended = true;
            }
            packet.clear();
            ++packet_index;
        }

        const bool last = (flags & page_last) != 0u;
        const std::uint64_t page_granule = read_u64(header + 6);
        constexpr std::uint64_t no_granule = std::numeric_limits<std::uint64_t>::max();
        if (page_index == 0u) {
            if (!head_ended || open || last || page_granule != 0u)
                return std::nullopt;
        } else if (page_start_packet == 1u) {
            if (last)
                return std::nullopt;
            if (tags_ended) {
                if (open || page_granule != 0u)
                    return std::nullopt;
            } else if (!open || page_granule != no_granule) {
                return std::nullopt;
            }
        } else if (page_granule == no_granule) {
            // A page says where the sound stands after the last packet that ends on it;
            // only a page no packet ends on carries -1 here.
            if (sound_ended)
                return std::nullopt;
        } else {
            // A continuation page where no packet finishes must carry -1 (RFC 3533, section 6).
            if (!sound_ended && open)
                return std::nullopt;
            // Granule positions across audio pages must be non-decreasing (RFC 3533 / RFC 7845).
            if (has_audio_granule && page_granule < granule)
                return std::nullopt;
            // RFC 7845, section 4.5: the first page a sound packet ends on stands at more
            // than its packets hold when the stream was cut from a longer one. It stands
            // at less only when it is the last page too, which then ends a short sound.
            if (!origin_known && held != 0u) {
                if (page_granule < held && !last)
                    return std::nullopt;
                origin = page_granule > held ? page_granule - held : 0u;
                origin_known = true;
            }
            granule = page_granule;
            has_audio_granule = true;
        }
        ended = last;
        at += page_bytes;
        ++page_index;
    }

    // The file is the whole stream and nothing else: its last page is marked as
    // the last, and no byte follows it (a second stream would not be played).
    if (!ended || at != file.size() || open || stream.sizes.empty() || !origin_known || !has_audio_granule ||
        held <= stream.pre_skip)
        return std::nullopt;
    // The last page says where the sound ends, counted from the stream's first
    // sample with the pre-skip in it; the packets cannot hold more than they hold.
    if (granule <= origin || granule - origin <= stream.pre_skip)
        return std::nullopt;
    stream.samples = std::min(granule - origin - stream.pre_skip, held - stream.pre_skip);
    if (stream.samples > max_opus_samples)
        return std::nullopt;
    return stream;
}

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)

// Media Foundation is reached by hand: vise-luau.asi keeps a KERNEL32-only
// import table, and creating the decoder from its own DLL needs no COM
// apartment on the calling thread. Only object-creation helpers are used, and
// the decoder is a synchronous transform, so nothing here needs MFStartup.
constexpr GUID clsid_opus_decoder = {0x63e17c10, 0x2d43, 0x4c42, {0x8f, 0xe3, 0x8d, 0x8b, 0x63, 0xe4, 0x6a, 0x6a}};
constexpr GUID iid_class_factory = {0x00000001, 0x0000, 0x0000, {0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46}};
constexpr GUID iid_mf_transform = {0xbf94c121, 0x5b05, 0x4e6f, {0x80, 0x00, 0xba, 0x59, 0x89, 0x61, 0x41, 0x4d}};
constexpr GUID mt_major_type = {0x48eba18e, 0xf8c9, 0x4687, {0xbf, 0x11, 0x0a, 0x74, 0xc9, 0xf9, 0x6a, 0x8f}};
constexpr GUID mt_subtype = {0xf7e34c9a, 0x42e8, 0x4714, {0xb7, 0x4b, 0xcb, 0x29, 0xd7, 0x2c, 0x35, 0xe5}};
constexpr GUID mt_audio_channels = {0x37e48bf5, 0x645e, 0x4c5b, {0x89, 0xde, 0xad, 0xa9, 0xe2, 0x9b, 0x69, 0x6a}};
constexpr GUID mt_audio_rate = {0x5faeeae7, 0x0290, 0x4c31, {0x9e, 0x8a, 0xc5, 0x34, 0xf6, 0x8d, 0x9d, 0xba}};
constexpr GUID mt_audio_bits = {0xf2deb57f, 0x40fa, 0x4764, {0xaa, 0x33, 0xed, 0x4f, 0x2d, 0x1f, 0xf6, 0x69}};
constexpr GUID mt_user_data = {0xb6bc765f, 0x4c3b, 0x40a4, {0xbd, 0x51, 0x25, 0x35, 0xb6, 0x6f, 0xe0, 0x9d}};
constexpr GUID media_type_audio = {0x73647561, 0x0000, 0x0010, {0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71}};
constexpr GUID audio_format_opus = {0x0000704f, 0x0000, 0x0010, {0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71}};
constexpr GUID audio_format_pcm = {0x00000001, 0x0000, 0x0010, {0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71}};
constexpr GUID audio_format_float = {0x00000003, 0x0000, 0x0010, {0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71}};

constexpr HRESULT mf_not_accepting = static_cast<HRESULT>(0xC00D36B5L);
constexpr HRESULT mf_need_more_input = static_cast<HRESULT>(0xC00D6D72L);
constexpr std::uint32_t opus_rate = 48000u;
constexpr std::size_t held_back_samples = 480u; // the 10 ms the decoder keeps until more input comes

template <class T>
class ComPtr {
public:
    ComPtr() = default;
    ComPtr(const ComPtr&) = delete;
    ComPtr& operator=(const ComPtr&) = delete;
    ~ComPtr() { reset(); }

    void reset() noexcept
    {
        if (ptr_ != nullptr) {
            ptr_->Release();
            ptr_ = nullptr;
        }
    }
    T** put() noexcept
    {
        reset();
        return &ptr_;
    }
    T* get() const noexcept { return ptr_; }
    T* operator->() const noexcept { return ptr_; }
    explicit operator bool() const noexcept { return ptr_ != nullptr; }

private:
    T* ptr_ = nullptr;
};

struct MediaFoundation {
    HRESULT(WINAPI* create_media_type)(IMFMediaType**) = nullptr;
    HRESULT(WINAPI* create_sample)(IMFSample**) = nullptr;
    HRESULT(WINAPI* create_buffer)(DWORD, IMFMediaBuffer**) = nullptr;
    HRESULT(WINAPI* decoder_class)(REFCLSID, REFIID, LPVOID*) = nullptr;

    bool ready() const noexcept
    {
        return create_media_type != nullptr && create_sample != nullptr && create_buffer != nullptr &&
               decoder_class != nullptr;
    }
};

MediaFoundation media_foundation_api;

template <class Fn>
void find(HMODULE module, const char* name, Fn& out) noexcept
{
    out = reinterpret_cast<Fn>(reinterpret_cast<void*>(::GetProcAddress(module, name)));
}

BOOL WINAPI load_media_foundation_once(PINIT_ONCE, PVOID, PVOID*) noexcept
{
    // Both stay loaded for the life of the process, like winmm.dll.
    const HMODULE platform = ::LoadLibraryExW(L"mfplat.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
    const HMODULE decoder = ::LoadLibraryExW(L"MSOpusDecoder.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (platform != nullptr && decoder != nullptr) {
        find(platform, "MFCreateMediaType", media_foundation_api.create_media_type);
        find(platform, "MFCreateSample", media_foundation_api.create_sample);
        find(platform, "MFCreateMemoryBuffer", media_foundation_api.create_buffer);
        find(decoder, "DllGetClassObject", media_foundation_api.decoder_class);
    }
    return TRUE;
}

const MediaFoundation& media_foundation() noexcept
{
    static INIT_ONCE once = INIT_ONCE_STATIC_INIT;
    ::InitOnceExecuteOnce(&once, load_media_foundation_once, nullptr, nullptr);
    return media_foundation_api;
}

// What the decoder hands back: 32-bit float or 16-bit PCM, turned into 16-bit.
struct Decoded {
    std::vector<std::int16_t> pcm;
    bool is_float = true;

    bool append(const BYTE* bytes, DWORD length, std::size_t limit)
    {
        if (length == 0u)
            return true;
        if (bytes == nullptr || pcm.size() > limit)
            return false;
        const std::size_t remaining = limit - pcm.size();
        if (is_float) {
            const std::size_t count = length / sizeof(float);
            if (count > remaining)
                return false;
            for (std::size_t i = 0; i < count; ++i) {
                float value = 0.0f;
                std::memcpy(&value, bytes + i * sizeof(float), sizeof(float));
                if (!std::isfinite(value))
                    value = 0.0f;
                value = std::clamp(value, -1.0f, 1.0f);
                pcm.push_back(static_cast<std::int16_t>(std::lround(value * 32767.0f)));
            }
        } else {
            const std::size_t count = length / sizeof(std::int16_t);
            if (count > remaining)
                return false;
            for (std::size_t i = 0; i < count; ++i) {
                std::int16_t value = 0;
                std::memcpy(&value, bytes + i * sizeof(std::int16_t), sizeof(std::int16_t));
                pcm.push_back(value);
            }
        }
        return true;
    }
};

// Takes everything the decoder has ready. False on an error other than "give me more input".
bool pull(IMFTransform* decoder, IMFSample* sample, IMFMediaBuffer* buffer, Decoded& out, std::size_t limit)
{
    for (;;) {
        if (FAILED(buffer->SetCurrentLength(0u)))
            return false;
        MFT_OUTPUT_DATA_BUFFER data{};
        data.pSample = sample;
        DWORD status = 0;
        const HRESULT result = decoder->ProcessOutput(0u, 1u, &data, &status);
        if (data.pEvents != nullptr)
            data.pEvents->Release();
        if (result == mf_need_more_input)
            return true;
        if (FAILED(result))
            return false;
        BYTE* bytes = nullptr;
        DWORD length = 0;
        if (FAILED(buffer->Lock(&bytes, nullptr, &length)))
            return false;
        bool ok = false;
        {
            // Unlocked also when the copy cannot get its memory.
            struct Unlock {
                IMFMediaBuffer* locked;
                ~Unlock() { locked->Unlock(); }
            } unlock{buffer};
            ok = out.append(bytes, length, limit);
        }
        if (!ok)
            return false;
    }
}

bool push(const MediaFoundation& mf, IMFTransform* decoder, std::span<const std::uint8_t> packet,
          LONGLONG time, LONGLONG duration, IMFSample* out_sample, IMFMediaBuffer* out_buffer, Decoded& out,
          std::size_t limit)
{
    ComPtr<IMFSample> sample;
    ComPtr<IMFMediaBuffer> buffer;
    if (FAILED(mf.create_sample(sample.put())) ||
        FAILED(mf.create_buffer(static_cast<DWORD>(packet.size()), buffer.put())))
        return false;
    BYTE* bytes = nullptr;
    if (FAILED(buffer->Lock(&bytes, nullptr, nullptr)))
        return false;
    std::memcpy(bytes, packet.data(), packet.size());
    buffer->Unlock();
    if (FAILED(buffer->SetCurrentLength(static_cast<DWORD>(packet.size()))) ||
        FAILED(sample->AddBuffer(buffer.get())) || FAILED(sample->SetSampleTime(time)) ||
        FAILED(sample->SetSampleDuration(duration)))
        return false;
    HRESULT result = decoder->ProcessInput(0u, sample.get(), 0u);
    if (result == mf_not_accepting) {
        if (!pull(decoder, out_sample, out_buffer, out, limit))
            return false;
        result = decoder->ProcessInput(0u, sample.get(), 0u);
    }
    return SUCCEEDED(result) && pull(decoder, out_sample, out_buffer, out, limit);
}

std::optional<std::vector<std::int16_t>> decode(const OggOpusStream& stream)
{
    const MediaFoundation& mf = media_foundation();
    if (!mf.ready())
        return std::nullopt;

    ComPtr<IClassFactory> factory;
    ComPtr<IMFTransform> decoder;
    if (FAILED(mf.decoder_class(clsid_opus_decoder, iid_class_factory, reinterpret_cast<void**>(factory.put()))) ||
        FAILED(factory->CreateInstance(nullptr, iid_mf_transform, reinterpret_cast<void**>(decoder.put()))))
        return std::nullopt;

    // With the OpusHead packet as the type's user data the decoder drops the
    // pre-skip itself, so its output starts at the stream's first sample.
    ComPtr<IMFMediaType> input;
    if (FAILED(mf.create_media_type(input.put())) || FAILED(input->SetGUID(mt_major_type, media_type_audio)) ||
        FAILED(input->SetGUID(mt_subtype, audio_format_opus)) ||
        FAILED(input->SetUINT32(mt_audio_channels, stream.channels)) ||
        FAILED(input->SetUINT32(mt_audio_rate, opus_rate)) ||
        FAILED(input->SetBlob(mt_user_data, stream.head.data(), static_cast<UINT32>(stream.head.size()))) ||
        FAILED(decoder->SetInputType(0u, input.get(), 0u)))
        return std::nullopt;

    Decoded out;
    {
        ComPtr<IMFMediaType> output;
        GUID subtype{};
        UINT32 channels = 0;
        UINT32 rate = 0;
        UINT32 bits = 0;
        if (FAILED(decoder->GetOutputAvailableType(0u, 0u, output.put())) ||
            FAILED(output->GetGUID(mt_subtype, &subtype)) ||
            FAILED(output->GetUINT32(mt_audio_channels, &channels)) ||
            FAILED(output->GetUINT32(mt_audio_rate, &rate)) || FAILED(output->GetUINT32(mt_audio_bits, &bits)) ||
            channels != stream.channels || rate != opus_rate)
            return std::nullopt;
        if (::IsEqualGUID(subtype, audio_format_float) && bits == 32u)
            out.is_float = true;
        else if (::IsEqualGUID(subtype, audio_format_pcm) && bits == 16u)
            out.is_float = false;
        else
            return std::nullopt;
        if (FAILED(decoder->SetOutputType(0u, output.get(), 0u)))
            return std::nullopt;
    }
    // The header's output gain needs nothing here: the decoder was given the
    // header and applies it, as it drops the pre-skip.

    // The decoder writes into a buffer given to it. One that wants to hand out
    // its own is not a decoder this code knows.
    MFT_OUTPUT_STREAM_INFO info{};
    if (FAILED(decoder->GetOutputStreamInfo(0u, &info)) ||
        (info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES)) != 0u)
        return std::nullopt;
    // One packet decodes to at most 120 ms: 5760 samples a channel, 4 bytes each.
    const DWORD out_bytes =
        std::max<DWORD>(info.cbSize, static_cast<DWORD>(max_packet_samples * 2u * sizeof(float)));
    ComPtr<IMFSample> out_sample;
    ComPtr<IMFMediaBuffer> out_buffer;
    if (FAILED(mf.create_sample(out_sample.put())) || FAILED(mf.create_buffer(out_bytes, out_buffer.put())) ||
        FAILED(out_sample->AddBuffer(out_buffer.get())))
        return std::nullopt;

    const std::size_t wanted = static_cast<std::size_t>(stream.samples) * stream.channels;
    // No decoder can hand over more than the packets hold, plus the one empty frame below.
    std::size_t held = 0;
    {
        std::size_t offset = 0;
        for (const std::uint32_t size : stream.sizes) {
            held += opus_packet_samples(std::span<const std::uint8_t>(stream.bytes.data() + offset, size));
            offset += size;
        }
    }
    const std::size_t limit = (held + max_packet_samples) * stream.channels;
    out.pcm.reserve(wanted);
    (void)decoder->ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0u);

    LONGLONG time = 0;
    std::size_t at = 0;
    std::uint8_t last_toc = 0;
    for (const std::uint32_t size : stream.sizes) {
        if (out.pcm.size() >= wanted) // the stream ends before its packets do
            break;
        const std::span<const std::uint8_t> packet(stream.bytes.data() + at, size);
        at += size;
        last_toc = packet[0];
        const LONGLONG duration = static_cast<LONGLONG>(opus_packet_samples(packet)) * 10000000ll / opus_rate;
        if (!push(mf, decoder.get(), packet, time, duration, out_sample.get(), out_buffer.get(), out, limit))
            return std::nullopt;
        time += duration;
    }
    // The decoder keeps the last 10 ms back until more input comes. One empty
    // frame of the last packet's kind brings it out; what that frame itself
    // decodes to lies past the stream's end and is cut below. A decoder that
    // will not take the empty frame costs those 10 ms and no more.
    if (out.pcm.size() < wanted) {
        const std::uint8_t empty_frame = static_cast<std::uint8_t>(last_toc & 0xFCu);
        (void)push(mf, decoder.get(), std::span<const std::uint8_t>(&empty_frame, 1u), time, 0, out_sample.get(),
                   out_buffer.get(), out, limit);
    }
    (void)decoder->ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0u);
    (void)decoder->ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0u);
    if (!pull(decoder.get(), out_sample.get(), out_buffer.get(), out, limit))
        return std::nullopt;

    // A sound short by more than those 10 ms did not decode: it is not handed
    // on as a shorter one filled up with silence.
    if (out.pcm.size() + held_back_samples * stream.channels < wanted)
        return std::nullopt;
    // Exactly as long as the stream says, whatever the decoder held back or added.
    out.pcm.resize(wanted, 0);
    return std::move(out.pcm);
}

#else
// PengVIn Linux port: the packets go to libvise's Rust side (vise/src/opus.rs), which decodes
// them with opus-pure, the decoder PengVIn itself uses: no system library is needed. Like the
// Windows decoder given the OpusHead, it drops the pre-skip and applies the output gain.

constexpr std::uint32_t opus_rate = 48000u;

std::optional<std::vector<std::int16_t>> decode(const OggOpusStream& stream)
{
    // The decoder keeps nothing back, so the stream decodes to exactly its length or fails.
    std::vector<std::int16_t> pcm(static_cast<std::size_t>(stream.samples) * stream.channels);
    const std::ptrdiff_t frames =
        vise_opus_decode_s16(stream.channels, stream.bytes.data(), stream.bytes.size(), stream.sizes.data(),
                             stream.sizes.size(), stream.pre_skip, stream.output_gain_q8, pcm.data(),
                             static_cast<std::size_t>(stream.samples));
    if (frames < 0 || static_cast<std::uint64_t>(frames) != stream.samples)
        return std::nullopt;
    return pcm;
}

#endif // _WIN32

void put_u16(std::vector<std::uint8_t>& out, std::uint16_t value)
{
    out.push_back(static_cast<std::uint8_t>(value & 0xFFu));
    out.push_back(static_cast<std::uint8_t>(value >> 8));
}

void put_u32(std::vector<std::uint8_t>& out, std::uint32_t value)
{
    put_u16(out, static_cast<std::uint16_t>(value & 0xFFFFu));
    put_u16(out, static_cast<std::uint16_t>(value >> 16));
}

void put_tag(std::vector<std::uint8_t>& out, const char* tag)
{
    out.insert(out.end(), tag, tag + 4);
}

} // namespace

std::uint32_t ogg_page_crc(std::span<const std::uint8_t> page) noexcept
{
    std::uint32_t crc = 0;
    for (std::size_t i = 0; i < page.size(); ++i) {
        const std::uint8_t byte = i >= 22u && i < 26u ? std::uint8_t{0} : page[i];
        crc = (crc << 8) ^ crc_table[((crc >> 24) ^ byte) & 0xFFu];
    }
    return crc;
}

std::uint32_t opus_packet_samples(std::span<const std::uint8_t> packet) noexcept
{
    if (packet.empty())
        return 0u;
    const std::uint32_t config = packet[0] >> 3;
    std::uint32_t frame = 0;
    if (config < 12u) {
        constexpr std::array<std::uint32_t, 4> silk = {480u, 960u, 1920u, 2880u};
        frame = silk[config & 3u];
    } else if (config < 16u) {
        frame = (config & 1u) != 0u ? 960u : 480u;
    } else {
        frame = 120u << (config & 3u);
    }
    std::uint32_t frames = 0;
    if (!frames_fit(packet, frames))
        return 0u;
    const std::uint32_t samples = frame * frames;
    return samples <= max_packet_samples ? samples : 0u;
}

std::optional<OggOpusStream> parse_ogg_opus(std::span<const std::uint8_t> file) noexcept
{
    try {
        return parse(file);
    } catch (...) {
        return std::nullopt;
    }
}

bool opus_decoder_available() noexcept
{
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    return media_foundation().ready();
#else
    return true; // PengVIn Linux port: opus-pure is built into libvise
#endif
}

std::optional<std::vector<std::uint8_t>> decode_ogg_opus_to_wav(std::span<const std::uint8_t> file) noexcept
{
    try {
        const std::optional<OggOpusStream> stream = parse(file);
        if (!stream)
            return std::nullopt;
        const std::optional<std::vector<std::int16_t>> pcm = decode(*stream);
        if (!pcm)
            return std::nullopt;

        constexpr std::size_t max_wav_samples =
            (static_cast<std::size_t>(std::numeric_limits<std::uint32_t>::max()) - 44u) / sizeof(std::int16_t);
        if (pcm->size() > max_wav_samples)
            return std::nullopt;
        const std::uint32_t data_bytes = static_cast<std::uint32_t>(pcm->size() * sizeof(std::int16_t));
        const std::uint16_t block = static_cast<std::uint16_t>(stream->channels * sizeof(std::int16_t));
        std::vector<std::uint8_t> wav;
        wav.reserve(44u + data_bytes);
        put_tag(wav, "RIFF");
        put_u32(wav, 36u + data_bytes);
        put_tag(wav, "WAVE");
        put_tag(wav, "fmt ");
        put_u32(wav, 16u);
        put_u16(wav, 1u); // PCM
        put_u16(wav, stream->channels);
        put_u32(wav, opus_rate);
        put_u32(wav, opus_rate * block);
        put_u16(wav, block);
        put_u16(wav, 16u);
        put_tag(wav, "data");
        put_u32(wav, data_bytes);
        const auto* bytes = reinterpret_cast<const std::uint8_t*>(pcm->data());
        wav.insert(wav.end(), bytes, bytes + data_bytes);
        return wav;
    } catch (...) {
        return std::nullopt;
    }
}

} // namespace vise::luau
