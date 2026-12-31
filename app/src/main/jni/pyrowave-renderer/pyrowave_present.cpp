// SPDX-License-Identifier: GPL-3.0-only
// Adapted from joemossjr16/artemis-android-pyrowave 387d3a5c.
// Modified 2026-12-26 for RamazanKara/Rubylight to report the first picture without blocking submission.
// Modified 2026-12-28 for RamazanKara/Rubylight to retire direct draws without waiting on the window.
// PyroWave frame/chunk submission, decode worker, present worker and draw command recording.

#include "pyrowave_renderer_internal.h"
#include "../shared_present.h"

namespace pyrowave_renderer {

int Renderer::submit(const uint8_t *data, size_t length, int64_t ptsUs, int64_t hostPresentationTimeUs,
           int64_t vsyncNs, int64_t intervalNs) {
    if (failed) return SUBMIT_ERROR;
    if (needsDisplayClock()) {
        SubmissionDiagnostics::Stage timing(submissionDiagnostics, SubmissionDiagnostics::CLOCK);
        // The presenter alone updates the scheduler. Copy the display callback's
        // timestamps without calling into Vulkan or waiting for presentation here.
        std::lock_guard<std::mutex> lock(clockMutex);
        displayClockNs = vsyncNs;
        displayClockIntervalNs = intervalNs;
    }
    {
        SubmissionDiagnostics::Stage timing(submissionDiagnostics, SubmissionDiagnostics::PARSE);
        // Records that came early (pushChunks) are in the decoder already; a frame whose
        // chunks were not the frame, or that had none, is pushed whole as before.
        bool pushed = false;
        countEarly(records.submitFrame(data, length, [this] { pyrowave_decoder_clear(decoder); },
                                       [this, data, length] { return pushFrame(data, length); },
                                       sdkPush(), pushed));
        lastRecordLossPercent.store(records.lossPercent, std::memory_order_relaxed);
        if (!pushed) return SUBMIT_SKIPPED;
        // Intra-only: a frame missing packets still decodes, with lost detail.
        if (!pyrowave_decoder_decode_is_ready(decoder, false)) {
            return SUBMIT_SKIPPED;
        }
    }
    // Parse every frame before dropping for capacity: record framing can carry
    // recovery information that the next frame still needs.
    int index;
    {
        SubmissionDiagnostics::Stage timing(submissionDiagnostics, SubmissionDiagnostics::SLOT);
        std::lock_guard<std::mutex> lock(slotMutex);
        index = reserveDecodeSlot();
    }
    if (failed) {
        decodeReady.notify_all();
        slotReady.notify_all();
        stopCv.notify_all();
        return SUBMIT_ERROR;
    }
    if (index < 0) return SUBMIT_BUSY;
    if (decodeFrame(index, ptsUs, hostPresentationTimeUs)) {
        if (warpNumbered) {
            // Frame Warp: the host's number for this picture (noteFrameNumber())
            warpSlots[index].frameNumber = warpNextFrame;
            warpNextFrame = -1;
        }
        {
            SubmissionDiagnostics::Stage timing(submissionDiagnostics, SubmissionDiagnostics::PUBLISH);
            {
                std::lock_guard<std::mutex> lock(slotMutex);
                pendingDecodes.push_back(index);
            }
            decodeReady.notify_one();
            decodeStats.frames++;
        }
        {
            SubmissionDiagnostics::Stage timing(submissionDiagnostics, SubmissionDiagnostics::STATS);
            logDecodeStatsIfDue(nowUs());
        }
        return SUBMIT_OK;
    }
    {
        std::lock_guard<std::mutex> lock(slotMutex);
        failed = true;
    }
    decodeReady.notify_all();
    slotReady.notify_all();
    stopCv.notify_all();
    return SUBMIT_ERROR;
}

// Packets of the next frame while it arrives (the Rust engine's early chunks, a batch of
// [length][flags][payload] at a time, on the thread that submits): their records go to
// the SDK now, so submit() has only the header and the last records to push.
void Renderer::pushChunks(const uint8_t *data, size_t length, bool first) {
    if (failed) return;
    records.pushChunks(data, length, first, [this] { pyrowave_decoder_clear(decoder); }, sdkPush());
}


void Renderer::countEarly(int result) {
    if (result == RP_PYROWAVE_EARLY_DONE) decodeStats.earlyDone++;
    else if (result == RP_PYROWAVE_EARLY_FALLBACK) decodeStats.earlyFallback++;
    else decodeStats.earlyWhole++;
}

bool Renderer::pushFrame(const uint8_t *data, size_t length) {
    auto push = sdkPush();
    if (length >= 4 && pyroReadLe32(data) == 0) {
        const bool ok = records.pushFrame(data, length, push);
        lastRecordLossPercent.store(records.lossPercent, std::memory_order_relaxed);
        return ok;
    }
    records.lossPercent = 0;
    lastRecordLossPercent.store(0.0f, std::memory_order_relaxed);
    return pushPyroWaveFrame(data, length, push);
}

// Where the decoder writes the planes: compute storage writes, or colour
// attachment writes for the fragment path.
VkPipelineStageFlags Renderer::decodeWriteStage() const {
    return fragmentPath ? VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT : VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT;
}

VkAccessFlags Renderer::decodeWriteAccess() const {
    return fragmentPath ? VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT : VK_ACCESS_SHADER_WRITE_BIT;
}

void Renderer::planeBarrier(VkCommandBuffer cmd, const Slot &slot, VkPipelineStageFlags srcStage, VkAccessFlags srcAccess,
                  VkPipelineStageFlags dstStage, VkAccessFlags dstAccess, VkImageLayout oldLayout) {
    VkImageMemoryBarrier barriers[3] = {};
    for (int i = 0; i < 3; ++i) {
        barriers[i].sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER;
        barriers[i].srcAccessMask = srcAccess;
        barriers[i].dstAccessMask = dstAccess;
        barriers[i].oldLayout = oldLayout;
        barriers[i].newLayout = VK_IMAGE_LAYOUT_GENERAL;
        barriers[i].srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        barriers[i].dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        barriers[i].image = slot.planes[i].image;
        barriers[i].subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    }
    vk.CmdPipelineBarrier(cmd, srcStage, dstStage, 0, 0, nullptr, 0, nullptr, 3, barriers);
}

// Called with slotMutex held once workers exist. Never wait for a plane
// or build a queue of stale input frames behind a busy GPU.
int Renderer::reserveDecodeSlot() {
    return schedule.reserve([this](int index) {
        const VkResult status = vk.GetFenceStatus(device, slots[index].drawFence);
        if (status == VK_NOT_READY) return false;
        if (generation && generation->reads[size_t(index)].load(std::memory_order_acquire) != 0) return false;
        if (status != VK_SUCCESS) {
            check(status, "draw fence status");
            failed = true;
            return false;
        }
        return true;
    });
}

bool Renderer::waitForDecode(int index) {
    if (legacySync) {
        return check(vk.WaitForFences(device, 1, &slots[index].decodeFence, VK_TRUE, FENCE_TIMEOUT_NS),
                     "decode completion");
    }
    VkSemaphoreWaitInfo info = {VK_STRUCTURE_TYPE_SEMAPHORE_WAIT_INFO};
    info.semaphoreCount = 1;
    info.pSemaphores = &decodeTimeline;
    info.pValues = &slots[index].decodeValue;
    return check(vk.WaitSemaphores(device, &info, FENCE_TIMEOUT_NS), "decode completion");
}

// legacySync: consume the binary semaphore PyroWave signaled after the decode, and
// signal the slot's fence. PyroWave flushes its batched commands only when it signals,
// so the decode is on the queue before this wait. The wait covers all commands and all
// later work on this one shared queue, ordering the next decode and the draw after it.
bool Renderer::signalDecodeFence(Slot &slot) {
    const VkPipelineStageFlags stage = VK_PIPELINE_STAGE_ALL_COMMANDS_BIT;
    VkSubmitInfo completion = {VK_STRUCTURE_TYPE_SUBMIT_INFO};
    completion.waitSemaphoreCount = 1;
    completion.pWaitSemaphores = &decodeSemaphore;
    completion.pWaitDstStageMask = &stage;
    std::lock_guard<std::mutex> lock(decodeQueueMutex);
    return check(vk.ResetFences(device, 1, &slot.decodeFence), "reset decode fence") &&
           check(vk.QueueSubmit(decodeQueue, 1, &completion, slot.decodeFence), "decode completion fence");
}

// Only the submission thread enters PyroWave. The SDK owns its command
// buffers and tracks their staging/query/frame-context lifetimes itself.
bool Renderer::decodeFrame(int index, int64_t ptsUs, int64_t hostPresentationTimeUs) {
    Slot &slot = slots[index];
    if (lastDecodeValue != 0 && !legacySync) {
        SubmissionDiagnostics::Stage timing(submissionDiagnostics, SubmissionDiagnostics::ORDER);
        // PyroWave's fragment acquire wait only covers color output.
        // Order transfers and dequantization too: those reuse decoder
        // storage from the preceding frame. This is a GPU-side wait.
        VkTimelineSemaphoreSubmitInfo timelineInfo = {VK_STRUCTURE_TYPE_TIMELINE_SEMAPHORE_SUBMIT_INFO};
        timelineInfo.waitSemaphoreValueCount = 1;
        timelineInfo.pWaitSemaphoreValues = &lastDecodeValue;
        const VkPipelineStageFlags stage = VK_PIPELINE_STAGE_ALL_COMMANDS_BIT;
        VkSubmitInfo ordering = {VK_STRUCTURE_TYPE_SUBMIT_INFO};
        ordering.pNext = &timelineInfo;
        ordering.waitSemaphoreCount = 1;
        ordering.pWaitSemaphores = &decodeTimeline;
        ordering.pWaitDstStageMask = &stage;
        std::lock_guard<std::mutex> lock(decodeQueueMutex);
        if (!check(vk.QueueSubmit(decodeQueue, 1, &ordering, VK_NULL_HANDLE), "order consecutive decodes")) return false;
    }
    pyrowave_gpu_buffers buffers = {};
    for (int i = 0; i < 3; ++i) {
        auto &view = buffers.planes[i];
        view.image = slot.planes[i].image;
        view.width = slot.planes[i].width;
        view.height = slot.planes[i].height;
        view.image_format = planeFormat();
        view.view_format = planeFormat();
        view.aspect = VK_IMAGE_ASPECT_COLOR_BIT;
        view.swizzle = VK_COMPONENT_SWIZZLE_IDENTITY;
        view.layout = VK_IMAGE_LAYOUT_GENERAL;
    }
    const uint64_t value = lastDecodeValue + 1;
    pyrowave_gpu_sync_operation release = {};
    // A value of 0 makes PyroWave treat the semaphore as binary.
    release.sync = legacySync ? pyrowave_sync_point{decodeSemaphore, 0} :
                                pyrowave_sync_point{decodeTimeline, value};
    pyrowave_result result;
    {
        SubmissionDiagnostics::Stage timing(submissionDiagnostics, SubmissionDiagnostics::SDK);
        result = reuseFragmentViews ?
            pyrowave_decoder_decode_renderer_slot(decoder, unsigned(index), &release, &buffers) :
            pyrowave_decoder_decode_gpu_buffer(decoder, nullptr, &release, &buffers);
    }
    if (result != PYROWAVE_SUCCESS) {
        LOGE("pyrowave_decoder_decode_gpu_buffer failed: %d", result);
        return false;
    }
    if (legacySync && !signalDecodeFence(slot)) return false;
    lastDecodeValue = value;
    slot.decodeValue = value;
    slot.ptsUs = ptsUs;
    slot.hostPresentationTimeUs = hostPresentationTimeUs;
    return true;
}

bool Renderer::startWorkers() {
    completer = std::thread([this] { completionLoop(); });
    presenter = std::thread([this] { presentLoop(); });
    return true;
}

void Renderer::stopWorkers() {
    {
        std::lock_guard<std::mutex> lock(slotMutex);
        stopPresenter = true;
    }
    decodeReady.notify_all();
    slotReady.notify_all();
    stopCv.notify_all();
    belowCv.notify_all();
    if (completer.joinable()) completer.join();
    if (presenter.joinable()) presenter.join();
    // Completed frames can still be waiting for the presenter when stop
    // is requested. Retire them after both workers have relinquished ownership.
    std::lock_guard<std::mutex> lock(slotMutex);
    while (schedule.ready() >= 0) {
        const int index = schedule.beginPresent();
        pushRelease(slots[index].ptsUs, 0, false);
        schedule.finishPresent();
    }
}

void Renderer::completionLoop() {
    setpriority(PRIO_PROCESS, 0, -8);
    while (true) {
        int index;
        {
            std::unique_lock<std::mutex> lock(slotMutex);
            decodeReady.wait(lock, [this] { return stopPresenter || failed || !pendingDecodes.empty(); });
            if (failed || (stopPresenter && pendingDecodes.empty())) return;
            index = pendingDecodes.front();
            pendingDecodes.pop_front();
        }
        // The schedule still owns this slot while the waiter is blocked.
        if (!waitForDecode(index)) {
            {
                std::lock_guard<std::mutex> lock(slotMutex);
                failed = true;
            }
            slotReady.notify_all();
            stopCv.notify_all();
            return;
        }
        timespec completed;
        clock_gettime(CLOCK_MONOTONIC, &completed);
        const int64_t completionNs = int64_t(completed.tv_sec) * 1000000000LL + completed.tv_nsec;
        {
            std::lock_guard<std::mutex> lock(slotMutex);
            slots[index].completedNs = completionNs;
            // Register completion before publishing the frame to the presenter;
            // otherwise a fast present/drop could reach Java without an output.
            {
                std::lock_guard<std::mutex> eventsLock(eventsMutex);
                completedFrames.push_back(slots[index].ptsUs);
                completedFrames.push_back(completionNs);
            }
            const int replaced = schedule.complete(index, !stopPresenter);
            if (replaced >= 0) {
                pushRelease(slots[replaced].ptsUs, 0, false);
                replacedSinceReport++;
            }
            if (stopPresenter) pushRelease(slots[index].ptsUs, 0, false);
        }
        slotReady.notify_one();
    }
}

void Renderer::presentLoop() {
    // Like a game's render thread: frames must reach the compositor on time.
    setpriority(PRIO_PROCESS, 0, -8);
    while (true) {
        int index = -1;
        int64_t redrawVsyncNs = 0;
        bool lutPendingOnly = false;
        bool lensRedraw = false;
        uint32_t below = 0;
        bool belowNew = false;
        PyroWaveFill fill;
        {
            std::unique_lock<std::mutex> lock(slotMutex);
            const auto woken = [this] {
                return stopPresenter || failed || schedule.ready() >= 0 || pendingLut.hasUpdate ||
                       belowAsked != belowAnswered;
            };
            const bool redraws = schedule.held() >= 0 && warpRedraws();
            if (redraws && generation) fill = genNext(nowNs());
            if (redraws && (warpWantsVsync() || fill.shownNs != 0)) {
                // Frame Warp: until a new picture, the one on screen may be drawn again at
                // the next vsync (redrawSlot()). Frame generation: moved on for its next refresh.
                int64_t untilNs = warpWantsVsync() ? nextWarpVsync(nowNs()) : fill.wakeNs;
                if (fill.shownNs != 0 && fill.wakeNs <= untilNs) untilNs = fill.wakeNs;
                else fill = {};
                redrawVsyncNs = waitForPictureOrVsync(lock, woken, untilNs);
                // The next real picture's own refresh: one that is being decoded may still make it
                if (redrawVsyncNs != 0 && fill.waitNs != 0 && schedule.inFlight() > 0) {
                    redrawVsyncNs = waitForPictureOrVsync(lock, woken, fill.waitNs);
                }
            } else {
                // Display times of shown frames arrive a little after their present; keep
                // asking for them while the stream is still (as during the latency test),
                // once per refresh: a time exists only after the display showed the frame.
                while (timesPending() && !woken() && !lensPending()) {
                    const int64_t waitNs = presentPoll.waitNs(nowNs(), driverRefreshPeriodNs);
                    if (waitNs > 0 &&
                        slotReady.wait_for(lock, std::chrono::nanoseconds(waitNs), woken)) break;
                    lock.unlock();
                    pollRenderedFrames();
                    lock.lock();
                }
                slotReady.wait(lock, [this, &woken] { return woken() || lensPending(); });
                // The lens moved over a picture that may be standing still: it is drawn again once
                // no new one came for a while, which would have brought the change along
                while (!woken() && lensPending() && !lensRedraw) {
                    const int64_t waitNs = lensRedrawInNs();
                    if (waitNs <= 0) lensRedraw = true;
                    else slotReady.wait_for(lock, std::chrono::nanoseconds(waitNs), woken);
                }
            }
            if (stopPresenter || failed) return;
            if (redrawVsyncNs != 0) {
                index = schedule.beginRedraw();
            } else if (belowAsked != belowAnswered) {
                // The picture on the layer once more, or while others keep coming the next one instead
                below = belowAsked;
                belowNew = schedule.ready() >= 0;
                if (!belowNew) {
                    if (schedule.held() < 0) schedule.hold(shownSlot);
                    index = schedule.beginRedraw();
                    if (index < 0 && schedule.inFlight() > 0) {
                        // Its planes are being decoded into already: the picture that comes of it goes there
                        slotReady.wait_for(lock, std::chrono::milliseconds(100),
                                           [this] { return stopPresenter || failed || schedule.ready() >= 0; });
                        if (stopPresenter || failed) return;
                        belowNew = schedule.ready() >= 0;
                    }
                }
                if (belowNew) index = schedule.beginPresent();
            } else if (schedule.ready() >= 0) {
                index = schedule.beginPresent();
            } else if (pendingLut.hasUpdate) {
                lutPendingOnly = true;
            } else if (lensRedraw) {
                lensTriedNs = nowNs();
                if (schedule.held() < 0) schedule.hold(shownSlot);
                index = schedule.beginRedraw();
            }
            if (index < 0 && !lutPendingOnly && below == 0) continue;
        }
        bool ok = true;
        if (below != 0) {
            const bool drawn = index >= 0 && drawBelow(index, belowNew, &ok);
            // What went into the window is not on the layer yet: it is drawn there too, unless a new
            // picture comes first
            if (directScreen.shown()) drawAgain = true;
            std::lock_guard<std::mutex> lock(slotMutex);
            belowAnswered = below;
            belowDrawn = drawn;
            belowCv.notify_all();
        }
        if (lutPendingOnly) {
            if (applyPendingLut()) drawAgain = true;
            continue;
        }
        if (below == 0) {
            ok = redrawVsyncNs != 0 ? (fill.shownNs != 0 ? genFill(index, fill) : redrawSlot(index, redrawVsyncNs))
                    : lensRedraw ? presentAgain(index, warpApi.load(std::memory_order_acquire)) : presentSlot(index);
        }
        {
            std::lock_guard<std::mutex> lock(slotMutex);
            schedule.finishPresent();
        }
        if (!ok) {
            {
                std::lock_guard<std::mutex> lock(slotMutex);
                failed = true;
            }
            decodeReady.notify_all();
            stopCv.notify_all();
            return;
        }
    }
}

// ImageHold owns the acquire fence. Once the shared image is on screen there is
// no new acquire, but Android may still retire the surface between two draws.
PyroAcquire Renderer::takeDrawImage(uint32_t *imageIndex, uint64_t timeoutNs) {
    if (directWanted()) {
        const int64_t now = nowNs();
        if (directScreen.take(now)) return PyroAcquire::READY;
        if (!directScreen.stuck(now, inViewSinceNs.load(std::memory_order_relaxed))) return PyroAcquire::NOT_READY;  // The next picture replaces this one
        directScreen.giveUp("the compositor returned no buffer");
    }
    if (sharedPresented) {
        *imageIndex = 0;
        const VkResult status = vk.GetSwapchainStatusKHR(device, swapchain);
        if (status == VK_SUCCESS || status == VK_SUBOPTIMAL_KHR) return PyroAcquire::READY;
        if (status == VK_ERROR_OUT_OF_DATE_KHR) return PyroAcquire::OUT_OF_DATE;
        check(status, "vkGetSwapchainStatusKHR");
        return PyroAcquire::FAILED;
    }
    return imageHold.take(imageIndex,
            [this, timeoutNs](uint32_t *image) { return acquireImage(image, timeoutNs); },
            [this] { return settleAcquireFence(); });
}

// Both new pictures and Frame Warp redraws wait for the decoder and signal the
// slot fence. Only draws with a matching present may signal a binary semaphore.
bool Renderer::submitDraw(Slot &slot, uint32_t imageIndex, VkPresentTimeGOOGLE &presentTime,
                          VkResult &presented, int64_t targetNs, int64_t *submittedNs, int64_t *releasedNs) {
    const bool direct = directScreen.drawing();
    const uint32_t signalCount = sharedPresented ? 0 : 1;
    VkTimelineSemaphoreSubmitInfo timelineInfo = {VK_STRUCTURE_TYPE_TIMELINE_SEMAPHORE_SUBMIT_INFO};
    timelineInfo.waitSemaphoreValueCount = 1;
    timelineInfo.pWaitSemaphoreValues = &slot.decodeValue;
    const uint64_t binarySignalValue = 0;
    timelineInfo.signalSemaphoreValueCount = signalCount;
    timelineInfo.pSignalSemaphoreValues = &binarySignalValue;
    const VkPipelineStageFlags waitStage = VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT;
    VkSubmitInfo submitInfo = {VK_STRUCTURE_TYPE_SUBMIT_INFO};
    if (!legacySync) {
        submitInfo.pNext = &timelineInfo;
        submitInfo.waitSemaphoreCount = 1;
        submitInfo.pWaitSemaphores = &decodeTimeline;
        submitInfo.pWaitDstStageMask = &waitStage;
    }
    submitInfo.commandBufferCount = 1;
    submitInfo.pCommandBuffers = &slot.drawCommandBuffer;
    submitInfo.signalSemaphoreCount = signalCount;
    submitInfo.pSignalSemaphores = direct ? directScreen.drawn() : &renderDone[imageIndex];
    // reserveDecodeSlot() or presentAgain() saw the previous draw complete before recordDraw().
    // Its use of the layer ends here even if this same slot now draws into the window.
    slot.directDraw = false;
    if (!check(vk.ResetFences(device, 1, &slot.drawFence), "reset draw fence")) return false;
    VkPresentInfoKHR presentInfo = {VK_STRUCTURE_TYPE_PRESENT_INFO_KHR};
    presentInfo.waitSemaphoreCount = 1;
    presentInfo.pWaitSemaphores = &renderDone[imageIndex];
    presentInfo.swapchainCount = 1;
    presentInfo.pSwapchains = &swapchain;
    presentInfo.pImageIndices = &imageIndex;
    VkPresentTimesInfoGOOGLE presentTimes = {VK_STRUCTURE_TYPE_PRESENT_TIMES_INFO_GOOGLE};
    if (displayTimingSupported && !direct) {
        if (++nextPresentId == 0) ++nextPresentId;
        presentTime.presentID = nextPresentId;
        presentTimes.swapchainCount = 1;
        presentTimes.pTimes = &presentTime;
        presentInfo.pNext = &presentTimes;
    }
    int64_t handedNs;
    {
        std::lock_guard<std::mutex> lock(queueCount == 2 ? renderQueueMutex : decodeQueueMutex);
        if (submittedNs) *submittedNs = nowNs();
        if (!check(vk.QueueSubmit(queue, 1, &submitInfo, slot.drawFence), "vkQueueSubmit")) return false;
        handedNs = nowNs();
        if (releasedNs) *releasedNs = handedNs;
        if (!direct) presented = sharedPresented ? VK_SUCCESS : vk.QueuePresentKHR(queue, &presentInfo);
    }
    if (direct) {
        slot.directDraw = true;  // Submitted even if show() cannot hand it to the compositor.
        // Only a new picture asks for the time it was handed over; a redraw has none to report
        const DirectScreen::Picture picture = {releasedNs ? slot.ptsUs : 0, slot.completedNs, handedNs, targetNs};
        const bool described = hdr && !hlg && hdrMetadata.maxLuminance > 0;
        // Refused, the swapchain is made anew and shows the next picture
        presented = directScreen.show(picture, int64_t(presentTime.desiredPresentTime),
                                      {pyroWindowDataspace(hdr, hlg), described ? &hdrMetadata : nullptr})
                ? VK_SUCCESS : VK_ERROR_OUT_OF_DATE_KHR;
        return true;
    }
    if (presented == VK_SUCCESS || presented == VK_SUBOPTIMAL_KHR) {
        if (frontBuffer) sharedPresented = true;
        swapchainShown();
    }
    return true;
}

// Predicted and shifted pictures stay with the swapchain, paced as with the setting off. Present thread only.
bool Renderer::directPossible() const {
    return directScreen.usable() && !frontBuffer && generation == nullptr &&
           warpApi.load(std::memory_order_acquire) == nullptr;
}

// Not while the swapchain's queue is the better way.
bool Renderer::directAllowed() const {
    return directPossible() && (directAtOnce || presentTiming.layerBetter());
}

// The layer takes over once the swapchain has shown a few pictures.
bool Renderer::directWanted() const {
    return directAllowed() && directScreen.prepared() && !belowNow &&
           swapchainPictures >= DirectScreen::PICTURES_BEFORE;
}

// Whether the picture about to be drawn is kept to its refresh (PyroWavePresentTiming::planHeld()).
// Only on the layer, and not with Ultra low latency: the swapchain's queue is paced as with the setting off.
bool Renderer::holdsRefreshes() const { return directScreen.drawing() && !directAtOnce; }

// The swapchain has a picture on its way to the display.
void Renderer::swapchainShown() {
    if (belowNow) {
        belowPresented = true;
        return;
    }
    // What it shows is on the display before the layer above goes
    if (directScreen.shown()) directScreen.leave(nowNs() + 3 * presentTiming.periodNs());
    if (directScreen.leftImages() && pyroDirectDrawsDone(slots, [this](VkFence fence) {
        return checkDrawFence(vk.GetFenceStatus(device, fence));
    })) directScreen.dropImages();
    if (!directAllowed()) return;
    if (++swapchainPictures > DirectScreen::PICTURES_BEFORE - DirectScreen::Buffers::FIRST && !directScreen.prepared()) {
        directScreen.prepare(device, queueFamily, window, swapchainFormat, swapchainExtent, displayExtent,
                             rotationQuarterTurns);
    }
}

// Any thread but the present one.
bool Renderer::pictureInWindow() {
    if (!directScreen.shown()) return true;
    std::unique_lock<std::mutex> lock(slotMutex);
    if (stopPresenter || failed) return false;
    const uint32_t ask = ++belowAsked;
    slotReady.notify_one();
    const bool answered = belowCv.wait_for(lock, std::chrono::milliseconds(300), [this, ask] {
        return stopPresenter || failed || int32_t(belowAnswered - ask) >= 0;
    });
    return answered && belowDrawn && int32_t(belowAnswered - ask) >= 0;
}

// The picture on the layer once more, or `fresh` the next new one, into the window below it. `ok`: presentSlot()'s answer.
bool Renderer::drawBelow(int index, bool fresh, bool *ok) {
    if (fresh) {
        belowNow = directScreen.shown();
        belowPresented = !belowNow;
        *ok = presentSlot(index);
        belowNow = false;
        return *ok && belowPresented;
    }
    if (!directScreen.shown()) return true;
    if (!check(vk.WaitForFences(device, 1, &slots[index].drawFence, VK_TRUE, ACQUIRE_TIMEOUT_NS), "draw below the layer")) {
        return false;
    }
    belowNow = true;
    belowPresented = false;
    const bool again = presentAgain(index, nullptr);
    belowNow = false;
    return again && belowPresented;
}

// Runs on the present thread, which owns the swapchain.
bool Renderer::presentSlot(int index) {
    if (!applyPendingHdr()) return false;
    applyPendingLut();
    if (surfaceEmpty) {
        if (surfaceSizeChanged(nowUs()) && !recreateSwapchain()) {
            dropSlot(index);
            return false;
        }
        if (surfaceEmpty) {
            dropSlot(index);
            return true;
        }
    }
    if (timesPending()) pollRenderedFrames();
    if (needsDisplayClock()) refreshDisplayClock();
    uint32_t imageIndex = 0;
    const uint64_t beforeAcquire = nowUs();
    const PyroAcquire acquired = takeDrawImage(&imageIndex, ACQUIRE_TIMEOUT_NS);
    if (acquired == PyroAcquire::OUT_OF_DATE) {
        dropSlot(index);
        return recreateSwapchain();
    }
    if (acquired == PyroAcquire::NOT_READY) {
        dropSlot(index);  // The next frame replaces it anyway.
        return true;
    }
    if (acquired != PyroAcquire::READY) {
        dropSlot(index);
        return false;
    }
    const uint64_t afterAcquire = nowUs();
    const bool direct = directScreen.drawing();
    // A picture for the window below the layer keeps its turn among the layer's
    if (!belowNow) presentTiming.holdRefreshes(holdsRefreshes());
    presentTiming.queuePlainly(!direct && directPossible());

    // Immediate and Balanced modes keep the freshest output (Balanced then paces it on the vsync
    // grid with zero cushion). In-order paced modes (CapFps, Smoothness, HostTimes) retain the
    // selected frame while the next completed frame waits, preserving host cadence.
    if (framePacingMode == 0 || framePacingMode == BALANCED_MODE || slots[index].hostPresentationTimeUs <= 0) {
        std::lock_guard<std::mutex> lock(slotMutex);
        int replaced;
        while ((replaced = schedule.replaceDrawingWithReady()) >= 0) {
            pushRelease(slots[replaced].ptsUs, 0, false);
            presentStats.replaced++;
            index = schedule.drawing();
        }
    }
    Slot &slot = slots[index];
    const auto timing = presentTiming.plan(slot.hostPresentationTimeUs, slot.completedNs);
    if (framePacingMode == HOST_TIMES_MODE && timing.paced) {
        presentStats.heldNs += uint64_t(timing.targetNs - slot.completedNs);
        presentStats.heldFrames++;
    }

    // Frame Warp once enableFrameWarp() published it: its pipelines, and the shift below
    const FrameWarpApi *warp = warpApi.load(std::memory_order_acquire);
    int32_t warpMask = FrameWarpCells::kEmpty;
    float genPhase = 0.0f;
    bool sentAgain = false;
    if (generation && timing.paced) {
        genPhase = genSentAgain(timing.targetNs, &sentAgain);
        // Its draw then reads what theirs may have to record first
        if (sentAgain && !genFillBefore(timing.targetNs, timing.submitNs)) return false;
    }
    if (!recordDraw(index, imageIndex, warp, &warpMask, generation ? &genPhase : nullptr)) return false;
    if (generation && !sentAgain && timing.paced && !genFillBefore(timing.targetNs, timing.submitNs)) return false;
    // Acquire and record before waiting so that work does not consume the learned
    // compositor lead. The wait releases slotMutex; decoding can keep progressing.
    {
        std::unique_lock<std::mutex> lock(slotMutex);
        const auto stopping = [this] { return stopPresenter || failed; };
        if (timing.paced) {
            const int64_t remainingNs = timing.submitNs - nowNs();
            pacingDiagnostics.record(timing, slot.completedNs, remainingNs,
                                     presentTiming.periodNs(), presentTiming.leadNs());
            if (remainingNs > 0) stopCv.wait_for(lock, std::chrono::nanoseconds(remainingNs), stopping);
        }
        if (stopping()) {
            pushRelease(slot.ptsUs, 0, false);
            return true;
        }
    }
    // Frame Warp: the shift as of now, after the wait, for the draw just recorded
    float warpOut[FRAME_WARP_FLOATS];
    frameWarpStill(warpOut);
    int32_t warpCode = FRAME_WARP_INACTIVE;
    uint32_t warpSeq = 0;
    bool warpLeads = false;
    if (warp != nullptr) warpCode = setWarpShift(index, warp, warpMask, warpOut, &warpSeq, &warpLeads);

    VkPresentTimeGOOGLE presentTime = {0, uint64_t(timing.desiredPresentNs)};
    VkResult presented;
    int64_t submittedNs = 0, releasedNs;
    if (!submitDraw(slot, imageIndex, presentTime, presented, timing.targetNs,
                    displayTimingSupported ? &submittedNs : nullptr, &releasedNs)) return false;
    const int64_t ptsUs = slot.ptsUs;
    const bool shown = presented == VK_SUCCESS || presented == VK_SUBOPTIMAL_KHR;
    if (warp != nullptr) {
        warpSlots[index].generation = warpSlots[index].writing;
        if (shown) warpShown(index, warpOut, warpCode, warpSeq, timing.paced ? timing.targetNs : 0, true, warpLeads);
    }
    pushRelease(ptsUs, shown ? releasedNs : 0, shown);
    if (shown) {
        pictureShown.store(true, std::memory_order_relaxed);
        shownSlot = index;
        shownPictureNs = nowNs();
        checkHlgWindow();
    }
    uint64_t frameEnd = nowUs();
    if (displayTimingSupported && shown && !direct) {
        if (pendingPresents.size() == 8192) pendingPresents.pop_front();
        pendingPresents.push_back({presentTime.presentID, ptsUs, frameEnd,
                                  submissionDiagnostics.isEnabled() ? slot.completedNs : 0,
                                  submissionDiagnostics.isEnabled() ? releasedNs : 0});
        presentTiming.recordPresent(presentTime.presentID, timing, submittedNs);
    }
    // No poll here: this frame's own time cannot exist yet, and the next present (or the
    // idle wait) asks once for every time that has come by then.

    if (generation && shown) {
        genPicture(index, timing.paced ? timing.targetNs : 0, sentAgain);
        generation->schedule.onDrawn(genPhase);
        std::lock_guard<std::mutex> lock(slotMutex);
        schedule.hold(index);
    }

    presentStats.frames++;
    presentStats.acquireWaitUs += afterAcquire - beforeAcquire;
    logPresentStatsIfDue(frameEnd);
    pacingDiagnostics.reportIfDue(frameEnd);

    if (presented == VK_ERROR_OUT_OF_DATE_KHR) {
        return recreateSwapchain();
    }
    // Poll at a bounded rate even without SUBOPTIMAL to catch 180-degree turns.
    // Rebuild only for a changed extent/transform, never for every suboptimal frame.
    if (surfaceSizeChanged(frameEnd)) {
        return recreateSwapchain();
    }
    if (shown && preacquireImages && !direct) {
        // Only an image free now: the next frame's own acquire waits if none is.
        imageHold.preacquire([this](uint32_t *image) { return acquireImage(image, 0); });
    }
    return shown || check(presented, "vkQueuePresentKHR");
}

// Records the draw of slot `index` to swapchain image `imageIndex`, for presentSlot() and
// redrawSlot(); the slot's draw fence has signalled. With Frame Warp (`warp`), its pipelines,
// which also read the slot's HUD mask and shift (set 1); `warpMask` gets the mask generation
// the draw reads.
// With `genPhase`, a draw moved on by that many periods (genBegin()): of the picture on screen, or
// the first of one the PC sent again. It becomes 0 when that could not be done.
bool Renderer::recordDraw(int index, uint32_t imageIndex, const FrameWarpApi *warp, int32_t *warpMask,
                          float *genPhase) {
    Slot &slot = slots[index];
    VkCommandBuffer cmd = slot.drawCommandBuffer;
    VkCommandBufferBeginInfo beginInfo = {VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
    beginInfo.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    if (!check(vk.ResetCommandBuffer(cmd, 0), "reset render command buffer") ||
        !check(vk.BeginCommandBuffer(cmd, &beginInfo), "begin render command buffer")) return false;
    const bool direct = directScreen.drawing();
    if (direct) directScreen.beginDraw(cmd);
    if (frontBuffer && !sharedPresented) {
        beginSharedPresent(vk.CmdPipelineBarrier, cmd, swapchainImages[imageIndex]);
    }
    // The submit's timeline wait makes decoder writes visible across queues.
    // Both queues are in the same family, so no ownership transfer is needed.
    // With legacySync there is one queue, and the decode completion wait precedes this draw on it.
    planeBarrier(cmd, slot, decodeWriteStage(), decodeWriteAccess(),
                 VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT, VK_ACCESS_SHADER_READ_BIT, VK_IMAGE_LAYOUT_GENERAL);
    if (warp != nullptr) {
        // Before the render pass, which a copy cannot be in
        warpCells.poll(warp);
        *warpMask = recordWarpMask(index, cmd);
    }

    VkClearValue clear = {};
    clear.color = {{0.0f, 0.0f, 0.0f, 1.0f}};
    VkRenderPassBeginInfo rpBegin = {VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO};
    rpBegin.renderPass = direct ? directScreen.renderPass() : renderPass;
    rpBegin.framebuffer = direct ? directScreen.framebuffer() : framebuffers[imageIndex];
    rpBegin.renderArea = {{0, 0}, swapchainExtent};
    rpBegin.clearValueCount = 1;
    rpBegin.pClearValues = &clear;
    const auto output = pyroViewport(width, height, displayExtent.width, displayExtent.height, stretch);
    const auto rotatedOutput = pyroRotateViewport(output,
            {swapchainExtent.width, swapchainExtent.height}, rotationQuarterTurns);
    const PyroWaveColorParams color = {tenBit, hdr, fullRange, rotationQuarterTurns, hlg};
    const bool sgsrReady = (warp == nullptr ? upscalePipeline : warpUpscalePipeline) != VK_NULL_HANDLE;
    const auto reason = pyroUpscalingReason(upscaleMode, tenBit || hdr, width, height, output, sgsrReady);
    upscalingReason = reason;
    const bool upscale = reason == UPSCALING_ACTIVE && upscaleMode == UPSCALE_SGSR && sgsrReady;
    bool useLut = false;
    if (lutActive()) {
        if (ensureLutPipelines(warp != nullptr, upscale)) {
            useLut = true;
            if (colorLutStatusState() != kLutStatusActive) {
                publishLutStatus(lutRevision, kLutStatusActive);
            }
        } else {
            lutUploaded = false;
            lutEnabled = false;
            publishLutStatus(lutRevision, kLutStatusFailed);
        }
    }
    colorLutActiveAtomic.store(useLut, std::memory_order_relaxed);
    const FrameGeneration::Pipeline *gen = nullptr;
    if (genPhase != nullptr && generation) {
        const int variant = (upscale ? FrameGeneration::kUpscale : 0) + (useLut ? FrameGeneration::kLut : 0) +
                            (warp != nullptr ? FrameGeneration::kWarp : 0);
        gen = genBegin(cmd, variant, *genPhase, index == generation->slot);
        if (gen == nullptr) *genPhase = 0.0f;
    }
    vk.CmdBeginRenderPass(cmd, &rpBegin, VK_SUBPASS_CONTENTS_INLINE);

    VkViewport viewport = {};
    viewport.width = rotatedOutput.width;
    viewport.height = rotatedOutput.height;
    viewport.x = rotatedOutput.x;
    viewport.y = rotatedOutput.y;
    viewport.maxDepth = 1.0f;
    VkRect2D scissor = {{0, 0}, swapchainExtent};
    vk.CmdSetViewport(cmd, 0, 1, &viewport);
    vk.CmdSetScissor(cmd, 0, 1, &scissor);
    VkPipelineLayout activeLayout = VK_NULL_HANDLE;
    if (upscale) {
        const PyroWaveSgsrParams params = {{1.0f / float(width), 1.0f / float(height), float(width), float(height)},
                                          edgeSharpness, fullRange, rotationQuarterTurns};
        activeLayout = useLut ? (warp == nullptr ? lutUpscaleLayout : warpLutUpscaleLayout)
                              : (warp == nullptr ? upscaleLayout : warpUpscaleLayout);
        const VkPipeline activePipe = useLut ? (warp == nullptr ? lutUpscalePipeline : warpLutUpscalePipeline)
                                             : (warp == nullptr ? upscalePipeline : warpUpscalePipeline);
        if (gen != nullptr) activeLayout = gen->layout;
        vk.CmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, gen != nullptr ? gen->pipeline : activePipe);
        vk.CmdBindDescriptorSets(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, activeLayout, 0, 1,
                                 &slot.descriptorSet, 0, nullptr);
        vk.CmdPushConstants(cmd, activeLayout, VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof(params), &params);
    } else {
        activeLayout = useLut ? (warp == nullptr ? lutLayout : warpLutLayout)
                              : (warp == nullptr ? pipelineLayout : warpLayout);
        const VkPipeline activePipe = useLut ? (warp == nullptr ? lutPipeline : warpLutPipeline)
                                             : (warp == nullptr ? pipeline : warpPipeline);
        if (gen != nullptr) activeLayout = gen->layout;
        vk.CmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, gen != nullptr ? gen->pipeline : activePipe);
        vk.CmdBindDescriptorSets(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, activeLayout, 0, 1,
                                 &slot.descriptorSet, 0, nullptr);
        vk.CmdPushConstants(cmd, activeLayout, VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof(color), &color);
    }
    if (warp != nullptr) {
        vk.CmdBindDescriptorSets(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, activeLayout,
                                 1, 1, &warpSlots[index].set, 0, nullptr);
    }
    if (useLut) {
        const uint32_t lutSetIndex = warp != nullptr ? 2u : 1u;
        vk.CmdBindDescriptorSets(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, activeLayout,
                                 lutSetIndex, 1, &lutSet, 0, nullptr);
    }
    if (gen != nullptr) {
        const VkDescriptorSet motion = generation->engine.drawSet();
        vk.CmdBindDescriptorSets(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, activeLayout, gen->set, 1, &motion, 0, nullptr);
        vk.CmdPushConstants(cmd, activeLayout, VK_SHADER_STAGE_FRAGMENT_BIT,
                            upscale ? sizeof(PyroWaveSgsrParams) : sizeof(PyroWaveColorParams), sizeof(float), genPhase);
    }
    vk.CmdDraw(cmd, 3, 1, 0, 0);
    // The magnifier: the same draw once more, enlarged and cut to the lens
    LensDraw shownLens;
    const uint32_t lensVersion = lens.take(&shownLens);
    LensPass pass;
    if (shownLens.zoom > 0.0f && !frontBuffer &&
        lensPass(shownLens, {output.x, output.y, output.width, output.height}, swapchainExtent.width,
                 swapchainExtent.height, rotationQuarterTurns, maxViewport, &pass)) {
        const VkViewport enlarged = {pass.viewport.x, pass.viewport.y, pass.viewport.width, pass.viewport.height,
                                     0.0f, 1.0f};
        const VkRect2D cut = {{pass.scissorX, pass.scissorY}, {pass.scissorWidth, pass.scissorHeight}};
        vk.CmdSetViewport(cmd, 0, 1, &enlarged);
        vk.CmdSetScissor(cmd, 0, 1, &cut);
        vk.CmdDraw(cmd, 3, 1, 0, 0);
    }
    lensDrawn = lensVersion;
    drawAgain = false;
    vk.CmdEndRenderPass(cmd);
    if (direct) directScreen.endDraw(cmd);
    if (gen != nullptr) generation->engine.endFill(cmd);
    return check(vk.EndCommandBuffer(cmd), "vkEndCommandBuffer");
}

void Renderer::setLens(const LensDraw &value) {
    {
        // Under the mutex the present thread checks lensPending() with, so its wait sees it
        std::lock_guard<std::mutex> lock(slotMutex);
        lens.set(value);
    }
    slotReady.notify_one();
}

// The picture on screen shows the lens as it was. Nothing is drawn for it into a front buffer.
bool Renderer::lensPending() const {
    return shownSlot >= 0 && (drawAgain || (!frontBuffer && lens.changed(lensDrawn)));
}

// How long until the picture on screen may be drawn again for the lens: not while a new one can
// be expected, and once a refresh.
int64_t Renderer::lensRedrawInNs() const {
    const int64_t period = presentTiming.periodNs() > 0 ? presentTiming.periodNs() : 16'666'667;
    return std::max(shownPictureNs + kLensStillNs, lensTriedNs + period) - nowNs();
}

// Frame Warp needs a redraw between the host's pictures to be replaceable by the next new
// picture: without a time to present it at, a FIFO swapchain would show it ahead of a new
// picture presented for the same vsync, a vsync late (as VulkanRenderer::warpRefresh()).

}  // namespace pyrowave_renderer
