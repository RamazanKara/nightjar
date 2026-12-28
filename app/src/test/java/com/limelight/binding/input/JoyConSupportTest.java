/**
 * Unit and Robolectric tests for Nintendo Joy-Con Left+Right pairing state machine, stick axis
 * mapping, Linux BTN_DPAD_* scan-code fallback, motion sensor late-pair handoff, and disconnect
 * fallback/teardown.
 */
package com.limelight.binding.input;

import android.app.Application;
import android.content.Context;
import android.hardware.Sensor;
import android.hardware.SensorManager;
import android.view.KeyEvent;
import android.view.MotionEvent;

import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.shadow.api.Shadow;
import org.robolectric.shadows.ShadowSensor;
import org.robolectric.shadows.ShadowSensorManager;
import org.robolectric.util.ReflectionHelpers;

import java.util.Arrays;
import java.util.Collections;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class JoyConSupportTest {

    @Test
    public void sideIdentificationMatchesOnlyFirstGenJoyCons() {
        assertEquals(JoyConPairing.Side.LEFT,
                JoyConPairing.sideFor(JoyConPairing.NINTENDO_VENDOR_ID, JoyConPairing.JOYCON_LEFT_PRODUCT_ID));
        assertEquals(JoyConPairing.Side.RIGHT,
                JoyConPairing.sideFor(JoyConPairing.NINTENDO_VENDOR_ID, JoyConPairing.JOYCON_RIGHT_PRODUCT_ID));
        // Switch Pro Controller (0x2009) and non-Nintendo controllers must never match.
        assertNull(JoyConPairing.sideFor(JoyConPairing.NINTENDO_VENDOR_ID, 0x2009));
        assertNull(JoyConPairing.sideFor(0x054c, JoyConPairing.JOYCON_LEFT_PRODUCT_ID));
    }

    @Test
    public void effectiveIdentityProductIdReportsPairWhenCombinedAndHalfWhenSolo() {
        assertEquals(JoyConPairing.JOYCON_PAIR_PRODUCT_ID,
                JoyConPairing.effectiveIdentityProductId(
                        JoyConPairing.NINTENDO_VENDOR_ID, JoyConPairing.JOYCON_LEFT_PRODUCT_ID, true));
        assertEquals(JoyConPairing.JOYCON_PAIR_PRODUCT_ID,
                JoyConPairing.effectiveIdentityProductId(
                        JoyConPairing.NINTENDO_VENDOR_ID, JoyConPairing.JOYCON_RIGHT_PRODUCT_ID, true));
        assertEquals(JoyConPairing.JOYCON_LEFT_PRODUCT_ID,
                JoyConPairing.effectiveIdentityProductId(
                        JoyConPairing.NINTENDO_VENDOR_ID, JoyConPairing.JOYCON_LEFT_PRODUCT_ID, false));
        assertEquals(JoyConPairing.JOYCON_RIGHT_PRODUCT_ID,
                JoyConPairing.effectiveIdentityProductId(
                        JoyConPairing.NINTENDO_VENDOR_ID, JoyConPairing.JOYCON_RIGHT_PRODUCT_ID, false));
        // Non-Joy-Con Nintendo and third-party controllers always keep their raw PID.
        assertEquals(0x2009,
                JoyConPairing.effectiveIdentityProductId(JoyConPairing.NINTENDO_VENDOR_ID, 0x2009, true));
        assertEquals(JoyConPairing.JOYCON_LEFT_PRODUCT_ID,
                JoyConPairing.effectiveIdentityProductId(0x054c, JoyConPairing.JOYCON_LEFT_PRODUCT_ID, true));
    }

    @Test
    public void pairingCombinesUnambiguousPairAndTearsDownCleanly() {
        JoyConPairing pairing = new JoyConPairing();
        Map<Integer, JoyConPairing.Side> devices = new HashMap<>();
        devices.put(10, JoyConPairing.Side.LEFT);
        devices.put(20, JoyConPairing.Side.RIGHT);

        pairing.update(devices);
        assertEquals(1, pairing.pairCount());
        assertEquals(Integer.valueOf(20), pairing.partner(10));
        assertEquals(Integer.valueOf(10), pairing.partner(20));

        // Removing one half cleanly unlinks the surviving partner.
        Integer surviving = pairing.remove(10);
        assertEquals(Integer.valueOf(20), surviving);
        assertEquals(0, pairing.pairCount());
        assertNull(pairing.partner(10));
        assertNull(pairing.partner(20));
    }

    @Test
    public void pairingPreservesExistingPairAndRefusesAmbiguousUnpairedHalves() {
        JoyConPairing pairing = new JoyConPairing();
        Map<Integer, JoyConPairing.Side> firstPair = new HashMap<>();
        firstPair.put(1, JoyConPairing.Side.LEFT);
        firstPair.put(2, JoyConPairing.Side.RIGHT);
        pairing.update(firstPair);
        assertEquals(1, pairing.pairCount());

        // Add two extra Left Joy-Cons and one extra Right Joy-Con: ambiguous, so only pair (1,2) stays.
        Map<Integer, JoyConPairing.Side> crowded = new HashMap<>(firstPair);
        crowded.put(3, JoyConPairing.Side.LEFT);
        crowded.put(4, JoyConPairing.Side.LEFT);
        crowded.put(5, JoyConPairing.Side.RIGHT);
        pairing.update(crowded);
        assertEquals(1, pairing.pairCount());
        assertEquals(Integer.valueOf(2), pairing.partner(1));
        assertNull(pairing.partner(3));
        assertNull(pairing.partner(4));
        assertNull(pairing.partner(5));

        // Remove one extra Left so (3, 5) becomes unambiguous and forms a second pair.
        crowded.remove(4);
        pairing.update(crowded);
        assertEquals(2, pairing.pairCount());
        assertEquals(Integer.valueOf(5), pairing.partner(3));
        assertEquals(Integer.valueOf(3), pairing.partner(5));
    }

    @Test
    public void stickAxesPickExpectedVerticalPairs() {
        Set<Integer> leftAxes = new HashSet<>(Arrays.asList(MotionEvent.AXIS_X, MotionEvent.AXIS_Y));
        assertArrayEquals(new int[]{MotionEvent.AXIS_X, MotionEvent.AXIS_Y},
                JoyConMapping.stickAxes(JoyConPairing.Side.LEFT, leftAxes));

        Set<Integer> rightZ = new HashSet<>(Arrays.asList(MotionEvent.AXIS_Z, MotionEvent.AXIS_RZ));
        assertArrayEquals(new int[]{MotionEvent.AXIS_Z, MotionEvent.AXIS_RZ},
                JoyConMapping.stickAxes(JoyConPairing.Side.RIGHT, rightZ));

        Set<Integer> rightRx = new HashSet<>(Arrays.asList(MotionEvent.AXIS_RX, MotionEvent.AXIS_RY));
        assertArrayEquals(new int[]{MotionEvent.AXIS_RX, MotionEvent.AXIS_RY},
                JoyConMapping.stickAxes(JoyConPairing.Side.RIGHT, rightRx));

        Set<Integer> rightFallback = new HashSet<>(Arrays.asList(MotionEvent.AXIS_X, MotionEvent.AXIS_Y));
        assertArrayEquals(new int[]{MotionEvent.AXIS_X, MotionEvent.AXIS_Y},
                JoyConMapping.stickAxes(JoyConPairing.Side.RIGHT, rightFallback));

        assertNull(JoyConMapping.stickAxes(JoyConPairing.Side.LEFT, Collections.singleton(MotionEvent.AXIS_X)));
    }

    @Test
    public void leftDpadScanCodesAndRightVerticalSwapRemapCorrectly() {
        // Left Joy-Con BTN_DPAD_* scan codes remap even when combineEnabled is false.
        assertTrue(JoyConMapping.isLeftDpadScanCode(JoyConMapping.SCAN_BTN_DPAD_UP));
        assertTrue(JoyConMapping.isLeftDpadScanCode(JoyConMapping.SCAN_BTN_DPAD_RIGHT));
        assertFalse(JoyConMapping.isLeftDpadScanCode(0x130));

        assertEquals(KeyEvent.KEYCODE_DPAD_UP,
                JoyConMapping.remapKey(JoyConPairing.Side.LEFT, false, KeyEvent.KEYCODE_UNKNOWN, 0x220));
        assertEquals(KeyEvent.KEYCODE_DPAD_DOWN,
                JoyConMapping.remapKey(JoyConPairing.Side.LEFT, true, KeyEvent.KEYCODE_UNKNOWN, 0x221));
        assertEquals(KeyEvent.KEYCODE_DPAD_LEFT,
                JoyConMapping.remapKey(JoyConPairing.Side.LEFT, true, KeyEvent.KEYCODE_UNKNOWN, 0x222));
        assertEquals(KeyEvent.KEYCODE_DPAD_RIGHT,
                JoyConMapping.remapKey(JoyConPairing.Side.LEFT, true, KeyEvent.KEYCODE_UNKNOWN, 0x223));

        // Right Joy-Con swaps X <-> Y when combined (with scanCode 0 or stock inverted Generic.kl),
        // avoids double-swapping when a fixed/custom keylayout already maps BTN_WEST->X / BTN_NORTH->Y,
        // and keeps raw keys when uncombined.
        assertEquals(KeyEvent.KEYCODE_BUTTON_Y,
                JoyConMapping.remapKey(JoyConPairing.Side.RIGHT, true, KeyEvent.KEYCODE_BUTTON_X, 0));
        assertEquals(KeyEvent.KEYCODE_BUTTON_X,
                JoyConMapping.remapKey(JoyConPairing.Side.RIGHT, true, KeyEvent.KEYCODE_BUTTON_Y, 0));
        assertEquals(KeyEvent.KEYCODE_BUTTON_Y,
                JoyConMapping.remapKey(JoyConPairing.Side.RIGHT, true, KeyEvent.KEYCODE_BUTTON_X, JoyConMapping.SCAN_BTN_NORTH));
        assertEquals(KeyEvent.KEYCODE_BUTTON_X,
                JoyConMapping.remapKey(JoyConPairing.Side.RIGHT, true, KeyEvent.KEYCODE_BUTTON_Y, JoyConMapping.SCAN_BTN_WEST));
        assertEquals(KeyEvent.KEYCODE_BUTTON_X,
                JoyConMapping.remapKey(JoyConPairing.Side.RIGHT, true, KeyEvent.KEYCODE_BUTTON_X, JoyConMapping.SCAN_BTN_WEST));
        assertEquals(KeyEvent.KEYCODE_BUTTON_Y,
                JoyConMapping.remapKey(JoyConPairing.Side.RIGHT, true, KeyEvent.KEYCODE_BUTTON_Y, JoyConMapping.SCAN_BTN_NORTH));
        assertEquals(KeyEvent.KEYCODE_BUTTON_A,
                JoyConMapping.remapKey(JoyConPairing.Side.RIGHT, true, KeyEvent.KEYCODE_BUTTON_A, 0x130));
        assertEquals(KeyEvent.KEYCODE_BUTTON_B,
                JoyConMapping.remapKey(JoyConPairing.Side.RIGHT, true, KeyEvent.KEYCODE_BUTTON_B, 0x131));
        assertEquals(KeyEvent.KEYCODE_BUTTON_X,
                JoyConMapping.remapKey(JoyConPairing.Side.RIGHT, false, KeyEvent.KEYCODE_BUTTON_X, 0));

        // Motion source preference: Right Joy-Con only when combined with an active peer.
        JoyConMapping.DeviceState right = JoyConMapping.DeviceState.create(0x057e, 0x2007, true);
        JoyConMapping.DeviceState left = JoyConMapping.DeviceState.create(0x057e, 0x2006, true);
        assertNotNull(right);
        assertNotNull(left);
        assertTrue(right.preferMotionSource(true));
        assertFalse(right.preferMotionSource(false));
        assertFalse(left.preferMotionSource(true));
    }

    @Test
    public void latePairHandsMotionToRightAndRightDisconnectRestoresLeft() {
        org.robolectric.Shadows.shadowOf(RuntimeEnvironment.getApplication()).declareComponentUnbindable(
                new android.content.ComponentName("com.nvidia.blakepairing", "com.nvidia.blakepairing.AccessoryService"));
        ControllerInputReleaseTest.MenuGame activity = Robolectric.buildActivity(ControllerInputReleaseTest.MenuGame.class).get();

        SensorManager leftSensors = (SensorManager) activity.createConfigurationContext(
                activity.getResources().getConfiguration()).getSystemService(Context.SENSOR_SERVICE);
        SensorManager rightSensors = (SensorManager) activity.createConfigurationContext(
                activity.getResources().getConfiguration()).getSystemService(Context.SENSOR_SERVICE);
        assertNotSame(leftSensors, rightSensors);

        ShadowSensorManager shadowLeft = Shadow.extract(leftSensors);
        ShadowSensorManager shadowRight = Shadow.extract(rightSensors);
        shadowLeft.addSensor(ShadowSensor.newInstance(Sensor.TYPE_GYROSCOPE));
        shadowLeft.addSensor(ShadowSensor.newInstance(Sensor.TYPE_ACCELEROMETER));
        shadowRight.addSensor(ShadowSensor.newInstance(Sensor.TYPE_GYROSCOPE));
        shadowRight.addSensor(ShadowSensor.newInstance(Sensor.TYPE_ACCELEROMETER));

        final java.util.List<String> wireOrder = new java.util.ArrayList<>();
        NvConnection connection = new NvConnection(
                null, new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                new StreamConfiguration.Builder().build(), null, null) {
            @Override
            public void sendControllerInput(short number, short mask, int buttons, byte leftTrigger,
                                            byte rightTrigger, short leftX, short leftY, short rightX, short rightY) {
                wireOrder.add("input:" + buttons);
            }

            @Override
            public int sendControllerArrivalEvent(byte controllerNumber, short activeAddressFlags, byte type,
                                                  int supportedButtonFlags, short capabilities) {
                wireOrder.add("arrival:" + controllerNumber);
                return 0;
            }
        };

        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.gamepadMotionSensors = true;
        ControllerHandler handler = new ControllerHandler(activity, connection, null, prefs);
        try {
            Map<Integer, ControllerHandler.InputDeviceContext> contexts =
                    ReflectionHelpers.getField(handler, "inputDeviceContexts");

            // 1. Left Joy-Con connects alone on slot 0 and starts streaming gyro + accel.
            ControllerHandler.InputDeviceContext left = handler.new InputDeviceContext() {
                @Override
                public void sendControllerArrival() {
                    wireOrder.add("arrival:" + controllerNumber);
                }
            };
            left.id = 101;
            left.name = "Joy-Con (L)";
            left.inputDevice = org.robolectric.shadows.ShadowInputDevice.makeInputDeviceNamed("Joy-Con (L)");
            left.external = true;
            left.controllerNumber = 0;
            left.assignedControllerNumber = true;
            left.reservedControllerNumber = true;
            left.sensorManager = leftSensors;
            left.joyCon = JoyConMapping.DeviceState.create(
                    JoyConPairing.NINTENDO_VENDOR_ID, JoyConPairing.JOYCON_LEFT_PRODUCT_ID, true);
            contexts.put(left.id, left);

            handler.handleSetMotionEventState((short) 0, MoonBridge.LI_MOTION_TYPE_GYRO, (short) 100);
            handler.handleSetMotionEventState((short) 0, MoonBridge.LI_MOTION_TYPE_ACCEL, (short) 100);
            assertNotNull("Left should stream gyro while solo", left.gyroListener);
            assertNotNull("Left should stream accel while solo", left.accelListener);
            assertTrue(shadowLeft.hasListener(left.gyroListener));
            assertTrue(shadowLeft.hasListener(left.accelListener));

            // 2. Right Joy-Con connects later and joins Left's slot.
            ControllerHandler.InputDeviceContext right = handler.new InputDeviceContext();
            right.id = 102;
            right.name = "Joy-Con (R)";
            right.external = true;
            right.sensorManager = rightSensors;
            right.joyCon = JoyConMapping.DeviceState.create(
                    JoyConPairing.NINTENDO_VENDOR_ID, JoyConPairing.JOYCON_RIGHT_PRODUCT_ID, true);
            contexts.put(right.id, right);

            Map<Integer, JoyConPairing.Side> pairMap = new HashMap<>();
            pairMap.put(left.id, JoyConPairing.Side.LEFT);
            pairMap.put(right.id, JoyConPairing.Side.RIGHT);
            handler.joyCon.updatePairingForTests(pairMap);

            assertTrue(handler.slots.assignControllerNumber(right, true, left));
            assertEquals(0, right.controllerNumber);
            assertEquals(100, right.gyroReportRateHz);
            assertEquals(100, right.accelReportRateHz);
            handler.slots.reapplyMotionRates(right.controllerNumber, right.gyroReportRateHz, right.accelReportRateHz);

            assertNull("Left must stop gyro once Right joins", left.gyroListener);
            assertNull("Left must stop accel once Right joins", left.accelListener);
            assertNotNull("Right must take over gyro", right.gyroListener);
            assertNotNull("Right must take over accel", right.accelListener);
            assertTrue(shadowRight.hasListener(right.gyroListener));
            assertTrue(shadowRight.hasListener(right.accelListener));

            // 3. Right Joy-Con disconnects -> Right's listeners are closed/unregistered, arrival is
            // refreshed BEFORE the surviving Left half's live input state is sent, and Left
            // seamlessly resumes motion without a new host request.
            ControllerMotionBridge.MotionListener rightGyro = right.gyroListener;
            ControllerMotionBridge.MotionListener rightAccel = right.accelListener;
            left.inputMap = com.limelight.nvstream.input.ControllerPacket.UP_FLAG;
            wireOrder.clear();
            handler.slots.onInputDeviceRemoved(right.id);
            int arrivalIdx = wireOrder.indexOf("arrival:0");
            int inputIdx = wireOrder.indexOf("input:" + com.limelight.nvstream.input.ControllerPacket.UP_FLAG);
            assertTrue("Expected surviving half arrival before held input: " + wireOrder,
                    arrivalIdx >= 0 && inputIdx > arrivalIdx);
            assertTrue("Removed Right gyro listener must be closed", rightGyro.closed);
            assertTrue("Removed Right accel listener must be closed", rightAccel.closed);
            assertFalse(shadowRight.hasListener(rightGyro));
            assertFalse(shadowRight.hasListener(rightAccel));
            assertNotNull("Surviving Left must resume gyro", left.gyroListener);
            assertNotNull("Surviving Left must resume accel", left.accelListener);
            assertTrue(shadowLeft.hasListener(left.gyroListener));
            assertTrue(shadowLeft.hasListener(left.accelListener));
        } finally {
            handler.destroy();
        }
    }
}
