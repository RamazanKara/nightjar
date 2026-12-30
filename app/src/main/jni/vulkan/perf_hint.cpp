// Adapted from MoreOrLessSoftware/moonlight-android (SOURCE), modified 2026-12-30 for RamazanKara/Rubylight.
#include "perf_hint.h"

#include <algorithm>
#include <time.h>
#include <unistd.h>

namespace vkr {

PerfHint::~PerfHint() {
    if (!owner_.joinable()) return;
    {
        std::lock_guard lock(mutex_);
        stop_ = true;
        ready_.notify_one();
    }
    owner_.join();
}

void PerfHint::addThread() {
    std::lock_guard lock(mutex_);
    const int32_t tid = gettid();
    if (std::find(threads_.begin(), threads_.end(), tid) != threads_.end()) return;
    threads_.push_back(tid);
    changed_ = true;
    ready_.notify_one();
}

void PerfHint::configure(HintApi api, int64_t targetNs) {
    if (!api.getManager) return;
    std::lock_guard lock(mutex_);
    if (targetNs_ == targetNs) return;
    targetNs_ = targetNs;
    active_ = false;
    pendingNs_ = 0;
    changed_ = true;
    if (!owner_.joinable()) owner_ = std::thread(&PerfHint::run, this, api);
    ready_.notify_one();
}

int64_t PerfHint::cpuTimeNs() {
    timespec t;
    if (clock_gettime(CLOCK_THREAD_CPUTIME_ID, &t) != 0) return 0;
    return t.tv_sec * 1'000'000'000LL + t.tv_nsec;
}

void PerfHint::reportWork(int64_t workNs) {
    if (workNs <= 0) return;
    std::lock_guard lock(mutex_);
    if (!active()) return;
    pendingNs_ = workNs;
    ready_.notify_one();
}

void PerfHint::run(HintApi api) {
    APerformanceHintSession* session = nullptr;
    for (;;) {
        std::unique_lock lock(mutex_);
        ready_.wait(lock, [this] { return stop_ || changed_ || pendingNs_; });
        if (stop_) break;
        if (changed_) {
            // Thread sets are immutable on API 33. Reopen on a rate or thread change,
            // and release the session altogether when the phone gets warm.
            changed_ = false;
            pendingNs_ = 0;
            const auto threads = threads_;
            const auto target = targetNs_;
            lock.unlock();
            if (session) api.closeSession(session);
            session = nullptr;
            if (target && !threads.empty()) {
                auto* manager = api.getManager();
                if (manager) session = api.createSession(manager, threads.data(), threads.size(), target);
            }
            lock.lock();
            active_ = session && !changed_;
        } else {
            const auto ns = pendingNs_;
            pendingNs_ = 0;
            lock.unlock();
            if (session) api.reportActualWorkDuration(session, ns);
        }
    }
    if (session) api.closeSession(session);
}

}  // namespace vkr
