package com.limelight.utils;

import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/** Bounded, identifier-free observations. Findings describe evidence, not proven root causes. */
public final class StreamHealth {
    public static final long HISTORY_MS = 30_000;
    private static final int MAX_SAMPLES = 30;
    /** Stall starts are kept longer than samples so rhythms up to 10 minutes (4 beats) can show. */
    public static final long STALL_HISTORY_MS = 35 * 60_000;
    private static final int MAX_STALLS = 64;
    public enum Finding { NETWORK, DECODER, HOST, PRESENTATION, HEAT, PERIODIC, BURSTS }
    /**
     * BURSTS needs this many votes and a third of the samples. A sample with late frames is a vote,
     * but a run of consecutive late samples gives at most {@link #BURST_RUN_VOTES} unless it is
     * longer than {@link #BURST_LONG_RUN}: a launch or a switch to fullscreen holds frames back for
     * a few seconds in a row once, a Wi-Fi that bunches packets does it again and again, or without
     * a break. As nightjar-policy's health.rs.
     */
    public static final int BURST_MIN_VOTES = 6;
    /** The votes of one short run of late samples: one transition can never reach BURST_MIN_VOTES. */
    public static final int BURST_RUN_VOTES = 2;
    /** A run of late samples longer than this is no transition and votes in full. */
    public static final int BURST_LONG_RUN = 10;

    /**
     * Slow decoding beside late frames says nothing about the decoder: the pictures a burst brings together wait for
     * one another. Next to late seconds DECODER needs this many slow seconds, and three quarters of all: a decoder that
     * can't keep up is slow without a burst too.
     */
    public static final int DECODER_MIN_SLOW = 10;

    private static int runVotes(int run) {
        return run > BURST_LONG_RUN ? run : Math.min(run, BURST_RUN_VOTES);
    }

    /** What the stream tips read of a second besides the doctor's numbers. */
    public static final class Pictures {
        /** Nothing measured. */
        public static final Pictures NONE = new Pictures(-1, false, 0, 0, false);
        /** The usual time from the complete picture to the screen, or to Nightjar's hand-off; -1 when unknown. */
        public final float shownMs;
        public final boolean onScreen;
        /** All large pictures of the stream so far: their bytes, and the time from first packet to last. */
        public final long largeBytes, largeUs;
        /**
         * The heat was read. A device without a sensor always answers "cool", which does no harm: a tip needs one that
         * said "hot", and leaving out its cool evenings would make it look hot every time.
         */
        public final boolean thermalKnown;

        public Pictures(float shownMs, boolean onScreen, long largeBytes, long largeUs, boolean thermalKnown) {
            this.shownMs = shownMs;
            this.onScreen = onScreen;
            this.largeBytes = largeBytes;
            this.largeUs = largeUs;
            this.thermalKnown = thermalKnown;
        }
    }

    public static final class Sample {
        public final long atMs;
        public final boolean fresh;
        public final float budgetMs, lossPercent, jitterMs, decodeMs, hostP95Ms, displayP95Ms;
        public final float receivedFps, releasedFps, shownFps;
        public final int thermal;
        /** True when hostP95Ms runs to the last packet sent, as the host's timing reports measure it. */
        public final boolean hostIncludesSend;
        /** Frames of this tick that arrived late against the host's clock (LateFrames), -1 when unknown. */
        public final int lateFrames;
        /**
         * Decoded to on screen p95, the compositor and panel included, -1 when unknown. The presentation
         * finding judges it when known; display wait (displayP95Ms) ends at Nightjar's hand-off.
         */
        public final float screenP95Ms;
        public final Pictures pictures;
        /** The router keeps leaving its channel ({@link LateFrames#channelScan}), null when it does not. */
        public final ChannelScan.Beat channelScan;
        public Sample(long atMs, boolean fresh, int fps, float lossPercent, float jitterMs,
                      float decodeMs, float hostP95Ms, float displayP95Ms,
                      float receivedFps, float releasedFps, float shownFps, int thermal,
                      boolean hostIncludesSend) {
            this(atMs, fresh, fps, lossPercent, jitterMs, decodeMs, hostP95Ms, displayP95Ms, receivedFps,
                    releasedFps, shownFps, thermal, hostIncludesSend, -1);
        }
        public Sample(long atMs, boolean fresh, int fps, float lossPercent, float jitterMs,
                      float decodeMs, float hostP95Ms, float displayP95Ms,
                      float receivedFps, float releasedFps, float shownFps, int thermal,
                      boolean hostIncludesSend, int lateFrames) {
            this(atMs, fresh, fps, lossPercent, jitterMs, decodeMs, hostP95Ms, displayP95Ms, receivedFps,
                    releasedFps, shownFps, thermal, hostIncludesSend, lateFrames, -1);
        }
        public Sample(long atMs, boolean fresh, int fps, float lossPercent, float jitterMs,
                      float decodeMs, float hostP95Ms, float displayP95Ms,
                      float receivedFps, float releasedFps, float shownFps, int thermal,
                      boolean hostIncludesSend, int lateFrames, float screenP95Ms) {
            this(atMs, fresh, fps, lossPercent, jitterMs, decodeMs, hostP95Ms, displayP95Ms, receivedFps,
                    releasedFps, shownFps, thermal, hostIncludesSend, lateFrames, screenP95Ms, Pictures.NONE, null);
        }
        public Sample(long atMs, boolean fresh, int fps, float lossPercent, float jitterMs,
                      float decodeMs, float hostP95Ms, float displayP95Ms,
                      float receivedFps, float releasedFps, float shownFps, int thermal,
                      boolean hostIncludesSend, int lateFrames, float screenP95Ms, Pictures pictures,
                      ChannelScan.Beat channelScan) {
            this.pictures = pictures;
            this.channelScan = channelScan;
            this.lateFrames = lateFrames;
            this.screenP95Ms = screenP95Ms;
            this.atMs = atMs;
            this.fresh = fresh;
            this.budgetMs = fps > 0 ? 1000f / fps : Float.NaN;
            this.lossPercent = lossPercent;
            this.jitterMs = jitterMs;
            this.decodeMs = decodeMs;
            this.hostP95Ms = hostP95Ms;
            this.displayP95Ms = displayP95Ms;
            this.receivedFps = receivedFps;
            this.releasedFps = releasedFps;
            this.shownFps = shownFps;
            this.thermal = thermal;
            this.hostIncludesSend = hostIncludesSend;
        }
    }

    public static final class Report {
        public final List<Finding> findings;
        public final int samples;
        public final boolean recent;
        public final float worstLossPercent, worstDecodeMs, worstHostP95Ms, worstDisplayP95Ms;
        /** Network stalls started in the last {@link #STALL_HISTORY_MS}, and their rhythm (0 when none). */
        public final int stalls;
        public final long stallPeriodMs;
        /** True when worstHostP95Ms comes from a sample whose host time includes the send. */
        public final boolean hostIncludesSend;
        /** Counted samples with late frames, the evidence of BURSTS. */
        public final int lateSamples;
        /** The router keeps leaving its Wi-Fi channel, as of the last sample; null when it does not. */
        public final ChannelScan.Beat channelScan;
        private Report(List<Finding> findings, int samples, boolean recent, float loss,
                       float decode, float host, float display, int stalls, long stallPeriodMs,
                       boolean hostIncludesSend, int lateSamples, ChannelScan.Beat channelScan) {
            this.channelScan = channelScan;
            this.findings = Collections.unmodifiableList(findings);
            this.lateSamples = lateSamples;
            this.samples = samples;
            this.recent = recent;
            this.stalls = stalls;
            this.stallPeriodMs = stallPeriodMs;
            this.hostIncludesSend = hostIncludesSend;
            worstLossPercent = loss; worstDecodeMs = decode;
            worstHostP95Ms = host; worstDisplayP95Ms = display;
        }
        public boolean canSuggestBitrate() {
            return recent && findings.contains(Finding.NETWORK);
        }
    }

    private final ArrayDeque<Sample> samples = new ArrayDeque<>();
    private final long[] stallStarts = new long[MAX_STALLS];
    private int stallCount;
    private long lastStallMs = Long.MIN_VALUE / 2;
    private long stallPeriodMs;

    public synchronized void add(Sample sample) {
        if (!samples.isEmpty() && sample.atMs - samples.getLast().atMs < 900) return;
        expire(sample.atMs);
        while (samples.size() >= MAX_SAMPLES) samples.removeFirst();
        samples.addLast(sample);
        if (sample.fresh && Float.isFinite(sample.budgetMs) && networkEvidence(sample)) {
            if (sample.atMs - lastStallMs > PeriodicStalls.BURST_GAP_MS) {
                if (stallCount == MAX_STALLS) System.arraycopy(stallStarts, 1, stallStarts, 0, --stallCount);
                stallStarts[stallCount++] = sample.atMs;
                stallPeriodMs = PeriodicStalls.periodMs(stallStarts, stallCount);
            }
            lastStallMs = sample.atMs;
        }
    }

    private void expire(long nowMs) {
        while (!samples.isEmpty() && nowMs - samples.getFirst().atMs > HISTORY_MS) samples.removeFirst();
        int old = 0;
        while (old < stallCount && nowMs - stallStarts[old] > STALL_HISTORY_MS) old++;
        if (old > 0) {
            System.arraycopy(stallStarts, old, stallStarts, 0, stallCount - old);
            stallCount -= old;
            stallPeriodMs = PeriodicStalls.periodMs(stallStarts, stallCount);
        }
    }

    /** The rhythm of recent network stalls in ms, or 0. Cheap: updated only when a stall starts or expires. */
    public synchronized long stallPeriodMs() {
        return stallPeriodMs;
    }

    private static boolean networkEvidence(Sample s) {
        return (valid(s.lossPercent) && s.lossPercent >= 2) ||
                (valid(s.jitterMs) && s.jitterMs >= Math.max(8, s.budgetMs));
    }

    /** The same six seconds of moving video and network-only diagnosis as the desktop. */
    public synchronized boolean sustainedLoss(long nowMs) {
        Sample last = samples.peekLast();
        if (last == null || !last.fresh || !(last.lossPercent > 0)) return false;
        Report report = report(nowMs);
        if (!report.canSuggestBitrate()) return false;
        for (Finding finding : report.findings) {
            if (finding != Finding.NETWORK && finding != Finding.BURSTS) return false;
        }
        int hits = 0;
        for (Sample sample : samples) {
            if (nowMs - sample.atMs < 6_000 && sample.fresh && networkEvidence(sample)) hits++;
        }
        return com.limelight.nvstream.jni.NightjarPolicyJni.canSmoothLoss(
                report.samples, hits, last.lossPercent, last.receivedFps);
    }

    public synchronized Report report(long nowMs) {
        expire(nowMs);
        int[] votes = new int[Finding.values().length];
        int valid = 0;
        float loss = -1, decode = -1, host = -1, display = -1;
        boolean hostIncludesSend = false;
        // Burst votes per run of late samples (lateSamples keeps every late sample).
        int burstVotes = 0, run = 0;
        int slowBesideBursts = 0;
        Sample[] ticks = samples.toArray(new Sample[0]);
        for (int at = 0; at < ticks.length; at++) {
            Sample s = ticks[at];
            if (!s.fresh || !Float.isFinite(s.budgetMs)) continue;
            valid++;
            if (valid(s.lossPercent)) loss = Math.max(loss, s.lossPercent);
            if (valid(s.decodeMs)) decode = Math.max(decode, s.decodeMs);
            if (valid(s.hostP95Ms) && s.hostP95Ms >= host) {
                host = s.hostP95Ms;
                hostIncludesSend = s.hostIncludesSend;
            }
            if (valid(s.displayP95Ms)) display = Math.max(display, s.displayP95Ms);
            if (networkEvidence(s)) votes[Finding.NETWORK.ordinal()]++;
            if (valid(s.decodeMs) && s.decodeMs >= s.budgetMs) {
                // The decoder's window and the late frames' one end apart, and a frame waits for its timing report:
                // the seconds beside a burst can carry its trace too.
                if (late(ticks, at - 1) || late(ticks, at) || late(ticks, at + 1)) slowBesideBursts++;
                else votes[Finding.DECODER.ordinal()]++;
            }
            // The PC's steps overlap: a long way through them is delay. It falls behind only when pictures are missing too.
            boolean keptUp = valid(s.receivedFps) && s.receivedFps * s.budgetMs >= 950;
            if (!keptUp && valid(s.hostP95Ms) && s.hostP95Ms >= s.budgetMs * 1.25f) votes[Finding.HOST.ordinal()]++;
            // Compare observed stages, not requested FPS: a static/VRR desktop is not a dropped-frame fault.
            float waitP95Ms = valid(s.screenP95Ms) ? s.screenP95Ms : s.displayP95Ms;
            if (valid(s.shownFps) && valid(s.releasedFps) && valid(waitP95Ms) && s.releasedFps >= 10 &&
                    s.shownFps < s.releasedFps * .85f && waitP95Ms > s.budgetMs * 2) {
                votes[Finding.PRESENTATION.ordinal()]++;
            }
            if (s.thermal >= 2) votes[Finding.HEAT.ordinal()]++;
            if (s.lateFrames > 0) {
                votes[Finding.BURSTS.ordinal()]++;
                run++;
            } else {
                burstVotes += runVotes(run);
                run = 0;
            }
        }
        burstVotes += runVotes(run);
        int slow = votes[Finding.DECODER.ordinal()] + slowBesideBursts;
        if (slow >= DECODER_MIN_SLOW && slow * 4 >= valid * 3) votes[Finding.DECODER.ordinal()] = slow;
        int bursts = Math.max(BURST_MIN_VOTES, (valid + 2) / 3);
        List<Finding> findings = new ArrayList<>();
        if (valid >= 3) for (Finding finding : Finding.values()) {
            boolean burst = finding == Finding.BURSTS;
            if ((burst ? burstVotes : votes[finding.ordinal()]) >= (burst ? bursts : 2)) findings.add(finding);
        }
        // A rhythm spans minutes, so it stands on its own rather than on the last 30 seconds.
        ChannelScan.Beat channelScan = samples.isEmpty() ? null : samples.getLast().channelScan;
        if (stallPeriodMs > 0 || channelScan != null) findings.add(Finding.PERIODIC);
        boolean recent = !samples.isEmpty() && samples.getLast().fresh && nowMs - samples.getLast().atMs <= 2500;
        return new Report(findings, valid, recent, loss, decode, host, display, stallCount, stallPeriodMs,
                hostIncludesSend, votes[Finding.BURSTS.ordinal()], channelScan);
    }

    private static boolean late(Sample[] ticks, int at) {
        return at >= 0 && at < ticks.length && ticks[at].lateFrames > 0;
    }

    private static boolean valid(float value) { return Float.isFinite(value) && value >= 0; }
}
