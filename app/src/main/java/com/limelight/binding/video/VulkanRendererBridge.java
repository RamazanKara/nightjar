package com.limelight.binding.video;

import android.content.Context;
import android.view.Surface;

import com.limelight.LimeLog;

import java.io.File;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;

/**
 * Java side of the native Vulkan video renderer (app/src/main/jni/vulkan).
 * Adapted from MoreOrLessSoftware/moonlight-android. Modified 2026-12-30 for
 * RamazanKara/Rubylight to follow Phone performance hints, report persistent HDR dataspace mismatches and remove duplicate latency counters.
 *
 * The decoder renders into {@link #getDecoderSurface()}. Native code imports each decoded
 * frame into Vulkan without a copy, converts and dithers it, and presents it on the output
 * surface at the vsync its frame pacing mode picks.
 */
public class VulkanRendererBridge {
    /** A present report's screen time when the screen could not tell (a front buffer, say). */
    public static final long NO_SCANOUT = -1;

    /** {@link #getHdr10PlusState()}: no frame with HDR10+ was presented yet. */
    public static final int HDR10_PLUS_NONE = 0;
    /** HDR10+ reaches the output window. */
    public static final int HDR10_PLUS_PASSED = 1;
    /** The output window refused HDR10+, for the rest of the stream; HDR10's static metadata stays. */
    public static final int HDR10_PLUS_REFUSED = 2;

    /** {@link #getColorLutStatusState()}: no 3D LUT resident. */
    public static final int LUT_STATUS_NONE = 0;
    /** 3D LUT texture uploaded and bound; pipeline pending first frame. */
    public static final int LUT_STATUS_UPLOADED = 1;
    /** 3D LUT texture and graphics pipeline are active on the GPU. */
    public static final int LUT_STATUS_ACTIVE = 2;
    /** 3D LUT upload or pipeline creation failed on the GPU. */
    public static final int LUT_STATUS_FAILED = 3;

    interface NativeOps {
        void loadLibrary();
        boolean probe(String customHooksDir, String customDriverDir, String customDriverName);
        boolean probedHdrColorSpaces();
        String lastError();
        long create(Surface output, int streamWidth, int streamHeight, int streamFps,
                    int framePacing, int jitterBuffer, int ditherMode, int colorspace,
                    boolean fullRange, boolean tenBit, boolean hlg, float displayRefreshHz,
                    String codec, String decoderName, String traceDirectory,
                    boolean frontBuffer, long frameWarpApi, long frameGenApi,
                    String customHooksDir, String customDriverDir, String customDriverName);
        Surface getDecoderSurface(long handle);
        void destroy(long handle);
        default void stop(long handle) { nativeStop(handle); }
        default int takePresentedFrames(long handle) { return nativeTakePresentedFrames(handle); }
        default boolean takeDrawCounts(long handle, long[] out) { return nativeTakeDrawCounts(handle, out); }
    }

    static final NativeOps DEFAULT_NATIVE_OPS = new NativeOps() {
        @Override
        public void loadLibrary() {
            System.loadLibrary("vulkan_renderer");
        }

        @Override
        public boolean probe(String customHooksDir, String customDriverDir, String customDriverName) {
            return customDriverDir != null
                    ? nativeProbeCustom(customHooksDir, customDriverDir, customDriverName)
                    : nativeProbe();
        }

        @Override
        public boolean probedHdrColorSpaces() {
            return nativeProbedHdrColorSpaces();
        }

        @Override
        public String lastError() {
            return nativeLastError();
        }

        @Override
        public long create(Surface output, int streamWidth, int streamHeight, int streamFps,
                           int framePacing, int jitterBuffer, int ditherMode, int colorspace,
                           boolean fullRange, boolean tenBit, boolean hlg, float displayRefreshHz,
                           String codec, String decoderName, String traceDirectory,
                           boolean frontBuffer, long frameWarpApi, long frameGenApi,
                           String customHooksDir, String customDriverDir, String customDriverName) {
            return nativeCreate(output, streamWidth, streamHeight, streamFps, framePacing, jitterBuffer, ditherMode,
                    colorspace, fullRange, tenBit, hlg, displayRefreshHz, codec, decoderName, traceDirectory,
                    frontBuffer, linearMark(appContext), BUILD, frameWarpApi,
                    frameGenApi, customHooksDir, customDriverDir, customDriverName);
        }

        @Override
        public Surface getDecoderSurface(long handle) {
            return nativeGetDecoderSurface(handle);
        }

        @Override
        public void destroy(long handle) {
            nativeDestroy(handle);
        }
    };

    static volatile NativeOps nativeOps = DEFAULT_NATIVE_OPS;

    /** Names this build in the mark of {@link #linearMark}. By its name: every beta has the version code of the release before. */
    private static final int BUILD = com.limelight.BuildConfig.VERSION_NAME.hashCode();

    /** Where the native side notes that it began setting the linear front buffer up; it stands there after a crash. */
    static String linearMark(Context context) {
        return context == null ? null : new File(context.getNoBackupFilesDir(), "linear-front-buffer").getPath();
    }

    private static final class ProbeResult {
        final boolean supported;
        final boolean hdrColorSpaces;
        final String unsupportedReason;
        final boolean probedWithoutAppContext;

        ProbeResult(boolean supported, boolean hdrColorSpaces, String unsupportedReason,
                    boolean probedWithoutAppContext) {
            this.supported = supported;
            this.hdrColorSpaces = hdrColorSpaces;
            this.unsupportedReason = unsupportedReason;
            this.probedWithoutAppContext = probedWithoutAppContext;
        }
    }

    // Lock order: PROBE_LOCK -> GpuDriverStore.class -> STATE_LOCK.
    // STATE_LOCK is a pure leaf lock protecting appContext/probeResult/probeGeneration so
    // setAppContext() and onCustomDriverChanged() never contend with in-flight GpuDriverStore probes.
    private static final Object PROBE_LOCK = new Object();
    private static final Object STATE_LOCK = new Object();
    private static volatile Context appContext;
    private static volatile ProbeResult probeResult;
    private static long probeGeneration;

    // handle and decoderSurface are used under the gate's lock once the renderer is running
    private final RendererGate gate = new RendererGate();
    private long handle;
    private long hintTargetNs;
    private Surface decoderSurface;
    private GpuDriverStore.Driver activeCustomDriver;
    private Context activeDriverContext;
    // Set when the native stop returned: the renderer no longer uses the output window
    private volatile boolean stopped;
    // What it counted up to its stop, which nothing draws after, until taken: the gate stays closed then
    private final AtomicInteger lastPresentedFrames = new AtomicInteger();
    private final AtomicReference<long[]> lastDrawCounts = new AtomicReference<>();

    VulkanRendererBridge(long handle) {
        this.handle = handle;
    }

    /**
     * Supplies the application context so the Vulkan video renderer can use the user's selected
     * custom Vulkan driver from {@link GpuDriverStore} when one is configured.
     */
    public static void setAppContext(Context context) {
        if (context == null) return;
        Context app = context.getApplicationContext();
        Context resolved = app != null ? app : context;
        synchronized (STATE_LOCK) {
            boolean wasNull = appContext == null;
            appContext = resolved;
            if (wasNull || (probeResult != null && probeResult.probedWithoutAppContext)) {
                probeResult = null;
                probeGeneration++;
            }
        }
    }

    static void setAppContextForTest(Context context) {
        synchronized (STATE_LOCK) {
            boolean wasNull = appContext == null;
            appContext = context;
            if (context != null && (wasNull || (probeResult != null && probeResult.probedWithoutAppContext))) {
                probeResult = null;
                probeGeneration++;
            }
        }
    }

    static void onCustomDriverChanged() {
        synchronized (STATE_LOCK) {
            probeResult = null;
            probeGeneration++;
        }
    }

    /**
     * Whether this device can run the renderer. Needs Android 10 for the NDK APIs it uses,
     * plus Vulkan 1.1 with AHardwareBuffer import and YCbCr sampling.
     */
    public static boolean isSupported() {
        return probe().supported;
    }

    private static ProbeResult probe() {
        ProbeResult cached = probeResult;
        if (cached != null) {
            return cached;
        }
        synchronized (PROBE_LOCK) {
            cached = probeResult;
            if (cached != null) {
                return cached;
            }
            long startNs = System.nanoTime();
            boolean result = false;
            boolean hdr = false;
            String reason = null;
            Context ctx;
            long startGeneration;
            synchronized (STATE_LOCK) {
                ctx = appContext;
                startGeneration = probeGeneration;
            }
            boolean withoutAppContext = ctx == null;
            try {
                nativeOps.loadLibrary();
                GpuDriverStore.Driver custom = (ctx != null && GpuDriverStore.isSupported())
                        ? GpuDriverStore.selected(ctx) : null;
                if (custom != null) {
                    if (GpuDriverStore.beginUse(ctx, custom, false)) {
                        try {
                            String hooks = ctx.getApplicationInfo().nativeLibraryDir;
                            String dir = custom.directory.getAbsolutePath() + File.separator;
                            result = nativeOps.probe(hooks, dir, custom.libraryName);
                            if (result) {
                                hdr = nativeOps.probedHdrColorSpaces();
                            } else {
                                String detail = nativeOps.lastError();
                                LimeLog.warning("Custom GPU driver \"" + custom.name
                                        + "\" unavailable for Vulkan video renderer ("
                                        + (detail == null || detail.isEmpty() ? "probe failed" : detail)
                                        + "); checking system Vulkan driver");
                            }
                        } finally {
                            GpuDriverStore.endUse(ctx, custom, 0);
                        }
                    } else {
                        LimeLog.warning("Custom GPU driver skipped for Vulkan probe: its in-use marker could not be saved");
                    }
                }
                if (!result) {
                    result = nativeOps.probe(null, null, null);
                    hdr = result && nativeOps.probedHdrColorSpaces();
                    if (!result) {
                        reason = nativeOps.lastError();
                    }
                }
            } catch (UnsatisfiedLinkError e) {
                reason = "native library unavailable: " + e.getMessage();
            }
            String finalReason = result ? null : reason;
            LimeLog.info("Vulkan renderer supported: " + result + " (probe took " +
                    (System.nanoTime() - startNs) / 1000000 + " ms)" +
                    (result ? ", HDR colour spaces: " + hdr : "") +
                    (result || finalReason == null ? "" : ", " + finalReason));
            ProbeResult fresh = new ProbeResult(result, hdr, finalReason, withoutAppContext);
            synchronized (STATE_LOCK) {
                if (probeGeneration == startGeneration) {
                    probeResult = fresh;
                }
            }
            return fresh;
        }
    }

    /**
     * Whether the renderer runs here and its instance has VK_EXT_swapchain_colorspace: it then shows
     * HLG as well as HDR10, through the HDR colour spaces (Android 15+) or the window dataspace.
     */
    public static boolean drawsHlg() {
        ProbeResult result = probe();
        return result.supported && result.hdrColorSpaces;
    }

    /** Why {@link #isSupported()} is false, or null if it is true or not yet known. */
    public static String getUnsupportedReason() {
        ProbeResult cached = probeResult;
        return cached != null ? cached.unsupportedReason : null;
    }

    /** The native layer's last error text, or null; for the reason a start failed. */
    public static String getLastError() {
        ProbeResult cached = probeResult;
        return cached == null || !cached.supported ? null : nativeOps.lastError();
    }

    /**
     * Starts a renderer on the output surface, or returns null if it can't run there.
     *
     * @param framePacing one of PreferenceConfiguration.FRAME_PACING_*
     * @param jitterBuffer one of PreferenceConfiguration.JITTER_BUFFER_*
     * @param ditherMode 0 = off, 1 = low, 2 = high
     * @param colorspace one of MoonBridge.COLORSPACE_*
     * @param codec h264, hevc or av1, and decoderName the MediaCodec decoder, both recorded in
     *              pacer traces
     * @param traceDirectory where frame pacing traces are written when switched on with
     *                       {@code adb shell setprop debug.moonlight.pacer_trace 1}, or null
     * @param hlg the stream's HDR is HLG rather than PQ
     * @param frontBuffer draw directly into a shared image on arrival where supported (may tear)
     * @param frameWarpApi MoonBridge.frameWarpApi(): draw Frame Warp with the table at this address, or 0 not to
     * @param frameGenApi MoonBridge.frameGenApi(): fill the screen's spare refreshes with predicted pictures, or 0 not to
     */
    public static VulkanRendererBridge create(Surface output, int streamWidth, int streamHeight, int streamFps,
                                              int framePacing, int jitterBuffer, int ditherMode, int colorspace,
                                              boolean fullRange, boolean tenBit, boolean hlg, float displayRefreshHz,
                                              String codec, String decoderName, String traceDirectory,
                                              boolean frontBuffer, long frameWarpApi, long frameGenApi) {
        if (!isSupported()) {
            return null;
        }

        Context ctx = appContext;
        GpuDriverStore.Driver custom = (ctx != null && GpuDriverStore.isSupported())
                ? GpuDriverStore.selected(ctx) : null;
        if (custom != null && GpuDriverStore.videoImportFailed(ctx, custom)) {
            LimeLog.warning("Custom GPU driver \"" + custom.name
                    + "\" previously failed to import MediaCodec frames; using system Vulkan driver for this stream"
                    + " (PyroWave keeps using \"" + custom.name + "\")");
            custom = null;
        }
        if (custom != null) {
            if (GpuDriverStore.beginUse(ctx, custom, false)) {
                String hooks = ctx.getApplicationInfo().nativeLibraryDir;
                String dir = custom.directory.getAbsolutePath() + File.separator;
                boolean handedOff = false;
                try {
                    long customHandle = nativeOps.create(output, streamWidth, streamHeight, streamFps, framePacing,
                            jitterBuffer, ditherMode, colorspace, fullRange, tenBit, hlg, displayRefreshHz, codec,
                            decoderName, traceDirectory, frontBuffer, frameWarpApi, frameGenApi, hooks, dir,
                            custom.libraryName);
                    if (customHandle != 0) {
                        VulkanRendererBridge bridge = new VulkanRendererBridge(customHandle);
                        bridge.activeCustomDriver = custom;
                        bridge.activeDriverContext = ctx;
                        bridge.decoderSurface = nativeOps.getDecoderSurface(customHandle);
                        if (bridge.decoderSurface != null) {
                            handedOff = true;
                            LimeLog.info("Vulkan video renderer started with custom GPU driver: " + custom.name);
                            return bridge;
                        }
                        String detail = nativeOps.lastError();
                        LimeLog.warning("Custom GPU driver \"" + custom.name
                                + "\" produced no decoder surface ("
                                + (detail == null || detail.isEmpty() ? "unknown error" : detail)
                                + "); falling back to system Vulkan driver");
                        handedOff = true;
                        bridge.destroy();
                    } else {
                        String detail = nativeOps.lastError();
                        LimeLog.warning("Custom GPU driver \"" + custom.name
                                + "\" could not start Vulkan video renderer ("
                                + (detail == null || detail.isEmpty() ? "init failed" : detail)
                                + "); falling back to system Vulkan driver");
                    }
                } finally {
                    if (!handedOff) {
                        GpuDriverStore.endUse(ctx, custom, 0);
                    }
                }
            } else {
                LimeLog.warning("Custom GPU driver skipped for Vulkan video renderer: its in-use marker could not be saved; using system Vulkan driver");
            }
        }

        long handle = nativeOps.create(output, streamWidth, streamHeight, streamFps, framePacing, jitterBuffer,
                ditherMode, colorspace, fullRange, tenBit, hlg, displayRefreshHz, codec, decoderName, traceDirectory,
                frontBuffer, frameWarpApi, frameGenApi, null, null, null);
        if (handle == 0) {
            LimeLog.warning("Vulkan renderer could not start: " + nativeOps.lastError());
            return null;
        }

        VulkanRendererBridge bridge = new VulkanRendererBridge(handle);
        bridge.decoderSurface = nativeOps.getDecoderSurface(handle);
        if (bridge.decoderSurface == null) {
            LimeLog.warning("Vulkan renderer has no decoder surface: " + nativeOps.lastError());
            bridge.destroy();
            return null;
        }
        return bridge;
    }

    /** Name of the custom GPU driver active on this renderer, or null if using the system Vulkan driver. */
    public String getCustomDriverName() {
        return activeCustomDriver != null ? activeCustomDriver.name : null;
    }

    /** Surface for the decoder to render into */
    public Surface getDecoderSurface() {
        return decoderSurface;
    }

    /**
     * Notes network timing for the frame pacing trace as the frame goes to the decoder.
     * {@code hostPtsUs} comes back on the decoded image. Receive and enqueue times use the
     * session clock. The monotonic {@code receiveTimeNs} lets us read it without a JNI call.
     * {@code hostProcessingLatency} is in tenths of a millisecond (0 if unknown).
     * {@code bytes} is the frame's encoded size, 0 when not known: frame generation tells by it which
     * frames the host sent again for a game slower than the stream.
     */
    public void noteFrameReceived(long hostPtsUs, long receiveTimeUs, long enqueueTimeUs,
                                  long receiveTimeNs, char hostProcessingLatency, int bytes) {
        if (!gate.enter()) return;
        try {
            if (handle != 0) {
                long sessionNowUs = receiveTimeNs > 0
                        ? receiveTimeUs + (System.nanoTime() - receiveTimeNs) / 1000L
                        : com.limelight.nvstream.jni.MoonBridge.sessionNowUs();
                nativeNoteReceived(handle, hostPtsUs, receiveTimeUs, enqueueTimeUs, hostProcessingLatency,
                        sessionNowUs, bytes);
            }
        } finally {
            gate.exit();
        }
    }

    /**
     * HDR10+ metadata for the frame queued to the decoder with this timestamp and the frames after
     * it, until the next call: the T.35 payload from the country code on (Hdr10PlusSei). Call it only
     * when the metadata changes, in decode order.
     */
    public void noteHdr10Plus(long hostPtsUs, byte[] t35) {
        if (!gate.enter()) return;
        try {
            if (handle != 0) {
                nativeNoteHdr10Plus(handle, hostPtsUs, t35);
            }
        } finally {
            gate.exit();
        }
    }

    /** One of HDR10_PLUS_NONE, HDR10_PLUS_PASSED and HDR10_PLUS_REFUSED. */
    public int getHdr10PlusState() {
        if (!gate.enter()) return HDR10_PLUS_NONE;
        try {
            return handle != 0 ? nativeHdr10PlusState(handle) : HDR10_PLUS_NONE;
        } finally {
            gate.exit();
        }
    }

    /**
     * Switches the jitter buffer for the rest of the stream.
     * @param jitterBuffer one of PreferenceConfiguration.JITTER_BUFFER_*
     */
    public void setJitterBuffer(int jitterBuffer) {
        if (!gate.enter()) return;
        try {
            if (handle != 0) {
                nativeSetJitterBuffer(handle, jitterBuffer);
            }
        } finally {
            gate.exit();
        }
    }

    /**
     * Whether VRR is chosen or the screen sets its own refresh (MediaCodecDecoderRenderer.vrrForHolds): then
     * Smoothest and FPS-capped pacing hold no frame for its turn, as MediaCodec holds none there.
     */
    public void setAdaptiveRefresh(boolean adaptive) {
        if (!gate.enter()) return;
        try {
            if (handle != 0) {
                nativeSetAdaptiveRefresh(handle, adaptive);
            }
        } finally {
            gate.exit();
        }
    }

    /** Zero releases the session, including while Android reports a warm or hot device. */
    void setPerformanceHints(long targetNs) {
        if (!gate.enter()) return;
        try {
            if (handle != 0 && hintTargetNs != targetNs) {
                hintTargetNs = targetNs;
                nativeSetPerformanceHints(handle, targetNs);
            }
        } finally {
            gate.exit();
        }
    }

    /**
     * Updates the stream's target frame rate mid-stream (e.g. host 0x553C rate change) so the
     * native Vulkan pacer recalculates Balanced turn cadence, held multiples, and phase slots.
     */
    public void setStreamFrameRateMilliHz(int fpsMilliHz) {
        if (!gate.enter()) return;
        try {
            if (handle != 0) {
                nativeSetStreamFrameRateMilliHz(handle, fpsMilliHz);
            }
        } finally {
            gate.exit();
        }
    }

    /**
     * How long after the display's vsync Choreographer's frame times are
     * ({@link android.view.Display#getAppVsyncOffsetNanos()}), which changes with the display mode
     */
    public void setVsyncOffset(long offsetNs) {
        if (!gate.enter()) return;
        try {
            if (handle != 0) {
                nativeSetVsyncOffset(handle, offsetNs);
            }
        } finally {
            gate.exit();
        }
    }

    public void setHdrMode(boolean enabled, byte[] hdrMetadata) {
        if (!gate.enter()) return;
        try {
            if (handle != 0) {
                nativeSetHdrMode(handle, enabled, hdrMetadata);
            }
        } finally {
            gate.exit();
        }
    }

    /**
     * Runs {@code reads}, which call this renderer, unless a call hangs in the graphics driver for longer than {@code waitMs}.
     * Once the renderer has stopped they get what it counted last, without waiting.
     */
    void whileItAnswers(long waitMs, Runnable reads) {
        boolean entered = gate.enter(waitMs);
        if (!entered && !gate.closed()) return;
        try {
            reads.run();
        } finally {
            if (entered) gate.exit();
        }
    }

    /** Frames presented since the last call; the last ones once the renderer has stopped. */
    public int takePresentedFrames() {
        if (!gate.enter()) return lastPresentedFrames.getAndSet(0);
        try {
            return handle != 0 ? nativeOps.takePresentedFrames(handle) : 0;
        } finally {
            gate.exit();
        }
    }

    /**
     * Fills {@code out} with what {@link VulkanStreamReport} reads, counted since the last call. A stopped
     * renderer gives its last counts once; false without a renderer, or while it is still stopping.
     */
    boolean takeDrawCounts(long[] out) {
        if (!gate.enter()) {
            long[] last = lastDrawCounts.getAndSet(null);
            if (last == null) return false;
            System.arraycopy(last, 0, out, 0, last.length);
            return true;
        }
        try {
            return handle != 0 && nativeOps.takeDrawCounts(handle, out);
        } finally {
            gate.exit();
        }
    }

    /**
     * Whether a front buffer was asked for but the device couldn't give one, so frames go
     * through the compositor's queue as usual. Known once the first frame is drawn.
     */
    public boolean isFrontBufferUnavailable() {
        if (!gate.enter()) return false;
        try {
            return handle != 0 && nativeIsFrontBufferUnavailable(handle);
        } finally {
            gate.exit();
        }
    }

    /** Whether frames are drawn into a front buffer. Known once the first frame is drawn. */
    public boolean isFrontBufferActive() {
        if (!gate.enter()) return false;
        try {
            return handle != 0 && nativeIsFrontBufferActive(handle);
        } finally {
            gate.exit();
        }
    }

    /**
     * Call before reading the output window itself (PixelCopy): with the linear front buffer the picture is on a layer
     * above it, and this draws it into the window. Takes a few milliseconds, and gives up after 300. False means the
     * window doesn't hold the picture. Once {@link #stop} has begun it is that which draws it there.
     */
    boolean pictureInWindow() {
        if (!gate.enter()) return true;
        try {
            return handle == 0 || nativePictureInWindow(handle);
        } finally {
            gate.exit();
        }
    }

    /**
     * Whether frames are drawn into a front buffer whose GPU driver did not confirm disabling
     * framebuffer compression after it was requested (e.g. Adreno UBWC stayed active). Known once
     * the first frame is drawn.
     */
    public boolean isFrontBufferCompressionUnconfirmed() {
        if (!gate.enter()) return false;
        try {
            return handle != 0 && nativeIsFrontBufferCompressionUnconfirmed(handle);
        } finally {
            gate.exit();
        }
    }

    /**
     * Whether the PC sends HDR but the surface took neither an HDR format nor the HDR window
     * dataspace, so the picture is tone mapped to SDR. Known once the HDR swapchain is made.
     */
    public boolean isHdrToneMapped() {
        if (!gate.enter()) return false;
        try {
            return handle != 0 && nativeIsHdrToneMapped(handle);
        } finally {
            gate.exit();
        }
    }

    /** A persistent conflict with the HDR stream on the decoder input to Vulkan or the output window. */
    boolean hasHdrDataspaceMismatch() {
        if (!gate.enter()) return false;
        try {
            return handle != 0 && nativeHasHdrDataspaceMismatch(handle);
        } finally {
            gate.exit();
        }
    }

    /** Whether it draws Frame Warp: create() was given its table and the renderer could set up its pass. */
    public boolean drawsFrameWarp() {
        if (!gate.enter()) return false;
        try {
            return handle != 0 && nativeDrawsFrameWarp(handle);
        } finally {
            gate.exit();
        }
    }

    /** Fills {@code out} with what {@link DeviceFrameGeneration} reads; false without a renderer. */
    boolean takeFrameGen(long[] out) {
        if (!gate.enter()) return false;
        try {
            return handle != 0 && nativeTakeFrameGen(handle, out);
        } finally {
            gate.exit();
        }
    }

    /** No predicted pictures until told otherwise: the device is too hot. */
    void setFrameGenPaused(boolean paused) {
        if (!gate.enter()) return;
        try {
            if (handle != 0) nativeSetFrameGenPaused(handle, paused);
        } finally {
            gate.exit();
        }
    }

    /** How the motion is found (FRAME_GEN_METHOD_* in frame_gen_api.h), also during the stream. */
    void setFrameGenMethod(int method) {
        if (!gate.enter()) return;
        try {
            if (handle != 0) nativeSetFrameGenMethod(handle, method);
        } finally {
            gate.exit();
        }
    }

    /** The magnifier to draw over each picture, {@link MagnifierLens#CLOSED} for none. */
    void setLens(MagnifierLens lens) {
        if (!gate.enter()) return;
        try {
            if (handle != 0) {
                nativeSetLens(handle, lens.x, lens.y, lens.width, lens.height, lens.spotX, lens.spotY, lens.zoom);
            }
        } finally {
            gate.exit();
        }
    }

    public boolean setColorLut(int size, float[] domainMin, float[] domainMax, byte[] rgba16f,
                               boolean forHdr, boolean enabled, long revision) {
        if (!gate.enter()) return false;
        try {
            if (handle == 0) return false;
            nativeSetColorLut(handle, size, domainMin, domainMax, rgba16f, forHdr, enabled, revision);
            return true;
        } finally {
            gate.exit();
        }
    }

    public void setColorLutEnabled(boolean enabled) {
        if (!gate.enter()) return;
        try {
            if (handle != 0) nativeSetColorLutEnabled(handle, enabled);
        } finally {
            gate.exit();
        }
    }

    public boolean clearColorLut(long revision) {
        if (!gate.enter()) return false;
        try {
            if (handle == 0) return false;
            nativeClearColorLut(handle, revision);
            return true;
        } finally {
            gate.exit();
        }
    }

    /**
     * Instant atomic packed {@code (revision << 2) | (state & 3)} status read (never blocks),
     * or {@code -1L} if the native presenter handle is closed.
     */
    public long getColorLutStatusPacked() {
        if (!gate.enter()) return -1L;
        try {
            return handle != 0 ? nativeColorLutStatusPacked(handle) : -1L;
        } finally {
            gate.exit();
        }
    }

    public long getColorLutStatusRevision() {
        if (!gate.enter()) return 0;
        try {
            return handle != 0 ? nativeColorLutStatusRevision(handle) : 0;
        } finally {
            gate.exit();
        }
    }

    public int getColorLutStatusState() {
        if (!gate.enter()) return LUT_STATUS_NONE;
        try {
            return handle != 0 ? nativeColorLutStatusState(handle) : LUT_STATUS_NONE;
        } finally {
            gate.exit();
        }
    }

    public boolean isColorLutActive() {
        if (!gate.enter()) return false;
        try {
            return handle != 0 && nativeIsColorLutActive(handle);
        } finally {
            gate.exit();
        }
    }

    /** Confirmed swapchain output domain (true = native HDR passthrough, false = SDR or tone-mapped). */
    public boolean isOutputHdr() {
        if (!gate.enter()) return false;
        try {
            return handle != 0 && nativeIsOutputHdr(handle);
        } finally {
            gate.exit();
        }
    }

    /** Incremented whenever swapchain creation settles or changes {@link #isOutputHdr()}. */
    public long getOutputDomainEpoch() {
        if (!gate.enter()) return 0;
        try {
            return handle != 0 ? nativeOutputDomainEpoch(handle) : 0;
        } finally {
            gate.exit();
        }
    }

    /**
     * Whether the screen reports when frames are shown, so {@link #takePresentReports(long[])} has
     * something to say. Without it there is no honest time to the screen.
     */
    public boolean reportsPresentTimes() {
        if (!gate.enter()) return false;
        try {
            return handle != 0 && nativeReportsPresentTimes(handle);
        } finally {
            gate.exit();
        }
    }

    /**
     * How frames ended up since the last call. out gets triples of the timestamp a frame was queued
     * to the decoder with (microseconds), the queue time (GPU submit for in-place draws) and the time
     * it reached the screen (both on the System.nanoTime() clock); the result is the number of
     * triples. A screen time of 0 means the frame never reached the screen (the queue time is 0
     * too), and {@link #NO_SCANOUT} that the screen could not tell. An all-zero triple
     * precedes the retained reports when the native queue overflowed.
     */
    public int takePresentReports(long[] out) {
        if (!gate.enter()) return 0;
        try {
            if (handle == 0) return 0;
            int n = nativeTakePresentReports(handle, out);
            for (int i = 0; i < n; i++) {
                out[3 * i] /= 1000;
            }
            return n;
        } finally {
            gate.exit();
        }
    }

    /**
     * Why the renderer gave up (device lost, or submits, imports or the swapchain kept failing),
     * or null while it is healthy. Once set, no further frames are presented.
     */
    public String getFatalReason() {
        if (!gate.enter()) return null;
        try {
            String reason = handle != 0 ? nativeFatalReason(handle) : null;
            if (reason != null && activeCustomDriver != null && activeDriverContext != null
                    && reason.contains("importing a decoded frame")) {
                GpuDriverStore.markVideoImportFailed(activeDriverContext, activeCustomDriver);
                LimeLog.warning("Custom GPU driver \"" + activeCustomDriver.name
                        + "\" failed to import MediaCodec frames (" + reason
                        + "); future MediaCodec streams will use the system Vulkan driver while PyroWave keeps using \""
                        + activeCustomDriver.name + "\"");
            }
            return reason;
        } finally {
            gate.exit();
        }
    }

    /** One line for the performance overlay */
    public String getRendererText() {
        if (!gate.enter()) return null;
        try {
            return handle != 0 ? nativeGetRendererText(handle) : null;
        } finally {
            gate.exit();
        }
    }

    /**
     * One line for the log and the problem report: the output and swapchain chosen, and how often
     * a render waited over half a refresh for a swapchain image or the GPU; null before the first
     * swapchain.
     */
    public String getDiagnosticsText() {
        if (!gate.enter()) return null;
        try {
            return handle != 0 ? nativeGetDiagnosticsText(handle) : null;
        } finally {
            gate.exit();
        }
    }

    /**
     * Pacing numbers for the performance overlay: a headline and details, separated by a
     * newline. Either may be empty.
     */
    public String getPacingText() {
        if (!gate.enter()) return null;
        try {
            return handle != 0 ? nativeGetPacingText(handle) : null;
        } finally {
            gate.exit();
        }
    }

    /**
     * Stops presenting and lets go of the output surface. Must be called before the output
     * surface is destroyed. The UI calls it as the surface goes, so it waits for the GPU only
     * {@link RendererGate#STOP_WAIT_MS} (#73). A stop still running then finishes on its own thread
     * after the UI has let the surface go: the renderer holds its own reference to the window, so
     * the swapchain and surface it releases then belong to an abandoned window rather than a freed
     * one, and {@link #destroy()} waits for that stop. Calls made meanwhile return their defaults.
     *
     * @return true when the native stop finished, so the output window is free; false while a stop
     *         that this call gave up waiting for is still running (a later call says so once it did)
     */
    public boolean stop() {
        if (!gate.stop(() -> {
            if (handle != 0) {
                long startNs = System.nanoTime();
                nativeOps.stop(handle);
                lastPresentedFrames.set(nativeOps.takePresentedFrames(handle));
                long[] counts = new long[VulkanStreamReport.COUNTS];
                if (nativeOps.takeDrawCounts(handle, counts)) lastDrawCounts.set(counts);
                LimeLog.info("Vulkan renderer stopped in " + (System.nanoTime() - startNs) / 1000000 + " ms");
            }
            stopped = true;
        })) {
            LimeLog.warning("Vulkan renderer still stopping after " + RendererGate.STOP_WAIT_MS + " ms; not waiting for it");
        }
        return stopped;
    }

    /**
     * Frees the renderer, waiting for the GPU as long as that takes, so never on the UI thread.
     * The decoder must be released first.
     */
    public void destroy() {
        gate.free(() -> {
            try {
                if (decoderSurface != null) {
                    decoderSurface.release();
                    decoderSurface = null;
                }
                if (handle != 0) {
                    long startNs = System.nanoTime();
                    nativeOps.destroy(handle);
                    handle = 0;
                    LimeLog.info("Vulkan renderer freed in " + (System.nanoTime() - startNs) / 1000000 + " ms");
                }
            } finally {
                if (activeCustomDriver != null && activeDriverContext != null) {
                    GpuDriverStore.endUse(activeDriverContext, activeCustomDriver, 0);
                }
                activeCustomDriver = null;
                activeDriverContext = null;
            }
        });
    }

    private static native boolean nativeProbe();
    private static native boolean nativeProbeCustom(String customHooksDir, String customDriverDir, String customDriverName);
    private static native boolean nativeProbedHdrColorSpaces();
    private static native String nativeLastError();
    private static native String nativeFatalReason(long handle);
    private static native long nativeCreate(Surface output, int streamWidth, int streamHeight, int streamFps,
                                            int framePacing, int jitterBuffer, int ditherMode, int colorspace,
                                            boolean fullRange, boolean tenBit, boolean hlg, float displayRefreshHz,
                                            String codec, String decoderName, String traceDirectory,
                                            boolean frontBuffer, String linearMark, int appVersion, long frameWarpApi,
                                            long frameGenApi,
                                            String customHooksDir, String customDriverDir, String customDriverName);
    private static native Surface nativeGetDecoderSurface(long handle);
    private static native void nativeNoteReceived(long handle, long hostPtsUs, long receiveTimeUs, long enqueueTimeUs,
                                                  char hostProcessingLatency, long sessionNowUs, int bytes);
    private static native void nativeSetHdrMode(long handle, boolean enabled, byte[] hdrMetadata);
    private static native void nativeNoteHdr10Plus(long handle, long hostPtsUs, byte[] t35);
    private static native int nativeHdr10PlusState(long handle);
    private static native void nativeSetJitterBuffer(long handle, int jitterBuffer);
    private static native void nativeSetAdaptiveRefresh(long handle, boolean adaptive);
    private static native void nativeSetPerformanceHints(long handle, long targetNs);
    private static native void nativeSetStreamFrameRateMilliHz(long handle, int fpsMilliHz);
    private static native void nativeSetVsyncOffset(long handle, long offsetNs);
    private static native int nativeTakePresentedFrames(long handle);
    private static native boolean nativeTakeDrawCounts(long handle, long[] out);
    private static native boolean nativeIsFrontBufferUnavailable(long handle);
    private static native boolean nativeIsFrontBufferActive(long handle);
    private static native boolean nativePictureInWindow(long handle);
    private static native boolean nativeIsFrontBufferCompressionUnconfirmed(long handle);
    private static native boolean nativeIsHdrToneMapped(long handle);
    private static native boolean nativeHasHdrDataspaceMismatch(long handle);
    private static native boolean nativeDrawsFrameWarp(long handle);
    private static native boolean nativeTakeFrameGen(long handle, long[] out);
    private static native void nativeSetFrameGenPaused(long handle, boolean paused);
    private static native void nativeSetFrameGenMethod(long handle, int method);
    private static native void nativeSetLens(long handle, float x, float y, float width, float height,
                                             float spotX, float spotY, float zoom);
    private static native void nativeSetColorLut(long handle, int size, float[] domainMin, float[] domainMax,
                                                 byte[] rgba16f, boolean forHdr, boolean enabled, long revision);
    private static native void nativeSetColorLutEnabled(long handle, boolean enabled);
    private static native void nativeClearColorLut(long handle, long revision);
    private static native long nativeColorLutStatusPacked(long handle);
    private static native long nativeColorLutStatusRevision(long handle);
    private static native int nativeColorLutStatusState(long handle);
    private static native boolean nativeIsColorLutActive(long handle);
    private static native boolean nativeIsOutputHdr(long handle);
    private static native long nativeOutputDomainEpoch(long handle);
    private static native boolean nativeReportsPresentTimes(long handle);
    private static native int nativeTakePresentReports(long handle, long[] out);
    private static native String nativeGetRendererText(long handle);
    private static native String nativeGetPacingText(long handle);
    private static native String nativeGetDiagnosticsText(long handle);
    private static native void nativeStop(long handle);
    private static native void nativeDestroy(long handle);
}
