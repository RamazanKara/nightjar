package com.limelight.binding.video;

import android.app.Activity;
import android.app.Application;

import com.limelight.PcViewLifecycleTest;
import com.limelight.nvstream.jni.MoonBridge;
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

import static com.limelight.binding.video.FrameLatencyStats.PYROWAVE_EVENT_DECODED;
import static com.limelight.binding.video.FrameLatencyStats.PYROWAVE_EVENT_QUEUED;
import static com.limelight.binding.video.FrameLatencyStats.PYROWAVE_EVENT_RENDERED;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

/**
 * {@link MediaCodecDecoderRenderer#hasShownVideo} on each way a picture takes to the screen: the last picture of a
 * dropped stream stays over the new one until it says yes.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, instrumentedPackages = "com.limelight.nvstream.jni",
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class)
public class FirstPictureShownTest {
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

    /** Presents what the test puts into {@code presented}, and counts from there as the native renderer does. */
    private static final class Presents extends VulkanRendererBridge {
        int presented;

        Presents() { super(0); }

        @Override public int takePresentedFrames() {
            int taken = presented;
            presented = 0;
            return taken;
        }
    }

    @Test
    public void theDecodersFirstPictureCountsOnceItIsReleasedToTheScreen() {
        assertFalse(renderer.hasShownVideo());
        renderer.lastVideoFrameTimeMs = 1;
        assertTrue(renderer.hasReceivedVideo());
        assertFalse("received, not shown", renderer.hasShownVideo());
        renderer.noteFrameRendered();
        assertTrue(renderer.hasShownVideo());
    }

    @Test
    public void vulkansFirstPictureCountsAtOnceAndStaysInTheStatistics() {
        Presents vulkan = new Presents();
        renderer.vulkanRenderer = vulkan;
        renderer.lastVideoFrameTimeMs = 1;
        assertFalse(renderer.hasShownVideo());
        vulkan.presented = 2;
        assertTrue(renderer.hasShownVideo());
        vulkan.presented = 3;
        assertTrue(renderer.hasShownVideo());
        renderer.telemetry.flipStatsWindow();
        assertEquals(5, renderer.globalVideoStats.totalFramesRendered);
    }

    /** The statistics take Vulkan's count once a second, and may do so just before the look. */
    @Test
    public void aPictureTheStatisticsTookFirstCountsToo() {
        Presents vulkan = new Presents();
        renderer.vulkanRenderer = vulkan;
        renderer.lastVideoFrameTimeMs = 1;
        vulkan.presented = 1;
        renderer.vulkanHelper.onFlipStatsWindow();
        assertTrue(renderer.hasShownVideo());
    }

    @Test
    public void calibrationRedrawsAStillGlPictureOnlyWhenTheToggleChanges() throws Exception {
        GlesUpscaler gl = MediaCodecPhaseReportTest.unconstructed(GlesUpscaler.class);
        android.os.Looper main = android.os.Looper.getMainLooper();
        ReflectionHelpers.setField(gl, "handler", new android.os.Handler(main));
        ReflectionHelpers.setField(gl, "policy", new UpscalingPolicy(60));
        ReflectionHelpers.setField(gl, "lutUploaded", true);
        ReflectionHelpers.setField(gl, "lutTexture", 1);
        ReflectionHelpers.setField(gl, "lutFinalProgram", 1);
        ReflectionHelpers.setField(gl, "lutEnabledUniform", -1);
        int[] draws = {0};
        ReflectionHelpers.setField(gl, "lensRedraw", (Runnable) () -> draws[0]++);
        gl.setColorLutEnabled(true);
        org.robolectric.Shadows.shadowOf(main).idle();
        assertEquals(1, draws[0]);
        gl.setColorLutEnabled(true);
        org.robolectric.Shadows.shadowOf(main).idle();
        assertEquals(1, draws[0]);
        gl.setColorLutEnabled(false);
        org.robolectric.Shadows.shadowOf(main).idle();
        assertEquals(2, draws[0]);
    }

    @Test
    public void reconnectDoesNotWaitForSubmission() throws Exception {
        renderer.videoFormat = MoonBridge.VIDEO_FORMAT_PYROWAVE;
        renderer.lastVideoFrameTimeMs = 1;
        java.util.concurrent.FutureTask<Boolean> poll = new java.util.concurrent.FutureTask<>(renderer::hasShownVideo);
        synchronized (ReflectionHelpers.getField(renderer.pyroWaveRenderer, "nativeLock")) {
            new Thread(poll).start();
            assertFalse(poll.get(2, java.util.concurrent.TimeUnit.SECONDS));
        }
    }

    @Test
    public void pyroWavesFirstPictureCountsOnceItIsGivenToTheScreen() {
        long[] events = {
                PYROWAVE_EVENT_DECODED, 1, 10, 1,
                PYROWAVE_EVENT_QUEUED, 1, 20, 2, // a newer one replaced it
                PYROWAVE_EVENT_RENDERED, 1, 30, 1,
                PYROWAVE_EVENT_QUEUED, 2, 40, 1,
        };
        assertFalse("decoded, replaced", PyroWaveDecoderRenderer.showsPicture(events, 3));
        assertTrue(PyroWaveDecoderRenderer.showsPicture(events, 4));

        renderer.videoFormat = MoonBridge.VIDEO_FORMAT_PYROWAVE;
        renderer.lastVideoFrameTimeMs = 1;
        assertFalse(renderer.hasShownVideo());
        ReflectionHelpers.setField(renderer.pyroWaveRenderer, "pictureShown", true);
        assertTrue(renderer.hasShownVideo());
    }
}
