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
import android.content.Context;
import android.view.Surface;

/**
 * Owns one native OpenXR screen session and its video swapchain handles.
 */
public final class OpenXrScreenBridge implements AutoCloseable {
    public static final int LIFECYCLE_IDLE = 0;
    public static final int LIFECYCLE_SYNCHRONIZED = 1;
    public static final int LIFECYCLE_VISIBLE = 2;
    public static final int LIFECYCLE_FOCUSED = 3;
    public static final int LIFECYCLE_STOPPING = 4;
    public static final int LIFECYCLE_LOSS_PENDING = 5;
    public static final int LIFECYCLE_EXITING = 6;

    private static final int OP_BEGIN_SWITCH_TO_UI = 0;
    private static final int OP_BEGIN_SWITCH_TO_STREAM = 1;
    private static final int OP_NOTIFY_STREAM_FRAME_READY = 2;
    private static final int OP_NOTIFY_UI_FRAME_READY = 3;
    private static final int OP_SHOW_UI_OVERLAY = 4;
    private static final int OP_HIDE_UI_OVERLAY = 5;
    private static final int OP_RECENTER = 6;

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
        Context appContext = activity == null ? null : activity.getApplicationContext();
        long handle = nativeCreate(
                appContext,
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
        Context appContext = activity == null ? null : activity.getApplicationContext();
        return nativeRunProbe(
                appContext,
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

    /** Requests the best headset display refresh rate for {@code streamFps} (restored on close). */
    public float requestStreamRefreshRate(float streamFps, boolean passthrough) {
        long handle = nativeHandle;
        return handle == 0L ? 0.0f : nativeRequestRefreshRate(handle, streamFps, passthrough);
    }

    /** Returns {@code true} when the runtime entered {@code STOPPING} (detach/flush MediaCodec). */
    public boolean isStopping() {
        long handle = nativeHandle;
        return handle != 0L && nativeIsStopping(handle);
    }

    /** Creates or reuses the dedicated UI swapchain for {@link OpenXrVirtualDisplayHost}. */
    public Surface ensureUiSurface(int width, int height) {
        long handle = nativeHandle;
        return handle == 0L ? null : nativeEnsureUiSurface(handle, width, height);
    }

    /** Acquires the next GLES texture ID for the UI swapchain in fallback mode ({@code 0} otherwise). */
    public int acquireUiFallbackTexture() {
        long handle = nativeHandle;
        return handle == 0L ? 0 : nativeAcquireUiFallbackTexture(handle);
    }

    /** Releases the previously acquired UI GLES fallback texture before {@link #tickFrame()}. */
    public void releaseUiFallbackTexture() {
        long handle = nativeHandle;
        if (handle != 0L) {
            nativeReleaseUiFallbackTexture(handle);
        }
    }

    public void beginSwitchToUi() {
        transition(OP_BEGIN_SWITCH_TO_UI);
    }

    public void beginSwitchToStream() {
        transition(OP_BEGIN_SWITCH_TO_STREAM);
    }

    public void notifyStreamFrameReady() {
        transition(OP_NOTIFY_STREAM_FRAME_READY);
    }

    public void notifyUiFrameReady() {
        transition(OP_NOTIFY_UI_FRAME_READY);
    }

    public void setUiOverlayVisible(boolean visible) {
        transition(visible ? OP_SHOW_UI_OVERLAY : OP_HIDE_UI_OVERLAY);
    }

    public void recenter() {
        transition(OP_RECENTER);
    }

    /** Returns one of {@code LIFECYCLE_*} describing the active OpenXR session state. */
    public int getLifecycleCode() {
        long handle = nativeHandle;
        return handle == 0L ? LIFECYCLE_EXITING : nativeGetLifecycleCode(handle);
    }

    /** Returns {@code true} once after sleep/wake or return when MediaCodec must rebind. */
    public boolean takeStreamRebindNeeded() {
        long handle = nativeHandle;
        return handle != 0L && nativeTakeStreamRebindNeeded(handle);
    }

    /** Returns zero-PII headset facts (runtime, extensions, refresh rate, path, frames late). */
    public String getDiagnosticsSummary(long framesLate) {
        long handle = nativeHandle;
        return handle == 0L ? "" : nativeGetDiagnosticsSummary(handle, framesLate);
    }

    private void transition(int op) {
        long handle = nativeHandle;
        if (handle != 0L) {
            nativeTransition(handle, op);
        }
    }

    /**
     * Routes one frame of left/right controller and hand-pinch input into a 14-element packed
     * array for {@link OpenXrScreenHost#dispatchRoutedInput}.
     */
    public int[] stepInput(
            float lTrigger, float lGrip, float lStickX, float lStickY, int lBtnMask,
            float rTrigger, float rGrip, float rStickX, float rStickY, int rBtnMask,
            float aimOx, float aimOy, float aimOz,
            float aimDx, float aimDy, float aimDz,
            boolean aimValid, boolean handPinch, long nowNs) {
        int[] out = new int[14];
        long handle = nativeHandle;
        if (handle == 0L) {
            return out;
        }
        long packed = nativeStepInputPacked(
                handle,
                lTrigger, lGrip, lStickX, lStickY, lBtnMask,
                rTrigger, rGrip, rStickX, rStickY, rBtnMask,
                aimOx, aimOy, aimOz, aimDx, aimDy, aimDz,
                aimValid, handPinch, nowNs);
        out[0] = (int) (packed & 1L);
        out[1] = (int) ((packed >>> 1) & 1L);
        out[2] = (int) ((packed >>> 48) & 0xFFFFL);
        out[3] = clampTrigger(lTrigger);
        out[4] = clampTrigger(rTrigger);
        out[5] = clampStick(lStickX);
        out[6] = clampStick(lStickY);
        out[7] = clampStick(rStickX);
        out[8] = clampStick(rStickY);
        out[9] = (int) ((packed >>> 2) & 1L);
        out[10] = (short) ((packed >>> 16) & 0xFFFFL);
        out[11] = (short) ((packed >>> 32) & 0xFFFFL);
        out[12] = (int) ((packed >>> 3) & 0x7L);
        out[13] = Math.abs(rStickY) > 0.2f ? (int) (Math.max(-1.0f, Math.min(1.0f, rStickY)) * 120.0f) : 0;
        return out;
    }

    private static int clampTrigger(float v) {
        return v <= 0.13f ? 0 : (int) (Math.min(1.0f, v) * 255.0f);
    }

    private static int clampStick(float v) {
        return Math.abs(v) <= 0.07f ? 0 : (int) (Math.max(-1.0f, Math.min(1.0f, v)) * 32766.0f);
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
            Context appContext,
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
            Context appContext,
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

    private static native float nativeRequestRefreshRate(
            long handle, float streamFps, boolean passthrough);

    private static native boolean nativeIsStopping(long handle);

    private static native long nativeStepInputPacked(
            long handle,
            float lTrigger, float lGrip, float lStickX, float lStickY, int lBtnMask,
            float rTrigger, float rGrip, float rStickX, float rStickY, int rBtnMask,
            float aimOx, float aimOy, float aimOz,
            float aimDx, float aimDy, float aimDz,
            boolean aimValid, boolean handPinch, long nowNs);

    private static native Surface nativeEnsureUiSurface(long handle, int width, int height);

    private static native int nativeAcquireUiFallbackTexture(long handle);

    private static native void nativeReleaseUiFallbackTexture(long handle);

    private static native void nativeTransition(long handle, int op);

    private static native int nativeGetLifecycleCode(long handle);

    private static native boolean nativeTakeStreamRebindNeeded(long handle);

    private static native String nativeGetDiagnosticsSummary(long handle, long framesLate);

    private static native boolean nativeTickFrame(long handle);

    private static native void nativeDestroy(long handle);
}
