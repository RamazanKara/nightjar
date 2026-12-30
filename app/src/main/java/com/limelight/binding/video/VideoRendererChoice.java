package com.limelight.binding.video;

import com.limelight.nvstream.jni.NightjarPolicyJni;

import java.util.function.BooleanSupplier;

/**
 * Which renderer presents a MediaCodec stream. Pure, so each rule can be unit tested.
 *
 * With no effects and "Render through Vulkan" off, use the direct SurfaceView path, or the GLES
 * presenter when an upscaler is selected. With it on, Vulkan is used unless something rules it
 * out, and then the {@link Reason} says what, so the user is told instead of silently getting a
 * different renderer.
 *
 * Frame Warp and motion cover (docs/frame-warp.md) shift the picture in a shader. Both need
 * one: PyroWave's own renderer, which draws it as it is; else Vulkan where it runs, asked for or
 * not, or the GLES presenter without upscaling. GLES accepts SDR and verified HDR10. Packed full
 * chroma has its own; then the stream draws without it and {@link FrameWarpReason} says why.
 */
public final class VideoRendererChoice {
    public enum Renderer {
        VULKAN,
        /** The GLES presenter may be used (upscaling, packed 4:4:4, or Frame Warp); it can still decline later. */
        GLES,
        /** The decoder renders straight into the SurfaceView. */
        DIRECT
    }

    /** Why Vulkan, though asked for, is not the renderer. NONE when it is, or was not asked for. */
    public enum Reason {
        NONE, PYROWAVE, API_LEVEL, UNSUPPORTED, PACKED_444
    }

    /** Why Frame Warp, though the stream offers it, is not drawn. NONE when it is, or was not offered. */
    public enum FrameWarpReason {
        NONE,
        /** HDR or 10-bit video without Vulkan: no compatible GLES window. */
        HDR,
        /** Packed full chroma is drawn by its own reconstruction. */
        FULL_CHROMA
    }

    /** Why an enabled 3D color LUT is not drawn by the selected renderer. */
    public enum ColorLutReason {
        NONE,
        /** No compatible presenter for HDR or 10-bit calibration. */
        UNSUPPORTED_HDR
    }

    public static final int MIN_SDK = 29;

    public final Renderer renderer;
    public final Reason reason;
    /**
     * An upscaler was selected but is not applied: Vulkan is used, or the GLES presenter draws Frame
     * Warp instead.
     */
    public final boolean upscalingOverridden;
    /** The renderer draws Frame Warp. */
    public final boolean frameWarp;
    public final FrameWarpReason frameWarpReason;
    /** The renderer applies the requested client-side 3D color LUT. */
    public final boolean colorLut;
    public final ColorLutReason colorLutReason;

    private VideoRendererChoice(Renderer renderer, Reason reason, boolean upscalingOverridden, boolean frameWarp,
                                FrameWarpReason frameWarpReason, boolean colorLut, ColorLutReason colorLutReason) {
        this.renderer = renderer;
        this.reason = reason;
        this.upscalingOverridden = upscalingOverridden;
        this.frameWarp = frameWarp;
        this.frameWarpReason = frameWarpReason;
        this.colorLut = colorLut;
        this.colorLutReason = colorLutReason;
    }

    public static VideoRendererChoice choose(boolean vulkanPreferred, boolean pyroWave, int sdkInt,
                                             BooleanSupplier vulkanSupported, boolean packed444,
                                             UpscalingPolicy.Mode upscaling) {
        return choose(vulkanPreferred, pyroWave, sdkInt, vulkanSupported, packed444, upscaling, false, false, false);
    }

    /**
     * As {@link #choose(boolean, boolean, int, BooleanSupplier, boolean, UpscalingPolicy.Mode)}, for a stream
     * that offers Frame Warp when {@code frameWarp} is true; false gives exactly that choice.
     *
     * @param hdrOrTenBit the stream is HDR or 10-bit
     */
    public static VideoRendererChoice choose(boolean vulkanPreferred, boolean pyroWave, int sdkInt,
                                             BooleanSupplier vulkanSupported, boolean packed444,
                                             UpscalingPolicy.Mode upscaling, boolean frameWarp,
                                             boolean hdrOrTenBit) {
        return choose(vulkanPreferred, pyroWave, sdkInt, vulkanSupported, packed444, upscaling, frameWarp,
                hdrOrTenBit, false);
    }

    /**
     * Unified renderer selection accounting for optional client-side 3D color LUT routing.
     * When {@code colorLut} is false, returns the exact legacy decision with zero extra probes.
     */
    public static VideoRendererChoice choose(boolean vulkanPreferred, boolean pyroWave, int sdkInt,
                                             BooleanSupplier vulkanSupported, boolean packed444,
                                             UpscalingPolicy.Mode upscaling, boolean frameWarp,
                                             boolean hdrOrTenBit, boolean colorLut) {
        return choose(vulkanPreferred, pyroWave, sdkInt, vulkanSupported, packed444, upscaling,
                frameWarp, hdrOrTenBit, colorLut, false);
    }

    static VideoRendererChoice choose(boolean vulkanPreferred, boolean pyroWave, int sdkInt,
                                      BooleanSupplier vulkanSupported, boolean packed444,
                                      UpscalingPolicy.Mode upscaling, boolean frameWarp,
                                      boolean hdrOrTenBit, boolean colorLut, boolean glesPq) {
        boolean upscale = upscaling != UpscalingPolicy.Mode.OFF;
        boolean supported = NightjarPolicyJni.videoRendererNeedsVulkanProbeWithLut(
                vulkanPreferred, pyroWave, sdkInt, packed444, frameWarp, upscale, hdrOrTenBit, colorLut)
                && vulkanSupported.getAsBoolean();
        int packed = NightjarPolicyJni.videoRendererChooseWithLut(
                vulkanPreferred, pyroWave, sdkInt, supported, packed444, upscale, frameWarp,
                hdrOrTenBit, colorLut, glesPq);
        return new VideoRendererChoice(
                Renderer.values()[packed & 0x3],
                Reason.values()[(packed >>> 2) & 0x7],
                ((packed >>> 5) & 1) != 0,
                ((packed >>> 6) & 1) != 0,
                FrameWarpReason.values()[(packed >>> 7) & 0x3],
                ((packed >>> 9) & 1) != 0,
                ColorLutReason.values()[(packed >>> 10) & 0x3]);
    }
}
