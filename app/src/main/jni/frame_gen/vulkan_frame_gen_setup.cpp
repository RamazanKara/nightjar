// Frame generation with Vulkan: what is made for it, on its own thread, and the self-test that
// picks the search.
#include "vulkan_frame_gen.h"

#include <android/log.h>
#include <sys/resource.h>
#include <time.h>
#include <unistd.h>

#include <algorithm>
#include <cmath>
#include <cstring>

#include "self_test.h"
#include "shaders_spv.h"
#include "spirv_groups.h"

#define FG_LOGI(...) __android_log_print(ANDROID_LOG_INFO, "FrameGen", __VA_ARGS__)
#define FG_LOGW(...) __android_log_print(ANDROID_LOG_WARN, "FrameGen", __VA_ARGS__)

// The shared passes (passes.S)
#define FRAME_GEN_PASSES(X) X(search) X(cells) X(hud) X(middle) X(fill) X(errors) X(gate) X(finish) X(compare)
extern "C" {
#define FRAME_GEN_SPV(name) \
    extern const uint32_t frame_gen_##name##_spv[] __attribute__((visibility("hidden"))); \
    extern const uint32_t frame_gen_##name##_spv_end[] __attribute__((visibility("hidden")));
FRAME_GEN_PASSES(FRAME_GEN_SPV)
#undef FRAME_GEN_SPV
}

namespace framegen {

namespace {

constexpr uint32_t kBlock = 16;
constexpr uint32_t kQualcommVendor = 0x5143;
constexpr uint64_t kWaitNs = 1'000'000'000;
constexpr VkFormat kLumaFormat = VK_FORMAT_R8_UNORM;
constexpr VkFormat kVectorFormat = VK_FORMAT_R16G16B16A16_SFLOAT;
constexpr uint32_t kLumaPushBytes = 12 * sizeof(float);

int64_t nowNs() {
    timespec t {};
    clock_gettime(CLOCK_MONOTONIC, &t);
    return int64_t(t.tv_sec) * 1'000'000'000 + t.tv_nsec;
}

int64_t middleOf(std::vector<int64_t> times) {
    if (times.empty()) return 0;
    std::sort(times.begin(), times.end());
    return times[times.size() / 2];
}

}  // namespace

VulkanFrameGen::VulkanFrameGen(const VulkanContext& context, const FrameGenApi* api, uint32_t streamWidth,
                               uint32_t streamHeight, Buffers buffers)
    : context_(context), api_(api), buffers_(buffers), plan_(api, 1) {
    uint32_t sizes[kMostSizes][2] = {};
    const size_t count = api->search_sizes(streamWidth, streamHeight, sizes[0], kMostSizes);
    for (size_t i = 0; i < count; ++i) sizes_.push_back({sizes[i][0], sizes[i][1]});
    if (sizes_.empty()) sizes_.push_back({});
    plan_ = SearchPlan(api, sizes_.size());
    searchAt(0);
}

void VulkanFrameGen::searchAt(size_t size) {
    size_ = size;
    width_ = sizes_[size].width;
    height_ = sizes_[size].height;
    columns_ = (width_ + kBlock - 1) / kBlock;
    rows_ = (height_ + kBlock - 1) / kBlock;
}

VulkanFrameGen::~VulkanFrameGen() {
    quit_ = true;
    if (thread_.joinable()) thread_.join();
    tearDown();
}

// The GPU has to be done with everything here.
void VulkanFrameGen::tearDown() {
    timer_.reset();
    qualcomm_.reset();
    held_ = {};
    if (!vk_.vkDestroyImage) return;
    {
        std::lock_guard<std::mutex> lock(sourceMutex_);
        dropLuma();
    }
    dropShared();
    for (auto& [buffer, answer] : answers_) destroy(&answer.image);
    answers_.clear();
    for (Image& image : lumas_) destroy(&image);
    for (Image& image : targets_) destroy(&image);
    destroy(&constants_);
    for (Buffer& buffer : discarded_) destroy(&buffer);
    discarded_.clear();
    if (settled_) vk_.vkDestroyFence(context_.device, settled_, nullptr);
    settled_ = VK_NULL_HANDLE;
    if (front_) vk_.vkDestroyFence(context_.device, front_, nullptr);
    front_ = VK_NULL_HANDLE;
    for (Job& job : jobs_) {
        if (job.fence) vk_.vkDestroyFence(context_.device, job.fence, nullptr);
        destroy(&job.answer);
        job = {};
    }
    if (queries_) vk_.vkDestroyQueryPool(context_.device, queries_, nullptr);
    if (commandPool_) vk_.vkDestroyCommandPool(context_.device, commandPool_, nullptr);
    if (pool_) vk_.vkDestroyDescriptorPool(context_.device, pool_, nullptr);
    if (lumaPass_) vk_.vkDestroyRenderPass(context_.device, lumaPass_, nullptr);
    for (VkPipeline& pipeline : pipelines_) {
        if (pipeline) vk_.vkDestroyPipeline(context_.device, pipeline, nullptr);
        pipeline = VK_NULL_HANDLE;
    }
    if (computeLayout_) vk_.vkDestroyPipelineLayout(context_.device, computeLayout_, nullptr);
    for (const VkDescriptorSetLayout layout : {readLayout_, writeLayout_, constantLayout_, drawLayout_}) {
        if (layout) vk_.vkDestroyDescriptorSetLayout(context_.device, layout, nullptr);
    }
    if (sampler_) vk_.vkDestroySampler(context_.device, sampler_, nullptr);
    queries_ = VK_NULL_HANDLE;
    filled_ = {};  // its stamps went with them
    commandPool_ = VK_NULL_HANDLE;
    pool_ = VK_NULL_HANDLE;
    lumaPass_ = VK_NULL_HANDLE;
    computeLayout_ = VK_NULL_HANDLE;
    readLayout_ = writeLayout_ = constantLayout_ = drawLayout_ = VK_NULL_HANDLE;
    prepared_ = false;
    sampler_ = VK_NULL_HANDLE;
}

void VulkanFrameGen::begin(int64_t timeNs, VkDescriptorSetLayout source, Prepare prepare) {
    if (thread_.joinable()) return;
    prepare_ = std::move(prepare);
    source_ = source;
    method_ = asked_.load();
    thread_ = std::thread([this, timeNs] {
        run(timeNs);
        finish();
    });
}

void VulkanFrameGen::follow(int64_t timeNs) {
    // One that is being tried is let finish: its thread uses everything here
    if (asked_ == method_ || !thread_.joinable() || state_.load(std::memory_order_acquire) == State::Testing) return;
    method_ = asked_.load();
    again(Again::OtherMethod, timeNs);
}

void VulkanFrameGen::off(Off why, const char* detail) {
    why_ = why;
    search_ = FRAME_GEN_SEARCH_NONE;
    state_.store(State::Off, std::memory_order_release);
    FG_LOGW("Frame generation: off (%s)", detail);
}

// The end of the thread.
void VulkanFrameGen::finish() {
    if (unfinished_ && !quit_) off(Off::TooSlow, "the GPU did not finish its work in time");
}

Status VulkanFrameGen::status() const {
    Status status;
    // Another method is asked for and the next picture goes over to it: the last one's end says nothing of it
    status.state = asked_ != method_ ? State::Testing : state_.load(std::memory_order_acquire);
    status.why = why_;
    status.search = search_;
    status.searched = sizes_[size_];
    status.standsIn = status.state == State::On && api_->wants(method_, status.search) == 0;
    status.costNs = costNs_;
    return status;
}

void VulkanFrameGen::run(int64_t timeNs) {
    // Below the threads that draw and decode
    setpriority(PRIO_PROCESS, 0, 0);
    plan_.begin(method_);
    if (!tryAll(timeNs)) trySmaller(timeNs);
}

// On through the plan until a search is fast enough, or off.
void VulkanFrameGen::trySmaller(int64_t timeNs) {
    while (!stops() && state_ != State::Off && plan_.advance()) {
        tearDown();
        searchAt(plan_.size());
        if (tryAll(timeNs)) return;
    }
    if (!stops() && state_ != State::Off) useSearch(timeNs);
}

// From the renderer, in the stream: it leaves everything here alone until on() again.
void VulkanFrameGen::again(Again why, int64_t timeNs) {
    state_.store(State::Testing, std::memory_order_release);
    why_ = Off::None;
    search_ = FRAME_GEN_SEARCH_NONE;
    guard_ = {};
    if (thread_.joinable()) thread_.join();  // done since on()
    thread_ = std::thread([this, why, timeNs] {
        setpriority(PRIO_PROCESS, 0, 0);
        if (settle() && !quit_) {
            switch (why) {
                case Again::TooSlow: runSmaller(timeNs); break;
                case Again::DriverFailed: runNext(timeNs); break;
                case Again::OtherMethod: runAnew(timeNs); break;
            }
        }
        finish();
    });
}

// Whether the GPU is done with the last pictures' work, the draws that read it and what a wait here
// gave up on before. The renderer draws no more of them since again(), so a fence behind all that is
// on its queue now tells.
bool VulkanFrameGen::settle() {
    // A device without the functions was given nothing
    if (!vk_.vkCreateFence) return true;
    unfinished_ = true;
    if (!settled_) {
        const VkFenceCreateInfo fence {VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
        if (vk_.vkCreateFence(context_.device, &fence, nullptr, &settled_) != VK_SUCCESS) return false;
        std::lock_guard<std::mutex> lock(*context_.queueMutex);
        if (vk_.vkQueueSubmit(context_.queue, 0, nullptr, settled_) != VK_SUCCESS) {
            vk_.vkDestroyFence(context_.device, settled_, nullptr);
            settled_ = VK_NULL_HANDLE;
            return false;
        }
    }
    if (vk_.vkWaitForFences(context_.device, 1, &settled_, VK_TRUE, kWaitNs) != VK_SUCCESS) return false;
    vk_.vkDestroyFence(context_.device, settled_, nullptr);
    settled_ = VK_NULL_HANDLE;
    unfinished_ = false;
    for (Buffer& buffer : discarded_) destroy(&buffer);
    discarded_.clear();
    for (Job& job : jobs_) {
        job.busy = false;
        job.keep.reset();
    }
    return true;
}

// tearDown() leaves the renderer's own layout with it: the next set-up begins with that.
void VulkanFrameGen::leaveSource() {
    std::lock_guard<std::mutex> lock(sourceMutex_);
    if (lumaSource_) source_ = lumaSource_;
}

// The search in use took too long after all.
void VulkanFrameGen::runSmaller(int64_t timeNs) {
    leaveSource();
    trySmaller(timeNs);
}

// Another way to find the motion was asked for: everything from the start.
void VulkanFrameGen::runAnew(int64_t timeNs) {
    leaveSource();
    tearDown();
    searchAt(0);
    run(timeNs);
}

// A driver's search failed: the other on what is there, or at a smaller size.
void VulkanFrameGen::runNext(int64_t timeNs) {
    qualcomm_.reset();
    if (!quit_) trySearches(timeNs);
    if (stops()) return;
    restart();
    if (plan_.chosen(timeNs) != FRAME_GEN_SEARCH_NONE) {
        useSearch(timeNs);
    } else {
        runSmaller(timeNs);
    }
}

// False when a picture of this size has no room for the test.
bool VulkanFrameGen::trySearches(int64_t timeNs) {
    const Size size = sizes_[size_], first = sizes_[0];
    for (int32_t search = plan_.next(); search != FRAME_GEN_SEARCH_NONE && !stops(); search = plan_.next()) {
        const bool driver = search == FRAME_GEN_SEARCH_QUALCOMM;
        TestPictures pictures;
        if (!(driver ? tileDriverPictures : tileTestPictures)(api_, size, first, &pictures)) return false;
        plan_.add(driver ? tryQualcomm(pictures) : tryShader(pictures, timeNs));
    }
    return true;
}

// Makes everything for the searched size and tries the searches on it; true once one is in use.
bool VulkanFrameGen::tryAll(int64_t timeNs) {
    const int64_t started = nowNs();
    if (!setUp()) {
        if (!stops()) off(Off::Unsupported, "the device lacks what it needs");
        return false;
    }
    {
        std::lock_guard<std::mutex> lock(sourceMutex_);
        if (source_) lumaPipeline(source_);
    }
    const int64_t made = nowNs();
    VkPhysicalDeviceProperties device {};
    vk_.vkGetPhysicalDeviceProperties(context_.physical, &device);
    plan_.setDriver(buffers_ != Buffers::None && device.vendorID == kQualcommVendor);
    if (!trySearches(timeNs)) {
        off(Off::Unsupported, "the picture is too small to test a search with");
        return false;
    }
    if (stops()) return false;
    FG_LOGI("Frame generation: set up in %.0f ms, tested in %.0f ms", double(made - started) / 1e6,
            double(nowNs() - made) / 1e6);
    if (plan_.chosen(timeNs) == FRAME_GEN_SEARCH_NONE) return false;
    restart();
    useSearch(timeNs);
    return true;
}

// The fastest right search left, or off.
void VulkanFrameGen::useSearch(int64_t timeNs) {
    const int32_t chosen = plan_.chosen(timeNs);
    if (chosen == FRAME_GEN_SEARCH_NONE) {
        off(plan_.anyRight() ? Off::TooSlow : Off::NoSearch, plan_.anyRight() ? "every search takes too long" : "no search was right");
        return;
    }
    if (!prepared_) {
        DrawSource source;
        source.layout = drawLayout_;
        source.grid[0] = static_cast<float>(width_) / static_cast<float>(columns_ * kBlock);
        source.grid[1] = static_cast<float>(height_) / static_cast<float>(rows_ * kBlock);
        source.grid[2] = static_cast<float>(width_) / static_cast<float>(targets_[kHud0].width * 8);
        source.grid[3] = static_cast<float>(height_) / static_cast<float>(targets_[kHud0].height * 8);
        if (prepare_ && !prepare_(source)) {
            off(Off::Unsupported, "the renderer cannot draw it");
            return;
        }
        prepared_ = true;
    }
    search_ = chosen;
    spentNs_ = {};
    spentPictures_ = 0;
    if (chosen != FRAME_GEN_SEARCH_QUALCOMM) {
        qualcomm_.reset();
        dropShared();
    }
    FG_LOGI("Frame generation: on with %s, %ux%u searched", api_->search_name(chosen), width_, height_);
    state_.store(State::On, std::memory_order_release);
}

int VulkanFrameGen::memoryType(uint32_t bits, VkMemoryPropertyFlags wanted) const {
    for (uint32_t i = 0; i < memory_.memoryTypeCount; ++i) {
        if ((bits & (1u << i)) && (memory_.memoryTypes[i].propertyFlags & wanted) == wanted) return static_cast<int>(i);
    }
    return -1;
}

bool VulkanFrameGen::makeImage(Image* image, VkFormat format, uint32_t width, uint32_t height, uint32_t mips,
                               VkImageUsageFlags usage) {
    image->width = width;
    image->height = height;
    VkImageCreateInfo info {VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
    info.imageType = VK_IMAGE_TYPE_2D;
    info.format = format;
    info.extent = {width, height, 1};
    info.mipLevels = mips;
    info.arrayLayers = 1;
    info.samples = VK_SAMPLE_COUNT_1_BIT;
    info.tiling = VK_IMAGE_TILING_OPTIMAL;
    info.usage = usage;
    info.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
    if (vk_.vkCreateImage(context_.device, &info, nullptr, &image->image) != VK_SUCCESS) return false;
    VkMemoryRequirements needs {};
    vk_.vkGetImageMemoryRequirements(context_.device, image->image, &needs);
    int type = memoryType(needs.memoryTypeBits, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT);
    if (type < 0) type = memoryType(needs.memoryTypeBits, 0);
    if (type < 0) return false;
    VkMemoryAllocateInfo allocate {VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
    allocate.allocationSize = needs.size;
    allocate.memoryTypeIndex = static_cast<uint32_t>(type);
    if (vk_.vkAllocateMemory(context_.device, &allocate, nullptr, &image->memory) != VK_SUCCESS ||
            vk_.vkBindImageMemory(context_.device, image->image, image->memory, 0) != VK_SUCCESS) {
        return false;
    }
    VkImageViewCreateInfo view {VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
    view.image = image->image;
    view.viewType = VK_IMAGE_VIEW_TYPE_2D;
    view.format = format;
    view.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, mips, 0, 1};
    return vk_.vkCreateImageView(context_.device, &view, nullptr, &image->view) == VK_SUCCESS;
}

void VulkanFrameGen::destroy(Image* image) {
    if (image->framebuffer) vk_.vkDestroyFramebuffer(context_.device, image->framebuffer, nullptr);
    if (image->top) vk_.vkDestroyImageView(context_.device, image->top, nullptr);
    if (image->view) vk_.vkDestroyImageView(context_.device, image->view, nullptr);
    if (image->image) vk_.vkDestroyImage(context_.device, image->image, nullptr);
    if (image->memory) vk_.vkFreeMemory(context_.device, image->memory, nullptr);
    *image = {};
}

bool VulkanFrameGen::makeBuffer(Buffer* buffer, VkDeviceSize bytes, VkBufferUsageFlags usage) {
    VkBufferCreateInfo info {VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO};
    info.size = bytes;
    info.usage = usage;
    info.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
    if (vk_.vkCreateBuffer(context_.device, &info, nullptr, &buffer->buffer) != VK_SUCCESS) return false;
    VkMemoryRequirements needs {};
    vk_.vkGetBufferMemoryRequirements(context_.device, buffer->buffer, &needs);
    const int type = memoryType(needs.memoryTypeBits,
                                VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT);
    if (type < 0) return false;
    VkMemoryAllocateInfo allocate {VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
    allocate.allocationSize = needs.size;
    allocate.memoryTypeIndex = static_cast<uint32_t>(type);
    return vk_.vkAllocateMemory(context_.device, &allocate, nullptr, &buffer->memory) == VK_SUCCESS &&
           vk_.vkBindBufferMemory(context_.device, buffer->buffer, buffer->memory, 0) == VK_SUCCESS &&
           vk_.vkMapMemory(context_.device, buffer->memory, 0, VK_WHOLE_SIZE, 0, &buffer->mapped) == VK_SUCCESS;
}

void VulkanFrameGen::destroy(Buffer* buffer) {
    if (buffer->buffer) vk_.vkDestroyBuffer(context_.device, buffer->buffer, nullptr);
    if (buffer->memory) vk_.vkFreeMemory(context_.device, buffer->memory, nullptr);  // unmaps it too
    *buffer = {};
}

// One of the thread's own once its work is over; kept where the GPU may still be at that.
void VulkanFrameGen::discard(Buffer* buffer) {
    if (!unfinished_) return destroy(buffer);
    discarded_.push_back(*buffer);
    *buffer = {};
}

bool VulkanFrameGen::setUpImages() {
    const uint32_t cellsX = (width_ + 7) / 8, cellsY = (height_ + 7) / 8;
    for (Image& luma : lumas_) {
        if (!makeImage(&luma, kLumaFormat, width_, height_, kMips,
                       VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_SAMPLED_BIT |
                               VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT)) {
            return false;
        }
        VkImageViewCreateInfo view {VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
        view.image = luma.image;
        view.viewType = VK_IMAGE_VIEW_TYPE_2D;
        view.format = kLumaFormat;
        view.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        if (vk_.vkCreateImageView(context_.device, &view, nullptr, &luma.top) != VK_SUCCESS) return false;
        VkFramebufferCreateInfo framebuffer {VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO};
        framebuffer.renderPass = lumaPass_;
        framebuffer.attachmentCount = 1;
        framebuffer.pAttachments = &luma.top;
        framebuffer.width = width_;
        framebuffer.height = height_;
        framebuffer.layers = 1;
        if (vk_.vkCreateFramebuffer(context_.device, &framebuffer, nullptr, &luma.framebuffer) != VK_SUCCESS) return false;
    }
    for (int target = 0; target < kTargets; ++target) {
        const bool cells = target == kCells || target == kHud0 || target == kHud1;
        const bool one = target == kMiddle || target == kCompared;
        const uint32_t width = one ? 1 : cells ? cellsX : columns_;
        const uint32_t height = one ? 1 : cells ? cellsY : rows_;
        if (!makeImage(&targets_[size_t(target)], kVectorFormat, width, height, 1,
                       VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT)) {
            return false;
        }
    }
    return true;
}

bool VulkanFrameGen::setUpPipelines() {
    const VkDevice device = context_.device;
    VkSamplerCreateInfo sampler {VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO};
    sampler.magFilter = VK_FILTER_LINEAR;
    sampler.minFilter = VK_FILTER_LINEAR;
    sampler.mipmapMode = VK_SAMPLER_MIPMAP_MODE_NEAREST;
    sampler.addressModeU = sampler.addressModeV = sampler.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
    sampler.maxLod = VK_LOD_CLAMP_NONE;
    if (vk_.vkCreateSampler(device, &sampler, nullptr, &sampler_) != VK_SUCCESS) return false;

    const auto layout = [&](VkDescriptorType type, uint32_t count, VkDescriptorSetLayout* out) {
        VkDescriptorSetLayoutBinding bindings[4] {};
        for (uint32_t i = 0; i < count; ++i) {
            bindings[i].binding = i;
            bindings[i].descriptorType = type;
            bindings[i].descriptorCount = 1;
            bindings[i].stageFlags = VK_SHADER_STAGE_COMPUTE_BIT;
        }
        VkDescriptorSetLayoutCreateInfo info {VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
        info.bindingCount = count;
        info.pBindings = bindings;
        return vk_.vkCreateDescriptorSetLayout(device, &info, nullptr, out) == VK_SUCCESS;
    };
    if (!layout(VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 4, &readLayout_) ||
            !layout(VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, 1, &writeLayout_) ||
            !layout(VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER_DYNAMIC, 1, &constantLayout_)) {
        return false;
    }
    const VkDescriptorSetLayout sets[3] = {readLayout_, writeLayout_, constantLayout_};
    VkPipelineLayoutCreateInfo pipelineLayout {VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    pipelineLayout.setLayoutCount = 3;
    pipelineLayout.pSetLayouts = sets;
    if (vk_.vkCreatePipelineLayout(device, &pipelineLayout, nullptr, &computeLayout_) != VK_SUCCESS) return false;

    struct Code {
        const char* entry;
        const uint32_t* words;
        size_t bytes;
    };
#define FRAME_GEN_CODE(name) \
    {#name, frame_gen_##name##_spv, \
     size_t(reinterpret_cast<const char*>(frame_gen_##name##_spv_end) - reinterpret_cast<const char*>(frame_gen_##name##_spv))},
    const Code codes[kPasses] = {FRAME_GEN_PASSES(FRAME_GEN_CODE) {"main", kTakeVectorsSpv, sizeof(kTakeVectorsSpv)},
                                  {"search", nullptr, 0}};
#undef FRAME_GEN_CODE
    const VkSpecializationMapEntry factorAt {0, 0, sizeof(float)};
    const VkSpecializationInfo factor {1, &factorAt, sizeof(float), &kQcomToVector};
    std::vector<uint32_t> coarse;
    for (int pass = 0; pass < kPasses; ++pass) {
        if (quit_) return false;
        VkShaderModuleCreateInfo module {VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
        const Code& code = codes[pass == kCoarsePass ? int(kSearchPass) : pass];
        module.codeSize = code.bytes;
        module.pCode = code.words;
        if (pass == kCoarsePass) {
            coarse = withGroups(code.words, code.bytes, kCoarseGroup);
            if (coarse.empty()) return false;
            module.pCode = coarse.data();
        }
        VkComputePipelineCreateInfo pipeline {VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO};
        pipeline.stage.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
        pipeline.stage.stage = VK_SHADER_STAGE_COMPUTE_BIT;
        pipeline.stage.pName = codes[pass].entry;
        pipeline.stage.pSpecializationInfo = pass == kTakePass ? &factor : nullptr;
        pipeline.layout = computeLayout_;
        if (vk_.vkCreateShaderModule(device, &module, nullptr, &pipeline.stage.module) != VK_SUCCESS) return false;
        const VkResult made = vk_.vkCreateComputePipelines(device, VK_NULL_HANDLE, 1, &pipeline, nullptr,
                                                           &pipelines_[size_t(pass)]);
        vk_.vkDestroyShaderModule(device, pipeline.stage.module, nullptr);
        if (made != VK_SUCCESS) {
            FG_LOGW("Frame generation: the pass %s was refused (%d)", codes[pass].entry, made);
            return false;
        }
    }

    // The luma is drawn whole, then read by the blits that make its smaller levels
    VkAttachmentDescription colour {};
    colour.format = kLumaFormat;
    colour.samples = VK_SAMPLE_COUNT_1_BIT;
    colour.loadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE;
    colour.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
    colour.stencilLoadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE;
    colour.stencilStoreOp = VK_ATTACHMENT_STORE_OP_DONT_CARE;
    colour.initialLayout = VK_IMAGE_LAYOUT_GENERAL;
    colour.finalLayout = VK_IMAGE_LAYOUT_GENERAL;
    const VkAttachmentReference reference {0, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL};
    VkSubpassDescription subpass {};
    subpass.pipelineBindPoint = VK_PIPELINE_BIND_POINT_GRAPHICS;
    subpass.colorAttachmentCount = 1;
    subpass.pColorAttachments = &reference;
    const VkSubpassDependency dependencies[2] = {
            {VK_SUBPASS_EXTERNAL, 0, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_TRANSFER_BIT,
             VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, VK_ACCESS_TRANSFER_WRITE_BIT,
             VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT, 0},
            {0, VK_SUBPASS_EXTERNAL, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT,
             VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT, VK_ACCESS_TRANSFER_READ_BIT, 0}};
    VkRenderPassCreateInfo pass {VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO};
    pass.attachmentCount = 1;
    pass.pAttachments = &colour;
    pass.subpassCount = 1;
    pass.pSubpasses = &subpass;
    pass.dependencyCount = 2;
    pass.pDependencies = dependencies;
    return vk_.vkCreateRenderPass(device, &pass, nullptr, &lumaPass_) == VK_SUCCESS;
}

VkDescriptorSet VulkanFrameGen::makeSet(VkDescriptorSetLayout layout) {
    VkDescriptorSetAllocateInfo info {VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO};
    info.descriptorPool = pool_;
    info.descriptorSetCount = 1;
    info.pSetLayouts = &layout;
    VkDescriptorSet set = VK_NULL_HANDLE;
    return vk_.vkAllocateDescriptorSets(context_.device, &info, &set) == VK_SUCCESS ? set : VK_NULL_HANDLE;
}

bool VulkanFrameGen::setUpSets() {
    const VkDevice device = context_.device;
    // The constants never change: one block for each level and each set of flags
    VkPhysicalDeviceProperties properties {};
    vk_.vkGetPhysicalDeviceProperties(context_.physical, &properties);
    const uint32_t alignment = std::max<uint32_t>(
            static_cast<uint32_t>(properties.limits.minUniformBufferOffsetAlignment), 16);
    constantStride_ = (16 + alignment - 1) / alignment * alignment;
    if (!makeBuffer(&constants_, VkDeviceSize(constantStride_) * kMips * 4, VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT)) return false;
    for (uint32_t level = 0; level < kMips; ++level) {
        for (uint32_t flags = 0; flags < 4; ++flags) {
            struct {
                float size[2];
                uint32_t level, flags;
            } block {{static_cast<float>(width_), static_cast<float>(height_)}, level, flags};
            memcpy(static_cast<char*>(constants_.mapped) + size_t(level * 4 + flags) * constantStride_, &block, sizeof(block));
        }
    }

    constexpr uint32_t kReads = kLumas * kSteps + 16;  // and a driver's answers
    const VkDescriptorPoolSize sizes[3] = {{VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, kReads * 4 + 4},
                                           {VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, kTargets},
                                           {VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER_DYNAMIC, 1}};
    VkDescriptorPoolCreateInfo pool {VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO};
    pool.maxSets = kReads + kTargets + 3;
    pool.poolSizeCount = 3;
    pool.pPoolSizes = sizes;
    if (vk_.vkCreateDescriptorPool(device, &pool, nullptr, &pool_) != VK_SUCCESS) return false;

    VkWriteDescriptorSet write {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
    write.descriptorCount = 1;
    for (size_t target = 0; target < kTargets; ++target) {
        if (!(writes_[target] = makeSet(writeLayout_))) return false;
        const VkDescriptorImageInfo image {VK_NULL_HANDLE, targets_[target].view, VK_IMAGE_LAYOUT_GENERAL};
        write.dstSet = writes_[target];
        write.descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
        write.pImageInfo = &image;
        vk_.vkUpdateDescriptorSets(device, 1, &write, 0, nullptr);
    }
    if (!(constantSet_ = makeSet(constantLayout_))) return false;
    const VkDescriptorBufferInfo constants {constants_.buffer, 0, 16};
    write.dstSet = constantSet_;
    write.descriptorType = VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER_DYNAMIC;
    write.pImageInfo = nullptr;
    write.pBufferInfo = &constants;
    vk_.vkUpdateDescriptorSets(device, 1, &write, 0, nullptr);

    // What each step reads, by the newest luma's place in the ring; the HUD, the filled vectors and
    // the motion of two pictures take turns with it. The order is the design's, as in step().
    for (int newest = 0; newest < kLumas; ++newest) {
        const auto luma = [&](int age) { return lumas_[size_t((newest + kLumas - age) % kLumas)].view; };
        const auto target = [&](int which) { return targets_[size_t(which)].view; };
        const int now = newest & 1, last = 1 - now;
        const VkImageView steps[kSteps][4] = {
                {luma(0), luma(1), target(kCoarseB), target(kFilled0 + last)},
                {luma(0), luma(1), target(kCoarseA), target(kFilled0 + last)},
                {luma(0), luma(1), target(kCoarseB), target(kFilled0 + last)},
                {luma(0), luma(1), target(kCoarseA), target(kFilled0 + last)},
                {luma(0), luma(1), target(kCoarseB), target(kFilled0 + last)},
                {luma(0), luma(1), luma(2), luma(3)},
                {target(kCells), target(kHud0 + last)},
                {target(kFound), target(kHud0 + now)},
                {target(kFound), target(kHud0 + now), target(kMiddle)},
                {luma(0), luma(1), target(kFilled0 + now)},
                {target(kErrors), target(kFilled0 + now), target(kFilled0 + last)},
                {target(kFilled0 + now), target(kGate), target(kMiddle)},
                {target(kErrors), target(kGate)}};
        for (size_t step = 0; step < kSteps; ++step) {
            VkDescriptorSet& set = reads_[size_t(newest)][step];
            if (!(set = makeSet(readLayout_))) return false;
            VkDescriptorImageInfo images[4] {};
            uint32_t count = 0;
            for (; count < 4 && steps[step][count]; ++count) {
                images[count] = {sampler_, steps[step][count], VK_IMAGE_LAYOUT_GENERAL};
            }
            VkWriteDescriptorSet read {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
            read.dstSet = set;
            read.descriptorCount = count;
            read.descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
            read.pImageInfo = images;
            vk_.vkUpdateDescriptorSets(device, 1, &read, 0, nullptr);
        }
    }

    // For the renderer's draws: the motion and the HUD of either turn
    VkDescriptorSetLayoutBinding bindings[2] {};
    for (uint32_t i = 0; i < 2; ++i) {
        bindings[i] = {i, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, nullptr};
    }
    VkDescriptorSetLayoutCreateInfo layout {VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
    layout.bindingCount = 2;
    layout.pBindings = bindings;
    if (vk_.vkCreateDescriptorSetLayout(device, &layout, nullptr, &drawLayout_) != VK_SUCCESS) return false;
    for (size_t turn = 0; turn < 2; ++turn) {
        if (!(drawSets_[turn] = makeSet(drawLayout_))) return false;
        const VkDescriptorImageInfo images[2] = {
                {sampler_, targets_[kMotion0 + turn].view, VK_IMAGE_LAYOUT_GENERAL},
                {sampler_, targets_[kHud0 + turn].view, VK_IMAGE_LAYOUT_GENERAL}};
        VkWriteDescriptorSet read {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
        read.dstSet = drawSets_[turn];
        read.descriptorCount = 2;
        read.descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
        read.pImageInfo = images;
        vk_.vkUpdateDescriptorSets(device, 1, &read, 0, nullptr);
    }
    return true;
}

bool VulkanFrameGen::setUp() {
    if (const char* missing = vk_.load(context_.lookUp, context_.instance, context_.device)) {
        FG_LOGW("Frame generation: no %s", missing);
        vk_ = {};
        return false;
    }
    vk_.vkGetPhysicalDeviceMemoryProperties(context_.physical, &memory_);
    uint32_t families = 0;
    vk_.vkGetPhysicalDeviceQueueFamilyProperties(context_.physical, &families, nullptr);
    std::vector<VkQueueFamilyProperties> family(families);
    vk_.vkGetPhysicalDeviceQueueFamilyProperties(context_.physical, &families, family.data());
    if (context_.queueFamily >= families || !(family[context_.queueFamily].queueFlags & VK_QUEUE_COMPUTE_BIT)) {
        FG_LOGW("Frame generation: the queue takes no compute work");
        return false;
    }
    const uint32_t tickBits = family[context_.queueFamily].timestampValidBits;
    VkPhysicalDeviceProperties properties {};
    vk_.vkGetPhysicalDeviceProperties(context_.physical, &properties);
    tickNs_ = tickBits ? properties.limits.timestampPeriod : 0.0f;
    tickMask_ = tickBits >= 64 ? ~0ull : (1ull << tickBits) - 1;

    if (!setUpPipelines() || !setUpImages() || !setUpSets()) return false;

    VkCommandPoolCreateInfo pool {VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO};
    pool.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT;
    pool.queueFamilyIndex = context_.queueFamily;
    if (vk_.vkCreateCommandPool(context_.device, &pool, nullptr, &commandPool_) != VK_SUCCESS) return false;
    VkCommandBuffer commands[kJobs] {};
    VkCommandBufferAllocateInfo allocate {VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO};
    allocate.commandPool = commandPool_;
    allocate.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
    allocate.commandBufferCount = kJobs;
    if (vk_.vkAllocateCommandBuffers(context_.device, &allocate, commands) != VK_SUCCESS) return false;
    for (size_t i = 0; i < kJobs; ++i) {
        jobs_[i].commands = commands[i];
        const VkFenceCreateInfo fence {VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
        if (vk_.vkCreateFence(context_.device, &fence, nullptr, &jobs_[i].fence) != VK_SUCCESS ||
                !makeBuffer(&jobs_[i].answer, 8, VK_BUFFER_USAGE_TRANSFER_DST_BIT)) {
            return false;
        }
    }
    VkQueryPoolCreateInfo queries {VK_STRUCTURE_TYPE_QUERY_POOL_CREATE_INFO};
    queries.queryType = VK_QUERY_TYPE_TIMESTAMP;
    queries.queryCount = (kJobs + kFills) * 2;
    if (tickNs_ > 0 && vk_.vkCreateQueryPool(context_.device, &queries, nullptr, &queries_) != VK_SUCCESS) return false;
    if (!queries_) {
        const VkFenceCreateInfo passed {VK_STRUCTURE_TYPE_FENCE_CREATE_INFO, nullptr, VK_FENCE_CREATE_SIGNALED_BIT};
        if (vk_.vkCreateFence(context_.device, &passed, nullptr, &front_) != VK_SUCCESS) return false;
        timer_ = std::make_unique<WorkTimer>();
    }

    // Every image stays in the general layout; the first picture's draws read some before any pass
    // wrote them
    VkCommandBuffer first = jobs_[0].commands;
    const VkCommandBufferBeginInfo begin {VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
    vk_.vkBeginCommandBuffer(first, &begin);
    std::vector<VkImageMemoryBarrier> barriers;
    const auto general = [&](const Image& image) {
        VkImageMemoryBarrier barrier {VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER};
        barrier.dstAccessMask = VK_ACCESS_SHADER_READ_BIT | VK_ACCESS_SHADER_WRITE_BIT;
        barrier.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
        barrier.newLayout = VK_IMAGE_LAYOUT_GENERAL;
        barrier.srcQueueFamilyIndex = barrier.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
        barrier.image = image.image;
        barrier.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, VK_REMAINING_MIP_LEVELS, 0, 1};
        barriers.push_back(barrier);
    };
    for (const Image& image : lumas_) general(image);
    for (const Image& image : targets_) general(image);
    vk_.vkCmdPipelineBarrier(first, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, 0, 0, nullptr,
                             0, nullptr, static_cast<uint32_t>(barriers.size()), barriers.data());
    return vk_.vkEndCommandBuffer(first) == VK_SUCCESS && runNow(first, jobs_[0].fence);
}

// The thread's own work, before on(): submits and waits.
bool VulkanFrameGen::runNow(VkCommandBuffer commands, VkFence fence) {
    // A picture's work leaves its fence signalled
    if (stops() || vk_.vkResetFences(context_.device, 1, &fence) != VK_SUCCESS) return false;
    VkSubmitInfo submit {VK_STRUCTURE_TYPE_SUBMIT_INFO};
    submit.commandBufferCount = 1;
    submit.pCommandBuffers = &commands;
    {
        std::lock_guard<std::mutex> lock(*context_.queueMutex);
        if (vk_.vkQueueSubmit(context_.queue, 1, &submit, fence) != VK_SUCCESS) return false;
    }
    unfinished_ = vk_.vkWaitForFences(context_.device, 1, &fence, VK_TRUE, kWaitNs) != VK_SUCCESS;
    return !unfinished_;
}

// The pipeline that draws the luma from pictures sampled through `layout`.
bool VulkanFrameGen::lumaPipeline(VkDescriptorSetLayout layout) {
    if (lumaPipeline_ && lumaSource_ == layout) return true;
    dropLuma();
    const VkDevice device = context_.device;
    const VkPushConstantRange range {VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0, kLumaPushBytes};
    VkPipelineLayoutCreateInfo layoutInfo {VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    layoutInfo.setLayoutCount = 1;
    layoutInfo.pSetLayouts = &layout;
    layoutInfo.pushConstantRangeCount = 1;
    layoutInfo.pPushConstantRanges = &range;
    if (vk_.vkCreatePipelineLayout(device, &layoutInfo, nullptr, &lumaLayout_) != VK_SUCCESS) return false;
    lumaSource_ = layout;

    VkPipelineShaderStageCreateInfo stages[2] {};
    VkShaderModuleCreateInfo module {VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
    for (int i = 0; i < 2; ++i) {
        module.codeSize = i == 0 ? sizeof(kLumaVertSpv) : sizeof(kLumaFragSpv);
        module.pCode = i == 0 ? kLumaVertSpv : kLumaFragSpv;
        stages[i].sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
        stages[i].stage = i == 0 ? VK_SHADER_STAGE_VERTEX_BIT : VK_SHADER_STAGE_FRAGMENT_BIT;
        stages[i].pName = "main";
        if (vk_.vkCreateShaderModule(device, &module, nullptr, &stages[i].module) != VK_SUCCESS) {
            if (i == 1) vk_.vkDestroyShaderModule(device, stages[0].module, nullptr);
            return false;
        }
    }
    const VkPipelineVertexInputStateCreateInfo vertices {VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO};
    VkPipelineInputAssemblyStateCreateInfo assembly {VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO};
    assembly.topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST;
    const VkViewport viewport {0, 0, static_cast<float>(width_), static_cast<float>(height_), 0, 1};
    const VkRect2D scissor {{0, 0}, {width_, height_}};
    VkPipelineViewportStateCreateInfo view {VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO};
    view.viewportCount = 1;
    view.pViewports = &viewport;
    view.scissorCount = 1;
    view.pScissors = &scissor;
    VkPipelineRasterizationStateCreateInfo raster {VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO};
    raster.polygonMode = VK_POLYGON_MODE_FILL;
    raster.cullMode = VK_CULL_MODE_NONE;
    raster.lineWidth = 1.0f;
    VkPipelineMultisampleStateCreateInfo samples {VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO};
    samples.rasterizationSamples = VK_SAMPLE_COUNT_1_BIT;
    VkPipelineColorBlendAttachmentState red {};
    red.colorWriteMask = VK_COLOR_COMPONENT_R_BIT;
    VkPipelineColorBlendStateCreateInfo blend {VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO};
    blend.attachmentCount = 1;
    blend.pAttachments = &red;
    VkGraphicsPipelineCreateInfo pipeline {VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO};
    pipeline.stageCount = 2;
    pipeline.pStages = stages;
    pipeline.pVertexInputState = &vertices;
    pipeline.pInputAssemblyState = &assembly;
    pipeline.pViewportState = &view;
    pipeline.pRasterizationState = &raster;
    pipeline.pMultisampleState = &samples;
    pipeline.pColorBlendState = &blend;
    pipeline.layout = lumaLayout_;
    pipeline.renderPass = lumaPass_;
    const VkResult made = vk_.vkCreateGraphicsPipelines(device, VK_NULL_HANDLE, 1, &pipeline, nullptr, &lumaPipeline_);
    for (const VkPipelineShaderStageCreateInfo& stage : stages) vk_.vkDestroyShaderModule(device, stage.module, nullptr);
    return made == VK_SUCCESS;
}

void VulkanFrameGen::forgetSource() {
    std::lock_guard<std::mutex> lock(sourceMutex_);
    source_ = VK_NULL_HANDLE;
    dropLuma();
}

void VulkanFrameGen::dropLuma() {
    if (lumaPipeline_) vk_.vkDestroyPipeline(context_.device, lumaPipeline_, nullptr);
    if (lumaLayout_) vk_.vkDestroyPipelineLayout(context_.device, lumaLayout_, nullptr);
    lumaPipeline_ = VK_NULL_HANDLE;
    lumaLayout_ = VK_NULL_HANDLE;
    lumaSource_ = VK_NULL_HANDLE;
}

// A hardware buffer's image; what is made stays in `image` for destroy(), also on failure.
bool VulkanFrameGen::importImage(Image* image, AHardwareBuffer* buffer, VkFormat format, uint32_t width, uint32_t height,
                                 VkImageUsageFlags usage) {
    image->width = width;
    image->height = height;
    VkAndroidHardwareBufferPropertiesANDROID properties {VK_STRUCTURE_TYPE_ANDROID_HARDWARE_BUFFER_PROPERTIES_ANDROID};
    if (!vk_.vkGetAndroidHardwareBufferPropertiesANDROID ||
            vk_.vkGetAndroidHardwareBufferPropertiesANDROID(context_.device, buffer, &properties) != VK_SUCCESS ||
            properties.memoryTypeBits == 0) {
        return false;
    }
    VkExternalMemoryImageCreateInfo external {VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_IMAGE_CREATE_INFO};
    external.handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_ANDROID_HARDWARE_BUFFER_BIT_ANDROID;
    VkImageCreateInfo info {VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
    info.pNext = &external;
    info.imageType = VK_IMAGE_TYPE_2D;
    info.format = format;
    info.extent = {width, height, 1};
    info.mipLevels = 1;
    info.arrayLayers = 1;
    info.samples = VK_SAMPLE_COUNT_1_BIT;
    info.tiling = VK_IMAGE_TILING_OPTIMAL;
    info.usage = usage;
    info.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
    if (vk_.vkCreateImage(context_.device, &info, nullptr, &image->image) != VK_SUCCESS) return false;
    VkImportAndroidHardwareBufferInfoANDROID from {VK_STRUCTURE_TYPE_IMPORT_ANDROID_HARDWARE_BUFFER_INFO_ANDROID};
    from.buffer = buffer;
    VkMemoryDedicatedAllocateInfo dedicated {VK_STRUCTURE_TYPE_MEMORY_DEDICATED_ALLOCATE_INFO};
    dedicated.pNext = &from;
    dedicated.image = image->image;
    VkMemoryAllocateInfo allocate {VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
    allocate.pNext = &dedicated;
    allocate.allocationSize = properties.allocationSize;
    allocate.memoryTypeIndex = static_cast<uint32_t>(__builtin_ctz(properties.memoryTypeBits));
    return vk_.vkAllocateMemory(context_.device, &allocate, nullptr, &image->memory) == VK_SUCCESS &&
           vk_.vkBindImageMemory(context_.device, image->image, image->memory, 0) == VK_SUCCESS;
}

// A driver's answer as an image to read, kept while the search is.
VulkanFrameGen::Answer* VulkanFrameGen::import(AHardwareBuffer* buffer) {
    const auto known = answers_.find(buffer);
    if (known != answers_.end()) return &known->second;
    // A driver's search keeps to the few buffers it made
    if (answers_.size() >= 8) return nullptr;
    Answer answer;
    bool made = importImage(&answer.image, buffer, kVectorFormat, columns_, rows_, VK_IMAGE_USAGE_SAMPLED_BIT);
    if (made) {
        VkImageViewCreateInfo view {VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
        view.image = answer.image.image;
        view.viewType = VK_IMAGE_VIEW_TYPE_2D;
        view.format = kVectorFormat;
        view.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        made = vk_.vkCreateImageView(context_.device, &view, nullptr, &answer.image.view) == VK_SUCCESS &&
               (answer.set = makeSet(readLayout_)) != VK_NULL_HANDLE;
    }
    if (!made) {
        destroy(&answer.image);
        return nullptr;
    }
    const VkDescriptorImageInfo image {sampler_, answer.image.view, VK_IMAGE_LAYOUT_GENERAL};
    VkWriteDescriptorSet write {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
    write.dstSet = answer.set;
    write.descriptorCount = 1;
    write.descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
    write.pImageInfo = &image;
    vk_.vkUpdateDescriptorSets(context_.device, 1, &write, 0, nullptr);
    return &answers_.emplace(buffer, answer).first->second;
}

// The buffers a driver's search gets the luma in, half the searched size: that is what it compares.
bool VulkanFrameGen::setUpShared() {
    for (Shared& shared : shared_) {
        shared.buffer = drawnPicture(width_ / 2, height_ / 2);
        if (!shared.buffer || !importImage(&shared.image, shared.buffer.get(), VK_FORMAT_R8G8B8A8_UNORM, width_ / 2,
                                           height_ / 2, VK_IMAGE_USAGE_TRANSFER_DST_BIT)) {
            return false;
        }
    }
    return true;
}

void VulkanFrameGen::dropShared() {
    for (Shared& shared : shared_) {
        destroy(&shared.image);
        shared = {};
    }
}

// The test pictures in the first two of them, the way a stream's come there.
bool VulkanFrameGen::shareTestPictures(const TestPictures& pictures) {
    if (!setUpShared()) return false;
    const VkCommandBuffer commands = jobs_[0].commands;
    const VkCommandBufferBeginInfo begin {VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
    vk_.vkBeginCommandBuffer(commands, &begin);
    Buffer upload;
    bool works = drawTestPictures(commands, pictures, &upload);
    for (int i = 0; works && i < 2; ++i) share(commands, i, shared_[size_t(i)]);
    works = vk_.vkEndCommandBuffer(commands) == VK_SUCCESS && works && runNow(commands, jobs_[0].fence);
    discard(&upload);
    return works;
}

// Ends `commands` with a copy of the vectors found and brings them here.
bool VulkanFrameGen::readFound(VkCommandBuffer commands, VkFence fence, const Buffer& back, std::vector<float>* vectors) {
    barrier(commands, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, VK_ACCESS_SHADER_WRITE_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT,
            VK_ACCESS_TRANSFER_READ_BIT);
    VkBufferImageCopy copy {};
    copy.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
    copy.imageExtent = {columns_, rows_, 1};
    vk_.vkCmdCopyImageToBuffer(commands, targets_[kFound].image, VK_IMAGE_LAYOUT_GENERAL, back.buffer, 1, &copy);
    barrier(commands, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_ACCESS_TRANSFER_WRITE_BIT, VK_PIPELINE_STAGE_HOST_BIT,
            VK_ACCESS_HOST_READ_BIT);
    if (vk_.vkEndCommandBuffer(commands) != VK_SUCCESS || !runNow(commands, fence)) return false;
    const uint16_t* halves = static_cast<const uint16_t*>(back.mapped);
    vectors->resize(size_t(columns_) * rows_ * 2);
    for (size_t i = 0; i < vectors->size(); ++i) (*vectors)[i] = halfToFloat(halves[i / 2 * 4 + i % 2]);
    return true;
}

// The GPU time of what follows every search: the shared check.
int64_t VulkanFrameGen::timeCheck() {
    const VkCommandBuffer commands = jobs_[0].commands;
    std::vector<int64_t> times;
    for (int round = 0; round < kTestRounds; ++round) {
        const VkCommandBufferBeginInfo begin {VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
        vk_.vkBeginCommandBuffer(commands, &begin);
        if (queries_) vk_.vkCmdResetQueryPool(commands, queries_, 0, 2);
        stamp(commands, 0);
        for (int i = kCellsStep; i < kSteps; ++i) step(commands, 1, i, 0);
        stamp(commands, 1);
        const int64_t before = nowNs();
        if (vk_.vkEndCommandBuffer(commands) != VK_SUCCESS || !runNow(commands, jobs_[0].fence)) return 0;
        const int64_t gpu = stamped(0);
        if (round >= kTestRounds / 2) times.push_back(gpu >= 0 ? gpu : nowNs() - before);
    }
    return middleOf(times);
}

// The two test pictures as the first two lumas. `upload` is the caller's until the GPU is done.
bool VulkanFrameGen::drawTestPictures(VkCommandBuffer commands, const TestPictures& pictures, Buffer* upload) {
    const VkDeviceSize picture = VkDeviceSize(width_) * height_;
    if (!makeBuffer(upload, picture * 2, VK_BUFFER_USAGE_TRANSFER_SRC_BIT)) return false;
    memcpy(upload->mapped, pictures.previous.data(), size_t(picture));
    memcpy(static_cast<char*>(upload->mapped) + picture, pictures.newest.data(), size_t(picture));
    VkBufferImageCopy copies[2] {};
    for (int i = 0; i < 2; ++i) {
        copies[i].bufferOffset = picture * VkDeviceSize(i);
        copies[i].imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
        copies[i].imageExtent = {width_, height_, 1};
        vk_.vkCmdCopyBufferToImage(commands, upload->buffer, lumas_[size_t(i)].image, VK_IMAGE_LAYOUT_GENERAL, 1, &copies[i]);
    }
    barrier(commands, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_ACCESS_TRANSFER_WRITE_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT,
            VK_ACCESS_TRANSFER_READ_BIT);
    makeMips(commands, 0);
    makeMips(commands, 1);
    return true;
}

FrameGenTrial VulkanFrameGen::tryShader(const TestPictures& pictures, int64_t timeNs) {
    FrameGenTrial trial {FRAME_GEN_SEARCH_SHADER, 0.0f, 0};
    Buffer upload, back;
    std::vector<int64_t> times;
    std::vector<float> vectors;
    const VkCommandBuffer commands = jobs_[0].commands;
    const VkFence fence = jobs_[0].fence;
    const VkCommandBufferBeginInfo begin {VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
    bool works = makeBuffer(&back, VkDeviceSize(columns_) * rows_ * 8, VK_BUFFER_USAGE_TRANSFER_DST_BIT);
    if (works) {
        vk_.vkBeginCommandBuffer(commands, &begin);
        works = drawTestPictures(commands, pictures, &upload);
        works = vk_.vkEndCommandBuffer(commands) == VK_SUCCESS && works && runNow(commands, fence);
    }
    // Far too slow is told by two rounds
    int rounds = kTestRounds;
    for (int round = 0; works && !quit_ && round < rounds; ++round) {
        // The stream's pictures go between the rounds
        if (round > 0) usleep(4'000);
        vk_.vkBeginCommandBuffer(commands, &begin);
        if (queries_) vk_.vkCmdResetQueryPool(commands, queries_, 0, 2);
        stamp(commands, 0);
        for (int i = 0; i < kCellsStep; ++i) step(commands, 1, i, 0);
        stamp(commands, 1);
        const int64_t before = nowNs();
        works = round + 1 < rounds ? vk_.vkEndCommandBuffer(commands) == VK_SUCCESS && runNow(commands, fence)
                                        : readFound(commands, fence, back, &vectors);
        const int64_t gpu = stamped(0);
        const int64_t took = gpu >= 0 ? gpu : nowNs() - before;
        if (round == 0 && took > timeNs) rounds = 2;
        // The first rounds find the GPU asleep
        if (round >= rounds / 2) times.push_back(took);
    }
    works = works && !quit_ && !vectors.empty();
    discard(&upload);
    discard(&back);
    if (works) {
        trial.right = scoreTiled(api_, vectors, pictures);
        trial.took_ns = middleOf(times) + timeCheck();
    }
    FG_LOGI("Frame generation: %s at %ux%u: %.1f %% right, %.2f ms with the check%s", api_->search_name(trial.search), width_, height_,
            double(trial.right) * 100, double(trial.took_ns) / 1e6, works ? "" : " (failed)");
    return trial;
}

FrameGenTrial VulkanFrameGen::tryQualcomm(const TestPictures& pictures) {
    FrameGenTrial trial {FRAME_GEN_SEARCH_QUALCOMM, 0.0f, 0};
    const char* name = api_->search_name(trial.search);
    std::string why;
    const bool drawn = buffers_ == Buffers::Drawn;
    qualcomm_ = QcomMotion::create(width_, height_, drawn ? PictureKind::Luma : PictureKind::Decoded, &why);
    std::shared_ptr<AHardwareBuffer> buffers[2];
    if (qualcomm_ && drawn) {
        if (shareTestPictures(pictures)) {
            buffers[0] = shared_[0].buffer;
            buffers[1] = shared_[1].buffer;
        }
    } else if (qualcomm_) {
        buffers[0] = decodedPicture(pictures.previous, width_, height_);
        buffers[1] = decodedPicture(pictures.newest, width_, height_);
    }
    if (!buffers[0] || !buffers[1]) {
        FG_LOGI("Frame generation: %s: not there (%s)", name, qualcomm_ ? "no buffers for its pictures" : why.c_str());
        qualcomm_.reset();
        return trial;
    }
    std::vector<int64_t> times;
    SearchAnswer answer;
    int64_t id = 0;
    bool works = true;
    for (int round = 0; works && round < kTestRounds; ++round) {
        for (const std::shared_ptr<AHardwareBuffer>& buffer : buffers) {
            SearchPicture picture;
            picture.buffer = buffer.get();
            picture.keep = buffer;
            picture.id = --id;  // apart from the pictures' own
            qualcomm_->push(picture);
            const int64_t before = nowNs();
            // The first picture alone has no answer
            while (id != -1 && !(qualcomm_->latest(&answer) && answer.newestId == id) && works) {
                usleep(300);
                works = nowNs() - before < 300'000'000 && !quit_ && qualcomm_->failure().empty();
            }
            if (id == -1) usleep(20'000);
            if (id != -1 && round >= kTestRounds / 2) times.push_back(answer.tookNs);
        }
    }
    Buffer back;
    std::vector<float> vectors;
    Answer* imported = works ? import(answer.buffer) : nullptr;
    works = imported && makeBuffer(&back, VkDeviceSize(columns_) * rows_ * 8, VK_BUFFER_USAGE_TRANSFER_DST_BIT);
    if (works) {
        const VkCommandBufferBeginInfo begin {VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
        vk_.vkBeginCommandBuffer(jobs_[0].commands, &begin);
        take(jobs_[0].commands, answer, imported);
        works = readFound(jobs_[0].commands, jobs_[0].fence, back, &vectors);
    }
    discard(&back);
    if (works) {
        trial.right = scoreTiled(api_, vectors, pictures);
        trial.took_ns = middleOf(times) + timeCheck();
    }
    why = qualcomm_->failure();
    FG_LOGI("Frame generation: %s at %ux%u: %.1f %% right, %.2f ms with the check%s%s", name, width_, height_,
            double(trial.right) * 100, double(trial.took_ns) / 1e6, works ? "" : " (failed) ", why.c_str());
    if (!works && !unfinished_) qualcomm_.reset();
    return trial;
}

#ifdef FRAME_GEN_DEVICE_TEST
// Each step's own GPU time, the luma's last; the pictures are whatever the images hold.
void VulkanFrameGen::timeSteps(const VulkanPicture& picture, double ms[kSteps + 1]) {
    const VkCommandBuffer commands = jobs_[0].commands;
    if (!lumaPipeline(picture.layout)) return;
    for (int which = 0; which <= kSteps; ++which) {
        std::vector<int64_t> times;
        for (int round = 0; round < 24; ++round) {
            const VkCommandBufferBeginInfo begin {VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
            vk_.vkBeginCommandBuffer(commands, &begin);
            vk_.vkCmdResetQueryPool(commands, queries_, 0, 2);
            stamp(commands, 0);
            if (which == kSteps) drawLuma(commands, picture, 0); else step(commands, 1, which, 1);
            stamp(commands, 1);
            vk_.vkEndCommandBuffer(commands);
            if (!runNow(commands, jobs_[0].fence)) return;
            if (round >= 8) times.push_back(stamped(0));
        }
        ms[which] = double(middleOf(times)) / 1e6;
    }
}

bool VulkanFrameGen::readMotion(VkCommandBuffer commands, VkQueue, VkFence fence, std::vector<uint16_t>* halves) {
    const Image& still = targets_[size_t(kHud0 + (newest_.ring & 1))];
    const size_t blocks = size_t(columns_) * rows_, cells = size_t(still.width) * still.height;
    Buffer back;
    if (!makeBuffer(&back, (blocks + cells) * 8, VK_BUFFER_USAGE_TRANSFER_DST_BIT)) return false;
    const VkCommandBufferBeginInfo begin {VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
    vk_.vkBeginCommandBuffer(commands, &begin);
    barrier(commands, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, VK_ACCESS_SHADER_WRITE_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT,
            VK_ACCESS_TRANSFER_READ_BIT);
    VkBufferImageCopy copy {};
    copy.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
    copy.imageExtent = {columns_, rows_, 1};
    vk_.vkCmdCopyImageToBuffer(commands, targets_[size_t(kMotion0 + (newest_.ring & 1))].image, VK_IMAGE_LAYOUT_GENERAL, back.buffer, 1, &copy);
    copy.bufferOffset = blocks * 8;
    copy.imageExtent = {still.width, still.height, 1};
    vk_.vkCmdCopyImageToBuffer(commands, still.image, VK_IMAGE_LAYOUT_GENERAL, back.buffer, 1, &copy);
    const bool works = vk_.vkEndCommandBuffer(commands) == VK_SUCCESS && runNow(commands, fence);
    if (works) {
        halves->resize((blocks + cells) * 4);
        memcpy(halves->data(), back.mapped, halves->size() * 2);
    }
    discard(&back);
    return works;
}
#endif

}  // namespace framegen
