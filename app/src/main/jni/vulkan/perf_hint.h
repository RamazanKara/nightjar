#pragma once
// Adapted from MoreOrLessSoftware/moonlight-android (SOURCE), modified 2026-12-30 for RamazanKara/Rubylight.
#include <atomic>
#include <condition_variable>
#include <cstdint>
#include <mutex>
#include <thread>
#include <vector>

// android/performance_hint.h declares the entry points only on API 33 and up.
struct APerformanceHintManager;
struct APerformanceHintSession;

namespace vkr {

struct HintApi {
    APerformanceHintManager* (*getManager)();
    APerformanceHintSession* (*createSession)(APerformanceHintManager*, const int32_t*, size_t, int64_t);
    int (*reportActualWorkDuration)(APerformanceHintSession*, int64_t);
    void (*closeSession)(APerformanceHintSession*);
};

// The reader or render thread can draw a picture. Only the owner calls Android, always
// outside the mailbox lock. A busy service gets the latest measurement when it catches up.
class PerfHint {
public:
    ~PerfHint();
    void addThread();
    void configure(HintApi api, int64_t targetNs);
    bool active() const { return active_.load(std::memory_order_relaxed); }
    static int64_t cpuTimeNs();
    void reportWork(int64_t workNs);

private:
    void run(HintApi api);

    std::atomic<bool> active_{false};
    std::thread owner_;
    std::mutex mutex_;
    std::condition_variable ready_;
    std::vector<int32_t> threads_;
    int64_t targetNs_ = 0;
    int64_t pendingNs_ = 0;
    bool changed_ = false;
    bool stop_ = false;
};

}  // namespace vkr
