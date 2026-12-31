#include "menu_ui.hpp"

#include "menu_banner.hpp"
#include "vise_version.h"
#include "input_nav.hpp"

#include <imgui.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <mutex>
#include <string>
#include <vector>

namespace vise_menu {

static_assert(static_cast<int>(ThemeId::Count) == banner::kMenuThemeCount);

namespace {

constexpr int kMaxVisibleRows = 12;
constexpr int kAutoSearchableMinRows = 12;
constexpr std::size_t kLargePageRowThreshold = 128u;
constexpr float kLargePageRefreshIntervalSec = 0.35f;
constexpr std::size_t kMaxFilterTextLen = 48u;
constexpr std::size_t kMaxTextInputLen = 64u;
constexpr float kTwoPi = 6.28318530717958647692f;
constexpr float kHalfPi = 1.57079632679489661923f;

std::mutex g_toast_mutex;
std::mutex g_feedback_mutex;

struct ThemePalette {
    ImU32 header_tl;
    ImU32 header_tr;
    ImU32 header_bl;
    ImU32 header_br;
    ImU32 accent;
    ImU32 accent_sel; // Darker accent, readable on the light selected row.
    ImU32 accent_dim;
    ImU32 footer_bg;
    ImU32 toggle_on;
    ImU32 toggle_on_sel;
};

ImU32 imu(banner::Rgba c) noexcept {
    return IM_COL32(c.r, c.g, c.b, c.a);
}

ThemePalette palette_for(int theme_id) noexcept {
    const banner::ThemeSource s = banner::theme_palette(theme_id);
    ThemePalette p{};
    p.header_tl = imu(s.header_tl);
    p.header_tr = imu(s.header_tr);
    p.header_bl = imu(s.header_bl);
    p.header_br = imu(s.header_br);
    p.accent = imu(s.accent);
    p.accent_sel = imu(banner::mix(s.accent, banner::Rgba{0, 0, 0, 255}, 0.40f));
    p.accent_dim = imu(s.accent_dim);
    p.footer_bg = imu(s.footer_bg);
    p.toggle_on = imu(s.toggle_on);
    p.toggle_on_sel = imu(s.toggle_on_sel);
    return p;
}

float snap_px(float v) noexcept {
    return std::floor(v + 0.5f);
}

ImU32 scale_alpha(ImU32 col, float factor) noexcept {
    const float clamped = std::clamp(factor, 0.0f, 1.0f);
    const unsigned int a = static_cast<unsigned int>((col >> IM_COL32_A_SHIFT) & 0xFFu);
    const unsigned int na = static_cast<unsigned int>(std::round(static_cast<float>(a) * clamped));
    return (col & ~(0xFFu << IM_COL32_A_SHIFT)) | ((na & 0xFFu) << IM_COL32_A_SHIFT);
}

std::string to_upper_ascii(const std::string& input) {
    std::string out = input;
    for (char& c : out) {
        const unsigned char uc = static_cast<unsigned char>(c);
        if (uc >= 'a' && uc <= 'z') {
            c = static_cast<char>(uc - ('a' - 'A'));
        }
    }
    return out;
}

std::uint32_t fold_codepoint(std::uint32_t cp) noexcept {
    if (cp >= static_cast<std::uint32_t>('A') && cp <= static_cast<std::uint32_t>('Z')) {
        return cp + 32u;
    }
    // Latin-1 uppercase (skip × U+00D7).
    if (cp >= 0x00C0u && cp <= 0x00D6u) {
        return cp + 0x20u;
    }
    if (cp >= 0x00D8u && cp <= 0x00DEu) {
        return cp + 0x20u;
    }
    // Cyrillic А-Я, plus the Ё/Є block whose lowercase sits 0x50 higher.
    if (cp >= 0x0410u && cp <= 0x042Fu) {
        return cp + 0x20u;
    }
    if (cp >= 0x0400u && cp <= 0x040Fu) {
        return cp + 0x50u;
    }
    if (cp == 0x0130u) {
        return 0x0069u; // İ -> i
    }
    if (cp == 0x0178u) {
        return 0x00FFu; // Ÿ -> ÿ
    }
    // Latin Extended-A pairs are even=upper, odd=lower, aside from the two singles above.
    if (cp >= 0x0100u && cp <= 0x017Eu && (cp % 2u) == 0u) {
        return cp + 1u;
    }
    if (cp == 0x01A0u || cp == 0x01AFu || (cp >= 0x1EA0u && cp <= 0x1EFEu && (cp % 2u) == 0u)) {
        return cp + 1u; // Vietnamese: Ơ, Ư and the letters with a dot, a hook or two marks
    }
    return cp;
}

bool contains_icase_utf8(std::string_view haystack, std::string_view needle) noexcept {
    if (needle.empty()) {
        return true;
    }
    constexpr std::size_t kMaxNeedle = 64u;
    std::uint32_t folded[kMaxNeedle];
    std::size_t nlen = 0u;
    std::size_t np = 0u;
    while (np < needle.size()) {
        std::uint32_t cp = 0u;
        if (!decode_utf8_codepoint(needle, np, cp)) {
            return false;
        }
        if (nlen >= kMaxNeedle) {
            return false;
        }
        folded[nlen++] = fold_codepoint(cp);
    }
    if (nlen == 0u) {
        return true;
    }

    std::size_t hp = 0u;
    while (hp < haystack.size()) {
        const std::size_t start = hp;
        std::size_t i = hp;
        bool match = true;
        for (std::size_t j = 0u; j < nlen; ++j) {
            std::uint32_t cp = 0u;
            if (!decode_utf8_codepoint(haystack, i, cp) || fold_codepoint(cp) != folded[j]) {
                match = false;
                break;
            }
        }
        if (match) {
            return true;
        }
        std::uint32_t skip = 0u;
        hp = start;
        if (!decode_utf8_codepoint(haystack, hp, skip)) {
            if (hp < haystack.size()) {
                ++hp;
            } else {
                break;
            }
        }
    }
    return false;
}

// Keeps valid UTF-8 text. Drops ASCII controls (< 0x20), DEL (0x7F), and
// bytes that are not a well-formed code point. Never cuts a code point in half.
std::string sanitize_utf8_text(std::string_view raw, std::size_t max_len) {
    std::string out;
    out.reserve(std::min<std::size_t>(raw.size(), max_len));
    std::size_t i = 0u;
    while (i < raw.size() && out.size() < max_len) {
        const auto lead = static_cast<unsigned char>(raw[i]);
        if (lead < 0x80u) {
            if (lead >= 0x20u && lead != 0x7Fu) {
                out.push_back(static_cast<char>(lead));
            }
            ++i;
            continue;
        }
        std::uint32_t cp = 0u;
        std::size_t pos = i;
        if (!decode_utf8_codepoint(raw, pos, cp) || cp < 0x20u || cp == 0x7Fu) {
            ++i;
            continue;
        }
        const std::size_t n = pos - i;
        if (out.size() + n > max_len) {
            break;
        }
        out.append(raw.data() + i, n);
        i = pos;
    }
    return out;
}

bool append_user_utf8(std::string& dest, std::string_view extra, std::size_t max_len) {
    if (extra.empty() || dest.size() >= max_len) {
        return false;
    }
    const std::string cleaned = sanitize_utf8_text(extra, max_len - dest.size());
    if (cleaned.empty()) {
        return false;
    }
    dest.append(cleaned);
    return true;
}

void pop_utf8_codepoint(std::string& text) {
    if (text.empty()) {
        return;
    }
    std::size_t i = text.size();
    do {
        --i;
    } while (i > 0u && (static_cast<unsigned char>(text[i]) & 0xC0u) == 0x80u);
    text.erase(i);
}

std::string sanitize_filter_query(std::string_view raw) {
    return sanitize_utf8_text(raw, kMaxFilterTextLen);
}

// Fast-path UTF-8 display text resolver: pure ASCII strings return text.c_str() with
// zero allocation. When non-ASCII UTF-8 punctuation (em-dash, en-dash, smart quotes,
// ellipsis) is present and missing from the active font atlas (e.g. fallback ProggyClean),
// replaces it with clean ASCII equivalents instead of rendering ImGui's '?' fallback glyph.
const char* resolve_display_text(const std::string& text, ImFont* font, std::string& scratch) {
    bool has_non_ascii = false;
    for (unsigned char c : text) {
        if (c >= 0x80u) {
            has_non_ascii = true;
            break;
        }
    }
    if (!has_non_ascii) {
        return text.c_str();
    }
    scratch.clear();
    scratch.reserve(text.size());
    const std::size_t len = text.size();
    for (std::size_t i = 0u; i < len;) {
        const unsigned char b0 = static_cast<unsigned char>(text[i]);
        if (b0 < 0x80u) {
            scratch.push_back(text[i++]);
            continue;
        }
        std::uint32_t cp = 0u;
        std::size_t seq_len = 1u;
        if ((b0 & 0xE0u) == 0xC0u && i + 1u < len) {
            cp = (static_cast<std::uint32_t>(b0 & 0x1Fu) << 6) |
                 static_cast<std::uint32_t>(static_cast<unsigned char>(text[i + 1u]) & 0x3Fu);
            seq_len = 2u;
        } else if ((b0 & 0xF0u) == 0xE0u && i + 2u < len) {
            cp = (static_cast<std::uint32_t>(b0 & 0x0Fu) << 12) |
                 (static_cast<std::uint32_t>(static_cast<unsigned char>(text[i + 1u]) & 0x3Fu) << 6) |
                 static_cast<std::uint32_t>(static_cast<unsigned char>(text[i + 2u]) & 0x3Fu);
            seq_len = 3u;
        } else if ((b0 & 0xF8u) == 0xF0u && i + 3u < len) {
            cp = (static_cast<std::uint32_t>(b0 & 0x07u) << 18) |
                 (static_cast<std::uint32_t>(static_cast<unsigned char>(text[i + 1u]) & 0x3Fu) << 12) |
                 (static_cast<std::uint32_t>(static_cast<unsigned char>(text[i + 2u]) & 0x3Fu) << 6) |
                 static_cast<std::uint32_t>(static_cast<unsigned char>(text[i + 3u]) & 0x3Fu);
            seq_len = 4u;
        }

        const bool has_glyph = (font != nullptr) && (cp != 0u) && (cp <= 0xFFFFu) &&
                               (font->FindGlyphNoFallback(static_cast<ImWchar>(cp)) != nullptr);
        if (has_glyph) {
            scratch.append(text, i, seq_len);
        } else {
            switch (cp) {
                case 0x2013u: // en-dash
                case 0x2014u: // em-dash
                case 0x2212u: // minus sign
                    scratch.push_back('-');
                    break;
                case 0x2018u: // left single quote
                case 0x2019u: // right single quote
                    scratch.push_back('\'');
                    break;
                case 0x201Cu: // left double quote
                case 0x201Du: // right double quote
                    scratch.push_back('"');
                    break;
                case 0x2026u: // ellipsis
                    scratch.append("...");
                    break;
                case 0x2022u: // bullet
                    scratch.push_back('*');
                    break;
                case 0x00A0u: // non-breaking space
                    scratch.push_back(' ');
                    break;
                default:
                    if (cp != 0u) {
                        scratch.append(text, i, seq_len);
                    }
                    break;
            }
        }
        i += seq_len;
    }
    return scratch.c_str();
}

bool text_needs_glyph_fallback(std::string_view text, ImFont* font, const FallbackGlyphProvider* fb) noexcept {
    if (!fb || !fb->lookup_glyph || fb->texture_id == 0u || !string_contains_non_ascii(text)) {
        return false;
    }
    std::size_t pos = 0u;
    std::uint32_t cp = 0u;
    while (pos < text.size()) {
        if (!decode_utf8_codepoint(text, pos, cp)) {
            ++pos;
            continue;
        }
        if (cp >= 0x80u) {
            const bool in_font = (font != nullptr) && (cp <= 0xFFFFu) &&
                                 (font->FindGlyphNoFallback(static_cast<ImWchar>(cp)) != nullptr);
            if (!in_font) {
                return true;
            }
        }
    }
    return false;
}

ImVec2 measure_utf8_text(ImFont* font, float font_size, const char* text,
                         float wrap_w = 0.0f, const FallbackGlyphProvider* fb = nullptr) {
    if (!font || !text || text[0] == '\0') {
        return ImVec2(0.0f, 0.0f);
    }
    const std::string_view sv(text);
    if (!text_needs_glyph_fallback(sv, font, fb)) {
        return font->CalcTextSizeA(font_size, FLT_MAX, wrap_w, text);
    }

    const float scale = (fb->reference_size_px > 1.0f) ? (font_size / fb->reference_size_px) : 1.0f;
    const float line_h = font_size;
    float cur_x = 0.0f;
    float max_x = 0.0f;
    int lines = 1;

    std::size_t pos = 0u;
    while (pos < sv.size()) {
        const std::size_t start = pos;
        std::uint32_t cp = 0u;
        if (!decode_utf8_codepoint(sv, pos, cp)) {
            ++pos;
            continue;
        }
        if (cp == '\n') {
            max_x = std::max(max_x, cur_x);
            cur_x = 0.0f;
            ++lines;
            continue;
        }
        float adv = 0.0f;
        const bool in_font = (cp <= 0xFFFFu) && (font->FindGlyphNoFallback(static_cast<ImWchar>(cp)) != nullptr);
        if (in_font) {
            adv = font->CalcTextSizeA(font_size, FLT_MAX, 0.0f, sv.data() + start, sv.data() + pos).x;
        } else {
            FallbackGlyphMetrics m{};
            if (fb->lookup_glyph(fb->ctx, cp, m) && m.valid) {
                adv = m.advance_x * scale;
            } else {
                adv = font_size * 0.55f;
            }
        }
        if (wrap_w > 0.0f && cur_x > 0.0f && (cur_x + adv) > wrap_w) {
            max_x = std::max(max_x, cur_x);
            cur_x = 0.0f;
            ++lines;
        }
        cur_x += adv;
    }
    max_x = std::max(max_x, cur_x);
    return ImVec2(max_x, static_cast<float>(lines) * line_h);
}

void draw_utf8_text(ImDrawList* dl, ImFont* font, float font_size, ImVec2 pos, ImU32 col,
                    const char* text, float wrap_w = 0.0f, const FallbackGlyphProvider* fb = nullptr) {
    if (!dl || !font || !text || text[0] == '\0') {
        return;
    }
    const std::string_view sv(text);
    if (!text_needs_glyph_fallback(sv, font, fb)) {
        dl->AddText(font, font_size, pos, col, text, nullptr, wrap_w);
        return;
    }

    const float scale = (fb->reference_size_px > 1.0f) ? (font_size / fb->reference_size_px) : 1.0f;
    const float line_h = font_size;
    float pen_x = pos.x;
    float pen_y = pos.y;
    const ImTextureID tex_id = static_cast<ImTextureID>(fb->texture_id);

    std::size_t idx = 0u;
    while (idx < sv.size()) {
        const std::size_t start = idx;
        std::uint32_t cp = 0u;
        if (!decode_utf8_codepoint(sv, idx, cp)) {
            ++idx;
            continue;
        }
        if (cp == '\n') {
            pen_x = pos.x;
            pen_y += line_h;
            continue;
        }
        const bool in_font = (cp <= 0xFFFFu) && (font->FindGlyphNoFallback(static_cast<ImWchar>(cp)) != nullptr);
        if (in_font) {
            const float adv = font->CalcTextSizeA(font_size, FLT_MAX, 0.0f, sv.data() + start, sv.data() + idx).x;
            if (wrap_w > 0.0f && pen_x > pos.x && (pen_x - pos.x + adv) > wrap_w) {
                pen_x = pos.x;
                pen_y += line_h;
            }
            dl->AddText(font, font_size, ImVec2(snap_px(pen_x), snap_px(pen_y)), col,
                        sv.data() + start, sv.data() + idx);
            pen_x += adv;
        } else {
            FallbackGlyphMetrics m{};
            if (fb->lookup_glyph(fb->ctx, cp, m) && m.valid) {
                const float adv = m.advance_x * scale;
                if (wrap_w > 0.0f && pen_x > pos.x && (pen_x - pos.x + adv) > wrap_w) {
                    pen_x = pos.x;
                    pen_y += line_h;
                }
                if (m.x1 > m.x0 && m.y1 > m.y0) {
                    const ImVec2 p0(snap_px(pen_x + m.x0 * scale), snap_px(pen_y + m.y0 * scale));
                    const ImVec2 p1(snap_px(pen_x + m.x1 * scale), snap_px(pen_y + m.y1 * scale));
                    dl->AddImage(tex_id, p0, p1, ImVec2(m.u0, m.v0), ImVec2(m.u1, m.v1), col);
                }
                pen_x += adv;
            } else {
                pen_x += font_size * 0.55f;
            }
        }
    }
}

} // namespace

void localize_menu_page(MenuPage& page, const MenuI18n& i18n) {
    if (!page.subtitle.empty()) {
        page.subtitle = i18n.translate(page.subtitle);
        if (i18n.language() == "zh-CN" && page.id.starts_with("veh_versions_")) {
            page.subtitle = "原厂预设 · " + page.subtitle;
        }
    }
    struct PinyinAlias {
        std::string_view zh;
        std::string_view pinyin;
    };
    static constexpr PinyinAlias kPinyinEntries[] = {
        { "艾梅鲁斯", "aimeilusi amls" },
        { "狂热", "kuangre kr" },
        { "义塔力RSX", "yitaliRSX ytlR" },
        { "小蜘蛛", "xiaozhizhu xzz" },
        { "风暴", "fengbao fb" },
        { "特拉克斯", "telakesi tlks" },
        { "小牛", "xiaoniu xn" },
        { "佐路索", "zuolusuo zls" },
        { "阿卡尼", "akani akn" },
        { "安尼姆斯", "annimusi anms" },
        { "女妖", "nvyao ny" },
        { "汗血宝马", "hanxuebaoma hxbm" },
        { "查沃斯XS", "chawosiXS cwsX" },
        { "陆上彗星S2", "lushanghuixingS2 lshxS" },
        { "艳妇", "yanfu yf" },
        { "艳妇D10", "yanfuD10 yfD" },
        { "塞弗", "saifu sf" },
        { "8F尾随者", "8Fweisuizhe 8wsz" },
        { "'90挽歌", "'90wange 'wg" },
        { "FR36", "FR36 F" },
        { "'85福多", "'85fuduo 'fd" },
        { "'92松鸡", "'92songji 'sj" },
        { "嚎叫者", "haojiaozhe hjz" },
        { "扼喉", "ehou eh" },
        { "霓虹", "nihong nh" },
        { "帕拉贡", "palagong plg" },
        { "半影使者", "banyingshizhe bysz" },
        { "'97半影使者FF", "'97banyingshizheFF 'byszF" },
        { "雷电", "leidian ld" },
        { "莎夫特V12", "shafuteV12 sftV" },
        { "莎夫特S", "shafuteS sftS" },
        { "史普兹", "shipuzi spz" },
        { "斯国一", "siguoyi sgy" },
        { "王者", "wangzhe wz" },
        { "密探S", "mitanS mtS" },
        { "韦柯特", "weikete wkt" },
        { "V-STR", "V-STR V" },
        { "组装车", "zuzhuangche zzc" },
        { "'85旅行家", "'85lvxingjia 'lxj" },
        { "'95猎豹", "'95liebao 'lb" },
        { "'88陆上彗星", "'88lushanghuixing 'lshx" },
        { "'64艳妇", "'64yanfu 'yf" },
        { "'96炼狱魔", "'96lianyumo 'lym" },
        { "'64曼巴GT", "'64manbaGT 'mbG" },
        { "'85卫士", "'85weishi 'ws" },
        { "'61噬日", "'61shiri 'sr" },
        { "'67不羁", "'67buji 'bj" },
        { "莽汉", "manghan mh" },
        { "'65风流海盗", "'65fengliuhaidao 'flhd" },
        { "'07猛牛", "'07mengniu 'mn" },
        { "'19猛牛", "'19mengniu 'mn" },
        { "'65奇诺", "'65qinuo 'qn" },
        { "'59虚华", "'59xuhua 'xh" },
        { "'72异类", "'72yilei 'yl" },
        { "公路霸者", "gonglubazhe glbz" },
        { "公路霸者ASP", "gonglubazheASP glbzA" },
        { "公路霸者GT", "gonglubazheGT glbzG" },
        { "'65公路霸者", "'65gonglubazhe 'glbz" },
        { "铁腕地狱火", "tiewandiyuhuo twdyh" },
        { "'69铁腕改装版", "'69tiewangaizhuangban 'twgzb" },
        { "'50赫耳墨斯", "'50heermosi 'hems" },
        { "'32赫斯勒", "'32hesilei 'hsl" },
        { "'95刺刑官SZ", "'95cixingguanSZ 'cxgS" },
        { "'80刺刑官", "'80cixingguan 'cxg" },
        { "'77明日之星", "'77mingrizhixing 'mrzx" },
        { "'77不死鸟", "'77businiao 'bsn" },
        { "'72斗牛士", "'72douniushi 'dns" },
        { "'82灭世暴徒", "'82mieshibaotu 'msbt" },
        { "'56大满贯皮卡", "'56damanguanpika 'dmgpk" },
        { "'68种马", "'68zhongma 'zm" },
        { "'55史塔尼亚", "'55shitaniya 'stny" },
        { "'72郁金", "'72yujin 'yj" },
        { "'78郁金M-100", "'78yujinM-100 'yjM" },
        { "'74瓦魔狮", "'74wamoshi 'wms" },
        { "活力够ZX敞篷版", "huoligouZXchangpengban hlgZcpb" },
        { "PMP 700", "PMP 700 P" },
        { "速达", "suda sd" },
        { "温莎敞篷版", "wenshachangpengban wscpb" },
        { "APOC", "APOC A" },
        { "'93大角星", "'93dajiaoxing 'djx" },
        { "爱硕普GZ", "aishuopuGZ aspG" },
        { "号角", "haojiao hj" },
        { "'85皇霸天", "'85huangbatian 'hbt" },
        { "'98超速", "'98chaosu 'cs" },
        { "入侵者", "ruqinzhe rqz" },
        { "'90套索", "'90taosuo 'ts" },
        { "'20刺刑官", "'20cixingguan 'cxg" },
        { "'83慕彻", "'83muche 'mc" },
        { "'71乐园", "'71leyuan 'ly" },
        { "初代", "chudai cd" },
        { "'98史塔尼亚", "'98shitaniya 'stny" },
        { "史塔尼亚G2", "shitaniyaG2 stnyG" },
        { "'95迅走", "'95xunzou 'xz" },
        { "威拉德", "weilade wld" },
        { "'85林地", "'85lindi 'ld" },
        { "蚜虫", "yachong yc" },
        { "格蕾塔", "geleita glt" },
        { "毫厘", "haoli hl" },
        { "矮牛", "ainiu an" },
        { "小淘", "xiaotao xt" },
        { "维瓦尼特", "weiwanite wwnt" },
        { "阿留申", "aliushen als" },
        { "致远", "zhiyuan zy" },
        { "宇航", "yuhang yh" },
        { "行者", "xingzhe xz" },
        { "行者ST-D", "xingzheST-D xzS" },
        { "骑兵XL", "qibingXL qbX" },
        { "剑鱼", "jianyu jy" },
        { "迪布达", "dibuda dbd" },
        { "农夫", "nongfu nf" },
        { "农夫3600LX", "nongfu3600LX nf3" },
        { "情欲猎手XT", "qingyulieshouXT qylsX" },
        { "吉伯力", "jiboli jbl" },
        { "追捕者XL", "zhuibuzheXL zbzX" },
        { "炎魔", "yanmo ym" },
        { "岚山", "lanshan ls" },
        { "岚山XL", "lanshanXL lsX" },
        { "'92爱国者", "'92aiguozhe 'agz" },
        { "瑞巴GTS", "ruibaGTS rbG" },
        { "速神", "sushen ss" },
        { "奔牛", "benniu bn" },
        { "XLS", "XLS X" },
        { "'77匪徒", "'77feitu 'ft" },
        { "'73沙丘征服者", "'73shaqiuzhengfuzhe 'sqzfz" },
        { "爆轰", "baohong bh" },
        { "街头烈焰", "jietoulieyan jtly" },
        { "'82攀登者", "'82pandengzhe 'pdz" },
        { "'67公路霸者巴吉版", "'67gonglubazhebajiban 'glbzbjb" },
        { "DZY 200", "DZY 200 D" },
        { "DZY 80", "DZY 80 D" },
        { "'95恶人", "'95eren 'er" },
        { "卡马乔", "kamaqiao kmq" },
        { "马绍尔", "mashaoer mse" },
        { "不法之徒", "bufazhitu bfzt" },
        { "'86蓝彻", "'86lanche 'lc" },
        { "'84叛逆男女", "'84panninannv 'pnnn" },
        { "利雅塔", "liyata lyt" },
        { "'70利雅塔", "'70liyata 'lyt" },
        { "泽地爆冲", "zedibaochong zdbc" },
        { "维鲁斯", "weilusi wls" },
        { "拓荒者", "tuohuangzhe thz" },
        { "野牛", "yeniu yn" },
        { "野牛1800", "yeniu1800 yn1" },
        { "野牛3800", "yeniu3800 yn3" },
        { "'95野牛", "'95yeniu 'yn" },
        { "'95野牛900", "'95yeniu900 'yn9" },
        { "'84山猫XL", "'84shanmaoXL 'smX" },
        { "卡拉卡拉四驱车", "kalakalasiquche klklsqc" },
        { "争夺者", "zhengduozhe zdz" },
        { "'55山猫500", "'55shanmao500 'sm5" },
        { "'70劲牛", "'70jinniu 'jn" },
        { "守护者TX2", "shouhuzheTX2 shzT" },
        { "岚山皮卡", "lanshanpika lspk" },
        { "追索者", "zhuisuozhe zsz" },
        { "'70追索者", "'70zhuisuozhe 'zsz" },
        { "大脚霸王XL", "dajiaobawangXL djbwX" },
        { "大脚霸王XT", "dajiaobawangXT djbwX" },
        { "'81瓦尔顿", "'81waerdun 'wed" },
        { "'67约塞米蒂", "'67yuesaimidi 'ysmd" },
        { "约塞米蒂1500", "yuesaimidi1500 ysmd1" },
        { "厢村", "xiangcun xc" },
        { "'98小驴", "'98xiaolv 'xl" },
        { "'78安旅者", "'78anlvzhe 'alz" },
        { "旅居", "lvju lj" },
        { "澜波", "lanbo lb" },
        { "劲速", "jinsu js" },
        { "玉米饼餐车", "yumibingcanche ymbcc" },
        { "'74游侠", "'74youxia 'yx" },
        { "'79游侠XL", "'79youxiaXL 'yxX" },
        { "阿尔维诺V1", "aerweinuoV1 aewnV" },
        { "阿瓦鲁斯", "awalusi awls" },
        { "500", "500 5" },
        { "碳纤RS", "tanxianRS txR" },
        { "'72高潮", "'72gaochao 'gc" },
        { "双T", "shuangT sT" },
        { "'72恩斗罗", "'72endouluo 'edl" },
        { "爱时吉", "aishiji asj" },
        { "FCR 1000", "FCR 1000 F" },
        { "雷克卓", "leikezhuo lkz" },
        { "曼切兹", "manqiezi mqz" },
        { "夜刃", "yeren yr" },
        { "光耀", "guangyao gy" },
        { "脉动摩托", "maidongmotuo mdmt" },
        { "桑切斯", "sangqiesi sqs" },
        { "SFB 1000", "SFB 1000 S" },
        { "君主107", "junzhu107 jz1" },
        { "鞭尸者", "bianshizhe bsz" },
        { "BMX", "BMX B" },
        { "巡航者", "xunhangzhe xhz" },
        { "破路", "polu pl" },
        { "E帆", "Efan Ef" },
        { "易骑得", "yiqide yqd" },
        { "隆班单车", "longbandanche lbdc" },
        { "宝玛速", "baomasu bms" },
        { "先驱者", "xianquzhe xqz" },
        { "气动自行车", "qidongzixingche qdzxc" },
        { "轮椅", "lunyi ly" },
        { "风鳄", "fenge fe" },
        { "湛蓝", "zhanlan zl" },
        { "潜浪", "qianlang ql" },
        { "惊涛", "jingtao jt" },
        { "苦恶鸟", "kueniao ken" },
        { "白垩", "baie be" },
        { "狄普娜", "dipuna dpn" },
        { "小艇", "xiaoting xt" },
        { "平板船", "pingbanchuan pbc" },
        { "好运", "haoyun hy" },
        { "85赫名", "85heming 8hm" },
        { "充气火烈鸟", "chongqihuolieniao cqhln" },
        { "充气坐圈", "chongqizuoquan cqzq" },
        { "极速快艇", "jisukuaiting jskt" },
        { "皮划艇", "pihuating pht" },
        { "L35P", "L35P L" },
        { "水上侯爵", "shuishanghoujue sshj" },
        { "内帕", "neipa np" },
        { "浮桥船", "fuqiaochuan fqc" },
        { "罗德", "luode ld" },
        { "水上出租", "shuishangchuzu sscz" },
        { "海上魔女", "haishangmonv hsmn" },
        { "小海鲨", "xiaohaisha xhs" },
        { "赛德娜", "saidena sdn" },
        { "珍水", "zhenshui zs" },
        { "L20S", "L20S L" },
        { "700 GT", "700 GT 7" },
        { "思快乐快艇", "sikuailekuaiting sklkt" },
        { "托兰", "tuolan tl" },
        { "巡游", "xunyou xy" },
        { "水中灵", "shuizhongling szl" },
        { "歼灭者", "jianmiezhe jmz" },
        { "秃鹰直升机", "tuyingzhishengji tyzsj" },
        { "运兵直升机", "yunbingzhishengji ybzsj" },
        { "小蛮牛", "xiaomanniu xmn" },
        { "海雀", "haique hq" },
        { "超级沃利托", "chaojiwolituo cjwlt" },
        { "斯威夫特", "siweifute swft" },
        { "弗拉图斯", "fulatusi flts" },
        { "流光216-C", "liuguang216-C lg2" },
        { "飞骡", "feiluo fl" },
        { "嘟嘟鸟", "duduniao ddn" },
        { "洒药机", "sayaoji syj" },
        { "300-H", "300-H 3" },
        { "020", "020 0" },
        { "015A", "015A 0" },
        { "野鸭", "yeya yy" },
        { "天行巨兽", "tianxingjushou txjs" },
        { "灵气", "lingqi lq" },
        { "夏玛尔", "xiamaer xme" },
        { "救护车", "jiuhuche jhc" },
        { "海卫", "haiwei hw" },
        { "泵浦消防车", "bengpuxiaofangche bpxfc" },
        { "警用小蛮牛", "jingyongxiaomanniu jyxmn" },
        { "警用防暴车", "jingyongfangbaoche jyfbc" },
        { "装甲运兵车", "zhuangjiayunbingche zjybc" },
        { "劲旅", "jinglv jl" },
        { "P-996天煞", "P-996tiansha Pts" },
        { "犀牛坦克", "xiniutanke xntk" },
        { "里奇威", "liqiwei lqw" },
        { "女武神", "nvwushen nws" },
        { "'97班森", "'97bansen 'bs" },
        { "倾卸车", "qingxieche qxc" },
        { "搬运者", "banyunzhe byz" },
        { "MB2-10", "MB2-10 M" },
        { "猛骡", "mengluo ml" },
        { "车辆运送车", "cheliangyunsongche clysc" },
        { "'81魅影改装版", "'81meiyinggaizhuangban 'mygzb" },
        { "'99拦截者", "'99lanjiezhe 'ljz" },
        { "推土车", "tuituche ttc" },
        { "起重机", "qizhongji qzj" },
        { "B3000挖掘机", "B3000wajueji Bwjj" },
        { "矿石搬运车", "kuangshibanyunche ksbyc" },
        { "叉它", "chata ct" },
        { "砂通天", "shatongtian stt" },
        { "TH42伸缩臂叉车", "TH42shensuobichache Tssbcc" },
        { "D7700", "D7700 D" },
        { "机场巴士", "jichangbashi jcbs" },
        { "巴士", "bashi bs" },
        { "白狗巴士", "baigoubashi bgbs" },
        { "租赁巴士", "zulinbashi zlbs" },
        { "驳乐", "bole bl" },
        { "行李拖车", "xinglituoche xltc" },
        { "高尔夫球车", "gaoerfuqiuche gefqc" },
        { "'82高尔夫球车", "'82gaoerfuqiuche 'gefqc" },
        { "犁沟TC 2350", "ligouTC 2350 lgT" },
        { "'32高小夫", "'32gaoxiaofu 'gxf" },
        { "施肥人", "shifeiren sfr" },
        { "机场牵引车", "jichangqianyinche jcqyc" },
        { "喷洒机", "pensaji psj" },
        { "撒播机", "saboji sbj" },
        { "'80洋基", "'80yangji 'yj" },
        { "'99农耕机", "'99nonggengji 'ngj" },
        { "草捆拖车", "caokuntuoche cktc" },
        { "货运拖车", "huoyuntuoche hytc" },
        { "谷物拖车", "guwutuoche gwtc" },
        { "小型拖车", "xiaoxingtuoche xxtc" },
        { "广告拖车", "guanggaotuoche ggtc" },
        { "船用拖车", "chuanyongtuoche cytc" },
        { "挂车", "guache gc" },
        { "鹅颈拖车", "ejingtuoche ejtc" },
        { "拖车", "tuoche tc" },
        { "怀曼拖车", "huaimantuoche hmtc" },
        { "货运列车", "huoyunlieche hylc" },
        { "货运车皮", "huoyunchepi hycp" },
        { "货运集装箱", "huoyunjizhuangxiang hyjzx" },
        { "轻轨运骡", "qingguiyunluo qgyl" },
        { "轻轨列车", "qingguilieche qglc" },
        { "TR5000", "TR5000 T" },
        { "AML 205", "AML 205 A" },
        { "AML C2", "AML C2 A" },
        { "巴士（损坏版）", "bashi（sunhuaiban） bs（shb）" },
        { "巴士（碎片版）", "bashi（suipianban） bs（spb）" },
        { "救护车 · 1", "jiuhuche · 1 jhc " },
        { "救护车 · 2", "jiuhuche · 2 jhc " },
        { "救护车 · 3", "jiuhuche · 3 jhc " },
        { "救护车 · 4", "jiuhuche · 4 jhc " },
        { "救护车 · 5", "jiuhuche · 5 jhc " },
        { "救护车 · 6", "jiuhuche · 6 jhc " },
        { "救护车（另一款）", "jiuhuche（lingyikuan） jhc（lyk）" },
        { "警用装甲运兵车", "jingyongzhuangjiayunbingche jyzjybc" },
        { "警用野牛1800 · 1", "jingyongyeniu1800 · 1 jyyn1" },
        { "警用野牛1800 · 2", "jingyongyeniu1800 · 2 jyyn1" },
        { "警用爆轰", "jingyongbaohong jybh" },
        { "警用劲旅", "jingyongjinlv jyjl" },
        { "警用'07猛牛（2007年款）", "jingyong'07mengniu（2007niankuan） jy'mn（nk）" },
        { "警用'19猛牛 · 1", "jingyong'19mengniu · 1 jy'mn " },
        { "警用'19猛牛 · 2", "jingyong'19mengniu · 2 jy'mn " },
        { "警用'19猛牛 · 3", "jingyong'19mengniu · 3 jy'mn " },
        { "警用秃鹰直升机 · 1", "jingyongtuyingzhishengji · 1 jytyzsj " },
        { "警用秃鹰直升机 · 2", "jingyongtuyingzhishengji · 2 jytyzsj " },
        { "警用秃鹰直升机 · 3", "jingyongtuyingzhishengji · 3 jytyzsj " },
        { "警用秃鹰直升机 · 4", "jingyongtuyingzhishengji · 4 jytyzsj " },
        { "警用秃鹰直升机 · 5", "jingyongtuyingzhishengji · 5 jytyzsj " },
        { "警用海卫 · 1", "jingyonghaiwei · 1 jyhw " },
        { "警用海卫 · 2", "jingyonghaiwei · 2 jyhw " },
        { "警用海卫 · 3", "jingyonghaiwei · 3 jyhw " },
        { "警用海卫 · 4", "jingyonghaiwei · 4 jyhw " },
        { "警用艳妇D10", "jingyongyanfuD10 jyyfD" },
        { "警用小艇", "jingyongxiaoting jyxt" },
        { "警用铁腕地狱火 · 1", "jingyongtiewandiyuhuo · 1 jytwdyh " },
        { "警用铁腕地狱火 · 2", "jingyongtiewandiyuhuo · 2 jytwdyh " },
        { "警用农夫", "jingyongnongfu jynf" },
        { "海岸警卫队农夫3600LX", "haianjingweiduinongfu3600LX hajwdnf3" },
        { "警用追捕者XL", "jingyongzhuibuzheXL jyzbzX" },
        { "警用矮牛 · 1", "jingyongainiu · 1 jyan " },
        { "警用矮牛 · 2", "jingyongainiu · 2 jyan " },
        { "警用矮牛 · 3", "jingyongainiu · 3 jyan " },
        { "警用矮牛 · 4", "jingyongainiu · 4 jyan " },
        { "警用矮牛 · 5", "jingyongainiu · 5 jyan " },
        { "警用矮牛 · 6", "jingyongainiu · 6 jyan " },
        { "警用L35P", "jingyongL35P jyL" },
        { "警用岚山", "jingyonglanshan jyls" },
        { "警用小蛮牛 · 1", "jingyongxiaomanniu · 1 jyxmn " },
        { "警用小蛮牛 · 2", "jingyongxiaomanniu · 2 jyxmn " },
        { "警用小蛮牛 · 3", "jingyongxiaomanniu · 3 jyxmn " },
        { "警用小蛮牛 · 4", "jingyongxiaomanniu · 4 jyxmn " },
        { "警用小蛮牛 · 5", "jingyongxiaomanniu · 5 jyxmn " },
        { "警用小蛮牛 · 6", "jingyongxiaomanniu · 6 jyxmn " },
        { "警用小蛮牛 · 7", "jingyongxiaomanniu · 7 jyxmn " },
        { "警用小蛮牛 · 8", "jingyongxiaomanniu · 8 jyxmn " },
        { "警用小蛮牛 · 9", "jingyongxiaomanniu · 9 jyxmn " },
        { "警用小蛮牛 · 10", "jingyongxiaomanniu · 10 jyxmn " },
        { "警用罗德", "jingyongluode jyld" },
        { "警用防暴车 · 1", "jingyongfangbaoche · 1 jyfbc " },
        { "警用防暴车 · 2", "jingyongfangbaoche · 2 jyfbc " },
        { "警用防暴车 · 3", "jingyongfangbaoche · 3 jyfbc " },
        { "警用防暴车（标准套件） · 1", "jingyongfangbaoche（biaozhuntaojian） · 1 jyfbc（bztj）" },
        { "警用防暴车（标准套件） · 2", "jingyongfangbaoche（biaozhuntaojian） · 2 jyfbc（bztj）" },
        { "警用史塔尼亚G2 · 1", "jingyongshitaniyaG2 · 1 jystnyG" },
        { "警用史塔尼亚G2 · 2", "jingyongshitaniyaG2 · 2 jystnyG" },
        { "警用史塔尼亚G2 · 3", "jingyongshitaniyaG2 · 3 jystnyG" },
        { "警用史塔尼亚G2 · 4", "jingyongshitaniyaG2 · 4 jystnyG" },
        { "警用风暴", "jingyongfengbao jyfb" },
        { "警用维鲁斯", "jingyongweilusi jywls" },
        { "军用'92爱国者 · 1", "junyong'92aiguozhe · 1 jy'agz " },
        { "军用'92爱国者 · 2", "junyong'92aiguozhe · 2 jy'agz " },
        { "军用'92爱国者 · 3", "junyong'92aiguozhe · 3 jy'agz " },
        { "军用'92爱国者 · 4", "junyong'92aiguozhe · 4 jy'agz " },
        { "巴士（另一款）", "bashi（lingyikuan） bs（lyk）" },
        { "旅居出租车", "lvjuchuzuche ljczc" },
        { "车辆运送车（另一款）", "cheliangyunsongche（lingyikuan） clysc（lyk）" },
        { "史塔尼亚G2出租车 · 1", "shitaniyaG2chuzuche · 1 stnyGczc " },
        { "史塔尼亚G2出租车 · 2", "shitaniyaG2chuzuche · 2 stnyGczc " },
        { "史塔尼亚G2出租车 · 3", "shitaniyaG2chuzuche · 3 stnyGczc " },
        { "救生维鲁斯", "jiushengweilusi jswls" },
        { "公爵1922", "gongjue1922 gj1" },
        { "美景卡林加.50", "meijingkalinjia.50 mjklj." },
        { "吉拉迪ES18", "jiladiES18 jldE" },
        { "吉拉迪ES9", "jiladiES9 jldE" },
        { "克洛泽K17", "keluozeK17 klzK" },
        { "克洛泽K17 MCD", "keluozeK17 MCD klzK" },
        { "施拉姆DRX", "shilamuDRX slmD" },
        { "天蝎座尼珀.38", "tianxiezuonipo.38 txznp." },
        { "公爵野马.357", "gongjueyema.357 gjym." },
        { "霍克与立德.38", "huokeyulide.38 hkyld." },
        { "霍克与立德摩根", "huokeyulidemogen hkyldmg" },
        { "天蝎座阿库鲁斯", "tianxiezuoakulusi txzakls" },
        { "沃瑟姆WCR1", "wosemuWCR1 wsmW" },
        { "AdB PD-90", "AdB PD-90 A" },
        { "BZI瓦特拉", "BZIwatela Bwtl" },
        { "迪弗科技DSG", "difukejiDSG dfkjD" },
        { "施拉姆DW-9", "shilamuDW-9 slmD" },
        { "冯·伏厄VF5", "feng·fueVF5 f·feV" },
        { "冯·伏厄VF5C", "feng·fueVF5C f·feV" },
        { "沃瑟姆W-10", "wosemuW-10 wsmW" },
        { "掌武9型", "zhangwu9xing zw9x" },
        { "福穹金雀花425", "fuqiongjinquehua425 fqjqh4" },
        { "福穹莫兰德850", "fuqiongmolande850 fqmld8" },
        { "吉拉迪AZ1200", "jiladiAZ1200 jldA" },
        { "吉拉迪超级400", "jiladichaoji400 jldcj4" },
        { "吉拉迪维罗", "jiladiweiluo jldwl" },
        { "古德温爆射管12", "gudewenbaosheguan12 gdwbsg1" },
        { "科兹洛夫KVGA-12", "keziluofuKVGA-12 kzlfK" },
        { "梅森与基恩远射", "meisenyujienyuanshe msyjeys" },
        { "梅森与基恩短管", "meisenyujienduanguan msyjedg" },
        { "舒兹伯利漂泊者", "shuzibolipiaobozhe szblpbz" },
        { "舒兹伯利流浪汉", "shuziboliliulanghan szblllh" },
        { "AdB FRA", "AdB FRA A" },
        { "公爵556", "gongjue556 gj5" },
        { "希林格异教徒", "xilingeyijiaotu xlgyjt" },
        { "科兹洛夫雌鹿", "keziluofucilu kzlfcl" },
        { "科兹洛夫KZ-59", "keziluofuKZ-59 kzlfK" },
        { "冯·伏厄VF-G1", "feng·fueVF-G1 f·feV" },
        { "霍克与立德调停者", "huokeyulidetiaotingzhe hkyldttz" },
        { "希林格M306", "xilingeM306 xlgM" },
        { "希林格M306 TMR", "xilingeM306 TMR xlgM" },
        { "沃瑟姆W-14", "wosemuW-14 wsmW" },
        { "沃瑟姆W-22", "wosemuW-22 wsmW" },
        { "美景FF-50", "meijingFF-50 mjF" },
        { "美景FF-SR", "meijingFF-SR mjF" },
        { "福穹莱尔德350", "fuqionglaierde350 fqled3" },
        { "舒兹伯利SM-69", "shuziboliSM-69 szblS" },
        { "舒兹伯利SMS-01", "shuziboliSMS-01 szblS" },
        { "AdB M350", "AdB M350 A" },
        { "古德温LMG 6", "gudewenLMG 6 gdwL" },
        { "阿拉斯蛮牛头", "alasimanniutou alsmnt" },
        { "迪弗科技GLR40", "difukejiGLR40 dfkjG" },
        { "豪纳斯H-AT", "haonasiH-AT hnsH" },
        { "希林格爆破者", "xilingebaopozhe xlgbpz" },
        { "阿拉斯闪光", "alasishanguang alssg" },
        { "闪光手榴弹", "shanguangshouliudan sgsld" },
        { "破片手榴弹", "popianshouliudan ppsld" },
        { "汽油弹", "qiyoudan qyd" },
        { "黏弹", "niandan nd" },
        { "铝棒", "lvbang lb" },
        { "棒球棒", "bangqiubang bqb" },
        { "警棍", "jinggun jg" },
        { "铜质指虎", "tongzhizhihu tzzh" },
        { "野外生存刀", "yewaishengcundao ywscd" },
        { "厨师刀", "chushidao csd" },
        { "羊角锤", "yangjiaochui yjc" },
        { "剁刀", "duodao dd" },
        { "石工锤", "shigongchui sgc" },
        { "战斗小刀", "zhandouxiaodao zdxd" },
        { "撬棍", "qiaogun qg" },
        { "潜水刀", "qianshuidao qsd" },
        { "日常小刀", "richangxiaodao rcxd" },
        { "片鱼刀", "pianyudao pyd" },
        { "猎刀", "liedao ld" },
        { "开山刀", "kaishandao ksd" },
        { "木槌", "muchui mc" },
        { "管子", "guanzi gz" },
        { "管钳扳手", "guanqianbanshou gqbs" },
        { "台球杆", "taiqiugan tqg" },
        { "铁锹", "tieqiao tq" },
        { "大锤", "dachui dc" },
        { "铲子", "chanzi cz" },
        { "生存刀", "shengcundao scd" },
        { "弹簧刀", "tanhuangdao thd" },
        { "扭矩扳手", "niujubanshou njbs" },
        { "蔬菜刀", "shucaidao scd" },
        { "扳手", "banshou bs" },
        { "双筒望远镜", "shuangtongwangyuanjing stwyj" },
        { "相机", "xiangji xj" },
        { "鱼竿", "yugan yg" },
        { "手电筒", "shoudiantong sdt" },
        { "油桶", "youtong yt" },
        { "金属探测器", "jinshutanceqi jstcq" },
        { "篮球", "lanqiu lq" },
        { "高尔夫球杆", "gaoerfuqiugan gefqg" },
        { "复活节彩蛋", "fuhuojiecaidan fhjcd" },
        { "橄榄球", "ganlanqiu glq" },
        { "迷你橄榄球", "miniganlanqiu mnglq" },
        { "网球拍", "wangqiupai wqp" },
        { "排球", "paiqiu pq" },
        { "哇咿飞盘", "wayifeipan wyfp" },
        { "线圈电击枪", "xianquandianjiqiang xqdjq" },
        { "超级跑车", "chaojipaoche cjpc" },
        { "跑车", "paoche pc" },
        { "经典跑车", "jingdianpaoche jdpc" },
        { "肌肉车", "jirouche jrc" },
        { "双门轿跑", "shuangmenjiaopao smjp" },
        { "轿车", "jiaoche jc" },
        { "紧凑型车", "jincouxingche jcxc" },
        { "运动型多用途车", "yundongxingduoyongtuche ydxdytc" },
        { "越野车", "yueyeche yyc" },
        { "皮卡与卡车", "pikayukache pkykc" },
        { "厢式车", "xiangshiche xsc" },
        { "摩托车", "motuoche mtc" },
        { "自行车与代步车", "zixingcheyudaibuche zxcydbc" },
        { "船艇", "chuanting ct" },
        { "直升机", "zhishengji zsj" },
        { "飞机", "feiji fj" },
        { "警用与应急", "jingyongyuyingji jyyyj" },
        { "军用载具", "junyongzaiju jyzj" },
        { "商用载具", "shangyongzaiju syzj" },
        { "工业载具", "gongyezaiju gyzj" },
        { "公交与服务车", "gongjiaoyufuwuche gjyfwc" },
        { "工具车", "gongjuche gjc" },
        { "列车", "lieche lc" },
        { "损坏版本", "sunhuaibanben shbb" },
        { "手枪", "shouqiang sq" },
        { "左轮手枪", "zuolunshouqiang zlsq" },
        { "冲锋枪", "chongfengqiang cfq" },
        { "霰弹枪", "xiandanqiang xdq" },
        { "突击与战术步枪", "tujiyuzhanshubuqiang tjyzsbq" },
        { "狙击步枪", "jujibuqiang jjbq" },
        { "重型武器与发射器", "zhongxingwuqiyufasheqi zxwqyfsq" },
        { "爆炸物", "baozhawu bzw" },
        { "近战武器", "jinzhanwuqi jzwq" },
        { "工具与运动器材", "gongjuyuyundongqicai gjyydqc" },
    };
    static const auto pinyin = []() {
        std::unordered_map<std::string_view, std::string_view> m;
        m.reserve(std::size(kPinyinEntries) * 2u);
        for (const auto& e : kPinyinEntries) {
            m.emplace(e.zh, e.pinyin);
        }
        return m;
    }();
    const bool ped_ids = (page.id == "model_all" || page.id.starts_with("model_cat_") ||
                          page.id == "bg_spawn_all" || page.id.starts_with("bg_spawn_cat_")) &&
                         i18n.language() == "zh-CN";
    const bool poi = (page.id == "tp_poi_all" || page.id.starts_with("poi_cat_")) &&
                     i18n.language() == "zh-CN";
    const bool scenes = (page.id == "self_scen_all" || page.id.starts_with("scen_cat_")) &&
                        i18n.language() == "zh-CN";
    const bool wardrobe_labels = (page.id == "wardrobe_all" || page.id.starts_with("wardrobe_cat_")) &&
                                 i18n.language() == "zh-CN";
    const bool prop_labels = (page.id == "obj_all" || page.id == "obj_pictures" ||
                              page.id.starts_with("obj_group_")) &&
                             i18n.language() == "zh-CN";
    for (auto& row : page.rows) {
        if (!row.label.empty()) {
            const auto original = row.label;
            row.label = i18n.translate(row.label);
            if (ped_ids && original == row.label && original.find('_') != std::string::npos)
                row.label = i18n.translate("ped.label." + original);
            if (poi && original == row.label)
                row.label = i18n.translate("poi.label." + original);
            if (scenes && original == row.label && row.right_text == "PLAY")
                row.label = i18n.translate("scene.label." + original);
            if (wardrobe_labels && original == row.label && row.on_secondary && !original.starts_with("Item 0x") && !original.starts_with("Outfit 0x")) {
                const auto translated = i18n.translate("wardrobe.label." + original);
                if (translated != original) row.label = translated;
            }
            if (prop_labels && row.kind == RowKind::Action && original == row.label) {
                std::string translated;
                if (const auto slash = row.id.rfind('/'); slash != std::string::npos && slash + 1u < row.id.size()) {
                    const std::string model_key = "prop.model." + row.id.substr(slash + 1u);
                    // Scoped lookup: an unresolved key that only had its embedded
                    // model id expanded must not count as a translation.
                    std::string by_model;
                    if (i18n.translate_scoped(model_key, by_model)) {
                        translated = std::move(by_model);
                    }
                }
                if (translated.empty()) {
                    const std::string label_key = "prop.label." + original;
                    const auto by_label = i18n.translate(label_key);
                    if (by_label != label_key) {
                        translated = by_label;
                    }
                }
                if (!translated.empty() && translated != original) {
                    row.label = std::move(translated);
                }
            }
            if (original != row.label) {
                row.search_aliases = original;
                // Full label first (entries such as "救护车 · 1" own their aliases), then
                // the name without its variant, then without a trailing " · model_id".
                const std::string_view full(row.label);
                const auto no_variant = full.substr(0, full.rfind(" ("));
                std::string_view no_model_id{};
                constexpr std::string_view kDotSep = " · ";
                if (const auto dot = no_variant.rfind(kDotSep); dot != std::string_view::npos) {
                    const auto suffix = no_variant.substr(dot + kDotSep.size());
                    if (!suffix.empty() &&
                        suffix.find_first_not_of("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-") ==
                            std::string_view::npos) {
                        no_model_id = no_variant.substr(0, dot);
                    }
                }
                for (const auto candidate : {full, no_variant, no_model_id}) {
                    if (candidate.empty()) continue;
                    if (const auto it = pinyin.find(candidate); it != pinyin.end()) {
                        row.search_aliases += " ";
                        row.search_aliases += it->second;
                        break;
                    }
                }
            }
        }
        if (!row.description.empty()) {
            row.description = i18n.translate(row.description);
        }
        if (!row.right_text.empty()) {
            row.right_text = i18n.translate(row.right_text);
        }
        if (!row.input_prompt.empty()) {
            row.input_prompt = i18n.translate(row.input_prompt);
        }
        for (auto& ch : row.choices) {
            if (!ch.empty()) {
                ch = i18n.translate(ch);
            }
        }
    }
}

namespace {

std::string compact_crumb_label(const std::string& menu_id, const std::string& subtitle) {
    if (menu_id == "main") {
        return global_menu_i18n().translate("MAIN");
    }
    std::string s = subtitle.empty() ? menu_id : subtitle;
    // Strip trailing parenthetical counters such as "VEHICLE SPAWNER (110)" -> "VEHICLE SPAWNER".
    const size_t paren = s.rfind(" (");
    if (paren != std::string::npos && paren > 2u && !s.empty() && s.back() == ')') {
        s.erase(paren);
    }
    s = to_upper_latin(s);
    constexpr std::string_view kMenuSuffix = " MENU";
    if (s.size() > kMenuSuffix.size() &&
        s.compare(s.size() - kMenuSuffix.size(), kMenuSuffix.size(), kMenuSuffix) == 0) {
        s.erase(s.size() - kMenuSuffix.size());
    }
    return global_menu_i18n().translate(s);
}

std::string format_float_value(const MenuRow& row) {
    if (!row.right_text.empty()) {
        return row.right_text;
    }
    const char* fmt = row.float_fmt.empty() ? "%.1f" : row.float_fmt.c_str();
    char buf[64]{};
    const int written = std::snprintf(buf, sizeof(buf), fmt, static_cast<double>(row.float_val));
    if (written <= 0) {
        std::snprintf(buf, sizeof(buf), "%.1f", static_cast<double>(row.float_val));
    }
    return std::string(buf);
}

void draw_drop_shadow(ImDrawList* dl, ImVec2 min_p, ImVec2 max_p, float rounding = 0.0f) {
    dl->AddRectFilled(
        ImVec2(min_p.x - 1.0f, min_p.y + 1.0f),
        ImVec2(max_p.x + 2.0f, max_p.y + 3.0f),
        IM_COL32(0, 0, 0, 72),
        rounding);
    dl->AddRectFilled(
        ImVec2(min_p.x - 3.0f, min_p.y + 3.0f),
        ImVec2(max_p.x + 5.0f, max_p.y + 6.0f),
        IM_COL32(0, 0, 0, 36),
        rounding);
}

// Draws a crisp 5-pointed filled star using 5 convex triangles around center.
void draw_filled_star(ImDrawList* dl, float cx, float cy, float outer_r, ImU32 col) {
    const float inner_r = outer_r * 0.43f;
    std::array<ImVec2, 10> pts{};
    for (size_t i = 0; i < 10; ++i) {
        const float angle = -kHalfPi + static_cast<float>(i) * (kTwoPi / 10.0f);
        const float r = ((i & 1u) == 0u) ? outer_r : inner_r;
        pts[i] = ImVec2(cx + std::cos(angle) * r, cy + std::sin(angle) * r);
    }
    const ImVec2 center(cx, cy);
    for (size_t i = 0; i < 10; ++i) {
        dl->AddTriangleFilled(center, pts[i], pts[(i + 1u) % 10u], col);
    }
}

void draw_double_chevron_right(ImDrawList* dl, float right_x, float center_y, float size, ImU32 col) {
    const float h = size * 0.45f;
    const float w = size * 0.40f;
    const float gap = size * 0.42f;
    const float thickness = 1.65f;

    const float x2_tip = right_x;
    const ImVec2 p2[3] = {
        ImVec2(x2_tip - w, center_y - h),
        ImVec2(x2_tip, center_y),
        ImVec2(x2_tip - w, center_y + h),
    };
    dl->AddPolyline(p2, 3, col, ImDrawFlags_None, thickness);

    const float x1_tip = right_x - gap;
    const ImVec2 p1[3] = {
        ImVec2(x1_tip - w, center_y - h),
        ImVec2(x1_tip, center_y),
        ImVec2(x1_tip - w, center_y + h),
    };
    dl->AddPolyline(p1, 3, col, ImDrawFlags_None, thickness);
}

void draw_up_down_chevrons(ImDrawList* dl, float center_x, float center_y,
                           ImU32 up_col, ImU32 down_col) {
    const float w = 4.6f;
    const float h = 3.4f;
    const float gap = 1.8f;
    const float thickness = 1.6f;

    const ImVec2 up[3] = {
        ImVec2(center_x - w, center_y - gap),
        ImVec2(center_x, center_y - gap - h),
        ImVec2(center_x + w, center_y - gap),
    };
    dl->AddPolyline(up, 3, up_col, ImDrawFlags_None, thickness);

    const ImVec2 dn[3] = {
        ImVec2(center_x - w, center_y + gap),
        ImVec2(center_x, center_y + gap + h),
        ImVec2(center_x + w, center_y + gap),
    };
    dl->AddPolyline(dn, 3, down_col, ImDrawFlags_None, thickness);
}

void draw_slider_value(ImDrawList* dl, ImFont* font, float font_size,
                       float right_x, float row_center_y,
                       const std::string& val_text, bool selected, const ThemePalette& pal,
                       const FallbackGlyphProvider* fb = nullptr) {
    const float arrow_w = 4.2f;
    const float arrow_h = 3.8f;
    const float arrow_pad = 7.0f;
    const float thickness = 1.5f;

    const ImVec2 text_sz = measure_utf8_text(font, font_size, val_text.c_str(), 0.0f, fb);
    const float right_arrow_tip = right_x;
    const float text_x = snap_px(right_arrow_tip - arrow_w - arrow_pad - text_sz.x);
    const float text_y = snap_px(row_center_y - text_sz.y * 0.5f);
    const float left_arrow_tip = text_x - arrow_pad - arrow_w;

    const ImU32 arrow_col = selected ? IM_COL32(20, 28, 40, 220) : pal.accent;
    const ImU32 text_col = selected ? IM_COL32(11, 14, 20, 255) : IM_COL32(236, 241, 248, 245);

    const ImVec2 left_pts[3] = {
        ImVec2(left_arrow_tip + arrow_w, row_center_y - arrow_h),
        ImVec2(left_arrow_tip, row_center_y),
        ImVec2(left_arrow_tip + arrow_w, row_center_y + arrow_h),
    };
    dl->AddPolyline(left_pts, 3, arrow_col, ImDrawFlags_None, thickness);

    draw_utf8_text(dl, font, font_size, ImVec2(text_x, text_y), text_col, val_text.c_str(), 0.0f, fb);

    const ImVec2 right_pts[3] = {
        ImVec2(right_arrow_tip - arrow_w, row_center_y - arrow_h),
        ImVec2(right_arrow_tip, row_center_y),
        ImVec2(right_arrow_tip - arrow_w, row_center_y + arrow_h),
    };
    dl->AddPolyline(right_pts, 3, arrow_col, ImDrawFlags_None, thickness);
}

void draw_toggle_pill(ImDrawList* dl, ImFont* bold_font, float font_size,
                      float right_x, float row_center_y,
                      bool enabled, bool selected, const ThemePalette& pal,
                      float ui_scale = 1.0f,
                      const FallbackGlyphProvider* fb = nullptr) {
    const std::string label_str = global_menu_i18n().translate(enabled ? "ON" : "OFF");
    const char* label = label_str.c_str();
    const float tag_size = std::max(10.5f, font_size * 0.72f);
    const ImVec2 sz = measure_utf8_text(bold_font, tag_size, label, 0.0f, fb);
    const float pill_w = snap_px(std::max(38.0f * ui_scale, sz.x + 14.0f * ui_scale));
    const float pill_h = snap_px(17.0f * ui_scale);
    const float x1 = snap_px(right_x);
    const float x0 = x1 - pill_w;
    const float y0 = snap_px(row_center_y - pill_h * 0.5f);
    const float y1 = y0 + pill_h;
    const float rounding = 3.0f;

    ImU32 fill_col = 0;
    ImU32 border_col = 0;
    ImU32 txt_col = 0;

    if (enabled) {
        if (selected) {
            fill_col = pal.toggle_on_sel;
            border_col = pal.toggle_on_sel;
            txt_col = IM_COL32(255, 255, 255, 255);
        } else {
            fill_col = scale_alpha(pal.toggle_on, 0.16f);
            border_col = scale_alpha(pal.toggle_on, 0.85f);
            txt_col = pal.toggle_on;
        }
    } else {
        if (selected) {
            fill_col = IM_COL32(15, 23, 42, 24);
            border_col = IM_COL32(15, 23, 42, 96);
            txt_col = IM_COL32(62, 74, 92, 255);
        } else {
            fill_col = IM_COL32(255, 255, 255, 14);
            border_col = IM_COL32(148, 163, 184, 90);
            txt_col = IM_COL32(142, 156, 176, 225);
        }
    }

    dl->AddRectFilled(ImVec2(x0, y0), ImVec2(x1, y1), fill_col, rounding);
    dl->AddRect(ImVec2(x0, y0), ImVec2(x1, y1), border_col, rounding, ImDrawFlags_None, 1.0f);

    const float tx = snap_px(x0 + (pill_w - sz.x) * 0.5f);
    const float ty = snap_px(y0 + (pill_h - sz.y) * 0.5f);
    draw_utf8_text(dl, bold_font, tag_size, ImVec2(tx, ty), txt_col, label, 0.0f, fb);
}

std::string format_rpm_label(float rpm_value) {
    const int rpm_int = static_cast<int>(std::round(std::clamp(rpm_value, 0.0f, 30000.0f)));
    char buf[32]{};
    if (rpm_int >= 1000) {
        std::snprintf(buf, sizeof(buf), "%d,%03d RPM", rpm_int / 1000, rpm_int % 1000);
    } else {
        std::snprintf(buf, sizeof(buf), "%d RPM", rpm_int);
    }
    return buf;
}

void draw_speedometer(ImDrawList* dl, float screen_w, float screen_h,
                      ImFont* bold_font,
                      const HudState& hud, const ThemePalette& pal,
                      float ui_scale = 1.0f,
                      float bg_opacity = kMenuOpacityDefault,
                      const FallbackGlyphProvider* fb = nullptr) {
    if (!hud.show_speedometer || !hud.in_vehicle) {
        return;
    }

    const float panel_alpha = sanitize_menu_opacity(bg_opacity);
    const bool has_rpm = std::isfinite(hud.engine_rpm) && hud.engine_rpm >= 0.0f;
    const float rpm_val = has_rpm ? std::clamp(hud.engine_rpm, 0.0f, 30000.0f) : 0.0f;

    const float base_scale = std::clamp(screen_h / 1080.0f, 0.72f, 1.35f);
    const float scale = std::clamp(base_scale * sanitize_ui_scale(ui_scale), 0.65f, 1.90f);
    const float box_w = snap_px(196.0f * scale);
    const float box_h = snap_px((has_rpm ? 94.0f : 76.0f) * scale);
    const float margin_x = snap_px(28.0f * scale);
    const float margin_y = snap_px(28.0f * scale);

    const float x1 = screen_w - margin_x;
    const float x0 = x1 - box_w;
    const float y1 = screen_h - margin_y;
    const float y0 = y1 - box_h;

    draw_drop_shadow(dl, ImVec2(x0, y0), ImVec2(x1, y1), 3.0f);

    // Dark translucent gradient panel
    dl->AddRectFilledMultiColor(
        ImVec2(x0, y0), ImVec2(x1, y1),
        scale_alpha(IM_COL32(14, 21, 34, 226), panel_alpha),
        scale_alpha(IM_COL32(14, 21, 34, 226), panel_alpha),
        scale_alpha(IM_COL32(8, 12, 20, 240), panel_alpha),
        scale_alpha(IM_COL32(8, 12, 20, 240), panel_alpha));
    dl->AddRect(ImVec2(x0, y0), ImVec2(x1, y1), IM_COL32(255, 255, 255, 26), 0.0f, ImDrawFlags_None, 1.0f);

    // Top theme accent hairline
    dl->AddRectFilled(ImVec2(x0, y0), ImVec2(x1, y0 + 2.0f), pal.accent);

    const float kmh = std::isfinite(hud.speed_kmh) ? std::clamp(hud.speed_kmh, 0.0f, 9999.0f) : 0.0f;
    const float display_speed = hud.use_mph ? (kmh * 0.621371f) : kmh;
    const int speed_int = static_cast<int>(std::round(display_speed));

    char speed_buf[16]{};
    std::snprintf(speed_buf, sizeof(speed_buf), "%d", speed_int);
    const auto unit = global_menu_i18n().translate(hud.use_mph ? "MPH" : "KM/H");

    const float num_size = std::clamp(44.0f * scale, 31.0f, 54.0f);
    const float unit_size = std::clamp(14.5f * scale, 11.5f, 19.0f);
    const float label_size = std::clamp(11.5f * scale, 9.5f, 14.0f);
    const float pad_x = snap_px(14.0f * scale);

    const ImVec2 num_sz = bold_font->CalcTextSizeA(num_size, FLT_MAX, 0.0f, speed_buf);
    const ImVec2 unit_sz = measure_utf8_text(bold_font, unit_size, unit.c_str(), 0.0f, fb);

    const float num_y = snap_px(y0 + (has_rpm ? 14.0f : 7.0f) * scale);
    const float baseline_y = snap_px(num_y + num_sz.y);
    const float unit_x = snap_px(x1 - pad_x - unit_sz.x);
    const float unit_y = snap_px(baseline_y - unit_sz.y - 4.0f * scale);
    const float num_x = snap_px(std::max(x0 + pad_x, unit_x - 8.0f * scale - num_sz.x));

    const std::string speed_lbl = global_menu_i18n().translate("SPEED");
    draw_utf8_text(dl, bold_font, label_size, ImVec2(x0 + pad_x, snap_px(y0 + 10.0f * scale)),
                   IM_COL32(148, 163, 184, 180), speed_lbl.c_str(), 0.0f, fb);

    // Subtle Engine RPM pill (live GET_VEHICLE_ENVEFF_SCALE powertrain readout)
    if (has_rpm) {
        const std::string rpm_text = format_rpm_label(rpm_val);
        const float rpm_font_sz = std::clamp(11.0f * scale, 9.0f, 13.5f);
        const ImVec2 rpm_sz = bold_font->CalcTextSizeA(rpm_font_sz, FLT_MAX, 0.0f, rpm_text.c_str());
        const float pill_pad_x = snap_px(6.0f * scale);
        const float pill_h = snap_px(16.0f * scale);
        const float pill_w = snap_px(rpm_sz.x + pill_pad_x * 2.0f);
        const float px1 = snap_px(x1 - pad_x);
        const float px0 = px1 - pill_w;
        const float py0 = snap_px(y0 + 7.5f * scale);
        const float py1 = py0 + pill_h;

        const float rpm_ratio = std::clamp(rpm_val / 9000.0f, 0.0f, 1.0f);
        const ImU32 rpm_accent = (rpm_ratio > 0.85f)
            ? IM_COL32(255, 92, 92, 255)
            : (rpm_ratio > 0.65f ? IM_COL32(255, 198, 72, 255) : pal.accent);

        dl->AddRectFilled(ImVec2(px0, py0), ImVec2(px1, py1), scale_alpha(rpm_accent, 0.16f), 3.0f);
        dl->AddRect(ImVec2(px0, py0), ImVec2(px1, py1), scale_alpha(rpm_accent, 0.72f), 3.0f, ImDrawFlags_None, 1.0f);
        dl->AddText(bold_font, rpm_font_sz,
                    ImVec2(snap_px(px0 + (pill_w - rpm_sz.x) * 0.5f),
                           snap_px(py0 + (pill_h - rpm_sz.y) * 0.5f)),
                    rpm_accent, rpm_text.c_str());
    }

    // Subtle drop shadow under digits
    dl->AddText(bold_font, num_size, ImVec2(num_x + 1.0f, num_y + 1.0f), IM_COL32(0, 0, 0, 145), speed_buf);
    dl->AddText(bold_font, num_size, ImVec2(num_x, num_y), IM_COL32(246, 249, 255, 255), speed_buf);
    draw_utf8_text(dl, bold_font, unit_size, ImVec2(unit_x, unit_y), pal.accent, unit.c_str(), 0.0f, fb);

    // Sleek speed bar + optional tachometer RPM line directly underneath
    const float bar_h = std::max(4.0f, snap_px(4.5f * scale));
    const float tach_h = has_rpm ? std::max(2.5f, snap_px(2.5f * scale)) : 0.0f;
    const float tach_gap = has_rpm ? snap_px(4.0f * scale) : 0.0f;
    const float bar_x0 = x0 + pad_x;
    const float bar_x1 = x1 - pad_x;
    const float tach_y1 = y1 - snap_px(9.0f * scale);
    const float tach_y0 = tach_y1 - tach_h;
    const float bar_y1 = has_rpm ? (tach_y0 - tach_gap) : (y1 - snap_px(10.0f * scale));
    const float bar_y0 = bar_y1 - bar_h;
    const float ratio = std::clamp(kmh / 300.0f, 0.0f, 1.0f);

    dl->AddRectFilled(ImVec2(bar_x0, bar_y0), ImVec2(bar_x1, bar_y1), IM_COL32(255, 255, 255, 28), 1.5f);
    if (ratio > 0.005f) {
        const float fill_x1 = bar_x0 + (bar_x1 - bar_x0) * ratio;
        const ImU32 high_col = (ratio > 0.78f)
            ? IM_COL32(255, 92, 92, 255)
            : (ratio > 0.50f ? IM_COL32(255, 198, 72, 255) : pal.accent);
        dl->AddRectFilledMultiColor(
            ImVec2(bar_x0, bar_y0), ImVec2(fill_x1, bar_y1),
            pal.accent, high_col, high_col, pal.accent);
    }

    if (has_rpm) {
        const float rpm_ratio = std::clamp(rpm_val / 9000.0f, 0.0f, 1.0f);
        dl->AddRectFilled(ImVec2(bar_x0, tach_y0), ImVec2(bar_x1, tach_y1), IM_COL32(255, 255, 255, 20), 1.0f);
        if (rpm_ratio > 0.005f) {
            const float tach_fill_x1 = bar_x0 + (bar_x1 - bar_x0) * rpm_ratio;
            const ImU32 tach_col = (rpm_ratio > 0.85f)
                ? IM_COL32(255, 84, 84, 255)
                : (rpm_ratio > 0.65f ? IM_COL32(255, 194, 68, 255) : scale_alpha(pal.accent, 0.90f));
            dl->AddRectFilledMultiColor(
                ImVec2(bar_x0, tach_y0), ImVec2(tach_fill_x1, tach_y1),
                scale_alpha(pal.accent, 0.75f), tach_col, tach_col, scale_alpha(pal.accent, 0.75f));
        }
    }
}

void draw_telemetry_hud(ImDrawList* dl, float screen_w, float screen_h,
                        ImFont* body_font, ImFont* bold_font,
                        const HudState& hud, float fps_value,
                        bool menu_open, float menu_x, float menu_y, float menu_w,
                        const ThemePalette& pal,
                        float ui_scale = 1.0f,
                        float bg_opacity = kMenuOpacityDefault,
                        const FallbackGlyphProvider* fb = nullptr) {
    const float panel_alpha = sanitize_menu_opacity(bg_opacity);
    const float base_scale = std::clamp(screen_h / 1080.0f, 0.72f, 1.35f);
    const float scale = std::clamp(base_scale * sanitize_ui_scale(ui_scale), 0.65f, 1.90f);
    const float label_sz = std::clamp(11.0f * scale, 9.5f, 20.0f);
    const float val_sz = std::clamp(14.5f * scale, 12.0f, 26.0f);
    const float pad_x = snap_px(12.0f * scale);
    const float seg_gap = snap_px(11.0f * scale);
    const float bar_h = snap_px(32.0f * scale);
    const float margin_x = snap_px(24.0f * scale);
    const float margin_y = snap_px(20.0f * scale);

    const float px = std::isfinite(hud.player_x) ? std::clamp(hud.player_x, -99999.0f, 99999.0f) : 0.0f;
    const float py = std::isfinite(hud.player_y) ? std::clamp(hud.player_y, -99999.0f, 99999.0f) : 0.0f;
    const float pz = std::isfinite(hud.player_z) ? std::clamp(hud.player_z, -99999.0f, 99999.0f) : 0.0f;

    char coords_buf[64]{};
    std::snprintf(coords_buf, sizeof(coords_buf), "%.1f, %.1f, %.1f",
                  static_cast<double>(px), static_cast<double>(py), static_cast<double>(pz));

    float norm_hdg = std::isfinite(hud.heading_deg) ? std::fmod(hud.heading_deg, 360.0f) : 0.0f;
    if (norm_hdg < 0.0f) {
        norm_hdg += 360.0f;
    }
    int hdg_deg_int = static_cast<int>(std::round(norm_hdg)) % 360;
    if (hdg_deg_int < 0) {
        hdg_deg_int += 360;
    }
    const char* cardinal = cardinal_from_heading_deg(norm_hdg);
    char compass_buf[24]{};
    std::snprintf(compass_buf, sizeof(compass_buf), "%s %03d", cardinal, hdg_deg_int);

    const int ch = std::clamp(hud.clock_hour, 0, 23);
    const int cm = std::clamp(hud.clock_min, 0, 59);
    char clock_buf[16]{};
    std::snprintf(clock_buf, sizeof(clock_buf), "%02d:%02d", ch, cm);

    const int wanted = std::clamp(hud.wanted_level, 0, 6);

    const float safe_fps = std::isfinite(fps_value) ? std::clamp(fps_value, 0.0f, 999.0f) : 0.0f;
    const int fps_int = static_cast<int>(std::round(safe_fps));
    char fps_buf[16]{};
    std::snprintf(fps_buf, sizeof(fps_buf), "%d", fps_int);

    const bool has_protag = !hud.protagonist_name.empty();
    std::string protag_text;
    if (has_protag) {
        protag_text = global_menu_i18n().translate(to_upper_ascii(hud.protagonist_name));
    }

    bool has_zone = !hud.zone_name.empty();
    std::string zone_text;
    if (has_zone) {
        zone_text = global_menu_i18n().translate(hud.zone_name);
    }

    const auto area_label = global_menu_i18n().translate("AREA");
    const auto heading_label = global_menu_i18n().translate("HDG");
    const auto clock_label = global_menu_i18n().translate("TIME");
    const auto mode_pill_label = global_menu_i18n().translate(hud.freecam_active ? "FREECAM" : "NOCLIP");

    const ImVec2 protag_lbl_sz = has_protag
        ? measure_utf8_text(bold_font, label_sz, protag_text.c_str(), 0.0f, fb)
        : ImVec2(0.0f, 0.0f);
    ImVec2 zone_lbl_sz = has_zone
        ? measure_utf8_text(bold_font, label_sz, area_label.c_str(), 0.0f, fb)
        : ImVec2(0.0f, 0.0f);
    ImVec2 zone_val_sz = has_zone
        ? measure_utf8_text(body_font, val_sz, zone_text.c_str(), 0.0f, fb)
        : ImVec2(0.0f, 0.0f);
    const ImVec2 xyz_lbl_sz = bold_font->CalcTextSizeA(label_sz, FLT_MAX, 0.0f, "XYZ");
    const ImVec2 xyz_val_sz = body_font->CalcTextSizeA(val_sz, FLT_MAX, 0.0f, coords_buf);
    const ImVec2 hdg_lbl_sz = measure_utf8_text(bold_font, label_sz, heading_label.c_str(), 0.0f, fb);
    const ImVec2 hdg_val_sz = bold_font->CalcTextSizeA(val_sz, FLT_MAX, 0.0f, compass_buf);
    const ImVec2 clk_lbl_sz = measure_utf8_text(bold_font, label_sz, clock_label.c_str(), 0.0f, fb);
    const ImVec2 clk_val_sz = bold_font->CalcTextSizeA(val_sz, FLT_MAX, 0.0f, clock_buf);
    const ImVec2 nc_lbl_sz  = measure_utf8_text(bold_font, label_sz, mode_pill_label.c_str(), 0.0f, fb);
    const ImVec2 fps_lbl_sz = bold_font->CalcTextSizeA(label_sz, FLT_MAX, 0.0f, "FPS");
    const ImVec2 fps_val_sz = bold_font->CalcTextSizeA(val_sz, FLT_MAX, 0.0f, fps_buf);

    const float star_r = std::clamp(5.4f * scale, 4.2f, 7.0f);
    const float star_step = star_r * 2.35f;
    const float stars_w = star_step * 5.0f + star_r * 2.0f;
    const float pill_h = snap_px(18.0f * scale);
    const float protag_pill_w = has_protag ? snap_px(protag_lbl_sz.x + 12.0f * scale) : 0.0f;
    const float nc_pill_w = snap_px(nc_lbl_sz.x + 12.0f * scale);
    const float nc_pill_h = pill_h;
    const float inner_gap = snap_px(5.0f * scale);

    const float seg0_w = has_protag ? (protag_pill_w + seg_gap * 2.0f) : 0.0f;
    const float seg1_w = xyz_lbl_sz.x + inner_gap + xyz_val_sz.x;
    const float seg_hdg_w = hdg_lbl_sz.x + inner_gap + hdg_val_sz.x;
    const float seg2_w = clk_lbl_sz.x + inner_gap + clk_val_sz.x;
    const float seg3_w = stars_w;
    const float seg4_w = nc_pill_w;
    const float seg5_w = fps_lbl_sz.x + inner_gap + fps_val_sz.x;

    // Reserve room for the fixed readings, then fit the (possibly very wide)
    // translated area name into what is left. Fit by rendered width and trim
    // whole UTF-8 code points so CJK text is never cut mid-character.
    if (has_zone) {
        const float fixed_w = pad_x * 2.0f + seg0_w + seg1_w + seg_hdg_w + seg2_w + seg3_w + seg4_w + seg5_w +
                              seg_gap * 10.0f + zone_lbl_sz.x + inner_gap + seg_gap * 2.0f;
        const float zone_max_w = (screen_w - margin_x * 2.0f) - fixed_w;
        if (zone_val_sz.x > zone_max_w) {
            const std::string ellipsis = "...";
            const float ellipsis_w = measure_utf8_text(body_font, val_sz, ellipsis.c_str(), 0.0f, fb).x;
            while (!zone_text.empty()) {
                zone_text.pop_back();
                while (!zone_text.empty() && (static_cast<unsigned char>(zone_text.back()) & 0xC0u) == 0x80u) {
                    zone_text.pop_back();
                }
                if (zone_text.empty()) break;
                if (measure_utf8_text(body_font, val_sz, zone_text.c_str(), 0.0f, fb).x + ellipsis_w <= zone_max_w) {
                    zone_text += ellipsis;
                    break;
                }
            }
            if (zone_text.empty()) {
                has_zone = false;
                zone_lbl_sz = ImVec2(0.0f, 0.0f);
                zone_val_sz = ImVec2(0.0f, 0.0f);
            } else {
                zone_val_sz = measure_utf8_text(body_font, val_sz, zone_text.c_str(), 0.0f, fb);
            }
        }
    }
    const float seg_zone_w = has_zone ? (zone_lbl_sz.x + inner_gap + zone_val_sz.x + seg_gap * 2.0f) : 0.0f;

    const float total_w = snap_px(
        pad_x * 2.0f + seg0_w + seg_zone_w + seg1_w + seg_hdg_w + seg2_w + seg3_w + seg4_w + seg5_w + seg_gap * 10.0f);

    float x1 = snap_px(screen_w - margin_x);
    float x0 = snap_px(std::max(8.0f, x1 - total_w));
    const float y0 = margin_y;
    const float y1 = y0 + bar_h;

    // Avoid overlapping the menu when the user docks the menu on the top-right.
    if (menu_open && (menu_x + menu_w > x0 - 12.0f) && (menu_y < y1 + 12.0f) &&
        (menu_x > total_w + 24.0f)) {
        x0 = margin_x;
        x1 = x0 + total_w;
    }

    draw_drop_shadow(dl, ImVec2(x0, y0), ImVec2(x1, y1), 3.0f);

    dl->AddRectFilledMultiColor(
        ImVec2(x0, y0), ImVec2(x1, y1),
        scale_alpha(IM_COL32(14, 21, 34, 226), panel_alpha),
        scale_alpha(IM_COL32(14, 21, 34, 226), panel_alpha),
        scale_alpha(IM_COL32(8, 12, 20, 240), panel_alpha),
        scale_alpha(IM_COL32(8, 12, 20, 240), panel_alpha));
    dl->AddRect(ImVec2(x0, y0), ImVec2(x1, y1), IM_COL32(255, 255, 255, 26), 0.0f, ImDrawFlags_None, 1.0f);

    // Top 2px theme accent hairline matching all 5 themes
    dl->AddRectFilled(ImVec2(x0, y0), ImVec2(x1, y0 + 2.0f), pal.accent);

    const float cy = y0 + bar_h * 0.5f + 0.5f;
    float cx = x0 + pad_x;

    auto draw_divider = [&]() {
        cx += seg_gap;
        dl->AddLine(
            ImVec2(snap_px(cx), y0 + 7.0f * scale),
            ImVec2(snap_px(cx), y1 - 6.0f * scale),
            IM_COL32(255, 255, 255, 26), 1.0f);
        cx += seg_gap;
    };

    // 0. Optional Protagonist Badge (Jason / Lucia)
    if (has_protag) {
        const float p_y0 = snap_px(cy - pill_h * 0.5f);
        const float p_y1 = p_y0 + pill_h;
        dl->AddRectFilled(ImVec2(snap_px(cx), p_y0), ImVec2(snap_px(cx + protag_pill_w), p_y1),
                          scale_alpha(pal.accent, 0.22f), 3.0f);
        dl->AddRect(ImVec2(snap_px(cx), p_y0), ImVec2(snap_px(cx + protag_pill_w), p_y1),
                    scale_alpha(pal.accent, 0.90f), 3.0f, ImDrawFlags_None, 1.0f);
        draw_utf8_text(dl, bold_font, label_sz,
                       ImVec2(snap_px(cx + (protag_pill_w - protag_lbl_sz.x) * 0.5f),
                              snap_px(p_y0 + (pill_h - protag_lbl_sz.y) * 0.5f)),
                       pal.accent, protag_text.c_str(), 0.0f, fb);
        cx += protag_pill_w;
        draw_divider();
    }

    // 0b. Optional Live Leonida Zone / Area Name
    if (has_zone) {
        draw_utf8_text(dl, bold_font, label_sz, ImVec2(snap_px(cx), snap_px(cy - zone_lbl_sz.y * 0.5f)),
                       IM_COL32(148, 163, 184, 205), area_label.c_str(), 0.0f, fb);
        cx += zone_lbl_sz.x + inner_gap;
        draw_utf8_text(dl, body_font, val_sz, ImVec2(snap_px(cx), snap_px(cy - zone_val_sz.y * 0.5f)),
                       IM_COL32(236, 242, 250, 248), zone_text.c_str(), 0.0f, fb);
        cx += zone_val_sz.x;
        draw_divider();
    }

    // 1. Live Coordinates (X, Y, Z)
    dl->AddText(bold_font, label_sz, ImVec2(snap_px(cx), snap_px(cy - xyz_lbl_sz.y * 0.5f)), pal.accent, "XYZ");
    cx += xyz_lbl_sz.x + inner_gap;
    dl->AddText(body_font, val_sz, ImVec2(snap_px(cx), snap_px(cy - xyz_val_sz.y * 0.5f)),
                IM_COL32(236, 242, 250, 248), coords_buf);
    cx += xyz_val_sz.x;

    draw_divider();

    // 1b. 8-Point Compass Cardinal + Heading Degrees
    draw_utf8_text(dl, bold_font, label_sz, ImVec2(snap_px(cx), snap_px(cy - hdg_lbl_sz.y * 0.5f)),
                   IM_COL32(148, 163, 184, 205), heading_label.c_str(), 0.0f, fb);
    cx += hdg_lbl_sz.x + inner_gap;
    dl->AddText(bold_font, val_sz, ImVec2(snap_px(cx), snap_px(cy - hdg_val_sz.y * 0.5f)),
                pal.accent, compass_buf);
    cx += hdg_val_sz.x;

    draw_divider();

    // 2. In-Game Clock
    draw_utf8_text(dl, bold_font, label_sz, ImVec2(snap_px(cx), snap_px(cy - clk_lbl_sz.y * 0.5f)),
                   IM_COL32(148, 163, 184, 205), clock_label.c_str(), 0.0f, fb);
    cx += clk_lbl_sz.x + inner_gap;
    dl->AddText(bold_font, val_sz, ImVec2(snap_px(cx), snap_px(cy - clk_val_sz.y * 0.5f)),
                IM_COL32(242, 246, 252, 250), clock_buf);
    cx += clk_val_sz.x;

    draw_divider();

    // 3. Wanted Stars (6 crisp vector stars matching 1.0.2.1 eWantedLevel 0..6)
    for (int i = 0; i < 6; ++i) {
        const float sx = cx + star_r + static_cast<float>(i) * star_step;
        const ImU32 scol = (i < wanted)
            ? IM_COL32(255, 206, 68, 255)
            : IM_COL32(148, 163, 184, 58);
        draw_filled_star(dl, sx, cy, star_r, scol);
    }
    cx += stars_w;

    draw_divider();

    // 4. Freecam / Noclip Indicator Pill
    const float nc_y0 = snap_px(cy - nc_pill_h * 0.5f);
    const float nc_y1 = nc_y0 + nc_pill_h;
    const bool mode_active = hud.freecam_active || hud.noclip_active;
    const ImU32 mode_accent = hud.freecam_active ? pal.accent : pal.toggle_on;
    const ImU32 nc_fill = mode_active ? scale_alpha(mode_accent, 0.22f) : IM_COL32(255, 255, 255, 10);
    const ImU32 nc_border = mode_active ? scale_alpha(mode_accent, 0.90f) : IM_COL32(148, 163, 184, 65);
    const ImU32 nc_txt = mode_active ? mode_accent : IM_COL32(138, 152, 174, 175);
    dl->AddRectFilled(ImVec2(snap_px(cx), nc_y0), ImVec2(snap_px(cx + nc_pill_w), nc_y1), nc_fill, 3.0f);
    dl->AddRect(ImVec2(snap_px(cx), nc_y0), ImVec2(snap_px(cx + nc_pill_w), nc_y1), nc_border, 3.0f, ImDrawFlags_None, 1.0f);
    draw_utf8_text(dl, bold_font, label_sz,
                   ImVec2(snap_px(cx + (nc_pill_w - nc_lbl_sz.x) * 0.5f),
                          snap_px(nc_y0 + (nc_pill_h - nc_lbl_sz.y) * 0.5f)),
                   nc_txt, mode_pill_label.c_str(), 0.0f, fb);
    cx += nc_pill_w;

    draw_divider();

    // 5. FPS Readout
    dl->AddText(bold_font, label_sz, ImVec2(snap_px(cx), snap_px(cy - fps_lbl_sz.y * 0.5f)),
                IM_COL32(148, 163, 184, 205), "FPS");
    cx += fps_lbl_sz.x + inner_gap;
    const ImU32 fps_col = (fps_int <= 0 || fps_int >= 45)
        ? IM_COL32(242, 246, 252, 252)
        : (fps_int >= 25 ? IM_COL32(255, 202, 74, 255) : IM_COL32(255, 96, 96, 255));
    dl->AddText(bold_font, val_sz, ImVec2(snap_px(cx), snap_px(cy - fps_val_sz.y * 0.5f)), fps_col, fps_buf);
}

void draw_perf_hud(ImDrawList* dl, float screen_w, float screen_h,
                   ImFont* bold_font, const HudState& hud, float fps_value,
                   bool menu_open, float menu_x, float menu_y, float menu_w,
                   bool telemetry_shown,
                   const ThemePalette& pal,
                   float ui_scale = 1.0f,
                   float bg_opacity = kMenuOpacityDefault,
                   const FallbackGlyphProvider* fb = nullptr) {
    const float panel_alpha = sanitize_menu_opacity(bg_opacity);
    const float base_scale = std::clamp(screen_h / 1080.0f, 0.72f, 1.35f);
    const float scale = std::clamp(base_scale * sanitize_ui_scale(ui_scale), 0.65f, 1.90f);
    const float label_sz = std::clamp(11.0f * scale, 9.5f, 20.0f);
    const float val_sz = std::clamp(14.0f * scale, 11.5f, 25.0f);
    const float pad_x = snap_px(11.0f * scale);
    const float inner_gap = snap_px(5.0f * scale);
    const float seg_gap = snap_px(10.0f * scale);
    const float bar_h = snap_px(28.0f * scale);
    const float margin_x = snap_px(24.0f * scale);
    const float margin_y = snap_px(telemetry_shown ? (58.0f * scale) : (20.0f * scale));

    const float safe_fps = std::isfinite(fps_value) ? std::clamp(fps_value, 0.0f, 999.0f) : 0.0f;
    const int fps_int = static_cast<int>(std::round(safe_fps));
    const float tick_ms = (std::isfinite(hud.tick_avg_ms) && hud.tick_avg_ms > 0.0f)
        ? std::clamp(hud.tick_avg_ms, 0.0f, 999.99f)
        : (std::isfinite(hud.tick_last_ms) ? std::clamp(hud.tick_last_ms, 0.0f, 999.99f) : 0.0f);
    const float max_ms = std::isfinite(hud.tick_max_ms) ? std::clamp(hud.tick_max_ms, 0.0f, 999.99f) : 0.0f;

    char fps_buf[16]{};
    std::snprintf(fps_buf, sizeof(fps_buf), "%d", fps_int);
    char tick_buf[32]{};
    std::snprintf(tick_buf, sizeof(tick_buf), "%.2fms", static_cast<double>(tick_ms));
    char peak_buf[32]{};
    std::snprintf(peak_buf, sizeof(peak_buf), "%.2fms", static_cast<double>(max_ms));

    const auto tick_label = global_menu_i18n().translate("TICK");
    const auto peak_label = global_menu_i18n().translate("PEAK");
    const ImVec2 fps_lbl_sz  = bold_font->CalcTextSizeA(label_sz, FLT_MAX, 0.0f, "FPS");
    const ImVec2 fps_val_sz  = bold_font->CalcTextSizeA(val_sz, FLT_MAX, 0.0f, fps_buf);
    const ImVec2 tick_lbl_sz = measure_utf8_text(bold_font, label_sz, tick_label.c_str(), 0.0f, fb);
    const ImVec2 tick_val_sz = bold_font->CalcTextSizeA(val_sz, FLT_MAX, 0.0f, tick_buf);
    const ImVec2 peak_lbl_sz = measure_utf8_text(bold_font, label_sz, peak_label.c_str(), 0.0f, fb);
    const ImVec2 peak_val_sz = bold_font->CalcTextSizeA(val_sz, FLT_MAX, 0.0f, peak_buf);

    const float seg1_w = fps_lbl_sz.x + inner_gap + fps_val_sz.x;
    const float seg2_w = tick_lbl_sz.x + inner_gap + tick_val_sz.x;
    const float seg3_w = peak_lbl_sz.x + inner_gap + peak_val_sz.x;
    const float total_w = snap_px(pad_x * 2.0f + seg1_w + seg2_w + seg3_w + seg_gap * 4.0f);

    float x1 = snap_px(screen_w - margin_x);
    float x0 = snap_px(std::max(8.0f, x1 - total_w));
    const float y0 = margin_y;
    const float y1 = y0 + bar_h;

    if (menu_open && (menu_x + menu_w > x0 - 12.0f) && (menu_y < y1 + 12.0f) &&
        (menu_x > total_w + 24.0f)) {
        x0 = margin_x;
        x1 = x0 + total_w;
    }

    draw_drop_shadow(dl, ImVec2(x0, y0), ImVec2(x1, y1), 2.5f);
    dl->AddRectFilledMultiColor(
        ImVec2(x0, y0), ImVec2(x1, y1),
        scale_alpha(IM_COL32(14, 21, 34, 226), panel_alpha),
        scale_alpha(IM_COL32(14, 21, 34, 226), panel_alpha),
        scale_alpha(IM_COL32(8, 12, 20, 240), panel_alpha),
        scale_alpha(IM_COL32(8, 12, 20, 240), panel_alpha));
    dl->AddRect(ImVec2(x0, y0), ImVec2(x1, y1), IM_COL32(255, 255, 255, 26), 0.0f, ImDrawFlags_None, 1.0f);
    dl->AddRectFilled(ImVec2(x0, y0), ImVec2(x1, y0 + 2.0f), pal.accent);

    const float cy = y0 + bar_h * 0.5f + 0.5f;
    float cx = x0 + pad_x;

    auto draw_div = [&]() {
        cx += seg_gap;
        dl->AddLine(
            ImVec2(snap_px(cx), y0 + 6.0f * scale),
            ImVec2(snap_px(cx), y1 - 5.0f * scale),
            IM_COL32(255, 255, 255, 26), 1.0f);
        cx += seg_gap;
    };

    const ImU32 fps_col = (fps_int <= 0 || fps_int >= 45)
        ? IM_COL32(242, 246, 252, 252)
        : (fps_int >= 25 ? IM_COL32(255, 202, 74, 255) : IM_COL32(255, 96, 96, 255));
    const ImU32 tick_col = (tick_ms < 2.0f)
        ? IM_COL32(106, 232, 152, 252)
        : (tick_ms < 5.0f ? IM_COL32(255, 202, 74, 255) : IM_COL32(255, 96, 96, 255));

    dl->AddText(bold_font, label_sz, ImVec2(snap_px(cx), snap_px(cy - fps_lbl_sz.y * 0.5f)),
                IM_COL32(148, 163, 184, 205), "FPS");
    cx += fps_lbl_sz.x + inner_gap;
    dl->AddText(bold_font, val_sz, ImVec2(snap_px(cx), snap_px(cy - fps_val_sz.y * 0.5f)), fps_col, fps_buf);
    cx += fps_val_sz.x;

    draw_div();

    draw_utf8_text(dl, bold_font, label_sz, ImVec2(snap_px(cx), snap_px(cy - tick_lbl_sz.y * 0.5f)),
                   IM_COL32(148, 163, 184, 205), tick_label.c_str(), 0.0f, fb);
    cx += tick_lbl_sz.x + inner_gap;
    dl->AddText(bold_font, val_sz, ImVec2(snap_px(cx), snap_px(cy - tick_val_sz.y * 0.5f)), tick_col, tick_buf);
    cx += tick_val_sz.x;

    draw_div();

    draw_utf8_text(dl, bold_font, label_sz, ImVec2(snap_px(cx), snap_px(cy - peak_lbl_sz.y * 0.5f)),
                   IM_COL32(148, 163, 184, 205), peak_label.c_str(), 0.0f, fb);
    cx += peak_lbl_sz.x + inner_gap;
    dl->AddText(bold_font, val_sz, ImVec2(snap_px(cx), snap_px(cy - peak_val_sz.y * 0.5f)),
                IM_COL32(226, 232, 240, 240), peak_buf);
}

void draw_toast(ImDrawList* dl, float screen_w, float screen_h,
                ImFont* body_font, const std::string& text,
                double remaining_sec, const ThemePalette& pal,
                float ui_scale = 1.0f,
                const FallbackGlyphProvider* fb = nullptr,
                bool top = false,
                bool telemetry_shown = false,
                bool perf_hud_shown = false) {
    if (text.empty() || remaining_sec <= 0.0) {
        return;
    }

    const float s = sanitize_ui_scale(ui_scale);
    const float alpha = static_cast<float>(std::clamp(remaining_sec / 0.45, 0.0, 1.0));
    const float font_size = std::clamp(0.021f * screen_h * s, 12.0f, 30.0f);
    const float max_text_w = std::clamp(screen_w * 0.42f * s, 220.0f, std::max(220.0f, screen_w - 64.0f));
    std::string toast_scratch;
    const char* display_text = resolve_display_text(text, body_font, toast_scratch);
    const ImVec2 sz = measure_utf8_text(body_font, font_size, display_text, max_text_w, fb);

    const float pad_x = snap_px(18.0f * s);
    const float pad_y = snap_px(9.0f * s);
    const float pill_w = snap_px(sz.x + pad_x * 2.0f + 4.0f);
    const float pill_h = snap_px(sz.y + pad_y * 2.0f);

    const float x0 = snap_px((screen_w - pill_w) * 0.5f);
    const float margin = std::clamp(0.055f * screen_h, 32.0f, 64.0f);
    float top_y = margin;
    if (top && (telemetry_shown || perf_hud_shown)) {
        const float base_scale = std::clamp(screen_h / 1080.0f, 0.72f, 1.35f);
        const float hud_scale = std::clamp(base_scale * s, 0.65f, 1.90f);
        const float hud_clearance = (telemetry_shown && perf_hud_shown)
            ? snap_px(92.0f * hud_scale)
            : (telemetry_shown ? snap_px(58.0f * hud_scale) : snap_px(54.0f * hud_scale));
        top_y = std::max(margin, hud_clearance);
    }
    const float y0 = snap_px(top ? top_y : screen_h - margin - pill_h);
    const float y1 = y0 + pill_h;
    const float x1 = x0 + pill_w;

    dl->AddRectFilled(
        ImVec2(x0 - 2.0f, y0 + 2.0f),
        ImVec2(x1 + 2.0f, y1 + 4.0f),
        scale_alpha(IM_COL32(0, 0, 0, 75), alpha),
        3.0f);
    dl->AddRectFilled(
        ImVec2(x0, y0), ImVec2(x1, y1),
        scale_alpha(IM_COL32(10, 15, 25, 236), alpha),
        2.0f);
    dl->AddRect(
        ImVec2(x0, y0), ImVec2(x1, y1),
        scale_alpha(IM_COL32(255, 255, 255, 28), alpha),
        2.0f, ImDrawFlags_None, 1.0f);

    // Crisp left theme accent strip
    dl->AddRectFilled(
        ImVec2(x0, y0), ImVec2(x0 + 3.0f, y1),
        scale_alpha(pal.accent, alpha));

    const float tx = snap_px(x0 + pad_x + 3.0f);
    const float ty = snap_px(y0 + pad_y);
    draw_utf8_text(dl, body_font, font_size, ImVec2(tx, ty),
                   scale_alpha(IM_COL32(242, 246, 252, 255), alpha),
                   display_text, max_text_w, fb);
}

float tracked_text_width(ImFont* font, float size, const char* text, float tracking) noexcept {
    if (font == nullptr || text == nullptr || !(size > 0.0f)) {
        return 0.0f;
    }
    float width = 0.0f;
    int count = 0;
    for (const char* p = text; *p != '\0'; ++p) {
        const char buf[2] = {*p, '\0'};
        width += font->CalcTextSizeA(size, FLT_MAX, 0.0f, buf).x;
        ++count;
    }
    if (count > 1) {
        width += tracking * static_cast<float>(count - 1);
    }
    return width;
}

void draw_tracked_text(ImDrawList* dl, ImFont* font, float size, float x, float y, ImU32 col,
                       const char* text, float tracking) noexcept {
    if (dl == nullptr || font == nullptr || text == nullptr || !(size > 0.0f)) {
        return;
    }
    float cursor = x;
    for (const char* p = text; *p != '\0'; ++p) {
        const char buf[2] = {*p, '\0'};
        dl->AddText(font, size, ImVec2(cursor, y), col, buf);
        cursor += font->CalcTextSizeA(size, FLT_MAX, 0.0f, buf).x + tracking;
    }
}

void fill_banner_quad(ImDrawList* dl, const banner::Quad& q, ImU32 col) {
    const ImVec2 p[4] = {
        ImVec2(q.p[0].x, q.p[0].y),
        ImVec2(q.p[1].x, q.p[1].y),
        ImVec2(q.p[2].x, q.p[2].y),
        ImVec2(q.p[3].x, q.p[3].y),
    };
    dl->AddConvexPolyFilled(p, 4, col);
}

// Editorial header: deep theme dusk gradient, subtle horizon bloom,
// diagonal brushed-glass sheen, crisp recessed architectural frame + precision
// corner accents, centered VISE wordmark with flanked MOD MENU subhead, snug
// machined version tag, and luminous theme accent bottom rule.
void draw_vise_banner(ImDrawList* dl, float x, float y, float w, float h,
                      const banner::BannerColors& tone, float bg_opacity,
                      ImFont* title_font, ImFont* bold_font,
                      float text_scale, float ui_scale) {
    if (dl == nullptr || !(w > 1.0f) || !(h > 1.0f)) {
        return;
    }
    const banner::BannerGeometry g = banner::build_banner_geometry(x, y, w, h);
    const float op = std::clamp(std::isfinite(bg_opacity) ? bg_opacity : 1.0f, 0.0f, 1.0f);
    const float punch = op > 0.85f ? op : 0.85f;
    const auto col = [](banner::Rgba c, float factor) noexcept {
        return scale_alpha(imu(c), factor);
    };

    const ImVec2 origin(g.x, g.y);
    const ImVec2 span(g.x + g.w, g.y + g.h);

    // 1. Rich three-band atmospheric backdrop derived from the active theme.
    float y_a = g.y + g.h * 0.44f;
    float y_b = g.y + g.h * 0.78f;
    if (y_a < g.y + 1.0f) {
        y_a = g.y + 1.0f;
    }
    if (y_b < y_a + 1.0f) {
        y_b = y_a + 1.0f;
    }
    if (y_b > g.y + g.h - 1.0f) {
        y_b = g.y + g.h - 1.0f;
    }
    dl->AddRectFilledMultiColor(origin, ImVec2(span.x, y_a),
                                col(tone.sky_l, op), col(tone.sky_r, op),
                                col(tone.mid_r, op), col(tone.mid_l, op));
    dl->AddRectFilledMultiColor(ImVec2(g.x, y_a), ImVec2(span.x, y_b),
                                col(tone.mid_l, op), col(tone.mid_r, op),
                                col(tone.low_r, op), col(tone.low_l, op));
    dl->AddRectFilledMultiColor(ImVec2(g.x, y_b), span,
                                col(tone.low_l, op), col(tone.low_r, op),
                                col(tone.horizon_r, op), col(tone.horizon_l, op));

    // 2. Clipped lighting layers: diagonal brushed-glass facets, central horizon
    // backlight bloom, subtle upper specular glass sheen, and gentle edge depth.
    dl->PushClipRect(origin, span, true);
    const ImU32 wash_soft = scale_alpha(imu(banner::with_alpha(tone.beam_soft, 14)), op);
    const ImU32 wash_main = scale_alpha(imu(banner::with_alpha(tone.beam, 20)), op);
    for (int i = 0; i < banner::kBannerBeamCount; ++i) {
        fill_banner_quad(dl, g.beams[i], (i & 1) == 0 ? wash_soft : wash_main);
    }

    // Soft centered horizon backlight rising behind the wordmark (gives life & depth).
    const float cx = g.x + g.w * 0.5f;
    const float bloom_top = g.y + g.h * 0.24f;
    const ImU32 bloom_mid = scale_alpha(imu(banner::with_alpha(tone.neon, 36)), op);
    const ImU32 bloom_zero = scale_alpha(imu(banner::with_alpha(tone.neon, 0)), op);
    dl->AddRectFilledMultiColor(ImVec2(g.x, bloom_top), ImVec2(cx, span.y),
                                bloom_zero, bloom_zero, bloom_mid, bloom_zero);
    dl->AddRectFilledMultiColor(ImVec2(cx, bloom_top), span,
                                bloom_zero, bloom_zero, bloom_zero, bloom_mid);

    // Subtle top glass sheen fading into the upper third.
    dl->AddRectFilledMultiColor(
        origin, ImVec2(span.x, g.y + g.h * 0.34f),
        scale_alpha(IM_COL32(255, 255, 255, 24), op),
        scale_alpha(IM_COL32(255, 255, 255, 12), op),
        IM_COL32(255, 255, 255, 0),
        IM_COL32(255, 255, 255, 0));

    // Gentle side vignette so the center glows and edges feel framed.
    const float vig_w = g.w * 0.18f;
    const ImU32 vig_edge = scale_alpha(IM_COL32(3, 5, 12, 72), op);
    const ImU32 vig_clear = IM_COL32(3, 5, 12, 0);
    dl->AddRectFilledMultiColor(origin, ImVec2(g.x + vig_w, span.y),
                                vig_edge, vig_clear, vig_clear, vig_edge);
    dl->AddRectFilledMultiColor(ImVec2(span.x - vig_w, g.y), span,
                                vig_clear, vig_edge, vig_edge, vig_clear);

    // Soft bottom velvet scrim for clean typography contrast.
    dl->AddRectFilledMultiColor(
        ImVec2(g.x, g.y + g.h * 0.60f), span,
        IM_COL32(0, 0, 0, 0), IM_COL32(0, 0, 0, 0),
        scale_alpha(IM_COL32(4, 6, 12, 84), op),
        scale_alpha(IM_COL32(4, 6, 12, 96), op));
    dl->PopClipRect();

    // 3. Outer framing outline, recessed inner architectural border, precision
    // corner ticks, and luminous bottom theme accent rule.
    const float accent_h = std::clamp(g.h * 0.024f, 1.5f, 2.5f);
    const float glow_h = std::clamp(g.h * 0.075f, 4.0f, 8.0f);
    dl->AddRectFilledMultiColor(
        ImVec2(g.x, span.y - accent_h - glow_h), ImVec2(span.x, span.y - accent_h),
        scale_alpha(imu(banner::with_alpha(tone.neon, 0)), op),
        scale_alpha(imu(banner::with_alpha(tone.neon, 0)), op),
        scale_alpha(imu(banner::with_alpha(tone.neon, 48)), op),
        scale_alpha(imu(banner::with_alpha(tone.neon, 48)), op));

    // Crisp outer outline tying the banner to the menu frame.
    dl->AddRect(ImVec2(g.x + 0.5f, g.y + 0.5f), ImVec2(span.x - 0.5f, span.y - 0.5f),
                scale_alpha(imu(banner::with_alpha(tone.neon, 78)), punch), 0.0f, ImDrawFlags_None, 1.0f);
    // Razor-thin top specular highlight.
    dl->AddRectFilled(ImVec2(g.x + 1.0f, g.y + 1.0f), ImVec2(span.x - 1.0f, g.y + 2.0f),
                      scale_alpha(IM_COL32(255, 255, 255, 48), punch));

    // Recessed inner architectural frame with delicate corner accent ticks.
    const float inset_x = snap_px(std::clamp(g.w * 0.026f, 6.0f, 10.0f));
    const float inset_y = snap_px(std::clamp(g.h * 0.075f, 5.0f, 8.0f));
    const float fx0 = g.x + inset_x;
    const float fy0 = g.y + inset_y;
    const float fx1 = span.x - inset_x;
    const float fy1 = span.y - accent_h - inset_y;
    if (fx1 - fx0 > 24.0f && fy1 - fy0 > 18.0f) {
        dl->AddRect(ImVec2(fx0 + 0.5f, fy0 + 0.5f), ImVec2(fx1 - 0.5f, fy1 - 0.5f),
                    scale_alpha(IM_COL32(255, 255, 255, 34), punch), 0.0f, ImDrawFlags_None, 1.0f);

        // Precision 1.5px corner accent L-ticks on the inner frame (crisp, restrained).
        const float tick_len = snap_px(std::clamp(g.h * 0.11f, 7.0f, 11.0f));
        const float tick_w = 1.5f;
        const ImU32 tick_col = scale_alpha(imu(banner::with_alpha(tone.neon, 195)), punch);
        // Top-left
        dl->AddRectFilled(ImVec2(fx0, fy0), ImVec2(fx0 + tick_len, fy0 + tick_w), tick_col);
        dl->AddRectFilled(ImVec2(fx0, fy0), ImVec2(fx0 + tick_w, fy0 + tick_len), tick_col);
        // Bottom-left
        dl->AddRectFilled(ImVec2(fx0, fy1 - tick_w), ImVec2(fx0 + tick_len, fy1), tick_col);
        dl->AddRectFilled(ImVec2(fx0, fy1 - tick_len), ImVec2(fx0 + tick_w, fy1), tick_col);
        // Bottom-right
        dl->AddRectFilled(ImVec2(fx1 - tick_len, fy1 - tick_w), ImVec2(fx1, fy1), tick_col);
        dl->AddRectFilled(ImVec2(fx1 - tick_w, fy1 - tick_len), ImVec2(fx1, fy1), tick_col);
        // Top-right corner tick sits outside/below the version tag only if clear; keep top-right clean for badge.
    }

    // Crisp bottom theme accent rule.
    dl->AddRectFilled(ImVec2(g.x, span.y - accent_h), span, col(tone.neon, punch));

    // 4. Typography: bold display "VISE" + tapered accent divider + flanked "MOD MENU".
    float font_mul = 1.0f;
    if (std::isfinite(text_scale) && std::isfinite(ui_scale) && ui_scale > 0.01f) {
        font_mul = text_scale / ui_scale;
    }
    font_mul = std::clamp(std::isfinite(font_mul) ? font_mul : 1.0f, 0.50f, 1.85f);

    if (title_font != nullptr) {
        float vise_px = g.h * 0.58f * font_mul;
        float vise_track = vise_px * 0.08f;
        const float max_title_w = g.w * 0.78f;
        for (int step = 0; step < 6; ++step) {
            const float vw = tracked_text_width(title_font, vise_px, "VISE", vise_track);
            const float vh = title_font->CalcTextSizeA(vise_px, FLT_MAX, 0.0f, "VISE").y;
            if (vw <= max_title_w && vh <= g.h * 0.64f) {
                break;
            }
            vise_px *= 0.90f;
            vise_track = vise_px * 0.08f;
            if (vise_px < 14.0f) {
                break;
            }
        }
        const float vise_w = tracked_text_width(title_font, vise_px, "VISE", vise_track);
        const float vise_h = title_font->CalcTextSizeA(vise_px, FLT_MAX, 0.0f, "VISE").y;

        ImFont* sub_font = bold_font != nullptr ? bold_font : title_font;
        const char* sub_label = "MOD MENU";
        const float sub_px = std::clamp(g.h * 0.165f * font_mul, 11.5f, 18.0f);
        const float sub_track = sub_px * 0.34f;
        const float sub_w = tracked_text_width(sub_font, sub_px, sub_label, sub_track);
        const float sub_h = sub_font->CalcTextSizeA(sub_px, FLT_MAX, 0.0f, sub_label).y;

        const float rule_gap_top = std::max(1.5f, g.h * 0.022f);
        const float rule_gap_bot = std::max(2.5f, g.h * 0.036f);
        const float stack_h = vise_h + rule_gap_top + 1.0f + rule_gap_bot + sub_h;
        const float top_y = snap_px(g.y + (g.h - accent_h - stack_h) * 0.5f - g.h * 0.015f);
        const float title_x = snap_px(g.x + (g.w - vise_w) * 0.5f);

        // Soft theme-tinted halo + crisp drop shadow + bright crisp white wordmark.
        const ImU32 drop = scale_alpha(IM_COL32(0, 0, 0, 195), punch);
        draw_tracked_text(dl, title_font, vise_px, title_x + 2.0f, top_y + 2.5f, drop, "VISE", vise_track);
        draw_tracked_text(dl, title_font, vise_px, title_x, top_y,
                          scale_alpha(IM_COL32(255, 255, 255, 255), punch), "VISE", vise_track);

        // Fine tapered hairline centered beneath VISE with a crisp theme-colored center core.
        const float rule_y = snap_px(top_y + vise_h + rule_gap_top);
        const float rule_half = std::max(vise_w * 0.68f, g.w * 0.30f);
        const float core_half = std::min(rule_half * 0.28f, 26.0f);
        const ImU32 rule_mid = scale_alpha(IM_COL32(255, 255, 255, 145), punch);
        const ImU32 rule_end = IM_COL32(255, 255, 255, 0);
        dl->AddRectFilledMultiColor(ImVec2(cx - rule_half, rule_y), ImVec2(cx, rule_y + 1.0f),
                                    rule_end, rule_mid, rule_mid, rule_end);
        dl->AddRectFilledMultiColor(ImVec2(cx, rule_y), ImVec2(cx + rule_half, rule_y + 1.0f),
                                    rule_mid, rule_end, rule_end, rule_mid);
        dl->AddRectFilled(ImVec2(cx - core_half, rule_y), ImVec2(cx + core_half, rule_y + 1.0f),
                          scale_alpha(imu(banner::with_alpha(tone.neon, 220)), punch));

        // Bold uppercase subtitle flanked by thin architectural wing hairlines.
        const float sub_x = snap_px(g.x + (g.w - sub_w) * 0.5f);
        const float sub_y = snap_px(rule_y + 1.0f + rule_gap_bot);
        const float sub_cy = snap_px(sub_y + sub_h * 0.5f);
        const float wing_gap = 8.0f;
        const float wing_len = std::min(std::max((sub_x - (fx0 + 10.0f) - wing_gap), 0.0f), g.w * 0.13f);
        if (wing_len >= 8.0f) {
            const ImU32 wing_near = scale_alpha(imu(banner::with_alpha(tone.neon, 165)), punch);
            const ImU32 wing_far = scale_alpha(imu(banner::with_alpha(tone.neon, 0)), punch);
            dl->AddRectFilledMultiColor(
                ImVec2(sub_x - wing_gap - wing_len, sub_cy),
                ImVec2(sub_x - wing_gap, sub_cy + 1.0f),
                wing_far, wing_near, wing_near, wing_far);
            dl->AddRectFilledMultiColor(
                ImVec2(sub_x + sub_w + wing_gap, sub_cy),
                ImVec2(sub_x + sub_w + wing_gap + wing_len, sub_cy + 1.0f),
                wing_near, wing_far, wing_far, wing_near);
        }
        draw_tracked_text(dl, sub_font, sub_px, sub_x + 1.0f, sub_y + 1.5f,
                          scale_alpha(IM_COL32(0, 0, 0, 155), punch), sub_label, sub_track);
        draw_tracked_text(dl, sub_font, sub_px, sub_x, sub_y,
                          scale_alpha(IM_COL32(242, 246, 252, 232), punch), sub_label, sub_track);
    }

    // 5. Snug machined version badge in top-right (aligned to inner frame).
    ImFont* badge_font = bold_font != nullptr ? bold_font : title_font;
    float bx0 = g.badge.x0;
    float by0 = g.badge.y0;
    float bx1 = g.badge.x1;
    float by1 = g.badge.y1;
    const char* badge = kViseVersionText.badge;
    float bfs = std::clamp((by1 - by0) * 0.62f, 10.0f, 14.0f);
    ImVec2 bsz{};
    if (badge_font != nullptr) {
        const float inner = (bx1 - bx0) - 8.0f;
        bsz = badge_font->CalcTextSizeA(bfs, FLT_MAX, 0.0f, badge);
        if (inner > 4.0f && bsz.x > inner) {
            bfs *= inner / bsz.x;
            bsz = badge_font->CalcTextSizeA(bfs, FLT_MAX, 0.0f, badge);
        }
        // Fit tightly around the version text inside g.badge's right edge.
        const float snug_w = std::clamp(bsz.x + 12.0f, 24.0f, bx1 - bx0);
        bx0 = snap_px(bx1 - snug_w);
    }
    dl->AddRectFilled(ImVec2(bx0, by0), ImVec2(bx1, by1),
                      scale_alpha(imu(banner::with_alpha(tone.badge_fill, 155)), op), 2.0f);
    dl->AddRect(ImVec2(bx0 + 0.5f, by0 + 0.5f), ImVec2(bx1 - 0.5f, by1 - 0.5f),
                scale_alpha(imu(banner::with_alpha(tone.neon, 115)), punch), 2.0f, ImDrawFlags_None, 1.0f);
    if (badge_font != nullptr) {
        const float tx = snap_px(bx0 + ((bx1 - bx0) - bsz.x) * 0.5f);
        const float ty = snap_px(by0 + ((by1 - by0) - bsz.y) * 0.5f);
        dl->AddText(badge_font, bfs, ImVec2(tx, ty),
                    scale_alpha(IM_COL32(240, 245, 252, 215), punch), badge);
    }
}

} // namespace

MenuLayout compute_menu_layout(const MenuSettings& settings, float screen_w, float screen_h,
                               bool show_filter) noexcept {
    constexpr float kReferenceHeight = 1080.0f;
    const float ref_h = std::min(screen_h, kReferenceHeight);
    const float ui_scale = sanitize_ui_scale(settings.ui_scale);
    const float s = ui_scale * std::max(1.0f, screen_h / kReferenceHeight);

    const float safe_width = std::isfinite(settings.width) ? settings.width : 0.225f;
    const float safe_pos_x = std::isfinite(settings.pos_x) ? settings.pos_x : 0.024f;
    const float safe_pos_y = std::isfinite(settings.pos_y) ? settings.pos_y : 0.036f;

    MenuLayout l{};
    l.scale = s;
    l.text_scale = s * sanitize_font_scale(settings.font_scale);
    l.menu_w = snap_px(std::clamp(safe_width * screen_w * ui_scale,
                                  280.0f * s,
                                  std::max(280.0f * s, std::min(480.0f * s, screen_w - 16.0f))));
    l.menu_x = snap_px(std::clamp(safe_pos_x * screen_w, 8.0f,
                                  std::max(8.0f, screen_w - l.menu_w - 8.0f)));
    l.menu_y = snap_px(std::clamp(safe_pos_y * screen_h, 8.0f,
                                  std::max(8.0f, screen_h - 220.0f)));
    l.pad_x = snap_px(12.0f * s);
    l.header_h = snap_px(std::clamp(0.112f * ref_h, 86.0f, 126.0f) * s);
    l.sub_h = snap_px(std::clamp(0.034f * ref_h, 26.0f, 38.0f) * s);
    l.filter_h = show_filter ? snap_px(std::clamp(0.030f * ref_h, 24.0f, 34.0f) * s) : 0.0f;
    l.row_h = snap_px(std::clamp(0.035f * ref_h, 27.0f, 40.0f) * s);
    l.footer_h = snap_px(std::clamp(0.030f * ref_h, 22.0f, 34.0f) * s);
    l.body_ref = std::clamp(0.0225f * ref_h, 15.0f, 19.0f);
    l.body_size = l.body_ref * l.text_scale;
    return l;
}

float menu_font_density(const MenuSettings& settings, float screen_w, float screen_h,
                        bool full_cjk) noexcept {
    const float density = compute_menu_layout(settings, screen_w, screen_h, false).body_size / kMenuFontPx;
    const float max_density = full_cjk ? kMaxCjkFontDensity : kMaxMenuFontDensity;
    return std::isfinite(density) ? std::clamp(density, 1.0f, max_density) : 1.0f;
}

MenuUi::MenuUi() = default;

void MenuUi::set_feedback_callback(std::function<void(MenuSoundEvent)> cb) {
    std::lock_guard<std::mutex> lock(g_feedback_mutex);
    feedback_cb_ = std::move(cb);
}

void MenuUi::emit_feedback(MenuSoundEvent ev) noexcept {
    if (!settings_.sound_haptics) {
        return;
    }
    std::function<void(MenuSoundEvent)> cb;
    {
        std::lock_guard<std::mutex> lock(g_feedback_mutex);
        cb = feedback_cb_;
    }
    if (!cb) {
        return;
    }
    try {
        cb(ev);
    } catch (...) {
    }
}

void MenuUi::set_open(bool open) noexcept {
    if (open_ == open) {
        return;
    }
    open_ = open;
    ++hover_page_revision_;
    if (open_) {
        smooth_sel_y_ = -1.0f;
        smooth_scroll_frac_ = -1.0f;
        page_dirty_.store(true, std::memory_order_release);
        page_refresh_accum_sec_ = 0.0f;
        emit_feedback(MenuSoundEvent::Open);
    } else {
        filter_active_ = false;
        filter_text_.clear();
        cancel_text_input();
        try {
            rebuild_filtered_indices();
        } catch (...) {
        }
        emit_feedback(MenuSoundEvent::Close);
    }
}

const char* MenuUi::script_status_banner(ScriptTickStatus status) const noexcept {
    const char* key = nullptr;
    if (open_ && status == ScriptTickStatus::Waiting) {
        key = "Waiting for game script thread (actions inactive)";
    } else if (open_ && status == ScriptTickStatus::Stalled) {
        key = "Game script thread paused (actions pending)";
    }
    if (!key) {
        return nullptr;
    }
    try {
        status_banner_cache_ = global_menu_i18n().translate(key);
        return status_banner_cache_.c_str();
    } catch (...) {
        return key;
    }
}

void MenuUi::push_toast(std::string message, double duration_sec) {
    {
        std::lock_guard<std::mutex> lock(g_toast_mutex);
        if (message.empty()) {
            toast_text_.clear();
            toast_remaining_sec_ = 0.0;
            return;
        }
        toast_text_ = global_menu_i18n().translate(message);
        toast_remaining_sec_ = std::max(0.25, duration_sec);
    }
    // Async script completions (e.g. live wardrobe/ped catalog scans) notify via toast;
    // mark the active page dirty so large cached pages refresh on the very next frame.
    page_dirty_.store(true, std::memory_order_release);
}

bool MenuUi::has_visible_content(const HudState& hud) const noexcept {
    if (open_ || settings_.show_telemetry_hud || settings_.show_perf_hud ||
        hud.save_warning != SaveWarning::none || (hud.show_speedometer && hud.in_vehicle) ||
        !hud.animal_hint.empty()) {
        return true;
    }
    std::lock_guard<std::mutex> lock(g_toast_mutex);
    return toast_remaining_sec_ > 0.0 && !toast_text_.empty();
}

MenuPanelBounds MenuUi::menu_panel_bounds(float screen_w, float screen_h) const noexcept {
    if (!std::isfinite(screen_w) || !std::isfinite(screen_h) || screen_w <= 16.0f || screen_h <= 16.0f) {
        return {};
    }

    if (open_ && last_menu_bounds_.width > 0.0f && last_menu_bounds_.height > 0.0f &&
        std::fabs(last_bounds_screen_w_ - screen_w) < 1.0f &&
        std::fabs(last_bounds_screen_h_ - screen_h) < 1.0f) {
        return last_menu_bounds_;
    }

    const bool show_filter = text_input_active_ || is_page_searchable() || filter_active_ || !filter_text_.empty();
    const MenuLayout layout = compute_menu_layout(settings_, screen_w, screen_h, show_filter);
    const float ui_scale = layout.scale;
    const float menu_w = layout.menu_w;
    const float menu_x = layout.menu_x;
    const float menu_y = layout.menu_y;
    const float header_h = layout.header_h;
    const float sub_h = layout.sub_h;
    const float filter_h = layout.filter_h;
    const float row_h = layout.row_h;
    const float footer_h = layout.footer_h;

    const int row_count = filtered_indices_.empty()
        ? (active_page_.rows.empty() ? kMaxVisibleRows : 1)
        : std::min(static_cast<int>(filtered_indices_.size()), kMaxVisibleRows);
    const float list_h = static_cast<float>(std::max(row_count, 1)) * row_h;
    const float est_desc_h = snap_px(std::clamp(0.085f * std::min(screen_h, 1080.0f), 58.0f, 96.0f) * ui_scale);
    const float total_h = header_h + sub_h + filter_h + list_h + footer_h + snap_px(5.0f * ui_scale) + est_desc_h;

    const float clamped_w = std::clamp(menu_w, 16.0f, std::max(16.0f, screen_w - menu_x));
    const float clamped_h = std::clamp(total_h, 16.0f, std::max(16.0f, screen_h - menu_y));
    return MenuPanelBounds{menu_x, menu_y, clamped_w, clamped_h};
}

void MenuUi::set_active_gamepad(GamepadKind kind,
                                GamepadBackend backend,
                                std::string device_name) {
    const auto prev_kind = active_gamepad_kind();
    active_gamepad_kind_.store(static_cast<std::uint8_t>(kind), std::memory_order_release);
    active_gamepad_backend_.store(static_cast<std::uint8_t>(backend), std::memory_order_release);
    {
        std::lock_guard<std::mutex> lk(gamepad_info_mutex_);
        active_gamepad_name_ = std::move(device_name);
    }
    if (is_playstation_gamepad(prev_kind) != is_playstation_gamepad(kind)) {
        page_dirty_.store(true, std::memory_order_release);
    }
}

std::string MenuUi::active_gamepad_name() const {
    std::lock_guard<std::mutex> lk(gamepad_info_mutex_);
    return active_gamepad_name_;
}

void MenuUi::set_external_toggle_hint(std::string hint) {
    std::lock_guard<std::mutex> lk(gamepad_info_mutex_);
    has_external_toggle_hint_ = true;
    external_toggle_hint_ = std::move(hint);
}

std::string MenuUi::footer_back_hint() const {
    if (!settings_.gamepad_enabled) {
        return global_menu_i18n().translate("BACK");
    }
    if (is_playstation_gamepad(active_gamepad_kind())) {
        return global_menu_i18n().translate("BACK (Circle)");
    }
    return global_menu_i18n().translate("BACK (B)");
}

std::string MenuUi::footer_nav_hint(bool show_fast_scroll_hint) const {
    if (key_capture_active_) {
        return global_menu_i18n().translate(
            "Press a key or Ctrl/Alt/Shift + key | Del: Remove binding | Esc: Cancel");
    }
    if (text_input_active_) {
        return global_menu_i18n().translate(
            "Type name or 0xHash | Enter: Confirm | Backspace: Del | Esc: Cancel");
    }
    if (filter_active_) {
        return global_menu_i18n().translate(
            show_fast_scroll_hint
                ? "Type to filter | Up/Down | PgUp/PgDn: Fast | Enter: Select | Esc: Clear"
                : "Type to filter | Up/Down/PgUp/PgDn: Nav | Enter: Select | Esc: Clear");
    }
    bool use_external_toggle = false;
    std::string external_toggle;
    {
        std::lock_guard<std::mutex> lk(gamepad_info_mutex_);
        use_external_toggle = has_external_toggle_hint_;
        if (use_external_toggle) {
            external_toggle = external_toggle_hint_;
        }
    }
    if (use_external_toggle) {
        if (settings_.gamepad_enabled) {
            const GamepadKind kind = active_gamepad_kind();
            const char* key = is_playstation_gamepad(kind)
                ? (show_fast_scroll_hint
                       ? "D-Pad/Stick: Nav | L1/R1: Page | Cross: Select | Circle: Back | F4/"
                       : "Cross: Select | Circle: Back | L1/R1: Step | F4/")
                : (show_fast_scroll_hint
                       ? "Arrows/D-Pad: Nav | PgUp/PgDn: Fast | Enter/A | Back/B | F4/"
                       : "Arrows/D-Pad: Nav | Enter/A: Select | Back/B | F4/");
            return format_external_footer_hint(
                global_menu_i18n().translate(key), external_toggle, /*controller_variant=*/true);
        }
        const char* key = show_fast_scroll_hint
            ? "Arrows: Nav | PgUp/PgDn: Fast | Enter: Select | Back | F4: Hide"
            : "Arrows/PgUp/PgDn: Nav | Enter: Select | Backspace: Back | F4: Hide";
        return format_external_footer_hint(
            global_menu_i18n().translate(key), external_toggle, /*controller_variant=*/false);
    }
    if (settings_.gamepad_enabled) {
        const GamepadKind kind = active_gamepad_kind();
        if (is_playstation_gamepad(kind)) {
            return global_menu_i18n().translate(
                       show_fast_scroll_hint
                           ? "D-Pad/Stick: Nav | L1/R1: Page | Cross: Select | Circle: Back | F4/"
                           : "Cross: Select | Circle: Back | L1/R1: Step | F4/") +
                   global_menu_i18n().translate(gamepad_combo_short_hint(settings_.gamepad_combo, kind));
        }
        return global_menu_i18n().translate(
                   show_fast_scroll_hint
                       ? "Arrows/D-Pad: Nav | PgUp/PgDn: Fast | Enter/A | Back/B | F4/"
                       : "Arrows/D-Pad: Nav | Enter/A: Select | Back/B | F4/") +
               global_menu_i18n().translate(gamepad_combo_short_hint(settings_.gamepad_combo, kind));
    }
    return global_menu_i18n().translate(
        show_fast_scroll_hint
            ? "Arrows: Nav | PgUp/PgDn: Fast | Enter: Select | Back | F4: Hide"
            : "Arrows/PgUp/PgDn: Nav | Enter: Select | Backspace: Back | F4: Hide");
}

void MenuUi::set_page_builder(std::function<MenuPage(const std::string& menu_id)> builder) {
    page_builder_ = std::move(builder);
    page_loaded_ = false;
    page_dirty_.store(true, std::memory_order_release);
    page_refresh_accum_sec_ = 0.0f;
    ensure_page_loaded(true);
}

void MenuUi::reset_to_root() {
    ++hover_page_revision_;
    nav_stack_.clear();
    nav_titles_.clear();
    current_menu_id_ = "main";
    selected_index_ = 0;
    scroll_offset_ = 0;
    smooth_sel_y_ = -1.0f;
    smooth_scroll_frac_ = -1.0f;
    filter_active_ = false;
    filter_text_.clear();
    cancel_text_input();
    page_loaded_ = false;
    page_dirty_.store(true, std::memory_order_release);
    page_refresh_accum_sec_ = 0.0f;
    ensure_page_loaded(true);
}

bool MenuUi::is_page_searchable() const noexcept {
    if (active_page_.searchable) {
        return true;
    }
    int selectable_count = 0;
    for (const auto& row : active_page_.rows) {
        if (row.kind != RowKind::SectionHeader) {
            ++selectable_count;
            if (selectable_count >= kAutoSearchableMinRows) {
                return true;
            }
        }
    }
    return false;
}

const MenuRow* MenuUi::selected_row() const noexcept {
    if (!is_selectable(selected_index_)) {
        return nullptr;
    }
    const int raw_idx = filtered_indices_[static_cast<std::size_t>(selected_index_)];
    if (raw_idx < 0 || raw_idx >= static_cast<int>(active_page_.rows.size())) {
        return nullptr;
    }
    return &active_page_.rows[static_cast<std::size_t>(raw_idx)];
}

HoverPreviewSelection MenuUi::hover_preview_selection() const noexcept {
    if (open_ && !is_filter_active()) {
        const auto* row = selected_row();
        if (row && row->hover_preview.kind != HoverPreviewKind::None) {
            return {row->hover_preview, hover_page_revision_,
                    filtered_indices_[static_cast<std::size_t>(selected_index_)]};
        }
    }
    return {};
}

void MenuUi::begin_filter() {
    ensure_page_loaded(false);
    if (text_input_active_) {
        return;
    }
    if (!is_page_searchable() && !filter_active_ && filter_text_.empty()) {
        return;
    }
    if (!filter_active_) {
        filter_active_ = true;
        filter_blink_sec_ = 0.0f;
        emit_feedback(MenuSoundEvent::Select);
    }
}

void MenuUi::end_filter(bool clear_query) {
    if (key_capture_active_) {
        // Esc during "press a key to bind" belongs to poll_row_binding_keys
        // (it cancels with a toast and waits for the key to be released).
        return;
    }
    if (clear_query) {
        clear_filter();
        return;
    }
    filter_active_ = false;
}

void MenuUi::set_filter_text(std::string text) {
    ensure_page_loaded(false);
    filter_text_ = sanitize_filter_query(text);
    selected_index_ = 0;
    scroll_offset_ = 0;
    smooth_sel_y_ = -1.0f;
    smooth_scroll_frac_ = -1.0f;
    rebuild_filtered_indices();
    clamp_selection();
}

void MenuUi::filter_push_char(char ch) {
    if (text_input_active_) {
        text_input_push_char(ch);
        return;
    }
    if (!filter_active_) {
        return;
    }
    const auto uc = static_cast<unsigned char>(ch);
    if (uc < 0x20u || uc > 0x7Eu) {
        return;
    }
    if (filter_text_.size() >= kMaxFilterTextLen) {
        return;
    }
    filter_text_.push_back(ch);
    filter_blink_sec_ = 0.0f;
    selected_index_ = 0;
    scroll_offset_ = 0;
    smooth_sel_y_ = -1.0f;
    smooth_scroll_frac_ = -1.0f;
    rebuild_filtered_indices();
    clamp_selection();
}

void MenuUi::filter_push_utf8(std::string_view bytes) {
    if (text_input_active_) {
        if (append_user_utf8(text_input_text_, bytes, kMaxTextInputLen)) {
            filter_blink_sec_ = 0.0f;
        }
        return;
    }
    if (!filter_active_) {
        return;
    }
    if (!append_user_utf8(filter_text_, bytes, kMaxFilterTextLen)) {
        return;
    }
    filter_blink_sec_ = 0.0f;
    selected_index_ = 0;
    scroll_offset_ = 0;
    smooth_sel_y_ = -1.0f;
    smooth_scroll_frac_ = -1.0f;
    rebuild_filtered_indices();
    clamp_selection();
}

void MenuUi::filter_backspace() {
    if (text_input_active_) {
        text_input_backspace();
        return;
    }
    if (!filter_active_) {
        return;
    }
    if (filter_text_.empty()) {
        return;
    }
    pop_utf8_codepoint(filter_text_);
    filter_blink_sec_ = 0.0f;
    selected_index_ = 0;
    scroll_offset_ = 0;
    smooth_sel_y_ = -1.0f;
    smooth_scroll_frac_ = -1.0f;
    rebuild_filtered_indices();
    clamp_selection();
}

void MenuUi::clear_filter() {
    if (key_capture_active_) {
        return; // See end_filter().
    }
    if (text_input_active_) {
        cancel_text_input();
        return;
    }
    const bool had_filter = filter_active_ || !filter_text_.empty();
    filter_active_ = false;
    filter_text_.clear();
    if (had_filter) {
        const auto it = last_selected_.find(current_menu_id_);
        selected_index_ = (it != last_selected_.end()) ? it->second : 0;
        scroll_offset_ = 0;
        smooth_sel_y_ = -1.0f;
        smooth_scroll_frac_ = -1.0f;
    }
    rebuild_filtered_indices();
    clamp_selection();
}

void MenuUi::begin_text_input(std::string prompt,
                              std::string initial_text,
                              std::function<void(const std::string&)> on_submit) {
    filter_active_ = false;
    text_input_active_ = true;
    text_input_prompt_ = sanitize_utf8_text(prompt, 32u);
    text_input_text_ = sanitize_utf8_text(initial_text, kMaxTextInputLen);
    text_input_submit_ = std::move(on_submit);
    filter_blink_sec_ = 0.0f;
    emit_feedback(MenuSoundEvent::Select);
}

void MenuUi::submit_text_input() {
    if (!text_input_active_ || key_capture_active_) {
        // Enter does nothing while a key is being captured (Esc cancels).
        return;
    }
    std::string submitted = std::move(text_input_text_);
    auto cb = std::move(text_input_submit_);
    text_input_active_ = false;
    text_input_prompt_.clear();
    text_input_text_.clear();
    text_input_submit_ = {};
    invoke_row_callback(cb, submitted);
    emit_feedback(MenuSoundEvent::Select);
    ensure_page_loaded(true);
}

void MenuUi::cancel_text_input() {
    text_input_active_ = false;
    text_input_prompt_.clear();
    text_input_text_.clear();
    text_input_submit_ = {};
    key_capture_active_ = false;
    key_capture_row_id_.clear();
    key_capture_label_.clear();
    key_capture_display_.clear();
}

bool MenuUi::begin_key_capture() {
    if (!open_ || text_input_active_ || filter_active_) {
        return false;
    }
    ensure_page_loaded(false);
    const MenuRow* row = selected_row();
    const bool has_rebind_target =
        row != nullptr && !row->bind_target_row_id.empty() && is_valid_row_id(row->bind_target_row_id);
    if (row == nullptr || row->id.empty() ||
        (!is_row_kind_bindable(row->kind) && !(row->kind == RowKind::Submenu && has_rebind_target))) {
        push_toast("Highlight an action, toggle, slider, or choice to bind a key");
        return false;
    }
    if (!active_page_.bindable) {
        push_toast("Rows on this page follow a changing list and cannot be bound to a key");
        return false;
    }
    const std::string row_id = has_rebind_target ? row->bind_target_row_id : row->id;
    const std::string display = row->label;
    std::string english = (has_rebind_target && !row->bind_target_label.empty())
                              ? row->bind_target_label
                              : display;
    if (auto fresh = find_row_by_id(row_id)) {
        english = fresh->label;
    }
    text_input_active_ = true;
    text_input_prompt_ = global_menu_i18n().translate("Press a key to bind");
    text_input_text_.clear();
    text_input_submit_ = {};
    key_capture_active_ = true;
    key_capture_row_id_ = row_id;
    key_capture_label_ = english;
    key_capture_display_ = display;
    key_capture_.start();
    filter_blink_sec_ = 0.0f;
    emit_feedback(MenuSoundEvent::Select);
    return true;
}

KeyCaptureResult MenuUi::poll_row_binding_keys(const std::function<bool(int vk)>& key_down) {
    KeyCaptureResult result{};
    if (!key_down) {
        return result;
    }
    if (!open_) {
        capture_trigger_was_down_ = false;
        return result;
    }
    if (key_capture_active_) {
        if (key_capture_.draining()) {
            // Keep the prompt up until the key that ended the capture is
            // released, so the overlays keep routing it here and it never
            // reaches nav_select/left/right/back/secondary as a fresh press.
            if (key_capture_.poll_drain(key_down)) {
                cancel_text_input();
                // Every non-modifier key (K included) is up now, so the next
                // Ctrl+K is a fresh press.
                capture_trigger_was_down_ = false;
            }
            return result;
        }
        KeyChord chord{};
        const KeyCaptureEvent ev = key_capture_.poll(key_down, chord);
        if (ev == KeyCaptureEvent::None) {
            return result;
        }
        result.event = ev;
        result.row_id = key_capture_row_id_;
        result.label = key_capture_label_;
        result.chord = chord;
        emit_feedback(ev == KeyCaptureEvent::Cancelled ? MenuSoundEvent::Back : MenuSoundEvent::Select);
        return result;
    }
    const bool ctrl = key_down(kRowBindVkControl);
    const bool k = ctrl && key_down(kRowBindCaptureVk);
    if (poll_capture_trigger(capture_trigger_was_down_, ctrl, k)) {
        (void)begin_key_capture();
    }
    return result;
}

std::optional<MenuRow> MenuUi::find_row_by_id(std::string_view row_id, bool* out_page_bindable) {
    return find_row_by_id_impl(row_id, out_page_bindable);
}

std::optional<MenuPage> MenuUi::build_page_snapshot(std::string_view page_id) const {
    if (!page_builder_ || !is_valid_row_page_id(page_id)) {
        return std::nullopt;
    }
    const std::string pid(page_id);
    MenuPage page{};
    try {
        page = page_builder_(pid);
        if (!page.id.empty() && page.id != pid &&
            !(pid == "tp_bookmarks" && page.id == "tp_saved")) {
            return std::nullopt;
        }
        assign_menu_row_ids(page, pid);
    } catch (...) {
        return std::nullopt;
    }
    return page;
}

std::optional<MenuRow> MenuUi::find_row_by_id_impl(std::string_view row_id, bool* page_bindable) {
    if (!page_builder_ || !is_valid_row_id(row_id)) {
        return std::nullopt;
    }
    const std::string_view page_id = row_id_page(row_id);
    std::optional<MenuPage> page = build_page_snapshot(page_id);
    if (!page) {
        return std::nullopt;
    }
    if (page_bindable != nullptr) {
        *page_bindable = page->bindable;
    }
    for (auto& row : page->rows) {
        if (row.id == row_id) {
            return std::move(row);
        }
    }
    for (const auto& [legacy_id, target_id] : page->legacy_row_aliases) {
        if (legacy_id == row_id && target_id != row_id && is_valid_row_id(target_id)) {
            std::optional<MenuPage> target_page = build_page_snapshot(row_id_page(target_id));
            if (!target_page) {
                return std::nullopt;
            }
            if (page_bindable != nullptr) {
                *page_bindable = target_page->bindable;
            }
            for (auto& target_row : target_page->rows) {
                if (target_row.id == target_id) {
                    return std::move(target_row);
                }
            }
            return std::nullopt;
        }
    }
    return std::nullopt;
}

RowRunOutcome MenuUi::run_row_by_id(std::string_view row_id) {
    RowRunOutcome out{};
    if (!page_builder_) {
        out.status = RowRunOutcome::Status::NoBuilder;
        return out;
    }
    bool page_bindable = true;
    std::optional<MenuRow> found = find_row_by_id_impl(row_id, &page_bindable);
    if (!found) {
        out.status = RowRunOutcome::Status::NotFound;
        return out;
    }
    if (page_bindable && found->kind == RowKind::Submenu &&
        !found->bind_target_row_id.empty() && is_valid_row_id(found->bind_target_row_id) &&
        found->bind_target_row_id != row_id) {
        bool target_bindable = true;
        if (std::optional<MenuRow> target = find_row_by_id_impl(found->bind_target_row_id, &target_bindable);
            target && target_bindable && is_row_kind_bindable(target->kind)) {
            found = std::move(target);
            page_bindable = target_bindable;
        }
    }
    const MenuRow& row = *found;
    out.kind = row.kind;
    out.label = row.label;
    if (!page_bindable || !is_row_kind_bindable(row.kind)) {
        out.status = RowRunOutcome::Status::NotBindable;
        return out;
    }
    switch (row.kind) {
        case RowKind::Toggle:
            out.toggle_state = !row.bool_val;
            invoke_row_callback(row.on_toggle, out.toggle_state);
            break;
        case RowKind::Action:
            invoke_row_callback(row.on_activate);
            break;
        case RowKind::IntSlider:
            if (row.on_activate) {
                invoke_row_callback(row.on_activate);
            } else {
                invoke_row_callback(row.on_int, row.int_val);
            }
            break;
        case RowKind::FloatSlider:
            if (row.on_activate) {
                invoke_row_callback(row.on_activate);
            } else {
                invoke_row_callback(row.on_float, row.float_val);
            }
            break;
        case RowKind::Choice:
            if (row.on_activate) {
                invoke_row_callback(row.on_activate);
            } else if (!row.choices.empty()) {
                const int count = static_cast<int>(row.choices.size());
                const int next = ((row.choice_index + 1) % count + count) % count;
                out.choice_label = row.choices[static_cast<std::size_t>(next)];
                invoke_row_callback(row.on_choice, next);
            }
            break;
        case RowKind::Submenu:
        case RowKind::SectionHeader:
        case RowKind::SearchTrigger:
        case RowKind::TextInput:
        default:
            break;
    }
    out.status = RowRunOutcome::Status::Ran;
    page_dirty_.store(true, std::memory_order_release);
    return out;
}

RowRunOutcome MenuUi::set_toggle_row_by_id(std::string_view row_id,
                                           std::optional<bool> desired_state,
                                           bool* out_changed) {
    if (out_changed != nullptr) {
        *out_changed = false;
    }
    RowRunOutcome out{};
    if (!page_builder_) {
        out.status = RowRunOutcome::Status::NoBuilder;
        return out;
    }
    bool page_bindable = true;
    std::optional<MenuRow> found = find_row_by_id_impl(row_id, &page_bindable);
    if (!found) {
        out.status = RowRunOutcome::Status::NotFound;
        return out;
    }
    const MenuRow& row = *found;
    out.kind = row.kind;
    out.label = row.label;
    out.toggle_state = row.bool_val;
    if (!page_bindable || row.kind != RowKind::Toggle) {
        out.status = RowRunOutcome::Status::NotBindable;
        return out;
    }
    const bool target = desired_state.has_value() ? *desired_state : !row.bool_val;
    out.toggle_state = target;
    if (target != row.bool_val) {
        invoke_row_callback(row.on_toggle, target);
        if (out_changed != nullptr) {
            *out_changed = true;
        }
        page_dirty_.store(true, std::memory_order_release);
    }
    out.status = RowRunOutcome::Status::Ran;
    return out;
}

void MenuUi::text_input_push_char(char ch) {
    if (!text_input_active_ || key_capture_active_) {
        return;
    }
    const auto uc = static_cast<unsigned char>(ch);
    if (uc < 0x20u || uc > 0x7Eu) {
        return;
    }
    if (text_input_text_.size() >= kMaxTextInputLen) {
        return;
    }
    text_input_text_.push_back(ch);
    filter_blink_sec_ = 0.0f;
}

void MenuUi::text_input_backspace() {
    if (!text_input_active_ || key_capture_active_ || text_input_text_.empty()) {
        return;
    }
    text_input_text_.pop_back();
    filter_blink_sec_ = 0.0f;
}

void MenuUi::rebuild_filtered_indices() {
    filtered_indices_.clear();
    selectable_ordinals_.clear();
    selectable_total_ = 0;
    const int n = static_cast<int>(active_page_.rows.size());
    filtered_indices_.reserve(static_cast<std::size_t>(n));
    selectable_ordinals_.reserve(static_cast<std::size_t>(n));
    if (filter_text_.empty()) {
        for (int i = 0; i < n; ++i) {
            filtered_indices_.push_back(i);
            if (active_page_.rows[static_cast<std::size_t>(i)].kind != RowKind::SectionHeader) {
                ++selectable_total_;
                selectable_ordinals_.push_back(selectable_total_);
            } else {
                selectable_ordinals_.push_back(0);
            }
        }
        return;
    }
    for (int i = 0; i < n; ++i) {
        const MenuRow& row = active_page_.rows[static_cast<std::size_t>(i)];
        if (row.kind == RowKind::SectionHeader || row.kind == RowKind::SearchTrigger) {
            continue;
        }
        if (contains_icase_utf8(row.label, filter_text_) ||
            contains_icase_utf8(row.search_aliases, filter_text_) ||
            contains_icase_utf8(row.right_text, filter_text_) ||
            contains_icase_utf8(row.description, filter_text_)) {
            filtered_indices_.push_back(i);
            ++selectable_total_;
            selectable_ordinals_.push_back(selectable_total_);
        }
    }
}

std::string MenuUi::breadcrumb_text() const {
    const std::string leaf = active_page_.subtitle.empty()
        ? (current_menu_id_ == "main" ? global_menu_i18n().translate("MAIN MENU") : to_upper_ascii(current_menu_id_))
        : to_upper_latin(active_page_.subtitle);
    if (nav_titles_.empty()) {
        return leaf;
    }
    std::string out;
    for (const auto& t : nav_titles_) {
        out += global_menu_i18n().translate(t);
        out += " > ";
    }
    out += compact_crumb_label(current_menu_id_, active_page_.subtitle);
    return out;
}

void MenuUi::ensure_page_loaded(bool force) {
    if (page_builder_) {
        const std::uint64_t i18n_rev = global_menu_i18n().revision();
        const bool i18n_changed = (i18n_rev != loaded_i18n_rev_);
        const bool id_mismatch = !page_loaded_ || (active_page_.id != current_menu_id_);
        const bool dirty = page_dirty_.load(std::memory_order_acquire);
        const bool small_page = active_page_.rows.size() <= kLargePageRowThreshold;
        if (force || id_mismatch || dirty || small_page || i18n_changed) {
            page_dirty_.store(false, std::memory_order_release);
            page_refresh_accum_sec_ = 0.0f;
            loaded_i18n_rev_ = i18n_rev;
            try {
                active_page_ = page_builder_(current_menu_id_);
                // Ids come from the English labels, before translation.
                assign_menu_row_ids(active_page_, current_menu_id_);
                localize_menu_page(active_page_, global_menu_i18n());
            } catch (...) {
                // Keep the last valid page snapshot rather than aborting the overlay thread.
            }
            if (active_page_.id.empty()) {
                active_page_.id = current_menu_id_;
            }
            page_loaded_ = true;
            rebuild_filtered_indices();
            clamp_selection();
            return;
        }
    }
    if (filtered_indices_.empty() && !active_page_.rows.empty() && filter_text_.empty()) {
        rebuild_filtered_indices();
    }
    clamp_selection();
}

bool MenuUi::is_selectable(int index) const noexcept {
    if (index < 0 || index >= static_cast<int>(filtered_indices_.size())) {
        return false;
    }
    const int raw_idx = filtered_indices_[static_cast<std::size_t>(index)];
    if (raw_idx < 0 || raw_idx >= static_cast<int>(active_page_.rows.size())) {
        return false;
    }
    return active_page_.rows[static_cast<std::size_t>(raw_idx)].kind != RowKind::SectionHeader;
}

void MenuUi::clamp_selection() {
    const int n = static_cast<int>(filtered_indices_.size());
    if (n <= 0) {
        selected_index_ = 0;
        scroll_offset_ = 0;
        return;
    }

    selected_index_ = std::clamp(selected_index_, 0, n - 1);
    if (!is_selectable(selected_index_)) {
        int found = -1;
        for (int i = selected_index_ + 1; i < n; ++i) {
            if (is_selectable(i)) {
                found = i;
                break;
            }
        }
        if (found < 0) {
            for (int i = selected_index_ - 1; i >= 0; --i) {
                if (is_selectable(i)) {
                    found = i;
                    break;
                }
            }
        }
        selected_index_ = (found >= 0) ? found : 0;
    }

    if (n <= kMaxVisibleRows) {
        scroll_offset_ = 0;
        return;
    }

    if (selected_index_ < scroll_offset_) {
        scroll_offset_ = selected_index_;
    } else if (selected_index_ >= scroll_offset_ + kMaxVisibleRows) {
        scroll_offset_ = selected_index_ - kMaxVisibleRows + 1;
    }

    // Keep an immediately preceding SectionHeader visible above the selected row.
    if (scroll_offset_ > 0 && selected_index_ == scroll_offset_) {
        const int prev_raw = filtered_indices_[static_cast<std::size_t>(scroll_offset_ - 1)];
        if (prev_raw >= 0 && prev_raw < static_cast<int>(active_page_.rows.size()) &&
            active_page_.rows[static_cast<std::size_t>(prev_raw)].kind == RowKind::SectionHeader) {
            --scroll_offset_;
        }
    }

    scroll_offset_ = std::clamp(scroll_offset_, 0, n - kMaxVisibleRows);
}

void MenuUi::enter_submenu(const std::string& target_id) {
    if (target_id.empty() || nav_stack_.size() >= 32u) {
        return;
    }
    if (filter_text_.empty()) {
        last_selected_[current_menu_id_] = selected_index_;
    }
    filter_active_ = false;
    filter_text_.clear();
    cancel_text_input();
    nav_stack_.push_back(current_menu_id_);
    nav_titles_.push_back(compact_crumb_label(current_menu_id_, active_page_.subtitle));
    current_menu_id_ = target_id;
    ++hover_page_revision_;

    const auto it = last_selected_.find(current_menu_id_);
    selected_index_ = (it != last_selected_.end()) ? it->second : 0;
    scroll_offset_ = 0;
    smooth_sel_y_ = -1.0f;
    smooth_scroll_frac_ = -1.0f;
    ensure_page_loaded(true);
}

void MenuUi::nav_up() {
    if (text_input_active_) {
        return;
    }
    ensure_page_loaded(false);
    const int n = static_cast<int>(filtered_indices_.size());
    if (n <= 0) {
        return;
    }
    const int prev = selected_index_;
    for (int step = 1; step <= n; ++step) {
        const int cand = (selected_index_ - step + n) % n;
        if (is_selectable(cand)) {
            selected_index_ = cand;
            break;
        }
    }
    if (filter_text_.empty()) {
        last_selected_[current_menu_id_] = selected_index_;
    }
    clamp_selection();
    if (selected_index_ != prev) {
        emit_feedback(MenuSoundEvent::Navigate);
    }
}

void MenuUi::nav_down() {
    if (text_input_active_) {
        return;
    }
    ensure_page_loaded(false);
    const int n = static_cast<int>(filtered_indices_.size());
    if (n <= 0) {
        return;
    }
    const int prev = selected_index_;
    for (int step = 1; step <= n; ++step) {
        const int cand = (selected_index_ + step) % n;
        if (is_selectable(cand)) {
            selected_index_ = cand;
            break;
        }
    }
    if (filter_text_.empty()) {
        last_selected_[current_menu_id_] = selected_index_;
    }
    clamp_selection();
    if (selected_index_ != prev) {
        emit_feedback(MenuSoundEvent::Navigate);
    }
}

void MenuUi::nav_page_up() {
    if (text_input_active_) {
        return;
    }
    ensure_page_loaded(false);
    const int n = static_cast<int>(filtered_indices_.size());
    if (n <= 0) {
        return;
    }
    const int prev = selected_index_;
    int jumped = 0;
    int cand = selected_index_;
    for (int i = selected_index_ - 1; i >= 0; --i) {
        if (is_selectable(i)) {
            cand = i;
            if (++jumped >= kMaxVisibleRows) {
                break;
            }
        }
    }
    selected_index_ = cand;
    if (filter_text_.empty()) {
        last_selected_[current_menu_id_] = selected_index_;
    }
    clamp_selection();
    if (selected_index_ != prev) {
        emit_feedback(MenuSoundEvent::Navigate);
    }
}

void MenuUi::nav_page_down() {
    if (text_input_active_) {
        return;
    }
    ensure_page_loaded(false);
    const int n = static_cast<int>(filtered_indices_.size());
    if (n <= 0) {
        return;
    }
    const int prev = selected_index_;
    int jumped = 0;
    int cand = selected_index_;
    for (int i = selected_index_ + 1; i < n; ++i) {
        if (is_selectable(i)) {
            cand = i;
            if (++jumped >= kMaxVisibleRows) {
                break;
            }
        }
    }
    selected_index_ = cand;
    if (filter_text_.empty()) {
        last_selected_[current_menu_id_] = selected_index_;
    }
    clamp_selection();
    if (selected_index_ != prev) {
        emit_feedback(MenuSoundEvent::Navigate);
    }
}

void MenuUi::nav_home() {
    if (text_input_active_) {
        return;
    }
    ensure_page_loaded(false);
    const int n = static_cast<int>(filtered_indices_.size());
    if (n <= 0) {
        return;
    }
    const int prev = selected_index_;
    for (int i = 0; i < n; ++i) {
        if (is_selectable(i)) {
            selected_index_ = i;
            break;
        }
    }
    if (filter_text_.empty()) {
        last_selected_[current_menu_id_] = selected_index_;
    }
    clamp_selection();
    if (selected_index_ != prev) {
        emit_feedback(MenuSoundEvent::Navigate);
    }
}

void MenuUi::nav_end() {
    if (text_input_active_) {
        return;
    }
    ensure_page_loaded(false);
    const int n = static_cast<int>(filtered_indices_.size());
    if (n <= 0) {
        return;
    }
    const int prev = selected_index_;
    for (int i = n - 1; i >= 0; --i) {
        if (is_selectable(i)) {
            selected_index_ = i;
            break;
        }
    }
    if (filter_text_.empty()) {
        last_selected_[current_menu_id_] = selected_index_;
    }
    clamp_selection();
    if (selected_index_ != prev) {
        emit_feedback(MenuSoundEvent::Navigate);
    }
}

void MenuUi::step_row_horizontal(int delta) {
    if (text_input_active_) {
        return;
    }
    ensure_page_loaded(false);
    if (!is_selectable(selected_index_)) {
        return;
    }

    const int raw_idx = filtered_indices_[static_cast<std::size_t>(selected_index_)];
    const MenuRow row = active_page_.rows[static_cast<std::size_t>(raw_idx)];
    switch (row.kind) {
        case RowKind::Toggle: {
            const bool next = !row.bool_val;
            if (row.on_toggle) {
                invoke_row_callback(row.on_toggle, next);
            }
            emit_feedback(next ? MenuSoundEvent::ToggleOn : MenuSoundEvent::ToggleOff);
            break;
        }
        case RowKind::IntSlider: {
            const int64_t step = row.int_step > 0 ? static_cast<int64_t>(row.int_step) : 1;
            const int64_t lo = static_cast<int64_t>(std::min(row.int_min, row.int_max));
            const int64_t hi = static_cast<int64_t>(std::max(row.int_min, row.int_max));
            const int64_t stepped = static_cast<int64_t>(row.int_val) + static_cast<int64_t>(delta) * step;
            const int next = static_cast<int>(std::clamp(stepped, lo, hi));
            if (row.on_int) {
                invoke_row_callback(row.on_int, next);
            }
            emit_feedback(MenuSoundEvent::SliderStep);
            break;
        }
        case RowKind::FloatSlider: {
            const float step = (std::isfinite(row.float_step) && row.float_step > 0.0f) ? row.float_step : 0.1f;
            const float raw_min = std::isfinite(row.float_min) ? row.float_min : 0.0f;
            const float raw_max = std::isfinite(row.float_max) ? row.float_max : 1.0f;
            const float lo = std::min(raw_min, raw_max);
            const float hi = std::max(raw_min, raw_max);
            const float base_val = std::isfinite(row.float_val) ? row.float_val : lo;
            // Add in double so a large step cannot overflow float before the clamp.
            const double candidate = static_cast<double>(base_val) + static_cast<double>(delta) * step;
            float next = static_cast<float>(std::clamp(candidate, static_cast<double>(lo), static_cast<double>(hi)));
            // Drop float noise around zero, but never move a value out of a tiny range.
            if (step > 1e-5f && lo <= 0.0f && hi >= 0.0f && std::fabs(next) < 1e-6f) {
                next = 0.0f;
            }
            if (row.on_float) {
                invoke_row_callback(row.on_float, next);
            }
            emit_feedback(MenuSoundEvent::SliderStep);
            break;
        }
        case RowKind::Choice: {
            const int count = static_cast<int>(row.choices.size());
            if (count > 0) {
                const int next = ((row.choice_index + delta) % count + count) % count;
                if (row.on_choice) {
                    invoke_row_callback(row.on_choice, next);
                }
                emit_feedback(MenuSoundEvent::SliderStep);
            }
            break;
        }
        case RowKind::Action:
        case RowKind::Submenu:
            if (row.on_secondary) {
                invoke_row_callback(row.on_secondary);
                emit_feedback(MenuSoundEvent::Favorite);
            }
            break;
        case RowKind::SearchTrigger:
        case RowKind::TextInput:
        case RowKind::SectionHeader:
        default:
            break;
    }

    ensure_page_loaded(true);
}

void MenuUi::nav_left() {
    step_row_horizontal(-1);
}

void MenuUi::nav_right() {
    step_row_horizontal(1);
}

void MenuUi::nav_select() {
    if (text_input_active_) {
        submit_text_input();
        return;
    }
    ensure_page_loaded(false);
    if (!is_selectable(selected_index_)) {
        return;
    }

    const int raw_idx = filtered_indices_[static_cast<std::size_t>(selected_index_)];
    const MenuRow row = active_page_.rows[static_cast<std::size_t>(raw_idx)];
    switch (row.kind) {
        case RowKind::SearchTrigger:
            begin_filter();
            break;
        case RowKind::TextInput:
            begin_text_input(
                row.input_prompt.empty() ? row.label : row.input_prompt,
                row.input_initial,
                row.on_text_submit);
            break;
        case RowKind::Action:
            if (row.on_activate) {
                invoke_row_callback(row.on_activate);
            }
            emit_feedback(MenuSoundEvent::Select);
            ensure_page_loaded(true);
            break;
        case RowKind::Submenu:
            if (row.on_activate) {
                invoke_row_callback(row.on_activate);
            }
            if (!row.target_menu.empty()) {
                emit_feedback(MenuSoundEvent::Select);
                enter_submenu(row.target_menu);
            }
            break;
        case RowKind::Toggle: {
            const bool next = !row.bool_val;
            if (row.on_toggle) {
                invoke_row_callback(row.on_toggle, next);
            }
            emit_feedback(next ? MenuSoundEvent::ToggleOn : MenuSoundEvent::ToggleOff);
            ensure_page_loaded(true);
            break;
        }
        case RowKind::IntSlider:
            if (row.on_activate) {
                invoke_row_callback(row.on_activate);
            } else if (row.on_int) {
                invoke_row_callback(row.on_int, row.int_val);
            }
            emit_feedback(MenuSoundEvent::Select);
            ensure_page_loaded(true);
            break;
        case RowKind::FloatSlider:
            if (row.on_activate) {
                invoke_row_callback(row.on_activate);
            } else if (row.on_float) {
                invoke_row_callback(row.on_float, row.float_val);
            }
            emit_feedback(MenuSoundEvent::Select);
            ensure_page_loaded(true);
            break;
        case RowKind::Choice:
            if (row.on_activate) {
                invoke_row_callback(row.on_activate);
                emit_feedback(MenuSoundEvent::Select);
                ensure_page_loaded(true);
            } else {
                step_row_horizontal(1);
            }
            break;
        case RowKind::SectionHeader:
        default:
            break;
    }
}

bool MenuUi::can_pin_row(const MenuRow& row) const {
    return startup_pin_handler_ && !row.on_secondary && row.kind == RowKind::Toggle &&
           active_page_.bindable && is_startup_row_allowed(row.id);
}

std::string MenuUi::startup_pin_hint() const {
    const MenuRow* row = selected_row();
    if (text_input_active_ || row == nullptr || !can_pin_row(*row)) {
        return {};
    }
    const char* key = !settings_.gamepad_enabled ? "F7: "
        : is_playstation_gamepad(active_gamepad_kind()) ? "F7 / Square: " : "F7 / X: ";
    return global_menu_i18n().translate(key) + global_menu_i18n().translate("Default ON / OFF");
}

void MenuUi::nav_secondary() {
    if (text_input_active_) {
        return;
    }
    ensure_page_loaded(false);
    if (!is_selectable(selected_index_)) {
        return;
    }
    const int raw_idx = filtered_indices_[static_cast<std::size_t>(selected_index_)];
    const MenuRow row = active_page_.rows[static_cast<std::size_t>(raw_idx)];
    if (row.on_secondary) {
        invoke_row_callback(row.on_secondary);
        emit_feedback(MenuSoundEvent::Favorite);
        ensure_page_loaded(true);
    } else if (can_pin_row(row)) {
        StartupToggle pin{row.id, row.label};
        if (auto fresh = find_row_by_id(pin.row_id)) {
            pin.label = fresh->label; // English, whatever the menu language
        }
        startup_pin_handler_(pin);
        emit_feedback(MenuSoundEvent::Favorite);
        ensure_page_loaded(true);
    }
}

void MenuUi::nav_back() {
    if (key_capture_active_ && key_capture_.draining()) {
        return; // The capture already ended; it closes once its key is released.
    }
    ++hover_page_revision_;
    if (text_input_active_) {
        cancel_text_input();
        emit_feedback(MenuSoundEvent::Back);
        return;
    }
    if (filter_active_ || !filter_text_.empty()) {
        clear_filter();
        emit_feedback(MenuSoundEvent::Back);
        return;
    }
    if (nav_stack_.empty()) {
        set_open(false);
        return;
    }
    last_selected_[current_menu_id_] = selected_index_;
    current_menu_id_ = nav_stack_.back();
    nav_stack_.pop_back();
    if (!nav_titles_.empty()) {
        nav_titles_.pop_back();
    }

    const auto it = last_selected_.find(current_menu_id_);
    selected_index_ = (it != last_selected_.end()) ? it->second : 0;
    scroll_offset_ = 0;
    smooth_sel_y_ = -1.0f;
    smooth_scroll_frac_ = -1.0f;
    filter_active_ = false;
    filter_text_.clear();
    emit_feedback(MenuSoundEvent::Back);
    ensure_page_loaded(true);
}

void MenuUi::render(ImDrawList* dl, float screen_w, float screen_h,
                    ImFont* title_font, ImFont* body_font, ImFont* bold_font,
                    const HudState& hud, float dt_sec, const art::DrawPicture& draw_picture) {
    if (!dl || !std::isfinite(screen_w) || !std::isfinite(screen_h) ||
        screen_w <= 16.0f || screen_h <= 16.0f) {
        return;
    }

    ImFont* fallback_font = ImGui::GetFont();
    ImFont* f_body = body_font ? body_font : fallback_font;
    ImFont* f_bold = bold_font ? bold_font : f_body;
    ImFont* f_title = title_font ? title_font : f_bold;
    if (!f_body) {
        return;
    }

    const float clamped_dt = std::isfinite(dt_sec) ? std::clamp(dt_sec, 0.0f, 0.1f) : 0.0f;
    if (hud.script_tick_status == ScriptTickStatus::Stalled) {
        smoothed_fps_ = 0.0f;
    } else if (std::isfinite(hud.fps) && hud.fps > 0.0f) {
        smoothed_fps_ = std::clamp(hud.fps, 0.0f, 999.0f);
    } else if (std::isfinite(hud.tick_hz) && hud.tick_hz > 0.0f) {
        smoothed_fps_ = std::clamp(hud.tick_hz, 0.0f, 999.0f);
    } else if (std::isfinite(dt_sec) && dt_sec > 0.0005f) {
        const float inst_fps = std::clamp(1.0f / dt_sec, 0.0f, 999.0f);
        if (smoothed_fps_ <= 0.1f) {
            smoothed_fps_ = inst_fps;
        } else {
            const float alpha = 1.0f - std::exp(-8.0f * std::max(clamped_dt, 0.001f));
            smoothed_fps_ += (inst_fps - smoothed_fps_) * alpha;
        }
    }

    const ThemePalette pal = palette_for(settings_.theme);

    // Tick and snapshot toast state safely across threads.
    std::string toast_copy;
    double toast_rem = 0.0;
    {
        std::lock_guard<std::mutex> lock(g_toast_mutex);
        if (toast_remaining_sec_ > 0.0) {
            toast_remaining_sec_ = std::max(0.0, toast_remaining_sec_ - static_cast<double>(clamped_dt));
            toast_rem = toast_remaining_sec_;
            toast_copy = toast_text_;
            if (toast_remaining_sec_ <= 0.0) {
                toast_text_.clear();
            }
        }
    }

    // The HUD and toast size themselves from the surface; they take the user's scale as is.
    const float hud_scale = sanitize_ui_scale(settings_.ui_scale);
    const float bg_opacity = sanitize_menu_opacity(settings_.menu_opacity);

    // Speedometer & Telemetry HUD render independently of menu open state.
    // The filter row does not move the panel, so the HUD can place itself before the page loads.
    const FallbackGlyphProvider* fb = &fallback_glyphs_;
    draw_speedometer(dl, screen_w, screen_h, f_bold, hud, pal, hud_scale, bg_opacity, fb);
    if (settings_.show_telemetry_hud || settings_.show_perf_hud) {
        const MenuLayout panel = compute_menu_layout(settings_, screen_w, screen_h, false);
        if (settings_.show_telemetry_hud) {
            draw_telemetry_hud(dl, screen_w, screen_h, f_body, f_bold, hud, smoothed_fps_,
                               open_, panel.menu_x, panel.menu_y, panel.menu_w, pal, hud_scale, bg_opacity, fb);
        }
        if (settings_.show_perf_hud) {
            draw_perf_hud(dl, screen_w, screen_h, f_bold, hud, smoothed_fps_,
                          open_, panel.menu_x, panel.menu_y, panel.menu_w,
                          settings_.show_telemetry_hud, pal, hud_scale, bg_opacity, fb);
        }
    }

    if (open_) {
        page_refresh_accum_sec_ += clamped_dt;
        ensure_page_loaded(page_refresh_accum_sec_ >= kLargePageRefreshIntervalSec);
        if (filter_active_ || text_input_active_) {
            filter_blink_sec_ += clamped_dt;
            if (filter_blink_sec_ >= 1.0f) {
                filter_blink_sec_ -= 1.0f;
            }
        } else {
            filter_blink_sec_ = 0.0f;
        }

        // After ensure_page_loaded(): the loaded page decides whether the filter row shows.
        const bool show_filter_bar = text_input_active_ || is_page_searchable() || filter_active_ || !filter_text_.empty();
        const MenuLayout layout = compute_menu_layout(settings_, screen_w, screen_h, show_filter_bar);
        const float ui_scale = layout.scale;
        const float menu_w = layout.menu_w;
        const float menu_x = layout.menu_x;
        const float menu_y = layout.menu_y;
        const float pad_x = layout.pad_x;
        const float header_h = layout.header_h;
        const float sub_h = layout.sub_h;
        const float filter_h = layout.filter_h;
        const float row_h = layout.row_h;
        const float footer_h = layout.footer_h;

        const int total_rows = static_cast<int>(filtered_indices_.size());
        const int visible_rows = std::min(total_rows, kMaxVisibleRows);
        const bool has_scrollbar = (total_rows > kMaxVisibleRows);
        const float list_h = static_cast<float>(std::max(visible_rows, 1)) * row_h;

        // O(1) 1-based selectable item counter (skips SectionHeaders), precomputed in rebuild_filtered_indices().
        const int selectable_total = selectable_total_;
        const int selectable_pos = (selected_index_ >= 0 &&
                                    selected_index_ < static_cast<int>(selectable_ordinals_.size()))
            ? selectable_ordinals_[static_cast<std::size_t>(selected_index_)]
            : 0;

        char counter_buf[32]{};
        std::snprintf(counter_buf, sizeof(counter_buf), "%d / %d", selectable_pos, selectable_total);

        const float text_scale = layout.text_scale;
        const float body_ref = layout.body_ref;
        const float body_size = layout.body_size;
        const float sub_size = std::clamp(body_ref * 0.84f, 11.0f, 25.0f) * text_scale;

        const float sub_y = menu_y + header_h;
        const char* script_banner = script_status_banner(hud.script_tick_status);
        const float banner_y = sub_y + sub_h;
        const float banner_h = script_banner ? row_h : 0.0f;
        const float filter_y = banner_y + banner_h;
        const float list_y = filter_y + filter_h;
        const float footer_y = list_y + list_h;
        const float total_main_h = (footer_y + footer_h) - menu_y;

        // Soft drop shadow behind main menu column
        draw_drop_shadow(dl, ImVec2(menu_x, menu_y), ImVec2(menu_x + menu_w, menu_y + total_main_h));

        const banner::BannerColors tone = banner::derive_banner_colors(banner::theme_palette(settings_.theme));

        // -----------------------------------------------------------------
        // 1. Layered VISE header — gradient, beams, skyline, neon, wordmark
        // -----------------------------------------------------------------
        draw_vise_banner(dl, menu_x, menu_y, menu_w, header_h, tone, bg_opacity,
                         f_title, f_bold, text_scale, ui_scale);

        // -----------------------------------------------------------------
        // 2. Breadcrumb bar — theme-tinted night strip + accent rule
        // -----------------------------------------------------------------
        dl->AddRectFilledMultiColor(
            ImVec2(menu_x, sub_y),
            ImVec2(menu_x + menu_w, sub_y + sub_h),
            scale_alpha(imu(tone.crumb_top), bg_opacity),
            scale_alpha(imu(tone.crumb_top), bg_opacity),
            scale_alpha(imu(tone.crumb_bot), bg_opacity),
            scale_alpha(imu(tone.crumb_bot), bg_opacity));
        dl->AddRectFilled(
            ImVec2(menu_x, sub_y),
            ImVec2(menu_x + snap_px(std::clamp(3.0f * ui_scale, 2.0f, 5.0f)), sub_y + sub_h),
            pal.accent);
        dl->AddLine(
            ImVec2(menu_x, sub_y + sub_h - 1.0f),
            ImVec2(menu_x + menu_w, sub_y + sub_h - 1.0f),
            scale_alpha(pal.accent, 0.35f), 1.0f);

        const ImVec2 cnt_sz = f_bold->CalcTextSizeA(sub_size, FLT_MAX, 0.0f, counter_buf);
        const float cnt_text_y = snap_px(sub_y + (sub_h - cnt_sz.y) * 0.5f);
        const float counter_x = menu_x + menu_w - pad_x - cnt_sz.x;
        const std::string preview_status = active_page_.show_preview_status
            ? global_menu_i18n().translate(settings_.live_hover_previews ? "PREVIEW ON" : "PREVIEW OFF")
            : std::string{};
        const float status_w = measure_utf8_text(f_bold, sub_size, preview_status.c_str(), 0.0f, fb).x;
        const float status_x = counter_x - status_w - 9.0f;
        const float sub_clip_max = std::max(menu_x + pad_x + 12.0f,
            (preview_status.empty() ? counter_x : status_x) - 10.0f);
        const float avail_sub_w = sub_clip_max - (menu_x + pad_x);

        dl->PushClipRect(ImVec2(menu_x + pad_x, sub_y), ImVec2(sub_clip_max, sub_y + sub_h), true);
        if (nav_titles_.empty()) {
            const std::string subtitle = active_page_.subtitle.empty()
                ? global_menu_i18n().translate("MAIN MENU")
                : to_upper_latin(active_page_.subtitle);
            const ImVec2 sub_sz = measure_utf8_text(f_bold, sub_size, subtitle.c_str(), 0.0f, fb);
            const float sub_text_y = snap_px(sub_y + (sub_h - sub_sz.y) * 0.5f);
            draw_utf8_text(dl, f_bold, sub_size, ImVec2(menu_x + pad_x, sub_text_y), pal.accent, subtitle.c_str(), 0.0f, fb);
        } else {
            const float crumb_size = std::clamp(body_ref * 0.84f * 0.92f, 11.5f, 15.0f) * text_scale;
            const std::string leaf = compact_crumb_label(current_menu_id_, active_page_.subtitle);
            const char* sep = " > ";
            const float sep_w = f_body->CalcTextSizeA(crumb_size, FLT_MAX, 0.0f, sep).x;
            const ImVec2 leaf_sz = measure_utf8_text(f_bold, crumb_size, leaf.c_str(), 0.0f, fb);
            const float leaf_w = leaf_sz.x;

            // Build visible parent chain, collapsing leading ancestors to "..." if wider than available space.
            std::vector<std::string> parents;
            parents.reserve(nav_titles_.size());
            for (const auto& t : nav_titles_) {
                parents.push_back(global_menu_i18n().translate(t));
            }
            auto measure_parents = [&](const std::vector<std::string>& p_list) -> float {
                float w = 0.0f;
                for (const auto& s : p_list) {
                    w += measure_utf8_text(f_body, crumb_size, s.c_str(), 0.0f, fb).x + sep_w;
                }
                return w;
            };
            if (!parents.empty() && (measure_parents(parents) + leaf_w) > avail_sub_w) {
                parents[0] = "...";
                while (parents.size() > 1u && (measure_parents(parents) + leaf_w) > avail_sub_w) {
                    parents.erase(parents.begin() + 1);
                }
            }

            const float text_y = snap_px(sub_y + (sub_h - leaf_sz.y) * 0.5f);
            float cur_x = menu_x + pad_x;
            for (const auto& p_str : parents) {
                const float pw = measure_utf8_text(f_body, crumb_size, p_str.c_str(), 0.0f, fb).x;
                draw_utf8_text(dl, f_body, crumb_size, ImVec2(snap_px(cur_x), text_y),
                               IM_COL32(158, 174, 196, 215), p_str.c_str(), 0.0f, fb);
                cur_x += pw;
                dl->AddText(f_body, crumb_size, ImVec2(snap_px(cur_x), text_y),
                            IM_COL32(110, 128, 152, 180), sep);
                cur_x += sep_w;
            }
            draw_utf8_text(dl, f_bold, crumb_size, ImVec2(snap_px(cur_x), text_y), pal.accent, leaf.c_str(), 0.0f, fb);
        }
        dl->PopClipRect();

        if (!preview_status.empty()) {
            draw_utf8_text(dl, f_bold, sub_size, ImVec2(status_x, cnt_text_y),
                           settings_.live_hover_previews ? pal.accent : IM_COL32(158, 174, 196, 215),
                           preview_status.c_str(), 0.0f, fb);
        }
        dl->AddText(f_bold, sub_size, ImVec2(counter_x, cnt_text_y),
                    IM_COL32(240, 244, 248, 250), counter_buf);

        if (script_banner != nullptr) {
            dl->AddRectFilled(ImVec2(menu_x, banner_y), ImVec2(menu_x + menu_w, filter_y),
                              IM_COL32(69, 43, 16, 255));
            const float available_w = std::max(1.0f, menu_w - 2.0f * pad_x);
            const float text_w = measure_utf8_text(f_bold, body_size, script_banner, 0.0f, fb).x;
            const float banner_font = body_size * std::min(1.0f, available_w / std::max(1.0f, text_w));
            draw_utf8_text(dl, f_bold, banner_font, ImVec2(menu_x + pad_x, banner_y + (banner_h - banner_font) * 0.5f),
                           IM_COL32(255, 219, 152, 255), script_banner, 0.0f, fb);
        }

        // -----------------------------------------------------------------
        // 2b. Compact Interactive Filter / Text Prompt Bar
        // -----------------------------------------------------------------
        if (show_filter_bar) {
            const bool bar_active = text_input_active_ || filter_active_;
            const ImU32 bar_bg = scale_alpha(
                bar_active
                    ? IM_COL32(18, 28, 44, 248)
                    : IM_COL32(10, 15, 24, 242),
                bg_opacity);
            dl->AddRectFilled(
                ImVec2(menu_x, filter_y),
                ImVec2(menu_x + menu_w, filter_y + filter_h),
                bar_bg);
            if (bar_active) {
                dl->AddRectFilled(
                    ImVec2(menu_x, filter_y),
                    ImVec2(menu_x + 3.0f, filter_y + filter_h),
                    pal.accent);
                dl->AddLine(
                    ImVec2(menu_x, filter_y + filter_h - 1.0f),
                    ImVec2(menu_x + menu_w, filter_y + filter_h - 1.0f),
                    pal.accent, 1.0f);
            } else {
                dl->AddLine(
                    ImVec2(menu_x, filter_y + filter_h - 1.0f),
                    ImVec2(menu_x + menu_w, filter_y + filter_h - 1.0f),
                    IM_COL32(255, 255, 255, 20), 1.0f);
            }

            const float f_font_sz = std::clamp(body_ref * 0.82f, 12.5f, 15.5f) * text_scale;
            const std::string right_badge_str = global_menu_i18n().translate(
                key_capture_active_
                    ? "DEL / ESC"
                    : text_input_active_
                    ? "ENTER / ESC"
                    : (filter_active_
                        ? "ESC: CLEAR"
                        : (!filter_text_.empty() ? "ESC: CLEAR" : "/ or Ctrl+F")));
            const char* right_badge = right_badge_str.c_str();
            const ImVec2 badge_sz = measure_utf8_text(f_bold, f_font_sz * 0.88f, right_badge, 0.0f, fb);
            const float badge_x = snap_px(menu_x + menu_w - pad_x - badge_sz.x);
            const float badge_y = snap_px(filter_y + (filter_h - badge_sz.y) * 0.5f);
            const ImU32 badge_col = (bar_active || !filter_text_.empty())
                ? pal.accent
                : IM_COL32(148, 163, 184, 165);
            draw_utf8_text(dl, f_bold, f_font_sz * 0.88f, ImVec2(badge_x, badge_y), badge_col, right_badge, 0.0f, fb);

            std::string display_filter;
            ImU32 filter_col = IM_COL32(148, 163, 184, 185);
            if (key_capture_active_) {
                display_filter = text_input_prompt_ + ": " + key_capture_display_;
                filter_col = IM_COL32(244, 248, 255, 255);
            } else if (text_input_active_) {
                const bool caret_on = filter_blink_sec_ < 0.55f;
                const std::string prompt_lbl = text_input_prompt_.empty()
                    ? global_menu_i18n().translate("INPUT")
                    : text_input_prompt_;
                display_filter = prompt_lbl + ": " + text_input_text_ + (caret_on ? "_" : " ");
                filter_col = IM_COL32(244, 248, 255, 255);
            } else if (filter_active_) {
                const bool caret_on = filter_blink_sec_ < 0.55f;
                display_filter = global_menu_i18n().translate("FILTER: ") + filter_text_ + (caret_on ? "_" : " ");
                filter_col = IM_COL32(244, 248, 255, 255);
            } else if (!filter_text_.empty()) {
                display_filter = global_menu_i18n().translate("FILTER: ") + filter_text_;
                filter_col = pal.accent;
            } else {
                display_filter = global_menu_i18n().translate("Search catalog...");
            }

            const float clip_right = std::max(menu_x + pad_x + 40.0f, badge_x - 8.0f);
            const ImVec2 fsz = measure_utf8_text(f_body, f_font_sz, display_filter.c_str(), 0.0f, fb);
            const float fy = snap_px(filter_y + (filter_h - fsz.y) * 0.5f);
            dl->PushClipRect(ImVec2(menu_x + pad_x, filter_y), ImVec2(clip_right, filter_y + filter_h), true);
            draw_utf8_text(dl, bar_active ? f_bold : f_body, f_font_sz,
                           ImVec2(snap_px(menu_x + pad_x + (bar_active ? 2.0f : 0.0f)), fy),
                           filter_col, display_filter.c_str(), 0.0f, fb);
            dl->PopClipRect();
        }

        // -----------------------------------------------------------------
        // 3. Option Rows Background + Smooth Selection Bar + Scroll Bar
        // -----------------------------------------------------------------
        dl->AddRectFilledMultiColor(
            ImVec2(menu_x, list_y), ImVec2(menu_x + menu_w, list_y + list_h),
            scale_alpha(IM_COL32(15, 22, 34, 220), bg_opacity),
            scale_alpha(IM_COL32(15, 22, 34, 220), bg_opacity),
            scale_alpha(IM_COL32(10, 14, 22, 235), bg_opacity),
            scale_alpha(IM_COL32(10, 14, 22, 235), bg_opacity));

        if (total_rows <= 0) {
            const std::string empty_str = global_menu_i18n().translate(
                filter_text_.empty() ? "No items available" : "No matching items");
            const ImVec2 esz = measure_utf8_text(f_body, body_size, empty_str.c_str(), 0.0f, fb);
            draw_utf8_text(dl, f_body, body_size,
                           ImVec2(snap_px(menu_x + pad_x), snap_px(list_y + (row_h - esz.y) * 0.5f)),
                           IM_COL32(148, 163, 184, 200), empty_str.c_str(), 0.0f, fb);
        } else {
            // Subtle alternating row stripes for scanability
            for (int vis = 0; vis < visible_rows; ++vis) {
                if ((vis & 1) == 1) {
                    const float ry = list_y + static_cast<float>(vis) * row_h;
                    dl->AddRectFilled(
                        ImVec2(menu_x, ry), ImVec2(menu_x + menu_w, ry + row_h),
                        IM_COL32(255, 255, 255, 5));
                }
            }

            // Smooth exponential interpolation of selection highlight bar
            const int sel_vis = selected_index_ - scroll_offset_;
            const bool sel_in_view = (sel_vis >= 0 && sel_vis < visible_rows && is_selectable(selected_index_));
            if (sel_in_view) {
                const float target_y = list_y + static_cast<float>(sel_vis) * row_h;
                if (!std::isfinite(smooth_sel_y_) || smooth_sel_y_ < 0.0f || clamped_dt <= 0.0f ||
                    std::fabs(smooth_sel_y_ - target_y) > row_h * 6.0f) {
                    smooth_sel_y_ = target_y;
                } else {
                    const float lerp_t = 1.0f - std::exp(-24.0f * clamped_dt);
                    smooth_sel_y_ += (target_y - smooth_sel_y_) * lerp_t;
                    if (std::fabs(smooth_sel_y_ - target_y) < 0.35f) {
                        smooth_sel_y_ = target_y;
                    }
                }

                const float bar_y0 = snap_px(std::clamp(smooth_sel_y_, list_y, list_y + list_h - row_h));
                const float bar_y1 = bar_y0 + row_h;
                const float bar_x1 = has_scrollbar ? (menu_x + menu_w - 7.0f) : (menu_x + menu_w);

                dl->AddRectFilledMultiColor(
                    ImVec2(menu_x, bar_y0), ImVec2(bar_x1, bar_y1),
                    IM_COL32(244, 247, 252, 250), IM_COL32(244, 247, 252, 250),
                    IM_COL32(230, 236, 244, 248), IM_COL32(230, 236, 244, 248));
                const float edge_w = snap_px(std::clamp(4.0f * ui_scale, 3.0f, 7.0f));
                const float glow_w = snap_px(std::clamp(11.0f * ui_scale, edge_w + 4.0f, 18.0f));
                dl->AddRectFilled(
                    ImVec2(menu_x, bar_y0), ImVec2(menu_x + glow_w, bar_y1),
                    scale_alpha(pal.accent, 0.20f));
                dl->AddRectFilled(
                    ImVec2(menu_x, bar_y0), ImVec2(menu_x + edge_w, bar_y1),
                    pal.accent);
                dl->AddLine(ImVec2(menu_x, bar_y0), ImVec2(bar_x1, bar_y0),
                            scale_alpha(pal.accent, 0.42f), 1.0f);
                dl->AddLine(ImVec2(menu_x, bar_y1 - 1.0f), ImVec2(bar_x1, bar_y1 - 1.0f),
                            scale_alpha(pal.accent, 0.26f), 1.0f);
            }

            const float scroll_reserve = has_scrollbar ? 7.0f : 0.0f;

            // Draw individual rows
            for (int vis = 0; vis < visible_rows; ++vis) {
                const int idx = scroll_offset_ + vis;
                if (idx < 0 || idx >= total_rows) {
                    break;
                }

                const int raw_idx = filtered_indices_[static_cast<std::size_t>(idx)];
                if (raw_idx < 0 || raw_idx >= static_cast<int>(active_page_.rows.size())) {
                    continue;
                }
                const MenuRow& row = active_page_.rows[static_cast<std::size_t>(raw_idx)];
                const float ry0 = list_y + static_cast<float>(vis) * row_h;
                const float ry1 = ry0 + row_h;
                const float rcy = ry0 + row_h * 0.5f;
                const bool is_sel = (idx == selected_index_) && is_selectable(idx);

                if (row.kind == RowKind::SectionHeader) {
                    dl->AddRectFilled(
                        ImVec2(menu_x, ry0), ImVec2(menu_x + menu_w - scroll_reserve, ry1),
                        IM_COL32(0, 0, 0, 72));
                    const std::string hdr = to_upper_latin(row.label);
                    const float hdr_size = std::clamp(body_ref * 0.78f, 11.5f, 14.5f) * text_scale;
                    const ImVec2 hsz = measure_utf8_text(f_bold, hdr_size, hdr.c_str(), 0.0f, fb);
                    const float hy = snap_px(rcy - hsz.y * 0.5f);
                    draw_utf8_text(dl, f_bold, hdr_size, ImVec2(menu_x + pad_x, hy), pal.accent, hdr.c_str(), 0.0f, fb);
                    const float line_x0 = menu_x + pad_x + hsz.x + 8.0f;
                    const float line_x1 = menu_x + menu_w - pad_x - scroll_reserve;
                    if (line_x0 < line_x1) {
                        dl->AddLine(
                            ImVec2(line_x0, snap_px(rcy)),
                            ImVec2(line_x1, snap_px(rcy)),
                            pal.accent_dim, 1.0f);
                    }
                    continue;
                }

                // Determine right-hand reserved width so label never overlaps right control.
                float right_reserve = 12.0f * ui_scale + scroll_reserve;
                // A dot marks a toggle that is switched on at every start.
                const bool default_on = can_pin_row(row) && startup_is_pinned_ && startup_is_pinned_(row.id);
                const float default_dot_w = default_on ? 11.0f * text_scale : 0.0f;
                std::string value_str;
                switch (row.kind) {
                    case RowKind::Submenu:
                        right_reserve = 28.0f * ui_scale + scroll_reserve;
                        if (!row.right_text.empty()) {
                            right_reserve += measure_utf8_text(f_body, body_size * 0.86f, row.right_text.c_str(), 0.0f, fb).x + 10.0f * ui_scale;
                        }
                        break;
                    case RowKind::Toggle:
                        right_reserve = 52.0f * text_scale + default_dot_w + scroll_reserve;
                        if (!row.right_text.empty()) {
                            right_reserve += measure_utf8_text(f_body, body_size * 0.86f, row.right_text.c_str(), 0.0f, fb).x + 10.0f * ui_scale;
                        }
                        break;
                    case RowKind::IntSlider:
                        value_str = row.right_text.empty() ? std::to_string(row.int_val) : row.right_text;
                        right_reserve = measure_utf8_text(f_body, body_size, value_str.c_str(), 0.0f, fb).x + 36.0f * ui_scale + scroll_reserve;
                        break;
                    case RowKind::FloatSlider:
                        value_str = format_float_value(row);
                        right_reserve = measure_utf8_text(f_body, body_size, value_str.c_str(), 0.0f, fb).x + 36.0f * ui_scale + scroll_reserve;
                        break;
                    case RowKind::Choice: {
                        if (!row.choices.empty()) {
                            const int ci = std::clamp(row.choice_index, 0, static_cast<int>(row.choices.size()) - 1);
                            value_str = row.choices[static_cast<std::size_t>(ci)];
                        } else {
                            value_str = row.right_text;
                        }
                        right_reserve = measure_utf8_text(f_body, body_size, value_str.c_str(), 0.0f, fb).x + 36.0f * ui_scale + scroll_reserve;
                        break;
                    }
                    case RowKind::Action:
                    case RowKind::SearchTrigger:
                        if (!row.right_text.empty()) {
                            right_reserve = measure_utf8_text(f_body, body_size, row.right_text.c_str(), 0.0f, fb).x + 18.0f * ui_scale + scroll_reserve;
                        }
                        break;
                    case RowKind::TextInput: {
                        const std::string hint_str_ti = row.right_text.empty()
                            ? global_menu_i18n().translate("TYPE...")
                            : row.right_text;
                        right_reserve = measure_utf8_text(f_bold, body_size * 0.86f, hint_str_ti.c_str(), 0.0f, fb).x + 18.0f * ui_scale + scroll_reserve;
                        break;
                    }
                    case RowKind::SectionHeader:
                    default:
                        break;
                }

                const ImU32 text_col = is_sel ? IM_COL32(11, 14, 20, 255) : IM_COL32(238, 242, 247, 245);
                ImFont* row_font = is_sel ? f_bold : f_body;
                std::string label_scratch;
                const char* row_label_cstr = resolve_display_text(row.label, row_font, label_scratch);
                const ImVec2 lsz = measure_utf8_text(row_font, body_size, row_label_cstr, 0.0f, fb);
                float lx = menu_x + pad_x + (is_sel ? 2.0f : 0.0f);
                if (row.starred) {
                    const float star_r = std::clamp(body_ref * 0.34f, 4.5f, 6.4f) * text_scale;
                    const ImU32 star_col = is_sel ? IM_COL32(204, 138, 0, 255) : IM_COL32(255, 206, 68, 255);
                    draw_filled_star(dl, lx + star_r, rcy, star_r, star_col);
                    lx += star_r * 2.0f + 6.0f;
                }

                const float ly = snap_px(rcy - lsz.y * 0.5f);
                const float label_clip_max = std::max(lx + 40.0f, menu_x + menu_w - pad_x - right_reserve);

                dl->PushClipRect(ImVec2(menu_x, ry0), ImVec2(label_clip_max, ry1), true);
                draw_utf8_text(dl, row_font, body_size, ImVec2(lx, ly), text_col, row_label_cstr, 0.0f, fb);
                dl->PopClipRect();

                const float right_edge = menu_x + menu_w - pad_x - scroll_reserve;
                switch (row.kind) {
                    case RowKind::Submenu: {
                        if (!row.right_text.empty()) {
                            const float rsz_font = body_size * 0.86f;
                            const ImVec2 rsz = measure_utf8_text(f_body, rsz_font, row.right_text.c_str(), 0.0f, fb);
                            const ImU32 rcol = is_sel ? IM_COL32(42, 52, 68, 225) : IM_COL32(158, 174, 198, 215);
                            draw_utf8_text(dl, f_body, rsz_font,
                                           ImVec2(snap_px(right_edge - 16.0f * ui_scale - rsz.x),
                                                  snap_px(rcy - rsz.y * 0.5f)),
                                           rcol, row.right_text.c_str(), 0.0f, fb);
                        }
                        const ImU32 chev_col = is_sel ? IM_COL32(11, 14, 20, 235) : IM_COL32(205, 218, 236, 215);
                        draw_double_chevron_right(dl, right_edge, rcy, 10.0f * ui_scale, chev_col);
                        break;
                    }
                    case RowKind::Toggle: {
                        const float pill_w_est = std::clamp(body_size * 2.55f, 38.0f * text_scale, 48.0f * text_scale);
                        if (default_on) {
                            dl->AddCircleFilled(ImVec2(right_edge - pill_w_est - 6.0f * text_scale, rcy), 3.0f * text_scale,
                                                is_sel ? pal.accent_sel : pal.accent);
                        }
                        if (!row.right_text.empty()) {
                            const float rsz_font = body_size * 0.86f;
                            const ImVec2 rsz = measure_utf8_text(f_body, rsz_font, row.right_text.c_str(), 0.0f, fb);
                            const ImU32 rcol = is_sel ? IM_COL32(42, 52, 68, 225) : IM_COL32(158, 174, 198, 215);
                            draw_utf8_text(dl, f_body, rsz_font,
                                           ImVec2(snap_px(right_edge - pill_w_est - default_dot_w - 8.0f * ui_scale - rsz.x),
                                                  snap_px(rcy - rsz.y * 0.5f)),
                                           rcol, row.right_text.c_str(), 0.0f, fb);
                        }
                        draw_toggle_pill(dl, f_bold, body_size, right_edge, rcy, row.bool_val, is_sel, pal, text_scale, fb);
                        break;
                    }
                    case RowKind::IntSlider:
                    case RowKind::FloatSlider:
                    case RowKind::Choice:
                        draw_slider_value(dl, row_font, body_size, right_edge, rcy, value_str, is_sel, pal, fb);
                        break;
                    case RowKind::Action:
                    case RowKind::SearchTrigger:
                        if (!row.right_text.empty()) {
                            const ImVec2 rsz = measure_utf8_text(f_body, body_size * 0.90f, row.right_text.c_str(), 0.0f, fb);
                            const ImU32 rcol = is_sel ? IM_COL32(36, 44, 58, 235) : IM_COL32(168, 182, 204, 220);
                            draw_utf8_text(dl, f_body, body_size * 0.90f,
                                           ImVec2(snap_px(right_edge - rsz.x), snap_px(rcy - rsz.y * 0.5f)),
                                           rcol, row.right_text.c_str(), 0.0f, fb);
                        }
                        break;
                    case RowKind::TextInput: {
                        const std::string hint_ti = row.right_text.empty()
                            ? global_menu_i18n().translate("TYPE...")
                            : row.right_text;
                        const ImVec2 rsz = measure_utf8_text(f_bold, body_size * 0.86f, hint_ti.c_str(), 0.0f, fb);
                        const ImU32 rcol = is_sel ? IM_COL32(20, 28, 40, 235) : pal.accent;
                        draw_utf8_text(dl, f_bold, body_size * 0.86f,
                                       ImVec2(snap_px(right_edge - rsz.x), snap_px(rcy - rsz.y * 0.5f)),
                                       rcol, hint_ti.c_str(), 0.0f, fb);
                        break;
                    }
                    case RowKind::SectionHeader:
                    default:
                        break;
                }
            }

            // Smooth vertical scrollbar track & exponentially smoothed thumb
            if (has_scrollbar) {
                const int max_scroll = std::max(1, total_rows - kMaxVisibleRows);
                const float target_frac = std::clamp(
                    static_cast<float>(scroll_offset_) / static_cast<float>(max_scroll), 0.0f, 1.0f);
                if (!std::isfinite(smooth_scroll_frac_) || smooth_scroll_frac_ < 0.0f || clamped_dt <= 0.0f) {
                    smooth_scroll_frac_ = target_frac;
                } else {
                    const float lerp_t = 1.0f - std::exp(-20.0f * clamped_dt);
                    smooth_scroll_frac_ += (target_frac - smooth_scroll_frac_) * lerp_t;
                    if (std::fabs(smooth_scroll_frac_ - target_frac) < 0.002f) {
                        smooth_scroll_frac_ = target_frac;
                    }
                }

                const float track_w = 3.0f;
                const float track_x1 = menu_x + menu_w - 2.5f;
                const float track_x0 = track_x1 - track_w;
                const float track_y0 = list_y + 4.0f;
                const float track_y1 = list_y + list_h - 4.0f;
                const float track_h = std::max(8.0f, track_y1 - track_y0);

                dl->AddRectFilled(
                    ImVec2(track_x0, track_y0), ImVec2(track_x1, track_y1),
                    IM_COL32(255, 255, 255, 22), 1.5f);

                const float ratio = static_cast<float>(visible_rows) / static_cast<float>(total_rows);
                const float thumb_h = std::clamp(track_h * ratio, 18.0f, track_h);
                const float thumb_y0 = snap_px(track_y0 + (track_h - thumb_h) * std::clamp(smooth_scroll_frac_, 0.0f, 1.0f));
                const float thumb_y1 = std::min(track_y1, thumb_y0 + thumb_h);

                dl->AddRectFilled(
                    ImVec2(track_x0, thumb_y0), ImVec2(track_x1, thumb_y1),
                    pal.accent, 1.5f);
            } else {
                smooth_scroll_frac_ = -1.0f;
            }
        }

        // -----------------------------------------------------------------
        // 4. Bottom Chevron Footer Bar
        // -----------------------------------------------------------------
        dl->AddRectFilledMultiColor(
            ImVec2(menu_x, footer_y),
            ImVec2(menu_x + menu_w, footer_y + footer_h),
            scale_alpha(imu(tone.footer_top), bg_opacity),
            scale_alpha(imu(tone.footer_top), bg_opacity),
            scale_alpha(imu(tone.footer_bot), bg_opacity),
            scale_alpha(imu(tone.footer_bot), bg_opacity));
        dl->AddRectFilled(
            ImVec2(menu_x, footer_y),
            ImVec2(menu_x + menu_w, footer_y + snap_px(std::clamp(2.0f * ui_scale, 2.0f, 3.0f))),
            pal.accent);

        const bool can_scroll_up = (scroll_offset_ > 0) || (selectable_total > 1);
        const bool can_scroll_dn = (scroll_offset_ + visible_rows < total_rows) || (selectable_total > 1);
        const ImU32 up_col = can_scroll_up ? IM_COL32(236, 242, 250, 235) : IM_COL32(140, 154, 174, 90);
        const ImU32 dn_col = can_scroll_dn ? IM_COL32(236, 242, 250, 235) : IM_COL32(140, 154, 174, 90);
        draw_up_down_chevrons(dl, snap_px(menu_x + menu_w * 0.5f), snap_px(footer_y + footer_h * 0.5f),
                              up_col, dn_col);

        const float foot_size = std::clamp(body_ref * 0.78f, 11.5f, 14.5f) * text_scale;
        const ImVec2 fcnt_sz = f_bold->CalcTextSizeA(foot_size, FLT_MAX, 0.0f, counter_buf);
        dl->AddText(f_bold, foot_size,
                    ImVec2(snap_px(menu_x + menu_w - pad_x - fcnt_sz.x),
                           snap_px(footer_y + (footer_h - fcnt_sz.y) * 0.5f)),
                    IM_COL32(198, 210, 226, 215), counter_buf);

        if (!nav_stack_.empty()) {
            const std::string back_hint_str = footer_back_hint();
            const ImVec2 bsz = measure_utf8_text(f_body, foot_size, back_hint_str.c_str(), 0.0f, fb);
            draw_utf8_text(dl, f_body, foot_size,
                           ImVec2(menu_x + pad_x, snap_px(footer_y + (footer_h - bsz.y) * 0.5f)),
                           IM_COL32(150, 166, 188, 185), back_hint_str.c_str(), 0.0f, fb);
        }

        // Crisp 1px outer frame around main menu column
        dl->AddRect(
            ImVec2(menu_x, menu_y),
            ImVec2(menu_x + menu_w, footer_y + footer_h),
            IM_COL32(255, 255, 255, 22), 0.0f, ImDrawFlags_None, 1.0f);

        // -----------------------------------------------------------------
        // 5. Separate Description Footer Box (5px vertical gap)
        // -----------------------------------------------------------------
        std::string desc_text;
        if (const MenuRow* sel = selected_row()) {
            desc_text = sel->description;
        }
        if (const std::string pin_hint = startup_pin_hint(); !pin_hint.empty()) {
            desc_text += (desc_text.empty() ? "" : "\n") + pin_hint;
        }
        std::string desc_scratch;
        const char* desc_cstr = desc_text.empty() ? "" : resolve_display_text(desc_text, f_body, desc_scratch);
        constexpr int kLargePageHintMinRows = 24;
        const bool show_fast_scroll_hint = (selectable_total > kLargePageHintMinRows);
        const std::string hint_buf = footer_nav_hint(show_fast_scroll_hint);
        const char* hint_str = hint_buf.c_str();

        const float desc_y = footer_y + footer_h + snap_px(5.0f * ui_scale);
        const float wrap_w = std::max(60.0f, menu_w - pad_x * 2.0f);
        const float desc_font_size = std::clamp(body_ref * 0.88f, 11.0f, 25.0f) * text_scale;
        const float hint_font_size = std::clamp(body_ref * 0.72f, 9.5f, 20.5f) * text_scale;

        const ImVec2 desc_sz = desc_text.empty()
            ? ImVec2(0.0f, 0.0f)
            : measure_utf8_text(f_body, desc_font_size, desc_cstr, wrap_w, fb);
        const ImVec2 hint_sz = measure_utf8_text(f_body, hint_font_size, hint_str, wrap_w, fb);

        const float top_pad = snap_px(9.0f * ui_scale);
        const float bot_pad = snap_px(7.0f * ui_scale);
        const float mid_gap = desc_text.empty() ? 0.0f : snap_px(7.0f * ui_scale);
        const float desc_h = snap_px(top_pad + desc_sz.y + mid_gap + (desc_text.empty() ? 0.0f : snap_px(6.0f * ui_scale)) + hint_sz.y + bot_pad);

        draw_drop_shadow(dl, ImVec2(menu_x, desc_y), ImVec2(menu_x + menu_w, desc_y + desc_h));
        dl->AddRectFilledMultiColor(
            ImVec2(menu_x, desc_y), ImVec2(menu_x + menu_w, desc_y + desc_h),
            scale_alpha(IM_COL32(13, 19, 30, 232), bg_opacity),
            scale_alpha(IM_COL32(13, 19, 30, 232), bg_opacity),
            scale_alpha(IM_COL32(8, 12, 20, 242), bg_opacity),
            scale_alpha(IM_COL32(8, 12, 20, 242), bg_opacity));
        dl->AddRect(
            ImVec2(menu_x, desc_y), ImVec2(menu_x + menu_w, desc_y + desc_h),
            IM_COL32(255, 255, 255, 20), 0.0f, ImDrawFlags_None, 1.0f);

        // Crisp 2px top theme hairline
        dl->AddRectFilled(
            ImVec2(menu_x, desc_y), ImVec2(menu_x + menu_w, desc_y + 2.0f),
            pal.accent);

        float cur_y = desc_y + top_pad;
        if (!desc_text.empty()) {
            draw_utf8_text(dl, f_body, desc_font_size, ImVec2(menu_x + pad_x, snap_px(cur_y)),
                           IM_COL32(226, 233, 244, 242), desc_cstr, wrap_w, fb);
            cur_y += desc_sz.y + mid_gap;
            dl->AddLine(
                ImVec2(menu_x + pad_x, snap_px(cur_y)),
                ImVec2(menu_x + menu_w - pad_x, snap_px(cur_y)),
                IM_COL32(255, 255, 255, 20), 1.0f);
            cur_y += snap_px(6.0f * ui_scale);
        }

        draw_utf8_text(dl, f_body, hint_font_size, ImVec2(menu_x + pad_x, snap_px(cur_y)),
                       IM_COL32(148, 163, 184, 215), hint_str, wrap_w, fb);

        const float exact_h = std::clamp((desc_y + desc_h) - menu_y, 16.0f, std::max(16.0f, screen_h - menu_y));
        const float exact_w = std::clamp(menu_w, 16.0f, std::max(16.0f, screen_w - menu_x));
        last_menu_bounds_ = MenuPanelBounds{menu_x, menu_y, exact_w, exact_h};
        // The filtered selection is authoritative. Never display the previous
        // row's image while the current picture is still loading.
        const MenuRow* selected = selected_row();
        const bool suppress_stock_fallback_on_3d_preset =
            settings_.live_hover_previews && selected &&
            selected->hover_preview.kind == HoverPreviewKind::Vehicle &&
            selected->hover_preview.variant != 0u &&
            selected->picture.badge != nullptr;
        if (settings_.picture_previews && !text_input_active_ && selected &&
            !suppress_stock_fallback_on_3d_preset &&
            (selected->picture.key || selected->picture.style == art::Style::Paint)) {
            const auto& pic = selected->picture;
            const float gap = snap_px(12.0f * ui_scale);
            const float left_space = menu_x - 2.0f * gap;
            const float right_space = screen_w - menu_x - menu_w - 2.0f * gap;
            const bool left = right_space < menu_w && left_space > right_space;
            const float pw = std::floor(std::min(menu_w, left ? left_space : right_space));
            const float ph = std::floor(pw * 0.5f);
            const float px = snap_px(left ? menu_x - gap - pw : menu_x + menu_w + gap);
            const float bar_h = snap_px(std::max(row_h, body_size * 1.6f));
            const float py = menu_y;
            const float iy = py + bar_h;
            if (pw >= 165.0f * ui_scale && iy + ph + gap <= screen_h) {
                bool drawn = false;
                if (pic.style == art::Style::Paint) {
                    const float split = snap_px(px + pw * 0.63f);
                    dl->AddRectFilled({px, iy}, {split, iy + ph}, pic.primary);
                    dl->AddRectFilled({split, iy}, {px + pw, iy + ph}, pic.secondary);
                    dl->AddLine({split, iy}, {split, iy + ph}, IM_COL32(0, 0, 0, 120), 1.0f);
                    drawn = true;
                } else if (draw_picture) {
                    drawn = draw_picture(pic, px, iy, pw, ph);
                }
                if (drawn) {
                    dl->AddRectFilledMultiColor({px, py}, {px + pw, iy},
                        pal.header_tl, pal.header_tr, pal.header_br, pal.header_bl);
                    dl->AddRectFilled({px, iy - 2.0f}, {px + pw, iy}, pal.accent);
                    const float pad = std::min(pad_x, 12.0f * ui_scale);
                    float right_edge = px + pw - pad;
                    if (pic.badge) {
                        const std::string badge_tr = global_menu_i18n().translate(pic.badge);
                        const float fs = std::min(sub_size, bar_h * .39f);
                        const auto z = measure_utf8_text(f_bold, fs, badge_tr.c_str(), 0.0f, fb);
                        if (z.x < pw * .46f) {
                            const float by = snap_px(py + (bar_h - z.y) * .5f);
                            dl->AddRectFilled({right_edge-z.x-5, by-2}, {right_edge+5, by+z.y+2}, IM_COL32(0,0,0,104), 3);
                            draw_utf8_text(dl, f_bold, fs, {right_edge-z.x, by}, pal.accent, badge_tr.c_str(), 0.0f, fb);
                            right_edge -= z.x + pad + 6;
                        }
                    }
                    const float room = right_edge - px - pad;
                    const auto& label = selected->label;
                    float fs = std::min(body_size, bar_h * .52f);
                    float tw = measure_utf8_text(f_bold, fs, label.c_str(), 0.f, fb).x;
                    if (tw > room) fs = std::max(fs * .70f, fs * room / tw);
                    dl->PushClipRect({px + pad, py}, {right_edge, iy}, true);
                    draw_utf8_text(dl, f_bold, fs, {px + pad, snap_px(py + (bar_h-fs)*.5f)},
                                   IM_COL32_WHITE, label.c_str(), 0.f, fb);
                    dl->PopClipRect();
                    dl->AddRect({px,py}, {px+pw,iy+ph}, IM_COL32(255,255,255,48));
                    // Wine's compact overlay window must contain both panels.
                    const float x0 = std::min(menu_x, px);
                    last_menu_bounds_ = MenuPanelBounds{x0, menu_y, std::max(menu_x+exact_w, px+pw)-x0,
                                                         std::max(exact_h,bar_h+ph)};
                }
            }
        }
        last_bounds_screen_w_ = screen_w;
        last_bounds_screen_h_ = screen_h;
    } else {
        last_menu_bounds_ = {};
        last_bounds_screen_w_ = 0.0f;
        last_bounds_screen_h_ = 0.0f;
    }

    // Live toast notification pill (bottom-center, smooth fade-out).
    draw_toast(dl, screen_w, screen_h, f_body, toast_copy, toast_rem, pal, hud_scale, fb);
    if (hud.save_warning != SaveWarning::none) {
        auto warning_palette = pal;
        warning_palette.accent = IM_COL32(255, 180, 62, 255);
        // Save-safety wording stays built in: locale packs must not be able to
        // drop the "restore your protagonist before saving" instruction.
        const std::string warning = global_menu_i18n().translate_builtin(
            hud.save_warning == SaveWarning::save_submitted
                ? "Story save submitted while disguised. Restore your protagonist before saving again."
                : "NPC disguise active. Restore your original protagonist before saving.");
        const double opacity = hud.save_warning_opacity_sec > 0.0 ? hud.save_warning_opacity_sec : 1.0;
        draw_toast(dl, screen_w, screen_h, f_body, warning, opacity, warning_palette, hud_scale, fb, true,
                   settings_.show_telemetry_hud, settings_.show_perf_hud);
    }
    if (!hud.animal_hint.empty()) {
        const std::string hint = global_menu_i18n().translate(hud.animal_hint);
        draw_toast(dl, screen_w, screen_h, f_body, hint, 1.0, pal, hud_scale, fb,
                   hud.save_warning == SaveWarning::none,
                   settings_.show_telemetry_hud, settings_.show_perf_hud);
    }
}

namespace {

std::string_view trim_ini_sv(std::string_view sv) noexcept {
    while (!sv.empty() && (sv.front() == ' ' || sv.front() == '\t' || sv.front() == '\r' || sv.front() == '\n')) {
        sv.remove_prefix(1);
    }
    while (!sv.empty() && (sv.back() == ' ' || sv.back() == '\t' || sv.back() == '\r' || sv.back() == '\n')) {
        sv.remove_suffix(1);
    }
    return sv;
}

bool eq_icase_ascii(std::string_view a, std::string_view b) noexcept {
    if (a.size() != b.size()) {
        return false;
    }
    for (std::size_t i = 0; i < a.size(); ++i) {
        const auto ca = static_cast<unsigned char>(a[i]);
        const auto cb = static_cast<unsigned char>(b[i]);
        const unsigned char la = (ca >= 'A' && ca <= 'Z') ? static_cast<unsigned char>(ca + 32u) : ca;
        const unsigned char lb = (cb >= 'A' && cb <= 'Z') ? static_cast<unsigned char>(cb + 32u) : cb;
        if (la != lb) {
            return false;
        }
    }
    return true;
}

} // namespace

MenuWindowIni parse_menu_window_ini(std::string_view text) noexcept {
    MenuWindowIni out{};
    bool in_vise = true;
    std::size_t pos = 0;
    while (pos < text.size()) {
        const std::size_t nl = text.find('\n', pos);
        std::string_view line = (nl == std::string_view::npos) ? text.substr(pos) : text.substr(pos, nl - pos);
        pos = (nl == std::string_view::npos) ? text.size() : nl + 1u;
        const std::size_t comment = line.find_first_of(";#");
        if (comment != std::string_view::npos) {
            line = line.substr(0, comment);
        }
        line = trim_ini_sv(line);
        if (line.empty()) {
            continue;
        }
        if (line.front() == '[' && line.back() == ']') {
            in_vise = eq_icase_ascii(trim_ini_sv(line.substr(1, line.size() - 2u)), "vise");
            continue;
        }
        if (!in_vise) {
            continue;
        }
        const std::size_t eq = line.find('=');
        if (eq == std::string_view::npos) {
            continue;
        }
        const std::string_view key = trim_ini_sv(line.substr(0, eq));
        const std::string_view val = trim_ini_sv(line.substr(eq + 1u));
        if (eq_icase_ascii(key, "enable_overlay")) {
            if (eq_icase_ascii(val, "false") || eq_icase_ascii(val, "0") || eq_icase_ascii(val, "no") ||
                eq_icase_ascii(val, "off")) {
                out.enable_overlay = false;
            } else if (eq_icase_ascii(val, "true") || eq_icase_ascii(val, "1") || eq_icase_ascii(val, "yes") ||
                       eq_icase_ascii(val, "on")) {
                out.enable_overlay = true;
            }
        } else if (eq_icase_ascii(key, "menu_window")) {
            out.menu_window_hidden = eq_icase_ascii(val, "hidden") || eq_icase_ascii(val, "off") ||
                                     eq_icase_ascii(val, "none");
        }
    }
    return out;
}

bool overlay_popup_suppressed(bool running_under_wine, MenuWindowIni ini) noexcept {
    return ini.menu_window_hidden || (running_under_wine && !ini.enable_overlay);
}

bool overlay_hwnd_should_show(bool menu_open,
                              bool any_content,
                              bool graphics_ready,
                              bool hwnd_fallback,
                              bool popup_suppressed) noexcept {
    if (menu_open) {
        return true;
    }
    if (popup_suppressed || hwnd_fallback) {
        return false;
    }
    return graphics_ready && any_content;
}

std::uint32_t overlay_window_ex_style(bool use_noredirection_bitmap) noexcept {
    // WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW
    std::uint32_t style = 0x00080000u | 0x00000020u | 0x08000000u | 0x00000008u | 0x00000080u;
    if (use_noredirection_bitmap) {
        style |= 0x00200000u; // WS_EX_NOREDIRECTIONBITMAP
    }
    return style;
}

int overlay_startup_show_command() noexcept {
    return 0; // SW_HIDE
}

} // namespace vise_menu
