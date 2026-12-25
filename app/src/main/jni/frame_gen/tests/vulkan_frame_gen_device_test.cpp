// VulkanFrameGen on a device without an app: vulkan_frame_gen_device_test
// <test pictures> <width> <height> [decoder|shader|drawn [<methods> [<refresh rate> [<largest>]]]]
// Runs the self-test, then a picture that moves by (12, -4) under a block that stands still, 60 a
// second, and checks the motion and the HUD the draw would read: first with a new picture each time,
// then with each sent twice, as for a game at half the stream's rate. `shader` leaves out the driver's,
// `drawn` gives it the luma drawn here instead of a decoder's pictures. Sizes wider than `largest` count as
// too slow, to see the smaller ones at work.
#include "../vulkan_frame_gen.h"

#include <dlfcn.h>
#include <time.h>
#include <unistd.h>

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>

#include "../self_test.h"

// The contract's Rust functions, as this test needs them; the pictures come from a file made by them
namespace {
std::vector<uint8_t> gPictures;
size_t searchSizes(uint32_t w, uint32_t h, uint32_t* out, size_t room) {
    while (std::max(w, h) > 1920) { w /= 2; h /= 2; }
    size_t count = 0;
    for (const uint32_t edge : {1920u, 1280u, 960u}) {
        const uint32_t longest = std::max(w, h);
        if (count == room || (count > 0 && edge * 10 > longest * 9)) continue;
        const auto side = [&](uint32_t s) { return count == 0 ? s & ~1u : (s * edge + longest / 2) / longest & ~1u; };
        out[count * 2] = side(w);
        out[count * 2 + 1] = side(h);
        ++count;
    }
    return count;
}
// Larger ones count as too slow, to have a smaller one tried
uint32_t gLargest = UINT32_MAX, gTried = 0;
void testSize(const uint32_t* size, const uint32_t* first, uint32_t* out) {
    gTried = size[0];
    out[0] = (640 * size[0] + first[0] / 2) / first[0] & ~1u;
    out[1] = (384 * size[1] + first[1] / 2) / first[1] & ~1u;
}
float phase(int64_t since, int64_t period) { return period > 0 ? float(since) / float(period) : 0.0f; }
int32_t worthIt(float, float) { return 1; }
int32_t testPictures(uint8_t* previous, uint8_t* newest, size_t bytes) {
    if (gPictures.size() != bytes * 2) return 0;
    memcpy(previous, gPictures.data(), bytes);
    memcpy(newest, gPictures.data() + bytes, bytes);
    return 1;
}
void expected(int x, int y, float v[2]) {
    const bool left = x >= 64 && x < 256 && y >= 96 && y < 288, right = x >= 368 && x < 560 && y >= 96 && y < 288;
    v[0] = left ? -14.5f : right ? 24.0f : 6.0f;
    v[1] = left ? 5.0f : right ? -8.0f : -2.0f;
}
float score(const float* vectors, size_t count, uint32_t width, uint32_t height) {
    const float scale[2] = {640.0f / float(width), 384.0f / float(height)};
    const uint32_t columns = (width + 15) / 16;
    const int b = int(std::lround(16 * scale[0])), margin = b + 24;
    int right = 0, all = 0;
    for (int by = 0; by < 384 / b; ++by) for (int bx = 0; bx < 640 / b; ++bx) {
        const int l = bx * b, t = by * b;
        if (l < margin || t < margin || l + b + margin > 640 || t + b + margin > 384) continue;
        float v[2], c[2];
        expected(l, t, v);
        bool inside = true;
        for (const int x : {l - margin, l + b + margin - 1}) for (const int y : {t - margin, t + b + margin - 1}) {
            expected(x, y, c);
            inside = inside && c[0] == v[0] && c[1] == v[1];
        }
        if (!inside) continue;
        const size_t at = size_t(by) * columns + size_t(bx);
        ++all;
        right += at < count && std::fabs(vectors[at * 2] * scale[0] - v[0]) <= 1 &&
                 std::fabs(vectors[at * 2 + 1] * scale[1] - v[1]) <= 1;
    }
    return all ? float(right) / float(all) : 0.0f;
}
int32_t wants(int32_t method, int32_t search) {
    return method == FRAME_GEN_METHOD_AUTOMATIC || (method == FRAME_GEN_METHOD_OWN) == (search == FRAME_GEN_SEARCH_SHADER);
}
int32_t choose(const FrameGenTrial* t, size_t n, int64_t refresh, int32_t method) {
    if (gTried > gLargest && refresh != INT64_MAX) return -1;
    int32_t best = -1;
    int64_t took = INT64_MAX;
    for (size_t i = 0; i < n; ++i) {
        const bool wanted = wants(method, t[i].search);
        const int64_t most = method != FRAME_GEN_METHOD_AUTOMATIC && wanted ? refresh / 4 : refresh / 5;
        if (t[i].right < 0.85f || t[i].took_ns > most) continue;
        const bool better = best < 0 || wanted > wants(method, best) || (wanted == wants(method, best) && t[i].took_ns < took);
        if (better) { best = t[i].search; took = t[i].took_ns; }
    }
    return best;
}
const char* name(int32_t s) { return s == 0 ? "shader" : s == 1 ? "Qualcomm motion estimation" : "none"; }
// What the comparison said about each picture, 1 for one sent again, -1 while nothing
std::vector<int> gAgain;
FrameGenRepeats* repeatsNew() { return nullptr; }
void repeatsFree(FrameGenRepeats*) {}
int32_t repeatsExpects(const FrameGenRepeats*, uint32_t) { return 0; }
void repeatsCame(FrameGenRepeats*, uint32_t, uint32_t, int32_t) {}
void repeatsTold(FrameGenRepeats*, uint32_t number, int32_t again) {
    if (number >= gAgain.size()) gAgain.resize(number + 1, -1);
    gAgain[number] = again;
}
int32_t repeatsAre(const FrameGenRepeats*) { return 1; }
int32_t isNew(float differ, float moved) { return differ > 0.002f || moved > 0.002f; }
const FrameGenApi kApi {FRAME_GEN_API_VERSION, searchSizes, phase, worthIt, testPictures, testSize, score, choose, wants, name, repeatsNew,
                        repeatsFree, repeatsExpects, repeatsCame, repeatsTold, repeatsAre, repeatsAre, isNew};

int64_t nowNs() {
    timespec t {};
    clock_gettime(CLOCK_MONOTONIC, &t);
    return int64_t(t.tv_sec) * 1'000'000'000 + t.tv_nsec;
}
[[noreturn]] void die(const char* what, int code) {
    printf("%s (%d)\n", what, code);
    exit(1);
}
#define CHECK(call) do { const int r = int(call); if (r != 0) die(#call, r); } while (0)

framegen::VulkanFunctions vk;
VkDevice device;
VkPhysicalDeviceMemoryProperties memory;
int typeOf(uint32_t bits, VkMemoryPropertyFlags f) {
    for (uint32_t i = 0; i < memory.memoryTypeCount; ++i)
        if ((bits & (1u << i)) && (memory.memoryTypes[i].propertyFlags & f) == f) return int(i);
    die("no memory type", 0);
}
}  // namespace

int main(int argc, char** argv) {
    if (argc < 4) return 2;
    const uint32_t width = uint32_t(atoi(argv[2])), height = uint32_t(atoi(argv[3]));
    const framegen::Buffers buffers = argc < 5 || strcmp(argv[4], "decoder") == 0 ? framegen::Buffers::Decoder
            : strcmp(argv[4], "drawn") == 0 ? framegen::Buffers::Drawn : framegen::Buffers::None;
    const bool decoder = buffers == framegen::Buffers::Decoder;
    // The searches to ask for, one after the other while pictures come: a(utomatic), o(wn), c(hip)
    const std::string methods = argc < 6 ? "a" : argv[5];
    const auto methodOf = [](char c) { return c == 'o' ? FRAME_GEN_METHOD_OWN : c == 'c' ? FRAME_GEN_METHOD_CHIP : FRAME_GEN_METHOD_AUTOMATIC; };
    if (argc > 7) gLargest = uint32_t(atoi(argv[7]));
    if (FILE* in = fopen(argv[1], "rb")) {
        gPictures.resize(640 * 384 * 2);
        if (fread(gPictures.data(), 1, gPictures.size(), in) != gPictures.size()) gPictures.clear();
        fclose(in);
    }
    void* library = dlopen("libvulkan.so", RTLD_NOW);
    const auto lookUp = reinterpret_cast<PFN_vkGetInstanceProcAddr>(dlsym(library, "vkGetInstanceProcAddr"));
    const auto createInstance = reinterpret_cast<PFN_vkCreateInstance>(lookUp(nullptr, "vkCreateInstance"));
    VkApplicationInfo app {VK_STRUCTURE_TYPE_APPLICATION_INFO};
    app.apiVersion = VK_API_VERSION_1_1;
    VkInstanceCreateInfo instanceInfo {VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO};
    instanceInfo.pApplicationInfo = &app;
    VkInstance instance;
    CHECK(createInstance(&instanceInfo, nullptr, &instance));
    const auto enumerate = reinterpret_cast<PFN_vkEnumeratePhysicalDevices>(lookUp(instance, "vkEnumeratePhysicalDevices"));
    uint32_t one = 1;
    VkPhysicalDevice physical;
    enumerate(instance, &one, &physical);
    const float priority = 1.0f;
    VkDeviceQueueCreateInfo queueInfo {VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO};
    queueInfo.queueCount = 1;
    queueInfo.pQueuePriorities = &priority;
    const char* extensions[] = {VK_ANDROID_EXTERNAL_MEMORY_ANDROID_HARDWARE_BUFFER_EXTENSION_NAME,
                                VK_EXT_QUEUE_FAMILY_FOREIGN_EXTENSION_NAME};
    VkDeviceCreateInfo deviceInfo {VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO};
    deviceInfo.queueCreateInfoCount = 1;
    deviceInfo.pQueueCreateInfos = &queueInfo;
    deviceInfo.enabledExtensionCount = 2;
    deviceInfo.ppEnabledExtensionNames = extensions;
    CHECK(reinterpret_cast<PFN_vkCreateDevice>(lookUp(instance, "vkCreateDevice"))(physical, &deviceInfo, nullptr, &device));
    if (const char* missing = vk.load(lookUp, instance, device)) die(missing, 0);
    vk.vkGetPhysicalDeviceMemoryProperties(physical, &memory);
    VkQueue queue;
    reinterpret_cast<PFN_vkGetDeviceQueue>(vk.vkGetDeviceProcAddr(device, "vkGetDeviceQueue"))(device, 0, 0, &queue);
    std::mutex queueMutex;

    framegen::VulkanContext context;
    context.lookUp = lookUp;
    context.instance = instance;
    context.physical = physical;
    context.device = device;
    context.queue = queue;
    context.queueMutex = &queueMutex;
    framegen::VulkanFrameGen gen(context, &kApi, width, height, buffers);
    const int64_t refresh = 1'000'000'000 / (argc < 7 ? 120 : atoi(argv[6]));
    VkSampler sampler;
    VkSamplerCreateInfo samplerInfo {VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO};
    samplerInfo.magFilter = samplerInfo.minFilter = VK_FILTER_LINEAR;
    CHECK(vk.vkCreateSampler(device, &samplerInfo, nullptr, &sampler));
    VkDescriptorSetLayoutBinding binding {0, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, &sampler};
    VkDescriptorSetLayoutCreateInfo layoutInfo {VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
    layoutInfo.bindingCount = 1;
    layoutInfo.pBindings = &binding;
    VkDescriptorSetLayout layout;
    CHECK(vk.vkCreateDescriptorSetLayout(device, &layoutInfo, nullptr, &layout));
    const int64_t begun = nowNs();
    gen.ask(methodOf(methods[0]));
    gen.begin(refresh, layout, nullptr);
    while (gen.status().state == framegen::State::Testing) usleep(1000);
    printf("ready after %.0f ms, state %d, search %s\n", double(nowNs() - begun) / 1e6, int(gen.status().state),
           name(gen.status().search));
    if (!gen.on() && methods.size() == 1) return 1;

    // Pictures of a moving noise with a still block, as the renderer's own images and as a decoder's
    constexpr int kPictures = 8;
    constexpr uint32_t kHudLeft = 640, kHudTop = 320, kHudSize = 128;
    VkImage images[kPictures];
    VkImageView views[kPictures];
    std::shared_ptr<AHardwareBuffer> decoded[kPictures];
    for (int n = 0; n < kPictures; ++n) {
        std::vector<uint8_t> luma(size_t(width) * height);
        for (uint32_t y = 0; y < height; ++y) for (uint32_t x = 0; x < width; ++x) {
            const bool hud = x - kHudLeft < kHudSize && y - kHudTop < kHudSize;
            const float px = hud ? float(x) * 1.7f + 5000 : float(x) - 12.0f * float(n) + 200;
            const float py = hud ? float(y) * 1.9f : float(y) + 4.0f * float(n) + 200;
            float v = 0;
            const float sizes[3] = {32, 13, 5}, weights[3] = {0.4f, 0.35f, 0.25f};
            for (int o = 0; o < 3; ++o) {
                const float fx = px / sizes[o], fy = py / sizes[o];
                const int ix = int(std::floor(fx)), iy = int(std::floor(fy));
                const auto at = [&](int cx, int cy) {
                    uint32_t h = (uint32_t(cx) * 0x9E3779B1u) ^ (uint32_t(cy) * 0x85EBCA77u) ^ uint32_t(o);
                    h = (h ^ (h >> 15)) * 0x2C1B3C6Du;
                    h = (h ^ (h >> 12)) * 0x297A2D39u;
                    return float((h ^ (h >> 15)) & 0xFFFF) / 65535.0f;
                };
                const float tx = fx - float(ix), ty = fy - float(iy);
                v += weights[o] * ((at(ix, iy) * (1 - tx) + at(ix + 1, iy) * tx) * (1 - ty) +
                                   (at(ix, iy + 1) * (1 - tx) + at(ix + 1, iy + 1) * tx) * ty);
            }
            luma[size_t(y) * width + x] = uint8_t(16 + v * 219);
        }
        if (decoder) decoded[n] = framegen::decodedPicture(luma, width, height);
        VkImageCreateInfo info {VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
        info.imageType = VK_IMAGE_TYPE_2D;
        info.format = VK_FORMAT_R8_UNORM;
        info.extent = {width, height, 1};
        info.mipLevels = info.arrayLayers = 1;
        info.samples = VK_SAMPLE_COUNT_1_BIT;
        info.tiling = VK_IMAGE_TILING_LINEAR;
        info.usage = VK_IMAGE_USAGE_SAMPLED_BIT;
        info.initialLayout = VK_IMAGE_LAYOUT_PREINITIALIZED;
        CHECK(vk.vkCreateImage(device, &info, nullptr, &images[n]));
        VkMemoryRequirements needs;
        vk.vkGetImageMemoryRequirements(device, images[n], &needs);
        VkMemoryAllocateInfo allocate {VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
        allocate.allocationSize = needs.size;
        allocate.memoryTypeIndex = uint32_t(typeOf(needs.memoryTypeBits, VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT));
        VkDeviceMemory held;
        CHECK(vk.vkAllocateMemory(device, &allocate, nullptr, &held));
        CHECK(vk.vkBindImageMemory(device, images[n], held, 0));
        const VkImageSubresource sub {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0};
        VkSubresourceLayout layout;
        reinterpret_cast<PFN_vkGetImageSubresourceLayout>(vk.vkGetDeviceProcAddr(device, "vkGetImageSubresourceLayout"))(device, images[n], &sub, &layout);
        void* mapped;
        CHECK(vk.vkMapMemory(device, held, 0, VK_WHOLE_SIZE, 0, &mapped));
        for (uint32_t y = 0; y < height; ++y) memcpy(static_cast<char*>(mapped) + layout.offset + y * layout.rowPitch, &luma[size_t(y) * width], width);
        VkImageViewCreateInfo view {VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
        view.image = images[n];
        view.viewType = VK_IMAGE_VIEW_TYPE_2D;
        view.format = info.format;
        view.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        CHECK(vk.vkCreateImageView(device, &view, nullptr, &views[n]));
    }
    const VkDescriptorPoolSize size {VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, kPictures};
    VkDescriptorPoolCreateInfo poolInfo {VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO};
    poolInfo.maxSets = kPictures;
    poolInfo.poolSizeCount = 1;
    poolInfo.pPoolSizes = &size;
    VkDescriptorPool pool;
    CHECK(vk.vkCreateDescriptorPool(device, &poolInfo, nullptr, &pool));
    VkCommandPoolCreateInfo commandInfo {VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO};
    commandInfo.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT;
    VkCommandPool commandPool;
    CHECK(vk.vkCreateCommandPool(device, &commandInfo, nullptr, &commandPool));
    VkCommandBufferAllocateInfo allocate {VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO};
    allocate.commandPool = commandPool;
    allocate.commandBufferCount = 1;
    VkCommandBuffer commands;
    CHECK(vk.vkAllocateCommandBuffers(device, &allocate, &commands));
    VkFence fence;
    const VkFenceCreateInfo fenceInfo {VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
    CHECK(vk.vkCreateFence(device, &fenceInfo, nullptr, &fence));
    const auto submit = [&] {
        CHECK(vk.vkEndCommandBuffer(commands));
        VkSubmitInfo info {VK_STRUCTURE_TYPE_SUBMIT_INFO};
        info.commandBufferCount = 1;
        info.pCommandBuffers = &commands;
        {
            std::lock_guard<std::mutex> lock(queueMutex);
            CHECK(vk.vkQueueSubmit(queue, 1, &info, fence));
        }
        CHECK(vk.vkWaitForFences(device, 1, &fence, VK_TRUE, 1'000'000'000));
        CHECK(vk.vkResetFences(device, 1, &fence));
    };
    const VkCommandBufferBeginInfo begin {VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
    vk.vkBeginCommandBuffer(commands, &begin);
    VkDescriptorSet sets[kPictures];
    for (int n = 0; n < kPictures; ++n) {
        VkImageMemoryBarrier b {VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER};
        b.dstAccessMask = VK_ACCESS_SHADER_READ_BIT;
        b.oldLayout = VK_IMAGE_LAYOUT_PREINITIALIZED;
        b.newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
        b.image = images[n];
        b.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        vk.vkCmdPipelineBarrier(commands, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT, 0, 0, nullptr, 0, nullptr, 1, &b);
        VkDescriptorSetAllocateInfo info {VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO};
        info.descriptorPool = pool;
        info.descriptorSetCount = 1;
        info.pSetLayouts = &layout;
        CHECK(vk.vkAllocateDescriptorSets(device, &info, &sets[n]));
        const VkDescriptorImageInfo image {VK_NULL_HANDLE, views[n], VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL};
        VkWriteDescriptorSet write {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
        write.dstSet = sets[n];
        write.descriptorCount = 1;
        write.descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
        write.pImageInfo = &image;
        vk.vkUpdateDescriptorSets(device, 1, &write, 0, nullptr);
    }
    submit();

    // What the draw reads is sampled by it, so it is read back through a buffer here
    uint32_t searched[2] = {}, columns = 0, rows = 0;
    const auto look = [&] {
        searched[0] = gen.status().searched.width;
        searched[1] = gen.status().searched.height;
        columns = (searched[0] + 15) / 16;
        rows = (searched[1] + 15) / 16;
    };
    look();
    const auto clock = [] {
        int mhz = 0;
        if (FILE* in = fopen("/sys/class/kgsl/kgsl-3d0/gpuclk", "r")) {
            long hz = 0;
            if (fscanf(in, "%ld", &hz) == 1) mhz = int(hz / 1'000'000);
            fclose(in);
        }
        return mhz;
    };
    {
        framegen::VulkanPicture picture;
        picture.layout = layout;
        picture.set = sets[0];
        picture.width = width;
        picture.height = height;
        double ms[framegen::VulkanFrameGen::kStepTimes] = {};
        gen.timeSteps(picture, ms);
        const char* names[] = {"search4", "search3", "search2", "search1", "search0", "cells", "hud", "middle", "fill",
                               "errors", "gate", "finish", "compare", "luma"};
        for (int i = 0; i < framegen::VulkanFrameGen::kStepTimes; ++i) printf("%s %.2f  ", names[i], ms[i]);
        printf("ms at %d MHz\n", clock());
    }
    framegen::FillSchedule schedule(&kApi);
    std::vector<double> took;
    int64_t id = 0;
    // `pictures` of them, each `times` over; how many had their motion for the refresh after them
    const auto play = [&](int times, int pictures = 300) {
        int moved = 0;
        for (int n = 0; n < pictures; ++n) {
            const int turn = n / times % kPictures;
            framegen::VulkanPicture picture;
            picture.layout = layout;
            picture.set = sets[turn];
            picture.width = width;
            picture.height = height;
            picture.searchTimeNs = refresh;
            picture.decoded.buffer = decoded[turn].get();
            picture.decoded.id = ++id;
            picture.decoded.keep = decoded[turn];
            const int64_t before = nowNs();
            gen.collect(&schedule);
            gen.follow(refresh);
            gen.picture(picture);
            took.push_back(double(nowNs() - before) / 1e6);
            if (took.back() > 2) printf("picture %d took %.2f ms on the CPU, state %d\n", int(id), took.back(), int(gen.status().state));
            schedule.onPicture(id, id * 16'666'667, before, 0, false);
            usleep(8000);
            gen.collect(&schedule);
            vk.vkBeginCommandBuffer(commands, &begin);
            const bool there = gen.motion(commands, schedule.held());
            gen.beginFill(commands);
            gen.endFill(commands);
            submit();
            moved += there;
            usleep(7000);
        }
        return moved;
    };
    // Those the comparison was right about, of the last 300
    const auto told = [&](int times) {
        int right = 0;
        for (int64_t n = id - 299; n <= id; ++n) {
            right += n < int64_t(gAgain.size()) && gAgain[size_t(n)] == ((n - 1) % times == 0 ? 0 : 1);
        }
        return right;
    };
    // The last picture's motion and HUD, read back: from one of the eight to the next, never the last to the first
    const auto drawsRight = [&] {
        std::vector<uint16_t> halves;
        const bool read = gen.readMotion(commands, queue, fence, &halves);
        if (!read) die("reading the motion", 0);
        int right = 0, all = 0, still = 0, hudBlocks = 0;
        for (uint32_t y = 2; y + 2 < rows; ++y) for (uint32_t x = 3; x + 3 < columns; ++x) {
            const uint16_t* at = &halves[(size_t(y) * columns + x) * 4];
            const float scale = float(searched[0]) / float(width);
            const float vx = framegen::halfToFloat(at[0]) * float(searched[0]), vy = framegen::halfToFloat(at[1]) * float(searched[1]);
            const float px = float(x) * 16 / scale, py = float(y) * 16 / scale;
            const bool nearHud = px + 80 > kHudLeft && px < kHudLeft + kHudSize + 80 && py + 80 > kHudTop && py < kHudTop + kHudSize + 80;
            if (nearHud) continue;
            ++all;
            right += std::fabs(vx - 12 * scale) < 1 && std::fabs(vy + 4 * scale) < 1;
        }
        const uint32_t cellsX = (searched[0] + 7) / 8;
        for (uint32_t y = 0; y < (searched[1] + 7) / 8; ++y) for (uint32_t x = 0; x < cellsX; ++x) {
            const float scale = float(searched[0]) / float(width);
            const float px = (float(x) + 0.5f) * 8 / scale, py = (float(y) + 0.5f) * 8 / scale;
            const bool set = framegen::halfToFloat(halves[size_t(columns) * rows * 4 + (size_t(y) * cellsX + x) * 4]) > 0.5f;
            const bool inside = px > kHudLeft + 8 && px < kHudLeft + kHudSize - 8 && py > kHudTop + 8 && py < kHudTop + kHudSize - 8;
            const bool outside = px < kHudLeft - 48 || px > kHudLeft + kHudSize + 48 || py < kHudTop - 48 || py > kHudTop + kHudSize + 48;
            if (inside) { ++hudBlocks; still += set; }
            if (outside && set) ++still, --hudBlocks;  // counted against it
        }
        printf("moves right: %d of %d blocks; HUD: %d of %d cells\n", right, all, still, hudBlocks);
        return right * 100 >= all * 97 && still * 100 >= hudBlocks * 95 && hudBlocks > 0;
    };
    bool works = true;
    for (size_t turn = 0; turn < methods.size(); ++turn) for (const int times : {1, 2}) {
        if (turn > 0 && times == 1) {
            gen.ask(methodOf(methods[turn]));
            do play(1, 20); while (gen.status().state == framegen::State::Testing);
            look();
        }
        if (times == 1) {
            const framegen::Status now = gen.status();
            printf("asked for %c: %s%s at %ux%u\n", methods[turn], name(now.search), now.standsIn ? " stands in" : "", searched[0], searched[1]);
            if (!gen.on() && turn > 0) return 1;
        }
        if (!gen.on()) continue;
        const int moved = play(times);
        const int known = told(times);
        look();  // what was too slow after all gave way to another
        printf("each %s: motion for %d of 300 pictures, %d known for what they are, state %d, %d MHz\n",
               times == 1 ? "once" : "twice", moved, known, int(gen.status().state), clock());
        works = drawsRight() && moved >= 290 && known >= 295 && works;
    }
    std::sort(took.begin(), took.end());
    printf("GPU %.2f ms a picture; handing one over takes %.2f ms median, %.2f max on the CPU\n",
           double(gen.status().costNs) / 1e6, took[took.size() / 2], took.back());
    return works ? 0 : 1;
}
