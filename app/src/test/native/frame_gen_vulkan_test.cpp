// Frame generation's Vulkan side (jni/frame_gen/vulkan_frame_gen*.cpp) on a fake GPU that only keeps time:
// nothing goes while the queue may still use it, and work that takes too long is noticed on a queue without
// time stamps too. Its shaders and pictures are the device test's (jni/frame_gen/tests).
#include "../../main/jni/frame_gen/vulkan_frame_gen.h"

#include <algorithm>
#include <chrono>
#include <condition_variable>
#include <cstdlib>
#include <cstring>
#include <map>
#include <string>

namespace {

using Clock = std::chrono::steady_clock;
using std::chrono::milliseconds;

void check(bool right, const char* what, int line) {
    if (right) return;
    fprintf(stderr, "frame_gen_vulkan_test.cpp:%d: %s\n", line, what);
    exit(1);
}
#define CHECK(what) check(what, #what, __LINE__)

constexpr uint32_t kWidth = 1280, kHeight = 720;

// One queue: what it is given is done in turn, each after its own time.
struct Gpu {
    std::mutex mutex;
    uint64_t handles = 0x1000;
    Clock::time_point doneAt;              // with all of it
    std::map<uint64_t, Clock::time_point> fences;  // when each is signalled; max() for never
    std::atomic<int> workMs {1};           // of what comes with commands at the largest size, 1 below it
    std::atomic<uint32_t> searched {0};    // the width of the size in use
    int freedInUse = 0, lost = 0;
    std::map<uint64_t, std::vector<char>> memory;
} gpu;

template <typename T> T handle(uint64_t value) { return reinterpret_cast<T>(uintptr_t(value)); }
template <typename T> uint64_t number(T value) { return uint64_t(reinterpret_cast<uintptr_t>(value)); }

template <typename T> VkResult make(T* out) {
    std::lock_guard<std::mutex> lock(gpu.mutex);
    *out = handle<T>(gpu.handles += 16);
    return VK_SUCCESS;
}

// Anything the GPU's work may read goes
void gone() {
    std::lock_guard<std::mutex> lock(gpu.mutex);
    if (Clock::now() < gpu.doneAt) ++gpu.freedInUse;
}

void give(milliseconds takes, VkFence fence) {
    std::lock_guard<std::mutex> lock(gpu.mutex);
    gpu.doneAt = std::max(gpu.doneAt, Clock::now()) + takes;
    if (!fence) return;
    // Given again while it is signalled or still to come, a wait for it says nothing
    if (gpu.fences[number(fence)] != Clock::time_point::max()) ++gpu.lost;
    gpu.fences[number(fence)] = gpu.doneAt;
}

VkResult fenceStatus(VkDevice, VkFence fence) {
    std::lock_guard<std::mutex> lock(gpu.mutex);
    return Clock::now() >= gpu.fences.at(number(fence)) ? VK_SUCCESS : VK_NOT_READY;
}

// The functions that do something, by name; the rest succeed or do nothing.
#define FAKE(name) if (strcmp(asked, #name) == 0) return reinterpret_cast<PFN_vkVoidFunction>(+static_cast<PFN_##name>
#define MAKES(name, Info, T) FAKE(name)([](VkDevice, const Info*, const VkAllocationCallbacks*, T* out) { return make(out); }))
#define FREES(name, T) FAKE(name)([](VkDevice, T, const VkAllocationCallbacks*) { gone(); }))

PFN_vkVoidFunction deviceFunction(VkDevice, const char* asked) {
    MAKES(vkCreateBuffer, VkBufferCreateInfo, VkBuffer);
    MAKES(vkCreateCommandPool, VkCommandPoolCreateInfo, VkCommandPool);
    MAKES(vkCreateDescriptorPool, VkDescriptorPoolCreateInfo, VkDescriptorPool);
    MAKES(vkCreateDescriptorSetLayout, VkDescriptorSetLayoutCreateInfo, VkDescriptorSetLayout);
    MAKES(vkCreateFramebuffer, VkFramebufferCreateInfo, VkFramebuffer);
    MAKES(vkCreateImageView, VkImageViewCreateInfo, VkImageView);
    MAKES(vkCreatePipelineLayout, VkPipelineLayoutCreateInfo, VkPipelineLayout);
    MAKES(vkCreateQueryPool, VkQueryPoolCreateInfo, VkQueryPool);
    MAKES(vkCreateRenderPass, VkRenderPassCreateInfo, VkRenderPass);
    MAKES(vkCreateSampler, VkSamplerCreateInfo, VkSampler);
    MAKES(vkCreateShaderModule, VkShaderModuleCreateInfo, VkShaderModule);
    FREES(vkDestroyBuffer, VkBuffer);
    FREES(vkDestroyCommandPool, VkCommandPool);
    FREES(vkDestroyDescriptorPool, VkDescriptorPool);
    FREES(vkDestroyFramebuffer, VkFramebuffer);
    FREES(vkDestroyImage, VkImage);
    FREES(vkDestroyImageView, VkImageView);
    FREES(vkDestroyPipeline, VkPipeline);
    FREES(vkDestroyQueryPool, VkQueryPool);
    FREES(vkDestroyRenderPass, VkRenderPass);
    FREES(vkDestroySampler, VkSampler);
    FREES(vkFreeMemory, VkDeviceMemory);
    // Only read while commands are recorded or pipelines made
    for (const char* harmless : {"vkDestroyShaderModule", "vkDestroyDescriptorSetLayout", "vkDestroyPipelineLayout"}) {
        if (strcmp(asked, harmless) == 0) {
            return reinterpret_cast<PFN_vkVoidFunction>(+[](VkDevice, VkImage, const VkAllocationCallbacks*) {});
        }
    }
    FAKE(vkCreateImage)([](VkDevice, const VkImageCreateInfo* info, const VkAllocationCallbacks*, VkImage* out) {
        if (info->mipLevels > 1) gpu.searched = info->extent.width;  // a luma
        return make(out);
    }));
    FAKE(vkCreateFence)([](VkDevice, const VkFenceCreateInfo* info, const VkAllocationCallbacks*, VkFence* out) {
        make(out);
        std::lock_guard<std::mutex> lock(gpu.mutex);
        gpu.fences[number(*out)] = info->flags & VK_FENCE_CREATE_SIGNALED_BIT ? Clock::now() : Clock::time_point::max();
        return VK_SUCCESS;
    }));
    FAKE(vkDestroyFence)([](VkDevice, VkFence fence, const VkAllocationCallbacks*) {
        std::lock_guard<std::mutex> lock(gpu.mutex);
        const Clock::time_point at = gpu.fences.at(number(fence));
        if (at != Clock::time_point::max() && Clock::now() < at) ++gpu.freedInUse;
        gpu.fences.erase(number(fence));
    }));
    FAKE(vkResetFences)([](VkDevice, uint32_t, const VkFence* fence) {
        std::lock_guard<std::mutex> lock(gpu.mutex);
        gpu.fences.at(number(*fence)) = Clock::time_point::max();
        return VK_SUCCESS;
    }));
    FAKE(vkGetFenceStatus)(fenceStatus));
    FAKE(vkWaitForFences)([](VkDevice device, uint32_t, const VkFence* fence, VkBool32, uint64_t ns) {
        const auto until = Clock::now() + std::chrono::nanoseconds(ns);
        while (fenceStatus(device, *fence) != VK_SUCCESS) {
            if (Clock::now() >= until) return VK_TIMEOUT;
            std::this_thread::sleep_for(std::chrono::microseconds(100));
        }
        return VK_SUCCESS;
    }));
    FAKE(vkQueueSubmit)([](VkQueue, uint32_t count, const VkSubmitInfo*, VkFence fence) {
        give(count == 0 ? milliseconds(0) : milliseconds(gpu.searched == kWidth ? gpu.workMs.load() : 1), fence);
        return VK_SUCCESS;
    }));
    FAKE(vkAllocateMemory)([](VkDevice, const VkMemoryAllocateInfo* info, const VkAllocationCallbacks*, VkDeviceMemory* out) {
        make(out);
        std::lock_guard<std::mutex> lock(gpu.mutex);
        gpu.memory[number(*out)].resize(size_t(info->allocationSize));
        return VK_SUCCESS;
    }));
    FAKE(vkMapMemory)([](VkDevice, VkDeviceMemory from, VkDeviceSize, VkDeviceSize, VkMemoryMapFlags, void** out) {
        std::lock_guard<std::mutex> lock(gpu.mutex);
        *out = gpu.memory.at(number(from)).data();
        return VK_SUCCESS;
    }));
    // Large enough for every buffer here; the pictures' are never looked at
    FAKE(vkGetBufferMemoryRequirements)([](VkDevice, VkBuffer, VkMemoryRequirements* out) { *out = {1 << 21, 16, 1}; }));
    FAKE(vkGetImageMemoryRequirements)([](VkDevice, VkImage, VkMemoryRequirements* out) { *out = {16, 16, 1}; }));
    FAKE(vkAllocateCommandBuffers)([](VkDevice, const VkCommandBufferAllocateInfo* info, VkCommandBuffer* out) {
        for (uint32_t i = 0; i < info->commandBufferCount; ++i) make(&out[i]);
        return VK_SUCCESS;
    }));
    FAKE(vkAllocateDescriptorSets)([](VkDevice, const VkDescriptorSetAllocateInfo*, VkDescriptorSet* out) { return make(out); }));
    FAKE(vkCreateComputePipelines)([](VkDevice, VkPipelineCache, uint32_t, const VkComputePipelineCreateInfo*,
                                      const VkAllocationCallbacks*, VkPipeline* out) { return make(out); }));
    FAKE(vkCreateGraphicsPipelines)([](VkDevice, VkPipelineCache, uint32_t, const VkGraphicsPipelineCreateInfo*,
                                       const VkAllocationCallbacks*, VkPipeline* out) { return make(out); }));
    FAKE(vkGetQueryPoolResults)([](VkDevice, VkQueryPool, uint32_t, uint32_t, size_t bytes, void* out, VkDeviceSize,
                                   VkQueryResultFlags) {
        memset(out, 0, bytes);
        return VK_SUCCESS;
    }));
    FAKE(vkBeginCommandBuffer)([](VkCommandBuffer, const VkCommandBufferBeginInfo*) { return VK_SUCCESS; }));
    FAKE(vkEndCommandBuffer)([](VkCommandBuffer) { return VK_SUCCESS; }));
    FAKE(vkResetCommandBuffer)([](VkCommandBuffer, VkCommandBufferResetFlags) { return VK_SUCCESS; }));
    FAKE(vkBindBufferMemory)([](VkDevice, VkBuffer, VkDeviceMemory, VkDeviceSize) { return VK_SUCCESS; }));
    FAKE(vkBindImageMemory)([](VkDevice, VkImage, VkDeviceMemory, VkDeviceSize) { return VK_SUCCESS; }));
    FAKE(vkCmdBeginRenderPass)([](VkCommandBuffer, const VkRenderPassBeginInfo*, VkSubpassContents) {}));
    FAKE(vkCmdBindDescriptorSets)([](VkCommandBuffer, VkPipelineBindPoint, VkPipelineLayout, uint32_t, uint32_t,
                                     const VkDescriptorSet*, uint32_t, const uint32_t*) {}));
    FAKE(vkCmdBindPipeline)([](VkCommandBuffer, VkPipelineBindPoint, VkPipeline) {}));
    FAKE(vkCmdBlitImage)([](VkCommandBuffer, VkImage, VkImageLayout, VkImage, VkImageLayout, uint32_t, const VkImageBlit*,
                            VkFilter) {}));
    FAKE(vkCmdCopyBufferToImage)([](VkCommandBuffer, VkBuffer, VkImage, VkImageLayout, uint32_t, const VkBufferImageCopy*) {}));
    FAKE(vkCmdCopyImageToBuffer)([](VkCommandBuffer, VkImage, VkImageLayout, VkBuffer, uint32_t, const VkBufferImageCopy*) {}));
    FAKE(vkCmdDispatch)([](VkCommandBuffer, uint32_t, uint32_t, uint32_t) {}));
    FAKE(vkCmdDraw)([](VkCommandBuffer, uint32_t, uint32_t, uint32_t, uint32_t) {}));
    FAKE(vkCmdEndRenderPass)([](VkCommandBuffer) {}));
    FAKE(vkCmdPipelineBarrier)([](VkCommandBuffer, VkPipelineStageFlags, VkPipelineStageFlags, VkDependencyFlags, uint32_t,
                                  const VkMemoryBarrier*, uint32_t, const VkBufferMemoryBarrier*, uint32_t,
                                  const VkImageMemoryBarrier*) {}));
    FAKE(vkCmdPushConstants)([](VkCommandBuffer, VkPipelineLayout, VkShaderStageFlags, uint32_t, uint32_t, const void*) {}));
    FAKE(vkCmdResetQueryPool)([](VkCommandBuffer, VkQueryPool, uint32_t, uint32_t) {}));
    FAKE(vkCmdSetScissor)([](VkCommandBuffer, uint32_t, uint32_t, const VkRect2D*) {}));
    FAKE(vkCmdSetViewport)([](VkCommandBuffer, uint32_t, uint32_t, const VkViewport*) {}));
    FAKE(vkCmdWriteTimestamp)([](VkCommandBuffer, VkPipelineStageFlagBits, VkQueryPool, uint32_t) {}));
    FAKE(vkUpdateDescriptorSets)([](VkDevice, uint32_t, const VkWriteDescriptorSet*, uint32_t, const VkCopyDescriptorSet*) {}));
    return nullptr;  // vkGetAndroidHardwareBufferPropertiesANDROID, which a device may lack
}

PFN_vkVoidFunction instanceFunction(VkInstance, const char* asked) {
    FAKE(vkGetDeviceProcAddr)(deviceFunction));
    FAKE(vkGetPhysicalDeviceProperties)([](VkPhysicalDevice, VkPhysicalDeviceProperties* out) {
        *out = {};
        out->limits.timestampPeriod = 1.0f;
        out->limits.minUniformBufferOffsetAlignment = 64;
    }));
    FAKE(vkGetPhysicalDeviceMemoryProperties)([](VkPhysicalDevice, VkPhysicalDeviceMemoryProperties* out) {
        *out = {};
        out->memoryTypeCount = 1;
        out->memoryTypes[0].propertyFlags = VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT | VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT |
                                            VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
    }));
    FAKE(vkGetPhysicalDeviceQueueFamilyProperties)([](VkPhysicalDevice, uint32_t* count, VkQueueFamilyProperties* out) {
        *count = 1;
        if (out) *out = {VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT, 1, 0, {1, 1, 1}};
    }));
    return nullptr;
}

// The contract, as far as it is asked: every search is right, and fits in four fifths of the time.
FrameGenApi contract() {
    FrameGenApi api {};
    api.version = FRAME_GEN_API_VERSION;
    api.search_sizes = [](uint32_t, uint32_t, uint32_t* out, size_t) {
        const uint32_t sizes[4] = {kWidth, kHeight, 960, 540};
        memcpy(out, sizes, sizeof(sizes));
        return size_t(2);
    };
    api.choose = [](const FrameGenTrial* trials, size_t count, int64_t ns, int32_t) {
        for (size_t i = 0; i < count; ++i) {
            if (trials[i].right > 0.5f && trials[i].took_ns <= ns / 5 * 4) return trials[i].search;
        }
        return FRAME_GEN_SEARCH_NONE;
    };
    api.wants = [](int32_t, int32_t) { return 1; };
    api.search_name = [](int32_t) { return "the shader"; };
    api.is_new = [](float, float) { return 1; };
    api.repeats_new = []() -> FrameGenRepeats* { return nullptr; };
    api.repeats_free = [](FrameGenRepeats*) {};
    api.repeats_told = [](FrameGenRepeats*, uint32_t, int32_t) {};
    return api;
}

const FrameGenApi api = contract();
constexpr int64_t kTimeNs = 8'333'333;  // 60 fps on 120 Hz

struct Stream {
    std::mutex queue;
    framegen::FillSchedule schedule {&api};
    std::unique_ptr<framegen::VulkanFrameGen> gen;
    int64_t pictures = 0;
    std::shared_ptr<int> decoded = std::make_shared<int>(0);

    Stream() {
        framegen::VulkanContext context;
        context.lookUp = instanceFunction;
        context.device = handle<VkDevice>(1);
        context.queueMutex = &queue;
        gen = std::make_unique<framegen::VulkanFrameGen>(context, &api, kWidth, kHeight, framegen::Buffers::None);
        gen->begin(kTimeNs, VK_NULL_HANDLE, [](const framegen::DrawSource&) { return true; });
    }
    // The renderer waits for the GPU before it lets go of it
    ~Stream() {
        gen->stop();
        while (true) {
            {
                std::lock_guard<std::mutex> lock(gpu.mutex);
                if (Clock::now() >= gpu.doneAt) break;
            }
            std::this_thread::sleep_for(milliseconds(1));
        }
        gen.reset();
        CHECK(gpu.freedInUse == 0);
        CHECK(gpu.lost == 0);
        CHECK(decoded.use_count() == 1);
    }
    framegen::Status until(framegen::State state, milliseconds most) {
        const auto end = Clock::now() + most;
        while (gen->status().state != state && Clock::now() < end) std::this_thread::sleep_for(milliseconds(1));
        CHECK(gen->status().state == state);
        return gen->status();
    }
    void picture() {
        gen->collect(&schedule);
        framegen::VulkanPicture picture;
        picture.layout = handle<VkDescriptorSetLayout>(2);
        picture.width = kWidth;
        picture.height = kHeight;
        picture.searchTimeNs = kTimeNs;
        picture.decoded.id = ++pictures;
        picture.decoded.keep = decoded;
        gen->follow(kTimeNs);
        gen->picture(picture);
    }
    void play(milliseconds time) {
        for (const auto end = Clock::now() + time; Clock::now() < end;) {
            const auto next = Clock::now() + std::chrono::microseconds(16'667);
            picture();
            std::this_thread::sleep_until(next);
        }
    }
};

// The GPU stalls in the self-test: what it was given stays, and the stream goes on without.
void aStallInTheSelfTest() {
    gpu.workMs = 1500;
    Stream stream;
    CHECK(stream.until(framegen::State::Off, milliseconds(3000)).why == framegen::Off::TooSlow);
    CHECK(gpu.freedInUse == 0);
    // Another choice tries again, once the GPU is through
    gpu.workMs = 1;
    stream.gen->ask(FRAME_GEN_METHOD_OWN);
    stream.picture();
    stream.until(framegen::State::On, milliseconds(3000));
}

// The last draws of predicted pictures are still under way when another search is asked for.
void drawsUnderWayKeepWhatTheyRead() {
    gpu.workMs = 1;
    Stream stream;
    stream.until(framegen::State::On, milliseconds(3000));
    stream.play(milliseconds(100));
    give(milliseconds(600), VK_NULL_HANDLE);
    stream.gen->ask(FRAME_GEN_METHOD_OWN);
    stream.picture();
    stream.until(framegen::State::On, milliseconds(3000));
    CHECK(gpu.freedInUse == 0);
    // And far too long: off, with everything kept, the decoder's picture too while it may be read
    stream.play(milliseconds(100));
    give(milliseconds(1800), VK_NULL_HANDLE);
    stream.picture();
    stream.gen->ask(FRAME_GEN_METHOD_AUTOMATIC);
    stream.picture();
    stream.until(framegen::State::Off, milliseconds(1500));
    CHECK(stream.decoded.use_count() > 1);
    CHECK(gpu.freedInUse == 0);
}

// Without time stamps too the time is told, and what takes too long goes down to a smaller search.
void slowWorkIsNoticedWithoutTimeStamps() {
    gpu.workMs = 1;
    Stream stream;
    CHECK(stream.until(framegen::State::On, milliseconds(3000)).searched.width == kWidth);
    stream.play(milliseconds(500));
    CHECK(stream.gen->status().costNs > 500'000);
    CHECK(stream.gen->status().costNs < 4'000'000);
    // Something else on the queue is not its own work
    for (int i = 0; i < 20; ++i) {
        give(milliseconds(8), VK_NULL_HANDLE);
        stream.play(milliseconds(16));
    }
    CHECK(stream.gen->status().costNs < 4'000'000);
    // Its clock falls: 9 ms of the 8.3 there are
    gpu.workMs = 9;
    stream.play(milliseconds(1000));
    CHECK(stream.gen->status().costNs > 6'000'000);
    CHECK(stream.gen->status().searched.width == kWidth);
    stream.play(milliseconds(4000));
    CHECK(stream.until(framegen::State::On, milliseconds(3000)).searched.width == 960);
}

}  // namespace

namespace framegen {

// The device's own search and the pictures of the self-test are not what is tried here
struct QcomMotion::State {};
QcomMotion::QcomMotion(std::unique_ptr<State> state) : state_(std::move(state)) {}
QcomMotion::~QcomMotion() = default;
std::unique_ptr<QcomMotion> QcomMotion::create(uint32_t, uint32_t, PictureKind, std::string*) { return nullptr; }
void QcomMotion::push(SearchPicture) {}
void QcomMotion::restart() {}
bool QcomMotion::latest(SearchAnswer*) { return false; }
std::string QcomMotion::failure() { return {}; }

bool tileTestPictures(const FrameGenApi*, Size size, Size, TestPictures* out) {
    *out = {size, size, std::vector<uint8_t>(size_t(size.width) * size.height), {}};
    out->newest = out->previous;
    return true;
}
bool tileDriverPictures(const FrameGenApi*, Size, Size, TestPictures*) { return false; }
float scoreTiled(const FrameGenApi*, const std::vector<float>&, const TestPictures&) { return 1.0f; }
std::shared_ptr<AHardwareBuffer> decodedPicture(const std::vector<uint8_t>&, uint32_t, uint32_t) { return nullptr; }
std::shared_ptr<AHardwareBuffer> drawnPicture(uint32_t, uint32_t) { return nullptr; }
float halfToFloat(uint16_t) { return 0.0f; }

}  // namespace framegen

int main() {
    aStallInTheSelfTest();
    drawsUnderWayKeepWhatTheyRead();
    slowWorkIsNoticedWithoutTimeStamps();
    return 0;
}
