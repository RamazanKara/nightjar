// SPDX-License-Identifier: GPL-3.0-only
// "Direct to screen" on Android (direct_screen.h).

#include "direct_screen.h"

#include "../vulkan/linear_front_buffer.h"

#include <linux/sync_file.h>
#include <poll.h>

namespace pyrowave_renderer {

int64_t DirectScreen::SyncFences::signalNs(int fd) const {
    pollfd waiting = {fd, POLLIN, 0};
    if (poll(&waiting, 1, 0) <= 0) return -1;
    sync_fence_info fences[8] = {};
    sync_file_info info = {};
    info.num_fences = 8;
    info.sync_fence_info = reinterpret_cast<uintptr_t>(fences);
    if (ioctl(fd, SYNC_IOC_FILE_INFO, &info) != 0 || info.status != 1) return 0;
    int64_t lastNs = 0;
    for (uint32_t i = 0; i < info.num_fences && i < 8; ++i) lastNs = std::max(lastNs, int64_t(fences[i].timestamp_ns));
    return lastNs;
}

void DirectScreen::offer(VkInstance instance, VkPhysicalDevice physical, bool wanted, bool extensions) {
    isOffered = false;
    if (!wanted) return;
    char value[PROP_VALUE_MAX] = {};
    __system_property_get("debug.nightjar.direct_to_screen", value);
    if (vkr::linearLayerSwitchedOff(value)) {
        LOGI("Direct to screen: switched off with debug.nightjar.direct_to_screen");
        return;
    }
    const int api = __system_property_get("ro.build.version.sdk", value) > 0 ? atoi(value) : 0;
    ndk = loadNdkApi();
    const char *missing = api < MIN_API ? "needs Android 12" :
            !extensions ? "the GPU driver can't share buffers and fences" :
            ndk == nullptr || !ndk->hasSurfacePresents() ? "missing functions" : nullptr;
    const auto semaphoreProperties = reinterpret_cast<PFN_vkGetPhysicalDeviceExternalSemaphoreProperties>(
        vk.GetInstanceProcAddr(instance, "vkGetPhysicalDeviceExternalSemaphoreProperties"));
    if (missing == nullptr) {
        VkPhysicalDeviceExternalSemaphoreInfo asked = {VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_EXTERNAL_SEMAPHORE_INFO};
        asked.handleType = VK_EXTERNAL_SEMAPHORE_HANDLE_TYPE_SYNC_FD_BIT;
        VkExternalSemaphoreProperties answer = {VK_STRUCTURE_TYPE_EXTERNAL_SEMAPHORE_PROPERTIES};
        if (semaphoreProperties != nullptr) semaphoreProperties(physical, &asked, &answer);
        if ((answer.externalSemaphoreFeatures & VK_EXTERNAL_SEMAPHORE_FEATURE_EXPORTABLE_BIT) == 0) {
            missing = "the GPU driver can't export a fence";
        }
    }
    isOffered = missing == nullptr;
    if (!isOffered) LOGI("Direct to screen: not here, %s", missing);
}

bool DirectScreen::prepare(VkDevice onDevice, uint32_t queueFamily, ANativeWindow *window, VkFormat outputFormat,
                           VkExtent2D size, PyroWaveExtent display, int rotation) {
    if (!isOffered || refused || leaving != nullptr || leftImages()) return false;
    const char *failed = nullptr;
    if (layer == nullptr) {
        device = onDevice;
        family = queueFamily;
        format = outputFormat;
        extent = size;
        displayExtent = display;
        rotationQuarterTurns = rotation;
        getBufferProperties = reinterpret_cast<PFN_vkGetAndroidHardwareBufferPropertiesANDROID>(
            vk.GetDeviceProcAddr(device, "vkGetAndroidHardwareBufferPropertiesANDROID"));
        getSemaphoreFd = reinterpret_cast<PFN_vkGetSemaphoreFdKHR>(vk.GetDeviceProcAddr(device, "vkGetSemaphoreFdKHR"));
        if (getBufferProperties == nullptr || getSemaphoreFd == nullptr) failed = "missing Vulkan functions";
        else if (vkr::linearBufferFormat(format) == 0) failed = "output format";
        else failed = makePass();
        if (failed == nullptr) {
            // Null for a window that is not a surface of its own, such as a TextureView's
            ASurfaceControl *control = ndk->ASurfaceControl_createFromWindow(window, "Nightjar pictures");
            if (control == nullptr) failed = "the window takes no layer";
            else layer = std::make_shared<Layer>(ndk, control);
        }
    }
    if (failed == nullptr && layer->buffers.count() < Buffers::FIRST) {
        failed = makeImage(images[layer->buffers.count()]);
        if (failed == nullptr) layer->buffers.add();
    }
    if (failed != nullptr) {
        giveUp(failed);
        // Nothing was drawn into them, and nothing shown
        destroyImages();
        layer.reset();
        return false;
    }
    return prepared();
}

const char *DirectScreen::makePass() {
    if (pass != VK_NULL_HANDLE) return nullptr;
    // Compatible with the renderer's own, whose pipelines draw into it: only the layouts may differ, and
    // here they are the barriers'
    VkAttachmentDescription attachment = {};
    attachment.format = format;
    attachment.samples = VK_SAMPLE_COUNT_1_BIT;
    attachment.loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR;  // Black letterbox bars.
    attachment.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
    attachment.stencilLoadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE;
    attachment.stencilStoreOp = VK_ATTACHMENT_STORE_OP_DONT_CARE;
    attachment.initialLayout = attachment.finalLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
    VkAttachmentReference colorRef = {0, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL};
    VkSubpassDescription subpass = {};
    subpass.pipelineBindPoint = VK_PIPELINE_BIND_POINT_GRAPHICS;
    subpass.colorAttachmentCount = 1;
    subpass.pColorAttachments = &colorRef;
    VkRenderPassCreateInfo info = {VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO};
    info.attachmentCount = 1;
    info.pAttachments = &attachment;
    info.subpassCount = 1;
    info.pSubpasses = &subpass;
    const VkSubpassDependency dependency = drawDependency(false);
    info.dependencyCount = 1;
    info.pDependencies = &dependency;
    return vk.CreateRenderPass(device, &info, nullptr, &pass) == VK_SUCCESS ? nullptr : "no render pass";
}

// What failed, or null. A failed one is destroyed.
const char *DirectScreen::makeImage(Image &out) {
    const char *failed = fillImage(out);
    if (failed != nullptr) destroyImage(out);
    return failed;
}

const char *DirectScreen::fillImage(Image &out) {
    AHardwareBuffer_Desc desc = {};
    desc.width = extent.width;
    desc.height = extent.height;
    desc.layers = 1;
    desc.format = vkr::linearBufferFormat(format);
    desc.usage = AHARDWAREBUFFER_USAGE_GPU_FRAMEBUFFER | AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE |
                 AHARDWAREBUFFER_USAGE_COMPOSER_OVERLAY;
    if (ndk->AHardwareBuffer_allocate(&desc, &out.buffer) != 0) {
        out.buffer = nullptr;
        return "a buffer was refused";
    }
    VkAndroidHardwareBufferFormatPropertiesANDROID held = {
        VK_STRUCTURE_TYPE_ANDROID_HARDWARE_BUFFER_FORMAT_PROPERTIES_ANDROID};
    VkAndroidHardwareBufferPropertiesANDROID props = {VK_STRUCTURE_TYPE_ANDROID_HARDWARE_BUFFER_PROPERTIES_ANDROID,
                                                      &held};
    if (getBufferProperties(device, out.buffer, &props) != VK_SUCCESS || held.format != format ||
        props.memoryTypeBits == 0) return "Vulkan can't use the buffer";

    VkExternalMemoryImageCreateInfo external = {VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO};
    external.handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_ANDROID_HARDWARE_BUFFER_BIT_ANDROID;
    VkImageCreateInfo imageInfo = {VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO, &external};
    imageInfo.imageType = VK_IMAGE_TYPE_2D;
    imageInfo.format = format;
    imageInfo.extent = {extent.width, extent.height, 1};
    imageInfo.mipLevels = 1;
    imageInfo.arrayLayers = 1;
    imageInfo.samples = VK_SAMPLE_COUNT_1_BIT;
    imageInfo.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
    if (vk.CreateImage(device, &imageInfo, nullptr, &out.image) != VK_SUCCESS) return "no image";
    VkMemoryDedicatedAllocateInfo dedicated = {VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO};
    dedicated.image = out.image;
    VkImportAndroidHardwareBufferInfoANDROID import = {VK_STRUCTURE_TYPE_IMPORT_ANDROID_HARDWARE_BUFFER_INFO_ANDROID,
                                                       &dedicated, out.buffer};
    VkMemoryAllocateInfo allocation = {VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, &import};
    allocation.allocationSize = props.allocationSize;
    allocation.memoryTypeIndex = uint32_t(__builtin_ctz(props.memoryTypeBits));
    if (vk.AllocateMemory(device, &allocation, nullptr, &out.memory) != VK_SUCCESS ||
        vk.BindImageMemory(device, out.image, out.memory, 0) != VK_SUCCESS) return "the import failed";

    VkImageViewCreateInfo viewInfo = {VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
    viewInfo.image = out.image;
    viewInfo.viewType = VK_IMAGE_VIEW_TYPE_2D;
    viewInfo.format = format;
    viewInfo.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    if (vk.CreateImageView(device, &viewInfo, nullptr, &out.view) != VK_SUCCESS) return "no image view";
    VkFramebufferCreateInfo framebufferInfo = {VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO};
    framebufferInfo.renderPass = pass;
    framebufferInfo.attachmentCount = 1;
    framebufferInfo.pAttachments = &out.view;
    framebufferInfo.width = extent.width;
    framebufferInfo.height = extent.height;
    framebufferInfo.layers = 1;
    if (vk.CreateFramebuffer(device, &framebufferInfo, nullptr, &out.framebuffer) != VK_SUCCESS) return "no framebuffer";

    VkExportSemaphoreCreateInfo exported = {VK_STRUCTURE_TYPE_EXPORT_SEMAPHORE_CREATE_INFO};
    exported.handleTypes = VK_EXTERNAL_SEMAPHORE_HANDLE_TYPE_SYNC_FD_BIT;
    VkSemaphoreCreateInfo semaphore = {VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO, &exported};
    return vk.CreateSemaphore(device, &semaphore, nullptr, &out.drawn) == VK_SUCCESS ? nullptr : "no semaphore";
}

void DirectScreen::destroyImage(Image &image) {
    if (image.drawn != VK_NULL_HANDLE) vk.DestroySemaphore(device, image.drawn, nullptr);
    if (image.framebuffer != VK_NULL_HANDLE) vk.DestroyFramebuffer(device, image.framebuffer, nullptr);
    if (image.view != VK_NULL_HANDLE) vk.DestroyImageView(device, image.view, nullptr);
    if (image.image != VK_NULL_HANDLE) vk.DestroyImage(device, image.image, nullptr);
    if (image.memory != VK_NULL_HANDLE) vk.FreeMemory(device, image.memory, nullptr);
    // The compositor keeps the one it shows
    if (image.buffer != nullptr) ndk->AHardwareBuffer_release(image.buffer);
    image = {};
}

void DirectScreen::destroyImages() {
    for (Image &image : images) destroyImage(image);
    if (pass != VK_NULL_HANDLE) vk.DestroyRenderPass(device, pass, nullptr);
    pass = VK_NULL_HANDLE;
}

bool DirectScreen::take(int64_t nowNs) {
    if (current >= 0) return true;  // Of a draw that was not submitted
    current = layer->buffers.take(nowNs);
    if (current < 0 && layer->buffers.canGrow()) {
        const char *failed = makeImage(images[layer->buffers.count()]);
        if (failed == nullptr) {
            layer->buffers.add();
            current = layer->buffers.take(nowNs);
        } else {
            layer->buffers.keepCount();
            LOGW("Direct to screen: stays at %d buffers, %s", layer->buffers.count(), failed);
        }
    }
    return current >= 0;
}

void DirectScreen::barrier(VkCommandBuffer cmd, bool begin) const {
    VkImageMemoryBarrier change = {VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER};
    // What the buffer held is drawn over, so it is not taken from the compositor's queue family
    change.srcAccessMask = begin ? 0 : VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT;
    change.dstAccessMask = begin ? VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT : 0;
    change.oldLayout = begin ? VK_IMAGE_LAYOUT_UNDEFINED : VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL;
    change.newLayout = begin ? VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL : VK_IMAGE_LAYOUT_GENERAL;
    change.srcQueueFamilyIndex = begin ? VK_QUEUE_FAMILY_IGNORED : family;
    change.dstQueueFamilyIndex = begin ? VK_QUEUE_FAMILY_IGNORED : VK_QUEUE_FAMILY_FOREIGN_EXT;
    change.image = images[current].image;
    change.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    vk.CmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
                          begin ? VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT : VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT,
                          0, 0, nullptr, 0, nullptr, 1, &change);
}

// On a thread of the compositor's client
void DirectScreen::onAnswer(void *context, ASurfaceTransactionStats *stats) {
    const std::unique_ptr<Answer> answer(static_cast<Answer *>(context));
    Layer &layer = *answer->layer;
    const int releaseFence = answer->handed.before < 0 ? -1 :
            layer.ndk->ASurfaceTransactionStats_getPreviousReleaseFenceFd(stats, layer.control);
    layer.buffers.answered(answer->handed, releaseFence,
                           layer.ndk->ASurfaceTransactionStats_getPresentFenceFd(stats));
}

bool DirectScreen::show(const Picture &picture, int64_t desiredNs, const Look &look) {
    Image &image = images[current];
    VkSemaphoreGetFdInfoKHR info = {VK_STRUCTURE_TYPE_SEMAPHORE_GET_FD_INFO_KHR};
    info.semaphore = image.drawn;
    info.handleType = VK_EXTERNAL_SEMAPHORE_HANDLE_TYPE_SYNC_FD_BIT;
    int drawnFd = -1;  // Also what a draw that has already finished may give
    const VkResult exported = getSemaphoreFd(device, &info, &drawnFd);
    const int index = current;
    current = -1;
    if (exported != VK_SUCCESS) {
        LOGE("Direct to screen: vkGetSemaphoreFdKHR %d", exported);
        giveUp("a draw's fence could not be exported");
        return false;
    }

    ASurfaceControl *control = layer->control;
    ASurfaceTransaction *transaction = ndk->ASurfaceTransaction_create();
    if (!shown()) {
        // In the window's own coordinates, which are not pre-rotated
        const ARect source = {0, 0, int32_t(extent.width), int32_t(extent.height)};
        const ARect destination = {0, 0, int32_t(displayExtent.width), int32_t(displayExtent.height)};
        constexpr VkSurfaceTransformFlagBitsKHR TURNS[] = {
            VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR, VK_SURFACE_TRANSFORM_ROTATE_90_BIT_KHR,
            VK_SURFACE_TRANSFORM_ROTATE_180_BIT_KHR, VK_SURFACE_TRANSFORM_ROTATE_270_BIT_KHR};
        ndk->ASurfaceTransaction_setGeometry(transaction, control, source, destination,
                                             vkr::linearBufferTransform(TURNS[rotationQuarterTurns & 3]));
        ndk->ASurfaceTransaction_setBufferTransparency(transaction, control, ASURFACE_TRANSACTION_TRANSPARENCY_OPAQUE);
        ndk->ASurfaceTransaction_setVisibility(transaction, control, ASURFACE_TRANSACTION_VISIBILITY_SHOW);
        shownDataspace = -1;
        shownHdr = {};
        LOGI("Direct to screen: on, %ux%u", extent.width, extent.height);
    }
    if (look.dataspace != shownDataspace) {
        ndk->ASurfaceTransaction_setBufferDataSpace(transaction, control, ADataSpace(look.dataspace));
        shownDataspace = look.dataspace;
    }
    const VkHdrMetadataEXT hdr = look.hdr != nullptr ? *look.hdr : VkHdrMetadataEXT{};
    if (std::memcmp(&hdr, &shownHdr, sizeof(hdr)) != 0) {
        AHdrMetadata_smpte2086 mastering = {
            {hdr.displayPrimaryRed.x, hdr.displayPrimaryRed.y}, {hdr.displayPrimaryGreen.x, hdr.displayPrimaryGreen.y},
            {hdr.displayPrimaryBlue.x, hdr.displayPrimaryBlue.y}, {hdr.whitePoint.x, hdr.whitePoint.y},
            hdr.maxLuminance, hdr.minLuminance};
        AHdrMetadata_cta861_3 content = {hdr.maxContentLightLevel, hdr.maxFrameAverageLightLevel};
        ndk->ASurfaceTransaction_setHdrMetadata_smpte2086(transaction, control, look.hdr ? &mastering : nullptr);
        ndk->ASurfaceTransaction_setHdrMetadata_cta861_3(transaction, control, look.hdr ? &content : nullptr);
        shownHdr = hdr;
    }
    ndk->ASurfaceTransaction_setBuffer(transaction, control, image.buffer, drawnFd);  // Takes the fence
    if (desiredNs > 0) ndk->ASurfaceTransaction_setDesiredPresentTime(transaction, desiredNs);
    const auto handed = layer->buffers.handOver(index, picture, nowNs());
    ndk->ASurfaceTransaction_setOnComplete(transaction, new Answer{layer, handed}, onAnswer);
    ndk->ASurfaceTransaction_apply(transaction);
    ndk->ASurfaceTransaction_delete(transaction);
    isShown.store(true, std::memory_order_relaxed);
    return true;
}

void DirectScreen::giveUp(const char *why) {
    if (refused) return;
    refused = true;
    LOGW("Direct to screen: back to the swapchain, %s", why);
}

void DirectScreen::retire() {
    current = -1;
    destroyImages();
    if (shown() && leaving == nullptr) leaving = std::move(layer);
    layer.reset();
}

void DirectScreen::leave(int64_t atNs) {
    if (!shown()) return;
    const std::shared_ptr<Layer> gone = leaving != nullptr ? std::move(leaving) : std::move(layer);
    leaving.reset();
    layer.reset();
    ASurfaceTransaction *transaction = ndk->ASurfaceTransaction_create();
    ndk->ASurfaceTransaction_reparent(transaction, gone->control, nullptr);
    if (atNs > 0) ndk->ASurfaceTransaction_setDesiredPresentTime(transaction, atNs);
    ndk->ASurfaceTransaction_apply(transaction);
    ndk->ASurfaceTransaction_delete(transaction);
    isShown.store(false, std::memory_order_relaxed);
    LOGI("Direct to screen: off");
}

}  // namespace pyrowave_renderer
