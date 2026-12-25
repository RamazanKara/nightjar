LOCAL_PATH := $(call my-dir)

# Frame generation for renderers that draw with Vulkan (docs/designs/42-frame-generation.md); the
# passes are the ones every platform shares
FRAME_GEN_SOURCES := \
    ../frame_gen/passes.S \
    ../frame_gen/qcom_motion.cpp \
    ../frame_gen/self_test.cpp \
    ../frame_gen/vulkan_frame_gen.cpp \
    ../frame_gen/vulkan_frame_gen_setup.cpp
FRAME_GEN_INCLUDES := $(LOCAL_PATH)/../../../../../protocol/desktop-media/src/frame_gen

include $(CLEAR_VARS)

LOCAL_MODULE := vulkan_renderer
LOCAL_SRC_FILES := \
    frame_pacer.cpp \
    frame_pacer_phase.cpp \
    frame_pacer_timeline.cpp \
    li_compat.cpp \
    ndk_api.cpp \
    pacer_trace.cpp \
    perf_hint.cpp \
    present_scheduler.cpp \
    vk_api.cpp \
    vulkan_bridge.cpp \
    vulkan_renderer.cpp \
    vulkan_renderer_frame.cpp \
    vulkan_renderer_frame_gen.cpp \
    vulkan_renderer_lifecycle.cpp \
    vulkan_renderer_linear.cpp \
    vulkan_renderer_loop.cpp \
    vulkan_renderer_lut.cpp \
    vulkan_renderer_swapchain.cpp \
    vulkan_renderer_warp_import.cpp \
    $(FRAME_GEN_SOURCES)

LOCAL_C_INCLUDES := $(LOCAL_PATH) $(FRAME_GEN_INCLUDES)
ifeq ($(TARGET_ARCH_ABI),arm64-v8a)
LOCAL_C_INCLUDES += $(LOCAL_PATH)/../adrenotools/include
endif
LOCAL_CPPFLAGS += -std=c++17 -Wall -DVKR_FRAME_PACER_SEPARATE_TUS -include $(LOCAL_PATH)/li_compat.h

# Vulkan and the API 26+ NDK libraries are loaded at runtime (see ndk_api.h and vk_api.h),
# since the app's native code is built for API 25 and not every device has them
LOCAL_LDLIBS := -llog -landroid -ldl -lEGL -lGLESv3

include $(BUILD_SHARED_LIBRARY)
