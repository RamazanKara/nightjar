// What became of the pictures the Vulkan renderer never showed, for the problem report. Counting
// only: nothing here decides how a picture is paced or drawn.

#pragma once

#include <atomic>
#include <cstddef>
#include <cstdint>

namespace vkr {

class DrawCounts {
public:
    struct Taken {
        uint32_t queueOverflows;
        uint32_t pacerSkips;
        uint32_t failedDraws;
        uint32_t acquireTimeouts;
    };

    // The queue held more than the pacer lets wait
    void queueOverflow() { add(queueOverflows_, 1); }

    // Never drawn, because a newer picture was. Not FramePacer::framesSkipped(), which also counts
    // a picture presented ahead whose vsync the next one took: that one counts as presented.
    void pacerSkipped(size_t pictures) { add(pacerSkips_, static_cast<uint32_t>(pictures)); }

    // The one draw a picture gets. The end of the stream is no failure.
    void drew(bool drawn, bool quitting) {
        if (!drawn && !quitting) add(failedDraws_, 1);
    }

    // The drawn picture gives way to the next one, without a present of it ever having worked
    void replacedUnpresented() { add(failedDraws_, 1); }

    // No swapchain image in time. A fill only takes one that is free already, so it misses nothing.
    void acquireTimedOut(bool fill, bool quitting) {
        if (!fill && !quitting) add(acquireTimeouts_, 1);
    }

    // A present asked VK_GOOGLE_display_timing for its time
    void timedPresent() { timed_.store(true, std::memory_order_relaxed); }
    bool presentsTimed() const { return timed_.load(std::memory_order_relaxed); }

    // The counts since the last call
    Taken take() {
        return {take(queueOverflows_), take(pacerSkips_), take(failedDraws_), take(acquireTimeouts_)};
    }

private:
    static void add(std::atomic<uint32_t>& count, uint32_t by) { count.fetch_add(by, std::memory_order_relaxed); }
    static uint32_t take(std::atomic<uint32_t>& count) { return count.exchange(0, std::memory_order_relaxed); }

    std::atomic<uint32_t> queueOverflows_ {0};
    std::atomic<uint32_t> pacerSkips_ {0};
    std::atomic<uint32_t> failedDraws_ {0};
    std::atomic<uint32_t> acquireTimeouts_ {0};
    std::atomic<bool> timed_ {false};
};

}  // namespace vkr
