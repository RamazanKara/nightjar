// VulkanRenderer frame generation (docs/designs/42-frame-generation.md): refreshes between two of
// the host's pictures show the newest one again, moved on. Real pictures are drawn as without it;
// what it needs of them is taken after their present (framegen::VulkanFrameGen).

#include "vulkan_renderer_internal.h"

namespace vkr {

using namespace renderer_detail;

void VulkanRenderer::createFrameGen() {
    if (!config_.frameGen) return;
    framegen::VulkanContext context;
    context.lookUp = vk_.vkGetInstanceProcAddr;
    context.instance = instance_;
    context.physical = physicalDevice_;
    context.device = device_;
    context.queue = queue_;
    context.queueFamily = queueFamily_;
    context.queueMutex = &queueMutex_;
    genSchedule_ = framegen::FillSchedule(config_.frameGen);
    frameGen_ = std::make_unique<framegen::VulkanFrameGen>(context, config_.frameGen, static_cast<uint32_t>(config_.streamWidth),
                                                           static_cast<uint32_t>(config_.streamHeight),
                                                           framegen::Buffers::Decoder);
}

// Under renderMutex_, on the first vsyncs. The swapchain has images more for predicted pictures: it is
// made while the decoder starts, not in the first picture's draw. Whether it is HDR is known by then.
void VulkanRenderer::genPrepareOutput() {
    if (!current_ && !swapchain_ && !frontBufferAligned_) {
        {
            std::lock_guard<std::mutex> lock(mutex_);
            if (hdrChanged_) return;  // onWake() has yet to take it over
        }
        ensureSwapchain();  // A window without a size yet gets it with the draw
    }
    genPrepared_ = true;
}

// On the thread that sets frame generation up: the pipeline the stream draws with now.
bool VulkanRenderer::prepareGenPipeline(const framegen::DrawSource& source) {
    std::lock_guard<std::mutex> lock(genMutex_);
    if (quit_) return false;
    destroyGenPipelines();
    genSource_ = source;
    // Between two formats of the stream or its window: made with the next draw
    if (!setLayout_ || !renderPass_) return true;
    const bool made = genPipeline(colorLutActiveAtomic_.load(std::memory_order_relaxed)) != nullptr;
    if (!made) ALOGW("Frame generation: no pipeline for its draws");
    return made;
}

// Under genMutex_. The pipeline for predicted pictures, with the 3D LUT or without; null when it
// cannot be made. As the picture's own, with frame generation's set after the others.
const VulkanRenderer::GenPipeline* VulkanRenderer::genPipeline(bool lut) {
    GenPipeline& gen = genPipelines_[lut ? 1 : 0];
    if (gen.pipeline) return &gen;
    if (!genSource_.layout || !setLayout_ || !renderPass_ || (lut && !lutSetLayout_)) return nullptr;
    if (!gen.shader) {
        VkShaderModuleCreateInfo info {VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
        info.pCode = genFragShaderCode(warpApi_ != nullptr, lut, &info.codeSize);
        if (vk_.vkCreateShaderModule(device_, &info, nullptr, &gen.shader) != VK_SUCCESS) return nullptr;
    }
    if (!gen.layout) {
        VkDescriptorSetLayout sets[4] {};
        uint32_t count = 0;
        sets[count++] = setLayout_;
        if (warpApi_) sets[count++] = warpSetLayout_;
        if (lut) sets[count++] = lutSetLayout_;
        gen.set = count;
        sets[count++] = genSource_.layout;
        const VkPushConstantRange range {VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof(PushConstants)};
        VkPipelineLayoutCreateInfo info {VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
        info.setLayoutCount = count;
        info.pSetLayouts = sets;
        info.pushConstantRangeCount = 1;
        info.pPushConstantRanges = &range;
        if (vk_.vkCreatePipelineLayout(device_, &info, nullptr, &gen.layout) != VK_SUCCESS) return nullptr;
    }
    VkSpecializationMapEntry entries[4];
    for (uint32_t i = 0; i < 4; i++) entries[i] = {i, i * static_cast<uint32_t>(sizeof(float)), sizeof(float)};
    const VkSpecializationInfo grid {4, entries, sizeof(genSource_.grid), genSource_.grid};
    return createPipeline(gen.layout, gen.shader, &gen.pipeline, &grid) ? &gen : nullptr;
}

// Under genMutex_, with the GPU done with them.
void VulkanRenderer::destroyGenPipelines() {
    for (GenPipeline& gen : genPipelines_) {
        if (gen.pipeline) vk_.vkDestroyPipeline(device_, gen.pipeline, nullptr);
        if (gen.layout) vk_.vkDestroyPipelineLayout(device_, gen.layout, nullptr);
        if (gen.shader) vk_.vkDestroyShaderModule(device_, gen.shader, nullptr);
        gen = {};
    }
}

// The render pass (`all` false) or everything a picture is sampled with goes; the GPU is idle.
void VulkanRenderer::forgetGenPipelines(bool all) {
    if (!frameGen_) return;
    std::lock_guard<std::mutex> lock(genMutex_);
    if (!all) {
        for (GenPipeline& gen : genPipelines_) {
            if (gen.pipeline) vk_.vkDestroyPipeline(device_, gen.pipeline, nullptr);
            gen.pipeline = VK_NULL_HANDLE;
        }
        return;
    }
    destroyGenPipelines();
    frameGen_->forgetSource();
    if (frameGen_->on()) frameGen_->restart();
    genSchedule_.restart();
}

// Without the display's reports nobody knows which refresh a present reaches, and with pictures shown
// on arrival which one is free. A front buffer drawn for its scan has no time for a second draw.
bool VulkanRenderer::genDrawable() const {
    return !presentOnArrival_ && (frontBuffer_ ? !frontBufferAligned_ : hasDisplayTimingExt_);
}

// Before a new picture's draw: whether the host most likely sent the last one again, and the draw can
// go on moving it.
bool VulkanRenderer::genSentAgain(const VideoFrame& frame) {
    if (!genRuns()) return false;
    frameGen_->collect(&genSchedule_);
    return genSchedule_.expectsAgain(frame.bytes) && frameGen_->moves(genSchedule_.held());
}

// After a new picture's present; `sentAgain` as genSentAgain() said.
void VulkanRenderer::genPicture(const FramePtr& frame, const ImportedBuffer& imported, const PushConstants& pc,
                                int64_t shownNs, bool sentAgain) {
    frameGen_->collect(&genSchedule_);
    genSchedule_.onPicture(++genPictureId_, frame->timing.hostPtsNs, shownNs, frame->bytes, sentAgain);
    const int64_t periodNs = offsetPeriodNs_.load(std::memory_order_relaxed);
    genCannot_ = !genDrawable();
    // A screen without a refresh to spare still shows a slower game's pictures sent again
    const bool fills = genSchedule_.worthIt(periodNs);
    const bool repeats = genSchedule_.repeats();
    if (genSchedule_.typicalPeriodNs() > 0 && periodNs > 0) genFits_ = fills || repeats ? 1 : 0;
    if (genFits_ < 0 || genPaused_ || genCannot_) {
        // The next one searched has nothing to do with the last
        // While it tests another search it is its own thread's
        if (genFed_ && frameGen_->on()) frameGen_->restart();
        genFed_ = false;
        return;
    }
    const int64_t timeNs = genSchedule_.searchTimeNs(periodNs);
    if (timeNs == 0) return;
    if (!genBegun_) {
        genBegun_ = true;
        frameGen_->begin(timeNs, setLayout_, [this](const framegen::DrawSource& source) { return prepareGenPipeline(source); });
    }
    frameGen_->follow(timeNs);
    if (!frameGen_->on()) return;
    genFed_ = true;

    framegen::VulkanPicture picture;
    picture.layout = setLayout_;
    picture.set = imported.descriptorSet;
    picture.foreign = imported.image;
    memcpy(picture.place, pc.warpRect, sizeof(picture.place));
    picture.width = imported.width;
    picture.height = imported.height;
    picture.searchTimeNs = timeNs;
    picture.frameWarp = warpDrawn_.active;
    // The luma as the stream has it, back from the R'G'B' the sampler makes
    static constexpr float kWeights[3][3] = {
            {0.299f, 0.587f, 0.114f}, {0.2126f, 0.7152f, 0.0722f}, {0.2627f, 0.6780f, 0.0593f}};
    const float* weights = kWeights[conversionKey_.model == VK_SAMPLER_YCBCR_MODEL_CONVERSION_YCBCR_601 ? 0 :
                                    conversionKey_.model == VK_SAMPLER_YCBCR_MODEL_CONVERSION_YCBCR_2020 ? 2 : 1];
    const bool full = !conversionKey_.ycbcr || conversionKey_.range == VK_SAMPLER_YCBCR_RANGE_ITU_FULL;
    for (int i = 0; i < 3; i++) picture.weights[i] = weights[i] * (full ? 1.0f : 219.0f / 255.0f);
    picture.weights[3] = full ? 0.0f : 16.0f / 255.0f;
    picture.decoded.buffer = frame->buffer;
    picture.decoded.left = picture.place[0];
    picture.decoded.top = picture.place[1];
    picture.decoded.width = picture.place[2];
    picture.decoded.height = picture.place[3];
    picture.onlyCompare = !fills && !repeats;
    picture.decoded.id = genPictureId_;
    picture.decoded.fence = frame->decodeFence.pending() ? dup(frame->decodeFence.fd()) : -1;
    picture.decoded.keep = frame;
    frameGen_->picture(picture);
}

// Under renderMutex_. Draws the picture on screen again, moved on, for the refresh at `vsyncNs`.
// True if it did.
bool VulkanRenderer::genFill(int64_t vsyncNs) {
    if (!genRuns() || !current_ || swapchainDirty_ || quit_ || !genDrawable()) return false;
    const int64_t periodNs = offsetPeriodNs_.load(std::memory_order_relaxed);
    if (periodNs <= 0) return false;
    frameGen_->collect(&genSchedule_);
    if (!genSchedule_.fills(vsyncNs, periodNs) ||
            (genSchedule_.phaseAt(vsyncNs) > 0.0f && !frameGen_->moves(genSchedule_.held()))) {
        return false;
    }
    uint64_t presentId = 0;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        if (hasDisplayTimingExt_ && !frontBuffer_) presentId = nextPresentId();
        trace_.predicted(nowNs(), presentId, genSchedule_.phaseAt(vsyncNs));
    }
    return renderFrame(current_, presentId, vsyncNs, false, 0, false, vsyncNs);
}

// A picture is about to be presented for the vsync at `vsyncNs`, ahead of it: what would be shown
// at the refreshes before it has to be queued first. Only while there is time for both.
void VulkanRenderer::genFillBefore(int64_t vsyncNs, int64_t guardNs) {
    if (!genRuns() || frontBufferPaced_) return;
    const int64_t periodNs = offsetPeriodNs_.load(std::memory_order_relaxed);
    if (periodNs <= 0) return;
    constexpr int64_t kMostRefreshes = 4;
    for (int64_t back = kMostRefreshes; back > 0; back--) {
        const int64_t refreshNs = vsyncNs - back * periodNs;
        const int64_t now = nowNs();
        // Its own time to be drawn for has passed
        if (refreshNs < now - periodNs / 4) continue;
        if (now + framegen::kDrawNs + guardNs > vsyncNs) return;
        genFill(refreshNs);
    }
}

// Whether a later vsync may still get a draw.
bool VulkanRenderer::genPending() const {
    return genRuns() && genSchedule_.pending(currentVsyncNs_);
}

framegen::Status VulkanRenderer::frameGenStatus() const {
    return frameGen_ && !genCannot_ ? frameGen_->status() : framegen::Status {framegen::State::Off, framegen::Off::Unsupported};
}

}  // namespace vkr
