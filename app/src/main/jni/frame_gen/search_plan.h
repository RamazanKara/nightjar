// Frame generation: which search of the motion is tried next and at which size, for what the person
// asked for (nightjar_core::frame_gen::try_sizes, one trial at a time).
#pragma once

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <vector>

#include "../frame_gen_api.h"

namespace framegen {

// Down the sizes with what was asked for, until one is right and fast enough. Another search is tried
// where none of those is right. Where they are right but too slow at every size, the others stand in,
// from the largest size on.
class SearchPlan {
public:
    SearchPlan(const FrameGenApi* api, size_t sizes) : api_(api), sizes_(std::max<size_t>(sizes, 1)) {}

    // From the start, for FRAME_GEN_METHOD_*.
    void begin(int32_t method) {
        method_ = method;
        size_ = 0;
        standIns_ = wantedRight_ = anyRight_ = false;
        trials_.clear();
    }

    // Whether the driver has a search; it is not tried again once it failed in a stream.
    void setDriver(bool there) { driver_ = there && !driverFailed_; }

    // The search to try now, or FRAME_GEN_SEARCH_NONE when this size has had all it needs.
    int32_t next() const {
        if (right()) return FRAME_GEN_SEARCH_NONE;
        // The shader's test takes the GPU from the first pictures: only first where it was asked for
        const bool shaderFirst = method_ == FRAME_GEN_METHOD_OWN;
        for (const bool shader : {shaderFirst, !shaderFirst}) {
            const int32_t search = shader ? FRAME_GEN_SEARCH_SHADER : FRAME_GEN_SEARCH_QUALCOMM;
            if ((!shader && !driver_) || tried(search) || (standIns_ && wanted(search))) continue;
            return search;
        }
        return FRAME_GEN_SEARCH_NONE;
    }

    void add(const FrameGenTrial& trial) {
        trials_.push_back(trial);
        if (!right()) return;
        anyRight_ = true;
        wantedRight_ = wantedRight_ || wanted(trial.search);
    }

    // The one to use of those tried at this size, or FRAME_GEN_SEARCH_NONE.
    int32_t chosen(int64_t timeNs) const {
        return api_->choose(trials_.data(), trials_.size(), timeNs, method_);
    }

    // On to the next size, or to those that stand in; false when nothing is left. A search that is
    // wrong is so at a smaller size too.
    bool advance() {
        if (!canAdvance()) return false;
        if (size_ + 1 < sizes_) {
            ++size_;
        } else {
            standIns_ = true;
            size_ = 0;
        }
        trials_.clear();
        return true;
    }
    bool canAdvance() const { return right() && (size_ + 1 < sizes_ || standInsLeft()); }

    void driverFailed() {
        driverFailed_ = true;
        driver_ = false;
        trials_.erase(std::remove_if(trials_.begin(), trials_.end(),
                                     [](const FrameGenTrial& t) { return t.search == FRAME_GEN_SEARCH_QUALCOMM; }),
                      trials_.end());
    }

    int32_t method() const { return method_; }
    size_t size() const { return size_; }
    bool anyRight() const { return anyRight_; }
    bool wanted(int32_t search) const { return api_->wants(method_, search) != 0; }

private:
    bool right() const { return api_->choose(trials_.data(), trials_.size(), INT64_MAX, method_) != FRAME_GEN_SEARCH_NONE; }
    bool tried(int32_t search) const {
        return std::any_of(trials_.begin(), trials_.end(), [&](const FrameGenTrial& t) { return t.search == search; });
    }
    bool standInsLeft() const {
        const bool other = method_ == FRAME_GEN_METHOD_CHIP || (method_ == FRAME_GEN_METHOD_OWN && driver_);
        return other && wantedRight_ && !standIns_;
    }

    const FrameGenApi* api_;
    size_t sizes_;
    size_t size_ = 0;
    int32_t method_ = FRAME_GEN_METHOD_AUTOMATIC;
    bool driver_ = false, driverFailed_ = false;
    bool standIns_ = false;                       // what was asked for is too slow at every size
    bool wantedRight_ = false, anyRight_ = false;  // at some size
    std::vector<FrameGenTrial> trials_;           // at this size
};

}  // namespace framegen
