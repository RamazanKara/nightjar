package com.limelight.binding.video;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import com.limelight.binding.video.UpscalingPolicy.Mode;
import com.limelight.binding.video.VideoRendererChoice.Reason;
import com.limelight.binding.video.VideoRendererChoice.Renderer;

import org.junit.Test;

public class VideoRendererChoiceTest {
    private static VideoRendererChoice choose(boolean vulkan, boolean pyroWave, int sdk, boolean supported,
                                              boolean packed, Mode mode) {
        return VideoRendererChoice.choose(vulkan, pyroWave, sdk, () -> supported, packed, mode);
    }

    @Test
    public void motionCoverPqFallbackNeedsVerifiableDecoderColorAndPreservesVulkan() {
        for (int sdk : new int[]{32, 33}) {
            for (boolean supported : new boolean[]{true, false}) {
                VideoRendererChoice choice = VideoRendererChoice.choose(false, false, sdk, () -> supported,
                        false, Mode.OFF, true, true, false, true);
                assertEquals(supported ? VideoRendererChoice.Renderer.VULKAN :
                        sdk >= 33 ? VideoRendererChoice.Renderer.GLES : VideoRendererChoice.Renderer.DIRECT, choice.renderer);
                assertEquals(supported || sdk >= 33, choice.frameWarp);
            }
        }
    }

    @Test
    public void vulkanOffKeepsTheDirectPathAndNeverProbes() {
        VideoRendererChoice choice = VideoRendererChoice.choose(false, false, 34, () -> {
            throw new AssertionError("must not probe when Vulkan is off");
        }, false, Mode.OFF);
        assertEquals(Renderer.DIRECT, choice.renderer);
        assertEquals(Reason.NONE, choice.reason);
        assertFalse(choice.upscalingOverridden);
    }

    @Test
    public void vulkanOffWithUpscalingUsesGles() {
        VideoRendererChoice choice = choose(false, false, 34, true, false, Mode.FSR1);
        assertEquals(Renderer.GLES, choice.renderer);
        assertEquals(Reason.NONE, choice.reason);
    }

    @Test
    public void vulkanOnWhenSupported() {
        VideoRendererChoice choice = choose(true, false, 29, true, false, Mode.OFF);
        assertEquals(Renderer.VULKAN, choice.renderer);
        assertEquals(Reason.NONE, choice.reason);
        assertFalse(choice.upscalingOverridden);
    }

    @Test
    public void pyroWaveKeepsItsOwnRenderer() {
        VideoRendererChoice choice = choose(true, true, 34, true, false, Mode.OFF);
        assertEquals(Renderer.DIRECT, choice.renderer);
        assertEquals(Reason.PYROWAVE, choice.reason);
    }

    @Test
    public void androidNineAndOlderCannotUseVulkan() {
        VideoRendererChoice choice = choose(true, false, 28, true, false, Mode.OFF);
        assertEquals(Renderer.DIRECT, choice.renderer);
        assertEquals(Reason.API_LEVEL, choice.reason);
    }

    @Test
    public void unsupportedDeviceFallsBackWithAReason() {
        VideoRendererChoice choice = choose(true, false, 34, false, false, Mode.OFF);
        assertEquals(Renderer.DIRECT, choice.renderer);
        assertEquals(Reason.UNSUPPORTED, choice.reason);
    }

    @Test
    public void unsupportedDeviceWithUpscalingStillGetsTheUpscaler() {
        VideoRendererChoice choice = choose(true, false, 34, false, false, Mode.SGSR1);
        assertEquals(Renderer.GLES, choice.renderer);
        assertEquals(Reason.UNSUPPORTED, choice.reason);
    }

    @Test
    public void packedFullChromaUsesGlesAndSaysSo() {
        VideoRendererChoice choice = choose(true, false, 34, true, true, Mode.OFF);
        assertEquals(Renderer.GLES, choice.renderer);
        assertEquals(Reason.PACKED_444, choice.reason);
    }

    @Test
    public void vulkanWinsOverUpscalingAndFlagsIt() {
        VideoRendererChoice choice = choose(true, false, 34, true, false, Mode.FSR1);
        assertEquals(Renderer.VULKAN, choice.renderer);
        assertEquals(Reason.NONE, choice.reason);
        assertTrue(choice.upscalingOverridden);
    }

    @Test
    public void probeOnlyRunsOnceNothingElseRulesVulkanOut() {
        boolean[] probed = {false};
        VideoRendererChoice.choose(true, true, 34, () -> probed[0] = true, false, Mode.OFF);
        VideoRendererChoice.choose(true, false, 28, () -> probed[0] = true, false, Mode.OFF);
        VideoRendererChoice.choose(true, false, 34, () -> probed[0] = true, true, Mode.OFF);
        assertFalse(probed[0]);
    }

    private static VideoRendererChoice warp(boolean vulkan, int sdk, boolean supported, boolean packed, Mode mode,
                                            boolean hdr) {
        return VideoRendererChoice.choose(vulkan, false, sdk, () -> supported, packed, mode, true, hdr);
    }

    @Test
    public void withoutFrameWarpTheChoiceIsTheOneItAlwaysWas() {
        boolean[] bools = {false, true};
        int[] sdks = {28, 29, 34};
        for (boolean vulkan : bools) for (boolean pyroWave : bools) for (int sdk : sdks) for (boolean supported : bools)
            for (boolean packed : bools) for (Mode mode : Mode.values()) for (boolean hdr : bools) {
                VideoRendererChoice plain = choose(vulkan, pyroWave, sdk, supported, packed, mode);
                VideoRendererChoice off = VideoRendererChoice.choose(vulkan, pyroWave, sdk, () -> supported, packed,
                        mode, false, hdr);
                String at = vulkan + " " + pyroWave + " " + sdk + " " + supported + " " + packed + " " + mode + " " + hdr;
                assertEquals(at, plain.renderer, off.renderer);
                assertEquals(at, plain.reason, off.reason);
                assertEquals(at, plain.upscalingOverridden, off.upscalingOverridden);
                assertFalse(at, off.frameWarp);
                assertEquals(at, VideoRendererChoice.FrameWarpReason.NONE, off.frameWarpReason);
            }
    }

    @Test
    public void frameWarpUsesVulkanWhereItRunsEvenUnasked() {
        VideoRendererChoice choice = warp(false, 29, true, false, Mode.OFF, false);
        assertEquals(Renderer.VULKAN, choice.renderer);
        assertTrue(choice.frameWarp);
        assertEquals(Reason.NONE, choice.reason);
        assertFalse(choice.upscalingOverridden);
        VideoRendererChoice hdr = warp(true, 34, true, false, Mode.FSR1, true);
        assertEquals(Renderer.VULKAN, hdr.renderer);
        assertTrue("Vulkan draws HDR with the shift", hdr.frameWarp);
        assertTrue(hdr.upscalingOverridden);
    }

    @Test
    public void frameWarpWithoutVulkanDrawsThroughGlesWithoutUpscaling() {
        VideoRendererChoice old = warp(false, 28, true, false, Mode.SGSR1, false);
        assertEquals(Renderer.GLES, old.renderer);
        assertTrue(old.frameWarp);
        assertTrue("the shift replaces the upscaler", old.upscalingOverridden);
        assertEquals(Reason.NONE, old.reason);
        VideoRendererChoice unsupported = warp(true, 34, false, false, Mode.OFF, false);
        assertEquals(Renderer.GLES, unsupported.renderer);
        assertTrue(unsupported.frameWarp);
        assertFalse(unsupported.upscalingOverridden);
        assertEquals("Vulkan was asked for, so its reason stands", Reason.UNSUPPORTED, unsupported.reason);
    }

    @Test
    public void frameWarpIsOffForHdrWithoutVulkanAndForFullChroma() {
        VideoRendererChoice hdr = warp(false, 34, false, false, Mode.OFF, true);
        assertEquals(Renderer.DIRECT, hdr.renderer);
        assertFalse(hdr.frameWarp);
        assertEquals(VideoRendererChoice.FrameWarpReason.HDR, hdr.frameWarpReason);
        VideoRendererChoice packed = warp(true, 34, true, true, Mode.OFF, false);
        assertEquals(Renderer.GLES, packed.renderer);
        assertEquals(Reason.PACKED_444, packed.reason);
        assertFalse(packed.frameWarp);
        assertEquals(VideoRendererChoice.FrameWarpReason.FULL_CHROMA, packed.frameWarpReason);
    }

    @Test
    public void pyroWaveStreamsDrawFrameWarpInTheirOwnRenderer() {
        VideoRendererChoice choice = VideoRendererChoice.choose(false, true, 34, () -> {
            throw new AssertionError("PyroWave never probes for the MediaCodec renderer");
        }, false, Mode.OFF, true, false);
        assertEquals(Renderer.DIRECT, choice.renderer);
        assertTrue(choice.frameWarp);
        assertEquals(VideoRendererChoice.FrameWarpReason.NONE, choice.frameWarpReason);
        assertFalse(choice.upscalingOverridden);
        // HDR and its upscaling stay: PyroWave's renderer shifts the picture in each of its passes
        VideoRendererChoice asked = VideoRendererChoice.choose(true, true, 34, () -> true, false, Mode.SGSR1, true, true);
        assertEquals("the renderer is the one PyroWave always had", Reason.PYROWAVE, asked.reason);
        assertEquals(Renderer.DIRECT, asked.renderer);
        assertTrue(asked.frameWarp);
        assertFalse(asked.upscalingOverridden);
        assertEquals(VideoRendererChoice.FrameWarpReason.NONE, asked.frameWarpReason);
    }

    @Test
    public void pyroWaveWithoutFrameWarpIsTheChoiceItAlwaysWas() {
        VideoRendererChoice plain = VideoRendererChoice.choose(true, true, 34, () -> true, false, Mode.SGSR1);
        VideoRendererChoice offered = VideoRendererChoice.choose(true, true, 34, () -> true, false, Mode.SGSR1, false, true);
        assertEquals(plain.renderer, offered.renderer);
        assertEquals(plain.reason, offered.reason);
        assertEquals(plain.upscalingOverridden, offered.upscalingOverridden);
        assertFalse(offered.frameWarp);
        assertEquals(VideoRendererChoice.FrameWarpReason.NONE, offered.frameWarpReason);
    }

    @Test
    public void colorLutRoutesToVulkanAndPreservesGlesUpscaling() {
        // Native SDR with LUT routes to Vulkan on API 29+ when supported.
        VideoRendererChoice sdrVk = VideoRendererChoice.choose(false, false, 34, () -> true, false,
                Mode.OFF, false, false, true);
        assertEquals(Renderer.VULKAN, sdrVk.renderer);
        assertTrue(sdrVk.colorLut);
        assertEquals(VideoRendererChoice.ColorLutReason.NONE, sdrVk.colorLutReason);

        // SDR with FSR1 upscaling + LUT stays on GLES without probing Vulkan or overriding upscaling.
        VideoRendererChoice sdrFsr = VideoRendererChoice.choose(false, false, 34, () -> {
            throw new AssertionError("SDR upscaling + LUT must stay on GLES without probing Vulkan");
        }, false, Mode.FSR1, false, false, true);
        assertEquals(Renderer.GLES, sdrFsr.renderer);
        assertTrue(sdrFsr.colorLut);
        assertFalse(sdrFsr.upscalingOverridden);

        // SDR without Vulkan falls back to GLES LUT-only bilinear.
        VideoRendererChoice sdrGles = VideoRendererChoice.choose(false, false, 28, () -> false, false,
                Mode.OFF, false, false, true);
        assertEquals(Renderer.GLES, sdrGles.renderer);
        assertTrue(sdrGles.colorLut);

        // HDR without Vulkan stays Direct and reports UNSUPPORTED_HDR.
        VideoRendererChoice hdrNoVk = VideoRendererChoice.choose(false, false, 34, () -> false, false,
                Mode.OFF, false, true, true);
        assertEquals(Renderer.DIRECT, hdrNoVk.renderer);
        assertFalse(hdrNoVk.colorLut);
        assertEquals(VideoRendererChoice.ColorLutReason.UNSUPPORTED_HDR, hdrNoVk.colorLutReason);
    }

    @Test
    public void nativeResolutionSdrLutOverridesNoOpUpscalingPreference() {
        // 1080p stream on 1080p display with FSR1/SGSR1 selected and SDR LUT enabled:
        // upscaling would decline with NO_UPSCALE, so effective mode drops to OFF for renderer choice.
        UpscalingPolicy.Mode nativeFsrWithLut = MediaCodecVulkanHelper.effectiveUpscalingForChoice(
                UpscalingPolicy.Mode.FSR1, 1920, 1080, 1920, 1080, false, false, false, false, true);
        assertEquals(UpscalingPolicy.Mode.OFF, nativeFsrWithLut);

        // With Vulkan available, native-res SDR LUT selects Vulkan; without Vulkan, GLES LUT-only.
        VideoRendererChoice withVk = VideoRendererChoice.choose(
                false, false, 34, () -> true, false, nativeFsrWithLut, false, false, true);
        assertEquals(VideoRendererChoice.Renderer.VULKAN, withVk.renderer);
        assertTrue(withVk.colorLut);

        VideoRendererChoice noVk = VideoRendererChoice.choose(
                false, false, 34, () -> false, false, nativeFsrWithLut, false, false, true);
        assertEquals(VideoRendererChoice.Renderer.GLES, noVk.renderer);
        assertTrue(noVk.colorLut);

        // Actual upscaling (720p -> 1080p) preserves FSR1 so RCAS + LUT runs in GLES.
        UpscalingPolicy.Mode scaledFsrWithLut = MediaCodecVulkanHelper.effectiveUpscalingForChoice(
                UpscalingPolicy.Mode.FSR1, 1280, 720, 1920, 1080, false, false, false, false, true);
        assertEquals(UpscalingPolicy.Mode.FSR1, scaledFsrWithLut);

        // Without a LUT requested, native-res preference is untouched (zero extra Vulkan probes).
        UpscalingPolicy.Mode nativeFsrNoLut = MediaCodecVulkanHelper.effectiveUpscalingForChoice(
                UpscalingPolicy.Mode.FSR1, 1920, 1080, 1920, 1080, false, false, false, false, false);
        assertEquals(UpscalingPolicy.Mode.FSR1, nativeFsrNoLut);
    }
}
