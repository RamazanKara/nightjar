package com.limelight.binding.video;

import android.app.Activity;
import android.app.Application;
import android.hardware.display.DisplayManager;
import android.media.MediaCodec;
import android.media.MediaFormat;
import android.view.Display;

import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadows.ShadowDisplayManager;
import org.robolectric.shadows.ShadowMediaCodec;
import org.robolectric.shadows.ShadowSystemClock;
import org.robolectric.util.ReflectionHelpers;

import java.lang.reflect.Field;
import java.time.Duration;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

import static org.junit.Assert.*;

/** The phase lock report with Real VRR (host frame times), as with lowest latency. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class,
        shadows = {MediaCodecPhaseReportTest.SlackBridge.class, MediaCodecPhaseReportTest.OneFrameCodec.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class MediaCodecPhaseReportTest {
    private static final long VSYNC_NS = 1_000_000_000L;
    private static final long INTERVAL_NS = 10_000_000L;
    private static final long DEADLINE_NS = 2_000_000L;

    @Before public void resetBridge() {
        SlackBridge.slacks.clear();
        SlackBridge.intervals.clear();
        SlackBridge.hostClockSchedules = 0;
        SlackBridge.gridSchedules = 0;
        SlackBridge.hostClockOffsetNs = 0;
        SlackBridge.lastScheduledPresentNs = 0;
        SlackBridge.phaseResets = 0;
        SlackBridge.phaseReleases = 0;
        OneFrameCodec.onHandoff = null;
    }

    @Test public void fastPanelSeparatesTheFirstRealCollisionAndKeepsReportingReadiness() throws Exception {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            for (int rate : new int[] {119_880, 120_000, 144_000, 240_000}) {
                SlackBridge.slacks.clear();
                MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
                renderer.setStreamFrameRateMilliHz(rate);
                renderer.refreshSlotsEnabled = true;
                long period = 1_000_000_000_000L / rate;
                renderer.vsyncIntervalNs = period;
                renderer.videoDecoder = MediaCodec.createDecoderByType("video/avc");
                try {
                    long lastStamp = 0;
                    for (int i = 0; i < 120; i++) {
                        long tick = VSYNC_NS + (i + 1) * period;
                        boolean late = i % 2 == 0;
                        long ready = tick + (late ? 200_000 : -700_000);
                        long anchor = late ? tick : tick - period;
                        renderer.onFrameTimeline(anchor, anchor + 2 * period, anchor + period);
                        long stamp = releaseOutput(renderer, i, ready);
                        assertTrue("timestamps must advance", stamp > lastStamp);
                        lastStamp = stamp;
                        // The first member of each pair misses its deadline. Both
                        // would land on the same refresh if released immediately.
                        long earliest = tick + (late ? 2 : 1) * period;
                        long turn = Math.max(earliest, RefreshSlots.firstVsyncNs(stamp, anchor, period, 0));
                        assertEquals("one turn per output at " + rate + ", frame " + i, tick + 2 * period, turn);
                        assertEquals(ready + (late ? 0 : period), renderer.frameLatencyStats.lastCaptureSubmitNs);
                        assertEquals(late ? period - 200_000 : 700_000, SlackBridge.slacks.get(i).longValue());
                    }
                } finally {
                    renderer.videoDecoder.release();
                }
            }
        }
    }

    @Test public void aFrameAtTheLatchProtectsThePreviousBufferWithoutASecondHold() {
        long period = 8_333_333L;
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
            renderer.setStreamFrameRateMilliHz(120_000);
            renderer.vsyncIntervalNs = period;
            renderer.refreshSlotsEnabled = true;
            renderer.onFrameTimeline(VSYNC_NS, VSYNC_NS + 2 * period, VSYNC_NS + period);
            long first = VSYNC_NS + 2_000_000;
            assertEquals(first, renderer.vsyncPacer.latencyDisplayNs(first));
            // A buffer slightly after the nominal deadline can still be latched
            // for the previous frame's turn. Mark its own earliest turn explicitly.
            long next = VSYNC_NS + period + 40_000;
            long stamp = renderer.vsyncPacer.latencyDisplayNs(next);
            assertEquals(VSYNC_NS + 3 * period - period / 2, stamp);
            assertEquals(next, renderer.vsyncPacer.refreshSlotHandoffNs(next, stamp));
            long sync = VSYNC_NS + 2 * period;
            renderer.onFrameTimeline(sync, sync + 2 * period, sync + period);
            long clear = sync + 5_000_000;
            assertEquals(clear, renderer.vsyncPacer.latencyDisplayNs(clear));
        }
    }

    @Test public void fastPanelAgesTheCallbackIndependentlyOfItsEarlierGridAnchor() {
        long period = 8_333_333L;
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
            renderer.setStreamFrameRateMilliHz(120_000);
            renderer.vsyncIntervalNs = period;
            renderer.refreshSlotsEnabled = true;
            // The callback came just before the next refresh. Its grid anchor
            // is almost a full period older than the sample itself.
            long sample = VSYNC_NS + period - 100_000;
            long present = VSYNC_NS + 3 * period;
            renderer.onFrameTimeline(sample, present, present - period / 2);
            assertEquals(VSYNC_NS, renderer.vsyncTimeNs);
            long first = present - period - period / 2 + 200_000;
            assertEquals(first, renderer.vsyncPacer.latencyDisplayNs(first));
            long next = present - period / 2 - 700_000;
            long stamp = renderer.vsyncPacer.latencyDisplayNs(next);
            assertEquals(present + period - period / 2, stamp);
            assertEquals(next + period, renderer.vsyncPacer.refreshSlotHandoffNs(next, stamp));
            // The same spacing one turn later must not extend an expired sample.
            assertEquals(next + period, renderer.vsyncPacer.latencyDisplayNs(next + period));
        }
    }

    @Test public void fastPanelLeavesOnTimeSwipesImmediateAndForgetsStaleTurns() {
        long period = 8_333_333L;
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
            renderer.setStreamFrameRateMilliHz(120_000);
            renderer.vsyncIntervalNs = period;
            renderer.refreshSlotsEnabled = true;
            renderer.hostPhaseLock = false;
            for (int i = 0; i < 120; i++) {
                long sync = VSYNC_NS + i * period;
                renderer.onFrameTimeline(sync, sync + 2 * period, sync + period);
                long ready = sync + period - (i % 2 == 0 ? 100_000 : 700_000);
                assertEquals("both sides still make their own latch", ready, renderer.vsyncPacer.latencyDisplayNs(ready));
            }
            for (int mode = 0; mode < 9; mode++) {
                long sync = VSYNC_NS + (130 + mode * 10) * period;
                renderer.onFrameTimeline(sync, sync + 2 * period, sync + period);
                long first = sync + 100_000;
                assertEquals(first, renderer.vsyncPacer.latencyDisplayNs(first));
                long next = sync + period - 700_000;
                switch (mode) {
                    case 0: renderer.vsyncPacer.resetPacingOnRecovery(); break;
                    case 1: renderer.outputHasArrSupport = true; renderer.prefs.vrr = true; break;
                    case 2: renderer.prefs.vrr = true; break;
                    case 3: renderer.refreshSlotsEnabled = false; break;
                    case 4: renderer.vsyncPacer.doFrame(sync); break;
                    case 5: renderer.setStreamFrameRateMilliHz(90_000); break;
                    case 6: next = first + 200_000; break; // Decoder drain.
                    case 7: renderer.onFrameTimeline(sync, sync + 2 * period, sync + period / 4); break;
                    default: next += 3 * period; break; // Stale callback.
                }
                long stamp = renderer.vsyncPacer.latencyDisplayNs(next);
                assertEquals("mode " + mode, next, stamp);
                assertEquals(next, renderer.vsyncPacer.refreshSlotHandoffNs(next, stamp));
                renderer.outputHasArrSupport = renderer.prefs.vrr = false;
                renderer.refreshSlotsEnabled = true;
                renderer.setStreamFrameRateMilliHz(120_000);
            }
        }
    }

    @Test public void changingDeadlineCannotStretchAOneRefreshHoldIntoTwo() {
        long period = 8_333_333L;
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
            renderer.setStreamFrameRateMilliHz(120_000);
            renderer.vsyncIntervalNs = period;
            renderer.refreshSlotsEnabled = true;
            renderer.onFrameTimeline(VSYNC_NS, VSYNC_NS + 2 * period, VSYNC_NS + period);
            renderer.vsyncPacer.latencyDisplayNs(VSYNC_NS + period / 10);
            renderer.vsyncPacer.latencyDisplayNs(VSYNC_NS + 7 * period / 10);
            long third = VSYNC_NS + 21 * period / 20;
            long stamp = renderer.vsyncPacer.latencyDisplayNs(third);
            assertEquals(third + period, renderer.vsyncPacer.refreshSlotHandoffNs(third, stamp));
            // A shorter lead moves the next reachable refresh backwards even
            // though the change is below the half-period timeline reset threshold.
            long present = VSYNC_NS + 3 * period;
            renderer.onFrameTimeline(VSYNC_NS + period, present, present - 3 * period / 5);
            long fourth = VSYNC_NS + 27 * period / 20;
            stamp = renderer.vsyncPacer.latencyDisplayNs(fourth);
            assertEquals(fourth, renderer.vsyncPacer.refreshSlotHandoffNs(fourth, stamp));
            assertEquals(fourth, stamp);
        }
    }

    @Test public void earlyRecoveryAfterAJitterSpikeIsBoundedToOneTurnAndExpires() {
        long period = 8_333_333L;
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
            renderer.setStreamFrameRateMilliHz(120_000);
            renderer.vsyncIntervalNs = period;
            renderer.refreshSlotsEnabled = true;
            renderer.onFrameTimeline(VSYNC_NS, VSYNC_NS + 2 * period, VSYNC_NS + period);
            long first = VSYNC_NS + 100_000;
            assertEquals(first, renderer.vsyncPacer.latencyDisplayNs(first));
            for (int i = 0; i < 50; i++) {
                long tick = VSYNC_NS + i * period;
                renderer.onFrameTimeline(tick, tick + 2 * period, tick + period);
                // Back to a steady cadence with more than half a turn to spare.
                // The first recovery frame would still overwrite its predecessor.
                long ready = tick + period / 3;
                long stamp = renderer.vsyncPacer.latencyDisplayNs(ready);
                long hold = renderer.vsyncPacer.refreshSlotHandoffNs(ready, stamp) - ready;
                assertEquals(i * period < 300_000_000L ? period : 0L, hold);
                if (i == 0) assertEquals(tick + 3 * period - period / 2, stamp);
                if (i == 49) assertEquals(ready, stamp);
            }
        }
    }

    @Test public void drainedBurstTakesTheCurrentTurnEvenWhenItArrivesHalfARefreshLater() {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            long period = 8_333_333L;
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
            renderer.setStreamFrameRateMilliHz(120_000);
            renderer.vsyncIntervalNs = period;
            renderer.refreshSlotsEnabled = true;
            renderer.onFrameTimeline(VSYNC_NS, VSYNC_NS + 2 * period, VSYNC_NS + period);
            long first = VSYNC_NS + 100_000L;
            assertEquals(first, renderer.vsyncPacer.latencyDisplayNs(first));
            long newest = VSYNC_NS + period / 2;
            assertEquals(newest, renderer.vsyncPacer.latencyDisplayNs(newest, true));

            long held = renderer.vsyncPacer.latencyDisplayNs(newest + period / 3);
            assertTrue(held > newest + period);
            assertEquals(held + 1, renderer.vsyncPacer.latencyDisplayNs(newest + period / 2, true));
        }
    }

    @Test public void highRefreshLongLeadKeepsNextTurnSeparateFromPendingHeldTurn() {
        // Reproduces Retroid Pocket 6 (120 Hz, 8.33 ms refresh, 10.42 ms presentation lead > 1 refresh):
        // after a burst frame is held onto V+3, the next on-time frame targeting V+4 arrives while
        // previousTargetNs (V+2.5) is still in the future. It must keep its own V+4 target (V+3.5)
        // instead of clamping to previousTargetNs + 1 (which would overwrite V+3 in SurfaceFlinger).
        long period = 8_333_333L;
        long leadNs = 10_420_000L;
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
            renderer.setStreamFrameRateMilliHz(120_000);
            renderer.vsyncIntervalNs = period;
            renderer.refreshSlotsEnabled = true;
            long present = VSYNC_NS + 2 * period;
            renderer.onFrameTimeline(VSYNC_NS, present, present - leadNs);

            // Frame 1 at V+0.0p -> earliest V+2p, immediate.
            long f1 = VSYNC_NS + 100_000L;
            assertEquals(f1, renderer.vsyncPacer.latencyDisplayNs(f1));

            // Frame 2 (burst) at V+0.4p -> collides with V+2p, held to V+3p (target = V+2.5p).
            long f2 = VSYNC_NS + 3_300_000L;
            long stamp2 = renderer.vsyncPacer.latencyDisplayNs(f2);
            long expected2 = VSYNC_NS + 3 * period - period / 2;
            assertEquals(expected2, stamp2);
            assertEquals(f2 + period, renderer.vsyncPacer.refreshSlotHandoffNs(f2, stamp2));

            // Frame 3 (normal) at V+1.8p -> earliest V+4p (hold = 0), while stamp2 (V+2.5p) > f3!
            long sync2 = VSYNC_NS + period;
            long present2 = sync2 + 2 * period;
            renderer.onFrameTimeline(sync2, present2, present2 - leadNs);
            long f3 = VSYNC_NS + period + 6_700_000L;
            assertTrue("previousTargetNs is still ahead of f3", stamp2 > f3);
            long stamp3 = renderer.vsyncPacer.latencyDisplayNs(f3);
            long expected3 = VSYNC_NS + 4 * period - period / 2;
            assertEquals("must target V+4p, never stamp2 + 1 ns", expected3, stamp3);
            assertEquals("no extra hold beyond earliest reachable V+4p",
                    f3, renderer.vsyncPacer.refreshSlotHandoffNs(f3, stamp3));

            // Subsequent on-time turns whose previous planned target is still ahead of releaseNs
            // (because presentation deadline > one refresh) must keep stamping distinct vsync
            // turns instead of clamping to previousTargetNs + 1 and colliding in SurfaceFlinger.
            long sync3 = VSYNC_NS + 2 * period;
            renderer.onFrameTimeline(sync3, sync3 + 2 * period, sync3 + 2 * period - leadNs);
            long f4 = sync3 + 6_700_000L;
            assertTrue("expected3 is still ahead of f4", expected3 > f4);
            long stamp4 = renderer.vsyncPacer.latencyDisplayNs(f4);
            long expected4 = VSYNC_NS + 5 * period - period / 2;
            assertEquals("must keep distinct V+5p turn instead of colliding with V+4p", expected4, stamp4);
            assertEquals("no extra hold beyond earliest reachable V+5p",
                    f4, renderer.vsyncPacer.refreshSlotHandoffNs(f4, stamp4));

            long sync4 = VSYNC_NS + 3 * period;
            renderer.onFrameTimeline(sync4, sync4 + 2 * period, sync4 + 2 * period - leadNs);
            long f5 = sync4 + 6_700_000L;
            assertTrue("expected4 is still ahead of f5", expected4 > f5);
            long stamp5 = renderer.vsyncPacer.latencyDisplayNs(f5);
            long expected5 = VSYNC_NS + 6 * period - period / 2;
            assertEquals("must keep distinct V+6p turn instead of colliding with V+5p", expected5, stamp5);
            assertTrue("stamped turns stay strictly spaced by one refresh",
                    stamp4 - stamp3 == period && stamp5 - stamp4 == period);
        }
    }

    @Test public void liveDeadlineDropAfterProtectedTurnNeverReversesHeldTimestamp() {
        // Reproduces H11 counterexample: after Frame 3 keeps V+4p on a 10.42 ms lead,
        // a live presentation-deadline drop to 5.30 ms resets latency history while
        // Frame 4 retains the timestamp floor and Frame 5 enters a held turn.
        // Every emitted timestamp must remain strictly monotonic.
        long period = 8_333_333L;
        long longLeadNs = 10_420_000L;
        long shortLeadNs = 5_300_000L;
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
            renderer.setStreamFrameRateMilliHz(120_000);
            renderer.vsyncIntervalNs = period;
            renderer.refreshSlotsEnabled = true;

            renderer.onFrameTimeline(VSYNC_NS, VSYNC_NS + 2 * period, VSYNC_NS + 2 * period - longLeadNs);
            long s1 = renderer.vsyncPacer.latencyDisplayNs(VSYNC_NS + 100_000L);
            long s2 = renderer.vsyncPacer.latencyDisplayNs(VSYNC_NS + 3_300_000L);
            long s3 = renderer.vsyncPacer.latencyDisplayNs(VSYNC_NS + 15_033_333L);

            long sync2 = VSYNC_NS + 2 * period;
            renderer.onFrameTimeline(sync2, sync2 + 2 * period, sync2 + 2 * period - shortLeadNs);
            long s4 = renderer.vsyncPacer.latencyDisplayNs(VSYNC_NS + 17_200_000L);
            long s5 = renderer.vsyncPacer.latencyDisplayNs(VSYNC_NS + 19_400_000L);

            assertTrue("s2 must follow s1", s2 > s1);
            assertTrue("s3 must follow s2", s3 > s2);
            assertTrue("s4 must follow s3", s4 > s3);
            assertTrue("s5 (" + s5 + ") must not reverse behind s4 (" + s4 + ")", s5 > s4);
        }
    }

    @Test public void fastPanelBurstRestartAfterAHeldTurnDoesNotReverseTimestamp() {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            for (int rate : new int[] {120_000, 144_000}) {
                long period = 1_000_000_000_000L / rate;
                MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
                renderer.setStreamFrameRateMilliHz(rate);
                renderer.vsyncIntervalNs = period;
                renderer.refreshSlotsEnabled = true;
                renderer.onFrameTimeline(VSYNC_NS, VSYNC_NS + 2 * period, VSYNC_NS + period);
                long first = VSYNC_NS + 100_000L;
                assertEquals(first, renderer.vsyncPacer.latencyDisplayNs(first));
                // Second frame lands before the same latch -> held one refresh in the future.
                long heldReady = VSYNC_NS + period / 2;
                long heldStamp = renderer.vsyncPacer.latencyDisplayNs(heldReady);
                assertTrue("held frame must be stamped ahead of readiness at " + rate, heldStamp > heldReady + period);
                // Tight decoder-drain burst (< interval / 4) triggers restart while heldStamp is still pending.
                long burstReady = heldReady + 200_000L;
                long burstStamp = renderer.vsyncPacer.latencyDisplayNs(burstReady);
                assertEquals("tight burst after a held turn must not reverse timestamp at " + rate,
                        heldStamp + 1, burstStamp);
            }
        }
    }

    /**
     * Nightjar #379: when the stream runs faster than Android's reported display mode (e.g. 90 fps
     * on a 60 Hz-reporting TV), Real VRR / PC frame times still paces via HostFrameClock without
     * 60 Hz vsync grid clamping or 60 Hz phase reports, while VRR-off stays immediate.
     */
    @Test public void realVrrAboveReportedDisplayRefreshPacesOnHostClockWithoutGridOrPhaseReports() throws Exception {
        long interval60 = 16_666_667L;
        int[] modes = {
                PreferenceConfiguration.FRAME_PACING_MIN_LATENCY,
                PreferenceConfiguration.FRAME_PACING_BALANCED,
                PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS,
                PreferenceConfiguration.FRAME_PACING_CAP_FPS
        };
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            for (boolean hostFrameTimes : new boolean[] {false, true}) {
                for (int mode : modes) {
                    SlackBridge.slacks.clear();
                    SlackBridge.intervals.clear();
                    SlackBridge.hostClockSchedules = 0;
                    SlackBridge.gridSchedules = 0;
                    SlackBridge.hostClockOffsetNs = 4_000_000L;
                    SlackBridge.lastScheduledPresentNs = 0;

                    MediaCodecDecoderRenderer renderer = renderer(controller.get(), hostFrameTimes);
                    PreferenceConfiguration prefs = ReflectionHelpers.getField(renderer, "prefs");
                    prefs.framePacing = mode;
                    prefs.vrr = hostFrameTimes;
                    renderer.setStreamFrameRateMilliHz(90_000);
                    ReflectionHelpers.setField(renderer, "vsyncTimeNs", VSYNC_NS);
                    ReflectionHelpers.setField(renderer, "vsyncIntervalNs", interval60);
                    ReflectionHelpers.setField(renderer, "vsyncPresentationDeadlineNs", DEADLINE_NS);
                    ReflectionHelpers.setField(renderer, "outputVsyncAvailable", true);
                    ReflectionHelpers.setField(renderer, "outputHasArrSupport", false);
                    HostFrameClock clock = ReflectionHelpers.getField(renderer, "hostFrameClock");
                    ReflectionHelpers.setField(clock, "scheduling", hostFrameTimes);
                    clock.onQueued(1L, 11_111L);
                    renderer.videoDecoder = MediaCodec.createDecoderByType("video/avc");
                    try {
                        assertTrue(renderer.vsyncPacer.streamExceedsDisplayRefresh());
                        long ready = VSYNC_NS + 5_000_000L;
                        long stamp = releaseOutput(renderer, 0, ready);
                        String label = "hostFrameTimes=" + hostFrameTimes + ", mode=" + mode;
                        assertTrue(label + ": must not send 60 Hz phase reports", SlackBridge.slacks.isEmpty());
                        assertEquals(label + ": must not quantize onto 60 Hz grid", 0, SlackBridge.gridSchedules);
                        if (hostFrameTimes) {
                            assertEquals(label + ": must pace via HostFrameClock", 1, SlackBridge.hostClockSchedules);
                            assertEquals(label + ": must release at host-clock timestamp",
                                    SlackBridge.lastScheduledPresentNs, stamp);
                        } else {
                            assertEquals(label + ": VRR-off must stay immediate", 0, SlackBridge.hostClockSchedules);
                            assertEquals(label + ": VRR-off must release immediately", ready, stamp);
                        }
                    } finally {
                        renderer.videoDecoder.release();
                    }
                }
            }
        }
    }

    @Test public void longerTurnsNeedRepeatedDeadlineConflictsToSeparateLowestLatencyFrames() throws Exception {
        checkLatencyConflicts(false);
        checkLatencyConflicts(true);
    }

    private static void checkLatencyConflicts(boolean hostTakesReports) throws Exception {
        SlackBridge.slacks.clear();
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
            renderer.setStreamFrameRateMilliHz(100_000);
            renderer.hostPhaseLock = hostTakesReports;
            renderer.refreshSlotsEnabled = true;
            renderer.vsyncIntervalNs = INTERVAL_NS;
            renderer.videoDecoder = MediaCodec.createDecoderByType("video/avc");
            try {
                for (int i = 0; i < 96; i++) {
                    long sync = VSYNC_NS + i * INTERVAL_NS;
                    long latch = sync + INTERVAL_NS - DEADLINE_NS;
                    renderer.onFrameTimeline(sync, sync + INTERVAL_NS, latch);
                    // The preceding frame just missed the latch, so its successor
                    // can replace it even though releases are nearly a frame apart.
                    long ready = latch - (i < 60 ? (i % 2 == 0 ? 100_000 : 700_000) : 3_000_000);
                    long stamp = releaseOutput(renderer, i, ready);
                    if (i < 33 || i >= 86) {
                        assertEquals("direct before repeated conflicts and once clear", ready, stamp);
                        assertEquals(ready, renderer.frameLatencyStats.lastCaptureSubmitNs);
                    } else if (i >= 34 && i < 60) {
                        assertEquals("one turn per output", sync + 2 * INTERVAL_NS - INTERVAL_NS / 2, stamp);
                        long hold = i % 2 == 0 ? 0 : INTERVAL_NS;
                        assertEquals("count only the extra turn", ready + hold, renderer.frameLatencyStats.lastCaptureSubmitNs);
                    }
                }
                assertEquals(hostTakesReports ? 96 : 0, SlackBridge.slacks.size());
                if (hostTakesReports) {
                    assertEquals("phase uses readiness, including during recovery", 100_000L,
                            SlackBridge.slacks.get(36).longValue());
                    assertEquals(700_000L, SlackBridge.slacks.get(37).longValue());
                }
            } finally {
                renderer.videoDecoder.release();
            }
        }
    }

    @Test public void latencyRecoveryNeedsALiveFixedTimelineAndResetsAfterAFlush() {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
            renderer.setStreamFrameRateMilliHz(100_000);
            renderer.vsyncIntervalNs = INTERVAL_NS;
            renderer.refreshSlotsEnabled = true;
            renderer.hostPhaseLock = false;
            // Each condition lasts long enough to trigger recovery on an eligible timeline.
            for (int i = 0; i < 7 * 40; i++) {
                int window = i / 40;
                int frame = i % 40;
                long sync = VSYNC_NS + i * INTERVAL_NS;
                long latch = sync + INTERVAL_NS - DEADLINE_NS;
                long ready = latch - (i % 2 == 0 ? 100_000 : 700_000);
                renderer.outputHasArrSupport = window == 0;
                renderer.prefs.vrr = window == 0 || window == 1;
                renderer.refreshSlotsEnabled = window != 2;
                if (window == 3) renderer.vsyncPacer.doFrame(sync);
                else renderer.onFrameTimeline(sync, sync + INTERVAL_NS, latch);
                if (window == 5 && frame == 0) renderer.vsyncPacer.resetPacingOnRecovery();
                if (window == 6 && frame == 0) renderer.setStreamFrameRateMilliHz(50_000);
                boolean recovery = (window == 4 || window == 5) && frame >= 33;
                long stamp = renderer.vsyncPacer.latencyDisplayNs(ready);
                // The first slot takes the earliest turn. A timestamp half a period
                // before it may be in the past on displays with a short latch lead.
                long firstSlot = sync + INTERVAL_NS / 2;
                long expected = frame == 33 ? firstSlot : firstSlot + INTERVAL_NS;
                assertEquals("frame " + i, recovery ? expected : ready, stamp);
                if (!recovery) assertEquals(ready, renderer.vsyncPacer.refreshSlotHandoffNs(ready, stamp));
            }
        }
    }

    @Test public void latencyReportsTheSameReadyPhaseWhenTheCodecHandoffBlocks() throws Exception {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
            renderer.setStreamFrameRateMilliHz(100_000);
            samplePhase(renderer);
            renderer.videoDecoder = MediaCodec.createDecoderByType("video/avc");
            try {
                long[] handoffDelays = {0, 4_000_000L, 6_000_000L, 0};
                for (int i = 0; i < handoffDelays.length; i++) {
                    long ready = VSYNC_NS + i * INTERVAL_NS + 5_000_000L;
                    long delay = handoffDelays[i];
                    renderer.vsyncTimeNs = VSYNC_NS + i * INTERVAL_NS;
                    // The handoff can cross the latch and even the next callback.
                    // The decoder provided every frame at precisely the same phase.
                    OneFrameCodec.onHandoff = () -> {
                        renderer.testClockNs = ready + delay;
                        renderer.vsyncTimeNs = renderer.testClockNs - renderer.testClockNs % INTERVAL_NS;
                    };
                    releaseOutput(renderer, i, ready);
                }
                assertEquals(Collections.nCopies(handoffDelays.length, 3_000_000L), SlackBridge.slacks);
            } finally {
                OneFrameCodec.onHandoff = null;
                renderer.videoDecoder.release();
            }
        }
    }

    /**
     * The PC aims only nine in ten outputs safely ahead of the time it is told, and with one refresh for each
     * picture every late one shows, so Balanced and Smoothest report an earlier one, on every screen (#291). Lowest
     * latency reports the real one, and in no mode does the output itself get another refresh for it.
     */
    @Test public void balancedAndSmoothestAskThePcForRoomBeforeTheLatchAndTimeNothingByIt() throws Exception {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            for (int hz : new int[] {60, 90, 120, 144, 480}) {
                long period = 1_000_000_000L / hz;
                for (int pacing : new int[] {PreferenceConfiguration.FRAME_PACING_MIN_LATENCY,
                        PreferenceConfiguration.FRAME_PACING_BALANCED, PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS}) {
                    String what = "pacing " + pacing + " at " + hz + " Hz";
                    SlackBridge.slacks.clear();
                    MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
                    renderer.prefs.framePacing = pacing;
                    renderer.prefs.fractionalVsync = false;
                    renderer.setStreamFrameRateMilliHz(hz * 1000);
                    renderer.refreshSlotsEnabled = true;
                    renderer.vsyncIntervalNs = period;
                    renderer.videoDecoder = MediaCodec.createDecoderByType("video/avc");
                    try {
                        renderer.onFrameTimeline(VSYNC_NS, VSYNC_NS + period, VSYNC_NS + period - DEADLINE_NS / 2);
                        long latch = VSYNC_NS + period - DEADLINE_NS / 2;
                        // 0.7 ms before the latch: with a real deadline 2 ms earlier it would wait for the next refresh.
                        long stamp = releaseOutput(renderer, 0, latch - 700_000L);
                        // The half millisecond on top is for the way to the compositor; Balanced counts it from 120 Hz on.
                        long room = pacing == PreferenceConfiguration.FRAME_PACING_MIN_LATENCY ? 0 : Math.min(period / 2,
                                pacing == PreferenceConfiguration.FRAME_PACING_BALANCED && hz < 120 ? 2_000_000L : 2_500_000L);
                        long slack = Math.floorMod(700_000L - room, period);
                        assertEquals(what, 1, SlackBridge.slacks.size());
                        assertEquals(what, slack, SlackBridge.slacks.get(0), 2);
                        assertEquals(what, room, renderer.vsyncPacer.reportedRoomNs());
                        if (pacing != PreferenceConfiguration.FRAME_PACING_MIN_LATENCY) {
                            assertEquals(what, VSYNC_NS + period - period / 2, stamp, 2);
                        }
                    } finally {
                        renderer.videoDecoder.release();
                    }
                }
            }
        }
        assertEquals("Timed to your screen: ready 3.50 ms before its refresh",
                MediaCodecOverlayReport.formatReadyLine(1500, MediaCodecVsyncPacer.TURN_ROOM_NS));
        assertEquals("Timed to your screen: ready 1.50 ms before its refresh", MediaCodecOverlayReport.formatReadyLine(1500, 0));
    }

    /**
     * The reserve stays: in Smoothest on every screen by its uses, in Balanced while outputs need it, without a limit from
     * 120 Hz on. On a slower one Balanced has used up what it may add after about 17 seconds here and goes by the clock until
     * half of that is made up for. What the reserve cost on a faster screen counts too: from 120 to 90 Hz under a running
     * stream, Balanced goes by the clock for about 2,500 outputs first. The PC is told the earlier deadline on all of them.
     */
    @Test public void onlyBalancedBelow120HzLimitsTheDelayOfTheReserveItKeeps() throws Exception {
        for (int pacing : new int[] {PreferenceConfiguration.FRAME_PACING_BALANCED, PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS}) {
            try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create();
                 RefreshSlots expected = new RefreshSlots()) {
                MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
                renderer.prefs.framePacing = pacing;
                renderer.prefs.fractionalVsync = false;
                renderer.refreshSlotsEnabled = true;
                renderer.streamDisplay = controller.get().getWindowManager().getDefaultDisplay();
                renderer.videoDecoder = MediaCodec.createDecoderByType("video/avc");
                int index = 0;
                long tick = VSYNC_NS;
                for (float hz : new float[] {60f, 120f, 90f, 119.88f, 120.00001f}) {
                    String what = "pacing " + pacing + " at " + hz + " Hz, output ";
                    boolean limited = pacing == PreferenceConfiguration.FRAME_PACING_BALANCED && hz < 119;
                    int outputs = hz <= 90 || hz == 120f ? 3_000 : 640, reserved = 0;
                    List<Integer> changes = new ArrayList<>();
                    showAt(renderer, hz);
                    long period = renderer.vsyncIntervalNs;
                    assertEquals(1e9 / hz, period, 1);
                    SlackBridge.slacks.clear();
                    try (RefreshSlots clock = new RefreshSlots()) {
                        RefreshSlots.Slot slot = new RefreshSlots.Slot(), byClock = new RefreshSlots.Slot();
                        boolean keeps = !limited || expected.affordsReserve();
                        for (int i = 0; i < outputs; i++) {
                            tick += period;
                            renderer.onFrameTimeline(tick, tick + period, tick + period - DEADLINE_NS);
                            // A millisecond before the latch, but one every 2.5 s that misses it by one.
                            long ahead = i % Math.round(hz * 2.5f) == 20 ? -1_000_000L : 1_000_000L;
                            long ready = tick + period - DEADLINE_NS - ahead;
                            long stamp = releaseOutput(renderer, index++, ready);
                            long handoff = limited ? 0 : MediaCodecVsyncPacer.TURN_HANDOFF_NS;
                            long deadline = renderer.vsyncPresentationDeadlineNs + handoff;
                            if (keeps != (!limited || expected.affordsReserve())) {
                                keeps = !keeps;
                                changes.add(i);
                            }
                            expected.plan(ready, renderer.vsyncTimeNs, period, deadline,
                                    pacing == PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS ? RefreshSlots.AFTER_USE :
                                            keeps ? RefreshSlots.WHILE_NEEDED : RefreshSlots.BY_CLOCK, slot);
                            clock.plan(ready, renderer.vsyncTimeNs, period, deadline, RefreshSlots.BY_CLOCK, byClock);
                            assertEquals(what + i, slot.targetNs, stamp);
                            if (stamp != byClock.targetNs) reserved++;
                            assertEquals(what + i, Math.floorMod(ahead - MediaCodecVsyncPacer.TURN_ROOM_NS - handoff, period),
                                    SlackBridge.slacks.get(i), 2);
                        }
                    }
                    assertTrue(what + "reserved " + reserved, reserved > 150);
                    assertEquals(what + changes, limited ? 1 : 0, changes.size());
                    if (limited) assertEquals(what + "changes the rule", hz == 60f ? 17 * 60 : 2_570, changes.get(0), 120);
                }
                renderer.videoDecoder.release();
            }
        }
    }

    /** The screen changes its mode, as Android tells it, and the stream follows. */
    private static void showAt(MediaCodecDecoderRenderer renderer, float hz) {
        Display display = renderer.streamDisplay;
        ShadowDisplayManager.setSupportedModes(display.getDisplayId(), ReflectionHelpers.callConstructor(Display.Mode.class,
                ReflectionHelpers.ClassParameter.from(int.class, display.getMode().getModeId()),
                ReflectionHelpers.ClassParameter.from(int.class, 1080), ReflectionHelpers.ClassParameter.from(int.class, 1920),
                ReflectionHelpers.ClassParameter.from(float.class, hz)));
        DisplayManager.DisplayListener listener = ReflectionHelpers.getField(renderer, "displayListener");
        listener.onDisplayChanged(display.getDisplayId());
        renderer.setStreamFrameRateMilliHz(Math.round(hz * 1000));
    }

    @Test public void pcFrameTimesReportsThePhaseWithRoomBeforeTheLatch() {
        for (boolean hostFrameTimes : new boolean[] {false, true}) {
            try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
                MediaCodecDecoderRenderer renderer = renderer(controller.get(), hostFrameTimes);
                assertEquals("the scheduler places frames only with host frame times", hostFrameTimes,
                        FramePacingPolicy.schedulesFrames(hostFrameTimes, PreferenceConfiguration.FRAME_PACING_MIN_LATENCY));
                SlackBridge.slacks.clear();
                SlackBridge.intervals.clear();
                samplePhase(renderer);
                // Ready 5 ms after a vsync: 3 ms before the next latch deadline, and the scheduler
                // asks for 1 ms more room before it.
                report(renderer, VSYNC_NS + 5_000_000L);
                long expected = hostFrameTimes ? 3_000_000L - MediaCodecDecoderRenderer.SCHEDULED_LATCH_ROOM_NS : 3_000_000L;
                assertEquals(Collections.singletonList(expected), SlackBridge.slacks);
                assertEquals(Collections.singletonList(INTERVAL_NS), SlackBridge.intervals);
            }
        }
    }

    @Test public void pcFrameTimesStillSkipsAdaptiveRefreshUpscalingAndAMissingVsync() throws Exception {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), true);
            samplePhase(renderer);

            ReflectionHelpers.setField(renderer, "outputHasArrSupport", true);
            report(renderer, VSYNC_NS + 5_000_000L);
            assertEquals("VRR off pins a fixed refresh on an ARR panel (nightjar#382)",
                    Collections.singletonList(3_000_000L - MediaCodecDecoderRenderer.SCHEDULED_LATCH_ROOM_NS), SlackBridge.slacks);
            SlackBridge.slacks.clear();
            SlackBridge.intervals.clear();
            renderer.prefs.vrr = true;
            report(renderer, VSYNC_NS + 5_000_000L);
            assertTrue("active ARR with VRR on has no fixed latch", SlackBridge.slacks.isEmpty());
            SlackBridge.slacks.clear();
            SlackBridge.intervals.clear();
            renderer.prefs.vrr = false;
            ReflectionHelpers.setField(renderer, "outputHasArrSupport", false);

            ReflectionHelpers.setField(renderer, "upscaler", unconstructed(GlesUpscaler.class));
            report(renderer, VSYNC_NS + 5_000_000L);
            assertTrue("an upscaled frame is not display-ready", SlackBridge.slacks.isEmpty());
            ReflectionHelpers.setField(renderer, "upscaler", null);

            ReflectionHelpers.setField(renderer, "outputVsyncAvailable", false);
            report(renderer, VSYNC_NS + 5_000_000L);
            assertTrue("no vsync of the output display", SlackBridge.slacks.isEmpty());
            ReflectionHelpers.setField(renderer, "outputVsyncAvailable", true);

            ReflectionHelpers.setField(renderer, "vsyncTimeNs", 0L);
            report(renderer, VSYNC_NS + 5_000_000L);
            assertTrue("no phase before the first vsync", SlackBridge.slacks.isEmpty());

            samplePhase(renderer);
            report(renderer, VSYNC_NS + 5_000_000L);
            assertEquals("reported once nothing stops it",
                    Collections.singletonList(3_000_000L - MediaCodecDecoderRenderer.SCHEDULED_LATCH_ROOM_NS), SlackBridge.slacks);
        }
    }

    @Test public void aScheduledFrameReportsThePhaseOfItsReadyTimeNotOfItsDueTime() throws Exception {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            ShadowSystemClock.advanceBy(Duration.ofSeconds(2));
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), true);
            renderer.setStreamFrameRateMilliHz(60_000);
            OneFrameCodec.renderer = renderer;
            OneFrameCodec.stats = ReflectionHelpers.getField(renderer, "frameLatencyStats");
            OneFrameCodec.dequeues = OneFrameCodec.dropped = 0;
            OneFrameCodec.releasedAtNs = OneFrameCodec.dueNs = 0;
            MediaCodec codec = MediaCodec.createDecoderByType("video/avc");
            try {
                ReflectionHelpers.setField(renderer, "videoDecoder", codec);
                // Refreshes long enough that the test's own delays stay inside one, and schedule
                // on the grid so dueNs carries the scheduled presentation lead (deadlineNs).
                long vsyncNs = System.nanoTime();
                long intervalNs = 10_000_000_000L;
                long deadlineNs = 4_000_000_000L;
                HostFrameClock clock = ReflectionHelpers.getField(renderer, "hostFrameClock");
                ReflectionHelpers.setField(clock, "scheduling", true);
                clock.onQueued(1, 1000);
                ReflectionHelpers.setField(renderer, "vsyncTimeNs", vsyncNs);
                ReflectionHelpers.setField(renderer, "vsyncIntervalNs", intervalNs);
                ReflectionHelpers.setField(renderer, "vsyncPresentationDeadlineNs", deadlineNs);
                ReflectionHelpers.callInstanceMethod(renderer, "startRendererThread");
                Thread thread = ReflectionHelpers.getField(renderer, "rendererThread");
                thread.join(5000);
                assertFalse("Renderer did not finish its output turn", thread.isAlive());

                assertEquals(0, OneFrameCodec.dropped);
                assertTrue("released ahead of its due time",
                        OneFrameCodec.dueNs - OneFrameCodec.releasedAtNs > deadlineNs / 2);
                assertEquals(1, SlackBridge.slacks.size());
                long slackNs = SlackBridge.slacks.get(0);
                // Ready after starting the renderer and by the time the codec gets the frame.
                long latchNs = deadlineNs + MediaCodecDecoderRenderer.SCHEDULED_LATCH_ROOM_NS;
                assertTrue("slack " + slackNs, slackNs <= MediaCodecDecoderRenderer.latchSlackNs(
                        vsyncNs, vsyncNs, intervalNs, latchNs));
                assertTrue("slack " + slackNs, slackNs >= MediaCodecDecoderRenderer.latchSlackNs(
                        OneFrameCodec.releasedAtNs, vsyncNs, intervalNs, latchNs));
            } finally {
                renderer.stop();
                codec.release();
            }
        }
    }

    @Test public void fractionalVsyncHoldsNothingWithVrrChosenOnADisplayWithoutArr() {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
            PreferenceConfiguration prefs = ReflectionHelpers.getField(renderer, "prefs");
            prefs.fractionalVsync = true;
            renderer.setStreamFrameRateMilliHz(60_000);
            ReflectionHelpers.setField(renderer, "vsyncIntervalNs", 8_333_333L);
            ReflectionHelpers.setField(renderer, "outputHasArrSupport", false);
            assertEquals("VRR off: 60 fps on 120 Hz holds 2 refreshes", 2, heldRefreshes(renderer));
            prefs.vrr = true;
            assertEquals("VRR on: nothing holds", 1, heldRefreshes(renderer));
            prefs.vrr = false;
            ReflectionHelpers.setField(renderer, "outputHasArrSupport", true);
            assertEquals("ARR panel with VRR off pins fixed 120 Hz and holds 2 refreshes (nightjar#382)",
                    2, heldRefreshes(renderer));
            prefs.vrr = true;
            assertEquals("active ARR with VRR on holds nothing", 1, heldRefreshes(renderer));
        }
    }

    @Test public void arrPanelWithVrrOffProtectsFastPanelCollisionsWhileVrrOnStandsAside() {
        long period = 8_333_333L;
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
            renderer.setStreamFrameRateMilliHz(120_000);
            renderer.vsyncIntervalNs = period;
            renderer.refreshSlotsEnabled = true;
            renderer.outputHasArrSupport = true;
            renderer.prefs.vrr = false;

            renderer.onFrameTimeline(VSYNC_NS, VSYNC_NS + 2 * period, VSYNC_NS + period);
            long first = VSYNC_NS + 2_000_000L;
            assertEquals(first, renderer.vsyncPacer.latencyDisplayNs(first));
            // Second frame arrives just past the nominal deadline on a 120 Hz ARR panel with VRR off:
            // latch recovery must still protect the previous buffer with an explicit turn (nightjar#382).
            long colliding = VSYNC_NS + period + 40_000L;
            long protectedStamp = renderer.vsyncPacer.latencyDisplayNs(colliding);
            assertNotEquals("VRR off on an ARR panel must run 1:1 latch recovery", colliding, protectedStamp);

            // With VRR on, active ARR stands aside and leaves release immediate.
            renderer.prefs.vrr = true;
            long vrrStamp = renderer.vsyncPacer.latencyDisplayNs(colliding + period);
            assertEquals("VRR on must skip fixed-grid latch recovery on ARR panels", colliding + period, vrrStamp);
        }
    }

    /**
     * Smoothest video and Balanced with FPS limit at 60 fps on 120 Hz, Fractional V-Sync off: each frame is
     * stamped half a refresh ahead of its own turn, up to a stream frame past the first refresh it can make,
     * while Low latency's hold follows the setting and releases at once. A disabled refresh grid,
     * VRR or a missing vsync keeps the untimed release at the stream's rate.
     */
    @Test public void smoothPacingHoldsAnEarlyFrameForItsTurnWhateverFractionalVsyncSays() {
        long interval = 8_333_333L;
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            for (int mode : new int[] {PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS,
                    PreferenceConfiguration.FRAME_PACING_CAP_FPS}) {
                String name = "mode " + mode;
                MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
                PreferenceConfiguration prefs = ReflectionHelpers.getField(renderer, "prefs");
                prefs.framePacing = mode;
                prefs.fractionalVsync = false;
                renderer.refreshSlotsEnabled = true;
                renderer.setStreamFrameRateMilliHz(60_000);
                ReflectionHelpers.setField(renderer, "outputHasArrSupport", false);
                ReflectionHelpers.setField(renderer, "vsyncTimeNs", VSYNC_NS);
                ReflectionHelpers.setField(renderer, "vsyncIntervalNs", interval);
                ReflectionHelpers.setField(renderer, "vsyncPresentationDeadlineNs", DEADLINE_NS);
                long release = VSYNC_NS + 3 * interval + 1_000_000L;
                long earliest = MediaCodecDecoderRenderer.nextVsyncTimeNs(release, VSYNC_NS, interval, DEADLINE_NS);
                assertEquals(name, earliest - interval / 2, smoothDisplayNs(renderer, release));
                assertEquals(name, earliest + 2 * interval - interval / 2, smoothDisplayNs(renderer, release + 1_000_000L));
                assertEquals(name + ": the third of a burst takes the second's refresh",
                        earliest + 2 * interval - interval / 2, smoothDisplayNs(renderer, release + 2_000_000L));
                assertEquals("the phase report aims at the turns", 2,
                        ReflectionHelpers.<Integer>getField(renderer, "heldAnchorRefreshes").intValue());
                long lowest = ReflectionHelpers.callInstanceMethod(renderer, "heldDisplayNs",
                        ReflectionHelpers.ClassParameter.from(long.class, release));
                assertEquals(name + ": Low latency's hold follows the setting", release, lowest);

                renderer.vsyncIntervalNs = 16_666_667L;
                renderer.refreshSlotsEnabled = false;
                assertEquals(name + " without refresh slots", 0L, smoothDisplayNs(renderer, release));
                renderer.refreshSlotsEnabled = true;
                prefs.vrr = true;
                assertEquals(name + " with VRR", 0L, smoothDisplayNs(renderer, release));
                prefs.vrr = false;
                renderer.hostFrameTimes = true;
                assertEquals(name + " with host frame times", 0L, smoothDisplayNs(renderer, release));
                renderer.hostFrameTimes = false;
                if (mode == PreferenceConfiguration.FRAME_PACING_CAP_FPS) {
                    assertEquals("FPS limit keeps its untimed release", 0L, smoothDisplayNs(renderer, release));
                }
                renderer.vsyncTimeNs = 0L;
                assertEquals(name + " before a vsync", 0L, smoothDisplayNs(renderer, release));
                renderer.vsyncIntervalNs = interval;
                assertEquals(name + " before a 120 Hz vsync", 0L, smoothDisplayNs(renderer, release));
                renderer.vsyncTimeNs = VSYNC_NS;
                prefs.vrr = true;
                assertEquals(name + " with VRR at 120 Hz", 0L, smoothDisplayNs(renderer, release));
            }
        }
    }

    /** A burst on a 60 Hz TV fills two consecutive refreshes, with at most one extra refresh of delay. */
    @Test public void smoothestAtPanelRateStampsTheCodecAndAccountsOnlyForTheExtraHold() throws Exception {
        long interval = 16_666_667L;
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = smoothRenderer(controller.get(), interval);
            renderer.refreshSlotsEnabled = true;
            renderer.prefs.fractionalVsync = false;
            renderer.vsyncPresentationDeadlineNs = 15_666_667L;
            renderer.videoDecoder = MediaCodec.createDecoderByType("video/avc");
            try {
                long release = VSYNC_NS + 3_000_000L;
                long first = VSYNC_NS + 2 * interval - interval / 2;
                assertEquals(first, releaseOutput(renderer, 0, release));
                assertEquals("first available refresh", release, renderer.frameLatencyStats.lastCaptureSubmitNs);
                long second = release + 1_000_000L;
                assertEquals(first + interval, releaseOutput(renderer, 1, second));
                assertEquals("one extra refresh", second + interval, renderer.frameLatencyStats.lastCaptureSubmitNs);
                assertEquals("the third frame shares the second's refresh", first + interval,
                        releaseOutput(renderer, 2, release + 2_000_000L));
                assertEquals("a later frame resumes at the first available refresh", first + 5 * interval,
                        releaseOutput(renderer, 3, release + 5 * interval));
            } finally {
                renderer.videoDecoder.release();
            }
        }
    }

    /** The codec receives a timestamp at 1:1 and 2:1, and an immediate release above the screen rate. */
    @Test public void smoothestReleasesTheFrameStampedForItsTurn() throws Exception {
        long interval = 8_333_333L;
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            for (int fps : new int[] {60, 120, 144}) {
                MediaCodecDecoderRenderer renderer = smoothRenderer(controller.get(), interval);
                renderer.refreshSlotsEnabled = true;
                renderer.setStreamFrameRateMilliHz(fps * 1000);
                renderer.videoDecoder = MediaCodec.createDecoderByType("video/avc");
                try {
                    long release = VSYNC_NS + 3_000_000L;
                    long expected = fps > 120 ? release : VSYNC_NS + interval - interval / 2;
                    assertEquals(fps + " fps on 120 Hz", expected, releaseOutput(renderer, 0, release));
                    if (fps == 120) {
                        renderer.refreshSlotsEnabled = false;
                        assertEquals("debug switch restores untimed release", 0L,
                                releaseOutput(renderer, 1, release + interval));
                    }
                } finally {
                    renderer.videoDecoder.release();
                }
            }
        }
    }

    /**
     * At the screen's own rate no output of Ultra low latency waits: neither when every other one just misses the
     * latch, nor behind a late one, nor in a burst, on a fixed screen or an adaptive one with VRR off. The
     * PC goes on hearing when each was ready, and the ones the next output replaced are counted.
     */
    @Test public void ultraLowLatencyHandsEveryOutputOverAtOnce() throws Exception {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            for (int rate : new int[] {60_000, 90_000, 119_880, 120_000, 144_000, 240_000}) {
                for (boolean hostTakesReports : new boolean[] {false, true}) {
                    SlackBridge.slacks.clear();
                    long period = 1_000_000_000_000L / rate;
                    long lead = period / 4;
                    MediaCodecDecoderRenderer renderer = ultraRenderer(controller.get(), rate, period);
                    renderer.hostPhaseLock = hostTakesReports;
                    renderer.outputHasArrSupport = rate == 144_000;
                    renderer.videoDecoder = MediaCodec.createDecoderByType("video/avc");
                    try {
                        for (int i = 0; i < 120; i++) {
                            long sync = VSYNC_NS + i * period;
                            renderer.onFrameTimeline(sync, sync + period, sync + period - lead);
                            // Frames 40 to 43 come behind a late one, in the last quarter of the refresh.
                            long ready = sync + (i >= 40 && i < 44 ? 3 * period / 4 + (i - 40) * period / 32 + 1 :
                                    period - lead - (i % 2 == 0 ? -period / 80 : period / 12));
                            assertEquals("frame " + i + " at " + rate, ready, releaseOutput(renderer, i, ready));
                            assertEquals(ready, renderer.frameLatencyStats.lastCaptureSubmitNs);
                        }
                        assertEquals(hostTakesReports ? 120 : 0, SlackBridge.slacks.size());
                        if (hostTakesReports) {
                            assertEquals("just missed", period - period / 80, SlackBridge.slacks.get(0), 1);
                            assertEquals("just in time", period / 12, SlackBridge.slacks.get(1), 1);
                        }
                        assertEquals(120, renderer.shownAtOnce.pictures());
                        // Every other output meets the one before it, but 41 and 43 have a refresh to themselves.
                        assertEquals(58, renderer.shownAtOnce.unseen());
                        assertEquals("nothing is planned", 0, renderer.refreshSlots.planned());
                    } finally {
                        renderer.videoDecoder.release();
                    }
                }
            }
        }
    }

    /**
     * 60 fps on 120 Hz with Fractional V-Sync on, also with the Retroid's lead of more than a refresh: Low latency
     * holds each picture for its turn and tells the PC the time to that. Ultra low latency holds none, and tells
     * it the time to the next refresh a picture can make.
     */
    @Test public void ultraLowLatencyReportsTheNextRefreshWhereLowLatencyHoldsForTheTurn() throws Exception {
        long period = 8_333_333L;
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            for (long lead : new long[] {2_000_000L, 10_420_000L}) {
                for (boolean ultra : new boolean[] {false, true}) {
                    SlackBridge.slacks.clear();
                    SlackBridge.intervals.clear();
                    MediaCodecDecoderRenderer renderer = ultraRenderer(controller.get(), 60_000, period);
                    renderer.prefs.ultraLowLatency = ultra;
                    renderer.prefs.fractionalVsync = true;
                    renderer.videoDecoder = MediaCodec.createDecoderByType("video/avc");
                    int held = 0;
                    try {
                        for (int i = 0; i < 60; i++) {
                            long sync = VSYNC_NS + 2 * i * period;
                            renderer.onFrameTimeline(sync, sync + 2 * period, sync + 2 * period - lead);
                            // Every third comes a refresh late.
                            long ready = sync + 1_000_000L + (i % 3 == 2 ? period : 0);
                            long shown = releaseOutput(renderer, i, ready);
                            if (shown > ready) held++;
                            if (!ultra) continue;
                            assertEquals("frame " + i, ready, shown);
                            assertEquals(period, SlackBridge.intervals.get(i).longValue());
                            long due = ready + lead - VSYNC_NS;
                            assertEquals((due / period + 1) * period - due, SlackBridge.slacks.get(i), 1);
                        }
                    } finally {
                        renderer.videoDecoder.release();
                    }
                    if (ultra) {
                        assertEquals(1, renderer.heldAnchorRefreshes);
                        assertEquals("every third shows the one before again", 20, renderer.shownAtOnce.late());
                        assertEquals(0, renderer.shownAtOnce.unseen());
                    } else {
                        assertTrue("Low latency waits as before: " + held, held > 0);
                        assertEquals(2 * period, SlackBridge.intervals.get(59), 1);
                        assertEquals("only Ultra low latency counts so", 0, renderer.shownAtOnce.pictures());
                    }
                }
            }
        }
    }

    /** With Variable refresh rate on the screen follows the pictures, whatever pacing is chosen. */
    @Test public void ultraLowLatencyAddsNothingUnderVariableRefreshRate() throws Exception {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = ultraRenderer(controller.get(), 60_000, 8_333_333L);
            renderer.prefs.vrr = true;
            renderer.outputHasArrSupport = true;
            renderer.vsyncTimeNs = VSYNC_NS;
            for (int i = 0; i < 20; i++) {
                long ready = VSYNC_NS + i * 9_000_000L;
                assertEquals(ready, renderer.vsyncPacer.latencyDisplayNs(ready));
            }
            assertEquals("no fixed refresh to count by", 0, renderer.shownAtOnce.pictures());
        }
    }

    /** 120 fps on a TV that reports 60 Hz: nothing waits for the refreshes it reports. */
    @Test public void ultraLowLatencyHandsOutputsOverAtOnceAboveTheReportedRefresh() throws Exception {
        long frame = 8_333_333L, reported = 16_666_667L;
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = ultraRenderer(controller.get(), 120_000, reported);
            renderer.videoDecoder = MediaCodec.createDecoderByType("video/avc");
            try {
                for (int i = 0; i < 60; i++) {
                    long ready = VSYNC_NS + i * frame + 1_000_000L;
                    assertEquals("frame " + i, ready, releaseOutput(renderer, i, ready));
                }
                assertEquals("nobody can count by refreshes the TV doesn't report", 0, renderer.shownAtOnce.pictures());
            } finally {
                renderer.videoDecoder.release();
            }
        }
    }

    private static MediaCodecDecoderRenderer ultraRenderer(Activity activity, int rateMilliHz, long periodNs) {
        MediaCodecDecoderRenderer renderer = renderer(activity, false);
        renderer.prefs.ultraLowLatency = true;
        renderer.setStreamFrameRateMilliHz(rateMilliHz);
        renderer.refreshSlotsEnabled = true;
        renderer.vsyncIntervalNs = periodNs;
        return renderer;
    }

    private static long releaseOutput(MediaCodecDecoderRenderer renderer, int index, long nowNs) {
        renderer.testClockNs = nowNs;
        long ptsUs = index + 1L;
        long inputNs = nowNs - 1_000_000L;
        renderer.frameLatencyStats.onDecoderInput(index + 1, ptsUs, inputNs, inputNs, inputNs, (char) 0);
        renderer.frameLatencyStats.onDecoderOutput(index, ptsUs, nowNs);
        renderer.numFramesIn = renderer.numFramesOut = index + 1;
        OneFrameCodec.dequeues = 1; // No newer output to poll.
        OneFrameCodec.dropped = 0;
        OneFrameCodec.dueNs = -1;
        renderer.framePresenter.releaseNewestOutput(index, ptsUs, new MediaCodec.BufferInfo(), nowNs);
        assertEquals(0, OneFrameCodec.dropped);
        return OneFrameCodec.dueNs;
    }

    /**
     * A burst settles back: at 60 fps on 120 Hz frames 10 and 11 come late with 12. The third of them takes the
     * second's refresh, where the compositor shows it; the next frames keep a frame of delay, which the turns
     * give back a refresh at a time (FramePacingPolicy.earlyForTurn). No frame waits more than a stream frame
     * past the first refresh it can make, and no other frame is replaced.
     */
    @Test public void smoothPacingKeepsAFrameOfABurstAndGivesItBack() {
        long interval = 8_333_333L, frame = 16_666_667L;
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = smoothRenderer(controller.get(), interval);
            int frames = 13 + 400;
            long[] releases = new long[frames];
            for (int j = 0; j < frames; j++) releases[j] = VSYNC_NS + 3_000_000L + j * frame;
            releases[10] = releases[12];
            releases[11] = releases[12] + 500_000L;
            releases[12] += 1_000_000L;
            long[][] turns = smoothTurns(renderer, interval, releases);
            for (int j = 0; j < frames; j++) {
                long delay = turns[j][1] - turns[j][0];
                assertTrue("frame " + j + " held " + delay, delay >= 0 && delay <= 2 * interval);
                if (j == 12) {
                    assertEquals("the third of the burst takes the second's refresh", turns[11][1], turns[12][1]);
                } else if (j > 0) {
                    assertTrue("frame " + j + " has a refresh of its own", turns[j][1] > turns[j - 1][1]);
                }
            }
            assertEquals("a frame of the burst kept", 2 * interval, turns[13][1] - turns[13][0]);
            assertEquals("and given back", 0, turns[frames - 1][1] - turns[frames - 1][0]);
        }
    }

    /**
     * A PC slightly faster than the screen settles too: 60.000 fps on 119.88 Hz brings 0.12 refreshes a second
     * more than turns of two refreshes show. The turns move a refresh earlier now and then (one frame up for a
     * refresh, about 14 in two minutes), so no frame is replaced and none waits more than a stream frame.
     */
    @Test public void smoothPacingKeepsUpWithAPcSlightlyFasterThanTheScreen() {
        long interval = 8_341_675L, frame = 16_666_667L;
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = smoothRenderer(controller.get(), interval);
            int frames = 7200;
            long[] releases = new long[frames];
            for (int j = 0; j < frames; j++) releases[j] = VSYNC_NS + 3_000_000L + j * frame;
            long[][] turns = smoothTurns(renderer, interval, releases);
            int shortened = 0;
            for (int j = 0; j < frames; j++) {
                long delay = turns[j][1] - turns[j][0];
                assertTrue("frame " + j + " held " + delay, delay >= 0 && delay <= 2 * interval);
                if (j == 0) continue;
                long gap = turns[j][1] - turns[j - 1][1];
                assertTrue("frame " + j + " after " + gap, gap == interval || gap == 2 * interval);
                if (gap == interval) shortened++;
            }
            assertTrue("frames up for one refresh: " + shortened, shortened >= 12 && shortened <= 17);
        }
    }

    @Test public void balancedSixtyOnOneTwentyReportsDecoderReadySlackOverHeldGrid() throws Exception {
        long iv120 = 8_333_333L;
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
            PreferenceConfiguration prefs = ReflectionHelpers.getField(renderer, "prefs");
            prefs.framePacing = PreferenceConfiguration.FRAME_PACING_BALANCED;
            renderer.setStreamFrameRateMilliHz(60_000);
            ReflectionHelpers.setField(renderer, "outputVsyncAvailable", true);
            ReflectionHelpers.setField(renderer, "outputHasArrSupport", false);
            ReflectionHelpers.setField(renderer, "vsyncIntervalNs", iv120);
            ReflectionHelpers.setField(renderer, "appVsyncOffsetNs", 1_000_000L);
            MediaCodec codec = MediaCodec.createDecoderByType("video/avc");
            try {
                ReflectionHelpers.setField(renderer, "videoDecoder", codec);
                IntRing queue = ReflectionHelpers.getField(renderer, "outputBufferQueue");
                long cbNs = 1_000_000_000L;
                long outputReadyNs = cbNs - 2_500_000L;
                renderer.frameLatencyStats.onDecoderInput(10, 10L, outputReadyNs - 1_000_000L,
                        outputReadyNs - 1_000_000L, outputReadyNs - 1_000_000L, (char) 0);
                renderer.frameLatencyStats.onDecoderOutput(10, 10L, outputReadyNs);
                queue.add(10);

                renderer.onFrameTimeline(cbNs, cbNs + 11_333_333L, cbNs + 1_000_000L);
                assertEquals(Collections.singletonList(2 * iv120), SlackBridge.intervals);
                assertEquals(Collections.singletonList(2_500_000L - MediaCodecDecoderRenderer.SCHEDULED_LATCH_ROOM_NS),
                        SlackBridge.slacks);

                // Mismatched rate (60 fps on 90 Hz -> heldRefreshes == 1) and ARR skip reporting.
                SlackBridge.slacks.clear();
                SlackBridge.intervals.clear();
                ReflectionHelpers.setField(renderer, "vsyncIntervalNs", 11_111_111L);
                renderer.frameLatencyStats.onDecoderInput(11, 11L, cbNs + 20_000_000L,
                        cbNs + 20_000_000L, cbNs + 20_000_000L, (char) 0);
                renderer.frameLatencyStats.onDecoderOutput(11, 11L, cbNs + 20_000_000L);
                queue.add(11);
                renderer.onFrameTimeline(cbNs + 22_222_222L, cbNs + 33_333_333L, cbNs + 23_222_222L);
                assertTrue("60-on-90 mismatched refresh must not send 90 Hz phase reports", SlackBridge.slacks.isEmpty());
            } finally {
                ReflectionHelpers.setField(renderer, "stopping", true);
                codec.release();
            }
        }
    }

    /** A picture that waited behind another was ready a frame early: reported, it would make the host send later. */
    @Test public void balancedReportsNoSlackForAPictureThatWaitedBehindAnother() throws Exception {
        long iv120 = 8_333_333L;
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
            renderer.prefs.framePacing = PreferenceConfiguration.FRAME_PACING_BALANCED;
            renderer.setStreamFrameRateMilliHz(60_000);
            ReflectionHelpers.setField(renderer, "outputVsyncAvailable", true);
            ReflectionHelpers.setField(renderer, "outputHasArrSupport", false);
            ReflectionHelpers.setField(renderer, "vsyncIntervalNs", iv120);
            ReflectionHelpers.setField(renderer, "appVsyncOffsetNs", 1_000_000L);
            MediaCodec codec = MediaCodec.createDecoderByType("video/avc");
            try {
                ReflectionHelpers.setField(renderer, "videoDecoder", codec);
                long cbNs = 1_000_000_000L;
                for (int index = 10; index < 13; index++) {
                    long readyNs = cbNs + (index == 12 ? 4 * iv120 : 0) - 2_500_000L;
                    renderer.frameLatencyStats.onDecoderInput(index, index, readyNs, readyNs, readyNs, (char) 0);
                    renderer.frameLatencyStats.onDecoderOutput(index, index, readyNs);
                }
                renderer.outputBufferQueue.add(10);
                renderer.outputBufferQueue.add(11);
                renderer.onFrameTimeline(cbNs, cbNs + 11_333_333L, cbNs + 1_000_000L);
                assertEquals("the first of two", 1, SlackBridge.slacks.size());
                renderer.onFrameTimeline(cbNs + 2 * iv120, cbNs + 2 * iv120 + 11_333_333L, cbNs + 2 * iv120 + 1_000_000L);
                assertTrue(renderer.outputBufferQueue.isEmpty());
                assertEquals("the one behind it", 1, SlackBridge.slacks.size());
                renderer.outputBufferQueue.add(12);
                renderer.onFrameTimeline(cbNs + 4 * iv120, cbNs + 4 * iv120 + 11_333_333L, cbNs + 4 * iv120 + 1_000_000L);
                assertEquals("one that waited for the vsync alone", 2, SlackBridge.slacks.size());
            } finally {
                ReflectionHelpers.setField(renderer, "stopping", true);
                codec.release();
            }
        }
    }

    @Test public void invalidFrameTimelineKeepsLastGoodDeadlineWhileModeChangeRestoresFixed() {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
            long fixedDeadlineNs = 3_500_000L;
            ReflectionHelpers.setField(renderer, "vsyncIntervalNs", INTERVAL_NS);
            ReflectionHelpers.setField(renderer, "vsyncPresentationDeadlineNs", fixedDeadlineNs);
            ReflectionHelpers.setField(renderer.vsyncPacer, "reportedPresentationDeadlineNs", fixedDeadlineNs);

            // Valid timeline replaces deadline with live 6 ms lead.
            renderer.onFrameTimeline(VSYNC_NS, VSYNC_NS + 2 * INTERVAL_NS, VSYNC_NS + 2 * INTERVAL_NS - 6_000_000L);
            assertEquals(6_000_000L, renderer.vsyncPresentationDeadlineNs);

            // A single invalid timeline sample keeps the last good live deadline (MediaCodecArrTimingTest).
            renderer.onFrameTimeline(VSYNC_NS + INTERVAL_NS, VSYNC_NS - INTERVAL_NS, VSYNC_NS);
            assertEquals(6_000_000L, renderer.vsyncPresentationDeadlineNs);

            // A real display timing update restores the display's fixed deadline and resets vsyncTimeNs.
            ReflectionHelpers.setField(renderer, "streamDisplay", controller.get().getWindowManager().getDefaultDisplay());
            ReflectionHelpers.callInstanceMethod(renderer, "updateDisplayTiming");
            assertEquals(0L, renderer.vsyncTimeNs);
            assertEquals(controller.get().getWindowManager().getDefaultDisplay().getPresentationDeadlineNanos(),
                    renderer.vsyncPresentationDeadlineNs);
        }
    }

    @Test public void vulkanPublishSyncsConcurrentStreamFrameRateUpdates() {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
            List<Integer> appliedRates = new ArrayList<>();
            VulkanRendererBridge stubVulkan = new VulkanRendererBridge(0L) {
                @Override public void setStreamFrameRateMilliHz(int fpsMilliHz) {
                    appliedRates.add(fpsMilliHz);
                }
            };
            // Interleaving 1: UI changes rate from 60,000 -> 120,000 mHz BEFORE renderer publishes.
            renderer.streamFrameRateMilliHz = 60_000;
            renderer.reconfigure.setStreamFrameRateMilliHz(120_000);
            assertTrue("unpublished Vulkan must not receive rate yet", appliedRates.isEmpty());
            renderer.reconfigure.publishVulkanRenderer(stubVulkan);
            assertEquals(Collections.singletonList(120_000), appliedRates);
            // Interleaving 2: UI updates rate to 90,000 mHz AFTER Vulkan is published.
            renderer.reconfigure.setStreamFrameRateMilliHz(90_000);
            assertEquals(java.util.Arrays.asList(120_000, 90_000), appliedRates);
        }
    }

    @Test public void displayTimingResetRejectsZeroVsyncAndClearsStaleHeldAnchor() {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
            samplePhase(renderer);
            ReflectionHelpers.setField(renderer.vsyncPacer, "heldAnchorNs", VSYNC_NS);
            renderer.heldAnchorRefreshes = 2;

            // Even if heldAnchorNs was populated, vsyncTimeNs == 0 must not enter heldReportGrid or emit slack.
            renderer.vsyncTimeNs = 0;
            report(renderer, VSYNC_NS - 2_000_000L);
            assertTrue("zero vsyncTimeNs must never report slack even with held anchor", SlackBridge.slacks.isEmpty());

            // updateDisplayTiming clears heldAnchorNs/heldAnchorRefreshes and resets native phase lock.
            ReflectionHelpers.setField(renderer, "streamDisplay",
                    controller.get().getWindowManager().getDefaultDisplay());
            ReflectionHelpers.setField(renderer.vsyncPacer, "heldAnchorNs", VSYNC_NS);
            renderer.heldAnchorRefreshes = 2;
            renderer.vsyncPacer.updateDisplayTiming();
            assertEquals(0L, (long) ReflectionHelpers.getField(renderer.vsyncPacer, "heldAnchorNs"));
            assertEquals(1, renderer.heldAnchorRefreshes);
            assertEquals(0L, renderer.vsyncTimeNs);
            assertEquals(1, SlackBridge.phaseResets);
        }
    }

    @Test public void theReportsRowCountsPicturesInTheRefreshTheyWereShownWith() {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
            long before = 8_333_333L;
            renderer.vsyncIntervalNs = before;
            for (int i = 0; i < 5; i++) shown(renderer, i, VSYNC_NS + i * before);
            // From 120 Hz to the display's 60, where a refresh of before is half a one.
            renderer.streamDisplay = controller.get().getWindowManager().getDefaultDisplay();
            renderer.vsyncPacer.updateDisplayTiming();
            long interval = renderer.vsyncIntervalNs;
            assertEquals(2 * before, interval, 10_000);
            for (int i = 1; i < 5; i++) shown(renderer, 5 + i, VSYNC_NS + 4 * before + i * interval);
            String row = renderer.frameLatencyStats.describeScreen(interval);
            assertTrue(row, row.startsWith("on the screen 9: stood 1 refresh 7, 2 0, 3 or more 0, a refresh"));
        }
    }

    private static void shown(MediaCodecDecoderRenderer renderer, int i, long presentedNs) {
        long output = presentedNs - 2 * INTERVAL_NS;
        renderer.frameLatencyStats.onDecoderInput(900 + i, 900L + i, output - 3, output - 2, output - 1, (char) 0);
        renderer.frameLatencyStats.onDecoderOutput(i, 900L + i, output);
        renderer.frameLatencyStats.onOutputHandedOff(i, output, presentedNs - INTERVAL_NS, true);
        renderer.frameLatencyStats.onFrameRendered(900L + i, presentedNs, presentedNs + 1);
    }

    @Test public void rateChangeDropsHeldTurnsAndInFlightBalancedReportButKeepsVsync() {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            long interval = 8_333_333L;
            MediaCodecDecoderRenderer renderer = smoothRenderer(controller.get(), interval);
            assertTrue(smoothDisplayNs(renderer, VSYNC_NS + 1_000_000L) > 0);
            assertEquals(2, renderer.heldAnchorRefreshes);
            int before = ReflectionHelpers.getField(renderer.vsyncPacer, "displayTimingGen");
            int resets = SlackBridge.phaseResets;
            renderer.setStreamFrameRateMilliHz(60_000);
            assertEquals(2, renderer.heldAnchorRefreshes);
            assertEquals(resets, SlackBridge.phaseResets);

            renderer.setStreamFrameRateMilliHz(40_000);
            assertEquals(1, renderer.heldAnchorRefreshes);
            assertEquals(0L, (long) ReflectionHelpers.getField(renderer.vsyncPacer, "heldAnchorNs"));
            assertEquals(VSYNC_NS, renderer.vsyncTimeNs);
            assertEquals(resets + 1, SlackBridge.phaseResets);
            for (int gen : new int[]{before, before + 1}) {
                ReflectionHelpers.callInstanceMethod(renderer.vsyncPacer, "reportBalancedPhaseSlack",
                        ReflectionHelpers.ClassParameter.from(long.class, VSYNC_NS - 2_500_000L),
                        ReflectionHelpers.ClassParameter.from(long.class, VSYNC_NS),
                        ReflectionHelpers.ClassParameter.from(int.class, gen));
            }
            assertEquals(Collections.singletonList(3 * interval), SlackBridge.intervals);
        }
    }

    @Test public void adaptiveDisplayReleasesLockAndFixedDisplayWaitsForFreshSample() {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), true);
            renderer.streamDisplay = controller.get().getWindowManager().getDefaultDisplay();
            renderer.prefs.vrr = true;
            samplePhase(renderer);
            DisplayFrameRatePolicy.arrScreenOverride = true;
            renderer.vsyncPacer.updateDisplayTiming();
            assertEquals(1, SlackBridge.phaseReleases);
            samplePhase(renderer);
            report(renderer, VSYNC_NS + 5_000_000L);
            assertTrue(SlackBridge.slacks.isEmpty());
            DisplayFrameRatePolicy.arrScreenOverride = false;
            renderer.vsyncPacer.updateDisplayTiming();
            assertEquals(1, SlackBridge.phaseResets);
            report(renderer, VSYNC_NS + 5_000_000L);
            assertTrue(SlackBridge.slacks.isEmpty());
            samplePhase(renderer);
            report(renderer, VSYNC_NS + 5_000_000L);
            assertEquals(Collections.singletonList(INTERVAL_NS), SlackBridge.intervals);
        } finally {
            DisplayFrameRatePolicy.arrScreenOverride = null;
        }
    }

    private static MediaCodecDecoderRenderer smoothRenderer(Activity activity, long interval) {
        MediaCodecDecoderRenderer renderer = renderer(activity, false);
        PreferenceConfiguration prefs = ReflectionHelpers.getField(renderer, "prefs");
        prefs.framePacing = PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS;
        renderer.setStreamFrameRateMilliHz(60_000);
        ReflectionHelpers.setField(renderer, "outputHasArrSupport", false);
        ReflectionHelpers.setField(renderer, "vsyncTimeNs", VSYNC_NS);
        ReflectionHelpers.setField(renderer, "vsyncIntervalNs", interval);
        ReflectionHelpers.setField(renderer, "vsyncPresentationDeadlineNs", DEADLINE_NS);
        return renderer;
    }

    /** Each release through smoothDisplayNs: {the first refresh it can make, the refresh it is stamped for}. */
    private static long[][] smoothTurns(MediaCodecDecoderRenderer renderer, long interval, long[] releasesNs) {
        long[][] turns = new long[releasesNs.length][];
        for (int j = 0; j < releasesNs.length; j++) {
            long earliest = MediaCodecDecoderRenderer.nextVsyncTimeNs(releasesNs[j], VSYNC_NS, interval, DEADLINE_NS);
            turns[j] = new long[] {earliest, smoothDisplayNs(renderer, releasesNs[j]) + interval / 2};
        }
        return turns;
    }

    private static long smoothDisplayNs(MediaCodecDecoderRenderer renderer, long releaseNs) {
        return ReflectionHelpers.callInstanceMethod(renderer, "smoothDisplayNs",
                ReflectionHelpers.ClassParameter.from(long.class, releaseNs));
    }

    private static int heldRefreshes(MediaCodecDecoderRenderer renderer) {
        return ReflectionHelpers.callInstanceMethod(renderer, "heldRefreshes");
    }

    @Test public void balancedUsesTheDecoderOnlyWithALiveLocalSubRefreshGrid() {
        for (int[] rates : new int[][] {{60, 120}, {30, 60}, {40, 120}}) {
            try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
                MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
                renderer.prefs.framePacing = PreferenceConfiguration.FRAME_PACING_BALANCED;
                renderer.prefs.fractionalVsync = false;
                renderer.refreshSlotsEnabled = true;
                renderer.setStreamFrameRateMilliHz(rates[0] * 1000);
                long period = 1_000_000_000L / rates[1];
                renderer.vsyncIntervalNs = period;
                assertTrue(renderer.vsyncPacer.balancedPacesOnVsync());
                prove(renderer, period);
                assertFalse(renderer.vsyncPacer.balancedPacesOnVsync());
                long first = 0;
                for (int i = 0; i < 30; i++) {
                    long release = VSYNC_NS + i * 1_000_000_000L / rates[0] + period / 5;
                    long stamp = renderer.vsyncPacer.planRefreshSlot(release);
                    if (i == 0) first = stamp;
                    assertTrue(stamp > release);
                    long drift = stamp - first - i * 1_000_000_000L / rates[0];
                    assertTrue("rate " + rates[0] + "/" + rates[1] + ", picture " + i + " drift " + drift,
                            Math.abs(drift) <= period / 2 + 100);
                }
                renderer.prefs.vrr = true;
                assertTrue(renderer.vsyncPacer.balancedPacesOnVsync());
                renderer.prefs.vrr = false;
                renderer.prefs.enableHdr = true;
                assertTrue(renderer.vsyncPacer.balancedPacesOnVsync());
                renderer.prefs.enableHdr = false;
                renderer.onFrameTimeline(VSYNC_NS, 0, 0);
                assertTrue(renderer.vsyncPacer.balancedPacesOnVsync());
            }
        }
    }

    @Test public void latePicturesOnUnevenScreensRestartOnTheDisplayCallback() throws Exception {
        for (int[] rates : new int[][] {{60, 90}, {60, 144}, {60, 165}, {50, 60}}) {
            try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
                MediaCodecDecoderRenderer r = renderer(controller.get(), false);
                r.prefs.framePacing = PreferenceConfiguration.FRAME_PACING_BALANCED;
                r.refreshSlotsEnabled = true;
                r.setStreamFrameRateMilliHz(rates[0] * 1000);
                long period = 1_000_000_000L / rates[1];
                r.vsyncIntervalNs = period;
                r.appVsyncOffsetNs = 0;
                MediaCodec codec = MediaCodec.createDecoderByType("video/avc");
                try {
                    r.videoDecoder = codec;
                    // Three empty turns guarantee a missed deadline even at 165 Hz.
                    for (int i = 0; i < 12; i++) {
                        long tick = VSYNC_NS + i * period;
                        boolean late = i % 4 == 3;
                        if (late) {
                            r.frameLatencyStats.onDecoderInput(i, i, tick - 3, tick - 2, tick - 1, (char) 0);
                            r.frameLatencyStats.onDecoderOutput(i, i, tick);
                            r.outputBufferQueue.add(i);
                        }
                        r.onFrameTimeline(tick, tick + 2 * period, tick + period);
                        assertTrue(r.vsyncPacer.balancedPacesOnVsync());
                        if (late) {
                            assertTrue(r.outputBufferQueue.isEmpty());
                            assertEquals(tick + 1_000_000_000L / rates[0],
                                    (long) ReflectionHelpers.getField(r.vsyncPacer, "nextFrameTimeNanos"));
                        }
                    }
                } finally {
                    r.stopping = true;
                    codec.release();
                }
            }
        }
    }

    @Test public void balancedHoldFollowsModeChangesWithoutChangingOtherOutputs() {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer r = renderer(controller.get(), false);
            r.prefs.framePacing = PreferenceConfiguration.FRAME_PACING_BALANCED;
            r.prefs.fractionalVsync = false;
            r.refreshSlotsEnabled = true;
            for (int hz : new int[] {60, 120}) {
                int rate = hz * 1000;
                long period = 1_000_000_000L / hz;
                r.setStreamFrameRateMilliHz(rate);
                r.vsyncIntervalNs = period;
                prove(r, period);
                assertEquals(FramePacingPolicy.balancedPacesOnVsync(true, true, rate, period),
                        r.vsyncPacer.balancedPacesOnVsync());
            }
            r.setStreamFrameRateMilliHz(59_940);
            assertFalse(r.vsyncPacer.balancedPacesOnVsync());
            long release = VSYNC_NS + 1_000_000L;
            assertTrue(r.vsyncPacer.planRefreshSlot(release) > release);
            assertEquals(2, r.heldAnchorRefreshes);
            r.vsyncPacer.resetPacingOnRecovery();
            assertEquals(1, r.heldAnchorRefreshes);
            r.prefs.frameWarp = true;
            assertTrue(r.vsyncPacer.balancedPacesOnVsync());
            r.prefs.frameWarp = false;
            r.prefs.frameGeneration = com.limelight.preferences.FrameGenerationChoice.OWN;
            assertTrue(r.vsyncPacer.balancedPacesOnVsync());
            r.prefs.frameGeneration = com.limelight.preferences.FrameGenerationChoice.OFF;
            r.hostFrameTimes = true;
            assertTrue(r.vsyncPacer.balancedPacesOnVsync());
            r.hostFrameTimes = false;
            ReflectionHelpers.setField(r, "outputVsyncAvailable", false);
            assertTrue(r.vsyncPacer.balancedPacesOnVsync());
            ReflectionHelpers.setField(r, "outputVsyncAvailable", true);
            r.prefs.fractionalVsync = true;
            assertFalse(r.vsyncPacer.balancedPacesOnVsync());
            controller.get().enterPictureInPictureMode(new android.app.PictureInPictureParams.Builder().build());
            assertTrue(r.vsyncPacer.balancedPacesOnVsync());
            r.prefs.fractionalVsync = false;
            r.prefs.framePacing = PreferenceConfiguration.FRAME_PACING_MIN_LATENCY;
            assertEquals(release, r.vsyncPacer.heldDisplayNs(release));
            r.prefs.fractionalVsync = true;
            assertTrue(r.vsyncPacer.heldDisplayNs(release) > release);
            assertEquals(release, (long) ReflectionHelpers.callInstanceMethod(r.vsyncPacer,
                    "ultraDisplayNs", ReflectionHelpers.ClassParameter.from(long.class, release)));
        }
    }

    /** Frame callbacks one refresh apart that prove the screen's rate, the last at VSYNC_NS. */
    private static void prove(MediaCodecDecoderRenderer renderer, long period) {
        for (int i = VsyncTimeline.Spacing.PROOF; i >= 0; i--) {
            long tick = VSYNC_NS - i * period;
            renderer.onFrameTimeline(tick, tick + 2 * period, tick + period);
        }
    }

    /** A 120 Hz mode whose screen went down to 60 Hz names 120 Hz still. Half of its turns would not exist. */
    @Test public void balancedPlansWholeTurnsOnlyAtTheRateTheCallbacksProve() {
        long period = 1_000_000_000L / 120;
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer r = renderer(controller.get(), false);
            r.prefs.framePacing = PreferenceConfiguration.FRAME_PACING_BALANCED;
            r.prefs.fractionalVsync = false;
            r.refreshSlotsEnabled = true;
            r.setStreamFrameRateMilliHz(60_000);
            r.vsyncIntervalNs = period;
            r.appVsyncOffsetNs = 0;
            long tick = VSYNC_NS;
            // From the start at 60 Hz: the deadline looks live, yet no picture gets a time ahead.
            for (int i = 0; i < 20; i++, tick += 2 * period) {
                r.onFrameTimeline(tick, tick + 2 * period, tick + period / 2);
                assertTrue(r.vsyncPacer.balancedPacesOnVsync());
                assertEquals(tick, r.vsyncPacer.planRefreshSlot(tick));
                assertEquals(1, r.heldAnchorRefreshes);
            }
            // The screen goes up to its full rate, and one late callback there changes nothing.
            for (int i = 0; i < VsyncTimeline.Spacing.PROOF; i++) {
                assertTrue(r.vsyncPacer.balancedPacesOnVsync());
                tick += i == 0 ? -period : period;
                r.onFrameTimeline(tick, tick + 2 * period, tick + period);
            }
            assertFalse(r.vsyncPacer.balancedPacesOnVsync());
            tick += 2 * period;
            r.onFrameTimeline(tick, tick + 2 * period, tick + period);
            assertFalse(r.vsyncPacer.balancedPacesOnVsync());
            assertTrue(r.vsyncPacer.planRefreshSlot(tick) > tick);
            assertEquals(2, r.heldAnchorRefreshes);
            // The rate holds.
            for (int i = 1; i <= VsyncTimeline.Spacing.PROOF; i++) {
                tick += period;
                r.onFrameTimeline(tick, tick + 2 * period, tick + period);
                assertFalse(r.vsyncPacer.balancedPacesOnVsync());
            }
            // Down to 60 Hz again: the third callback ends it, and nothing of the held turns is left.
            for (int i = 1; i <= VsyncTimeline.Spacing.PROOF; i++) {
                assertFalse(r.vsyncPacer.balancedPacesOnVsync());
                tick += 2 * period;
                r.onFrameTimeline(tick, tick + 2 * period, tick + period / 2);
            }
            assertTrue(r.vsyncPacer.balancedPacesOnVsync());
            assertEquals(1, r.heldAnchorRefreshes);
            assertEquals(tick, r.vsyncPacer.planRefreshSlot(tick));
        }
    }

    private static MediaCodecDecoderRenderer renderer(Activity activity, boolean hostFrameTimes) {
        ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
        prefs.upscalingMode = UpscalingPolicy.Mode.OFF;
        prefs.framePacing = PreferenceConfiguration.FRAME_PACING_MIN_LATENCY;
        MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(activity, prefs, null, 0, false, false, "",
                null, activity.getWindowManager().getDefaultDisplay());
        // The stream setup copies VRR into hostFrameTimes.
        ReflectionHelpers.setField(renderer, "hostFrameTimes", hostFrameTimes);
        // The stream setup reads whether the host takes the phase lock; reports are skipped without it.
        ReflectionHelpers.setField(renderer, "hostPhaseLock", true);
        return renderer;
    }

    private static void samplePhase(MediaCodecDecoderRenderer renderer) {
        ReflectionHelpers.setField(renderer, "vsyncTimeNs", VSYNC_NS);
        ReflectionHelpers.setField(renderer, "vsyncIntervalNs", INTERVAL_NS);
        ReflectionHelpers.setField(renderer, "vsyncPresentationDeadlineNs", DEADLINE_NS);
    }

    private static void report(MediaCodecDecoderRenderer renderer, long readyNs) {
        ReflectionHelpers.callInstanceMethod(renderer, "reportPhaseSlack",
                ReflectionHelpers.ClassParameter.from(long.class, readyNs));
    }

    /** A picture given out 2 ms before it is written makes its refresh only when the PC sends it that much earlier. */
    @Test public void thePcIsToldWhenAPictureIsStillBeingWritten() {
        try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
            MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
            samplePhase(renderer);
            report(renderer, VSYNC_NS - 5_000_000L);
            renderer.writtenTimes.start(2_000_000L, null, renderer.vsyncPacer);
            report(renderer, VSYNC_NS - 5_000_000L);
            assertEquals("Debug still says when it came out", 2_000_000L, renderer.vsyncPacer.reportedRoomNs());
            // One that waited here for 1.5 ms was written meanwhile, but for the rest.
            renderer.vsyncPacer.reportPhaseSlack(VSYNC_NS - 5_000_000L, 1_500_000L);
            assertEquals(java.util.Arrays.asList(3_000_000L, 1_000_000L, 2_500_000L), SlackBridge.slacks);

            // On top of the room a mode asks for anyway: none with Low latency, 2 ms where pictures have turns.
            renderer.setStreamFrameRateMilliHz(60_000);
            renderer.vsyncIntervalNs = 1_000_000_000L / 60;
            SlackBridge.slacks.clear();
            report(renderer, VSYNC_NS - 7_000_000L);
            assertEquals(2_000_000L, renderer.vsyncPacer.reportedRoomNs());
            renderer.prefs.framePacing = PreferenceConfiguration.FRAME_PACING_BALANCED;
            ReflectionHelpers.setField(renderer.vsyncPacer, "refreshSlotsActive", true);
            report(renderer, VSYNC_NS - 7_000_000L);
            assertEquals(4_000_000L, renderer.vsyncPacer.reportedRoomNs());
            assertEquals(java.util.Arrays.asList(3_000_000L, 1_000_000L), SlackBridge.slacks);

            // Where every picture stays for two refreshes it is the writing alone.
            ReflectionHelpers.setField(renderer.vsyncPacer, "heldAnchorNs", VSYNC_NS);
            ReflectionHelpers.setField(renderer.vsyncPacer, "heldAnchorGen",
                    ReflectionHelpers.<Integer>getField(renderer.vsyncPacer, "displayTimingGen"));
            renderer.heldAnchorRefreshes = 2;
            report(renderer, VSYNC_NS - 7_000_000L);
            assertEquals(2_000_000L, renderer.vsyncPacer.reportedRoomNs());
        }
    }

    /** On the way from the decoder to the screen: the stream's own figure counts from the output, whatever the pacing. */
    @Test public void theOutputPathMeasuresWhenPicturesAreWritten() throws Exception {
        for (int pacing : new int[] {PreferenceConfiguration.FRAME_PACING_MIN_LATENCY,
                PreferenceConfiguration.FRAME_PACING_BALANCED, PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS}) {
            try (ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).create()) {
                MediaCodecDecoderRenderer renderer = renderer(controller.get(), false);
                renderer.prefs.framePacing = pacing;
                renderer.setStreamFrameRateMilliHz((int) (1_000_000_000_000L / INTERVAL_NS));
                samplePhase(renderer);
                long[] answer = new long[3];
                boolean[] answered = {true};
                renderer.writtenTimes.start(0, new WrittenTimes.Probe() {
                    @Override public boolean ask(int id) {
                        answer[0] = id;
                        return true;
                    }

                    @Override public boolean poll(long[] out) {
                        if (answered[0]) return false;
                        answered[0] = true;
                        System.arraycopy(answer, 0, out, 0, 3);
                        return true;
                    }
                }, renderer.vsyncPacer);
                renderer.videoDecoder = MediaCodec.createDecoderByType("video/avc");
                try {
                    for (int i = 0; i < 8; i++) {
                        long outNs = VSYNC_NS + i * INTERVAL_NS;
                        renderer.framePresenter.noteDecoderOutput(i, i + 1L, outNs);
                        // It is handed over a millisecond after it came out.
                        releaseOutput(renderer, i, outNs + 1_000_000L);
                        answer[1] = outNs + 4_000_000L;
                        answer[2] = outNs + 6_000_000L;
                        answered[0] = i == 0;
                        renderer.writtenTimes.tick(outNs + 7_000_000L);
                    }
                } finally {
                    renderer.videoDecoder.release();
                }
                assertEquals("pacing " + pacing, 4_000_000L, renderer.writtenTimes.lagNs());
            }
        }
    }

    /** An instance whose constructor never ran (no GL thread): only its presence is read. */
    static <T> T unconstructed(Class<T> type) throws Exception {
        Field theUnsafe = Class.forName("sun.misc.Unsafe").getDeclaredField("theUnsafe");
        theUnsafe.setAccessible(true);
        Object unsafe = theUnsafe.get(null);
        return type.cast(unsafe.getClass().getMethod("allocateInstance", Class.class).invoke(unsafe, type));
    }

    @Implements(value = MoonBridge.class, isInAndroidSdk = false)
    public static class SlackBridge {
        static final List<Long> slacks = new ArrayList<>();
        static final List<Long> intervals = new ArrayList<>();
        static int hostClockSchedules;
        static int gridSchedules;
        static long hostClockOffsetNs;
        static long lastScheduledPresentNs;
        static int phaseResets;
        static int phaseReleases;
        @Implementation protected static void __staticInitializer__() { }
        @Implementation protected static boolean reportFrameSlack(long slackNs, long intervalNs) {
            slacks.add(slackNs);
            intervals.add(intervalNs);
            return false;
        }
        @Implementation protected static void resetPhaseLock() {
            phaseResets++;
        }
        @Implementation protected static void releasePhaseLock() {
            phaseReleases++;
        }
        @Implementation protected static boolean presentClockSchedule(long hostUs, long readyNs, long[] out) {
            hostClockSchedules++;
            out[0] = readyNs + hostClockOffsetNs;
            out[1] = hostClockOffsetNs / 1000L;
            out[2] = hostClockOffsetNs / 1000L;
            lastScheduledPresentNs = out[0];
            return true;
        }
        @Implementation protected static boolean presentClockScheduleOnGrid(long hostUs, long readyNs,
                long anchorNs, long intervalNs, long leadNs, long slackNs, long[] out) {
            gridSchedules++;
            out[0] = readyNs;
            out[1] = anchorNs + intervalNs;
            out[2] = 1;
            out[3] = 0;
            out[4] = 0;
            out[5] = -1;
            out[6] = 0;
            return true;
        }
    }

    /** One decoded frame, then nothing: the renderer loop's next wait ends it. */
    @Implements(MediaCodec.class)
    public static class OneFrameCodec extends ShadowMediaCodec {
        static MediaCodecDecoderRenderer renderer;
        static FrameLatencyStats stats;
        static int dequeues, dropped;
        static long releasedAtNs, dueNs;
        static Runnable onHandoff;

        @Implementation public int dequeueOutputBuffer(MediaCodec.BufferInfo info, long timeoutUs) {
            if (dequeues++ > 0) {
                // A poll for a newer output (no timeout) finds none; the loop's wait stops it.
                if (timeoutUs > 0) ReflectionHelpers.setField(renderer, "stopping", true);
                return MediaCodec.INFO_TRY_AGAIN_LATER;
            }
            long enqueue = System.nanoTime() - 1_000_000L;
            info.presentationTimeUs = 1;
            stats.onDecoderInput(1, 1, enqueue, enqueue, enqueue, (char) 0);
            return 0;
        }

        @Implementation public MediaFormat getOutputFormat() {
            return MediaFormat.createVideoFormat("video/avc", 1920, 1080);
        }

        @Implementation public void releaseOutputBuffer(int index, boolean render) {
            if (render) {
                releasedAtNs = System.nanoTime();
                dueNs = 0L;
            } else {
                dropped++;
            }
        }

        @Implementation public void releaseOutputBuffer(int index, long timestampNs) {
            releasedAtNs = System.nanoTime();
            dueNs = timestampNs;
            if (onHandoff != null) onHandoff.run();
        }
    }
}
