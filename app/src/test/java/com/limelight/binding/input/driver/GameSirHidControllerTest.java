/**
 * Unit tests for {@link GameSirHidController}: strict {@code 3537:10b8} Interface 0 matching,
 * opt-in claiming, {@code 0x01} input report decoding, 37-byte {@code 0xA2} rumble output,
 * keepalive/partial-write handling, and race-safe async teardown.
 */
package com.limelight.binding.input.driver;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.hardware.input.InputManager;
import android.hardware.usb.UsbConfiguration;
import android.hardware.usb.UsbConstants;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbDeviceConnection;
import android.hardware.usb.UsbEndpoint;
import android.hardware.usb.UsbInterface;
import android.hardware.usb.UsbManager;
import android.os.Parcelable;
import android.preference.PreferenceManager;
import android.view.InputDevice;

import com.limelight.binding.input.ControllerHandler;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.android.controller.ServiceController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadow.api.Shadow;
import org.robolectric.shadows.ShadowInputDevice;
import org.robolectric.shadows.ShadowInputManager;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.shadows.ShadowUsbManager;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;
import static org.robolectric.util.ReflectionHelpers.ClassParameter.from;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class,
        shadows = {UsbPads.Connection.class, UsbPads.DeviceIdShadow.class,
                GameSirHidControllerTest.BridgeShadow.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class GameSirHidControllerTest {
    @Implements(value = MoonBridge.class, isInAndroidSdk = false)
    public static class BridgeShadow {
        @Implementation protected static void __staticInitializer__() { }
        @Implementation protected static boolean guessControllerHasPaddles(int vendor, int product) { return false; }
        @Implementation protected static boolean guessControllerHasShareButton(int vendor, int product) { return false; }
        @Implementation protected static byte guessControllerType(int vendor, int product) {
            return MoonBridge.LI_CTYPE_UNKNOWN;
        }
    }

    private static final AtomicInteger NEXT_USB_PORT = new AtomicInteger(120);

    private final Application app = RuntimeEnvironment.getApplication();
    private final UsbPads.Recorder listener = new UsbPads.Recorder();
    private ServiceController<UsbDriverService> service;

    @Before
    public void resetPads() {
        UsbPads.Connection.reset();
    }

    @After
    public void tearDown() {
        UsbPads.releaseClaims();
        UsbPads.releaseReads();
        UsbPads.releaseOutputs();
        if (service != null) {
            service.destroy();
            service = null;
        }
    }

    private static String usbName() {
        return String.format(java.util.Locale.ROOT, "/dev/bus/usb/001/%03d",
                NEXT_USB_PORT.getAndIncrement());
    }

    private static UsbEndpoint endpoint(int address, int type, int maxPacket) {
        return ReflectionHelpers.callConstructor(UsbEndpoint.class,
                from(int.class, address), from(int.class, type),
                from(int.class, maxPacket), from(int.class, 1));
    }

    private static UsbInterface iface(int id, int alt, int usbClass, UsbEndpoint... endpoints) {
        UsbInterface iface = ReflectionHelpers.callConstructor(UsbInterface.class,
                from(int.class, id), from(int.class, alt), from(String.class, "iface"),
                from(int.class, usbClass), from(int.class, 0), from(int.class, 0));
        ReflectionHelpers.callInstanceMethod(iface, "setEndpoints", from(Parcelable[].class, endpoints));
        return iface;
    }

    private static UsbDevice device(String name, int vendorId, int productId, UsbInterface... interfaces) {
        UsbDevice dev = Shadow.newInstanceOf(UsbDevice.class);
        ReflectionHelpers.setField(dev, "mName", name);
        ReflectionHelpers.setField(dev, "mVendorId", vendorId);
        ReflectionHelpers.setField(dev, "mProductId", productId);
        ReflectionHelpers.setField(dev, "mConfigurations", new UsbConfiguration[0]);
        ReflectionHelpers.setField(dev, "mInterfaces", interfaces);
        return dev;
    }

    private static byte[] yellowInputReport(int rawButtons, int hat,
                                            int lx, int ly, int rx, int ry, int lt, int rt) {
        byte[] report = new byte[GameSirHidController.INPUT_REPORT_SIZE];
        report[0] = GameSirHidController.INPUT_REPORT_ID;
        report[1] = (byte) (rawButtons & 0xFF);
        report[2] = (byte) ((rawButtons >>> 8) & 0xFF);
        report[3] = (byte) (hat & 0x0F);
        report[4] = (byte) lx;
        report[5] = (byte) ly;
        report[6] = (byte) rx;
        report[7] = (byte) ry;
        report[8] = (byte) lt;
        report[9] = (byte) rt;
        return report;
    }

    private static byte[] neutralReport() {
        return yellowInputReport(0, 8, 128, 128, 128, 128, 0, 0);
    }

    private GameSirHidController newController(UsbDevice device, int id) {
        GameSirHidController controller = new GameSirHidController(device,
                Shadow.newInstanceOf(UsbDeviceConnection.class), id, listener);
        controller.inputAnnounceDelayMs = 0L;
        return controller;
    }

    private static long countReports(byte[] report) {
        long count = 0;
        for (byte[] output : UsbPads.Connection.outputs) {
            if (Arrays.equals(report, output)) {
                count++;
            }
        }
        return count;
    }

    private static int lastIndexOf(List<byte[]> list, byte[] target) {
        for (int i = list.size() - 1; i >= 0; i--) {
            if (Arrays.equals(target, list.get(i))) {
                return i;
            }
        }
        return -1;
    }

    private static void assertRumbleReport(byte[] report, int low, int high) {
        assertEquals(GameSirHidController.RUMBLE_REPORT_SIZE, report.length);
        assertEquals(37, report.length);
        assertEquals((byte) 0xA2, report[0]);
        assertEquals((byte) 0x03, report[1]);
        assertEquals((byte) low, report[2]);
        assertEquals((byte) high, report[3]);
        for (int i = 4; i < report.length; i++) {
            assertEquals("byte " + i + " must be zero", 0, report[i]);
        }
    }

    @Test
    public void matchesOnlyExactYellowPidInterfaceZeroInterruptEndpoints() {
        UsbEndpoint in82 = endpoint(0x82, UsbConstants.USB_ENDPOINT_XFER_INT, 64);
        UsbEndpoint out02 = endpoint(0x02, UsbConstants.USB_ENDPOINT_XFER_INT, 64);
        UsbInterface goodIf0 = iface(0, 0, UsbConstants.USB_CLASS_HID, in82, out02);
        UsbInterface otherIf1 = iface(1, 0, UsbConstants.USB_CLASS_HID,
                endpoint(0x84, UsbConstants.USB_ENDPOINT_XFER_INT, 64),
                endpoint(0x04, UsbConstants.USB_ENDPOINT_XFER_INT, 64));
        UsbDevice good = device(usbName(), 0x3537, 0x10B8, goodIf0, otherIf1);
        assertTrue(GameSirHidController.canClaimDevice(good));
        assertTrue(GameSirHidController.canClaimDevice(device(usbName(), 0x3537, 0x10B8, goodIf0)));
        assertFalse(GameSirHidController.canClaimDevice(null));

        // Exact VID:PID only; 3537:0112 G8+ MFi Android mode is never matched.
        assertFalse(GameSirHidController.canClaimDevice(device(usbName(), 0x2F24, 0x10B8, goodIf0)));
        assertFalse(GameSirHidController.canClaimDevice(device(usbName(), 0x3537, 0x0112, goodIf0)));
        assertFalse(GameSirHidController.canClaimDevice(device(usbName(), 0x3537, 0x103C, goodIf0)));

        // Interface 0 must be HID alt 0 with exact interrupt IN 0x82 and OUT 0x02 endpoints.
        assertFalse(GameSirHidController.canClaimDevice(device(usbName(), 0x3537, 0x10B8,
                iface(0, 0, UsbConstants.USB_CLASS_HID,
                        endpoint(0x81, UsbConstants.USB_ENDPOINT_XFER_INT, 64),
                        endpoint(0x01, UsbConstants.USB_ENDPOINT_XFER_INT, 64)))));
        assertFalse(GameSirHidController.canClaimDevice(device(usbName(), 0x3537, 0x10B8,
                iface(0, 0, UsbConstants.USB_CLASS_HID, in82))));
        assertFalse(GameSirHidController.canClaimDevice(device(usbName(), 0x3537, 0x10B8,
                iface(0, 0, UsbConstants.USB_CLASS_HID,
                        endpoint(0x82, UsbConstants.USB_ENDPOINT_XFER_BULK, 64), out02))));
        assertFalse(GameSirHidController.canClaimDevice(device(usbName(), 0x3537, 0x10B8,
                iface(0, 0, UsbConstants.USB_CLASS_HID,
                        in82, endpoint(0x02, UsbConstants.USB_ENDPOINT_XFER_BULK, 64)))));
        assertFalse(GameSirHidController.canClaimDevice(device(usbName(), 0x3537, 0x10B8,
                iface(0, 0, UsbConstants.USB_CLASS_VENDOR_SPEC, in82, out02))));
        assertFalse(GameSirHidController.canClaimDevice(device(usbName(), 0x3537, 0x10B8,
                iface(0, 1, UsbConstants.USB_CLASS_HID, in82, out02))));
        // Interface 1 is never a fallback when Interface 0 is missing or wrong.
        assertFalse(GameSirHidController.canClaimDevice(device(usbName(), 0x3537, 0x10B8,
                iface(1, 0, UsbConstants.USB_CLASS_HID, in82, out02))));
        assertFalse(GameSirHidController.canClaimDevice(device(usbName(), 0x3537, 0x10B8,
                iface(0, 0, UsbConstants.USB_CLASS_HID,
                        endpoint(0x81, UsbConstants.USB_ENDPOINT_XFER_INT, 64),
                        endpoint(0x01, UsbConstants.USB_ENDPOINT_XFER_INT, 64)),
                otherIf1)));
    }

    @Test
    public void metadataAndStartClaimsOnlyInterfaceZeroWithoutSendingModeSwitch() throws Exception {
        UsbPads.Connection.inputReport = neutralReport();
        UsbDevice dev = UsbPads.gameSirYellow(usbName());
        GameSirHidController controller = newController(dev, 5);
        assertTrue(controller.start());
        UsbPads.await(() -> listener.has("added") && listener.has("state"));

        assertEquals((byte) MoonBridge.LI_CTYPE_XBOX, controller.getType());
        assertEquals((short) (MoonBridge.LI_CCAP_ANALOG_TRIGGERS | MoonBridge.LI_CCAP_RUMBLE),
                controller.getCapabilities());
        int expectedButtons = ControllerPacket.A_FLAG | ControllerPacket.B_FLAG
                | ControllerPacket.X_FLAG | ControllerPacket.Y_FLAG
                | ControllerPacket.UP_FLAG | ControllerPacket.DOWN_FLAG
                | ControllerPacket.LEFT_FLAG | ControllerPacket.RIGHT_FLAG
                | ControllerPacket.LB_FLAG | ControllerPacket.RB_FLAG
                | ControllerPacket.LS_CLK_FLAG | ControllerPacket.RS_CLK_FLAG
                | ControllerPacket.BACK_FLAG | ControllerPacket.PLAY_FLAG
                | ControllerPacket.SPECIAL_BUTTON_FLAG;
        assertEquals(expectedButtons, controller.getSupportedButtonFlags());
        assertEquals(Arrays.asList(0), UsbPads.Connection.claimedInterfaceIds);
        assertEquals(1, UsbPads.Connection.claims.get());
        assertTrue("no mode-switching control transfers", UsbPads.Connection.controlOuts.isEmpty());
        assertTrue("no mode-switching output transfers", UsbPads.Connection.outputs.isEmpty());

        controller.stop();
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1 && listener.has("removed"));
        assertEquals(Arrays.asList(0), UsbPads.Connection.releasedInterfaceIds);
        assertFalse(UsbPads.Connection.closedDuringRead);
    }

    @Test
    public void yellowModeIsOptInOnlyWithUsbDriverBindAllAndForwardingExcludesIt() {
        UsbDevice pad = UsbPads.gameSirYellow(usbName());
        PreferenceConfiguration config = new PreferenceConfiguration();
        config.usbDriver = true;
        config.bindAllUsb = false;
        assertFalse(UsbDriverService.shouldClaimDevice(pad, config));

        config.bindAllUsb = true;
        assertTrue(UsbDriverService.shouldClaimDevice(pad, config));

        config.usbDriver = false;
        assertFalse(UsbDriverService.shouldClaimDevice(pad, config));

        config.usbDriver = true;
        assertTrue(UsbDriverService.shouldClaimDevice(app, pad, config));

        app.getSharedPreferences("usb_forwarding", Context.MODE_PRIVATE).edit()
                .putStringSet("auto", Collections.singleton("3537:10b8")).commit();
        try {
            assertFalse("auto-forwarded yellow pad must not be claimed",
                    UsbDriverService.shouldClaimDevice(app, pad, config));
        } finally {
            app.getSharedPreferences("usb_forwarding", Context.MODE_PRIVATE).edit().clear().commit();
        }
    }

    @Test
    public void parsesReport0x01ButtonsHatSticksAndTriggers() {
        GameSirHidController controller = newController(UsbPads.gameSirYellow(usbName()), 1);

        int[] rawBits = {
                0x0001, 0x0002, 0x0004, 0x0008, 0x0010, 0x0020, 0x0040, 0x0080,
                0x0100, 0x0200, 0x0400, 0x0800, 0x1000, 0x2000, 0x4000, 0x8000
        };
        int[] expectedFlags = {
                ControllerPacket.A_FLAG, ControllerPacket.B_FLAG, 0,
                ControllerPacket.X_FLAG, ControllerPacket.Y_FLAG, 0,
                ControllerPacket.LB_FLAG, ControllerPacket.RB_FLAG,
                0, 0,
                ControllerPacket.BACK_FLAG, ControllerPacket.PLAY_FLAG,
                ControllerPacket.SPECIAL_BUTTON_FLAG,
                ControllerPacket.LS_CLK_FLAG, ControllerPacket.RS_CLK_FLAG, 0
        };
        for (int i = 0; i < rawBits.length; i++) {
            byte[] report = yellowInputReport(rawBits[i], 8, 128, 128, 128, 128, 0, 0);
            assertTrue(controller.parseInputReport(report, report.length));
            assertEquals("raw button bit " + i, expectedFlags[i], controller.buttonFlags);
        }
        byte[] all = yellowInputReport(0xFFFF, 8, 128, 128, 128, 128, 0, 0);
        assertTrue(controller.parseInputReport(all, all.length));
        assertEquals(expectedFlags[0] | expectedFlags[1] | expectedFlags[3] | expectedFlags[4]
                | expectedFlags[6] | expectedFlags[7] | expectedFlags[10] | expectedFlags[11]
                | expectedFlags[12] | expectedFlags[13] | expectedFlags[14],
                controller.buttonFlags);

        int[][] hats = {
                {0, ControllerPacket.UP_FLAG},
                {1, ControllerPacket.UP_FLAG | ControllerPacket.RIGHT_FLAG},
                {2, ControllerPacket.RIGHT_FLAG},
                {3, ControllerPacket.DOWN_FLAG | ControllerPacket.RIGHT_FLAG},
                {4, ControllerPacket.DOWN_FLAG},
                {5, ControllerPacket.DOWN_FLAG | ControllerPacket.LEFT_FLAG},
                {6, ControllerPacket.LEFT_FLAG},
                {7, ControllerPacket.UP_FLAG | ControllerPacket.LEFT_FLAG},
                {8, 0},
                {15, 0}
        };
        for (int[] hat : hats) {
            byte[] report = yellowInputReport(0, hat[0], 128, 128, 128, 128, 0, 0);
            assertTrue(controller.parseInputReport(report, report.length));
            assertEquals("hat " + hat[0], hat[1], controller.buttonFlags);
        }
        byte[] highNibble = yellowInputReport(0, 8, 128, 128, 128, 128, 0, 0);
        highNibble[3] = (byte) 0xF8;
        assertTrue(controller.parseInputReport(highNibble, highNibble.length));
        assertEquals(0, controller.buttonFlags);

        for (int byteIndex = 4; byteIndex <= 7; byteIndex++) {
            int[] values = {0, 128, 255};
            float[] expected = {-1.0f, 0.0f, 1.0f};
            for (int i = 0; i < values.length; i++) {
                byte[] report = neutralReport();
                report[byteIndex] = (byte) values[i];
                assertTrue(controller.parseInputReport(report, report.length));
                float actual;
                if (byteIndex == 4) actual = controller.leftStickX;
                else if (byteIndex == 5) actual = controller.leftStickY;
                else if (byteIndex == 6) actual = controller.rightStickX;
                else actual = controller.rightStickY;
                assertEquals("stick byte " + byteIndex + " value " + values[i],
                        expected[i], actual, 0.0f);
            }
        }
        for (int byteIndex = 8; byteIndex <= 9; byteIndex++) {
            int[] values = {0, 128, 255};
            float[] expected = {0.0f, 128.0f / 255.0f, 1.0f};
            for (int i = 0; i < values.length; i++) {
                byte[] report = neutralReport();
                report[byteIndex] = (byte) values[i];
                assertTrue(controller.parseInputReport(report, report.length));
                if (byteIndex == 8) {
                    assertEquals(expected[i], controller.leftTrigger, 0.0f);
                    assertEquals(0.0f, controller.rightTrigger, 0.0f);
                } else {
                    assertEquals(expected[i], controller.rightTrigger, 0.0f);
                    assertEquals(0.0f, controller.leftTrigger, 0.0f);
                }
            }
        }
    }

    @Test
    public void rejectsNon0x01AndShortReportsCleanly() {
        GameSirHidController controller = newController(UsbPads.gameSirYellow(usbName()), 2);
        byte[] battery = neutralReport();
        battery[0] = 0x43;
        assertFalse(controller.parseInputReport(battery, battery.length));

        byte[] other = neutralReport();
        other[0] = 0x02;
        assertFalse(controller.parseInputReport(other, other.length));

        byte[] shortPacket = new byte[9];
        shortPacket[0] = 0x01;
        assertFalse(controller.parseInputReport(shortPacket, shortPacket.length));
        assertFalse(controller.parseInputReport(neutralReport(), 9));
        assertFalse(controller.parseInputReport(null, 10));
    }

    @Test
    public void buildsExact37ByteRumbleReport() {
        assertRumbleReport(GameSirHidController.buildRumbleReport((short) 0, (short) 0),
                0x00, 0x00);
        assertRumbleReport(GameSirHidController.buildRumbleReport((short) 0x7FFF, (short) 0x7FFF),
                0x7F, 0x7F);
        assertRumbleReport(GameSirHidController.buildRumbleReport((short) 0xFFFF, (short) 0x8000),
                0xFF, 0x80);
        assertRumbleReport(GameSirHidController.buildRumbleReport((short) 0x00FF, (short) 0x0100),
                0x00, 0x01);
    }

    @Test
    public void rumbleWorkerCoalescesKeepAliveSurvivesPartialFailuresAndFinalZeroBeforeRelease()
            throws Exception {
        UsbPads.Connection.inputReport = neutralReport();
        UsbDevice dev = UsbPads.gameSirYellow(usbName());
        GameSirHidController controller = newController(dev, 11);
        controller.rumbleKeepaliveIntervalMs = 30L;
        assertTrue(controller.start());
        UsbPads.await(() -> listener.has("added"));

        byte[] active = GameSirHidController.buildRumbleReport((short) 0xFFFF, (short) 0x8000);
        controller.rumble((short) 0xFFFF, (short) 0x8000);
        UsbPads.await(() -> countReports(active) >= 1);
        UsbPads.await(() -> countReports(active) >= 3);
        assertTrue(UsbPads.Connection.outputThreads.get(0).startsWith("GameSir HID OUT-"));

        // Partial output transfers log and continue without tearing down the pad.
        UsbPads.Connection.outputResult = 10;
        byte[] partial = GameSirHidController.buildRumbleReport((short) 0x1234, (short) 0x5678);
        controller.rumble((short) 0x1234, (short) 0x5678);
        UsbPads.await(() -> countReports(partial) >= 1);
        assertEquals(0, UsbPads.Connection.closes.get());

        // Failed transfers likewise do not crash or close the pad.
        UsbPads.Connection.outputResult = -1;
        byte[] failed = GameSirHidController.buildRumbleReport((short) 0x2222, (short) 0x3333);
        controller.rumble((short) 0x2222, (short) 0x3333);
        UsbPads.await(() -> countReports(failed) >= 1);
        assertEquals(0, UsbPads.Connection.closes.get());

        UsbPads.Connection.outputResult = UsbPads.Connection.OUTPUT_NORMAL;
        byte[] lastNonZero = GameSirHidController.buildRumbleReport((short) 0xABCD, (short) 0x4000);
        controller.rumble((short) 0xABCD, (short) 0x4000);
        UsbPads.await(() -> countReports(lastNonZero) >= 1);

        controller.stop();
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1 && listener.has("removed"));

        List<byte[]> outputs = new ArrayList<>(UsbPads.Connection.outputs);
        assertTrue(outputs.size() >= 2);
        byte[] zero = GameSirHidController.buildRumbleReport((short) 0, (short) 0);
        assertArrayEquals(zero, outputs.get(outputs.size() - 1));
        int zeroIndex = outputs.size() - 1;
        int nonZeroIndex = lastIndexOf(outputs, lastNonZero);
        assertTrue(nonZeroIndex >= 0 && zeroIndex > nonZeroIndex);
        assertTrue("stop zero must precede interface release",
                UsbPads.Connection.outputsAtRelease > zeroIndex);
        assertTrue("stop zero must precede connection close",
                UsbPads.Connection.outputsAtClose > zeroIndex);
        assertEquals(Arrays.asList(0), UsbPads.Connection.releasedInterfaceIds);
        assertEquals(1, UsbPads.Connection.releases.get());
        assertFalse(UsbPads.Connection.closedDuringRead);
    }

    @Test
    public void stopIsNonBlockingRepeatedAndDefersCloseUntilBlockedReadExits() throws Exception {
        UsbPads.Connection.inputReport = neutralReport();
        UsbDevice dev = UsbPads.gameSirYellow(usbName());
        GameSirHidController controller = newController(dev, 12);
        assertTrue(controller.start());
        UsbPads.await(() -> listener.has("added") && listener.has("state"));
        UsbPads.holdReads();
        controller.stopJoinTimeoutMs = 300L;

        long beforeNs = System.nanoTime();
        controller.stop();
        long elapsedMs = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - beforeNs);
        boolean readStillHeld = UsbPads.Connection.readHeld.get();
        controller.stop();
        assertTrue("stop() blocked on USB I/O for " + elapsedMs + " ms", elapsedMs < 200L);
        assertTrue("stop() waited for the pad's USB read", readStillHeld);

        // Wait until the stop worker's bounded join times out while the read is still held.
        java.util.concurrent.CountDownLatch barrier = new java.util.concurrent.CountDownLatch(1);
        controller.runOnUsbWorker(barrier::countDown);
        assertTrue(barrier.await(2, TimeUnit.SECONDS));
        assertEquals("connection must stay open while the USB read is active",
                0, UsbPads.Connection.closes.get());
        assertEquals(0, UsbPads.Connection.releases.get());
        assertFalse(listener.has("removed"));
        assertTrue(UsbPads.Connection.readHeld.get());

        UsbPads.releaseReads();
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1 && listener.has("removed"));
        assertFalse("The connection was closed under a USB read",
                UsbPads.Connection.closedDuringRead);
        assertEquals(1, UsbPads.Connection.claims.get());
        assertEquals(1, UsbPads.Connection.releases.get());
        assertEquals(Arrays.asList(0), UsbPads.Connection.releasedInterfaceIds);

        controller.stop();
        Thread.sleep(50);
        assertEquals(1, UsbPads.Connection.closes.get());
        assertEquals(1, UsbPads.Connection.releases.get());
    }

    @Test
    public void startFailureClaimDeniedClosesConnectionAndClearsPendingRelease() throws Exception {
        UsbPads.Connection.failClaims();
        UsbDevice dev = UsbPads.gameSirYellow(usbName());
        GameSirHidController controller = newController(dev, 13);
        assertFalse(controller.start());
        assertEquals(1, UsbPads.Connection.claims.get());
        assertEquals(Arrays.asList(0), UsbPads.Connection.claimedInterfaceIds);
        assertEquals(0, UsbPads.Connection.releases.get());
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        assertTrue(AbstractController.awaitUsbWorker(dev.getDeviceName(), 1000L));
        assertFalse(listener.has("added"));
        assertFalse(listener.has("removed"));
    }

    @Test
    public void stopBeforeStartClosesWithoutClaimingAndRepeatedStopIsSafe() throws Exception {
        UsbDevice dev = UsbPads.gameSirYellow(usbName());
        GameSirHidController controller = newController(dev, 14);
        controller.stop();
        controller.stop();
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        assertFalse(controller.start());
        Thread.sleep(30);
        assertEquals(0, UsbPads.Connection.claims.get());
        assertEquals(0, UsbPads.Connection.releases.get());
        assertEquals(1, UsbPads.Connection.closes.get());
        assertTrue(AbstractController.awaitUsbWorker(dev.getDeviceName(), 1000L));
    }

    @Test
    public void usbServiceDetachDuringStartDoesNotLeakOrAnnounce() throws Exception {
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean("checkbox_usb_driver", true)
                .putBoolean("checkbox_usb_bind_all", true).commit();
        UsbDevice pad = UsbPads.gameSirYellow(usbName());
        ShadowUsbManager manager = shadowOf((UsbManager) app.getSystemService(Context.USB_SERVICE));
        UsbPads.holdClaims();
        manager.addOrUpdateUsbDevice(pad, true);
        service = Robolectric.buildService(UsbDriverService.class).create();
        try {
            UsbDriverService.UsbDriverBinder binder =
                    (UsbDriverService.UsbDriverBinder) service.get().onBind(new Intent());
            binder.setListener(listener);
            binder.start();
            UsbPads.awaitClaimHeld();
            assertEquals(0, UsbPads.Connection.claims.get());

            manager.removeUsbDevice(pad);
            app.sendBroadcast(new Intent(UsbManager.ACTION_USB_DEVICE_DETACHED)
                    .putExtra(UsbManager.EXTRA_DEVICE, pad));
            ShadowLooper.idleMainLooper();
            assertEquals(0, UsbPads.Connection.closes.get());

            UsbPads.releaseClaims();
            UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
            assertTrue(UsbDriverService.awaitDeviceRelease(pad, 2000L));
            assertEquals(1, UsbPads.Connection.claims.get());
            assertEquals(1, UsbPads.Connection.releases.get());
            assertEquals(Arrays.asList(0), UsbPads.Connection.claimedInterfaceIds);
            assertEquals(Arrays.asList(0), UsbPads.Connection.releasedInterfaceIds);
            assertFalse("A pad detached during start must never be announced", listener.has("added"));
            assertEquals(0, listener.count("removed"));
            assertFalse(UsbPads.Connection.closedDuringRead);
        } finally {
            UsbPads.releaseClaims();
            if (service != null) {
                service.destroy();
                service = null;
            }
        }
    }

    @Test
    public void usbServicePermissionDenialNeverClaimsYellowMode() throws Exception {
        String before = ReflectionHelpers.callStaticMethod(com.limelight.utils.ProblemReport.class, "usbDriverSection");
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean("checkbox_usb_driver", true)
                .putBoolean("checkbox_usb_bind_all", true).commit();
        UsbDevice pad = UsbPads.gameSirYellow(usbName());
        ShadowUsbManager manager = shadowOf((UsbManager) app.getSystemService(Context.USB_SERVICE));
        manager.addOrUpdateUsbDevice(pad, false);
        service = Robolectric.buildService(UsbDriverService.class).create();
        try {
            UsbDriverService.UsbDriverBinder binder =
                    (UsbDriverService.UsbDriverBinder) service.get().onBind(new Intent());
            binder.setListener(listener);
            AtomicInteger opened = new AtomicInteger(), completed = new AtomicInteger();
            binder.setStateListener(new UsbDriverService.UsbDriverStateListener() {
                @Override public void onUsbPermissionPromptStarting() { opened.incrementAndGet(); }
                @Override public void onUsbPermissionPromptCompleted() { completed.incrementAndGet(); }
            });
            binder.start();
            assertEquals(1, opened.get());
            assertEquals(0, completed.get());
            assertEquals(0, UsbPads.Connection.claims.get());

            app.sendBroadcast(new Intent("com.limelight.USB_PERMISSION")
                    .setPackage(app.getPackageName())
                    .putExtra(UsbManager.EXTRA_DEVICE, pad)
                    .putExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false));
            UsbPads.await(() -> completed.get() == 1);
            assertEquals(0, UsbPads.Connection.claims.get());
            assertEquals(before, ReflectionHelpers.<String>callStaticMethod(
                    com.limelight.utils.ProblemReport.class, "usbDriverSection"));
            assertEquals(0, UsbPads.Connection.closes.get());
            List<AbstractController> controllers =
                    ReflectionHelpers.getField(service.get(), "controllers");
            assertTrue(controllers.isEmpty());
        } finally {
            if (service != null) {
                service.destroy();
                service = null;
            }
        }
    }

    @Test
    public void usbServiceClaimsTwoIdenticalYellowDonglesIndependently() throws Exception {
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean("checkbox_usb_driver", true)
                .putBoolean("checkbox_usb_bind_all", true).commit();
        UsbPads.Connection.inputReport = neutralReport();
        UsbDevice padA = UsbPads.gameSirYellow(usbName());
        UsbDevice padB = UsbPads.gameSirYellow(usbName());
        ShadowUsbManager manager = shadowOf((UsbManager) app.getSystemService(Context.USB_SERVICE));
        manager.addOrUpdateUsbDevice(padA, true);
        manager.addOrUpdateUsbDevice(padB, true);
        service = Robolectric.buildService(UsbDriverService.class).create();
        try {
            UsbDriverService.UsbDriverBinder binder =
                    (UsbDriverService.UsbDriverBinder) service.get().onBind(new Intent());
            binder.setListener(listener);
            binder.start();
            UsbPads.await(() -> listener.count("added") == 2
                    && UsbPads.Connection.claims.get() == 2);
            List<AbstractController> controllers =
                    ReflectionHelpers.getField(service.get(), "controllers");
            assertEquals(2, controllers.size());
            assertTrue(controllers.get(0) instanceof GameSirHidController);
            assertTrue(controllers.get(1) instanceof GameSirHidController);
            assertEquals(Arrays.asList(0, 0), UsbPads.Connection.claimedInterfaceIds);

            // Detaching one dongle stops only its own controller.
            manager.removeUsbDevice(padA);
            app.sendBroadcast(new Intent(UsbManager.ACTION_USB_DEVICE_DETACHED)
                    .putExtra(UsbManager.EXTRA_DEVICE, padA));
            ShadowLooper.idleMainLooper();
            UsbPads.await(() -> UsbPads.Connection.closes.get() == 1
                    && listener.count("removed") == 1);
            UsbPads.await(() -> controllers.size() == 1);
            assertEquals(1, UsbPads.Connection.releases.get());

            service.destroy();
            service = null;
            UsbPads.await(() -> UsbPads.Connection.closes.get() == 2
                    && UsbPads.Connection.releases.get() == 2);
            assertTrue(AbstractController.awaitUsbWorker(padA.getDeviceName(), 2000L));
            assertTrue(AbstractController.awaitUsbWorker(padB.getDeviceName(), 2000L));
        } finally {
            if (service != null) {
                service.destroy();
                service = null;
            }
        }
    }

    @Test
    public void classifierCountsYellowDongleWhenInterface1KeyboardInputDeviceSurvives() {
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean("checkbox_usb_driver", true)
                .putBoolean("checkbox_usb_bind_all", true).commit();
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            UsbDevice pad = UsbPads.gameSirYellow(usbName());
            shadowOf((UsbManager) activity.get().getSystemService(Context.USB_SERVICE))
                    .addOrUpdateUsbDevice(pad, true);
            addKeyboardInputDevice(activity.get(), 77, 0x3537, 0x10B8);
            assertEquals(1, (int) ControllerHandler.getAttachedControllerMask(activity.get()));
        } finally {
            PreferenceManager.getDefaultSharedPreferences(app).edit().clear().commit();
        }
    }

    @Test
    public void stopRumbleDuringBlockedNonZeroWriteCancelsKeepAliveImmediately() throws Exception {
        UsbPads.Connection.inputReport = neutralReport();
        UsbDevice dev = UsbPads.gameSirYellow(usbName());
        GameSirHidController controller = newController(dev, 16);
        controller.rumbleKeepaliveIntervalMs = 25L;
        assertTrue(controller.start());
        UsbPads.await(() -> listener.has("added"));

        byte[] active = GameSirHidController.buildRumbleReport((short) 0xFFFF, (short) 0x8000);
        byte[] zero = GameSirHidController.buildRumbleReport((short) 0, (short) 0);
        UsbPads.holdOutputs();
        try {
            controller.rumble((short) 0xFFFF, (short) 0x8000);
            UsbPads.awaitOutputHeld();
            // Zero arrives while the very first non-zero transfer is still blocked in flight.
            controller.rumble((short) 0, (short) 0);
        } finally {
            UsbPads.releaseOutputs();
        }

        UsbPads.await(() -> countReports(zero) >= 1);
        long activeAfterZero = countReports(active);
        Thread.sleep(90L);
        assertEquals("non-zero keepalive must not repeat after in-flight stop request",
                activeAfterZero, countReports(active));
        assertArrayEquals(zero, UsbPads.Connection.outputs.get(UsbPads.Connection.outputs.size() - 1));

        controller.stop();
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1 && listener.has("removed"));
    }

    @Test
    public void failedZeroRumbleRetriesWithBackoffAndPreservesFinalZeroCleanup() throws Exception {
        UsbPads.Connection.inputReport = neutralReport();
        UsbDevice dev = UsbPads.gameSirYellow(usbName());
        GameSirHidController controller = newController(dev, 17);
        controller.zeroRetryBackoffMs = 20L;
        assertTrue(controller.start());
        UsbPads.await(() -> listener.has("added"));

        byte[] active = GameSirHidController.buildRumbleReport((short) 0xFFFF, (short) 0x4000);
        byte[] zero = GameSirHidController.buildRumbleReport((short) 0, (short) 0);
        controller.rumble((short) 0xFFFF, (short) 0x4000);
        UsbPads.await(() -> countReports(active) >= 1);

        // Short zero transfer fails; worker must retain obligation and retry with backoff.
        UsbPads.Connection.outputResult = 10;
        controller.rumble((short) 0, (short) 0);
        UsbPads.await(() -> countReports(zero) >= 2);

        // Extend retry backoff and synchronize on the worker actually parking with the long
        // deadline before restoring OUTPUT_NORMAL and calling stop(); only performFinalCleanup()
        // on the "USB controller" worker can emit the succeeding final zero report.
        controller.zeroRetryBackoffMs = 60_000L;
        Thread writer = ReflectionHelpers.getField(controller, "outputThread");
        UsbPads.await(() -> {
            long retryAt = ReflectionHelpers.getField(controller, "zeroRetryAtNs");
            return retryAt - System.nanoTime() > TimeUnit.SECONDS.toNanos(30)
                    && writer.getState() == Thread.State.TIMED_WAITING;
        });
        long zerosBeforeStop = countReports(zero);

        UsbPads.Connection.outputResult = UsbPads.Connection.OUTPUT_NORMAL;
        controller.stop();
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1 && listener.has("removed"));
        assertEquals("expected performFinalCleanup() to emit exactly one final zero before release",
                zerosBeforeStop + 1, countReports(zero));
        List<byte[]> outputs = new ArrayList<>(UsbPads.Connection.outputs);
        assertArrayEquals(zero, outputs.get(outputs.size() - 1));
        assertEquals("final zero must come from USB controller cleanup worker",
                "USB controller",
                UsbPads.Connection.outputThreads.get(UsbPads.Connection.outputThreads.size() - 1));
        assertTrue(UsbPads.Connection.outputsAtRelease >= outputs.size());
    }

    @Test
    public void duplicateZeroRequestsPreserveRetryBackoff() throws Exception {
        UsbPads.Connection.inputReport = neutralReport();
        UsbDevice dev = UsbPads.gameSirYellow(usbName());
        GameSirHidController controller = newController(dev, 18);
        controller.zeroRetryBackoffMs = 500L;
        assertTrue(controller.start());
        UsbPads.await(() -> listener.has("added"));

        byte[] active = GameSirHidController.buildRumbleReport((short) 0xFFFF, (short) 0x4000);
        byte[] zero = GameSirHidController.buildRumbleReport((short) 0, (short) 0);
        controller.rumble((short) 0xFFFF, (short) 0x4000);
        UsbPads.await(() -> countReports(active) >= 1);

        UsbPads.Connection.outputResult = -1;
        controller.rumble((short) 0, (short) 0);
        UsbPads.await(() -> countReports(zero) >= 1);

        // Repeated duplicate stop requests must not reset the 500 ms backoff window.
        for (int i = 0; i < 5; i++) {
            controller.rumble((short) 0, (short) 0);
            Thread.sleep(15L);
        }
        assertEquals("duplicate zeros must not bypass zeroRetryBackoffMs",
                1L, countReports(zero));

        UsbPads.Connection.outputResult = UsbPads.Connection.OUTPUT_NORMAL;
        controller.stop();
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1 && listener.has("removed"));
    }

    @Test
    public void classifierConsumesJoystickCountPerDongleAndSkipsAutoForwardedDongles() {
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean("checkbox_usb_driver", true)
                .putBoolean("checkbox_usb_bind_all", true)
                .commit();
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            UsbDevice padA = UsbPads.gameSirYellow(usbName());
            UsbDevice padB = UsbPads.gameSirYellow(usbName());
            ShadowUsbManager usbManager =
                    shadowOf((UsbManager) activity.get().getSystemService(Context.USB_SERVICE));
            usbManager.addOrUpdateUsbDevice(padA, true);
            usbManager.addOrUpdateUsbDevice(padB, true);
            // Two identical dongles, only ONE kernel joystick InputDevice plus two Interface 1 keyboards.
            addJoystickInputDevice(activity.get(), 80, 0x3537, 0x10B8);
            addKeyboardInputDevice(activity.get(), 81, 0x3537, 0x10B8);
            addKeyboardInputDevice(activity.get(), 82, 0x3537, 0x10B8);
            assertEquals("both identical dongles must be counted when only one has a kernel joystick",
                    0b11, (int) ControllerHandler.getAttachedControllerMask(activity.get()));

            // Auto-forwarding this VID/PID must exclude the remaining USB dongle from launch counting.
            activity.get().getSharedPreferences("usb_forwarding", Context.MODE_PRIVATE).edit()
                    .putStringSet("auto", Collections.singleton("3537:10b8")).commit();
            assertEquals("auto-forwarded USB dongles must not be counted by UsbDriverService",
                    0b01, (int) ControllerHandler.getAttachedControllerMask(activity.get()));
        } finally {
            app.getSharedPreferences("usb_forwarding", Context.MODE_PRIVATE).edit().clear().commit();
            PreferenceManager.getDefaultSharedPreferences(app).edit().clear().commit();
        }
    }

    private static void addJoystickInputDevice(Activity activity, int id, int vendor, int product) {
        InputDevice device = ShadowInputDevice.makeInputDeviceNamed("GameSir G7 Pro 8K");
        ReflectionHelpers.setField(device, "mVendorId", vendor);
        ReflectionHelpers.setField(device, "mProductId", product);
        ReflectionHelpers.setField(device, "mId", id);
        ReflectionHelpers.setField(device, "mDescriptor", "gamesir-joystick-" + id);
        ReflectionHelpers.setField(device, "mIsExternal", true);
        ReflectionHelpers.setField(device, "mSources",
                InputDevice.SOURCE_GAMEPAD | InputDevice.SOURCE_JOYSTICK);
        ReflectionHelpers.setField(device, "mKeyboardType", InputDevice.KEYBOARD_TYPE_NONE);
        ReflectionHelpers.setField(device, "mMotionRanges",
                new ArrayList<InputDevice.MotionRange>());
        for (int axis : new int[] {
                android.view.MotionEvent.AXIS_X,
                android.view.MotionEvent.AXIS_Y
        }) {
            ReflectionHelpers.callInstanceMethod(device, "addMotionRange",
                    ReflectionHelpers.ClassParameter.from(int.class, axis),
                    ReflectionHelpers.ClassParameter.from(int.class, InputDevice.SOURCE_JOYSTICK),
                    ReflectionHelpers.ClassParameter.from(float.class, -1f),
                    ReflectionHelpers.ClassParameter.from(float.class, 1f),
                    ReflectionHelpers.ClassParameter.from(float.class, 0f),
                    ReflectionHelpers.ClassParameter.from(float.class, 0f),
                    ReflectionHelpers.ClassParameter.from(float.class, 0f));
        }
        ShadowInputManager shadowInputManager =
                shadowOf((InputManager) activity.getSystemService(Context.INPUT_SERVICE));
        shadowInputManager.addInputDevice(device);
    }

    private static void addKeyboardInputDevice(Activity activity, int id, int vendor, int product) {
        InputDevice device = ShadowInputDevice.makeInputDeviceNamed("GameSir Interface 1 Keyboard");
        ReflectionHelpers.setField(device, "mVendorId", vendor);
        ReflectionHelpers.setField(device, "mProductId", product);
        ReflectionHelpers.setField(device, "mId", id);
        ReflectionHelpers.setField(device, "mDescriptor", "gamesir-interface-1-" + id);
        ReflectionHelpers.setField(device, "mIsExternal", true);
        ReflectionHelpers.setField(device, "mSources",
                InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_MOUSE);
        ReflectionHelpers.setField(device, "mKeyboardType", InputDevice.KEYBOARD_TYPE_ALPHABETIC);
        ReflectionHelpers.setField(device, "mMotionRanges",
                new ArrayList<InputDevice.MotionRange>());
        ShadowInputManager shadowInputManager =
                shadowOf((InputManager) activity.getSystemService(Context.INPUT_SERVICE));
        shadowInputManager.addInputDevice(device);
    }
}
