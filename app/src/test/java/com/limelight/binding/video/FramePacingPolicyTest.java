package com.limelight.binding.video;

import com.limelight.preferences.PreferenceConfiguration;
import org.junit.Test;
import static com.limelight.preferences.PreferenceConfiguration.*;
import static org.junit.Assert.*;

public class FramePacingPolicyTest {
    private static final int[] PACING_MODES = {FRAME_PACING_MIN_LATENCY, FRAME_PACING_BALANCED,
            FRAME_PACING_CAP_FPS, FRAME_PACING_MAX_SMOOTHNESS};

    @Test public void pyrowavePreservesAllRequestedModesUnlessVariableRefreshIsEnabled() {
        for (int mode : PACING_MODES) {
            // Without VRR neither the host frame times switch nor an adaptive screen changes the mode.
            for (boolean hostFrameTimes : new boolean[] {false, true}) {
                for (boolean adaptive : new boolean[] {false, true}) {
                    assertEquals(mode, FramePacingPolicy.pyroWaveMode(mode, false, hostFrameTimes, adaptive));
                }
            }
            assertEquals(FRAME_PACING_MIN_LATENCY, FramePacingPolicy.pyroWaveMode(mode, true, false, false));
        }
    }

    // Real VRR for PyroWave: VRR on a screen with adaptive refresh and the Real VRR switch on, the
    // conditions under which HostFrameClock schedules MediaCodec frames for adaptive refresh.
    @Test public void pyrowaveShowsFramesAtThePcsFrameTimesOnlyWithVrrRealVrrAndAdaptiveRefresh() {
        for (int mode : PACING_MODES) {
            assertEquals(FramePacingPolicy.PYROWAVE_HOST_TIMES, FramePacingPolicy.pyroWaveMode(mode, true, true, true));
            // Real VRR off: frames are shown as they arrive, as before.
            assertEquals(FRAME_PACING_MIN_LATENCY, FramePacingPolicy.pyroWaveMode(mode, true, false, true));
            // A screen without adaptive refresh: unchanged, whatever the switch says.
            assertEquals(FRAME_PACING_MIN_LATENCY, FramePacingPolicy.pyroWaveMode(mode, true, true, false));
            assertEquals(FRAME_PACING_MIN_LATENCY, FramePacingPolicy.pyroWaveMode(mode, true, false, false));
        }
        // The new mode is none of the frame pacing values the presenter takes as they are.
        for (int mode : PACING_MODES) assertNotEquals(mode, FramePacingPolicy.PYROWAVE_HOST_TIMES);
    }

    @Test public void onlyPacedLocalOutputUsesTheFixedDisplayClock() {
        for (int mode : PACING_MODES) {
            assertEquals(mode != FRAME_PACING_MIN_LATENCY,
                    FramePacingPolicy.usesPyroWaveDisplayClock(mode, false, true));
            assertFalse(FramePacingPolicy.usesPyroWaveDisplayClock(mode, true, true));
            assertFalse(FramePacingPolicy.usesPyroWaveDisplayClock(mode, false, false));
            assertFalse(FramePacingPolicy.usesPyroWaveDisplayClock(mode, true, false));
        }
    }

    @Test public void smoothnessModesKeepQueuedFramesAndLatencyModesDropStaleFrames() {
        assertFalse(FramePacingPolicy.dropQueuedFrames(FRAME_PACING_MAX_SMOOTHNESS));
        assertFalse(FramePacingPolicy.dropQueuedFrames(FRAME_PACING_CAP_FPS));
        assertTrue(FramePacingPolicy.dropQueuedFrames(FRAME_PACING_MIN_LATENCY));
        assertTrue(FramePacingPolicy.dropQueuedFrames(FRAME_PACING_BALANCED));
    }

    @Test public void sixtyFpsOnNinetyHzDoesNotCollapseToFortyFiveFps() {
        long due = 0;
        int frames = 0;
        for (int tick = 0; tick < 900; tick++) {
            long vsync = 1_000_000_000L + Math.round(tick * 1_000_000_000.0 / 90);
            if (FramePacingPolicy.isFrameDue(due, vsync, 1_000_000_000L / 90)) {
                frames++;
                due = FramePacingPolicy.nextFrameTimeNs(due, vsync, 60);
            }
        }
        // 3:2 pulldown keeps 600 frames in 900 ticks; the one-refresh look-ahead can show the
        // window's boundary frame a refresh early, hence one either way.
        assertTrue("rendered " + frames, Math.abs(frames - 600) <= 1);
    }

    @Test public void lateCallbackSkipsMissedSlotsInsteadOfBuildingCatchUpQueue() {
        long due = FramePacingPolicy.nextFrameTimeNs(1_000_000_000L, 1_250_000_000L, 100);
        assertEquals(1_260_000_000L, due);
    }

    @Test public void fractionalPanelRatesPreserveStreamCadence() {
        long due = 0;
        int frames = 0;
        for (int tick = 0; tick < 1199; tick++) {
            long vsync = 1_000_000_000L + Math.round(tick * 1_000_000_000.0 / 119.88);
            if (FramePacingPolicy.isFrameDue(due, vsync, Math.round(1_000_000_000.0 / 119.88))) {
                frames++;
                due = FramePacingPolicy.nextFrameTimeNs(due, vsync, 60);
            }
        }
        assertTrue("rendered " + frames, Math.abs(frames - 600) <= 1);
    }

    @Test public void matchingPanelAndStreamRatesTolerateVsyncTimestampNoise() {
        for (int fps : new int[] {60, 120}) {
            long due = 0;
            long interval = 1_000_000_000L / fps;
            for (int tick = 0; tick < fps * 10; tick++) {
                long vsync = 1_000_000_000L + tick * interval + (tick % 2 == 0 ? 5000 : -5000);
                assertTrue("Skipped tick " + tick + " at " + fps + " FPS",
                        FramePacingPolicy.isFrameDue(due, vsync, interval));
                due = FramePacingPolicy.nextFrameTimeNs(due, vsync, fps);
            }
        }
    }

    @Test public void sixtyFpsOnOneTwentyHzStillRendersEveryOtherVsync() {
        long due = 0;
        int frames = 0;
        for (int tick = 0; tick < 1200; tick++) {
            long vsync = 1_000_000_000L + Math.round(tick * 1_000_000_000.0 / 120) +
                    (tick % 2 == 0 ? 5000 : -5000);
            if (FramePacingPolicy.isFrameDue(due, vsync, 1_000_000_000L / 120)) {
                frames++;
                due = FramePacingPolicy.nextFrameTimeNs(due, vsync, 60);
            }
        }
        assertEquals(600, frames);
    }

    @Test public void fractionalStreamsKeepTheirRateAcrossTenMinutesAndPanelPhases() {
        for (int milliHz : new int[] {59_940, 119_880}) {
            for (int panelHz : new int[] {60, 90, 120, 144}) {
                if (panelHz * 1000 < milliHz) continue;
                for (long phaseNs : new long[] {0, 2_000_000, 7_000_000}) {
                    long due = 0;
                    long interval = Math.round(1_000_000_000.0 / panelHz);
                    int rendered = 0;
                    for (int tick = 0; tick < panelHz * 600; tick++) {
                        long vsync = 1_000_000_000L + phaseNs + Math.round(tick * 1_000_000_000.0 / panelHz) +
                                (tick % 2 == 0 ? 5000 : -5000);
                        if (FramePacingPolicy.isFrameDue(due, vsync, interval)) {
                            rendered++;
                            due = FramePacingPolicy.nextFrameTimeNsMilliHz(due, vsync, milliHz);
                        }
                    }
                    assertEquals("stream " + milliHz + ", panel " + panelHz + ", phase " + phaseNs,
                            milliHz * 600 / 1000, rendered);
                }
            }
        }
    }

    @Test public void fractionalCadenceSkipsExpiredSlotsAfterAStallAndRestartsAfterRecovery() {
        long previousDue = 1_000_000_000L;
        long resumedVsync = 1_253_000_000L;
        long next = FramePacingPolicy.nextFrameTimeNsMilliHz(previousDue, resumedVsync, 59_940);
        assertTrue(next > resumedVsync);
        assertTrue(next - resumedVsync <= FramePacingPolicy.frameIntervalNs(59_940));
        assertEquals(resumedVsync + FramePacingPolicy.frameIntervalNs(119_880),
                FramePacingPolicy.nextFrameTimeNsMilliHz(0, resumedVsync, 119_880));
    }

    @Test public void fractionalHintCannotOverrideANegotiatedOrCappedIntegerRate() {
        assertEquals(59_940, FramePacingPolicy.negotiatedFrameRateMilliHz(59_940, 60));
        assertEquals(119_880, FramePacingPolicy.negotiatedFrameRateMilliHz(119_880, 120));
        assertEquals(59_000, FramePacingPolicy.negotiatedFrameRateMilliHz(59_940, 59));
        assertEquals(30_000, FramePacingPolicy.negotiatedFrameRateMilliHz(59_940, 30));
        assertEquals(60_000, FramePacingPolicy.negotiatedFrameRateMilliHz(0, 60));
    }

    @Test public void smoothModesRetainOrdinaryFramesAndRejectUnreliableAges() {
        long now = 1_000_000_000L;
        long floorNs = 20_000_000L;
        for (int mode : new int[] {FRAME_PACING_CAP_FPS, FRAME_PACING_MAX_SMOOTHNESS}) {
            long budget60 = Math.max(FramePacingPolicy.frameIntervalNs(60_000), floorNs);
            for (long enqueue : new long[] {0, -1, now + 1, now, now - 11_000_000, now - budget60}) {
                assertFalse(FramePacingPolicy.shouldDrainOutput(mode, enqueue, now, 60_000, 0));
            }
            assertTrue(FramePacingPolicy.shouldDrainOutput(mode, now - budget60 - 1, now, 60_000, 0));
            // High-refresh streams (120/240 fps) keep the 20 ms floor so normal 9-11 ms hardware
            // decodes are not dropped as catch_up (Rubylight #176); slower streams use their period.
            for (int milliHz : new int[] {24_000, 59_940, 119_880, 240_000}) {
                long budget = Math.max(FramePacingPolicy.frameIntervalNs(milliHz), floorNs);
                assertFalse(FramePacingPolicy.shouldDrainOutput(mode, now - budget, now, milliHz, 0));
                assertTrue(FramePacingPolicy.shouldDrainOutput(mode, now - budget - 1, now, milliHz, 0));
            }
            // Extremely low-rate streams retain the finite ceiling.
            assertTrue(FramePacingPolicy.shouldDrainOutput(mode, now - 250_000_001, now, 1000, 0));
        }
    }

    @Test public void catchupBudgetUsesOneExactFramePeriodAndRejectsReversedTime() {
        for (int milliHz : new int[] {1000, 24_000, 59_940, 120_000, 240_000}) {
            long period = FramePacingPolicy.frameIntervalNs(milliHz);
            assertFalse(FramePacingPolicy.hasOutputDrainTimeRemaining(-1, milliHz));
            assertTrue(FramePacingPolicy.hasOutputDrainTimeRemaining(0, milliHz));
            assertTrue(FramePacingPolicy.hasOutputDrainTimeRemaining(period - 1, milliHz));
            assertFalse(FramePacingPolicy.hasOutputDrainTimeRemaining(period, milliHz));
            assertFalse(FramePacingPolicy.hasOutputDrainTimeRemaining(period + 1, milliHz));
        }
    }


    @Test public void onlyLatencyModeWithHostFrameTimesIsScheduled() {
        assertTrue(FramePacingPolicy.schedulesFrames(true, PreferenceConfiguration.FRAME_PACING_MIN_LATENCY));
        assertFalse(FramePacingPolicy.schedulesFrames(false, PreferenceConfiguration.FRAME_PACING_MIN_LATENCY));
        assertFalse(FramePacingPolicy.schedulesFrames(true, PreferenceConfiguration.FRAME_PACING_BALANCED));
        assertFalse(FramePacingPolicy.schedulesFrames(true, PreferenceConfiguration.FRAME_PACING_CAP_FPS));
        assertFalse(FramePacingPolicy.schedulesFrames(true, PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS));
    }

    @Test public void onlySmoothestAndTheFrameRateLimitRecoverDecoderDebt() {
        for (boolean hostFrameTimes : new boolean[] {false, true}) {
            assertTrue(FramePacingPolicy.recoversDecoderDebt(hostFrameTimes, PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS));
            assertTrue(FramePacingPolicy.recoversDecoderDebt(hostFrameTimes, PreferenceConfiguration.FRAME_PACING_CAP_FPS));
            assertFalse(FramePacingPolicy.recoversDecoderDebt(hostFrameTimes, PreferenceConfiguration.FRAME_PACING_MIN_LATENCY));
            assertFalse(FramePacingPolicy.recoversDecoderDebt(hostFrameTimes, PreferenceConfiguration.FRAME_PACING_BALANCED));
        }
    }

    @Test public void balancedDisplayDebtRunsOnlyForUnscheduledBalancedOnDisplayWatchedDecoders() {
        assertTrue(FramePacingPolicy.recoversBalancedDisplayDebt(false, FRAME_PACING_BALANCED, true));
        assertFalse(FramePacingPolicy.recoversBalancedDisplayDebt(true, FRAME_PACING_BALANCED, true));
        assertFalse(FramePacingPolicy.recoversBalancedDisplayDebt(false, FRAME_PACING_BALANCED, false));
        assertFalse(FramePacingPolicy.recoversBalancedDisplayDebt(false, FRAME_PACING_MIN_LATENCY, true));
        assertFalse(FramePacingPolicy.recoversBalancedDisplayDebt(false, FRAME_PACING_MAX_SMOOTHNESS, true));
        assertFalse(FramePacingPolicy.recoversBalancedDisplayDebt(false, FRAME_PACING_CAP_FPS, true));
    }

    @Test public void balancedPacesOnVsyncOnlyStreamsSlowerThanThePanel() {
        long hz120 = 1_000_000_000L / 120, hz60 = 1_000_000_000L / 60;
        // Issue 7: about as fast as the panel lost 6% (Retroid 120/120) and 10% (Shield 60/60).
        assertFalse(paces(120_000, hz120));
        assertFalse(paces(60_000, hz60));
        assertFalse(paces(59_940, hz60));
        assertFalse(paces(120_000, hz60));
        assertTrue(paces(60_000, hz120));
        assertTrue(paces(50_000, hz60));
        assertTrue(paces(90_000, hz120));
        assertTrue("without a vsync interval the callback keeps pacing", paces(120_000, 0));
        assertTrue("a refresh rate of 0 keeps the callback", paces(120_000, Long.MAX_VALUE));
        assertTrue(paces(120_000, (long) (1e9 / 0.0f)));
    }

    @Test public void theFpsLimitCapsOnlyAStreamThatMeetsTheRefreshItRunsAt() {
        RefreshSwitchDiagnosis.Conditions none = RefreshSwitchDiagnosis.Conditions.NONE;
        // Twice the frame rate: each frame stays two refreshes, and nothing caps the stream.
        assertEquals(60, FramePacingPolicy.limitedFrameRate(60, 120f));
        assertEquals(30, FramePacingPolicy.limitedFrameRate(30, 60f));
        // The stream's rate is the screen's: one below it, so the display's queue cannot fill.
        assertEquals("60 Hz for 60 fps on a 60 or 60/90 screen", 59, FramePacingPolicy.limitedFrameRate(60, 60f));
        assertEquals(119, FramePacingPolicy.limitedFrameRate(120, 120f));
        assertEquals(89, FramePacingPolicy.limitedFrameRate(90, 90f));
        assertEquals("up to 3 fps above the screen", 59, FramePacingPolicy.limitedFrameRate(62, 60f));
        assertEquals(FramePacingPolicy.LIMIT_ABOVE_SCREEN, FramePacingPolicy.limitedFrameRate(64, 60f));
        assertEquals(FramePacingPolicy.LIMIT_BOGUS_SCREEN, FramePacingPolicy.limitedFrameRate(48, 48f));
        // An adaptive screen resting at the stream's rate when the stream starts (60 Hz for 60 fps), asked
        // for 120: judged at 120, so 60 fps keeps its rate.
        assertEquals(60, FramePacingPolicy.limitedFrameRate(60, FramePacingPolicy.limitRefreshHz(120f, 60f, 60, none)));
        assertEquals(60, FramePacingPolicy.limitedFrameRate(60,
                FramePacingPolicy.limitRefreshHz(119.88f, 60.00001f, 60, none)));
        // Any other stream there keeps Moonlight's rule at the rate the screen rests at: 62 fps is capped
        // at 59, and 120 fps goes to Balanced instead of running 119 fps into a screen that may stay at 60.
        assertEquals(59, FramePacingPolicy.limitedFrameRate(62, FramePacingPolicy.limitRefreshHz(120f, 60f, 62, none)));
        assertEquals(FramePacingPolicy.LIMIT_ABOVE_SCREEN,
                FramePacingPolicy.limitedFrameRate(120, FramePacingPolicy.limitRefreshHz(120f, 60f, 120, none)));
    }

    @Test public void theFpsLimitTakesTheAskedRefreshOnlyForAScreenRestingAtTheStreamsRate() {
        RefreshSwitchDiagnosis.Conditions none = RefreshSwitchDiagnosis.Conditions.NONE;
        // Resting at the stream's rate, asked for 2 to 4 times it: the asked rate.
        assertEquals(120f, FramePacingPolicy.limitRefreshHz(120f, 60f, 60, none), 0f);
        assertEquals(120f, FramePacingPolicy.limitRefreshHz(120f, 40f, 40, none), 0f);
        assertEquals(144f, FramePacingPolicy.limitRefreshHz(144f, 72f, 72, none), 0f);
        // Else the rate the screen starts at, or the asked one where that is lower: Moonlight's rule.
        assertEquals("a stream faster than the rest rate", 60f, FramePacingPolicy.limitRefreshHz(120f, 60f, 120, none), 0f);
        assertEquals("a stream slower than it", 60f, FramePacingPolicy.limitRefreshHz(120f, 60f, 30, none), 0f);
        assertEquals("no whole multiple", 60f, FramePacingPolicy.limitRefreshHz(90f, 60f, 60, none), 0f);
        assertEquals("a screen at the asked rate already", 120f, FramePacingPolicy.limitRefreshHz(120f, 120f, 60, none), 0f);
        // Battery saver, critical heat or a peak refresh setting below the asked rate may keep it at rest.
        RefreshSwitchDiagnosis.Conditions saver = new RefreshSwitchDiagnosis.Conditions(true, false, 0f);
        RefreshSwitchDiagnosis.Conditions hot = new RefreshSwitchDiagnosis.Conditions(false, true, 0f);
        assertEquals(60f, FramePacingPolicy.limitRefreshHz(120f, 60f, 60, saver), 0f);
        assertEquals(60f, FramePacingPolicy.limitRefreshHz(120f, 60f, 60, hot), 0f);
        assertEquals(60f, FramePacingPolicy.limitRefreshHz(120f, 60f, 60,
                new RefreshSwitchDiagnosis.Conditions(false, false, 60f)), 0f);
        assertEquals(60f, FramePacingPolicy.limitRefreshHz(120f, 60f, 60,
                new RefreshSwitchDiagnosis.Conditions(false, false, 90f)), 0f);
        // A peak setting at the asked rate or above, unlimited or unknown (0) does not.
        assertEquals(120f, FramePacingPolicy.limitRefreshHz(120f, 60f, 60,
                new RefreshSwitchDiagnosis.Conditions(false, false, 120f)), 0f);
        assertEquals(120.00001f, FramePacingPolicy.limitRefreshHz(120.00001f, 60f, 60,
                new RefreshSwitchDiagnosis.Conditions(false, false, 120f)), 0f);
        assertEquals(120f, FramePacingPolicy.limitRefreshHz(120f, 60f, 60,
                new RefreshSwitchDiagnosis.Conditions(false, false, Float.POSITIVE_INFINITY)), 0f);
        // So the limit is 59 fps on a screen held at 60 Hz.
        assertEquals(59, FramePacingPolicy.limitedFrameRate(60, FramePacingPolicy.limitRefreshHz(120f, 60f, 60, saver)));
    }

    @Test public void balancedKeepsTheVsyncQueueWithoutPhaseLockOrWithLateFramesKept() {
        long hz60 = 1_000_000_000L / 60;
        assertTrue("another Moonlight host keeps its queue",
                FramePacingPolicy.balancedPacesOnVsync(false, true, 60_000, hz60));
        assertTrue("Drop late frames off keeps its queue",
                FramePacingPolicy.balancedPacesOnVsync(true, false, 60_000, hz60));
    }

    private static boolean paces(int fpsMilliHz, long vsyncIntervalNs) {
        return FramePacingPolicy.balancedPacesOnVsync(true, true, fpsMilliHz, vsyncIntervalNs);
    }
    @Test public void aFrameEarlyForTheRefreshBeforeItsTurnCountsOnlyWithTimeToSpare() {
        long interval = 8_333_333L, deadline = 5_000_000L, turn = 100_000_000L;
        // The refresh before the turn is at 91.67 ms, its deadline at 86.67 ms.
        assertTrue(FramePacingPolicy.earlyForTurn(83_000_000L, turn, interval, deadline));
        assertFalse("2.67 ms to spare", FramePacingPolicy.earlyForTurn(84_000_000L, turn, interval, deadline));
        assertFalse(FramePacingPolicy.earlyForTurn(90_000_000L, turn, interval, deadline));
        assertFalse("no refresh known", FramePacingPolicy.earlyForTurn(0L, turn, 0L, deadline));
    }

    // Fractional V-Sync: the Java port of nightjar_policy::vsync::refreshes_per_frame.
    @Test public void fractionalVsyncHoldsFramesOnWholeMultiplesOnly() {
        assertEquals(2, FramePacingPolicy.refreshesPerFrame(120, 60, false, true));
        assertEquals(3, FramePacingPolicy.refreshesPerFrame(120, 40, false, true));
        assertEquals(4, FramePacingPolicy.refreshesPerFrame(240, 60, false, true));
        assertEquals(2, FramePacingPolicy.refreshesPerFrame(119.88, 59.94, false, true));
        assertEquals(1, FramePacingPolicy.refreshesPerFrame(120, 120, false, true));
        assertEquals(1, FramePacingPolicy.refreshesPerFrame(121.5, 60, false, true));
        assertEquals(1, FramePacingPolicy.refreshesPerFrame(144, 60, false, true));
        assertEquals(1, FramePacingPolicy.refreshesPerFrame(240, 50, false, true));
        assertEquals("VRR", 1, FramePacingPolicy.refreshesPerFrame(120, 60, true, true));
        assertEquals("off", 1, FramePacingPolicy.refreshesPerFrame(120, 60, false, false));
        assertEquals(1, FramePacingPolicy.refreshesPerFrame(0, 60, false, true));
        assertEquals(1, FramePacingPolicy.refreshesPerFrame(Double.NaN, 60, false, true));
    }

    @Test public void aHeldFrameWaitsForItsTurnAndALateOneCountsTheNextFromItself() {
        long interval = 8_333_333L, vsync = 1_000_000_000L;
        long last = vsync + 10 * interval;
        // Early: the turn two refreshes after the last frame's.
        assertEquals(last + 2 * interval, FramePacingPolicy.heldTargetNs(last + interval, last, vsync, interval, 2));
        assertEquals(last + 3 * interval, FramePacingPolicy.heldTargetNs(last + interval, last, vsync, interval, 3));
        // Late: the first refresh it can still make.
        assertEquals(last + 3 * interval, FramePacingPolicy.heldTargetNs(last + 3 * interval, last, vsync, interval, 2));
        // No hold, or no frame shown yet.
        assertEquals(last + interval, FramePacingPolicy.heldTargetNs(last + interval, last, vsync, interval, 1));
        assertEquals(last + interval, FramePacingPolicy.heldTargetNs(last + interval, 0, vsync, interval, 2));
        // A turn off the grid by a rounded interval goes back onto it.
        assertEquals(last + 2 * interval, FramePacingPolicy.heldTargetNs(last + interval, last + 3_000, vsync, interval, 2));
    }

    /** A Wi-Fi stall delivers 3 frames a few ms apart at 60 fps on 120 Hz. */
    @Test public void aBurstOfFramesBuildsNoBacklog() {
        long interval = 8_333_333L;
        long vsync = 1_000_000_000L;
        long last = vsync + 10 * interval;
        // All three can make the refresh `earliest`, well past the last frame's turn.
        long earliest = last + 6 * interval;
        long a = FramePacingPolicy.heldTargetNs(earliest, last, vsync, interval, 2);
        long b = FramePacingPolicy.heldTargetNs(earliest, a, vsync, interval, 2);
        long c = FramePacingPolicy.heldTargetNs(earliest, b, vsync, interval, 2);
        assertEquals(earliest, a);
        // Without the cap: earliest + 2 and + 4 refreshes, a backlog every later frame keeps.
        assertEquals(earliest + interval, b);
        assertEquals("the later frame replaces the earlier one at that refresh", b, c);
        // The next frame, 16.7 ms on, is back on its turn: at most a refresh past the first it can make.
        long next = FramePacingPolicy.heldTargetNs(earliest + 2 * interval, c, vsync, interval, 2);
        assertEquals(earliest + 3 * interval, next);
        // Held 3 (40 fps on 120 Hz): at most two refreshes past the first it can make.
        long held3 = FramePacingPolicy.heldTargetNs(earliest, earliest, vsync, interval, 3);
        assertEquals(earliest + 2 * interval, FramePacingPolicy.heldTargetNs(earliest, held3, vsync, interval, 3));
    }

    /**
     * Smoothest video and Balanced with FPS limit: a frame waits for its turn up to a stream frame past the
     * first refresh it can make, a refresh longer than with the cap above. The same burst keeps one of its
     * frames waiting, and its third frame takes the second's refresh, where the compositor shows the third.
     */
    @Test public void whereEveryFrameIsKeptAFrameWaitsAtMostAStreamFrame() {
        long interval = 8_333_333L, vsync = 1_000_000_000L;
        long last = vsync + 10 * interval;
        long earliest = last + 6 * interval;
        long a = FramePacingPolicy.heldTargetNs(earliest, last, vsync, interval, 2, true);
        long b = FramePacingPolicy.heldTargetNs(earliest, a, vsync, interval, 2, true);
        long c = FramePacingPolicy.heldTargetNs(earliest, b, vsync, interval, 2, true);
        assertEquals("late: the first refresh it can make", earliest, a);
        assertEquals(earliest + 2 * interval, b);
        assertEquals("the later frame replaces the earlier one at that refresh", b, c);
        // The next frame, 16.7 ms on: its turn, a stream frame past the first refresh it can make.
        assertEquals(earliest + 4 * interval,
                FramePacingPolicy.heldTargetNs(earliest + 2 * interval, c, vsync, interval, 2, true));
        // A frame that could make the last frame's refresh waits its whole turn; a frame early by more waits
        // a stream frame past its first refresh; a late one counts the turns from itself.
        assertEquals(last + 2 * interval, FramePacingPolicy.heldTargetNs(last, last, vsync, interval, 2, true));
        assertEquals(last - 3 * interval, FramePacingPolicy.heldTargetNs(last - 5 * interval, last, vsync, interval, 2, true));
        assertEquals(last + 5 * interval, FramePacingPolicy.heldTargetNs(last + 5 * interval, last, vsync, interval, 2, true));
        // A turn off the grid by a rounded interval goes back onto it.
        assertEquals(last + 2 * interval, FramePacingPolicy.heldTargetNs(last + interval, last + 3_000, vsync, interval, 2, true));
        // Held 3 (40 fps on 120 Hz) and 4 (30 fps on 120 Hz).
        assertEquals(earliest + 3 * interval, FramePacingPolicy.heldTargetNs(earliest, earliest, vsync, interval, 3, true));
        assertEquals(earliest + 4 * interval, FramePacingPolicy.heldTargetNs(earliest, earliest, vsync, interval, 4, true));
        // No hold, or no frame shown yet.
        assertEquals(earliest, FramePacingPolicy.heldTargetNs(earliest, last, vsync, interval, 1, true));
        assertEquals(earliest, FramePacingPolicy.heldTargetNs(earliest, 0, vsync, interval, 2, true));
    }

    @Test public void theHeldPhaseReportCountsOverTheHoldFromAPastRefreshOfTheGrid() {
        long interval = 8_333_333L;
        assertArrayEquals(new long[] {500, interval}, FramePacingPolicy.heldReportGrid(500, interval, 9_000_000_000L, 1));
        assertArrayEquals(new long[] {500, interval}, FramePacingPolicy.heldReportGrid(500, interval, 0, 2));
        long[] grid = FramePacingPolicy.heldReportGrid(500, interval, 9_000_000_000L, 2);
        assertEquals(2 * interval, grid[1]);
        assertEquals(9_000_000_000L - 8 * interval, grid[0]);
        assertEquals(0, (9_000_000_000L - grid[0]) % grid[1]);
    }

    @Test public void aHoldLongerThanAReportsPeriodReportsOverARefresh() {
        long interval = 16_666_667L;
        assertEquals(2 * interval, FramePacingPolicy.heldReportGrid(500, interval, 9_000_000_000L, 2)[1]);
        // 20 fps held 3 refreshes of 60 Hz is 50 ms, past the 41.7 ms a report carries.
        assertArrayEquals(new long[] {500, interval}, FramePacingPolicy.heldReportGrid(500, interval, 9_000_000_000L, 3));
        assertArrayEquals(new long[] {500, interval}, FramePacingPolicy.heldReportGrid(500, interval, 9_000_000_000L, 4));
    }
}
