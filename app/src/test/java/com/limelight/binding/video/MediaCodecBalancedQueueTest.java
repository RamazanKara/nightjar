package com.limelight.binding.video;

import android.app.Activity;
import android.app.Application;
import android.media.MediaCodec;
import android.view.Choreographer;

import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadows.ShadowMediaCodec;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

import static com.limelight.preferences.PreferenceConfiguration.FRAME_PACING_BALANCED;
import static com.limelight.preferences.PreferenceConfiguration.FRAME_PACING_MIN_LATENCY;
import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class, shadows = MediaCodecBalancedQueueTest.QueuedCodec.class)
public class MediaCodecBalancedQueueTest {
    private static final int OLD = 10, SECOND = 11, NEW = 12;
    private static final long FRAME_NS = 1_000_000_000L / 120;

    // The Surface keeps a buffer through its requested timestamp even if no render callback comes.
    // Once every buffer is there, a decoder cannot give us another picture until one comes due.
    @Test public void brokenDisplayTimingCannotTieUpEveryDecoderBuffer() throws Exception {
        final long period = 1_000_000_000L / 60;
        List<String> starved = new ArrayList<>();
        for (boolean lock : new boolean[] {true, false}) {
            for (int buffers = 4; buffers <= 8; buffers++) {
                try (Fixture f = new Fixture(1, new IntRing())) {
                    MediaCodecDecoderRenderer r = f.renderer;
                    r.hostPhaseLock = lock;
                    r.refreshSlotsEnabled = true;
                    r.vsyncIntervalNs = period;
                    r.vsyncTimeNs = f.firstVsync - period;
                    f.state.outputs = new int[0];
                    f.state.allowDiscard.countDown();
                    int peak = 0, blocked = 0;
                    long worst = 0;
                    for (int tick = 0; tick < 80; tick++) {
                        long now = f.firstVsync + tick * period;
                        r.testClockNs = now;
                        // Normal, a refresh too early, a bad static deadline, back to normal,
                        // a jump in the display clock, then no more Choreographer callbacks.
                        r.vsyncPresentationDeadlineNs = 2_000_000L + period *
                                (tick < 8 ? 1 : tick < 16 ? 2 : tick < 32 ? 20 : 1);
                        r.appVsyncOffsetNs = tick >= 44 && tick < 52 ? -20 * period : 0;
                        int held = f.queue.size();
                        for (long stamp : f.state.releaseTimestamps) if (stamp > now) held++;
                        if (held < buffers) {
                            int index = tick % buffers;
                            MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
                            info.presentationTimeUs = now / 1000;
                            f.state.stats.onDecoderInput(++r.numFramesIn, info.presentationTimeUs, now, now, now, (char) 0);
                            r.framePresenter.handleDecodedOutput(index, now, info, now);
                        } else {
                            blocked++;
                        }
                        if (tick < 64) r.doFrame(now);
                        int pending = 0;
                        for (long stamp : f.state.releaseTimestamps) {
                            if (stamp > now) pending++;
                            worst = Math.max(worst, stamp - now);
                        }
                        peak = Math.max(peak, pending);
                        if (tick < 16) {
                            long expected = now + (tick < 8 ? 2 : 3) * period - period / 2;
                            assertEquals(expected, (long) f.state.releaseTimestamps.get(tick));
                        }
                    }
                    if (blocked != 0 || peak != 3 || worst > 80_000_000L) {
                        starved.add("lock=" + lock + " buffers=" + buffers + " peak=" + peak +
                                " ahead=" + worst + " blocked=" + blocked);
                    }
                    assertEquals(lock, r.balancedOnOutput > 0);
                    assertEquals(!lock, r.balancedOnVsync > 0);
                    assertEquals(lock ? 0 : 1, f.queue.size());
                }
            }
        }
        assertTrue(starved.toString(), starved.isEmpty());
    }

    @Test public void balancedPreservesTheSpareTurnAt120Hz() throws Exception {
        steadyTurns(120, 4_000_000L, 3);
    }

    @Test public void balancedPreservesTheSpareTurnAt240Hz() throws Exception {
        steadyTurns(240, 0, 4);
    }

    // Two pictures reach the same turn. The second takes a turn of reserve, and the next
    // pictures keep it. At 120 Hz this is four outstanding timestamps, at 240 Hz five.
    private void steadyTurns(int hz, long phase, int firstTurn) throws Exception {
        try (Fixture f = new Fixture(1, new IntRing())) {
            f.direct(hz);
            long period = f.renderer.vsyncIntervalNs;
            int peak = 0;
            for (int i = 0; i < 24; i++) {
                long tick = f.firstVsync + Math.max(0, i - 1) * period;
                long now = tick + phase + (i == 0 ? 0 : 1_000);
                f.renderer.vsyncTimeNs = tick;
                f.decode(i, now);
                assertEquals("turn " + i, f.firstVsync + (firstTurn + i) * period - period / 2,
                        (long) f.state.releaseTimestamps.get(i));
                peak = Math.max(peak, f.ahead(now));
            }
            assertEquals(firstTurn + 1, peak);
            assertEquals("", f.renderer.framePresenter.surfaceStamps.report());
        }
    }

    @Test public void thirtyOnSixtyHasRoomForAFullFrameOfReserve() throws Exception {
        try (Fixture f = new Fixture(1, new IntRing())) {
            f.direct(60);
            MediaCodecDecoderRenderer r = f.renderer;
            r.setStreamFrameRateMilliHz(30_000);
            for (int i = 0; i < 12; i++) {
                long now = f.firstVsync + i * (1_000_000_000L / 30);
                r.testClockNs = now;
                r.framePresenter.noteDecoderOutput(i, now / 1000, now);
                r.framePresenter.releaseOutputFrame(i, now + 60_000_000L);
                assertEquals(now + 60_000_000L, (long) f.state.releaseTimestamps.get(i));
            }
            assertFalse(r.framePresenter.surfaceStamps.onStall(r.testClockNs + 250_000_000L, false, 30_000)
                    .contains("holds off"));
        }
    }

    @Test public void fastScreensLearnToKeepOneFreeWhenTheDecoderRunsDry() throws Exception {
        for (int hz : new int[]{120, 240}) {
            for (int buffers = 4; buffers <= 8; buffers++) {
                try (Fixture f = new Fixture(1, new IntRing())) {
                    f.direct(hz);
                    MediaCodecDecoderRenderer r = f.renderer;
                    long period = r.vsyncIntervalNs;
                    int blocked = 0;
                    for (int i = 0; i < 120; i++) {
                        long now = f.firstVsync + i * period;
                        r.testClockNs = now;
                        r.lastVideoFrameTimeMs = i * 1000 / hz;
                        assertFalse(r.recovery.consumeStallIdrRequest());
                        r.numFramesIn++;
                        // No poll timeout is needed. A sync dequeue can sleep for 50 ms.
                        if (f.ahead(now) >= buffers) {
                            blocked++;
                        } else {
                            r.framePresenter.noteDecoderOutput(i, now / 1000, now);
                            r.numFramesOut++;
                            r.framePresenter.releaseOutputFrame(i, now + 9 * period + 1);
                        }
                        if (i >= 10) assertTrue(hz + " Hz, pool " + buffers, f.ahead(now) < buffers);
                    }
                    assertEquals(10 - buffers, blocked);
                    assertTrue(r.framePresenter.surfaceStamps.report().contains("limit " + (buffers - 1)));
                }
            }
        }
    }

    @Test public void aRecordedHiccupCannotUnlearnSpaceTheDecoderAlreadyDemonstrated() {
        SurfaceStamps stamps = new SurfaceStamps();
        // Two excerpts of a 120-on-120 Balanced capture, times relative to each burst.
        // Six earlier pictures were still pending when another output arrived.
        long base = 1_000_000_000L;
        for (long release : new long[]{230_885, 1_834_583, 2_934_479, 3_785_364, 4_461_041, 5_640_521}) {
            long due = release == 230_885 ? 16_731_856L : 25_065_188L;
            assertTrue(stamps.reserve(base + release, base + due, true, FRAME_NS));
        }
        stamps.onOutput(base + 8_594_010L, 1, 120_000);
        // Later a 14.48 ms output gap included two inputs and the first release came due.
        // That coincidence used to lower the limit to three for the rest of the stream.
        base += 10_000_000_000L;
        long[][] burst = {
                // output, inputs, release, requested display time
                {0, 0, 170_000, 15_127_237},
                {3_069_270, 1, 3_302_708, 23_460_569},
                {3_428_125, 1, 4_541_093, 23_461_354},
                {6_344_062, 1, 6_728_697, 31_794_686},
                {20_824_895, 3, 21_051_614, 40_128_817}
        };
        for (long[] row : burst) {
            stamps.onOutput(base + row[0], 1000 + (int) row[1], 120_000);
            assertTrue(stamps.reserve(base + row[2], base + row[3], true, FRAME_NS));
        }
        assertEquals("", stamps.report());
    }

    @Test public void aLearnedLimitRetriesOnePlaceAtATimeAndLearnsAgain() {
        SurfaceStamps stamps = new SurfaceStamps();
        long now = 1_000_000_000L;
        for (int burst = 0; burst < 2; burst++) {
            for (int i = 0; i < 4; i++) {
                stamps.onOutput(now, 2000 * burst + i, 120_000);
                assertTrue(stamps.reserve(now, now + 9 * FRAME_NS, true, FRAME_NS));
                now += FRAME_NS;
            }
            now += 5 * FRAME_NS;
            stamps.onOutput(now, 2000 * burst + 9, 120_000);
            assertTrue(stamps.report().contains("limit 3"));
            if (burst == 0) {
                stamps.onOutput(now + 28_000_000_000L, 900, 120_000);
                assertTrue(stamps.report().contains("limit 3"));
                stamps.onOutput(now + 29_000_000_000L, 901, 120_000);
                assertTrue(stamps.report().contains("limit 4"));
                for (int i = 1; i <= 120; i++) {
                    stamps.onOutput(now + 29_000_000_000L + i * FRAME_NS, 901 + i, 120_000);
                }
                assertEquals("", stamps.report());
                now += 30_000_000_000L;
            }
        }
    }

    @Test public void slowPanelsHaveThreeRefreshesForDisplayTimes() {
        SurfaceStamps stamps = new SurfaceStamps();
        long now = 1_000_000_000L;
        assertTrue(stamps.reserve(now, now + 95_000_000L, true, now / 30));
        assertFalse(stamps.reserve(now, now + 101_000_000L, true, now / 30));
        assertFalse(stamps.reserve(now, now + 81_000_000L, true, now / 60));
    }

    @Test public void gapWithoutContinuingInputKeepsTheFastScreenLimitAndClearsOldPeaks() throws Exception {
        try (Fixture f = new Fixture(1, new IntRing())) {
            f.direct(120);
            MediaCodecDecoderRenderer r = f.renderer;
            long now = f.firstVsync;
            r.testClockNs = now;
            r.framePresenter.noteDecoderOutput(0, now / 1000, now);
            for (int i = 0; i < 4; i++) r.framePresenter.releaseOutputFrame(i, now + 55_000_000L);
            now += 56_000_000L;
            r.testClockNs = now;
            r.numFramesIn++;
            r.framePresenter.noteDecoderOutput(4, now / 1000, now);
            for (int i = 4; i < 8; i++) r.framePresenter.releaseOutputFrame(i, now + 15_000_000L);
            assertEquals(4, f.ahead(now));
            String report = r.framePresenter.surfaceStamps.onStall(now + 250_000_000L, false, 120_000);
            assertTrue(report, report.contains("peak 4 ahead, 15.00 ms"));
            assertFalse(report, report.contains("holds off"));
        }
    }

    @Test public void aSlowerStreamOnAFastScreenStillHasRoomForEight() throws Exception {
        try (Fixture f = new Fixture(1, new IntRing())) {
            f.direct(120);
            f.renderer.setStreamFrameRateMilliHz(60_000);
            f.renderer.testClockNs = f.firstVsync;
            for (int i = 0; i < 9; i++) {
                long due = f.firstVsync + 35_000_000L;
                f.renderer.framePresenter.releaseOutputFrame(i, due);
                assertEquals(i < 8 ? due : f.firstVsync, (long) f.state.releaseTimestamps.get(i));
            }
        }
    }

    @Test public void bypassDoesNotBookTheRejectedTurnInTheCsvOrTheGrid() throws Exception {
        try (Fixture f = new Fixture(1, new IntRing())) {
            f.direct(60);
            MediaCodecDecoderRenderer r = f.renderer;
            long now = f.firstVsync;
            r.vsyncTimeNs = now;
            r.vsyncPresentationDeadlineNs = 90_000_000L;
            f.decode(0, now);
            assertEquals(now, (long) f.state.releaseTimestamps.get(0));
            assertFalse(r.refreshSlots.earliestClaimed(now, now, r.vsyncIntervalNs, 90_000_000L));
            r.frameLatencyStats.discardPending("stream_ended");
            java.io.StringWriter csv = new java.io.StringWriter();
            r.frameLatencyStats.writeCsv(csv);
            List<String> columns = Arrays.asList(FrameLatencyStats.CSV_HEADER.trim().split(","));
            String[] row = csv.toString().trim().split(",", -1);
            assertEquals(Long.toString(now), row[columns.indexOf("release_timestamp_ns")]);
            assertEquals(Long.toString(now), row[columns.indexOf("handoff_ns")]);
        }
    }

    @Test public void aRealStallSeesTheLeadThatExpiredBeforeTheWatchdog() throws Exception {
        for (long lead : new long[] {25_000_000L, 45_000_000L, 55_000_000L}) {
            try (Fixture f = new Fixture(1, new IntRing())) {
                f.direct(120);
                MediaCodecDecoderRenderer r = f.renderer;
                r.numFramesOut = 1;
                r.testClockNs = f.firstVsync;
                for (int i = 0; i < 4; i++) r.framePresenter.releaseOutputFrame(i, f.firstVsync + lead);
                r.recovery.onOutputPollTimeout();
                for (int frame = 0; frame <= 30; frame++) {
                    r.lastVideoFrameTimeMs = frame * 1000 / 120;
                    r.testClockNs = f.firstVsync + r.lastVideoFrameTimeMs * 1_000_000L;
                    r.numFramesIn = frame + 1;
                    assertEquals(frame == 30, r.recovery.consumeStallIdrRequest());
                }
                r.testClockNs += 5_000_000_000L;
                r.stopping = true;
                r.recovery.resetHungDecoder(5000);
                String report = r.framePresenter.surfaceStamps.report();
                String peak = "0 ahead, worst 0.00 ms, peak 4 ahead, " + lead / 1_000_000L + ".00 ms";
                assertTrue(report, report.contains("stall IDR " + peak));
                assertTrue(report, report.contains("input timeout " + peak));
                assertEquals(report, lead > 50_000_000L, report.contains("holds off"));
            }
        }
    }

    @Test public void stallSnapshotsCountUnexpiredStampsAndStopFurtherHoldsForThisStream() throws Exception {
        try (Fixture f = new Fixture(1, new IntRing())) {
            MediaCodecDecoderRenderer r = f.renderer;
            f.direct(60);
            long base = f.firstVsync;
            r.testClockNs = base;
            r.framePresenter.releaseOutputFrame(0, base + 10_000_000L);
            r.framePresenter.releaseOutputFrame(1, base + 30_000_000L);
            r.framePresenter.releaseOutputFrame(2, base + 55_000_000L);
            r.framePresenter.releaseOutputFrame(3, base + 40_000_000L);
            assertEquals("leave one free", base, (long) f.state.releaseTimestamps.get(3));
            r.testClockNs += 10_000_000L;
            r.recovery.pendingStallIdr.set(new MediaCodecRecovery.StallWindow(0, 0));
            assertTrue(r.recovery.consumeStallIdrRequest());
            r.framePresenter.releaseOutputFrame(3, base + 40_000_000L);
            assertEquals(r.testClockNs, (long) f.state.releaseTimestamps.get(4));
            r.testClockNs += 5_000_000_000L;
            r.stopping = true; // Exercise the timeout entry point without starting another codec.
            r.recovery.resetHungDecoder(5000);
            String report = r.framePresenter.surfaceStamps.report();
            assertTrue(report, report.contains("stall IDR 2 ahead, worst 45.00 ms"));
            assertTrue(report, report.contains("input timeout 0 ahead, worst 0.00 ms"));
            assertTrue(report, report.contains("holds off"));
            r.streamStartMs = 0;
            r.recovery.resetForSetup();
            r.framePresenter.releaseOutputFrame(4, r.testClockNs + 10_000_000L);
            assertEquals(r.testClockNs, (long) f.state.releaseTimestamps.get(5));
            r.streamStartMs = -1;
            r.recovery.resetForSetup();
            assertEquals("", r.framePresenter.surfaceStamps.report());
            r.framePresenter.releaseOutputFrame(5, r.testClockNs + 10_000_000L);
            assertEquals(r.testClockNs + 10_000_000L, (long) f.state.releaseTimestamps.get(6));
        }
    }

    @Test public void replacementIsReadyWhileDiscardingTheOldOutputIsBlocked() throws Exception {
        try (Fixture fixture = new Fixture(1, new IntRing())) {
            fixture.seed(OLD);
            fixture.start();
            assertTrue("Producer did not begin returning the old buffer", fixture.state.discardEntered.await(5, TimeUnit.SECONDS));

            // The real Choreographer branch runs while the codec's old-buffer release is paused.
            // Previously remove -> codec release -> add left this callback with an empty queue.
            fixture.frame(0);
            assertEquals(Collections.singletonList(NEW), fixture.state.rendered);
            assertEquals(Collections.singletonList(OLD), fixture.state.dropped);
            assertTrue(fixture.queue.isEmpty());
            assertFalse("Codec release held the handoff monitor", fixture.state.codecCallHeldQueueLock);
        }
    }

    @Test public void aStreamAsFastAsThePanelIsReleasedAtOnceAndDropsWhatWaitedForVsync() throws Exception {
        // Issue 7: at 120 fps on 120 Hz, waiting for the vsync callback dropped 6% of the frames.
        try (Fixture fixture = new Fixture(1, new IntRing())) {
            fixture.renderer.setStreamFrameRateMilliHz(120_000);
            ReflectionHelpers.setField(fixture.renderer, "hostPhaseLock", true);
            fixture.state.allowDiscard.countDown();
            fixture.seed(OLD);
            fixture.start();
            fixture.join();
            assertEquals("queued before the switch, older than the new output", Collections.singletonList(OLD), fixture.state.dropped);
            assertEquals(Collections.singletonList(NEW), fixture.state.rendered);
            assertTrue(fixture.queue.isEmpty());
            // The problem report's row tells this path and its drop apart (nightjar#119).
            assertEquals("pace_switch 1", fixture.state.stats.describeDrops(1));
            assertEquals(1L, (long) ReflectionHelpers.getField(fixture.renderer, "balancedOnOutput"));
            assertEquals(0L, (long) ReflectionHelpers.getField(fixture.renderer, "balancedOnVsync"));
        }
    }

    @Test public void withoutPhaseLockAStreamAsFastAsThePanelStillWaitsForVsync() throws Exception {
        // A host without phase lock reports cannot move its capture off the latch: keep the queue.
        try (Fixture fixture = new Fixture(2, new IntRing())) {
            fixture.renderer.setStreamFrameRateMilliHz(120_000);
            ReflectionHelpers.setField(fixture.renderer, "hostPhaseLock", false);
            fixture.state.allowDiscard.countDown();
            fixture.seed(OLD);
            fixture.start();
            fixture.join();
            // The old Balanced queue: the newest output waits for the callback, a late one goes.
            assertTrue(fixture.state.rendered.isEmpty());
            assertEquals(Collections.singletonList(OLD), fixture.state.dropped);
            assertEquals(Collections.singletonList(NEW), fixture.queue.toList());
            assertEquals("replaced 1", fixture.state.stats.describeDrops(1));
            assertEquals(1L, (long) ReflectionHelpers.getField(fixture.renderer, "balancedOnVsync"));
        }
    }

    @Test public void fullQueueDecisionCannotBecomeStaleAfterTheConsumerRemovesAFrame() throws Exception {
        SizeBarrierQueue queue = new SizeBarrierQueue();
        try (Fixture fixture = new Fixture(1, queue)) {
            fixture.seed(OLD);
            fixture.start();
            assertTrue("Producer did not inspect the full queue", queue.sizeRead.await(5, TimeUnit.SECONDS));
            try {
                fixture.frame(0);
            } finally {
                queue.consumerFinished.countDown();
            }
            assertTrue(fixture.state.discardEntered.await(5, TimeUnit.SECONDS));

            // The producer entered its atomic replacement while holding the queue monitor: it evicts OLD
            // and installs NEW, so the consumer gets NEW.
            assertEquals(Collections.singletonList(OLD), fixture.state.dropped);
            assertEquals(Collections.singletonList(NEW), fixture.state.rendered);
            assertTrue(fixture.queue.isEmpty());
        } finally {
            queue.consumerFinished.countDown();
        }
    }

    @Test public void consumerThatFreesTheSlotBeforeEnqueuePreservesTheNextFrame() throws Exception {
        try (Fixture fixture = new Fixture(1, new IntRing())) {
            fixture.seed(OLD);
            fixture.frame(0);
            fixture.start();
            fixture.join();
            assertTrue(fixture.state.dropped.isEmpty());
            assertEquals(Collections.singletonList(NEW), fixture.queue.toList());

            // The fake decoder stopped after its single output; resume just the frame callbacks.
            ReflectionHelpers.setField(fixture.renderer, "stopping", false);
            fixture.frame(1);
            assertEquals(Arrays.asList(OLD, NEW), fixture.state.rendered);
            assertTrue(fixture.queue.isEmpty());
        }
    }

    @Test public void frameTimelineBoundaryJitterDoesNotSkipVsyncsInBalancedEveryFrame() throws Exception {
        // At 120 Hz, truncated vsyncIntervalNs is 8,333,333 ns while 2 true refreshes are
        // 16,666,667 ns. Crossing 2 * intervalNs caused VsyncTimeline.anchorNs to jump back by one
        // full refresh; Balanced's Choreographer cadence must stay monotonic and render every tick.
        try (Fixture fixture = new Fixture(2, new IntRing())) {
            fixture.renderer.setStreamFrameRateMilliHz(120_000);
            ReflectionHelpers.setField(fixture.renderer, "refreshSlotsEnabled", true);
            long base = System.nanoTime();
            long lead = 10_000_000L;
            long[] aheadJitter = {2 * FRAME_NS, 2 * FRAME_NS + 1, 2 * FRAME_NS - 500, 2 * FRAME_NS + 500,
                    2 * FRAME_NS, 2 * FRAME_NS + 1};
            List<Integer> expected = new ArrayList<>();
            long[] anchors = new long[aheadJitter.length];
            for (int tick = 0; tick < aheadJitter.length; tick++) {
                int id = 100 + tick;
                expected.add(id);
                long frameTimeNs = base + tick * FRAME_NS;
                // Advance the release clock with the synthetic callbacks, one picture per refresh.
                fixture.renderer.testClockNs = frameTimeNs;
                fixture.seed(id);
                long expectedPresentNs = frameTimeNs + aheadJitter[tick];
                anchors[tick] = VsyncTimeline.anchorNs(expectedPresentNs, frameTimeNs, FRAME_NS);
                fixture.renderer.onFrameTimeline(frameTimeNs, expectedPresentNs, expectedPresentNs - lead);
            }
            assertEquals("every vsync must render without skipping across anchorNs steps", expected,
                    fixture.state.rendered);
            assertTrue(fixture.queue.isEmpty());
            // Every panel-rate release is stamped half a refresh ahead of a refresh on the live
            // vsync grid (via RefreshSlots), and consecutive outputs advance by one refresh.
            assertEquals(expected.size(), fixture.state.releaseTimestamps.size());
            for (int i = 0; i < fixture.state.releaseTimestamps.size(); i++) {
                long slotNs = fixture.state.releaseTimestamps.get(i) + FRAME_NS / 2;
                assertEquals("release " + i + " should lie on the live vsync grid", 0L,
                        Math.floorMod(slotNs - anchors[i], FRAME_NS));
            }
            long firstStep = fixture.state.releaseTimestamps.get(1) - fixture.state.releaseTimestamps.get(0);
            assertTrue("consecutive outputs should claim consecutive refreshes, got " + firstStep,
                    firstStep >= FRAME_NS - 10_000L && firstStep <= FRAME_NS + 10_000L);
        }
    }

    @Test public void balancedDirectPathKeepsTwoFrameBurstAcrossConsecutiveRefreshesWithoutLatchLeadWait() throws Exception {
        try (Fixture fixture = new Fixture(1, new IntRing())) {
            fixture.renderer.setStreamFrameRateMilliHz(120_000);
            ReflectionHelpers.setField(fixture.renderer, "hostPhaseLock", true);
            ReflectionHelpers.setField(fixture.renderer, "refreshSlotsEnabled", true);
            ReflectionHelpers.setField(fixture.renderer, "vsyncPresentationDeadlineNs", 11_330_000L);
            // An ARR screen with VRR off pins a fixed refresh and plans refresh slots (nightjar#382).
            ReflectionHelpers.setField(fixture.renderer, "outputHasArrSupport", true);
            fixture.state.outputs = new int[] {20, 21};
            fixture.state.anchorVsyncOnFirstOutput = true;
            fixture.renderer.testClockNs = fixture.firstVsync;
            fixture.state.allowDiscard.countDown();

            fixture.start();
            fixture.join();

            assertTrue("two-frame burst must not drop either frame", fixture.state.dropped.isEmpty());
            assertEquals(Arrays.asList(20, 21), fixture.state.rendered);
            assertEquals(2, fixture.state.releaseTimestamps.size());
            assertEquals("both outputs should land on consecutive refreshes", FRAME_NS,
                    fixture.state.releaseTimestamps.get(1) - fixture.state.releaseTimestamps.get(0));
            assertEquals(2.0, fixture.state.stats.summarize()[2][0], 0.0);
            FrameLatencyMetrics metrics = ReflectionHelpers.getField(fixture.state.stats, "metrics");
            long[][] samples = ReflectionHelpers.getField(metrics, "samples");
            double wait1Ms = samples[2][0] / 1_000_000.0;
            double wait2Ms = samples[2][1] / 1_000_000.0;
            assertTrue("Frame 1 Display wait should exclude latch lead (< 1 ms), got " + wait1Ms, wait1Ms < 1.0);
            assertEquals("Frame 2 Display wait should match one-refresh hold", FRAME_NS / 1_000_000.0, wait2Ms, 1.0);
        }
    }

    @Test public void balancedDirectPathDropsMiddleFrameOfThreeOutputBurstAsCatchUp() throws Exception {
        try (Fixture fixture = new Fixture(1, new IntRing())) {
            fixture.renderer.setStreamFrameRateMilliHz(120_000);
            ReflectionHelpers.setField(fixture.renderer, "hostPhaseLock", true);
            ReflectionHelpers.setField(fixture.renderer, "refreshSlotsEnabled", true);
            ReflectionHelpers.setField(fixture.renderer, "vsyncPresentationDeadlineNs", 11_330_000L);
            // An ARR screen with VRR off pins a fixed refresh and plans refresh slots (nightjar#382).
            ReflectionHelpers.setField(fixture.renderer, "outputHasArrSupport", true);
            fixture.state.outputs = new int[] {20, 21, 22};
            fixture.state.anchorVsyncOnFirstOutput = true;
            fixture.renderer.testClockNs = fixture.firstVsync;
            fixture.state.allowDiscard.countDown();

            fixture.start();
            fixture.join();

            assertEquals(Collections.singletonList(21), fixture.state.dropped);
            assertEquals(Arrays.asList(20, 22), fixture.state.rendered);
            assertEquals("catch_up 1", fixture.state.stats.describeDrops(1));
            assertEquals(2, fixture.state.releaseTimestamps.size());
            assertEquals(FRAME_NS,
                    fixture.state.releaseTimestamps.get(1) - fixture.state.releaseTimestamps.get(0));
        }
    }

    @Test public void balancedEveryFrameOnVsyncExcludesLatchLeadFromDisplayWait() throws Exception {
        try (Fixture fixture = new Fixture(2, new IntRing())) {
            fixture.renderer.setStreamFrameRateMilliHz(120_000);
            ReflectionHelpers.setField(fixture.renderer, "refreshSlotsEnabled", true);
            long base = System.nanoTime();
            long lead = 10_000_000L;
            // Hold the queue wait at 250 us so JVM scheduling cannot become display wait.
            fixture.renderer.testClockNs = base - 250_000L;
            fixture.seed(100);
            fixture.renderer.testClockNs = base;
            long expectedPresentNs = base + 2 * FRAME_NS;
            long anchor = VsyncTimeline.anchorNs(expectedPresentNs, base, FRAME_NS);
            fixture.renderer.onFrameTimeline(base, expectedPresentNs, expectedPresentNs - lead);

            assertEquals(Collections.singletonList(100), fixture.state.rendered);
            assertEquals(1, fixture.state.releaseTimestamps.size());
            assertEquals(anchor + 2 * FRAME_NS - FRAME_NS / 2, (long) fixture.state.releaseTimestamps.get(0));
            double[][] summary = fixture.state.stats.summarize();
            assertEquals(1.0, summary[2][0], 0.0);
            assertEquals("Display wait should exclude latch lead", 0.25, summary[2][1], 0.0001);
        }
    }

    @Test public void lowestLatencyStillDropsOlderOutputOfTwoFrameBurstAsCatchUp() throws Exception {
        try (Fixture fixture = new Fixture(1, new IntRing())) {
            PreferenceConfiguration prefs = ReflectionHelpers.getField(fixture.renderer, "prefs");
            prefs.framePacing = FRAME_PACING_MIN_LATENCY;
            fixture.renderer.setStreamFrameRateMilliHz(120_000);
            ReflectionHelpers.setField(fixture.renderer, "hostPhaseLock", true);
            ReflectionHelpers.setField(fixture.renderer, "refreshSlotsEnabled", true);
            ReflectionHelpers.setField(fixture.renderer, "vsyncPresentationDeadlineNs", 11_330_000L);
            // An ARR screen with VRR off pins a fixed refresh and plans refresh slots (nightjar#382).
            ReflectionHelpers.setField(fixture.renderer, "outputHasArrSupport", true);
            fixture.state.outputs = new int[] {20, 21};
            fixture.state.anchorVsyncOnFirstOutput = true;
            fixture.renderer.testClockNs = fixture.firstVsync;
            fixture.state.allowDiscard.countDown();

            fixture.start();
            fixture.join();

            assertEquals(Collections.singletonList(20), fixture.state.dropped);
            assertEquals(Collections.singletonList(21), fixture.state.rendered);
            assertEquals("catch_up 1", fixture.state.stats.describeDrops(1));
        }
    }

    /**
     * A hotspot delivers two pictures at once every 33 ms (60 fps on 120 Hz, no phase lock): after twelve such bunches
     * within two seconds both are shown, a frame apart.
     */
    @Test public void aLineThatDeliversInBunchesGetsASecondPlace() throws Exception {
        try (Fixture fixture = new Fixture(2, new IntRing())) {
            fixture.renderer.bunchesEnabled = true;
            fixture.bunches(20);
            // Of each pair the first is even. The twelfth bunch is seen when its second picture comes.
            List<Integer> dropped = new ArrayList<>(), rendered = new ArrayList<>();
            for (int bunch = 0; bunch < 20; bunch++) {
                if (bunch < 12) dropped.add(100 + 2 * bunch);
                else rendered.add(100 + 2 * bunch);
                rendered.add(101 + 2 * bunch);
            }
            assertEquals(dropped, fixture.state.dropped);
            assertEquals(rendered, fixture.state.rendered);
            assertEquals("replaced 12", fixture.state.stats.describeDrops(12));
            assertEquals(8L, fixture.renderer.bunches.waited());
            assertEquals(1L, fixture.renderer.bunches.opened());
            assertFalse("Codec release held the handoff monitor", fixture.state.codecCallHeldQueueLock);
        }
    }

    @Test public void aDecoderWithFewOutputsAndTheDebugSwitchKeepTheSinglePlace() throws Exception {
        for (boolean enabled : new boolean[] {true, false}) {
            try (Fixture fixture = new Fixture(enabled ? 1 : 2, new IntRing())) {
                fixture.renderer.bunchesEnabled = enabled;
                fixture.bunches(20);
                assertEquals("replaced 20", fixture.state.stats.describeDrops(20));
                assertEquals(20, fixture.state.rendered.size());
                assertEquals("the report still says what the line did", 1L, fixture.renderer.bunches.opened());
            }
        }
    }

    /** Another way of pacing takes over and throws away what waited: the next picture has waited behind nothing. */
    @Test public void aPictureThrownAwayAtAPaceSwitchLeavesNoTrace() throws Exception {
        try (Fixture fixture = new Fixture(2, new IntRing())) {
            fixture.renderer.bunchesEnabled = true;
            long now = fixture.bunches(13);
            fixture.output(10, now + 1_000_000L);
            fixture.output(11, now + 2_000_000L);
            fixture.renderer.testClockNs = now + 3_000_000L;
            fixture.renderer.doFrame(now + 3_000_000L);
            assertEquals(Collections.singletonList(11), fixture.queue.toList());
            long waited = fixture.renderer.bunches.waited();
            fixture.renderer.framePresenter.dropOutputsQueuedForDisplay();
            fixture.output(12, now + 30_000_000L);
            fixture.renderer.testClockNs = now + 33_000_000L;
            fixture.renderer.doFrame(now + 33_000_000L);
            assertEquals(12, (int) fixture.state.rendered.get(fixture.state.rendered.size() - 1));
            assertEquals(waited, fixture.renderer.bunches.waited());
        }
    }

    @Test public void bothOutputsGoBackToTheDecoderWhenItRefusesTheFirst() throws Exception {
        try (Fixture fixture = new Fixture(2, new IntRing())) {
            fixture.renderer.bunchesEnabled = true;
            long now = fixture.bunches(13);
            fixture.output(50, now + 1_000_000L);
            fixture.output(51, now + 2_000_000L);
            fixture.state.dropped.clear();
            fixture.state.refused = 50;
            assertThrows(IllegalStateException.class, () -> fixture.output(52, now + 250_000_000L));
            assertEquals(Arrays.asList(50, 51), fixture.state.dropped);
            assertEquals(Collections.singletonList(52), fixture.queue.toList());
        }
    }

    @Test public void onlyTheNewestGoesOnWhereTwoWaitAllTheTime() throws Exception {
        try (Fixture fixture = new Fixture(2, new IntRing())) {
            fixture.renderer.bunchesEnabled = true;
            long now = fixture.bunches(13);
            fixture.state.dropped.clear();
            fixture.state.rendered.clear();
            // Two at once, and from then on one for each the display takes: the queue never runs empty.
            fixture.output(10, now += 33_000_000L);
            for (int i = 11; i < 40; i++) {
                fixture.output(i, now + 1_000_000L);
                fixture.renderer.testClockNs = now + 2_000_000L;
                fixture.renderer.doFrame(now + 2_000_000L);
                now += 2 * FRAME_NS;
            }
            assertEquals("the one that waited goes, once", 1, fixture.state.dropped.size());
            assertEquals("and the newest one is shown at once", 39,
                    (int) fixture.state.rendered.get(fixture.state.rendered.size() - 1));
            assertTrue(fixture.queue.isEmpty());

            // Without a vsync both can still be there when the next picture comes.
            fixture.state.dropped.clear();
            fixture.output(50, now);
            fixture.output(51, now + 1_000_000L);
            assertTrue(fixture.state.dropped.isEmpty());
            fixture.output(52, now + 250_000_000L);
            assertEquals(Arrays.asList(50, 51), fixture.state.dropped);
            assertEquals(Collections.singletonList(52), fixture.queue.toList());
        }
    }

    /**
     * At 60 fps on 120 Hz a picture's turn is every other vsync, and a late one moves them. Two seconds of bunches leave the
     * turns where every picture of the even line after them waits 9 ms: once it counts as even, they start anew.
     */
    @Test public void theTurnsStartAnewOnceTheLineIsEvenAgain() throws Exception {
        int atOnceAt = firstPictureShownAtOnceAfterBunches(2, true);
        assertTrue("ten seconds after the last bunch, not " + atOnceAt + " pictures", atOnceAt > 580 && atOnceAt < 620);
        assertEquals("a decoder with few outputs stays as it was", -1, firstPictureShownAtOnceAfterBunches(1, true));
        assertEquals("so does the debug switch", -1, firstPictureShownAtOnceAfterBunches(2, false));
    }

    /** Twenty bunches, then 700 pictures of an even line. -1: every one of them waited for its later turn. */
    private static int firstPictureShownAtOnceAfterBunches(int capacity, boolean enabled) throws Exception {
        try (Fixture fixture = new Fixture(capacity, new IntRing())) {
            fixture.renderer.bunchesEnabled = enabled;
            long base = fixture.bunches(20) + 3_000_000L;
            fixture.output(50, base - 1_000_000L);
            fixture.renderer.testClockNs = base;
            fixture.renderer.doFrame(base);
            int atOnceAt = -1;
            for (int i = 0; i < 700; i++) {
                long vsync = base + (2 * i + 1) * FRAME_NS;
                int index = 60 + i % 8;
                fixture.output(index, vsync - 1_000_000L);
                fixture.renderer.testClockNs = vsync;
                fixture.renderer.doFrame(vsync);
                boolean atOnce = fixture.queue.isEmpty();
                if (atOnce && atOnceAt < 0) atOnceAt = i;
                assertEquals("picture " + i, atOnceAt >= 0, atOnce);
                fixture.renderer.testClockNs = vsync + FRAME_NS;
                fixture.renderer.doFrame(vsync + FRAME_NS);
                assertTrue("picture " + i, fixture.queue.isEmpty());
            }
            return atOnceAt;
        }
    }

    @Test public void balancedSixtyOnOneTwentyMissedVsyncDoesNotDoubleJudder() throws Exception {
        try (Fixture fixture = new Fixture(1, new IntRing())) {
            long iv120 = 8_333_333L;
            ReflectionHelpers.setField(fixture.renderer, "vsyncIntervalNs", iv120);
            fixture.state.allowDiscard.countDown();

            // Tick 0: frame 10 renders on time.
            fixture.seed(10);
            fixture.renderer.doFrame(fixture.firstVsync);
            assertEquals(Collections.singletonList(10), fixture.state.rendered);

            // Tick 1 (8.33 ms): not due. Tick 2 (16.67 ms): due, but queue is empty (missed!).
            fixture.renderer.doFrame(fixture.firstVsync + iv120);
            fixture.renderer.doFrame(fixture.firstVsync + 2 * iv120);
            assertEquals(1, fixture.state.rendered.size());

            // Tick 3 (25.00 ms): frame 11 arrives and renders (+25.0 ms after tick 0).
            fixture.seed(11);
            fixture.renderer.doFrame(fixture.firstVsync + 3 * iv120);
            assertEquals(Arrays.asList(10, 11), fixture.state.rendered);

            // A 25 ms gap followed by an 8.33 ms gap is a second visible judder.
            // Frame 12 is already queued at tick 4 but its new turn is tick 5.
            fixture.seed(12);
            fixture.renderer.doFrame(fixture.firstVsync + 4 * iv120);
            assertEquals(Arrays.asList(10, 11), fixture.state.rendered);
            assertEquals(Collections.singletonList(12), fixture.queue.toList());

            fixture.renderer.doFrame(fixture.firstVsync + 5 * iv120);
            assertEquals(Arrays.asList(10, 11, 12), fixture.state.rendered);
            assertTrue(fixture.queue.isEmpty());

            // A few microseconds of jitter on the next callbacks must keep the new grid.
            fixture.seed(13);
            fixture.renderer.doFrame(fixture.firstVsync + 6 * iv120 + 5_000);
            assertEquals(Collections.singletonList(13), fixture.queue.toList());
            fixture.renderer.doFrame(fixture.firstVsync + 7 * iv120 - 5_000);
            assertEquals(Arrays.asList(10, 11, 12, 13), fixture.state.rendered);
            assertTrue(fixture.state.dropped.isEmpty());
        }
    }

    /** Force the old size/poll race, but never wait for a consumer while holding its monitor. */
    private static final class SizeBarrierQueue extends IntRing {
        final CountDownLatch sizeRead = new CountDownLatch(1);
        final CountDownLatch consumerFinished = new CountDownLatch(1);
        boolean observed;

        @Override int size() {
            int size = super.size();
            if (!observed && size == 1) {
                observed = true;
                sizeRead.countDown();
                if (!Thread.holdsLock(this)) await(consumerFinished);
            }
            return size;
        }
    }

    private static final class State {
        MediaCodecDecoderRenderer renderer;
        FrameLatencyStats stats;
        IntRing queue;
        final CountDownLatch discardEntered = new CountDownLatch(1);
        final CountDownLatch allowDiscard = new CountDownLatch(1);
        final List<Integer> dropped = new ArrayList<>();
        final List<Integer> rendered = new ArrayList<>();
        final List<Long> releaseTimestamps = new ArrayList<>();
        int[] outputs = {NEW};
        int nextOutput, refused = -1;
        boolean anchorVsyncOnFirstOutput, codecCallHeldQueueLock;
    }

    private static final class Fixture implements AutoCloseable {
        final ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create();
        final MediaCodecDecoderRenderer renderer;
        final IntRing queue;
        final State state = new State();
        final MediaCodec codec;
        final long firstVsync = System.nanoTime();

        Fixture(int capacity, IntRing queue) throws Exception {
            ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
            prefs.framePacing = FRAME_PACING_BALANCED;
            renderer = new MediaCodecDecoderRenderer(activity.get(), prefs, null, 0, false, false, "", null);
            // Slower than the panel, so Balanced paces on vsync (FramePacingPolicy.balancedPacesOnVsync).
            renderer.setStreamFrameRateMilliHz(60_000);
            this.queue = queue;
            ReflectionHelpers.setField(renderer, "outputBufferQueue", queue);
            ReflectionHelpers.setField(renderer, "outputBufferQueueLimit", capacity);
            ReflectionHelpers.setField(renderer, "outputVsyncAvailable", true);
            ReflectionHelpers.setField(renderer, "vsyncIntervalNs", FRAME_NS);
            ReflectionHelpers.setField(renderer, "appVsyncOffsetNs", 0L);
            state.renderer = renderer;
            state.queue = queue;
            state.stats = ReflectionHelpers.getField(renderer, "frameLatencyStats");
            QueuedCodec.state = state;
            codec = MediaCodec.createDecoderByType("video/hevc");
            ReflectionHelpers.setField(renderer, "videoDecoder", codec);
        }

        void direct(int hz) {
            renderer.hostPhaseLock = true;
            renderer.refreshSlotsEnabled = true;
            renderer.setStreamFrameRateMilliHz(hz * 1000);
            renderer.vsyncIntervalNs = 1_000_000_000L / hz;
            renderer.vsyncPresentationDeadlineNs = 12_300_000L;
            state.outputs = new int[0];
            state.allowDiscard.countDown();
        }

        void decode(int index, long now) {
            renderer.testClockNs = now;
            MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
            info.presentationTimeUs = now / 1000;
            state.stats.onDecoderInput(++renderer.numFramesIn, info.presentationTimeUs, now, now, now, (char) 0);
            renderer.framePresenter.handleDecodedOutput(index, now, info, now);
        }

        int ahead(long now) {
            int held = 0;
            for (long stamp : state.releaseTimestamps) if (stamp > now) held++;
            return held;
        }

        void seed(int index) {
            long now = renderer.nowNs();
            state.stats.onDecoderInput(index, index, now, now, now, (char) 0);
            state.stats.onDecoderOutput(index, index, now);
            queue.add(index);
        }

        /** The decoder puts out a picture at nowNs, and Balanced queues it for the vsync. */
        void output(int index, long nowNs) {
            renderer.testClockNs = nowNs;
            state.stats.onDecoderInput(index, index, nowNs, nowNs, nowNs, (char) 0);
            state.stats.onDecoderOutput(index, index, nowNs);
            renderer.framePresenter.queueOutputForDisplay(index, index);
        }

        /** So many bunches of two pictures every 33 ms from 100 on, with the vsyncs in between. Returns the last vsync. */
        long bunches(int count) {
            state.allowDiscard.countDown();
            for (int vsync = 0; ; vsync++) {
                long at = firstVsync + vsync * FRAME_NS;
                if (vsync % 4 == 0) {
                    int bunch = vsync / 4;
                    if (bunch == count) return at;
                    output(100 + 2 * bunch, at + 1_000_000L);
                    output(101 + 2 * bunch, at + 2_000_000L);
                }
                renderer.testClockNs = at + 3_000_000L;
                renderer.doFrame(at + 3_000_000L);
            }
        }

        /** The vsync callback once per stream frame (two refreshes at 60 fps on 120 Hz). */
        void frame(int tick) {
            renderer.doFrame(firstVsync + tick * 2 * FRAME_NS);
        }

        void start() {
            ReflectionHelpers.callInstanceMethod(renderer, "startRendererThread");
        }

        void join() throws InterruptedException {
            Thread thread = ReflectionHelpers.getField(renderer, "rendererThread");
            if (thread != null) {
                thread.join(5000);
                assertFalse("Renderer thread did not finish", thread.isAlive());
            }
        }

        @Override public void close() throws Exception {
            state.allowDiscard.countDown();
            if (queue instanceof SizeBarrierQueue) ((SizeBarrierQueue) queue).consumerFinished.countDown();
            ReflectionHelpers.setField(renderer, "stopping", true);
            join();
            Choreographer.getInstance().removeFrameCallback(renderer);
            renderer.stop();
            codec.release();
            activity.close();
        }
    }

    private static void await(CountDownLatch latch) {
        try {
            if (!latch.await(5, TimeUnit.SECONDS)) throw new AssertionError("Timed out waiting for the controlled interleaving");
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            throw new AssertionError(e);
        }
    }

    @Implements(MediaCodec.class)
    public static class QueuedCodec extends ShadowMediaCodec {
        static State state;

        @Implementation public int dequeueOutputBuffer(MediaCodec.BufferInfo info, long timeoutUs) {
            if (state.nextOutput >= state.outputs.length) {
                if (timeoutUs > 0) {
                    ReflectionHelpers.setField(state.renderer, "stopping", true);
                }
                return MediaCodec.INFO_TRY_AGAIN_LATER;
            }
            int id = state.outputs[state.nextOutput++];
            long now = state.renderer.nowNs();
            if (state.anchorVsyncOnFirstOutput && state.nextOutput == 1) {
                synchronized (state.renderer.vsyncMonitor) {
                    // A latch just passed: the burst has almost a whole refresh before the next one.
                    state.renderer.vsyncTimeNs = now + state.renderer.vsyncPresentationDeadlineNs - 100_000L;
                }
            }
            info.presentationTimeUs = id;
            state.stats.onDecoderInput(id, id, now, now, now, (char) 0);
            return id;
        }

        @Implementation public void releaseOutputBuffer(int index, boolean render) {
            if (render) {
                state.codecCallHeldQueueLock |= Thread.holdsLock(state.queue);
                state.rendered.add(index);
                state.releaseTimestamps.add(0L);
                return;
            }
            state.dropped.add(index);
            state.codecCallHeldQueueLock |= Thread.holdsLock(state.queue);
            state.discardEntered.countDown();
            await(state.allowDiscard);
            if (index == state.refused) throw new IllegalStateException("refused");
        }

        @Implementation public void releaseOutputBuffer(int index, long timestampNs) {
            state.codecCallHeldQueueLock |= Thread.holdsLock(state.queue);
            state.rendered.add(index);
            state.releaseTimestamps.add(timestampNs);
        }
    }
}
