#include "vicehook_flow.hpp"

#include <vicehook/main.h>
#include <vise/script_program_1021.hpp>
#include <vise/story_script.hpp>
#include <vise_story.hpp>

#include "mission_replay.hpp"

#include <charconv>
#include <cstdio>
#include <initializer_list>

namespace vise::compat {
namespace {

namespace missions = vise_menu::missions;
namespace hash = vise_menu::natives::hash;
using Clock = std::chrono::steady_clock;
using namespace std::chrono_literals;

std::string_view word(std::string_view& line)
{
    const auto first = line.find_first_not_of(" \t\r\n");
    if (first == line.npos) {
        line = {};
        return {};
    }
    line.remove_prefix(first);
    const auto past = line.find_first_of(" \t\r\n");
    const auto token = line.substr(0, past);
    line.remove_prefix(token.size());
    return token;
}

bool parse_number(std::string_view text, uint32_t& result, int base)
{
    if (base == 16 && (text.starts_with("0x") || text.starts_with("0X")))
        text.remove_prefix(2);
    if (text.empty())
        return false;
    const auto end = text.data() + text.size();
    const auto parsed = std::from_chars(text.data(), end, result, base);
    return parsed.ec == std::errc{} && parsed.ptr == end;
}

std::string hex_id(uint32_t value)
{
    char buffer[11]{};
    std::snprintf(buffer, sizeof(buffer), "0x%08X", static_cast<unsigned>(value));
    return buffer;
}

vise_status_t invoke(const vise_host_api_v1& host, uint64_t id, vise_native_ctx_v1& call) noexcept
{
#ifdef _MSC_VER
    __try {
#endif
        return host.invoke_native ? host.invoke_native(host.ctx, id, &call) : VISE_ERR_UNAVAILABLE;
#ifdef _MSC_VER
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return VISE_ERR_INTERNAL;
    }
#endif
}

bool call(const vise_host_api_v1& host, uint64_t id, std::initializer_list<uint64_t> args,
          uint32_t* result = nullptr) noexcept
{
    vise_native_ctx_v1 native{};
    native.size = sizeof(native);
    native.arg_count = static_cast<uint32_t>(args.size());
    std::copy(args.begin(), args.end(), native.args);
    if (invoke(host, id, native) != VISE_OK)
        return false;
    if (result) {
        if (native.return_count == 0)
            return false;
        *result = static_cast<uint32_t>(native.returns[0]);
    }
    return true;
}

bool inspect_threads(const vise_host_api_v1& host,
                     std::vector<missions::ActiveMissionThread>& threads)
{
    if (!call(host, hash::SCRIPT_THREAD_ITERATOR_RESET, {}))
        return false;
    for (unsigned index = 0; index < 256; ++index) {
        uint32_t thread = 0;
        uint32_t script = 0;
        if (!call(host, hash::SCRIPT_THREAD_ITERATOR_GET_NEXT_THREAD_ID, {}, &thread))
            return false;
        if (thread == 0)
            return true;
        if (!call(host, hash::GET_NAME_OF_SCRIPT_WITH_THIS_ID, {thread}, &script))
            return false;
        if (const auto* mission = missions::find_mission_by_script_hash(script)) {
            threads.push_back({static_cast<int32_t>(thread), script,
                               mission->mission_name, mission->script_name});
        }
    }
    return false;
}

int mission_flag(const vise_vh_compat_services_v1& services)
{
    return services.mission_flag ? services.mission_flag(services.ctx) : -1;
}

std::string story_status(const vise_host_api_v1& host)
{
    vise_native_ctx_v1 status{};
    status.size = sizeof(status);
    if (invoke(host, vise::story::flow_status_hash, status) != VISE_OK || status.return_count < 2)
        return {};
    const auto node = static_cast<uint32_t>(status.returns[0]);
    const auto state = static_cast<vise::story::FlowStatus>(static_cast<int32_t>(status.returns[1]));
    std::string text = std::string("VISE story flow: ") + vise::story::status_name(state);
    if (node)
        text += " " + hex_id(node);
    return text;
}

bool inspect_entry(const vise_host_api_v1& host, const vise_vh_compat_services_v1& services,
                   uint32_t script, uint32_t& entry, uint32_t& argc)
{
    if (services.script_entry)
        return services.script_entry(services.ctx, script, &entry, &argc) != 0;
    vise_target_image_info_v1 image{};
    image.size = sizeof(image);
    vise::core::ScriptProgramInfo info{};
    if (!services.live_game || !host.target_image ||
        host.target_image(host.ctx, &image) != VISE_OK || image.coff_timestamp != 1794606036u ||
        !vise::core::inspect_loaded_program_1021(image.base_address, script, info) ||
        !info.first_entry_valid)
        return false;
    entry = info.first_entry_hash;
    argc = info.first_entry_arg_count;
    return true;
}

void report(const vise_host_api_v1& host, vise_log_level_t level, std::string_view message)
{
    if (host.log)
        host.log(host.ctx, level, {message.data(), message.size()});
}

} // namespace

int ViceHookFlow::run(const vise_host_api_v1& host, const vise_vh_compat_services_v1& services,
                      std::string_view line, std::string& output)
{
    const auto error = [&output](std::string_view message) {
        output = "error: ";
        output += message;
        return 0;
    };
    const auto command = word(line);
    if (command == "jump") {
        uint32_t node = 0;
        if (!parse_number(word(line), node, 16) || !node)
            return error("usage: jump NODE");
        if (!word(line).empty())
            return error("VISE story flow accepts one node and the default jump settings");
        if (script_ || Clock::now() < next_launch_)
            return error("mission replay is streaming or in teardown cooldown");
        uint32_t queued = 0;
        if (!call(host, vise::story::flow_run_hash, {node}, &queued))
            return error("VISE story flow launcher unavailable");
        if (!queued) {
            const auto status = story_status(host);
            return error(status.empty() ? "VISE story flow refused the node" : status);
        }
        output = "Queued story flow jump " + hex_id(node);
        return 1;
    }
    if (command == "start" || command == "stop" || command == "post" ||
        command == "pass" || command == "arm" ||
        command == "node" || command == "guid" || command == "finished") {
        return error("story graph runner unavailable in VISE");
    }
    if (command == "launch") {
        const auto script = word(line);
        const auto stage = word(line);
        if (script.empty() || !word(line).empty())
            return error("usage: launch SCRIPT [STAGE_HASH]");
        uint32_t id = 0;
        if (!(script.starts_with("0x") && parse_number(script, id, 16)))
            id = vise_menu::natives::joaat32(script);
        const auto* mission = missions::find_mission_by_script_hash(id);
        if (!mission || mission->tier == missions::MissionTestTier::KnownCrash ||
            mission->tier == missions::MissionTestTier::NoThread)
            return error("unknown or unsafe mission replay script");
        uint32_t selected_stage = mission->stage1_hash;
        if (!stage.empty() && !parse_number(stage, selected_stage, 16))
            return error("invalid stage hash");
        if (script_ != 0 || Clock::now() < next_launch_)
            return error("mission replay is streaming or in teardown cooldown");
        uint32_t story_active = 0;
        if (call(host, vise::story::mission_active_hash, {}, &story_active) && story_active)
            return error("story flow or a mission is active");
        std::vector<missions::ActiveMissionThread> threads;
        if (mission_flag(services) != 0 || !inspect_threads(host, threads) || !threads.empty())
            return error("mission replay requires confirmed free roam with no active mission");
        script_ = id;
        stage_ = selected_stage;
        deadline_ = Clock::now() + 10s;
        const auto progress = advance(host, services);
        output = progress == Progress::waiting ? "Streaming mission " + hex_id(id) : last_result_;
        return progress != Progress::failed;
    }
    if (!command.empty() && command != "status" && command != "ctl" && command != "active")
        return error("unknown flow command");
    uint32_t limit = 300;
    const auto argument = word(line);
    if ((!argument.empty() && (command != "active" || !parse_number(argument, limit, 10))) ||
        !word(line).empty())
        return error("usage: active [COUNT]");
    std::vector<missions::ActiveMissionThread> threads;
    if (command != "active")
        output = story_status(host);
    const int flag = mission_flag(services);
    if (flag < 0 || !inspect_threads(host, threads)) {
        if (!output.empty())
            return 1;
        return error("VISE mission flag or script thread iterator unavailable");
    }
    if (!output.empty())
        output += '\n';
    output += std::string("VISE mission replay: ") + (flag ? "mission active" : "free roam");
    if (script_)
        output += "\nStreaming mission " + hex_id(script_);
    if (!last_result_.empty())
        output += "\nLast replay: " + last_result_;
    for (size_t i = 0; i < std::min<size_t>(limit, threads.size()); ++i) {
        const auto& thread = threads[i];
        output += "\n" + hex_id(thread.script_hash) + " " + thread.script_name +
                  " (thread " + std::to_string(thread.thread_id) + ")";
    }
    if (limit < threads.size())
        output += "\n(listed " + std::to_string(limit) + " of " + std::to_string(threads.size()) + ")";
    return 1;
}

ViceHookFlow::Progress ViceHookFlow::advance(const vise_host_api_v1& host,
                                             const vise_vh_compat_services_v1& services)
{
    const auto fail = [&](const char* reason) {
        stop(host);
        last_result_ = std::string("error: ") + reason;
        report(host, VISE_LOG_WARN, last_result_);
        return Progress::failed;
    };
    const uint32_t script = script_;
    uint32_t loaded = 0;
    if (!call(host, hash::HAS_SCRIPT_WITH_NAME_HASH_LOADED, {script}, &loaded))
        return fail("script streaming status unavailable");
    if (!loaded) {
        if (Clock::now() >= deadline_)
            return fail("mission script streaming timed out");
        if (!requested_) {
            uint32_t exists = 0;
            if (!call(host, hash::DOES_SCRIPT_WITH_NAME_HASH_EXIST, {script}, &exists) || !exists ||
                !call(host, hash::REQUEST_SCRIPT_WITH_NAME_HASH_ASYNC, {script, 0, 0}))
                return fail("could not request mission script");
            requested_ = true;
        }
        return Progress::waiting;
    }
    uint32_t entry = 0;
    uint32_t argc = 0;
    uint32_t story_active = 0;
    std::vector<missions::ActiveMissionThread> threads;
    if ((call(host, vise::story::mission_active_hash, {}, &story_active) && story_active) ||
        mission_flag(services) != 0 || !inspect_threads(host, threads) || !threads.empty())
        return fail("a mission became active during streaming");
    if (!inspect_entry(host, services, script, entry, argc))
        return fail("mission entry unavailable or requires a managed descriptor");
    // Replay never builds a GC object. argc > 0 is need_descriptor; a payload
    // on a zero-arg entry is size_mismatch. Both refuse the native start.
    switch (vise::core::story_launch_allowed(argc, false, 0u, 0u, 0u)) {
    case vise::core::StoryLaunchDecision::allow:
        break;
    case vise::core::StoryLaunchDecision::size_mismatch:
        return fail("mission entry payload size mismatch");
    case vise::core::StoryLaunchDecision::need_descriptor:
        return fail("mission entry requires a managed descriptor");
    case vise::core::StoryLaunchDecision::invalid_type:
        return fail("mission entry unavailable or requires a managed descriptor");
    }
    // Verify the setup and cleanup natives before creating a thread.
    if (!nativeExists(hash::SET_PROGRAM_GUID_FOR_THREAD) ||
        !nativeExists(hash::SETUP_SCRIPT_THREAD_PAUSED) || !nativeExists(hash::TERMINATE_THREAD))
        return fail("mission thread setup natives unavailable");
    uint32_t thread = 0;
    if (!call(host, hash::START_NEW_SCRIPT_WITH_NAME_HASH, {script, 0, entry}, &thread) || !thread)
        return fail("mission script returned no thread");
    next_launch_ = Clock::now() + 30s;
    if (!call(host, hash::SET_PROGRAM_GUID_FOR_THREAD, {thread, script, stage_, script}) ||
        !call(host, hash::SETUP_SCRIPT_THREAD_PAUSED, {thread, 0})) {
        (void)call(host, hash::TERMINATE_THREAD, {thread});
        return fail("mission thread setup failed");
    }
    stop(host);
    last_result_ = "Started mission " + hex_id(script) + " (thread " + std::to_string(thread) + ")";
    report(host, VISE_LOG_INFO, last_result_);
    return Progress::started;
}

void ViceHookFlow::tick(const vise_host_api_v1& host, const vise_vh_compat_services_v1& services)
{
    if (script_)
        (void)advance(host, services);
}

void ViceHookFlow::stop(const vise_host_api_v1& host) noexcept
{
    if (requested_)
        (void)call(host, hash::SET_SCRIPT_WITH_NAME_HASH_AS_NO_LONGER_NEEDED, {script_});
    requested_ = false;
    script_ = 0;
}

} // namespace vise::compat
