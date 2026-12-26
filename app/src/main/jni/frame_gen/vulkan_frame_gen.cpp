// Frame generation with Vulkan: the work for each picture, on the renderer's thread.
#include "vulkan_frame_gen.h"
#include "self_test.h"

#include <unistd.h>

#include <android/log.h>
#include <time.h>

#include <algorithm>
#include <cstring>

namespace framegen {

namespace {

// FrameGen's flags (passes.hlsl)
constexpr uint32_t kLast = 1;
constexpr uint32_t kLessCamera = 2;
constexpr uint64_t kWrittenNs = 500'000'000;
constexpr int64_t kSettledPictures = 600;

int64_t nowNs() {
    timespec t {};
    clock_gettime(CLOCK_MONOTONIC, &t);
    return int64_t(t.tv_sec) * 1'000'000'000 + t.tv_nsec;
}

}  // namespace

void VulkanFrameGen::barrier(VkCommandBuffer commands, VkPipelineStageFlags from, VkAccessFlags wrote,
                             VkPipelineStageFlags to, VkAccessFlags reads) {
    VkMemoryBarrier memory {VK_STRUCTURE_TYPE_MEMORY_BARRIER};
    memory.srcAccessMask = wrote;
    memory.dstAccessMask = reads;
    vk_.vkCmdPipelineBarrier(commands, from, to, 0, 1, &memory, 0, nullptr, 0, nullptr);
}

// Once everything before it is done, so neither stamp counts another's work.
void VulkanFrameGen::stamp(VkCommandBuffer commands, uint32_t query) {
    if (queries_) vk_.vkCmdWriteTimestamp(commands, VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, queries_, query);
}

int64_t VulkanFrameGen::stamped(uint32_t first) const {
    uint64_t ticks[2] = {};
    if (!queries_ || vk_.vkGetQueryPoolResults(context_.device, queries_, first, 2, sizeof(ticks), ticks, sizeof(ticks[0]),
                                               VK_QUERY_RESULT_64_BIT) != VK_SUCCESS) {
        return -1;
    }
    return static_cast<int64_t>(static_cast<double>(ticksBetween(ticks[0], ticks[1], tickMask_)) * double(tickNs_));
}

// A fence behind all the queue has so far; false while the last one there still waits.
bool VulkanFrameGen::submitFront() {
    if (vk_.vkGetFenceStatus(context_.device, front_) != VK_SUCCESS ||
            vk_.vkResetFences(context_.device, 1, &front_) != VK_SUCCESS) {
        return false;
    }
    std::lock_guard<std::mutex> lock(*context_.queueMutex);
    return vk_.vkQueueSubmit(context_.queue, 0, nullptr, front_) == VK_SUCCESS;
}

// Level by level, each a 2x2 mean of the one before.
void VulkanFrameGen::makeMips(VkCommandBuffer commands, int luma) {
    const Image& image = lumas_[size_t(luma)];
    int32_t width = static_cast<int32_t>(image.width), height = static_cast<int32_t>(image.height);
    for (uint32_t level = 1; level < kMips; ++level) {
        VkImageBlit blit {};
        blit.srcSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, level - 1, 0, 1};
        blit.srcOffsets[1] = {width, height, 1};
        width = std::max(width / 2, 1);
        height = std::max(height / 2, 1);
        blit.dstSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, level, 0, 1};
        blit.dstOffsets[1] = {width, height, 1};
        vk_.vkCmdBlitImage(commands, image.image, VK_IMAGE_LAYOUT_GENERAL, image.image, VK_IMAGE_LAYOUT_GENERAL, 1,
                           &blit, VK_FILTER_LINEAR);
        barrier(commands, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_ACCESS_TRANSFER_WRITE_BIT,
                VK_PIPELINE_STAGE_TRANSFER_BIT | VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                VK_ACCESS_TRANSFER_READ_BIT | VK_ACCESS_SHADER_READ_BIT);
    }
}

VulkanFrameGen::Shared* VulkanFrameGen::freeShared() {
    for (Shared& shared : shared_) {
        if (shared.image.image && shared.held.use_count() == 1) return &shared;
    }
    return nullptr;
}

// A luma at half size, its second level, for the driver's search, and given over to it.
void VulkanFrameGen::share(VkCommandBuffer commands, int luma, const Shared& into) {
    VkImageMemoryBarrier ours {VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER};
    ours.dstAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
    // What it held is written over whole
    ours.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
    ours.newLayout = VK_IMAGE_LAYOUT_GENERAL;
    ours.srcQueueFamilyIndex = ours.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    ours.image = into.image.image;
    ours.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    vk_.vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 0, nullptr, 0,
                             nullptr, 1, &ours);
    VkImageBlit blit {};
    blit.srcSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 1, 0, 1};
    blit.dstSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
    blit.srcOffsets[1] = blit.dstOffsets[1] = {static_cast<int32_t>(into.image.width),
                                               static_cast<int32_t>(into.image.height), 1};
    vk_.vkCmdBlitImage(commands, lumas_[size_t(luma)].image, VK_IMAGE_LAYOUT_GENERAL, into.image.image,
                       VK_IMAGE_LAYOUT_GENERAL, 1, &blit, VK_FILTER_NEAREST);
    VkImageMemoryBarrier theirs = ours;
    theirs.srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
    theirs.dstAccessMask = 0;
    theirs.oldLayout = VK_IMAGE_LAYOUT_GENERAL;
    theirs.srcQueueFamilyIndex = context_.queueFamily;
    theirs.dstQueueFamilyIndex = VK_QUEUE_FAMILY_FOREIGN_EXT;
    vk_.vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, 0, 0,
                             nullptr, 0, nullptr, 1, &theirs);
}

void VulkanFrameGen::drawLuma(VkCommandBuffer commands, const VulkanPicture& picture, int into) {
    const Image& luma = lumas_[size_t(into)];
    VkRenderPassBeginInfo pass {VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO};
    pass.renderPass = lumaPass_;
    pass.framebuffer = luma.framebuffer;
    pass.renderArea.extent = {width_, height_};
    vk_.vkCmdBeginRenderPass(commands, &pass, VK_SUBPASS_CONTENTS_INLINE);
    vk_.vkCmdBindPipeline(commands, VK_PIPELINE_BIND_POINT_GRAPHICS, lumaPipeline_);
    vk_.vkCmdBindDescriptorSets(commands, VK_PIPELINE_BIND_POINT_GRAPHICS, lumaLayout_, 0, 1, &picture.set, 0, nullptr);
    float push[12] = {};
    memcpy(push, picture.place, sizeof(picture.place));
    memcpy(push + 4, picture.weights, sizeof(picture.weights));
    // One filtered sample covers two by two pixels; a picture made smaller by more takes four,
    // each in the middle of its quarter
    const float covers = picture.place[2] * static_cast<float>(picture.width) / static_cast<float>(width_);
    if (covers > 2.5f) {
        push[8] = picture.place[2] / static_cast<float>(width_) * 0.25f;
        push[9] = picture.place[3] / static_cast<float>(height_) * 0.25f;
    }
    vk_.vkCmdPushConstants(commands, lumaLayout_, VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0,
                           sizeof(push), push);
    vk_.vkCmdDraw(commands, 3, 1, 0, 0);
    vk_.vkCmdEndRenderPass(commands);
    makeMips(commands, into);
}

void VulkanFrameGen::dispatch(VkCommandBuffer commands, Pass pass, VkDescriptorSet read, Target into, uint32_t level,
                              uint32_t flags, uint32_t groupsX, uint32_t groupsY) {
    vk_.vkCmdBindPipeline(commands, VK_PIPELINE_BIND_POINT_COMPUTE, pipelines_[size_t(pass)]);
    const VkDescriptorSet sets[3] = {read, writes_[size_t(into)], constantSet_};
    const uint32_t constants = (level * 4 + flags) * constantStride_;
    vk_.vkCmdBindDescriptorSets(commands, VK_PIPELINE_BIND_POINT_COMPUTE, computeLayout_, 0, 3, sets, 1, &constants);
    vk_.vkCmdDispatch(commands, groupsX, groupsY, 1);
    barrier(commands, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, VK_ACCESS_SHADER_WRITE_BIT,
            VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, VK_ACCESS_SHADER_READ_BIT);
}

// One of the design's steps for the luma at `ring`, in their order there.
void VulkanFrameGen::step(VkCommandBuffer commands, int ring, int index, uint32_t flags) {
    const auto up = [](uint32_t length, uint32_t by) { return (length + by - 1) / by; };
    const int now = ring & 1;
    struct Step {
        Pass pass;
        Target into;
        uint32_t level, groupsX, groupsY;
    };
    const uint32_t blocksX = up(columns_, 8), blocksY = up(rows_, 8);
    const uint32_t cellsX = up(width_, 8), cellsY = up(height_, 8);
    const Step steps[kSteps] = {
            {kCoarsePass, kCoarseA, 4, up(width_, 128 * kCoarseGroup), up(height_, 128 * kCoarseGroup)},
            {kCoarsePass, kCoarseB, 3, up(width_, 64 * kCoarseGroup), up(height_, 64 * kCoarseGroup)},
            {kSearchPass, kCoarseA, 2, up(width_, 256), up(height_, 256)},
            {kSearchPass, kCoarseB, 1, up(width_, 128), up(height_, 128)},
            {kSearchPass, kFound, 0, up(width_, 128), up(height_, 128)},
            {kCellsPass, kCells, 0, up(cellsX, 2), up(cellsY, 2)},
            {kHudPass, now ? kHud1 : kHud0, 0, up(cellsX, 8), up(cellsY, 8)},
            {kMiddlePass, kMiddle, 0, 1, 1},
            {kFillPass, now ? kFilled1 : kFilled0, 0, blocksX, blocksY},
            {kErrorsPass, kErrors, 0, blocksX, blocksY},
            {kGatePass, kGate, 0, blocksX, blocksY},
            {kFinishPass, now ? kMotion1 : kMotion0, 0, blocksX, blocksY},
            {kComparePass, kCompared, 0, 1, 1}};
    const Step& s = steps[index];
    dispatch(commands, s.pass, reads_[size_t(ring)][size_t(index)], s.into, s.level, flags, s.groupsX, s.groupsY);
}

// From the vectors found to what the draw reads.
void VulkanFrameGen::check(VkCommandBuffer commands, Known* picture) {
    const uint32_t flags = (picture->lastMoved ? kLast : 0) | (picture->frameWarp ? kLessCamera : 0);
    for (int i = kMiddleStep; i <= kFinishStep; ++i) step(commands, picture->ring, i, flags);
    picture->moved = true;
}

// Whether the newest luma shows anything the one before did not, for collect().
void VulkanFrameGen::compare(VkCommandBuffer commands, const Buffer& answer) {
    step(commands, newest_.ring, kCompareStep, 0);
    barrier(commands, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, VK_ACCESS_SHADER_WRITE_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT,
            VK_ACCESS_TRANSFER_READ_BIT);
    VkBufferImageCopy copy {};
    copy.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
    copy.imageExtent = {1, 1, 1};
    vk_.vkCmdCopyImageToBuffer(commands, targets_[kCompared].image, VK_IMAGE_LAYOUT_GENERAL, answer.buffer, 1, &copy);
    barrier(commands, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_ACCESS_TRANSFER_WRITE_BIT, VK_PIPELINE_STAGE_HOST_BIT,
            VK_ACCESS_HOST_READ_BIT);
}

// Picture `id` is the one before it again: that one is the newest, and the next is compared with it.
// Too late once the next is there.
void VulkanFrameGen::giveBack(int64_t id) {
    if (newest_.count == 0 || newest_.id != id || before_.count == 0) return;
    newest_ = std::move(before_);
    before_ = {};
    if (pushedShows_ == id) pushedShows_ = newest_.id;
}

VulkanFrameGen::Known* VulkanFrameGen::known(int64_t id) {
    for (Known* picture : {&newest_, &before_}) {
        if (picture->count > 1 && picture->id == id) return picture;
    }
    return nullptr;
}

// Whether a driver's search found the motion that led to `picture`; it is kept from then on.
bool VulkanFrameGen::answered(Known* picture) {
    if (!qualcomm_ || !picture->pushed) return false;
    SearchAnswer latest;
    if (!picture->answer.buffer && qualcomm_->latest(&latest) && latest.newestId == picture->id &&
            latest.previousId == picture->searchedId) {
        picture->answer = std::move(latest);
    }
    return picture->answer.buffer != nullptr;
}

// A driver's answer as the vectors found, taken over from its owner and given back.
void VulkanFrameGen::take(VkCommandBuffer commands, const SearchAnswer& answer, Answer* imported) {
    VkImageMemoryBarrier ours {VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER};
    ours.dstAccessMask = VK_ACCESS_SHADER_READ_BIT;
    ours.oldLayout = ours.newLayout = VK_IMAGE_LAYOUT_GENERAL;
    ours.srcQueueFamilyIndex = VK_QUEUE_FAMILY_FOREIGN_EXT;
    ours.dstQueueFamilyIndex = context_.queueFamily;
    ours.image = imported->image.image;
    ours.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    vk_.vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, 0, 0,
                             nullptr, 0, nullptr, 1, &ours);
    dispatch(commands, kTakePass, imported->set, kFound, 0, 0, (columns_ + 7) / 8, (rows_ + 7) / 8);
    VkImageMemoryBarrier theirs = ours;
    theirs.srcAccessMask = 0;
    theirs.dstAccessMask = 0;
    std::swap(theirs.srcQueueFamilyIndex, theirs.dstQueueFamilyIndex);
    vk_.vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, 0, 0,
                             nullptr, 0, nullptr, 1, &theirs);
    // Until the draws that may read it are through; the oldest is by now
    held_[heldNext_++ % held_.size()] = answer.keep;
}

void VulkanFrameGen::collect(FillSchedule* schedule) {
    // While it tests a search they are its own thread's
    if (state_.load(std::memory_order_acquire) == State::Testing) return;
    // Switched off with work under way, that is still let finish: it holds a picture of the decoder's
    for (size_t i = 0; i < jobs_.size(); ++i) {
        Job& job = jobs_[i];
        if (!job.busy || vk_.vkGetFenceStatus(context_.device, job.fence) != VK_SUCCESS) continue;
        spend(kOwnPasses, timer_ ? timer_->lastNs() : std::max<int64_t>(stamped(static_cast<uint32_t>(i) * 2), 0));
        job.busy = false;
        job.keep.reset();
        if (job.compares == 0) continue;
        const uint16_t* halves = static_cast<const uint16_t*>(job.answer.mapped);
        const bool again = api_->is_new(halfToFloat(halves[0]), job.moved ? halfToFloat(halves[1]) : 0.0f) == 0;
        if (again) giveBack(job.compares);
        schedule->told(job.compares, again);
        job.compares = 0;
    }
    for (uint32_t i = 0; i < kFills; ++i) {
        const int64_t took = filled_[i] ? stamped((kJobs + i) * 2) : -1;
        if (took < 0) continue;
        spend(kFillDraws, took);
        filled_[i] = false;
    }
}

void VulkanFrameGen::logCost(const char* why) {
    const auto each = [&](Spent on) {
        return double(spentNs_[on]) / 1e6 / double(std::max<int64_t>(spentPictures_, 1));
    };
    __android_log_print(ANDROID_LOG_INFO, "FrameGen",
                        "Frame generation: %s, %.2f ms a picture (passes %.2f, driver %.2f, draws %.2f)", why,
                        double(guard_.averageNs()) / 1e6, each(kOwnPasses), each(kDriver), each(kFillDraws));
}

VulkanFrameGen::Job* VulkanFrameGen::freeJob() {
    for (Job& job : jobs_) {
        if (!job.busy && job.awaited.use_count() == 1) return &job;
    }
    return nullptr;
}

void VulkanFrameGen::restart() {
    newest_ = {};
    before_ = {};
    pushedId_ = pushedShows_ = 0;
    for (Job& job : jobs_) job.compares = 0;
    if (qualcomm_) qualcomm_->restart();
}

void VulkanFrameGen::picture(const VulkanPicture& picture) {
    // The decoder's own picture alone has one, and only the driver's search reads that
    struct Fence {
        int fd;
        ~Fence() { if (fd >= 0) close(fd); }
    } fence {picture.decoded.fence};
    if (!on()) return;
    if (qualcomm_) {
        const std::string failure = qualcomm_->failure();
        if (!failure.empty()) {
            __android_log_print(ANDROID_LOG_WARN, "FrameGen", "Frame generation: %s stopped: %s",
                                api_->search_name(FRAME_GEN_SEARCH_QUALCOMM), failure.c_str());
            plan_.driverFailed();
            again(Again::DriverFailed, picture.searchTimeNs);
            return;
        }
    }
    // Without time stamps nothing counts the draws. Once all of it is too much the queue grows longer: the
    // work for the last two pictures is not done yet
    if (timer_ && std::count_if(jobs_.begin(), jobs_.end(), [](const Job& job) { return job.busy; }) > 1) {
        pictureCostNs_ = std::max(pictureCostNs_, picture.searchTimeNs);
    }
    if (guard_.tooMuch(nowNs(), pictureCostNs_, picture.searchTimeNs)) {
        // Chosen for a slower refresh, or the GPU's clock fell since
        logCost("too much");
        if (plan_.canAdvance()) {
            again(Again::TooSlow, picture.searchTimeNs);
        } else {
            off(Off::TooSlow, "it took too much of the GPU for too long");
        }
        return;
    }
    costNs_ = guard_.averageNs();
    pictureCostNs_ = 0;
    // Once a stream, for the support file: what it takes when it has settled
    if (++spentPictures_ == kSettledPictures) logCost("settled");

    Job* job = freeJob();
    if (!job || !lumaPipeline(picture.layout)) {
        // The GPU is behind: this picture is left out, and the next has nothing to be compared with
        restart();
        return;
    }
    // Its motion may still be drawn for a repeat, when a driver's search is at the next one
    if (!newest_.moved) answered(&newest_);
    // The first luma stands in for the missing ones
    const bool first = newest_.count == 0;
    before_ = std::move(newest_);
    newest_ = {};
    newest_.id = picture.decoded.id;
    newest_.ring = first ? 0 : (before_.ring + 1) % kLumas;
    newest_.count = before_.count + 1;
    newest_.lastMoved = before_.moved && before_.count > 1;
    newest_.frameWarp = picture.frameWarp;

    const VkCommandBuffer commands = job->commands;
    const uint32_t query = static_cast<uint32_t>(job - jobs_.data()) * 2;
    vk_.vkResetCommandBuffer(commands, 0);
    VkCommandBufferBeginInfo begin {VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
    begin.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    vk_.vkBeginCommandBuffer(commands, &begin);
    if (queries_) vk_.vkCmdResetQueryPool(commands, queries_, query, 2);
    // After the last draw that read the HUD and the motion
    barrier(commands, VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT | VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
            VK_ACCESS_SHADER_WRITE_BIT, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
            VK_ACCESS_SHADER_READ_BIT | VK_ACCESS_SHADER_WRITE_BIT);
    stamp(commands, query);
    VkImageMemoryBarrier ours {VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER};
    if (picture.foreign) {
        ours.dstAccessMask = VK_ACCESS_SHADER_READ_BIT;
        ours.oldLayout = VK_IMAGE_LAYOUT_GENERAL;
        ours.newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
        ours.srcQueueFamilyIndex = VK_QUEUE_FAMILY_FOREIGN_EXT;
        ours.dstQueueFamilyIndex = context_.queueFamily;
        ours.image = picture.foreign;
        ours.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        // After the picture's own draw, which waited for the decoder
        vk_.vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT, VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT, 0, 0,
                                 nullptr, 0, nullptr, 1, &ours);
    }
    for (int i = 0; i < (first ? kLumas : 1); ++i) drawLuma(commands, picture, first ? i : newest_.ring);
    if (picture.foreign) {
        VkImageMemoryBarrier theirs = ours;
        theirs.srcAccessMask = 0;
        theirs.dstAccessMask = 0;
        std::swap(theirs.oldLayout, theirs.newLayout);
        std::swap(theirs.srcQueueFamilyIndex, theirs.dstQueueFamilyIndex);
        vk_.vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT, VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, 0,
                                 0, nullptr, 0, nullptr, 1, &theirs);
    }
    const bool searches = !picture.onlyCompare;
    const bool driver = searches && search_ == FRAME_GEN_SEARCH_QUALCOMM;
    // With none free the search leaves this picture out
    Shared* const shared = driver && buffers_ == Buffers::Drawn ? freeShared() : nullptr;
    if (shared) share(commands, newest_.ring, *shared);
    if (!first) {
        const int ring = newest_.ring;
        if (searches) {
            if (!driver) {
                for (int i = 0; i < kCellsStep; ++i) step(commands, ring, i, newest_.lastMoved ? kLast : 0);
            }
            for (const int i : {kCellsStep, kHudStep}) step(commands, ring, i, before_.hud ? kLast : 0);
            newest_.hud = true;
        }
        // Held still a repeat has no error, whatever the vectors: those may come later
        if (searches && !driver) check(commands, &newest_); else step(commands, ring, kErrorsStep, 0);
        compare(commands, job->answer);
        job->moved = newest_.moved;
    }
    stamp(commands, query + 1);
    const bool timed = timer_ && spentPictures_ % kTimedEvery == 0 && timer_->idle() && submitFront();
    bool submitted = vk_.vkEndCommandBuffer(commands) == VK_SUCCESS &&
                     vk_.vkResetFences(context_.device, 1, &job->fence) == VK_SUCCESS;
    if (submitted) {
        VkSubmitInfo submit {VK_STRUCTURE_TYPE_SUBMIT_INFO};
        submit.commandBufferCount = 1;
        submit.pCommandBuffers = &commands;
        std::lock_guard<std::mutex> lock(*context_.queueMutex);
        submitted = vk_.vkQueueSubmit(context_.queue, 1, &submit, job->fence) == VK_SUCCESS;
    }
    if (!submitted) {
        off(Off::Unsupported, "the GPU refused its work");
        return;
    }
    job->busy = true;
    job->keep = picture.decoded.keep;
    job->compares = first ? 0 : newest_.id;
    if (timed) {
        const auto done = [this](VkFence of) {
            return vk_.vkWaitForFences(context_.device, 1, &of, VK_TRUE, kWrittenNs) == VK_SUCCESS;
        };
        timer_->time([done, front = front_] { return done(front); },
                     [done, fence = job->fence, awaited = job->awaited] { return done(fence); });
    }
    if (shared) {
        SearchPicture drawn;
        drawn.buffer = shared->buffer.get();
        drawn.id = newest_.id;
        drawn.keep = shared->held;
        drawn.written = [this, fence = job->fence, awaited = job->awaited] {
            return vk_.vkWaitForFences(context_.device, 1, &fence, VK_TRUE, kWrittenNs) == VK_SUCCESS;
        };
        push(std::move(drawn));
    } else if (driver && buffers_ == Buffers::Decoder) {
        push(picture.decoded);
        fence.fd = -1;
    }
}

// The newest picture for the driver's search, which compares it with the last one it was given: the
// one before, or that sent again. When that one was left out, there is nothing to compare it with.
void VulkanFrameGen::push(SearchPicture picture) {
    const bool follows = before_.count > 0 && pushedShows_ == before_.id;
    if (!follows) qualcomm_->restart();
    newest_.searchedId = follows ? pushedId_ : 0;
    newest_.pushed = follows;
    pushedId_ = pushedShows_ = newest_.id;
    qualcomm_->push(std::move(picture));
}

bool VulkanFrameGen::moves(int64_t id) {
    if (!on()) return false;
    Known* const picture = known(id);
    return picture && (picture->moved || answered(picture));
}

bool VulkanFrameGen::motion(VkCommandBuffer commands, int64_t id) {
    if (!moves(id)) return false;
    Known* const picture = known(id);
    if (!picture->moved) {
        Answer* const imported = import(picture->answer.buffer);
        if (!imported) return false;
        barrier(commands, VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT | VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                VK_ACCESS_SHADER_WRITE_BIT, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                VK_ACCESS_SHADER_READ_BIT | VK_ACCESS_SHADER_WRITE_BIT);
        take(commands, picture->answer, imported);
        check(commands, picture);
        spend(kDriver, picture->answer.tookNs);
        picture->answer = {};
    }
    drawTurn_ = size_t(picture->ring & 1);
    // Here rather than after the passes: a real picture reads none of this and waits for none of it
    barrier(commands, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, VK_ACCESS_SHADER_WRITE_BIT,
            VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT, VK_ACCESS_SHADER_READ_BIT);
    return true;
}

void VulkanFrameGen::beginFill(VkCommandBuffer commands) {
    if (!queries_ || !on()) return;
    fill_ = (fill_ + 1) % kFills;
    filled_[fill_] = false;
    vk_.vkCmdResetQueryPool(commands, queries_, (kJobs + fill_) * 2, 2);
    stamp(commands, (kJobs + fill_) * 2);
}

void VulkanFrameGen::endFill(VkCommandBuffer commands) {
    if (!queries_ || !on()) return;
    stamp(commands, (kJobs + fill_) * 2 + 1);
    filled_[fill_] = true;
}

}  // namespace framegen
