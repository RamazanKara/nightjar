package com.limelight.binding.video;

import android.app.Application;
import android.content.Context;

import com.limelight.R;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

/** What a stream says of its frame generation: the notice, once for each reason, and the overlays' line. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class)
public class DeviceFrameGenerationTest {
    private final Context context = RuntimeEnvironment.getApplication();
    private final DeviceFrameGeneration generation = new DeviceFrameGeneration();

    private static long[] numbers(int state, int why, int predicted, int fits) {
        return new long[] {state, why, 1, 1_250_000, predicted, fits, 1280, 720, 0};
    }

    @Test
    public void countsPredictedFramesBesideTheStreams() {
        generation.update(1000, numbers(DeviceFrameGeneration.TESTING, 0, 0, -1));
        assertNull("nothing to say before it runs", generation.overlayLine(context, 60f));
        generation.update(2000, numbers(DeviceFrameGeneration.ON, 0, 0, 1));
        generation.update(4000, numbers(DeviceFrameGeneration.ON, 0, 118, 1));
        assertEquals("Frame generation: 119 fps shown, 60 fps from the PC", generation.overlayLine(context, 60f));
        assertEquals(" (Qualcomm at 1280 × 720, 1.3 ms GPU)", generation.debugDetail());
        assertEquals(0, generation.takeNotice());
    }

    @Test
    public void everyReasonOfTheRendererHasItsWords() {
        int[][] reasons = {{DeviceFrameGeneration.OFF_TOO_SLOW, R.string.frame_generation_reason_slow},
                {DeviceFrameGeneration.OFF_NO_SEARCH, R.string.frame_generation_reason_search},
                {DeviceFrameGeneration.OFF_UNSUPPORTED, R.string.frame_warp_reason_renderer}};
        for (int[] reason : reasons) {
            DeviceFrameGeneration off = new DeviceFrameGeneration();
            off.update(1000, numbers(DeviceFrameGeneration.OFF, reason[0], 0, 1));
            assertEquals(reason[1], off.takeNotice());
            off.update(2000, numbers(DeviceFrameGeneration.OFF, reason[0], 0, 1));
            assertEquals("once", 0, off.takeNotice());
            assertEquals(context.getString(R.string.frame_generation_overlay_off), off.overlayLine(context, 60f));
            assertEquals("", off.debugDetail());
        }
    }

    @Test
    public void aSearchThatStandsInIsSaidOnceAndNamed() {
        long[] chip = numbers(DeviceFrameGeneration.ON, 0, 60, 1);
        chip[8] = 1;
        generation.update(1000, chip);
        assertEquals(R.string.frame_generation_instead_chip, generation.takeNotice());
        generation.update(2000, chip);
        assertEquals("once", 0, generation.takeNotice());
        DeviceFrameGeneration second = new DeviceFrameGeneration();
        long[] own = chip.clone();
        own[2] = 0;
        second.update(1000, own);
        assertEquals(R.string.frame_generation_instead_own, second.takeNotice());
    }

    @Test
    public void aScreenWithoutSpareRefreshesIsNamedOnceItHasSettled() {
        generation.update(1000, numbers(DeviceFrameGeneration.TESTING, 0, 0, 0));
        generation.update(1000 + DeviceFrameGeneration.NO_REFRESHES_MS - 1, numbers(DeviceFrameGeneration.TESTING, 0, 0, 0));
        assertEquals(0, generation.takeNotice());
        generation.update(6500, numbers(DeviceFrameGeneration.TESTING, 0, 0, 1));
        generation.update(7000, numbers(DeviceFrameGeneration.TESTING, 0, 0, 0));
        generation.update(11000, numbers(DeviceFrameGeneration.TESTING, 0, 0, 0));
        assertEquals("the time starts over", 0, generation.takeNotice());
        generation.update(12000, numbers(DeviceFrameGeneration.TESTING, 0, 0, 0));
        assertEquals(R.string.frame_generation_reason_refreshes, generation.takeNotice());
        assertEquals(context.getString(R.string.frame_generation_overlay_idle), generation.overlayLine(context, 120f));
        generation.update(20000, numbers(DeviceFrameGeneration.TESTING, 0, 0, 0));
        assertEquals(0, generation.takeNotice());
    }

    /** Two reasons that both hold: neither makes the other one new. */
    @Test
    public void aStandInOnAScreenWithoutSpareRefreshesIsSaidOnceToo() {
        long[] standsIn = numbers(DeviceFrameGeneration.ON, 0, 0, 0);
        standsIn[8] = 1;
        int[] told = new int[2];
        int count = 0;
        for (int second = 1; second <= 60; second++) {
            generation.update(second * 1000L, standsIn);
            int notice = generation.takeNotice();
            if (notice == 0) continue;
            assertTrue("said again after " + second + " s", count < told.length);
            told[count++] = notice;
        }
        assertArrayEquals(new int[] {R.string.frame_generation_instead_chip, R.string.frame_generation_reason_refreshes}, told);
        DeviceFrameGeneration next = new DeviceFrameGeneration(generation);
        next.update(1000, standsIn);
        assertEquals("nor by the next renderer", 0, next.takeNotice());
    }

    @Test
    public void reasonsThatComeTogetherAreToldOneAfterTheOther() {
        long[] standsIn = numbers(DeviceFrameGeneration.ON, 0, 60, 1);
        standsIn[8] = 1;
        generation.update(1000, standsIn);
        generation.heat(ThermalMonitor.HOT);
        assertEquals(R.string.frame_generation_instead_chip, generation.takeNotice());
        assertEquals(R.string.frame_generation_reason_heat, generation.takeNotice());
        assertEquals(0, generation.takeNotice());
    }

    @Test
    public void aHotDeviceRestsUntilItCooledDown() {
        assertFalse(generation.heat(ThermalMonitor.WARM));
        assertTrue(generation.heat(ThermalMonitor.HOT));
        assertTrue(generation.rests());
        assertEquals(R.string.frame_generation_reason_heat, generation.takeNotice());
        assertTrue(generation.overlayLine(context, 60f).contains(context.getString(R.string.frame_generation_reason_heat)));
        assertFalse("still warm", generation.heat(ThermalMonitor.WARM));
        assertTrue(generation.rests());
        assertTrue(generation.heat(ThermalMonitor.NORMAL));
        assertFalse(generation.rests());
        assertTrue(generation.heat(ThermalMonitor.HOT));
        assertEquals("said once a stream", 0, generation.takeNotice());
    }

    @Test
    public void aRendererThatCannotDrawItStaysTheReason() {
        generation.decline(R.string.frame_warp_reason_full_chroma);
        generation.update(1000, numbers(DeviceFrameGeneration.ON, 0, 0, 1));
        assertEquals(R.string.frame_warp_reason_full_chroma, generation.takeNotice());
        assertEquals(context.getString(R.string.frame_generation_overlay_off), generation.overlayLine(context, 60f));
    }

    @Test
    public void aRendererMadeAgainSaysTheSameReasonOnce() {
        generation.decline(R.string.frame_generation_needs_pacing);
        assertEquals(R.string.frame_generation_needs_pacing, generation.takeNotice());
        DeviceFrameGeneration next = new DeviceFrameGeneration(generation);
        next.decline(R.string.frame_generation_needs_pacing);
        assertEquals(0, next.takeNotice());
        assertEquals(context.getString(R.string.frame_generation_overlay_off), next.overlayLine(context, 60f));
    }

    @Test
    public void switchedOffDuringTheStreamItRestsAndSaysNothing() {
        generation.update(1000, numbers(DeviceFrameGeneration.ON, 0, 60, 1));
        generation.choose(false);
        assertTrue(generation.rests());
        assertNull("the user knows", generation.overlayLine(context, 60f));
        generation.update(2000, numbers(DeviceFrameGeneration.OFF, DeviceFrameGeneration.OFF_TOO_SLOW, 0, 1));
        assertTrue(generation.heat(ThermalMonitor.HOT));
        assertEquals(0, generation.takeNotice());
        assertTrue(generation.heat(ThermalMonitor.NORMAL));
        assertTrue("cooled down, still off", generation.rests());
        generation.choose(true);
        assertFalse(generation.rests());
    }

    @Test
    public void anotherChoiceGetsAnAnswerOfItsOwn() {
        long[] slow = numbers(DeviceFrameGeneration.OFF, DeviceFrameGeneration.OFF_TOO_SLOW, 0, 1);
        generation.update(1000, slow);
        assertEquals(R.string.frame_generation_reason_slow, generation.takeNotice());
        generation.choose(true);
        generation.update(2000, numbers(DeviceFrameGeneration.ON, 0, 60, 1));
        assertEquals(0, generation.takeNotice());
        assertTrue("runs again", generation.overlayLine(context, 60f).contains("60"));
        generation.update(3000, slow);
        assertEquals(R.string.frame_generation_reason_slow, generation.takeNotice());
        generation.heat(ThermalMonitor.HOT);
        generation.takeNotice();
        generation.choose(true);
        assertTrue("a new choice does not cool it", generation.rests());
        assertEquals(R.string.frame_generation_reason_heat, generation.takeNotice());
    }

    @Test
    public void aRendererThatCannotDrawItSaysSoForEveryChoice() {
        generation.decline(R.string.frame_warp_reason_full_chroma);
        generation.takeNotice();
        generation.choose(false);
        assertEquals(0, generation.takeNotice());
        generation.choose(true);
        assertEquals(R.string.frame_warp_reason_full_chroma, generation.takeNotice());
    }
}
