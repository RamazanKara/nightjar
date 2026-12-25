// Frame generation on Adreno: GL_QCOM_motion_estimation as the search for renderers that do not
// draw with OpenGL ES (docs/designs/42-frame-generation.md).
//
// It takes the decoder's own buffers, or the luma a renderer drew, shrinks them to half the
// searched size and has the driver compare that with the picture before, all on a thread and a
// low-priority context of its own. A renderer hands pictures over and asks for the newest finished answer; neither waits.
//
// What the driver does, measured on an Adreno 740 with the contract's test pictures:
// - with the newest picture as `ref`, a block's answer is where it was: the contract's vector
//   with its sign turned, in pixels, y down for rows uploaded from the top.
// - its blocks are 8x8. At half the searched size one block is one of the contract's (16x16) and
//   a search takes about a quarter of the time of a whole one, for nearly the same picture.
// - an output texture that was never cleared comes back as garbage at some sizes, without an
//   error: each is cleared once when it is made.
#pragma once

#include <android/hardware_buffer.h>

#include <cstdint>
#include <functional>
#include <memory>
#include <string>

namespace framegen {

// A decoded picture. The buffer must stay unchanged while `keep` is held.
struct SearchPicture {
    AHardwareBuffer* buffer = nullptr;
    // The stream's picture within the buffer, as fractions of it
    float left = 0.0f, top = 0.0f, width = 1.0f, height = 1.0f;
    int64_t id = 0;
    // Signals once the decoder has written the picture, or -1; push() takes it over
    int fence = -1;
    // The same for a renderer's own work: comes back once the GPU has written it, false when it
    // did not. Called on the search's thread; empty when there is nothing to wait for
    std::function<bool()> written;
    std::shared_ptr<const void> keep;
};

// What the buffers of the pictures hold.
enum class PictureKind {
    Decoded,  // a decoder's picture in its own format
    Luma,     // the luma in red
};

// A finished answer: RGBA16F, one texel a 16x16 block of the searched picture, rows from the top.
// The vector in searched pixels is the texel's rg times kQcomToVector. Not written again while
// this is held.
struct SearchAnswer {
    AHardwareBuffer* buffer = nullptr;
    uint32_t columns = 0, rows = 0;
    int64_t previousId = 0, newestId = 0;
    int64_t tookNs = 0;  // from the first command to the GPU being done, without an empty round trip
    std::shared_ptr<const void> keep;
};

// Half size and the turned sign
constexpr float kQcomToVector = -2.0f;

class QcomMotion {
public:
    // For pictures searched at width x height (search_size()). Null with the reason in `why` when
    // the driver has no such search or its set-up fails.
    static std::unique_ptr<QcomMotion> create(uint32_t width, uint32_t height, PictureKind kind, std::string* why);
    ~QcomMotion();
    QcomMotion(const QcomMotion&) = delete;
    QcomMotion& operator=(const QcomMotion&) = delete;

    // Compares this picture with the one pushed before it. A picture still waiting is replaced.
    void push(SearchPicture picture);
    // The next picture has nothing to be compared with (a cut in the stream, a new decoder).
    void restart();
    // The newest answer, if there is one.
    bool latest(SearchAnswer* out);
    // Why the search stopped for good, empty while it works.
    std::string failure();

private:
    struct State;
    explicit QcomMotion(std::unique_ptr<State> state);
    std::unique_ptr<State> state_;
};

}  // namespace framegen
