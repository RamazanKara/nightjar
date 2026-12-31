package com.limelight.binding.video;

import java.io.IOException;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicLong;

import android.app.ActivityManager;
import android.content.Context;
import android.media.MediaFormat;
import android.os.Build;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Process;
import android.os.SystemClock;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.nvstream.av.video.HostTimingReport;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.utils.ProblemReport;

/**
 * Manages latency CSV capture, stream health sampling, decoder diagnostics,
 * statistics window flips, and failure reporting for {@link MediaCodecDecoderRenderer}.
 */
final class MediaCodecTelemetry {
    LatencyRecording recording;
    /** A picture of so many packets that its own length says how fast the network brings it. */
    static final int LARGE_PICTURE_BYTES = 48 * 1024;

    private final MediaCodecDecoderRenderer r;

    // Guards decoderFailure; never held while waiting for codecRecoveryMonitor
    private final Object decoderFailureLock = new Object();
    volatile boolean decoderFailedWithVulkan;

    VideoStats lastWindowVideoStats;
    volatile VideoStatsFps overlayFps;

    // Retained by the problem report after shutdown. Never capture the renderer or Activity.
    static final class InputPressure {
        final AtomicLong misses = new AtomicLong();
        final AtomicLong missMs = new AtomicLong();
        final AtomicLong fetchMs = new AtomicLong();
        final AtomicLong copies = new AtomicLong();

        String summary() {
            return "Decoder input: receive misses=" + misses.get()
                    + ", receive miss ms=" + missMs.get() + ", buffer fetch ms=" + fetchMs.get()
                    + ", handoff copies=" + copies.get();
        }
    }

    final InputPressure inputPressure = new InputPressure();
    final InputStallLine inputStalls = new InputStallLine();
    volatile int keyframesReceived;
    volatile int largestKeyframeBytes;
    volatile int inputBufferBytes;
    volatile float networkFrameLossPercent;
    // The loss the controllers, Stream Doctor and the overlay's dot go by, -1 while too few frames came.
    volatile float judgedFrameLossPercent;
    volatile float judgedPyroWaveLossPercent;
    final LossWindow lossWindow = new LossWindow();
    final LossWindow pyroWaveLossWindow = new LossWindow();
    // Seconds in a row that found frames received and none shown.
    int unshownTicks;
    // The stream's health as nightjar_policy::overlay::health judged it last, for the overlay's dot and the Control Center.
    volatile PerformanceOverlay.Health health = PerformanceOverlay.Health.UNKNOWN;
    final AtomicLong receivedVideoBytes = new AtomicLong();
    private long bitrateWindowStartNs;
    private long bitrateWindowStartBytes;
    volatile float receivedVideoMbps = -1;
    // Every video and audio datagram received, FEC parity included, over the same window.
    private long wireWindowStartBytes = -1;
    volatile float wireMbps = -1;
    private final long[] audioStatsBuf = new long[MoonBridge.AUDIO_STATS_FIELDS];
    private long audioWindowStartBytes = -1;
    volatile int audioCodec;
    volatile int audioChannels;
    volatile int audioSampleRateHz;
    volatile int audioBitDepth;
    volatile int audioBitrateKbps;

    float pyroWaveLossTotal;
    int pyroWaveLossSamples;
    float pyroWaveQueueDelayTotal;
    int pyroWaveQueueSamples;
    int pyroWaveSkippedFrames;
    int pyroWaveDecodedFrames;
    volatile float pyroWaveSkippedPercent = -1;
    volatile float pyroWaveLossPercent = -1;
    volatile float pyroWaveQueueDelayMs = -1;
    final QueueDelayTracker queueDelay = new QueueDelayTracker();
    volatile long lateFramesClockOffsetUs;
    private volatile float queueDelayMs = -1;
    private volatile float decodeTimeMs = -1;
    volatile float shownDecodeTimeMs = -1;
    volatile float shownHostProcessingMs = -1;
    final PyroWaveSubmissionTiming pyroWaveSubmissionTiming = new PyroWaveSubmissionTiming();
    ThermalMonitor thermalMonitor;
    PowerMonitor powerMonitor;
    private volatile boolean clocksEasedByHeat;
    private volatile long videoReceiveBuffer = -1;

    private HandlerThread latencyThread;
    private HandlerThread renderCallbackThread;
    private boolean latencyCsvFailed;
    private volatile Boolean latencyCsvDebugSwitch;
    final AtomicBoolean phaseFlushQueued = new AtomicBoolean();
    final Runnable flushPhaseLockReport = new Runnable() {
        @Override
        public void run() {
            phaseFlushQueued.set(false);
            if (!r.stopping) MoonBridge.flushPhaseLockReport();
        }
    };
    volatile String latencyOverlay = "";
    volatile double[][] latencySummary = new double[10][5];
    /** The same stages over the last two seconds, for the Statistics lines and the custom HUD. */
    volatile double[][] recentLatencySummary = new double[10][4];
    volatile String decoderDiagnostics = "";
    volatile String phaseLockOff;

    MediaCodecTelemetry(MediaCodecDecoderRenderer renderer) {
        this.r = renderer;
    }

    /**
     * The CSV goes to flash every second only while somebody asks for it, with the overlay on Debug or with
     * {@code debug.nightjar.latency_csv}. Every other stream keeps its last frames in {@link FrameLatencyStats}'s
     * bounded in-memory ring and writes once at its end.
     */
    boolean liveLatencyCsvEnabled() {
        if (r.prefs.enablePerfOverlay && r.perfListener != null && r.perfListener.isDebugOverlay()) {
            return true;
        }
        Boolean cached = latencyCsvDebugSwitch;
        if (cached == null) {
            cached = MediaCodecHelper.debugSwitch("latency_csv", false);
            latencyCsvDebugSwitch = cached;
        }
        return cached;
    }

    private void ensureLatencyCsvOpen(boolean resetPrev) {
        if (recording.writer != null || latencyCsvFailed) return;
        try {
            recording.open(resetPrev);
            // Ring evictions that happened while live CSV capture was disabled are not backlog loss.
            r.frameLatencyStats.resetCsvRowsLost();
        } catch (IOException e) {
            LimeLog.warning("Unable to open latency CSV: " + e);
            latencyCsvFailed = true;
            recording.close();
        }
    }

    void runLatencyTick(Runnable self) {
        long nowNs = System.nanoTime();
        long bytes = receivedVideoBytes.get();
        long wireBytes = MoonBridge.getWireBytesReceived();
        boolean hasAudioStats = MoonBridge.getAudioStreamStats(audioStatsBuf);
        if (bitrateWindowStartNs != 0) {
            long elapsedNs = nowNs - bitrateWindowStartNs;
            receivedVideoMbps = PerformanceOverlay.videoMbps(bytes - bitrateWindowStartBytes, elapsedNs);
            wireMbps = wireWindowStartBytes >= 0 && wireBytes >= wireWindowStartBytes
                    ? PerformanceOverlay.videoMbps(wireBytes - wireWindowStartBytes, elapsedNs) : -1;
            if (hasAudioStats) {
                long audioBytes = audioStatsBuf[MoonBridge.AUDIO_STAT_WIRE_BYTES];
                if (audioWindowStartBytes >= 0 && audioBytes >= audioWindowStartBytes && elapsedNs > 0) {
                    audioBitrateKbps = (int) Math.round(
                            (audioBytes - audioWindowStartBytes) * 8.0 / (elapsedNs / 1_000_000.0));
                }
                audioWindowStartBytes = audioBytes;
            }
        } else if (hasAudioStats) {
            audioWindowStartBytes = audioStatsBuf[MoonBridge.AUDIO_STAT_WIRE_BYTES];
        }
        if (hasAudioStats) {
            audioCodec = (int) audioStatsBuf[MoonBridge.AUDIO_STAT_CODEC];
            audioChannels = (int) audioStatsBuf[MoonBridge.AUDIO_STAT_CHANNELS];
            audioSampleRateHz = (int) audioStatsBuf[MoonBridge.AUDIO_STAT_SAMPLE_RATE];
            audioBitDepth = (int) audioStatsBuf[MoonBridge.AUDIO_STAT_BIT_DEPTH];
        }
        bitrateWindowStartNs = nowNs;
        bitrateWindowStartBytes = bytes;
        wireWindowStartBytes = wireBytes;
        noteVideoReceiveBuffer(MoonBridge.getVideoReceiveBufferInfo());
        r.thermalLevel = thermalMonitor.level();
        r.hottestThermalLevel = Math.max(r.hottestThermalLevel, r.thermalLevel);
        if (powerMonitor != null) powerMonitor.tick(thermalMonitor.throttled(), r.thermalLevel,
                r.prefs.thermalProtection, r.prefs.enablePerfOverlay);
        if ((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) {
            boolean resting = r.pyroWaveRenderer.restClocks(r.restingForHeat());
            if (resting != clocksEasedByHeat) {
                clocksEasedByHeat = resting;
                updateDecoderDiagnostics();
            }
        }
        r.pyroWaveRenderer.pollRenderedFrames(r.frameLatencyStats);
        if ((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) {
            r.colorLut.pollPyroWaveStatus(r.pyroWaveRenderer);
            r.vulkanHelper.pollFrameGeneration(r.pyroWaveRenderer::takeFrameGen, r.pyroWaveRenderer::setFrameGenPaused);
        }
        r.vulkanHelper.pollVulkan();
        r.recovery.recordVendorKeyHang();
        r.recovery.onOutputProgressTick();
        r.vulkanHelper.logScanoutLatency(System.nanoTime());
        String displayQueueEvent = r.framePresenter.displayQueue.takeEvent();
        if (displayQueueEvent != null) LimeLog.info(displayQueueEvent);
        r.frameLatencyStats.expire(System.nanoTime());
        updateLatencyCsvAndOverlay();
        r.latencyHandler.postDelayed(self, 1000);
    }

    void updateLatencyCsvAndOverlay() {
        boolean liveCsv = liveLatencyCsvEnabled();
        if (liveCsv) {
            ensureLatencyCsvOpen(true);
            flushLatencyCsv();
            r.frameLatencyStats.setLiveCsvCaptureEnabled(true);
        } else {
            r.frameLatencyStats.setLiveCsvCaptureEnabled(false);
        }
        MediaCodecOverlayReport.judgeHealth(r);
        // The overlay can be toggled mid-stream; present intervals are recorded only while it shows.
        r.frameLatencyStats.setPresentJitterEnabled(r.prefs.enablePerfOverlay);
        if (r.prefs.enablePerfOverlay) {
            latencySummary = r.frameLatencyStats.summarizeWithMedian();
            recentLatencySummary = r.frameLatencyStats.summarizeForStatistics(System.nanoTime());
            StringBuilder text = new StringBuilder(formatLatencyOverlay(r.context, latencySummary, shownDecodeTimeMs,
                    (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0));
            if (liveCsv && recording.writer == null) {
                text.append('\n').append(r.context.getString(R.string.latency_csv_failed));
            } else if (r.frameLatencyStats.getCsvRowsLost() != 0) {
                text.append('\n').append(r.context.getString(R.string.latency_csv_lost, r.frameLatencyStats.getCsvRowsLost()));
            }
            latencyOverlay = text.toString();
            MediaCodecOverlayReport.updatePerformanceOverlay(r);
        }
    }

    void startLatencyThread() {
        latencyCsvDebugSwitch = MediaCodecHelper.debugSwitch("latency_csv", false);
        r.frameLatencyStats.setLiveCsvCaptureEnabled(liveLatencyCsvEnabled());
        // Dedicated lightweight thread for OnFrameRenderedListener so 1 Hz flash CSV I/O and
        // summary sorting on Video - Latency never delay frame-rendered callbacks or inflate in-flight count.
        renderCallbackThread = new HandlerThread("Video - FrameRendered", Process.THREAD_PRIORITY_DISPLAY);
        renderCallbackThread.start();
        r.renderCallbackHandler = new Handler(renderCallbackThread.getLooper());
        // Default, not background: the decode thread shares the timing lock with this one.
        latencyThread = new HandlerThread("Video - Latency", Process.THREAD_PRIORITY_DEFAULT);
        latencyThread.start();
        r.latencyHandler = new Handler(latencyThread.getLooper());
        r.latencyHandler.post(new Runnable() {
            @Override
            public void run() {
                if (liveLatencyCsvEnabled()) {
                    ensureLatencyCsvOpen(true);
                }
                r.updateLatencyStats.run();
            }
        });
    }

    void stopLatencyThread() {
        boolean interrupted = false;
        if (renderCallbackThread != null) {
            renderCallbackThread.quitSafely();
            while (renderCallbackThread.isAlive()) {
                try {
                    renderCallbackThread.join();
                } catch (InterruptedException e) {
                    interrupted = true;
                }
            }
            r.renderCallbackHandler = null;
            renderCallbackThread = null;
        }
        if (r.latencyHandler != null) {
            r.latencyHandler.removeCallbacks(flushPhaseLockReport);
            phaseFlushQueued.set(false);
            r.latencyHandler.post(new Runnable() {
                @Override
                public void run() {
                    r.latencyHandler.removeCallbacks(r.updateLatencyStats);
                    r.frameLatencyStats.discardPending("stream_ended");
                    r.writtenTimes.stop();
                    finishRecording();
                    latencyThread.quitSafely();
                }
            });
            while (latencyThread.isAlive()) {
                try {
                    latencyThread.join();
                } catch (InterruptedException e) {
                    interrupted = true;
                }
            }
            r.latencyHandler = null;
            latencyThread = null;
        }
        if (interrupted) {
            Thread.currentThread().interrupt();
        }
    }

    void finishRecording() {
        LatencyRecording ended = recording;
        recording = new LatencyRecording(r.context);
        boolean rows = r.frameLatencyStats.hasCompletedFrames() && !latencyCsvFailed;
        latencyCsvFailed = false;
        if (ended.writer == null && !rows) return;
        if (ended.writer == null) r.frameLatencyStats.resetCsvRowsLost();
        ended.finish(rows ? r.frameLatencyStats.takeFinalCsv(r.hostFrameClock::clockOffset) : null);
    }

    void flushLatencyCsv() {
        recording.flush(r.frameLatencyStats.hasCompletedFrames(),
                writer -> r.frameLatencyStats.writeCsv(writer, r.hostFrameClock::clockOffset));
    }

    void failDecoder(String reason, Exception cause) {
        synchronized (r.codecRecoveryMonitor) {
            reason = markDecoderFailed(reason);
            if (reason == null) return;
        }
        reportDecoderFailure(reason, cause);
    }

    String markDecoderFailed(String reason) {
        synchronized (decoderFailureLock) {
            if (r.decoderFailure != null) return null;
            ActivityManager.MemoryInfo memory = lowMemory();
            if (memory != null) {
                reason += "; this device is low on memory (" + memory.availMem / (1024 * 1024) + " MB free)";
            }
            r.decoderFailure = reason;
            decoderFailedWithVulkan = r.vulkanRenderer != null;
            r.recovery.stop();
            return reason;
        }
    }

    void reportDecoderFailure(String reason, Exception cause) {
        LimeLog.severe("Decoder failed, ending the stream: " + reason);
        if (r.crashListener != null) {
            r.crashListener.notifyCrash(new MediaCodecDecoderRenderer.RendererException(r,
                    cause != null ? cause : new IllegalStateException(reason)));
        }
        MoonBridge.bridgeClConnectionTerminated(MoonBridge.CLIENT_ERROR_DECODER);
    }

    private ActivityManager.MemoryInfo lowMemory() {
        ActivityManager am = r.context != null ? (ActivityManager) r.context.getSystemService(Context.ACTIVITY_SERVICE) : null;
        if (am == null) return null;
        ActivityManager.MemoryInfo memory = new ActivityManager.MemoryInfo();
        am.getMemoryInfo(memory);
        return memory.lowMemory ? memory : null;
    }

    String decoderName() {
        String name = r.activeDecoderName;
        return name != null ? name : "The decoder";
    }

    void onHostTiming(HostTimingReport report) {
        r.frameLatencyStats.onHostTiming(report, System.nanoTime());
        for (int i = 0; i < report.size(); i++) {
            HostTimingReport.Record record = report.get(i);
            r.lateFrames.report(record.frame, record.hostUs, record.sendUs);
        }
    }

    static String formatLatencyOverlay(Context context, double[][] summary, float decodeAverageMs, boolean pyroWave) {
        boolean hostReports = summary.length > FrameLatencyStats.HOST_SENT_STAGE && summary[FrameLatencyStats.HOST_SENT_STAGE][0] > 0;
        int[] labels = { R.string.latency_receive_render, R.string.latency_queue_wait,
                pyroWave ? R.string.latency_pyrowave_completed_decode : R.string.latency_input_output, R.string.latency_output_render,
                R.string.latency_host_processing, R.string.latency_host_processing_send };
        int[] stages = {3, 0, 1, 2, 4, FrameLatencyStats.HOST_SENT_STAGE};
        StringBuilder text = new StringBuilder(context.getString(R.string.latency_header, FrameLatencyStats.WINDOW_SIZE));
        for (int line = 0; line < labels.length; line++) {
            int stage = stages[line];
            if (stage == FrameLatencyStats.HOST_SENT_STAGE && !hostReports) {
                continue;
            }
            if (stage == 4) {
                text.append("\n\n").append(context.getString(R.string.overlay_host));
            }
            text.append('\n').append(context.getString(labels[line])).append(": ");
            if (summary[stage][0] == 0) {
                text.append(context.getString(R.string.latency_unavailable));
            } else {
                double average = stage == 1 && !pyroWave && decodeAverageMs >= 0 ? decodeAverageMs : summary[stage][1];
                text.append(context.getString(R.string.latency_values, average,
                        summary[stage][4], summary[stage][2], (int) summary[stage][0]));
            }
        }
        if (summary.length > 7 && summary[5][0] > 0 && summary[6][0] > 0 && summary[7][0] > 0) {
            text.append('\n').append(context.getString(R.string.latency_host_split,
                    summary[5][1], summary[6][1], summary[7][1]));
        }
        return text.toString();
    }

    float getPyroWaveQueueDelayMs() { return pyroWaveQueueDelayMs; }
    float getDecodeTimeMs() { return decodeTimeMs; }
    float getQueueDelayMs() { return queueDelayMs; }

    // Large pictures' bytes and time on the way, first packet to last, since the stream started. Written by the thread
    // that takes the pictures, read once a second.
    private volatile long largeBytes, largeUs;
    // The device reports when pictures reach the screen. It stays so for the stream: one way of measuring at a time.
    private boolean measuresScreen;

    /** A complete picture, from its first packet to its last. Only one of many packets says how fast the way is. */
    void onCompletePicture(int bytes, long receiveTimeUs, long enqueueTimeUs) {
        if (bytes < LARGE_PICTURE_BYTES || receiveTimeUs <= 0 || enqueueTimeUs <= receiveTimeUs) return;
        largeBytes += bytes;
        largeUs += enqueueTimeUs - receiveTimeUs;
    }

    private com.limelight.utils.StreamHealth.Pictures pictures(double[][] timing, float shownFps) {
        if (timing[FrameLatencyStats.SCREEN_STAGE][0] > 0) measuresScreen = true;
        else if (shownFps < 0) measuresScreen = false;
        return new com.limelight.utils.StreamHealth.Pictures(shownMs(timing, measuresScreen), measuresScreen,
                largeBytes, largeUs, thermalMonitor != null);
    }

    /** A picture's usual time from complete to the screen, or to the hand-off; -1 when a part of it is not known. */
    static float shownMs(double[][] timing, boolean onScreen) {
        int[] parts = onScreen ? new int[] {0, 1, FrameLatencyStats.SCREEN_STAGE} : new int[] {3};
        double total = 0;
        for (int stage : parts) {
            if (timing[stage][0] <= 0) return -1;
            total += timing[stage][1];
        }
        return (float) total;
    }

    // The full input queue's drops up to the last health sample. Only the sampler reads and writes it.
    private long sampledQueueDrops;

    /**
     * What a picture cost at the decoder. When its input queue ran full and dropped pictures, the wait in front of it
     * counts too: the decoder's own time stays short while it takes fewer pictures than the stream brings.
     */
    static float decoderMs(float ownMs, double[] wait, boolean queueDropped) {
        return queueDropped && ownMs >= 0 && wait[0] > 0 ? ownMs + (float) wait[1] : ownMs;
    }

    com.limelight.utils.StreamHealth.Sample healthSample(long nowMs, int fps, float jitterMs) {
        r.vulkanHelper.drainVulkanPresentReports(r.vulkanRenderer);
        long nowNs = System.nanoTime();
        double[][] timing = r.frameLatencyStats.summarizeRecent(nowNs, 2_000_000_000L);
        float[] rates = r.frameLatencyStats.getFrameRates(nowNs);
        boolean hostReports = timing[FrameLatencyStats.HOST_SENT_STAGE][0] > 0;
        int hostStage = hostReports ? FrameLatencyStats.HOST_SENT_STAGE : 4;
        float hostP95Ms = timing[hostStage][0] > 0 ? (float) timing[hostStage][2] : -1;
        SubmitHandoff<?> handoff = r.submitHandoff;
        long queueDrops = handoff == null ? 0 : handoff.drops();
        float decoderMs = decoderMs(r.getDecodeTimeMs(), timing[0], queueDrops > sampledQueueDrops);
        sampledQueueDrops = queueDrops;
        return new com.limelight.utils.StreamHealth.Sample(nowMs, r.hasRecentVideoFrames(nowMs), fps,
                (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0 ? r.getPyroWaveLossPercent() : r.getNetworkFrameLossPercent(),
                jitterMs, decoderMs, hostP95Ms,
                timing[2][0] > 0 ? (float) timing[2][2] : -1, rates[0], rates[1], rates[2], r.getThermalLevel(),
                hostReports, r.lateFrames.tick(lateFramesNowUs(nowNs)),
                timing[FrameLatencyStats.SCREEN_STAGE][0] > 0 ? (float) timing[FrameLatencyStats.SCREEN_STAGE][2] : -1,
                pictures(timing, rates[FrameLatencyStats.PRESENTED_STAGE]), r.lateFrames.channelScan());
    }

    void skipHealthSample() {
        r.lateFrames.tick(lateFramesNowUs(System.nanoTime()));
    }

    private long lateFramesNowUs(long nowNs) {
        return nowNs / 1000 + lateFramesClockOffsetUs;
    }

    void noteVideoReceiveBuffer(long info) {
        if (info == -1 || info == videoReceiveBuffer) return;
        videoReceiveBuffer = info;
        LimeLog.info("Video receive buffer: the system granted " + (info & 0xffffffffL) / 1024 +
                " KiB of the " + (info >>> 32) / 1024 + " KiB asked");
    }

    String receiveBufferStats() {
        long info = videoReceiveBuffer;
        return info == -1 ? "receive buffer unknown" :
                "receive buffer granted " + (info & 0xffffffffL) / 1024 + " of " + (info >>> 32) / 1024 + " KiB";
    }

    String thermalStats() {
        float headroom = thermalMonitor.headroom();
        int state = thermalState(r.thermalLevel, r.heatHoldsBitrate, r.heatEasesLoad || clocksEasedByHeat);
        String battery = batteryLine();
        return r.context.getString(R.string.perf_overlay_thermal, r.context.getString(state)) +
                (headroom >= 0 ? String.format(Locale.US, " (%.2f)", headroom) : "") +
                (battery == null ? "" : "\n" + battery);
    }

    /** "Phone heat: hot, easing load" while the device is warm or hot, else null. */
    String heatLine() {
        return r.thermalLevel == ThermalMonitor.NORMAL ? null : r.context.getString(R.string.perf_overlay_thermal,
                r.context.getString(thermalState(r.thermalLevel, r.heatHoldsBitrate, r.heatEasesLoad || clocksEasedByHeat)));
    }

    /** What the stream takes from the battery, or null. */
    String batteryLine() {
        return powerMonitor == null ? null : powerMonitor.line();
    }

    static int thermalState(int level, boolean holdsBitrate, boolean easesLoad) {
        int normalized = level == ThermalMonitor.HOT ? 2 : (level == ThermalMonitor.WARM ? 1 : 0);
        switch (NightjarPolicyJni.videoThermalState(normalized, holdsBitrate, easesLoad)) {
            case NightjarPolicyJni.THERMAL_STATE_HOT_EASING: return R.string.perf_overlay_thermal_hot_easing;
            case NightjarPolicyJni.THERMAL_STATE_HOT: return R.string.perf_overlay_thermal_hot;
            case NightjarPolicyJni.THERMAL_STATE_WARM_HOLDING: return R.string.perf_overlay_thermal_warm_holding;
            case NightjarPolicyJni.THERMAL_STATE_WARM: return R.string.perf_overlay_thermal_warm;
            default: return R.string.perf_overlay_thermal_normal;
        }
    }

    static String formatPyroWaveStats(float recordLoss, float queueMs, int gpuUs) {
        return "PyroWave records missing: " + metric(recordLoss, "%") +
                "\nQueue: " + metric(queueMs, " ms") +
                (gpuUs > 0 ? " | GPU decode (last): " + metric(gpuUs / 1000.0f, " ms") : "");
    }

    static String metric(float value, String unit) {
        return value >= 0 && Float.isFinite(value) ?
                String.format(Locale.getDefault(), "%.2f%s", value, unit) : "unavailable";
    }

    void updateDecoderDiagnostics() {
        if ((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) {
            decoderDiagnostics = r.context.getString(R.string.perf_overlay_decoder,
                    "PyroWave (Vulkan, " + r.pyroWaveRenderer.getPresentMode() + ")") + '\n' +
                    r.context.getString(R.string.perf_overlay_gpu_driver, r.pyroWaveRenderer.getDriver());
        } else {
            android.media.MediaCodec decoder = r.videoDecoder;
            MediaFormat format = r.configuredFormat;
            if (decoder == null || format == null) {
                return;
            }
            String mimeType = format.getString(MediaFormat.KEY_MIME);
            String[] options = MediaCodecHelper.getDecoderLowLatencyOptions(format, r.session.inputFormat,
                    MediaCodecHelper.getIntegerVendorParameters(decoder.getName()),
                    MediaCodecHelper.decoderSupportsAndroidRLowLatency(decoder.getCodecInfo(), mimeType));
            int mode;
            switch (options[2]) {
                case "android+vendor": mode = R.string.perf_overlay_low_latency_android_vendor; break;
                case "android": mode = R.string.perf_overlay_low_latency_android; break;
                case "vendor": mode = R.string.perf_overlay_low_latency_vendor; break;
                case "requested": mode = R.string.perf_overlay_low_latency_requested; break;
                default: mode = R.string.perf_overlay_low_latency_off; break;
            }
            decoderDiagnostics = r.context.getString(R.string.perf_overlay_decoder,
                    decoder.getName() + " (" + mimeType + ")") + '\n' +
                    r.context.getString(R.string.perf_overlay_low_latency, r.context.getString(mode)) + '\n' +
                    r.context.getString(R.string.perf_overlay_low_latency_keys, options[0]) + '\n' +
                    r.context.getString(R.string.perf_overlay_low_latency_unconfirmed, options[1]);
            if (!r.session.customDecoderFlagsApplied.isEmpty()) {
                decoderDiagnostics += '\n' + r.context.getString(R.string.perf_overlay_custom_decoder_flags,
                        describeKeys(r.session.customDecoderFlagsApplied));
            } else if (!r.session.customDecoderFlagsDropped.isEmpty()) {
                decoderDiagnostics += '\n' + r.context.getString(R.string.perf_overlay_custom_decoder_flags_dropped);
            }
        }
        decoderDiagnostics += '\n' + r.context.getString(R.string.perf_overlay_phone_hints,
                r.context.getString(r.prefs.phonePerformanceHints ? R.string.stream_enabled : R.string.stream_disabled));
        LimeLog.info(decoderDiagnostics);
        MediaCodecDecoderRenderer.HungKeys hung = r.session.hungKeysOfConfigured();
        String keyReport = (r.videoDecoder == null || (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) ? "" :
                "\nTuning keys applied: " + describeKeys(r.session.lowLatencyKeysApplied) +
                "\nTuning keys dropped after rejected configures: " + describeKeys(r.session.lowLatencyKeysDropped) +
                        (hung != null ? "\nTuning keys dropped after a hang" +
                                (hung.earlierStream ? " in an earlier stream" : "") + ": " +
                                describeKeys(hung.keys) : "") +
                        (!r.session.customDecoderFlagsApplied.isEmpty()
                                ? "\nCustom decoder flags applied: " + describeKeys(r.session.customDecoderFlagsApplied) : "") +
                        (!r.session.customDecoderFlagsDropped.isEmpty()
                                ? "\nCustom decoder flags dropped after rejected configures: " +
                                        describeKeys(r.session.customDecoderFlagsDropped) : "") +
                        (!r.session.customDecoderFlagsSkipped.isEmpty()
                                ? "\nCustom decoder flags skipped: " + describeKeys(r.session.customDecoderFlagsSkipped) : "") +
                        (r.session.lowLatencyKeysExperimental
                                ? "\nVendor keys not run on this hardware" : "");
        ProblemReport.setDecoderDiagnostics(r.initialWidth + "x" + r.initialHeight + " @ " + r.refreshRate + " FPS\n" +
                decoderDiagnostics + keyReport + '\n' + r.codecSelector.partialFrames, inputPressure::summary);
    }

    static String describeKeys(List<String> keys) {
        return keys.isEmpty() ? "none" : String.join(", ", keys);
    }

    static long recordFrameGap(VideoStats window, int gap, long newDecoderDrops) {
        long packed = NightjarPolicyJni.videoRecordFrameGap(gap, newDecoderDrops);
        int decoder = (int) packed;
        int lost = (int) (packed >>> 32);
        window.totalFrames += gap;
        window.decoderDrops += decoder;
        if (lost > 0) {
            window.framesLost += lost;
            window.frameLossEvents++;
        }
        return decoder;
    }

    static void recordHostProcessing(VideoStats window, char frameHostProcessingLatency) {
        if (frameHostProcessingLatency != 0) {
            if (window.minHostProcessingLatency != 0) {
                window.minHostProcessingLatency = (char) Math.min(window.minHostProcessingLatency, frameHostProcessingLatency);
            } else {
                window.minHostProcessingLatency = frameHostProcessingLatency;
            }
            window.framesWithHostProcessingLatency += 1;
        }
        window.maxHostProcessingLatency = (char) Math.max(window.maxHostProcessingLatency, frameHostProcessingLatency);
        window.totalHostProcessingLatency += frameHostProcessingLatency;
    }

    void flipStatsWindow() {
        pyroWaveLossPercent = pyroWaveLossSamples == 0 ? -1 : pyroWaveLossTotal / pyroWaveLossSamples;
        pyroWaveLossTotal = 0;
        pyroWaveLossSamples = 0;
        if (pyroWaveQueueSamples != 0) {
            pyroWaveQueueDelayMs = pyroWaveQueueDelayTotal / pyroWaveQueueSamples;
            pyroWaveQueueDelayTotal = 0;
            pyroWaveQueueSamples = 0;
        }
        if (pyroWaveSkippedFrames + pyroWaveDecodedFrames != 0) {
            pyroWaveSkippedPercent = 100f * pyroWaveSkippedFrames / (pyroWaveSkippedFrames + pyroWaveDecodedFrames);
            pyroWaveSkippedFrames = pyroWaveDecodedFrames = 0;
        }
        r.vulkanHelper.onFlipStatsWindow();
        r.activeWindowVideoStats.totalFramesRendered += r.pendingRenderedFrames.getAndSet(0);
        decodeTimeMs = r.frameLatencyStats.takeDecodeTimeMs();
        boolean pyroWave = (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0;
        if (!pyroWave) {
            r.activeWindowVideoStats.decoderTimeMs += r.frameLatencyStats.takeArtemisDecodeMs();
        }
        queueDelayMs = queueDelay.takeWindowMs();
        VideoStats lastTwo = new VideoStats();
        lastTwo.add(lastWindowVideoStats);
        lastTwo.add(r.activeWindowVideoStats);
        float countedMs = lastTwo.getWindowDecoderLatencyMs(pyroWave || decodeTimeMs >= 0);
        shownDecodeTimeMs = pyroWave ? countedMs : realDecodeMs(countedMs, decodeTimeMs);
        shownHostProcessingMs = lastTwo.getHostProcessingMs();
        networkFrameLossPercent = r.activeWindowVideoStats.totalFrames == 0 ? 0 :
                (float) r.activeWindowVideoStats.framesLost / r.activeWindowVideoStats.totalFrames * 100;
        judgeLoss(lastTwo.getFps());

        r.globalVideoStats.add(r.activeWindowVideoStats);
        lastWindowVideoStats.copy(r.activeWindowVideoStats);
        r.activeWindowVideoStats.clear();
        r.activeWindowVideoStats.measurementStartTimestamp = SystemClock.uptimeMillis();
    }

    // Decides which of the ended window's loss may be judged, and gives the overlay its two windows.
    private void judgeLoss(VideoStatsFps shown) {
        VideoStats window = r.activeWindowVideoStats;
        float before = judgedFrameLossPercent;
        float judged = lossWindow.judge(window.totalFrames, window.framesLost, networkFrameLossPercent);
        judgedPyroWaveLossPercent = pyroWaveLossWindow.judge(window.totalFrames, window.framesLost,
                Math.max(networkFrameLossPercent, pyroWaveLossPercent));
        judgedFrameLossPercent = judged;
        // The dot goes by the loss of both windows, as the text beside it says it, unless one of them had too
        // few frames to judge.
        shown.judgedLossPercent = before < 0 || judged < 0 ? judged : shown.lossPercent;
        overlayFps = shown;
    }

    private float realDecodeMs(float countedMs, float outMs) {
        MediaFormat format = r.configuredFormat;
        return realDecodeMs(countedMs, outMs, format != null && VendorLowLatencyKeys.asksForOutputFence(format),
                r.writtenTimes.measuredLagNs());
    }

    /**
     * The decode time to show. A decoder asked for its output fence can give a picture out before it is written
     * ({@link WrittenTimes}): under a millisecond is then the hand-over, not the decoding. The real time is up to when
     * the picture was written; -1 where that is not measured.
     *
     * @param countedMs the time as Artemis counts it, -1 for none
     * @param outMs     the exact average until the decoder gave a picture out, -1 for none
     * @param lagNs     from there until it was written, -1 when not measured
     */
    static float realDecodeMs(float countedMs, float outMs, boolean outputFence, long lagNs) {
        if (!outputFence || countedMs < 0 || countedMs >= 1) return countedMs;
        return outMs < 0 || lagNs < 0 ? -1 : outMs + lagNs / 1e6f;
    }

    /** The stream's average for the summary, "not measured" where {@link #realDecodeMs} has none. */
    String averageDecodeText() {
        int average = getAverageDecoderLatency();
        if ((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) return average + " ms";
        float real = realDecodeMs(average, r.frameLatencyStats.getAverageDecoderLatency());
        return real < 0 ? "not measured" : Math.round(real) + " ms";
    }

    int getAverageDecoderLatency() {
        if ((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) {
            return r.globalVideoStats.getAverageDecoderLatencyMs();
        }
        return r.globalVideoStats.getAverageDecoderLatencyMs(r.activeWindowVideoStats,
                r.frameLatencyStats.getArtemisDecodeMs());
    }
}
