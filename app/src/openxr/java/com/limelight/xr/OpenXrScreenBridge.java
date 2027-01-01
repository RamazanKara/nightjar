/**
 * Opt-in JNI bridge to {@code libnightjar_openxr.so}.
 *
 * <p>Provides either an Android {@link Surface} created by {@code XR_KHR_android_surface_swapchain}
 * (zero-copy compositor sampling on Meta Quest 3/3S) or OpenGL ES swapchain texture handles for
 * {@link GlSurfaceTextureFallback} on runtimes without native surface swapchains (Valve Steam Frame
 * under Lepton), plus the two-minute zero-PII probe runner.
 *
 * <p>This source root ({@code client/app/src/openxr}) is excluded from default builds and only
 * compiled when building with {@code -Popenxr=true}.
 */
package com.limelight.xr;

import android.app.Activity;
import android.view.Surface;

/**
 * Owns one native OpenXR screen session and its video swapchain handles.
 */
public final class OpenXrScreenBridge implements AutoCloseable {
    private static volatile boolean libraryLoaded;

    private long nativeHandle;

    private OpenXrScreenBridge(long nativeHandle) {
        this.nativeHandle = nativeHandle;
    }

    /**
     * Opens an OpenXR screen session for {@code activity} and returns {@code null} if no OpenXR
     * runtime or supported swapchain path is available.
     */
    public static OpenXrScreenBridge open(
            Activity activity,
            long eglDisplayHandle,
            long eglConfigHandle,
            long eglContextHandle,
            int videoWidth,
            int videoHeight,
            float widthMeters,
            float distanceMeters,
            float curve) {
        ensureLoaded();
        long handle = nativeCreate(
                activity,
                eglDisplayHandle,
                eglConfigHandle,
                eglContextHandle,
                videoWidth,
                videoHeight,
                widthMeters,
                distanceMeters,
                curve);
        return handle == 0L ? null : new OpenXrScreenBridge(handle);
    }

    /**
     * Runs the two-minute zero-PII OpenXR headset probe and returns the formatted report text.
     */
    public static String runProbe(
            Activity activity,
            long eglDisplayHandle,
            long eglConfigHandle,
            long eglContextHandle,
            int androidApiLevel) {
        ensureLoaded();
        return nativeRunProbe(
                activity,
                eglDisplayHandle,
                eglConfigHandle,
                eglContextHandle,
                androidApiLevel);
    }

    /**
     * Returns the direct {@link Surface} from {@code XR_KHR_android_surface_swapchain}, or
     * {@code null} when {@link #isGlesFallback()} is {@code true}.
     */
    public Surface getSurface() {
        long handle = nativeHandle;
        return handle == 0L ? null : nativeGetSurface(handle);
    }

    /** Returns {@code true} when using {@link GlSurfaceTextureFallback} -> GLES OpenXR swapchain. */
    public boolean isGlesFallback() {
        long handle = nativeHandle;
        return handle != 0L && nativeIsGlesFallback(handle);
    }

    /** Acquires the next OpenXR GLES swapchain texture ID in fallback mode ({@code 0} otherwise). */
    public int acquireFallbackTexture() {
        long handle = nativeHandle;
        return handle == 0L ? 0 : nativeAcquireFallbackTexture(handle);
    }

    /** Releases the previously acquired OpenXR GLES swapchain texture before {@link #tickFrame()}. */
    public void releaseFallbackTexture() {
        long handle = nativeHandle;
        if (handle != 0L) {
            nativeReleaseFallbackTexture(handle);
        }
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
     * Recreates the OpenXR swapchain when the stream changes pixel dimensions.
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
            long eglDisplayHandle,
            long eglConfigHandle,
            long eglContextHandle,
            int videoWidth,
            int videoHeight,
            float widthMeters,
            float distanceMeters,
            float curve);

    private static native String nativeRunProbe(
            Activity activity,
            long eglDisplayHandle,
            long eglConfigHandle,
            long eglContextHandle,
            int androidApiLevel);

    private static native Surface nativeGetSurface(long handle);

    private static native boolean nativeIsGlesFallback(long handle);

    private static native int nativeAcquireFallbackTexture(long handle);

    private static native void nativeReleaseFallbackTexture(long handle);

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
