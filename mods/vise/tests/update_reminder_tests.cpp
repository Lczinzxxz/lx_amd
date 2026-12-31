// port/update_reminder_platform.cpp (core_dll.cpp 0.9.7's update reminder) against a fake PengVIn http
// table and a recording draw API. Run by tests/update_reminder.rs.
#include "update_reminder_platform.hpp"

#include <cerrno>
#include <cmath>
#include <cstring>
#include <mutex>
#include <string>
#include <utility>
#include <vector>

namespace {

namespace ur = vise::port::update_reminder;

#define CHECK(cond)                                                    \
    do {                                                               \
        if (!(cond))                                                   \
            return std::string(__FILE__ ":") + std::to_string(__LINE__) + ": " #cond; \
    } while (0)

struct FakeHttp {
    int gets = 0;
    int cancels = 0;
    int64_t cancelled = 0;
    int64_t result = 7;
    pengvin_http_get_t last{};
    std::string url;
    std::string headers;
};

FakeHttp g_http;
std::vector<std::pair<vise_log_level_t, std::string>> g_logs;

int64_t fake_get(uintptr_t ctx, const pengvin_http_get_t* request)
{
    auto& f = *reinterpret_cast<FakeHttp*>(ctx);
    ++f.gets;
    f.last = *request;
    // The host copies the strings before get returns; so does the fake.
    f.url.assign(reinterpret_cast<const char*>(request->url.data), request->url.len);
    f.headers.assign(reinterpret_cast<const char*>(request->headers.data), request->headers.len);
    f.last.url = {};
    f.last.headers = {};
    return f.result;
}

void fake_cancel(uintptr_t ctx, int64_t handle)
{
    auto& f = *reinterpret_cast<FakeHttp*>(ctx);
    ++f.cancels;
    f.cancelled = handle;
}

pengvin_http_api_t g_api{reinterpret_cast<uintptr_t>(&g_http), fake_get, fake_cancel};

void record_log(vise_log_level_t level, const std::string& text) noexcept
{
    try {
        g_logs.emplace_back(level, text);
    } catch (...) {
    }
}

bool logged(std::string_view text)
{
    for (const auto& [level, line] : g_logs)
        if (line == text)
            return true;
    return false;
}

void reset()
{
    ur::stop();
    vise::core::update_reminder_state().reset();
    g_http = FakeHttp{};
    g_logs.clear();
}

// PengVIn's done for the last GET.
void deliver(int32_t error, uint32_t status, std::string_view body)
{
    pengvin_http_answer_t answer{};
    answer.error = error;
    answer.status = status;
    answer.body = reinterpret_cast<const uint8_t*>(body.data());
    answer.len = body.size();
    g_http.last.done(g_http.last.user, g_http.result, &answer);
}

int32_t call_native(int arg_count, int32_t enabled)
{
    vise::core::NativeCallContext ctx{};
    if (arg_count > 0)
        (void)ctx.push_i32(enabled);
    if (ur::set_native(nullptr, ctx) != VISE_OK)
        return -1;
    return ctx.return_i32(0);
}

const std::string kExpectedHeaders = std::string("User-Agent: VISE/") + std::string(vise::core::kEmbeddedReleaseVersion) +
                                     "\r\nAccept: application/vnd.github+json\r\n";

std::string request_matches_upstream()
{
    const ur::ReleaseRequest r = ur::build_release_request("0.9.7");
    CHECK(r.url == "https://api.github.com/repos/letilav0/VISE/releases/latest");
    CHECK(r.headers == "User-Agent: VISE/0.9.7\r\nAccept: application/vnd.github+json\r\n");
    CHECK(r.connect_timeout_ms == 8000u);
    CHECK(r.timeout_ms == 16000u);
    CHECK(r.timeout_ms <= PENGVIN_HTTP_MOST_TIMEOUT_MS);
    CHECK(r.body_cap == 64u * 1024u);
    return {};
}

std::string request_version_cut_at_64()
{
    const std::string version(80u, '1');
    const ur::ReleaseRequest r = ur::build_release_request(version);
    CHECK(r.headers == "User-Agent: VISE/" + std::string(64u, '1') + "\r\nAccept: application/vnd.github+json\r\n");
    return {};
}

std::string start_sends_one_get()
{
    reset();
    ur::start(&g_api, true, true, record_log);
    CHECK(g_http.gets == 1);
    CHECK(g_http.last.size == sizeof(pengvin_http_get_t));
    CHECK(g_http.last.reserved == 0u);
    CHECK(g_http.url == ur::kReleaseUrl);
    CHECK(g_http.headers == kExpectedHeaders);
    CHECK(g_http.last.timeout_ms == 16000u);
    CHECK(g_http.last.connect_timeout_ms == 8000u);
    CHECK(g_http.last.body_cap == 64u * 1024u);
    CHECK(g_http.last.done != nullptr);
    // Turning the reminder on again does not ask a second time (started_).
    CHECK(call_native(1, 1) == 1);
    CHECK(g_http.gets == 1);
    CHECK(!vise::core::update_reminder_state().checked());
    ur::stop();
    return {};
}

std::string newer_release_shows_watermark()
{
    reset();
    ur::start(&g_api, true, true, record_log);
    CHECK(g_http.gets == 1);
    deliver(0, 200u, R"({"url":"x","tag_name":"v99.1.0","name":"VISE 99.1.0"})");
    auto& state = vise::core::update_reminder_state();
    CHECK(state.checked());
    CHECK(state.outdated());
    CHECK(state.watermark_visible());
    CHECK(state.watermark_update_line() == "Update to: 99.1.0");
    CHECK(logged("update reminder: newer release 99.1.0"));
    ur::stop();
    return {};
}

std::string same_release_stays_hidden()
{
    reset();
    ur::start(&g_api, true, true, record_log);
    const std::string body = "{\"tag_name\":\"v" + std::string(vise::core::kEmbeddedReleaseVersion) + "\"}";
    deliver(0, 200u, body);
    auto& state = vise::core::update_reminder_state();
    CHECK(state.checked());
    CHECK(!state.outdated());
    CHECK(!state.watermark_visible());
    CHECK(state.latest_version() == vise::core::kEmbeddedReleaseVersion);
    CHECK(g_logs.empty());
    ur::stop();
    return {};
}

// An earlier newer result, so a failure that records nothing would leave it showing.
std::string failure_case(int32_t error, uint32_t status, std::string_view body)
{
    vise::core::UpdateReminderState state;
    state.apply_fetched_release("0.9.7", "1.0.0");
    if (!state.watermark_visible())
        return "setup: watermark not visible";
    const ur::AnswerOutcome outcome = ur::handle_release_answer(state, "0.9.7", false, error, status, body);
    CHECK(outcome == ur::AnswerOutcome::failed);
    CHECK(state.checked());
    CHECK(!state.outdated());
    CHECK(state.latest_version().empty());
    CHECK(!state.watermark_visible());
    return {};
}

std::string failed_answers_record_a_failed_check()
{
    if (auto why = failure_case(-ETIMEDOUT, 0u, ""); !why.empty())
        return "timeout: " + why;
    if (auto why = failure_case(-EHOSTUNREACH, 0u, ""); !why.empty())
        return "unresolved: " + why;
    if (auto why = failure_case(0, 404u, R"({"tag_name":"v2.0.0"})"); !why.empty())
        return "404: " + why;
    if (auto why = failure_case(0, 200u, ""); !why.empty())
        return "empty body: " + why;
    if (auto why = failure_case(0, 200u, R"({"message":"rate limited"})"); !why.empty())
        return "no tag: " + why;
    return {};
}

std::string applied_answer_records_the_tag()
{
    vise::core::UpdateReminderState state;
    CHECK(ur::handle_release_answer(state, "0.9.7", false, 0, 200u, R"({"tag_name":"v0.10.0-rc.1+b7"})") ==
          ur::AnswerOutcome::applied);
    CHECK(state.checked());
    CHECK(state.outdated());
    CHECK(state.latest_version() == "0.10.0-rc.1");
    // An unparseable tag is a finished check that stays hidden.
    vise::core::UpdateReminderState odd;
    CHECK(ur::handle_release_answer(odd, "0.9.7", false, 0, 200u, R"({"tag_name":"nightly"})") ==
          ur::AnswerOutcome::applied);
    CHECK(odd.checked());
    CHECK(!odd.outdated());
    // PengVIn revision suffixes on the current version do not sort older than their upstream release.
    vise::core::UpdateReminderState same_rev;
    CHECK(ur::handle_release_answer(same_rev, "1.1.0-pengvin.1", false, 0, 200u, R"({"tag_name":"v1.1.0"})") ==
          ur::AnswerOutcome::applied);
    CHECK(same_rev.checked());
    CHECK(!same_rev.outdated());
    CHECK(!same_rev.watermark_visible());
    vise::core::UpdateReminderState newer_rev;
    CHECK(ur::handle_release_answer(newer_rev, "1.1.0-pengvin.1", false, 0, 200u, R"({"tag_name":"v1.1.1"})") ==
          ur::AnswerOutcome::applied);
    CHECK(newer_rev.checked());
    CHECK(newer_rev.outdated());
    CHECK(newer_rev.watermark_visible());
    CHECK(newer_rev.watermark_update_line() == "Update to: 1.1.1");
    return {};
}

std::string stopping_drops_the_answer()
{
    vise::core::UpdateReminderState state;
    CHECK(ur::handle_release_answer(state, "0.9.7", true, 0, 200u, R"({"tag_name":"v9.0.0"})") ==
          ur::AnswerOutcome::dropped);
    CHECK(!state.checked());
    CHECK(ur::handle_release_answer(state, "0.9.7", true, -ETIMEDOUT, 0u, "") == ur::AnswerOutcome::dropped);
    CHECK(!state.checked());
    return {};
}

std::string session_failure_records_a_failed_check()
{
    reset();
    auto& state = vise::core::update_reminder_state();
    ur::start(&g_api, true, true, record_log);
    deliver(-ECONNRESET, 0u, "");
    CHECK(state.checked());
    CHECK(!state.outdated());
    ur::stop();
    return {};
}

std::string refused_get_records_a_failed_check()
{
    reset();
    g_http.result = -EACCES;
    ur::start(&g_api, true, true, record_log);
    CHECK(g_http.gets == 1);
    CHECK(vise::core::update_reminder_state().checked());
    ur::stop();
    CHECK(g_http.cancels == 0);
    return {};
}

std::string no_http_table_records_a_failed_check()
{
    reset();
    ur::start(nullptr, true, true, record_log);
    CHECK(vise::core::update_reminder_state().checked());
    CHECK(!vise::core::update_reminder_state().watermark_visible());
    CHECK(!g_logs.empty() && g_logs.front().first == VISE_LOG_WARN);
    ur::stop();
    return {};
}

std::string disabled_waits_for_the_native()
{
    reset();
    ur::start(&g_api, false, true, record_log);
    CHECK(!vise::core::update_reminder_state().enabled());
    CHECK(g_http.gets == 0);
    CHECK(call_native(0, 0) == 0);
    CHECK(call_native(1, 0) == 0);
    CHECK(g_http.gets == 0);
    CHECK(call_native(1, 1) == 1);
    CHECK(vise::core::update_reminder_state().enabled());
    CHECK(g_http.gets == 1);
    CHECK(call_native(0, 0) == 1);
    ur::stop();
    return {};
}

std::string overlay_off_never_fetches()
{
    reset();
    ur::start(&g_api, true, false, record_log);
    CHECK(g_http.gets == 0);
    CHECK(call_native(1, 1) == 1);
    CHECK(g_http.gets == 0);
    CHECK(!vise::core::update_reminder_state().checked());
    ur::stop();
    return {};
}

std::string stop_cancels_the_get()
{
    reset();
    ur::start(&g_api, true, true, record_log);
    CHECK(g_http.gets == 1);
    ur::stop();
    CHECK(g_http.cancels == 1);
    CHECK(g_http.cancelled == 7);
    // No session: the native only flips the flag.
    CHECK(call_native(1, 1) == 1);
    CHECK(g_http.gets == 1);
    // An answered GET's handle is still handed back once; the host ignores it.
    reset();
    ur::start(&g_api, true, true, record_log);
    deliver(0, 200u, R"({"tag_name":"v99.0.0"})");
    ur::stop();
    CHECK(g_http.cancels == 1);
    return {};
}

std::string layout_matches_imgui()
{
    // Widths round up; the window is 110 x 34, bottom-right corner at (1896, 1056).
    ur::WatermarkLayout a = ur::layout_watermark(1920.0f, 1080.0f, 98.3f, 110.0f);
    CHECK(a.title_x == 1797.0f && a.title_y == 1022.0f);
    CHECK(a.line_x == 1786.0f && a.line_y == 1040.0f);
    // Narrow text: WindowMinSize 32 keeps the window wider than the lines; they align to its block.
    ur::WatermarkLayout b = ur::layout_watermark(1920.0f, 1080.0f, 10.0f, 20.0f);
    CHECK(b.line_x == 1864.0f && b.title_x == 1874.0f);
    CHECK(b.title_y == 1022.0f);
    // Position truncated.
    ur::WatermarkLayout c = ur::layout_watermark(1000.5f, 700.7f, 50.0f, 60.0f);
    CHECK(c.line_x == 916.0f && c.title_x == 926.0f);
    CHECK(c.title_y == 642.0f && c.line_y == 660.0f);
    return {};
}

struct DrawCall {
    float x, y, size, r, g, b, a;
    int32_t weight, align;
    std::string text;
};

struct FakeDraw {
    std::vector<DrawCall> calls;
    int measures = 0;
};

void VISE_CALL fake_draw_text_px(void* ctx, float x, float y, vise_str_view_t text, float size_px, int32_t weight,
                                 float r, float g, float b, float a, int32_t align)
{
    static_cast<FakeDraw*>(ctx)->calls.push_back(
        {x, y, size_px, r, g, b, a, weight, align, std::string(text.data, text.len)});
}

// 8 px a byte at 16 px.
void VISE_CALL fake_measure_text_px(void* ctx, vise_str_view_t text, float size_px, int32_t, float* w, float* h)
{
    ++static_cast<FakeDraw*>(ctx)->measures;
    if (w)
        *w = static_cast<float>(text.len) * size_px * 0.5f;
    if (h)
        *h = size_px;
}

vise_draw_api_v1 make_draw(FakeDraw& fake, float w, float h)
{
    vise_draw_api_v1 draw{};
    draw.size = sizeof(draw);
    draw.ctx = &fake;
    draw.viewport_width = w;
    draw.viewport_height = h;
    draw.draw_text_px = fake_draw_text_px;
    draw.measure_text_px = fake_measure_text_px;
    return draw;
}

std::string watermark_draws_two_grey_lines()
{
    vise::core::UpdateReminderState state;
    state.apply_fetched_release("0.9.7", "v99.1.0");
    FakeDraw fake;
    ur::draw_watermark(state, make_draw(fake, 1280.0f, 720.0f));
    CHECK(fake.calls.size() == 2u);
    const DrawCall& title = fake.calls[0];
    const DrawCall& line = fake.calls[1];
    CHECK(title.text == "Outdated VISE");
    CHECK(line.text == "Update to: 99.1.0");
    // 104 and 136 px wide: the window is 136 x 34 at (1120, 662), the title right-aligned to it.
    CHECK(title.x == 1152.0f && title.y == 662.0f);
    CHECK(line.x == 1120.0f && line.y == 680.0f);
    for (const DrawCall* c : {&title, &line}) {
        CHECK(c->size == 16.0f);
        CHECK(c->weight == VISE_TEXT_WEIGHT_REGULAR);
        CHECK(c->align == VISE_TEXT_ALIGN_LEFT);
        CHECK(std::fabs(c->r - 210.0f / 255.0f) < 1e-6f && c->r == c->g && c->g == c->b);
        CHECK(std::fabs(c->a - 110.0f / 255.0f) < 1e-6f);
    }
    return {};
}

std::string watermark_hidden_unless_outdated()
{
    FakeDraw fake;
    vise::core::UpdateReminderState unchecked;
    ur::draw_watermark(unchecked, make_draw(fake, 1280.0f, 720.0f));
    CHECK(fake.calls.empty());

    vise::core::UpdateReminderState current;
    current.apply_fetched_release("0.9.7", "0.9.7");
    ur::draw_watermark(current, make_draw(fake, 1280.0f, 720.0f));
    CHECK(fake.calls.empty());

    vise::core::UpdateReminderState off;
    off.apply_fetched_release("0.9.7", "1.0.0");
    off.set_enabled(false);
    ur::draw_watermark(off, make_draw(fake, 1280.0f, 720.0f));
    CHECK(fake.calls.empty());
    // Re-enabled, the recorded result shows again.
    off.set_enabled(true);
    ur::draw_watermark(off, make_draw(fake, 1280.0f, 720.0f));
    CHECK(fake.calls.size() == 2u);

    FakeDraw no_size;
    ur::draw_watermark(off, make_draw(no_size, 0.0f, 720.0f));
    CHECK(no_size.calls.empty());
    return {};
}

thread_local std::string g_failure;

} // namespace

extern "C" const char* vise_update_reminder_test(const char* name)
{
    using Case = std::string (*)();
    static const std::pair<const char*, Case> cases[] = {
        {"request_matches_upstream", &request_matches_upstream},
        {"request_version_cut_at_64", &request_version_cut_at_64},
        {"start_sends_one_get", &start_sends_one_get},
        {"newer_release_shows_watermark", &newer_release_shows_watermark},
        {"same_release_stays_hidden", &same_release_stays_hidden},
        {"failed_answers_record_a_failed_check", &failed_answers_record_a_failed_check},
        {"applied_answer_records_the_tag", &applied_answer_records_the_tag},
        {"stopping_drops_the_answer", &stopping_drops_the_answer},
        {"session_failure_records_a_failed_check", &session_failure_records_a_failed_check},
        {"refused_get_records_a_failed_check", &refused_get_records_a_failed_check},
        {"no_http_table_records_a_failed_check", &no_http_table_records_a_failed_check},
        {"disabled_waits_for_the_native", &disabled_waits_for_the_native},
        {"overlay_off_never_fetches", &overlay_off_never_fetches},
        {"stop_cancels_the_get", &stop_cancels_the_get},
        {"layout_matches_imgui", &layout_matches_imgui},
        {"watermark_draws_two_grey_lines", &watermark_draws_two_grey_lines},
        {"watermark_hidden_unless_outdated", &watermark_hidden_unless_outdated},
    };
    // The session and update_reminder_state() are process-wide; cargo runs tests on several threads.
    static std::mutex serial;
    std::lock_guard<std::mutex> lock(serial);
    for (const auto& [case_name, run] : cases) {
        if (std::strcmp(case_name, name) == 0) {
            g_failure = run();
            reset();
            return g_failure.empty() ? nullptr : g_failure.c_str();
        }
    }
    g_failure = std::string("no case ") + name;
    return g_failure.c_str();
}
