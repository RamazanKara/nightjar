/**
 * Opt-in OpenXR stream presenter connecting Nightjar's {@code MediaCodecDecoderRenderer} and
 * {@code NvConnection} to {@link OpenXrScreenBridge}.
 *
 * <p>Supplies the video {@link Surface} directly from {@code XR_KHR_android_surface_swapchain}
 * (Meta Quest 3/3S zero-copy compositor sampling) or transparently through
 * {@link GlSurfaceTextureFallback} on runtimes without native surface swapchains (Valve Steam
 * Frame under Lepton). Routes headset controllers as an Xbox gamepad or screen laser pointer and
 * always restores headset display refresh rate on exit.
 */
package com.limelight.xr;

import android.app.Activity;
import android.view.Surface;

import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.utils.ProblemReport;

/**
 * Coordinates the OpenXR frame loop thread alongside an active Nightjar stream.
 */
public final class OpenXrScreenHost implements AutoCloseable {
    /** Lifecycle notifications delivered from the OpenXR frame loop to the hosting Activity. */
    public interface LifecycleListener {
        void onXrSessionStopping();
        void onXrSessionExited();

        /** Optional full lifecycle state update ({@code OpenXrScreenBridge.LIFECYCLE_*}). */
        default void onXrLifecycleChanged(int lifecycleCode) {}

        /** Called after sleep/wake or returning to VR when MediaCodec must rebind to the surface. */
        default void onXrStreamRebindNeeded(Surface streamSurface) {}
    }

    private final Activity activity;
    private final int initialWidth;
    private final int initialHeight;
    private final float streamFps;
    private final LifecycleListener listener;

    private GlSurfaceTextureFallback glFallback;
    private GlSurfaceTextureFallback uiGlFallback;
    private OpenXrScreenBridge bridge;
    private Thread renderThread;
    private volatile boolean running;
    private volatile Surface activeVideoSurface;
    private volatile Surface activeUiSurface;
    private volatile int videoWidth;
    private volatile int videoHeight;
    private volatile int lastLifecycleCode = OpenXrScreenBridge.LIFECYCLE_IDLE;
    private volatile long framesLate;

    private boolean prevLeftDown;
    private boolean prevRightDown;
    private boolean prevMiddleDown;

    public OpenXrScreenHost(
            Activity activity,
            int videoWidth,
            int videoHeight,
            float streamFps,
            LifecycleListener listener) {
        this.activity = activity;
        this.initialWidth = Math.max(1, videoWidth);
        this.initialHeight = Math.max(1, videoHeight);
        this.videoWidth = this.initialWidth;
        this.videoHeight = this.initialHeight;
        this.streamFps = streamFps;
        this.listener = listener;
    }

    /**
     * Starts the OpenXR session on its own GL thread and binds the resulting {@link Surface} to
     * {@code decoderRenderer}. Returns {@code false} if OpenXR is unavailable (caller stays on
     * normal 2D window).
     */
    public boolean start(
            MediaCodecDecoderRenderer decoderRenderer,
            float widthMeters,
            float distanceMeters,
            float curve,
            boolean passthrough) {
        final Object readyLock = new Object();
        final boolean[] readyDone = new boolean[1];
        final boolean[] readyOk = new boolean[1];

        running = true;
        renderThread = new Thread(() -> {
            glFallback = new GlSurfaceTextureFallback();
            try {
                if (!glFallback.initEgl()) {
                    signalReady(readyLock, readyDone, readyOk, false);
                    return;
                }
                bridge = OpenXrScreenBridge.open(
                        activity,
                        glFallback.getEglDisplayHandle(),
                        glFallback.getEglConfigHandle(),
                        glFallback.getEglContextHandle(),
                        initialWidth,
                        initialHeight,
                        widthMeters,
                        distanceMeters,
                        curve);
                if (bridge == null) {
                    signalReady(readyLock, readyDone, readyOk, false);
                    return;
                }
                bridge.setScreenLayout(widthMeters, distanceMeters, curve, 0.0f, false, passthrough);
                bridge.requestStreamRefreshRate(streamFps, passthrough);
                publishDiagnostics();

                Surface targetSurface;
                if (bridge.isGlesFallback()) {
                    if (!glFallback.initSurfaceTexture(initialWidth, initialHeight)) {
                        signalReady(readyLock, readyDone, readyOk, false);
                        return;
                    }
                    targetSurface = glFallback.getInputSurface();
                } else {
                    targetSurface = bridge.getSurface();
                }
                if (targetSurface == null) {
                    signalReady(readyLock, readyDone, readyOk, false);
                    return;
                }
                activeVideoSurface = targetSurface;
                if (decoderRenderer != null) {
                    decoderRenderer.setRenderTarget(targetSurface, initialWidth, initialHeight);
                }

                // Provision the dedicated UI swapchain for zero-black-gap VirtualDisplay hosting.
                Surface uiDirect = bridge.ensureUiSurface(initialWidth, initialHeight);
                if (bridge.isGlesFallback()) {
                    uiGlFallback = new GlSurfaceTextureFallback();
                    if (uiGlFallback.initSurfaceTexture(initialWidth, initialHeight)) {
                        activeUiSurface = uiGlFallback.getInputSurface();
                    }
                } else {
                    activeUiSurface = uiDirect;
                }
                signalReady(readyLock, readyDone, readyOk, true);

                runFrameLoop();
            } catch (Throwable ignored) {
                signalReady(readyLock, readyDone, readyOk, false);
            } finally {
                publishDiagnostics();
                if (bridge != null) {
                    bridge.close();
                    bridge = null;
                }
                if (glFallback != null) {
                    glFallback.releaseEgl();
                }
                if (listener != null) {
                    listener.onXrSessionExited();
                }
            }
        }, "Nightjar-OpenXR");
        renderThread.start();

        synchronized (readyLock) {
            long deadline = System.currentTimeMillis() + 3000L;
            while (!readyDone[0]) {
                long left = deadline - System.currentTimeMillis();
                if (left <= 0) {
                    break;
                }
                try {
                    readyLock.wait(left);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                    break;
                }
            }
        }
        if (!readyOk[0]) {
            close();
            return false;
        }
        return true;
    }

    /** Returns the active {@link Surface} bound to {@code MediaCodecDecoderRenderer}. */
    public Surface getVideoSurface() {
        return activeVideoSurface;
    }

    /** Returns the dedicated OpenXR {@link Surface} for {@link OpenXrVirtualDisplayHost}. */
    public Surface getUiSurface() {
        return activeUiSurface;
    }

    public void beginSwitchToUi() {
        if (bridge != null) {
            bridge.beginSwitchToUi();
        }
    }

    public void beginSwitchToStream() {
        if (bridge != null) {
            bridge.beginSwitchToStream();
        }
    }

    public void notifyStreamFrameReady() {
        if (bridge != null) {
            bridge.notifyStreamFrameReady();
        }
    }

    public void notifyUiFrameReady() {
        if (bridge != null) {
            bridge.notifyUiFrameReady();
        }
    }

    public void setUiOverlayVisible(boolean visible) {
        if (bridge != null) {
            bridge.setUiOverlayVisible(visible);
        }
    }

    public void recenter() {
        if (bridge != null) {
            bridge.recenter();
        }
    }

    public void releaseHeldInputs(NvConnection conn) {
        if (conn != null) {
            releaseHeldPointerButtons(conn);
        }
    }

    /**
     * Forwards one frame of routed headset controller / hand state into {@link NvConnection}.
     * {@code packed} is returned by {@link OpenXrScreenBridge#stepInput}:
     * `[mode, modeToggled, padButtons, lt, rt, lx, ly, rx, ry, onScreen, px, py, mouseMask, scrollV]`.
     */
    public void dispatchRoutedInput(NvConnection conn, int[] packed) {
        if (conn == null || packed == null || packed.length < 14) {
            return;
        }
        int mode = packed[0];
        if (mode == 1) {
            // Gamepad mode: merge both controllers as player 1 Xbox pad.
            releaseHeldPointerButtons(conn);
            conn.sendControllerInput(
                    (short) 0,
                    (short) 1,
                    packed[2],
                    (byte) packed[3],
                    (byte) packed[4],
                    (short) packed[5],
                    (short) packed[6],
                    (short) packed[7],
                    (short) packed[8]);
            return;
        }

        // Pointer mode: ray-cast absolute mouse coordinates + click + scroll.
        boolean onScreen = packed[9] != 0;
        int mouseMask = packed[12];
        boolean leftDown = onScreen && (mouseMask & 1) != 0;
        boolean rightDown = onScreen && (mouseMask & 2) != 0;
        boolean middleDown = onScreen && (mouseMask & 4) != 0;
        if (onScreen) {
            conn.sendMousePosition(
                    (short) packed[10],
                    (short) packed[11],
                    (short) Math.min(videoWidth, Short.MAX_VALUE),
                    (short) Math.min(videoHeight, Short.MAX_VALUE));
        }
        updateMouseButton(conn, MouseButtonPacket.BUTTON_LEFT, leftDown, prevLeftDown);
        updateMouseButton(conn, MouseButtonPacket.BUTTON_RIGHT, rightDown, prevRightDown);
        updateMouseButton(conn, MouseButtonPacket.BUTTON_MIDDLE, middleDown, prevMiddleDown);
        prevLeftDown = leftDown;
        prevRightDown = rightDown;
        prevMiddleDown = middleDown;

        int scrollV = packed[13];
        if (onScreen && scrollV != 0) {
            conn.sendMouseHighResScroll((short) scrollV);
        }
    }

    @Override
    public void close() {
        running = false;
        Thread t = renderThread;
        renderThread = null;
        if (t != null && t != Thread.currentThread()) {
            try {
                t.join(1000L);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        }
        activeVideoSurface = null;
        activeUiSurface = null;
        if (uiGlFallback != null) {
            uiGlFallback.cleanupSurface();
            uiGlFallback = null;
        }
        if (glFallback != null) {
            glFallback.cleanupSurface();
            glFallback = null;
        }
    }

    private void publishDiagnostics() {
        OpenXrScreenBridge b = bridge;
        if (b != null) {
            String summary = b.getDiagnosticsSummary(framesLate);
            if (summary != null && !summary.isEmpty()) {
                ProblemReport.setHeadsetDiagnostics(summary);
            }
        }
    }

    private void runFrameLoop() {
        boolean notifiedStopping = false;
        long expectedPeriodNs = streamFps > 1.0f ? (long) (1_000_000_000.0f / streamFps) : 16_666_667L;
        long lateThresholdNs = (expectedPeriodNs * 3L) / 2L;
        long lastFrameNs = 0L;
        while (running && bridge != null) {
            if (bridge.isGlesFallback()) {
                if (glFallback != null) {
                    int texId = bridge.acquireFallbackTexture();
                    if (texId != 0) {
                        glFallback.blitLatestToTexture(texId, videoWidth, videoHeight);
                        bridge.releaseFallbackTexture();
                    }
                }
                if (uiGlFallback != null) {
                    int uiTexId = bridge.acquireUiFallbackTexture();
                    if (uiTexId != 0) {
                        uiGlFallback.blitLatestToTexture(uiTexId, videoWidth, videoHeight);
                        bridge.releaseUiFallbackTexture();
                    }
                }
            }
            if (!bridge.tickFrame()) {
                break;
            }
            long nowNs = System.nanoTime();
            if (lastFrameNs != 0L && (nowNs - lastFrameNs) > lateThresholdNs) {
                framesLate++;
            }
            lastFrameNs = nowNs;
            int code = bridge.getLifecycleCode();
            if (code != lastLifecycleCode) {
                lastLifecycleCode = code;
                publishDiagnostics();
                if (listener != null) {
                    listener.onXrLifecycleChanged(code);
                }
            }
            if (bridge.takeStreamRebindNeeded() && listener != null) {
                listener.onXrStreamRebindNeeded(activeVideoSurface);
            }
            if (bridge.isStopping() && !notifiedStopping) {
                notifiedStopping = true;
                if (listener != null) {
                    listener.onXrSessionStopping();
                }
            } else if (!bridge.isStopping()) {
                notifiedStopping = false;
            }
        }
    }

    private void releaseHeldPointerButtons(NvConnection conn) {
        updateMouseButton(conn, MouseButtonPacket.BUTTON_LEFT, false, prevLeftDown);
        updateMouseButton(conn, MouseButtonPacket.BUTTON_RIGHT, false, prevRightDown);
        updateMouseButton(conn, MouseButtonPacket.BUTTON_MIDDLE, false, prevMiddleDown);
        prevLeftDown = false;
        prevRightDown = false;
        prevMiddleDown = false;
    }

    private static void updateMouseButton(
            NvConnection conn, byte button, boolean nowDown, boolean wasDown) {
        if (nowDown && !wasDown) {
            conn.sendMouseButtonDown(button);
        } else if (!nowDown && wasDown) {
            conn.sendMouseButtonUp(button);
        }
    }

    private static void signalReady(
            Object lock, boolean[] done, boolean[] ok, boolean success) {
        synchronized (lock) {
            if (!done[0]) {
                done[0] = true;
                ok[0] = success;
                lock.notifyAll();
            }
        }
    }
}
