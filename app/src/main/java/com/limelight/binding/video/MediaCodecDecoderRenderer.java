package com.limelight.binding.video;

import java.nio.ByteBuffer;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;

import android.app.Activity;
import android.content.Context;
import android.hardware.display.DisplayManager;
import android.media.MediaCodec;
import android.media.MediaCodec.BufferInfo;
import android.media.MediaCodecInfo;
import android.media.MediaFormat;
import android.os.Build;
import android.os.Debug;
import android.os.Handler;
import android.os.Process;
import android.os.SystemClock;
import android.view.Choreographer;
import android.view.Display;
import android.view.Surface;

import com.limelight.BuildConfig;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.nvstream.av.video.HostTimingReport;
import com.limelight.nvstream.av.video.VideoDecoderRenderer;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarJni;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.preferences.FrameGenerationChoice;
import com.limelight.preferences.PreferenceConfiguration;

/**
 * Android hardware video decoder and renderer coordinating {@link MediaCodec}, Vulkan/PyroWave
 * output paths, V-Sync pacing, HDR, and codec recovery.
 */
public class MediaCodecDecoderRenderer extends VideoDecoderRenderer implements Choreographer.FrameCallback {

    public static final int PYROWAVE_NOT_OFFERED = -1, PYROWAVE_FULL_CHROMA = -2, PYROWAVE_NO_HDR_ON_PC = -3;
    public static final String LATENCY_CSV_NAME = "butterpollo-latency.csv", LATENCY_CSV_EXPORT_NAME = "nightjar-latency.csv";
    static final String COVERING_SWITCH = "covering_max";
    static final int PACKED_10BIT_MODES = 0b1010, HDR_STATIC_INFO_OUTPUTS = 60;
    static final long SCHEDULED_LATCH_ROOM_NS = 1_000_000L;
    static final String ISSUE_HOST_NO_TEN_BIT = "host doesn't offer 10-bit full chroma", ISSUE_NO_TEN_BIT_IN_COMMON = "this device and PC share no 10-bit full chroma mode";
    static final String ISSUE_NO_HDR10_DISPLAY = "this display does not report HDR10", ISSUE_NO_TEN_BIT_OUTPUT = "the GPU offers no 10-bit BT.2020 PQ output surface", ISSUE_TEN_BIT_SAMPLING = "the decoder's raw 10-bit output could not be sampled";
    static final int CR_MAX_TRIES = 10, CR_RECOVERY_TYPE_NONE = 0, CR_RECOVERY_TYPE_FLUSH = 1, CR_RECOVERY_TYPE_RESTART = 2, CR_RECOVERY_TYPE_RESET = 3;
    static final int CR_FLAG_INPUT_THREAD = 0x1, CR_FLAG_RENDER_THREAD = 0x2, CR_FLAG_CHOREOGRAPHER = 0x4, CR_FLAG_ALL = CR_FLAG_INPUT_THREAD | CR_FLAG_RENDER_THREAD | CR_FLAG_CHOREOGRAPHER;

    MediaCodecInfo avcDecoder, hevcDecoder, av1Decoder, hevcDecoder10, av1Decoder10, dolbyVisionDecoder, dolbyVisionAv1Decoder;
    volatile int announcedHdrFormat;
    /** This stream's ANNOUNCE asked for HDR10+ with packed 4:4:4. */
    volatile boolean packedHdr10Plus;
    // The announced Dolby Vision 8.1 stream was asked for full range.
    volatile boolean dolbyVisionFullRange;
    volatile boolean dolbyVisionFailed, dolbyVisionActive, reconfigureRequested, packedTenBitOffered, fullRangeFallbackAttempted, fullRangeVulkanPending, fullRangeVulkanActive, rebuildForVulkan, externalXrSurface, stopping;
    String vividSeiDropDecoder, packedTenBitIssue, glRenderer;
    volatile byte[] currentHdrMetadata, uncheckedHdrStaticInfo;
    volatile Boolean currentHdrMode;
    final HdrDisplayDiagnostics hdrDisplayDiagnostics = new HdrDisplayDiagnostics();
    final AtomicReference<HdrDisplayDiagnostics.StaticMetadataState> hdrStaticMetadataState =
            new AtomicReference<>(HdrDisplayDiagnostics.StaticMetadataState.ABSENT);
    Context context;
    Activity activity;
    volatile MediaCodec videoDecoder;
    // The previous videoDecoder was abandoned unreleased (its input worker outlived teardown):
    // it is never reused — the reference is dropped in cleanup and the next configure creates a
    // fresh instance — and the flag says so until the next successful configure.
    volatile boolean decoderAbandoned;
    /** PyroWave follows the PC's frame times above the refresh rate Android reports (FramePacingPolicy.pyroWaveMode). */
    private volatile boolean pyroWaveOffRefresh;
    Thread rendererThread;
    boolean adaptivePlayback, refFrameInvalidationHevc, refFrameInvalidationHevc10, refFrameInvalidationAv110, refFrameInvalidationActive, coveringRefused, wantVulkan, vulkanHdr10Plus, vulkanHandedBack, restartRecreates, refreshSlotsEnabled, sourceBeatEnabled, bunchesEnabled, directHdr10Plus, directHdr10PlusProfileSupported, directHdr10PlusParamRefused, hdr10PlusProfileRefused;
    volatile boolean outputHasArrSupport, directHdr10PlusParamApplied, directHdr10PlusOutputConfirmed, directHdr10PlusPresent;
    int videoFormat, consecutiveCrashCount, codecRecoveryThreadQuiescedFlags, pyroWaveUnavailableReason, requiredInputBufferSize, heldIndex, lastFrameNumber, hdrStaticInfoOutputs, numSpsIn, numPpsIn, numVpsIn;
    volatile int initialWidth, initialHeight, renderWidth, renderHeight, codecRecoveryAttempts, hangResetGeneration;
    Packed444 packing;
    volatile int maxDecodeWidth, maxDecodeHeight, expectedWidth, expectedHeight, framesOutAtHangReset = -1, hottestThermalLevel = ThermalMonitor.NORMAL, thermalLevel = ThermalMonitor.NORMAL, refreshRate, streamFrameRateMilliHz, streamBitrateKbps, heldAnchorRefreshes = 1, numPicturesReceived, numFramesIn, numIdrFramesIn, numFramesOut, decoderDepthBase;
    final AtomicInteger numFramesRendered = new AtomicInteger();
    int[] coveringSize;
    volatile Surface renderTarget;
    private final BackgroundOutput backgroundOutput = new BackgroundOutput(this);
    // Published under codecRecoveryMonitor (MediaCodecVulkanHelper.publishUpscaler, which drops
    // the candidate when stopping); volatile for the unsynchronized readers (presenter, pacing,
    // prepareForStop on the UI thread, which must not wait on that monitor).
    volatile GlesUpscaler upscaler;
    volatile UpscalingPolicy upscalingPolicy;
    volatile VulkanRendererBridge vulkanRenderer;
    byte[] vulkanHdr10PlusNoted;
    volatile byte[] directHdr10PlusNoted;
    final Hdr10PlusSei.Scratch directHdr10PlusScratch = new Hdr10PlusSei.Scratch();
    CrashListener crashListener;
    PerfOverlayListener perfListener;
    AtomicInteger codecRecoveryType = new AtomicInteger(CR_RECOVERY_TYPE_NONE);
    final AtomicInteger pendingRenderedFrames = new AtomicInteger();
    /** A picture of this stream went to the screen ({@link #hasShownVideo}). */
    volatile boolean pictureShown;
    final Object codecRecoveryMonitor = new Object(), vsyncMonitor = new Object();
    long hangResetTimeoutMs = MediaCodecRecovery.HANG_RESET_TIMEOUT_MS, streamStartMs = -1, streamStartUptimeMs, balancedOnOutput, balancedOnVsync, vulkanOutputs, phaseReports;
    volatile long vsyncTimeNs, vsyncIntervalNs, vsyncPresentationDeadlineNs, appVsyncOffsetNs;
    volatile boolean hangResetPending, restartWithoutVendorKeys, recoveryAfterFailure, heatHoldsBitrate, heatEasesLoad, hostFrameTimes, hostPhaseLock, submitHints;
    volatile long inputWaitSinceMs = -1, lastVideoFrameTimeMs;
    // A test pins the output path's clocks here (MediaCodecBalancedQueueTest); 0 reads the system clocks.
    long testClockNs;
    long nowNs() { long t = testClockNs; return t != 0 ? t : System.nanoTime(); }
    long elapsedNs() { long t = testClockNs; return t != 0 ? t : SystemClock.elapsedRealtimeNanos(); }
    volatile SubmitHandoff<MediaCodecDecodeLoop.HandedUnit> submitHandoff;
    final Map<String, HungKeys> hungKeys = new ConcurrentHashMap<>();
    DecoderRecoveryBackoff recoveryBackoff = new DecoderRecoveryBackoff();
    volatile String decoderFailure, activeDecoderName, restartReason = "CodecException";
    volatile MediaFormat outputFormat;
    MediaFormat configuredFormat;
    boolean operatingRateFollowsStream;
    boolean customFrameRate;
    VideoStats activeWindowVideoStats, globalVideoStats;
    volatile KeyframeSafetyNet keyframeSafetyNet;
    volatile InputSpacer inputSpacer;
    volatile KeyframeSafetyNet.Counts repairCounts;
    final PyroWaveDecoderRenderer pyroWaveRenderer = new PyroWaveDecoderRenderer();
    final com.limelight.utils.LateFrames lateFrames =
            new com.limelight.utils.LateFrames(new com.limelight.utils.ChannelScan());
    final FrameLatencyStats frameLatencyStats;
    // Guarded by reconfigure.vulkanRateLock. A rate can arrive before start or during cleanup.
    private boolean mediaClockConfigured;
    private boolean mediaClockSync;
    private float lastHostClockMaxHz;
    private boolean lastHostClockAdaptive;
    private boolean lastHostClockSync;
    private boolean lastHostClockTrackContentRate;
    final HostFrameClock hostFrameClock = new HostFrameClock();
    final PresentScheduler presentScheduler = new PresentScheduler(hostFrameClock);
    final DecoderQueuePolicy.Residency residency = new DecoderQueuePolicy.Residency();
    final DecoderQueuePolicy.InFlight inFlight = new DecoderQueuePolicy.InFlight();
    final DecoderQueuePolicy.Debt debt = new DecoderQueuePolicy.Debt();
    final CompositorWatch compositorWatch = new CompositorWatch();
    final WrittenTimes writtenTimes = new WrittenTimes();
    Handler latencyHandler;
    volatile Handler renderCallbackHandler;
    volatile List<String> lowLatencyKeysVendor = new ArrayList<>();
    PreferenceConfiguration prefs;
    final IntRing outputBufferQueue = new IntRing();
    volatile int outputBufferQueueLimit = 1;
    volatile int configuredOutputBufferQueueLimit = 1;
    final RefreshSlots refreshSlots = new RefreshSlots();
    /** Ultra low latency plans nothing: what the screen could show of its pictures. */
    final ShownAtOnce shownAtOnce = new ShownAtOnce();
    final SourceBeat sourceBeat = new SourceBeat();
    /** Under outputBufferQueue's lock. */
    final Bunches bunches = new Bunches();
    final NanoPacer nanoPacer = new NanoPacer();
    final NanoPacer.LatestOutput nanoLatest = new NanoPacer.LatestOutput();
    final PyroWaveDisplayClock pyroWaveDisplayClock = new PyroWaveDisplayClock();
    Display streamDisplay;
    final Display outputDisplay;
    // The HDR of the mode the stream runs in, where the screen still has to switch to it; null asks the screen.
    private final int[] modeHdrTypes;
    final boolean outputVsyncAvailable;
    final DecoderPerformanceHints.SubmitWork submitWork = new DecoderPerformanceHints.SubmitWork();
    ByteBuffer directInput;

    final MediaCodecVulkanHelper vulkanHelper = new MediaCodecVulkanHelper(this);
    final MediaCodecTelemetry telemetry = new MediaCodecTelemetry(this);
    final MediaCodecCodecSelector codecSelector = new MediaCodecCodecSelector(this);
    final MediaCodecReconfigure reconfigure = new MediaCodecReconfigure(this);
    final MediaCodecSession session = new MediaCodecSession(this);
    final MediaCodecRecovery recovery = new MediaCodecRecovery(this);
    final MediaCodecVsyncPacer vsyncPacer = new MediaCodecVsyncPacer(this);
    final MediaCodecFramePresenter framePresenter = new MediaCodecFramePresenter(this);
    final MediaCodecDecodeLoop decodeLoop = new MediaCodecDecodeLoop(this);
    final MediaCodecAsyncMode asyncMode = new MediaCodecAsyncMode(this);

    final Runnable updateLatencyStats = new Runnable() {
        @Override public void run() { telemetry.runLatencyTick(this); }
    };
    final DisplayManager.DisplayListener displayListener = vsyncPacer.createDisplayListener();
    final CodecRecoverySteps.Codec recoveryCodec = recovery.createRecoveryCodec();
    final ScheduledRelease scheduledRelease = new ScheduledRelease(presentScheduler, inFlight, vsyncPacer.createReleasePort());
    final MediaCodecColorLut colorLut = new MediaCodecColorLut(this);
    final StreamMagnifier magnifier = new StreamMagnifier(this);

    public MediaCodecDecoderRenderer(Activity activity, PreferenceConfiguration prefs,
                                     CrashListener crashListener, int consecutiveCrashCount,
                                     boolean meteredData, boolean requestedHdr,
                                     String glRenderer, PerfOverlayListener perfListener) {
        this(activity, prefs, crashListener, consecutiveCrashCount, meteredData, requestedHdr,
                glRenderer, perfListener, activity.getWindowManager().getDefaultDisplay());
    }

    public MediaCodecDecoderRenderer(Activity activity, PreferenceConfiguration prefs,
                                     CrashListener crashListener, int consecutiveCrashCount,
                                     boolean meteredData, boolean requestedHdr,
                                     String glRenderer, PerfOverlayListener perfListener, Display outputDisplay) {
        this(activity, prefs, crashListener, consecutiveCrashCount, meteredData, requestedHdr,
                glRenderer, perfListener, outputDisplay, null);
    }

    public MediaCodecDecoderRenderer(Activity activity, PreferenceConfiguration prefs,
                                     CrashListener crashListener, int consecutiveCrashCount,
                                     boolean meteredData, boolean requestedHdr,
                                     String glRenderer, PerfOverlayListener perfListener, Display outputDisplay,
                                     int[] modeHdrTypes) {
        this.outputDisplay = outputDisplay;
        this.modeHdrTypes = modeHdrTypes;
        this.outputVsyncAvailable = outputDisplay.getDisplayId() == Display.DEFAULT_DISPLAY;
        telemetry.recording = new LatencyRecording(activity);
        this.frameLatencyStats = new FrameLatencyStats(prefs.vrr);
        this.frameLatencyStats.setCompositorWatch(this.compositorWatch);
        codecSelector.init(activity, prefs, crashListener, consecutiveCrashCount, requestedHdr,
                glRenderer, perfListener, outputDisplay);
    }

    /** The kinds of HDR the screen shows in the stream's mode. */
    int[] displayHdrTypes() {
        return modeHdrTypes != null ? modeHdrTypes : HdrPolicy.displayHdrTypes(outputDisplay);
    }

    public interface StreamSizeListener {
        void onStreamSizeChanged(int width, int height);
        default void onDecodedSize(int decodedWidth, int decodedHeight, int shownWidth, int shownHeight) {}
    }

    /** A size whose pictures are really on the screen, told on the codec's callback thread. */
    public interface ShownFrameListener {
        void onFrameShown(int width, int height);
    }

    public interface PackedFailureListener {
        void onPackedFailure(String reason);
    }

    interface SizeCheck {
        boolean takes(int width, int height);
    }

    enum HdrChange { NONE, PARAMETERS, RESTART }

    static final class HungKeys {
        final List<String> keys;
        final boolean earlierStream;

        HungKeys(List<String> keys, boolean earlierStream) {
            this.keys = keys;
            this.earlierStream = earlierStream;
        }

        /** Whether Android's own low-latency flag went with them; a decoder that lost only its vendor keys keeps it. */
        boolean withAndroidFlag() { return keys.contains(VendorKeyHangs.ANDROID_FLAG); }
        /** What the log calls them. */
        String kind() { return kind(keys); }
        static String kind(List<String> keys) {
            return keys.contains(VendorKeyHangs.ANDROID_FLAG) ? "low-latency keys" : "vendor low-latency keys";
        }
    }

    public String getVulkanFailure() { return vulkanHelper.getVulkanFailure(); }
    public String getDecoderFailure() { return decoderFailure; }
    public boolean decoderFailedWithVulkan() { return telemetry.decoderFailedWithVulkan; }
    private void failDecoder(String reason, Exception cause) { telemetry.failDecoder(reason, cause); }
    @Override public void onHostTiming(HostTimingReport report) { telemetry.onHostTiming(report); }
    public static String formatLatencyOverlay(Context context, double[][] summary) { return formatLatencyOverlay(context, summary, -1); }
    public static String formatLatencyOverlay(Context context, double[][] summary, float decodeAverageMs) { return formatLatencyOverlay(context, summary, decodeAverageMs, false); }
    static String formatLatencyOverlay(Context context, double[][] summary, float decodeAverageMs, boolean pyroWave) { return MediaCodecTelemetry.formatLatencyOverlay(context, summary, decodeAverageMs, pyroWave); }
    public boolean hasReceivedVideo() { return lastVideoFrameTimeMs != 0; }

    /** Call before reading the video surface itself; false when it doesn't hold the picture
     * ({@link VulkanRendererBridge}, {@link PyroWaveDecoderRenderer#pictureInWindow()}). */
    public boolean pictureInSurface() {
        VulkanRendererBridge vulkan = vulkanRenderer;
        return vulkan != null ? vulkan.pictureInWindow() : pyroWaveRenderer.pictureInWindow();
    }

    /**
     * Whether a picture of this stream was given to the screen, not only received. Asked once a refresh until it is so.
     */
    public boolean hasShownVideo() {
        if (pictureShown || !hasReceivedVideo()) return pictureShown;
        VulkanRendererBridge vulkan = vulkanRenderer;
        if (vulkan != null) {
            // Only the statistics read this count otherwise, once a second: they get these pictures from us.
            int presented = vulkan.takePresentedFrames();
            pendingRenderedFrames.addAndGet(presented);
            if (presented > 0) pictureShown = true;
        } else if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) {
            if (pyroWaveRenderer.hasShownPicture()) pictureShown = true;
        }
        return pictureShown;
    }

    public boolean hasRecentVideoFrames(long nowMs) { return lastVideoFrameTimeMs != 0 && nowMs - lastVideoFrameTimeMs < 2000; }
    /** The last stats window's frame loss as measured, however few frames it had. */
    public float getMeasuredFrameLossPercent() { return telemetry.networkFrameLossPercent; }
    /** The frame loss to judge, -1 while too few frames came ({@link LossWindow}). */
    public float getNetworkFrameLossPercent() { return telemetry.judgedFrameLossPercent; }
    /** As above, with the records PyroWave lost within its frames. */
    public float getPyroWaveLossPercent() { return telemetry.judgedPyroWaveLossPercent; }
    public float getPyroWaveQueueDelayMs() { return telemetry.getPyroWaveQueueDelayMs(); }
    public float getDecodeTimeMs() { return telemetry.getDecodeTimeMs(); }
    /** How the stream does, as the overlay's dot shows it; judged each second, overlay on or off. */
    public PerformanceOverlay.Health health() { return telemetry.health; }
    public com.limelight.utils.StreamHealth.Sample healthSample(long nowMs, int fps, float jitterMs) { return telemetry.healthSample(nowMs, fps, jitterMs); }
    public void skipHealthSample() { telemetry.skipHealthSample(); }
    /** How late the latest frame of the last sample came, in milliseconds. */
    public long worstLateMs() { return lateFrames.worstMs(); }
    public LatencyProbe getLatencyProbe() { return frameLatencyStats.latencyProbe; }
    public boolean restingForHeat() { return telemetry.powerMonitor != null && telemetry.powerMonitor.resting(); }
    public int getThermalLevel() { return thermalLevel; }
    /** True once after heat began to slow this device down. */
    public boolean takeHeatNotice() { return telemetry.powerMonitor != null && telemetry.powerMonitor.takeHeatNotice(); }
    public void setHeatEffects(boolean holdsBitrate, boolean easesLoad) { heatHoldsBitrate = holdsBitrate; heatEasesLoad = easesLoad; }
    public void onOutputDisplayChanged(Display display) {
        updateWarpDisplay(display);
        GlesUpscaler current = upscaler;
        if (current != null && current.drawsPqWarp() && display != null &&
                !HdrPolicy.hasHdr10(HdrPolicy.displayHdrTypes(display))) {
            upscalingPolicy.fail(UpscalingPolicy.Reason.HDR);
        }
        colorLut.onOutputDisplayChanged(display);
    }

    private void updateWarpDisplay(Display display) {
        if (!prefs.frameWarp || !MoonBridge.isFrameWarpStream()) return;
        Display.Mode mode = display != null && display.isValid() ? display.getMode() : null;
        NightjarJni.frameWarpDisplay(mode == null ? 0f : mode.getRefreshRate(),
                mode == null ? -1 : display.getRotation());
    }
    public StreamMagnifier getMagnifier() { return magnifier; }
    public boolean canToggleColorLut() { return colorLut.canToggleInStream(); }
    public boolean isColorLutSessionEnabled() { return colorLut.isSessionEnabled(); }
    public boolean toggleColorLutSession() { return colorLut.toggleSessionEnabled(); }
    public void setStreamBitrateKbps(int kbps) { streamBitrateKbps = kbps; }
    private void noteVideoReceiveBuffer(long info) { telemetry.noteVideoReceiveBuffer(info); }
    private String thermalStats() { return telemetry.thermalStats(); }
    static int thermalState(int level, boolean holdsBitrate, boolean easesLoad) { return MediaCodecTelemetry.thermalState(level, holdsBitrate, easesLoad); }
    public float getQueueDelayMs() { return telemetry.getQueueDelayMs(); }
    static String formatPyroWaveStats(float recordLoss, float queueMs, int gpuUs) { return MediaCodecTelemetry.formatPyroWaveStats(recordLoss, queueMs, gpuUs); }
    static long recordFrameGap(VideoStats window, int gap, long newDecoderDrops) { return MediaCodecTelemetry.recordFrameGap(window, gap, newDecoderDrops); }
    static void recordHostProcessing(VideoStats window, char frameHostProcessingLatency) { MediaCodecTelemetry.recordHostProcessing(window, frameHostProcessingLatency); }
    public int getAverageEndToEndLatency() { return frameLatencyStats.getAverageEndToEndLatency(); }
    public int getAverageDecoderLatency() { return telemetry.getAverageDecoderLatency(); }

    MediaCodecInfo decoderFor(int format) { return codecSelector.decoderFor(format); }
    public void setStreamSizeListener(StreamSizeListener listener) { reconfigure.streamSizeListener = listener; }
    public void setPackedFailureListener(PackedFailureListener listener) { reconfigure.packedFailureListener = listener; }
    /**
     * From now on tells {@code listener} each size once the first frame of it was shown, starting with
     * the one shown now; null stops. Silent where the codec does not draw to the screen itself.
     */
    public void watchShownFrames(ShownFrameListener listener) { reconfigure.watchShownFrames(listener); }
    public int[] getStreamSize() { return reconfigure.getStreamSize(); }
    public int[] getReconfigureLimits() { return reconfigure.getReconfigureLimits(); }
    public boolean hasEnded() { return reconfigure.hasEnded(); }
    public boolean canRotateInPlace(int width, int height) { return reconfigure.canRotateInPlace(width, height); }
    public boolean reconfigureLimitsPending() { return reconfigure.reconfigureLimitsPending(); }
    public boolean runUnlessRebuilding(Runnable action) { return reconfigure.runUnlessRebuilding(action); }
    void startRebuild() { reconfigure.startRebuild(); }
    boolean endRebuild() { return reconfigure.endRebuild(); }
    public void setReconfigureLimitsListener(Runnable listener) { reconfigure.setReconfigureLimitsListener(listener); }
    void notifyReconfigureLimits() { reconfigure.notifyReconfigureLimits(); }
    private void publishReconfigureLimits() { reconfigure.publishReconfigureLimits(); }

    public void setCoveringSize(int[] covering) {
        if (covering != null && !MediaCodecHelper.debugSwitch(COVERING_SWITCH, false)) {
            covering = null;
        }
        coveringSize = covering;
        coveringRefused = false;
    }

    static int[] upFrontMax(int width, int height, int[] covering, MediaCodecInfo.VideoCapabilities caps, boolean h264) { return MediaCodecReconfigure.upFrontMax(width, height, covering, caps, h264); }
    static int[] upFrontMax(int width, int height, int[] covering, int widthAlignment, int heightAlignment, SizeCheck decoder, boolean h264) { return MediaCodecReconfigure.upFrontMax(width, height, covering, widthAlignment, heightAlignment, decoder, h264); }
    public boolean prepareForReconfigure(int width, int height) { return reconfigure.prepareForReconfigure(width, height); }
    public void cancelReconfigure() { reconfigure.cancelReconfigure(); }
    private boolean applyStreamChanges() { return reconfigure.applyStreamChanges(); }
    public void setFrameRate(int fps) { setStreamFrameRateMilliHz(fps * 1000); }
    @Override public void setStreamFrameRateMilliHz(int fpsMilliHz) {
        int previous = streamFrameRateMilliHz;
        reconfigure.setStreamFrameRateMilliHz(fpsMilliHz);
        if (previous != streamFrameRateMilliHz) frameLatencyStats.resetDisplayedIntervals();
    }
    public void setDisplayedIntervalsEnabled(boolean enabled) { frameLatencyStats.setDisplayedIntervalsEnabled(enabled); }
    public int getStreamFrameRateMilliHz() { return streamFrameRateMilliHz; }
    public int getContentRateMilliHz() { return hostFrameClock.contentRateMilliHz(); }
    public float[] getFrameRates() { vulkanHelper.drainVulkanPresentReports(vulkanRenderer); return frameLatencyStats.getFrameRates(System.nanoTime()); }
    public com.limelight.nvstream.DecodeTiming takeDecodeTiming(int fps) { return frameLatencyStats.takeDecodeTiming(System.nanoTime(), fps); }
    public void resetDecodeTiming() { frameLatencyStats.resetDecodeTiming(); }
    public void resetCompositorWatchWindow() { compositorWatch.resetWindow(); }
    public int pollCompositorKeepaliveAction(boolean overlayVisible, boolean manualKeepaliveOn) {
        vulkanHelper.drainVulkanPresentReports(vulkanRenderer);
        return compositorWatch.poll(System.nanoTime(), overlayVisible, manualKeepaliveOn,
                vsyncPacer.streamExceedsDisplayRefresh() ? vsyncIntervalNs : 0);
    }
    public String takeCompositorWatchEvent() { return compositorWatch.takeEvent(); }
    public boolean isCompositorKeepaliveLockedOn() { return compositorWatch.isLockedOn(); }
    public boolean isCallbackRecoveryLocked() { return compositorWatch.isCallbackRecoveryLocked(); }
    /** Concise actionable decoder/color/callback anomalies for Stream Doctor technical output, or empty. */
    public String diagnosticSummary() { return MediaCodecOverlayReport.diagnosticSummary(this); }
    /**
     * The diagnostics report's picture check, from what every stream keeps, overlay on or off; empty before a picture.
     * Sizes are width and height, 0 when unknown: {@code launched} is the stream's request, {@code asked} the last since.
     */
    public String pictureCheck(int[] launched, int[] asked, int[] drawn, float requestedFps, int sessionKbps, int encoderKbps) {
        if (!hasReceivedVideo()) return "";
        // The requester starts with the decoder's size, which is the coded one of a packed stream.
        int[] requested = packing != null || asked[0] <= 0 ? launched : asked;
        int[] received = reconfigure.receivedSize();
        int[] sizes = {requested[0], requested[1], received[0], received[1], drawn[0], drawn[1]};
        VideoStatsFps window = telemetry.overlayFps;
        float receivedFps = window != null && hasRecentVideoFrames(SystemClock.uptimeMillis()) ? window.receivedFps : -1;
        String check = NightjarPolicyJni.videoPictureCheck(videoFormat, packing != null,
                prefs.enableYuv444 && codecSelector.native444Picked, codecSelector.without444, sizes,
                requestedFps, receivedFps, sessionKbps, encoderKbps, telemetry.receivedVideoMbps);
        String decoder = activeDecoderName;
        // With the overlay on, its rows in the report name both.
        if (prefs.enablePerfOverlay || decoder == null || check.isEmpty()) return check;
        boolean fullColor = packing != null || (videoFormat & MoonBridge.VIDEO_FORMAT_MASK_YUV444) != 0;
        return check + "  Decoder: " + decoder + " · " + (fullColor ? "4:4:4" : "4:2:0") + '\n';
    }
    public void keepCompositorLayerFromStart() { compositorWatch.keepFromStart(); }
    public boolean startRememberedCompositorProbe() {
        return compositorWatch.startRememberedProbe(System.nanoTime());
    }

    public boolean rememberedCompositorProbeFailed() { return compositorWatch.rememberedProbeFailed(); }

    /**
     * The decoder's part of the output {@link com.limelight.TvCompositorHistory} remembers; null when frame callbacks
     * don't describe the screen, which they do only when the codec outputs straight to it. It names what decides how
     * the TV composes the picture: the decoder, whose buffers it takes, their bit depth, whether they carry full
     * color (4:4:4), and their size, which says whether they are scaled. The frame rate and the pacing only decide
     * when a picture is handed over, so they are left out: a TV that needed the layer at 60 fps starts with it at 90
     * too, also above the refresh rate it reports (nightjar#379). The other way round, a TV that needs it only at 90
     * also starts with it at 60. That lasts seven days at most, as a start with the layer never renews the record.
     */
    public String directCompositorTarget() {
        String decoder = activeDecoderName;
        if (decoder == null || !session.frameRenderedListenerSet || vulkanRenderer != null
                || upscaler != null || packing != null) return null;
        int bits = (videoFormat & MoonBridge.VIDEO_FORMAT_MASK_10BIT) != 0 ? 10 : 8;
        String chroma = (videoFormat & MoonBridge.VIDEO_FORMAT_MASK_YUV444) != 0 ? "444" : "420";
        return decoder + "|" + bits + "|" + chroma + "|" + initialWidth + "x" + initialHeight;
    }
    public void setRenderTarget(Surface renderTarget, int width, int height) {
        frameLatencyStats.resetDisplayedIntervals();
        this.renderTarget = renderTarget;
        renderWidth = width;
        renderHeight = height;
    }
    /** Marks this decoder as presenting onto an external OpenXR swapchain surface (never hand off to VulkanRendererBridge). */
    public void setExternalXrSurface(boolean externalXrSurface) { this.externalXrSurface = externalXrSurface; }
    /** The view behind the render target, null for a TextureView: the system tells it when a picture was written. */
    public void setVideoView(android.view.SurfaceView view) { writtenTimes.setView(view); }
    public void updateRenderSize(int width, int height) {
        if (width > 0 && height > 0 && (renderWidth != width || renderHeight != height)) {
            frameLatencyStats.resetDisplayedIntervals();
            renderWidth = width;
            renderHeight = height;
        }
    }
    void noteFrameRendered() {
        pendingRenderedFrames.incrementAndGet();
        if (!pictureShown) pictureShown = true;
    }
    private void setupUpscaling() {
        updateWarpDisplay(outputDisplay);
        vulkanHelper.setupUpscaling();
    }
    static String pyroWaveModeName(UpscalingPolicy.Mode mode, String bilinearName) { return MediaCodecVulkanHelper.pyroWaveModeName(mode, bilinearName); }

    public boolean isHevcSupported() { return hevcDecoder != null; }
    public boolean isAvcSupported() { return avcDecoder != null; }
    public boolean isHevcMain10Hdr10Supported() { return codecSelector.isHevcMain10Hdr10Supported(); }
    public boolean isHevcMain10Supported() { return codecSelector.isHevcMain10Supported(); }
    public boolean isAv1Supported() { return av1Decoder != null; }
    public boolean isAv1Main10SdrSupported() { return codecSelector.isAv1Main10SdrSupported(); }
    public boolean isAv1Main10Supported() { return codecSelector.isAv1Main10Supported(); }
    public boolean isPyroWaveSupported() { return codecSelector.isPyroWaveSupported(); }
    public int getPyroWaveDropReason() { return codecSelector.pyroWaveDropReason; }
    @Override public void setHostCodecModeSupport(int serverCodecModeSupport) { codecSelector.hostCodecModeSupport = serverCodecModeSupport; }
    static int yuv444FallbackMessage(int format, boolean sdr10) { return MediaCodecCodecSelector.yuv444FallbackMessage(format, sdr10); }
    static boolean pyroWaveFullChromaDrop(boolean packed444, boolean yuv444) { return MediaCodecCodecSelector.pyroWaveFullChromaDrop(packed444, yuv444); }
    static int pyroWaveDropReason(boolean chosen, boolean fullChroma, int deviceReason, int hostCodecs, int formats, int choice, int hdrFailure) { return MediaCodecCodecSelector.pyroWaveDropReason(chosen, fullChroma, deviceReason, hostCodecs, formats, choice, hdrFailure); }
    public int getSupportedVideoFormats(boolean hdr) { return getSupportedVideoFormats(hdr, false); }
    public int getSupportedVideoFormats(boolean hdr, boolean sdr10) { return codecSelector.getSupportedVideoFormats(hdr, sdr10); }
    public static int firstPyroWaveFormat(int formats, java.util.function.IntPredicate setup) { return MediaCodecCodecSelector.firstPyroWaveFormat(formats, setup); }
    @Override public int pyroWaveHdrFailureReason() { return codecSelector.pyroWaveHdrFailure; }

    @Override
    public int prepareVideoFormats(int formats, int width, int height, int fps) {
        int commonFormats = formats;
        codecSelector.pyroWaveDropReason = 0;
        formats = gatePackedHdr(formats, width, height, fps);
        float displayRefreshRate = outputDisplay.getRefreshRate();
        boolean adaptive;
        synchronized (vsyncMonitor) {
            adaptive = adaptiveInUse();
        }
        boolean unlocked = unlockedAboveRefresh(fps * 1000, width, height);
        pyroWaveOffRefresh = FramePacingPolicy.pacesOffReportedRefresh(prefs.framePacing, prefs.vrr, unlocked);
        int pyroWavePacing = FramePacingPolicy.pyroWaveMode(prefs.framePacing, prefs.vrr, prefs.vrr, adaptive, unlocked);
        // Above the reported rate frames may come as close as the stream's.
        float topRefreshRate = pyroWavePacing != FramePacingPolicy.PYROWAVE_HOST_TIMES ? 0 :
                pyroWaveOffRefresh ? Math.max(maxDisplayRefreshRate(), fps) : maxDisplayRefreshRate();
        codecSelector.pyroWaveHdrFailure = 0;
        int choice = firstPyroWaveFormat(formats, candidate -> {
            if (stopping) return false;
            boolean ready = pyroWaveRenderer.setup(renderTarget, candidate, width, height, fps, displayRefreshRate,
                    topRefreshRate, pyroWavePacing, prefs.fullRange, prefs.stretchVideo,
                    prefs.upscalingMode, prefs.upscalingSharpness, context, false, false,
                    MediaCodecVulkanHelper.pyroWaveScreen(prefs), prefs.ultraLowLatency,
                    vulkanHelper.frameGenApi(true)) && !stopping;
            if (ready) vulkanHelper.askFrameGeneration(true, pyroWaveRenderer::setFrameGenMethod);
            if (!ready) LimeLog.warning("PyroWave surface not created for format " + Integer.toHexString(candidate));
            return ready;
        });
        return codecSelector.finishPrepareVideoFormats(commonFormats, formats, choice);
    }

    private int gatePackedHdr(int formats, int width, int height, int fps) { return codecSelector.gatePackedHdr(formats, width, height, fps); }
    static String hostTenBitDrop(boolean tenBitOffered, String dropAtLaunch, int negotiatedFormat, int hostModes) { return NightjarPolicyJni.videoHostTenBitDrop(tenBitOffered, dropAtLaunch, negotiatedFormat, hostModes); }
    @Override public void setHostPacked444Modes(int modes) { codecSelector.hostPacked444Modes = modes; }
    @Override public void setPacked444(boolean packed) { prefs.packed444 = packed; }
    @Override public void setNative444(boolean native444) { codecSelector.native444Picked = native444; }
    @Override public void setWithout444(String why) { codecSelector.without444 = why; }
    @Override public String packedHdrDropReason() { return codecSelector.packedHdrDrop; }
    @Override public int preparePacked444Modes(int formats, int width, int height, int fps) { return codecSelector.preparePacked444Modes(formats, width, height, fps); }
    static String tenBitOutputIssue(boolean displayHdr10, boolean gpuTenBitOutput) { return NightjarPolicyJni.videoTenBitOutputIssue(displayHdr10, gpuTenBitOutput); }
    int probePacked444Modes(int formats, int width, int height, int fps) { return codecSelector.probePacked444Modes(formats, width, height, fps); }
    public void setSdr10Requested(boolean sdr10) { codecSelector.sdr10 = sdr10; }
    public static boolean vulkanPresents(PreferenceConfiguration prefs, boolean frameWarpListed) { return MediaCodecCodecSelector.vulkanPresents(prefs, frameWarpListed); }
    public static HdrFormatPolicy.DrawnSurface vulkanSurface(PreferenceConfiguration prefs, boolean frameWarpListed) { return MediaCodecCodecSelector.vulkanSurface(prefs, frameWarpListed); }
    @Override public int pickHdrFormat(int hostHdrFormats, int videoFormats, boolean packed444, boolean frameWarpListed) { return codecSelector.pickHdrFormat(hostHdrFormats, videoFormats, packed444, frameWarpListed); }
    @Override public int videoFormatsForHdrFormat(int hdrFormat, int videoFormats) { return codecSelector.videoFormatsForHdrFormat(hdrFormat, videoFormats); }
    // pickHdrFormat chose 8.1 with full range on only where the PC and the decoder take it.
    @Override public int hdrFormatRequest(int hdrFormat) {
        int packed = vulkanHelper.wantsPackedHdr10Plus() ? HdrFormatPolicy.PACKED_HDR10_PLUS : 0;
        return packed | (prefs.fullRange && hdrFormat == HdrFormatPolicy.DV_81 ?
                hdrFormat | HdrFormatPolicy.DV_81_FULL_RANGE : hdrFormat);
    }
    @Override public void setAnnouncedHdrFormat(int format) { codecSelector.setAnnouncedHdrFormat(format); }
    public int getAnnouncedHdrFormat() { return announcedHdrFormat; }
    public int getStreamTransfer() { return HdrFormatPolicy.transfer(announcedHdrFormat); }
    private MediaCodecInfo dolbyVisionDecoderForStream() { return codecSelector.dolbyVisionDecoderForStream(); }
    /** The decoder in use, or null before the first and with PyroWave. */
    public String getActiveDecoderName() { return activeDecoderName; }
    /** The codecs the PC announced for this stream (ServerCodecModeSupport). */
    public int getHostCodecModeSupport() { return codecSelector.hostCodecModeSupport; }
    public Boolean getHostHdrReport() { return currentHdrMode; }
    public HdrPolicy.Metadata getHdrMetadataState() { return HdrPolicy.metadata(currentHdrMetadata); }
    public HdrDisplayDiagnostics.StaticMetadataState getHdrStaticMetadataState() { return hdrStaticMetadataState.get(); }
    public void sampleHdrDisplay(Display display, android.view.Window window) { hdrDisplayDiagnostics.sample(display, window); }
    public boolean isVulkanHdrToneMapped() { return vulkanHelper.isVulkanHdrToneMapped(); }
    public boolean isVulkanHdrOutput() { return vulkanHelper.isVulkanHdrOutput(); }
    public boolean takeVulkanHdr10PlusRefused() { return vulkanHelper.takeVulkanHdr10PlusRefused(); }
    public boolean takeVulkanBehind() { return vulkanHelper.takeVulkanBehind(); }
    public HdrFormatPolicy.DrawnLimit takeVulkanHdrLimit() { return vulkanHelper.takeVulkanHdrLimit(); }
    /** The running stream goes over to {@code choice}, already in the preferences; false where that takes a new connection. */
    public boolean changeFrameGeneration(FrameGenerationChoice choice) { return vulkanHelper.changeFrameGeneration(choice); }
    /** Whether it takes one. */
    public boolean frameGenerationReconnects(FrameGenerationChoice choice) { return vulkanHelper.frameGenerationReconnects(choice); }
    public boolean vulkanForFrameWarp() { return vulkanHelper.vulkanForFrameWarp; }
    public HdrFormatPolicy.DrawnLimit takePyroWaveHdrLimit() { return codecSelector.takePyroWaveHdrLimit(); }
    public boolean isPyroWaveHlgNeedingHostUpdate() { return codecSelector.isPyroWaveHlgNeedingHostUpdate(); }
    public boolean isPyroWaveHlgRefusedByDisplay() { return codecSelector.isPyroWaveHlgRefusedByDisplay(); }
    public boolean isPyroWaveHlgLost() { return codecSelector.isPyroWaveHlgLost(); }
    public Integer getDecodedTransfer() { return codecSelector.getDecodedTransfer(); }
    @Override public int setChromaPacking(int version, int width, int height, int colorSpace, int colorRange) { return codecSelector.setChromaPacking(version, width, height, colorSpace, colorRange); }
    public int getPreferredColorSpace() { return codecSelector.getPreferredColorSpace(); }
    // A Dolby Vision ANNOUNCE asks for limited range (nightjar-core's sdp), its base layer included,
    // unless it asked for 8.1 full range.
    public int getPreferredColorRange() {
        return prefs.fullRange && (dolbyVisionFullRange || (announcedHdrFormat & HdrFormatPolicy.DOLBY_VISION) == 0) ?
                MoonBridge.COLOR_RANGE_FULL : MoonBridge.COLOR_RANGE_LIMITED;
    }
    public int getActiveVideoFormat() { return this.videoFormat; }

    static int maxInputSize(int bitrateKbps, int fps, int width, int height) { return NightjarPolicyJni.videoMaxInputSize(bitrateKbps, fps, width, height); }
    // The input buffer size to ask for when a frame of requiredBytes does not fit: twice the buffer,
    // or the frame if larger. 0 when growing cannot help: the frame fits, or the decoder already
    // ignored a request this large. From Moonlight V+ (qiin2333/moonlight-vplus, GPL-3.0).
    static int grownInputSize(long requiredBytes, int capacity, int previousRequest) { return NightjarPolicyJni.videoGrownInputSize(requiredBytes, capacity, previousRequest); }
    // Asks for a restart with a larger input buffer, the way Moonlight V+ does, instead of ending
    // the stream on the first frame that does not fit.
    boolean requestInputBufferGrowth(long requiredBytes, int capacity) { return session.requestInputBufferGrowth(requiredBytes, capacity); }
    static void applyRequiredInputSize(MediaFormat format, int requiredInputBufferSize) { MediaCodecSession.applyRequiredInputSize(format, requiredInputBufferSize); }
    private MediaFormat createBaseMediaFormat(String mimeType) { return session.createBaseMediaFormat(mimeType); }
    static void applyHdrStaticInfo(MediaFormat format, ByteBuffer hdrStaticInfo) { MediaCodecHdrControl.applyHdrStaticInfo(format, hdrStaticInfo); }
    static ByteBuffer createHdrStaticInfo(byte[] metadata) { return MediaCodecHdrControl.createHdrStaticInfo(metadata); }
    static void applyConfigureColor(MediaFormat format, boolean hdr, int colorSpace, byte[] hdrMetadata) { applyConfigureColor(format, hdr, colorSpace, hdrMetadata, MediaFormat.COLOR_TRANSFER_ST2084); }
    static void applyConfigureColor(MediaFormat format, boolean hdr, int colorSpace, byte[] hdrMetadata, int hdrTransfer) { MediaCodecHdrControl.applyConfigureColor(format, hdr, colorSpace, hdrMetadata, hdrTransfer); }
    private void configureAndStartDecoder(MediaFormat format) { session.configureAndStartDecoder(format); }
    private boolean tryConfigureDecoder(MediaCodecInfo selectedDecoderInfo, MediaFormat format, boolean throwOnCodecError) { return session.tryConfigureDecoder(selectedDecoderInfo, format, throwOnCodecError); }
    static boolean lowLatencyOptions(MediaFormat format, MediaCodecInfo decoder, int tryNumber, PreferenceConfiguration prefs, boolean vendorLowLatency) { return MediaCodecSession.lowLatencyOptions(format, decoder, tryNumber, prefs, vendorLowLatency); }
    public DecoderSetupFailure getSetupFailure() { return session.setupFailure; }

    public int initializeDecoder(boolean throwOnCodecError) {
        MediaCodecSession.CodecTarget target = session.resolveCodecTarget();
        if (target.error != 0) return target.error;
        String mimeType = target.mimeType;
        MediaCodecInfo selectedDecoderInfo = target.decoderInfo;
        boolean dolbyVision = HdrFormatPolicy.MIME_DOLBY_VISION.equals(mimeType);
        int[] streamMax = {maxDecodeWidth, maxDecodeHeight};
        boolean coveringApplied = false;
        if (adaptivePlayback && coveringSize != null && !coveringRefused && !wantVulkan && vulkanRenderer == null &&
                packing == null && (videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) == 0 &&
                Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            coveringApplied = session.applyCoveringMax(selectedDecoderInfo, mimeType, coveringSize);
        }
        hdr10PlusProfileRefused = false;
        boolean retryWithoutUpscaling = false;
        List<String> firstTryKeys = null;
        boolean vendorLowLatency = session.prepareVendorLowLatency(selectedDecoderInfo, mimeType);
        CustomDecoderFlags customFlags = session.prepareCustomDecoderFlags().forDecoder(
                selectedDecoderInfo.getName(), mimeType, refreshRate,
                vendorLowLatency && session.vendorLowLatencyOffReason == null);
        boolean customFlagsActive = customFlags.hasEntries();
        boolean customFlagsDropped = false;
        for (int tryNumber = 0;; tryNumber++) {
            LimeLog.info("Decoder configuration try: " + tryNumber);
            MediaFormat mediaFormat = createBaseMediaFormat(mimeType);
            boolean hdr10PlusProfileApplied = MediaCodecSession.isHdr10PlusProfile(mediaFormat);
            boolean newFormat = MediaCodecSession.lowLatencyOptions(mediaFormat, selectedDecoderInfo, tryNumber, prefs,
                    session.wantsAndroidLowLatency, vendorLowLatency);
            session.keepHdr10PlusData(mediaFormat, mimeType);
            boolean autoRate = MediaCodecReconfigure.streamRateIsOperatingRate(mediaFormat);
            CustomDecoderFlags.ApplyResult customResult = customFlagsActive ? customFlags.apply(mediaFormat) : null;
            boolean customRate = customResult != null && customResult.operatingRateApplied;
            session.recordCustomFlagsAttempt(customFlags, customResult, customFlagsDropped);
            firstTryKeys = session.recordTryKeys(mediaFormat, selectedDecoderInfo, mimeType, tryNumber, vendorLowLatency,
                    firstTryKeys, customFlagsActive ? customFlags : CustomDecoderFlags.empty());
            if (tryConfigureDecoder(selectedDecoderInfo, mediaFormat,
                    !newFormat && !customFlagsActive && upscaler == null && throwOnCodecError && !dolbyVision && !coveringApplied &&
                            !(hdr10PlusProfileApplied && !hdr10PlusProfileRefused))) {
                operatingRateFollowsStream = autoRate && !customRate;
                customFrameRate = customResult != null && customResult.frameRateApplied;
                session.onConfigureTrySucceeded(selectedDecoderInfo, mimeType, mediaFormat, tryNumber, retryWithoutUpscaling, dolbyVision);
                break;
            }
            if (customFlags.xringFallback != null) {
                LimeLog.warning("XRing HEVC tuning rejected, retrying with fewer flags");
                customFlags = customFlags.xringFallback;
                customFlagsActive = customFlags.hasEntries();
                tryNumber = -1;
                continue;
            }
            if (!newFormat && customFlagsActive) {
                LimeLog.warning("Decoder " + selectedDecoderInfo.getName() +
                        " rejected every try with custom decoder flags (" + customFlags.describeEntries() +
                        "); retrying without custom decoder flags");
                customFlagsActive = false;
                customFlagsDropped = true;
                firstTryKeys = null;
                tryNumber = -1;
                continue;
            }
            if (!newFormat) {
                if (coveringApplied) {
                    LimeLog.warning("Decoder " + selectedDecoderInfo.getName() + " refused every try with the " +
                            maxDecodeWidth + "x" + maxDecodeHeight + " covering maximum; retrying at " +
                            streamMax[0] + "x" + streamMax[1]);
                    maxDecodeWidth = streamMax[0];
                    maxDecodeHeight = streamMax[1];
                    coveringApplied = false;
                    coveringRefused = true;
                    tryNumber = -1;
                    continue;
                }
                if (hdr10PlusProfileApplied && !hdr10PlusProfileRefused) {
                    LimeLog.warning("Decoder " + selectedDecoderInfo.getName() +
                            " refused HDR10+ profile; retrying without KEY_PROFILE");
                    hdr10PlusProfileRefused = true;
                    tryNumber = -1;
                    continue;
                }
                if (dolbyVision) {
                    dolbyVisionFailed = true;
                    LimeLog.warning("Dolby Vision decoder " + selectedDecoderInfo.getName() +
                            " refused the stream; decoding it as " + codecSelector.dolbyVisionBaseCodec() + " with its " +
                            HdrFormatPolicy.baseLayerName(announcedHdrFormat) + " base layer");
                    if (!stopping) {
                        MoonBridge.bridgeClDisplayMessage("Dolby Vision is unavailable on this device; " +
                                "showing the base layer picture instead.");
                    }
                    return initializeDecoder(throwOnCodecError);
                }
                if (upscaler != null && packing == null) {
                    LimeLog.warning("Retrying decoder formats without the upscaling surface");
                    vulkanHelper.closeUpscaler();
                    retryWithoutUpscaling = true;
                    tryNumber = -1;
                    continue;
                }
                return session.recordSetupRejection(selectedDecoderInfo, mimeType);
            }
        }
        return 0;
    }

    private void setFrameRenderedListener() { session.setFrameRenderedListener(); }

    @Override
    public int setup(int format, int width, int height, int redrawRate) {
        int result;
        synchronized (codecRecoveryMonitor) {
            if (stopping) return -1;
            session.beforeSetupLocked(format, width, height, redrawRate);
            this.submitHints = prefs.phonePerformanceHints && (format & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) == 0 &&
                    MediaCodecHelper.debugSwitch(DecoderPerformanceHints.SUBMIT_SWITCH, true);
            LimeLog.info("Speed up frame hand-off: " + (submitHints ? "on" : "off"));
        }
        // GL upscaler creation (EGL init, bounded in GlesUpscaler) runs outside the monitor so
        // recovery and stop are not held behind a slow or hung driver. The state it reads was
        // published under the monitor above; configure below re-checks stopping under it.
        setupUpscaling();
        synchronized (codecRecoveryMonitor) {
            if (stopping) {
                // setupUpscaling may have published just before the stop landed (and before
                // prepareForStop's read): close it here rather than strand its GL thread.
                vulkanHelper.closeUpscaler();
                return -1;
            }
            if ((format & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) {
                result = pyroWaveRenderer.getFormat() == format ? 0 : -1;
                if (result == 0 && MediaCodecVulkanHelper.wantsFrontBuffer(prefs, true) &&
                        !pyroWaveRenderer.isFrontBufferActive()) {
                    vulkanHelper.notifyFrontBufferUnavailable();
                }
                if (result == 0 && vulkanHelper.frameWarp && !pyroWaveRenderer.setFrameWarp(MoonBridge.frameWarpApi())) {
                    vulkanHelper.declineFrameWarp(R.string.frame_warp_reason_renderer);
                }
                if (result == 0) pyroWaveRenderer.setTransfer(getStreamTransfer() == MediaFormat.COLOR_TRANSFER_HLG);
                if (result == 0 && currentHdrMode != null) pyroWaveRenderer.setHdrMode(currentHdrMode, currentHdrMetadata);
                if (result == 0) colorLut.applyToActivePresenter();
                if (result == 0) magnifier.onPresenterReady();
                if (result == 0) telemetry.updateDecoderDiagnostics();
            } else {
                pyroWaveRenderer.cleanup();
                result = initializeDecoder(false);
            }
        }
        session.finishSetup(format, width, height, result);
        return result;
    }

    private boolean doCodecRecoveryIfRequired(int quiescenceFlag) { return recovery.doCodecRecoveryIfRequired(quiescenceFlag); }
    private boolean handleDecoderException(IllegalStateException e) { return recovery.handleDecoderException(e); }
    private void recordVendorKeyHang() { recovery.recordVendorKeyHang(); }

    static long nextVsyncTimeNs(long nowNs, long vsyncNs, long intervalNs, long presentationDeadlineNs) { return MediaCodecVsyncPacer.nextVsyncTimeNs(nowNs, vsyncNs, intervalNs, presentationDeadlineNs); }
    static long latchSlackNs(long readyNs, long vsyncNs, long intervalNs, long presentationDeadlineNs) { return MediaCodecVsyncPacer.latchSlackNs(readyNs, vsyncNs, intervalNs, presentationDeadlineNs); }
    public boolean applyOutputPacingFallback() { return vsyncPacer.applyOutputPacingFallback(); }
    public boolean leavesSlowerGamesToPc() { return vsyncPacer.leavesSlowerGamesToPc(); }
    public boolean willHoldForExternalDisplay(int fps, float displayHz) {
        return vsyncPacer.willHoldForExternalDisplay(fps, displayHz);
    }
    private void reportPhaseSlack(long readyNs) { vsyncPacer.reportPhaseSlack(readyNs, 0); }
    private void updateDisplayTiming() { vsyncPacer.updateDisplayTiming(); }
    @Override public void doFrame(long frameTimeNanos) { vsyncPacer.doFrame(frameTimeNanos); }
    void onFrameTimeline(long frameTimeNanos, long expectedPresentNs, long deadlineNs) { vsyncPacer.onFrameTimeline(frameTimeNanos, expectedPresentNs, deadlineNs); }
    private boolean adaptiveInUse() { return vsyncPacer.adaptiveInUse(); }
    private int heldRefreshes() { return vsyncPacer.heldRefreshes(); }
    private long heldDisplayNs(long releaseNs) { return vsyncPacer.heldDisplayNs(releaseNs); }
    private long smoothDisplayNs(long releaseNs) { return vsyncPacer.smoothDisplayNs(releaseNs); }
    private long planRefreshSlot(long releaseNs) { return vsyncPacer.planRefreshSlot(releaseNs); }

    private void onOutputFormatChanged() { framePresenter.onOutputFormatChanged(); }
    private void noteDecoderOutput(int index, long ptsUs, long outputNs) { framePresenter.noteDecoderOutput(index, ptsUs, outputNs); }
    private int releaseNewestOutput(int outIndex, long ptsUs, BufferInfo info, long outputDrainStartNs) { return framePresenter.releaseNewestOutput(outIndex, ptsUs, info, outputDrainStartNs); }
    private boolean fetchNextInputBuffer() { return decodeLoop.fetchNextInputBuffer(); }
    private void holdForInputSpacing() { decodeLoop.holdForInputSpacing(); }
    private void noteVulkanHdr10Plus(VulkanRendererBridge vulkan, long timestampUs, ByteBuffer direct, byte[] data, int length) { vulkanHelper.noteVulkanHdr10Plus(vulkan, timestampUs, direct, data, length); }

    private void startRendererThread() {
        rendererThread = new Thread() {
            @Override
            public void run() {
                Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_DISPLAY);
                try (DecoderPerformanceHints performanceHints =
                             new DecoderPerformanceHints(context, prefs.phonePerformanceHints, refreshRate)) {
                    boolean cpuTime = prefs.phonePerformanceHints &&
                            MediaCodecHelper.debugSwitch(DecoderPerformanceHints.CPU_TIME_SWITCH, true);
                    BufferInfo info = new BufferInfo();
                    int idlePolls = 0;
                    while (!stopping) {
                        long workStartNs = 0, workCpuStartNs = 0;
                        boolean hintsActive = false;
                        try {
                            // Idle streams poll slower than busy ones; stopping still lands
                            // within one poll, and recovery checks run in the finally below.
                            int pollUs = idlePolls > 20 ? 250000 : 50000;
                            int outIndex = videoDecoder.dequeueOutputBuffer(info, pollUs);
                            if (outIndex == MediaCodec.INFO_TRY_AGAIN_LATER) {
                                if (idlePolls++ == 0) recovery.onOutputPollTimeout();
                            } else {
                                idlePolls = 0;
                            }
                            if (outIndex >= 0) {
                                hintsActive = performanceHints.isActive();
                                workStartNs = nowNs();
                                if (hintsActive && cpuTime) workCpuStartNs = Debug.threadCpuTimeNanos();
                                long outputDrainStartNs = elapsedNs();
                                outIndex = framePresenter.handleDecodedOutput(outIndex, workStartNs, info, outputDrainStartNs);
                            }
                            if (outIndex == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) onOutputFormatChanged();
                        } catch (IllegalStateException e) {
                            handleDecoderException(e);
                        } finally {
                            if (workStartNs != 0 && hintsActive) {
                                long workNs = cpuTime ? Debug.threadCpuTimeNanos() - workCpuStartNs :
                                        System.nanoTime() - workStartNs;
                                if (submitHints) {
                                    performanceHints.setSubmitThreads(submitWork.threadId(), submitWork.secondThreadId());
                                    workNs += submitWork.take();
                                }
                                performanceHints.reportWorkDuration(workNs, refreshRate);
                            }
                            vulkanHelper.checkUpscaling();
                            doCodecRecoveryIfRequired(CR_FLAG_RENDER_THREAD);
                        }
                    }
                }
            }
        };
        rendererThread.setName("Video - Renderer (MediaCodec)");
        rendererThread.start();
    }

    @Override
    public void start() {
        if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) {
            session.startPyroWave();
            return;
        }
        session.prepareMediaCodecStart();
        boolean clockSync = hostAnnouncesClockSync();
        boolean trackContentRate = prefs.contentRateFrameRate && clockSync;
        hostPhaseLock = prefs.phaseLock
                && MoonBridge.hostSupportsControlMessage(MoonBridge.CONTROL_MESSAGE_PHASE_LOCK);
        refreshSlotsEnabled = MediaCodecHelper.debugSwitch("refresh_slots", true);
        sourceBeatEnabled = MediaCodecHelper.debugSwitch("source_beat", true);
        bunchesEnabled = MediaCodecHelper.debugSwitch("balanced_bunches", true);
        startHostFrameClock(trackContentRate, clockSync);
        boolean measureWrites = measuresWrites();
        writtenTimes.start(measureWrites ? benchmarkedLagNs() : 0, vsyncPacer, measureWrites);
        if (asyncMode.isActive()) {
            asyncMode.commitMode();
            asyncMode.startPerformanceHints();
        } else {
            startRendererThread();
        }
        if (vulkanRenderer == null) vsyncPacer.startChoreographerThread();
    }

    /**
     * Off for every decoder that was not asked for the Qualcomm output fence: it gives out what it has written, and the
     * questions are transactions on the video's surface, which not every TV takes well (nightjar#379).
     */
    boolean measuresWrites() {
        return configuredFormat != null && VendorLowLatencyKeys.asksForOutputFence(configuredFormat)
                && vulkanRenderer == null && upscaler == null && outputVsyncAvailable && !prefs.ultraLowLatency;
    }

    /**
     * What the decoder test found for this stream's decoder at 1080p. A smaller picture is written sooner; for a larger
     * one it is the least it takes. Without its output fence a decoder gives out what it has written, and the test's
     * figure is only the way to its reader.
     */
    private long benchmarkedLagNs() {
        MediaCodec decoder = videoDecoder;
        MediaFormat format = configuredFormat;
        if (decoder == null || format == null || vulkanRenderer != null || upscaler != null) return 0;
        if (!VendorLowLatencyKeys.asksForOutputFence(format)) return 0;
        long lagNs = DecoderBenchmark.writtenLagUs(context, decoder.getName(), format.getString(MediaFormat.KEY_MIME)) * 1000;
        long pixels = (long) initialWidth * initialHeight;
        return Math.min(lagNs, lagNs * pixels / (DecoderBenchmark.CLIP_WIDTH * DecoderBenchmark.CLIP_HEIGHT));
    }

    void startHostFrameClock(boolean trackContentRate, boolean clockSync) {
        synchronized (reconfigure.vulkanRateLock) {
            if (stopping) return;
            session.trackContentRate = trackContentRate;
            mediaClockSync = clockSync;
            configureHostFrameClockLocked(trackContentRate, clockSync);
            mediaClockConfigured = true;
        }
    }

    void refreshHostFrameClockLocked() {
        if (mediaClockConfigured && !stopping) {
            configureHostFrameClockLocked(session.trackContentRate, mediaClockSync);
        }
    }

    /**
     * Re-evaluates HostFrameClock only when Follow PC frame timing is selected, so Standard mode
     * (including VRR or unlocked FPS above refresh) never restarts an existing clock during
     * mid-stream Vulkan or upscaler handovers.
     */
    void refreshHostFrameClockForRendererChangeLocked() {
        if (prefs == null || prefs.releaseMode() != PreferenceConfiguration.LOW_LATENCY_RELEASE_HOST_TIMING) {
            return;
        }
        refreshHostFrameClockLocked();
    }

    private void configureHostFrameClockLocked(boolean trackContentRate, boolean clockSync) {
        float reportedDisplayMaxHz = reportedDisplayMaxRefreshRate();
        int targetFpsMilliHz = streamFrameRateMilliHz > 0
                ? streamFrameRateMilliHz
                : (refreshRate > 0 ? refreshRate : prefs.fps) * 1000;
        boolean unlockFps = prefs.unlockOnPcTimes();
        boolean unlockedAboveRefresh = DisplayFrameRatePolicy.unlockedExceedsDisplayRefresh(
                unlockFps, targetFpsMilliHz, reportedDisplayMaxHz);
        boolean followPcFrameTiming = prefs.releaseMode() == PreferenceConfiguration.LOW_LATENCY_RELEASE_HOST_TIMING
                && prefs.framePacing == PreferenceConfiguration.FRAME_PACING_MIN_LATENCY
                && !prefs.vrr && upscaler == null && vulkanRenderer == null;
        boolean hostFrameTimes = DisplayFrameRatePolicy.usesHostFrameTimes(
                prefs.vrr, unlockFps, targetFpsMilliHz, reportedDisplayMaxHz, followPcFrameTiming);
        // Preserve the probe and content-rate history across ordinary fixed-refresh changes.
        if (mediaClockConfigured && !this.hostFrameTimes && !hostFrameTimes) return;
        boolean adaptive;
        synchronized (vsyncMonitor) {
            adaptive = adaptiveInUse();
        }
        boolean hostClockAdaptive = DisplayFrameRatePolicy.hostClockAdaptive(
                adaptive, unlockFps, targetFpsMilliHz, reportedDisplayMaxHz);
        float clockMaxHz = hostFrameTimes ? Math.max(maxDisplayRefreshRate(), targetFpsMilliHz / 1000f) : 0;
        boolean wantTrack = trackContentRate || hostFrameTimes;
        boolean wantAdaptive = hostFrameTimes && hostClockAdaptive;
        if (mediaClockConfigured
                && this.hostFrameTimes == hostFrameTimes
                && Float.compare(lastHostClockMaxHz, clockMaxHz) == 0
                && lastHostClockAdaptive == wantAdaptive
                && lastHostClockSync == clockSync
                && lastHostClockTrackContentRate == wantTrack) {
            return;
        }
        if (unlockedAboveRefresh && !prefs.vrr) {
            LimeLog.info(String.format(java.util.Locale.US,
                    "Unlock FPS (%.2f fps) exceeds reported display refresh (%.2f Hz); using PC frame times (adaptive jitter)",
                    targetFpsMilliHz / 1000.0, reportedDisplayMaxHz));
        } else if (followPcFrameTiming) {
            LimeLog.info("Low latency release method: following PC frame timing");
        }
        // Stop owns and joins the old probe. Never wait for it under the vsync monitor.
        this.hostFrameTimes = false;
        if (mediaClockConfigured) hostFrameClock.stop();
        hostFrameClock.start(clockMaxHz, hostFrameTimes,
                clockSync, trackContentRate || hostFrameTimes, hostFrameTimes && hostClockAdaptive);
        lastHostClockMaxHz = clockMaxHz;
        lastHostClockAdaptive = wantAdaptive;
        lastHostClockSync = clockSync;
        lastHostClockTrackContentRate = wantTrack;
        this.hostFrameTimes = hostFrameTimes;
    }

    private float reportedDisplayMaxRefreshRate() { return reportedDisplayMaxRefreshRate(initialWidth, initialHeight); }

    private float reportedDisplayMaxRefreshRate(int width, int height) {
        Display display = outputDisplay;
        if (display == null) return 0f;
        float maxHz = DisplayFrameRatePolicy.maxRefreshRate(display, width, height);
        return Math.max(maxHz, display.getRefreshRate());
    }

    /** Whether the player unlocked a frame rate above any this screen reports for the size (nightjar#231). */
    boolean unlockedAboveRefresh(int fpsMilliHz, int width, int height) {
        return DisplayFrameRatePolicy.unlockedExceedsDisplayRefresh(
                prefs.unlockFps, fpsMilliHz, reportedDisplayMaxRefreshRate(width, height));
    }

    /** Whether PyroWave paces on this screen's vsync callbacks. */
    boolean usesPyroWaveDisplayClock() {
        return FramePacingPolicy.usesPyroWaveDisplayClock(
                prefs.framePacing, prefs.vrr || pyroWaveOffRefresh, outputVsyncAvailable);
    }

    private static boolean hostAnnouncesClockSync() { return MediaCodecSession.hostAnnouncesClockSync(); }
    private float maxDisplayRefreshRate() { return session.maxDisplayRefreshRate(); }
    // When the picture last came into view, in uptime milliseconds; Long.MAX_VALUE while it is hidden.
    private volatile long inViewSinceMs;
    // The same on System.nanoTime, for the GPU's work.
    volatile long inViewSinceNs = Long.MIN_VALUE;

    /**
     * Whether the stream's picture can be seen. Hidden, Android may give no buffer back, and everything before the
     * screen waits: that is no hang of the decoder, the GPU or the layer, and none of them may lose anything for it.
     */
    public void setInView(boolean inView) {
        inViewSinceMs = inView ? SystemClock.uptimeMillis() : Long.MAX_VALUE;
        inViewSinceNs = inView ? System.nanoTime() : Long.MAX_VALUE;
        PyroWaveDecoderRenderer pyroWave = pyroWaveRenderer;
        if (pyroWave != null) pyroWave.setInView(inView);
    }

    /** False while the decoder's pictures wait for a hidden view, or a full-color path that has stopped, to take them. */
    boolean takesPictures() { return inViewSinceMs != Long.MAX_VALUE && !vulkanHelper.packingFailed; }

    /** How much of the time since {@code sinceMs} something took the decoder's pictures. */
    long tookPicturesForMs(long sinceMs) {
        long inView = inViewSinceMs;
        if (inView == Long.MAX_VALUE || vulkanHelper.packingFailed) return 0;
        return SystemClock.uptimeMillis() - Math.max(sinceMs, inView);
    }

    public boolean canHideOutput() { return backgroundOutput.direct(); }
    public boolean isOutputHidden() { return backgroundOutput.isHidden(); }
    public boolean hideOutput() { return backgroundOutput.hide(); }
    public boolean showOutput(Surface surface) { return backgroundOutput.show(surface); }
    public boolean reattachOutputSurface(Surface surface) { return backgroundOutput.reattachWithRestart(surface); }
    void closeBackgroundOutputSinkIfDetached() { backgroundOutput.closeIfDetached(); }
    /** Requests an immediate IDR keyframe on the next non-IDR frame (e.g. after surface rebind). */
    public void requestIdrFrame() { decodeLoop.requestIdrFrame(); }
    public int getPicturesReceived() { return numPicturesReceived; }
    public int getFramesIn() { return numFramesIn; }
    public int getIdrFramesIn() { return numIdrFramesIn; }
    public int getFramesOut() { return numFramesOut; }
    public int getFramesRendered() { return numFramesRendered.get(); }
    public void prepareForStop() { session.prepareForStop(); }
    @Override public void stop() { session.stop(); }
    @Override public void cleanup() {
        synchronized (reconfigure.vulkanRateLock) {
            mediaClockConfigured = false;
        }
        colorLut.shutdown();
        session.cleanup();
        backgroundOutput.close();
    }
    @Override public void setHdrMode(boolean enabled, byte[] hdrMetadata) { MediaCodecHdrControl.setHdrMode(this, enabled, hdrMetadata); }
    static HdrChange hdrChange(boolean previousMode, boolean enabled, byte[] previousMetadata, byte[] metadata, int sdkInt) { return HdrChange.values()[NightjarPolicyJni.videoHdrChange(previousMode, enabled, previousMetadata, metadata, sdkInt)]; }
    static boolean restartRecreates(String decoderName, List<String> tuningKeys) { return MediaCodecHdrControl.restartRecreates(decoderName, tuningKeys); }
    static boolean decoderCarriesHdrMetadata(boolean rendererPresents) { return !rendererPresents; }
    private void checkRunningHdrStaticInfo() { MediaCodecHdrControl.checkRunningHdrStaticInfo(this); }
    static boolean carriesHdrStaticInfo(ByteBuffer carried, byte[] expected) { return MediaCodecHdrControl.carriesHdrStaticInfo(carried, expected); }
    private void requestRestart(String reason) { session.requestRestart(reason); }

    void enableSubmitHandoff() { decodeLoop.enableSubmitHandoff(); }

    int submitHanded(MediaCodecDecodeLoop.HandedUnit u) {
        return submitInPlace(u.data, u.length, u.type, u.frameNumber, u.frameType, u.hostProcessingLatency,
                u.receiveTimeUs, u.enqueueTimeUs, u.receiveTimeNs, u.presentationTimeUs);
    }

    public int submitDecodeUnit(byte[] decodeUnitData, int decodeUnitLength, int decodeUnitType,
                                int frameNumber, int frameType, char frameHostProcessingLatency,
                                long receiveTimeUs, long enqueueTimeUs, long receiveTimeNs,
                                long presentationTimeUs) {
        if (decodeUnitType == MoonBridge.BUFFER_TYPE_PICDATA) {
            numPicturesReceived++;
        }
        SubmitHandoff<MediaCodecDecodeLoop.HandedUnit> handoff = submitHandoff;
        if (handoff == null || stopping) {
            return submitInPlace(decodeUnitData, decodeUnitLength, decodeUnitType, frameNumber, frameType,
                    frameHostProcessingLatency, receiveTimeUs, enqueueTimeUs, receiveTimeNs, presentationTimeUs);
        }
        int frames = decodeUnitType == MoonBridge.BUFFER_TYPE_PICDATA ? 1 : 0;
        boolean keyUnit = frameType == MoonBridge.FRAME_TYPE_IDR;
        int gate = handoff.tryGateInPlace(frames, keyUnit, frameNumber);
        if (gate <= 0) return gate;
        if (gate == SubmitHandoff.GATE_IN_PLACE && decodeLoop.inputReadyForReceiveThread(frameType, decodeUnitType)) {
            return submitInPlace(decodeUnitData, decodeUnitLength, decodeUnitType, frameNumber, frameType,
                    frameHostProcessingLatency, receiveTimeUs, enqueueTimeUs, receiveTimeNs, presentationTimeUs);
        }
        return decodeLoop.enqueueForHandoff(handoff, decodeUnitData, decodeUnitLength, decodeUnitType,
                frameNumber, frameType, frameHostProcessingLatency, receiveTimeUs, enqueueTimeUs,
                receiveTimeNs, presentationTimeUs, frames, keyUnit);
    }

    private int submitInPlace(byte[] decodeUnitData, int decodeUnitLength, int decodeUnitType,
                              int frameNumber, int frameType, char frameHostProcessingLatency,
                              long receiveTimeUs, long enqueueTimeUs, long receiveTimeNs,
                              long presentationTimeUs) {
        if (!submitHints) {
            return queueDecodeUnit(decodeUnitData, decodeUnitLength, decodeUnitType, frameNumber, frameType,
                    frameHostProcessingLatency, receiveTimeUs, enqueueTimeUs, receiveTimeNs, presentationTimeUs);
        }
        long cpuStartNs = Debug.threadCpuTimeNanos();
        try {
            return queueDecodeUnit(decodeUnitData, decodeUnitLength, decodeUnitType, frameNumber, frameType,
                    frameHostProcessingLatency, receiveTimeUs, enqueueTimeUs, receiveTimeNs, presentationTimeUs);
        } finally {
            submitWork.add(Debug.threadCpuTimeNanos() - cpuStartNs);
        }
    }

    @SuppressWarnings("deprecation")
    private int queueDecodeUnit(byte[] decodeUnitData, int decodeUnitLength, int decodeUnitType,
                                int frameNumber, int frameType, char frameHostProcessingLatency,
                                long receiveTimeUs, long enqueueTimeUs, long receiveTimeNs,
                                long presentationTimeUs) {
        if (stopping) return MoonBridge.DR_OK;
        long enqueueTimeNs = receiveTimeNs + (enqueueTimeUs - receiveTimeUs) * 1000;
        int pre = decodeLoop.beforeDecodeUnit(decodeUnitLength, frameNumber, frameType,
                frameHostProcessingLatency, receiveTimeUs, receiveTimeNs, presentationTimeUs, enqueueTimeUs);
        if (pre != 0) return pre == 1 ? MoonBridge.DR_OK : MoonBridge.DR_NEED_IDR;
        if ((videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) {
            return submitPyroWaveFrame(decodeUnitData, decodeUnitLength, frameNumber, frameHostProcessingLatency,
                    enqueueTimeNs, receiveTimeNs, presentationTimeUs);
        }
        ByteBuffer direct = decodeUnitData == null ? directInput : null;
        boolean dolbyVision = dolbyVisionActive && HdrBitstream.endsAtRpu(videoFormat);
        boolean av1DolbyVision = dolbyVisionActive && (videoFormat & MoonBridge.VIDEO_FORMAT_MASK_AV1) != 0;
        int rpuTrimmedLength = -1;
        int av1TdEnd = 0;
        if (dolbyVision && decodeUnitType == MoonBridge.BUFFER_TYPE_PICDATA) {
            rpuTrimmedLength = direct != null ?
                    HdrBitstream.rpuQueuedLength(direct, decodeUnitLength) :
                    HdrBitstream.rpuQueuedLength(decodeUnitData, decodeUnitLength);
            if (rpuTrimmedLength < 0) {
                return recovery.leaveDolbyVision();
            }
        } else if (av1DolbyVision && decodeUnitType == MoonBridge.BUFFER_TYPE_PICDATA) {
            if (!decodeLoop.dolbyVisionPaddingLogged) {
                decodeLoop.dolbyVisionPaddingLogged = true;
                HdrBitstream.Av1ObuSummary summary = direct != null ?
                        HdrBitstream.inspectAv1(direct, decodeUnitLength) :
                        HdrBitstream.inspectAv1(decodeUnitData, decodeUnitLength);
                av1TdEnd = summary.leadingTdBytes;
                LimeLog.info("Dolby Vision decoder AV1 first frame: OBUs=[" + summary.obuTypes +
                        "], dvRpu=" + summary.hasDolbyVisionRpu +
                        ", strippedTd=" + av1TdEnd + "B, bytes=" + decodeUnitLength);
                if (!summary.hasDolbyVisionRpu) {
                    return recovery.leaveDolbyVision();
                }
            } else {
                av1TdEnd = direct != null ?
                        HdrBitstream.av1TemporalDelimiterEnd(direct, decodeUnitLength) :
                        HdrBitstream.av1TemporalDelimiterEnd(decodeUnitData, decodeUnitLength);
            }
        }
        int csd = decodeLoop.handleIdrCsd(decodeUnitData, decodeUnitLength, decodeUnitType, frameType);
        if (csd == 1) return MoonBridge.DR_OK;
        if (csd == 2) return MoonBridge.DR_NEED_IDR;

        recordHostProcessing(activeWindowVideoStats, frameHostProcessingLatency);
        long timestampUs = decodeLoop.prepareInputFrame(decodeUnitLength, frameType, receiveTimeNs, enqueueTimeUs);
        if (timestampUs == Long.MIN_VALUE) return MoonBridge.DR_NEED_IDR;

        ByteBuffer nextInputBuffer = decodeLoop.nextInputBuffer;
        String vividDecoder = vividSeiDropDecoder;
        // Snapshot currentHdrMode once per frame so Vivid SEI skipping and HDR10+ parsing agree.
        Boolean hdrMode = currentHdrMode;
        boolean hdrPossible = !Boolean.FALSE.equals(hdrMode);
        boolean hdr10PlusParse = vulkanHdr10Plus && Boolean.TRUE.equals(hdrMode);
        boolean directHdr10PlusParse = directHdr10Plus && Boolean.TRUE.equals(hdrMode);
        int queuedLength = rpuTrimmedLength >= 0 ? rpuTrimmedLength :
                (direct != null ? HdrBitstream.queuedLength(dolbyVision, direct, decodeUnitLength) :
                        HdrBitstream.queuedLength(dolbyVision, decodeUnitData, decodeUnitLength));
        if (dolbyVision && !decodeLoop.dolbyVisionPaddingLogged) {
            decodeLoop.dolbyVisionPaddingLogged = true;
            LimeLog.info("Dolby Vision: the first frame ends " + (direct != null ?
                    HdrBitstream.tail(direct, queuedLength, 8) : HdrBitstream.tail(decodeUnitData, queuedLength, 8)) +
                    ", dropped " + (decodeUnitLength - queuedLength) + " zero bytes after it");
        }
        int[] dropRange = vividDecoder != null && hdrPossible && (direct != null ?
                HdrBitstream.findVividSei(direct, queuedLength, dolbyVision, decodeLoop.vividSeiRange) :
                HdrBitstream.findVividSei(decodeUnitData, queuedLength, dolbyVision, decodeLoop.vividSeiRange)) ? decodeLoop.vividSeiRange : null;
        decodeLoop.logVividDropIfNeeded(vividDecoder, dolbyVision, dropRange);
        if (dropRange == null && av1TdEnd > 0 && av1TdEnd < queuedLength) {
            decodeLoop.vividSeiRange[0] = 0;
            decodeLoop.vividSeiRange[1] = av1TdEnd;
            dropRange = decodeLoop.vividSeiRange;
        }
        // A packed picture's decoder gives sample data: it must not act on the picture's HDR10+.
        if (dropRange == null && packing != null && packedHdr10Plus) {
            dropRange = vulkanHelper.takePackedHdr10Plus(timestampUs, direct, decodeUnitData, queuedLength);
        }
        int putLength = HdrBitstream.putLength(queuedLength, dropRange);
        if (!decodeLoop.ensureInputCapacity(putLength)) return MoonBridge.DR_NEED_IDR;
        if (direct != null) {
            HdrBitstream.put(nextInputBuffer, direct, queuedLength, dropRange);
        } else {
            HdrBitstream.put(nextInputBuffer, decodeUnitData, queuedLength, dropRange);
        }
        if (vulkanHelper.frameWarp) MoonBridge.frameWarpNoteFrame(timestampUs, frameNumber);
        VulkanRendererBridge vulkan = vulkanRenderer;
        if (vulkan != null) {
            vulkan.noteFrameReceived(timestampUs, receiveTimeUs, enqueueTimeUs, receiveTimeNs, frameHostProcessingLatency,
                    decodeUnitLength);
            if (hdr10PlusParse) {
                noteVulkanHdr10Plus(vulkan, timestampUs, direct != null ? direct : null, decodeUnitData, decodeUnitLength);
            }
        } else if (directHdr10PlusParse) {
            MediaCodecHdrControl.noteDirectHdr10Plus(this, direct, decodeUnitData, queuedLength);
        }
        holdForInputSpacing();
        return decodeLoop.finishQueueDecodeUnit(timestampUs, decodeUnitLength, frameNumber, frameType,
                frameHostProcessingLatency, receiveTimeNs, enqueueTimeNs, presentationTimeUs);
    }

    @Override
    public int submitDirectDecodeUnit(ByteBuffer decodeUnitData, int decodeUnitLength, int decodeUnitType,
                                      int frameNumber, int frameType, char frameHostProcessingLatency,
                                      long receiveTimeUs, long enqueueTimeUs, long receiveTimeNs,
                                      long presentationTimeUs) {
        if (decodeUnitType != MoonBridge.BUFFER_TYPE_PICDATA) {
            return super.submitDirectDecodeUnit(decodeUnitData, decodeUnitLength, decodeUnitType, frameNumber,
                    frameType, frameHostProcessingLatency, receiveTimeUs, enqueueTimeUs, receiveTimeNs, presentationTimeUs);
        }
        directInput = decodeUnitData;
        try {
            return submitDecodeUnit(null, decodeUnitLength, decodeUnitType, frameNumber, frameType,
                    frameHostProcessingLatency, receiveTimeUs, enqueueTimeUs, receiveTimeNs, presentationTimeUs);
        } finally {
            directInput = null;
        }
    }

    public int submitRawDecodeUnit(long dataPtr, int decodeUnitLength, int decodeUnitType,
                                   int frameNumber, int frameType, char frameHostProcessingLatency,
                                   long receiveTimeUs, long enqueueTimeUs, long receiveTimeNs,
                                   long presentationTimeUs) {
        decodeLoop.rawInputPtr = dataPtr;
        try {
            return submitDecodeUnit(null, decodeUnitLength, decodeUnitType, frameNumber, frameType,
                    frameHostProcessingLatency, receiveTimeUs, enqueueTimeUs, receiveTimeNs, presentationTimeUs);
        } finally {
            decodeLoop.rawInputPtr = 0;
        }
    }

    @Override
    public void submitChunks(byte[] data, int length, boolean first) {
        if (!stopping && (videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) pyroWaveRenderer.submitChunks(data, length, first);
    }

    @Override
    public void submitChunksDirect(ByteBuffer data, int length, boolean first) {
        if (!stopping && (videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) pyroWaveRenderer.submitChunksDirect(data, length, first);
    }

    public void submitChunksRaw(long dataPtr, int length, boolean first) {
        if (!stopping && (videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) pyroWaveRenderer.submitChunksRaw(dataPtr, length, first);
    }

    private int submitPyroWaveFrame(byte[] decodeUnitData, int decodeUnitLength, int frameNumber,
                                    char frameHostProcessingLatency, long enqueueTimeNs, long receiveTimeNs,
                                    long presentationTimeUs) {
        recordHostProcessing(activeWindowVideoStats, frameHostProcessingLatency);
        long ptsUs = decodeLoop.preparePyroWaveFrame(frameNumber, frameHostProcessingLatency,
                enqueueTimeNs, receiveTimeNs, presentationTimeUs);
        if (ptsUs < 0) return MoonBridge.DR_OK;
        PyroWaveDisplayClock.Snapshot displayClock =
                usesPyroWaveDisplayClock() ?
                        pyroWaveDisplayClock.snapshot() : PyroWaveDisplayClock.Snapshot.UNAVAILABLE;
        long submissionResult = decodeLoop.rawInputPtr != 0 ?
                pyroWaveRenderer.submitRawFrame(decodeLoop.rawInputPtr, decodeUnitLength, ptsUs, frameNumber,
                        presentationTimeUs, displayClock, frameLatencyStats, context, prefs.phonePerformanceHints, refreshRate) :
                pyroWaveRenderer.submitFrame(decodeUnitData, directInput, decodeUnitLength, ptsUs,
                frameNumber, presentationTimeUs, displayClock, frameLatencyStats,
                context, prefs.phonePerformanceHints, refreshRate);
        decodeLoop.finishPyroWaveFrame(ptsUs, submissionResult);
        return MoonBridge.DR_OK;
    }

    @Override public int getCapabilities() { return codecSelector.capabilitiesFor(0); }
    @Override public int getCapabilities(int negotiatedFormat) { return codecSelector.capabilitiesFor(negotiatedFormat); }
    @Override public int getCapabilities(int negotiatedFormat, int hdrFormat) { return codecSelector.getCapabilities(negotiatedFormat, hdrFormat); }
    MediaCodecInfo decoderForNegotiated(int formats) { return codecSelector.decoderForNegotiated(formats); }

    static class DecoderHungException extends RuntimeException {
        private final long hangTimeMs;

        DecoderHungException(long hangTimeMs) {
            this.hangTimeMs = hangTimeMs;
        }

        public String toString() {
            return "Hang time: " + hangTimeMs + " ms" + RendererException.DELIMITER + super.toString();
        }
    }

    static class RendererException extends RuntimeException {
        private static final long serialVersionUID = 8985937536997012406L;
        protected static final String DELIMITER = BuildConfig.DEBUG ? "\n" : " | ";
        private final String text;

        RendererException(MediaCodecDecoderRenderer renderer, Exception e) {
            super(e);
            this.text = MediaCodecOverlayReport.formatRendererException(renderer, e, DELIMITER);
        }

        // Logs and crash reporters read getMessage() and the cause, not toString() (from V+ fefc9db).
        @Override public String getMessage() { return text; }
        public String toString() { return text; }
    }
}
