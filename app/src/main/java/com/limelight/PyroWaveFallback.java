package com.limelight;

import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.nvstream.jni.MoonBridge;

/**
 * PyroWave chosen in the settings while the stream runs another codec: this device cannot run it,
 * or the PC did not offer it. Either way the player is told once which codec is used instead.
 */
final class PyroWaveFallback {
    private PyroWaveFallback() {}

    /** True when PyroWave was chosen and the stream that started carries video in another codec. */
    static boolean fellBack(boolean pyroWaveChosen, int activeFormat) {
        return pyroWaveChosen && activeFormat != 0 && (activeFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) == 0;
    }

    enum Notice { CODEC_ONLY, DEVICE, PC, PC_WITHOUT_HDR, FULL_CHROMA }

    /**
     * Which notice a fallback gets. dropReason: the renderer's getPyroWaveDropReason().
     * A failed HDR surface does not mean the device cannot decode PyroWave in SDR.
     */
    static Notice notice(int dropReason, boolean hdrFailed) {
        switch (dropReason) {
            case MediaCodecDecoderRenderer.PYROWAVE_NOT_OFFERED: return Notice.PC;
            case MediaCodecDecoderRenderer.PYROWAVE_NO_HDR_ON_PC: return Notice.PC_WITHOUT_HDR;
            case MediaCodecDecoderRenderer.PYROWAVE_FULL_CHROMA: return Notice.FULL_CHROMA;
            default: return dropReason <= 0 || hdrFailed ? Notice.CODEC_ONLY : Notice.DEVICE;
        }
    }

    /** The codec of {@code format} as the settings name it. */
    static String codecName(int format) {
        if ((format & MoonBridge.VIDEO_FORMAT_MASK_AV1) != 0) return "AV1";
        if ((format & MoonBridge.VIDEO_FORMAT_MASK_H265) != 0) return "HEVC";
        return "H.264";
    }
}
