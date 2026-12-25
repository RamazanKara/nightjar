// The Vulkan functions frame generation calls, looked up from the renderer's own device: the
// Vulkan video renderer and the PyroWave renderer each load Vulkan their own way.
#pragma once

#ifndef VK_NO_PROTOTYPES
#define VK_NO_PROTOTYPES
#endif
#ifndef VK_USE_PLATFORM_ANDROID_KHR
#define VK_USE_PLATFORM_ANDROID_KHR
#endif
#include <vulkan/vulkan.h>

#define FRAME_GEN_INSTANCE_FUNCTIONS(X) \
    X(vkGetPhysicalDeviceProperties) \
    X(vkGetPhysicalDeviceMemoryProperties) \
    X(vkGetPhysicalDeviceQueueFamilyProperties) \
    X(vkGetDeviceProcAddr)

#define FRAME_GEN_DEVICE_FUNCTIONS(X) \
    X(vkAllocateCommandBuffers) \
    X(vkAllocateDescriptorSets) \
    X(vkAllocateMemory) \
    X(vkBeginCommandBuffer) \
    X(vkBindBufferMemory) \
    X(vkBindImageMemory) \
    X(vkCmdBeginRenderPass) \
    X(vkCmdBindDescriptorSets) \
    X(vkCmdBindPipeline) \
    X(vkCmdBlitImage) \
    X(vkCmdCopyBufferToImage) \
    X(vkCmdCopyImageToBuffer) \
    X(vkCmdDispatch) \
    X(vkCmdDraw) \
    X(vkCmdEndRenderPass) \
    X(vkCmdPipelineBarrier) \
    X(vkCmdPushConstants) \
    X(vkCmdResetQueryPool) \
    X(vkCmdSetScissor) \
    X(vkCmdSetViewport) \
    X(vkCmdWriteTimestamp) \
    X(vkCreateBuffer) \
    X(vkCreateCommandPool) \
    X(vkCreateComputePipelines) \
    X(vkCreateDescriptorPool) \
    X(vkCreateDescriptorSetLayout) \
    X(vkCreateFence) \
    X(vkCreateFramebuffer) \
    X(vkCreateGraphicsPipelines) \
    X(vkCreateImage) \
    X(vkCreateImageView) \
    X(vkCreatePipelineLayout) \
    X(vkCreateQueryPool) \
    X(vkCreateRenderPass) \
    X(vkCreateSampler) \
    X(vkCreateShaderModule) \
    X(vkDestroyBuffer) \
    X(vkDestroyCommandPool) \
    X(vkDestroyDescriptorPool) \
    X(vkDestroyDescriptorSetLayout) \
    X(vkDestroyFence) \
    X(vkDestroyFramebuffer) \
    X(vkDestroyImage) \
    X(vkDestroyImageView) \
    X(vkDestroyPipeline) \
    X(vkDestroyPipelineLayout) \
    X(vkDestroyQueryPool) \
    X(vkDestroyRenderPass) \
    X(vkDestroySampler) \
    X(vkDestroyShaderModule) \
    X(vkEndCommandBuffer) \
    X(vkFreeMemory) \
    X(vkGetBufferMemoryRequirements) \
    X(vkGetFenceStatus) \
    X(vkGetImageMemoryRequirements) \
    X(vkGetQueryPoolResults) \
    X(vkMapMemory) \
    X(vkQueueSubmit) \
    X(vkResetCommandBuffer) \
    X(vkResetFences) \
    X(vkUpdateDescriptorSets) \
    X(vkWaitForFences)

// Only for a driver's search, whose answers come in hardware buffers
#define FRAME_GEN_OPTIONAL_FUNCTIONS(X) \
    X(vkGetAndroidHardwareBufferPropertiesANDROID)

namespace framegen {

struct VulkanFunctions {
#define FRAME_GEN_DECLARE(name) PFN_##name name = nullptr;
    FRAME_GEN_INSTANCE_FUNCTIONS(FRAME_GEN_DECLARE)
    FRAME_GEN_DEVICE_FUNCTIONS(FRAME_GEN_DECLARE)
    FRAME_GEN_OPTIONAL_FUNCTIONS(FRAME_GEN_DECLARE)
#undef FRAME_GEN_DECLARE

    // The name of a function that is missing, or null with all of them there.
    const char* load(PFN_vkGetInstanceProcAddr lookUp, VkInstance instance, VkDevice device) {
#define FRAME_GEN_LOAD(name) \
        name = reinterpret_cast<PFN_##name>(lookUp(instance, #name)); \
        if (!name) return #name;
        FRAME_GEN_INSTANCE_FUNCTIONS(FRAME_GEN_LOAD)
#undef FRAME_GEN_LOAD
#define FRAME_GEN_LOAD(name) \
        name = reinterpret_cast<PFN_##name>(vkGetDeviceProcAddr(device, #name)); \
        if (!name) return #name;
        FRAME_GEN_DEVICE_FUNCTIONS(FRAME_GEN_LOAD)
#undef FRAME_GEN_LOAD
#define FRAME_GEN_LOAD(name) name = reinterpret_cast<PFN_##name>(vkGetDeviceProcAddr(device, #name));
        FRAME_GEN_OPTIONAL_FUNCTIONS(FRAME_GEN_LOAD)
#undef FRAME_GEN_LOAD
        return nullptr;
    }
};

}  // namespace framegen
