package com.limelight.binding.video;

import android.media.MediaCodec;
import android.media.MediaCodec.BufferInfo;
import android.media.MediaFormat;
import android.os.Build;
import android.os.SystemClock;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.audio.AvSyncOffset;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.preferences.PreferenceConfiguration;

/**
 * Handles decoded MediaCodec output format checks, catch-up draining, decoder
 * residency and debt recovery, display-queue drops, and frame release/queuing
 * for {@link MediaCodecDecoderRenderer}.
 */
final class MediaCodecFramePresenter {
    private final MediaCodecDecoderRenderer r;

    // Low latency and Balanced: a buffer too many in the display's queue (nightjar#7).
    final DisplayQueueWatch displayQueue = new DisplayQueueWatch();
    final SurfaceStamps surfaceStamps = new SurfaceStamps();
    // Reconnect zero-debt flush, Smoothest mismatched-refresh residency guard, and C2 queue guard.
    final PacingCadenceGuard cadenceGuard = new PacingCadenceGuard();
    // Why the catch-up loop wants to drop the output it holds; see wantsCatchUp.
    private String catchUpReason;
    private final FrameLatencyStats.OutputTimes debtTimes = new FrameLatencyStats.OutputTimes();

    // Immutable cached policy snapshots so decoder and Choreographer threads never observe torn state.
    private static final class PacingPolicyCache {
        final boolean hostFrameTimes;
        final int framePacing;
        final boolean watchesDisplay;
        final boolean schedulesFrames;
        final boolean recoversDebt;
        final boolean recoversBalancedDisplayDebt;

        PacingPolicyCache(boolean hostFrameTimes, int framePacing, boolean watchesDisplay,
                          boolean schedulesFrames, boolean recoversDebt, boolean recoversBalancedDisplayDebt) {
            this.hostFrameTimes = hostFrameTimes;
            this.framePacing = framePacing;
            this.watchesDisplay = watchesDisplay;
            this.schedulesFrames = schedulesFrames;
            this.recoversDebt = recoversDebt;
            this.recoversBalancedDisplayDebt = recoversBalancedDisplayDebt;
        }
    }

    private static final class DropQueuedCache {
        final int mode;
        final boolean dropQueued;

        DropQueuedCache(int mode, boolean dropQueued) {
            this.mode = mode;
            this.dropQueued = dropQueued;
        }
    }

    // MediaTek Codec2 TV decoders can report a stale limited-range pre-VUI output format before
    // propagating the bitstream's full-range VUI (~40 ms / 1-3 frames later). Wait a short bounded
    // number of decoded frames before switching to Vulkan.
    static final int MEDIATEK_FULL_RANGE_CONFIRM_FRAMES = 5;

    private volatile PacingPolicyCache pacingPolicyCache;
    private volatile DropQueuedCache dropQueuedCache;
    private volatile boolean streamOverridesResolved;
    private volatile boolean cachedImmediateReleaseActive;
    private volatile boolean cachedImmediateReleaseZero;
    private volatile boolean cachedFastVsyncEnabled;
    private static final int RELEASE_STATE_UNOBSERVED = 0;
    private static final int RELEASE_STATE_ACTIVE_REQUESTED = 1;
    private static final int RELEASE_STATE_ACTIVE_DEBUG_IMMEDIATE = 2;
    private static final int RELEASE_STATE_ACTIVE_DEBUG_FAST_VSYNC = 3;
    private static final int RELEASE_STATE_INACTIVE = 4;
    private volatile int observedReleaseState = RELEASE_STATE_UNOBSERVED;
    private volatile String observedReleaseReason;
    private volatile String fullRangeDeferredReason;
    private volatile boolean fullRangeDeferralUsed;
    private volatile int fullRangeConfirmAtFrame;
    private boolean nanoPacerActive;
    private boolean lastResidencyShouldDrop;

    // Guarded by synchronized (displayQueue).
    private boolean displayQueueAppliesCached;
    private boolean cachedDqSettingOn, cachedDqModeEligible, cachedDqScheduled, cachedDqRenderCallbacks, cachedDqVrr;
    private int cachedDqFpsMilliHz;
    private long cachedDqRefreshNs;
    private boolean cachedDqApplies;
    private boolean displayQueueConfigured;
    private boolean lastDqConfiguredEnabled;
    private long lastDqConfiguredRefreshNs;
    private DisplayQueueWatch.Mode lastDqConfiguredMode;

    MediaCodecFramePresenter(MediaCodecDecoderRenderer renderer) {
        this.r = renderer;
    }

    private static int queueDepth(int framesIn, int framesOut, int base) {
        return Math.max(0, framesIn - framesOut - base);
    }

    private int dequeueOutputNonBlocking(BufferInfo info) {
        return r.asyncMode.isActive() ? r.asyncMode.pollPendingOutput(info) :
                r.videoDecoder.dequeueOutputBuffer(info, 0);
    }

    private PacingPolicyCache pacingPolicy() {
        boolean hostTimes = r.hostFrameTimes;
        int pacing = r.prefs.framePacing;
        boolean watchesDisplay = r.debt.watchesDisplay();
        PacingPolicyCache cache = pacingPolicyCache;
        if (cache != null && cache.hostFrameTimes == hostTimes && cache.framePacing == pacing
                && cache.watchesDisplay == watchesDisplay) {
            return cache;
        }
        boolean schedules = FramePacingPolicy.schedulesFrames(hostTimes, pacing);
        cache = new PacingPolicyCache(
                hostTimes,
                pacing,
                watchesDisplay,
                schedules,
                FramePacingPolicy.recoversDecoderDebt(hostTimes, pacing),
                FramePacingPolicy.recoversBalancedDisplayDebt(schedules, pacing, watchesDisplay));
        pacingPolicyCache = cache;
        return cache;
    }

    private boolean cachedSchedulesFrames() {
        return pacingPolicy().schedulesFrames;
    }

    private boolean cachedRecoversDebt() {
        return pacingPolicy().recoversDebt;
    }

    private boolean cachedRecoversBalancedDisplayDebt() {
        return pacingPolicy().recoversBalancedDisplayDebt;
    }

    private boolean cachedDropQueuedFrames(int mode) {
        DropQueuedCache cache = dropQueuedCache;
        if (cache != null && cache.mode == mode) {
            return cache.dropQueued;
        }
        boolean dropQueued = FramePacingPolicy.dropQueuedFrames(mode);
        dropQueuedCache = new DropQueuedCache(mode, dropQueued);
        return dropQueued;
    }

    void resolveStreamOverrides() {
        String immediateOverride = MediaCodecHelper.debugProperty("immediate_release");
        int releaseMode = r.prefs != null ? r.prefs.releaseMode()
                : PreferenceConfiguration.LOW_LATENCY_RELEASE_STANDARD;
        boolean prefImmediate = releaseMode == PreferenceConfiguration.LOW_LATENCY_RELEASE_IMMEDIATE;
        boolean prefFastVsync = releaseMode == PreferenceConfiguration.LOW_LATENCY_RELEASE_FAST_VSYNC;
        cachedImmediateReleaseActive = "zero".equals(immediateOverride)
                || "bool".equals(immediateOverride)
                || (immediateOverride.isEmpty() && prefImmediate);
        cachedImmediateReleaseZero = "zero".equals(immediateOverride)
                || (immediateOverride.isEmpty() && prefImmediate);
        cachedFastVsyncEnabled = MediaCodecHelper.debugSwitch("fast_vsync", prefFastVsync);
        streamOverridesResolved = true;
    }

    private boolean tracksReleaseDiagnostic() {
        int requested = r.prefs != null ? r.prefs.releaseMode()
                : PreferenceConfiguration.LOW_LATENCY_RELEASE_STANDARD;
        return requested != PreferenceConfiguration.LOW_LATENCY_RELEASE_STANDARD
                || (streamOverridesResolved && (cachedImmediateReleaseActive || cachedFastVsyncEnabled));
    }

    private void recordObservedRelease(int state, String reason) {
        if (observedReleaseState != state
                || (reason == null ? observedReleaseReason != null : !reason.equals(observedReleaseReason))) {
            observedReleaseReason = reason;
            observedReleaseState = state;
        }
    }

    /**
     * Diagnostic summary of requested vs effective low-latency release method, or empty when
     * Standard mode is active with no debug override. Uses the decision recorded during playback
     * so teardown (e.g. audio cleanup clearing {@link AvSyncOffset}) cannot hide runtime blocks.
     */
    String describeReleaseMethod() {
        int requested = r.prefs != null ? r.prefs.releaseMode()
                : PreferenceConfiguration.LOW_LATENCY_RELEASE_STANDARD;
        boolean overrideImmediate = streamOverridesResolved && cachedImmediateReleaseActive
                && requested != PreferenceConfiguration.LOW_LATENCY_RELEASE_IMMEDIATE;
        boolean overrideFastVsync = streamOverridesResolved && cachedFastVsyncEnabled
                && requested != PreferenceConfiguration.LOW_LATENCY_RELEASE_FAST_VSYNC;
        if (requested == PreferenceConfiguration.LOW_LATENCY_RELEASE_STANDARD
                && !overrideImmediate && !overrideFastVsync) {
            return "";
        }
        String reqName = releaseModeDiagnosticName(requested);
        if ((r.videoFormat & com.limelight.nvstream.jni.MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) {
            return ", release method " + reqName + " (inactive: PyroWave)";
        }
        int state = observedReleaseState;
        if (state != RELEASE_STATE_UNOBSERVED) {
            switch (state) {
                case RELEASE_STATE_ACTIVE_REQUESTED:
                    return ", release method " + reqName;
                case RELEASE_STATE_ACTIVE_DEBUG_IMMEDIATE:
                    return ", release method " + reqName + " -> immediate (debug)";
                case RELEASE_STATE_ACTIVE_DEBUG_FAST_VSYNC:
                    return ", release method " + reqName + " -> Fast V-Sync (debug)";
                default: {
                    String reason = observedReleaseReason;
                    return reason != null
                            ? ", release method " + reqName + " (inactive: " + reason + ")"
                            : ", release method " + reqName;
                }
            }
        }
        // Fallback before any decoded output has been observed: check current eligibility first
        // so ineligible debug overrides are never reported as active.
        String blocked = liveReleaseMethodInactiveReason(requested, overrideImmediate, overrideFastVsync);
        if (blocked != null) {
            return ", release method " + reqName + " (inactive: " + blocked + ")";
        }
        if (overrideImmediate) {
            return ", release method " + reqName + " -> immediate (debug)";
        }
        if (overrideFastVsync) {
            return ", release method " + reqName + " -> Fast V-Sync (debug)";
        }
        return ", release method " + reqName;
    }

    private static String releaseModeDiagnosticName(int mode) {
        switch (mode) {
            case PreferenceConfiguration.LOW_LATENCY_RELEASE_HOST_TIMING:
                return "PC frame timing";
            case PreferenceConfiguration.LOW_LATENCY_RELEASE_FAST_VSYNC:
                return "Fast V-Sync";
            case PreferenceConfiguration.LOW_LATENCY_RELEASE_IMMEDIATE:
                return "immediate";
            default:
                return "standard";
        }
    }

    private String liveReleaseMethodInactiveReason(int requested, boolean overrideImmediate, boolean overrideFastVsync) {
        if (r.prefs == null) return null;
        if (r.prefs.vrr) return "VRR";
        if (r.vulkanRenderer != null) return "Vulkan";
        if (r.upscaler != null) return "upscaling";
        if (r.prefs.framePacing != PreferenceConfiguration.FRAME_PACING_MIN_LATENCY) return "not low latency";
        if (overrideImmediate) {
            if (r.hostFrameTimes) return "PC frame times";
            if (AvSyncOffset.appliedOffsetMs() != 0) return "Bluetooth A/V offset";
            return null;
        }
        if (overrideFastVsync) {
            if (r.hostFrameTimes) return "PC frame times";
            if (r.vsyncPacer.streamExceedsDisplayRefresh()) return "exceeds refresh";
            if (!r.nanoPacer.isOneToOne()) return "not 1:1";
            return null;
        }
        if (requested == PreferenceConfiguration.LOW_LATENCY_RELEASE_HOST_TIMING) {
            return r.hostFrameTimes ? null : "host clock off";
        }
        if (r.hostFrameTimes) return "PC frame times";
        if (requested == PreferenceConfiguration.LOW_LATENCY_RELEASE_IMMEDIATE) {
            if (streamOverridesResolved && !cachedImmediateReleaseActive) return "debug override";
            if (AvSyncOffset.appliedOffsetMs() != 0) return "Bluetooth A/V offset";
            return null;
        }
        if (requested == PreferenceConfiguration.LOW_LATENCY_RELEASE_FAST_VSYNC) {
            if (streamOverridesResolved && !cachedFastVsyncEnabled) return "debug override";
            if (r.vsyncPacer.streamExceedsDisplayRefresh()) return "exceeds refresh";
            if (!r.nanoPacer.isOneToOne()) return "not 1:1";
            return null;
        }
        return null;
    }

    void resetAccumulators() {
        lastResidencyShouldDrop = false;
        r.nanoPacer.reset();
        nanoPacerActive = false;
        PacingCadenceGuard.resetAccumulators(r.debt, r.residency, null);
        synchronized (displayQueue) {
            PacingCadenceGuard.resetAccumulators(null, null, displayQueue);
            displayQueueConfigured = true;
            lastDqConfiguredEnabled = false;
            lastDqConfiguredRefreshNs = 0L;
            lastDqConfiguredMode = DisplayQueueWatch.Mode.BALANCED;
        }
    }

    void resetFullRangeDeferral() {
        fullRangeDeferredReason = null;
        fullRangeDeferralUsed = false;
        fullRangeConfirmAtFrame = 0;
    }

    int handleDecodedOutput(int outIndex, long workStartNs, BufferInfo info, long outputDrainStartNs) {
        noteDecoderOutput(outIndex, info.presentationTimeUs, workStartNs);
        long ptsUs = info.presentationTimeUs;

        r.numFramesOut++;
        MediaCodecHdrControl.checkRunningHdrStaticInfo(r);

        if (r.vulkanRenderer != null) {
            r.vulkanOutputs++;
            if (tracksReleaseDiagnostic()) {
                recordObservedRelease(RELEASE_STATE_INACTIVE, "Vulkan");
            }
            // The Vulkan pacer owns all timed output. In Low latency avoid sending a
            // burst through the image reader only to discard all but its last image there.
            if (r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_MIN_LATENCY &&
                    !r.hostFrameTimes && !r.prefs.vrr) {
                return releaseNewestOutput(outIndex, ptsUs, info, outputDrainStartNs);
            }
            r.vulkanHelper.handOutputToVulkan(outIndex, ptsUs);
        } else {
            if (cadenceGuard.consumePendingFlush()) {
                resetAccumulators();
            }
            if (r.prefs.framePacing != PreferenceConfiguration.FRAME_PACING_BALANCED ||
                    !r.vsyncPacer.balancedPacesOnVsync()) {
                if (r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_BALANCED) {
                    r.balancedOnOutput++;
                    dropOutputsQueuedForDisplay();
                }
                // A drain that ends on a format change returns it for the check below.
                outIndex = releaseNewestOutput(outIndex, ptsUs, info, outputDrainStartNs);
            } else {
                r.balancedOnVsync++;
                if (tracksReleaseDiagnostic()) {
                    recordObservedRelease(RELEASE_STATE_INACTIVE, "not low latency");
                }
                if (!releaseInGameRhythm(outIndex, ptsUs)) queueOutputForDisplay(outIndex, ptsUs);
            }
        }
        // Confirm deferred MediaTek full-range fallback only after releasing/queuing the current
        // output buffer so a codec query error cannot leak outIndex, and after any drained outputs
        // have incremented numFramesOut.
        if (fullRangeDeferredReason != null && r.numFramesOut >= fullRangeConfirmAtFrame) {
            confirmDeferredFullRangeFallback();
        }
        return outIndex;
    }

    /** What the last full look at the output format was for: a new decoder or upscaler gets one of its own. */
    private MediaCodec checkedDecoder;
    private GlesUpscaler checkedUpscaler;

    void onOutputFormatChanged() {
        onOutputFormatChanged(r.videoDecoder.getOutputFormat());
    }

    void onOutputFormatChanged(MediaFormat format) {
        MediaFormat last = r.outputFormat;
        boolean sameOutput = checkedDecoder == r.videoDecoder && checkedUpscaler == r.upscaler;
        r.outputFormat = format;
        MediaCodecHdrControl.checkOutputHdr10Plus(r, format);
        MediaCodecHdrControl.noteOutputHdrStaticInfo(r, format);
        // MediaTek's TV decoders announce each picture's HDR10+ data as a new format, up to 60 times a second.
        if (sameOutput && MediaCodecHdrControl.onlyHdr10PlusDiffers(last, format)) return;
        checkedDecoder = r.videoDecoder;
        checkedUpscaler = r.upscaler;
        LimeLog.info("Output format changed");
        LimeLog.info("New output format: " + r.outputFormat);
        r.vulkanHelper.checkUpscalingOutputFormat();
        checkFullRangeOutputFormat(true, null);
        r.reconfigure.updateShownSize();
    }

    private static boolean hasColorMetadata(MediaFormat format) {
        return format != null && (format.containsKey(MediaFormat.KEY_COLOR_RANGE)
                || format.containsKey(MediaFormat.KEY_COLOR_STANDARD)
                || format.containsKey(MediaFormat.KEY_COLOR_TRANSFER));
    }

    private static boolean isExplicitFullRange(MediaFormat format) {
        return format != null && format.containsKey(MediaFormat.KEY_COLOR_RANGE)
                && format.getInteger(MediaFormat.KEY_COLOR_RANGE) == MediaFormat.COLOR_RANGE_FULL;
    }

    void confirmDeferredFullRangeFallback() {
        String priorReason = fullRangeDeferredReason;
        if (priorReason == null) return;
        fullRangeDeferredReason = null;
        if (r.fullRangeFallbackAttempted || r.vulkanHandedBack || r.vulkanRenderer != null || r.wantVulkan) {
            return;
        }
        MediaCodec decoder = r.videoDecoder;
        if (decoder != null) {
            MediaFormat latest = null;
            try {
                latest = decoder.getOutputFormat();
            } catch (MediaCodec.CodecException e) {
                if (e.isTransient()) {
                    LimeLog.warning("Transient error reading MediaTek output format for full-range check; keeping prior format: " + e);
                } else {
                    throw e;
                }
            }
            if (hasColorMetadata(latest)) {
                r.outputFormat = latest;
                LimeLog.info("Confirmed MediaTek output format after " + MEDIATEK_FULL_RANGE_CONFIRM_FRAMES +
                        " frames: " + latest);
            }
        }
        checkFullRangeOutputFormat(false, priorReason);
    }

    private void checkFullRangeOutputFormat(boolean fromFormatChange, String priorDeferredReason) {
        if (r.fullRangeFallbackAttempted || r.vulkanHandedBack || r.vulkanRenderer != null || r.wantVulkan) {
            fullRangeDeferredReason = null;
            return;
        }
        boolean fullRangeWanted = r.getPreferredColorRange() == MoonBridge.COLOR_RANGE_FULL;
        boolean hdr = r.currentHdrMode != null ? r.currentHdrMode : r.codecSelector.assumesHdr();
        boolean excluded = !fullRangeWanted || hdr || r.dolbyVisionActive || r.packing != null
                || r.externalXrSurface
                || (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0;
        if (excluded) {
            if (hdr || r.dolbyVisionActive) {
                fullRangeDeferralUsed = false;
            }
            fullRangeDeferredReason = null;
            return;
        }
        String reason = FullRangePolicy.outputFallbackReason(true, false, false, false, false, r.outputFormat);
        String decoderName = r.telemetry.decoderName();
        if (reason == null) {
            if (isExplicitFullRange(r.outputFormat)) {
                if (priorDeferredReason != null || fullRangeDeferredReason != null) {
                    fullRangeDeferredReason = null;
                    LimeLog.info("Decoder " + decoderName +
                            " updated output format to full color range; keeping direct output");
                }
                return;
            }
            if (priorDeferredReason != null) {
                // An aspectless confirmation format is not proof of full range; preserve the
                // initial limited/omitted mismatch instead of silently dropping it.
                reason = priorDeferredReason;
            } else {
                // During the grace window, an aspectless intermediate format change neither
                // confirms full range nor discards the pending confirmation.
                return;
            }
        }
        if (fromFormatChange && MediaCodecHelper.isMediaTekDecoder(decoderName) && !fullRangeDeferralUsed) {
            fullRangeDeferralUsed = true;
            fullRangeDeferredReason = reason;
            fullRangeConfirmAtFrame = r.numFramesOut + MEDIATEK_FULL_RANGE_CONFIRM_FRAMES;
            LimeLog.info("Decoder " + decoderName + " " + reason +
                    " on initial output format; re-checking after " +
                    MEDIATEK_FULL_RANGE_CONFIRM_FRAMES + " decoded frames");
            return;
        }
        if (fromFormatChange && fullRangeDeferredReason != null && r.numFramesOut < fullRangeConfirmAtFrame) {
            fullRangeDeferredReason = reason;
            return;
        }
        fullRangeDeferredReason = null;
        r.fullRangeFallbackAttempted = true;
        if (!FullRangePolicy.canUseVulkan(Build.VERSION.SDK_INT, VulkanRendererBridge::isSupported)) {
            LimeLog.warning("Decoder " + decoderName + " " + reason + "; Vulkan renderer is unavailable, keeping direct output");
            r.vulkanHelper.notifyFullRange(R.string.full_range_vulkan_unavailable);
            return;
        }
        synchronized (r.codecRecoveryMonitor) {
            if (r.stopping) return;
            r.wantVulkan = r.rebuildForVulkan = true;
            r.fullRangeVulkanPending = true;
            r.vulkanHelper.report.chosenBy(VulkanStreamReport.FULL_RANGE);
            r.fullRangeVulkanActive = false;
            r.codecRecoveryAttempts = 0;
            LimeLog.warning("Decoder " + decoderName + " " + reason + "; switching this stream to the Vulkan renderer");
            r.session.requestRestart("full color range on Vulkan");
        }
    }

    /** The output at index just left the decoder: its timing, and the climb watch of erratum 23. */
    void noteDecoderOutput(int index, long ptsUs, long outputNs) {
        surfaceStamps.onOutput(outputNs, r.numFramesIn, r.streamFrameRateMilliHz);
        r.recovery.noteOutput(ptsUs);
        r.reconfigure.noteOutput(ptsUs);
        r.vulkanHelper.recordFrameWarpPts(index, ptsUs);
        r.writtenTimes.gaveOut(index, outputNs);
        long decodeNs = r.frameLatencyStats.onDecoderOutput(index, ptsUs, outputNs);
        KeyframeSafetyNet safetyNet = r.keyframeSafetyNet;
        if (safetyNet == null) return;
        safetyNet.onDecodeLatency(SystemClock.uptimeMillis(), decodeNs / 1_000_000f,
                r.streamFrameRateMilliHz);
        String event = safetyNet.takeEvent();
        if (event != null) LimeLog.info(event);
    }

    /** Feeds the residency governor with the output at index and logs the queue it saw. */
    void noteResidency(int index) {
        int depth = queueDepth(r.numFramesIn, r.numFramesOut, r.decoderDepthBase);
        long packed = NightjarPolicyJni.residencyOnOutputAndTrack(
                r.residency.handle(),
                r.frameLatencyStats.getInputToOutputNs(index),
                r.nowNs(),
                r.vsyncPacer.contentIntervalNs(),
                depth);
        lastResidencyShouldDrop = (packed & 1L) != 0;
        r.frameLatencyStats.onQueueState(index, depth, packed >>> 1);
    }

    /** Feeds the debt policy with the output at index, logs the queue it saw and an ended recovery. */
    private void noteDebt(int index) {
        int depth = queueDepth(r.numFramesIn, r.numFramesOut, r.decoderDepthBase);
        long excessNs;
        if (r.debt.watchesDisplay()) {
            // Decoder output thread only: one lock for the three timings.
            r.frameLatencyStats.readOutputTimes(index, debtTimes);
            excessNs = r.debt.onOutput(debtTimes.inputToOutputNs, debtTimes.submitToOutputNs,
                    debtTimes.outputNs, r.vsyncPacer.contentIntervalNs(), depth);
        } else {
            excessNs = r.debt.onOutput(r.frameLatencyStats.getInputToOutputNs(index), r.nowNs(),
                    r.vsyncPacer.contentIntervalNs());
        }
        r.frameLatencyStats.onQueueState(index, depth, excessNs);
        logDebtEvent();
    }

    private void logDebtEvent() {
        String event = r.debt.takeEvent();
        if (event != null) LimeLog.info(event);
    }

    private boolean wantsCatchUp(int index, int drained, boolean scheduled) {
        if (drained >= FramePacingPolicy.MAX_OUTPUT_DRAIN) return false;
        int effectiveMode = r.hostFrameTimes ? PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS : r.prefs.framePacing;
        // Inputs are counted before queueing. With every input accounted for,
        // probing the synchronous codec again only delays this frame. Keep the
        // normal poll for async callbacks and for format changes during a drain.
        if (drained == 0 && effectiveMode == PreferenceConfiguration.FRAME_PACING_MIN_LATENCY &&
                !r.prefs.vrr && !r.asyncMode.isActive() &&
                r.numFramesIn - r.numFramesOut == r.decoderDepthBase) {
            return false;
        }
        if (cachedDropQueuedFrames(effectiveMode)) {
            if (effectiveMode == PreferenceConfiguration.FRAME_PACING_BALANCED &&
                    r.vsyncPacer.keepsBurstForRefreshSlot(r.nowNs())) {
                return false;
            }
            catchUpReason = "catch_up";
            return true;
        }
        long enqueueNs = r.frameLatencyStats.getEnqueueTimeNsForOutput(index);
        if (FramePacingPolicy.shouldDrainOutput(
                effectiveMode, enqueueNs, r.nowNs(), r.streamFrameRateMilliHz, drained)) {
            catchUpReason = "catch_up";
            return true;
        }
        if (scheduled && lastResidencyShouldDrop) {
            catchUpReason = "governor";
            return true;
        }
        return false;
    }

    /**
     * Balanced on a screen faster than the stream: a picture of a steady slower game goes out at once with the time of
     * its refresh ({@link MediaCodecVsyncPacer#beatDisplayNs}). False: it waits for the vsync callback.
     */
    private boolean releaseInGameRhythm(int index, long ptsUs) {
        long releaseNs = r.nowNs();
        long displayAtNs = r.vsyncPacer.beatDisplayNs(ptsUs, releaseNs);
        if (displayAtNs == 0) return false;
        dropOutputsQueuedForDisplay();
        if (displayQueueDropDue(releaseNs)) {
            dropForDisplayQueue(index, releaseNs);
        } else {
            releaseOutputFrame(index, releaseNs, r.vsyncPacer.refreshSlotHandoffNs(releaseNs, displayAtNs), displayAtNs);
            r.noteFrameRendered();
        }
        r.frameLatencyStats.onArtemisDecodeCounted(ptsUs);
        return true;
    }

    int releaseNewestOutput(int outIndex, long ptsUs, BufferInfo info, long outputDrainStartNs) {
        int lastIndex = outIndex;
        long lastPtsUs = ptsUs;
        // Latency mode takes the newest output. Smooth modes only catch up
        // after a backlog exceeds the age budget or a sustained debt, then
        // resume normal order.
        // All frames have already been decoded, preserving codec references.
        int drained = 0;
        boolean shown = true;
        boolean vulkan = r.vulkanRenderer != null;
        boolean exceedsRefresh = false, scheduled = false, smooth = false, balancedDebt = false;
        if (!vulkan) {
            // ReleasePort.timing() disables the vsync grid above the reported display
            // rate so the host clock can still pace VRR at the stream rate (nightjar#379).
            exceedsRefresh = r.vsyncPacer.streamExceedsDisplayRefresh();
            scheduled = cachedSchedulesFrames();
            smooth = cachedRecoversDebt();
            if (cadenceGuard.consumePendingFlush()) resetAccumulators();
            if (cadenceGuard.consumeDisplayWatchUpgrade()) {
                String decoderName = r.activeDecoderName;
                if (decoderName != null) {
                    r.debt.watchDisplay(PacingCadenceGuard.watchesDisplayQueue(decoderName, true));
                }
            }
            balancedDebt = !exceedsRefresh && cachedRecoversBalancedDisplayDebt();
            if (scheduled) noteResidency(lastIndex);
            else if (smooth || balancedDebt) noteDebt(lastIndex);
        }
        while (!r.stopping && r.codecRecoveryType.get() == MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE &&
                r.vsyncPacer.hasOutputDrainTimeRemaining(
                        r.elapsedNs() - outputDrainStartNs,
                        r.streamFrameRateMilliHz) &&
                wantsCatchUp(lastIndex, drained, scheduled) &&
                (outIndex = dequeueOutputNonBlocking(info)) >= 0) {
            long nowNs = r.nowNs();
            long outNs = r.asyncMode.isActive() ? r.asyncMode.outputNsForPolled(outIndex, nowNs) : nowNs;
            noteDecoderOutput(outIndex, info.presentationTimeUs, outNs);
            r.frameLatencyStats.onOutputDropped(lastIndex, catchUpReason, nowNs, reportsRenderTimes());
            r.videoDecoder.releaseOutputBuffer(lastIndex, false);
            if (scheduled && "governor".equals(catchUpReason)) {
                lastResidencyShouldDrop = false;
                r.residency.onDropped();
                r.presentScheduler.onGovernorDropped();
            }

            r.numFramesOut++;

            lastIndex = outIndex;
            lastPtsUs = info.presentationTimeUs;
            drained++;
            if (scheduled) noteResidency(lastIndex);
            else if (smooth || balancedDebt) noteDebt(lastIndex);
        }

        if (vulkan) {
            // Keep the decoder PTS for Frame Warp, HDR10+ and present reports. Return
            // any format-change sentinel to the synchronous loop before polling again.
            r.vulkanHelper.handOutputToVulkan(lastIndex, lastPtsUs);
            return outIndex;
        }

        boolean recoverEligible = outIndex != MediaCodec.INFO_OUTPUT_FORMAT_CHANGED && !r.stopping &&
                r.codecRecoveryType.get() == MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE;
        boolean canRecoverDebt = (smooth || balancedDebt) && recoverEligible;
        // Capture debt.shouldDrop() at most once per frame instead of re-crossing JNI up to 3 times.
        int debtShouldDropState = -1;
        if (smooth && recoverEligible) {
            long refreshNs = r.vsyncIntervalNs;
            boolean adaptive = r.prefs.vrr || r.vsyncPacer.adaptiveInUse() || (r.hostFrameTimes && exceedsRefresh);
            if (!adaptive) {
                int depth = queueDepth(r.numFramesIn, r.numFramesOut, r.decoderDepthBase);
                PacingCadenceGuard.Action guardAction = cadenceGuard.evaluateResidency(
                        r.frameLatencyStats.getInputToOutputNs(lastIndex),
                        r.vsyncPacer.contentIntervalNs(),
                        refreshNs,
                        depth,
                        true);
                if (guardAction == PacingCadenceGuard.Action.FLUSH_STALE_CADENCE) {
                    resetAccumulators();
                    debtShouldDropState = 0;
                } else if (guardAction == PacingCadenceGuard.Action.TRIM_ONE_FRAME && drained == 0) {
                    boolean drop = r.debt.shouldDrop();
                    debtShouldDropState = drop ? 1 : 0;
                    if (!drop) {
                        r.frameLatencyStats.onOutputDropped(lastIndex, "cadence_residency", r.nowNs(), reportsRenderTimes());
                        r.videoDecoder.releaseOutputBuffer(lastIndex, false);
                        return outIndex;
                    }
                }
            }
        }

        if (canRecoverDebt) {
            boolean debtShouldDrop = debtShouldDropState >= 0 ? debtShouldDropState == 1 : r.debt.shouldDrop();
            if (debtShouldDrop) {
                int depth = queueDepth(r.numFramesIn, r.numFramesOut, r.decoderDepthBase);
                if (drained == 0 && depth == 0) {
                    r.frameLatencyStats.onOutputDropped(lastIndex, "debt", r.nowNs(), reportsRenderTimes());
                    r.videoDecoder.releaseOutputBuffer(lastIndex, false);
                    r.debt.onDropped();
                    resetSlotsAfterDrop();
                    return outIndex;
                }
                if (depth >= 1) {
                    // Both paths poll: a newer output already coalesced by the codec is taken for
                    // the drop, and a timeout only means none is queued yet, so it must not be
                    // reported as debt pressure (the sync path used to wait 2 ms and report it).
                    boolean async = r.asyncMode.isActive();
                    int newer = async ? r.asyncMode.pollPendingOutput(info) :
                            r.videoDecoder.dequeueOutputBuffer(info, DecoderQueuePolicy.Debt.WAIT_US);
                    if (newer >= 0) {
                        long nowNs = r.nowNs();
                        long newerOutNs = async ? r.asyncMode.outputNsForPolled(newer, nowNs) : nowNs;
                        noteDecoderOutput(newer, info.presentationTimeUs, newerOutNs);
                        r.frameLatencyStats.onOutputDropped(lastIndex, "debt", nowNs, reportsRenderTimes());
                        r.videoDecoder.releaseOutputBuffer(lastIndex, false);
                        r.debt.onDropped();
                        resetSlotsAfterDrop();
                        r.numFramesOut++;
                        lastIndex = newer;
                        lastPtsUs = info.presentationTimeUs;
                        outIndex = newer;
                        noteDebt(lastIndex);
                    } else if (newer == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                        outIndex = newer;
                    }
                }
            }
        }

        if (scheduled) {
            if (!streamOverridesResolved) {
                resolveStreamOverrides();
            }
            if (tracksReleaseDiagnostic()) {
                int requested = r.prefs != null ? r.prefs.releaseMode()
                        : PreferenceConfiguration.LOW_LATENCY_RELEASE_STANDARD;
                if (requested == PreferenceConfiguration.LOW_LATENCY_RELEASE_HOST_TIMING
                        && r.hostFrameTimes && !r.prefs.vrr && r.upscaler == null && r.vulkanRenderer == null) {
                    recordObservedRelease(RELEASE_STATE_ACTIVE_REQUESTED, null);
                } else {
                    recordObservedRelease(RELEASE_STATE_INACTIVE,
                            r.prefs != null && r.prefs.vrr ? "VRR"
                                    : r.upscaler != null ? "upscaling" : "PC frame times");
                }
            }
            lastPtsUs = r.vsyncPacer.releaseScheduled(lastIndex, lastPtsUs, drained > 0);
        } else {
            if (!streamOverridesResolved) {
                resolveStreamOverrides();
            }
            boolean directLowestLatency = r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_MIN_LATENCY
                    && !r.hostFrameTimes && !r.prefs.vrr && r.upscaler == null && r.vulkanRenderer == null;
            // Opt-in GPU Raw immediate release (or debug.nightjar.immediate_release=zero|bool|off)
            // applies only to direct Low latency without a Bluetooth A/V sync offset, and takes
            // precedence over Fast V-Sync so it never silently bypasses other pacing or A/V policies.
            int appliedAvOffsetMs = AvSyncOffset.appliedOffsetMs();
            boolean immediateActive = directLowestLatency && cachedImmediateReleaseActive
                    && appliedAvOffsetMs == 0;
            boolean immediateZero = cachedImmediateReleaseZero;
            boolean fastVsyncActive = !immediateActive && directLowestLatency && !exceedsRefresh
                    && outIndex != MediaCodec.INFO_OUTPUT_FORMAT_CHANGED && cachedFastVsyncEnabled;
            boolean fastVsyncPaced = false;
            if (fastVsyncActive) {
                float streamHz = r.streamFrameRateMilliHz > 0 ? r.streamFrameRateMilliHz / 1000f : r.refreshRate;
                float displayHz = r.vsyncIntervalNs > 0 ? (float) (1e9 / r.vsyncIntervalNs)
                        : (r.outputDisplay != null ? r.outputDisplay.getRefreshRate() : r.refreshRate);
                r.nanoPacer.updatePacingMode(true, streamHz, displayHz);
                if (r.nanoPacer.isOneToOne()) {
                    nanoPacerActive = true;
                    r.nanoLatest.index = lastIndex;
                    r.nanoLatest.ptsUs = lastPtsUs;
                    r.nanoLatest.flags = info.flags;
                    r.nanoLatest.dequeueNs = r.nowNs();
                    r.nanoLatest.formatChanged = false;
                    r.nanoLatest.paced = false;
                    int remainingDrain = FramePacingPolicy.MAX_OUTPUT_DRAIN - drained;
                    long remainingBudgetNs = r.vsyncPacer.remainingOutputDrainBudgetNs(
                            r.elapsedNs() - outputDrainStartNs, r.streamFrameRateMilliHz);
                    int extra = r.nanoPacer.waitAndDrainLatest(
                            info, r.nanoLatest, nanoPacerCallbacks, remainingDrain, remainingBudgetNs);
                    r.numFramesOut += extra;
                    lastIndex = r.nanoLatest.index;
                    lastPtsUs = r.nanoLatest.ptsUs;
                    if (r.nanoLatest.formatChanged) {
                        outIndex = MediaCodec.INFO_OUTPUT_FORMAT_CHANGED;
                    }
                    fastVsyncPaced = r.nanoLatest.paced;
                } else {
                    nanoPacerActive = false;
                }
            } else if (nanoPacerActive) {
                r.nanoPacer.reset();
                nanoPacerActive = false;
            }
            if (tracksReleaseDiagnostic()) {
                int requested = r.prefs != null ? r.prefs.releaseMode()
                        : PreferenceConfiguration.LOW_LATENCY_RELEASE_STANDARD;
                if (immediateActive) {
                    recordObservedRelease(requested == PreferenceConfiguration.LOW_LATENCY_RELEASE_IMMEDIATE
                            ? RELEASE_STATE_ACTIVE_REQUESTED
                            : RELEASE_STATE_ACTIVE_DEBUG_IMMEDIATE, null);
                } else if (fastVsyncPaced) {
                    recordObservedRelease(requested == PreferenceConfiguration.LOW_LATENCY_RELEASE_FAST_VSYNC
                            ? RELEASE_STATE_ACTIVE_REQUESTED
                            : RELEASE_STATE_ACTIVE_DEBUG_FAST_VSYNC, null);
                } else {
                    String reason = r.prefs != null && r.prefs.vrr ? "VRR"
                            : r.vulkanRenderer != null ? "Vulkan"
                            : r.upscaler != null ? "upscaling"
                            : r.prefs != null && r.prefs.framePacing != PreferenceConfiguration.FRAME_PACING_MIN_LATENCY
                                    ? "not low latency"
                            : r.hostFrameTimes ? "PC frame times"
                            : (cachedImmediateReleaseActive && appliedAvOffsetMs != 0) ? "Bluetooth A/V offset"
                            : (requested == PreferenceConfiguration.LOW_LATENCY_RELEASE_IMMEDIATE && !cachedImmediateReleaseActive)
                                    ? "debug override"
                            : (requested == PreferenceConfiguration.LOW_LATENCY_RELEASE_FAST_VSYNC && !cachedFastVsyncEnabled)
                                    ? "debug override"
                            : (cachedFastVsyncEnabled && exceedsRefresh) ? "exceeds refresh"
                            : (cachedFastVsyncEnabled && !r.nanoPacer.isOneToOne()) ? "not 1:1"
                            : "host clock off";
                    recordObservedRelease(RELEASE_STATE_INACTIVE, reason);
                }
            }
            long releaseNs = r.nowNs();
            // After skipping a burst, keep the one remaining picture. The pacer
            // still owns timestamp ordering and any explicit fractional holds.
            boolean caughtUp = drained > 0 && r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_MIN_LATENCY &&
                    !r.hostFrameTimes && !r.prefs.vrr && r.upscaler == null;
            boolean displayQueueDrop = !immediateActive && !fastVsyncPaced && !exceedsRefresh && !caughtUp
                    && displayQueueDropDue(releaseNs);
            long displayAtNs;
            long handoffAtNs;
            if (immediateActive || fastVsyncPaced) {
                if (r.prefs.ultraLowLatency) r.vsyncPacer.watchShownAtOnce(releaseNs);
                displayAtNs = releaseNs;
                handoffAtNs = releaseNs;
            } else if (r.hostFrameTimes && (exceedsRefresh ||
                    (r.prefs.framePacing != PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS &&
                     r.prefs.framePacing != PreferenceConfiguration.FRAME_PACING_CAP_FPS))) {
                // Real VRR / PC frame times: pace on the host frame clock without quantizing to a
                // lower reported display refresh (e.g. 90/120 fps on a 60 Hz-reporting TV, nightjar#379).
                displayAtNs = r.hostFrameClock.presentNs(lastPtsUs, releaseNs);
                handoffAtNs = displayAtNs;
            } else if (exceedsRefresh) {
                // Stream runs faster than Android's reported display refresh (e.g. 90/120 fps on a TV
                // reporting 60 Hz UI mode, nightjar#231): release immediately instead of quantizing to 60 Hz.
                displayAtNs = releaseNs;
                handoffAtNs = releaseNs;
            } else if (!displayQueueDrop && !fastVsyncActive &&
                    (displayAtNs = r.vsyncPacer.beatDisplayNs(lastPtsUs, releaseNs)) != 0) {
                handoffAtNs = r.vsyncPacer.refreshSlotHandoffNs(releaseNs, displayAtNs);
            } else if (r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS ||
                    r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_CAP_FPS) {
                displayAtNs = r.vsyncPacer.smoothDisplayNs(releaseNs);
                handoffAtNs = r.vsyncPacer.refreshSlotHandoffNs(releaseNs, displayAtNs);
            } else if (r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_BALANCED) {
                displayAtNs = displayQueueDrop ? 0 : r.vsyncPacer.planRefreshSlot(releaseNs);
                handoffAtNs = displayQueueDrop ? 0 : r.vsyncPacer.refreshSlotHandoffNs(releaseNs, displayAtNs);
            } else {
                displayAtNs = displayQueueDrop ? 0 : r.vsyncPacer.directDisplayNs(lastPtsUs, releaseNs, caughtUp);
                handoffAtNs = displayQueueDrop ? 0 : r.vsyncPacer.directHandoffNs(releaseNs, displayAtNs);
            }
            if (displayQueueDrop) {
                dropForDisplayQueue(lastIndex, releaseNs);
                shown = false;
            } else if (immediateActive) {
                countRenderRelease(lastIndex, releaseNs, handoffAtNs, 0L);
                releaseOutputFrameImmediate(lastIndex, immediateZero);
            } else {
                releaseOutputFrame(lastIndex, releaseNs, handoffAtNs, displayAtNs);
                // A codec handoff may block past the latch. Report the time the frame was
                // ready to submit, before that wait, just as on the Choreographer path.
                if (!exceedsRefresh && !fastVsyncPaced) r.vsyncPacer.reportPhaseSlack(releaseNs, 0);
            }
        }
        // Artemis counts the frame it presents. Its decode time ended when the
        // decoder returned it; release and pacing waits are not decode time.
        r.frameLatencyStats.onArtemisDecodeCounted(lastPtsUs);
        if (shown) r.noteFrameRendered();
        return outIndex;
    }

    boolean displayQueueDropDue(long nowNs) {
        long refreshNs = r.vsyncIntervalNs;
        boolean arr = r.vsyncPacer.adaptiveInUse();
        boolean settingOn = true;
        boolean lowLatency = r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_MIN_LATENCY;
        boolean latencyOrBalanced = lowLatency || r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_BALANCED;
        boolean smoothest = r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS ||
                r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_CAP_FPS;
        boolean modeEligible = latencyOrBalanced || smoothest;
        DisplayQueueWatch.Mode mode = smoothest ? DisplayQueueWatch.Mode.RELATIVE_ONLY :
                lowLatency ? DisplayQueueWatch.Mode.LOW_LATENCY : DisplayQueueWatch.Mode.BALANCED;
        boolean scheduled = r.hostFrameTimes || cachedSchedulesFrames();
        boolean renderCallbacks = r.session.frameRenderedListenerSet && r.upscaler == null && r.vulkanRenderer == null;
        boolean vrr = r.prefs.vrr || arr;
        int fpsMilliHz = r.streamFrameRateMilliHz;
        boolean drop;
        String reconfigEvent = null;
        String dropEvent = null;
        synchronized (displayQueue) {
            boolean watched;
            if (displayQueueAppliesCached
                    && settingOn == cachedDqSettingOn
                    && modeEligible == cachedDqModeEligible
                    && scheduled == cachedDqScheduled
                    && renderCallbacks == cachedDqRenderCallbacks
                    && vrr == cachedDqVrr
                    && fpsMilliHz == cachedDqFpsMilliHz
                    && refreshNs == cachedDqRefreshNs) {
                watched = cachedDqApplies;
            } else {
                watched = DisplayQueueWatch.applies(settingOn, modeEligible, scheduled, renderCallbacks,
                        vrr, fpsMilliHz, refreshNs);
                cachedDqSettingOn = settingOn;
                cachedDqModeEligible = modeEligible;
                cachedDqScheduled = scheduled;
                cachedDqRenderCallbacks = renderCallbacks;
                cachedDqVrr = vrr;
                cachedDqFpsMilliHz = fpsMilliHz;
                cachedDqRefreshNs = refreshNs;
                cachedDqApplies = watched;
                displayQueueAppliesCached = true;
            }
            boolean reconfigured = !displayQueueConfigured
                    || watched != lastDqConfiguredEnabled
                    || refreshNs != lastDqConfiguredRefreshNs
                    || mode != lastDqConfiguredMode;
            if (reconfigured) {
                displayQueue.configure(watched, refreshNs, mode);
                displayQueueConfigured = true;
                lastDqConfiguredEnabled = watched;
                lastDqConfiguredRefreshNs = refreshNs;
                lastDqConfiguredMode = mode;
                reconfigEvent = displayQueue.takeEvent();
            }
            drop = watched && displayQueue.takeDrop(nowNs);
            if (drop) {
                dropEvent = displayQueue.takeEvent();
            }
        }
        if (reconfigEvent != null) LimeLog.info(reconfigEvent);
        if (dropEvent != null) LimeLog.info(dropEvent);
        return drop;
    }

    /** Releases the output without showing it: the screen keeps the previous frame one refresh longer. */
    void dropForDisplayQueue(int index, long nowNs) {
        r.frameLatencyStats.onOutputDropped(index, "display_queue", nowNs, reportsRenderTimes());
        r.videoDecoder.releaseOutputBuffer(index, false);
        // Smoothest planned this output already. Its refresh stays empty, so the queue moves up by one, and the
        // reserve the next outputs count on stays. Balanced drops before planning the output,
        // so reset its old claims and let the next output take the earliest available turn.
        if (r.prefs.framePacing != PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS) resetSlotsAfterDrop();
    }

    private void resetSlotsAfterDrop() {
        if (r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_MIN_LATENCY) {
            r.vsyncPacer.resetLatencyRecovery();
        } else if (r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_BALANCED ||
                r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS) {
            r.refreshSlots.reset();
        }
    }

    void dropOutputsQueuedForDisplay() {
        while (true) {
            int stale;
            synchronized (r.outputBufferQueue) {
                stale = r.outputBufferQueue.poll();
                if (stale != IntRing.EMPTY) r.bunches.emptied();
            }
            if (stale == IntRing.EMPTY) return;
            r.frameLatencyStats.onOutputDropped(stale, "pace_switch", r.nowNs(), reportsRenderTimes());
            r.videoDecoder.releaseOutputBuffer(stale, false);
        }
    }

    void queueOutputForDisplay(int lastIndex, long lastPtsUs) {
        // Discard the oldest buffers if we've exceeded our limit (producer side, since consumer may lag).
        int droppedIndex = IntRing.EMPTY, secondDroppedIndex = IntRing.EMPTY;
        boolean inBunches, wasInBunches, mayWait = r.bunchesEnabled && r.outputBufferQueueLimit > 1;
        synchronized (r.outputBufferQueue) {
            wasInBunches = r.bunches.inBunches();
            int room = r.bunches.queued(r.nowNs(),
                    r.vsyncPacer.cachedFrameIntervalNs(r.streamFrameRateMilliHz));
            inBunches = r.bunches.inBunches();
            // A decoder with few outputs keeps one place, whatever the line does.
            int queueLimit = mayWait ? room : 1;
            int waiting = r.outputBufferQueue.size();
            if (waiting >= queueLimit) droppedIndex = r.outputBufferQueue.poll();
            // The second place closed while two waited: the newest output goes on alone.
            if (waiting > queueLimit) secondDroppedIndex = r.outputBufferQueue.poll();
            r.outputBufferQueue.add(lastIndex);
        }
        if (inBunches != wasInBunches) {
            LimeLog.info(inBunches ? "Pictures come in bunches: Balanced " +
                    (mayWait ? "lets a second one wait" : "still keeps only the newest") :
                    "Pictures come evenly again");
            if (mayWait && !inBunches) r.vsyncPacer.restartTurns();
        }
        // Publish replacement before releasing old output so the display callback finds it immediately.
        if (droppedIndex != IntRing.EMPTY) {
            try {
                dropReplaced(droppedIndex);
            } finally {
                // Neither is in a list any more: one the decoder doesn't get back now is lost to it.
                if (secondDroppedIndex != IntRing.EMPTY) dropReplaced(secondDroppedIndex);
            }
        } else {
            // Artemis counts a queued frame unless queuing it dropped an older one.
            r.frameLatencyStats.onArtemisDecodeCounted(lastPtsUs);
        }
    }

    private void dropReplaced(int index) {
        r.frameLatencyStats.onOutputDropped(index, "replaced", r.nowNs(), reportsRenderTimes());
        r.videoDecoder.releaseOutputBuffer(index, false);
    }

    boolean reportsRenderTimes() {
        return r.upscaler == null;
    }

    private boolean rendersOnRelease() {
        return r.upscaler == null || r.upscalingPolicy.getReason() == UpscalingPolicy.Reason.NONE;
    }

    void countRenderRelease(int index, long releaseNs, long displayAtNs) {
        countRenderRelease(index, releaseNs, displayAtNs, displayAtNs);
    }

    void countRenderRelease(int index, long releaseNs, long handoffAtNs, long releaseTimestampNs) {
        if (r.upscaler == null) {
            r.frameLatencyStats.onOutputHandedOff(index, releaseNs, handoffAtNs, releaseTimestampNs, reportsRenderTimes());
        } else {
            r.frameLatencyStats.onOutputReleased(index, releaseNs, rendersOnRelease(), reportsRenderTimes());
        }
    }

    private final NanoPacer.OutputCallbacks nanoPacerCallbacks = new NanoPacer.OutputCallbacks() {
        @Override public int nextOutputIndex(BufferInfo out, int timeoutUs) {
            if (r.asyncMode.isActive()) {
                return r.asyncMode.pollPendingOutput(out);
            }
            return r.videoDecoder.dequeueOutputBuffer(out, timeoutUs);
        }

        @Override public void releaseOutputBuffer(int index, boolean render) {
            if (!render) {
                r.frameLatencyStats.onOutputDropped(index, "fast_vsync", r.nowNs(), reportsRenderTimes());
            }
            r.videoDecoder.releaseOutputBuffer(index, render);
        }

        @Override public void onDequeued(long presentationTimeUs, long dequeueNs) {
            long outNs = r.asyncMode.isActive() ? r.asyncMode.outputNsForPolled(r.nanoLatest.index, dequeueNs) : dequeueNs;
            noteDecoderOutput(r.nanoLatest.index, presentationTimeUs, outNs);
        }

        @Override public boolean shouldStop() {
            return r.stopping || r.codecRecoveryType.get() != MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE;
        }
    };

    private void releaseOutputFrameImmediate(int index, boolean zeroTimestamp) {
        r.writtenTimes.handedOver(index, r.nowNs(), 0, r.latencyHandler);
        if (zeroTimestamp) {
            // Opt-in GPU Raw immediate release: bypasses future vsync timestamp gating.
            r.videoDecoder.releaseOutputBuffer(index, 0L);
        } else {
            r.videoDecoder.releaseOutputBuffer(index, true);
        }
    }

    // Decide before publishing the handoff. A render callback can race releaseOutputBuffer.
    static final long BYPASS = Long.MIN_VALUE;

    private long audioShiftedNs(long presentationTimeNs) {
        // A latched Bluetooth offset moves only SurfaceFlinger presentation, not pacing
        // or latency accounting. Ultra low latency pictures never wait for the sound.
        return r.prefs.ultraLowLatency ? presentationTimeNs : AvSyncOffset.shiftedPresentationNs(presentationTimeNs);
    }

    long prepareStamp(long nowNs, long presentationTimeNs) {
        // The upscaler latches the audio offset only when it accepts the frame.
        if (r.upscaler != null || presentationTimeNs == 0) return presentationTimeNs;
        long shiftedNs = audioShiftedNs(presentationTimeNs);
        if (shiftedNs > nowNs && !surfaceStamps.reserve(nowNs, shiftedNs,
                !r.hostFrameTimes && shiftedNs == presentationTimeNs, r.vsyncIntervalNs)) {
            r.vsyncPacer.forgetBypassedTurn();
            return BYPASS;
        }
        return shiftedNs;
    }

    void releaseOutputFrame(int index, long presentationTimeNs) {
        long nowNs = r.nowNs();
        releasePrepared(index, nowNs, prepareStamp(nowNs, presentationTimeNs));
    }

    void releaseOutputFrame(int index, long releaseNs, long handoffAtNs, long presentationTimeNs) {
        long nowNs = r.nowNs();
        long stampNs = prepareStamp(nowNs, presentationTimeNs);
        if (stampNs == BYPASS) countRenderRelease(index, releaseNs, nowNs, nowNs);
        else countRenderRelease(index, releaseNs, handoffAtNs, presentationTimeNs);
        releasePrepared(index, nowNs, stampNs);
    }

    void releasePrepared(int index, long nowNs, long stampNs) {
        GlesUpscaler current = r.upscaler;
        if (stampNs == BYPASS) stampNs = nowNs;
        if (current != null && r.upscalingPolicy.getReason() != UpscalingPolicy.Reason.NONE) {
            r.videoDecoder.releaseOutputBuffer(index, false);
        } else if (current != null) {
            stampNs = audioShiftedNs(stampNs);
            r.videoDecoder.releaseOutputBuffer(index, current.needsPts() ?
                    current.releaseFrame(stampNs, r.vulkanHelper.frameWarpPtsUs(index)) : current.releaseFrame(stampNs));
        } else if (stampNs == 0L) {
            // An epoch-0 timestamp suppresses OnFrameRenderedListener and pacing on Qualcomm C2 (#176).
            r.writtenTimes.handedOver(index, nowNs, 0, r.latencyHandler);
            r.videoDecoder.releaseOutputBuffer(index, true);
        } else {
            try {
                r.writtenTimes.handedOver(index, nowNs, stampNs, r.latencyHandler);
                r.videoDecoder.releaseOutputBuffer(index, stampNs);
            } catch (RuntimeException e) {
                if (stampNs > nowNs) surfaceStamps.failed(stampNs);
                throw e;
            }
        }
    }
}
