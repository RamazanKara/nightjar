package com.limelight.binding.video;

import android.app.Activity;
import android.app.Application;
import android.media.MediaCodecInfo;
import android.media.MediaCodecInfo.CodecCapabilities;
import android.media.MediaCodecInfo.CodecProfileLevel;
import android.media.MediaFormat;
import android.view.Display;
import android.view.Surface;

import com.limelight.R;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.FrameGenerationChoice;
import com.limelight.preferences.HdrFormatChoice;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.MediaCodecInfoBuilder;
import org.robolectric.shadows.MediaCodecInfoBuilder.CodecCapabilitiesBuilder;
import org.robolectric.shadows.ShadowMediaCodecList;
import org.robolectric.util.ReflectionHelpers;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;

/**
 * Frame Warp draws through the Vulkan renderer even with "Render through Vulkan" off
 * (VideoRendererChoice), so the HDR format asked for before the stream must count on it: a Dolby
 * Vision decoder drawn by Vulkan flickered in HDR alone on a Lenovo TB323FU (Rubylight #104), where
 * the PC listed Frame Warp and the stream asked for Dolby Vision 8.1.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = {KeyframeSafetyNetWiringTest.QueueingCodec.class, com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class FrameWarpHdrFormatTest {
    private static final int OFFERED = HdrFormatPolicy.DV_81 | HdrFormatPolicy.PQ;

    private static final VulkanRendererBridge.NativeOps FAKE_VULKAN_OPS = new VulkanRendererBridge.NativeOps() {
        @Override public void loadLibrary() {}
        @Override public boolean probe(String customHooksDir, String customDriverDir, String customDriverName) { return true; }
        @Override public boolean probedHdrColorSpaces() { return true; }
        @Override public String lastError() { return ""; }
        @Override public long create(Surface output, int streamWidth, int streamHeight, int streamFps,
                int framePacing, int jitterBuffer, int ditherMode, int colorspace, boolean fullRange,
                boolean tenBit, boolean hlg, float displayRefreshHz, String codec, String decoderName,
                String traceDirectory, boolean frontBuffer, long frameWarpApi, long frameGenApi,
                String customHooksDir, String customDriverDir, String customDriverName) { return 0; }
        @Override public Surface getDecoderSurface(long handle) { return null; }
        @Override public void destroy(long handle) {}
    };

    private ActivityController<Activity> activity;

    @Before
    public void setUp() {
        ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
        // An earlier test class's cached codec list would hide the decoders added below.
        MediaCodecHelper.forgetCodecList();
        // The Vulkan renderer runs here, without loading its native library.
        VulkanRendererBridge.nativeOps = FAKE_VULKAN_OPS;
        VulkanRendererBridge.setAppContextForTest(null);
        VulkanRendererBridge.onCustomDriverChanged();
        activity = Robolectric.buildActivity(Activity.class).create();
        ShadowMediaCodecList.addCodec(decoder("c2.qti.hevc.decoder", "video/hevc", CodecProfileLevel.HEVCProfileMain10));
        ShadowMediaCodecList.addCodec(decoder("c2.dolby.decoder.hevc", HdrFormatPolicy.MIME_DOLBY_VISION,
                CodecProfileLevel.DolbyVisionProfileDvheSt));
    }

    @After
    public void tearDown() {
        VulkanRendererBridge.nativeOps = VulkanRendererBridge.DEFAULT_NATIVE_OPS;
        VulkanRendererBridge.setAppContextForTest(null);
        VulkanRendererBridge.onCustomDriverChanged();
        MediaCodecHelper.forgetCodecList();
        activity.close();
    }

    @Test
    public void frameWarpOnADolbyVisionScreenAsksForHdr10() {
        MediaCodecDecoderRenderer renderer = renderer(prefs(true, false));

        assertEquals("Frame Warp's Vulkan renderer draws the picture: HDR10, never Dolby Vision", 0,
                renderer.pickHdrFormat(OFFERED, MoonBridge.VIDEO_FORMAT_H265_MAIN10, false, true));
        assertTrue("the notice names Frame Warp", renderer.vulkanForFrameWarp());
        assertTrue("vulkanSurface counts Frame Warp when asked to",
                MediaCodecDecoderRenderer.vulkanSurface(prefs(true, false), true) != HdrFormatPolicy.DrawnSurface.NONE);
    }

    @Test
    public void motionCoverIsDrawnThroughVulkanToo() {
        PreferenceConfiguration prefs = prefs(false, false);
        prefs.motionCover = true;
        MediaCodecDecoderRenderer renderer = renderer(prefs);
        assertEquals("the picture is drawn moved: HDR10, never Dolby Vision", 0,
                renderer.pickHdrFormat(OFFERED, MoonBridge.VIDEO_FORMAT_H265_MAIN10, false, true));
        assertTrue(renderer.vulkanForFrameWarp());
        assertEquals("the PC does not offer it", HdrFormatPolicy.DV_81,
                renderer(prefs).pickHdrFormat(OFFERED, MoonBridge.VIDEO_FORMAT_H265_MAIN10, false, false));
    }

    @Test
    public void frameGenerationIsDrawnThroughVulkanWithAnyPc() {
        PreferenceConfiguration prefs = prefs(false, false);
        prefs.frameGeneration = FrameGenerationChoice.AUTOMATIC;
        prefs.framePacing = PreferenceConfiguration.FRAME_PACING_BALANCED;
        MediaCodecDecoderRenderer renderer = renderer(prefs);
        assertEquals("predicted pictures are drawn: HDR10, never Dolby Vision", 0,
                renderer.pickHdrFormat(OFFERED, MoonBridge.VIDEO_FORMAT_H265_MAIN10, false, false));
        assertTrue(renderer.vulkanForFrameWarp());

        // Low latency has none: the stream is drawn as with the setting off
        prefs.framePacing = PreferenceConfiguration.FRAME_PACING_MIN_LATENCY;
        MediaCodecDecoderRenderer lowLatency = renderer(prefs);
        assertEquals(HdrFormatPolicy.DV_81,
                lowLatency.pickHdrFormat(OFFERED, MoonBridge.VIDEO_FORMAT_H265_MAIN10, false, false));
        assertFalse(lowLatency.vulkanForFrameWarp());
        // Neither has a picture shown as it comes on a variable refresh rate; PyroWave paces those itself
        prefs.vrr = true;
        assertFalse(prefs.generatesFrames(false));
        assertTrue(prefs.generatesFrames(true));
    }

    @Test
    public void aSplitScreenKeepsDolbyVisionWithFrameGenerationOn() {
        PreferenceConfiguration prefs = prefs(false, false);
        prefs.frameGeneration = FrameGenerationChoice.AUTOMATIC;
        prefs.framePacing = PreferenceConfiguration.FRAME_PACING_BALANCED;
        prefs.splitScreen = true;  // SplitScreen.configureSide()
        MediaCodecDecoderRenderer renderer = renderer(prefs);
        assertEquals("neither side has predicted pictures, so nothing draws through Vulkan", HdrFormatPolicy.DV_81,
                renderer.pickHdrFormat(OFFERED, MoonBridge.VIDEO_FORMAT_H265_MAIN10, false, false));
        assertFalse(renderer.vulkanForFrameWarp());
        assertEquals("nor does the check of the screen count on it", HdrFormatPolicy.DrawnSurface.NONE,
                MediaCodecDecoderRenderer.vulkanSurface(prefs, false));
        assertFalse("PyroWave votes for no second refresh a picture either", prefs.generatesFrames(true));
        assertEquals("the setting itself stays", FrameGenerationChoice.AUTOMATIC, prefs.frameGeneration);
    }

    @Test
    public void onlyAStreamThatCouldHaveFrameGenerationConnectsAnewForIt() {
        PreferenceConfiguration prefs = prefs(false, false);
        prefs.framePacing = PreferenceConfiguration.FRAME_PACING_BALANCED;
        MediaCodecDecoderRenderer renderer = renderer(prefs);
        assertTrue("it has none", renderer.changeFrameGeneration(FrameGenerationChoice.OFF));
        prefs.frameGeneration = FrameGenerationChoice.OWN;
        assertFalse("its renderer was made without", renderer.changeFrameGeneration(FrameGenerationChoice.OWN));
        prefs.splitScreen = true;
        assertTrue("a new connection would not bring it either", renderer.changeFrameGeneration(FrameGenerationChoice.OWN));
        assertEquals(renderer.context.getString(R.string.frame_generation_overlay_off),
                renderer.vulkanHelper.frameGeneration.overlayLine(renderer.context, 60f));
        assertTrue("Off lets it rest", renderer.changeFrameGeneration(FrameGenerationChoice.OFF));
        assertTrue(renderer.vulkanHelper.frameGeneration.rests());
    }

    @Test
    public void offInAStreamMadeWithFrameGenerationBringsBackWhatItReplaced() {
        PreferenceConfiguration prefs = prefs(false, false);
        prefs.framePacing = PreferenceConfiguration.FRAME_PACING_BALANCED;
        prefs.upscalingMode = UpscalingPolicy.Mode.SGSR1;
        prefs.frameGeneration = FrameGenerationChoice.AUTOMATIC;
        MediaCodecDecoderRenderer renderer = renderer(prefs);
        renderer.vulkanHelper.setupUpscaling();
        assertTrue("it alone brought the Vulkan renderer, which has no upscaler", renderer.wantVulkan);
        assertFalse(renderer.frameGenerationReconnects(FrameGenerationChoice.OWN));
        assertTrue(renderer.frameGenerationReconnects(FrameGenerationChoice.OFF));

        prefs.frameGeneration = FrameGenerationChoice.OFF;
        assertFalse("only a new connection has the upscaler again", renderer.changeFrameGeneration(FrameGenerationChoice.OFF));
        MediaCodecDecoderRenderer next = renderer(prefs);
        next.initialWidth = next.renderWidth = 1920;
        next.initialHeight = next.renderHeight = 1080;
        next.vulkanHelper.setupUpscaling();
        assertFalse(next.wantVulkan);
        assertEquals("the upscaler is asked again", UpscalingPolicy.Reason.NO_UPSCALE, next.upscalingPolicy.getReason());
        assertTrue("on takes one too, and the menu says so", next.frameGenerationReconnects(FrameGenerationChoice.OWN));
        assertFalse(next.frameGenerationReconnects(FrameGenerationChoice.OFF));
    }

    /** A codec restarted behind another app sets this up anew: what is made there knows that nobody sees it. */
    @Test
    public void whatIsSetUpOutOfViewCountsNoStallUntilTheReturn() {
        MediaCodecDecoderRenderer renderer = renderer(prefs(false, false));
        renderer.setInView(false);
        renderer.vulkanHelper.setupUpscaling();
        UpscalingPolicy policy = renderer.upscalingPolicy;
        ReflectionHelpers.setField(policy, "reason", UpscalingPolicy.Reason.NONE);
        long now = System.nanoTime(), limit = UpscalingPolicy.STALL_LIMIT_NS;
        policy.checkStall(now, now + 60 * limit);
        assertEquals(UpscalingPolicy.Reason.NONE, policy.getReason());
        renderer.setInView(true);
        policy.checkStall(now, System.nanoTime() + 2 * limit);
        assertEquals(UpscalingPolicy.Reason.SLOW, policy.getReason());
    }

    @Test
    public void dolbyVisionStaysWhereNothingDrawsThroughVulkan() {
        assertEquals("the PC does not list Frame Warp", HdrFormatPolicy.DV_81,
                renderer(prefs(true, false)).pickHdrFormat(OFFERED, MoonBridge.VIDEO_FORMAT_H265_MAIN10, false, false));
        MediaCodecDecoderRenderer off = renderer(prefs(false, false));
        assertEquals("Frame Warp off", HdrFormatPolicy.DV_81,
                off.pickHdrFormat(OFFERED, MoonBridge.VIDEO_FORMAT_H265_MAIN10, false, true));
        assertFalse(off.vulkanForFrameWarp());
        assertEquals(HdrFormatPolicy.DrawnSurface.NONE, MediaCodecDecoderRenderer.vulkanSurface(prefs(false, false), true));
    }

    @Test
    public void renderThroughVulkanKeepsItsOwnNotice() {
        MediaCodecDecoderRenderer renderer = renderer(prefs(true, true));
        assertEquals(0, renderer.pickHdrFormat(OFFERED, MoonBridge.VIDEO_FORMAT_H265_MAIN10, false, true));
        assertFalse("the user asked for Vulkan; its notice names that setting", renderer.vulkanForFrameWarp());
    }

    @Test
    public void theHdrFormatChoiceNarrowsWhatThePickAsksFor() {
        PreferenceConfiguration prefs = prefs(false, false);
        prefs.hdrFormat = HdrFormatChoice.NO_DOLBY_VISION;
        assertEquals(0, renderer(prefs).pickHdrFormat(OFFERED, MoonBridge.VIDEO_FORMAT_H265_MAIN10, false, false));
    }

    @Test
    public void hdr10OnlyIsNotToldThatPyroWaveLeavesOutHdr10Plus() {
        for (HdrFormatChoice choice : new HdrFormatChoice[] {HdrFormatChoice.AUTO, HdrFormatChoice.HDR10}) {
            PreferenceConfiguration prefs = prefs(false, false);
            prefs.hdrFormat = choice;
            MediaCodecDecoderRenderer renderer = renderer(prefs);
            Display display = ReflectionHelpers.getField(renderer, "outputDisplay");
            Shadows.shadowOf(display).setDisplayHdrCapabilities(display.getDisplayId(), 750, 750, 0.5f,
                    Display.HdrCapabilities.HDR_TYPE_HDR10, Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS);
            renderer.pickHdrFormat(HdrFormatPolicy.PQ, MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE, false, false);
            Object selector = ReflectionHelpers.getField(renderer, "codecSelector");
            assertEquals(choice == HdrFormatChoice.AUTO ? HdrFormatPolicy.DrawnLimit.HDR10_PLUS :
                    HdrFormatPolicy.DrawnLimit.NONE, ReflectionHelpers.getField(selector, "pyroWaveHdrLimit"));
        }
    }

    @Test
    public void fullRangeKeepsDolbyVisionNegotiationAndUsesLimitedRangeForDv() {
        PreferenceConfiguration direct = prefs(false, false);
        direct.enableHdr = true;
        direct.fullRange = true;
        MediaCodecDecoderRenderer directRenderer = renderer(direct);
        MediaCodecInfo dv8 = decoder("c2.dolby.decoder.hevc", HdrFormatPolicy.MIME_DOLBY_VISION,
                CodecProfileLevel.DolbyVisionProfileDvheSt);
        MediaCodecInfo dv10 = decoder("c2.dolby.decoder.av1", HdrFormatPolicy.MIME_DOLBY_VISION,
                CodecProfileLevel.DolbyVisionProfileDvav110);
        ReflectionHelpers.setField(directRenderer, "dolbyVisionDecoder", dv8);
        ReflectionHelpers.setField(directRenderer, "dolbyVisionAv1Decoder", dv10);
        assertEquals("full color range still asks for Dolby Vision", HdrFormatPolicy.DV_81,
                directRenderer.pickHdrFormat(OFFERED, MoonBridge.VIDEO_FORMAT_H265_MAIN10, false, false));

        // The host codes a Dolby Vision stream limited range with its RPUs (nightjar#193).
        ReflectionHelpers.setField(directRenderer, "announcedHdrFormat", HdrFormatPolicy.DV_81);
        ReflectionHelpers.setField(directRenderer, "videoFormat", MoonBridge.VIDEO_FORMAT_H265_MAIN10);
        assertSame(dv8, ReflectionHelpers.callInstanceMethod(directRenderer, "dolbyVisionDecoderForStream"));
        assertEquals(MoonBridge.COLOR_RANGE_LIMITED, directRenderer.getPreferredColorRange());

        // HDR10 keeps full color range.
        ReflectionHelpers.setField(directRenderer, "announcedHdrFormat", 0);
        assertEquals(MoonBridge.COLOR_RANGE_FULL, directRenderer.getPreferredColorRange());
    }

    @Test
    public void fullRangeAsksFor81FullRangeWhereThePcSendsIt() {
        PreferenceConfiguration full = prefs(false, false);
        full.enableHdr = true;
        full.fullRange = true;
        full.videoFormat = PreferenceConfiguration.FormatOption.AUTO;
        MediaCodecDecoderRenderer renderer = renderer(full);
        ReflectionHelpers.setField(renderer, "dolbyVisionAv1Decoder", decoder("c2.dolby.decoder.av1",
                HdrFormatPolicy.MIME_DOLBY_VISION, CodecProfileLevel.DolbyVisionProfileDvav110));
        int offered = OFFERED | HdrFormatPolicy.DV_81_FULL_RANGE | HdrFormatPolicy.DV_84 | HdrFormatPolicy.DV_101;
        int formats = MoonBridge.VIDEO_FORMAT_H265_MAIN10 | MoonBridge.VIDEO_FORMAT_AV1_MAIN10;
        // 8.1 alone, before 10.1, where the PC sends it full range.
        assertEquals(HdrFormatPolicy.DV_81, renderer.pickHdrFormat(offered, formats, false, false));
        // Without 8.1 or without the offer flag, Dolby Vision stays, in limited range (nightjar#193).
        assertEquals(HdrFormatPolicy.DV_101, renderer.pickHdrFormat(offered & ~HdrFormatPolicy.DV_81, formats, false, false));
        assertEquals(HdrFormatPolicy.DV_101,
                renderer.pickHdrFormat(offered & ~HdrFormatPolicy.DV_81_FULL_RANGE, formats, false, false));

        // AV1 alone (the codec forced to AV1) cannot carry 8.1: 10.1, in limited range, as before.
        assertEquals(HdrFormatPolicy.DV_101,
                renderer.pickHdrFormat(offered, MoonBridge.VIDEO_FORMAT_AV1_MAIN10, false, false));
        // Forced AV1 still offers HEVC as a fallback, but the stream is AV1: 10.1 again.
        full.videoFormat = PreferenceConfiguration.FormatOption.FORCE_AV1;
        assertEquals(HdrFormatPolicy.DV_101, renderer.pickHdrFormat(offered, formats, false, false));
        full.videoFormat = PreferenceConfiguration.FormatOption.AUTO;

        // The engine announces it with the flag: the decoder opens full range, and only then.
        renderer.setAnnouncedHdrFormat(HdrFormatPolicy.DV_81 | HdrFormatPolicy.DV_81_FULL_RANGE);
        assertEquals(HdrFormatPolicy.DV_81, renderer.getAnnouncedHdrFormat());
        assertEquals(MoonBridge.COLOR_RANGE_FULL, renderer.getPreferredColorRange());
        renderer.setAnnouncedHdrFormat(HdrFormatPolicy.DV_81);
        assertEquals(MoonBridge.COLOR_RANGE_LIMITED, renderer.getPreferredColorRange());

        // Every profile 8 decoder takes it, a Shield's included.
        ReflectionHelpers.setField(renderer, "dolbyVisionDecoder", decoder("OMX.Nvidia.DOVI.decode",
                HdrFormatPolicy.MIME_DOLBY_VISION, CodecProfileLevel.DolbyVisionProfileDvheSt));
        assertEquals(HdrFormatPolicy.DV_81, renderer.pickHdrFormat(offered, formats, false, false));
        assertEquals(HdrFormatPolicy.DV_81 | HdrFormatPolicy.DV_81_FULL_RANGE,
                renderer.hdrFormatRequest(HdrFormatPolicy.DV_81));
        full.fullRange = false;
        assertEquals(HdrFormatPolicy.DV_81, renderer.hdrFormatRequest(HdrFormatPolicy.DV_81));
        assertEquals(HdrFormatPolicy.DV_101, renderer.pickHdrFormat(offered, formats, false, false));
    }

    private static PreferenceConfiguration prefs(boolean frameWarp, boolean vulkanRender) {
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.width = 3040;
        prefs.height = 1904;
        prefs.frameWarp = frameWarp;
        prefs.vulkanRender = vulkanRender;
        return prefs;
    }

    private MediaCodecDecoderRenderer renderer(PreferenceConfiguration prefs) {
        MediaCodecDecoderRenderer renderer = new MediaCodecDecoderRenderer(activity.get(), prefs, null, 0, false, true, "", null);
        Display display = activity.get().getWindowManager().getDefaultDisplay();
        Shadows.shadowOf(display).setDisplayHdrCapabilities(display.getDisplayId(), 750, 750, 0.5f,
                Display.HdrCapabilities.HDR_TYPE_DOLBY_VISION, Display.HdrCapabilities.HDR_TYPE_HDR10);
        ReflectionHelpers.setField(renderer, "outputDisplay", display);
        return renderer;
    }

    private static MediaCodecInfo decoder(String name, String mime, int... profiles) {
        MediaFormat capabilities = MediaFormat.createVideoFormat(mime, 3840, 2160);
        CodecProfileLevel[] levels = new CodecProfileLevel[profiles.length];
        for (int i = 0; i < profiles.length; i++) {
            levels[i] = new CodecProfileLevel();
            levels[i].profile = profiles[i];
        }
        return MediaCodecInfoBuilder.newBuilder().setName(name).setIsHardwareAccelerated(true).setCapabilities(
                CodecCapabilitiesBuilder.newBuilder().setMediaFormat(capabilities)
                        .setProfileLevels(levels)
                        .setColorFormats(new int[] {CodecCapabilities.COLOR_FormatYUV420Flexible}).build()).build();
    }
}
