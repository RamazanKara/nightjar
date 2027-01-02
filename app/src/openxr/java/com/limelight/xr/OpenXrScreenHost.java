/**
 * Opt-in OpenXR stream presenter connecting Nightjar's {@code MediaCodecDecoderRenderer} and
 * {@code NvConnection} to {@link OpenXrScreenBridge}.
 *
 * <p><strong>Single-thread ownership (C2):</strong> {@link OpenXrScreenBridge} is created, polled,
 * rendered, and destroyed exclusively on the {@code Nightjar-OpenXR} render thread. UI-thread
 * callers enqueue commands via {@link #commandQueue}, which the render thread drains each tick.
 *
 * <p><strong>Zero-strobe GLES fallback (C3, C4):</strong> Runs {@code beginTick()} before any
 * swapchain acquire/release, sleeps 10 ms while not running, acquires/blits/releases GLES swapchain
 * textures ONLY when a new decoded frame arrived, and applies exact sRGB-to-linear conversion when
 * the swapchain format is {@code GL_SRGB8_ALPHA8}.
 *
 * <p><strong>Stuck-button protection (H2):</strong> Releases held Xbox gamepad buttons/sticks,
 * mouse buttons, and UI touch gestures on every focus loss, mode switch, stop, or teardown.
 */
package com.limelight.xr;

import android.app.Activity;
import android.graphics.Bitmap;
import android.view.Surface;

import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.utils.ProblemReport;

import java.util.concurrent.ConcurrentLinkedQueue;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import java.util.function.Consumer;

/**
 * Coordinates the single-owner OpenXR render thread alongside an active Nightjar stream.
 */
public final class OpenXrScreenHost implements AutoCloseable {
    // Reusable single daemon thread: avoids Bionic __cxa_thread_finalize SIGSEGV when Khronos's
    // Android OpenXR loader dlcloses a runtime .so (such as Monado) during xrDestroyInstance.
    private static final ExecutorService XR_RENDER_EXECUTOR = Executors.newSingleThreadExecutor(r -> {
        Thread t = new Thread(r, "Nightjar-OpenXR");
        t.setDaemon(true);
        return t;
    });
    /** Lifecycle notifications delivered from the OpenXR frame loop to the hosting Activity. */
    public interface LifecycleListener {
        void onXrSessionStopping();
        void onXrSessionExited();

        default void onXrLifecycleChanged(int lifecycleCode) {}

        default void onXrStreamRebindNeeded(Surface streamSurface) {}
    }

    /** Input and bar callbacks queried/notified by the render thread. */
    public interface InputCallbacks {
        NvConnection getActiveConnection();
        boolean hasExternalHardwareGamepad();
        void onUiPointerRay(float x, float y, boolean primaryDown, float scrollV);
        void onUiPointerCancel();
        void onBarExitRequested();
        void onLayoutChangedByBar(float widthMeters, float distanceMeters, float curve, boolean passthrough);
    }

    private final Activity activity;
    private final int initialWidth;
    private final int initialHeight;
    private final float streamFps;
    private final LifecycleListener listener;
    private final InputCallbacks inputCallbacks;
    private final ConcurrentLinkedQueue<Runnable> commandQueue = new ConcurrentLinkedQueue<>();

    private GlSurfaceTextureFallback glFallback;
    private GlSurfaceTextureFallback uiGlFallback;
    private OpenXrBarRenderer barRenderer;
    private OpenXrScreenBridge bridge;
    private Future<?> renderFuture;
    private volatile Thread renderThread;
    private volatile boolean running;
    private volatile Surface activeVideoSurface;
    private volatile Surface activeUiSurface;
    private Surface activeBarSurface;
    private volatile int videoWidth;
    private volatile int videoHeight;
    private volatile int lastLifecycleCode = OpenXrScreenBridge.LIFECYCLE_IDLE;

    // Input release tracking (render-thread-only).
    private boolean gamepadActive;
    private boolean prevLeftDown;
    private boolean prevRightDown;
    private boolean prevMiddleDown;
    private boolean uiPointerActive;

    // Slim bar dirty tracking (render-thread-only).
    private int lastBarHover = Integer.MIN_VALUE;
    private int lastBarWidthCm = -1;
    private int lastBarDistCm = -1;
    private int lastBarCurvePct = -1;
    private int lastBarRoomOn = -1;
    private boolean videoSwapchainSeeded;
    private boolean uiSwapchainSeeded;

    public OpenXrScreenHost(
            Activity activity,
            int videoWidth,
            int videoHeight,
            float streamFps,
            LifecycleListener listener,
            InputCallbacks inputCallbacks) {
        this.activity = activity;
        this.initialWidth = Math.max(1, videoWidth);
        this.initialHeight = Math.max(1, videoHeight);
        this.videoWidth = this.initialWidth;
        this.videoHeight = this.initialHeight;
        this.streamFps = streamFps;
        this.listener = listener;
        this.inputCallbacks = inputCallbacks;
    }

    /**
     * Starts the OpenXR session on its dedicated GL render thread. Returns {@code false} if no
     * OpenXR runtime or supported swapchain path is available (caller stays on 2D panel).
     */
    public boolean start(
            float widthMeters,
            float distanceMeters,
            float curve,
            boolean passthrough) {
        final Object readyLock = new Object();
        final boolean[] readyDone = new boolean[1];
        final boolean[] readyOk = new boolean[1];

        running = true;
        renderFuture = XR_RENDER_EXECUTOR.submit(() -> {
            renderThread = Thread.currentThread();
            glFallback = new GlSurfaceTextureFallback();
            barRenderer = new OpenXrBarRenderer();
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
                // Desired stream FPS is stored in Rust and automatically applied once READY arrives (H3).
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

                // Provision the slim 6-button bar swapchain (768x96). UI swapchain stays lazy (H7).
                activeBarSurface = bridge.ensureBarSurface(
                        OpenXrBarRenderer.BAR_WIDTH, OpenXrBarRenderer.BAR_HEIGHT);

                signalReady(readyLock, readyDone, readyOk, true);
                runFrameLoop();
            } catch (Throwable ignored) {
                signalReady(readyLock, readyDone, readyOk, false);
            } finally {
                releaseAllHeldInputsOnRenderThread();
                publishDiagnostics();
                if (bridge != null) {
                    bridge.close();
                    bridge = null;
                }
                if (barRenderer != null) {
                    barRenderer.release();
                    barRenderer = null;
                }
                if (uiGlFallback != null) {
                    uiGlFallback.releaseEgl();
                }
                if (glFallback != null) {
                    glFallback.releaseEgl();
                }
                if (listener != null) {
                    listener.onXrSessionExited();
                }
                renderThread = null;
            }
        });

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

    /** Returns the lazily-created UI {@link Surface} (may be null until {@link #requestUiSurface}). */
    public Surface getUiSurface() {
        return activeUiSurface;
    }

    public void setScreenLayout(
            float widthMeters, float distanceMeters, float curve, boolean passthrough) {
        enqueue(() -> {
            if (bridge != null) {
                bridge.setScreenLayout(widthMeters, distanceMeters, curve, 0.0f, false, passthrough);
            }
        });
    }

    public void beginSwitchToUi() {
        enqueue(() -> {
            if (bridge != null) {
                bridge.beginSwitchToUi();
            }
        });
    }

    public void beginSwitchToStream() {
        enqueue(() -> {
            if (bridge != null) {
                bridge.beginSwitchToStream();
            }
        });
    }

    public void notifyStreamFrameReady() {
        enqueue(() -> {
            if (bridge != null) {
                bridge.notifyStreamFrameReady();
            }
        });
    }

    public void notifyUiFrameReady() {
        enqueue(() -> {
            if (bridge != null) {
                bridge.notifyUiFrameReady();
            }
        });
    }

    public void setUiOverlayVisible(boolean visible) {
        enqueue(() -> {
            if (bridge != null) {
                bridge.setUiOverlayVisible(visible);
            }
        });
    }

    public void recenter() {
        enqueue(() -> {
            if (bridge != null) {
                bridge.recenter();
            }
        });
    }

    /**
     * Lazily provisions the UI swapchain on the render thread and delivers the resulting
     * {@link Surface} to {@code callback} on the UI thread (H7).
     */
    public void requestUiSurface(Consumer<Surface> callback) {
        enqueue(() -> {
            if (bridge == null) {
                return;
            }
            if (activeUiSurface == null) {
                Surface uiDirect = bridge.ensureUiSurface(videoWidth, videoHeight);
                if (bridge.isGlesFallback()) {
                    uiGlFallback = new GlSurfaceTextureFallback();
                    if (uiGlFallback.initSurfaceTexture(videoWidth, videoHeight)) {
                        activeUiSurface = uiGlFallback.getInputSurface();
                        uiSwapchainSeeded = false;
                    }
                } else {
                    activeUiSurface = uiDirect;
                }
            }
            final Surface ready = activeUiSurface;
            if (callback != null && ready != null) {
                activity.runOnUiThread(() -> callback.accept(ready));
            }
        });
    }

    /** Frees the idle UI swapchain on low-memory pressure when UI is not visible (H7). */
    public void releaseIdleUiSurface() {
        enqueue(() -> {
            activeUiSurface = null;
            uiSwapchainSeeded = false;
            if (uiGlFallback != null) {
                uiGlFallback.cleanupSurface();
                uiGlFallback = null;
            }
            if (bridge != null) {
                bridge.releaseUiSwapchain();
            }
        });
    }

    /** Releases all held gamepad/mouse/touch state via the render thread. */
    public void requestReleaseHeldInputs() {
        enqueue(this::releaseAllHeldInputsOnRenderThread);
    }

    @Override
    public void close() {
        running = false;
        Future<?> future = renderFuture;
        renderFuture = null;
        if (future != null && renderThread != Thread.currentThread()) {
            try {
                future.get(3000L, TimeUnit.MILLISECONDS);
            } catch (Exception ignored) {
                if (Thread.currentThread().isInterrupted()) {
                    Thread.currentThread().interrupt();
                }
            }
        }
        renderThread = null;
        commandQueue.clear();
        activeVideoSurface = null;
        activeUiSurface = null;
        activeBarSurface = null;
        if (uiGlFallback != null) {
            uiGlFallback.cleanupSurface();
            uiGlFallback = null;
        }
        if (glFallback != null) {
            glFallback.cleanupSurface();
            glFallback = null;
        }
    }

    private void enqueue(Runnable command) {
        if (running) {
            commandQueue.add(command);
        }
    }

    private void drainCommands() {
        Runnable cmd;
        while ((cmd = commandQueue.poll()) != null) {
            cmd.run();
        }
    }

    private void publishDiagnostics() {
        if (bridge != null) {
            String summary = bridge.getDiagnosticsSummary();
            if (summary != null && !summary.isEmpty()) {
                ProblemReport.setHeadsetDiagnostics(summary);
            }
        }
    }

    private void runFrameLoop() {
        final int[] inputBuf = new int[OpenXrScreenBridge.INPUT_BUF_LEN];
        while (running && bridge != null) {
            drainCommands();
            int tick = bridge.beginTick();
            if (tick == OpenXrScreenBridge.TICK_EXIT) {
                break;
            }

            // Sticky STOPPING event: never missed even when STOPPING->IDLE arrives in one drain (C7).
            if (bridge.takeStoppingEvent()) {
                releaseAllHeldInputsOnRenderThread();
                if (listener != null) {
                    listener.onXrSessionStopping();
                }
            }

            int code = bridge.getLifecycleCode();
            if (code != lastLifecycleCode) {
                if (lastLifecycleCode == OpenXrScreenBridge.LIFECYCLE_FOCUSED
                        && code != OpenXrScreenBridge.LIFECYCLE_FOCUSED) {
                    releaseAllHeldInputsOnRenderThread();
                }
                lastLifecycleCode = code;
                publishDiagnostics();
                if (listener != null) {
                    listener.onXrLifecycleChanged(code);
                }
            }

            if (bridge.takeStreamRebindNeeded() && listener != null) {
                listener.onXrStreamRebindNeeded(activeVideoSurface);
            }

            if (tick == OpenXrScreenBridge.TICK_NOT_RUNNING) {
                // Sleep cleanly while IDLE/STOPPING instead of busy-spinning (C3).
                try {
                    Thread.sleep(10L);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                    break;
                }
                continue;
            }

            boolean shouldRender = tick == OpenXrScreenBridge.TICK_SHOULD_RENDER;
            if (shouldRender) {
                boolean externalPad = inputCallbacks != null && inputCallbacks.hasExternalHardwareGamepad();
                if (bridge.pollInputInto(externalPad, System.nanoTime(), inputBuf)) {
                    dispatchPolledInput(inputBuf);
                }
                if (!running) {
                    bridge.endTick(false);
                    break;
                }
                renderDirtySwapchains();
            }

            if (!bridge.endTick(shouldRender)) {
                break;
            }
        }
    }

    private void renderDirtySwapchains() {
        if (bridge == null || !bridge.isGlesFallback()) {
            return;
        }
        boolean srgb = bridge.isSrgbSwapchain();

        // Video swapchain: acquire/blit/release ONLY when a fresh frame arrived (or once to seed, C3).
        if (glFallback != null) {
            if (glFallback.hasPendingFrame()) {
                int texId = bridge.acquireFallbackTexture();
                if (texId != 0) {
                    glFallback.blitLatestToTexture(texId, videoWidth, videoHeight, srgb);
                    bridge.releaseFallbackTexture();
                    videoSwapchainSeeded = true;
                }
            } else if (!videoSwapchainSeeded) {
                int texId = bridge.acquireFallbackTexture();
                if (texId != 0) {
                    glFallback.clearTexture(texId, videoWidth, videoHeight, 0.0f, 0.0f, 0.0f, 1.0f);
                    bridge.releaseFallbackTexture();
                    videoSwapchainSeeded = true;
                }
            }
        }

        // Lazy UI swapchain: acquire/blit/release ONLY when created and a fresh UI frame arrived.
        if (uiGlFallback != null) {
            if (uiGlFallback.hasPendingFrame()) {
                int uiTexId = bridge.acquireUiFallbackTexture();
                if (uiTexId != 0) {
                    uiGlFallback.blitLatestToTexture(uiTexId, videoWidth, videoHeight, srgb);
                    bridge.releaseUiFallbackTexture();
                    uiSwapchainSeeded = true;
                }
            } else if (!uiSwapchainSeeded) {
                int uiTexId = bridge.acquireUiFallbackTexture();
                if (uiTexId != 0) {
                    glFallback.clearTexture(uiTexId, videoWidth, videoHeight, 0.0f, 0.0f, 0.0f, 0.0f);
                    bridge.releaseUiFallbackTexture();
                    uiSwapchainSeeded = true;
                }
            }
        }
    }

    private void dispatchPolledInput(int[] out) {
        int target = out[0];
        int barHover = out[2];
        int barClick = out[3];
        int widthCm = out[16];
        int distCm = out[17];
        int curvePct = out[18];
        int roomOn = out[19];

        // Redraw slim bar ONLY when hover or displayed layout values changed (C6).
        boolean layoutChanged = widthCm != lastBarWidthCm
                || distCm != lastBarDistCm
                || curvePct != lastBarCurvePct
                || roomOn != lastBarRoomOn;
        if (barHover != lastBarHover || layoutChanged) {
            lastBarHover = barHover;
            lastBarWidthCm = widthCm;
            lastBarDistCm = distCm;
            lastBarCurvePct = curvePct;
            lastBarRoomOn = roomOn;
            redrawSlimBar(barHover, widthCm, distCm, curvePct, roomOn != 0);
            if (layoutChanged && inputCallbacks != null) {
                inputCallbacks.onLayoutChangedByBar(
                        widthCm / 100.0f, distCm / 100.0f, curvePct / 100.0f, roomOn != 0);
            }
        }

        if (barClick == OpenXrScreenBridge.BAR_EXIT) {
            releaseAllHeldInputsOnRenderThread();
            running = false;
            if (inputCallbacks != null) {
                inputCallbacks.onBarExitRequested();
            }
            return;
        }

        NvConnection conn = inputCallbacks == null ? null : inputCallbacks.getActiveConnection();
        if (target == OpenXrScreenBridge.TARGET_STREAM_GAMEPAD) {
            releaseHeldPointerButtons(conn);
            cancelUiPointerIfActive();
            if (conn != null && conn.canSendInput()) {
                gamepadActive = true;
                conn.sendControllerInput(
                        (short) 0,
                        (short) 1,
                        out[4],
                        (byte) out[5],
                        (byte) out[6],
                        (short) out[7],
                        (short) out[8],
                        (short) out[9],
                        (short) out[10]);
            }
            return;
        }

        // Leaving Gamepad mode: immediately send zeroed controller packet so no button sticks (H2).
        releaseHeldGamepad(conn);

        if (target == OpenXrScreenBridge.TARGET_STREAM_POINTER) {
            cancelUiPointerIfActive();
            if (conn != null && conn.canSendInput()) {
                boolean onScreen = out[11] != 0;
                int mouseMask = out[14];
                boolean leftDown = onScreen && (mouseMask & 1) != 0;
                boolean rightDown = onScreen && (mouseMask & 2) != 0;
                boolean middleDown = onScreen && (mouseMask & 4) != 0;
                if (onScreen) {
                    conn.sendMousePosition(
                            (short) out[12],
                            (short) out[13],
                            (short) Math.min(videoWidth, Short.MAX_VALUE),
                            (short) Math.min(videoHeight, Short.MAX_VALUE));
                }
                updateMouseButton(conn, MouseButtonPacket.BUTTON_LEFT, leftDown, prevLeftDown);
                updateMouseButton(conn, MouseButtonPacket.BUTTON_RIGHT, rightDown, prevRightDown);
                updateMouseButton(conn, MouseButtonPacket.BUTTON_MIDDLE, middleDown, prevMiddleDown);
                prevLeftDown = leftDown;
                prevRightDown = rightDown;
                prevMiddleDown = middleDown;

                int scrollV = out[15];
                if (onScreen && scrollV != 0) {
                    conn.sendMouseHighResScroll((short) scrollV);
                }
            }
            return;
        }

        releaseHeldPointerButtons(conn);

        if (target == OpenXrScreenBridge.TARGET_UI_POINTER) {
            boolean onScreen = out[11] != 0;
            if (onScreen && inputCallbacks != null) {
                boolean down = (out[14] & 1) != 0;
                uiPointerActive = down;
                float scroll = out[15] / 120.0f;
                inputCallbacks.onUiPointerRay(out[12], out[13], down, scroll);
            } else {
                cancelUiPointerIfActive();
            }
            return;
        }

        // SUPPRESSED, SLIM_BAR, or EXTERNAL_GAMEPAD_WINS: ensure nothing stays held (H2).
        cancelUiPointerIfActive();
    }

    private void redrawSlimBar(
            int hoveredSlot, int widthCm, int distCm, int curvePct, boolean roomOn) {
        if (bridge == null || barRenderer == null) {
            return;
        }
        if (bridge.isGlesFallback()) {
            int barTexId = bridge.acquireBarFallbackTexture();
            if (barTexId != 0) {
                Bitmap bmp = barRenderer.drawToBitmap(hoveredSlot, widthCm, distCm, curvePct, roomOn);
                if (glFallback != null) {
                    glFallback.uploadBitmapToTexture(bmp, barTexId);
                }
                bridge.releaseBarFallbackTexture();
            }
        } else if (activeBarSurface != null) {
            barRenderer.drawToSurface(activeBarSurface, hoveredSlot, widthCm, distCm, curvePct, roomOn);
        }
    }

    private void releaseAllHeldInputsOnRenderThread() {
        NvConnection conn = inputCallbacks == null ? null : inputCallbacks.getActiveConnection();
        releaseHeldGamepad(conn);
        releaseHeldPointerButtons(conn);
        cancelUiPointerIfActive();
    }

    private void releaseHeldGamepad(NvConnection conn) {
        if (!gamepadActive) {
            return;
        }
        gamepadActive = false;
        if (conn != null) {
            conn.sendControllerInput(
                    (short) 0, (short) 1, 0,
                    (byte) 0, (byte) 0,
                    (short) 0, (short) 0, (short) 0, (short) 0);
        }
    }

    private void releaseHeldPointerButtons(NvConnection conn) {
        if (conn != null) {
            updateMouseButton(conn, MouseButtonPacket.BUTTON_LEFT, false, prevLeftDown);
            updateMouseButton(conn, MouseButtonPacket.BUTTON_RIGHT, false, prevRightDown);
            updateMouseButton(conn, MouseButtonPacket.BUTTON_MIDDLE, false, prevMiddleDown);
        }
        prevLeftDown = false;
        prevRightDown = false;
        prevMiddleDown = false;
    }

    private void cancelUiPointerIfActive() {
        if (!uiPointerActive) {
            return;
        }
        uiPointerActive = false;
        if (inputCallbacks != null) {
            inputCallbacks.onUiPointerCancel();
        }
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
