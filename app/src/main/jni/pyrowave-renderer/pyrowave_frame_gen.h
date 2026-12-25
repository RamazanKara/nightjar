// SPDX-License-Identifier: GPL-3.0-only
// Frame generation in the PyroWave renderer (docs/designs/42-frame-generation.md): what a stream
// with it has beside the renderer's own. Without it there is none, and nothing here runs.
#pragma once

#include "pyrowave_vulkan.h"
#include "schedule.h"
#include "frame_gen_fill.h"

#include "../frame_gen/schedule.h"
#include "../frame_gen/vulkan_frame_gen.h"

namespace pyrowave_renderer {

struct FrameGeneration {
    // A pipeline for predicted pictures: the picture's own with the motion's set after the others
    struct Pipeline {
        VkPipeline pipeline = VK_NULL_HANDLE;
        VkPipelineLayout layout = VK_NULL_HANDLE;
        uint32_t set = 0;
    };
    // Which one: sums of these
    enum Variant { kUpscale = 1, kLut = 2, kWarp = 4, kVariants = 8 };

    FrameGeneration(const FrameGenApi *table, const framegen::VulkanContext &context, uint32_t width, uint32_t height,
                    framegen::Buffers buffers)
        : api(table), engine(context, table, width, height, buffers), schedule(table) {}

    const FrameGenApi *const api;
    framegen::VulkanFrameGen engine;

    // The engine's thread, enableFrameWarp()'s and the present thread
    std::mutex pipelinesMutex;
    framegen::DrawSource source;
    Pipeline pipelines[kVariants];
    std::atomic<bool> lut{false};

    // Present thread
    framegen::FillSchedule schedule;
    bool begun = false, fed = false;
    int slot = -1;            // its slot
    int64_t lastShownNs = 0;  // the refresh the last draw of it was for
    int64_t pictures = 0;
    // With a new swapchain the time a present needs is learned anew: none is predicted for so many
    // pictures, or it could be in a real one's way
    static constexpr int kLearningPictures = 16;
    int learning = 0;

    // Reads of each slot's planes the GPU has not done yet; the decoder leaves those alone
    std::array<std::atomic<int>, PyroWaveSchedule::MAX_SLOTS> reads{};

    // For Java
    std::atomic<bool> paused{false};
    std::atomic<bool> cannot{false};
    std::atomic<int32_t> fits{-1};
    std::atomic<int64_t> predicted{0};
};

}  // namespace pyrowave_renderer
