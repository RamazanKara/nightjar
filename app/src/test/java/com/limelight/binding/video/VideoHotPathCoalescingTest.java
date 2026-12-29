package com.limelight.binding.video;

import com.limelight.nvstream.jni.NightjarJni;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Test;

import java.util.concurrent.atomic.AtomicInteger;

import static org.junit.Assert.*;

public class VideoHotPathCoalescingTest {
    @Test
    public void hostFrameClockCachesContentRateBetweenQueuedFrames() {
        AtomicInteger contentRateCalls = new AtomicInteger();
        int[] bridgeRate = {120_000};
        HostFrameClock.Bridge bridge = new HostFrameClock.Bridge() {
            @Override public void start(int minIntervalUs, boolean adaptive) {}
            @Override public void stop() {}
            @Override public void reset() {}
            @Override public boolean schedule(long hostUs, long readyNs, long[] out) { return false; }
            @Override public boolean stats(long[] out) { return false; }
            @Override public boolean offset(long[] out) { return false; }
            @Override public void probe() {}
            @Override public boolean scheduleOnGrid(long hostUs, long readyNs, long anchorNs, long intervalNs,
                                                    long leadNs, long slackNs, long[] out) { return false; }
            @Override public void observe(long hostUs) {}
            @Override public int contentRate() {
                contentRateCalls.incrementAndGet();
                return bridgeRate[0];
            }
        };

        HostFrameClock clock = new HostFrameClock(bridge, 60_000);
        assertEquals(0, clock.contentRateMilliHz());
        assertEquals(0, contentRateCalls.get());

        clock.start(120f, false, false, true);
        try {
            // Multiple reads before any frame is queued stay cached at 0 with 0 bridge calls.
            assertEquals(0, clock.contentRateMilliHz());
            assertEquals(0, clock.contentRateMilliHz());
            assertEquals(0, contentRateCalls.get());

            clock.onQueued(1000L, 90_000_000L);
            assertEquals(120_000, clock.contentRateMilliHz());
            assertEquals(120_000, clock.contentRateMilliHz());
            assertEquals(120_000, clock.contentRateMilliHz());
            assertEquals("Multiple reads within one frame must hit Bridge once", 1, contentRateCalls.get());

            bridgeRate[0] = 60_000;
            clock.onQueued(2000L, 90_016_667L);
            assertEquals(60_000, clock.contentRateMilliHz());
            assertEquals(2, contentRateCalls.get());

            clock.reset();
            assertEquals(0, clock.contentRateMilliHz());
            assertEquals(2, contentRateCalls.get());
        } finally {
            clock.stop();
        }
        assertEquals(0, clock.contentRateMilliHz());
    }

    @Test
    public void pureJavaFramePacingAndAdaptiveHelpersMatchPolicyEdgeCases() {
        NightjarJni.ensureLibraryLoaded();
        for (int a = 0; a < 2; a++) {
            for (int b = 0; b < 2; b++) {
                for (int c = 0; c < 2; c++) {
                    boolean ba = a != 0, bb = b != 0, bc = c != 0;
                    assertEquals(
                            NightjarPolicyJni.displayBoolGate(0, 0, ba, bb, bc, false, false),
                            DisplayFrameRatePolicy.adaptiveInUse(ba, bb, bc));
                }
            }
        }

        // schedulesFrames: hostTimes && ordinal != Balanced/CapFps/MaxSmoothness.
        assertTrue(FramePacingPolicy.schedulesFrames(true, PreferenceConfiguration.FRAME_PACING_MIN_LATENCY));
        assertTrue(FramePacingPolicy.schedulesFrames(true, 99));
        assertFalse(FramePacingPolicy.schedulesFrames(true, PreferenceConfiguration.FRAME_PACING_BALANCED));
        assertFalse(FramePacingPolicy.schedulesFrames(true, PreferenceConfiguration.FRAME_PACING_CAP_FPS));
        assertFalse(FramePacingPolicy.schedulesFrames(true, PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS));
        assertFalse(FramePacingPolicy.schedulesFrames(false, PreferenceConfiguration.FRAME_PACING_MIN_LATENCY));

        // Saturation boundary in isFrameDue.
        assertTrue(FramePacingPolicy.isFrameDue(Long.MIN_VALUE + 100L, Long.MIN_VALUE, 1_000_000L));
        assertFalse(FramePacingPolicy.isFrameDue(100_000L, 90_000L, 10_000L));
        assertTrue(FramePacingPolicy.isFrameDue(100_000L, 95_000L, 10_000L));

        // shouldDrainOutput handles MAX_OUTPUT_DRAIN, smooth age cap, and invalid fps cleanly.
        assertFalse(FramePacingPolicy.shouldDrainOutput(
                PreferenceConfiguration.FRAME_PACING_MIN_LATENCY, 1L, 1_000_000L, 0,
                FramePacingPolicy.MAX_OUTPUT_DRAIN));
        assertTrue(FramePacingPolicy.shouldDrainOutput(
                PreferenceConfiguration.FRAME_PACING_MIN_LATENCY, 1L, 1_000_000L, 0, 0));
        assertFalse(FramePacingPolicy.shouldDrainOutput(
                PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS, 100L, 15_000_000L, 120_000, 0));
        assertTrue(FramePacingPolicy.shouldDrainOutput(
                PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS, 100L, 25_000_000L, 120_000, 0));
        try {
            FramePacingPolicy.shouldDrainOutput(
                    PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS, 100L, 25_000_000L, 0, 0);
            fail("Expected IllegalArgumentException on fps=0");
        } catch (IllegalArgumentException expected) {
        }

        // streamExceedsDisplayRefresh matches 2% margin rule.
        assertTrue(FramePacingPolicy.streamExceedsDisplayRefresh(90_000, 16_666_667L));
        assertFalse(FramePacingPolicy.streamExceedsDisplayRefresh(60_000, 16_666_667L));
        assertFalse(FramePacingPolicy.streamExceedsDisplayRefresh(60_000, 0L));
    }

    @Test
    public void debtDisplayQueueWatchAndInFlightCoalesceAcrossJniCleanly() {
        NightjarJni.ensureLibraryLoaded();
        try (DecoderQueuePolicy.Debt debt = new DecoderQueuePolicy.Debt();
             DisplayQueueWatch dq = new DisplayQueueWatch();
             DecoderQueuePolicy.InFlight inFlight = new DecoderQueuePolicy.InFlight()) {
            long intervalNs = 16_666_667L;
            long excess = debt.onOutput(25_000_000L, 0L, 1_000_000L, intervalNs, 0);
            assertEquals(0L, excess); // first frame anchors min
            assertNull(debt.takeEvent());
            for (int i = 1; i < 25; i++) {
                debt.onOutput(35_000_000L, 0L, 1_000_000L + i * intervalNs, intervalNs, 0);
            }
            assertEquals(debt.shouldDrop(), NightjarPolicyJni.debtOp(3,
                    org.robolectric.util.ReflectionHelpers.getField(debt, "handle"),
                    0, 0, 0, 0, 0, false) != 0);

            dq.configure(true, intervalNs, false);
            dq.onRendered(1_000_000L, 100_000_000L);
            assertNull(dq.takeEvent());
            assertFalse(dq.takeDrop(105_000_000L));

            assertEquals(0, inFlight.countAndRelease(100L, 1L, 1_000L));
            assertEquals(1, inFlight.countAndRelease(100L, 2L, 2_000L));
            assertEquals(2, inFlight.count(100L));
            assertTrue(inFlight.full(100L));
            inFlight.onRendered(1L);
            assertEquals(1, inFlight.count(100L));
        }
    }
}
