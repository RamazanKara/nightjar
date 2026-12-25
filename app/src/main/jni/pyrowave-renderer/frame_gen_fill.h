#pragma once

#include <cstdint>

// When a predicted picture between two of the PC's is drawn (docs/designs/42-frame-generation.md),
// with paced presents. Free of Vulkan types for the host tests.
struct PyroWaveFill {
    int64_t shownNs = 0;    // the refresh it is for, 0 for none
    int64_t wakeNs = 0;     // when its draw starts
    int64_t desiredNs = 0;  // what its present asks for
    int64_t waitNs = 0;     // until when it waits for a real picture that is being decoded, 0 for not at all
};

// Recording and submitting a draw, ahead of the time it has to be handed over.
constexpr int64_t kPyroWaveFillRecordNs = 700'000;

// The next refresh after `lastNs`, which has a picture, that a draw begun at `nowNs` still
// reaches; handed over the compositor's `leadNs` before it, as a real picture is. The pacer wants
// the next real picture at `nextRealNs`: a refresh from then on is that one's as long as it can still
// be handed over for it. A draw begun shortly before would hold the GPU, and the real one came late.
inline PyroWaveFill pyroNextFill(int64_t lastNs, int64_t periodNs, int64_t leadNs, int64_t nowNs, int64_t nextRealNs) {
    if (lastNs <= 0 || periodNs <= 0) return {};
    int64_t shownNs = lastNs + periodNs;
    const int64_t lateNs = nowNs + leadNs - shownNs;
    if (lateNs > 0) shownNs += (lateNs + periodNs - 1) / periodNs * periodNs;
    return {shownNs, shownNs - leadNs - kPyroWaveFillRecordNs, shownNs - periodNs / 2,
            shownNs >= nextRealNs ? shownNs - leadNs : 0};
}

// How many parts of `typicalNs` between two pictures a Real VRR display has refreshes for. One that
// has only just started keeps the next real picture waiting: it may come a twentieth sooner than
// usual, and a little is left free before it (Screen::has_room() on the desktop). So at exactly
// half the display's top rate there is no room for a predicted one.
inline int64_t pyroVrrParts(int64_t typicalNs, int64_t shortestNs) {
    if (typicalNs <= 0 || shortestNs <= 0) return 0;
    return (typicalNs * 19 / 20 - 300'000) / shortestNs;
}

// With the PC's frame times (Real VRR) the display refreshes when a picture comes, no sooner than
// `shortestNs` after the last: predicted ones divide the time to the next real one evenly, and the
// last leaves the display free for it, none where there is no room for one. `pictureNs` is when the
// newest real picture is shown, `typicalNs` the usual time between two, `settleNs` after how long
// the real one is drawn again.
inline PyroWaveFill pyroNextVrrFill(int64_t pictureNs, int64_t lastNs, int64_t typicalNs, int64_t shortestNs,
                                    int64_t settleNs, int64_t leadNs, int64_t nowNs) {
    if (pictureNs <= 0 || typicalNs <= 0 || shortestNs <= 0) return {};
    const int64_t parts = pyroVrrParts(typicalNs, shortestNs);
    for (int64_t part = 1; part < parts; ++part) {
        const int64_t shownNs = pictureNs + typicalNs * part / parts;
        if (shownNs <= lastNs + shortestNs / 2 || shownNs - leadNs < nowNs) continue;
        return {shownNs, shownNs - leadNs - kPyroWaveFillRecordNs, shownNs};
    }
    // No picture came: back to the real one
    const int64_t shownNs = pictureNs + settleNs + shortestNs;
    if (shownNs <= lastNs) return {};
    const int64_t reached = shownNs - leadNs < nowNs ? nowNs + leadNs : shownNs;
    return {reached, reached - leadNs - kPyroWaveFillRecordNs, reached};
}
