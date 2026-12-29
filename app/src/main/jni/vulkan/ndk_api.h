#pragma once
// Modified 2026-12-30 for RamazanKara/Rubylight to load HDR dataspace queries at runtime.

// The app builds native code against API 25, but the Vulkan renderer needs NDK functions
// from API 26-34. They are looked up at runtime so the library still loads on API 25
// devices, where the Java side never enables the Vulkan renderer.

#include <jni.h>
#include <android/hardware_buffer.h>
#include <android/choreographer.h>
#include <android/native_window.h>
#include <android/surface_control.h>
#include <media/NdkImage.h>
#include <media/NdkImageReader.h>
#include <sys/types.h>

// From android/performance_hint.h (API 33), which declares its functions only for API 33 builds
struct APerformanceHintManager;
struct APerformanceHintSession;

struct NdkApi {
    // libnativewindow.so (API 26)
    void (*AHardwareBuffer_acquire)(AHardwareBuffer* buffer);
    void (*AHardwareBuffer_release)(AHardwareBuffer* buffer);
    void (*AHardwareBuffer_describe)(const AHardwareBuffer* buffer, AHardwareBuffer_Desc* outDesc);
    jobject (*ANativeWindow_toSurface)(JNIEnv* env, ANativeWindow* window);
    // Optional (API 28): HDR on a swapchain whose colour space the loader cannot list
    int32_t (*ANativeWindow_setBuffersDataSpace)(ANativeWindow* window, int32_t dataSpace);
    int32_t (*ANativeWindow_getBuffersDataSpace)(ANativeWindow* window);
    // Optional (API 26-29): a buffer of our own on a layer above the window (vulkan_renderer_linear.cpp)
    int (*AHardwareBuffer_allocate)(const AHardwareBuffer_Desc* desc, AHardwareBuffer** outBuffer);
    int (*AHardwareBuffer_isSupported)(const AHardwareBuffer_Desc* desc);
    int (*AHardwareBuffer_lock)(AHardwareBuffer* buffer, uint64_t usage, int32_t fence, const ARect* rect,
                                void** outVirtualAddress);
    int (*AHardwareBuffer_unlock)(AHardwareBuffer* buffer, int32_t* fence);
    ASurfaceControl* (*ASurfaceControl_createFromWindow)(ANativeWindow* parent, const char* debugName);
    void (*ASurfaceControl_release)(ASurfaceControl* control);
    ASurfaceTransaction* (*ASurfaceTransaction_create)();
    void (*ASurfaceTransaction_delete)(ASurfaceTransaction* transaction);
    void (*ASurfaceTransaction_apply)(ASurfaceTransaction* transaction);
    void (*ASurfaceTransaction_reparent)(ASurfaceTransaction* transaction, ASurfaceControl* control,
                                         ASurfaceControl* newParent);
    void (*ASurfaceTransaction_setVisibility)(ASurfaceTransaction* transaction, ASurfaceControl* control,
                                              ASurfaceTransactionVisibility visibility);
    void (*ASurfaceTransaction_setBuffer)(ASurfaceTransaction* transaction, ASurfaceControl* control,
                                          AHardwareBuffer* buffer, int acquireFenceFd);
    void (*ASurfaceTransaction_setGeometry)(ASurfaceTransaction* transaction, ASurfaceControl* control,
                                            const ARect& source, const ARect& destination, int32_t transform);
    void (*ASurfaceTransaction_setBufferTransparency)(ASurfaceTransaction* transaction, ASurfaceControl* control,
                                                      ASurfaceTransactionTransparency transparency);
    void (*ASurfaceTransaction_setBufferDataSpace)(ASurfaceTransaction* transaction, ASurfaceControl* control,
                                                   ADataSpace dataSpace);
    // Optional (API 29): a time for each picture, and what became of it (pyrowave-renderer/direct_screen.cpp)
    void (*ASurfaceTransaction_setDesiredPresentTime)(ASurfaceTransaction* transaction, int64_t timeNs);
    void (*ASurfaceTransaction_setOnComplete)(ASurfaceTransaction* transaction, void* context,
                                              ASurfaceTransaction_OnComplete done);
    void (*ASurfaceTransaction_setHdrMetadata_smpte2086)(ASurfaceTransaction* transaction, ASurfaceControl* control,
                                                         AHdrMetadata_smpte2086* metadata);
    void (*ASurfaceTransaction_setHdrMetadata_cta861_3)(ASurfaceTransaction* transaction, ASurfaceControl* control,
                                                        AHdrMetadata_cta861_3* metadata);
    int (*ASurfaceTransactionStats_getPresentFenceFd)(ASurfaceTransactionStats* stats);
    int (*ASurfaceTransactionStats_getPreviousReleaseFenceFd)(ASurfaceTransactionStats* stats,
                                                              ASurfaceControl* control);

    // libmediandk.so (API 24-26)
    media_status_t (*AImageReader_newWithUsage)(int32_t width, int32_t height, int32_t format,
                                                uint64_t usage, int32_t maxImages, AImageReader** reader);
    void (*AImageReader_delete)(AImageReader* reader);
    media_status_t (*AImageReader_getWindow)(AImageReader* reader, ANativeWindow** window);
    media_status_t (*AImageReader_setImageListener)(AImageReader* reader, AImageReader_ImageListener* listener);
    media_status_t (*AImageReader_acquireNextImage)(AImageReader* reader, AImage** image);
    // Optional (API 26): leaves waiting for the decoder to the caller, outside the reader's lock
    media_status_t (*AImageReader_acquireNextImageAsync)(AImageReader* reader, AImage** image, int* acquireFenceFd);
    void (*AImage_delete)(AImage* image);
    media_status_t (*AImage_getHardwareBuffer)(const AImage* image, AHardwareBuffer** buffer);
    media_status_t (*AImage_getTimestamp)(const AImage* image, int64_t* timestampNs);
    media_status_t (*AImage_getCropRect)(const AImage* image, AImageCropRect* rect);
    // Optional (API 34): the decoder's tag on the actual image being sampled.
    media_status_t (*AImage_getDataSpace)(const AImage* image, int32_t* dataSpace);

    // libandroid.so (API 24-30)
    AChoreographer* (*AChoreographer_getInstance)();
    void (*AChoreographer_postFrameCallback64)(AChoreographer* choreographer,
                                               AChoreographer_frameCallback64 callback, void* data);
    // Optional (API 30)
    void (*AChoreographer_registerRefreshRateCallback)(AChoreographer* choreographer,
                                                       AChoreographer_refreshRateCallback callback, void* data);
    void (*AChoreographer_unregisterRefreshRateCallback)(AChoreographer* choreographer,
                                                         AChoreographer_refreshRateCallback callback, void* data);

    // Optional (API 33): performance hint sessions (see perf_hint.h)
    APerformanceHintManager* (*APerformanceHint_getManager)();
    APerformanceHintSession* (*APerformanceHint_createSession)(APerformanceHintManager* manager,
                                                               const int32_t* threadIds, size_t size,
                                                               int64_t initialTargetWorkDurationNanos);
    int (*APerformanceHint_reportActualWorkDuration)(APerformanceHintSession* session, int64_t actualDurationNanos);
    void (*APerformanceHint_closeSession)(APerformanceHintSession* session);
    // Optional (API 34)
    int (*APerformanceHint_setThreads)(APerformanceHintSession* session, const pid_t* threadIds, size_t size);

    // All of the functions for a layer above the window
    bool hasSurfaceLayers() const {
        return AHardwareBuffer_allocate && AHardwareBuffer_isSupported && AHardwareBuffer_lock &&
               AHardwareBuffer_unlock && ASurfaceControl_createFromWindow && ASurfaceControl_release &&
               ASurfaceTransaction_create && ASurfaceTransaction_delete && ASurfaceTransaction_apply &&
               ASurfaceTransaction_reparent && ASurfaceTransaction_setVisibility && ASurfaceTransaction_setBuffer &&
               ASurfaceTransaction_setGeometry && ASurfaceTransaction_setBufferTransparency &&
               ASurfaceTransaction_setBufferDataSpace;
    }

    // And those that hand it one picture after another
    bool hasSurfacePresents() const {
        return hasSurfaceLayers() && ASurfaceTransaction_setDesiredPresentTime && ASurfaceTransaction_setOnComplete &&
               ASurfaceTransaction_setHdrMetadata_smpte2086 && ASurfaceTransaction_setHdrMetadata_cta861_3 &&
               ASurfaceTransactionStats_getPresentFenceFd && ASurfaceTransactionStats_getPreviousReleaseFenceFd;
    }
};

// Loads the functions above. Returns nullptr if a required one is missing.
const NdkApi* loadNdkApi();
