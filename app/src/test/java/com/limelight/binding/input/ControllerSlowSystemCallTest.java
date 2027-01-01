package com.limelight.binding.input;

import android.app.Application;
import android.content.Intent;
import android.hardware.BatteryState;
import android.hardware.lights.LightsManager;
import android.os.BatteryManager;
import android.os.Handler;
import android.os.Message;
import android.os.Vibrator;
import android.view.InputDevice;
import android.view.KeyEvent;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import org.cgutman.shieldcontrollerextensions.SceChargingState;
import org.cgutman.shieldcontrollerextensions.SceConnectionType;
import org.cgutman.shieldcontrollerextensions.SceManager;
import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.annotation.RealObject;
import org.robolectric.shadow.api.Shadow;
import org.robolectric.shadows.ShadowSystemClock;
import org.robolectric.util.ReflectionHelpers;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import static org.junit.Assert.*;

/**
 * nightjar#73: on a OnePlus Pad 2 InputDevice.getBatteryState() blocked for seconds while the battery
 * poll held the context's lock, so Game.onPause waited for it in destroy() until Android reported
 * an ANR, on quitting and on leaving for Home. The lock must never be held across these calls.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = {com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
                ControllerSlowSystemCallTest.SlowDevice.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class ControllerSlowSystemCallTest {
    /** An input device whose system calls block until the test lets them go. */
    @Implements(InputDevice.class)
    public static class SlowDevice {
        static volatile CountDownLatch entered;
        static volatile CountDownLatch released;
        static volatile int reads;
        static volatile float charge;
        static volatile boolean present, fail, slow, asked;
        static volatile InputDevice batteryless;

        static void block() {
            entered.countDown();
            try {
                released.await();
            }
            catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        }

        /** Android 12 and 13 stop all input while a pad answers this, so nothing may ever ask it. */
        @Implementation
        protected BatteryState getBatteryState() {
            asked = true;
            return null;
        }

        @Implementation
        protected LightsManager getLightsManager() {
            block();
            throw new IllegalStateException("the device went away");
        }
    }

    private static class RecordingConnection extends NvConnection {
        boolean live = true;
        int arrivals;
        Runnable onArrival;
        @Override public boolean canSendControllerInput() { return true; }
        @Override public int sendControllerIdentityEvent(byte slot, int vid, int pid) { return 0; }
        @Override public int sendControllerArrivalEvent(byte slot, short mask, byte type, int buttons, short caps) {
            arrivals++;
            if (onArrival != null) onArrival.run();
            return live ? 0 : -2;
        }
        @Override public void sendControllerInput(short n, short mask, int flags, byte lt, byte rt,
                                                  short lx, short ly, short rx, short ry) {}

        final List<byte[]> batteryEvents = new ArrayList<>();

        RecordingConnection() {
            super(null, new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
        }

        @Override
        public void sendControllerBatteryEvent(byte controllerNumber, byte batteryState, byte batteryPercentage) {
            batteryEvents.add(new byte[] {controllerNumber, batteryState, batteryPercentage});
        }
    }

    /** A Shield rumble call that blocks until the test lets it go, then leaves the pad's own vibrator to run. */
    private static class SlowSce extends SceManager {
        SlowSce(android.content.Context context) {
            super(context);
        }

        @Override
        public boolean rumble(InputDevice device, int lowFreqMotor, int highFreqMotor) {
            SlowDevice.block();
            return false;
        }
    }

    /** SHIELD's own service, the only one asked about a pad's battery. For the other pads it's asked whose they are. */
    private static class ShieldBattery extends SceManager {
        final Thread worker;
        ShieldBattery(ControllerHandler handler) {
            super(handler.activityContext);
            worker = handler.backgroundThreadHandler.getLooper().getThread();
        }
        @Override public boolean isRecognizedDevice(InputDevice device) {
            if (SlowDevice.present && device != null && device != SlowDevice.batteryless) return true;
            if (Thread.currentThread() == worker) {
                SlowDevice.reads++;
                if (SlowDevice.slow) SlowDevice.block();
            }
            return false;
        }
        @Override public boolean rumble(InputDevice device, int low, int high) { return false; }
        @Override public int getBatteryPercentage(InputDevice device) {
            SlowDevice.reads++;
            if (SlowDevice.slow) SlowDevice.block();
            if (SlowDevice.fail) throw new IllegalStateException("the service went away");
            return Math.round(SlowDevice.charge * 100);
        }
        @Override public SceChargingState getChargingState(InputDevice device) { return SceChargingState.NOT_CHARGING; }
        @Override public SceConnectionType getConnectionType(InputDevice device) { return SceConnectionType.WIRELESS; }
    }

    private RecordingConnection connection;
    private ControllerHandler handler;
    private ControllerHandler.InputDeviceContext context, nextReplacement;

    @Before
    public void setUp() {
        SlowDevice.entered = new CountDownLatch(1);
        SlowDevice.released = new CountDownLatch(1);
        SlowDevice.reads = 0;
        SlowDevice.charge = .5f;
        SlowDevice.batteryless = null;
        SlowDevice.present = SlowDevice.slow = SlowDevice.fail = SlowDevice.asked = false;

        connection = new RecordingConnection();
        handler = new ControllerHandler(Robolectric.buildActivity(android.app.Activity.class).create().get(),
                connection, null, new PreferenceConfiguration()) {
            @Override InputDeviceContext createInputDeviceContextForDevice(InputDevice device) {
                // Keep production routing and migration, without probing lights in SlowDevice.
                if (nextReplacement != null && device.getId() == nextReplacement.id) return nextReplacement;
                return super.createInputDeviceContextForDevice(device);
            }
        };
        ReflectionHelpers.setField(handler, "sceManager", new ShieldBattery(handler));
        context = ReflectionHelpers.getField(handler, "defaultContext");
        context.assignedControllerNumber = true;
        handler.lifecycle.claimBatterySlot(context);
        context.inputDevice = Shadow.newInstanceOf(InputDevice.class);
    }

    @After
    public void tearDown() {
        SlowDevice.released.countDown();
        handler.destroy();
        assertFalse("InputDevice.getBatteryState() can freeze the whole device", SlowDevice.asked);
    }

    // destroy() on its own thread, so a regression fails here instead of hanging the suite.
    private void assertDestroyDoesNotWaitForTheSystemCall(Thread poll) throws InterruptedException {
        poll.start();
        assertTrue("the call was reached", SlowDevice.entered.await(10, TimeUnit.SECONDS));

        Thread main = new Thread(context::destroy);
        main.start();
        main.join(5000);
        boolean waited = main.isAlive();

        SlowDevice.released.countDown();
        main.join(5000);
        poll.join(5000);
        assertFalse("destroy() waited for a blocked system call", waited);
        assertFalse(poll.isAlive());
    }

    private void useShieldBattery() {
        ReflectionHelpers.setField(handler, "sceManager", new SlowSce(handler.activityContext) {
            @Override public boolean isRecognizedDevice(InputDevice device) { return true; }
            @Override public int getBatteryPercentage(InputDevice device) { SlowDevice.block(); return 50; }
            @Override public SceChargingState getChargingState(InputDevice device) {
                return SceChargingState.CHARGING;
            }
            @Override public SceConnectionType getConnectionType(InputDevice device) {
                return SceConnectionType.WIRELESS;
            }
        });
    }

    @Test
    public void destroyDoesNotWaitForABlockedBatteryRead() throws InterruptedException {
        useShieldBattery();
        assertDestroyDoesNotWaitForTheSystemCall(new Thread(context.batteryStateUpdateRunnable));
        assertTrue("nothing reaches the host for a destroyed controller", connection.batteryEvents.isEmpty());
        Handler background = ReflectionHelpers.getField(handler, "backgroundThreadHandler");
        assertFalse("a destroyed controller stops polling", background.hasCallbacks(context.batteryStateUpdateRunnable));
    }

    @Test
    public void destroyDoesNotWaitForBlockedLights() throws InterruptedException {
        context.ledArgbValue = 0xFF00A0FF; // without a colour the lights are never asked for
        assertDestroyDoesNotWaitForTheSystemCall(new Thread(context.setLedStateRunnable));
    }

    // The handler's lock is what the main thread takes on quitting, on key events and on device changes.
    @Test
    public void stopDoesNotWaitForABlockedRumbleAndTheMotorEndsWithIt() throws InterruptedException {
        android.app.Activity activity = Robolectric.buildActivity(android.app.Activity.class).create().get();
        Vibrator vibrator = (Vibrator) activity.getSystemService(android.content.Context.VIBRATOR_SERVICE);
        org.robolectric.Shadows.shadowOf(vibrator).setHasAmplitudeControl(true);
        context.vibrator = vibrator;
        context.controllerNumber = 0;
        ReflectionHelpers.setField(handler, "sceManager", new SlowSce(activity));
        java.util.Map<Integer, ControllerHandler.InputDeviceContext> pads = ReflectionHelpers.getField(handler, "inputDeviceContexts");
        pads.put(1, context);

        Thread rumble = new Thread(() -> handler.handleRumble((short) 0, (short) 0x8000, (short) 0x8000));
        rumble.start();
        assertTrue("the call was reached", SlowDevice.entered.await(10, TimeUnit.SECONDS));

        Thread main = new Thread(handler::stop);
        main.start();
        main.join(5000);
        boolean waited = main.isAlive();

        SlowDevice.released.countDown();
        main.join(5000);
        rumble.join(5000);
        assertFalse("stop() waited for a blocked rumble", waited);
        assertFalse(rumble.isAlive());
        assertFalse("the motor stops with the stream", org.robolectric.Shadows.shadowOf(vibrator).isVibrating());
    }

    // HDR, cursor and bitrate messages come on the same thread as the PC's rumble.
    @Test
    public void aBlockedRumbleDoesNotHoldUpTheThreadThatReceivesThePcsMessages() throws InterruptedException {
        android.app.Activity activity = Robolectric.buildActivity(android.app.Activity.class).create().get();
        context.controllerNumber = 0;
        ReflectionHelpers.setField(handler, "sceManager", new SlowSce(activity));
        java.util.Map<Integer, ControllerHandler.InputDeviceContext> pads = ReflectionHelpers.getField(handler, "inputDeviceContexts");
        pads.put(1, context);

        Thread receive = new Thread(() -> {
            handler.hostRumble((short) 0, (short) 0x8000, (short) 0x8000);
            handler.hostControllerLED((short) 0, (byte) 1, (byte) 2, (byte) 3);
            handler.hostRumble((short) 0, (short) 0, (short) 0);
        });
        receive.start();
        assertTrue("the call was reached", SlowDevice.entered.await(10, TimeUnit.SECONDS));
        receive.join(5000);
        boolean waited = receive.isAlive();

        SlowDevice.released.countDown();
        receive.join(5000);
        assertFalse("the receive thread waited for a blocked rumble", waited);
    }

    // Since nightjar#436 every key press asks whether it is a TV remote's.
    @Test
    public void aKeyPressDoesNotWaitForASystemCallUnderTheHandlersLock() throws InterruptedException {
        Thread call = new Thread(() -> {
            synchronized (handler) {
                SlowDevice.block();
            }
        });
        call.start();
        assertTrue("the call was reached", SlowDevice.entered.await(10, TimeUnit.SECONDS));

        int[] keys = {KeyEvent.KEYCODE_BUTTON_A, KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_W};
        List<Integer> remote = new ArrayList<>();
        Thread main = new Thread(() -> {
            for (int key : keys) {
                if (handler.routeAsRemoteKey(new KeyEvent(KeyEvent.ACTION_DOWN, key))) remote.add(key);
            }
        });
        main.start();
        main.join(5000);
        boolean waited = main.isAlive();

        SlowDevice.released.countDown();
        main.join(5000);
        call.join(5000);
        assertFalse("a key press waited for the handler's lock", waited);
        assertFalse(call.isAlive());
        assertTrue("a pad's and a keyboard's keys are not a remote's", remote.isEmpty());
    }

    @Test
    public void shieldReadReachesTheHostAndWaitsForAnotherEvent() {
        useShieldBattery();
        SlowDevice.released.countDown();
        context.batteryStateUpdateRunnable.run();

        assertEquals(0, SlowDevice.reads);
        assertEquals(1, connection.batteryEvents.size());
        assertEquals(MoonBridge.LI_BATTERY_STATE_CHARGING, connection.batteryEvents.get(0)[1]);
        assertEquals(50, connection.batteryEvents.get(0)[2]);
        Handler background = ReflectionHelpers.getField(handler, "backgroundThreadHandler");
        assertFalse(background.hasCallbacks(context.batteryStateUpdateRunnable));
    }

    @Test
    public void failedShieldReadDoesNotRetryOrSendDeviceCharge() {
        ReflectionHelpers.setField(handler, "sceManager", new SlowSce(handler.activityContext) {
            @Override public boolean isRecognizedDevice(InputDevice device) { return true; }
            @Override public int getBatteryPercentage(InputDevice device) { throw new IllegalStateException(); }
        });
        context.batteryStateUpdateRunnable.run();
        assertTrue(connection.batteryEvents.isEmpty());
        assertFalse(handler.backgroundThreadHandler.hasCallbacks(context.batteryStateUpdateRunnable));
    }

    private void phoneBattery(int level) {
        handler.activityContext.sendStickyBroadcast(new Intent(Intent.ACTION_BATTERY_CHANGED)
                .putExtra(BatteryManager.EXTRA_PRESENT, true)
                .putExtra(BatteryManager.EXTRA_LEVEL, level)
                .putExtra(BatteryManager.EXTRA_SCALE, 100)
                .putExtra(BatteryManager.EXTRA_STATUS, BatteryManager.BATTERY_STATUS_CHARGING));
    }

    private void drainWorker() throws InterruptedException {
        CountDownLatch drained = new CountDownLatch(1);
        assertTrue(handler.backgroundThreadHandler.post(drained::countDown));
        assertTrue(drained.await(5, TimeUnit.SECONDS));
    }

    private ControllerHandler.InputDeviceContext pad() {
        return pad(41);
    }

    private ControllerHandler.InputDeviceContext pad(int id) {
        ControllerHandler.InputDeviceContext pad = handler.new InputDeviceContext();
        pad.id = id;
        pad.external = true;
        pad.inputDevice = Shadow.newInstanceOf(InputDevice.class);
        // The router publishes replacement contexts only as migration completes.
        handler.inputDeviceContexts.putIfAbsent(pad.id, pad);
        return pad;
    }

    private ControllerHandler.InputDeviceContext bluetoothPad() {
        ControllerPreparationTestSupport.addInputDevice(handler.activityContext, 41, true,
                ControllerPreparationTestSupport.JOYPAD, "Bluetooth pad", 0x045e, 0x02fd);
        ControllerHandler.InputDeviceContext pad = pad();
        pad.inputDevice = InputDevice.getDevice(41);
        pad.hasJoystickAxes = true;
        pad.name = pad.inputDevice.getName();
        return pad;
    }

    @Test public void preflightCannotConsumeTheFirstLivePadReading() throws InterruptedException {
        // Prepopulate classification only. Launch still has to assign the pad and announce it.
        ControllerHandler.InputDeviceContext pad = bluetoothPad();
        SlowDevice.present = true;
        connection.live = false;
        assertFalse(handler.prepareControllersForLaunch().isEmpty());
        drainWorker();
        assertTrue(connection.arrivals > 0);
        assertTrue(connection.batteryEvents.isEmpty());
        assertEquals(0, SlowDevice.reads);
        connection.live = true;
        handler.resendControllerArrivals();
        drainWorker();
        assertEquals(1, connection.batteryEvents.size());
        assertEquals(50, connection.batteryEvents.get(0)[2]);
        assertEquals(1, SlowDevice.reads);
        assertFalse(handler.backgroundThreadHandler.hasCallbacks(pad.batteryStateUpdateRunnable));
        assertFalse(handler.backgroundThreadHandler.hasCallbacks(pad.deviceBatteryUpdateRunnable));
        handler.resendControllerArrivals();
        drainWorker();
        assertEquals("new arrival needs its own reading", 2, connection.batteryEvents.size());
    }

    private void sharedSlot(int nextLevel) throws InterruptedException {
        handler.prefConfig.reportDeviceBattery = handler.prefConfig.onscreenController = true;
        handler.connectionStarted = true;
        context.inputDevice = null;
        phoneBattery(73);
        handler.slots.sendOnscreenPadArrival();
        drainWorker();
        assertEquals(73, connection.batteryEvents.get(0)[2]);
        ControllerHandler.InputDeviceContext pad = pad();
        SlowDevice.present = true;
        arrive(pad);
        drainWorker();
        assertEquals(50, connection.batteryEvents.get(1)[2]);
        phoneBattery(nextLevel);
        context.deviceBatteryUpdateRunnable.run();
        assertEquals(2, connection.batteryEvents.size());
        handler.onInputDeviceRemoved(pad.id);
        drainWorker();
        assertEquals(3, connection.batteryEvents.size());
        assertEquals(nextLevel, connection.batteryEvents.get(2)[2]);
        assertEquals(1, SlowDevice.reads);
    }

    @Test public void touchCannotOverwritePlayerOnesPadCharge() throws InterruptedException { sharedSlot(72); }
    @Test public void handbackReportsEvenAnUnchangedPhoneCharge() throws InterruptedException { sharedSlot(73); }

    private void arrive(ControllerHandler.InputDeviceContext pad) {
        pad.assignedControllerNumber = true;
        handler.lifecycle.announceWithBattery(pad, (short) 1, (byte) 0, 0, (short) 0, true);
    }

    @Test public void singlePlayerReturnsChargeToTheGripOnlyWhenThePadLeaves() throws InterruptedException {
        handler.prefConfig.multiController = false;
        handler.prefConfig.reportDeviceBattery = true;
        handler.connectionStarted = true;
        phoneBattery(73);
        ControllerHandler.InputDeviceContext grip = pad(40);
        arrive(grip);
        drainWorker();
        assertEquals(73, connection.batteryEvents.get(0)[2]);
        assertTrue(handler.backgroundThreadHandler.hasCallbacks(grip.deviceBatteryUpdateRunnable));
        ControllerHandler.InputDeviceContext bluetooth = pad(41);
        SlowDevice.present = true;
        arrive(bluetooth);
        drainWorker();
        assertEquals(50, connection.batteryEvents.get(1)[2]);
        SlowDevice.present = false;
        phoneBattery(72);
        grip.deviceBatteryUpdateRunnable.run();
        assertEquals(2, connection.batteryEvents.size());
        assertEquals(2, SlowDevice.reads);
        handler.onInputDeviceRemoved(bluetooth.id);
        drainWorker();
        assertEquals(3, connection.batteryEvents.size());
        assertEquals(72, connection.batteryEvents.get(2)[2]);
        assertEquals(3, SlowDevice.reads);
        assertTrue(handler.backgroundThreadHandler.hasCallbacks(grip.deviceBatteryUpdateRunnable));
        assertFalse(handler.backgroundThreadHandler.hasCallbacks(grip.batteryStateUpdateRunnable));
    }

    @Test public void aLaterGripCannotReplaceBluetoothChargeEvenAfterReconnect() throws InterruptedException {
        handler.prefConfig.multiController = false;
        handler.prefConfig.reportDeviceBattery = true;
        handler.connectionStarted = true;
        phoneBattery(73);
        SlowDevice.present = true;
        ControllerHandler.InputDeviceContext bluetooth = pad(41);
        arrive(bluetooth);
        drainWorker();
        assertEquals(50, connection.batteryEvents.get(0)[2]);
        ControllerHandler.InputDeviceContext grip = pad(40);
        SlowDevice.batteryless = grip.inputDevice;
        arrive(grip);
        drainWorker();
        assertEquals(1, connection.batteryEvents.size());
        assertFalse(handler.backgroundThreadHandler.hasCallbacks(grip.deviceBatteryUpdateRunnable));
        phoneBattery(72);
        grip.deviceBatteryUpdateRunnable.run();
        assertEquals(1, connection.batteryEvents.size());
        handler.onInputDeviceRemoved(bluetooth.id);
        drainWorker();
        assertEquals(72, connection.batteryEvents.get(1)[2]);
        assertTrue(handler.backgroundThreadHandler.hasCallbacks(grip.deviceBatteryUpdateRunnable));

        arrive(pad(41));
        drainWorker();
        assertEquals(50, connection.batteryEvents.get(2)[2]);
        handler.onInputDeviceRemoved(grip.id);
        grip = pad(40);
        SlowDevice.batteryless = grip.inputDevice;
        arrive(grip);
        drainWorker();
        assertEquals(3, connection.batteryEvents.size());
        assertFalse(handler.backgroundThreadHandler.hasCallbacks(grip.deviceBatteryUpdateRunnable));
        assertEquals("only arrivals and handback sample Android", 5, SlowDevice.reads);
    }

    private ControllerHandler.UsbDeviceContext arriveUsb(short caps) {
        ControllerHandler.UsbDeviceContext usb = prepareUsb(caps);
        usb.sendControllerArrival();
        return usb;
    }

    private ControllerHandler.UsbDeviceContext prepareUsb(short caps) {
        ControllerHandler.UsbDeviceContext usb = handler.new UsbDeviceContext();
        usb.id = 42;
        usb.device = new ControllerPreparationTestSupport.Pad(usb.id, caps);
        usb.assignedControllerNumber = true;
        handler.usbDeviceContexts.put(usb.id, usb);
        return usb;
    }

    @Test public void losingChargeRestoresTheOtherPadsUnchangedReading() throws InterruptedException {
        handler.prefConfig.multiController = false;
        handler.prefConfig.reportDeviceBattery = true;
        handler.connectionStarted = true;
        phoneBattery(73);
        SlowDevice.present = true;
        arrive(pad(40));
        drainWorker();
        SlowDevice.charge = .25f;
        ControllerHandler.InputDeviceContext second = pad(41);
        arrive(second);
        drainWorker();
        assertEquals(25, connection.batteryEvents.get(1)[2]);
        ControllerHandler.InputDeviceContext absent = pad(41);
        SlowDevice.batteryless = absent.inputDevice;
        absent.migrateContext(second);
        drainWorker();
        assertEquals(3, connection.batteryEvents.size());
        assertEquals(50, connection.batteryEvents.get(2)[2]);
        assertEquals(3, SlowDevice.reads);
    }

    // Stop at the production boundaries, leaving the handler lock held exactly as
    // it is during removal and USB arrival. The battery worker uses a different lock.
    @Implements(value = ControllerSlotRouter.class, isInAndroidSdk = false)
    public static class RemovingSlot {
        @RealObject ControllerSlotRouter router;
        static Runnable afterRemoval;
        @Implementation protected void releaseControllerNumber(ControllerHandler.GenericControllerContext pad,
                                                                  boolean reannounce) {
            if (afterRemoval != null) afterRemoval.run();
            Shadow.directlyOn(router, ControllerSlotRouter.class, "releaseControllerNumber",
                    ReflectionHelpers.ClassParameter.from(ControllerHandler.GenericControllerContext.class, pad),
                    ReflectionHelpers.ClassParameter.from(boolean.class, reannounce));
        }
    }

    @Implements(value = ControllerContextLifecycle.class, isInAndroidSdk = false)
    public static class ArrivingUsb {
        @RealObject ControllerContextLifecycle lifecycle;
        static Runnable afterPacket;
        @Implementation protected void publishUsbArrivalState(ControllerHandler.UsbDeviceContext pad,
                                                               boolean pending, long retryAt) {
            if (!pending && afterPacket != null) afterPacket.run();
            Shadow.directlyOn(lifecycle, ControllerContextLifecycle.class, "publishUsbArrivalState",
                    ReflectionHelpers.ClassParameter.from(ControllerHandler.UsbDeviceContext.class, pad),
                    ReflectionHelpers.ClassParameter.from(boolean.class, pending),
                    ReflectionHelpers.ClassParameter.from(long.class, retryAt));
        }
    }

    private void startSharedSlot() throws InterruptedException {
        handler.prefConfig.multiController = false;
        handler.connectionStarted = true;
        SlowDevice.present = true;
        arrive(pad(40));
        drainWorker();
        SlowDevice.charge = .25f;
    }

    private ControllerPreparationTestSupport.Pad secondArrival(boolean usb) throws InterruptedException {
        ControllerPreparationTestSupport.Pad wired = new ControllerPreparationTestSupport.Pad(42,
                MoonBridge.LI_CCAP_BATTERY_STATE);
        if (usb) {
            handler.deviceAdded(wired);
            handler.reportControllerBattery(42, MoonBridge.LI_BATTERY_STATE_DISCHARGING, (byte) 25);
        } else {
            arrive(pad(41));
        }
        drainWorker();
        assertEquals(java.util.Arrays.asList(50, 25), chargeLevels());
        return wired;
    }

    private void blockGripRefresh() throws InterruptedException {
        ControllerPreparationTestSupport.addInputDevice(handler.activityContext, 43, true,
                ControllerPreparationTestSupport.JOYPAD);
        ControllerHandler.InputDeviceContext grip = pad(43);
        SlowDevice.batteryless = grip.inputDevice;
        arrive(grip);
        drainWorker();
        nextReplacement = pad(43);
        SlowDevice.batteryless = nextReplacement.inputDevice;
        SlowDevice.slow = true;
        handler.onInputDeviceChanged(43);
        assertSame(nextReplacement, handler.inputDeviceContexts.getInt(43));
        assertTrue(SlowDevice.entered.await(5, TimeUnit.SECONDS));
    }

    private void finishGripRead() {
        assertTrue(Thread.holdsLock(handler));
        SlowDevice.slow = false;
        SlowDevice.released.countDown();
        // An atomic transition holds the worker until the entire update is visible.
        // Otherwise settle the read here so it sees the intermediate state.
        Object lock = ReflectionHelpers.getField(handler.lifecycle, "batteryOwners");
        if (!Thread.holdsLock(lock)) {
            try {
                drainWorker();
            } catch (InterruptedException interrupted) {
                throw new AssertionError(interrupted);
            }
        }
    }

    private List<Integer> chargeLevels() {
        List<Integer> levels = new ArrayList<>();
        for (byte[] event : connection.batteryEvents) levels.add((int) event[2]);
        return levels;
    }

    @Config(shadows = RemovingSlot.class, instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.binding.input"})
    @Test public void androidRemovalCannotLoseTheSurvivorsRefresh() throws InterruptedException {
        checkRemoval(false);
    }

    @Config(shadows = RemovingSlot.class, instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.binding.input"})
    @Test public void usbRemovalCannotLoseTheSurvivorsRefresh() throws InterruptedException {
        checkRemoval(true);
    }

    private void checkRemoval(boolean usb) throws InterruptedException {
        startSharedSlot();
        ControllerPreparationTestSupport.Pad wired = secondArrival(usb);
        blockGripRefresh();
        SlowDevice.charge = .75f;
        int reads = SlowDevice.reads;
        RemovingSlot.afterRemoval = this::finishGripRead;
        try {
            if (usb) handler.deviceRemoved(wired);
            else handler.onInputDeviceRemoved(41);
        } finally {
            RemovingSlot.afterRemoval = null;
        }
        assertEquals(0, SlowDevice.released.getCount());
        drainWorker();
        assertEquals(java.util.Arrays.asList(50, 25, 75), chargeLevels());
        assertEquals(reads + 1, SlowDevice.reads);
    }

    @Test public void migrationKeepsTheOwnerVisibleUntilItsReplacementIsReady() throws InterruptedException {
        startSharedSlot();
        ControllerPreparationTestSupport.addInputDevice(handler.activityContext, 41, true,
                ControllerPreparationTestSupport.JOYPAD, "Bluetooth pad", 0x045e, 0x02fd);
        ControllerHandler.InputDeviceContext owner = handler.new InputDeviceContext() {
            @Override void cancelMotors() {
                super.cancelMotors();
                if (SlowDevice.slow) finishGripRead();
            }
        };
        owner.id = 41;
        owner.external = true;
        owner.inputDevice = InputDevice.getDevice(41);
        handler.inputDeviceContexts.put(41, owner);
        arrive(owner);
        drainWorker();
        blockGripRefresh();
        nextReplacement = pad(41);
        assertSame(owner, handler.inputDeviceContexts.getInt(41));
        handler.onInputDeviceChanged(41);
        assertEquals(0, SlowDevice.released.getCount());
        drainWorker();
        assertSame(nextReplacement, handler.inputDeviceContexts.getInt(41));
        assertEquals(java.util.Arrays.asList(50, 25), chargeLevels());
    }

    @Config(shadows = ArrivingUsb.class, instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.binding.input"})
    @Test public void pendingUsbChargeAndLiveReportsKeepTheSlotAcrossACompetingRead() throws InterruptedException {
        startSharedSlot();
        blockGripRefresh();
        handler.reportControllerBattery(42, MoonBridge.LI_BATTERY_STATE_DISCHARGING, (byte) 25);
        ArrivingUsb.afterPacket = this::finishGripRead;
        try {
            handler.deviceAdded(new ControllerPreparationTestSupport.Pad(42, MoonBridge.LI_CCAP_BATTERY_STATE));
        } finally {
            ArrivingUsb.afterPacket = null;
        }
        assertEquals(0, SlowDevice.released.getCount());
        drainWorker();
        handler.reportControllerBattery(42, MoonBridge.LI_BATTERY_STATE_DISCHARGING, (byte) 24);
        assertEquals(java.util.Arrays.asList(50, 25, 24), chargeLevels());
    }

    @Test public void withdrawalWaitsForTheSurvivingPadsFreshCharge() throws InterruptedException {
        checkQueuedRefresh(true, 75);
    }

    @Test public void anUnchangedHandbackStillTakesJustOneFreshReading() throws InterruptedException {
        checkQueuedRefresh(true, 50);
    }

    @Test public void reconfigurationWaitsForTheSurvivingPadsFreshCharge() throws InterruptedException {
        checkQueuedRefresh(false, 75);
    }

    private void checkQueuedRefresh(boolean withdraw, int fresh) throws InterruptedException {
        handler.prefConfig.multiController = false;
        handler.connectionStarted = true;
        SlowDevice.present = true;
        ControllerHandler.InputDeviceContext first = pad(40);
        arrive(first);
        drainWorker();
        SlowDevice.charge = .25f;
        ControllerHandler.InputDeviceContext second = pad(41);
        arrive(second);
        drainWorker();
        ControllerHandler.InputDeviceContext grip = pad(42);
        SlowDevice.batteryless = grip.inputDevice;
        arrive(grip);
        drainWorker();

        // Block the grip's read during withdrawal, or the second pad's read as it
        // loses its battery. In either case the first pad's refresh is next in line.
        SlowDevice.slow = true;
        ControllerHandler.InputDeviceContext replacement = pad(withdraw ? grip.id : second.id);
        SlowDevice.batteryless = replacement.inputDevice;
        replacement.migrateContext(withdraw ? grip : second);
        try {
            assertTrue(SlowDevice.entered.await(5, TimeUnit.SECONDS));
            if (withdraw) handler.onInputDeviceRemoved(second.id);
            else pad(first.id).migrateContext(first);
            SlowDevice.charge = fresh / 100f;
        } finally {
            SlowDevice.slow = false;
            SlowDevice.released.countDown();
        }
        drainWorker();
        assertEquals(java.util.Arrays.asList(50, 25, fresh), chargeLevels());
        assertEquals("three arrivals, one blocked read and one refresh", 5, SlowDevice.reads);
    }

    private enum PendingChange {
        LOSE_BATTERY, KEEP_BATTERY, REMOVE_PAD, CANCEL_GRIP, CANCEL_UNCHANGED, RECONNECT_GRIP, PHONE
    }

    @Test public void pendingGripCannotHideTheLastPublishedCharge() throws InterruptedException {
        checkPendingChanges(PendingChange.LOSE_BATTERY, PendingChange.REMOVE_PAD, PendingChange.CANCEL_GRIP,
                PendingChange.RECONNECT_GRIP, PendingChange.PHONE);
    }

    @Test public void aPendingOrCancelledGripCannotRepeatTheSameCharge() throws InterruptedException {
        checkPendingChanges(PendingChange.KEEP_BATTERY, PendingChange.CANCEL_UNCHANGED);
    }

    private void checkPendingChanges(PendingChange... changes) throws InterruptedException {
        handler.prefConfig.multiController = false;
        handler.prefConfig.reportDeviceBattery = true;
        handler.connectionStarted = true;
        phoneBattery(73);
        for (PendingChange change : changes) {
            connection.batteryEvents.clear();
            SlowDevice.present = change != PendingChange.PHONE;
            SlowDevice.charge = .5f;
            arrive(pad(40));
            drainWorker();
            SlowDevice.present = true;
            SlowDevice.charge = .25f;
            ControllerHandler.InputDeviceContext second = pad(41);
            arrive(second);
            drainWorker();

            SlowDevice.entered = new CountDownLatch(1);
            SlowDevice.released = new CountDownLatch(1);
            SlowDevice.slow = true;
            boolean unchanged = change == PendingChange.KEEP_BATTERY || change == PendingChange.CANCEL_UNCHANGED;
            SlowDevice.present = unchanged;
            ControllerHandler.InputDeviceContext replacement = pad(41);
            replacement.migrateContext(second);
            ControllerHandler.InputDeviceContext grip = pad(42);
            SlowDevice.batteryless = grip.inputDevice;
            try {
                assertTrue(SlowDevice.entered.await(5, TimeUnit.SECONDS));
                arrive(grip);
                if (change == PendingChange.REMOVE_PAD) {
                    handler.onInputDeviceRemoved(41);
                    // The surviving pad still reports 50%. Only the grip has no battery.
                    SlowDevice.present = true;
                    SlowDevice.charge = .5f;
                }
                if (change == PendingChange.CANCEL_GRIP || change == PendingChange.CANCEL_UNCHANGED ||
                        change == PendingChange.RECONNECT_GRIP) {
                    handler.onInputDeviceRemoved(42);
                    if (change == PendingChange.RECONNECT_GRIP) {
                        grip = pad(42);
                        arrive(grip);
                    }
                }
            } finally {
                SlowDevice.slow = false;
                SlowDevice.released.countDown();
            }
            drainWorker();
            drainWorker();
            int first = change == PendingChange.PHONE ? 73 : 50;
            assertEquals(change.name(), unchanged ?
                    java.util.Arrays.asList(first, 25) : java.util.Arrays.asList(first, 25, first), chargeLevels());
            assertEquals(change.name(), change == PendingChange.PHONE,
                    handler.backgroundThreadHandler.hasCallbacks(grip.deviceBatteryUpdateRunnable));
            handler.onInputDeviceRemoved(40);
            handler.onInputDeviceRemoved(41);
            handler.onInputDeviceRemoved(42);
            drainWorker();
        }
    }

    @Test public void aUsbPublicationCountsEvenWhenRemovedDuringAnAndroidRead() throws InterruptedException {
        removeDuringFirstRead(true, false, 50);
    }

    @Test public void firstGripReadCannotHideAndroidRemoval() throws InterruptedException {
        removeDuringFirstRead(false, false, 75);
    }

    @Test public void firstGripReadCannotHideUsbRemoval() throws InterruptedException {
        removeDuringFirstRead(true, false, 75);
    }

    @Test public void aNewBatteryWinsWithoutReadingTheOlderPadAgain() throws InterruptedException {
        removeDuringFirstRead(false, true, 75);
    }

    private void removeDuringFirstRead(boolean usb, boolean newBattery, int fresh) throws InterruptedException {
        startSharedSlot();
        ControllerPreparationTestSupport.Pad wired = secondArrival(usb);
        ControllerHandler.InputDeviceContext arriving = pad(43);
        if (!newBattery) SlowDevice.batteryless = arriving.inputDevice;
        SlowDevice.slow = true;
        arrive(arriving);
        try {
            assertTrue(SlowDevice.entered.await(5, TimeUnit.SECONDS));
            SlowDevice.charge = fresh / 100f;
            if (usb) handler.deviceRemoved(wired);
            else handler.onInputDeviceRemoved(41);
        } finally {
            SlowDevice.slow = false;
            SlowDevice.released.countDown();
        }
        drainWorker();
        drainWorker(); // A refresh scheduled after the first reading may follow the first marker.
        assertEquals(java.util.Arrays.asList(50, 25, fresh), chargeLevels());
        assertEquals((usb ? 2 : 3) + (newBattery ? 0 : 1), SlowDevice.reads);
    }

    @Test public void removingANewerArrivalDoesNotRestartAnOutstandingRead() throws InterruptedException {
        cancelNewerArrival(false);
    }

    @Test public void removingANewerArrivalDoesNotRestartAMigration() throws InterruptedException {
        cancelNewerArrival(true);
    }

    private void cancelNewerArrival(boolean migrate) throws InterruptedException {
        handler.connectionStarted = true;
        handler.prefConfig.multiController = false;
        SlowDevice.present = true;
        ControllerHandler.InputDeviceContext survivor = pad(40);
        if (migrate) {
            arrive(survivor);
            drainWorker();
            SlowDevice.charge = .75f;
        }
        SlowDevice.slow = true;
        if (migrate) pad(40).migrateContext(survivor);
        else arrive(survivor);
        try {
            assertTrue(SlowDevice.entered.await(5, TimeUnit.SECONDS));
            arrive(pad(41));
            handler.onInputDeviceRemoved(41);
        } finally {
            SlowDevice.slow = false;
            SlowDevice.released.countDown();
        }
        drainWorker();
        assertEquals(migrate ? java.util.Arrays.asList(50, 75) : java.util.Collections.singletonList(50), chargeLevels());
        assertEquals(migrate ? 2 : 1, SlowDevice.reads);
    }

    @Test public void soloJoyConSamplesOnlyAfterItsNewArrival() throws InterruptedException {
        handler.connectionStarted = true;
        SlowDevice.present = true;
        ControllerHandler.InputDeviceContext left = pad(40);
        ControllerHandler.InputDeviceContext right = handler.new InputDeviceContext() {
            @Override void cancelMotors() {
                super.cancelMotors();
                // Give any work posted by detach time to finish before the solo arrival.
                try {
                    drainWorker();
                } catch (InterruptedException interrupted) {
                    throw new AssertionError(interrupted);
                }
            }
        };
        pairJoyCons(left, right);
        arrive(left);
        drainWorker();
        SlowDevice.charge = .25f;
        arrive(right);
        drainWorker();
        SlowDevice.charge = .75f;
        handler.onInputDeviceRemoved(right.id);
        drainWorker();
        assertNull(handler.joyCon.peer(left));
        assertEquals(3, connection.arrivals);
        assertEquals(3, SlowDevice.reads);
        assertEquals(java.util.Arrays.asList(50, 25, 75), chargeLevels());
    }

    private void pairJoyCons(ControllerHandler.InputDeviceContext left, ControllerHandler.InputDeviceContext right) {
        right.id = 41;
        right.external = true;
        handler.inputDeviceContexts.put(right.id, right);
        for (ControllerHandler.InputDeviceContext half : new ControllerHandler.InputDeviceContext[]{left, right}) {
            half.vendorId = JoyConPairing.NINTENDO_VENDOR_ID;
            half.productId = half == left ? JoyConPairing.JOYCON_LEFT_PRODUCT_ID : JoyConPairing.JOYCON_RIGHT_PRODUCT_ID;
            half.joyCon = JoyConMapping.DeviceState.create(half.vendorId, half.productId, true);
            half.name = half == left ? "Joy-Con (L)" : "Joy-Con (R)";
            ControllerPreparationTestSupport.addInputDevice(handler.activityContext, half.id, true,
                    ControllerPreparationTestSupport.JOYPAD, half.name, half.vendorId, half.productId);
            half.inputDevice = InputDevice.getDevice(half.id);
            half.hasJoystickAxes = true;
        }
        handler.joyCon.refreshPairing(left);
        assertSame(right, handler.joyCon.peer(left));
    }

    @Test public void dequeuedFirstReadCannotUseTheSoloArrivalToken() throws InterruptedException {
        reannounceDuringDispatch(false);
    }

    @Test public void dequeuedMigrationCannotUseTheSoloArrivalToken() throws InterruptedException {
        reannounceDuringDispatch(true);
    }

    private void reannounceDuringDispatch(boolean migrate) throws InterruptedException {
        handler.connectionStarted = true;
        SlowDevice.present = true;
        ControllerHandler.InputDeviceContext left = pad(40);
        ControllerHandler.InputDeviceContext right = handler.new InputDeviceContext();
        pairJoyCons(left, right);
        if (migrate) {
            arrive(left);
            drainWorker();
            SlowDevice.charge = .25f;
            arrive(right);
            drainWorker();
            nextReplacement = pad(left.id);
            nextReplacement.inputDevice = left.inputDevice;
            nextReplacement.vendorId = left.vendorId;
            nextReplacement.productId = left.productId;
            nextReplacement.joyCon = left.joyCon;
            nextReplacement.hasJoystickAxes = true;
        }
        ControllerHandler.InputDeviceContext survivor = migrate ? nextReplacement : left;
        // Use the real looper. Pause after the message has left its queue but before
        // the callback can take the battery lock, so cancellation cannot reach it.
        Handler dispatch = new Handler(handler.backgroundThreadHandler.getLooper()) {
            @Override public void dispatchMessage(Message message) {
                if (message.getCallback() == survivor.batteryStateUpdateRunnable) SlowDevice.block();
                super.dispatchMessage(message);
            }
        };
        ReflectionHelpers.setField(handler, "backgroundThreadHandler", dispatch);
        try {
            if (migrate) handler.onInputDeviceChanged(left.id);
            else arrive(left);
            assertTrue(SlowDevice.entered.await(5, TimeUnit.SECONDS));
            assertSame(survivor, handler.inputDeviceContexts.getInt(left.id));
            assertFalse(dispatch.hasCallbacks(survivor.batteryStateUpdateRunnable));
            if (!migrate) arrive(right);
            SlowDevice.charge = .75f;
            handler.onInputDeviceRemoved(right.id);
            assertTrue(dispatch.hasCallbacks(survivor.batteryStateUpdateRunnable));
        } finally {
            SlowDevice.released.countDown();
        }
        drainWorker();
        assertEquals(3, connection.arrivals);
        assertEquals(migrate ? 3 : 1, SlowDevice.reads);
        assertEquals(migrate ? java.util.Arrays.asList(50, 25, 75) : java.util.Collections.singletonList(75),
                chargeLevels());
        assertFalse(dispatch.hasCallbacks(survivor.batteryStateUpdateRunnable));
    }

    private static final class PhonePollCounter extends Handler {
        final Runnable poll;
        volatile int calls;
        volatile boolean pause;

        PhonePollCounter(Handler worker, Runnable poll) {
            super(worker.getLooper());
            this.poll = poll;
        }

        @Override public void dispatchMessage(Message message) {
            if (message.getCallback() == poll) {
                calls++;
                if (pause) SlowDevice.block();
            }
            super.dispatchMessage(message);
        }
    }

    private PhonePollCounter countPhonePolls(Runnable poll) {
        PhonePollCounter counter = new PhonePollCounter(handler.backgroundThreadHandler, poll);
        ReflectionHelpers.setField(handler, "backgroundThreadHandler", counter);
        return counter;
    }

    private int tickPhonePoll(PhonePollCounter counter) throws InterruptedException {
        int before = counter.calls;
        ShadowSystemClock.advanceBy(ControllerHandler.BATTERY_RECHECK_INTERVAL_MS, TimeUnit.MILLISECONDS);
        drainWorker();
        return counter.calls - before;
    }

    @Test public void usbHandbackWhileDequeuedKeepsOnePhonePoll() throws InterruptedException {
        checkPhonePolls(true, true);
    }

    @Test public void usbReannouncementWhileDequeuedKeepsOnePhonePoll() throws InterruptedException {
        checkPhonePolls(true, false);
    }

    @Test public void androidReannouncementWhileDequeuedKeepsOnePhonePoll() throws InterruptedException {
        checkPhonePolls(false, false);
    }

    private void checkPhonePolls(boolean usb, boolean handback) throws InterruptedException {
        handler.prefConfig.multiController = false;
        handler.connectionStarted = handler.prefConfig.reportDeviceBattery = true;
        phoneBattery(73);
        if (handback) {
            SlowDevice.present = true;
            arrive(pad(41));
            drainWorker();
        }
        ControllerHandler.UsbDeviceContext wired = usb ? prepareUsb((short) 0) : null;
        ControllerHandler.InputDeviceContext grip = usb ? null : pad(40);
        PhonePollCounter counter = countPhonePolls(usb ? wired.batteryStateUpdateRunnable : grip.deviceBatteryUpdateRunnable);
        // Pause the initial USB fallback on handback, or a recurring timer on reannouncement.
        counter.pause = handback;
        try {
            if (usb) wired.sendControllerArrival();
            else arrive(grip);
            if (!handback) {
                drainWorker();
                counter.pause = true;
                ShadowSystemClock.advanceBy(ControllerHandler.BATTERY_RECHECK_INTERVAL_MS, TimeUnit.MILLISECONDS);
            }
            assertTrue(SlowDevice.entered.await(5, TimeUnit.SECONDS));
            assertFalse(counter.hasCallbacks(counter.poll));
            if (handback) handler.onInputDeviceRemoved(41);
            else if (usb) wired.sendControllerArrival();
            else arrive(grip);
        } finally {
            counter.pause = false;
            SlowDevice.released.countDown();
        }
        drainWorker();
        assertEquals(java.util.Arrays.asList(handback ? 50 : 73, 73), chargeLevels());
        int callsBeforeTicks = counter.calls;
        // Unchanged packets are deduplicated. Count actual deliveries across three intervals.
        List<Integer> ticks = new ArrayList<>();
        for (int i = 0; i < 3; i++) ticks.add(tickPhonePoll(counter));
        assertEquals(java.util.Arrays.asList(1, 1, 1), ticks);
        // Only USB reannouncement had a phone poll before the paused one.
        assertEquals(usb && !handback ? 2 : 1, callsBeforeTicks);
        assertEquals(2, connection.batteryEvents.size());
        if (usb) handler.deviceRemoved(wired.device);
        else handler.onInputDeviceRemoved(grip.id);
        assertEquals(0, tickPhonePoll(counter));
    }

    @Test public void firstUsbChargeCancelsThePhoneTimer() throws InterruptedException {
        handler.connectionStarted = handler.prefConfig.reportDeviceBattery = true;
        phoneBattery(73);
        ControllerHandler.UsbDeviceContext usb = prepareUsb((short) 0);
        PhonePollCounter counter = countPhonePolls(usb.batteryStateUpdateRunnable);
        usb.sendControllerArrival();
        drainWorker();
        assertEquals(1, tickPhonePoll(counter));
        handler.reportControllerBattery(usb.id, MoonBridge.LI_BATTERY_STATE_DISCHARGING, (byte) 32);
        assertEquals(java.util.Arrays.asList(73, 32), chargeLevels());
        assertEquals(0, tickPhonePoll(counter));
    }

    @Test public void phoneChargeResumesWithAnAndroidGripInEitherOrder() throws InterruptedException {
        checkChargeTransitions(false, true);
        checkChargeTransitions(false, false);
    }

    @Test public void phoneChargeResumesWithAUsbGripInEitherOrder() throws InterruptedException {
        checkChargeTransitions(true, true);
        checkChargeTransitions(true, false);
    }

    // Bluetooth reports 50%, loses its battery, recovers it and finally disconnects.
    // The phone stays at 73% so a previous fallback sample must not suppress the next one.
    private void checkChargeTransitions(boolean usb, boolean bluetoothFirst) throws InterruptedException {
        handler.prefConfig.multiController = false;
        handler.prefConfig.reportDeviceBattery = true;
        handler.connectionStarted = true;
        phoneBattery(73);
        SlowDevice.present = true;
        ControllerHandler.InputDeviceContext bluetooth = pad(41);
        if (bluetoothFirst) {
            arrive(bluetooth);
            drainWorker();
        }
        ControllerHandler.UsbDeviceContext wired = null;
        Runnable gripTimer;
        if (usb) {
            wired = arriveUsb((short) 0);
            gripTimer = wired.batteryStateUpdateRunnable;
        } else {
            ControllerHandler.InputDeviceContext grip = pad(40);
            SlowDevice.batteryless = grip.inputDevice;
            arrive(grip);
            gripTimer = grip.deviceBatteryUpdateRunnable;
        }
        drainWorker();
        if (!bluetoothFirst) {
            arrive(bluetooth);
            drainWorker();
        }
        int count = connection.batteryEvents.size();
        assertEquals(50, connection.batteryEvents.get(count - 1)[2]);
        int reads = SlowDevice.reads;
        SlowDevice.present = false;
        ControllerHandler.InputDeviceContext absent = pad(41);
        absent.migrateContext(bluetooth);
        drainWorker();
        drainWorker(); // A handback can post the phone read behind the first barrier.
        assertEquals(count + 1, connection.batteryEvents.size());
        assertEquals(73, connection.batteryEvents.get(count)[2]);
        assertTrue(handler.backgroundThreadHandler.hasCallbacks(
                bluetoothFirst ? gripTimer : absent.deviceBatteryUpdateRunnable));
        // The grip's turn with the phone's charge asks once whose pad it is.
        assertEquals("no second input service query on handback", reads + (bluetoothFirst && !usb ? 2 : 1), SlowDevice.reads);

        SlowDevice.present = true;
        ControllerHandler.InputDeviceContext restored = pad(41);
        restored.migrateContext(absent);
        drainWorker();
        assertEquals(50, connection.batteryEvents.get(count + 1)[2]);
        handler.onInputDeviceRemoved(restored.id);
        drainWorker();
        assertEquals(73, connection.batteryEvents.get(count + 2)[2]);
        assertTrue(handler.backgroundThreadHandler.hasCallbacks(gripTimer));
        if (wired != null) handler.deviceRemoved(wired.device);
        else handler.onInputDeviceRemoved(40);
        drainWorker();
        assertFalse(handler.backgroundThreadHandler.hasCallbacks(gripTimer));
    }

    @Test public void aGripArrivingDuringBluetoothSamplingCannotHideItsCharge() throws InterruptedException {
        handler.prefConfig.multiController = false;
        handler.prefConfig.reportDeviceBattery = true;
        handler.connectionStarted = true;
        phoneBattery(73);
        SlowDevice.present = SlowDevice.slow = true;
        arrive(pad(41));
        assertTrue(SlowDevice.entered.await(5, TimeUnit.SECONDS));
        ControllerHandler.InputDeviceContext grip = pad(40);
        SlowDevice.batteryless = grip.inputDevice;
        arrive(grip);
        SlowDevice.released.countDown();
        drainWorker();
        assertEquals(2, SlowDevice.reads);
        assertEquals(1, connection.batteryEvents.size());
        assertEquals(50, connection.batteryEvents.get(0)[2]);
        assertFalse(handler.backgroundThreadHandler.hasCallbacks(grip.deviceBatteryUpdateRunnable));
    }

    @Test public void aLaterUsbGripNeedsItsOwnReadingToTakeOver() throws InterruptedException {
        handler.prefConfig.multiController = false;
        handler.prefConfig.reportDeviceBattery = true;
        handler.connectionStarted = true;
        phoneBattery(73);
        SlowDevice.present = true;
        arrive(pad(41));
        drainWorker();
        assertEquals(50, connection.batteryEvents.get(0)[2]);
        ControllerHandler.UsbDeviceContext usb = arriveUsb((short) 0);
        drainWorker();
        assertEquals(1, connection.batteryEvents.size());
        assertFalse(handler.backgroundThreadHandler.hasCallbacks(usb.batteryStateUpdateRunnable));
        handler.reportControllerBattery(usb.id, MoonBridge.LI_BATTERY_STATE_DISCHARGING, (byte) 32);
        assertEquals(32, connection.batteryEvents.get(1)[2]);
    }

    @Test public void usbKeepsItsLatestReadingForHandbackFromAndroid() throws InterruptedException {
        handler.prefConfig.multiController = false;
        handler.connectionStarted = true;
        ControllerHandler.UsbDeviceContext usb = arriveUsb(MoonBridge.LI_CCAP_BATTERY_STATE);
        handler.reportControllerBattery(usb.id, MoonBridge.LI_BATTERY_STATE_DISCHARGING, (byte) 73);
        assertEquals(73, connection.batteryEvents.get(0)[2]);
        ControllerHandler.InputDeviceContext bluetooth = pad();
        SlowDevice.present = true;
        arrive(bluetooth);
        drainWorker();
        assertEquals(50, connection.batteryEvents.get(1)[2]);
        handler.reportControllerBattery(usb.id, MoonBridge.LI_BATTERY_STATE_DISCHARGING, (byte) 72);
        assertEquals(2, connection.batteryEvents.size());
        handler.onInputDeviceRemoved(bluetooth.id);
        assertEquals(72, connection.batteryEvents.get(2)[2]);
    }

    private enum UsbCharge { RETAINED, PENDING, PHONE, UNREPORTED }

    @Test public void usbResendAfterAndroidRestoresRetainedCharge() throws InterruptedException {
        checkUsbResend(UsbCharge.RETAINED, true);
    }

    @Test public void usbResendBeforeAndroidRestoresRetainedCharge() throws InterruptedException {
        checkUsbResend(UsbCharge.RETAINED, false);
    }

    @Test public void pendingChargeWinsAfterAndroid() throws InterruptedException {
        checkUsbResend(UsbCharge.PENDING, true);
    }

    @Test public void pendingChargeWinsBeforeAndroid() throws InterruptedException {
        checkUsbResend(UsbCharge.PENDING, false);
    }

    @Test public void usbPhoneFallbackWaitsAfterAndroid() throws InterruptedException {
        checkUsbResend(UsbCharge.PHONE, true);
    }

    @Test public void usbPhoneFallbackWaitsBeforeAndroid() throws InterruptedException {
        checkUsbResend(UsbCharge.PHONE, false);
    }

    @Test public void unreportedUsbChargeWaitsAfterAndroid() throws InterruptedException {
        checkUsbResend(UsbCharge.UNREPORTED, true);
    }

    @Test public void unreportedUsbChargeWaitsBeforeAndroid() throws InterruptedException {
        checkUsbResend(UsbCharge.UNREPORTED, false);
    }

    private void checkUsbResend(UsbCharge source, boolean androidFirst) throws InterruptedException {
        handler.prefConfig.multiController = false;
        handler.connectionStarted = handler.prefConfig.reportDeviceBattery = true;
        phoneBattery(73);
        boolean nativeCharge = source == UsbCharge.RETAINED || source == UsbCharge.PENDING;
        ControllerHandler.UsbDeviceContext usb = prepareUsb(source == UsbCharge.PHONE ?
                (short) 0 : MoonBridge.LI_CCAP_BATTERY_STATE);
        PhonePollCounter counter = countPhonePolls(usb.batteryStateUpdateRunnable);
        usb.sendControllerArrival();
        if (nativeCharge) handler.reportControllerBattery(usb.id, MoonBridge.LI_BATTERY_STATE_DISCHARGING, (byte) 73);
        drainWorker();
        ControllerHandler.InputDeviceContext bluetooth = bluetoothPad();
        SlowDevice.present = true;
        arrive(bluetooth);
        drainWorker();
        if (nativeCharge) handler.reportControllerBattery(usb.id, MoonBridge.LI_BATTERY_STATE_CHARGING, (byte) 72);
        if (source == UsbCharge.PENDING) {
            connection.live = false;
            usb.sendControllerArrival();
            connection.live = true;
            handler.reportControllerBattery(usb.id, MoonBridge.LI_BATTERY_STATE_DISCHARGING, (byte) 71);
            assertTrue(usb.arrivalPending);
        }
        assertEquals(source == UsbCharge.UNREPORTED ? java.util.Collections.singletonList(50) :
                java.util.Arrays.asList(73, 50), chargeLevels());
        connection.batteryEvents.clear();
        SlowDevice.charge = .25f;
        phoneBattery(68);
        // The real resend loop announces Android first, then USB. Settle the
        // Android sample before the USB send returns, or hold it past the claim.
        int usbArrival = connection.arrivals + 2;
        SlowDevice.slow = !androidFirst;
        connection.onArrival = () -> {
            if (connection.arrivals == usbArrival && androidFirst) {
                try {
                    drainWorker();
                } catch (InterruptedException interrupted) {
                    throw new AssertionError(interrupted);
                }
            }
        };
        List<Integer> expected = new ArrayList<>();
        if (androidFirst) expected.add(25);
        if (nativeCharge) expected.add(source == UsbCharge.PENDING ? 71 : 72);
        try {
            handler.resendControllerArrivals();
            assertEquals(usbArrival, connection.arrivals);
            if (!androidFirst) assertTrue(SlowDevice.entered.await(5, TimeUnit.SECONDS));
            assertEquals(expected, chargeLevels());
        } finally {
            connection.onArrival = null;
            SlowDevice.slow = false;
            SlowDevice.released.countDown();
        }
        drainWorker();
        if (!androidFirst && !nativeCharge) expected.add(25);
        assertEquals(expected, chargeLevels());
        if (nativeCharge) assertEquals(source == UsbCharge.PENDING ? MoonBridge.LI_BATTERY_STATE_DISCHARGING :
                MoonBridge.LI_BATTERY_STATE_CHARGING, connection.batteryEvents.get(expected.size() - 1)[1]);
        handler.onInputDeviceRemoved(bluetooth.id);
        drainWorker();
        if (source == UsbCharge.PHONE) expected.add(68);
        assertEquals(expected, chargeLevels());
        assertEquals(source == UsbCharge.PHONE ? 1 : 0, tickPhonePoll(counter));
        assertEquals(expected, chargeLevels());
        if (source == UsbCharge.UNREPORTED) {
            handler.reportControllerBattery(usb.id, MoonBridge.LI_BATTERY_STATE_DISCHARGING, (byte) 69);
            expected.add(69);
            assertEquals(expected, chargeLevels());
        }
    }

    @Test public void anOlderPhysicalReadCannotOvertakeANewerSlotArrival() throws InterruptedException {
        handler.connectionStarted = true;
        ControllerHandler.InputDeviceContext grip = pad(40);
        SlowDevice.present = SlowDevice.slow = true;
        arrive(grip);
        assertTrue(SlowDevice.entered.await(5, TimeUnit.SECONDS));
        ControllerHandler.InputDeviceContext bluetooth = pad(41);
        arrive(bluetooth);
        SlowDevice.released.countDown();
        drainWorker();
        assertEquals(2, SlowDevice.reads);
        assertEquals(1, connection.batteryEvents.size());
        handler.onInputDeviceRemoved(grip.id);
        drainWorker();
        assertEquals("a non-owner leaving cannot restart the owner", 2, SlowDevice.reads);
    }

    @Test public void aBlockedReadLosesTheSlotToAnExternalPad() throws InterruptedException {
        SlowDevice.present = SlowDevice.slow = true;
        Thread worker = new Thread(context.batteryStateUpdateRunnable);
        worker.start();
        assertTrue(SlowDevice.entered.await(5, TimeUnit.SECONDS));
        pad().assignedControllerNumber = true;
        SlowDevice.released.countDown();
        worker.join(5000);
        assertFalse(worker.isAlive());
        assertTrue(connection.batteryEvents.isEmpty());
        assertFalse(context.hasPadBattery);
        assertFalse(handler.backgroundThreadHandler.hasCallbacks(context.deviceBatteryUpdateRunnable));
    }

    @Test public void aReadCannotOutliveItsSuccessfulArrival() throws InterruptedException {
        handler.connectionStarted = true;
        SlowDevice.present = SlowDevice.slow = true;
        Thread worker = new Thread(context.batteryStateUpdateRunnable);
        worker.start();
        assertTrue(SlowDevice.entered.await(5, TimeUnit.SECONDS));
        connection.live = false;
        handler.lifecycle.announceWithBattery(context, (short) 1, (byte) 0, 0, (short) 0, true);
        SlowDevice.released.countDown();
        worker.join(5000);
        assertFalse(worker.isAlive());
        assertTrue(connection.batteryEvents.isEmpty());
        assertFalse(context.hasPadBattery);
    }

    @Test public void failedReconfigurationDoesNotSwitchToPhoneCharge() throws InterruptedException {
        handler.prefConfig.reportDeviceBattery = true;
        phoneBattery(73);
        ControllerHandler.InputDeviceContext old = pad();
        handler.connectionStarted = true;
        SlowDevice.present = true;
        arrive(old);
        drainWorker();
        assertEquals(50, connection.batteryEvents.get(0)[2]);
        SlowDevice.fail = true;
        ControllerHandler.InputDeviceContext replacement = pad();
        replacement.migrateContext(old);
        drainWorker();
        assertEquals(2, SlowDevice.reads);
        assertTrue(replacement.hasPadBattery);
        assertEquals(1, connection.batteryEvents.size());
        assertFalse(handler.backgroundThreadHandler.hasCallbacks(replacement.deviceBatteryUpdateRunnable));
    }

    @Test
    public void onlyAnOptedInDeviceBatteryKeepsPolling() {
        phoneBattery(73);
        context.batteryStateUpdateRunnable.run();
        assertTrue(connection.batteryEvents.isEmpty());
        handler.prefConfig.reportDeviceBattery = true;
        context.batteryStateUpdateRunnable.run();
        assertEquals(73, connection.batteryEvents.get(0)[2]);
        assertTrue(handler.backgroundThreadHandler.hasCallbacks(context.deviceBatteryUpdateRunnable));
        int calls = SlowDevice.reads;
        for (int i = 0; i < 10; i++) context.deviceBatteryUpdateRunnable.run();
        assertEquals("device battery timer must not query the input service", calls, SlowDevice.reads);
    }

    @Test
    public void genericChargeIsReportedOnceAndNeverReplacedByPhoneCharge() {
        context.external = true;
        handler.prefConfig.reportDeviceBattery = true;
        SlowDevice.present = true;
        context.batteryStateUpdateRunnable.run();
        assertTrue(context.hasPadBattery);
        assertEquals(1, SlowDevice.reads);
        assertEquals(1, connection.batteryEvents.size());
        assertEquals(MoonBridge.LI_BATTERY_STATE_DISCHARGING, connection.batteryEvents.get(0)[1]);
        assertEquals(50, connection.batteryEvents.get(0)[2]);
        assertFalse(handler.backgroundThreadHandler.hasCallbacks(context.batteryStateUpdateRunnable));
        assertFalse(handler.backgroundThreadHandler.hasCallbacks(context.deviceBatteryUpdateRunnable));
    }

    @Test
    public void aMissingOrFailedBatteryReadIsNeverPolled() {
        for (boolean failure : new boolean[] {false, true}) {
            SlowDevice.present = SlowDevice.fail = failure;
            context.batteryStateUpdateRunnable.run();
            assertTrue(connection.batteryEvents.isEmpty());
            assertEquals("only SHIELD's own service speaks for a pad", failure, context.hasPadBattery);
            assertFalse(handler.backgroundThreadHandler.hasCallbacks(context.batteryStateUpdateRunnable));
            assertFalse(handler.backgroundThreadHandler.hasCallbacks(context.deviceBatteryUpdateRunnable));
        }
        assertEquals(1, SlowDevice.reads);
    }

    @Test
    public void retiringTheControllerDiscardsItsBlockedGenericRead() throws InterruptedException {
        SlowDevice.present = SlowDevice.slow = true;
        assertDestroyDoesNotWaitForTheSystemCall(new Thread(context.batteryStateUpdateRunnable));
        assertFalse(context.hasPadBattery);
        assertTrue(connection.batteryEvents.isEmpty());
        assertFalse(handler.backgroundThreadHandler.hasCallbacks(context.deviceBatteryUpdateRunnable));
    }
}
