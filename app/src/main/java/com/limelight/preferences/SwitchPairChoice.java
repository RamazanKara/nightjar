package com.limelight.preferences;

import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.provider.Settings;

import com.limelight.BuildConfig;
import com.limelight.R;
import com.limelight.binding.input.KeyboardAccessibilityService;
import com.limelight.binding.input.PhysicalKeyboardCapture;
import com.limelight.ui.NavigationDialogBuilder;
import com.limelight.utils.UiHelper;

/**
 * Rows that were two switches each and are one choice now, as on desktop Nightjar (nightjar_policy::choices). Each
 * is still saved in its two switches, so presets, older versions and everything that reads them keep working, and a
 * pair saved before reads as the stream used it. The row's key names it and stores nothing of its own beyond the
 * first switch.
 */
enum SwitchPairChoice {
    /** Back, Stream menu, Guide. With both switches on the menu won (GameKeyboardInput.handlePhysicalBackMenuKey). */
    BACK_BUTTON("back_button", R.string.title_back_button, R.string.summary_back_button, R.array.back_button_names,
            PreferenceConfiguration.BACK_OPENS_MENU_PREF_STRING, false, PreferenceConfiguration.BACK_AS_GUIDE_PREF_STRING, false) {
        @Override int choice(boolean menu, boolean guide) { return menu ? 1 : guide ? 2 : 0; }
        @Override boolean first(int choice) { return choice == 1; }
        @Override boolean second(int choice) { return choice == 2; }
    },
    /** Off, Always, In full screen. Full screen only counted while the keys were sent (PreferenceConfiguration.sendsSystemKeys). */
    SYSTEM_KEYS(PreferenceConfiguration.CAPTURE_SYSTEM_KEYS_PREF_STRING, R.string.title_checkbox_capture_system_keys,
            R.string.summary_system_keys, R.array.system_keys_names, PreferenceConfiguration.CAPTURE_SYSTEM_KEYS_PREF_STRING, true,
            PreferenceConfiguration.SYSTEM_KEYS_FULLSCREEN_ONLY_PREF_STRING, false) {
        @Override int choice(boolean send, boolean fullScreen) { return !send ? 0 : fullScreen ? 2 : 1; }
        @Override boolean first(int choice) { return choice != 0; }
        @Override boolean second(int choice) { return choice == 2; }
    },
    /** Off, Except mobile data, Any network. Mobile data only counted while roaming was on (NvConnection). */
    ROAMING(PreferenceConfiguration.CLIENT_ROAMING_PREF_STRING, R.string.title_client_roaming, R.string.summary_roaming,
            R.array.roaming_names, PreferenceConfiguration.CLIENT_ROAMING_PREF_STRING, true,
            PreferenceConfiguration.ROAMING_METERED_PREF_STRING, false) {
        @Override int choice(boolean roaming, boolean metered) { return !roaming ? 0 : metered ? 2 : 1; }
        @Override boolean first(int choice) { return choice != 0; }
        @Override boolean second(int choice) { return choice == 2; }
    };

    /** The row's key. */
    final String key;
    final int title, help, names;
    final String firstKey, secondKey;
    final boolean firstDefault, secondDefault;

    SwitchPairChoice(String key, int title, int help, int names, String firstKey, boolean firstDefault,
                     String secondKey, boolean secondDefault) {
        this.key = key;
        this.title = title;
        this.help = help;
        this.names = names;
        this.firstKey = firstKey;
        this.firstDefault = firstDefault;
        this.secondKey = secondKey;
        this.secondDefault = secondDefault;
    }

    /** The choice, as its index in {@link #names}, that the two switches make. */
    abstract int choice(boolean first, boolean second);

    abstract boolean first(int choice);

    abstract boolean second(int choice);

    int read(SharedPreferences prefs) {
        return choice(prefs.getBoolean(firstKey, firstDefault), prefs.getBoolean(secondKey, secondDefault));
    }

    /**
     * How many of the choices the row offers, from the first: all of them, except roaming's Any network on a device
     * without mobile data, unless it is the stored choice (rows about mobile data, SettingRules.hasMobileData).
     */
    int offered(Context context, SharedPreferences prefs) {
        if (this == ROAMING && read(prefs) != 2 && !SettingRules.hasMobileData(context)) return 2;
        return 3;
    }

    /** The choices' indexes in the order the row lists them. */
    int[] displayOrder(int offered) {
        int[] order = new int[offered];
        for (int i = 0; i < offered; i++) order[i] = i;
        return order;
    }

    void save(SharedPreferences.Editor editor, int choice) {
        editor.putBoolean(firstKey, first(choice)).putBoolean(secondKey, second(choice));
    }

    /** The choice a row's key names, or null. */
    static SwitchPairChoice forKey(String key) {
        for (SwitchPairChoice choice : values()) {
            if (choice.key.equals(key)) return choice;
        }
        return null;
    }

    /**
     * Clarity note shown beneath the current choice of {@link #SYSTEM_KEYS} when running below
     * Android 16.1 native {@code CAPTURE_KEYBOARD} support, or while the GitHub-only keyboard
     * accessibility service is active.
     */
    static String systemKeysNote(Context context, int choice) {
        return systemKeysNote(context, choice, PhysicalKeyboardCapture.isNativeCaptureSupported(),
                BuildConfig.KEYBOARD_ACCESSIBILITY, KeyboardAccessibilityService.isEnabled(context));
    }

    static String systemKeysNote(Context context, int choice, boolean nativeCaptureSupported,
                                 boolean keyboardAccessibilitySupported, boolean accessibilityEnabled) {
        if (choice != 0 && keyboardAccessibilitySupported && accessibilityEnabled) {
            return context.getString(R.string.system_keys_accessibility_active);
        }
        if (!nativeCaptureSupported) {
            return context.getString(keyboardAccessibilitySupported
                    ? R.string.system_keys_needs_android_16_1_or_accessibility
                    : R.string.system_keys_needs_android_16_1);
        }
        return null;
    }

    /** Help dialog text for {@link #SYSTEM_KEYS}, including OS-version and accessibility details. */
    static String systemKeysHelpMessage(Context context) {
        return systemKeysHelpMessage(context, PhysicalKeyboardCapture.isNativeCaptureSupported(),
                BuildConfig.KEYBOARD_ACCESSIBILITY);
    }

    static String systemKeysHelpMessage(Context context, boolean nativeCaptureSupported,
                                        boolean keyboardAccessibilitySupported) {
        String base = context.getString(R.string.summary_system_keys);
        if (keyboardAccessibilitySupported) {
            return base + "\n\n" + context.getString(R.string.system_keys_accessibility_help);
        }
        if (!nativeCaptureSupported) {
            return base + "\n\n" + context.getString(R.string.system_keys_needs_android_16_1);
        }
        return base;
    }

    /** Opens the Help dialog for this row; {@link #SYSTEM_KEYS} adds an Accessibility Settings shortcut on GitHub builds. */
    void showHelp(Activity activity) {
        if (this != SYSTEM_KEYS) {
            UiHelper.showDialog(activity, new NavigationDialogBuilder(activity)
                    .setTitle(title)
                    .setMessage(help)
                    .setPositiveButton(android.R.string.ok, null)
                    .create());
            return;
        }
        com.google.android.material.dialog.MaterialAlertDialogBuilder builder = new NavigationDialogBuilder(activity)
                .setTitle(title)
                .setMessage(systemKeysHelpMessage(activity))
                .setPositiveButton(android.R.string.ok, null);
        if (BuildConfig.KEYBOARD_ACCESSIBILITY) {
            builder.setNeutralButton(R.string.system_keys_open_accessibility_settings, (dialog, which) ->
                    openAccessibilitySettings(activity));
        }
        UiHelper.showDialog(activity, builder.create());
    }

    static void openAccessibilitySettings(Activity activity) {
        // Some Android settings apps expose an individual service page, others only the list.
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O) {
            try {
                activity.startActivity(new Intent("android.settings.ACCESSIBILITY_DETAILS_SETTINGS")
                        .putExtra(Intent.EXTRA_COMPONENT_NAME, new android.content.ComponentName(
                                activity, KeyboardAccessibilityService.class).flattenToString()));
                return;
            } catch (ActivityNotFoundException | SecurityException ignored) {
                // Fall back to the public Accessibility screen.
            }
        }
        try {
            activity.startActivity(new Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS));
        } catch (ActivityNotFoundException | SecurityException ignored) {
            // Minimal Android TV or custom ROM builds may omit the Accessibility Settings screen.
        }
    }
}
