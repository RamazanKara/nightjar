/**
 * Opt-in JNI bridge to {@code libnightjar_openxr.so}.
 *
 * <p>Provides either an Android {@link Surface} created by {@code XR_KHR_android_surface_swapchain}
 * (zero-copy compositor sampling on Meta Quest 3/3S) or OpenGL ES swapchain texture handles for
 * {@link GlSurfaceTextureFallback} on runtimes without native surface swapchains (Valve Steam Frame
 * under Lepton), plus real OpenXR controller action polling, slim bar swapchain management, and the
 * two-minute zero-PII probe runner.
 *
 * <p><strong>Threading contract (C2):</strong> Every instance method on {@code OpenXrScreenBridge}
 * MUST be invoked exclusively on the single {@code Nightjar-OpenXR} render thread that opened it.
 *
 * <p>This source root ({@code client/app/src/openxr}) is excluded from default builds and only
 * compiled when building with {@code -Popenxr=true}.
 */
package com.limelight.xr;

import android.app.Activity;
import android.content.Context;
import android.view.Surface;

/**
 * Owns one native OpenXR screen session and its video/UI/bar swapchain handles on the render thread.
 */
public final class OpenXrScreenBridge implements AutoCloseable {
    public static final int LIFECYCLE_IDLE = 0;
    public static final int LIFECYCLE_SYNCHRONIZED = 1;
    public static final int LIFECYCLE_VISIBLE = 2;
    public static final int LIFECYCLE_FOCUSED = 3;
    public static final int LIFECYCLE_STOPPING = 4;
    public static final int LIFECYCLE_LOSS_PENDING = 5;
    public static final int LIFECYCLE_EXITING = 6;

    /** {@link #beginTick()} return codes (C3). */
    public static final int TICK_EXIT = 0;
    public static final int TICK_NOT_RUNNING = 1;
    public static final int TICK_SKIP_RENDER = 2;
    public static final int TICK_SHOULD_RENDER = 3;

    /** Authoritative Rust {@code InputTarget} codes written to {@code outBuf[0]} by {@link #pollInputInto}. */
    public static final int TARGET_SUPPRESSED = 0;
    public static final int TARGET_SLIM_BAR = 1;
    public static final int TARGET_UI_POINTER = 2;
    public static final int TARGET_EXTERNAL_GAMEPAD_WINS = 3;
    public static final int TARGET_STREAM_GAMEPAD = 4;
    public static final int TARGET_STREAM_POINTER = 5;

    /** Slim bar slot codes written to {@code outBuf[2]} (hover) and {@code outBuf[3]} (click). */
    public static final int BAR_NONE = -1;
    public static final int BAR_SIZE = 0;
    public static final int BAR_DISTANCE = 1;
    public static final int BAR_CURVE = 2;
    public static final int BAR_ROOM_DARK = 3;
    public static final int BAR_RECENTER = 4;
    public static final int BAR_EXIT = 5;

    /** Buffer length required by {@link #pollInputInto(boolean, long, int[])}. */
    public static final int INPUT_BUF_LEN = 20;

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

    public Surface getSurface() {
        return nativeHandle == 0L ? null : nativeGetSurface(nativeHandle);
    }

    public boolean isGlesFallback() {
        return nativeHandle != 0L && nativeIsGlesFallback(nativeHandle);
    }

    /** Returns {@code true} when GLES fallback uses {@code GL_SRGB8_ALPHA8} (linearize in shader, C4). */
    public boolean isSrgbSwapchain() {
        return nativeHandle != 0L && nativeIsSrgbSwapchain(nativeHandle);
    }

    public int acquireFallbackTexture() {
        return nativeHandle == 0L ? 0 : nativeAcquireFallbackTexture(nativeHandle);
    }

    public void releaseFallbackTexture() {
        if (nativeHandle != 0L) {
            nativeReleaseFallbackTexture(nativeHandle);
        }
    }

    public void setScreenLayout(
            float widthMeters,
            float distanceMeters,
            float curve,
            float verticalOffsetMeters,
            boolean headLocked,
            boolean passthrough) {
        if (nativeHandle != 0L) {
            nativeSetLayout(
                    nativeHandle,
                    widthMeters,
                    distanceMeters,
                    curve,
                    verticalOffsetMeters,
                    headLocked,
                    passthrough);
        }
    }

    public Surface reconfigureVideoSize(int videoWidth, int videoHeight) {
        return nativeHandle == 0L ? null : nativeReconfigureVideoSize(nativeHandle, videoWidth, videoHeight);
    }

    public float requestStreamRefreshRate(float streamFps, boolean passthrough) {
        return nativeHandle == 0L ? 0.0f : nativeRequestRefreshRate(nativeHandle, streamFps, passthrough);
    }

    /** Returns {@code true} once whenever {@code XR_SESSION_STATE_STOPPING} occurred (sticky, C7). */
    public boolean takeStoppingEvent() {
        return nativeHandle != 0L && nativeTakeStoppingEvent(nativeHandle);
    }

    public Surface ensureUiSurface(int width, int height) {
        return nativeHandle == 0L ? null : nativeEnsureUiSurface(nativeHandle, width, height);
    }

    /** Releases the idle UI swapchain on low-memory events (H7). */
    public void releaseUiSwapchain() {
        if (nativeHandle != 0L) {
            nativeReleaseUiSwapchain(nativeHandle);
        }
    }

    public int acquireUiFallbackTexture() {
        return nativeHandle == 0L ? 0 : nativeAcquireUiFallbackTexture(nativeHandle);
    }

    public void releaseUiFallbackTexture() {
        if (nativeHandle != 0L) {
            nativeReleaseUiFallbackTexture(nativeHandle);
        }
    }

    /** Creates or reuses the slim 6-button bar swapchain (768x96). */
    public Surface ensureBarSurface(int width, int height) {
        return nativeHandle == 0L ? null : nativeEnsureBarSurface(nativeHandle, width, height);
    }

    public int acquireBarFallbackTexture() {
        return nativeHandle == 0L ? 0 : nativeAcquireBarFallbackTexture(nativeHandle);
    }

    public void releaseBarFallbackTexture() {
        if (nativeHandle != 0L) {
            nativeReleaseBarFallbackTexture(nativeHandle);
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

    public int getLifecycleCode() {
        return nativeHandle == 0L ? LIFECYCLE_EXITING : nativeGetLifecycleCode(nativeHandle);
    }

    public boolean takeStreamRebindNeeded() {
        return nativeHandle != 0L && nativeTakeStreamRebindNeeded(nativeHandle);
    }

    /** Returns zero-PII headset facts using Rust's own {@code frames_late} count (H1, H3). */
    public String getDiagnosticsSummary() {
        return nativeHandle == 0L ? "" : nativeGetDiagnosticsSummary(nativeHandle);
    }

    /**
     * Polls real OpenXR controller actions and authoritative Rust input arbitration into
     * {@code out20} (length {@link #INPUT_BUF_LEN}) with zero Java re-clamping (C6, M3, M4).
     */
    public boolean pollInputInto(boolean externalGamepadConnected, long nowNs, int[] out20) {
        return nativeHandle != 0L
                && out20 != null
                && out20.length >= INPUT_BUF_LEN
                && nativePollInputInto(nativeHandle, externalGamepadConnected, nowNs, out20);
    }

    /** First half of frame tick: polls events, waits/begins frame. Returns {@code TICK_*}. */
    public int beginTick() {
        return nativeHandle == 0L ? TICK_EXIT : nativeBeginTick(nativeHandle);
    }

    /** Second half of frame tick: submits composition layers via {@code xrEndFrame}. */
    public boolean endTick(boolean shouldRender) {
        return nativeHandle != 0L && nativeEndTick(nativeHandle, shouldRender);
    }

    private void transition(int op) {
        if (nativeHandle != 0L) {
            nativeTransition(nativeHandle, op);
        }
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

    private static native boolean nativeIsSrgbSwapchain(long handle);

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

    private static native boolean nativeTakeStoppingEvent(long handle);

    private static native Surface nativeEnsureUiSurface(long handle, int width, int height);

    private static native void nativeReleaseUiSwapchain(long handle);

    private static native int nativeAcquireUiFallbackTexture(long handle);

    private static native void nativeReleaseUiFallbackTexture(long handle);

    private static native Surface nativeEnsureBarSurface(long handle, int width, int height);

    private static native int nativeAcquireBarFallbackTexture(long handle);

    private static native void nativeReleaseBarFallbackTexture(long handle);

    private static native void nativeTransition(long handle, int op);

    private static native int nativeGetLifecycleCode(long handle);

    private static native boolean nativeTakeStreamRebindNeeded(long handle);

    private static native String nativeGetDiagnosticsSummary(long handle);

    private static native boolean nativePollInputInto(
            long handle, boolean externalGamepadConnected, long nowNs, int[] outBuf);

    private static native int nativeBeginTick(long handle);

    private static native boolean nativeEndTick(long handle, boolean shouldRender);

    private static native void nativeDestroy(long handle);
}
