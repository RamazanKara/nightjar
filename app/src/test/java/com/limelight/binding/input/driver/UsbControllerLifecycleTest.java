package com.limelight.binding.input.driver;

import android.app.Activity;
import android.app.Application;
import android.content.BroadcastReceiver;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.hardware.input.InputManager;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbDeviceConnection;
import android.hardware.usb.UsbManager;
import android.os.Looper;
import android.view.InputDevice;

import com.limelight.binding.input.ControllerHandler;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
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
import org.robolectric.annotation.LooperMode;
import org.robolectric.shadow.api.Shadow;
import org.robolectric.shadows.ShadowInputDevice;
import org.robolectric.shadows.ShadowUsbManager;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.FutureTask;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

// Android 13 registers the service's unexported USB receiver without a manifest permission.
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, application = Application.class,
        shadows = {UsbPads.Connection.class, com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class UsbControllerLifecycleTest {
    private final Application app = RuntimeEnvironment.getApplication();
    private final UsbPads.Recorder listener = new UsbPads.Recorder();
    private ServiceController<UsbDriverService> service;

    @Before
    public void resetPads() {
        UsbPads.Connection.reset();
        java.util.Set<?> shortStays = ReflectionHelpers.getStaticField(EightBitDoReceiver.class, "shortStays");
        shortStays.clear();
    }

    @After
    public void stopService() {
        if (service != null) service.destroy();
    }

    private ShadowUsbManager usbManager() {
        return shadowOf((UsbManager) app.getSystemService(Context.USB_SERVICE));
    }

    private UsbDriverService.UsbDriverBinder bind(UsbDevice pad) {
        android.preference.PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean("checkbox_usb_driver", true).putBoolean("checkbox_usb_dualsense", true).commit();
        usbManager().addOrUpdateUsbDevice(pad, true);
        service = Robolectric.buildService(UsbDriverService.class).create();
        UsbDriverService.UsbDriverBinder binder = (UsbDriverService.UsbDriverBinder) service.get().onBind(new Intent());
        binder.setListener(listener);
        return binder;
    }

    private void detach(UsbDevice pad) {
        usbManager().removeUsbDevice(pad);
        app.sendBroadcast(new Intent(UsbManager.ACTION_USB_DEVICE_DETACHED).putExtra(UsbManager.EXTRA_DEVICE, pad));
    }

    // Pro 3 receiver in Xbox mode, as enumerated in https://github.com/paroj/xpad/issues/356.
    // The VID/PID is shared with other models. Neither the name nor the ID selects the driver.
    private UsbDevice xboxReceiver() {
        return xboxReceiver("/dev/bus/usb/001/030");
    }

    private UsbDevice xboxReceiver(String name) {
        return UsbPads.device(name, 0x2dc8, 0x310b,
                UsbPads.usbInterface(0, 0xff, 0x5d, 1, UsbPads.endpoint(0x81, 32), UsbPads.endpoint(1, 32)),
                UsbPads.usbInterface(1, 3, 1, 1), UsbPads.usbInterface(2, 3, 0, 0));
    }

    private void listInput(UsbDevice usb, int id, int sources) {
        InputDevice input = ShadowInputDevice.makeInputDeviceNamed("Receiver");
        ReflectionHelpers.setField(input, "mId", id);
        ReflectionHelpers.setField(input, "mVendorId", usb.getVendorId());
        ReflectionHelpers.setField(input, "mProductId", usb.getProductId());
        ReflectionHelpers.setField(input, "mSources", sources);
        shadowOf((InputManager) app.getSystemService(Context.INPUT_SERVICE)).addInputDevice(input);
    }

    @Test public void aCompositeReceiverWaitsForAndroidsPadButNotWhenTheUsbDriverIsForced() {
        UsbDevice receiver = xboxReceiver();
        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(app);
        for (int id : new int[] {0x3109, 0x310b, 0x310a}) {
            UsbDevice pad = UsbPads.device("receiver", 0x2dc8, id,
                    receiver.getInterface(0), receiver.getInterface(1), receiver.getInterface(2));
            assertEquals(1, AbstractXboxController.interfacesToClaim(pad));
            listInput(pad, id, InputDevice.SOURCE_KEYBOARD);
            assertTrue(UsbDriverService.shouldClaimDevice(pad, config));
            assertTrue(UsbDriverService.waitForGamepad(pad, config));
            config.bindAllUsb = true;
            assertFalse(UsbDriverService.waitForGamepad(pad, config));
            config.bindAllUsb = false;
            listInput(pad, id + 100, InputDevice.SOURCE_JOYSTICK);
            assertFalse(UsbDriverService.waitForGamepad(pad, config));
            assertFalse(UsbDriverService.shouldClaimDevice(pad, config));
        }
    }

    @Test public void aReceiversKeyboardAloneDoesNotCountAsAnAndroidController() {
        UsbDevice receiver = xboxReceiver();
        listInput(receiver, 21, InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_MOUSE);
        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(app);
        assertTrue(UsbDriverService.shouldClaimDevice(receiver, config));
        assertTrue(WiredXboxRumble.listed(receiver).isEmpty());
        UsbDevice differentLayout = UsbPads.device("other", 0x2dc8, 0x310b, receiver.getInterface(0));
        assertFalse(UsbDriverService.shouldClaimDevice(differentLayout, config));
        config.usbDriver = false;
        assertFalse(UsbDriverService.shouldClaimDevice(receiver, config));
        config.usbDriver = true;
        listInput(receiver, 22, InputDevice.SOURCE_GAMEPAD | InputDevice.SOURCE_KEYBOARD);
        assertFalse(UsbDriverService.shouldClaimDevice(receiver, config));
        assertEquals(1, WiredXboxRumble.listed(receiver).size());
        config.bindAllUsb = true;
        assertTrue(UsbDriverService.shouldClaimDevice(receiver, config));
        assertFalse(UsbDriverService.shouldClaimDevice(UsbPads.switchPro("switch"), config));
        assertFalse(UsbDriverService.shouldClaimDevice(UsbPads.device("hid", 0x2dc8, 0x310b,
                UsbPads.usbInterface(0, 3, 0, 0)), config));
    }

    @Test public void theXboxDriverOnlyTakesTheReceiversGamepadInterface() throws Exception {
        UsbDevice receiver = xboxReceiver();
        listInput(receiver, 21, InputDevice.SOURCE_KEYBOARD);
        byte[] report = new byte[20];
        report[1] = 20;
        report[4] = 64;
        report[5] = (byte) 192;
        UsbPads.Connection.inputReport = report;
        UsbDriverService.UsbDriverBinder binder = bind(receiver);
        binder.start();
        UsbPads.await(() -> listener.has("state"));
        assertEquals(java.util.Collections.singletonList(0), UsbPads.Connection.claimedInterfaceIds);
        List<AbstractController> controllers = ReflectionHelpers.getField(service.get(), "controllers");
        assertEquals(1, controllers.size());
        AbstractController pad = controllers.get(0);
        assertTrue(pad instanceof Xbox360Controller);
        assertEquals(64 / 255f, pad.leftTrigger, .001f);
        assertEquals(192 / 255f, pad.rightTrigger, .001f);
        pad.rumble((short) 0x8000, (short) 0x4000);
        UsbPads.await(() -> UsbPads.Connection.outputs.stream().anyMatch(bytes ->
                java.util.Arrays.equals(bytes, new byte[] {0, 8, 0, (byte) 128, 64, 0, 0, 0})));
        binder.stop();
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        assertEquals(UsbPads.Connection.claimedInterfaceIds, UsbPads.Connection.releasedInterfaceIds);
    }

    @Test
    public void aPadThatStallsWhileStartingNeitherHoldsTheMainThreadNorLeaks() throws Exception {
        // A failing pad: its feature reads stall until the gate opens, so nothing that waited
        // for one can come back before then, however slowly the test machine runs.
        UsbPads.Connection.controlGate = new CountDownLatch(1);
        UsbPads.Connection.holdControls = true;
        UsbDevice pad = UsbPads.dualSense("/dev/bus/usb/001/002");
        UsbDriverService.UsbDriverBinder binder = bind(pad);
        binder.start();
        assertEquals("Starting the USB driver waited for the pad", 0, UsbPads.Connection.controlsEnded.get());
        UsbPads.await(UsbPads.Connection.controlHeld::get);
        assertFalse(UsbPads.Connection.controlThreads.contains(Thread.currentThread().getName()));

        // The pad is unplugged while it is still starting.
        detach(pad);
        shadowOf(Looper.getMainLooper()).idle();
        assertTrue("Unplugging waited for the stalled pad", UsbPads.Connection.controlHeld.get());
        assertEquals(0, UsbPads.Connection.controlsEnded.get());

        UsbPads.Connection.controlGate.countDown();
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        Thread.sleep(100);
        UsbPads.await(() -> true);
        assertEquals("The connection is closed once", 1, UsbPads.Connection.closes.get());
        assertEquals("The claimed interface is released", UsbPads.Connection.claims.get(), UsbPads.Connection.releases.get());
        assertFalse("A pad stopped while starting is never announced", listener.has("added"));
    }

    @Test
    public void aSwitchProThatNeverAnswersItsHandshakeIsReleasedAndReported() throws Exception {
        android.preference.PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean("checkbox_usb_switch_pro", true).commit();
        // Reads time out: the pad never acknowledges the USB handshake.
        UsbDevice pad = UsbPads.switchPro("/dev/bus/usb/001/009");
        bind(pad).start();
        UsbPads.await(() -> listener.has("start failed") && UsbPads.Connection.closes.get() == 1);
        assertEquals("The claimed interface is released", UsbPads.Connection.claims.get(), UsbPads.Connection.releases.get());
        assertFalse("A pad that never started is never announced", listener.has("added"));
    }

    private void attach(UsbDevice pad) {
        attach(pad, true);
    }

    private void attach(UsbDevice pad, boolean granted) {
        usbManager().addOrUpdateUsbDevice(pad, granted);
        app.sendBroadcast(new Intent(UsbManager.ACTION_USB_DEVICE_ATTACHED).putExtra(UsbManager.EXTRA_DEVICE, pad));
        shadowOf(Looper.getMainLooper()).idle();
    }

    private void allowSwitchPro() {
        android.preference.PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean("checkbox_usb_switch_pro", true).commit();
    }

    private static boolean isLightsCommand(byte[] bytes) {
        return bytes.length == 3 && bytes[0] == 1 && bytes[1] == 3;
    }

    @Test
    public void aReceiverThatComesBackAsASwitchPadIsTakenAtOnceAndLeftAlone() throws Exception {
        allowSwitchPro();
        UsbDevice receiver = xboxReceiver();
        // Android runs it in this mode, so only the detach concerns Nightjar.
        listInput(receiver, 31, InputDevice.SOURCE_GAMEPAD);
        bind(receiver).start();
        shadowOf(Looper.getMainLooper()).idle();
        assertEquals(0, UsbPads.Connection.claims.get());

        detach(receiver);
        shadowOf(Looper.getMainLooper()).idleFor(2, TimeUnit.SECONDS);
        UsbDevice asSwitch = UsbPads.switchPro("/dev/bus/usb/001/031");
        attach(asSwitch);
        // No second of waiting: the claim ends Android's own requests to the pad.
        for (int i = 0; i < 200 && UsbPads.Connection.claims.get() == 0; i++) Thread.sleep(5);
        assertEquals(1, UsbPads.Connection.claims.get());
        Thread.sleep(300);
        assertEquals("Nothing may be sent to it", 0, UsbPads.Connection.outputs.size());

        // It leaves by itself: no farewell either, and the next mode is free to be answered.
        detach(asSwitch);
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        assertEquals(0, UsbPads.Connection.outputs.size());
        assertEquals(1, UsbPads.Connection.releases.get());
    }

    @Test
    public void aRealProControllerGetsItsHandshakeRightAway() throws Exception {
        allowSwitchPro();
        UsbDevice pad = UsbPads.switchPro("/dev/bus/usb/001/032");
        EightBitDoReceiver receivers = new EightBitDoReceiver();
        assertFalse("Nothing was here before", receivers.attached(pad, 1000));
        assertEquals(0, receivers.quietMs(pad, 1000));
        receivers.detached(pad, 2000);
        assertFalse("A Pro Controller plugged in again", receivers.attached(pad, 2500));
        receivers.detached(xboxReceiver(), 10_000);
        assertFalse("Long after the receiver", receivers.attached(pad, 10_001 + EightBitDoReceiver.RETURNS_WITHIN_MS));
        receivers.detached(xboxReceiver(), 20_000);
        assertFalse("On another bus", receivers.attached(UsbPads.switchPro("/dev/bus/usb/002/032"), 20_500));

        // The same through the service: the usual second, then the handshake.
        bind(UsbPads.device("/dev/bus/usb/001/001", 1, 1)).start();
        attach(pad);
        assertEquals(0, UsbPads.Connection.claims.get());
        shadowOf(Looper.getMainLooper()).idleFor(1, TimeUnit.SECONDS);
        UsbPads.await(() -> !UsbPads.Connection.outputs.isEmpty());
    }

    @Test
    public void aReceiverThatStaysASwitchPadIsUsedAsOne() {
        EightBitDoReceiver receivers = new EightBitDoReceiver();
        UsbDevice xbox = xboxReceiver(), asSwitch = UsbPads.switchPro("/dev/bus/usb/001/033");
        receivers.detached(xbox, 1000);
        assertTrue(receivers.attached(asSwitch, 3000));
        assertEquals(EightBitDoReceiver.QUIET_MS, receivers.quietMs(asSwitch, 3000));
        assertEquals("Access came late", EightBitDoReceiver.QUIET_MS - 2500, receivers.quietMs(asSwitch, 5500));
        assertEquals(0, receivers.quietMs(asSwitch, 3000 + EightBitDoReceiver.QUIET_MS));
        assertTrue(comesBackAsSwitch(receivers, xbox, asSwitch, 7000));
        assertFalse("The third time within a minute", comesBackAsSwitch(receivers, xbox, asSwitch, 14_000));
        assertTrue(comesBackAsSwitch(receivers, xbox, asSwitch, 80_000));
    }

    /** The receiver changes to its Xbox mode and back again. */
    private static boolean comesBackAsSwitch(EightBitDoReceiver receivers, UsbDevice xbox, UsbDevice asSwitch, long ms) {
        receivers.detached(asSwitch, ms);
        assertFalse(receivers.attached(xbox, ms + 1000));
        receivers.detached(xbox, ms + 2000);
        return receivers.attached(asSwitch, ms + 3000);
    }

    @Test
    public void eachOfSeveralReceiversGetsItsTime() {
        EightBitDoReceiver receivers = new EightBitDoReceiver();
        UsbDevice[] xbox = new UsbDevice[4], asSwitch = new UsbDevice[4];
        for (int i = 0; i < 4; i++) {
            xbox[i] = UsbPads.device("/dev/bus/usb/001/04" + i, 0x2dc8, 0x3109);
            asSwitch[i] = UsbPads.switchPro("/dev/bus/usb/001/05" + i);
            receivers.detached(xbox[i], 1000 + i);
        }
        for (int i = 0; i < 4; i++) assertTrue("Receiver " + i, receivers.attached(asSwitch[i], 3000 + i * 100));
        for (int i = 0; i < 4; i++) {
            assertEquals(EightBitDoReceiver.QUIET_MS - 500 + i * 100, receivers.quietMs(asSwitch[i], 3500));
        }
        assertFalse("Not one of them", receivers.attached(UsbPads.switchPro("/dev/bus/usb/001/060"), 3600));

        // One that came back in its Xbox mode is not away any more.
        receivers.detached(asSwitch[0], 5000);
        assertFalse(receivers.attached(xbox[0], 6000));
        assertFalse("A Pro Controller", receivers.attached(UsbPads.switchPro("/dev/bus/usb/001/061"), 6500));
    }

    @Test
    public void withoutTheXboxDriverAReceiverIsNotWaitedFor() throws Exception {
        getsItsHandshakeAfterASecond(() ->
                ReflectionHelpers.<PreferenceConfiguration>getField(service.get(), "prefConfig").usbDriver = false);
    }

    @Test
    public void sleepCountsToTheTimeAReceiverWasAway() throws Exception {
        getsItsHandshakeAfterASecond(() ->
                org.robolectric.shadows.ShadowSystemClock.simulateDeepSleep(java.time.Duration.ofMinutes(1)));
    }

    private void getsItsHandshakeAfterASecond(Runnable meanwhile) throws Exception {
        allowSwitchPro();
        bind(UsbPads.device("/dev/bus/usb/001/001", 1, 1)).start();
        detach(xboxReceiver());
        shadowOf(Looper.getMainLooper()).idle();
        meanwhile.run();
        attach(UsbPads.switchPro("/dev/bus/usb/001/036"));
        assertEquals(0, UsbPads.Connection.claims.get());
        shadowOf(Looper.getMainLooper()).idleFor(1, TimeUnit.SECONDS);
        UsbPads.await(() -> !UsbPads.Connection.outputs.isEmpty());
    }

    @Test
    public void afterTheQuietTimeTheHandshakeFollows() throws Exception {
        UsbDevice pad = UsbPads.switchPro("/dev/bus/usb/001/034");
        UsbDeviceConnection connection = Shadow.newInstanceOf(UsbDeviceConnection.class);
        SwitchProController controller = new SwitchProController(pad, connection, 1, listener, 1500);
        FutureTask<Boolean> started = new FutureTask<>(controller::start);
        new Thread(started).start();
        UsbPads.await(() -> UsbPads.Connection.claims.get() == 1);
        Thread.sleep(300);
        assertTrue("Claimed, but still left alone", UsbPads.Connection.outputs.isEmpty());
        assertFalse("This pad never answers", started.get(10, TimeUnit.SECONDS));
        assertFalse(UsbPads.Connection.outputs.isEmpty());
        controller.stop();
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
    }

    private final List<String> prompts = new ArrayList<>();

    private void startWithDock() {
        // Android 11 gives Nightjar the permission used by ContextCompat for its own receiver.
        shadowOf(app).grantPermissions(app.getPackageName() + ".DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION");
        allowSwitchPro();
        UsbDevice dock = UsbPads.device("/dev/bus/usb/001/028", 0x2dc8, 0x3109, UsbPads.usbInterface(0, 3, 0, 0));
        UsbDriverService.UsbDriverBinder binder = bind(dock);
        binder.setStateListener(new UsbDriverService.UsbDriverStateListener() {
            public void onUsbPermissionPromptStarting() { prompts.add("asked"); }
            public void onUsbPermissionPromptCompleted() { prompts.add("closed"); }
        });
        binder.start();
        detach(dock);
    }

    private void firstXboxVisit() {
        var main = shadowOf(Looper.getMainLooper());
        UsbDevice first = xboxReceiver();
        attach(first, false);
        main.idleFor(100, TimeUnit.MILLISECONDS);
        assertTrue("The first visit gives Android its usual second", prompts.isEmpty());
        main.idleFor(899, TimeUnit.MILLISECONDS);
        assertTrue(prompts.isEmpty());
        main.idleFor(73, TimeUnit.MILLISECONDS);
        assertEquals(java.util.List.of("asked"), prompts);
        detach(first);
        main.idle();
        assertEquals(java.util.List.of("asked", "closed"), prompts);
        prompts.clear();
    }

    private void permissionAnswer(UsbDevice device, boolean granted) {
        app.sendBroadcast(new Intent("com.limelight.USB_PERMISSION").setPackage(app.getPackageName())
                .putExtra(UsbManager.EXTRA_DEVICE, device).putExtra(UsbManager.EXTRA_PERMISSION_GRANTED, granted));
        shadowOf(Looper.getMainLooper()).idle();
    }

    @Test
    @Config(sdk = 30, shadows = UsbPads.DeviceIdShadow.class)
    public void undockingNeedsItsOwnXboxGrantAndReadsBothTriggersInTheShortWindow() throws Exception {
        startWithDock();
        var main = shadowOf(Looper.getMainLooper());
        main.idleFor(1977, TimeUnit.MILLISECONDS);
        UsbDevice asSwitch = UsbPads.switchPro("/dev/bus/usb/001/029");
        attach(asSwitch);
        UsbPads.await(() -> UsbPads.Connection.claims.get() == 1);
        main.idleFor(4166, TimeUnit.MILLISECONDS);
        detach(asSwitch);
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        main.idleFor(830, TimeUnit.MILLISECONDS);
        firstXboxVisit();
        main.idleFor(20, TimeUnit.SECONDS);
        UsbDevice receiver = xboxReceiver("/dev/bus/usb/001/034");
        listInput(receiver, 21, InputDevice.SOURCE_KEYBOARD);
        attach(receiver, false);
        main.idleFor(100, TimeUnit.MILLISECONDS);
        assertEquals(java.util.List.of("asked"), prompts);
        main.idleFor(500, TimeUnit.MILLISECONDS);
        assertEquals("No Xbox claim without access", 1, UsbPads.Connection.claims.get());
        assertTrue("No Switch handshake or Xbox writes", UsbPads.Connection.outputs.isEmpty());

        byte[] report = new byte[20];
        report[1] = 20;
        report[4] = 96;
        report[5] = (byte) 160;
        CountDownLatch firstRead = new CountDownLatch(1);
        UsbPads.Connection.answer = command -> {
            firstRead.countDown();
            return report;
        };
        usbManager().addOrUpdateUsbDevice(receiver, true);
        permissionAnswer(receiver, true);
        assertEquals(java.util.List.of("asked", "closed"), prompts);
        UsbPads.await(() -> !UsbPads.Connection.outputs.isEmpty());
        assertTrue(isLightsCommand(UsbPads.Connection.outputs.get(0)));
        // USB workers run in real time even when the main looper's clock is paused.
        assertTrue("The reader must not sleep another second", firstRead.await(472, TimeUnit.MILLISECONDS));
        UsbPads.await(() -> listener.has("state"));
        List<AbstractController> controllers = ReflectionHelpers.getField(service.get(), "controllers");
        assertEquals(1, controllers.size());
        assertEquals(96 / 255f, controllers.get(0).leftTrigger, .001f);
        assertEquals(160 / 255f, controllers.get(0).rightTrigger, .001f);
        String trace = ReflectionHelpers.callStaticMethod(com.limelight.utils.ProblemReport.class, "usbDriverSection");
        assertTrue(trace, trace.matches("(?s).*2dc8:310b permission requested.*2dc8:310b permission granted.*"
                + "2dc8:310b opened.*2dc8:310b claimed Xbox interface.*2dc8:310b first write.*2dc8:310b first input read.*"));
        assertFalse(trace.contains("/dev/"));
    }

    @Test
    @Config(sdk = 30, shadows = UsbPads.DeviceIdShadow.class)
    public void attachChooserCanGrantWhileThePermissionCallbackIsStillPending() throws Exception {
        startWithDock();
        firstXboxVisit();
        service.destroy();
        startWithDock();
        UsbDevice receiver = xboxReceiver("/dev/bus/usb/001/035");
        UsbPads.Connection.sendIdleReports();
        attach(receiver, false);
        var main = shadowOf(Looper.getMainLooper());
        main.idleFor(700, TimeUnit.MILLISECONDS);
        assertEquals(java.util.List.of("asked"), prompts);
        usbManager().addOrUpdateUsbDevice(receiver, true);
        main.idleFor(50, TimeUnit.MILLISECONDS);
        UsbPads.await(() -> listener.has("state"));
        permissionAnswer(receiver, true);
        assertEquals(java.util.List.of("asked", "closed"), prompts);
        assertEquals(1, UsbPads.Connection.claims.get());
    }

    @Test
    @Config(sdk = 30, shadows = UsbPads.DeviceIdShadow.class)
    public void noGrantBeforeDetachOrAnExplicitRefusalNeverOpensTheReceiver() throws Exception {
        startWithDock();
        var main = shadowOf(Looper.getMainLooper());
        UsbDevice receiver = xboxReceiver();
        firstXboxVisit();
        permissionAnswer(receiver, true);
        assertTrue(prompts.isEmpty());
        main.idleFor(3376, TimeUnit.MILLISECONDS);
        UsbDevice asSwitch = UsbPads.switchPro("/dev/bus/usb/001/031");
        attach(asSwitch);
        UsbPads.await(() -> UsbPads.Connection.claims.get() == 1);
        main.idleFor(1015, TimeUnit.MILLISECONDS);
        detach(asSwitch);
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        main.idleFor(840, TimeUnit.MILLISECONDS);
        attach(receiver, false);
        main.idleFor(300, TimeUnit.MILLISECONDS);
        permissionAnswer(receiver, false);
        main.idleFor(775, TimeUnit.MILLISECONDS);
        assertEquals(java.util.List.of("asked", "closed"), prompts);
        assertEquals("Only the Switch interface was taken", 1, UsbPads.Connection.claims.get());
        assertTrue(UsbPads.Connection.outputs.isEmpty());
        String trace = ReflectionHelpers.callStaticMethod(com.limelight.utils.ProblemReport.class, "usbDriverSection");
        assertTrue(trace, trace.contains("2dc8:310b detached with permission request pending"));
        assertTrue(trace, trace.contains("2dc8:310b permission refused"));
    }

    @Test
    @Config(sdk = 30, shadows = UsbPads.DeviceIdShadow.class)
    public void aLateAndroidGamepadNeverTeachesAnEarlyPermissionRequest() {
        startWithDock();
        var main = shadowOf(Looper.getMainLooper());
        UsbDevice receiver = xboxReceiver();
        attach(receiver, false);
        main.idleFor(600, TimeUnit.MILLISECONDS);
        listInput(receiver, 35, InputDevice.SOURCE_GAMEPAD);
        main.idleFor(472, TimeUnit.MILLISECONDS);
        assertTrue(prompts.isEmpty());

        // On unplug Android can drop its gamepad before sending the USB detach.
        android.util.SparseArray<?> inputs = ReflectionHelpers.getField(
                app.getSystemService(Context.INPUT_SERVICE), "mInputDevices");
        inputs.remove(35);
        assertFalse(UsbDriverService.isRecognizedInputDevice(receiver));
        detach(receiver);
        main.idle();
        attach(xboxReceiver("/dev/bus/usb/001/031"), false);
        main.idleFor(900, TimeUnit.MILLISECONDS);
        assertTrue(prompts.isEmpty());
    }

    @Test
    public void onlyAShortStayOnTheSameBusAndModelCounts() {
        EightBitDoReceiver receivers = new EightBitDoReceiver();
        UsbDevice receiver = xboxReceiver();
        receivers.attached(receiver, 1000);
        receivers.detached(receiver, 2501);
        assertFalse(EightBitDoReceiver.shouldAskEarly(receiver));
        receivers.attached(receiver, 4000);
        receivers.detached(receiver, 5500);
        assertTrue(EightBitDoReceiver.shouldAskEarly(xboxReceiver("/dev/bus/usb/001/031")));
        assertFalse(EightBitDoReceiver.shouldAskEarly(xboxReceiver("/dev/bus/usb/002/031")));
        UsbDevice other = xboxReceiver("/dev/bus/usb/001/032");
        ReflectionHelpers.setField(other, "mProductName", "Other model");
        assertFalse(EightBitDoReceiver.shouldAskEarly(other));
    }

    @Test
    public void aReceiverInXboxModeGetsItsLightsBeforeItGivesUp() throws Exception {
        UsbDevice receiver = xboxReceiver();
        UsbPads.Connection.sendIdleReports();
        bind(UsbPads.device("/dev/bus/usb/001/001", 1, 1)).start();
        attach(receiver);
        assertEquals("Android's driver comes first", 0, UsbPads.Connection.claims.get());
        shadowOf(Looper.getMainLooper()).idleFor(300, TimeUnit.MILLISECONDS);
        UsbPads.await(() -> UsbPads.Connection.outputs.stream()
                .anyMatch(UsbControllerLifecycleTest::isLightsCommand));
    }

    @Test
    public void aReceiverAndroidRunsKeepsItsUsualSecond() throws Exception {
        UsbDevice receiver = xboxReceiver();
        UsbPads.Connection.sendIdleReports();
        UsbPads.Connection.drivenByAndroid = true;
        bind(UsbPads.device("/dev/bus/usb/001/001", 1, 1)).start();
        attach(receiver);
        shadowOf(Looper.getMainLooper()).idleFor(900, TimeUnit.MILLISECONDS);
        assertTrue(UsbPads.Connection.outputs.isEmpty());
        listInput(receiver, 35, InputDevice.SOURCE_GAMEPAD);
        shadowOf(Looper.getMainLooper()).idleFor(200, TimeUnit.MILLISECONDS);
        List<AbstractController> controllers = ReflectionHelpers.getField(service.get(), "controllers");
        assertTrue("Android keeps it", controllers.isEmpty());
    }

    @Test
    @LooperMode(LooperMode.Mode.PAUSED)
    public void firstDualSensePressAndBatteryFollowArrivalWhileTheMainLooperIsPaused() throws Exception {
        android.preference.PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean("checkbox_usb_dualsense_haptics", true).commit();
        // Audio cannot open on this HID-only pad. Cross is already down at the handoff.
        byte[] report = UsbPads.dualSenseReport();
        report[8] = 0x28;
        report[33] = report[37] = (byte) 0x80;
        report[53] = 7;
        UsbPads.Connection.inputReport = report;
        UsbDriverService.UsbDriverBinder binder = bind(UsbPads.dualSense("/dev/bus/usb/001/016"));
        List<String> events = new ArrayList<>();
        CountDownLatch battery = new CountDownLatch(1);
        NvConnection connection = new NvConnection(null,
                new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                new StreamConfiguration.Builder().build(), null, null) {
            @Override public boolean canSendInput() { return true; }
            @Override public int sendControllerIdentityEvent(byte slot, int vendor, int product) { return 0; }
            @Override public int sendControllerArrivalEvent(byte slot, short mask, byte type, int buttons, short caps) {
                events.add("arrival " + slot + " " + (caps & MoonBridge.LI_CCAP_HAPTICS_PCM));
                return 0;
            }
            @Override public void sendControllerInput(short slot, short mask, int buttons, byte lt, byte rt,
                                                      short lx, short ly, short rx, short ry) {
                if (battery.getCount() != 0) events.add("input " + slot + " " + buttons);
            }
            @Override public void sendControllerBatteryEvent(byte slot, byte state, byte percentage) {
                events.add("battery " + slot + " " + percentage);
                battery.countDown();
            }
        };
        // This USB-only fixture has no Shield service. Otherwise Robolectric connects a null binder.
        shadowOf(app).declareComponentUnbindable(new ComponentName(
                "com.nvidia.blakepairing", "com.nvidia.blakepairing.AccessoryService"));
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, new PreferenceConfiguration());
            try {
                binder.setListener(handler);
                binder.start();
                // Deliberately do not idle the main looper before the first full HID report.
                assertTrue(battery.await(5, TimeUnit.SECONDS));
                binder.setListener(listener);
                assertEquals(java.util.Arrays.asList("arrival 0 0", "input 0 " + ControllerPacket.A_FLAG,
                        "battery 0 75"), events);
                UsbPads.await(() -> listener.has("state"));
                assertEquals("added", listener.events.get(0));
                assertEquals(1, listener.count("added"));
            } finally {
                binder.setListener(null);
                binder.stop();
                handler.destroy();
            }
        }
    }

    @Test
    public void noInputReachesTheListenerOnceThePadIsDetached() throws Exception {
        UsbPads.Connection.inputReport = UsbPads.dualSenseReport();
        UsbDevice pad = UsbPads.dualSense("/dev/bus/usb/001/003");
        bind(pad).start();
        // The pad announces itself once Android's own driver has let go (after a second), then reports.
        UsbPads.await(() -> listener.has("added") && listener.count("state") > 3);

        // Marks where the main thread handles the detach in the stream of delivered events.
        app.registerReceiver(new BroadcastReceiver() {
            @Override public void onReceive(Context context, Intent intent) {
                listener.events.add("detached");
            }
        }, new IntentFilter(UsbManager.ACTION_USB_DEVICE_DETACHED));
        detach(pad);
        // The pad keeps reporting while the detach waits for its turn on the main thread.
        Thread.sleep(40);
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1 && listener.has("removed"));

        List<String> afterDetach;
        synchronized (listener.events) {
            afterDetach = new ArrayList<>(listener.events.subList(listener.events.indexOf("detached"), listener.events.size()));
        }
        assertFalse("Input after the detach: " + afterDetach, afterDetach.contains("state"));
        assertTrue(afterDetach.contains("removed"));
        assertFalse(UsbPads.Connection.closedDuringRead);
    }

    @Test
    public void anXboxPadIsReleasedOnlyAfterItsUsbReadAndNotOnTheCallersThread() throws Exception {
        // An Xbox pad sends reports only when something changes, so its reads often wait.
        UsbPads.Connection.inputReport = new byte[64];
        XboxOneController controller = new XboxOneController(UsbPads.xboxOne("/dev/bus/usb/001/004"),
                Shadow.newInstanceOf(UsbDeviceConnection.class), 7, listener);
        // The USB service's worker would run this.
        assertTrue(controller.start());
        UsbPads.await(() -> listener.has("added"));
        UsbPads.holdReads();

        controller.stop();
        boolean readStillHeld = UsbPads.Connection.readHeld.get();
        UsbPads.releaseReads();
        assertTrue("stop() waited for the pad's USB read", readStillHeld);
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1 && listener.has("removed"));
        assertFalse("The connection was closed under a USB read", UsbPads.Connection.closedDuringRead);
        assertEquals(UsbPads.Connection.claims.get(), UsbPads.Connection.releases.get());
    }

    @Test
    public void autoForwardedControllerIsSkippedOnlyWhileForwardingIsActive() throws Exception {
        UsbPads.Connection.inputReport = UsbPads.dualSenseReport();
        UsbDevice pad = UsbPads.dualSense("/dev/bus/usb/001/011");
        app.getSharedPreferences("usb_forwarding", Context.MODE_PRIVATE).edit()
                .putStringSet("auto", java.util.Collections.singleton(
                        String.format(java.util.Locale.ROOT, "%04x:%04x", pad.getVendorId(), pad.getProductId())))
                .commit();
        com.limelight.binding.usb.UsbForwarding forwarding = null;
        try {
            com.limelight.preferences.PreferenceConfiguration config = new com.limelight.preferences.PreferenceConfiguration();
            config.usbDualSense = true;
            // The stored list alone keeps no pad from the driver while Automatic USB forwarding is off.
            config.usbAutoForwarding = false;
            assertTrue(UsbDriverService.shouldClaimDevice(app, pad, config));
            UsbDriverService.UsbDriverBinder binder = bind(pad);
            // As a stream does with its own settings.
            binder.setAutoForwarding(config.usbAutoForwarding);
            binder.start();
            UsbPads.await(() -> listener.has("added"));
            assertEquals("Inactive auto pref must not prevent UsbDriverService claiming", 1, UsbPads.Connection.claims.get());

            // Hold the active USB read while asserting forwarding ownership so UsbForwarding's
            // worker waits in awaitDeviceRelease instead of racing USB_NO_STREAM onto main.
            forwarding = new com.limelight.binding.usb.UsbForwarding(app, config, null, ignored -> {});
            forwarding.setDeviceReleaser(UsbDriverService::releaseActiveDevice);
            UsbPads.Connection.releases.set(0);
            shadowOf((UsbManager) app.getSystemService(Context.USB_SERVICE)).addOrUpdateUsbDevice(pad, true);
            UsbPads.holdReads();
            forwarding.choose(pad);
            shadowOf(Looper.getMainLooper()).idle();
            assertFalse(UsbDriverService.shouldClaimDevice(app, pad, config));
            assertTrue(forwarding.isForwarded(pad));
        } finally {
            UsbPads.releaseReads();
            if (service != null) {
                service.destroy();
                service = null;
            }
            if (forwarding != null) {
                forwarding.stop();
                forwarding.awaitDetaches(2000);
                shadowOf(Looper.getMainLooper()).idle();
            }
            UsbDriverService.awaitDeviceRelease(pad, 2000);
            shadowOf(Looper.getMainLooper()).idle();
            app.getSharedPreferences("usb_forwarding", Context.MODE_PRIVATE).edit().clear().commit();
        }
    }

    @Test
    public void releasingActiveDeviceStopsControllerAndFailedForwardAllowsReclaimWithoutReplug() throws Exception {
        UsbPads.Connection.inputReport = UsbPads.dualSenseReport();
        UsbDevice pad = UsbPads.dualSense("/dev/bus/usb/001/012");
        bind(pad).start();
        UsbPads.await(() -> listener.has("added"));

        UsbDriverService.releaseActiveDevice(pad);
        UsbDriverService.awaitDeviceRelease(pad, 2000);
        UsbPads.await(() -> UsbPads.Connection.closes.get() == 1 && listener.has("removed"));
        assertEquals(UsbPads.Connection.claims.get(), UsbPads.Connection.releases.get());

        // While forwarding still owns the device, a stray attach broadcast must not reclaim it.
        app.sendBroadcast(new Intent(UsbManager.ACTION_USB_DEVICE_ATTACHED).putExtra(UsbManager.EXTRA_DEVICE, pad));
        shadowOf(Looper.getMainLooper()).idleFor(1500, java.util.concurrent.TimeUnit.MILLISECONDS);
        assertEquals("Released device must not be reclaimed while forwarding holds it", 1, UsbPads.Connection.claims.get());

        // Once forwarding fails or ends, UsbDriverService rechecks and reclaims without needing replug.
        UsbDriverService.onForwardingEnded(pad);
        shadowOf(Looper.getMainLooper()).idle();
        UsbPads.await(() -> UsbPads.Connection.claims.get() == 2);
        assertEquals(2, UsbPads.Connection.claims.get());
    }

    @Test
    public void reportsDispatchDirectlyOnCallerThreadWithoutMainLooperAndDropAfterUnclaim() throws Exception {
        UsbDevice pad = UsbPads.dualSense("/dev/bus/usb/001/015");
        UsbDriverService.UsbDriverBinder binder = bind(pad);
        final java.util.concurrent.atomic.AtomicReference<Thread> stateThread = new java.util.concurrent.atomic.AtomicReference<>();
        final java.util.concurrent.atomic.AtomicReference<Thread> touchThread = new java.util.concurrent.atomic.AtomicReference<>();
        final java.util.concurrent.atomic.AtomicReference<Thread> motionThread = new java.util.concurrent.atomic.AtomicReference<>();
        final java.util.concurrent.atomic.AtomicReference<Thread> batteryThread = new java.util.concurrent.atomic.AtomicReference<>();
        final java.util.concurrent.atomic.AtomicInteger stateCount = new java.util.concurrent.atomic.AtomicInteger();
        binder.setListener(new UsbDriverListener() {
            @Override public void reportControllerState(int id, int b, float lx, float ly, float rx, float ry, float lt, float rt) {
                stateThread.set(Thread.currentThread());
                stateCount.incrementAndGet();
            }
            @Override public void reportControllerTouch(int id, byte eventType, int pointerId, float x, float y, float pressure) {
                touchThread.set(Thread.currentThread());
            }
            @Override public void reportControllerMotion(int id, byte motionType, float x, float y, float z) {
                motionThread.set(Thread.currentThread());
            }
            @Override public void reportControllerBattery(int id, byte state, byte percentage) {
                batteryThread.set(Thread.currentThread());
            }
            @Override public void deviceRemoved(AbstractController controller) {}
            @Override public void deviceAdded(AbstractController controller) {}
        });
        UsbPads.Connection.controlGate = new CountDownLatch(1);
        UsbPads.Connection.holdControls = true;
        binder.start();
        try {
            UsbDriverService svc = service.get();
            // Controller 0 is claimed immediately during start(); dispatch from a background reader thread
            // WITHOUT idling Looper.getMainLooper() to prove zero main-looper bounce on the hot path.
            java.util.concurrent.atomic.AtomicReference<Thread> callerThread = new java.util.concurrent.atomic.AtomicReference<>();
            Thread reader = new Thread(() -> {
                callerThread.set(Thread.currentThread());
                svc.reportControllerState(0, 1, 0.5f, 0f, 0f, 0f, 0f, 0f);
                svc.reportControllerTouch(0, (byte) 1, 0, 0.5f, 0.5f, 1f);
                svc.reportControllerMotion(0, (byte) 2, 1f, 2f, 3f);
                svc.reportControllerBattery(0, (byte) 1, (byte) 80);
            }, "usb-reader-test");
            reader.start();
            reader.join(2000);
            assertFalse(reader.isAlive());
            assertSame("reportControllerState must run on reader thread", callerThread.get(), stateThread.get());
            assertSame("reportControllerTouch must run on reader thread", callerThread.get(), touchThread.get());
            assertSame("reportControllerMotion must run on reader thread", callerThread.get(), motionThread.get());
            assertSame("reportControllerBattery must run on reader thread", callerThread.get(), batteryThread.get());
            assertEquals(1, stateCount.get());

            // After detach unclaims the pad, direct calls from the reader thread must be dropped immediately.
            detach(pad);
            shadowOf(Looper.getMainLooper()).idle();
            Thread lateReader = new Thread(() -> svc.reportControllerState(0, 1, 0f, 0f, 0f, 0f, 0f, 0f));
            lateReader.start();
            lateReader.join(2000);
            assertEquals("unclaimed pad reports must be dropped immediately", 1, stateCount.get());
        } finally {
            UsbPads.Connection.controlGate.countDown();
            UsbPads.await(() -> UsbPads.Connection.closes.get() == 1);
        }
    }
}
