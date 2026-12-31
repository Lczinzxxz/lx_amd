#pragma once

#include <vise/compat/vicehook_bridge.h>

#include <chrono>
#include <string>
#include <string_view>

namespace vise::compat {

class ViceHookFlow {
public:
    int run(const vise_host_api_v1& host, const vise_vh_compat_services_v1& services,
            std::string_view line, std::string& output);
    void tick(const vise_host_api_v1& host, const vise_vh_compat_services_v1& services);
    void stop(const vise_host_api_v1& host) noexcept;

private:
    enum class Progress { waiting, started, failed };
    Progress advance(const vise_host_api_v1& host, const vise_vh_compat_services_v1& services);

    uint32_t script_ = 0;
    uint32_t stage_ = 0;
    bool requested_ = false;
    std::chrono::steady_clock::time_point deadline_{};
    std::chrono::steady_clock::time_point next_launch_{};
    std::string last_result_;
};

} // namespace vise::compat
