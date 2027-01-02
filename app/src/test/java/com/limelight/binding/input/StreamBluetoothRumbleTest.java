/**
 * End-to-end stream tests for the unified Bluetooth HID rumble fallback: late BluetoothHidHost
 * proxy bind and late device listing, PC capability announcement and withdrawal, four-motor and
 * trigger rumble, DS4 lightbar preservation, newest-level coalescing, stop at every ending
 * (pause, end of stream, controller removal, focus loss), problem-report diagnostics, Android 14
 * TV native vibrator preservation, and protection of USB / GameSir companions.
 */
package com.limelight.binding.input;

import static com.limelight.binding.input.ControllerPreparationTestSupport.JOYPAD;
import static com.limelight.binding.input.ControllerPreparationTestSupport.addInputDevice;
import static com.limelight.binding.input.haptics.FakeBtHidTransport.await;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.Manifest;
import android.app.Activity;
import android.app.Application;
import android.bluetooth.BluetoothAdapter;
import android.bluetooth.BluetoothDevice;
import android.content.ComponentName;
import android.content.pm.PackageManager;
import android.view.InputDevice;

import com.limelight.BuildConfig;
import com.limelight.binding.input.ControllerPreparationTestSupport.Connection;
import com.limelight.binding.input.haptics.BluetoothHidRumbleCompanion;
import com.limelight.binding.input.haptics.FakeBtHidTransport;
import com.limelight.binding.input.haptics.UsbRumbleSink;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.utils.ProblemReport;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowBuild;
import org.robolectric.util.ReflectionHelpers;

import java.time.Duration;
import java.util.List;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.function.BooleanSupplier;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = {ControllerPreparationTestSupport.ControllerBridge.class, ControllerMotors.class, ControllerLights.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class StreamBluetoothRumbleTest {
    private static final int ID = 6;
    private static final int MOTORS = MoonBridge.LI_CCAP_RUMBLE;
    private static final int TRIGGERS = MoonBridge.LI_CCAP_TRIGGER_RUMBLE;
    private static final String XBOX_STOP = "030F00000000FF00FF";

    private final Wire wire = new Wire();
    private final PreferenceConfiguration prefs = new PreferenceConfiguration();
    private ActivityController<Activity> screen;
    private ControllerHandler handler;
    private BluetoothHidRumbleCompanion companion;
    private FakeBtHidTransport transport;

    static final class Wire extends Connection {
        Wire() { super(73); }
        @Override public boolean canSendControllerInput() { return true; }
        synchronized int caps() { return arrivalCaps; }
        @Override public synchronized int sendControllerArrivalEvent(
                byte slot, short mask, byte type, int buttons, short caps) {
            return super.sendControllerArrivalEvent(slot, mask, type, buttons, caps);
        }
    }

    @Before
    public void setUp() {
        screen = Robolectric.buildActivity(Activity.class).create();
        shadowOf(screen.get().getApplication()).declareComponentUnbindable(
                new ComponentName("com.nvidia.blakepairing", "com.nvidia.blakepairing.AccessoryService"));
        ControllerMotors.reset();
        prefs.multiController = true;
        prefs.sendControllers = true;
        prefs.disableRumble = false;
        ReflectionHelpers.callStaticMethod(ProblemReport.class, "clearControllerRumbleForTests");
    }

    @After
    public void tearDown() {
        if (transport != null) transport.hold(false);
        if (companion != null) companion.stop();
        if (handler != null) handler.destroy();
        screen.close();
    }

    private static void permission(boolean granted) {
        Application app = RuntimeEnvironment.getApplication();
        if (granted) shadowOf(app).grantPermissions(Manifest.permission.BLUETOOTH_CONNECT);
        else shadowOf(app).denyPermissions(Manifest.permission.BLUETOOTH_CONNECT);
    }

    private static BluetoothDevice btDevice(String mac, String name) {
        BluetoothDevice d = BluetoothAdapter.getDefaultAdapter().getRemoteDevice(mac);
        Shadows.shadowOf(d).setName(name);
        return d;
    }

    private ControllerHandler.InputDeviceContext joinPad(int vid, int pid, String name) {
        handler = new ControllerHandler(screen.get(), wire, null, prefs);
        addInputDevice(screen.get(), ID, true, JOYPAD, name, vid, pid);
        ControllerHandler.InputDeviceContext pad =
                handler.slots.getOrCreateInputDeviceContext(ID, InputDevice.getDevice(ID));
        ControllerPreparationTestSupport.send(handler, pad);
        return pad;
    }

    private static String report() {
        return ReflectionHelpers.callStaticMethod(ProblemReport.class, "controllerRumbleSection");
    }

    /** Advances the Robolectric worker looper and virtual clock until {@code done} holds. */
    private void awaitWithClock(String what, BooleanSupplier done) {
        long deadline = System.nanoTime() + 5_000_000_000L;
        while (!done.getAsBoolean()) {
            if (System.nanoTime() > deadline) {
                throw new AssertionError("still waiting: " + what + ", sent="
                        + (transport != null ? transport.sentHex() : "null"));
            }
            android.os.Looper looper = FakeBtHidTransport.workerLooper(companion);
            if (looper != null) {
                shadowOf(looper).idleFor(25L, TimeUnit.MILLISECONDS);
            } else {
                org.robolectric.shadows.ShadowSystemClock.advanceBy(Duration.ofMillis(25L));
            }
            try {
                Thread.sleep(2);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                throw new AssertionError(e);
            }
        }
    }

    @Test
    public void lateServiceBindAnnouncesAndDisconnectWithdrawsCapabilitiesAndUpdatesReport() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        permission(true);
        ControllerHandler.InputDeviceContext pad = joinPad(0x045E, 0x0B13, "Xbox Wireless Controller");
        BluetoothDevice bt = btDevice("00:11:22:33:44:55", "Xbox Wireless Controller");
        transport = new FakeBtHidTransport(false, bt);
        companion = FakeBtHidTransport.createCompanion(screen.get(), handler, transport);
        companion.start();

        assertEquals(0, wire.caps() & (MOTORS | TRIGGERS));
        if (BuildConfig.BLUETOOTH_HID_RUMBLE) {
            assertTrue(report(), report().contains("route=bt-hid-waiting"));
        }

        // Late BluetoothHidHost proxy bind -> PC learns of both rumble and trigger rumble.
        transport.setConnected(true);
        awaitWithClock("announced", () -> (wire.caps() & (MOTORS | TRIGGERS)) == (MOTORS | TRIGGERS)
                && report().contains("route=bt-hid"));

        // Service disconnect -> PC drops rumble capabilities and report says bt-hid-lost.
        transport.setConnected(false);
        awaitWithClock("taken back", () -> (wire.caps() & (MOTORS | TRIGGERS)) == 0
                && report().contains("route=bt-hid-lost"));

        // Reconnect restores it again.
        transport.setConnected(true);
        awaitWithClock("restored", () -> (wire.caps() & (MOTORS | TRIGGERS)) == (MOTORS | TRIGGERS)
                && report().contains("route=bt-hid"));
    }

    @Test
    public void lateDeviceListingInHidHostStillAttaches() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        permission(true);
        joinPad(0x045E, 0x0B20, "Xbox Wireless Controller");
        transport = new FakeBtHidTransport(true);
        companion = FakeBtHidTransport.createCompanion(screen.get(), handler, transport);
        companion.start();

        assertEquals(0, wire.caps() & (MOTORS | TRIGGERS));
        transport.setDevices(btDevice("00:11:22:33:44:66", "Xbox Wireless Controller"));
        awaitWithClock("attached on retry", () -> (wire.caps() & (MOTORS | TRIGGERS)) == (MOTORS | TRIGGERS));
    }

    @Test
    public void xboxAllFourMotorsPlayAndStop() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        permission(true);
        ControllerHandler.InputDeviceContext pad = joinPad(0x045E, 0x0B13, "Xbox Wireless Controller");
        transport = new FakeBtHidTransport(true, btDevice("00:11:22:33:44:55", "Xbox Wireless Controller"));
        companion = FakeBtHidTransport.createCompanion(screen.get(), handler, transport);
        companion.start();
        awaitWithClock("attached", () -> (wire.caps() & (MOTORS | TRIGGERS)) == (MOTORS | TRIGGERS));

        handler.handleRumble(pad.controllerNumber, (short) 0xFFFF, (short) 0xFFFF);
        awaitWithClock("main motors", () -> "030F00006464FF00FF".equals(transport.lastHex()));

        handler.handleRumbleTriggers(pad.controllerNumber, (short) 0xFFFF, (short) 0);
        awaitWithClock("left trigger too", () -> "030F64006464FF00FF".equals(transport.lastHex()));

        handler.handleRumbleTriggers(pad.controllerNumber, (short) 0, (short) 0);
        handler.handleRumble(pad.controllerNumber, (short) 0, (short) 0);
        awaitWithClock("stopped", () -> XBOX_STOP.equals(transport.lastHex()));
    }

    @Test
    public void ds4PreservesLedColorAndNeverAdvertisesTriggerRumble() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        permission(true);
        ControllerHandler.InputDeviceContext pad = joinPad(0x054C, 0x09CC, "Wireless Controller");
        transport = new FakeBtHidTransport(true, btDevice("00:11:22:33:44:77", "Wireless Controller"));
        companion = FakeBtHidTransport.createCompanion(screen.get(), handler, transport);
        companion.start();
        await("attached", () -> (wire.caps() & MOTORS) == MOTORS);
        assertEquals(0, wire.caps() & TRIGGERS);

        handler.handleSetControllerLED(pad.controllerNumber, (byte) 0x12, (byte) 0x34, (byte) 0x56);
        handler.handleRumble(pad.controllerNumber, (short) 0x8000, (short) 0x4000);
        await("ds4 report sent", () -> !transport.sentHex().isEmpty());
        String hex = transport.lastHex();
        assertEquals(156, hex.length());
        assertTrue(hex, hex.startsWith("11C0000300004080123456"));
    }

    @Test
    public void newestLevelWinsWhileSendingHangs() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        permission(true);
        ControllerHandler.InputDeviceContext pad = joinPad(0x2DC8, 0x202F, "8BitDo Ultimate 3");
        transport = new FakeBtHidTransport(true, btDevice("00:11:22:33:44:88", "8BitDo Ultimate 3"));
        companion = FakeBtHidTransport.createCompanion(screen.get(), handler, transport);
        companion.start();
        await("attached", () -> (wire.caps() & (MOTORS | TRIGGERS)) == (MOTORS | TRIGGERS));

        transport.hold(true);
        handler.handleRumble(pad.controllerNumber, (short) 0x0100, (short) 0);
        await("first report in flight", transport::sending);

        for (int level = 2; level <= 200; level++) {
            handler.handleRumble(pad.controllerNumber, (short) (level << 8), (short) 0);
        }
        transport.hold(false);
        awaitWithClock("newest level delivered", () -> "05C8000000".equals(transport.lastHex()));
        List<String> sent = transport.sentHex();
        assertEquals("0501000000", sent.get(0));
        assertEquals("05C8000000", sent.get(sent.size() - 1));
        assertTrue("intermediate levels coalesced: " + sent.size(), sent.size() <= 3);
    }

    @Test
    public void stopIsSentOnStreamEndPauseBackgroundAndControllerRemoval() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        // 1) Stream end (companion.stop() sends zero BEFORE transport closes!)
        permission(true);
        ControllerHandler.InputDeviceContext pad = joinPad(0x045E, 0x0B13, "Xbox Wireless Controller");
        transport = new FakeBtHidTransport(true, btDevice("00:11:22:33:44:55", "Xbox Wireless Controller"));
        companion = FakeBtHidTransport.createCompanion(screen.get(), handler, transport);
        companion.start();
        awaitWithClock("attached", () -> (wire.caps() & MOTORS) == MOTORS);

        handler.handleRumble(pad.controllerNumber, (short) 0x8000, (short) 0);
        awaitWithClock("playing", () -> "030F00003200FF00FF".equals(transport.lastHex()));

        // Pause / focus loss / app in background
        handler.rumble.pauseRumble(true);
        awaitWithClock("stopped on pause", () -> XBOX_STOP.equals(transport.lastHex()));

        // Resume replays latest level
        handler.rumble.pauseRumble(false);
        awaitWithClock("replayed on resume", () -> "030F00003200FF00FF".equals(transport.lastHex()));

        // End of stream sends zero report BEFORE closing BluetoothHidHost proxy
        companion.stop();
        assertTrue(transport.isClosed());
        assertEquals(XBOX_STOP, transport.lastHex());
        companion = null;

        // 2) Controller removal sends stop
        transport = new FakeBtHidTransport(true, btDevice("00:11:22:33:44:55", "Xbox Wireless Controller"));
        companion = FakeBtHidTransport.createCompanion(screen.get(), handler, transport);
        companion.start();
        awaitWithClock("re-attached", () -> handler.companionRumbleSinks.containsKey(pad.controllerNumber));
        handler.handleRumble(pad.controllerNumber, (short) 0xA000, (short) 0);
        awaitWithClock("playing again", () -> transport.lastHex() != null && !XBOX_STOP.equals(transport.lastHex()));

        handler.onInputDeviceRemoved(ID);
        awaitWithClock("stopped on removal", () -> XBOX_STOP.equals(transport.lastHex()));
    }

    @Test
    public void stopArrivingWhileFirstNonZeroSendIsInFlightStillSendsZero() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        permission(true);
        ControllerHandler.InputDeviceContext pad = joinPad(0x045E, 0x0B13, "Xbox Wireless Controller");
        transport = new FakeBtHidTransport(true, btDevice("00:11:22:33:44:55", "Xbox Wireless Controller"));
        companion = FakeBtHidTransport.createCompanion(screen.get(), handler, transport);
        companion.start();
        awaitWithClock("attached", () -> (wire.caps() & MOTORS) == MOTORS);

        // Case 1: pauseRumble(true) / backgrounding arrives while the very first non-zero send is blocked in flight.
        transport.hold(true);
        handler.handleRumble(pad.controllerNumber, (short) 0x8000, (short) 0);
        await("first non-zero send in flight", transport::sending);

        handler.rumble.pauseRumble(true);
        transport.hold(false);
        awaitWithClock("zero report sent after in-flight non-zero on pause", () -> XBOX_STOP.equals(transport.lastHex()));

        // Case 2: companion.stop() (stream end) arrives while a fresh non-zero send after zero is blocked in flight.
        handler.rumble.pauseRumble(false);
        awaitWithClock("resumed", () -> "030F00003200FF00FF".equals(transport.lastHex()));
        handler.handleRumble(pad.controllerNumber, (short) 0, (short) 0);
        awaitWithClock("cleared to zero", () -> XBOX_STOP.equals(transport.lastHex()));

        // Advance past the 20 ms Xbox pacing interval before holding so the fresh non-zero send posts immediately.
        org.robolectric.shadows.ShadowSystemClock.advanceBy(Duration.ofMillis(25L));
        transport.hold(true);
        handler.handleRumble(pad.controllerNumber, (short) 0xA000, (short) 0);
        await("fresh non-zero send in flight", transport::sending);

        Thread releaser = new Thread(() -> {
            try {
                Thread.sleep(30);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
            transport.hold(false);
        });
        releaser.start();
        companion.stop();
        try {
            releaser.join(1000);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
        assertTrue(transport.isClosed());
        assertEquals("zero report must be sent before closing transport", XBOX_STOP, transport.lastHex());
        companion = null;
    }

    @Test
    public void nothingSentToControllerThatNeverVibrated() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        permission(true);
        joinPad(0x045E, 0x0B13, "Xbox Wireless Controller");
        transport = new FakeBtHidTransport(true, btDevice("00:11:22:33:44:55", "Xbox Wireless Controller"));
        companion = FakeBtHidTransport.createCompanion(screen.get(), handler, transport);
        companion.start();
        await("attached", () -> (wire.caps() & MOTORS) == MOTORS);

        companion.stop();
        companion = null;
        assertTrue("No reports should be sent if pad never vibrated", transport.sentHex().isEmpty());
    }

    @Test
    public void threeSendFailuresDetachAndWithdrawCapabilities() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        permission(true);
        ControllerHandler.InputDeviceContext pad = joinPad(0x045E, 0x0B13, "Xbox Wireless Controller");
        transport = new FakeBtHidTransport(true, btDevice("00:11:22:33:44:55", "Xbox Wireless Controller"));
        companion = FakeBtHidTransport.createCompanion(screen.get(), handler, transport);
        companion.start();
        await("attached", () -> (wire.caps() & (MOTORS | TRIGGERS)) == (MOTORS | TRIGGERS));

        transport.refuseSends = true;
        for (int i = 1; i <= 5 && (wire.caps() & MOTORS) != 0; i++) {
            int before = transport.sentHex().size();
            handler.handleRumble(pad.controllerNumber, (short) (i * 0x1000), (short) 0);
            awaitWithClock("attempt " + i, () -> transport.sentHex().size() > before || (wire.caps() & MOTORS) == 0);
        }
        awaitWithClock("detached after 3 failures", () -> (wire.caps() & (MOTORS | TRIGGERS)) == 0);
        assertTrue(report(), report().contains("route=bt-hid-lost"));
    }

    @Test
    public void tclAndroid14WithAndroidVibratorKeepsAndroidPathAndThrottle() {
        shadowOf(screen.get().getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        ShadowBuild.setManufacturer("TCL");
        ShadowBuild.setBrand("TCL");
        ControllerMotors.offered = 2;
        permission(true);

        ControllerHandler.InputDeviceContext pad = joinPad(0x045E, 0x0B13, "Xbox Wireless Controller");
        assertTrue("Android 14 TV must still pace Android vibrators on fallback", handler.throttleInputRumble);
        transport = new FakeBtHidTransport(true, btDevice("00:11:22:33:44:55", "Xbox Wireless Controller"));
        companion = FakeBtHidTransport.createCompanion(screen.get(), handler, transport);
        companion.start();

        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            assertNotNull("Store builds keep Android VibratorManager", pad.vibratorManager);
            assertFalse(pad.btNeedsPermission);
            assertEquals(MOTORS, wire.caps() & (MOTORS | TRIGGERS));
            try {
                Thread.sleep(60);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
            assertFalse(handler.companionRumbleSinks.containsKey(pad.controllerNumber));
            return;
        }

        // GitHub builds bypass Android's vibrator completely on Android 14 TV with permission.
        assertTrue(pad.btDirectPreferred);
        assertFalse(pad.btNeedsPermission);
        assertEquals(null, pad.vibratorManager);
        assertEquals(null, pad.vibrator);
        awaitWithClock("attached directly on Android 14 TV",
                () -> (wire.caps() & (MOTORS | TRIGGERS)) == (MOTORS | TRIGGERS)
                        && report().contains("route=bt-hid"));

        handler.handleRumble(pad.controllerNumber, (short) 0x8000, (short) 0);
        awaitWithClock("playing over BT HID", () -> "030F00003200FF00FF".equals(transport.lastHex()));
        handler.rumble.pauseRumble(true);
        awaitWithClock("paused over BT HID", () -> XBOX_STOP.equals(transport.lastHex()));
        handler.onInputDeviceRemoved(ID);
        companion.stop();
        companion = null;
        assertEquals("must never call Android vibrator cancel()", 0, ControllerMotors.cancelCalls);
    }

    @Test
    public void android14TvDirectFailureFallsBackToPacedAndroidPath() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        shadowOf(screen.get().getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        ControllerMotors.offered = 2;
        permission(true);

        // Case 1: BluetoothHidHost service disconnect.
        ControllerHandler.InputDeviceContext pad = joinPad(0x045E, 0x0B13, "Xbox Wireless Controller");
        transport = new FakeBtHidTransport(true, btDevice("00:11:22:33:44:55", "Xbox Wireless Controller"));
        companion = FakeBtHidTransport.createCompanion(screen.get(), handler, transport);
        companion.start();
        awaitWithClock("direct attached", () -> handler.companionRumbleSinks.containsKey(pad.controllerNumber));
        assertEquals(null, pad.vibratorManager);

        transport.setConnected(false);
        awaitWithClock("fell back on disconnect", () -> pad.vibratorManager != null
                && !handler.companionRumbleSinks.containsKey(pad.controllerNumber)
                && report().contains("route=bt-hid-lost,vm-multi"));
        assertTrue(pad.btDirectFailed);
        assertTrue(handler.throttleInputRumble);
        assertEquals(MOTORS, wire.caps() & (MOTORS | TRIGGERS));
        companion.stop();
        companion = null;
        handler.destroy();
        handler = null;

        // Case 2: three consecutive send failures.
        ReflectionHelpers.callStaticMethod(ProblemReport.class, "clearControllerRumbleForTests");
        ControllerHandler.InputDeviceContext pad2 = joinPad(0x045E, 0x0B13, "Xbox Wireless Controller");
        transport = new FakeBtHidTransport(true, btDevice("00:11:22:33:44:55", "Xbox Wireless Controller"));
        companion = FakeBtHidTransport.createCompanion(screen.get(), handler, transport);
        companion.start();
        awaitWithClock("direct attached 2", () -> handler.companionRumbleSinks.containsKey(pad2.controllerNumber));

        transport.refuseSends = true;
        for (int i = 1; i <= 5 && !pad2.btDirectFailed; i++) {
            int before = transport.sentHex().size();
            handler.handleRumble(pad2.controllerNumber, (short) (i * 0x1000), (short) 0);
            awaitWithClock("failure attempt " + i, () -> transport.sentHex().size() > before || pad2.btDirectFailed);
        }
        awaitWithClock("fell back after 3 failures", () -> pad2.vibratorManager != null
                && !handler.companionRumbleSinks.containsKey(pad2.controllerNumber)
                && report().contains("route=bt-hid-lost,vm-multi"));
        assertTrue(pad2.btDirectFailed);
        assertTrue(handler.throttleInputRumble);
    }

    @Test
    public void android14TvWithoutPermissionKeepsPacedAndroidPathAndSwitchesOnGrantWithoutCancel() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        shadowOf(screen.get().getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        ControllerMotors.offered = 2;
        permission(false);

        ControllerHandler.InputDeviceContext pad = joinPad(0x045E, 0x0B13, "Xbox Wireless Controller");
        assertNotNull("keeps Android VibratorManager until permission is granted", pad.vibratorManager);
        assertTrue(handler.throttleInputRumble);
        assertTrue(pad.btNeedsPermission);
        assertTrue(report(), report().contains("route=vm-multi,bt-hid-no-permission"));

        permission(true);
        handler.bluetoothPermissionGranted();
        assertFalse(pad.btNeedsPermission);
        assertTrue(pad.btDirectPreferred);
        assertEquals("must drop Android vibrator on switch", null, pad.vibratorManager);
        assertEquals("must never call Android cancel() when switching", 0, ControllerMotors.cancelCalls);
        assertTrue(report(), report().contains("route=bt-hid-waiting"));
    }

    @Test
    public void phoneOnAndroid14WithAndroidVibratorNeverAttachesBluetoothSink() {
        shadowOf(screen.get().getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, false);
        shadowOf(screen.get().getPackageManager()).setSystemFeature(PackageManager.FEATURE_TELEVISION, false);
        ControllerMotors.offered = 2;
        permission(true);

        ControllerHandler.InputDeviceContext pad = joinPad(0x045E, 0x0B13, "Xbox Wireless Controller");
        assertNotNull(pad.vibratorManager);
        assertFalse(pad.btDirectPreferred);
        transport = new FakeBtHidTransport(true, btDevice("00:11:22:33:44:55", "Xbox Wireless Controller"));
        companion = FakeBtHidTransport.createCompanion(screen.get(), handler, transport);
        companion.start();
        try {
            Thread.sleep(60);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
        assertFalse(handler.companionRumbleSinks.containsKey(pad.controllerNumber));
    }

    @Test
    public void android14TvFallsBackWhenServiceNeverConnectsOrOpenFailsAndTakesOverLater() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        shadowOf(screen.get().getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        ControllerMotors.offered = 2;
        permission(true);

        // Case 1: onServiceConnected never arrives -> 5 s timeout falls back to paced Android; late connect takes over.
        ControllerHandler.InputDeviceContext pad = joinPad(0x045E, 0x0B13, "Xbox Wireless Controller");
        transport = new FakeBtHidTransport(false, btDevice("00:11:22:33:44:55", "Xbox Wireless Controller"));
        companion = FakeBtHidTransport.createCompanion(screen.get(), handler, transport, 60L);
        companion.start();
        assertEquals(null, pad.vibratorManager);

        awaitWithClock("timed out to paced Android", () -> pad.vibratorManager != null
                && report().contains("route=bt-hid-off,vm-multi"));
        assertTrue(handler.throttleInputRumble);
        assertFalse(pad.btDirectFailed);
        assertEquals(0, ControllerMotors.cancelCalls);

        // Service arrives late -> direct BT takes over again without calling Android cancel().
        transport.setConnected(true);
        awaitWithClock("direct BT took over after late connect", () -> pad.vibratorManager == null
                && handler.companionRumbleSinks.containsKey(pad.controllerNumber)
                && report().contains("route=bt-hid"));
        assertEquals(0, ControllerMotors.cancelCalls);
        companion.stop();
        companion = null;
        handler.destroy();
        handler = null;

        // Case 2: open() fails immediately (e.g. getProfileProxy returns false / throws / empty methods).
        ReflectionHelpers.callStaticMethod(ProblemReport.class, "clearControllerRumbleForTests");
        ControllerHandler.InputDeviceContext pad2 = joinPad(0x045E, 0x0B13, "Xbox Wireless Controller");
        transport = new FakeBtHidTransport(false, btDevice("00:11:22:33:44:55", "Xbox Wireless Controller"));
        transport.failOnOpen = true;
        companion = FakeBtHidTransport.createCompanion(screen.get(), handler, transport, 5_000L);
        companion.start();

        awaitWithClock("immediate fallback when open fails", () -> pad2.vibratorManager != null
                && report().contains("route=bt-hid-off,vm-multi"));
        assertTrue(handler.throttleInputRumble);
        assertEquals(0, ControllerMotors.cancelCalls);
    }

    @Test
    public void android14TvFallsBackWhenDeviceNotFoundAfterAllLookupsAndTakesOverLater() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        shadowOf(screen.get().getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        ControllerMotors.offered = 2;
        permission(true);

        ControllerHandler.InputDeviceContext pad = joinPad(0x045E, 0x0B13, "Xbox Wireless Controller");
        transport = new FakeBtHidTransport(true);
        companion = FakeBtHidTransport.createCompanion(screen.get(), handler, transport, 5_000L);
        companion.start();

        awaitWithClock("lookup exhausted -> paced Android", () -> pad.vibratorManager != null
                && report().contains("route=bt-hid-off,vm-multi"));
        assertTrue(handler.throttleInputRumble);
        assertFalse(pad.btDirectFailed);
        assertEquals(0, ControllerMotors.cancelCalls);

        // Controller appears later in BluetoothHidHost -> direct BT takes over again.
        transport.setDevices(btDevice("00:11:22:33:44:55", "Xbox Wireless Controller"));
        handler.notifySlotTopologyChanged();
        awaitWithClock("direct BT took over after late device listing", () -> pad.vibratorManager == null
                && handler.companionRumbleSinks.containsKey(pad.controllerNumber)
                && report().contains("route=bt-hid"));
        assertEquals(0, ControllerMotors.cancelCalls);
    }

    @Test
    public void android14TvReconnectsDirectlyWhenControllerRemovedAndReaddedMidStream() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        shadowOf(screen.get().getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        ControllerMotors.offered = 2;
        permission(true);

        ControllerHandler.InputDeviceContext pad = joinPad(0x045E, 0x0B13, "Xbox Wireless Controller");
        transport = new FakeBtHidTransport(true, btDevice("00:11:22:33:44:55", "Xbox Wireless Controller"));
        companion = FakeBtHidTransport.createCompanion(screen.get(), handler, transport);
        companion.start();
        awaitWithClock("initial direct attach", () -> handler.companionRumbleSinks.containsKey(pad.controllerNumber)
                && report().contains("route=bt-hid"));

        // Disconnect and reconnect mid-stream with a new InputDevice ID (same MAC/VID/PID).
        removeFromInputManager(ID);
        handler.onInputDeviceRemoved(ID);
        ReflectionHelpers.callStaticMethod(ProblemReport.class, "clearControllerRumbleForTests");
        int newId = 12;
        addInputDevice(screen.get(), newId, true, JOYPAD, "Xbox Wireless Controller", 0x045E, 0x0B13);
        ControllerHandler.InputDeviceContext pad2 =
                handler.slots.getOrCreateInputDeviceContext(newId, InputDevice.getDevice(newId));
        ControllerPreparationTestSupport.send(handler, pad2);
        handler.notifySlotTopologyChanged();

        awaitWithClock("re-attached directly with new deviceId", () -> pad2.vibratorManager == null
                && handler.companionRumbleSinks.containsKey(pad2.controllerNumber)
                && report().contains("route=bt-hid"));
        assertTrue(pad2.btDirectPreferred);
        assertEquals(0, ControllerMotors.cancelCalls);

        handler.handleRumble(pad2.controllerNumber, (short) 0x8000, (short) 0);
        awaitWithClock("plays over BT after reconnect", () -> "030F00003200FF00FF".equals(transport.lastHex()));
    }

    private void removeFromInputManager(int id) {
        try {
            Object global = ReflectionHelpers.callStaticMethod(
                    Class.forName("android.hardware.input.InputManagerGlobal"), "getInstance");
            android.util.SparseArray<InputDevice> devices = ReflectionHelpers.callInstanceMethod(
                    org.robolectric.shadow.api.Shadow.extract(global), "getInputDevices");
            devices.remove(id);
        } catch (ClassNotFoundException e) {
            throw new AssertionError(e);
        }
    }

    @Test
    public void usbOrGameSirCompanionIsNeverDisplacedByBluetoothFallback() {
        permission(true);
        ControllerHandler.InputDeviceContext pad = joinPad(0x054C, 0x09CC, "Wireless Controller");
        AtomicInteger gameSirCalls = new AtomicInteger();
        UsbRumbleSink existingUsbCompanion = new UsbRumbleSink() {
            @Override public void rumble(short low, short high) { gameSirCalls.incrementAndGet(); }
            @Override public void stop() {}
        };
        handler.registerCompanionRumbleSink(pad.controllerNumber, existingUsbCompanion);

        transport = new FakeBtHidTransport(true, btDevice("00:11:22:33:44:99", "Wireless Controller"));
        companion = FakeBtHidTransport.createCompanion(screen.get(), handler, transport);
        companion.start();
        try {
            Thread.sleep(60);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
        assertSame(existingUsbCompanion, handler.companionRumbleSinks.get(pad.controllerNumber));
        handler.handleRumble(pad.controllerNumber, (short) 0x8000, (short) 0);
        assertTrue(gameSirCalls.get() > 0);
        assertTrue(transport.sentHex().isEmpty());
    }

    @Test
    public void withoutPermissionNothingIsAnnouncedUntilGranted() {
        if (!BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        permission(false);
        ControllerHandler.InputDeviceContext pad = joinPad(0x045E, 0x0B13, "Xbox Wireless Controller");
        assertTrue(pad.btNeedsPermission);
        assertTrue(handler.rumbleNeedsBluetoothPermission());
        assertEquals(0, wire.caps() & (MOTORS | TRIGGERS));
        assertTrue(report(), report().contains("route=bt-hid-no-permission"));

        permission(true);
        handler.bluetoothPermissionGranted();
        assertFalse(handler.rumbleNeedsBluetoothPermission());
        assertTrue(report(), report().contains("route=bt-hid-waiting"));
        assertEquals("only once BT HID attaches", 0, wire.caps() & (MOTORS | TRIGGERS));
    }

    @Test
    public void rumbleSwitchedOffAsksForNothing() {
        prefs.disableRumble = true;
        permission(false);
        ControllerHandler.InputDeviceContext pad = joinPad(0x045E, 0x0B13, "Xbox Wireless Controller");
        assertFalse(pad.btNeedsPermission);
        assertFalse(handler.rumbleNeedsBluetoothPermission());
    }

    @Test
    public void storeBuildNeverAttachesOrAsksForBluetoothFallback() {
        if (BuildConfig.BLUETOOTH_HID_RUMBLE) {
            return;
        }
        permission(true);
        ControllerHandler.InputDeviceContext pad = joinPad(0x045E, 0x0B13, "Xbox Wireless Controller");
        assertFalse(pad.btNeedsPermission);
        assertFalse(handler.rumbleNeedsBluetoothPermission());
        transport = new FakeBtHidTransport(true, btDevice("00:11:22:33:44:55", "Xbox Wireless Controller"));
        companion = FakeBtHidTransport.createCompanion(screen.get(), handler, transport);
        companion.start();
        android.os.Looper looper = FakeBtHidTransport.workerLooper(companion);
        if (looper != null) {
            shadowOf(looper).idleFor(100L, TimeUnit.MILLISECONDS);
        }
        assertEquals(0, wire.caps() & (MOTORS | TRIGGERS));
        assertFalse(handler.companionRumbleSinks.containsKey(pad.controllerNumber));
    }
}
