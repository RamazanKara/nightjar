package com.limelight.binding.input;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.hardware.usb.UsbManager;
import android.hardware.input.InputManager;
import android.view.InputDevice;
import android.view.MotionEvent;
import com.limelight.binding.input.driver.AbstractController;
import com.limelight.binding.input.driver.UsbDriverService;
import com.limelight.binding.input.driver.UsbPads;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.android.controller.ServiceController;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.shadows.ShadowUsbManager;
import org.robolectric.shadows.ShadowInputDevice;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.util.ReflectionHelpers;
import com.limelight.nvstream.input.ControllerPacket;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import static org.junit.Assert.*;

import com.limelight.binding.input.ControllerPreparationTestSupport.Connection;
import com.limelight.binding.input.ControllerPreparationTestSupport.MainThreadPosts;
import com.limelight.binding.input.ControllerPreparationTestSupport.Pad;
import static com.limelight.binding.input.ControllerPreparationTestSupport.*;

/**
 * Verifies pre-launch controller preparation, slot ordering, pinned controller types, USB
 * DualSense handover synchronization, and permission gating for {@link ControllerHandler}.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = {ControllerPreparationTestSupport.ControllerBridge.class, UsbPads.Connection.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class ControllerPreparationTest {
    @Test public void builtInAndExternalPadsArePreparedBeforeAnyInputWithoutUsbHaptics() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            addInputDevice(activity.get(), 2, true, InputDevice.SOURCE_JOYSTICK | InputDevice.SOURCE_GAMEPAD);
            addInputDevice(activity.get(), 4, true, InputDevice.SOURCE_JOYSTICK | InputDevice.SOURCE_GAMEPAD);
            addInputDevice(activity.get(), 8, false, InputDevice.SOURCE_JOYSTICK | InputDevice.SOURCE_GAMEPAD);
            addInputDevice(activity.get(), 9, true, InputDevice.SOURCE_DPAD);
            Connection connection = new Connection(73);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, prefs);
            try {
                String[] prepared = handler.prepareControllersForLaunch().split(",");
                assertEquals(2, prepared.length);
                assertTrue(prepared[0].startsWith("0:1:"));
                assertTrue(prepared[1].startsWith("1:1:"));
                assertEquals(2, connection.arrivals);
                assertEquals(0, connection.inputs);
                handler.resendControllerArrivals();
                assertEquals(4, connection.arrivals);
                assertEquals(3, connection.inputs);
                assertEquals(3, connection.activeMask & 3);
                java.util.Map<Integer, ControllerHandler.InputDeviceContext> contexts =
                        ReflectionHelpers.getField(handler, "inputDeviceContexts");
                // Built-in controls share player 1 with the first external pad, as upstream.
                assertEquals(0, contexts.get(8).controllerNumber);
                assertFalse(contexts.get(8).reservedControllerNumber);
                assertEquals(0, contexts.get(2).controllerNumber);
                assertEquals(1, contexts.get(4).controllerNumber);
                assertFalse(contexts.containsKey(9));
            } finally { handler.destroy(); }
        }
    }

    @Test public void builtInControlsAloneStayActiveAsPlayerOne() {
        // A handheld whose built-in controls have no sticks: player 1 must stay in the
        // active mask, or hosts drop every packet.
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            addInputDevice(activity.get(), 1, false, InputDevice.SOURCE_GAMEPAD | InputDevice.SOURCE_DPAD);
            Connection connection = new Connection(73);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, prefs);
            try {
                handler.resendControllerArrivals();
                java.util.Map<Integer, ControllerHandler.InputDeviceContext> contexts =
                        ReflectionHelpers.getField(handler, "inputDeviceContexts");
                // What a first button press does (Robolectric's KeyEvent has no device).
                ControllerHandler.InputDeviceContext builtIn = ReflectionHelpers.callInstanceMethod(handler,
                        "createInputDeviceContextForDevice",
                        ReflectionHelpers.ClassParameter.from(InputDevice.class, InputDevice.getDevice(1)));
                contexts.put(1, builtIn);
                ReflectionHelpers.callInstanceMethod(handler, "assignControllerNumberIfNeeded",
                        ReflectionHelpers.ClassParameter.from(ControllerHandler.GenericControllerContext.class, builtIn));
                builtIn.inputMap = ControllerPacket.A_FLAG;
                ReflectionHelpers.callInstanceMethod(handler, "sendControllerInputPacket",
                        ReflectionHelpers.ClassParameter.from(ControllerHandler.GenericControllerContext.class, builtIn));
                assertEquals(0, contexts.get(1).controllerNumber);
                assertFalse(contexts.get(1).reservedControllerNumber);
                assertTrue(connection.inputs > 0);
                assertEquals(1, connection.activeMask & 1);
                handler.onInputDeviceRemoved(1);
                assertEquals(0, connection.activeMask);
            } finally { handler.destroy(); }
        }
    }

    @Test public void aHostWithoutLaunchPreparationGetsAttachedAndNewPadsAtConnectionStart() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            addInputDevice(activity.get(), 2, true, InputDevice.SOURCE_JOYSTICK | InputDevice.SOURCE_GAMEPAD);
            Connection connection = new Connection(73);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, prefs);
            try {
                handler.resendControllerArrivals();
                assertEquals(1, connection.arrivals);
                assertEquals(1, connection.inputs);
                addInputDevice(activity.get(), 3, true, InputDevice.SOURCE_GAMEPAD);
                handler.onInputDeviceAdded(3);
                assertEquals(2, connection.arrivals);
                assertEquals(2, connection.inputs);
                assertEquals(3, connection.activeMask);
            } finally { handler.destroy(); }
        }
    }

    @Test public void sharedPlayerOneIsPreparedOnlyOnce() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            addInputDevice(activity.get(), 2, true, InputDevice.SOURCE_GAMEPAD);
            addInputDevice(activity.get(), 3, true, InputDevice.SOURCE_GAMEPAD);
            ControllerHandler handler = handler(activity.get(), new Connection(73));
            try {
                handler.deviceAdded(new Pad());
                assertEquals(1, handler.prepareControllersForLaunch().split(",").length);
            } finally { handler.destroy(); }
        }
    }

    @Test public void aBuiltInDeviceWithOnlyGamepadKeysLeavesPlayerOneToTheRealPad() {
        // #29 and #30: a tablet or TV box exposes a built-in device that advertises gamepad
        // keys. It took player 1 at launch, so games ignored the real controller as player 2.
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            addInputDevice(activity.get(), 1, false, InputDevice.SOURCE_GAMEPAD | InputDevice.SOURCE_KEYBOARD);
            addInputDevice(activity.get(), 2, true, InputDevice.SOURCE_JOYSTICK | InputDevice.SOURCE_GAMEPAD);
            Connection connection = new Connection(73);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, prefs);
            try {
                String[] prepared = handler.prepareControllersForLaunch().split(",");
                assertEquals(1, prepared.length);
                assertTrue(prepared[0].startsWith("0:"));
                handler.resendControllerArrivals();
                assertEquals(1, connection.activeMask);
                java.util.Map<Integer, ControllerHandler.InputDeviceContext> contexts =
                        ReflectionHelpers.getField(handler, "inputDeviceContexts");
                assertEquals(0, contexts.get(2).controllerNumber);
                assertFalse(contexts.containsKey(1));
                int arrivals = connection.arrivals;
                // Its first gamepad key mid-game shares player 1 and does not re-announce the slot.
                ControllerHandler.InputDeviceContext builtIn = ReflectionHelpers.callInstanceMethod(handler,
                        "createInputDeviceContextForDevice",
                        ReflectionHelpers.ClassParameter.from(InputDevice.class, InputDevice.getDevice(1)));
                contexts.put(1, builtIn);
                ReflectionHelpers.callInstanceMethod(handler, "assignControllerNumberIfNeeded",
                        ReflectionHelpers.ClassParameter.from(ControllerHandler.GenericControllerContext.class, builtIn));
                assertEquals(0, builtIn.controllerNumber);
                assertFalse(builtIn.reservedControllerNumber);
                assertEquals(arrivals, connection.arrivals);
            } finally { handler.destroy(); }
        }
    }

    @Test public void aVirtualBuiltInGamepadDoesNotPushTheRealPadToPlayerTwo() {
        // Even a built-in device with sticks (a vendor game-mode uinput pad) only shares player 1.
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            addInputDevice(activity.get(), 1, false, InputDevice.SOURCE_JOYSTICK | InputDevice.SOURCE_GAMEPAD);
            addInputDevice(activity.get(), 2, true, InputDevice.SOURCE_JOYSTICK | InputDevice.SOURCE_GAMEPAD);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.multiController = true;
            Connection connection = new Connection(73);
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, prefs);
            try {
                String[] prepared = handler.prepareControllersForLaunch().split(",");
                assertEquals(1, prepared.length);
                assertTrue(prepared[0].startsWith("0:"));
                assertEquals(1, connection.arrivals);
                handler.resendControllerArrivals();
                assertEquals(2, connection.arrivals);
                java.util.Map<Integer, ControllerHandler.InputDeviceContext> contexts =
                        ReflectionHelpers.getField(handler, "inputDeviceContexts");
                assertEquals(0, contexts.get(1).controllerNumber);
                assertEquals(0, contexts.get(2).controllerNumber);
                // When the external pad leaves, the built-in controls announce player 1 again.
                handler.onInputDeviceRemoved(2);
                assertEquals(3, connection.arrivals);
                assertEquals(1, connection.activeMask & 1);
            } finally { handler.destroy(); }
        }
    }

    @Test public void aRealPadGoesAheadOfAnExternalButtonOnlyDevice() {
        // A real button-only pad (e.g. fight stick with face buttons) gets a slot after any pad with sticks at launch.
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            addInputDevice(activity.get(), 2, true, InputDevice.SOURCE_GAMEPAD | InputDevice.SOURCE_DPAD);
            addInputDevice(activity.get(), 5, true, InputDevice.SOURCE_JOYSTICK | InputDevice.SOURCE_GAMEPAD);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), new Connection(73), null, prefs);
            try {
                handler.prepareControllersForLaunch();
                java.util.Map<Integer, ControllerHandler.InputDeviceContext> contexts =
                        ReflectionHelpers.getField(handler, "inputDeviceContexts");
                assertEquals(0, contexts.get(5).controllerNumber);
                assertEquals(1, contexts.get(2).controllerNumber);
            } finally { handler.destroy(); }
        }
    }

    @Test public void androidTvRemoteWithSourceGamepadDoesNotStealPlayerOneFromUsbController() {
        // nightjar#318: an Android TV remote advertising SOURCE_DPAD | SOURCE_GAMEPAD without sticks
        // or A/B/X/Y face buttons must not steal Player 1 from a USB X-Input controller or claim a slot.
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            addInputDeviceWithKeys(activity.get(), 2, true, InputDevice.SOURCE_DPAD | InputDevice.SOURCE_GAMEPAD,
                    "Android TV Remote", 0, 0, InputDevice.KEYBOARD_TYPE_NON_ALPHABETIC);
            InputDevice remote = InputDevice.getDevice(2);
            assertNotNull(remote);
            assertTrue(ControllerDeviceClassifier.isRemoteControlDevice(remote));
            assertFalse(ControllerDeviceClassifier.isGameControllerDevice(remote));

            Connection connection = new Connection(73);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, prefs);
            try {
                assertFalse("TV remote must not count as an external gamepad", handler.hasExternalControllers());
                assertEquals("TV remote alone must not reserve any launch slot", "", handler.prepareControllersForLaunch());

                handler.deviceAdded(new Pad(42, (short) MoonBridge.LI_CCAP_RUMBLE));
                String[] prepared = handler.prepareControllersForLaunch().split(",");
                assertEquals(1, prepared.length);
                assertTrue(prepared[0], prepared[0].startsWith("0:"));

                java.util.Map<Integer, ControllerHandler.InputDeviceContext> contexts =
                        ReflectionHelpers.getField(handler, "inputDeviceContexts");
                java.util.Map<Integer, ControllerHandler.UsbDeviceContext> usb =
                        ReflectionHelpers.getField(handler, "usbDeviceContexts");
                assertEquals("USB controller must get Player 1 (slot 0)", 0, usb.get(42).controllerNumber);
                assertFalse("TV remote must not claim a controller slot", contexts.containsKey(2));

                handler.resendControllerArrivals();
                assertEquals(1, connection.activeMask);
                handler.onInputDeviceAdded(2);
                assertFalse("Reconnecting TV remote must not claim a controller slot", contexts.containsKey(2));
                assertEquals(1, connection.activeMask);
            } finally { handler.destroy(); }
        }
    }

    @Test public void usbControllerIsAssignedAheadOfExternalButtonOnlyPad() {
        // nightjar#318: real USB-driver pads claim slots before external button-only pads (fight sticks / NES pads).
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            addInputDevice(activity.get(), 2, true, InputDevice.SOURCE_GAMEPAD | InputDevice.SOURCE_DPAD,
                    "Fight Stick", 0x0f0d, 0x00c1);
            InputDevice fightStick = InputDevice.getDevice(2);
            assertNotNull(fightStick);
            assertTrue(ControllerDeviceClassifier.isGameControllerDevice(fightStick));
            assertFalse(ControllerDeviceClassifier.isRemoteControlDevice(fightStick));

            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), new Connection(73), null, prefs);
            try {
                handler.deviceAdded(new Pad(42, (short) MoonBridge.LI_CCAP_RUMBLE));
                String[] prepared = handler.prepareControllersForLaunch().split(",");
                assertEquals(2, prepared.length);
                java.util.Map<Integer, ControllerHandler.InputDeviceContext> contexts =
                        ReflectionHelpers.getField(handler, "inputDeviceContexts");
                java.util.Map<Integer, ControllerHandler.UsbDeviceContext> usb =
                        ReflectionHelpers.getField(handler, "usbDeviceContexts");
                assertEquals("USB controller gets Player 1 (slot 0)", 0, usb.get(42).controllerNumber);
                assertEquals("External button-only pad gets Player 2 (slot 1)", 1, contexts.get(2).controllerNumber);
            } finally { handler.destroy(); }
        }
    }

    @Test public void aPinnedTypeReachesTheLaunchListAndBeatsTheMotionOverrideWithoutAToast() {
        // #53: a Razer Kishi is unknown to SDL and gets motion from the tablet, so Automatic
        // makes the host create a PlayStation pad; the user pins it. Each case loads its pin from storage.
        short motion = MoonBridge.LI_CCAP_ACCEL | MoonBridge.LI_CCAP_GYRO;

        PinnedArrival automatic = arriveWithDeviceMotion(null);
        assertEquals(MoonBridge.LI_CTYPE_PS, automatic.type);
        assertTrue(automatic.launch, automatic.launch.startsWith("0:2:")); // device-motion override promotes to PlayStation
        assertEquals(motion, automatic.caps & motion);
        assertTrue(automatic.toast);
        assertTrue(automatic.clickpad);
        assertTrue(automatic.deviceSensors);

        // Pinned as Xbox: no motion or touchpad, so hosts that make such pads a DualSense keep it Xbox.
        PinnedArrival xbox = arriveWithDeviceMotion(ControllerButtonMap.CONNECT_AS_XBOX);
        assertEquals(MoonBridge.LI_CTYPE_XBOX, xbox.type);
        assertTrue(xbox.launch, xbox.launch.startsWith("0:1:0:"));
        assertEquals(0, xbox.caps & (motion | MoonBridge.LI_CCAP_TOUCHPAD));
        assertFalse(xbox.toast);
        assertFalse(xbox.clickpad);
        assertFalse(xbox.deviceSensors);

        // Pinned as PlayStation: motion stays, and Select+LB stands in for the missing touchpad click.
        PinnedArrival playStation = arriveWithDeviceMotion(ControllerButtonMap.CONNECT_AS_PLAYSTATION);
        assertEquals(MoonBridge.LI_CTYPE_PS, playStation.type);
        assertTrue(playStation.launch, playStation.launch.startsWith("0:2:"));
        assertEquals(motion, playStation.caps & motion);
        assertFalse(playStation.toast);
        assertTrue(playStation.clickpad);
        assertTrue(playStation.deviceSensors);
    }

    private static final class PinnedArrival {
        String launch;
        byte type;
        short caps;
        boolean toast, clickpad, deviceSensors;
    }

    /** Player 1 without its own sensors, with the device's motion as fallback, and `connectAs` stored for it. */
    private static PinnedArrival arriveWithDeviceMotion(Byte connectAs) {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            android.hardware.SensorManager sensors = (android.hardware.SensorManager)
                    activity.get().getSystemService(Context.SENSOR_SERVICE);
            for (int type : new int[] {android.hardware.Sensor.TYPE_ACCELEROMETER, android.hardware.Sensor.TYPE_GYROSCOPE}) {
                org.robolectric.Shadows.shadowOf(sensors).addSensor(org.robolectric.shadows.ShadowSensor.newInstance(type));
            }
            addInputDevice(activity.get(), 2, true, InputDevice.SOURCE_JOYSTICK | InputDevice.SOURCE_GAMEPAD);
            if (connectAs != null) {
                ControllerButtonMap stored = new ControllerButtonMap();
                stored.setConnectAs(connectAs);
                stored.save(activity.get(), ControllerButtonMap.deviceKey(0, 0, "Controller 2"));
            }
            Connection connection = new Connection(73);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.multiController = true;
            prefs.gamepadMotionSensors = true;
            prefs.gamepadMotionSensorsFallbackToDevice = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, prefs);
            // Idling the main looper would also run the Shield service binding; run only what the arrival posts.
            MainThreadPosts posts = new MainThreadPosts();
            ReflectionHelpers.setField(handler, "mainThreadHandler", posts);
            org.robolectric.shadows.ShadowToast.reset();
            try {
                PinnedArrival result = new PinnedArrival();
                String[] prepared = handler.prepareControllersForLaunch().split(",");
                assertEquals(1, prepared.length);
                posts.runAll();
                java.util.Map<Integer, ControllerHandler.InputDeviceContext> contexts =
                        ReflectionHelpers.getField(handler, "inputDeviceContexts");
                ControllerHandler.InputDeviceContext context = contexts.get(2);
                assertEquals(connectAs == null ? ControllerButtonMap.CONNECT_AS_AUTOMATIC : connectAs.byteValue(),
                        context.buttonMap.connectAs());
                result.launch = prepared[0];
                result.type = connection.arrivalType;
                result.caps = connection.arrivalCaps;
                result.toast = org.robolectric.shadows.ShadowToast.getLatestToast() != null;
                result.clickpad = context.needsClickpadEmulation;
                result.deviceSensors = context.sensorManager == sensors;
                assertEquals(Short.parseShort(prepared[0].split(":")[2]), result.caps);
                return result;
            } finally {
                handler.destroy();
                activity.get().getSharedPreferences("ControllerButtonMaps", Context.MODE_PRIVATE).edit().clear().commit();
            }
        }
    }

    @Test public void preparationDoesNotSelectTheMicrophoneBeforeAudioNegotiation() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Connection connection = new Connection(73);
            ControllerHandler handler = handler(activity.get(), connection);
            Pad pad = new Pad();
            try {
                handler.deviceAdded(pad);
                assertFalse(handler.prepareControllersForLaunch().isEmpty());
                assertFalse(ReflectionHelpers.callInstanceMethod(connection, "controllerMicrophoneOwnsRoute"));
                assertEquals(1, connection.arrivals);
            } finally { handler.destroy(); }
        }
    }

    @Test public void launchDoesNotWaitWithoutAWaveformReadyDualSense() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Connection connection = new Connection(73);
            ControllerHandler handler = handler(activity.get(), connection);
            ExecutorService worker = Executors.newSingleThreadExecutor();
            try {
                // No USB DualSense is attached: nothing can become ready, so launch goes ahead at once.
                assertEquals("", worker.submit(handler::prepareControllersForLaunch).get(1, TimeUnit.SECONDS));
                // A handed-over DualSense whose waveform output could not start will not gain it either.
                usbManager(activity.get()).addOrUpdateUsbDevice(UsbPads.dualSense("/dev/bus/usb/002/001"), true);
                handler.deviceAdded(new Pad((short) MoonBridge.LI_CCAP_RUMBLE));
                assertFalse(worker.submit(handler::prepareControllersForLaunch).get(1, TimeUnit.SECONDS).isEmpty());
                assertEquals(1, connection.arrivals);
            } finally {
                worker.shutdownNow();
                handler.destroy();
            }
        }
    }

    @Test public void anAttachedDualSenseNotYetHandedOverMakesLaunchWait() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            usbManager(activity.get()).addOrUpdateUsbDevice(UsbPads.dualSense("/dev/bus/usb/002/002"), true);
            Connection connection = new Connection(73);
            ControllerHandler handler = handler(activity.get(), connection);
            ExecutorService worker = Executors.newSingleThreadExecutor();
            try {
                Future<String> launch = worker.submit(handler::prepareControllersForLaunch);
                try {
                    launch.get(300, TimeUnit.MILLISECONDS);
                    fail("Launch went ahead while the USB service was still starting the attached DualSense");
                } catch (TimeoutException expected) {
                }
                // The USB service hands the started pad over with its waveform output ready.
                handler.deviceAdded(new Pad());
                assertFalse(launch.get(2, TimeUnit.SECONDS).isEmpty());
            } finally {
                worker.shutdownNow();
                handler.destroy();
            }
        }
    }

    @Test public void aDualSenseAtTheUsbPermissionPromptDoesNotHoldTheLaunch() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            // Attached, but the person has not answered Android's USB permission prompt yet.
            usbManager(activity.get()).addOrUpdateUsbDevice(UsbPads.dualSense("/dev/bus/usb/002/003"), false);
            ControllerHandler handler = handler(activity.get(), new Connection(73));
            ExecutorService worker = Executors.newSingleThreadExecutor();
            try {
                assertEquals("", worker.submit(handler::prepareControllersForLaunch).get(1, TimeUnit.SECONDS));
            } finally {
                worker.shutdownNow();
                handler.destroy();
            }
        }
    }

    // Android 13 registers the USB service's unexported receiver without a manifest permission.
    @Config(sdk = 33)
    @Test public void aDualSenseWhoseDriverFailedToStartDoesNotHoldTheLaunch() throws Exception {
        // The test runs the main looper; the SHIELD accessory service is not on this device.
        org.robolectric.Shadows.shadowOf(org.robolectric.RuntimeEnvironment.getApplication()).declareComponentUnbindable(
                new android.content.ComponentName("com.nvidia.blakepairing", "com.nvidia.blakepairing.AccessoryService"));
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            android.preference.PreferenceManager.getDefaultSharedPreferences(activity.get()).edit()
                    .putBoolean("checkbox_usb_dualsense", true).commit();
            UsbPads.Connection.reset();
            // Android's own driver keeps the HID interface: the USB service cannot claim it.
            UsbPads.Connection.failClaims();
            usbManager(activity.get()).addOrUpdateUsbDevice(UsbPads.dualSense("/dev/bus/usb/002/004"), true);
            ControllerHandler handler = handler(activity.get(), new Connection(73));
            ServiceController<UsbDriverService> service = Robolectric.buildService(UsbDriverService.class).create();
            ExecutorService worker = Executors.newSingleThreadExecutor();
            try {
                UsbDriverService.UsbDriverBinder binder = (UsbDriverService.UsbDriverBinder) service.get().onBind(new Intent());
                binder.setListener(handler);
                binder.start();
                Future<String> launch = worker.submit(handler::prepareControllersForLaunch);
                long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(2);
                while (!launch.isDone() && System.nanoTime() < deadline) {
                    // The service reports the failed start on the main thread.
                    ShadowLooper.idleMainLooper();
                    Thread.sleep(10);
                }
                assertTrue("Launch kept waiting for a DualSense whose driver failed", launch.isDone());
                assertEquals("", launch.get());
                assertEquals(1, UsbPads.Connection.closes.get());
            } finally {
                worker.shutdownNow();
                service.destroy();
                handler.destroy();
            }
        }
    }

    @Test public void inputWaitsWhileLaunchPreparationAnnouncesAPad() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            CountDownLatch announcing = new CountDownLatch(1), release = new CountDownLatch(1);
            AtomicInteger inProgress = new AtomicInteger();
            AtomicBoolean overlapped = new AtomicBoolean();
            List<Byte> slots = Collections.synchronizedList(new ArrayList<>());
            Connection connection = new Connection(73) {
                @Override public int sendControllerArrivalEvent(byte slot, short mask, byte type, int buttons, short caps) {
                    if (inProgress.incrementAndGet() > 1) overlapped.set(true);
                    slots.add(slot);
                    if ((caps & MoonBridge.LI_CCAP_HAPTICS_PCM) != 0) {
                        // The connection worker is announcing the waveform pad before launch.
                        announcing.countDown();
                        try { release.await(2, TimeUnit.SECONDS); } catch (InterruptedException e) { Thread.currentThread().interrupt(); }
                    }
                    inProgress.decrementAndGet();
                    return super.sendControllerArrivalEvent(slot, mask, type, buttons, caps);
                }
            };
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.usbDualSenseHaptics = true;
            prefs.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, prefs);
            handler.deviceAdded(new Pad());
            handler.deviceAdded(new Pad(43, MoonBridge.LI_CCAP_RUMBLE));
            ExecutorService threads = Executors.newFixedThreadPool(2);
            try {
                Future<String> launch = threads.submit(handler::prepareControllersForLaunch);
                assertTrue(announcing.await(2, TimeUnit.SECONDS));
                // The second pad's first input arrives meanwhile and needs a slot of its own.
                Future<?> input = threads.submit(() -> handler.reportControllerState(43, ControllerPacket.A_FLAG,
                        0, 0, 0, 0, 0, 0));
                try { input.get(300, TimeUnit.MILLISECONDS); } catch (TimeoutException expected) { }
                assertFalse("Slot assignment must not run on two threads at once", overlapped.get());
                release.countDown();
                assertFalse(launch.get(2, TimeUnit.SECONDS).isEmpty());
                input.get(2, TimeUnit.SECONDS);
                assertEquals(Arrays.asList((byte) 0, (byte) 1), slots);
            } finally {
                release.countDown();
                threads.shutdownNow();
                handler.destroy();
            }
        }
    }

    @Test public void inputDuringAnotherPadsSlotAssignmentSeesTheFinishedMask() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            CountDownLatch announcing = new CountDownLatch(1), release = new CountDownLatch(1);
            AtomicBoolean assigning = new AtomicBoolean();
            List<String> inputsDuringAssignment = Collections.synchronizedList(new ArrayList<>());
            Connection connection = new Connection(73) {
                @Override public int sendControllerArrivalEvent(byte slot, short mask, byte type, int buttons, short caps) {
                    if ((caps & MoonBridge.LI_CCAP_HAPTICS_PCM) != 0) {
                        // Launch preparation is still inside the waveform pad's slot assignment.
                        assigning.set(true);
                        announcing.countDown();
                        try { release.await(2, TimeUnit.SECONDS); } catch (InterruptedException e) { Thread.currentThread().interrupt(); }
                        assigning.set(false);
                    }
                    return super.sendControllerArrivalEvent(slot, mask, type, buttons, caps);
                }
                @Override public void sendControllerInput(short slot, short mask, int buttons, byte leftTrigger,
                                                         byte rightTrigger, short leftX, short leftY, short rightX, short rightY) {
                    if (assigning.get()) inputsDuringAssignment.add("slot " + slot + ", mask " + mask);
                    super.sendControllerInput(slot, mask, buttons, leftTrigger, rightTrigger, leftX, leftY, rightX, rightY);
                }
            };
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.usbDualSenseHaptics = true;
            prefs.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, prefs);
            handler.deviceAdded(new Pad(43, MoonBridge.LI_CCAP_RUMBLE));
            handler.reportControllerState(43, ControllerPacket.A_FLAG, 0, 0, 0, 0, 0, 0);
            assertEquals(1, connection.inputs);
            handler.deviceAdded(new Pad());
            ExecutorService threads = Executors.newFixedThreadPool(2);
            try {
                Future<String> launch = threads.submit(handler::prepareControllersForLaunch);
                assertTrue(announcing.await(2, TimeUnit.SECONDS));
                // The pad that already has slot 0 keeps sending input on the main thread meanwhile.
                Future<?> input = threads.submit(() -> handler.reportControllerState(43, 0, 0, 0, 0, 0, 0, 0));
                try { input.get(300, TimeUnit.MILLISECONDS); } catch (TimeoutException expected) { }
                assertEquals("The active-pad mask must not be read mid-assignment", List.of(), inputsDuringAssignment);
                release.countDown();
                assertFalse(launch.get(2, TimeUnit.SECONDS).isEmpty());
                input.get(2, TimeUnit.SECONDS);
                assertEquals(2, connection.inputs);
            } finally {
                release.countDown();
                threads.shutdownNow();
                handler.destroy();
            }
        }
    }

    @Test public void monitorAndRevokedInputCannotPrepareBindOrRouteControllerAudio() {
        for (int appId : new int[] {2147483505, 73}) {
            checkDeniedControllerAccess(appId, appId == 73 ? 0 : -1);
        }
    }

    @Test public void keyboardOnlyAccessCannotPrepareAnnounceBindOrSendControllerInput() {
        checkDeniedControllerAccess(73, 1 << 12);
    }

    private void checkDeniedControllerAccess(int appId, int permission) {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Connection connection = new Connection(appId);
            ComputerDetails details = new ComputerDetails(); details.permission = permission;
            ReflectionHelpers.setField(connection, "hostDetails", details);
            assertFalse(connection.canSendControllerInput());
            if (permission == (1 << 12)) assertTrue(connection.canSendInput());
            ControllerHandler handler = handler(activity.get(), connection);
            Pad pad = new Pad();
            try {
                handler.deviceAdded(pad);
                assertEquals("", handler.prepareControllersForLaunch());
                handler.resendControllerArrivals();
                handler.reportControllerState(42, 0, 0, 0, 0, 0, 0, 0);
                ControllerHandler.UsbDeviceContext context = handler.new UsbDeviceContext();
                context.device = pad; context.assignedControllerNumber = true;
                context.sendControllerArrival();
                handler.handleControllerAudio(0x5535, new byte[] {1, 3, 0, 0, 3, 0, 0, 0});
                assertEquals(0, connection.arrivals);
                assertEquals(0, connection.inputs);
                assertEquals(0, pad.audioBindings);
                assertEquals(0, pad.audioPackets);
                context.destroy();
            } finally { handler.destroy(); }
        }
    }

    @Test public void keyboardOnlyAccessCannotUseAnAlreadyBoundControllerAudioRoute() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Connection connection = new Connection(73);
            ControllerHandler handler = handler(activity.get(), connection);
            Pad pad = new Pad();
            ControllerHandler.UsbDeviceContext context = handler.new UsbDeviceContext();
            context.device = pad; context.assignedControllerNumber = true;
            try {
                assertFalse("No DualSense audio yet: the renderer skips its volume lookups",
                        handler.headphoneAudioSink().active());
                context.sendControllerArrival();
                assertTrue(handler.headphoneAudioSink().active());
                byte[] control = {1, 3, 0, 0, 3, 0, 0, 0};
                handler.handleControllerAudio(0x5535, control);
                handler.handleControllerHaptics((short) 0, 0, new byte[4]);
                assertTrue(handler.routeHeadphoneAudio(new short[2], 2, 1));
                assertEquals(1, pad.audioPackets);
                assertEquals(1, pad.headphonePackets);
                assertEquals(1, pad.waveforms);

                ComputerDetails keyboardOnly = new ComputerDetails(); keyboardOnly.permission = 1 << 12;
                ReflectionHelpers.setField(connection, "hostDetails", keyboardOnly);
                context.sendControllerArrival();
                handler.handleControllerAudio(0x5535, control);
                handler.handleControllerHaptics((short) 0, 1, new byte[4]);
                assertFalse(handler.routeHeadphoneAudio(new short[2], 2, 1));
                assertFalse(handler.headphoneAudioSink().active());
                assertEquals(1, connection.arrivals);
                assertEquals(1, pad.audioBindings);
                assertEquals(1, pad.audioPackets);
                assertEquals(1, pad.headphonePackets);
                assertEquals(1, pad.waveforms);
            } finally { context.destroy(); handler.destroy(); }
        }
    }

    @Test public void concurrentPrepareInputDeviceAndGetContextForEventShareOneContextAndSlot() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            final int devId = 42;
            addInputDevice(activity.get(), devId, true, InputDevice.SOURCE_JOYSTICK | InputDevice.SOURCE_GAMEPAD);
            Connection connection = new Connection(73);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.multiController = true;
            java.util.concurrent.CyclicBarrier bothCreating = new java.util.concurrent.CyclicBarrier(2);
            AtomicInteger creations = new AtomicInteger();
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, prefs) {
                @Override protected InputDeviceContext createInputDeviceContextForDevice(InputDevice dev) {
                    creations.incrementAndGet();
                    try {
                        bothCreating.await(2, TimeUnit.SECONDS);
                    } catch (Exception e) {
                        throw new RuntimeException(e);
                    }
                    return super.createInputDeviceContextForDevice(dev);
                }
            };
            try {
                android.view.KeyEvent event = new android.view.KeyEvent(0, 0, android.view.KeyEvent.ACTION_DOWN,
                        android.view.KeyEvent.KEYCODE_BUTTON_A, 0, 0, devId, 0, 0, InputDevice.SOURCE_GAMEPAD);
                org.robolectric.Shadows.shadowOf((android.view.InputEvent) event).setDevice(InputDevice.getDevice(devId));
                assertEquals(devId, event.getDeviceId());
                assertNotNull("KeyEvent must resolve the added InputDevice", event.getDevice());
                ExecutorService pool = Executors.newFixedThreadPool(2);
                try {
                    Future<ControllerHandler.InputDeviceContext> prepared = pool.submit(() ->
                            ReflectionHelpers.callInstanceMethod(handler.slots, "prepareInputDevice",
                                    ReflectionHelpers.ClassParameter.from(int.class, devId)));
                    Future<ControllerHandler.InputDeviceContext> fromEvent = pool.submit(() -> {
                        ControllerHandler.InputDeviceContext ctx = ReflectionHelpers.callInstanceMethod(
                                handler.gamepad, "getContextForEvent",
                                ReflectionHelpers.ClassParameter.from(android.view.InputEvent.class, event));
                        if (ctx != null) handler.assignControllerNumberIfNeeded(ctx);
                        return ctx;
                    });
                    ControllerHandler.InputDeviceContext ctxA = prepared.get(5, TimeUnit.SECONDS);
                    ControllerHandler.InputDeviceContext ctxB = fromEvent.get(5, TimeUnit.SECONDS);
                    assertNotNull(ctxA);
                    assertSame("concurrent prepareInputDevice and getContextForEvent must share one context", ctxA, ctxB);
                    assertEquals("both threads raced through creation", 2, creations.get());
                    assertEquals("one gamepad must occupy only slot 0", 0, ctxA.controllerNumber);
                    assertEquals("only one host slot must be reserved", 1, handler.getActiveControllerMask());
                    assertEquals("only one controller arrival must be sent", 1, connection.arrivals);
                } finally {
                    pool.shutdownNow();
                }
            } finally { handler.destroy(); }
        }
    }

    @Test public void sc26ProductionArrivalLaunchPrepAndButtonsHonorConnectAsAndBootMouseEnumeration() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            // Create a mock SC26 USB device (28de:1302) with a vendor HID interface + interrupt IN endpoint.
            android.hardware.usb.UsbEndpoint epIn = ReflectionHelpers.callConstructor(
                    android.hardware.usb.UsbEndpoint.class,
                    ReflectionHelpers.ClassParameter.from(int.class, 0x81),
                    ReflectionHelpers.ClassParameter.from(int.class, android.hardware.usb.UsbConstants.USB_ENDPOINT_XFER_INT),
                    ReflectionHelpers.ClassParameter.from(int.class, 64),
                    ReflectionHelpers.ClassParameter.from(int.class, 1));
            android.hardware.usb.UsbInterface vendorIf = ReflectionHelpers.callConstructor(
                    android.hardware.usb.UsbInterface.class,
                    ReflectionHelpers.ClassParameter.from(int.class, 2),
                    ReflectionHelpers.ClassParameter.from(int.class, 0),
                    ReflectionHelpers.ClassParameter.from(String.class, "sc26"),
                    ReflectionHelpers.ClassParameter.from(int.class, android.hardware.usb.UsbConstants.USB_CLASS_HID),
                    ReflectionHelpers.ClassParameter.from(int.class, 0),
                    ReflectionHelpers.ClassParameter.from(int.class, 0));
            ReflectionHelpers.callInstanceMethod(vendorIf, "setEndpoints",
                    ReflectionHelpers.ClassParameter.from(android.os.Parcelable[].class, new android.os.Parcelable[]{epIn}));
            android.hardware.usb.UsbDevice usb = org.robolectric.shadow.api.Shadow.newInstanceOf(android.hardware.usb.UsbDevice.class);
            ReflectionHelpers.setField(usb, "mName", "/dev/bus/usb/001/099");
            ReflectionHelpers.setField(usb, "mVendorId", com.limelight.binding.input.driver.SteamController2026Driver.VALVE_VENDOR_ID);
            ReflectionHelpers.setField(usb, "mProductId", com.limelight.binding.input.driver.SteamController2026Driver.PRODUCT_ID_USB);
            ReflectionHelpers.setField(usb, "mConfigurations", new android.hardware.usb.UsbConfiguration[0]);
            ReflectionHelpers.setField(usb, "mInterfaces", new android.hardware.usb.UsbInterface[]{vendorIf});

            // Attach both the USB device AND a kernel boot mouse InputDevice sharing 28de:1302.
            usbManager(activity.get()).addOrUpdateUsbDevice(usb, true);
            addInputDevice(activity.get(), 88, true, InputDevice.SOURCE_MOUSE, "Valve Mouse",
                    com.limelight.binding.input.driver.SteamController2026Driver.VALVE_VENDOR_ID,
                    com.limelight.binding.input.driver.SteamController2026Driver.PRODUCT_ID_USB);
            assertEquals("SC26 must still be counted in gcmap despite kernel boot mouse InputDevice",
                    1, ControllerDeviceClassifier.getAttachedControllerMask(activity.get()));

            // An idle wireless puck (28de:1304) must NOT inflate gcmap before a controller links.
            android.hardware.usb.UsbDevice puck = org.robolectric.shadow.api.Shadow.newInstanceOf(android.hardware.usb.UsbDevice.class);
            ReflectionHelpers.setField(puck, "mName", "/dev/bus/usb/001/100");
            ReflectionHelpers.setField(puck, "mVendorId", com.limelight.binding.input.driver.SteamController2026Driver.VALVE_VENDOR_ID);
            ReflectionHelpers.setField(puck, "mProductId", com.limelight.binding.input.driver.SteamController2026Driver.PRODUCT_ID_PUCK);
            ReflectionHelpers.setField(puck, "mConfigurations", new android.hardware.usb.UsbConfiguration[0]);
            ReflectionHelpers.setField(puck, "mInterfaces", new android.hardware.usb.UsbInterface[]{vendorIf});
            usbManager(activity.get()).addOrUpdateUsbDevice(puck, true);
            assertEquals("Idle wireless puck must not add a phantom slot to gcmap",
                    1, ControllerDeviceClassifier.getAttachedControllerMask(activity.get()));

            // 1. Default Steam mode: sends 0x5500_0008 before LI_CTYPE_STEAM arrival and keeps 0x4000 & 0x40_0000.
            byte[] fakeAttrs = new byte[com.limelight.binding.input.driver.SteamController2026Driver.STEAM_ATTRIBUTES_BYTES];
            fakeAttrs[12] = 0x01; // non-zero valid_mask
            android.hardware.usb.UsbDeviceConnection usbConn = org.robolectric.shadow.api.Shadow.newInstanceOf(android.hardware.usb.UsbDeviceConnection.class);
            com.limelight.binding.input.driver.SteamController2026Driver steamDriver =
                    new com.limelight.binding.input.driver.SteamController2026Driver(usb, usbConn, 70, null) {
                        @Override public byte[] readSteamAttributesPacket(byte controllerNumber) {
                            byte[] copy = fakeAttrs.clone();
                            copy[8] = controllerNumber;
                            return copy;
                        }
                    };
            Connection connSteam = new Connection(73);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.multiController = true;
            ControllerHandler handlerSteam = new ControllerHandler(activity.get(), connSteam, null, prefs);
            try {
                handlerSteam.connectionStarted = true;
                handlerSteam.deviceAdded(steamDriver);
                assertEquals(MoonBridge.LI_CTYPE_STEAM, connSteam.arrivalType);
                assertEquals(1, connSteam.steamAttributes);
                assertTrue("0x5500_0008 must precede arrival: " + connSteam.events,
                        connSteam.events.indexOf("attrs 0") >= 0
                                && connSteam.events.indexOf("attrs 0") < connSteam.events.indexOf("arrival 0"));
                assertNotEquals(0, connSteam.arrivalCaps & com.limelight.binding.input.driver.SteamController2026Driver.LI_CCAP_STEAM_ATTRIBUTES);
                assertNotEquals(0, connSteam.arrivalButtons & com.limelight.binding.input.driver.SteamController2026Driver.LEFT_GRIP_TOUCH_FLAG);
                String preparedSteam = handlerSteam.prepareControllersForLaunch();
                String[] steamParts = preparedSteam.split(":");
                assertEquals(4, steamParts.length);
                assertEquals(String.valueOf(MoonBridge.LI_CTYPE_STEAM), steamParts[1]);
                assertNotEquals(0, Integer.parseInt(steamParts[2]) & com.limelight.binding.input.driver.SteamController2026Driver.LI_CCAP_STEAM_ATTRIBUTES);
                handlerSteam.reportControllerState(70,
                        ControllerPacket.A_FLAG | com.limelight.binding.input.driver.SteamController2026Driver.LEFT_GRIP_TOUCH_FLAG,
                        0, 0, 0, 0, 0, 0);
                int sentGrip = ControllerPacket.A_FLAG | com.limelight.binding.input.driver.SteamController2026Driver.LEFT_GRIP_TOUCH_FLAG;
                assertTrue("Steam mode must preserve LEFT_GRIP_TOUCH_FLAG: " + connSteam.events,
                        connSteam.events.contains("input 0 " + sentGrip));
            } finally {
                handlerSteam.destroy();
            }

            // 2. Pinned to PlayStation via ControllerButtonMap.connectAs: strips 0x4000/Steam bits,
            //    skips 0x5500_0008, and filters 0x40_0000 out of arrival, launch prep, and live buttons.
            String storageKey = ControllerButtonMap.deviceKey(
                    com.limelight.binding.input.driver.SteamController2026Driver.VALVE_VENDOR_ID,
                    com.limelight.binding.input.driver.SteamController2026Driver.PRODUCT_ID_USB,
                    usb.getDeviceName());
            ControllerButtonMap pinnedPs = new ControllerButtonMap();
            pinnedPs.setConnectAs(MoonBridge.LI_CTYPE_PS);
            pinnedPs.save(activity.get(), storageKey);
            Connection connPs = new Connection(73);
            ControllerHandler handlerPs = new ControllerHandler(activity.get(), connPs, null, prefs);
            try {
                handlerPs.connectionStarted = true;
                handlerPs.deviceAdded(steamDriver);
                assertEquals(MoonBridge.LI_CTYPE_PS, connPs.arrivalType);
                assertEquals("Pinned PS arrival must not send 0x5500_0008", 0, connPs.steamAttributes);
                assertEquals("Pinned PS must strip SC26 0x4000 and Steam caps", 0,
                        connPs.arrivalCaps & com.limelight.binding.input.driver.SteamController2026Driver.SC26_ONLY_CAPABILITIES);
                assertEquals("Pinned PS arrival must strip 0x40_0000", 0,
                        connPs.arrivalButtons & com.limelight.binding.input.driver.SteamController2026Driver.LEFT_GRIP_TOUCH_FLAG);

                String prepared = handlerPs.prepareControllersForLaunch();
                String[] parts = prepared.split(":");
                assertEquals(4, parts.length);
                assertEquals(String.valueOf(MoonBridge.LI_CTYPE_PS), parts[1]);
                int prepCaps = Integer.parseInt(parts[2]);
                int prepButtons = Integer.parseInt(parts[3]);
                assertEquals(0, prepCaps & com.limelight.binding.input.driver.SteamController2026Driver.SC26_ONLY_CAPABILITIES);
                assertEquals(0, prepButtons & com.limelight.binding.input.driver.SteamController2026Driver.LEFT_GRIP_TOUCH_FLAG);

                handlerPs.reportControllerState(70,
                        ControllerPacket.A_FLAG | com.limelight.binding.input.driver.SteamController2026Driver.LEFT_GRIP_TOUCH_FLAG,
                        0, 0, 0, 0, 0, 0);
                assertTrue("Pinned PS live input must filter 0x40_0000: " + connPs.events,
                        connPs.events.contains("input 0 " + ControllerPacket.A_FLAG));
            } finally {
                handlerPs.destroy();
            }
        }
    }

    @Test public void linkedPuckDoesNotCutShortWiredSc26HandoverWait() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            android.hardware.usb.UsbEndpoint epIn = ReflectionHelpers.callConstructor(
                    android.hardware.usb.UsbEndpoint.class,
                    ReflectionHelpers.ClassParameter.from(int.class, 0x81),
                    ReflectionHelpers.ClassParameter.from(int.class, android.hardware.usb.UsbConstants.USB_ENDPOINT_XFER_INT),
                    ReflectionHelpers.ClassParameter.from(int.class, 64),
                    ReflectionHelpers.ClassParameter.from(int.class, 1));
            android.hardware.usb.UsbInterface vendorIf = ReflectionHelpers.callConstructor(
                    android.hardware.usb.UsbInterface.class,
                    ReflectionHelpers.ClassParameter.from(int.class, 2),
                    ReflectionHelpers.ClassParameter.from(int.class, 0),
                    ReflectionHelpers.ClassParameter.from(String.class, "sc26"),
                    ReflectionHelpers.ClassParameter.from(int.class, android.hardware.usb.UsbConstants.USB_CLASS_HID),
                    ReflectionHelpers.ClassParameter.from(int.class, 0),
                    ReflectionHelpers.ClassParameter.from(int.class, 0));
            ReflectionHelpers.callInstanceMethod(vendorIf, "setEndpoints",
                    ReflectionHelpers.ClassParameter.from(android.os.Parcelable[].class, new android.os.Parcelable[]{epIn}));

            android.hardware.usb.UsbDevice wiredUsb = org.robolectric.shadow.api.Shadow.newInstanceOf(android.hardware.usb.UsbDevice.class);
            ReflectionHelpers.setField(wiredUsb, "mName", "/dev/bus/usb/001/110");
            ReflectionHelpers.setField(wiredUsb, "mVendorId", com.limelight.binding.input.driver.SteamController2026Driver.VALVE_VENDOR_ID);
            ReflectionHelpers.setField(wiredUsb, "mProductId", com.limelight.binding.input.driver.SteamController2026Driver.PRODUCT_ID_USB);
            ReflectionHelpers.setField(wiredUsb, "mConfigurations", new android.hardware.usb.UsbConfiguration[0]);
            ReflectionHelpers.setField(wiredUsb, "mInterfaces", new android.hardware.usb.UsbInterface[]{vendorIf});

            android.hardware.usb.UsbDevice puckUsb = org.robolectric.shadow.api.Shadow.newInstanceOf(android.hardware.usb.UsbDevice.class);
            ReflectionHelpers.setField(puckUsb, "mName", "/dev/bus/usb/001/111");
            ReflectionHelpers.setField(puckUsb, "mVendorId", com.limelight.binding.input.driver.SteamController2026Driver.VALVE_VENDOR_ID);
            ReflectionHelpers.setField(puckUsb, "mProductId", com.limelight.binding.input.driver.SteamController2026Driver.PRODUCT_ID_PUCK);
            ReflectionHelpers.setField(puckUsb, "mConfigurations", new android.hardware.usb.UsbConfiguration[0]);
            ReflectionHelpers.setField(puckUsb, "mInterfaces", new android.hardware.usb.UsbInterface[]{vendorIf});

            // Both the wired 0x1302 and the wireless 0x1304 puck are attached and permitted.
            usbManager(activity.get()).addOrUpdateUsbDevice(wiredUsb, true);
            usbManager(activity.get()).addOrUpdateUsbDevice(puckUsb, true);

            android.hardware.usb.UsbDeviceConnection usbConn = org.robolectric.shadow.api.Shadow.newInstanceOf(android.hardware.usb.UsbDeviceConnection.class);
            com.limelight.binding.input.driver.SteamController2026Driver puckDriver =
                    new com.limelight.binding.input.driver.SteamController2026Driver(puckUsb, usbConn, 71, null);
            com.limelight.binding.input.driver.SteamController2026Driver wiredDriver =
                    new com.limelight.binding.input.driver.SteamController2026Driver(wiredUsb, usbConn, 72, null);

            Connection conn = new Connection(73);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.multiController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), conn, null, prefs);
            ExecutorService pool = Executors.newSingleThreadExecutor();
            try {
                // Only the linked puck has handed over so far; the wired 0x1302 is still initializing.
                handler.deviceAdded(puckDriver);
                Future<String> prepared = pool.submit(handler::prepareControllersForLaunch);

                // Must STILL be waiting for the wired 0x1302 instead of counting the puck toward handedOverSc26.
                try {
                    String premature = prepared.get(150, TimeUnit.MILLISECONDS);
                    fail("prepareControllersForLaunch exited early with only puck handed over: " + premature);
                } catch (TimeoutException expected) {
                    // Expected: still waiting for the wired 0x1302.
                }

                // Hand over the wired 0x1302; prepareControllersForLaunch should now finish with both pads.
                handler.deviceAdded(wiredDriver);
                String result = prepared.get(2, TimeUnit.SECONDS);
                String[] parts = result.split(",");
                assertEquals("both puck and wired SC26 must be prepared: " + result, 2, parts.length);
            } finally {
                pool.shutdownNow();
                handler.destroy();
            }
        }
    }

    @Test public void emulatedControllerOverridesPerControllerConnectAsWhileAutoPreservesIt() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            addInputDevice(activity.get(), 2, true, InputDevice.SOURCE_JOYSTICK | InputDevice.SOURCE_GAMEPAD,
                    "DualSense", 0x054c, 0x0ce6);
            ControllerButtonMap stored = new ControllerButtonMap();
            stored.setConnectAs(ControllerButtonMap.CONNECT_AS_XBOX);
            stored.save(activity.get(), ControllerButtonMap.deviceKey(0x054c, 0x0ce6, "DualSense"));
            try {
                // With emulatedController = "auto", per-controller Connect as (Xbox) is preserved.
                Connection autoConn = new Connection(73);
                PreferenceConfiguration autoPrefs = new PreferenceConfiguration();
                autoPrefs.multiController = true;
                autoPrefs.emulatedController = "auto";
                ControllerHandler autoHandler = new ControllerHandler(activity.get(), autoConn, null, autoPrefs);
                try {
                    String prepared = autoHandler.prepareControllersForLaunch();
                    assertTrue(prepared, prepared.startsWith("0:" + MoonBridge.LI_CTYPE_XBOX + ":"));
                    assertEquals(MoonBridge.LI_CTYPE_XBOX, autoConn.arrivalType);
                } finally {
                    autoHandler.destroy();
                }

                // With emulatedController = "steam", the session override beats per-controller Connect as (Xbox).
                Connection steamConn = new Connection(73);
                PreferenceConfiguration steamPrefs = new PreferenceConfiguration();
                steamPrefs.multiController = true;
                steamPrefs.emulatedController = "steam";
                ControllerHandler steamHandler = new ControllerHandler(activity.get(), steamConn, null, steamPrefs);
                try {
                    String prepared = steamHandler.prepareControllersForLaunch();
                    assertTrue(prepared, prepared.startsWith("0:" + MoonBridge.LI_CTYPE_STEAM + ":"));
                    assertEquals(MoonBridge.LI_CTYPE_STEAM, steamConn.arrivalType);
                    assertTrue((steamConn.arrivalCaps & SteamControls.LI_CCAP_STEAM_HAPTIC) != 0);
                } finally {
                    steamHandler.destroy();
                }

                // USB pad also follows emulatedController (overriding its stored Connect as Xbox).
                Connection usbConn = new Connection(73);
                PreferenceConfiguration usbPrefs = new PreferenceConfiguration();
                usbPrefs.multiController = true;
                usbPrefs.emulatedController = "steam";
                ControllerHandler usbHandler = new ControllerHandler(activity.get(), usbConn, null, usbPrefs);
                try {
                    usbHandler.deviceAdded(new Pad());
                    String prepared = usbHandler.prepareControllersForLaunch();
                    assertTrue(prepared, prepared.contains("0:" + MoonBridge.LI_CTYPE_STEAM + ":"));
                    assertTrue(prepared, prepared.contains("1:" + MoonBridge.LI_CTYPE_STEAM + ":"));
                    assertEquals(Byte.valueOf(MoonBridge.LI_CTYPE_STEAM), usbConn.typeBySlot.get((byte) 0));
                    assertEquals(Byte.valueOf(MoonBridge.LI_CTYPE_STEAM), usbConn.typeBySlot.get((byte) 1));
                    assertTrue((usbConn.arrivalCaps & SteamControls.LI_CCAP_STEAM_HAPTIC) != 0);
                } finally {
                    usbHandler.destroy();
                }
            } finally {
                activity.get().getSharedPreferences("ControllerButtonMaps", Context.MODE_PRIVATE).edit().clear().commit();
            }
        }
    }

    @Test public void emulatedControllerOverridesOnscreenPadArrivalTypeAndCapabilities() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Connection steamConn = new Connection(73);
            PreferenceConfiguration steamPrefs = new PreferenceConfiguration();
            steamPrefs.multiController = true;
            steamPrefs.onscreenController = true;
            steamPrefs.emulatedController = "steam";
            ControllerHandler steamHandler = new ControllerHandler(activity.get(), steamConn, null, steamPrefs);
            try {
                String prepared = steamHandler.prepareControllersForLaunch();
                assertTrue(prepared, prepared.startsWith("0:" + MoonBridge.LI_CTYPE_STEAM + ":"));
                steamHandler.resendControllerArrivals();
                assertEquals(MoonBridge.LI_CTYPE_STEAM, steamConn.arrivalType);
                assertTrue((steamConn.arrivalCaps & SteamControls.LI_CCAP_STEAM_HAPTIC) != 0);
            } finally {
                steamHandler.destroy();
            }

            Connection xboxConn = new Connection(73);
            PreferenceConfiguration xboxPrefs = new PreferenceConfiguration();
            xboxPrefs.multiController = true;
            xboxPrefs.onscreenController = true;
            xboxPrefs.showTouchpadButton = true;
            xboxPrefs.emulatedController = "xbox";
            ControllerHandler xboxHandler = new ControllerHandler(activity.get(), xboxConn, null, xboxPrefs);
            try {
                String prepared = xboxHandler.prepareControllersForLaunch();
                assertTrue(prepared, prepared.startsWith("0:" + MoonBridge.LI_CTYPE_XBOX + ":"));
                xboxHandler.resendControllerArrivals();
                assertEquals(MoonBridge.LI_CTYPE_XBOX, xboxConn.arrivalType);
                assertEquals(0, xboxConn.arrivalCaps & (MoonBridge.LI_CCAP_ACCEL | MoonBridge.LI_CCAP_GYRO | MoonBridge.LI_CCAP_TOUCHPAD));
            } finally {
                xboxHandler.destroy();
            }
        }
    }
}
