// SPDX-License-Identifier: GPL-3.0-only
// PyroWave Vulkan client-side 3D color LUT resources, staging upload, and pipelines (nightjar#356).

#include "pyrowave_renderer_internal.h"
#include <cmath>

namespace pyrowave_renderer {

namespace {

struct LutUniformParams {
    float domainMinSize[4];  // xyz = domainMin, w = lutSize
    float domainInvSpan[4];  // xyz = 1.0 / (domainMax - domainMin), w = reserved
};
static_assert(sizeof(LutUniformParams) == 32, "LutUniformParams must match shaders/lut3d.glsl UBO");

constexpr uint32_t kMinLutSize = 2;
constexpr uint32_t kMaxLutSize = 65;
constexpr float kMinDomainSpan = 1e-5f;

}  // namespace

void Renderer::publishLutStatus(int64_t revision, int state) {
    if (revision < 0) return;
    const uint64_t packed = (static_cast<uint64_t>(revision) << 2) | (static_cast<uint64_t>(state) & 3ULL);
    uint64_t current = lutStatusPacked.load(std::memory_order_relaxed);
    while ((packed >> 2) >= (current >> 2) &&
           !lutStatusPacked.compare_exchange_weak(current, packed, std::memory_order_release)) {
    }
}

void Renderer::setColorLut(uint32_t size, const float domainMin[3], const float domainMax[3],
                           const uint8_t *rgba16f, size_t byteLen, bool forHdr, bool enabled,
                           int64_t revision) {
    bool valid = domainMin != nullptr && domainMax != nullptr && rgba16f != nullptr &&
                 size >= kMinLutSize && size <= kMaxLutSize;
    if (valid) {
        const size_t expected = static_cast<size_t>(size) * size * size * 8;
        if (byteLen != expected) {
            LOGW("PyroWave 3D LUT ignored: unexpected byte length %zu (expected %zu)", byteLen, expected);
            valid = false;
        }
    }
    if (valid) {
        for (int c = 0; c < 3; ++c) {
            const float span = domainMax[c] - domainMin[c];
            if (!std::isfinite(domainMin[c]) || !std::isfinite(domainMax[c]) || !std::isfinite(span) ||
                span < kMinDomainSpan || !std::isfinite(1.0f / span)) {
                LOGW("PyroWave 3D LUT ignored: invalid domain bounds on channel %d", c);
                valid = false;
                break;
            }
        }
    }
    if (!valid) {
        {
            std::lock_guard<std::mutex> lock(slotMutex);
            pendingLut.hasUpdate = true;
            pendingLut.clear = true;
            pendingLut.fail = true;
            pendingLut.enabledOnly = false;
            pendingLut.revision = revision;
            pendingLut.rgba16f.clear();
            pendingLut.enabled = false;
        }
        slotReady.notify_one();
        return;
    }
    {
        std::lock_guard<std::mutex> lock(slotMutex);
        pendingLut.hasUpdate = true;
        pendingLut.clear = false;
        pendingLut.fail = false;
        pendingLut.enabledOnly = false;
        pendingLut.revision = revision;
        pendingLut.size = size;
        std::memcpy(pendingLut.domainMin, domainMin, sizeof(pendingLut.domainMin));
        std::memcpy(pendingLut.domainMax, domainMax, sizeof(pendingLut.domainMax));
        pendingLut.rgba16f.assign(rgba16f, rgba16f + byteLen);
        pendingLut.forHdr = forHdr;
        pendingLut.enabled = enabled;
    }
    slotReady.notify_one();
}

void Renderer::setColorLutEnabled(bool enabled) {
    {
        std::lock_guard<std::mutex> lock(slotMutex);
        pendingLut.enabled = enabled;
        if (!pendingLut.hasUpdate) {
            pendingLut.hasUpdate = true;
            pendingLut.clear = false;
            pendingLut.enabledOnly = true;
        }
    }
    slotReady.notify_one();
}

void Renderer::clearColorLut(int64_t revision) {
    {
        std::lock_guard<std::mutex> lock(slotMutex);
        pendingLut.hasUpdate = true;
        pendingLut.clear = true;
        pendingLut.fail = false;
        pendingLut.enabledOnly = false;
        pendingLut.revision = revision;
        pendingLut.rgba16f.clear();
        pendingLut.enabled = false;
    }
    slotReady.notify_one();
}

bool Renderer::lutActive() const {
    if (!lutUploaded || !lutEnabled) return false;
    if (hdr && hlg) return false;  // Never apply an HDR10 PQ LUT to HLG passthrough.
    const bool effectivePq = hdr && !hlg;
    return effectivePq == lutForHdr;
}

bool Renderer::loadLutFunctions() {
    if (lutVk.loaded) return lutVk.available;
    lutVk.loaded = true;
#define LUT_LOAD(name) \
    lutVk.name = reinterpret_cast<PFN_vk##name>(vk.GetDeviceProcAddr(device, "vk" #name)); \
    if (lutVk.name == nullptr) return false;
    LUT_LOAD(CreateBuffer)
    LUT_LOAD(DestroyBuffer)
    LUT_LOAD(GetBufferMemoryRequirements)
    LUT_LOAD(BindBufferMemory)
    LUT_LOAD(MapMemory)
    LUT_LOAD(UnmapMemory)
    LUT_LOAD(CmdCopyBufferToImage)
    LUT_LOAD(FreeCommandBuffers)
#undef LUT_LOAD
    lutVk.available = true;
    return true;
}

int32_t Renderer::lutMemoryType(uint32_t bits, VkMemoryPropertyFlags flags) const {
    VkPhysicalDeviceMemoryProperties props = {};
    vk.GetPhysicalDeviceMemoryProperties(physicalDevice, &props);
    for (uint32_t i = 0; i < props.memoryTypeCount && i < 32; ++i) {
        if ((bits & (1u << i)) != 0 && (props.memoryTypes[i].propertyFlags & flags) == flags) {
            return static_cast<int32_t>(i);
        }
    }
    return -1;
}

bool Renderer::waitAllDrawFences() {
    for (const auto &slot : slots) {
        if (slot.drawFence != VK_NULL_HANDLE) {
            const VkResult res = vk.WaitForFences(device, 1, &slot.drawFence, VK_TRUE, FENCE_TIMEOUT_NS);
            if (res != VK_SUCCESS) {
                LOGE("PyroWave: draw fence wait failed (%d)", res);
                if (res == VK_ERROR_DEVICE_LOST) {
                    {
                        std::lock_guard<std::mutex> lock(slotMutex);
                        failed = true;
                    }
                    decodeReady.notify_all();
                    slotReady.notify_all();
                    stopCv.notify_all();
                }
                return false;
            }
        }
    }
    return true;
}

bool Renderer::ensureLutBaseResources() {
    if (lutSetLayout != VK_NULL_HANDLE && lutPool != VK_NULL_HANDLE &&
        lutSet != VK_NULL_HANDLE && lutUbo != VK_NULL_HANDLE &&
        lutUboMemory != VK_NULL_HANDLE && lutUboMapped != nullptr) {
        return true;
    }
    if (!loadLutFunctions()) {
        LOGW("PyroWave 3D LUT unavailable: Vulkan driver lacks buffer/transfer functions");
        return false;
    }
    VkFormatProperties fmtProps = {};
    vk.GetPhysicalDeviceFormatProperties(physicalDevice, VK_FORMAT_R16G16B16A16_SFLOAT, &fmtProps);
    if ((fmtProps.optimalTilingFeatures & VK_FORMAT_FEATURE_SAMPLED_IMAGE_FILTER_LINEAR_BIT) == 0) {
        LOGW("PyroWave 3D LUT unavailable: R16G16B16A16_SFLOAT lacks linear filtering");
        return false;
    }
    if (lutSampler == VK_NULL_HANDLE) {
        VkSamplerCreateInfo samplerInfo = {VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO};
        samplerInfo.magFilter = VK_FILTER_LINEAR;
        samplerInfo.minFilter = VK_FILTER_LINEAR;
        samplerInfo.mipmapMode = VK_SAMPLER_MIPMAP_MODE_NEAREST;
        samplerInfo.addressModeU = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
        samplerInfo.addressModeV = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
        samplerInfo.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
        samplerInfo.maxLod = 0.0f;
        if (!check(vk.CreateSampler(device, &samplerInfo, nullptr, &lutSampler), "vkCreateSampler(LUT)")) {
            return false;
        }
    }
    if (lutSetLayout == VK_NULL_HANDLE) {
        VkDescriptorSetLayoutBinding bindings[2] = {};
        bindings[0].binding = 0;
        bindings[0].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
        bindings[0].descriptorCount = 1;
        bindings[0].stageFlags = VK_SHADER_STAGE_FRAGMENT_BIT;
        bindings[0].pImmutableSamplers = &lutSampler;
        bindings[1].binding = 1;
        bindings[1].descriptorType = VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER;
        bindings[1].descriptorCount = 1;
        bindings[1].stageFlags = VK_SHADER_STAGE_FRAGMENT_BIT;
        VkDescriptorSetLayoutCreateInfo layoutInfo = {VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
        layoutInfo.bindingCount = 2;
        layoutInfo.pBindings = bindings;
        if (!check(vk.CreateDescriptorSetLayout(device, &layoutInfo, nullptr, &lutSetLayout),
                   "vkCreateDescriptorSetLayout(LUT)")) {
            return false;
        }
    }
    if (lutPool == VK_NULL_HANDLE) {
        const VkDescriptorPoolSize poolSizes[2] = {
            {VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1},
            {VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER, 1},
        };
        VkDescriptorPoolCreateInfo poolInfo = {VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO};
        poolInfo.maxSets = 1;
        poolInfo.poolSizeCount = 2;
        poolInfo.pPoolSizes = poolSizes;
        if (!check(vk.CreateDescriptorPool(device, &poolInfo, nullptr, &lutPool),
                   "vkCreateDescriptorPool(LUT)")) {
            return false;
        }
    }
    if (lutSet == VK_NULL_HANDLE) {
        VkDescriptorSetAllocateInfo allocInfo = {VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO};
        allocInfo.descriptorPool = lutPool;
        allocInfo.descriptorSetCount = 1;
        allocInfo.pSetLayouts = &lutSetLayout;
        if (!check(vk.AllocateDescriptorSets(device, &allocInfo, &lutSet), "vkAllocateDescriptorSets(LUT)")) {
            return false;
        }
    }
    if (lutUbo == VK_NULL_HANDLE || lutUboMemory == VK_NULL_HANDLE || lutUboMapped == nullptr) {
        VkBuffer ubo = VK_NULL_HANDLE;
        VkDeviceMemory uboMem = VK_NULL_HANDLE;
        void *mapped = nullptr;
        const auto cleanupUbo = [&]() {
            if (mapped != nullptr && uboMem != VK_NULL_HANDLE) lutVk.UnmapMemory(device, uboMem);
            if (ubo != VK_NULL_HANDLE) lutVk.DestroyBuffer(device, ubo, nullptr);
            if (uboMem != VK_NULL_HANDLE) vk.FreeMemory(device, uboMem, nullptr);
        };
        VkBufferCreateInfo bufInfo = {VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO};
        bufInfo.size = sizeof(LutUniformParams);
        bufInfo.usage = VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT;
        bufInfo.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
        if (!check(lutVk.CreateBuffer(device, &bufInfo, nullptr, &ubo), "vkCreateBuffer(LUT UBO)")) {
            return false;
        }
        VkMemoryRequirements reqs = {};
        lutVk.GetBufferMemoryRequirements(device, ubo, &reqs);
        const int32_t memType = lutMemoryType(
            reqs.memoryTypeBits, VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT);
        if (memType < 0) {
            cleanupUbo();
            return false;
        }
        VkMemoryAllocateInfo memInfo = {VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
        memInfo.allocationSize = reqs.size;
        memInfo.memoryTypeIndex = static_cast<uint32_t>(memType);
        if (!check(vk.AllocateMemory(device, &memInfo, nullptr, &uboMem), "vkAllocateMemory(LUT UBO)") ||
            !check(lutVk.BindBufferMemory(device, ubo, uboMem, 0), "vkBindBufferMemory(LUT UBO)") ||
            !check(lutVk.MapMemory(device, uboMem, 0, sizeof(LutUniformParams), 0, &mapped),
                   "vkMapMemory(LUT UBO)") ||
            mapped == nullptr) {
            cleanupUbo();
            return false;
        }
        lutUbo = ubo;
        lutUboMemory = uboMem;
        lutUboMapped = mapped;
    }
    return true;
}

bool Renderer::ensureLutPipelines(bool withWarp, bool withUpscale) {
    if (lutSetLayout == VK_NULL_HANDLE || renderPass == VK_NULL_HANDLE || setLayout == VK_NULL_HANDLE) {
        return false;
    }
    if (withWarp && warpSetLayout == VK_NULL_HANDLE) {
        return false;
    }

    auto makeLayout = [&](bool warpFlag, size_t pushSize, VkPipelineLayout *outLayout) -> bool {
        if (*outLayout != VK_NULL_HANDLE) return true;
        VkDescriptorSetLayout sets[3] = {};
        uint32_t count = 0;
        sets[count++] = setLayout;
        if (warpFlag) sets[count++] = warpSetLayout;
        sets[count++] = lutSetLayout;
        const VkPushConstantRange range = {VK_SHADER_STAGE_FRAGMENT_BIT, 0, static_cast<uint32_t>(pushSize)};
        VkPipelineLayoutCreateInfo plInfo = {VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
        plInfo.setLayoutCount = count;
        plInfo.pSetLayouts = sets;
        plInfo.pushConstantRangeCount = 1;
        plInfo.pPushConstantRanges = &range;
        return check(vk.CreatePipelineLayout(device, &plInfo, nullptr, outLayout), "vkCreatePipelineLayout(LUT)");
    };

    if (!withWarp && !withUpscale) {
        if (lutPipeline != VK_NULL_HANDLE) return true;
        if (!makeLayout(false, sizeof(PyroWaveColorParams), &lutLayout)) return false;
        size_t sz = 0;
        const uint32_t *code = lutPlanarCscFragSpv(&sz);
        lutPipeline = buildPipeline(code, sz, lutLayout, renderPass);
        return lutPipeline != VK_NULL_HANDLE;
    }
    if (!withWarp && withUpscale) {
        if (lutUpscalePipeline != VK_NULL_HANDLE) return true;
        if (!makeLayout(false, sizeof(PyroWaveSgsrParams), &lutUpscaleLayout)) return false;
        size_t sz = 0;
        const uint32_t *code = lutSgsrFragSpv(&sz);
        lutUpscalePipeline = buildPipeline(code, sz, lutUpscaleLayout, renderPass);
        return lutUpscalePipeline != VK_NULL_HANDLE;
    }
    if (withWarp && !withUpscale) {
        if (warpLutPipeline != VK_NULL_HANDLE) return true;
        if (!makeLayout(true, sizeof(PyroWaveColorParams), &warpLutLayout)) return false;
        size_t sz = 0;
        const uint32_t *code = warpLutPlanarCscFragSpv(&sz);
        warpLutPipeline = buildPipeline(code, sz, warpLutLayout, renderPass);
        return warpLutPipeline != VK_NULL_HANDLE;
    }
    if (warpLutUpscalePipeline != VK_NULL_HANDLE) return true;
    if (!makeLayout(true, sizeof(PyroWaveSgsrParams), &warpLutUpscaleLayout)) return false;
    size_t sz = 0;
    const uint32_t *code = warpLutSgsrFragSpv(&sz);
    warpLutUpscalePipeline = buildPipeline(code, sz, warpLutUpscaleLayout, renderPass);
    return warpLutUpscalePipeline != VK_NULL_HANDLE;
}

bool Renderer::uploadLutImage(uint32_t size, const float domainMin[3], const float domainMax[3],
                              const uint8_t *rgba16f, size_t byteLen) {
    if (!ensureLutBaseResources()) return false;

    VkImage newImage = VK_NULL_HANDLE;
    VkDeviceMemory newMemory = VK_NULL_HANDLE;
    VkImageView newView = VK_NULL_HANDLE;
    VkBuffer staging = VK_NULL_HANDLE;
    VkDeviceMemory stagingMemory = VK_NULL_HANDLE;
    VkCommandBuffer uploadCmd = VK_NULL_HANDLE;
    VkFence uploadFence = VK_NULL_HANDLE;

    const auto cleanupStaging = [&]() {
        if (uploadFence != VK_NULL_HANDLE) vk.DestroyFence(device, uploadFence, nullptr);
        if (uploadCmd != VK_NULL_HANDLE) lutVk.FreeCommandBuffers(device, drawCommandPool, 1, &uploadCmd);
        if (staging != VK_NULL_HANDLE) lutVk.DestroyBuffer(device, staging, nullptr);
        if (stagingMemory != VK_NULL_HANDLE) vk.FreeMemory(device, stagingMemory, nullptr);
    };
    const auto cleanupNewImage = [&]() {
        if (newView != VK_NULL_HANDLE) vk.DestroyImageView(device, newView, nullptr);
        if (newImage != VK_NULL_HANDLE) vk.DestroyImage(device, newImage, nullptr);
        if (newMemory != VK_NULL_HANDLE) vk.FreeMemory(device, newMemory, nullptr);
    };

    VkImageCreateInfo imageInfo = {VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
    imageInfo.imageType = VK_IMAGE_TYPE_3D;
    imageInfo.format = VK_FORMAT_R16G16B16A16_SFLOAT;
    imageInfo.extent = {size, size, size};
    imageInfo.mipLevels = 1;
    imageInfo.arrayLayers = 1;
    imageInfo.samples = VK_SAMPLE_COUNT_1_BIT;
    imageInfo.tiling = VK_IMAGE_TILING_OPTIMAL;
    imageInfo.usage = VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
    imageInfo.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
    imageInfo.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;
    if (!check(vk.CreateImage(device, &imageInfo, nullptr, &newImage), "vkCreateImage(LUT)")) {
        return false;
    }
    VkMemoryRequirements imgReqs = {};
    vk.GetImageMemoryRequirements(device, newImage, &imgReqs);
    int32_t imgType = lutMemoryType(imgReqs.memoryTypeBits, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT);
    if (imgType < 0) imgType = lutMemoryType(imgReqs.memoryTypeBits, 0);
    if (imgType < 0) {
        cleanupNewImage();
        return false;
    }
    VkMemoryAllocateInfo imgAlloc = {VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
    imgAlloc.allocationSize = imgReqs.size;
    imgAlloc.memoryTypeIndex = static_cast<uint32_t>(imgType);
    if (!check(vk.AllocateMemory(device, &imgAlloc, nullptr, &newMemory), "vkAllocateMemory(LUT)") ||
        !check(vk.BindImageMemory(device, newImage, newMemory, 0), "vkBindImageMemory(LUT)")) {
        cleanupNewImage();
        return false;
    }
    VkImageViewCreateInfo viewInfo = {VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
    viewInfo.image = newImage;
    viewInfo.viewType = VK_IMAGE_VIEW_TYPE_3D;
    viewInfo.format = VK_FORMAT_R16G16B16A16_SFLOAT;
    viewInfo.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    if (!check(vk.CreateImageView(device, &viewInfo, nullptr, &newView), "vkCreateImageView(LUT)")) {
        cleanupNewImage();
        return false;
    }

    VkBufferCreateInfo bufInfo = {VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO};
    bufInfo.size = static_cast<VkDeviceSize>(byteLen);
    bufInfo.usage = VK_BUFFER_USAGE_TRANSFER_SRC_BIT;
    bufInfo.sharingMode = VK_SHARING_MODE_EXCLUSIVE;
    if (!check(lutVk.CreateBuffer(device, &bufInfo, nullptr, &staging), "vkCreateBuffer(LUT staging)")) {
        cleanupStaging();
        cleanupNewImage();
        return false;
    }
    VkMemoryRequirements bufReqs = {};
    lutVk.GetBufferMemoryRequirements(device, staging, &bufReqs);
    const int32_t stagingType = lutMemoryType(
        bufReqs.memoryTypeBits, VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT);
    if (stagingType < 0) {
        cleanupStaging();
        cleanupNewImage();
        return false;
    }
    VkMemoryAllocateInfo stagingAlloc = {VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
    stagingAlloc.allocationSize = bufReqs.size;
    stagingAlloc.memoryTypeIndex = static_cast<uint32_t>(stagingType);
    void *mapped = nullptr;
    if (!check(vk.AllocateMemory(device, &stagingAlloc, nullptr, &stagingMemory), "vkAllocateMemory(LUT staging)") ||
        !check(lutVk.BindBufferMemory(device, staging, stagingMemory, 0), "vkBindBufferMemory(LUT staging)") ||
        !check(lutVk.MapMemory(device, stagingMemory, 0, static_cast<VkDeviceSize>(byteLen), 0, &mapped),
               "vkMapMemory(LUT staging)")) {
        cleanupStaging();
        cleanupNewImage();
        return false;
    }
    std::memcpy(mapped, rgba16f, byteLen);
    lutVk.UnmapMemory(device, stagingMemory);

    VkCommandBufferAllocateInfo cmdAlloc = {VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO};
    cmdAlloc.commandPool = drawCommandPool;
    cmdAlloc.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
    cmdAlloc.commandBufferCount = 1;
    VkFenceCreateInfo fenceInfo = {VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
    if (!check(vk.AllocateCommandBuffers(device, &cmdAlloc, &uploadCmd), "vkAllocateCommandBuffers(LUT)") ||
        !check(vk.CreateFence(device, &fenceInfo, nullptr, &uploadFence), "vkCreateFence(LUT)")) {
        cleanupStaging();
        cleanupNewImage();
        return false;
    }
    VkCommandBufferBeginInfo beginInfo = {VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
    beginInfo.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    if (!check(vk.BeginCommandBuffer(uploadCmd, &beginInfo), "vkBeginCommandBuffer(LUT)")) {
        cleanupStaging();
        cleanupNewImage();
        return false;
    }

    VkImageMemoryBarrier toDst = {VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER};
    toDst.srcAccessMask = 0;
    toDst.dstAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
    toDst.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
    toDst.newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
    toDst.srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    toDst.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    toDst.image = newImage;
    toDst.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    vk.CmdPipelineBarrier(uploadCmd, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT,
                          0, 0, nullptr, 0, nullptr, 1, &toDst);

    VkBufferImageCopy region = {};
    region.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
    region.imageExtent = {size, size, size};
    lutVk.CmdCopyBufferToImage(uploadCmd, staging, newImage, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1, &region);

    VkImageMemoryBarrier toRead = toDst;
    toRead.srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
    toRead.dstAccessMask = VK_ACCESS_SHADER_READ_BIT;
    toRead.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
    toRead.newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
    vk.CmdPipelineBarrier(uploadCmd, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
                          0, 0, nullptr, 0, nullptr, 1, &toRead);

    if (!check(vk.EndCommandBuffer(uploadCmd), "vkEndCommandBuffer(LUT)")) {
        cleanupStaging();
        cleanupNewImage();
        return false;
    }

    VkSubmitInfo submitInfo = {VK_STRUCTURE_TYPE_SUBMIT_INFO};
    submitInfo.commandBufferCount = 1;
    submitInfo.pCommandBuffers = &uploadCmd;
    VkResult subRes = VK_SUCCESS;
    {
        std::lock_guard<std::mutex> lock(queueCount == 2 ? renderQueueMutex : decodeQueueMutex);
        subRes = vk.QueueSubmit(queue, 1, &submitInfo, uploadFence);
    }
    if (subRes != VK_SUCCESS) {
        check(subRes, "vkQueueSubmit(LUT)");
        if (subRes == VK_ERROR_DEVICE_LOST) {
            {
                std::lock_guard<std::mutex> lock(slotMutex);
                failed = true;
            }
            decodeReady.notify_all();
            slotReady.notify_all();
            stopCv.notify_all();
        }
        cleanupStaging();
        cleanupNewImage();
        return false;
    }
    const VkResult waitRes = vk.WaitForFences(device, 1, &uploadFence, VK_TRUE, FENCE_TIMEOUT_NS);
    if (waitRes != VK_SUCCESS) {
        check(waitRes, "vkWaitForFences(LUT)");
        if (waitRes == VK_ERROR_DEVICE_LOST) {
            {
                std::lock_guard<std::mutex> lock(slotMutex);
                failed = true;
            }
            decodeReady.notify_all();
            slotReady.notify_all();
            stopCv.notify_all();
        }
        // Submission succeeded: retain every submitted handle until the fence signals or teardown.
        abandonedLutUploads.push_back(AbandonedLutUpload{
            uploadFence, uploadCmd, staging, stagingMemory, newImage, newView, newMemory});
        return false;
    }
    cleanupStaging();
    drainAbandonedLutUploads(false);

    // Wait for all in-flight draw submissions before retiring the previous LUT image, UBO, or
    // descriptors. If any draw fence wait fails, keep the previous image/UBO/descriptors untouched
    // and discard the unused new image cleanly.
    if (!waitAllDrawFences()) {
        cleanupNewImage();
        return false;
    }
    destroyLutImage();
    lutImage = newImage;
    lutMemory = newMemory;
    lutView = newView;

    LutUniformParams params = {};
    params.domainMinSize[0] = domainMin[0];
    params.domainMinSize[1] = domainMin[1];
    params.domainMinSize[2] = domainMin[2];
    params.domainMinSize[3] = static_cast<float>(size);
    params.domainInvSpan[0] = 1.0f / (domainMax[0] - domainMin[0]);
    params.domainInvSpan[1] = 1.0f / (domainMax[1] - domainMin[1]);
    params.domainInvSpan[2] = 1.0f / (domainMax[2] - domainMin[2]);
    params.domainInvSpan[3] = 0.0f;
    std::memcpy(lutUboMapped, &params, sizeof(params));

    VkDescriptorImageInfo imgDesc = {};
    imgDesc.imageView = lutView;
    imgDesc.imageLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
    VkDescriptorBufferInfo uboDesc = {};
    uboDesc.buffer = lutUbo;
    uboDesc.offset = 0;
    uboDesc.range = sizeof(LutUniformParams);
    VkWriteDescriptorSet writes[2] = {};
    writes[0].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
    writes[0].dstSet = lutSet;
    writes[0].dstBinding = 0;
    writes[0].descriptorCount = 1;
    writes[0].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
    writes[0].pImageInfo = &imgDesc;
    writes[1].sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET;
    writes[1].dstSet = lutSet;
    writes[1].dstBinding = 1;
    writes[1].descriptorCount = 1;
    writes[1].descriptorType = VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER;
    writes[1].pBufferInfo = &uboDesc;
    vk.UpdateDescriptorSets(device, 2, writes, 0, nullptr);
    LOGI("PyroWave 3D LUT uploaded (%ux%ux%u RGBA16F)", size, size, size);
    return true;
}

bool Renderer::applyPendingLut() {
    PendingColorLut update;
    {
        std::lock_guard<std::mutex> lock(slotMutex);
        if (!pendingLut.hasUpdate) return false;
        update = std::move(pendingLut);
        pendingLut = PendingColorLut();
    }
    if (update.enabledOnly) {
        if (!lutUploaded || lutEnabled == update.enabled) {
            lutEnabled = update.enabled;
            return false;
        }
        lutEnabled = update.enabled;
        colorLutActiveAtomic.store(lutActive(), std::memory_order_relaxed);
        return true;
    }
    if (update.clear) {
        const bool hadLut = lutUploaded || lutImage != VK_NULL_HANDLE || lutEnabled;
        const int resultState = update.fail ? kLutStatusFailed : kLutStatusNone;
        lutUploaded = false;
        lutEnabled = false;
        lutForHdr = false;
        lutRevision = update.revision;
        colorLutActiveAtomic.store(false, std::memory_order_relaxed);
        if (!hadLut) {
            // Already-empty clear: zero draw-fence waits.
            publishLutStatus(update.revision, resultState);
            return false;
        }
        if (waitAllDrawFences()) {
            destroyLutImage();
            drainAbandonedLutUploads(false);
        }
        publishLutStatus(update.revision, resultState);
        return true;
    }
    // Immediately bypass any previous display's LUT before uploading so a failed replacement can
    // never leave another display's calibration active.
    const bool wasActive = lutActive();
    lutUploaded = false;
    lutEnabled = false;
    lutForHdr = false;
    lutRevision = update.revision;
    colorLutActiveAtomic.store(false, std::memory_order_relaxed);
    if (!uploadLutImage(update.size, update.domainMin, update.domainMax,
                        update.rgba16f.data(), update.rgba16f.size())) {
        if (lutImage != VK_NULL_HANDLE && waitAllDrawFences()) {
            destroyLutImage();
            drainAbandonedLutUploads(false);
        }
        publishLutStatus(update.revision, kLutStatusFailed);
        return wasActive;
    }
    int status = kLutStatusUploaded;
    if (renderPass != VK_NULL_HANDLE && setLayout != VK_NULL_HANDLE) {
        const bool withWarp = warpApi.load(std::memory_order_acquire) != nullptr &&
                              warpSetLayout != VK_NULL_HANDLE;
        const bool withUpscale = upscaleMode == UPSCALE_SGSR && upscalePipeline != VK_NULL_HANDLE;
        if (!ensureLutPipelines(withWarp, withUpscale)) {
            if (waitAllDrawFences()) {
                destroyLutImage();
            }
            publishLutStatus(update.revision, kLutStatusFailed);
            return wasActive;
        }
        status = kLutStatusActive;
    }
    lutUploaded = true;
    lutForHdr = update.forHdr;
    lutEnabled = update.enabled;
    colorLutActiveAtomic.store(lutActive(), std::memory_order_relaxed);
    publishLutStatus(update.revision, status);
    return true;
}

void Renderer::drainAbandonedLutUploads(bool forceDestroy) {
    auto it = abandonedLutUploads.begin();
    while (it != abandonedLutUploads.end()) {
        const bool done = forceDestroy ||
                          (it->fence != VK_NULL_HANDLE &&
                           vk.WaitForFences(device, 1, &it->fence, VK_TRUE, 0) == VK_SUCCESS);
        if (!done) {
            ++it;
            continue;
        }
        if (it->fence != VK_NULL_HANDLE) vk.DestroyFence(device, it->fence, nullptr);
        if (it->cmd != VK_NULL_HANDLE && drawCommandPool != VK_NULL_HANDLE &&
            lutVk.FreeCommandBuffers != nullptr) {
            lutVk.FreeCommandBuffers(device, drawCommandPool, 1, &it->cmd);
        }
        if (it->staging != VK_NULL_HANDLE && lutVk.DestroyBuffer != nullptr) {
            lutVk.DestroyBuffer(device, it->staging, nullptr);
        }
        if (it->stagingMemory != VK_NULL_HANDLE) vk.FreeMemory(device, it->stagingMemory, nullptr);
        if (it->view != VK_NULL_HANDLE) vk.DestroyImageView(device, it->view, nullptr);
        if (it->image != VK_NULL_HANDLE) vk.DestroyImage(device, it->image, nullptr);
        if (it->memory != VK_NULL_HANDLE) vk.FreeMemory(device, it->memory, nullptr);
        it = abandonedLutUploads.erase(it);
    }
}

void Renderer::destroyLutImage() {
    if (lutView != VK_NULL_HANDLE) vk.DestroyImageView(device, lutView, nullptr);
    if (lutImage != VK_NULL_HANDLE) vk.DestroyImage(device, lutImage, nullptr);
    if (lutMemory != VK_NULL_HANDLE) vk.FreeMemory(device, lutMemory, nullptr);
    lutView = VK_NULL_HANDLE;
    lutImage = VK_NULL_HANDLE;
    lutMemory = VK_NULL_HANDLE;
}

void Renderer::destroyLutResources(bool deviceIdle) {
    drainAbandonedLutUploads(deviceIdle);
    if (!deviceIdle) {
        // Device idle was not confirmed; do not destroy LUT objects that in-flight GPU work may still reference.
        lutUploaded = false;
        lutEnabled = false;
        lutForHdr = false;
        colorLutActiveAtomic.store(false, std::memory_order_relaxed);
        return;
    }
    destroyLutImage();
    if (lutPipeline != VK_NULL_HANDLE) vk.DestroyPipeline(device, lutPipeline, nullptr);
    if (lutUpscalePipeline != VK_NULL_HANDLE) vk.DestroyPipeline(device, lutUpscalePipeline, nullptr);
    if (warpLutPipeline != VK_NULL_HANDLE) vk.DestroyPipeline(device, warpLutPipeline, nullptr);
    if (warpLutUpscalePipeline != VK_NULL_HANDLE) vk.DestroyPipeline(device, warpLutUpscalePipeline, nullptr);
    if (lutLayout != VK_NULL_HANDLE) vk.DestroyPipelineLayout(device, lutLayout, nullptr);
    if (lutUpscaleLayout != VK_NULL_HANDLE) vk.DestroyPipelineLayout(device, lutUpscaleLayout, nullptr);
    if (warpLutLayout != VK_NULL_HANDLE) vk.DestroyPipelineLayout(device, warpLutLayout, nullptr);
    if (warpLutUpscaleLayout != VK_NULL_HANDLE) vk.DestroyPipelineLayout(device, warpLutUpscaleLayout, nullptr);
    if (lutUboMapped != nullptr && lutUboMemory != VK_NULL_HANDLE && lutVk.UnmapMemory != nullptr) {
        lutVk.UnmapMemory(device, lutUboMemory);
    }
    if (lutUbo != VK_NULL_HANDLE && lutVk.DestroyBuffer != nullptr) lutVk.DestroyBuffer(device, lutUbo, nullptr);
    if (lutUboMemory != VK_NULL_HANDLE) vk.FreeMemory(device, lutUboMemory, nullptr);
    if (lutPool != VK_NULL_HANDLE) vk.DestroyDescriptorPool(device, lutPool, nullptr);
    if (lutSetLayout != VK_NULL_HANDLE) vk.DestroyDescriptorSetLayout(device, lutSetLayout, nullptr);
    if (lutSampler != VK_NULL_HANDLE) vk.DestroySampler(device, lutSampler, nullptr);
    lutPipeline = VK_NULL_HANDLE;
    lutUpscalePipeline = VK_NULL_HANDLE;
    warpLutPipeline = VK_NULL_HANDLE;
    warpLutUpscalePipeline = VK_NULL_HANDLE;
    lutLayout = VK_NULL_HANDLE;
    lutUpscaleLayout = VK_NULL_HANDLE;
    warpLutLayout = VK_NULL_HANDLE;
    warpLutUpscaleLayout = VK_NULL_HANDLE;
    lutUboMapped = nullptr;
    lutUbo = VK_NULL_HANDLE;
    lutUboMemory = VK_NULL_HANDLE;
    lutSet = VK_NULL_HANDLE;
    lutPool = VK_NULL_HANDLE;
    lutSetLayout = VK_NULL_HANDLE;
    lutSampler = VK_NULL_HANDLE;
    lutUploaded = false;
    lutEnabled = false;
    lutForHdr = false;
    colorLutActiveAtomic.store(false, std::memory_order_relaxed);
}

}  // namespace pyrowave_renderer
