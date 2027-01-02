/**
 * Opt-in JNI bridge to {@code libnightjar_openxr.so}.
 *
 * <p><strong>Threading contract (C2):</strong> Every instance method MUST be called exclusively on
 * the single {@code Nightjar-OpenXR} render thread that opened it.
 */
package com.limelight.xr;

import android.app.Activity;
import android.content.Context;
import android.view.Surface;

/** Owns one native OpenXR screen session and its video/bar swapchain handles on the render thread. */
public final class OpenXrScreenBridge implements AutoCloseable {
    public static final int LIFECYCLE_IDLE = 0;
    public static final int LIFECYCLE_FOCUSED = 3;
    public static final int LIFECYCLE_EXITING = 6;

    public static final int TICK_EXIT = 0;
    public static final int TICK_NOT_RUNNING = 1;
    public static final int TICK_SHOULD_RENDER = 3;

    public static final int TARGET_STREAM_GAMEPAD = 4;
    public static final int TARGET_STREAM_POINTER = 5;

    public static final int BAR_SIZE = 0;
    public static final int BAR_DISTANCE = 1;
    public static final int BAR_CURVE = 2;
    public static final int BAR_ROOM_DARK = 3;
    public static final int BAR_RECENTER = 4;
    public static final int BAR_EXIT = 5;

    public static final int INPUT_BUF_LEN = 20;

    private static volatile boolean libraryLoaded;
    private long nativeHandle;

    private OpenXrScreenBridge(long nativeHandle) {
        this.nativeHandle = nativeHandle;
    }

    public static OpenXrScreenBridge open(
            Activity activity, long eglDisplay, long eglConfig, long eglContext,
            int videoWidth, int videoHeight, float widthMeters, float distanceMeters, float curve) {
        ensureLoaded();
        Context appContext = activity == null ? null : activity.getApplicationContext();
        long handle = nativeCreate(appContext, activity, eglDisplay, eglConfig, eglContext,
                videoWidth, videoHeight, widthMeters, distanceMeters, curve);
        return handle == 0L ? null : new OpenXrScreenBridge(handle);
    }

    public static String runProbe(
            Activity activity, long eglDisplay, long eglConfig, long eglContext, int apiLevel) {
        ensureLoaded();
        Context appContext = activity == null ? null : activity.getApplicationContext();
        return nativeRunProbe(appContext, activity, eglDisplay, eglConfig, eglContext, apiLevel);
    }

    public Surface getSurface() { return nativeHandle == 0L ? null : nativeGetSurface(nativeHandle); }
    public Surface recreateVideoSwapchain(int width, int height) {
        return nativeHandle == 0L ? null : nativeRecreateVideoSwapchain(nativeHandle, width, height);
    }
    public boolean isGlesFallback() { return nativeHandle != 0L && nativeIsGlesFallback(nativeHandle); }
    public boolean isSrgbSwapchain() { return nativeHandle != 0L && nativeIsSrgbSwapchain(nativeHandle); }
    public int acquireFallbackTexture() { return nativeHandle == 0L ? 0 : nativeAcquireFallbackTexture(nativeHandle); }
    public void releaseFallbackTexture() { if (nativeHandle != 0L) nativeReleaseFallbackTexture(nativeHandle); }
    public void setScreenLayout(float w, float d, float curve, float vOff, boolean headLocked, boolean pt) {
        if (nativeHandle != 0L) nativeSetLayout(nativeHandle, w, d, curve, vOff, headLocked, pt);
    }
    public void setVideoSize(int width, int height) {
        if (nativeHandle != 0L) nativeSetVideoSize(nativeHandle, Math.max(1, width), Math.max(1, height));
    }
    public float requestStreamRefreshRate(float fps, boolean pt) {
        return nativeHandle == 0L ? 0.0f : nativeRequestRefreshRate(nativeHandle, fps, pt);
    }
    public boolean takeStoppingEvent() { return nativeHandle != 0L && nativeTakeStoppingEvent(nativeHandle); }
    public Surface ensureBarSurface(int w, int h) { return nativeHandle == 0L ? null : nativeEnsureBarSurface(nativeHandle, w, h); }
    public int acquireBarFallbackTexture() { return nativeHandle == 0L ? 0 : nativeAcquireBarFallbackTexture(nativeHandle); }
    public void releaseBarFallbackTexture() { if (nativeHandle != 0L) nativeReleaseBarFallbackTexture(nativeHandle); }
    public int getLifecycleCode() { return nativeHandle == 0L ? LIFECYCLE_EXITING : nativeGetLifecycleCode(nativeHandle); }
    public boolean takeStreamRebindNeeded() { return nativeHandle != 0L && nativeTakeStreamRebindNeeded(nativeHandle); }
    public long getFramesSubmitted() { return nativeHandle == 0L ? 0L : nativeGetFramesSubmitted(nativeHandle); }
    public String getDiagnosticsSummary() { return nativeHandle == 0L ? "" : nativeGetDiagnosticsSummary(nativeHandle); }
    public boolean pollInputInto(boolean extPad, long nowNs, int[] out20) {
        return nativeHandle != 0L && out20 != null && out20.length >= INPUT_BUF_LEN
                && nativePollInputInto(nativeHandle, extPad, nowNs, out20);
    }
    public int beginTick() { return nativeHandle == 0L ? TICK_EXIT : nativeBeginTick(nativeHandle); }
    public boolean endTick(boolean shouldRender) { return nativeHandle != 0L && nativeEndTick(nativeHandle, shouldRender); }

    @Override
    public void close() {
        long handle = nativeHandle;
        nativeHandle = 0L;
        if (handle != 0L) nativeDestroy(handle);
    }

    private static void ensureLoaded() {
        if (!libraryLoaded) {
            System.loadLibrary("nightjar_openxr");
            libraryLoaded = true;
        }
    }

    private static native long nativeCreate(Context app, Activity act, long d, long cfg, long ctx, int w, int h, float wm, float dm, float curve);
    private static native String nativeRunProbe(Context app, Activity act, long d, long cfg, long ctx, int api);
    private static native Surface nativeGetSurface(long h);
    private static native Surface nativeRecreateVideoSwapchain(long h, int w, int ht);
    private static native boolean nativeIsGlesFallback(long h);
    private static native boolean nativeIsSrgbSwapchain(long h);
    private static native int nativeAcquireFallbackTexture(long h);
    private static native void nativeReleaseFallbackTexture(long h);
    private static native void nativeSetLayout(long h, float w, float d, float curve, float vOff, boolean headLocked, boolean pt);
    private static native void nativeSetVideoSize(long h, int w, int ht);
    private static native float nativeRequestRefreshRate(long h, float fps, boolean pt);
    private static native boolean nativeTakeStoppingEvent(long h);
    private static native Surface nativeEnsureBarSurface(long h, int w, int hgt);
    private static native int nativeAcquireBarFallbackTexture(long h);
    private static native void nativeReleaseBarFallbackTexture(long h);
    private static native int nativeGetLifecycleCode(long h);
    private static native boolean nativeTakeStreamRebindNeeded(long h);
    private static native long nativeGetFramesSubmitted(long h);
    private static native String nativeGetDiagnosticsSummary(long h);
    private static native boolean nativePollInputInto(long h, boolean extPad, long nowNs, int[] out);
    private static native int nativeBeginTick(long h);
    private static native boolean nativeEndTick(long h, boolean shouldRender);
    private static native void nativeDestroy(long h);
}
