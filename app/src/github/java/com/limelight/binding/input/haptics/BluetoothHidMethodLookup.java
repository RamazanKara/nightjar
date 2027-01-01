/**
 * GitHub-build lookup for hidden {@code android.bluetooth.BluetoothHidHost} output methods and
 * {@code InputDevice.getBluetoothAddress()} via LSPosed's AndroidHiddenApiBypass (Apache-2.0).
 * Store builds ({@code -PgithubUpdates=false}) compile the sibling no-op class in
 * {@code src/store/java} instead so no non-SDK bypass bytecode or dependency enters Google Play
 * artifacts.
 */
package com.limelight.binding.input.haptics;

import android.os.Build;
import android.view.InputDevice;

import com.limelight.LimeLog;

import org.lsposed.hiddenapibypass.HiddenApiBypass;

import java.lang.reflect.Method;
import java.util.Collections;
import java.util.List;

public final class BluetoothHidMethodLookup {
    private BluetoothHidMethodLookup() {
    }

    public static boolean isSupported() {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.S;
    }

    static void prepareBluetoothExemptions() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) {
            return;
        }
        try {
            HiddenApiBypass.addHiddenApiExemptions("Landroid/bluetooth/");
        } catch (Throwable t) {
            LimeLog.warning("BtHidRumble: HiddenApiBypass exemption failed: " + t);
        }
    }

    static List<?> getDeclaredMethods(Class<?> cls) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) {
            return Collections.emptyList();
        }
        try {
            return HiddenApiBypass.getDeclaredMethods(cls);
        } catch (Throwable t) {
            LimeLog.warning("BtHidRumble: failed to inspect " + cls.getName() + ": " + t);
            return Collections.emptyList();
        }
    }

    /** Returns the controller's Bluetooth MAC address when Android exposes it (API 34+), or null. */
    public static String getBluetoothAddress(InputDevice device) {
        if (device == null || Build.VERSION.SDK_INT < Build.VERSION_CODES.P) {
            return null;
        }
        try {
            Method getter = HiddenApiBypass.getDeclaredMethod(InputDevice.class, "getBluetoothAddress");
            if (getter == null) {
                return null;
            }
            Object result = getter.invoke(device);
            return result instanceof String ? (String) result : null;
        } catch (Throwable ignored) {
            return null;
        }
    }
}
