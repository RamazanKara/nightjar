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
import android.net.Uri;
import android.os.Build;
import android.provider.Settings;

import androidx.annotation.RequiresApi;

import com.limelight.LimeLog;
import com.limelight.binding.input.haptics.BluetoothHidRumbleCompanion;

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
