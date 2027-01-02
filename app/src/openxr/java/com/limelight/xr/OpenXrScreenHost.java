/**
 * Single-owner OpenXR render thread connecting Nightjar's stream to {@link OpenXrScreenBridge}.
 *
 * <p><strong>Ownership &amp; concurrency:</strong> {@link OpenXrScreenBridge},
 * {@link GlSurfaceTextureFallback}, and {@link OpenXrBarRenderer} are created, driven, and
 * destroyed exclusively on {@code Nightjar-OpenXR}. During the session the UI thread never blocks
 * on the render thread: swapchain recreation is a non-blocking command whose fresh {@link Surface}
 * is posted back asynchronously via {@link LifecycleListener#onXrVideoSurfaceRecreated}.
 */
package com.limelight.xr;

import android.app.Activity;
import android.graphics.Bitmap;
import android.view.Surface;

import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.utils.ProblemReport;

import java.util.Arrays;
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
        default void onXrVideoSurfaceRecreated(int generation, Surface freshSurface) {}
    }

    public interface InputCallbacks {
        NvConnection getActiveConnection();
        boolean hasExternalHardwareGamepad();
        void onBarExitRequested();
    }

    private final Activity activity;
    private volatile int videoWidth;
    private volatile int videoHeight;
    private final float streamFps;
    private final LifecycleListener listener;
    private final InputCallbacks inputCallbacks;
    private final CountDownLatch decoderDetachedLatch = new CountDownLatch(1);
    private final AtomicBoolean releaseInputsRequested = new AtomicBoolean(false);
    private final AtomicReference<int[]> pendingRecreate = new AtomicReference<>();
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
    private Surface activeBarSurface;
    private int lastLifecycleCode = OpenXrScreenBridge.LIFECYCLE_IDLE;

    // Input release & slim bar dirty tracking (render-thread-only).
    private boolean gamepadActive;
    private boolean prevLeftDown;
    private boolean prevRightDown;
    private boolean prevMiddleDown;
    private final int[] lastBarState = {Integer.MIN_VALUE, -1, -1, -1, -1, -1};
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
        final CountDownLatch started = new CountDownLatch(1);
        final AtomicBoolean ok = new AtomicBoolean(false);
        running = true;
        renderFuture = XR_RENDER_EXECUTOR.submit(() -> {
            renderThread = Thread.currentThread();
            glFallback = new GlSurfaceTextureFallback();
            barRenderer = new OpenXrBarRenderer();
            try {
                if (!glFallback.initEgl()) return;
                bridge = OpenXrScreenBridge.open(
                        activity, glFallback.getEglDisplayHandle(), glFallback.getEglConfigHandle(),
                        glFallback.getEglContextHandle(), videoWidth, videoHeight,
                        widthMeters, distanceMeters, curve);
                if (bridge == null) return;
                bridge.setScreenLayout(widthMeters, distanceMeters, curve, 0.0f, false, passthrough);
                bridge.requestStreamRefreshRate(streamFps, passthrough);
                publishDiagnostics();

                glesFallbackActive = bridge.isGlesFallback();
                Surface target = glesFallbackActive
                        ? (glFallback.initSurfaceTexture(videoWidth, videoHeight) ? glFallback.getInputSurface() : null)
                        : bridge.getSurface();
                if (target == null) return;
                activeVideoSurface = target;
                activeBarSurface = bridge.ensureBarSurface(OpenXrBarRenderer.BAR_WIDTH, OpenXrBarRenderer.BAR_HEIGHT);
                surfaceExposedToDecoder = true;
                ok.set(true);
                started.countDown();
                runFrameLoop();
            } catch (Throwable ignored) {
                // Handled below via ok=false / shutdown cleanup.
            } finally {
                running = false;
                pendingRecreate.set(null);
                started.countDown();
                releaseAllHeldInputsOnRenderThread();
                publishDiagnostics();
                runShutdownSequence(
                        surfaceExposedToDecoder, decoderDetachedLatch, SHUTDOWN_WAIT_MS,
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

        try { started.await(SHUTDOWN_WAIT_MS, TimeUnit.MILLISECONDS); }
        catch (InterruptedException e) { Thread.currentThread().interrupt(); }
        if (!ok.get()) { close(); return false; }
        return true;
    }

    public Surface getVideoSurface() { return activeVideoSurface; }
    public boolean isSessionRunning() { return sessionRunning; }
    public boolean isGlesFallbackActive() { return glesFallbackActive; }
    public int getGlesFramesDrawn() { return glesFramesDrawn.get(); }
    public long getFramesSubmitted() { return framesSubmitted; }
    public void setReconnecting(boolean reconnecting) { this.reconnecting = reconnecting; }
    public void requestReleaseHeldInputs() { releaseInputsRequested.set(true); }

    /** Queues a picture size/aspect update (16:9..32:9 or mid-stream resize) on the render thread. */
    public void updateVideoSize(int width, int height) {
        if (width > 0 && height > 0) {
            videoWidth = width;
            videoHeight = height;
            pendingVideoSize.set(new int[] {width, height});
        }
    }

    /**
     * Non-blocking request for the render thread to recreate the video swapchain once the caller
     * has detached or stopped {@code MediaCodec}. Result arrives via
     * {@link LifecycleListener#onXrVideoSurfaceRecreated(int, Surface)}.
     */
    public boolean requestRecreateVideoSwapchain(int generation, int width, int height) {
        if (!running) return false;
        pendingRecreate.set(new int[] {generation, Math.max(1, width), Math.max(1, height)});
        return true;
    }

    @Override
    public void close() {
        running = false;
        pendingRecreate.set(null);
        decoderDetachedLatch.countDown();
        Future<?> future = renderFuture;
        renderFuture = null;
        if (future != null && renderThread != Thread.currentThread()) {
            try { future.get(SHUTDOWN_WAIT_MS, TimeUnit.MILLISECONDS); }
            catch (Exception ignored) { if (Thread.currentThread().isInterrupted()) Thread.currentThread().interrupt(); }
        }
        renderThread = null;
    }

    /**
     * Authoritative teardown order for both XR-initiated exit ({@code BAR_EXIT} / {@code TICK_EXIT})
     * and Activity-initiated exit ({@code onDestroy}):
     * 1) Render thread stops submitting frames and releases held inputs.
     * 2) If {@code surfaceExposed}, render thread notifies Activity ({@code onXrSessionExited} ->
     *    {@code finish()}) and waits on {@code decoderDetachedLatch} while {@code onDestroy()} stops
     *    {@code MediaCodec} + joins the stop thread boundedly before counting down the latch.
     * 3) Only AFTER {@code MediaCodec} has released the surface does the render thread destroy
     *    OpenXR swapchains, clean up {@code SurfaceTexture}/{@code Surface}, and release EGL.
     */
    static void runShutdownSequence(
            boolean surfaceExposed, CountDownLatch decoderDetachedLatch, long timeoutMs,
            Runnable notifyActivityExit, Runnable closeBridge, Runnable cleanupSurface, Runnable releaseEgl) {
        if (notifyActivityExit != null) notifyActivityExit.run();
        if (surfaceExposed && decoderDetachedLatch != null) {
            try { decoderDetachedLatch.await(timeoutMs, TimeUnit.MILLISECONDS); }
            catch (InterruptedException e) { Thread.currentThread().interrupt(); }
        }
        if (closeBridge != null) closeBridge.run();
        if (cleanupSurface != null) cleanupSurface.run();
        if (releaseEgl != null) releaseEgl.run();
    }

    /** Single-owner GLES fallback video frame order: latch first, acquire/draw/release only if fresh. */
    static boolean stepGlesVideoFrame(
            BooleanSupplier latchPending, boolean seeded, IntSupplier acquireTex,
            IntConsumer blitLatched, IntConsumer clearTex, Runnable releaseTex) {
        boolean fresh = latchPending.getAsBoolean();
        if (!fresh && seeded) return true;
        int texId = acquireTex.getAsInt();
        if (texId == 0) return seeded;
        if (fresh) blitLatched.accept(texId);
        else clearTex.accept(texId);
        releaseTex.run();
        return true;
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
            drainPendingCommandsOnRenderThread();
            if (releaseInputsRequested.getAndSet(false)) releaseAllHeldInputsOnRenderThread();
            int tick = bridge.beginTick();
            if (tick == OpenXrScreenBridge.TICK_EXIT) { running = false; break; }
            drainPendingCommandsOnRenderThread();

            if (bridge.takeStoppingEvent()) {
                releaseAllHeldInputsOnRenderThread();
                if (listener != null) listener.onXrSessionStopping();
            }
            int code = bridge.getLifecycleCode();
            if (code != lastLifecycleCode) {
                if (lastLifecycleCode == OpenXrScreenBridge.LIFECYCLE_FOCUSED
                        && code != OpenXrScreenBridge.LIFECYCLE_FOCUSED) {
                    releaseAllHeldInputsOnRenderThread();
                }
                lastLifecycleCode = code;
                publishDiagnostics();
            }
            if (bridge.takeStreamRebindNeeded()) {
                reconnecting = true;
                if (listener != null) listener.onXrStreamRebindNeeded(activeVideoSurface);
            }
            if (tick == OpenXrScreenBridge.TICK_NOT_RUNNING) {
                sessionRunning = false;
                try { Thread.sleep(IDLE_SLEEP_MS); }
                catch (InterruptedException e) { Thread.currentThread().interrupt(); break; }
                continue;
            }
            sessionRunning = true;
            boolean shouldRender = tick == OpenXrScreenBridge.TICK_SHOULD_RENDER;
            if (shouldRender) {
                boolean externalPad = inputCallbacks != null && inputCallbacks.hasExternalHardwareGamepad();
                if (bridge.pollInputInto(externalPad, System.nanoTime(), inputBuf)) dispatchPolledInput(inputBuf);
                if (!running) { bridge.endTick(false); break; }
                renderVideoSwapchain();
            }
            if (!bridge.endTick(shouldRender)) { running = false; break; }
            framesSubmitted = bridge.getFramesSubmitted();
        }
    }

    private void drainPendingCommandsOnRenderThread() {
        int[] resize = pendingVideoSize.getAndSet(null);
        if (resize != null && bridge != null) bridge.setVideoSize(resize[0], resize[1]);
        int[] cmd = pendingRecreate.getAndSet(null);
        if (cmd == null || bridge == null || !running) return;
        Surface fresh = null;
        try {
            Surface direct = bridge.recreateVideoSwapchain(cmd[1], cmd[2]);
            videoWidth = cmd[1];
            videoHeight = cmd[2];
            if (glesFallbackActive && glFallback != null) {
                videoSwapchainSeeded = false;
                fresh = glFallback.getInputSurface();
            } else if (direct != null) {
                activeVideoSurface = direct;
                fresh = direct;
            }
        } catch (Throwable ignored) {}
        if (listener != null) listener.onXrVideoSurfaceRecreated(cmd[0], fresh);
    }

    private void renderVideoSwapchain() {
        if (bridge == null || !glesFallbackActive || glFallback == null) return;
        final boolean srgb = bridge.isSrgbSwapchain();
        final int w = videoWidth, h = videoHeight;
        videoSwapchainSeeded = stepGlesVideoFrame(
                glFallback::latchPendingFrame, videoSwapchainSeeded, bridge::acquireFallbackTexture,
                texId -> { if (glFallback.blitLatchedToTexture(texId, w, h, srgb)) glesFramesDrawn.incrementAndGet(); },
                texId -> glFallback.clearTexture(texId, w, h, 0.0f, 0.0f, 0.0f, 1.0f),
                bridge::releaseFallbackTexture);
    }

    private void dispatchPolledInput(int[] out) {
        int target = out[0], barHover = out[2], barClick = out[3];
        int widthCm = out[16], distCm = out[17], curvePct = out[18], roomOn = out[19];
        int[] barState = {barHover, widthCm, distCm, curvePct, roomOn, reconnecting ? 1 : 0};
        if (!Arrays.equals(lastBarState, barState)) {
            System.arraycopy(barState, 0, lastBarState, 0, barState.length);
            redrawSlimBar(barHover, widthCm, distCm, curvePct, roomOn != 0, reconnecting);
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
                boolean left = onScreen && (mask & 1) != 0, right = onScreen && (mask & 2) != 0,
                        middle = onScreen && (mask & 4) != 0;
                if (onScreen) {
                    conn.sendMousePosition((short) out[12], (short) out[13],
                            (short) Math.min(videoWidth, Short.MAX_VALUE),
                            (short) Math.min(videoHeight, Short.MAX_VALUE));
                }
                updateMouseButton(conn, MouseButtonPacket.BUTTON_LEFT, left, prevLeftDown);
                updateMouseButton(conn, MouseButtonPacket.BUTTON_RIGHT, right, prevRightDown);
                updateMouseButton(conn, MouseButtonPacket.BUTTON_MIDDLE, middle, prevMiddleDown);
                prevLeftDown = left; prevRightDown = right; prevMiddleDown = middle;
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
                Bitmap bmp = barRenderer.drawToBitmap(hoveredSlot, widthCm, distCm, curvePct, roomOn, reconnectingNow);
                if (glFallback != null) glFallback.uploadBitmapToTexture(bmp, barTexId);
                bridge.releaseBarFallbackTexture();
            }
        } else if (activeBarSurface != null) {
            barRenderer.drawToSurface(activeBarSurface, hoveredSlot, widthCm, distCm, curvePct, roomOn, reconnectingNow);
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
        if (conn != null) conn.sendControllerInput((short) 0, (short) 1, 0, (byte) 0, (byte) 0, (short) 0, (short) 0, (short) 0, (short) 0);
    }

    private void releaseHeldPointerButtons(NvConnection conn) {
        if (conn != null) {
            updateMouseButton(conn, MouseButtonPacket.BUTTON_LEFT, false, prevLeftDown);
            updateMouseButton(conn, MouseButtonPacket.BUTTON_RIGHT, false, prevRightDown);
            updateMouseButton(conn, MouseButtonPacket.BUTTON_MIDDLE, false, prevMiddleDown);
        }
        prevLeftDown = prevRightDown = prevMiddleDown = false;
    }

    private static void updateMouseButton(NvConnection conn, byte button, boolean nowDown, boolean wasDown) {
        if (nowDown && !wasDown) conn.sendMouseButtonDown(button);
        else if (!nowDown && wasDown) conn.sendMouseButtonUp(button);
    }
}
