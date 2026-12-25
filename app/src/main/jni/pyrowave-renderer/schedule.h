#pragma once

#include <array>
#include <cassert>

// Plane ownership shared by the submission, completion and presentation threads.
// The renderer holds its slot mutex for every call, including the fence predicate.
class PyroWaveSchedule {
public:
    static constexpr int SLOT_COUNT = 5;
    // One more with frame generation, which keeps a picture the decoder would have had otherwise
    static constexpr int MAX_SLOTS = SLOT_COUNT + 1;
    static constexpr int MAX_IN_FLIGHT = 2;
    static constexpr int MAX_READY_FIFO = SLOT_COUNT - MAX_IN_FLIGHT;

    explicit PyroWaveSchedule(bool fifoReady = false)
        : maxReady_(fifoReady ? MAX_READY_FIFO : 1) {}

    // Lowest-latency mode keeps single-slot replace-with-latest semantics (maxReady_ == 1).
    // Paced modes enqueue completed frames into a bounded FIFO so normal paced holds do not
    // silently discard intermediate frames before the presenter wakes up.
    void setFifoReady(bool enabled) {
        assert(readyCount_ == 0);
        maxReady_ = enabled ? MAX_READY_FIFO : 1;
    }

    template<class DrawFinished>
    int reserve(DrawFinished drawFinished) {
        if (inFlight_ >= MAX_IN_FLIGHT) return -1;
        for (int offset = 1; offset <= slots_; ++offset) {
            const int index = (lastReserved_ + offset) % slots_;
            if (decoding_[index] || isReady(index) || index == drawing_ || !drawFinished(index)) continue;
            // The picture on screen stays for Frame Warp's redraws until a newer one is ready
            if (index == held_ && readyCount_ == 0) continue;
            // Frame generation's too, but only while there is another
            if (index == kept_) continue;
            if (index == held_) held_ = -1;
            return take(index);
        }
        if (kept_ < 0 || keptDrawing_ || decoding_[kept_] || !drawFinished(kept_)) return -1;
        const int index = kept_;
        kept_ = -1;
        if (index == held_) held_ = -1;
        return take(index);
    }

    // Called only after this slot's GPU completion. Publish its output event first,
    // before making the slot visible to the presenter or replacing an older output.
    // Completions follow submission order on the decoder's timeline.
    int complete(int index, bool display = true) {
        assert(isDecoding(index));
        if (!isDecoding(index)) return -1;
        decoding_[index] = false;
        --inFlight_;
        if (!display) return -1;
        int replaced = -1;
        if (readyCount_ >= maxReady_) {
            replaced = popReady();
        }
        pushReady(index);
        return replaced;
    }

    // Undo a reservation only when no GPU work was submitted. A failed or timed-out
    // GPU submission must retain its planes until the renderer has stopped the device.
    void cancel(int index) {
        assert(isDecoding(index));
        if (!isDecoding(index)) return;
        decoding_[index] = false;
        --inFlight_;
    }

    int beginPresent() {
        assert(drawing_ < 0);
        if (drawing_ >= 0 || readyCount_ == 0) return -1;
        drawing_ = popReady();
        kept_ = keepsShown_ ? held_ : -1;
        held_ = -1;
        return drawing_;
    }

    // After the swapchain image becomes available, advance to the next completed frame.
    // The caller records the returned old frame as dropped.
    int replaceDrawingWithReady() {
        if (drawing_ < 0 || readyCount_ == 0) return -1;
        const int replaced = drawing_;
        drawing_ = popReady();
        return replaced;
    }

    // A submitted draw may still be using these planes. reserve() also requires the
    // renderer's draw fence to be signaled before returning the slot for another decode.
    void finishPresent() {
        drawing_ = -1;
        kept_ = -1;
    }

    // Frame generation: while a newer picture waits for its refresh, the one on screen can still be
    // drawn again (beginKept()), unless the decoder has taken it because no other slot was free.
    // Before the first reserve(): the renderer makes slots() of them.
    void keepShown() {
        assert(inFlight_ == 0 && readyCount_ == 0 && drawing_ < 0);
        keepsShown_ = true;
        slots_ = MAX_SLOTS;
    }
    int slots() const { return slots_; }
    int beginKept() {
        if (kept_ < 0) return -1;
        keptDrawing_ = true;
        return kept_;
    }
    void finishKept() { keptDrawing_ = false; }

    // Frame Warp and the magnifier: keeps the picture just shown, `index`, to draw again with a
    // newer shift or lens (beginRedraw()) until a newer picture is ready. reserve() takes it for a
    // decode only then, and beginPresent() lets it go. Without hold() the schedule is as it was.
    void hold(int index) {
        if (index >= 0 && index < slots_ && index != kept_ && !decoding_[index] && !isReady(index)) held_ = index;
    }

    // The held picture to draw again, as drawing() until finishPresent(); -1 while a newer picture
    // is ready, another draw is under way, or nothing is held.
    int beginRedraw() {
        if (drawing_ >= 0 || readyCount_ > 0 || held_ < 0 || decoding_[held_]) return -1;
        drawing_ = held_;
        return drawing_;
    }

    int ready() const { return readyCount_ > 0 ? readyQueue_[readyHead_] : -1; }
    int readyCount() const { return readyCount_; }
    bool fifoReady() const { return maxReady_ > 1; }
    int drawing() const { return drawing_; }
    int held() const { return held_; }
    int inFlight() const { return inFlight_; }
    bool isDecoding(int index) const {
        return index >= 0 && index < slots_ && decoding_[index];
    }

private:
    int take(int index) {
        decoding_[index] = true;
        ++inFlight_;
        lastReserved_ = index;
        return index;
    }

    bool isReady(int index) const {
        for (int i = 0; i < readyCount_; ++i) {
            if (readyQueue_[(readyHead_ + i) % MAX_READY_FIFO] == index) return true;
        }
        return false;
    }

    int popReady() {
        assert(readyCount_ > 0);
        const int index = readyQueue_[readyHead_];
        readyHead_ = (readyHead_ + 1) % MAX_READY_FIFO;
        --readyCount_;
        return index;
    }

    void pushReady(int index) {
        assert(readyCount_ < MAX_READY_FIFO);
        readyQueue_[(readyHead_ + readyCount_) % MAX_READY_FIFO] = index;
        ++readyCount_;
    }

    int slots_ = SLOT_COUNT;
    std::array<bool, MAX_SLOTS> decoding_{};
    int inFlight_ = 0;
    std::array<int, MAX_READY_FIFO> readyQueue_{};
    int readyHead_ = 0;
    int readyCount_ = 0;
    int maxReady_ = 1;
    int drawing_ = -1;
    int held_ = -1;
    bool keepsShown_ = false;
    int kept_ = -1;
    bool keptDrawing_ = false;
    int lastReserved_ = SLOT_COUNT - 1;
};
