#include "dev_action_queue.hpp"

#include <cstdio>
#include <string>
#include <thread>
#include <vector>

namespace {

using namespace vise::menu;

#define CHECK(expr)                                                           \
    do {                                                                      \
        if (!(expr)) {                                                        \
            std::fprintf(stderr, "%s:%d: %s\n", __func__, __LINE__, #expr);   \
            return 1;                                                         \
        }                                                                     \
    } while (false)

int test_parsing_and_validation()
{
    CHECK(parse_dev_action_kind("open") == DevActionKind::Open);
    CHECK(parse_dev_action_kind("  TOGGLE\r\n") == DevActionKind::Toggle);
    CHECK(parse_dev_action_kind("Run") == DevActionKind::RunAction);
    CHECK(parse_dev_action_kind("back") == DevActionKind::Back);
    CHECK(parse_dev_action_kind("") == DevActionKind::None);
    CHECK(parse_dev_action_kind("unknown") == DevActionKind::None);
    CHECK(dev_action_kind_name(DevActionKind::RunAction) == "run");
    CHECK(dev_action_kind_name(DevActionKind::None) == "none");

    CHECK(is_valid_dev_action_key("self.heal_repair"));
    CHECK(!is_valid_dev_action_key(""));
    CHECK(!is_valid_dev_action_key("   "));
    CHECK(!is_valid_dev_action_key(std::string(DevAction::kMaxKeyLength + 1u, 'a')));
    CHECK(!is_valid_dev_action_key(std::string("bad\nkey", 7u)));
    CHECK(!is_valid_dev_action_key(std::string("bad\x7f" "key", 7u)));
    return 0;
}

int test_fifo_and_bounds()
{
    MenuDevActionQueue queue;
    CHECK(queue.pending() == 0u && queue.accepted() == 0u && queue.dropped() == 0u);

    CHECK(queue.enqueue(DevActionKind::None) == DevActionEnqueueResult::RejectedInvalid);
    CHECK(queue.enqueue(DevActionKind::RunAction, "") == DevActionEnqueueResult::RejectedInvalid);
    CHECK(queue.enqueue(DevActionKind::Open, "extra_key") ==
          DevActionEnqueueResult::RejectedInvalid);
    CHECK(queue.enqueue_named("bogus") == DevActionEnqueueResult::RejectedInvalid);
    CHECK(queue.pending() == 0u && queue.dropped() == 0u);

    for (std::size_t i = 0u; i < MenuDevActionQueue::kMaxPending; ++i) {
        const auto kind = (i == 0u) ? DevActionKind::Open : DevActionKind::Down;
        CHECK(queue.enqueue(kind) == DevActionEnqueueResult::Accepted);
    }
    CHECK(queue.pending() == MenuDevActionQueue::kMaxPending);
    CHECK(queue.enqueue(DevActionKind::Select) == DevActionEnqueueResult::DroppedFull);
    CHECK(queue.dropped() == 1u && queue.accepted() == MenuDevActionQueue::kMaxPending);

    DevAction first{};
    CHECK(queue.try_pop(first));
    CHECK(first.kind == DevActionKind::Open && first.seq == 1u);
    CHECK(queue.enqueue_named("run", "  player.clear_wanted ") ==
          DevActionEnqueueResult::Accepted);

    std::vector<DevAction> drained;
    const std::size_t count = queue.drain([&](const DevAction& action) {
        drained.push_back(action);
        (void)queue.pending();
    });
    CHECK(count == MenuDevActionQueue::kMaxPending);
    CHECK(drained.front().kind == DevActionKind::Down && drained.front().seq == 2u);
    CHECK(drained.back().kind == DevActionKind::RunAction);
    CHECK(drained.back().key_view() == "player.clear_wanted");
    CHECK(queue.pending() == 0u);

    DevAction empty{};
    CHECK(!queue.try_pop(empty));
    return 0;
}

int test_multithreaded_drain()
{
    MenuDevActionQueue queue;
    constexpr int kPerThread = 8;
    std::vector<std::thread> producers;
    for (int t = 0; t < 4; ++t) {
        producers.emplace_back([&queue, t]() {
            for (int i = 0; i < kPerThread; ++i) {
                const std::string key = "row." + std::to_string(t) + "." + std::to_string(i);
                (void)queue.enqueue(DevActionKind::RunAction, key);
            }
        });
    }
    for (auto& th : producers)
        th.join();

    std::size_t seen = 0u;
    const std::size_t drained = queue.drain([&](const DevAction& action) {
        if (action.kind == DevActionKind::RunAction && !action.key_view().empty())
            ++seen;
    });
    CHECK(seen == drained);
    CHECK(drained + queue.dropped() == 32u);
    CHECK(queue.accepted() == 32u && queue.pending() == 0u);
    return 0;
}

} // namespace

int main()
{
    if (test_parsing_and_validation() != 0)
        return 1;
    if (test_fifo_and_bounds() != 0)
        return 1;
    if (test_multithreaded_drain() != 0)
        return 1;
    return 0;
}
