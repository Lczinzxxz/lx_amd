// A fake PengVIn host for tests/dev_bridge.rs: upstream's DevBridge with port/dev_bridge_platform.cpp,
// taking its listener from a host table the test fills, answering real HTTP on 127.0.0.1.
#include "dev_bridge_platform.hpp"

#include <pengvin_mod.h>

#include <arpa/inet.h>
#include <cerrno>
#include <chrono>
#include <cstddef>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <functional>
#include <mutex>
#include <netinet/in.h>
#include <sstream>
#include <string>
#include <string_view>
#include <sys/socket.h>
#include <sys/stat.h>
#include <thread>
#include <unistd.h>
#include <vector>

namespace {

pengvin_host_api_t g_fake_host{};
int32_t g_listen_result = 0; // 0: open a real listener; otherwise returned as is
uint32_t g_listen_backlog = 0u;
uint32_t g_listen_calls = 0u;
uint32_t g_listen_busy = 0u; // this many calls answer EADDRINUSE first
std::vector<uint16_t> g_listen_ports;
// Log lines come from the test's thread and the supervisor's.
std::mutex g_logged_mutex;
std::vector<std::string> g_logged;
std::string g_failure;

// Card grab: every request is answered at once with a 2x2 frame of the request's seq.
uint32_t g_grab_requested = 0u;
pengvin_card_grab_notify_fn g_grab_notify = nullptr;
uintptr_t g_grab_notify_user = 0u;
bool g_grab_has_frame = false;

int32_t fake_listen(uintptr_t, uint16_t port, uint32_t backlog, uint16_t* out_port)
{
    g_listen_backlog = backlog;
    ++g_listen_calls;
    g_listen_ports.push_back(port);
    if (g_listen_result != 0)
        return g_listen_result;
    if (g_listen_busy > 0u) {
        --g_listen_busy;
        return -EADDRINUSE;
    }
    const int fd = socket(AF_INET, SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
    if (fd < 0)
        return -errno;
    sockaddr_in addr{};
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    addr.sin_port = htons(port);
    if (bind(fd, reinterpret_cast<const sockaddr*>(&addr), sizeof(addr)) != 0 ||
        listen(fd, static_cast<int>(backlog)) != 0) {
        const int err = errno;
        close(fd);
        return -err;
    }
    socklen_t len = sizeof(addr);
    if (out_port != nullptr && getsockname(fd, reinterpret_cast<sockaddr*>(&addr), &len) == 0)
        *out_port = ntohs(addr.sin_port);
    return fd;
}

void fake_grab_set_notify(uintptr_t, pengvin_card_grab_notify_fn cb, uintptr_t user)
{
    g_grab_notify = cb;
    g_grab_notify_user = user;
}

void fake_grab_request(uintptr_t, uint32_t seq, bool, const uint32_t (*)[4])
{
    g_grab_requested = seq;
    g_grab_has_frame = seq != 0u;
    if (seq != 0u && g_grab_notify != nullptr)
        g_grab_notify(g_grab_notify_user);
}

bool fake_grab_take(uintptr_t, pengvin_card_grab_take_fn cb, uintptr_t user)
{
    if (!g_grab_has_frame)
        return false;
    g_grab_has_frame = false;
    static const uint8_t kPixels[16] = {255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255};
    cb(user, g_grab_requested, 2u, 2u, false, nullptr, kPixels, sizeof(kPixels));
    return true;
}

vise_status_t VISE_CALL fake_eval(const char* code, size_t code_len, uint32_t timeout_ms, char* out_json,
                                  size_t out_cap, size_t* out_len)
{
    const std::string json = "{\"ok\":true,\"echo\":\"" + std::string(code, code_len) + "\",\"timeout_ms\":" +
                             std::to_string(timeout_ms) + "}";
    *out_len = json.size() + 1u;
    if (out_json == nullptr || out_cap < json.size() + 1u)
        return VISE_ERR_OUT_OF_MEMORY;
    std::memcpy(out_json, json.c_str(), json.size() + 1u);
    return VISE_OK;
}

std::string g_menu_action; // the last action the bridge gave the menu, as kind:key

vise_status_t VISE_CALL fake_menu_action(const char* kind, const char* key)
{
    g_menu_action = std::string(kind) + ":" + (key ? key : "(none)");
    if (g_menu_action == "full:(none)")
        return VISE_ERR_OUT_OF_MEMORY;
    return std::string(kind) == "dance" ? VISE_ERR_INVALID_ARG : VISE_OK;
}

// The host as one that ends before `last` (an ABI 1.6 member), or with every table when last is "".
void reset_host(std::size_t size)
{
    g_fake_host = pengvin_host_api_t{};
    g_fake_host.abi_version = 1u;
    g_fake_host.size = static_cast<uint32_t>(size);
    g_fake_host.net.listen_host_loopback = &fake_listen;
    g_fake_host.gpu_ext.card_grab_set_notify = &fake_grab_set_notify;
    g_fake_host.gpu_ext.card_grab_request_cropped = &fake_grab_request;
    g_fake_host.gpu_ext.card_grab_take_cropped = &fake_grab_take;
    g_listen_result = 0;
    g_listen_backlog = 0u;
    g_listen_calls = 0u;
    g_listen_busy = 0u;
    g_listen_ports.clear();
    {
        std::lock_guard<std::mutex> lock(g_logged_mutex);
        g_logged.clear();
    }
    g_grab_requested = 0u;
    g_grab_notify = nullptr;
    g_grab_has_frame = false;
    // The mod settings as a fresh install has them: the MCP bridge off, eval off, Auto screenshots.
    vise::port::dev_bridge_configure(false, 0u, false, 0u);
}

vise::core::LogHistory g_history;

vise::port::DevBridgeSources sources(std::string data_dir = {})
{
    vise::port::DevBridgeSources s{};
    s.log_history = &g_history;
    s.vise_version = "0.9.7";
    s.data_dir = std::move(data_dir);
    s.tick_count = [] { return uint64_t{7u}; };
    s.core_active = [] { return true; };
    s.plugin_count = [] { return 3u; };
    s.log = [](vise_log_level_t, std::string_view text) {
        std::lock_guard<std::mutex> lock(g_logged_mutex);
        g_logged.emplace_back(text);
    };
    return s;
}

std::vector<std::string> logged()
{
    std::lock_guard<std::mutex> lock(g_logged_mutex);
    return g_logged;
}

bool logged_line(std::string_view line)
{
    for (const auto& l : logged()) {
        if (l == line)
            return true;
    }
    return false;
}

// Setting changes apply on the bridge's supervisor thread.
bool wait_for(const std::function<bool()>& done)
{
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(5);
    while (std::chrono::steady_clock::now() < deadline) {
        if (done())
            return true;
        std::this_thread::sleep_for(std::chrono::milliseconds(5));
    }
    return done();
}

std::string read_file(const std::string& path)
{
    std::ifstream in(path, std::ios::binary);
    std::ostringstream text;
    text << in.rdbuf();
    return text.str();
}

vise::core::CoreConfig config(std::string token = {})
{
    vise::core::CoreConfig c{};
    c.dev_bridge_enabled = true;
    c.dev_bridge_port = 0u;
    c.dev_bridge_token = std::move(token);
    c.enable_overlay = true;
    return c;
}

// The port from the last "DevBridge HTTP server listening on http://127.0.0.1:<port> (...)", or 0.
uint16_t logged_port()
{
    constexpr std::string_view kPrefix = "DevBridge HTTP server listening on http://127.0.0.1:";
    const auto lines = logged();
    for (auto it = lines.rbegin(); it != lines.rend(); ++it) {
        const auto& line = *it;
        if (line.rfind(kPrefix, 0) == 0)
            return static_cast<uint16_t>(std::atoi(line.c_str() + kPrefix.size()));
    }
    return 0u;
}

struct Reply {
    int status = 0;
    std::string body;
};

Reply http(uint16_t port, std::string_view method, std::string_view target, std::string_view body = {},
           std::string_view auth = {}, std::string_view host_header = {})
{
    Reply r{};
    const int fd = socket(AF_INET, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0)
        return r;
    sockaddr_in addr{};
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    addr.sin_port = htons(port);
    if (port == 0u || connect(fd, reinterpret_cast<const sockaddr*>(&addr), sizeof(addr)) != 0) {
        close(fd);
        return r;
    }
    // The bridge takes only a loopback Host with its own port.
    const std::string host =
        host_header.empty() ? "127.0.0.1:" + std::to_string(port) : std::string(host_header);
    std::string req = std::string(method) + " " + std::string(target) + " HTTP/1.1\r\nHost: " + host + "\r\n";
    if (!auth.empty())
        req += "Authorization: " + std::string(auth) + "\r\n";
    if (!body.empty())
        req += "Content-Type: application/json\r\nContent-Length: " + std::to_string(body.size()) + "\r\n";
    req += "Connection: close\r\n\r\n";
    req += body;
    std::size_t sent = 0u;
    while (sent < req.size()) {
        const ssize_t n = send(fd, req.data() + sent, req.size() - sent, MSG_NOSIGNAL);
        if (n <= 0)
            break;
        sent += static_cast<std::size_t>(n);
    }
    std::string raw;
    char buf[4096];
    for (;;) {
        const ssize_t got = recv(fd, buf, sizeof(buf), 0);
        if (got <= 0)
            break;
        raw.append(buf, static_cast<std::size_t>(got));
    }
    close(fd);
    const std::size_t end = raw.find("\r\n\r\n");
    if (raw.rfind("HTTP/1.1 ", 0) != 0 || end == std::string::npos)
        return r;
    r.status = std::atoi(raw.c_str() + 9);
    r.body = raw.substr(end + 4u);
    return r;
}

#define EXPECT(cond)                                                                            \
    do {                                                                                        \
        if (!(cond)) {                                                                          \
            g_failure = std::string(__func__) + ":" + std::to_string(__LINE__) + ": " + #cond; \
            vise::port::dev_bridge_stop();                                                      \
            return false;                                                                       \
        }                                                                                       \
    } while (false)

bool contains(const std::string& s, std::string_view part)
{
    return s.find(part) != std::string::npos;
}

bool health_and_auth()
{
    reset_host(sizeof(pengvin_host_api_t));
    vise::port::dev_bridge_start(config("s3cret"), sources());
    const uint16_t port = logged_port();
    EXPECT(port != 0u);
    EXPECT(g_listen_backlog == 16u);
    EXPECT(contains(logged().front(), "(bearer auth enabled)"));
    EXPECT(http(port, "GET", "/v1/health").status == 401);
    EXPECT(http(port, "GET", "/v1/health", {}, "Bearer wrong").status == 401);
    // A page in a browser: the Host is not the bridge's.
    EXPECT(http(port, "GET", "/v1/health", {}, "Bearer s3cret", "127.0.0.1").status == 403);
    EXPECT(http(port, "GET", "/v1/health", {}, "Bearer s3cret", "evil.example:" + std::to_string(port)).status ==
           403);
    const Reply before = http(port, "GET", "/v1/health", {}, "Bearer s3cret");
    EXPECT(before.status == 200);
    EXPECT(contains(before.body, "\"vise_version\":\"0.9.7\""));
    EXPECT(contains(before.body, "\"build\":\"unmatched\""));
    EXPECT(contains(before.body, "\"tick_count\":7"));
    EXPECT(contains(before.body, "\"game_thread_ready\":true"));
    EXPECT(contains(before.body, "\"overlay_installed\":false"));
    EXPECT(contains(before.body, "\"luau_eval_ready\":false"));
    EXPECT(contains(before.body, "\"plugin_count\":3"));
    // vise.ini's port, as upstream: no preset, no fallback.
    EXPECT(contains(before.body, "\"port\":" + std::to_string(port)));
    EXPECT(contains(before.body, "\"selected_port\":0,"));
    EXPECT(contains(before.body, "\"port_fallback\":false"));
    EXPECT(contains(before.body, "\"eval_allowed\":false"));
    EXPECT(contains(before.body, "\"screenshot_backend\":\"auto\""));

    vise::port::dev_bridge_note_overlay_frame();
    bool faulted = false;
    vise::port::DevBridgeLuauStatus status{};
    vise::port::DevBridgeSession session{};
    session.build = "1.0.2.1";
    session.luau_eval = &fake_eval;
    session.luau_faulted = [&faulted] { return faulted; };
    session.luau_status = [&status](vise::port::DevBridgeLuauStatus& out) {
        out = status;
        return true;
    };
    vise::port::dev_bridge_set_session(std::move(session));
    const Reply after = http(port, "GET", "/v1/health", {}, "Bearer s3cret");
    EXPECT(after.status == 200);
    EXPECT(contains(after.body, "\"build\":\"1.0.2.1\""));
    EXPECT(contains(after.body, "\"overlay_installed\":true"));
    EXPECT(contains(after.body, "\"luau_eval_ready\":true"));

    // vise-luau's watchdog: a stuck script tick, then a quarantined runtime, take eval away.
    status.script_tick_stalled = true;
    status.script_tick_age_ms = 6000u;
    status.eval_queued = 2u;
    const Reply stalled = http(port, "GET", "/v1/health", {}, "Bearer s3cret");
    EXPECT(contains(stalled.body, "\"luau_eval_ready\":false"));
    EXPECT(contains(stalled.body, "\"luau_script_tick_stalled\":true"));
    EXPECT(contains(stalled.body, "\"luau_script_tick_age_ms\":6000"));
    EXPECT(contains(stalled.body, "\"luau_eval_queued\":2"));
    status = vise::port::DevBridgeLuauStatus{};
    faulted = true;
    const Reply quarantined = http(port, "GET", "/v1/health", {}, "Bearer s3cret");
    EXPECT(contains(quarantined.body, "\"luau_plugin_faulted\":true"));
    EXPECT(contains(quarantined.body, "\"luau_eval_ready\":false"));

    vise::port::dev_bridge_stop();
    EXPECT(http(port, "GET", "/v1/health", {}, "Bearer s3cret").status == 0);
    return true;
}

bool eval_and_plugins_follow_the_session()
{
    reset_host(sizeof(pengvin_host_api_t));
    vise::port::dev_bridge_start(config(), sources());
    const uint16_t port = logged_port();
    EXPECT(port != 0u);
    EXPECT(contains(logged().front(), "(no auth token)"));
    // Eval waits for the "Allow Luau eval" setting, vise.ini or not.
    EXPECT(http(port, "POST", "/v1/eval", "{\"code\":\"return 1+1\"}").status == 403);
    vise::port::dev_bridge_configure(false, 0u, true, 0u);
    EXPECT(wait_for([port] {
        return contains(http(port, "GET", "/v1/health").body, "\"eval_allowed\":true");
    }));
    EXPECT(http(port, "POST", "/v1/eval", "{\"code\":\"return 1+1\"}").status == 503);
    EXPECT(http(port, "GET", "/v1/menu").status == 503);
    const Reply no_plugins = http(port, "GET", "/v1/plugins");
    EXPECT(no_plugins.status == 200);
    EXPECT(contains(no_plugins.body, "\"plugins\":[]"));

    vise::port::DevBridgeSession session{};
    session.luau_eval = &fake_eval;
    session.plugins = [] {
        return std::vector<vise::core::DevBridgePluginInfo>{{"vise-luau.asi", "", true, false},
                                                            {"child", "", false, true}};
    };
    vise::port::dev_bridge_set_session(std::move(session));
    const Reply eval = http(port, "POST", "/v1/eval", "{\"code\":\"return 1+1\",\"timeout_ms\":500}");
    EXPECT(eval.status == 200);
    EXPECT(contains(eval.body, "\"echo\":\"return 1+1\""));
    EXPECT(contains(eval.body, "\"timeout_ms\":500"));
    const Reply plugins = http(port, "GET", "/v1/plugins");
    EXPECT(contains(plugins.body,
                    "{\"name\":\"vise-luau.asi\",\"version\":\"\",\"loaded\":true,\"faulted\":false}"));
    EXPECT(contains(plugins.body, "{\"name\":\"child\",\"version\":\"\",\"loaded\":false,\"faulted\":true}"));
    vise::port::dev_bridge_stop();
    return true;
}

bool menu_actions_reach_the_menu()
{
    reset_host(sizeof(pengvin_host_api_t));
    vise::port::dev_bridge_start(config(), sources());
    const uint16_t port = logged_port();
    EXPECT(port != 0u);
    // No menu yet.
    EXPECT(http(port, "POST", "/v1/menu/action", "{\"action\":\"open\"}").status == 503);

    vise::port::DevBridgeSession session{};
    session.menu_action = &fake_menu_action;
    vise::port::dev_bridge_set_session(std::move(session));
    const Reply open = http(port, "POST", "/v1/menu/action", "{\"action\":\"open\"}");
    EXPECT(open.status == 200);
    EXPECT(contains(open.body, "\"queued\":true"));
    EXPECT(g_menu_action == "open:(none)");
    EXPECT(http(port, "POST", "/v1/menu/action", "{\"action\":\"run\",\"key\":\"god_mode\"}").status == 200);
    EXPECT(g_menu_action == "run:god_mode");
    EXPECT(http(port, "POST", "/v1/menu/action", "{\"action\":\"dance\"}").status == 400);
    EXPECT(http(port, "POST", "/v1/menu/action", "{\"action\":\"full\"}").status == 429);
    EXPECT(http(port, "POST", "/v1/menu/action", "{\"key\":\"x\"}").status == 400);
    EXPECT(http(port, "GET", "/v1/menu/action").status == 405);
    vise::port::dev_bridge_stop();
    return true;
}

bool logs_keep_their_time()
{
    reset_host(sizeof(pengvin_host_api_t));
    vise::port::dev_bridge_start(config(), sources());
    const uint16_t port = logged_port();
    EXPECT(port != 0u);
    const uint64_t previous = g_history.last_sequence();
    const uint64_t seq = g_history.append(VISE_LOG_WARN, "a line for the bridge");
    vise::port::dev_bridge_note_log(previous, seq);
    const Reply logs = http(port, "GET", "/v1/logs?since=" + std::to_string(previous) + "&level=warn");
    EXPECT(logs.status == 200);
    EXPECT(contains(logs.body, "\"message\":\"a line for the bridge\""));
    EXPECT(!contains(logs.body, "\"timestamp_ms\":0,"));
    vise::port::dev_bridge_stop();
    return true;
}

bool screenshot_comes_from_the_card_grab()
{
    reset_host(sizeof(pengvin_host_api_t));
    vise::port::dev_bridge_start(config(), sources());
    const uint16_t port = logged_port();
    EXPECT(port != 0u);
    EXPECT(g_grab_notify != nullptr);
    // No overlay frame yet: as upstream before its overlay is installed.
    EXPECT(http(port, "GET", "/v1/screenshot").status == 503);
    EXPECT(g_grab_requested == 0u);
    vise::port::dev_bridge_note_overlay_frame();
    const Reply json = http(port, "GET", "/v1/screenshot?format=json&max_width=0");
    EXPECT(json.status == 200);
    EXPECT(g_grab_requested != 0u);
    EXPECT(contains(json.body, "\"width\":2,\"height\":2,\"format\":\"png\",\"backend\":\"pengvin_card_grab\","
                               "\"scope\":\"game\",\"crop\":\"full\",\"overlays_included\":false,"
                               "\"base64\":\"iVBORw0KGgo"));
    const Reply png = http(port, "GET", "/v1/screenshot");
    EXPECT(png.status == 200);
    EXPECT(png.body.rfind("\x89PNG\r\n\x1a\n", 0) == 0);

    // With the overlays: a display capture, which the MCP tooling takes outside the title.
    g_grab_requested = 0u;
    const Reply composited = http(port, "GET", "/v1/screenshot?scope=composited&format=json");
    EXPECT(composited.status == 503);
    EXPECT(contains(composited.body, "x11_capture.py / wayland_capture.py"));
    EXPECT(g_grab_requested == 0u);
    // "PengVIn card-grab" has no composited frame; "X11" and "Wayland" have no game frame; "Off" none.
    vise::port::dev_bridge_configure(false, 0u, false, 1u);
    EXPECT(wait_for([port] {
        return contains(http(port, "GET", "/v1/health").body, "\"screenshot_backend\":\"pengvin\"");
    }));
    EXPECT(contains(http(port, "GET", "/v1/screenshot?scope=composited").body, "pengvin_card_grab omits"));
    EXPECT(http(port, "GET", "/v1/screenshot?scope=game").status == 200);
    vise::port::dev_bridge_configure(false, 0u, false, 2u);
    EXPECT(contains(http(port, "GET", "/v1/screenshot?scope=game").body, "request composited scope"));
    vise::port::dev_bridge_configure(false, 0u, false, 4u);
    EXPECT(contains(http(port, "GET", "/v1/screenshot").body, "mcp_screenshot_backend = Off"));
    vise::port::dev_bridge_stop();
    EXPECT(g_grab_notify == nullptr);
    return true;
}

// The "Enable MCP bridge" setting: a preset port with fallbacks, a session token, and devbridge.json.
bool setting_starts_the_bridge_for_the_mcp_tooling()
{
    reset_host(sizeof(pengvin_host_api_t));
    char dir_template[] = "/tmp/vise-dev-bridge-test-XXXXXX";
    const char* dir = mkdtemp(dir_template);
    EXPECT(dir != nullptr);
    const std::string file = std::string(dir) + "/devbridge.json";
    vise::core::CoreConfig c = config();
    c.dev_bridge_enabled = false;
    // The first two ports are busy: the bridge falls back along the presets ("MCP port" 19661 selected).
    g_listen_busy = 2u;
    vise::port::dev_bridge_configure(true, 1u, false, 0u);
    vise::port::dev_bridge_start(c, sources(dir));
    const uint16_t port = logged_port();
    EXPECT(port != 0u);
    EXPECT(g_listen_ports.size() >= 3u);
    EXPECT(g_listen_ports[0] == 19661u);
    EXPECT(g_listen_ports[1] == 19660u);
    EXPECT(g_listen_ports[2] == 19662u);
    EXPECT(port == g_listen_ports.back());
    EXPECT(contains(logged().back(), "(fallback from 19661)"));
    EXPECT(contains(logged().back(), "(bearer auth enabled)"));

    const std::string json = read_file(file);
    EXPECT(contains(json, "\"port\":" + std::to_string(port) + ","));
    EXPECT(contains(json, "\"selected_port\":19661"));
    EXPECT(contains(json, "\"fallback\":true"));
    EXPECT(contains(json, "\"listener\":\"host_loopback\""));
    EXPECT(contains(json, "\"pid\":" + std::to_string(getpid()) + ","));
    const std::size_t tok = json.find("\"token\":\"");
    EXPECT(tok != std::string::npos);
    const std::string token = json.substr(tok + 9u, 64u);
    EXPECT(token.find_first_not_of("0123456789abcdef") == std::string::npos);
    EXPECT(json.compare(tok + 9u + 64u, 2u, "\"}") == 0);
    struct stat st{};
    EXPECT(stat(file.c_str(), &st) == 0);
    EXPECT((st.st_mode & 0777) == 0600);

    const std::string bearer = "Bearer " + token;
    EXPECT(http(port, "GET", "/v1/health").status == 401);
    const Reply health = http(port, "GET", "/v1/health", {}, bearer);
    EXPECT(health.status == 200);
    EXPECT(contains(health.body, "\"selected_port\":19661"));
    EXPECT(contains(health.body, "\"port_fallback\":true"));
    EXPECT(contains(health.body,
                    "\"screenshot_backends\":[\"pengvin_card_grab\",\"x11_host_helper\",\"wayland_portal_helper\"]"));
    EXPECT(http(port, "POST", "/v1/eval", "{\"code\":\"return 1\"}", bearer).status == 403);

    // Another port: restarted there, with a new token. Off: stopped, and the file goes.
    vise::port::dev_bridge_configure(true, 5u, false, 0u);
    EXPECT(wait_for([] {
        const std::string last = logged().back();
        return contains(last, "http://127.0.0.1:20000 ") || contains(last, "(fallback from 20000)");
    }));
    const std::string json2 = read_file(file);
    EXPECT(contains(json2, "\"selected_port\":20000"));
    EXPECT(!contains(json2, token));
    vise::port::dev_bridge_configure(false, 5u, false, 0u);
    EXPECT(wait_for([] { return logged_line("DevBridge HTTP server stopped"); }));
    EXPECT(access(file.c_str(), F_OK) != 0);
    vise::port::dev_bridge_stop();
    (void)rmdir(dir);
    return true;
}

// A host that gives no listener is not asked again for every candidate port.
bool setting_stops_at_a_refused_listener()
{
    reset_host(sizeof(pengvin_host_api_t));
    g_listen_result = -EACCES;
    vise::core::CoreConfig c = config();
    c.dev_bridge_enabled = false;
    vise::port::dev_bridge_configure(true, 0u, false, 0u);
    vise::port::dev_bridge_start(c, sources());
    EXPECT(g_listen_calls == 1u);
    EXPECT(logged_line(
        "DevBridge failed to start: host refused the host-loopback listener (mod.toml has no network = true)"));
    EXPECT(g_grab_notify == nullptr);
    vise::port::dev_bridge_stop();
    return true;
}

bool hosts_without_a_listener_refuse()
{
    // A host from before ABI 1.6, a host whose table says ENOSYS, and one that refuses the mod.
    struct Case {
        std::size_t size;
        int32_t listen_result;
        const char* line;
    };
    const Case cases[] = {
        {offsetof(pengvin_host_api_t, net), 0, "DevBridge failed to start: host has no host-loopback listener"},
        {sizeof(pengvin_host_api_t), -ENOSYS, "DevBridge failed to start: host has no host-loopback listener"},
        {sizeof(pengvin_host_api_t), -EACCES,
         "DevBridge failed to start: host refused the host-loopback listener (mod.toml has no network = true)"},
        {sizeof(pengvin_host_api_t), -EADDRINUSE, "DevBridge failed to start: failed to bind 127.0.0.1:0"},
    };
    for (const auto& c : cases) {
        reset_host(c.size);
        g_listen_result = c.listen_result;
        vise::port::dev_bridge_start(config(), sources());
        EXPECT(logged().size() == 1u);
        EXPECT(logged().front() == c.line);
        EXPECT(g_grab_notify == nullptr);
        vise::port::dev_bridge_stop();
    }
    return true;
}

bool off_unless_enabled()
{
    reset_host(sizeof(pengvin_host_api_t));
    vise::core::CoreConfig c = config();
    c.dev_bridge_enabled = false;
    vise::port::dev_bridge_start(c, sources());
    EXPECT(logged().empty());
    EXPECT(g_listen_backlog == 0u);
    vise::port::dev_bridge_stop();
    return true;
}

} // namespace

extern "C" const pengvin_host_api_t* pengvin_vise_host() noexcept
{
    return &g_fake_host;
}

// nullptr when the named case passes, else what failed.
extern "C" const char* vise_dev_bridge_test(const char* name)
{
    static std::mutex serial;
    std::lock_guard<std::mutex> lock(serial);
    struct Entry {
        const char* name;
        bool (*run)();
    };
    static const Entry kCases[] = {
        {"health_and_auth", &health_and_auth},
        {"eval_and_plugins_follow_the_session", &eval_and_plugins_follow_the_session},
        {"menu_actions_reach_the_menu", &menu_actions_reach_the_menu},
        {"logs_keep_their_time", &logs_keep_their_time},
        {"screenshot_comes_from_the_card_grab", &screenshot_comes_from_the_card_grab},
        {"hosts_without_a_listener_refuse", &hosts_without_a_listener_refuse},
        {"off_unless_enabled", &off_unless_enabled},
        {"setting_starts_the_bridge_for_the_mcp_tooling", &setting_starts_the_bridge_for_the_mcp_tooling},
        {"setting_stops_at_a_refused_listener", &setting_stops_at_a_refused_listener},
    };
    // The caller reads the text after the lock is gone, while another case may run: its own copy.
    static thread_local std::string result;
    g_failure.clear();
    for (const auto& c : kCases) {
        if (std::strcmp(c.name, name) == 0) {
            if (c.run())
                return nullptr;
            result = g_failure;
            return result.c_str();
        }
    }
    result = std::string("no case ") + name;
    return result.c_str();
}
