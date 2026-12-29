package com.limelight.preferences;

import android.content.SharedPreferences;
import android.os.Build;

import com.limelight.binding.video.DisplayFrameRatePolicy;
import com.limelight.binding.video.MediaCodecHelper;

/**
 * Built-in stream presets applied from Settings chips, ordered like
 * {@code nightjar_policy::presets::Preset::ALL} so matching takes the first preset that fits.
 */
public enum StreamPreset {
    // The phone's own resolution at the panel's top refresh rate, with the Low latency pacing: for games.
    NATIVE,
    // The phone's own resolution at 60 fps (never above the panel), balanced pacing: for reading and work.
    DESKTOP_TEXT,
    // Ultra-low-latency enthusiast profile: native resolution & top refresh rate, VRR enabled where
    // offered and Low latency pacing.
    ENTHUSIAST,
    // The phone's own resolution at the panel's top refresh rate, paced for the smoothest picture.
    SMOOTH_TV,
    // Two thirds of the phone's resolution at 60 fps (never above the panel), balanced pacing: for a weaker network.
    WIFI_AWAY,
    // The phone's own resolution at 30 fps, with the panel slowed to match and the GPU left alone.
    BATTERY_SAVER;

    // Desktop text's and Wi-Fi / Away's frame rate, never above the panel's top rate.
    static final int CAPPED_FPS = 60;

    // The Smoothness choice (SimpleProfile) with Desktop text's pacing and VRR.
    private static final String BALANCED_SMOOTHNESS = "balanced";

    int fps(float panelMaxHz) {
        int screen = DisplayFrameRatePolicy.streamFrameRate(panelMaxHz);
        switch (this) {
            case BATTERY_SAVER: return 30;
            case DESKTOP_TEXT:
            case WIFI_AWAY: return Math.min(CAPPED_FPS, screen);
            default: return screen;
        }
    }

    String pacing() {
        switch (this) {
            case SMOOTH_TV: return FramePacingChoice.SMOOTHNESS;
            case DESKTOP_TEXT:
            case WIFI_AWAY: return FramePacingChoice.BALANCED;
            case BATTERY_SAVER: return FramePacingChoice.CAP_FPS;
            default: return FramePacingChoice.LATENCY;
        }
    }

    // Native sets Low latency, and settings nobody changed still read as Native (nightjar-policy's presets).
    // Up to 60 Hz those untouched settings hold Desktop text's values too, so there the stored Smoothness tells them
    // apart: Auto is Native, Balanced (which Desktop text sets) is Desktop text.
    private boolean readsAsOwnPacing(SharedPreferences preferences, float panelMaxHz) {
        String stored = FramePacingChoice.read(preferences);
        boolean sameRate = NATIVE.fps(panelMaxHz) == DESKTOP_TEXT.fps(panelMaxHz);
        boolean balancedChosen = BALANCED_SMOOTHNESS.equals(preferences.getString(SimpleProfile.SMOOTHNESS, "auto"));
        if (this == DESKTOP_TEXT && sameRate && !balancedChosen) {
            return false;
        }
        if (this == NATIVE && PreferenceConfiguration.DEFAULT_FRAME_PACING.equals(stored)) {
            return !sameRate || !balancedChosen;
        }
        return pacing().equals(stored);
    }

    // The resolution it streams at: the screen's own, or two thirds of it for Wi-Fi / Away.
    String resolution(String nativeResolution) {
        return this == WIFI_AWAY ? twoThirds(nativeResolution) : nativeResolution;
    }

    // Two thirds of a WxH resolution: the Resolution picker's 67 % step (ResolutionSteps, resolution_scale::scaled).
    static String twoThirds(String resolution) {
        int x = resolution.indexOf('x');
        try {
            int[] size = ResolutionSteps.scaled(Integer.parseInt(resolution.substring(0, x)),
                    Integer.parseInt(resolution.substring(x + 1)), 67);
            return size[0] + "x" + size[1];
        } catch (RuntimeException e) {
            return resolution;
        }
    }

    // A VRR choice saved where it isn't offered reads as off (SettingRules.vrrOn), so it doesn't make a preset custom.
    // Balanced reads as Balanced whichever newest-frame switch is on, and Phone performance hints are the player's own
    // choice, off until it is made (nightjar#416): no preset sets either.
    boolean matches(SharedPreferences preferences, String nativeResolution, float panelMaxHz, boolean vrrOffered) {
        String resolution = resolution(nativeResolution);
        String fps = Integer.toString(fps(panelMaxHz));
        int bitrate = PreferenceConfiguration.getShownDefaultBitrate(preferences, resolution, fps, null);
        boolean followsScreen = preferences.getBoolean(
                PreferenceConfiguration.RESOLUTION_FOLLOWS_SCREEN_PREF_STRING, false);
        String saved = preferences.getString(PreferenceConfiguration.RESOLUTION_PREF_STRING, PreferenceConfiguration.DEFAULT_RESOLUTION);
        boolean resolutionMatches = this == WIFI_AWAY ? !followsScreen && resolution.equals(saved)
                : followsScreen || resolution.equals(saved);
        boolean vrrSaved = preferences.getBoolean("checkbox_vrr", false);
        boolean vrrMismatch = this == ENTHUSIAST
                ? (vrrOffered && !vrrSaved)
                : (vrrOffered && vrrSaved);
        if (!resolutionMatches ||
                !fps.equals(preferences.getString(PreferenceConfiguration.FPS_PREF_STRING, PreferenceConfiguration.DEFAULT_FPS)) ||
                preferences.getInt(PreferenceConfiguration.BITRATE_PREF_STRING, bitrate) != bitrate ||
                vrrMismatch ||
                !readsAsOwnPacing(preferences, panelMaxHz) ||
                !"off".equals(preferences.getString(PreferenceConfiguration.UPSCALING_PREF_STRING, "off")) ||
                preferences.getBoolean("checkbox_reduce_refresh_rate", false) != (this == BATTERY_SAVER)) {
            return false;
        }
        if (this == ENTHUSIAST && !vrrOffered) {
            return false;
        }
        return true;
    }

    // The codec, HDR and 4:4:4 choices stay as they are; the bitrate is the default for that codec, size and rate.
    void apply(SharedPreferences preferences, String nativeResolution, float panelMaxHz) {
        apply(preferences, nativeResolution, panelMaxHz, true);
    }

    void apply(SharedPreferences preferences, String nativeResolution, float panelMaxHz, boolean vrrOffered) {
        String resolution = resolution(nativeResolution);
        String fps = Integer.toString(fps(panelMaxHz));
        SharedPreferences.Editor editor = preferences.edit()
                .putString(PreferenceConfiguration.RESOLUTION_PREF_STRING, resolution)
                // Wi-Fi / Away's two thirds is a fixed size, so it doesn't follow the screen.
                .putBoolean(PreferenceConfiguration.RESOLUTION_FOLLOWS_SCREEN_PREF_STRING, this != WIFI_AWAY)
                .putString(PreferenceConfiguration.FPS_PREF_STRING, fps)
                .remove(TipSettings.AUTO_FPS)
                .remove(TipSettings.AUTO_PACING)
                .putInt(PreferenceConfiguration.BITRATE_PREF_STRING,
                        PreferenceConfiguration.getShownDefaultBitrate(preferences, resolution, fps, null))
                .putBoolean(PreferenceConfiguration.BITRATE_USER_SET_PREF_STRING, false)
                .putBoolean("checkbox_vrr", this == ENTHUSIAST && vrrOffered)
                .putString(PreferenceConfiguration.UPSCALING_PREF_STRING, "off")
                .putString(PreferenceConfiguration.FRAME_PACING_PREF_STRING, pacing())
                .putBoolean("checkbox_reduce_refresh_rate", this == BATTERY_SAVER);
        if (this == DESKTOP_TEXT) {
            editor.putString(SimpleProfile.SMOOTHNESS, BALANCED_SMOOTHNESS);
        } else if (this == NATIVE && BALANCED_SMOOTHNESS.equals(preferences.getString(SimpleProfile.SMOOTHNESS, "auto"))) {
            // Desktop text's choice does not outlive it: Native's pacing reads as Auto.
            editor.putString(SimpleProfile.SMOOTHNESS, "auto");
        }
        editor.apply();
    }
}
