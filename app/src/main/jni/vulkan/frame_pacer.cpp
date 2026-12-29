// FramePacer core pacing, vsync selection, present-ahead commitment and partial deadlines.
// Moonlight-X (see SOURCE), modified 2026-12-21 for RamazanKara/Rubylight to skip stable fits.

#include "frame_pacer.h"
#include "frame_pacer_internal.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <numeric>
#include <utility>

namespace vkr {

using namespace pacer_detail;

FramePacer::FramePacer(PacingMode mode, int streamFps, int64_t vsyncPeriodNs, JitterBuffer jitterBuffer)
    : mode_(mode),
      streamIntervalNs_(1'000'000'000LL / std::max(streamFps, 1)),
      periodNs_(vsyncPeriodNs > 0 ? vsyncPeriodNs : 16'666'667),
      authoritativePeriodNs_(periodNs_),
      timeline_(jitterBuffer) {}

int64_t FramePacer::bufferCapNs() const {
    // Frames waiting out the buffer sit in the caller's queue (maxQueued()), which also holds
    // the frame due next and one being shown. Beyond what it holds, a bigger buffer only pushes
    // frames out of the queue unshown.
    const int64_t queueCapNs = static_cast<int64_t>(kMaxQueuedFrames - 3) * streamIntervalNs_;

    // In slots rather than stream frames: a game below the stream's frame rate sends a frame
    // a slot
    int64_t slots;
    switch (timeline_.jitterBuffer()) {
        case JitterBuffer::LowestLatency:
        case JitterBuffer::Instant:
            slots = kLowestLatencyCapSlots;
            break;
        case JitterBuffer::LowLatency:
            slots = kLowLatencyCapSlots;
            break;
        default:
            return queueCapNs;
    }
    return std::min(queueCapNs, slots * std::max(streamIntervalNs_, slotPeriodNs()));
}

namespace {

constexpr int64_t kCrystalToleranceNs = 500;
constexpr size_t kMinSingleRefreshes = 50;
constexpr size_t kLeadIntervals = kMinVsyncsForPeriod - kMinSingleRefreshes;
constexpr size_t kConfirmationRun = kMinVsyncsForPeriod / 2;
constexpr size_t kConfirmationSamples = 2 * kMinVsyncsForPeriod;
constexpr size_t kCycleRun = kConfirmationSamples - kMinSingleRefreshes + 1;
constexpr size_t kMinCyclePairs = 5;
constexpr size_t kMaxDisplaced = 3;
// Subtracting two intervals can accumulate four rounded timestamp errors.
constexpr int64_t kStepPrecisionNs = 4;
// This is an error in the duration of a span, not a per-tick clock tolerance.
constexpr int64_t kSpanPrecisionNs = 3'000;
// Cap the inferred quantum. Equal intervals can have a much larger GCD
// than the actual timestamp resolution.
constexpr int64_t kMaxTimestampQuantumNs = 10'000;

struct PeriodEstimate {
    int64_t periodNs;
    int64_t errorNs;
};

using ClockSamples = std::array<int64_t, kMinVsyncsForPeriod>;

struct ClockFit {
    double x = 0, y = 0, xx = 0, xy = 0, yy = 0;
    size_t count = 0;

    double variance() const {
        return std::max(1., (yy - xy * xy / xx) / (count - 2));
    }

    PeriodEstimate estimate(int64_t base) const {
        return {base + std::llround(xy / xx), std::llround(3 * std::sqrt(variance() / xx)) + 1};
    }

    void add(double tick, double residualNs) {
        const double dx = tick - x, dy = residualNs - y;
        x += dx / ++count;
        y += dy / count;
        xx += dx * (tick - x);
        xy += dx * (residualNs - y);
        yy += dy * (residualNs - y);
    }
};

// Fit a common slope with a separate offset for each phase of a possible
// jitter cycle. At lag 1 this is ordinary least squares. At larger lags it
// compares like phases across the whole window, including sawtooth wraps.
// Group by tick number so missed callbacks don't shift the remaining phases.
PeriodEstimate fitPeriod(const ClockSamples& ticks, const ClockSamples& times,
                         size_t count, int64_t base, bool beforePause) {
    PeriodEstimate best{base, base / 50};
    double bestScore = INFINITY;
    // Before projecting a pause, allow a recent change in slope. Up to the
    // change point the display follows its mode clock. After it any difference
    // accumulates once per tick. A mode inference uses just one slope throughout.
    const size_t lastPivot = beforePause && count ? count - 1 : 0;
    for (size_t lag = 1; lag <= count / 2; ++lag) {
        for (size_t pivot = 0; pivot <= lastPivot; ++pivot) {
            std::array<ClockFit, kMinVsyncsForPeriod / 2> phases{};
            for (size_t i = 0; i < count; ++i) {
                const int64_t tick = ticks[i] - ticks[0];
                const int64_t x = std::max<int64_t>(0, ticks[i] - ticks[pivot]);
                const double y = (times[i] - times[0]) - static_cast<double>(tick) * base;
                phases[tick % lag].add(x, y);
            }
            double xx = 0, xy = 0, yy = 0;
            size_t groups = 0;
            for (size_t i = 0; i < lag; ++i) {
                groups += phases[i].count != 0;
                xx += phases[i].xx;
                xy += phases[i].xy;
                yy += phases[i].yy;
            }
            if (xx <= 0) {
                continue;
            }
            const double drift = xy / xx;
            if (std::abs(drift) > base / 50) {
                continue;
            }
            // Penalize extra phase offsets by the degrees of freedom they cost.
            // Treat differences below the timestamp precision as rounding.
            const double df = count - groups - 1;
            const double variance = std::max(1., (yy - drift * xy) / df);
            // A lone endpoint can always fit a new slope. Require a clean
            // old clock in that case. Two or more intervals corroborate the
            // new slope even if an earlier timestamp was displaced.
            if (pivot && count - pivot == 2 && variance > count * count) {
                continue;
            }
            const double score = variance / df;
            if (score < bestScore) {
                bestScore = score;
                // Uncertainty of the slope, not the spread of single intervals.
                best = {base + std::llround(drift), std::llround(3 * std::sqrt(variance / xx)) + 1};
            }
            if (variance == 1) {
                return best;
            }
        }
    }
    return best;
}

PeriodEstimate estimatePeriod(const ClockSamples& ticks, const ClockSamples& times,
                              size_t count, int64_t periodNs, bool beforePause = false) {
    PeriodEstimate best = fitPeriod(ticks, times, count, periodNs, beforePause);
    if (best.errorNs <= 2 || (beforePause && best.errorNs <= kCrystalToleranceNs)) {
        return best;
    }
    // On a coarse timestamp grid many spans round to the same value.
    // If the fitted clock explains the samples to that resolution, their
    // most common rounded duration supplies no extra precision.
    int64_t resolution = 0;
    for (size_t i = 1; i < count; ++i) {
        resolution = std::gcd(resolution, times[i] - times[i - 1]);
    }
    if (resolution > 1 && best.errorNs <= kCrystalToleranceNs) {
        int64_t extent = 0;
        for (size_t i = 1; i < count; ++i) {
            const int64_t residual = times[i] - times[0] - (ticks[i] - ticks[0]) * best.periodNs;
            extent = std::max<int64_t>(extent, std::llabs(residual));
        }
        if (extent <= resolution) {
            return best;
        }
    }

    // Sparse phase jumps and oscillations longer than the window may not
    // repeat. Compare their robust span estimates with the full-window fit.
    auto plausible = [periodNs](double center) {
        return center >= 2'000'000 && center <= 42'000'000 &&
               std::abs(center - periodNs) <= periodNs / 50;
    };
    std::array<double, kMinVsyncsForPeriod> rates{}, work{};
    auto median = [&](size_t n) {
        std::nth_element(work.begin(), work.begin() + n / 2, work.begin() + n);
        return work[n / 2];
    };
    size_t support = 0;
    auto consider = [&](size_t n, size_t lag) {
        const double center = median(n);
        double displacement = 0, largest = 0;
        for (size_t i = 0; i < n; ++i) {
            displacement += work[i] - center;
            work[i] = std::abs(work[i] - center);
            largest = std::max(largest, work[i]);
        }
        const size_t q = n * 3 / 4;
        std::nth_element(work.begin(), work.begin() + q, work.begin() + n);
        const int64_t error = std::llround(4 * work[q]) + 1;
        // A single phase edge affects up to lag spans. Multiple excursions
        // in one direction indicate a biased slope, even with a tight median.
        if (std::abs(displacement) > largest * lag + error * n || !plausible(center)) {
            return;
        }
        if (error > 5) {
            if (error < best.errorNs) {
                best = {std::llround(center), error};
            }
            return;
        }
        // A partial cycle can also give identical slopes at a particular
        // lag. Break ties at timestamp precision using all pairs of samples.
        size_t matches = 0;
        for (size_t i = 1; i < count; ++i) {
            for (size_t j = 0; j < i; ++j) {
                const int64_t span = ticks[i] - ticks[j];
                if (std::abs((times[i] - times[j]) - center * span) <= 1 + span) {
                    ++matches;
                }
            }
        }
        if (matches > support) {
            best = {std::llround(center), error};
            support = matches;
        }
    };
    for (size_t lag = 1; lag <= count / 2; ++lag) {
        const size_t n = count - lag;
        for (size_t i = 0; i < n; ++i) {
            const int64_t span = ticks[i + lag] - ticks[i];
            rates[i] = static_cast<double>(times[i + lag] - times[i]) / span;
        }
        work = rates;
        consider(n, lag);
        if (3 * lag > count / 2) {
            continue;  // Retain at least half the observations for three spans.
        }

        // A slow oscillation can look like clock drift over a partial cycle. For
        // r(i) = T + A cos(w*i + phase), the second difference at this spacing is
        // 2(cos(w*lag)-1) * (r(i)-T). Regress r on that difference to recover T.
        // Median slopes between opposite halves resist isolated spikes. Accept the
        // correction only if it tightens the cluster by the same test as raw spans.
        const size_t m = n - 2 * lag;
        auto difference = [&](size_t i) {
            return rates[i] + rates[i + 2 * lag] - 2 * rates[i + lag];
        };
        size_t used = 0;
        for (size_t i = 0, j = m / 2; j < m; ++i, ++j) {
            const double dx = difference(j) - difference(i);
            if (std::abs(dx) > 1) {
                work[used++] = (rates[j + lag] - rates[i + lag]) / dx;
            }
        }
        if (used == 0 || used < m / 4) {
            continue;
        }
        const double slope = median(used);
        for (size_t i = 0; i < m; ++i) {
            work[i] = rates[i + lag] - slope * difference(i);
        }
        consider(m, lag);
    }
    return best;
}

template<class Samples>
PeriodEstimate estimateNoisyPeriod(const Samples& samples, int64_t base) {
    ClockFit fit;
    for (const auto& sample : samples) {
        fit.add(sample.index, sample.timeNs - sample.index * base);
    }
    PeriodEstimate estimate = fit.estimate(base);

    // Least squares suffices when its uncertainty is already below half
    // the separation of neighboring 1000/1001 clocks.
    if (estimate.errorNs + kCrystalToleranceNs < base / 2000) {
        return estimate;
    }

    // With bounded timestamp noise the narrowest enclosing phase band
    // can locate the slope more precisely than least squares. Its width
    // is convex in period. The order of the two extrema gives the sign
    // of the derivative, so the search halves the interval each step.
    int64_t left = base - base / 50;
    int64_t right = base + base / 50;
    double width = INFINITY;
    int64_t best = base;
    while (left <= right) {
        const int64_t candidate = (left + right) / 2;
        int64_t low = 0, high = 0, lowTick = 0, highTick = 0;
        for (const auto& sample : samples) {
            const int64_t residual = sample.timeNs - sample.index * candidate;
            if (residual < low) {
                low = residual;
                lowTick = sample.index;
            }
            if (residual > high) {
                high = residual;
                highTick = sample.index;
            }
        }
        if (lowTick < highTick) {
            left = candidate + 1;
        } else {
            right = candidate - 1;
        }
        if (high - low < width) {
            width = high - low;
            best = candidate;
        }
    }

    // A uniform band has width squared near 12 times the variance. Reject
    // isolated spikes and two-level jitter. Each half's midrange has standard
    // error ~width/(sqrt(2)*halfCount). At half a span apart the difference
    // gives a three-sigma slope uncertainty of ~12*width/(count*span).
    const double variance = fit.variance();
    if (width * width >= 8 * variance && width * width <= 16 * variance) {
        const int64_t span = samples.back().index - samples.front().index;
        estimate = {best, std::llround(12 * width / (fit.count * span)) + 1};
    }
    return estimate;
}

// A complete jitter cycle cancels the phase error down to timestamp
// rounding. Compare like phases by refresh index so a missed wrap still
// leaves all the other phases. Compare successive occurrences so an
// outlier at the start of a phase cannot bias every later cycle.
struct CycleSpans {
    struct Span {
        int64_t start, end, durationNs;
        int64_t after(int64_t pivot) const {
            return end > pivot ? end - std::max(start, pivot) : 0;
        }
    };
    std::array<Span, kConfirmationSamples> spans;
    size_t count = 0;

    template<class Iterator>
    CycleSpans(Iterator first, Iterator end, int64_t lag) {
        std::array<int, kMinVsyncsForPeriod> previous{};
        if (lag <= 0 || lag > static_cast<int64_t>(previous.size()) ||
            end - first > static_cast<int64_t>(spans.size())) return;
        for (auto it = first; it != end; ++it) {
            const auto tick = it->index - first->index;
            if (tick < 0) {
                count = 0;
                return;
            }
            auto& start = previous[tick % lag];
            if (start) {
                const auto& a = first[start - 1];
                spans[count++] = {a.index, it->index, it->timeNs - a.timeNs};
            }
            start = static_cast<int>(it - first) + 1;
        }
    }

    // A later fractional switch can occur during confirmation. A span
    // measures T + fraction * change, where fraction is the proportion
    // after that switch. The intercept still measures the first clock.
    struct Clock {
        double period, change;
        int64_t errorNs;

        double residual(const Span& span, int64_t pivot) const {
            return span.durationNs - period * (span.end - span.start) - change * span.after(pivot);
        }
    };

    // The pre-pause projection must still notice a single changed interval.
    // Only confirmation of an inferred clock may discard isolated timestamps.
    double exactPeriod() const {
        if (count < kMinCyclePairs) return 0;
        int64_t ticks = 0, duration = 0;
        for (size_t i = 0; i < count; ++i) {
            const auto& s = spans[i];
            if (s.end <= s.start) return 0;
            ticks += s.end - s.start;
            duration += s.durationNs;
        }
        const double period = static_cast<double>(duration) / ticks;
        for (size_t i = 0; i < count; ++i) {
            const auto& s = spans[i];
            if (std::abs(s.durationNs - period * (s.end - s.start)) > kStepPrecisionNs) return 0;
        }
        return period;
    }

    // At a fixed lag the portion after any pivot is monotone. Each disjoint
    // violation of that order costs at least one outlier. Rule out impossible
    // cycles once, before trying every possible pivot on the render thread.
    bool canChange(int64_t lag, int64_t precision) const {
        int64_t low = INT64_MAX, high = 0;
        size_t rises = 0, falls = 0;
        for (size_t i = 0; i < count; ++i) {
            const auto& s = spans[i];
            if (s.end - s.start != lag) continue;
            low = std::min(low, s.durationNs);
            high = std::max(high, s.durationNs);
            if (s.durationNs - low > 2 * precision) {
                low = INT64_MAX;
                ++rises;
            }
            if (high - s.durationNs > 2 * precision) {
                high = 0;
                ++falls;
            }
            if (std::min(rises, falls) > 2 * kMaxDisplaced) return false;
        }
        return true;
    }

    // Seed from rates and the fraction of ticks after the pivot. A median
    // of slopes between opposite halves keeps a displaced callback from
    // tilting the least-squares line and rejecting its good spans.
    Clock fitClock(int64_t pivot, int64_t precision) const {
        if (count < kMinCyclePairs) return {};
        const bool changing = pivot != INT64_MAX;
        std::array<double, kConfirmationSamples> x, y, work;
        for (size_t i = 0; i < count; ++i) {
            const auto& s = spans[i];
            const double width = s.end - s.start;
            if (width <= 0) return {};
            x[i] = s.after(pivot) / width;
            y[i] = s.durationNs / width;
        }
        auto median = [&](size_t n) {
            std::nth_element(work.begin(), work.begin() + n / 2, work.begin() + n);
            return work[n / 2];
        };
        double change = 0;
        if (changing) {
            size_t used = 0;
            for (size_t i = 0, j = (count + 1) / 2; j < count; ++i, ++j) {
                if (x[j] > x[i]) work[used++] = (y[j] - y[i]) / (x[j] - x[i]);
            }
            if (used < 3) return {};
            change = median(used);
        }
        for (size_t i = 0; i < count; ++i) work[i] = y[i] - x[i] * change;
        const double initial = median(count);

        // Fit durations, since timestamp rounding costs the same number
        // of nanoseconds on short cycles and long spans from the origin.
        // The columns are total ticks and ticks after the pivot. Subtract
        // the seed clock first to keep the residual sum of squares precise.
        double xx = 0, xz = 0, zz = 0, xy = 0, zy = 0, yy = 0;
        size_t used = 0;
        for (size_t i = 0; i < count; ++i) {
            const auto& s = spans[i];
            const double ticks = s.end - s.start;
            const double after = s.after(pivot);
            const double residual = s.durationNs - ticks * initial - after * change;
            if (std::abs(residual) > 2 * precision) continue;
            xx += ticks * ticks;
            xz += ticks * after;
            zz += after * after;
            xy += ticks * residual;
            zy += after * residual;
            yy += residual * residual;
            ++used;
        }
        // Each bad timestamp can affect both neighboring spans. Check how
        // many timestamps actually disagree across the whole cycle below.
        if (used < kMinCyclePairs || used + 2 * kMaxDisplaced + 1 < count) return {};
        const double determinant = xx * zz - xz * xz;
        if (changing && determinant <= 0) return {};
        const double drift = changing ? (zz * xy - xz * zy) / determinant : xy / xx;
        const double step = changing ? (xx * zy - xz * xy) / determinant : 0;
        const double variance = std::max(0., yy - drift * xy - step * zy) / (used - 1 - changing);
        const double scale = changing ? zz / determinant : 1. / xx;
        // Propagate the uncertainty of the fitted intercept, retaining
        // the rounding allowance even if every sampled span rounded alike.
        const int64_t error = std::llround(3 * std::sqrt(variance * scale)) + 1;
        return {initial + drift, change + step, std::max(kStepPrecisionNs, error)};
    }
};

// Bound a run of timestamps on one clock with every pair. Comparing
// only to an endpoint can hide a phase step by rounding the other way.
template<class Samples>
size_t cleanSuffix(const Samples& samples, size_t end, int64_t precision,
                   const typename Samples::value_type* origin = nullptr) {
    size_t first = end - 1;
    double low = 0, high = INFINITY;
    std::array<bool, kConfirmationSamples> skipped{};
    size_t rejected = 0, consecutive = 0;
    for (size_t i = end; i-- > 0;) {
        // Only commit the tighter bounds if the whole timestamp fits.
        // A displaced sample must also be omitted from subsequent pairs.
        double nextLow = low, nextHigh = high;
        auto include = [&](const auto& a, const auto& b) {
            const double ticks = b.index - a.index;
            if (ticks <= 0) return false;
            nextLow = std::max(nextLow, (b.timeNs - a.timeNs - precision) / ticks);
            nextHigh = std::min(nextHigh, (b.timeNs - a.timeNs + precision) / ticks);
            return nextLow <= nextHigh;
        };
        bool fits = !origin || include(*origin, samples[i]);
        for (size_t j = i + 1; fits && j < end; ++j) {
            if (!skipped[j]) fits = include(samples[i], samples[j]);
        }
        if (!fits) {
            if (++rejected > kMaxDisplaced) break;
            consecutive = 0;
            skipped[i] = true;
            continue;
        }
        low = nextLow;
        high = nextHigh;
        // Bridge a gap only after another run of good samples. A single
        // crossing of the line by a jitter cycle is insufficient.
        ++consecutive;
        if (!rejected || consecutive >= kMaxDisplaced) first = i;
    }
    return first;
}

// A bad timestamp can spoil two adjacent spans. Conversely, dropping just
// one wrap interval can make a ramp look like a clock. Count the observations
// outside the largest consistent cluster at each phase of the entire run.
template<class Samples>
size_t displacedSamples(const Samples& samples, const std::array<double, kConfirmationSamples>& phases,
                        size_t lag, size_t periodic, int64_t precision) {
    std::array<std::pair<size_t, double>, kConfirmationSamples> groups;
    for (size_t i = 0; i < periodic; ++i) {
        groups[i] = {(samples[i].index - samples.front().index) % lag, phases[i]};
    }
    std::sort(groups.begin(), groups.begin() + periodic);
    size_t rejected = 0;
    for (size_t i = periodic; i < samples.size(); ++i) {
        rejected += std::abs(phases[i]) > precision;
    }
    for (size_t i = 0; i < periodic;) {
        size_t first = i, matches = 0, end = i;
        while (end < periodic && groups[end].first == groups[i].first) {
            while (groups[end].second - groups[first].second > precision) ++first;
            matches = std::max(matches, ++end - first);
        }
        rejected += end - i - matches;
        i = end;
    }
    return rejected;
}

// Two windows contain at least two repetitions of any cycle up to one
// window long. Only use an exact fit here: a few different intervals just
// before a pause may be the beginning of a real fractional change.
template<class Iterator>
int64_t completeCyclePeriod(Iterator first, Iterator end) {
    if (end - first < static_cast<int64_t>(2 * kMinVsyncsForPeriod)) return 0;
    first = end - 2 * kMinVsyncsForPeriod;
    for (size_t lag = 1; lag <= kMinVsyncsForPeriod; ++lag) {
        const auto period = CycleSpans(first, end, lag).exactPeriod();
        if (period > 0) return std::llround(period);
    }
    return 0;
}

}  // namespace

// Measure the initial mode from the intervals that corroborated the switch.
// At OS callback time even the oldest live sample may be in a different mode.
bool FramePacer::inferVsyncPeriod(int64_t periodNs) {
    // The leading block corroborates the switch, but its first intervals
    // can still belong to the old clock. Fit the remaining settled samples.
    const auto& deltas = recentVsyncDeltas_;
    ClockSamples ticks{}, times{}, rates{};
    size_t count = 1;
    for (size_t i = deltas.size() - kMinSingleRefreshes + 1; i < deltas.size(); ++i) {
        const int64_t d = deltas[i];
        const int64_t step = (d + periodNs / 2) / periodNs;
        ticks[count] = ticks[count - 1] + step;
        times[count] = times[count - 1] + d;
        rates[count - 1] = (d + step / 2) / step;
        ++count;
    }
    auto estimate = estimatePeriod(ticks, times, count, periodNs);
    // When a transient delayed corroboration, the last half may already
    // follow a single clock to timestamp precision. Don't extrapolate the
    // earlier disturbance into the confirmation tolerance.
    const size_t tail = count - kConfirmationRun;
    const int64_t span = ticks[count - 1] - ticks[tail];
    const int64_t tailPeriod = (times[count - 1] - times[tail] + span / 2) / span;
    if (estimate.errorNs > kStepPrecisionNs &&
        std::all_of(rates.begin() + tail, rates.begin() + count - 1, [=](int64_t rate) {
            return std::llabs(rate - tailPeriod) <= kStepPrecisionNs;
        })) {
        estimate = {tailPeriod, kStepPrecisionNs};
    }
    if (estimate.periodNs < 2'000'000 || estimate.periodNs > 42'000'000) {
        estimate = {periodNs, kCrystalToleranceNs};
    }
    // Save the phase reference at the switch. When jitter also ran on the
    // old clock, its cycle can disambiguate a partial repeat on the new one.
    int64_t oldCycle = 0;
    const size_t start = vsyncs_.size() > deltas.size() ? vsyncs_.size() - deltas.size() : 0;
    if (start) {
        const size_t history = std::min(start + 1, 2 * kMinVsyncsForPeriod);
        const auto end = vsyncs_.begin() + static_cast<ptrdiff_t>(start + 1);
        for (size_t lag = 1; lag <= kMinVsyncsForPeriod && lag + kMinCyclePairs <= history; ++lag) {
            const auto period = CycleSpans(end - history, end, lag).exactPeriod();
            if (std::abs(period - modePeriodNs()) <= kStepPrecisionNs) {
                oldCycle = lag;
                break;
            }
        }
    }
    // On a repeating old clock compare each interval with its previous
    // occurrence. This also locates the switch when a missing new callback
    // spans exactly one old interval.
    size_t firstNew = 0;
    while (firstNew < kLeadIntervals) {
        int64_t expected = modePeriodNs();
        if (oldCycle > 1) {
            const size_t i = start + firstNew - oldCycle;
            expected = vsyncs_[i + 1].timeNs - vsyncs_[i].timeNs;
        }
        if (std::llabs(deltas[firstNew] - expected) > kCrystalToleranceNs) break;
        ++firstNew;
    }
    VsyncSample origin{-ticks[count - 1], -times[count - 1]};
    for (size_t i = firstNew; i <= kLeadIntervals; ++i) {
        const int64_t d = deltas[i];
        origin.index -= (d + periodNs / 2) / periodNs;
        origin.timeNs -= d;
    }
    if (oldCycle > 1) {
        // Use the center of the preceding cycle as the phase reference.
        int64_t low = 0, high = 0;
        const size_t pivot = start + firstNew;
        for (int64_t i = 1; i < oldCycle; ++i) {
            const auto& sample = vsyncs_[pivot - i];
            const int64_t phase = sample.timeNs - vsyncs_[pivot].timeNs +
                                  (vsyncs_[pivot].index - sample.index) * modePeriodNs();
            low = std::min(low, phase);
            high = std::max(high, phase);
        }
        origin.timeNs += (low + high) / 2;
    }
    if (!setVsyncPeriod(estimate.periodNs)) {
        return false;
    }
    inferredToleranceNs_ += estimate.errorNs;
    // A precise line through the original phase already determines the
    // clock. Later excursions and fractional steps cannot improve it.
    if (estimate.errorNs <= kStepPrecisionNs) {
        bool onGrid = true;
        for (size_t i = 0; i < count; ++i) {
            const int64_t tick = ticks[i] - ticks[count - 1] - origin.index;
            const int64_t time = times[i] - times[count - 1] - origin.timeNs;
            if (std::llabs(time - tick * estimate.periodNs) > kCrystalToleranceNs) {
                onGrid = false;
                break;
            }
        }
        if (onGrid) return true;
    }
    inferredOrigin_ = origin;
    previousCycle_ = oldCycle;
    inferredSamples_.reserve(kConfirmationSamples);
    for (size_t i = 0; i < count; ++i) {
        inferredSamples_.push_back({ticks[i] - ticks[count - 1], times[i] - times[count - 1]});
    }
    return true;
}

bool FramePacer::setVsyncPeriod(int64_t periodNs, bool authoritative) {
    if (periodNs <= 0) {
        return false;
    }
    if (authoritative && !inferredSamples_.empty()) {
        updateInferredPeriod(periodNs);
    }
    const int64_t difference = std::llabs(periodNs - modePeriodNs());
    const bool largeChange = difference > modePeriodNs() / 50;
    if (authoritative) {
        if (!largeChange) {
            resolvePauses(periodNs, kCrystalToleranceNs, true);
        }
        const bool inferred = inferredToleranceNs_ != 0;
        const int64_t tolerance = inferred ? inferredToleranceNs_ : kCrystalToleranceNs;
        inferredToleranceNs_ = 0;
        authoritativePeriodNs_ = periodNs;
        if (!largeChange && difference <= tolerance) {
            if (inferred && vsyncs_.size() < kMinVsyncsForPeriod) {
                periodNs_ = periodNs;
            }
            return false;
        }
    } else {
        if (!largeChange) {
            return false;
        }
        authoritativePeriodNs_ = periodNs;
        inferredToleranceNs_ = kCrystalToleranceNs;
    }
    periodNs_ = periodNs;
    vsyncs_.clear();
    vsyncsSinceFit_ = 0;
    resumedSamples_ = 0;
    recentVsyncDeltas_.clear();
    consecutiveInMode_ = 0;
    inferredSamples_.clear();
    // A fractional mode change can arrive in the middle of a stutter. Preserve the
    // slot count and any pending correction while resetting the clock fit and phase.
    if (largeChange) {
        vsyncGridNs_ = 0;
        lastGapIndex_ = 0;
        pauses_.clear();
    }
    nextBalancedDueNs_ = 0;
    balancedEarlyScore_ = 0;
    earlySinceNs_ = 0;
    resetPhase();
    return true;
}

void FramePacer::setStreamFrameRateMilliHz(int fpsMilliHz) {
    const int clamped = std::clamp(fpsMilliHz, 1000, 1'000'000);
    const int64_t nextIntervalNs = 1'000'000'000'000LL / clamped;
    if (nextIntervalNs == streamIntervalNs_) {
        return;
    }
    streamIntervalNs_ = nextIntervalNs;
    nextBalancedDueNs_ = 0;
    balancedEarlyScore_ = 0;
    earlySinceNs_ = 0;
    deltaCount_ = nextDelta_ = 0;
    lastPtsNs_ = 0;
    resetPhase();
}

int64_t FramePacer::detectCorroboratedPeriod(const std::deque<int64_t>& deltas, int64_t modeBaseNs) {
    constexpr size_t kCorroborateCount = kMinVsyncsForPeriod;
    if (deltas.size() < kCorroborateCount || modeBaseNs <= 0) {
        return 0;
    }
    const size_t start = deltas.size() - kCorroborateCount;
    std::array<int64_t, kCorroborateCount> sorted{};
    for (size_t i = 0; i < kCorroborateCount; i++) {
        sorted[i] = deltas[start + i];
    }
    std::sort(sorted.begin(), sorted.end());

    // Any clean window has >= 50 single-refresh intervals (within +-10% of T) and <= 10 missed
    // callbacks (k in 2..4, >= 1.9*T). sorted[25] is therefore guaranteed to lie in [0.9*T, 1.1*T],
    // leaving an empty gap [1.22*seedRef, 1.73*seedRef] separating single refreshes from misses.
    // Allow jitter headroom on the raw seed (e.g. 24 Hz and 480 Hz near the 42 ms / 2 ms bounds);
    // strict supported-mode bounds [2 ms, 42 ms] are enforced on the normalized period below.
    const int64_t seedRef = sorted[25];
    if (seedRef < 1'600'000 || seedRef > 48'000'000) {
        return 0;
    }
    const int64_t singleLimit = seedRef + seedRef / 2;
    int64_t singleSum = 0;
    int64_t singleSeedCount = 0;
    for (size_t i = 0; i < kCorroborateCount; i++) {
        const int64_t d = sorted[i];
        if (d < singleLimit) {
            singleSum += d;
            singleSeedCount++;
        }
    }
    if (singleSeedCount < static_cast<int64_t>(kMinSingleRefreshes)) {
        return 0;
    }
    const int64_t seed = (singleSum + singleSeedCount / 2) / singleSeedCount;
    if (seed < 1'600'000 || seed > 48'000'000) {
        return 0;
    }

    // Normalize integer refresh multiples against the single-refresh mean.
    // Two endpoints at opposite limits of the phase band can differ by 30% of T.
    int64_t estSum = 0;
    int64_t estRefreshes = 0;
    for (size_t i = 0; i < kCorroborateCount; i++) {
        const int64_t d = deltas[start + i];
        const int64_t k = (d + seed / 2) / seed;
        if (k < 1 || k > 4 || std::llabs(d - k * seed) * 10 > 3 * seed) {
            return 0;
        }
        estSum += d;
        estRefreshes += k;
    }
    if (estRefreshes <= 0) {
        return 0;
    }
    const int64_t estPeriod = (estSum + estRefreshes / 2) / estRefreshes;
    if (estPeriod < 2'000'000 || estPeriod > 42'000'000 ||
        std::llabs(estPeriod - modeBaseNs) * 50 <= modeBaseNs) {
        return 0;
    }

    // Check stationarity in both halves before fitting the candidate clock.
    // The full-window phase bound below checks jitter in the timestamps,
    // where it originates, rather than rejecting pairs of opposite errors.
    constexpr size_t kHalfCount = kCorroborateCount / 2;
    size_t singleRefreshes = 0;
    int64_t totalSum = 0;
    int64_t totalRefreshes = 0;
    int64_t firstHalfSum = 0;
    int64_t firstHalfRefreshes = 0;
    int64_t secondHalfSum = 0;
    int64_t secondHalfRefreshes = 0;
    std::array<int64_t, kCorroborateCount> multiples{};
    for (size_t i = 0; i < kCorroborateCount; i++) {
        const int64_t d = deltas[start + i];
        const int64_t k = (d + estPeriod / 2) / estPeriod;
        if (k < 1 || k > 4) {
            return 0;
        }
        multiples[i] = k;
        if (k == 1) {
            singleRefreshes++;
        }
        totalSum += d;
        totalRefreshes += k;
        if (i < kHalfCount) {
            firstHalfSum += d;
            firstHalfRefreshes += k;
        } else {
            secondHalfSum += d;
            secondHalfRefreshes += k;
        }
    }
    if (singleRefreshes < kMinSingleRefreshes || totalRefreshes <= 0 ||
        firstHalfRefreshes <= 0 || secondHalfRefreshes <= 0) {
        return 0;
    }
    const int64_t firstHalf = (firstHalfSum + firstHalfRefreshes / 2) / firstHalfRefreshes;
    const int64_t secondHalf = (secondHalfSum + secondHalfRefreshes / 2) / secondHalfRefreshes;
    const int64_t firstDelta = firstHalf - modeBaseNs;
    const int64_t secondDelta = secondHalf - modeBaseNs;
    if (std::llabs(firstDelta) * 100 <= modeBaseNs ||
        std::llabs(secondDelta) * 100 <= modeBaseNs ||
        (firstDelta > 0) != (secondDelta > 0) ||
        std::llabs(firstHalf - secondHalf) * 64 > estPeriod) {
        return 0;
    }
    // Check an entire leading block against the two clocks. Timestamp
    // noise on the old clock can move the first delta far from its mode
    // while still cancelling over the block. Require the leading clock
    // to be at least twice as close to the tail as to the old mode.
    const int64_t leadTicks = std::accumulate(multiples.begin(), multiples.begin() + kLeadIntervals, int64_t{0});
    const auto lead = deltas.begin() + start;
    const int64_t leadNs = std::accumulate(lead, lead + kLeadIntervals, int64_t{0});
    if (std::llabs(leadNs - leadTicks * modeBaseNs) <= 2 * std::llabs(leadNs - leadTicks * secondHalf)) {
        return 0;
    }
    // Adjacent timestamps can be displaced in opposite directions. Require
    // every observation to fit a +/-15% phase band around one clock. An
    // isolated burst in one half need not have a counterpart in the other.
    ClockFit fit;
    ClockSamples ticks{}, residuals{};
    int64_t tick = 0, residual = 0;
    fit.add(0, 0);
    for (size_t i = 0; i < kCorroborateCount; ++i) {
        tick += multiples[i];
        residual += deltas[start + i] - multiples[i] * estPeriod;
        ticks[i] = tick;
        residuals[i] = residual;
        fit.add(tick, residual);
    }
    const double drift = fit.xy / fit.xx;
    double low = 0, high = 0;
    for (size_t i = 0; i < kCorroborateCount; ++i) {
        const double offset = residuals[i] - drift * ticks[i];
        low = std::min(low, offset);
        high = std::max(high, offset);
    }
    if (high - low > 0.3 * estPeriod) {
        return 0;
    }
    const int64_t meanPeriod = (totalSum + totalRefreshes / 2) / totalRefreshes;
    if (meanPeriod < 2'000'000 || meanPeriod > 42'000'000 ||
        std::llabs(meanPeriod - modeBaseNs) * 50 <= modeBaseNs) {
        return 0;
    }
    return meanPeriod;
}

void FramePacer::resolvePauses(int64_t periodNs, int64_t errorNs, bool settled) {
    for (auto& pause : pauses_) {
        if (!pause.durationNs) continue;  // Already applying this correction.
        if (pause.onGrid && !settled) continue;
        const int64_t count = (pause.durationNs + periodNs / 2) / periodNs;
        const int64_t residual = std::llabs(pause.durationNs - count * periodNs);
        // Keep ambiguous gaps for a longer fit or the authoritative callback.
        // The two estimates can lie on opposite sides of the mode clock.
        if (residual + count * errorNs < periodNs / 2 &&
            std::llabs(count - pause.steps) <= 1 + count / 24) {
            pause.adjustment = count - pause.steps;
            if (settled) pause.durationNs = 0;
        }
    }
}

void FramePacer::verifyResumedClock(int64_t intervalNs, int64_t step) {
    auto& latest = pauses_.back();
    // An exact match can confirm the gap immediately, even on a new clock.
    if (latest.durationNs && resumedSamples_ < kMinCyclePairs &&
        std::abs(static_cast<double>(latest.durationNs) / latest.steps -
                 static_cast<double>(intervalNs) / step) <= kStepPrecisionNs) {
        latest.durationNs = 0;
    }
    if (vsyncs_.empty()) return;
    const bool early = ++resumedSamples_ < kMinVsyncsForPeriod;
    if (early) {
        // A notification can follow just three resumed intervals. Check
        // those before falling back to the normal eight-tick fit cadence.
        if (!latest.durationNs || (resumedSamples_ != 3 && resumedSamples_ % kRefitEveryVsyncs != 0)) return;
    } else if ((resumedSamples_ - kMinVsyncsForPeriod) % kRefitEveryVsyncs != 0) {
        return;
    }

    // Start after the last gap, so no provisional count enters the slope.
    // A single linear ramp can look exact. Retain the duration for a second
    // window, where like-phase spans can distinguish drift from a wrap.
    const size_t count = std::min(resumedSamples_, vsyncs_.size());
    const auto first = vsyncs_.end() - count;
    const bool settled = count >= 2 * kMinVsyncsForPeriod;
    if (const int64_t cycle = completeCyclePeriod(first, vsyncs_.end())) {
        resolvePauses(cycle, kStepPrecisionNs, true);
        return;
    }
    ClockFit fit;
    for (auto it = first; it != vsyncs_.end(); ++it) {
        const int64_t tick = it->index - first->index;
        fit.add(tick, it->timeNs - first->timeNs - tick * periodNs_);
    }
    const int64_t tick = vsyncIndex_ + step - first->index;
    fit.add(tick, lastVsyncNs_ + intervalNs - first->timeNs - tick * periodNs_);
    if (fit.xx > 0 && tick > 0) {
        const auto clock = fit.estimate(periodNs_);
        if (early) {
            // Fitting timestamps counts each rounding error or displaced
            // resume once, even across a missed callback. Retire this gap
            // only if the resumed run agrees with the mode and its uncertainty
            // projects to the same whole tick count across the entire gap.
            const int64_t mode = modePeriodNs();
            const int64_t drift = std::llabs(clock.periodNs - mode);
            const int64_t residual = std::llabs(latest.durationNs - latest.steps * mode);
            // A short run can round every interval alike, hiding the
            // timestamp resolution from the fit's residual variance.
            const int64_t quantum = std::min(kMaxTimestampQuantumNs, std::gcd(latest.durationNs, intervalNs));
            const int64_t error = std::max(clock.errorNs, quantum / tick);
            if (drift <= kCrystalToleranceNs + error &&
                residual + latest.steps * (drift + error) < mode / 2) {
                latest.durationNs = 0;
            }
        } else if (clock.periodNs > 0) {
            resolvePauses(clock.periodNs, clock.errorNs, settled);
        }
    }
}

void FramePacer::advanceVsyncIndex(int64_t vsyncNs) {
    if (lastVsyncNs_ == 0) {
        vsyncGridNs_ = vsyncNs;
        return;
    }
    if (vsyncGridNs_ == 0) {
        vsyncGridNs_ = lastVsyncNs_;
    }
    // A pause breaks phase continuity. Project from the most recent run,
    // but verify even a precise fit. A short change of slope can be hidden
    // by a single displaced timestamp on the old clock.
    const int64_t gap = vsyncNs - lastVsyncNs_;
    if (gap > 8 * periodNs_) {
        ClockSamples ticks{}, times{};
        size_t count = 0;
        for (auto it = vsyncs_.rbegin(); it != vsyncs_.rend() && count < ticks.size(); ++it) {
            // A settled pause leaves the pending list, but it still separates
            // clock runs. Its displaced resume must not tilt the next projection.
            if (count && (it - 1)->timeNs - it->timeNs > 8 * periodNs_) break;
            ++count;
        }
        for (size_t i = 0; i < count; ++i) {
            const auto& sample = vsyncs_[vsyncs_.size() - count + i];
            ticks[i] = sample.index;
            times[i] = sample.timeNs;
        }
        int64_t period = count == ticks.size() ? completeCyclePeriod(vsyncs_.begin(), vsyncs_.end()) : 0;
        if (!period) {
            period = count >= 5 ? estimatePeriod(ticks, times, count, modePeriodNs(), true).periodNs : periodNs_;
        }
        const int64_t step = (gap + period / 2) / period;
        vsyncIndex_ += step;
        lastGapIndex_ = vsyncIndex_;
        pauses_.push_back({vsyncNs, gap, step, std::llabs(gap - step * period) <= step * kStepPrecisionNs});
        resumedSamples_ = 0;
        vsyncGridNs_ = vsyncNs;
        return;
    }

    // A delayed run can look like a miss until the matching short interval.
    // Adjust both the counter and the samples used by the rolling clock fit.
    const int64_t elapsed = (vsyncNs - vsyncGridNs_ + periodNs_ / 2) / periodNs_;
    const int64_t step = std::max<int64_t>(1, elapsed);
    if (!pauses_.empty()) verifyResumedClock(gap, step);
    const bool catchUp = elapsed <= 0 && lastGapIndex_ != 0 &&
        vsyncIndex_ - lastGapIndex_ < static_cast<int64_t>(kVsyncWindow);
    if (catchUp) {
        auto it = vsyncs_.rbegin();
        while (it != vsyncs_.rend() && it->index >= lastGapIndex_) {
            --it->index;
            ++it;
        }
        // A timestamp delayed by more than a refresh can put the counter
        // several slots ahead. Recover one per callback to stay monotonic.
        const bool remaining = it != vsyncs_.rend() && lastGapIndex_ - it->index > 2;
        lastGapIndex_ = remaining ? lastGapIndex_ - 1 : 0;
    } else if (!pauses_.empty()) {
        // Rebase each suffix separately. Reclaim at most one slot per
        // callback across all gaps so the public index never goes backwards.
        int64_t available = 1;
        for (auto& pause : pauses_) {
            if (!pause.adjustment || (!available && pause.adjustment < 0)) continue;
            const int64_t correction = std::max(-available, pause.adjustment);
            for (auto it = vsyncs_.rbegin(); it != vsyncs_.rend() && it->timeNs >= pause.resumeNs; ++it) {
                it->index += correction;
            }
            if (lastGapIndex_) lastGapIndex_ += correction;
            vsyncIndex_ += correction;
            available += correction;
            pause.steps += correction;
            pause.adjustment -= correction;
        }
        pauses_.erase(std::remove_if(pauses_.begin(), pauses_.end(), [](const Pause& pause) {
            return !pause.durationNs && !pause.adjustment;
        }), pauses_.end());
    }
    vsyncIndex_ += catchUp ? 0 : step;
    if (step > 1) {
        lastGapIndex_ = vsyncIndex_;
    }
    // A stutter correction consumes an already counted slot. A correction to
    // an older pause leaves the current display phase untouched.
    if (!catchUp) {
        vsyncGridNs_ += step * periodNs_;
    }
    const int64_t limit = periodNs_ / 32;
    vsyncGridNs_ += std::clamp((vsyncNs - vsyncGridNs_) / 16, -limit, limit);
}

void FramePacer::refineInferredPeriod(int64_t periodNs, int64_t errorNs) {
    if (periodNs < 2'000'000 || periodNs > 42'000'000 ||
        std::llabs(periodNs - modePeriodNs()) > modePeriodNs() / 50) {
        return;
    }
    authoritativePeriodNs_ = periodNs;
    inferredToleranceNs_ = kCrystalToleranceNs + errorNs;
    if (vsyncs_.size() < kMinVsyncsForPeriod) {
        periodNs_ = periodNs;
    }
}

bool FramePacer::refineRepeatedPeriod(int64_t reportedPeriodNs) {
    const size_t count = inferredSamples_.size();
    constexpr size_t pairs = 2 * kMaxDisplaced + 1;
    if (count < 2 * pairs || count > kConfirmationSamples) return false;
    CycleSpans::Clock best{};
    double bestScore = INFINITY;
    const bool early = reportedPeriodNs > 0 && count < kMinVsyncsForPeriod + kMinCyclePairs &&
        std::llabs(reportedPeriodNs - modePeriodNs()) <= modePeriodNs() / 50;
    bool complete = false, corroborated = false;
    const int64_t last = inferredSamples_.back().index;
    int64_t resolution = 0;
    for (size_t i = 1; i < count; ++i) {
        resolution = std::gcd(resolution, inferredSamples_[i].timeNs - inferredSamples_[i - 1].timeNs);
    }
    const int64_t quantum = std::clamp(resolution, kStepPrecisionNs, kMaxTimestampQuantumNs);
    // Two rounded timestamps can disagree by at most one quantum,
    // independent of how many refreshes lie between them.
    const int64_t precision = std::max(kSpanPrecisionNs, quantum);
    enum class Reference { Switch, Settled, SettledWithChange };
    bool firstSlopeObserved = false;
    auto consider = [&](size_t lag, size_t periodic, Reference reference = Reference::Switch) {
        const bool independent = reference != Reference::Switch;
        CycleSpans cycle(inferredSamples_.begin(), inferredSamples_.begin() + periodic, lag);
        const size_t repeats = cycle.count;
        // Using the first clean timestamp instead of the switch as the
        // reference costs one span, but removes any common phase offset.
        const auto& anchor = independent ? inferredSamples_[periodic] : inferredOrigin_;
        const size_t firstSpan = independent ? periodic + 1 : periodic;
        for (size_t i = firstSpan; i < count; ++i) {
            const auto& s = inferredSamples_[i];
            cycle.spans[cycle.count++] = {anchor.index, s.index, s.timeNs - anchor.timeNs};
        }
        // Compare both models on the same spans. The extra slope and pivot
        // cost two observations, and a jitter endpoint costs one.
        const double cost = count - cycle.count + (periodic < count);
        if (cost >= bestScore) return;
        const bool canChange = reference != Reference::Settled && cycle.count >= 2 * kMinCyclePairs &&
            last >= 3 && cycle.canChange(lag, precision);
        for (int64_t tick = -1; tick < (canChange ? last - 2 : 0); ++tick) {
            const bool changing = tick >= 0;
            if (cost + 2 * changing >= bestScore) break;
            const int64_t pivot = changing ? tick : INT64_MAX;
            if (independent && pivot < anchor.index + static_cast<int64_t>(kMinCyclePairs)) continue;
            const auto clock = cycle.fitClock(pivot, precision);
            if (!clock.period || std::abs(clock.change) > clock.period / 50 ||
                std::abs(clock.period - modePeriodNs()) > modePeriodNs() / 50) continue;

            // Score lost support, including the fraction lost to uncertainty
            // in the first slope. Charge for errors above timestamp rounding
            // on the same scale for every lag.
            const double discount = static_cast<double>(clock.errorNs) / (kCrystalToleranceNs + clock.errorNs);
            double score = cost + 2 * changing + cycle.count * discount;
            if (!early && score >= bestScore) continue;
            for (size_t i = 0; i < cycle.count; ++i) {
                const double excess = std::abs(clock.residual(cycle.spans[i], pivot)) - quantum;
                score += std::clamp(excess / kSpanPrecisionNs, 0., 1.);
            }
            if (!early && score >= bestScore) continue;

            std::array<double, kConfirmationSamples> phases;
            for (size_t i = 0; i < count; ++i) {
                const auto& s = inferredSamples_[i];
                phases[i] = s.timeNs - anchor.timeNs - (s.index - anchor.index) * clock.period -
                    (s.index > pivot ? s.index - pivot : 0) * clock.change;
            }
            if (independent) {
                // A wrap in a single ramp also leaves two straight lines.
                // A settled phase should lie within the earlier jitter band.
                size_t below = 0, above = 0;
                for (size_t i = 0; i < periodic; ++i) {
                    below += phases[i] <= precision;
                    above += phases[i] >= -precision;
                }
                if (std::min(below, above) <= kMaxDisplaced) continue;
            }
            const size_t rejected = displacedSamples(inferredSamples_, phases, lag, periodic, precision);
            // A later clock can also look perfectly clean. If every
            // repeated span could be a displaced sample, require the first
            // estimate to agree to the precision of its window.
            if (independent && repeats <= rejected && std::abs(clock.period - modePeriodNs()) >
                clock.errorNs + quantum / kMinSingleRefreshes) continue;
            // At notification the last timestamp may already belong to
            // the reported mode. One such interval cannot fit a new slope.
            const auto& finalSpan = cycle.spans[cycle.count - 1];
            const bool switched = reportedPeriodNs > 0 && !early && finalSpan.end == last &&
                std::abs(clock.residual(finalSpan, pivot)) > precision;
            const size_t budget = kMaxDisplaced + switched;
            if (rejected > budget || cycle.count < kMinCyclePairs + rejected) continue;
            const size_t support = cycle.count - rejected;
            if (support * 4 < cycle.count * 3) continue;

            // A rejected timestamp loses its remaining support and can
            // spoil the spans on both sides.
            score += rejected * (3 - discount);

            // A single wrap can be spanned by many long lags. Symmetry
            // across a large edge can disambiguate these partial repeats.
            // It must not outweigh direct support from complete cycles.
            size_t edge = pairs;
            auto jump = [&](size_t i) { return std::abs(phases[i] - phases[i - 1]); };
            for (size_t i = pairs + 1; i + pairs <= count; ++i) {
                if (jump(i) > jump(edge)) edge = i;
            }
            const double step = jump(edge);
            size_t centered = 0, original = 0;
            for (size_t i = 0; i < pairs; ++i) {
                const auto& a = inferredSamples_[edge + i];
                const auto& b = inferredSamples_[edge - i - 1];
                centered += std::abs(phases[edge + i] + phases[edge - 1 - i]) <= kSpanPrecisionNs;
                original += std::llabs(a.timeNs + b.timeNs - 2 * inferredOrigin_.timeNs -
                    (a.index + b.index - 2 * inferredOrigin_.index) * modePeriodNs()) <= kSpanPrecisionNs;
            }
            std::sort(phases.begin(), phases.begin() + count);
            const bool wrap = 2 * step >= phases[count - 1 - kMaxDisplaced] - phases[kMaxDisplaced];
            if (wrap && centered <= kMaxDisplaced && original > kMaxDisplaced && support * 2 < count &&
                inferredToleranceNs_ <= 2 * kCrystalToleranceNs) {
                continue;
            } else if (lag * 2 > count && centered <= kMaxDisplaced &&
                       static_cast<int64_t>(lag) != previousCycle_) {
                // A partial cycle overrepresents one end of a ramp. Use
                // distinct phases for the trimmed center of its band.
                size_t distinct = 1;
                for (size_t i = 1; i < count; ++i) {
                    if (phases[i] - phases[distinct - 1] > precision) phases[distinct++] = phases[i];
                }
                if (distinct >= pairs) {
                    score += std::abs(phases[kMaxDisplaced] + phases[distinct - 1 - kMaxDisplaced]) / (2 * precision);
                }
            }
            if (!rejected && std::abs(clock.period - reportedPeriodNs) <= kStepPrecisionNs) corroborated = true;
            if (score < bestScore) {
                best = clock;
                bestScore = score;
                // Without a reliable old phase or direct observations
                // of both slopes, a phase offset can mimic a rate change.
                firstSlopeObserved = !changing || periodic == count || (previousCycle_ && repeats && !rejected) ||
                    pivot >= inferredSamples_[periodic].index + static_cast<int64_t>(kMinCyclePairs);
                complete = lag > 1 && 2 * support > count;
            }
        }
    };
    // The pivot belongs to both clock runs. Initially constrain the
    // earlier run to pass through the phase at the first mode switch.
    const size_t pivot = cleanSuffix(inferredSamples_, count, precision);
    const size_t suffix = count - pivot > kMaxDisplaced
        ? cleanSuffix(inferredSamples_, pivot + 1, precision, &inferredOrigin_) : count;
    for (size_t lag = 1; lag <= kMinVsyncsForPeriod && lag + kMinCyclePairs <= count; ++lag) {
        consider(lag, count);
        if (suffix < count && lag <= suffix) consider(lag, suffix);
    }
    if (!firstSlopeObserved) {
        // Jitter may already have displaced the switch timestamp. Try
        // a separate phase only when the clean run resolves the slope
        // to timestamp precision, with enough pairs on each clock.
        const size_t tail = quantum == precision ? pivot : cleanSuffix(inferredSamples_, count, quantum);
        if (count - tail > kMaxDisplaced) {
            const size_t first = cleanSuffix(inferredSamples_, tail + 1, quantum);
            for (size_t lag = 1; lag <= std::min(tail, kMinVsyncsForPeriod); ++lag) {
                if (count - tail > kMinCyclePairs) consider(lag, tail, Reference::Settled);
                if (tail - first >= kMinCyclePairs && lag <= first) {
                    consider(lag, first, Reference::SettledWithChange);
                }
            }
        }
    }
    // Before even five long spans are available, a single ramp can give
    // an exact but biased slope. An early OS report can break that tie if
    // the original phase lies in the middle quarter of its observed band.
    // Never use this prior over a measured, fully repeating cycle.
    if (early && !complete) {
        auto imbalance = [&](double period) {
            double low = 0, high = 0;
            for (const auto& s : inferredSamples_) {
                const double phase = s.timeNs - inferredOrigin_.timeNs - (s.index - inferredOrigin_.index) * period;
                low = std::min(low, phase);
                high = std::max(high, phase);
            }
            return std::abs(low + high) / std::max(1., high - low);
        };
        const double reported = imbalance(reportedPeriodNs);
        if (reported < .25 && (corroborated || reported < imbalance(best.period ? best.period : modePeriodNs()))) {
            refineInferredPeriod(reportedPeriodNs, kStepPrecisionNs);
            return true;
        }
    }
    if (!best.period) return false;
    refineInferredPeriod(std::llround(best.period), best.errorNs);
    return true;
}

void FramePacer::updateInferredPeriod(int64_t reportedPeriodNs) {
    // Two full cycles disambiguate long ramps even when their phase is
    // offset from the old clock. An earlier OS callback uses what we have.
    constexpr size_t kSegment = kConfirmationRun / 2;
    if (vsyncs_.empty() || vsyncs_.size() > kCycleRun) {
        inferredSamples_.clear();
        return;
    }
    for (size_t i = 1; i < vsyncs_.size(); ++i) {
        if (vsyncs_[i].index - vsyncs_[i - 1].index > 8) break;
        inferredSamples_.push_back({vsyncs_[i].index - vsyncs_.front().index,
                                    vsyncs_[i].timeNs - vsyncs_.front().timeNs});
    }
    const auto initial = std::min(inferredSamples_.size(), kMinSingleRefreshes + kConfirmationRun - 1);
    // A transient can stop or change shape after the first window.
    // Never fit a later settled slope as the original mode clock.
    while (true) {
        if (refineRepeatedPeriod(reportedPeriodNs)) {
            inferredSamples_.clear();
            return;
        }
        if (inferredSamples_.size() == initial) break;
        inferredSamples_.resize(initial);
    }
    if (initial == kMinSingleRefreshes + kConfirmationRun - 1 && vsyncs_.size() >= 2 * kSegment) {
        ClockSamples ticks{}, times{};
        for (size_t i = 0; i < kSegment; ++i) {
            const auto& sample = vsyncs_[kSegment + i];
            ticks[i] = sample.index;
            times[i] = sample.timeNs;
        }
        const auto settled = fitPeriod(ticks, times, kSegment, modePeriodNs(), false);
        // A transient may have ended, leaving a precise line. Check that
        // line against the original phase before accepting a new slope.
        // A second fractional change would project to a different origin.
        const auto& last = inferredSamples_.back();
        const int64_t span = last.index - inferredOrigin_.index;
        const int64_t offset = last.timeNs - inferredOrigin_.timeNs - span * settled.periodNs;
        const bool sameOrigin = std::llabs(offset) <= span * kStepPrecisionNs;
        const bool consistent = std::llabs(settled.periodNs - modePeriodNs()) <=
                                inferredToleranceNs_ + kCrystalToleranceNs;
        if ((settled.errorNs <= kStepPrecisionNs && sameOrigin) ||
            (inferredToleranceNs_ > 2 * kCrystalToleranceNs && settled.errorNs <= kCrystalToleranceNs && consistent)) {
            refineInferredPeriod(settled.periodNs, settled.errorNs);
        } else if (inferredToleranceNs_ > 2 * kCrystalToleranceNs) {
            const auto estimate = estimateNoisyPeriod(inferredSamples_, modePeriodNs());
            if (std::llabs(estimate.periodNs - modePeriodNs()) <= inferredToleranceNs_ &&
                estimate.errorNs + kCrystalToleranceNs < inferredToleranceNs_) {
                refineInferredPeriod(estimate.periodNs, estimate.errorNs);
            }
        }
    }
    inferredSamples_.clear();
}

bool FramePacer::trackVsync(int64_t vsyncNs) {
    bool changed = false;
    const int64_t sinceLastNs = lastVsyncNs_ != 0 ? vsyncNs - lastVsyncNs_ : 0;
    if (sinceLastNs > 0) {
        recentVsyncDeltas_.push_back(sinceLastNs);
        if (recentVsyncDeltas_.size() > kMinVsyncsForPeriod) {
            recentVsyncDeltas_.pop_front();
        }
        // If every interval is within 2% of the same mode, all normalized multiples
        // are one and their rounded mean is also within 2%. The detector must reject
        // this window, so keep its history but skip the sort and fit. Even a small
        // authoritative correction can move the bounds without clearing the history.
        const int64_t mode = modePeriodNs();
        if (deltaModeNs_ != mode) {
            deltaModeNs_ = mode;
            consecutiveInMode_ = 0;
        }
        if (std::llabs(sinceLastNs - mode) <= mode / 50) {
            consecutiveInMode_ = std::min(consecutiveInMode_ + 1, kMinVsyncsForPeriod);
        } else {
            consecutiveInMode_ = 0;
        }
        if (consecutiveInMode_ < kMinVsyncsForPeriod) {
            const int64_t corroborated = detectCorroboratedPeriod(recentVsyncDeltas_, mode);
            if (corroborated > 0) {
                changed = inferVsyncPeriod(corroborated);
            }
        }
    }
    advanceVsyncIndex(vsyncNs);
    // A callback that missed vsyncs or came well off the period starts a refit now
    const bool offPlace = lastVsyncNs_ != 0 && periodNs_ > 0 &&
                          std::llabs(sinceLastNs - periodNs_) * 4 > periodNs_;
    lastVsyncNs_ = vsyncNs;

    vsyncs_.push_back({vsyncIndex_, vsyncNs});
    if (!inferredSamples_.empty() && vsyncs_.size() == kCycleRun) {
        updateInferredPeriod();
    }
    if (vsyncs_.size() > kVsyncWindow) {
        vsyncs_.pop_front();
    }
    // Age pauses with their evidence, even when every callback starts a gap.
    if (!pauses_.empty()) {
        const int64_t oldest = vsyncs_.size() == kVsyncWindow ? vsyncs_.front().timeNs : 0;
        pauses_.erase(std::remove_if(pauses_.begin(), pauses_.end(), [oldest](const Pause& pause) {
            return (!pause.durationNs || pause.resumeNs <= oldest) && !pause.adjustment;
        }), pauses_.end());
        // At most one pause starts per sample. If pending corrections alone
        // overflow the window, the oldest two now shift every sample equally.
        if (pauses_.size() > kVsyncWindow) {
            pauses_[1].adjustment += pauses_.front().adjustment;
            pauses_[1].durationNs = 0;
            pauses_.erase(pauses_.begin());
        }
    }
    if (vsyncs_.size() < kMinVsyncsForPeriod) {
        return changed;
    }
    if (!offPlace && ++vsyncsSinceFit_ < kRefitEveryVsyncs) {
        return changed;
    }
    vsyncsSinceFit_ = 0;

    // Least squares fit of vsync time against vsync index
    const VsyncSample& first = vsyncs_.front();
    double sx = 0, sy = 0, sxx = 0, sxy = 0;
    for (const VsyncSample& v : vsyncs_) {
        const double x = static_cast<double>(v.index - first.index);
        const double y = static_cast<double>(v.timeNs - first.timeNs);
        sx += x;
        sy += y;
        sxx += x * x;
        sxy += x * y;
    }
    const double n = static_cast<double>(vsyncs_.size());
    const double denominator = n * sxx - sx * sx;
    if (denominator <= 0) {
        return changed;
    }
    const int64_t measured = static_cast<int64_t>(std::llround((n * sxy - sx * sy) / denominator));
    // Continuous least-squares refines clock drift and near-rate changes up to 2% cumulative
    // around the last accepted mode period; larger display refresh-rate switches (> 2%) go
    // through detectCorroboratedPeriod() above so scheduler and display-generation state reset.
    const int64_t modeBase = modePeriodNs();
    if (std::llabs(measured - periodNs_) * 50 <= periodNs_ &&
        std::llabs(measured - modeBase) * 50 <= modeBase) {
        periodNs_ = measured;
    }
    return changed;
}

int FramePacer::heldVsyncs() const {
    // FramePacingPolicy.refreshesPerFrame's rule: a whole multiple to within half a hertz per multiple,
    // and nothing held where the screen refreshes when a frame comes or VRR is chosen
    if (adaptiveRefresh_ || periodNs_ <= 0 || streamIntervalNs_ <= 0) {
        return 1;
    }
    const double refreshHz = 1e9 / static_cast<double>(periodNs_);
    const double fps = 1e9 / static_cast<double>(streamIntervalNs_);
    for (int k = 1; k <= kMaxHeldVsyncs; k++) {
        if (std::fabs(refreshHz - fps * k) <= 0.5 * k) {
            return k;
        }
    }
    return 1;
}

size_t FramePacer::maxQueued() const {
    switch (mode_) {
        case PacingMode::MinLatency:
            return 1;
        case PacingMode::Balanced:
            return 2;
        case PacingMode::HostTimed: {
            // Enough to hold every frame inside the buffer we schedule with, plus one slot
            const int64_t held = timeline_.bufferNs() + scheduleDelayNs() + slotPeriodNs();
            const size_t frames = static_cast<size_t>(held / std::max<int64_t>(streamIntervalNs_, 1)) + 2;
            return std::min<size_t>(std::max<size_t>(frames, 2), kMaxQueuedFrames);
        }
        case PacingMode::CapFps:
        case PacingMode::Smoothness:
        default:
            return 4;
    }
}

void FramePacer::setJitterBuffer(JitterBuffer jitterBuffer) {
    if (jitterBuffer == timeline_.jitterBuffer()) {
        return;
    }
    timeline_.setJitterBuffer(jitterBuffer);
    resetPhase();
}


void FramePacer::onFrameArrived(FrameTiming& frame) {
    if (mode_ != PacingMode::HostTimed) {
        frame.targetNs = frame.arrivalNs;
        return;
    }

    if (!timeline_.checkContinuity(frame.hostPtsNs)) {
        deltaCount_ = nextDelta_ = 0;
        lastPtsNs_ = 0;
        resetPhase();
    }

    updateSlot(frame);
    updatePhase(frame);
}

// Adds the frame to the jitter buffer, measured against its host timestamp or, with onLine, its
// place on the schedule carried along the fitted line (measuredPtsNs), and schedules it at
// scheduledPtsNs plus the buffer. Measured against the line itself while scheduled after it, the
// time between them was counted twice.
// Changing what the buffer measures against starts its window over, since the two don't mix.

int FramePacer::onVsync(int64_t vsyncNs, const FrameTiming* frames, size_t count) {
    trackVsync(vsyncNs);
    return chooseFrame(frames, count);
}

int FramePacer::chooseFrame(const FrameTiming* frames, size_t count) {
    const int64_t vsyncNs = lastVsyncNs_;
    int choice = -1;
    switch (mode_) {
        case PacingMode::MinLatency:
            choice = count > 0 ? static_cast<int>(count) - 1 : -1;
            break;

        case PacingMode::Balanced: {
            // Show waiting frames in order at each stream-rate turn, opening each turn at the
            // nearest vsync (`due - period / 2`, matching FramePacingPolicy.isFrameDue) so
            // non-integer ratios (60 fps on 90 Hz, 90 fps on 120 Hz) maintain full stream rate
            // instead of dropping to 45/60 fps, while integer multiples stay evenly spaced and
            // matched-rate arrival pairs never discard the older frame (nightjar#334).
            if (count == 0) {
                break;
            }
            // Preserve the original `>= 0.8 * streamInterval` turn rule for all integer multiples
            // (`heldVsyncs() > 1`, e.g. 60 on 120 Hz, 40 on 120 Hz) and all ratios where
            // `floor(interval / period) * period >= 0.8 * interval` (e.g. 48/50/59/59.94/60 on
            // 60 Hz, 120 on 144 Hz, 60 on 144 Hz). That keeps integer-multiple cadence stable
            // under +/-1 ms jitter and keeps full-rate / headroom ratios drop-free and backlog-free.
            // Use the nearest-vsync fractional grid (`due - period / 2`, matching
            // FramePacingPolicy.isFrameDue) only on non-integer ratios where the original rule
            // drops frames (60 on 90 Hz, 90 on 120 Hz, 90 on 144 Hz, 60 on 100/165 Hz, 45 on 60 Hz).
            const int held = heldVsyncs();
            // Allow 1% of a refresh period as turn tolerance and compare elapsed time rounded to
            // whole refresh periods when `held <= 1`, so Choreographer vsync timestamp jitter at
            // any 1.25x / 2.5x boundary (47.952/59.94, 95/119.88, 131/165, 192/240, 23.976/59.94)
            // never rejects a valid whole-refresh turn or flips regime mid-stream.
            const int64_t turnToleranceNs = (held <= 1 && periodNs_ > 0) ? periodNs_ / 100 : 0;
            const int64_t minTurnNs = streamIntervalNs_ * 8 / 10 - turnToleranceNs;
            const bool needsFractionalGrid =
                held <= 1 && periodNs_ > 0 &&
                (streamIntervalNs_ / periodNs_) * periodNs_ < minTurnNs;
            if (!needsFractionalGrid) {
                nextBalancedDueNs_ = 0;
                const int64_t elapsedNs = vsyncNs - lastPresentVsyncNs_;
                const int64_t roundedElapsedNs =
                    (held <= 1 && periodNs_ > 0 && elapsedNs > 0)
                        ? ((elapsedNs + periodNs_ / 2) / periodNs_) * periodNs_
                        : elapsedNs;
                const bool turnDue =
                    lastPresentVsyncNs_ == 0 ||
                    elapsedNs >= minTurnNs ||
                    roundedElapsedNs >= minTurnNs;
                bool earlyCatchUp = false;
                if (!turnDue && held > 1 && frames[0].arrivalNs > 0) {
                    const int64_t ageNs = vsyncNs - frames[0].arrivalNs;
                    // On integer multiples (e.g. 60.000 fps on 119.88 Hz or post-stall backlog),
                    // take an early turn once bounded hysteresis confirms sustained excess wait
                    // (>= period + 2 ms across kBalancedEarlyTrigger frames without missing the
                    // previous refresh) or when the 2-entry queue is full with a frame >= 1 stream
                    // interval old, leaving +/-1 ms jitter cadence untouched.
                    earlyCatchUp =
                        (balancedEarlyScore_ >= kBalancedEarlyTrigger &&
                         ageNs >= kBalancedEarlySpareNs) ||
                        (count > 1 && ageNs >= streamIntervalNs_);
                }
                if (!turnDue && !earlyCatchUp) {
                    break;
                }
                choice = (streamIntervalNs_ * 10 < periodNs_ * 9 || count >= 3)
                             ? static_cast<int>(count) - 1
                             : 0;
                if (held > 1) {
                    const int64_t waitNs = frames[choice].arrivalNs > 0
                                               ? vsyncNs - frames[choice].arrivalNs
                                               : 0;
                    if (earlyCatchUp || frames[choice].arrivalNs <= 0 || waitNs < periodNs_) {
                        balancedEarlyScore_ = 0;
                    }
                    else if (waitNs >= periodNs_ + kBalancedEarlySpareNs) {
                        balancedEarlyScore_ =
                            std::min(balancedEarlyScore_ + 1, kBalancedEarlyTrigger);
                    }
                    else if (waitNs < periodNs_ + kBalancedEarlyHoldNs) {
                        balancedEarlyScore_ = std::max(balancedEarlyScore_ - 1, 0);
                    }
                }
                else {
                    balancedEarlyScore_ = 0;
                }
                earlySinceNs_ = 0;
                break;
            }

            const bool gridTurnDue =
                nextBalancedDueNs_ == 0 || vsyncNs >= nextBalancedDueNs_ - periodNs_ / 2;
            bool backlogCatchUp = false;
            if (!gridTurnDue) {
                const int64_t ageNs = frames[0].arrivalNs > 0 ? vsyncNs - frames[0].arrivalNs : 0;
                backlogCatchUp =
                    count > 1 && ageNs > 0 && ageNs + periodNs_ / 2 >= streamIntervalNs_;
                if (!backlogCatchUp) {
                    break;
                }
            }
            choice = (streamIntervalNs_ * 10 < periodNs_ * 9 || count >= 3)
                         ? static_cast<int>(count) - 1
                         : 0;
            balancedEarlyScore_ = 0;
            earlySinceNs_ = 0;
            if (backlogCatchUp || nextBalancedDueNs_ == 0) {
                nextBalancedDueNs_ = vsyncNs + streamIntervalNs_;
            }
            else if (vsyncNs - nextBalancedDueNs_ <= streamIntervalNs_ + periodNs_) {
                // Keep the unquantized fractional grid across transient single-turn delays, and
                // smoothly trim excess grid lag (`due - arrival > period / 2`, immune to the
                // +/-period/2 refresh quantization ripple) so post-stall phase shifts converge
                // back to zero-backlog latency without disturbing steady cadence.
                int64_t trimNs = 0;
                if (frames[choice].arrivalNs > 0) {
                    const int64_t excessNs =
                        (nextBalancedDueNs_ - frames[choice].arrivalNs) - periodNs_ / 2;
                    if (excessNs > 0) {
                        trimNs = std::min(excessNs / 4, periodNs_ / 8);
                    }
                }
                nextBalancedDueNs_ += streamIntervalNs_ - trimNs;
            }
            else {
                // Multi-frame stall: re-anchor to this vsync, allowing one bounded catch-up
                // turn if another frame is already queued behind the one we just showed.
                nextBalancedDueNs_ = (count > static_cast<size_t>(choice) + 1)
                                         ? vsyncNs
                                         : (vsyncNs + streamIntervalNs_);
            }
            break;
        }

        case PacingMode::CapFps:
        case PacingMode::Smoothness: {
            // Every frame in order, one a vsync. On a refresh 2 to 4 times the stream's rate (60 fps
            // on 120 Hz) a frame then went up at the next vsync after it came, so jitter left one up
            // for a vsync and the next for three, and no frame waited to cover it. There frames go up
            // no more often than the stream's rate, as in Balanced: an early one waits for its turn,
            // and frames that come in time stay the same number of vsyncs.
            if (count == 0) {
                break;
            }
            const int held = heldVsyncs();
            if (held <= 1) {
                earlySinceNs_ = 0;
                // Drop genuinely stale frames only when at least two newer frames are
                // already waiting (desktop Pacer::take_due's stale_frame_us is
                // max(streamInterval, period) + 2 ms, but there a second waiting frame is
                // a real backlog; at matched Android rates two waiting is routine phase,
                // and dropping on one newer frame judders, nightjar#334), so a transient
                // burst or stall on 1:1 or non-multiple displays never locks multiple
                // frames of permanent backlog.
                const int64_t staleNs = std::max(streamIntervalNs_, periodNs_) + 2'000'000;
                choice = 0;
                while (static_cast<size_t>(choice) + 2 < count && frames[choice].arrivalNs > 0 &&
                       vsyncNs - frames[choice].arrivalNs > staleNs) {
                    choice++;
                }
                break;
            }
            const int64_t turnNs = streamIntervalNs_ * 8 / 10;
            const int64_t sinceLastNs = vsyncNs - lastPresentVsyncNs_;
            if (sinceLastNs < turnNs) {
                // A host whose clock runs a little ahead of the screen (60.000 fps on 119.88 Hz) brings
                // each frame a little earlier for its turn than the one before. As MediaCodec's turns do
                // (FramePacingPolicy.earlyForTurn), once frames have waited more than a vsync at their
                // turn for kEarlyForNs in a row, the oldest goes up at the vsync before its turn, which
                // leaves the frame before it up a vsync short, and the turns count from there. That
                // takes back a vsync every two seconds at most, about 4 ms a second at 120 Hz.
                const bool earlyTurn = sinceLastNs >= turnNs - periodNs_ && earlySinceNs_ != 0 &&
                                       vsyncNs - earlySinceNs_ >= kEarlyForNs && frames[0].arrivalNs > 0 &&
                                       vsyncNs - frames[0].arrivalNs >= kEarlySpareNs;
                // Nor does a frame wait more than held vsyncs past the first one it is there for, as
                // MediaCodec's frames wait at most a stream frame past the first refresh they can make
                // (FramePacingPolicy.heldTargetNs with everyFrame); of several that have, the newest goes
                // up, as there, rather than each a vsync after the last. A host further ahead than those
                // moves take back (60.000 fps on 119.1 Hz) brings each frame that old before its turn, and
                // it goes up then, a vsync early: before, the frames backed up until one gave way, 24 in
                // two minutes there. The early turns' timer runs on through this, as MediaCodec's does
                // through its limit: there this fires every 1.1-1.8 s, and clearing the timer kept the
                // early turns from ever firing, so frames waited 20.7 ms on average instead of 17-18.
                const int64_t longestNs = held * periodNs_;
                if (frames[0].arrivalNs > 0 && vsyncNs - frames[0].arrivalNs > longestNs) {
                    choice = 0;
                    while (static_cast<size_t>(choice) + 1 < count && frames[choice + 1].arrivalNs > 0 &&
                           vsyncNs - frames[choice + 1].arrivalNs > longestNs) {
                        choice++;
                    }
                }
                else if (earlyTurn) {
                    choice = 0;
                    earlySinceNs_ = 0;
                }
                break;
            }
            // At its turn the oldest frame goes up. Only when the one behind it is more than a stream
            // frame old too does it give way to it: two or more frames have backed up (a burst or a
            // stall), and the desktop likewise drops a picture more than a frame old once a newer one
            // is due (present::Pacer::take_due). One frame a turn never caught up: a burst kept its
            // backlog for good, and 60.000 fps on 119.88 Hz added a frame every 17 s until the queue
            // overflowed. Skipping any frame more than a stream frame old with a newer one behind it
            // dropped one every 17 s there instead, and steadily with frames up to 8 ms either side of
            // their time, which often come that old with the next one there.
            choice = 0;
            while (static_cast<size_t>(choice) + 1 < count && frames[choice + 1].arrivalNs > 0 &&
                   vsyncNs - frames[choice + 1].arrivalNs > streamIntervalNs_) {
                choice++;
            }
            if (frames[choice].arrivalNs <= 0 || vsyncNs - frames[choice].arrivalNs < periodNs_ + kEarlySpareNs) {
                earlySinceNs_ = 0;
            }
            else if (earlySinceNs_ == 0) {
                earlySinceNs_ = vsyncNs;
            }
            break;
        }

        case PacingMode::HostTimed: {
            if (count == 0) {
                break;
            }

            // Never present a newer frame directly from onVsync() while an earlier frame is
            // already committed ahead for a later refresh (e.g. after a live FPS increase resets
            // slot cadence while a lower-rate frame is still pending for a future refresh).
            if (lastPresentVsyncNs_ != 0 && vsyncNs < lastPresentVsyncNs_ - periodNs_ / 2) {
                break;
            }

            // Frames presented ahead are only shown from here when they can't be. A frame that
            // waited because its vsync was too far off to commit to (often one moved to the
            // next slot, see plannedVsyncNs()) can be committed now, and the caller does that
            // right after this, for the vsync planned for it. Shown from here, it went out a
            // vsync late: on a Pixel 10 Pro at 60 Hz, half of the frames held on screen an
            // extra vsync came right before one of these.
            if (presentAhead_ && frameVsyncNs(frames[0], true) != 0) {
                break;
            }

            const int64_t tolerance = periodNs_ / 4;
            int newestDue = -1;
            for (size_t i = 0; i < count; i++) {
                if (frames[i].targetNs + shiftNs_ + presentGuardNs() <= vsyncNs) {
                    newestDue = static_cast<int>(i);
                }
            }

            // Whether a new frame would normally be shown at this vsync, and whether the slot
            // before this one should have had one but didn't
            const int64_t sinceLast = vsyncNs - lastPresentVsyncNs_;
            const bool frameExpected = sinceLast * 2 >= (2 * slotVsyncs_ - 1) * periodNs_;
            const bool missedLastSlot = sinceLast * 2 >= (2 * slotVsyncs_ + 1) * periodNs_;

            if (phaseLocked_ && slotVsyncs_ > 1 && (vsyncIndex_ - slotParity_) % slotVsyncs_ != 0) {
                // Between slot vsyncs, frames wait for the next one, unless the frame on screen
                // has already had a full slot. That happens after a late frame, or when the
                // slot vsyncs just moved and the first new one has already passed; waiting for
                // the one after would hold this frame a whole extra slot and then skip one.
                // The oldest due frame keeps the sequence unbroken; any backlog is caught up
                // at the next slot vsync.
                if (frameExpected && newestDue >= 0) {
                    choice = 0;
                }
                break;
            }

            if (newestDue < 0) {
                // Nothing is due yet. If the oldest frame is only just short of due and the
                // stream is otherwise one frame per slot, show it now rather than repeat the
                // last frame here and have two frames due at the next vsync.
                if (!presentAhead_ && frameExpected && frames[0].targetNs + shiftNs_ <= vsyncNs + tolerance) {
                    choice = 0;
                }
            }
            else if (timeline_.jitterBuffer() == JitterBuffer::Instant) {
                // The newest frame, at the slot after the last one shown (see frameVsyncNs())
                if (slotVsyncs_ == 1 || lastPresentVsyncNs_ == 0 || frameExpected) {
                    choice = newestDue;
                }
            }
            else {
                choice = newestDue;

                // Two or more frames are due after a slot went empty. If the newest is only
                // barely due, show the one before it and leave the newest for the next vsync,
                // which gets the stream back to one frame per slot without skipping one.
                if (!presentAhead_ && newestDue >= 1 && missedLastSlot &&
                        frames[newestDue].targetNs + shiftNs_ > vsyncNs - tolerance) {
                    choice = newestDue - 1;
                }
            }
            break;
        }
    }

    if (choice >= 0) {
        framesSkipped_ += static_cast<uint64_t>(choice);
        lastPresentVsyncNs_ = std::max(lastPresentVsyncNs_, vsyncNs);
    }
    return choice;
}

int64_t FramePacer::frameVsyncNs(const FrameTiming& frame, bool committable) const {
    if (mode_ != PacingMode::HostTimed || lastVsyncNs_ == 0) {
        return 0;
    }

    // The first vsync after the last one seen that the frame is due at, as onVsync() would
    // find it. A frame already due (it arrived late) goes to the next vsync.
    const int64_t due = frame.targetNs + shiftNs_ + presentGuardNs();
    int64_t ahead = 1;
    if (due > lastVsyncNs_ + periodNs_) {
        ahead = (due - lastVsyncNs_ + periodNs_ - 1) / periodNs_;
    }
    int64_t index = vsyncIndex_ + ahead;

    // Locked to slots: only slot vsyncs, unless the frame on screen by then will have had a
    // full slot (the catch-up onVsync() allows between slot vsyncs)
    if (phaseLocked_ && slotVsyncs_ > 1) {
        while (((index - slotParity_) % slotVsyncs_ + slotVsyncs_) % slotVsyncs_ != 0) {
            const int64_t vsync = lastVsyncNs_ + (index - vsyncIndex_) * periodNs_;
            if ((vsync - lastPresentVsyncNs_) * 2 >= (2 * slotVsyncs_ - 1) * periodNs_) {
                break;
            }
            index++;
        }
    }

    const bool instant = timeline_.jitterBuffer() == JitterBuffer::Instant;
    if (instant) {
        // Instant, with a frame every few vsyncs: the slot after the last frame shown, as the
        // stream's cadence has it, rather than whichever vsync the frame could make (Nightjar's
        // balanced pacing, and Moonlight's before it, show the newest frame at each such vsync).
        // Shown as soon as they could be, frames whose arrival sits near a vsync swap between
        // that vsync and the next, holding one for a vsync and the next for three. A frame
        // later than the slot goes to the vsync it can make, and frames that could all have
        // made the vsync before the slot go there (instantEarlyFrames_), so the slots follow
        // the frames a vsync at a time. With a frame a vsync, a frame for the same vsync as the
        // last replaces it: the newest is shown.
        if (slotVsyncs_ > 1 && lastPresentVsyncNs_ != 0) {
            const int64_t nextSlotIndex = vsyncIndexAt(lastPresentVsyncNs_ + slotVsyncs_ * periodNs_);
            const int64_t earliest = nextSlotIndex - (instantEarlyFrames_ >= kInstantEarlyFrames ? 1 : 0);
            index = std::max(index, earliest);
        }
    }

    // Unless the frames are locked to slots (whose schedule is already smooth), a frame whose
    // due time is right at a vsync would flip between that vsync and the next with the
    // slightest jitter: one frame replacing another at a vsync, then a vsync without a new frame.
    // Keep one frame per slot through that jitter; only a frame well off the slot moves.
    if (lastPresentVsyncNs_ != 0 && !instant && !(phaseLocked_ && slotVsyncs_ > 1)) {
        const int64_t tolerance = periodNs_ / 4;
        const int64_t planned = lastVsyncNs_ + (index - vsyncIndex_) * periodNs_;
        // The slot after the last frame committed, if it hasn't passed
        const int64_t nextSlot = lastPresentVsyncNs_ + slotVsyncs_ * periodNs_;
        const int64_t nextSlotIndex = vsyncIndex_ + (nextSlot - lastVsyncNs_ + periodNs_ / 2) / periodNs_;
        if (nextSlot > lastVsyncNs_ + periodNs_ / 2) {
            if (planned <= lastPresentVsyncNs_ + periodNs_ / 2 && due > lastPresentVsyncNs_ - tolerance) {
                // Only just due at the vsync the last frame was committed to: the next slot
                // rather than replacing that frame
                index = nextSlotIndex;
            }
            else if (planned >= nextSlot + periodNs_ / 2 && due <= nextSlot + tolerance) {
                // Only just short of the next slot: that slot rather than leaving it empty
                index = nextSlotIndex;
            }
        }
    }

    // Not further ahead than presentAheadVsyncs(). A frame due later is presented at the vsync
    // that brings its own within that, still that far early.
    if (committable && index - vsyncIndex_ > presentAheadVsyncs()) {
        return 0;
    }

    const int64_t vsync = lastVsyncNs_ + (index - vsyncIndex_) * periodNs_;
    if (vsync < lastPresentVsyncNs_ - periodNs_ / 2) {
        return 0;
    }
    // The same vsync as the last frame committed: that one arrived late and was put on the
    // next vsync, which is this frame's own. Two images asking for the same vsync, the
    // compositor shows the newer one, so this frame replaces it. Leaving this frame to its
    // vsync instead would present it with no time to spare, and it could miss the vsync too.
    return vsync;
}

void FramePacer::onPresentedAhead(int64_t vsyncNs) {
    // Replacing the frame committed to the same vsync (see plannedVsyncNs()): the compositor
    // shows only this one
    if (lastPresentVsyncNs_ != 0 && vsyncNs <= lastPresentVsyncNs_ + periodNs_ / 2) {
        framesSkipped_++;
    }
    // Instant: the slots moved a vsync sooner (frameVsyncNs()), so frames start counting again
    if (lastPresentVsyncNs_ != 0 && vsyncNs < lastPresentVsyncNs_ + slotVsyncs_ * periodNs_ - periodNs_ / 2) {
        instantEarlyFrames_ = 0;
    }
    lastPresentVsyncNs_ = vsyncNs;
}

void FramePacer::onPresentedImmediately(int64_t nowNs) {
    lastPresentVsyncNs_ = nowNs;
    nextBalancedDueNs_ = 0;
    balancedEarlyScore_ = 0;
}

void FramePacer::addReadyCost(int64_t costNs) {
    readyCosts_.push_back(costNs);
    if (readyCosts_.size() > kPartialReadySamples) {
        readyCosts_.pop_front();
    }
}

bool FramePacer::partialDeadlineOffsetNs(const FrameTiming& frame, int64_t* offsetNs, int64_t* readyByNs,
                                         int64_t* readyCostNs) const {
    // Not through the warm-up: with no buffer then, nearly every frame would be cut
    if (mode_ != PacingMode::HostTimed || !timeline_.warmedUp() || readyCosts_.size() < kPartialMinReadySamples) {
        return false;
    }

    std::vector<int64_t>& costs = costScratch_;
    costs.assign(readyCosts_.begin(), readyCosts_.end());
    const auto percentile = costs.begin() + (costs.size() - 1) * kPartialReadyPercentile / 100;
    std::nth_element(costs.begin(), percentile, costs.end());

    // When the frame must be ready by to be shown on time. Presented ahead, that's the guard
    // before the vsync it's planned for, which can be most of a vsync after it's due (more with
    // several vsyncs a frame). Otherwise, it's when it's due. The frames after this one are
    // taken to have as long after their host timestamps as this one does.
    int64_t readyBy = frame.targetNs + shiftNs_;
    if (presentAhead_) {
        // Its vsync even if that's too far off to commit the frame to yet, as for a frame
        // that arrived early
        const int64_t vsyncNs = frameVsyncNs(frame, false);
        if (vsyncNs != 0) {
            readyBy = std::max(readyBy, vsyncNs - presentGuardNs());
        }
    }
    *offsetNs = readyBy - frame.hostPtsNs - *percentile;
    if (readyByNs) {
        *readyByNs = readyBy;
    }
    if (readyCostNs) {
        *readyCostNs = *percentile;
    }
    return true;
}


}  // namespace vkr

// Host unit tests (client/app/src/test/native/vulkan_frame_pacer_test.cpp) compile by
// #include'ing frame_pacer.cpp directly as a single translation unit. Android.mk defines
// VKR_FRAME_PACER_SEPARATE_TUS when compiling the split translation units separately.
#ifndef VKR_FRAME_PACER_SEPARATE_TUS
#include "frame_pacer_timeline.cpp"
#include "frame_pacer_phase.cpp"
#endif
