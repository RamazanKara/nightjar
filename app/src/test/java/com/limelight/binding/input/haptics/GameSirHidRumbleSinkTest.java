/**
 * Unit tests for {@link GameSirHidRumbleSink}: HID report descriptor parsing, 64-byte rumble
 * report encoding, vendor-only interface selection, HID SET_REPORT fallback, and error cleanup.
 */
package com.limelight.binding.input.haptics;

import android.app.Application;
import android.content.Context;
import android.hardware.usb.UsbConfiguration;
import android.hardware.usb.UsbConstants;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbDeviceConnection;
import android.hardware.usb.UsbEndpoint;
import android.hardware.usb.UsbInterface;
import android.hardware.usb.UsbManager;
import android.os.Parcelable;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadow.api.Shadow;
import org.robolectric.shadows.ShadowUsbManager;
import org.robolectric.util.ReflectionHelpers;

import java.util.Arrays;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.function.BooleanSupplier;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;
import static org.robolectric.util.ReflectionHelpers.ClassParameter.from;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class,
        shadows = GameSirHidRumbleSinkTest.FakeUsbConnectionShadow.class)
public class GameSirHidRumbleSinkTest {

    // Standard HID Generic Desktop (0x01) Gamepad (0x05) report descriptor.
    private static final byte[] GAMEPAD_DESCRIPTOR = new byte[]{
            0x05, 0x01,       // Usage Page (Generic Desktop)
            0x09, 0x05,       // Usage (Gamepad)
            (byte) 0xA1, 0x01,// Collection (Application)
            0x15, 0x00,       //   Logical Minimum (0)
            0x25, 0x01,       //   Logical Maximum (1)
            (byte) 0xC0       // End Collection
    };

    // GameSir vendor HID (0xFF7A) report descriptor.
    private static final byte[] VENDOR_FF7A_DESCRIPTOR = new byte[]{
            0x06, 0x7A, (byte) 0xFF, // Usage Page (0xFF7A)
            0x09, 0x01,              // Usage (0x01)
            (byte) 0xA1, 0x01,       // Collection (Application)
            (byte) 0x85, 0x04,       //   Report ID (4)
            0x09, 0x02,              //   Usage (0x02)
            0x75, 0x08,              //   Report Size (8)
            (byte) 0x95, 0x3F,       //   Report Count (63)
            (byte) 0x91, 0x02,       //   Output (Data,Var,Abs)
            (byte) 0xC0              // End Collection
    };

    static final class SetReportCall {
        final int wValue;
        final int wIndex;
        final byte[] data;

        SetReportCall(int wValue, int wIndex, byte[] data) {
            this.wValue = wValue;
            this.wIndex = wIndex;
            this.data = data;
        }
    }

    @Implements(UsbDeviceConnection.class)
    public static class FakeUsbConnectionShadow {
        static final Map<Integer, byte[]> descriptorsByInterface = new ConcurrentHashMap<>();
        static final Set<Integer> currentlyClaimed = ConcurrentHashMap.newKeySet();
        static final List<Integer> claimedInterfaces = new CopyOnWriteArrayList<>();
        static final List<Boolean> claimForceFlags = new CopyOnWriteArrayList<>();
        static final List<Integer> releasedInterfaces = new CopyOnWriteArrayList<>();
        static final List<byte[]> bulkOutputs = new CopyOnWriteArrayList<>();
        static final List<SetReportCall> setReports = new CopyOnWriteArrayList<>();
        static final AtomicInteger closes = new AtomicInteger();
        static final AtomicBoolean claimSucceeds = new AtomicBoolean(true);
        static final AtomicBoolean failWrites = new AtomicBoolean(false);
        static final AtomicBoolean requireClaimForDescriptor = new AtomicBoolean(false);

        static void reset() {
            descriptorsByInterface.clear();
            currentlyClaimed.clear();
            claimedInterfaces.clear();
            claimForceFlags.clear();
            releasedInterfaces.clear();
            bulkOutputs.clear();
            setReports.clear();
            closes.set(0);
            claimSucceeds.set(true);
            failWrites.set(false);
            requireClaimForDescriptor.set(false);
        }

        @Implementation
        protected boolean claimInterface(UsbInterface usbInterface, boolean force) {
            claimedInterfaces.add(usbInterface.getId());
            claimForceFlags.add(force);
            boolean ok = claimSucceeds.get();
            if (ok) {
                currentlyClaimed.add(usbInterface.getId());
            }
            return ok;
        }

        @Implementation
        protected boolean releaseInterface(UsbInterface usbInterface) {
            releasedInterfaces.add(usbInterface.getId());
            currentlyClaimed.remove(usbInterface.getId());
            return true;
        }

        @Implementation
        protected int controlTransfer(int requestType, int request, int value, int index,
                                      byte[] buffer, int length, int timeout) {
            if (requestType == 0x81 && request == 0x06 && value == 0x2200) {
                if (requireClaimForDescriptor.get() && !currentlyClaimed.contains(index)) {
                    return -1;
                }
                byte[] desc = descriptorsByInterface.get(index);
                if (desc == null || buffer == null) {
                    return -1;
                }
                int n = Math.min(desc.length, Math.min(length, buffer.length));
                System.arraycopy(desc, 0, buffer, 0, n);
                return n;
            }
            if (requestType == 0x21 && request == 0x09) {
                if (failWrites.get()) {
                    return -1;
                }
                byte[] copy = buffer != null ? Arrays.copyOf(buffer, Math.min(length, buffer.length)) : new byte[0];
                setReports.add(new SetReportCall(value, index, copy));
                return length;
            }
            return -1;
        }

        @Implementation
        protected int bulkTransfer(UsbEndpoint endpoint, byte[] buffer, int offset, int length, int timeout) {
            if (failWrites.get()) {
                return -1;
            }
            bulkOutputs.add(Arrays.copyOfRange(buffer, offset, offset + length));
            return length;
        }

        @Implementation
        protected int bulkTransfer(UsbEndpoint endpoint, byte[] buffer, int length, int timeout) {
            return bulkTransfer(endpoint, buffer, 0, length, timeout);
        }

        @Implementation
        protected void close() {
            closes.incrementAndGet();
        }
    }

    @Before
    public void setUp() {
        FakeUsbConnectionShadow.reset();
    }

    @After
    public void tearDown() {
        FakeUsbConnectionShadow.reset();
    }

    @Test
    public void hasUsagePageMatchesVendorAndRejectsGamepadAndPayloadFalseMatches() {
        assertTrue(GameSirHidRumbleSink.hasUsagePage(VENDOR_FF7A_DESCRIPTOR, GameSirHidRumbleSink.VENDOR_USAGE_PAGE));
        assertFalse(GameSirHidRumbleSink.hasUsagePage(VENDOR_FF7A_DESCRIPTOR, GameSirHidRumbleSink.GENERIC_DESKTOP_USAGE_PAGE));
        assertTrue(GameSirHidRumbleSink.isVendorRumbleDescriptor(VENDOR_FF7A_DESCRIPTOR, VENDOR_FF7A_DESCRIPTOR.length));

        // 4-byte Global Usage Page encoding (0x07, 0x7A, 0xFF, 0x00, 0x00)
        byte[] fourByteVendor = new byte[]{0x07, 0x7A, (byte) 0xFF, 0x00, 0x00, (byte) 0xC0};
        assertTrue(GameSirHidRumbleSink.hasUsagePage(fourByteVendor, GameSirHidRumbleSink.VENDOR_USAGE_PAGE));

        // Generic Desktop Gamepad descriptor must NOT match 0xFF7A.
        assertFalse(GameSirHidRumbleSink.hasUsagePage(GAMEPAD_DESCRIPTOR, GameSirHidRumbleSink.VENDOR_USAGE_PAGE));
        assertTrue(GameSirHidRumbleSink.hasUsagePage(GAMEPAD_DESCRIPTOR, GameSirHidRumbleSink.GENERIC_DESKTOP_USAGE_PAGE));
        assertFalse(GameSirHidRumbleSink.isVendorRumbleDescriptor(GAMEPAD_DESCRIPTOR, GAMEPAD_DESCRIPTOR.length));

        // Composite descriptor declaring both Generic Desktop and 0xFF7A must be rejected for claiming.
        byte[] composite = new byte[]{
                0x05, 0x01, 0x09, 0x05, (byte) 0xA1, 0x01, (byte) 0xC0,
                0x06, 0x7A, (byte) 0xFF, 0x09, 0x01, (byte) 0xA1, 0x01, (byte) 0xC0
        };
        assertTrue(GameSirHidRumbleSink.hasUsagePage(composite, GameSirHidRumbleSink.VENDOR_USAGE_PAGE));
        assertTrue(GameSirHidRumbleSink.hasUsagePage(composite, GameSirHidRumbleSink.GENERIC_DESKTOP_USAGE_PAGE));
        assertFalse(GameSirHidRumbleSink.isVendorRumbleDescriptor(composite, composite.length));

        // 06 7A FF hidden inside a 4-byte Logical Maximum payload (0x27) must NOT match.
        byte[] hiddenInFourBytePayload = new byte[]{
                0x05, 0x01,
                0x27, 0x06, 0x7A, (byte) 0xFF, 0x00,
                (byte) 0xC0
        };
        assertFalse(GameSirHidRumbleSink.hasUsagePage(hiddenInFourBytePayload, GameSirHidRumbleSink.VENDOR_USAGE_PAGE));

        // 06 7A hidden inside a 2-byte payload (0x26) followed by 0xFF must NOT match.
        byte[] hiddenInTwoBytePayload = new byte[]{
                0x05, 0x01,
                0x26, 0x06, 0x7A,
                0x15, (byte) 0xFF,
                (byte) 0xC0
        };
        assertFalse(GameSirHidRumbleSink.hasUsagePage(hiddenInTwoBytePayload, GameSirHidRumbleSink.VENDOR_USAGE_PAGE));

        // 06 7A FF hidden inside a HID Long Item (0xFE, len=3, tag=0xF0, 06 7A FF) must NOT match.
        byte[] hiddenInLongItem = new byte[]{
                0x05, 0x01,
                (byte) 0xFE, 0x03, (byte) 0xF0, 0x06, 0x7A, (byte) 0xFF,
                (byte) 0xC0
        };
        assertFalse(GameSirHidRumbleSink.hasUsagePage(hiddenInLongItem, GameSirHidRumbleSink.VENDOR_USAGE_PAGE));

        // Real 06 7A FF appearing AFTER a Long Item MUST still be found.
        byte[] afterLongItem = new byte[]{
                (byte) 0xFE, 0x02, 0x01, 0x11, 0x22,
                0x06, 0x7A, (byte) 0xFF,
                (byte) 0xC0
        };
        assertTrue(GameSirHidRumbleSink.hasUsagePage(afterLongItem, GameSirHidRumbleSink.VENDOR_USAGE_PAGE));

        // Local Usage 0xFF7A (0x0A: type=2, tag=0, size=2) is NOT a Global Usage Page.
        byte[] localUsageOnly = new byte[]{0x0A, 0x7A, (byte) 0xFF};
        assertFalse(GameSirHidRumbleSink.hasUsagePage(localUsageOnly, GameSirHidRumbleSink.VENDOR_USAGE_PAGE));

        // Null, empty, and truncated descriptors must never throw.
        assertFalse(GameSirHidRumbleSink.hasUsagePage(null, GameSirHidRumbleSink.VENDOR_USAGE_PAGE));
        assertFalse(GameSirHidRumbleSink.hasUsagePage(new byte[0], GameSirHidRumbleSink.VENDOR_USAGE_PAGE));
        assertFalse(GameSirHidRumbleSink.hasUsagePage(new byte[]{0x06, 0x7A}, GameSirHidRumbleSink.VENDOR_USAGE_PAGE));
        assertFalse(GameSirHidRumbleSink.hasUsagePage(new byte[]{0x07, 0x7A, (byte) 0xFF}, GameSirHidRumbleSink.VENDOR_USAGE_PAGE));
        assertFalse(GameSirHidRumbleSink.hasUsagePage(new byte[]{(byte) 0xFE}, GameSirHidRumbleSink.VENDOR_USAGE_PAGE));
        assertFalse(GameSirHidRumbleSink.hasUsagePage(new byte[]{(byte) 0xFE, 0x02}, GameSirHidRumbleSink.VENDOR_USAGE_PAGE));
        assertFalse(GameSirHidRumbleSink.hasUsagePage(new byte[]{(byte) 0xFE, 0x04, 0x01, 0x06, 0x7A}, GameSirHidRumbleSink.VENDOR_USAGE_PAGE));
    }

    @Test
    public void buildRumbleReportFormats64ByteGameSirPackets() {
        assertReport(GameSirHidRumbleSink.buildRumbleReport((short) 0, (short) 0),
                0x04, 0x00, 0x00, 0x00, 0x00);
        assertReport(GameSirHidRumbleSink.buildRumbleReport((short) 0xFFFF, (short) 0),
                0x04, 0xFF, 0xFF, 0x00, 0x00);
        assertReport(GameSirHidRumbleSink.buildRumbleReport((short) 0, (short) 0x8000),
                0x04, 0x00, 0x00, 0x80, 0xFF);
        assertReport(GameSirHidRumbleSink.buildRumbleReport((short) 0xABCD, (short) 0x1234),
                0x04, 0xAB, 0xFF, 0x12, 0xFF);
        assertReport(GameSirHidRumbleSink.buildRumbleReport((short) 0x00FF, (short) 0x0001),
                0x04, 0x00, 0x00, 0x00, 0x00);
    }

    @Test
    public void matchesChecksExactGameSirAndroidVidPid() {
        UsbDevice g8PlusMfi = usbDevice("/dev/bus/usb/001/002", 0x3537, 0x0112);
        UsbDevice otherGameSir = usbDevice("/dev/bus/usb/001/003", 0x3537, 0x0001);
        UsbDevice otherVendor = usbDevice("/dev/bus/usb/001/004", 0x2F24, 0x0112);

        assertTrue(GameSirHidRumbleSink.matches(g8PlusMfi));
        assertFalse(GameSirHidRumbleSink.matches(otherGameSir));
        assertFalse(GameSirHidRumbleSink.matches(otherVendor));
        assertFalse(GameSirHidRumbleSink.matches(null));
    }

    @Test
    public void openClaimsOnlyVendorInterfaceSendsInterruptOutAndStopsCleanly() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        UsbManager usbManager = (UsbManager) app.getSystemService(Context.USB_SERVICE);
        ShadowUsbManager shadowUsb = shadowOf(usbManager);

        UsbInterface gamepadIface = usbInterface(0, UsbConstants.USB_CLASS_HID, endpoint(0x81, 64));
        UsbInterface vendorIface = usbInterface(1, UsbConstants.USB_CLASS_HID, endpoint(0x82, 64), endpoint(0x02, 64));
        UsbDevice dev = usbDevice("/dev/bus/usb/001/010", 0x3537, 0x0112, gamepadIface, vendorIface);
        shadowUsb.addOrUpdateUsbDevice(dev, true);
        FakeUsbConnectionShadow.descriptorsByInterface.put(0, GAMEPAD_DESCRIPTOR);
        FakeUsbConnectionShadow.descriptorsByInterface.put(1, VENDOR_FF7A_DESCRIPTOR);

        GameSirHidRumbleSink sink = GameSirHidRumbleSink.open(usbManager, dev);
        assertNotNull(sink);
        try {
            assertEquals(Arrays.asList(1), FakeUsbConnectionShadow.claimedInterfaces);
            assertEquals(Arrays.asList(true), FakeUsbConnectionShadow.claimForceFlags);
            assertTrue(sink.isOperational());

            byte[] expectedActive = GameSirHidRumbleSink.buildRumbleReport((short) 0xABCD, (short) 0x1234);
            sink.rumble((short) 0xABCD, (short) 0x1234);
            await(() -> FakeUsbConnectionShadow.bulkOutputs.stream().anyMatch(b -> Arrays.equals(expectedActive, b)));

            byte[] expectedZero = GameSirHidRumbleSink.buildRumbleReport((short) 0, (short) 0);
            sink.rumble((short) 0, (short) 0);
            await(() -> FakeUsbConnectionShadow.bulkOutputs.stream().anyMatch(b -> Arrays.equals(expectedZero, b)));
        } finally {
            sink.stop();
        }
        assertFalse(sink.isOperational());
        assertEquals(Arrays.asList(1), FakeUsbConnectionShadow.releasedInterfaces);
        assertEquals(1, FakeUsbConnectionShadow.closes.get());
    }

    @Test
    public void openFallsBackToHidSetReportWhenNoInterruptOutEndpoint() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        UsbManager usbManager = (UsbManager) app.getSystemService(Context.USB_SERVICE);
        ShadowUsbManager shadowUsb = shadowOf(usbManager);

        UsbInterface gamepadIface = usbInterface(0, UsbConstants.USB_CLASS_HID, endpoint(0x81, 64));
        // Vendor interface with only an IN endpoint (no OUT endpoint) -> must use HID SET_REPORT.
        UsbInterface vendorIface = usbInterface(2, UsbConstants.USB_CLASS_HID, endpoint(0x83, 64));
        UsbDevice dev = usbDevice("/dev/bus/usb/001/011", 0x3537, 0x0112, gamepadIface, vendorIface);
        shadowUsb.addOrUpdateUsbDevice(dev, true);
        FakeUsbConnectionShadow.descriptorsByInterface.put(0, GAMEPAD_DESCRIPTOR);
        FakeUsbConnectionShadow.descriptorsByInterface.put(2, VENDOR_FF7A_DESCRIPTOR);

        GameSirHidRumbleSink sink = GameSirHidRumbleSink.open(usbManager, dev);
        assertNotNull(sink);
        try {
            byte[] expected = GameSirHidRumbleSink.buildRumbleReport((short) 0xFFFF, (short) 0x8000);
            sink.rumble((short) 0xFFFF, (short) 0x8000);
            await(() -> FakeUsbConnectionShadow.setReports.stream().anyMatch(
                    c -> c.wValue == 0x0204 && c.wIndex == 2 && Arrays.equals(expected, c.data)));
            assertTrue(FakeUsbConnectionShadow.bulkOutputs.isEmpty());
        } finally {
            sink.stop();
        }
        byte[] expectedZero = GameSirHidRumbleSink.buildRumbleReport((short) 0, (short) 0);
        assertTrue(FakeUsbConnectionShadow.setReports.stream().anyMatch(
                c -> c.wValue == 0x0204 && c.wIndex == 2 && Arrays.equals(expectedZero, c.data)));
        assertEquals(Arrays.asList(2), FakeUsbConnectionShadow.releasedInterfaces);
        assertEquals(1, FakeUsbConnectionShadow.closes.get());
    }

    @Test
    public void openRefusesDeviceWithOnlyGamepadHidInterface() {
        Application app = RuntimeEnvironment.getApplication();
        UsbManager usbManager = (UsbManager) app.getSystemService(Context.USB_SERVICE);
        ShadowUsbManager shadowUsb = shadowOf(usbManager);

        UsbInterface gamepadIface = usbInterface(0, UsbConstants.USB_CLASS_HID, endpoint(0x81, 64), endpoint(0x01, 64));
        UsbDevice dev = usbDevice("/dev/bus/usb/001/012", 0x3537, 0x0112, gamepadIface);
        shadowUsb.addOrUpdateUsbDevice(dev, true);
        FakeUsbConnectionShadow.descriptorsByInterface.put(0, GAMEPAD_DESCRIPTOR);

        assertNull(GameSirHidRumbleSink.open(usbManager, dev));
        assertTrue("Gamepad HID interface must never be claimed", FakeUsbConnectionShadow.claimedInterfaces.isEmpty());
        assertEquals(1, FakeUsbConnectionShadow.closes.get());
    }

    @Test
    public void usbTransferFailureStopsSinkReleasesInterfaceAndNotifiesListener() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        UsbManager usbManager = (UsbManager) app.getSystemService(Context.USB_SERVICE);
        ShadowUsbManager shadowUsb = shadowOf(usbManager);

        UsbInterface vendorIface = usbInterface(1, UsbConstants.USB_CLASS_HID, endpoint(0x02, 64));
        UsbDevice dev = usbDevice("/dev/bus/usb/001/013", 0x3537, 0x0112, vendorIface);
        shadowUsb.addOrUpdateUsbDevice(dev, true);
        FakeUsbConnectionShadow.descriptorsByInterface.put(1, VENDOR_FF7A_DESCRIPTOR);

        GameSirHidRumbleSink sink = GameSirHidRumbleSink.open(usbManager, dev);
        assertNotNull(sink);
        CountDownLatch failedLatch = new CountDownLatch(1);
        sink.setOnFailure(failedLatch::countDown);
        FakeUsbConnectionShadow.failWrites.set(true);

        sink.rumble((short) 0x8000, (short) 0x4000);
        assertTrue("Failure listener should fire after USB write error", failedLatch.await(3, TimeUnit.SECONDS));
        assertFalse(sink.isOperational());
        assertEquals(Arrays.asList(1), FakeUsbConnectionShadow.releasedInterfaces);
        assertEquals(1, FakeUsbConnectionShadow.closes.get());
    }

    @Test
    public void openClaimsOnlyOutBearingVendorInterfaceWhenUnclaimedDescriptorReturnsEbusy() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        UsbManager usbManager = (UsbManager) app.getSystemService(Context.USB_SERVICE);
        ShadowUsbManager shadowUsb = shadowOf(usbManager);

        // Interface 0 is the IN-only Generic Desktop gamepad interface and must NEVER be claimed.
        UsbInterface gamepadIface = usbInterface(0, UsbConstants.USB_CLASS_HID, endpoint(0x81, 64));
        // Interface 1 is the vendor 0xFF7A HID interface with an Interrupt OUT endpoint (0x03).
        UsbInterface vendorIface = usbInterface(1, UsbConstants.USB_CLASS_HID, endpoint(0x82, 64), endpoint(0x03, 64));
        UsbDevice dev = usbDevice("/dev/bus/usb/001/014", 0x3537, 0x0112, gamepadIface, vendorIface);
        shadowUsb.addOrUpdateUsbDevice(dev, true);
        FakeUsbConnectionShadow.requireClaimForDescriptor.set(true);
        FakeUsbConnectionShadow.descriptorsByInterface.put(0, GAMEPAD_DESCRIPTOR);
        FakeUsbConnectionShadow.descriptorsByInterface.put(1, VENDOR_FF7A_DESCRIPTOR);

        GameSirHidRumbleSink sink = GameSirHidRumbleSink.open(usbManager, dev);
        assertNotNull(sink);
        try {
            assertEquals(Arrays.asList(1), FakeUsbConnectionShadow.claimedInterfaces);
            assertEquals(Arrays.asList(true), FakeUsbConnectionShadow.claimForceFlags);
            assertTrue(FakeUsbConnectionShadow.releasedInterfaces.isEmpty());
            assertTrue(sink.isOperational());

            byte[] expectedActive = GameSirHidRumbleSink.buildRumbleReport((short) 0xFFFF, (short) 0x4000);
            sink.rumble((short) 0xFFFF, (short) 0x4000);
            await(() -> FakeUsbConnectionShadow.bulkOutputs.stream().anyMatch(b -> Arrays.equals(expectedActive, b)));
        } finally {
            sink.stop();
        }
        assertFalse(sink.isOperational());
        assertEquals(Arrays.asList(1), FakeUsbConnectionShadow.releasedInterfaces);
        assertTrue(FakeUsbConnectionShadow.currentlyClaimed.isEmpty());
        assertEquals(1, FakeUsbConnectionShadow.closes.get());
    }

    @Test
    public void openReleasesOutBearingInterfaceWhenClaimedDescriptorIsNotVendor() {
        Application app = RuntimeEnvironment.getApplication();
        UsbManager usbManager = (UsbManager) app.getSystemService(Context.USB_SERVICE);
        ShadowUsbManager shadowUsb = shadowOf(usbManager);

        byte[] otherVendorDescriptor = new byte[]{
                0x06, 0x00, (byte) 0xFF, // Usage Page (0xFF00)
                0x09, 0x01,
                (byte) 0xA1, 0x01,
                (byte) 0xC0
        };

        UsbInterface inOnlyGamepad = usbInterface(0, UsbConstants.USB_CLASS_HID, endpoint(0x81, 64));
        UsbInterface outGamepad = usbInterface(1, UsbConstants.USB_CLASS_HID, endpoint(0x82, 64), endpoint(0x02, 64));
        UsbInterface outOtherVendor = usbInterface(2, UsbConstants.USB_CLASS_HID, endpoint(0x83, 64), endpoint(0x03, 64));
        UsbDevice dev = usbDevice("/dev/bus/usb/001/015", 0x3537, 0x0112,
                inOnlyGamepad, outGamepad, outOtherVendor);
        shadowUsb.addOrUpdateUsbDevice(dev, true);
        FakeUsbConnectionShadow.requireClaimForDescriptor.set(true);
        FakeUsbConnectionShadow.descriptorsByInterface.put(0, GAMEPAD_DESCRIPTOR);
        FakeUsbConnectionShadow.descriptorsByInterface.put(1, GAMEPAD_DESCRIPTOR);
        FakeUsbConnectionShadow.descriptorsByInterface.put(2, otherVendorDescriptor);

        assertNull(GameSirHidRumbleSink.open(usbManager, dev));
        assertEquals(Arrays.asList(1, 2), FakeUsbConnectionShadow.claimedInterfaces);
        assertEquals(Arrays.asList(1, 2), FakeUsbConnectionShadow.releasedInterfaces);
        assertTrue(FakeUsbConnectionShadow.currentlyClaimed.isEmpty());
        assertEquals(1, FakeUsbConnectionShadow.closes.get());
    }

    @Test
    public void openNeverClaimsInterfaceZeroInPass2OnMultiInterfaceDevicesEvenWithOutEndpoint() {
        Application app = RuntimeEnvironment.getApplication();
        UsbManager usbManager = (UsbManager) app.getSystemService(Context.USB_SERVICE);
        ShadowUsbManager shadowUsb = shadowOf(usbManager);

        // Multi-interface device where interface 0 ALSO carries an Interrupt OUT endpoint:
        // Pass 2 must NEVER claim interface 0 because releasing it does not reattach kernel usbhid.
        UsbInterface gamepadWithOut = usbInterface(0, UsbConstants.USB_CLASS_HID, endpoint(0x81, 64), endpoint(0x01, 64));
        UsbInterface vendorIface = usbInterface(1, UsbConstants.USB_CLASS_HID, endpoint(0x82, 64), endpoint(0x03, 64));
        UsbDevice dev = usbDevice("/dev/bus/usb/001/016", 0x3537, 0x0112, gamepadWithOut, vendorIface);
        shadowUsb.addOrUpdateUsbDevice(dev, true);
        FakeUsbConnectionShadow.requireClaimForDescriptor.set(true);
        FakeUsbConnectionShadow.descriptorsByInterface.put(0, GAMEPAD_DESCRIPTOR);
        FakeUsbConnectionShadow.descriptorsByInterface.put(1, VENDOR_FF7A_DESCRIPTOR);

        GameSirHidRumbleSink sink = GameSirHidRumbleSink.open(usbManager, dev);
        assertNotNull(sink);
        try {
            assertEquals("Only vendor interface 1 may be claimed; interface 0 must never be detached",
                    Arrays.asList(1), FakeUsbConnectionShadow.claimedInterfaces);
            assertTrue(FakeUsbConnectionShadow.releasedInterfaces.isEmpty());
        } finally {
            sink.stop();
        }
        assertEquals(Arrays.asList(1), FakeUsbConnectionShadow.releasedInterfaces);

        // Even when no non-zero interface matches 0xFF7A, interface 0 must still remain untouched.
        FakeUsbConnectionShadow.reset();
        FakeUsbConnectionShadow.requireClaimForDescriptor.set(true);
        FakeUsbConnectionShadow.descriptorsByInterface.put(0, GAMEPAD_DESCRIPTOR);
        FakeUsbConnectionShadow.descriptorsByInterface.put(1, GAMEPAD_DESCRIPTOR);
        assertNull(GameSirHidRumbleSink.open(usbManager, dev));
        assertEquals(Arrays.asList(1), FakeUsbConnectionShadow.claimedInterfaces);
        assertEquals(Arrays.asList(1), FakeUsbConnectionShadow.releasedInterfaces);
        assertFalse(FakeUsbConnectionShadow.claimedInterfaces.contains(0));
    }

    private static void assertReport(byte[] actual, int b0, int b1, int b2, int b3, int b4) {
        assertEquals(GameSirHidRumbleSink.REPORT_SIZE, actual.length);
        assertEquals((byte) b0, actual[0]);
        assertEquals((byte) b1, actual[1]);
        assertEquals((byte) b2, actual[2]);
        assertEquals((byte) b3, actual[3]);
        assertEquals((byte) b4, actual[4]);
        for (int i = 5; i < actual.length; i++) {
            assertEquals("byte " + i + " must be zero", 0, actual[i]);
        }
    }

    private static UsbEndpoint endpoint(int address, int maxPacketSize) {
        return ReflectionHelpers.callConstructor(UsbEndpoint.class,
                from(int.class, address),
                from(int.class, UsbConstants.USB_ENDPOINT_XFER_INT),
                from(int.class, maxPacketSize),
                from(int.class, 1));
    }

    private static UsbInterface usbInterface(int id, int usbClass, UsbEndpoint... endpoints) {
        UsbInterface iface = ReflectionHelpers.callConstructor(UsbInterface.class,
                from(int.class, id),
                from(int.class, 0),
                from(String.class, "iface"),
                from(int.class, usbClass),
                from(int.class, 0),
                from(int.class, 0));
        ReflectionHelpers.callInstanceMethod(iface, "setEndpoints", from(Parcelable[].class, endpoints));
        return iface;
    }

    private static UsbDevice usbDevice(String name, int vendorId, int productId, UsbInterface... interfaces) {
        UsbDevice device = Shadow.newInstanceOf(UsbDevice.class);
        ReflectionHelpers.setField(device, "mName", name);
        ReflectionHelpers.setField(device, "mVendorId", vendorId);
        ReflectionHelpers.setField(device, "mProductId", productId);
        ReflectionHelpers.setField(device, "mConfigurations", new UsbConfiguration[0]);
        ReflectionHelpers.setField(device, "mInterfaces", interfaces);
        return device;
    }

    private static void await(BooleanSupplier condition) throws InterruptedException {
        long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(3);
        while (!condition.getAsBoolean()) {
            if (System.nanoTime() > deadline) {
                throw new AssertionError("Timed out waiting for USB rumble output");
            }
            Thread.sleep(5);
        }
    }
}
