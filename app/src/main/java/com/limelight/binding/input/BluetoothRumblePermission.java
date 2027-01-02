/**
 * Android's permission for nearby devices where a controller's rumble needs it ({@link PadRumbleRoute}):
 * whether Nightjar may still ask by itself (once in a stream, once in Controller test), whether Android
 * answered without showing a dialog (as some TVs do), and opening the app's settings page.
 */
package com.limelight.binding.input;

import android.Manifest;
import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.provider.Settings;
import android.view.InputDevice;

import androidx.annotation.RequiresApi;
import androidx.core.content.ContextCompat;

import com.limelight.LimeLog;
import com.limelight.binding.input.driver.SteamControllerBleManager;
import com.limelight.binding.input.haptics.BluetoothHidRumbleCompanion;
import com.limelight.preferences.PreferenceConfiguration;

public final class BluetoothRumblePermission {
    private static final String PREFS = "BluetoothRumble";
    private static final String ANSWERED = "answered";
    private static final String TEST_ASKED = "test_asked";
    private static final String REFUSED = "refused";
    private static final String NO_DIALOG = "no_dialog";

    private BluetoothRumblePermission() {
    }

    private static SharedPreferences prefs(Context context) {
        return context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
    }

    /** Whether Android's Nearby devices permission is already granted (or not needed below Android 12). */
    public static boolean hasBluetoothConnect(Context context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) {
            return true;
        }
        return context != null
                && ContextCompat.checkSelfPermission(context, Manifest.permission.BLUETOOTH_CONNECT)
                == PackageManager.PERMISSION_GRANTED;
    }

    /** Whether a stream may put its question: not once answered, refused, or silently denied. */
    public static boolean mayAsk(Context context) {
        if (!BluetoothHidRumbleCompanion.isBuildSupported() || BluetoothHidRumbleCompanion.hasPermission(context)) {
            return false;
        }
        SharedPreferences p = prefs(context);
        return !p.getBoolean(ANSWERED, false)
                && !p.getBoolean(REFUSED, false)
                && !p.getBoolean(NO_DIALOG, false);
    }

    /** Whether Nightjar may automatically show the Nearby devices card for any Bluetooth controller. */
    public static boolean mayAskForController(Context context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S || hasBluetoothConnect(context)) {
            return false;
        }
        SharedPreferences p = prefs(context);
        return !p.getBoolean(ANSWERED, false)
                && !p.getBoolean(REFUSED, false)
                && !p.getBoolean(NO_DIALOG, false);
    }

    /** Whether any connected Bluetooth controller currently needs Nearby devices for full use or vibration. */
    public static boolean needsPermission(Context context) {
        // Every screen asks when it comes up. Reading the preferences also tidies them, so only for a
        // controller that could need the permission.
        if (!needsPermission(context, true, false)) {
            return false;
        }
        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(context);
        return needsPermission(context, config.sendControllers, config.disableRumble);
    }

    /** Whether any connected Bluetooth controller currently needs Nearby devices under the given stream preferences. */
    public static boolean needsPermission(Context context, boolean sendControllers, boolean disableRumble) {
        if (context == null || !sendControllers || Build.VERSION.SDK_INT < Build.VERSION_CODES.S
                || hasBluetoothConnect(context)) {
            return false;
        }
        if (SteamControllerBleManager.hasConnectedSteamControllerInputDevice()) {
            return true;
        }
        return needsRumblePermission(context, true, disableRumble);
    }

    /** Whether any connected Bluetooth controller currently needs Nearby devices for direct vibration. */
    public static boolean needsRumblePermission(Context context) {
        if (!needsRumblePermission(context, true, false)) {
            return false;
        }
        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(context);
        return needsRumblePermission(context, config.sendControllers, config.disableRumble);
    }

    /** Whether any connected Bluetooth controller needs Nearby devices for direct vibration under the given stream preferences. */
    public static boolean needsRumblePermission(Context context, boolean sendControllers, boolean disableRumble) {
        if (context == null || !sendControllers || disableRumble
                || Build.VERSION.SDK_INT < Build.VERSION_CODES.S
                || hasBluetoothConnect(context)
                || !BluetoothHidRumbleCompanion.isBuildSupported()) {
            return false;
        }
        int[] ids = InputDevice.getDeviceIds();
        if (ids == null) {
            return false;
        }
        for (int id : ids) {
            InputDevice device = InputDevice.getDevice(id);
            // By what it is first: asking Android for a device's motors takes a call to the system, on every screen.
            if (PadRumbleRoute.isBluetoothFallbackCandidate(context, device)
                    && PadRumbleRoute.of(context, device) == PadRumbleRoute.Way.BLUETOOTH_NEEDS_PERMISSION) {
                return true;
            }
        }
        return false;
    }

    /** Whether Controller test may ask once by itself on opening. */
    public static boolean mayAskInTest(Context context) {
        if (!BluetoothHidRumbleCompanion.isBuildSupported() || BluetoothHidRumbleCompanion.hasPermission(context)) {
            return false;
        }
        SharedPreferences p = prefs(context);
        return !p.getBoolean(TEST_ASKED, false)
                && !p.getBoolean(REFUSED, false)
                && !p.getBoolean(NO_DIALOG, false);
    }

    /** Controller test has asked by itself; it won't ask automatically again. */
    public static void askedInTest(Context context) {
        prefs(context).edit().putBoolean(TEST_ASKED, true).apply();
    }

    /** The stream's question has its answer; it doesn't come again by itself. */
    public static void answered(Context context) {
        prefs(context).edit().putBoolean(ANSWERED, true).apply();
    }

    @RequiresApi(Build.VERSION_CODES.S)
    public static void request(Activity activity, int requestCode) {
        answered(activity);
        activity.requestPermissions(new String[] {Manifest.permission.BLUETOOTH_CONNECT}, requestCode);
    }

    /** Requests Nearby devices without marking the card answered before Android's result arrives. */
    @RequiresApi(Build.VERSION_CODES.S)
    public static void requestWithoutMarkingAnswered(Activity activity, int requestCode) {
        activity.requestPermissions(new String[] {Manifest.permission.BLUETOOTH_CONNECT}, requestCode);
    }

    /** Android's own question was refused. After a second no Android stops showing it. */
    public static void refused(Context context) {
        prefs(context).edit().putBoolean(REFUSED, true).apply();
    }

    /** Android returned denied without having shown a permission dialog (common on some Android TVs). */
    public static void deniedWithoutPrompt(Context context) {
        prefs(context).edit()
                .putBoolean(ANSWERED, true)
                .putBoolean(TEST_ASKED, true)
                .putBoolean(REFUSED, true)
                .putBoolean(NO_DIALOG, true)
                .apply();
    }

    /** True when Android previously answered denied without showing a permission dialog. */
    public static boolean wasDeniedWithoutPrompt(Context context) {
        return prefs(context).getBoolean(NO_DIALOG, false);
    }

    /** Permission is now granted (via prompt or Android Settings): clear refusal markers. */
    public static void granted(Context context) {
        prefs(context).edit()
                .putBoolean(REFUSED, false)
                .putBoolean(NO_DIALOG, false)
                .apply();
    }

    /** Opens Android's app details page for Nightjar where Nearby devices can be enabled. */
    public static void openAppSettings(Activity activity) {
        try {
            activity.startActivity(new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                    Uri.fromParts("package", activity.getPackageName(), null)));
        } catch (RuntimeException e) {
            LimeLog.warning("Android's settings for Nightjar can't be opened: " + e.getMessage());
        }
    }

    /**
     * From Controller test: asks via Android's prompt, or opens Nightjar's settings page when Android
     * no longer shows the prompt. Returns true if {@code requestPermissions} was called, false if
     * Android settings were opened instead.
     */
    @RequiresApi(Build.VERSION_CODES.S)
    public static boolean requestAgain(Activity activity, int requestCode) {
        if (!wasDeniedWithoutPrompt(activity)
                && (!prefs(activity).getBoolean(REFUSED, false)
                || activity.shouldShowRequestPermissionRationale(Manifest.permission.BLUETOOTH_CONNECT))) {
            request(activity, requestCode);
            return true;
        }
        openAppSettings(activity);
        return false;
    }
}
