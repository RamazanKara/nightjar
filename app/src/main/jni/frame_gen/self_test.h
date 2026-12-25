// Frame generation's self-test for the native renderers: the contract's pair of test pictures
// tiled over a whole searched picture, so a search is shown to be right and timed at the size it
// searches at at once, and as buffers like a decoder's.
#pragma once

#include <android/hardware_buffer.h>

#include <cstdint>
#include <memory>
#include <vector>

#include "../frame_gen_api.h"

namespace framegen {

struct Size {
    uint32_t width = 0, height = 0;
};

struct TestPictures {
    Size size;  // what they are tiled over
    Size tile;  // one test picture, made smaller as a stream's pictures are at this size
    std::vector<uint8_t> previous, newest;  // one byte of luma a pixel, limited range
};

// For a search at `size`, when `first` is the largest a picture of the stream is searched at. False
// when a picture of this size has no room for the test.
bool tileTestPictures(const FrameGenApi* api, Size size, Size first, TestPictures* out);

// The same for a driver's search, not made smaller with the stream's pictures where there is room for
// that. It searches at half `size` with blocks of its own: of the smaller ones only six blocks are
// scored at 960x540, and at an eighth of the things' width the Adreno's gives two of those a mix with
// what is around them. On clips of five games it is as right there as at 1280x720.
bool tileDriverPictures(const FrameGenApi* api, Size size, Size first, TestPictures* out);

// The share of right ones among a search's vectors for those pictures: two floats a 16x16 block of
// the whole, a row after the other, in the contract's direction and unit.
float scoreTiled(const FrameGenApi* api, const std::vector<float>& vectors, const TestPictures& pictures);

// The picture in a hardware buffer such as a decoder writes (4:2:0, no colour). Null on failure.
std::shared_ptr<AHardwareBuffer> decodedPicture(const std::vector<uint8_t>& luma, uint32_t width, uint32_t height);

// One to be drawn into and sampled by the GPU, four bytes a pixel. Null on failure.
std::shared_ptr<AHardwareBuffer> drawnPicture(uint32_t width, uint32_t height);

float halfToFloat(uint16_t half);

}  // namespace framegen
