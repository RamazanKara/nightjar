/**
 * Store-build no-op implementation of {@link BluetoothHidMethodLookup}. Google Play builds
 * ({@code -PgithubUpdates=false}) omit {@code org.lsposed.hiddenapibypass} and never call hidden
 * Bluetooth HID host methods.
 */
package com.limelight.binding.input.haptics;

import android.view.InputDevice;

import java.util.Collections;
import java.util.List;

public final class BluetoothHidMethodLookup {
    private BluetoothHidMethodLookup() {
    }

    public static boolean isSupported() {
        return false;
    }

    static void prepareBluetoothExemptions() {
    }

    static List<?> getDeclaredMethods(Class<?> cls) {
        return Collections.emptyList();
    }

    public static String getBluetoothAddress(InputDevice device) {
        return null;
    }
}
