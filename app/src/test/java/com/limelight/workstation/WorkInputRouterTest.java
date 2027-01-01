/** Offline tests for surface-scoped stylus, pointer, touch and hardware keyboard routing. */
package com.limelight.workstation;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.graphics.Rect;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowInputDevice;
import org.robolectric.util.ReflectionHelpers;

import java.util.concurrent.atomic.AtomicInteger;

/** Verifies coordinate mapping, letterbox rejection, HID encoding and input release. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class WorkInputRouterTest {
    private final WorkTestBridge bridge = new WorkTestBridge();

    private static MotionEvent event(int action, int toolType, int source, float x, float y,
                                     float pressure, float tilt, float orientation,
                                     int buttonState) {
        MotionEvent.PointerProperties[] properties = new MotionEvent.PointerProperties[1];
        properties[0] = new MotionEvent.PointerProperties();
        properties[0].id = 0;
        properties[0].toolType = toolType;
        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[1];
        coords[0] = new MotionEvent.PointerCoords();
        coords[0].x = x;
        coords[0].y = y;
        coords[0].pressure = pressure;
        coords[0].size = 1f;
        coords[0].setAxisValue(MotionEvent.AXIS_TILT, tilt);
        coords[0].setAxisValue(MotionEvent.AXIS_ORIENTATION, orientation);
        return MotionEvent.obtain(100, 200, action, 1, properties, coords, 0, buttonState,
                1f, 1f, 0, 0, source, 0);
    }

    private static KeyEvent key(int action, int keyCode, int metaState) {
        return new KeyEvent(100, 200, action, keyCode, 0, metaState);
    }

    private static MotionEvent scrollEvent(int action, float x, float y, float vscroll) {
        MotionEvent.PointerProperties[] properties = new MotionEvent.PointerProperties[1];
        properties[0] = new MotionEvent.PointerProperties();
        properties[0].id = 0;
        properties[0].toolType = MotionEvent.TOOL_TYPE_MOUSE;
        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[1];
        coords[0] = new MotionEvent.PointerCoords();
        coords[0].x = x;
        coords[0].y = y;
        coords[0].size = 1f;
        coords[0].setAxisValue(MotionEvent.AXIS_VSCROLL, vscroll);
        return MotionEvent.obtain(100, 200, action, 1, properties, coords, 0, 0,
                1f, 1f, 0, 0, InputDevice.SOURCE_MOUSE, 0);
    }

    @Test
    public void letterboxMappingRejectsMarginsAndScalesIntoSurfaceCoordinates() {
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        router.setSurface(7, 1600, 800);
        router.setLetterbox(1000, 500, 800, 400);
        assertTrue(router.hasViewport());

        float[] point = new float[2];
        assertTrue(router.mapPoint(100f, 50f, point));
        assertEquals(0f, point[0], 0.01f);
        assertEquals(0f, point[1], 0.01f);

        assertTrue(router.mapPoint(500f, 250f, point));
        assertEquals(800f, point[0], 0.01f);
        assertEquals(400f, point[1], 0.01f);

        assertTrue(router.mapPoint(899f, 449f, point));
        assertEquals(1598f, point[0], 0.01f);
        assertEquals(798f, point[1], 0.01f);

        assertFalse("Left pillarbox bar", router.mapPoint(99f, 100f, point));
        assertFalse("Right pillarbox bar", router.mapPoint(900f, 100f, point));
        assertFalse("Top letterbox bar", router.mapPoint(500f, 49f, point));
        assertFalse("Bottom letterbox bar", router.mapPoint(500f, 450f, point));
    }

    @Test
    public void contentRectCanBeSetDirectlyAndCleared() {
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        router.setSurface(3, 100, 100);
        router.setContentRect(new Rect(10, 20, 110, 120));
        float[] point = new float[2];
        assertTrue(router.mapPoint(10f, 20f, point));
        assertEquals(0f, point[0], 0.01f);
        assertEquals(0f, point[1], 0.01f);
        router.clearViewport();
        assertFalse(router.hasViewport());
        assertFalse(router.mapPoint(50f, 50f, point));
    }

    private static MotionEvent twoFingers(int action, int classification, float x, float y) {
        MotionEvent.PointerProperties[] properties = {new MotionEvent.PointerProperties()};
        properties[0].toolType = MotionEvent.TOOL_TYPE_FINGER;
        MotionEvent.PointerCoords[] coords = {new MotionEvent.PointerCoords()};
        coords[0].x = x;
        coords[0].y = y;
        coords[0].pressure = 1f;
        return MotionEvent.obtain(100, 200, action, 1, properties, coords, 0, 0,
                1f, 1f, 0, 0, InputDevice.SOURCE_MOUSE, 0, 0, classification);
    }

    /** From Android 14 on: before, Android itself made a wheel of it. */
    @Test
    @Config(sdk = 36)
    public void twoFingersOnATouchpadScrollAndPressNothing() {
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        router.setSurface(9, 1000, 500);
        router.setContentRect(new Rect(0, 0, 1000, 500));
        router.setNotchPixels(100f);
        int swipe = MotionEvent.CLASSIFICATION_TWO_FINGER_SWIPE;
        int down = MotionEvent.ACTION_DOWN;
        int move = MotionEvent.ACTION_MOVE;
        int up = MotionEvent.ACTION_UP;
        // Each: action, kind, x, y, and what the wheel turned by in it, to the right and up.
        int[][] steps = {
                {down, swipe, 500, 400, 0, 0},
                {move, swipe, 500, 450, 0, 60},
                {move, swipe, 500, 350, 0, -120},
                {move, swipe, 400, 350, 120, 0},
                // Its place runs out of the picture, the pointer doesn't.
                {move, swipe, 400, 750, 0, 480},
                {up, swipe, 400, 750, 0, 0},
                // The next one doesn't go on from there.
                {down, swipe, 600, 100, 0, 0},
                {move, swipe, 600, 125, 0, 30},
                {up, swipe, 600, 125, 0, 0},
                {down, MotionEvent.CLASSIFICATION_PINCH, 600, 100, 0, 0},
                {move, MotionEvent.CLASSIFICATION_PINCH, 700, 200, 0, 0},
                {up, MotionEvent.CLASSIFICATION_PINCH, 700, 200, 0, 0},
                // Beside the picture.
                {down, swipe, -20, 100, 0, 0},
                {move, swipe, 20, 200, 0, 0},
                {up, swipe, 20, 200, 0, 0},
        };
        for (int i = 0; i < steps.length; i++) {
            int[] step = steps[i];
            int before = bridge.wheels.size();
            MotionEvent event = twoFingers(step[0], step[1], step[2], step[3]);
            assertEquals(step[1], event.getClassification());
            assertTrue(router.handlePointerMotion(event));
            event.recycle();
            boolean turned = step[4] != 0 || step[5] != 0;
            assertEquals("step " + i, before + (turned ? 1 : 0), bridge.wheels.size());
            if (turned) {
                int[] sent = bridge.wheels.get(before);
                assertEquals("step " + i, i < 6 ? 500 : 600, sent[1]);
                assertEquals("step " + i, i < 6 ? 400 : 100, sent[2]);
                assertEquals("step " + i, step[4], sent[3]);
                assertEquals("step " + i, step[5], sent[4]);
            }
        }
        assertTrue("no button goes down", bridge.pointers.isEmpty());

        // One finger that presses and drags still does.
        MotionEvent press = twoFingers(down, MotionEvent.CLASSIFICATION_NONE, 300, 200);
        router.handlePointerMotion(press);
        press.recycle();
        assertEquals(1, bridge.pointers.size());
    }

    @Test
    public void stylusCarriesPenPressureTiltBarrelEraserAndReleasesOnHoverExit() {
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        router.setSurface(11, 1000, 1000);
        router.setLetterbox(1000, 500, 1000, 400);

        // Down in the top letterbox is rejected and leaves no active stroke.
        MotionEvent marginDown = event(MotionEvent.ACTION_DOWN, MotionEvent.TOOL_TYPE_STYLUS,
                InputDevice.SOURCE_STYLUS, 500f, 10f, 0.5f, 0.1f, 0.2f,
                MotionEvent.BUTTON_STYLUS_PRIMARY);
        assertTrue(router.handleStylus(marginDown));
        marginDown.recycle();
        assertTrue(bridge.pens.isEmpty());

        MotionEvent down = event(MotionEvent.ACTION_DOWN, MotionEvent.TOOL_TYPE_STYLUS,
                InputDevice.SOURCE_STYLUS, 250f, 150f, 0.8f, 0.35f, 1.2f,
                MotionEvent.BUTTON_STYLUS_PRIMARY);
        assertTrue(router.handleStylus(down));
        down.recycle();
        assertEquals(1, bridge.pens.size());
        float[] sent = bridge.pens.get(0);
        assertEquals(WorkSessionBridge.INPUT_DOWN, (int) sent[0]);
        assertEquals(11, (int) sent[1]);
        assertEquals(250f, sent[2], 0.01f);
        assertEquals(250f, sent[3], 0.01f);
        assertEquals(0.8f, sent[4], 0.01f);
        assertEquals(19f, sent[5], 1.1f);
        assertEquals(7f, sent[6], 1.1f);
        assertEquals(WorkInputRouter.PEN_BUTTON_TIP | WorkInputRouter.PEN_BUTTON_BARREL,
                (int) sent[7]);
        assertEquals(WorkInputRouter.PEN_FLAG_IN_RANGE, (int) sent[8]);
        assertEquals(WorkSessionBridge.INPUT_DOWN, bridge.lastPenAction);

        // Lift in the bottom letterbox still closes the active stroke at the last surface point.
        MotionEvent upInMargin = event(MotionEvent.ACTION_UP, MotionEvent.TOOL_TYPE_STYLUS,
                InputDevice.SOURCE_STYLUS, 250f, 480f, 0f, 0f, 0f, 0);
        assertTrue(router.handleStylus(upInMargin));
        upInMargin.recycle();
        assertEquals(2, bridge.pens.size());
        float[] lift = bridge.pens.get(1);
        assertEquals(WorkSessionBridge.INPUT_UP, (int) lift[0]);
        assertEquals(250f, lift[2], 0.01f);
        assertEquals(250f, lift[3], 0.01f);
        assertEquals(0f, lift[4], 0.001f);
        assertEquals(0, (int) lift[7]);
        assertTrue("A lift in a bar closes the pen cleanly", bridge.releasePenCount >= 1);

        MotionEvent eraser = event(MotionEvent.ACTION_DOWN, MotionEvent.TOOL_TYPE_ERASER,
                InputDevice.SOURCE_STYLUS, 500f, 250f, 0.5f, 0f, 0f,
                MotionEvent.BUTTON_STYLUS_SECONDARY);
        assertTrue(router.handleStylus(eraser));
        eraser.recycle();
        assertEquals(WorkInputRouter.PEN_BUTTON_TIP | WorkInputRouter.PEN_BUTTON_ERASER,
                bridge.lastPenButtons);
        assertEquals(WorkInputRouter.PEN_FLAG_IN_RANGE | WorkInputRouter.PEN_FLAG_INVERTED,
                bridge.lastPenFlags);

        int releasesBefore = bridge.releasePenCount;
        MotionEvent exit = event(MotionEvent.ACTION_HOVER_EXIT, MotionEvent.TOOL_TYPE_STYLUS,
                InputDevice.SOURCE_STYLUS, 500f, 250f, 0f, 0f, 0f, 0);
        assertTrue(router.handleStylus(exit));
        exit.recycle();
        assertEquals("Hover exit emits a clean pen lift", releasesBefore + 1,
                bridge.releasePenCount);
        router.onFocusLost();
        assertEquals(releasesBefore + 2, bridge.releasePenCount);
    }

    @Test
    public void pointerMouseTrackpadAndTouchMapToSurfacePointerEvents() {
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        router.setSurface(9, 200, 200);
        router.setLetterbox(1000, 500, 500, 500);

        MotionEvent hover = event(MotionEvent.ACTION_HOVER_MOVE, MotionEvent.TOOL_TYPE_MOUSE,
                InputDevice.SOURCE_MOUSE, 500f, 250f, 0f, 0f, 0f, MotionEvent.BUTTON_PRIMARY);
        assertTrue(router.handlePointerMotion(hover));
        hover.recycle();
        assertEquals(1, bridge.pointers.size());
        assertEquals(WorkSessionBridge.INPUT_HOVER_MOVE, bridge.lastPointerAction);
        assertEquals(9, bridge.lastPointerSurface);
        float[] pointer = bridge.pointers.get(0);
        assertEquals(100f, pointer[2], 0.01f);
        assertEquals(100f, pointer[3], 0.01f);
        assertEquals(MotionEvent.BUTTON_PRIMARY, (int) pointer[4]);

        // Touch outside the mapped content is rejected.
        MotionEvent marginTouch = event(MotionEvent.ACTION_DOWN, MotionEvent.TOOL_TYPE_FINGER,
                InputDevice.SOURCE_TOUCHSCREEN, 100f, 250f, 1f, 0f, 0f, 0);
        assertTrue(router.handleTouch(marginTouch));
        marginTouch.recycle();
        assertEquals(1, bridge.pointers.size());

        MotionEvent touch = event(MotionEvent.ACTION_DOWN, MotionEvent.TOOL_TYPE_FINGER,
                InputDevice.SOURCE_TOUCHSCREEN, 700f, 250f, 0.6f, 0f, 0f, 0);
        assertTrue(router.handleTouch(touch));
        touch.recycle();
        assertEquals(2, bridge.pointers.size());
        assertEquals(WorkSessionBridge.INPUT_DOWN, bridge.lastPointerAction);
        float[] mapped = bridge.pointers.get(1);
        assertEquals(180f, mapped[2], 0.01f);
        assertEquals(100f, mapped[3], 0.01f);
        assertEquals(0.6f, mapped[5], 0.01f);
    }

    @Test
    public void scrollWheelMapsToNativeWheelRecordsWithPerAxisAccumulation() {
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        router.setSurface(9, 200, 200);
        router.setContentRect(new Rect(0, 0, 1000, 500));

        MotionEvent down = scrollEvent(MotionEvent.ACTION_SCROLL, 500f, 250f, 1f);
        assertTrue(router.handleScroll(down));
        down.recycle();
        assertEquals(1, bridge.wheels.size());
        int[] first = bridge.wheels.get(0);
        assertEquals(9, first[0]);
        assertEquals(100, first[1]);
        assertEquals(100, first[2]);
        assertEquals(0, first[3]);
        assertEquals(WorkInputRouter.WHEEL_DELTA, first[4]);
        assertTrue("Native wheel records do not synthesize pointer buttons",
                bridge.pointers.isEmpty());

        MotionEvent up = scrollEvent(MotionEvent.ACTION_SCROLL, 500f, 250f, -1f);
        assertTrue(router.handleScroll(up));
        up.recycle();
        assertEquals(2, bridge.wheels.size());
        assertEquals(-WorkInputRouter.WHEEL_DELTA, bridge.wheels.get(1)[4]);

        // Fractional trackpad deltas scale by 120 before rounding and preserve sub-unit remainders.
        MotionEvent half = scrollEvent(MotionEvent.ACTION_SCROLL, 500f, 250f, 0.5f);
        assertTrue(router.handleScroll(half));
        half.recycle();
        assertEquals(3, bridge.wheels.size());
        assertEquals(60, bridge.wheels.get(2)[4]);

        // Tiny sub-unit ticks accumulate until crossing a single wire unit.
        MotionEvent tiny = scrollEvent(MotionEvent.ACTION_SCROLL, 500f, 250f, 0.005f);
        assertTrue(router.handleScroll(tiny));
        tiny.recycle();
        assertEquals(3, bridge.wheels.size());
        MotionEvent tinyAgain = scrollEvent(MotionEvent.ACTION_SCROLL, 500f, 250f, 0.005f);
        assertTrue(router.handleScroll(tinyAgain));
        tinyAgain.recycle();
        assertEquals(4, bridge.wheels.size());
        assertEquals(1, bridge.wheels.get(3)[4]);

        // Huge wheel delta clamps cleanly to signed 16-bit wire bounds.
        MotionEvent huge = scrollEvent(MotionEvent.ACTION_SCROLL, 500f, 250f, 1000f);
        assertTrue(router.handleScroll(huge));
        huge.recycle();
        assertEquals(5, bridge.wheels.size());
        assertEquals(Short.MAX_VALUE, bridge.wheels.get(4)[4]);

        // Margin scroll is swallowed without sending.
        MotionEvent margin = scrollEvent(MotionEvent.ACTION_SCROLL, -20f, 250f, 1f);
        assertTrue(router.handleScroll(margin));
        margin.recycle();
        assertEquals(5, bridge.wheels.size());
    }

    @Test
    public void stylusSphericalAtan2TiltPointerUpHoverEnterUnbuttonedExitAnd64BitSurfaceId() {
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        long highBitSurface = (1L << 63) + 77L;
        long highBitIncarnation = (1L << 63) + 9L;
        router.setSurface(highBitSurface, highBitIncarnation, 1000, 1000);
        router.setContentRect(new Rect(0, 0, 1000, 1000));

        // 60° tilt at 45° orientation -> atan2(sin(60°)*sin(45°), cos(60°)) = ~50.77° -> 51° (not 42°).
        float tilt60 = (float) (Math.PI / 3.0);
        float ori45 = (float) (Math.PI / 4.0);
        MotionEvent tilted = event(MotionEvent.ACTION_DOWN, MotionEvent.TOOL_TYPE_STYLUS,
                InputDevice.SOURCE_STYLUS, 400f, 400f, 0.7f, tilt60, ori45, 0);
        assertTrue(router.handleStylus(tilted));
        tilted.recycle();
        assertEquals(1, bridge.pens.size());
        assertEquals(highBitSurface, bridge.lastPenSurfaceId);
        assertEquals(highBitIncarnation, bridge.lastPenIncarnation);
        assertEquals(51, Math.round(bridge.pens.get(0)[5]));
        assertEquals(51, Math.round(bridge.pens.get(0)[6]));

        // ACTION_POINTER_UP releases pen tip contact rather than reporting tip down.
        MotionEvent ptrUp = event(MotionEvent.ACTION_POINTER_UP, MotionEvent.TOOL_TYPE_STYLUS,
                InputDevice.SOURCE_STYLUS, 400f, 400f, 0f, 0f, 0f, 0);
        assertTrue(router.handleStylus(ptrUp));
        ptrUp.recycle();
        assertEquals(WorkSessionBridge.INPUT_UP, bridge.lastPenAction);
        assertEquals(0, bridge.lastPenButtons & WorkInputRouter.PEN_BUTTON_TIP);

        // ACTION_HOVER_ENTER is reachable and sends hover move with PEN_FLAG_IN_RANGE.
        MotionEvent hoverEnter = event(MotionEvent.ACTION_HOVER_ENTER, MotionEvent.TOOL_TYPE_STYLUS,
                InputDevice.SOURCE_STYLUS, 450f, 450f, 0f, 0f, 0f, 0);
        assertTrue(router.handleStylus(hoverEnter));
        hoverEnter.recycle();
        assertEquals(WorkSessionBridge.INPUT_HOVER_MOVE, bridge.lastPenAction);
        assertEquals(WorkInputRouter.PEN_FLAG_IN_RANGE, bridge.lastPenFlags);

        // Unbuttoned hover exit sends out-of-range pen lift and releasePen().
        int releasesBefore = bridge.releasePenCount;
        MotionEvent hoverExit = event(MotionEvent.ACTION_HOVER_EXIT, MotionEvent.TOOL_TYPE_STYLUS,
                InputDevice.SOURCE_STYLUS, 450f, 450f, 0f, 0f, 0f, 0);
        assertTrue(router.handleStylus(hoverExit));
        hoverExit.recycle();
        assertEquals(WorkSessionBridge.INPUT_UP, bridge.lastPenAction);
        assertEquals(0, bridge.lastPenFlags);
        assertEquals(releasesBefore + 1, bridge.releasePenCount);
    }

    @Test
    public void rightAltChordsUseGuiHidAndMetaWithoutAltInWork() {
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        router.setRightAltAsMeta(true);
        int right = KeyEvent.META_ALT_ON | KeyEvent.META_ALT_RIGHT_ON;
        for (WorkInputRouter.ShortcutMode mode : WorkInputRouter.ShortcutMode.values()) {
            router.setShortcutMode(mode);
            bridge.keys.clear();
            router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_ALT_RIGHT, right), true);
            for (int code : new int[] {KeyEvent.KEYCODE_C, KeyEvent.KEYCODE_V}) {
                router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, code, right), true);
                router.handleKeyEvent(key(KeyEvent.ACTION_UP, code, KeyEvent.META_ALT_ON), true);
            }
            router.handleKeyEvent(key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_ALT_RIGHT, 0), true);
            if (mode == WorkInputRouter.ShortcutMode.LOCAL) {
                assertTrue(bridge.keys.isEmpty());
            } else {
                assertEquals(6, bridge.keys.size());
                assertEquals(0xE3, WorkInputRouter.hidUsageOf(bridge.keys.get(0)[2]));
                assertEquals(0xE3, WorkInputRouter.hidUsageOf(bridge.keys.get(5)[2]));
                for (int i = 0; i < 5; i++) assertEquals(KeyEvent.META_META_ON, bridge.keys.get(i)[3]);
                assertEquals(0, bridge.keys.get(5)[3]);
            }
            assertEquals(0, router.modifiers());
            assertEquals(0, router.heldKeyCount());
        }
        router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_ALT_RIGHT, right), true);
        router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_C, right), true);
        router.onFocusLost();
        assertEquals(0, router.modifiers());
        assertEquals(0, router.heldKeyCount());
    }

    @Test
    public void rightAltOnlyInEventFlagsStillProvidesBothGuiEdgesToTheHidBridge() {
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        router.setRightAltAsMeta(true);
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_C, KeyEvent.META_ALT_RIGHT_ON), true));
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_C, 0), true));
        assertEquals(4, bridge.keys.size());
        assertEquals(0xE3, WorkInputRouter.hidUsageOf(bridge.keys.get(0)[2]));
        assertEquals(KeyEvent.META_META_ON, bridge.keys.get(1)[3]);
        assertEquals(KeyEvent.META_META_ON, bridge.keys.get(2)[3]);
        assertEquals(WorkSessionBridge.INPUT_UP, bridge.keys.get(3)[0]);
        assertEquals(0xE3, WorkInputRouter.hidUsageOf(bridge.keys.get(3)[2]));
        assertEquals(0, router.heldKeyCount());
        assertEquals(0, router.modifiers());
    }

    @Test
    public void hardwareKeyboardEncodesUsbHidPageSevenAndTracksModifiers() {
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        assertEquals(0x04, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_A));
        assertEquals(0x1D, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_Z));
        assertEquals(0x1E, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_1));
        assertEquals(0x27, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_0));
        assertEquals(0x3A, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_F1));
        assertEquals(0x45, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_F12));
        assertEquals(0x28, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_ENTER));
        assertEquals(0xE1, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_SHIFT_LEFT));

        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_A, 0), true));
        int[] sent = bridge.keys.get(0);
        assertEquals(WorkSessionBridge.INPUT_DOWN, sent[0]);
        assertEquals(KeyEvent.KEYCODE_A, sent[1]);
        assertEquals((0x07 << 16) | 0x04, sent[2]);
        assertEquals(0x07, WorkInputRouter.hidPageOf(sent[2]));
        assertEquals(0x04, WorkInputRouter.hidUsageOf(sent[2]));

        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN,
                KeyEvent.KEYCODE_SHIFT_LEFT, 0), true));
        assertEquals(KeyEvent.META_SHIFT_ON, router.modifiers());
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_B, 0), true));
        int[] shifted = bridge.keys.get(bridge.keys.size() - 1);
        assertEquals((0x07 << 16) | 0x05, shifted[2]);
        assertTrue((shifted[3] & KeyEvent.META_SHIFT_ON) != 0);

        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_UP,
                KeyEvent.KEYCODE_SHIFT_LEFT, 0), true));
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_B, 0), true));
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_A, 0), true));
        assertEquals(0, router.modifiers());
        assertEquals(0, router.heldKeyCount());
        assertEquals(WorkSessionBridge.INPUT_UP,
                bridge.keys.get(bridge.keys.size() - 1)[0]);
    }

    @Test
    public void numericPadFollowsNumLockOfThisDevice() {
        InputDevice keyboard = ShadowInputDevice.makeInputDeviceNamed("Keyboard");
        ReflectionHelpers.setField(keyboard, "mId", 7);
        InputDevice onScreen = ShadowInputDevice.makeInputDeviceNamed("Virtual");
        ReflectionHelpers.setField(onScreen, "mId", -1);
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        int seven = KeyEvent.KEYCODE_NUMPAD_7;

        assertEquals(0x5F, padUsage(router, KeyEvent.ACTION_DOWN, seven, true, keyboard));
        // Switched off while the key is down: the same key comes up.
        assertEquals(0x5F, padUsage(router, KeyEvent.ACTION_UP, seven, false, keyboard));
        assertEquals(0x4A, padUsage(router, KeyEvent.ACTION_DOWN, seven, false, keyboard));
        assertEquals(0x4A, padUsage(router, KeyEvent.ACTION_UP, seven, true, keyboard));
        assertEquals(0x4C, padUsage(router, KeyEvent.ACTION_DOWN,
                KeyEvent.KEYCODE_NUMPAD_DOT, false, keyboard));
        // The 5 means nothing without Num Lock. It stays here and presses no button.
        assertEquals(-1, padUsage(router, KeyEvent.ACTION_DOWN,
                KeyEvent.KEYCODE_NUMPAD_5, false, keyboard));
        assertEquals(0x5D, padUsage(router, KeyEvent.ACTION_DOWN,
                KeyEvent.KEYCODE_NUMPAD_5, true, keyboard));
        assertEquals(0x5F, padUsage(router, KeyEvent.ACTION_DOWN, seven, false, onScreen));
    }

    /** The HID usage that the PC gets, or -1 for none. The router keeps the event either way. */
    private int padUsage(WorkInputRouter router, int action, int keyCode, boolean numLock,
                         InputDevice device) {
        KeyEvent event = new KeyEvent(100, 200, action, keyCode, 0,
                numLock ? KeyEvent.META_NUM_LOCK_ON : 0, device.getId(), 0);
        Shadows.shadowOf(event).setDevice(device);
        int before = bridge.keys.size();
        assertTrue(router.handleKeyEvent(event, true));
        if (bridge.keys.size() == before) return -1;
        return WorkInputRouter.hidUsageOf(bridge.keys.get(before)[2]);
    }

    @Test
    public void ctrlAltShiftRReleasesAllHeldInputWithoutForwardingR() {
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        AtomicInteger released = new AtomicInteger();
        WorkTestBridge localBridge = new WorkTestBridge();
        WorkInputRouter hotkeyRouter = new WorkInputRouter(localBridge, released::incrementAndGet);

        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_SHIFT_LEFT, 0), true));
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_A, 0), true));
        assertEquals(2, router.heldKeyCount());

        int chordMeta = KeyEvent.META_CTRL_ON | KeyEvent.META_ALT_ON | KeyEvent.META_SHIFT_ON;
        KeyEvent chordDown = key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_R, chordMeta);
        KeyEvent chordUp = key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_R, chordMeta);
        assertTrue(WorkInputRouter.isLocalReleaseHotkey(chordDown));
        assertFalse(WorkInputRouter.isLocalReleaseHotkey(
                key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_R, KeyEvent.META_CTRL_ON)));

        assertTrue(hotkeyRouter.handleKeyEvent(chordDown, true));
        assertEquals(1, localBridge.releaseInputCount);
        assertEquals(1, released.get());
        assertEquals(0, hotkeyRouter.heldKeyCount());
        assertEquals(0, hotkeyRouter.modifiers());
        assertTrue(hotkeyRouter.isInputReleased());
        assertFalse("Chord itself is never sent to the host",
                localBridge.keys.stream().anyMatch(k -> k[1] == KeyEvent.KEYCODE_R));
        assertTrue(hotkeyRouter.handleKeyEvent(chordUp, true));

        // While local input is released, ordinary keys are swallowed until takeInput.
        assertTrue(hotkeyRouter.handleKeyEvent(
                key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_C, 0), true));
        assertTrue(localBridge.keys.isEmpty());
        hotkeyRouter.takeInput();
        assertFalse(hotkeyRouter.isInputReleased());
        assertTrue(hotkeyRouter.handleKeyEvent(
                key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_C, 0), true));
        assertEquals(1, localBridge.keys.size());
    }

    /** The cover or the next picture can come while the finger is down. */
    @Test
    public void aTouchEndsInTheWindowWhereItBegan() {
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        router.setLetterbox(1000, 500, 1000, 500);
        for (int[] next : new int[][] {{0, 0, 0}, {7, 2, 1000}}) {
            router.setSurface(7L, 1L, 1000, 500);
            assertTrue(router.handleTouch(finger(MotionEvent.ACTION_DOWN)));
            router.setSurface(next[0], next[1], next[2], next[2] / 2);
            assertTrue(router.handleTouch(finger(MotionEvent.ACTION_UP)));
            assertEquals(WorkSessionBridge.INPUT_UP, bridge.lastPointerAction);
            assertEquals(7L, bridge.lastPointerSurfaceId);
            assertEquals(1L, bridge.lastPointerIncarnation);
        }
    }

    private WorkInputRouter desktop() {
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        router.setSurface(9L, 3L, 2000, 1000);
        router.setLetterbox(1200, 500, 1000, 500);
        router.setNotchPixels(100f);
        router.setDesktopTouch(() -> true);
        return router;
    }

    private void fingers(WorkInputRouter router, int action, long time, float... xy) {
        int count = xy.length / 2;
        MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[count];
        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[count];
        for (int i = 0; i < count; i++) {
            props[i] = new MotionEvent.PointerProperties();
            props[i].id = i;
            props[i].toolType = MotionEvent.TOOL_TYPE_FINGER;
            coords[i] = new MotionEvent.PointerCoords();
            coords[i].x = xy[i * 2];
            coords[i].y = xy[i * 2 + 1];
        }
        MotionEvent e = MotionEvent.obtain(0, time, action, count, props, coords,
                0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
        assertTrue(router.handleTouch(e));
        e.recycle();
    }

    @Test
    public void desktopTapAndLongPressChooseOnlyOneButtonAtTheMappedPoint() {
        WorkInputRouter router = desktop();
        for (int button : new int[]{MotionEvent.BUTTON_PRIMARY, MotionEvent.BUTTON_SECONDARY}) {
            fingers(router, MotionEvent.ACTION_DOWN, 0, 400, 50);
            assertTrue(bridge.pointers.isEmpty());
            fingers(router, MotionEvent.ACTION_UP, button == MotionEvent.BUTTON_PRIMARY ? 50 : 1500, 401, 51);
            assertEquals(2, bridge.pointers.size());
            assertEquals(WorkSessionBridge.INPUT_DOWN, (int) bridge.pointers.get(0)[0]);
            assertEquals(WorkSessionBridge.INPUT_UP, (int) bridge.pointers.get(1)[0]);
            for (float[] p : bridge.pointers) {
                assertEquals(button, (int) p[4]);
                assertEquals(600, (int) p[2]);
                assertEquals(100, (int) p[3]);
            }
            bridge.pointers.clear();
        }
    }

    @Test
    public void desktopDragStartsOnTheTitleBarAndEndsOnceEvenOutsideThePicture() {
        WorkInputRouter router = desktop();
        fingers(router, MotionEvent.ACTION_DOWN, 0, 400, 50);
        fingers(router, MotionEvent.ACTION_MOVE, 100, 550, 210);
        fingers(router, MotionEvent.ACTION_UP, 1200, 1150, 220);
        assertEquals(3, bridge.pointers.size());
        assertEquals(600, (int) bridge.pointers.get(0)[2]);
        assertEquals(WorkSessionBridge.INPUT_MOVE, (int) bridge.pointers.get(1)[0]);
        assertEquals(900, (int) bridge.pointers.get(2)[2]);
        assertEquals(WorkSessionBridge.INPUT_UP, (int) bridge.pointers.get(2)[0]);
    }

    @Test
    public void twoFingersOnTheDesktopScrollWithoutClickingOrDragging() {
        WorkInputRouter router = desktop();
        fingers(router, MotionEvent.ACTION_DOWN, 0, 400, 200);
        fingers(router, MotionEvent.ACTION_POINTER_DOWN | (1 << MotionEvent.ACTION_POINTER_INDEX_SHIFT),
                20, 400, 200, 500, 200);
        fingers(router, MotionEvent.ACTION_MOVE, 30, 400, 100, 500, 100);
        fingers(router, MotionEvent.ACTION_POINTER_UP, 50, 400, 100, 500, 100);
        fingers(router, MotionEvent.ACTION_UP, 60, 500, 100);
        assertTrue(bridge.pointers.isEmpty());
        assertEquals(1, bridge.wheels.size());
        assertEquals(-120, bridge.wheels.get(0)[4]);
    }

    @Test
    public void desktopTouchCannotBecomeAClickAfterCancellationOrReplacement() {
        WorkInputRouter router = desktop();
        fingers(router, MotionEvent.ACTION_DOWN, 0, 50, 50);
        fingers(router, MotionEvent.ACTION_UP, 50, 400, 50);
        fingers(router, MotionEvent.ACTION_DOWN, 100, 400, 50);
        fingers(router, MotionEvent.ACTION_CANCEL, 150, 400, 50);
        fingers(router, MotionEvent.ACTION_DOWN, 200, 400, 50);
        router.setSurface(9L, 4L, 2000, 1000);
        fingers(router, MotionEvent.ACTION_UP, 250, 400, 50);
        fingers(router, MotionEvent.ACTION_DOWN, 300, 400, 50);
        router.releaseAll();
        router.takeInput();
        fingers(router, MotionEvent.ACTION_UP, 350, 400, 50);
        assertTrue(bridge.pointers.isEmpty());
    }

    private static MotionEvent finger(int action) {
        return event(action, MotionEvent.TOOL_TYPE_FINGER, InputDevice.SOURCE_TOUCHSCREEN,
                500f, 250f, 1f, 0f, 0f, 0);
    }

    @Test
    public void theLeftMouseButtonGoesDownAndComesUpOnce() {
        assertEquals("1+ 1-", click(MotionEvent.BUTTON_PRIMARY));
    }

    @Test
    public void theRightMouseButtonGoesDownAndComesUpOnce() {
        assertEquals("2+ 2-", click(MotionEvent.BUTTON_SECONDARY));
    }

    @Test
    public void theMiddleMouseButtonGoesDownAndComesUpOnce() {
        assertEquals("4+ 4-", click(MotionEvent.BUTTON_TERTIARY));
    }

    @Test
    public void twoMouseButtonsHeldTogetherComeUpOneByOne() {
        WorkInputRouter router = mouseRouter();
        int left = MotionEvent.BUTTON_PRIMARY;
        int right = MotionEvent.BUTTON_SECONDARY;
        mouse(router, 500f, MotionEvent.ACTION_DOWN, 0, left);
        mouse(router, 500f, MotionEvent.ACTION_BUTTON_PRESS, left, left);
        mouse(router, 500f, MotionEvent.ACTION_MOVE, 0, left | right);
        mouse(router, 500f, MotionEvent.ACTION_BUTTON_PRESS, right, left | right);
        assertEquals("1+ 2+", buttons());
        mouse(router, 500f, MotionEvent.ACTION_BUTTON_RELEASE, left, right);
        mouse(router, 500f, MotionEvent.ACTION_MOVE, 0, right);
        assertEquals("1-", buttons());
        mouse(router, 500f, MotionEvent.ACTION_BUTTON_RELEASE, right, 0);
        mouse(router, 500f, MotionEvent.ACTION_UP, 0, 0);
        assertEquals("2-", buttons());
    }

    /** Samsung's DeX touchpad names no button for a tap. */
    @Test
    public void aTouchpadTapWithoutAButtonIsALeftClick() {
        WorkInputRouter router = mouseRouter();
        mouse(router, 500f, MotionEvent.ACTION_DOWN, 0, 0);
        mouse(router, 500f, MotionEvent.ACTION_UP, 0, 0);
        assertEquals("1+ 1-", buttons());
    }

    @Test
    public void aMouseButtonPressedBesideThePictureNeverComesUpInIt() {
        WorkInputRouter router = mouseRouter();
        int right = MotionEvent.BUTTON_SECONDARY;
        mouse(router, -10f, MotionEvent.ACTION_DOWN, 0, right);
        mouse(router, -10f, MotionEvent.ACTION_BUTTON_PRESS, right, right);
        mouse(router, 500f, MotionEvent.ACTION_BUTTON_RELEASE, right, 0);
        mouse(router, 500f, MotionEvent.ACTION_UP, 0, 0);
        assertEquals("", buttons());
    }

    private WorkInputRouter mouseRouter() {
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        router.setSurface(9, 1000, 500);
        router.setLetterbox(1000, 500, 1000, 500);
        return router;
    }

    /** What Android sends for one click: a touch, and the button inside it. */
    private String click(int button) {
        WorkInputRouter router = mouseRouter();
        mouse(router, 500f, MotionEvent.ACTION_DOWN, 0, button);
        mouse(router, 500f, MotionEvent.ACTION_BUTTON_PRESS, button, button);
        mouse(router, 500f, MotionEvent.ACTION_BUTTON_RELEASE, button, 0);
        mouse(router, 500f, MotionEvent.ACTION_UP, 0, 0);
        return buttons();
    }

    private static void mouse(WorkInputRouter router, float x, int action, int button, int held) {
        MotionEvent event = event(action, MotionEvent.TOOL_TYPE_MOUSE, InputDevice.SOURCE_MOUSE,
                x, 250f, held == 0 ? 0f : 1f, 0f, 0f, held);
        ReflectionHelpers.callInstanceMethod(event, "setActionButton",
                ReflectionHelpers.ClassParameter.from(int.class, button));
        assertTrue(router.handlePointerMotion(event));
        event.recycle();
    }

    /** The presses (+) and releases (-) since the last call, each with Android's bit of the button. */
    private String buttons() {
        StringBuilder all = new StringBuilder();
        for (float[] pointer : bridge.pointers) {
            int action = (int) pointer[0];
            if (action == WorkSessionBridge.INPUT_MOVE) continue;
            all.append(' ').append((int) pointer[4])
                    .append(action == WorkSessionBridge.INPUT_DOWN ? '+' : '-');
        }
        bridge.pointers.clear();
        return all.toString().trim();
    }

    @Test
    public void focusLossClearsHeldModifiersAndKeysAndReleasesRemoteInput() {
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_CTRL_LEFT, 0), true));
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_A, 0), true));
        assertTrue(router.modifiers() != 0);
        assertEquals(2, router.heldKeyCount());

        router.onFocusLost();
        assertEquals(0, router.modifiers());
        assertEquals(0, router.heldKeyCount());
        assertEquals(1, bridge.releaseInputCount);
        assertTrue(router.isInputReleased());

        // Unfocused events release held input and are not sent to the host.
        router.takeInput();
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_B, 0), true));
        int sentBefore = bridge.keys.size();
        assertFalse(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_C, 0), false));
        assertEquals(sentBefore, bridge.keys.size());
        assertEquals(2, bridge.releaseInputCount);
    }

    @Test
    public void mixedPointerStylusActionIndexUsesActionPointerCoordinatesAndToolType() {
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        router.setSurface(19L, 3L, 1000, 500);
        router.setContentRect(new Rect(0, 0, 1000, 500));

        MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[2];
        props[0] = new MotionEvent.PointerProperties();
        props[0].id = 0;
        props[0].toolType = MotionEvent.TOOL_TYPE_FINGER;
        props[1] = new MotionEvent.PointerProperties();
        props[1].id = 1;
        props[1].toolType = MotionEvent.TOOL_TYPE_ERASER;
        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[2];
        coords[0] = new MotionEvent.PointerCoords();
        coords[0].x = 50f;
        coords[0].y = 50f;
        coords[0].pressure = 1f;
        coords[0].size = 1f;
        coords[1] = new MotionEvent.PointerCoords();
        coords[1].x = 640f;
        coords[1].y = 320f;
        coords[1].pressure = 0.5f;
        coords[1].size = 1f;
        int action = MotionEvent.ACTION_POINTER_DOWN | (1 << MotionEvent.ACTION_POINTER_INDEX_SHIFT);
        MotionEvent mixed = MotionEvent.obtain(100, 200, action, 2, props, coords, 0, 0,
                1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0);
        assertTrue(router.handleStylus(mixed));
        mixed.recycle();
        assertEquals(1, bridge.pens.size());
        assertEquals(640f, bridge.pens.get(0)[2], 0.1f);
        assertEquals(320f, bridge.pens.get(0)[3], 0.1f);
        assertEquals(WorkInputRouter.PEN_FLAG_IN_RANGE | WorkInputRouter.PEN_FLAG_INVERTED,
                bridge.lastPenFlags);
    }

    @Test
    public void explicitHidMappingsCoverNumpadLocksIso102ndAndKeepVolumeBackMediaLocal() {
        assertEquals(0x46, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_SYSRQ));
        assertEquals(0x47, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_SCROLL_LOCK));
        assertEquals(0x48, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_BREAK));
        assertEquals(0x53, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_NUM_LOCK));
        assertEquals(0x54, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_NUMPAD_DIVIDE));
        assertEquals(0x55, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_NUMPAD_MULTIPLY));
        assertEquals(0x56, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_NUMPAD_SUBTRACT));
        assertEquals(0x57, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_NUMPAD_ADD));
        assertEquals(0x58, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_NUMPAD_ENTER));
        assertEquals(0x59, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_NUMPAD_1));
        assertEquals(0x61, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_NUMPAD_9));
        assertEquals(0x62, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_NUMPAD_0));
        assertEquals(0x63, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_NUMPAD_DOT));
        assertEquals(0x65, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_MENU));
        assertEquals(0x67, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_NUMPAD_EQUALS));
        assertEquals(0x85, WorkInputRouter.hidUsageFor(KeyEvent.KEYCODE_NUMPAD_COMMA));

        // Explicit ISO KEY_102ND evdev scan code 86 maps to USB HID 0x64.
        KeyEvent iso102 = new KeyEvent(100, 200, KeyEvent.ACTION_DOWN,
                KeyEvent.KEYCODE_UNKNOWN, 0, 0, 0, 86);
        assertEquals((0x07 << 16) | 0x64, WorkInputRouter.hidCodeFor(iso102));

        // Volume, Back, and Media keys with Linux evdev scan codes must stay local (hidCode == 0).
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        KeyEvent volUp = new KeyEvent(100, 200, KeyEvent.ACTION_DOWN,
                KeyEvent.KEYCODE_VOLUME_UP, 0, 0, 0, 115);
        KeyEvent back = new KeyEvent(100, 200, KeyEvent.ACTION_DOWN,
                KeyEvent.KEYCODE_BACK, 0, 0, 0, 158);
        KeyEvent media = new KeyEvent(100, 200, KeyEvent.ACTION_DOWN,
                KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE, 0, 0, 0, 164);
        assertEquals(0, WorkInputRouter.hidCodeFor(volUp));
        assertEquals(0, WorkInputRouter.hidCodeFor(back));
        assertEquals(0, WorkInputRouter.hidCodeFor(media));
        assertFalse(router.handleKeyEvent(volUp, true));
        assertFalse(router.handleKeyEvent(back, true));
        assertFalse(router.handleKeyEvent(media, true));
        assertTrue("Volume/Back/Media keys must never be sent remotely", bridge.keys.isEmpty());
    }

    @Test
    public void aKeyHeldSinceTheLastWindowNeedsANewPress() {
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        KeyEvent press = key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_ENTER, 0);
        KeyEvent repeat = new KeyEvent(100, 300, KeyEvent.ACTION_DOWN,
                KeyEvent.KEYCODE_ENTER, 1, 0);
        assertTrue(router.handleKeyEvent(press, true));
        assertTrue(router.handleKeyEvent(repeat, true));
        assertEquals(2, bridge.keys.size());

        // The window closed with Enter still down, and the next one took input.
        router.releaseHeldInput();
        assertTrue(router.handleKeyEvent(repeat, true));
        assertEquals(2, bridge.keys.size());
        assertEquals(0, router.heldKeyCount());

        assertTrue(router.handleKeyEvent(press, true));
        assertTrue(router.handleKeyEvent(repeat, true));
        assertEquals(4, bridge.keys.size());
    }

    @Test
    public void shortcutModesRouteSmartLocalAndRemoteChordsCleanly() {
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        assertEquals(WorkInputRouter.ShortcutMode.SMART, router.shortcutMode());

        // Smart: bare Meta tap stays local (nothing sent).
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_META_LEFT, 0), true));
        assertTrue(bridge.keys.isEmpty());
        assertFalse(router.handleKeyEvent(key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_META_LEFT, 0), true));
        assertTrue(bridge.keys.isEmpty());

        // Smart: Meta+E flushes Meta down ahead of E down, and releases both cleanly.
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_META_LEFT, 0), true));
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_E, KeyEvent.META_META_ON), true));
        assertEquals(2, bridge.keys.size());
        assertEquals(KeyEvent.KEYCODE_META_LEFT, bridge.keys.get(0)[1]);
        assertEquals(KeyEvent.KEYCODE_E, bridge.keys.get(1)[1]);
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_E, KeyEvent.META_META_ON), true));
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_META_LEFT, 0), true));
        assertEquals(4, bridge.keys.size());
        assertEquals(0, router.heldKeyCount());

        // Smart: Meta+Tab discards buffered Meta and stays local.
        bridge.keys.clear();
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_META_LEFT, 0), true));
        assertFalse(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_TAB, KeyEvent.META_META_ON), true));
        assertTrue(bridge.keys.isEmpty());

        // Local: Meta+E and Alt+Tab stay local; held Alt releases on Alt+Tab intercept.
        router.setShortcutMode("local");
        assertEquals(WorkInputRouter.ShortcutMode.LOCAL, router.shortcutMode());
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_ALT_LEFT, 0), true));
        assertEquals(1, bridge.keys.size());
        assertFalse(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_TAB, KeyEvent.META_ALT_ON), true));
        assertEquals("Held Alt must be released on local Alt+Tab intercept",
                WorkSessionBridge.INPUT_UP, bridge.keys.get(bridge.keys.size() - 1)[0]);
        assertEquals(0, router.heldKeyCount());
        assertFalse(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_E, KeyEvent.META_META_ON), true));

        // Remote: Alt+Tab forwards remotely while Ctrl+Alt+Shift+R still releases locally.
        bridge.keys.clear();
        router.setShortcutMode("remote");
        assertEquals(WorkInputRouter.ShortcutMode.REMOTE, router.shortcutMode());
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_TAB, KeyEvent.META_ALT_ON), true));
        assertEquals(1, bridge.keys.size());
    }

    @Test
    public void releaseChordUnlatchesRWhenModifiersLiftFirstAndOnTakeInput() {
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        int chordMeta = KeyEvent.META_CTRL_ON | KeyEvent.META_ALT_ON | KeyEvent.META_SHIFT_ON;

        // Press Ctrl+Alt+Shift+R, then release modifiers BEFORE releasing R.
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_R, chordMeta), true));
        assertTrue(router.isInputReleased());
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_R, 0), true));
        router.takeInput();
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_R, 0), true));
        assertEquals("R must not stay permanently swallowed after release chord", 1, bridge.keys.size());
        assertEquals(KeyEvent.KEYCODE_R, bridge.keys.get(0)[1]);
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_R, 0), true));

        // Even if R ACTION_UP never arrived before takeInput(), takeInput() clears the latch.
        bridge.keys.clear();
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_R, chordMeta), true));
        router.takeInput();
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_R, 0), true));
        assertEquals("takeInput() must reset releaseChordLatched", 1, bridge.keys.size());
        assertEquals(KeyEvent.KEYCODE_R, bridge.keys.get(0)[1]);
    }

    @Test
    public void smartMetaTracksPhysicalHoldAcrossLocalOsChordAndClearsOnReleaseOrFocusLoss() {
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        assertEquals(WorkInputRouter.ShortcutMode.SMART, router.shortcutMode());

        // Hold Win -> local Win+Tab -> keep holding Win -> press E -> must send Win+E cleanly!
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_META_LEFT, 0), true));
        assertFalse(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_TAB, KeyEvent.META_META_ON), true));
        assertFalse(router.handleKeyEvent(key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_TAB, KeyEvent.META_META_ON), true));
        assertTrue("Local Win+Tab sends nothing remotely", bridge.keys.isEmpty());

        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_E, KeyEvent.META_META_ON), true));
        assertEquals("Win+E after Win+Tab submits Meta down then E down", 2, bridge.keys.size());
        assertEquals(KeyEvent.KEYCODE_META_LEFT, bridge.keys.get(0)[1]);
        assertEquals(WorkSessionBridge.INPUT_DOWN, bridge.keys.get(0)[0]);
        assertEquals(KeyEvent.KEYCODE_E, bridge.keys.get(1)[1]);
        assertEquals(WorkSessionBridge.INPUT_DOWN, bridge.keys.get(1)[0]);

        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_E, KeyEvent.META_META_ON), true));
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_META_LEFT, 0), true));
        assertEquals(4, bridge.keys.size());
        assertEquals(KeyEvent.KEYCODE_META_LEFT, bridge.keys.get(3)[1]);
        assertEquals(WorkSessionBridge.INPUT_UP, bridge.keys.get(3)[0]);
        assertEquals(0, router.heldKeyCount());

        // Releasing Win clears physical tracking so a later E is plain E (not Win+E).
        bridge.keys.clear();
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_E, 0), true));
        assertEquals(1, bridge.keys.size());
        assertEquals(KeyEvent.KEYCODE_E, bridge.keys.get(0)[1]);
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_E, 0), true));

        // Focus loss while holding Win clears physical tracking too.
        bridge.keys.clear();
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_META_LEFT, 0), true));
        router.onFocusLost();
        router.takeInput();
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_E, 0), true));
        assertEquals("Focus loss must clear physical Meta state", 1, bridge.keys.size());
        assertEquals(KeyEvent.KEYCODE_E, bridge.keys.get(0)[1]);
    }

    @Test
    public void pointerAndTouchReleaseInLetterboxBarEmitsTerminalEventAtLastValidPoint() {
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        router.setSurface(9, 200, 200);
        router.setLetterbox(1000, 500, 500, 500); // content x=[250, 750), y=[0, 500)

        // Mouse down inside content, then release in left pillarbox bar -> emits terminal UP at last valid point.
        MotionEvent mouseDown = event(MotionEvent.ACTION_DOWN, MotionEvent.TOOL_TYPE_MOUSE,
                InputDevice.SOURCE_MOUSE, 500f, 250f, 1f, 0f, 0f, MotionEvent.BUTTON_PRIMARY);
        assertTrue(router.handlePointerMotion(mouseDown));
        mouseDown.recycle();
        assertEquals(1, bridge.pointers.size());

        mouse(router, 10f, MotionEvent.ACTION_BUTTON_RELEASE, MotionEvent.BUTTON_PRIMARY, 0);
        assertEquals(2, bridge.pointers.size());
        assertEquals(WorkSessionBridge.INPUT_BUTTON_RELEASE, (int) bridge.pointers.get(1)[0]);
        assertEquals(100f, bridge.pointers.get(1)[2], 0.01f);
        assertEquals(100f, bridge.pointers.get(1)[3], 0.01f);

        // Finger touch down inside content, then lift in right pillarbox bar -> emits terminal UP at last valid point.
        bridge.pointers.clear();
        MotionEvent touchDown = event(MotionEvent.ACTION_DOWN, MotionEvent.TOOL_TYPE_FINGER,
                InputDevice.SOURCE_TOUCHSCREEN, 625f, 125f, 1f, 0f, 0f, 0);
        assertTrue(router.handleTouch(touchDown));
        touchDown.recycle();
        assertEquals(1, bridge.pointers.size());

        MotionEvent touchUpInBar = event(MotionEvent.ACTION_UP, MotionEvent.TOOL_TYPE_FINGER,
                InputDevice.SOURCE_TOUCHSCREEN, 990f, 125f, 0f, 0f, 0f, 0);
        assertTrue(router.handleTouch(touchUpInBar));
        touchUpInBar.recycle();
        assertEquals(2, bridge.pointers.size());
        assertEquals(WorkSessionBridge.INPUT_UP, (int) bridge.pointers.get(1)[0]);
        assertEquals(150f, bridge.pointers.get(1)[2], 0.01f);
        assertEquals(50f, bridge.pointers.get(1)[3], 0.01f);

        // Touch down inside content followed by ACTION_CANCEL outside -> emits INPUT_CANCEL at last valid point.
        bridge.pointers.clear();
        MotionEvent touchDown2 = event(MotionEvent.ACTION_DOWN, MotionEvent.TOOL_TYPE_FINGER,
                InputDevice.SOURCE_TOUCHSCREEN, 500f, 250f, 1f, 0f, 0f, 0);
        assertTrue(router.handleTouch(touchDown2));
        touchDown2.recycle();
        MotionEvent touchCancel = event(MotionEvent.ACTION_CANCEL, MotionEvent.TOOL_TYPE_FINGER,
                InputDevice.SOURCE_TOUCHSCREEN, 5f, 5f, 0f, 0f, 0f, 0);
        assertTrue(router.handleTouch(touchCancel));
        touchCancel.recycle();
        assertEquals(2, bridge.pointers.size());
        assertEquals(WorkSessionBridge.INPUT_CANCEL, (int) bridge.pointers.get(1)[0]);
        assertEquals(100f, bridge.pointers.get(1)[2], 0.01f);
        assertEquals(100f, bridge.pointers.get(1)[3], 0.01f);
    }

    @Test
    public void releasingOneSideOfDualModifierKeepsModifierBitUntilBothLift() {
        WorkInputRouter router = new WorkInputRouter(bridge, null);
        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_SHIFT_LEFT, 0), true));
        assertTrue((router.modifiers() & KeyEvent.META_SHIFT_ON) != 0);

        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_SHIFT_RIGHT, 0), true));
        assertTrue((router.modifiers() & KeyEvent.META_SHIFT_ON) != 0);

        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_SHIFT_LEFT, 0), true));
        assertTrue("SHIFT_RIGHT is still held so META_SHIFT_ON must remain set",
                (router.modifiers() & KeyEvent.META_SHIFT_ON) != 0);
        assertEquals(1, router.heldKeyCount());

        assertTrue(router.handleKeyEvent(key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_SHIFT_RIGHT, 0), true));
        assertEquals(0, router.modifiers() & KeyEvent.META_SHIFT_ON);
        assertEquals(0, router.heldKeyCount());
    }
}
