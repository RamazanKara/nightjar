package com.limelight.preferences;

import android.content.Context;
import android.content.SharedPreferences;
import android.preference.PreferenceManager;

import com.limelight.binding.video.DisplayFrameRatePolicy;
import com.limelight.binding.video.MediaCodecHelper;
import com.limelight.binding.video.PerformanceOverlay;
import com.limelight.binding.video.UpscalingPolicy;
import com.limelight.binding.video.VideoRendererChoice;

import java.util.Arrays;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;
import java.util.WeakHashMap;

import static com.limelight.preferences.SettingsCatalogGen.*;

/**
 * One-time preference migrations, retired-key cleanups, and streaming reset helpers for {@link PreferenceConfiguration}.
 */
final class PreferenceMigrations {
    private static final Set<String> RETIRED_KEY_SET = new HashSet<>(Arrays.asList(RETIRED_KEYS));
    private static final WeakHashMap<SharedPreferences, RetiredTracker> RETIRED_TRACKERS = new WeakHashMap<>();

    private static final class RetiredTracker {
        boolean clean;
        boolean cleaning;
        final SharedPreferences.OnSharedPreferenceChangeListener listener = (p, key) -> {
            synchronized (RETIRED_TRACKERS) {
                if (!cleaning && (key == null || RETIRED_KEY_SET.contains(key))) {
                    clean = false;
                }
            }
        };
    }

    private PreferenceMigrations() {}

    static void resetStreamingSettings(Context context) {
        // The first thing this version does may be this reset: a missing pacing is still Low latency then.
        keepEarlierPacing(context);
        String crashHostUuid = context.getSharedPreferences("DecoderTombstone", Context.MODE_PRIVATE)
                .getString("CrashHostUuid", null);
        if (crashHostUuid != null) {
            HostStreamProfile.reset(context, crashHostUuid);
        }
        StreamProfiles.clearVideoOverrides(context);
        AppStreamSettings.clearVideoOverrides(context, crashHostUuid);
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        // Who has either low latency mode, or answered to keep it, doesn't get Balanced from a crash.
        boolean lowLatency = PreferenceResolution.framePacingValue(pacingAfterNativeDefaults(context))
                == PreferenceConfiguration.FRAME_PACING_MIN_LATENCY;
        prefs.edit()
                // Keep migration version at or above native defaults so readPreferences() won't undo the crash reset.
                .putInt(PREFS_VERSION_PREF_STRING, Math.max(prefs.getInt(PREFS_VERSION_PREF_STRING, 0), PROFILE_NATIVE_VERSION))
                .remove(BITRATE_PREF_STRING)
                .remove(BITRATE_USER_SET_PREF_STRING)
                .remove(BITRATE_PREF_OLD_STRING)
                .remove(LEGACY_RES_FPS_PREF_STRING)
                .remove(RESOLUTION_PREF_STRING)
                .remove(RESOLUTION_FOLLOWS_SCREEN_PREF_STRING)
                .remove(FPS_PREF_STRING)
                .remove(TipSettings.AUTO_FPS)
                .remove(TipSettings.AUTO_PACING)
                .remove(TipSettings.AUTO_HDR)
                .remove(VIDEO_FORMAT_PREF_STRING)
                .remove(ENABLE_HDR_PREF_STRING)
                .remove(ENABLE_SDR10_PREF_STRING)
                .remove(HdrFormatChoice.PREF_KEY)
                .remove(HDR_WINDOW_COLOR_MODE_PREF_STRING)
                .remove(DEBUG_HDR_HLG_ONLY_PREF_STRING)
                .remove(UNLOCK_FPS_STRING)
                .remove(FULL_RANGE_PREF_STRING)
                .remove(VULKAN_RENDER_PREF_STRING)
                .remove(DIRECT_TO_SCREEN_PREF_STRING)
                .remove(UPSCALING_PREF_STRING)
                .remove(UPSCALING_SHARPNESS_PREF_STRING)
                .remove(FRAME_WARP_PREF_STRING)
                .remove(MOTION_COVER_PREF_STRING)
                .remove(FRAME_GENERATION_PREF_STRING)
                .remove(YUV444_PREF_STRING)
                .remove(PACKED_444_PREF_STRING)
                .remove(VRR_PREF_STRING)
                .remove(SimpleProfile.VRR_OPT_IN)
                .remove(SimpleProfile.VRR_LAST)
                .remove(CONTENT_RATE_FRAME_RATE_PREF_STRING)
                // Written, not removed: a missing one is from a version whose default was Low latency (keepEarlierPacing).
                .putString(FRAME_PACING_PREF_STRING, lowLatency ? FramePacingChoice.LATENCY : DEFAULT_FRAME_PACING)
                .remove(FRACTIONAL_VSYNC_PREF_STRING)
                .remove(PHASE_LOCK_PREF_STRING)
                .remove(PreferenceConfiguration.LOW_LATENCY_RELEASE_MODE_PREF_STRING)
                .remove(REDUCE_REFRESH_RATE_PREF_STRING)
                .remove(HEVC_LOW_LATENCY_MODE_PREF_STRING)
                .remove(DISABLE_HEVC_LOW_LATENCY_PREF_STRING)
                .remove(PreferenceConfiguration.AV1_LOW_LATENCY_MODE_PREF_STRING)
                .remove(PreferenceConfiguration.CUSTOM_DECODER_FLAGS_PREF_STRING)
                .putBoolean(PHONE_PERFORMANCE_HINTS_PREF_STRING, false)
                .remove(DECODER_CPU_WARMUP_PREF_STRING)
                .apply();
        retireUnusedPrefs(prefs);
    }

    static void completeLanguagePreferenceMigration(Context context) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        prefs.edit().putString(LANGUAGE_PREF_STRING, DEFAULT_LANGUAGE).apply();
    }

    static void migratePcProfilesToOverrides(Context context) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        if (prefs.getBoolean(PC_PROFILES_OVERRIDES_PREF_STRING, false)) {
            return;
        }
        int changed = HostStreamProfile.migrateAllToOverrides(context, PreferenceConfiguration.readPreferences(context));
        if (changed > 0) {
            com.limelight.LimeLog.info("PC stream profiles now keep only their own values: " + changed);
        }
        prefs.edit().putBoolean(PC_PROFILES_OVERRIDES_PREF_STRING, true).apply();
    }

    // Older installs hold the XML defaults written on first launch (720p60).
    // Move them once to the phone's native resolution and refresh rate.
    static boolean migrateToNativeDefaults(SharedPreferences prefs, String nativeResolution, float panelMaxHz) {
        int version = prefs.getInt(PREFS_VERSION_PREF_STRING, 0);
        if (nativeResolution == null || version >= FOLLOW_SCREEN_VERSION) {
            return false;
        }
        SharedPreferences.Editor editor = prefs.edit();
        if (version < NATIVE_DEFAULTS_VERSION) {
            // Low latency stays (keepEarlierPacing), and BalancedPacingNotice asks about it.
            String pacing = FramePacingChoice.LATENCY.equals(prefs.getString(FRAME_PACING_PREF_STRING, null))
                    ? FramePacingChoice.LATENCY : DEFAULT_FRAME_PACING;
            String fps = Integer.toString(DisplayFrameRatePolicy.streamFrameRate(panelMaxHz));
            if (prefs.contains(TipSettings.AUTO_FPS)) editor.putString(TipSettings.AUTO_FPS, fps);
            editor.putString(RESOLUTION_PREF_STRING, nativeResolution)
                    .putString(FPS_PREF_STRING, fps)
                    .putInt(BITRATE_PREF_STRING, PreferenceResolution.getDefaultBitrate(nativeResolution, fps))
                    .putBoolean(BITRATE_USER_SET_PREF_STRING, false)
                    .remove(BITRATE_PREF_OLD_STRING)
                    .putString(FRAME_PACING_PREF_STRING, pacing)
                    .putString(UPSCALING_PREF_STRING, "off")
                    // Off was only the default of these installs, not a choice (migrateAv1LowLatencyOff).
                    .remove("checkbox_codec_low_latency")
                    .remove("checkbox_vendor_low_latency");
        }
        editor.putBoolean(RESOLUTION_FOLLOWS_SCREEN_PREF_STRING, true)
                .putInt(PREFS_VERSION_PREF_STRING, FOLLOW_SCREEN_VERSION);
        editor.apply();
        return true;
    }

    /**
     * Only a new install starts on Balanced and HDR Auto. Seed both before Android fills in the XML defaults.
     * An older install or a restored backup keeps its settings, including an implicit HDR Off.
     */
    static void keepEarlierPacing(Context context) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        if (prefs.getAll().isEmpty()) {
            boolean hdr = SimpleProfile.automaticHdr(context);
            prefs.edit().putString(FRAME_PACING_PREF_STRING, DEFAULT_FRAME_PACING)
                    .putBoolean(ENABLE_HDR_PREF_STRING, hdr)
                    .putString(TipSettings.AUTO_FPS, DEFAULT_FPS)
                    .putString(TipSettings.AUTO_PACING, DEFAULT_FRAME_PACING)
                    .putBoolean(TipSettings.AUTO_HDR, hdr)
                    .apply();
            BalancedPacingNotice.nothingToAsk(context);
        } else {
            keepPacingOfSettings(context);
        }
    }

    /**
     * Before 8.1.3 a missing frame pacing meant Low latency (a reset after crashes removed it): it keeps that, and
     * {@link BalancedPacingNotice} asks. Settings older than the native defaults with Balanced have it by choice, or from
     * the defaults this version just stored: nothing to ask. A restored backup goes through this too, before anything
     * stores the new default for what it doesn't hold.
     */
    static void keepPacingOfSettings(Context context) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        // Folds the older switch the pacing replaced.
        String stored = prefs.contains(LEGACY_DISABLE_FRAME_DROP_PREF_STRING) ? PreferenceResolution.storedFramePacing(context)
                : prefs.getString(FRAME_PACING_PREF_STRING, null);
        boolean beforeNativeDefaults = prefs.getInt(PREFS_VERSION_PREF_STRING, 0) < NATIVE_DEFAULTS_VERSION;
        if (beforeNativeDefaults && FramePacingChoice.BALANCED.equals(stored)) {
            BalancedPacingNotice.nothingToAsk(context);
        } else if (stored == null) {
            prefs.edit().putString(FRAME_PACING_PREF_STRING, FramePacingChoice.LATENCY).apply();
        }
    }

    /**
     * The pacing the native defaults leave. They gave older settings Low latency, whatever those held but Balanced. On
     * an install that is new or has answered {@link BalancedPacingNotice}, the stored one is a choice and stays.
     */
    private static String pacingAfterNativeDefaults(Context context) {
        String stored = PreferenceResolution.storedFramePacing(context);
        boolean older = PreferenceManager.getDefaultSharedPreferences(context).getInt(PREFS_VERSION_PREF_STRING, 0)
                < NATIVE_DEFAULTS_VERSION && !BalancedPacingNotice.settled(context);
        return older && !FramePacingChoice.BALANCED.equals(stored) ? FramePacingChoice.LATENCY : stored;
    }

    static void migrateToNativeDefaults(Context context) {
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context);
        keepEarlierPacing(context);
        int version = prefs.getInt(PREFS_VERSION_PREF_STRING, 0);
        if (version < FOLLOW_SCREEN_VERSION) {
            String nativeResolution = PreferenceResolution.nativeResolution(context);
            float maxHz = version < NATIVE_DEFAULTS_VERSION ? PreferenceResolution.panelMaxRefreshRate(context) : 60f;
            String pacing = pacingAfterNativeDefaults(context);
            if (migrateToNativeDefaults(prefs, nativeResolution, maxHz)) {
                prefs.edit().putString(FRAME_PACING_PREF_STRING, pacing).apply();
            }
            version = prefs.getInt(PREFS_VERSION_PREF_STRING, 0);
        }
        if (version == FOLLOW_SCREEN_VERSION) {
            int changed = HostStreamProfile.migrateAllToNative(context);
            if (changed > 0) {
                com.limelight.LimeLog.info("PC stream profiles switched from 1920x1080 to native: " + changed);
            }
            prefs.edit().putInt(PREFS_VERSION_PREF_STRING, PROFILE_NATIVE_VERSION).apply();
        }
    }

    static boolean migrateAutoReconnectDefault(SharedPreferences prefs) {
        if (prefs.getBoolean(AUTO_RECONNECT_DEFAULT_ON_PREF_STRING, false)) {
            return false;
        }
        boolean wasOff = !prefs.getBoolean(AUTO_RECONNECT_PREF_STRING, DEFAULT_AUTO_RECONNECT);
        SharedPreferences.Editor editor = prefs.edit().putBoolean(AUTO_RECONNECT_DEFAULT_ON_PREF_STRING, true);
        if (wasOff) {
            editor.putBoolean(AUTO_RECONNECT_PREF_STRING, true);
        }
        editor.apply();
        return wasOff;
    }

    static boolean migrateDisableWarningsDefault(SharedPreferences prefs) {
        if (prefs.getBoolean(DISABLE_WARNINGS_DEFAULT_ON_PREF_STRING, false)) {
            return false;
        }
        boolean wasOff = !prefs.getBoolean(DISABLE_TOASTS_PREF_STRING, DEFAULT_DISABLE_TOASTS);
        SharedPreferences.Editor editor = prefs.edit().putBoolean(DISABLE_WARNINGS_DEFAULT_ON_PREF_STRING, true);
        if (wasOff) {
            editor.putBoolean(DISABLE_TOASTS_PREF_STRING, true);
        }
        editor.apply();
        return wasOff;
    }

    /**
     * Keep Wi-Fi awake is off again unless somebody turns it on. 8.0.0 to 8.0.2 had it on and stored that with the other
     * defaults, so an "on" of theirs can't be told from a choice and goes off, once. They stored Work shortcut
     * routing, new in 8.0.0, in the same go: an "on" without that one was chosen before 8.0.0 and stays.
     */
    static boolean migrateWifiKeepAwakeDefault(SharedPreferences prefs) {
        if (prefs.getBoolean(WIFI_KEEPAWAKE_DEFAULT_OFF_PREF_STRING, false)) {
            return false;
        }
        boolean storedDefault = prefs.getBoolean(WIFI_KEEPAWAKE_PREF_STRING, false)
                && prefs.contains("list_work_shortcut_mode");
        SharedPreferences.Editor editor = prefs.edit().putBoolean(WIFI_KEEPAWAKE_DEFAULT_OFF_PREF_STRING, true);
        if (storedDefault) {
            editor.putBoolean(WIFI_KEEPAWAKE_PREF_STRING, false);
        }
        editor.apply();
        return storedDefault;
    }

    /** Migrates legacy packed 4:4:4 toggle into the unified Sharper colored text key before cleanup. */
    static void migratePacked444ToYuv444(SharedPreferences prefs) {
        if (prefs.getBoolean(PACKED_444_PREF_STRING, false) && !prefs.getBoolean(YUV444_PREF_STRING, false)) {
            prefs.edit().putBoolean(YUV444_PREF_STRING, true).apply();
        }
    }

    /**
     * Migrates pre-release {@code checkbox_immediate_release} / {@code checkbox_fast_vsync}
     * booleans into the unified {@code list_low_latency_release_mode} enum before retired-key
     * cleanup, preserving Immediate-over-Fast-V-Sync precedence when both were enabled.
     */
    static void migrateLowLatencyReleaseMode(SharedPreferences prefs) {
        boolean hasImmediate = prefs.contains("checkbox_immediate_release");
        boolean hasFastVsync = prefs.contains("checkbox_fast_vsync");
        if (!hasImmediate && !hasFastVsync) {
            return;
        }
        if (!prefs.contains(PreferenceConfiguration.LOW_LATENCY_RELEASE_MODE_PREF_STRING)) {
            boolean immediate = hasImmediate && prefs.getBoolean("checkbox_immediate_release", false);
            boolean fastVsync = hasFastVsync && prefs.getBoolean("checkbox_fast_vsync", false);
            if (immediate) {
                prefs.edit().putString(PreferenceConfiguration.LOW_LATENCY_RELEASE_MODE_PREF_STRING, "immediate").apply();
            } else if (fastVsync) {
                prefs.edit().putString(PreferenceConfiguration.LOW_LATENCY_RELEASE_MODE_PREF_STRING, "fast_vsync").apply();
            }
        }
    }

    /** Who had the Vulkan front buffer on keeps drawing into the picture on screen; for everyone else it is On. */
    static void migrateVulkanFrontBuffer(SharedPreferences prefs) {
        if (prefs.getBoolean("checkbox_vulkan_front_buffer", false) && !prefs.contains(DIRECT_TO_SCREEN_PREF_STRING)) {
            prefs.edit().putString(DIRECT_TO_SCREEN_PREF_STRING, DirectToScreen.FASTEST.value).apply();
        }
    }

    /**
     * "Low-latency decoding" off, the switch 7.2.0 removed, keeps AV1 without the flags it left out: some boxes show
     * AV1 only so (nightjar#243). It is still there after an update straight from an older version and in an older
     * backup. The switch stored both keys; one alone off is no "off".
     */
    static void migrateAv1LowLatencyOff(SharedPreferences prefs) {
        if (!prefs.contains("checkbox_codec_low_latency") || !prefs.contains("checkbox_vendor_low_latency") ||
                prefs.getBoolean("checkbox_codec_low_latency", true) || prefs.getBoolean("checkbox_vendor_low_latency", true) ||
                !"auto".equals(prefs.getString(PreferenceConfiguration.AV1_LOW_LATENCY_MODE_PREF_STRING, "auto"))) {
            return;
        }
        prefs.edit().putString(PreferenceConfiguration.AV1_LOW_LATENCY_MODE_PREF_STRING, "off").apply();
        com.limelight.LimeLog.info("\"Low-latency decoding\" was off; AV1 low-latency flags are now Off");
    }

    /** Removes every retired preference key listed in {@link SettingsCatalogGen#RETIRED_KEYS}. */
    static void retireUnusedPrefs(SharedPreferences prefs) {
        RetiredTracker tracker;
        synchronized (RETIRED_TRACKERS) {
            tracker = RETIRED_TRACKERS.get(prefs);
            if (tracker == null) {
                tracker = new RetiredTracker();
                prefs.registerOnSharedPreferenceChangeListener(tracker.listener);
                RETIRED_TRACKERS.put(prefs, tracker);
            }
            if (tracker.clean && prefs.contains(PREFS_VERSION_PREF_STRING)) {
                return;
            }
            tracker.cleaning = true;
        }
        try {
            SharedPreferences.Editor editor = null;
            for (String key : RETIRED_KEYS) {
                if (prefs.contains(key)) {
                    editor = (editor != null ? editor : prefs.edit()).remove(key);
                }
            }
            if (editor != null) editor.apply();
            synchronized (RETIRED_TRACKERS) {
                tracker.clean = true;
            }
        } finally {
            synchronized (RETIRED_TRACKERS) {
                tracker.cleaning = false;
            }
        }
    }

    static void migrateOverlayMode(SharedPreferences prefs) {
        String stored = prefs.getString(OVERLAY_MODE_PREF_STRING, null);
        String mode = PerformanceOverlay.normalizeMode(stored);
        SharedPreferences.Editor editor = null;
        if (!prefs.getBoolean(OVERLAY_COMPACT_DEFAULT_PREF_STRING, false)) {
            if (stored == null || PerformanceOverlay.MODE_STATISTICS.equals(stored)) {
                mode = PerformanceOverlay.MODE_COMPACT;
            }
            editor = prefs.edit().putBoolean(OVERLAY_COMPACT_DEFAULT_PREF_STRING, true);
        }
        if (!mode.equals(stored)) {
            editor = (editor != null ? editor : prefs.edit()).putString(OVERLAY_MODE_PREF_STRING, mode);
        }
        if (editor != null) editor.apply();
    }

    static boolean migrateRetiredGlRender(SharedPreferences prefs, int sdkInt) {
        if (!prefs.contains(RETIRED_GL_RENDER_PREF_STRING)) return false;
        boolean wasOn = prefs.getBoolean(RETIRED_GL_RENDER_PREF_STRING, false);
        boolean chosen = prefs.contains(VULKAN_RENDER_PREF_STRING);
        boolean upscaling = UpscalingPolicy.Mode.fromPreference(
                prefs.getString(UPSCALING_PREF_STRING, "off")) != UpscalingPolicy.Mode.OFF;
        boolean supported = sdkInt >= VideoRendererChoice.MIN_SDK;
        boolean switchOn = wasOn && !chosen && !upscaling && supported;
        SharedPreferences.Editor editor = prefs.edit().remove(RETIRED_GL_RENDER_PREF_STRING);
        if (switchOn) editor.putBoolean(VULKAN_RENDER_PREF_STRING, true);
        editor.apply();
        if (wasOn && !switchOn) {
            com.limelight.LimeLog.info("\"Render through OpenGL\" was on and is gone; Vulkan stays off (" +
                    (chosen ? "a Vulkan choice exists" : upscaling ? "an upscaler is selected" :
                            "Android " + sdkInt + " is too old") + ")");
        }
        return switchOn;
    }

    static void retireOscStyle(Context context, SharedPreferences prefs) {
        boolean modern = false;
        boolean present = prefs.contains(RETIRED_OSC_STYLE_PREF_STRING);
        if (present) {
            try {
                modern = "modern".equals(prefs.getString(RETIRED_OSC_STYLE_PREF_STRING, null));
            } catch (ClassCastException ignored) {
                // Legacy non-string values (e.g. int) map to classic, matching prior behavior.
            }
        }
        com.limelight.binding.input.pad.ClassicLayoutMigration.retireStyle(context, modern,
                prefs.getBoolean(FLIP_FACE_BUTTONS_PREF_STRING, DEFAULT_FLIP_FACE_BUTTONS));
        if (present) prefs.edit().remove(RETIRED_OSC_STYLE_PREF_STRING).apply();
    }

    static void migrateKeyNames(SharedPreferences prefs) {
        com.limelight.ui.AppTheme.migrateTheme(prefs);
        Map<String, ?> all = null;
        SharedPreferences.Editor editor = null;
        for (String[] rename : RENAMED_PREFS) {
            if (!prefs.contains(rename[0])) continue;
            if (all == null) all = prefs.getAll();
            Object value = all.get(rename[0]);
            editor = editor != null ? editor : prefs.edit();
            if ("checkbox_auto_bitrate".equals(rename[0])) {
                // Fold checkbox_auto_bitrate directly into lower_bitrate before retireUnusedPrefs
                // can remove the intermediate retired adaptive_bitrate key.
                if (value instanceof Boolean) {
                    boolean lost = prefs.getBoolean(AutoBitrateChoice.RETIRED_LOST, false);
                    boolean keep = prefs.getBoolean(AutoBitrateChoice.RETIRED_KEEP, false);
                    editor.putString(AutoBitrateChoice.SETTINGS_KEY,
                            AutoBitrateChoice.fromSwitches((Boolean) value, lost, keep));
                }
                editor.remove(rename[0])
                        .remove(AutoBitrateChoice.RETIRED_BUSY)
                        .remove(AutoBitrateChoice.RETIRED_LOST)
                        .remove(AutoBitrateChoice.RETIRED_KEEP);
                continue;
            }
            if ("performance_overlay_opacity".equals(rename[0])) {
                // Its 100% was a panel 80% opaque; the new key says what the panel is, so the overlay looks as before. It
                // wins over a stored new value: that is the XML default, or the old one comes from an imported backup.
                if (value instanceof Integer) {
                    editor.putInt(rename[1], com.limelight.binding.video.PerformanceOverlay.opacityFromShare((Integer) value));
                }
                editor.remove(rename[0]);
                continue;
            }
            if (value instanceof Boolean) editor.putBoolean(rename[1], (Boolean) value);
            else if (value instanceof String) editor.putString(rename[1], (String) value);
            else if (value instanceof Integer) editor.putInt(rename[1], (Integer) value);
            editor.remove(rename[0]);
        }
        if (editor != null) editor.apply();
        // Ensure any remaining legacy adaptive-bitrate switch keys fold into lower_bitrate
        // before retireUnusedPrefs runs (no-op without getAll() when absent).
        AutoBitrateChoice.migrateSettings(prefs);
    }

    static void dropAutoBitrateLimits(SharedPreferences prefs) {
        SharedPreferences.Editor editor = null;
        for (String key : REMOVED_AUTO_BITRATE_LIMIT_PREFS) {
            if (prefs.contains(key)) editor = (editor != null ? editor : prefs.edit()).remove(key);
        }
        if (editor != null) editor.apply();
    }
}
