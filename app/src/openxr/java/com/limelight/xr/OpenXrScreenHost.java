/**
 * Opt-in OpenXR stream presenter connecting Nightjar's {@code MediaCodecDecoderRenderer} and
 * {@code NvConnection} to {@link OpenXrScreenBridge}.
 *
 * <p><strong>Single-thread ownership (C2):</strong> {@link OpenXrScreenBridge},
 * {@link GlSurfaceTextureFallback}, and {@link OpenXrBarRenderer} are created, driven, and
 * destroyed exclusively on the {@code Nightjar-OpenXR} render thread.
 */
package com.limelight.xr;

import android.app.Activity;
import android.graphics.Bitmap;
import android.view.Surface;

import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.utils.ProblemReport;

import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.BooleanSupplier;
import java.util.function.IntConsumer;
import java.util.function.IntSupplier;

/** Coordinates the single-owner OpenXR render thread alongside an active Nightjar stream. */
public final class OpenXrScreenHost implements AutoCloseable {
    private static final long IDLE_SLEEP_MS = 60L;
    private static final long SHUTDOWN_WAIT_MS = 3000L;

    // Reusable single daemon thread: avoids Bionic __cxa_thread_finalize SIGSEGV when Khronos's
    // Android OpenXR loader dlcloses a runtime .so (such as Monado) during xrDestroyInstance.
    private static final ExecutorService XR_RENDER_EXECUTOR = Executors.newSingleThreadExecutor(r -> {
        Thread t = new Thread(r, "Nightjar-OpenXR");
        t.setDaemon(true);
        return t;
    });

    public interface LifecycleListener {
        void onXrSessionStopping();
        void onXrSessionExited();
        default void onXrStreamRebindNeeded(Surface streamSurface) {}
    }

    public interface InputCallbacks {
        NvConnection getActiveConnection();
        boolean hasExternalHardwareGamepad();
        void onBarExitRequested();
    }

    private static final class RecreateRequest {
        final int width;
        final int height;
        final CountDownLatch done = new CountDownLatch(1);
        volatile Surface surface;

        RecreateRequest(int width, int height) {
            this.width = Math.max(1, width);
            this.height = Math.max(1, height);
        }
    }

    private final Activity activity;
    private volatile int videoWidth;
    private volatile int videoHeight;
    private final float streamFps;
    private final LifecycleListener listener;
    private final InputCallbacks inputCallbacks;
    private final CountDownLatch decoderDetachedLatch = new CountDownLatch(1);
    private final AtomicBoolean releaseInputsRequested = new AtomicBoolean(false);
    private final AtomicReference<RecreateRequest> pendingRecreate = new AtomicReference<>();
    private final AtomicReference<int[]> pendingVideoSize = new AtomicReference<>();
    private final AtomicInteger glesFramesDrawn = new AtomicInteger();

    private GlSurfaceTextureFallback glFallback;
    private OpenXrBarRenderer barRenderer;
    private OpenXrScreenBridge bridge;
    private Future<?> renderFuture;
    private volatile Thread renderThread;
    private volatile boolean running;
    private volatile boolean surfaceExposedToDecoder;
    private volatile Surface activeVideoSurface;
    private volatile boolean sessionRunning;
    private volatile boolean glesFallbackActive;
    private volatile boolean reconnecting;
    private volatile long framesSubmitted;
    private volatile int cachedLifecycleCode = OpenXrScreenBridge.LIFECYCLE_IDLE;
    private Surface activeBarSurface;
    private int lastLifecycleCode = OpenXrScreenBridge.LIFECYCLE_IDLE;

    // Input release & slim bar dirty tracking (render-thread-only).
    private boolean gamepadActive;
    private boolean prevLeftDown;
    private boolean prevRightDown;
    private boolean prevMiddleDown;
    private int lastBarHover = Integer.MIN_VALUE;
    private int lastBarWidthCm = -1;
    private int lastBarDistCm = -1;
    private int lastBarCurvePct = -1;
    private int lastBarRoomOn = -1;
    private boolean lastBarReconnecting;
    private boolean videoSwapchainSeeded;

    public OpenXrScreenHost(
            Activity activity, int videoWidth, int videoHeight, float streamFps,
            LifecycleListener listener, InputCallbacks inputCallbacks) {
        this.activity = activity;
        this.videoWidth = Math.max(1, videoWidth);
        this.videoHeight = Math.max(1, videoHeight);
        this.streamFps = streamFps;
        this.listener = listener;
        this.inputCallbacks = inputCallbacks;
    }

    public boolean start(float widthMeters, float distanceMeters, float curve, boolean passthrough) {
        final Object readyLock = new Object();
        final boolean[] ready = new boolean[2]; // [0]=done, [1]=ok
        running = true;
        renderFuture = XR_RENDER_EXECUTOR.submit(() -> {
            renderThread = Thread.currentThread();
            glFallback = new GlSurfaceTextureFallback();
            barRenderer = new OpenXrBarRenderer();
            try {
                if (!glFallback.initEgl()) {
                    signalReady(readyLock, ready, false);
                    return;
                }
                bridge = OpenXrScreenBridge.open(
                        activity, glFallback.getEglDisplayHandle(), glFallback.getEglConfigHandle(),
                        glFallback.getEglContextHandle(), videoWidth, videoHeight,
                        widthMeters, distanceMeters, curve);
                if (bridge == null) {
                    signalReady(readyLock, ready, false);
                    return;
                }
                bridge.setScreenLayout(widthMeters, distanceMeters, curve, 0.0f, false, passthrough);
                bridge.requestStreamRefreshRate(streamFps, passthrough);
                publishDiagnostics();

                Surface targetSurface;
                glesFallbackActive = bridge.isGlesFallback();
                if (glesFallbackActive) {
                    if (!glFallback.initSurfaceTexture(videoWidth, videoHeight)) {
                        signalReady(readyLock, ready, false);
                        return;
                    }
                    targetSurface = glFallback.getInputSurface();
                } else {
                    targetSurface = bridge.getSurface();
                }
                if (targetSurface == null) {
                    signalReady(readyLock, ready, false);
                    return;
                }
                activeVideoSurface = targetSurface;
                activeBarSurface = bridge.ensureBarSurface(
                        OpenXrBarRenderer.BAR_WIDTH, OpenXrBarRenderer.BAR_HEIGHT);
                surfaceExposedToDecoder = true;
                signalReady(readyLock, ready, true);
                runFrameLoop();
            } catch (Throwable ignored) {
                signalReady(readyLock, ready, false);
            } finally {
                RecreateRequest abandoned = pendingRecreate.getAndSet(null);
                if (abandoned != null) abandoned.done.countDown();
                releaseAllHeldInputsOnRenderThread();
                publishDiagnostics();
                runShutdownSequence(
                        surfaceExposedToDecoder,
                        decoderDetachedLatch,
                        SHUTDOWN_WAIT_MS,
                        () -> { if (listener != null) listener.onXrSessionExited(); },
                        () -> { if (bridge != null) { bridge.close(); bridge = null; } },
                        () -> {
                            activeVideoSurface = null;
                            activeBarSurface = null;
                            if (barRenderer != null) { barRenderer.release(); barRenderer = null; }
                            if (glFallback != null) glFallback.cleanupSurface();
                        },
                        () -> { if (glFallback != null) { glFallback.releaseEgl(); glFallback = null; } });
                renderThread = null;
            }
        });

        synchronized (readyLock) {
            long deadline = System.currentTimeMillis() + SHUTDOWN_WAIT_MS;
            while (!ready[0]) {
                long left = deadline - System.currentTimeMillis();
                if (left <= 0) break;
                try {
                    readyLock.wait(left);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                    break;
                }
            }
        }
        if (!ready[1]) {
            notifyDecoderDetached();
            close();
            return false;
        }
        return true;
    }

    public Surface getVideoSurface() { return activeVideoSurface; }
    public boolean isSessionRunning() { return sessionRunning; }
    public boolean isGlesFallbackActive() { return glesFallbackActive; }
    public int getGlesFramesDrawn() { return glesFramesDrawn.get(); }
    public long getFramesSubmitted() { return framesSubmitted; }
    public int getLifecycleCode() { return cachedLifecycleCode; }
    public void setReconnecting(boolean reconnecting) { this.reconnecting = reconnecting; }
    /** Queues a picture size/aspect update (e.g. 16:9, 16:10, 21:9, 32:9 or mid-stream resize) on the render thread. */
    public void updateVideoSize(int width, int height) {
        if (width > 0 && height > 0) {
            videoWidth = width;
            videoHeight = height;
            pendingVideoSize.set(new int[] {width, height});
        }
    }
    public void requestReleaseHeldInputs() { releaseInputsRequested.set(true); }
    public void notifyDecoderDetached() { decoderDetachedLatch.countDown(); }

    /**
     * Recreates the OpenXR video swapchain on the single-owner render thread after {@code MediaCodec}
     * has detached from the previous surface (for headset wake recovery or a mid-stream resize).
     */
    public Surface recreateVideoSwapchain(int width, int height) {
        if (!running) return null;
        RecreateRequest req = new RecreateRequest(width, height);
        RecreateRequest prev = pendingRecreate.getAndSet(req);
        if (prev != null) prev.done.countDown();
        try {
            req.done.await(1500L, TimeUnit.MILLISECONDS);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
        return req.surface;
    }

    @Override
    public void close() {
        running = false;
        decoderDetachedLatch.countDown();
        Future<?> future = renderFuture;
        renderFuture = null;
        if (future != null && renderThread != Thread.currentThread()) {
            try {
                future.get(SHUTDOWN_WAIT_MS, TimeUnit.MILLISECONDS);
            } catch (Exception ignored) {
                if (Thread.currentThread().isInterrupted()) Thread.currentThread().interrupt();
            }
        }
        renderThread = null;
    }

    /**
     * Authoritative shutdown order of events for BOTH XR-initiated exit ({@code BAR_EXIT} /
     * {@code TICK_EXIT}) and Activity-initiated exit ({@code onDestroy}):
     * 1) Render thread stops submitting frames and releases held inputs.
     * 2) If {@code surfaceExposed}, render thread notifies Activity ({@code onXrSessionExited} ->
     *    {@code finish()}) and waits on {@code decoderDetachedLatch} while {@code onDestroy()} runs
     *    {@code hideXrStreamOutput()} + {@code super.onDestroy()} + {@link #notifyDecoderDetached()}.
     * 3) Only AFTER {@code MediaCodec} detaches does the render thread close OpenXR swapchains,
     *    clean up {@code SurfaceTexture}/{@code Surface}, and release EGL.
     */
    static void runShutdownSequence(
            boolean surfaceExposed, CountDownLatch decoderDetachedLatch, long timeoutMs,
            Runnable notifyActivityExit, Runnable closeBridge, Runnable cleanupSurface, Runnable releaseEgl) {
        if (notifyActivityExit != null) notifyActivityExit.run();
        if (surfaceExposed && decoderDetachedLatch != null) {
            try {
                decoderDetachedLatch.await(timeoutMs, TimeUnit.MILLISECONDS);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        }
        if (closeBridge != null) closeBridge.run();
        if (cleanupSurface != null) cleanupSurface.run();
        if (releaseEgl != null) releaseEgl.run();
    }

    /**
     * Authoritative GLES fallback video frame order of events (single owner):
     * 1) {@code latchPending} checks {@code framePending}, calls {@code updateTexImage()}, and
     *    rejects duplicate {@code ts == lastDrawnTimestamp} BEFORE acquiring any swapchain image.
     * 2) Only when a fresh frame is latched: acquire -> blit latched OES -> release.
     * 3) Before first video frame ({@code !seeded}): acquire once -> clear opaque black -> release.
     */
    static boolean stepGlesVideoFrame(
            BooleanSupplier latchPending, boolean seeded, IntSupplier acquireTex,
            IntConsumer blitLatched, IntConsumer clearTex, Runnable releaseTex) {
        if (latchPending.getAsBoolean()) {
            int texId = acquireTex.getAsInt();
            if (texId != 0) {
                blitLatched.accept(texId);
                releaseTex.run();
                return true;
            }
            return seeded;
        }
        if (!seeded) {
            int texId = acquireTex.getAsInt();
            if (texId != 0) {
                clearTex.accept(texId);
                releaseTex.run();
                return true;
            }
        }
        return seeded;
    }

    private void publishDiagnostics() {
        if (bridge != null) {
            String summary = bridge.getDiagnosticsSummary();
            if (summary != null && !summary.isEmpty()) ProblemReport.setHeadsetDiagnostics(summary);
        }
    }

    private void runFrameLoop() {
        final int[] inputBuf = new int[OpenXrScreenBridge.INPUT_BUF_LEN];
        while (running && bridge != null) {
            drainPendingRecreateOnRenderThread();
            if (releaseInputsRequested.getAndSet(false)) releaseAllHeldInputsOnRenderThread();
            int tick = bridge.beginTick();
            if (tick == OpenXrScreenBridge.TICK_EXIT) break;
            drainPendingRecreateOnRenderThread();

            if (bridge.takeStoppingEvent()) {
                releaseAllHeldInputsOnRenderThread();
                if (listener != null) listener.onXrSessionStopping();
            }
            int code = bridge.getLifecycleCode();
            cachedLifecycleCode = code;
            if (code != lastLifecycleCode) {
                if (lastLifecycleCode == OpenXrScreenBridge.LIFECYCLE_FOCUSED
                        && code != OpenXrScreenBridge.LIFECYCLE_FOCUSED) {
                    releaseAllHeldInputsOnRenderThread();
                }
                lastLifecycleCode = code;
                publishDiagnostics();
            }
            if (bridge.takeStreamRebindNeeded()) {
                // Immediately switch the slim bar to "Reconnecting" on the first resumed frame
                // while the UI thread recreates the swapchain and reattaches MediaCodec.
                reconnecting = true;
                if (listener != null) listener.onXrStreamRebindNeeded(activeVideoSurface);
            }
            if (tick == OpenXrScreenBridge.TICK_NOT_RUNNING) {
                sessionRunning = false;
                try {
                    Thread.sleep(IDLE_SLEEP_MS);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                    break;
                }
                continue;
            }
            sessionRunning = true;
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
                renderVideoSwapchain();
            }
            if (!bridge.endTick(shouldRender)) break;
            framesSubmitted = bridge.getFramesSubmitted();
        }
    }

    private void drainPendingRecreateOnRenderThread() {
        int[] resize = pendingVideoSize.getAndSet(null);
        if (resize != null && bridge != null) {
            bridge.setVideoSize(resize[0], resize[1]);
        }
        RecreateRequest req = pendingRecreate.getAndSet(null);
        if (req == null || bridge == null) return;
        try {
            Surface direct = bridge.recreateVideoSwapchain(req.width, req.height);
            videoWidth = req.width;
            videoHeight = req.height;
            if (glesFallbackActive && glFallback != null) {
                videoSwapchainSeeded = false;
                req.surface = glFallback.getInputSurface();
            } else if (direct != null) {
                activeVideoSurface = direct;
                req.surface = direct;
            }
        } catch (Throwable ignored) {
            req.surface = null;
        } finally {
            req.done.countDown();
        }
    }

    private void renderVideoSwapchain() {
        if (bridge == null || !glesFallbackActive || glFallback == null) return;
        final boolean srgb = bridge.isSrgbSwapchain();
        final int w = videoWidth;
        final int h = videoHeight;
        videoSwapchainSeeded = stepGlesVideoFrame(
                glFallback::latchPendingFrame,
                videoSwapchainSeeded,
                bridge::acquireFallbackTexture,
                texId -> {
                    if (glFallback.blitLatchedToTexture(texId, w, h, srgb)) {
                        glesFramesDrawn.incrementAndGet();
                    }
                },
                texId -> glFallback.clearTexture(texId, w, h, 0.0f, 0.0f, 0.0f, 1.0f),
                bridge::releaseFallbackTexture);
    }

    private void dispatchPolledInput(int[] out) {
        int target = out[0], barHover = out[2], barClick = out[3];
        int widthCm = out[16], distCm = out[17], curvePct = out[18], roomOn = out[19];
        boolean nowReconnecting = reconnecting;
        if (barHover != lastBarHover || widthCm != lastBarWidthCm || distCm != lastBarDistCm
                || curvePct != lastBarCurvePct || roomOn != lastBarRoomOn
                || nowReconnecting != lastBarReconnecting) {
            lastBarHover = barHover;
            lastBarWidthCm = widthCm;
            lastBarDistCm = distCm;
            lastBarCurvePct = curvePct;
            lastBarRoomOn = roomOn;
            lastBarReconnecting = nowReconnecting;
            redrawSlimBar(barHover, widthCm, distCm, curvePct, roomOn != 0, nowReconnecting);
        }
        if (barClick == OpenXrScreenBridge.BAR_EXIT) {
            releaseAllHeldInputsOnRenderThread();
            running = false;
            if (inputCallbacks != null) inputCallbacks.onBarExitRequested();
            return;
        }
        NvConnection conn = inputCallbacks == null ? null : inputCallbacks.getActiveConnection();
        if (target == OpenXrScreenBridge.TARGET_STREAM_GAMEPAD) {
            releaseHeldPointerButtons(conn);
            if (conn != null && conn.canSendInput()) {
                gamepadActive = true;
                conn.sendControllerInput((short) 0, (short) 1, out[4], (byte) out[5], (byte) out[6],
                        (short) out[7], (short) out[8], (short) out[9], (short) out[10]);
            }
            return;
        }
        releaseHeldGamepad(conn);
        if (target == OpenXrScreenBridge.TARGET_STREAM_POINTER) {
            if (conn != null && conn.canSendInput()) {
                boolean onScreen = out[11] != 0;
                int mask = out[14];
                boolean left = onScreen && (mask & 1) != 0;
                boolean right = onScreen && (mask & 2) != 0;
                boolean middle = onScreen && (mask & 4) != 0;
                if (onScreen) {
                    conn.sendMousePosition((short) out[12], (short) out[13],
                            (short) Math.min(videoWidth, Short.MAX_VALUE),
                            (short) Math.min(videoHeight, Short.MAX_VALUE));
                }
                updateMouseButton(conn, MouseButtonPacket.BUTTON_LEFT, left, prevLeftDown);
                updateMouseButton(conn, MouseButtonPacket.BUTTON_RIGHT, right, prevRightDown);
                updateMouseButton(conn, MouseButtonPacket.BUTTON_MIDDLE, middle, prevMiddleDown);
                prevLeftDown = left;
                prevRightDown = right;
                prevMiddleDown = middle;
                if (onScreen && out[15] != 0) conn.sendMouseHighResScroll((short) out[15]);
            }
            return;
        }
        releaseHeldPointerButtons(conn);
    }

    private void redrawSlimBar(
            int hoveredSlot, int widthCm, int distCm, int curvePct, boolean roomOn, boolean reconnectingNow) {
        if (bridge == null || barRenderer == null) return;
        if (glesFallbackActive) {
            int barTexId = bridge.acquireBarFallbackTexture();
            if (barTexId != 0) {
                Bitmap bmp = barRenderer.drawToBitmap(
                        hoveredSlot, widthCm, distCm, curvePct, roomOn, reconnectingNow);
                if (glFallback != null) glFallback.uploadBitmapToTexture(bmp, barTexId);
                bridge.releaseBarFallbackTexture();
            }
        } else if (activeBarSurface != null) {
            barRenderer.drawToSurface(
                    activeBarSurface, hoveredSlot, widthCm, distCm, curvePct, roomOn, reconnectingNow);
        }
    }

    private void releaseAllHeldInputsOnRenderThread() {
        NvConnection conn = inputCallbacks == null ? null : inputCallbacks.getActiveConnection();
        releaseHeldGamepad(conn);
        releaseHeldPointerButtons(conn);
    }

    private void releaseHeldGamepad(NvConnection conn) {
        if (!gamepadActive) return;
        gamepadActive = false;
        if (conn != null) {
            conn.sendControllerInput((short) 0, (short) 1, 0, (byte) 0, (byte) 0,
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

    private static void updateMouseButton(NvConnection conn, byte button, boolean nowDown, boolean wasDown) {
        if (nowDown && !wasDown) conn.sendMouseButtonDown(button);
        else if (!nowDown && wasDown) conn.sendMouseButtonUp(button);
    }

    private static void signalReady(Object lock, boolean[] ready, boolean ok) {
        synchronized (lock) {
            if (!ready[0]) {
                ready[0] = true;
                ready[1] = ok;
                lock.notifyAll();
            }
        }
    }
}
