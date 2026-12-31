// SPDX-License-Identifier: GPL-3.0-only
// "Direct to screen" on Android: the renderer's pictures on a layer of its own above the window.
#pragma once

#include "pyrowave_vulkan.h"
#include "direct_buffers.h"
#include "../vulkan/ndk_api.h"

namespace pyrowave_renderer {

// What Java asks for (PyroWaveDecoderRenderer.SCREEN_*): the setting "Direct to screen"
constexpr int SCREEN_QUEUED = 0;
constexpr int SCREEN_DIRECT = 1;
constexpr int SCREEN_FRONT_BUFFER = 2;

// What orders a draw after the one before it, for every render pass the renderer's pipelines draw into:
// Vulkan asks for the same dependencies in all of them. `inPlace`: into the image on screen.
inline VkSubpassDependency drawDependency(bool inPlace) {
    VkSubpassDependency dependency = {};
    dependency.srcSubpass = VK_SUBPASS_EXTERNAL;
    dependency.dstSubpass = 0;
    dependency.srcStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
    dependency.dstStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
    if (inPlace) dependency.srcAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT;
    dependency.dstAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT;
    return dependency;
}

// Each picture is drawn into a hardware buffer and handed to the compositor with the refresh it is
// for, on a child layer of the window. Without a swapchain in between, none waits behind another,
// and the compositor answers with the time the display showed it.
//
// The swapchain stays: it shows the first pictures, gives the window a buffer of its own size,
// which the compositor scales and cuts the layer by, and takes over again when the layer can't be
// had, on another size, and for Frame Warp and frame generation. The layer then goes a moment
// after the swapchain's next picture is there, so nothing older shows in between.
//
// Present thread only, except the compositor's answers, which reach the layer's buffers alone.
class DirectScreen {
public:
    explicit DirectScreen(VulkanLoader &vk) : vk(vk) {}

    // Android 12 gives every window a compositor-side queue; before it the child's place and size
    // followed other rules.
    static constexpr int MIN_API = 31;
    // The swapchain shows this many pictures first
    static constexpr int PICTURES_BEFORE = 8;

    // Before the device is made: whether it is wanted and can be had, with the device's extensions.
    void offer(VkInstance instance, VkPhysicalDevice physical, bool wanted, bool extensions);
    bool offered() const { return isOffered; }
    // Offered, and not given up since
    bool usable() const { return isOffered && !refused; }

    // Makes the layer and its first buffers, one with each call, so that no picture waits for all of
    // them. True once pictures can go there. `pass` describes the renderer's render pass.
    bool prepare(VkDevice device, uint32_t queueFamily, ANativeWindow *window, VkFormat format, VkExtent2D extent,
                 PyroWaveExtent display, int rotation);
    bool prepared() const { return layer != nullptr && layer->buffers.count() >= Buffers::FIRST && !refused; }

    // A free buffer for the next draw; false without one. drawing() until show().
    bool take(int64_t nowNs);
    bool stuck(int64_t nowNs, int64_t inViewSinceNs) const { return layer != nullptr && layer->buffers.stuck(nowNs, inViewSinceNs); }
    bool drawing() const { return current >= 0; }
    VkRenderPass renderPass() const { return pass; }
    VkFramebuffer framebuffer() const { return images[current].framebuffer; }
    const VkSemaphore *drawn() const { return &images[current].drawn; }
    // Around the draw into it: from the compositor, and back to it
    void beginDraw(VkCommandBuffer cmd) const { barrier(cmd, true); }
    void endDraw(VkCommandBuffer cmd) const { barrier(cmd, false); }

    struct Look {
        int32_t dataspace;
        const VkHdrMetadataEXT *hdr;  // Null without any
    };
    struct SyncFences {
        int64_t signalNs(int fd) const;
        void close(int fd) const { ::close(fd); }
    };
    using Buffers = PyroDirectBuffers<SyncFences>;
    using Picture = Buffers::Picture;

    // After the submit that signals drawn(): on the display at the first refresh from `desiredNs` on,
    // 0 for the next. False when it could not be handed over; the layer is then given up.
    bool show(const Picture &picture, int64_t desiredNs, const Look &look);

    // Any thread: whether the layer covers the window's own picture
    bool shown() const { return isShown.load(std::memory_order_relaxed); }
    bool pending() const { return layer != nullptr && layer->buffers.pending(); }
    template <class Shown>
    void collect(int64_t nowNs, Shown &&onShown) {
        if (layer != nullptr) layer->buffers.collect(nowNs, onShown);
    }

    // Not again in this stream
    void giveUp(const char *why);
    // With the device idle: everything of the old size goes. What the layer shows stays until leave().
    void retire();
    // Takes the layer off the window, at `atNs` or at once for 0. prepare() makes a new one after retire().
    void leave(int64_t atNs);
    // Whether the layer left without retire(): once its draws have finished, dropImages() frees them.
    bool leftImages() const { return layer == nullptr && images[0].buffer != nullptr; }
    void dropImages() { destroyImages(); }

private:
    // Outlives the renderer until the compositor has answered every picture
    struct Layer {
        const NdkApi *ndk;
        ASurfaceControl *control;
        Buffers buffers;
        Layer(const NdkApi *ndk, ASurfaceControl *control) : ndk(ndk), control(control) {}
        ~Layer() { ndk->ASurfaceControl_release(control); }
    };
    struct Answer {
        std::shared_ptr<Layer> layer;
        Buffers::Handed handed;
    };
    struct Image {
        AHardwareBuffer *buffer = nullptr;
        VkImage image = VK_NULL_HANDLE;
        VkDeviceMemory memory = VK_NULL_HANDLE;
        VkImageView view = VK_NULL_HANDLE;
        VkFramebuffer framebuffer = VK_NULL_HANDLE;
        VkSemaphore drawn = VK_NULL_HANDLE;
    };

    static void onAnswer(void *context, ASurfaceTransactionStats *stats);
    const char *makePass();
    const char *makeImage(Image &out);
    const char *fillImage(Image &out);
    void destroyImage(Image &image);
    void destroyImages();
    void barrier(VkCommandBuffer cmd, bool begin) const;

    VulkanLoader &vk;
    const NdkApi *ndk = nullptr;
    bool isOffered = false;
    bool refused = false;
    std::atomic<bool> isShown{false};

    VkDevice device = VK_NULL_HANDLE;
    uint32_t family = 0;
    VkFormat format = VK_FORMAT_UNDEFINED;
    VkExtent2D extent = {};
    PyroWaveExtent displayExtent = {};
    int rotationQuarterTurns = 0;
    PFN_vkGetAndroidHardwareBufferPropertiesANDROID getBufferProperties = nullptr;
    PFN_vkGetSemaphoreFdKHR getSemaphoreFd = nullptr;
    VkRenderPass pass = VK_NULL_HANDLE;
    Image images[Buffers::MAX];
    std::shared_ptr<Layer> layer;
    std::shared_ptr<Layer> leaving;  // Retired, but still on the window
    int current = -1;
    int32_t shownDataspace = -1;
    VkHdrMetadataEXT shownHdr = {};
};

}  // namespace pyrowave_renderer
