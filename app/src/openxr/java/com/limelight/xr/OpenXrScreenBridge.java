/**
 * Opt-in JNI bridge to {@code libnightjar_openxr.so}.
 *
 * <p>Provides an Android {@link Surface} created by {@code XR_KHR_android_surface_swapchain} so
 * Nightjar's existing {@code MediaCodecDecoderRenderer.setRenderTarget(Surface, int, int)} can
 * decode directly into an OpenXR quad or cylinder composition layer with zero extra GPU copy.
 *
 * <p>This source root ({@code client/app/src/openxr}) is excluded from default builds and only
 * compiled when the opt-in OpenXR build flag is enabled in Slice 2.
 */
package com.limelight.xr;

import android.app.Activity;
import android.view.Surface;

/**
 * Owns one native OpenXR screen session and its MediaCodec-fed {@link Surface}.
 */
public final class OpenXrScreenBridge implements AutoCloseable {
    private static volatile boolean libraryLoaded;

    private long nativeHandle;

    private OpenXrScreenBridge(long nativeHandle) {
        this.nativeHandle = nativeHandle;
    }

    /**
     * Opens an OpenXR screen session for {@code activity} and returns {@code null} if no OpenXR
     * runtime or {@code XR_KHR_android_surface_swapchain} is available on the device.
     */
    public static OpenXrScreenBridge open(
            Activity activity,
            long graphicsBindingPtr,
            int videoWidth,
            int videoHeight,
            float widthMeters,
            float distanceMeters,
            float curve) {
        ensureLoaded();
        long handle = nativeCreate(
                activity,
                graphicsBindingPtr,
                videoWidth,
                videoHeight,
                widthMeters,
                distanceMeters,
                curve);
        return handle == 0L ? null : new OpenXrScreenBridge(handle);
    }

    /**
     * Returns the {@link Surface} to pass to {@code MediaCodecDecoderRenderer.setRenderTarget}.
     */
    public Surface getSurface() {
        long handle = nativeHandle;
        return handle == 0L ? null : nativeGetSurface(handle);
    }

    /**
     * Updates virtual screen width, distance, curvature, vertical offset, lock mode, and passthrough.
     */
    public void setScreenLayout(
            float widthMeters,
            float distanceMeters,
            float curve,
            float verticalOffsetMeters,
            boolean headLocked,
            boolean passthrough) {
        long handle = nativeHandle;
        if (handle != 0L) {
            nativeSetLayout(
                    handle,
                    widthMeters,
                    distanceMeters,
                    curve,
                    verticalOffsetMeters,
                    headLocked,
                    passthrough);
        }
    }

    /**
     * Recreates the OpenXR surface swapchain when the stream changes pixel dimensions.
     */
    public Surface reconfigureVideoSize(int videoWidth, int videoHeight) {
        long handle = nativeHandle;
        return handle == 0L ? null : nativeReconfigureVideoSize(handle, videoWidth, videoHeight);
    }

    /**
     * Advances one OpenXR frame loop iteration. Returns {@code false} once the session exits.
     */
    public boolean tickFrame() {
        long handle = nativeHandle;
        return handle != 0L && nativeTickFrame(handle);
    }

    @Override
    public void close() {
        long handle = nativeHandle;
        nativeHandle = 0L;
        if (handle != 0L) {
            nativeDestroy(handle);
        }
    }

    private static void ensureLoaded() {
        if (!libraryLoaded) {
            System.loadLibrary("nightjar_openxr");
            libraryLoaded = true;
        }
    }

    private static native long nativeCreate(
            Activity activity,
            long graphicsBindingPtr,
            int videoWidth,
            int videoHeight,
            float widthMeters,
            float distanceMeters,
            float curve);

    private static native Surface nativeGetSurface(long handle);

    private static native void nativeSetLayout(
            long handle,
            float widthMeters,
            float distanceMeters,
            float curve,
            float verticalOffsetMeters,
            boolean headLocked,
            boolean passthrough);

    private static native Surface nativeReconfigureVideoSize(
            long handle,
            int videoWidth,
            int videoHeight);

    private static native boolean nativeTickFrame(long handle);

    private static native void nativeDestroy(long handle);
}
