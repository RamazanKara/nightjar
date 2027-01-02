/**
 * One-time opt-in prompt policy for wired DualSense and Switch Pro controllers when plugged in by
 * USB cable while their direct USB driver switches are off. Turns on the exact existing settings
 * switches when accepted, remembers the answer per controller type, and never switches silently.
 */
package com.limelight.binding.input.driver;

import android.content.Context;
import android.content.SharedPreferences;
import android.hardware.usb.UsbDevice;
import android.preference.PreferenceManager;

import androidx.annotation.Nullable;
import androidx.annotation.VisibleForTesting;

import com.limelight.R;
import com.limelight.binding.usb.UsbAnswers;
import com.limelight.binding.usb.UsbForwarding;
import com.limelight.preferences.PreferenceConfiguration;

public final class UsbControllerPrompts {
    public enum Kind {
        DUALSENSE(
                "asked_dualsense",
                R.string.usb_prompt_dualsense_title,
                R.string.usb_prompt_dualsense_body),
        SWITCH_PRO(
                "asked_switch_pro",
                R.string.usb_prompt_switch_pro_title,
                R.string.usb_prompt_switch_pro_body);

        final String prefKey;
        public final int titleRes;
        public final int bodyRes;

        Kind(String prefKey, int titleRes, int bodyRes) {
            this.prefKey = prefKey;
            this.titleRes = titleRes;
            this.bodyRes = bodyRes;
        }
    }

    private static final String PREFS = "usb_controller_prompts";
    public static final String PREF_DUALSENSE = "checkbox_usb_dualsense";
    public static final String PREF_DUALSENSE_HAPTICS = "checkbox_usb_dualsense_haptics";
    public static final String PREF_SWITCH_PRO = "checkbox_usb_switch_pro";

    private UsbControllerPrompts() {
    }

    private static SharedPreferences prefs(Context context) {
        return context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
    }

    /** Returns the controller prompt kind for a wired DualSense or Switch Pro, or null for any other USB device. */
    @Nullable
    public static Kind kindOf(@Nullable UsbDevice device) {
        if (device == null) {
            return null;
        }
        if (DualSenseController.canClaimDevice(device)) {
            return Kind.DUALSENSE;
        }
        if (SwitchProController.canClaimDevice(device)) {
            return Kind.SWITCH_PRO;
        }
        return null;
    }

    /** Whether the existing Settings switch for {@code kind} is already enabled. */
    public static boolean isEnabled(Context context, Kind kind) {
        SharedPreferences settings = PreferenceManager.getDefaultSharedPreferences(context);
        return switch (kind) {
            case DUALSENSE -> settings.getBoolean(PREF_DUALSENSE, false);
            case SWITCH_PRO -> settings.getBoolean(PREF_SWITCH_PRO, false);
        };
    }

    /** Whether the player has already answered the one-time prompt for {@code kind}. */
    public static boolean hasAnswered(Context context, Kind kind) {
        return prefs(context).getBoolean(kind.prefKey, false);
    }

    /**
     * Whether Nightjar should ask once about {@code device}: matches DualSense or Switch Pro,
     * "Ask about USB devices" is on, its driver switch is still off, not previously answered for
     * this controller type, and not forwarded/reserved for USB/IP forwarding.
     */
    public static boolean shouldAsk(Context context, @Nullable UsbDevice device) {
        if (context == null || device == null) {
            return false;
        }
        Kind kind = kindOf(device);
        if (kind == null) {
            return false;
        }
        if (!UsbAnswers.asks(context) || isEnabled(context, kind) || hasAnswered(context, kind)) {
            return false;
        }
        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(context);
        return !UsbForwarding.isForwardingDevice(device)
                && !UsbForwarding.reservedForAuto(context, device, config);
    }

    /** Turns on the exact existing switches for {@code kind} and remembers the answer. */
    public static void turnOn(Context context, Kind kind) {
        prefs(context).edit().putBoolean(kind.prefKey, true).apply();
        SharedPreferences.Editor editor = PreferenceManager.getDefaultSharedPreferences(context).edit();
        if (kind == Kind.DUALSENSE) {
            editor.putBoolean(PREF_DUALSENSE, true);
            editor.putBoolean(PREF_DUALSENSE_HAPTICS, true);
        } else {
            editor.putBoolean(PREF_SWITCH_PRO, true);
        }
        editor.apply();
        UsbForwarding.syncPersistentPermission(context);
    }

    /** Remembers "Not now" for {@code kind} without changing any Settings switch. */
    public static void notNow(Context context, Kind kind) {
        prefs(context).edit().putBoolean(kind.prefKey, true).apply();
    }

    @VisibleForTesting
    public static void resetForTests(Context context) {
        prefs(context).edit().clear().commit();
    }
}
