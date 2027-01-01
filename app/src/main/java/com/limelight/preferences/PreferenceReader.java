package com.limelight.preferences;

import android.content.Context;
import android.content.SharedPreferences;
import android.os.Build;
import android.preference.PreferenceManager;

import com.limelight.binding.audio.AudioPassthrough;
import com.limelight.binding.audio.MicGain;
import com.limelight.binding.audio.MicProcessing;
import com.limelight.binding.audio.Surround714;
import com.limelight.binding.input.keyboard.PcKeyGroups;
import com.limelight.binding.input.touch.FingerTapGesture;
import com.limelight.binding.input.touch.TouchMode;
import com.limelight.binding.input.touch.TrackpadArea;
import com.limelight.binding.video.UpscalingPolicy;
import com.limelight.nvstream.http.FecChoice;
import com.limelight.nvstream.http.HostCapabilities;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.ui.StreamOrientation;
import com.limelight.ui.VideoScaling;

import static com.limelight.preferences.SettingsCatalogGen.*;

/**
 * Reads global and layered (named profile, PC, game) {@link PreferenceConfiguration} snapshots from {@link SharedPreferences}.
 */
final class PreferenceReader {
    private PreferenceReader() {}

    static StreamLayers.Input layerInput(Context context, PreferenceConfiguration main, String hostUuid,
                                         String appUuid, int appId) {
        return layerInput(context, main, hostUuid, appUuid, null, appId, null, null);
    }

    /**
     * The profile every stream of this process uses, whatever its screen or network; null for the usual
     * rules. Only a split screen side sets it: its process streams that side alone, with the profile
     * picked for it.
     */
    static volatile String pinnedProfile;

    static StreamLayers.Input layerInput(Context context, PreferenceConfiguration main, String hostUuid,
                                                 String appUuid, String stableId, int appId, String title, String startProfile) {
        StreamLayers.Input input = new StreamLayers.Input();
        if (startProfile != null) {
            input.profiles = StreamProfiles.saved(context).forStream(startProfile);
        } else {
            StreamProfiles.Snapshot profiles = StreamProfiles.load(context);
            String choice = pinnedProfile;
            if (choice == null && profiles.names.size() > 1) {
                choice = AppStreamSettings.profile(context, hostUuid, appUuid, stableId, appId, title, profiles);
            }
            input.profiles = profiles.pinned(choice);
        }
        input.pcValues = HostStreamProfile.raw(context, hostUuid);
        input.gameValues = AppStreamSettings.raw(context, hostUuid, appUuid, stableId, appId);
        input.mobileLimitKbps = main.mobileBitrateLimit;
        input.mainBitrate = main.bitrate;
        input.mainPyroWave = main.videoFormat == PreferenceConfiguration.FormatOption.FORCE_PYROWAVE;
        return input;
    }

    static void applyLayeredFramePacing(Context context, PreferenceConfiguration config, String layerPacing) {
        config.setFramePacing(config.vrr ? FramePacingChoice.LATENCY : layerPacing != null ? layerPacing
                : PreferenceResolution.storedFramePacing(context));
    }

    static PreferenceConfiguration readLayered(Context context, String hostUuid, HostCapabilities caps,
                                               String appUuid, int appId, StreamLayers.Network network,
                                               StreamScreen screen) {
        return readLayered(context, hostUuid, caps, appUuid, null, appId, null, network, screen, null);
    }

    static PreferenceConfiguration readLayered(Context context, String hostUuid, HostCapabilities caps,
                                               String appUuid, String stableId, int appId, String title,
                                               StreamLayers.Network network, StreamScreen screen, String startProfile) {
        PreferenceConfiguration config = readGlobal(context);
        if (hostUuid != null) config.applyLowerBitrate(AutoBitrateChoice.forPc(context, hostUuid));
        PreferenceConfiguration.FormatOption allPcsFormat = config.videoFormat;
        PreferenceMigrations.migratePcProfilesToOverrides(context);
        config.hostDisplay = hostUuid == null ? null : HostDisplayChoice.load(context, hostUuid);
        StreamLayers.Input input = layerInput(context, config, hostUuid, appUuid, stableId, appId, title, startProfile);
        if (network == null) {
            StreamNetwork.fill(context, input);
        } else {
            // A restart or a second stream picks as its stream did when it started.
            input.network = network;
            input.screen = screen;
        }
        StreamLayers.Result layers = StreamLayers.resolve(input);
        config.layers = layers;
        config.automaticBitrate &= !layers.bitrateLayered;
        if (layers.layered()) {
            HostStreamProfile profile = layers.values;
            boolean followedScreen = config.resolutionFollowsScreen;
            profile.applyTo(config);
            if (MoonBridge.AUDIO_CONFIGURATION_714_SURROUND.equals(config.audioConfiguration)
                    && !Surround714.playable(context)) {
                config.audioConfiguration = MoonBridge.AUDIO_CONFIGURATION_71_SURROUND;
            }
            if (profile.vrr != null) {
                config.vrrRequested = profile.vrr;
            }
            StreamLayers.Source resolution = layers.source(HostStreamProfile.Field.RESOLUTION);
            config.fromPcProfile = resolution == StreamLayers.Source.PC || resolution == StreamLayers.Source.GAME;
            if (config.resolutionFollowsScreen && !followedScreen) {
                String nativeResolution = PreferenceResolution.nativeResolution(context);
                if (nativeResolution != null) {
                    config.width = PreferenceResolution.getWidthFromResolutionString(nativeResolution);
                    config.height = PreferenceResolution.getHeightFromResolutionString(nativeResolution);
                }
            }
            config.pcSettings = layers.pcApplied ? input.pcValues : null;
            SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
            config.setBaseFramePacing(profile.pacing != null ? profile.pacing : PreferenceResolution.storedFramePacing(context));
            config.baseReduceRefreshRate = prefs.getBoolean(REDUCE_REFRESH_RATE_PREF_STRING, DEFAULT_REDUCE_REFRESH_RATE);
            config.baseContentRateFrameRate = prefs.getBoolean(CONTENT_RATE_FRAME_RATE_PREF_STRING, false);
            config.baseLaunchRefreshRateX100 = config.launchRefreshRateX100;
            config.applyVrrAvailability(com.limelight.binding.video.DisplayFrameRatePolicy.vrrOffered(context));
            config.enableHdr &= !PreferenceConfiguration.isShieldAtvFirmwareWithBrokenHdr();
            if (layers.source(HostStreamProfile.Field.HDR) != StreamLayers.Source.MAIN) config.hdrChosen = config.enableHdr;
        }
        if (config.videoFormat == PreferenceConfiguration.FormatOption.FORCE_PYROWAVE
                && !caps.mayHave(HostCapabilities.Feature.PYROWAVE)) {
            config.pyroWaveUnavailable = true;
            config.videoFormat = PreferenceConfiguration.codecWithoutPyroWave(allPcsFormat);
        }
        if (config.automaticBitrate) applyAutomaticBitrate(config, input);
        config.limitBitrateToCodec();
        config.contentRateFrameRate = com.limelight.binding.video.DisplayFrameRatePolicy.tracksContentRate(
                PreferenceManager.getDefaultSharedPreferences(context)
                        .getBoolean(CONTENT_RATE_FRAME_RATE_PREF_STRING, false), config.reduceRefreshRate,
                config.vrr);
        return config;
    }

    /**
     * The bitrate nobody chose, for the size, frame rate and codec the layers ended at: lower on a metered network
     * ({@code nightjar_policy::metered}), and never above the mobile data limit.
     */
    private static void applyAutomaticBitrate(PreferenceConfiguration config, StreamLayers.Input input) {
        StreamLayers.Result layers = config.layers;
        int usual = config.automaticBitrateKbps();
        boolean metered = input.network == StreamLayers.Network.MOBILE;
        int kbps = metered ? com.limelight.nvstream.jni.NightjarPolicyJni.meteredAutomaticKbps(usual,
                config.videoFormat == PreferenceConfiguration.FormatOption.FORCE_PYROWAVE) : usual;
        layers.bitrateLimited = metered && input.mobileLimitKbps > 0 && kbps > input.mobileLimitKbps;
        layers.bitrateLowered = !layers.bitrateLimited && kbps < usual;
        config.bitrate = layers.bitrateLimited ? input.mobileLimitKbps : kbps;
        // The layers compared the limit with the main settings' bitrate.
        if (layers.bitrateLimited) {
            layers.sources.put(HostStreamProfile.Field.BITRATE, StreamLayers.Source.MOBILE_LIMIT);
        } else {
            layers.sources.remove(HostStreamProfile.Field.BITRATE);
        }
    }

    static PreferenceConfiguration readGlobal(Context context) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        PreferenceMigrations.migrateToNativeDefaults(context);
        if (PreferenceMigrations.migrateAutoReconnectDefault(prefs)) {
            com.limelight.LimeLog.info("Stream recovery switched to its new default: on");
        }
        if (PreferenceMigrations.migrateDisableWarningsDefault(prefs)) {
            com.limelight.LimeLog.info("Hide connection warnings switched to its new default: on");
        }
        if (PreferenceMigrations.migrateWifiKeepAwakeDefault(prefs)) {
            com.limelight.LimeLog.info("Keep Wi-Fi awake switched to its new default: off");
        }
        FoldedChoice.migrate(prefs);
        PreferenceConfiguration config = new PreferenceConfiguration();

        PreferenceMigrations.migrateKeyNames(prefs);
        PreferenceMigrations.migrateOverlayMode(prefs);
        if (PreferenceMigrations.migrateRetiredGlRender(prefs, Build.VERSION.SDK_INT)) {
            com.limelight.LimeLog.info("\"Render through OpenGL\" was on; it is now \"Render through Vulkan\"");
        }
        PreferenceMigrations.retireOscStyle(context, prefs);
        PreferenceMigrations.migratePacked444ToYuv444(prefs);
        PreferenceMigrations.migrateLowLatencyReleaseMode(prefs);
        PreferenceMigrations.migrateVulkanFrontBuffer(prefs);
        PreferenceMigrations.migrateAv1LowLatencyOff(prefs);
        com.limelight.binding.usb.UsbForwarding.foldOldSwitch(context, prefs);
        if (prefs.contains(LEGACY_ENABLE_51_SURROUND_PREF_STRING)) {
            if (prefs.getBoolean(LEGACY_ENABLE_51_SURROUND_PREF_STRING, false)) {
                prefs.edit()
                        .remove(LEGACY_ENABLE_51_SURROUND_PREF_STRING)
                        .putString(AUDIO_CONFIG_PREF_STRING, "51")
                        .apply();
            }
        }

        readResolutionAndFps(context, prefs, config);
        SharedPreferences.Editor missingDefaults = null;
        if (!prefs.contains(SMALL_ICONS_PREF_STRING)) {
            missingDefaults = prefs.edit().putBoolean(SMALL_ICONS_PREF_STRING, PreferenceResolution.getDefaultSmallMode(context));
        }
        if (missingDefaults != null) {
            missingDefaults.apply();
        }

        config.videoFormat = PreferenceResolution.getVideoFormatValue(context);
        config.bitrate = prefs.getInt(BITRATE_PREF_STRING, prefs.getInt(BITRATE_PREF_OLD_STRING, 0) * 1000);
        if (config.bitrate == 0) {
            config.bitrate = config.automaticBitrateKbps();
        }
        config.automaticBitrate = !PreferenceResolution.isBitrateUserSet(prefs);
        if (config.automaticBitrate) {
            config.bitrate = config.automaticBitrateKbps();
        }

        readAudioConfig(context, prefs, config);
        config.mobileBitrateLimit = PreferenceResolution.mobileBitrateLimit(prefs.getString(MOBILE_BITRATE_PREF_STRING, "0"));
        config.screenTimeoutMinutes = screenTimeoutMinutes(prefs.getString(SCREEN_TIMEOUT_PREF_STRING, "0"));
        config.setFramePacing(PreferenceResolution.storedFramePacing(context));
        config.analogStickForScrolling = PreferenceResolution.getAnalogStickForScrollingValue(context);
        config.deadzonePercentage = Math.max(PreferenceConfiguration.MIN_STICK_DEADZONE, Math.min(20,
                safeInt(prefs, DEADZONE_PREF_STRING, DEFAULT_DEADZONE)));
        config.stickOuterDeadzonePercentage = Math.max(0, Math.min(MAX_STICK_OUTER_DEADZONE,
                prefs.getInt(STICK_OUTER_DEADZONE_PREF_STRING, DEFAULT_STICK_OUTER_DEADZONE)));
        config.triggerDeadzonePercentage = Math.max(0, Math.min(MAX_TRIGGER_DEADZONE,
                prefs.getInt(TRIGGER_DEADZONE_PREF_STRING, DEFAULT_TRIGGER_DEADZONE)));
        config.oscOpacity = Math.max(0, Math.min(100,
                safeInt(prefs, OSC_OPACITY_PREF_STRING, DEFAULT_OPACITY)));
        config.language = prefs.getString(LANGUAGE_PREF_STRING, DEFAULT_LANGUAGE);

        readStreamAndControlPrefs(context, prefs, config);
        readAdvancedAndDisplayPrefs(context, prefs, config);
        PreferenceMigrations.retireUnusedPrefs(prefs);
        return config;
    }

    /** A stored int, or {@code def} when the stored value has another type (a corrupt or migrated pref). */
    private static int safeInt(SharedPreferences prefs, String key, int def) {
        try {
            return prefs.getInt(key, def);
        } catch (ClassCastException e) {
            return def;
        }
    }

    private static void readResolutionAndFps(Context context, SharedPreferences prefs, PreferenceConfiguration config) {
        String str = PreferenceResolution.safeString(prefs, LEGACY_RES_FPS_PREF_STRING, null);
        if (str != null) {
            if (str.equals("360p30")) { config.width = 640; config.height = 360; config.fps = 30; }
            else if (str.equals("360p60")) { config.width = 640; config.height = 360; config.fps = 60; }
            else if (str.equals("720p30")) { config.width = 1280; config.height = 720; config.fps = 30; }
            else if (str.equals("720p60")) { config.width = 1280; config.height = 720; config.fps = 60; }
            else if (str.equals("1080p30")) { config.width = 1920; config.height = 1080; config.fps = 30; }
            else if (str.equals("1080p60")) { config.width = 1920; config.height = 1080; config.fps = 60; }
            else if (str.equals("4K30")) { config.width = 3840; config.height = 2160; config.fps = 30; }
            else if (str.equals("4K60")) { config.width = 3840; config.height = 2160; config.fps = 60; }
            else { config.width = 1280; config.height = 720; config.fps = 60; }
            prefs.edit()
                    .remove(LEGACY_RES_FPS_PREF_STRING)
                    .putString(RESOLUTION_PREF_STRING, PreferenceResolution.getResolutionString(config.width, config.height))
                    .putString(FPS_PREF_STRING, "" + config.fps)
                    .apply();
            return;
        }
        String resStr = PreferenceResolution.safeString(prefs, RESOLUTION_PREF_STRING, DEFAULT_RESOLUTION);
        try {
            prefs.getString(RESOLUTION_PREF_STRING, DEFAULT_RESOLUTION);
        } catch (ClassCastException e) {
            // Stored under the wrong type: put the default back so later reads see a string.
            prefs.edit().putString(RESOLUTION_PREF_STRING, DEFAULT_RESOLUTION).apply();
            resStr = DEFAULT_RESOLUTION;
        }
        if (!resStr.contains("x")) {
            resStr = PreferenceResolution.convertFromLegacyResolutionString(resStr);
            prefs.edit().putString(RESOLUTION_PREF_STRING, resStr).apply();
        }
            String savedResolution = resStr;
            boolean followScreen = prefs.getBoolean(RESOLUTION_FOLLOWS_SCREEN_PREF_STRING, false);
            if (followScreen) {
                resStr = PreferenceResolution.effectiveResolution(prefs, resStr,
                        PreferenceResolution.nativeResolution(context));
            }
            config.resolutionFollowsScreen = followScreen || !resStr.equals(savedResolution);
        config.width = PreferenceResolution.getWidthFromResolutionString(resStr);
        config.height = PreferenceResolution.getHeightFromResolutionString(resStr);
        String fpsStr = PreferenceResolution.safeString(prefs, FPS_PREF_STRING, DEFAULT_FPS);
        config.fps = PreferenceResolution.parseFps(fpsStr);
        // A corrupt stored value (wrong type or not a number) is replaced by the default, so the
        // next launch reads a clean value instead of tripping over the same one again.
        boolean fpsCorruptType = false;
        try {
            prefs.getString(FPS_PREF_STRING, DEFAULT_FPS);
        } catch (ClassCastException e) {
            fpsCorruptType = true;
        }
        if (fpsCorruptType || !fpsStr.trim().equals(Integer.toString(config.fps))) {
            prefs.edit().putString(FPS_PREF_STRING, Integer.toString(config.fps)).apply();
        }
    }

    private static void readAudioConfig(Context context, SharedPreferences prefs, PreferenceConfiguration config) {
        String audioConfig = prefs.getString(AUDIO_CONFIG_PREF_STRING, DEFAULT_AUDIO_CONFIG);
        if (audioConfig.equals(AUDIO_CONFIG_714)) {
            // Moonlight V+'s 7.1.4 where this device plays it (the route may have changed since it
            // was picked), and 7.1 otherwise.
            if (Surround714.playable(context)) {
                config.audioConfiguration = MoonBridge.AUDIO_CONFIGURATION_714_SURROUND;
            } else {
                com.limelight.LimeLog.info("7.1.4 isn't playable on this output; asking for 7.1");
                config.audioConfiguration = MoonBridge.AUDIO_CONFIGURATION_71_SURROUND;
            }
        }
        else if (audioConfig.equals("71")) {
            config.audioConfiguration = MoonBridge.AUDIO_CONFIGURATION_71_SURROUND;
        }
        else if (audioConfig.equals("51")) {
            config.audioConfiguration = MoonBridge.AUDIO_CONFIGURATION_51_SURROUND;
        }
        else {
            config.audioConfiguration = MoonBridge.AUDIO_CONFIGURATION_STEREO;
        }
        config.audioOutputDevice = prefs.getString(AUDIO_OUTPUT_DEVICE_PREF_STRING, "auto");
        config.soundBufferMs = PreferenceConfiguration.parseSoundBufferMs(
                prefs.getString(SOUND_BUFFER_PREF_STRING, "auto"));
    }

    private static void readStreamAndControlPrefs(Context context, SharedPreferences prefs, PreferenceConfiguration config) {
        config.disableWarnings = prefs.getBoolean(DISABLE_TOASTS_PREF_STRING, DEFAULT_DISABLE_TOASTS);
        config.setVideoScaling(VideoScaling.resolve(prefs.getString(VideoScaling.PREF, null),
                prefs.getBoolean(STRETCH_PREF_STRING, DEFAULT_STRETCH)));
        config.videoAlignment = VideoScaling.alignment(prefs.getString(VideoScaling.ALIGNMENT_PREF, null));
        config.streamOrientation = StreamOrientation.fromValue(prefs.getString(StreamOrientation.PREF, null));
        config.spatialSound = prefs.getBoolean(SPATIAL_SOUND_PREF_STRING, false);
        config.soundAsMedia = prefs.getBoolean(SOUND_AS_MEDIA_PREF_STRING, false);
        config.playHostAudio = prefs.getBoolean(HOST_AUDIO_PREF_STRING, DEFAULT_HOST_AUDIO);
        config.enableMic = prefs.getBoolean(ENABLE_MIC_PREF_STRING, DEFAULT_ENABLE_MIC);
        config.micEcho = MicProcessing.Echo.of(prefs.getString(MIC_ECHO_PREF_STRING, null)).key;
        config.micEchoEngine = MicProcessing.EchoEngine.of(prefs.getString(MIC_ECHO_ENGINE_PREF_STRING, null)).key;
        config.micNoiseSuppression = prefs.getBoolean(MIC_NOISE_PREF_STRING, true);
        config.micAutoGain = prefs.getBoolean(MIC_AUTO_GAIN_PREF_STRING, false);
        config.micGainPercent = MicGain.clampPercent(prefs.getInt(MIC_GAIN_PREF_STRING, MicGain.DEFAULT_PERCENT));
        config.micButton = prefs.getBoolean(MIC_BUTTON_PREF_STRING, true);
        config.micInputDevice = com.limelight.binding.audio.MicRoute.InputMode
                .fromKey(prefs.getString(MIC_INPUT_DEVICE_PREF_STRING, "auto")).key;
        config.micAllowBluetooth = prefs.getBoolean(MIC_ALLOW_BLUETOOTH_PREF_STRING, false);
        config.audioHaptics = prefs.getBoolean(AUDIO_HAPTICS_PREF_STRING, false);
        config.audioHapticsScene = com.limelight.binding.audio.AudioHapticsEngine.normalizeScene(
                prefs.getString(AUDIO_HAPTICS_SCENE_PREF_STRING, com.limelight.binding.audio.AudioHapticsEngine.SCENE_AUTO));
        config.audioHapticsTarget = com.limelight.binding.audio.AudioHapticsEngine.normalizeTarget(
                prefs.getString(AUDIO_HAPTICS_TARGET_PREF_STRING, com.limelight.binding.audio.AudioHapticsEngine.TARGET_DEVICE));
        config.audioHapticsIntensity = Math.max(
                com.limelight.binding.audio.AudioHapticsEngine.MIN_INTENSITY_PCT,
                Math.min(com.limelight.binding.audio.AudioHapticsEngine.MAX_INTENSITY_PCT,
                        prefs.getInt(AUDIO_HAPTICS_INTENSITY_PREF_STRING,
                                com.limelight.binding.audio.AudioHapticsEngine.DEFAULT_INTENSITY_PCT)));
        config.audioHapticsNoiseGate = Math.max(
                com.limelight.binding.audio.AudioHapticsEngine.MIN_NOISE_GATE_PCT,
                Math.min(com.limelight.binding.audio.AudioHapticsEngine.MAX_NOISE_GATE_PCT,
                        prefs.getInt(AUDIO_HAPTICS_NOISE_GATE_PREF_STRING,
                                com.limelight.binding.audio.AudioHapticsEngine.DEFAULT_NOISE_GATE_PCT)));
        config.floatingMenuButton = prefs.getBoolean(FLOATING_MENU_BUTTON_PREF_STRING, false);
        config.oscFloatingSticks = !OSC_STICK_FIXED.equals(prefs.getString(OSC_STICK_MODE_PREF_STRING, null));
        config.oscStickDeadzone = Math.max(0, Math.min(MAX_OSC_STICK_DEADZONE,
                prefs.getInt(OSC_STICK_DEADZONE_PREF_STRING, DEFAULT_OSC_STICK_DEADZONE)));
        config.smallIconMode = prefs.getBoolean(SMALL_ICONS_PREF_STRING, PreferenceResolution.getDefaultSmallMode(context));
        config.multiController = prefs.getBoolean(MULTI_CONTROLLER_PREF_STRING, DEFAULT_MULTI_CONTROLLER);
        config.sendControllers = prefs.getBoolean(SEND_CONTROLLERS_PREF_STRING, true);
        config.usbDriver = prefs.getBoolean(USB_DRIVER_PREF_SRING, DEFAULT_USB_DRIVER);
        config.usbDualSense = prefs.getBoolean(USB_DUALSENSE_PREF_STRING, false);
        config.usbDualSenseHaptics = config.usbDualSense && prefs.getBoolean("checkbox_usb_dualsense_haptics", false);
        config.waveformRumbleFallback = prefs.getBoolean(WAVEFORM_RUMBLE_FALLBACK_PREF_STRING, false);
        config.usbSwitchPro = prefs.getBoolean(USB_SWITCH_PRO_PREF_STRING, false);
        config.usbAutoForwarding = prefs.getBoolean(USB_AUTO_FORWARDING_PREF_STRING, true);
        config.onscreenController = prefs.getBoolean(ONSCREEN_CONTROLLER_PREF_STRING, ONSCREEN_CONTROLLER_DEFAULT);
        config.oscBelow = prefs.getBoolean(OSC_BELOW_PREF_STRING, false);
        config.oscAutoHideOnController = prefs.getBoolean(OSC_AUTO_HIDE_PREF_STRING, OSC_AUTO_HIDE_DEFAULT);
        config.onlyL3R3 = prefs.getBoolean(ONLY_L3_R3_PREF_STRING, ONLY_L3_R3_DEFAULT);
        config.onscreenOwnPlayer = prefs.getBoolean(ONSCREEN_OWN_PLAYER_PREF_STRING, ONSCREEN_OWN_PLAYER_DEFAULT);
        config.showGuideButton = prefs.getBoolean(SHOW_GUIDE_BUTTON_PREF_STRING, SHOW_GUIDE_BUTTON_DEFAULT);
        config.showTouchpadButton = prefs.getBoolean(SHOW_TOUCHPAD_BUTTON_PREF_STRING, SHOW_TOUCHPAD_BUTTON_DEFAULT);
        config.oscSteamControls = prefs.getBoolean(OSC_STEAM_CONTROLS_PREF_STRING, OSC_STEAM_CONTROLS_DEFAULT);
        config.enableHdr = prefs.getBoolean(ENABLE_HDR_PREF_STRING, DEFAULT_ENABLE_HDR)
                && !PreferenceConfiguration.isShieldAtvFirmwareWithBrokenHdr();
        config.hdrChosen = config.enableHdr && !prefs.getBoolean(TipSettings.AUTO_HDR, false);
        config.hdrMaxBrightness = prefs.getBoolean(HDR_MAX_BRIGHTNESS_PREF_STRING, false);
        config.hdrWindowColorMode = prefs.getBoolean(HDR_WINDOW_COLOR_MODE_PREF_STRING, false);
        config.hdrFormat = HdrFormatChoice.fromPreference(
                prefs.getString(HdrFormatChoice.PREF_KEY, HdrFormatChoice.AUTO.value));
        config.enableSdr10Bit = prefs.getBoolean(ENABLE_SDR10_PREF_STRING, DEFAULT_ENABLE_SDR10);
        config.enablePip = prefs.getBoolean(ENABLE_PIP_PREF_STRING, DEFAULT_ENABLE_PIP);
        config.autoReconnect = prefs.getBoolean(AUTO_RECONNECT_PREF_STRING, DEFAULT_AUTO_RECONNECT);
        config.autoQuickSuspend = prefs.getBoolean(AUTO_QUICK_SUSPEND_PREF_STRING, DEFAULT_AUTO_QUICK_SUSPEND);
        config.networkGraceSeconds = com.limelight.utils.NetworkGrace.parseSeconds(
                prefs.getString(NETWORK_GRACE_PREF_STRING, "0"));
        config.fecChoice = FecChoice.fromPreference(prefs.getString(FEC_CHOICE_PREF_STRING, FecChoice.HOST.wireValue));
        config.quickResume = prefs.getBoolean(QUICK_RESUME_PREF_STRING, false);
        config.uiSounds = prefs.getBoolean(UI_SOUNDS_PREF_STRING, true);
        config.adaptiveQualityMode = com.limelight.nvstream.AdaptiveQualityController.Mode.parse(
                prefs.getString("adaptive_quality_mode", "off"));
        config.qualityMinShortEdge = PreferenceResolution.listChoice(
                prefs.getString("adaptive_quality_min_resolution", "720"), QUALITY_MIN_SHORT_EDGES, 720);
        config.qualityMinFps = PreferenceResolution.listChoice(
                prefs.getString("adaptive_quality_min_fps", "30"), QUALITY_MIN_FPS, 30);
        config.thermalProtection = prefs.getBoolean(THERMAL_PROTECTION_PREF_STRING, false);
        PreferenceMigrations.dropAutoBitrateLimits(prefs);
        AutoBitrateChoice.migrate(context);
        config.applyLowerBitrate(AutoBitrateChoice.read(prefs));
        config.enablePerfOverlay = prefs.getBoolean(ENABLE_PERF_OVERLAY_STRING, DEFAULT_ENABLE_PERF_OVERLAY);
        config.overlayPosition = com.limelight.ui.OverlayPlacement.Corner.parse(
                prefs.getString(OVERLAY_POSITION_PREF_STRING, null)).key;
        config.compactOverlayDeviceInfo = prefs.getBoolean(COMPACT_OVERLAY_DEVICE_INFO_PREF_STRING, false);
        config.overlaySize = OverlaySizeChoice.read(prefs);
        config.overlayOpacity = Math.max(com.limelight.binding.video.PerformanceOverlay.OPACITY_MIN, Math.min(100,
                prefs.getInt(OVERLAY_OPACITY_PREF_STRING, com.limelight.binding.video.PerformanceOverlay.OPACITY_DEFAULT)));
        config.bindAllUsb = prefs.getBoolean(BIND_ALL_USB_STRING, DEFAULT_BIND_ALL_USB);
        config.mouseEmulation = prefs.getBoolean(MOUSE_EMULATION_STRING, DEFAULT_MOUSE_EMULATION);
        config.gamepadRadialWheel = prefs.getBoolean(GAMEPAD_RADIAL_WHEEL_PREF_STRING, false);
        config.gamepadRadialWheelButton = "guide".equals(
                prefs.getString(GAMEPAD_RADIAL_WHEEL_BUTTON_PREF_STRING, "start")) ? "guide" : "start";
        config.mouseEmulationFixedStep = prefs.getBoolean(MOUSE_EMULATION_FIXED_STEP_STRING, false);
        config.mouseEmulationSensitivity = Math.max(25, Math.min(200,
                prefs.getInt(MOUSE_EMULATION_SENSITIVITY_PREF_STRING, DEFAULT_MOUSE_EMULATION_SENSITIVITY)));
        config.disableRumble = FoldedChoice.VIBRATION.isOff(prefs);
        config.rumbleFeel = FoldedChoice.VIBRATION.valueWhileOn(prefs);
        config.backAsMeta = prefs.getBoolean(BACK_AS_META_PREF_STRING, false);
        config.backOpensMenu = prefs.getBoolean(BACK_OPENS_MENU_PREF_STRING, false);
        config.gamepadQuitCombo = prefs.getString(GAMEPAD_QUIT_COMBO_PREF_STRING, "off");
        config.gamepadMenuCombo = prefs.getString(GAMEPAD_MENU_COMBO_PREF_STRING, PreferenceConfiguration.DEFAULT_GAMEPAD_MENU_COMBO);
        config.backAsGuide = prefs.getBoolean(BACK_AS_GUIDE_PREF_STRING, false);
        config.guideMenuHoldMs = PreferenceResolution.guideMenuHoldMs(prefs.getString(GUIDE_MENU_HOLD_PREF_STRING, null));
        config.captureSystemKeys = prefs.getBoolean(CAPTURE_SYSTEM_KEYS_PREF_STRING, true);
        config.systemKeysFullscreenOnly = prefs.getBoolean(SYSTEM_KEYS_FULLSCREEN_ONLY_PREF_STRING, false);
        config.rightAltAsMeta = prefs.getBoolean(RIGHT_ALT_AS_META_PREF_STRING, false);
        String rawShortcutMode = prefs.getString("list_work_shortcut_mode", "smart");
        config.workShortcutMode = "local".equals(rawShortcutMode) || "remote".equals(rawShortcutMode)
                ? rawShortcutMode : "smart";
        config.keyboardFollowsTextFields = prefs.getBoolean(KEYBOARD_FOLLOWS_TEXT_FIELDS_PREF_STRING, true);
        config.clipboardSync = prefs.getBoolean(CLIPBOARD_SYNC_PREF_STRING, false);
        config.mouseNavButtons = prefs.getBoolean(MOUSE_NAV_BUTTONS_STRING, DEFAULT_MOUSE_NAV_BUTTONS);
        config.localMouseCursor = prefs.getBoolean(LOCAL_MOUSE_CURSOR_PREF_STRING, DEFAULT_LOCAL_MOUSE_CURSOR);
        config.inputOnlyAnyHost = prefs.getBoolean(INPUT_ONLY_ANY_HOST_PREF_STRING, DEFAULT_INPUT_ONLY_ANY_HOST);
        config.unlockFps = prefs.getBoolean(UNLOCK_FPS_STRING, DEFAULT_UNLOCK_FPS);
        config.vibrateOsc = prefs.getBoolean(VIBRATE_OSC_PREF_STRING, DEFAULT_VIBRATE_OSC);
        config.vibrateFallbackToDevice = prefs.getBoolean(VIBRATE_FALLBACK_PREF_STRING, DEFAULT_VIBRATE_FALLBACK);
        config.vibrateAlways = prefs.getBoolean(VIBRATE_ALWAYS_PREF_STRING, DEFAULT_VIBRATE_ALWAYS);
        config.vibrateFallbackToDeviceStrength = prefs.getInt(VIBRATE_FALLBACK_STRENGTH_PREF_STRING, DEFAULT_VIBRATE_FALLBACK_STRENGTH);
        config.steamHapticsTarget = PreferenceConfiguration.normalizeSteamHapticsTarget(
                prefs.getString(STEAM_HAPTICS_TARGET_PREF_STRING, DEFAULT_STEAM_HAPTICS_TARGET));
        config.emulatedController = EmulatedControllerPolicy.normalize(
                prefs.getString(EMULATED_CONTROLLER_PREF_STRING, DEFAULT_EMULATED_CONTROLLER));
        config.flipFaceButtons = prefs.getBoolean(FLIP_FACE_BUTTONS_PREF_STRING, DEFAULT_FLIP_FACE_BUTTONS);
        config.touchMode = TouchMode.resolve(
                prefs.getString(TouchMode.PREF, null),
                prefs.getBoolean(TOUCHSCREEN_TRACKPAD_PREF_STRING, DEFAULT_TOUCHSCREEN_TRACKPAD),
                prefs.getBoolean(TouchMode.NATIVE_TOUCH_PREF, false));
        config.touchscreenTrackpad = TouchMode.legacyTrackpad(config.touchMode);
        config.trackpadSpeed = Math.max(25, Math.min(400, prefs.getInt(TRACKPAD_SPEED_PREF_STRING, DEFAULT_TRACKPAD_SPEED)));
        config.localCursorSpeed = Math.max(25, Math.min(400, prefs.getInt(LOCAL_CURSOR_SPEED_PREF_STRING, DEFAULT_TRACKPAD_SPEED)));
        config.trackpadAcceleration = !FoldedChoice.ACCELERATION.isOff(prefs);
        config.trackpadAccelerationCurve = FoldedChoice.ACCELERATION.valueWhileOn(prefs);
        config.trackpadMomentum = !FoldedChoice.MOMENTUM.isOff(prefs);
        config.trackpadMomentumGlide = FoldedChoice.MOMENTUM.valueWhileOn(prefs);
        config.trackpadArea = prefs.getString(TRACKPAD_AREA_PREF_STRING, TrackpadArea.FULL);
        config.threeFingerTap = prefs.getString(THREE_FINGER_TAP_PREF_STRING, FingerTapGesture.KEYBOARD);
        config.fourFingerTap = prefs.getString(FOUR_FINGER_TAP_PREF_STRING, FingerTapGesture.NONE);
        config.multiTouchFingerTaps = prefs.getBoolean(MULTI_TOUCH_FINGER_TAPS_PREF_STRING, false);
        config.pinchToZoom = prefs.getBoolean(PINCH_TO_ZOOM_PREF_STRING, false);
        config.fingerTapOnCancel = prefs.getBoolean(FINGER_TAP_ON_CANCEL_PREF_STRING, false);
        config.pcKeyboardLayout = prefs.getString(PC_KEYBOARD_LAYOUT_PREF_STRING, "auto");
        config.pcKeyboardSize = Math.max(30, Math.min(70, prefs.getInt(PC_KEYBOARD_SIZE_PREF_STRING, 50)));
        config.pcKeyboardOpacity = Math.max(30, Math.min(100, prefs.getInt(PC_KEYBOARD_OPACITY_PREF_STRING, 90)));
        config.pcKeyGroups = pcKeyGroups(prefs);
        config.mouseSpeed = Math.max(25, Math.min(400, prefs.getInt(MOUSE_SPEED_PREF_STRING, DEFAULT_MOUSE_SPEED)));
        config.trackpadSensitivityX = Math.max(-200, Math.min(200, prefs.getInt(TRACKPAD_SENSITIVITY_X_PREF_STRING, DEFAULT_TRACKPAD_SENSITIVITY)));
        config.trackpadSensitivityY = Math.max(-200, Math.min(200, prefs.getInt(TRACKPAD_SENSITIVITY_Y_PREF_STRING, DEFAULT_TRACKPAD_SENSITIVITY)));
        config.trackpadSwapAxis = prefs.getBoolean(TRACKPAD_SWAP_AXIS_PREF_STRING, false);
        config.nativeTouchpad = prefs.getBoolean(NATIVE_TOUCHPAD_PREF_STRING, false);
        config.stylusButtonPrimary = prefs.getString(STYLUS_BUTTON_PRIMARY_PREF_STRING,
                com.limelight.binding.input.StylusButtonMapper.VALUE_DEFAULT);
        config.stylusButtonSecondary = prefs.getString(STYLUS_BUTTON_SECONDARY_PREF_STRING,
                com.limelight.binding.input.StylusButtonMapper.VALUE_DEFAULT);
        config.stylusButtonTertiary = prefs.getString(STYLUS_BUTTON_TERTIARY_PREF_STRING,
                com.limelight.binding.input.StylusButtonMapper.VALUE_DEFAULT);
        config.stylusButtonTail = prefs.getString(STYLUS_BUTTON_TAIL_PREF_STRING,
                com.limelight.binding.input.StylusButtonMapper.VALUE_DEFAULT);
        config.trackpadScrollSpeed = Math.max(10, Math.min(300, prefs.getInt(TRACKPAD_SCROLL_SPEED_PREF_STRING, DEFAULT_TRACKPAD_SCROLL_SPEED)));
    }

    private static void readAdvancedAndDisplayPrefs(Context context, SharedPreferences prefs, PreferenceConfiguration config) {
        config.enableYuv444 = PreferenceConfiguration.sharpColor(prefs);
        config.packed444 = config.enableYuv444;
        config.frameWarp = prefs.getBoolean(FRAME_WARP_PREF_STRING, false);
        config.motionCover = prefs.getBoolean(MOTION_COVER_PREF_STRING, false);
        config.frameGeneration = FrameGenerationChoice.fromPreference(
                prefs.getString(FRAME_GENERATION_PREF_STRING, FrameGenerationChoice.OFF.value));
        config.mouseMode = MouseModeChoice.resolve(context, prefs.getString(MouseModeChoice.PREF, null),
                prefs.getBoolean(ABSOLUTE_MOUSE_MODE_PREF_STRING, DEFAULT_ABSOLUTE_MOUSE_MODE));
        config.absoluteMouseMode = config.mouseMode == MouseModeChoice.DESKTOP;
        config.enableAudioFx = prefs.getBoolean(ENABLE_AUDIO_FX_PREF_STRING, DEFAULT_ENABLE_AUDIO_FX);
        config.audioPassthrough = !FoldedChoice.AUDIO_PASSTHROUGH.isOff(prefs);
        config.audioPassthroughCodec = config.audioPassthrough
                ? AudioPassthrough.selectedCodec(FoldedChoice.AUDIO_PASSTHROUGH.valueWhileOn(prefs))
                : 0;
        config.audioPassthroughSpdif = config.audioPassthrough
                && AudioPassthrough.SPDIF_FORMAT.equals(FoldedChoice.AUDIO_PASSTHROUGH.valueWhileOn(prefs));
        config.muteAudio = prefs.getBoolean(MUTE_AUDIO_PREF_STRING, false);
        config.muteOnFocusLoss = prefs.getBoolean(MUTE_ON_FOCUS_LOSS_PREF_STRING, false);
        // Anything but the chosen value pauses: nobody's private call reaches the PC by accident.
        config.keepPlayingDuringCalls = "keep".equals(prefs.getString(DURING_CALLS_PREF_STRING, "pause"));
        config.dualScreen = prefs.getBoolean(DUAL_SCREEN_PREF_STRING, false);
        config.darkenSecondScreen = prefs.getBoolean(DARKEN_SECOND_SCREEN_PREF_STRING, false);
        config.secondScreenResolution = prefs.getString(SECOND_SCREEN_RESOLUTION_PREF_STRING, SECOND_SCREEN_NATIVE);
        config.reduceRefreshRate = prefs.getBoolean(REDUCE_REFRESH_RATE_PREF_STRING, DEFAULT_REDUCE_REFRESH_RATE);
        config.fullRange = prefs.getBoolean(FULL_RANGE_PREF_STRING, DEFAULT_FULL_RANGE);
        config.gamepadTouchpadAsMouse = prefs.getBoolean(GAMEPAD_TOUCHPAD_AS_MOUSE_PREF_STRING, DEFAULT_GAMEPAD_TOUCHPAD_AS_MOUSE);
        // Android 12 (API 31) had buggy native gamepad SensorManager handles; default off in-memory
        // without permanently persisting false across OS upgrades or explicit user opt-in (nightjar#329).
        boolean defaultMotionSensors = DEFAULT_GAMEPAD_MOTION_SENSORS && Build.VERSION.SDK_INT != Build.VERSION_CODES.S;
        config.gamepadMotionSensors = prefs.getBoolean(GAMEPAD_MOTION_SENSORS_PREF_STRING, defaultMotionSensors);
        config.gamepadMotionSensorsFallbackToDevice = prefs.getBoolean(GAMEPAD_MOTION_FALLBACK_PREF_STRING, DEFAULT_GAMEPAD_MOTION_FALLBACK);
        config.gyroButton = prefs.getString(GYRO_BUTTON_PREF_STRING, DEFAULT_GYRO_BUTTON);
        config.reportDeviceBattery = prefs.getBoolean(REPORT_DEVICE_BATTERY_PREF_STRING, DEFAULT_REPORT_DEVICE_BATTERY);
        config.hevcLowLatencyMode = PreferenceConfiguration.readHevcLowLatencyMode(prefs);
        config.disableHevcLowLatency = config.hevcLowLatencyMode == HEVC_LOW_LATENCY_OFF;
        config.av1LowLatencyMode = PreferenceConfiguration.readAv1LowLatencyMode(prefs);
        config.mtkLowLatencyMode = PreferenceConfiguration.readMtkLowLatencyMode(prefs);
        config.lowLatencyReleaseMode = PreferenceConfiguration.readLowLatencyReleaseMode(prefs);
        config.customDecoderFlags = PreferenceConfiguration.readCustomDecoderFlags(prefs);
        config.phonePerformanceHints = prefs.getBoolean(PHONE_PERFORMANCE_HINTS_PREF_STRING, false);
        config.decoderCpuWarmup = prefs.getString(DECODER_CPU_WARMUP_PREF_STRING, "off");
        config.fractionalVsync = prefs.getBoolean(FRACTIONAL_VSYNC_PREF_STRING, DEFAULT_FRACTIONAL_VSYNC);
        config.phaseLock = prefs.getBoolean(PHASE_LOCK_PREF_STRING, DEFAULT_PHASE_LOCK);
        config.clientRoaming = prefs.getBoolean(CLIENT_ROAMING_PREF_STRING, true);
        config.roamingMetered = prefs.getBoolean(ROAMING_METERED_PREF_STRING, false);
        config.jumboFrames = prefs.getBoolean(JUMBO_FRAMES_PREF_STRING, false);
        config.wifiKeepAwake = prefs.getBoolean(WIFI_KEEPAWAKE_PREF_STRING, false);
        config.internetPlay = prefs.getBoolean(INTERNET_PLAY_PREF_STRING, true);
        config.wakeOnLan = prefs.getBoolean(WAKE_ON_LAN_PREF_STRING, true);
        config.virtualDisplay = prefs.getBoolean(VIRTUAL_DISPLAY_PREF_STRING, false);
        config.virtualDisplayScale = Math.max(50, Math.min(200, prefs.getInt(VIRTUAL_DISPLAY_SCALE_PREF_STRING, 100)));
        config.virtualDisplayDpi = PreferenceResolution.virtualDisplayDpi(prefs.getString(VIRTUAL_DISPLAY_DPI_PREF_STRING, "0"));
        config.rtxHdr = parseEnhancementChoice(prefs.getString(RTX_HDR_PREF_STRING, "host"));
        config.rtxVideo = parseEnhancementChoice(prefs.getString(RTX_VIDEO_PREF_STRING, "host"));
        config.vrrRequested = prefs.getBoolean(VRR_PREF_STRING, false);
        config.baseFramePacing = config.framePacing;
        config.baseUltraLowLatency = config.ultraLowLatency;
        config.baseReduceRefreshRate = config.reduceRefreshRate;
        config.baseContentRateFrameRate = prefs.getBoolean(CONTENT_RATE_FRAME_RATE_PREF_STRING, false);
        config.baseLaunchRefreshRateX100 = config.launchRefreshRateX100;
        config.upscalingMode = UpscalingPolicy.Mode.fromPreference(prefs.getString(UPSCALING_PREF_STRING, "off"));
        config.upscalingSharpness = Math.max(0, Math.min(100, prefs.getInt(UPSCALING_SHARPNESS_PREF_STRING, 50)));
        config.vulkanRender = prefs.getBoolean(VULKAN_RENDER_PREF_STRING, false);
        config.directToScreen = PreferenceConfiguration.readDirectToScreen(prefs);
        config.debugHdrHlgOnly = prefs.getBoolean(DEBUG_HDR_HLG_ONLY_PREF_STRING, false);
        config.applyVrrAvailability(com.limelight.binding.video.DisplayFrameRatePolicy.vrrOffered(context));
    }

    static PcKeyGroups pcKeyGroups(SharedPreferences prefs) {
        return new PcKeyGroups(prefs.getBoolean(PC_KEYBOARD_FUNCTION_PREF_STRING, true),
                prefs.getBoolean(PC_KEYBOARD_NUMBERS_PREF_STRING, true),
                prefs.getBoolean(PC_KEYBOARD_NAVIGATION_PREF_STRING, true));
    }

    /** Parses a global RTX enhancement preference ("on", "off", or "host"/null). */
    static Boolean parseEnhancementChoice(String value) {
        if ("on".equals(value)) return Boolean.TRUE;
        if ("off".equals(value)) return Boolean.FALSE;
        return null;
    }

    /** Minutes without input before a stream lets the screen go; anything but an offered time keeps it on. */
    static int screenTimeoutMinutes(String stored) {
        switch (stored) {
            case "5": case "10": case "20": case "30": return Integer.parseInt(stored);
            default: return 0;
        }
    }
}
