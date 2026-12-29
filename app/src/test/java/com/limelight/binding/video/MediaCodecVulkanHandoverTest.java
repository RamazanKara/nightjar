package com.limelight.binding.video;

import android.app.Activity;
import android.app.Application;
import android.graphics.SurfaceTexture;
import android.media.MediaCodec;
import android.media.MediaCrypto;
import android.media.MediaFormat;
import android.view.Surface;

import com.limelight.R;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.DirectToScreen;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.StreamMessages;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadows.ShadowBuild;
import org.robolectric.shadows.ShadowMediaCodec;
import org.robolectric.shadows.ShadowToast;
import org.robolectric.util.ReflectionHelpers;
import org.robolectric.util.ReflectionHelpers.ClassParameter;

import java.util.concurrent.atomic.AtomicInteger;

import static org.junit.Assert.*;

/**
 * Regression tests for {@link MediaCodecVulkanHelper#handOverFromVulkan()} (T8-2): when Vulkan
 * fails to stop within the handover timeout, {@link MediaCodecSession#configureAndStartDecoder}
 * must abort cleanly without configuring or starting MediaCodec on the contended surface, and
 * {@link MediaCodecRecovery} must preserve {@code vulkanFailure}.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = {MediaCodecVulkanHandoverTest.TrackingCodec.class,
                MediaCodecVulkanHandoverTest.StuckVulkanBridge.class,
                com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class},
        instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.binding.video"})
public class MediaCodecVulkanHandoverTest {
    @Implements(MediaCodec.class)
    public static class TrackingCodec extends ShadowMediaCodec {
        static final AtomicInteger configureCalls = new AtomicInteger();
        static final AtomicInteger startCalls = new AtomicInteger();

        @Implementation public void configure(MediaFormat format, Surface surface, MediaCrypto crypto, int flags) {
            configureCalls.incrementAndGet();
        }
        @Implementation public void start() {
            startCalls.incrementAndGet();
        }
        @Implementation public void stop() {}
        @Implementation public void reset() {}
        @Implementation public void release() {}
    }

    @Implements(value = VulkanRendererBridge.class, isInAndroidSdk = false)
    public static class StuckVulkanBridge {
        static boolean stopResult = false;
        static VulkanRendererBridge createResult = null;
        static String fatalReason = null;
        static boolean frontBufferUnavailable = false;
        static boolean frontBufferCompressionUnconfirmed = false;
        static boolean hdrMismatch;
        static final AtomicInteger stopCalls = new AtomicInteger();
        static int createdPacing = -1, createdJitter = -1;
        static boolean countsAfterStop;

        @Implementation public boolean stop() {
            stopCalls.incrementAndGet();
            return stopResult;
        }

        @Implementation public static VulkanRendererBridge create(
                Surface output, int streamWidth, int streamHeight, int streamFps,
                int framePacing, int jitterBuffer, int ditherMode, int colorspace,
                boolean fullRange, boolean tenBit, boolean hlg, float displayRefreshHz,
                String codec, String decoderName, String traceDirectory,
                boolean frontBuffer, long frameWarpApi, long frameGenApi) {
            createdPacing = framePacing;
            createdJitter = jitterBuffer;
            return createResult;
        }

        /** One of each, counted while the renderer stopped. */
        @Implementation protected boolean takeDrawCounts(long[] out) {
            if (!countsAfterStop || stopCalls.get() == 0) return false;
            java.util.Arrays.fill(out, 1);
            return true;
        }
        @Implementation protected int takePresentedFrames() {
            return countsAfterStop && stopCalls.get() > 0 ? 1 : 0;
        }

        @Implementation public boolean drawsFrameWarp() { return true; }
        @Implementation public boolean reportsPresentTimes() { return true; }
        @Implementation public void setVsyncOffset(long offsetNs) {}
        @Implementation public void setAdaptiveRefresh(boolean adaptive) {}
        @Implementation public void setHdrMode(boolean enabled, byte[] metadata) {}
        @Implementation public Surface getDecoderSurface() { return null; }
        @Implementation public String getFatalReason() { return fatalReason; }
        @Implementation public boolean isFrontBufferUnavailable() { return frontBufferUnavailable; }
        @Implementation public boolean isFrontBufferCompressionUnconfirmed() { return frontBufferCompressionUnconfirmed; }
        @Implementation public String getDiagnosticsText() {
            return hdrMismatch ? "Vulkan dataspace: window BT.709 sRGB full mismatch, confirmed" : null;
        }
        @Implementation protected boolean hasHdrDataspaceMismatch() { return hdrMismatch; }
        @Implementation public long getOutputDomainEpoch() { return 0; }
        @Implementation public long getColorLutStatusPacked() { return 0; }
        @Implementation public boolean isHdrToneMapped() { return false; }
    }

    private ActivityController<Activity> activity;
    private SurfaceTexture texture;
    private Surface surface;
    private MediaCodecDecoderRenderer renderer;

    @Before
    public void setUp() throws Exception {
        ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
        TrackingCodec.configureCalls.set(0);
        TrackingCodec.startCalls.set(0);
        StuckVulkanBridge.stopCalls.set(0);
        StuckVulkanBridge.stopResult = false;
        StuckVulkanBridge.countsAfterStop = false;
        StuckVulkanBridge.createResult = null;
        StuckVulkanBridge.fatalReason = null;
        StuckVulkanBridge.hdrMismatch = false;
        StuckVulkanBridge.frontBufferUnavailable = false;
        StuckVulkanBridge.frontBufferCompressionUnconfirmed = false;
        ShadowToast.reset();
        activity = Robolectric.buildActivity(Activity.class).create();
        texture = new SurfaceTexture(0);
        surface = new Surface(texture);
        ShadowBuild.setModel("Pixel 8");
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.videoFormat = PreferenceConfiguration.FormatOption.FORCE_HEVC;
        prefs.bitrate = 20_000;
        renderer = new MediaCodecDecoderRenderer(activity.get(), prefs, null, 0, false, false, "", null);
        renderer.renderTarget = surface;
        renderer.videoFormat = MoonBridge.VIDEO_FORMAT_H265;
        renderer.configuredFormat = MediaFormat.createVideoFormat("video/hevc", 1920, 1080);
        renderer.videoDecoder = MediaCodec.createByCodecName("c2.android.hevc.decoder");
        renderer.vulkanRenderer = ReflectionHelpers.callConstructor(
                VulkanRendererBridge.class, ClassParameter.from(long.class, 1L));
        ReflectionHelpers.setField(renderer.vulkanHelper, "vulkanHandoverPending", true);
    }

    @After
    public void tearDown() {
        surface.release();
        texture.release();
        activity.close();
    }

    /**
     * nightjar#231: the TV reports 60 Hz and shows 120. The renderer picks a picture on each reported refresh, so
     * Balanced and Smoothest showed 60 of the 120.
     */
    @Test
    public void aRateUnlockedAboveTheReportedRefreshIsShownAsItArrives() {
        renderer.initialWidth = 1920;
        renderer.initialHeight = 1080;
        float reportedHz = renderer.outputDisplay.getRefreshRate();
        for (int mode : new int[] {PreferenceConfiguration.FRAME_PACING_BALANCED,
                PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS}) {
            renderer.prefs.framePacing = mode;
            for (boolean unlocked : new boolean[] {true, false}) {
                for (int times : new int[] {1, 2}) {
                    renderer.prefs.unlockFps = unlocked;
                    renderer.streamFrameRateMilliHz = Math.round(reportedHz * 1000) * times;
                    renderer.vulkanHelper.createVulkanRenderer();
                    int expected = unlocked && times == 2 ? PreferenceConfiguration.FRAME_PACING_MIN_LATENCY : mode;
                    assertEquals("unlocked " + unlocked + ", " + times + " times", expected, StuckVulkanBridge.createdPacing);
                    assertEquals(MediaCodecVulkanHelper.jitterBufferForFramePacing(expected), StuckVulkanBridge.createdJitter);
                }
            }
            assertEquals("the setting itself stays", mode, renderer.prefs.framePacing);
        }
    }

    @Test public void aConfirmedDataspaceMismatchHandsBackOnlyAnActiveHdrStream() {
        renderer.vulkanHelper.vulkanHandoverPending = false;
        renderer.prefs.motionCover = true;
        renderer.currentHdrMode = true;
        renderer.vulkanHelper.pollVulkan();
        assertFalse(renderer.vulkanHandedBack);
        StuckVulkanBridge.hdrMismatch = true;
        renderer.currentHdrMode = false;
        renderer.vulkanHelper.pollVulkan();
        assertFalse(renderer.vulkanHandedBack);
        renderer.currentHdrMode = true;
        renderer.vulkanHelper.pollVulkan();
        assertTrue(renderer.vulkanHandedBack);
        assertTrue(renderer.vulkanHelper.vulkanHandoverPending);
        assertTrue(renderer.vulkanHelper.vulkanDiagnostics.contains("mismatch"));
        assertEquals(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESTART, renderer.codecRecoveryType.get());
        assertTrue(renderer.prefs.motionCover);
    }

    @Test public void toneMappedHdrCanRetryOnceTheCodecIsIdle() {
        ReflectionHelpers.setField(renderer.vulkanHelper, "vulkanHandoverPending", false);
        renderer.currentHdrMode = true;
        renderer.codecRecoveryType.set(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESET);
        assertFalse(renderer.recovery.requestHdrHandback(renderer.vulkanRenderer));
        assertFalse(renderer.vulkanHandedBack);
        renderer.codecRecoveryType.set(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE);
        assertTrue(renderer.recovery.requestHdrHandback(renderer.vulkanRenderer));
        assertTrue(renderer.vulkanHandedBack);
        assertTrue(renderer.vulkanHelper.vulkanHandoverPending);
        assertEquals(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESTART, renderer.codecRecoveryType.get());
        assertFalse(renderer.recovery.requestHdrHandback(renderer.vulkanRenderer));
    }

    @Test
    public void theHandoverKeepsWhatTheRendererCountedWhileItStopped() {
        StuckVulkanBridge.stopResult = true;
        StuckVulkanBridge.countsAfterStop = true;
        assertTrue(renderer.vulkanHelper.handOverFromVulkan());
        assertEquals("failed_draw 1, pacer_skip 1, queue_overflow 1", renderer.frameLatencyStats.describeDrops(0));
        assertEquals(1, renderer.pendingRenderedFrames.get());
    }

    @Test
    public void timedOutVulkanStopAbortsConfigureAndStartAndSetsStopping() {
        assertFalse(renderer.session.configureAndStartDecoder(renderer.configuredFormat));
        assertEquals(1, StuckVulkanBridge.stopCalls.get());
        assertEquals("MediaCodec.configure must not be called when Vulkan stop timed out",
                0, TrackingCodec.configureCalls.get());
        assertEquals("MediaCodec.start must not be called when Vulkan stop timed out",
                0, TrackingCodec.startCalls.get());
        assertTrue("renderer must enter stopping state", renderer.stopping);
        assertFalse("handover flag must be cleared",
                ReflectionHelpers.<Boolean>getField(renderer.vulkanHelper, "vulkanHandoverPending"));
        assertNotNull("vulkanFailure must be recorded", renderer.vulkanHelper.getVulkanFailure());
    }

    @Test
    public void recoveryAbortsCleanlyAndPreservesVulkanFailureOnHandoverTimeout() {
        renderer.codecRecoveryType.set(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESTART);
        renderer.restartReason = "HDR shown as SDR";
        renderer.codecRecoveryThreadQuiescedFlags =
                MediaCodecDecoderRenderer.CR_FLAG_ALL & ~MediaCodecDecoderRenderer.CR_FLAG_INPUT_THREAD;

        assertTrue(renderer.recovery.doCodecRecoveryIfRequired(MediaCodecDecoderRenderer.CR_FLAG_INPUT_THREAD));
        assertEquals(0, TrackingCodec.configureCalls.get());
        assertEquals(0, TrackingCodec.startCalls.get());
        assertTrue(renderer.stopping);
        assertNotNull("vulkanFailure preserved", renderer.vulkanHelper.getVulkanFailure());
        assertNull("decoderFailure must not overwrite vulkanFailure", renderer.getDecoderFailure());
    }

    @Test
    public void alreadyStoppingRendererAbortsHandoverWithoutSpuriousVulkanFailure() {
        renderer.stopping = true;
        assertFalse(renderer.vulkanHelper.handOverFromVulkan());
        assertEquals(0, StuckVulkanBridge.stopCalls.get());
        assertFalse(ReflectionHelpers.<Boolean>getField(renderer.vulkanHelper, "vulkanHandoverPending"));
        assertNull(renderer.vulkanHelper.getVulkanFailure());
    }

    @Test
    public void midStreamSwitchToVulkanQuitsChoreographerThreadAndGuardsOnVsync() throws Exception {
        ReflectionHelpers.setField(renderer.vulkanHelper, "vulkanHandoverPending", false);
        renderer.vulkanRenderer = null;
        renderer.wantVulkan = true;
        ReflectionHelpers.setField(renderer, "outputVsyncAvailable", true);
        renderer.vsyncPacer.startChoreographerThread();
        android.os.HandlerThread choreoThread = renderer.vsyncPacer.choreographerHandlerThread;
        assertNotNull(choreoThread);
        assertTrue(choreoThread.isAlive());

        VulkanRendererBridge nextVulkan = ReflectionHelpers.callConstructor(
                VulkanRendererBridge.class, ClassParameter.from(long.class, 2L));
        StuckVulkanBridge.createResult = nextVulkan;

        assertTrue(renderer.session.configureAndStartDecoder(renderer.configuredFormat));
        assertSame(nextVulkan, renderer.vulkanRenderer);
        assertNull("choreographerHandlerThread must be cleared on Vulkan switch",
                renderer.vsyncPacer.choreographerHandlerThread);
        renderer.vsyncPacer.joinChoreographerThread();
        assertFalse("choreographer thread must exit after Vulkan switch", choreoThread.isAlive());

        // A stray vsync callback arriving while vulkanRenderer != null must be ignored cleanly.
        renderer.vsyncTimeNs = 0;
        renderer.vsyncPacer.doFrame(123_456_789L);
        assertEquals("onVsync must return early when vulkanRenderer is active", 0L, renderer.vsyncTimeNs);
    }

    @Test
    public void closeUpscalerForVulkanHandoverPreservesFrameWarp() {
        renderer.upscalingPolicy = new UpscalingPolicy(60);
        renderer.vulkanHelper.frameWarp = true;
        GlesUpscaler upscaler = org.robolectric.shadow.api.Shadow.newInstanceOf(GlesUpscaler.class);
        android.os.HandlerThread fakeThread = new android.os.HandlerThread("StubUpscalerHandover");
        fakeThread.start();
        ReflectionHelpers.setField(upscaler, "frameWarp", true);
        ReflectionHelpers.setField(upscaler, "thread", fakeThread);
        ReflectionHelpers.setField(upscaler, "handler", new android.os.Handler(fakeThread.getLooper()));
        ReflectionHelpers.setField(upscaler, "display", android.opengl.EGL14.EGL_NO_DISPLAY);
        renderer.upscaler = upscaler;

        renderer.vulkanHelper.closeUpscaler(true);

        assertNull(renderer.upscaler);
        assertTrue("frameWarp must stay enabled for Vulkan handover", renderer.vulkanHelper.frameWarp);
        assertFalse("frameWarp notice must not fire on Vulkan handover",
                ReflectionHelpers.<Boolean>getField(renderer.vulkanHelper, "frameWarpNoticeShown"));
    }

    @Test
    public void pollVulkanNotifiesOnceWhenFrontBufferCompressionIsUnconfirmedEvenWithQuietWarnings() {
        renderer.prefs.vulkanRender = true;
        renderer.prefs.directToScreen = DirectToScreen.FASTEST;
        renderer.prefs.vrr = false;
        renderer.prefs.framePacing = PreferenceConfiguration.FRAME_PACING_MIN_LATENCY;
        renderer.prefs.disableWarnings = true;
        StuckVulkanBridge.frontBufferCompressionUnconfirmed = true;

        StreamMessages messages = new StreamMessages(activity.get(), () -> true);
        try {
            renderer.vulkanHelper.pollVulkan();
            renderer.vulkanHelper.pollVulkan();

            String expected = activity.get().getString(R.string.vulkan_front_buffer_compression_unconfirmed);
            assertEquals("actionable notice must show once per stream even with quiet warnings on",
                    1, ShadowToast.shownToastCount());
            assertEquals(expected, ShadowToast.getTextOfLatestToast());
            assertTrue("notice must also be recorded on overlay status notes",
                    messages.notes().contains(expected));
            assertTrue("user setting vulkanRender must never be auto-disabled", renderer.prefs.vulkanRender);
            assertEquals("the chosen output must never change by itself", DirectToScreen.FASTEST, renderer.prefs.directToScreen);
        } finally {
            messages.dropWaiting();
        }
    }

    @Test
    public void pollVulkanStaysSilentWhenCompressionConfirmedOrFrontBufferNotRequested() {
        renderer.prefs.vulkanRender = true;
        renderer.prefs.directToScreen = DirectToScreen.FASTEST;
        renderer.prefs.vrr = false;
        renderer.prefs.framePacing = PreferenceConfiguration.FRAME_PACING_MIN_LATENCY;
        StuckVulkanBridge.frontBufferCompressionUnconfirmed = false;

        StreamMessages messages = new StreamMessages(activity.get(), () -> false);
        try {
            renderer.vulkanHelper.pollVulkan();
            assertEquals(0, ShadowToast.shownToastCount());

            // Even if the bridge reports unconfirmed, stay quiet when front buffer is not wanted.
            renderer.prefs.directToScreen = DirectToScreen.ON;
            StuckVulkanBridge.frontBufferCompressionUnconfirmed = true;
            renderer.vulkanHelper.pollVulkan();
            assertEquals(0, ShadowToast.shownToastCount());
            assertTrue(messages.notes().isEmpty());
        } finally {
            messages.dropWaiting();
        }
    }
}
