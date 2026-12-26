/**
 * Unit tests for {@link ControllerMotionBridge} verifying gyro-at-rest shutdown/PiP and
 * device-sensor fallback motion packets are suppressed while a USB controller on that slot
 * still has {@code arrivalPending == true}.
 */
package com.limelight.binding.input;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.hardware.Sensor;
import android.hardware.SensorEvent;
import android.hardware.SensorEventListener;
import android.hardware.SensorManager;
import android.os.Handler;

import com.limelight.binding.input.driver.AbstractController;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.TestHosts;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadow.api.Shadow;
import org.robolectric.shadows.ShadowSensor;
import org.robolectric.shadows.ShadowSystemClock;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Map;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = {com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
                MotionSensorThreadTest.RecordingSensors.class,
                MotionSensorThreadTest.RecordingSystemSensors.class},
        instrumentedPackages = "com.limelight.nvstream.jni")
public class ControllerMotionBridgeTest {
    private static final long WAIT_MS = 5000;

    private static final class RecordingConnection extends NvConnection {
        boolean ready;
        int arrivals;
        final List<String> motions = Collections.synchronizedList(new ArrayList<>());

        RecordingConnection() {
            super(null, new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
        }

        @Override
        public boolean canSendInput() {
            return true;
        }

        @Override
        public boolean canSendControllerInput() {
            return true;
        }

        @Override
        public int sendControllerArrivalEvent(byte slot, short activeMask, byte type,
                                              int buttons, short capabilities) {
            arrivals++;
            return ready ? 0 : -2;
        }

        @Override
        public void sendControllerInput(short slot, short mask, int buttons, byte leftTrigger,
                                        byte rightTrigger, short leftX, short leftY, short rightX, short rightY) {
        }

        @Override
        public int sendControllerMotionEvent(byte controllerNumber, byte motionType, float x, float y, float z) {
            motions.add(controllerNumber + ":" + motionType + ":" + x + ":" + y + ":" + z);
            return 0;
        }
    }

    private static final class UsbPad extends AbstractController {
        UsbPad(int id, byte padType, short caps) {
            super(id, null, 0x045e, 0x02ea);
            type = padType;
            capabilities = caps;
        }

        @Override public boolean start() { return true; }
        @Override public void stop() { }
        @Override public void rumble(short low, short high) { }
        @Override public void rumbleTriggers(short left, short right) { }
    }

    private static SensorEvent sensorEvent(float x, float y, float z) {
        SensorEvent event = ReflectionHelpers.callConstructor(SensorEvent.class,
                ReflectionHelpers.ClassParameter.from(int.class, 3));
        event.values[0] = x;
        event.values[1] = y;
        event.values[2] = z;
        return event;
    }

    private static void deliver(MotionSensorThreadTest.RecordingSensors shadow,
                                SensorEventListener listener,
                                SensorEvent event) throws Exception {
        Handler sensorHandler = shadow.handlers.get(listener);
        assertNotNull("Expected MotionSensorThread handler for registered listener", sensorHandler);
        CountDownLatch done = new CountDownLatch(1);
        assertTrue(sensorHandler.post(() -> {
            listener.onSensorChanged(event);
            done.countDown();
        }));
        assertTrue(done.await(WAIT_MS, TimeUnit.MILLISECONDS));
    }

    @Test
    public void disableSensorsSkipsGyroAtRestWhileUsbArrivalIsPendingAndSendsAfterArrival() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            RecordingConnection connection = new RecordingConnection();
            connection.ready = false;
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.multiController = true;
            prefs.gamepadMotionSensors = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, prefs);
            UsbPad pad = new UsbPad(42, MoonBridge.LI_CTYPE_PS,
                    (short) (MoonBridge.LI_CCAP_GYRO | MoonBridge.LI_CCAP_ACCEL | MoonBridge.LI_CCAP_RUMBLE));
            try {
                handler.deviceAdded(pad);
                handler.reportControllerState(42, 0, 0f, 0f, 0f, 0f, 0f, 0f);
                assertEquals(1, connection.arrivals);

                Map<Integer, ControllerHandler.UsbDeviceContext> usb =
                        ReflectionHelpers.getField(handler, "usbDeviceContexts");
                ControllerHandler.UsbDeviceContext ctx = usb.get(42);
                assertNotNull(ctx);
                assertTrue(ctx.assignedControllerNumber);
                assertTrue(ctx.arrivalPending);

                // PiP / sensor shutdown must NOT emit gyro-at-rest before arrival succeeds.
                handler.disableSensors();
                assertTrue("PiP/shutdown gyro-at-rest must be skipped while arrivalPending == true",
                        connection.motions.isEmpty());

                // Once arrival succeeds, disableSensors() emits gyro-at-rest normally.
                handler.enableSensors();
                connection.ready = true;
                ShadowSystemClock.advanceBy(1, TimeUnit.SECONDS);
                handler.reportControllerState(42, 0, 0f, 0f, 0f, 0f, 0f, 0f);
                assertFalse(ctx.arrivalPending);
                assertTrue(connection.motions.isEmpty());

                handler.disableSensors();
                assertEquals(1, connection.motions.size());
                assertEquals("0:" + MoonBridge.LI_MOTION_TYPE_GYRO + ":0.0:0.0:0.0",
                        connection.motions.get(0));
            } finally {
                handler.destroy();
            }
        }
    }

    @Test
    public void deviceSensorFallbackSkipsRegistrationAndSamplesWhileUsbArrivalIsPending() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            SensorManager deviceSensors = (SensorManager) activity.get().getSystemService(Context.SENSOR_SERVICE);
            MotionSensorThreadTest.RecordingSensors shadow = Shadow.extract(deviceSensors);
            shadow.addSensor(ShadowSensor.newInstance(Sensor.TYPE_GYROSCOPE));
            shadow.addSensor(ShadowSensor.newInstance(Sensor.TYPE_ACCELEROMETER));

            RecordingConnection connection = new RecordingConnection();
            connection.ready = false;
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.multiController = true;
            prefs.gamepadMotionSensors = true;
            prefs.gamepadMotionSensorsFallbackToDevice = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, prefs);
            // Xbox USB pad without built-in motion triggers device-sensor fallback on player 1.
            UsbPad pad = new UsbPad(42, MoonBridge.LI_CTYPE_XBOX, MoonBridge.LI_CCAP_RUMBLE);
            try {
                handler.deviceAdded(pad);
                handler.reportControllerState(42, 0, 0f, 0f, 0f, 0f, 0f, 0f);
                assertEquals(1, connection.arrivals);

                Map<Integer, ControllerHandler.UsbDeviceContext> usb =
                        ReflectionHelpers.getField(handler, "usbDeviceContexts");
                ControllerHandler.UsbDeviceContext ctx = usb.get(42);
                assertNotNull(ctx);
                assertSame("USB pad should take device-sensor fallback", deviceSensors, ctx.deviceSensors);
                assertTrue(ctx.assignedControllerNumber);
                assertTrue(ctx.arrivalPending);

                // Host motion requests and enableSensors() must NOT register listeners while arrivalPending == true.
                handler.handleSetMotionEventState((short) 0, MoonBridge.LI_MOTION_TYPE_GYRO, (short) 100);
                handler.handleSetMotionEventState((short) 0, MoonBridge.LI_MOTION_TYPE_ACCEL, (short) 100);
                assertNull("Gyro fallback listener must not register while arrivalPending == true", ctx.gyroListener);
                assertNull("Accel fallback listener must not register while arrivalPending == true", ctx.accelListener);

                handler.enableSensors();
                assertNull(ctx.gyroListener);
                assertNull(ctx.accelListener);

                // Shutdown/PiP gyro-at-rest is also suppressed while arrivalPending == true.
                handler.disableSensors();
                assertTrue(connection.motions.isEmpty());

                // Once arrival succeeds, deferred device-sensor fallback listeners register and stream motion.
                handler.enableSensors();
                connection.ready = true;
                ShadowSystemClock.advanceBy(1, TimeUnit.SECONDS);
                handler.reportControllerState(42, 0, 0f, 0f, 0f, 0f, 0f, 0f);
                assertFalse(ctx.arrivalPending);
                assertNotNull("Deferred gyro fallback listener must register after arrival succeeds", ctx.gyroListener);
                assertNotNull("Deferred accel fallback listener must register after arrival succeeds", ctx.accelListener);

                deliver(shadow, ctx.gyroListener, sensorEvent(0.5f, 0.0f, 0.0f));
                assertEquals(1, connection.motions.size());

                // If arrival becomes pending again (e.g., failed resendControllerArrivals) while listeners are
                // already registered, MotionListener.onSensorChanged and disableSensors() must both suppress motion.
                connection.ready = false;
                handler.resendControllerArrivals();
                assertTrue(ctx.arrivalPending);
                assertNotNull(ctx.gyroListener);
                assertNotNull(ctx.accelListener);

                deliver(shadow, ctx.gyroListener, sensorEvent(1.0f, 0.25f, -0.5f));
                deliver(shadow, ctx.accelListener, sensorEvent(0.0f, 9.8f, 0.0f));
                assertEquals("Already-registered fallback listeners must drop samples while arrivalPending == true",
                        1, connection.motions.size());

                handler.disableSensors();
                assertEquals("Gyro-at-rest must be skipped when arrivalPending == true after failed resend",
                        1, connection.motions.size());
            } finally {
                handler.destroy();
            }
        }
    }

    @Test
    public void sharedSlotDeviceSensorListenerSkipsSamplesAndGyroAtRestWhileUsbArrivalIsPending() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            SensorManager deviceSensors = (SensorManager) activity.get().getSystemService(Context.SENSOR_SERVICE);
            MotionSensorThreadTest.RecordingSensors shadow = Shadow.extract(deviceSensors);
            shadow.addSensor(ShadowSensor.newInstance(Sensor.TYPE_GYROSCOPE));
            shadow.addSensor(ShadowSensor.newInstance(Sensor.TYPE_ACCELEROMETER));

            RecordingConnection connection = new RecordingConnection();
            connection.ready = true;
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.multiController = false;
            prefs.onscreenController = true;
            prefs.gamepadMotionSensors = true;
            prefs.gamepadMotionSensorsFallbackToDevice = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, prefs);
            UsbPad pad = new UsbPad(42, MoonBridge.LI_CTYPE_PS,
                    (short) (MoonBridge.LI_CCAP_GYRO | MoonBridge.LI_CCAP_ACCEL | MoonBridge.LI_CCAP_RUMBLE));
            try {
                handler.enableSensors();
                handler.handleSetMotionEventState((short) 0, MoonBridge.LI_MOTION_TYPE_GYRO, (short) 100);
                ControllerMotionBridge.MotionListener onscreenGyro =
                        ReflectionHelpers.getField(handler.motion, "onscreenGyroListener");
                assertNotNull(onscreenGyro);

                // A USB pad joins shared slot 0 and fails arrival (arrivalPending == true).
                connection.ready = false;
                handler.deviceAdded(pad);
                handler.reportControllerState(42, 0, 0f, 0f, 0f, 0f, 0f, 0f);
                Map<Integer, ControllerHandler.UsbDeviceContext> usb =
                        ReflectionHelpers.getField(handler, "usbDeviceContexts");
                assertTrue(usb.get(42).arrivalPending);
                assertTrue(onscreenGyro.closed);
                assertFalse(shadow.hasListener(onscreenGyro));
                assertFalse(handler.motion.forwardingDeviceGyro());

                // Device-sensor samples and gyro-at-rest on slot 0 must not bypass pending USB arrival.
                deliver(shadow, onscreenGyro, sensorEvent(0.75f, -0.25f, 0.5f));
                assertTrue("Shared-slot MotionListener must suppress samples while USB arrivalPending == true",
                        connection.motions.isEmpty());

                handler.disableSensors();
                assertTrue("Shared-slot gyro-at-rest must be suppressed while USB arrivalPending == true",
                        connection.motions.isEmpty());
            } finally {
                handler.destroy();
            }
        }
    }

    private ControllerHandler onscreenHandler(Activity activity) {
        return onscreenHandler(activity, false);
    }

    private ControllerHandler onscreenHandler(Activity activity, boolean separatePlayer) {
        MotionSensorThreadTest.RecordingSensors sensors = Shadow.extract(activity.getSystemService(SensorManager.class));
        sensors.addSensor(ShadowSensor.newInstance(Sensor.TYPE_GYROSCOPE));
        sensors.addSensor(ShadowSensor.newInstance(Sensor.TYPE_ACCELEROMETER));
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.multiController = prefs.onscreenOwnPlayer = separatePlayer;
        prefs.onscreenController = true;
        prefs.sendControllers = true;
        prefs.gamepadMotionSensors = prefs.gamepadMotionSensorsFallbackToDevice = true;
        ControllerHandler handler = new ControllerHandler(activity, new RecordingConnection(), null, prefs);
        handler.handleSetMotionEventState((short) 0, MoonBridge.LI_MOTION_TYPE_GYRO, (short) 100);
        assertTrue(handler.motion.forwardingDeviceGyro());
        return handler;
    }

    private ControllerHandler.InputDeviceContext secondPlayer(ControllerHandler handler, SensorManager sensors) {
        ControllerHandler.InputDeviceContext pad = handler.new InputDeviceContext();
        pad.id = 7;
        pad.sensorManager = sensors;
        pad.hasJoystickAxes = pad.external = true;
        handler.inputDeviceContexts.put(pad.id, pad);
        handler.slots.assignControllerNumberIfNeeded(pad);
        assertTrue(pad.assignedControllerNumber);
        assertEquals(1, pad.controllerNumber);
        return pad;
    }

    private static String gyro(int slot, float x) {
        return slot + ":" + MoonBridge.LI_MOTION_TYPE_GYRO + ":" + x + ":0.0:0.0";
    }

    /** The Control Center opens while the phone itself steers: the turn must not go on in the game. */
    @Test public void openingTheMenuEndsATurnOfThePhone() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ControllerHandler handler = onscreenHandler(activity.get());
            RecordingConnection connection = (RecordingConnection) handler.conn;
            try {
                handler.setInputEnabled(false);
                assertEquals(Collections.singletonList(gyro(0, 0f)), connection.motions);
                handler.setInputEnabled(true);
                assertTrue(handler.motion.forwardingDeviceGyro());
            } finally {
                handler.destroy();
            }
        }
    }

    /** A USB pad's reading that was on its way as the menu opened must not follow the zero that ended the turn. */
    @Test public void aUsbPadsLateReadingDoesNotTurnTheViewAgain() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            RecordingConnection connection = new RecordingConnection();
            connection.ready = true;
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.multiController = prefs.sendControllers = prefs.gamepadMotionSensors = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), connection, null, prefs);
            UsbPad pad = new UsbPad(42, MoonBridge.LI_CTYPE_PS, (short) (MoonBridge.LI_CCAP_GYRO | MoonBridge.LI_CCAP_ACCEL));
            try {
                handler.deviceAdded(pad);
                handler.reportControllerState(42, 0, 0f, 0f, 0f, 0f, 0f, 0f);
                handler.reportControllerMotion(42, MoonBridge.LI_MOTION_TYPE_GYRO, 90f, 0f, 0f);
                assertEquals(Collections.singletonList(gyro(0, 90f)), connection.motions);
                Thread driver = new Thread(() ->
                        handler.reportControllerMotion(42, MoonBridge.LI_MOTION_TYPE_GYRO, 91f, 0f, 0f));
                synchronized (handler.motionSendLock) {
                    driver.start();
                    long until = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(WAIT_MS);
                    while (driver.getState() != Thread.State.BLOCKED && driver.isAlive() && System.nanoTime() < until) {
                        Thread.yield();
                    }
                    handler.setInputEnabled(false);
                }
                driver.join(WAIT_MS);
                assertEquals(gyro(0, 0f), connection.motions.get(connection.motions.size() - 1));
            } finally {
                handler.destroy();
            }
        }
    }

    @Test public void separatePlayerReturnsDeviceSensorsWithoutLosingOnscreenDemand() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ControllerHandler handler = onscreenHandler(activity.get(), true);
            try {
                ControllerMotionBridge.MotionListener old = ReflectionHelpers.getField(handler.motion, "onscreenGyroListener");
                handler.handleSetMotionEventState((short) 0, MoonBridge.LI_MOTION_TYPE_ACCEL, (short) 50);
                ControllerHandler.InputDeviceContext pad = secondPlayer(handler, null);
                assertSame(handler.deviceSensorManager, pad.sensorManager);
                assertTrue(old.closed);
                handler.disableSensors();
                handler.enableSensors();
                assertFalse(handler.motion.forwardingDeviceGyro());
                handler.onInputDeviceRemoved(pad.id);
                assertTrue(handler.motion.forwardingDeviceGyro());
                handler.disableSensors();
                handler.enableSensors();
                assertTrue(handler.motion.forwardingDeviceGyro());
                MotionSensorThreadTest.RecordingSensors device = Shadow.extract(handler.deviceSensorManager);
                assertTrue(device.hasListener(ReflectionHelpers.getField(handler.motion, "onscreenAccelListener")));
                assertTrue(device.hasListener(ReflectionHelpers.getField(handler.motion, "onscreenGyroListener")));
            } finally {
                handler.destroy();
            }
        }
    }

    @Test public void separateUsbPadReturnsPhoneGyroEvenIfArrivalNeverCompletes() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ControllerHandler handler = onscreenHandler(activity.get(), true);
            UsbPad pad = new UsbPad(42, MoonBridge.LI_CTYPE_XBOX, MoonBridge.LI_CCAP_RUMBLE);
            try {
                handler.deviceAdded(pad);
                handler.reportControllerState(42, 0, 0f, 0f, 0f, 0f, 0f, 0f);
                ControllerHandler.UsbDeviceContext second = handler.usbDeviceContexts.get(42);
                assertEquals(1, second.controllerNumber);
                assertTrue(second.arrivalPending);
                assertSame(handler.deviceSensorManager, second.deviceSensors);
                assertFalse(handler.motion.forwardingDeviceGyro());
                handler.deviceRemoved(pad);
                assertTrue(handler.motion.forwardingDeviceGyro());
            } finally {
                handler.destroy();
            }
        }
    }

    @Test public void runtimeFallbackReleasesOnscreenSensorsAndHonorsWithdrawnDemand() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ControllerHandler handler = onscreenHandler(activity.get(), true);
            try {
                SensorManager padSensors = (SensorManager) Shadow.newInstanceOf("android.hardware.SystemSensorManager");
                MotionSensorThreadTest.RecordingSensors physical = Shadow.extract(padSensors);
                physical.addSensor(ShadowSensor.newInstance(Sensor.TYPE_GYROSCOPE));
                ControllerHandler.InputDeviceContext pad = secondPlayer(handler, padSensors);
                handler.handleSetMotionEventState((short) 1, MoonBridge.LI_MOTION_TYPE_GYRO, (short) 100);
                ControllerMotionBridge.MotionListener old = ReflectionHelpers.getField(handler.motion, "onscreenGyroListener");
                assertTrue(physical.hasListener(pad.gyroListener));
                handler.fallBackToDeviceSensors(pad);
                assertTrue(old.closed);
                assertSame(handler.deviceSensorManager, pad.sensorManager);
                MotionSensorThreadTest.RecordingSensors device = Shadow.extract(handler.deviceSensorManager);
                assertTrue(device.hasListener(pad.gyroListener));
                assertFalse(device.hasListener(old));
                handler.handleSetMotionEventState((short) 0, MoonBridge.LI_MOTION_TYPE_GYRO, (short) 0);
                handler.onInputDeviceRemoved(pad.id);
                assertFalse(handler.motion.forwardingDeviceGyro());
            } finally {
                handler.destroy();
            }
        }
    }

    @Test public void physicalGyroTakesOverSlotZeroWithoutClaimingThePhoneGyro() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ControllerHandler handler = onscreenHandler(activity.get());
            try {
                ControllerMotionBridge.MotionListener old = ReflectionHelpers.getField(handler.motion, "onscreenGyroListener");
                SensorManager padSensors = (SensorManager) Shadow.newInstanceOf("android.hardware.SystemSensorManager");
                assertNotSame(handler.deviceSensorManager, padSensors);
                MotionSensorThreadTest.RecordingSensors physical = Shadow.extract(padSensors);
                physical.addSensor(ShadowSensor.newInstance(Sensor.TYPE_GYROSCOPE));
                physical.addSensor(ShadowSensor.newInstance(Sensor.TYPE_ACCELEROMETER));
                ControllerHandler.InputDeviceContext pad = handler.new InputDeviceContext();
                pad.sensorManager = padSensors;
                pad.hasJoystickAxes = pad.external = true;
                handler.inputDeviceContexts.put(7, pad);
                handler.slots.assignControllerNumberIfNeeded(pad);
                assertTrue(pad.assignedControllerNumber);
                assertEquals(0, pad.controllerNumber);
                assertTrue(old.closed);
                assertFalse(handler.motion.forwardingDeviceGyro());
                handler.handleSetMotionEventState((short) 0, MoonBridge.LI_MOTION_TYPE_GYRO, (short) 100);
                handler.handleSetMotionEventState((short) 0, MoonBridge.LI_MOTION_TYPE_ACCEL, (short) 100);
                assertTrue(physical.hasListener(pad.gyroListener));
                assertFalse(handler.motion.forwardingDeviceGyro());
                handler.handleSetMotionEventState((short) 0, MoonBridge.LI_MOTION_TYPE_GYRO, (short) 0);
                assertNull(pad.gyroListener);
                assertTrue(physical.hasListener(pad.accelListener));
                assertFalse(handler.motion.forwardingDeviceGyro());
            } finally {
                handler.destroy();
            }
        }
    }

    /** A physical pad on player one; {@code sensors} are its own, or null for a pad without any. */
    private ControllerHandler.InputDeviceContext playerOne(ControllerHandler handler, SensorManager sensors) {
        ControllerHandler.InputDeviceContext pad = handler.new InputDeviceContext();
        pad.id = 7;
        pad.sensorManager = sensors;
        pad.hasJoystickAxes = pad.external = true;
        handler.inputDeviceContexts.put(pad.id, pad);
        handler.slots.assignControllerNumberIfNeeded(pad);
        assertTrue(pad.assignedControllerNumber);
        assertEquals(0, pad.controllerNumber);
        return pad;
    }

    private static SensorManager sensorsWithMotion() {
        SensorManager sensors = (SensorManager) Shadow.newInstanceOf("android.hardware.SystemSensorManager");
        MotionSensorThreadTest.RecordingSensors physical = Shadow.extract(sensors);
        physical.addSensor(ShadowSensor.newInstance(Sensor.TYPE_GYROSCOPE));
        physical.addSensor(ShadowSensor.newInstance(Sensor.TYPE_ACCELEROMETER));
        return sensors;
    }

    /** What the host sends after the arrival of a pad whose virtual pad uses motion. */
    private static void requestMotion(ControllerHandler handler) {
        handler.handleSetMotionEventState((short) 0, MoonBridge.LI_MOTION_TYPE_ACCEL, (short) 200);
        handler.handleSetMotionEventState((short) 0, MoonBridge.LI_MOTION_TYPE_GYRO, (short) 200);
    }

    private static void assertNoOnscreenListeners(ControllerHandler handler) {
        assertNull(ReflectionHelpers.getField(handler.motion, "onscreenGyroListener"));
        assertNull(ReflectionHelpers.getField(handler.motion, "onscreenAccelListener"));
    }

    private static void assertPhoneSensorsOff(ControllerHandler handler) {
        assertNoOnscreenListeners(handler);
        MotionSensorThreadTest.RecordingSensors device = Shadow.extract(handler.deviceSensorManager);
        for (SensorEventListener listener : device.handlers.keySet()) assertFalse(device.hasListener(listener));
        assertFalse(handler.motion.forwardingDeviceGyro());
    }

    private static void assertPhoneGyroReachesHost(ControllerHandler handler) throws Exception {
        MotionSensorThreadTest.RecordingSensors device = Shadow.extract(handler.deviceSensorManager);
        SensorEventListener gyro = ReflectionHelpers.getField(handler.motion, "onscreenGyroListener");
        SensorEventListener accel = ReflectionHelpers.getField(handler.motion, "onscreenAccelListener");
        assertNotNull(gyro);
        assertNotNull(accel);
        assertTrue(device.hasListener(gyro));
        assertTrue(device.hasListener(accel));
        assertTrue(handler.motion.forwardingDeviceGyro());
        List<String> motions = ((RecordingConnection) handler.conn).motions;
        motions.clear();
        deliver(device, gyro, sensorEvent(0.5f, 0.25f, -0.5f));
        assertEquals(1, motions.size());
        assertTrue(motions.get(0).startsWith("0:" + MoonBridge.LI_MOTION_TYPE_GYRO + ":"));
    }

    @Test public void phoneGyroReturnsAfterPlayerOnePadWithItsOwnGyroLeaves() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ControllerHandler handler = onscreenHandler(activity.get());
            try {
                SensorManager padSensors = (SensorManager) Shadow.newInstanceOf("android.hardware.SystemSensorManager");
                MotionSensorThreadTest.RecordingSensors physical = Shadow.extract(padSensors);
                physical.addSensor(ShadowSensor.newInstance(Sensor.TYPE_GYROSCOPE));
                physical.addSensor(ShadowSensor.newInstance(Sensor.TYPE_ACCELEROMETER));
                ControllerHandler.InputDeviceContext pad = playerOne(handler, padSensors);
                assertPhoneSensorsOff(handler);
                requestMotion(handler);
                assertTrue(physical.hasListener(pad.gyroListener));
                assertPhoneSensorsOff(handler);
                // A menu or focus change must not start the phone's sensors under the pad either.
                handler.disableSensors();
                handler.enableSensors();
                assertPhoneSensorsOff(handler);
                // Gone while the menu is open: nothing starts before the stream is back.
                handler.disableSensors();
                handler.onInputDeviceRemoved(pad.id);
                assertPhoneSensorsOff(handler);
                handler.enableSensors();
                assertPhoneGyroReachesHost(handler);
            } finally {
                handler.destroy();
            }
        }
    }

    @Test public void phoneGyroReturnsAfterPlayerOnePadWithoutGyroLeaves() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ControllerHandler handler = onscreenHandler(activity.get());
            handler.conn.getHostDetails().caps = TestHosts.rubylight();
            try {
                ControllerHandler.InputDeviceContext pad = playerOne(handler, null);
                assertSame(handler.deviceSensorManager, pad.sensorManager);
                assertPhoneSensorsOff(handler);
                requestMotion(handler);
                // The pad borrows the phone's sensors; the on-screen pad must not read them as well.
                ControllerMotionBridge.MotionListener borrowed = pad.gyroListener;
                assertNotNull(borrowed);
                assertNoOnscreenListeners(handler);
                handler.onInputDeviceRemoved(pad.id);
                assertTrue(borrowed.closed);
                assertPhoneGyroReachesHost(handler);
            } finally {
                handler.destroy();
            }
        }
    }

    @Test public void phoneGyroReturnsAfterUsbPlayerOneLeaves() throws Exception {
        for (boolean ownGyro : new boolean[] {true, false}) {
            try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
                ControllerHandler handler = onscreenHandler(activity.get());
                ((RecordingConnection) handler.conn).ready = true;
                UsbPad pad = ownGyro
                        ? new UsbPad(42, MoonBridge.LI_CTYPE_PS, (short) (MoonBridge.LI_CCAP_GYRO | MoonBridge.LI_CCAP_ACCEL))
                        : new UsbPad(42, MoonBridge.LI_CTYPE_XBOX, MoonBridge.LI_CCAP_RUMBLE);
                try {
                    handler.deviceAdded(pad);
                    handler.reportControllerState(42, 0, 0f, 0f, 0f, 0f, 0f, 0f);
                    assertFalse(handler.usbDeviceContexts.get(42).arrivalPending);
                    requestMotion(handler);
                    if (ownGyro) assertPhoneSensorsOff(handler);
                    else assertNoOnscreenListeners(handler);
                    handler.deviceRemoved(pad);
                    assertPhoneGyroReachesHost(handler);
                } finally {
                    handler.destroy();
                }
            }
        }
    }

    // Sunshine and Apollo keep the virtual pad they have when a pad takes player one, and ask for
    // its motion only once.
    @Test public void phoneGyroReturnsOnHostsThatNeverAskAgain() throws Exception {
        for (boolean ownGyro : new boolean[] {true, false}) {
            try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
                ControllerHandler handler = onscreenHandler(activity.get());
                try {
                    requestMotion(handler);
                    SensorManager padSensors = ownGyro ? sensorsWithMotion() : null;
                    ControllerHandler.InputDeviceContext pad = playerOne(handler, padSensors);
                    assertNoOnscreenListeners(handler);
                    // The pad answers what the host asked before it came, from its own sensors or the phone's.
                    MotionSensorThreadTest.RecordingSensors source = Shadow.extract(pad.sensorManager);
                    assertTrue(source.hasListener(pad.gyroListener));
                    assertTrue(source.hasListener(pad.accelListener));
                    assertEquals(!ownGyro, handler.motion.forwardingDeviceGyro());
                    handler.onInputDeviceRemoved(pad.id);
                    assertPhoneGyroReachesHost(handler);
                } finally {
                    handler.destroy();
                }
            }
        }
    }

    // On Rubylight a pad without motion leaves a virtual pad without motion behind. The on-screen pad
    // announces itself again, and the host asks it for motion as at the start.
    @Test public void onscreenPadAnnouncesItselfAgainAfterAPadWithoutMotion() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ControllerHandler handler = onscreenHandler(activity.get());
            RecordingConnection connection = (RecordingConnection) handler.conn;
            connection.getHostDetails().caps = TestHosts.rubylight();
            handler.connectionStarted = true;
            try {
                ControllerHandler.InputDeviceContext pad = playerOne(handler, null);
                int before = connection.arrivals;
                handler.onInputDeviceRemoved(pad.id);
                assertEquals(before + 1, connection.arrivals);
                requestMotion(handler);
                assertPhoneGyroReachesHost(handler);
                // Once: the menu closing announces nothing more.
                handler.disableSensors();
                handler.enableSensors();
                assertEquals(before + 1, connection.arrivals);
            } finally {
                handler.destroy();
            }
        }
    }

    // On Rubylight the pad's arrival replaced the host's virtual pad. When the new one has no motion
    // the host asks for none, and the previous pad's rates must not start sensors nobody reads.
    @Test public void ratesOfTheReplacedHostPadDoNotReturnWhenTheNewOneAsksForNoMotion() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ControllerHandler handler = onscreenHandler(activity.get());
            handler.conn.getHostDetails().caps = TestHosts.rubylight();
            try {
                ControllerHandler.InputDeviceContext pad = playerOne(handler, null);
                handler.onInputDeviceRemoved(pad.id);
                assertPhoneSensorsOff(handler);
                handler.disableSensors();
                handler.enableSensors();
                assertPhoneSensorsOff(handler);
            } finally {
                handler.destroy();
            }
        }
    }

    @Test public void phoneGyroReturnsAfterPlayerOneFellBackToItAndLeaves() throws Exception {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ControllerHandler handler = onscreenHandler(activity.get());
            try {
                SensorManager padSensors = (SensorManager) Shadow.newInstanceOf("android.hardware.SystemSensorManager");
                MotionSensorThreadTest.RecordingSensors physical = Shadow.extract(padSensors);
                physical.addSensor(ShadowSensor.newInstance(Sensor.TYPE_GYROSCOPE));
                ControllerHandler.InputDeviceContext pad = playerOne(handler, padSensors);
                requestMotion(handler);
                handler.fallBackToDeviceSensors(pad);
                assertSame(handler.deviceSensorManager, pad.sensorManager);
                assertNoOnscreenListeners(handler);
                handler.onInputDeviceRemoved(pad.id);
                assertPhoneGyroReachesHost(handler);
            } finally {
                handler.destroy();
            }
        }
    }

    @Test public void zeroDemandAndDestroyCloseOnscreenListenersEvenAfterEligibilityChanges() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ControllerHandler handler = onscreenHandler(activity.get());
            MotionSensorThreadTest.RecordingSensors sensors = Shadow.extract(handler.deviceSensorManager);
            ControllerMotionBridge.MotionListener active;
            try {
                handler.prefConfig.onscreenController = false;
                handler.handleSetMotionEventState((short) 0, MoonBridge.LI_MOTION_TYPE_GYRO, (short) 0);
                assertFalse(handler.motion.forwardingDeviceGyro());
                handler.prefConfig.onscreenController = true;
                handler.disableSensors();
                handler.enableSensors();
                assertFalse(handler.motion.forwardingDeviceGyro());
                handler.handleSetMotionEventState((short) 0, MoonBridge.LI_MOTION_TYPE_GYRO, (short) 100);
                active = ReflectionHelpers.getField(handler.motion, "onscreenGyroListener");
                assertTrue(sensors.hasListener(active));
            } finally {
                handler.destroy();
            }
            assertTrue(active.closed);
            assertFalse(sensors.hasListener(active));
            assertFalse(handler.motion.forwardingDeviceGyro());
        }
    }
}
