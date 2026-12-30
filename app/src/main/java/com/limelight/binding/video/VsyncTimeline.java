package com.limelight.binding.video;

/**
 * The display timeline from Android 13's per-frame vsync data (Choreographer.FrameData), in
 * place of {@code Display.getPresentationDeadlineNanos()} and the app vsync offset.
 *
 * Those two are fixed values from the display's configuration. SurfaceFlinger's own timeline
 * says, for each vsync, when a frame queued now will be presented and by when it must be queued
 * for that: the preferred frame timeline's expected presentation time and deadline. The grid
 * anchor and the latch deadline (how long before its vsync a buffer must be queued) come from
 * those two numbers here, so a device whose configured values are off still gets frames aimed at
 * the latch it really has. Values that cannot be right are rejected and the fixed ones stay.
 */
final class VsyncTimeline {
    private VsyncTimeline() {
    }

    /** A deadline more than this many refreshes before its vsync is not plausible. */
    static final int MAX_DEADLINE_REFRESHES = 3;

    /**
     * The latest vsync on the grid through expectedPresentNs that is not after frameTimeNs: a vsync
     * that has happened when the callback runs, as the fixed-offset path gives. Returns 0 when the
     * values cannot be a timeline (no interval, or a presentation time before the frame time).
     */
    static long anchorNs(long expectedPresentNs, long frameTimeNs, long intervalNs) {
        if (intervalNs <= 0 || expectedPresentNs <= 0 || frameTimeNs <= 0 || expectedPresentNs < frameTimeNs) {
            return 0;
        }
        long ahead = expectedPresentNs - frameTimeNs;
        long intervals = (ahead + intervalNs - 1) / intervalNs;
        return expectedPresentNs - intervals * intervalNs;
    }

    /**
     * How long before its vsync a buffer must be queued to make it: the expected presentation
     * time less the deadline. Returns -1 when that is negative or more than
     * {@link #MAX_DEADLINE_REFRESHES} refreshes, which no real timeline has.
     */
    static long deadlineLeadNs(long expectedPresentNs, long deadlineNs, long intervalNs) {
        if (intervalNs <= 0 || expectedPresentNs <= 0 || deadlineNs <= 0) return -1;
        long lead = expectedPresentNs - deadlineNs;
        return lead >= 0 && lead <= MAX_DEADLINE_REFRESHES * intervalNs ? lead : -1;
    }

    /** Whether a new lead differs enough from the one last logged to log it again. */
    static boolean worthLogging(long loggedLeadNs, long leadNs) {
        return loggedLeadNs < 0 || Math.abs(leadNs - loggedLeadNs) >= 1_000_000;
    }

    static boolean freshAtPanelRate(long releaseNs, long sampleNs, long intervalNs, long leadNs, long frameNs) {
        return intervalNs > 0 && intervalNs <= 1_000_000_000L && leadNs > 0 &&
                Math.abs(frameNs - intervalNs) <= intervalNs / 200 &&
                sampleNs > 0 && releaseNs >= sampleNs && releaseNs - sampleNs <= 2 * intervalNs;
    }

    /**
     * Whether the frame callbacks really come one interval apart. The interval is the display mode's own, its fastest:
     * a screen that saves power shows 60 pictures a second inside a 120 Hz mode without telling anyone. A turn planned
     * between two of its refreshes does not exist. Guarded by the renderer's vsyncMonitor.
     */
    static final class Spacing {
        /** So many in a row prove the interval or refute it. A single late callback does neither. */
        static final int PROOF = 3;
        private long previousNs;
        private int run;
        private boolean verified;

        void reset() {
            previousNs = 0;
            run = 0;
            verified = false;
        }

        boolean verified() {
            return verified;
        }

        /** The next callback's frame time. True when this one ended a verified spacing. */
        boolean ends(long frameTimeNs, long intervalNs) {
            long spacingNs = frameTimeNs - previousNs;
            boolean first = previousNs == 0;
            // The same vsync twice says nothing.
            if (!first && spacingNs == 0) return false;
            previousNs = frameTimeNs;
            if (first) return false;
            boolean matches = intervalNs > 0 && Math.abs(spacingNs - intervalNs) <= intervalNs / 10;
            if (matches == verified) {
                run = 0;
                return false;
            }
            if (++run < PROOF) return false;
            run = 0;
            verified = matches;
            return !matches;
        }
    }

    // At 120 Hz (including fractional rates) and faster, a single contested turn
    // costs at most 8.5 ms. On slower panels require sustained trouble first.
    static final long MAX_SHORT_TURN_NS = 8_500_000L;

    /**
     * Two adjacent MediaCodec releases can land on the same side of one latch even when the
     * stream and display have the same rate. SurfaceFlinger then replaces the first buffer.
     * Watch the unpaced releases, so assigning turns during recovery cannot hide the problem
     * or keep the recovery active on its own. Guarded by the renderer's vsyncMonitor.
     */
    static final class LatchConflicts {
        // One bit per unpaced output, newest at the low end. A short burst can
        // straddle the deadline on every other frame, even on a healthy stream.
        // Require conflicts across both halves of the last 64 outputs and at
        // least one in eight overall before trading latency for separate turns.
        private static final int START_CONFLICTS = Long.SIZE / 8;
        private static final int KEEP_CONFLICTS = START_CONFLICTS / 2;
        private long conflictHistory;
        private long previousTurnNs;
        private long previousReleaseNs;
        private long lastConflictNs;
        private boolean recovering;

        void reset() {
            conflictHistory = 0;
            previousTurnNs = previousReleaseNs = lastConflictNs = 0;
            recovering = false;
        }

        /** The live lead to use for recovery, or zero to keep releasing immediately. */
        long recoveryLeadNs(long releaseNs, long anchorNs, long intervalNs, long leadNs, long frameNs) {
            if (!freshAtPanelRate(releaseNs, anchorNs, intervalNs, leadNs, frameNs)) {
                reset();
                return 0;
            }
            long spacingNs = releaseNs - previousReleaseNs;
            if (spacingNs <= 0 || spacingNs > 2 * intervalNs) reset();
            // Readiness is sampled before the buffer crosses MediaCodec. Allow a small
            // fraction of a refresh for that handoff, capped even on slower displays.
            long dueNs = leadNs + Math.min(intervalNs / 16, 500_000L);
            long turnNs = releaseNs + dueNs +
                    MediaCodecVsyncPacer.latchSlackNs(releaseNs, anchorNs, intervalNs, dueNs);
            long sinceNs = releaseNs - lastConflictNs;
            if (sinceNs >= Math.min(30 * intervalNs, 250_000_000L)) {
                conflictHistory = 0;
                recovering = false;
            }
            conflictHistory <<= 1;
            // Ignore a decoder draining several outputs at once. Only near-frame-spaced
            // releases that straddle the latch indicate recurring phase jitter.
            if (previousTurnNs != 0 && spacingNs >= 2 * intervalNs / 3 &&
                    Math.abs(turnNs - previousTurnNs) < intervalNs / 2) {
                conflictHistory |= 1L;
                // Still require a recent pair. One late frame after a burst cannot start a hold.
                if (sinceNs <= 16 * intervalNs && (conflictHistory >>> (Long.SIZE / 2)) != 0 &&
                        Long.bitCount(conflictHistory) >= START_CONFLICTS) {
                    recovering = true;
                }
                lastConflictNs = releaseNs;
            } else if (recovering && Long.bitCount(conflictHistory) < KEEP_CONFLICTS) {
                // Hysteresis prevents switching on and off as individual conflicts age out.
                recovering = false;
            }
            previousReleaseNs = releaseNs;
            previousTurnNs = turnNs;
            return recovering ? dueNs : 0;
        }
    }
}
