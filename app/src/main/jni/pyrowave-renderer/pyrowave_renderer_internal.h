// SPDX-License-Identifier: GPL-3.0-only
// Adapted from joemossjr16/artemis-android-pyrowave 387d3a5c.
// Modified 2026-12-26 for RamazanKara/Rubylight to report the first picture without blocking submission.
// Internal declaration of pyrowave_renderer::Renderer shared across translation units.
#pragma once

#include "direct_screen.h"
#include "pyrowave_diagnostics.h"
#include "pyrowave_frame_gen.h"

// Optional extension in SDK patch 0008. Old prebuilts keep the public 1.0 path.
extern "C" pyrowave_result pyrowave_decoder_decode_renderer_slot(
    pyrowave_decoder, unsigned, const pyrowave_gpu_sync_operation *,
    const pyrowave_gpu_buffers *) __attribute__((weak));

namespace pyrowave_renderer {

class Renderer {
public:
    PyroWaveRecords records;
    SubmissionDiagnostics submissionDiagnostics;

    explicit Renderer(CustomDriverLibrary *custom = nullptr) : vk(custom) {}
    ~Renderer() { destroy(); }

    bool create(ANativeWindow *nativeWindow, int streamWidth, int streamHeight, int frameRate,
                float displayRefreshRate, float topRefreshRate, int pacingMode,
                bool fullChroma, bool tenBitOutput, bool fullRangeOutput, bool stretchOutput,
                int upscale, float sharpness, bool preacquireSetting, int screen, bool atOnce,
                const FrameGenApi *frameGenTable);
    int submit(const uint8_t *data, size_t length, int64_t ptsUs, int64_t hostPresentationTimeUs,
               int64_t vsyncNs, int64_t intervalNs);
    void pushChunks(const uint8_t *data, size_t length, bool first);

    void drain();
    bool enableFrameWarp(const FrameWarpApi *api);
    void setLens(const LensDraw &lens);
    void takeFrameGeneration(int64_t numbers[9]);
    // FRAME_GEN_METHOD_*, before the stream's first picture or during it
    void askFrameGeneration(int32_t method) {
        if (generation) generation->engine.ask(method);
    }
    void pauseFrameGeneration(bool paused) {
        if (generation) generation->paused = paused;
    }
    void noteFrameNumber(uint32_t frame) {
        warpNextFrame = int64_t(frame);
        warpNumbered = true;
    }
    const char *getPresentModeName() const {
        return directScreen.shown() ? "DIRECT" : presentModeName(presentMode.load(std::memory_order_relaxed));
    }
    // Before Java reads the window itself: draws the picture below the layer that covers it.
    // False when that did not work in time.
    bool pictureInWindow();
    // Real VRR: frames are shown at the PC's frame times. Set by create(), then constant.
    bool showsHostTimes() const { return framePacingMode == HOST_TIMES_MODE; }

    void pollRenderedFrames();
    void setHdrMode(bool enabled, const uint8_t *metadata);
    void setInView(bool visible) { inViewSinceNs.store(visible ? nowNs() : INT64_MAX, std::memory_order_relaxed); }
    void setTransfer(bool hlgTransfer);
    static constexpr int kLutStatusNone = 0;
    static constexpr int kLutStatusUploaded = 1;
    static constexpr int kLutStatusActive = 2;
    static constexpr int kLutStatusFailed = 3;
    void setColorLut(uint32_t size, const float domainMin[3], const float domainMax[3],
                     const uint8_t *rgba16f, size_t byteLen, bool forHdr, bool enabled,
                     int64_t revision);
    void setColorLutEnabled(bool enabled);
    void clearColorLut(int64_t revision);
    uint64_t colorLutStatusPacked() const { return lutStatusPacked.load(std::memory_order_acquire); }
    int64_t colorLutStatusRevision() const {
        return static_cast<int64_t>(lutStatusPacked.load(std::memory_order_acquire) >> 2);
    }
    int colorLutStatusState() const {
        return static_cast<int>(lutStatusPacked.load(std::memory_order_acquire) & 3ULL);
    }
    bool colorLutActive() const { return colorLutActiveAtomic.load(std::memory_order_relaxed); }
    void takeEvents(std::vector<jlong> &completed, std::vector<jlong> &released,
                    std::vector<jlong> &rendered);

    std::string driverDescription;
    std::atomic<PyroWaveUpscalingReason> upscalingReason{UPSCALING_DISABLED};

    // The managed decoder owns its command buffers. An outer timestamp pair
    // would include CPU submission gaps, so report this metric unavailable.
    static constexpr uint32_t lastGpuDecodeUs = 0;
    // Averages over the last stats interval, shown in the overlay: the decode thread's wait
    // for a free plane set, the present thread's wait for a swapchain image, and the share of
    // decoded frames a newer one replaced before they reached the screen.
    std::atomic<float> lastWaitFreeSlotMs{0};
    std::atomic<float> lastWaitImageMs{-1};
    std::atomic<float> lastReplacedPercent{-1};
    // With the PC's frame times, how long a frame was held after it was ready, on average;
    // -1 in every other mode, before the first interval, and while no frame carried a time.
    std::atomic<float> lastHostHoldMs{-1};
    // Early record push over the last stats interval: the share of frames whose records were
    // in the decoder by their last packet (-1 before any frame came with chunks), and the
    // frames whose chunks were not the frame and went whole.
    std::atomic<float> lastEarlyPercent{-1};
    std::atomic<uint32_t> lastEarlyFallbacks{0};
    std::atomic<float> lastRecordLossPercent{0.0f};
    bool displayTimingSupported = false;
    bool sharesBuffers = false;  // hardware buffers, for frame generation
    bool frontBuffer = false;  // Negotiated before starting workers, fixed for the render pass.
    std::atomic<bool> pictureShown {false};
    // Filled by completion/presentation workers, drained by nativePollRenderedFrames.
    std::mutex eventsMutex;
    std::vector<jlong> completedFrames;  // (ptsUs, completionNs), published before release
    std::vector<jlong> renderedFrames;   // (ptsUs, presentNs) pairs; 0 when the surface lost timing
    std::vector<jlong> releasedFrames;   // (ptsUs, releaseNs, shown) triples
    // JNI polling is serialized by PyroWaveDecoderRenderer. Keep both sides of the swap
    // alive so the presenter and poller reuse their buffers after the first two batches.
    std::vector<jlong> completedBatch;
    std::vector<jlong> renderedBatch;
    std::vector<jlong> releasedBatch;
    std::vector<jlong> packedEvents;
    size_t packedEventsOffset = 0;

    // Present thread only, like pollRenderedFrames(): reused so polling doesn't allocate.
    std::vector<VkPastPresentationTimingGOOGLE> pastTimings;

    PyroWavePresentPoll presentPoll;

private:
    bool check(VkResult result, const char *what);
    bool createInstanceAndSurface();
    bool createDevice();
    bool checkDecoderLimits();
    bool warmUpDecoder();
    bool createDecoder();
    bool createPlane(Plane &plane, uint32_t planeWidth, uint32_t planeHeight);
    bool createImage(Plane &plane, uint32_t planeWidth, uint32_t planeHeight, VkFormat format,
                     VkImageUsageFlags usage);
    VkFormat planeFormat() const { return tenBit ? VK_FORMAT_R16_UNORM : VK_FORMAT_R8_UNORM; }
    bool createPlanes();
    bool createSwapchain(bool allowEmpty = false);
    bool createSwapchainResources();
    void destroySwapchainResources();
    PyroWaveExtent surfaceExtent(const VkSurfaceCapabilitiesKHR &caps) const;
    bool surfaceSizeChanged(uint64_t now);
    bool recreateSwapchain();
    VkShaderModule createShader(const uint32_t *code, size_t size);
    bool createPipeline();
    VkPipeline buildPipeline(const uint32_t *fragCode, size_t fragSize, VkPipelineLayout layout,
                             VkRenderPass pass, uint32_t colorAttachments = 1,
                             const VkSpecializationInfo *constants = nullptr);
    bool createUpscaler();
    bool createUpscalerResources();
    bool createFrameResources();

    struct SdkPush {
        pyrowave_decoder decoder;
        bool operator()(const uint8_t *packet, size_t size) const {
            return pyrowave_decoder_push_packet(decoder, packet, size) == PYROWAVE_SUCCESS;
        }
    };

    SdkPush sdkPush() const { return {decoder}; }

    void countEarly(int result);
    bool pushFrame(const uint8_t *data, size_t length);
    VkPipelineStageFlags decodeWriteStage() const;
    VkAccessFlags decodeWriteAccess() const;
    void planeBarrier(VkCommandBuffer cmd, const Slot &slot, VkPipelineStageFlags srcStage,
                      VkAccessFlags srcAccess, VkPipelineStageFlags dstStage,
                      VkAccessFlags dstAccess, VkImageLayout oldLayout);
    int reserveDecodeSlot();
    bool waitForDecode(int index);
    bool signalDecodeFence(Slot &slot);
    bool decodeFrame(int index, int64_t ptsUs, int64_t hostPresentationTimeUs = 0);
    bool startWorkers();
    void stopWorkers();
    void completionLoop();
    void presentLoop();
    bool presentSlot(int index);
    PyroAcquire takeDrawImage(uint32_t *imageIndex, uint64_t timeoutNs);
    bool directPossible() const;
    bool directAllowed() const;
    bool directWanted() const;
    bool holdsRefreshes() const;
    void swapchainShown();
    bool drawBelow(int index, bool fresh, bool *ok);
    // Display times are still to come
    bool timesPending() const { return !pendingPresents.empty() || directScreen.pending(); }
    bool submitDraw(Slot &slot, uint32_t imageIndex, VkPresentTimeGOOGLE &presentTime,
                    VkResult &presented, int64_t targetNs = 0, int64_t *submittedNs = nullptr,
                    int64_t *releasedNs = nullptr);
    bool recordDraw(int index, uint32_t imageIndex, const FrameWarpApi *warp, int32_t *warpMask,
                    float *genPhase = nullptr);

    bool warpRedraws() const;
    bool warpWantsVsync() const;
    int64_t nextWarpVsync(int64_t now) const;

    // Frame Warp, present thread with slotMutex held (`lock`), while a picture is held for redraws:
    // waits as presentLoop() does for a new picture, but only until the next vsync, `vsyncNs`. That
    // vsync when it came first, else 0 (a new picture, or the renderer stopping).
    template <class Woken>
    int64_t waitForPictureOrVsync(std::unique_lock<std::mutex> &lock, Woken woken, int64_t vsyncNs) {
        while (!woken()) {
            const int64_t remainingNs = vsyncNs - nowNs();
            if (remainingNs <= 0) return vsyncNs;
            // Display times of shown frames arrive a little after their present; keep asking
            // for them meanwhile, as presentLoop() does
            const bool polling = timesPending();
            const int64_t pollNs = polling ? presentPoll.waitNs(nowNs(), driverRefreshPeriodNs) : remainingNs;
            const int64_t waitNs = std::min<int64_t>(remainingNs, pollNs);
            if (waitNs > 0 && slotReady.wait_for(lock, std::chrono::nanoseconds(waitNs), woken)) break;
            if (polling && pollNs <= waitNs) {
                lock.unlock();
                pollRenderedFrames();
                lock.lock();
            }
        }
        return 0;
    }

    int32_t setWarpShift(int index, const FrameWarpApi *warp, int32_t mask, float *out, uint32_t *seq, bool *leads);
    void warpShown(int index, const float *out, int32_t code, uint32_t seq, int64_t dueNs, bool newPicture, bool leads);
    bool redrawSlot(int index, int64_t vsyncNs);
    bool presentAgain(int index, const FrameWarpApi *warp, int64_t fillNs = 0, int64_t desiredNs = 0,
                      bool *stale = nullptr);
    bool outdatedAgain(bool *stale);

    // Frame generation (pyrowave_frame_gen.cpp)
    void createFrameGeneration();
    void destroyFrameGeneration();
    bool prepareGeneration(const framegen::DrawSource &source);
    bool makeGenPipeline(int variant);
    bool makeGenPipelines(bool warp);
    void destroyGenPipelines();
    bool genRuns() const;
    int64_t genReachedNs() const;
    float genSentAgain(int64_t shownNs, bool *sentAgain);
    void genPicture(int index, int64_t shownNs, bool sentAgain);
    PyroWaveFill genNext(int64_t now);
    bool genFill(int index, const PyroWaveFill &fill, bool *stale = nullptr);
    bool genFillBefore(int64_t targetNs, int64_t submitNs);
    const FrameGeneration::Pipeline *genBegin(VkCommandBuffer cmd, int variant, float phase, bool make);
    bool lensPending() const;
    int64_t lensRedrawInNs() const;
    int32_t recordWarpMask(int index, VkCommandBuffer cmd);
    bool replaceWarpMask(WarpSlot &slot, uint32_t width, uint32_t height);
    int32_t warpMemoryType(uint32_t bits, VkMemoryPropertyFlags flags);
    bool createMappedBuffer(VkDeviceSize size, VkBufferUsageFlags usage, VkBuffer *buffer,
                            VkDeviceMemory *memory, void **mapped);
    bool createWarpMask(WarpMask &mask, uint32_t width, uint32_t height);
    void destroyWarpMask(WarpMask &mask);
    void writeWarpDescriptors(const WarpSlot &slot);
    bool createWarpResources();
    void destroyWarpResources();

    // Client-side 3D color LUT (nightjar#356), owned by the present thread.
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
    PendingColorLut pendingLut;  // Under slotMutex
    std::vector<AbandonedLutUpload> abandonedLutUploads;  // Present thread / teardown
    LutFunctions lutVk;
    VkSampler lutSampler = VK_NULL_HANDLE;
    VkDescriptorSetLayout lutSetLayout = VK_NULL_HANDLE;
    VkDescriptorPool lutPool = VK_NULL_HANDLE;
    VkDescriptorSet lutSet = VK_NULL_HANDLE;
    VkBuffer lutUbo = VK_NULL_HANDLE;
    VkDeviceMemory lutUboMemory = VK_NULL_HANDLE;
    void *lutUboMapped = nullptr;
    VkImage lutImage = VK_NULL_HANDLE;
    VkDeviceMemory lutMemory = VK_NULL_HANDLE;
    VkImageView lutView = VK_NULL_HANDLE;
    VkPipelineLayout lutLayout = VK_NULL_HANDLE;
    VkPipelineLayout lutUpscaleLayout = VK_NULL_HANDLE;
    VkPipelineLayout warpLutLayout = VK_NULL_HANDLE;
    VkPipelineLayout warpLutUpscaleLayout = VK_NULL_HANDLE;
    VkPipeline lutPipeline = VK_NULL_HANDLE;
    VkPipeline lutUpscalePipeline = VK_NULL_HANDLE;
    VkPipeline warpLutPipeline = VK_NULL_HANDLE;
    VkPipeline warpLutUpscalePipeline = VK_NULL_HANDLE;
    bool lutUploaded = false;
    bool lutForHdr = false;
    bool lutEnabled = false;
    int64_t lutRevision = 0;
    // Packed (revision << 2) | (state & 3) so revision and status are observed atomically.
    std::atomic<uint64_t> lutStatusPacked{0};
    std::atomic<bool> colorLutActiveAtomic{false};
    void publishLutStatus(int64_t revision, int state);
    void drainAbandonedLutUploads(bool forceDestroy);
    bool lutActive() const;
    bool loadLutFunctions();
    int32_t lutMemoryType(uint32_t bits, VkMemoryPropertyFlags flags) const;
    bool checkDrawFence(VkResult result);
    bool waitAllDrawFences();
    bool ensureLutBaseResources();
    bool ensureLutPipelines(bool withWarp, bool withUpscale);
    bool uploadLutImage(uint32_t size, const float domainMin[3], const float domainMax[3],
                        const uint8_t *rgba16f, size_t byteLen);
    bool applyPendingLut();
    void destroyLutImage();
    void destroyLutResources(bool deviceIdle);

    PyroAcquire acquireImage(uint32_t *imageIndex, uint64_t timeoutNs);
    bool settleAcquireFence();
    void configurePreacquire(bool setting);
    bool createPresentClock(float topRefreshRate);
    // Front-buffer draws run on arrival. Only Frame Warp and frame generation need the display phase
    // between them.
    bool needsDisplayClock() const {
        return !frontBuffer || warpApi.load(std::memory_order_acquire) != nullptr || generation != nullptr;
    }
    void refreshDisplayClock();
    void dropSlot(int index);
    void pushRelease(int64_t ptsUs, int64_t releaseNs, bool shown);
    bool applyPendingHdr();
    void destroy();

    static void *dataspaceSymbol(const char *name);
    bool applyWindowDataspace();
    void checkHlgWindow();
    void logHdrOutput();
    void applyHdrMetadata();
    void logDecodeStatsIfDue(uint64_t now);
    void logEarlyStats(uint32_t done, uint32_t fallback, uint32_t whole);
    void logPresentStatsIfDue(uint64_t now);

    VulkanLoader vk;
    // Pictures on a layer above the window (direct_screen.h): asked for by the setting, and shown
    // at once instead of each at its refresh with Ultra low latency. How many the swapchain has
    // shown since it was made, before the layer takes over.
    DirectScreen directScreen{vk};
    std::atomic<int64_t> inViewSinceNs{0};  // INT64_MAX while the stream's window is hidden
    bool directAsked = false;
    bool directAtOnce = false;
    int swapchainPictures = 0;
    // pictureInWindow(), under slotMutex: asked for, answered, and whether the last one was drawn.
    // The other two are the present thread's own, while it draws one.
    uint32_t belowAsked = 0;
    uint32_t belowAnswered = 0;
    bool belowDrawn = false;
    bool belowNow = false;
    bool belowPresented = false;
    std::condition_variable belowCv;
    ANativeWindow *window = nullptr;
    uint32_t width = 0;
    uint32_t height = 0;
    bool chroma444 = false;
    bool tenBit = false;
    bool hdr = false;
    // HDR is HLG, else PQ; owned by the present thread like hdr.
    bool hlg = false;
    bool fullRange = false;
    std::atomic<bool> failed{false};
    VkHdrMetadataEXT hdrMetadata = {VK_STRUCTURE_TYPE_HDR_METADATA_EXT};
    std::vector<const char *> instanceExtensions, deviceExtensions;

    // Kept alive for PyroWave, which reads the create infos after device creation.
    VkApplicationInfo appInfo = {};
    VkInstanceCreateInfo instanceInfo = {};
    float queuePriorities[2] = {1.0f, 1.0f};
    uint32_t queueCount = 1;
    VkDeviceQueueCreateInfo queueInfo = {};
    VkPhysicalDeviceVulkan13Features features13 = {};
    VkPhysicalDevicePresentModeFifoLatestReadyFeaturesEXT fifoLatestReadyFeatures = {};
    VkPhysicalDeviceVulkan12Features features12 = {};
    VkPhysicalDeviceVulkan11Features features11 = {};
    // Below Vulkan 1.3 or 1.2, the extension structs that stand in for the core ones.
    VkPhysicalDeviceSubgroupSizeControlFeaturesEXT sizeControlFeatures = {};
    VkPhysicalDevice16BitStorageFeatures storage16Features = {};
    VkPhysicalDevice8BitStorageFeaturesKHR storage8Features = {};
    VkPhysicalDeviceShaderFloat16Int8FeaturesKHR float16Int8Features = {};
    VkPhysicalDeviceFeatures2 features2 = {};
    VkDeviceCreateInfo deviceInfo = {};
    VkDeviceQueueCreateInfo pyroQueueInfo = {};
    VkDeviceCreateInfo pyroDeviceInfo = {};

    VkInstance instance = VK_NULL_HANDLE;
    VkSurfaceKHR surface = VK_NULL_HANDLE;
    VkPhysicalDevice physicalDevice = VK_NULL_HANDLE;
    uint32_t queueFamily = 0;
    VkDevice device = VK_NULL_HANDLE;
    VkQueue queue = VK_NULL_HANDLE;
    VkQueue decodeQueue = VK_NULL_HANDLE;

    pyrowave_device pyroDevice = nullptr;
    pyrowave_decoder decoder = nullptr;
    // Plane sets decoded into in turn, so decoding never waits for a frame on its way to the screen.
    // The arrays have room for the most; made and used are the first schedule.slots() (used()).
    static constexpr int MAX_SLOTS = PyroWaveSchedule::MAX_SLOTS;
    Slot slots[MAX_SLOTS];
    PyroWaveSchedule schedule;
    template<class S>
    struct Used {
        S *first, *last;
        S *begin() const { return first; }
        S *end() const { return last; }
    };
    template<class S>
    Used<S> used(S (&all)[MAX_SLOTS]) const { return {all, all + schedule.slots()}; }
    PyroWavePresentTiming presentTiming;
    int framePacingMode = 0;
    // Real VRR: frames at the PC's frame times (PyroWavePresentTiming::Mode::HostTimes), from
    // this renderer's own shared present clock. Null in every other mode. Made before the
    // workers start, used by the present thread alone, freed after it ended.
    static constexpr int BALANCED_MODE = int(PyroWavePresentTiming::Mode::Balanced);
    static constexpr int HOST_TIMES_MODE = int(PyroWavePresentTiming::Mode::HostTimes);
    RpPresentClock *presentClock = nullptr;
    std::mutex clockMutex;
    int64_t displayClockNs = 0;
    int64_t displayClockIntervalNs = 0;
    uint64_t lastRefreshCheckUs = 0;
    int64_t driverRefreshPeriodNs = 0;
    std::deque<int> pendingDecodes;
    std::condition_variable decodeReady;
    std::thread completer;

    // Guards the hand-over between the decode and present threads, and pending HDR changes.
    std::mutex slotMutex;
    std::condition_variable slotReady;
    // Signaled only when stopPresenter or failed becomes true so paced sleeps do not wake on each decode.
    std::condition_variable stopCv;
    uint32_t replacedSinceReport = 0;
    bool stopPresenter = false;
    bool hdrPending = false;
    bool pendingHdr = false;
    bool transferPending = false;
    bool pendingHlg = false;
    VkHdrMetadataEXT pendingHdrMetadata = {VK_STRUCTURE_TYPE_HDR_METADATA_EXT};
    std::thread presenter;
    std::mutex decodeQueueMutex;
    std::mutex renderQueueMutex;
    bool fragmentPath = false;
    bool reuseFragmentViews = false;
    PresentationDiagnostics presentationDiagnostics;
    PacingDiagnostics pacingDiagnostics;
    uint64_t lastSizeCheckUs = 0;

    VkFormat swapchainFormat = VK_FORMAT_UNDEFINED;
    VkColorSpaceKHR swapchainColorSpace = VK_COLOR_SPACE_SRGB_NONLINEAR_KHR;
    bool dataspaceOverride = false;
    // An HLG window dataspace was set and the next frame shown reads it back.
    bool hlgReadbackPending = false;
    // What the surface listed when the format was chosen; a transfer change keeps the format.
    std::vector<PyroSurfaceFormat> surfaceFormats;
    std::atomic<VkPresentModeKHR> presentMode{VK_PRESENT_MODE_FIFO_KHR};
    VkSwapchainKHR swapchain = VK_NULL_HANDLE;
    bool surfaceEmpty = false;
    VkExtent2D swapchainExtent = {};
    PyroWaveExtent displayExtent = {};
    VkSurfaceTransformFlagBitsKHR surfaceTransform = VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR;
    int32_t rotationQuarterTurns = 0;
    std::vector<VkImage> swapchainImages;
    std::vector<VkImageView> swapchainViews;
    std::vector<VkFramebuffer> framebuffers;
    std::vector<VkSemaphore> renderDone;
    uint32_t nextPresentId = 0;
    struct PendingPresent {
        uint32_t id;
        int64_t ptsUs;
        uint64_t queuedUs;
        int64_t completedNs, releasedNs;
    };
    std::deque<PendingPresent> pendingPresents;

    VkRenderPass renderPass = VK_NULL_HANDLE;
    VkSampler sampler = VK_NULL_HANDLE;
    VkDescriptorSetLayout setLayout = VK_NULL_HANDLE;
    VkPipelineLayout pipelineLayout = VK_NULL_HANDLE;
    VkDescriptorPool descriptorPool = VK_NULL_HANDLE;
    VkPipeline pipeline = VK_NULL_HANDLE;

    int upscaleMode = UPSCALE_OFF;
    bool stretch = false;
    float edgeSharpness = 1.5f;
    VkPipelineLayout upscaleLayout = VK_NULL_HANDLE;
    VkPipeline upscalePipeline = VK_NULL_HANDLE;
    VkDeviceQueueGlobalPriorityCreateInfoEXT globalPriority = {};
    bool highPriorityQueue = false;

    VkCommandPool commandPool = VK_NULL_HANDLE;
    VkCommandPool drawCommandPool = VK_NULL_HANDLE;
    VkFence startupFence = VK_NULL_HANDLE;
    VkSemaphore decodeTimeline = VK_NULL_HANDLE;
    uint64_t lastDecodeValue = 0;
    // A device below Vulkan 1.3 has no timeline semaphores here. PyroWave then signals the
    // binary decodeSemaphore, and one wait on it right after each decode, on the shared queue,
    // signals the slot's decodeFence. That wait also orders the next decode and the draw.
    bool legacySync = false;
    VkSemaphore decodeSemaphore = VK_NULL_HANDLE;
    VkFence acquireFence = VK_NULL_HANDLE;
    // Present thread, or teardown after it ended: the image between acquire and present.
    PyroWaveImageHold imageHold;
    bool preacquireImages = false;
    bool sharedPresented = false;  // Present thread, reset on each swapchain creation.

    // This command buffer only initializes plane layouts before workers start.
    // SDK-owned per-pass GPU timings are logged; completion times remain in CSV.
    static constexpr uint64_t STATS_INTERVAL_US = 5'000'000;
    VkCommandBuffer decodeCommandBuffer = VK_NULL_HANDLE;
    int frameRateHz = 60;
    float displayRefreshRateHz = 0;

    // Frame Warp (docs/frame-warp.md), made by enableFrameWarp() once the stream offers it. Until
    // then warpApi is null and the renderer draws, presents and waits exactly as without it: no
    // extra pass, descriptor set or redraw.
    std::atomic<const FrameWarpApi *> warpApi{nullptr};
    std::mutex warpSetupMutex;
    WarpFunctions warpVk;
    WarpSlot warpSlots[MAX_SLOTS];
    VkSampler warpSampler = VK_NULL_HANDLE;
    VkDescriptorSetLayout warpSetLayout = VK_NULL_HANDLE;
    VkDescriptorPool warpPool = VK_NULL_HANDLE;
    VkPipelineLayout warpLayout = VK_NULL_HANDLE;
    VkPipelineLayout warpUpscaleLayout = VK_NULL_HANDLE;
    VkPipeline warpPipeline = VK_NULL_HANDLE;
    VkPipeline warpUpscalePipeline = VK_NULL_HANDLE;
    // Present thread: the host's newest HUD mask; whether a mask image could not be made (the HUD
    // then shifts with the picture); what the picture on screen was drawn with (frame_warp_mask.h);
    // whether the vsync after a new picture is still to be looked at (warpWantsVsync()); when the
    // last present was queued; and the vsync a paced present asked for, before which nothing is
    // drawn again.
    FrameWarpCells warpCells;
    bool warpMaskFailed = false;
    FrameWarpDrawn warpDrawn;
    bool warpLookAfterPicture = false;
    int64_t warpLastPresentNs = 0;
    int64_t warpDueNs = 0;
    // The magnifier (lens_draw.h). Present thread: the version the picture on screen was drawn
    // with, that picture's slot and when it came, whether it has to be drawn again for anything
    // else, when a redraw was last tried, and the largest viewport side the device takes.
    LensState lens;
    uint32_t lensDrawn = 0;
    int shownSlot = -1;
    bool drawAgain = false;
    int64_t shownPictureNs = 0;
    int64_t lensTriedNs = 0;
    float maxViewport = 4096.0f;
    // Submitting thread (serialized by PyroWaveDecoderRenderer): the host's number for the frame
    // submitted next (noteFrameNumber()), and whether numbers come at all.
    int64_t warpNextFrame = -1;
    bool warpNumbered = false;

    // Frame generation: null without it. Made before the workers start.
    const FrameGenApi *frameGenApi = nullptr;
    std::unique_ptr<FrameGeneration> generation;

    // Each thread keeps its own counters.
    struct {
        uint64_t startUs = 0;
        uint32_t frames = 0;
        uint32_t earlyDone = 0, earlyFallback = 0, earlyWhole = 0;
    } decodeStats;
    struct {
        uint64_t startUs = 0;
        uint32_t frames = 0;
        uint32_t replaced = 0;
        uint64_t acquireWaitUs = 0;
        // PC frame times: how long the frames with a time were held after they were ready.
        uint32_t heldFrames = 0;
        uint64_t heldNs = 0;
    } presentStats;
};

}  // namespace pyrowave_renderer
