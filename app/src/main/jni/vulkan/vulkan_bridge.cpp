// Modified 2026-12-30 for RamazanKara/Rubylight to report HDR dataspace mismatches.
#include <jni.h>
#include <android/native_window_jni.h>
#include <vector>

#include "output_format.h"
#include "vulkan_renderer.h"

using vkr::RendererConfig;
using vkr::VulkanRenderer;

namespace {
    VulkanRenderer* fromHandle(jlong handle) {
        return reinterpret_cast<VulkanRenderer*>(handle);
    }

    std::string toStdString(JNIEnv* env, jstring string) {
        std::string value;
        if (string) {
            const char* chars = env->GetStringUTFChars(string, nullptr);
            if (chars) {
                value = chars;
                env->ReleaseStringUTFChars(string, chars);
            }
        }
        return value;
    }
}

extern "C" JNIEXPORT jboolean JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeProbe(JNIEnv*, jclass) {
    return VulkanRenderer::probe() ? JNI_TRUE : JNI_FALSE;
}

extern "C" JNIEXPORT jboolean JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeProbeCustom(
        JNIEnv* env, jclass, jstring customHooksDir, jstring customDriverDir, jstring customDriverName) {
    return VulkanRenderer::probe(toStdString(env, customHooksDir),
                                 toStdString(env, customDriverDir),
                                 toStdString(env, customDriverName)) ? JNI_TRUE : JNI_FALSE;
}

extern "C" JNIEXPORT jboolean JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeProbedHdrColorSpaces(JNIEnv*, jclass) {
    return VulkanRenderer::probedHdrColorSpaces() ? JNI_TRUE : JNI_FALSE;
}

extern "C" JNIEXPORT jstring JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeLastError(JNIEnv* env, jclass) {
    return env->NewStringUTF(VulkanRenderer::lastError().c_str());
}

extern "C" JNIEXPORT jstring JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeFatalReason(JNIEnv* env, jclass, jlong handle) {
    VulkanRenderer* renderer = fromHandle(handle);
    if (!renderer || !renderer->fatal()) {
        return nullptr;
    }
    return env->NewStringUTF(renderer->fatalReason().c_str());
}

extern "C" JNIEXPORT jlong JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeCreate(
        JNIEnv* env, jclass, jobject outputSurface, jint streamWidth, jint streamHeight, jint streamFps,
        jint framePacing, jint jitterBuffer, jint ditherMode, jint colorspace, jboolean fullRange, jboolean tenBit,
        jboolean hlg, jfloat displayRefreshHz, jstring codec, jstring decoderName, jstring traceDirectory,
        jboolean frontBuffer, jstring linearMark, jint appVersion, jlong frameWarpApi,
        jlong frameGenApi,
        jstring customHooksDir, jstring customDriverDir, jstring customDriverName) {
    if (!outputSurface) {
        return 0;
    }
    ANativeWindow* output = ANativeWindow_fromSurface(env, outputSurface);
    if (!output) {
        return 0;
    }

    RendererConfig config;
    config.streamWidth = streamWidth;
    config.streamHeight = streamHeight;
    config.streamFps = streamFps;
    config.framePacing = framePacing;
    config.jitterBuffer = jitterBuffer;
    config.ditherMode = ditherMode;
    config.colorspace = colorspace;
    config.fullRange = fullRange;
    config.tenBit = tenBit;
    config.hdrTransfer = hlg ? vkr::kHdrTransferHlg : vkr::kHdrTransferPq;
    config.displayRefreshHz = displayRefreshHz;
    config.frontBuffer = frontBuffer;
    config.linearMark = toStdString(env, linearMark);
    config.appVersion = appVersion;
    // Null unless the stream draws Frame Warp (and the table is one this build knows)
    config.frameWarp = frameWarpApiFrom(frameWarpApi);
    config.frameGen = frameGenApiFrom(frameGenApi);
    config.codec = toStdString(env, codec);
    config.decoderName = toStdString(env, decoderName);
    config.traceDirectory = toStdString(env, traceDirectory);
    config.customDriverHooksDir = toStdString(env, customHooksDir);
    config.customDriverDir = toStdString(env, customDriverDir);
    config.customDriverName = toStdString(env, customDriverName);

    std::unique_ptr<VulkanRenderer> renderer = VulkanRenderer::create(output, config);

    // The renderer holds its own reference
    ANativeWindow_release(output);
    return reinterpret_cast<jlong>(renderer.release());
}

extern "C" JNIEXPORT jobject JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeGetDecoderSurface(JNIEnv* env, jclass, jlong handle) {
    const NdkApi* ndk = loadNdkApi();
    VulkanRenderer* renderer = fromHandle(handle);
    if (!ndk || !renderer || !renderer->decoderWindow()) {
        return nullptr;
    }
    return ndk->ANativeWindow_toSurface(env, renderer->decoderWindow());
}

extern "C" JNIEXPORT void JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeSetHdrMode(
        JNIEnv* env, jclass, jlong handle, jboolean enabled, jbyteArray metadata) {
    VulkanRenderer* renderer = fromHandle(handle);
    if (!renderer) {
        return;
    }

    if (metadata) {
        jsize length = env->GetArrayLength(metadata);
        jbyte* bytes = env->GetByteArrayElements(metadata, nullptr);
        if (bytes) {
            renderer->setHdrMode(enabled, reinterpret_cast<const uint8_t*>(bytes), static_cast<size_t>(length));
            env->ReleaseByteArrayElements(metadata, bytes, JNI_ABORT);
        }
    }
    else {
        renderer->setHdrMode(enabled, nullptr, 0);
    }
}

extern "C" JNIEXPORT void JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeSetJitterBuffer(JNIEnv*, jclass, jlong handle, jint jitterBuffer) {
    VulkanRenderer* renderer = fromHandle(handle);
    if (renderer) {
        renderer->setJitterBuffer(static_cast<vkr::JitterBuffer>(jitterBuffer));
    }
}

extern "C" JNIEXPORT void JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeSetAdaptiveRefresh(JNIEnv*, jclass, jlong handle,
                                                                             jboolean adaptive) {
    VulkanRenderer* renderer = fromHandle(handle);
    if (renderer) {
        renderer->setAdaptiveRefresh(adaptive);
    }
}

extern "C" JNIEXPORT void JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeSetStreamFrameRateMilliHz(JNIEnv*, jclass, jlong handle,
                                                                                      jint fpsMilliHz) {
    VulkanRenderer* renderer = fromHandle(handle);
    if (renderer) {
        renderer->setStreamFrameRateMilliHz(fpsMilliHz);
    }
}

extern "C" JNIEXPORT void JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeSetVsyncOffset(JNIEnv*, jclass, jlong handle,
                                                                          jlong offsetNs) {
    VulkanRenderer* renderer = fromHandle(handle);
    if (renderer) {
        renderer->setVsyncOffsetNs(offsetNs);
    }
}

extern "C" JNIEXPORT void JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeNoteReceived(
        JNIEnv*, jclass, jlong handle, jlong hostPtsUs, jlong receiveUs, jlong enqueueUs, jchar hostProcessingLatency,
        jlong sessionNowUs, jint bytes) {
    VulkanRenderer* renderer = fromHandle(handle);
    if (renderer) {
        renderer->noteReceived(hostPtsUs * 1000, receiveUs * 1000, enqueueUs * 1000,
                               static_cast<int64_t>(hostProcessingLatency) * 100'000, sessionNowUs * 1000,
                               static_cast<uint32_t>(bytes));
    }
}

extern "C" JNIEXPORT void JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeNoteHdr10Plus(
        JNIEnv* env, jclass, jlong handle, jlong hostPtsUs, jbyteArray t35) {
    VulkanRenderer* renderer = fromHandle(handle);
    if (!renderer) {
        return;
    }
    // Called only when the metadata changes; avoid heap allocation for typical T.35 payloads.
    const jsize len = t35 ? env->GetArrayLength(t35) : 0;
    uint8_t stackBuf[256];
    std::vector<uint8_t> heapBuf;
    uint8_t* bytes = nullptr;
    if (len > 0) {
        if (len <= static_cast<jsize>(sizeof(stackBuf))) {
            bytes = stackBuf;
        } else {
            heapBuf.resize(static_cast<size_t>(len));
            bytes = heapBuf.data();
        }
        env->GetByteArrayRegion(t35, 0, len, reinterpret_cast<jbyte*>(bytes));
    }
    renderer->noteHdr10Plus(hostPtsUs * 1000, bytes, static_cast<size_t>(len > 0 ? len : 0));
}

extern "C" JNIEXPORT jint JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeHdr10PlusState(JNIEnv*, jclass, jlong handle) {
    VulkanRenderer* renderer = fromHandle(handle);
    return renderer ? renderer->hdr10PlusState() : VulkanRenderer::kHdr10PlusNone;
}

extern "C" JNIEXPORT jint JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeTakePresentedFrames(JNIEnv*, jclass, jlong handle) {
    VulkanRenderer* renderer = fromHandle(handle);
    return renderer ? static_cast<jint>(renderer->takePresentedFrames()) : 0;
}

extern "C" JNIEXPORT jboolean JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeTakeDrawCounts(JNIEnv* env, jclass, jlong handle,
                                                                           jlongArray out) {
    VulkanRenderer* renderer = fromHandle(handle);
    if (!renderer || !out || env->GetArrayLength(out) < 5) {
        return JNI_FALSE;
    }
    const vkr::DrawCounts::Taken counts = renderer->takeDrawCounts();
    const jlong values[5] = {counts.queueOverflows, counts.pacerSkips, counts.failedDraws, counts.acquireTimeouts,
                             renderer->presentsTimed()};
    env->SetLongArrayRegion(out, 0, 5, values);
    return JNI_TRUE;
}

extern "C" JNIEXPORT jboolean JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeIsFrontBufferUnavailable(JNIEnv*, jclass, jlong handle) {
    VulkanRenderer* renderer = fromHandle(handle);
    return renderer && renderer->frontBufferUnavailable() ? JNI_TRUE : JNI_FALSE;
}

extern "C" JNIEXPORT jboolean JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeIsFrontBufferActive(JNIEnv*, jclass, jlong handle) {
    VulkanRenderer* renderer = fromHandle(handle);
    return renderer && renderer->frontBufferActive() ? JNI_TRUE : JNI_FALSE;
}

extern "C" JNIEXPORT jboolean JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativePictureInWindow(JNIEnv*, jclass, jlong handle) {
    VulkanRenderer* renderer = fromHandle(handle);
    return renderer && renderer->pictureInWindow() ? JNI_TRUE : JNI_FALSE;
}

extern "C" JNIEXPORT jboolean JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeIsFrontBufferCompressionUnconfirmed(
        JNIEnv*, jclass, jlong handle) {
    VulkanRenderer* renderer = fromHandle(handle);
    return renderer && renderer->frontBufferCompressionUnconfirmed() ? JNI_TRUE : JNI_FALSE;
}

extern "C" JNIEXPORT jboolean JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeIsHdrToneMapped(JNIEnv*, jclass, jlong handle) {
    VulkanRenderer* renderer = fromHandle(handle);
    return renderer && renderer->hdrToneMapped() ? JNI_TRUE : JNI_FALSE;
}

extern "C" JNIEXPORT jboolean JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeHasHdrDataspaceMismatch(JNIEnv*, jclass, jlong handle) {
    VulkanRenderer* renderer = fromHandle(handle);
    return renderer && renderer->hdrDataspaceMismatch() ? JNI_TRUE : JNI_FALSE;
}

extern "C" JNIEXPORT jboolean JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeDrawsFrameWarp(JNIEnv*, jclass, jlong handle) {
    VulkanRenderer* renderer = fromHandle(handle);
    return renderer && renderer->drawsFrameWarp() ? JNI_TRUE : JNI_FALSE;
}

// {state, why it is off, search, GPU time a picture in ns, predicted pictures since the last call, whether the
// screen has refreshes for them (-1 unknown), width and height searched,
// 1 when that search stands in for the one asked for}: DeviceFrameGeneration.java reads them
extern "C" JNIEXPORT jboolean JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeTakeFrameGen(JNIEnv* env, jclass, jlong handle,
                                                                         jlongArray out) {
    VulkanRenderer* renderer = fromHandle(handle);
    if (!renderer || !out || env->GetArrayLength(out) < 9) {
        return JNI_FALSE;
    }
    const framegen::Status status = renderer->frameGenStatus();
    const jlong values[9] = {static_cast<jlong>(status.state), static_cast<jlong>(status.why), status.search,
                             status.costNs, renderer->takePredictedFrames(), renderer->frameGenFits(),
                             status.searched.width, status.searched.height, status.standsIn};
    env->SetLongArrayRegion(out, 0, 9, values);
    return JNI_TRUE;
}

extern "C" JNIEXPORT void JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeSetFrameGenPaused(JNIEnv*, jclass, jlong handle,
                                                                              jboolean paused) {
    VulkanRenderer* renderer = fromHandle(handle);
    if (renderer) renderer->setFrameGenPaused(paused);
}

extern "C" JNIEXPORT void JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeSetFrameGenMethod(JNIEnv*, jclass, jlong handle,
                                                                              jint method) {
    VulkanRenderer* renderer = fromHandle(handle);
    if (renderer) renderer->setFrameGenMethod(method);
}

extern "C" JNIEXPORT void JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeSetLens(
        JNIEnv*, jclass, jlong handle, jfloat x, jfloat y, jfloat width, jfloat height, jfloat spotX, jfloat spotY,
        jfloat zoom) {
    VulkanRenderer* renderer = fromHandle(handle);
    if (renderer) {
        renderer->setLens({x, y, width, height, spotX, spotY, zoom});
    }
}

extern "C" JNIEXPORT void JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeSetColorLut(
        JNIEnv* env, jclass, jlong handle, jint size, jfloatArray domainMin, jfloatArray domainMax,
        jbyteArray rgba16f, jboolean forHdr, jboolean enabled, jlong revision) {
    VulkanRenderer* renderer = fromHandle(handle);
    if (!renderer) {
        return;
    }
    if (!domainMin || !domainMax || !rgba16f ||
            env->GetArrayLength(domainMin) < 3 || env->GetArrayLength(domainMax) < 3) {
        renderer->setColorLut(0, nullptr, nullptr, nullptr, 0, forHdr == JNI_TRUE, enabled == JNI_TRUE, revision);
        return;
    }
    float dMin[3] {};
    float dMax[3] {};
    env->GetFloatArrayRegion(domainMin, 0, 3, dMin);
    env->GetFloatArrayRegion(domainMax, 0, 3, dMax);
    const jsize byteLen = env->GetArrayLength(rgba16f);
    jbyte* bytes = env->GetByteArrayElements(rgba16f, nullptr);
    if (bytes) {
        renderer->setColorLut(static_cast<uint32_t>(size), dMin, dMax,
                              reinterpret_cast<const uint8_t*>(bytes), static_cast<size_t>(byteLen),
                              forHdr == JNI_TRUE, enabled == JNI_TRUE, revision);
        env->ReleaseByteArrayElements(rgba16f, bytes, JNI_ABORT);
    }
    else {
        renderer->setColorLut(0, nullptr, nullptr, nullptr, 0, forHdr == JNI_TRUE, enabled == JNI_TRUE, revision);
    }
}

extern "C" JNIEXPORT void JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeSetColorLutEnabled(
        JNIEnv*, jclass, jlong handle, jboolean enabled) {
    VulkanRenderer* renderer = fromHandle(handle);
    if (renderer) {
        renderer->setColorLutEnabled(enabled == JNI_TRUE);
    }
}

extern "C" JNIEXPORT void JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeClearColorLut(
        JNIEnv*, jclass, jlong handle, jlong revision) {
    VulkanRenderer* renderer = fromHandle(handle);
    if (renderer) {
        renderer->clearColorLut(revision);
    }
}

extern "C" JNIEXPORT jlong JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeColorLutStatusPacked(JNIEnv*, jclass, jlong handle) {
    VulkanRenderer* renderer = fromHandle(handle);
    return renderer ? static_cast<jlong>(renderer->colorLutStatusPacked()) : 0;
}

extern "C" JNIEXPORT jlong JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeColorLutStatusRevision(JNIEnv*, jclass, jlong handle) {
    VulkanRenderer* renderer = fromHandle(handle);
    return renderer ? renderer->colorLutStatusRevision() : 0;
}

extern "C" JNIEXPORT jint JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeColorLutStatusState(JNIEnv*, jclass, jlong handle) {
    VulkanRenderer* renderer = fromHandle(handle);
    return renderer ? renderer->colorLutStatusState() : VulkanRenderer::kLutStatusNone;
}

extern "C" JNIEXPORT jboolean JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeIsColorLutActive(JNIEnv*, jclass, jlong handle) {
    VulkanRenderer* renderer = fromHandle(handle);
    return renderer && renderer->colorLutActive() ? JNI_TRUE : JNI_FALSE;
}

extern "C" JNIEXPORT jboolean JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeIsOutputHdr(JNIEnv*, jclass, jlong handle) {
    VulkanRenderer* renderer = fromHandle(handle);
    return renderer && renderer->outputHdr() ? JNI_TRUE : JNI_FALSE;
}

extern "C" JNIEXPORT jlong JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeOutputDomainEpoch(JNIEnv*, jclass, jlong handle) {
    VulkanRenderer* renderer = fromHandle(handle);
    return renderer ? static_cast<jlong>(renderer->outputDomainEpoch()) : 0;
}

extern "C" JNIEXPORT void JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeTakeCaptureLatency(JNIEnv* env, jclass, jlong handle,
                                                                              jlongArray out) {
    VulkanRenderer* renderer = fromHandle(handle);
    if (!renderer || !out || env->GetArrayLength(out) < 6) {
        return;
    }
    const VulkanRenderer::CaptureLatency latency = renderer->takeCaptureLatency();
    const jlong values[6] = {
            latency.decoded.totalNs, latency.decoded.frames, latency.decoded.unsynced,
            latency.presented.totalNs, latency.presented.frames, latency.presented.unsynced,
    };
    env->SetLongArrayRegion(out, 0, 6, values);
}

extern "C" JNIEXPORT jboolean JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeReportsPresentTimes(JNIEnv*, jclass, jlong handle) {
    VulkanRenderer* renderer = fromHandle(handle);
    return renderer && renderer->reportsPresentTimes() ? JNI_TRUE : JNI_FALSE;
}

extern "C" JNIEXPORT jint JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeTakePresentReports(JNIEnv* env, jclass, jlong handle,
                                                                              jlongArray out) {
    VulkanRenderer* renderer = fromHandle(handle);
    if (!renderer || !out) {
        return 0;
    }
    const jsize capacity = env->GetArrayLength(out) / 3;
    if (capacity <= 0) {
        return 0;
    }
    constexpr jsize kStackCapacity = 64;
    int64_t stackBuf[kStackCapacity * 3];
    std::vector<int64_t> heapBuf;
    int64_t* reports = stackBuf;
    if (capacity > kStackCapacity) {
        heapBuf.resize(static_cast<size_t>(capacity) * 3);
        reports = heapBuf.data();
    }
    const size_t n = renderer->takePresentReports(reports, static_cast<size_t>(capacity));
    if (n > 0) {
        env->SetLongArrayRegion(out, 0, static_cast<jsize>(n * 3), reinterpret_cast<const jlong*>(reports));
    }
    return static_cast<jint>(n);
}

extern "C" JNIEXPORT jstring JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeGetRendererText(JNIEnv* env, jclass, jlong handle) {
    VulkanRenderer* renderer = fromHandle(handle);
    return renderer ? env->NewStringUTF(renderer->rendererText().c_str()) : nullptr;
}

extern "C" JNIEXPORT jstring JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeGetPacingText(JNIEnv* env, jclass, jlong handle) {
    VulkanRenderer* renderer = fromHandle(handle);
    return renderer ? env->NewStringUTF(renderer->pacingText().c_str()) : nullptr;
}

extern "C" JNIEXPORT jstring JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeGetDiagnosticsText(JNIEnv* env, jclass, jlong handle) {
    VulkanRenderer* renderer = fromHandle(handle);
    if (!renderer) {
        return nullptr;
    }
    const std::string text = renderer->diagnosticsText();
    return text.empty() ? nullptr : env->NewStringUTF(text.c_str());
}

extern "C" JNIEXPORT void JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeStop(JNIEnv*, jclass, jlong handle) {
    VulkanRenderer* renderer = fromHandle(handle);
    if (renderer) {
        renderer->stop();
    }
}

extern "C" JNIEXPORT void JNICALL
Java_com_limelight_binding_video_VulkanRendererBridge_nativeDestroy(JNIEnv*, jclass, jlong handle) {
    delete fromHandle(handle);
}
