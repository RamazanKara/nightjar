package com.limelight.binding.input.driver;

import android.hardware.usb.UsbConstants;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbDeviceConnection;
import android.hardware.usb.UsbInterface;

import com.limelight.LimeLog;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.jni.MoonBridge;

import java.nio.ByteBuffer;
import java.util.Arrays;

/**
 * Userspace USB driver for Xbox One and Series controllers handling model-specific init
 * sequences, input parsing, and main/trigger rumble motors.
 */
public class XboxOneController extends AbstractXboxController {

    private static final int XB1_IFACE_SUBCLASS = 71;
    private static final int XB1_IFACE_PROTOCOL = 208;

    private static final int[] SUPPORTED_VENDORS = {
            0x045e, // Microsoft
            0x0738, // Mad Catz
            0x0e6f, // Unknown
            0x0f0d, // Hori
            0x1532, // Razer Wildcat
            0x20d6, // PowerA
            0x24c6, // PowerA
            0x2e24, // Hyperkin
            0x2dc8, // 8BitDo
            0x2f24, // GameSir
            0x3537, // GameSir
    };

    /**
     * Models whose input report carries Share, and how far its byte is from the report's end, as the Linux kernel's
     * xpad driver reads it (drivers/input/joystick/xpad.c).
     */
    private static final int[][] SHARE_FROM_END = {
            {0x045e, 0x0b12, 26}, // Xbox Series X|S Controller
            {0x20d6, 0x2064, 18}, // PowerA Wired Controller for Xbox
            {0x2dc8, 0x200a, 18}, // 8BitDo M30 Wired Controller for Xbox
            {0x2dc8, 0x201e, 18}, // 8BitDo Pro 2 Wired Controller for Xbox
            {0x2e24, 0x072e, 18}, // Hyperkin Xenon Controller
            {0x3537, 0x109c, 18}, // GameSir G7 Pro
    };

    static final byte[] FW2015_INIT = {0x05, 0x20, 0x00, 0x01, 0x00};
    private static final byte[] ONE_S_INIT = {0x05, 0x20, 0x00, 0x0f, 0x06};
    private static final byte[] SERIES_S_INIT = {0x05, 0x20, 0x00, 0x0f, 0x06};
    private static final byte[] HORI_INIT = {0x01, 0x20, 0x00, 0x09, 0x00, 0x04, 0x20, 0x3a,
            0x00, 0x00, 0x00, (byte)0x80, 0x00};
    static final byte[] PDP_INIT1 = {0x0a, 0x20, 0x00, 0x03, 0x00, 0x01, 0x14};
    static final byte[] PDP_INIT2 = {0x06, 0x20, 0x00, 0x02, 0x01, 0x00};
    private static final byte[] RUMBLE_INIT1 = {0x09, 0x00, 0x00, 0x09, 0x00, 0x0F, 0x00, 0x00,
            0x1D, 0x1D, (byte)0xFF, 0x00, 0x00};
    private static final byte[] RUMBLE_INIT2 = {0x09, 0x00, 0x00, 0x09, 0x00, 0x0F, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00};

    private static InitPacket[] INIT_PKTS = {
            new InitPacket(0x0e6f, 0x0165, HORI_INIT),
            new InitPacket(0x0f0d, 0x0067, HORI_INIT),
            new InitPacket(0x0000, 0x0000, FW2015_INIT),
            new InitPacket(0x045e, 0x02ea, ONE_S_INIT),
            new InitPacket(0x045e, 0x02fe, ONE_S_INIT),
            new InitPacket(0x045e, 0x0b00, ONE_S_INIT),
            new InitPacket(0x045e, 0x0b05, SERIES_S_INIT),
            new InitPacket(0x045e, 0x0b12, SERIES_S_INIT),
            new InitPacket(0x045e, 0x0b13, SERIES_S_INIT),
            // "LED on" and "authentication done" go to every pad, as in the Linux xpad driver:
            // licensed third-party pads (8BitDo's 2.4G dongle) send no input until they get the second one
            new InitPacket(0x0000, 0x0000, PDP_INIT1),
            new InitPacket(0x0000, 0x0000, PDP_INIT2),
            new InitPacket(0x24c6, 0x541a, RUMBLE_INIT1),
            new InitPacket(0x24c6, 0x542a, RUMBLE_INIT1),
            new InitPacket(0x24c6, 0x543a, RUMBLE_INIT1),
            new InitPacket(0x24c6, 0x541a, RUMBLE_INIT2),
            new InitPacket(0x24c6, 0x542a, RUMBLE_INIT2),
            new InitPacket(0x24c6, 0x543a, RUMBLE_INIT2),
    };

    /** 0 for a controller without Share. */
    private final int shareFromEnd;
    private byte seqNum = 0;
    // Guards pending rumble state and output thread lifecycle. Separate from `this` so
    // ackModeReport()'s 3000 ms USB write never blocks rumble() or rumbleTriggers().
    private final Object outputLock = new Object();
    private short lowFreqMotor = 0;
    private short highFreqMotor = 0;
    private short leftTriggerMotor = 0;
    private short rightTriggerMotor = 0;
    private boolean rumblePending;
    private boolean outputStopped;
    private volatile Thread outputThread;

    public XboxOneController(UsbDevice device, UsbDeviceConnection connection, int deviceId, UsbDriverListener listener) {
        super(device, connection, deviceId, listener);
        capabilities |= MoonBridge.LI_CCAP_TRIGGER_RUMBLE;
        shareFromEnd = shareFromEnd(device.getVendorId(), device.getProductId());
        if (shareFromEnd != 0) supportedButtonFlags |= ControllerPacket.MISC_FLAG;
    }

    /** Where a report of this model holds Share, counted from its end; 0 if it has none or this driver doesn't know. */
    static int shareFromEnd(int vendorId, int productId) {
        for (int[] model : SHARE_FROM_END) {
            if (model[0] == vendorId && model[1] == productId) return model[2];
        }
        return 0;
    }

    private void processButtons(ByteBuffer buffer) {
        byte b = buffer.get();

        setButtonFlag(ControllerPacket.PLAY_FLAG, b & 0x04);
        setButtonFlag(ControllerPacket.BACK_FLAG, b & 0x08);

        setButtonFlag(ControllerPacket.A_FLAG, b & 0x10);
        setButtonFlag(ControllerPacket.B_FLAG, b & 0x20);
        setButtonFlag(ControllerPacket.X_FLAG, b & 0x40);
        setButtonFlag(ControllerPacket.Y_FLAG, b & 0x80);

        b = buffer.get();
        setButtonFlag(ControllerPacket.LEFT_FLAG, b & 0x04);
        setButtonFlag(ControllerPacket.RIGHT_FLAG, b & 0x08);
        setButtonFlag(ControllerPacket.UP_FLAG, b & 0x01);
        setButtonFlag(ControllerPacket.DOWN_FLAG, b & 0x02);

        setButtonFlag(ControllerPacket.LB_FLAG, b & 0x10);
        setButtonFlag(ControllerPacket.RB_FLAG, b & 0x20);

        setButtonFlag(ControllerPacket.LS_CLK_FLAG, b & 0x40);
        setButtonFlag(ControllerPacket.RS_CLK_FLAG, b & 0x80);

        leftTrigger = buffer.getShort() / 1023.0f;
        rightTrigger = buffer.getShort() / 1023.0f;

        leftStickX = buffer.getShort() / 32767.0f;
        leftStickY = ~buffer.getShort() / 32767.0f;

        rightStickX = buffer.getShort() / 32767.0f;
        rightStickY = ~buffer.getShort() / 32767.0f;
    }

    private final Object usbOutLock = new Object();

    private void ackModeReport(byte seqNum) {
        byte[] payload = {0x01, 0x20, seqNum, 0x09, 0x00, 0x07, 0x20, 0x02,
                0x00, 0x00, 0x00, 0x00, 0x00};
        synchronized (usbOutLock) {
            connection.bulkTransfer(outEndpt, payload, payload.length, 3000);
        }
    }

    @Override
    protected boolean handleRead(ByteBuffer buffer) {
        switch (buffer.get())
        {
            case 0x20:
                if (buffer.remaining() < 17) {
                    LimeLog.severe("XBone button/axis read too small: "+buffer.remaining());
                    return false;
                }

                if (shareFromEnd != 0 && buffer.limit() >= shareFromEnd) {
                    setButtonFlag(ControllerPacket.MISC_FLAG, buffer.get(buffer.limit() - shareFromEnd) & 0x01);
                }
                buffer.position(buffer.position()+3);
                processButtons(buffer);
                return true;

            case 0x07:
                if (buffer.remaining() < 4) {
                    LimeLog.severe("XBone mode read too small: "+buffer.remaining());
                    return false;
                }

                // The Xbox One S controller needs acks for mode reports otherwise
                // it retransmits them forever.
                if (buffer.get() == 0x30) {
                    ackModeReport(buffer.get());
                    buffer.position(buffer.position() + 1);
                }
                else {
                    buffer.position(buffer.position() + 2);
                }
                setButtonFlag(ControllerPacket.SPECIAL_BUTTON_FLAG, buffer.get() & 0x01);
                return true;
        }

        return false;
    }

    public static boolean canClaimDevice(UsbDevice device) {
        for (int supportedVid : SUPPORTED_VENDORS) {
            if (device.getVendorId() == supportedVid &&
                    device.getInterfaceCount() >= 1 &&
                    device.getInterface(0).getInterfaceClass() == UsbConstants.USB_CLASS_VENDOR_SPEC &&
                    device.getInterface(0).getInterfaceSubclass() == XB1_IFACE_SUBCLASS &&
                    device.getInterface(0).getInterfaceProtocol() == XB1_IFACE_PROTOCOL) {
                return true;
            }
        }

        return false;
    }

    /** "LED on" and "authentication done" are needed by PDP pads; another pad may work without them. */
    static boolean mayMiss(byte[] init, int vendorId) {
        return vendorId != 0x0e6f && (init == PDP_INIT1 || init == PDP_INIT2);
    }

    @Override
    protected boolean doInit() {
        // Select alt setting 0 on the audio interface, as the Linux xpad driver does
        // (https://github.com/torvalds/linux/commit/cf5950187319). Without this, some
        // PowerA Xbox Series X|S wired controllers report the Guide button as stuck down.
        for (int i = 0; i < device.getInterfaceCount(); i++) {
            UsbInterface iface = device.getInterface(i);
            if (iface.getId() == 1 && iface.getAlternateSetting() == 0) {
                if (!connection.setInterface(iface)) {
                    LimeLog.warning("Unable to disable audio interface");
                }
                break;
            }
        }

        // Send all applicable init packets
        for (InitPacket pkt : INIT_PKTS) {
            if (pkt.vendorId != 0 && device.getVendorId() != pkt.vendorId) {
                continue;
            }

            if (pkt.productId != 0 && device.getProductId() != pkt.productId) {
                continue;
            }

            byte[] data = Arrays.copyOf(pkt.data, pkt.data.length);

            // Populate sequence number
            data[2] = seqNum++;

            // Send the initialization packet
            int res = connection.bulkTransfer(outEndpt, data, data.length, 3000);
            if (res != data.length) {
                LimeLog.warning("Initialization transfer failed: "+res);
                if (!mayMiss(pkt.data, device.getVendorId())) return false;
            }
        }

        startOutput();
        return true;
    }

    void startOutput() {
        synchronized (outputLock) {
            if (outputStopped || outputThread != null) {
                return;
            }
            outputThread = reportThread(this::runOutput, "Xbox One USB output");
            outputThread.start();
        }
    }

    private void runOutput() {
        try {
            while (true) {
                short low, high, leftTrigger, rightTrigger;
                byte seq;
                synchronized (outputLock) {
                    while (!outputStopped && !rumblePending) {
                        outputLock.wait();
                    }
                    if (outputStopped) {
                        return;
                    }
                    rumblePending = false;
                    low = lowFreqMotor;
                    high = highFreqMotor;
                    leftTrigger = leftTriggerMotor;
                    rightTrigger = rightTriggerMotor;
                    seq = seqNum++;
                }
                sendRumblePacket(seq, low, high, leftTrigger, rightTrigger);
            }
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
    }

    private final byte[] rumblePacketBuf = new byte[13];

    private void sendRumblePacket(byte seq, short low, short high, short leftTrigger, short rightTrigger) {
        int res;
        synchronized (usbOutLock) {
            fillRumblePacket(rumblePacketBuf, seq, low, high, leftTrigger, rightTrigger);
            res = connection.bulkTransfer(outEndpt, rumblePacketBuf, rumblePacketBuf.length, 100);
        }
        if (res != rumblePacketBuf.length) {
            LimeLog.warning("Rumble transfer failed: "+res);
        }
    }

    @Override
    public void stop() {
        synchronized (outputLock) {
            if (!outputStopped) {
                outputStopped = true;
                outputLock.notifyAll();
                runOnUsbWorker(this::stopOutput);
            }
        }
        super.stop();
    }

    private void stopOutput() {
        Thread worker = outputThread;
        if (worker != null) {
            worker.interrupt();
            try {
                worker.join(500);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
            outputThread = null;
            if (outEndpt != null) {
                byte seq;
                synchronized (outputLock) {
                    seq = seqNum++;
                }
                sendRumblePacket(seq, (short) 0, (short) 0, (short) 0, (short) 0);
            }
        }
    }

    static void fillRumblePacket(byte[] out, byte sequence, short lowFreqMotor, short highFreqMotor,
                                 short leftTriggerMotor, short rightTriggerMotor) {
        out[0] = 0x09;
        out[1] = 0x00;
        out[2] = sequence;
        out[3] = 0x09;
        out[4] = 0x00;
        out[5] = 0x0F;
        out[6] = (byte) ((leftTriggerMotor & 0xFFFF) >> 9);
        out[7] = (byte) ((rightTriggerMotor & 0xFFFF) >> 9);
        out[8] = (byte) ((lowFreqMotor & 0xFFFF) >> 9);
        out[9] = (byte) ((highFreqMotor & 0xFFFF) >> 9);
        out[10] = (byte) 0xFF;
        out[11] = 0x00;
        out[12] = (byte) 0xFF;
    }

    static byte[] createRumblePacket(byte sequence, short lowFreqMotor, short highFreqMotor,
                                     short leftTriggerMotor, short rightTriggerMotor) {
        byte[] data = new byte[13];
        fillRumblePacket(data, sequence, lowFreqMotor, highFreqMotor, leftTriggerMotor, rightTriggerMotor);
        return data;
    }

    @Override
    public void rumble(short lowFreqMotor, short highFreqMotor) {
        synchronized (outputLock) {
            if (!outputStopped) {
                this.lowFreqMotor = lowFreqMotor;
                this.highFreqMotor = highFreqMotor;
                rumblePending = true;
                outputLock.notifyAll();
            }
        }
    }

    @Override
    public void rumbleTriggers(short leftTrigger, short rightTrigger) {
        synchronized (outputLock) {
            if (!outputStopped) {
                this.leftTriggerMotor = leftTrigger;
                this.rightTriggerMotor = rightTrigger;
                rumblePending = true;
                outputLock.notifyAll();
            }
        }
    }

    private static class InitPacket {
        final int vendorId;
        final int productId;
        final byte[] data;

        InitPacket(int vendorId, int productId, byte[] data) {
            this.vendorId = vendorId;
            this.productId = productId;
            this.data = data;
        }
    }
}
