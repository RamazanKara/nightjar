// Frame Warp for the native renderers (docs/frame-warp.md): what the Vulkan video renderer and
// the PyroWave renderer share on the CPU side. The HUD mask as the host last sent it, one byte per
// cell, the rules for drawing a picture again between the host's pictures, and where the picture
// is in a padded decoder buffer. Free of Vulkan types for the host tests
// (app/src/test/native/frame_warp_mask_test.cpp).
#pragma once

#include <cmath>
#include <cstddef>
#include <cstdint>
#include <vector>

#include "frame_warp_api.h"

// A picture is drawn again between the host's pictures once its shift moved at least this far,
// picture pixels (GlesUpscaler.REDRAW_SHIFT_PX).
constexpr float kFrameWarpRedrawPx = 0.25f;

// A picture is also drawn again once its off-diagonal homography cross terms (h01, h10 in
// out[10..12]) moved at least this far, matching nightjar_core's 1e-4 cross-term activity floor
// (GlesUpscaler.REDRAW_CROSS).
constexpr float kFrameWarpRedrawCross = 1e-4f;

// Whether a shift of (x, y) picture pixels moved far enough from the one on screen, (drawnX,
// drawnY), to draw the picture again.
inline bool frameWarpMoved(float drawnX, float drawnY, float x, float y) {
    return std::hypot(x - drawnX, y - drawnY) >= kFrameWarpRedrawPx;
}

// Whether a shift (x, y) or its off-diagonal homography cross terms (h01, h10) moved far enough
// from the ones on screen to draw the picture again.
inline bool frameWarpMoved(float drawnX, float drawnY, float drawnH01, float drawnH10,
                           float x, float y, float h01, float h10) {
    return frameWarpMoved(drawnX, drawnY, x, y) ||
           std::hypot(h01 - drawnH01, h10 - drawnH10) >= kFrameWarpRedrawCross;
}

// What warp() writes (frame_warp_api.h) for a picture drawn as it is, into `out`: no shift, the
// lens terms of a flat picture, and a row of zeros (no shader reads it without a shift).
inline void frameWarpStill(float *out) {
    for (int i = 0; i < FRAME_WARP_FLOATS; ++i) {
        out[i] = i == 6 || i == 7 ? 1.0f : 0.0f;
    }
}

// What the picture on screen was last drawn with, so that a refresh between the host's pictures
// can tell without peek() (which takes the stream's lock) that a redraw has nothing new to show.
// GlesUpscaler keeps the same in Java.
struct FrameWarpDrawn {
    // The shift on screen, picture pixels
    float px[2] = {0.0f, 0.0f};
    // Off-diagonal rotational homography cross terms on screen (out[10], out[11]: h01, h10)
    float cross[2] = {0.0f, 0.0f};
    // A turn along the panel's scan can change just h00 or h11 between draws.
    float diagonal[2] = {1.0f, 1.0f};
    // Redraws are armed for motion cover, a locked model or a fading shift.
    bool active = false;
    // Frame Warp moves the camera (FrameWarpApi::leads read beside warp()): the stream asked for
    // it and the model is locked (mouse, stick or gyro) or fading out. Unlike active this is false
    // for motion cover alone, so frame generation keeps the camera when Frame Warp does not.
    bool leads = false;
    // FrameWarpApi::input_seq as the draw read it, before its warp()
    uint32_t inputSeq = 0;

    // A draw that `code` and `out` came from (warp(), frame_warp_api.h), with input_seq read
    // before it and leads read beside it. Both the centre shift in pixels and the off-diagonal
    // homography cross terms (pure roll / diagonal coupling) track whether the picture moved.
    void note(int32_t code, const float *out, uint32_t seq, bool leadsNow) {
        active = code != FRAME_WARP_INACTIVE;
        leads = leadsNow;
        px[0] = active ? out[2] : 0.0f;
        px[1] = active ? out[3] : 0.0f;
        cross[0] = active ? out[10] : 0.0f;
        cross[1] = active ? out[11] : 0.0f;
        diagonal[0] = active ? out[6] : 1.0f;
        diagonal[1] = active ? out[7] : 1.0f;
        inputSeq = seq;
    }

    // Only live input needs a late sample. Cover watches for missing pictures even on a
    // clean link, and its camera moves are already fixed by the host.
    bool holdsPresentAhead() const { return active && leads; }

    // A turn redrawn into a shared image can change the lower part of a scan
    // already under way. Keep shifting real pictures, and leave cover alone.
    bool allowsRedraw(bool frontBuffer) const { return !frontBuffer || !leads; }

    bool moved(bool enabled, const float *out) const {
        return frameWarpMoved(px[0], px[1], cross[0], cross[1],
                              enabled ? out[2] : 0.0f, enabled ? out[3] : 0.0f,
                              enabled ? out[10] : 0.0f, enabled ? out[11] : 0.0f) ||
               std::abs((enabled ? out[6] : 1.0f) - diagonal[0]) >= kFrameWarpRedrawCross ||
               std::abs((enabled ? out[7] : 1.0f) - diagonal[1]) >= kFrameWarpRedrawCross;
    }

    // Whether the shift may have moved since the draw: only while the model is locked, and then
    // while the shift or cross terms on screen are not zero (a fade or the turn in flight still
    // changes them), input was sent since, or the stick is deflected (its turn grows without new
    // input)
    bool mayMove(const FrameWarpApi *api) const {
        if (!active) return false;
        if (px[0] != 0.0f || px[1] != 0.0f || cross[0] != 0.0f || cross[1] != 0.0f) return true;
        return api->input_seq() != inputSeq || api->stick_deflected() != 0;
    }
};

// The most columns and rows an encoder's alignment adds beyond the stream's size (AMD's AV1: up
// to a multiple of 64 columns and 16 rows), as StreamResizePolicy.PADDING_COLUMNS and PADDING_ROWS
constexpr int32_t kFrameWarpPaddingColumns = 64;
constexpr int32_t kFrameWarpPaddingRows = 16;

struct FrameWarpRect {
    int32_t left = 0;
    int32_t top = 0;
    int32_t right = 0;
    int32_t bottom = 0;
};

// The stream's picture within a decoder's crop rect. A decoder can leave an encoder's alignment
// padding inside its crop (AMD's AV1 at 2184x1968 decodes as 2240x1968, black at the right); the
// stream view then enlarges the video so that the padding falls off screen
// (StreamResizePolicy.paddedVisibleSize), and the picture is the crop's top left at the stream's
// size. Any other crop is the picture as it is.
inline FrameWarpRect frameWarpPicture(FrameWarpRect crop, int32_t streamWidth, int32_t streamHeight) {
    const int32_t width = crop.right - crop.left;
    const int32_t height = crop.bottom - crop.top;
    const auto padded = [](int32_t extent, int32_t stream, int32_t most) {
        return stream > 0 && extent >= stream && extent < stream + most;
    };
    if (padded(width, streamWidth, kFrameWarpPaddingColumns) && padded(height, streamHeight, kFrameWarpPaddingRows)) {
        crop.right = crop.left + streamWidth;
        crop.bottom = crop.top + streamHeight;
    }
    return crop;
}

// The newest HUD mask from the host: one byte per cell (255 where the HUD stays put, 0 elsewhere),
// rows from the top. One render thread polls it.
struct FrameWarpCells {
    // No mask (generation)
    static constexpr int32_t kEmpty = -1;
    // Wider or taller than any mask the host sends (frame_warp::MASK_MAX_WIDTH cells across),
    // within every Vulkan device's image limit
    static constexpr uint32_t kMaxSide = 4096;

    std::vector<uint8_t> cells;
    uint32_t width = 0;
    uint32_t height = 0;
    int32_t generation = kEmpty;

    // A mask to keep the HUD in place with
    bool any() const { return generation >= 0 && width > 0 && height > 0; }

    // Takes a newer mask from `api`, if there is one; true when the mask changed.
    bool poll(const FrameWarpApi *api) {
        uint32_t w = 0;
        uint32_t h = 0;
        int32_t code = api->mask(generation, &w, &h, cells.empty() ? nullptr : cells.data(), cells.size());
        if (code == FRAME_WARP_MASK_TOO_SMALL) {
            if (w == 0 || h == 0 || w > kMaxSide || h > kMaxSide) return false;
            cells.resize(static_cast<size_t>(w) * h);
            code = api->mask(generation, &w, &h, cells.data(), cells.size());
        }
        if (code == FRAME_WARP_MASK_CLEARED) {
            const bool changed = generation != kEmpty;
            generation = kEmpty;
            width = 0;
            height = 0;
            return changed;
        }
        if (code < 0 || w == 0 || h == 0 || w > kMaxSide || h > kMaxSide ||
                static_cast<size_t>(w) * h > cells.size()) {
            return false;
        }
        generation = code;
        width = w;
        height = h;
        return true;
    }
};
