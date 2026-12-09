/**
 * Output-only USB vendor HID rumble sink for the GameSir G8+ MFi controller in Android mode
 * (USB VID {@code 0x3537}, PID {@code 0x0112}, vendor HID usage page {@code 0xFF7A}).
 */
package com.limelight.binding.input.haptics;

import android.hardware.usb.UsbConstants;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbDeviceConnection;
import android.hardware.usb.UsbEndpoint;
import android.hardware.usb.UsbInterface;
import android.hardware.usb.UsbManager;

import com.limelight.LimeLog;

import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

/**
 * Output-only USB rumble sink for GameSir G8+ MFi in Android HID mode ({@code 3537:0112}).
 *
 * <p>Probes HID report descriptors via unclaimed {@code GET_DESCRIPTOR} first; when Linux/Android
 * usbfs returns {@code <= 0} (such as {@code EBUSY}) while {@code usbhid} owns an interface,
 * claims only HID interfaces carrying an Interrupt OUT endpoint (never an IN-only gamepad input
 * interface) to verify Usage Page {@code 0xFF7A} without Generic Desktop ({@code 0x01}), releasing
 * any non-matching interface. Drives 64-byte rumble output reports ({@code report[0] = 0x04}) on
 * a coalescing daemon thread with a 1000 ms keepalive while sustained rumble is active.
 */
public final class GameSirHidRumbleSink implements UsbRumbleSink {
    public static final int VENDOR_ID = 0x3537;
    public static final int PRODUCT_ID = 0x0112;
    public static final int VENDOR_USAGE_PAGE = 0xFF7A;
    static final int GENERIC_DESKTOP_USAGE_PAGE = 0x01;
    static final int REPORT_SIZE = 64;
    static final byte REPORT_ID_RUMBLE = 0x04;

    private static final int DESCRIPTOR_BUFFER_BYTES = 1024;
    private static final int DESCRIPTOR_TIMEOUT_MS = 500;
    private static final int TRANSFER_TIMEOUT_MS = 200;
    private static final long KEEPALIVE_INTERVAL_NS = TimeUnit.MILLISECONDS.toNanos(1000L);

    private final UsbDeviceConnection connection;
    private final UsbInterface vendorInterface;
    private final UsbEndpoint outEndpoint;
    private final Object lock = new Object();
    private final CountDownLatch shutdownLatch = new CountDownLatch(1);
    private final Thread worker;

    private short pendingLow;
    private short pendingHigh;
    private boolean dirty;
    private boolean hasEverQueued;
    private boolean motorsActive;

    private volatile boolean operational = true;
    private volatile boolean stopped;
    private volatile Runnable failureListener;

    private GameSirHidRumbleSink(
            UsbDeviceConnection connection,
            UsbInterface vendorInterface,
            UsbEndpoint outEndpoint) {
        this.connection = connection;
        this.vendorInterface = vendorInterface;
        this.outEndpoint = outEndpoint;
        this.worker = new Thread(this::runOutput, "GameSir HID rumble");
        this.worker.setDaemon(true);
        this.worker.start();
    }

    /** Returns true if {@code vendorId}:{@code productId} is a supported GameSir HID rumble controller. */
    public static boolean matchesIds(int vendorId, int productId) {
        return vendorId == VENDOR_ID && productId == PRODUCT_ID;
    }

    /** Returns true if {@code device} is a GameSir G8+ MFi in Android mode ({@code 3537:0112}). */
    public static boolean matches(UsbDevice device) {
        return device != null && matchesIds(device.getVendorId(), device.getProductId());
    }

    /**
     * Parses a USB HID Report Descriptor and reports whether it declares a Global Usage Page
     * item equal to {@code targetUsagePage}. Properly walks short items (0/1/2/4-byte payloads)
     * and skips long items ({@code 0xFE}) so payload bytes cannot false-match.
     */
    public static boolean hasUsagePage(byte[] descriptor, int targetUsagePage) {
        return descriptor != null && hasUsagePage(descriptor, descriptor.length, targetUsagePage);
    }

    static boolean hasUsagePage(byte[] descriptor, int length, int targetUsagePage) {
        if (descriptor == null || length <= 0) {
            return false;
        }
        int limit = Math.min(length, descriptor.length);
        int i = 0;
        while (i < limit) {
            int prefix = descriptor[i] & 0xFF;
            if (prefix == 0xFE) {
                // HID 1.11 Long Item: [0xFE, bDataSize, bLongItemTag, data...]
                if (i + 2 >= limit) {
                    break;
                }
                int dataSize = descriptor[i + 1] & 0xFF;
                int next = i + 3 + dataSize;
                if (next > limit) {
                    break;
                }
                i = next;
                continue;
            }
            int sizeCode = prefix & 0x03;
            int dataSize = (sizeCode == 3) ? 4 : sizeCode;
            int itemType = (prefix >>> 2) & 0x03;
            int itemTag = (prefix >>> 4) & 0x0F;
            if (i + 1 + dataSize > limit) {
                break;
            }
            // Global (type == 1) Usage Page (tag == 0)
            if (itemType == 1 && itemTag == 0) {
                int value = 0;
                for (int b = 0; b < dataSize; b++) {
                    value |= (descriptor[i + 1 + b] & 0xFF) << (b * 8);
                }
                if (value == targetUsagePage) {
                    return true;
                }
            }
            i += 1 + dataSize;
        }
        return false;
    }

    /**
     * Returns true only for a pure vendor HID descriptor carrying {@link #VENDOR_USAGE_PAGE}
     * without Generic Desktop ({@code 0x01}), ensuring we never claim the gamepad input interface.
     */
    static boolean isVendorRumbleDescriptor(byte[] descriptor, int length) {
        return hasUsagePage(descriptor, length, VENDOR_USAGE_PAGE)
                && !hasUsagePage(descriptor, length, GENERIC_DESKTOP_USAGE_PAGE);
    }

    /**
     * Builds the 64-byte GameSir vendor HID rumble output report for unsigned 16-bit motor levels.
     */
    public static byte[] buildRumbleReport(short lowFreqMotor, short highFreqMotor) {
        int left = (lowFreqMotor >>> 8) & 0xFF;
        int right = (highFreqMotor >>> 8) & 0xFF;
        byte[] report = new byte[REPORT_SIZE];
        report[0] = REPORT_ID_RUMBLE;
        report[1] = (byte) left;
        report[2] = left == 0 ? 0 : (byte) 0xFF;
        report[3] = (byte) right;
        report[4] = right == 0 ? 0 : (byte) 0xFF;
        return report;
    }

    private static final class ProbedInterface {
        final UsbInterface iface;
        final boolean alreadyClaimed;

        ProbedInterface(UsbInterface iface, boolean alreadyClaimed) {
            this.iface = iface;
            this.alreadyClaimed = alreadyClaimed;
        }
    }

    /**
     * Opens an output-only GameSir vendor HID rumble sink without claiming the gamepad interface.
     * Returns {@code null} if permission is missing, the vendor {@code 0xFF7A} HID interface is
     * absent, or claiming the interface fails.
     */
    public static GameSirHidRumbleSink open(UsbManager usbManager, UsbDevice device) {
        if (usbManager == null || !matches(device)) {
            return null;
        }
        if (!usbManager.hasPermission(device)) {
            return null;
        }
        UsbDeviceConnection conn = usbManager.openDevice(device);
        if (conn == null) {
            LimeLog.warning("GameSir HID rumble: openDevice returned null");
            return null;
        }
        ProbedInterface probed = findVendorInterface(device, conn);
        if (probed == null) {
            conn.close();
            return null;
        }
        UsbInterface vendorIface = probed.iface;
        if (!probed.alreadyClaimed && !conn.claimInterface(vendorIface, true)) {
            LimeLog.warning("GameSir HID rumble: claimInterface(" + vendorIface.getId() + ") failed");
            conn.close();
            return null;
        }
        UsbEndpoint outEndpoint = findInterruptOutEndpoint(vendorIface);
        LimeLog.info("GameSir HID rumble companion ready on interface " + vendorIface.getId()
                + (outEndpoint != null ? " (interrupt OUT)" : " (HID SET_REPORT fallback)"));
        return new GameSirHidRumbleSink(conn, vendorIface, outEndpoint);
    }

    private static ProbedInterface findVendorInterface(UsbDevice device, UsbDeviceConnection conn) {
        byte[] descBuf = new byte[DESCRIPTOR_BUFFER_BYTES];
        List<UsbInterface> pass2Candidates = null;
        StringBuilder probeDiagnostics = null;
        boolean multiInterface = device.getInterfaceCount() > 1;

        // Pass 1: Non-destructive probe via unclaimed GET_DESCRIPTOR, preserving existing behavior
        // when the kernel allows unclaimed reads (including vendor interfaces without Interrupt OUT).
        for (int i = 0; i < device.getInterfaceCount(); i++) {
            UsbInterface iface = device.getInterface(i);
            if (!isHidAltZero(iface)) {
                continue;
            }
            int len;
            try {
                len = conn.controlTransfer(
                        0x81, 0x06, 0x2200, iface.getId(), descBuf, descBuf.length, DESCRIPTOR_TIMEOUT_MS);
            } catch (RuntimeException e) {
                probeDiagnostics = appendDiagnostic(probeDiagnostics,
                        "iface " + iface.getId() + " unclaimed GET_DESCRIPTOR threw: " + e.getMessage());
                continue;
            }
            if (len > 0) {
                if (isVendorRumbleDescriptor(descBuf, len)) {
                    return new ProbedInterface(iface, false);
                }
                continue;
            }
            probeDiagnostics = appendDiagnostic(probeDiagnostics,
                    "iface " + iface.getId() + " unclaimed GET_DESCRIPTOR=" + len);
            // Only non-primary HID interfaces carrying an Interrupt OUT endpoint may be claimed in
            // Pass 2. Never claim interface 0 on multi-interface devices (even if it carries an
            // Interrupt OUT endpoint) or any IN-only HID interface, because Android's
            // releaseInterface() does not reattach kernel usbhid to the gamepad input interface.
            if (findInterruptOutEndpoint(iface) != null && !(multiInterface && iface.getId() == 0)) {
                if (pass2Candidates == null) {
                    pass2Candidates = new ArrayList<>();
                }
                pass2Candidates.add(iface);
            }
        }

        // Pass 2: On Linux/Android usbfs kernels that return <= 0 (EBUSY) on unclaimed
        // GET_DESCRIPTOR while kernel usbhid owns the interface, claim only OUT-bearing candidates
        // whose Pass 1 read failed, verify the 0xFF7A descriptor, and release any non-match.
        if (pass2Candidates != null) {
            for (UsbInterface iface : pass2Candidates) {
                if (multiInterface && iface.getId() == 0) {
                    continue;
                }
                boolean claimed;
                try {
                    claimed = conn.claimInterface(iface, true);
                } catch (RuntimeException e) {
                    probeDiagnostics = appendDiagnostic(probeDiagnostics,
                            "iface " + iface.getId() + " claimInterface threw: " + e.getMessage());
                    continue;
                }
                if (!claimed) {
                    probeDiagnostics = appendDiagnostic(probeDiagnostics,
                            "iface " + iface.getId() + " claimInterface=false");
                    continue;
                }
                int len;
                try {
                    len = conn.controlTransfer(
                            0x81, 0x06, 0x2200, iface.getId(), descBuf, descBuf.length, DESCRIPTOR_TIMEOUT_MS);
                } catch (RuntimeException e) {
                    probeDiagnostics = appendDiagnostic(probeDiagnostics,
                            "iface " + iface.getId() + " claimed GET_DESCRIPTOR threw: " + e.getMessage());
                    releaseInterfaceQuietly(conn, iface);
                    continue;
                }
                if (len > 0 && isVendorRumbleDescriptor(descBuf, len)) {
                    return new ProbedInterface(iface, true);
                }
                if (len <= 0) {
                    probeDiagnostics = appendDiagnostic(probeDiagnostics,
                            "iface " + iface.getId() + " claimed GET_DESCRIPTOR=" + len);
                }
                releaseInterfaceQuietly(conn, iface);
            }
        }

        if (probeDiagnostics != null) {
            LimeLog.warning("GameSir HID rumble: vendor HID interface (0xFF7A) not found ("
                    + probeDiagnostics + ")");
        } else {
            LimeLog.warning("GameSir HID rumble: vendor HID interface (0xFF7A) not found");
        }
        return null;
    }

    private static boolean isHidAltZero(UsbInterface iface) {
        return iface != null
                && iface.getInterfaceClass() == UsbConstants.USB_CLASS_HID
                && iface.getAlternateSetting() == 0;
    }

    private static StringBuilder appendDiagnostic(StringBuilder sb, String entry) {
        if (sb == null) {
            sb = new StringBuilder();
        } else {
            sb.append("; ");
        }
        sb.append(entry);
        return sb;
    }

    private static UsbEndpoint findInterruptOutEndpoint(UsbInterface iface) {
        for (int i = 0; i < iface.getEndpointCount(); i++) {
            UsbEndpoint ep = iface.getEndpoint(i);
            if (ep != null
                    && ep.getType() == UsbConstants.USB_ENDPOINT_XFER_INT
                    && ep.getDirection() == UsbConstants.USB_DIR_OUT) {
                return ep;
            }
        }
        return null;
    }

    private static boolean hasNonZeroOutput(short lowFreqMotor, short highFreqMotor) {
        return ((lowFreqMotor >>> 8) & 0xFF) != 0 || ((highFreqMotor >>> 8) & 0xFF) != 0;
    }

    /** Returns true while the companion sink is open and its USB transport has not failed. */
    public boolean isOperational() {
        return operational && !stopped;
    }

    /** Registers a callback invoked if USB output fails unexpectedly while running. */
    public void setOnFailure(Runnable listener) {
        this.failureListener = listener;
        if (!operational && !stopped && listener != null) {
            listener.run();
        }
    }

    @Override
    public void rumble(short lowFreqMotor, short highFreqMotor) {
        if (!operational || stopped) {
            return;
        }
        synchronized (lock) {
            if (!operational || stopped) {
                return;
            }
            boolean changed = !hasEverQueued
                    || pendingLow != lowFreqMotor
                    || pendingHigh != highFreqMotor;
            pendingLow = lowFreqMotor;
            pendingHigh = highFreqMotor;
            hasEverQueued = true;
            if (changed || (lowFreqMotor == 0 && highFreqMotor == 0 && motorsActive)) {
                dirty = true;
                lock.notifyAll();
            }
        }
    }

    private void runOutput() {
        boolean failed = false;
        boolean activeNonZero = false;
        short activeLow = 0;
        short activeHigh = 0;
        long lastSendNs = 0L;
        try {
            while (!stopped) {
                short sendLow;
                short sendHigh;
                synchronized (lock) {
                    while (!stopped && !dirty) {
                        if (activeNonZero) {
                            long elapsedNs = System.nanoTime() - lastSendNs;
                            long remainingNs = KEEPALIVE_INTERVAL_NS - elapsedNs;
                            if (remainingNs <= 0L) {
                                break;
                            }
                            long waitMs = (remainingNs + 999_999L) / 1_000_000L;
                            try {
                                lock.wait(waitMs);
                            } catch (InterruptedException e) {
                                break;
                            }
                        } else {
                            try {
                                lock.wait();
                            } catch (InterruptedException e) {
                                break;
                            }
                        }
                    }
                    if (stopped) {
                        break;
                    }
                    if (dirty) {
                        sendLow = pendingLow;
                        sendHigh = pendingHigh;
                        dirty = false;
                    } else if (activeNonZero && (System.nanoTime() - lastSendNs) >= KEEPALIVE_INTERVAL_NS) {
                        sendLow = activeLow;
                        sendHigh = activeHigh;
                    } else {
                        continue;
                    }
                }

                byte[] report = buildRumbleReport(sendLow, sendHigh);
                if (!sendReport(report)) {
                    operational = false;
                    failed = true;
                    break;
                }
                lastSendNs = System.nanoTime();
                boolean nowNonZero = hasNonZeroOutput(sendLow, sendHigh);
                synchronized (lock) {
                    activeLow = sendLow;
                    activeHigh = sendHigh;
                    activeNonZero = nowNonZero;
                    motorsActive = nowNonZero;
                }
            }
        } finally {
            // Clear interrupt status from stop()/stopAsync() so the clean motor-off report sends.
            Thread.interrupted();
            if (!failed) {
                sendReport(buildRumbleReport((short) 0, (short) 0));
            }
            operational = false;
            releaseQuietly(connection, vendorInterface);
            shutdownLatch.countDown();
            if (failed && !stopped) {
                Runnable onFail = failureListener;
                if (onFail != null) {
                    onFail.run();
                }
            }
        }
    }

    private boolean sendReport(byte[] report) {
        int sent;
        try {
            if (outEndpoint != null) {
                sent = connection.bulkTransfer(outEndpoint, report, report.length, TRANSFER_TIMEOUT_MS);
            } else {
                sent = connection.controlTransfer(
                        0x21, 0x09, 0x0204, vendorInterface.getId(), report, report.length, TRANSFER_TIMEOUT_MS);
            }
        } catch (RuntimeException e) {
            LimeLog.warning("GameSir HID rumble transfer threw: " + e.getMessage());
            return false;
        }
        if (sent != report.length) {
            LimeLog.warning("GameSir HID rumble transfer failed (sent=" + sent + ")");
            return false;
        }
        return true;
    }

    private static void releaseInterfaceQuietly(UsbDeviceConnection conn, UsbInterface iface) {
        try {
            conn.releaseInterface(iface);
        } catch (RuntimeException ignored) {
        }
    }

    private static void releaseQuietly(UsbDeviceConnection conn, UsbInterface iface) {
        releaseInterfaceQuietly(conn, iface);
        try {
            conn.close();
        } catch (RuntimeException ignored) {
        }
    }

    /** Signals the output worker to stop and release the vendor interface without blocking. */
    public void stopAsync() {
        synchronized (lock) {
            if (stopped) {
                return;
            }
            stopped = true;
            operational = false;
            dirty = false;
            lock.notifyAll();
        }
        worker.interrupt();
    }

    /** Waits boundedly off the worker thread for vendor interface release and connection close. */
    public boolean awaitShutdown(long timeoutMs) {
        if (Thread.currentThread() == worker) {
            return shutdownLatch.getCount() == 0;
        }
        try {
            return shutdownLatch.await(Math.max(0L, timeoutMs), TimeUnit.MILLISECONDS);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            return shutdownLatch.getCount() == 0;
        }
    }

    @Override
    public void stop() {
        stopAsync();
        awaitShutdown(300L);
    }
}
