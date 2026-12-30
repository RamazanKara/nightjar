#include <cassert>
#include <cerrno>
#include <cstdarg>
#include <string>
#include <vector>
#include "../../main/jni/window-dataspace/window_dataspace.h"
#include "../../main/jni/window-dataspace/hdr_dataspace.h"

using namespace nwds;

// Every call the probe made, in order: "get", "public <dataspace>", "perform <op> <dataspace>"
static std::vector<std::string> calls;
static int publicResult;
static int performResult;
static int previous;

static int fakePerform(NativeWindowMirror*, int operation, ...) {
    va_list args;
    va_start(args, operation);
    const int dataspace = va_arg(args, int);
    va_end(args);
    calls.push_back("perform " + std::to_string(operation) + " " + std::to_string(dataspace));
    return performResult;
}

static NativeWindowMirror window() {
    NativeWindowMirror window {};
    window.common.magic = kNativeWindowMagic;
    window.common.version = sizeof(NativeWindowMirror);
    window.perform = fakePerform;
    return window;
}

static DataspaceProbe probe(NativeWindowMirror* fake) {
    calls.clear();
    return probeDataspace(
            fake, kDataspaceBt2020Hlg,
            [](void* w, int32_t d) {
                assert(w != nullptr);
                calls.push_back("public " + std::to_string(d));
                // The previous dataspace always goes back through the public call here.
                return d == kDataspaceBt2020Hlg ? publicResult : 0;
            },
            [](void*) {
                calls.push_back("get");
                return previous;
            });
}

static const std::string HLG = std::to_string(kDataspaceBt2020Hlg);
static const int PQ = 163971072;

static void theConstantsAreThePlatformsOwn() {
    assert(kNativeWindowMagic == 0x5f776e64);
    assert(kNativeWindowSetBuffersDataspace == 19);
    assert(kDataspaceBt2020Hlg == 0xa060000);
}

static void aPublicAcceptIsPutBackAndPerformIsNeverCalled() {
    NativeWindowMirror fake = window();
    publicResult = 0;
    performResult = -EINVAL;
    previous = PQ;
    DataspaceProbe result = probe(&fake);
    assert(result.set.call == DataspaceCall::kPublic && result.set.accepted());
    assert(result.set.performResult == kNotCalled);
    assert(result.previousKnown && result.previous == PQ);
    assert(result.restore.call == DataspaceCall::kPublic);
    assert((calls == std::vector<std::string>{"get", "public " + HLG, "public " + std::to_string(PQ)}));
}

static void aPublicRefusalAsksPerformWithOperation19() {
    NativeWindowMirror fake = window();
    publicResult = -EINVAL;  // android13 isDataSpaceValid
    performResult = 0;
    previous = PQ;
    DataspaceProbe result = probe(&fake);
    assert(result.set.call == DataspaceCall::kPerform && result.set.accepted());
    assert(result.set.publicResult == -EINVAL && result.set.performResult == 0);
    assert(result.restore.call == DataspaceCall::kPublic);
    assert((calls == std::vector<std::string>{"get", "public " + HLG, "perform 19 " + HLG, "public " + std::to_string(PQ)}));
}

static void bothRefusingLeavesTheWindowAlone() {
    NativeWindowMirror fake = window();
    publicResult = -EINVAL;
    performResult = -EINVAL;
    previous = PQ;
    DataspaceProbe result = probe(&fake);
    assert(result.set.call == DataspaceCall::kNone && !result.set.accepted());
    assert(result.set.publicResult == -EINVAL && result.set.performResult == -EINVAL);
    // Nothing was changed, so nothing is put back.
    assert(result.restore.publicResult == kNotCalled && result.restore.performResult == kNotCalled);
    assert((calls == std::vector<std::string>{"get", "public " + HLG, "perform 19 " + HLG}));
}

static void anotherWindowLayoutIsNeverPerformed() {
    for (int field = 0; field < 3; field++) {
        NativeWindowMirror fake = window();
        if (field == 0) fake.common.magic = 0;
        if (field == 1) fake.common.version = 0;
        if (field == 2) fake.perform = nullptr;
        publicResult = -EINVAL;
        performResult = 0;
        previous = PQ;
        DataspaceProbe result = probe(&fake);
        assert(result.set.call == DataspaceCall::kNone);
        assert(result.set.performResult == kNotMirrored);
        assert((calls == std::vector<std::string>{"get", "public " + HLG}));
    }
}

static void aMissingPublicCallGoesToPerform() {
    NativeWindowMirror fake = window();
    publicResult = kMissing;
    performResult = 0;
    previous = 0;
    DataspaceProbe result = probe(&fake);
    assert(result.set.call == DataspaceCall::kPerform && result.set.publicResult == kMissing);
}

static void anUnknownPreviousDataspaceRestoresUnknown() {
    NativeWindowMirror fake = window();
    publicResult = 0;
    performResult = 0;
    previous = -EINVAL;
    DataspaceProbe result = probe(&fake);
    assert(!result.previousKnown && result.previous == kDataspaceUnknown);
    assert((calls == std::vector<std::string>{"get", "public " + HLG, "public 0"}));
}

static void setWithoutPerformStopsAtThePublicCall() {
    NativeWindowMirror fake = window();
    performResult = 0;
    calls.clear();
    DataspaceOutcome outcome = setDataspace(&fake, PQ, [](void*, int32_t) { return -EINVAL; }, false);
    assert(outcome.call == DataspaceCall::kNone && outcome.performResult == kNotCalled);
    assert(calls.empty());
    outcome = setDataspace(&fake, kDataspaceBt2020Hlg, [](void*, int32_t) { return -EINVAL; }, true);
    assert(outcome.call == DataspaceCall::kPerform);
    assert((calls == std::vector<std::string>{"perform 19 " + HLG}));
}

static void checkHdrBufferTags() {
    constexpr int32_t srgb = 142671872, limitedPq = 298188800, limitedHlg = 302383104;
    for (int32_t expected : {PQ, kDataspaceBt2020Hlg}) {
        for (int32_t unknown : {-EINVAL, 0, 0x201, 1 << 16, 2 << 22, 31 << 22 | 1 << 16}) {
            assert(!hdrMismatch(unknown, expected, true));
        }
        assert(!hdrMismatch(expected, expected, true));
        assert(!hdrMismatch(expected, expected, false));
        assert(hdrMismatch(srgb, expected, false));
        assert(hdrMismatch(srgb, expected, true));
    }
    assert(!hdrMismatch(limitedPq, PQ, false));
    assert(hdrMismatch(limitedPq, PQ, true));
    assert(!hdrMismatch(limitedHlg, kDataspaceBt2020Hlg, false));
    assert(hdrMismatch(limitedHlg, PQ, false));
    assert(hdrMismatch(PQ, kDataspaceBt2020Hlg, true));
    assert(hdrMismatch((PQ & ~kStandardMask) | (1 << 16), PQ, true));

    HdrDataspaces state{100};
    // The old swapchain left three SDR images queued. Ignore them all.
    for (int arrival = 97; arrival < 100; ++arrival) assert(!state.due(arrival));
    assert(state.report().empty() && state.due(100));
    state.sample(limitedPq, PQ, PQ);
    assert(state.report() == " | Vulkan dataspace: decoder image BT.2020 PQ limited, window BT.2020 PQ full");
    for (int i = 1; i < 120; i++) assert(!state.due(100 + i));
    assert(state.due(220));
    // Vulkan reads the picture, not its tag: a decoder's wrong one is reported and changes nothing.
    state.sample(srgb, PQ, PQ);
    assert(!state.mismatch() && !state.due(221));
    assert(state.report() == " | Vulkan dataspace: decoder image BT.709 sRGB full mismatch, window BT.2020 PQ full");
    state.sample(srgb, srgb, PQ);
    assert(!state.mismatch() && state.due(222));
    state.sample(-1, srgb, PQ);
    assert(!state.mismatch() && state.due(223));
    state.sample(-1, srgb, PQ);
    assert(state.mismatch() && state.report().find("decoder image unavailable, window BT.709 sRGB full mismatch") != std::string::npos);
    state.retry = HdrDataspaces::kRefused;
    assert(state.report().find("retry refused") != std::string::npos);
    assert(state.due(224));
    state.sample(limitedPq, PQ, PQ);
    assert(!state.mismatch());
    // A new swapchain starts fresh. A bad tag on an old frame must not carry over.
    state = {};
    assert(!state.mismatch() && state.due(225) && state.report().empty());
    state.sample(srgb, 0, PQ);
    state.sample(0, 0, PQ);
    assert(!state.mismatch() && state.report().find("decoder image unknown, window unknown") != std::string::npos);
    state.sample(srgb, PQ, PQ, true);
    state.sample(srgb, PQ, PQ, true);
    assert(state.report().find("decoder window BT.709 sRGB full mismatch") != std::string::npos);
    for (int i = 1; i <= 3; i++) {
        state.sample(limitedHlg, PQ, PQ);
        assert(!state.mismatch() && !state.due(226));
    }
    state.sample(limitedPq, PQ, PQ);
    assert(!state.mismatch());
}

int main() {
    checkHdrBufferTags();
    theConstantsAreThePlatformsOwn();
    aPublicAcceptIsPutBackAndPerformIsNeverCalled();
    aPublicRefusalAsksPerformWithOperation19();
    bothRefusingLeavesTheWindowAlone();
    anotherWindowLayoutIsNeverPerformed();
    aMissingPublicCallGoesToPerform();
    anUnknownPreviousDataspaceRestoresUnknown();
    setWithoutPerformStopsAtThePublicCall();
    return 0;
}
