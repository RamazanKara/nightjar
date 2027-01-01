package com.limelight.binding.input.driver;

import android.hardware.usb.UsbConstants;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbDeviceConnection;
import android.hardware.usb.UsbEndpoint;
import android.hardware.usb.UsbInterface;
import android.os.Process;
import android.os.SystemClock;

import com.limelight.LimeLog;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.jni.MoonBridge;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;

/**
 * Shared USB interface claiming, endpoint discovery, and input polling loop for userspace Xbox
 * 360 and Xbox One controller drivers.
 */
public abstract class AbstractXboxController extends AbstractController {
    protected final UsbDevice device;
    protected final UsbDeviceConnection connection;

    /** How long one read waits for input, and so how long letting go of an idle controller can take. */
    private static final int READ_TIMEOUT_MS = 3000, QUICK_READ_TIMEOUT_MS = 600;
    private volatile int readTimeoutMs = READ_TIMEOUT_MS;
    private volatile Thread inputThread;
    private volatile boolean stopped;
    private final Object stopLock = new Object();
    private int claimedInterfaceCount;

    protected UsbEndpoint inEndpt, outEndpt;

    public AbstractXboxController(UsbDevice device, UsbDeviceConnection connection, int deviceId, UsbDriverListener listener) {
        super(deviceId, listener, device.getVendorId(), device.getProductId(), device.getDeviceName());
        this.device = device;
        this.connection = connection;
        this.type = MoonBridge.LI_CTYPE_XBOX;
        this.capabilities = MoonBridge.LI_CCAP_ANALOG_TRIGGERS | MoonBridge.LI_CCAP_RUMBLE;
        this.supportedButtonFlags =
                ControllerPacket.A_FLAG | ControllerPacket.B_FLAG | ControllerPacket.X_FLAG | ControllerPacket.Y_FLAG |
                        ControllerPacket.UP_FLAG | ControllerPacket.DOWN_FLAG | ControllerPacket.LEFT_FLAG | ControllerPacket.RIGHT_FLAG |
                        ControllerPacket.LB_FLAG | ControllerPacket.RB_FLAG |
                        ControllerPacket.LS_CLK_FLAG | ControllerPacket.RS_CLK_FLAG |
                        ControllerPacket.BACK_FLAG | ControllerPacket.PLAY_FLAG | ControllerPacket.SPECIAL_BUTTON_FLAG;
    }

    /** For a controller Android gets back when the stream ends: it lets go within a moment, not within three seconds. */
    void letGoQuickly() {
        readTimeoutMs = QUICK_READ_TIMEOUT_MS;
    }

    private Thread createInputThread(boolean waitForAndroid) {
        return new Thread() {
            public void run() {
                Process.setThreadPriority(Process.THREAD_PRIORITY_DISPLAY);
                try {
                    // Delay for a moment before reporting the new gamepad and
                    // accepting new input. This allows time for the old InputDevice
                    // to go away before we reclaim its spot. If the old device is still
                    // around when we call notifyDeviceAdded(), we won't be able to claim
                    // the controller number used by the original InputDevice.
                    if (waitForAndroid) Thread.sleep(1000);
                } catch (InterruptedException e) {
                    return;
                }

                // Report that we're added _before_ reporting input
                notifyDeviceAdded();

                // Size the read buffer to the endpoint's max packet size (minimum 64 bytes) so
                // high-polling-rate / 8K USB dongles with larger reports do not fail with -EOVERFLOW.
                byte[] buffer = new byte[Math.max(64, inEndpt.getMaxPacketSize())];
                ByteBuffer report = ByteBuffer.wrap(buffer).order(ByteOrder.LITTLE_ENDIAN);

                EightBitDoReceiver.record(device, "first input read");
                while (!isInterrupted() && !stopped) {
                    int res;

                    //
                    // There's no way that I can tell to determine if a device has failed
                    // or if the timeout has simply expired. We'll check how long the transfer
                    // took to fail and assume the device failed if it happened before the timeout
                    // expired.
                    //

                    int consecutiveZlps = 0;
                    do {
                        // Read the next input state packet
                        long lastMillis = SystemClock.uptimeMillis();
                        int timeoutMs = readTimeoutMs;
                        res = connection.bulkTransfer(inEndpt, buffer, buffer.length, timeoutMs);

                        // A zero-length USB packet (ZLP) is valid on high-rate dongles; keep polling,
                        // but back off briefly if a stalled/unplugging endpoint floods ZLPs.
                        if (res == 0) {
                            consecutiveZlps++;
                            if (consecutiveZlps >= 16) {
                                SystemClock.sleep(1);
                            }
                            continue;
                        }
                        consecutiveZlps = 0;

                        if (res == -1 && SystemClock.uptimeMillis() - lastMillis < timeoutMs / 3) {
                            LimeLog.warning("Detected device I/O error");
                            AbstractXboxController.this.stop();
                            break;
                        }
                    } while ((res == -1 || res == 0) && !isInterrupted() && !stopped);

                    if (res <= 0 || stopped || isInterrupted()) {
                        break;
                    }

                    report.clear();
                    report.limit(res);
                    if (handleRead(report)) {
                        // Report input if handleRead() returns true
                        reportInput();
                    }
                }
            }
        };
    }

    /** An XInput pad can have a separate Android keyboard, including both Pro 3 receiver modes. */
    static boolean hasSeparateHid(UsbDevice device) {
        if (device.getInterfaceCount() < 2 ||
                !(Xbox360Controller.canClaimDevice(device) || XboxOneController.canClaimDevice(device))) return false;
        for (int i = 1; i < device.getInterfaceCount(); i++) {
            if (device.getInterface(i).getInterfaceClass() == UsbConstants.USB_CLASS_HID) return true;
        }
        return false;
    }

    /** Leave the receiver's independent keyboard and HID interfaces with Android, including during recovery. */
    static int interfacesToClaim(UsbDevice device) {
        return hasSeparateHid(device) ? 1 : device.getInterfaceCount();
    }

    // Runs on the device's USB worker: the init transfers can each take 3 s on a failing pad.
    public synchronized boolean start() {
        if (stopped) {
            return false;
        }
        // There is no Android player slot to reclaim for a keyboard-only receiver. Start polling
        // it in its short Xbox window, while keeping the handoff delay for an existing gamepad.
        boolean waitForAndroid = !EightBitDoReceiver.isComposite310b(device)
                || UsbDriverService.isRecognizedInputDevice(device);
        int count = interfacesToClaim(device);
        for (int i = 0; i < count; i++) {
            UsbInterface iface = device.getInterface(i);

            if (!connection.claimInterface(iface, true)) {
                EightBitDoReceiver.record(device, "claim failed");
                LimeLog.warning("Failed to claim interfaces");
                return false;
            }
            claimedInterfaceCount++;
        }

        EightBitDoReceiver.record(device, "claimed Xbox interface");
        // Find the endpoints
        UsbInterface iface = device.getInterface(0);
        for (int i = 0; i < iface.getEndpointCount(); i++) {
            UsbEndpoint endpt = iface.getEndpoint(i);
            if (endpt.getDirection() == UsbConstants.USB_DIR_IN) {
                if (inEndpt != null) {
                    LimeLog.warning("Found duplicate IN endpoint");
                    return false;
                }
                inEndpt = endpt;
            }
            else if (endpt.getDirection() == UsbConstants.USB_DIR_OUT) {
                if (outEndpt != null) {
                    LimeLog.warning("Found duplicate OUT endpoint");
                    return false;
                }
                outEndpt = endpt;
            }
        }

        // Make sure the required endpoints were present
        if (inEndpt == null || outEndpt == null) {
            LimeLog.warning("Missing required endpoint");
            return false;
        }

        // Run the init function
        if (!doInit() || stopped) {
            return false;
        }

        // Start listening for controller input
        inputThread = createInputThread(waitForAndroid);
        inputThread.start();

        return true;
    }

    public void stop() {
        // Not synchronized: a start() still running on the USB worker must not hold up the caller.
        synchronized (stopLock) {
            if (stopped) {
                return;
            }
            stopped = true;
        }

        Thread worker = inputThread;
        if (worker != null) {
            worker.interrupt();
        }

        // Releasing the pad waits for a USB read in progress, so never on the caller's thread.
        runOnUsbWorker(this::release);
    }

    private void release() {
        // Cancel any rumble effects
        if (outEndpt != null) {
            rumble((short)0, (short)0);
            rumbleTriggers((short)0, (short)0);
        }

        // Stop the input thread. An interrupt cannot end a USB read, which returns within its
        // 3 s timeout, and closing the connection under a read in progress is not safe.
        Thread worker = inputThread;
        if (worker != null) {
            worker.interrupt();
            try {
                worker.join(3500);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
            inputThread = null;
        }

        // Let Android reclaim controllers that were detached by claimInterface().
        for (int i = 0; i < claimedInterfaceCount; i++) {
            if (!connection.releaseInterface(device.getInterface(i))) {
                LimeLog.warning("Failed to release controller interface");
            }
        }

        // Close the USB connection
        connection.close();

        // Report the device removed
        notifyDeviceRemoved();
    }

    protected abstract boolean handleRead(ByteBuffer buffer);
    protected abstract boolean doInit();
}
