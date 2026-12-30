package com.limelight.binding.video;

import java.nio.ByteBuffer;
import java.util.List;
import java.util.Objects;

import android.media.MediaCodec;
import android.media.MediaFormat;
import android.os.Build;
import android.os.Bundle;

import androidx.annotation.RequiresApi;

import com.limelight.LimeLog;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarPolicyJni;

/**
 * Handles MediaCodec HDR color configuration, runtime HDR10 static metadata
 * parameter updates, output-format metadata verification, and restart policy
 * checks for {@link MediaCodecDecoderRenderer}.
 */
final class MediaCodecHdrControl {
    private MediaCodecHdrControl() {}

    // Sets the HDR metadata, or clears a stale copy. A format that never had the key is left alone:
    // before Android 10 clearing means a null entry, which an older OMX decoder (Fire OS 7) may
    // refuse in configure(), and Artemis never writes the key without metadata either.
    static void applyHdrStaticInfo(MediaFormat format, ByteBuffer hdrStaticInfo) {
        if (hdrStaticInfo != null) {
            format.setByteBuffer(MediaFormat.KEY_HDR_STATIC_INFO, hdrStaticInfo);
        } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            format.removeKey(MediaFormat.KEY_HDR_STATIC_INFO);
        } else if (format.containsKey(MediaFormat.KEY_HDR_STATIC_INFO)) {
            format.setByteBuffer(MediaFormat.KEY_HDR_STATIC_INFO, null);
        }
    }

    static ByteBuffer createHdrStaticInfo(byte[] metadata) {
        if (metadata == null || metadata.length < 24) {
            return null;
        }
        // The wire layout is CTA-861.3 without the type byte, followed by an
        // optional full-frame luminance field that Android does not accept.
        ByteBuffer info = ByteBuffer.allocate(25);
        info.put((byte) 0).put(metadata, 0, 24).rewind();
        return info;
    }

    static void applyConfigureColor(MediaFormat format, boolean hdr, int colorSpace, byte[] hdrMetadata,
                                    int hdrTransfer) {
        format.setInteger(MediaFormat.KEY_COLOR_TRANSFER, hdr ? hdrTransfer : MediaFormat.COLOR_TRANSFER_SDR_VIDEO);
        format.setInteger(MediaFormat.KEY_COLOR_STANDARD, hdr ? MediaFormat.COLOR_STANDARD_BT2020 :
                colorSpace == MoonBridge.COLORSPACE_REC_601 ?
                        MediaFormat.COLOR_STANDARD_BT601_NTSC : MediaFormat.COLOR_STANDARD_BT709);
        applyHdrStaticInfo(format, hdr ? createHdrStaticInfo(hdrMetadata) : null);
    }

    static boolean restartRecreates(String decoderName, List<String> tuningKeys) {
        if (decoderName == null) return false;
        // No keys is an answer too: NVIDIA's Dolby Vision decoder restarts as a new codec without any.
        return NightjarPolicyJni.videoRestartRecreates(decoderName,
                tuningKeys == null ? "" : String.join("\n", tuningKeys));
    }

    // A renderer that presents HDR on its own window needs no echo from the decoder surface.
    private static boolean rendererPresentsHdr(MediaCodecDecoderRenderer r) {
        GlesUpscaler gl = r.upscaler;
        return r.vulkanRenderer != null || (gl != null && gl.drawsPqWarp());
    }

    static void setHdrMode(MediaCodecDecoderRenderer r, boolean enabled, byte[] hdrMetadata) {
        // A callback during recovery must not have its new metadata or restart request overwritten.
        if (r.decoderFailure != null) return;
        synchronized (r.codecRecoveryMonitor) {
            if (r.stopping) {
                return;
            }
            if (!enabled) MediaCodecOverlayReport.noteHdrBeforeSdr(r);
            if (r.packing != null) {
                r.currentHdrMode = enabled;
                r.currentHdrMetadata = enabled && hdrMetadata != null ? hdrMetadata.clone() : null;
                if (r.upscaler != null) {
                    if (enabled && !r.codecSelector.packedHdrAvailable()) r.upscalingPolicy.fail(UpscalingPolicy.Reason.HDR);
                    else r.upscaler.setHdrMode(enabled, r.currentHdrMetadata);
                }
                r.colorLut.applyToActivePresenter();
                return;
            }
            if ((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) {
                r.currentHdrMode = enabled;
                r.currentHdrMetadata = enabled && hdrMetadata != null && hdrMetadata.length >= 24 ? hdrMetadata.clone() : null;
                r.pyroWaveRenderer.setHdrMode(enabled, r.currentHdrMetadata);
                r.colorLut.applyToActivePresenter();
                return;
            }
            byte[] metadata = enabled && hdrMetadata != null && hdrMetadata.length >= 24 ? hdrMetadata : null;
            boolean firstReport = r.currentHdrMode == null;
            boolean previousMode = !firstReport ? r.currentHdrMode : r.codecSelector.assumesHdr();
            boolean unchanged = !firstReport
                    && previousMode == enabled
                    && java.util.Arrays.equals(r.currentHdrMetadata, metadata);
            r.currentHdrMode = enabled;
            if (!enabled) {
                r.directHdr10PlusNoted = null;
                r.directHdr10PlusParamApplied = false;
                r.directHdr10PlusOutputConfirmed = false;
                r.hdrStaticMetadataState.set(HdrDisplayDiagnostics.StaticMetadataState.ABSENT);
            } else if (metadata == null) {
                r.hdrStaticMetadataState.set(HdrDisplayDiagnostics.StaticMetadataState.ABSENT);
            }
            // The Vulkan renderer switches its output between SDR and HDR10 itself
            VulkanRendererBridge vulkan = r.vulkanRenderer;
            if (vulkan != null && !unchanged) vulkan.setHdrMode(enabled, metadata);
            if (!unchanged) r.colorLut.applyToActivePresenter();
            if (r.upscaler != null) {
                if (enabled != r.upscaler.drawsPqWarp()) r.upscalingPolicy.fail(UpscalingPolicy.Reason.HDR);
                else if (enabled && !unchanged) r.upscaler.setHdrMode(true, metadata);
            }
            boolean presented = rendererPresentsHdr(r);
            MediaCodecDecoderRenderer.HdrChange change = MediaCodecDecoderRenderer.hdrChange(
                    previousMode, enabled, r.currentHdrMetadata, metadata, Build.VERSION.SDK_INT);
            if (change == MediaCodecDecoderRenderer.HdrChange.NONE) {
                if (presented && enabled && metadata != null) {
                    r.hdrStaticMetadataState.set(HdrDisplayDiagnostics.StaticMetadataState.RENDERER_SENT);
                }
                return;
            }
            r.currentHdrMetadata = metadata == null ? null : metadata.clone();
            if (change == MediaCodecDecoderRenderer.HdrChange.PARAMETERS &&
                    (!MediaCodecDecoderRenderer.decoderCarriesHdrMetadata(presented) ||
                            setRunningHdrStaticInfo(r, r.currentHdrMetadata))) {
                if (presented) {
                    r.hdrStaticMetadataState.set(HdrDisplayDiagnostics.StaticMetadataState.RENDERER_SENT);
                }
                return;
            }
            // HACK: Reset codec recovery attempt counter, since this is an expected "recovery"
            r.codecRecoveryAttempts = 0;
            // SDR frames carry no RPU: the recovery sets up the base layer's decoder, which the stream
            // keeps until the next ANNOUNCE, instead of restarting the Dolby Vision one (nightjar#193).
            if (!enabled && r.dolbyVisionActive) r.dolbyVisionFailed = true;
            if (enabled && metadata != null) {
                r.hdrStaticMetadataState.set(presented
                        ? HdrDisplayDiagnostics.StaticMetadataState.RENDERER_SENT
                        : HdrDisplayDiagnostics.StaticMetadataState.RESTARTED_DIRECT);
            }
            // The host's first HDR report restarts a 10-bit stream once: it adds metadata or turns HDR off.
            r.session.requestRestart(enabled ? (metadata != null ? "HDR metadata" : "HDR on") : "HDR off");
        }
    }

    private static boolean setRunningHdrStaticInfo(MediaCodecDecoderRenderer r, byte[] metadata) {
        MediaCodec decoder = r.videoDecoder;
        // A flush alone never configures the new metadata. requestRestart promotes it.
        if (r.codecRecoveryType.get() == MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_FLUSH) return false;
        if (decoder == null || r.codecRecoveryType.get() != MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE) {
            return true;
        }
        ByteBuffer info = createHdrStaticInfo(metadata);
        Bundle params = new Bundle();
        params.putByteArray(MediaFormat.KEY_HDR_STATIC_INFO, info.array());
        try {
            decoder.setParameters(params);
        } catch (IllegalStateException e) {
            LimeLog.warning("Decoder refused the HDR metadata as a parameter (" + e + "); restarting it");
            return false;
        }
        LimeLog.info("HDR metadata set on the running decoder; its output format is checked for it");
        // The count first: the output thread reads it after the volatile check it pairs with.
        r.hdrStaticInfoOutputs = 0;
        r.uncheckedHdrStaticInfo = info.array();
        r.hdrStaticMetadataState.set(HdrDisplayDiagnostics.StaticMetadataState.PARAM_SENT);
        return true;
    }

    static void noteConfiguredHdrStaticInfo(MediaCodecDecoderRenderer r, boolean hdr, byte[] metadata) {
        if (!hdr || createHdrStaticInfo(metadata) == null) {
            r.hdrStaticMetadataState.set(HdrDisplayDiagnostics.StaticMetadataState.ABSENT);
            return;
        }
        if (rendererPresentsHdr(r)) {
            r.hdrStaticMetadataState.set(HdrDisplayDiagnostics.StaticMetadataState.RENDERER_SENT);
            return;
        }
        HdrDisplayDiagnostics.StaticMetadataState current = r.hdrStaticMetadataState.get();
        if (current != HdrDisplayDiagnostics.StaticMetadataState.RESTARTED
                && current != HdrDisplayDiagnostics.StaticMetadataState.RESTARTED_DIRECT) {
            r.hdrStaticMetadataState.set(HdrDisplayDiagnostics.StaticMetadataState.CONFIGURED);
        }
    }

    static void noteOutputHdrStaticInfo(MediaCodecDecoderRenderer r, MediaFormat format) {
        if (format == null || r.dolbyVisionActive || rendererPresentsHdr(r) || r.uncheckedHdrStaticInfo != null) {
            return;
        }
        HdrDisplayDiagnostics.StaticMetadataState current = r.hdrStaticMetadataState.get();
        HdrDisplayDiagnostics.StaticMetadataState next;
        if (current == HdrDisplayDiagnostics.StaticMetadataState.CONFIGURED) {
            next = HdrDisplayDiagnostics.StaticMetadataState.CONFIGURED_SEEN;
        } else if (current == HdrDisplayDiagnostics.StaticMetadataState.RESTARTED
                || current == HdrDisplayDiagnostics.StaticMetadataState.RESTARTED_DIRECT) {
            next = HdrDisplayDiagnostics.StaticMetadataState.RESTARTED_SEEN;
        } else {
            return;
        }
        ByteBuffer expected = createHdrStaticInfo(r.currentHdrMetadata);
        if (expected == null) {
            return;
        }
        ByteBuffer carried = format.containsKey(MediaFormat.KEY_HDR_STATIC_INFO)
                ? format.getByteBuffer(MediaFormat.KEY_HDR_STATIC_INFO) : null;
        if (!carriesHdrStaticInfo(carried, expected.array())) {
            return;
        }
        r.hdrStaticMetadataState.compareAndSet(current, next);
    }

    static void checkRunningHdrStaticInfo(MediaCodecDecoderRenderer r) {
        if (r.uncheckedHdrStaticInfo == null) {
            return;
        }
        synchronized (r.codecRecoveryMonitor) {
            byte[] expected = r.uncheckedHdrStaticInfo;
            if (expected == null || r.codecRecoveryType.get() != MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE) {
                return;
            }
            if (rendererPresentsHdr(r)) {
                r.uncheckedHdrStaticInfo = null;
                return;
            }
            if (r.dolbyVisionActive) {
                // Whatever transfer its output names, PQ or none: a decoder that never shows the key was
                // restarted for it a second into the stream (nightjar#193).
                r.uncheckedHdrStaticInfo = null;
                LimeLog.info("Dolby Vision carries its mastering metadata in the RPUs; the output format is not checked for it");
                return;
            }
            MediaFormat format = r.outputFormat;
            ByteBuffer carried = format != null && format.containsKey(MediaFormat.KEY_HDR_STATIC_INFO) ?
                    format.getByteBuffer(MediaFormat.KEY_HDR_STATIC_INFO) : null;
            if (carriesHdrStaticInfo(carried, expected)) {
                r.uncheckedHdrStaticInfo = null;
                r.hdrStaticMetadataState.set(HdrDisplayDiagnostics.StaticMetadataState.PARAM_SEEN);
                LimeLog.info("Decoder output carries the HDR metadata after " + r.hdrStaticInfoOutputs + " frames");
                return;
            }
            if (++r.hdrStaticInfoOutputs < MediaCodecDecoderRenderer.HDR_STATIC_INFO_OUTPUTS) {
                return;
            }
            r.uncheckedHdrStaticInfo = null;
            r.hdrStaticMetadataState.set(HdrDisplayDiagnostics.StaticMetadataState.RESTARTED);
            LimeLog.warning("Decoder took the HDR metadata as a parameter, but its output format lacks it after " +
                    MediaCodecDecoderRenderer.HDR_STATIC_INFO_OUTPUTS + " frames; restarting it with the metadata");
            LimeLog.warning("HDR metadata mismatch: carried=" + formatHdrStaticInfo(carried));
            LimeLog.warning("HDR metadata expected: " + formatHdrStaticInfo(expected));
            r.codecRecoveryAttempts = 0;
            r.session.requestRestart("HDR metadata missing from the output");
        }
    }

    static boolean carriesHdrStaticInfo(ByteBuffer carried, byte[] expected) {
        if (carried == null || expected == null || expected.length != 25 || carried.remaining() < expected.length) {
            return false;
        }
        byte[] bytes = new byte[expected.length];
        carried.duplicate().get(bytes);
        return NightjarPolicyJni.videoCarriesHdrStaticInfo(bytes, expected);
    }

    static String formatHdrStaticInfo(ByteBuffer buf) {
        if (buf == null) {
            return "<missing>";
        }
        byte[] bytes = new byte[buf.remaining()];
        buf.duplicate().get(bytes);
        return formatHdrStaticInfo(bytes);
    }

    static String formatHdrStaticInfo(byte[] bytes) {
        if (bytes == null) {
            return "<null>";
        }
        if (bytes.length < 25) {
            return "len=" + bytes.length;
        }
        int id = bytes[0] & 0xff;
        int p0x = u16le(bytes, 1), p0y = u16le(bytes, 3);
        int p1x = u16le(bytes, 5), p1y = u16le(bytes, 7);
        int p2x = u16le(bytes, 9), p2y = u16le(bytes, 11);
        int wx = u16le(bytes, 13), wy = u16le(bytes, 15);
        int maxLum = u16le(bytes, 17);
        int minLum = u16le(bytes, 19);
        int maxCll = u16le(bytes, 21);
        int maxFall = u16le(bytes, 23);
        return String.format(java.util.Locale.US,
                "id=%d p=(%d,%d;%d,%d;%d,%d) w=(%d,%d) lum=[%d..%d] cll=%d fall=%d",
                id, p0x, p0y, p1x, p1y, p2x, p2y, wx, wy, minLum, maxLum, maxCll, maxFall);
    }

    private static int u16le(byte[] bytes, int offset) {
        return (bytes[offset] & 0xff) | ((bytes[offset + 1] & 0xff) << 8);
    }

    /**
     * Parses per-frame HDR10+ ST 2094-40 metadata on API 29+ direct-surface decoders and forwards
     * changes via {@link MediaCodec#PARAMETER_KEY_HDR10_PLUS_INFO} where supported (nightjar#272).
     * Decoders that refuse or ignore the runtime parameter keep decoding in-band bitstream metadata.
     */
    static void noteDirectHdr10Plus(MediaCodecDecoderRenderer r, ByteBuffer direct, byte[] data, int length) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || !r.directHdr10Plus ||
                r.vulkanRenderer != null || r.upscaler != null || r.packing != null || r.dolbyVisionActive) {
            return;
        }
        // Once the decoder proves it needs no parameter, only look for presence in the same scan.
        boolean confirmed = r.directHdr10PlusOutputConfirmed;
        byte[] previous = confirmed && !r.directHdr10PlusParamApplied
                ? Hdr10PlusSei.PRESENCE_ONLY : r.directHdr10PlusNoted;
        byte[] t35 = (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_AV1) != 0
                ? (direct != null ? Hdr10PlusSei.av1IfChanged(direct, length, previous, r.directHdr10PlusScratch)
                        : Hdr10PlusSei.av1IfChanged(data, length, previous, r.directHdr10PlusScratch))
                : (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H265) != 0
                ? (direct != null ? Hdr10PlusSei.hevcIfChanged(direct, length, previous, r.directHdr10PlusScratch)
                        : Hdr10PlusSei.hevcIfChanged(data, length, previous, r.directHdr10PlusScratch))
                : null;
        if (confirmed && r.directHdr10PlusPresent != (t35 != null)) {
            r.directHdr10PlusPresent = t35 != null;
        }
        if (t35 == r.directHdr10PlusNoted) {
            return;
        }
        if (t35 == null || previous == Hdr10PlusSei.PRESENCE_ONLY) {
            r.directHdr10PlusNoted = t35;
            return;
        }
        if (r.directHdr10PlusNoted == null) {
            LimeLog.info("Direct HDR10+ metadata in the stream (" + t35.length + " bytes)");
        }
        r.directHdr10PlusNoted = t35;
        if (r.directHdr10PlusParamRefused) {
            return;
        }
        MediaCodec decoder = r.videoDecoder;
        if (decoder == null || r.stopping ||
                r.codecRecoveryType.get() != MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE) {
            return;
        }
        Bundle params = new Bundle();
        params.putByteArray(MediaCodec.PARAMETER_KEY_HDR10_PLUS_INFO, t35);
        try {
            decoder.setParameters(params);
            if (!r.directHdr10PlusParamApplied) {
                LimeLog.info("Decoder applied direct HDR10+ metadata via PARAMETER_KEY_HDR10_PLUS_INFO (" + t35.length + " bytes)");
            }
            r.directHdr10PlusParamApplied = true;
        } catch (UnsupportedOperationException | IllegalStateException | IllegalArgumentException e) {
            r.directHdr10PlusParamRefused = true;
            LimeLog.warning("Decoder refused runtime HDR10+ parameter (" + e + "); keeping in-band bitstream metadata");
        }
    }

    /** Inspects the decoder's output format for {@link MediaFormat#KEY_HDR10_PLUS_INFO} on API 29+ (nightjar#272). */
    static void checkOutputHdr10Plus(MediaCodecDecoderRenderer r, MediaFormat format) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || format == null || r.dolbyVisionActive) {
            return;
        }
        ByteBuffer info = format.containsKey(MediaFormat.KEY_HDR10_PLUS_INFO)
                ? format.getByteBuffer(MediaFormat.KEY_HDR10_PLUS_INFO) : null;
        boolean present = info != null && info.hasRemaining();
        if (r.directHdr10PlusPresent != present) r.directHdr10PlusPresent = present;
        if (present && !r.directHdr10PlusOutputConfirmed) {
            LimeLog.info("Decoder output carries HDR10+ dynamic metadata (" + info.remaining() + " bytes)");
            r.directHdr10PlusOutputConfirmed = true;
        }
    }

    /** Whether a decoder's new format brings only the HDR10+ data of the next picture: size, colors and all else stay. */
    static boolean onlyHdr10PlusDiffers(MediaFormat last, MediaFormat next) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || last == null || next == null ||
                !next.containsKey(MediaFormat.KEY_HDR10_PLUS_INFO)) {
            return false;
        }
        for (String key : last.getKeys()) {
            if (!key.equals(MediaFormat.KEY_HDR10_PLUS_INFO) && !next.containsKey(key)) return false;
        }
        for (String key : next.getKeys()) {
            if (!key.equals(MediaFormat.KEY_HDR10_PLUS_INFO) && !sameValue(last, next, key)) return false;
        }
        return true;
    }

    @RequiresApi(Build.VERSION_CODES.Q)
    private static boolean sameValue(MediaFormat last, MediaFormat next, String key) {
        int type = next.getValueTypeForKey(key);
        if (!last.containsKey(key) || last.getValueTypeForKey(key) != type) return false;
        switch (type) {
            case MediaFormat.TYPE_NULL: return true;
            case MediaFormat.TYPE_STRING: return Objects.equals(last.getString(key), next.getString(key));
            case MediaFormat.TYPE_BYTE_BUFFER: return Objects.equals(last.getByteBuffer(key), next.getByteBuffer(key));
            default: return Objects.equals(last.getNumber(key), next.getNumber(key));
        }
    }

    /** Whether direct-surface MediaCodec output is actively carrying HDR10+ dynamic metadata (nightjar#272). */
    static boolean directPassesHdr10Plus(MediaCodecDecoderRenderer r) {
        if (r.vulkanRenderer != null || r.upscaler != null || r.packing != null ||
                r.dolbyVisionActive || (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0 ||
                !r.directHdr10Plus || !Boolean.TRUE.equals(r.currentHdrMode)) {
            return false;
        }
        return r.directHdr10PlusOutputConfirmed ? r.directHdr10PlusPresent :
                (r.directHdr10PlusNoted != null &&
                        (r.directHdr10PlusParamApplied || r.directHdr10PlusProfileSupported));
    }
}
