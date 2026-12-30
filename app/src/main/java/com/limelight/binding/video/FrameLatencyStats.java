package com.limelight.binding.video;

import com.limelight.nvstream.av.video.HostTimingReport;
import com.limelight.nvstream.DecodeTiming;

import java.io.IOException;
import java.io.Writer;
import java.util.ArrayList;
import java.util.Locale;

/**
 * Sliding-window per-frame video latency tracker computing queue, decode, display-wait, host,
 * and presentation percentiles, FPS rates, and live CSV traces.
 */
class FrameLatencyStats {
    static final int WINDOW_SIZE = 600;
    /** The two one-second windows Artemis and Moonlight average their overlay's values over. */
    static final long STATISTICS_WINDOW_NS = 2_000_000_000L;
    // Cover the five-second callback timeout at the maximum 1000 FPS stream rate.
    static final int MAX_PENDING = 8192;
    static final long CALLBACK_TIMEOUT_NS = 5000000000L;
    static final long FPS_WINDOW_NS = 2000000000L;
    // Cap on compositor report lag (MediaCodec batching / Vulkan timing) compensated in Presented FPS.
    static final long MAX_PRESENT_REPORT_LAG_NS = 150_000_000L;
    // getFrameRates() indexes: frames submitted for display, and frames the compositor confirmed.
    static final int RENDERED_STAGE = 1;
    static final int PRESENTED_STAGE = 2;
    // Sample stages: 0 queue wait, 1 decode, 2 display wait, 3 client latency (frame complete to
    // hand-off, the three before it together), 4 host processing
    // (the video frame header's value, the one Artemis and Moonlight show), 5 to 7 the host's queue,
    // encode and send split, 8 its present to last packet sent (only from host timing reports), and
    // 9 decoded to on screen.
    // Display wait and client latency end where Nightjar hands the frame to the display: at the time
    // it asked the compositor to show it (direct path, onOutputHandedOff), or at the queued present
    // (Vulkan, onFrameShown, and PyroWave, onPresentQueued). Android's compositor and the panel come
    // after that; that part only goes to stage 9, where the device reports it, which the stream doctor
    // judges and the overlays do not show.
    static final int STAGES = 10;
    private static final int HOST_STAGE = 4;
    static final int HOST_QUEUE_STAGE = 5;
    static final int HOST_SEND_STAGE = 7;
    static final int HOST_SENT_STAGE = 8;
    static final int SCREEN_STAGE = 9;
    // A display time further ahead than this is not a plan the compositor keeps (MediaCodec ignores
    // timestamps a second or more away), so the hand-off is the release itself.
    private static final long MAX_DISPLAY_AHEAD_NS = 1_000_000_000L;
    // Queued frames Artemis never counts (replaced before display) are forgotten past this many.
    static final int MAX_ARTEMIS_QUEUED = 1024;
    static final String CSV_HEADER = "frame_number,pts_us,receive_ns,decoder_input_ns,decoder_output_ns," +
            "render_ns,release_ns,status,receive_to_input_ms,input_to_output_ms,output_to_render_ms," +
            "receive_to_render_ms,csv_rows_lost,host_processing_ms," +
            "decode_to_present_ms,receive_to_present_ms," +
            "decode_to_release_ms,decode_interval_ms,release_interval_ms," +
            "fps_sample_ns,received_fps,released_fps,shown_fps,present_drops,enqueue_ns,queue_wait_ms," +
            "host_present_to_sent_ms,host_queue_ms,host_encode_ms,host_send_ms," +
            "callback_received_ns,callback_delay_ms," +
            // Nine columns for joining the row with the host's record (Rubylight's
            // docs/timing-record.md): host microseconds, empty where unknown.
            "rtp_host_us,host_present_us,host_acquired_us,host_submitted_us,host_encoded_us," +
            "host_first_sent_us,host_last_sent_us,clock_offset_us,clock_rtt_us," +
            // The present scheduler and the decoder queue (empty where the frame was not planned):
            // the vsync it was planned for, the wait before its release, whether it was behind the
            // game's cadence, frames behind it in the decoder, its input-to-output time above the
            // ten second minimum, frames in front of the compositor, and why it was dropped.
            "sched_vsync_ns,sched_hold_ms,sched_late,queue_depth,residency_excess_ms,in_flight," +
            "drop_reason,release_timestamp_ns,handoff_ns,our_stack_ms\n";

    /** Reads the host-to-client clock offset and round trip (microseconds) into out[0..1]; false before an exchange. */
    interface ClockOffsetSource {
        boolean read(long[] out);
    }

    // Every renderer, decoder and display callback touches these per frame, under this lock:
    // primitive keys and recycled frames keep that path free of boxing and garbage.
    private final FrameLatencyTables.PendingFrames pending = new FrameLatencyTables.PendingFrames(MAX_PENDING);
    private final FrameLatencyTables.OutputIndexTable outputTable = new FrameLatencyTables.OutputIndexTable(MAX_PENDING);
    private final FrameLatencyTables.FrameStore store = new FrameLatencyTables.FrameStore();
    private final FrameLatencyMetrics metrics = new FrameLatencyMetrics();
    private Frame lastRenderRelease;
    private final boolean vrr;
    private long lastOutputNs;
    private long lastReleaseNs;
    // A codec can echo the requested display time even before that time has arrived.
    // Keep counting submissions and callback delivery, but treat the decoder's display
    // times as unavailable until its next reset.
    private boolean echoesDisplayTime;
    private long timedReleaseNs;
    private long timedRenderNs;
    // Present intervals for the overlay's frame pacing lines; records only while the overlay is on.
    private final PresentJitter presentJitter = new PresentJitter();
    private DisplayedIntervals displayedIntervals;
    // The whole stream's, for its row in the problem report.
    private final ScreenTimes screenTimes = new ScreenTimes();
    // Low latency and Balanced: watches the display's queue through the waits of handed-off frames.
    private DisplayQueueWatch displayQueueWatch;
    // Self-detecting keepalive monitor for compositor stalls / post-handoff judder.
    private CompositorWatch compositorWatch;
    // A flush's rows and drained frames are reused across flushes; only the latency thread flushes.
    private final StringBuilder csvRows = new StringBuilder(16 * 1024);
    private final ArrayList<Frame> csvDrain = new ArrayList<>(256);

    FrameLatencyStats() {
        this(false);
    }

    FrameLatencyStats(boolean vrr) {
        this.vrr = vrr;
    }

    static class Frame {
        int number;
        // MediaCodec admission order survives gaps in frame numbers and expired timing records.
        int inputsBefore = -1;
        int outputIndex = -1;
        long ptsUs;
        long receiveNs;
        long enqueueNs;
        long inputNs;
        // Just before queueInputBuffer(); inputNs moves to when it returned.
        long submitNs;
        long outputNs;
        long renderNs;
        long callbackReceivedNs;
        long releaseNs;
        // When Nightjar handed the frame to the display (onOutputHandedOff), 0 on other paths.
        long handoffNs;
        // Timestamp passed to releaseOutputBuffer(index, ns), 0 for the boolean overload or non-MediaCodec paths.
        long releaseTimestampNs;
        long hostProcessingNs;
        // The frame's presentationTimeUs, the host's RTP timestamp in microseconds; -1 when unknown.
        long hostRtpUs = -1;
        HostTimingReport.Record hostTiming;
        long previousOutputNs;
        long previousReleaseNs;
        boolean awaitingRender;
        String status;
        long schedVsyncNs;
        long schedHoldNs = -1;
        boolean schedLate;
        int queueDepth = -1;
        long residencyExcessNs = -1;
        int inFlight = -1;
        String dropReason;
        // PendingFrames' arrival order.
        Frame older, newer;

        void reset() {
            number = 0;
            inputsBefore = -1;
            outputIndex = -1;
            ptsUs = receiveNs = enqueueNs = inputNs = submitNs = outputNs = renderNs = 0;
            callbackReceivedNs = releaseNs = handoffNs = releaseTimestampNs = hostProcessingNs = 0;
            hostRtpUs = -1;
            hostTiming = null;
            previousOutputNs = previousReleaseNs = 0;
            awaitingRender = false;
            status = null;
            schedVsyncNs = 0;
            schedHoldNs = -1;
            schedLate = false;
            queueDepth = -1;
            residencyExcessNs = -1;
            inFlight = -1;
            dropReason = null;
            older = newer = null;
        }
    }

    /** Slots the output index tables hold, for tests: bounded whatever the indices. */
    synchronized int outputSlotCount() {
        return outputTable.slotCount();
    }

    // Only for frames nothing else holds: dropped from the completed queue or written to the CSV.
    private void recycle(Frame frame) {
        if (lastRenderRelease == frame) lastRenderRelease = null;
        store.recycle(frame);
    }

    final LatencyProbe latencyProbe = new LatencyProbe();

    synchronized void onFrameReceived(long receiveNs) {
        metrics.onFrameReceived(receiveNs);
        latencyProbe.onFrameReceived(receiveNs);
    }

    synchronized void onDecoderInput(int frameNumber, long ptsUs, long receiveNs, long enqueueNs,
                                     long inputNs, char hostProcessingLatency) {
        onDecoderInput(frameNumber, ptsUs, receiveNs, enqueueNs, inputNs, hostProcessingLatency, -1);
    }

    void onDecoderInput(int frameNumber, long ptsUs, long receiveNs, long enqueueNs,
                        long inputNs, char hostProcessingLatency, long hostRtpUs) {
        onDecoderInput(frameNumber, ptsUs, receiveNs, enqueueNs, inputNs, hostProcessingLatency, hostRtpUs, -1);
    }

    // hostRtpUs is the frame's RTP timestamp in host microseconds (moonlight's presentationTimeUs).
    synchronized void onDecoderInput(int frameNumber, long ptsUs, long receiveNs, long enqueueNs,
                                     long inputNs, char hostProcessingLatency, long hostRtpUs, int inputsBefore) {
        if (pending.size == MAX_PENDING) {
            finish(pending.oldest, "tracking_overflow");
        }
        Frame frame = store.newFrame();
        frame.number = frameNumber;
        frame.inputsBefore = inputsBefore;
        frame.ptsUs = ptsUs;
        frame.hostRtpUs = hostRtpUs;
        frame.receiveNs = receiveNs;
        frame.enqueueNs = enqueueNs;
        frame.inputNs = inputNs;
        frame.submitNs = inputNs;
        // The unsigned wire value is in 100 us units; zero means unavailable.
        frame.hostProcessingNs = hostProcessingLatency * 100000L;
        pending.put(frame);
        store.indexByNumber(frame);
        frame.hostTiming = store.takeEarlyReport(frameNumber);
        // Stage 4 is only ever the header's value. Never feed a host timing report into it:
        // present to last packet sent includes the network send and reads several times higher.
        if (frame.hostProcessingNs != 0) {
            metrics.addDuration(HOST_STAGE, frame.hostProcessingNs, inputNs);
        }
    }

    // A host timing report (0x5536), which arrives on the native control thread. Its present to
    // last-packet-sent time and the queue, encode and send split get their own stages; they never
    // touch the host processing stage, which stays the frame header's value.
    synchronized void onHostTiming(HostTimingReport report, long nowNs) {
        for (int i = 0; i < report.size(); i++) {
            HostTimingReport.Record record = report.get(i);
            metrics.addDuration(HOST_SENT_STAGE, record.hostUs * 1000L, nowNs);
            metrics.addDuration(HOST_QUEUE_STAGE, record.queueUs * 1000L, nowNs);
            metrics.addDuration(HOST_QUEUE_STAGE + 1, record.encodeUs * 1000L, nowNs);
            metrics.addDuration(HOST_SEND_STAGE, record.sendUs * 1000L, nowNs);
            Frame frame = store.findFrame(record.frame, pending);
            if (frame != null) {
                frame.hostTiming = record;
            } else {
                store.putEarlyReport(record.frame, record);
            }
        }
    }

    // queueInputBuffer() has returned: decode time starts here, like other Moonlight clients count
    // it, and the queue call itself belongs to the queue wait. A frame whose output already came
    // (the decoder beat the bookkeeping) keeps its earlier start.
    synchronized void onDecoderQueued(long ptsUs, long queuedNs) {
        Frame frame = pending.get(ptsUs);
        metrics.onArtemisQueued(ptsUs, queuedNs, frame != null ? frame.outputNs : 0);
        recordDecoderQueued(frame, queuedNs);
    }

    // PyroWave measures CPU submission separately and never consumes the MediaCodec hand-off
    // counter. Keep its precise queue/completion samples without retaining unused boxed entries.
    synchronized void onPyroWaveDecoderQueued(long ptsUs, long queuedNs) {
        recordDecoderQueued(pending.get(ptsUs), queuedNs);
    }

    /** Combined PyroWave input bookkeeping in one monitor acquisition (received + input + queued). */
    synchronized void onPyroWaveInput(int frameNumber, long ptsUs, long receiveNs, long enqueueNs,
                                      long inputNs, char hostProcessingLatency, long hostRtpUs, long queuedNs) {
        onFrameReceived(receiveNs);
        onDecoderInput(frameNumber, ptsUs, receiveNs, enqueueNs, inputNs, hostProcessingLatency, hostRtpUs);
        recordDecoderQueued(pending.get(ptsUs), queuedNs);
    }

    /** Combined drop-reason + non-render output release in one monitor acquisition. */
    synchronized void onOutputDropped(int outputIndex, String reason, long releaseNs, boolean hasRenderCallback) {
        onDropReason(outputIndex, reason);
        onOutputReleasedLocked(outputIndex, releaseNs, 0, 0, false, hasRenderCallback, false);
    }

    /** Combined scheduler plan + output hand-off in one monitor acquisition, notifying watchers and JNI outside the lock. */
    void onScheduledHandedOff(int outputIndex, long vsyncNs, long holdNs, boolean late, int inFlight,
                              long releaseNs, long displayAtNs, boolean hasRenderCallback) {
        CompositorWatch cw = null;
        int releasedFrameNumber = -1;
        synchronized (this) {
            onScheduled(outputIndex, vsyncNs, holdNs, late, inFlight);
            if (onOutputReleasedLocked(outputIndex, releaseNs, displayAtNs, displayAtNs, true, hasRenderCallback, true)) {
                cw = compositorWatch;
                if (lastRenderRelease != null) releasedFrameNumber = lastRenderRelease.number;
            }
        }
        if (releasedFrameNumber >= 0) {
            recordCaptureSubmit(releasedFrameNumber, handoffNs(releaseNs, displayAtNs));
        }
        if (cw != null) cw.onReleased(releaseNs, hasRenderCallback);
    }

    static final int PYROWAVE_EVENT_DECODED = 0;
    static final int PYROWAVE_EVENT_QUEUED = 1;
    static final int PYROWAVE_EVENT_RENDERED = 2;
    static final int PYROWAVE_EVENT_STRIDE = 4;

    private static final class RenderedNotify {
        CompositorWatch cw;
        DisplayQueueWatch watch;
        long handoffNs;
        long plannedNs;
        long renderNs;
        long presentedNs;
        int frameNumber = -1;

        void reset() {
            cw = null;
            watch = null;
            handoffNs = 0L;
            plannedNs = 0L;
            renderNs = 0L;
            presentedNs = 0L;
            frameNumber = -1;
        }
    }

    private static final class PyroWaveScratch {
        int[] submitFrames = new int[8];
        long[] submitNs = new long[8];
        boolean[] submitHasRenderCb = new boolean[8];
        CompositorWatch[] submitCw = new CompositorWatch[8];
        RenderedNotify[] rendered = new RenderedNotify[8];

        PyroWaveScratch() {
            for (int i = 0; i < rendered.length; i++) {
                rendered[i] = new RenderedNotify();
            }
        }

        void ensureSubmitCapacity(int needed) {
            if (needed <= submitFrames.length) return;
            submitFrames = java.util.Arrays.copyOf(submitFrames, needed);
            submitNs = java.util.Arrays.copyOf(submitNs, needed);
            submitHasRenderCb = java.util.Arrays.copyOf(submitHasRenderCb, needed);
            submitCw = java.util.Arrays.copyOf(submitCw, needed);
        }

        void ensureRenderedCapacity(int needed) {
            if (needed <= rendered.length) return;
            int oldLen = rendered.length;
            rendered = java.util.Arrays.copyOf(rendered, needed);
            for (int i = oldLen; i < needed; i++) {
                rendered[i] = new RenderedNotify();
            }
        }
    }

    private final ThreadLocal<RenderedNotify> renderNotifyScratch =
            ThreadLocal.withInitial(RenderedNotify::new);
    private final ThreadLocal<PyroWaveScratch> pyroScratch =
            ThreadLocal.withInitial(PyroWaveScratch::new);

    /**
     * Applies a native batch of PyroWave frame lifecycle events under one monitor acquisition,
     * dispatching all JNI capture-latency hooks and watcher callbacks outside {@code synchronized (this)}.
     */
    void applyPyroWaveEvents(long[] events, int eventCount, long pollNs) {
        if (eventCount <= 0) return;
        PyroWaveScratch scratch = pyroScratch.get();
        int submitCount = 0;
        int renderedCount = 0;

        synchronized (this) {
            for (int i = 0; i < eventCount; i++) {
                int base = i * PYROWAVE_EVENT_STRIDE;
                int kind = (int) events[base];
                long ptsUs = events[base + 1];
                long timeNs = events[base + 2];
                if (kind == PYROWAVE_EVENT_DECODED) {
                    onDecoderOutput((int) ptsUs, ptsUs, timeNs);
                } else if (kind == PYROWAVE_EVENT_QUEUED) {
                    long flags = events[base + 3];
                    boolean shown = (flags & 1L) != 0;
                    boolean hasRenderCallback = (flags & 2L) != 0;
                    if (onOutputReleasedLocked((int) ptsUs, timeNs, 0, 0, shown, hasRenderCallback, shown)) {
                        int frameNumber = lastRenderRelease != null ? lastRenderRelease.number : -1;
                        if (frameNumber >= 0 || compositorWatch != null) {
                            scratch.ensureSubmitCapacity(eventCount);
                            scratch.submitFrames[submitCount] = frameNumber;
                            scratch.submitNs[submitCount] = timeNs;
                            scratch.submitHasRenderCb[submitCount] = hasRenderCallback;
                            scratch.submitCw[submitCount] = compositorWatch;
                            submitCount++;
                        }
                    }
                } else if (kind == PYROWAVE_EVENT_RENDERED) {
                    if (timeNs == 0) {
                        discard(ptsUs, "surface_changed");
                    } else {
                        scratch.ensureRenderedCapacity(eventCount);
                        if (renderedLocked(ptsUs, timeNs, pollNs, timeNs, DisplayedIntervals.Source.PYROWAVE,
                                scratch.rendered[renderedCount])) {
                            renderedCount++;
                        }
                    }
                }
            }
        }

        for (int i = 0; i < submitCount; i++) {
            if (scratch.submitFrames[i] >= 0) {
                recordCaptureSubmit(scratch.submitFrames[i], scratch.submitNs[i]);
            }
            CompositorWatch cw = scratch.submitCw[i];
            scratch.submitCw[i] = null;
            if (cw != null) {
                cw.onReleased(scratch.submitNs[i], scratch.submitHasRenderCb[i]);
            }
        }
        for (int i = 0; i < renderedCount; i++) {
            RenderedNotify item = scratch.rendered[i];
            dispatchRenderedNotify(item);
            item.reset();
        }
    }

    private void recordDecoderQueued(Frame frame, long queuedNs) {
        if (frame == null) {
            return;
        }
        if (frame.outputNs == 0) {
            frame.inputNs = queuedNs;
        }
        metrics.addSample(0, frame.enqueueNs, frame.inputNs);
    }

    /** Records the output and returns its input-to-output time for the keyframe safety net. */
    synchronized long onDecoderOutput(int index, long ptsUs, long outputNs) {
        metrics.onArtemisOutput(ptsUs, outputNs);
        Frame frame = pending.get(ptsUs);
        if (frame != null) {
            frame.outputNs = outputNs;
            if (vrr) {
                frame.previousOutputNs = lastOutputNs;
                lastOutputNs = outputNs;
            }
            outputTable.put(index, frame);
            if (frame.inputNs > 0 && outputNs >= frame.inputNs) {
                metrics.recordDecodedFrame(frame.inputNs, outputNs, frame.receiveNs);
                return outputNs - frame.inputNs;
            }
        }
        return 0;
    }

    void onOutputReleased(int index, long releaseNs, boolean render, boolean hasRenderCallback) {
        CompositorWatch cw = null;
        int releasedFrameNumber = -1;
        synchronized (this) {
            if (onOutputReleasedLocked(index, releaseNs, 0, 0, render, hasRenderCallback, false)) {
                cw = compositorWatch;
                if (lastRenderRelease != null) releasedFrameNumber = lastRenderRelease.number;
            }
        }
        if (releasedFrameNumber >= 0) {
            recordCaptureSubmit(releasedFrameNumber, releaseNs);
        }
        if (cw != null) cw.onReleased(releaseNs, hasRenderCallback);
    }

    /**
     * A frame released straight to the display surface for rendering: display wait and client latency
     * end at the hand-off, the time Nightjar asked the compositor to show it (displayAtNs, when that is
     * later than the release and within a second), else the release. Its render callback, if any,
     * then only adds decoded to on screen.
     */
    void onOutputHandedOff(int index, long releaseNs, long displayAtNs, boolean hasRenderCallback) {
        onOutputHandedOff(index, releaseNs, displayAtNs, displayAtNs, hasRenderCallback);
    }

    void onOutputHandedOff(int index, long releaseNs, long displayAtNs, long releaseTimestampNs,
                           boolean hasRenderCallback) {
        CompositorWatch cw = null;
        int releasedFrameNumber = -1;
        synchronized (this) {
            if (onOutputReleasedLocked(index, releaseNs, displayAtNs, releaseTimestampNs, true, hasRenderCallback, true)) {
                cw = compositorWatch;
                if (lastRenderRelease != null) releasedFrameNumber = lastRenderRelease.number;
            }
        }
        if (releasedFrameNumber >= 0) {
            recordCaptureSubmit(releasedFrameNumber, handoffNs(releaseNs, displayAtNs));
        }
        if (cw != null) cw.onReleased(releaseNs, hasRenderCallback);
    }

    /**
     * PyroWave's release event: a shown frame's present was queued at releaseNs, which is its hand-off
     * (its display time, when the device reports one, only adds decoded to on screen); a frame that
     * was not shown was replaced.
     */
    void onPresentQueued(int index, long releaseNs, boolean shown, boolean hasRenderCallback) {
        CompositorWatch cw = null;
        int releasedFrameNumber = -1;
        synchronized (this) {
            if (onOutputReleasedLocked(index, releaseNs, 0, 0, shown, hasRenderCallback, shown)) {
                cw = compositorWatch;
                if (lastRenderRelease != null) releasedFrameNumber = lastRenderRelease.number;
            }
        }
        if (releasedFrameNumber >= 0) {
            recordCaptureSubmit(releasedFrameNumber, releaseNs);
        }
        if (cw != null) cw.onReleased(releaseNs, hasRenderCallback);
    }

    private final java.util.concurrent.atomic.AtomicLong lastCaptureClockTickNs =
            new java.util.concurrent.atomic.AtomicLong(0);

    /** The timestamp the capture-clock tracker last received; package-private for tests. */
    volatile long lastCaptureSubmitNs;

    private void recordCaptureSubmit(int frameNumber, long submitNs) {
        lastCaptureSubmitNs = submitNs;
        com.limelight.nvstream.jni.MoonBridge.recordCaptureLatencySubmit(frameNumber, submitNs);
        long prev = lastCaptureClockTickNs.get();
        if (submitNs - prev >= 180_000_000L && lastCaptureClockTickNs.compareAndSet(prev, submitNs)) {
            com.limelight.nvstream.jni.MoonBridge.tickCaptureClockProbe();
        }
    }

    /**
     * Where client latency starts: when the frame was complete, so it is queue wait, decode and display
     * wait together. The time its packets took to arrive (from receiveNs) is the network's.
     */
    private static long clientStartNs(Frame frame) {
        return frame.enqueueNs != 0 ? frame.enqueueNs : frame.receiveNs;
    }

    static long handoffNs(long releaseNs, long displayAtNs) {
        return displayAtNs > releaseNs && displayAtNs - releaseNs < MAX_DISPLAY_AHEAD_NS ? displayAtNs : releaseNs;
    }

    private boolean onOutputReleasedLocked(int index, long releaseNs, long displayAtNs, long releaseTimestampNs,
                                           boolean render, boolean hasRenderCallback, boolean handsOff) {
        Frame frame = outputTable.remove(index);
        boolean notifyCompositor = false;
        if (frame != null) {
            frame.releaseNs = releaseNs;
            if (render) {
                frame.releaseTimestampNs = releaseTimestampNs;
            }
            if (render && handsOff && frame.inputNs > 0 && frame.outputNs >= frame.inputNs && releaseNs >= frame.outputNs) {
                frame.handoffNs = handoffNs(releaseNs, displayAtNs);
                metrics.addSample(2, frame.outputNs, frame.handoffNs);
                metrics.addSample(3, clientStartNs(frame), frame.handoffNs);
            }
            frame.awaitingRender = render && hasRenderCallback;
            if (render) {
                metrics.onOutputRendered(releaseNs, hasRenderCallback && !echoesDisplayTime);
                if (echoesDisplayTime && hasRenderCallback) {
                    presentJitter.record(releaseNs, true);
                }
                lastRenderRelease = frame;
                notifyCompositor = true;
            }
            if (vrr && render && frame.outputNs > 0 && releaseNs >= frame.outputNs) {
                frame.previousReleaseNs = lastReleaseNs;
                lastReleaseNs = releaseNs;
            }
            if (!render) {
                finish(frame, "dropped");
            } else if (!hasRenderCallback) {
                if (displayedIntervals != null) displayedIntervals.reset(releaseNs);
                // Without render callbacks the release is the closest moment to the screen.
                latencyProbe.onFrameRendered(frame.receiveNs, releaseNs);
                presentJitter.record(releaseNs, true);
                finish(frame, "render_unavailable");
            }
        }
        return notifyCompositor;
    }

    /**
     * releaseOutputBuffer() threw after onOutputReleased(render = true) had counted the frame as
     * submitted: take it back, so rendered FPS only counts frames the codec accepted.
     */
    synchronized void onReleaseFailed(long releaseNs) {
        Frame frame = lastRenderRelease;
        if (frame == null || frame.releaseNs != releaseNs) {
            return;
        }
        lastRenderRelease = null;
        if (frame.handoffNs != 0) {
            metrics.removeLastSample(2, frame.handoffNs);
            metrics.removeLastSample(3, frame.handoffNs);
            frame.handoffNs = 0;
        }
        frame.releaseTimestampNs = 0;
        metrics.undoLastRenderedFrameTime(releaseNs);
        frame.awaitingRender = false;
        if (pending.get(frame.ptsUs) == frame) {
            finish(frame, "release_failed");
        } else if ("render_unavailable".equals(frame.status)) {
            frame.status = "release_failed";
        }
    }

    /** Input to output time of a still-owned output buffer, or zero when untracked. */
    synchronized long getInputToOutputNs(int outputIndex) {
        Frame frame = outputTable.get(outputIndex);
        return frame == null || frame.inputNs <= 0 || frame.outputNs < frame.inputNs ? 0 :
                frame.outputNs - frame.inputNs;
    }

    /**
     * The time from just before a still-owned output's queue call, or zero when untracked. Unlike
     * getInputToOutputNs it holds no jitter of the call's return, which no output can follow.
     */
    synchronized long getSubmitToOutputNs(int outputIndex) {
        Frame frame = outputTable.get(outputIndex);
        return frame == null || frame.submitNs <= 0 || frame.outputNs < frame.submitNs ? 0 :
                frame.outputNs - frame.submitNs;
    }

    /** The three timings of getInputToOutputNs, getSubmitToOutputNs and getOutputNs, read in one call. */
    static final class OutputTimes {
        long inputToOutputNs;
        long submitToOutputNs;
        long outputNs;
    }

    /**
     * Fills out with what getInputToOutputNs, getSubmitToOutputNs and getOutputNs return for the
     * output, under one lock instead of three. Zeros when untracked.
     */
    synchronized void readOutputTimes(int outputIndex, OutputTimes out) {
        Frame frame = outputTable.get(outputIndex);
        if (frame == null) {
            out.inputToOutputNs = out.submitToOutputNs = out.outputNs = 0;
            return;
        }
        out.inputToOutputNs = frame.inputNs <= 0 || frame.outputNs < frame.inputNs ? 0 : frame.outputNs - frame.inputNs;
        out.submitToOutputNs = frame.submitNs <= 0 || frame.outputNs < frame.submitNs ? 0 : frame.outputNs - frame.submitNs;
        out.outputNs = frame.outputNs;
    }

    /** When a still-owned output buffer came out of the decoder, or zero when untracked. */
    synchronized long getOutputNs(int outputIndex) {
        Frame frame = outputTable.get(outputIndex);
        return frame == null ? 0 : frame.outputNs;
    }

    /** Notes where the scheduler planned a still-owned output; call before it is released. */
    synchronized void onScheduled(int outputIndex, long vsyncNs, long holdNs, boolean late, int inFlight) {
        Frame frame = outputTable.get(outputIndex);
        if (frame != null) {
            frame.schedVsyncNs = vsyncNs;
            frame.schedHoldNs = Math.max(0, holdNs);
            frame.schedLate = late;
            frame.inFlight = inFlight;
        }
    }

    /** Notes the decoder queue seen by a still-owned output: frames behind it, and its residency excess. */
    synchronized void onQueueState(int outputIndex, int depth, long excessNs) {
        Frame frame = outputTable.get(outputIndex);
        if (frame != null) {
            frame.queueDepth = Math.max(0, depth);
            frame.residencyExcessNs = Math.max(0, excessNs);
        }
    }

    /** Notes why a still-owned output is about to be dropped; call before the release. */
    synchronized void onDropReason(int outputIndex, String reason) {
        Frame frame = outputTable.get(outputIndex);
        if (frame != null) frame.dropReason = reason;
        metrics.recordDropReason(reason);
    }

    /** Pictures the Vulkan renderer never showed, which it counts itself. */
    synchronized void addDrops(String reason, long pictures) {
        if (pictures > 0) metrics.recordDrops(reason, (int) pictures);
    }

    /**
     * The stream's drops by reason for its problem-report row, "other" for decoded frames not shown
     * without one (flushes, failed releases): notShown is frames out of the decoder minus rendered.
     */
    synchronized String describeDrops(long notShown) {
        return metrics.describeDrops(notShown);
    }

    /** What the screen did with the stream's pictures, for the same row; null when nothing is known. */
    synchronized String describeScreen(long vsyncNs) {
        return screenTimes.describe(vsyncNs);
    }

    /** The screen had this refresh until now; the pictures after this are counted in the new one. */
    synchronized void onRefreshChange(long oldVsyncNs) {
        screenTimes.settle(oldVsyncNs);
        resetDisplayedIntervals();
    }

    /** The local queue timestamp for a still-owned output buffer, or zero when untracked. */
    synchronized long getEnqueueTimeNsForOutput(int outputIndex) {
        Frame frame = outputTable.get(outputIndex);
        return frame == null || frame.enqueueNs <= 0 || frame.enqueueNs > frame.outputNs ? 0 : frame.enqueueNs;
    }

    void onFrameRendered(long ptsUs, long renderNs) { onFrameRendered(ptsUs, renderNs, 0); }

    /** Codec render callback, including unverified codec timestamps. */
    void onFrameRendered(long ptsUs, long renderNs, long callbackReceivedNs) {
        renderedAndNotify(ptsUs, renderNs, callbackReceivedNs, renderNs, DisplayedIntervals.Source.CODEC);
    }

    /** Vulkan report: queuedNs ends display wait; scanoutNs (<= 0 when unknown) goes to screen stage, Presented FPS and jitter. */
    void onFrameShown(long ptsUs, long queuedNs, long scanoutNs, long callbackReceivedNs) {
        renderedAndNotify(ptsUs, queuedNs > 0 ? queuedNs : scanoutNs, callbackReceivedNs, Math.max(0, scanoutNs),
                DisplayedIntervals.Source.VULKAN);
    }

    synchronized void setDisplayQueueWatch(DisplayQueueWatch watch) { displayQueueWatch = watch; }

    synchronized void setCompositorWatch(CompositorWatch watch) { compositorWatch = watch; }

    synchronized boolean displayTimesUsable() { return !echoesDisplayTime; }

    static boolean confirmedScreenTime(long outputNs, long screenNs, long callbackReceivedNs) {
        return outputNs > 0 && screenNs >= outputNs && (callbackReceivedNs <= 0 || screenNs <= callbackReceivedNs);
    }

    // screenNs: when the frame reached the screen, 0 when unknown.
    // Performs watcher JNI calls and logging OUTSIDE synchronized (this) to prevent priority
    // inversion against VideoRecv / Video - Renderer.
    private void renderedAndNotify(long ptsUs, long renderNs, long callbackReceivedNs, long screenNs,
                                   DisplayedIntervals.Source source) {
        RenderedNotify notify = renderNotifyScratch.get();
        boolean populated;
        synchronized (this) {
            populated = renderedLocked(ptsUs, renderNs, callbackReceivedNs, screenNs, source, notify);
        }
        if (populated) {
            dispatchRenderedNotify(notify);
            notify.reset();
        }
    }

    private boolean renderedLocked(
            long ptsUs, long renderNs, long callbackReceivedNs, long screenNs,
            DisplayedIntervals.Source source, RenderedNotify out) {
        Frame frame = pending.get(ptsUs);
        if (frame == null) return false;
        frame.renderNs = renderNs;
        // A delayed callback can report a real earlier presentation. It cannot have measured
        // a future request, or the exact nanosecond we sampled before calling the codec.
        // Before Bluetooth offset support becomes active, record the shifted codec request
        // separately here. Queue planning still needs the original release timestamp.
        frame.callbackReceivedNs = callbackReceivedNs;
        boolean valid = frame.inputNs > 0 && frame.outputNs >= frame.inputNs && renderNs >= frame.outputNs;
        if (valid && source == DisplayedIntervals.Source.CODEC && !echoesDisplayTime && callbackReceivedNs > 0
                && frame.releaseTimestampNs == renderNs && (callbackReceivedNs < renderNs || renderNs == frame.releaseNs)) {
            echoesDisplayTime = true;
            metrics.discardPresentationTimes();
            screenTimes.repeatsThePlan();
            presentJitter.clear();
            resetDisplayedIntervals();
            presentJitter.record(frame.releaseNs, true);
        }
        // The Shield can report an earlier screen time for a later buffer in the
        // same callback batch. Compare release order, not callback order. A delayed
        // report for an older buffer is still valid and must not move this pair back.
        boolean confirmed = confirmedScreenTime(frame.outputNs, screenNs, callbackReceivedNs);
        boolean reversed = false;
        if (valid && !echoesDisplayTime && frame.handoffNs != 0 && screenNs == renderNs
                && confirmed && frame.releaseNs > timedReleaseNs) {
            reversed = renderNs < timedRenderNs;
            if (!reversed) {
                timedReleaseNs = frame.releaseNs;
                timedRenderNs = renderNs;
            }
        }
        if (displayedIntervals != null && frame.awaitingRender && !echoesDisplayTime && !reversed) {
            displayedIntervals.record(source, frame.releaseNs, valid && confirmed ? screenNs : 0, callbackReceivedNs);
        }
        if (valid && (echoesDisplayTime || reversed || (screenNs == renderNs && !confirmed))) {
            // Preserve the raw clocks and keep the watchdog alive. Only a codec
            // that cannot measure display time uses release time for the probe.
            if (echoesDisplayTime) latencyProbe.onFrameRendered(frame.receiveNs, frame.releaseNs);
            out.cw = compositorWatch;
            out.handoffNs = frame.releaseNs;
            finish(frame, "render_time_unverified");
            return true;
        }
        if (valid) {
            // Presented FPS and present-interval jitter use scanoutNs when known (Vulkan passes queuedNs as renderNs).
            long presentedNs = confirmed ? screenNs : renderNs;
            metrics.onFramePresented(presentedNs);
            screenTimes.record(frame.releaseTimestampNs, presentedNs);
            if (frame.handoffNs == 0) {
                metrics.addSample(2, frame.outputNs, renderNs);
                metrics.addSample(3, clientStartNs(frame), renderNs);
            }
            latencyProbe.onFrameRendered(frame.receiveNs, renderNs);
            presentJitter.record(presentedNs);
            // Vulkan can report only a queue time. It keeps FPS and the watchdog
            // running, but does not confirm display to the capture latency tracker.
            if (confirmed) out.frameNumber = frame.number;
            out.presentedNs = presentedNs;
            out.handoffNs = frame.handoffNs;
            out.plannedNs = frame.releaseTimestampNs;
            out.renderNs = renderNs;
            out.cw = compositorWatch;
            out.watch = (frame.handoffNs != 0 && renderNs >= frame.handoffNs) ? displayQueueWatch : null;
        }
        if (confirmed) {
            metrics.recordScanout(screenNs - frame.outputNs, screenNs);
        }
        finish(frame, valid ? "rendered" : "invalid_render_time");
        return valid;
    }

    private static void dispatchRenderedNotify(RenderedNotify notify) {
        if (notify.frameNumber >= 0 && notify.presentedNs > 0) {
            com.limelight.nvstream.jni.MoonBridge.recordCaptureLatencyDisplay(notify.frameNumber, notify.presentedNs);
        }
        if (notify.cw != null) {
            if (notify.presentedNs > 0) notify.cw.onRendered(notify.handoffNs, notify.presentedNs);
            else notify.cw.onUntimedCallback(notify.handoffNs);
        }
        if (notify.watch != null) {
            notify.watch.onShown(notify.handoffNs, notify.plannedNs, notify.renderNs);
            String event = notify.watch.takeEvent();
            if (event != null) com.limelight.LimeLog.info(event);
        }
    }

    /**
     * Decoded to on screen since the last call, as a line for the log, or null without frames. It is
     * not display wait: it adds the compositor's queueing and the panel to what display wait counts.
     */
    String takeScanoutLatency() {
        FrameLatencyMetrics.Scanout sample;
        synchronized (this) {
            sample = metrics.takeScanoutLatency();
        }
        return sample == null ? null : sample.line();
    }

    /**
     * The renderer dropped or replaced a frame it was given, so it never reached the screen:
     * counted as a present drop now, instead of when its report fails to arrive.
     */
    synchronized void onFrameReplaced(long ptsUs) {
        Frame frame = pending.get(ptsUs);
        if (frame != null) {
            if (frame.awaitingRender) metrics.countPresentDrop(frame.releaseNs);
            finish(frame, "replaced");
        }
    }

    synchronized void discard(long ptsUs, String reason) {
        Frame frame = pending.get(ptsUs);
        if (frame != null) {
            // Vulkan discovers missing display timing when polling after the first release.
            if ("render_unavailable".equals(reason)) metrics.markRenderCallbacksUnavailable();
            if ("render_unavailable".equals(reason) || "surface_changed".equals(reason)) resetDisplayedIntervals();
            finish(frame, reason);
        }
    }

    /** Retire older inputs with no output. Return the submission count before this picture, if known. */
    synchronized int discardStalledInputsBefore(long ptsUs) {
        Frame resumed = pending.get(ptsUs);
        if (resumed == null || resumed.outputNs != 0 || resumed.inputsBefore < 0) return -1;
        Frame frame = pending.oldest;
        while (frame != resumed) {
            Frame next = frame.newer;
            if (frame.outputNs == 0) finish(frame, "decoder_stall");
            frame = next;
        }
        return resumed.inputsBefore;
    }

    synchronized void discardPending(String reason) {
        while (pending.oldest != null) {
            finish(pending.oldest, reason);
        }
        lastOutputNs = lastReleaseNs = 0;
        timedReleaseNs = timedRenderNs = 0;
        echoesDisplayTime = false;
        metrics.onDiscardPending();
        screenTimes.pause();
        lastRenderRelease = null;
        presentJitter.clear();
        resetDisplayedIntervals();
    }

    synchronized void setDisplayedIntervalsEnabled(boolean enabled) {
        if (enabled == (displayedIntervals != null)) return;
        if (enabled) displayedIntervals = new DisplayedIntervals();
        resetDisplayedIntervals();
        if (!enabled) displayedIntervals = null;
    }

    synchronized void resetDisplayedIntervals() {
        if (displayedIntervals != null) displayedIntervals.reset(System.nanoTime());
    }

    /** The reports still in the queue follow the gap and can start the next window. */
    synchronized void onPresentReportsLost() {
        if (displayedIntervals != null) displayedIntervals.reset(0);
    }

    DisplayedIntervals.Reading displayedInterval(long nowNs) {
        DisplayedIntervals window;
        long generation;
        long[] samples;
        synchronized (this) {
            window = displayedIntervals;
            if (window == null) return DisplayedIntervals.UNAVAILABLE;
            generation = window.generation();
            samples = window.snapshot(nowNs);
        }
        return window.reading(generation, samples);
    }

    /** Records present intervals only while the overlay shows them; switching starts an empty window. */
    synchronized void setPresentJitterEnabled(boolean enabled) {
        presentJitter.setEnabled(enabled);
    }

    /** The last present intervals counted in vsyncs of vsyncNs, or null while disabled or empty. */
    synchronized PresentJitter.Snapshot presentJitter(long vsyncNs) {
        return presentJitter.snapshot(vsyncNs);
    }

    synchronized float takeDecodeTimeMs() {
        return metrics.takeDecodeTimeMs();
    }

    /**
     * Only new outputs since the last quality tick count. The existing ring bounds this scan;
     * observing it neither consumes overlay/CSV data nor allocates anything per decoded frame.
     */
    synchronized DecodeTiming takeDecodeTiming(long nowNs, int fps) {
        return metrics.takeDecodeTiming(nowNs, fps);
    }

    /** A reset/reconfigure must not carry evidence from the previous decoder workload. */
    synchronized void resetDecodeTiming() {
        metrics.resetDecodeTiming();
    }

    synchronized void onArtemisDecodeCounted(long ptsUs) {
        metrics.onArtemisDecodeCounted(ptsUs);
    }

    synchronized long getArtemisDecodeMs() {
        return metrics.getArtemisDecodeMs();
    }

    // Whole milliseconds counted since the last call; the caller divides by frames received.
    synchronized long takeArtemisDecodeMs() {
        return metrics.takeArtemisDecodeMs();
    }

    synchronized int getAverageDecoderLatency() {
        return metrics.getAverageDecoderLatency();
    }

    synchronized int getAverageEndToEndLatency() {
        return metrics.getAverageEndToEndLatency();
    }

    synchronized float[] getFrameRates(long nowNs) {
        return metrics.getFrameRates(nowNs);
    }

    synchronized long getPresentDrops() {
        return metrics.getPresentDrops();
    }

    /**
     * The share of the frames submitted for display in a settled FPS window that never reached the
     * screen, at most 100. A drop is mostly known only once its render callback timed out, so the
     * window is the FPS_WINDOW_NS of frames released up to CALLBACK_TIMEOUT_NS before the last
     * expire(): every frame in it is decided, and the drops (stamped at their release) and the frames
     * they are a share of cover the same time, whatever the frame rate did since. -1 without render
     * callbacks, where no drop can be seen, before such a window, or when the frame ring no longer
     * holds all of it.
     */
    synchronized float getDisplayDropPercent(long nowNs) {
        return metrics.getDisplayDropPercent(nowNs);
    }

    synchronized void expire(long nowNs) {
        metrics.noteExpire(nowNs);
        for (Frame frame = pending.oldest, next; frame != null; frame = next) {
            next = frame.newer;
            if (nowNs - (frame.awaitingRender ? frame.releaseNs : frame.inputNs) >= CALLBACK_TIMEOUT_NS) {
                // MediaCodec exposes no drop callback. Allow delayed render callbacks before estimating a drop.
                if (frame.awaitingRender) metrics.countPresentDrop(frame.releaseNs);
                finish(frame, frame.releaseNs != 0 ? "render_unobserved" : "output_unobserved");
            }
        }
    }

    private void finish(Frame frame, String status) {
        pending.remove(frame);
        if (frame.outputIndex != -1) {
            outputTable.remove(frame.outputIndex);
        }
        frame.status = status;
        Frame evicted = store.addCompleted(frame);
        if (evicted != null) {
            recycle(evicted);
        }
    }

    double[][] summarize() {
        return summarize(0, 0, false, false);
    }

    /** As summarize(), with each stage's median added as a fifth value: what the debug overlay shows. */
    double[][] summarizeWithMedian() {
        return summarize(0, 0, false, true);
    }

    /**
     * The averages of the overlay's Statistics lines: the last two seconds, as its decode time and host processing.
     * The last-N-frame summary keeps a stream's slow first pictures, or one spike, for ten seconds at 60 FPS.
     */
    double[][] summarizeForStatistics(long nowNs) {
        return summarizeRecent(nowNs, STATISTICS_WINDOW_NS);
    }

    // Unlike the overlay's last-N-frame summary, a diagnostic tick must not revive a stage
    // value from minutes ago simply because new frames arrived at a different stage.
    double[][] summarizeRecent(long nowNs, long windowNs) {
        return summarize(nowNs, Math.max(0, windowNs), true, false);
    }

    // Only the health and overlay readers share this scratch space. Frame callbacks never wait for sorting.
    private final FrameLatencyMetrics.Snapshot snapshot = new FrameLatencyMetrics.Snapshot();

    private double[][] summarize(long nowNs, long windowNs, boolean recentOnly, boolean median) {
        synchronized (snapshot) {
            synchronized (this) {
                metrics.snapshotSamples(snapshot, recentOnly);
            }
            return snapshot.summarize(nowNs, windowNs, recentOnly, median);
        }
    }

    synchronized void setLiveCsvCaptureEnabled(boolean enabled) {
        store.setTrackCsvRowsLost(enabled);
    }

    synchronized void resetCsvRowsLost() {
        store.resetCsvRowsLost();
    }

    synchronized long getCsvRowsLost() {
        return store.getCsvRowsLost();
    }

    synchronized boolean hasCompletedFrames() {
        return store.hasCompletedFrames();
    }

    long writeCsv(Writer writer) throws IOException {
        return writeCsv(writer, null);
    }

    // The clock offset is read once per flush, before the lock: it calls into native code that
    // takes its own lock, and one value is plenty for the few hundred ms a flush covers.
    // Returns the number of characters written; the CSV is ASCII, so that is also its byte count.
    long writeCsv(Writer writer, ClockOffsetSource clockOffset) throws IOException {
        CsvBatch batch = drainCsv(clockOffset, csvDrain, csvRows);
        long written = batch.write(writer);
        synchronized (this) {
            for (int i = 0; i < csvDrain.size(); i++) recycle(csvDrain.get(i));
        }
        csvDrain.clear();
        return written;
    }

    interface CsvBatch {
        long write(Writer writer) throws IOException;
    }

    /** Detach the last frames and sample the native clock before the decoder is released.
     * The writer owns these frames. They never return to the decoder's pool. */
    CsvBatch takeFinalCsv(ClockOffsetSource clockOffset) {
        return drainCsv(clockOffset, new ArrayList<>(), null);
    }

    private CsvBatch drainCsv(ClockOffsetSource clockOffset, ArrayList<Frame> frames, StringBuilder buffer) {
        long[] clock = new long[2];
        String clockColumns = clockOffset != null && clockOffset.read(clock) ?
                clock[0] + "," + clock[1] : ",";
        long lost;
        long dropped;
        long sampleNs = System.nanoTime();
        float[] rates;
        frames.clear();
        synchronized (this) {
            store.drainCompleted(frames);
            lost = store.getCsvRowsLost();
            dropped = metrics.getPresentDrops();
            rates = metrics.getFrameRates(sampleNs);
        }
        boolean variableRate = vrr;
        // Only values and drained frames escape. No renderer or native calls on the writer thread.
        return writer -> {
            String frameRates = String.format(Locale.ROOT, "%.2f,%.2f,", rates[0], rates[1]) +
                    (rates[2] < 0 ? "" : String.format(Locale.ROOT, "%.2f", rates[2]));
            StringBuilder rows = buffer == null ? new StringBuilder(16 * 1024) : buffer;
            rows.setLength(0);
            for (int i = 0; i < frames.size(); i++) {
                appendRow(rows, frames.get(i), variableRate, lost, dropped, sampleNs, frameRates, clockColumns);
            }
            if (rows.length() > 0) writer.append(rows);
            return rows.length();
        };
    }

    /** One frame's row with its line end. FrameLatencyCsvRowTest holds every character to what was written before. */
    static void appendRow(StringBuilder row, Frame frame, boolean vrr, long lost, long dropped, long sampleNs,
                          String frameRates, String clockColumns) {
        FrameLatencyCsv.appendRow(row, frame, vrr, lost, dropped, sampleNs, frameRates, clockColumns);
    }
}
