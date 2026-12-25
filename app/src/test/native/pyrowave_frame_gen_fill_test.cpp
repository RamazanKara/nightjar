#undef NDEBUG
#include "../../main/jni/pyrowave-renderer/frame_gen_fill.h"

#include <cassert>

namespace {

constexpr int64_t kMs = 1'000'000;
constexpr int64_t kPeriod = 8'333'333;
constexpr int64_t kLead = 3 * kMs;
constexpr int64_t kShown = 1'000 * kMs;
constexpr int64_t kLater = kShown + 1'000 * kMs;  // no real picture is near

// 60 fps on 120 Hz: one refresh between two pictures, handed over as early as a real one
void takesTheNextRefresh() {
    const PyroWaveFill fill = pyroNextFill(kShown, kPeriod, kLead, kShown - 2 * kMs, kLater);
    assert(fill.shownNs == kShown + kPeriod);
    assert(fill.wakeNs == fill.shownNs - kLead - kPyroWaveFillRecordNs);
    assert(fill.desiredNs == fill.shownNs - kPeriod / 2);
    assert(fill.waitNs == 0);
}

// 60 fps on 120 Hz: the second refresh is the next real picture's until that can't be handed over for it any more
void leavesTheNextRealPictureItsRefresh() {
    const int64_t nextReal = kShown + 2 * kPeriod - kMs;
    assert(pyroNextFill(kShown, kPeriod, kLead, kShown, nextReal).waitNs == 0);
    const PyroWaveFill fill = pyroNextFill(kShown + kPeriod, kPeriod, kLead, kShown + kPeriod - kLead, nextReal);
    assert(fill.shownNs == kShown + 2 * kPeriod);
    assert(fill.wakeNs == fill.shownNs - kLead - kPyroWaveFillRecordNs);
    assert(fill.waitNs == fill.shownNs - kLead);
}

// One that can't be reached any more is left out, not shown late
void skipsWhatItCannotReach() {
    const int64_t now = kShown + kPeriod - kLead + 1;
    assert(pyroNextFill(kShown, kPeriod, kLead, now, kLater).shownNs == kShown + 2 * kPeriod);
    // Exactly in time still counts
    assert(pyroNextFill(kShown, kPeriod, kLead, now - 1, kLater).shownNs == kShown + kPeriod);
    assert(pyroNextFill(kShown, kPeriod, kLead, kShown + 10 * kPeriod, kLater).shownNs == kShown + 11 * kPeriod);
}

void knowsNothingWithoutAPicture() {
    assert(pyroNextFill(0, kPeriod, kLead, kShown, kLater).shownNs == 0);
    assert(pyroNextVrrFill(0, 0, 2 * kPeriod, kPeriod, 6 * kPeriod, kLead, kShown).shownNs == 0);
}

// Real VRR: evenly between two pictures, and the display is free when the next one comes
void dividesTheTimeOnARealVrrDisplay() {
    const int64_t typical = 33'333'333;
    const int64_t settle = 3 * typical;
    int64_t last = kShown;
    int64_t now = kShown;
    for (int part = 1; part < 3; ++part) {
        const PyroWaveFill fill = pyroNextVrrFill(kShown, last, typical, kPeriod, settle, kLead, now);
        assert(fill.shownNs == kShown + typical * part / 3);
        // Free again when the next one comes a twentieth sooner
        assert(fill.shownNs + kPeriod <= kShown + typical * 19 / 20);
        last = fill.shownNs;
        now = fill.shownNs - kLead;
    }
    // The next picture's own time gets none; one that never comes gives the real picture back
    const PyroWaveFill end = pyroNextVrrFill(kShown, last, typical, kPeriod, settle, kLead, now);
    assert(end.shownNs > kShown + settle);
    assert(pyroNextVrrFill(kShown, end.shownNs, typical, kPeriod, settle, kLead, end.shownNs).shownNs == 0);
}

// 90 fps on a 120 Hz VRR screen: any predicted picture would keep the next real one waiting. Only one the PC
// sent again was moved on, and gives way to the real one when nothing follows.
void leavesARealVrrDisplayWithoutRoomAlone() {
    assert(pyroNextVrrFill(kShown, kShown, 11'111'111, kPeriod, 33 * kMs, kLead, kShown).shownNs == kShown + 33 * kMs + kPeriod);
}

// 60 fps: on a 120 Hz VRR screen one between would end just when the next real one is due, and hold up any that
// comes sooner. On 144 Hz there is room.
void halfTheTopRateHasNoRoom() {
    constexpr int64_t kTypical = 16'666'667;
    assert(pyroVrrParts(kTypical, kPeriod) < 2);
    assert(pyroNextVrrFill(kShown, kShown, kTypical, kPeriod, 50 * kMs, kLead, kShown).shownNs == kShown + 50 * kMs + kPeriod);
    assert(pyroVrrParts(kTypical, 6'944'444) == 2);
    assert(pyroNextVrrFill(kShown, kShown, kTypical, 6'944'444, 50 * kMs, kLead, kShown).shownNs == kShown + kTypical / 2);
    assert(pyroVrrParts(0, kPeriod) == 0 && pyroVrrParts(kTypical, 0) == 0);
}

}  // namespace

int main() {
    takesTheNextRefresh();
    leavesTheNextRealPictureItsRefresh();
    skipsWhatItCannotReach();
    knowsNothingWithoutAPicture();
    dividesTheTimeOnARealVrrDisplay();
    leavesARealVrrDisplayWithoutRoomAlone();
    halfTheTopRateHasNoRoom();
}
