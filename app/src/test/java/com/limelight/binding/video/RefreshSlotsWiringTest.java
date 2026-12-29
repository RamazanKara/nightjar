package com.limelight.binding.video;

import android.app.Activity;
import android.app.Application;
import android.media.MediaCodec;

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
import org.robolectric.shadows.ShadowMediaCodec;
import org.robolectric.util.ReflectionHelpers;

import static com.limelight.preferences.PreferenceConfiguration.FRAME_PACING_BALANCED;
import static org.junit.Assert.*;

/**
 * Which release time Balanced's direct path hands to the display: the next free refresh for a
 * stream at the panel's rate (RefreshSlots), and the release time itself ("now") for a faster
 * stream, for a panel that dropped below it, and with debug.nightjar.refresh_slots=0.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class RefreshSlotsWiringTest {
    private static final long INTERVAL = 8_333_333L;
    private static final long LEAD = 10_330_000L;
    /** The last vsync the display's callback reported. */
    private static final long VSYNC = 1_000_000_000L;
    /** Released 3 ms after that vsync; the first refresh it can make is two on. */
    private static final long RELEASE = VSYNC + 3_000_000L;
    private static final long SLOT = VSYNC + 2 * INTERVAL;

    @Before
    public void setUp() {
        ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
    }

    private MediaCodecDecoderRenderer renderer(int fpsMilliHz, long refreshIntervalNs, boolean slots) {
        ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create();
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
        prefs.framePacing = FRAME_PACING_BALANCED;
        MediaCodecDecoderRenderer renderer =
                new MediaCodecDecoderRenderer(activity.get(), prefs, null, 0, false, false, "", null);
        renderer.setStreamFrameRateMilliHz(fpsMilliHz);
        ReflectionHelpers.setField(renderer, "outputVsyncAvailable", true);
        ReflectionHelpers.setField(renderer, "vsyncTimeNs", VSYNC);
        ReflectionHelpers.setField(renderer, "vsyncIntervalNs", refreshIntervalNs);
        ReflectionHelpers.setField(renderer, "vsyncPresentationDeadlineNs", LEAD);
        ReflectionHelpers.setField(renderer, "refreshSlotsEnabled", slots);
        return renderer;
    }

    private static long plan(MediaCodecDecoderRenderer renderer) {
        return ReflectionHelpers.callInstanceMethod(renderer, "planRefreshSlot",
                ReflectionHelpers.ClassParameter.from(long.class, RELEASE));
    }

    @Test public void aStreamAtThePanelRateIsStampedForItsRefresh() {
        assertEquals(SLOT - INTERVAL / 2, plan(renderer(120_000, INTERVAL, true)));
    }

    @Config(sdk = 29, shadows = QuietCodec.class)
    @Test public void balancedIgnoresAFull45PpmPhaseCycleButRecoversARealRefresh() throws Exception {
        final int cycle = 22_223; // ceil(1,000,000 / 45) frames at 120 Hz
        for (long offset : new long[] {0, INTERVAL}) {
            MediaCodecDecoderRenderer renderer = renderer(120_000, INTERVAL, true);
            renderer.vsyncPresentationDeadlineNs = INTERVAL / 2;
            renderer.session.frameRenderedListenerSet = true;
            renderer.videoDecoder = MediaCodec.createByCodecName("c2.acme.hevc.decoder");
            int drops = 0;
            boolean recovered = false;
            for (int i = 0; i < cycle + 20 * 120; i++) {
                long tick = VSYNC + i * INTERVAL;
                renderer.vsyncTimeNs = tick - 2 * INTERVAL;
                long release = tick + INTERVAL / 2 - 1 - i * INTERVAL * 45 / 1_000_000;
                if (renderer.framePresenter.displayQueueDropDue(release)) {
                    assertTrue("drop at frame " + i, i >= cycle && i < cycle + 8 * 120);
                    renderer.framePresenter.dropForDisplayQueue(0, release);
                    drops++;
                    continue;
                }
                long plan = renderer.vsyncPacer.planRefreshSlot(release);
                long handoff = renderer.vsyncPacer.refreshSlotHandoffNs(release, plan);
                if (i < cycle) assertEquals(2 + i * INTERVAL * 45 / 1_000_000, plan - handoff);
                long extra = i >= cycle && drops == 0 ? INTERVAL : 0;
                DisplayQueueWatch watch = renderer.framePresenter.displayQueue;
                watch.onShown(handoff, plan, plan + offset + extra);
                String event = watch.takeEvent();
                if (event != null && event.contains("down by at least half a refresh")) recovered = true;
            }
            renderer.videoDecoder.release();
            assertEquals(1, drops);
            assertTrue("recovered at reporting offset " + offset, recovered);
        }
    }

    /**
     * 120 fps on 120 Hz with the outputs a millisecond ahead of the latch, and two that miss it (#291). The ones
     * after them wait a refresh. After the second one they need that, and none is thrown away to give it back.
     */
    @Test public void balancedAndSmoothestKeepTheSpareRefreshTheirOutputsNeed() {
        for (int pacing : new int[] {FRAME_PACING_BALANCED, PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS}) {
            MediaCodecDecoderRenderer renderer = renderer(120_000, INTERVAL, true);
            renderer.prefs.framePacing = pacing;
            for (int i = 0; i < 240; i++) {
                long release = release(renderer, i);
                long stamp = pacing == FRAME_PACING_BALANCED ? renderer.vsyncPacer.planRefreshSlot(release) :
                        renderer.vsyncPacer.smoothDisplayNs(release);
                if (i < 10 || i >= 70) {
                    assertEquals("output " + i, VSYNC + (i + (i < 10 ? 2 : 3)) * INTERVAL - INTERVAL / 2, stamp);
                }
            }
            assertEquals("the first one's reserve", 1, renderer.refreshSlots.givenBack());
            assertEquals(1, renderer.refreshSlots.shared());
            assertEquals(2, renderer.refreshSlots.late());
        }
    }

    /**
     * 60 fps on 60 Hz with the outputs 8 ms ahead of the latch, and two that miss it five seconds apart (nightjar#450).
     * Smoothest keeps the spare refresh for ten seconds after the second one, Balanced for 0.3 seconds.
     */
    @Test public void smoothestKeepsTheSpareRefreshAfterItsUsesHoweverFarAheadOutputsCome() {
        long period = 2 * INTERVAL;
        for (int pacing : new int[] {FRAME_PACING_BALANCED, PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS}) {
            boolean smoothest = pacing == PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS;
            MediaCodecDecoderRenderer renderer = renderer(60_000, period, true);
            renderer.prefs.framePacing = pacing;
            int lastHeld = 0;
            for (int i = 0; i < 1200; i++) {
                long tick = VSYNC + i * period;
                ReflectionHelpers.setField(renderer, "vsyncTimeNs", tick);
                long release = tick + 2 * period - LEAD - 8_000_000L + (i == 10 || i == 310 ? 9_000_000L : 0);
                long stamp = smoothest ? renderer.vsyncPacer.smoothDisplayNs(release) :
                        renderer.vsyncPacer.planRefreshSlot(release);
                if (stamp > tick + 2 * period) lastHeld = i;
            }
            assertEquals("pacing " + pacing, smoothest ? 928 : 328, lastHeld, 2);
            assertEquals(2, renderer.refreshSlots.repeated());
        }
    }

    /**
     * Handed over 0.3 ms before the deadline Android names, an output comes a refresh later than planned (#291). Where
     * the PC is steered, Smoothest plans it for that one on every screen and Balanced from 120 Hz on. Everybody else
     * goes by Android's.
     */
    @Test public void anOutputAtTheVeryDeadlineIsPlannedForTheRefreshItReaches() {
        for (int hz : new int[] {120, 60}) {
            long interval = hz == 120 ? INTERVAL : 2 * INTERVAL, slot = VSYNC + 2 * interval;
            for (int pacing : new int[] {FRAME_PACING_BALANCED, PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS,
                    PreferenceConfiguration.FRAME_PACING_MIN_LATENCY}) {
                for (boolean steered : new boolean[] {true, false}) {
                    boolean later = steered && (pacing == PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS ||
                            pacing == FRAME_PACING_BALANCED && hz == 120);
                    for (long before : new long[] {300_000L, 700_000L}) {
                        MediaCodecDecoderRenderer renderer = renderer(hz * 1000, interval, true);
                        renderer.prefs.framePacing = pacing;
                        ReflectionHelpers.setField(renderer, "hostPhaseLock", steered);
                        long stamp = renderer.vsyncPacer.planRefreshSlot(slot - LEAD - before);
                        assertEquals(hz + " Hz, pacing " + pacing + (steered ? ", steered, " : ", not steered, ") + before,
                                slot + (later && before == 300_000L ? interval : 0) - interval / 2, stamp);
                    }
                }
            }
        }
        MediaCodecDecoderRenderer renderer = renderer(120_000, INTERVAL, true);
        ReflectionHelpers.setField(renderer, "hostPhaseLock", true);
        renderer.vsyncPacer.planRefreshSlot(RELEASE);
        assertTrue("an output of a burst is kept for it too",
                renderer.vsyncPacer.keepsBurstForRefreshSlot(SLOT - LEAD - 300_000L));
        RefreshSlots.Slot queue = ReflectionHelpers.getField(renderer.vsyncPacer, "vsyncRefreshSlot");
        long stamp = ReflectionHelpers.callInstanceMethod(renderer.vsyncPacer, "planRefreshSlot",
                ReflectionHelpers.ClassParameter.from(long.class, SLOT + INTERVAL - LEAD - 300_000L),
                ReflectionHelpers.ClassParameter.from(RefreshSlots.Slot.class, queue),
                ReflectionHelpers.ClassParameter.from(boolean.class, false));
        assertEquals("the vsync queue releases on the display's beat", SLOT + INTERVAL - INTERVAL / 2, stamp);
    }

    /** A decoder that gives a picture out 3 ms before it is written: up to Android 12 the refresh needs it written. */
    @Test public void aPictureStillBeingWrittenIsPlannedForTheRefreshItReaches() {
        for (long before : new long[] {2_000_000L, 3_200_000L}) {
            MediaCodecDecoderRenderer renderer = renderer(120_000, INTERVAL, true);
            ReflectionHelpers.setField(renderer, "hostPhaseLock", true);
            renderer.writtenTimes.start(3_000_000L, null, renderer.vsyncPacer);
            assertEquals("handed over " + before + " before the deadline",
                    SLOT + (before < 3_000_000L ? INTERVAL : 0) - INTERVAL / 2,
                    renderer.vsyncPacer.planRefreshSlot(SLOT - LEAD - before));
        }
    }

    /** The vsync queue (other PCs) always releases as far ahead of the latch: slips must not stay for good (nightjar#7). */
    @Test public void theVsyncQueueGivesItBackByTheClock() {
        MediaCodecDecoderRenderer renderer = renderer(120_000, INTERVAL, true);
        RefreshSlots.Slot slot = ReflectionHelpers.getField(renderer.vsyncPacer, "vsyncRefreshSlot");
        for (int i = 0; i < 240; i++) {
            ReflectionHelpers.callInstanceMethod(renderer.vsyncPacer, "planRefreshSlot",
                    ReflectionHelpers.ClassParameter.from(long.class, release(renderer, i)),
                    ReflectionHelpers.ClassParameter.from(RefreshSlots.Slot.class, slot),
                    ReflectionHelpers.ClassParameter.from(boolean.class, false));
        }
        assertEquals(2, renderer.refreshSlots.givenBack());
        assertEquals("back at the first refresh it can make", 0, slot.holdNs);
    }

    /** One output a refresh, a millisecond ahead of its latch; two of them half a second apart miss it by one. */
    private static long release(MediaCodecDecoderRenderer renderer, int i) {
        long tick = VSYNC + i * INTERVAL;
        ReflectionHelpers.setField(renderer, "vsyncTimeNs", tick);
        return tick + 2 * INTERVAL - LEAD - 1_000_000L + (i == 10 || i == 70 ? 2_000_000L : 0);
    }

    @Test public void aFasterStreamKeepsTheReleaseTime() {
        // 144 fps on 120 Hz has surplus frames at every refresh: a claimed refresh would only hold
        // them a refresh or more behind.
        assertEquals(RELEASE, plan(renderer(144_000, INTERVAL, true)));
        assertEquals(RELEASE, plan(renderer(240_000, INTERVAL, true)));
    }

    @Test public void aPanelBelowTheStreamRateKeepsTheReleaseTime() {
        // 120 fps after the panel dropped to 90 or 60 Hz.
        assertEquals(RELEASE, plan(renderer(120_000, 1_000_000_000L / 90, true)));
        assertEquals(RELEASE, plan(renderer(120_000, 16_666_667L, true)));
    }

    @Test public void theDebugSwitchKeepsTheReleaseTime() {
        // debug.nightjar.refresh_slots=0: the A/B arm without the slot stamp.
        assertEquals(RELEASE, plan(renderer(120_000, INTERVAL, false)));
    }

    @Test public void withoutAVsyncSampleTheReleaseTimeIsUsed() {
        MediaCodecDecoderRenderer renderer = renderer(120_000, INTERVAL, true);
        ReflectionHelpers.setField(renderer, "vsyncTimeNs", 0L);
        assertEquals(RELEASE, plan(renderer));
    }

    @Test public void arrScreenWithVrrOffStillPlansPanelRateSlotsWhileVrrOnDoesNot() {
        MediaCodecDecoderRenderer renderer = renderer(120_000, INTERVAL, true);
        ReflectionHelpers.setField(renderer, "outputHasArrSupport", true);
        // VRR off on an Android 16 ARR panel (default arrFixedTiming=false): Nightjar voted
        // fixed-source 120 Hz, so Balanced still assigns one refresh per output.
        assertEquals(SLOT - INTERVAL / 2, plan(renderer));

        PreferenceConfiguration prefs = ReflectionHelpers.getField(renderer, "prefs");
        prefs.vrr = true;
        assertEquals(RELEASE, plan(renderer));
    }

    /**
     * nightjar#450: a screen that keeps an output too many gets one less, every 17 seconds if it must. Smoothest had
     * planned that one, and the outputs after it keep the reserve they need. Balanced starts over, as before.
     */
    @Config(sdk = 29, shadows = QuietCodec.class)
    @Test public void anOutputLeftOutForTheScreenLeavesSmoothestItsReserve() throws Exception {
        for (int pacing : new int[] {PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS, FRAME_PACING_BALANCED}) {
            boolean smoothest = pacing == PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS;
            MediaCodecDecoderRenderer renderer = renderer(120_000, INTERVAL, true);
            renderer.prefs.framePacing = pacing;
            renderer.videoDecoder = MediaCodec.createByCodecName("c2.acme.hevc.decoder");
            long next = 0;
            for (int i = 0; i <= 101; i++) {
                long release = release(renderer, i);
                next = smoothest ? renderer.vsyncPacer.smoothDisplayNs(release) :
                        renderer.vsyncPacer.planRefreshSlot(release);
                if (i == 100) renderer.framePresenter.dropForDisplayQueue(0, release);
            }
            assertEquals("pacing " + pacing, VSYNC + (101 + (smoothest ? 3 : 2)) * INTERVAL - INTERVAL / 2, next);
            renderer.videoDecoder.release();
        }
    }

    @Implements(MediaCodec.class)
    public static class QuietCodec extends ShadowMediaCodec {
        @Implementation public void releaseOutputBuffer(int index, boolean render) {}
    }
}
