#pragma once
#include "provider_session.hpp"
#include <array>
#include <atomic>
#include <cstdint>
#include <string>
#include <string_view>

namespace vise_vfs {
enum class ProbeResult { pending, running, unavailable, selection, attributes, open,
                         read, content, close, passed };

// Caller owns this context until native dispatch has returned and the node
// is detached. A completed probe does not authorize plugin unload.
// Backend must retain the selected device through close and report EOF as 0.
template<class Backend>
struct Phase2Probe {
    ProviderSession& session;
    Backend& backend;
    std::string expected;
    std::atomic<ProbeResult> result{ProbeResult::pending};
    static constexpr auto path = "visetest:/probe.bin";

    static void dispatch(void* context, std::uint32_t phase) noexcept {
        if (!context || phase != 2) return;
        auto& self = *static_cast<Phase2Probe*>(context);
        auto before = ProbeResult::pending;
        if (!self.result.compare_exchange_strong(before, ProbeResult::running)) return;
        self.result.store(self.run());
    }

    static constexpr auto control_path = "settings:/visetest/probe.bin";
    static constexpr auto xml_path = "common:/changesets/ccs_core_vehicle_nonrpf.meta";
    ProbeResult xml_control() noexcept { return run(xml_path); }
    ProbeResult published_control() noexcept { return run(); }
    ProbeResult settings_control() noexcept { return run(control_path); }
private:
    ProbeResult run(const char* filename = path) noexcept {
        auto lease = session.acquire();
        if (!lease || expected.empty()) return ProbeResult::unavailable;
        auto device = backend.select(filename);
        if (!device || device != backend.provider()) return ProbeResult::selection;
        if (!backend.regular(device, filename)) return ProbeResult::attributes;
        auto file = backend.open(device, filename);
        if (!file) return ProbeResult::open;
        std::array<char, 128> buffer{};
        std::string_view rest = expected;
        auto status = ProbeResult::passed;
        for (;;) {
            auto n = backend.read(device, *file, buffer.data(), buffer.size());
            if (n < 0 || static_cast<size_t>(n) > buffer.size()) {
                status = ProbeResult::read;
                break;
            }
            if (!n) {
                if (!rest.empty()) status = ProbeResult::content;
                break;
            }
            auto count = static_cast<size_t>(n);
            if (count > rest.size() || rest.substr(0, count) != std::string_view(buffer.data(), count)) {
                status = ProbeResult::content;
                break;
            }
            rest.remove_prefix(count);
        }
        return backend.close(device, *file) ? status : ProbeResult::close;
    }
};
}
