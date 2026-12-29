/**
 * Verifies ANB-02 hot-path JNI/allocation eliminations across permission caching,
 * button remapping tables, stick normalization, gyro axis
 * transforms, controller combo/key state helpers, touchpad pointer tracking, and
 * cursor visibility/confinement coalescing.
 */
package com.limelight.binding.input;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.hardware.input.InputManager;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;

import com.limelight.binding.input.touch.TrackpadPointer;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarInputJni;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.LocalCursorView;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowInputDevice;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 30, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class InputHotPathEliminationTest {

    private static NvConnection newConnection(ComputerDetails details) {
        NvConnection conn = new NvConnection(
                null,
                new ComputerDetails.AddressTuple("127.0.0.1", 47989),
                47984,
                "1234567890abcdef",
                new StreamConfiguration.Builder().build(),
                null,
                null);
        ReflectionHelpers.setField(conn, "hostDetails", details);
        return conn;
    }

    @Test
    public void nvConnectionCachesPermissionBitsAndInvalidatesOnChange() {
        ComputerDetails details = new ComputerDetails();
        details.pairState = PairingManager.PairState.PAIRED;
        details.permission = 0xffffffffL;
        NvConnection conn = newConnection(details);

        assertTrue(conn.canSendInput());
        Object firstCache = ReflectionHelpers.getField(conn, "permissionCache");
        assertNotNull(firstCache);

        assertTrue(conn.canSendControllerInput());
        assertSame("repeated checks reuse cached permission object",
                firstCache, ReflectionHelpers.getField(conn, "permissionCache"));

        // Mutating permission bits in place invalidates the cached bits.
        details.permission = 1L << 11; // mouse only, no controller
        assertTrue(conn.canSendInput());
        assertFalse(conn.canSendControllerInput());
        Object secondCache = ReflectionHelpers.getField(conn, "permissionCache");
        assertNotSame(firstCache, secondCache);

        // Unpairing refreshes PermissionCache; permission=0 revokes input permission.
        details.pairState = PairingManager.PairState.NOT_PAIRED;
        assertTrue(conn.canSendInput());
        Object thirdCache = ReflectionHelpers.getField(conn, "permissionCache");
        assertNotSame(secondCache, thirdCache);
        details.permission = 0L;
        assertFalse(conn.canSendInput());
        assertNotSame(thirdCache, ReflectionHelpers.getField(conn, "permissionCache"));

        // stop() clears/invalidates cached permissions immediately.
        details.pairState = PairingManager.PairState.PAIRED;
        details.permission = 0xffffffffL;
        assertTrue(conn.canSendInput());
        conn.stop();
        assertFalse(conn.canSendInput());
        assertFalse(conn.canSendControllerInput());
    }

    @Test
    public void mouseButtonsGoOutAtOnceAndKeepTheirOwner() {
        ComputerDetails details = new ComputerDetails();
        details.pairState = PairingManager.PairState.PAIRED;
        details.permission = 0xffffffffL;
        NvConnection conn = newConnection(details);

        MouseButtonOwnership ownership = ReflectionHelpers.getField(conn, "mouseButtonOwnership");
        int[] owners = ReflectionHelpers.getField(ownership, "owners");

        conn.sendMouseMove((short) 4, (short) -2);
        conn.sendMouseButtonDown(MouseButtonPacket.BUTTON_LEFT);
        assertNotEquals("the press is owned when the call returns", 0, owners[MouseButtonPacket.BUTTON_LEFT]);
        conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_LEFT);
        assertEquals(0, owners[MouseButtonPacket.BUTTON_LEFT]);
    }

    @Test
    public void controllerButtonMapFastTablesMatchMappingAndFaceFlip() {
        ControllerButtonMap map = new ControllerButtonMap();
        assertTrue(map.isEmpty());

        // Remap A->B, LB->PADDLE1, Back->Misc and keep D-pad / Start untouched.
        map.put(ControllerButtonMap.BUTTON_A, ControllerButtonMap.BUTTON_B);
        map.put(ControllerButtonMap.BUTTON_L1, ControllerButtonMap.TARGET_PADDLE1);
        map.put(ControllerButtonMap.BUTTON_SELECT, ControllerButtonMap.TARGET_MISC);

        assertEquals(ControllerButtonMap.BUTTON_B, map.map(ControllerButtonMap.BUTTON_A));
        assertEquals(ControllerButtonMap.TARGET_PADDLE1, map.map(ControllerButtonMap.BUTTON_L1));
        assertEquals(ControllerButtonMap.TARGET_MISC, map.map(ControllerButtonMap.BUTTON_SELECT));
        assertEquals(ControllerButtonMap.UNMAPPED, map.map(ControllerButtonMap.BUTTON_START));

        int inputFlags = ControllerPacket.A_FLAG
                | ControllerPacket.X_FLAG
                | ControllerPacket.LB_FLAG
                | ControllerPacket.BACK_FLAG
                | ControllerPacket.UP_FLAG
                | ControllerPacket.PLAY_FLAG;
        int expectedNormal = ControllerPacket.B_FLAG
                | ControllerPacket.X_FLAG
                | ControllerPacket.PADDLE1_FLAG
                | ControllerPacket.MISC_FLAG
                | ControllerPacket.UP_FLAG
                | ControllerPacket.PLAY_FLAG;
        assertEquals(expectedNormal, map.mapButtonFlags(inputFlags, false));

        // Explicit user mapping stays B_FLAG even with flipFaceButtons=true, while unmapped X_FLAG flips to Y_FLAG.
        int expectedFlipped = ControllerPacket.B_FLAG
                | ControllerPacket.Y_FLAG
                | ControllerPacket.PADDLE1_FLAG
                | ControllerPacket.MISC_FLAG
                | ControllerPacket.UP_FLAG
                | ControllerPacket.PLAY_FLAG;
        assertEquals(expectedFlipped, map.mapButtonFlags(inputFlags, true));

        map.remove(ControllerButtonMap.BUTTON_A);
        map.remove(ControllerButtonMap.BUTTON_L1);
        map.remove(ControllerButtonMap.BUTTON_SELECT);
        assertTrue(map.isEmpty());
        assertEquals(inputFlags, map.mapButtonFlags(inputFlags, false));
        int flippedDefault = ControllerPacket.B_FLAG
                | ControllerPacket.Y_FLAG
                | ControllerPacket.LB_FLAG
                | ControllerPacket.BACK_FLAG
                | ControllerPacket.UP_FLAG
                | ControllerPacket.PLAY_FLAG;
        assertEquals(flippedDefault, map.mapButtonFlags(inputFlags, true));
    }

    @Test
    public void stickMathNormalizeUsbAxesMatchesRustJniBitForBit() {
        int[] rustOut = new int[6];
        int[] javaOut = new int[6];
        float[][] samples = new float[][] {
                {0f, 0f, 0f, 0f, 0f, 0f, 0.1f, 0.1f, 0f, 0.05f},
                {0.05f, 0.05f, 0.5f, -0.5f, 0.02f, 0.8f, 0.15f, 0.1f, 0f, 0.05f},
                {0.2f, -0.3f, 0.98f, 0.98f, 1f, 0.5f, -0.25f, 0.1f, 0.05f, 0.1f},
                {1.5f, -2.0f, Float.NaN, 0.4f, Float.NaN, 1.2f, 0.1f, 0.1f, 0.1f, 0.0f},
        };
        for (float[] s : samples) {
            NightjarInputJni.normalizeUsbAxes(
                    s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7], s[8], s[9], rustOut);
            StickMath.normalizeUsbAxes(
                    s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7], s[8], s[9], javaOut);
            assertArrayEquals(rustOut, javaOut);
        }
    }

    @Test
    public void stickMathNormalizeAxisSetPreservesDigitalKeysWhileOtherAxesMove() {
        int[] out = new int[8];
        StickMath.normalizeAxisSet(
                0.5f, 0f, 0f, 0f, 0f, 0.5f, 1f, 0f,
                true, true, true, true, 0f, 0f, 0f, 0f,
                false, false, false, false, false,
                ControllerPacket.UP_FLAG, (byte) 255, (byte) 0, out);
        assertEquals(ControllerPacket.UP_FLAG | ControllerPacket.RIGHT_FLAG, out[0]);
        assertEquals(255, out[1]);
        assertEquals(127, out[2]);
        assertEquals(2 | 4, out[7]);

        StickMath.normalizeAxisSet(
                0f, 0f, 0f, 0f, 0f, 0f, 0f, 0f,
                true, true, true, true, 0f, 0f, 0f, 0f,
                false, false, true, true, false,
                out[0], (byte) out[1], (byte) out[2], out);
        assertEquals(ControllerPacket.UP_FLAG, out[0]);
        assertEquals(255, out[1]);
        assertEquals(0, out[2]);
    }

    @Test
    public void stickMathNormalizeAxisSetHandlesIdleNegativeAndHatFlags() {
        int[] out = new int[8];

        // Idle triggers on triggersIdleNegative should stay 0 when unused.
        StickMath.normalizeAxisSet(
                0.5f, -0.5f, 0f, 0f,
                0f, 0f, -0.8f, 0.8f,
                true, true, true, true,
                0.1f, 0.1f, 0f, 0.05f,
                true, false, false, false, false,
                ControllerPacket.A_FLAG | ControllerPacket.RIGHT_FLAG, (byte) 0, (byte) 0, out);
        assertEquals(ControllerPacket.A_FLAG | ControllerPacket.LEFT_FLAG | ControllerPacket.DOWN_FLAG, out[0]);
        assertEquals(0, out[1]);
        assertEquals(0, out[2]);
        assertTrue(out[3] > 0);
        assertTrue(out[4] > 0); // negated Y
        assertEquals(4 | 8, out[7]); // hatXUsed | hatYUsed

        // Trigger becomes used when non-zero; triggersIdleNegative maps [-1..1] -> [0..1].
        StickMath.normalizeAxisSet(
                0f, 0f, 0f, 0f,
                0.5f, -1f, 0f, 0f,
                false, false, true, false,
                0.1f, 0.1f, 0f, 0.05f,
                true, false, false, false, false,
                0, (byte) 0, (byte) 0, out);
        assertEquals(191, out[1]); // (0.5 + 1) / 2 * 255 = 191
        assertEquals(0, out[2]);   // (-1 + 1) / 2 = 0
        assertEquals(1 | 2, out[7]);
    }

    @Test
    public void gyroAxisTransformerPermutesSignsAndSensitivitiesWithoutJni() {
        GyroAxisTransformer identity = GyroAxisTransformer.identity();
        assertTrue(identity.isIdentity());
        float[] buf = new float[3];
        identity.transform(1.5f, -2.5f, 3.5f, buf);
        assertArrayEquals(new float[] {1.5f, -2.5f, 3.5f}, buf, 1e-6f);

        GyroAxisTransformer scaled = new GyroAxisTransformer(0, 1, 2, 1, 1, 1, 2.0f, 0.5f);
        assertFalse(scaled.isIdentity());
        scaled.transform(4.0f, -3.0f, 2.0f, buf);
        assertArrayEquals(new float[] {2.0f, -6.0f, 2.0f}, buf, 1e-6f);

        GyroAxisTransformer permuted = new GyroAxisTransformer(2, 0, 1, -1, 1, -1, 1.5f, 2.0f);
        permuted.transform(1.0f, 2.0f, 3.0f, buf);
        assertArrayEquals(new float[] {-6.0f, 1.5f, -2.0f}, buf, 1e-6f);
    }

    @Test
    public void controllerHandlerPureJavaHelpersMatchExpectedSemantics() {
        // tapHoldRemainingMs
        assertEquals(25L, ControllerHandler.tapHoldRemainingMs(1000L, 1000L));
        assertEquals(10L, ControllerHandler.tapHoldRemainingMs(1000L, 1015L));
        assertEquals(0L, ControllerHandler.tapHoldRemainingMs(1000L, 1025L));
        assertEquals(-5L, ControllerHandler.tapHoldRemainingMs(1000L, 1030L));
        assertEquals(25L - Long.MAX_VALUE, ControllerHandler.tapHoldRemainingMs(Long.MIN_VALUE, Long.MAX_VALUE));
        assertEquals(Long.MIN_VALUE, ControllerHandler.saturatingSub(Long.MIN_VALUE, 1L));
        assertEquals(Long.MAX_VALUE, ControllerHandler.saturatingSub(Long.MAX_VALUE, -1L));

        // startLongPressTogglesMouse (> 750 ms strictly)
        assertFalse(ControllerHandler.startLongPressTogglesMouse(100L, 850L, true));
        assertTrue(ControllerHandler.startLongPressTogglesMouse(100L, 851L, true));
        assertFalse(ControllerHandler.startLongPressTogglesMouse(100L, 900L, false));

        // isHandledGamepadKey
        assertTrue(ControllerHandler.isHandledGamepadKey(KeyEvent.KEYCODE_BUTTON_A, 0, false));
        assertTrue(ControllerHandler.isHandledGamepadKey(ControllerButtonMap.TARGET_PADDLE2, 0, false));
        assertFalse(ControllerHandler.isHandledGamepadKey(KeyEvent.KEYCODE_UNKNOWN, 0x2c4, false));
        assertTrue(ControllerHandler.isHandledGamepadKey(KeyEvent.KEYCODE_UNKNOWN, 0x2c4, true));
        assertFalse(ControllerHandler.isHandledGamepadKey(KeyEvent.KEYCODE_SPACE, 0, true));

        // flipFaceButtonKeyCode
        assertEquals(KeyEvent.KEYCODE_BUTTON_B, ControllerHandler.flipFaceButtonKeyCode(KeyEvent.KEYCODE_BUTTON_A));
        assertEquals(KeyEvent.KEYCODE_BUTTON_A, ControllerHandler.flipFaceButtonKeyCode(KeyEvent.KEYCODE_BUTTON_B));
        assertEquals(KeyEvent.KEYCODE_BUTTON_Y, ControllerHandler.flipFaceButtonKeyCode(KeyEvent.KEYCODE_BUTTON_X));
        assertEquals(KeyEvent.KEYCODE_BUTTON_X, ControllerHandler.flipFaceButtonKeyCode(KeyEvent.KEYCODE_BUTTON_Y));
        assertEquals(KeyEvent.KEYCODE_BUTTON_L1, ControllerHandler.flipFaceButtonKeyCode(KeyEvent.KEYCODE_BUTTON_L1));

        // menu/release helpers
        assertFalse(ControllerHandler.shouldArmMenuComboWith(0, 0));
        assertTrue(ControllerHandler.shouldArmMenuComboWith(0x10, 0x10));
        assertFalse(ControllerHandler.shouldArmMenuComboWith(0x12, 0x10));
        assertTrue(ControllerHandler.shouldOpenMenuOnRelease(true, 0, true));
        assertFalse(ControllerHandler.shouldOpenMenuOnRelease(true, 1, true));
        assertFalse(ControllerHandler.shouldOpenMenuOnRelease(true, 0, false));
    }

    private static InputDevice makeTouchpadDevice(int id, String name) {
        InputDevice device = ShadowInputDevice.makeInputDeviceNamed(name);
        ReflectionHelpers.setField(device, "mVendorId", 0x054c);
        ReflectionHelpers.setField(device, "mProductId", 0x0ce6);
        ReflectionHelpers.setField(device, "mId", id);
        ReflectionHelpers.setField(device, "mDescriptor", "touchpad-" + id);
        ReflectionHelpers.setField(device, "mIsExternal", true);
        ReflectionHelpers.setField(device, "mSources",
                InputDevice.SOURCE_TOUCHPAD | InputDevice.SOURCE_GAMEPAD | InputDevice.SOURCE_JOYSTICK);
        ReflectionHelpers.setField(device, "mMotionRanges", new ArrayList<InputDevice.MotionRange>());
        for (int axis : new int[] {MotionEvent.AXIS_X, MotionEvent.AXIS_Y}) {
            ReflectionHelpers.callInstanceMethod(device, "addMotionRange",
                    ReflectionHelpers.ClassParameter.from(int.class, axis),
                    ReflectionHelpers.ClassParameter.from(int.class, InputDevice.SOURCE_TOUCHPAD),
                    ReflectionHelpers.ClassParameter.from(float.class, 0f),
                    ReflectionHelpers.ClassParameter.from(float.class, 1000f),
                    ReflectionHelpers.ClassParameter.from(float.class, 0f),
                    ReflectionHelpers.ClassParameter.from(float.class, 0f),
                    ReflectionHelpers.ClassParameter.from(float.class, 0f));
        }
        return device;
    }

    private static MotionEvent makeTouchEvent(InputDevice device, int action, float x, float y) {
        MotionEvent.PointerProperties[] props = {new MotionEvent.PointerProperties()};
        props[0].id = 0;
        props[0].toolType = MotionEvent.TOOL_TYPE_FINGER;
        MotionEvent.PointerCoords[] coords = {new MotionEvent.PointerCoords()};
        coords[0].x = x;
        coords[0].y = y;
        coords[0].pressure = action == MotionEvent.ACTION_UP ? 0f : 1f;
        MotionEvent event = MotionEvent.obtain(1000, 1010, action, 1, props, coords, 0, 0, 1f, 1f,
                device.getId(), 0, InputDevice.SOURCE_TOUCHPAD, 0);
        Shadows.shadowOf(event).setDevice(device);
        return event;
    }

    @Test
    public void controllerGamepadRouterTouchCancelCleansDeviceEntriesWithoutAffectingOthers() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            InputDevice pad1 = makeTouchpadDevice(31, "Pad 1");
            InputDevice pad2 = makeTouchpadDevice(32, "Pad 2");
            InputManager inputManager = (InputManager) activity.get().getSystemService(Context.INPUT_SERVICE);
            Shadows.shadowOf(inputManager).addInputDevice(pad1);
            Shadows.shadowOf(inputManager).addInputDevice(pad2);

            ComputerDetails details = new ComputerDetails();
            details.pairState = PairingManager.PairState.PAIRED;
            details.permission = 0xffffffffL;
            NvConnection conn = newConnection(details);

            ControllerHandler handler = new ControllerHandler(activity.get(), conn, null, new PreferenceConfiguration());
            try {
                handler.inputDeviceContexts.put(31, handler.createInputDeviceContextForDevice(pad1));
                handler.inputDeviceContexts.put(32, handler.createInputDeviceContextForDevice(pad2));

                ControllerGamepadRouter router = handler.gamepad;
                assertTrue(handler.tryHandleTouchpadEvent(makeTouchEvent(pad1, MotionEvent.ACTION_DOWN, 200f, 300f)));
                assertTrue(handler.tryHandleTouchpadEvent(makeTouchEvent(pad2, MotionEvent.ACTION_DOWN, 400f, 500f)));
                assertEquals(2, (int) ReflectionHelpers.getField(router, "touchCount"));

                // Cancel pad 1 removes pad 1's tracked touch pointer while keeping pad 2's entry intact.
                assertTrue(handler.tryHandleTouchpadEvent(makeTouchEvent(pad1, MotionEvent.ACTION_CANCEL, 0f, 0f)));
                assertEquals(1, (int) ReflectionHelpers.getField(router, "touchCount"));
                long[] keys = ReflectionHelpers.getField(router, "touchKeys");
                assertEquals(32, (int) (keys[0] >> 32));

                // Releasing pad 2 clears the last remaining tracked touch pointer cleanly.
                assertTrue(handler.tryHandleTouchpadEvent(makeTouchEvent(pad2, MotionEvent.ACTION_UP, 0f, 0f)));
                assertEquals(0, (int) ReflectionHelpers.getField(router, "touchCount"));
            } finally {
                handler.destroy();
            }
        }
    }

    @Test
    public void trackpadPointerCoalescesVisibilityAndConfinement() {
        Context context = RuntimeEnvironment.getApplication();
        ComputerDetails details = new ComputerDetails();
        details.pairState = PairingManager.PairState.PAIRED;
        details.permission = 0xffffffffL;
        NvConnection conn = newConnection(details);

        View streamView = new View(context);
        streamView.layout(0, 0, 1920, 1080);
        int[] visibilityCalls = {0};
        LocalCursorView cursorView = new LocalCursorView(context) {
            @Override
            public void setVisibility(int visibility) {
                visibilityCalls[0]++;
                super.setVisibility(visibility);
            }
        };
        TrackpadPointer pointer = new TrackpadPointer(conn, streamView, cursorView, false, null, null);
        pointer.setReferenceSize(1920, 1080);

        // Repeated calls with identical visibility must NOT call View.setVisibility again.
        pointer.setLocalCursor(true);
        int afterEnable = visibilityCalls[0];
        assertTrue(afterEnable > 0);
        pointer.setCursorShown(true);
        pointer.setCursorShown(true);
        assertEquals(afterEnable, visibilityCalls[0]);

        pointer.setCursorShown(false);
        int afterHide = visibilityCalls[0];
        assertEquals(afterEnable + 1, afterHide);
        pointer.setCursorShown(false);
        assertEquals(afterHide, visibilityCalls[0]);

        AutomaticMouse mouse = new AutomaticMouse(1920, 1080);
        try {
            pointer.setAutomaticMouse(mouse, null);
            pointer.onCursorState(AutomaticMouse.VISIBLE, 1000, 1000, 0, 0, 0, 0);
            assertFalse((boolean) ReflectionHelpers.getField(pointer, "hostHasConfinement"));

            pointer.onCursorState(AutomaticMouse.VISIBLE | AutomaticMouse.CLIPPED,
                    1000, 1000, 100, 100, 50000, 50000);
            assertTrue((boolean) ReflectionHelpers.getField(pointer, "hostHasConfinement"));

            pointer.onCursorState(AutomaticMouse.VISIBLE, 1000, 1000, 0, 0, 0, 0);
            assertFalse((boolean) ReflectionHelpers.getField(pointer, "hostHasConfinement"));
        } finally {
            pointer.setAutomaticMouse(null, null);
            mouse.close();
        }
    }

    @Test
    public void dropsMotionAndTouchpadForMatchesNativePolicyAcrossAllConnectAsValues() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ComputerDetails details = new ComputerDetails();
            details.pairState = PairingManager.PairState.PAIRED;
            details.permission = 0xffffffffL;
            NvConnection conn = newConnection(details);

            PreferenceConfiguration prefs = new PreferenceConfiguration();
            ControllerHandler handler = new ControllerHandler(activity.get(), conn, null, prefs);
            ControllerButtonMap map = new ControllerButtonMap();
            try {
                for (byte connectAs : ControllerButtonMap.CONNECT_AS_CHOICES) {
                    map.setConnectAs(connectAs);
                    assertEquals("connectAs=" + connectAs,
                            NightjarInputJni.dropsMotionAndTouchpad(connectAs),
                            handler.dropsMotionAndTouchpadFor(map));
                }
                for (int b = -128; b <= 127; b++) {
                    byte connectAs = (byte) b;
                    boolean expected = NightjarInputJni.dropsMotionAndTouchpad(connectAs);
                    assertEquals("raw byte=" + b,
                            expected,
                            handler.effectiveConnectAs(null) != MoonBridge.LI_CTYPE_UNKNOWN
                                    ? handler.dropsMotionAndTouchpadFor(null)
                                    : (connectAs == MoonBridge.LI_CTYPE_XBOX));
                }
            } finally {
                handler.destroy();
            }

            // Session-wide emulated controller override ("xbox") overrides per-controller Automatic.
            PreferenceConfiguration xboxPrefs = new PreferenceConfiguration();
            xboxPrefs.emulatedController = "xbox";
            ControllerHandler xboxHandler = new ControllerHandler(activity.get(), conn, null, xboxPrefs);
            try {
                ControllerButtonMap psMap = new ControllerButtonMap();
                psMap.setConnectAs(ControllerButtonMap.CONNECT_AS_PLAYSTATION);
                assertTrue(xboxHandler.dropsMotionAndTouchpadFor(psMap));
                assertTrue(xboxHandler.dropsMotionAndTouchpadFor(null));
            } finally {
                xboxHandler.destroy();
            }
        }
    }

    @Test
    public void desktopMotionReusesBothAxesAcrossZoomAndOrientationChanges() {
        float[] scale = new float[2];
        for (int i = 0; i < 1000; i++) {
            boolean portrait = (i & 1) != 0;
            boolean isotropic = (i & 2) != 0;
            float speed = (i & 4) == 0 ? 1f : .5f;
            assertSame(scale, com.limelight.binding.input.touch.RelativeTouchContext.motionScale(
                    1920, 1080, portrait ? 500 : 1000, portrait ? 1000 : 500, speed, isotropic, scale));
            assertEquals(1.92f * speed, scale[0], 1e-6f);
            assertEquals((portrait || isotropic ? 1.92f : 2.16f) * speed, scale[1], 1e-6f);
        }
    }

    @Test
    public void relativeTouchContextAppliesMotionScaleInTouchDownWithoutDuplicateCompute() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            ComputerDetails details = new ComputerDetails();
            details.pairState = PairingManager.PairState.PAIRED;
            details.permission = 0xffffffffL;
            NvConnection conn = newConnection(details);

            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.trackpadSpeed = 120;
            View view = new View(activity.get());
            view.layout(0, 0, 1000, 500);
            TrackpadPointer pointer = new TrackpadPointer(conn, view, null, false, null, null);
            pointer.setReferenceSize(1920, 1080);

            com.limelight.binding.input.touch.RelativeTouchContext ctx =
                    new com.limelight.binding.input.touch.RelativeTouchContext(
                            conn, 0, 1920, 1080, view, prefs, pointer);
            float[] scaleBuf = ReflectionHelpers.getField(ctx, "scaleBuf");
            assertNotNull(scaleBuf);

            assertTrue(ctx.touchDownEvent(100, 100, 1000L, true));
            float[] expected = com.limelight.binding.input.touch.RelativeTouchContext.motionScale(
                    1920, 1080, 1000, 500, 1.2f, false);
            assertEquals(expected[0], (float) ReflectionHelpers.getField(ctx, "xFactor"), 1e-6f);
            assertEquals(expected[1], (float) ReflectionHelpers.getField(ctx, "yFactor"), 1e-6f);
            assertEquals(expected[0], scaleBuf[0], 1e-6f);
            assertEquals(expected[1], scaleBuf[1], 1e-6f);

            // Second touch-down reuses the same scaleBuf instance with isotropic scale.
            ctx.setIsotropic(true);
            assertTrue(ctx.touchDownEvent(200, 150, 2000L, true));
            assertSame(scaleBuf, ReflectionHelpers.getField(ctx, "scaleBuf"));
            float[] expectedIso = com.limelight.binding.input.touch.RelativeTouchContext.motionScale(
                    1920, 1080, 1000, 500, 1.2f, true);
            assertEquals(expectedIso[0], (float) ReflectionHelpers.getField(ctx, "xFactor"), 1e-6f);
            assertEquals(expectedIso[1], (float) ReflectionHelpers.getField(ctx, "yFactor"), 1e-6f);
        }
    }
}
