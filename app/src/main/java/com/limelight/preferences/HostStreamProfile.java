package com.limelight.preferences;

import android.content.Context;
import android.content.SharedPreferences;

import com.limelight.backup.ClientBackupManager;
import com.limelight.binding.video.UpscalingPolicy;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.jni.MoonBridge;

import java.math.BigDecimal;
import java.util.Map;

/**
 * A set of stream values: one PC's, one game's or a named profile's. Only the values chosen are
 * set; every value left null falls through to the layer below (see {@link StreamLayers}), so a
 * change there still reaches this set unless it has its own.
 */
public final class HostStreamProfile {
    private static final String PREFERENCES = "HostStreamProfiles";
    // Conventional codecs stay <= 2 Gbps; PyroWave profiles may store up to 8 Gbps.
    static final int MAX_BITRATE_KBPS = StreamConfiguration.MAX_BITRATE_KBPS;
    static final int PYROWAVE_MAX_BITRATE_KBPS = StreamConfiguration.PYROWAVE_MAX_BITRATE_KBPS;
    static final String FORMAT = "v2";
    private static final String NATIVE = "native";
    /** Tri-state values for {@link #rtxHdr} and {@link #rtxVideo}; null inherits from the layer below. */
    public static final String RTX_ENHANCE_HOST = "host";
    public static final String RTX_ENHANCE_ON = "on";
    public static final String RTX_ENHANCE_OFF = "off";

    /** True: the size of the screen the stream starts on; false: width × height; null: all PCs. */
    public Boolean nativeResolution;
    public Integer width, height;
    public Integer refreshRateX100, bitrate, renderScale;
    /** The virtual display's Windows scale in percent; 0 is the PC's own. */
    public Integer displayScale;
    public PreferenceConfiguration.FormatOption codec;
    public Boolean virtualDisplay, hdr, fullRange, yuv444, vrr;
    public UpscalingPolicy.Mode upscalingMode;
    public Integer upscalingSharpness;
    /** A frame pacing choice as the global setting stores it, e.g. "balanced". */
    public String pacing;
    /**
     * RTX HDR and RTX Video enhancement override ({@link #RTX_ENHANCE_HOST}, {@link #RTX_ENHANCE_ON},
     * or {@link #RTX_ENHANCE_OFF}); null inherits from the layer below.
     */
    public String rtxHdr, rtxVideo;
    /** The "HDR format" row; null follows the layers below. */
    public HdrFormatChoice hdrFormat;
    /** Play audio on the PC too; null follows the layers below. */
    public Boolean playHostAudio;
    /** Silence this device independently of whether sound also plays on the PC. */
    public Boolean muteAudio;
    /** Use the saved Automatic device list for this stream. Null inherits the layer below. */
    public Boolean usbAutoForwarding;
    /**
     * Emulated controller override (e.g. "auto", "steam", "vhf_ds4"); null inherits from the
     * layer below, while "auto" explicitly restores automatic / PC's setting over an outer layer.
     */
    public String emulatedController;
    /** 10-bit SDR override; null follows the layers below. */
    public Boolean sdr10bit;
    /** Frame Warp override; null follows the layers below. */
    public Boolean frameWarp;
    /** Frame generation override; null follows the layers below. */
    public FrameGenerationChoice frameGeneration;
    /** Render through Vulkan override; null follows the layers below. */
    public Boolean vulkanRender;
    /** On-screen gamepad overlay override; null follows the layers below. */
    public Boolean onscreenController;
    public Boolean oscBelow;
    /** Built-in device gyro fallback override; null follows the layers below. */
    public Boolean gamepadMotionFallback;
    /** Touch input mode override (0..=5, see {@link com.limelight.binding.input.touch.TouchMode}); null follows the layers below. */
    public Integer touchMode;
    /** Audio channel layout override ("2", "51", "71", "714"); null follows the layers below. */
    public String audioConfig;

    /** The values a set can hold; each one falls through on its own. */
    public enum Field {
        RESOLUTION, REFRESH, BITRATE, CODEC, UPSCALING, SHARPNESS, HDR, VRR, YUV444, FULL_RANGE, PACING,
        VIRTUAL_DISPLAY, RENDER_SCALE, DISPLAY_SCALE, RTX_HDR, RTX_VIDEO, HDR_FORMAT, PLAY_HOST_AUDIO, MUTE_AUDIO,
        EMULATED_CONTROLLER, SDR_10BIT, FRAME_WARP, FRAME_GENERATION, VULKAN_RENDER, ONSCREEN_CONTROLLER, OSC_BELOW,
        GAMEPAD_MOTION_FALLBACK, TOUCH_MODE, AUDIO_CONFIG, USB_AUTO_FORWARDING
    }

    static final String[] PACING_VALUES = {"ultra", "latency", "balanced", "cap-fps", "smoothness"};
    static final String[] AUDIO_CONFIG_VALUES = {"2", "51", "71", "714"};

    public HostStreamProfile() {
    }

    /** A profile from before test.11: every value was a copy of the global settings when saved. */
    HostStreamProfile(int width, int height, int refreshRateX100, int bitrate, int renderScale,
                      PreferenceConfiguration.FormatOption codec, boolean virtualDisplay,
                      boolean hdr, boolean fullRange, boolean yuv444, Boolean vrr,
                      UpscalingPolicy.Mode upscalingMode, Integer upscalingSharpness,
                      boolean nativeResolution) {
        if ((upscalingMode == null) != (upscalingSharpness == null)) {
            throw new IllegalArgumentException("Incomplete upscaling profile");
        }
        this.nativeResolution = nativeResolution;
        this.width = requireRange(width, 64, 16384);
        this.height = requireRange(height, 64, 16384);
        this.refreshRateX100 = requireRange(refreshRateX100, 100, 100000);
        this.bitrate = requireRange(bitrate, 500, PYROWAVE_MAX_BITRATE_KBPS);
        this.renderScale = requireRange(renderScale, 50, 200);
        this.codec = codec;
        this.virtualDisplay = virtualDisplay;
        this.hdr = hdr;
        this.fullRange = fullRange;
        this.yuv444 = yuv444;
        this.vrr = vrr;
        this.upscalingMode = upscalingMode;
        this.upscalingSharpness = upscalingSharpness == null ? null : requireRange(upscalingSharpness, 0, 100);
    }

    static int requireRange(int value, int min, int max) {
        if (value < min || value > max) {
            throw new IllegalArgumentException("Value outside supported range");
        }
        return value;
    }

    static int parseRefreshRate(String text) {
        try {
            return requireRange(new BigDecimal(text.trim().replace(',', '.'))
                    .movePointRight(2).intValueExact(), 100, 100000);
        } catch (ArithmeticException e) {
            throw new IllegalArgumentException("Refresh rate needs at most two decimal places", e);
        }
    }

    /** Parses Mbps with up to three decimals into kbps, at most {@code maxKbps}. */
    static int parseBitrateMbps(String text, int maxKbps) {
        try {
            return requireRange(new BigDecimal(text.trim().replace(',', '.'))
                    .movePointRight(3).intValueExact(), 500, maxKbps);
        } catch (ArithmeticException e) {
            throw new IllegalArgumentException("Bitrate needs at most three decimal places", e);
        }
    }

    static String formatBitrateMbps(int kbps) {
        return BigDecimal.valueOf(kbps, 3).stripTrailingZeros().toPlainString();
    }

    static String formatRefreshRate(int refreshRateX100) {
        return BigDecimal.valueOf(refreshRateX100, 2).stripTrailingZeros().toPlainString();
    }

    public boolean isEmpty() {
        return nativeResolution == null && refreshRateX100 == null && bitrate == null && renderScale == null &&
                displayScale == null && codec == null && virtualDisplay == null && hdr == null && fullRange == null &&
                yuv444 == null && vrr == null && upscalingMode == null && upscalingSharpness == null && pacing == null &&
                rtxHdr == null && rtxVideo == null && hdrFormat == null &&
                playHostAudio == null && muteAudio == null && emulatedController == null && usbAutoForwarding == null &&
                sdr10bit == null && frameWarp == null && frameGeneration == null && vulkanRender == null &&
                onscreenController == null && oscBelow == null && gamepadMotionFallback == null && touchMode == null && audioConfig == null;
    }

    public boolean has(Field field) {
        switch (field) {
            case RESOLUTION: return nativeResolution != null;
            case REFRESH: return refreshRateX100 != null;
            case BITRATE: return bitrate != null;
            case CODEC: return codec != null;
            case UPSCALING: return upscalingMode != null;
            case SHARPNESS: return upscalingSharpness != null;
            case HDR: return hdr != null;
            case VRR: return vrr != null;
            case YUV444: return yuv444 != null;
            case FULL_RANGE: return fullRange != null;
            case PACING: return pacing != null;
            case VIRTUAL_DISPLAY: return virtualDisplay != null;
            case DISPLAY_SCALE: return displayScale != null;
            case RTX_HDR: return rtxHdr != null;
            case RTX_VIDEO: return rtxVideo != null;
            case HDR_FORMAT: return hdrFormat != null;
            case PLAY_HOST_AUDIO: return playHostAudio != null;
            case MUTE_AUDIO: return muteAudio != null;
            case USB_AUTO_FORWARDING: return usbAutoForwarding != null;
            case EMULATED_CONTROLLER: return emulatedController != null;
            case SDR_10BIT: return sdr10bit != null;
            case FRAME_WARP: return frameWarp != null;
            case FRAME_GENERATION: return frameGeneration != null;
            case VULKAN_RENDER: return vulkanRender != null;
            case ONSCREEN_CONTROLLER: return onscreenController != null;
            case OSC_BELOW: return oscBelow != null;
            case GAMEPAD_MOTION_FALLBACK: return gamepadMotionFallback != null;
            case TOUCH_MODE: return touchMode != null;
            case AUDIO_CONFIG: return audioConfig != null;
            default: return renderScale != null;
        }
    }

    /** Copies one value from {@code from}, set or not. */
    void take(Field field, HostStreamProfile from) {
        switch (field) {
            case RESOLUTION:
                nativeResolution = from.nativeResolution;
                width = from.width;
                height = from.height;
                break;
            case REFRESH: refreshRateX100 = from.refreshRateX100; break;
            case BITRATE: bitrate = from.bitrate; break;
            case CODEC: codec = from.codec; break;
            case UPSCALING: upscalingMode = from.upscalingMode; break;
            case SHARPNESS: upscalingSharpness = from.upscalingSharpness; break;
            case HDR: hdr = from.hdr; break;
            case VRR: vrr = from.vrr; break;
            case YUV444: yuv444 = from.yuv444; break;
            case FULL_RANGE: fullRange = from.fullRange; break;
            case PACING: pacing = from.pacing; break;
            case VIRTUAL_DISPLAY: virtualDisplay = from.virtualDisplay; break;
            case DISPLAY_SCALE: displayScale = from.displayScale; break;
            case RTX_HDR: rtxHdr = from.rtxHdr; break;
            case RTX_VIDEO: rtxVideo = from.rtxVideo; break;
            case HDR_FORMAT: hdrFormat = from.hdrFormat; break;
            case PLAY_HOST_AUDIO: playHostAudio = from.playHostAudio; break;
            case MUTE_AUDIO: muteAudio = from.muteAudio; break;
            case USB_AUTO_FORWARDING: usbAutoForwarding = from.usbAutoForwarding; break;
            case EMULATED_CONTROLLER: emulatedController = from.emulatedController; break;
            case SDR_10BIT: sdr10bit = from.sdr10bit; break;
            case FRAME_WARP: frameWarp = from.frameWarp; break;
            case FRAME_GENERATION: frameGeneration = from.frameGeneration; break;
            case VULKAN_RENDER: vulkanRender = from.vulkanRender; break;
            case ONSCREEN_CONTROLLER: onscreenController = from.onscreenController; break;
            case OSC_BELOW: oscBelow = from.oscBelow; break;
            case GAMEPAD_MOTION_FALLBACK: gamepadMotionFallback = from.gamepadMotionFallback; break;
            case TOUCH_MODE: touchMode = from.touchMode; break;
            case AUDIO_CONFIG: audioConfig = from.audioConfig; break;
            default: renderScale = from.renderScale; break;
        }
    }

    /** How many values this set holds. */
    public int count() {
        int count = 0;
        for (Field field : Field.values()) {
            if (has(field)) count++;
        }
        return count;
    }

    static String requireAudioConfig(String value) {
        for (String known : AUDIO_CONFIG_VALUES) {
            if (known.equals(value)) return value;
        }
        throw new IllegalArgumentException("Invalid audio config");
    }

    private static MoonBridge.AudioConfiguration toAudioConfiguration(String value) {
        if ("714".equals(value)) return MoonBridge.AUDIO_CONFIGURATION_714_SURROUND;
        if ("71".equals(value)) return MoonBridge.AUDIO_CONFIGURATION_71_SURROUND;
        if ("51".equals(value)) return MoonBridge.AUDIO_CONFIGURATION_51_SURROUND;
        return MoonBridge.AUDIO_CONFIGURATION_STEREO;
    }

    private static String fromAudioConfiguration(MoonBridge.AudioConfiguration config) {
        if (config == null) return "2";
        if (config.equals(MoonBridge.AUDIO_CONFIGURATION_714_SURROUND)) return "714";
        if (config.equals(MoonBridge.AUDIO_CONFIGURATION_71_SURROUND)) return "71";
        if (config.equals(MoonBridge.AUDIO_CONFIGURATION_51_SURROUND)) return "51";
        return "2";
    }

    static String requirePacing(String value) {
        for (String known : PACING_VALUES) {
            if (known.equals(value)) return value;
        }
        throw new IllegalArgumentException("Invalid frame pacing");
    }

    static String parseEnhancement(String value) {
        if (RTX_ENHANCE_ON.equals(value) || "true".equals(value) || "1".equals(value)) {
            return RTX_ENHANCE_ON;
        }
        if (RTX_ENHANCE_OFF.equals(value) || "false".equals(value) || "0".equals(value)) {
            return RTX_ENHANCE_OFF;
        }
        if (RTX_ENHANCE_HOST.equals(value)) {
            return RTX_ENHANCE_HOST;
        }
        throw new IllegalArgumentException("Invalid enhancement value");
    }

    static Boolean enhancementToBoolean(String value) {
        if (RTX_ENHANCE_ON.equals(value)) return Boolean.TRUE;
        if (RTX_ENHANCE_OFF.equals(value)) return Boolean.FALSE;
        return null;
    }

    static String enhancementFromBoolean(Boolean value) {
        if (Boolean.TRUE.equals(value)) return RTX_ENHANCE_ON;
        if (Boolean.FALSE.equals(value)) return RTX_ENHANCE_OFF;
        return RTX_ENHANCE_HOST;
    }

    /** Puts this PC's own values over the global settings in {@code config}. */
    void applyTo(PreferenceConfiguration config) {
        if (nativeResolution != null) {
            config.resolutionFollowsScreen = nativeResolution;
            if (width != null && height != null) {
                config.width = width;
                config.height = height;
            }
        }
        if (refreshRateX100 != null) {
            config.launchRefreshRateX100 = refreshRateX100;
            config.fps = Math.round(refreshRateX100 / 100f);
        }
        if (bitrate != null) config.bitrate = bitrate;
        if (renderScale != null) config.virtualDisplayScale = renderScale;
        if (displayScale != null) config.virtualDisplayDpi = displayScale;
        if (codec != null) config.videoFormat = codec;
        if (virtualDisplay != null) config.virtualDisplay = virtualDisplay;
        if (hdr != null) config.enableHdr = hdr;
        if (hdrFormat != null) config.hdrFormat = hdrFormat;
        if (fullRange != null) config.fullRange = fullRange;
        // A layer's yuv444 is Sharper colored text: Automatic tries native 4:4:4, then packed full chroma.
        if (yuv444 != null) {
            config.enableYuv444 = yuv444;
            config.packed444 = yuv444;
        }
        if (vrr != null) config.vrr = vrr;
        if (upscalingMode != null) config.upscalingMode = upscalingMode;
        if (upscalingSharpness != null) config.upscalingSharpness = upscalingSharpness;
        if (pacing != null) config.setFramePacing(pacing);
        if (rtxHdr != null) config.rtxHdr = enhancementToBoolean(rtxHdr);
        if (rtxVideo != null) config.rtxVideo = enhancementToBoolean(rtxVideo);
        if (playHostAudio != null) config.playHostAudio = playHostAudio;
        if (muteAudio != null) config.muteAudio = muteAudio;
        if (usbAutoForwarding != null) config.usbAutoForwarding = usbAutoForwarding;
        if (emulatedController != null) config.emulatedController = EmulatedControllerPolicy.normalize(emulatedController);
        if (sdr10bit != null) config.enableSdr10Bit = sdr10bit;
        if (frameWarp != null) config.frameWarp = frameWarp;
        if (frameGeneration != null) config.frameGeneration = frameGeneration;
        if (vulkanRender != null) config.vulkanRender = vulkanRender;
        if (onscreenController != null) config.onscreenController = onscreenController;
        if (oscBelow != null) config.oscBelow = oscBelow;
        if (gamepadMotionFallback != null) config.gamepadMotionSensorsFallbackToDevice = gamepadMotionFallback;
        if (touchMode != null) {
            config.touchMode = touchMode;
            config.touchscreenTrackpad = com.limelight.binding.input.touch.TouchMode.legacyTrackpad(touchMode);
        }
        if (audioConfig != null) config.audioConfiguration = toAudioConfiguration(audioConfig);
    }

    /**
     * Drops every value that equals the global one. Old profiles copied all global settings, so
     * only the values that differ were really chosen for the PC; the rest follow all PCs again.
     */
    HostStreamProfile keepOnlyDifferencesFrom(PreferenceConfiguration global) {
        if (nativeResolution != null) {
            boolean sameSize = width != null && height != null && width == global.width && height == global.height;
            if (nativeResolution ? global.resolutionFollowsScreen : sameSize) {
                nativeResolution = null;
                width = height = null;
            }
        }
        int globalRefresh = global.launchRefreshRateX100 == 0 ? global.fps * 100 : global.launchRefreshRateX100;
        if (refreshRateX100 != null && refreshRateX100 == globalRefresh) refreshRateX100 = null;
        if (bitrate != null && bitrate == global.bitrate) bitrate = null;
        if (renderScale != null && renderScale == global.virtualDisplayScale) renderScale = null;
        if (displayScale != null && displayScale == global.virtualDisplayDpi) displayScale = null;
        if (codec == global.videoFormat) codec = null;
        if (virtualDisplay != null && virtualDisplay == global.virtualDisplay) virtualDisplay = null;
        if (hdr != null && hdr == global.enableHdr) hdr = null;
        if (hdrFormat == global.hdrFormat) hdrFormat = null;
        if (fullRange != null && fullRange == global.fullRange) fullRange = null;
        if (yuv444 != null && yuv444 == global.enableYuv444) yuv444 = null;
        if (vrr != null && vrr == global.vrr) vrr = null;
        if (upscalingMode == global.upscalingMode) upscalingMode = null;
        if (upscalingSharpness != null && upscalingSharpness == global.upscalingSharpness) upscalingSharpness = null;
        if (rtxHdr != null && rtxHdr.equals(enhancementFromBoolean(global.rtxHdr))) rtxHdr = null;
        if (rtxVideo != null && rtxVideo.equals(enhancementFromBoolean(global.rtxVideo))) rtxVideo = null;
        if (playHostAudio != null && playHostAudio == global.playHostAudio) playHostAudio = null;
        if (muteAudio != null && muteAudio == global.muteAudio) muteAudio = null;
        if (usbAutoForwarding != null && usbAutoForwarding == global.usbAutoForwarding) usbAutoForwarding = null;
        if (emulatedController != null && EmulatedControllerPolicy.normalize(emulatedController)
                .equals(EmulatedControllerPolicy.normalize(global.emulatedController))) {
            emulatedController = null;
        }
        if (sdr10bit != null && sdr10bit == global.enableSdr10Bit) sdr10bit = null;
        if (frameWarp != null && frameWarp == global.frameWarp) frameWarp = null;
        if (frameGeneration == global.frameGeneration) frameGeneration = null;
        if (vulkanRender != null && vulkanRender == global.vulkanRender) vulkanRender = null;
        if (onscreenController != null && onscreenController == global.onscreenController) onscreenController = null;
        if (oscBelow != null && oscBelow == global.oscBelow) oscBelow = null;
        if (gamepadMotionFallback != null && gamepadMotionFallback == global.gamepadMotionSensorsFallbackToDevice) {
            gamepadMotionFallback = null;
        }
        if (touchMode != null && touchMode == global.touchMode) touchMode = null;
        if (audioConfig != null && audioConfig.equals(fromAudioConfiguration(global.audioConfiguration))) {
            audioConfig = null;
        }
        return this;
    }

    String serialize() {
        StringBuilder out = new StringBuilder(FORMAT);
        if (nativeResolution != null) {
            out.append(";res=").append(nativeResolution ? NATIVE : width + "x" + height);
        }
        if (refreshRateX100 != null) out.append(";refresh=").append(refreshRateX100);
        if (bitrate != null) out.append(";bitrate=").append(bitrate);
        if (renderScale != null) out.append(";scale=").append(renderScale);
        if (displayScale != null) out.append(";dpi=").append(displayScale);
        if (codec != null) out.append(";codec=").append(codec.name());
        if (virtualDisplay != null) out.append(";virtual=").append(virtualDisplay);
        if (hdr != null) out.append(";hdr=").append(hdr);
        if (hdrFormat != null) out.append(";hdr_format=").append(hdrFormat.value);
        if (fullRange != null) out.append(";full_range=").append(fullRange);
        if (yuv444 != null) out.append(";yuv444=").append(yuv444);
        if (vrr != null) out.append(";vrr=").append(vrr);
        if (upscalingMode != null) out.append(";upscaling=").append(upscalingMode.name());
        if (upscalingSharpness != null) out.append(";sharpness=").append(upscalingSharpness);
        // Before 8.1.3 a whole layer with an unknown pacing was refused where streams read it. An unknown
        // key was not, so there Ultra low latency is Low latency and the other values stay.
        if (FramePacingChoice.isUltra(pacing)) {
            out.append(";pacing=").append(FramePacingChoice.LATENCY).append(";pacing_ultra=true");
        } else if (pacing != null) {
            out.append(";pacing=").append(pacing);
        }
        if (rtxHdr != null) out.append(";rtx_hdr=").append(rtxHdr);
        if (rtxVideo != null) out.append(";rtx_video=").append(rtxVideo);
        if (playHostAudio != null) out.append(";host_audio=").append(playHostAudio);
        if (muteAudio != null) out.append(";mute_audio=").append(muteAudio);
        if (usbAutoForwarding != null) out.append(";usb_auto_forwarding=").append(usbAutoForwarding);
        if (emulatedController != null) out.append(";gamepad=").append(EmulatedControllerPolicy.normalize(emulatedController));
        if (sdr10bit != null) out.append(";sdr10=").append(sdr10bit);
        if (frameWarp != null) out.append(";frame_warp=").append(frameWarp);
        if (frameGeneration != null) out.append(";frame_generation=").append(frameGeneration.value);
        if (vulkanRender != null) out.append(";vulkan_render=").append(vulkanRender);
        if (onscreenController != null) out.append(";osc=").append(onscreenController);
        if (oscBelow != null) out.append(";osc_below=").append(oscBelow);
        if (gamepadMotionFallback != null) out.append(";gyro_fallback=").append(gamepadMotionFallback);
        if (touchMode != null) out.append(";touch_mode=").append(touchMode);
        if (audioConfig != null) out.append(";audio=").append(audioConfig);
        return out.toString();
    }

    static boolean isLegacy(String value) {
        return !value.equals(FORMAT) && !value.startsWith(FORMAT + ";")
                && !value.equals("v3") && !value.startsWith("v3;");
    }

    static HostStreamProfile deserialize(String value) {
        return isLegacy(value) ? deserializeLegacy(value) : deserializeOverrides(value, true);
    }

    /** Parses a stored profile while skipping only individual unreadable entries rather than dropping the whole layer. */
    static HostStreamProfile deserializeLenient(String value) {
        if (value == null) return new HostStreamProfile();
        if (!isLegacy(value)) {
            return deserializeOverrides(value, false);
        }
        try {
            return deserializeLegacy(value);
        } catch (IllegalArgumentException e) {
            return new HostStreamProfile();
        }
    }

    private static HostStreamProfile deserializeOverrides(String value, boolean strict) {
        HostStreamProfile profile = new HostStreamProfile();
        String[] entries = value.split(";");
        for (int i = 1; i < entries.length; i++) {
            int split = entries[i].indexOf('=');
            if (split <= 0) {
                if (strict) throw new IllegalArgumentException("Invalid host profile entry");
                continue;
            }
            String key = entries[i].substring(0, split);
            String field = entries[i].substring(split + 1);
            try {
                parseOverrideField(profile, key, field);
            } catch (IllegalArgumentException e) {
                if (strict) throw e;
            }
        }
        return profile;
    }

    private static void parseOverrideField(HostStreamProfile profile, String key, String field) {
        switch (key) {
            case "res":
                if (field.equals(NATIVE)) {
                    profile.nativeResolution = true;
                } else {
                    String[] size = field.split("x", -1);
                    if (size.length != 2) throw new IllegalArgumentException("Invalid resolution");
                    profile.nativeResolution = false;
                    profile.width = requireRange(Integer.parseInt(size[0]), 64, 16384);
                    profile.height = requireRange(Integer.parseInt(size[1]), 64, 16384);
                }
                break;
            case "refresh":
                profile.refreshRateX100 = requireRange(Integer.parseInt(field), 100, 100000);
                break;
            case "bitrate":
                profile.bitrate = requireRange(Integer.parseInt(field), 500, PYROWAVE_MAX_BITRATE_KBPS);
                break;
            case "scale":
                profile.renderScale = requireRange(Integer.parseInt(field), 50, 200);
                break;
            case "dpi":
                // A scale Windows does not offer reads as the PC's own, as on the desktop,
                // instead of dropping the PC's other values with it.
                profile.displayScale = PreferenceConfiguration.virtualDisplayDpi(field);
                break;
            case "codec":
                profile.codec = PreferenceConfiguration.FormatOption.valueOf(field);
                break;
            case "virtual":
                profile.virtualDisplay = parseBoolean(field);
                break;
            case "hdr":
                profile.hdr = parseBoolean(field);
                break;
            case "hdr_format":
                profile.hdrFormat = HdrFormatChoice.require(field);
                break;
            case "full_range":
                profile.fullRange = parseBoolean(field);
                break;
            case "yuv444":
                profile.yuv444 = parseBoolean(field);
                break;
            case "vrr":
                profile.vrr = parseBoolean(field);
                break;
            case "upscaling": {
                String[] parts = field.split(":", -1);
                if (parts.length > 2) throw new IllegalArgumentException("Invalid upscaling");
                profile.upscalingMode = UpscalingPolicy.Mode.fromStoredName(parts[0]);
                // Older v2 profiles stored both values in the same field.
                if (parts.length == 2) profile.upscalingSharpness = requireRange(Integer.parseInt(parts[1]), 0, 100);
                break;
            }
            case "sharpness":
                profile.upscalingSharpness = requireRange(Integer.parseInt(field), 0, 100);
                break;
            case "pacing":
                profile.pacing = requirePacing(field);
                break;
            case "pacing_ultra":
                if (parseBoolean(field) && FramePacingChoice.LATENCY.equals(profile.pacing)) {
                    profile.pacing = FramePacingChoice.ULTRA;
                }
                break;
            case "real_vrr":
            case "host_times":
            case "newest":
                // Retired keys kept readable from older saved profiles.
                parseBoolean(field);
                break;
            case "rtx_hdr":
                profile.rtxHdr = parseEnhancement(field);
                break;
            case "rtx_video":
                profile.rtxVideo = parseEnhancement(field);
                break;
            case "host_audio":
                profile.playHostAudio = parseBoolean(field);
                break;
            case "mute_audio":
                profile.muteAudio = parseBoolean(field);
                break;
            case "usb_auto_forwarding":
                profile.usbAutoForwarding = parseBoolean(field);
                break;
            case "gamepad":
                profile.emulatedController = EmulatedControllerPolicy.requireStored(field);
                break;
            case "sdr10":
                profile.sdr10bit = parseBoolean(field);
                break;
            case "frame_warp":
                profile.frameWarp = parseBoolean(field);
                break;
            case "frame_generation":
                profile.frameGeneration = FrameGenerationChoice.require(field);
                break;
            case "vulkan_render":
                profile.vulkanRender = parseBoolean(field);
                break;
            case "osc":
                profile.onscreenController = parseBoolean(field);
                break;
            case "osc_below":
                profile.oscBelow = parseBoolean(field);
                break;
            case "gyro_fallback":
                profile.gamepadMotionFallback = parseBoolean(field);
                break;
            case "touch_mode":
                profile.touchMode = requireRange(Integer.parseInt(field), 0,
                        com.limelight.binding.input.touch.TouchMode.TOUCHPAD);
                break;
            case "audio":
                profile.audioConfig = requireAudioConfig(field);
                break;
            default:
                // A value a newer build added; this build leaves it to the global settings.
                break;
        }
    }

    private static boolean parseBoolean(String value) {
        if (value.equals("true")) return true;
        if (value.equals("false")) return false;
        throw new IllegalArgumentException("Invalid switch value");
    }

    private static HostStreamProfile deserializeLegacy(String value) {
        boolean nativeResolution = value.endsWith("," + NATIVE);
        if (nativeResolution) {
            value = value.substring(0, value.length() - NATIVE.length() - 1);
        }
        String[] fields = value.split(",", -1);
        if (fields.length != 10 && fields.length != 11 && fields.length != 13) {
            throw new IllegalArgumentException("Invalid host profile");
        }
        return new HostStreamProfile(Integer.parseInt(fields[0]), Integer.parseInt(fields[1]),
                Integer.parseInt(fields[2]), Integer.parseInt(fields[3]), Integer.parseInt(fields[4]),
                PreferenceConfiguration.FormatOption.valueOf(fields[5]),
                Boolean.parseBoolean(fields[6]), Boolean.parseBoolean(fields[7]),
                Boolean.parseBoolean(fields[8]), Boolean.parseBoolean(fields[9]),
                fields.length >= 11 && !fields[10].isEmpty() ? Boolean.parseBoolean(fields[10]) : null,
                fields.length == 13 ? UpscalingPolicy.Mode.fromStoredName(fields[11]) : null,
                fields.length == 13 ? Integer.parseInt(fields[12]) : null, nativeResolution);
    }

    /** Clears decoder/stream-format/renderer/pacing overrides so a crash reset removes any failing video setting. */
    boolean clearVideoCrashFields() {
        boolean changed = nativeResolution != null || width != null || height != null
                || refreshRateX100 != null || codec != null
                || hdr != null || fullRange != null || yuv444 != null
                || vrr != null
                || upscalingMode != null || upscalingSharpness != null
                || pacing != null
                || rtxHdr != null || rtxVideo != null || hdrFormat != null
                || sdr10bit != null || frameWarp != null || frameGeneration != null
                || vulkanRender != null;
        nativeResolution = null;
        width = null;
        height = null;
        refreshRateX100 = null;
        codec = null;
        hdr = null;
        fullRange = null;
        yuv444 = null;
        vrr = null;
        upscalingMode = null;
        upscalingSharpness = null;
        pacing = null;
        rtxHdr = null;
        rtxVideo = null;
        hdrFormat = null;
        sdr10bit = null;
        frameWarp = null;
        frameGeneration = null;
        vulkanRender = null;
        return changed;
    }

    /** This PC's stored values, unread, or null when it has none. */
    static String raw(Context context, String hostUuid) {
        return hostUuid == null ? null : context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE)
                .getString(hostUuid, null);
    }

    public static HostStreamProfile load(Context context, String hostUuid) {
        if (hostUuid == null) {
            return null;
        }
        String value = context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE)
                .getString(hostUuid, null);
        if (value == null) {
            return null;
        }
        HostStreamProfile profile = deserializeLenient(value);
        return profile.isEmpty() ? null : profile;
    }

    public void save(Context context, String hostUuid) {
        if (isEmpty()) {
            reset(context, hostUuid);
            return;
        }
        context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE)
                .edit().putString(hostUuid, serialize()).apply();
        ClientBackupManager.scheduleAutoSyncIfEnabled(context);
    }

    /** As {@link #save}, but waits for the storage. False when it did not take the values; the PC then keeps those it had. */
    boolean saveNow(Context context, String hostUuid) {
        SharedPreferences prefs = context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
        String before = prefs.getString(hostUuid, null);
        if (!prefs.edit().putString(hostUuid, isEmpty() ? null : serialize()).commit()) {
            prefs.edit().putString(hostUuid, before).apply();
            return false;
        }
        ClientBackupManager.scheduleAutoSyncIfEnabled(context);
        return true;
    }

    public static void reset(Context context, String hostUuid) {
        context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE)
                .edit().remove(hostUuid).apply();
        ClientBackupManager.scheduleAutoSyncIfEnabled(context);
    }

    /**
     * Converts a stored profile from before test.11 into one that keeps only the values that
     * differ from {@code global}. Returns the new value, "" when nothing is left, or null when the
     * value is already converted.
     */
    static String migrateToOverrides(String value, PreferenceConfiguration global) {
        if (!isLegacy(value)) {
            return null;
        }
        HostStreamProfile profile = deserializeLegacy(value).keepOnlyDifferencesFrom(global);
        // VRR turns off frame timing on a Rubylight PC; the old screen saved a copy of the global
        // switch with every profile, so it follows the main setting again.
        profile.vrr = null;
        return profile.isEmpty() ? "" : profile.serialize();
    }

    // Applies migrateToOverrides to every saved profile; returns how many changed.
    static int migrateAllToOverrides(Context context, PreferenceConfiguration global) {
        SharedPreferences prefs = context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
        SharedPreferences.Editor editor = prefs.edit();
        int changed = 0;
        for (Map.Entry<String, ?> entry : prefs.getAll().entrySet()) {
            if (!(entry.getValue() instanceof String)) continue;
            try {
                String migrated = migrateToOverrides((String) entry.getValue(), global);
                if (migrated == null) continue;
                if (migrated.isEmpty()) {
                    editor.remove(entry.getKey());
                } else {
                    editor.putString(entry.getKey(), migrated);
                }
                changed++;
            } catch (IllegalArgumentException ignored) {
                // An unreadable profile is left as it is; load() ignores it too.
            }
        }
        if (changed > 0) editor.apply();
        return changed;
    }

    // Test builds 0.4.0 test.6 to test.9 left PC profiles at 1920x1080 on phones whose screen is
    // not 1080p; such a profile becomes native once. Returns the new value, or null to keep it.
    static String migrateToNative(String value) {
        if (!isLegacy(value)) {
            return null;
        }
        HostStreamProfile profile = deserializeLegacy(value);
        if (profile.nativeResolution || profile.width != 1920 || profile.height != 1080) {
            return null;
        }
        return value + "," + NATIVE;
    }

    // Applies migrateToNative to every saved profile; returns how many changed.
    static int migrateAllToNative(Context context) {
        SharedPreferences prefs = context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
        SharedPreferences.Editor editor = prefs.edit();
        int changed = 0;
        for (Map.Entry<String, ?> entry : prefs.getAll().entrySet()) {
            if (!(entry.getValue() instanceof String)) continue;
            try {
                String migrated = migrateToNative((String) entry.getValue());
                if (migrated != null) {
                    editor.putString(entry.getKey(), migrated);
                    changed++;
                }
            } catch (IllegalArgumentException ignored) {
                // An unreadable profile is left as it is; load() ignores it too.
            }
        }
        if (changed > 0) editor.apply();
        return changed;
    }

    /** A copy, for the settings screen's draft. */
    HostStreamProfile copy() {
        return deserializeOverrides(serialize(), true);
    }
}
