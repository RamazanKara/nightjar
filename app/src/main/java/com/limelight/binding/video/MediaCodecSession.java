package com.limelight.binding.video;

import java.io.IOException;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.atomic.AtomicBoolean;

import android.app.Activity;
import android.content.Context;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaFormat;
import android.os.Build;
import android.os.Bundle;
import android.os.SystemClock;
import android.view.Display;
import android.view.Surface;
import android.widget.Toast;

import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarPolicyJni;
import com.limelight.preferences.HdrFormatChoice;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.StreamMessages;

/**
 * Manages MediaCodec format creation, low-latency configuration and parameter
 * reassertion, decoder startup/teardown lifecycle, and runtime HDR static
 * metadata updates for {@link MediaCodecDecoderRenderer}.
 */
final class MediaCodecSession {
    /** How long the end of a stream waits for the renderer's last numbers; with its stop (2.5 s) well under Android's 5 s. */
    private static final long REPORT_WAIT_MS = 250;

    // How long stop() waits for the renderer thread before abandoning it (see stop()).
    private static final long RENDERER_JOIN_MS = 2000L;

    private final MediaCodecDecoderRenderer r;

    // Why the last setup() failed, for the stream dialog; null when it did not. The last codec
    // exception stays here too, because configure() is retried and only the final one matters.
    volatile DecoderSetupFailure setupFailure;
    private Throwable lastConfigureError;
    MediaFormat inputFormat;
    // Tuning keys of the configure attempt in progress, and those an earlier attempt asked for that it no longer has.
    volatile List<String> lowLatencyKeysApplied = new ArrayList<>();
    volatile List<String> lowLatencyKeysDropped = new ArrayList<>();
    volatile String lowLatencyKeysDecoder;
    boolean lowLatencyKeysExperimental;
    // User-supplied custom MediaFormat flags parsed from settings and applied before configure().
    volatile List<String> customDecoderFlagsApplied = new ArrayList<>();
    volatile List<String> customDecoderFlagsSkipped = new ArrayList<>();
    volatile List<String> customDecoderFlagsDropped = new ArrayList<>();
    private boolean customDecoderFlagsDroppedNoticeShown;
    // Whether the configured decoder is still to be recorded for the next streams once it ran well without vendor keys.
    final AtomicBoolean vendorKeyHangUnrecorded = new AtomicBoolean();
    volatile boolean frameRenderedListenerSet;
    // Follow the content rate for Game's frame rate vote (host frame times, scheduled or not).
    volatile boolean trackContentRate;
    // Why vendor low-latency keys were skipped for the configured decoder ("vulkan", "hang", "hevc_off", "av1_off", "setting", "override", "fallback", "none"), or null.
    volatile String vendorLowLatencyOffReason;
    // Whether the decoder being set up is asked for Android's own low-latency mode (prepareVendorLowLatency).
    boolean wantsAndroidLowLatency = true;
    private boolean vendorKeysRequestedOnTry;
    private boolean hevcLowLatencyAutoNoticeShown;
    private boolean vendorKeysHangNoticeShown;

    MediaCodecSession(MediaCodecDecoderRenderer renderer) {
        this.r = renderer;
    }

    static final class CodecTarget {
        String mimeType;
        MediaCodecInfo decoderInfo;
        int error;
    }

    // Asks for a restart with a larger input buffer, the way Moonlight V+ does
    // (qiin2333/moonlight-vplus, GPL-3.0), instead of ending the stream on the first frame that does
    // not fit. False when growing cannot help or the recovery attempts are used up; the caller then
    // fails the stream.
    boolean requestInputBufferGrowth(long requiredBytes, int capacity) {
        int grown = r.recovery.recoveryAttemptsLeft() ?
                NightjarPolicyJni.videoGrownInputSize(requiredBytes, capacity, r.requiredInputBufferSize) : 0;
        if (grown == 0) {
            return false;
        }
        LimeLog.warning("Growing decoder input buffer: " + capacity + " -> " + grown + " bytes (frame needs " +
                requiredBytes + ")");
        r.requiredInputBufferSize = grown;
        requestRestart("input buffer growth to " + grown + " bytes");
        return true;
    }

    // Keeps a grown input buffer through restarts and the configure fallbacks.
    static void applyRequiredInputSize(MediaFormat format, int requiredInputBufferSize) {
        if (requiredInputBufferSize <= 0) {
            return;
        }
        Integer current = CustomDecoderFlags.tryGetInteger(format, MediaFormat.KEY_MAX_INPUT_SIZE);
        int requested = current != null ? current : 0;
        format.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, Math.max(requested, requiredInputBufferSize));
    }

    int streamMaxInputSize() {
        int bitrateKbps = Math.max(r.prefs.bitrate, r.streamBitrateKbps);
        int fps = r.refreshRate > 0 ? r.refreshRate : r.prefs.fps;
        int width = r.adaptivePlayback ? Math.max(r.initialWidth, r.maxDecodeWidth) : r.initialWidth;
        int height = r.adaptivePlayback ? Math.max(r.initialHeight, r.maxDecodeHeight) : r.initialHeight;
        return NightjarPolicyJni.videoMaxInputSize(bitrateKbps, fps, width, height);
    }

    MediaFormat createBaseMediaFormat(String mimeType) {
        MediaFormat videoFormat = MediaFormat.createVideoFormat(mimeType, r.initialWidth, r.initialHeight);
        if (r.videoFormat == MoonBridge.VIDEO_FORMAT_H264_HIGH8_444) {
            videoFormat.setInteger(MediaFormat.KEY_PROFILE, MediaCodecInfo.CodecProfileLevel.AVCProfileHigh444);
        } else if (r.videoFormat == MoonBridge.VIDEO_FORMAT_H265_REXT8_444) {
            videoFormat.setInteger(MediaFormat.KEY_PROFILE, MediaCodecInfo.CodecProfileLevel.HEVCProfileMain444);
        } else if (HdrFormatPolicy.MIME_DOLBY_VISION.equals(mimeType)) {
            boolean av1 = (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_AV1) != 0;
            int dvProfile = av1 ?
                    MediaCodecInfo.CodecProfileLevel.DolbyVisionProfileDvav110 :
                    MediaCodecInfo.CodecProfileLevel.DolbyVisionProfileDvheSt;
            videoFormat.setInteger(MediaFormat.KEY_PROFILE, dvProfile);
            // Match Dolby's Media3 MediaCodecVideoRenderer, AOSP MediaCodec::extractCSD (stops at
            // the first missing csd-N), AndroidX Media3 (#2830, #3153), and Nightjar's working
            // HEVC Profile 8.1 path: omit KEY_LEVEL and synthetic csd-0/csd-2 for AV1 Dolby
            // Vision Profile 10 (nightjar#249) — Sequence Header and RPU OBUs arrive in-band.
        } else if (shouldRequestHdr10PlusProfile(mimeType)) {
            videoFormat.setInteger(MediaFormat.KEY_PROFILE, hdr10PlusProfileForMime(mimeType));
        }

        // Avoid setting KEY_FRAME_RATE on Lollipop and earlier to reduce compatibility risk
        videoFormat.setInteger(MediaFormat.KEY_FRAME_RATE, r.refreshRate);

        int maxInputSize = streamMaxInputSize();
        if (maxInputSize > 0) {
            videoFormat.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, maxInputSize);
        }

        // Populate keys for adaptive playback. The maximum starts at the stream size, or the size
        // covering a fold or turn (setCoveringSize), and grows when a mid-stream reconfigure asks for more.
        if (r.adaptivePlayback) {
            videoFormat.setInteger(MediaFormat.KEY_MAX_WIDTH, r.maxDecodeWidth);
            videoFormat.setInteger(MediaFormat.KEY_MAX_HEIGHT, r.maxDecodeHeight);
        }

        // Android 7.0 adds color options to the MediaFormat
        FullRangePolicy.applyBaseColor(videoFormat, r.getPreferredColorRange(), r.getPreferredColorSpace(),
                r.codecSelector.assumesHdr());

        return videoFormat;
    }

    static int hdr10PlusProfileForMime(String mimeType) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
            return 0;
        }
        if ("video/hevc".equals(mimeType)) {
            return MediaCodecInfo.CodecProfileLevel.HEVCProfileMain10HDR10Plus;
        }
        if ("video/av01".equals(mimeType)) {
            return MediaCodecInfo.CodecProfileLevel.AV1ProfileMain10HDR10Plus;
        }
        return 0;
    }

    static boolean isHdr10PlusProfile(MediaFormat format) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || format == null) {
            return false;
        }
        Integer profile = CustomDecoderFlags.tryGetInteger(format, MediaFormat.KEY_PROFILE);
        return profile != null && (profile == MediaCodecInfo.CodecProfileLevel.HEVCProfileMain10HDR10Plus ||
                profile == MediaCodecInfo.CodecProfileLevel.AV1ProfileMain10HDR10Plus);
    }

    private boolean shouldRequestHdr10PlusProfile(String mimeType) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || r.hdr10PlusProfileRefused ||
                r.packing != null || r.codecSelector.sdr10 || Boolean.FALSE.equals(r.currentHdrMode) ||
                (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_10BIT) == 0 ||
                (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_YUV444) != 0 ||
                (r.prefs != null && r.prefs.hdrFormat == HdrFormatChoice.HDR10)) {
            return false;
        }
        int profile = hdr10PlusProfileForMime(mimeType);
        if (profile == 0) {
            return false;
        }
        if (!HdrFormatPolicy.passesHdr10Plus(r.displayHdrTypes(), r.getStreamTransfer())) {
            return false;
        }
        return DecoderSelection.supportsProfile(r.decoderFor(r.videoFormat), mimeType, profile);
    }

    /** The decoder's own output reaches a screen that takes HDR10+. 0 for Dolby Vision's own mime type. */
    private boolean directHdr10Plus(String mimeType) {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q &&
                r.vulkanRenderer == null && r.upscaler == null && r.packing == null &&
                hdr10PlusProfileForMime(mimeType) != 0 &&
                (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_10BIT) != 0 &&
                (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_YUV444) == 0 &&
                !r.codecSelector.sdr10 &&
                (r.prefs == null || r.prefs.hdrFormat != HdrFormatChoice.HDR10) &&
                HdrFormatPolicy.passesHdr10Plus(r.displayHdrTypes(), r.getStreamTransfer());
    }

    /**
     * Newer Snapdragon decoders drop each picture's HDR10+ data once the output fence and decode-order output are both
     * on, however the data came in. Without the fence it arrives, but a picture takes longer: measured on one such chip,
     * 13.4 instead of 6.3 ms at 1080p120, 16 instead of 6.5 ms at 60 fps. That is felt more than the data is seen, so
     * the fence goes only for "HDR10+ (adds delay)", where a PC that sends HDR10+ meets a screen that shows it.
     */
    void keepHdr10PlusData(MediaFormat format, String mimeType) {
        if (r.prefs != null && r.prefs.hdrFormat == HdrFormatChoice.HDR10_PLUS &&
                r.codecSelector.hostSendsHdr10Plus && !r.wantVulkan && !Boolean.FALSE.equals(r.currentHdrMode) &&
                directHdr10Plus(mimeType)) {
            VendorLowLatencyKeys.dropOutputFence(format);
        }
    }

    private boolean owns(MediaCodec codec) {
        return codec != null && !r.stopping && codec == r.videoDecoder;
    }

    boolean configureAndStartDecoder(MediaFormat format) {
        // Cleanup can abandon a vendor call after the bounded join. Keep its identity stable,
        // and never continue setup on an abandoned codec (or on its replacement).
        MediaCodec codec = r.videoDecoder;
        if (!owns(codec)) return false;
        applyRequiredInputSize(format, Math.max(streamMaxInputSize(), r.requiredInputBufferSize));
        // A stream handed back from Vulkan draws on the standard renderer from here
        if (!r.vulkanHelper.handOverFromVulkan() || !owns(codec)) {
            return false;
        }
        boolean configureHdr = false;
        // Set HDR metadata if present
        if (r.packing != null) {
            Packed444.sampleDataFormat(format);
            if (r.upscaler == null || r.upscaler.getInputSurface() == null ||
                    r.upscalingPolicy.getReason() != UpscalingPolicy.Reason.NONE) {
                throw new IllegalStateException("Packed full-chroma reconstruction is unavailable");
            }
        } else {
            configureHdr = r.currentHdrMode != null ? r.currentHdrMode : r.codecSelector.assumesHdr();
            if (r.upscaler != null) {
                if (configureHdr != r.upscaler.drawsPqWarp()) r.upscalingPolicy.fail(UpscalingPolicy.Reason.HDR);
                if (r.upscalingPolicy.getReason() != UpscalingPolicy.Reason.NONE) r.vulkanHelper.closeUpscaler();
            }
            MediaCodecHdrControl.applyConfigureColor(format, configureHdr, r.getPreferredColorSpace(),
                    r.upscaler == null ? r.currentHdrMetadata : null, r.getStreamTransfer());
        }

        LimeLog.info("Configuring with format: " + format);

        if (r.wantVulkan && r.vulkanRenderer == null) {
            VulkanRendererBridge created = r.vulkanHelper.createVulkanRenderer();
            r.reconfigure.publishVulkanRenderer(created);
            if (r.vulkanRenderer != null) {
                if (r.fullRangeVulkanPending) {
                    r.fullRangeVulkanPending = false;
                    r.fullRangeVulkanActive = true;
                    String decoderName = codec.getName();
                    boolean mediaTek = MediaCodecHelper.isMediaTekDecoder(decoderName);
                    r.vulkanHelper.notifyFullRange(mediaTek
                            ? R.string.full_range_vulkan_switched_mediatek
                            : R.string.full_range_vulkan_switched);
                }
                // Vulkan paces its own frames; stop any Choreographer thread started before a mid-stream switch.
                r.vsyncPacer.quitChoreographerThread();
                r.colorLut.applyToActivePresenter();
                r.magnifier.onPresenterReady();
            } else {
                r.wantVulkan = false;
                String detail = VulkanRendererBridge.getLastError();
                if (r.vulkanHelper.frameWarp) r.vulkanHelper.declineFrameWarp(R.string.frame_warp_reason_renderer);
                r.vulkanHelper.declineFrameGeneration(R.string.frame_warp_reason_renderer);
                // Frame Warp chooses Vulkan unasked; only a user who asked for it hears it is unused.
                if (r.prefs.vulkanRender) {
                    r.vulkanHelper.notifyVulkanUnused(r.context.getString(R.string.vulkan_reason_start) +
                            (detail == null || detail.isEmpty() ? "" : " (" + detail + ")"));
                }
                // The stream was switched for full color range: it stays on direct output after all.
                if (r.fullRangeVulkanPending || r.fullRangeFallbackAttempted) {
                    r.fullRangeVulkanPending = false;
                    r.fullRangeVulkanActive = false;
                    r.vulkanHelper.notifyFullRange(R.string.full_range_vulkan_unavailable);
                }
                r.colorLut.onPresenterHandedBackToDirect();
                r.magnifier.onPresenterHandedBackToDirect();
            }
        }
        Surface surface = r.vulkanRenderer != null ? r.vulkanRenderer.getDecoderSurface() :
                r.upscaler == null ? r.renderTarget : r.upscaler.getInputSurface();
        // Register MediaCodec.Callback BEFORE configure()/start() when async mode is active.
        if (!owns(codec)) return false;
        r.asyncMode.registerCallback(codec);
        if (!owns(codec)) return false;
        String mimeType = format.getString(MediaFormat.KEY_MIME);
        boolean dolbyVision = HdrFormatPolicy.MIME_DOLBY_VISION.equals(mimeType);
        try {
            codec.configure(format, surface, null, 0);
        } catch (IllegalArgumentException e) {
            // Recovery reads IllegalArgumentException as an invalid surface and quietly stops the
            // stream. A decoder refusing the grown input buffer must go through reset and
            // recreation instead, and fail loudly if nothing takes it (as in Moonlight V+).
            if (r.requiredInputBufferSize > 0 && !r.stopping && surface != null && surface.isValid()) {
                throw new IllegalStateException("Decoder rejected input buffer size " + r.requiredInputBufferSize, e);
            }
            throw e;
        }
        if (!owns(codec)) return false;
        codec.setVideoScalingMode(MediaCodec.VIDEO_SCALING_MODE_SCALE_TO_FIT);
        if (!owns(codec)) return false;
        // Set dolbyVisionActive BEFORE start() so an immediate async MediaCodec.Callback.onError
        // triggers dvRuntimeFallback cleanly instead of retrying the broken DV decoder (nightjar#249).
        r.dolbyVisionActive = dolbyVision;
        if (r.packing == null) {
            MediaCodecHdrControl.noteConfiguredHdrStaticInfo(r, configureHdr, r.currentHdrMetadata);
        }
        try {
            codec.start();
        } catch (RuntimeException e) {
            r.dolbyVisionActive = false;
            r.hdrStaticMetadataState.compareAndSet(HdrDisplayDiagnostics.StaticMetadataState.CONFIGURED,
                    HdrDisplayDiagnostics.StaticMetadataState.ABSENT);
            throw e;
        }

        if (!owns(codec)) return false;
        r.configuredFormat = format;
        int hdr10PlusProfile = hdr10PlusProfileForMime(mimeType);
        boolean directHdr10Plus = directHdr10Plus(mimeType);
        if (directHdr10Plus && VendorLowLatencyKeys.asksForFenceInDecodeOrder(format) &&
                MediaCodecHelper.losesHdr10PlusWithFence(r.decoderFor(r.videoFormat).getName())) {
            LimeLog.info("HDR10+ is left out, the stream is HDR10: this decoder needs longer for HDR10+");
            directHdr10Plus = false;
        }
        r.vulkanHelper.noteHdr10PlusSeen();
        r.directHdr10Plus = directHdr10Plus;
        r.directHdr10PlusProfileSupported = directHdr10Plus &&
                DecoderSelection.supportsProfile(r.decoderFor(r.videoFormat), mimeType, hdr10PlusProfile);
        r.directHdr10PlusNoted = null;
        r.directHdr10PlusParamApplied = false;
        r.directHdr10PlusParamRefused = false;
        r.directHdr10PlusOutputConfirmed = false;
        r.reconfigure.publishReconfigureLimits();

        // After reconfiguration, we must resubmit CSD buffers
        r.decodeLoop.clearCsdOnConfigure();
        r.compositorWatch.resetWindow();
        r.nanoPacer.reset();
        r.framePresenter.resetFullRangeDeferral();

        try {
            setFrameRenderedListener(codec);
        } catch (IllegalStateException e) {
            LimeLog.warning("Frame rendered listener unavailable: " + e);
        }

        if (!owns(codec)) return false;
        reassertLowLatencyParameters(codec, format);
        if (!owns(codec)) return false;

        // Vendor parameters are applied at start; echoed or declared values confirm acceptance.
        // These only describe the decoder; a failure here must not count as a rejected configure.
        try {
            MediaFormat configuredInput = codec.getInputFormat();
            if (!owns(codec)) return false;
            inputFormat = configuredInput;
            LimeLog.info("Input format: " + inputFormat);
            r.telemetry.updateDecoderDiagnostics();
        } catch (RuntimeException e) {
            LimeLog.warning("Decoder diagnostics unavailable: " + e);
            r.telemetry.decoderDiagnostics = "";
        }
        return owns(codec);
    }

    // Some decoders only honour low-latency settings sent after start, so send them again at runtime.
    private void reassertLowLatencyParameters(MediaCodec codec, MediaFormat format) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            return;
        }
        Bundle params = new Bundle();
        Integer lowLatency = CustomDecoderFlags.tryGetInteger(format, MediaFormat.KEY_LOW_LATENCY);
        if (lowLatency != null) {
            params.putInt(MediaCodec.PARAMETER_KEY_LOW_LATENCY, lowLatency);
        }
        List<String> vendorParams = MediaCodecHelper.getIntegerVendorParameters(codec.getName());
        if (vendorParams != null) {
            for (String key : vendorParams) {
                if (format.containsKey(key)) {
                    CustomDecoderFlags.copyScalarToBundle(params, key, format, key);
                }
            }
        }
        if (params.isEmpty() || !owns(codec)) {
            return;
        }
        try {
            codec.setParameters(params);
        } catch (Exception e) {
            LimeLog.warning("Decoder rejected runtime low-latency parameters: " + e);
        }
    }

    private void noteConfigureError(MediaCodecInfo decoder, MediaFormat format, Exception e) {
        LimeLog.severe("Decoder configure failed: " + e.getClass().getSimpleName() + ": " + e.getMessage());
        lastConfigureError = e;
        LimeLog.warning("Decoder " + decoder.getName() + " rejected " + format + ": " + DecoderSetupFailure.describe(e));
    }

    boolean tryConfigureDecoder(MediaCodecInfo selectedDecoderInfo, MediaFormat format, boolean throwOnCodecError) {
        boolean configured = false;
        MediaCodec codec = null;
        try {
            if (r.stopping) return false;
            if (r.decoderAbandoned) {
                // The abandoned instance was dropped in cleanup and is never reused; this
                // configure always creates a fresh one below.
                LimeLog.warning("Configuring a fresh decoder after the previous one was abandoned unreleased");
                r.decoderAbandoned = false;
            }
            codec = MediaCodec.createByCodecName(selectedDecoderInfo.getName());
            if (!r.recovery.publishDecoder(codec)) return false;
            if (!configureAndStartDecoder(format)) {
                return false;
            }
            LimeLog.info("Using codec " + selectedDecoderInfo.getName() + " for hardware decoding " + format.getString(MediaFormat.KEY_MIME));
            r.activeDecoderName = selectedDecoderInfo.getName();
            r.framePresenter.cadenceGuard.resetDisplayCallbacks();
            r.debt.watchDisplay(PacingCadenceGuard.watchesDisplayQueue(r.activeDecoderName, false));
            startLowLatencyRepairs(format, r.activeDecoderName);
            configured = true;
            // Only now, with this try complete (a later step failing would clear the limits again):
            // a turn or fold the UI could not ask for during a rebuild is asked for.
            if (r.reconfigure.endRebuild()) r.notifyReconfigureLimits();
        } catch (IllegalArgumentException e) {
            noteConfigureError(selectedDecoderInfo, format, e);
            if (throwOnCodecError) {
                throw e;
            }
        } catch (IllegalStateException e) {
            noteConfigureError(selectedDecoderInfo, format, e);
            if (throwOnCodecError) {
                throw e;
            }
        } catch (IOException e) {
            noteConfigureError(selectedDecoderInfo, format, e);
            if (throwOnCodecError) {
                // An IllegalStateException, as codec errors are: codec recovery reports it as a crash.
                throw new IllegalStateException(e);
            }
        } finally {
            if (!configured && owns(codec)) {
                r.dolbyVisionActive = false;
                r.directHdr10Plus = false;
                r.directHdr10PlusProfileSupported = false;
                r.reconfigure.reconfigureLimits = null;
                r.videoDecoder = null;
                codec.release();
            }
        }
        return configured;
    }

    static boolean lowLatencyOptions(MediaFormat format, MediaCodecInfo decoder, int tryNumber,
                                     PreferenceConfiguration prefs, boolean vendorLowLatency) {
        return lowLatencyOptions(format, decoder, tryNumber, prefs, true, vendorLowLatency);
    }

    static boolean lowLatencyOptions(MediaFormat format, MediaCodecInfo decoder, int tryNumber,
                                     PreferenceConfiguration prefs, boolean androidLowLatency, boolean vendorLowLatency) {
        int hevcLowLatencyMode = prefs != null ? prefs.hevcLowLatency() : PreferenceConfiguration.HEVC_LOW_LATENCY_AUTO;
        int mtkLowLatencyMode = prefs != null ? prefs.mtkLowLatencyMode : PreferenceConfiguration.MTK_LOW_LATENCY_AUTO;
        return MediaCodecHelper.setDecoderLowLatencyOptions(format, decoder, tryNumber,
                androidLowLatency && !MediaCodecHelper.hasLowLatencyCorruptingDecoder(),
                vendorLowLatency, true, hevcLowLatencyMode, mtkLowLatencyMode);
    }

    private List<String> vendorAddedKeys(List<String> triedKeys, String mimeType, MediaCodecInfo decoder, int tryNumber,
                                         List<String> vendorParams) {
        int hevcLowLatencyMode = r.prefs != null ? r.prefs.hevcLowLatency() : PreferenceConfiguration.HEVC_LOW_LATENCY_AUTO;
        int mtkLowLatencyMode = r.prefs != null ? r.prefs.mtkLowLatencyMode : PreferenceConfiguration.MTK_LOW_LATENCY_AUTO;
        return MediaCodecHelper.vendorAddedKeys(triedKeys, createBaseMediaFormat(mimeType), decoder, tryNumber,
                !MediaCodecHelper.hasLowLatencyCorruptingDecoder(), true,
                hevcLowLatencyMode, mtkLowLatencyMode, vendorParams);
    }

    // The keys this decoder hung with, in this stream or an earlier one, that this setup would still send; or null.
    private MediaCodecDecoderRenderer.HungKeys dropsKeysAfterHang(String decoderName, String mimeType,
                                                                  boolean vendorLowLatency, boolean ignoreEarlierStreams) {
        String key = VendorKeyHangs.key(decoderName, mimeType);
        MediaCodecDecoderRenderer.HungKeys hung = r.hungKeys.get(key);
        if (hung == null && !ignoreEarlierStreams) {
            List<String> earlier = VendorKeyHangs.recorded(r.context, key);
            if (earlier != null) hung = new MediaCodecDecoderRenderer.HungKeys(earlier, true);
        }
        if (hung == null || !vendorLowLatency && !hung.withAndroidFlag()) return null;
        r.hungKeys.put(key, hung);
        LimeLog.warning("Decoder " + decoderName + " gets no " + hung.kind() + ": it hung with them" +
                (hung.earlierStream ? " in an earlier stream" : "") + " (" + MediaCodecTelemetry.describeKeys(hung.keys) + ")" +
                (hung.earlierStream ? "; a system update tries them again" : ""));
        return hung;
    }

    MediaCodecDecoderRenderer.HungKeys hungKeysOfConfigured() {
        String decoder = lowLatencyKeysDecoder;
        return decoder == null ? null : r.hungKeys.get(decoder);
    }

    // Judged by the flag this decoder got: a retry after a rejected configure has none, whatever the setting.
    private void startLowLatencyRepairs(MediaFormat format, String decoderName) {
        if (!MediaCodecHelper.asksForAndroidLowLatency(format) || !MediaCodecHelper.corruptsInLowLatency(decoderName)) {
            r.keyframeSafetyNet = null;
            r.inputSpacer = null;
            return;
        }
        if (r.repairCounts == null) r.repairCounts = new KeyframeSafetyNet.Counts();
        r.keyframeSafetyNet = new KeyframeSafetyNet(r.repairCounts);
        r.inputSpacer = new InputSpacer();
        LimeLog.info("Decoder " + decoderName + " in Android low latency: keyframes on a decode latency climb," +
                " on a calm picture and at least every " + KeyframeSafetyNet.LIMIT_MS / 1000 + " s, frames spaced");
    }

    CodecTarget resolveCodecTarget() {
        CodecTarget target = new CodecTarget();
        if ((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H264) != 0) {
            target.mimeType = "video/avc";
            target.decoderInfo = r.avcDecoder;
            if (r.avcDecoder == null) {
                LimeLog.severe("No available AVC decoder!");
                setupFailure = new DecoderSetupFailure(DecoderSetupFailure.Kind.NO_DECODER, null, target.mimeType,
                        r.initialWidth, r.initialHeight, r.refreshRate, null);
                target.error = -1;
                return target;
            }
            if (r.initialWidth > 4096 || r.initialHeight > 4096) {
                LimeLog.severe("> 4K streaming only supported on HEVC");
                target.error = -1;
                return target;
            }
            // These fixups only apply to H264 decoders
            r.decodeLoop.needsSpsBitstreamFixup = r.videoFormat == MoonBridge.VIDEO_FORMAT_H264 &&
                    MediaCodecHelper.decoderNeedsSpsBitstreamRestrictions(target.decoderInfo.getName());
            r.decodeLoop.needsBaselineSpsHack = r.videoFormat == MoonBridge.VIDEO_FORMAT_H264 &&
                    MediaCodecHelper.decoderNeedsBaselineSpsHack(target.decoderInfo.getName());
            r.decodeLoop.constrainedHighProfile = r.videoFormat == MoonBridge.VIDEO_FORMAT_H264 &&
                    MediaCodecHelper.decoderNeedsConstrainedHighProfile(target.decoderInfo.getName());
            r.decodeLoop.isExynos4 = MediaCodecHelper.isExynos4Device();
            if (r.decodeLoop.needsSpsBitstreamFixup) {
                LimeLog.info("Decoder " + target.decoderInfo.getName() + " needs SPS bitstream restrictions fixup");
            }
            if (r.decodeLoop.needsBaselineSpsHack) {
                LimeLog.info("Decoder " + target.decoderInfo.getName() + " needs baseline SPS hack");
            }
            if (r.decodeLoop.constrainedHighProfile) {
                LimeLog.info("Decoder " + target.decoderInfo.getName() + " needs constrained high profile");
            }
            if (r.decodeLoop.isExynos4) {
                LimeLog.info("Decoder " + target.decoderInfo.getName() + " is on Exynos 4");
            }
            r.refFrameInvalidationActive = r.codecSelector.refFrameInvalidationAvc;
        } else if ((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H265) != 0) {
            target.mimeType = "video/hevc";
            target.decoderInfo = r.decoderFor(r.videoFormat);
            MediaCodecInfo dolbyVisionInfo = r.codecSelector.dolbyVisionDecoderForStream();
            if (dolbyVisionInfo != null) {
                // Profile 8 is HEVC Main10 with RPUs: the HEVC decoder takes the same stream.
                target.mimeType = HdrFormatPolicy.MIME_DOLBY_VISION;
                target.decoderInfo = dolbyVisionInfo;
            }
            if (target.decoderInfo == null) {
                LimeLog.severe("No available HEVC decoder!");
                setupFailure = new DecoderSetupFailure(DecoderSetupFailure.Kind.NO_DECODER, null, target.mimeType,
                        r.initialWidth, r.initialHeight, r.refreshRate, null);
                target.error = -2;
                return target;
            }
            r.refFrameInvalidationActive = !r.codecSelector.dolbyVisionTookHevcRfi &&
                    (r.codecSelector.tenBitSdr(r.videoFormat) ? r.refFrameInvalidationHevc10 : r.refFrameInvalidationHevc);
        } else if ((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_AV1) != 0) {
            target.mimeType = "video/av01";
            target.decoderInfo = r.decoderFor(r.videoFormat);
            MediaCodecInfo dolbyVisionInfo = r.codecSelector.dolbyVisionDecoderForStream();
            if (dolbyVisionInfo != null) {
                // Profile 10 is AV1 Main10 with RPU metadata OBUs: the AV1 decoder takes the same stream.
                target.mimeType = HdrFormatPolicy.MIME_DOLBY_VISION;
                target.decoderInfo = dolbyVisionInfo;
            }
            if (target.decoderInfo == null) {
                LimeLog.severe("No available AV1 decoder!");
                setupFailure = new DecoderSetupFailure(DecoderSetupFailure.Kind.NO_DECODER, null, target.mimeType,
                        r.initialWidth, r.initialHeight, r.refreshRate, null);
                target.error = -2;
                return target;
            }
            r.refFrameInvalidationActive = !r.codecSelector.dolbyVisionTookAv1Rfi &&
                    (r.codecSelector.tenBitSdr(r.videoFormat) ? r.refFrameInvalidationAv110 : r.codecSelector.refFrameInvalidationAv1);
        } else {
            LimeLog.severe("Unknown format");
            target.error = -3;
            return target;
        }
        r.dolbyVisionActive = false;
        r.decodeLoop.dolbyVisionPaddingLogged = false;
        r.vividSeiDropDecoder = HdrBitstream.dropsVivid(target.decoderInfo.getName(), r.videoFormat) ?
                target.decoderInfo.getName() : null;
        r.decodeLoop.vividSeiDropLogged = false;
        r.adaptivePlayback = MediaCodecHelper.decoderSupportsAdaptivePlayback(target.decoderInfo, target.mimeType);
        r.decodeLoop.fusedIdrFrame = MediaCodecHelper.decoderSupportsFusedIdrFrame(target.decoderInfo, target.mimeType);
        return target;
    }

    boolean applyCoveringMax(MediaCodecInfo selectedDecoderInfo, String mimeType, int[] coveringSize) {
        MediaCodecInfo.VideoCapabilities caps = null;
        try {
            caps = selectedDecoderInfo.getCapabilitiesForType(mimeType).getVideoCapabilities();
        } catch (RuntimeException e) {
            LimeLog.warning("Cannot read decoder sizes for a covering maximum: " + e);
        }
        int[] max = MediaCodecReconfigure.upFrontMax(r.initialWidth, r.initialHeight, coveringSize, caps,
                (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_H264) != 0);
        if (max[0] > r.maxDecodeWidth || max[1] > r.maxDecodeHeight) {
            r.maxDecodeWidth = Math.max(r.maxDecodeWidth, max[0]);
            r.maxDecodeHeight = Math.max(r.maxDecodeHeight, max[1]);
            LimeLog.info("Decoder configured for sizes up to " + r.maxDecodeWidth + "x" + r.maxDecodeHeight +
                    " for a fold or turn (stream " + r.initialWidth + "x" + r.initialHeight + ")");
            return true;
        }
        return false;
    }

    /** Whether the stream is AV1, also where a Dolby Vision decoder (profile 10) takes it under its own MIME type. */
    boolean streamsAv1() {
        return (r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_AV1) != 0;
    }

    boolean prepareVendorLowLatency(MediaCodecInfo selectedDecoderInfo, String mimeType) {
        boolean vendorLowLatency = MediaCodecHelper.usesVendorLowLatency(true,
                selectedDecoderInfo.getName(), r.wantVulkan);
        vendorLowLatencyOffReason = null;
        vendorKeysRequestedOnTry = false;
        if (!vendorLowLatency) {
            vendorLowLatencyOffReason = "vulkan";
            LimeLog.info("Decoder " + selectedDecoderInfo.getName() +
                    " gets no vendor low-latency keys: the Vulkan renderer draws its frames");
        }
        String decoderKey = VendorKeyHangs.key(selectedDecoderInfo.getName(), mimeType);
        if (!decoderKey.equals(lowLatencyKeysDecoder)) {
            vendorKeyHangUnrecorded.set(false);
            r.framesOutAtHangReset = -1;
        }
        lowLatencyKeysDecoder = decoderKey;
        int av1LowLatencyMode = r.prefs != null ? r.prefs.av1LowLatencyMode : PreferenceConfiguration.AV1_LOW_LATENCY_AUTO;
        boolean av1 = streamsAv1();
        wantsAndroidLowLatency = !av1 || av1LowLatencyMode != PreferenceConfiguration.AV1_LOW_LATENCY_OFF;
        if (!wantsAndroidLowLatency) {
            vendorLowLatencyOffReason = "av1_off";
            LimeLog.info("Decoder " + selectedDecoderInfo.getName() + " gets no low-latency keys: AV1 low-latency flags are off");
            return false;
        }
        MediaCodecDecoderRenderer.HungKeys hung = dropsKeysAfterHang(selectedDecoderInfo.getName(), mimeType, vendorLowLatency,
                av1 && av1LowLatencyMode == PreferenceConfiguration.AV1_LOW_LATENCY_ON);
        if (hung != null) {
            wantsAndroidLowLatency = !hung.withAndroidFlag();
            vendorLowLatency = false;
            vendorLowLatencyOffReason = "hang";
        } else if (vendorLowLatency) {
            int hevcLowLatencyMode = r.prefs != null ? r.prefs.hevcLowLatency() : PreferenceConfiguration.HEVC_LOW_LATENCY_AUTO;
            if (MediaCodecLowLatencyOptions.omitsHevcLowLatencyFlags(mimeType, selectedDecoderInfo.getName(), hevcLowLatencyMode)) {
                vendorLowLatencyOffReason = "hevc_off";
            } else if (MediaCodecHelper.isMediaTekDecoder(selectedDecoderInfo.getName())) {
                String mtkOverride = MediaCodecHelper.debugProperty("mtk_preset");
                if ("off".equals(mtkOverride)) {
                    vendorLowLatencyOffReason = "override";
                } else if (mtkOverride.isEmpty() && r.prefs != null
                        && r.prefs.mtkLowLatencyMode == PreferenceConfiguration.MTK_LOW_LATENCY_OFF) {
                    vendorLowLatencyOffReason = "setting";
                }
            }
        }
        return vendorLowLatency;
    }

    CustomDecoderFlags prepareCustomDecoderFlags() {
        String raw = r.prefs != null ? r.prefs.customDecoderFlags : null;
        CustomDecoderFlags flags = CustomDecoderFlags.parse(raw);
        customDecoderFlagsApplied = new ArrayList<>();
        customDecoderFlagsDropped = new ArrayList<>();
        customDecoderFlagsSkipped = new ArrayList<>(flags.invalidLabels());
        if (flags.hasEntries()) {
            LimeLog.info("Custom decoder flags configured: " + flags.describeEntries());
        }
        if (flags.hasInvalid()) {
            LimeLog.warning("Custom decoder flags skipped (invalid): " + flags.describeInvalid());
        }
        return flags;
    }

    void recordCustomFlagsAttempt(CustomDecoderFlags flags, CustomDecoderFlags.ApplyResult result, boolean dropped) {
        List<String> skipped = new ArrayList<>(flags.invalidLabels());
        if (result != null && result.hasSkipped()) {
            skipped.addAll(result.skipped);
        }
        customDecoderFlagsSkipped = skipped;
        if (dropped) {
            customDecoderFlagsApplied = new ArrayList<>();
            customDecoderFlagsDropped = new ArrayList<>(flags.entryLabels());
        } else {
            customDecoderFlagsApplied = result != null ? new ArrayList<>(result.applied) : new ArrayList<>();
            customDecoderFlagsDropped = new ArrayList<>();
        }
    }

    List<String> recordTryKeys(MediaFormat mediaFormat, MediaCodecInfo selectedDecoderInfo, String mimeType,
                               int tryNumber, boolean vendorLowLatency, List<String> firstTryKeys) {
        return recordTryKeys(mediaFormat, selectedDecoderInfo, mimeType, tryNumber, vendorLowLatency,
                firstTryKeys, CustomDecoderFlags.empty());
    }

    List<String> recordTryKeys(MediaFormat mediaFormat, MediaCodecInfo selectedDecoderInfo, String mimeType,
                               int tryNumber, boolean vendorLowLatency, List<String> firstTryKeys,
                               CustomDecoderFlags activeCustomFlags) {
        List<String> vendorParams = MediaCodecHelper.getIntegerVendorParameters(selectedDecoderInfo.getName());
        List<String> triedKeys = MediaCodecHelper.requestedTuningKeys(mediaFormat, vendorParams);
        if (firstTryKeys == null) {
            firstTryKeys = triedKeys;
        }
        lowLatencyKeysDropped = MediaCodecHelper.droppedTuningKeys(firstTryKeys, triedKeys);
        lowLatencyKeysApplied = triedKeys;
        List<String> vendorAdded = vendorLowLatency ?
                vendorAddedKeys(triedKeys, mimeType, selectedDecoderInfo, tryNumber, vendorParams) : new ArrayList<>();
        if (activeCustomFlags != null && activeCustomFlags.hasEntries() && !vendorAdded.isEmpty()) {
            java.util.Set<String> customKeys = activeCustomFlags.keys();
            vendorAdded.removeIf(entry -> {
                int eq = entry.indexOf('=');
                return eq > 0 && customKeys.contains(entry.substring(0, eq));
            });
        }
        r.lowLatencyKeysVendor = vendorAdded;
        if (!r.lowLatencyKeysVendor.isEmpty()) {
            vendorKeysRequestedOnTry = true;
        }
        return firstTryKeys;
    }

    void onConfigureTrySucceeded(MediaCodecInfo selectedDecoderInfo, String mimeType, MediaFormat mediaFormat,
                                 int tryNumber, boolean retryWithoutUpscaling, boolean dolbyVision) {
        boolean androidLowLatency = MediaCodecHelper.asksForAndroidLowLatency(mediaFormat);
        // How many outputs this decoder can spare. Whether a second one waits is up to Bunches.
        r.outputBufferQueueLimit = DecoderQueuePolicy.outputLimit(selectedDecoderInfo.getName(),
                androidLowLatency && MediaCodecHelper.decoderSupportsAndroidRLowLatency(selectedDecoderInfo, mimeType),
                false, tryNumber != 0 || r.codecRecoveryAttempts != 0);
        r.configuredOutputBufferQueueLimit = r.outputBufferQueueLimit;
        if (retryWithoutUpscaling) {
            r.upscalingPolicy.fail(UpscalingPolicy.Reason.GPU_ERROR);
            r.vulkanHelper.notifyUpscalingFallback();
        }
        if (vendorLowLatencyOffReason == null && r.lowLatencyKeysVendor.isEmpty()) {
            vendorLowLatencyOffReason = vendorKeysRequestedOnTry ? "fallback" : "none";
        }
        lowLatencyKeysExperimental = MediaCodecHelper.isExperimentalVendorDecoder(selectedDecoderInfo.getName());
        MediaCodecDecoderRenderer.HungKeys hung = hungKeysOfConfigured();
        LimeLog.info("Decoder " + selectedDecoderInfo.getName() +
                (lowLatencyKeysExperimental ? " (vendor keys not run on this hardware)" : "") +
                " tuning keys applied: " +
                MediaCodecTelemetry.describeKeys(lowLatencyKeysApplied) + "; dropped after rejected configures: " +
                MediaCodecTelemetry.describeKeys(lowLatencyKeysDropped) +
                (hung != null ? "; dropped after a hang: " + MediaCodecTelemetry.describeKeys(hung.keys) : "") +
                (!customDecoderFlagsApplied.isEmpty() ? "; custom flags applied: " +
                        MediaCodecTelemetry.describeKeys(customDecoderFlagsApplied) : "") +
                (!customDecoderFlagsDropped.isEmpty() ? "; custom flags dropped after rejected configures: " +
                        MediaCodecTelemetry.describeKeys(customDecoderFlagsDropped) : "") +
                (!customDecoderFlagsSkipped.isEmpty() ? "; custom flags skipped: " +
                        MediaCodecTelemetry.describeKeys(customDecoderFlagsSkipped) : ""));
        r.dolbyVisionActive = dolbyVision;
        r.restartRecreates = MediaCodecHdrControl.restartRecreates(selectedDecoderInfo.getName(), lowLatencyKeysApplied);
        if (r.restartRecreates) {
            LimeLog.info("Decoder " + selectedDecoderInfo.getName() + " restarts as a new codec:" +
                    " stop() and configure() are not safe on it as it is set up");
        }
        if (!customDecoderFlagsDroppedNoticeShown && !customDecoderFlagsDropped.isEmpty()) {
            customDecoderFlagsDroppedNoticeShown = true;
            showNoticeOnce(R.string.custom_decoder_flags_dropped_notice);
        }
        if (!vendorKeysHangNoticeShown && "hang".equals(vendorLowLatencyOffReason) && hung != null) {
            vendorKeysHangNoticeShown = true;
            showNoticeOnce(R.string.vendor_keys_dropped_after_hang_notice);
        }
        if (!hevcLowLatencyAutoNoticeShown && "video/hevc".equals(mimeType) &&
                selectedDecoderInfo != null && r.prefs != null &&
                r.prefs.hevcLowLatency() == PreferenceConfiguration.HEVC_LOW_LATENCY_AUTO &&
                MediaCodecHelper.autoOmitsHevcLowLatencyFlags(selectedDecoderInfo.getName())) {
            hevcLowLatencyAutoNoticeShown = true;
            LimeLog.info("HEVC low-latency flags and RFI skipped automatically for " +
                    selectedDecoderInfo.getName() + " (HEVC low-latency = Auto)");
            showNoticeOnce(R.string.hevc_low_latency_auto_disabled_notice);
        }
    }

    private void showNoticeOnce(int messageRes) {
        Activity activity = r.activity;
        Context toastContext = r.context != null ? r.context : activity;
        if (activity == null || toastContext == null || r.stopping) return;
        activity.runOnUiThread(() -> {
            if (r.stopping) return;
            String text = toastContext.getString(messageRes);
            StreamMessages messages = StreamMessages.activeFor(activity);
            if (messages != null) {
                if (r.prefs != null && r.prefs.disableWarnings) messages.note(text);
                else messages.alert(text, Toast.LENGTH_LONG);
            } else {
                Toast.makeText(toastContext, text, Toast.LENGTH_LONG).show();
            }
        });
    }

    int recordSetupRejection(MediaCodecInfo selectedDecoderInfo, String mimeType) {
        setupFailure = new DecoderSetupFailure(DecoderSetupFailure.Kind.REJECTED, selectedDecoderInfo.getName(),
                mimeType, r.initialWidth, r.initialHeight, r.refreshRate, lastConfigureError);
        LimeLog.severe("Decoder setup failed: " + setupFailure);
        return -5;
    }

    void setFrameRenderedListener() {
        setFrameRenderedListener(r.videoDecoder);
    }

    private void setFrameRenderedListener(MediaCodec codec) {
        if (!owns(codec)) return;
        // MediaCodec's callback on the GPU path refers to the intermediate texture, not the display.
        android.os.Handler handler = r.renderCallbackHandler != null ? r.renderCallbackHandler : r.latencyHandler;
        if (r.upscaler == null && r.vulkanRenderer == null && handler != null) {
            codec.setOnFrameRenderedListener(new MediaCodec.OnFrameRenderedListener() {
                @Override
                public void onFrameRendered(MediaCodec mediaCodec, long presentationTimeUs, long renderTimeNanos) {
                    // Callbacks may be batched; their timestamp, not delivery time, measures rendering.
                    r.numFramesRendered.incrementAndGet();
                    r.frameLatencyStats.onFrameRendered(presentationTimeUs, renderTimeNanos, System.nanoTime());
                    r.vsyncPacer.onFrameShown(presentationTimeUs, renderTimeNanos);
                    if (r.hostFrameTimes) {
                        r.inFlight.onRendered(presentationTimeUs);
                    }
                    r.framePresenter.cadenceGuard.onFrameRenderedCallback();
                    r.reconfigure.noteShown(presentationTimeUs);
                }
            }, handler);
            if (owns(codec)) frameRenderedListenerSet = true;
        }
    }

    void beforeSetupLocked(int format, int width, int height, int redrawRate) {
        setupFailure = null;
        lastConfigureError = null;
        r.initialWidth = width;
        r.initialHeight = height;
        r.requiredInputBufferSize = 0;
        r.maxDecodeWidth = r.expectedWidth = r.reconfigure.streamWidth = width;
        r.maxDecodeHeight = r.expectedHeight = r.reconfigure.streamHeight = height;
        r.videoFormat = format;
        r.refreshRate = redrawRate;
        r.asyncMode.prepareForSetup(format);
        r.decodeLoop.resetForSetup();
        r.framePresenter.resolveStreamOverrides();
        r.pendingRenderedFrames.set(0);
        boolean reconnecting = r.streamStartMs >= 0;
        if (r.streamStartMs < 0) {
            r.streamStartMs = System.currentTimeMillis();
            r.streamStartUptimeMs = SystemClock.uptimeMillis();
            r.hdrDisplayDiagnostics.reset();
            r.hdrStaticMetadataState.set(HdrDisplayDiagnostics.StaticMetadataState.ABSENT);
        }
        synchronized (r.reconfigure.vulkanRateLock) {
            r.streamFrameRateMilliHz = FramePacingPolicy.negotiatedFrameRateMilliHz(
                    r.streamFrameRateMilliHz, redrawRate);
            r.reconfigure.syncVulkanFrameRateLocked(r.vulkanRenderer);
        }
        long refreshNs;
        synchronized (r.vsyncMonitor) {
            refreshNs = r.vsyncIntervalNs;
        }
        if (reconnecting) {
            r.framePresenter.cadenceGuard.onReconnect();
        }
        r.framePresenter.cadenceGuard.onStreamOrDisplayCadence(r.streamFrameRateMilliHz, refreshNs);
        String drop = NightjarPolicyJni.videoHostTenBitDrop(r.packedTenBitOffered, r.codecSelector.packedHdrDrop,
                format, r.codecSelector.hostPacked444Modes);
        if (drop != null && !drop.equals(r.codecSelector.packedHdrDrop)) {
            LimeLog.warning("Packed full chroma without HDR: " + drop);
            r.codecSelector.packedHdrDrop = drop;
        }
    }

    void finishSetup(int format, int width, int height, int result) {
        // The host may stream a smaller size than was asked for (4K to a host without 4K is
        // negotiated down to 1080p); scaling and touch follow the size the decoder gets.
        MediaCodecDecoderRenderer.StreamSizeListener listener = r.reconfigure.streamSizeListener;
        if (listener != null) {
            listener.onStreamSizeChanged(r.packing == null ? width : r.packing.width,
                    r.packing == null ? height : r.packing.height);
        }
        if (result == 0) {
            if (r.packing == null && r.prefs.enableYuv444 && r.codecSelector.native444Picked &&
                    (format & MoonBridge.VIDEO_FORMAT_MASK_YUV444) == 0) {
                int fallback = MediaCodecCodecSelector.yuv444FallbackMessage(format, r.codecSelector.sdr10);
                r.activity.runOnUiThread(() -> {
                    StreamMessages messages = StreamMessages.activeFor(r.activity);
                    if (messages != null) {
                        messages.fullColorLost(r.context.getString(fallback));
                    } else {
                        Toast.makeText(r.context, fallback, Toast.LENGTH_LONG).show();
                    }
                });
            }
            r.telemetry.startLatencyThread();
            if (r.videoDecoder != null) setFrameRenderedListener();
        }
    }

    void startPyroWave() {
        // Clock sync for the timing CSV only. With Real VRR the PyroWave presenter shows frames
        // at the PC's frame times from a clock of its own (FramePacingPolicy.pyroWaveMode).
        r.hostFrameClock.start(0, false, hostAnnouncesClockSync());
        if (r.usesPyroWaveDisplayClock()) {
            r.vsyncPacer.startChoreographerThread();
        }
    }

    void prepareMediaCodecStart() {
        MediaCodecInfo runner = r.codecSelector.decoderForNegotiated(r.videoFormat);
        if ((r.submitHandoff == null || r.submitHandoff.isClosed()) &&
                (runner != null ? MediaCodecHelper.decoderCanDirectSubmit(runner.getName()) : r.codecSelector.directSubmit)) {
            r.decodeLoop.enableSubmitHandoff();
        }
        r.vsyncPacer.applyOutputPacingFallback();
    }

    static boolean hostAnnouncesClockSync() {
        return MoonBridge.hostSupportsControlMessage(MoonBridge.CONTROL_MESSAGE_CLOCK_SYNC);
    }

    float maxDisplayRefreshRate() {
        Display display = r.outputDisplay;
        if (display == null) return r.streamFrameRateMilliHz > 0 ? r.streamFrameRateMilliHz / 1000f : 0;
        float highest = display.getRefreshRate();
        for (Display.Mode mode : display.getSupportedModes()) {
            highest = Math.max(highest, mode.getRefreshRate());
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                for (float alt : mode.getAlternativeRefreshRates()) {
                    highest = Math.max(highest, alt);
                }
            }
        }
        if (r.streamFrameRateMilliHz > 0) {
            highest = Math.max(highest, r.streamFrameRateMilliHz / 1000f);
        }
        return highest;
    }

    void prepareForStop() {
        // Let the decoding code know to ignore codec exceptions now
        r.recovery.stop();
        SubmitHandoff<MediaCodecDecodeLoop.HandedUnit> handoff = r.submitHandoff;
        if (handoff != null) handoff.close(0);
        if ((r.videoFormat & MoonBridge.VIDEO_FORMAT_MASK_PYROWAVE) != 0) {
            // Vulkan teardown and HDR transitions may wait on the GPU; keep the UI off that lock.
            // The vsync tracker still has to end, or stop() would wait for it forever.
            r.vsyncPacer.quitChoreographerThread();
            return;
        }

        // Halt the rendering thread (sync) or wake/quiesce async callback mode.
        r.asyncMode.prepareForStop();
        if (r.rendererThread != null) {
            r.rendererThread.interrupt();
        }

        // The output surface may be about to go away, so stop presenting to it now. From the UI this
        // waits for the GPU at most 2.5 s; destroy() on the shutdown worker waits for the rest (#73).
        VulkanRendererBridge vulkan = r.vulkanRenderer;
        if (vulkan != null) {
            // The problem report's row is written after the stop, which the renderer no longer answers. From the UI, so a
            // call hanging in the graphics driver costs the row its last numbers and never the UI its answer.
            vulkan.whileItAnswers(REPORT_WAIT_MS, () -> {
                String diagnostics = vulkan.getDiagnosticsText();
                if (diagnostics != null) r.vulkanHelper.vulkanDiagnostics = diagnostics;
                r.vulkanHelper.noteHdr10PlusSeen();
                r.vulkanHelper.report.drain(r, vulkan);
            });
            vulkan.stop();  // addRecentStreamRow takes what it still counted
        }
        // Volatile read, never the recovery monitor: a publish racing this stop is either seen
        // here or refused by publishUpscaler (stopping is already set above) and closed by its
        // builder. Taking the monitor here would freeze on a hung reset (#69), on the UI thread
        // and on the shutdown worker alike.
        GlesUpscaler upscaler = r.upscaler;
        if (upscaler != null) {
            // Non-blocking: prevents further EGL swaps onto a dying Surface without waiting on EGL.
            upscaler.pausePresentation();
        }

        r.vsyncPacer.quitChoreographerThread();
    }

    void stop() {
        // May be called already, but we'll call it now to be safe
        r.prepareForStop();

        // Wait for the Choreographer looper to shut down (if we have one)
        r.vsyncPacer.joinChoreographerThread();

        // Shut down the async callback thread (if active) before codec release.
        r.asyncMode.stopAndJoin();

        // Wait for the renderer thread to shut down, bounded: a thread hung in the decoder must
        // not hang teardown (often the connection's stop path) forever.
        if (r.rendererThread == null) return;
        try {
            r.rendererThread.join(RENDERER_JOIN_MS);
            if (r.rendererThread.isAlive()) {
                LimeLog.severe("Renderer thread did not end within " + RENDERER_JOIN_MS +
                        " ms on stop; abandoning it (it observes stopping and exits when the decoder returns)");
            }
        } catch (InterruptedException e) {
            LimeLog.severe("Interrupted waiting for the renderer thread to stop: " +
                    e.getClass().getSimpleName() + ": " + e.getMessage());
            Thread.currentThread().interrupt();
        }
    }

    void cleanup() {
        r.hostFrameClock.stop();
        String lastStalls = r.telemetry.inputStalls.flush();
        if (lastStalls != null) LimeLog.warning(lastStalls);
        MediaCodecOverlayReport.addRecentStreamRow(r);
        r.pyroWaveRenderer.cleanup(r.frameLatencyStats);
        r.reconfigure.reconfigureLimits = null;
        SubmitHandoff<MediaCodecDecodeLoop.HandedUnit> handoff = r.submitHandoff;
        boolean workerEnded = handoff == null || r.decodeLoop.awaitSubmitWorker(handoff);
        // An abandoned renderer thread (stop() gave up waiting on it) may still be inside
        // dequeue/present on this decoder: releasing or destroying under it is what the
        // worker gate already prevents for the input worker, so gate on both threads.
        boolean rendererEnded = r.rendererThread == null || !r.rendererThread.isAlive();
        // Both components retain their live workers. Recheck them here so a callback
        // or drain that exited after stop's timeout no longer ties up the decoder.
        boolean asyncEnded = r.asyncMode.stopAndJoin();
        boolean choreographerEnded = r.vsyncPacer.joinChoreographerThread();
        boolean mayRelease = workerEnded && rendererEnded && asyncEnded && choreographerEnded;
        // Stop latency/callback thread BEFORE releasing MediaCodec and Vulkan so 1 Hz ticks and
        // OnFrameRenderedListener callbacks cannot race teardown.
        r.telemetry.stopLatencyThread();
        MediaCodec decoder = r.videoDecoder;
        if (decoder != null && mayRelease) {
            r.videoDecoder = null;
            decoder.release();
        } else if (decoder != null) {
            // The input worker outlived its 30 s grace, or the renderer, async drain/callback or
            // Choreographer thread was abandoned still inside this decoder: never release or reuse
            // it. Drop the reference so no later callback or configure can offer it, and mark it
            // abandoned until a fresh instance is configured.
            r.videoDecoder = null;
            r.decoderAbandoned = true;
            LimeLog.severe("Leaving decoder " + decoder.getName() +
                    " unreleased and marked abandoned: its worker, renderer, async drain/callback or "
                    + "choreographer thread did not end during teardown");
        }
        // The stopped codec has invalidated these outputs; never offer them to a later callback.
        synchronized (r.outputBufferQueue) {
            r.outputBufferQueue.clear();
        }
        // Only once the decoder has let go of the renderer's surface
        VulkanRendererBridge vulkan = r.vulkanRenderer;
        if (vulkan != null && mayRelease) {
            r.vulkanRenderer = null;
            vulkan.destroy();
        }
        VulkanRendererBridge handedBack = r.vulkanHelper.handedBackVulkan;
        if (handedBack != null && mayRelease) {
            r.vulkanHelper.handedBackVulkan = null;
            handedBack.destroy();
        }
        if (mayRelease) {
            r.vulkanHelper.closeUpscaler();
        }
        r.framePresenter.cadenceGuard.resetDisplayCallbacks();
        r.refreshSlots.close(); r.sourceBeat.close(); r.bunches.close(); r.vsyncPacer.holdStamp.close(); r.residency.close(); r.debt.close();
        r.inFlight.close(); r.framePresenter.displayQueue.close(); r.presentScheduler.close(); r.compositorWatch.close();
        r.telemetry.lossWindow.close(); r.telemetry.pyroWaveLossWindow.close(); r.lateFrames.close();
        if (r.recoveryBackoff != null) r.recoveryBackoff.close();
        ExternalHold externalHold = r.vsyncPacer.externalHold;
        if (externalHold != null) externalHold.close();
    }

    // Promotes None/Flush to Restart and leaves Reset alone. Returns false if stopping or a
    // higher-priority recovery/stop state prevented promoting to Restart.
    boolean requestRestart(String reason) {
        if (r.stopping) {
            return false;
        }
        r.restartReason = reason;
        LimeLog.info("Decoder restart requested: " + reason);
        boolean promoted = r.recovery.promote(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_NONE,
                MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESTART)
                || r.recovery.promote(MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_FLUSH,
                MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESTART);
        if (!promoted && r.codecRecoveryType.get() != MediaCodecDecoderRenderer.CR_RECOVERY_TYPE_RESTART) {
            return false;
        }
        r.asyncMode.requestQuiesce();
        r.asyncMode.wakeInputWaiters();
        return !r.stopping;
    }
}
