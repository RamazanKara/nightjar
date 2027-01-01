package com.limelight.binding.input.driver;

import android.hardware.usb.UsbDevice;
import android.util.Pair;

import com.limelight.utils.ProblemReport;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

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
 * <p>Android names no port and gives a device a new number each time, so with several receivers
 * each one that comes back takes the place of one that left the same bus.
 *
 * <p>Times are {@code elapsedRealtime()}, which goes on while Android sleeps. Used on the USB
 * service's main thread only.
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

    private static final class Receiver {
        String bus;
        long goneMs, firstTryMs, quietUntilMs;
        int tries;
    }

    /** By device name, once they came back. */
    private final Map<String, Receiver> here = new HashMap<>();
    private final List<Receiver> gone = new ArrayList<>();

    // A 310b can also be a normal Android gamepad. Learn only from a brief Xbox visit without
    // one. Keep that evidence across service restarts, for this process only. The bus and USB
    // product string can distinguish models without permission to read a serial number.
    private static final long SHORT_STAY_MS = 1500;
    private static final Set<Pair<String, String>> shortStays = new HashSet<>();
    private final Map<String, Long> waitingForGamepad = new HashMap<>();

    static boolean shouldAskEarly(UsbDevice device) {
        return isComposite310b(device) && shortStays.contains(Pair.create(bus(device), device.getProductName()));
    }

    void stopWaiting(UsbDevice device) {
        waitingForGamepad.remove(device.getDeviceName());
    }

    /** An 8BitDo pad or receiver in Xbox mode. */
    static boolean isXboxMode(UsbDevice device) {
        return device.getVendorId() == VENDOR && Xbox360Controller.canClaimDevice(device);
    }

    /** The composite Xbox mode that left the Shield after 1.07 s. The product ID alone is shared. */
    static boolean isComposite310b(UsbDevice device) {
        return device.getProductId() == 0x310b && isXboxMode(device) && AbstractXboxController.hasSeparateHid(device);
    }

    static void record(UsbDevice device, String step) {
        if (isComposite310b(device)) ProblemReport.recordUsbStep("2dc8:310b " + step);
    }

    void detached(UsbDevice device, long nowMs) {
        Long arrived = waitingForGamepad.remove(device.getDeviceName());
        if (arrived != null && nowMs - arrived <= SHORT_STAY_MS && !UsbDriverService.isRecognizedInputDevice(device)) {
            shortStays.add(Pair.create(bus(device), device.getProductName()));
            record(device, "short stay without an Android gamepad, ask early next time");
        }
        Receiver receiver = here.remove(device.getDeviceName());
        if (receiver == null) {
            if (device.getVendorId() != VENDOR) return;
            receiver = new Receiver();
        }
        receiver.bus = bus(device);
        receiver.goneMs = nowMs;
        gone.add(receiver);
    }

    /**
     * Whether {@code device} is a Switch pad on the bus an 8BitDo device left a moment ago, and is to be
     * left alone first. A Nintendo Pro Controller has no such device before it, so it never waits.
     */
    boolean attached(UsbDevice device, long nowMs) {
        if (isComposite310b(device)) waitingForGamepad.put(device.getDeviceName(), nowMs);
        gone.removeIf(receiver -> nowMs - receiver.goneMs > RETURNS_WITHIN_MS);
        boolean asSwitch = SwitchProController.canClaimDevice(device);
        if (!asSwitch && device.getVendorId() != VENDOR) return false;
        String bus = bus(device);
        int place = 0;
        while (place < gone.size() && !gone.get(place).bus.equals(bus)) place++;
        if (place == gone.size()) return false;
        Receiver receiver = gone.remove(place);
        here.put(device.getDeviceName(), receiver);
        if (!asSwitch) return false;
        if (receiver.tries == 0 || nowMs - receiver.firstTryMs > TRIES_WITHIN_MS) {
            receiver.firstTryMs = nowMs;
            receiver.tries = 0;
        }
        if (receiver.tries == QUIET_TRIES) return false;
        receiver.tries++;
        receiver.quietUntilMs = nowMs + QUIET_MS;
        return true;
    }

    /** How long {@code device} is still to be left alone. */
    long quietMs(UsbDevice device, long nowMs) {
        Receiver receiver = here.get(device.getDeviceName());
        return receiver == null ? 0 : Math.max(0, receiver.quietUntilMs - nowMs);
    }

    /** {@code /dev/bus/usb/001/030} without the number the device gets anew each time. */
    private static String bus(UsbDevice device) {
        String name = device.getDeviceName();
        return name == null ? "" : name.substring(0, name.lastIndexOf('/') + 1);
    }
}
