#include "trainer.hpp"
#include "menu_rows.hpp"

#include <vise_story.hpp>

#include <algorithm>
#include <charconv>
#include <chrono>
#include <cstdio>
#include <string_view>

namespace vise_menu {

namespace {

std::string story_skip_warning(uint32_t node) {
    constexpr uint32_t kMeetTheHeders = 0x2AEA11A4u;
    if (node == kMeetTheHeders) {
        return "Skipping Meet the Heders can leave Lorena's BuckMe payee missing and block the Halifax quest. "
               "If the car is stuck in the moving truck, try pumping LT to reverse out.";
    }
    return "Skipping missions can skip side-task setup. Skipping Meet the Heders can break Send money to Lorena and the Halifax quest.";
}

bool parse_decimal_suffix(std::string_view text, std::string_view prefix, std::size_t& out) noexcept {
    if (!text.starts_with(prefix))
        return false;
    const auto tail = text.substr(prefix.size());
    if (tail.empty())
        return false;
    std::size_t value = 0;
    const auto end = tail.data() + tail.size();
    const auto res = std::from_chars(tail.data(), end, value, 10);
    if (res.ec != std::errc{} || res.ptr != end)
        return false;
    out = value;
    return true;
}

bool parse_hex32_suffix(std::string_view text, std::string_view prefix, uint32_t& out) noexcept {
    if (!text.starts_with(prefix))
        return false;
    const auto tail = text.substr(prefix.size());
    if (tail.empty() || tail.size() > 8u)
        return false;
    uint32_t value = 0;
    const auto end = tail.data() + tail.size();
    const auto res = std::from_chars(tail.data(), end, value, 16);
    if (res.ec != std::errc{} || res.ptr != end || value == 0u)
        return false;
    out = value;
    return true;
}

std::string hex32_bare(uint32_t value) {
    char buf[16]{};
    std::snprintf(buf, sizeof(buf), "%08X", static_cast<unsigned>(value));
    return buf;
}

std::string format_story_node_label(uint32_t node) {
    const auto hash = format_hash32(node);
    if (const auto* mission = vise::story::find(node); mission && mission->title[0] != '\0')
        return std::string(mission->title) + " (" + hash + ")";
    return "Flow node " + hash;
}

// The 1 Hz active-node walk is only useful while those rows are on screen.
bool story_nodes_page_open(std::string_view id) noexcept {
    constexpr std::string_view kActiveNode = "story_flow_active_node_";
    return id == "story_flow_active" || id == "world_missions" ||
           (id.size() > kActiveNode.size() && id.starts_with(kActiveNode));
}

} // namespace

void Trainer::add_story_flow_catalog_rows(MenuPage& page) {
    bool available = false;
    bool running = false;
    std::size_t active_count = 0;
    {
        std::lock_guard lock(state_mutex_);
        available = story_flow_available_;
        running = story_flow_running_live_;
        active_count = active_story_nodes_cache_.size();
    }

    page.rows.push_back(make_section("STORY FLOW (1.0.2.1)"));
    auto active_row = make_submenu(
        "Active Story Nodes",
        "Inspect or pass active story nodes. Skipping missions can skip side-task setup.",
        "story_flow_active");
    if (!available) {
        active_row.right_text = "INSPECT";
    } else {
        active_row.right_text = std::to_string(active_count) + (running ? " | RUN" : " | PAUSED");
    }
    page.rows.push_back(std::move(active_row));

    auto all = make_submenu("Search All Flow Nodes",
                            "Search by title, chapter, category, ID or hash. Story jumps can skip side-task setup.",
                            "story_flow_all");
    all.right_text = std::to_string(vise::story::missions.size());
    page.rows.push_back(std::move(all));
    for (int chapter = 1; chapter <= 5; ++chapter) {
        const auto label = std::to_string(chapter);
        page.rows.push_back(make_submenu("Chapter " + label, "Browse story nodes by category. Story jumps can skip side-task setup.",
                                        "story_flow_chapter_" + label));
    }
}

bool Trainer::try_build_story_flow_page(const std::string& menu_id, MenuPage& out) {
    if (menu_id == "story_flow_active") {
        out = build_story_flow_active_page();
        return true;
    }
    uint32_t active_node = 0u;
    if (parse_hex32_suffix(menu_id, "story_flow_active_node_", active_node)) {
        out = build_story_flow_active_node_detail(active_node);
        return true;
    }
    if (menu_id == "story_flow_all") {
        out = build_story_flow_page(0);
        return true;
    }
    std::size_t index = 0u;
    if (parse_decimal_suffix(menu_id, "story_flow_chapter_", index) && index >= 1u && index <= 5u) {
        out = build_story_flow_page(static_cast<int>(index));
        return true;
    }
    if (parse_decimal_suffix(menu_id, "story_flow_node_", index)) {
        out = build_story_flow_detail(index);
        return true;
    }
    return false;
}

MenuPage Trainer::build_story_flow_active_page() {
    MenuPage page{};
    page.id = "story_flow_active";
    page.subtitle = "STORY FLOW / ACTIVE NODES  [/ SEARCH]";
    page.searchable = true;

    bool available = false;
    bool running = false;
    std::vector<uint32_t> nodes;
    {
        std::lock_guard lock(state_mutex_);
        available = story_flow_available_;
        running = story_flow_running_live_;
        nodes = active_story_nodes_cache_;
    }

    page.rows.push_back(make_section("ACTIVE STORY FLOW (1.0.2.1)"));
    const std::string status_badge = !available ? "UNAVAILABLE"
        : (running ? "RUNNING (" : "PAUSED (") + std::to_string(nodes.size()) + ")";
    page.rows.push_back(make_action(
        "Refresh Active Story Nodes",
        "Samples FlowContext active nodes and runner state on the 1.0.2.1 story thread via VISE::_FLOW_REFRESH.",
        [this]() {
            enqueue([this]() {
                refresh_story_flow_active_snapshot(true);
                notify_story_flow_refreshed();
            });
        },
        status_badge));

    page.rows.push_back(make_section("ACTIVE STORY NODES (" + std::to_string(nodes.size()) + ")"));
    if (nodes.empty()) {
        page.rows.push_back(make_action(
            available ? "No Active Story Nodes" : "Story Flow Snapshot Pending",
            available ? "No active nodes are currently present in FlowContext. Press Refresh above to re-sample."
                      : "Enter gameplay on 1.0.2.1 and press Refresh Active Story Nodes above.",
            [this]() {
                enqueue([this]() {
                    refresh_story_flow_active_snapshot(true);
                    notify_story_flow_refreshed();
                });
            },
            available ? "0" : "WAIT"));
        return page;
    }

    // Show named story catalog nodes first for readability, preserving deterministic order.
    std::stable_partition(nodes.begin(), nodes.end(), [](uint32_t node) {
        const auto* mission = vise::story::find(node);
        return mission != nullptr && mission->title[0] != '\0';
    });

    for (const uint32_t node : nodes) {
        const auto hash = format_hash32(node);
        const auto* mission = vise::story::find(node);
        const std::string title = (mission && mission->title[0] != '\0')
            ? std::string(mission->title)
            : "Flow node " + hash;
        std::string description;
        if (mission) {
            description = "Chapter " + std::to_string(mission->chapter) + " / " +
                          vise::story::category_name(mission->category) + " | " + hash;
            if (mission->id[0] != '\0')
                description += std::string(" | ") + mission->id;
        } else {
            description = "Active story graph node " + hash + " (unnamed in catalog).";
        }
        auto row = make_submenu(title, std::move(description), "story_flow_active_node_" + hex32_bare(node));
        row.right_text = mission ? ("CH " + std::to_string(mission->chapter)) : "ACTIVE";
        page.rows.push_back(std::move(row));
    }
    return page;
}

MenuPage Trainer::build_story_flow_active_node_detail(uint32_t node) {
    MenuPage page{};
    page.id = "story_flow_active_node_" + hex32_bare(node);
    const auto hash = format_hash32(node);
    const auto* mission = vise::story::find(node);
    const std::string label = format_story_node_label(node);

    page.subtitle = (mission && mission->title[0] != '\0')
        ? std::string(mission->title)
        : "ACTIVE NODE " + hash;

    bool is_active_now = false;
    bool pass_armed = false;
    {
        std::lock_guard lock(state_mutex_);
        is_active_now = std::find(active_story_nodes_cache_.begin(),
                                  active_story_nodes_cache_.end(), node) != active_story_nodes_cache_.end();
        const auto now = std::chrono::steady_clock::now();
        pass_armed = story_pass_confirm_node_ == node && now <= story_pass_confirm_until_;
    }

    if (mission) {
        page.rows.push_back(make_section("CHAPTER " + std::to_string(mission->chapter) + " / " +
                                         vise::story::category_name(mission->category)));
    } else {
        page.rows.push_back(make_section("ACTIVE STORY NODE / " + hash));
    }

    std::string pass_desc = story_skip_warning(node) +
        " Marks this node complete. Press twice within 3 seconds to confirm. Requires free roam. Use a separate save slot.";
    if (mission && mission->id[0] != '\0')
        pass_desc += std::string(" Content ID: ") + mission->id + ".";
    page.rows.push_back(make_action(
        "Skip / Pass Active Node",
        std::move(pass_desc),
        [this, node, label]() {
            request_pass_active_story_node(node, label);
        },
        pass_armed ? "CONFIRM (3S)" : (is_active_now ? "PASS (0)" : "STALE")));

    page.rows.push_back(make_action(
        "Refresh Active Story Nodes",
        "Re-samples active nodes on the story thread to verify whether this node completed.",
        [this]() {
            enqueue([this]() {
                refresh_story_flow_active_snapshot(true);
                notify_story_flow_refreshed();
            });
        },
        is_active_now ? "ACTIVE" : "NOT ACTIVE"));

    return page;
}

MenuPage Trainer::build_story_flow_page(int chapter) {
    MenuPage page{};
    page.id = chapter ? "story_flow_chapter_" + std::to_string(chapter) : "story_flow_all";
    page.subtitle = chapter ? "STORY FLOW / CHAPTER " + std::to_string(chapter) : "STORY FLOW / ALL CHAPTERS";
    page.searchable = true;

    constexpr std::array categories{
        vise::story::Category::Story, vise::story::Category::Contact,
        vise::story::Category::Character, vise::story::Category::Task,
    };
    for (int current = 1; current <= 5; ++current) {
        if (chapter && current != chapter)
            continue;
        for (const auto category : categories) {
            const std::string group = "Chapter " + std::to_string(current) + " / " +
                                      vise::story::category_name(category);
            const auto group_start = page.rows.size();
            for (std::size_t i = 0; i < vise::story::missions.size(); ++i) {
                const auto& mission = vise::story::missions[i];
                if (mission.chapter != current || mission.category != category)
                    continue;
                if (page.rows.size() == group_start)
                    page.rows.push_back(make_section(group));
                const auto hash = format_hash32(mission.node);
                const std::string title = mission.title[0] ? mission.title : "Flow node " + hash;
                const std::string description = group + " | " + hash +
                    (mission.id[0] ? std::string(" | ") + mission.id : "");
                auto row = make_submenu(title, description, "story_flow_node_" + std::to_string(i));
                if (mission.self_start)
                    row.right_text = "AUTO-START";
                page.rows.push_back(std::move(row));
            }
        }
    }
    return page;
}

MenuPage Trainer::build_story_flow_detail(std::size_t index) {
    MenuPage page{};
    page.id = "story_flow_node_" + std::to_string(index);
    if (index >= vise::story::missions.size())
        return page;
    const auto& mission = vise::story::missions[index];
    const auto hash = format_hash32(mission.node);
    const std::string label = format_story_node_label(mission.node);
    page.subtitle = mission.title[0] ? mission.title : "FLOW NODE " + hash;
    page.rows.push_back(make_section("CHAPTER " + std::to_string(mission.chapter) + " / " +
                                    vise::story::category_name(mission.category)));

    page.rows.push_back(make_action(
        "Run Story Flow",
        story_skip_warning(mission.node) + " Advances the story to this node. Use a separate save slot. " +
            (mission.self_start ? "This node can start on its own." : "Follow the game's mission prompt."),
        [this, node = mission.node]() {
            enqueue([this, node]() {
                if (save_protection_.disguised()) {
                    notify("Restore the original protagonist before running Story Flow");
                    return;
                }
                vise::NativeCall mission_active{};
                const bool readable = inv_.call_raw(vise::story::mission_active_hash, mission_active);
                if (!readable) {
                    notify("Story Flow is unavailable in this session");
                    return;
                }
                double cooldown = 0.0;
                {
                    std::lock_guard lock(state_mutex_);
                    cooldown = mission_teardown_cooldown_sec_;
                }
                if (mission_active.return_bool() || cooldown > 0.0 ||
                    !missions::scan_active_mission_threads(inv_).empty() ||
                    mission_stream_.phase != missions::MissionStreamPhase::Idle) {
                    notify("Story Flow requires free roam and a settled mission teardown");
                    return;
                }
                vise::NativeCall call{};
                call.push_u32(node);
                if (!inv_.call_raw(vise::story::flow_run_hash, call)) {
                    notify("Story Flow is unavailable in this session");
                } else if (!call.return_bool()) {
                    notify("Story Flow blocked by an active mission, flow request or teardown");
                } else {
                    watched_story_node_ = node;
                    watched_story_is_pass_ = false;
                    notify("Story Flow queued for " + format_hash32(node));
                }
            });
        }, hash));

    bool is_active_now = false;
    bool pass_armed = false;
    {
        std::lock_guard lock(state_mutex_);
        is_active_now = std::find(active_story_nodes_cache_.begin(),
                                  active_story_nodes_cache_.end(),
                                  mission.node) != active_story_nodes_cache_.end();
        const auto now = std::chrono::steady_clock::now();
        pass_armed = story_pass_confirm_node_ == mission.node && now <= story_pass_confirm_until_;
    }
    if (is_active_now) {
        page.rows.push_back(make_action(
            "Skip / Pass Active Node",
            story_skip_warning(mission.node) +
                " Marks this node complete. Press twice within 3 seconds to confirm. Use a separate save slot.",
            [this, node = mission.node, label]() {
                request_pass_active_story_node(node, label);
            },
            pass_armed ? "CONFIRM (3S)" : "ACTIVE | PASS"));
    }

    return page;
}

void Trainer::request_pass_active_story_node(uint32_t node, const std::string& label) {
    const auto now = std::chrono::steady_clock::now();
    bool confirmed = false;
    {
        std::lock_guard lock(state_mutex_);
        if (story_pass_confirm_node_ == node && now <= story_pass_confirm_until_) {
            story_pass_confirm_node_ = 0u;
            story_pass_confirm_until_ = {};
            confirmed = true;
        } else {
            story_pass_confirm_node_ = node;
            story_pass_confirm_until_ = now + std::chrono::seconds(3);
        }
    }
    if (!confirmed) {
        notify("Press again within 3s to skip/pass " + label + " (code 0)");
        return;
    }
    enqueue([this, node, label]() {
        if (save_protection_.disguised()) {
            notify("Restore the original protagonist before modifying Story Flow");
            return;
        }
        {
            std::lock_guard lock(state_mutex_);
            const bool live = std::find(active_story_nodes_cache_.begin(),
                                        active_story_nodes_cache_.end(),
                                        node) != active_story_nodes_cache_.end();
            if (!live) {
                notify("Story node is no longer active. Refresh Active Story Nodes and try again.");
                return;
            }
        }
        vise::NativeCall mission_active{};
        if (!inv_.call_raw(vise::story::mission_active_hash, mission_active)) {
            notify("Story Flow pass is unavailable in this session");
            return;
        }
        if (mission_active.return_bool()) {
            notify("Story Flow pass requires a ticking runner (not mid-mission)");
            return;
        }
        vise::NativeCall call{};
        call.push_u32(node);
        call.push_i32(vise::story::kDefaultPassCode);
        if (!inv_.call_raw(vise::story::flow_pass_node_hash, call)) {
            notify("Story Flow pass is unavailable in this session");
        } else if (!call.return_bool()) {
            notify("Story Flow pass blocked by an active mission or pending flow request");
        } else {
            watched_story_node_ = node;
            watched_story_is_pass_ = true;
            notify("Story Flow pass queued for " + label);
        }
    });
}

void Trainer::refresh_story_flow_active_snapshot(bool force_core_refresh) {
    if (force_core_refresh) {
        vise::NativeCall refresh_call{};
        (void)inv_.call_raw(vise::story::flow_refresh_hash, refresh_call);
    }
    vise::NativeCall run_call{};
    vise::NativeCall count_call{};
    if (!inv_.call_raw(vise::story::flow_is_running_hash, run_call) ||
        !inv_.call_raw(vise::story::flow_active_count_hash, count_call)) {
        std::lock_guard lock(state_mutex_);
        story_flow_available_ = false;
        story_flow_running_live_ = false;
        active_story_nodes_cache_.clear();
        return;
    }

    const bool running = run_call.return_bool();
    const uint32_t raw_count = count_call.return_u32();
    const uint32_t capped_count = std::min<uint32_t>(raw_count, 4096u);
    std::vector<uint32_t> nodes;
    nodes.reserve(capped_count);
    for (uint32_t i = 0; i < capped_count; ++i) {
        vise::NativeCall node_call{};
        node_call.push_u32(i);
        if (!inv_.call_raw(vise::story::flow_active_node_hash, node_call))
            break;
        const uint32_t h = node_call.return_u32();
        if (h != 0u)
            nodes.push_back(h);
    }
    std::lock_guard lock(state_mutex_);
    story_flow_available_ = true;
    story_flow_running_live_ = running;
    active_story_nodes_cache_ = std::move(nodes);
}

void Trainer::notify_story_flow_refreshed() {
    bool ok = false;
    std::size_t count = 0;
    {
        std::lock_guard lock(state_mutex_);
        ok = story_flow_available_;
        count = active_story_nodes_cache_.size();
    }
    if (!ok)
        notify("Story Flow inspection is unavailable in this session");
    else
        notify("Story Flow refreshed (" + std::to_string(count) + " active)");
}

bool Trainer::story_flow_pending() const {
    vise::NativeCall call{};
    if (!inv_.call_raw(vise::story::flow_status_hash, call))
        return false;
    const auto status = static_cast<vise::story::FlowStatus>(call.return_i32(1));
    return status == vise::story::FlowStatus::queued || status == vise::story::FlowStatus::running;
}

void Trainer::advance_story_flow_status() {
    const auto now = std::chrono::steady_clock::now();
    bool page_open = false;
    {
        std::lock_guard lock(state_mutex_);
        page_open = story_nodes_page_open(open_menu_page_);
    }
    if (page_open && now >= next_story_active_poll_) {
        refresh_story_flow_active_snapshot(false);
        next_story_active_poll_ = now + std::chrono::seconds(1);
    }

    if (!watched_story_node_)
        return;
    vise::NativeCall call{};
    if (!inv_.call_raw(vise::story::flow_status_hash, call))
        return;
    const auto status = static_cast<vise::story::FlowStatus>(call.return_i32(1));
    if (call.return_u64() == watched_story_node_ &&
        (status == vise::story::FlowStatus::queued || status == vise::story::FlowStatus::running))
        return;
    if (call.return_u64() == watched_story_node_) {
        notify(std::string(watched_story_is_pass_ ? "Story Flow pass " : "Story Flow ") +
               vise::story::status_name(status) + " for " +
               format_hash32(watched_story_node_));
        refresh_story_flow_active_snapshot(false);
    }
    watched_story_node_ = 0;
    watched_story_is_pass_ = false;
}

} // namespace vise_menu
