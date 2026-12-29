/**
 * Unit tests for {@link SteamController2026Driver}, {@link UsbDriverService} plug-and-play
 * claiming and Track 8C {@link com.limelight.binding.usb.UsbForwarding} arbitration,
 * {@link MoonBridge} {@code 0x5504}/{@code 0x5505} routing, {@code 0x5500_0008} attributes on
 * connect/reconnect, and {@code 0x40_0000} / {@code 0x4000} flag isolation.
 */
package com.limelight.binding.input.driver;

import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.hardware.usb.UsbConfiguration;
import android.hardware.usb.UsbConstants;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbDeviceConnection;
import android.hardware.usb.UsbEndpoint;
import android.hardware.usb.UsbInterface;
import android.hardware.usb.UsbManager;
import android.os.Looper;
import android.os.Parcelable;
import android.view.InputDevice;

import com.limelight.nvstream.NvConnectionListener;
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
import org.robolectric.android.controller.ServiceController;
import org.robolectric.annotation.Config;
import org.robolectric.shadow.api.Shadow;
import org.robolectric.shadows.ShadowInputDevice;
import org.robolectric.shadows.ShadowUsbManager;
import org.robolectric.util.ReflectionHelpers;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;
import static org.robolectric.util.ReflectionHelpers.ClassParameter.from;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class,
        shadows = {UsbPads.Connection.class, com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class SteamController2026DriverTest {
    private final Application app = RuntimeEnvironment.getApplication();
    private final UsbPads.Recorder listener = new UsbPads.Recorder();
    private ServiceController<UsbDriverService> service;

    @Before
    public void resetPads() {
        UsbPads.Connection.reset();
    }

    @After
    public void tearDown() {
        if (service != null) {
            service.destroy();
            service = null;
        }
        MoonBridge.cleanupBridge();
    }

    private ShadowUsbManager usbManager() {
        return shadowOf((UsbManager) app.getSystemService(Context.USB_SERVICE));
    }

    private static UsbEndpoint intEndpoint(int address, int maxPacket) {
        return ReflectionHelpers.callConstructor(UsbEndpoint.class,
                from(int.class, address),
                from(int.class, UsbConstants.USB_ENDPOINT_XFER_INT),
                from(int.class, maxPacket),
                from(int.class, 1));
    }

    private static UsbInterface hidInterface(int id, int subclass, int protocol, UsbEndpoint... endpoints) {
        UsbInterface iface = ReflectionHelpers.callConstructor(UsbInterface.class,
                from(int.class, id), from(int.class, 0), from(String.class, "sc26"),
                from(int.class, UsbConstants.USB_CLASS_HID),
                from(int.class, subclass), from(int.class, protocol));
        ReflectionHelpers.callInstanceMethod(iface, "setEndpoints", from(Parcelable[].class, endpoints));
        return iface;
    }

    private static UsbDevice sc26Device(String name, int productId) {
        UsbDevice dev = Shadow.newInstanceOf(UsbDevice.class);
        ReflectionHelpers.setField(dev, "mName", name);
        ReflectionHelpers.setField(dev, "mVendorId", SteamController2026Driver.VALVE_VENDOR_ID);
        ReflectionHelpers.setField(dev, "mProductId", productId);
        ReflectionHelpers.setField(dev, "mConfigurations", new UsbConfiguration[0]);
        // Interface 0 = boot mouse (must be skipped), Interface 2 = vendor HID controller.
        UsbInterface bootMouse = hidInterface(0, 1, 2, intEndpoint(0x81, 8));
        UsbInterface controllerIf = hidInterface(2, 0, 0, intEndpoint(0x83, 64), intEndpoint(0x03, 64));
        ReflectionHelpers.setField(dev, "mInterfaces", new UsbInterface[]{bootMouse, controllerIf});
        return dev;
    }

    // A CopyOnWriteArrayList iterator is stable, but a subList view expires on the next USB write.
    private static List<byte[]> reportsFrom(int start) {
        List<byte[]> snapshot = new ArrayList<>(UsbPads.Connection.controlOuts);
        return snapshot.subList(start, snapshot.size());
    }

    private static int countSent(byte[] featureReport) {
        int count = 0;
        for (byte[] sent : UsbPads.Connection.controlOuts) {
            if (java.util.Arrays.equals(sent, featureReport)) {
                count++;
            }
        }
        return count;
    }

    private static boolean writesSetting(byte[] featureReport, byte settingId) {
        if (featureReport.length < 3 || featureReport[1] != SteamController2026Driver.CMD_SET_SETTINGS_VALUES) {
            return false;
        }
        for (int at = 3; at + 3 <= 3 + featureReport[2] && at + 3 <= featureReport.length; at += 3) {
            if (featureReport[at] == settingId) {
                return true;
            }
        }
        return false;
    }

    private static InputDevice inputDevice(String name, int vendorId, int productId) {
        InputDevice device = ShadowInputDevice.makeInputDeviceNamed(name);
        ReflectionHelpers.setField(device, "mVendorId", vendorId);
        ReflectionHelpers.setField(device, "mProductId", productId);
        return device;
    }

    private static byte[] buildInputReport(int rawButtons, short lt, short rt,
                                           short lx, short ly, short rx, short ry,
                                           short lpx, short lpy, int lpp,
                                           short rpx, short rpy, int rpp,
                                           short gx, short gy, short gz) {
        ByteBuffer b = ByteBuffer.allocate(SteamController2026Driver.INPUT_REPORT_SIZE).order(ByteOrder.LITTLE_ENDIAN);
        b.put(SteamController2026Driver.INPUT_REPORT_ID);
        b.put((byte) 7); // sequence
        b.putInt(rawButtons);
        b.putShort(lt).putShort(rt);
        b.putShort(lx).putShort(ly).putShort(rx).putShort(ry);
        b.putShort(lpx).putShort(lpy).putShort((short) lpp);
        b.putShort(rpx).putShort(rpy).putShort((short) rpp);
        b.putInt(123456); // imu timestamp
        b.putShort((short) 0).putShort((short) 0).putShort((short) 16384); // accel +1g on Moonlight Y
        b.putShort(gx).putShort(gy).putShort(gz);
        b.putShort((short) 32767).putShort((short) 0).putShort((short) 0).putShort((short) 0);
        return b.array();
    }

    @Test
    public void detectsUsbAndPuckAndSkipsBootMouseInterface() {
        UsbDevice usb = sc26Device("/dev/bus/usb/001/020", SteamController2026Driver.PRODUCT_ID_USB);
        UsbDevice puck = sc26Device("/dev/bus/usb/001/021", SteamController2026Driver.PRODUCT_ID_PUCK);

        assertTrue(SteamController2026Driver.canClaimDevice(usb));
        assertTrue(SteamController2026Driver.canClaimDevice(puck));
        assertFalse(SteamController2026Driver.canClaimDevice(UsbPads.dualSense("/dev/bus/usb/001/022")));
        assertEquals(2, SteamController2026Driver.findHidInterface(usb).getId());
        assertEquals(SteamController2026Driver.LI_SCATTR_TRANSPORT_USB,
                SteamController2026Driver.transportForProductId(SteamController2026Driver.PRODUCT_ID_USB));
        assertEquals(SteamController2026Driver.LI_SCATTR_TRANSPORT_PUCK,
                SteamController2026Driver.transportForProductId(SteamController2026Driver.PRODUCT_ID_PUCK));

        // Zero new settings: plug-and-play claiming works even with legacy USB toggles off.
        PreferenceConfiguration defaults = new PreferenceConfiguration();
        defaults.usbDriver = false;
        defaults.usbDualSense = false;
        defaults.usbSwitchPro = false;
        assertTrue(UsbDriverService.shouldClaimDevice(app, usb, defaults));
        assertTrue(UsbDriverService.shouldClaimDevice(app, puck, defaults));
    }

    @Test
    public void builtInReceiverUsesOnlyControllerSlotsAndWaitsForACompleteReport() throws Exception {
        UsbDevice receiver = sc26Device("/dev/bus/usb/001/084", 0x1305);
        UsbInterface mouse = receiver.getInterface(0);
        UsbInterface first = receiver.getInterface(1);
        UsbInterface last = hidInterface(5, 0, 0, intEndpoint(0x86, 64));
        UsbInterface other = hidInterface(6, 0, 0, intEndpoint(0x87, 64));
        ReflectionHelpers.setField(receiver, "mInterfaces", new UsbInterface[]{mouse, other});
        assertFalse(SteamController2026Driver.canClaimDevice(receiver));
        ReflectionHelpers.setField(receiver, "mInterfaces", new UsbInterface[]{mouse, first, last, other});
        assertTrue(SteamController2026Driver.canClaimDevice(receiver));
        assertEquals(java.util.Arrays.asList(first, last), SteamController2026Driver.findHidInterfaces(receiver));
        assertEquals(SteamController2026Driver.LI_SCATTR_TRANSPORT_PUCK,
                SteamController2026Driver.transportForProductId(receiver.getProductId()));
        assertFalse(SteamController2026Driver.isPuckDevice(0x045e, 0x1305));

        byte[] report = wirelessState(SteamController2026Driver.SC26_BTN_A);
        report[0] = SteamController2026Driver.INPUT_REPORT_ID;
        SteamController2026Driver driver = new SteamController2026Driver(receiver,
                Shadow.newInstanceOf(UsbDeviceConnection.class), 6, listener);
        UsbPads.Connection.readGate = new java.util.concurrent.CountDownLatch(1);
        assertTrue(driver.start());
        try {
            UsbPads.await(UsbPads.Connection.readHeld::get);
            assertFalse(driver.handleReport(report, report.length - 1));
            byte[] partial = java.util.Arrays.copyOf(report, SteamController2026Driver.INPUT_REPORT_SIZE - 1);
            assertFalse(driver.handleReport(partial, partial.length));
            assertFalse(driver.isLinked());
            assertTrue(driver.handleReport(report, report.length));
            assertEquals(1, listener.count("added"));
            assertTrue(listener.has("state"));
        } finally {
            UsbPads.releaseReads();
            driver.stop();
            UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        }

        UsbDevice wired = sc26Device("/dev/bus/usb/001/085", SteamController2026Driver.PRODUCT_ID_USB);
        assertFalse(new SteamController2026Driver(wired, Shadow.newInstanceOf(UsbDeviceConnection.class),
                7, listener).handleReport(report, report.length));
    }

    @Test
    public void decodesInputDualTrackpadsMotionAndBatteryReports() {
        UsbDevice usb = sc26Device("/dev/bus/usb/001/023", SteamController2026Driver.PRODUCT_ID_USB);
        UsbDeviceConnection conn = Shadow.newInstanceOf(UsbDeviceConnection.class);
        List<String> touches = new ArrayList<>();
        List<String> motions = new ArrayList<>();
        AtomicInteger lastButtons = new AtomicInteger();
        AtomicReference<String> lastBattery = new AtomicReference<>();

        UsbDriverListener spy = new UsbDriverListener() {
            @Override public void reportControllerState(int id, int buttons, float lx, float ly, float rx, float ry, float lt, float rt) {
                lastButtons.set(buttons);
            }
            @Override public void reportControllerTouch(int id, byte eventType, int pointerId, float x, float y, float p) {
                touches.add("0:" + eventType + ":" + pointerId);
            }
            @Override public void reportControllerTouch(int id, byte eventType, byte touchpad, int pointerId, float x, float y, float p) {
                touches.add(touchpad + ":" + eventType + ":" + pointerId);
            }
            @Override public void reportControllerMotion(int id, byte motionType, float x, float y, float z) {
                motions.add(motionType + ":" + Math.round(x) + ":" + Math.round(y) + ":" + Math.round(z));
            }
            @Override public void reportControllerBattery(int id, byte state, byte pct) {
                lastBattery.set(state + ":" + pct);
            }
            @Override public void deviceRemoved(AbstractController controller) {}
            @Override public void deviceAdded(AbstractController controller) {}
        };

        SteamController2026Driver driver = new SteamController2026Driver(usb, conn, 4, spy);
        assertEquals(MoonBridge.LI_CTYPE_STEAM, driver.getType());
        assertNotEquals(0, driver.getCapabilities() & SteamController2026Driver.LI_CCAP_STEAM_ATTRIBUTES);
        assertNotEquals(0, driver.getCapabilities() & SteamController2026Driver.LI_CCAP_STEAM_HAPTIC);
        assertNotEquals(0, driver.getCapabilities() & SteamController2026Driver.LI_CCAP_STEAM_SETTINGS);
        assertNotEquals(0, driver.getCapabilities() & MoonBridge.LI_CCAP_DUAL_TOUCHPAD);

        int rawButtons = SteamController2026Driver.SC26_BTN_A
                | SteamController2026Driver.SC26_BTN_R4
                | SteamController2026Driver.SC26_BTN_LEFT_GRIP_TOUCH
                | SteamController2026Driver.SC26_BTN_LEFT_STICK_TOUCH
                | SteamController2026Driver.SC26_BTN_LEFT_PAD_TOUCH
                | SteamController2026Driver.SC26_BTN_RIGHT_PAD_TOUCH
                | SteamController2026Driver.SC26_BTN_RIGHT_TRIGGER_CLICK;
        byte[] report = buildInputReport(
                rawButtons, (short) 32767, (short) 0,
                (short) 16384, (short) -16384, (short) 0, (short) 0,
                (short) -16384, (short) 16384, 16384,
                (short) 16384, (short) -16384, 24000,
                (short) 16384, (short) -8192, (short) 0);

        // Motion off initially: no motion reports emitted.
        driver.handleReport(report, report.length);
        assertEquals(
                ControllerPacket.A_FLAG
                        | ControllerPacket.PADDLE1_FLAG
                        | SteamController2026Driver.LEFT_GRIP_TOUCH_FLAG
                        | SteamController2026Driver.LEFT_STICK_TOUCH_FLAG
                        | SteamController2026Driver.RIGHT_TRIGGER_CLICK_FLAG,
                lastButtons.get());
        assertTrue(touches.contains("0:" + MoonBridge.LI_TOUCH_EVENT_DOWN + ":0"));
        assertTrue(touches.contains("1:" + MoonBridge.LI_TOUCH_EVENT_DOWN + ":1"));
        assertTrue(motions.isEmpty());

        // Enable gyro and accel at 250 Hz, then re-deliver input report.
        driver.setMotionEventState(MoonBridge.LI_MOTION_TYPE_ACCEL, (short) 250);
        driver.setMotionEventState(MoonBridge.LI_MOTION_TYPE_GYRO, (short) 250);
        driver.handleReport(report, report.length);
        assertTrue(motions.contains(MoonBridge.LI_MOTION_TYPE_ACCEL + ":0:10:0"));
        assertTrue(motions.contains(MoonBridge.LI_MOTION_TYPE_GYRO + ":1000:0:500"));

        // Battery report 0x43.
        byte[] batt = new byte[SteamController2026Driver.BATTERY_REPORT_SIZE];
        batt[0] = SteamController2026Driver.BATTERY_REPORT_ID;
        batt[1] = 2; // charging
        batt[2] = 75;
        driver.handleReport(batt, batt.length);
        assertEquals(MoonBridge.LI_BATTERY_STATE_CHARGING + ":75", lastBattery.get());
    }

    @Test
    public void buildsSteamAttributesPacket0x55000008AndRebuildsPerSlotOnReconnect() {
        byte[] attrReply = new byte[SteamController2026Driver.FEATURE_REPORT_SIZE];
        attrReply[0] = SteamController2026Driver.FEATURES_REPORT_ID;
        attrReply[1] = SteamController2026Driver.CMD_GET_ATTRIBUTES_VALUES;
        attrReply[2] = 15;
        ByteBuffer.wrap(attrReply, 3, 15).order(ByteOrder.LITTLE_ENDIAN)
                .put(SteamController2026Driver.ATTR_FIRMWARE_BUILD_TIME).putInt(0x6A4D_85E3)
                .put(SteamController2026Driver.ATTR_BOOTLOADER_BUILD_TIME).putInt(0x68D2_F92E)
                .put(SteamController2026Driver.ATTR_BOARD_REVISION).putInt(74);

        byte[] devInfo = new byte[SteamController2026Driver.FEATURE_REPORT_SIZE];
        devInfo[0] = SteamController2026Driver.FEATURES_REPORT_ID;
        devInfo[1] = SteamController2026Driver.CMD_GET_DEVICE_INFO;
        devInfo[2] = 41;
        devInfo[3] = 0;
        byte[] buildId = "26e1f7ef1955".getBytes(StandardCharsets.US_ASCII);
        System.arraycopy(buildId, 0, devInfo, 12, buildId.length);
        byte[] unit = "FXA2026".getBytes(StandardCharsets.US_ASCII);
        System.arraycopy(unit, 0, devInfo, 28, unit.length);

        byte[] boardReply = new byte[SteamController2026Driver.FEATURE_REPORT_SIZE];
        boardReply[0] = SteamController2026Driver.FEATURES_REPORT_ID;
        boardReply[1] = SteamController2026Driver.CMD_GET_STRING_ATTRIBUTE;
        boardReply[2] = 20;
        boardReply[3] = SteamController2026Driver.STRING_ATTR_BOARD_SERIAL;
        byte[] board = "BX2026".getBytes(StandardCharsets.US_ASCII);
        System.arraycopy(board, 0, boardReply, 4, board.length);

        byte[] pkt = SteamController2026Driver.buildAttributesPacket(
                (byte) 3, SteamController2026Driver.LI_SCATTR_TRANSPORT_PUCK,
                attrReply, devInfo, null, boardReply);
        assertEquals(SteamController2026Driver.STEAM_ATTRIBUTES_BYTES, pkt.length);
        ByteBuffer view = ByteBuffer.wrap(pkt);
        assertEquals(80, view.order(ByteOrder.BIG_ENDIAN).getInt(0));
        view.order(ByteOrder.LITTLE_ENDIAN);
        assertEquals(SteamController2026Driver.STEAM_ATTRIBUTES_MAGIC, view.getInt(4));
        assertEquals((byte) 3, pkt[8]);
        assertEquals(SteamController2026Driver.LI_SCATTR_TRANSPORT_PUCK, pkt[9]);
        assertEquals(0x6A4D_85E3, view.getInt(12));
        assertEquals(0x68D2_F92E, view.getInt(16));
        assertEquals(74, view.getInt(20));
        assertEquals("26e1f7ef1955", new String(pkt, 36, 12, StandardCharsets.US_ASCII));
        assertEquals("FXA2026", new String(pkt, 52, 7, StandardCharsets.US_ASCII));
        assertEquals("BX2026", new String(pkt, 68, 6, StandardCharsets.US_ASCII));
    }

    @Test
    public void hasValidAttributesChecksValidMaskNotFirmwareBuildTime() {
        // valid_mask != 0 with firmware_build_time == 0 (e.g. only board serial or board revision present) must be valid.
        byte[] boardReply = new byte[SteamController2026Driver.FEATURE_REPORT_SIZE];
        boardReply[0] = SteamController2026Driver.FEATURES_REPORT_ID;
        boardReply[1] = SteamController2026Driver.CMD_GET_STRING_ATTRIBUTE;
        boardReply[2] = 20;
        boardReply[3] = SteamController2026Driver.STRING_ATTR_BOARD_SERIAL;
        byte[] board = "BX2026".getBytes(StandardCharsets.US_ASCII);
        System.arraycopy(board, 0, boardReply, 4, board.length);

        byte[] serialOnly = SteamController2026Driver.buildAttributesPacket(
                (byte) 0, SteamController2026Driver.LI_SCATTR_TRANSPORT_USB,
                null, null, null, boardReply);
        assertEquals(0, ByteBuffer.wrap(serialOnly).order(ByteOrder.LITTLE_ENDIAN).getInt(12));
        assertEquals(SteamController2026Driver.LI_SCATTR_SERIALS, serialOnly[10]);
        assertTrue("valid_mask != 0 with fwBuildTime == 0 must be valid",
                SteamController2026Driver.hasValidAttributes(serialOnly));

        // valid_mask == 0 must be invalid even if firmware_build_time bytes were non-zero.
        byte[] empty = SteamController2026Driver.buildAttributesPacket(
                (byte) 0, SteamController2026Driver.LI_SCATTR_TRANSPORT_USB,
                null, null, null, null);
        assertEquals(0, empty[10]);
        assertFalse(SteamController2026Driver.hasValidAttributes(empty));
        ByteBuffer.wrap(empty).order(ByteOrder.LITTLE_ENDIAN).putInt(12, 0x12345678);
        assertFalse("valid_mask == 0 must be invalid regardless of fwBuildTime",
                SteamController2026Driver.hasValidAttributes(empty));
        assertFalse(SteamController2026Driver.hasValidAttributes(null));
        assertFalse(SteamController2026Driver.hasValidAttributes(new byte[16]));
    }

    @Test
    public void buildStringAttributeRequestSetsWireLength0x15AndTag() {
        byte[] unitReq = SteamController2026Driver.buildStringAttributeRequest(
                SteamController2026Driver.STRING_ATTR_UNIT_SERIAL);
        assertEquals(SteamController2026Driver.FEATURE_REPORT_SIZE, unitReq.length);
        assertEquals(SteamController2026Driver.FEATURES_REPORT_ID, unitReq[0]);
        assertEquals(SteamController2026Driver.CMD_GET_STRING_ATTRIBUTE, unitReq[1]);
        assertEquals((byte) SteamController2026Driver.STRING_ATTRIBUTE_REQUEST_LENGTH, unitReq[2]);
        assertEquals((byte) 0x15, unitReq[2]);
        assertEquals(SteamController2026Driver.STRING_ATTR_UNIT_SERIAL, unitReq[3]);
        for (int i = 4; i < unitReq.length; i++) {
            assertEquals("Padding byte " + i + " must be zero", 0, unitReq[i]);
        }

        byte[] boardReq = SteamController2026Driver.buildStringAttributeRequest(
                SteamController2026Driver.STRING_ATTR_BOARD_SERIAL);
        assertEquals((byte) 0x15, boardReq[2]);
        assertEquals(SteamController2026Driver.STRING_ATTR_BOARD_SERIAL, boardReq[3]);
    }

    @Test
    public void stopDoesNotCloseConnectionWhileReadLoopIsBlocked() throws Exception {
        UsbPads.Connection.inputReport = buildInputReport(
                0, (short) 0, (short) 0, (short) 0, (short) 0, (short) 0, (short) 0,
                (short) 0, (short) 0, 0, (short) 0, (short) 0, 0, (short) 0, (short) 0, (short) 0);
        UsbDevice usb = sc26Device("/dev/bus/usb/001/030", SteamController2026Driver.PRODUCT_ID_USB);
        UsbDeviceConnection conn = Shadow.newInstanceOf(UsbDeviceConnection.class);
        SteamController2026Driver driver = new SteamController2026Driver(usb, conn, 5, listener);
        assertTrue("Default stop join timeout must exceed READ_TIMEOUT_MS",
                driver.stopJoinTimeoutMs >= 1500L);
        driver.stopJoinTimeoutMs = 50L;

        assertTrue(driver.start());
        UsbPads.await(() -> listener.has("added") && listener.has("state"));
        UsbPads.holdReads();

        driver.stop();
        // Wait for stop()'s USB worker to finish after the join timeout expires.
        UsbPads.await(() -> listener.has("removed"));
        assertTrue("readLoop must still be blocked in bulkTransfer", UsbPads.Connection.readHeld.get());
        assertEquals("Connection must not be closed while bulkTransfer is active",
                0, UsbPads.Connection.closes.get());
        assertEquals("Interface must not be released while bulkTransfer is active",
                0, UsbPads.Connection.releases.get());
        assertFalse("Connection was closed under a USB read", UsbPads.Connection.closedDuringRead);

        // Once bulkTransfer returns, readLoop's finally closes the connection cleanly.
        UsbPads.releaseReads();
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        assertFalse("Connection was closed under a USB read", UsbPads.Connection.closedDuringRead);
        assertEquals(1, UsbPads.Connection.releases.get());
        assertEquals(1, UsbPads.Connection.closes.get());
    }

    @Test
    public void routes0x5504And0x5505ThroughMoonBridgeToDriver() throws Exception {
        UsbPads.Connection.inputReport = buildInputReport(
                0, (short) 0, (short) 0, (short) 0, (short) 0, (short) 0, (short) 0,
                (short) 0, (short) 0, 0, (short) 0, (short) 0, 0, (short) 0, (short) 0, (short) 0);
        UsbDevice usb = sc26Device("/dev/bus/usb/001/024", SteamController2026Driver.PRODUCT_ID_USB);
        UsbDeviceConnection conn = Shadow.newInstanceOf(UsbDeviceConnection.class);
        SteamController2026Driver driver = new SteamController2026Driver(usb, conn, 1, listener);
        assertTrue(driver.start());
        try {
            // When hardware feature probes return zero valid fields, readSteamAttributesPacket returns null
            // so Issue #90's host virtual_attributes guard stays intact.
            assertNull(driver.readSteamAttributesPacket((byte) 2));

            // Route 0x5504 & 0x5505 through MoonBridge's bridgeCl* callbacks off-thread to the driver.
            MoonBridge.setupBridge(null, null, new NvConnectionListener() {
                @Override public void stageStarting(String stage) {}
                @Override public void stageComplete(String stage) {}
                @Override public void stageFailed(String stage, int portFlags, int errorCode) {}
                @Override public void connectionStarted() {}
                @Override public void connectionTerminated(int errorCode) {}
                @Override public void connectionStatusUpdate(int connectionStatus) {}
                @Override public void displayMessage(String message) {}
                @Override public void displayTransientMessage(String message) {}
                @Override public void rumble(short controllerNumber, short lowFreqMotor, short highFreqMotor) {}
                @Override public void rumbleTriggers(short controllerNumber, short leftTrigger, short rightTrigger) {}
                @Override public void setHdrMode(boolean enabled, byte[] hdrMetadata) {}
                @Override public void setMotionEventState(short controllerNumber, byte motionType, short reportRateHz) {}
                @Override public void setControllerLED(short controllerNumber, byte r, byte g, byte b) {}
                @Override public void steamHaptic(short controllerNumber, byte[] report) {
                    if (controllerNumber == 0) driver.steamHaptic(report);
                }
                @Override public void steamSettings(short controllerNumber, byte command, byte[] triples) {
                    if (controllerNumber == 0) driver.steamSettings(command, triples);
                }
            }, () -> false);

            String callerThread = Thread.currentThread().getName();
            int controlsBefore = UsbPads.Connection.controlsEnded.get();
            byte[] haptic = new byte[]{(byte) 0x82, 0, 2, (byte) 0xFA};
            MoonBridge.bridgeClSteamHaptic((short) 0, haptic);
            UsbPads.await(() -> UsbPads.Connection.outputs.size() == 1);
            assertArrayEquals(haptic, UsbPads.Connection.outputs.get(0));
            assertFalse("steamHaptic must run off the caller thread",
                    UsbPads.Connection.outputThreads.contains(callerThread));

            // Malformed haptic report ID or length is dropped cleanly.
            MoonBridge.bridgeClSteamHaptic((short) 0, new byte[]{(byte) 0x80, 1, 2});
            assertEquals(1, UsbPads.Connection.outputs.size());

            // 0x5505 settings write dispatches HID feature SET_REPORT asynchronously on outputThread.
            byte[] hostSetting = {45, 0x34, 0x12};
            MoonBridge.bridgeClSteamSettings((short) 0, SteamController2026Driver.CMD_SET_SETTINGS_VALUES,
                    hostSetting);
            UsbPads.await(() -> UsbPads.Connection.controlsEnded.get() > controlsBefore);
            UsbPads.await(() -> countSent(SteamController2026Driver.encodeSettingsFeatureReport(
                    SteamController2026Driver.CMD_SET_SETTINGS_VALUES, hostSetting)) == 1);

            // setMotionEventState queues IMU mode enable asynchronously off the caller thread.
            int controlsBeforeMotion = UsbPads.Connection.controlsEnded.get();
            driver.setMotionEventState(MoonBridge.LI_MOTION_TYPE_GYRO, (short) 250);
            UsbPads.await(() -> UsbPads.Connection.controlsEnded.get() > controlsBeforeMotion);
        } finally {
            MoonBridge.setupBridge(null, null, null, null);
            driver.stop();
            UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        }
    }

    @Test
    public void standardMoonlightRumbleSendsAndRefreshes0x80UntilZeroOrSteamHapticActive() throws Exception {
        UsbPads.Connection.inputReport = buildInputReport(
                0, (short) 0, (short) 0, (short) 0, (short) 0, (short) 0, (short) 0,
                (short) 0, (short) 0, 0, (short) 0, (short) 0, 0, (short) 0, (short) 0, (short) 0);
        UsbDevice usb = sc26Device("/dev/bus/usb/001/029", SteamController2026Driver.PRODUCT_ID_USB);
        UsbDeviceConnection conn = Shadow.newInstanceOf(UsbDeviceConnection.class);
        SteamController2026Driver driver = new SteamController2026Driver(usb, conn, 2, listener);
        driver.rumbleRefreshMs = 25L;
        assertTrue(driver.start());
        try {
            byte[] expectedActive = new byte[] {
                    (byte) 0x80, 0, (byte) 0xFF, (byte) 0xFF,
                    0x34, 0x12, 0, (byte) 0xCD, (byte) 0xAB, 0
            };
            assertArrayEquals(expectedActive,
                    SteamController2026Driver.buildRumbleReport((short) 0x1234, (short) 0xABCD));

            driver.rumble((short) 0x1234, (short) 0xABCD);
            UsbPads.await(() -> UsbPads.Connection.outputs.size() >= 2);
            assertArrayEquals("Initial 0x80 rumble packet", expectedActive, UsbPads.Connection.outputs.get(0));
            assertArrayEquals("Refreshed 0x80 rumble packet", expectedActive, UsbPads.Connection.outputs.get(1));

            // Clearing rumble sends a single zero 0x80 report and stops refreshing.
            byte[] expectedZero = new byte[] {
                    (byte) 0x80, 0, (byte) 0xFF, (byte) 0xFF, 0, 0, 0, 0, 0, 0
            };
            driver.rumble((short) 0, (short) 0);
            UsbPads.await(() -> !UsbPads.Connection.outputs.isEmpty()
                    && java.util.Arrays.equals(expectedZero,
                    UsbPads.Connection.outputs.get(UsbPads.Connection.outputs.size() - 1)));
            int countAfterZero = UsbPads.Connection.outputs.size();
            Thread.sleep(70);
            assertEquals("Rumble refresh must stop after (0, 0)", countAfterZero, UsbPads.Connection.outputs.size());

            // Once native 0x5504 steamHaptic is active, fallback rumble is suppressed.
            byte[] nativeHaptic = new byte[] {(byte) 0x82, 0, 2, (byte) 0xFA};
            driver.steamHaptic(nativeHaptic);
            UsbPads.await(() -> !UsbPads.Connection.outputs.isEmpty()
                    && java.util.Arrays.equals(nativeHaptic,
                    UsbPads.Connection.outputs.get(UsbPads.Connection.outputs.size() - 1)));
            int countAfterNative = UsbPads.Connection.outputs.size();
            driver.rumble((short) 0x5555, (short) 0x6666);
            Thread.sleep(70);
            assertEquals("Standard rumble must stay suppressed once 0x5504 steamHaptic is active",
                    countAfterNative, UsbPads.Connection.outputs.size());
        } finally {
            driver.stop();
            UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        }
    }

    // The controller stops by itself after about 50 ms, so a slower refresh turns a rumble into pulses.
    @Test
    public void aLongRumbleIsRefreshedBeforeTheControllerStopsIt() throws Exception {
        assertTrue(SteamController2026Driver.RUMBLE_REFRESH_MS < 50L);
        UsbPads.Connection.inputReport = buildInputReport(
                0, (short) 0, (short) 0, (short) 0, (short) 0, (short) 0, (short) 0,
                (short) 0, (short) 0, 0, (short) 0, (short) 0, 0, (short) 0, (short) 0, (short) 0);
        UsbDevice usb = sc26Device("/dev/bus/usb/001/037", SteamController2026Driver.PRODUCT_ID_USB);
        UsbDeviceConnection conn = Shadow.newInstanceOf(UsbDeviceConnection.class);
        SteamController2026Driver driver = new SteamController2026Driver(usb, conn, 10, listener);
        assertTrue(driver.start());
        try {
            driver.rumble((short) 0x1234, (short) 0x2345);
            UsbPads.await(() -> !UsbPads.Connection.outputs.isEmpty());
            int first = UsbPads.Connection.outputs.size();
            long startedNs = System.nanoTime();
            UsbPads.await(() -> UsbPads.Connection.outputs.size() >= first + 10);
            long averageMs = (System.nanoTime() - startedNs) / 10_000_000L;
            assertTrue("refreshed every " + averageMs + " ms", averageMs < 80L);
        } finally {
            driver.stop();
            UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        }
    }

    // A PC that falls silent during a rumble never sends the zero that stops it.
    @Test
    public void aRumbleTheHostNeverStopsEndsByItself() throws Exception {
        UsbPads.Connection.inputReport = buildInputReport(
                0, (short) 0, (short) 0, (short) 0, (short) 0, (short) 0, (short) 0,
                (short) 0, (short) 0, 0, (short) 0, (short) 0, 0, (short) 0, (short) 0, (short) 0);
        UsbDevice usb = sc26Device("/dev/bus/usb/001/038", SteamController2026Driver.PRODUCT_ID_USB);
        UsbDeviceConnection conn = Shadow.newInstanceOf(UsbDeviceConnection.class);
        SteamController2026Driver driver = new SteamController2026Driver(usb, conn, 11, listener);
        driver.rumbleRefreshMs = 10L;
        driver.rumbleLimitMs = 100L;
        assertTrue(driver.start());
        try {
            byte[] off = SteamController2026Driver.buildRumbleReport((short) 0, (short) 0);
            driver.rumble((short) 0x1234, (short) 0x2345);
            UsbPads.await(() -> UsbPads.Connection.outputs.size() > 1
                    && java.util.Arrays.equals(off,
                    UsbPads.Connection.outputs.get(UsbPads.Connection.outputs.size() - 1)));
            int sent = UsbPads.Connection.outputs.size();
            Thread.sleep(80L);
            assertEquals("nothing is refreshed after the end", sent, UsbPads.Connection.outputs.size());
        } finally {
            driver.stop();
            UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        }
    }

    @Test
    public void readLoopFastFailDisconnectExitsCleanlyAndNotifiesRemoved() throws Exception {
        // Leaving inputReport == null causes bulkTransfer to fail fast (-1 in ~4 ms),
        // simulating USB unplug/error. readLoop must break and invoke stop() instead of spinning.
        UsbPads.Connection.inputReport = null;
        UsbDevice usb = sc26Device("/dev/bus/usb/001/027", SteamController2026Driver.PRODUCT_ID_USB);
        UsbDeviceConnection conn = Shadow.newInstanceOf(UsbDeviceConnection.class);
        SteamController2026Driver driver = new SteamController2026Driver(usb, conn, 2, listener);
        assertTrue(driver.start());
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1 && listener.has("removed"));
        assertEquals(1, UsbPads.Connection.releases.get());
        assertEquals(1, UsbPads.Connection.closes.get());
    }

    @Test
    public void concurrentStopDuringStartProbeNeverLeaksThreadOrNotifiesAdded() throws Exception {
        UsbPads.Connection.inputReport = buildInputReport(
                0, (short) 0, (short) 0, (short) 0, (short) 0, (short) 0, (short) 0,
                (short) 0, (short) 0, 0, (short) 0, (short) 0, 0, (short) 0, (short) 0, (short) 0);
        UsbPads.Connection.controlGate = new java.util.concurrent.CountDownLatch(1);
        UsbPads.Connection.holdControls = true;
        UsbDevice usb = sc26Device("/dev/bus/usb/001/028", SteamController2026Driver.PRODUCT_ID_USB);
        UsbDeviceConnection conn = Shadow.newInstanceOf(UsbDeviceConnection.class);
        SteamController2026Driver driver = new SteamController2026Driver(usb, conn, 3, listener);

        java.util.concurrent.atomic.AtomicBoolean startResult = new java.util.concurrent.atomic.AtomicBoolean(true);
        Thread starter = new Thread(() -> startResult.set(driver.start()), "test-sc26-starter");
        starter.start();
        UsbPads.await(UsbPads.Connection.controlHeld::get);

        // Stop races while start() is blocked in feature probing.
        driver.stop();
        UsbPads.Connection.controlGate.countDown();
        starter.join(2000);
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);

        assertFalse("start() must return false when stopped mid-probe", startResult.get());
        assertFalse("must never notify deviceAdded after stop", listener.has("added"));
        assertEquals(1, UsbPads.Connection.closes.get());
        assertEquals(0, UsbPads.Connection.readsStarted.get());
    }

    @Test
    public void badStringAttributeDoesNotClobberValidDeviceInfoSerialAndMotionPacesBelow250Hz() {
        byte[] devInfo = new byte[SteamController2026Driver.FEATURE_REPORT_SIZE];
        devInfo[0] = SteamController2026Driver.FEATURES_REPORT_ID;
        devInfo[1] = SteamController2026Driver.CMD_GET_DEVICE_INFO;
        devInfo[2] = 48;
        byte[] good = "GOOD01".getBytes(StandardCharsets.US_ASCII);
        System.arraycopy(good, 0, devInfo, 28, good.length);

        // Follow-up 0xAE string attribute reply with non-printable ASCII must NOT clobber GOOD01.
        byte[] badUnitReply = new byte[SteamController2026Driver.FEATURE_REPORT_SIZE];
        badUnitReply[0] = SteamController2026Driver.FEATURES_REPORT_ID;
        badUnitReply[1] = SteamController2026Driver.CMD_GET_STRING_ATTRIBUTE;
        badUnitReply[2] = 7;
        badUnitReply[3] = SteamController2026Driver.STRING_ATTR_UNIT_SERIAL;
        badUnitReply[4] = 0x01; // non-printable control byte

        byte[] pkt = SteamController2026Driver.buildAttributesPacket(
                (byte) 0, SteamController2026Driver.LI_SCATTR_TRANSPORT_USB,
                null, devInfo, badUnitReply, null);
        assertEquals("GOOD01", new String(pkt, 52, 6, StandardCharsets.US_ASCII));

        // Motion rate pacing: 100 Hz (10 ms) throttles 4 ms HID reports to 2 emissions over 0/4/8/12 ms.
        UsbDevice usb = sc26Device("/dev/bus/usb/001/029", SteamController2026Driver.PRODUCT_ID_USB);
        UsbDeviceConnection conn = Shadow.newInstanceOf(UsbDeviceConnection.class);
        SteamController2026Driver driver = new SteamController2026Driver(usb, conn, 4, listener);
        driver.setMotionEventState(MoonBridge.LI_MOTION_TYPE_GYRO, (short) 100);
        byte[] report = buildInputReport(
                0, (short) 0, (short) 0, (short) 0, (short) 0, (short) 0, (short) 0,
                (short) 0, (short) 0, 0, (short) 0, (short) 0, 0, (short) 16384, (short) 0, (short) 0);
        long baseNs = 1_000_000_000L;
        for (long ms : new long[]{0L, 4L, 8L, 12L}) {
            driver.handleReportAt(report, report.length, baseNs + ms * 1_000_000L);
        }
        assertEquals(2, listener.count("motion"));
    }

    @Test
    public void isolates0x400000Switch2CButtonFromLeftGripTouchAndScopes0x4000() {
        int bit = SteamController2026Driver.LEFT_GRIP_TOUCH_FLAG;
        assertEquals(bit, SteamController2026Driver.SWITCH2_C_BUTTON_FLAG);
        assertEquals(0x0040_0000, bit);

        // Steam Controller keeps 0x40_0000 as LEFT_GRIP_TOUCH_FLAG even without ControllerIdentityVersion.
        assertEquals(bit | ControllerPacket.A_FLAG,
                SteamController2026Driver.filterButtonFlags(
                        MoonBridge.LI_CTYPE_STEAM, SteamController2026Driver.FULL_CAPABILITIES,
                        bit | ControllerPacket.A_FLAG, false));

        // Switch 2 (Nintendo) keeps 0x40_0000 only with ControllerIdentityVersion.
        assertEquals(ControllerPacket.A_FLAG,
                SteamController2026Driver.filterButtonFlags(
                        MoonBridge.LI_CTYPE_NINTENDO, MoonBridge.LI_CCAP_GYRO,
                        bit | ControllerPacket.A_FLAG, false));
        assertEquals(bit | ControllerPacket.A_FLAG,
                SteamController2026Driver.filterButtonFlags(
                        MoonBridge.LI_CTYPE_NINTENDO, MoonBridge.LI_CCAP_GYRO,
                        bit | ControllerPacket.A_FLAG, true));

        // Xbox / PlayStation without grip sense never leak 0x40_0000.
        assertEquals(ControllerPacket.B_FLAG,
                SteamController2026Driver.filterButtonFlags(
                        MoonBridge.LI_CTYPE_PS, MoonBridge.LI_CCAP_RUMBLE,
                        bit | ControllerPacket.B_FLAG, true));

        // 0x4000 scoping: Steam keeps LI_CCAP_STEAM_ATTRIBUTES; PS keeps speaker 0x4000 without Steam haptics/settings; Xbox drops 0x4000.
        assertEquals(SteamController2026Driver.FULL_CAPABILITIES,
                SteamController2026Driver.scopeCapabilities(MoonBridge.LI_CTYPE_STEAM, SteamController2026Driver.FULL_CAPABILITIES));
        short psDirty = (short) (0x4000 | SteamController2026Driver.LI_CCAP_STEAM_HAPTIC
                | SteamController2026Driver.LI_CCAP_STEAM_SETTINGS | MoonBridge.LI_CCAP_RUMBLE);
        assertEquals((short) (0x4000 | MoonBridge.LI_CCAP_RUMBLE),
                SteamController2026Driver.scopeCapabilities(MoonBridge.LI_CTYPE_PS, psDirty));
        assertEquals(0,
                SteamController2026Driver.scopeCapabilities(MoonBridge.LI_CTYPE_XBOX, SteamController2026Driver.FULL_CAPABILITIES)
                        & (SteamController2026Driver.LI_CCAP_STEAM_ATTRIBUTES
                        | SteamController2026Driver.LI_CCAP_STEAM_HAPTIC
                        | SteamController2026Driver.LI_CCAP_STEAM_SETTINGS));
    }

    @Test
    public void honorsUsbForwardingArbitrationYieldAndReclaimWithoutReplug() throws Exception {
        UsbPads.Connection.inputReport = buildInputReport(
                0, (short) 0, (short) 0, (short) 0, (short) 0, (short) 0, (short) 0,
                (short) 0, (short) 0, 0, (short) 0, (short) 0, 0, (short) 0, (short) 0, (short) 0);
        UsbDevice pad = sc26Device("/dev/bus/usb/001/026", SteamController2026Driver.PRODUCT_ID_USB);
        usbManager().addOrUpdateUsbDevice(pad, true);

        // Even with legacy USB toggles disabled, UsbDriverService claims SC26 plug-and-play.
        service = Robolectric.buildService(UsbDriverService.class).create();
        UsbDriverService.UsbDriverBinder binder = (UsbDriverService.UsbDriverBinder) service.get().onBind(new Intent());
        binder.setListener(listener);
        binder.start();
        UsbPads.await(() -> listener.has("added"));
        assertEquals(1, UsbPads.Connection.claims.get());

        // USB forwarding claims the device: local HID driver yields and releases immediately.
        UsbDriverService.releaseActiveDevice(pad);
        UsbDriverService.awaitDeviceRelease(pad, 2000);
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1 && listener.has("removed"));
        assertEquals(UsbPads.Connection.claims.get(), UsbPads.Connection.releases.get());

        // Stray attach broadcast while forwarded must not reclaim it.
        app.sendBroadcast(new Intent(UsbManager.ACTION_USB_DEVICE_ATTACHED).putExtra(UsbManager.EXTRA_DEVICE, pad));
        shadowOf(Looper.getMainLooper()).idleFor(1500, java.util.concurrent.TimeUnit.MILLISECONDS);
        assertEquals(1, UsbPads.Connection.claims.get());

        // Forwarding ends (detach or stream end): UsbDriverService reclaims without replug.
        UsbDriverService.onForwardingEnded(pad);
        shadowOf(Looper.getMainLooper()).idle();
        UsbPads.await(() -> UsbPads.Connection.claims.get() == 2);
        assertEquals(2, UsbPads.Connection.claims.get());
    }

    @Test
    public void stopRestoresDefaultSettingsMappingsLizardModeAndWatchdog() throws Exception {
        UsbPads.Connection.inputReport = buildInputReport(
                0, (short) 0, (short) 0, (short) 0, (short) 0, (short) 0, (short) 0,
                (short) 0, (short) 0, 0, (short) 0, (short) 0, 0, (short) 0, (short) 0, (short) 0);
        UsbDevice pad = sc26Device("/dev/bus/usb/001/031", SteamController2026Driver.PRODUCT_ID_PUCK);
        UsbDeviceConnection conn = Shadow.newInstanceOf(UsbDeviceConnection.class);
        SteamController2026Driver driver = new SteamController2026Driver(pad, conn, 5, listener);
        assertTrue(driver.start());
        UsbPads.await(() -> listener.has("added"));

        int beforeStop = UsbPads.Connection.controlOuts.size();
        driver.stop();
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1 && listener.has("removed"));

        List<byte[]> stopReports = reportsFrom(beforeStop);
        assertEquals("stop must send load-defaults, default-mappings, and restore-lizard reports",
                3, stopReports.size());
        assertEquals(SteamController2026Driver.CMD_LOAD_DEFAULT_SETTINGS, stopReports.get(0)[1]);
        assertEquals(SteamController2026Driver.CMD_SET_DEFAULT_DIGITAL_MAPPINGS, stopReports.get(1)[1]);
        assertArrayEquals(SteamController2026Driver.buildRestoreLizardSettingsReport(), stopReports.get(2));
        assertEquals(SteamController2026Driver.SETTING_LIZARD_MODE, stopReports.get(2)[3]);
        assertEquals(1, stopReports.get(2)[4]);
        assertEquals(SteamController2026Driver.SETTING_STEAM_WATCHDOG_ENABLE, stopReports.get(2)[9]);
        assertEquals(1, stopReports.get(2)[10]);
    }

    @Test
    public void resetAlreadyTakenByWriterCannotReachTheNextControllerOnThePuck() throws Exception {
        UsbDevice puck = sc26Device("/dev/bus/usb/001/083", SteamController2026Driver.PRODUCT_ID_PUCK);
        SteamController2026Driver driver = new SteamController2026Driver(puck,
                Shadow.newInstanceOf(UsbDeviceConnection.class), 6, listener);
        driver.watchdogRefreshMs = 60_000L;
        UsbPads.Connection.readGate = new java.util.concurrent.CountDownLatch(1);
        assertTrue(driver.start());
        try {
            UsbPads.await(UsbPads.Connection.readHeld::get);
            byte[] state = wirelessState(0);
            driver.handleReport(state, state.length);
            Thread writer = ReflectionHelpers.getField(driver, "outputThread");
            Object usbWriteLock = ReflectionHelpers.getField(driver, "usbWriteLock");
            synchronized (usbWriteLock) {
                driver.steamSettings(SteamController2026Driver.CMD_LOAD_DEFAULT_SETTINGS, new byte[0]);
                // Wait for the task to leave the queue and block on this very lock.
                UsbPads.await(() -> writer.getState() == Thread.State.BLOCKED);
                driver.handleReport(new byte[]{SteamController2026Driver.WIRELESS_EVENT_REPORT_ID,
                        SteamController2026Driver.WIRELESS_EVENT_DISCONNECT}, 2);
                driver.handleReport(state, state.length);
                assertEquals(2, listener.count("added"));
            }
            // The new controller can send output. Its write also fences the dequeued reset.
            driver.rumble((short) 1, (short) 2);
            UsbPads.await(() -> !UsbPads.Connection.outputs.isEmpty());
            assertArrayEquals(SteamController2026Driver.buildRumbleReport((short) 1, (short) 2),
                    UsbPads.Connection.outputs.get(0));
            assertEquals(0, countSent(SteamController2026Driver.buildFeatureRequest(
                    SteamController2026Driver.CMD_LOAD_DEFAULT_SETTINGS)));
        } finally {
            UsbPads.releaseReads();
            driver.stop();
            UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        }
    }

    @Test
    public void idlePuckStaysOpenWithoutAnnouncingUntilControllerLinksAndHandlesDisconnect() throws Exception {
        UsbDevice puck = sc26Device("/dev/bus/usb/001/032", SteamController2026Driver.PRODUCT_ID_PUCK);
        UsbDeviceConnection conn = Shadow.newInstanceOf(UsbDeviceConnection.class);
        SteamController2026Driver driver = new SteamController2026Driver(puck, conn, 6, listener);
        assertTrue(driver.isPuck());
        assertFalse("idle puck must start unlinked", driver.isLinked());

        // Hold reads so the puck stays open and idle without failing fast.
        UsbPads.Connection.readGate = new java.util.concurrent.CountDownLatch(1);
        assertTrue(driver.start());
        try {
            UsbPads.await(UsbPads.Connection.readHeld::get);
            assertFalse("idle puck must not announce before a controller links", listener.has("added"));
            assertFalse(driver.isLinked());
            assertEquals("idle puck must not send lizard-disable or attribute probes",
                    0, UsbPads.Connection.controlOuts.size());

            // Stray battery or disconnect report while idle keeps puck unlinked and silent.
            byte[] batt = new byte[SteamController2026Driver.BATTERY_REPORT_SIZE];
            batt[0] = SteamController2026Driver.BATTERY_REPORT_ID;
            batt[1] = 2;
            batt[2] = 80;
            driver.handleReport(batt, batt.length);
            driver.handleReport(new byte[]{
                    SteamController2026Driver.WIRELESS_EVENT_REPORT_ID,
                    SteamController2026Driver.WIRELESS_EVENT_DISCONNECT
            }, 2);
            assertFalse(driver.isLinked());
            assertFalse(listener.has("added"));
            assertFalse(listener.has("removed"));

            // Controller links via wireless 0x45 input report: transitions linked, probes, and announces.
            byte[] wirelessInput = new byte[SteamController2026Driver.INPUT_REPORT_WIRELESS_SIZE];
            wirelessInput[0] = SteamController2026Driver.INPUT_REPORT_WIRELESS_ID;
            ByteBuffer.wrap(wirelessInput, 2, 4).order(ByteOrder.LITTLE_ENDIAN)
                    .putInt(SteamController2026Driver.SC26_BTN_A);
            driver.handleReport(wirelessInput, wirelessInput.length);
            assertTrue(driver.isLinked());
            assertEquals(1, listener.count("added"));
            assertTrue(listener.has("state"));
            assertTrue("linking must disable lizard mode on hardware",
                    UsbPads.Connection.controlOuts.size() >= 2);

            // Wireless disconnect (0x46, 1) announces removal while keeping the USB puck open.
            driver.handleReport(new byte[]{
                    SteamController2026Driver.WIRELESS_EVENT_REPORT_ID,
                    SteamController2026Driver.WIRELESS_EVENT_DISCONNECT
            }, 2);
            assertFalse(driver.isLinked());
            assertTrue(driver.isPuckStillOpen());
            assertEquals(1, listener.count("removed"));
            assertEquals("USB puck handle must remain open across wireless disconnect",
                    0, UsbPads.Connection.closes.get());

            // Re-linking via 0x79 connect event announces again cleanly.
            driver.handleReport(new byte[]{
                    SteamController2026Driver.WIRELESS_EVENT_ALT_REPORT_ID,
                    SteamController2026Driver.WIRELESS_EVENT_CONNECT
            }, 2);
            assertTrue(driver.isLinked());
            assertEquals(2, listener.count("added"));
        } finally {
            UsbPads.releaseReads();
            driver.stop();
            UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        }
    }

    private static byte[] wirelessState(int buttons) {
        byte[] report = new byte[SteamController2026Driver.INPUT_REPORT_WIRELESS_SIZE];
        report[0] = SteamController2026Driver.INPUT_REPORT_WIRELESS_ID;
        ByteBuffer.wrap(report, 2, 4).order(ByteOrder.LITTLE_ENDIAN).putInt(buttons);
        return report;
    }

    @Test
    public void puckControllerThatStopsReportingIsReleasedAndAnnouncedAgainWhenItReports() throws Exception {
        UsbDevice puck = sc26Device("/dev/bus/usb/001/038", SteamController2026Driver.PRODUCT_ID_PUCK);
        UsbDeviceConnection conn = Shadow.newInstanceOf(UsbDeviceConnection.class);
        SteamController2026Driver driver = new SteamController2026Driver(puck, conn, 8, listener);
        // The test is the reader: the driver's own stays held in its first read.
        UsbPads.Connection.readGate = new java.util.concurrent.CountDownLatch(1);
        assertTrue(driver.start());
        try {
            UsbPads.await(UsbPads.Connection.readHeld::get);
            byte[] held = wirelessState(SteamController2026Driver.SC26_BTN_A);
            byte[] nothing = new byte[SteamController2026Driver.INPUT_REPORT_WIRELESS_SIZE];
            driver.onRead(held, held.length, 4);
            assertTrue(driver.isLinked());
            assertEquals(1, listener.count("added"));

            // A stream with reads that expire in between, and one read that came a minute late
            // (the device slept): it stays.
            for (int i = 0; i < 50; i++) {
                driver.onRead(nothing, 0, 1000);
                driver.onRead(nothing, 0, 1000);
                driver.onRead(held, held.length, 4);
            }
            driver.onRead(nothing, 0, 60_000);
            driver.onRead(nothing, 0, 1000);
            driver.onRead(held, held.length, 4);
            assertTrue(driver.isLinked());
            assertFalse(listener.has("removed"));

            // Its reports stop and the puck says nothing. Until three seconds have passed it
            // stays, then it is released as when the puck says so: removed, handle open.
            driver.onRead(nothing, 0, 1000);
            driver.onRead(nothing, 0, 1000);
            driver.onRead(nothing, 0, 999);
            assertTrue(driver.isLinked());
            assertFalse(listener.has("removed"));
            driver.onRead(nothing, 0, 1);
            assertFalse(driver.isLinked());
            assertEquals(1, listener.count("removed"));
            assertTrue(driver.isPuckStillOpen());
            assertEquals(0, UsbPads.Connection.closes.get());

            assertEquals(0, driver.buttonFlags);

            // It stays released while it is silent, and its next state report announces it
            // again, with lizard mode turned off again.
            for (int i = 0; i < 10; i++) {
                driver.onRead(nothing, 0, 1000);
            }
            assertEquals(1, listener.count("removed"));
            assertEquals(1, listener.count("added"));
            int probes = UsbPads.Connection.controlOuts.size();
            driver.onRead(held, held.length, 4);
            assertTrue(driver.isLinked());
            assertEquals(2, listener.count("added"));
            assertTrue(UsbPads.Connection.controlOuts.size() >= probes + 2);

            // What the puck says still counts at once, in both directions.
            byte[] left = {SteamController2026Driver.WIRELESS_EVENT_REPORT_ID,
                    SteamController2026Driver.WIRELESS_EVENT_DISCONNECT};
            byte[] back = {SteamController2026Driver.WIRELESS_EVENT_ALT_REPORT_ID,
                    SteamController2026Driver.WIRELESS_EVENT_CONNECT};
            driver.onRead(left, left.length, 4);
            assertFalse(driver.isLinked());
            assertEquals(2, listener.count("removed"));
            driver.onRead(back, back.length, 4);
            assertTrue(driver.isLinked());
            assertEquals(3, listener.count("added"));
            assertEquals("a connect event alone must not bring A back", 0, driver.buttonFlags);

            // One the puck announced that never sends a state report is released too.
            driver.onRead(nothing, 0, 1000);
            driver.onRead(nothing, 0, 1000);
            assertTrue(driver.isLinked());
            driver.onRead(nothing, 0, 1000);
            assertFalse(driver.isLinked());
            assertEquals(3, listener.count("removed"));
        } finally {
            UsbPads.releaseReads();
            driver.stop();
            UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        }
    }

    @Test
    public void controllerOnItsCableIsNotReleasedByReadsThatExpire() throws Exception {
        UsbDevice wired = sc26Device("/dev/bus/usb/001/039", SteamController2026Driver.PRODUCT_ID_USB);
        UsbDeviceConnection conn = Shadow.newInstanceOf(UsbDeviceConnection.class);
        SteamController2026Driver driver = new SteamController2026Driver(wired, conn, 9, listener);
        UsbPads.Connection.readGate = new java.util.concurrent.CountDownLatch(1);
        assertTrue(driver.start());
        try {
            UsbPads.await(UsbPads.Connection.readHeld::get);
            assertTrue(driver.isLinked());
            // A cable says when it is pulled: the read fails at once.
            for (int i = 0; i < 10; i++) {
                driver.onRead(new byte[SteamController2026Driver.INPUT_REPORT_SIZE], 0, 1000);
            }
            assertTrue(driver.isLinked());
            assertFalse(listener.has("removed"));
        } finally {
            UsbPads.releaseReads();
            driver.stop();
            UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        }
    }

    @Test
    public void idlePuckStopDoesNotNotifyRemovedOrRestoreLizardMode() throws Exception {
        UsbDevice puck = sc26Device("/dev/bus/usb/001/033", SteamController2026Driver.PRODUCT_ID_PUCK);
        UsbDeviceConnection conn = Shadow.newInstanceOf(UsbDeviceConnection.class);
        SteamController2026Driver driver = new SteamController2026Driver(puck, conn, 7, listener);
        UsbPads.Connection.readGate = new java.util.concurrent.CountDownLatch(1);
        assertTrue(driver.start());
        UsbPads.await(UsbPads.Connection.readHeld::get);

        UsbPads.Connection.inputReport = null;
        UsbPads.releaseReads();
        driver.stop();
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        assertFalse("idle puck must never call deviceAdded", listener.has("added"));
        assertFalse("idle puck must never call deviceRemoved", listener.has("removed"));
        assertEquals("idle puck must not send lizard restore reports on stop",
                0, UsbPads.Connection.controlOuts.size());
    }

    @Test
    public void puckConnectThenImmediateDisconnectBeforeMainThreadDispatchLeavesNoPhantomReadyController() throws Exception {
        UsbDevice puck = sc26Device("/dev/bus/usb/001/034", SteamController2026Driver.PRODUCT_ID_PUCK);
        usbManager().addOrUpdateUsbDevice(puck, true);
        UsbPads.Connection.readGate = new java.util.concurrent.CountDownLatch(1);

        service = Robolectric.buildService(UsbDriverService.class).create();
        UsbDriverService.UsbDriverBinder binder = (UsbDriverService.UsbDriverBinder) service.get().onBind(new Intent());
        binder.setListener(listener);
        binder.start();

        // Wait until the service has claimed and started the idle puck (keeping it open).
        UsbPads.await(UsbPads.Connection.readHeld::get);
        java.util.List<AbstractController> controllers = ReflectionHelpers.getField(service.get(), "controllers");
        java.util.Set<AbstractController> readyControllers = ReflectionHelpers.getField(service.get(), "readyControllers");
        assertEquals(1, controllers.size());
        SteamController2026Driver driver = (SteamController2026Driver) controllers.get(0);
        assertTrue(driver.isPuck());
        assertFalse(driver.isLinked());

        try {
            // Simulate wireless connect followed immediately by disconnect on the reader thread
            // BEFORE the main looper dispatches either posted runnable.
            driver.handleReport(new byte[]{
                    SteamController2026Driver.WIRELESS_EVENT_REPORT_ID,
                    SteamController2026Driver.WIRELESS_EVENT_CONNECT
            }, 2);
            assertTrue(driver.isLinked());
            driver.handleReport(new byte[]{
                    SteamController2026Driver.WIRELESS_EVENT_REPORT_ID,
                    SteamController2026Driver.WIRELESS_EVENT_DISCONNECT
            }, 2);
            assertFalse(driver.isLinked());
            assertTrue(driver.isPuckStillOpen());

            // Now drain the main looper (both queued deviceAdded and deviceRemoved runnables run).
            shadowOf(Looper.getMainLooper()).idle();

            assertTrue("puck stays claimed while USB handle is open", controllers.contains(driver));
            assertFalse("unlinked puck must NOT linger in readyControllers after connect/disconnect race",
                    readyControllers.contains(driver));
            assertEquals("unlinked puck must NOT be announced to listener on stale deviceAdded",
                    0, listener.count("added"));

            // Re-binding a fresh listener must NOT replay the idle puck as a phantom controller.
            UsbPads.Recorder rebindListener = new UsbPads.Recorder();
            binder.setListener(rebindListener);
            assertEquals("setListener replay must not announce an unlinked puck",
                    0, rebindListener.count("added"));
        } finally {
            UsbPads.releaseReads();
        }
    }

    @Test
    public void everyControllerOnOnePuckGetsItsOwnDriver() throws Exception {
        UsbDevice puck = sc26Device("/dev/bus/usb/001/037", SteamController2026Driver.PRODUCT_ID_PUCK);
        ReflectionHelpers.setField(puck, "mInterfaces", new UsbInterface[]{
                hidInterface(0, 1, 2, intEndpoint(0x81, 8)),
                hidInterface(2, 0, 0, intEndpoint(0x83, 64), intEndpoint(0x03, 64)),
                hidInterface(3, 0, 0, intEndpoint(0x84, 64), intEndpoint(0x04, 64)),
                hidInterface(4, 0, 0, intEndpoint(0x85, 64), intEndpoint(0x05, 64)),
                hidInterface(5, 0, 0, intEndpoint(0x86, 64), intEndpoint(0x06, 64)),
                hidInterface(6, 0, 0, intEndpoint(0x87, 64))});
        usbManager().addOrUpdateUsbDevice(puck, true);
        UsbPads.Connection.readGate = new java.util.concurrent.CountDownLatch(1);

        service = Robolectric.buildService(UsbDriverService.class).create();
        UsbDriverService.UsbDriverBinder binder = (UsbDriverService.UsbDriverBinder) service.get().onBind(new Intent());
        binder.setListener(listener);
        binder.start();
        UsbPads.await(() -> UsbPads.Connection.readsStarted.get() == 4);
        assertEquals(java.util.Arrays.asList(2, 3, 4, 5), UsbPads.Connection.claimedInterfaceIds);

        List<AbstractController> controllers = new ArrayList<>(
                ReflectionHelpers.<List<AbstractController>>getField(service.get(), "controllers"));
        assertEquals(4, controllers.size());
        byte[] connect = {
                SteamController2026Driver.WIRELESS_EVENT_REPORT_ID,
                SteamController2026Driver.WIRELESS_EVENT_CONNECT
        };
        // The second and fourth pairing slots, not the first.
        ((SteamController2026Driver) controllers.get(1)).handleReport(connect, 2);
        ((SteamController2026Driver) controllers.get(3)).handleReport(connect, 2);
        UsbPads.await(() -> listener.count("added") == 2);
        assertNotEquals(controllers.get(1).getControllerId(), controllers.get(3).getControllerId());

        // One of them switched off leaves the other one connected.
        ((SteamController2026Driver) controllers.get(1)).handleReport(new byte[]{
                SteamController2026Driver.WIRELESS_EVENT_REPORT_ID,
                SteamController2026Driver.WIRELESS_EVENT_DISCONNECT
        }, 2);
        UsbPads.await(() -> listener.count("removed") == 1);
        assertTrue(((SteamController2026Driver) controllers.get(3)).isLinked());

        // USB forwarding must wait until every interface is released, not only the last one.
        UsbDriverService.releaseActiveDevice(puck);
        assertFalse(UsbDriverService.awaitDeviceRelease(puck, 50));
        UsbPads.releaseReads();
        assertTrue(UsbDriverService.awaitDeviceRelease(puck, 5000));
        assertEquals(4, UsbPads.Connection.releases.get());
        assertEquals(4, UsbPads.Connection.closes.get());
    }

    @Test
    public void puckOutputMethodsAndRumbleRefreshStaySilentWhileUnlinked() throws Exception {
        UsbDevice puck = sc26Device("/dev/bus/usb/001/035", SteamController2026Driver.PRODUCT_ID_PUCK);
        UsbDeviceConnection conn = Shadow.newInstanceOf(UsbDeviceConnection.class);
        SteamController2026Driver driver = new SteamController2026Driver(puck, conn, 8, listener);
        driver.rumbleRefreshMs = 15L;
        UsbPads.Connection.readGate = new java.util.concurrent.CountDownLatch(1);
        assertTrue(driver.start());
        try {
            UsbPads.await(UsbPads.Connection.readHeld::get);

            // While idle/unlinked initially, all output methods must be no-ops.
            driver.rumble((short) 10000, (short) 20000);
            driver.steamHaptic(SteamController2026Driver.buildRumbleReport((short) 5000, (short) 5000));
            driver.steamSettings(SteamController2026Driver.CMD_SET_SETTINGS_VALUES, new byte[]{1, 2, 0});
            driver.setMotionEventState(MoonBridge.LI_MOTION_TYPE_GYRO, (short) 100);
            Thread.sleep(50);
            assertEquals("idle puck must not send bulk outputs", 0, UsbPads.Connection.outputs.size());
            assertEquals("idle puck must not send control outputs", 0, UsbPads.Connection.controlOuts.size());

            // Link and confirm rumble works while linked.
            driver.handleReport(new byte[]{
                    SteamController2026Driver.WIRELESS_EVENT_REPORT_ID,
                    SteamController2026Driver.WIRELESS_EVENT_CONNECT
            }, 2);
            assertTrue(driver.isLinked());
            driver.rumble((short) 12000, (short) 12000);
            UsbPads.await(() -> !UsbPads.Connection.outputs.isEmpty());

            // Disconnect wirelessly; wait briefly for any in-flight write to settle, then snapshot counts.
            driver.handleReport(new byte[]{
                    SteamController2026Driver.WIRELESS_EVENT_REPORT_ID,
                    SteamController2026Driver.WIRELESS_EVENT_DISCONNECT
            }, 2);
            assertFalse(driver.isLinked());
            Thread.sleep(20);
            int bulkAfterDisconnect = UsbPads.Connection.outputs.size();
            int ctrlAfterDisconnect = UsbPads.Connection.controlOuts.size();

            // Late host calls between onWirelessDisconnect() and main-thread deviceRemoved() must be dropped
            // and must NOT re-arm outputLoop()'s periodic rumble refreshes.
            driver.rumble((short) 20000, (short) 20000);
            driver.steamHaptic(SteamController2026Driver.buildRumbleReport((short) 8000, (short) 8000));
            driver.steamSettings(SteamController2026Driver.CMD_SET_SETTINGS_VALUES, new byte[]{1, 2, 0});
            driver.setMotionEventState(MoonBridge.LI_MOTION_TYPE_GYRO, (short) 200);
            Thread.sleep(60);

            assertEquals("unlinked puck must not send rumble or haptic reports",
                    bulkAfterDisconnect, UsbPads.Connection.outputs.size());
            assertEquals("unlinked puck must not send settings or IMU feature reports",
                    ctrlAfterDisconnect, UsbPads.Connection.controlOuts.size());
        } finally {
            UsbPads.releaseReads();
            driver.stop();
            UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        }
    }

    // nightjar#261, #298: without the refresh the firmware's watchdog turns keyboard and mouse input back on.
    @Test
    public void linkedPuckKeepsRefreshingLizardModeOffWithoutTouchingTheImu() throws Exception {
        UsbDevice puck = sc26Device("/dev/bus/usb/001/036", SteamController2026Driver.PRODUCT_ID_PUCK);
        UsbDeviceConnection conn = Shadow.newInstanceOf(UsbDeviceConnection.class);
        SteamController2026Driver driver = new SteamController2026Driver(puck, conn, 9, listener);
        driver.watchdogRefreshMs = 15L;
        UsbPads.Connection.readGate = new java.util.concurrent.CountDownLatch(1);
        assertTrue(driver.start());
        try {
            UsbPads.await(UsbPads.Connection.readHeld::get);
            Thread.sleep(50);
            assertEquals("an idle puck has nothing to refresh", 0, UsbPads.Connection.controlOuts.size());

            driver.handleReport(new byte[]{
                    SteamController2026Driver.WIRELESS_EVENT_REPORT_ID,
                    SteamController2026Driver.WIRELESS_EVENT_CONNECT
            }, 2);
            int linkedAt = UsbPads.Connection.controlOuts.size();
            UsbPads.await(() -> UsbPads.Connection.controlOuts.size() >= linkedAt + 3);
            byte[] lizardOff = SteamController2026Driver.buildFeatureRequest(
                    SteamController2026Driver.CMD_SET_SETTINGS_VALUES,
                    SteamController2026Driver.SETTING_LIZARD_MODE, (byte) 0, (byte) 0);
            for (byte[] report : reportsFrom(linkedAt).subList(0, 3)) {
                assertArrayEquals(lizardOff, report);
            }

            driver.handleReport(new byte[]{
                    SteamController2026Driver.WIRELESS_EVENT_REPORT_ID,
                    SteamController2026Driver.WIRELESS_EVENT_DISCONNECT
            }, 2);
            Thread.sleep(20);
            int unlinkedAt = UsbPads.Connection.controlOuts.size();
            Thread.sleep(60);
            assertEquals(unlinkedAt, UsbPads.Connection.controlOuts.size());
        } finally {
            UsbPads.releaseReads();
            driver.stop();
            UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        }
    }

    // What the link sets for itself stays the link's on a cable and on the puck too: a host that could write
    // these brought the firmware's mouse and keyboard back, or stopped the gyro, under the stream.
    @Test
    public void hostSettingsWritesOverUsbAndThePuckLeaveOutWhatTheLinkOwns() throws Exception {
        for (int productId : new int[]{SteamController2026Driver.PRODUCT_ID_USB, SteamController2026Driver.PRODUCT_ID_PUCK}) {
            UsbPads.Connection.reset();
            UsbDevice pad = sc26Device("/dev/bus/usb/001/06" + (productId & 0xF), productId);
            UsbDeviceConnection conn = Shadow.newInstanceOf(UsbDeviceConnection.class);
            SteamController2026Driver driver = new SteamController2026Driver(pad, conn, 10, listener);
            // Out of the way: only the host's writes are counted here.
            driver.watchdogRefreshMs = 60_000L;
            UsbPads.Connection.readGate = new java.util.concurrent.CountDownLatch(1);
            assertTrue(driver.start());
            try {
                UsbPads.await(UsbPads.Connection.readHeld::get);
                driver.handleReport(new byte[]{
                        SteamController2026Driver.WIRELESS_EVENT_REPORT_ID,
                        SteamController2026Driver.WIRELESS_EVENT_CONNECT
                }, 2);
                assertTrue(driver.isLinked());
                int before = UsbPads.Connection.controlOuts.size();

                // Every setting the link owns, and one it does not, which comes last and so shows the rest is done.
                driver.steamSettings(SteamController2026Driver.CMD_SET_SETTINGS_VALUES, new byte[]{
                        SteamController2026Driver.SETTING_LIZARD_MODE, 1, 0,
                        SteamController2026Driver.SETTING_IMU_MODE, 0, 0,
                        SteamController2026Driver.SETTING_STEAM_WATCHDOG_ENABLE, 0, 0});
                driver.steamSettings(SteamController2026Driver.CMD_SET_SETTINGS_VALUES, new byte[]{
                        SteamController2026Driver.SETTING_WIRELESS_PACKET_VERSION, 2, 0,
                        SteamController2026Driver.SETTING_LEFT_TRACKPAD_CLICK_PRESSURE, (byte) 0xFF, (byte) 0xFF,
                        SteamController2026Driver.SETTING_RIGHT_TRACKPAD_CLICK_PRESSURE, (byte) 0xFF, (byte) 0xFF});
                driver.steamSettings(SteamController2026Driver.CMD_SET_SETTINGS_VALUES, new byte[]{
                        SteamController2026Driver.SETTING_LIZARD_MODE, 1, 0,
                        45, 0x34, 0x12,
                        SteamController2026Driver.SETTING_IMU_MODE, 0, 0});
                byte[] kept = SteamController2026Driver.encodeSettingsFeatureReport(
                        SteamController2026Driver.CMD_SET_SETTINGS_VALUES, new byte[]{45, 0x34, 0x12});
                UsbPads.await(() -> countSent(kept) == 1);
                assertEquals("only the setting the link does not own reaches the controller",
                        before + 1, UsbPads.Connection.controlOuts.size());
            } finally {
                UsbPads.releaseReads();
                driver.stop();
                UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
            }
        }
    }

    // Steam resets the controller when it lets go of it. Without the link's settings after that, the
    // firmware's mouse and keyboard were back and the gyro was off.
    @Test
    public void aHostResetOverUsbIsFollowedByTheLinksOwnSettings() throws Exception {
        UsbDevice pad = sc26Device("/dev/bus/usb/001/043", SteamController2026Driver.PRODUCT_ID_USB);
        UsbDeviceConnection conn = Shadow.newInstanceOf(UsbDeviceConnection.class);
        SteamController2026Driver driver = new SteamController2026Driver(pad, conn, 11, listener);
        driver.watchdogRefreshMs = 60_000L;
        UsbPads.Connection.readGate = new java.util.concurrent.CountDownLatch(1);
        assertTrue(driver.start());
        try {
            UsbPads.await(UsbPads.Connection.readHeld::get);
            byte[] reset = SteamController2026Driver.buildFeatureRequest(SteamController2026Driver.CMD_LOAD_DEFAULT_SETTINGS);

            // The stream wants no motion: lizard mode off, the IMU off.
            int before = UsbPads.Connection.controlOuts.size();
            driver.steamSettings(SteamController2026Driver.CMD_LOAD_DEFAULT_SETTINGS, new byte[0]);
            UsbPads.await(() -> UsbPads.Connection.controlOuts.size() >= before + 2);
            assertArrayEquals(reset, UsbPads.Connection.controlOuts.get(before));
            assertArrayEquals(SteamController2026Driver.buildLinkSettingsReport(false),
                    UsbPads.Connection.controlOuts.get(before + 1));

            // The stream wants motion: the IMU is on again right after the reset.
            driver.setMotionEventState(MoonBridge.LI_MOTION_TYPE_GYRO, (short) 250);
            UsbPads.await(() -> UsbPads.Connection.controlOuts.size() >= before + 3);
            driver.steamSettings(SteamController2026Driver.CMD_LOAD_DEFAULT_SETTINGS, new byte[0]);
            UsbPads.await(() -> UsbPads.Connection.controlOuts.size() >= before + 5);
            assertArrayEquals(reset, UsbPads.Connection.controlOuts.get(before + 3));
            byte[] withImu = UsbPads.Connection.controlOuts.get(before + 4);
            assertArrayEquals(SteamController2026Driver.buildLinkSettingsReport(true), withImu);
            assertArrayEquals(new byte[]{
                    SteamController2026Driver.FEATURES_REPORT_ID, SteamController2026Driver.CMD_SET_SETTINGS_VALUES, 6,
                    SteamController2026Driver.SETTING_LIZARD_MODE, 0, 0,
                    SteamController2026Driver.SETTING_IMU_MODE, 0x18, 0}, java.util.Arrays.copyOf(withImu, 9));
            assertEquals(before + 5, UsbPads.Connection.controlOuts.size());
        } finally {
            UsbPads.releaseReads();
            driver.stop();
            UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        }
    }

    // The once-a-second refresh sent lizard mode off alone, so a gyro that anything switched off stayed off.
    @Test
    public void theRefreshPutsTheImuModeBackWhileTheStreamWantsMotion() throws Exception {
        UsbDevice pad = sc26Device("/dev/bus/usb/001/045", SteamController2026Driver.PRODUCT_ID_USB);
        UsbDeviceConnection conn = Shadow.newInstanceOf(UsbDeviceConnection.class);
        SteamController2026Driver driver = new SteamController2026Driver(pad, conn, 12, listener);
        driver.watchdogRefreshMs = 15L;
        UsbPads.Connection.readGate = new java.util.concurrent.CountDownLatch(1);
        assertTrue(driver.start());
        try {
            UsbPads.await(UsbPads.Connection.readHeld::get);
            byte[] lizardOff = SteamController2026Driver.buildFeatureRequest(
                    SteamController2026Driver.CMD_SET_SETTINGS_VALUES,
                    SteamController2026Driver.SETTING_LIZARD_MODE, (byte) 0, (byte) 0);
            byte[] lizardOffImuOn = SteamController2026Driver.buildLinkSettingsReport(true);
            assertArrayEquals(lizardOff, SteamController2026Driver.buildLinkKeepAliveReport(false));
            assertArrayEquals(lizardOffImuOn, SteamController2026Driver.buildLinkKeepAliveReport(true));

            // No motion wanted: lizard mode off alone, and the IMU mode is not written at all.
            int idleFrom = UsbPads.Connection.controlOuts.size();
            UsbPads.await(() -> UsbPads.Connection.controlOuts.size() >= idleFrom + 3);
            List<byte[]> idle = reportsFrom(idleFrom);
            // Force a watchdog append between taking the sample and iterating it.
            UsbPads.await(() -> UsbPads.Connection.controlOuts.size() > idleFrom + idle.size());
            for (byte[] report : idle) {
                assertArrayEquals(lizardOff, report);
            }

            driver.setMotionEventState(MoonBridge.LI_MOTION_TYPE_GYRO, (short) 250);
            int sentWithImu = countSent(lizardOffImuOn);
            UsbPads.await(() -> countSent(lizardOffImuOn) >= sentWithImu + 3);
            for (byte[] report : UsbPads.Connection.controlOuts) {
                assertFalse("the refresh never writes the Steam watchdog",
                        writesSetting(report, SteamController2026Driver.SETTING_STEAM_WATCHDOG_ENABLE));
            }

            // Motion off again: back to lizard mode off alone.
            driver.setMotionEventState(MoonBridge.LI_MOTION_TYPE_GYRO, (short) 0);
            int sentAlone = countSent(lizardOff);
            UsbPads.await(() -> countSent(lizardOff) >= sentAlone + 3);
            int withImuAfter = countSent(lizardOffImuOn);
            Thread.sleep(60);
            assertEquals(withImuAfter, countSent(lizardOffImuOn));
        } finally {
            UsbPads.releaseReads();
            driver.stop();
            UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        }
    }

    // The driver takes the controller's own interface. Android keeps the boot mouse and keyboard beside it, and
    // what they send whenever the firmware plays them for a moment went to the PC as a second mouse.
    @Test
    public void theStreamDropsKeyboardAndMouseEventsOfAControllerTheUsbDriverHolds() throws Exception {
        for (int productId : new int[]{SteamController2026Driver.PRODUCT_ID_USB, SteamController2026Driver.PRODUCT_ID_PUCK}) {
            int otherProductId = productId == SteamController2026Driver.PRODUCT_ID_USB
                    ? SteamController2026Driver.PRODUCT_ID_PUCK : SteamController2026Driver.PRODUCT_ID_USB;
            UsbPads.Connection.reset();
            UsbPads.Connection.readGate = new java.util.concurrent.CountDownLatch(1);
            UsbDevice pad = sc26Device("/dev/bus/usb/001/07" + (productId & 0xF), productId);
            usbManager().addOrUpdateUsbDevice(pad, true);
            com.limelight.Game game = Robolectric.buildActivity(com.limelight.Game.class).get();
            InputDevice lizard = inputDevice("Valve Software Steam Controller Mouse",
                    SteamController2026Driver.VALVE_VENDOR_ID, productId);

            // Without the driver the controller is a mouse and keyboard on purpose.
            assertFalse(UsbDriverService.drivesSteamController(SteamController2026Driver.VALVE_VENDOR_ID, productId));
            assertFalse(isLizardEvent(game, lizard));

            service = Robolectric.buildService(UsbDriverService.class).create();
            UsbDriverService.UsbDriverBinder binder =
                    (UsbDriverService.UsbDriverBinder) service.get().onBind(new Intent());
            binder.setListener(listener);
            binder.start();
            UsbPads.await(UsbPads.Connection.readHeld::get);

            if (productId == SteamController2026Driver.PRODUCT_ID_PUCK) {
                assertFalse("a receiver alone has no live controller", isLizardEvent(game, lizard));
                List<AbstractController> controllers = ReflectionHelpers.getField(service.get(), "controllers");
                ((SteamController2026Driver) controllers.get(0)).handleReport(wirelessState(0),
                        SteamController2026Driver.INPUT_REPORT_WIRELESS_SIZE);
            }
            assertTrue(UsbDriverService.drivesSteamController(SteamController2026Driver.VALVE_VENDOR_ID, productId));
            assertTrue(isLizardEvent(game, lizard));
            // Only that controller: not the other connection, not Bluetooth without its link, not another maker.
            assertFalse(isLizardEvent(game, inputDevice("other", SteamController2026Driver.VALVE_VENDOR_ID, otherProductId)));
            assertFalse(isLizardEvent(game, inputDevice("other", SteamController2026Driver.VALVE_VENDOR_ID,
                    SteamController2026Driver.PRODUCT_ID_BLE)));
            assertFalse(isLizardEvent(game, inputDevice("other", 0x045E, productId)));
            assertFalse(isLizardEvent(game, null));

            // Android cannot distinguish an unclaimed second unit of this model by InputDevice.
            UsbDevice other = sc26Device("/dev/bus/usb/001/082", productId);
            UsbDriverService.UsbEventReceiver events = service.get().new UsbEventReceiver();
            events.onReceive(app, new Intent(UsbManager.ACTION_USB_DEVICE_ATTACHED)
                    .putExtra(UsbManager.EXTRA_DEVICE, other));
            assertFalse(isLizardEvent(game, lizard));
            events.onReceive(app, new Intent(UsbManager.ACTION_USB_DEVICE_DETACHED)
                    .putExtra(UsbManager.EXTRA_DEVICE, other));
            assertTrue(isLizardEvent(game, lizard));

            // Given up, for USB forwarding here: the controller is Android's mouse and keyboard again.
            UsbDriverService.releaseActiveDevice(pad);
            UsbPads.releaseReads();
            assertTrue(UsbDriverService.awaitDeviceRelease(pad, 5000));
            assertFalse(UsbDriverService.drivesSteamController(SteamController2026Driver.VALVE_VENDOR_ID, productId));
            assertFalse(isLizardEvent(game, lizard));

            usbManager().removeUsbDevice(pad);
            service.destroy();
            service = null;
        }
    }

    @Test
    public void liveBluetoothLinkDoesNotClaimNamedUsbOrPuckEvents() {
        com.limelight.Game game = Robolectric.buildActivity(com.limelight.Game.class).get();
        SteamControllerBleManager manager = new SteamControllerBleManager(app, listener, true);
        SteamControllerBleDriver ble = new SteamControllerBleDriver(0x5C00, listener, null, null, true);
        ReflectionHelpers.setField(ble, "linkReady", true);
        ReflectionHelpers.setField(ble, "stateReportReceived", true);
        java.util.Map<String, SteamControllerBleDriver> drivers = ReflectionHelpers.getField(manager, "drivers");
        drivers.put("linked", ble);
        ReflectionHelpers.setField(game, "steamControllerBleManager", manager);
        assertTrue(manager.hasLiveLink());

        int valve = SteamController2026Driver.VALVE_VENDOR_ID;
        assertFalse(isLizardEvent(game, inputDevice("Steam Controller", valve, SteamController2026Driver.PRODUCT_ID_USB)));
        assertFalse(isLizardEvent(game, inputDevice("Steam Controller", valve, SteamController2026Driver.PRODUCT_ID_PUCK)));
        assertTrue(isLizardEvent(game, inputDevice("other", valve, SteamController2026Driver.PRODUCT_ID_BLE)));
        assertTrue(isLizardEvent(game, inputDevice("Steam Controller", 0, 0)));
    }

    private static boolean isLizardEvent(com.limelight.Game game, InputDevice device) {
        return ReflectionHelpers.callInstanceMethod(game, "isSteamControllerLizardEvent",
                from(InputDevice.class, device));
    }

    @Test
    public void emitsTrackpadMoveAndUpBeforeControllerStateAndDownAfter() {
        UsbDevice usb = sc26Device("/dev/bus/usb/001/029", SteamController2026Driver.PRODUCT_ID_USB);
        UsbDeviceConnection conn = Shadow.newInstanceOf(UsbDeviceConnection.class);
        List<String> order = new ArrayList<>();
        UsbDriverListener spy = new UsbDriverListener() {
            @Override public void reportControllerState(int id, int buttons, float lx, float ly, float rx, float ry, float lt, float rt) {
                order.add("state");
            }
            @Override public void reportControllerTouch(int id, byte eventType, int pointerId, float x, float y, float p) {
                order.add("touch:0:" + eventType);
            }
            @Override public void reportControllerTouch(int id, byte eventType, byte touchpad, int pointerId, float x, float y, float p) {
                order.add("touch:" + touchpad + ":" + eventType);
            }
            @Override public void reportControllerMotion(int id, byte motionType, float x, float y, float z) {}
            @Override public void reportControllerBattery(int id, byte state, byte pct) {}
            @Override public void deviceRemoved(AbstractController controller) {}
            @Override public void deviceAdded(AbstractController controller) {}
        };
        SteamController2026Driver driver = new SteamController2026Driver(usb, conn, 7, spy);

        // 1. Touch DOWN arrives after controller state (priming slot & initial report first).
        byte[] down = buildInputReport(
                SteamController2026Driver.SC26_BTN_RIGHT_PAD_TOUCH, (short) 0, (short) 0,
                (short) 0, (short) 0, (short) 0, (short) 0,
                (short) 0, (short) 0, 0,
                (short) 1000, (short) 1000, 12000,
                (short) 0, (short) 0, (short) 0);
        driver.handleReport(down, down.length);
        assertEquals(java.util.Arrays.asList("state", "touch:1:" + MoonBridge.LI_TOUCH_EVENT_DOWN), order);

        // 2. Touch MOVE arrives before controller state (prevents stale-coord pre-report spike).
        order.clear();
        byte[] move = buildInputReport(
                SteamController2026Driver.SC26_BTN_RIGHT_PAD_TOUCH, (short) 0, (short) 0,
                (short) 4000, (short) 0, (short) 0, (short) 0,
                (short) 0, (short) 0, 0,
                (short) 3000, (short) 1500, 12000,
                (short) 0, (short) 0, (short) 0);
        driver.handleReport(move, move.length);
        assertEquals(java.util.Arrays.asList("touch:1:" + MoonBridge.LI_TOUCH_EVENT_MOVE, "state"), order);

        // 3. Touch UP arrives before controller state (prevents trackball fling on release),
        //    while a simultaneous DOWN on the other pad still follows controller state.
        order.clear();
        byte[] upAndLeftDown = buildInputReport(
                SteamController2026Driver.SC26_BTN_LEFT_PAD_TOUCH, (short) 0, (short) 0,
                (short) 6000, (short) 0, (short) 0, (short) 0,
                (short) -2000, (short) 500, 10000,
                (short) 0, (short) 0, 0,
                (short) 0, (short) 0, (short) 0);
        driver.handleReport(upAndLeftDown, upAndLeftDown.length);
        assertEquals(
                java.util.Arrays.asList(
                        "touch:1:" + MoonBridge.LI_TOUCH_EVENT_UP,
                        "state",
                        "touch:0:" + MoonBridge.LI_TOUCH_EVENT_DOWN),
                order);
    }

    @Test
    public void concurrentReleaseTouchesDuringReportInputSuppressesPendingDown() throws Exception {
        UsbDevice usb = sc26Device("/dev/bus/usb/001/030", SteamController2026Driver.PRODUCT_ID_USB);
        UsbDeviceConnection conn = Shadow.newInstanceOf(UsbDeviceConnection.class);
        List<String> callbacks = java.util.Collections.synchronizedList(new ArrayList<>());
        java.util.concurrent.CountDownLatch inReportInput = new java.util.concurrent.CountDownLatch(1);
        java.util.concurrent.CountDownLatch released = new java.util.concurrent.CountDownLatch(1);
        UsbDriverListener spy = new UsbDriverListener() {
            @Override public void reportControllerState(int id, int buttons, float lx, float ly, float rx, float ry, float lt, float rt) {
                callbacks.add("state");
                inReportInput.countDown();
                try {
                    assertTrue(released.await(2, java.util.concurrent.TimeUnit.SECONDS));
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
            }
            @Override public void reportControllerTouch(int id, byte eventType, int pointerId, float x, float y, float p) {
                callbacks.add("touch:0:" + eventType);
            }
            @Override public void reportControllerTouch(int id, byte eventType, byte touchpad, int pointerId, float x, float y, float p) {
                callbacks.add("touch:" + touchpad + ":" + eventType);
            }
            @Override public void reportControllerMotion(int id, byte motionType, float x, float y, float z) {}
            @Override public void reportControllerBattery(int id, byte state, byte pct) {}
            @Override public void deviceRemoved(AbstractController controller) {}
            @Override public void deviceAdded(AbstractController controller) {}
        };
        SteamController2026Driver driver = new SteamController2026Driver(usb, conn, 8, spy);
        byte[] down = buildInputReport(
                SteamController2026Driver.SC26_BTN_RIGHT_PAD_TOUCH, (short) 0, (short) 0,
                (short) 0, (short) 0, (short) 0, (short) 0,
                (short) 0, (short) 0, 0,
                (short) 1000, (short) 1000, 12000,
                (short) 0, (short) 0, (short) 0);

        Thread teardown = new Thread(() -> {
            try {
                assertTrue(inReportInput.await(2, java.util.concurrent.TimeUnit.SECONDS));
                driver.releaseTouches();
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            } finally {
                released.countDown();
            }
        });
        teardown.start();
        driver.handleReport(down, down.length);
        teardown.join(2000);
        assertFalse(teardown.isAlive());
        assertEquals(java.util.Collections.singletonList("state"), callbacks);
    }
}
