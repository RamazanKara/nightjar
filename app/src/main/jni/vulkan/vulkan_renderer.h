#pragma once
// Modified 2026-12-30 for RamazanKara/Rubylight to track HDR buffer dataspaces.
// Modified 2026-12-28 for RamazanKara/Rubylight to report gaps in presentation feedback.
// Moonlight-X (see SOURCE), modified 2026-12-21 for RamazanKara/Rubylight to share HDR10+ metadata.

#include <android/native_window.h>
#include <android/hardware_buffer.h>
#include <algorithm>
#include <atomic>
#include <condition_variable>
#include <cstdint>
#include <deque>
#include <functional>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <unordered_map>
#include <vector>

#include "../frame_gen/schedule.h"
#include "../frame_gen/vulkan_frame_gen.h"
#include "../frame_warp_api.h"
#include "../frame_warp_mask.h"
#include "../lens_draw.h"
#include "../window-dataspace/hdr_dataspace.h"
#include "../window-dataspace/window_dataspace.h"
#include "decoder_fence.h"
#include "draw_counts.h"
#include "fixed_rings.h"
#include "frame_pacer.h"
#include "hdr10plus_window.h"
#include "ndk_api.h"
#include "output_format.h"
#include "pacer_trace.h"
#include "perf_hint.h"
#include "present_scheduler.h"
#include "vk_api.h"
#include "front_buffer_compression.h"
#include "linear_front_buffer.h"

namespace vkr {

struct RendererConfig {
    int streamWidth = 0;
    int streamHeight = 0;
    int streamFps = 60;
    int framePacing = 0;       // PreferenceConfiguration.FRAME_PACING_*
    int jitterBuffer = 1;      // PreferenceConfiguration.JITTER_BUFFER_*
    int ditherMode = 0;        // 0 = off, 1 = low, 2 = high
    int colorspace = 1;        // MoonBridge.COLORSPACE_*
    bool fullRange = false;
    bool tenBit = false;       // The stream is 10-bit
    int hdrTransfer = 0;       // Its HDR: kHdrTransferPq or kHdrTransferHlg (output_format.h)
    float displayRefreshHz = 60.0f;
    bool frontBuffer = false;    // Draw on arrival into a shared image where supported
    std::string codec;           // h264, hevc or av1, for pacer traces
    std::string decoderName;     // The MediaCodec decoder, for pacer traces
    std::string traceDirectory;  // Where pacer traces go when enabled (see PacerTrace)
    std::string linearMark;      // The file for LinearSetUpMark
    int appVersion = 0;
    // Optional custom Vulkan driver from GpuDriverStore (empty = system libvulkan.so)
    std::string customDriverHooksDir;
    std::string customDriverDir;
    std::string customDriverName;
    // Frame Warp's table (frame_warp_api.h) when the stream draws it, else null
    const FrameWarpApi* frameWarp = nullptr;
    // Frame generation's table (frame_gen_api.h) when the stream has it on, else null
    const FrameGenApi* frameGen = nullptr;
};

namespace renderer_detail { struct PushConstants; }

// Decoded frame held until it is replaced on screen and the GPU is done with it: an image from
// the image reader
class VulkanRenderer;
struct VideoFrame {
    VideoFrame(const NdkApi* ndk, AImage* image) : ndk(ndk), image(image) {}
    // Tells the renderer's present reports if the frame never reached the screen
    ~VideoFrame();
    VideoFrame(const VideoFrame&) = delete;
    VideoFrame& operator=(const VideoFrame&) = delete;

    const NdkApi* ndk = nullptr;
    AImage* image = nullptr;
    AHardwareBuffer* buffer = nullptr;  // Owned by image

    // Where the capture latency statistics count from, on our clock: the host's capture with clock
    // sync, or else its first packet arriving less the host's processing time. Zero when the host
    // gave no processing time (the frame repeats an earlier one).
    int64_t originNs = 0;
    bool originSynced = false;
    uint32_t bytes = 0;  // Encoded; for frame generation only, 0 when not known
    bool presentCounted = false;  // Its capture to present is counted, or will be when reported
    // A present of it was queued, so its present report is on its way (or already made). A frame
    // released without one was dropped.
    bool presentQueued = false;
    VulkanRenderer* reporter = nullptr;

    AImageCropRect crop {};
    FrameTiming timing;
    // Its frame number, which Frame Warp's shift is for; -1 unknown or without Frame Warp
    int64_t frameNumber = -1;
    // The frame's HDR10+ metadata (the T.35 payload from the country code on), or null without it:
    // the last the decoder side was given for this frame or an earlier one (noteHdr10Plus())
    std::shared_ptr<const std::vector<uint8_t>> hdr10Plus;
    // The decoder's fence while the GPU is to wait for it (gpuDecodeWait_), until the image is
    // known to be written
    vkr::DecoderFence decodeFence;
};
using FramePtr = std::shared_ptr<VideoFrame>;

// Renders MediaCodec output with Vulkan.
//
// MediaCodec writes into an AImageReader. Each frame's AHardwareBuffer is imported into
// Vulkan without a copy, converted from YCbCr by the sampler, dithered, and drawn to a
// swapchain on the output surface. A dedicated thread presents on Choreographer vsyncs, with
// FramePacer choosing the frame for each one.
class VulkanRenderer {
public:
    // Whether this device (or the optional custom Vulkan driver) can run the renderer at all
    static bool probe(const std::string& customHooksDir = {},
                      const std::string& customDriverDir = {},
                      const std::string& customDriverName = {});
    // The last probe() found VK_EXT_swapchain_colorspace, which the native HDR colour spaces need:
    // only then is HLG asked for on this renderer (VulkanRendererBridge.drawsHlg)
    static bool probedHdrColorSpaces();

    // Why the last probe() or create() failed, or the last thing that went wrong: the final
    // error the renderer logged. Empty if nothing has.
    static std::string lastError();

    // Returns null if the renderer can't run on this device or surface
    static std::unique_ptr<VulkanRenderer> create(ANativeWindow* output, const RendererConfig& config);

    ~VulkanRenderer();

    // Surface MediaCodec writes into. Owned by the renderer.
    ANativeWindow* decoderWindow() const { return decoderWindow_; }

    void setHdrMode(bool enabled, const uint8_t* metadata, size_t metadataLength);

    // Switches the jitter buffer preset for the rest of the stream
    void setJitterBuffer(JitterBuffer jitterBuffer);

    // VRR is chosen or the screen sets its own refresh: the pacer holds no frame for its turn
    // (FramePacer::setAdaptiveRefresh)
    void setAdaptiveRefresh(bool adaptive);

    // Live stream frame-rate update (0x553C) so Balanced turns, held multiples and phase slots
    // follow the new cadence immediately without restarting the Vulkan renderer.
    void setStreamFrameRateMilliHz(int fpsMilliHz);

    // How long after the display's vsync Choreographer's frame times are (Display's app vsync
    // offset), which a front buffer has to allow for to know when the scan starts
    void setVsyncOffsetNs(int64_t offsetNs) { vsyncOffsetNs_ = offsetNs; }

    // Network timing of a frame, for pacer traces and the capture latency statistics
    // sessionNowNs: the session clock (the one receiveNs and enqueueNs are on) as it reads now.
    // bytes: its encoded size.
    void noteReceived(int64_t hostPtsNs, int64_t receiveNs, int64_t enqueueNs, int64_t hostProcessingNs,
                      int64_t sessionNowNs, uint32_t bytes);

    // HDR10+ metadata from the frame queued to the decoder with this timestamp on, until the next
    // call: the T.35 payload of its HDR10+ SEI or metadata OBU, from the country code on. Passed to
    // the output window with the first present of such a frame while HDR10 passes through
    // (hdr10plus_window.h). Frames must be noted in decode order.
    void noteHdr10Plus(int64_t hostPtsNs, const uint8_t* data, size_t size);

    // Whether HDR10+ reaches the output window: kHdr10PlusNone until a frame carrying it is
    // presented, then kHdr10PlusPassed, or kHdr10PlusRefused for good once the window refused it
    // (an unknown window layout or an error from the platform; HDR10's static metadata stays).
    static constexpr int kHdr10PlusNone = 0;
    static constexpr int kHdr10PlusPassed = 1;
    static constexpr int kHdr10PlusRefused = 2;
    int hdr10PlusState() const { return hdr10PlusState_.load(); }

    // Stops presenting and lets go of the output surface. Safe to call more than once.
    void stop();

    // The renderer can no longer present (device lost, or renders failing over and over), so
    // the picture is frozen. The caller should end the stream with the reason.
    bool fatal() const { return fatal_.load(); }
    std::string fatalReason();

    // Frames presented since the last call
    uint32_t takePresentedFrames() { return presentedFrames_.exchange(0); }
    // Pictures never shown since the last call, by reason, and swapchain images that never came
    DrawCounts::Taken takeDrawCounts() { return drawCounts_.take(); }
    // Whether a present used VK_GOOGLE_display_timing, which reportsPresentTimes() only says is there
    bool presentsTimed() const { return drawCounts_.presentsTimed(); }
    // A front buffer was asked for but the swapchain couldn't have one, so the normal one is used
    bool frontBufferUnavailable() const { return frontBufferUnavailable_; }
    // The swapchain is a front buffer
    bool frontBufferActive() const { return frontBuffer_; }
    // Whether the output window itself holds the picture on screen, for Android's PixelCopy. Draws it
    // there if it is only in the layer above; false if that didn't work out in time.
    bool pictureInWindow();
    // The swapchain is a front buffer, compression disable was requested, and the driver did not
    // confirm framebuffer compression is disabled (e.g. Adreno UBWC stayed active), nor is there a
    // linear layer to draw into instead.
    bool frontBufferCompressionUnconfirmed() const {
        return frontBufferCompressionUnconfirmed_.load(std::memory_order_acquire);
    }
    // The PC sends HDR, but the surface took no HDR format or dataspace, so it is tone mapped to SDR
    bool hdrToneMapped() const { return hdrToneMapped_; }
    bool hdrDataspaceMismatch() const { return hdrDataspaceMismatch_; }
    // Frame Warp is drawn: the stream asked for it and its pass was set up (init())
    bool drawsFrameWarp() const { return warpApi_ != nullptr; }

    // Frame generation as it stands, and the predicted pictures presented since the last call
    framegen::Status frameGenStatus() const;
    uint32_t takePredictedFrames() { return predictedFrames_.exchange(0); }
    // Whether the screen has refreshes between the stream's pictures: 1, 0, or -1 before that is known
    int frameGenFits() const { return genFits_; }
    // The device is too hot for it, until told otherwise
    void setFrameGenPaused(bool paused) { genPaused_ = paused; }
    // FRAME_GEN_METHOD_*, before the stream's first picture or during it
    void setFrameGenMethod(int32_t method) { if (frameGen_) frameGen_->ask(method); }

    // The magnifier (lens_draw.h), a zoom of 0 to close it: drawn with every picture from the next
    // on, and with the one on screen again when none is coming. Never into a front buffer.
    void setLens(const LensDraw& lens);

    // Client-side 3D color LUT (RGBA16F, R-fastest). Uploads happen on the render thread.
    static constexpr int kLutStatusNone = 0;
    static constexpr int kLutStatusUploaded = 1;
    static constexpr int kLutStatusActive = 2;
    static constexpr int kLutStatusFailed = 3;
    void setColorLut(uint32_t size, const float domainMin[3], const float domainMax[3],
                     const uint8_t* rgba16f, size_t byteLen, bool forHdr, bool enabled, int64_t revision);
    // Instant A/B bypass toggle without freeing the uploaded 3D LUT texture.
    void setColorLutEnabled(bool enabled);
    // Clears the uploaded 3D LUT on the render thread.
    void clearColorLut(int64_t revision);
    uint64_t colorLutStatusPacked() const { return lutStatusPacked_.load(std::memory_order_acquire); }
    int64_t colorLutStatusRevision() const {
        return static_cast<int64_t>(lutStatusPacked_.load(std::memory_order_acquire) >> 2);
    }
    int colorLutStatusState() const {
        return static_cast<int>(lutStatusPacked_.load(std::memory_order_acquire) & 3ULL);
    }
    // True when a matching 3D LUT is actively applied to the current output domain.
    bool colorLutActive() const { return colorLutActiveAtomic_.load(std::memory_order_relaxed); }
    // Confirmed swapchain output domain (true = native HDR passthrough, false = SDR / tone-mapped).
    bool outputHdr() const { return outputHdrAtomic_.load(std::memory_order_acquire); }
    // Incremented whenever swapchain creation settles or changes outputHdr_.
    uint64_t outputDomainEpoch() const { return outputDomainEpoch_.load(std::memory_order_acquire); }

    // Capture latency since the last call: the time from each frame's origin (see
    // VideoFrame::originNs) until it was decoded, and until it reached the screen. Frames measured
    // without clock sync are counted apart, as their time leaves out the network transit.
    struct LatencySpan {
        int64_t totalNs = 0;
        uint32_t frames = 0;
        uint32_t unsynced = 0;
    };
    struct CaptureLatency {
        LatencySpan decoded;
        LatencySpan presented;
    };
    CaptureLatency takeCaptureLatency();

    // Whether the screen tells us when each frame was shown (VK_GOOGLE_display_timing). Without it
    // there are no present reports. With it, every frame the decoder delivers gets exactly one:
    // when its present was queued and when it reached the screen, or that it never did. A frame
    // drawn into a front buffer, or presented before the display's period is known, has no time
    // on the screen (kNoScanout).
    bool reportsPresentTimes() const { return hasDisplayTimingExt_; }

    // How each frame ended up, as triples of the frame's host timestamp (what it was queued to the
    // decoder with), the time it was queued (GPU submit for in-place draws) and the time it reached the
    // screen, both on our clock, oldest first. A screen time of 0 means the frame never reached
    // the screen (the pacer dropped or replaced it, or the compositor did; the queue time is then
    // 0 too), and kNoScanout that the screen could not tell. Returns the number of triples written
    // to out, at most max; the rest wait for the next call. Frames the image reader drops before
    // we see them have no report. A leading all-zero triple signals a queue overflow
    // before the retained reports (hostPtsNs == 0 is never a frame report).
    static constexpr int64_t kNoScanout = -1;
    size_t takePresentReports(int64_t* out, size_t max);

    // For VideoFrame: the frame with this host timestamp will not be shown
    void reportDropped(int64_t hostPtsNs);

    // For the performance overlay: what the renderer outputs, which only changes with HDR, and
    // its pacing numbers as a headline (the buffer) and details (lock state, skipped frames),
    // separated by a newline. Either part may be empty.
    std::string rendererText();
    std::string pacingText();
    // One line for the log and the problem report: the output and swapchain chosen, and how often
    // a render waited over half a refresh for a swapchain image or its slot's fence. Empty before
    // the first swapchain.
    std::string diagnosticsText();

private:
    static constexpr int kFramesInFlight = 2;
    // With the draws between two pictures, so that a picture never waits for the slot of one
    static constexpr int kMaxFramesInFlight = 4;

    struct ImportedBuffer {
        VkImage image = VK_NULL_HANDLE;
        VkDeviceMemory memory = VK_NULL_HANDLE;
        VkImageView view = VK_NULL_HANDLE;
        VkDescriptorSet descriptorSet = VK_NULL_HANDLE;
        uint32_t width = 0;
        uint32_t height = 0;
        uint64_t lastUsed = 0;
    };

    // Everything a VkSamplerYcbcrConversion is built from. A change means new conversion,
    // sampler, descriptor layout and pipeline.
    struct ConversionKey {
        uint64_t externalFormat = 0;
        VkFormat format = VK_FORMAT_UNDEFINED;
        bool ycbcr = false;
        VkSamplerYcbcrModelConversion model = VK_SAMPLER_YCBCR_MODEL_CONVERSION_YCBCR_709;
        VkSamplerYcbcrRange range = VK_SAMPLER_YCBCR_RANGE_ITU_NARROW;
        VkComponentMapping components {};
        VkChromaLocation xChromaOffset = VK_CHROMA_LOCATION_COSITED_EVEN;
        VkChromaLocation yChromaOffset = VK_CHROMA_LOCATION_COSITED_EVEN;
        VkFilter filter = VK_FILTER_NEAREST;
        // What the driver suggested, for the problem report only: not used, and not compared
        VkSamplerYcbcrModelConversion suggestedModel = VK_SAMPLER_YCBCR_MODEL_CONVERSION_YCBCR_709;
        VkSamplerYcbcrRange suggestedRange = VK_SAMPLER_YCBCR_RANGE_ITU_NARROW;

        bool operator==(const ConversionKey& other) const;
    };

    // Create infos kept for the device's life
    struct InstanceSetup {
        VkApplicationInfo app {VK_STRUCTURE_TYPE_APPLICATION_INFO};
        std::vector<const char*> extensions;
        VkInstanceCreateInfo info {VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO};
    };
    struct DeviceSetup {
        float priority = 1.0f;
        VkDeviceQueueCreateInfo queue {VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO};
        std::vector<const char*> extensions;
        VkPhysicalDeviceSamplerYcbcrConversionFeatures ycbcr {VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SAMPLER_YCBCR_CONVERSION_FEATURES};
        FrontBufferCompression compression;
        VkDeviceCreateInfo info {VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO};
        // Chained to `queue` when the queues are created at a higher global priority
        VkDeviceQueueGlobalPriorityCreateInfoKHR globalPriority {VK_STRUCTURE_TYPE_DEVICE_QUEUE_GLOBAL_PRIORITY_CREATE_INFO_KHR};
    };

    static VkInstance createVkInstance(VkApi& vk, bool* hasColorspaceExt, InstanceSetup& setup,
                                       bool frontBuffer = false);
    VkResult tryCreateDevice(bool highPriority, VkDevice& device);

    struct HdrMetadata {
        VkHdrMetadataEXT vk {VK_STRUCTURE_TYPE_HDR_METADATA_EXT};
        float contentPeakNits = 1000.0f;
        // For the problem report only (hdrMetadataReport()), and not compared
        HdrMetadataState state = HdrMetadataState::kNone;
        bool ownMaxCll = false;
        bool ownMaxFall = false;
    };

    VulkanRenderer(const NdkApi* ndk, const RendererConfig& config);

    bool init(ANativeWindow* output);
    bool createInstance();
    bool pickDevice();
    bool createDevice();
    bool createFrameResources();
    bool createShaderModules();
    bool createImageReader();

    void renderThreadMain();
    static void onVsyncThunk(int64_t frameTimeNanos, void* data);
    static void onRefreshRateThunk(int64_t vsyncPeriodNanos, void* data);
    static int onWakeThunk(int fd, int events, void* data);
    static int onAlignedTimerThunk(int fd, int events, void* data);
    void onVsync(int64_t frameTimeNanos);
    void onWake();
    // Front buffer aligned to the scan (debug.moonlight.front_buffer 2): sets the timer for the
    // draw that finishes as the next scan it can make starts
    void scheduleAlignedDraw();
    int64_t alignedLeadNs() const;
    void refreshRateChanged();
    uint64_t nextPresentId();

    static void onImageAvailableThunk(void* context, AImageReader* reader);
    void onImageAvailable();
    // Queues a decoded frame for the pacer, from the thread that decoded it
    // Returns true when onImageAvailable() should presentNewest() directly after draining the reader.
    bool enqueueFrame(FramePtr frame);
    void wake(uint32_t flags);
    bool drawsWithoutVsync() const;
    bool canParkVsync();

    // showVsyncNs is the vsync the frame is shown for (the current one if 0); ahead marks a
    // frame presented as it arrived rather than at its vsync
    // commitNs: when a frame presented ahead was committed to its vsync, which its slack is
    // measured from (the pacer applies the present guard there)
    // onArrival marks a frame shown as soon as it's decoded (presentNewest(), keepAlive()), not paced
    // fillNs marks the picture on screen drawn again for a refresh of its own (genFill()), that
    // one: it never waits for a swapchain image, and says nothing about the display's timing
    bool renderFrame(const FramePtr& frame, uint64_t presentId = 0, int64_t showVsyncNs = 0, bool ahead = false,
                     int64_t commitNs = 0, bool onArrival = false, int64_t fillNs = 0);
    void presentAhead();
    // Whether frames are presented ahead now: presentAhead_, except while Frame Warp's model is
    // locked. Under renderMutex_.
    bool presentsAhead() const;
    // Shows the newest waiting frame now, dropping any older ones: lowest latency mode with a
    // mailbox swapchain, or a front buffer. targetVsyncNs is the scan an aligned front buffer
    // drew it for, for the trace.
    void presentNewest(int64_t targetVsyncNs = 0);
    void collectPresentTimings();
    // Queues a present report; presentNs 0 for a frame that was not shown
    void reportPresent(int64_t hostPtsNs, int64_t queuedNs, int64_t presentNs);
    bool ensureSwapchain();
    bool createSwapchain(bool& triedShared);
    // A render pass over the whole image, left in the layout to present from, or for a front buffer
    // staying in inPlace throughout
    VkRenderPass createRenderPass(VkFormat format, VkImageLayout inPlace);
    // The linear front buffer (vulkan_renderer_linear.cpp), at the end of creating a shared
    // swapchain. Returns why there is none, or nullptr with linear_ ready to draw into.
    const char* setUpLinearLayer(bool confirmedUncompressed);
    const char* createLinearBuffer();
    bool linearBufferIsLinear();
    bool showLinearLayer();
    // Draws the picture on screen into the window's own image below the layer and waits for it, for
    // what reads the window itself and for when the layer goes. True without a layer. Under renderMutex_.
    bool drawPictureBelow();
    void detachLinearLayer();
    void destroyLinearLayer();
    // Takes the buffer from the display for a draw, or gives it back (toDisplay)
    void linearBarrier(VkCommandBuffer cmd, VkImageLayout from, bool toDisplay);
    void clearRect(VkCommandBuffer cmd, const VkClearColorValue& color, VkRect2D area);
    void beginWholePass(VkCommandBuffer cmd, VkRenderPass renderPass, VkFramebuffer framebuffer);
    void noteLinearSetupLost();
    bool submitAndWait(const std::function<void(VkCommandBuffer)>& record);
    // Draws nothing while the output window has no size (during a rotation or a window change)
    bool outputWindowEmpty_ = false;
    void destroySwapchain();
    // Everything that depends on the output surface, in the order it has to go
    void releaseOutput();
    bool ensureConversion(const ConversionKey& key);
    void destroyConversion();
    bool ensurePipeline();
    bool createPipeline(VkPipelineLayout layout, VkShaderModule fragShader, VkPipeline* pipeline,
                        const VkSpecializationInfo* constants = nullptr);
    void destroyPipelines();
    // Every use of the queue is under queueMutex_. Once stopping, bounded: it gives up on a GPU
    // that doesn't finish within a fraction of a second, and skips a lost device.
    void waitIdle();
    // Waits for the GPU work still in flight, up to budgetNs in all. False if it didn't finish.
    bool drainFences(uint64_t budgetNs);
    // Waits for a fence in short slices, so a stop() isn't kept waiting the full timeout
    VkResult waitFence(VkFence fence, uint64_t timeoutNs);
    // Counts a failed render. A lost device ends the renderer at once, anything else after
    // `limit` failures in a row.
    void noteFailure(const char* what, VkResult result, int limit);
    void setFatal(const std::string& reason);
    // After a failed submit: the slot's fence and semaphore are left in a state nothing will
    // signal or wait on, so they're replaced
    void recreateSlotSync(int slot);
    // Replaces only decodeDone_[slot] when an imported temporary sync-FD payload was never
    // consumed by a vkQueueSubmit (e.g. acquireImage timed out or swapchain rebuild returned false).
    void resetDecodeSemaphore(int slot);
    VkExternalSemaphoreFeatureFlags syncFdFeatures(VkPhysicalDevice device) const;
    // The wait for the frame's decoder before its draw: on the GPU through decodeDone_[slot]
    // (true in gpuWait), or here. False when the decoder never finished the frame.
    bool waitForDecoder(VideoFrame& frame, int slot, bool* gpuWait);
    ImportedBuffer* importBuffer(AHardwareBuffer* buffer);
    void destroyImport(AHardwareBuffer* buffer, ImportedBuffer& imported);
    void evictImports();
    // Sets the window dataspace HDR goes through (0: nothing to set, reported as accepted). The
    // answer says whether the window took it, and the codes when it did not (window_dataspace.h).
    nwds::DataspaceOutcome applyWindowDataspace(int32_t dataspace);
    void checkHdrDataspaces(const AImage* image);
    void applyHdrMetadata();
    // Before a present: hands the frame's HDR10+ metadata to the output window if it differs from
    // what the window holds, or clears it when HDR10 does not pass through or a 3D LUT is active.
    // Under renderMutex_.
    void passHdr10Plus(const VideoFrame& frame, bool useLut);

    const NdkApi* ndk_;
    const RendererConfig config_;
    VkApi vk_;

    // Output
    ANativeWindow* outputWindow_ = nullptr;
    VkInstance instance_ = VK_NULL_HANDLE;
    VkSurfaceKHR surface_ = VK_NULL_HANDLE;
    VkPhysicalDevice physicalDevice_ = VK_NULL_HANDLE;
    VkDevice device_ = VK_NULL_HANDLE;
    VkQueue queue_ = VK_NULL_HANDLE;
    std::mutex queueMutex_;
    InstanceSetup instanceSetup_;
    DeviceSetup deviceSetup_;
    uint32_t queueFamily_ = 0;
    bool hasColorspaceExt_ = false;
    bool hasHdrMetadataExt_ = false;
    bool hasDisplayTimingExt_ = false;
    // VkPhysicalDeviceProperties::vendorID of the device in use, for ycbcrComponents
    uint32_t vendorId_ = 0;
    // Front-buffer rendering, opted into in Settings or with debug.moonlight.front_buffer 1: a
    // single swapchain image the display reads from as we draw into it
    // (VK_KHR_shared_presentable_image), shown on arrival without waiting for the compositor to
    // take a new buffer. Frames tear where the display is reading as they're drawn. Requested is
    // read once at creation; frontBuffer_ is whether the swapchain got it.
    //
    // With 2, aligned to the scan: each frame is drawn to finish as the display starts a new
    // scan, so the draw stays ahead of it and any tear is in the first rows. Frames wait for the
    // next scan they can make, and the newest is drawn then (scheduleAlignedDraw()).
    bool frontBufferRequested_ = false;
    bool frontBufferAligned_ = false;
    bool hasSharedPresentExt_ = false;
    // VK_KHR_external_semaphore_fd with sync fd import, used unless debug.nightjar.vk_sync_fd is 0:
    // presenting on arrival, the GPU waits for the decoder instead of the image reader thread
    bool hasSyncFdImport_ = false;
    bool hasSyncFdExport_ = false;  // For the linear front buffer's draws
    std::atomic<bool> gpuDecodeWait_ {false};
    std::atomic<bool> frontBuffer_ {false};
    std::atomic<bool> frontBufferUnavailable_ {false};
    std::atomic<bool> frontBufferCompressionUnconfirmed_ {false};
    // The continuous-refresh image stays acquired until the swapchain is retired.
    VkImage sharedImage_ = VK_NULL_HANDLE;
    bool sharedImagePresented_ = false;
    // Drawn into instead of sharedImage_ when it is ready
    struct LinearLayer {
        ASurfaceControl* control = nullptr;
        AHardwareBuffer* buffer = nullptr;
        VkImage image = VK_NULL_HANDLE;
        VkDeviceMemory memory = VK_NULL_HANDLE;
        VkImageView view = VK_NULL_HANDLE;
        VkRenderPass renderPass = VK_NULL_HANDLE;
        VkFramebuffer framebuffer = VK_NULL_HANDLE;
        VkSemaphore drawn = VK_NULL_HANDLE;
        bool ready = false;
        bool shown = false;
        bool busy = false;  // Its setup failed with work unfinished: freed with the swapchain
    } linear_;
    bool linearLayerFailed_ = false;        // Not tried again in this stream
    std::string driverId_;                  // Tells this driver from another one or another version
    bool drawBelow_ = false;                // renderFrame() draws into the window's own image
    int64_t belowDrawnNs_ = 0;
    VkImageLayout renderPassFinalLayout_ = VK_IMAGE_LAYOUT_UNDEFINED;
    // VK_KHR_global_priority or VK_EXT_global_priority if the device has either, and whether
    // our queues got high priority with it (createDevice())
    const char* globalPriorityExt_ = nullptr;
    bool highPriorityQueue_ = false;
    uint64_t nextPresentId_ = 1;

    // Render thread: which vsync each present should reach the screen at
    PresentScheduler presentScheduler_;
    int64_t currentVsyncNs_ = 0;
    int64_t currentPeriodNs_ = 0;
    uint64_t displayGen_ = 0;  // Incremented under renderMutex_ on confirmed refresh-rate changes
    struct PendingPresent {
        int64_t vsyncNs;     // Hardware-aligned vsync used for desiredPresentTime and PresentScheduler
        int delayVsyncs;
        bool ahead;
        int64_t slackNs;     // How long before its Choreographer vsync a frame presented ahead was committed
        int64_t rawVsyncNs = 0;  // Choreographer frameTimeNanos / showVsyncNs, for tracking hardware phase
        int64_t periodNs = 0;    // Display period active when this present was queued
        uint64_t displayGen = 0; // Refresh-rate generation active when this present was queued
        bool replaced = false;  // Another frame was presented for the same vsync
        int64_t originNs = 0;   // For the capture to present statistic, if it's counted at this present
        bool originSynced = false;
        bool onArrival = false;  // Shown on arrival (mailbox), tagged only for its report
        int64_t hostPtsNs = 0;   // To tell Java when the frame reached the screen, if it's counted at this present
        int64_t queuedNs = 0;    // When vkQueuePresentKHR was called for it
    };

    // Host frame timing with display timing: present frames as they arrive, asking for the
    // vsync they're due at. Rendering then happens while the frame would otherwise wait for its
    // vsync, so it's done well before the compositor needs it, and a shorter present delay holds.
    // Under renderMutex_; read atomically from enqueueFrame() so swapchain fallback can update it.
    std::atomic<bool> presentAhead_{false};
    FixedOrderedRing<uint64_t, PendingPresent, 512> pendingPresents_;  // Ordered: reports come in present order
    std::vector<VkPastPresentationTimingGOOGLE> pastTimings_;  // collectPresentTimings()' reused buffer

    // The last frame presented ahead, so a frame replacing it at the same vsync is known
    uint64_t lastAheadPresentId_ = 0;
    int64_t lastAheadVsyncNs_ = 0;

    VkSwapchainKHR swapchain_ = VK_NULL_HANDLE;
    VkSurfaceFormatKHR surfaceFormat_ {};
    VkPresentModeKHR presentMode_ = VK_PRESENT_MODE_FIFO_KHR;
    VkExtent2D extent_ {};
    // The display rotation we render in ourselves, so the compositor needn't rotate
    VkSurfaceTransformFlagBitsKHR preTransform_ = VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR;
    int outputBits_ = 8;
    // HDR passes through to the compositor: in the swapchain's colour space, or with the window
    // dataspace set to outputDataspace_ (output_format.h)
    bool outputHdr_ = false;
    int32_t outputDataspace_ = 0;
    std::atomic<bool> outputHdrAtomic_ {false};
    std::atomic<uint64_t> outputDomainEpoch_ {0};
    std::atomic<bool> hdrToneMapped_ {false};
    std::atomic<bool> hdrDataspaceMismatch_ {false};
    // Render thread writes. diagnosticsText reads the snapshot under mutex_.
    nwds::HdrDataspaces hdrDataspaces_;
    bool swapchainDirty_ = true;
    std::vector<VkImageView> swapchainViews_;
    std::vector<VkFramebuffer> framebuffers_;
    std::vector<VkSemaphore> renderDone_;
    VkRenderPass renderPass_ = VK_NULL_HANDLE;
    VkFormat renderPassFormat_ = VK_FORMAT_UNDEFINED;

    // Video sampling
    bool haveConversion_ = false;
    ConversionKey conversionKey_;
    VkSamplerYcbcrConversion conversion_ = VK_NULL_HANDLE;
    VkSampler sampler_ = VK_NULL_HANDLE;
    VkDescriptorSetLayout setLayout_ = VK_NULL_HANDLE;
    VkDescriptorPool descriptorPool_ = VK_NULL_HANDLE;
    VkPipelineLayout pipelineLayout_ = VK_NULL_HANDLE;
    VkPipeline pipeline_ = VK_NULL_HANDLE;
    VkShaderModule vertShader_ = VK_NULL_HANDLE;
    VkShaderModule fragShader_ = VK_NULL_HANDLE;
    std::unordered_map<AHardwareBuffer*, ImportedBuffer> imports_;

    // Per frame in flight
    VkCommandPool commandPool_ = VK_NULL_HANDLE;
    VkCommandBuffer commandBuffers_[kMaxFramesInFlight] {};
    VkFence fences_[kMaxFramesInFlight] {};
    VkSemaphore imageAcquired_[kMaxFramesInFlight] {};
    // The decoder's sync fence, imported for the GPU to wait on (waitForDecoder())
    VkSemaphore decodeDone_[kMaxFramesInFlight] {};
    FramePtr slotFrames_[kMaxFramesInFlight];
    uint64_t frameCounter_ = 0;

    // While tracing, timestamps of each frame's rendering on the GPU: its start, after taking
    // the decoder's buffer, after drawing, and its end (after handing the buffer back). Also the
    // present each frame in flight belongs to (0 if none).
    static constexpr uint32_t kTimestampsPerFrame = 4;
    VkQueryPool timestampPool_ = VK_NULL_HANDLE;
    bool gpuTiming_ = false;
    uint32_t timestampValidBits_ = 0;
    double timestampPeriodNs_ = 0;
    uint64_t slotPresentIds_[kMaxFramesInFlight] {};
    FramePtr current_;

    // Keep-alive presents (keepAlive()): how often the frame on screen is presented again while
    // the host sends nothing (0 for never), and when a new frame and any frame were last
    // presented. Render thread, under renderMutex_.
    int64_t keepAliveNs_ = 0;
    int64_t lastNewFrameNs_ = 0;
    int64_t lastPresentNs_ = 0;
    int64_t lastSuboptimalCheckNs_ = 0;
    static constexpr int64_t kSuboptimalCheckIntervalNs = 250'000'000;
    static constexpr int64_t kKeepAliveAfterNs = 50'000'000;
    // Presents still unreported this long after the last one are left to the next report
    static constexpr int64_t kParkAfterPresentNs = 100'000'000;
    void keepAlive();

    // The magnifier: what to draw, the version the picture on screen was drawn with (under
    // renderMutex_), and the largest viewport side the device takes.
    LensState lens_;
    uint32_t lensDrawn_ = 0;
    float maxViewport_ = 4096.0f;
    // The picture on screen shows the lens as it was
    bool lensPending() const;
    // Between pictures, at a vsync: presents the one on screen again if its lens changed and no
    // new picture has come for kLensStillNs; true if it did
    bool lensRefresh();

    // Frame Warp (docs/frame-warp.md): each picture is drawn by video_warp.frag, shifted by the
    // turn the host has not drawn yet, with the host's HUD mask left in place. Null without it,
    // and then none of this runs. The mask is an R8 image per frame in flight, written from a
    // host-visible buffer when the slot's is behind the newest. Render thread, under renderMutex_.
    const FrameWarpApi* warpApi_ = nullptr;
    struct WarpMask {
        VkImage image = VK_NULL_HANDLE;
        VkDeviceMemory memory = VK_NULL_HANDLE;
        VkImageView view = VK_NULL_HANDLE;
        VkBuffer staging = VK_NULL_HANDLE;
        VkDeviceMemory stagingMemory = VK_NULL_HANDLE;
        void* mapped = nullptr;
        VkDescriptorSet set = VK_NULL_HANDLE;
        uint32_t width = 0;
        uint32_t height = 0;
        // The mask the image holds: a generation, kWarpMaskEmpty, or kWarpMaskUnwritten
        int32_t generation = -2;
        // A write recorded into the slot's commands, the image's once they are submitted
        int32_t writing = -2;
    };
    static constexpr int32_t kWarpMaskEmpty = FrameWarpCells::kEmpty;
    static constexpr int32_t kWarpMaskUnwritten = -2;
    WarpMask warpMasks_[kMaxFramesInFlight];
    VkSampler warpSampler_ = VK_NULL_HANDLE;
    VkDescriptorSetLayout warpSetLayout_ = VK_NULL_HANDLE;
    VkDescriptorPool warpPool_ = VK_NULL_HANDLE;
    VkShaderModule warpFragShader_ = VK_NULL_HANDLE;
    // The newest mask from the host (frame_warp_mask.h)
    FrameWarpCells warpCells_;
    // What the picture on screen was drawn with (frame_warp_mask.h)
    FrameWarpDrawn warpDrawn_;
    // The model was locked at the last present, so frames are not presented ahead (presentsAhead())
    bool warpHoldsAhead_ = false;
    // The buffer size and crop the picture's place was last logged for
    uint32_t warpLoggedWidth_ = 0;
    uint32_t warpLoggedHeight_ = 0;
    AImageCropRect warpLoggedCrop_ {};
    // When the last present asked to reach the screen, if at a vsync still to come (0 for as soon
    // as it can): no redraw goes ahead of it
    int64_t warpDueNs_ = 0;
    // A mask image of the host's size could not be made: the HUD is shifted with the rest
    bool warpMaskFailed_ = false;
    bool createWarpResources();
    void destroyWarpResources();
    bool createWarpMask(WarpMask& mask, uint32_t width, uint32_t height);
    void destroyWarpMask(WarpMask& mask);
    int32_t findMemoryType(uint32_t typeBits, VkMemoryPropertyFlags flags) const;
    // Records the slot's mask write, if it is behind; returns the generation it will hold
    int32_t recordWarpMask(int slot, VkCommandBuffer cmd);
    // Between pictures, at the vsync at vsyncNs: presents the one on screen again if its shift
    // moved; true if it did
    bool warpRefresh(int64_t vsyncNs);

    // Frame generation (vulkan_renderer_frame_gen.cpp), null without it, and then none of this
    // runs. Under renderMutex_, but for the pipelines, which its own thread makes too.
    std::unique_ptr<framegen::VulkanFrameGen> frameGen_;
    framegen::FillSchedule genSchedule_ {nullptr};
    bool genBegun_ = false;
    bool genFed_ = false;  // It has the last picture
    int framesInFlight_ = kFramesInFlight;
    int64_t genPictureId_ = 0;
    std::atomic<uint32_t> predictedFrames_ {0};
    std::atomic<int> genFits_ {-1};
    std::atomic<bool> genPaused_ {false};
    std::atomic<bool> genCannot_ {false};  // This output shows nothing between two pictures
    struct GenPipeline {
        VkShaderModule shader = VK_NULL_HANDLE;
        VkPipelineLayout layout = VK_NULL_HANDLE;
        VkPipeline pipeline = VK_NULL_HANDLE;
        uint32_t set = 0;  // frame generation's own
    };
    std::mutex genMutex_;  // Taken last
    framegen::DrawSource genSource_;
    GenPipeline genPipelines_[2];  // Without and with the 3D LUT
    void createFrameGen();
    void genPrepareOutput();
    bool genPrepared_ = false;
    bool prepareGenPipeline(const framegen::DrawSource& source);
    const GenPipeline* genPipeline(bool lut);
    void destroyGenPipelines();
    void forgetGenPipelines(bool all);
    int64_t genShownNs(int64_t showVsyncNs) const { return showVsyncNs != 0 ? showVsyncNs : currentVsyncNs_; }
    void genPicture(const FramePtr& frame, const ImportedBuffer& imported, const renderer_detail::PushConstants& pc,
                    int64_t shownNs, bool sentAgain);
    bool genSentAgain(const VideoFrame& frame);
    bool genFill(int64_t vsyncNs);
    void genFillBefore(int64_t vsyncNs, int64_t guardNs);
    bool genPending() const;
    bool genDrawable() const;
    bool genRuns() const { return frameGen_ && genFits_ == 1 && !genPaused_ && frameGen_->on(); }

    // Client-side 3D color LUT (nightjar#356). Lazily created on the render thread under
    // renderMutex_ only when a LUT is uploaded; zero resources allocated when unused.
    struct PendingColorLut {
        bool hasUpdate = false;
        bool clear = false;
        bool fail = false;
        bool enabledOnly = false;
        int64_t revision = 0;
        uint32_t size = 0;
        float domainMin[3] = {0.0f, 0.0f, 0.0f};
        float domainMax[3] = {1.0f, 1.0f, 1.0f};
        std::vector<uint8_t> rgba16f;
        bool forHdr = false;
        bool enabled = false;
    };
    struct AbandonedLutUpload {
        VkFence fence = VK_NULL_HANDLE;
        VkCommandBuffer cmd = VK_NULL_HANDLE;
        VkBuffer staging = VK_NULL_HANDLE;
        VkDeviceMemory stagingMemory = VK_NULL_HANDLE;
        VkImage image = VK_NULL_HANDLE;
        VkImageView view = VK_NULL_HANDLE;
        VkDeviceMemory memory = VK_NULL_HANDLE;
    };
    PendingColorLut pendingLut_;  // Under mutex_
    // Under renderMutex_. Also the linear front buffer's setup work, a fence and command buffer only
    std::vector<AbandonedLutUpload> abandonedLutUploads_;
    VkSampler lutSampler_ = VK_NULL_HANDLE;
    VkDescriptorSetLayout lutSetLayout_ = VK_NULL_HANDLE;
    VkDescriptorPool lutPool_ = VK_NULL_HANDLE;
    VkDescriptorSet lutSet_ = VK_NULL_HANDLE;
    VkBuffer lutUbo_ = VK_NULL_HANDLE;
    VkDeviceMemory lutUboMemory_ = VK_NULL_HANDLE;
    void* lutUboMapped_ = nullptr;
    VkImage lutImage_ = VK_NULL_HANDLE;
    VkDeviceMemory lutMemory_ = VK_NULL_HANDLE;
    VkImageView lutView_ = VK_NULL_HANDLE;
    VkShaderModule lutFragShader_ = VK_NULL_HANDLE;
    VkPipelineLayout lutPipelineLayout_ = VK_NULL_HANDLE;
    VkPipeline lutPipeline_ = VK_NULL_HANDLE;
    bool lutUploaded_ = false;
    bool lutForHdr_ = false;
    bool lutEnabled_ = false;
    int64_t lutRevision_ = 0;
    // Packed (revision << 2) | (state & 3) so revision and status are observed atomically.
    std::atomic<uint64_t> lutStatusPacked_ {0};
    std::atomic<bool> colorLutActiveAtomic_ {false};
    void publishLutStatus(int64_t revision, int state);
    void drainAbandonedLutUploads(bool forceDestroy);
    bool lutActive() const;
    bool ensureLutBaseResources();
    bool ensureLutPipeline();
    bool uploadLutImage(uint32_t size, const float domainMin[3], const float domainMax[3],
                        const uint8_t* rgba16f, size_t byteLen);
    bool applyPendingLut();
    void destroyLutImage();
    void destroyLutResources();

    // Decoder side
    AImageReader* reader_ = nullptr;
    ANativeWindow* decoderWindow_ = nullptr;
    AImageReader_ImageListener imageListener_ {};

    // Render thread
    std::thread renderThread_;
    int wakeFd_ = -1;
    std::atomic<uint32_t> wakeFlags_ {0};
    std::atomic<bool> quit_ {false};
    // No vsync callback is posted while the render thread has nothing to do (canParkVsync())
    std::atomic<bool> vsyncParked_ {false};
    bool stopped_ = false;
    // Failed renders in a row, and whether the renderer gave up (see fatal())
    std::atomic<int> failures_ {0};
    std::atomic<bool> fatal_ {false};
    std::atomic<bool> deviceLost_ {false};
    // The GPU didn't finish its work when stopping, so the swapchain is left as it is
    bool wedged_ = false;
    std::mutex fatalMutex_;
    std::string fatalReason_;
    std::mutex stopMutex_;
    AChoreographer* choreographer_ = nullptr;
    bool refreshRateCallbackRegistered_ = false;
    std::atomic<bool> presentOnArrival_ {false};  // Mailbox swapchain in lowest latency mode, or a front buffer

    // The Instant jitter buffer, with host frame timing pacing: no buffer, each frame presented
    // ahead for the next vsync it can make (FramePacer::frameVsyncNs()). For the overlay's text.
    std::atomic<bool> instant_ {false};
    // Held for any Vulkan work: the render thread's, and frames the image reader presents ahead
    // itself. Taken before mutex_, never while holding it.
    std::mutex renderMutex_;
    bool renderStopped_ = false;  // Under renderMutex_: the swapchain and window are gone
    int64_t lastVsyncNs_ = 0;

    // Render thread, aligned front buffer: the timer for the next draw, the scan it's for, and
    // how long recent draws took from starting to being submitted to the GPU
    int alignedTimerFd_ = -1;
    bool alignedTimerSet_ = false;
    int64_t alignedVsyncNs_ = 0;
    // With host frame timing pacing, the pacer still chooses each frame's scan, as when frames
    // are presented ahead; the frame is then drawn at that scan less the lead, in place of
    // presenting it with a time. Under renderMutex_, in scan order.
    std::atomic<bool> frontBufferPaced_ {false};
    struct AlignedDraw {
        FramePtr frame;
        uint64_t presentId;
        int64_t vsyncNs;
        int64_t commitNs;
    };
    std::deque<AlignedDraw> alignedDraws_;
    // Paced: queues a frame the pacer committed to a scan, draws the ones whose time has come,
    // and sets the timer for the next
    void queueAlignedDraw(AlignedDraw draw);
    void drawDueAligned();
    void setAlignedTimer();
    std::deque<int64_t> drawSubmitNs_;
    mutable std::vector<int64_t> leadScratch_;  // alignedLeadNs()' reused copy of drawSubmitNs_
    // How long before the scan to start drawing, if fixed with
    // adb shell setprop debug.moonlight.front_buffer_lead_us <us>; otherwise learned
    int64_t fixedAlignedLeadNs_ = -1;
    // Choreographer's frame times are when apps are woken, the display's vsync plus this (with
    // SurfaceFlinger's app phase on an iPlay 70 mini Ultra 0.15 ms at 144 Hz but 1.0 ms at 120 Hz,
    // where a front buffer tore at the edge the scan starts until it was allowed for). Leads
    // count from the scan, so each has this added.
    std::atomic<int64_t> vsyncOffsetNs_ {0};
    // The vsync period, copied for alignedLeadNs() to take the offset's phase within
    std::atomic<int64_t> offsetPeriodNs_ {0};
    // Learned, the lead is the 90th percentile of recent draws' time to submit plus this, for
    // the GPU to start on it and a little to spare. The GPU writes the screen in scan order
    // several times faster than the display reads it, so a draw starting a little early only
    // writes rows the last scan has passed, and one starting a little late still overtakes the
    // scan within the first rows. On an iPlay 70 mini Ultra at 144 Hz (draws taking 1.43 ms on
    // the GPU and 0.3 ms to submit), leads of 0.8 ms and, at 144 fps, 1.25 ms tore a sliver at
    // the edge where the scan starts, on every frame (the GPU started within 0.1 ms of the same
    // time each draw), and a lead of 1.8 ms didn't tear.
    static constexpr int64_t kAlignedGpuStartNs = 1'500'000;
    static constexpr int64_t kAlignedDefaultLeadNs = 1'500'000;
    static constexpr size_t kAlignedLeadSamples = 64;
    // A draw this close to its time when the timer runs is drawn then rather than waited for
    static constexpr int64_t kAlignedTimerSlackNs = 200'000;

    // Shared between the image reader callback and the render thread
    std::mutex mutex_;
    std::atomic<bool> closing_ {false};
    FramePacer pacer_;
    PacerTrace trace_;
    std::deque<FramePtr> pending_;
    uint64_t queueOverflowDrops_ = 0;
    DrawCounts drawCounts_;

    // Running totals of skipped frames as the overlay last sampled them, for a count over the
    // last kRecentSkipsNs
    struct SkipSample {
        int64_t timeNs;
        uint64_t total;
    };
    std::deque<SkipSample> skipSamples_;
    bool hdrEnabled_ = false;
    bool hdrChanged_ = false;
    HdrMetadata hdrMetadata_;
    std::atomic<float> contentPeakNits_ {1000.0f};
    std::string outputDescription_;
    // The output, format, colour space, image count, present mode and delay cap of the swapchain
    std::string swapchainDescription_;
    // How the decoder's buffers become RGB (conversionReport()), empty before the first one
    std::string conversionDescription_;
    // Renders that waited over half a refresh for a swapchain image, or for their slot's fence
    // (which waits on the compositor giving the image back): written by the render thread only
    std::atomic<uint32_t> slowAcquires_ {0};
    std::atomic<uint32_t> slowFenceWaits_ {0};

    // Render thread copy of the HDR state
    bool hdrActive_ = false;

    // HDR10+ on the output window, under renderMutex_: what it holds, and whether it has to be set
    // again (a new swapchain). Cost of the calls, for the log when stopping.
    Hdr10PlusWindow hdr10PlusWindow_;
    std::shared_ptr<const std::vector<uint8_t>> hdr10PlusShown_;
    bool hdr10PlusDirty_ = true;
    uint32_t hdr10PlusCalls_ = 0;
    int64_t hdr10PlusCallNs_ = 0;
    int64_t hdr10PlusMaxCallNs_ = 0;
    std::atomic<int> hdr10PlusState_ {kHdr10PlusNone};
    // Decoder side, under latencyMutex_: metadata by the timestamp it starts at, and the latest
    // a decoded frame took
    Hdr10PlusQueue hdr10PlusQueue_;

    std::atomic<uint32_t> presentedFrames_ {0};
    struct PresentReport {
        int64_t hostPtsNs;
        int64_t queuedNs;
        int64_t presentNs;
    };
    std::deque<PresentReport> presentReports_;  // Under latencyMutex_
    bool presentReportsLost_ = false;           // Under latencyMutex_

    // Capture latency statistics. Frames' origins wait here, by host timestamp, until they're
    // decoded.
    struct FrameOrigin {
        int64_t ns;
        bool synced;
    };
    void noteDecoded(VideoFrame& frame);
    void countLatency(LatencySpan& span, int64_t latencyNs, bool synced);
    std::mutex latencyMutex_;
    FixedOrderedRing<int64_t, FrameOrigin, 64> origins_;
    // The encoded sizes of the same frames, only with frame generation
    FixedOrderedRing<int64_t, uint32_t, 64> sizes_;
    CaptureLatency captureLatency_;

    // Whether trace_ is recording, read without mutex_. Writes are still made under it.
    std::atomic<bool> traceRecording_ {false};

    // The threads that render, present and pass frames on, which renders report to (perf_hint.h).
    // The image reader thread joins on its first frame, checked by thread id.
    PerfHint perfHint_;
    std::atomic<pid_t> imageReaderTid_ {0};
};

}  // namespace vkr
