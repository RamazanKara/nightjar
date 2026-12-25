// SPDX-License-Identifier: GPL-3.0-only
// PyroWave frame generation (docs/designs/42-frame-generation.md): refreshes between two of the
// PC's pictures show the newest one again, moved on. Real pictures are decoded, paced and presented
// as without it; what it needs of them is taken after their present (framegen::VulkanFrameGen).

#include "pyrowave_renderer_internal.h"

namespace pyrowave_renderer {

void Renderer::createFrameGeneration() {
    if (frameGenApi == nullptr) return;
    framegen::VulkanContext context;
    context.lookUp = vk.GetInstanceProcAddr;
    context.instance = instance;
    context.physical = physicalDevice;
    context.device = device;
    context.queue = queue;
    context.queueFamily = queueFamily;
    context.queueMutex = queueCount == 2 ? &renderQueueMutex : &decodeQueueMutex;
    generation = std::make_unique<FrameGeneration>(frameGenApi, context, width, height,
            sharesBuffers ? framegen::Buffers::Drawn : framegen::Buffers::None);
    generation->cannot = !warpRedraws();
}

// Under pipelinesMutex. One pipeline for predicted pictures; true when it is there.
bool Renderer::makeGenPipeline(int variant) {
    FrameGeneration &gen = *generation;
    FrameGeneration::Pipeline &made = gen.pipelines[variant];
    if (made.pipeline != VK_NULL_HANDLE) return true;
    const bool upscale = variant & FrameGeneration::kUpscale;
    const bool lut = variant & FrameGeneration::kLut;
    const bool warp = variant & FrameGeneration::kWarp;
    if (gen.source.layout == VK_NULL_HANDLE || (lut && lutSetLayout == VK_NULL_HANDLE)) return false;
    if (made.layout == VK_NULL_HANDLE) {
        VkDescriptorSetLayout sets[4] = {setLayout};
        uint32_t count = 1;
        if (warp) sets[count++] = warpSetLayout;
        if (lut) sets[count++] = lutSetLayout;
        made.set = count;
        sets[count++] = gen.source.layout;
        // The picture's own constants, then how far it is moved on
        const uint32_t constants = upscale ? sizeof(PyroWaveSgsrParams) : sizeof(PyroWaveColorParams);
        const VkPushConstantRange range = {VK_SHADER_STAGE_FRAGMENT_BIT, 0, uint32_t(constants + sizeof(float))};
        VkPipelineLayoutCreateInfo info = {VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
        info.setLayoutCount = count;
        info.pSetLayouts = sets;
        info.pushConstantRangeCount = 1;
        info.pPushConstantRanges = &range;
        if (!check(vk.CreatePipelineLayout(device, &info, nullptr, &made.layout),
                   "vkCreatePipelineLayout(frame generation)")) return false;
    }
    VkSpecializationMapEntry entries[4];
    for (uint32_t i = 0; i < 4; ++i) entries[i] = {i, i * uint32_t(sizeof(float)), sizeof(float)};
    const VkSpecializationInfo grid = {4, entries, sizeof(gen.source.grid), gen.source.grid};
    size_t size = 0;
    const uint32_t *code = genFragSpv(upscale, lut, warp, &size);
    made.pipeline = buildPipeline(code, size, made.layout, renderPass, 1, &grid);
    return made.pipeline != VK_NULL_HANDLE;
}

// Under pipelinesMutex. Those the stream may draw with as it is, so that the present thread
// finds them made.
bool Renderer::makeGenPipelines(bool warp) {
    for (int upscale = 0; upscale <= (upscalePipeline != VK_NULL_HANDLE ? 1 : 0); ++upscale) {
        const int base = upscale * FrameGeneration::kUpscale + (warp ? FrameGeneration::kWarp : 0);
        if (!makeGenPipeline(base)) return false;
        if (generation->lut.load(std::memory_order_relaxed)) makeGenPipeline(base + FrameGeneration::kLut);
    }
    return true;
}

// On the thread that sets frame generation up; the GPU is done with any made before.
bool Renderer::prepareGeneration(const framegen::DrawSource &source) {
    std::lock_guard<std::mutex> lock(generation->pipelinesMutex);
    destroyGenPipelines();
    generation->source = source;
    // Frame Warp that is offered from now on makes its own (enableFrameWarp())
    return makeGenPipelines(false) &&
           (warpApi.load(std::memory_order_acquire) == nullptr || makeGenPipelines(true));
}

void Renderer::destroyGenPipelines() {
    for (auto &made : generation->pipelines) {
        if (made.pipeline != VK_NULL_HANDLE) vk.DestroyPipeline(device, made.pipeline, nullptr);
        if (made.layout != VK_NULL_HANDLE) vk.DestroyPipelineLayout(device, made.layout, nullptr);
        made = {};
    }
}

// The device is idle and the workers have ended.
void Renderer::destroyFrameGeneration() {
    if (!generation) return;
    generation->engine.stop();
    destroyGenPipelines();
    generation.reset();
}

bool Renderer::genRuns() const {
    return generation && generation->fed && generation->fits == 1 && generation->engine.on() &&
           !generation->paused.load(std::memory_order_relaxed);
}

// The refresh a present queued now without a time of its own reaches.
int64_t Renderer::genReachedNs() const { return nextWarpVsync(nowNs() + presentTiming.leadNs()); }

// Before the draw of a new picture for the refresh `shownNs`: how far it is moved on. Only one the PC most likely sent again, for a game slower than the stream, goes on with
// the last one's motion. The codec gives every picture the same size, so the pattern alone tells.
float Renderer::genSentAgain(int64_t shownNs, bool *sentAgain) {
    *sentAgain = false;
    FrameGeneration &gen = *generation;
    // The decoder may write to the planes the GPU is done with
    gen.engine.collect(&gen.schedule);
    if (!genRuns()) return 0.0f;
    if (!gen.schedule.expectsAgain(0) || !gen.engine.moves(gen.schedule.held())) return 0.0f;
    *sentAgain = true;
    return gen.schedule.phaseAt(shownNs);
}

// After the present of slot `index`'s new picture, for the refresh `shownNs`; `sentAgain` as
// genSentAgain() said. 0 for one shown on arrival: which refreshes are free then nobody knows.
void Renderer::genPicture(int index, int64_t shownNs, bool sentAgain) {
    FrameGeneration &gen = *generation;
    gen.engine.collect(&gen.schedule);
    const Slot &slot = slots[index];
    gen.slot = index;
    gen.lastShownNs = shownNs;
    const int64_t hostUs = slot.hostPresentationTimeUs > 0 ? slot.hostPresentationTimeUs : slot.ptsUs;
    if (gen.learning > 0) --gen.learning;
    gen.schedule.onPicture(++gen.pictures, hostUs * 1000, shownNs, 0, sentAgain);
    const int64_t periodNs = presentTiming.periodNs();
    const int64_t typicalNs = gen.schedule.typicalPeriodNs();
    const bool divides = framePacingMode != HOST_TIMES_MODE || pyroVrrParts(typicalNs, periodNs) >= 2;
    // A screen without a refresh to spare still shows a slower game's pictures sent again
    const bool fills = divides && gen.schedule.worthIt(periodNs);
    const bool repeats = gen.schedule.repeats();
    if (typicalNs > 0) gen.fits = fills || repeats ? 1 : 0;
    gen.lut.store(lutActive(), std::memory_order_relaxed);
    if (gen.fits < 0 || gen.paused.load(std::memory_order_relaxed) || gen.cannot || shownNs == 0) {
        // The next one searched has nothing to do with the last
        // While it tests another search it is its own thread's
        if (gen.fed && gen.engine.on()) gen.engine.restart();
        gen.fed = false;
        return;
    }
    const int64_t timeNs = gen.schedule.searchTimeNs(periodNs);
    if (timeNs == 0) return;
    if (!gen.begun) {
        gen.begun = true;
        gen.engine.begin(timeNs, setLayout, [this](const framegen::DrawSource &source) {
            return prepareGeneration(source);
        });
    }
    gen.engine.follow(timeNs);
    if (!gen.engine.on()) return;
    gen.fed = true;

    framegen::VulkanPicture picture;
    // The Y plane is the set's first image, as the stream has it
    picture.layout = setLayout;
    picture.set = slot.descriptorSet;
    picture.width = width;
    picture.height = height;
    picture.searchTimeNs = timeNs;
    picture.frameWarp = warpDrawn.active;
    picture.onlyCompare = !fills && !repeats;
    picture.decoded.id = gen.pictures;
    std::atomic<int> *reads = &gen.reads[size_t(index)];
    reads->fetch_add(1, std::memory_order_relaxed);
    picture.decoded.keep = std::shared_ptr<const void>(reads, [](std::atomic<int> *count) {
        count->fetch_sub(1, std::memory_order_release);
    });
    gen.engine.picture(picture);
}

// Present thread: the next refresh that may show the picture on screen moved on; none while a
// newer picture or nothing is there to draw.
PyroWaveFill Renderer::genNext(int64_t now) {
    if (!genRuns()) return {};
    FrameGeneration &gen = *generation;
    // The decoder may write to the planes the GPU is done with
    gen.engine.collect(&gen.schedule);
    const int64_t periodNs = presentTiming.periodNs();
    if (gen.learning > 0 || !gen.schedule.pending(now)) return {};
    if (framePacingMode == HOST_TIMES_MODE) {
        const int64_t typicalNs = gen.schedule.typicalPeriodNs();
        return pyroNextVrrFill(gen.schedule.shownNs(), gen.lastShownNs, typicalNs, periodNs,
                               framegen::kSettlePeriods * typicalNs, presentTiming.leadNs(), now);
    }
    return pyroNextFill(gen.lastShownNs, periodNs, presentTiming.leadNs(), now,
                        presentTiming.idealNs() + gen.schedule.typicalPeriodNs());
}

// Draws slot `index`'s picture, the one on screen, moved on for that refresh. True without a draw
// when it would show nothing new or could be in the next picture's way; false when the renderer
// failed. `stale` as for presentAgain().
bool Renderer::genFill(int index, const PyroWaveFill &fill, bool *stale) {
    FrameGeneration &gen = *generation;
    const int64_t shownNs = fill.shownNs;
    // Whether or not it is drawn, the next one looked at is a later one
    gen.lastShownNs = shownNs;
    if (index != gen.slot || !genRuns()) return true;
    if (!gen.schedule.fills(shownNs, presentTiming.periodNs()) ||
        (gen.schedule.phaseAt(shownNs) > 0.0f && !gen.engine.moves(gen.schedule.held()))) return true;
    return presentAgain(index, warpApi.load(std::memory_order_acquire), shownNs, fill.desiredNs, stale);
}

// A real picture is ready ahead of its refresh, `targetNs`, and handed over at `submitNs`: the
// refreshes before that go on with the picture on screen, in the swapchain the real one holds an
// image of. False when the renderer failed.
bool Renderer::genFillBefore(int64_t targetNs, int64_t submitNs) {
    bool stale = false;
    while (true) {
        const PyroWaveFill fill = genNext(nowNs());
        if (fill.shownNs == 0 || fill.shownNs > targetNs - presentTiming.periodNs() / 2 ||
            fill.wakeNs + framegen::kDrawNs > submitNs) return true;
        int index;
        {
            std::unique_lock<std::mutex> lock(slotMutex);
            const auto stopping = [this] { return stopPresenter || failed; };
            const int64_t remainingNs = fill.wakeNs - nowNs();
            if (remainingNs > 0) stopCv.wait_for(lock, std::chrono::nanoseconds(remainingNs), stopping);
            if (stopping()) return true;
            index = schedule.beginKept();
        }
        // The decoder needed its planes
        if (index < 0) return true;
        const bool ok = genFill(index, fill, &stale);
        {
            std::lock_guard<std::mutex> lock(slotMutex);
            schedule.finishKept();
        }
        if (!ok) return false;
        if (stale) return true;
    }
}

// For a draw of the picture on screen, moved on by `phase` periods: records what it still needs,
// before the render pass. Null when it cannot be moved now; it is then drawn as it came.
// `make`: its pipeline may be made for it, which a new picture does not wait for.
const FrameGeneration::Pipeline *Renderer::genBegin(VkCommandBuffer cmd, int variant, float phase, bool make) {
    if (phase <= 0.0f || !genRuns()) return nullptr;
    FrameGeneration &gen = *generation;
    std::unique_lock<std::mutex> lock(gen.pipelinesMutex, std::try_to_lock);
    // A colour LUT chosen during the stream makes its pipeline here, as its own
    if (!lock.owns_lock() || (!make && gen.pipelines[variant].pipeline == VK_NULL_HANDLE) ||
        !makeGenPipeline(variant)) return nullptr;
    gen.engine.beginFill(cmd);
    return gen.engine.motion(cmd, gen.schedule.held()) ? &gen.pipelines[variant] : nullptr;
}

// What Java shows (DeviceFrameGeneration): state, why it is off, search, GPU time, predicted
// pictures since the last call, whether the screen has refreshes for them, width and height searched,
// 1 when that search stands in for the one asked for.
void Renderer::takeFrameGeneration(int64_t numbers[9]) {
    framegen::Status status{framegen::State::Off, framegen::Off::Unsupported};
    if (generation && !generation->cannot) status = generation->engine.status();
    numbers[0] = int64_t(status.state);
    numbers[1] = int64_t(status.why);
    numbers[2] = status.search;
    numbers[3] = status.costNs;
    numbers[4] = generation ? generation->predicted.exchange(0) : 0;
    numbers[5] = generation ? generation->fits.load() : -1;
    numbers[6] = status.searched.width;
    numbers[7] = status.searched.height;
    numbers[8] = status.standsIn;
}

}  // namespace pyrowave_renderer
