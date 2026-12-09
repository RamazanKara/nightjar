package com.limelight.binding.video;

import android.media.MediaCodec;
import android.media.MediaCodec.BufferInfo;
import android.media.MediaFormat;
import android.os.Build;
import android.os.SystemClock;

import com.limelight.LimeLog;
import com.limelight.R;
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

    // Lowest latency and Balanced: a buffer too many in the display's queue (nightjar#7).
    final DisplayQueueWatch displayQueue = new DisplayQueueWatch();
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

    private volatile PacingPolicyCache pacingPolicyCache;
    private volatile DropQueuedCache dropQueuedCache;

    // Guarded by synchronized (displayQueue).
    private boolean displayQueueAppliesCached;
    private boolean cachedDqSettingOn, cachedDqModeEligible, cachedDqScheduled, cachedDqRenderCallbacks, cachedDqVrr;
    private int cachedDqFpsMilliHz;
    private long cachedDqRefreshNs;
    private boolean cachedDqApplies;
    private boolean displayQueueConfigured;
    private boolean lastDqConfiguredEnabled;
    private long lastDqConfiguredRefreshNs;
    private boolean lastDqConfiguredRelativeOnly;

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

    void resetAccumulators() {
        PacingCadenceGuard.resetAccumulators(r.debt, r.residency, null);
        synchronized (displayQueue) {
            PacingCadenceGuard.resetAccumulators(null, null, displayQueue);
            displayQueueConfigured = true;
            lastDqConfiguredEnabled = false;
            lastDqConfiguredRefreshNs = 0L;
            lastDqConfiguredRelativeOnly = false;
        }
    }

    int handleDecodedOutput(int outIndex, long workStartNs, BufferInfo info, long outputDrainStartNs) {
        noteDecoderOutput(outIndex, info.presentationTimeUs, workStartNs);
        long ptsUs = info.presentationTimeUs;

        r.numFramesOut++;
        MediaCodecHdrControl.checkRunningHdrStaticInfo(r);

        if (r.vulkanRenderer != null) {
            r.vulkanOutputs++;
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
                queueOutputForDisplay(outIndex, ptsUs);
            }
        }
        return outIndex;
    }

    void onOutputFormatChanged() {
        onOutputFormatChanged(r.videoDecoder.getOutputFormat());
    }

    void onOutputFormatChanged(MediaFormat format) {
        LimeLog.info("Output format changed");
        r.outputFormat = format;
        LimeLog.info("New output format: " + r.outputFormat);
        MediaCodecHdrControl.checkOutputHdr10Plus(r, format);
        r.vulkanHelper.checkUpscalingOutputFormat();
        checkFullRangeOutputFormat();
        r.reconfigure.updateShownSize();
    }

    private void checkFullRangeOutputFormat() {
        if (r.fullRangeFallbackAttempted || r.vulkanHandedBack || r.vulkanRenderer != null || r.wantVulkan) return;
        boolean hdr = r.currentHdrMode != null ? r.currentHdrMode : r.codecSelector.assumesHdr();
        String reason = FullRangePolicy.outputFallbackReason(r.getPreferredColorRange() == MoonBridge.COLOR_RANGE_FULL,
                hdr, r.dolbyVisionActive, r.packing != null, (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0,
                r.outputFormat);
        if (reason == null) return;
        r.fullRangeFallbackAttempted = true;
        if (!FullRangePolicy.canUseVulkan(Build.VERSION.SDK_INT, VulkanRendererBridge::isSupported)) {
            LimeLog.warning("Decoder " + r.telemetry.decoderName() + " " + reason + "; Vulkan renderer is unavailable, keeping direct output");
            r.vulkanHelper.notifyFullRange(R.string.full_range_vulkan_unavailable);
            return;
        }
        synchronized (r.codecRecoveryMonitor) {
            if (r.stopping) return;
            r.wantVulkan = r.rebuildForVulkan = true;
            r.codecRecoveryAttempts = 0;
            LimeLog.warning("Decoder " + r.telemetry.decoderName() + " " + reason + "; switching this stream to the Vulkan renderer");
            r.vulkanHelper.notifyFullRange(R.string.full_range_vulkan_switched);
            r.session.requestRestart("full color range on Vulkan");
        }
    }

    /** The output at index just left the decoder: its timing, and the climb watch of erratum 23. */
    void noteDecoderOutput(int index, long ptsUs, long outputNs) {
        r.vulkanHelper.recordFrameWarpPts(index, ptsUs);
        r.frameLatencyStats.onDecoderOutput(index, ptsUs, outputNs);
        KeyframeSafetyNet safetyNet = r.keyframeSafetyNet;
        if (safetyNet == null) return;
        safetyNet.onDecodeLatency(SystemClock.uptimeMillis(), r.frameLatencyStats.getInputToOutputNs(index) / 1_000_000f,
                r.streamFrameRateMilliHz);
        String event = safetyNet.takeEvent();
        if (event != null) LimeLog.info(event);
    }

    /** Feeds the residency governor with the output at index and logs the queue it saw. */
    void noteResidency(int index) {
        long excessNs = NightjarPolicyJni.residencyOnOutputAndTrack(
                r.residency.handle(),
                r.frameLatencyStats.getInputToOutputNs(index),
                r.nowNs(),
                r.vsyncPacer.contentIntervalNs());
        r.frameLatencyStats.onQueueState(index, queueDepth(r.numFramesIn, r.numFramesOut, r.decoderDepthBase), excessNs);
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
        if (cachedDropQueuedFrames(effectiveMode)) {
            if (effectiveMode == PreferenceConfiguration.FRAME_PACING_BALANCED &&
                    r.vsyncPacer.keepsBurstForRefreshSlot(r.nowNs())) {
                return false;
            }
            catchUpReason = "catch_up";
            return true;
        }
        int reason = NightjarPolicyJni.decoderWantsCatchUp(r.residency.handle(),
                effectiveMode,
                r.frameLatencyStats.getEnqueueTimeNsForOutput(index), r.nowNs(),
                r.streamFrameRateMilliHz, drained, FramePacingPolicy.MAX_OUTPUT_DRAIN,
                scheduled, r.numFramesIn, r.numFramesOut, r.decoderDepthBase);
        if (reason == 0) return false;
        catchUpReason = reason == 1 ? "catch_up" : "governor";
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
        boolean exceedsRefresh = r.vsyncPacer.streamExceedsDisplayRefresh();
        boolean scheduled = cachedSchedulesFrames() && !exceedsRefresh;
        boolean smooth = cachedRecoversDebt();
        if (cadenceGuard.consumePendingFlush()) {
            resetAccumulators();
        }
        if (cadenceGuard.consumeDisplayWatchUpgrade()) {
            String decoderName = r.activeDecoderName;
            if (decoderName != null) {
                r.debt.watchDisplay(PacingCadenceGuard.watchesDisplayQueue(decoderName, true));
            }
        }
        boolean balancedDebt = !exceedsRefresh && cachedRecoversBalancedDisplayDebt();
        if (scheduled) noteResidency(lastIndex);
        else if (smooth || balancedDebt) noteDebt(lastIndex);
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

        boolean recoverEligible = outIndex != MediaCodec.INFO_OUTPUT_FORMAT_CHANGED && !r.stopping &&
                r.codecRecoveryType.get() == MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE;
        boolean canRecoverDebt = (smooth || balancedDebt) && recoverEligible;
        // Capture debt.shouldDrop() at most once per frame instead of re-crossing JNI up to 3 times.
        int debtShouldDropState = -1;
        if (smooth && recoverEligible) {
            long refreshNs = r.vsyncIntervalNs;
            boolean adaptive = r.prefs.vrr || r.vsyncPacer.adaptiveInUse();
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
                    if (r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_BALANCED) {
                        r.refreshSlots.reset();
                    }
                    return outIndex;
                }
                if (depth >= 1) {
                    // In async mode, check already-coalesced outputs without blocking callbackThread.
                    // Never call onNoNewer() on a zero-wait async check, or debt gets falsely baked
                    // into the baseline instead of waiting for a coalesced recovery window.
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
                        if (r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_BALANCED) {
                            r.refreshSlots.reset();
                        }
                        r.numFramesOut++;
                        lastIndex = newer;
                        lastPtsUs = info.presentationTimeUs;
                        outIndex = newer;
                        noteDebt(lastIndex);
                    } else if (newer == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                        outIndex = newer;
                    } else if (!async) {
                        r.debt.onNoNewer();
                        logDebtEvent();
                    }
                }
            }
        }

        if (scheduled) {
            lastPtsUs = r.vsyncPacer.releaseScheduled(lastIndex, lastPtsUs, drained > 0);
        } else {
            long releaseNs = r.nowNs();
            boolean displayQueueDrop = !exceedsRefresh && displayQueueDropDue(releaseNs);
            long displayAtNs;
            long handoffAtNs;
            if (exceedsRefresh) {
                // Stream runs faster than Android's reported display refresh (e.g. 90/120 fps on a TV
                // reporting 60 Hz UI mode, nightjar#231): release immediately instead of quantizing to 60 Hz.
                displayAtNs = releaseNs;
                handoffAtNs = releaseNs;
            } else if (r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS ||
                    r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_CAP_FPS) {
                displayAtNs = r.vsyncPacer.smoothDisplayNs(releaseNs);
                handoffAtNs = displayAtNs;
            } else if (r.hostFrameTimes) {
                displayAtNs = r.hostFrameClock.presentNs(lastPtsUs, releaseNs);
                handoffAtNs = displayAtNs;
            } else if (r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_BALANCED) {
                displayAtNs = displayQueueDrop ? 0 : r.vsyncPacer.planRefreshSlot(releaseNs);
                handoffAtNs = displayQueueDrop ? 0 : r.vsyncPacer.refreshSlotHandoffNs(releaseNs, displayAtNs);
            } else {
                displayAtNs = r.vsyncPacer.heldDisplayNs(releaseNs);
                handoffAtNs = displayAtNs;
            }
            if (displayQueueDrop) {
                dropForDisplayQueue(lastIndex, releaseNs);
                shown = false;
            } else {
                countRenderRelease(lastIndex, releaseNs, handoffAtNs, displayAtNs);
                releaseOutputFrame(lastIndex, displayAtNs);
            }
        }
        // Artemis counts the frame it presents. Its decode time ended when the
        // decoder returned it; release and pacing waits are not decode time.
        r.frameLatencyStats.onArtemisDecodeCounted(lastPtsUs);
        // A scheduled frame is only stamped with its due time, never waited for (ScheduledRelease):
        // now is when it is ready in either mode, not when it is shown. Skip when stream rate
        // exceeds display refresh (e.g. 240/480/1000 Hz on a 60 Hz TV).
        if (!exceedsRefresh) {
            r.vsyncPacer.reportPhaseSlack(r.nowNs());
        }

        if (shown) r.noteFrameRendered();
        return outIndex;
    }

    boolean displayQueueDropDue(long nowNs) {
        long refreshNs = r.vsyncIntervalNs;
        boolean arr = r.vsyncPacer.adaptiveInUse();
        boolean settingOn = true;
        boolean latencyOrBalanced = r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_MIN_LATENCY ||
                r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_BALANCED;
        boolean smoothest = r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS ||
                r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_CAP_FPS;
        boolean modeEligible = latencyOrBalanced || smoothest;
        boolean relativeOnly = smoothest;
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
                    || relativeOnly != lastDqConfiguredRelativeOnly;
            if (reconfigured) {
                displayQueue.configure(watched, refreshNs, relativeOnly);
                displayQueueConfigured = true;
                lastDqConfiguredEnabled = watched;
                lastDqConfiguredRefreshNs = refreshNs;
                lastDqConfiguredRelativeOnly = relativeOnly;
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
        if (r.prefs.framePacing == PreferenceConfiguration.FRAME_PACING_BALANCED) {
            r.refreshSlots.reset();
        }
    }

    void dropOutputsQueuedForDisplay() {
        while (true) {
            int stale;
            synchronized (r.outputBufferQueue) {
                stale = r.outputBufferQueue.poll();
            }
            if (stale == IntRing.EMPTY) return;
            r.frameLatencyStats.onOutputDropped(stale, "pace_switch", r.nowNs(), reportsRenderTimes());
            r.videoDecoder.releaseOutputBuffer(stale, false);
        }
    }

    void queueOutputForDisplay(int lastIndex, long lastPtsUs) {
        // Discard the oldest buffer if we've exceeded our limit (producer side, since consumer may lag).
        int queueLimit = 1;
        int droppedIndex;
        synchronized (r.outputBufferQueue) {
            droppedIndex = r.outputBufferQueue.size() >= queueLimit ?
                    r.outputBufferQueue.poll() : IntRing.EMPTY;
            r.outputBufferQueue.add(lastIndex);
        }
        // Publish replacement before releasing old output so the display callback finds it immediately.
        if (droppedIndex != IntRing.EMPTY) {
            r.frameLatencyStats.onOutputDropped(droppedIndex, "replaced", r.nowNs(), reportsRenderTimes());
            r.videoDecoder.releaseOutputBuffer(droppedIndex, false);
        } else {
            // Artemis counts a queued frame unless queuing it dropped an older one.
            r.frameLatencyStats.onArtemisDecodeCounted(lastPtsUs);
        }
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

    void releaseOutputFrame(int index, long presentationTimeNs) {
        GlesUpscaler current = r.upscaler;
        if (current != null && r.upscalingPolicy.getReason() != UpscalingPolicy.Reason.NONE) {
            r.videoDecoder.releaseOutputBuffer(index, false);
        } else if (current == null && presentationTimeNs == 0L) {
            // Passing 0L to releaseOutputBuffer(int, long) stamps an epoch-0 timestamp, which
            // suppresses OnFrameRenderedListener and pacing on Qualcomm C2 (Rubylight #176).
            r.videoDecoder.releaseOutputBuffer(index, true);
        } else {
            r.videoDecoder.releaseOutputBuffer(index, current == null ? presentationTimeNs :
                    current.drawsFrameWarp() ? current.releaseFrame(presentationTimeNs, r.vulkanHelper.frameWarpPtsUs(index)) :
                            current.releaseFrame(presentationTimeNs));
        }
    }
}
