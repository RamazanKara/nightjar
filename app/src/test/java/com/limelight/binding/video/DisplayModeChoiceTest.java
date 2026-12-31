package com.limelight.binding.video;

import org.junit.Test;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

/** The mode a stream switches the screen to, which the Settings screen's fractional V-Sync row names. */
public class DisplayModeChoiceTest {
    private static DisplayModeChoice.Mode mode(int width, int height, float hz) {
        return new DisplayModeChoice.Mode(width, height, hz);
    }

    private static DisplayModeChoice.Mode[] at(int width, int height, float... rates) {
        DisplayModeChoice.Mode[] modes = new DisplayModeChoice.Mode[rates.length];
        for (int i = 0; i < rates.length; i++) modes[i] = mode(width, height, rates[i]);
        return modes;
    }

    /** The refresh of the chosen mode, for a 1080p screen streaming 1080p (not native) at {@code fps}. */
    private static float refresh(float nowHz, DisplayModeChoice.Mode[] modes, int fps, boolean reduce) {
        DisplayModeChoice.Mode now = mode(1920, 1080, nowHz);
        int chosen = DisplayModeChoice.choose(now, modes, 1920, 1080, fps, false, false, reduce);
        return chosen < 0 ? now.refreshHz : modes[chosen].refreshHz;
    }

    @Test
    public void theHighestWholeMultipleWinsEvenBelowTheRefreshNow() {
        assertEquals("144 Hz is no multiple of 60", 120f, refresh(144f, at(1920, 1080, 144f, 120f, 60f), 60, false), 0f);
        assertEquals("60 fps on a 90 Hz screen", 60f, refresh(90f, at(1920, 1080, 90f, 60f), 60, false), 0f);
        assertEquals("raised to the highest multiple", 120f, refresh(60f, at(1920, 1080, 60f, 120f), 60, false), 0f);
        assertEquals("no multiple: the refresh is never lowered", 144f, refresh(144f, at(1920, 1080, 144f, 100f), 60, false), 0f);
        assertEquals("within 3 Hz above a multiple", 119.88f, refresh(144f, at(1920, 1080, 144f, 119.88f), 60, false), 0f);
    }

    @Test
    public void reduceRefreshRateTakesTheLowestMultiple() {
        assertEquals(60f, refresh(120f, at(1920, 1080, 120f, 60f), 60, true), 0f);
        assertEquals("the frame rate's own mode stays once found", 60f, refresh(60f, at(1920, 1080, 60f, 120f), 60, true), 0f);
        assertEquals("60 Hz listed first", 60f, refresh(120f, at(1920, 1080, 60f, 120f), 60, true), 0f);
    }

    /** Lower refresh rate off, whatever the frame pacing (GameVideoOutput.mayReduceRefreshRate). */
    @Test
    public void withoutLowerRefreshRateAWholeMultipleKeepsTheTopRate() {
        assertEquals("60 fps on a 60/120 Hz screen at 120", 120f, refresh(120f, at(1920, 1080, 60f, 120f), 60, false), 0f);
        assertEquals("30 fps on it", 120f, refresh(120f, at(1920, 1080, 60f, 120f), 30, false), 0f);
        assertEquals("the top rate would judder: 60 fps on a 60/90 Hz screen", 60f,
                refresh(90f, at(1920, 1080, 60f, 90f), 60, false), 0f);
    }

    @Test
    public void theBroadcastRatesCountAsTheWholeOnes() {
        float[][] pairs = {{23.976f, 24}, {29.97f, 30}, {47.952f, 48}, {59.94f, 60}, {59.95f, 60}, {71.928f, 72},
                {89.91f, 90}, {119.88f, 120}, {143.856f, 144}, {164.835f, 165}, {239.76f, 240}};
        for (float[] pair : pairs) {
            assertTrue(pair[0] + " Hz", DisplayModeChoice.isRefreshRateEqualMatch(pair[0], (int) pair[1]));
            assertTrue(pair[0] + " Hz", DisplayModeChoice.isRefreshRateGoodMatch(pair[0], (int) pair[1]));
        }
        for (float[] pair : new float[][] {{59f, 60}, {50f, 60}, {90f, 60}, {143.856f, 120}, {59.94f, 90}, {0f, 0}, {23.976f, 25}}) {
            assertFalse(pair[0] + " Hz", DisplayModeChoice.isRefreshRateGoodMatch(pair[0], (int) pair[1]));
        }
    }

    private static final float[] PHONE = {60, 90, 120}, PHONE_BROADCAST = {120, 59.94f}, PHONE_5995 = {59.95f, 119.96f},
            HANDHELD = {90, 59.94f}, GAMING = {144, 119.88f, 59.94f}, MONITOR = {165, 164.835f, 144, 120, 90, 60},
            TV = {60, 59.94f, 50, 30, 29.97f, 25, 24, 23.976f}, FAST_TV = {120, 119.88f, 100, 60, 59.94f, 50, 30, 29.97f, 24, 23.976f},
            BROADCAST_TV = {59.94f, 50, 29.97f, 23.976f}, FAST_BROADCAST_TV = {119.88f, 100, 59.94f, 50},
            FILM = {47.952f, 48, 60, 59.94f, 71.928f, 72};

    /** What each screen chose up to 8.3.0 and what it chooses now: only a rate that is no match may change. */
    @Test
    public void screensThatChoseAWholeMultipleKeepIt() {
        Object[][] rows = {
                // modes, now, fps, Lower refresh rate, up to 8.3.0, now
                {PHONE, 90f, 60, false, 120f, 120f}, {PHONE, 120f, 60, true, 60f, 60f}, {PHONE, 120f, 90, false, 90f, 90f},
                {MONITOR, 165f, 60, false, 120f, 120f}, {MONITOR, 60f, 144, false, 144f, 144f}, {MONITOR, 144f, 165, false, 165f, 165f},
                {MONITOR, 144f, 165, true, 165f, 165f}, {MONITOR, 165f, 90, false, 90f, 90f},
                {TV, 59.94f, 60, false, 60f, 60f}, {TV, 59.94f, 60, true, 60f, 60f}, {TV, 60f, 60, true, 60f, 60f},
                {TV, 60f, 24, true, 24f, 24f}, {TV, 23.976f, 24, true, 24f, 24f}, {TV, 59.94f, 30, true, 30f, 30f}, {TV, 50f, 50, false, 50f, 50f},
                {FAST_TV, 59.94f, 60, false, 120f, 120f}, {FAST_TV, 119.88f, 60, true, 60f, 60f}, {FAST_TV, 119.88f, 120, false, 120f, 120f},
                {FAST_TV, 60f, 120, true, 120f, 120f}, {FAST_TV, 119.88f, 120, true, 120f, 120f},
                {FILM, 47.952f, 48, true, 48f, 48f}, {FILM, 72f, 72, true, 72f, 72f},
                {PHONE_BROADCAST, 59.94f, 60, false, 120f, 120f}, {FAST_BROADCAST_TV, 59.94f, 60, false, 119.88f, 119.88f},
                {BROADCAST_TV, 59.94f, 60, false, 59.94f, 59.94f}, {BROADCAST_TV, 59.94f, 30, false, 59.94f, 59.94f},
                // Three pictures over two refreshes, and six over five, before
                {HANDHELD, 90f, 60, false, 90f, 59.94f}, {HANDHELD, 59.94f, 60, false, 90f, 59.94f},
                {GAMING, 144f, 120, false, 144f, 119.88f}, {GAMING, 119.88f, 120, false, 144f, 119.88f},
                // Lower refresh rate left the lowest one out
                {PHONE_BROADCAST, 120f, 60, true, 120f, 59.94f}, {PHONE_5995, 119.96f, 60, true, 119.96f, 59.95f},
                {FAST_BROADCAST_TV, 119.88f, 60, true, 119.88f, 59.94f}, {BROADCAST_TV, 59.94f, 30, true, 59.94f, 29.97f},
        };
        for (Object[] row : rows) {
            float[] rates = (float[]) row[0];
            float now = (float) row[1], before = (float) row[4], expected = (float) row[5];
            int fps = (int) row[2];
            boolean reduce = (boolean) row[3];
            String what = now + " of " + java.util.Arrays.toString(rates) + " at " + fps + " fps" + (reduce ? ", lower" : "");
            if (!reduce && before >= fps && Math.round(before) % fps <= 3) assertEquals(what, before, expected, 0f);
            float[] backwards = new float[rates.length];
            for (int i = 0; i < rates.length; i++) backwards[i] = rates[rates.length - 1 - i];
            assertEquals(what, expected, refresh(now, at(1920, 1080, rates), fps, reduce), 0f);
            assertEquals("listed backwards: " + what, expected, refresh(now, at(1920, 1080, backwards), fps, reduce), 0f);
        }
    }

    @Test
    public void theResolutionStaysForAStreamUpTo60Fps() {
        DisplayModeChoice.Mode now = mode(2560, 1440, 144f);
        DisplayModeChoice.Mode[] modes = {now, mode(1920, 1080, 120f)};
        assertEquals("1080p's 120 Hz would change the size", 0,
                DisplayModeChoice.choose(now, modes, 1920, 1080, 60, false, false, false));
        assertEquals("above 60 fps the size may drop to one that holds the stream", 1,
                DisplayModeChoice.choose(now, modes, 1920, 1080, 120, false, false, false));
    }

    @Test
    public void vrrTakesTheTopRateThatKeepsTheStream() {
        DisplayModeChoice.Mode now = mode(1920, 1080, 60f);
        DisplayModeChoice.Mode[] modes = at(1920, 1080, 60f, 144f, 120f);
        assertEquals(1, DisplayModeChoice.choose(now, modes, 1920, 1080, 60, true, false, false));
    }

    /** The refresh of the mode for HDR turned on; 0 for none. {@code hdr}: which of the modes show it. */
    private static float hdrRefresh(DisplayModeChoice.Mode expected, int fps, DisplayModeChoice.Mode[] modes, boolean... hdr) {
        int chosen = DisplayModeChoice.chooseHdr(expected, modes, hdr, 3840, 2160, fps, false, false);
        return chosen < 0 ? 0f : modes[chosen].refreshHz;
    }

    @Test
    public void hdrTurnedOnTakesTheBestModeThatShowsIt() {
        DisplayModeChoice.Mode sdr120 = mode(3840, 2160, 120f);
        DisplayModeChoice.Mode[] modes = at(3840, 2160, 120f, 24f, 50f, 60f);
        assertEquals("at 120 fps", 60f, hdrRefresh(sdr120, 120, modes, false, true, true, true), 0f);
        assertEquals("at 60 fps", 60f, hdrRefresh(sdr120, 60, modes, false, true, true, true), 0f);
        assertEquals("only at 24 Hz: no game wants that", 0f, hdrRefresh(sdr120, 60, modes, false, true, false, false), 0f);
        assertEquals("only at another size", 0f, hdrRefresh(sdr120, 60, at(1920, 1080, 120f, 60f), true, true), 0f);
    }
}
