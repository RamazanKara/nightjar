// Simulate a blocked Android hint service without an Android device.
#include "../../main/jni/vulkan/perf_hint.cpp"
#include <cassert>
#include <chrono>

using namespace std::chrono_literals;
struct APerformanceHintSession {} session;
struct APerformanceHintManager {} manager;

int main() {
    static std::mutex guard;
    static std::condition_variable changed;
    static std::vector<int64_t> targets, calls;
    static int closed = 0;
    static bool blocked = true;
    static auto render = std::this_thread::get_id();
    const vkr::HintApi api{
        [] { return &manager; },
        [](APerformanceHintManager*, const int32_t*, size_t count, int64_t target) {
            assert(std::this_thread::get_id() != render && count == 1);
            std::lock_guard lock(guard);
            targets.push_back(target);
            changed.notify_all();
            return &session;
        },
        [](APerformanceHintSession*, int64_t ns) {
            assert(std::this_thread::get_id() != render);
            std::unique_lock lock(guard);
            calls.push_back(ns);
            changed.notify_all();
            if (!changed.wait_for(lock, 2s, [] { return !blocked; })) std::abort();
            return 0;
        },
        [](APerformanceHintSession*) {
            assert(std::this_thread::get_id() != render);
            std::lock_guard lock(guard);
            ++closed;
            changed.notify_all();
        }
    };
    auto wait = [](auto predicate) {
        std::unique_lock lock(guard);
        assert(changed.wait_for(lock, 2s, predicate));
    };
    {
        vkr::PerfHint hints;
        hints.addThread();
        hints.configure(api, 0);
        assert(!hints.active() && targets.empty());
        hints.configure(api, 2'000'000);
        wait([] { return targets.size() == 1; });
        const auto deadline = std::chrono::steady_clock::now() + 2s;
        while (!hints.active()) {
            assert(std::chrono::steady_clock::now() < deadline);
            std::this_thread::yield();
        }
        int64_t start = hints.cpuTimeNs();
        std::this_thread::sleep_for(30ms);
        assert(start > 0 && hints.cpuTimeNs() - start < 15'000'000);
        hints.reportWork(1);
        wait([] { return calls.size() == 1; });
        hints.reportWork(2);
        hints.reportWork(3);
        {
            std::lock_guard lock(guard);
            blocked = false;
            changed.notify_all();
        }
        wait([] { return calls.size() == 2; });
        hints.configure(api, 16'683'350);
        wait([] { return targets.size() == 2; });
        hints.configure(api, 0);
        wait([] { return closed == 2; });
        assert(!hints.active());
        hints.configure(api, 2'000'000);
        wait([] { return targets.size() == 3; });
    }
    assert(closed == 3);
    assert((targets == std::vector<int64_t>{2'000'000, 16'683'350, 2'000'000}));
    assert((calls == std::vector<int64_t>{1, 3}));
}
