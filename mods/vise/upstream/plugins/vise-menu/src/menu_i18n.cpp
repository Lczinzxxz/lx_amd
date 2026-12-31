#include "menu_i18n.hpp"
#include "ped_catalog_data.hpp"
#include "wardrobe_catalog_data.hpp"
#include <charconv>
#include <cstdint>

#include <algorithm>
#include <array>
#include <cctype>
#include <cstdlib>
#include <fstream>
#include <span>
#include <system_error>
#include <utility>

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>
#else
#include "vise_menu_platform.hpp"
#endif

namespace vise_menu {

namespace {

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
void i18n_module_anchor() noexcept {}

std::filesystem::path query_self_module_dir() {
    HMODULE self_mod = nullptr;
    if (::GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            reinterpret_cast<LPCWSTR>(&i18n_module_anchor),
            &self_mod) == 0 ||
        self_mod == nullptr) {
        return {};
    }
    std::wstring buf(512u, L'\0');
    for (;;) {
        const DWORD copied = ::GetModuleFileNameW(self_mod, buf.data(), static_cast<DWORD>(buf.size()));
        if (copied == 0u) {
            return {};
        }
        if (copied < buf.size() - 1u) {
            buf.resize(copied);
            return std::filesystem::path(std::move(buf)).parent_path();
        }
        if (buf.size() >= 32768u) {
            return {};
        }
        buf.resize(buf.size() * 2u);
    }
}
#endif

bool is_safe_locale_file(const std::filesystem::path& p) noexcept {
    if (p.empty()) {
        return false;
    }
    for (const auto& part : p) {
        if (part == L"..") {
            return false;
        }
    }
    std::error_code ec;
    const auto st = std::filesystem::symlink_status(p, ec);
    return !ec && !std::filesystem::is_symlink(st) && std::filesystem::is_regular_file(st);
}

bool ensure_locales_dir(const std::filesystem::path& dir) {
    if (dir.empty()) {
        return false;
    }
    for (const auto& part : dir) {
        if (part == L"..") {
            return false;
        }
    }
    std::error_code ec;
    auto st = std::filesystem::symlink_status(dir, ec);
    if (st.type() == std::filesystem::file_type::not_found) {
        std::filesystem::create_directories(dir, ec);
        st = std::filesystem::symlink_status(dir, ec);
    }
    return !ec && std::filesystem::is_directory(st);
}

int hex_digit_value(char c) noexcept {
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'f') return 10 + (c - 'a');
    if (c >= 'A' && c <= 'F') return 10 + (c - 'A');
    return -1;
}

bool parse_hex4(std::string_view s, std::size_t pos, std::uint32_t& out) noexcept {
    if (pos + 4u > s.size()) {
        return false;
    }
    std::uint32_t val = 0u;
    for (std::size_t i = 0u; i < 4u; ++i) {
        const int d = hex_digit_value(s[pos + i]);
        if (d < 0) {
            return false;
        }
        val = (val << 4u) | static_cast<std::uint32_t>(d);
    }
    out = val;
    return true;
}

void skip_ws(std::string_view s, std::size_t& pos) noexcept {
    while (pos < s.size() && std::isspace(static_cast<unsigned char>(s[pos]))) {
        ++pos;
    }
}

bool parse_json_utf8_string(std::string_view s, std::size_t& pos, std::string& out) {
    if (pos >= s.size() || s[pos] != '"') {
        return false;
    }
    ++pos;
    std::string res;
    while (pos < s.size()) {
        const char ch = s[pos++];
        if (ch == '"') {
            if (!is_valid_utf8(res)) {
                return false;
            }
            out = std::move(res);
            return true;
        }
        if (static_cast<unsigned char>(ch) < 0x20u) {
            return false;
        }
        if (ch == '\\') {
            if (pos >= s.size()) {
                return false;
            }
            const char esc = s[pos++];
            switch (esc) {
                case '"':  res.push_back('"');  break;
                case '\\': res.push_back('\\'); break;
                case '/':  res.push_back('/');  break;
                case 'b':  res.push_back('\b'); break;
                case 'f':  res.push_back('\f'); break;
                case 'n':  res.push_back('\n'); break;
                case 'r':  res.push_back('\r'); break;
                case 't':  res.push_back('\t'); break;
                case 'u': {
                    std::uint32_t u1 = 0u;
                    if (!parse_hex4(s, pos, u1)) {
                        return false;
                    }
                    pos += 4u;
                    if (u1 >= 0xD800u && u1 <= 0xDBFFu) {
                        if (pos + 6u > s.size() || s[pos] != '\\' || s[pos + 1u] != 'u') {
                            return false;
                        }
                        std::uint32_t u2 = 0u;
                        if (!parse_hex4(s, pos + 2u, u2) || u2 < 0xDC00u || u2 > 0xDFFFu) {
                            return false;
                        }
                        pos += 6u;
                        const std::uint32_t cp =
                            0x10000u + (((u1 - 0xD800u) << 10u) | (u2 - 0xDC00u));
                        append_utf8_codepoint(res, cp);
                    } else if (u1 >= 0xDC00u && u1 <= 0xDFFFu) {
                        return false;
                    } else {
                        append_utf8_codepoint(res, u1);
                    }
                    break;
                }
                default:
                    return false;
            }
        } else {
            res.push_back(ch);
        }
    }
    return false;
}

bool skip_json_value(std::string_view s, std::size_t& pos) {
    skip_ws(s, pos);
    if (pos >= s.size()) {
        return false;
    }
    const char ch = s[pos];
    if (ch == '"') {
        std::string ignored;
        return parse_json_utf8_string(s, pos, ignored);
    }
    if (ch == '{' || ch == '[') {
        const char open_c = ch;
        const char close_c = (ch == '{') ? '}' : ']';
        int depth = 0;
        bool in_str = false;
        while (pos < s.size()) {
            const char c = s[pos++];
            if (in_str) {
                if (c == '\\') {
                    if (pos >= s.size()) return false;
                    ++pos;
                } else if (c == '"') {
                    in_str = false;
                }
            } else {
                if (c == '"') {
                    in_str = true;
                } else if (c == open_c) {
                    ++depth;
                } else if (c == close_c) {
                    --depth;
                    if (depth == 0) {
                        return true;
                    }
                }
            }
        }
        return false;
    }
    while (pos < s.size() && s[pos] != ',' && s[pos] != '}' && s[pos] != ']' &&
           !std::isspace(static_cast<unsigned char>(s[pos]))) {
        ++pos;
    }
    return true;
}

std::string default_display_name_for_code(std::string_view code) {
    if (code == "en")    return "English";
    if (code == "zh-CN") return "简体中文";
    if (code == "zh-TW") return "繁體中文";
    if (code == "ja")    return "日本語";
    if (code == "ko")    return "한국어";
    if (code == "fr")    return "Français";
    if (code == "de")    return "Deutsch";
    if (code == "es")    return "Español";
    if (code == "ru")    return "Русский";
    if (code == "pt-BR") return "Português (BR)";
    if (code == "it")    return "Italiano";
    if (code == "pl")    return "Polski";
    if (code == "tr")    return "Türkçe";
    if (code == "vi")    return "Tiếng Việt";
    return std::string(code);
}

// Complete, natural Simplified Chinese (zh-CN) translation table for vise-menu.
// Game proper nouns (vehicle models, peds, weapons, clothing items, Leonida landmarks)
// intentionally remain in English for immediate in-game recognition.
struct BuiltinEntry {
    std::string_view key;
    std::string_view value;
};

const std::unordered_map<std::string_view, std::string_view>& builtin_zh_cn_table() {
    static constexpr BuiltinEntry kBaseEntries[] = {
        // -----------------------------------------------------------------
        // Menu UI Chrome, Status Banners, Search, Footer & HUD
        // -----------------------------------------------------------------
        {"MAIN", "主菜单"},
        {"MAIN MENU", "主菜单"},
        {"ON", "开"},
        {"OFF", "关"},
        {"On", "开"},
        {"Off", "关"},
        {"None", "无"},
        {"BACK", "返回"},
        {"BACK (B)", "返回 (B)"},
        {"BACK (Circle)", "返回 (Circle)"},
        {"Search catalog...", "搜索目录..."},
        {"FILTER: ", "筛选: "},
        {"INPUT", "输入"},
        {"ESC: CLEAR", "ESC: 清除"},
        {"ENTER / ESC", "回车确认 / ESC 取消"},
        {"/ or Ctrl+F", "/ 或 Ctrl+F"},
        {"TYPE...", "输入..."},
        {"No items available", "暂无可用项目"},
        {"No matching items", "无匹配项"},
        {"Waiting for game script thread (actions inactive)", "正在等待游戏脚本线程（操作暂未生效）"},
        {"Game script thread paused (actions pending)", "游戏脚本线程已暂停（操作排队中）"},
        {"Type name or 0xHash | Enter: Confirm | Backspace: Del | Esc: Cancel", "输入名称或 0xHash | 回车确认 | 退格删除 | Esc 取消"},
        {"Type to filter | Up/Down | PgUp/PgDn: Fast | Enter: Select | Esc: Clear", "输入筛选 | 上下选择 | PgUp/PgDn 翻页 | 回车确认 | Esc 清除"},
        {"Type to filter | Up/Down/PgUp/PgDn: Nav | Enter: Select | Esc: Clear", "输入筛选 | 上下/翻页导航 | 回车确认 | Esc 清除"},
        {"Arrows/D-Pad: Nav | PgUp/PgDn: Fast | Enter/A | Back/B | F4/", "方向键/十字键导航 | PgUp/PgDn 翻页 | 回车/A | 返回/B | F4/"},
        {"Arrows/D-Pad: Nav | Enter/A: Select | Back/B | F4/", "方向键/十字键导航 | 回车/A 选择 | 返回/B | F4/"},
        {"D-Pad/Stick: Nav | L1/R1: Page | Cross: Select | Circle: Back | F4/", "十字键/摇杆导航 | L1/R1 翻页 | Cross 选择 | Circle 返回 | F4/"},
        {"Cross: Select | Circle: Back | L1/R1: Step | F4/", "Cross 选择 | Circle 返回 | L1/R1 翻页 | F4/"},
        {"Active Controller", "当前手柄"},
        {"Arrows: Nav | PgUp/PgDn: Fast | Enter: Select | Back | F4: Hide", "方向键导航 | PgUp/PgDn 翻页 | 回车选择 | 退格返回 | F4 隐藏"},
        {"Arrows/PgUp/PgDn: Nav | Enter: Select | Backspace: Back | F4: Hide", "方向键/翻页导航 | 回车选择 | 退格返回 | F4 隐藏"},
        {"SPEED", "车速"},
        {"AREA", "区域"},
        {"HDG", "航向"},
        {"TIME", "时间"},
        {"NOCLIP", "穿墙"},
        {"FREECAM", "自由视角"},

        // -----------------------------------------------------------------
        // Main Menu Categories & Descriptions
        // -----------------------------------------------------------------
        {"Self Menu", "玩家选项"},
        {"Invincibility, movement, invisibility, noclip, and wallet cash.", "无敌、移速、隐身、穿墙飞行及现金管理。"},
        {"Wardrobe & Model Changer", "衣柜与模型切换"},
        {"Become ANY NPC/ped, copy outfits, equip live wardrobe presets/items, and adjust grooming.", "变身为任意 NPC/行人、复制穿搭、更换衣柜预设并调整外观细节。"},
        {"Wanted Level", "通缉等级"},
        {"Adjust or freeze wanted stars and crime response.", "调整或锁定通缉星级与警方响应。"},
        {"Vehicle Menu", "载具菜单"},
        {"Spawn vehicles, unlock, warp, repair, boost, nitrous, doors.", "刷车、解锁、传送入车、维修、加速、氮气、调校与姿态。"},
        {"Object Spawner", "物体生成器"},
        {"Human-scale world props, inspector (move/rotate/freeze/attach), and custom 0xHash spawning.", "生成世界道具、物体检查器（移动/旋转/冻结/附着）及自定义 0xHash。"},
        {"Weapon Menu", "武器菜单"},
        {"Acquire/equip individual weapons, infinite ammo, fun guns.", "获取与装备武器、无限弹药、伤害倍率与趣味武器。"},
        {"Teleport Menu", "传送菜单"},
        {"Waypoint warp (F6), verified landmarks, hops, saved spots.", "标点传送、莱昂尼达地标、方向瞬移与自定义坐标书签。"},
        {"Camera & Freecam", "相机与自由视角"},
        {"6-DoF freecam, live FOV, motion blur, and camera warp.", "六自由度自由视角、实时 FOV、动态模糊与第一人称视角。"},
        {"World & Time", "世界与时间"},
        {"Loaded weather presets, water, visual FX, traffic, clock.", "天气预设、水体波浪、画面滤镜、交通密度与游戏时钟。"},
        {"Luau Scripts", "Luau 脚本"},
        {"Live-enable, disable, hot-reload, and install .luau mods without alt-tabbing.", "无需切出游戏即可启用、禁用、热重载与安装 .luau 脚本模组。"},
        {"Extensions & Custom Menus", "扩展与自定义菜单"},
        {"Custom submenus, actions, and toggles registered by third-party C++ .asi plugins and .luau scripts.", "第三方 C++ .asi 插件与 .luau 脚本注册的自定义菜单与功能。"},
        {"Misc & Radio", "杂项与电台"},
        {"Radio skip, HUD/minimap visibility, and pause controls.", "电台切歌、HUD/小地图显示控制、实时诊断与暂停。"},
        {"Loadout Presets", "配置预设"},
        {"Save, apply, and delete JSON-backed vehicle/player loadouts.", "保存、应用与删除本地 JSON 载具/玩家配置方案。"},
        {"Settings", "菜单设置"},
        {"Menu theme, layout position, toggle key, and persistence.", "菜单语言、主题配色、布局缩放、快捷键与配置持久化。"},

        // -----------------------------------------------------------------
        // Submenu Subtitles
        // -----------------------------------------------------------------
        {"SELF MENU", "玩家选项"},
        {"WARDROBE & MODEL CHANGER", "衣柜与模型切换"},
        {"WANTED LEVEL", "通缉等级"},
        {"VEHICLE MENU", "载具菜单"},
        {"HANDLING & STANCE", "操控调校与姿态"},
        {"OBJECT SPAWNER", "物体生成器"},
        {"OBJECT INSPECTOR", "物体检查器"},
        {"WEAPON MENU", "武器菜单"},
        {"WEAPON LOADOUT PRESETS", "武器套装预设"},
        {"TELEPORT MENU", "传送菜单"},
        {"CAMERA & FREECAM", "相机与自由视角"},
        {"FREECAM / PHOTO MODE", "自由视角 / 拍照模式"},
        {"WORLD & TIME", "世界与时间"},
        {"WEATHER", "天气控制"},
        {"TIME OF DAY", "时间控制"},
        {"OCEAN & WATER", "海洋与水体"},
        {"VISUAL FX / POSTFX", "视觉特效 / 后期滤镜"},
        {"TRAFFIC & POPULATION", "交通与人口密度"},
        {"ZONES & PATHFIND", "区域与道路导航"},
        {"MISC & RADIO", "杂项与电台"},
        {"AUDIO & RADIO", "音频与电台"},
        {"LIVE DIAGNOSTICS", "实时诊断信息"},
        {"SETTINGS", "菜单设置"},
        {"SPAWN OPTIONS", "刷车选项"},
        {"MOD PARTS & COSMETICS (1.0.2.1)", "改装件与外观 (1.0.2.1)"},
        {"SIRENS, LIGHTS & APPEARANCE", "警笛、灯光与外观"},
        {"FAVORITE VEHICLES", "收藏载具"},
        {"VEHICLE PRESETS", "载具预设"},
        {"VEHICLE SEARCH & FILTER", "载具搜索与筛选"},
        {"PROTAGONIST (JASON <-> LUCIA)", "主角切换 (Jason <-> Lucia)"},
        {"CARRY / TELEKINESIS", "隔空抓取 / 念力投掷"},
        {"NEARBY NPC INSPECTOR", "附近 NPC 检查器"},
        {"OUTFIT PRESETS & LIVE ITEMS", "服装预设与实时物品"},
        {"STRIP / REMOVE BY SLOT TAG", "按槽位移除服装"},
        {"EXTENSIONS & CUSTOM MENUS", "扩展与自定义菜单"},
        {"WORLD POIS & SHOPS", "世界地标与商店"},
        {"ACQUIRE / EQUIP (106)", "获取 / 装备武器 (106)"},
        {"PISTOLS", "手枪"},
        {"REVOLVERS", "左轮手枪"},
        {"SMGS", "冲锋枪"},
        {"SHOTGUNS", "霰弹枪"},
        {"ASSAULT & TACTICAL", "突击与战术步枪"},
        {"SNIPERS", "狙击步枪"},
        {"HEAVY & LAUNCHERS", "重型武器与发射器"},
        {"EXPLOSIVES", "投掷物与爆炸物"},
        {"MELEE", "近战武器"},
        {"TOOLS & SPORTS", "工具与运动器材"},
        {"PED CATEGORY", "行人分类"},
        {"BODYGUARD CATEGORY", "保镖分类"},
        {"WARDROBE CATEGORY", "衣柜分类"},

        // -----------------------------------------------------------------
        // Section Headers
        // -----------------------------------------------------------------
        {"APPEARANCE", "外观与语言"},
        {"CONTROLS & QUICK HOTKEYS (OPT-IN)", "控制与快捷热键（可选）"},
        {"HUD, GAMEPAD & FEEDBACK", "HUD、手柄与反馈"},
        {"PERSISTENCE", "配置保存"},
        {"QUICK ACTIONS", "快捷操作"},
        {"SPAWNER & GARAGE", "刷车与车库"},
        {"PROTECTION & HANDLING", "防护与操控"},
        {"BOOST & NITROUS", "加速与氮气"},
        {"DOORS, LIGHTS & CONTROLS", "车门、灯光与控制"},
        {"HANDLING & DRIFT", "操控与漂移调校"},
        {"STANCE & WHEELS (1.0.2.1)", "底盘姿态与轮距倾角 (1.0.2.1)"},
        {"HANDLING PRESETS", "调校预设方案"},
        {"RESET & DIAGNOSTICS", "恢复原厂与状态"},
        {"RECOVERY & CURRENCY (WALLET / BANK / STASH)", "状态恢复与资金（钱包/银行/藏匿）"},
        {"COMBAT CHEATS & DAMAGE", "战斗增强与伤害"},
        {"FUN GUNS & SPECIAL AMMO", "趣味武器与特殊弹药"},
        {"WEAPONS & INVENTORY", "武器与背包"},
        {"1-CLICK WEAPON LOADOUTS", "一键武器套装"},
        {"WEAPON KITS", "武器组合包"},
        {"CUSTOM WEAPON LOADOUT", "自定义武器配置"},
        {"SELECT ONE WEAPON AT A TIME", "单件武器选择"},
        {"ACTIONS", "操作"},
        {"OPTIONS", "选项"},
        {"PROPERTIES", "属性"},
        {"TUNING", "参数微调"},
        {"CATEGORIES", "分类"},
        {"CUSTOM", "自定义"},
        {"MANAGE", "管理"},
        {"REMOVE", "移除"},
        {"LIVE STATUS", "实时状态"},
        {"PLAYER & REGION", "玩家与区域"},
        {"CURRENT VEHICLE", "当前载具"},
        {"WORLD & RUNTIME", "世界与运行时"},
        {"WORLD CONTROLS", "世界控制"},
        {"WEATHER CONTROLS", "天气控制"},
        {"STANDARD WEATHER PRESETS", "标准天气预设"},
        {"ATMOSPHERE PRESETS", "氛围组合预设"},
        {"CLOCK CONTROLS", "时钟控制"},
        {"OCEAN PRESETS", "海况预设"},
        {"FLOOD LEONIDA & WAVE SCALER", "水位与海浪倍率"},
        {"DENSITY MULTIPLIERS", "密度倍率"},
        {"AMBIENT SPAWNERS", "环境生成开关"},
        {"AREA CLEANUP", "区域清理"},
        {"BULK CLEANUP", "批量清理"},
        {"CAMERA ACTIONS", "相机操作"},
        {"FREECAM & PHOTO MODE", "自由视角与拍照模式"},
        {"FIRST-PERSON VIEW", "第一人称视角"},
        {"PHOTO MODE ENVIRONMENT", "拍照环境调整"},
        {"POSITION & TELEPORT", "坐标与传送"},
        {"MANAGE BOOKMARKS", "书签管理"},
        {"MANAGE SAVED SPOTS", "已存地点管理"},
        {"MANAGE SPAWNED", "已生成物体管理"},
        {"RADIO CONTROLS", "电台控制"},
        {"RADIO STATUS (1.0.2.1)", "电台状态 (1.0.2.1)"},
        {"EMERGENCY SIRENS", "紧急警笛"},
        {"LIGHTING CONTROLS", "灯光控制"},
        {"VERIFIED LIGHT-GROUP OVERRIDES", "车灯分组覆盖"},
        {"DIRT, ENGINE, NITROUS & DOORS", "污渍、引擎、氮气与车门"},
        {"LICENSE PLATE (8-CHAR MAX)", "自定义车牌（最多 8 字符）"},
        {"WINDOW TINT, ROOF, WHEELS & MUD", "车窗贴膜、敞篷、车轮与泥浆"},
        {"INSTALL VERIFIED MOD PARTS", "安装已验证改装件"},
        {"REMOVE VERIFIED MOD PARTS", "卸载已验证改装件"},
        {"SLOT INSPECTION", "槽位检查"},
        {"SPAWN OPTIONS", "刷车选项"},
        {"CUSTOMIZATION SUBMENUS", "自定义外观"},
        {"GROOMING & APPEARANCE", "角色清洁与表情"},
        {"OUTFITS & SNAPSHOTS", "服装与快照"},
        {"BECOME LIVE NPCS", "变身附近 NPC"},
        {"PROTAGONIST RECOVERY", "主角恢复"},
        {"POST-SWAP RECOVERY", "切换后恢复"},
        {"SQUAD MANAGEMENT", "小队管理"},
        {"RECRUIT & SPAWN (1.0.2.1 VERIFIED)", "招募与生成保镖"},
        {"ANIMPOSTFX STACKS (1.0.2.1)", "画面后期特效栈 (1.0.2.1)"},
        {"VISION MODES", "视觉模式"},
        {"TIMECYCLE MODIFIER", "滤镜修改器"},
        {"TIMECYCLE PRESETS", "滤镜预设"},
        {"TELEKINESIS / GRAVITY HOLD", "念力抓取 / 重力牵引"},
        {"SAVED LOADOUTS", "已保存配置"},
        {"CAPTURE & MANAGE", "保存与管理"},
        {"REGISTERED SUBMENUS", "已注册子菜单"},
        {"SCRIPT BRIDGE", "脚本桥接"},
        {"SCRIPTS FOLDER", "脚本目录"},
        {"SCRIPTS FOLDER ERROR", "脚本目录错误"},
        {"HOT-RELOAD ACTIVE", "热重载已启用"},
        {"NO EXTENSIONS REGISTERED", "暂无已注册扩展"},
        {"NO RECENT SPAWNS YET", "暂无最近刷车记录"},
        {"DANGER ZONE", "危险操作"},
        {"FEATURED PRESETS", "精选预设"},
        {"ROAD & PATHFIND UTILITIES", "道路传送"},
        {"LIVE LOCATION & ROAD TELEMETRY", "实时位置与道路信息"},
        {"MAP ZONE & QUICK POPULATION", "地图区域与人车密度"},
        {"SEARCH ALL LOCATIONS", "搜索所有地点"},
        {"NPC CATEGORIES", "NPC 分类"},
        {"NPC INSPECTOR", "NPC 检查器"},
        {"ANIMALS & WILDLIFE", "动物与野生生物"},
        {"POLICE, SWAT & FIRST RESPONDERS", "警察、特警与救援人员"},
        {"PICK ANY NPC", "选择任意 NPC"},
        {"WORLD PROPS (HUMAN-SCALE)", "常见尺寸世界道具"},
        {"CUSTOM PROP", "自定义道具"},
        {"NUDGE (+/-0.5M)", "微调位置 (+/-0.5米)"},
        {"ROTATE (+/-15 DEG)", "旋转角度 (+/-15度)"},
        {"SELECT BOOKMARK TO DELETE", "选择要删除的书签"},
        {"MODES & QUICK PRESETS", "模式与快捷预设"},
        {"QUICK ITEMS", "快捷项目"},
        {"LIVE & CUSTOM", "实时与自定义"},
        {"INVENTORY SLOTS", "背包槽位"},
        {"LOCAL SKY & CARDINAL EXPLORE", "本地天空与方向探索"},

        // -----------------------------------------------------------------
        // Settings Page (Appearance, Language, Controls, HUD, Persistence)
        // -----------------------------------------------------------------
        {"Language", "界面语言"},
        {"Switches menu UI language immediately. Drop custom .json files into plugins/locales/ to add more languages.", "立即切换菜单界面语言。将自定义 .json 文件放入 plugins/locales/ 即可扩展更多语言。"},
        {"Reload Locale Files", "重新加载语言文件"},
        {"Rescans plugins/locales/*.json for community translation packs and overrides.", "重新扫描 plugins/locales/*.json 中的社区语言包与覆盖翻译。"},
        {"Theme", "主题配色"},
        {"Switches header banner and accent color palette.", "切换菜单顶栏与强调色配色方案。"},
        {"Classic Blue", "经典蓝"},
        {"Vice Dusk", "罪城暮光"},
        {"Crimson", "绯红"},
        {"Emerald", "翡翠绿"},
        {"Midnight", "暗夜金"},
        {"UI Scale", "界面缩放"},
        {"Scales menu dimensions, typography, speedometer, and telemetry HUD for 1440p/4K or Steam Deck.", "缩放菜单尺寸、字号、车速表和遥测栏，适配 2K/4K 或掌机屏幕。"},
        {"Font Size", "字体大小"},
        {"Scales menu text on top of UI Scale, without changing the menu's size.", "在界面缩放基础上单独调节文字大小，不改变菜单面板尺寸。"},
        {"Menu Opacity", "菜单透明度"},
        {"Picture Previews", "图片预览"},
        {"Show a picture beside supported menu entries using the game's own artwork.", "在支持的菜单项旁显示游戏自带的预览图片。"},
        {"Adjusts menu and HUD panel background opacity (80% to 100%) without dimming text readability.", "调节菜单与 HUD 面板背景不透明度（80%–100%），不影响文字清晰度。"},
        {"Menu Width", "菜单宽度"},
        {"Normalized menu width (0.18 to 0.30 of screen width).", "菜单占屏幕宽度的比例（0.18–0.30）。"},
        {"Position X", "水平位置 X"},
        {"Horizontal menu anchor (0.01 to 0.75).", "菜单水平停靠位置（0.01–0.75）。"},
        {"Position Y", "垂直位置 Y"},
        {"Vertical menu anchor (0.01 to 0.40).", "菜单垂直停靠位置（0.01–0.40）。"},
        {"Toggle Key", "呼出快捷键"},
        {"Primary hotkey to open or hide the menu.", "打开或隐藏菜单的主快捷键。"},
        {"Noclip Quick Hotkey", "穿墙快捷热键"},
        {"Freecam Quick Hotkey", "自由视角快捷热键"},
        {"Waypoint TP Quick Hotkey", "标点传送快捷热键"},
        {"Heal & Repair Quick Hotkey", "回血修车快捷热键"},
        {"First-Person Quick Hotkey", "第一人称快捷热键"},
        {"Live Telemetry HUD", "实时遥测信息栏"},
        {"Shows a compact corner HUD bar with XYZ coords, clock, wanted stars, noclip status, and FPS.", "在屏幕角落显示紧凑信息栏（坐标、时间、通缉星级、穿墙状态与帧率）。"},
        {"Speedometer HUD", "数字车速表"},
        {"Enables the digital vehicle speedometer and selects KM/H or MPH units (persisted).", "启用载具数字车速表并选择 KM/H 或 MPH 单位（自动保存）。"},
        {"Lock Game Input", "锁定游戏输入"},
        {"Block gameplay controls while the trainer is open. Turn off to move while browsing.", "打开修改器时屏蔽游戏操作。关闭此项可在浏览菜单时移动。"},
        {"Xbox Gamepad Navigation", "Xbox 手柄导航"},
        {"Gamepad Open Combo", "手柄呼出组合键"},
        {"Menu Sound & Haptics", "菜单音效与震动"},
        {"Persist Core Gameplay Toggles", "记住核心开关状态"},
        {"Save Settings Now", "立即保存设置"},
        {"Load Saved Settings", "重新读取已存设置"},
        {"Reset Settings to Defaults", "恢复默认设置"},

        // -----------------------------------------------------------------
        // Vehicle Menu & NEW Handling & Stance Submenu
        // -----------------------------------------------------------------
        {"Handling & Stance", "操控调校与姿态"},
        {"Drift mode, engine power/torque, top speed boost, brake strength/bias, slammed suspension, camber, and track width (1.0.2.1).", "漂移低抓地模式、马力扭矩倍率、极速增强、刹车力度/偏置、绞牙降车身、外倾角与轮距调整（1.0.2.1）。"},
        {"Reset Handling & Stance to Stock", "一键恢复原厂调校与姿态"},
        {"Cleanly restores factory grip, power, top speed, brakes, and captured stock wheel height/camber/track baselines.", "完整恢复原厂抓地力、动力、极速、刹车以及当前载具的原始车高、倾角与轮距基准值。"},
        {"Drift Mode (Low Grip)", "漂移模式（低抓地力）"},
        {"Enables verified 1.0.2.1 SET_VEHICLE_REDUCE_GRIP low-grip physics for smooth tail-out drifting.", "启用 1.0.2.1 原生低抓地物理（SET_VEHICLE_REDUCE_GRIP），轻松起漂拉烟。"},
        {"Power / Torque Multiplier", "马力 / 扭矩倍率"},
        {"Scales engine drive torque via SET_VEHICLE_CHEAT_POWER_INCREASE (0.50x to 5.00x; 1.00x = Stock).", "通过 SET_VEHICLE_CHEAT_POWER_INCREASE 调节引擎扭矩倍率（0.50x–5.00x，1.00x 为原厂）。"},
        {"Top Speed Boost (%)", "极速增强 (%)"},
        {"Adjusts vehicle top speed via MODIFY_VEHICLE_TOP_SPEED (-50% to +100%; 0% = Stock).", "通过 MODIFY_VEHICLE_TOP_SPEED 调整最高车速上限（-50% 至 +100%，0% 为原厂）。"},
        {"Brake Strength", "刹车力度倍率"},
        {"Multiplies braking force while braking (0.50x to 3.00x; 1.00x = Stock).", "刹车时增强或减弱制动力度（0.50x–3.00x，1.00x 为原厂）。"},
        {"Brake Bias (Rear <-> Front)", "刹车偏置（后轮 <-> 前轮）"},
        {"Shifts braking feel between rear-biased drift entry (-1.0) and crisp front-biased stopping (+1.0).", "调节前后刹车分配：负值偏后轮便于入弯起漂，正值偏前轮增强直线制动。"},
        {"Suspension Height (All Wheels)", "整体悬挂高度（四轮联动）"},
        {"Raises or slams both front and rear axles together (-120 mm slammed to +120 mm lifted).", "同步升降前后悬架高度（-120mm 贴地低趴 至 +120mm 升高）。"},
        {"Front Suspension Height", "前轴悬挂高度"},
        {"Adjusts front axle ride height in millimetres (-120 mm slammed to +120 mm lifted).", "单独调节前轮悬架高度（毫米，负值降低车身，正值升高）。"},
        {"Rear Suspension Height", "后轴悬挂高度"},
        {"Adjusts rear axle ride height in millimetres (-120 mm slammed to +120 mm lifted).", "单独调节后轮悬架高度（毫米，负值降低车身，正值升高）。"},
        {"Front Wheel Camber", "前轮外倾角 (Camber)"},
        {"Tilts front wheel tops inward (negative degrees) or outward (positive) on the per-instance 1.0.2.1 wheel rig.", "调节前轮外倾角度（负值为经典外八/内倾姿态，仅影响当前车辆实例）。"},
        {"Rear Wheel Camber", "后轮外倾角 (Camber)"},
        {"Tilts rear wheel tops inward (negative degrees) or outward (positive) on the per-instance 1.0.2.1 wheel rig.", "调节后轮外倾角度（负值为经典外八/内倾姿态，仅影响当前车辆实例）。"},
        {"Front Track Width", "前轴轮距宽度"},
        {"Widens or narrows front axle track spacing in millimetres (-120 mm to +200 mm).", "调节前轮左右轮距增减量（毫米，正值更宽更齐边）。"},
        {"Rear Track Width", "后轴轮距宽度"},
        {"Widens or narrows rear axle track spacing in millimetres (-120 mm to +200 mm).", "调节后轮左右轮距增减量（毫米，正值更宽更齐边）。"},
        {"Preset: Stock", "预设：原厂出厂 (Stock)"},
        {"Preset: Street Drift", "预设：街头漂移 (Street Drift)"},
        {"Preset: Slammed Stance", "预设：低趴姿态 (Slammed Stance)"},
        {"Preset: Track Grip", "预设：赛道抓地 (Track Grip)"},
        {"Preset: Drag Rocket", "预设：直线加速 (Drag Rocket)"},
        {"Preset: Lifted Off-Road", "预设：越野升高 (Lifted Off-Road)"},
        {"Stance Backend Status", "姿态引擎状态"},
        {"Estimated Top Speed", "预估最高车速"},

        // -----------------------------------------------------------------
        // Common Vehicle Menu Actions & Toggles
        // -----------------------------------------------------------------
        {"Full Pit Stop (Repair + Wash + Refuel + Fix Wheels)", "一键整备（修车+洗车+加油+修胎）"},
        {"Flip Vehicle Upright", "翻转扶正载具"},
        {"Flip Upright Now", "立即扶正载具"},
        {"Clone Current Vehicle", "克隆当前载具"},
        {"Copy this vehicle beside you using its installed parts, paint, plate and lights.", "在身旁复制当前载具，保留已安装的部件、车漆、车牌和车灯。"},
        {"Save this vehicle with its current preset, kit and installed parts.", "保存当前载具及其预设、套件和已安装的部件。"},
        {"Factory Preset", "出厂预设"},
        {"No factory preset", "不使用出厂预设"},
        {"Parts only", "仅部件"},
        {"Set the preset for the next spawn. Keep saved parts and paint.", "设置下次生成载具时使用的预设，保留已保存的部件和车漆。"},
        {"Super Boost (Launch)", "超级弹射起步"},
        {"Seat Swap (Driver / Passenger)", "切换驾驶 / 副驾座位"},
        {"Quick-Spawn Top Favorite", "一键刷出置顶收藏车"},
        {"Pin / Unpin Current Vehicle to Favorites", "收藏 / 取消收藏当前载具"},
        {"Vehicle Spawner", "载具刷车器"},
        {"Police & Emergency", "警用与应急载具"},
        {"POLICE & EMERGENCY", "警用与应急载具"},
        {"Police, emergency and coast guard vehicles.", "警用、应急及海岸警卫队载具。"},
        {"Service & Buses", "服务载具与巴士"},
        {"SERVICE & BUSES", "服务载具与巴士"},
        {"Buses, shuttles, taxis and other service vehicles.", "巴士、接驳车、出租车及其他服务载具。"},
        {"VEHICLE CLASSES", "载具分类"},
        {"Spawn Options", "刷车选项"},
        {"Mod Parts (1.0.2.1)", "改装件 (1.0.2.1)"},
        {"Sirens, Lights & Appearance", "警笛、灯光与外观"},
        {"Warp Into Nearest Vehicle", "瞬移至最近空闲载具"},
        {"Unlock & Clear Hotwire", "解锁车门并清除搭线"},
        {"Vehicle God Mode", "载具无敌"},
        {"Auto-Repair Vehicle", "自动修复载具"},
        {"Bulletproof Tyres", "防弹轮胎"},
        {"Seatbelt (No Fly Thru Windscreen)", "安全带（防撞飞/防摔车）"},
        {"Prevent Auto-Shuffle to Driver", "禁止自动换至驾驶位"},
        {"Auto-Clean", "自动保持洁净"},
        {"Auto-Flip Upright", "翻车自动扶正"},
        {"Vehicle No Gravity", "载具无重力"},
        {"Repair & Wash Now", "立即维修并清洗"},
        {"Speed Boost Now", "立即向前加速"},
        {"Instant Stop Vehicle", "载具立即刹停"},
        {"Boost Speed Cap", "加速速度上限"},
        {"Horn Boost (Hold E)", "按喇叭加速（按住 E）"},
        {"Rainbow Paint Cycle", "彩虹车漆循环"},
        {"Vehicle Invisibility", "载具隐身"},
        {"Refill Nitrous & Fuel", "加满氮气与燃油"},
        {"Infinite Nitrous", "无限氮气"},
        {"Infinite Fuel", "无限燃油"},
        {"Top Speed Multiplier", "最高车速倍率"},
        {"Engine On / Off", "引擎开关"},
        {"Lock Doors", "锁定车门"},
        {"Open All Doors", "打开全部车门"},
        {"Close All Doors", "关闭全部车门"},
        {"Headlights", "前照灯"},
        {"Headlights Mode", "前照灯模式"},
        {"Hazard Lights", "双闪警示灯"},
        {"Interior Light", "车内阅读灯"},
        {"Interior Dome Light", "车内顶灯"},
        {"Handbrake", "手刹"},
        {"Burnout Mode", "原地烧胎模式"},
        {"Delete Current Vehicle", "删除当前载具"},
        {"Auto-Warp Into Spawned Vehicle", "刷车后自动进入驾驶位"},
        {"Delete Previous Spawned Vehicle", "刷车时删除上一辆载具"},
        {"Spawn Upgraded / Pit-Stopped", "刷车时自动满状态整备"},
        {"Spawn Godmode", "刷出的载具默认无敌"},
        {"Tag Spawned Vehicles on Minimap", "在小地图标记刷出的载具"},
        {"Remove Trackers on Spawn", "刷车自动拆除追踪器"},
        {"Automatically strips anti-theft trackers and clears stolen/alarm state on spawned vehicles.", "刷车后自动拆除防盗追踪器，并清除被盗与警报状态，避免触发通缉。"},
        {"Vehicle disappeared before setup could finish", "载具在初始化完成前消失。"},
        {"Emergency Siren", "紧急警笛开关"},
        {"Mute Siren Audio (Lights Only)", "警笛静音（仅闪烁警灯）"},
        {"High Beams / Fullbeam", "远光灯"},
        {"Left Turn Signal", "左转向灯"},
        {"Right Turn Signal", "右转向灯"},
        {"Exterior Dirt Level", "车身外部污渍"},
        {"Interior Dirt Level", "车内污渍"},
        {"Mud Level", "泥浆附着度"},
        {"Deep Wash (Exterior + Interior)", "深度精洗（车外+车内）"},
        {"Engine Health", "引擎耐久度"},
        {"Unbreakable Lights", "车灯防碎"},
        {"Wheels Can Break Off", "允许车轮脱落"},
        {"Reset Wheel Physics", "重置车轮物理状态"},
        {"Lower Convertible Roof", "放下敞篷车顶"},
        {"Raise Convertible Roof", "升起敞篷车顶"},
        {"Apply Dark Window Tint", "应用深色车窗膜"},
        {"Clear Window Tint", "清除车窗贴膜"},
        {"License Plate", "车牌文字"},
        {"Reset License Plate", "重置车牌"},

        // -----------------------------------------------------------------
        // Self, Wanted, Weapon, Teleport, Camera, World, Misc Controls
        // -----------------------------------------------------------------
        {"Full Player Reset (Heal + Armor + Clear Wanted + Clean)", "玩家一键满状态（满血+满甲+消星+清洁）"},
        {"Heal & Full Armor", "满血满护甲"},
        {"Refill Armor (6-Zone)", "补满六区护甲"},
        {"God Mode", "玩家无敌"},
        {"Infinite Health", "无限生命"},
        {"Bulletproof", "防弹"},
        {"Fireproof", "防火"},
        {"Explosionproof", "防爆"},
        {"Meleeproof", "防近战"},
        {"No Critical Hits", "免疫暴击"},
        {"No Ragdoll", "禁止布娃娃倒地"},
        {"Invisible", "角色隐身"},
        {"No Gravity", "无重力"},
        {"Super Jump", "超级跳跃"},
        {"Fast Run Speed", "奔跑速度倍率"},
        {"Infinite Stamina", "无限体力"},
        {"Infinite Focus", "无限专注力"},
        {"Never Drown", "永不溺水"},
        {"Infinite Breath", "无限水下呼吸"},
        {"Noclip", "穿墙飞行"},
        {"Noclip Speed", "穿墙速度"},
        {"Clean Ped / Clear Blood & Wetness", "清洁角色（清除血迹与水渍）"},
        {"Unstick / Rescue Self", "卡死脱困 / 回到安全地面"},
        {"Protagonist (Jason <-> Lucia)", "主角切换 (Jason <-> Lucia)"},
        {"Switch to Jason", "切换为 Jason"},
        {"Switch to Lucia", "切换为 Lucia"},
        {"Swap to Partner", "切换至搭档"},
        {"Restore Original Protagonist", "恢复原始主角"},
        {"Bodyguards & Companions", "保镖与同伴"},
        {"Carry / Gravity Hold", "隔空抓取 / 重力牵引"},
        {"Scenarios & Emotes", "动作与场景表情"},
        {"Animation Player", "动作与动画播放器"},
        {"ANIMATION PLAYER", "动作与动画播放器"},
        {"Protagonist Core Stats", "主角核心属性"},
        {"PROTAGONIST CORE STATS", "主角核心属性"},
        {"Mission Replay / Stage Launcher", "任务重玩 / 阶段启动器"},
        {"MISSION REPLAY / STAGE LAUNCHER", "任务重玩 / 阶段启动器"},
        {"Cash Bucket", "资金账户"},
        {"Check Cash Balance", "查询当前余额"},
        {"Check All Cash Balances", "查询全部账户余额"},
        {"Never Wanted", "永不通缉"},
        {"Clear Wanted Level Now", "立即清除通缉"},
        {"Set Wanted Level", "设置通缉星级"},
        {"Max Wanted Level", "最大通缉星级"},
        {"Crimes Add No Stars", "犯罪不加星"},
        {"Police Ignore Player", "警察无视玩家"},
        {"Everyone Ignore Player", "所有人无视玩家"},
        {"Acquire / Equip Weapon", "获取 / 装备武器"},
        {"Weapon Loadout Presets", "武器套装预设"},
        {"Refill Current Ammo", "补满当前武器弹药"},
        {"Refill All Ammo", "补满全部武器弹药"},
        {"Infinite Ammo", "无限弹药"},
        {"No Reload / Infinite Clip", "无需换弹 / 无限弹匣"},
        {"Explosive Ammo", "爆炸子弹"},
        {"Fire Ammo", "燃烧子弹"},
        {"One-Hit Kill", "一击必杀"},
        {"Damage Multiplier", "伤害倍率"},
        {"Longarm Carry Limit", "长枪携带上限"},
        {"Remove All Weapons", "移除所有武器"},
        {"Teleport Gun", "传送枪"},
        {"Explosion Gun", "爆炸枪"},
        {"Airstrike Gun", "空袭枪"},
        {"Delete Gun", "删除枪"},
        {"Vehicle Cannon", "载具发射器"},
        {"Launch / Gravity Gun", "击飞 / 重力枪"},
        {"Teleport to Waypoint", "传送到地图标点"},
        {"Undo Last Teleport", "撤销上次传送"},
        {"Teleport Forward (m)", "向前瞬移距离（米）"},
        {"Go Forward Now", "立即向前瞬移"},
        {"Teleport Up (m)", "向上瞬移距离（米）"},
        {"Go Up Now", "立即向上瞬移"},
        {"Teleport to Nearest Road", "传送到最近的道路"},
        {"Teleport to Safe Sidewalk", "传送到安全的人行道"},
        {"Teleport to Space (4000m)", "传送到高空 (4000米)"},
        {"Saved Bookmarks", "自定义书签"},
        {"Saved Locations", "已存地点"},
        {"Save Current Spot to Bookmarks", "保存当前位置为书签"},
        {"Save Current Position", "保存当前位置"},
        {"Save Current Spot", "保存当前地点"},
        {"Show Bookmark Blips on Minimap", "在小地图显示书签标记"},
        {"Freecam", "自由视角开关"},
        {"Free-Cam / Photo Mode", "自由视角 / 拍照模式"},
        {"Freecam / Photo Mode", "自由视角 / 拍照模式"},
        {"Freecam Speed", "自由视角移动速度"},
        {"Speed Preset", "飞行速度预设"},
        {"Slow", "慢速"},
        {"Normal", "标准"},
        {"Fast", "快速"},
        {"Turbo", "极速"},
        {"Camera Roll", "相机滚转倾斜"},
        {"Reset Roll", "重置滚转角度"},
        {"Freecam FOV", "自由视角视场角 (FOV)"},
        {"Freeze Player in Freecam", "自由视角时冻结角色"},
        {"Freeze World / Pause Clock", "冻结世界 / 暂停时钟"},
        {"Teleport Player to Camera", "将角色传送到相机位置"},
        {"Teleport Player to Freecam", "将角色传送到相机位置"},
        {"Diagnostics", "诊断与性能"},
        {"DIAGNOSTICS", "诊断与性能"},
        {"Plugin Performance", "插件性能分析器"},
        {"PLUGIN PERFORMANCE", "插件性能分析器"},
        {"Reset Peak Stats", "重置峰值统计"},
        {"Compact Perf HUD (FPS + Tick ms)", "精简性能 HUD (FPS + 耗时)"},
        {"Peak performance stats reset", "已重置峰值性能统计"},
        {"Perf HUD ON", "性能 HUD 已开启"},
        {"Perf HUD OFF", "性能 HUD 已关闭"},
        {"RUNTIME SUMMARY", "运行摘要"},
        {"PER-SUBSYSTEM TIMING", "各子系统耗时"},
        {"LUAU & EXTENSIONS BRIDGE", "Luau 与扩展桥接"},
        {"HUD & ACTIONS", "HUD 与操作"},
        {"First-Person Mode", "第一人称模式"},
        {"First-Person View", "第一人称视角"},
        {"First-Person FOV", "第一人称视场角 (FOV)"},
        {"First-Person in Vehicles", "载具内启用第一人称"},
        {"Reset Gameplay Camera", "重置游戏相机"},
        {"Weather", "天气"},
        {"Time", "时间"},
        {"Ocean & Water", "海洋与水体"},
        {"Visual FX / PostFX", "视觉特效 / 后期滤镜"},
        {"Traffic & Population", "交通与人口密度"},
        {"Zones & Pathfind", "区域与道路导航"},
        {"Freeze Time", "冻结游戏时间"},
        {"Freeze World Time", "冻结世界时间"},
        {"Clock Speed", "时间流逝倍率"},
        {"Time Scale / Slow-Mo", "时间缩放 / 慢动作"},
        {"Slow-Motion Preset", "慢动作预设"},
        {"Blackout / Disable Far Lights", "全城停电 / 关闭远景灯光"},
        {"Traffic Density Multiplier", "车流密度倍率"},
        {"Ped Crowd Density Multiplier", "行人密度倍率"},
        {"Parked Vehicle Density", "停放车辆密度"},
        {"Scenario Ped Density", "场景行人密度"},
        {"Ghost Town Mode (0x Traffic & Peds)", "空城模式（零车流与行人）"},
        {"Clear Area Around Player (100m)", "清理玩家周围区域 (100米)"},
        {"Clear Ambient Traffic Now", "立即清理环境交通"},
        {"Clear All Ambient Peds Now", "立即清理环境行人"},
        {"Audio & Radio", "音频与电台"},
        {"Live Diagnostics", "实时诊断"},
        {"Next Radio Track", "下一首电台曲目"},
        {"Next Unlocked Vehicle Station", "切换下一载具电台"},
        {"Turn Vehicle Radio Off", "关闭载具电台"},
        {"Hide Game HUD", "隐藏游戏 HUD"},
        {"Hide HUD", "隐藏 HUD"},
        {"Hide Minimap", "隐藏小地图"},
        {"Hide Radar / Minimap", "隐藏雷达 / 小地图"},
        {"Pause Game", "暂停游戏"},
        {"Night Vision", "夜视仪"},
        {"Thermal Vision", "热成像"},
        {"Stop All PostFX", "停止全部画面特效"},
        {"Reset All Visual FX", "重置全部视觉特效"},
        {"Save Current Loadout", "保存当前配置"},
        {"Apply Saved Loadout", "应用已存配置"},
        {"Delete Loadout...", "删除配置..."},
        {"Reload All Active Scripts", "重载全部已启用脚本"},
        {"Refresh List", "刷新列表"},
        {"Create Starter Script", "创建示例脚本"},
        {"Import / Install Example Mod", "导入 / 安装示例模组"},

        // -----------------------------------------------------------------
        // Right Badges & Common Toasts
        // -----------------------------------------------------------------
        {"COMBO", "组合"},
        {"CLONE", "克隆"},
        {"LAUNCH", "弹射"},
        {"SWAP", "切换"},
        {"PIN", "收藏"},
        {"STOCK", "原厂"},
        {"DRIFT", "漂移"},
        {"STANCE", "姿态"},
        {"TRACK", "赛道"},
        {"DRAG", "直线"},
        {"LIFT", "越野"},
        {"RESET", "重置"},
        {"TUNING", "参数微调"},
        {"Not in a vehicle", "当前未在载具中"},
        {"Handling & stance reset to stock", "载具操控与姿态已恢复原厂"},
        {"Drift Mode ON", "漂移模式已开启"},
        {"Drift Mode OFF", "漂移模式已关闭"},
        {"Locale files reloaded", "已重新加载语言文件"},
        {"Telemetry HUD ON", "实时遥测栏已开启"},
        {"Telemetry HUD OFF", "实时遥测栏已关闭"},
        {"Vehicle repaired & washed", "载具已修复并清洗"},
        {"Vehicle flipped upright", "载具已扶正"},
        {"Vehicle stopped", "载具已刹停"},
        {"Speed boost!", "加速启动！"},
        {"Super Boost launched!", "超级弹射已触发！"},
        {"Engine ON", "引擎已启动"},
        {"Engine OFF", "引擎已熄火"},
        {"Doors locked", "车门已锁定"},
        {"Doors unlocked", "车门已解锁"},
        {"Opened all doors", "已打开全部车门"},
        {"Closed all doors", "已关闭全部车门"},
        {"Nitrous & fuel refilled (100%)", "氮气与燃油已加满 (100%)"},
        {"Vehicle unlocked & hotwire cleared", "载具已解锁并清除搭线"},
        {"Warped into nearest vehicle", "已瞬移至最近载具"},
        {"Local player not ready", "本地玩家尚未就绪"},
        {"Settings saved", "设置已保存"},
        {"Settings loaded", "已加载设置"},
        {"Settings reset to defaults", "设置已恢复默认"},
        {"Ready (1.0.2.1)", "就绪 (1.0.2.1)"},
        {"Offline / Non-1.0.2.1", "离线 / 非 1.0.2.1"},
        {"Applied", "已应用"},
        {"Synced", "已同步"},
        {"Unsupported Build", "当前版本不支持"},
        {"4-Wheel Vehicles Only", "仅支持四轮载具"},
        {"Native Lowered Mode Active", "原生降底盘模式启用中"},
        {"Wheel State Changed", "车轮状态已变更"},
        {"Write Failed", "写入失败"},
        // Engine-supporting HUD & dynamic template labels (v0.9.0 Save Warning & Road telemetry)
        {"On Road", "在道路上"},
        {"Off Road", "不在道路上"},
        {"Save Warning", "存档警告"},
        {"Story save submitted while disguised. Restore your protagonist before saving again.", "已在伪装状态下提交剧情存档，再次存档前请先恢复主角模型。"},
        {"NPC disguise active. Restore your original protagonist before saving.", "当前处于 NPC 伪装状态，存档前请先恢复原始主角模型。"},
        {"Press a key to bind", "请按下要绑定的按键"},
        {"Press a key or Ctrl/Alt/Shift + key | Del: Remove binding | Esc: Cancel", "请按下按键或 Ctrl/Alt/Shift 组合键 | Del: 移除绑定 | Esc: 取消"},
    };
    static constexpr BuiltinEntry kExtraEntries[] = {
#include "menu_zh_extra.inl"
    };
    static constexpr BuiltinEntry kPropEntries[] = {
#include "menu_zh_props.inl"
    };
    static const auto kTable = []() {
        std::unordered_map<std::string_view, std::string_view> t;
        t.reserve((std::size(kBaseEntries) + std::size(kExtraEntries) + std::size(kPropEntries)) * 2u);
        for (const auto& e : kBaseEntries) {
            t.emplace(e.key, e.value);
        }
        for (const auto& e : kExtraEntries) {
            t.emplace(e.key, e.value);
        }
        for (const auto& e : kPropEntries) {
            t.emplace(e.key, e.value);
        }
        return t;
    }();
    return kTable;
}

bool starts_with(std::string_view s, std::string_view prefix) noexcept {
    return s.size() >= prefix.size() && s.substr(0u, prefix.size()) == prefix;
}

bool ends_with(std::string_view s, std::string_view suffix) noexcept {
    return s.size() >= suffix.size() && s.substr(s.size() - suffix.size()) == suffix;
}

// The opening quote is already consumed. Names can contain apostrophes and pipes.
std::size_t loadout_name_end(std::string_view text) noexcept {
    for (auto q = text.find('\''); q != std::string_view::npos; q = text.find('\'', q + 1)) {
        const auto after = text.substr(q + 1);
        if (after.empty() || after.starts_with(" | Vehicle: ") || after.starts_with(" | Plate: ") ||
            after.starts_with(" | Paint: ") || after.starts_with(" | Teleports to saved spot")) {
            return q;
        }
    }
    return std::string_view::npos;
}

// Handles dynamic counter / parameterized UI strings in zh-CN cleanly without
// needing thousands of hard-coded number combinations.
// Match composed text at the display boundary. Keep IDs, coordinates, paths and
// input values intact; never translate a bare model name or script argument.
std::string zh_bank_credit_limit_text(std::string_view key) {
    constexpr std::string_view pre = "BuckMe deposited +", post = " (account limit reached)";
    if (!key.starts_with(pre) || !key.ends_with(post) || key.size() <= pre.size() + post.size()) return {};
    const std::string_view amt = key.substr(pre.size(), key.size() - pre.size() - post.size());
    const bool numeric = amt.size() > 1 && amt.front() == '$' &&
        std::ranges::all_of(amt.substr(1), [](char c) { return (c >= '0' && c <= '9') || c == ','; });
    return numeric ? "BuckMe 已存入 +" + std::string(amt) + "（已达账户上限）" : std::string{};
}

std::string zh_transfer_refused_text(std::string_view key) {
    constexpr std::string_view pre = "Transfer refused: ";
    if (!key.starts_with(pre)) return {};
    static constexpr std::pair<std::string_view, std::string_view> kReasons[] = {
        {"From and To are the same bucket", "来源与目标账户相同"},
        {"Amount must be $1 to $999,999,999", "金额须在 $1 至 $999,999,999 之间"},
        {"Not enough money in the From bucket", "来源账户余额不足"},
        {"To bucket would go over its limit", "目标账户将超出额度上限"},
        {"BuckMe deposit submitted", "BuckMe 存款申请已提交"},
        {"BuckMe transaction unavailable on this build", "此版本不支持 BuckMe 交易"},
        {"Bank inventory not ready", "银行物品栏尚未就绪"},
        {"Invalid BuckMe deposit amount", "无效的 BuckMe 存款金额"},
        {"BuckMe account is full (limit grows with story)", "BuckMe 账户已满（额度随剧情进度提升）"},
        {"Game refused BuckMe deposit", "游戏拒绝了 BuckMe 存款"},
        {"BuckMe transaction faulted (disabled for session)", "BuckMe 交易异常（本次会话已禁用）"},
        {"Unknown", "未知原因"},
    };
    const std::string_view reason = key.substr(pre.size());
    for (const auto& [en, zh] : kReasons) {
        if (reason == en) return "转账被拒绝：" + std::string(zh);
    }
    return {};
}

std::string zh_stripped_outfit_text(std::string_view key) {
    constexpr std::string_view pre = "Stripped ";
    if (!key.starts_with(pre) || key.size() <= pre.size()) return {};
    const auto& tbl = builtin_zh_cn_table();
    const auto tr_part = [&tbl](std::string_view s) -> std::string {
        const auto it = tbl.find(s);
        return it == tbl.end() ? std::string(s) : std::string(it->second);
    };
    const std::string_view body = key.substr(pre.size());
    for (const std::string_view suf : {std::string_view(" items)"), std::string_view(" item)")}) {
        if (!body.ends_with(suf)) continue;
        const std::string_view stem = body.substr(0, body.size() - suf.size());
        const auto open = stem.rfind(" (");
        if (open != std::string_view::npos && open > 0 && open + 2 < stem.size()) {
            const std::string_view n = stem.substr(open + 2);
            if (std::ranges::all_of(n, [](char c) { return c >= '0' && c <= '9'; }))
                return "已卸下：" + tr_part(stem.substr(0, open)) + "（" + std::string(n) + " 件）";
        }
        break;
    }
    return "已卸下：" + tr_part(body);
}

std::string zh_criminal_profile_text(std::string_view key) {
    const auto& tbl = builtin_zh_cn_table();
    const auto tr_part = [&tbl](std::string_view s) -> std::string {
        const auto it = tbl.find(s);
        return it == tbl.end() ? std::string(s) : std::string(it->second);
    };
    const auto valid_tier = [](std::string_view tier) {
        return tier == "Professional" || tier == "Hardened" || tier == "Violent" ||
               tier == "Psycho" || tier == "Irredeemable";
    };
    for (const std::string_view who : {std::string_view("Jason"), std::string_view("Lucia")}) {
        if (!key.starts_with(who)) continue;
        const std::string_view rest = key.substr(who.size());
        constexpr std::string_view already = " is already ";
        if (rest.starts_with(already)) {
            const auto tier = rest.substr(already.size());
            if (valid_tier(tier)) return tr_part(who) + "当前已是" + tr_part(tier);
            continue;
        }
        constexpr std::string_view set_mid = "'s Criminal Profile set to ", set_post = " (story save)";
        if (rest.starts_with(set_mid) && rest.ends_with(set_post)) {
            if (rest.size() > set_mid.size() + set_post.size()) {
                const auto tier = rest.substr(set_mid.size(), rest.size() - set_mid.size() - set_post.size());
                if (valid_tier(tier))
                    return "已将" + tr_part(who) + "的犯罪档案设为" + tr_part(tier) + "（剧情存档）";
            }
            continue;
        }
        constexpr std::string_view lock_mid = "'s Criminal Profile locked on ";
        if (rest.starts_with(lock_mid)) {
            const auto tail = rest.substr(lock_mid.size());
            const auto lp = tail.rfind(" (");
            if (lp != std::string_view::npos && tail.ends_with(")") && lp > 0 && tail.size() - lp > 3) {
                const auto tier = tail.substr(0, lp);
                const auto score = tail.substr(lp + 2, tail.size() - lp - 3);
                const bool num_ok = std::ranges::all_of(score, [](char c) { return (c >= '0' && c <= '9') || c == '.' || c == '-'; });
                if (valid_tier(tier) && !score.empty() && num_ok)
                    return tr_part(who) + "的犯罪档案已锁定为" + tr_part(tier) + "（数值 " + std::string(score) + "）";
            }
        }
    }
    return {};
}

template <typename LabelFn>
std::string zh_entity_status_suffix(std::string_view key, const LabelFn& tr_label) {
    const auto digits = [](std::string_view n) {
        return !n.empty() && std::ranges::all_of(n, [](char c) { return c >= '0' && c <= '9'; });
    };
    const auto tr_target = [&](std::string_view target) -> std::string {
        for (const auto& [en_pre, zh_pre] : {
            std::pair{std::string_view("Bodyguard "), std::string_view("保镖 ")},
            std::pair{std::string_view("Ped "), std::string_view("角色 ")},
            std::pair{std::string_view("Vehicle "), std::string_view("载具 ")},
            std::pair{std::string_view("Prop "), std::string_view("物体 ")},
        }) {
            if (target.starts_with(en_pre)) {
                const std::string_view id = target.substr(en_pre.size());
                if (digits(id)) return std::string(zh_pre) + std::string(id);
            }
        }
        return tr_label(target);
    };
    for (const auto& [suffix, zh_state] : {
        std::pair{std::string_view(" collision ON"), std::string_view("碰撞已开启")},
        std::pair{std::string_view(" collision OFF"), std::string_view("碰撞已关闭")},
        std::pair{std::string_view(" unfrozen"), std::string_view("已解冻")},
        std::pair{std::string_view(" frozen"), std::string_view("已冻结")},
        std::pair{std::string_view(" visible"), std::string_view("已设为可见")},
        std::pair{std::string_view(" hidden"), std::string_view("已隐藏")},
    }) {
        if (key.ends_with(suffix) && key.size() > suffix.size())
            return tr_target(key.substr(0, key.size() - suffix.size())) + "，" + std::string(zh_state);
    }
    for (const auto& [suffix, zh_msg] : {
        std::pair{std::string_view(" is not ready for switch right now"), std::string_view("当前尚未就绪，暂时无法切换")},
        std::pair{std::string_view(" is not spawned nearby (Path A requires live ped)"), std::string_view("附近尚未生成（方式 A 需要附近已存在的角色模型）")},
    }) {
        if (key.ends_with(suffix) && key.size() > suffix.size())
            return tr_target(key.substr(0, key.size() - suffix.size())) + "，" + std::string(zh_msg);
    }
    return {};
}

std::string zh_menu_fields(std::string_view key) {
    using V = std::string_view;
    const auto tr = [](V part) {
        const auto& table = builtin_zh_cn_table();
        const auto it = table.find(part);
        return std::string(it == table.end() ? part : it->second);
    };
    const auto between = [key](V pre, V post) -> V {
        if (key.size() <= pre.size() + post.size() || !key.starts_with(pre) || !key.ends_with(post)) return {};
        return key.substr(pre.size(), key.size() - pre.size() - post.size());
    };
    const auto num = [](V n) { return !n.empty() && n.find_first_not_of("0123456789.-") == V::npos; };
    const auto replace = [](std::string& text, V from, V to) {
        if (auto i = text.find(from); i != V::npos) text.replace(i, from.size(), to);
    };
    if (key == "Remove Amount...") return "减少金额...";
    if (auto s = zh_entity_status_suffix(key, [](std::string_view part) -> std::string {
            const auto& tbl = builtin_zh_cn_table();
            const auto it = tbl.find(part);
            return it == tbl.end() ? std::string(part) : std::string(it->second);
        }); !s.empty()) return s;
    if (auto s = zh_bank_credit_limit_text(key); !s.empty()) return s;
    if (auto s = zh_transfer_refused_text(key); !s.empty()) return s;
    if (auto s = zh_stripped_outfit_text(key); !s.empty()) return s;
    if (auto s = zh_criminal_profile_text(key); !s.empty()) return s;
    for (V road : {"On Road", "Off Road"}) {
        if (!key.starts_with(road) || !key.substr(road.size()).starts_with(" | ")) continue;
        const auto speed = key.substr(road.size() + 3);
        if (speed == "N/A") return tr(road) + " · 无数据";
        if (speed.ends_with(" MPH") && num(speed.substr(0, speed.size()-4)))
            return tr(road) + " · " + std::string(speed.substr(0,speed.size()-4)) + " 英里/小时";
    }
    if (key.ends_with(" MPH") && key.find(" KM/H | ") != V::npos) {
        std::string v(key);
        replace(v, " KM/H | ", " 公里/小时 · ");
        replace(v, " MPH", " 英里/小时");
        return v;
    }
    if (key.ends_with(" rad") && key.find(" deg / ") != V::npos) {
        std::string v(key);
        replace(v, " deg / ", " 度 / ");
        replace(v, " rad", " 弧度");
        return v;
    }
    if (key.starts_with("JASON (0x")) return "杰森 "+std::string(key.substr(6));
    if (key.starts_with("LUCIA (0x")) return "露西娅 "+std::string(key.substr(6));
    if (key.starts_with("Unknown (0x")) return "未知 " + std::string(key.substr(8));
    if (key.starts_with("Now: ")) return "当前：" + tr(key.substr(5));
    if (key.starts_with("Law pursuers: ")) return "追捕人数：" + std::string(key.substr(14));
    if (key.ends_with(" / 6 Stars")) return std::string(key.substr(0,key.size()-6)) + " 星";
    if (auto x=between("Rescans ", " for active, disabled, and example .luau mods."); !x.empty())
        return "重新扫描已启用、停用和示例脚本：" + std::string(x);
    if (auto x=between("Expected folder: ", ". Create it and choose Refresh List."); !x.empty())
        return "请创建文件夹并刷新列表：" + std::string(x);
    if (auto x=between("", " found"); num(x)) return "找到 " + std::string(x) + " 项";
    if (auto x=between("", " active"); num(x)) return std::string(x) + " 个运行中";
    if (auto x=between("", " via safe ground-sweep teleport."); !x.empty()) {
        if (const auto i=x.find(" — ("); i!=V::npos) return tr(x.substr(0,i)) + std::string(x.substr(i)) + "，探测地面后传送。";
    }
    if (auto x=between("Verified 1.0.2.1 surface anchor ", " with collision & ground probe."); !x.empty())
        return "已验证的地面定位点 " + std::string(x) + "，加载碰撞数据并探测地面。";
    if (auto x=between("Plays '", " in place via TASK_START_SCENARIO_IN_PLACE_HASH."); !x.empty()) {
        // Keep the "(0xHASH)" field so description searches by hash still match.
        const auto quote = x.find('\'');
        std::string v = "原地播放场景动作：" + std::string(x.substr(0,quote));
        if (quote != V::npos && quote + 1 < x.size()) v += std::string(x.substr(quote+1));
        return v + "。";
    }
    if (auto x=between("Enter: Play | Right/F7/X: Toggle Favorite | Key: ", ""); !x.empty())
        return "回车播放，右方向键、F7 或 X 切换收藏。动作标识：" + std::string(x);
    if (auto x=between("Enter to spawn '","]."); !x.empty()) {
        if (const auto i=x.find("' as bodyguard ["); i!=V::npos)
            return "回车生成保镖：" + std::string(x.substr(0,i)) + " [" + std::string(x.substr(i+16)) + "]。";
        if (const auto i=x.find("' as an NPC ["); i!=V::npos)
            return "回车生成 NPC：" + std::string(x.substr(0,i)) + " [" + std::string(x.substr(i+13)) + "]。";
    }
    if (auto x=between("Spawn '"," as bodyguard."); !x.empty()) return "生成保镖：" + std::string(x.substr(0,x.find('\''))) + "。";
    constexpr V spawn = " | Enter to spawn as bodyguard [";
    if (auto i=key.find(spawn); i!=V::npos)
        return tr(key.substr(0,i)) + " · 回车生成保镖 [" + std::string(key.substr(i+spawn.size()));
    if (key.starts_with("Script: ") || key.starts_with("Bare script: ")) {
        std::string v(key);
        replace(v, "Bare script: ", "脚本：");
        replace(v, "Script: ", "脚本：");
        replace(v, " | Stage 1 hash: ", " · 阶段 1 哈希值：");
        replace(v, " | Stage 1: ", " · 阶段 1：");
        replace(v, " | Tier: ", " · 状态：");
        replace(v, " | Start Warp Available", " · 可传送至起点");
        replace(v, "none (stage 0 only)", "无（仅阶段 0）");
        replace(v, "：none", "：无");
        for (V status : {"UNTESTED","VERIFIED","CRASH RISK","NO THREAD","LAUNCHER"}) replace(v,status,tr(status));
        return v;
    }
    if (key.starts_with("Stage 1 (0x")) return "阶段 1 " + std::string(key.substr(8));
    if (key.starts_with("Custom (0x")) return "自定义 " + std::string(key.substr(7));
    if (auto x=between("Teleports near "," so open-world intro scenes & launchers stream in cleanly."); !x.empty()) {
        constexpr V split = " start trigger ";
        if (auto i=x.find(split);i!=V::npos)
            return "传送至《" + tr(x.substr(0,i)) + "》起点附近 " + std::string(x.substr(i+split.size())) + "，加载开场场景。";
    }
    if (key.starts_with("WAIT ") && key.ends_with("s") && num(between("WAIT ", "s")))
        return "等待 " + std::string(between("WAIT ", "s")) + " 秒";
    if (auto x=between("LOADED ("," arg)");num(x)) return "已加载（" + std::string(x) + " 个参数）";
    if (auto x=between("Loaded "," weather types");num(x)) return "已加载 " + std::string(x) + " 种天气";
    if (auto x=between("Found "," .luau script(s)");num(x)) return "找到 " + std::string(x) + " 个脚本";
    if (auto x=between("Found "," nearby NPC(s)");num(x)) return "附近有 " + std::string(x) + " 个 NPC";
    if (auto x=between("Found "," human-scale world prop(s)");num(x)) return "找到 " + std::string(x) + " 个常规物体";
    if (auto x=between("Discovered "," loaded ped model(s)");num(x)) return "找到 " + std::string(x) + " 个已加载的角色模型";
    if (auto x=between("Enter: Play | Right/F7/X: Unfavorite | Key: ",""); !x.empty())
        return "回车播放，右方向键、F7 或 X 取消收藏。动作标识：" + std::string(x);
    if (auto x=between("Permanently removes '","' from vise-menu-settings.json.");!x.empty())
        return "永久删除书签“" + std::string(x) + "”。";
    if (auto x=between("Permanently deletes loadout '","' from loadouts.json.");!x.empty())
        return "永久删除配置“" + std::string(x) + "”。";
    if (auto x=between("Apply loadout '"," (Right/F7/X: Delete)");!x.empty()) {
        const auto close = loadout_name_end(x);
        if (close != V::npos) {
            std::string rest(x.substr(close + 1));
            replace(rest, " | Vehicle: ", " · 载具：");
            replace(rest, " | Plate: ", " · 车牌：");
            replace(rest, " | Paint: ", " · 车漆：");
            replace(rest, " | Teleports to saved spot", " · 传送到保存地点");
            return "应用配置“" + std::string(x.substr(0, close)) + "”" + rest + "（右方向键、F7 或 X 删除）";
        }
    }
    if (key.ends_with(" | Enter/A: Safe Warp | X/F7: Delete spot.") ||
        key.ends_with(" | Enter/A: Async Warp | X/F7/Right: Delete bookmark.")) {
        auto loc=key.substr(0,key.rfind(" | Enter/A:"));
        auto i=loc.find(" (");
        if (i!=V::npos) {
            std::string info(loc.substr(i));
            replace(info," deg)"," 度）");
            return tr(loc.substr(0,i)) + info + (key.ends_with("spot.") ?
                " · 回车/A 传送，X/F7 删除地点。" : " · 回车/A 传送，X/F7/右方向键删除书签。");
        }
    }
    if (auto x=between("SCRIPTS ("," DISABLED)"); !x.empty()) {
        std::string v(x);
        replace(v," ACTIVE / "," 个已启用，");
        return "脚本（"+v+" 个已停用）";
    }
    if (auto x=between("Place .luau files in ",".");!x.empty()) {
        std::string v(x);
        replace(v," or install one from Import / Install Example Mod","，或从示例列表安装");
        return "请将 .luau 文件放到 "+v+"。";
    }
    if (key.starts_with("[ACTIVE] ") || key.starts_with("[DISABLED] ")) {
        std::string v(key);
        replace(v,"[ACTIVE] ","[已启用] ");
        replace(v,"[DISABLED] ","[已停用] ");
        replace(v,", >64 KB limit!", "，超出 64 KB 限制！");
        replace(v," - Enter/A: Disable | X/F7: Hot-Reload."," · 回车/A 停用，X/F7 热重载。");
        replace(v," - Enter/A: Enable & hot-load live."," · 回车/A 启用并立即加载。");
        return v;
    }
    if (auto x=between("Copies examples/"," into scripts/ to activate it live."); !x.empty())
        return "将示例 "+std::string(x)+" 复制到脚本目录并启用。";
    if (auto x=between(""," is already active in scripts/."); !x.empty()) return std::string(x)+" 已启用。";
    if (auto x=between(""," is already installed in scripts/.disabled/ - toggle it ON in Luau Scripts."); !x.empty())
        return std::string(x)+" 已安装，前往 Luau 脚本页面启用。";
    if (auto x=between("Radio Station: ",""); !x.empty()) {
        std::string v(x);
        replace(v," | Unlocked: "," · 已解锁：");
        replace(v,"OFF","关闭");
        return "电台："+v;
    }
    if (auto x=between("Wallet: ",""); !x.empty()) {
        std::string v(x);
        replace(v," | Bank: "," · 银行：");
        replace(v," | Stash: "," · 藏款：");
        return "钱包："+v;
    }
    if (key.ends_with(" items") && key.find(" menus / ")!=V::npos) {
        std::string v(key);
        replace(v," menus / "," 个菜单 / ");
        replace(v," items"," 项");
        return v;
    }
    for (V tag : {"Bank","Stash","Wallet"}) {
        if (key.find(tag)==V::npos) continue;
        if (key.starts_with("Reads your current CURRENCY_CASH")) return "读取所选账户的当前现金余额。";
        if (key.starts_with("Updates ") && key.find(" cash. Wallet limit:")!=V::npos)
            return "更新"+tr(tag)+"的现金。钱包限额为 100 万美元，超限时可减少或重设余额。";
        if (auto i=key.find(" a typed amount (");i!=V::npos) {
            const auto action=key.starts_with("Adds") ? "增加" : key.starts_with("Removes") ? "扣除" : "设置";
            return std::string(action)+tr(tag)+"的现金。允许输入美元符号和逗号，钱包上限为 100 万美元。";
        }
    }
    if (auto x=between("Active: ", ""); !x.empty() &&
        (x.find(" | Partner: ") != V::npos || x.find(" | Lock: ") != V::npos || x.find(" (TID ") != V::npos)) {
        std::string v(x);
        replace(v," | Partner: "," · 同伴：");
        replace(v," | Lock: "," · 锁定：");
        replace(v," (TID "," (线程 ");
        return "当前："+v;
    }
    if (auto x=between("Requested graceful exit for "," (30s cooldown started)"); !x.empty())
        return "已请求结束"+tr(x)+"，进入 30 秒冷却。";
    if (auto x=between(""," fav"); num(x)) return std::string(x)+" 项收藏";
    if (auto x=between("Time Scale: ","x"); num(x)) return "时间倍率："+std::string(x)+" 倍";
    if (auto x=between(""," deg/s");num(x)) return std::string(x)+" 度/秒";
    if (auto x=between(""," deg");num(x)) return std::string(x)+" 度";
    if (auto x=between(""," km/h");num(x)) return std::string(x)+" 公里/小时";
    if (auto x=between("","m");num(x)) return std::string(x)+" 米";
    if (key.starts_with("INSPECT #")) return "查看物体 "+std::string(key.substr(8));
    if (auto x=between("Enter: Spawn right in front of you [","].");!x.empty()) return "回车在身前生成 ["+std::string(x)+"]。";
    if (auto x=between("Removes all "," tracked spawned objects.");num(x)) return "删除已记录的全部 "+std::string(x)+" 个物体。";
    if (auto x=between("LOADED WEATHER TYPES (",")");num(x)) return "已加载的天气类型（"+std::string(x)+"）";
    if (auto x=between("","% OK");!x.empty() && key.starts_with("[")) return std::string(x)+"% 正常";
    if (auto x=between("","% HIGH");!x.empty() && key.starts_with("[")) return std::string(x)+"% 偏高";
    if (key.starts_with("Weather 0x")) return "天气 "+std::string(key.substr(8));
    if (auto x=between("Current Profile (",")");!x.empty()) return "当前档案（"+tr(x)+"）";
    if (auto x=between(""," (disk save failed)");!x.empty()) return "保存到磁盘失败："+std::string(x);
    // Cash bucket labels (Wallet / Bank / Stash) and wallet limit suffixes.
    for (V tag : {V("Wallet"), V("Bank"), V("Stash")}) {
        const std::string cash_colon = std::string(tag) + " Cash: ";
        if (key.starts_with(cash_colon) && key.size() > cash_colon.size()) {
            std::string rest(key.substr(cash_colon.size()));
            std::string note;
            constexpr V cap_suffix = " (wallet cap $1,000,000)";
            constexpr V clamp_suffix = " (clamped to safe range)";
            if (rest.ends_with(cap_suffix)) { rest.resize(rest.size() - cap_suffix.size()); note = "（钱包上限 $1,000,000）"; }
            else if (rest.ends_with(clamp_suffix)) { rest.resize(rest.size() - clamp_suffix.size()); note = "（已限制在安全范围内）"; }
            return tr(tag) + "现金：" + rest + note;
        }
        const std::string inv_unavailable = std::string(tag) + " cash inventory unavailable";
        if (key == inv_unavailable) return tr(tag) + "现金余额不可用";
        const std::string read_simple = std::string(tag) + " cash";
        const std::string read_native = read_simple + " (requires VISE::_ADD_CASH)";
        if (key == std::string("Could not read ") + read_native)
            return std::string("无法读取") + tr(tag) + "现金（需要 VISE::_ADD_CASH）";
        if (key == std::string("Could not update ") + read_simple + " (requires VISE::_ADD_CASH)")
            return std::string("无法更新") + tr(tag) + "现金（需要 VISE::_ADD_CASH）";
        if (key == std::string("Could not update ") + std::string(tag) + " cash and HUD (requires VISE::_ADD_CASH)")
            return std::string("无法更新") + tr(tag) + "现金与 HUD（需要 VISE::_ADD_CASH）";
        if (key == std::string("Could not read ") + read_simple)
            return std::string("无法读取") + tr(tag) + "现金";
        if (key == std::string("Could not update ") + std::string(tag) + " cash")
            return std::string("无法更新") + tr(tag) + "现金";
    }
    if (key.starts_with("Could not read ") && key.ends_with(" cash (requires VISE::_ADD_CASH)")) {
        constexpr V read_pre = "Could not read ", read_post = " cash (requires VISE::_ADD_CASH)";
        const auto body = key.substr(read_pre.size(), key.size() - read_pre.size() - read_post.size());
        if (const auto sep = body.find(" / "); sep != V::npos) {
            const auto from = body.substr(0, sep), to = body.substr(sep + 3);
            const auto known = [](V b) { return b == "Wallet" || b == "Bank" || b == "Stash"; };
            if (known(from) && known(to)) return std::string("无法读取") + tr(from) + "与" + tr(to) + "的现金（需要 VISE::_ADD_CASH）";
        }
    }
    if (key.starts_with("Could not update ") && key.ends_with(" cash (requires VISE::_ADD_CASH)")) {
        constexpr V upd_pre = "Could not update ", upd_post = " cash (requires VISE::_ADD_CASH)";
        const auto body = key.substr(upd_pre.size(), key.size() - upd_pre.size() - upd_post.size());
        if (const auto sep = body.find(" / "); sep != V::npos) {
            const auto from = body.substr(0, sep), to = body.substr(sep + 3);
            const auto known = [](V b) { return b == "Wallet" || b == "Bank" || b == "Stash"; };
            if (known(from) && known(to)) return std::string("无法更新") + tr(from) + "与" + tr(to) + "的现金（需要 VISE::_ADD_CASH）";
        }
    }
    if (auto x = between("Refilled ammo for ", " weapons"); num(x)) return "已为 " + std::string(x) + " 把武器补满弹药";
    if (auto x = between("Refilled ammo for ", " weapon"); num(x)) return "已为 " + std::string(x) + " 把武器补满弹药";
    if (auto x = between("", " dicts"); num(x)) return std::string(x) + " 个字典";
    static constexpr std::pair<V,V> prefixes[] = {
        {"Could not send command for ", "无法发送命令："},
        {"Invalid vehicle model: ", "载具模型无效："},
        {"Cloning ", "正在复制："},
        {"Loading prop set: ", "正在加载物体方案："},
        {"Loading terrain for ", "正在加载地面："},
        {"Loading prop ", "正在加载物体："},
        {"Loading ped model ", "正在加载角色模型："},
        {"Loading ", "正在加载："},
        {"Spawning bodyguard: ", "正在生成保镖："},
        {"Spawning NPC: ", "正在生成 NPC："},
        {"Spawning ", "正在生成："},
        {"Weapon not loaded in build: ", "此版本未载入该装备："},
        {"Acquiring ", "正在获取："},
        {"Inventory rejected ", "物品栏拒绝接收："},
        {"Inventory did not confirm ", "物品栏未确认："},
        {"Refilled ammo for ", "已补充弹药："},
        {"Atmosphere: ", "环境预设："},
        {"Saved bookmark: ", "已保存书签："},
        {"Saved spot: ", "已保存地点："},
        {"Already playing as ", "当前已是："},
        {"Switched protagonist to ", "已切换主角："},
        {"Loaded preset: ", "已加载预设："},
        {"Applied preset: ", "已应用预设："},
        {"Preset rejected on this vehicle: ", "当前载具不接受此预设："},
        {"No runtime presets returned for ", "未找到该载具的运行时预设："},
        {"Cash Bucket: ", "资金账户："},
        {"Transfer Amount: ", "转账金额："},
        {"Transfer refused: ", "转账被拒绝："},
        {"Relationship: ", "关系值："},
        {"Relationship set to ", "关系值已设为："},
        {"Relationship apply sent ", "已发送关系设置："},
        {"Law exemption for ", "执法豁免时长："},
        {"Requested paint preset: ", "已请求车漆预设："},
        {"Installed mod part: ", "已安装改装件："},
        {"Removed mod part: ", "已拆除改装件："},
        {"License plate set to ", "车牌已设为："},
        {"Teleported forward ", "已向前传送："},
        {"Teleported up ", "已向上传送："},
        {"Scenario: ", "场景动作："},
        {"Deleted saved spot: ", "已删除保存地点："},
        {"Deleted bookmark: ", "已删除书签："},
        {"Free-Cam Speed: ", "自由镜头速度："},
        {"Radio Station: ", "电台："},
        {"Tuned vehicle radio: ", "已切换车载电台："},
        {"Weather: ", "天气："},
        {"PostFX ON: ", "已开启后期效果："},
        {"PostFX OFF: ", "已关闭后期效果："},
        {"Timecycle: ", "环境滤镜："},
        {"Time: ", "时间："},
        {"Missing: ", "缺少："},
        {"Examples available: ", "可用示例："},
        {"Saved loadout (disk write failed): ", "配置已暂存，但写入磁盘失败："},
        {"Saved loadout: ", "已保存配置："},
        {"Deleted loadout: ", "已删除配置："},
        {"Noclip Hotkey: ", "穿墙飞行快捷键："},
        {"Freecam Hotkey: ", "自由镜头快捷键："},
        {"Waypoint TP Hotkey: ", "导航点传送快捷键："},
        {"Heal & Repair Hotkey: ", "治疗和修复快捷键："},
        {"First-Person Hotkey: ", "第一人称快捷键："},
        {"Object model not valid in build: ", "当前版本中的物体模型无效："},
        {"Teleported to ", "已传送至："},
        {"Ground snap failed for ", "物体贴地失败："},
        {"Invalid or unshipped ped model: ", "模型无效或未发布："},
        {"Model is not a valid ped: ", "不是有效的角色模型："},
        {"NPC spawn timed out: ", "NPC 生成超时："},
        {"Engine refused NPC spawn: ", "引擎拒绝生成 NPC："},
        {"NPC spawn failed: ", "NPC 生成失败："},
        {"NPC outfit removal failed: ", "NPC 服装移除失败："},
        {"NPC outfit stripped: ", "已移除 NPC 服装："},
        {"NPC outfit removal queued: ", "已排队移除 NPC 服装："},
        {"NPC outfit request not armed: ", "NPC 服装移除请求未就绪："},
        {"No matching outfit items found: ", "未找到匹配的服装物品："},
        {"Deleted NPC: ", "已删除 NPC："},
        {"Select another style to replace: ", "请选择其他款式进行替换："},
        {"Unequipped: ", "已卸下："},
        {"Could not unequip: ", "无法卸下："},
        {"Equipped: ", "已穿戴："},
        {"Failed to equip ", "穿戴失败："},
        {"Story wardrobe unavailable for ", "当前角色无法使用剧情衣柜："},
        {"Unlocking & equipping: ", "正在解锁并穿戴："},
        {"Not currently worn: ", "当前未穿戴："},
        {"Failed to update wardrobe item: ", "更新衣柜物品失败："},
        {"Failed to unlock wardrobe item: ", "解锁衣柜物品失败："},
        {"Engine refused wardrobe grant: ", "无法获得衣柜物品："},
        {"Unlocked & equipped: ", "已解锁并穿戴："},
        {"Unlocked (equip failed): ", "已解锁，但穿戴失败："},
        {"Unlocked item (select again to equip): ", "已解锁，再次选择即可穿戴："},
        {"Copied outfit from ", "已复制穿搭，来源："},
        {"Applied preset outfit: ", "已应用穿搭预设："},
        {"Preset outfit not accepted: ", "穿搭预设不可用："},
        {"Item incompatible with ped: ", "物品与角色不兼容："},
        {"Nothing worn in slot: ", "该部位目前未穿戴物品："},
        {"Facial mood: ", "面部表情："},
        {"Anim dict not found in 1.0.2.1: ", "当前版本找不到动画字典："},
        {"Anim dict not found: ", "未找到动画字典："},
        {"Streaming NPC anim dict ", "正在加载 NPC 动画字典："},
        {"Streaming anim dict ", "正在加载动画字典："},
        {"Playing NPC anim: ", "正在播放 NPC 动画："},
        {"Playing anim: ", "正在播放动画："},
        {"Timed out loading NPC anim dict ", "加载 NPC 动画字典超时："},
        {"Timed out loading anim dict ", "加载动画字典超时："},
        {"NPC anim did not start: ", "NPC 动画未能播放："},
        {"NPC Anim: ", "NPC 动画："},
        {"Anim Dict set: ", "动画字典已设为："},
        {"Anim Clip set: ", "动画片段已设为："},
        {"Anim: ", "动画："},
        {"Favorited: ", "已收藏："},
        {"Unfavorited: ", "已取消收藏："},
        {"Script not in 1.0.2.1 store: ", "此版本未找到该脚本："},
        {"Streaming script ", "正在加载脚本："},
        {"Timed out streaming mission script ", "任务脚本加载超时："},
        {"Script start returned no thread for ", "脚本未能启动线程："},
        {"Custom stage hash set: ", "自定义阶段哈希值："},
        {"Active vehicle: ","当前载具："},
        {"Active vehicle 64-bit MurmurHash3 model key: ","载具模型哈希值（64 位）："},
        {"Open Object Inspector for ","查看物体："},
        {"Refused symlinked or non-directory scripts path: ","脚本目录无效或为符号链接："},
        {"Spawn preset: ","生成预设："},
        {"Spawn verified preset: ","生成预设："},
        {"LOADED (","已加载（"},
        {"Vehicle spawn failed: ", "载具生成失败："},
        {"Vehicle spawn rejected: ", "载具生成被拒绝："},
        {"Could not apply vehicle preset: ", "无法应用载具预设："},
        {"Siren: ", "警笛："},
        {"Luau scripts: ", "Luau 脚本："},
        {"Transfer failed: could not take from ", "转账失败：无法从以下账户扣款 "},
        {"Transfer failed: could not add to ", "转账失败：无法存入以下账户 "},
        {"Prop spawn timed out: ", "物体生成超时："},
        {"Prop didn't load: ", "物体未加载："},
        {"Object task spawner unavailable for ", "物体任务生成器不可用："},
        {"Prop task spawner unavailable for ", "物体任务生成器不可用："},
        {"Prop spawn refused by engine: ", "引擎拒绝生成物体："},
        {"Prop spawn failed: ", "物体生成失败："},
        {"Prop spawned (handle not captured): ", "物体已生成（未捕获句柄）："},
        {"Spawned prop: ", "已生成物体："},
        {"Ped model morph timed out: ", "角色模型变形超时："},
        {"Ped task spawner unavailable for ", "角色任务生成器不可用："},
        {"Engine refused ped spawn: ", "引擎拒绝生成角色："},
        {"Ped spawn failed/timed out: ", "角色生成失败/超时："},
        {"Ped spawn returned active player handle for ", "角色生成返回了当前玩家句柄："},
        {"Ped spawn returned active player ped: ", "角色生成返回了当前玩家角色："},
        {"Model morph rejected by engine: ", "引擎拒绝模型变形："},
        {"Player switch did not settle for: ", "玩家切换未完成："},
        {"Bodyguard spawn timed out: ", "保镖生成超时："},
        {"Engine refused bodyguard spawn: ", "引擎拒绝生成保镖："},
        {"Bodyguard spawn failed: ", "保镖生成失败："},
        {"Wardrobe item update failed for ", "衣柜物品更新失败："},
        {"Random outfit: equipping ", "随机服装：正在装备 "},
        {"Outfit request not armed for ", "服装请求未就绪："},
        {"Custom submenu registered by ", "自定义子菜单注册来源："},
        {"Disabled script not found: ", "未找到已禁用脚本："},
        {"Already active: ", "已处于运行状态："},
        {"Active script not found: ", "未找到运行中的脚本："},
        {"Disabled copy already exists: ", "已存在同名禁用副本："},
        {"Failed to read timestamp: ", "读取时间戳失败："},
        {"Failed to touch script: ", "刷新脚本时间戳失败："},
        {"Created starter script: ", "已创建启动脚本："},
        {"Example script not found: ", "未找到示例脚本："},
        {"Already installed (disabled): ", "已安装（已禁用）："},
        {"Failed to install example: ", "安装示例失败："},
        {"Installed & activated ", "已安装并启用："},
        {"Failed to write ", "写入失败："},
        {"Failed to flush ", "刷新写入失败："},
    };
    // Templates that carry a trailing field must win over the generic prefixes
    // below, otherwise the prefix swallows the English suffix.
    if (auto x=between("Law exemption for ", " s");num(x)) return "执法豁免时长："+std::string(x)+" 秒";
    if (auto x=between("Law exemption for ", " min");num(x)) return "执法豁免时长："+std::string(x)+" 分钟";
    if (auto x=between("Inventory rejected "," (slots full?)");!x.empty())
        return "物品栏拒绝接收："+tr(x)+"（槽位可能已满）";
    if (auto x=between("Spawning NPC: ", "..."); !x.empty())
        return "正在生成 NPC：" + tr(x) + "...";
    if (auto x=between("Spawned NPC: ", ")"); !x.empty()) {
        if (const auto pos = x.rfind(" (tracked: "); pos != V::npos && num(x.substr(pos + 11u))) {
            return "已生成 NPC：" + tr(x.substr(0u, pos)) + "（已追踪：" + std::string(x.substr(pos + 11u)) + "）";
        }
    }
    if (auto x=between("NPC spawner unavailable (", ")"); !x.empty()) {
        return "NPC 生成器不可用（" + (x == "unknown" ? std::string("未知原因") : std::string(x)) + "）";
    }
    if (auto x=between("Deleted ", " spawned NPC(s)"); num(x)) {
        return "已删除 " + std::string(x) + " 个已生成的 NPC";
    }
    if (key.starts_with("Deleted ") && key.ends_with(" NPC(s)")) {
        constexpr V mid = " spawned NPC(s); failed to delete ";
        if (const auto pos = key.find(mid); pos != V::npos) {
            const auto del_n = key.substr(8u, pos - 8u);
            const auto fail_n = key.substr(pos + mid.size(), key.size() - (pos + mid.size()) - 7u);
            if (num(del_n) && num(fail_n)) {
                return "已删除 " + std::string(del_n) + " 个已生成的 NPC；" + std::string(fail_n) + " 个删除失败";
            }
        }
    }
    if (auto x=between("Found ", " unlisted / standout)"); !x.empty()) {
        constexpr V live_mid = " live preset(s) (";
        if (const auto pos = x.find(live_mid); pos != V::npos) {
            const auto total = x.substr(0u, pos);
            const auto unlisted = x.substr(pos + live_mid.size());
            if (num(total) && num(unlisted)) {
                return "找到 " + std::string(total) + " 个实时预设（" + std::string(unlisted) + " 个未收录 / 特色）";
            }
        }
        constexpr V for_mid = " preset(s) for ";
        if (const auto pos = x.find(for_mid); pos != V::npos) {
            const auto total = x.substr(0u, pos);
            const auto rest = x.substr(pos + for_mid.size());
            if (const auto lp = rest.rfind(" ("); lp != V::npos) {
                const auto veh = rest.substr(0u, lp);
                const auto unlisted = rest.substr(lp + 2u);
                if (num(total) && !veh.empty() && num(unlisted)) {
                    return "为 " + tr(veh) + " 找到 " + std::string(total) + " 个预设（" + std::string(unlisted) + " 个未收录 / 特色）";
                }
            }
        }
    }
    if (key.starts_with("Runtime Preset ") && key.size() > 15u) {
        return "运行时预设 " + std::string(key.substr(15u));
    }
    if (auto x=between("", " dicts"); num(x)) {
        return std::string(x) + " 个字典";
    }
    if (auto x=between("Play on this NPC | Key: ", ""); !x.empty()) {
        return "在此 NPC 上播放 · 动作标识：" + std::string(x);
    }
    if (key.starts_with("No parsed clips. Dict hash ")) {
        std::string rest(key.substr(27u));
        replace(rest, " strIdx ", " · 流索引 ");
        return "未解析到动作片段。字典哈希 " + rest;
    }
    if (const auto pos = key.find(" clip(s). Dict hash "); pos != V::npos && num(key.substr(0u, pos))) {
        return std::string(key.substr(0u, pos)) + " 个动作片段。字典哈希 " + std::string(key.substr(pos + 20u));
    }
    if (key.starts_with("hash 0x") && key.find("  strIdx ") != V::npos) {
        std::string v(key.substr(5u));
        replace(v, "  strIdx ", " · 流索引 ");
        return "哈希 " + v;
    }
    if (key.starts_with("Play on this NPC. Clip hash ") && key.ends_with("s")) {
        std::string rest(key.substr(28u, key.size() - 29u));
        replace(rest, "  duration ", " · 时长 ");
        return "在此 NPC 上播放。片段哈希 " + rest + " 秒";
    }
    if (key.starts_with("Play on the player ped. Clip hash ") && key.ends_with("s")) {
        std::string rest(key.substr(34u, key.size() - 35u));
        replace(rest, "  duration ", " · 时长 ");
        return "在玩家角色上播放。片段哈希 " + rest + " 秒";
    }
    if (auto x=between("Streamed packs refreshed: ", " clip dictionary"); num(x)) {
        return "已刷新流式动作包：" + std::string(x) + " 个动作片段字典";
    }
    if (auto x=between("Streamed packs refreshed: ", " clip dictionaries"); num(x)) {
        return "已刷新流式动作包：" + std::string(x) + " 个动作片段字典";
    }
    if (auto x=between("Blocked: Wait ", "s for streaming teardown cooldown (prevents back-to-back mission restart crash)."); num(x)) {
        return "已拦截：请等待 " + std::string(x) + " 秒流式卸载冷却（防止连续重启任务导致崩溃）。";
    }
    if (auto x=between("Active script limit reached (", ") - disable one first"); num(x)) {
        return "已达运行脚本数量上限 (" + std::string(x) + ")，请先禁用一个";
    }
    if (auto x=between("Example exceeds ", " KB Luau script limit"); num(x)) {
        return "示例脚本超过 " + std::string(x) + " KB 的 Luau 脚本大小限制";
    }
    if (key.starts_with("Vehicle spawn timed out (")) {
        if (const std::size_t sep = key.find("): ", 25u); sep != V::npos && sep > 25u) {
            const V stage = key.substr(25u, sep - 25u);
            const V name = key.substr(sep + 3u);
            return "载具生成超时（" + tr(stage) + "）：" + tr(name);
        }
    }
    if (auto x=between("Vehicle spawn timed out (", ")"); !x.empty()) {
        return "载具生成超时（" + tr(x) + "）";
    }
    if (auto x=between("Protagonist switch aborted (", ")"); !x.empty()) {
        return "主角切换已中止（" + tr(x) + "）";
    }
    if (auto x=between("Bodyguard spawner unavailable (", ")"); !x.empty()) {
        return "保镖生成器不可用（" + (x == "unknown" ? std::string("未知原因") : tr(x)) + "）";
    }
    if (auto x=between("Applied toggles for loadout '", "' (offline)"); !x.empty()) {
        return "已应用配置开关“" + std::string(x) + "”（离线模式）";
    }
    if (auto x=between("Applied toggles for loadout '", "'"); !x.empty()) {
        return "已应用配置开关“" + std::string(x) + "”";
    }
    if (auto x=between("Writes custom 8-char plate '", "' directly via 1.0.2.1 CPlateData (0x038A34C0 + 0x03D3B2B0)."); !x.empty()) {
        return "将车牌文字设为 " + std::string(x) + "。";
    }
    if (auto x=between("Applies timecycle '", "'."); !x.empty()) {
        return "应用环境滤镜“" + std::string(x) + "”。";
    }
    if (auto x=between("RUNNING (", ")"); num(x)) {
        return "运行中 (" + std::string(x) + ")";
    }
    if (auto x=between("PAUSED (", ")"); num(x)) {
        return "已暂停 (" + std::string(x) + ")";
    }
    if (key.starts_with("ACTIVE NODE 0x")) {
        return "活跃节点 " + std::string(key.substr(12u));
    }
    if (auto x=between("Press again within 3s to skip/pass ", " (code 0)"); !x.empty()) {
        return "3 秒内再按一次以跳过剧情节点：" + std::string(x) + "（代码 0）";
    }
    if (key.starts_with("Story Flow pass ") || key.starts_with("Story Flow ")) {
        const bool is_pass = key.starts_with("Story Flow pass ");
        const auto tail = key.substr(is_pass ? 16u : 11u);
        if (const auto pos = tail.find(" for 0x"); pos != V::npos && pos > 0u) {
            const auto st = tail.substr(0u, pos);
            const auto hash = tail.substr(pos + 5u);
            if (st != "queued") {
                const std::string st_zh =
                    st == "completed" ? "已完成" :
                    st == "failed" ? "失败" :
                    st == "rejected" ? "已拒绝" :
                    st == "timed_out" ? "超时" :
                    st == "running" ? "运行中" :
                    st == "idle" ? "空闲" : std::string(st);
                return (is_pass ? std::string("剧情节点跳过") : std::string("剧情流程")) +
                       st_zh + "：" + std::string(hash);
            }
        }
    }
    for (const auto& [from,to] : prefixes) {
        if (key.starts_with(from) && key.size()>from.size()) return std::string(to)+tr(key.substr(from.size()));
    }
    if (auto x=between("Touches last-write timestamp of ", " so vise-luau.asi immediately reloads it in place."); !x.empty())
        return "更新脚本时间戳并立即重载："+std::string(x);
    if (auto x=between("Added ", " to Favorites");!x.empty()) return "已收藏："+tr(x);
    if (auto x=between("Removed ", " from Favorites");!x.empty()) return "已取消收藏："+tr(x);
    if (auto x=between("Enable ", " first to hot-reload");!x.empty()) return "请先启用 "+std::string(x)+"，再进行热重载。";
    if (auto x=between("Brought ", " to you");!x.empty()) return "已移至身边："+tr(x);
    if (auto x=between("Placed ", " on ground");!x.empty()) return "已放到地面："+tr(x);
    if (auto x=between("Attached ", " to player");!x.empty()) return "已附着到玩家："+tr(x);
    if (auto x=between("Deleted ", " spawned object(s)");num(x)) return "已删除 "+std::string(x)+" 个物体";

    // v0.6.0-v0.9.0 dynamic templates (Prop Catalog, Factory Versions, Story Flow,
    // Bodyguard Animals, My Garage, Saved Prop Sets, Training & Fitness, Key Bindings, Add-ons).
    if (key.ends_with(" | Enter to spawn.")) {
        const auto head = key.substr(0, key.size() - std::string_view(" | Enter to spawn.").size());
        if (const auto sep = head.find(" | "); sep != V::npos) {
            return tr(head.substr(0, sep)) + " · " + std::string(head.substr(sep + 3)) + " · 回车生成。";
        }
        return tr(head) + " · 回车生成。";
    }
    if (auto x = between("", " | Spawn this factory preset. The picture shows the base model."); !x.empty()) {
        return std::string(x) + " · 生成此原厂预设（预览图显示基础车型）。";
    }
    if (auto x = between("", " | Spawn standout vehicle variant."); !x.empty()) {
        return std::string(x) + " · 生成此特色载具变体。";
    }
    if (auto x = between("", " | Apply variant preset to your current vehicle."); !x.empty()) {
        return std::string(x) + " · 将此特色变体预设应用到当前载具。";
    }
    if (auto x = between("", " | Apply factory preset to your current vehicle."); !x.empty()) {
        return std::string(x) + " · 将此原厂预设应用到当前载具。";
    }
    if (auto x = between("", " | Apply to your current vehicle via _APPLY_VEHICLE_PRESET_BY_HASH."); !x.empty()) {
        return std::string(x) + " · 通过 _APPLY_VEHICLE_PRESET_BY_HASH 应用到当前载具。";
    }
    if (auto x = between("", " | Unlisted runtime preset; apply to your current vehicle."); !x.empty()) {
        std::string head(x);
        replace(head, " | Make item ", " · 部件项 ");
        return head + " · 未收录运行时预设；应用到当前载具。";
    }
    if (auto x = between("", " | Unlisted preset for current vehicle; apply now or use in Spawn by Name / 0xHash."); !x.empty()) {
        std::string head(x);
        replace(head, " | Make item ", " · 部件项 ");
        return head + " · 当前载具的未收录预设；立即应用或用于“按模型名或哈希生成”。";
    }
    if (auto x = between("UNLISTED FOR ", ")"); !x.empty()) {
        return "当前载具未收录预设：" + std::string(x) + ")";
    }
    if (auto x = between("PRESETS FOR ", ")"); !x.empty()) {
        return "当前载具预设：" + std::string(x) + ")";
    }
    if (auto x = between("UNLISTED RUNTIME PRESETS (", ")"); !x.empty()) {
        return "未收录运行时预设 (" + std::string(x) + ")";
    }
    if (auto x = between("ALL LIVE PRESETS (", ")"); !x.empty()) {
        return "全部实时预设 (" + std::string(x) + ")";
    }
    if (auto x = between("STANDOUT & NAMED VARIANTS (", ")"); !x.empty()) {
        return "特色与命名变体 (" + std::string(x) + ")";
    }
    if (auto x = between("Standout & Named Variants (", ")"); !x.empty()) {
        return "特色与命名变体 (" + std::string(x) + ")";
    }
    if (auto x = between("Browse all ", " curated wrapped, special, emergency, military, and service preset variants."); !x.empty()) {
        return "浏览全部 " + std::string(x) + " 款精选涂装、特殊、警用、军用与服务载具预设变体。";
    }
    if (auto x = between("", " | Choose stock or factory preset. Left/Right, F7, or Gamepad X stars/unstars."); !x.empty()) {
        return std::string(x) + " · 选择基础车型或原厂预设。左右键、F7 或手柄 X 键可切换收藏。";
    }
    if (auto x = between("", " | Choose a factory preset."); !x.empty()) {
        return std::string(x) + " · 选择原厂预设。";
    }
    if (key.ends_with("].")) {
        constexpr V bg_named = " | Enter to spawn '";
        constexpr V bg_as = "' as bodyguard [";
        constexpr V npc_as = "' as an NPC [";
        if (const auto i = key.find(bg_named); i != V::npos) {
            const auto name_start = i + bg_named.size();
            if (const auto j = key.find(bg_as, name_start); j != V::npos) {
                const auto id = key.substr(0, i);
                const auto name = key.substr(name_start, j - name_start);
                const auto hash = key.substr(j + bg_as.size(), key.size() - (j + bg_as.size()) - 2);
                return std::string(id) + " · 回车将“" + tr(name) + "”生成为保镖 [" + std::string(hash) + "]。";
            }
            if (const auto j = key.find(npc_as, name_start); j != V::npos) {
                const auto id = key.substr(0, i);
                const auto name = key.substr(name_start, j - name_start);
                const auto hash = key.substr(j + npc_as.size(), key.size() - (j + npc_as.size()) - 2);
                return std::string(id) + " · 回车将“" + tr(name) + "”生成为 NPC [" + std::string(hash) + "]。";
            }
        }
    }
    if (key.starts_with("Chapter ") || key.starts_with("CHAPTER ")) {
        const auto rest = key.substr(8);
        const auto slash = rest.find(" / ");
        if (slash != V::npos && num(rest.substr(0, slash))) {
            const auto chap = rest.substr(0, slash);
            const auto tail = rest.substr(slash + 3);
            const auto pipe = tail.find(" | ");
            const auto cat = pipe == V::npos ? tail : tail.substr(0, pipe);
            auto cat_zh = [](V c) -> std::string {
                if (c == "Story") return "主线";
                if (c == "Character") return "角色";
                if (c == "Task") return "任务";
                if (c == "Contact") return "联系人";
                return std::string(c);
            }(cat);
            std::string out = "第 " + std::string(chap) + " 章 / " + cat_zh;
            if (pipe != V::npos) {
                std::string meta(tail.substr(pipe + 3));
                for (auto p = meta.find(" | "); p != std::string::npos; p = meta.find(" | ", p)) {
                    meta.replace(p, 3, " · ");
                }
                out += " · " + meta;
            }
            return out;
        }
        if (num(rest)) return "第 " + std::string(rest) + " 章";
    }
    constexpr std::pair<V, V> kSkipWarnings[] = {
        {"Skipping Meet the Heders can leave Lorena's BuckMe payee missing and block the Halifax quest. If the car is stuck in the moving truck, try pumping LT to reverse out.", "跳过“Meet the Heders”可能导致 Lorena 的 BuckMe 收款人缺失并卡住 Halifax 任务。若车辆卡在搬家货车内，可尝试点按 LT 倒车脱困。"},
        {"Skipping missions can skip side-task setup. Skipping Meet the Heders can break Send money to Lorena and the Halifax quest.", "跳过任务可能会跳过支线前置；跳过“Meet the Heders”可能影响给 Lorena 转账与 Halifax 任务。"},
    };
    for (const auto& [warn_en, warn_zh] : kSkipWarnings) {
        if (!key.starts_with(warn_en)) continue;
        V rest = key.substr(warn_en.size());
        std::string content_id;
        constexpr V content_marker = " Content ID: ";
        if (const auto ci = rest.find(content_marker); ci != V::npos) {
            content_id = " 内容 ID：" + std::string(rest.substr(ci + content_marker.size()));
            rest = rest.substr(0, ci);
        }
        if (rest == " Advances the story to this node. Use a separate save slot. Follow the game's mission prompt.")
            return std::string(warn_zh) + "将剧情推进至此节点，请使用独立存档槽，并按游戏任务提示操作。" + content_id;
        if (rest == " Advances the story to this node. Use a separate save slot. This node can start on its own.")
            return std::string(warn_zh) + "将剧情推进至此节点，请使用独立存档槽。此节点可独立启动。" + content_id;
        if (rest == " Marks this node complete. Press twice within 3 seconds to confirm. Requires free roam. Use a separate save slot.")
            return std::string(warn_zh) + "将该节点标记为完成。3 秒内按两次确认，需处于自由探索状态，请使用独立存档位。" + content_id;
        if (rest == " Marks this node complete. Press twice within 3 seconds to confirm. Use a separate save slot.")
            return std::string(warn_zh) + "将该节点标记为完成。3 秒内按两次确认，请使用独立存档位。" + content_id;
    }
    if (key.find(" Marks this node complete. Press twice within 3 seconds to confirm.") != V::npos ||
        key.find(" Advances the story to this node. Use a separate save slot. ") != V::npos) {
        std::string v(key);
        replace(v, "Skipping Meet the Heders can leave Lorena's BuckMe payee missing and block the Halifax quest. If the car is stuck in the moving truck, try pumping LT to reverse out.",
                "跳过“Meet the Heders”可能导致 Lorena 的 BuckMe 收款人缺失并卡住 Halifax 任务。若车辆卡在搬家卡车中，可尝试轻点 LT 倒车脱困。");
        replace(v, "Skipping Meet the Heders can leave Lorena's BuckMe payee missing and block the Halifax quest. ",
                "跳过“Meet the Heders”可能导致 Lorena 的 BuckMe 收款人缺失并卡住 Halifax 任务。");
        replace(v, "Skipping missions can skip side-task setup. Skipping Meet the Heders can break Send money to Lorena and the Halifax quest.",
                "跳过任务可能会跳过支线前置；跳过“Meet the Heders”可能影响给 Lorena 转账与 Halifax 任务。");
        replace(v, " Advances the story to this node. Use a separate save slot. This node can start on its own.",
                "将剧情推进至此节点，请使用独立存档位。此节点可独立启动。");
        replace(v, " Advances the story to this node. Use a separate save slot. Follow the game's mission prompt.",
                "将剧情推进至此节点，请使用独立存档位。请跟随游戏内的任务提示。");
        replace(v, " Marks this node complete. Press twice within 3 seconds to confirm. Requires free roam. Use a separate save slot.",
                "将该节点标记为完成。3 秒内按两次确认，需处于自由探索状态，请使用独立存档位。");
        replace(v, " Marks this node complete. Press twice within 3 seconds to confirm. Use a separate save slot.",
                "将该节点标记为完成。3 秒内按两次确认，请使用独立存档位。");
        replace(v, " Content ID: ", " 内容 ID：");
        return v;
    }
    if (key.starts_with("CH ") && num(key.substr(3))) {
        return "第 " + std::string(key.substr(3)) + " 章";
    }
    if (key.starts_with("STORY FLOW / CHAPTER ") && num(key.substr(21))) {
        return "剧情流程 / 第 " + std::string(key.substr(21)) + " 章";
    }
    if (key.starts_with("FLOW NODE 0x")) {
        return "剧情节点 " + std::string(key.substr(10));
    }
    if (key.starts_with("Flow node 0x")) {
        return "剧情节点 " + std::string(key.substr(10));
    }
    if (key.starts_with("ACTIVE STORY NODE / ")) {
        return "活跃剧情节点 / " + tr(key.substr(20));
    }
    if (auto x = between("Active story graph node ", " (unnamed in catalog)."); !x.empty()) {
        return "活跃剧情图节点 " + std::string(x) + "（目录未命名）。";
    }
    if (auto x = between("SAVED GARAGE (", ")"); !x.empty()) {
        return "我的车库 (" + std::string(x) + ")";
    }
    if (auto x = between("ALL BODYGUARD NPCS (", ")  [/ SEARCH]"); num(x)) {
        return "全部保镖 NPC (" + std::string(x) + ")  [/ 搜索]";
    }
    if (auto x = between("SCRIPT STAGES (", ")  [/ SEARCH]"); num(x)) {
        return "脚本阶段 (" + std::string(x) + ")  [/ 搜索]";
    }
    if (key.ends_with(")  [/ SEARCH]")) {
        constexpr V bodyguards = " BODYGUARDS (";
        constexpr V npcs = " NPCS (";
        auto i = key.find(bodyguards);
        bool is_npc = false;
        if (i == V::npos) {
            i = key.find(npcs);
            is_npc = true;
        }
        if (i != V::npos && i > 0) {
            const auto mid_len = is_npc ? npcs.size() : bodyguards.size();
            const auto count = key.substr(i + mid_len, key.size() - (i + mid_len) - 13);
            if (num(count)) {
                return tr(key.substr(0, i)) + (is_npc ? " NPC (" : "保镖 (") + std::string(count) + ")  [/ 搜索]";
            }
        }
    }
    if (auto x = between("Type to filter ", " NPC models."); !x.empty()) {
        return "输入以筛选 " + tr(x) + " NPC 模型。";
    }
    if (key == "Find a category of NPCs to spawn.")
        return "查找要生成的 NPC 类别。";
    if (key == "Delete every NPC created by this spawner.")
        return "删除此生成器创建的所有 NPC。";
    if (key == "Spawn an NPC first to see it listed here.")
        return "先生成一个 NPC，它才会显示在这里。";
    if (key == "SPAWNED NPCS")
        return "已生成的 NPC";
    if (key == "Spawn Quick Picks")
        return "快速生成选项";
    if (key == "Search All NPCs")
        return "搜索所有 NPC";
    if (key == "Browse Categories")
        return "浏览类别";
    if (key == "Custom NPC (Name / 0xHash)")
        return "自定义 NPC（名称 / 0xHash）";
    if (key == "Spawned NPCs")
        return "已生成的 NPC";
    if (key == "NPC Spawner")
        return "NPC 生成器";
    if (key == "NPC SPAWNER CATEGORIES")
        return "NPC 生成器类别";
    if (key == "NPC SPAWNER")
        return "NPC 生成器";
    if (key == "Spawn, search, and manage separate world NPCs.")
        return "生成、搜索和管理独立存在于游戏世界中的 NPC。";
    if (key == "Spawn animals, police, SWAT, firefighters and other favorites as separate NPCs.")
        return "将动物、警察、特警、消防员及其他常用角色作为独立 NPC 生成。";
    if (key == "Browse and spawn NPCs from the full ped catalog.")
        return "浏览完整角色目录并生成 NPC。";
    if (key == "Browse NPCs by category: police, animals, gangs, workers and more.")
        return "按类别浏览 NPC：警察、动物、帮派、工人等。";
    if (key == "Enter a ped model name or 64-bit 0xHash, then press Enter to spawn it near you.")
        return "输入角色模型名称或 64 位 0xHash，然后按回车在附近生成。";
    if (key == "NPC MODEL")
        return "NPC 模型";
    if (key == "View and manage NPCs created by this spawner.")
        return "查看和管理此生成器创建的 NPC。";
    if (key == "Filter animals, police, SWAT, firefighter & paramedic favorites.")
        return "筛选动物、警察、特警、消防员和急救人员等常用角色。";
    if (key == "Type any ped or animal name to find an NPC to spawn.")
        return "输入任意角色或动物名称，查找要生成的 NPC。";
    if (key == "Delete All Spawned NPCs")
        return "删除所有已生成的 NPC";
    if (key == "No Spawned NPCs")
        return "没有已生成的 NPC";
    if (key == "Customize this NPC's outfit, animations, or delete it.")
        return "自定义此 NPC 的服装、动画或将其删除。";
    if (key == "Customize Outfit")
        return "自定义服装";
    if (key == "Remove individual clothing and accessory slots.")
        return "移除单个服装和配饰槽位。";
    if (key == "Delete NPC")
        return "删除 NPC";
    if (key == "Delete this NPC from the world.")
        return "从世界中删除此 NPC。";
    if (key == "NPC OUTFIT CUSTOMIZER")
        return "NPC 服装自定义";
    if (key == "NPC ANIMATION PLAYER")
        return "NPC 动画播放器";
    if (key == "Play animations on this spawned NPC.")
        return "在此已生成的 NPC 上播放动画。";
    if (auto x = between("TRACKED NPCS (", ")"); num(x))
        return "已追踪的 NPC (" + std::string(x) + ")";
    if (auto x = between("NPC SPAWNER QUICK PICKS (", ")"); num(x))
        return "NPC 生成器快速选择 (" + std::string(x) + ")";
    if (auto x = between("SPAWN ALL NPCS (", ")"); num(x))
        return "生成所有 NPC (" + std::string(x) + ")";
    if (key.starts_with("Verified model '") && key.ends_with(" - Enter to spawn NPC.")) {
        constexpr V prefix = "Verified model '";
        constexpr V suffix = " - Enter to spawn NPC.";
        const auto end = key.size() - suffix.size();
        const auto name_end = key.find("' [", prefix.size());
        if (name_end != V::npos && name_end < end) {
            return "已验证模型 '" +
                std::string(key.substr(prefix.size(), name_end - prefix.size())) +
                "' " +
                std::string(key.substr(name_end + 2, end - name_end - 2)) +
                " - 回车生成 NPC。";
        }
    }
    constexpr V npc_spawn = " | Enter to spawn NPC [";
    if (auto i = key.find(npc_spawn); i != V::npos && key.ends_with("].")) {
        return tr(key.substr(0, i)) + " · 回车生成 NPC [" +
               std::string(key.substr(i + npc_spawn.size(), key.size() - i - npc_spawn.size() - 2)) + "]。";
    }
    if (auto x = between("Browse & search ", " models to spawn as NPCs."); !x.empty()) {
        if (const auto sp = x.find(' '); sp != V::npos && num(x.substr(0, sp))) {
            return "浏览并搜索 " + std::string(x.substr(0, sp)) + " 个" + tr(x.substr(sp + 1)) + "模型以生成 NPC。";
        }
    }
    if (auto x = between("Browse & search ", " models to spawn as bodyguards."); !x.empty()) {
        if (const auto sp = x.find(' '); sp != V::npos && num(x.substr(0, sp))) {
            return "浏览并搜索 " + std::string(x.substr(0, sp)) + " 个" + tr(x.substr(sp + 1)) + "模型以生成保镖。";
        }
    }
    if (auto x = between("Search all ", " named VI peds & animals and spawn any as your loyal bodyguard."); num(x)) {
        return "搜索全部 " + std::string(x) + " 个 VI 命名角色与动物并生成为保镖。";
    }
    if (auto x = between("", " props"); num(x)) {
        return std::string(x) + " 个物体";
    }
    if (auto x = between("", " | RUN"); !x.empty()) {
        return std::string(x) + " · 运行中";
    }
    if (auto x = between("", " | PAUSED"); !x.empty()) {
        return std::string(x) + " · 已暂停";
    }
    if (auto x = between("", ": Strength, Cardio, and Focus set to level 4"); !x.empty()) {
        return tr(x) + "：力量、体能与专注均已设为 4 级";
    }
    if (auto x = between("", ": ON by default"); !x.empty()) {
        return tr(x) + "：默认开启";
    }
    if (auto x = between("", ": no longer ON by default"); !x.empty()) {
        return tr(x) + "：不再默认开启";
    }
    if (auto x = between("", ": training is already maxed out"); !x.empty()) {
        return tr(x) + "：训练等级已全部满级";
    }
    if (auto x = between("", " Live Ped Health"); !x.empty()) {
        return tr(x) + " 实时生命值";
    }
    if (auto x = between("", " (whole number):"); !x.empty()) {
        return tr(x) + "（整数）：";
    }
    if (key.find("When: ") != V::npos && key.find("Row id: ") != V::npos) {
        std::string v(key);
        replace(v, "Unavailable: this row is not on its page right now. The binding is kept and works again if the row comes back. ",
                "不可用：该选项当前不在页面上，绑定已保留并在恢复显示后重新生效。");
        replace(v, "Conflict: this key is now also the menu key or a Quick Hotkey. ",
                "冲突：该按键当前也是菜单键或快捷热键。");
        replace(v, "When: Always", "生效条件：始终生效");
        replace(v, "When: On foot only", "生效条件：仅步行");
        replace(v, "When: In a vehicle only", "生效条件：仅在载具中");
        replace(v, ". Enter cycles Always / On foot only / In a vehicle only. Ctrl+K rebinds. Secondary (F7, X / Square) removes this binding. Row id: ",
                "。回车切换 始终生效 / 仅步行 / 仅在载具中；Ctrl+K 重新绑定；副键（F7、X / 方块）移除此绑定。选项 ID：");
        replace(v, ". Enter cycles Always / On foot only / In a vehicle only. Secondary (F7, X / Square) removes this binding. Row id: ",
                "。回车切换 始终生效 / 仅步行 / 仅在载具中；副键（F7、X / 方块）移除此绑定。选项 ID：");
        return v;
    }
    if (auto x = between("Local Control Pipe could not start: ", ""); !x.empty()) {
        return "本地控制管道启动失败：" + std::string(x);
    }
    if (key.ends_with(" | Foot")) {
        return std::string(key.substr(0, key.size() - 7)) + " · 步行";
    }
    if (key.ends_with(" | Vehicle")) {
        return std::string(key.substr(0, key.size() - 10)) + " · 载具";
    }
    if (key.ends_with(" | N/A")) {
        return std::string(key.substr(0, key.size() - 6)) + " · 不可用";
    }
    if (auto x = between("", " / Spawn and enter"); !x.empty()) {
        return std::string(x) + " / 生成并进入";
    }
    if (auto x = between("", " / Spawn"); !x.empty()) {
        return std::string(x) + " / 生成";
    }
    if (auto x = between("Check registration / ", ""); !x.empty()) {
        return "检查注册状态 / " + std::string(x);
    }
    if (auto x = between("", " registered"); !x.empty() && x.find(' ') == V::npos) {
        return std::string(x) + " 已注册";
    }
    if (auto x = between("", " missing from native registry"); !x.empty()) {
        return std::string(x) + " 未在原生注册表中";
    }
    if (auto x = between("Story Flow refreshed (", ")"); !x.empty()) {
        std::string v(x);
        replace(v, " active", " 个活跃");
        return "剧情流程已刷新（" + v + "）";
    }
    const auto tr_garage_preset = [&](V part) -> std::string {
        if (part == "Parts only") return "仅部件";
        for (const auto& [pre, zh_pre] : {std::pair<V, V>{"Read: 0x", "读取：0x"},
                                          std::pair<V, V>{"Preset: 0x", "预设：0x"}}) {
            if (!part.starts_with(pre) || part.size() <= pre.size()) continue;
            const auto tail = part.substr(pre.size());
            if (const auto sep = tail.find(" | "); sep != V::npos && sep > 0u) {
                return std::string(zh_pre) + std::string(tail.substr(0u, sep)) + " · " + tr(tail.substr(sep + 3u));
            }
            return std::string(zh_pre) + std::string(tail);
        }
        return {};
    };
    const auto split_garage_preset = [&](V text, V& head, std::string& preset_zh) -> bool {
        if (text.ends_with(" | Parts only") && text.size() > 13u) {
            head = text.substr(0u, text.size() - 13u);
            preset_zh = "仅部件";
            return true;
        }
        for (V marker : {" | Read: 0x", " | Preset: 0x"}) {
            if (const auto pos = text.rfind(marker); pos != V::npos && pos > 0u) {
                preset_zh = tr_garage_preset(text.substr(pos + 3u));
                if (!preset_zh.empty()) {
                    head = text.substr(0u, pos);
                    return true;
                }
            }
        }
        return false;
    };
    if (auto preset = tr_garage_preset(key); !preset.empty() && key != "Parts only") {
        return preset;
    }
    if (key.starts_with("Saved vehicle: ") && key.size() > 15u) {
        V name;
        std::string preset_zh;
        if (split_garage_preset(key.substr(15u), name, preset_zh)) {
            return "已保存载具：" + std::string(name) + " · " + preset_zh;
        }
    }
    {
        V head;
        std::string preset_zh;
        if (split_garage_preset(key, head, preset_zh)) {
            return std::string(head) + " · " + preset_zh;
        }
    }
    if (key.starts_with("FACTORY PRESET | ") && key.size() > 17u) {
        return "出厂预设 · " + std::string(key.substr(17u));
    }
    if (key.starts_with("[Saved] ") && key.size() > 8u) {
        const auto label = key.substr(8u);
        if (label.starts_with("Captured 0x") && label.size() > 11u) {
            return "[已保存] 已捕获 " + std::string(label.substr(9u));
        }
        return "[已保存] " + tr(label);
    }
    if (key.starts_with("Captured 0x") && key.size() > 11u) {
        return "已捕获 " + std::string(key.substr(9u));
    }
    for (const auto& [pre, zh_pre] : {std::pair<V, V>{"Spawned & entered ", "已生成并进入："},
                                      std::pair<V, V>{"Spawned ", "已生成："}}) {
        if (!key.starts_with(pre) || key.size() <= pre.size()) continue;
        const auto rest = key.substr(pre.size());
        if (rest.ends_with(")")) {
            constexpr V miss_tag = " (missing: ";
            constexpr V extra_tag = ", extra: ";
            if (const auto mp = rest.rfind(miss_tag); mp != V::npos && mp > 0u) {
                const auto inner = rest.substr(mp + miss_tag.size(), rest.size() - (mp + miss_tag.size()) - 1u);
                if (const auto ep = inner.find(extra_tag); ep != V::npos) {
                    const auto miss_n = inner.substr(0u, ep);
                    const auto extra_n = inner.substr(ep + extra_tag.size());
                    if (num(miss_n) && num(extra_n)) {
                        return std::string(zh_pre) + tr(rest.substr(0u, mp)) +
                               "（缺失：" + std::string(miss_n) + "，多余：" + std::string(extra_n) + "）";
                    }
                }
            }
        }
        constexpr V preset_suffix = " (preset or kit not confirmed)";
        if (rest.ends_with(preset_suffix) && rest.size() > preset_suffix.size()) {
            return std::string(zh_pre) + tr(rest.substr(0u, rest.size() - preset_suffix.size())) +
                   "（预设或套件未确认）";
        }
        constexpr V plate_suffix = " (check plate or stance)";
        if (rest.ends_with(plate_suffix) && rest.size() > plate_suffix.size()) {
            return std::string(zh_pre) + tr(rest.substr(0u, rest.size() - plate_suffix.size())) +
                   "（请检查车牌或姿态）";
        }
    }
    static constexpr std::pair<V, V> extra_prefixes[] = {
        {"Key binding removed: ", "已移除按键绑定："},
        {"Key binding unavailable: ", "按键绑定不可用："},
        {"ON by default toggle unavailable: ", "默认开启的开关不可用："},
        {"Remove ON by default: ", "取消默认开启："},
        {"ON by default: switched on at every start. Select to remove it from the list. Row id: ", "默认开启：每次启动时自动开启。选择即可从列表中移除。选项 ID："},
        {"Not bound: ", "未绑定按键："},
        {"Saved vehicle: ", "已保存载具："},
        {"Updated factory preset: ", "已更新出厂预设："},
        {"Deleted garage vehicle: ", "已删除车库载具："},
        {"Renamed to ", "已重命名为："},
        {"Saved prop set: ", "已保存物体方案："},
        {"Deleted prop set: ", "已删除物体方案："},
        {"Loading prop set: ", "正在加载物体方案："},
        {"Invalid prop in set: ", "方案中存在无效物体："},
        {"Story Flow queued for ", "已排队跳转剧情节点："},
        {"Story Flow pass queued for ", "已排队跳过剧情节点："},
        {"Press again within 3s to skip/pass ", "3 秒内再按一次以跳过剧情节点："},
        {"Streamed packs refreshed: ", "已刷新流式动作包："},
        {"Anim did not start: ", "动画未能播放："},
        {"BuckMe deposited ", "BuckMe 已存入 "},
        {"Transferred ", "已转账 "},
    };
    for (const auto& [from, to] : extra_prefixes) {
        if (key.starts_with(from) && key.size() > from.size()) {
            return std::string(to) + tr(key.substr(from.size()));
        }
    }
    constexpr V ped = "ped.label.";
    if (key.starts_with(ped)) {
        const auto id = key.substr(ped.size());
        const auto& table = builtin_zh_cn_table();
        auto text = id;
        while (!text.empty()) {
            const auto pos = text.find('_');
            const auto word = text.substr(0, pos);
            if (word.size() >= 3) {
                if (auto it = table.find("ped.role." + std::string(word)); it != table.end()) {
                    // Model IDs distinguish variants sharing the same role.
                    return std::string(it->second) + " · " + std::string(id);
                }
            }
            if (pos == V::npos) break;
            text.remove_prefix(pos + 1);
        }
        return std::string(id);
    }
    // Resolve whole noun phrases first; leave opaque product names and model
    // strings intact. Only the matching catalogue supplies this private key.
    if (key.starts_with("poi.label.") || key.starts_with("wardrobe.label.")) {
        const bool poi = key.starts_with("poi.label.");
        const auto text = key.substr(poi ? 10 : 15);
        const std::string prefix = poi ? "poi.word." : "wardrobe.word.";
        const auto& table = builtin_zh_cn_table();
        auto phrase = [&](V s) {
            std::string out;
            while (!s.empty()) {
                if (s.front()==' ') { out+=' '; s.remove_prefix(1); continue; }
                auto end=s.find(' ');
                const auto first=end;
                for (int i=1;i<5 && end!=V::npos;++i) end=s.find(' ',end+1);
                bool translated=false;
                for (;;) {
                    const auto token=s.substr(0,end);
                    const auto it=table.find(prefix+std::string(token));
                    if (it!=table.end()) {
                        out+=it->second;
                        s.remove_prefix(token.size());
                        translated=true;
                        break;
                    }
                    if (end==first || end==0) break;
                    end=s.rfind(' ',end==V::npos ? V::npos : end-1);
                    if (end==V::npos) break;
                }
                if (!translated) {
                    const auto word=s.substr(0,first);
                    out+=word;
                    s.remove_prefix(word.size());
                }
            }
            return out;
        };
        if (poi) {
            auto split=text.find(" - ");
            if (split!=V::npos) return phrase(text.substr(0,split))+" · "+phrase(text.substr(split+3));
            return phrase(text);
        }
        const auto variant = text.ends_with(")") ? text.rfind(" (") : V::npos;
        std::string result=phrase(text.substr(0,variant));
        if (variant!=V::npos)
            result+="（"+phrase(text.substr(variant+2,text.size()-variant-3))+"）";
        return result;
    }
    constexpr V scene = "scene.label.";
    if (key.starts_with(scene)) {
        auto words = key.substr(scene.size());
        std::string result;
        // Adjacent translated words join without spaces; untranslated words and
        // numbers keep their separators so partial packs still read correctly.
        bool prev_raw=false, after_colon=false;
        while (!words.empty()) {
            auto pos=words.find(' ');
            auto word=words.substr(0,pos);
            bool colon=word.ends_with(":");
            if (colon) word.remove_suffix(1);
            const auto& table=builtin_zh_cn_table();
            const auto it=table.find("scene.word."+std::string(word));
            const bool raw = it==table.end();
            if (!result.empty() && !after_colon && (raw || prev_raw)) result += ' ';
            if (raw) result += word;
            else result += it->second;
            prev_raw=raw;
            after_colon=colon;
            if (colon) result += "：";
            if (pos==V::npos) break;
            words.remove_prefix(pos+1);
        }
        return result;
    }
    if (key.starts_with("prop.model.")) {
        const auto& table = builtin_zh_cn_table();
        if (const auto it = table.find(key); it != table.end()) {
            return std::string(it->second);
        }
        return {};
    }
    constexpr V prop_prefix = "prop.label.";
    if (key.starts_with(prop_prefix)) {
        const auto& table = builtin_zh_cn_table();
        const auto to_lower = [](V sv) {
            std::string out(sv);
            for (char& c : out) {
                if (c >= 'A' && c <= 'Z') c = static_cast<char>(c + ('a' - 'A'));
            }
            return out;
        };
        const auto to_title = [](V sv) {
            std::string out(sv);
            for (std::size_t idx = 0; idx < out.size(); ++idx) {
                char& c = out[idx];
                if (idx == 0 && c >= 'a' && c <= 'z') c = static_cast<char>(c - ('a' - 'A'));
                else if (idx > 0 && c >= 'A' && c <= 'Z') c = static_cast<char>(c + ('a' - 'A'));
            }
            return out;
        };
        const auto format_metric_dim = [&](V sv) -> std::string {
            const std::string low = to_lower(sv);
            if (low.find('m') == std::string::npos) return {};
            bool has_digit = false;
            for (char c : low) {
                if (c >= '0' && c <= '9') has_digit = true;
                else if (c != 'm' && c != 'x') return {};
            }
            if (!has_digit) return {};
            // Reject single-segment leading-zero variant codes such as "08M" (next to "08N").
            if (low.find('x') == std::string::npos && low.size() >= 3 && low[0] == '0' && low.back() == 'm') {
                return {};
            }
            std::string formatted;
            std::size_t start = 0;
            while (start <= low.size()) {
                const auto x = low.find('x', start);
                const auto seg = V(low).substr(start, x == std::string::npos ? V::npos : x - start);
                const auto mpos = seg.find('m');
                if (mpos == V::npos || seg.find('m', mpos + 1) != V::npos) return {};
                const auto whole = seg.substr(0, mpos);
                const auto frac = seg.substr(mpos + 1);
                if (whole.empty() && frac.empty()) return {};
                if (!formatted.empty()) formatted += "×";
                formatted += whole.empty() ? std::string("0") : std::string(whole);
                if (!frac.empty()) {
                    formatted += ".";
                    formatted += frac;
                }
                if (x == std::string::npos) break;
                start = x + 1;
            }
            formatted += "米";
            return formatted;
        };
        const auto is_variant_code = [&](V sv) -> bool {
            if (sv.empty() || !(sv[0] >= '0' && sv[0] <= '9')) return false;
            if (!format_metric_dim(sv).empty()) return false;
            std::size_t idx = 0;
            while (idx < sv.size() && sv[idx] >= '0' && sv[idx] <= '9') ++idx;
            if (sv.size() - idx > 2) return false;
            for (; idx < sv.size(); ++idx) {
                const char c = sv[idx];
                if (!((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z'))) return false;
            }
            return true;
        };
        const auto is_alpha_only = [](V sv) -> bool {
            if (sv.empty()) return false;
            for (char c : sv) {
                if (!((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z'))) return false;
            }
            return true;
        };

        std::vector<V> toks;
        {
            V rem = key.substr(prop_prefix.size());
            while (!rem.empty()) {
                while (!rem.empty() && rem.front() == ' ') rem.remove_prefix(1);
                if (rem.empty()) break;
                const auto sp = rem.find(' ');
                toks.push_back(rem.substr(0, sp));
                if (sp == V::npos) break;
                rem.remove_prefix(sp + 1);
            }
        }
        if (toks.empty()) return {};

        std::vector<std::string> low_toks;
        low_toks.reserve(toks.size());
        bool directional_ctx = false;
        for (V t : toks) {
            auto low = to_lower(t);
            if (low == "door" || low == "gate" || low == "fence" || low == "fencetech" ||
                low == "barrier" || low == "window" || low == "curtain" || low == "shutter" ||
                low == "stair" || low == "stairs" || low == "wall" || low == "railing" ||
                low == "rail" || low == "cabinet" || low == "sofa" || low == "counter" ||
                low == "ramp" || low == "sign" || low == "awning" || low == "hedge" ||
                low == "bench" || low == "shelf" || low == "bridge" || low == "curb" ||
                low == "kerb" || low == "guardrail" || low == "barricade" || low == "panel" ||
                low == "frame" || low == "corner" || low == "blind" || low == "blinds" ||
                low == "balcony" || low == "canopy" || low == "r") {
                directional_ctx = true;
            }
            low_toks.push_back(std::move(low));
        }

        // Priority 1: Exact official base-title match ("prop.exact.<base>"), preserving trailing variant/side.
        {
            std::size_t base_end = toks.size();
            std::string trailing_side;
            std::vector<V> trailing_codes;
            while (base_end > 0) {
                const V t = toks[base_end - 1];
                const auto& lt = low_toks[base_end - 1];
                if (is_variant_code(t)) {
                    trailing_codes.push_back(t);
                    --base_end;
                } else if (trailing_side.empty() && (lt == "l" || lt == "r") &&
                           (directional_ctx || !trailing_codes.empty())) {
                    trailing_side = (lt == "l") ? "（左）" : "（右）";
                    --base_end;
                } else {
                    break;
                }
            }
            if (base_end > 0) {
                std::string base_key = "prop.exact.";
                for (std::size_t i = 0; i < base_end; ++i) {
                    if (i > 0) base_key.push_back(' ');
                    base_key += low_toks[i];
                }
                if (const auto it = table.find(base_key); it != table.end()) {
                    std::string out(it->second);
                    out += trailing_side;
                    for (auto rit = trailing_codes.rbegin(); rit != trailing_codes.rend(); ++rit) {
                        out.push_back(' ');
                        out.append(*rit);
                    }
                    return out;
                }
            }
        }

        const auto lookup_single = [&](std::size_t idx, std::string& out_val) -> bool {
            const std::string& low = low_toks[idx];
            if (const auto it = table.find("prop.word." + low); it != table.end()) {
                out_val = std::string(it->second);
                return true;
            }
            // Fallback to existing curated wardrobe / scene / poi dictionaries (TitleCase keys).
            const std::string titled = to_title(toks[idx]);
            for (V ns : {V("wardrobe.word."), V("scene.word."), V("poi.word.")}) {
                if (const auto it = table.find(std::string(ns) + titled); it != table.end()) {
                    out_val = std::string(it->second);
                    return true;
                }
            }
            // Singular fallback for simple English plurals.
            if (low.size() >= 4 && low.back() == 's') {
                std::string sing = low.substr(0, low.size() - 1);
                if (const auto it = table.find("prop.word." + sing); it != table.end()) {
                    out_val = std::string(it->second);
                    return true;
                }
                if (low.ends_with("es") && low.size() >= 5) {
                    sing = low.substr(0, low.size() - 2);
                    if (const auto it = table.find("prop.word." + sing); it != table.end()) {
                        out_val = std::string(it->second);
                        return true;
                    }
                }
                if (low.ends_with("ies") && low.size() >= 5) {
                    sing = low.substr(0, low.size() - 3) + "y";
                    if (const auto it = table.find("prop.word." + sing); it != table.end()) {
                        out_val = std::string(it->second);
                        return true;
                    }
                }
            }
            // Single-letter directional / size / variant suffixes.
            if (low == "l") { out_val = directional_ctx ? "（左）" : "大号"; return true; }
            if (low == "r") { out_val = "（右）"; return true; }
            if (low == "m") { out_val = "中号"; return true; }
            if (low == "s") { out_val = "小号"; return true; }
            if (low == "w") { out_val = "宽版"; return true; }
            if (low == "n") { out_val = "窄版"; return true; }
            if (low == "a" || low == "b" || low == "c" || low == "d") {
                out_val = " " + std::string(toks[idx]);
                return true;
            }
            // Route / highway / numbered-noun splits (e.g. ramp1 -> 匝道1, us24 -> 24号国道).
            {
                std::size_t split = low.size();
                while (split > 0 && low[split - 1] >= '0' && low[split - 1] <= '9') --split;
                if (split > 0 && split < low.size() && is_alpha_only(V(low).substr(0, split))) {
                    const V stem = V(low).substr(0, split);
                    const V digits_part = V(low).substr(split);
                    if (stem == "us") { out_val = std::string(digits_part) + "号国道"; return true; }
                    if (stem == "sr") { out_val = std::string(digits_part) + "号州道"; return true; }
                    if (stem == "int") { out_val = std::string(digits_part) + "号州际公路"; return true; }
                    if (stem == "ky") { out_val = std::string(digits_part) + "号群岛公路"; return true; }
                    if (const auto it = table.find("prop.word." + std::string(stem)); it != table.end()) {
                        out_val = std::string(it->second) + std::string(digits_part);
                        return true;
                    }
                }
            }
            return false;
        };

        std::string out;
        const auto append_piece = [&](std::string_view piece) {
            if (piece.empty()) return;
            const auto is_alnum_ascii = [](char c) {
                return (c >= '0' && c <= '9') || (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z');
            };
            if (!out.empty() && is_alnum_ascii(out.back()) && is_alnum_ascii(piece.front())) {
                out.push_back(' ');
            }
            out.append(piece);
        };
        std::size_t i = 0;
        while (i < toks.size()) {
            if (auto dim = format_metric_dim(toks[i]); !dim.empty()) {
                if (!out.empty() && out.back() != ' ') out.push_back(' ');
                out += dim;
                ++i;
                continue;
            }
            if (is_variant_code(toks[i])) {
                if (!out.empty() && out.back() != ' ') out.push_back(' ');
                out.append(toks[i]);
                ++i;
                continue;
            }
            bool matched = false;
            const std::size_t max_len = std::min<std::size_t>(4u, toks.size() - i);
            for (std::size_t len = max_len; len >= 2u; --len) {
                bool valid_window = true;
                std::string phrase = "prop.word.";
                for (std::size_t k = 0; k < len; ++k) {
                    if (is_variant_code(toks[i + k]) || !format_metric_dim(toks[i + k]).empty()) {
                        valid_window = false;
                        break;
                    }
                    if (k > 0) phrase.push_back(' ');
                    phrase += low_toks[i + k];
                }
                if (!valid_window) continue;
                if (const auto it = table.find(phrase); it != table.end()) {
                    append_piece(it->second);
                    i += len;
                    matched = true;
                    break;
                }
            }
            if (matched) continue;

            std::string single;
            if (lookup_single(i, single)) {
                append_piece(single);
            } else {
                if (!out.empty() && out.back() != ' ') out.push_back(' ');
                out.append(toks[i]);
            }
            ++i;
        }
        // Trim any leading/trailing spaces produced by silenced prefix markers.
        if (const auto first = out.find_first_not_of(' '); first == std::string::npos) {
            out.clear();
        } else if (first > 0u) {
            out.erase(0u, first);
        }
        while (!out.empty() && out.back() == ' ') out.pop_back();
        return out;
    }
    return {};
}


std::string translate_zh_cn_dynamic(std::string_view key) {
    if (auto extra=zh_menu_fields(key); !extra.empty()) return extra;
    const auto localized = [](std::string_view part) {
        const auto& catalog = builtin_zh_cn_table();
        const auto it = catalog.find(part);
        return std::string(it == catalog.end() ? part : it->second);
    };

    // Badges are computed independently of menu labels. Match only numeric values.
    const auto digits = [](std::string_view n) {
        return !n.empty() && n.find_first_not_of("0123456789") == std::string_view::npos;
    };
    const auto number = key.substr(0, key.find(' '));
    if (key.starts_with("Outfit 0x")) return "套装 " + std::string(key.substr(7));
    // Keep names, hashes and numbers as data. Only match a complete menu template.
    if (digits(number)) {
        const auto tail = key.substr(number.size());
        if (tail == " peds") return std::string(number) + " 个模型";
        if (tail == " slots") return std::string(number) + " 个部位";
        if (tail == " owned") return "已拥有 " + std::string(number) + " 件";
        if (tail == " cats") return std::string(number) + " 类";
    }
    enum class Field { Raw, Count, Label };
    struct Pattern { std::string_view before, after, left, right; Field field; };
    static constexpr Pattern patterns[] = {
        {"MODEL CHANGER (", " PEDS)", "切换模型（", " 个模型）", Field::Count},
        {"QUICK PICKS (", " FAVORITES)", "精选模型（", " 个）", Field::Count},
        {"Search across all ", " named VI peds & animals using the / search bar - Enter to morph.", "按 / 搜索全部 ", " 个角色和动物模型，按回车切换。", Field::Count},
        {"Frog, Gator, Shark, Dog, Cat, Birds, Wildlife & more (", " animals) - Enter to morph!", "青蛙、短吻鳄、鲨鱼、猫狗、鸟类等，共 ", " 种动物。按回车切换。", Field::Count},
        {"Verified model '", "] - Enter to morph.", "已验证的模型：‘", "]，按回车切换。", Field::Raw},
        {"Filter ", " (/ or Ctrl+F)", "筛选", "（/ 或 Ctrl+F）", Field::Label},
        {"Ped archetype name: ", ").", "角色模型：", ")。", Field::Raw},
        {"64-bit VI 1.0.2.1 model hash for ", ".", "模型哈希值（64 位）：", "。", Field::Raw},
        {"Last scanned distance (", ").", "上次扫描：距离 ", "。", Field::Raw},
        {"Morph into ", ") and copy their exact outfit.", "变为", ")，并复制其穿搭。", Field::Raw},
        {"Morph into ", " using its default ped appearance.", "变为", "，使用该模型的默认外观。", Field::Raw},
        {"Safely warps you right behind ", " (saves Undo Last Teleport).", "传送至", "身后，可撤销此次传送。", Field::Raw},
        {"Moves ", " directly in front of you facing your character.", "将", "带到你面前，面向你的角色。", Field::Raw},
        {"Restores ", " to max health and cleans blood & wetness.", "为", "恢复全部生命值，清除血迹并擦干。", Field::Raw},
        {"Spawns a copy of ", " via the 1.0.2.1 TLS task spawner and recruits them into your bodyguard squad.", "复制", "并将其招募为保镖。", Field::Raw},
        {"Deletes ", " from the world (refuses to delete player ped, preserved protagonist, or partner).", "删除", "。玩家、保留的主角及同伴不会被删除。", Field::Raw},
        {"Morph into live CModelInfo ped ", ".", "切换为已加载的模型 ", "。", Field::Raw},
        {"Enter: Equip (auto-unlocks if unowned) | Right / F7: Unequip [", "].", "回车穿戴并自动解锁，右方向键或 F7 卸下 [", "]。", Field::Raw},
        {"Apply live COutfitManager preset ", " via _SET_PRESET_OUTFIT_FOR_PED.", "应用已加载的穿搭预设 ", "。", Field::Raw},
        {"Enter: Equip on player | Right / F7 / X: Remove item (", ").", "回车穿戴，右方向键、F7 或 X 卸下（", "）。", Field::Raw},
        {"Item 0x", "", "物品 0x", "", Field::Raw},
        {"Binary-verified 1.0.2.1 Jason protagonist model (MM3-64 ", ").", "已验证的杰森主角模型（", "）。", Field::Raw},
        {"Binary-verified 1.0.2.1 Lucia protagonist model (MM3-64 ", ").", "已验证的露西娅主角模型（", "）。", Field::Raw},
        {"Binary-verified 1.0.2.1 hardcoded protagonist ped model (predicate ", ").", "已验证的主角原型（", "）。", Field::Raw},
        {"Binary-verified 1.0.2.1 wildlife ped archetype (PSO init ", ").", "已验证的野生动物模型（", "）。", Field::Raw},
        {"Auto-loaded ", " human-scale world prop(s)", "已自动加载 ", " 个人物比例世界道具", Field::Count},
        {"Reloaded ", " add-on(s)", "已重新加载 ", " 个扩展", Field::Count},
        {"Healed ", " bodyguards", "已为 ", " 名保镖恢复生命值", Field::Count},
        {"Healed ", " bodyguard", "已为 ", " 名保镖恢复生命值", Field::Count},
        {"Dismissed ", " bodyguards", "已解散 ", " 名保镖", Field::Count},
        {"Dismissed ", " bodyguard", "已解散 ", " 名保镖", Field::Count},
        {"Teleported ", " bodyguards to you", "已将 ", " 名保镖传送至你身边", Field::Count},
        {"Teleported ", " bodyguard to you", "已将 ", " 名保镖传送至你身边", Field::Count},
        {"Browse ", " example .luau mod(s) in scripts/examples/ and copy one into scripts/ live.", "浏览 scripts/examples/ 中的 ", " 个示例 .luau 模组（复制到 scripts/ 即可实时生效）。", Field::Count},
        {"LAST ", " SPAWNED VEHICLES", "最近生成的 ", " 辆载具", Field::Count},
    };
    for (const auto& p : patterns) {
        if (!key.starts_with(p.before) || !key.ends_with(p.after) ||
            key.size() <= p.before.size() + p.after.size()) continue;
        const auto field = key.substr(p.before.size(), key.size() - p.before.size() - p.after.size());
        if (p.field == Field::Count && !digits(field)) continue;
        if (p.field == Field::Label && !builtin_zh_cn_table().contains(field)) continue;
        auto value = p.field == Field::Label ? localized(field) : std::string(field);
        const auto replace = [&](std::string_view from, std::string_view to) {
            if (const auto pos = value.find(from); pos != std::string::npos)
                value.replace(pos, from.size(), to);
        };
        if (p.before == "Last scanned distance (") replace(") and health (HP ", "，生命值 ");
        if (p.before == "Verified model '") replace("' [", "’ [");
        return std::string(p.left) + value + std::string(p.right);
    }
    if (key.starts_with("Browse ")) {
        const bool model = key.starts_with("Browse & search ");
        const std::string_view start = model ? "Browse & search " : "Browse ";
        const std::string_view sep = model ? " named " : " ";
        const std::string_view ending = model ? " ped models." : " item(s) - Enter to equip, Right/F7 to unequip.";
        const auto pos = key.find(sep, start.size());
        if (pos != std::string_view::npos && key.ends_with(ending) &&
            pos + sep.size() < key.size() - ending.size()) {
            const auto count = key.substr(start.size(), pos - start.size());
            const auto category = key.substr(pos + sep.size(), key.size() - ending.size() - pos - sep.size());
            if (digits(count)) return "浏览“" + localized(category) + "”中的 " + std::string(count) +
                (model ? " 个模型，可按名称搜索。" : " 件物品。回车穿戴，右方向键或 F7 卸下。");
        }
    }
    if (key.ends_with("].")) {
        for (const std::string_view marker : {" | Enter to morph [", " | Enter: Equip | Right / F7: Unequip ["}) {
            if (const auto pos = key.find(marker); pos != std::string_view::npos)
                return localized(key.substr(0, pos)) +
                    (marker == " | Enter to morph [" ? " · 回车切换模型 [" : " · 回车穿戴，右方向键或 F7 卸下 [") +
                    std::string(key.substr(pos + marker.size(), key.size() - pos - marker.size() - 1)) + "。";
        }
    }
    if (key.starts_with("Removes worn ") && key.ends_with("]")) {
        if (const auto pos = key.rfind(" [0x"); pos != std::string_view::npos)
            return localized(key.substr(0, pos)) + std::string(key.substr(pos));
    }
    if (const auto hp = key.find("m | HP "); hp != std::string_view::npos && hp > 0 &&
        key.substr(0, hp).find_first_not_of("0123456789.") == std::string_view::npos)
        return std::string(key.substr(0, hp)) + " 米 · 生命值 " + std::string(key.substr(hp + 7));
    if (key.starts_with("Distance: ") && key.ends_with(" - Select to Inspect / Quick Actions.")) {
        auto text = std::string(key.substr(10, key.size() - 10 - std::string_view(" - Select to Inspect / Quick Actions.").size()));
        if (auto pos = text.find(" | HP: "); pos != std::string::npos) text.replace(pos, 7, " · 生命值：");
        if (auto pos = text.find(" | Model: "); pos != std::string::npos) text.replace(pos, 10, " · 模型：");
        return "距离：" + text + "。选择后查看详情或快捷操作。";
    }
    if (digits(number)) {
        const auto tail = key.substr(number.size());
        if (tail == " Weapons" || tail == " Weapon") return std::string(number) + " 件武器";
        if (tail == " Presets" || tail == " Preset") return std::string(number) + " 个预设";
        if (tail == " Saved") return "已保存 " + std::string(number) + " 件";
        if (tail == " (Default)") return std::string(number) + "（默认）";
        if (tail.starts_with(" + Saved (") && tail.ends_with(")") && digits(tail.substr(10, tail.size()-11)))
            return std::string(number) + " 个预设 + 已存 " + std::string(tail.substr(10,tail.size()-11)) + " 件";
    }
    if (key.starts_with("Loadout ready: ") && key.ends_with(" weapons)")) {
        const auto pos = key.rfind(" (");
        if (pos != std::string_view::npos && pos >= 15 && pos+11 <= key.size())
            return "套装已就绪：" + localized(key.substr(15,pos-15)) + "（" +
                   std::string(key.substr(pos+2,key.size()-pos-11)) + " 件武器）";
    }
    if (key.starts_with("Saved weapon loadout (") && key.ends_with(")")) {
        const auto n = key.substr(22);
        const auto count = n.substr(0,n.find(' '));
        if (digits(count)) return "已保存武器套装（" + std::string(count) + " 件）";
    }
    for (const auto& [prefix, zh] : {std::pair{"Loadout processed: ", "已处理套装："},
            {"Longarm Carry Limit: ", "长枪携带上限："}, {"Acquired & equipped ", "已获取并装备："},
            {"Explosion: ", "爆炸效果："}, {"Detonated: ", "已触发："}}) {
        if (key.starts_with(prefix)) return zh + localized(key.substr(std::string_view(prefix).size()));
    }
    if (key.starts_with("Damage Multiplier: ")) {
        auto value = key.substr(19);
        const auto cut = value.find(" (One-Hit Kill ON)");
        return "伤害倍数：" + std::string(value.substr(0,cut)) +
               (cut == std::string_view::npos ? "" : "（一击必杀已开启）");
    }
    constexpr std::string_view acquire = "Acquires (or equips if owned) '";
    constexpr std::string_view via = "' via Scarlett inventory transaction.";
    if (key.starts_with(acquire) && key.ends_with(via) && key.size() > acquire.size()+via.size())
        return "获取“" + localized(key.substr(acquire.size(), key.size()-acquire.size()-via.size())) + "”，若已拥有则直接装备。";
    if (key.starts_with("Spawn '") && key.ends_with("stars/unstars."))
        return "生成载具 " + std::string(key.substr(7, key.find("'",7)-7)) + "。左右键、F7 或手柄 X 键可切换收藏。";
    if (key.ends_with("with its preset. Left/Right, F7, or Gamepad X stars/unstars.")) {
        if (const auto sep = key.find(" | Spawn '"); sep != std::string_view::npos) {
            const auto code = key.substr(0u, sep);
            const auto model_start = sep + std::string_view(" | Spawn '").size();
            const auto model_end = key.find('\'', model_start);
            const auto model = model_end != std::string_view::npos ? key.substr(model_start, model_end - model_start) : std::string_view{};
            return std::string(code) + " · 按预设生成 " + std::string(model) + "。左右键、F7 或手柄 X 键可切换收藏。";
        }
    }
    if (key.ends_with("stars/unstars the base model.")) {
        if (const auto sep = key.find(" | Spawn '"); sep != std::string_view::npos) {
            const auto code = key.substr(0u, sep);
            const auto model_start = sep + std::string_view(" | Spawn '").size();
            const auto model_end = key.find('\'', model_start);
            const auto model = model_end != std::string_view::npos ? key.substr(model_start, model_end - model_start) : std::string_view{};
            return std::string(code) + " · 按预设生成 " + std::string(model) + "。左右键、F7 或手柄 X 键可收藏基础车型。";
        }
        if (key.starts_with("Spawn '"))
            return "按原厂预设生成 " + std::string(key.substr(7,key.find("'",7)-7)) + "。左右键、F7 或手柄 X 键可收藏基础车型。";
    }
    if (key.starts_with("Filter all ") && key.ends_with("type, or favorites."))
        return "按首字母、品牌、类型或收藏状态筛选全部载具配置。";
    for (const auto& [prefix, zh] : {std::pair{"Starred ", "已收藏："}, {"Unstarred ", "已取消收藏："},
            {"Equipped ", "已装备："}, {"Equip requested for ", "已申请装备："},
            {"Spawned & entered ", "已生成并进入："}, {"Spawned ", "已生成："}}) {
        if (key.starts_with(prefix)) {
            const auto part = key.substr(std::string_view(prefix).size());
            if (builtin_zh_cn_table().contains(part)) return zh + localized(part);
        }
    }
    // Dynamic "N menu" / "N menus" / "N item" / "N items" badges.
    if (ends_with(key, " menus")) {
        return std::string(key.substr(0u, key.size() - 6u)) + " 个菜单";
    }
    if (ends_with(key, " menu")) {
        return std::string(key.substr(0u, key.size() - 5u)) + " 个菜单";
    }
    if (ends_with(key, " items")) {
        return std::string(key.substr(0u, key.size() - 6u)) + " 项";
    }
    if (ends_with(key, " item")) {
        return std::string(key.substr(0u, key.size() - 5u)) + " 项";
    }

    // Dynamic prefix patterns.
    if (starts_with(key, "Language: ")) {
        return "界面语言: " + std::string(key.substr(10u));
    }
    if (starts_with(key, "Applied handling preset: ")) {
        const std::string_view name = key.substr(25u);
        const auto& tbl = builtin_zh_cn_table();
        const std::string preset_key = "Preset: " + std::string(name);
        if (const auto it = tbl.find(preset_key); it != tbl.end()) {
            return "已应用调校预设: " + std::string(it->second);
        }
        return "已应用调校预设: " + std::string(name);
    }
    if (starts_with(key, "Light Group: ")) {
        return "灯光分组: " + std::string(key.substr(13u));
    }
    if (starts_with(key, "Paint: ")) {
        return "车漆: " + std::string(key.substr(7u));
    }
    if (starts_with(key, "Set Plate: ")) {
        return "设置车牌: " + std::string(key.substr(11u));
    }
    if (starts_with(key, "Install ")) {
        return "安装 " + std::string(key.substr(8u));
    }
    if (starts_with(key, "Remove ")) {
        return "移除 " + localized(key.substr(7u));
    }
    if (starts_with(key, "Delete: ")) {
        return "删除: " + std::string(key.substr(8u));
    }
    if (starts_with(key, "Reload ")) {
        return "重载 " + std::string(key.substr(7u));
    }
    if (starts_with(key, "Spawn all ") && key.find("verified VI 1.0.2.1 vehicles") != std::string_view::npos) {
        return "浏览并刷出全部已验证 VI 1.0.2.1 载具分类。";
    }
    if (key == "Instant 1-click respawn for your last 10 spawned vehicles.") {
        return "一键重新刷出最近生成的 10 辆载具。";
    }
    if (key == "Configure auto-warp, pit-stop upgrades, unlock, cleanup, and spawn godmode.") {
        return "配置刷车后自动进车、满状态整备、自动解锁、清理旧车与刷车无敌。";
    }
    if (key == "Install or remove binary-verified 1.0.2.1 nitrous boost and vehicle tracker mod items.") {
        return "安装或卸载 1.0.2.1 已验证氮气加速与载具追踪器改装件。";
    }
    if (key == "Verified 1.0.2.1 sirens, fullbeam/all lights, dirt & interior sliders, engine health, nitrous, plate.") {
        return "警笛、远光/全部灯光、车身污渍、引擎耐久、氮气与自定义车牌。";
    }

    // Additional narrow dynamic formats verified against current menu labels and notifications.
    {
        constexpr std::string_view pre = "Play on this NPC | Key: ";
        if (key.starts_with(pre) && key.size() > pre.size())
            return "在此 NPC 上播放 · 动作标识：" + std::string(key.substr(pre.size()));
    }
    {
        constexpr std::string_view pre = "Play on this NPC. Clip hash ";
        if (key.starts_with(pre) && key.size() > pre.size())
            return "在此 NPC 上播放。片段哈希：" + std::string(key.substr(pre.size()));
    }
    {
        constexpr std::string_view pre = "Rescans ", post = " for active, disabled, and example .luau mods.";
        if (key.starts_with(pre) && key.ends_with(post) && key.size() > pre.size() + post.size())
            return "重新扫描 " + std::string(key.substr(pre.size(), key.size() - pre.size() - post.size())) + " 中的已启用、已停用与示例 .luau 模组。";
    }
    for (std::string_view who : {std::string_view("Jason"), std::string_view("Lucia")}) {
        const std::string prefix = std::string(who) + " wardrobe loaded (";
        constexpr std::string_view suffix = " owned items)";
        if (key.starts_with(prefix) && key.ends_with(suffix) && key.size() > prefix.size() + suffix.size()) {
            const auto count = key.substr(prefix.size(), key.size() - prefix.size() - suffix.size());
            if (digits(count)) return "已加载" + localized(who) + "衣柜（" + std::string(count) + " 件已拥有物品）";
        }
    }
    {
        constexpr std::string_view pre = "Healed ", mid = " (HP ";
        if (key.starts_with(pre) && key.ends_with(")")) {
            const auto hp_pos = key.find(mid, pre.size());
            if (hp_pos != std::string_view::npos && hp_pos > pre.size()) {
                const auto hp = key.substr(hp_pos + mid.size(), key.size() - (hp_pos + mid.size()) - 1);
                if (digits(hp)) return "已为 " + localized(key.substr(pre.size(), hp_pos - pre.size())) + " 恢复生命值（HP " + std::string(hp) + "）";
            }
        }
    }
    {
        // Found N live preset(s) (M unlisted / standout) / Found N preset(s) for <model> (M unlisted / standout)
        constexpr std::string_view pre = "Found ", tail_tag = " unlisted / standout)";
        if (key.starts_with(pre) && key.ends_with(tail_tag)) {
            const auto paren = key.rfind(" (");
            if (paren != std::string_view::npos && paren > pre.size()) {
                const auto unlisted = key.substr(paren + 2, key.size() - (paren + 2) - tail_tag.size());
                if (digits(unlisted)) {
                    const auto head = key.substr(pre.size(), paren - pre.size());
                    constexpr std::string_view live_tag = " live preset(s)";
                    if (head.ends_with(live_tag)) {
                        const auto total = head.substr(0, head.size() - live_tag.size());
                        if (digits(total)) return "找到 " + std::string(total) + " 个实时载具预设（其中 " + std::string(unlisted) + " 个未列出 / 特色）";
                    }
                    constexpr std::string_view preset_for = " preset(s) for ";
                    if (const auto fp = head.find(preset_for); fp != std::string_view::npos) {
                        const auto total = head.substr(0, fp);
                        const auto disp = head.substr(fp + preset_for.size());
                        if (digits(total) && !disp.empty())
                            return "找到 " + std::string(total) + " 个预设：" + localized(disp) + "（其中 " + std::string(unlisted) + " 个未列出 / 特色）";
                    }
                }
            }
        }
    }
    {
        constexpr std::string_view pre = "Loaded ", mid = " preset(s) & ", tail = " wardrobe item(s)";
        if (key.starts_with(pre) && key.ends_with(tail)) {
            const auto mp = key.find(mid, pre.size());
            if (mp != std::string_view::npos) {
                const auto np = key.substr(pre.size(), mp - pre.size());
                const auto ni = key.substr(mp + mid.size(), key.size() - (mp + mid.size()) - tail.size());
                if (digits(np) && digits(ni)) return "已加载 " + std::string(np) + " 个预设与 " + std::string(ni) + " 件衣柜物品";
            }
        }
    }
    {
        constexpr std::string_view pre1 = "Pinned ", pre2 = "Unpinned ", post1 = " to Favorites", post2 = " from Favorites";
        if (key.starts_with(pre1) && key.ends_with(post1) && key.size() > pre1.size() + post1.size())
            return "已收藏：" + localized(key.substr(pre1.size(), key.size() - pre1.size() - post1.size()));
        if (key.starts_with(pre2) && key.ends_with(post2) && key.size() > pre2.size() + post2.size())
            return "已取消收藏：" + localized(key.substr(pre2.size(), key.size() - pre2.size() - post2.size()));
    }
    {
        constexpr std::string_view pre = "Protagonist switch to ", post = " declined by game";
        if (key.starts_with(pre) && key.ends_with(post) && key.size() > pre.size() + post.size())
            return "切换至" + localized(key.substr(pre.size(), key.size() - pre.size() - post.size())) + "被游戏拒绝";
    }
    {
        constexpr std::string_view pre = "Removes ", post = " via _REMOVE_MOD_ITEM_FROM_VEHICLE.";
        if (key.starts_with(pre) && key.ends_with(post) && key.size() > pre.size() + post.size())
            return "移除 " + localized(key.substr(pre.size(), key.size() - pre.size() - post.size())) + "（通过 _REMOVE_MOD_ITEM_FROM_VEHICLE）";
    }
    {
        constexpr std::string_view pre = "FACTORY PRESET | ";
        if (key.starts_with(pre) && key.size() > pre.size())
            return "原厂预设 | " + localized(key.substr(pre.size()));
    }
    {
        constexpr std::string_view post = " Uses the closest paint items available on this build.";
        if (key.ends_with(post) && key.size() > post.size()) {
            const auto head = key.substr(0, key.size() - post.size());
            if (builtin_zh_cn_table().contains(head))
                return localized(head) + "。此版本将使用最接近的车漆颜色。";
        }
    }
    {
        constexpr std::string_view pre = "ACTIVE NODE ";
        if (key.starts_with(pre) && key.size() > pre.size())
            return "当前剧情节点 " + std::string(key.substr(pre.size()));
    }
    if (key.ends_with(" fav")) {
        if (const auto bar = key.find(" | "); bar != std::string_view::npos) {
            const auto left_num = key.substr(0, bar);
            const auto right_num = key.substr(bar + 3, key.size() - (bar + 3) - std::string_view(" fav").size());
            if (digits(left_num) && digits(right_num)) return std::string(left_num) + " | " + std::string(right_num) + " 项收藏";
        }
    }
    return {};
}

// Built-in fallback for trailing "(N)" counter headings (e.g. "BODYGUARDS (12)").
// Kept separate from translate_zh_cn_dynamic() so user prefix overrides in zh-CN.json
// (such as "BODYGUARDS": "护卫") still customize counter headings without hijacking
// full built-in keys or structured dynamic templates.
std::string translate_zh_cn_stem_counter(std::string_view key) {
    const std::size_t lparen = key.rfind(" (");
    if (lparen == std::string_view::npos || lparen <= 1u || key.back() != ')') {
        return {};
    }
    const std::string_view stem = key.substr(0u, lparen);
    const std::string_view suffix = key.substr(lparen);
    const auto& tbl = builtin_zh_cn_table();
    if (const auto it = tbl.find(stem); it != tbl.end()) {
        return std::string(it->second) + std::string(suffix);
    }
    static constexpr std::pair<std::string_view, std::string_view> kStemMap[] = {
        {"Recently Spawned Vehicles", "最近生成的载具"},
        {"RECENTLY SPAWNED", "最近生成"},
        {"VEHICLE SPAWNER", "载具刷车器"},
        {"Favorite Vehicles", "收藏载具"},
        {"Manage Favorites", "管理收藏"},
        {"Manage Spawned Objects", "管理已生成物体"},
        {"Custom Vehicle Presets", "自定义载具预设"},
        {"SAVED BOOKMARKS", "自定义书签"},
        {"SAVED LOCATIONS", "已存地点"},
        {"LOADOUT PRESETS", "配置预设"},
        {"LUAU SCRIPTS", "Luau 脚本"},
        {"SPAWNED OBJECTS", "已生成物体"},
        {"NEARBY NPCS", "附近 NPC"},
        {"BODYGUARDS", "保镖"},
        {"LEONIDA LANDMARKS", "莱昂尼达地标"},
        {"SCENARIOS & EMOTES", "动作与场景表情"},
        {"ALL WORLD POIS", "全部世界地标"},
        {"ALL PEDS", "全部行人"},
        {"ALL WARDROBE ITEMS", "全部衣柜物品"},
        {"DELETE BOOKMARK", "删除书签"},
        {"DELETE LOADOUT", "删除配置"},
        {"EXAMPLE LUAU MODS", "示例 Luau 模组"},
        {"ALL PROPS", "全部物体"},
        {"WITH PICTURES", "含预览图"},
        {"With Pictures", "含预览图"},
        {"Prop Catalog", "物体目录"},
        {"Factory Versions", "原厂预设"},
        {"Unique Variants", "特殊变体"},
        {"Hidden & Unused", "隐藏与未启用"},
        {"INSTALLED ADD-ONS", "已安装载具扩展包"},
        {"ACTIVE STORY NODES", "活跃剧情节点"},
        {"SPAWN ANY NPC AS BODYGUARD", "将任意 NPC 生成为保镖"},
        {"ACQUIRE / EQUIP", "获取 / 装备武器"},
        {"FAVORITES", "收藏"},
        {"VEHICLE CLASSES", "载具分类"},
        {"STARRED VEHICLES", "星标载具"},
        {"CUSTOM PRESETS", "自定义预设"},
        {"SAVED SPOTS", "已存地点"},
        {"BOOKMARKS", "书签"},
        {"LIVE OUTFIT PRESETS", "实时服装预设"},
        {"LIVE CATALOG ITEMS & KITS", "实时目录物品与套装"},
        {"MATCHES", "匹配项"},
        {"WORLD POIS & SHOPS", "世界地标与商店"},
        {"ALL SCENARIOS", "全部场景动作"},
        {"BODYGUARD QUICK PICKS", "保镖快速选择"},
        {"VERIFIED PROPS CATALOG", "已验证物体目录"},
        {"HUMAN-SCALE WORLD PROPS", "常见尺寸世界道具"},
        {"VERIFIED PED & WILDLIFE", "已验证角色与野生动物"},
        {"LIVE LOADED PED MODELS", "当前已加载角色模型"},
        {"WARDROBE", "衣柜"},
        {"FAVORITE ANIMATIONS", "收藏动画"},
        {"ALL ANIMATIONS", "全部动画"},
        {"ALL STORY MISSIONS", "全部主线任务"},
        {"TRACKED NPCS", "已追踪的 NPC"},
        {"NPC SPAWNER QUICK PICKS", "NPC 生成器快速选择"},
        {"SPAWN ALL NPCS", "生成所有 NPC"},
        {"Bodyguard", "保镖"},
    };
    for (const auto& [en_stem, zh_stem] : kStemMap) {
        if (stem == en_stem) {
            return std::string(zh_stem) + std::string(suffix);
        }
    }
    return {};
}

constexpr std::size_t kMinPrefixStem = 4u;
constexpr std::string_view kFullwidthColon = "：";
constexpr std::pair<std::string_view, std::string_view> kKoreanSaveWarnings[] = {
    {"NPC disguise active. Restore your original protagonist before saving.",
     "NPC로 변신 중입니다. 저장하기 전에 원래 주인공을 복원하세요."},
    {"Story save submitted while disguised. Restore your protagonist before saving again.",
     "NPC로 변신한 상태에서 저장을 요청했습니다. 다시 저장하기 전에 주인공을 복원하세요."},
};
constexpr std::pair<std::string_view, std::string_view> kVietnameseSaveWarnings[] = {
    {"NPC disguise active. Restore your original protagonist before saving.",
     "Đang cải trang thành NPC. Hãy khôi phục nhân vật chính gốc trước khi lưu."},
    {"Story save submitted while disguised. Restore your protagonist before saving again.",
     "Đã yêu cầu lưu cốt truyện khi đang cải trang. Hãy khôi phục nhân vật chính trước khi lưu lại."},
};

std::span<const std::pair<std::string_view, std::string_view>> builtin_save_warnings(std::string_view code) noexcept {
    if (code == "ko-KR") return kKoreanSaveWarnings;
    if (code == "vi") return kVietnameseSaveWarnings;
    return {};
}

// Packs that translate the reusable phrases of catalogue help, not only whole sentences.
bool composes_catalogue_help(std::string_view code) noexcept {
    return code == "ko-KR" || code == "vi";
}

constexpr std::string_view kPrefixBoundaries = ": ('\"";

bool uses_fullwidth_colon(std::string_view code) noexcept {
    return code == "zh-CN" || code == "zh-TW" || code == "ja-JP";
}

bool space_split_is_safe(std::string_view rest) noexcept {
    if (rest.size() < 2u) {
        return false;
    }
    const char next = rest[1];
    return (next != ' ' && kPrefixBoundaries.find(next) != std::string_view::npos) ||
           std::isdigit(static_cast<unsigned char>(next)) != 0;
}

// Find the longest translated prefix of a label assembled with a runtime value.
template <typename LookupFn>
std::string translate_by_prefix(std::string_view key, bool fullwidth_colon, const LookupFn& lookup) {
    for (std::size_t cut = key.find_last_of(kPrefixBoundaries);
         cut != std::string_view::npos && cut >= kMinPrefixStem;
         cut = key.find_last_of(kPrefixBoundaries, cut - 1u)) {
        const auto stem_end = key.find_last_not_of(kPrefixBoundaries, cut - 1u);
        if (stem_end == std::string_view::npos || stem_end + 1u < kMinPrefixStem) {
            break;
        }
        const std::string_view rest = key.substr(cut);
        const char separator = rest.front();
        // Keep punctuation from entries such as "FILTER: " and "Owned: '".
        if (cut + 1u < key.size()) {
            if (const auto head = lookup(key.substr(0u, cut + 1u)); !head.empty()) {
                return std::string(head).append(rest.substr(1u));
            }
        }
        // A bare space in prose is insufficient evidence of an appended value.
        if (separator == ' ' && !space_split_is_safe(rest)) {
            continue;
        }
        const auto head = lookup(key.substr(0u, cut));
        if (head.empty()) {
            continue;
        }
        if (separator == ':' && fullwidth_colon) {
            const std::size_t value_start = rest.size() > 1u && rest[1] == ' ' ? 2u : 1u;
            return std::string(head).append(kFullwidthColon).append(rest.substr(value_start));
        }
        return std::string(head).append(rest);
    }
    return {};
}

} // namespace

bool decode_utf8_codepoint(std::string_view text,
                           std::size_t& pos,
                           std::uint32_t& out_cp) noexcept {
    if (pos >= text.size()) {
        return false;
    }
    const unsigned char b0 = static_cast<unsigned char>(text[pos]);
    if (b0 < 0x80u) {
        out_cp = b0;
        ++pos;
        return true;
    }
    if ((b0 & 0xE0u) == 0xC0u) {
        if (pos + 1u >= text.size()) return false;
        const unsigned char b1 = static_cast<unsigned char>(text[pos + 1u]);
        if ((b1 & 0xC0u) != 0x80u) return false;
        const std::uint32_t cp = (static_cast<std::uint32_t>(b0 & 0x1Fu) << 6u) |
                                 static_cast<std::uint32_t>(b1 & 0x3Fu);
        if (cp < 0x80u) return false; // overlong
        out_cp = cp;
        pos += 2u;
        return true;
    }
    if ((b0 & 0xF0u) == 0xE0u) {
        if (pos + 2u >= text.size()) return false;
        const unsigned char b1 = static_cast<unsigned char>(text[pos + 1u]);
        const unsigned char b2 = static_cast<unsigned char>(text[pos + 2u]);
        if ((b1 & 0xC0u) != 0x80u || (b2 & 0xC0u) != 0x80u) return false;
        const std::uint32_t cp = (static_cast<std::uint32_t>(b0 & 0x0Fu) << 12u) |
                                 (static_cast<std::uint32_t>(b1 & 0x3Fu) << 6u) |
                                 static_cast<std::uint32_t>(b2 & 0x3Fu);
        if (cp < 0x800u || (cp >= 0xD800u && cp <= 0xDFFFu)) return false;
        out_cp = cp;
        pos += 3u;
        return true;
    }
    if ((b0 & 0xF8u) == 0xF0u) {
        if (pos + 3u >= text.size()) return false;
        const unsigned char b1 = static_cast<unsigned char>(text[pos + 1u]);
        const unsigned char b2 = static_cast<unsigned char>(text[pos + 2u]);
        const unsigned char b3 = static_cast<unsigned char>(text[pos + 3u]);
        if ((b1 & 0xC0u) != 0x80u || (b2 & 0xC0u) != 0x80u || (b3 & 0xC0u) != 0x80u) return false;
        const std::uint32_t cp = (static_cast<std::uint32_t>(b0 & 0x07u) << 18u) |
                                 (static_cast<std::uint32_t>(b1 & 0x3Fu) << 12u) |
                                 (static_cast<std::uint32_t>(b2 & 0x3Fu) << 6u) |
                                 static_cast<std::uint32_t>(b3 & 0x3Fu);
        if (cp < 0x10000u || cp > 0x10FFFFu) return false;
        out_cp = cp;
        pos += 4u;
        return true;
    }
    return false;
}

bool is_valid_utf8(std::string_view text) noexcept {
    std::size_t pos = 0u;
    std::uint32_t cp = 0u;
    while (pos < text.size()) {
        if (!decode_utf8_codepoint(text, pos, cp)) {
            return false;
        }
    }
    return true;
}

bool string_contains_non_ascii(std::string_view text) noexcept {
    for (unsigned char c : text) {
        if (c >= 0x80u) {
            return true;
        }
    }
    return false;
}

bool is_cjk_codepoint(std::uint32_t cp) noexcept {
    return (cp >= 0x2E80u && cp <= 0x9FFFu) ||
           (cp >= 0xF900u && cp <= 0xFAFFu) ||
           (cp >= 0xFE30u && cp <= 0xFE4Fu) ||
           (cp >= 0xFF00u && cp <= 0xFFEFu) ||
           (cp >= 0xAC00u && cp <= 0xD7AFu) ||
           (cp >= 0x20000u && cp <= 0x2FA1Fu);
}

bool string_contains_cjk(std::string_view text) noexcept {
    std::size_t pos = 0u;
    std::uint32_t cp = 0u;
    while (pos < text.size()) {
        if (!decode_utf8_codepoint(text, pos, cp)) {
            ++pos;
            continue;
        }
        if (is_cjk_codepoint(cp)) {
            return true;
        }
    }
    return false;
}

void append_utf8_codepoint(std::string& out, std::uint32_t cp) {
    if (cp < 0x80u) {
        out.push_back(static_cast<char>(cp));
    } else if (cp < 0x800u) {
        out.push_back(static_cast<char>(0xC0u | (cp >> 6u)));
        out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
    } else if (cp < 0x10000u) {
        out.push_back(static_cast<char>(0xE0u | (cp >> 12u)));
        out.push_back(static_cast<char>(0x80u | ((cp >> 6u) & 0x3Fu)));
        out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
    } else if (cp <= 0x10FFFFu) {
        out.push_back(static_cast<char>(0xF0u | (cp >> 18u)));
        out.push_back(static_cast<char>(0x80u | ((cp >> 12u) & 0x3Fu)));
        out.push_back(static_cast<char>(0x80u | ((cp >> 6u) & 0x3Fu)));
        out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
    }
}

std::string to_upper_latin(std::string_view text) {
    const auto upper = [](std::uint32_t cp) noexcept -> std::uint32_t {
        const auto in = [cp](std::uint32_t first, std::uint32_t last) { return cp >= first && cp <= last; };
        if (in(0x0061u, 0x007Au) || (in(0x00E0u, 0x00FEu) && cp != 0x00F7u)) return cp - 0x20u;
        if (cp == 0x00FFu) return 0x0178u; // ÿ
        if (cp == 0x0131u) return 0x0049u; // ı
        const bool odd = (cp % 2u) != 0u;
        // Pairs of upper then lower. In two stretches of Latin Extended-A the lower one is even.
        if ((in(0x0100u, 0x0137u) || in(0x014Au, 0x0177u) || in(0x01A0u, 0x01A5u) ||
             in(0x1E00u, 0x1E95u) || in(0x1EA0u, 0x1EFFu)) && odd) return cp - 1u;
        if ((in(0x0139u, 0x0148u) || in(0x0179u, 0x017Eu) || cp == 0x01B0u) && !odd) return cp - 1u;
        return cp;
    };
    std::string out;
    out.reserve(text.size());
    std::size_t pos = 0u;
    while (pos < text.size()) {
        const std::size_t start = pos;
        std::uint32_t cp = 0u;
        if (decode_utf8_codepoint(text, pos, cp)) {
            append_utf8_codepoint(out, upper(cp));
        } else {
            out.push_back(text[start]);
            pos = start + 1u;
        }
    }
    return out;
}

std::filesystem::path resolve_default_locales_dir() {
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    const auto mod_dir = query_self_module_dir();
    if (!mod_dir.empty()) {
        return mod_dir / L"locales";
    }
    std::error_code ec;
    return std::filesystem::current_path(ec) / "locales";
#else
    // PengVIn: the locale files ship read-only in VISE's install folder under menu/locales.
    const auto mod_dir = platform::mod_dir();
    return mod_dir.empty() ? std::filesystem::path{} : (mod_dir / "menu" / "locales");
#endif
}

bool parse_locale_json(std::string_view raw,
                       std::unordered_map<std::string, std::string>& out_strings,
                       std::string& out_display_name) {
    out_strings.clear();
    out_display_name.clear();

    // Strip optional UTF-8 BOM.
    if (raw.size() >= 3u &&
        static_cast<unsigned char>(raw[0]) == 0xEFu &&
        static_cast<unsigned char>(raw[1]) == 0xBBu &&
        static_cast<unsigned char>(raw[2]) == 0xBFu) {
        raw.remove_prefix(3u);
    }

    std::size_t pos = 0u;
    skip_ws(raw, pos);
    if (pos >= raw.size() || raw[pos] != '{') {
        return false;
    }
    ++pos;

    std::unordered_map<std::string, std::string> parsed;
    std::string display_name;
    bool first = true;

    for (;;) {
        skip_ws(raw, pos);
        if (pos >= raw.size()) {
            return false;
        }
        if (raw[pos] == '}') {
            ++pos;
            break;
        }
        if (!first) {
            if (raw[pos] != ',') {
                return false;
            }
            ++pos;
            skip_ws(raw, pos);
            if (pos < raw.size() && raw[pos] == '}') {
                // Allow trailing comma gracefully.
                ++pos;
                break;
            }
        }
        first = false;

        std::string key;
        if (!parse_json_utf8_string(raw, pos, key)) {
            return false;
        }
        skip_ws(raw, pos);
        if (pos >= raw.size() || raw[pos] != ':') {
            return false;
        }
        ++pos;
        skip_ws(raw, pos);
        if (pos >= raw.size()) {
            return false;
        }

        if (key == "_meta" && raw[pos] == '{') {
            // Optional metadata block: { "name": "Français" }
            ++pos;
            bool meta_first = true;
            for (;;) {
                skip_ws(raw, pos);
                if (pos >= raw.size()) return false;
                if (raw[pos] == '}') { ++pos; break; }
                if (!meta_first) {
                    if (raw[pos] != ',') return false;
                    ++pos;
                    skip_ws(raw, pos);
                }
                meta_first = false;
                std::string mk;
                if (!parse_json_utf8_string(raw, pos, mk)) return false;
                skip_ws(raw, pos);
                if (pos >= raw.size() || raw[pos] != ':') return false;
                ++pos;
                skip_ws(raw, pos);
                if (pos < raw.size() && raw[pos] == '"') {
                    std::string mv;
                    if (!parse_json_utf8_string(raw, pos, mv)) return false;
                    if (mk == "name" && !mv.empty()) {
                        display_name = std::move(mv);
                    }
                } else {
                    if (!skip_json_value(raw, pos)) return false;
                }
            }
            continue;
        }

        if (raw[pos] == '"') {
            std::string val;
            if (!parse_json_utf8_string(raw, pos, val)) {
                return false;
            }
            if (key == "_name") {
                if (!val.empty()) {
                    display_name = std::move(val);
                }
            } else if (!key.empty() && !val.empty() &&
                       (parsed.size() < kMaxLocaleEntries || parsed.find(key) != parsed.end())) {
                parsed[std::move(key)] = std::move(val);
            }
        } else {
            if (!skip_json_value(raw, pos)) {
                return false;
            }
        }
    }

    skip_ws(raw, pos);
    if (pos != raw.size()) {
        return false;
    }

    out_strings = std::move(parsed);
    out_display_name = std::move(display_name);
    return true;
}

MenuI18n::MenuI18n() : locales_dir_(resolve_default_locales_dir()) {
    refresh_locales();
}

MenuI18n::MenuI18n(std::filesystem::path locales_dir)
    : locales_dir_(std::move(locales_dir)) {
    refresh_locales();
}

void MenuI18n::set_locales_dir(std::filesystem::path locales_dir) {
    std::lock_guard<std::mutex> lk(mutex_);
    locales_dir_ = std::move(locales_dir);
    refresh_locales_locked();
}

std::filesystem::path MenuI18n::locales_dir() const {
    std::lock_guard<std::mutex> lk(mutex_);
    return locales_dir_;
}

void MenuI18n::refresh_locales() {
    std::lock_guard<std::mutex> lk(mutex_);
    refresh_locales_locked();
}

std::vector<std::string> MenuI18n::take_load_warnings() {
    std::lock_guard<std::mutex> lk(mutex_);
    return std::exchange(load_warnings_, {});
}

void MenuI18n::refresh_locales_locked() {
    overrides_.clear();
    load_warnings_.clear();
    if (ensure_locales_dir(locales_dir_)) {
        std::error_code ec;
        for (auto entry = std::filesystem::directory_iterator(locales_dir_, ec);
             !ec && entry != std::filesystem::directory_iterator();
             entry.increment(ec)) {
            const auto& p = entry->path();
            std::string ext = p.extension().string();
            for (char& c : ext) {
                c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
            }
            if (ext != ".json" || !is_safe_locale_file(p)) {
                continue;
            }
            const auto warn = [&](const std::string& reason) {
                load_warnings_.push_back("vise-menu: skipping locale " + p.filename().string() + " (" + reason + ")");
            };
            std::error_code size_error;
            const auto bytes = std::filesystem::file_size(p, size_error);
            if (size_error) {
                warn("cannot determine file size");
                continue;
            }
            if (bytes > kMaxLocaleFileBytes) {
                warn(std::to_string(bytes) + " bytes exceeds limit of " +
                     std::to_string(kMaxLocaleFileBytes) + " bytes");
                continue;
            }
            const std::string raw_stem = p.stem().string();
            const std::string code = sanitize_language_code(raw_stem);
            if (code.empty()) {
                continue;
            }
            std::ifstream ifs(p, std::ios::binary);
            std::string raw(static_cast<std::size_t>(bytes), '\0');
            if (!ifs.read(raw.data(), static_cast<std::streamsize>(bytes)) ||
                ifs.peek() != std::char_traits<char>::eof()) {
                warn("read failed or file size changed");
                continue;
            }
            std::unordered_map<std::string, std::string> strings;
            std::string display_name;
            if (!parse_locale_json(raw, strings, display_name)) {
                warn("invalid locale JSON");
                continue;
            }
            if (display_name.empty()) {
                display_name = default_display_name_for_code(code);
            }
            overrides_[code] = LoadedOverride{code, std::move(display_name), std::move(strings)};
        }
    }

    // If active language was an external file that disappeared, fall back to "en".
    if (active_language_ != "en" && active_language_ != "zh-CN" &&
        overrides_.find(active_language_) == overrides_.end()) {
        active_language_ = "en";
    }
    ++revision_;
}

bool MenuI18n::set_language(std::string_view code) {
    const std::string clean = sanitize_language_code(code);
    std::lock_guard<std::mutex> lk(mutex_);
    const bool known = (clean == "en") || (clean == "zh-CN") ||
                       (overrides_.find(clean) != overrides_.end());
    const std::string next = known ? clean : std::string("en");
    if (active_language_ != next) {
        active_language_ = next;
        ++revision_;
    }
    return known;
}

std::string MenuI18n::language() const {
    std::lock_guard<std::mutex> lk(mutex_);
    return active_language_;
}

std::string MenuI18n::language_display_name(std::string_view code) const {
    const std::string clean = sanitize_language_code(code);
    std::lock_guard<std::mutex> lk(mutex_);
    if (const auto it = overrides_.find(clean); it != overrides_.end() && !it->second.display_name.empty()) {
        return it->second.display_name;
    }
    return default_display_name_for_code(clean);
}

std::vector<LocaleDescriptor> MenuI18n::available_locales() const {
    std::lock_guard<std::mutex> lk(mutex_);
    std::vector<LocaleDescriptor> out;
    out.push_back(LocaleDescriptor{
        "en",
        overrides_.count("en") ? overrides_.at("en").display_name : std::string("English"),
        true,
        overrides_.count("en") > 0u,
    });
    out.push_back(LocaleDescriptor{
        "zh-CN",
        overrides_.count("zh-CN") ? overrides_.at("zh-CN").display_name : std::string("简体中文"),
        true,
        overrides_.count("zh-CN") > 0u,
    });

    std::vector<std::string> extra_codes;
    for (const auto& [code, ov] : overrides_) {
        if (code != "en" && code != "zh-CN") {
            extra_codes.push_back(code);
        }
    }
    std::sort(extra_codes.begin(), extra_codes.end());
    for (const auto& code : extra_codes) {
        const auto& ov = overrides_.at(code);
        out.push_back(LocaleDescriptor{code, ov.display_name, false, true});
    }
    return out;
}

bool MenuI18n::active_language_needs_cjk() const {
    std::lock_guard<std::mutex> lk(mutex_);
    if (active_language_ == "zh-CN" || active_language_ == "zh-TW" ||
        active_language_ == "ja" || active_language_ == "ko" || active_language_ == "ko-KR") {
        return true;
    }
    if (const auto it = overrides_.find(active_language_); it != overrides_.end()) {
        if (string_contains_non_ascii(it->second.display_name)) {
            return true;
        }
        for (const auto& [k, v] : it->second.strings) {
            (void)k;
            if (string_contains_non_ascii(v)) {
                return true;
            }
        }
    }
    return false;
}

std::string MenuI18n::translate_locked(const std::string& code, std::string_view key) const {
    if (key.empty()) {
        return {};
    }
    const bool fullwidth_colon = uses_fullwidth_colon(code);
    if (const auto ov_it = overrides_.find(code); ov_it != overrides_.end()) {
        const auto& strings = ov_it->second.strings;
        const auto lookup_override = [&strings](std::string_view text) -> std::string_view {
            const auto it = strings.find(std::string(text));
            return it == strings.end() ? std::string_view{} : std::string_view(it->second);
        };
        if (const auto exact = lookup_override(key); !exact.empty()) {
            return std::string(exact);
        }
        if (composes_catalogue_help(code)) {
            // Catalogue help combines reusable phrases with model IDs, hashes and coordinates.
            // Preserve the variable fields and never interpret a translation as a format string.
            using V = std::string_view;
            const auto tr = [&](V part) {
                const auto hit = lookup_override(part);
                return std::string(hit.empty() ? part : hit);
            };
            for (V prefix : {"Enter: Play | Right/F7/X: Toggle Favorite | Key: ",
                             "Enter: Play | Right/F7/X: Unfavorite | Key: "}) {
                if (key.starts_with(prefix)) return tr(prefix) + std::string(key.substr(prefix.size()));
            }
            constexpr V rescan = " for active, disabled, and example .luau mods.";
            if (key.starts_with("Rescans ") && key.ends_with(rescan)) {
                return tr("Rescans") + ": " + std::string(key.substr(8, key.size() - 8 - rescan.size()));
            }
            constexpr V intro = "so open-world intro scenes & launchers stream in cleanly.";
            if (key.starts_with("Teleports near ") && key.ends_with(intro)) {
                const auto trigger = key.find(" start trigger ");
                if (trigger != V::npos && trigger >= 15) {
                    return std::string(key.substr(15, trigger - 15)) + " " +
                           std::string(key.substr(trigger + 15, key.size() - trigger - 15 - intro.size())) + tr(intro);
                }
            }
            constexpr V equip = "Enter to equip, Right/F7 to unequip.";
            if (key.starts_with("Browse ")) {
                const bool model = key.starts_with("Browse & search ");
                const V prefix = model ? "Browse & search " : "Browse ";
                const V sep = model ? " named " : " ";
                const V suffix = model ? " ped models." : " item(s) - Enter to equip, Right/F7 to unequip.";
                const auto pos = key.find(sep, prefix.size());
                if (key.ends_with(suffix) && pos != V::npos && pos + sep.size() < key.size() - suffix.size()) {
                    const auto category = key.substr(pos + sep.size(), key.size() - suffix.size() - pos - sep.size());
                    return tr(category) + " (" + std::string(key.substr(prefix.size(), pos - prefix.size())) +
                           ") | " + tr(model ? "Browse & search" : equip);
                }
            }
            constexpr V travel = " via safe ground-sweep teleport.";
            if (key.ends_with(travel)) {
                const auto pos = key.find(" (");
                const auto end = key.size() - travel.size();
                if (pos != V::npos && pos < end) {
                    const auto region = key.substr(0, key.substr(0, pos).rfind(' '));
                    return tr(region) + std::string(key.substr(pos, end - pos)) + " " + tr(travel.substr(1));
                }
            }
            constexpr V scenario = " in place via TASK_START_SCENARIO_IN_PLACE_HASH.";
            if (key.starts_with("Plays '") && key.ends_with(scenario)) {
                return tr("Plays") + " " + std::string(key.substr(6, key.size() - 6 - scenario.size()))
                    + " (TASK_START_SCENARIO_IN_PLACE_HASH)";
            }
            // A saved name can itself contain a pipe or a field label.
            constexpr V apply = "Apply loadout '";
            constexpr V remove = " (Right/F7/X: Delete)";
            const bool loadout = key.starts_with(apply) && key.ends_with(remove);
            if (loadout || key.find(" | ") != V::npos) {
                std::string result;
                V rest = key;
                if (loadout) {
                    rest.remove_suffix(remove.size());
                    rest.remove_prefix(apply.size());
                    const auto close = loadout_name_end(rest);
                    if (close == V::npos) return std::string(key);
                    result = tr(apply) + std::string(rest.substr(0, close + 1));
                    rest.remove_prefix(close + 1);
                    if (rest.starts_with(" | ")) {
                        result += " | ";
                        rest.remove_prefix(3);
                    }
                }
                while (!rest.empty()) {
                    const auto split = rest.find(" | ");
                    const V part = rest.substr(0, split);
                    if (const auto hash = part.find(" [0x"); hash != V::npos) {
                        const V action = part.substr(0, hash);
                        constexpr V animal = "Enter to spawn ";
                        constexpr V role = " as bodyguard";
                        if (action.starts_with(animal) && action.ends_with(role)) {
                            result += tr("Enter to spawn as bodyguard") + ": " +
                                      std::string(action.substr(animal.size(), action.size() - animal.size() - role.size()));
                        } else {
                            result += tr(action);
                        }
                        result += part.substr(hash);
                    } else if (const auto sep = part.find(": "); sep != V::npos &&
                               (part.starts_with("Script: ") || part.starts_with("Bare script: ") ||
                                part.starts_with("Stage 1: ") || part.starts_with("Stage 1 hash: "))) {
                        result += tr(part.substr(0, sep)) + ": " + tr(part.substr(sep + 2));
                    } else if (const auto hit = lookup_override(part); !hit.empty()) {
                        result += hit;
                    } else if (auto prefix = translate_by_prefix(part, fullwidth_colon, lookup_override); !prefix.empty()) {
                        result += prefix;
                    } else {
                        result += part;
                    }
                    if (split == V::npos) break;
                    result += " | ";
                    rest.remove_prefix(split + 3);
                }
                if (loadout) result += tr(remove);
                return result;
            }
        }
        if (code == "zh-CN") {
            using V = std::string_view;
            // Language data lives outside the binary. Keep bare words scoped to clothing.
            const auto clothing = [&](V text) {
                const auto pos = text.ends_with(")") ? text.rfind(" (") : V::npos;
                const auto stem = text.substr(0, pos);
                const auto variant = pos == V::npos ? V{} : text.substr(pos + 2, text.size() - pos - 3);
                const auto name = lookup_override("cnw." + std::string(stem));
                const auto colour = lookup_override("cnw." + std::string(variant));
                if (name.empty() && colour.empty()) return std::string{};
                auto result = name.empty() ? translate_zh_cn_dynamic("wardrobe.label." + std::string(stem)) : std::string(name);
                if (!variant.empty()) {
                    result += "（" + (colour.empty() ? translate_zh_cn_dynamic("wardrobe.label." + std::string(variant)) : std::string(colour)) + "）";
                }
                return result;
            };
            if (key.starts_with("wardrobe.label.")) {
                if (auto label = clothing(key.substr(15)); !label.empty()) return label;
            }
            const auto hash = [](V digits) {
                std::uint64_t value = 0;
                auto end = digits.data() + digits.size();
                const auto parsed = std::from_chars(digits.data(), end, value, 16);
                return parsed.ec == std::errc{} && parsed.ptr == end ? value : std::uint64_t{};
            };
            if (key.starts_with("Ped 0x") || key.starts_with("NPC 0x")) {
                if (const auto* ped = ped_catalog::find_ped_catalog_entry(hash(key.substr(6)))) {
                    const auto display = lookup_override(ped->name);
                    if (!display.empty()) return std::string(display) + " [" + std::string(key.substr(4)) + "]";
                }
                return "未知角色 " + std::string(key.substr(4));
            }
            if (key.starts_with("Item 0x") && key.size() == 15) {
                const auto* item = wardrobe_catalog::find_wardrobe_item(static_cast<std::uint32_t>(hash(key.substr(7))));
                if (item && item->name_idx != 0) {
                    const auto original = wardrobe_catalog::format_wardrobe_item_label(*item);
                    auto name = clothing(original);
                    if (name.empty()) name = translate_zh_cn_dynamic("wardrobe.label." + original);
                    return name + " · " + std::string(key.substr(5));
                }
                return "未知物品 " + std::string(key.substr(5));
            }
            if (key.starts_with("Kit 0x")) {
                auto label = "服饰套件 " + std::string(key.substr(4));
                if (label.ends_with(" pcs)")) label.replace(label.size()-5,5," 件)");
                return label;
            }
            if (key.starts_with("Preset 0x")) return "穿搭预设 " + std::string(key.substr(7));
            if (key.starts_with("Prop 0x")) return "未知物体 " + std::string(key.substr(5));
            if (key.starts_with("World Prop [")) return "场景物体 " + std::string(key.substr(11));
            if (key.starts_with("Loaded Prop [")) return "已加载物体 " + std::string(key.substr(12));
            if (auto s = zh_bank_credit_limit_text(key); !s.empty()) return s;
            if (auto s = zh_transfer_refused_text(key); !s.empty()) return s;
            if (auto s = zh_stripped_outfit_text(key); !s.empty()) return s;
            if (auto s = zh_criminal_profile_text(key); !s.empty()) return s;
            if (auto s = zh_entity_status_suffix(key, [&](std::string_view part) -> std::string {
                    if (const std::string ov(lookup_override(part)); !ov.empty()) return ov;
                    const auto& tbl = builtin_zh_cn_table();
                    const auto it = tbl.find(part);
                    return it == tbl.end() ? std::string(part) : std::string(it->second);
                }); !s.empty()) return s;
        } else {
            if (auto prefixed = translate_by_prefix(key, fullwidth_colon, lookup_override); !prefixed.empty()) {
                return prefixed;
            }
        }
    }
    if (code == "zh-CN") {
        const auto& tbl = builtin_zh_cn_table();
        const auto lookup_builtin = [&tbl](std::string_view text) -> std::string_view {
            const auto it = tbl.find(text);
            return it == tbl.end() ? std::string_view{} : it->second;
        };
        if (const auto exact = lookup_builtin(key); !exact.empty()) {
            return std::string(exact);
        }
        if (auto dynamic = translate_zh_cn_dynamic(key); !dynamic.empty()) {
            return dynamic;
        }
        if (const auto ov_it = overrides_.find(code); ov_it != overrides_.end()) {
            const auto& strings = ov_it->second.strings;
            const auto lookup_override = [&strings](std::string_view text) -> std::string_view {
                const auto it = strings.find(std::string(text));
                return it == strings.end() ? std::string_view{} : std::string_view(it->second);
            };
            if (auto prefixed = translate_by_prefix(key, fullwidth_colon, lookup_override); !prefixed.empty()) {
                return prefixed;
            }
        }
        if (auto stem = translate_zh_cn_stem_counter(key); !stem.empty()) {
            return stem;
        }
        if (auto prefixed = translate_by_prefix(key, fullwidth_colon, lookup_builtin); !prefixed.empty()) {
            return prefixed;
        }
    }
    return std::string(key);
}

std::string MenuI18n::translate(std::string_view key) const {
    std::lock_guard<std::mutex> lk(mutex_);
    auto text = translate_locked(active_language_, key);
    // Expand embedded IDs in help text and notifications, once. Do not rewrite input.
    // Values returned by an exact locale override are final and never rewritten.
    const auto exact_override = [this](std::string_view k) {
        const auto pack = overrides_.find(active_language_);
        if (pack == overrides_.end()) return false;
        const auto hit = pack->second.strings.find(std::string(k));
        return hit != pack->second.strings.end() && !hit->second.empty();
    };
    if (active_language_ == "zh-CN" && text.find('_') != std::string::npos &&
        text.find(" · ") == std::string::npos && !exact_override(key)) {
        if (auto it = overrides_.find(active_language_); it != overrides_.end()) {
            constexpr std::string_view chars = "abcdefghijklmnopqrstuvwxyz0123456789_";
            for (std::size_t i = text.find('_'); i != std::string::npos; i = text.find('_', i)) {
                const std::size_t start = text.find_last_not_of(chars, i) + 1;
                const auto end = text.find_first_not_of(chars, i);
                const auto id = text.substr(start, end - start);
                const auto match = it->second.strings.find(id);
                if (match != it->second.strings.end() && match->second.ends_with(" · " + id)) {
                    text.replace(start, id.size(), match->second);
                    i = start + match->second.size();
                } else if (end == std::string::npos) break;
                else i = end;
            }
        }
    }
    return text;
}

std::string MenuI18n::translate_builtin(std::string_view key) const {
    std::lock_guard<std::mutex> lk(mutex_);
    // Save warnings must remain independent of user-editable locale files.
    for (const auto& [source, text] : builtin_save_warnings(active_language_)) {
        if (key == source) return std::string(text);
    }
    if (active_language_ == "zh-CN") {
        const auto& tbl = builtin_zh_cn_table();
        if (const auto it = tbl.find(key); it != tbl.end() && !it->second.empty()) {
            return std::string(it->second);
        }
    }
    return std::string(key);
}

bool MenuI18n::translate_scoped(std::string_view key, std::string& out) const {
    std::lock_guard<std::mutex> lk(mutex_);
    auto text = translate_locked(active_language_, key);
    if (text.empty() || text == key) return false;
    out = std::move(text);
    return true;
}

std::string MenuI18n::translate_in(std::string_view code, std::string_view key) const {
    const std::string clean = sanitize_language_code(code);
    std::lock_guard<std::mutex> lk(mutex_);
    return translate_locked(clean, key);
}

std::string MenuI18n::collect_active_utf8_corpus() const {
    std::lock_guard<std::mutex> lk(mutex_);
    std::string corpus;
    corpus.reserve(8192u);
    // Always include built-in & community language names so Settings > Language renders
    // CJK, Latin-Extended, and Cyrillic names crisply even while the UI is set to English.
    corpus += "English 简体中文 Español Português (BR) Deutsch Français Русский ";
    if (uses_fullwidth_colon(active_language_)) {
        corpus += kFullwidthColon;
    }
    for (const auto& [code, ov] : overrides_) {
        (void)code;
        corpus += ov.display_name;
        corpus.push_back(' ');
    }
    for (const auto& warning : builtin_save_warnings(active_language_)) corpus += warning.second;
    if (active_language_ == "zh-CN") {
        for (const auto& [k, v] : builtin_zh_cn_table()) {
            (void)k;
            corpus += v;
        }
        corpus += "获取若已拥有则直接装备“”按原厂预设生成基础车型左右键或手柄可切换收藏取消并进入申请：。";
        corpus += "套装已就绪件武器个预设默认保存处理获取并装备长枪携带上限爆炸效果触发伤害倍数一击必杀已开启（）：";
        corpus += "、。上下不个中为主件会传伴位作你使保值全共其切删到制前加动募卸原及变可右同名后向吻命和品哈回型复外娅家将已希带干并应快恢情或戴扫招拥择按换捷描搜搭撤操擦方有杰查森模次此浏清物狗猫玩生用留的看短离种称穿等筛类精索自至色蛙血被西观览角解认设证该详距身车载迹送选部野销锁键镖除露青面预验鱼鲨鳄鸟默";
        corpus += "、。《》个中义人仅件传位作例保值停公切列创到刷前加动原可右后向启和哈回地场夹定小已希并度建开弧当态成或扫找捕换据探描撞播收放数文新方无时星景未本标段测点状生用的知碰示脚自至英藏行表证识请起车载运近追送里重键镖阶附面项验";
        corpus += "、。一万上下不与个中为主久义书人从他令件任传伴但位体余作使例保修倍值偏停允元充免入全公关其具典兼再写冷减出切列删到制前剧加务动包单即却卸参发取可台右号同后向启命和品哈回在地场型境墙增备复天失头字存安定容导将小少已布希常并应度开式弹当录往待得快情成或戴户所扣执找拆拒择换捷接搭播收改放效数文新方无时是景暂更替有期未本束来果柜查标栏案档模次款正此段气永求治法消源滤漆点热片版牌物率环现生用由电画疗的盘目看确磁示种秒称程穿立符第等签米类系线结绝缺置美能脚自至航色药获菜藏行衣补表被装规角解认记许设识该请读豁败账贴资超身车转载输近进送选逗速部配里重金钱银链锁键镖镜长闭间阶附限除面页项预额飞高";
        corpus += "标记重载执法豁免秒更新脚本时间戳容量满拒绝接收槽位可能已先启进行热附着放地面移至身边参数";
        corpus += "未知角色物品服饰套件穿搭预设场景已加载";
        // Dynamic pattern glyphs used in translate_zh_cn_dynamic
        corpus += "最近生成的载具刷车器收藏管理已生成物体自定义预设书签已存地点配置脚本附近保镖莱昂尼达地标动作场景表情全部世界行人衣柜物品删除示例模组个菜单项界面语言已应用调校灯光分组车漆设置车牌安装卸载重载浏览并出分类一键重新辆满状态整备自动进清理旧无敌氮气加速追踪器改装件警笛远光污渍引擎耐久";
        corpus += "原厂预览图显示基础车型选择或预设回车将“”第章主线角色任务联系人剧情流程节点活跃目录未命名我的车库搜索动物命名暂停力量体能专注均设为级训练等级实时生命值整数不可用该选项当前不在页面上绑定保留恢复冲突键也是热生效条件始终仅步行副方块移除进入检查注册状态原生表中刷新流式动作包动画未能播放存入转账特殊变体隐藏含扩展方案跳过排队重命名";
        corpus += "×米左右中大小号宽窄版匝道国道州际公路（）";
        corpus += "运行时预设部件项未收录特色实时引擎拒绝生成超时未知原因已追踪服装移除失败排队请求就绪匹配字典流索引片段时长秒；：·—‘’";
        corpus += "已拦截请等待流式卸载冷却防止连续重启任务导致崩溃达运行脚本数量上限先禁用一个示例超过大小限制载具主角切换中止保镖器不可用应用配置开关离线模式将车牌文字设为环境滤镜暂停活跃节点内再按一次跳过剧情代码完成超时空闲若车辆卡在搬家卡车中可尝试轻点倒车脱困推进至此独立存档位启动跟随游戏提示警笛转账无法从以下账户扣款存入物体未加载任务捕获句柄角色模型变形返回当前玩家自定义子菜单注册来源处于状态同名副本读取时间戳刷新安装并启用写入星标套件套配常见尺寸道具收藏全部主线";
        corpus += "出厂预设仅部件读取捕获更新缺失多余或套件未确认请检查车牌姿态，";
    }
    if (const auto ov_it = overrides_.find(active_language_); ov_it != overrides_.end()) {
        for (const auto& [k, v] : ov_it->second.strings) {
            (void)k;
            corpus += v;
        }
    }
    return corpus;
}

std::uint64_t MenuI18n::revision() const noexcept {
    std::lock_guard<std::mutex> lk(mutex_);
    return revision_;
}

MenuI18n& global_menu_i18n() {
    static MenuI18n instance;
    return instance;
}

} // namespace vise_menu
