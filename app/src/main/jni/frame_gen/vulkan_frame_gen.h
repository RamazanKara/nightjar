// Frame generation for renderers that draw with Vulkan (docs/designs/42-frame-generation.md): the
// luma of the last four pictures, the search (the shared shader's, or Qualcomm's through
// hardware buffers), the shared check, and the self-test that decides between the searches.
//
// A renderer
// - makes it with the stream and calls begin() once its first picture is on the screen. Pipelines,
//   images and the self-test are then a thread's work, so the first picture waits for none of it;
// - hands every real picture over after drawing it (picture());
// - calls collect() before it asks the schedule about a picture or a refresh: a picture the PC sent
//   again gives its place back there, and the last one that showed something new stays the newest;
// - for a refresh between two pictures asks motion() for FillSchedule::held() and draws the newest
//   again with frameGenSource() (draw.glsl), reading motionTex and stillTex from drawSet().
// All but create(), begin(), status() and the destructor need the renderer's lock.
#pragma once

#include "vulkan_functions.h"

#include <array>
#include <atomic>
#include <cstdint>
#include <functional>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <unordered_map>
#include <vector>

#include "../frame_gen_api.h"
#include "qcom_motion.h"
#include "schedule.h"
#include "search_plan.h"
#include "self_test.h"
#include "work_timer.h"

namespace framegen {

struct VulkanContext {
    PFN_vkGetInstanceProcAddr lookUp = nullptr;
    VkInstance instance = VK_NULL_HANDLE;
    VkPhysicalDevice physical = VK_NULL_HANDLE;
    VkDevice device = VK_NULL_HANDLE;
    VkQueue queue = VK_NULL_HANDLE;
    uint32_t queueFamily = 0;
    std::mutex* queueMutex = nullptr;  // held for every use of the queue
};

// A real picture, just drawn.
struct VulkanPicture {
    // What samples it in a fragment shader: one combined image sampler at binding 0
    VkDescriptorSetLayout layout = VK_NULL_HANDLE;
    VkDescriptorSet set = VK_NULL_HANDLE;
    // The decoder's image, taken over from it and given back around the read; null for the
    // renderer's own, which has to be readable by fragment shaders already
    VkImage foreign = VK_NULL_HANDLE;
    float place[4] = {0.0f, 0.0f, 1.0f, 1.0f};    // left, top, width and height within the image
    float weights[4] = {1.0f, 0.0f, 0.0f, 0.0f};  // of the sample's rgb for the luma, plus the last
    uint32_t width = 0, height = 0;               // of the image
    int64_t searchTimeNs = 0;                     // FillSchedule's
    bool frameWarp = false;                       // Frame Warp moves its camera
    // The screen has no refresh to fill: only whether the PC sent it again is looked at
    bool onlyCompare = false;
    // The same picture for a driver's search: `buffer` null unless Buffers::Decoder. Its `id` is the
    // schedule's number, above 0 and growing, and its `keep` is held until the GPU has read the picture.
    SearchPicture decoded;
};

enum class State : int32_t { Testing = 0, On = 1, Off = 2 };

// Why it is off (VulkanRendererBridge.FRAME_GEN_OFF_*).
enum class Off : int32_t {
    None = 0,
    Unsupported = 1,  // the device lacks something it needs
    NoSearch = 2,     // no search was right and fast enough
    TooSlow = 3,      // it took too much of the GPU for too long
};

struct Status {
    State state = State::Testing;
    Off why = Off::None;
    int32_t search = FRAME_GEN_SEARCH_NONE;
    int64_t costNs = 0;   // GPU time a picture
    Size searched;        // what that search compares
    bool standsIn = false;  // for the one that was asked for
};

// What a renderer's pipeline for predicted pictures is made with.
struct DrawSource {
    // Binding 0 motionTex, 1 stillTex, for the fragment shader
    VkDescriptorSetLayout layout = VK_NULL_HANDLE;
    float grid[4] = {};  // `frameGenGrid` of draw.glsl
};

// What a driver's search outside Vulkan gets its pictures in.
enum class Buffers {
    None,     // the device shares none: only the shader searches
    Decoder,  // the decoder's own, VulkanPicture::decoded
    Drawn,    // the luma drawn here, in hardware buffers of its own
};

class VulkanFrameGen {
public:
    // Makes that pipeline, on the thread of begin(); false when it cannot.
    using Prepare = std::function<bool(const DrawSource&)>;

    // Buffers other than None need VK_ANDROID_external_memory_android_hardware_buffer and
    // VK_EXT_queue_family_foreign.
    VulkanFrameGen(const VulkanContext& context, const FrameGenApi* api, uint32_t streamWidth,
                   uint32_t streamHeight, Buffers buffers);
    // The GPU has to be done with everything here; waits for the thread.
    ~VulkanFrameGen();
    VulkanFrameGen(const VulkanFrameGen&) = delete;
    VulkanFrameGen& operator=(const VulkanFrameGen&) = delete;

    // `source` is the layout of the pictures to come (VulkanPicture::layout), `timeNs` the schedule's
    // searchTimeNs().
    void begin(int64_t timeNs, VkDescriptorSetLayout source, Prepare prepare);
    // How the motion is to be found (FRAME_GEN_METHOD_*), from any thread, before or during the stream.
    void ask(int32_t method) { asked_ = method; }
    // For each picture before on(): goes over to another method asked for since.
    void follow(int64_t timeNs);
    // Before the device goes: starts no more work of its own on the GPU.
    void quit() { quit_ = true; }
    // And its thread is done.
    void stop() {
        quit_ = true;
        if (thread_.joinable()) thread_.join();
    }
    bool on() const { return state_.load(std::memory_order_acquire) == State::On; }

    // Takes over `decoded.fence`, whether or not a search reads the picture.
    void picture(const VulkanPicture& picture);
    // Lets go of the pictures the GPU has read by now, and tells the schedule which of them the PC
    // sent again. Never waits.
    void collect(FillSchedule* schedule);
    // Whether motion() has what it takes for picture `id`.
    bool moves(int64_t id);
    // Whether picture `id` can be moved on, by the motion that led to it. Records what is still
    // missing for that, outside a render pass.
    bool motion(VkCommandBuffer commands, int64_t id);
    // For the draw after motion(). Valid while on().
    VkDescriptorSet drawSet() const { return drawSets_[drawTurn_]; }
    // Around the commands of a refresh drawn between two pictures, to count their time.
    void beginFill(VkCommandBuffer commands);
    void endFill(VkCommandBuffer commands);
    // The next picture has nothing to do with the last.
    void restart();
    // The layout pictures came with goes; the GPU is done with it.
    void forgetSource();

    Status status() const;

#ifdef FRAME_GEN_DEVICE_TEST
    static constexpr int kStepTimes = 14;
    void timeSteps(const VulkanPicture& picture, double ms[kStepTimes]);
    // The motion (RGBA16F, a texel a block), then the HUD (a texel a cell)
    bool readMotion(VkCommandBuffer commands, VkQueue queue, VkFence fence, std::vector<uint16_t>* halves);
#endif

private:
    enum Pass { kSearchPass, kCellsPass, kHudPass, kMiddlePass, kFillPass, kErrorsPass, kGatePass, kFinishPass,
                kComparePass, kTakePass, kCoarsePass, kPasses };
    // The workgroups of the search's coarse levels, which are only a few texels in all (kCoarsePass)
    static constexpr uint32_t kCoarseGroup = 2;
    enum Target { kCoarseA, kCoarseB, kFound, kCells, kHud0, kHud1, kMiddle, kFilled0, kFilled1, kErrors, kGate,
                  kMotion0, kMotion1, kCompared, kTargets };
    static constexpr int kLumas = 4;
    static constexpr int kMips = 5;
    static constexpr int kSteps = 13;
    enum StepIndex { kCellsStep = 5, kHudStep = 6, kMiddleStep = 7, kErrorsStep = 9, kFinishStep = 11, kCompareStep = 12 };
    static constexpr int kJobs = 3;
    static constexpr int kFills = 4;
    static constexpr int kTestRounds = 8;
    static constexpr size_t kMostSizes = 4;
    // One being drawn, one waiting for the search, one being read by it and one to spare
    static constexpr int kShared = 4;

    struct Image {
        VkImage image = VK_NULL_HANDLE;
        VkDeviceMemory memory = VK_NULL_HANDLE;
        VkImageView view = VK_NULL_HANDLE;
        VkImageView top = VK_NULL_HANDLE;  // its first level, to draw into
        VkFramebuffer framebuffer = VK_NULL_HANDLE;
        uint32_t width = 0, height = 0;
    };
    struct Buffer {
        VkBuffer buffer = VK_NULL_HANDLE;
        VkDeviceMemory memory = VK_NULL_HANDLE;
        void* mapped = nullptr;
    };
    struct Job {
        VkCommandBuffer commands = VK_NULL_HANDLE;
        VkFence fence = VK_NULL_HANDLE;
        bool busy = false;
        std::shared_ptr<const void> keep;
        // Who still waits for the fence: it is not used again until none does
        std::shared_ptr<int> awaited = std::make_shared<int>(0);
        // What `compare` said about picture `compares`, 0 for none; `moved` when its vectors count
        Buffer answer;
        int64_t compares = 0;
        bool moved = false;
    };
    // One of the pictures compared with the next: the last that showed something new, or the
    // newest while nobody knows yet
    struct Known {
        int64_t id = 0;
        int ring = 0;            // its place among lumas_, whose turn its HUD and its motion have too
        int64_t count = 0;       // pictures since the last restart, itself included; 0 for none
        int64_t searchedId = 0;  // what a driver's search compares it with
        bool pushed = false;     // it was given to that search
        bool hud = false;        // its HUD is there
        bool lastMoved = false;  // the motion of the one before it was
        bool moved = false;      // its motion is there (or recorded)
        bool frameWarp = false;
        SearchAnswer answer;     // the search's, not taken yet
    };
    // A picture's luma for a driver's search; `held` counts who still reads it
    struct Shared {
        std::shared_ptr<AHardwareBuffer> buffer;
        Image image;
        std::shared_ptr<int> held = std::make_shared<int>(0);
    };
    struct Answer {
        Image image;
        VkDescriptorSet set = VK_NULL_HANDLE;
    };

    // vulkan_frame_gen_setup.cpp
    void run(int64_t timeNs);
    // Why the searches are tried again during a stream
    enum class Again { TooSlow, DriverFailed, OtherMethod };
    void again(Again why, int64_t timeNs);
    void runNext(int64_t timeNs);
    void runSmaller(int64_t timeNs);
    void runAnew(int64_t timeNs);
    void leaveSource();
    bool trySearches(int64_t timeNs);
    void trySmaller(int64_t timeNs);
    bool settle();
    bool tryAll(int64_t timeNs);
    void searchAt(size_t size);
    void tearDown();
    void discard(Buffer* buffer);
    void finish();
    bool setUp();
    bool setUpImages();
    bool setUpPipelines();
    bool setUpSets();
    bool makeImage(Image* image, VkFormat format, uint32_t width, uint32_t height, uint32_t mips,
                   VkImageUsageFlags usage);
    bool makeBuffer(Buffer* buffer, VkDeviceSize bytes, VkBufferUsageFlags usage);
    int memoryType(uint32_t bits, VkMemoryPropertyFlags wanted) const;
    void destroy(Image* image);
    void destroy(Buffer* buffer);
    VkDescriptorSet makeSet(VkDescriptorSetLayout layout);
    bool lumaPipeline(VkDescriptorSetLayout layout);
    void dropLuma();
    bool importImage(Image* image, AHardwareBuffer* buffer, VkFormat format, uint32_t width, uint32_t height,
                     VkImageUsageFlags usage);
    Answer* import(AHardwareBuffer* buffer);
    bool setUpShared();
    void dropShared();
    bool shareTestPictures(const struct TestPictures& pictures);
    bool runNow(VkCommandBuffer commands, VkFence fence);
    bool readFound(VkCommandBuffer commands, VkFence fence, const Buffer& back, std::vector<float>* vectors);
    bool drawTestPictures(VkCommandBuffer commands, const struct TestPictures& pictures, Buffer* upload);
    int64_t timeCheck();
    FrameGenTrial tryShader(const struct TestPictures& pictures, int64_t timeNs);
    FrameGenTrial tryQualcomm(const struct TestPictures& pictures);
    void off(Off why, const char* detail);
    void useSearch(int64_t timeNs);

    // vulkan_frame_gen.cpp
    Job* freeJob();
    void drawLuma(VkCommandBuffer commands, const VulkanPicture& picture, int into);
    void makeMips(VkCommandBuffer commands, int luma);
    Shared* freeShared();
    void share(VkCommandBuffer commands, int luma, const Shared& into);
    void step(VkCommandBuffer commands, int ring, int index, uint32_t flags);
    void dispatch(VkCommandBuffer commands, Pass pass, VkDescriptorSet read, Target into, uint32_t level,
                  uint32_t flags, uint32_t groupsX, uint32_t groupsY);
    void check(VkCommandBuffer commands, Known* picture);
    void compare(VkCommandBuffer commands, const Buffer& answer);
    void giveBack(int64_t id);
    void push(SearchPicture picture);
    Known* known(int64_t id);
    bool answered(Known* picture);
    void take(VkCommandBuffer commands, const SearchAnswer& answer, Answer* imported);
    void barrier(VkCommandBuffer commands, VkPipelineStageFlags from, VkAccessFlags wrote, VkPipelineStageFlags to,
                 VkAccessFlags reads);
    void stamp(VkCommandBuffer commands, uint32_t query);
    int64_t stamped(uint32_t first) const;  // ns between two stamps, -1 while there are none
    bool submitFront();

    const VulkanContext context_;
    const FrameGenApi* const api_;
    const Buffers buffers_;
    std::vector<Size> sizes_;  // a picture may be searched at, the largest first
    std::atomic<size_t> size_ {0};  // the one of them it is
    uint32_t width_ = 0, height_ = 0;  // searched
    uint32_t columns_ = 0, rows_ = 0;  // 16x16 blocks
    VulkanFunctions vk_;

    Prepare prepare_;
    bool prepared_ = false;
    std::atomic<int32_t> asked_ {FRAME_GEN_METHOD_AUTOMATIC};
    std::atomic<int32_t> method_ {FRAME_GEN_METHOD_AUTOMATIC};  // in use, or being tried
    std::thread thread_;
    std::atomic<bool> quit_ {false};
    // The thread's: the GPU was not done in time with something it was given, so all of that stays
    // until settle() finds it done, or for the destructor
    bool unfinished_ = false;
    bool stops() const { return quit_ || unfinished_; }
    std::vector<Buffer> discarded_;
    VkFence settled_ = VK_NULL_HANDLE;
    std::atomic<State> state_ {State::Testing};
    std::atomic<Off> why_ {Off::None};
    std::atomic<int32_t> search_ {FRAME_GEN_SEARCH_NONE};
    std::atomic<int64_t> costNs_ {0};

    // Made by the thread, the renderer's once on()
    VkPhysicalDeviceMemoryProperties memory_ {};
    float tickNs_ = 0.0f;
    uint64_t tickMask_ = 0;
    std::array<Image, kLumas> lumas_;
    std::array<Image, kTargets> targets_;
    Buffer constants_;
    uint32_t constantStride_ = 0;
    VkSampler sampler_ = VK_NULL_HANDLE;
    VkDescriptorSetLayout readLayout_ = VK_NULL_HANDLE;
    VkDescriptorSetLayout writeLayout_ = VK_NULL_HANDLE;
    VkDescriptorSetLayout constantLayout_ = VK_NULL_HANDLE;
    VkDescriptorSetLayout drawLayout_ = VK_NULL_HANDLE;
    std::array<VkDescriptorSet, 2> drawSets_ {};
    VkPipelineLayout computeLayout_ = VK_NULL_HANDLE;
    std::array<VkPipeline, kPasses> pipelines_ {};
    VkDescriptorPool pool_ = VK_NULL_HANDLE;
    std::array<std::array<VkDescriptorSet, kSteps>, kLumas> reads_ {};  // by the newest luma's place
    std::array<VkDescriptorSet, kTargets> writes_ {};
    VkDescriptorSet constantSet_ = VK_NULL_HANDLE;
    VkRenderPass lumaPass_ = VK_NULL_HANDLE;
    VkCommandPool commandPool_ = VK_NULL_HANDLE;
    VkQueryPool queries_ = VK_NULL_HANDLE;
    // On a queue without time stamps instead: every few pictures' passes from the fence in front of them on
    static constexpr int64_t kTimedEvery = 4;
    std::unique_ptr<WorkTimer> timer_;
    VkFence front_ = VK_NULL_HANDLE;
    std::array<Job, kJobs> jobs_;
    std::array<Shared, kShared> shared_;
    std::unique_ptr<QcomMotion> qualcomm_;
    std::unordered_map<AHardwareBuffer*, Answer> answers_;
    SearchPlan plan_;

    std::mutex sourceMutex_;  // until on(): the thread and forgetSource()
    VkDescriptorSetLayout source_ = VK_NULL_HANDLE;
    // The renderer's
    VkDescriptorSetLayout lumaSource_ = VK_NULL_HANDLE;
    VkPipelineLayout lumaLayout_ = VK_NULL_HANDLE;
    VkPipeline lumaPipeline_ = VK_NULL_HANDLE;
    Known newest_;
    Known before_;               // the one before it, until the newest turns out to be another
    int64_t pushedId_ = 0;       // the last picture a driver's search was given
    int64_t pushedShows_ = 0;    // and the one it shows the same as, itself or the one it repeats
    size_t drawTurn_ = 0;        // whose motion the next draw reads
    std::array<std::shared_ptr<const void>, 2> held_;  // answers the last pictures' draws read
    size_t heldNext_ = 0;
    uint32_t fill_ = 0;
    std::array<bool, kFills> filled_ {};
    enum Spent { kOwnPasses, kDriver, kFillDraws, kSpent };
    void spend(Spent on, int64_t ns) {
        pictureCostNs_ += ns;
        spentNs_[on] += ns;
    }
    void logCost(const char* why);
    int64_t pictureCostNs_ = 0;  // since the last picture
    std::array<int64_t, kSpent> spentNs_ {};  // since it went on, for the log
    int64_t spentPictures_ = 0;
    CostGuard guard_;
};

}  // namespace framegen
