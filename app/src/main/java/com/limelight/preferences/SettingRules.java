package com.limelight.preferences;

import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.os.Build;

import com.limelight.R;
import com.limelight.binding.audio.MicProcessing;
import com.limelight.binding.video.DisplayFrameRatePolicy;
import com.limelight.binding.video.DisplayModeChoice;
import com.limelight.binding.video.FramePacingPolicy;
import com.limelight.binding.video.NanoPacer;
import com.limelight.binding.video.PerformanceHudConfig;
import com.limelight.binding.video.PerformanceOverlay;
import com.limelight.binding.video.VideoRendererChoice;

import java.util.HashMap;
import java.util.Map;
import java.util.HashSet;
import java.util.Set;

/**
 * Which settings apply given the others, so the Settings screens can hide the ones that would do
 * nothing (a hidden row keeps its value and comes back in its place). The stream configuration enforces the same overrides when it reads the settings
 * (adaptive refresh and host frame times both replace frame pacing); these only keep the screens honest.
 */
final class SettingRules {
    static final String FRACTIONAL_VSYNC = PreferenceConfiguration.FRACTIONAL_VSYNC_PREF_STRING;
    static final String PHASE_LOCK = PreferenceConfiguration.PHASE_LOCK_PREF_STRING;
    static final String LOW_LATENCY_RELEASE_MODE = PreferenceConfiguration.LOW_LATENCY_RELEASE_MODE_PREF_STRING;
    static final String FRAME_PACING = PreferenceConfiguration.FRAME_PACING_PREF_STRING;
    static final String ADAPTIVE_QUALITY = "adaptive_quality_mode";
    static final String ADAPTIVE_QUALITY_MIN_RESOLUTION = "adaptive_quality_min_resolution";
    static final String ADAPTIVE_QUALITY_MIN_FPS = "adaptive_quality_min_fps";

    private SettingRules() { }

    /**
     * Whether Variable refresh rate is on: chosen, and offered on this device (vrrOffered). A choice
     * saved where it isn't offered is kept, but reads as off there.
     */
    static boolean vrrOn(Context context, SharedPreferences prefs) {
        return prefs.getBoolean(PreferenceConfiguration.VRR_PREF_STRING, false) &&
                DisplayFrameRatePolicy.vrrOffered(context);
    }

    /** Frame pacing decides how frames are shown unless adaptive refresh takes over. */
    static boolean framePacingApplies(Context context, SharedPreferences prefs) {
        return !vrrOn(context, prefs);
    }

    /**
     * Render through Vulkan, Frame Warp, Smooth over lost frames or Frame generation, whichever puts frames through the Vulkan
     * renderer (VideoRendererChoice), as the title of its setting; 0 when none does. Before Android 10 none runs.
     */
    static int vulkanPathTitle(Context context, SharedPreferences prefs) {
        if (android.os.Build.VERSION.SDK_INT < VideoRendererChoice.MIN_SDK) return 0;
        if (prefs.getBoolean(PreferenceConfiguration.VULKAN_RENDER_PREF_STRING, false)) return R.string.title_vulkan_render;
        if (prefs.getBoolean(PreferenceConfiguration.FRAME_WARP_PREF_STRING, false)) {
            return R.string.title_frame_warp;
        }
        if (prefs.getBoolean(PreferenceConfiguration.MOTION_COVER_PREF_STRING, false)) {
            return R.string.title_motion_cover;
        }
        // PreferenceConfiguration.generatesFrames; PyroWave draws them in its own renderer.
        boolean generates = FrameGenerationChoice.fromPreference(
                prefs.getString(PreferenceConfiguration.FRAME_GENERATION_PREF_STRING, null)).on();
        return generates && !pyroWaveChosen(prefs) && !vrrOn(context, prefs) && !showsAsTheyCome(prefs) ?
                R.string.title_frame_generation : 0;
    }

    /** The codec's name in tags; it reads the same in every language. */
    private static final String PYROWAVE = "PyroWave";

    /** The switches whose summary says why they do nothing ({@link #unusedReason}); they have no other summary. */
    static final java.util.Set<String> TAGGED_SWITCHES = new java.util.HashSet<>(java.util.Arrays.asList(
            PreferenceConfiguration.THERMAL_PROTECTION_PREF_STRING,
            "checkbox_onscreen_own_player", FRACTIONAL_VSYNC, PHASE_LOCK,
            PreferenceConfiguration.HDR_MAX_BRIGHTNESS_PREF_STRING, "checkbox_mute_on_focus_loss",
            PreferenceConfiguration.DARKEN_SECOND_SCREEN_PREF_STRING));

    /**
     * Why a row does nothing with the other settings as they are, or null. A setting that works only in some setups
     * says so where it does nothing (client/AGENTS.md): a switch in its summary, a list in its value line.
     */
    static String unusedReason(Context context, String key, SharedPreferences prefs) {
        switch (key) {
            case PreferenceConfiguration.THERMAL_PROTECTION_PREF_STRING: {
                // Heat acts through a controller that follows it (GameAdaptation.heatEasesLoad).
                // A PC's own choice in the stream menu can still turn one on.
                String lower = AutoBitrateChoice.read(prefs);
                boolean quality = qualityLimitsApply(prefs);
                if (quality || AutoBitrateChoice.SOONER.equals(lower)) return null;
                String sooner = context.getString(R.string.title_seekbar_bitrate) + " › "
                        + context.getString(R.string.bitrate_mode_sooner);
                return context.getString(R.string.tag_unused_without_any, sooner,
                        context.getString(R.string.title_adaptive_quality_setting));
            }
            case PreferenceConfiguration.FRAME_GENERATION_PREF_STRING:
                if (!FrameGenerationChoice.fromPreference(prefs.getString(key, null)).on()) return null;
                // Every frame shows as it comes there, which leaves no refresh to fill. PyroWave's renderer paces them
                // on the PC's frame times instead and knows which are free (PreferenceConfiguration.generatesFrames).
                if (vrrOn(context, prefs)) return pyroWaveChosen(prefs) ? null : unusedWith(context, R.string.title_vrr);
                return showsAsTheyCome(prefs) ? unusedWith(context, FramePacingChoice.isUltra(FramePacingChoice.read(prefs)) ?
                        R.string.pacing_ultra : R.string.pacing_latency) : null;
            case PreferenceConfiguration.HEVC_LOW_LATENCY_MODE_PREF_STRING:
            case PreferenceConfiguration.AV1_LOW_LATENCY_MODE_PREF_STRING:
                // The flags still apply to benchmarks, so leave a revealed override editable.
                String codec = prefs.getString(PreferenceConfiguration.VIDEO_FORMAT_PREF_STRING, "auto");
                boolean hevc = PreferenceConfiguration.HEVC_LOW_LATENCY_MODE_PREF_STRING.equals(key);
                return "auto".equals(codec) || (hevc ? "forceh265" : "forceav1").equals(codec) ? null
                        : context.getString(R.string.tag_unused_without, hevc ? "HEVC" : "AV1");
            case HdrFormatChoice.PREF_KEY:
            case PreferenceConfiguration.HDR_MAX_BRIGHTNESS_PREF_STRING:
                return prefs.getBoolean("checkbox_enable_hdr", false) ? null :
                        unusedWithout(context, R.string.title_enable_hdr);
            case "adaptive_quality_mode":
                // GameAdaptation.supportsAdaptiveQuality: PyroWave streams have no automatic quality.
                return pyroWaveChosen(prefs) && !"off".equals(prefs.getString(key, "off")) ?
                        context.getString(R.string.tag_unused_with, PYROWAVE) : null;
            case "checkbox_onscreen_own_player":
                // ControllerHandler.onscreenOwnsPlayerOne: L3 and R3 alone only join a pad.
                return prefs.getBoolean("checkbox_only_show_L3R3", false) ? unusedWith(context, R.string.title_only_l3r3) : null;
            case "checkbox_mute_on_focus_loss":
                // GameConnection.renderers: muted audio plays nothing to silence.
                return prefs.getBoolean("checkbox_mute_audio", false)
                        ? context.getString(R.string.tag_unused_with, SwitchPairChoice.soundDestinationLabel(context, prefs)) : null;
            case PreferenceConfiguration.DARKEN_SECOND_SCREEN_PREF_STRING:
                // Dual screen mode streams to the second panel instead of leaving it unused.
                return prefs.getBoolean("checkbox_dual_screen", false) ? unusedWith(context, R.string.title_checkbox_dual_screen) : null;
            case PreferenceConfiguration.AUDIO_PASSTHROUGH_FORMAT_PREF_STRING:
                // NvConnectionAudio.passthrough: muted audio asks for nothing to pass through.
                return prefs.getBoolean("checkbox_mute_audio", false) && !FoldedChoice.AUDIO_PASSTHROUGH.isOff(prefs)
                        ? context.getString(R.string.tag_unused_with, SwitchPairChoice.soundDestinationLabel(context, prefs)) : null;
            case PreferenceConfiguration.SOUND_BUFFER_PREF_STRING:
                // Only negotiated Dolby bypasses the buffer. Any requested format can fall back to Opus.
                return prefs.getBoolean(PreferenceConfiguration.MUTE_AUDIO_PREF_STRING, false)
                        ? context.getString(R.string.tag_unused_with, SwitchPairChoice.soundDestinationLabel(context, prefs)) : null;
            case PreferenceConfiguration.DIRECT_TO_SCREEN_PREF_STRING:
                DirectToScreen direct = PreferenceConfiguration.readDirectToScreen(prefs);
                if (direct == DirectToScreen.OFF) return null;
                // Fastest cannot use a front buffer with Balanced. PyroWave falls back to the
                // same direct layer as On, subject to all the same presentation constraints.
                if (direct == DirectToScreen.ON || (pyroWaveChosen(prefs)
                        && FramePacingChoice.BALANCED.equals(FramePacingChoice.read(prefs)))) {
                    // PyroWave's renderer alone has the layer, for its own pictures at once or in Balanced
                    // (PyroWavePresentTiming::usesLayer and Renderer::directAllowed).
                    if (!pyroWaveChosen(prefs)) return context.getString(R.string.tag_unused_without, PYROWAVE);
                    if (android.os.Build.VERSION.SDK_INT < android.os.Build.VERSION_CODES.S) {
                        return context.getString(R.string.controller_test_needs_android_12);
                    }
                    if (vrrOn(context, prefs)) return unusedWith(context, R.string.title_vrr);
                    if (prefs.getBoolean(PreferenceConfiguration.FRAME_WARP_PREF_STRING, false)) {
                        return unusedWith(context, R.string.title_frame_warp);
                    }
                    String pacing = FramePacingChoice.read(prefs);
                    if (FramePacingChoice.ULTRA.equals(pacing)) return null;
                    if (!FramePacingChoice.BALANCED.equals(pacing)) {
                        return unusedWith(context, FramePacingChoice.LATENCY.equals(pacing) ? R.string.pacing_latency :
                                FramePacingChoice.CAP_FPS.equals(pacing) ? R.string.pacing_balanced_alt :
                                R.string.pacing_smoothness);
                    }
                    // Balanced then goes by the PC's frame times (FramePacingPolicy.pacesOffReportedRefresh).
                    if (unlockedExceedsDisplayRefresh(context, prefs)) return unusedWith(context, R.string.title_unlock_fps);
                    return FrameGenerationChoice.fromPreference(
                            prefs.getString(PreferenceConfiguration.FRAME_GENERATION_PREF_STRING, null)).on() ?
                            unusedWith(context, R.string.title_frame_generation) : null;
                }
                if (android.os.Build.VERSION.SDK_INT < VideoRendererChoice.MIN_SDK) {
                    return context.getString(R.string.vulkan_reason_api);
                }
                if (!pyroWaveChosen(prefs) && !prefs.getBoolean(PreferenceConfiguration.VULKAN_RENDER_PREF_STRING, false)) {
                    return unusedWithout(context, R.string.title_vulkan_render);
                }
                if (vrrOn(context, prefs)) return unusedWith(context, R.string.title_vrr);
                return showsAsTheyCome(prefs) ? null : unusedWithout(context, R.string.pacing_latency);
            case FRACTIONAL_VSYNC:
                // Adaptive refresh and the pacings that place frames themselves hold nothing
                // (fractionalVsyncApplies); with VRR off, ARR panels pin a fixed mode (nightjar#382).
                if (vrrOn(context, prefs)) return unusedWith(context, R.string.title_vrr);
                // The Vulkan renderer uses its own FramePacer (without checkbox_fractional_vsync),
                // and Frame Warp shows a held frame at the next refresh once the PC's model is locked
                // (GlesUpscaler.drawFrame): neither reads Fractional V-Sync.
                int vulkan = vulkanPathTitle(context, prefs);
                if (vulkan != 0) return unusedWith(context, vulkan);
                if (!fractionalVsyncApplies(context, prefs)) {
                    return context.getString(R.string.tag_unused_with, StreamSettings.entryFor(context,
                            R.array.frame_pacing_choice_names, R.array.frame_pacing_choice_values, FramePacingChoice.read(prefs)));
                }
                int activeRelease = activeNonStandardReleaseMode(context, prefs);
                if (activeRelease != PreferenceConfiguration.LOW_LATENCY_RELEASE_STANDARD) {
                    return unusedWith(context, releaseModeTitleRes(activeRelease));
                }
                if (!prefs.getBoolean(PHASE_LOCK, PreferenceConfiguration.DEFAULT_PHASE_LOCK)) {
                    return unusedWithout(context, R.string.title_phase_lock);
                }
                return vsyncRefreshReason(context, prefs, key);
            case PHASE_LOCK: {
                if (vrrOn(context, prefs)) return unusedWith(context, R.string.title_vrr);
                int phaseVulkan = vulkanPathTitle(context, prefs);
                if (phaseVulkan != 0) return unusedWith(context, phaseVulkan);
                if (pyroWaveChosen(prefs)) return context.getString(R.string.tag_unused_with, PYROWAVE);
                if (!"off".equals(prefs.getString("upscaling_mode", "off"))) {
                    return unusedWith(context, R.string.title_upscaling);
                }
                int phaseRelease = activeNonStandardReleaseMode(context, prefs);
                if (phaseRelease == PreferenceConfiguration.LOW_LATENCY_RELEASE_IMMEDIATE
                        || phaseRelease == PreferenceConfiguration.LOW_LATENCY_RELEASE_FAST_VSYNC) {
                    return unusedWith(context, releaseModeTitleRes(phaseRelease));
                }
                return null;
            }
            case LOW_LATENCY_RELEASE_MODE: {
                int mode = PreferenceConfiguration.readLowLatencyReleaseMode(prefs);
                if (mode == PreferenceConfiguration.LOW_LATENCY_RELEASE_STANDARD) return null;
                if (vrrOn(context, prefs)) return unusedWith(context, R.string.title_vrr);
                int releaseVulkan = vulkanPathTitle(context, prefs);
                if (releaseVulkan != 0) return unusedWith(context, releaseVulkan);
                if (pyroWaveChosen(prefs)) return context.getString(R.string.tag_unused_with, PYROWAVE);
                if (!"off".equals(prefs.getString("upscaling_mode", "off"))) {
                    return unusedWith(context, R.string.title_upscaling);
                }
                if (!showsAsTheyCome(prefs)) {
                    return unusedWithout(context, R.string.pacing_latency);
                }
                // The other two make frames wait (PreferenceConfiguration.releaseMode).
                if (mode != PreferenceConfiguration.LOW_LATENCY_RELEASE_IMMEDIATE &&
                        FramePacingChoice.ULTRA.equals(FramePacingChoice.read(prefs))) {
                    return unusedWith(context, R.string.pacing_ultra);
                }
                if (mode != PreferenceConfiguration.LOW_LATENCY_RELEASE_HOST_TIMING
                        && unlockedExceedsDisplayRefresh(context, prefs)) {
                    return unusedWith(context, R.string.title_unlock_fps);
                }
                if (mode == PreferenceConfiguration.LOW_LATENCY_RELEASE_FAST_VSYNC) {
                    return vsyncRefreshReason(context, prefs, key);
                }
                return null;
            }
            default:
                return null;
        }
    }

    static String unusedWith(Context context, int title) {
        return context.getString(R.string.tag_unused_with, context.getString(title));
    }

    private static String unusedWithout(Context context, int title) {
        return context.getString(R.string.tag_unused_without, context.getString(title));
    }

    /** Low latency and Ultra low latency: frames go to the screen as they come. */
    static boolean showsAsTheyCome(SharedPreferences prefs) {
        String pacing = FramePacingChoice.read(prefs);
        return FramePacingChoice.LATENCY.equals(pacing) || FramePacingChoice.ULTRA.equals(pacing);
    }

    /**
     * Fractional V-Sync holds Low latency frames for their turn; Ultra low latency holds none. Balanced shows a stream at a half
     * to a quarter of the refresh from the vsync callback, at that cadence already, where no phase
     * report is sent (FramePacingPolicy.balancedPacesOnVsync); Smoothest and FPS-capped pacing hold
     * an early frame for its turn without it (MediaCodecDecoderRenderer.smoothDisplayNs), and the PC's
     * frame times and adaptive refresh show frames without it.
     */
    static boolean fractionalVsyncApplies(Context context, SharedPreferences prefs) {
        return framePacingApplies(context, prefs) && FramePacingChoice.LATENCY.equals(FramePacingChoice.read(prefs));
    }

    /**
     * Both V-Sync tags refer to the mode the stream would choose, even if it differs from the current
     * refresh. With Reduce refresh rate, Android chooses the mode and Settings cannot predict it.
     */
    private static String vsyncRefreshReason(Context context, SharedPreferences prefs, String key) {
        if (prefs.getBoolean(PreferenceConfiguration.REDUCE_REFRESH_RATE_PREF_STRING, false)) return null;
        android.view.Display display = PreferenceConfiguration.activeDisplay(context);
        if (display == null) return null;
        int fps, width, height;
        try {
            fps = Integer.parseInt(prefs.getString(PreferenceConfiguration.FPS_PREF_STRING, PreferenceConfiguration.DEFAULT_FPS));
            String resolution = PreferenceConfiguration.streamResolution(context, prefs);
            width = PreferenceConfiguration.getWidthFromResolutionString(resolution);
            height = PreferenceConfiguration.getHeightFromResolutionString(resolution);
        } catch (RuntimeException e) {
            return null;
        }
        if (fps <= 0) return null;
        android.view.Display.Mode current = display.getMode();
        android.view.Display.Mode[] supported = display.getSupportedModes();
        DisplayModeChoice.Mode[] candidates = new DisplayModeChoice.Mode[supported.length];
        for (int i = 0; i < supported.length; i++) {
            candidates[i] = new DisplayModeChoice.Mode(supported[i].getPhysicalWidth(), supported[i].getPhysicalHeight(),
                    supported[i].getRefreshRate());
        }
        int chosen = DisplayModeChoice.choose(new DisplayModeChoice.Mode(current.getPhysicalWidth(), current.getPhysicalHeight(),
                        current.getRefreshRate()), candidates, width, height, fps, false,
                PreferenceConfiguration.isNativeResolution(width, height), false);
        float refreshHz = chosen < 0 ? current.getRefreshRate() : supported[chosen].getRefreshRate();
        if (LOW_LATENCY_RELEASE_MODE.equals(key)) {
            // Fast V-Sync needs a 1:1 match.
            if (!(refreshHz > 0f) || NanoPacer.matchesOneToOneRate(fps, refreshHz)) return null;
            return context.getString(R.string.tag_unused_fast_vsync_rate);
        }
        // Fractional V-Sync needs two to four refreshes per frame. Below the requested
        // frame rate Android chooses the refresh, so leave the tag off.
        if (!(refreshHz >= fps || DisplayModeChoice.isRefreshRateEqualMatch(refreshHz, fps))) return null;
        if (FramePacingPolicy.refreshesPerFrame(refreshHz, fps, false, true) > 1) return null;
        boolean switched = Math.abs(refreshHz - current.getRefreshRate()) > 0.01f;
        return context.getString(switched ? R.string.tag_unused_refresh_switched : R.string.tag_unused_refresh,
                Math.round(refreshHz));
    }

    private static int activeNonStandardReleaseMode(Context context, SharedPreferences prefs) {
        int mode = PreferenceConfiguration.readLowLatencyReleaseMode(prefs);
        if (mode == PreferenceConfiguration.LOW_LATENCY_RELEASE_STANDARD) {
            return PreferenceConfiguration.LOW_LATENCY_RELEASE_STANDARD;
        }
        return unusedReason(context, LOW_LATENCY_RELEASE_MODE, prefs) == null
                ? mode : PreferenceConfiguration.LOW_LATENCY_RELEASE_STANDARD;
    }

    private static int releaseModeTitleRes(int mode) {
        switch (mode) {
            case PreferenceConfiguration.LOW_LATENCY_RELEASE_HOST_TIMING:
                return R.string.low_latency_release_host_timing;
            case PreferenceConfiguration.LOW_LATENCY_RELEASE_FAST_VSYNC:
                return R.string.low_latency_release_fast_vsync;
            case PreferenceConfiguration.LOW_LATENCY_RELEASE_IMMEDIATE:
                return R.string.low_latency_release_immediate;
            default:
                return R.string.low_latency_release_standard;
        }
    }

    /**
     * Whether {@code checkbox_unlock_fps} requests a frame rate above the active display's
     * reported max refresh, which forces {@code HostFrameClock} and bypasses Fast V-Sync / Immediate.
     */
    private static boolean unlockedExceedsDisplayRefresh(Context context, SharedPreferences prefs) {
        if (!prefs.getBoolean(PreferenceConfiguration.UNLOCK_FPS_STRING, false)) return false;
        android.view.Display display = PreferenceConfiguration.activeDisplay(context);
        if (display == null) return false;
        int fps, width, height;
        try {
            fps = Integer.parseInt(prefs.getString(PreferenceConfiguration.FPS_PREF_STRING, PreferenceConfiguration.DEFAULT_FPS));
            String resolution = PreferenceConfiguration.streamResolution(context, prefs);
            width = PreferenceConfiguration.getWidthFromResolutionString(resolution);
            height = PreferenceConfiguration.getHeightFromResolutionString(resolution);
        } catch (RuntimeException e) {
            return false;
        }
        if (fps <= 0) return false;
        float reportedMaxHz = Math.max(
                DisplayFrameRatePolicy.maxRefreshRate(display, width, height),
                display.getRefreshRate());
        return DisplayFrameRatePolicy.unlockedExceedsDisplayRefresh(true, fps * 1000, reportedMaxHz);
    }

    /**
     * The Vulkan renderer (explicit Vulkan or Frame Warp) scales the picture itself and replaces
     * the upscaler, so upscaling rows do nothing while either path is active on Android 10+. PyroWave has its own
     * renderer, which upscales whatever they say (MediaCodecDecoderRenderer.setup).
     */
    static boolean upscalingApplies(Context context, SharedPreferences prefs) {
        return pyroWaveChosen(prefs) || vulkanPathTitle(context, prefs) == 0;
    }

    /**
     * A chosen upscaler stays in the list and says that Vulkan renders: a stream that cannot use Vulkan falls back and
     * upscales after all. Off has nothing to say there.
     */
    static boolean upscalingShown(Context context, SharedPreferences prefs) {
        return upscalingApplies(context, prefs) || !"off".equals(prefs.getString(PreferenceConfiguration.UPSCALING_PREF_STRING, "off"));
    }

    /** Only FSR and SGSR sharpen; Off and Smooth have nothing to adjust. */
    static boolean upscalingUsesSharpness(Context context, SharedPreferences prefs) {
        return upscalingApplies(context, prefs) && sharpeningChosen(prefs);
    }

    private static boolean sharpeningChosen(SharedPreferences prefs) {
        String mode = prefs.getString(PreferenceConfiguration.UPSCALING_PREF_STRING, "off");
        return "fsr1".equals(mode) || "sgsr1".equals(mode);
    }

    /** The lowest resolution and frame rate only matter while automatic quality runs. */
    static boolean qualityLimitsApply(SharedPreferences prefs) {
        return !pyroWaveChosen(prefs) && !"off".equals(prefs.getString(ADAPTIVE_QUALITY, "off"));
    }

    /** Passthrough needs Android 10 or later to tell which formats the audio output plays as is. */
    static boolean audioPassthroughApplies(int sdk) {
        return sdk >= android.os.Build.VERSION_CODES.Q;
    }

    /**
     * Whether this device has mobile data, asked per device at runtime. Rows about mobile data show only there,
     * or where a value set earlier still acts, so it can be seen and undone.
     */
    static boolean hasMobileData(Context context) {
        return context.getPackageManager().hasSystemFeature(PackageManager.FEATURE_TELEPHONY);
    }

    /** Bitrate on mobile data shows where there is mobile data, or while a cap set earlier still acts. */
    static boolean mobileBitrateShown(Context context, SharedPreferences prefs) {
        return hasMobileData(context)
                || !"0".equals(prefs.getString(PreferenceConfiguration.MOBILE_BITRATE_PREF_STRING, "0"));
    }

    private static boolean pyroWaveChosen(SharedPreferences prefs) {
        return "forcepyrowave".equals(prefs.getString("video_format", "auto"));
    }

    /**
     * Sharper colored text works with every codec: with PyroWave it asks for PyroWave's own 4:4:4 where the PC and
     * this device offer it, beside the native and packed 4:4:4 the other codecs use.
     */
    static boolean sharpColorApplies(SharedPreferences prefs) {
        return true;
    }

    /** Less color banding is 10-bit SDR: not with PyroWave, and HDR is 10-bit already. */
    static boolean sdr10Applies(SharedPreferences prefs) {
        return !pyroWaveChosen(prefs) && !prefs.getBoolean("checkbox_enable_hdr", false);
    }

    /** Video position moves a picture that leaves room: Fit, Safe fit or 1:1 pixels. */
    static boolean videoAlignmentApplies(SharedPreferences prefs) {
        int mode = com.limelight.ui.VideoScaling.resolve(prefs.getString(com.limelight.ui.VideoScaling.PREF, null),
                prefs.getBoolean(com.limelight.ui.VideoScaling.STRETCH_PREF, false));
        return !com.limelight.ui.VideoScaling.coversArea(mode);
    }

    /** The PC renders at a scale of the stream only on its virtual display: a Display arrangement that asks for one. */
    static boolean virtualDisplayScaleApplies(SharedPreferences prefs) {
        return DisplayArrangementChoice.virtualDisplay(DisplayArrangementChoice.readMain(prefs));
    }

    /** Controllers is not Off: the controller rows apply. */
    static boolean controllersOn(SharedPreferences prefs) {
        return ControllersChoice.read(prefs) != ControllersChoice.OFF;
    }

    /** The microphone's rows, while it is sent. */
    static boolean micOn(SharedPreferences prefs) {
        return prefs.getBoolean(PreferenceConfiguration.ENABLE_MIC_PREF_STRING, false);
    }

    /** Where the overlay sits, while it is shown. */
    static boolean overlayOn(SharedPreferences prefs) {
        return OverlayChoice.read(prefs) != 0;
    }

    static final String OVERLAY_POSITION = "performance_overlay_position";
    static final String OVERLAY_SIZE = PreferenceConfiguration.OVERLAY_SIZE_PREF_STRING;
    static final String OVERLAY_OPACITY = PreferenceConfiguration.OVERLAY_OPACITY_PREF_STRING;
    static final String HUD_CUSTOMIZE = "performance_overlay_customize";

    /** The setting to visit to make a row available. A grey row stays even at its default. */
    static final class Block {
        final String parent;
        final Reason reason;
        final boolean hideDefault;

        Block(String parent, Reason reason, boolean hideDefault) {
            this.parent = parent;
            this.reason = reason;
            this.hideDefault = hideDefault;
        }

        String text(Context context) {
            return reason.text(context);
        }
    }

    private interface Rule {
        Block check(Context context, SharedPreferences prefs);
    }

    private static final Map<String, Rule> RULES = new HashMap<>();

    private static void rule(Rule rule, String... keys) {
        for (String key : keys) RULES.put(key, rule);
    }

    private static Block needs(String key, int title) {
        return new Block(key, c -> unusedWithout(c, title), true);
    }

    private static final Block CONTROLLERS_OFF = needs(StreamSettings.CONTROLLERS_KEY, R.string.title_controllers);
    private static final Block OSC_OFF = needs(PreferenceConfiguration.ONSCREEN_CONTROLLER_PREF_STRING,
            R.string.title_checkbox_show_onscreen_controls);
    private static final Block OVERLAY_OFF = needs(OverlayChoice.ENABLED_KEY, R.string.title_performance_overlay);
    private static final Block ONLY_STICKS = new Block(PreferenceConfiguration.ONLY_L3_R3_PREF_STRING,
            c -> unusedWith(c, R.string.title_only_l3r3), false);

    private static Block compactInfoBlock(SharedPreferences prefs) {
        // The second screen can show its own overlay without saving a change to the main one.
        if (prefs.getBoolean("checkbox_dual_screen", false)) return null;
        int overlay = OverlayChoice.read(prefs);
        if (overlay == 0) return OVERLAY_OFF;
        String mode = OverlayChoice.MODES[overlay - 1];
        // GameOverlays draws a custom HUD instead of the selected mode, except in Debug.
        PerformanceHudConfig hud = PerformanceHudConfig.load(prefs);
        if (!PerformanceOverlay.MODE_DEBUG.equals(mode) && !hud.isDefaultContentPresentation()) {
            return hud.style == PerformanceHudConfig.Style.STANDARD ? null : needs(HUD_CUSTOMIZE, R.string.hud_style_standard);
        }
        return PerformanceOverlay.MODE_COMPACT.equals(mode) ? null : needs(OverlayChoice.ENABLED_KEY, R.string.overlay_compact);
    }

    static {
        rule((c, p) -> sdr10Applies(p) ? null : pyroWaveChosen(p)
                        ? new Block("video_format", ctx -> ctx.getString(R.string.tag_unused_with, PYROWAVE), true)
                        : new Block("checkbox_enable_hdr", ctx -> unusedWith(ctx, R.string.title_enable_hdr), true),
                PreferenceConfiguration.ENABLE_SDR10_PREF_STRING);
        rule((c, p) -> framePacingApplies(c, p) ? null
                        : new Block(PreferenceConfiguration.VRR_PREF_STRING, ctx -> unusedWith(ctx, R.string.title_vrr), true),
                FRAME_PACING, LowerRefreshChoice.REDUCE_REFRESH_RATE);
        rule((c, p) -> {
            if (upscalingShown(c, p)) return null;
            int title = vulkanPathTitle(c, p);
            String parent = title == R.string.title_frame_warp ? PreferenceConfiguration.FRAME_WARP_PREF_STRING
                    : title == R.string.title_motion_cover ? PreferenceConfiguration.MOTION_COVER_PREF_STRING
                    : title == R.string.title_frame_generation ? PreferenceConfiguration.FRAME_GENERATION_PREF_STRING
                    : PreferenceConfiguration.VULKAN_RENDER_PREF_STRING;
            return new Block(parent, ctx -> unusedWith(ctx, title), true);
        }, PreferenceConfiguration.UPSCALING_PREF_STRING);
        rule((c, p) -> videoAlignmentApplies(p) ? null : new Block(com.limelight.ui.VideoScaling.PREF,
                ctx -> ctx.getString(R.string.tag_unused_with, ctx.getResources().getStringArray(R.array.video_scaling_modes)[
                        StreamSettingsSearchAndSummaries.storedVideoScaling(p)]), true), "video_alignment");
        rule((c, p) -> virtualDisplayScaleApplies(p) ? null
                : needs(StreamSettings.HOST_DISPLAY_KEY, R.string.host_feature_virtual_display),
                PreferenceConfiguration.VIRTUAL_DISPLAY_SCALE_PREF_STRING);
        rule((c, p) -> controllersOn(p) ? null : CONTROLLERS_OFF,
                "checkbox_flip_face_buttons", "list_gamepad_quit_combo", "seekbar_deadzone", "seekbar_stick_outer_deadzone",
                "controller_stick_calibration", "seekbar_trigger_deadzone", "checkbox_gamepad_motion_sensors", "gyro_mapping_profiles",
                "list_rumble_feel", PreferenceConfiguration.EMULATED_CONTROLLER_PREF_STRING, "checkbox_mouse_emulation",
                "gamepad_radial_wheel", "checkbox_gamepad_touchpad_as_mouse", "controller_shortcuts_help", "controller_shortcut_combos",
                "controller_button_combos",
                "list_gamepad_menu_combo", "list_guide_menu_hold", "back_button", "list_stream_menu_button_y",
                "list_stream_menu_button_x", "list_stream_menu_button_lb", "list_stream_menu_button_rb");
        rule((c, p) -> !controllersOn(p) ? CONTROLLERS_OFF : p.getBoolean("gamepad_radial_wheel", false) ? null
                        : needs("gamepad_radial_wheel", R.string.title_gamepad_radial_wheel),
                PreferenceConfiguration.GAMEPAD_RADIAL_WHEEL_BUTTON_PREF_STRING, "radial_wheel_places");
        rule((c, p) -> !controllersOn(p) ? CONTROLLERS_OFF : p.getBoolean("checkbox_mouse_emulation", true) ? null
                        : needs("checkbox_mouse_emulation", R.string.title_checkbox_mouse_emulation),
                "analog_scrolling", "checkbox_mouse_emulation_fixed_step", PreferenceConfiguration.MOUSE_EMULATION_SENSITIVITY_PREF_STRING);
        rule((c, p) -> p.getBoolean("checkbox_usb_driver", true) ? null : needs("checkbox_usb_driver", R.string.title_checkbox_xb1_driver),
                "checkbox_usb_bind_all");
        rule((c, p) -> p.getBoolean("checkbox_usb_dualsense", false) ? null : needs("checkbox_usb_dualsense", R.string.title_usb_dualsense),
                "checkbox_usb_dualsense_haptics");
        rule((c, p) -> micOn(p) ? null : needs(PreferenceConfiguration.ENABLE_MIC_PREF_STRING, R.string.title_checkbox_enable_mic),
                "checkbox_mic_button", PreferenceConfiguration.MIC_ECHO_PREF_STRING, PreferenceConfiguration.MIC_NOISE_PREF_STRING,
                PreferenceConfiguration.MIC_AUTO_GAIN_PREF_STRING, "seekbar_mic_gain", PreferenceConfiguration.MIC_ALLOW_BLUETOOTH_PREF_STRING);
        rule((c, p) -> p.getBoolean(PreferenceConfiguration.AUDIO_HAPTICS_PREF_STRING, false) ? null
                        : needs(PreferenceConfiguration.AUDIO_HAPTICS_PREF_STRING, R.string.title_checkbox_audio_haptics),
                PreferenceConfiguration.AUDIO_HAPTICS_SCENE_PREF_STRING, PreferenceConfiguration.AUDIO_HAPTICS_TARGET_PREF_STRING,
                PreferenceConfiguration.AUDIO_HAPTICS_INTENSITY_PREF_STRING, PreferenceConfiguration.AUDIO_HAPTICS_NOISE_GATE_PREF_STRING);
        rule((c, p) -> p.getBoolean("checkbox_enable_hdr", false) ? null : needs("checkbox_enable_hdr", R.string.title_enable_hdr),
                HdrFormatChoice.PREF_KEY, PreferenceConfiguration.HDR_WINDOW_COLOR_MODE_PREF_STRING);
        rule((c, p) -> overlayOn(p) || p.getBoolean("checkbox_dual_screen", false) ? null
                        : OVERLAY_OFF,
                OVERLAY_POSITION, OVERLAY_SIZE, OVERLAY_OPACITY, HUD_CUSTOMIZE);
        rule((c, p) -> compactInfoBlock(p), PreferenceConfiguration.COMPACT_OVERLAY_DEVICE_INFO_PREF_STRING);
        rule((c, p) -> onScreenControlsOn(p) ? null : OSC_OFF,
                PreferenceConfiguration.OSC_BELOW_PREF_STRING, "checkbox_vibrate_osc", "checkbox_only_show_L3R3", PreferenceConfiguration.OSC_STEAM_CONTROLS_PREF_STRING,
                "seekbar_osc_opacity", "reset_osc");
        rule((c, p) -> !onScreenControlsOn(p) ? OSC_OFF : p.getBoolean("checkbox_only_show_L3R3", false)
                        ? new Block("checkbox_only_show_L3R3", ctx -> unusedWith(ctx, R.string.title_only_l3r3), true) : null,
                PreferenceConfiguration.OSC_STICK_MODE_PREF_STRING, PreferenceConfiguration.OSC_STICK_DEADZONE_PREF_STRING,
                "checkbox_show_guide_button", "checkbox_show_touchpad_button");
        rule((c, p) -> {
            if (!onScreenControlsOn(p)) return OSC_OFF;
            if (p.getBoolean("checkbox_only_show_L3R3", false)) {
                return ONLY_STICKS;
            }
            return ControllersChoice.read(p) == ControllersChoice.PLAYER_EACH ? null
                    : new Block(StreamSettings.CONTROLLERS_KEY, ctx -> ctx.getString(R.string.tag_unused_without,
                            ctx.getResources().getStringArray(R.array.controllers_names)[ControllersChoice.PLAYER_EACH]), false);
        }, PreferenceConfiguration.ONSCREEN_OWN_PLAYER_PREF_STRING);
        rule((c, p) -> {
            if (!onScreenControlsOn(p)) return OSC_OFF;
            if (!controllersOn(p)) return new Block(StreamSettings.CONTROLLERS_KEY, CONTROLLERS_OFF.reason, false);
            if (p.getBoolean("checkbox_only_show_L3R3", false)) {
                return ONLY_STICKS;
            }
            return ControllersChoice.read(p) == ControllersChoice.PLAYER_EACH && p.getBoolean("checkbox_onscreen_own_player", false)
                    ? new Block("checkbox_onscreen_own_player", ctx -> unusedWith(ctx, R.string.title_onscreen_own_player), false) : null;
        }, PreferenceConfiguration.OSC_AUTO_HIDE_PREF_STRING);
        // A pad without a gyro can use device motion even with pad sensors off (ControllerSlotRouter).
        // A PC or game can enable that fallback independently, so Gyro button stays editable.
        rule((c, p) -> controllersOn(p) ? null : new Block(StreamSettings.CONTROLLERS_KEY, CONTROLLERS_OFF.reason, false),
                PreferenceConfiguration.GAMEPAD_MOTION_FALLBACK_PREF_STRING);
    }

    static Block blocked(Context context, String key, SharedPreferences prefs) {
        Rule rule = RULES.get(key);
        return rule == null ? null : rule.check(context, prefs);
    }

    private static boolean onScreenControlsOn(SharedPreferences prefs) {
        return prefs.getBoolean(PreferenceConfiguration.ONSCREEN_CONTROLLER_PREF_STRING, false);
    }

    /** "Show debug settings": the Debug section is listed with it on, or while one of its settings is changed. */
    static final String SHOW_DEBUG = "checkbox_show_debug_settings";

    /** Whether the list of sections shows Debug: asked for, or one of its settings is not at its default. */
    static boolean debugShown(Context context, SharedPreferences prefs) {
        if (prefs.getBoolean(SHOW_DEBUG, false)) return true;
        java.util.Map<String, ?> snapshot = null;
        for (String key : xml(context).debugKeys) {
            if (!prefs.contains(key) && !IGDB_SECRET.equals(key)) continue;
            if (snapshot == null && !IGDB_SECRET.equals(key)) snapshot = prefs.getAll();
            if (changed(context, key, prefs, snapshot)) return true;
        }
        return false;
    }

    static final String TRACKPAD_SPEED = "seekbar_trackpad_speed";
    static final String LOCAL_CURSOR_SPEED = "seekbar_local_cursor_speed";
    static final String TRACKPAD_AREA = "list_trackpad_area";
    /** Acceleration strength and Glide length: shown while their switch is on, and left out with it (idle). */
    static final String ACCELERATION_CURVE = "list_trackpad_acceleration_curve";
    static final String MOMENTUM_GLIDE = "list_trackpad_momentum_glide";
    static final String FINGER_TAPS = "checkbox_multi_touch_finger_taps";
    static final String FINGER_TAP_ON_CANCEL = "checkbox_finger_tap_on_cancel";
    static final String PINCH_TO_ZOOM = PreferenceConfiguration.PINCH_TO_ZOOM_PREF_STRING;
    static final String TRACKPAD_SENSITIVITY_X = "seekbar_trackpad_sensitivity_x";
    static final String TRACKPAD_SENSITIVITY_Y = "seekbar_trackpad_sensitivity_y";
    static final String TRACKPAD_SWAP_AXIS = "checkbox_trackpad_swap_axis";
    static final String NATIVE_TOUCHPAD = "checkbox_native_touchpad";
    static final String STYLUS_BUTTON_PRIMARY = PreferenceConfiguration.STYLUS_BUTTON_PRIMARY_PREF_STRING;
    static final String STYLUS_BUTTON_SECONDARY = PreferenceConfiguration.STYLUS_BUTTON_SECONDARY_PREF_STRING;
    static final String STYLUS_BUTTON_TERTIARY = PreferenceConfiguration.STYLUS_BUTTON_TERTIARY_PREF_STRING;
    static final String STYLUS_BUTTON_TAIL = PreferenceConfiguration.STYLUS_BUTTON_TAIL_PREF_STRING;
    static final String MOUSE_SPEED = "seekbar_mouse_speed";
    static final String MOUSE_NAV_BUTTONS = "checkbox_mouse_nav_buttons";
    static final String LOCAL_MOUSE_CURSOR = "checkbox_local_mouse_cursor";
    static final String BACK_AS_META = "checkbox_back_as_meta";
    static final String STEAMGRIDDB = "game_info_steamgriddb";
    static final String IGDB_ID = "game_info_igdb_client_id";
    static final String IGDB_SECRET = "game_info_igdb_client_secret";
    static final String VIBRATE_STRENGTH = "seekbar_vibrate_fallback_strength";
    static final String SCREEN2_RESOLUTION = "list_resolution_screen2";

    /**
     * The rows shown only while this device has what they act on, or the main setting they belong to is on
     * (idle). One whose stored value is not its default stays, saying why it does nothing now (whenReason);
     * search finds the others with that reason, and opening the result shows the row, for a PC or one stream whose own
     * choice makes it act. Settings never reads a PC's, game's or profile's stored values to decide what it shows.
     * Thermal protection, which a PC's or one stream's Automatic bitrate lets act, is always shown with its own tag.
     */
    static final java.util.List<String> WHEN_ROWS = java.util.Arrays.asList(
            PreferenceConfiguration.VIBRATE_ALWAYS_PREF_STRING, VIBRATE_STRENGTH, MOUSE_SPEED, MOUSE_NAV_BUTTONS, LOCAL_MOUSE_CURSOR,
            TRACKPAD_SPEED, LOCAL_CURSOR_SPEED, ACCELERATION_CURVE,
            PreferenceConfiguration.THREE_FINGER_TAP_PREF_STRING, PreferenceConfiguration.FOUR_FINGER_TAP_PREF_STRING,
            PreferenceConfiguration.TRACKPAD_SCROLL_SPEED_PREF_STRING, PreferenceConfiguration.RIGHT_ALT_AS_META_PREF_STRING,
            MOMENTUM_GLIDE, TRACKPAD_AREA, FINGER_TAPS, FINGER_TAP_ON_CANCEL, PINCH_TO_ZOOM, TRACKPAD_SENSITIVITY_X, TRACKPAD_SENSITIVITY_Y, TRACKPAD_SWAP_AXIS, NATIVE_TOUCHPAD,
            STYLUS_BUTTON_PRIMARY, STYLUS_BUTTON_SECONDARY, STYLUS_BUTTON_TERTIARY, STYLUS_BUTTON_TAIL,
            BACK_AS_META, PreferenceConfiguration.SOUND_AS_MEDIA_PREF_STRING, OVERLAY_POSITION, OVERLAY_SIZE, OVERLAY_OPACITY,
            SCREEN2_RESOLUTION,
            PreferenceConfiguration.UPSCALING_SHARPNESS_PREF_STRING,
            PreferenceConfiguration.COMPACT_OVERLAY_DEVICE_INFO_PREF_STRING,
            IGDB_SECRET);

    /**
     * Explain the main settings without locking choices a PC, game, profile, codec fallback or
     * Speakers only can still use. Sound as media also has its own device gate in WHEN_ROWS.
     */
    static final java.util.List<String> NOTE_ROWS = java.util.Arrays.asList(
            ADAPTIVE_QUALITY, ADAPTIVE_QUALITY_MIN_RESOLUTION, ADAPTIVE_QUALITY_MIN_FPS,
            PreferenceConfiguration.HDR_MAX_BRIGHTNESS_PREF_STRING, PreferenceConfiguration.MUTE_ON_FOCUS_LOSS_PREF_STRING,
            PreferenceConfiguration.AUDIO_PASSTHROUGH_FORMAT_PREF_STRING, PreferenceConfiguration.SOUND_BUFFER_PREF_STRING,
            PreferenceConfiguration.AUDIO_OUTPUT_DEVICE_PREF_STRING, PreferenceConfiguration.ENABLE_AUDIO_FX_PREF_STRING);

    /**
     * The decoder probes its own low-latency support and remembers hangs. Display timing follows
     * the actual refresh ratio and host timing support. These are compatibility overrides. Preserve
     * changed values and leave the controls reachable by search, direct links and Show debug settings.
     */
    static final java.util.List<String> AUTOMATIC_ROWS = java.util.Arrays.asList(
            PreferenceConfiguration.HEVC_LOW_LATENCY_MODE_PREF_STRING,
            PreferenceConfiguration.AV1_LOW_LATENCY_MODE_PREF_STRING,
            PreferenceConfiguration.MTK_LOW_LATENCY_MODE_PREF_STRING,
            FRACTIONAL_VSYNC, PHASE_LOCK);

    /** Optional accounts have setup rows only on a deliberate search or a direct link. */
    static String provider(String key) {
        if (STEAMGRIDDB.equals(key)) return "steamgriddb";
        if (IGDB_ID.equals(key) || IGDB_SECRET.equals(key)) return "igdb";
        return null;
    }

    static boolean leavesWhenIdle(String key) {
        return CONDITIONAL_ROWS.contains(key) || provider(key) != null;
    }

    static final Set<String> CONDITIONAL_ROWS = new HashSet<>(RULES.keySet());
    static {
        CONDITIONAL_ROWS.addAll(WHEN_ROWS);
        CONDITIONAL_ROWS.addAll(AUTOMATIC_ROWS);
    }

    static boolean hasParent(String key) {
        return RULES.containsKey(key);
    }

    /** Whether a row that still holds its default can leave the list. */
    static boolean idle(Context context, String key, SharedPreferences prefs, SettingDevices devices) {
        return idle(context, key, prefs, devices, blocked(context, key, prefs));
    }

    static boolean idle(Context context, String key, SharedPreferences prefs, SettingDevices devices, Block block) {
        if (block != null && block.hideDefault) return true;
        // A grey row can still have an independent device requirement, e.g. LE Audio earbuds.
        if (AUTOMATIC_ROWS.contains(key)) return !prefs.getBoolean(SHOW_DEBUG, false);
        // Beside a chosen FSR or SGSR it stays and says why, as Upscaling does (upscalingShown).
        if (PreferenceConfiguration.UPSCALING_SHARPNESS_PREF_STRING.equals(key)) return !sharpeningChosen(prefs);
        return WHEN_ROWS.contains(key) && missing(context, key, prefs, devices) != null;
    }

    /** Whether a tap with three or four fingers does something (GameFingerTouchHandler.handleFingerTapGesture). */
    private static boolean fingerTapChosen(SharedPreferences prefs) {
        return !"none".equals(prefs.getString(PreferenceConfiguration.THREE_FINGER_TAP_PREF_STRING, "keyboard"))
                || !"none".equals(prefs.getString(PreferenceConfiguration.FOUR_FINGER_TAP_PREF_STRING, "none"));
    }

    /** The IGDB client ID, kept apart from the settings (GameInfo.keyPrefs). */
    private static boolean igdbClientIdSet(Context context) {
        return !com.limelight.console.GameInfo.keyPrefs(context)
                .getString(com.limelight.console.GameInfo.KEY_IGDB_ID, "").trim().isEmpty();
    }

    /** Delay loading localized text until a row is shown or found in search. */
    private interface Reason {
        String text(Context context);
    }

    /** The same rule decides whether a row can leave the list and what its explanation says. */
    private static Reason missing(Context context, String key, SharedPreferences prefs, SettingDevices devices) {
        switch (key) {
            case PreferenceConfiguration.VIBRATE_ALWAYS_PREF_STRING:
            case VIBRATE_STRENGTH:
                return prefs.getBoolean("checkbox_vibrate_fallback", false) ? null
                        : c -> unusedWithout(c, R.string.title_checkbox_vibrate_fallback);
            case MOUSE_SPEED:
            case LOCAL_MOUSE_CURSOR:
                // A physical touchpad's pointer moves at the mouse speed and local cursor too (TrackpadContext).
                return devices.mouse() || devices.touchpad() ? null
                        : c -> c.getString(R.string.tag_unused_no_mouse_or_touchpad);
            case MOUSE_NAV_BUTTONS:
                return devices.mouse() ? null : c -> c.getString(R.string.tag_unused_no_mouse);
            case TRACKPAD_SPEED:
            case LOCAL_CURSOR_SPEED:
            case ACCELERATION_CURVE:
            case MOMENTUM_GLIDE:
            case TRACKPAD_AREA:
            case FINGER_TAPS:
            case PINCH_TO_ZOOM:
            case PreferenceConfiguration.THREE_FINGER_TAP_PREF_STRING:
            case PreferenceConfiguration.FOUR_FINGER_TAP_PREF_STRING:
                // Not by the stored touch mode: an external display makes the screen a trackpad whatever it is
                // (GameVideoOutput), the stream menu shows the on-screen controller (whose modern style has a pointer
                // touchpad) without saving it, and the second screen picks its touch mode for its own stream. Only a
                // device without a touch screen has nothing these act on.
                return devices.touchscreen() ? null : c -> c.getString(R.string.tag_unused_no_touchscreen);
            case FINGER_TAP_ON_CANCEL:
                if (!devices.touchscreen()) return c -> c.getString(R.string.tag_unused_no_touchscreen);
                return fingerTapChosen(prefs) ? null : c -> c.getString(R.string.tag_unused_without_any,
                        c.getString(R.string.title_three_finger_tap), c.getString(R.string.title_four_finger_tap));
            case PreferenceConfiguration.TRACKPAD_SCROLL_SPEED_PREF_STRING:
                return devices.touchscreen() || devices.touchpad() ? null
                        : c -> c.getString(R.string.tag_unused_no_touchscreen);
            case TRACKPAD_SENSITIVITY_X:
            case TRACKPAD_SENSITIVITY_Y:
            case TRACKPAD_SWAP_AXIS:
            case NATIVE_TOUCHPAD:
                return devices.touchpad() ? null : c -> c.getString(R.string.tag_unused_no_touchpad);
            case STYLUS_BUTTON_PRIMARY:
            case STYLUS_BUTTON_SECONDARY:
            case STYLUS_BUTTON_TERTIARY:
            case STYLUS_BUTTON_TAIL:
                return devices.stylus() ? null : c -> c.getString(R.string.tag_unused_no_stylus);
            case BACK_AS_META:
            case PreferenceConfiguration.RIGHT_ALT_AS_META_PREF_STRING:
                return devices.keyboard() ? null : c -> c.getString(R.string.tag_unused_no_keyboard);
            case PreferenceConfiguration.SOUND_AS_MEDIA_PREF_STRING:
                return devices.leAudioEarbuds() ? null : c -> c.getString(R.string.tag_unused_no_le_earbuds);
            case SCREEN2_RESOLUTION:
                return prefs.getBoolean("checkbox_dual_screen", false) ? null
                        : c -> unusedWithout(c, R.string.title_checkbox_dual_screen);
            case IGDB_SECRET:
                return igdbClientIdSet(context) ? null : c -> unusedWithout(c, R.string.game_info_igdb_id_title);
            default:
                return null;
        }
    }

    /** Null while the row applies. Sharpness can stay visible even when its renderer is inactive. */
    static String whenReason(Context context, String key, SharedPreferences prefs, SettingDevices devices) {
        Block block = blocked(context, key, prefs);
        if (block != null) return block.text(context);
        if (AUTOMATIC_ROWS.contains(key)) return unusedReason(context, key, prefs);
        if (PreferenceConfiguration.UPSCALING_SHARPNESS_PREF_STRING.equals(key)) {
            if (upscalingUsesSharpness(context, prefs)) return null;
            int vulkan = vulkanPathTitle(context, prefs);
            if (!upscalingApplies(context, prefs)) return unusedWith(context, vulkan != 0 ? vulkan : R.string.title_vulkan_render);
            String mode = prefs.getString(PreferenceConfiguration.UPSCALING_PREF_STRING, "off");
            if ("off".equals(mode)) return unusedWithout(context, R.string.title_upscaling);
            return context.getString(R.string.tag_unused_with,
                    StreamSettings.entryFor(context, R.array.upscaling_names, R.array.upscaling_values, mode));
        }
        Reason reason = missing(context, key, prefs, devices);
        if (reason != null) return reason.text(context);
        switch (key) {
            case ADAPTIVE_QUALITY:
            case ADAPTIVE_QUALITY_MIN_RESOLUTION:
            case ADAPTIVE_QUALITY_MIN_FPS:
                if (pyroWaveChosen(prefs)) return context.getString(R.string.tag_unused_with, PYROWAVE);
                return ADAPTIVE_QUALITY.equals(key) || qualityLimitsApply(prefs) ? null
                        : unusedWithout(context, R.string.title_adaptive_quality_setting);
            case PreferenceConfiguration.AUDIO_PASSTHROUGH_FORMAT_PREF_STRING:
            case PreferenceConfiguration.AUDIO_OUTPUT_DEVICE_PREF_STRING:
            case PreferenceConfiguration.ENABLE_AUDIO_FX_PREF_STRING:
            case PreferenceConfiguration.SOUND_AS_MEDIA_PREF_STRING:
                return prefs.getBoolean(PreferenceConfiguration.MUTE_AUDIO_PREF_STRING, false)
                        ? context.getString(R.string.tag_unused_with, SwitchPairChoice.soundDestinationLabel(context, prefs)) : null;
            default:
                return NOTE_ROWS.contains(key) ? unusedReason(context, key, prefs) : null;
        }
    }

    /**
     * Whether a setting's stored value is not its default in preferences.xml; a setting never stored is at its
     * default. The IGDB client secret, kept apart from the settings, is changed once it is set.
     */
    static boolean changed(Context context, String key, SharedPreferences prefs) {
        return changed(context, key, prefs, null);
    }

    static boolean changed(Context context, String key, SharedPreferences prefs, java.util.Map<String, ?> snapshot) {
        if (HUD_CUSTOMIZE.equals(key)) {
            PerformanceHudConfig hud = PerformanceHudConfig.load(prefs);
            return !hud.isDefaultContentPresentation() || hud.hdrContrast || hud.customPositionEnabled;
        }
        if (com.limelight.ui.ControlCenterFavorites.FAVORITES_KEY.equals(key)) return !prefs.getString(key, "").isEmpty();
        if ("radial_wheel_places".equals(key)) {
            return !prefs.getString(com.limelight.binding.input.WheelSlots.PREF, "").isEmpty();
        }
        if (com.limelight.binding.input.PadCombos.PREF.equals(key)) {
            return com.limelight.binding.input.PadCombos.isCustomized(prefs);
        }
        if (IGDB_SECRET.equals(key)) {
            return !com.limelight.console.GameInfo.keyPrefs(context)
                    .getString(com.limelight.console.GameInfo.KEY_IGDB_SECRET, "").trim().isEmpty();
        }
        if (LowerRefreshChoice.REDUCE_REFRESH_RATE.equals(key)) {
            return LowerRefreshChoice.read(prefs) != LowerRefreshChoice.OFF;
        }
        if (PreferenceConfiguration.HEVC_LOW_LATENCY_MODE_PREF_STRING.equals(key)) {
            return PreferenceConfiguration.readHevcLowLatencyMode(prefs)
                    != PreferenceConfiguration.HEVC_LOW_LATENCY_AUTO;
        }
        if (StreamSettings.SHARP_COLOR_KEY.equals(key)) {
            return PreferenceConfiguration.sharpColor(prefs);
        }
        if (OverlayChoice.ENABLED_KEY.equals(key)) {
            return OverlayChoice.read(prefs) != 0;
        }
        if (StreamSettings.HOST_DISPLAY_KEY.equals(key)) {
            return DisplayArrangementChoice.readMain(prefs) != 0;
        }
        if (PreferenceConfiguration.SMALL_ICONS_PREF_STRING.equals(key)) {
            boolean standard = PreferenceConfiguration.getDefaultSmallMode(context);
            return prefs.getBoolean(key, standard) != standard;
        }
        SwitchPairChoice pair = SwitchPairChoice.forKey(key);
        if (pair != null) {
            return pair.read(prefs) != pair.choice(pair.firstDefault, pair.secondDefault);
        }
        String standard = defaultValue(context, key);
        if (standard == null || !prefs.contains(key)) return false;
        Object stored = snapshot != null ? snapshot.get(key) : prefs.getAll().get(key);
        return stored != null && !standard.equals(String.valueOf(stored));
    }

    static String defaultValue(Context context, String key) {
        if (PreferenceConfiguration.GAMEPAD_MOTION_SENSORS_PREF_STRING.equals(key)) {
            return Boolean.toString(StreamSettingsDefaults.motionDefault());
        }
        return xml(context).defaults.get(key);
    }

    /** Maps a backing preference key of a compound row back to the row's own key in preferences.xml. */
    static String rowKeyFor(String storedKey) {
        if (com.limelight.binding.input.WheelSlots.PREF.equals(storedKey)) return "radial_wheel_places";
        if (LowerRefreshChoice.CONTENT_RATE.equals(storedKey)) {
            return LowerRefreshChoice.REDUCE_REFRESH_RATE;
        }
        if (PreferenceConfiguration.DISABLE_HEVC_LOW_LATENCY_PREF_STRING.equals(storedKey)) {
            return PreferenceConfiguration.HEVC_LOW_LATENCY_MODE_PREF_STRING;
        }
        if (PreferenceConfiguration.YUV444_PREF_STRING.equals(storedKey)) {
            return StreamSettings.SHARP_COLOR_KEY;
        }
        if (DisplayArrangementChoice.VIRTUAL_DISPLAY_PREF.equals(storedKey)) {
            return StreamSettings.HOST_DISPLAY_KEY;
        }
        if (OverlayChoice.MODE_KEY.equals(storedKey)) {
            return OverlayChoice.ENABLED_KEY;
        }
        for (SwitchPairChoice pair : SwitchPairChoice.values()) {
            if (pair.firstKey.equals(storedKey) || pair.secondKey.equals(storedKey)) {
                return pair.key;
            }
        }
        return storedKey;
    }

    /** What preferences.xml says: each setting's default and the keys of the Debug section's rows. */
    private static final class Xml {
        final java.util.Map<String, String> defaults = new java.util.HashMap<>();
        final java.util.List<String> debugKeys = new java.util.ArrayList<>();
    }

    private static Xml xml;

    private static synchronized Xml xml(Context context) {
        if (xml != null) return xml;
        Xml read = new Xml();
        String android = "http://schemas.android.com/apk/res/android";
        java.util.List<String> debug = java.util.Arrays.asList(StreamSettings.SECTIONS.get("debug"));
        String category = null;
        try (android.content.res.XmlResourceParser parser = context.getResources().getXml(R.xml.preferences)) {
            for (int event = parser.getEventType(); event != org.xmlpull.v1.XmlPullParser.END_DOCUMENT; event = parser.next()) {
                if (event != org.xmlpull.v1.XmlPullParser.START_TAG) continue;
                String key = parser.getAttributeValue(android, "key");
                if (key == null) continue;
                if (parser.getName().equals("PreferenceCategory")) {
                    category = key;
                    continue;
                }
                if (debug.contains(category)) read.debugKeys.add(key);
                int resource = parser.getAttributeResourceValue(android, "defaultValue", 0);
                String standard = resource != 0 ? context.getResources().getString(resource) :
                        parser.getAttributeValue(android, "defaultValue");
                if (standard != null) read.defaults.put(key, standard);
            }
        } catch (org.xmlpull.v1.XmlPullParserException | java.io.IOException | RuntimeException e) {
            com.limelight.LimeLog.warning("Unable to read the settings' defaults: " + e);
        }
        xml = read;
        return xml;
    }

    /** The audio effect a microphone setting turns on, or null for every other setting. */
    static MicProcessing.Effect micEffect(String key) {
        if (PreferenceConfiguration.MIC_ECHO_PREF_STRING.equals(key)) return MicProcessing.Effect.ECHO_CANCELER;
        if (PreferenceConfiguration.MIC_NOISE_PREF_STRING.equals(key)) return MicProcessing.Effect.NOISE_SUPPRESSOR;
        if (PreferenceConfiguration.MIC_AUTO_GAIN_PREF_STRING.equals(key)) return MicProcessing.Effect.AUTOMATIC_GAIN;
        return null;
    }

    /**
     * Whether the setting asks for an effect this device does not have, so its row says so: echo
     * cancellation unless it is off (with neither canceller its engine asks for), the switches while
     * on. The stream says the same when the microphone opens.
     */
    static boolean micEffectMissing(String key, SharedPreferences prefs, MicProcessing.Availability device) {
        MicProcessing.Effect effect = micEffect(key);
        if (effect == null) return false;
        if (effect == MicProcessing.Effect.ECHO_CANCELER) {
            return MicProcessing.Echo.of(prefs.getString(key, null)) != MicProcessing.Echo.OFF &&
                    !MicProcessing.EchoEngine.of(prefs.getString(
                            PreferenceConfiguration.MIC_ECHO_ENGINE_PREF_STRING, null)).available(device);
        }
        if (device.has(effect)) return false;
        switch (effect) {
            case NOISE_SUPPRESSOR:
                return prefs.getBoolean(key, true);
            default:
                return prefs.getBoolean(key, false);
        }
    }
}
