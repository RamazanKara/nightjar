#include <cassert>
#include <cstdint>
#include <cstring>
#include <vector>
#include "../../main/jni/frame_warp_mask.h"
#include "../../main/jni/vulkan/frame_warp_v2_pc.h"

namespace {

// The host side of FrameWarpApi::mask as frame_warp.rs answers it: a generation (-1 for none) and
// the cells, copied only into room enough for them.
struct FakeHost {
    int32_t generation = -1;
    uint32_t width = 0;
    uint32_t height = 0;
    std::vector<uint8_t> cells;
    int calls = 0;
};

FakeHost host;

int64_t fakeFrameForPts(int64_t) { return -1; }

int32_t fakeWarp(int64_t, float *out) {
    if (out != nullptr) {
        frameWarpStill(out);
    }
    return FRAME_WARP_INACTIVE;
}

int32_t fakeMask(int32_t known, uint32_t *width, uint32_t *height, uint8_t *cells, size_t capacity) {
    ++host.calls;
    if (host.generation < 0) {
        return known < 0 ? FRAME_WARP_MASK_UNCHANGED : FRAME_WARP_MASK_CLEARED;
    }
    if (known == host.generation) {
        return FRAME_WARP_MASK_UNCHANGED;
    }
    *width = host.width;
    *height = host.height;
    const size_t size = static_cast<size_t>(host.width) * host.height;
    if (cells == nullptr || capacity < size) {
        return FRAME_WARP_MASK_TOO_SMALL;
    }
    std::memcpy(cells, host.cells.data(), size);
    return host.generation;
}

uint32_t fakeInputSeq = 0;
int32_t fakeStick = 0;
int32_t fakeLeadsValue = 0;

uint32_t fakeInput() { return fakeInputSeq; }

int32_t fakeStickDeflected() { return fakeStick; }

int32_t fakeLeads() { return fakeLeadsValue; }

const FrameWarpApi api = {FRAME_WARP_API_VERSION, fakeFrameForPts, fakeWarp, fakeMask, fakeWarp,
                          fakeInput, fakeStickDeflected, fakeLeads};

void sendMask(int32_t generation, uint32_t width, uint32_t height, uint8_t fill) {
    host.generation = generation;
    host.width = width;
    host.height = height;
    host.cells.assign(static_cast<size_t>(width) * height, fill);
}

void startsEmptyAndStaysSoWithoutAMask() {
    host = FakeHost();
    FrameWarpCells cells;
    assert(!cells.any());
    assert(cells.generation == FrameWarpCells::kEmpty);
    assert(!cells.poll(&api));
    assert(!cells.any());
    assert(host.calls == 1);
}

void growsToTheMaskAndTakesIt() {
    host = FakeHost();
    FrameWarpCells cells;
    sendMask(4, 3, 2, 255);
    // The first ask has no room: the size comes back, the cells grow and the second ask fills them
    assert(cells.poll(&api));
    assert(host.calls == 2);
    assert(cells.any());
    assert(cells.generation == 4 && cells.width == 3 && cells.height == 2);
    assert(cells.cells.size() == 6);
    for (uint8_t cell : cells.cells) {
        assert(cell == 255);
    }

    // The same generation again: one ask, nothing changes
    assert(!cells.poll(&api));
    assert(host.calls == 3);
    assert(cells.generation == 4);

    // A smaller newer mask fits the cells already there: one ask
    sendMask(5, 2, 2, 0);
    assert(cells.poll(&api));
    assert(host.calls == 4);
    assert(cells.generation == 5 && cells.width == 2 && cells.height == 2);
    assert(cells.cells[0] == 0 && cells.cells[3] == 0);
}

void clearsWhenTheHostDropsTheMask() {
    host = FakeHost();
    FrameWarpCells cells;
    sendMask(7, 2, 1, 255);
    assert(cells.poll(&api));
    host.generation = -1;
    assert(cells.poll(&api));
    assert(!cells.any());
    assert(cells.generation == FrameWarpCells::kEmpty && cells.width == 0 && cells.height == 0);
    // Already empty: nothing changed
    assert(!cells.poll(&api));
}

void refusesAMaskLargerThanAnyTheHostSends() {
    host = FakeHost();
    FrameWarpCells cells;
    host.generation = 2;
    host.width = FrameWarpCells::kMaxSide + 1;
    host.height = 1;
    assert(!cells.poll(&api));
    assert(!cells.any());
    assert(cells.cells.empty());
    assert(host.calls == 1);
}

void redrawsOnlyAfterAQuarterPixel() {
    assert(!frameWarpMoved(0.0f, 0.0f, 0.0f, 0.0f));
    assert(!frameWarpMoved(1.0f, -2.0f, 1.2f, -2.0f));
    assert(frameWarpMoved(1.0f, -2.0f, 1.25f, -2.0f));
    assert(frameWarpMoved(0.0f, 0.0f, 0.0f, -0.3f));
    // Diagonal: 0.2 across and 0.2 down is 0.28 pixels
    assert(frameWarpMoved(0.0f, 0.0f, 0.2f, 0.2f));
    assert(!frameWarpMoved(0.0f, 0.0f, 0.15f, 0.15f));
    // Pure in-plane roll / off-diagonal homography cross terms (h01, h10) trigger redraws too
    assert(!frameWarpMoved(0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 5e-5f, 0.0f));
    assert(frameWarpMoved(0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 1e-4f, 0.0f));
    assert(frameWarpMoved(0.0f, 0.0f, -0.02f, 0.05f, 0.0f, 0.0f, 0.0f, 0.0f));
}

void looksAgainOnlyWhileLockedAndSomethingMoves() {
    FrameWarpDrawn drawn;
    fakeInputSeq = 10;
    fakeStick = 0;
    // Nothing drawn yet, or drawn as it is (unlocked): no refresh looks, whatever is sent
    assert(!drawn.mayMove(&api));
    float still[FRAME_WARP_FLOATS];
    frameWarpStill(still);
    drawn.note(FRAME_WARP_INACTIVE, still, 10, false);
    fakeInputSeq = 11;
    fakeStick = 1;
    assert(!drawn.mayMove(&api));

    // Locked, at rest: only new input or a deflected stick
    fakeStick = 0;
    drawn.note(FRAME_WARP_NO_MASK, still, 11, true);
    assert(drawn.active);
    assert(!drawn.mayMove(&api));
    fakeInputSeq = 12;
    assert(drawn.mayMove(&api));
    fakeInputSeq = 11;
    fakeStick = 1;
    assert(drawn.mayMove(&api));
    fakeStick = 0;

    // A shift on screen can still move (the turn in flight, a fade out)
    const float turning[FRAME_WARP_FLOATS] = {0.01f, 0.0f, 19.2f, 0.0f, 0.02f, 0.0f, 1.0f, 1.0002f};
    drawn.note(3, turning, 11, true);
    assert(drawn.px[0] == 19.2f && drawn.px[1] == 0.0f);
    assert(drawn.mayMove(&api));
    assert(!drawn.moved(true, turning));
    float stopped[FRAME_WARP_FLOATS];
    std::memcpy(stopped, turning, sizeof(stopped));
    stopped[7] = 1.0f;
    assert(drawn.moved(true, stopped)); // Same centre, stopped along a vertical scan.
    drawn.note(3, stopped, 11, true);
    stopped[6] = 1.002f;
    assert(drawn.moved(true, stopped)); // The panel turned sideways.

    // Pure roll / off-diagonal homography cross terms (out[10], out[11]) also keep redraws active
    const float rolling[FRAME_WARP_FLOATS] = {0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f,
                                              1.0f, 1.0f, 0.35f, 2.0f, -0.02f, 0.05f};
    drawn.note(FRAME_WARP_NO_MASK, rolling, 11, true);
    assert(drawn.px[0] == 0.0f && drawn.px[1] == 0.0f);
    assert(drawn.cross[0] == -0.02f && drawn.cross[1] == 0.05f);
    assert(drawn.mayMove(&api));

    // An inactive draw keeps no shift or cross terms
    drawn.note(FRAME_WARP_INACTIVE, rolling, 11, false);
    assert(!drawn.active && drawn.px[0] == 0.0f && drawn.cross[0] == 0.0f && drawn.cross[1] == 0.0f);
}

void aPictureDrawnAsItIsHasNoShiftAndAFlatPicturesLens() {
    // One float more than warp() writes: nothing past FRAME_WARP_FLOATS is touched
    float out[FRAME_WARP_FLOATS + 1];
    for (float &value : out) {
        value = 7.0f;
    }
    frameWarpStill(out);
    // The shift as fractions and in pixels, the lens terms k and n, then a row of zeros
    const float expected[FRAME_WARP_FLOATS] = {0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f,
                                               1.0f, 1.0f, 0.0f, 0.0f, 0.0f, 0.0f};
    assert(FRAME_WARP_FLOATS == 12);
    assert(std::memcmp(out, expected, sizeof(expected)) == 0);
    assert(out[FRAME_WARP_FLOATS] == 7.0f);
    // The fake host answers as frame_warp.rs does without a stream
    float answered[FRAME_WARP_FLOATS];
    for (float &value : answered) {
        value = 7.0f;
    }
    assert(api.warp(3, answered) == FRAME_WARP_INACTIVE);
    assert(std::memcmp(answered, expected, sizeof(expected)) == 0);
    assert(api.version == 5);
}

void theShaderRowIsTheLastFourFloats() {
    // The shift, the lens terms, then the edge fill's strength, the probe's reach, confidence, flags
    const float out[FRAME_WARP_FLOATS] = {0.01f, 0.0f, 19.2f, 0.0f, 0.0f, 0.0f,
                                          1.0f, 1.0f, 0.35f, 2.0f, 0.75f, 33.0f};
    float row[kFrameWarpV2Floats + 1] = {7.0f, 7.0f, 7.0f, 7.0f, 7.0f};
    frameWarpV2Row(out, row);
    assert(row[0] == 0.35f && row[1] == 2.0f && row[2] == 0.75f && row[3] == 33.0f);
    assert(row[kFrameWarpV2Floats] == 7.0f);
    // A picture drawn as it is hands its shader a row of zeros
    float still[FRAME_WARP_FLOATS];
    frameWarpStill(still);
    frameWarpV2Row(still, row);
    assert(row[0] == 0.0f && row[1] == 0.0f && row[2] == 0.0f && row[3] == 0.0f);
}

void thePictureLeavesOutAnEncodersPadding() {
    // AMD's AV1 at 2184x1968 decodes as 2240x1968: 56 black columns at the right
    FrameWarpRect padded = frameWarpPicture({0, 0, 2240, 1968}, 2184, 1968);
    assert(padded.left == 0 && padded.top == 0 && padded.right == 2184 && padded.bottom == 1968);
    // 1920x1080 as 1920x1082, and a crop that does not start at the corner
    FrameWarpRect rows = frameWarpPicture({0, 0, 1920, 1082}, 1920, 1080);
    assert(rows.right == 1920 && rows.bottom == 1080);
    FrameWarpRect offset = frameWarpPicture({8, 4, 2248, 1972}, 2184, 1968);
    assert(offset.left == 8 && offset.top == 4 && offset.right == 2192 && offset.bottom == 1972);
    // The stream's own size, and a crop already inside it, are the picture
    FrameWarpRect exact = frameWarpPicture({0, 0, 2184, 1968}, 2184, 1968);
    assert(exact.right == 2184 && exact.bottom == 1968);
    FrameWarpRect smaller = frameWarpPicture({0, 0, 1280, 720}, 2184, 1968);
    assert(smaller.right == 1280 && smaller.bottom == 720);
    // More than alignment adds (another size altogether), or no stream size: the crop as it is
    FrameWarpRect wider = frameWarpPicture({0, 0, 2248, 1968}, 2184, 1968);
    assert(wider.right == 2248);
    FrameWarpRect taller = frameWarpPicture({0, 0, 2240, 1984}, 2184, 1968);
    assert(taller.right == 2240 && taller.bottom == 1984);
    FrameWarpRect unknown = frameWarpPicture({0, 0, 2240, 1968}, 0, 0);
    assert(unknown.right == 2240);
}


// Frame generation uses leads() for the less-camera choice; redraws stay on active, so a lock
// lost between two pictures keeps redrawing the fading shift (active and leads agree during
// the fade, and cover-only armed draws stay active without leading).
void leadsStaysSeparateFromRedraws() {
    FrameWarpDrawn drawn;
    float still[FRAME_WARP_FLOATS];
    frameWarpStill(still);
    fakeInputSeq = 1;
    fakeStick = 0;
    fakeLeadsValue = 0;
    drawn.note(FRAME_WARP_NO_MASK, still, 1, false); // cover alone: armed redraw, no lead
    assert(drawn.active && !drawn.leads);
    assert(!drawn.holdsPresentAhead());
    assert(!drawn.mayMove(&api));
    drawn.note(FRAME_WARP_NO_MASK, still, 2, true); // locked at rest: leads, redraws only on input
    assert(drawn.active && drawn.leads);
    assert(drawn.holdsPresentAhead());
    assert(!drawn.allowsRedraw(true) && drawn.allowsRedraw(false));
    const float turning[FRAME_WARP_FLOATS] = {0.01f, 0.0f, 19.2f, 0.0f, 0.02f, 0.0f, 1.0f, 1.0002f};
    drawn.note(3, turning, 3, false); // a lost picture moves without holding up the next real one
    assert(drawn.mayMove(&api) && !drawn.holdsPresentAhead());
    assert(drawn.allowsRedraw(true));
    drawn.note(3, turning, 3, true);
    assert(drawn.active && drawn.leads && drawn.mayMove(&api));
    // Between two pictures of a pair the lock is lost: the shift fades on active while the rule
    // still leads the pair, then both rest once the fade is over.
    drawn.note(3, turning, 4, true);
    assert(drawn.active && drawn.leads && drawn.mayMove(&api));
    drawn.note(FRAME_WARP_INACTIVE, still, 5, false);
    assert(!drawn.active && !drawn.leads && !drawn.mayMove(&api));
    fakeLeadsValue = 1;
    assert(api.leads() == 1);
    fakeLeadsValue = 0;
    assert(api.leads() == 0);
}

} // namespace

int main() {
    startsEmptyAndStaysSoWithoutAMask();
    growsToTheMaskAndTakesIt();
    clearsWhenTheHostDropsTheMask();
    refusesAMaskLargerThanAnyTheHostSends();
    redrawsOnlyAfterAQuarterPixel();
    looksAgainOnlyWhileLockedAndSomethingMoves();
    aPictureDrawnAsItIsHasNoShiftAndAFlatPicturesLens();
    theShaderRowIsTheLastFourFloats();
    thePictureLeavesOutAnEncodersPadding();
    leadsStaysSeparateFromRedraws();
    return 0;
}
