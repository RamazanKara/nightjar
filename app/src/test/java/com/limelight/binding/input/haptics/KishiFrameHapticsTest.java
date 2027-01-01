package com.limelight.binding.input.haptics;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Activity;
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

import com.limelight.LimeLog;
import com.limelight.binding.input.ControllerHandler;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadow.api.Shadow;
import org.robolectric.shadows.ShadowUsbManager;
import org.robolectric.util.ReflectionHelpers;
import org.robolectric.util.ReflectionHelpers.ClassParameter;

import java.util.Arrays;
import java.util.List;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.function.BooleanSupplier;

/**
 * The Razer Kishi's vibration interface against a made-up controller that behaves as published: Android's driver holds
 * interface 4, a frame of 20 bytes is answered, anything else is dropped without a word.
 */
@RunWith(RobolectricTestRunner.class)
@Config(
        sdk = 34,
        application = Application.class,
        shadows = {
                com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
                KishiFrameHapticsTest.FakeUsbManager.class,
                KishiFrameHapticsTest.FakeKishi.class
        },
        instrumentedPackages = "com.limelight.nvstream.jni")
public class KishiFrameHapticsTest {
    private static final String KEY = "/dev/bus/usb/001/060";

    @Implements(UsbManager.class)
    public static class FakeUsbManager extends ShadowUsbManager {
        @Override
        @Implementation
        protected UsbDeviceConnection openDevice(UsbDevice device) {
            return Shadow.newInstanceOf(UsbDeviceConnection.class);
        }
    }

    @Implements(UsbDeviceConnection.class)
    public static class FakeKishi {
        static final List<String> claims = new CopyOnWriteArrayList<>();
        static final List<String> releases = new CopyOnWriteArrayList<>();
        static final List<byte[]> reports = new CopyOnWriteArrayList<>();
        static final AtomicInteger controlTransfers = new AtomicInteger();
        static final AtomicInteger due = new AtomicInteger();
        static volatile boolean silent;
        static volatile boolean deaf;
        static volatile boolean heldForGood;

        static void reset() {
            claims.clear();
            releases.clear();
            reports.clear();
            controlTransfers.set(0);
            due.set(0);
            silent = deaf = heldForGood = false;
        }

        @Implementation
        protected boolean claimInterface(UsbInterface iface, boolean force) {
            claims.add(iface.getId() + (force ? " by force" : ""));
            return force && !heldForGood;
        }

        @Implementation
        protected boolean releaseInterface(UsbInterface iface) {
            releases.add("interface " + iface.getId());
            return true;
        }

        @Implementation
        protected void close() {
            releases.add("closed");
        }

        @Implementation
        protected int controlTransfer(int type, int request, int value, int index, byte[] buffer, int length, int timeout) {
            controlTransfers.incrementAndGet();
            return length;
        }

        @Implementation
        protected int bulkTransfer(UsbEndpoint endpoint, byte[] buffer, int length, int timeout) {
            assertTrue("0 waits for ever", timeout > 0);
            if (endpoint.getAddress() == 0x05) {
                if (deaf) return -1;
                reports.add(Arrays.copyOf(buffer, length));
                if (length == 20 && !silent) due.incrementAndGet();
                return length;
            }
            assertEquals(0x85, endpoint.getAddress());
            if (due.get() == 0) {
                sleep(timeout);
                return -1;
            }
            due.decrementAndGet();
            byte[] answer = {0x01, 0x13, 0x00, 0x01, 0x0E};
            System.arraycopy(answer, 0, buffer, 0, answer.length);
            return 64;
        }
    }

    private Context context;
    private volatile WaveformHapticsSink streamSink;
    private volatile UsbRumbleSink rumbleSink;
    private final List<Boolean> playing = new CopyOnWriteArrayList<>();
    private UsbWaveformCompanion companion;

    @Before
    public void setUp() {
        FakeKishi.reset();
        context = RuntimeEnvironment.getApplication();
        NvConnection conn = new NvConnection(null, new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                new StreamConfiguration.Builder().build(), null, null);
        ControllerHandler handler = new ControllerHandler(
                Robolectric.buildActivity(Activity.class).create().get(), conn, null, new PreferenceConfiguration()) {
            @Override
            public short findUniqueInputSlotForUsb(int vendorId, int productId) {
                return (short) 0;
            }

            @Override
            public void registerCompanionWaveformSink(short controllerNumber, WaveformHapticsSink sink) {
                streamSink = sink;
            }

            @Override
            public void unregisterCompanionWaveformSink(short controllerNumber, WaveformHapticsSink sink) {
                if (streamSink == sink) streamSink = null;
            }

            @Override
            public short companionWaveformSlot(WaveformHapticsSink sink) {
                return (short) (sink == streamSink ? 0 : -1);
            }

            @Override
            public void registerCompanionRumbleSink(short controllerNumber, UsbRumbleSink sink) {
                rumbleSink = sink;
            }

            @Override
            public void unregisterCompanionRumbleSink(short controllerNumber, UsbRumbleSink sink) {
                if (rumbleSink == sink) rumbleSink = null;
            }

            @Override
            public void setHardwareWaveformActive(short controllerNumber, boolean active) {
                playing.add(active);
            }
        };
        companion = new UsbWaveformCompanion(context, handler, dev -> false);
    }

    @After
    public void tearDown() {
        companion.stop();
    }

    // Worked out by hand from the published layout: 7 bits duration, then per grip 1, four pairs of 6 and 7 bits, 00.
    @Test
    public void framesHaveThePublishedBytes() {
        assertArrayEquals(hex("021300010e3da05502a81540a200a00500280140"), KishiFrames.report(30, 40, 0, 10));
        assertArrayEquals(hex("021300010e15005002801400a340aa05502a8140"), KishiFrames.report(10, 0, 40, 10));
        assertArrayEquals(hex("021300010efffffffffffffff3ffffffffffffe0"), KishiFrames.report(127, 63, 63, 127));
    }

    @Test
    public void eachGripHasItsOwnStrengthInEveryQuarter() {
        int[][] frame = decode(KishiFrames.report(30, new int[]{1, 2, 3, 4}, 10, new int[]{63, 0, 5, 0}, 90));
        assertArrayEquals(new int[]{30}, frame[0]);
        assertArrayEquals(new int[]{1, 2, 3, 4}, frame[1]);
        assertArrayEquals(new int[]{10}, frame[2]);
        assertArrayEquals(new int[]{63, 0, 5, 0}, frame[3]);
        assertArrayEquals(new int[]{90}, frame[4]);
    }

    @Test
    public void theKishisWithFramesAreTheUltraAndTheV3ProModels() {
        WaveformBackendRegistry registry = new WaveformBackendRegistry();
        for (int productId : new int[]{WaveformBackendRegistry.PID_KISHI_ULTRA, WaveformBackendRegistry.PID_KISHI_V3_PRO,
                WaveformBackendRegistry.PID_KISHI_V3_PRO_XL_HID, WaveformBackendRegistry.PID_KISHI_V3_PRO_XL}) {
            WaveformBackendRegistry.Candidate kishi = match(registry, kishi(productId));
            assertEquals(WaveformBackendRegistry.PROFILE_RAZER_KISHI_FRAMES, kishi.capability.profileId);
            assertEquals(4, kishi.capability.matchedInterfaceId);
        }
        assertNull(match(registry, kishi(WaveformBackendRegistry.PID_KISHI_V3)));
        assertNull(match(registry, kishi(WaveformBackendRegistry.PID_KISHI_V2_USB_C)));
        assertNull(match(registry, kishi(WaveformBackendRegistry.PID_RAZER_SHARED_EXCLUDED)));
    }

    @Test
    public void thePcIsAskedForHapticsAndTheStreamSendsNothingWhileNothingPlays() throws Exception {
        attach();
        assertTrue(UsbWaveformCompanion.hasEligibleKishiAttached(context));
        ready();
        Thread.sleep(300);
        assertEquals(Arrays.asList("4", "4 by force"), FakeKishi.claims);
        assertEquals(0, FakeKishi.controlTransfers.get());
        assertTrue(FakeKishi.reports.isEmpty());
    }

    @Test
    public void aGamesVibrationGoesOnUntilItEndsAndThenNothingIsSent() throws Exception {
        attach();
        ready();
        rumbleSink.rumble((short) 0xFFFF, (short) 0);
        await(() -> FakeKishi.reports.size() >= 4);
        int[][] frame = decode(FakeKishi.reports.get(3));
        assertArrayEquals(new int[]{48, 48, 48, 48}, frame[1]);
        assertArrayEquals(new int[]{10}, frame[2]);
        assertArrayEquals(new int[]{0, 0, 0, 0}, frame[3]);

        rumbleSink.rumble((short) 0, (short) 0x0100);
        await(() -> decode(FakeKishi.reports.get(FakeKishi.reports.size() - 1))[3][0] == 1);
        assertArrayEquals(new int[]{0, 0, 0, 0}, decode(FakeKishi.reports.get(FakeKishi.reports.size() - 1))[1]);
        assertArrayEquals(new int[]{30}, decode(FakeKishi.reports.get(FakeKishi.reports.size() - 1))[4]);

        rumbleSink.rumble((short) 0, (short) 0);
        Thread.sleep(150);
        int sent = FakeKishi.reports.size();
        assertArrayEquals(KishiFrames.report(30, 0, 0, 10), FakeKishi.reports.get(sent - 1));
        Thread.sleep(300);
        assertEquals("nothing while nothing plays", sent, FakeKishi.reports.size());
        assertTrue("game vibration is not the stream's haptics", playing.isEmpty());
    }

    @Test
    public void theStreamsHapticsBecomeFramesAndGoBeforeAGamesMotors() throws Exception {
        attach();
        ready();
        rumbleSink.rumble((short) 0xFFFF, (short) 0xFFFF);
        await(() -> !FakeKishi.reports.isEmpty());
        // Half of full scale on the left at 200 Hz, silence on the right, in the stream's 5 ms packets.
        int sequence = 0;
        long end = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(400);
        while (System.nanoTime() < end) {
            streamSink.offer(sequence, tone(sequence++, 200, 0.5, 0));
            Thread.sleep(5);
        }
        await(() -> !playing.isEmpty());
        assertEquals(Boolean.TRUE, playing.get(0));
        // The frames of the haptics themselves: left only, though the game asks for both motors.
        int[][] frame = null;
        for (byte[] report : FakeKishi.reports) {
            int[][] one = decode(report);
            if (one[1][0] > 20 && one[1][3] > 20 && one[3][0] == 0 && one[3][3] == 0) frame = one;
        }
        assertNotNull(frame);
        // (200 - 29.49) / 2.912 = 58.6; a frame of 30 ms tells the pitch to a few steps.
        assertTrue("pitch " + frame[2][0], frame[2][0] >= 52 && frame[2][0] <= 65);
        // While it plays, the motors' own frames don't come between.
        int[][] last = decode(FakeKishi.reports.get(FakeKishi.reports.size() - 1));
        assertArrayEquals(new int[]{0, 0, 0, 0}, last[3]);

        rumbleSink.rumble((short) 0, (short) 0);
        await(() -> playing.get(playing.size() - 1) == Boolean.FALSE);
    }

    @Test
    public void aFastReturnPlaysOnlyTheNewFramesOnTheSameCompanion() throws Exception {
        attach();
        ready();
        // Keep both batches queued until the worker can take them. The left grip is from before Home.
        Object lock = ReflectionHelpers.getField(streamSink, "lock");
        synchronized (lock) {
            for (int i = 0; i < 6; i++) streamSink.offer(i, tone(i, 200, 0.5, 0));
            streamSink.discardPlayback();
            for (int i = 0; i < 6; i++) streamSink.offer(i, tone(i, 200, 0, 0.5));
        }
        await(() -> !FakeKishi.reports.isEmpty());
        int[][] frame = decode(FakeKishi.reports.get(0));
        assertArrayEquals(new int[]{0, 0, 0, 0}, frame[1]);
        assertTrue(frame[3][0] > 20);
        assertTrue(streamSink.isOperational());
    }

    @Test
    public void silentHapticsAreNotSent() throws Exception {
        attach();
        ready();
        for (int sequence = 0; sequence < 60; sequence++) {
            streamSink.offer(sequence, new byte[960]);
            Thread.sleep(2);
        }
        Thread.sleep(150);
        assertTrue("" + FakeKishi.reports.size(), FakeKishi.reports.isEmpty());
        assertTrue(playing.isEmpty());
    }

    @Test
    public void theTestPulseSendsOneGripThenTheOtherAndFallsSilent() throws Exception {
        attach();
        String marker = "Controller rumble: start of " + System.nanoTime();
        LimeLog.info(marker);
        ready();
        companion.toggleTestPulse(KEY);
        await(() -> route().testing);
        await(() -> !route().testing);

        // 360 ms a grip: 12 frames of 30 ms, each grip with a silent one at its end.
        int expected = 2 * 13;
        assertEquals(expected, FakeKishi.reports.size());
        assertArrayEquals(KishiFrames.report(30, 40, 0, 10), FakeKishi.reports.get(0));
        assertArrayEquals(KishiFrames.report(30, 0, 0, 10), FakeKishi.reports.get(12));
        assertArrayEquals(KishiFrames.report(30, 0, 40, 10), FakeKishi.reports.get(13));
        assertArrayEquals(KishiFrames.report(30, 0, 0, 10), FakeKishi.reports.get(expected - 1));
        Thread.sleep(300);
        assertEquals(expected, FakeKishi.reports.size());
        String report = LimeLog.getRedactedLog();
        assertTrue(report, report.substring(report.indexOf(marker))
                .contains("Controller rumble: Kishi frames: test sent " + expected + ", answered " + expected));

        companion.stop();
        await(() -> FakeKishi.releases.size() == 2);
        assertEquals(Arrays.asList("interface 4", "closed"), FakeKishi.releases);
        assertNull(streamSink);
        assertNull(rumbleSink);
    }

    @Test
    public void stoppingTheTestPulseEndsItWithASilentFrame() throws Exception {
        attach();
        ready();
        companion.toggleTestPulse(KEY);
        await(() -> route().testing && FakeKishi.reports.size() > 2);
        companion.toggleTestPulse(KEY);
        await(() -> !route().testing);
        int sent = FakeKishi.reports.size();
        assertTrue("stopped early: " + sent, sent < 13);
        assertArrayEquals(KishiFrames.report(30, 0, 0, 10), FakeKishi.reports.get(sent - 1));
        Thread.sleep(200);
        assertEquals(sent, FakeKishi.reports.size());
    }

    @Test
    public void aControllerThatTakesNoFramesIsGivenUpAndTheGamepadLeftAlone() throws Exception {
        attach();
        ready();
        FakeKishi.deaf = true;
        rumbleSink.rumble((short) 0xFFFF, (short) 0);
        await(() -> route().availability == WaveformBackendRegistry.Availability.FAILED);
        await(() -> FakeKishi.releases.size() == 2);
        assertNull(streamSink);
        assertNull(rumbleSink);
    }

    @Test
    public void anInterfaceAnotherAppHoldsIsNotUsed() throws Exception {
        FakeKishi.heldForGood = true;
        attach();
        companion.start();
        await(() -> route() != null && route().availability == WaveformBackendRegistry.Availability.FAILED);
        assertFalse(route().canTest);
        assertEquals(Arrays.asList("closed"), FakeKishi.releases);
        assertNull(rumbleSink);
    }

    private void ready() throws InterruptedException {
        companion.start();
        await(() -> route() != null && route().canTest && rumbleSink != null && streamSink != null);
    }

    /** 5 ms of stereo sine at {@code hz}, {@code left} and {@code right} of full scale, continuing with {@code index}. */
    private static byte[] tone(int index, double hz, double left, double right) {
        byte[] pcm = new byte[960];
        for (int i = 0; i < 240; i++) {
            double wave = Math.sin(2 * Math.PI * hz * (index * 240 + i) / 48_000);
            short l = (short) Math.round(wave * left * 32767);
            short r = (short) Math.round(wave * right * 32767);
            pcm[4 * i] = (byte) l;
            pcm[4 * i + 1] = (byte) (l >> 8);
            pcm[4 * i + 2] = (byte) r;
            pcm[4 * i + 3] = (byte) (r >> 8);
        }
        return pcm;
    }

    /** A frame read back by the published layout: duration, left strengths and pitch, right strengths and pitch. */
    private static int[][] decode(byte[] report) {
        assertEquals(20, report.length);
        int[] at = {40};
        int[][] frame = new int[5][];
        frame[0] = new int[]{take(report, at, 7)};
        for (int side = 0; side < 2; side++) {
            assertEquals(1, take(report, at, 1));
            int[] strength = new int[4];
            int pitch = -1;
            for (int i = 0; i < 4; i++) {
                strength[i] = take(report, at, 6);
                int here = take(report, at, 7);
                assertTrue("one pitch a grip", pitch < 0 || pitch == here);
                pitch = here;
            }
            assertEquals(0, take(report, at, 2));
            frame[1 + 2 * side] = strength;
            frame[2 + 2 * side] = new int[]{pitch};
        }
        return frame;
    }

    private static int take(byte[] data, int[] at, int count) {
        int value = 0;
        for (int i = 0; i < count; i++, at[0]++) {
            value = value << 1 | (data[at[0] / 8] >> (7 - at[0] % 8) & 1);
        }
        return value;
    }

    private UsbManager attach() {
        UsbManager manager = (UsbManager) context.getSystemService(Context.USB_SERVICE);
        ((ShadowUsbManager) Shadow.extract(manager))
                .addOrUpdateUsbDevice(kishi(WaveformBackendRegistry.PID_KISHI_ULTRA), true);
        return manager;
    }

    private WaveformBackendRegistry.RouteSnapshot route() {
        for (WaveformBackendRegistry.RouteSnapshot route : companion.getRoutes()) {
            if (KEY.equals(route.deviceKey)) return route;
        }
        return null;
    }

    private static WaveformBackendRegistry.Candidate match(WaveformBackendRegistry registry, UsbDevice device) {
        return registry.match(WaveformBackendRegistry.DeviceIdentity.fromUsbDevice(device));
    }

    /** The interfaces a Kishi Ultra's owner reported: the gamepad's, 3 for settings and 4 for vibration. */
    static UsbDevice kishi(int productId) {
        UsbDevice device = Shadow.newInstanceOf(UsbDevice.class);
        ReflectionHelpers.setField(device, "mName", KEY);
        ReflectionHelpers.setField(device, "mVendorId", WaveformBackendRegistry.VID_RAZER);
        ReflectionHelpers.setField(device, "mProductId", productId);
        ReflectionHelpers.setField(device, "mConfigurations", new UsbConfiguration[0]);
        ReflectionHelpers.setField(device, "mInterfaces", new UsbInterface[]{
                hid(0, endpoint(0x81, 64)), hid(1, endpoint(0x82, 16)), hid(2, endpoint(0x83, 16)),
                hid(3, endpoint(0x02, 16)), hid(4, endpoint(0x85, 64), endpoint(0x05, 64))});
        return device;
    }

    private static UsbInterface hid(int id, UsbEndpoint... endpoints) {
        UsbInterface iface = ReflectionHelpers.callConstructor(UsbInterface.class,
                ClassParameter.from(int.class, id), ClassParameter.from(int.class, 0),
                ClassParameter.from(String.class, null), ClassParameter.from(int.class, UsbConstants.USB_CLASS_HID),
                ClassParameter.from(int.class, 0), ClassParameter.from(int.class, 0));
        ReflectionHelpers.callInstanceMethod(iface, "setEndpoints",
                ClassParameter.from(Parcelable[].class, Arrays.copyOf(endpoints, endpoints.length, Parcelable[].class)));
        return iface;
    }

    private static UsbEndpoint endpoint(int address, int packet) {
        return ReflectionHelpers.callConstructor(UsbEndpoint.class,
                ClassParameter.from(int.class, address), ClassParameter.from(int.class, UsbConstants.USB_ENDPOINT_XFER_INT),
                ClassParameter.from(int.class, packet), ClassParameter.from(int.class, 1));
    }

    private static byte[] hex(String text) {
        byte[] bytes = new byte[text.length() / 2];
        for (int i = 0; i < bytes.length; i++) bytes[i] = (byte) Integer.parseInt(text.substring(2 * i, 2 * i + 2), 16);
        return bytes;
    }

    private static void sleep(long ms) {
        try {
            Thread.sleep(ms);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
    }

    private static void await(BooleanSupplier condition) throws InterruptedException {
        long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(10);
        while (!condition.getAsBoolean()) {
            if (System.nanoTime() > deadline) throw new AssertionError("Timed out");
            Thread.sleep(2);
        }
    }
}
