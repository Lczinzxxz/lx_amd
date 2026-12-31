// A port of scripts/ui_kit_swf_font.py. The arithmetic follows the Python
// step for step (same order of operations, same rounding) so both give the
// same bitmaps; scripts/test-swf-raster.py compares them on the game's file.

#include <vise/swf_raster.hpp>

#include <algorithm>
#include <cmath>
#include <map>
#include <optional>

namespace vise::swf {

namespace {

constexpr double kEm = 20480.0; // DefineFont3 EM square in twips (1024 * 20)
constexpr int kSub = 8;         // sub-scanlines per pixel row
constexpr std::size_t kMaxGlyphPoints = 1u << 18;
constexpr int32_t kMaxGlyphSide = 8192;

struct Bits {
    std::span<const uint8_t> d;
    std::size_t p = 0u;
    int bit = 0;
    bool bad = false;

    void align() noexcept
    {
        if (bit) {
            ++p;
            bit = 0;
        }
    }

    uint32_t ub(int n) noexcept
    {
        uint32_t v = 0u;
        for (int i = 0; i < n; ++i) {
            if (p >= d.size()) {
                bad = true;
                return 0u;
            }
            v = (v << 1) | ((d[p] >> (7 - bit)) & 1u);
            if (++bit == 8) {
                bit = 0;
                ++p;
            }
        }
        return v;
    }

    int32_t sb(int n) noexcept
    {
        if (n == 0)
            return 0;
        int64_t v = ub(n);
        if (v & (int64_t{1} << (n - 1)))
            v -= int64_t{1} << n;
        return static_cast<int32_t>(v);
    }
};

bool read_u16(std::span<const uint8_t> d, std::size_t pos, uint32_t& out) noexcept
{
    if (pos > d.size() || d.size() - pos < 2u)
        return false;
    out = static_cast<uint32_t>(d[pos]) | (static_cast<uint32_t>(d[pos + 1u]) << 8);
    return true;
}

bool read_u32(std::span<const uint8_t> d, std::size_t pos, uint32_t& out) noexcept
{
    uint32_t lo = 0u;
    uint32_t hi = 0u;
    if (!read_u16(d, pos, lo) || !read_u16(d, pos + 2u, hi))
        return false;
    out = lo | (hi << 16);
    return true;
}

bool read_i16(std::span<const uint8_t> d, std::size_t pos, int32_t& out) noexcept
{
    uint32_t v = 0u;
    if (!read_u16(d, pos, v))
        return false;
    out = static_cast<int16_t>(static_cast<uint16_t>(v));
    return true;
}

char lower(char c) noexcept
{
    return (c >= 'A' && c <= 'Z') ? static_cast<char>(c - 'A' + 'a') : c;
}

bool same_ci(std::string_view a, std::string_view b) noexcept
{
    if (a.size() != b.size())
        return false;
    for (std::size_t i = 0; i < a.size(); ++i) {
        if (lower(a[i]) != lower(b[i]))
            return false;
    }
    return true;
}

struct Font {
    std::string name;
    std::vector<std::pair<std::size_t, std::size_t>> shapes; // body offsets
    std::vector<uint32_t> codes;
    int32_t ascent = 0;
    int32_t descent = 0;
    int32_t leading = 0;
    std::vector<int32_t> adv;
};

std::optional<Font> parse_font3(std::span<const uint8_t> d, std::size_t pos)
{
    Font font;
    pos += 2u; // font id
    if (pos + 3u > d.size())
        return std::nullopt;
    const uint8_t flags = d[pos];
    pos += 2u; // flags + language code
    const std::size_t name_len = d[pos];
    pos += 1u;
    if (pos + name_len > d.size())
        return std::nullopt;
    for (std::size_t i = 0; i < name_len && d[pos + i] != 0u; ++i)
        font.name.push_back(static_cast<char>(d[pos + i]));
    pos += name_len;
    uint32_t n = 0u;
    if (!read_u16(d, pos, n))
        return std::nullopt;
    pos += 2u;
    if (n == 0u)
        return font; // no glyphs: nothing more to read
    const bool wide_off = (flags & 8u) != 0u;
    const bool wide_code = (flags & 4u) != 0u;
    const bool has_layout = (flags & 0x80u) != 0u;
    const std::size_t osz = wide_off ? 4u : 2u;
    const auto offset_at = [&](std::size_t at, uint32_t& out) {
        return wide_off ? read_u32(d, at, out) : read_u16(d, at, out);
    };
    const std::size_t table_start = pos;
    std::vector<uint32_t> offs(n);
    for (uint32_t i = 0; i < n; ++i) {
        if (!offset_at(pos + i * osz, offs[i]))
            return std::nullopt;
    }
    pos += n * osz;
    uint32_t code_off = 0u;
    if (!offset_at(pos, code_off))
        return std::nullopt;
    pos += osz;
    // The glyph shapes follow the offset table, in order, and end where the
    // code table starts; all of it inside the font's tag.
    const std::size_t table_len = static_cast<std::size_t>(n + 1u) * osz;
    for (uint32_t i = 0; i < n; ++i) {
        const uint32_t next = i + 1u < n ? offs[i + 1u] : code_off;
        if (offs[i] < table_len || offs[i] > next)
            return std::nullopt;
    }
    if (code_off > d.size() - table_start)
        return std::nullopt;
    for (uint32_t i = 0; i < n; ++i) {
        const std::size_t s = table_start + offs[i];
        const std::size_t e = table_start + (i + 1u < n ? offs[i + 1u] : code_off);
        font.shapes.emplace_back(s, e);
    }
    std::size_t cpos = table_start + code_off;
    for (uint32_t i = 0; i < n; ++i) {
        uint32_t code = 0u;
        if (wide_code) {
            if (!read_u16(d, cpos, code))
                return std::nullopt;
            cpos += 2u;
        } else {
            if (cpos >= d.size())
                return std::nullopt;
            code = d[cpos];
            cpos += 1u;
        }
        font.codes.push_back(code);
    }
    font.adv.assign(n, 0);
    if (has_layout) {
        if (!read_i16(d, cpos, font.ascent) || !read_i16(d, cpos + 2u, font.descent) ||
            !read_i16(d, cpos + 4u, font.leading))
            return std::nullopt;
        cpos += 6u;
        for (uint32_t i = 0; i < n; ++i) {
            if (!read_i16(d, cpos + 2u * i, font.adv[i]))
                return std::nullopt;
        }
    }
    return font;
}

bool file_body(std::span<const uint8_t> file, std::span<const uint8_t>& body, std::string& reason)
{
    if (file.size() < 8u) {
        reason = "not a GFX file (too short)";
        return false;
    }
    const auto sig = [&](const char* s) {
        return file[0] == static_cast<uint8_t>(s[0]) && file[1] == static_cast<uint8_t>(s[1]) &&
               file[2] == static_cast<uint8_t>(s[2]);
    };
    if (sig("CWS") || sig("CFX")) {
        reason = "packed (zlib) GFX files are not read";
        return false;
    }
    if (!sig("FWS") && !sig("GFX")) {
        reason = "not a GFX file";
        return false;
    }
    body = file.subspan(8u);
    return true;
}

// Every DefineFont3 in file order, names made unique as the Python tool does.
bool load_fonts(std::span<const uint8_t> body, std::vector<Font>& fonts)
{
    Bits br{body};
    const int n = static_cast<int>(br.ub(5));
    for (int i = 0; i < 4; ++i)
        (void)br.ub(n);
    br.align();
    if (br.bad || br.p + 4u > body.size())
        return false;
    uint64_t pos = br.p + 4u; // frame rate + frame count
    while (pos + 2u <= body.size()) {
        uint32_t header = 0u;
        (void)read_u16(body, static_cast<std::size_t>(pos), header);
        pos += 2u;
        const uint32_t code = header >> 6;
        uint64_t length = header & 63u;
        if (length == 63u) {
            uint32_t longer = 0u;
            if (!read_u32(body, static_cast<std::size_t>(pos), longer))
                return false;
            length = longer;
            pos += 4u;
        }
        if (length > body.size() - pos)
            return false;
        const uint64_t end = pos + length;
        if (code == 0u)
            break;
        if (code == 75u) {
            // Read from the tag's own bytes: nothing of the next tag is font data.
            auto font = parse_font3(body.first(static_cast<std::size_t>(end)),
                                    static_cast<std::size_t>(pos));
            if (font) {
                const std::string base = font->name;
                std::string name = base;
                const auto taken = [&fonts](const std::string& text) {
                    return std::any_of(fonts.begin(), fonts.end(),
                                       [&text](const Font& f) { return f.name == text; });
                };
                for (int k = 2; taken(name); ++k)
                    name = base + "#" + std::to_string(k);
                font->name = name;
                fonts.push_back(std::move(*font));
            }
        }
        pos = end;
    }
    return true;
}

struct Point {
    double x;
    double y;
};
struct Run {
    int weight = 0;
    std::vector<Point> pts;
};

// _glyph_edges: polylines in twips (y down) with their winding weight.
bool glyph_edges(std::span<const uint8_t> d,
                 std::size_t s,
                 std::size_t e,
                 std::vector<Run>& out,
                 std::string& reason)
{
    if (s > e || e > d.size()) {
        reason = "a glyph outline lies outside its font";
        return false;
    }
    d = d.first(e); // the outline and its end record are the glyph's own bytes
    Bits br{d, s};
    int nfill = static_cast<int>(br.ub(4));
    int nline = static_cast<int>(br.ub(4));
    int64_t x = 0; // the pen stays whole: curve ends are sums of whole deltas
    int64_t y = 0;
    uint32_t fill0 = 0u;
    uint32_t fill1 = 0u;
    std::vector<Run> runs;
    Run* cur = nullptr;
    std::size_t points = 0u;
    const auto weight = [&]() { return (fill1 ? 1 : 0) - (fill0 ? 1 : 0); };
    const auto new_run = [&](int w) {
        runs.push_back(Run{w, {Point{static_cast<double>(x), static_cast<double>(y)}}});
        cur = &runs.back();
        ++points;
    };
    while (true) {
        if (br.bad)
            break;
        if (points > kMaxGlyphPoints) {
            reason = "a glyph outline is too long";
            return false;
        }
        const uint32_t edge = br.ub(1);
        if (!edge) {
            const uint32_t fl = br.ub(5);
            if (fl == 0u)
                break;
            if (fl & 1u) {
                const int nb = static_cast<int>(br.ub(5));
                x = br.sb(nb);
                y = br.sb(nb);
                cur = nullptr;
            }
            if (fl & 2u)
                fill0 = br.ub(nfill);
            if (fl & 4u)
                fill1 = br.ub(nfill);
            if (fl & 8u)
                (void)br.ub(nline);
            if (fl & 16u) {
                br.align();
                std::size_t p = br.p;
                if (p >= d.size()) {
                    br.bad = true;
                    break;
                }
                uint32_t count = d[p];
                p += 1u;
                if (count == 0xFFu) {
                    if (!read_u16(d, p, count)) {
                        br.bad = true;
                        break;
                    }
                    p += 2u;
                }
                for (uint32_t i = 0; i < count; ++i) {
                    if (p >= d.size()) {
                        br.bad = true;
                        break;
                    }
                    const uint8_t type = d[p];
                    p += 1u;
                    if (type != 0u || d.size() - p < 3u) {
                        br.bad = true;
                        break;
                    }
                    p += 3u;
                }
                if (br.bad || p >= d.size()) {
                    br.bad = true;
                    break;
                }
                uint32_t lines = d[p];
                p += 1u;
                if (lines == 0xFFu) {
                    if (!read_u16(d, p, lines)) {
                        br.bad = true;
                        break;
                    }
                    p += 2u;
                }
                const std::size_t line_bytes = static_cast<std::size_t>(lines) * 5u;
                if (line_bytes > d.size() - p) {
                    br.bad = true;
                    break;
                }
                br.p = p + line_bytes;
                br.bit = 0;
                nfill = static_cast<int>(br.ub(4));
                nline = static_cast<int>(br.ub(4));
            }
            new_run(weight());
            continue;
        }
        if (!cur)
            new_run(weight());
        if (br.ub(1)) { // straight
            const int nb = static_cast<int>(br.ub(4)) + 2;
            int32_t dx = 0;
            int32_t dy = 0;
            if (br.ub(1)) {
                dx = br.sb(nb);
                dy = br.sb(nb);
            } else if (br.ub(1)) {
                dy = br.sb(nb);
            } else {
                dx = br.sb(nb);
            }
            x += dx;
            y += dy;
            cur->pts.push_back(Point{static_cast<double>(x), static_cast<double>(y)});
            ++points;
        } else { // quadratic curve, flattened in 8 steps
            const int nb = static_cast<int>(br.ub(4)) + 2;
            const int64_t cxi = x + br.sb(nb);
            const int64_t cyi = y + br.sb(nb);
            const int64_t axi = cxi + br.sb(nb);
            const int64_t ayi = cyi + br.sb(nb);
            const double x0 = static_cast<double>(x);
            const double y0 = static_cast<double>(y);
            const double cx = static_cast<double>(cxi);
            const double cy = static_cast<double>(cyi);
            const double ax = static_cast<double>(axi);
            const double ay = static_cast<double>(ayi);
            constexpr int steps = 8;
            for (int k = 1; k <= steps; ++k) {
                const double t = static_cast<double>(k) / steps;
                const double u = 1 - t;
                cur->pts.push_back(Point{u * u * x0 + 2 * u * t * cx + t * t * ax,
                                         u * u * y0 + 2 * u * t * cy + t * t * ay});
            }
            points += steps;
            x = axi;
            y = ayi;
        }
    }
    if (br.bad) { // ran out of the glyph's bytes before its end record
        reason = "a glyph outline has no end";
        return false;
    }
    out.clear();
    for (auto& run : runs) {
        if (run.weight != 0 && run.pts.size() > 1u)
            out.push_back(std::move(run));
    }
    return true;
}

// _coverage: pixel = twip * scale + (ox, oy); non-zero winding, kSub rows.
std::vector<uint8_t> coverage(const std::vector<Run>& runs,
                              double scale,
                              double ox,
                              double oy,
                              int32_t w,
                              int32_t h)
{
    struct Seg {
        double x0, y0, x1, y1;
        int wt;
    };
    std::vector<Seg> segs;
    for (const auto& run : runs) {
        for (std::size_t i = 0; i + 1u < run.pts.size(); ++i) {
            const double ax = run.pts[i].x * scale + ox;
            const double ay = run.pts[i].y * scale + oy;
            const double bx = run.pts[i + 1u].x * scale + ox;
            const double by = run.pts[i + 1u].y * scale + oy;
            if (!std::isfinite(ax) || !std::isfinite(ay) || !std::isfinite(bx) ||
                !std::isfinite(by))
                continue;
            if (ay != by)
                segs.push_back(Seg{ax, ay, bx, by, run.weight});
        }
    }
    const std::size_t cells = static_cast<std::size_t>(w) * static_cast<std::size_t>(h);
    std::vector<uint8_t> out(cells, 0u);
    if (segs.empty())
        return out;
    std::vector<double> cov(cells, 0.0);
    struct Cross {
        double x;
        int w;
    };
    std::vector<Cross> xs;
    for (int32_t row = 0; row < h; ++row) {
        for (int s = 0; s < kSub; ++s) {
            const double sy = static_cast<double>(row) + (static_cast<double>(s) + 0.5) / kSub;
            xs.clear();
            for (const auto& seg : segs) {
                if (seg.y0 < seg.y1) {
                    if (seg.y0 <= sy && sy < seg.y1) {
                        const double t = (sy - seg.y0) / (seg.y1 - seg.y0);
                        const double cx = seg.x0 + t * (seg.x1 - seg.x0);
                        if (std::isfinite(cx))
                            xs.push_back(Cross{cx, seg.wt});
                    }
                } else if (seg.y1 <= sy && sy < seg.y0) {
                    const double t = (sy - seg.y0) / (seg.y1 - seg.y0);
                    const double cx = seg.x0 + t * (seg.x1 - seg.x0);
                    if (std::isfinite(cx))
                        xs.push_back(Cross{cx, -seg.wt});
                }
            }
            if (xs.empty())
                continue;
            std::sort(xs.begin(), xs.end(), [](const Cross& a, const Cross& b) {
                return a.x < b.x || (a.x == b.x && a.w < b.w);
            });
            int wind = 0;
            double sx = 0.0;
            const std::size_t base = static_cast<std::size_t>(row) * static_cast<std::size_t>(w);
            for (const auto& cross : xs) {
                const int prev = wind;
                wind += cross.w;
                if (prev == 0 && wind != 0) {
                    sx = cross.x;
                } else if (prev != 0 && wind == 0) {
                    double a = sx;
                    double b = cross.x;
                    if (!std::isfinite(a) || !std::isfinite(b) || b <= 0.0 ||
                        a >= static_cast<double>(w) || a >= b)
                        continue;
                    a = std::max(a, 0.0);
                    b = std::min(b, static_cast<double>(w));
                    const int32_t ia = std::clamp<int32_t>(static_cast<int32_t>(a), 0, w - 1);
                    const int32_t ib = std::clamp<int32_t>(static_cast<int32_t>(b), ia, w);
                    if (ia == ib) {
                        cov[base + ia] += (b - a);
                    } else {
                        cov[base + ia] += (static_cast<double>(ia + 1) - a);
                        for (int32_t ix = ia + 1; ix < ib; ++ix)
                            cov[base + ix] += 1.0;
                        if (ib < w)
                            cov[base + ib] += (b - static_cast<double>(ib));
                    }
                }
            }
        }
    }
    const double k = 255.0 / kSub;
    for (std::size_t i = 0; i < cells; ++i) {
        const double v = cov[i] * k + 0.5;
        out[i] = static_cast<uint8_t>(std::clamp(static_cast<int64_t>(v), int64_t{0}, int64_t{255}));
    }
    return out;
}

int32_t round_half_even(double v) noexcept
{
    return static_cast<int32_t>(std::nearbyint(v));
}

} // namespace

bool rasterize_font(std::span<const uint8_t> file,
                    std::string_view font_name,
                    int32_t px,
                    std::span<const uint32_t> codes,
                    FontRaster& out,
                    std::string& reason)
{
    out = {};
    if (px < 1 || px > kMaxPx) {
        reason = "font size " + std::to_string(px) + " is out of range (1-" +
                 std::to_string(kMaxPx) + ")";
        return false;
    }
    std::span<const uint8_t> body;
    if (!file_body(file, body, reason))
        return false;
    std::vector<Font> fonts;
    if (!load_fonts(body, fonts)) {
        reason = "the GFX file is cut short";
        return false;
    }
    const Font* font = nullptr;
    for (const auto& f : fonts) {
        if (f.name == font_name) {
            font = &f;
            break;
        }
    }
    if (!font) {
        for (const auto& f : fonts) {
            if (same_ci(f.name, font_name)) {
                font = &f;
                break;
            }
        }
    }
    if (!font) {
        reason = "the GFX file has no font " + std::string(font_name);
        return false;
    }

    if (font->ascent < 0 || font->descent < 0) {
        reason = "font " + font->name + " has broken metrics";
        return false;
    }
    const double scale = static_cast<double>(px) / kEm;
    const int32_t asc_t = font->ascent ? font->ascent : static_cast<int32_t>(0.8 * kEm);
    const int32_t desc_t = font->descent ? font->descent : static_cast<int32_t>(0.2 * kEm);
    FontRaster raster;
    raster.ascent = static_cast<int32_t>(std::ceil(asc_t * scale));
    raster.descent = static_cast<int32_t>(std::ceil(desc_t * scale));
    raster.line = round_half_even((asc_t + desc_t + font->leading) * scale);
    raster.line = std::max(raster.line, raster.ascent + raster.descent);
    const int32_t height = raster.ascent + raster.descent + 2 * kPad;
    if (raster.ascent < 0 || raster.descent < 0 || height < 1 || height > kMaxGlyphSide) {
        reason = "font " + font->name + " has broken metrics";
        return false;
    }

    std::vector<Run> runs;
    for (const uint32_t code : codes) {
        std::size_t gi = font->codes.size();
        for (std::size_t i = 0; i < font->codes.size(); ++i) {
            if (font->codes[i] == code) {
                gi = i;
                break;
            }
        }
        if (gi == font->codes.size())
            continue;
        const auto [s, e] = font->shapes[gi];
        if (s >= body.size()) {
            reason = "font " + font->name + " points past the end of the file";
            return false;
        }
        if (!glyph_edges(body, s, e, runs, reason))
            return false;
        GlyphBitmap glyph;
        glyph.code = code;
        glyph.advance = round_half_even(font->adv[gi] * scale);
        glyph.h = height;
        bool any = false;
        double min_x = 0.0;
        double max_x = 0.0;
        for (const auto& run : runs) {
            for (const auto& point : run.pts) {
                if (!any || point.x < min_x)
                    min_x = point.x;
                if (!any || point.x > max_x)
                    max_x = point.x;
                any = true;
            }
        }
        if (!any) {
            glyph.w = 2 * kPad;
            glyph.xoff = -kPad;
            glyph.alpha.assign(static_cast<std::size_t>(glyph.w) * static_cast<std::size_t>(height),
                               0u);
            raster.glyphs.push_back(std::move(glyph));
            continue;
        }
        const double left = std::floor(min_x * scale) - kPad;
        const double right = std::ceil(max_x * scale) + kPad;
        if (!(right - left <= kMaxGlyphSide) || left < -1e9 || right > 1e9) {
            reason = "a glyph of font " + font->name + " is too wide";
            return false;
        }
        const int32_t xmin = static_cast<int32_t>(left);
        const int32_t xmax = static_cast<int32_t>(right);
        glyph.w = std::max(xmax - xmin, 1);
        glyph.xoff = xmin;
        glyph.alpha = coverage(runs, scale, static_cast<double>(-xmin),
                               static_cast<double>(raster.ascent + kPad), glyph.w, height);
        raster.glyphs.push_back(std::move(glyph));
    }
    out = std::move(raster);
    return true;
}


// ---------------------------------------------------------------------------
// Button icons: a port of scripts/ui_kit_swf_icons.py, step for step.
// ---------------------------------------------------------------------------

namespace {

constexpr std::size_t kMaxShapePoints = 1u << 20;
constexpr int kMaxSpriteDepth = 16;
// Work one icon may take: a part placed costs 1, a shape also its points.
constexpr std::size_t kMaxIconWork = 1u << 21;
// Colour transform terms past this are refused (keeps the products in range).
constexpr int64_t kMaxCxTerm = int64_t{1} << 40;
constexpr double kPi = 3.14159265358979311600; // math.pi

struct Matrix {
    double sx = 1.0;
    double r0 = 0.0;
    double r1 = 0.0;
    double sy = 1.0;
    double tx = 0.0;
    double ty = 0.0;
};

struct CxForm {
    int64_t m[4] = {256, 256, 256, 256};
    int64_t a[4] = {0, 0, 0, 0};
};

struct Rgba {
    uint8_t c[4] = {0u, 0u, 0u, 0u};
};

struct LineStyle {
    uint32_t width = 0u;
    Rgba color;
};

struct StyleBlock {
    std::vector<Rgba> fills;
    std::vector<LineStyle> lines;
};

struct ShapeRun {
    std::size_t block = 0u;
    uint32_t f0 = 0u;
    uint32_t f1 = 0u;
    uint32_t ln = 0u;
    std::vector<Point> pts;
};

struct Shape {
    bool ok = true;
    std::vector<StyleBlock> blocks;
    std::vector<ShapeRun> runs;
};

struct Place {
    bool has_char = false;
    uint32_t character = 0u;
    bool has_m = false;
    Matrix m;
    bool has_cx = false;
    CxForm cx;
};

struct Sprite {
    bool ok = true;
    std::vector<Place> places; // by depth
};

struct Library {
    std::map<uint32_t, Shape> shapes;
    std::map<uint32_t, Sprite> sprites;
    std::vector<std::pair<std::string, uint32_t>> exports; // first-seen order, last id
};

int64_t floor_div_256(int64_t v) noexcept
{
    return v >= 0 ? v / 256 : -((-v + 255) / 256);
}

// _tags: calls fn(code, start, length) for each tag from p while p + 2 <=
// end; stops after an end tag. False when a tag header is cut short.
template <typename Fn>
bool walk_tags(std::span<const uint8_t> d, uint64_t p, uint64_t end, Fn&& fn)
{
    while (p + 2u <= end) {
        uint32_t header = 0u;
        if (!read_u16(d, static_cast<std::size_t>(p), header))
            return false;
        p += 2u;
        const uint32_t code = header >> 6;
        uint64_t length = header & 63u;
        if (length == 63u) {
            uint32_t longer = 0u;
            if (!read_u32(d, static_cast<std::size_t>(p), longer))
                return false;
            length = longer;
            p += 4u;
        }
        if (p > end || length > end - p)
            return false; // the tag runs past its file or sprite
        if (!fn(code, p, length))
            return true;
        p += length;
        if (code == 0u)
            return true;
    }
    return true;
}

Matrix read_matrix(Bits& br)
{
    Matrix m;
    if (br.ub(1)) {
        const int n = static_cast<int>(br.ub(5));
        m.sx = br.sb(n) / 65536.0;
        m.sy = br.sb(n) / 65536.0;
    }
    if (br.ub(1)) {
        const int n = static_cast<int>(br.ub(5));
        m.r0 = br.sb(n) / 65536.0;
        m.r1 = br.sb(n) / 65536.0;
    }
    const int n = static_cast<int>(br.ub(5));
    m.tx = br.sb(n);
    m.ty = br.sb(n);
    br.align();
    return m;
}

CxForm read_cxform(Bits& br)
{
    CxForm cx;
    const uint32_t add = br.ub(1);
    const uint32_t mult = br.ub(1);
    const int n = static_cast<int>(br.ub(4));
    if (mult) {
        for (auto& v : cx.m)
            v = br.sb(n);
    }
    if (add) {
        for (auto& v : cx.a)
            v = br.sb(n);
    }
    br.align();
    return cx;
}

// _mul: a after b (b first).
Matrix mul(const Matrix& a, const Matrix& b) noexcept
{
    Matrix out;
    out.sx = b.sx * a.sx + b.r0 * a.r1;
    out.r0 = b.sx * a.r0 + b.r0 * a.sy;
    out.r1 = b.r1 * a.sx + b.sy * a.r1;
    out.sy = b.r1 * a.r0 + b.sy * a.sy;
    out.tx = b.tx * a.sx + b.ty * a.r1 + a.tx;
    out.ty = b.tx * a.r0 + b.ty * a.sy + a.ty;
    return out;
}

Point transform(const Matrix& m, const Point& p) noexcept
{
    return Point{p.x * m.sx + p.y * m.r1 + m.tx, p.x * m.r0 + p.y * m.sy + m.ty};
}

bool read_styles(std::span<const uint8_t> d, std::size_t p, StyleBlock& out, std::size_t& next)
{
    out = {};
    const auto count_at = [&](uint32_t& count) {
        if (p >= d.size())
            return false;
        count = d[p];
        p += 1u;
        if (count == 0xFFu) {
            if (!read_u16(d, p, count))
                return false;
            p += 2u;
        }
        return true;
    };
    uint32_t count = 0u;
    if (!count_at(count))
        return false;
    for (uint32_t i = 0; i < count; ++i) {
        if (p + 5u > d.size() || d[p] != 0u) // solid fills only, as the Python
            return false;
        p += 1u;
        Rgba color;
        for (int k = 0; k < 4; ++k)
            color.c[k] = d[p + static_cast<std::size_t>(k)];
        out.fills.push_back(color);
        p += 4u;
    }
    if (!count_at(count))
        return false;
    for (uint32_t i = 0; i < count; ++i) {
        LineStyle line;
        if (!read_u16(d, p, line.width) || p + 6u > d.size())
            return false;
        for (int k = 0; k < 4; ++k)
            line.color.c[k] = d[p + 2u + static_cast<std::size_t>(k)];
        out.lines.push_back(line);
        p += 6u;
    }
    next = p;
    return true;
}

// _shape3: DefineShape3 runs in twips.
Shape parse_shape3(std::span<const uint8_t> d, std::size_t q, uint64_t end)
{
    Shape shape;
    const auto fail = [&shape]() {
        shape.ok = false;
        shape.runs.clear();
        return shape;
    };
    Bits br{d, q + 2u};
    const int n = static_cast<int>(br.ub(5));
    for (int i = 0; i < 4; ++i)
        (void)br.ub(n);
    br.align();
    if (br.bad)
        return fail();
    StyleBlock block;
    std::size_t next = 0u;
    if (!read_styles(d, br.p, block, next))
        return fail();
    shape.blocks.push_back(std::move(block));
    std::size_t current = 0u;
    br = Bits{d, next};
    int nfill = static_cast<int>(br.ub(4));
    int nline = static_cast<int>(br.ub(4));
    int64_t x = 0;
    int64_t y = 0;
    uint32_t f0 = 0u;
    uint32_t f1 = 0u;
    uint32_t ln = 0u;
    bool have_run = false;
    std::size_t points = 0u;
    const auto new_run = [&]() {
        shape.runs.push_back(
            ShapeRun{current, f0, f1, ln, {Point{static_cast<double>(x), static_cast<double>(y)}}});
        have_run = true;
        ++points;
    };
    bool ended = false;
    while (br.p < end) {
        if (br.bad || points > kMaxShapePoints)
            return fail();
        if (!br.ub(1)) {
            const uint32_t fl = br.ub(5);
            if (fl == 0u) {
                ended = true;
                break;
            }
            if (fl & 1u) {
                const int nb = static_cast<int>(br.ub(5));
                x = br.sb(nb);
                y = br.sb(nb);
            }
            if (fl & 2u)
                f0 = br.ub(nfill);
            if (fl & 4u)
                f1 = br.ub(nfill);
            if (fl & 8u)
                ln = br.ub(nline);
            if (fl & 16u) {
                br.align();
                StyleBlock more;
                if (br.bad || !read_styles(d, br.p, more, next))
                    return fail();
                shape.blocks.push_back(std::move(more));
                current = shape.blocks.size() - 1u;
                br = Bits{d, next};
                nfill = static_cast<int>(br.ub(4));
                nline = static_cast<int>(br.ub(4));
            }
            new_run();
            continue;
        }
        if (!have_run)
            new_run();
        ShapeRun& cur = shape.runs.back();
        const uint32_t straight = br.ub(1);
        const int nb = static_cast<int>(br.ub(4)) + 2;
        if (straight) {
            if (br.ub(1)) {
                x += br.sb(nb);
                y += br.sb(nb);
            } else if (br.ub(1)) {
                y += br.sb(nb);
            } else {
                x += br.sb(nb);
            }
            cur.pts.push_back(Point{static_cast<double>(x), static_cast<double>(y)});
            ++points;
        } else {
            const int64_t cxi = x + br.sb(nb);
            const int64_t cyi = y + br.sb(nb);
            const int64_t axi = cxi + br.sb(nb);
            const int64_t ayi = cyi + br.sb(nb);
            const double x0 = static_cast<double>(x);
            const double y0 = static_cast<double>(y);
            const double cx = static_cast<double>(cxi);
            const double cy = static_cast<double>(cyi);
            const double ax = static_cast<double>(axi);
            const double ay = static_cast<double>(ayi);
            constexpr int steps = 12;
            for (int k = 1; k <= steps; ++k) {
                const double t = static_cast<double>(k) / steps;
                const double u = 1 - t;
                cur.pts.push_back(Point{u * u * x0 + 2 * u * t * cx + t * t * ax,
                                        u * u * y0 + 2 * u * t * cy + t * t * ay});
            }
            points += steps;
            x = axi;
            y = ayi;
        }
    }
    if (br.bad || !ended)
        return fail();
    std::vector<ShapeRun> kept;
    for (auto& run : shape.runs) {
        if (run.pts.size() > 1u)
            kept.push_back(std::move(run));
    }
    shape.runs = std::move(kept);
    return shape;
}

Sprite parse_sprite(std::span<const uint8_t> sprite_bytes, std::size_t q, uint64_t end)
{
    Sprite sprite;
    std::map<uint32_t, Place> places;
    const bool walked = walk_tags(sprite_bytes, q + 4u, end, [&](uint32_t code, uint64_t at, uint64_t length) {
        if (code == 1u)
            return false; // first frame only
        // Each tag is read from its own bytes.
        const auto d = sprite_bytes.first(static_cast<std::size_t>(at + length));
        if (code == 5u || code == 28u) { // RemoveObject (character, depth) / RemoveObject2 (depth)
            uint32_t depth = 0u;
            if (!read_u16(d, static_cast<std::size_t>(at) + (code == 5u ? 2u : 0u), depth)) {
                sprite.ok = false;
                return false;
            }
            places.erase(depth);
            return true;
        }
        if (code != 26u && code != 70u)
            return true;
        const std::size_t p = static_cast<std::size_t>(at);
        if (p + 1u >= d.size()) {
            sprite.ok = false;
            return false;
        }
        const uint8_t flags = d[p];
        std::size_t r = p + (code == 70u ? 2u : 1u);
        if (code == 70u && (d[p + 1u] & 0x08u)) { // class names: not drawn
            sprite.ok = false;
            return false;
        }
        uint32_t depth = 0u;
        if (!read_u16(d, r, depth)) {
            sprite.ok = false;
            return false;
        }
        r += 2u;
        Place item = places.count(depth) ? places[depth] : Place{};
        if (flags & 0x02u) {
            if (!read_u16(d, r, item.character)) {
                sprite.ok = false;
                return false;
            }
            item.has_char = true;
            r += 2u;
        }
        Bits br{d, r};
        if (flags & 0x04u) {
            item.m = read_matrix(br);
            item.has_m = true;
        }
        if (flags & 0x08u) {
            item.cx = read_cxform(br);
            item.has_cx = true;
        }
        if ((flags & 0x40u) || br.bad) { // clip layers: not drawn
            sprite.ok = false;
            return false;
        }
        places[depth] = item;
        return true;
    });
    if (!walked)
        sprite.ok = false;
    for (auto& [depth, item] : places)
        sprite.places.push_back(item);
    return sprite;
}

bool load_library(std::span<const uint8_t> file, Library& lib, std::string& reason)
{
    std::span<const uint8_t> file_bytes;
    if (!file_body(file, file_bytes, reason))
        return false;
    if (file_bytes.empty()) {
        reason = "the GFX file is cut short";
        return false;
    }
    const uint64_t n = file_bytes[0] >> 3;
    const uint64_t start = (5u + n * 4u + 7u) / 8u + 4u;
    if (start > file_bytes.size()) {
        reason = "the GFX file is cut short";
        return false;
    }
    bool broken = false;
    const bool walked = walk_tags(file_bytes, start, file_bytes.size(), [&](uint32_t code, uint64_t at, uint64_t length) {
        const std::size_t q = static_cast<std::size_t>(at);
        const uint64_t end = at + length;
        // Each tag is read from its own bytes.
        const auto d = file_bytes.first(static_cast<std::size_t>(end));
        if (code == 32u) {
            uint32_t id = 0u;
            if (!read_u16(d, q, id)) {
                broken = true;
                return false;
            }
            lib.shapes[id] = parse_shape3(d, q, end);
        } else if (code == 39u) {
            uint32_t id = 0u;
            if (length < 4u || !read_u16(d, q, id)) {
                broken = true;
                return false;
            }
            lib.sprites[id] = parse_sprite(d, q, end);
        } else if (code == 56u) {
            uint32_t count = 0u;
            if (!read_u16(d, q, count)) {
                broken = true;
                return false;
            }
            std::size_t r = q + 2u;
            for (uint32_t i = 0; i < count; ++i) {
                uint32_t id = 0u;
                if (!read_u16(d, r, id)) {
                    broken = true;
                    return false;
                }
                std::size_t e = r + 2u; // d ends with this tag
                while (e < d.size() && d[e] != 0u)
                    ++e;
                if (e >= d.size()) {
                    broken = true;
                    return false;
                }
                std::string name(reinterpret_cast<const char*>(d.data() + r + 2u), e - (r + 2u));
                auto found = std::find_if(lib.exports.begin(), lib.exports.end(),
                                          [&name](const auto& entry) { return entry.first == name; });
                if (found != lib.exports.end())
                    found->second = id;
                else
                    lib.exports.emplace_back(std::move(name), id);
                r = e + 1u;
            }
        }
        return true;
    });
    if (!walked || broken) {
        reason = "the GFX file is cut short";
        return false;
    }
    return true;
}

struct Item {
    const Shape* shape = nullptr;
    Matrix m;
    bool has_cx = false;
    CxForm cx;
};

// _items: a character flattened into shapes with their matrix and colour
// transform, in draw order. `work` is what the whole icon may still take: a
// sprite placed many times is expanded each time.
bool flatten(const Library& lib,
             uint32_t id,
             const Matrix& m,
             const CxForm* cx,
             std::vector<Item>& out,
             int depth,
             std::size_t& work,
             std::string& reason)
{
    if (depth > kMaxSpriteDepth) {
        reason = "sprites nest too deep";
        return false;
    }
    if (work == 0u) {
        reason = "the icon places too many parts";
        return false;
    }
    --work;
    if (const auto shape = lib.shapes.find(id); shape != lib.shapes.end()) {
        if (!shape->second.ok) {
            reason = "shape " + std::to_string(id) + " uses something VISE does not draw";
            return false;
        }
        for (const auto& run : shape->second.runs) {
            if (run.pts.size() > work) {
                reason = "the icon places too many parts";
                return false;
            }
            work -= run.pts.size();
        }
        Item item{&shape->second, m, cx != nullptr, cx ? *cx : CxForm{}};
        out.push_back(item);
        return true;
    }
    const auto sprite = lib.sprites.find(id);
    if (sprite == lib.sprites.end())
        return true;
    if (!sprite->second.ok) {
        reason = "sprite " + std::to_string(id) + " uses something VISE does not draw";
        return false;
    }
    for (const auto& place : sprite->second.places) {
        if (!place.has_char)
            continue;
        const Matrix m2 = mul(m, place.has_m ? place.m : Matrix{});
        CxForm combined;
        const CxForm* use = cx;
        if (place.has_cx) {
            if (cx) {
                // Terms stay within kMaxCxTerm and placed terms are 15-bit, so
                // the products fit; a nest that grows past that is refused.
                for (int k = 0; k < 4; ++k) {
                    combined.m[k] = floor_div_256(cx->m[k] * place.cx.m[k]);
                    combined.a[k] = floor_div_256(cx->m[k] * place.cx.a[k]) + cx->a[k];
                    if (combined.m[k] > kMaxCxTerm || combined.m[k] < -kMaxCxTerm ||
                        combined.a[k] > kMaxCxTerm || combined.a[k] < -kMaxCxTerm) {
                        reason = "the icon's colour transforms grow too large";
                        return false;
                    }
                }
            } else {
                combined = place.cx;
            }
            use = &combined;
        }
        if (!flatten(lib, place.character, m2, use, out, depth + 1, work, reason))
            return false;
    }
    return true;
}

double line_half_width(const Shape& shape, const ShapeRun& run, double k, bool& ok)
{
    if (!run.ln)
        return 0.0;
    const auto& lines = shape.blocks[run.block].lines;
    if (run.ln > lines.size()) {
        ok = false;
        return 0.0;
    }
    return lines[run.ln - 1u].width * k / 2;
}

// _stroke: a round-joined line as same-turning polygons.
void stroke(const std::vector<Point>& pts, double hw, std::vector<Run>& out)
{
    out.clear();
    const auto add = [&out](std::vector<Point> poly) {
        double area = 0.0;
        for (std::size_t i = 0; i < poly.size(); ++i) {
            const Point& p0 = poly[i];
            const Point& p1 = poly[(i + 1u) % poly.size()];
            area += p0.x * p1.y - p1.x * p0.y;
        }
        if (!(area > 0))
            std::reverse(poly.begin(), poly.end());
        poly.push_back(poly.front());
        out.push_back(Run{1, std::move(poly)});
    };
    for (std::size_t i = 0; i + 1u < pts.size(); ++i) {
        const double x0 = pts[i].x;
        const double y0 = pts[i].y;
        const double x1 = pts[i + 1u].x;
        const double y1 = pts[i + 1u].y;
        const double dx = x1 - x0;
        const double dy = y1 - y0;
        const double len = std::hypot(dx, dy);
        if (len == 0)
            continue;
        const double nx = -dy / len * hw;
        const double ny = dx / len * hw;
        add({Point{x0 + nx, y0 + ny}, Point{x1 + nx, y1 + ny}, Point{x1 - nx, y1 - ny},
             Point{x0 - nx, y0 - ny}});
    }
    for (const auto& p : pts) {
        std::vector<Point> circle;
        for (int i = 0; i < 16; ++i)
            circle.push_back(Point{p.x + hw * std::cos(i * kPi / 8), p.y + hw * std::sin(i * kPi / 8)});
        add(std::move(circle));
    }
}

} // namespace

std::vector<std::string> list_exports(std::span<const uint8_t> file)
{
    Library lib;
    std::string why;
    std::vector<std::string> names;
    if (!load_library(file, lib, why))
        return names;
    for (const auto& [name, id] : lib.exports)
        names.push_back(name);
    return names;
}

bool render_icon(std::span<const uint8_t> file,
                 std::string_view export_name,
                 double scale,
                 int32_t pad,
                 IconBitmap& out,
                 std::string& reason)
{
    out = {};
    if (!(scale > 0.0) || !(scale <= 1.0) || pad < 0 || pad > 64) {
        reason = "icon scale or pad out of range";
        return false;
    }
    Library lib;
    if (!load_library(file, lib, reason))
        return false;
    const auto entry = std::find_if(lib.exports.begin(), lib.exports.end(),
                                    [&](const auto& e) { return e.first == export_name; });
    if (entry == lib.exports.end()) {
        reason = "the GFX file has no export " + std::string(export_name);
        return false;
    }
    std::vector<Item> items;
    std::size_t work = kMaxIconWork;
    if (!flatten(lib, entry->second, Matrix{}, nullptr, items, 0, work, reason))
        return false;

    // bounds()
    bool any = false;
    bool ok = true;
    double x0 = 0.0, y0 = 0.0, x1 = 0.0, y1 = 0.0;
    for (const auto& item : items) {
        const double det = item.m.sx * item.m.sy - item.m.r0 * item.m.r1;
        const double k = std::sqrt(std::fabs(det));
        if (!std::isfinite(k)) {
            reason = std::string(export_name) + " is too large at that scale";
            return false;
        }
        for (const auto& run : item.shape->runs) {
            double hw = line_half_width(*item.shape, run, k, ok);
            if (run.ln) // the paint pass draws a line at least a pixel wide
                hw = std::max(hw, 0.5 / scale);
            if (!std::isfinite(hw)) {
                reason = std::string(export_name) + " is too large at that scale";
                return false;
            }
            for (const auto& p : run.pts) {
                const Point t = transform(item.m, p);
                const double lo_x = t.x - hw, hi_x = t.x + hw;
                const double lo_y = t.y - hw, hi_y = t.y + hw;
                if (!std::isfinite(lo_x) || !std::isfinite(hi_x) || !std::isfinite(lo_y) ||
                    !std::isfinite(hi_y)) {
                    reason = std::string(export_name) + " is too large at that scale";
                    return false;
                }
                if (!any) {
                    x0 = lo_x;
                    x1 = hi_x;
                    y0 = lo_y;
                    y1 = hi_y;
                    any = true;
                }
                x0 = std::min({x0, lo_x, hi_x});
                x1 = std::max({x1, lo_x, hi_x});
                y0 = std::min({y0, lo_y, hi_y});
                y1 = std::max({y1, lo_y, hi_y});
            }
        }
    }
    if (!ok) {
        reason = "an icon line uses a missing line style";
        return false;
    }
    if (!any) {
        reason = std::string(export_name) + " has nothing to draw";
        return false;
    }
    const double span_w = std::ceil((x1 - x0) * scale);
    const double span_h = std::ceil((y1 - y0) * scale);
    if (!std::isfinite(span_w) || !std::isfinite(span_h) ||
        !(span_w + pad * 2 <= kMaxIconSide) || !(span_h + pad * 2 <= kMaxIconSide)) {
        reason = std::string(export_name) + " is too large at that scale";
        return false;
    }
    const int32_t w = static_cast<int32_t>(span_w) + pad * 2;
    const int32_t h = static_cast<int32_t>(span_h) + pad * 2;
    if (w < 1 || h < 1) {
        reason = std::string(export_name) + " has nothing to draw";
        return false;
    }
    const double ox = pad - x0 * scale;
    const double oy = pad - y0 * scale;
    if (!std::isfinite(ox) || !std::isfinite(oy)) {
        reason = std::string(export_name) + " is too large at that scale";
        return false;
    }
    const std::size_t cells = static_cast<std::size_t>(w) * static_cast<std::size_t>(h);
    std::vector<double> acc(cells * 4u, 0.0); // premultiplied

    const auto paint = [&](const std::vector<Run>& edges, const Rgba& rgba, const Item& item) {
        int64_t c[4] = {rgba.c[0], rgba.c[1], rgba.c[2], rgba.c[3]};
        if (item.has_cx) {
            for (int k = 0; k < 4; ++k)
                c[k] = std::clamp<int64_t>(floor_div_256(c[k] * item.cx.m[k]) + item.cx.a[k], 0, 255);
        }
        const auto cov = coverage(edges, 1.0, 0.0, 0.0, w, h);
        for (std::size_t i = 0; i < cells; ++i) {
            if (!cov[i])
                continue;
            const double s = (cov[i] / 255.0) * (static_cast<double>(c[3]) / 255.0);
            const std::size_t j = i * 4u;
            acc[j] = static_cast<double>(c[0]) * s + acc[j] * (1 - s);
            acc[j + 1u] = static_cast<double>(c[1]) * s + acc[j + 1u] * (1 - s);
            acc[j + 2u] = static_cast<double>(c[2]) * s + acc[j + 2u] * (1 - s);
            acc[j + 3u] = 255 * s + acc[j + 3u] * (1 - s);
        }
    };

    std::vector<Run> edges;
    for (const auto& item : items) {
        const double k = std::sqrt(std::fabs(item.m.sx * item.m.sy - item.m.r0 * item.m.r1)) * scale;
        const auto to_px = [&](const std::vector<Point>& pts) {
            std::vector<Point> outp;
            outp.reserve(pts.size());
            for (const auto& p : pts) {
                const Point t = transform(item.m, p);
                outp.push_back(Point{t.x * scale + ox, t.y * scale + oy});
            }
            return outp;
        };
        const Shape& shape = *item.shape;
        // Fill groups in the order their style block first appears.
        std::vector<std::size_t> order;
        for (const auto& run : shape.runs) {
            if (std::find(order.begin(), order.end(), run.block) == order.end())
                order.push_back(run.block);
        }
        for (const std::size_t block : order) {
            const auto& fills = shape.blocks[block].fills;
            for (uint32_t f = 1; f <= fills.size(); ++f) {
                edges.clear();
                for (const auto& run : shape.runs) {
                    if (run.block != block)
                        continue;
                    const int weight = (run.f1 == f ? 1 : 0) - (run.f0 == f ? 1 : 0);
                    if (weight != 0)
                        edges.push_back(Run{weight, to_px(run.pts)});
                }
                if (!edges.empty())
                    paint(edges, fills[f - 1u], item);
            }
        }
        for (const auto& run : shape.runs) {
            if (!run.ln)
                continue;
            const auto& line = shape.blocks[run.block].lines[run.ln - 1u];
            stroke(to_px(run.pts), std::max(line.width * k, 1.0) / 2, edges);
            paint(edges, line.color, item);
        }
    }

    IconBitmap icon;
    icon.w = w;
    icon.h = h;
    icon.rgba.assign(cells * 4u, 0u);
    for (std::size_t i = 0; i < cells; ++i) {
        const double a = acc[i * 4u + 3u];
        if (a > 0) {
            for (int k = 0; k < 3; ++k) {
                const double v = acc[i * 4u + static_cast<std::size_t>(k)] * 255 / a + 0.5;
                icon.rgba[i * 4u + static_cast<std::size_t>(k)] =
                    static_cast<uint8_t>(std::min<int64_t>(255, static_cast<int64_t>(v)));
            }
            icon.rgba[i * 4u + 3u] =
                static_cast<uint8_t>(std::min<int64_t>(255, static_cast<int64_t>(a + 0.5)));
        }
    }
    out = std::move(icon);
    return true;
}

} // namespace vise::swf
