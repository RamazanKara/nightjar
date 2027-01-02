/**
 * Which way a controller's rumble takes on this device: Android's own vibrators whenever Android
 * offers any, Nightjar's Bluetooth HID fallback only when Android offers none for a known external
 * Bluetooth controller, or none.
 */
package com.limelight.binding.input;

import android.content.Context;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbManager;
import android.os.Build;
import android.os.Vibrator;
import android.os.VibratorManager;
import android.view.InputDevice;

import com.limelight.binding.input.haptics.BluetoothHidRumbleCompanion;
import com.limelight.binding.input.haptics.BluetoothHidRumbleReports;

public final class PadRumbleRoute {
    public enum Way { ANDROID, BLUETOOTH, BLUETOOTH_NEEDS_PERMISSION, NONE }

    private PadRumbleRoute() {
    }

    /**
     * Chooses the rumble route. When {@code preferBluetooth} is true (Android 14 TVs, where
     * Android's own input-device vibrator path can abort {@code system_server}), a known
     * Bluetooth controller uses the direct Bluetooth HID path even if Android offers a vibrator.
     * Elsewhere, Android's own vibrator is always preferred.
     */
    static Way choose(boolean androidVibrates, boolean bluetoothSupported, boolean permission) {
        return choose(androidVibrates, bluetoothSupported, permission, false);
    }

    static Way choose(boolean androidVibrates, boolean bluetoothSupported, boolean permission, boolean preferBluetooth) {
        if (androidVibrates && !(preferBluetooth && bluetoothSupported)) {
            return Way.ANDROID;
        }
        if (!bluetoothSupported) {
            return Way.NONE;
        }
        return permission ? Way.BLUETOOTH : Way.BLUETOOTH_NEEDS_PERMISSION;
    }

    public static Way of(Context context, InputDevice device) {
        if (device == null) {
            return Way.NONE;
        }
        return choose(
                androidVibrates(device),
                isBluetoothFallbackCandidate(context, device),
                context != null && BluetoothHidRumbleCompanion.hasPermission(context),
                InputRumbleThrottle.isAndroid14Tv(context));
    }

    public static boolean androidVibrates(InputDevice device) {
        if (device == null) {
            return false;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            VibratorManager vm = device.getVibratorManager();
            if (vm != null && vm.getVibratorIds().length > 0) {
                return true;
            }
        }
        @SuppressWarnings("deprecation")
        Vibrator legacy = device.getVibrator();
        return legacy != null && legacy.hasVibrator();
    }

    /**
     * True when {@code device} is a non-virtual, non-USB controller with a known Bluetooth HID
     * command. Does not require {@code BLUETOOTH_CONNECT} or {@code isExternal()} so TVs that omit
     * Bluetooth metadata or external flags before permission is granted still recognize it.
     */
    public static boolean isBluetoothFallbackCandidate(Context context, InputDevice device) {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
                && context != null
                && device != null
                && !device.isVirtual()
                && BluetoothHidRumbleCompanion.isBuildSupported()
                && BluetoothHidRumbleReports.protocolFor(device.getVendorId(), device.getProductId()) != null
                && !onUsb(context, device);
    }

    /** A receiver or controller on USB can share the vendor and product ID of its Bluetooth mode. */
    public static boolean onUsb(Context context, InputDevice device) {
        if (context == null || device == null) {
            return false;
        }
        UsbManager usb = (UsbManager) context.getSystemService(Context.USB_SERVICE);
        if (usb == null) {
            return false;
        }
        try {
            for (UsbDevice each : usb.getDeviceList().values()) {
                if (each.getVendorId() == device.getVendorId()
                        && each.getProductId() == device.getProductId()) {
                    return true;
                }
            }
        } catch (RuntimeException ignored) {
            // Without a USB list, BluetoothHidHost connected-device matching still guards against mis-binding.
        }
        return false;
    }
}
