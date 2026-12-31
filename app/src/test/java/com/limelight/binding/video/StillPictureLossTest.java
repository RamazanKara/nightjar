package com.limelight.binding.video;

import android.app.Activity;
import android.app.Application;

import com.limelight.PcViewLifecycleTest;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

/**
 * A PC may send a picture that stands still only twice a second. One frame lost there says nothing about
 * the network, so the controllers, Stream Doctor and the overlay's dot must not judge it. Loss that goes on
 * there and a running game's loss they must, by the same shared rule as the desktop.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, instrumentedPackages = "com.limelight.nvstream.jni",
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class)
public class StillPictureLossTest {
    private static final float UNKNOWN = -1;

    private ActivityController<Activity> activity;
    private MediaCodecDecoderRenderer renderer;

    @Before
    public void setUp() {
        ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
        activity = Robolectric.buildActivity(Activity.class).create();
        renderer = new MediaCodecDecoderRenderer(activity.get(), new PreferenceConfiguration(), null, 0,
                false, false, "", null);
    }

    @After
    public void tearDown() {
        activity.close();
    }

    /** Ends a stats window in which so many frames came and so many were lost; returns the loss to judge. */
    private float window(int received, int lost) {
        VideoStats window = renderer.activeWindowVideoStats;
        window.totalFramesReceived = window.totalFrames = received;
        if (lost > 0) MediaCodecDecoderRenderer.recordFrameGap(window, lost, 0);
        renderer.telemetry.flipStatsWindow();
        assertEquals("the measured share stays", 100f * lost / (received + lost),
                renderer.getMeasuredFrameLossPercent(), 0.01f);
        return renderer.getNetworkFrameLossPercent();
    }

    /** As above for PyroWave, whose frames can arrive without some of their records. */
    private float pyroWaveWindow(int received, float recordLossPercent) {
        renderer.telemetry.pyroWaveLossTotal = recordLossPercent * received;
        renderer.telemetry.pyroWaveLossSamples = received;
        assertEquals("no frame is missing", 0, window(received, 0), 0);
        return renderer.getPyroWaveLossPercent();
    }

    private float dot() {
        return renderer.telemetry.overlayFps.judgedLossPercent;
    }

    @Test
    public void aFrameLostFromAStillPictureIsNotJudged() {
        assertEquals("before the first window", 0, renderer.getNetworkFrameLossPercent(), 0);
        for (int[] still : new int[][] {{1, 2}, {2, 1}, {5, 2}, {7, 1}}) {
            assertEquals(0, window(60, 0), 0);
            assertEquals(0, window(2, 0), 0);
            assertEquals(UNKNOWN, window(still[0], still[1]), 0);
            assertEquals(UNKNOWN, renderer.getPyroWaveLossPercent(), 0);
            assertEquals(UNKNOWN, dot(), 0);
            // The text covers two windows. The clean one that follows is all the dot goes by.
            assertEquals(0, window(2, 0), 0);
            assertTrue(renderer.telemetry.overlayFps.lossPercent > 5);
            assertEquals(0, dot(), 0);
        }
    }

    @Test
    public void theFramesOfAStillPictureStillCountAsRecentVideo() {
        assertFalse("no video yet", renderer.hasRecentVideoFrames(10_000));
        renderer.lastVideoFrameTimeMs = 10_000;
        window(1, 2);
        assertTrue(renderer.hasRecentVideoFrames(11_999));
        assertFalse(renderer.hasRecentVideoFrames(12_000));
    }

    @Test
    public void lossThatGoesOnIsJudgedOnAStillPictureToo() {
        // Four of every six frames.
        assertEquals(UNKNOWN, window(1, 1), 0);
        assertEquals(UNKNOWN, window(1, 1), 0);
        assertEquals(UNKNOWN, window(0, 2), 0);
        assertEquals(62.5f, window(1, 1), 0.01f);
        assertEquals(62.5f, dot(), 0.01f);
        // Three seconds without a frame.
        assertEquals(87.5f, window(1, 7), 0.01f);
        // A game at 8 fps that loses every other one.
        window(60, 0);
        assertEquals(UNKNOWN, window(4, 4), 0);
        assertEquals(50, window(4, 4), 0.01f);
    }

    @Test
    public void theLightIsJudgedWithTheOverlayOffToo() {
        renderer.prefs.enablePerfOverlay = false;
        assertEquals("nothing measured yet", PerformanceOverlay.Health.UNKNOWN, renderer.health());
        PerformanceOverlay.Health[] light = {null};
        java.util.function.BiConsumer<Integer, Integer> second = (received, lost) -> {
            window(received, lost);
            renderer.telemetry.updateLatencyCsvAndOverlay();
            light[0] = renderer.health();
        };
        second.accept(60, 0);
        assertEquals(PerformanceOverlay.Health.GOOD, light[0]);
        second.accept(50, 10);
        assertEquals(PerformanceOverlay.Health.POOR, light[0]);
        second.accept(60, 0);
        assertEquals("the loss of both windows counts", PerformanceOverlay.Health.POOR, light[0]);
        second.accept(60, 0);
        assertEquals(PerformanceOverlay.Health.GOOD, light[0]);
    }

    @Test
    public void aRunningGamesLossIsJudgedAsMeasured() {
        for (int[] game : new int[][] {{58, 2}, {118, 2}, {28, 2}, {22, 2}, {10, 50}}) {
            window(60, 0);
            float measured = 100f * game[1] / (game[0] + game[1]);
            assertEquals(measured, window(game[0], game[1]), 0.0001f);
            // The dot goes by the number the text shows, over both windows.
            assertEquals(100f * game[1] / (60 + game[0] + game[1]), dot(), 0.0001f);
            assertEquals(renderer.telemetry.overlayFps.lossPercent, dot(), 0);
        }
    }

    @Test
    public void pyroWaveRecordsLostFromAStillPictureAddUp() {
        assertEquals(3, pyroWaveWindow(60, 3), 0.001f);
        for (int second = 0; second < 4; second++) {
            assertEquals(UNKNOWN, pyroWaveWindow(2, 20), 0);
        }
        assertEquals(20, pyroWaveWindow(2, 20), 0.001f);
        assertEquals(0, pyroWaveWindow(2, 0), 0);
    }
}
