// The linear front buffer: a buffer of our own on a layer above the window's, for drivers that
// keep the swapchain's shared image compressed (linear_front_buffer.h, nightjar#399).
//
// The shared swapchain stays as it is without the layer and shows the first picture: it answers for
// the surface, gives the window a buffer of its own size, which the compositor scales the layer by,
// keeps the compositor refreshing as before, and is what the renderer goes back to when the layer
// can't be had. Every draw after that one goes into the same buffer, whether or not the display is
// reading it. The transaction after each draw hands no new picture over; it has the compositor
// read the buffer once more after the draw, for panels that only refresh when told to.

#include "vulkan_renderer_internal.h"

#include <chrono>
#include <thread>

namespace vkr {

using namespace renderer_detail;

namespace {

constexpr uint64_t kLinearUsage = AHARDWAREBUFFER_USAGE_GPU_FRAMEBUFFER | AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE |
                                  AHARDWAREBUFFER_USAGE_COMPOSER_OVERLAY | AHARDWAREBUFFER_USAGE_FRONT_BUFFER |
                                  AHARDWAREBUFFER_USAGE_CPU_READ_RARELY;

static_assert(AHARDWAREBUFFER_FORMAT_R8G8B8A8_UNORM == 1 && AHARDWAREBUFFER_FORMAT_R10G10B10A2_UNORM == 0x2b);
static_assert(ANATIVEWINDOW_TRANSFORM_ROTATE_90 == 4 && ANATIVEWINDOW_TRANSFORM_ROTATE_180 == 3 &&
              ANATIVEWINDOW_TRANSFORM_ROTATE_270 == 7);

}  // namespace

const char* VulkanRenderer::setUpLinearLayer(bool confirmedUncompressed) {
    char wanted[PROP_VALUE_MAX] = {};
    __system_property_get("debug.nightjar.linear_front_buffer", wanted);
    LinearLayerCase query;
    query.confirmedUncompressed = confirmedUncompressed;
    query.switchedOff = linearLayerSwitchedOff(wanted);
    query.failedBefore = linearLayerFailed_;
    query.hdr = outputHdr_;
    query.functions = ndk_->hasSurfaceLayers() && hasSyncFdExport_ && vk_.vkGetSemaphoreFdKHR &&
            vk_.vkCmdClearAttachments;
    query.api = deviceApiLevel();
    query.format = surfaceFormat_;
    struct Layer {
        VulkanRenderer& renderer;
        const char* create() { return renderer.createLinearBuffer(); }
        bool isLinear() { return renderer.linearBufferIsLinear(); }
        bool stuck() { return renderer.wedged_ || renderer.deviceLost_; }
        void drop() {
            renderer.linearLayerFailed_ = true;
            if (renderer.linear_.busy) {
                renderer.detachLinearLayer();  // The rest goes with the swapchain
            }
            else {
                renderer.destroyLinearLayer();
            }
        }
    };
    const LinearSetUpMark mark {config_.linearMark, std::to_string(config_.appVersion) + " " + driverId_};
    const char* refusal = vkr::setUpLinearLayer(query, mark, Layer {*this});
    linear_.ready = !refusal;
    return refusal;
}

// Returns what failed, or nullptr. destroyLinearLayer() clears up whatever was made.
const char* VulkanRenderer::createLinearBuffer() {
    // Null for a window that is not a surface of its own, such as a TextureView's
    linear_.control = ndk_->ASurfaceControl_createFromWindow(outputWindow_, "Nightjar linear front buffer");
    if (!linear_.control) return "the window takes no layer";

    AHardwareBuffer_Desc desc {};
    desc.width = extent_.width;
    desc.height = extent_.height;
    desc.layers = 1;
    desc.format = linearBufferFormat(surfaceFormat_.format);
    // An allocator older than Android 13's refuses the front buffer flag it does not know (Gralloc 4 on a Retroid
    // Pocket 6). It only says that the buffer is drawn into while it is shown; what keeps it linear is the CPU's.
    for (const uint64_t usage : {kLinearUsage, kLinearUsage & ~uint64_t {AHARDWAREBUFFER_USAGE_FRONT_BUFFER}}) {
        desc.usage = usage;
        if (ndk_->AHardwareBuffer_isSupported(&desc) &&
                ndk_->AHardwareBuffer_allocate(&desc, &linear_.buffer) == 0) {
            break;
        }
        linear_.buffer = nullptr;
    }
    if (!linear_.buffer) return "the buffer was refused";

    VkAndroidHardwareBufferFormatPropertiesANDROID format {
            VK_STRUCTURE_TYPE_ANDROID_HARDWARE_BUFFER_FORMAT_PROPERTIES_ANDROID};
    VkAndroidHardwareBufferPropertiesANDROID props {VK_STRUCTURE_TYPE_ANDROID_HARDWARE_BUFFER_PROPERTIES_ANDROID};
    props.pNext = &format;
    if (vk_.vkGetAndroidHardwareBufferPropertiesANDROID(device_, linear_.buffer, &props) != VK_SUCCESS ||
            format.format != surfaceFormat_.format || props.memoryTypeBits == 0) {
        return "Vulkan can't use the buffer";
    }

    VkExternalMemoryImageCreateInfo external {VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO};
    external.handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_ANDROID_HARDWARE_BUFFER_BIT_ANDROID;
    VkImageCreateInfo imageInfo {VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
    imageInfo.pNext = &external;
    imageInfo.imageType = VK_IMAGE_TYPE_2D;
    imageInfo.format = surfaceFormat_.format;
    imageInfo.extent = {extent_.width, extent_.height, 1};
    imageInfo.mipLevels = 1;
    imageInfo.arrayLayers = 1;
    imageInfo.samples = VK_SAMPLE_COUNT_1_BIT;
    imageInfo.tiling = VK_IMAGE_TILING_OPTIMAL;  // The driver takes the layout from the buffer
    imageInfo.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
    imageInfo.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
    imageInfo.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;
    if (vk_.vkCreateImage(device_, &imageInfo, nullptr, &linear_.image) != VK_SUCCESS) return "no image";

    VkImportAndroidHardwareBufferInfoANDROID importInfo {
            VK_STRUCTURE_TYPE_IMPORT_ANDROID_HARDWARE_BUFFER_INFO_ANDROID};
    importInfo.buffer = linear_.buffer;
    VkMemoryDedicatedAllocateInfo dedicated {VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO};
    dedicated.pNext = &importInfo;
    dedicated.image = linear_.image;
    VkMemoryAllocateInfo allocInfo {VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
    allocInfo.pNext = &dedicated;
    allocInfo.allocationSize = props.allocationSize;
    allocInfo.memoryTypeIndex = static_cast<uint32_t>(__builtin_ctz(props.memoryTypeBits));
    if (vk_.vkAllocateMemory(device_, &allocInfo, nullptr, &linear_.memory) != VK_SUCCESS ||
            vk_.vkBindImageMemory(device_, linear_.image, linear_.memory, 0) != VK_SUCCESS) {
        return "the import failed";
    }

    VkImageViewCreateInfo viewInfo {VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
    viewInfo.image = linear_.image;
    viewInfo.viewType = VK_IMAGE_VIEW_TYPE_2D;
    viewInfo.format = surfaceFormat_.format;
    viewInfo.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    if (vk_.vkCreateImageView(device_, &viewInfo, nullptr, &linear_.view) != VK_SUCCESS) return "no image view";

    // Compatible with renderPass_, whose pipelines draw into it, but in a layout for any image
    linear_.renderPass = createRenderPass(surfaceFormat_.format, VK_IMAGE_LAYOUT_GENERAL);
    if (!linear_.renderPass) return "no render pass";
    VkFramebufferCreateInfo fbInfo {VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO};
    fbInfo.renderPass = linear_.renderPass;
    fbInfo.attachmentCount = 1;
    fbInfo.pAttachments = &linear_.view;
    fbInfo.width = extent_.width;
    fbInfo.height = extent_.height;
    fbInfo.layers = 1;
    if (vk_.vkCreateFramebuffer(device_, &fbInfo, nullptr, &linear_.framebuffer) != VK_SUCCESS) {
        return "no framebuffer";
    }

    VkExportSemaphoreCreateInfo exportInfo {VK_STRUCTURE_TYPE_EXPORT_SEMAPHORE_CREATE_INFO};
    exportInfo.handleTypes = VK_EXTERNAL_SEMAPHORE_HANDLE_TYPE_SYNC_FD_BIT;
    VkSemaphoreCreateInfo semInfo {VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
    semInfo.pNext = &exportInfo;
    if (vk_.vkCreateSemaphore(device_, &semInfo, nullptr, &linear_.drawn) != VK_SUCCESS) return "no semaphore";
    return nullptr;
}

void VulkanRenderer::linearBarrier(VkCommandBuffer cmd, VkImageLayout from, bool toDisplay) {
    VkImageMemoryBarrier barrier {VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER};
    barrier.srcAccessMask = toDisplay ? VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT : 0;
    barrier.dstAccessMask = toDisplay ? 0 : VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT;
    barrier.oldLayout = from;
    barrier.newLayout = VK_IMAGE_LAYOUT_GENERAL;
    // An image with nothing in it yet has no owner to take it from
    const bool fresh = from == VK_IMAGE_LAYOUT_UNDEFINED;
    barrier.srcQueueFamilyIndex = fresh ? VK_QUEUE_FAMILY_IGNORED : toDisplay ? queueFamily_ : VK_QUEUE_FAMILY_FOREIGN_EXT;
    barrier.dstQueueFamilyIndex = fresh ? VK_QUEUE_FAMILY_IGNORED : toDisplay ? VK_QUEUE_FAMILY_FOREIGN_EXT : queueFamily_;
    barrier.image = linear_.image;
    barrier.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    vk_.vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
                             VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, 0, 0, nullptr, 0, nullptr, 1, &barrier);
}

// Clears a rect to a colour, inside a render pass
void VulkanRenderer::clearRect(VkCommandBuffer cmd, const VkClearColorValue& color, VkRect2D area) {
    VkClearAttachment clear {};
    clear.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    clear.clearValue.color = color;
    const VkClearRect rect {area, 0, 1};
    vk_.vkCmdClearAttachments(cmd, 1, &clear, 1, &rect);
}

void VulkanRenderer::beginWholePass(VkCommandBuffer cmd, VkRenderPass renderPass, VkFramebuffer framebuffer) {
    VkRenderPassBeginInfo begin {VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO};
    begin.renderPass = renderPass;
    begin.framebuffer = framebuffer;
    begin.renderArea = {{0, 0}, extent_};
    vk_.vkCmdBeginRenderPass(cmd, &begin, VK_SUBPASS_CONTENTS_INLINE);
}

void VulkanRenderer::noteLinearSetupLost() {
    deviceLost_ = true;
    linear_.busy = true;
    noteFailure("setting up the linear front buffer", VK_ERROR_DEVICE_LOST, kFatalFailures);
}

// Records and submits work of its own, outside the frames, and waits for it. After a false with
// linear_.busy, the GPU may still be using what the work touches.
bool VulkanRenderer::submitAndWait(const std::function<void(VkCommandBuffer)>& record) {
    VkCommandBufferAllocateInfo allocInfo {VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO};
    allocInfo.commandPool = commandPool_;
    allocInfo.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
    allocInfo.commandBufferCount = 1;
    VkCommandBuffer cmd = VK_NULL_HANDLE;
    if (vk_.vkAllocateCommandBuffers(device_, &allocInfo, &cmd) != VK_SUCCESS) return false;
    VkFenceCreateInfo fenceInfo {VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
    VkFence fence = VK_NULL_HANDLE;
    if (vk_.vkCreateFence(device_, &fenceInfo, nullptr, &fence) != VK_SUCCESS) {
        vk_.vkFreeCommandBuffers(device_, commandPool_, 1, &cmd);
        return false;
    }

    VkCommandBufferBeginInfo beginInfo {VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
    beginInfo.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    VkResult result = vk_.vkBeginCommandBuffer(cmd, &beginInfo);
    if (result == VK_SUCCESS) {
        record(cmd);
        result = vk_.vkEndCommandBuffer(cmd);
    }
    bool submitted = false;
    if (result == VK_SUCCESS) {
        VkSubmitInfo submit {VK_STRUCTURE_TYPE_SUBMIT_INFO};
        submit.commandBufferCount = 1;
        submit.pCommandBuffers = &cmd;
        std::lock_guard<std::mutex> lock(queueMutex_);
        result = vk_.vkQueueSubmit(queue_, 1, &submit, fence);
        submitted = result == VK_SUCCESS;
    }
    if (submitted) result = waitFence(fence, kFenceTimeoutNs);
    if (result == VK_ERROR_DEVICE_LOST) noteLinearSetupLost();
    if (submitted && result != VK_SUCCESS) {
        // Kept until the fence signals or the device goes, which stop() waits for
        linear_.busy = true;
        AbandonedLutUpload pending;
        pending.fence = fence;
        pending.cmd = cmd;
        abandonedLutUploads_.push_back(pending);
        if (!quit_ && !deviceLost_) {
            wedged_ = true;
            setFatal("the GPU did not finish setting up the linear front buffer");
        }
        return false;
    }
    vk_.vkDestroyFence(device_, fence, nullptr);
    vk_.vkFreeCommandBuffers(device_, commandPool_, 1, &cmd);
    return result == VK_SUCCESS;
}

bool VulkanRenderer::linearBufferIsLinear() {
    const bool drawn = submitAndWait([this](VkCommandBuffer cmd) {
        linearBarrier(cmd, VK_IMAGE_LAYOUT_UNDEFINED, false);
        beginWholePass(cmd, linear_.renderPass, linear_.framebuffer);
        clearRect(cmd, {{0.0f, 0.0f, 0.0f, 1.0f}}, {{0, 0}, extent_});
        for (uint32_t i = 0; i < LinearProbe::kPoints; i++) {
            clearRect(cmd, LinearProbe::color(i), {LinearProbe::point(i, extent_), {1, 1}});
        }
        vk_.vkCmdEndRenderPass(cmd);
        linearBarrier(cmd, VK_IMAGE_LAYOUT_GENERAL, true);
    });
    if (!drawn) return false;

    void* pixels = nullptr;
    if (ndk_->AHardwareBuffer_lock(linear_.buffer, AHARDWAREBUFFER_USAGE_CPU_READ_RARELY, -1, nullptr, &pixels) != 0) {
        return false;
    }
    AHardwareBuffer_Desc desc {};
    ndk_->AHardwareBuffer_describe(linear_.buffer, &desc);
    const bool matches = LinearProbe::matches(pixels, desc.stride, extent_, surfaceFormat_.format);
    ndk_->AHardwareBuffer_unlock(linear_.buffer, nullptr);
    return matches;
}

// With the layer up, the window's own image keeps the stream's first picture: nobody sees it, but
// PixelCopy reads it, and it shows once the layer goes.
bool VulkanRenderer::drawPictureBelow() {
    if (!linear_.shown || belowDrawnNs_ >= lastPresentNs_) return true;
    if (!current_ || wedged_ || deviceLost_) return false;
    drawBelow_ = true;
    const bool drawn = renderFrame(current_);
    drawBelow_ = false;
    if (!drawn || waitFence(fences_[(frameCounter_ - 1) % framesInFlight_], kBelowTimeoutNs) != VK_SUCCESS) {
        ALOGW("Could not draw the picture into the window below the linear front buffer");
        return false;
    }
    belowDrawnNs_ = nowNs();
    return true;
}

bool VulkanRenderer::pictureInWindow() {
    if (!frontBuffer_) return true;
    const int64_t deadlineNs = nowNs() + static_cast<int64_t>(kBelowTimeoutNs);
    std::unique_lock<std::mutex> renderLock(renderMutex_, std::try_to_lock);
    while (!renderLock.owns_lock()) {
        if (nowNs() >= deadlineNs) return false;
        std::this_thread::sleep_for(std::chrono::microseconds(500));
        renderLock.try_lock();
    }
    return drawPictureBelow();
}

// After a draw was submitted that signals linear_.drawn. False when the layer can't go on.
bool VulkanRenderer::showLinearLayer() {
    VkSemaphoreGetFdInfoKHR fdInfo {VK_STRUCTURE_TYPE_SEMAPHORE_GET_FD_INFO_KHR};
    fdInfo.semaphore = linear_.drawn;
    fdInfo.handleType = VK_EXTERNAL_SEMAPHORE_HANDLE_TYPE_SYNC_FD_BIT;
    int drawnFd = -1;  // Also what a draw already finished may give
    const VkResult result = vk_.vkGetSemaphoreFdKHR(device_, &fdInfo, &drawnFd);
    if (result != VK_SUCCESS) {
        ALOGE("Could not export the fence of a front buffer draw: %d", result);
        drawnFd = -1;
        waitIdle();
    }

    ASurfaceTransaction* transaction = ndk_->ASurfaceTransaction_create();
    if (!linear_.shown) {
        // In the window's own coordinates, which are not pre-rotated
        const VkExtent2D window = preRotatedExtent(extent_, preTransform_);
        const ARect source {0, 0, static_cast<int32_t>(extent_.width), static_cast<int32_t>(extent_.height)};
        const ARect destination {0, 0, static_cast<int32_t>(window.width), static_cast<int32_t>(window.height)};
        ndk_->ASurfaceTransaction_setGeometry(transaction, linear_.control, source, destination,
                                              linearBufferTransform(preTransform_));
        ndk_->ASurfaceTransaction_setBufferTransparency(transaction, linear_.control,
                                                        ASURFACE_TRANSACTION_TRANSPARENCY_OPAQUE);
        ndk_->ASurfaceTransaction_setBufferDataSpace(transaction, linear_.control, ADATASPACE_SRGB);
        ndk_->ASurfaceTransaction_setVisibility(transaction, linear_.control, ASURFACE_TRANSACTION_VISIBILITY_SHOW);
        linear_.shown = true;
    }
    // Takes the fence
    ndk_->ASurfaceTransaction_setBuffer(transaction, linear_.control, linear_.buffer, drawnFd);
    ndk_->ASurfaceTransaction_apply(transaction);
    ndk_->ASurfaceTransaction_delete(transaction);
    return result == VK_SUCCESS;
}

// Takes the layer off the screen. The compositor keeps the buffer for as long as it reads it.
void VulkanRenderer::detachLinearLayer() {
    if (!linear_.control) return;
    ASurfaceTransaction* transaction = ndk_->ASurfaceTransaction_create();
    ndk_->ASurfaceTransaction_reparent(transaction, linear_.control, nullptr);
    ndk_->ASurfaceTransaction_apply(transaction);
    ndk_->ASurfaceTransaction_delete(transaction);
    ndk_->ASurfaceControl_release(linear_.control);
    linear_.control = nullptr;
}

// With nothing of it in use by the GPU
void VulkanRenderer::destroyLinearLayer() {
    detachLinearLayer();
    if (linear_.drawn) vk_.vkDestroySemaphore(device_, linear_.drawn, nullptr);
    if (linear_.framebuffer) vk_.vkDestroyFramebuffer(device_, linear_.framebuffer, nullptr);
    if (linear_.renderPass) vk_.vkDestroyRenderPass(device_, linear_.renderPass, nullptr);
    if (linear_.view) vk_.vkDestroyImageView(device_, linear_.view, nullptr);
    if (linear_.image) vk_.vkDestroyImage(device_, linear_.image, nullptr);
    if (linear_.memory) vk_.vkFreeMemory(device_, linear_.memory, nullptr);
    if (linear_.buffer) ndk_->AHardwareBuffer_release(linear_.buffer);
    linear_ = {};
}

}  // namespace vkr
