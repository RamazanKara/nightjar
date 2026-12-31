package com.limelight.binding.input.driver;

import android.hardware.usb.UsbDevice;

/**
 * How Nightjar treats an 8BitDo receiver that picks its own USB mode. After docking or undocking it
 * leaves the bus and comes back, now as an Xbox pad, now as a Nintendo Switch Pro Controller with
 * Nintendo's IDs, and stays in the mode the other side answers: the Xbox lights command settles it
 * as an Xbox pad, and a Switch pad nobody talks to turns into the next one by itself after about
 * three seconds. Seen on the Ultimate's receiver
 * (<a href="https://jakob.space/blog/sorry-guys-i-have-to-troubleshoot-my-usb-drivers-before-i-can-play.html">jakob.space</a>) and in
 * <a href="https://github.com/paroj/xpad/issues/274">xpad issue 274</a>. As a Switch pad its
 * triggers only know pressed and released.
 *
 * <p>Used on the USB service's main thread only.
 */
final class EightBitDoReceiver {
    private static final int VENDOR = 0x2dc8;
    /** The receiver is back about two seconds after it left. */
    static final long RETURNS_WITHIN_MS = 5000;
    /** How long a Switch pad that was a receiver just now is left alone. */
    static final long QUIET_MS = 6000;
    /** A receiver that comes back as a Switch pad every time is used as one. */
    private static final int QUIET_TRIES = 2;
    private static final long TRIES_WITHIN_MS = 60_000;
    /** Before this Android may still be giving the pad to its own driver. */
    static final long ANDROID_FIRST_MS = 200;

    private String goneFrom;
    private long goneMs;
    private long firstTryMs;
    private int tries;
    private String quietDevice;
    private long quietUntilMs;

    /** An 8BitDo pad or receiver in Xbox mode. */
    static boolean isXboxMode(UsbDevice device) {
        return device.getVendorId() == VENDOR && Xbox360Controller.canClaimDevice(device);
    }

    void detached(UsbDevice device, long nowMs) {
        if (device.getVendorId() == VENDOR) {
            goneFrom = bus(device);
            goneMs = nowMs;
        }
    }

    /**
     * Whether {@code device} is a Switch pad on the bus an 8BitDo device left a moment ago. A Nintendo
     * Pro Controller has no such device before it, so it never waits.
     */
    boolean attached(UsbDevice device, long nowMs) {
        if (goneFrom == null || !SwitchProController.canClaimDevice(device)) return false;
        boolean returned = goneFrom.equals(bus(device)) && nowMs - goneMs <= RETURNS_WITHIN_MS;
        goneFrom = null;
        if (!returned) return false;
        if (tries == 0 || nowMs - firstTryMs > TRIES_WITHIN_MS) {
            firstTryMs = nowMs;
            tries = 0;
        }
        if (tries == QUIET_TRIES) return false;
        tries++;
        quietDevice = device.getDeviceName();
        quietUntilMs = nowMs + QUIET_MS;
        return true;
    }

    /** How long {@code device} is still to be left alone. */
    long quietMs(UsbDevice device, long nowMs) {
        return quietDevice != null && quietDevice.equals(device.getDeviceName())
                ? Math.max(0, quietUntilMs - nowMs) : 0;
    }

    /** {@code /dev/bus/usb/001/030} without the number the device gets anew each time. */
    private static String bus(UsbDevice device) {
        String name = device.getDeviceName();
        return name == null ? "" : name.substring(0, name.lastIndexOf('/') + 1);
    }
}
