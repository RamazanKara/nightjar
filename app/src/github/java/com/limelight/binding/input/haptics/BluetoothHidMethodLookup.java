/**
 * GitHub-build lookup for hidden {@code android.bluetooth.BluetoothHidHost} output methods via
 * LSPosed's AndroidHiddenApiBypass (Apache-2.0). Store builds ({@code -PgithubUpdates=false})
 * compile the sibling no-op class in {@code src/store/java} instead so no non-SDK bypass bytecode
 * or dependency enters Google Play artifacts.
 */
package com.limelight.binding.input.haptics;

import com.limelight.LimeLog;

import org.lsposed.hiddenapibypass.HiddenApiBypass;

import java.util.Collections;
import java.util.List;

final class BluetoothHidMethodLookup {
    private BluetoothHidMethodLookup() {
    }

    static boolean isSupported() {
        return true;
    }

    static void prepareBluetoothExemptions() {
        try {
            HiddenApiBypass.addHiddenApiExemptions("Landroid/bluetooth/");
        } catch (Throwable t) {
            LimeLog.warning("BtHidRumble: HiddenApiBypass exemption failed: " + t);
        }
    }

    static List<?> getDeclaredMethods(Class<?> cls) {
        try {
            return HiddenApiBypass.getDeclaredMethods(cls);
        } catch (Throwable t) {
            LimeLog.warning("BtHidRumble: failed to inspect " + cls.getName() + ": " + t);
            return Collections.emptyList();
        }
    }
}
