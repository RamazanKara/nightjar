package com.limelight.preferences;

import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;

import com.limelight.R;
import com.limelight.binding.audio.MicProcessing;
import com.limelight.binding.video.DisplayFrameRatePolicy;
import com.limelight.binding.video.DisplayModeChoice;
import com.limelight.binding.video.FramePacingPolicy;
import com.limelight.binding.video.NanoPacer;
import com.limelight.binding.video.VideoRendererChoice;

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
            "checkbox_onscreen_own_player", "checkbox_audio_passthrough", FRACTIONAL_VSYNC, PHASE_LOCK,
            PreferenceConfiguration.VULKAN_FRONT_BUFFER_PREF_STRING,
            PreferenceConfiguration.HDR_MAX_BRIGHTNESS_PREF_STRING, "checkbox_mute_on_focus_loss"));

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
                boolean quality = !"off".equals(prefs.getString("adaptive_quality_mode", "off"));
                if (quality || AutoBitrateChoice.SOONER.equals(lower)) return null;
                return context.getString(R.string.tag_unused_without_any, context.getString(R.string.title_lower_bitrate),
                        context.getString(R.string.title_adaptive_quality_setting));
            }
            case PreferenceConfiguration.FRAME_GENERATION_PREF_STRING:
                if (!FrameGenerationChoice.fromPreference(prefs.getString(key, null)).on()) return null;
                // Every frame shows as it comes there, which leaves no refresh to fill. PyroWave's renderer paces them
                // on the PC's frame times instead and knows which are free (PreferenceConfiguration.generatesFrames).
                if (vrrOn(context, prefs)) return pyroWaveChosen(prefs) ? null : unusedWith(context, R.string.title_vrr);
                return showsAsTheyCome(prefs) ? unusedWith(context, FramePacingChoice.isUltra(FramePacingChoice.read(prefs)) ?
                        R.string.pacing_ultra : R.string.pacing_latency) : null;
            case HdrFormatChoice.PREF_KEY:
            case PreferenceConfiguration.HDR_MAX_BRIGHTNESS_PREF_STRING:
                return prefs.getBoolean("checkbox_enable_hdr", false) ? null :
                        context.getString(R.string.tag_unused_without, context.getString(R.string.title_enable_hdr));
            case "adaptive_quality_mode":
                // GameAdaptation.supportsAdaptiveQuality: PyroWave streams have no automatic quality.
                return pyroWaveChosen(prefs) && !"off".equals(prefs.getString(key, "off")) ?
                        context.getString(R.string.tag_unused_with, PYROWAVE) : null;
            case "checkbox_onscreen_own_player":
                // ControllerHandler.onscreenOwnsPlayerOne: L3 and R3 alone only join a pad.
                return prefs.getBoolean("checkbox_only_show_L3R3", false) ? unusedWith(context, R.string.title_only_l3r3) : null;
            case "checkbox_mute_on_focus_loss":
                // GameConnection.renderers: muted audio plays nothing to silence.
                return prefs.getBoolean("checkbox_mute_audio", false) ? unusedWith(context, R.string.title_checkbox_mute_audio) : null;
            case "checkbox_audio_passthrough":
                // NvConnectionAudio.passthrough: muted audio asks for nothing to pass through.
                return prefs.getBoolean("checkbox_mute_audio", false) ? unusedWith(context, R.string.title_checkbox_mute_audio) : null;
            case PreferenceConfiguration.VULKAN_FRONT_BUFFER_PREF_STRING:
                if (android.os.Build.VERSION.SDK_INT < VideoRendererChoice.MIN_SDK) {
                    return context.getString(R.string.vulkan_reason_api);
                }
                if (!pyroWaveChosen(prefs) && !prefs.getBoolean(PreferenceConfiguration.VULKAN_RENDER_PREF_STRING, false)) {
                    return context.getString(R.string.tag_unused_without, context.getString(R.string.title_vulkan_render));
                }
                if (vrrOn(context, prefs)) return unusedWith(context, R.string.title_vrr);
                return showsAsTheyCome(prefs) ? null : context.getString(R.string.tag_unused_without, context.getString(R.string.pacing_latency));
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
                    return context.getString(R.string.tag_unused_without, context.getString(R.string.title_phase_lock));
                }
                return fractionalVsyncRefreshReason(context, prefs);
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
                    return context.getString(R.string.tag_unused_without, context.getString(R.string.pacing_latency));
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
                    return fastVsyncRefreshReason(context, prefs);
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
     * Why fractional V-Sync holds nothing at the refresh the stream will run at, or null: it has to be
     * 2 to 4 times the frame rate (FramePacingPolicy.refreshesPerFrame). The stream switches the screen
     * to the mode DisplayModeChoice picks (GameVideoOutput.prepareDisplayForRendering), so the tag names
     * that mode's refresh. Null where the settings can't know it: before Android 6, with "Reduce refresh
     * rate" (the stream asks Android for the frame rate, or the game's content rate, and Android picks
     * the refresh: GameVideoOutput.baseSurfaceFrameRate), and where no mode reaches the frame rate (the
     * same). VRR, adaptive refresh and the pacings that take over return before this.
     */
    static String fractionalVsyncRefreshReason(Context context, SharedPreferences prefs) {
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
        if (!(refreshHz >= fps)) return null;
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
     * Fast V-Sync only paces 1:1 streams matching the display refresh rate. When the screen's
     * chosen mode is known and differs from the requested FPS, say so inline.
     */
    private static String fastVsyncRefreshReason(Context context, SharedPreferences prefs) {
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
        if (!(refreshHz > 0f) || NanoPacer.matchesOneToOneRate(fps, refreshHz)) return null;
        return context.getString(R.string.tag_unused_fast_vsync_rate);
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
        return !"off".equals(prefs.getString(ADAPTIVE_QUALITY, "off"));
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

    /** The bitrate slider is the player's while Automatic bitrate is off. */
    static boolean bitrateShown(SharedPreferences prefs) {
        return PreferenceConfiguration.isBitrateUserSet(prefs);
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

    /** A lower refresh rate, and with it the game's rate (LowerRefreshChoice), is chosen while adaptive refresh is off. */
    static boolean reduceRefreshRateApplies(Context context, SharedPreferences prefs) {
        return !vrrOn(context, prefs);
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

    /** The controller mouse's own rows, while controller mouse mode is on. */
    static boolean controllerMouseApplies(SharedPreferences prefs) {
        return controllersOn(prefs) && prefs.getBoolean("checkbox_mouse_emulation", true);
    }

    /** The on-screen controls' rows, while they are shown. */
    static boolean onScreenControlsOn(SharedPreferences prefs) {
        return prefs.getBoolean("checkbox_show_onscreen_controls", false);
    }

    /** The microphone's rows, while it is sent. */
    static boolean micOn(SharedPreferences prefs) {
        return prefs.getBoolean(PreferenceConfiguration.ENABLE_MIC_PREF_STRING, false);
    }

    /** Where the overlay sits, while it is shown. */
    static boolean overlayOn(SharedPreferences prefs) {
        return OverlayChoice.read(prefs) != 0;
    }

    /** What sits in the Hold Start wheel's places, while there is a wheel. */
    static boolean radialWheelApplies(SharedPreferences prefs) {
        return controllersOn(prefs) && prefs.getBoolean(PreferenceConfiguration.GAMEPAD_RADIAL_WHEEL_PREF_STRING, false);
    }

    /** Rows hidden while Controllers is Off (Controls › Controllers and the stream menu's controller rows). */
    static final String[] CONTROLLER_ROWS = {"checkbox_flip_face_buttons", "list_gamepad_quit_combo", "seekbar_deadzone",
            "seekbar_stick_outer_deadzone", "controller_stick_calibration", "seekbar_trigger_deadzone", "checkbox_gamepad_motion_sensors", "gyro_mapping_profiles", "list_rumble_feel", PreferenceConfiguration.EMULATED_CONTROLLER_PREF_STRING, "checkbox_mouse_emulation",
            "gamepad_radial_wheel", "checkbox_gamepad_touchpad_as_mouse", "controller_shortcuts_help", "controller_shortcut_combos", "list_gamepad_menu_combo", "list_guide_menu_hold", "back_button",
            "list_stream_menu_button_y", "list_stream_menu_button_x", "list_stream_menu_button_lb", "list_stream_menu_button_rb"};
    /** Rows hidden while the on-screen controls are not shown. */
    static final String[] ON_SCREEN_ROWS = {PreferenceConfiguration.OSC_STICK_MODE_PREF_STRING,
            PreferenceConfiguration.OSC_STICK_DEADZONE_PREF_STRING, "checkbox_vibrate_osc", PreferenceConfiguration.OSC_AUTO_HIDE_PREF_STRING,
            "checkbox_only_show_L3R3",
            "checkbox_onscreen_own_player", "checkbox_show_guide_button", "checkbox_show_touchpad_button",
            PreferenceConfiguration.OSC_STEAM_CONTROLS_PREF_STRING, "seekbar_osc_opacity", "reset_osc"};
    /** Rows hidden while the microphone is not sent. */
    static final String[] MIC_ROWS = {"checkbox_mic_button", PreferenceConfiguration.MIC_ECHO_PREF_STRING,
            PreferenceConfiguration.MIC_NOISE_PREF_STRING, PreferenceConfiguration.MIC_AUTO_GAIN_PREF_STRING,
            "seekbar_mic_gain", PreferenceConfiguration.MIC_INPUT_DEVICE_PREF_STRING,
            PreferenceConfiguration.MIC_ALLOW_BLUETOOTH_PREF_STRING};
    /** Rows hidden while client-side audio-to-haptics is off. */
    static final String[] AUDIO_HAPTICS_ROWS = {
            PreferenceConfiguration.AUDIO_HAPTICS_SCENE_PREF_STRING,
            PreferenceConfiguration.AUDIO_HAPTICS_TARGET_PREF_STRING,
            PreferenceConfiguration.AUDIO_HAPTICS_INTENSITY_PREF_STRING,
            PreferenceConfiguration.AUDIO_HAPTICS_NOISE_GATE_PREF_STRING};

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
    /** Acceleration strength and Glide length: shown while their switch is on, and left out with it (whenApplies). */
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
    static final String IGDB_SECRET = "game_info_igdb_client_secret";
    static final String OVERLAY_POSITION = "performance_overlay_position";
    static final String OVERLAY_SIZE = PreferenceConfiguration.OVERLAY_SIZE_PREF_STRING;
    static final String OVERLAY_OPACITY = PreferenceConfiguration.OVERLAY_OPACITY_PREF_STRING;
    static final String VIBRATE_STRENGTH = "seekbar_vibrate_fallback_strength";
    static final String SCREEN2_RESOLUTION = "list_resolution_screen2";

    /**
     * The rows shown only while this device has what they act on, or the main setting they belong to is on
     * (whenApplies). One whose stored value is not its default stays, saying why it does nothing now (whenReason);
     * search finds the others with that reason, and opening the result shows the row, for a PC or one stream whose own
     * choice makes it act. Settings never reads a PC's, game's or profile's stored values to decide what it shows.
     * Thermal protection, which a PC's or one stream's Automatic bitrate lets act, is always shown with its own tag.
     */
    static final java.util.List<String> WHEN_ROWS = java.util.Arrays.asList(
            VIBRATE_STRENGTH, MOUSE_SPEED, MOUSE_NAV_BUTTONS, LOCAL_MOUSE_CURSOR,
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
     * Rows that belong to another row and leave with it, as {@link #WHEN_ROWS} do, with the reason their tag gives
     * ({@link #unusedReason}). Only a row whose page for a PC, game or profile offers it too, or that nothing there can
     * make act, may be here; the others (HDR maximum brightness, Fractional V-Sync, Display phase lock, the Vulkan front
     * buffer, Mute on focus loss) stay and say why.
     */
    static final java.util.List<String> TAGGED_ROWS = java.util.Arrays.asList(
            HdrFormatChoice.PREF_KEY, "checkbox_onscreen_own_player");

    /**
     * Rows always shown, because the stream menu turns Automatic quality on for a PC or one stream, which then uses
     * these minimums: they say why while the main settings leave them nothing to do.
     */
    static final java.util.List<String> NOTE_ROWS = java.util.Arrays.asList(
            ADAPTIVE_QUALITY_MIN_RESOLUTION, ADAPTIVE_QUALITY_MIN_FPS);

    /** Whether the row {@code key} leaves the list while it does nothing. */
    static boolean leavesWhenIdle(String key) {
        return WHEN_ROWS.contains(key) || TAGGED_ROWS.contains(key);
    }

    /** Whether a row that can leave the list ({@link #leavesWhenIdle}) does nothing now. */
    static boolean idle(Context context, String key, SharedPreferences prefs, SettingDevices devices) {
        // Beside a chosen FSR or SGSR it stays and says why, as Upscaling does (upscalingShown).
        if (PreferenceConfiguration.UPSCALING_SHARPNESS_PREF_STRING.equals(key)) return !sharpeningChosen(prefs);
        if (WHEN_ROWS.contains(key)) return !whenApplies(context, key, prefs, devices);
        if (!TAGGED_ROWS.contains(key)) return false;
        return unusedReason(context, key, prefs) != null;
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

    /**
     * Whether a row of {@link #WHEN_ROWS} can do something now, or a row of {@link #NOTE_ROWS} with the main settings
     * alone; true for every other row.
     */
    static boolean whenApplies(Context context, String key, SharedPreferences prefs, SettingDevices devices) {
        switch (key) {
            case ADAPTIVE_QUALITY_MIN_RESOLUTION:
            case ADAPTIVE_QUALITY_MIN_FPS:
                return qualityLimitsApply(prefs);
            case PreferenceConfiguration.UPSCALING_SHARPNESS_PREF_STRING:
                return upscalingUsesSharpness(context, prefs);
            case VIBRATE_STRENGTH:
                return prefs.getBoolean("checkbox_vibrate_fallback", false);
            case MOUSE_SPEED:
            case LOCAL_MOUSE_CURSOR:
                // A physical touchpad's pointer moves at the mouse speed and local cursor too (TrackpadContext).
                return devices.mouse() || devices.touchpad();
            case MOUSE_NAV_BUTTONS:
                return devices.mouse();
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
                return devices.touchscreen();
            case FINGER_TAP_ON_CANCEL:
                return devices.touchscreen() && fingerTapChosen(prefs);
            case PreferenceConfiguration.TRACKPAD_SCROLL_SPEED_PREF_STRING:
                return devices.touchscreen() || devices.touchpad();
            case TRACKPAD_SENSITIVITY_X:
            case TRACKPAD_SENSITIVITY_Y:
            case TRACKPAD_SWAP_AXIS:
            case NATIVE_TOUCHPAD:
                return devices.touchpad();
            case STYLUS_BUTTON_PRIMARY:
            case STYLUS_BUTTON_SECONDARY:
            case STYLUS_BUTTON_TERTIARY:
            case STYLUS_BUTTON_TAIL:
                return devices.stylus();
            case BACK_AS_META:
            case PreferenceConfiguration.RIGHT_ALT_AS_META_PREF_STRING:
                return devices.keyboard();
            case PreferenceConfiguration.SOUND_AS_MEDIA_PREF_STRING:
                return devices.leAudioEarbuds();
            case OVERLAY_POSITION:
            case OVERLAY_SIZE:
            case OVERLAY_OPACITY:
            case PreferenceConfiguration.COMPACT_OVERLAY_DEVICE_INFO_PREF_STRING:
                // The second screen's stream menu shows its overlay without saving it (DualScreen.saveSettings).
                return overlayOn(prefs) || prefs.getBoolean("checkbox_dual_screen", false);
            case SCREEN2_RESOLUTION:
                return prefs.getBoolean("checkbox_dual_screen", false);
            case IGDB_SECRET:
                return igdbClientIdSet(context);
            default:
                return true;
        }
    }

    /**
     * Why a row that leaves while it is idle ({@link #leavesWhenIdle}), or one of {@link #NOTE_ROWS}, does nothing now,
     * in one short line; null while it applies.
     */
    static String whenReason(Context context, String key, SharedPreferences prefs, SettingDevices devices) {
        if (TAGGED_ROWS.contains(key)) return unusedReason(context, key, prefs);
        if (whenApplies(context, key, prefs, devices)) return null;
        switch (key) {
            case ADAPTIVE_QUALITY_MIN_RESOLUTION:
            case ADAPTIVE_QUALITY_MIN_FPS:
                return context.getString(R.string.tag_unused_without, context.getString(R.string.title_adaptive_quality_setting));
            case PreferenceConfiguration.UPSCALING_SHARPNESS_PREF_STRING: {
                int vulkan = vulkanPathTitle(context, prefs);
                if (!upscalingApplies(context, prefs)) return unusedWith(context, vulkan != 0 ? vulkan : R.string.title_vulkan_render);
                String mode = prefs.getString(PreferenceConfiguration.UPSCALING_PREF_STRING, "off");
                if ("off".equals(mode)) return context.getString(R.string.tag_unused_without, context.getString(R.string.title_upscaling));
                return context.getString(R.string.tag_unused_with,
                        StreamSettings.entryFor(context, R.array.upscaling_names, R.array.upscaling_values, mode));
            }
            case VIBRATE_STRENGTH:
                return context.getString(R.string.tag_unused_without, context.getString(R.string.title_checkbox_vibrate_fallback));
            case MOUSE_SPEED:
            case LOCAL_MOUSE_CURSOR:
                return context.getString(R.string.tag_unused_no_mouse_or_touchpad);
            case MOUSE_NAV_BUTTONS:
                return context.getString(R.string.tag_unused_no_mouse);
            case TRACKPAD_SPEED:
            case LOCAL_CURSOR_SPEED:
            case ACCELERATION_CURVE:
            case MOMENTUM_GLIDE:
            case TRACKPAD_AREA:
            case FINGER_TAPS:
            case PINCH_TO_ZOOM:
            case PreferenceConfiguration.THREE_FINGER_TAP_PREF_STRING:
            case PreferenceConfiguration.FOUR_FINGER_TAP_PREF_STRING:
            case PreferenceConfiguration.TRACKPAD_SCROLL_SPEED_PREF_STRING:
                return context.getString(R.string.tag_unused_no_touchscreen);
            case FINGER_TAP_ON_CANCEL:
                return devices.touchscreen() ? context.getString(R.string.tag_unused_without_any,
                        context.getString(R.string.title_three_finger_tap), context.getString(R.string.title_four_finger_tap))
                        : context.getString(R.string.tag_unused_no_touchscreen);
            case TRACKPAD_SENSITIVITY_X:
            case TRACKPAD_SENSITIVITY_Y:
            case TRACKPAD_SWAP_AXIS:
            case NATIVE_TOUCHPAD:
                return context.getString(R.string.tag_unused_no_touchpad);
            case STYLUS_BUTTON_PRIMARY:
            case STYLUS_BUTTON_SECONDARY:
            case STYLUS_BUTTON_TERTIARY:
            case STYLUS_BUTTON_TAIL:
                return context.getString(R.string.tag_unused_no_stylus);
            case BACK_AS_META:
            case PreferenceConfiguration.RIGHT_ALT_AS_META_PREF_STRING:
                return context.getString(R.string.tag_unused_no_keyboard);
            case PreferenceConfiguration.SOUND_AS_MEDIA_PREF_STRING:
                return context.getString(R.string.tag_unused_no_le_earbuds);
            case OVERLAY_POSITION:
            case OVERLAY_SIZE:
            case OVERLAY_OPACITY:
            case PreferenceConfiguration.COMPACT_OVERLAY_DEVICE_INFO_PREF_STRING:
                return context.getString(R.string.tag_unused_without, context.getString(R.string.title_performance_overlay));
            case SCREEN2_RESOLUTION:
                return context.getString(R.string.tag_unused_without, context.getString(R.string.title_checkbox_dual_screen));
            case IGDB_SECRET:
                return context.getString(R.string.tag_unused_without, context.getString(R.string.game_info_igdb_id_title));
            default:
                return null;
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
        String standard = xml(context).defaults.get(key);
        if (standard == null || !prefs.contains(key)) return false;
        Object stored = snapshot != null ? snapshot.get(key) : prefs.getAll().get(key);
        return stored != null && !standard.equals(String.valueOf(stored));
    }

    /** Maps a backing preference key of a compound row back to the row's own key in preferences.xml. */
    static String rowKeyFor(String storedKey) {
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
