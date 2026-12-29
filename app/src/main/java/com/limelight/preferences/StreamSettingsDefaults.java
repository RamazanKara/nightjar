package com.limelight.preferences;

import android.content.Context;
import android.content.SharedPreferences;
import android.os.Build;
import android.preference.PreferenceManager;

import com.limelight.R;

/** Applies the same device defaults at first launch, in Settings and after Reset all settings. */
public final class StreamSettingsDefaults {
    private StreamSettingsDefaults() { }

    static boolean motionDefault() {
        // Match PreferenceReader, including Android 12 (but not 12L).
        return PreferenceConfiguration.DEFAULT_GAMEPAD_MOTION_SENSORS && Build.VERSION.SDK_INT != Build.VERSION_CODES.S;
    }

    public static void fill(Context context, SharedPreferences prefs, boolean readAgain) {
        inflate(prefs, () -> PreferenceManager.setDefaultValues(context, R.xml.preferences, readAgain));
    }

    /** XML writes true even on Android 12. Leave an unset choice implicit across OS upgrades.
     * Returns whether the inflated switch also needs to reflect the device default. */
    static boolean inflate(SharedPreferences prefs, Runnable load) {
        String motion = PreferenceConfiguration.GAMEPAD_MOTION_SENSORS_PREF_STRING;
        boolean motionUnset = !motionDefault() && !prefs.contains(motion);
        load.run();
        if (motionUnset && prefs.contains(motion)) prefs.edit().remove(motion).apply();
        return motionUnset;
    }
}
