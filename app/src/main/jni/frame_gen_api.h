// Frame generation for the native renderers (docs/designs/42-frame-generation.md): the contract
// every platform shares, as a table of C functions that libnightjar_core.so keeps
// (client/protocol/android/src/frame_gen.rs, FrameGenApi). Java hands its address over
// (MoonBridge.frameGenApi()), as with frame_warp_api.h.
#pragma once
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define FRAME_GEN_API_VERSION 4

// The searches, as choose() and search_name() know them
#define FRAME_GEN_SEARCH_NONE (-1)
#define FRAME_GEN_SEARCH_SHADER 0
#define FRAME_GEN_SEARCH_QUALCOMM 1

// How the person wants the motion found (Method, in the order of Method::ALL)
#define FRAME_GEN_METHOD_AUTOMATIC 0
#define FRAME_GEN_METHOD_OWN 1   // the shader
#define FRAME_GEN_METHOD_CHIP 2  // a search of the graphics chip or its driver

// The test pictures, one byte of luma a pixel
#define FRAME_GEN_TEST_WIDTH 640
#define FRAME_GEN_TEST_HEIGHT 384
// Vectors are for blocks of this many pixels
#define FRAME_GEN_BLOCK 16

typedef struct FrameGenTrial {
    int32_t search;
    float right;
    int64_t took_ns;
} FrameGenTrial;

// Which pictures of a stream the PC sent again because the game had no new one yet
// (nightjar_core::frame_gen::repeats).
typedef struct FrameGenRepeats FrameGenRepeats;

// Every function is safe to call from any thread, those of one FrameGenRepeats one at a time.
typedef struct FrameGenApi {
    uint32_t version;
    // The sizes a picture may be searched at, the largest first and the next where no search is fast
    // enough: out gets a width and a height for each, `room` of them at most. Returns how many.
    size_t (*search_sizes)(uint32_t width, uint32_t height, uint32_t* out, size_t room);
    // How far past the newest picture a refresh sinceNs after that picture's own lies, in picture
    // periods: 0 draws it as it came.
    float (*phase)(int64_t sinceNs, int64_t periodNs);
    // 1 when the screen has refreshes to fill.
    int32_t (*worth_it)(float streamFps, float refreshHz);
    // Writes the pair of test pictures, FRAME_GEN_TEST_WIDTH * FRAME_GEN_TEST_HEIGHT bytes each;
    // 0 when `bytes` is another number.
    int32_t (*test_pictures)(uint8_t* previous, uint8_t* newest, size_t bytes);
    // The size those are made smaller to for a search at `size`, when `first` is the first of the
    // stream's sizes: a width and a height each.
    void (*test_size)(const uint32_t* size, const uint32_t* first, uint32_t* out);
    // The share of right ones among `count` vectors for test pictures of this size: two floats a
    // block (pixels of that size, right and down positive), a row of blocks after the other.
    float (*score)(const float* vectors, size_t count, uint32_t width, uint32_t height);
    // The search to use for a screen with this refresh and the method asked for, of those tried at
    // one size, or FRAME_GEN_SEARCH_NONE.
    int32_t (*choose)(const FrameGenTrial* trials, size_t count, int64_t refreshNs, int32_t method);
    // 1, or 0 when this search stands in for what the method asks for.
    int32_t (*wants)(int32_t method, int32_t search);
    // Its name in the log and the overlay.
    const char* (*search_name)(int32_t search);
    // The memory of one stream's pictures; repeats_free() takes it back, or null.
    FrameGenRepeats* (*repeats_new)(void);
    void (*repeats_free)(FrameGenRepeats* repeats);
    // 1 when the next picture, of `bytes` encoded ones (0: not known), is likely the last one again.
    int32_t (*repeats_expects)(const FrameGenRepeats* repeats, uint32_t bytes);
    // Picture `number` is drawn for the first time, taken for the last one `again` or not.
    void (*repeats_came)(FrameGenRepeats* repeats, uint32_t number, uint32_t bytes, int32_t again);
    // What the comparison said about it.
    void (*repeats_told)(FrameGenRepeats* repeats, uint32_t number, int32_t again);
    // 1 while the game goes on as it did lately, 0 when the view stopped.
    int32_t (*repeats_go_on)(const FrameGenRepeats* repeats);
    // 1 when the game is slower than the stream.
    int32_t (*repeats_any)(const FrameGenRepeats* repeats);
    // 1 when a picture shows something new, from what the `compare` pass wrote.
    int32_t (*is_new)(float differ, float moved);
} FrameGenApi;

// The table at `address` when it is one this build understands, else null.
static inline const FrameGenApi* frameGenApiFrom(int64_t address) {
    const FrameGenApi* api = (const FrameGenApi*) (intptr_t) address;
    return api != NULL && api->version == FRAME_GEN_API_VERSION ? api : NULL;
}

#ifdef __cplusplus
}
#endif
