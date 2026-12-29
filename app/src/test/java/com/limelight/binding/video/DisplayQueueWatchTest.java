package com.limelight.binding.video;

import org.junit.Test;

import java.util.ArrayList;
import java.util.List;

import static org.junit.Assert.*;

// Nightjar #7: a display that keeps a frame too many waiting for minutes in Low latency and Balanced.
public class DisplayQueueWatchTest {
    private static final long REFRESH_NS = 16_683_000L;
    private static final long MS = 1_000_000L;

    /** A 60 Hz stream on a 60 Hz display: one frame per refresh, its wait from the hand-off to its render time. */
    private static final class Display {
        final DisplayQueueWatch watch = new DisplayQueueWatch();
        final List<String> events = new ArrayList<>();
        long renderNs = 100_000 * MS;
        int drops;

        Display() {
            this(true);
        }

        Display(boolean watched) {
            watch.configure(watched, REFRESH_NS);
        }

        /** Shows frames for {@code seconds}, each waiting {@code waitNs} (or what {@code wait} says per frame). */
        void show(double seconds, java.util.function.LongUnaryOperator wait) {
            long frames = Math.round(seconds * 1e9 / REFRESH_NS);
            for (long i = 0; i < frames; i++) {
                renderNs += REFRESH_NS;
                long handoffNs = renderNs - wait.applyAsLong(i);
                if (watch.takeDrop(handoffNs)) {
                    drops++;
                    take();
                    continue;
                }
                take();
                watch.onRendered(renderNs - handoffNs, renderNs);
                take();
            }
        }

        void show(double seconds, long waitNs) {
            show(seconds, i -> waitNs);
        }

        /** Shows frames waiting {@code waitNs} until one is dropped, for at most {@code seconds}: true when one was. */
        boolean showUntilDrop(double seconds, long waitNs) {
            long frames = Math.round(seconds * 1e9 / REFRESH_NS);
            for (long i = 0; i < frames; i++) {
                int before = drops;
                show(REFRESH_NS / 1e9, waitNs);
                if (drops > before) return true;
            }
            return false;
        }

        void take() {
            String event = watch.takeEvent();
            if (event != null) events.add(event);
        }

        boolean said(String text) {
            for (String event : events) if (event.contains(text)) return true;
            return false;
        }
    }

    @Test
    public void aWaitARefreshOverTheStreamsOwnLevelDropsOneFrameAndIsCheckedAfter() {
        Display display = new Display();
        display.show(12, 30 * MS);
        assertEquals(0, display.drops);
        // A frame too many stays waiting: every frame waits a refresh longer.
        assertTrue(display.showUntilDrop(10, 48 * MS));
        assertTrue(display.events.toString(), display.said("over its lowest level"));
        // The display gave the buffer back.
        display.show(5, 30 * MS);
        assertTrue(display.events.toString(), display.said("down by at least half a refresh"));
        display.show(60, 30 * MS);
        assertEquals(1, display.drops);
    }

    @Test
    public void aSteadyDeepWaitOfUnknownLevelIsProbedOnceAndKeptWhenItDoesNotFall() {
        Display display = new Display();
        // From the start the wait is several refreshes and steady: is a frame too many waiting?
        assertTrue(display.showUntilDrop(15, 60 * MS));
        assertTrue(display.events.toString(), display.said("not known yet"));
        // It was not: the wait stays, and that is this display's own level from now on.
        display.show(60, 60 * MS);
        assertEquals(1, display.drops);
        assertTrue(display.events.toString(), display.said("did not fall by half a refresh"));
        assertFalse("a probe is no miss", display.said("no more drops"));
    }

    @Test
    public void aProbeThatGivesARefreshBackKeepsLookingUntilTheLevelHolds() {
        Display display = new Display();
        // Two frames too many, given back one at a time (the Shield's capture: 72, 57, then 44 ms).
        assertTrue(display.showUntilDrop(15, 74 * MS));
        assertTrue(display.showUntilDrop(15, 58 * MS));
        assertTrue(display.said("down by at least half a refresh"));
        assertTrue("a third probe finds the display's own level", display.showUntilDrop(15, 44 * MS));
        display.show(60, 44 * MS);
        assertEquals(3, display.drops);
        assertTrue(display.said("did not fall by half a refresh"));
    }

    @Test
    public void balancedChecksTheStartupQueueFromHandoffEvenWithAPlan() {
        // Shield (#7). The plan stays 25 ms before render, even across a successful probe.
        for (int[] levels : new int[][] {{72, 57, 44}, {56, 40}}) {
            Display display = new Display();
            for (int waitMs : levels) {
                for (int i = 0; i < 15 * 60; i++) {
                    display.renderNs += REFRESH_NS;
                    long handoff = display.renderNs - waitMs * MS;
                    if (display.watch.takeDrop(handoff)) {
                        display.drops++;
                        break;
                    }
                    display.watch.onShown(handoff, display.renderNs - 25 * MS, display.renderNs);
                    display.take();
                }
            }
            assertEquals(display.events.toString(), levels[0] == 72 ? 3 : 1, display.drops);
            assertEquals(display.drops, display.events.stream().filter(e -> e.contains("not known yet")).count());
            assertEquals(levels.length - 1,
                    display.events.stream().filter(e -> e.contains("down by at least half a refresh")).count());
        }
    }

    @Test
    public void lowLatencyAndUnplannedBalancedStillSeeGrowthFromHandoff() {
        for (boolean lowLatency : new boolean[] {false, true}) {
            Display display = new Display();
            if (lowLatency) display.watch.configure(true, REFRESH_NS, DisplayQueueWatch.Mode.LOW_LATENCY);
            for (int i = 0; i < 30 * 60; i++) {
                display.renderNs += REFRESH_NS;
                long handoff = display.renderNs - 10 * MS - (i < 10 * 60 ? 0 : REFRESH_NS);
                if (display.watch.takeDrop(handoff)) {
                    display.drops++;
                    break;
                }
                display.watch.onShown(handoff, lowLatency ? display.renderNs - MS : 0, display.renderNs);
                display.take();
            }
            assertEquals(1, display.drops);
            assertTrue(display.events.toString(), display.said("over its lowest level"));
        }
    }

    @Test
    public void aDisplayThatReportsTheHandOffNeverDrops() {
        Display display = new Display();
        display.show(120, i -> (1 + i % 3) * MS);
        assertEquals(0, display.drops);
        assertTrue(display.events.isEmpty());
    }

    @Test
    public void theWaitThatClockDriftAddsWithinOneRefreshNeverDrops() {
        // Low latency with the host 45 ppm faster than the display: drift staying under the
        // 3/4-refresh over-floor threshold never triggers a spurious over-floor drop.
        Display display = new Display();
        for (int cycle = 0; cycle < 2; cycle++) {
            final long base = 40 * MS;
            final long[] frame = {0};
            display.show(370, i -> base + Math.min(REFRESH_NS * 3 / 4 - MS / 2, frame[0]++ * 45 * REFRESH_NS / 1_000_000));
        }
        // Only the one probe of a deep wait whose level is not known yet; it finds none too many.
        assertEquals(1, display.drops);
        assertTrue(display.said("did not fall by half a refresh"));
        assertFalse(display.said("over its lowest level"));
    }

    @Test
    public void aSteadyExtraBufferSlightlyBelowOneRefreshStillRecovers() {
        // Shield TV Pro Session B (nightjar#7): floor 42.2 -> 39.9 ms, steady +1 buffer at 56.3 ms
        // (+16.4 ms < 16.683 ms refresh) must still trigger an over-floor recovery drop.
        Display display = new Display();
        assertTrue(display.showUntilDrop(20, 42_200_000L));
        assertTrue(display.said("not known yet"));
        display.show(5, 42_200_000L);
        assertTrue(display.said("did not fall by half a refresh"));
        display.show(12, 39_900_000L);
        assertTrue(display.showUntilDrop(10, 56_300_000L));
        assertTrue(display.events.toString(), display.said("over its lowest level"));
        display.show(5, 39_900_000L);
        assertTrue(display.events.toString(), display.said("down by at least half a refresh"));
        display.show(60, 39_900_000L);
        assertEquals(2, display.drops);
    }

    @Test
    public void dropsThatDoNotLowerTheWaitStopTheWatchForTheStream() {
        Display display = new Display();
        display.show(12, 30 * MS);
        // The wait rises for good (a longer composition path, not a queue): a drop does not change it.
        assertTrue(display.showUntilDrop(10, 50 * MS));
        display.show(4, 50 * MS);
        assertTrue(display.said("did not fall by half a refresh"));
        // The new level is the display's own; a second rise is tried once more, then the watch stops.
        assertTrue(display.showUntilDrop(12, 69 * MS));
        display.show(4, 69 * MS);
        assertEquals(2, display.drops);
        assertTrue(display.events.toString(), display.said("no more drops"));
        display.show(10, 90 * MS);
        display.show(60, 69 * MS);
        assertEquals(2, display.drops);
    }

    @Test
    public void anEarlierRenderTimestampIsLoggedAndLeftOut() {
        Display display = new Display();
        display.show(5, 30 * MS);
        long previous = display.renderNs;
        display.watch.onRendered(8 * MS, previous - 47 * MS);
        display.take();
        assertTrue(display.events.toString(), display.said("ignored non-increasing render timestamp"));
        display.show(30, 30 * MS);
        assertEquals(0, display.drops);
    }

    @Test
    public void appliesOnlyWhereTheDisplaysQueueIsNightjarsToWatch() {
        int fps60 = 60_000;
        assertTrue(DisplayQueueWatch.applies(true, true, false, true, false, fps60, REFRESH_NS));
        // Smoothest and the scheduled modes keep their own queue.
        assertFalse(DisplayQueueWatch.applies(true, false, false, true, false, fps60, REFRESH_NS));
        assertFalse(DisplayQueueWatch.applies(true, true, true, true, false, fps60, REFRESH_NS));
        // No render times (the upscaler, Vulkan), a variable refresh, or no refresh known.
        assertFalse(DisplayQueueWatch.applies(true, true, false, false, false, fps60, REFRESH_NS));
        assertFalse(DisplayQueueWatch.applies(true, true, false, true, true, fps60, REFRESH_NS));
        assertFalse(DisplayQueueWatch.applies(true, true, false, true, false, fps60, 0));
        // A stream slower than the display lets its queue run dry every refresh.
        assertFalse(DisplayQueueWatch.applies(true, true, false, true, false, fps60, REFRESH_NS / 2));
        assertTrue(DisplayQueueWatch.applies(true, true, false, true, false, 120_000, REFRESH_NS));
        assertTrue(DisplayQueueWatch.applies(true, true, false, true, false, 59_940, REFRESH_NS));
        assertFalse(DisplayQueueWatch.applies(true, true, false, true, false, 0, REFRESH_NS));
    }

    @Test
    public void withItsSettingOffTheWatchNeverRunsOrDrops() {
        // Take back display queue delay off: nothing else matters.
        assertFalse(DisplayQueueWatch.applies(false, true, false, true, false, 60_000, REFRESH_NS));
        // The decoder configures the watch with that answer: a frame too many waiting for minutes
        // and an out-of-order callback are neither dropped nor logged.
        Display display = new Display(false);
        display.show(12, 30 * MS);
        display.show(120, 48 * MS);
        display.show(60, 74 * MS);
        display.watch.onRendered(8 * MS, display.renderNs - 47 * MS);
        display.take();
        assertEquals(0, display.drops);
        assertTrue(display.events.toString(), display.events.isEmpty());
    }

    @Test
    public void aRefreshChangeOrAnotherModeStartsOver() {
        Display display = new Display();
        display.show(12, 30 * MS);
        display.watch.configure(true, REFRESH_NS / 2);
        display.take();
        assertTrue(display.said("starting over"));
        display.watch.configure(true, REFRESH_NS);
        // The level 30 ms was forgotten: 62 ms is a new start's level, at most probed, never a rise over 30.
        display.show(12, 62 * MS);
        assertFalse(display.events.toString(), display.said("over its lowest level"));
        assertTrue(display.drops <= 1);
        display.watch.configure(false, REFRESH_NS);
        assertFalse(display.watch.takeDrop(display.renderNs));
    }

    @Test
    public void midStreamOverFloorRecoveryKeepsKnownFloorWithoutSpuriousFollowUpProbe() {
        // Nightjar #7 (Shield C1/C2/R2): startup probe confirms the 41 ms floor, a later
        // over-floor recovery (58 -> 42 ms) frees the extra buffer, and steady playback at
        // 42 ms must not trigger a spurious blind probe 12 s later.
        Display display = new Display();
        assertTrue(display.showUntilDrop(20, 43 * MS));
        display.show(5, 43 * MS);
        assertTrue(display.events.toString(), display.said("did not fall by half a refresh"));
        assertEquals(1, display.drops);

        assertTrue(display.showUntilDrop(12, 61 * MS));
        assertTrue(display.events.toString(), display.said("over its lowest level"));
        assertEquals(2, display.drops);

        display.show(95, 44 * MS);
        assertTrue(display.events.toString(), display.said("down by at least half a refresh"));
        assertEquals("must not run a blind probe after recovering to known floor", 2, display.drops);
    }

    @Test
    public void relativeOnlyModeSkipsStartupProbeAndRecoversExtraBuffer() {
        Display display = new Display();
        display.watch.configure(true, REFRESH_NS, true);
        // Steady 60 ms wait (> 2.5 refreshes) produces zero drops when healthy in Smoothest mode.
        display.show(90, 60 * MS);
        assertEquals(0, display.drops);
        assertTrue(display.events.isEmpty());
        // +1 FIFO buffer buildup (+16 ms >= 0.75 * refresh) sheds 1 frame and confirms recovery.
        assertTrue(display.showUntilDrop(12, 76 * MS));
        assertTrue(display.events.toString(), display.said("over its lowest level"));
        display.show(5, 60 * MS);
        assertTrue(display.events.toString(), display.said("down by at least half a refresh"));
        display.show(60, 60 * MS);
        assertEquals(1, display.drops);
    }

    /**
     * nightjar#450: frames planned for their refresh and shown a fixed way later, through the statistics as the
     * decoder's callback brings them. {@code hold} is how long each frame waits in the app before its hand-off.
     */
    private static int dropsWithAHold(boolean relativeOnly, java.util.function.IntToLongFunction hold) {
        FrameLatencyStats stats = new FrameLatencyStats();
        DisplayQueueWatch watch = new DisplayQueueWatch();
        watch.configure(true, REFRESH_NS, relativeOnly);
        stats.setDisplayQueueWatch(watch);
        int drops = 0;
        for (int i = 0; i < 60 * 60; i++) {
            long planNs = 100_000 * MS + i * REFRESH_NS, readyNs = planNs - 40 * MS, shownNs = planNs + 30 * MS;
            stats.onFrameReceived(readyNs - 3 * MS);
            stats.onDecoderInput(i + 1, i + 1, readyNs - 3 * MS, readyNs - 2 * MS, readyNs - MS, (char) 0);
            stats.onDecoderOutput(0, i + 1, readyNs);
            stats.onOutputHandedOff(0, readyNs, readyNs + hold.applyAsLong(i), planNs, true);
            stats.onFrameRendered(i + 1, shownNs, shownNs + MS);
            if (watch.takeDrop(shownNs)) drops++;
        }
        return drops;
    }

    @Test
    public void inSmoothestTheAppsOwnHoldIsNoQueue() {
        // The reserve goes after 20 seconds: from then on frames are handed over a refresh sooner before their turn.
        java.util.function.IntToLongFunction reserveGoes = i -> i < 20 * 60 ? REFRESH_NS + 5 * MS : 5 * MS;
        assertEquals("Smoothest", 0, dropsWithAHold(true, reserveGoes));
        assertTrue("Balanced measures from the hand-off as before", dropsWithAHold(false, reserveGoes) > 0);
    }
}
