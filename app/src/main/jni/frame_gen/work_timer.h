// The GPU time of work on a queue that writes no time stamps (frame generation's cost guard): a
// thread waits for a fence in front of it and for the one behind it. One piece of work at a time.
#pragma once

#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstdint>
#include <functional>
#include <mutex>
#include <thread>
#include <utility>

namespace framegen {

class WorkTimer {
public:
    // Waits for one of the two; false when it gave up on it.
    using Wait = std::function<bool()>;

    WorkTimer() : thread_([this] { run(); }) {}
    // After the last of its waits.
    ~WorkTimer() {
        {
            std::lock_guard<std::mutex> lock(mutex_);
            quit_ = true;
        }
        changed_.notify_one();
        thread_.join();
    }
    WorkTimer(const WorkTimer&) = delete;
    WorkTimer& operator=(const WorkTimer&) = delete;

    bool idle() const { return !busy_.load(std::memory_order_acquire); }
    // Only while idle(). `front` comes back when the GPU gets to the work, `behind` when it is done.
    void time(Wait front, Wait behind) {
        {
            std::lock_guard<std::mutex> lock(mutex_);
            front_ = std::move(front);
            behind_ = std::move(behind);
            busy_.store(true, std::memory_order_relaxed);
        }
        changed_.notify_one();
    }
    // The last one's, 0 before there is one. Work given up on counts with the wait.
    int64_t lastNs() const { return lastNs_.load(std::memory_order_relaxed); }

private:
    void run() {
        std::unique_lock<std::mutex> lock(mutex_);
        while (true) {
            changed_.wait(lock, [this] { return quit_ || front_; });
            if (quit_) return;
            Wait front = std::exchange(front_, nullptr), behind = std::exchange(behind_, nullptr);
            lock.unlock();
            // Where the GPU never got to it, something else held it up
            if (front()) {
                const auto began = std::chrono::steady_clock::now();
                behind();
                lastNs_.store(std::chrono::nanoseconds(std::chrono::steady_clock::now() - began).count(),
                              std::memory_order_relaxed);
            }
            // What they hold goes first
            front = behind = nullptr;
            busy_.store(false, std::memory_order_release);
            lock.lock();
        }
    }

    std::mutex mutex_;
    std::condition_variable changed_;
    Wait front_, behind_;
    bool quit_ = false;
    std::atomic<bool> busy_ {false};
    std::atomic<int64_t> lastNs_ {0};
    std::thread thread_;  // last: it uses all of these
};

}  // namespace framegen
