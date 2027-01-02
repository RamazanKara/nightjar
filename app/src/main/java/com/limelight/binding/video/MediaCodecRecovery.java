/** Nightjar decoder recovery, adapted from Moonlight Android (Cameron Gutman and contributors, GPL-3.0). */
package com.limelight.binding.video;

import java.io.IOException;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.atomic.AtomicReference;

import android.media.MediaCodec;
import android.media.MediaCodec.CodecException;
import android.os.SystemClock;

import com.limelight.LimeLog;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.preferences.PreferenceConfiguration;

/**
 * Manages MediaCodec thread quiescing, flush/restart/reset recovery, back-off,
 * exception handling, hang-reset watchdogs, and vendor low-latency key hang
 * persistence for {@link MediaCodecDecoderRenderer}.
 */
final class MediaCodecRecovery {
    static final long HANG_RESET_TIMEOUT_MS = 10_000;
    private static final long RECORD_INPUT_WAIT_MS = 500;
    static final int EXCEPTION_REPORT_DELAY_MS = 3000;
    static final int STALL_IDR_SECONDS = 2;
    static final int STALL_FLUSH_SECONDS = 4;
    static final int STALL_RESET_SECONDS = 6;

    private final MediaCodecDecoderRenderer r;

    // Frames out and uptime when the last recovery ran: CR_REFILL_FRAMES good frames and
    // CR_REFILL_MS since refill the attempts, so only a crash loop uses them up (one every few
    // seconds at 240 FPS included), not ten recoveries hours apart
    private int framesOutAtLastRecovery;
    private long uptimeAtLastRecoveryMs;
    volatile long uptimeAtHangResetMs;
    boolean hangResetWithoutKeys;
    // Whether the running recovery went past its first step (CodecRecoverySteps.Codec.escalated).
    private boolean recoveryEscalated;

    // The 1 Hz watchdog still covers startup, sparse input and escalation to flush/reset.
    static final class StallWindow {
        final int inputs, outputs;

        StallWindow(int inputs, int outputs) {
            this.inputs = inputs;
            this.outputs = outputs;
        }
    }

    final AtomicReference<StallWindow> pendingStallIdr = new AtomicReference<>();
    private int lastStallFramesIn;
    private int lastStallFramesOut;
    private int outputStallSeconds;
    // Owned by the watchdog. The input thread consumes both counts in one snapshot.
    private int slowStartIn;

    // At 60 fps a stalled codec can swallow more than 120 pictures before two full
    // watchdog ticks pass (#291). Require both sustained input and elapsed time so a
    // burst, a pause, or a few frames at a low rate cannot trip the early request.
    private static final int STALL_MIN_INPUTS = 12;
    private static final int STALL_MIN_MS = 250;
    private static final int STALL_INPUT_GAP_MS = 100;
    // At low input rates even 500 ms can interrupt a decoder holding 16 pictures.
    private static final int STALL_REFILL_INPUTS = 17;
    private volatile int inputsAtReset;
    private int outputsAtReset;
    private volatile int lastEmptyPollOut = -1;
    private int watchStartOut;
    private int watchStartIn;
    private long watchStartMs = -1;
    private long previousInputMs;
    private int requestedAtOutput = -1;
    private long requestedAtMs = -1;
    // An IDR can release one older picture instead of the IDR itself. Count progress
    // between requests on the input thread, independent of which timestamp came back.
    private boolean littleProgressBetweenRequests;

    // Published before queueInputBuffer: even a synchronous output can see its own boundary.
    private static final class StallKeyframe {
        final long ptsUs, requestMs;
        final int frameNumber, inputsBefore;

        StallKeyframe(long ptsUs, long requestMs, int frameNumber, int inputsBefore) {
            this.ptsUs = ptsUs;
            this.requestMs = requestMs;
            this.frameNumber = frameNumber;
            this.inputsBefore = inputsBefore;
        }
    }

    // A late output can let a second stall start before the first repair decodes.
    // The usual output path reads just the oldest pending boundary.
    private final ArrayDeque<StallKeyframe> stallKeyframes = new ArrayDeque<>();
    private volatile StallKeyframe firstStallKeyframe;

    private volatile MediaCodecDecoderRenderer.RendererException initialException;
    volatile long initialExceptionTimestamp;
    // Frames out when initialException was taken; once more come out, it is forgiven
    private volatile int initialExceptionFramesOut;

    MediaCodecRecovery(MediaCodecDecoderRenderer renderer) {
        this.r = renderer;
    }

    // Never call a codec, another subsystem or a listener under this lock. Stop runs on the UI
    // thread and must release every waiter even if the last arrival is stuck in a vendor call.
    private final Object participants = new Object();
    private volatile long generation;

    long generation() { return generation; }

    void stop() {
        synchronized (participants) {
            r.stopping = true;
            endGeneration(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE);
        }
    }

    // Creation can also outlive stop. A codec never published to workers is safe to release.
    boolean publishDecoder(MediaCodec codec) {
        synchronized (participants) {
            if (!r.stopping) {
                r.videoDecoder = codec;
                return true;
            }
        }
        codec.release();
        return false;
    }

    private void endGeneration(int next) {
        r.codecRecoveryThreadQuiescedFlags = 0;
        r.recoveryAfterFailure = next == MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESTART
                || next == MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESET;
        generation++;
        // Pollers read the type without a lock. Never expose NONE between consecutive recoveries.
        r.codecRecoveryType.set(next);
        participants.notifyAll();
    }

    // Called with the callback fence held. No participant can wake before the follow-up
    // request from start() is visible, and callbacks see the generation it belongs to.
    boolean finishGeneration(long current, int next) {
        synchronized (participants) {
            if (current != generation || r.stopping) return false;
            if (next == MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESTART) r.restartReason = "CodecException";
            ++r.hangResetGeneration;
            endGeneration(next);
            return true;
        }
    }

    // The latency thread is joined by cleanup. It must never queue behind a vendor call.
    // If a recovery is already running, the next tick rechecks the then-current output.
    boolean requestHdrHandback(VulkanRendererBridge vulkan) {
        synchronized (participants) {
            if (r.stopping || r.vulkanHandedBack || vulkan != r.vulkanRenderer || !Boolean.TRUE.equals(r.currentHdrMode)
                    || r.codecRecoveryType.get() != MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE) return false;
            r.vulkanHandedBack = true;
            r.vulkanHelper.vulkanHandoverPending = true;
            r.codecRecoveryAttempts = 0;
            r.restartReason = "Vulkan HDR handover";
            r.codecRecoveryType.set(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESTART);
        }
        r.asyncMode.requestQuiesce();
        r.asyncMode.wakeInputWaiters();
        return true;
    }

    boolean promote(int from, int to) {
        synchronized (participants) {
            return !r.stopping && r.codecRecoveryType.compareAndSet(from, to);
        }
    }

    boolean promote(long expected, int from, int to) {
        synchronized (participants) {
            return expected == generation && promote(from, to);
        }
    }

    // All threads that interact with the MediaCodec instance must call this function regularly!
    boolean doCodecRecoveryIfRequired(int quiescenceFlag) {
        if (r.codecRecoveryType.get() == MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE) {
            // Common case
            return false;
        }

        long current = generation;
        // In async mode, wake the callback thread to quiesce immediately even if no frames are
        // leaving the decoder, and wake any input waiter blocked on pollInputIndex.
        r.asyncMode.requestQuiesce();
        r.asyncMode.wakeInputWaiters();

        synchronized (participants) {
            if (r.stopping || current != generation ||
                    r.codecRecoveryType.get() == MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE) return true;
            boolean alreadyRunning = r.codecRecoveryThreadQuiescedFlags == MediaCodecDecoderRenderer.CR_FLAG_ALL;
            if (r.vsyncPacer.choreographerHandlerThread == null ||
                    r.prefs.framePacing != PreferenceConfiguration.FRAME_PACING_BALANCED) {
                // Only balanced pacing touches codec buffers on the Choreographer thread.
                r.codecRecoveryThreadQuiescedFlags |= MediaCodecDecoderRenderer.CR_FLAG_CHOREOGRAPHER;
            }

            r.codecRecoveryThreadQuiescedFlags |= quiescenceFlag;

            if (alreadyRunning || r.codecRecoveryThreadQuiescedFlags != MediaCodecDecoderRenderer.CR_FLAG_ALL) {
                try {
                    // A follow-up request needs this thread to quiesce again, even if it arrived
                    // before this waiter woke from the previous recovery.
                    while (!r.stopping && current == generation) participants.wait();
                } catch (InterruptedException interrupted) {
                    Thread.currentThread().interrupt();
                }
                return true;
            }
        }

        // Only the last participant needs the lock that serialises work on the codec.
        synchronized (r.codecRecoveryMonitor) {
            if (r.stopping || current != generation) return true;
            try {
                // Any recovery leaves the decoder unrecorded (recordVendorKeyHang) unless it ends as one
                // of two that set the flag again below: the setup without vendor keys succeeding on the
                // decoder that hung, or a planned restart done at its first step on the same decoder.
                boolean unrecordedBefore = r.session.vendorKeyHangUnrecorded.getAndSet(false);
                if (r.upscaler != null) {
                    // A flush can strand frames in the texture queue. Restart onto direct output.
                    if (r.packing == null) r.upscalingPolicy.fail(UpscalingPolicy.Reason.GPU_ERROR);
                    if (promote(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_FLUSH,
                            MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESTART)) {
                        r.restartReason = "flush with the upscaler";
                    }
                }
                // Input and output buffers are invalidated by stop() and reset().
                r.decodeLoop.clearInputBuffersOnRecovery();
                r.asyncMode.clearBuffersForRecovery();
                synchronized (r.outputBufferQueue) {
                    r.outputBufferQueue.clear();
                    r.bunches.reset();
                }
                r.vsyncPacer.resetPacingOnRecovery();
                // Only clamp queue depth to 1 on failure recovery; planned restarts (HDR, resize,
                // input-buffer growth) and clean flushes keep the configured queue depth.
                int queueLimitBefore = r.configuredOutputBufferQueueLimit;
                if (r.recoveryAfterFailure) {
                    r.outputBufferQueueLimit = 1;
                }
                r.frameLatencyStats.discardPending("codec_reset");
                resetOutputWatch();
                r.submitWork.reset();
                r.framePresenter.cadenceGuard.onFlushOrReset();
                r.framePresenter.resetAccumulators();
                if (r.hostFrameTimes) {
                    r.hostFrameClock.reset();
                    r.presentScheduler.reset();
                    r.inFlight.reset();
                }

                if (r.stopping) return true;
                if (!r.hangResetPending) {
                    watchRecovery(++r.hangResetGeneration, r.telemetry.decoderName() + " recovery", r.hangResetTimeoutMs);
                }
                // If we just need a flush, do so now with all threads quiesced.
                if (r.codecRecoveryType.get() == MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_FLUSH) {
                    LimeLog.warning("Flushing decoder");
                    try {
                        r.asyncMode.flushAndStart(r.videoDecoder);
                        return true;
                    } catch (IllegalStateException e) {
                        LimeLog.severe("Decoder recovery failed: " + e.getClass().getSimpleName() + ": " + e.getMessage());

                        // Something went wrong during the restart, let's use a bigger hammer
                        // and try a reset instead.
                        r.restartReason = "failed flush";
                        r.recoveryAfterFailure = true;
                        r.outputBufferQueueLimit = 1;
                        promote(current, MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_FLUSH,
                                MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESTART);
                    }
                }

                // Recoveries in a row that bring no frame back off, then give the decoder up.
                if (r.codecRecoveryType.get() != MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE &&
                        r.recoveryAfterFailure && !backOffBeforeRecovery()) {
                    return true;
                }

                // We don't count flushes as codec recovery attempts
                if (r.codecRecoveryType.get() != MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE) {
                    r.codecRecoveryAttempts++;
                    framesOutAtLastRecovery = r.numFramesOut;
                    uptimeAtLastRecoveryMs = SystemClock.uptimeMillis();
                    LimeLog.info("Codec recovery attempt: " + r.codecRecoveryAttempts);

                    // The codec is configured again, with the current metadata.
                    r.uncheckedHdrStaticInfo = null;
                    // A decoder that hung with its low-latency keys is set up anew without them (resetHungDecoder).
                    boolean withoutKeys = r.restartWithoutVendorKeys;
                    boolean toVulkan = r.rebuildForVulkan;
                    String decoderBefore = r.session.lowLatencyKeysDecoder;
                    // Planned (size, HDR, input buffer growth): a restart no failure asked for.
                    boolean planned = !r.recoveryAfterFailure &&
                            r.codecRecoveryType.get() == MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESTART;
                    recoveryEscalated = false;
                    try {
                        if (toVulkan && r.upscaler != null) {
                            // Disconnect EGL from renderTarget before Vulkan attaches to it.
                            r.upscalingPolicy.fail(UpscalingPolicy.Reason.DISABLED);
                            r.vulkanHelper.closeUpscaler(true);
                        }
                        boolean vendorKeyHangRetry = r.hangResetPending && !r.lowLatencyKeysVendor.isEmpty();
                        boolean dvRuntimeFallback = r.dolbyVisionActive && r.recoveryAfterFailure && !withoutKeys
                                && !vendorKeyHangRetry
                                && (r.numFramesOut == 0
                                        || r.codecRecoveryType.get() == MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESET
                                        || r.recoveryBackoff.recoveriesWithoutFrame() >= 2);
                        boolean recovered = withoutKeys ?
                                CodecRecoverySteps.rebuild("it hung with its low-latency keys", r.recoveryCodec) :
                                r.dolbyVisionActive && r.dolbyVisionFailed ?
                                        CodecRecoverySteps.rebuild(r.recoveryAfterFailure ?
                                                "the Dolby Vision decoder hung; falling back to " + r.codecSelector.dolbyVisionBaseCodec() :
                                                "the stream lost its Dolby Vision metadata", r.recoveryCodec) :
                                dvRuntimeFallback ?
                                        CodecRecoverySteps.rebuild("the Dolby Vision decoder failed while streaming", r.recoveryCodec) :
                                toVulkan ? CodecRecoverySteps.rebuild("full color range needs the Vulkan renderer", r.recoveryCodec) :
                                CodecRecoverySteps.run(r.codecRecoveryType.get() == MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESTART,
                                        r.restartRecreates, r.restartReason, r.recoveryCodec);
                        if (r.stopping) return true;
                        if (toVulkan) r.rebuildForVulkan = false;
                        if (!recovered) {
                            if (!r.stopping && r.renderTarget != null && r.renderTarget.isValid()) {
                                // The surface is fine: the decoder refused its configuration.
                                r.telemetry.failDecoder(r.telemetry.decoderName() + " refused its configuration after a recovery", null);
                                return true;
                            }
                            // Our Surface is gone, or Vulkan handover failed and already stopped the stream.
                            stop();
                        }
                        r.hangResetPending = false;
                        outputStallSeconds = 0;
                        boolean sameDecoder = decoderBefore != null && decoderBefore.equals(r.session.lowLatencyKeysDecoder);
                        if (withoutKeys) {
                            r.restartWithoutVendorKeys = false;
                            // Only the decoder and MIME type that hung: a refused setup may have handed
                            // the stream to another (a Dolby Vision decoder to HEVC or AV1).
                            r.session.vendorKeyHangUnrecorded.set(sameDecoder);
                        } else if (planned && recovered && !recoveryEscalated && sameDecoder) {
                            // Done at its first step (stop or a new codec, then configure and start):
                            // nothing failed, so the flag and configured queue limit stay intact.
                            r.session.vendorKeyHangUnrecorded.set(unrecordedBefore);
                            r.outputBufferQueueLimit = queueLimitBefore;
                        } else if (recoveryEscalated) {
                            r.outputBufferQueueLimit = 1;
                        }
                    } catch (IllegalStateException e) {
                        if (r.stopping) return true;
                        // Not even a decoder set up from scratch works: end the stream.
                        LimeLog.severe("Decoder recovery failed: " + e.getClass().getSimpleName() + ": " + e.getMessage());
                        r.telemetry.failDecoder(r.telemetry.decoderName() + " could not be set up again after it failed (" + e + ")", e);
                        return true;
                    }
                }
            } finally {
                r.asyncMode.completeRecovery(current);
            }
        }

        return true;
    }

    // With every thread quiesced: waits before a recovery that follows others without a frame, or
    // gives the decoder up after too many (a decoder out of memory fails each reset at once).
    // False when the stream is ending instead; the quiesced threads have been woken then.
    private boolean backOffBeforeRecovery() {
        long delayMs = r.recoveryBackoff.beforeRecovery(r.numFramesOut);
        if (delayMs < 0) {
            r.telemetry.failDecoder(r.telemetry.decoderName() + " failed again after " + (r.recoveryBackoff.recoveriesWithoutFrame() - 1) +
                    " recoveries in a row without a frame at " + r.initialWidth + "x" + r.initialHeight +
                    " (out of memory, or no free decoder)", null);
            return false;
        }
        if (delayMs > 0) {
            LimeLog.warning("Decoder failed again without a frame; waiting " + delayMs + " ms before recovery " +
                    r.recoveryBackoff.recoveriesWithoutFrame());
            long deadlineNs = System.nanoTime() + delayMs * 1_000_000L;
            try {
                synchronized (participants) {
                    for (long left = delayMs; left > 0 && !r.stopping; left = (deadlineNs - System.nanoTime()) / 1_000_000L) {
                        participants.wait(left);
                    }
                }
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
            if (r.stopping || Thread.currentThread().isInterrupted()) {
                return false;
            }
        }
        return true;
    }

    /**
     * A frame came without its Dolby Vision RPU (a fallback to SDR sends none): it never reaches the
     * Dolby Vision decoder. The stream keeps its base layer's decoder until the next ANNOUNCE, also
     * when RPUs come back: changing decoders twice more is not worth a device restart. Called on the
     * input thread.
     */
    int leaveDolbyVision() {
        synchronized (r.codecRecoveryMonitor) {
            if (r.stopping) return MoonBridge.DR_OK;
            r.dolbyVisionFailed = true;
            r.framesOutAtHangReset = -1;
            r.codecRecoveryAttempts = 0;
            LimeLog.warning("The PC sent a frame without Dolby Vision metadata; decoding the stream as " +
                    r.codecSelector.dolbyVisionBaseCodec() + " with its " +
                    HdrFormatPolicy.baseLayerName(r.announcedHdrFormat) + " base layer until the next stream");
            r.session.requestRestart("a frame without Dolby Vision metadata");
        }
        doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_INPUT_THREAD);
        return r.stopping ? MoonBridge.DR_OK : MoonBridge.DR_NEED_IDR;
    }

    // The recovery steps on videoDecoder, with every thread quiesced under codecRecoveryMonitor.
    CodecRecoverySteps.Codec createRecoveryCodec() {
        return new CodecRecoverySteps.Codec() {
            @Override public void stop() {
                MediaCodec codec = r.videoDecoder;
                if (!r.stopping && codec != null) codec.stop();
            }

            @Override public boolean recreate() {
                // release() returns once the codec is gone; then a new one of the same name.
                MediaCodec current = r.videoDecoder;
                String name = current != null ? current.getName() : r.activeDecoderName;
                if (r.stopping || current != r.videoDecoder) return false;
                if (current != null) {
                    r.videoDecoder = null;
                    current.release();
                }
                if (r.stopping || name == null) {
                    return false;
                }
                try {
                    return publishDecoder(MediaCodec.createByCodecName(name));
                } catch (IOException | IllegalArgumentException | IllegalStateException e) {
                    // IllegalStateException: a MediaCodec.CodecException, as when no decoder is free yet.
                    LimeLog.severe("Decoder recovery failed: " + e.getClass().getSimpleName() + ": " + e.getMessage());
                    LimeLog.warning("Decoder " + name + " could not be created again after its release (" + e +
                            "); setting the decoder up from scratch");
                    return false;
                }
            }

            @Override public void reset() {
                MediaCodec codec = r.videoDecoder;
                if (!r.stopping && codec != null) codec.reset();
            }

            @Override public void configure() {
                if (r.stopping) return;
                r.closeBackgroundOutputSinkIfDetached();
                if (r.packing != null && r.upscalingPolicy.getReason() == UpscalingPolicy.Reason.NONE) {
                    r.vulkanHelper.closeUpscaler();
                    r.vulkanHelper.setupUpscaling();
                }
                if (!r.session.configureAndStartDecoder(r.configuredFormat) && !r.stopping) {
                    throw new IllegalArgumentException("Vulkan handover stopped before decoder configure");
                }
            }

            @Override public void rebuild(boolean codecFailed) {
                if (r.stopping) return;
                r.closeBackgroundOutputSinkIfDetached();
                // It may move to another decoder: no size change is offered until that one is configured.
                r.reconfigure.startRebuild();
                if (codecFailed) {
                    MediaCodec old = r.videoDecoder;
                    r.videoDecoder = null;
                    if (old != null) {
                        old.release();
                    }
                    // Without its vendor keys the same decoder is set up again: it is what is tried.
                    if (r.dolbyVisionActive && !r.dolbyVisionFailed && !r.restartWithoutVendorKeys) {
                        // The same stream decodes as HEVC or AV1; the Dolby Vision decoder is not tried again.
                        r.dolbyVisionFailed = true;
                        LimeLog.warning("Dolby Vision decoder failed while streaming; recreating the decoder for " +
                                r.codecSelector.dolbyVisionBaseCodec());
                    }
                }
                if (r.stopping) return;
                int err = r.initializeDecoder(true);
                if (err != 0) {
                    throw new IllegalStateException("Decoder reset failed: " + err);
                }
            }

            @Override public void escalated() {
                // A planned restart that went past its first step failed: it does not set the flag back.
                recoveryEscalated = true;
            }
        };
    }

    // Returns true if the exception is transient
    boolean handleDecoderException(IllegalStateException e) {
        return handleDecoderException(e, generation);
    }

    boolean handleDecoderException(IllegalStateException e, long expected) {
        if (r.stopping || expected != generation) {
            return false;
        }

        if (e instanceof CodecException) {
            CodecException codecExc = (CodecException) e;

            if (codecExc.isTransient()) {
                // We'll let transient exceptions go
                LimeLog.warning(codecExc.getDiagnosticInfo());
                return true;
            }

            LimeLog.severe(codecExc.getDiagnosticInfo());
            // A decoder that fails after its setup without vendor keys did not run well, whether a
            // recovery follows or the exception is swallowed (no attempt left, a recovery pending).
            r.session.vendorKeyHangUnrecorded.set(false);

            // We can attempt a recovery or reset at this stage to try to start decoding again
            if (recoveryAttemptsLeft()) {
                // If the exception is non-recoverable or we already require a reset, perform a reset.
                // If we have no prior unrecoverable failure, we will try a restart instead.
                if (codecExc.isRecoverable()) {
                    if (promote(expected, MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE,
                            MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESTART)) {
                        r.restartReason = "CodecException";
                        LimeLog.info("Decoder requires restart for recoverable CodecException");
                        LimeLog.severe("Decoder recovery failed: " + e.getClass().getSimpleName() + ": " + e.getMessage());
                    } else if (promote(expected, MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_FLUSH,
                            MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESTART)) {
                        r.restartReason = "CodecException";
                        LimeLog.info("Decoder flush promoted to restart for recoverable CodecException");
                        LimeLog.severe("Decoder recovery failed: " + e.getClass().getSimpleName() + ": " + e.getMessage());
                    } else if (!checkExpectedRecoveryType(expected, true)) {
                        return false;
                    }
                } else {
                    if (promote(expected, MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE,
                            MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESET)) {
                        LimeLog.info("Decoder requires reset for non-recoverable CodecException");
                        LimeLog.severe("Decoder recovery failed: " + e.getClass().getSimpleName() + ": " + e.getMessage());
                    } else if (promote(expected, MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_FLUSH,
                            MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESET)) {
                        LimeLog.info("Decoder flush promoted to reset for non-recoverable CodecException");
                        LimeLog.severe("Decoder recovery failed: " + e.getClass().getSimpleName() + ": " + e.getMessage());
                    } else if (promote(expected, MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESTART,
                            MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESET)) {
                        LimeLog.info("Decoder restart promoted to reset for non-recoverable CodecException");
                        LimeLog.severe("Decoder recovery failed: " + e.getClass().getSimpleName() + ": " + e.getMessage());
                    } else if (!checkExpectedRecoveryType(expected, false)) {
                        return false;
                    }
                }

                // The recovery will take place when all threads reach doCodecRecoveryIfRequired().
                synchronized (participants) {
                    if (expected != generation || r.stopping) return false;
                    r.recoveryAfterFailure = true;
                }
                r.asyncMode.requestQuiesce();
                r.asyncMode.wakeInputWaiters();
                return false;
            }
        } else {
            // IllegalStateException was primarily used prior to the introduction of CodecException.
            // Recovery from this requires a full decoder reset.
            //
            // NB: CodecException is an IllegalStateException, so we must check for it first.
            // As above: not running well after the setup without vendor keys, recovered or not.
            r.session.vendorKeyHangUnrecorded.set(false);
            if (recoveryAttemptsLeft()) {
                if (promote(expected, MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE,
                        MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESET)) {
                    LimeLog.info("Decoder requires reset for IllegalStateException");
                    LimeLog.severe("Decoder recovery failed: " + e.getClass().getSimpleName() + ": " + e.getMessage());
                } else if (promote(expected, MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_FLUSH,
                        MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESET)) {
                    LimeLog.info("Decoder flush promoted to reset for IllegalStateException");
                    LimeLog.severe("Decoder recovery failed: " + e.getClass().getSimpleName() + ": " + e.getMessage());
                } else if (promote(expected, MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESTART,
                        MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESET)) {
                    LimeLog.info("Decoder restart promoted to reset for IllegalStateException");
                    LimeLog.severe("Decoder recovery failed: " + e.getClass().getSimpleName() + ": " + e.getMessage());
                } else if (!checkExpectedRecoveryType(expected, false)) {
                    return false;
                }

                synchronized (participants) {
                    if (expected != generation || r.stopping) return false;
                    r.recoveryAfterFailure = true;
                }
                r.asyncMode.requestQuiesce();
                r.asyncMode.wakeInputWaiters();
                return false;
            }
        }

        // Only throw if we're not in the middle of codec recovery
        if (r.codecRecoveryType.get() == MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE) {
            //
            // There seems to be a race condition with decoder/surface teardown causing some
            // decoders to throw IllegalStateExceptions even before 'stopping' is set.
            // To workaround this while allowing real exceptions to propagate, we will eat the
            // first exception. If we are still receiving exceptions 3 seconds later, we will
            // throw the original exception again.
            //
            // Read once: frames coming out on another thread may forgive it meanwhile.
            MediaCodecDecoderRenderer.RendererException pending = unresolvedInitialException();
            if (pending != null) {
                // This isn't the first time we've had an exception processing video
                if (SystemClock.uptimeMillis() - initialExceptionTimestamp >= EXCEPTION_REPORT_DELAY_MS) {
                    // It's been over 3 seconds and we're still getting exceptions: end the stream.
                    // Throwing crashed the app here, as the codec may be released by now.
                    Exception first = (Exception) pending.getCause();
                    r.telemetry.failDecoder(r.telemetry.decoderName() + " kept failing after " + r.codecRecoveryAttempts +
                            " recoveries (" + first + ")", first);
                }
            } else {
                // This is the first exception we've hit
                // The timestamp and frame count first: whoever sees the exception sees them too.
                initialExceptionTimestamp = SystemClock.uptimeMillis();
                initialExceptionFramesOut = r.numFramesOut;
                initialException = new MediaCodecDecoderRenderer.RendererException(r, e);
            }
        }

        // Not transient
        return false;
    }

    private boolean checkExpectedRecoveryType(long expected, boolean allowRestart) {
        synchronized (participants) {
            if (r.stopping || expected != generation) return false;
            int type = r.codecRecoveryType.get();
            if (type == MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESET ||
                    (allowRestart && type == MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESTART)) {
                return true;
            }
            throw new IllegalStateException("Unexpected codec recovery type: " + type);
        }
    }

    // The first exception, until the decoder puts out a frame after it: then the stream recovered,
    // and neither the hang check nor a later exception's 3 s rule should go by it.
    MediaCodecDecoderRenderer.RendererException unresolvedInitialException() {
        MediaCodecDecoderRenderer.RendererException pending = initialException;
        if (pending != null && r.numFramesOut != initialExceptionFramesOut) {
            initialException = null;
            return null;
        }
        return pending;
    }

    void resetForSetup() {
        lastStallFramesIn = r.numFramesIn;
        lastStallFramesOut = r.numFramesOut;
        outputStallSeconds = 0;
        resetOutputWatch();
    }

    // Called at setup or with the codec threads quiesced. A flush keeps the 1 Hz reset deadline.
    private void resetOutputWatch() {
        // The previous queue is gone, including after a reconnect with the same renderer.
        r.framePresenter.surfaceStamps.reset(r.streamStartMs < 0);
        lastEmptyPollOut = -1;
        outputsAtReset = r.numFramesOut;
        inputsAtReset = r.numFramesIn;
        r.decoderDepthBase = inputsAtReset - outputsAtReset;
        requestedAtOutput = -1;
        requestedAtMs = -1;
        littleProgressBetweenRequests = false;
        stallKeyframes.clear();
        firstStallKeyframe = null;
        clearStallIdrRequest();
    }

    // A sync renderer stuck in releaseOutputBuffer cannot tell us whether the codec is empty.
    // Only its first timed-out dequeue after an output needs to publish this observation.
    void onOutputPollTimeout() {
        lastEmptyPollOut = r.numFramesOut;
    }

    // Input thread, before submitting the next P-frame. Reuse its arrival timestamp.
    boolean consumeStallIdrRequest() {
        int out = r.numFramesOut;
        StallWindow window = pendingStallIdr.get() == null ? null : pendingStallIdr.getAndSet(null);
        boolean slow = window != null && window.outputs == out && window.inputs >= inputsAtReset;
        long nowMs = r.lastVideoFrameTimeMs;
        if (watchStartMs < 0 || out != watchStartOut || nowMs - previousInputMs > STALL_INPUT_GAP_MS) {
            watchStartOut = out;
            watchStartIn = r.numFramesIn;
            watchStartMs = nowMs;
        }
        previousInputMs = nowMs;
        long elapsedMs = nowMs - watchStartMs;
        if (!slow && (out == outputsAtReset || elapsedMs < STALL_MIN_MS ||
                r.numFramesIn - watchStartIn < STALL_MIN_INPUTS)) return false;
        // Keep the first two requests fast. If both yielded little playback (#483),
        // let the decoder refill before interrupting it again. The 1 Hz deadlines stand.
        if (!slow && littleProgressBetweenRequests && out - requestedAtOutput < STALL_MIN_INPUTS &&
                (elapsedMs < 2 * STALL_MIN_MS || r.numFramesIn - watchStartIn < STALL_REFILL_INPUTS)) {
            return false;
        }
        // A slow display can hold up the drain thread after the codec has returned
        // a picture. Leave the existing slow watchdog in charge of a stuck renderer.
        if (!slow && (r.asyncMode.isActive() ? r.asyncMode.hasPendingDecodedOutput() : lastEmptyPollOut != out)) {
            watchStartMs = -1;
            return false;
        }
        // Request only once until output resumes, even when the 1 Hz check fires too.
        if (out == requestedAtOutput || r.stopping || r.videoDecoder == null || r.hangResetPending ||
                (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0 ||
                r.codecRecoveryType.get() != MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE ||
                r.numFramesOut != out) return false;

        int progress = out - requestedAtOutput;
        littleProgressBetweenRequests = requestedAtOutput >= 0 && progress < STALL_MIN_INPUTS;
        requestedAtOutput = out;
        requestedAtMs = nowMs;
        int accepted = r.numFramesIn - (slow ? window.inputs : watchStartIn);
        String interval = slow ? STALL_IDR_SECONDS + " watchdog ticks" : elapsedMs + " ms";
        LimeLog.warning(r.telemetry.decoderName() + " accepted " + accepted + " frames with 0 outputs over " +
                interval + ", requesting IDR at frame " + r.lastFrameNumber +
                (littleProgressBetweenRequests ? ", outputs since previous request: " + progress : "") +
                ", " + r.framePresenter.surfaceStamps.onStall(r.nowNs(), false, r.streamFrameRateMilliHz));
        return true;
    }

    void clearStallIdrRequest() {
        watchStartMs = -1;
        if (pendingStallIdr.get() != null) {
            pendingStallIdr.set(null);
        }
    }

    boolean awaitingStallKeyframe() {
        return requestedAtMs >= 0;
    }

    void submittingKeyframe(long ptsUs, int frameNumber) {
        if (!awaitingStallKeyframe()) return;
        synchronized (this) {
            // Keep at most the history covered by the latency tracker.
            if (stallKeyframes.size() == FrameLatencyStats.MAX_PENDING) stallKeyframes.removeFirst();
            stallKeyframes.addLast(new StallKeyframe(ptsUs, requestedAtMs, frameNumber, r.numFramesIn));
            firstStallKeyframe = stallKeyframes.getFirst();
            requestedAtMs = -1;
        }
    }

    synchronized void inputRejected(long ptsUs) {
        StallKeyframe key = stallKeyframes.peekLast();
        if (key == null || key.ptsUs != ptsUs) return;
        stallKeyframes.removeLast();
        firstStallKeyframe = stallKeyframes.peekFirst();
        requestedAtMs = key.requestMs;
    }

    private synchronized StallKeyframe takeRecoveryThrough(long ptsUs, boolean knownInput) {
        if (!knownInput) {
            // Diagnostics may have expired while idle. Only a submitted repair is still known.
            for (StallKeyframe candidate : stallKeyframes) {
                if (candidate.ptsUs == ptsUs) {
                    knownInput = true;
                    break;
                }
            }
            if (!knownInput) return null;
        }
        StallKeyframe key = null;
        while (!stallKeyframes.isEmpty() && stallKeyframes.getFirst().ptsUs <= ptsUs) {
            key = stallKeyframes.removeFirst();
        }
        firstStallKeyframe = stallKeyframes.peekFirst();
        return key;
    }

    // Before counting this output. A codec can silently swallow even the requested IDR.
    // Accept a later timestamp only if it matches an actual queued picture. Ignore stale
    // callbacks and timestamps the codec invented, and keep everything behind the output.
    void noteOutput(long ptsUs) {
        StallKeyframe first = firstStallKeyframe;
        if (first == null || ptsUs < first.ptsUs) return;
        int inputsBefore = r.frameLatencyStats.discardStalledInputsBefore(ptsUs);
        StallKeyframe key = takeRecoveryThrough(ptsUs, inputsBefore >= 0);
        if (key == null) return;
        // Count through the picture that actually resumed playback. During an idle gap the
        // earlier timing records can expire, including the repair itself. Its exact timestamp
        // is the only safe fallback when the resumed picture is no longer in the history.
        if (inputsBefore < 0) inputsBefore = key.inputsBefore;
        int skipped = Math.max(0, inputsBefore - r.numFramesOut - r.decoderDepthBase);
        r.decoderDepthBase += skipped;
        String recovery = ptsUs == key.ptsUs ? "returned the recovery IDR at frame " :
                "resumed on a later picture after the recovery IDR at frame ";
        LimeLog.info("Decoder " + recovery + key.frameNumber + " after " +
                (SystemClock.uptimeMillis() - key.requestMs) + " ms, " + skipped + " older inputs without output");
    }

    void onOutputProgressTick() {
        long observed = generation;
        if (r.stopping || (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0 || r.videoDecoder == null
                || !r.takesPictures()) {
            outputStallSeconds = 0;
            pendingStallIdr.set(null);
            lastStallFramesIn = r.numFramesIn;
            lastStallFramesOut = r.numFramesOut;
            return;
        }
        int resetIn = inputsAtReset;
        int framesIn = r.numFramesIn;
        int framesOut = r.numFramesOut;
        int deltaIn = framesIn - Math.max(lastStallFramesIn, resetIn);
        int deltaOut = framesOut - lastStallFramesOut;
        lastStallFramesIn = framesIn;
        lastStallFramesOut = framesOut;

        if (deltaOut > 0 || deltaIn <= 0) {
            outputStallSeconds = 0;
            pendingStallIdr.set(null);
            return;
        }
        if (r.codecRecoveryType.get() != MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE || r.hangResetPending) {
            return;
        }
        // A clean flush starts a new observation. A watchdog flush at tick four
        // must still reach the reset deadline if the new queue stays silent.
        if (outputStallSeconds < STALL_FLUSH_SECONDS && slowStartIn < resetIn) {
            outputStallSeconds = 0;
        }
        if (outputStallSeconds == 0) {
            slowStartIn = framesIn - deltaIn;
        }
        outputStallSeconds++;
        if (outputStallSeconds == STALL_IDR_SECONDS) {
            pendingStallIdr.set(new StallWindow(slowStartIn, framesOut));
        } else if (outputStallSeconds == STALL_FLUSH_SECONDS) {
            LimeLog.warning(r.telemetry.decoderName() + " produced 0 outputs over " +
                    outputStallSeconds + " s; flushing decoder");
            if (promote(observed, MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE,
                    MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_FLUSH)) {
                r.asyncMode.requestQuiesce();
                r.asyncMode.wakeInputWaiters();
            }
        } else if (outputStallSeconds >= STALL_RESET_SECONDS) {
            outputStallSeconds = 0;
            pendingStallIdr.set(null);
            int stallMs = STALL_RESET_SECONDS * 1000;
            if (!resetHungDecoder(stallMs, true, observed, framesOut)) {
                String reason = r.telemetry.markDecoderFailed(r.telemetry.decoderName() + " produced no output for " +
                        stallMs + " ms" + (r.framesOutAtHangReset != framesOut ? "" : hangResetWithoutKeys ?
                                ", also after its setup without " + droppedKind() : ", also after a reset"));
                if (reason != null) {
                    r.telemetry.reportDecoderFailure(reason, new MediaCodecDecoderRenderer.DecoderHungException(stallMs));
                }
            }
        }
    }

    boolean resetHungDecoder(int deltaMs) {
        LimeLog.warning("Decoder input timeout after " + deltaMs + " ms, " +
                r.framePresenter.surfaceStamps.onStall(r.nowNs(), true, r.streamFrameRateMilliHz));
        return resetHungDecoder(deltaMs, false);
    }

    /**
     * The low-latency keys the configured decoder was asked for: the vendor's, and Android's own flag. A hang
     * may come from either (nightjar#243: AV1 on an Amlogic box).
     */
    private List<String> askedLowLatencyKeys() {
        List<String> keys = new ArrayList<>(r.lowLatencyKeysVendor);
        if (r.session.lowLatencyKeysApplied.contains(VendorKeyHangs.ANDROID_FLAG)) keys.add(0, VendorKeyHangs.ANDROID_FLAG);
        return keys;
    }

    /** What the log calls the keys the configured decoder goes without after a hang. */
    String droppedKind() {
        MediaCodecDecoderRenderer.HungKeys hung = r.session.hungKeysOfConfigured();
        return hung == null ? "vendor low-latency keys" : hung.kind();
    }

    boolean resetHungDecoder(int deltaMs, boolean outputStall) {
        return resetHungDecoder(deltaMs, outputStall, generation, r.numFramesOut);
    }

    private boolean resetHungDecoder(int deltaMs, boolean outputStall, long observed, int framesOut) {
        String decoder = r.session.lowLatencyKeysDecoder;
        MediaCodecDecoderRenderer.HungKeys earlier = decoder == null ? null : r.hungKeys.get(decoder);
        // The vendor keys are the likelier cause and go first, but AV1 loses Android's flag with them (nightjar#243).
        boolean vendorKeysFirst = earlier == null && !r.lowLatencyKeysVendor.isEmpty() && !r.session.streamsAv1();
        List<String> askedKeys = vendorKeysFirst ? new ArrayList<>(r.lowLatencyKeysVendor) : askedLowLatencyKeys();
        // Set up without its vendor keys before, in this stream or an earlier one, it still had Android's flag to lose.
        boolean nothingLeft = earlier != null && (earlier.withAndroidFlag() || askedKeys.isEmpty());
        int decision = NightjarPolicyJni.decoderRecoveryOp(2, !askedKeys.isEmpty(), decoder != null,
                nothingLeft, r.codecRecoveryAttempts, framesOut, framesOutAtLastRecovery,
                r.framesOutAtHangReset, SystemClock.uptimeMillis(), uptimeAtLastRecoveryMs, uptimeAtHangResetMs);
        int action = decision & 3;
        boolean dvFallback = action == 0 && r.dolbyVisionActive && !r.dolbyVisionFailed;
        boolean withoutKeys = action == 2;
        boolean afterReset = r.framesOutAtHangReset >= 0;
        final int watchdog;
        // A recovery can start or even finish while the latency tick evaluates the stall.
        // Commit only for the queue we observed. Never take the vendor lock on this thread.
        synchronized (participants) {
            if (r.stopping || observed != generation ||
                    r.codecRecoveryType.get() != MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE ||
                    (outputStall && framesOut != r.numFramesOut)) return true;
            // Do not record a key change that failed to restore output.
            r.session.vendorKeyHangUnrecorded.set(false);
            if ((decision & 4) != 0) r.codecRecoveryAttempts = 0;
            if (action == 0 && !dvFallback) {
                // Reserve terminal failure before releasing the lock to notify the listener.
                if (outputStall) stop();
                return false;
            }
            if (dvFallback) {
                r.dolbyVisionFailed = true;
                r.framesOutAtHangReset = -1;
                r.restartWithoutVendorKeys = false;
                hangResetWithoutKeys = false;
                r.codecRecoveryAttempts = 0;
            } else {
                r.framesOutAtHangReset = r.numFramesOut;
                uptimeAtHangResetMs = SystemClock.uptimeMillis();
                hangResetWithoutKeys = withoutKeys;
                if (withoutKeys) {
                    if (earlier != null) {
                        for (String key : earlier.keys) if (!askedKeys.contains(key)) askedKeys.add(key);
                    }
                    r.hungKeys.put(decoder, new MediaCodecDecoderRenderer.HungKeys(askedKeys, false));
                    r.restartWithoutVendorKeys = true;
                }
            }
            r.recoveryAfterFailure = true;
            watchdog = ++r.hangResetGeneration;
            r.hangResetPending = true;
            r.codecRecoveryType.set(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESET);
        }
        r.asyncMode.requestQuiesce();
        r.asyncMode.wakeInputWaiters();
        if ((decision & 4) != 0) {
            LimeLog.info("Codec recovery attempts refilled after " + (framesOut - framesOutAtLastRecovery) + " frames since the last");
        }
        String hangVerb = outputStall ? "produced no output" : "took no input";
        if (dvFallback) {
            LimeLog.warning(r.telemetry.decoderName() + " " + hangVerb + " for " + deltaMs +
                    " ms; falling back to " + r.codecSelector.dolbyVisionBaseCodec() + " base layer");
        } else if (withoutKeys) {
            LimeLog.warning(r.telemetry.decoderName() + " " + hangVerb + " for " + deltaMs + " ms with its " +
                    MediaCodecDecoderRenderer.HungKeys.kind(askedKeys) +
                    (afterReset ? ", again after a reset" : "") + "; setting it up again without them: " +
                    MediaCodecTelemetry.describeKeys(askedKeys));
        } else {
            LimeLog.warning(r.telemetry.decoderName() + " " + hangVerb + " for " + deltaMs + " ms; resetting it");
        }
        String recovery = dvFallback ? "its fallback to " + r.codecSelector.dolbyVisionBaseCodec() :
                withoutKeys ? "its setup without " + MediaCodecDecoderRenderer.HungKeys.kind(askedKeys) : "its reset";
        watchRecovery(watchdog, r.telemetry.decoderName() + " " + hangVerb + " for " + deltaMs +
                " ms, and " + recovery, deltaMs);
        return true;
    }

    private boolean recovering(int generation) {
        return !r.stopping && r.hangResetGeneration == generation &&
                r.codecRecoveryType.get() != MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE;
    }

    private void watchRecovery(int generation, String operation, long deltaMs) {
        long timeoutMs = r.hangResetTimeoutMs;
        Thread watchdog = new Thread(() -> {
            long deadlineNs = System.nanoTime() + timeoutMs * 1_000_000L;
            try {
                for (long left = timeoutMs; left > 0 && recovering(generation);
                     left = (deadlineNs - System.nanoTime()) / 1_000_000L) {
                    Thread.sleep(Math.min(left, 100));
                }
            } catch (InterruptedException e) {
                return;
            }
            if (!recovering(generation)) return;
            // The reset may hang inside MediaCodec holding codecRecoveryMonitor: end the stream without it.
            String reason = r.telemetry.markDecoderFailed(operation + " did not finish within " + timeoutMs + " ms");
            if (reason != null) {
                r.telemetry.reportDecoderFailure(reason, new MediaCodecDecoderRenderer.DecoderHungException(deltaMs));
            }
        }, "Decoder reset watchdog");
        watchdog.setDaemon(true);
        watchdog.start();
    }

    // Whether the decoder ran well since its last hang reset: CR_REFILL_FRAMES frames over CR_REFILL_MS,
    // the measure that refills the recovery attempts.
    private boolean ranWellSinceHangReset() {
        return NightjarPolicyJni.decoderRecoveryOp(1, false, false, false, 0,
                r.numFramesOut, 0, r.framesOutAtHangReset, SystemClock.uptimeMillis(), 0, uptimeAtHangResetMs) != 0;
    }

    void recordVendorKeyHang() {
        String decoder = r.session.lowLatencyKeysDecoder;
        MediaCodecDecoderRenderer.HungKeys hung = decoder == null ? null : r.hungKeys.get(decoder);
        long waitSinceMs = r.inputWaitSinceMs;
        if (!r.session.vendorKeyHangUnrecorded.get() || hung == null || hung.earlierStream || r.stopping || r.hangResetPending ||
                (waitSinceMs >= 0 && SystemClock.uptimeMillis() - waitSinceMs >= RECORD_INPUT_WAIT_MS) ||
                !ranWellSinceHangReset() || !r.session.vendorKeyHangUnrecorded.compareAndSet(true, false)) {
            return;
        }
        VendorKeyHangs.record(r.context, decoder, hung.keys);
        LimeLog.warning(r.telemetry.decoderName() + " ran well without the " + hung.kind() + " it hung with (" +
                MediaCodecTelemetry.describeKeys(hung.keys) + "); the next streams start it without them until a system update");
    }

    // The recovery attempts are refilled once the decoder put out CR_REFILL_FRAMES frames over at
    // least CR_REFILL_MS since the last recovery: only failures close together use them up.
    boolean recoveryAttemptsLeft() {
        int res = NightjarPolicyJni.decoderRecoveryOp(0, false, false, false, r.codecRecoveryAttempts,
                r.numFramesOut, framesOutAtLastRecovery, 0, SystemClock.uptimeMillis(), uptimeAtLastRecoveryMs, 0);
        if ((res & 2) != 0) {
            LimeLog.info("Codec recovery attempts refilled after " + (r.numFramesOut - framesOutAtLastRecovery) + " frames since the last");
            r.codecRecoveryAttempts = 0;
        }
        return (res & 1) != 0;
    }
}
