package com.limelight;

import android.app.Application;
import android.content.Context;
import android.hardware.input.InputManager;
import android.os.Build;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;

import com.limelight.binding.input.capture.InputCaptureProvider;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowInputDevice;
import org.robolectric.shadows.ShadowSystemClock;
import org.robolectric.util.ReflectionHelpers;

import java.time.Duration;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class GameMouseInputTest {
    @Test
    public void syntheticRightClicksStayLocalWhenInputIsReleased() {
        for (int source : new int[] {InputDevice.SOURCE_MOUSE, InputDevice.SOURCE_MOUSE_RELATIVE}) {
            RecordingConnection connection = new RecordingConnection();
            Game game = game(connection);
            ReflectionHelpers.setField(game, "grabbedInput", false);

            click(game, source);

            assertTrue("Uncaptured right-click reached the PC", connection.rightButton.isEmpty());
            assertFalse("Synthetic Back must not exit the stream", game.isFinishing());
        }
    }

    @Test
    public void releasingCaptureReleasesHeldRightClickAndIgnoresLateMouseKeys() {
        for (int source : new int[] {InputDevice.SOURCE_MOUSE, InputDevice.SOURCE_MOUSE_RELATIVE}) {
            RecordingConnection connection = new RecordingConnection();
            Game game = game(connection);
            assertTrue(game.handleKeyDown(mouseBack(source, KeyEvent.ACTION_DOWN)));

            ReflectionHelpers.callInstanceMethod(game.touchInput, "setInputGrabState",
                    ReflectionHelpers.ClassParameter.from(boolean.class, false));
            assertEquals(Arrays.asList(true, false), connection.rightButton);
            click(game, source);

            assertEquals("Late mouse events must not press the button again",
                    Arrays.asList(true, false), connection.rightButton);
        }
    }

    @Test
    public void capturedRightClicksAreForwardedUnlessMouseNavigationHandlesThem() {
        for (int source : new int[] {InputDevice.SOURCE_MOUSE, InputDevice.SOURCE_MOUSE_RELATIVE}) {
            RecordingConnection connection = new RecordingConnection();
            Game game = game(connection);

            click(game, source);
            assertEquals(Arrays.asList(true, false), connection.rightButton);

            PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
            prefs.mouseNavButtons = true;
            click(game, source);
            assertEquals("Mouse navigation must not produce duplicate right-clicks",
                    Arrays.asList(true, false), connection.rightButton);
        }
    }

    private static Game game(RecordingConnection connection) {
        Game game = Robolectric.buildActivity(Game.class).get();
        ReflectionHelpers.setField(game, "conn", connection);
        ReflectionHelpers.setField(game, "prefConfig", new PreferenceConfiguration());
        ReflectionHelpers.setField(game, "inputCaptureProvider", new InputCaptureProvider() {});
        ReflectionHelpers.setField(game, "grabbedInput", true);
        ReflectionHelpers.setField(game, "connected", true);
        PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
        prefs.backOpensMenu = true;
        return game;
    }

    /** A co-op stream takes only controllers: the pointer and the system keys stay this device's, the pads play on. */
    @Test
    public void aStreamThatTakesOnlyControllersLeavesMouseAndKeyboardHere() {
        for (boolean controllersOnly : new boolean[] {false, true}) {
            RecordingConnection connection = new RecordingConnection() {
                @Override public boolean controllersOnly() { return controllersOnly; }
            };
            Game game = game(connection);
            ReflectionHelpers.setField(game, "grabbedInput", false);
            game.touchInput.setInputGrabState(true);
            assertTrue("the controllers play", game.grabbedInput);
            assertEquals(!controllersOnly, game.inputCaptureProvider.isCapturingEnabled());
            assertEquals(!controllersOnly, game.sendsSystemKeys());

            game.controllersOnlyUsed();
            assertEquals(controllersOnly, game.messages.showing());
            game.toggleGrab.run();
            assertEquals("the Capture shortcut stops no controller", controllersOnly, game.grabbedInput);
            game.touchInput.setInputGrabState(false);
            assertFalse(game.inputCaptureProvider.isCapturingEnabled());
        }
    }

    private static void click(Game game, int source) {
        assertTrue(game.handleKeyDown(mouseBack(source, KeyEvent.ACTION_DOWN)));
        assertTrue(game.handleKeyUp(mouseBack(source, KeyEvent.ACTION_UP)));
    }

    private static KeyEvent mouseBack(int source, int action) {
        return new KeyEvent(0, 10, action, KeyEvent.KEYCODE_BACK, 0, 0, -1, 0, 0, source);
    }

    @Test
    public void fractionalScrollAccumulatesSkipsZeroAxesAndResetsWhenCaptureStops() {
        RecordingConnection connection = new RecordingConnection();
        boolean[] capturing = {true};
        Game game = Robolectric.buildActivity(Game.class).get();
        ReflectionHelpers.setField(game, "conn", connection);
        ReflectionHelpers.setField(game, "prefConfig", new PreferenceConfiguration());
        ReflectionHelpers.setField(game, "inputCaptureProvider", new InputCaptureProvider() {
            @Override public boolean isCapturingActive() { return capturing[0]; }
        });
        ReflectionHelpers.setField(game, "grabbedInput", true);
        ReflectionHelpers.setField(game, "connected", true);
        GameMouseInput mouse = new GameMouseInput(game);

        MotionEvent.PointerProperties[] props = {new MotionEvent.PointerProperties()};
        props[0].id = 0;
        props[0].toolType = MotionEvent.TOOL_TYPE_MOUSE;
        MotionEvent.PointerCoords[] coords = {new MotionEvent.PointerCoords()};
        coords[0].setAxisValue(MotionEvent.AXIS_VSCROLL, 0.003f);
        coords[0].setAxisValue(MotionEvent.AXIS_HSCROLL, 0f);
        MotionEvent e1 = MotionEvent.obtain(1000, 1000, MotionEvent.ACTION_SCROLL, 1, props, coords,
                0, 0, 1, 1, 0, 0, InputDevice.SOURCE_MOUSE, 0);
        MotionEvent e2 = MotionEvent.obtain(1000, 1010, MotionEvent.ACTION_SCROLL, 1, props, coords,
                0, 0, 1, 1, 0, 0, InputDevice.SOURCE_MOUSE, 0);
        try {
            mouse.handleMouseOrStylusEvent(null, e1, InputDevice.SOURCE_MOUSE, null);
            assertEquals("0.003 * 120 = 0.36 stays sub-unit until second scroll", 0, connection.vScrolls.size());
            mouse.handleMouseOrStylusEvent(null, e2, InputDevice.SOURCE_MOUSE, null);
            assertEquals(Arrays.asList((short) 1), connection.vScrolls);
            assertTrue("Zero horizontal axis must not send packet", connection.hScrolls.isEmpty());

            // Leave fractional remainder pending, press button, then drop capture: button up and reset occur.
            mouse.handleMouseOrStylusEvent(null, e1, InputDevice.SOURCE_MOUSE, null);
            MotionEvent down = MotionEvent.obtain(1000, 1020, MotionEvent.ACTION_BUTTON_PRESS, 1, props, coords,
                    0, MotionEvent.BUTTON_SECONDARY, 1, 1, 0, 0, InputDevice.SOURCE_MOUSE, 0);
            try {
                mouse.handleMouseOrStylusEvent(null, down, InputDevice.SOURCE_MOUSE, null);
            } finally {
                down.recycle();
            }
            capturing[0] = false;
            mouse.handleMouseOrStylusEvent(null, e1, InputDevice.SOURCE_MOUSE, null);
            assertEquals(Arrays.asList(true, false), connection.rightButton);
            // Re-enable capture: leftover 0.6 fraction was discarded, so one 0.005f event does not fire yet.
            capturing[0] = true;
            connection.vScrolls.clear();
            mouse.handleMouseOrStylusEvent(null, e1, InputDevice.SOURCE_MOUSE, null);
            assertTrue(connection.vScrolls.isEmpty());
        } finally {
            e1.recycle();
            e2.recycle();
        }
    }

    @Test
    public void relativeMouseMovementDrivesLocalCursorWhenEnabled() {
        RecordingConnection connection = new RecordingConnection();
        Game game = Robolectric.buildActivity(Game.class).get();
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.localMouseCursor = true;
        prefs.mouseSpeed = 100;
        ReflectionHelpers.setField(game, "conn", connection);
        ReflectionHelpers.setField(game, "prefConfig", prefs);
        ReflectionHelpers.setField(game, "inputCaptureProvider", new InputCaptureProvider() {
            @Override public boolean isCapturingActive() { return true; }
            @Override public boolean eventHasRelativeMouseAxes(MotionEvent event) { return true; }
            @Override public float getRelativeAxisX(MotionEvent event) { return 40f; }
            @Override public float getRelativeAxisY(MotionEvent event) { return -20f; }
        });
        ReflectionHelpers.setField(game, "grabbedInput", true);
        ReflectionHelpers.setField(game, "connected", true);
        android.view.View streamView = new android.view.View(game);
        streamView.layout(0, 0, 1920, 1080);
        com.limelight.ui.LocalCursorView cursorView = new com.limelight.ui.LocalCursorView(game);
        com.limelight.binding.input.touch.TrackpadPointer pointer =
                new com.limelight.binding.input.touch.TrackpadPointer(connection, streamView, cursorView, false, null, null);
        pointer.setReferenceSize(1920, 1080);
        pointer.setMouseLocalCursor(true);
        ReflectionHelpers.setField(game, "trackpadPointer", pointer);
        GameMouseInput mouse = new GameMouseInput(game);

        MotionEvent.PointerProperties[] props = {new MotionEvent.PointerProperties()};
        props[0].id = 0;
        props[0].toolType = MotionEvent.TOOL_TYPE_MOUSE;
        MotionEvent.PointerCoords[] coords = {new MotionEvent.PointerCoords()};
        MotionEvent move = MotionEvent.obtain(1000, 1000, MotionEvent.ACTION_MOVE, 1, props, coords,
                0, 0, 1, 1, 0, 0, InputDevice.SOURCE_MOUSE_RELATIVE, 0);
        try {
            mouse.handleMouseOrStylusEvent(null, move, InputDevice.SOURCE_MOUSE_RELATIVE, null);
            assertEquals("Local mouse cursor sends clamped position instead of raw delta while visible",
                    1, connection.positions.size());
            assertTrue(connection.moves.isEmpty());
            assertEquals(1000, connection.positions.get(0)[0]);
            assertEquals(520, connection.positions.get(0)[1]);
        } finally {
            move.recycle();
        }
    }

    @Test
    public void compositeMouseRelativeAndTouchpadSourcesWithFingerToolTypeForwardRelativeMotion() {
        int composite = InputDevice.SOURCE_MOUSE_RELATIVE | InputDevice.SOURCE_TOUCHPAD;
        android.app.Activity activity = Robolectric.buildActivity(android.app.Activity.class).setup().get();
        android.view.View view = new android.view.View(activity);
        com.limelight.binding.input.capture.AndroidNativePointerCaptureProvider provider =
                new com.limelight.binding.input.capture.AndroidNativePointerCaptureProvider(activity, view);

        MotionEvent.PointerProperties[] props = {new MotionEvent.PointerProperties()};
        props[0].id = 0;
        props[0].toolType = MotionEvent.TOOL_TYPE_FINGER;
        MotionEvent.PointerCoords[] coords = {new MotionEvent.PointerCoords()};
        coords[0].setAxisValue(MotionEvent.AXIS_RELATIVE_X, 14f);
        coords[0].setAxisValue(MotionEvent.AXIS_RELATIVE_Y, -9f);
        MotionEvent event = MotionEvent.obtain(1000, 1000, MotionEvent.ACTION_MOVE, 1, props, coords,
                0, 0, 1, 1, 0, 0, composite, 0);
        try {
            assertTrue("Composite mouse-relative source with TOOL_TYPE_FINGER must have relative axes",
                    provider.eventHasRelativeMouseAxes(event));
            assertEquals(14f, provider.getRelativeAxisX(event), 0.01f);
            assertEquals(-9f, provider.getRelativeAxisY(event), 0.01f);
        } finally {
            event.recycle();
        }
    }

    /**
     * Automatic mouse mode through the mouse events, with the real policy: a desktop pointer while the PC shows its
     * cursor, the first motion after a hide already relative, and the return to absolute held until the button that
     * was down is up (docs/designs/30-automatic-mouse-mode.md §5.2).
     */
    @Test
    public void automaticMouseModeSendsTheFirstMotionAfterAHideAsRelativeAndWaitsForTheButtons() {
        RecordingConnection connection = new RecordingConnection();
        Game game = Robolectric.buildActivity(Game.class).get();
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.mouseSpeed = 100;
        float[] axes = {0f, 0f};
        ReflectionHelpers.setField(game, "conn", connection);
        ReflectionHelpers.setField(game, "prefConfig", prefs);
        ReflectionHelpers.setField(game, "inputCaptureProvider", new InputCaptureProvider() {
            @Override public boolean isCapturingActive() { return true; }
            @Override public boolean eventHasRelativeMouseAxes(MotionEvent event) { return true; }
            @Override public float getRelativeAxisX(MotionEvent event) { return axes[0]; }
            @Override public float getRelativeAxisY(MotionEvent event) { return axes[1]; }
        });
        ReflectionHelpers.setField(game, "grabbedInput", true);
        ReflectionHelpers.setField(game, "connected", true);
        android.view.View streamView = new android.view.View(game);
        streamView.layout(0, 0, 1920, 1080);
        com.limelight.ui.LocalCursorView cursorView = new com.limelight.ui.LocalCursorView(game);
        com.limelight.binding.input.touch.TrackpadPointer pointer =
                new com.limelight.binding.input.touch.TrackpadPointer(connection, streamView, cursorView, false, null, null);
        pointer.setReferenceSize(1920, 1080);
        com.limelight.binding.input.AutomaticMouse automatic = new com.limelight.binding.input.AutomaticMouse(1920, 1080);
        pointer.setAutomaticMouse(automatic, null);
        ReflectionHelpers.setField(game, "trackpadPointer", pointer);
        GameMouseInput mouse = new GameMouseInput(game);
        int visible = com.limelight.binding.input.AutomaticMouse.VISIBLE;
        try {
            pointer.onCursorState(visible, 32768, 32768, 0, 0, 0, 0);
            axes[0] = 40f;
            axes[1] = -20f;
            mouseEvent(mouse, MotionEvent.ACTION_MOVE, 0);
            assertEquals("A desktop pointer while the PC shows its cursor", 1, connection.positions.size());
            assertTrue(connection.moves.isEmpty());

            pointer.onCursorState(0, 32768, 32768, 0, 0, 0, 0);
            mouseEvent(mouse, MotionEvent.ACTION_MOVE, 0);
            assertEquals("The motion that switches is already relative", 1, connection.moves.size());
            assertArrayEquals(new int[] {40, -20}, connection.moves.get(0));
            assertEquals(1, connection.positions.size());

            axes[0] = 0f;
            axes[1] = 0f;
            mouseEvent(mouse, MotionEvent.ACTION_BUTTON_PRESS, MotionEvent.BUTTON_PRIMARY);
            pointer.onCursorState(visible, 16384, 16384, 0, 0, 0, 0);
            assertEquals(com.limelight.binding.input.AutomaticMouse.MODE_RELATIVE,
                    com.limelight.binding.input.AutomaticMouse.mode(pointer.mouseDecision()));
            mouseEvent(mouse, MotionEvent.ACTION_BUTTON_RELEASE, 0);
            assertEquals("Absolute again once the button is up", com.limelight.binding.input.AutomaticMouse.MODE_ABSOLUTE,
                    com.limelight.binding.input.AutomaticMouse.mode(pointer.mouseDecision()));
            assertEquals(1, connection.positions.size());
        } finally {
            pointer.setAutomaticMouse(null, null);
            automatic.close();
        }
    }

    /** DeX names no button with a press: what Android takes away mid-drag ends the click as letting go does. */
    @Test
    public void aDexDragThatAndroidCancelsLetsTheButtonGo() {
        for (int end : new int[] {MotionEvent.ACTION_CANCEL, MotionEvent.ACTION_UP}) {
            RecordingConnection connection = new RecordingConnection();
            Game game = game(connection);
            ReflectionHelpers.setField(game, "inputCaptureProvider", new InputCaptureProvider() {
                @Override public boolean isCapturingActive() { return true; }
            });
            GameMouseInput mouse = new GameMouseInput(game);
            for (int action : new int[] {MotionEvent.ACTION_DOWN, MotionEvent.ACTION_MOVE, end,
                    MotionEvent.ACTION_HOVER_MOVE, MotionEvent.ACTION_MOVE}) {
                mouseEvent(mouse, action, 0, 12290);
            }
            assertEquals(Arrays.asList(MouseButtonPacket.BUTTON_LEFT + ":down", MouseButtonPacket.BUTTON_LEFT + ":up"),
                    connection.mouseButtons);
        }
    }

    private static void mouseEvent(GameMouseInput mouse, int action, int buttons) {
        mouseEvent(mouse, action, buttons, InputDevice.SOURCE_MOUSE_RELATIVE);
    }

    private static void mouseEvent(GameMouseInput mouse, int action, int buttons, int source) {
        MotionEvent.PointerProperties[] props = {new MotionEvent.PointerProperties()};
        props[0].id = 0;
        props[0].toolType = MotionEvent.TOOL_TYPE_MOUSE;
        MotionEvent.PointerCoords[] coords = {new MotionEvent.PointerCoords()};
        MotionEvent event = MotionEvent.obtain(1000, 1000, action, 1, props, coords,
                0, buttons, 1, 1, 0, 0, source, 0);
        try {
            mouse.handleMouseOrStylusEvent(null, event, source, null);
        } finally {
            event.recycle();
        }
    }

    private static MotionEvent touchpadMotion(int action, int actionIndex, long time,
                                               int[] ids, float[][] points) {
        return touchpadMotion(action, actionIndex, time, ids, points, 0);
    }

    private static MotionEvent touchpadMotion(int action, int actionIndex, long time,
                                               int[] ids, float[][] points, int buttons) {
        MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[points.length];
        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[points.length];
        for (int i = 0; i < points.length; i++) {
            props[i] = new MotionEvent.PointerProperties();
            props[i].id = ids[i];
            props[i].toolType = MotionEvent.TOOL_TYPE_FINGER;
            coords[i] = new MotionEvent.PointerCoords();
            coords[i].x = points[i][0];
            coords[i].y = points[i][1];
        }
        int masked = action == MotionEvent.ACTION_POINTER_DOWN || action == MotionEvent.ACTION_POINTER_UP
                ? action | (actionIndex << MotionEvent.ACTION_POINTER_INDEX_SHIFT) : action;
        return MotionEvent.obtain(1000, time, masked, points.length, props, coords, 0, buttons, 1, 1,
                0, 0, InputDevice.SOURCE_TOUCHPAD, 0);
    }

    private static void sendPhysicalTouchpad(GamePhysicalTouchpad touchpad, MotionEvent event) {
        try {
            touchpad.handleFingerEvent(event);
        } finally {
            event.recycle();
        }
    }

    @Test
    public void onlyAndroid17RawPadClicksBypassTheMouse() {
        for (int action : new int[]{MotionEvent.ACTION_BUTTON_PRESS, MotionEvent.ACTION_BUTTON_RELEASE}) {
            assertFalse(GamePhysicalTouchpad.isCapturedClick(36, action, MotionEvent.BUTTON_PRIMARY));
            assertTrue(GamePhysicalTouchpad.isCapturedClick(37, action, MotionEvent.BUTTON_PRIMARY));
            assertTrue(GamePhysicalTouchpad.isCapturedClick(37, action, MotionEvent.BUTTON_SECONDARY));
            assertTrue(GamePhysicalTouchpad.isCapturedClick(37, action, MotionEvent.BUTTON_TERTIARY));
            assertFalse(GamePhysicalTouchpad.isCapturedClick(37, action, MotionEvent.BUTTON_BACK));
        }
        assertFalse(GamePhysicalTouchpad.isCapturedClick(37, MotionEvent.ACTION_MOVE, 0));
        assertTrue(GamePhysicalTouchpad.inRightButtonArea(.9f, .9f));
        assertFalse(GamePhysicalTouchpad.inRightButtonArea(.9f, .5f));
        assertFalse(GamePhysicalTouchpad.inRightButtonArea(.3f, .9f));
    }

    @Test
    public void capturedClickDoesNotAlsoTapAndReleasesOnCaptureLoss() {
        for (int fingers : new int[]{1, 2}) {
            for (int button : new int[]{MotionEvent.BUTTON_PRIMARY, MotionEvent.BUTTON_SECONDARY}) {
                RecordingConnection connection = new RecordingConnection();
                Game game = game(connection);
                game.inputCaptureProvider.enableCapture();
                GamePhysicalTouchpad pad = new GamePhysicalTouchpad(game);
                pad.initializeContexts();
                int[] one = {0}, ids = fingers == 2 ? new int[]{0, 1} : one;
                float[][] first = {{50, 50}}, points = fingers == 2 ? new float[][]{{50, 50}, {80, 50}} : first;
                sendPhysicalTouchpad(pad, touchpadMotion(MotionEvent.ACTION_DOWN, 0, 1000, one, first));
                if (fingers == 2) {
                    sendPhysicalTouchpad(pad, touchpadMotion(MotionEvent.ACTION_POINTER_DOWN, 1, 1010, ids, points));
                }
                MotionEvent press = touchpadMotion(MotionEvent.ACTION_BUTTON_PRESS, 0, 1020, ids, points, button);
                MotionEvent release = touchpadMotion(MotionEvent.ACTION_BUTTON_RELEASE, 0, 1030, ids, points);
                try {
                    pad.handleCapturedClick(press);
                    pad.handleCapturedClick(release);
                    if (fingers == 2) {
                        sendPhysicalTouchpad(pad, touchpadMotion(MotionEvent.ACTION_POINTER_UP, 1, 1040, ids, points));
                    }
                    sendPhysicalTouchpad(pad, touchpadMotion(MotionEvent.ACTION_UP, 0, 1050, one, first));
                    String expected = fingers == 2 || button == MotionEvent.BUTTON_SECONDARY ? "3" : "1";
                    assertEquals(Arrays.asList(expected + ":down", expected + ":up"), connection.mouseButtons);
                    connection.mouseButtons.clear();
                    pad.handleCapturedClick(press);
                    pad.cancelTouchpad();
                    pad.handleCapturedClick(release);
                    assertEquals(Arrays.asList(expected + ":down", expected + ":up"), connection.mouseButtons);
                } finally {
                    press.recycle();
                    release.recycle();
                }
            }
        }
    }

    private static class PadConnection extends RecordingConnection {
        final List<Integer> contacts = new ArrayList<>();
        @Override public int touchpadTransport() { return 1; }
        @Override public int sendTouchpadFrame(int dev, int[] ids, float[] xs, float[] ys, float[] ps,
                                               int count, boolean click, short w, short h) {
            assertFalse(click);
            contacts.add(count);
            return 0;
        }
        @Override public int cancelTouchpad() { contacts.add(0); return 0; }
    }

    @Test
    public void explicitPadButtonsReleaseOnceOnUpCancelDisconnectOrFocusLoss() {
        for (boolean nativeMode : new boolean[]{false, true}) {
            for (int button : new int[]{MotionEvent.BUTTON_SECONDARY, MotionEvent.BUTTON_TERTIARY}) {
                for (String end : new String[]{"up", "cancel", "disconnect", "focus"}) {
                    PadConnection connection = new PadConnection();
                    Game game = game(connection);
                    game.prefConfig.nativeTouchpad = nativeMode;
                    game.inputCaptureProvider.enableCapture();
                    GamePhysicalTouchpad pad = ReflectionHelpers.getField(game.touchInput, "physicalTouchpad");
                    pad.initializeContexts();
                    int[] ids = {0};
                    float[][] points = {{50, 50}};
                    MotionEvent press = touchpadMotion(MotionEvent.ACTION_BUTTON_PRESS, 0, 1000, ids, points, button);
                    MotionEvent release = touchpadMotion(MotionEvent.ACTION_BUTTON_RELEASE, 0, 1010, ids, points);
                    try {
                        pad.handleCapturedClick(press);
                        String expected = button == MotionEvent.BUTTON_SECONDARY ? "3" : "2";
                        assertEquals(Arrays.asList(expected + ":down"), connection.mouseButtons);
                        switch (end) {
                            case "up": pad.handleCapturedClick(release); break;
                            case "cancel": sendPhysicalTouchpad(pad, touchpadMotion(MotionEvent.ACTION_CANCEL, 0, 1010, ids, points)); break;
                            case "disconnect": pad.cancelIfDisconnected(); break;
                            case "focus": game.touchInput.cancelTouchInput(); break;
                        }
                        assertEquals(end, Arrays.asList(expected + ":down", expected + ":up"), connection.mouseButtons);
                        if (nativeMode) assertEquals(Arrays.asList(1, end.equals("up") ? 1 : 0), connection.contacts);
                        pad.cancelTouchpad();
                        pad.handleCapturedClick(release);
                        assertEquals(2, connection.mouseButtons.size());
                        if (nativeMode) assertEquals(Integer.valueOf(0), connection.contacts.get(connection.contacts.size() - 1));
                    } finally {
                        press.recycle();
                        release.recycle();
                    }
                }
            }
        }
    }

    @Test
    public void nativeTwoFingerTapLeavesTheRightClickToWindows() {
        PadConnection connection = new PadConnection();
        Game game = game(connection);
        game.prefConfig.nativeTouchpad = true;
        game.inputCaptureProvider.enableCapture();
        GamePhysicalTouchpad pad = new GamePhysicalTouchpad(game);
        int[] one = {0}, two = {0, 1};
        float[][] first = {{20, 50}}, both = {{20, 50}, {80, 50}};
        sendPhysicalTouchpad(pad, touchpadMotion(MotionEvent.ACTION_DOWN, 0, 1000, one, first));
        sendPhysicalTouchpad(pad, touchpadMotion(MotionEvent.ACTION_POINTER_DOWN, 1, 1010, two, both));
        sendPhysicalTouchpad(pad, touchpadMotion(MotionEvent.ACTION_POINTER_UP, 1, 1020, two, both));
        sendPhysicalTouchpad(pad, touchpadMotion(MotionEvent.ACTION_UP, 0, 1030, one, first));
        assertEquals(Arrays.asList(1, 2, 1, 0), connection.contacts);
        assertTrue(connection.mouseButtons.isEmpty());
    }

    @Test
    public void nativePadSendsPinchAndClickTogetherAndCancelsHeldContacts() {
        List<String> frames = new ArrayList<>();
        RecordingConnection connection = new RecordingConnection() {
            @Override public int touchpadTransport() { return 1; }
            @Override public int sendTouchpadFrame(int dev, int[] ids, float[] xs, float[] ys, float[] ps,
                                                   int count, boolean click, short w, short h) {
                frames.add(count + ":" + Math.round(100 * (xs[1] - xs[0])) + ":" + click);
                return 0;
            }
            @Override public int cancelTouchpad() { frames.add("cancel"); return 0; }
        };
        Game game = game(connection);
        game.inputCaptureProvider.enableCapture();
        game.prefConfig.nativeTouchpad = true;
        GamePhysicalTouchpad pad = new GamePhysicalTouchpad(game);
        ReflectionHelpers.setField(pad, "nativeRangeDeviceId", 0);
        ReflectionHelpers.setField(pad, "nativeXMax", 100f);
        ReflectionHelpers.setField(pad, "nativeYMax", 100f);
        int[] ids = {3, 5};
        float[][] apart = {{10, 50}, {90, 50}};
        sendPhysicalTouchpad(pad, touchpadMotion(MotionEvent.ACTION_MOVE, 0, 1000, ids,
                new float[][]{{40, 50}, {60, 50}}));
        MotionEvent press = touchpadMotion(MotionEvent.ACTION_BUTTON_PRESS, 0, 1010, ids, apart, MotionEvent.BUTTON_PRIMARY);
        try {
            pad.handleCapturedClick(press);
        } finally {
            press.recycle();
        }
        pad.cancelTouchpad();
        pad.cancelTouchpad();
        assertEquals(Arrays.asList("2:20:false", "2:80:true", "cancel"), frames);
        assertTrue(connection.mouseButtons.isEmpty());
    }

    @Test
    public void liftingAThirdFingerDoesNotJumpThePhysicalTouchpad() {
        for (int firstLift : new int[] {0, 1}) {
            RecordingConnection connection = new RecordingConnection();
            Game game = game(connection);
            PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
            prefs.nativeTouchpad = false;
            // A bare settings object has 0 here, and every scroll would be 0.
            prefs.mouseSpeed = 100;
            ReflectionHelpers.setField(game, "inputCaptureProvider", new InputCaptureProvider() {
                @Override public boolean isCapturingActive() { return true; }
            });
            GamePhysicalTouchpad touchpad = new GamePhysicalTouchpad(game);
            touchpad.initializeContexts();
            float[] a = {200, 150}, b = {200, 250}, c = {200, 350};
            sendPhysicalTouchpad(touchpad, touchpadMotion(MotionEvent.ACTION_DOWN, 0, 1010,
                    new int[] {0}, new float[][] {a}));
            sendPhysicalTouchpad(touchpad, touchpadMotion(MotionEvent.ACTION_POINTER_DOWN, 1, 1010,
                    new int[] {0, 1}, new float[][] {a, b}));
            sendPhysicalTouchpad(touchpad, touchpadMotion(MotionEvent.ACTION_POINTER_DOWN, 2, 1010,
                    new int[] {0, 1, 2}, new float[][] {a, b, c}));
            sendPhysicalTouchpad(touchpad, touchpadMotion(MotionEvent.ACTION_POINTER_UP, firstLift, 1400,
                    new int[] {0, 1, 2}, new float[][] {a, b, c}));
            int[] restIds;
            float[][] rest;
            if (firstLift == 0) {
                restIds = new int[] {1, 2};
                rest = new float[][] {b, c};
            } else {
                restIds = new int[] {0, 2};
                rest = new float[][] {a, c};
            }
            float[][] moved = new float[][] {
                    {rest[0][0], rest[0][1] + 40},
                    {rest[1][0], rest[1][1] + 40}
            };
            sendPhysicalTouchpad(touchpad, touchpadMotion(MotionEvent.ACTION_MOVE, 0, 1420,
                    restIds, moved));
            int total = 0;
            for (short amount : connection.vScrolls) total += Math.abs(amount);
            assertTrue("first lift " + firstLift + " scrolled " + total, total > 0 && total <= 2);
        }
    }

    @Test
    public void trackpadSwapAxisAndSensitivityApplyToCompositeMouseRelativeEvents() {
        int composite = InputDevice.SOURCE_MOUSE_RELATIVE | InputDevice.SOURCE_TOUCHPAD;
        RecordingConnection connection = new RecordingConnection();
        Game game = Robolectric.buildActivity(Game.class).get();
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.mouseSpeed = 100;
        prefs.trackpadSwapAxis = true;
        prefs.trackpadSensitivityX = -100;
        prefs.trackpadSensitivityY = 100;
        ReflectionHelpers.setField(game, "conn", connection);
        ReflectionHelpers.setField(game, "prefConfig", prefs);
        ReflectionHelpers.setField(game, "inputCaptureProvider", new InputCaptureProvider() {
            @Override public boolean isCapturingActive() { return true; }
            @Override public boolean eventHasRelativeMouseAxes(MotionEvent e) { return true; }
            @Override public float getRelativeAxisX(MotionEvent e) { return e.getAxisValue(MotionEvent.AXIS_RELATIVE_X); }
            @Override public float getRelativeAxisY(MotionEvent e) { return e.getAxisValue(MotionEvent.AXIS_RELATIVE_Y); }
        });
        ReflectionHelpers.setField(game, "grabbedInput", true);
        ReflectionHelpers.setField(game, "connected", true);
        GameMouseInput mouse = new GameMouseInput(game);
        GamePhysicalTouchpad touchpad = new GamePhysicalTouchpad(game);

        MotionEvent.PointerProperties[] props = {new MotionEvent.PointerProperties()};
        props[0].id = 0;
        props[0].toolType = MotionEvent.TOOL_TYPE_FINGER;
        MotionEvent.PointerCoords[] coords = {new MotionEvent.PointerCoords()};
        coords[0].setAxisValue(MotionEvent.AXIS_RELATIVE_X, 14f);
        coords[0].setAxisValue(MotionEvent.AXIS_RELATIVE_Y, -9f);
        MotionEvent move = MotionEvent.obtain(1000, 1000, MotionEvent.ACTION_MOVE, 1, props, coords,
                0, 0, 1, 1, 0, 0, composite, 0);
        try {
            mouse.handleMouseOrStylusEvent(null, move, composite, touchpad);
            assertEquals(1, connection.moves.size());
            // Swapped: (rawY = -9, rawX = 14); X inverted (-100%): (+9, +14).
            assertArrayEquals(new int[] {9, 14}, connection.moves.get(0));
        } finally {
            move.recycle();
        }

        // Scrolling turns with the axes (nightjar#250).
        coords[0].setAxisValue(MotionEvent.AXIS_RELATIVE_X, 0f);
        coords[0].setAxisValue(MotionEvent.AXIS_RELATIVE_Y, 0f);
        coords[0].setAxisValue(MotionEvent.AXIS_VSCROLL, 1f);
        MotionEvent scroll = MotionEvent.obtain(1000, 1010, MotionEvent.ACTION_SCROLL, 1, props, coords,
                0, 0, 1, 1, 0, 0, composite, 0);
        try {
            mouse.handleMouseOrStylusEvent(null, scroll, composite, touchpad);
            assertTrue(connection.vScrolls.isEmpty());
            assertEquals(Arrays.asList((short) 120), connection.hScrolls);
        } finally {
            scroll.recycle();
        }
    }

    @Test
    public void externalMouseClassifierRejectsCompositeTouchscreensStylusesGamepadsAndLizardMode() {
        // Real external USB/Bluetooth mouse is accepted.
        assertTrue(GameMouseInput.isExternalMouseCandidate(false, true, InputDevice.SOURCE_MOUSE, false));
        assertTrue(GameMouseInput.isExternalMouseCandidate(
                false, true, InputDevice.SOURCE_MOUSE | InputDevice.SOURCE_KEYBOARD, false));

        // Virtual and internal devices are rejected.
        assertFalse(GameMouseInput.isExternalMouseCandidate(true, true, InputDevice.SOURCE_MOUSE, false));
        assertFalse(GameMouseInput.isExternalMouseCandidate(false, false, InputDevice.SOURCE_MOUSE, false));

        // Samsung One UI composite touchscreen (`sec_touchpad`: SOURCE_TOUCHSCREEN | SOURCE_KEYBOARD | SOURCE_MOUSE).
        assertFalse(GameMouseInput.isExternalMouseCandidate(
                false, true, InputDevice.SOURCE_TOUCHSCREEN | InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_MOUSE, false));
        // Samsung S-Pen / Bluetooth stylus advertising SOURCE_MOUSE.
        assertFalse(GameMouseInput.isExternalMouseCandidate(
                false, true, InputDevice.SOURCE_STYLUS | InputDevice.SOURCE_MOUSE, false));
        assertFalse(GameMouseInput.isExternalMouseCandidate(
                false, true, InputDevice.SOURCE_BLUETOOTH_STYLUS | InputDevice.SOURCE_MOUSE, false));
        // DualSense / DS4 gamepad touchpad advertising SOURCE_MOUSE alongside gamepad/joystick.
        assertFalse(GameMouseInput.isExternalMouseCandidate(
                false, true, InputDevice.SOURCE_GAMEPAD | InputDevice.SOURCE_JOYSTICK | InputDevice.SOURCE_MOUSE, false));
        // Steam Controller lizard-mode mouse.
        assertFalse(GameMouseInput.isExternalMouseCandidate(
                false, true, InputDevice.SOURCE_MOUSE, true));
        // OEM kernel uinput virtual mouse (e.g. Retroid Pocket Virtual Mouse, nightjar#262).
        assertFalse(GameMouseInput.isExternalMouseCandidate(
                false, true, InputDevice.SOURCE_MOUSE, false, "Retroid Pocket Virtual Mouse"));
        assertFalse(GameMouseInput.isExternalMouseCandidate(
                false, true, InputDevice.SOURCE_MOUSE, false, "OEM Virtual Pointer"));
        assertTrue(GameMouseInput.isExternalMouseCandidate(
                false, true, InputDevice.SOURCE_MOUSE, false, "Logitech G Pro Wireless"));
    }

    @Test
    public void touchOnlyTrackpadDoesNotActivatePhysicalMouseUntilRealMouseEventArrives() {
        RecordingConnection connection = new RecordingConnection();
        Game game = game(connection);
        PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
        prefs.localMouseCursor = true;
        prefs.mouseMode = com.limelight.preferences.MouseModeChoice.AUTOMATIC;
        android.view.View streamView = new android.view.View(game);
        streamView.layout(0, 0, 1920, 1080);
        com.limelight.ui.LocalCursorView cursorView = new com.limelight.ui.LocalCursorView(game);
        com.limelight.binding.input.touch.TrackpadPointer pointer =
                new com.limelight.binding.input.touch.TrackpadPointer(connection, streamView, cursorView, false, null, null);
        ReflectionHelpers.setField(game, "trackpadPointer", pointer);

        // Before any real physical mouse event arrives, physicalMouseActive is false and
        // mouseLocalCursor stays off (so host OS cursor stays composited in Trackpad mode).
        assertFalse(game.touchInput.physicalMouseActive());
        GameFingerTouchHandler fingerTouch = ReflectionHelpers.getField(game.touchInput, "fingerTouch");
        fingerTouch.syncMouseLocalCursor();
        assertFalse(pointer.isMouseLocalCursor());

        // Touch LocalCursorView must not be hidden just because grabbedInput is false or an on-screen
        // keyboard/Desktop Controls overlay is open on a touch-only device with no system cursor.
        pointer.setLocalCursor(true);
        ReflectionHelpers.setField(game, "grabbedInput", false);
        game.touchInput.syncCursorVisibility();
        assertEquals(android.view.View.VISIBLE, cursorView.getVisibility());

        // Once a real physical mouse event arrives, physicalMouseActive flips on and engages localMouseCursor,
        // and releasing grab shows Android's system pointer so LocalCursorView hides to prevent double cursors.
        game.touchInput.notePhysicalMouseUsed();
        assertTrue(game.touchInput.physicalMouseActive());
        assertTrue(pointer.isMouseLocalCursor());
        assertEquals(android.view.View.GONE, cursorView.getVisibility());
    }

    @Test
    public void physicalMouseEventGuardFiltersVirtualOemCompositeDevicesAndPassiveHover() {
        // Real external USB/BT mouse movement or click engages physical mouse mode.
        assertTrue(GameMouseInput.isPhysicalMouseEventCandidate(
                MotionEvent.ACTION_MOVE, 0, MotionEvent.TOOL_TYPE_MOUSE,
                true, false, InputDevice.SOURCE_MOUSE, false, "Logitech G Pro Wireless"));
        assertTrue(GameMouseInput.isPhysicalMouseEventCandidate(
                MotionEvent.ACTION_HOVER_MOVE, 0, MotionEvent.TOOL_TYPE_MOUSE,
                true, false, InputDevice.SOURCE_MOUSE, false, "Logitech G Pro Wireless"));
        assertTrue(GameMouseInput.isPhysicalMouseEventCandidate(
                MotionEvent.ACTION_BUTTON_PRESS, MotionEvent.BUTTON_PRIMARY, MotionEvent.TOOL_TYPE_MOUSE,
                true, false, InputDevice.SOURCE_MOUSE, false, "Logitech G Pro Wireless"));

        // Built-in laptop / DeX touchpad (not external) is still accepted.
        assertTrue(GameMouseInput.isPhysicalMouseEventCandidate(
                MotionEvent.ACTION_MOVE, 0, MotionEvent.TOOL_TYPE_FINGER,
                true, false, InputDevice.SOURCE_TOUCHPAD | InputDevice.SOURCE_MOUSE, false, "Samsung Book Cover Touchpad"));

        // Passive ACTION_HOVER_ENTER and ACTION_HOVER_EXIT without buttons are ignored.
        assertFalse(GameMouseInput.isPhysicalMouseEventCandidate(
                MotionEvent.ACTION_HOVER_ENTER, 0, MotionEvent.TOOL_TYPE_MOUSE,
                true, false, InputDevice.SOURCE_MOUSE, false, "Logitech G Pro Wireless"));
        assertFalse(GameMouseInput.isPhysicalMouseEventCandidate(
                MotionEvent.ACTION_HOVER_EXIT, 0, MotionEvent.TOOL_TYPE_MOUSE,
                true, false, InputDevice.SOURCE_MOUSE, false, "Logitech G Pro Wireless"));

        // OEM uinput virtual mouse, Android virtual device, composite touchscreen, gamepad, and stylus are rejected.
        assertFalse(GameMouseInput.isPhysicalMouseEventCandidate(
                MotionEvent.ACTION_MOVE, 0, MotionEvent.TOOL_TYPE_MOUSE,
                true, false, InputDevice.SOURCE_MOUSE, false, "Retroid Pocket Virtual Mouse"));
        assertFalse(GameMouseInput.isPhysicalMouseEventCandidate(
                MotionEvent.ACTION_MOVE, 0, MotionEvent.TOOL_TYPE_MOUSE,
                true, false, InputDevice.SOURCE_MOUSE, false, "OEM Virtual Pointer"));
        assertFalse(GameMouseInput.isPhysicalMouseEventCandidate(
                MotionEvent.ACTION_MOVE, 0, MotionEvent.TOOL_TYPE_MOUSE,
                true, true, InputDevice.SOURCE_MOUSE, false, "Virtual Mouse"));
        assertFalse(GameMouseInput.isPhysicalMouseEventCandidate(
                MotionEvent.ACTION_MOVE, 0, MotionEvent.TOOL_TYPE_MOUSE,
                true, false, InputDevice.SOURCE_TOUCHSCREEN | InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_MOUSE,
                false, "sec_touchpad"));
        assertFalse(GameMouseInput.isPhysicalMouseEventCandidate(
                MotionEvent.ACTION_MOVE, 0, MotionEvent.TOOL_TYPE_MOUSE,
                true, false, InputDevice.SOURCE_GAMEPAD | InputDevice.SOURCE_MOUSE, false, "Wireless Controller"));
        assertFalse(GameMouseInput.isPhysicalMouseEventCandidate(
                MotionEvent.ACTION_MOVE, 0, MotionEvent.TOOL_TYPE_STYLUS,
                false, false, 0, false, null));
        assertFalse(GameMouseInput.isPhysicalMouseEventCandidate(
                MotionEvent.ACTION_MOVE, 0, MotionEvent.TOOL_TYPE_ERASER,
                false, false, 0, false, null));
    }

    @Test
    public void passiveHoverEnterAndExitDoNotActivatePhysicalMouseMode() {
        RecordingConnection connection = new RecordingConnection();
        Game game = game(connection);
        ReflectionHelpers.setField(game, "inputCaptureProvider", new InputCaptureProvider() {
            @Override public boolean isCapturingActive() { return true; }
        });
        GameMouseInput mouse = new GameMouseInput(game);

        MotionEvent.PointerProperties[] props = {new MotionEvent.PointerProperties()};
        props[0].id = 0;
        props[0].toolType = MotionEvent.TOOL_TYPE_MOUSE;
        MotionEvent.PointerCoords[] coords = {new MotionEvent.PointerCoords()};
        for (int action : new int[] {MotionEvent.ACTION_HOVER_ENTER, MotionEvent.ACTION_HOVER_EXIT}) {
            MotionEvent event = MotionEvent.obtain(1000, 1000, action, 1, props, coords,
                    0, 0, 1, 1, 0, 0, InputDevice.SOURCE_MOUSE, 0);
            try {
                mouse.handleMouseOrStylusEvent(null, event, InputDevice.SOURCE_MOUSE, null);
            } finally {
                event.recycle();
            }
        }
        assertFalse("Passive hover enter/exit must not engage physical mouse mode",
                game.touchInput.physicalMouseActive());

        MotionEvent move = MotionEvent.obtain(1000, 1010, MotionEvent.ACTION_HOVER_MOVE, 1, props, coords,
                0, 0, 1, 1, 0, 0, InputDevice.SOURCE_MOUSE, 0);
        try {
            mouse.handleMouseOrStylusEvent(null, move, InputDevice.SOURCE_MOUSE, null);
        } finally {
            move.recycle();
        }
        assertTrue("Active pointer movement engages physical mouse mode",
                game.touchInput.physicalMouseActive());
    }

    public static class TrackingGame extends Game {
        int backs;
        @Override void onBack(boolean byController) { backs++; }
    }

    private static TrackingGame trackingGame(RecordingConnection connection) {
        TrackingGame game = Robolectric.buildActivity(TrackingGame.class).get();
        ReflectionHelpers.setField(game, "conn", connection);
        ReflectionHelpers.setField(game, "prefConfig", new PreferenceConfiguration());
        ReflectionHelpers.setField(game, "inputCaptureProvider", new InputCaptureProvider() {});
        ReflectionHelpers.setField(game, "grabbedInput", true);
        ReflectionHelpers.setField(game, "connected", true);
        PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
        prefs.backOpensMenu = true;
        return game;
    }

    private static InputDevice inputDevice(int id, String name, int vendorId, int productId,
                                           boolean external, int sources, int keyboardType) {
        InputDevice device = ShadowInputDevice.makeInputDeviceNamed(name);
        ReflectionHelpers.setField(device, "mId", id);
        ReflectionHelpers.setField(device, "mVendorId", vendorId);
        ReflectionHelpers.setField(device, "mProductId", productId);
        ReflectionHelpers.setField(device, "mDescriptor", "test-device-" + id);
        ReflectionHelpers.setField(device, "mIsExternal", external);
        ReflectionHelpers.setField(device, "mSources", sources);
        ReflectionHelpers.setField(device, "mKeyboardType", keyboardType);
        ReflectionHelpers.setField(device, "mMotionRanges", new ArrayList<InputDevice.MotionRange>());
        return device;
    }

    private static KeyEvent keyEvent(int action, int keyCode, int repeat, int source, int flags, InputDevice device) {
        return keyEvent(action, keyCode, repeat, 0, source, flags, device);
    }

    private static KeyEvent keyEvent(int action, int keyCode, int repeat, int scanCode,
                                     int source, int flags, InputDevice device) {
        int deviceId = device != null ? device.getId() : -1;
        KeyEvent event = new KeyEvent(0, 10, action, keyCode, repeat, 0, deviceId, scanCode, flags, source);
        if (device != null) {
            Shadows.shadowOf(event).setDevice(device);
        }
        return event;
    }

    @Test
    public void mouseForwardAndCompositeMouseNavigationKeysAreConsumedWithoutMenuOrDuplicateClicks() {
        // Plain mouse KEYCODE_FORWARD: never synthesizes right-click when mouseNavButtons=false,
        // and forwards BUTTON_X2 when mouseNavButtons=true without a preceding MotionEvent (nightjar#317).
        for (int source : new int[] {InputDevice.SOURCE_MOUSE, InputDevice.SOURCE_MOUSE_RELATIVE}) {
            RecordingConnection connection = new RecordingConnection();
            TrackingGame game = trackingGame(connection);
            PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
            prefs.mouseNavButtons = false;
            KeyEvent down = keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_FORWARD, 0, source, 0, null);
            KeyEvent up = keyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_FORWARD, 0, source, 0, null);
            assertTrue(GameKeyboardInput.isMouseNavigationKeyEvent(down));
            assertTrue(game.handleKeyDown(down));
            assertTrue(game.handleKeyUp(up));
            assertTrue("KEYCODE_FORWARD must never emit right-click when mouseNavButtons is off",
                    connection.mouseButtons.isEmpty());

            prefs.mouseNavButtons = true;
            assertTrue(game.handleKeyDown(down));
            assertTrue(game.handleKeyUp(up));
            assertEquals("Standalone mouse KEYCODE_FORWARD must send BUTTON_X2 when mouseNavButtons is on",
                    Arrays.asList(MouseButtonPacket.BUTTON_X2 + ":down", MouseButtonPacket.BUTTON_X2 + ":up"),
                    connection.mouseButtons);
            assertEquals(0, game.backs);
        }

        // Composite gaming mouse (both non-alphabetic and alphabetic macro mice, e.g. EWEADN E11 Pro)
        // carrying SOURCE_MOUSE | SOURCE_KEYBOARD.
        InputDevice compositeMouse = inputDevice(
                10, "YJX-CHIP EWEADN E11 PRO", 0xa8a5, 0x2255, true,
                InputDevice.SOURCE_MOUSE | InputDevice.SOURCE_KEYBOARD,
                InputDevice.KEYBOARD_TYPE_NON_ALPHABETIC);
        for (int mouseSource : new int[] {InputDevice.SOURCE_MOUSE, InputDevice.SOURCE_MOUSE_RELATIVE}) {
            int source = mouseSource | InputDevice.SOURCE_KEYBOARD;
            RecordingConnection connection = new RecordingConnection();
            TrackingGame game = trackingGame(connection);
            PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
            prefs.mouseNavButtons = true;
            for (int keyCode : new int[] {KeyEvent.KEYCODE_BACK, KeyEvent.KEYCODE_FORWARD}) {
                KeyEvent down = keyEvent(KeyEvent.ACTION_DOWN, keyCode, 0, source, 0, compositeMouse);
                KeyEvent up = keyEvent(KeyEvent.ACTION_UP, keyCode, 0, source, 0, compositeMouse);
                assertTrue(GameKeyboardInput.isMouseNavigationKeyEvent(down));
                assertTrue(game.handleKeyDown(down));
                assertTrue(game.handleKeyUp(up));
            }
            assertEquals("Standalone composite mouse Back/Forward send X1/X2 when mouseNavButtons is on",
                    Arrays.asList(
                            MouseButtonPacket.BUTTON_X1 + ":down",
                            MouseButtonPacket.BUTTON_X1 + ":up",
                            MouseButtonPacket.BUTTON_X2 + ":down",
                            MouseButtonPacket.BUTTON_X2 + ":up"),
                    connection.mouseButtons);
            assertEquals("Composite mouse Back must not open stream menu", 0, game.backs);

            // With mouseNavButtons off, synthetic Back keeps right-click behavior (ignoring repeats) and Forward stays consumed.
            connection.mouseButtons.clear();
            prefs.mouseNavButtons = false;
            assertTrue(game.handleKeyDown(keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 0, source, 0, compositeMouse)));
            assertTrue(game.handleKeyDown(keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 1, source, 0, compositeMouse)));
            assertTrue(game.handleKeyUp(keyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BACK, 0, source, 0, compositeMouse)));
            assertTrue(game.handleKeyDown(keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_FORWARD, 0, source, 0, compositeMouse)));
            assertTrue(game.handleKeyUp(keyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_FORWARD, 0, source, 0, compositeMouse)));
            assertEquals(Arrays.asList(
                    MouseButtonPacket.BUTTON_RIGHT + ":down",
                    MouseButtonPacket.BUTTON_RIGHT + ":up"), connection.mouseButtons);
            assertEquals(0, game.backs);
        }

        // Alphabetic keyboard+touchpad folio must NOT be misclassified as a mouse navigation key.
        InputDevice folio = inputDevice(
                11, "Samsung Book Cover Keyboard", 0x04e8, 0xa021, true,
                InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_MOUSE,
                InputDevice.KEYBOARD_TYPE_ALPHABETIC);
        assertFalse(GameKeyboardInput.isMouseNavigationKeyEvent(
                keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 0,
                        InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_MOUSE, 0, folio)));
        assertFalse(GameKeyboardInput.isMouseNavigationKeyEvent(
                keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_FORWARD, 0,
                        InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_MOUSE, 0, folio)));
        assertFalse(GameKeyboardInput.isMouseConsumerNavigationKeyEvent(
                keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 0,
                        InputDevice.SOURCE_KEYBOARD, 0, folio)));

        // Virtual navigation keys are never classified as mouse navigation keys.
        assertFalse(GameKeyboardInput.isMouseNavigationKeyEvent(
                keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 0,
                        InputDevice.SOURCE_MOUSE, KeyEvent.FLAG_VIRTUAL_HARD_KEY, null)));
    }

    @Test
    public void mouseBackKeyBeforeMotionOnADpadMouseNeverOpensTheMenuOrClicksTwice() {
        // nightjar#343: this primary HID advertises a D-pad and joystick but no gamepad axes.
        InputDevice device = inputDevice(637, "YJX-CHIP EWEADN E11 PRO", 0xa8a5, 0x2255, true,
                InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_DPAD | InputDevice.SOURCE_MOUSE | InputDevice.SOURCE_JOYSTICK,
                InputDevice.KEYBOARD_TYPE_NON_ALPHABETIC);
        for (boolean enabled : new boolean[] {true, false}) {
            RecordingConnection connection = new RecordingConnection();
            TrackingGame game = trackingGame(connection);
            game.prefConfig.mouseNavButtons = enabled;
            game.prefConfig.backOpensMenu = true;
            GameMouseInput mouse = ReflectionHelpers.getField(game.touchInput, "mouseInput");
            assertTrue(game.handleKeyDown(keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 0, InputDevice.SOURCE_MOUSE, 0, device)));
            mouse.handleMouseNavButtons(MotionEvent.ACTION_BUTTON_PRESS, MotionEvent.BUTTON_BACK,
                    MotionEvent.BUTTON_BACK, MotionEvent.BUTTON_BACK);
            mouse.handleMouseNavButtons(MotionEvent.ACTION_BUTTON_RELEASE, MotionEvent.BUTTON_BACK,
                    MotionEvent.BUTTON_BACK, 0);
            assertTrue(game.handleKeyUp(keyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BACK, 0, InputDevice.SOURCE_MOUSE, 0, device)));
            assertEquals("a mouse button is not the remote's Back key", 0, game.backs);
            byte button = enabled ? MouseButtonPacket.BUTTON_X1 : MouseButtonPacket.BUTTON_RIGHT;
            assertEquals(Arrays.asList(button + ":down", button + ":up"), connection.mouseButtons);
        }
    }

    @Test
    public void mouseSecondaryHidConsumerBackAndForwardSendX1AndX2WhenMouseNavButtonsEnabled() {
        RecordingConnection connection = new RecordingConnection();
        TrackingGame game = trackingGame(connection);
        PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
        prefs.mouseNavButtons = true;

        // Primary pointer interface of composite 2.4GHz mouse (switched to SOURCE_MOUSE_RELATIVE under pointer capture).
        InputDevice mousePointer = inputDevice(
                20, "YJX-CHIP EWEADN E11 PRO", 0xa8a5, 0x2255, true,
                InputDevice.SOURCE_MOUSE_RELATIVE,
                InputDevice.KEYBOARD_TYPE_NONE);
        Shadows.shadowOf((InputManager) RuntimeEnvironment.getApplication().getSystemService(Context.INPUT_SERVICE))
                .addInputDevice(mousePointer);

        // Secondary non-alphabetic HID consumer interface on the same dongle sending Back/Forward as SOURCE_KEYBOARD.
        InputDevice mouseConsumer = inputDevice(
                21, "YJX-CHIP EWEADN E11 PRO Consumer Control", 0xa8a5, 0x2255, true,
                InputDevice.SOURCE_KEYBOARD,
                InputDevice.KEYBOARD_TYPE_NON_ALPHABETIC);

        KeyEvent backDown = keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 0, InputDevice.SOURCE_KEYBOARD, 0, mouseConsumer);
        KeyEvent backRepeat = keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 1, InputDevice.SOURCE_KEYBOARD, 0, mouseConsumer);
        KeyEvent backUp = keyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BACK, 0, InputDevice.SOURCE_KEYBOARD, 0, mouseConsumer);
        KeyEvent fwdDown = keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_FORWARD, 0, InputDevice.SOURCE_KEYBOARD, 0, mouseConsumer);
        KeyEvent fwdRepeat = keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_FORWARD, 1, InputDevice.SOURCE_KEYBOARD, 0, mouseConsumer);
        KeyEvent fwdUp = keyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_FORWARD, 0, InputDevice.SOURCE_KEYBOARD, 0, mouseConsumer);

        assertFalse(GameKeyboardInput.isMouseNavigationKeyEvent(backDown));
        assertTrue(GameKeyboardInput.isMouseConsumerNavigationKeyEvent(backDown));
        assertTrue(GameKeyboardInput.isMouseConsumerNavigationKeyEvent(fwdDown));

        assertTrue(game.handleKeyDown(backDown));
        assertTrue(game.handleKeyDown(backRepeat));
        assertTrue(game.handleKeyUp(backUp));
        assertTrue(game.handleKeyDown(fwdDown));
        assertTrue(game.handleKeyDown(fwdRepeat));
        assertTrue(game.handleKeyUp(fwdUp));

        assertEquals(Arrays.asList(
                MouseButtonPacket.BUTTON_X1 + ":down",
                MouseButtonPacket.BUTTON_X1 + ":up",
                MouseButtonPacket.BUTTON_X2 + ":down",
                MouseButtonPacket.BUTTON_X2 + ":up"), connection.mouseButtons);
        assertEquals("Mouse consumer Back must not open stream menu", 0, game.backs);

        // When ungrabbed, consumer Back/Forward stay consumed locally without forwarding clicks.
        connection.mouseButtons.clear();
        ReflectionHelpers.setField(game, "grabbedInput", false);
        assertTrue(game.handleKeyDown(backDown));
        assertTrue(game.handleKeyUp(backUp));
        assertTrue(game.handleKeyDown(fwdDown));
        assertTrue(game.handleKeyUp(fwdUp));
        assertTrue(connection.mouseButtons.isEmpty());
        assertEquals(0, game.backs);

        // Separate KEYBOARD_TYPE_ALPHABETIC devices sharing a VID:PID with a mouse (e.g., wireless
        // keyboard+mouse combo dongles) must NOT be hijacked as mouse side buttons, and KEY_ESC
        // (scanCode=1) must never be misclassified even on a SOURCE_MOUSE composite device.
        InputDevice comboAlphabetic = inputDevice(
                22, "Logitech Wireless Keyboard", 0xa8a5, 0x2255, true,
                InputDevice.SOURCE_KEYBOARD, InputDevice.KEYBOARD_TYPE_ALPHABETIC);
        assertFalse("Wireless combo alphabetic keyboard sharing mouse VID:PID must not be hijacked as mouse X1",
                GameKeyboardInput.isMouseConsumerNavigationKeyEvent(
                        keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 0, 158,
                                InputDevice.SOURCE_KEYBOARD, 0, comboAlphabetic)));
        assertFalse("Keyboard KEY_ESC (scanCode=1) on composite mouse must never be misclassified as a side button",
                GameKeyboardInput.isMouseNavigationKeyEvent(
                        keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 0, 1,
                                InputDevice.SOURCE_MOUSE | InputDevice.SOURCE_KEYBOARD, 0,
                                inputDevice(30, "YJX-CHIP EWEADN E11 PRO", 0xa8a5, 0x2255, true,
                                        InputDevice.SOURCE_MOUSE | InputDevice.SOURCE_KEYBOARD,
                                        InputDevice.KEYBOARD_TYPE_ALPHABETIC))));

        InputDevice standaloneKeyboard = inputDevice(
                29, "USB Mechanical Keyboard", 0x1234, 0x5678, true,
                InputDevice.SOURCE_KEYBOARD, InputDevice.KEYBOARD_TYPE_ALPHABETIC);
        InputDevice tvRemote = inputDevice(
                23, "TV Remote", 0xa8a5, 0x2255, true,
                InputDevice.SOURCE_DPAD | InputDevice.SOURCE_KEYBOARD, InputDevice.KEYBOARD_TYPE_NON_ALPHABETIC);
        InputDevice gamepad = inputDevice(
                24, "Gamepad", 0xa8a5, 0x2255, true,
                InputDevice.SOURCE_GAMEPAD | InputDevice.SOURCE_KEYBOARD, InputDevice.KEYBOARD_TYPE_NON_ALPHABETIC);
        InputDevice handheldKeys = inputDevice(
                25, "gpio-keys", 0, 0, false,
                InputDevice.SOURCE_KEYBOARD, InputDevice.KEYBOARD_TYPE_NON_ALPHABETIC);
        InputDevice unrelatedConsumer = inputDevice(
                26, "Media Keypad", 0x1111, 0x2222, true,
                InputDevice.SOURCE_KEYBOARD, InputDevice.KEYBOARD_TYPE_NON_ALPHABETIC);

        for (InputDevice excluded : new InputDevice[] {
                standaloneKeyboard, tvRemote, gamepad, handheldKeys, unrelatedConsumer}) {
            assertFalse("Must not classify " + excluded.getName() + " as mouse consumer interface",
                    GameKeyboardInput.isMouseConsumerNavigationKeyEvent(
                            keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 0,
                                    InputDevice.SOURCE_KEYBOARD, 0, excluded)));
        }
        assertFalse(GameKeyboardInput.isMouseConsumerNavigationKeyEvent(
                keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 0,
                        InputDevice.SOURCE_KEYBOARD, KeyEvent.FLAG_VIRTUAL_HARD_KEY, mouseConsumer)));

        // Keyboard+touchpad folio exposing a SOURCE_MOUSE touchpad and a separate non-alphabetic
        // consumer-key interface on the same VID:PID must NOT be treated as mouse side buttons.
        InputDevice folioTouchpad = inputDevice(
                27, "Samsung Book Cover Keyboard Touchpad", 0x04e8, 0xa022, true,
                InputDevice.SOURCE_MOUSE | InputDevice.SOURCE_TOUCHPAD,
                InputDevice.KEYBOARD_TYPE_NONE);
        Shadows.shadowOf((InputManager) RuntimeEnvironment.getApplication().getSystemService(Context.INPUT_SERVICE))
                .addInputDevice(folioTouchpad);
        InputDevice folioConsumer = inputDevice(
                28, "Samsung Book Cover Keyboard Consumer Control", 0x04e8, 0xa022, true,
                InputDevice.SOURCE_KEYBOARD,
                InputDevice.KEYBOARD_TYPE_NON_ALPHABETIC);
        assertFalse("Folio consumer keys sharing VID:PID with a touchpad must not map to mouse X1/X2",
                GameKeyboardInput.isMouseConsumerNavigationKeyEvent(
                        keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 0,
                                InputDevice.SOURCE_KEYBOARD, 0, folioConsumer)));
    }

    @Test
    public void compositeAlphabeticMouseSideButtonsAndMotionKeyDedupPreventDoubleClicksAndMenu() {
        RecordingConnection connection = new RecordingConnection();
        TrackingGame game = trackingGame(connection);
        PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
        prefs.mouseNavButtons = true;
        ReflectionHelpers.setField(game, "inputCaptureProvider", new InputCaptureProvider() {
            @Override public boolean isCapturingActive() { return true; }
        });

        // Android 16 composite gaming mouse reporting KEYBOARD_TYPE_ALPHABETIC alongside SOURCE_MOUSE.
        InputDevice alphabeticMouse = inputDevice(
                30, "Logitech G502 X", 0x046d, 0xc099, true,
                InputDevice.SOURCE_MOUSE | InputDevice.SOURCE_KEYBOARD,
                InputDevice.KEYBOARD_TYPE_ALPHABETIC);
        KeyEvent backMouseKey = keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 0,
                InputDevice.SOURCE_MOUSE | InputDevice.SOURCE_KEYBOARD, 0, alphabeticMouse);
        KeyEvent fwdMouseKey = keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_FORWARD, 0,
                InputDevice.SOURCE_MOUSE | InputDevice.SOURCE_KEYBOARD, 0, alphabeticMouse);
        assertTrue("Composite KEYBOARD_TYPE_ALPHABETIC mouse must be recognized",
                GameKeyboardInput.isMouseNavigationKeyEvent(backMouseKey));
        assertTrue("Composite KEYBOARD_TYPE_ALPHABETIC mouse Forward must be recognized",
                GameKeyboardInput.isMouseNavigationKeyEvent(fwdMouseKey));

        // Standalone KEYCODE_FORWARD without preceding MotionEvent sends BUTTON_X2 directly.
        assertTrue(game.handleKeyDown(fwdMouseKey));
        assertTrue(game.handleKeyUp(keyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_FORWARD, 0,
                InputDevice.SOURCE_MOUSE | InputDevice.SOURCE_KEYBOARD, 0, alphabeticMouse)));
        assertEquals(Arrays.asList(
                MouseButtonPacket.BUTTON_X2 + ":down",
                MouseButtonPacket.BUTTON_X2 + ":up"), connection.mouseButtons);
        connection.mouseButtons.clear();

        // MotionEvent BUTTON_BACK followed immediately by paired synthetic KEYCODE_BACK variants
        // (FLAG_FALLBACK, null device, virtual device, uinput_nav) must send X1 once and never open menu.
        GameMouseInput mouse = new GameMouseInput(game);
        mouseEvent(mouse, MotionEvent.ACTION_BUTTON_PRESS, MotionEvent.BUTTON_BACK);

        InputDevice uinputNav = inputDevice(
                31, "uinput_nav", 0, 0, false,
                InputDevice.SOURCE_KEYBOARD, InputDevice.KEYBOARD_TYPE_NON_ALPHABETIC);
        InputDevice virtualDev = inputDevice(
                -1, "Virtual", 0, 0, false,
                InputDevice.SOURCE_KEYBOARD, InputDevice.KEYBOARD_TYPE_NON_ALPHABETIC);
        KeyEvent[] pairedDowns = new KeyEvent[] {
                keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 0, InputDevice.SOURCE_KEYBOARD, KeyEvent.FLAG_FALLBACK, null),
                keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 0, InputDevice.SOURCE_KEYBOARD, 0, null),
                keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 0, InputDevice.SOURCE_KEYBOARD, 0, virtualDev),
                keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 0, InputDevice.SOURCE_KEYBOARD, 0, uinputNav),
                backMouseKey,
        };
        for (KeyEvent synthetic : pairedDowns) {
            assertTrue("Paired synthetic KEYCODE_BACK must be deduped", game.handleKeyDown(synthetic));
        }
        mouseEvent(mouse, MotionEvent.ACTION_BUTTON_RELEASE, 0);
        assertTrue(game.handleKeyUp(keyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BACK, 0,
                InputDevice.SOURCE_KEYBOARD, KeyEvent.FLAG_FALLBACK, uinputNav)));

        assertEquals("MotionEvent BUTTON_BACK + paired synthetic KEYCODE_BACK must emit exactly one X1 click",
                Arrays.asList(MouseButtonPacket.BUTTON_X1 + ":down", MouseButtonPacket.BUTTON_X1 + ":up"),
                connection.mouseButtons);
        assertEquals("Deduped synthetic Back must never open stream menu", 0, game.backs);

        // ACTION_BUTTON_PRESS/RELEASE carrying actionButton with buttonState=0 must still send X2 and dedup.
        connection.mouseButtons.clear();
        assertTrue(mouse.handleMouseNavButtons(MotionEvent.ACTION_BUTTON_PRESS, MotionEvent.BUTTON_FORWARD, 0, 0));
        assertTrue(game.handleKeyDown(fwdMouseKey));
        assertTrue(mouse.handleMouseNavButtons(MotionEvent.ACTION_BUTTON_RELEASE, MotionEvent.BUTTON_FORWARD, 0, 0));
        assertTrue(game.handleKeyUp(keyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_FORWARD, 0,
                InputDevice.SOURCE_MOUSE | InputDevice.SOURCE_KEYBOARD, 0, alphabeticMouse)));
        assertEquals(Arrays.asList(
                MouseButtonPacket.BUTTON_X2 + ":down",
                MouseButtonPacket.BUTTON_X2 + ":up"), connection.mouseButtons);

        // Once the dedup window expires, normal device-null Back still opens the stream menu.
        ShadowSystemClock.advanceBy(Duration.ofMillis(GameKeyboardInput.MOUSE_NAV_DEDUP_WINDOW_MS + 50));
        assertTrue(game.handleKeyDown(keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 0,
                InputDevice.SOURCE_KEYBOARD, 0, null)));
        assertTrue(game.handleKeyUp(keyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BACK, 0,
                InputDevice.SOURCE_KEYBOARD, 0, null)));
        assertEquals(1, game.backs);
    }

    @Test
    public void alphabeticMouseConsumerBackNeverOpensStreamMenu() {
        // nightjar#343: a 2.4 GHz mouse whose consumer interface reports KEYBOARD_TYPE_ALPHABETIC
        // (EWEADN E11 PRO on Android 16) is not classified as a mouse navigation key, so its
        // KEYCODE_BACK reached the physical-Back menu handler and opened the stream menu even
        // though the MotionEvent path had already sent X1 to the host.
        for (boolean navButtons : new boolean[] {true, false}) {
            RecordingConnection connection = new RecordingConnection();
            TrackingGame game = trackingGame(connection);
            PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
            prefs.mouseNavButtons = navButtons;

            InputDevice mousePointer = inputDevice(
                    40, "YJX-CHIP EWEADN E11 PRO", 0xa8a5, 0x2255, true,
                    InputDevice.SOURCE_MOUSE_RELATIVE, InputDevice.KEYBOARD_TYPE_NONE);
            Shadows.shadowOf((InputManager) RuntimeEnvironment.getApplication()
                    .getSystemService(Context.INPUT_SERVICE)).addInputDevice(mousePointer);
            InputDevice alphabeticConsumer = inputDevice(
                    41, "YJX-CHIP EWEADN E11 PRO Consumer Control", 0xa8a5, 0x2255, true,
                    InputDevice.SOURCE_KEYBOARD, InputDevice.KEYBOARD_TYPE_ALPHABETIC);

            assertFalse(GameKeyboardInput.isMouseConsumerNavigationKeyEvent(
                    keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 0,
                            InputDevice.SOURCE_KEYBOARD, 0, alphabeticConsumer)));
            assertTrue(game.handleKeyDown(keyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, 0,
                    InputDevice.SOURCE_KEYBOARD, 0, alphabeticConsumer)));
            assertTrue(game.handleKeyUp(keyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BACK, 0,
                    InputDevice.SOURCE_KEYBOARD, 0, alphabeticConsumer)));
            assertEquals("Mouse consumer Back must never open the stream menu (navButtons="
                    + navButtons + ")", 0, game.backs);
        }
    }

    @Test
    public void capturedCompositeAndDexHardwareMiceEngageLocalMouseCursor() {
        // Pointer-captured SOURCE_MOUSE_RELATIVE events from composite gaming mice, touch/stylus
        // composite mice, or OS-routed virtual pointers engage physical mouse mode (nightjar#378).
        assertTrue(GameMouseInput.isPhysicalMouseEventCandidate(
                InputDevice.SOURCE_MOUSE_RELATIVE, MotionEvent.ACTION_MOVE, 0, MotionEvent.TOOL_TYPE_UNKNOWN,
                true, false, true,
                InputDevice.SOURCE_MOUSE_RELATIVE | InputDevice.SOURCE_JOYSTICK,
                false, false, "Razer Viper V3 Pro"));
        assertTrue(GameMouseInput.isPhysicalMouseEventCandidate(
                InputDevice.SOURCE_MOUSE_RELATIVE, MotionEvent.ACTION_MOVE, 0, MotionEvent.TOOL_TYPE_MOUSE,
                true, false, true,
                InputDevice.SOURCE_MOUSE_RELATIVE | InputDevice.SOURCE_GAMEPAD,
                false, false, "Logitech G502 X"));
        assertTrue(GameMouseInput.isPhysicalMouseEventCandidate(
                InputDevice.SOURCE_MOUSE_RELATIVE, MotionEvent.ACTION_MOVE, 0, MotionEvent.TOOL_TYPE_UNKNOWN,
                true, false, true,
                InputDevice.SOURCE_MOUSE_RELATIVE | InputDevice.SOURCE_TOUCHSCREEN | InputDevice.SOURCE_STYLUS,
                false, false, "Composite Wireless Mouse"));
        assertTrue(GameMouseInput.isPhysicalMouseEventCandidate(
                InputDevice.SOURCE_MOUSE_RELATIVE, MotionEvent.ACTION_MOVE, 0, MotionEvent.TOOL_TYPE_UNKNOWN,
                true, true, false,
                InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_DPAD,
                false, false, "Virtual"));

        // Samsung DeX / One UI desktop mode mouse (12290 = SOURCE_TOUCHSCREEN | SOURCE_MOUSE).
        assertTrue(GameMouseInput.isPhysicalMouseEventCandidate(
                12290, MotionEvent.ACTION_HOVER_MOVE, 0, MotionEvent.TOOL_TYPE_MOUSE,
                true, false, true,
                InputDevice.SOURCE_TOUCHSCREEN | InputDevice.SOURCE_MOUSE,
                false, false, "Samsung DeX Mouse"));

        // Uncaptured external composite gaming mouse (no gamepad sticks/face buttons) is accepted,
        // while a real gamepad, internal sec_touchpad, OEM uinput virtual mouse, and stylus stay rejected.
        assertTrue(GameMouseInput.isPhysicalMouseEventCandidate(
                InputDevice.SOURCE_MOUSE, MotionEvent.ACTION_HOVER_MOVE, 0, MotionEvent.TOOL_TYPE_MOUSE,
                true, false, true,
                InputDevice.SOURCE_MOUSE | InputDevice.SOURCE_JOYSTICK,
                false, false, "Logitech G502 X"));
        assertFalse(GameMouseInput.isPhysicalMouseEventCandidate(
                InputDevice.SOURCE_MOUSE, MotionEvent.ACTION_MOVE, 0, MotionEvent.TOOL_TYPE_MOUSE,
                true, false, true,
                InputDevice.SOURCE_GAMEPAD | InputDevice.SOURCE_MOUSE,
                false, true, "Wireless Controller"));
        assertFalse(GameMouseInput.isPhysicalMouseEventCandidate(
                InputDevice.SOURCE_MOUSE, MotionEvent.ACTION_MOVE, 0, MotionEvent.TOOL_TYPE_MOUSE,
                true, false, false,
                InputDevice.SOURCE_TOUCHSCREEN | InputDevice.SOURCE_KEYBOARD | InputDevice.SOURCE_MOUSE,
                false, false, "sec_touchpad"));
        assertFalse(GameMouseInput.isPhysicalMouseEventCandidate(
                InputDevice.SOURCE_MOUSE_RELATIVE, MotionEvent.ACTION_MOVE, 0, MotionEvent.TOOL_TYPE_MOUSE,
                true, false, true,
                InputDevice.SOURCE_MOUSE_RELATIVE,
                false, false, "Retroid Pocket Virtual Mouse"));
        assertFalse(GameMouseInput.isPhysicalMouseEventCandidate(
                InputDevice.SOURCE_MOUSE_RELATIVE, MotionEvent.ACTION_MOVE, 0, MotionEvent.TOOL_TYPE_STYLUS,
                true, false, true,
                InputDevice.SOURCE_MOUSE_RELATIVE,
                false, false, "S-Pen"));
    }

    @Test
    public void capturedGamingMouseEngagesLocalCursorAndSurvivesPointerCaptureSourceSwitch() {
        RecordingConnection connection = new RecordingConnection();
        Game game = game(connection);
        PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
        prefs.localMouseCursor = true;
        prefs.mouseMode = com.limelight.preferences.MouseModeChoice.CAPTURED;
        prefs.mouseSpeed = 100;
        prefs.width = 1920;
        prefs.height = 1080;

        com.limelight.ui.StreamView streamView = new com.limelight.ui.StreamView(game);
        streamView.layout(0, 0, 1920, 1080);
        ReflectionHelpers.setField(game, "streamView", streamView);
        ReflectionHelpers.setField(game, "grabbedInput", true);
        com.limelight.ui.LocalCursorView cursorView = new com.limelight.ui.LocalCursorView(game);
        com.limelight.binding.input.touch.TrackpadPointer pointer =
                new com.limelight.binding.input.touch.TrackpadPointer(connection, streamView, cursorView, false, null, null);
        pointer.setReferenceSize(1920, 1080);
        ReflectionHelpers.setField(game, "trackpadPointer", pointer);
        ReflectionHelpers.setField(game, "inputCaptureProvider", new InputCaptureProvider() {
            @Override public boolean isCapturingActive() { return true; }
            @Override public boolean eventHasRelativeMouseAxes(MotionEvent event) { return true; }
            @Override public float getRelativeAxisX(MotionEvent event) { return event.getX(); }
            @Override public float getRelativeAxisY(MotionEvent event) { return event.getY(); }
        });

        InputManager im = (InputManager) RuntimeEnvironment.getApplication().getSystemService(Context.INPUT_SERVICE);
        InputDevice gamingMouse = inputDevice(
                55, "Razer DeathAdder V3", 0x1532, 0x00b6, true,
                InputDevice.SOURCE_MOUSE_RELATIVE | InputDevice.SOURCE_JOYSTICK,
                InputDevice.KEYBOARD_TYPE_NONE);
        Shadows.shadowOf(im).addInputDevice(gamingMouse);

        MotionEvent.PointerProperties[] props = {new MotionEvent.PointerProperties()};
        props[0].id = 0;
        props[0].toolType = MotionEvent.TOOL_TYPE_UNKNOWN;
        MotionEvent.PointerCoords[] coords = {new MotionEvent.PointerCoords()};
        coords[0].x = 24f;
        coords[0].y = -12f;
        MotionEvent move = MotionEvent.obtain(1000, 1016, MotionEvent.ACTION_MOVE, 1, props, coords,
                0, 0, 1, 1, gamingMouse.getId(), 0, InputDevice.SOURCE_MOUSE_RELATIVE, 0);
        GameMouseInput mouse = new GameMouseInput(game);
        try {
            mouse.handleMouseOrStylusEvent(false, move, InputDevice.SOURCE_MOUSE_RELATIVE, null, 1f, 0f, 0f);
        } finally {
            move.recycle();
        }

        assertTrue("Captured composite gaming mouse must engage physical mouse mode",
                game.touchInput.physicalMouseActive());
        assertTrue("Local mouse cursor must activate on first captured mouse move",
                pointer.isMouseLocalCursor());
        assertEquals("Local cursor view must become visible",
                android.view.View.VISIBLE, cursorView.getVisibility());
        assertEquals("Local mouse cursor must send clamped absolute position instead of host-only delta",
                1, connection.positions.size());
        assertTrue(connection.moves.isEmpty());

        // Switching a standard mouse's InputDevice source from SOURCE_MOUSE to SOURCE_MOUSE_RELATIVE
        // on pointer capture must not look like unplugging the mouse in onInputDevicesChanged().
        InputDevice capturedStandardMouse = inputDevice(
                56, "Logitech G Pro Wireless", 0x046d, 0xc088, true,
                InputDevice.SOURCE_MOUSE_RELATIVE, InputDevice.KEYBOARD_TYPE_NONE);
        Shadows.shadowOf(im).addInputDevice(capturedStandardMouse);
        ReflectionHelpers.setField(game.touchInput, "hadExternalMouse", true);
        game.touchInput.onInputDevicesChanged();
        assertTrue("Pointer-captured mouse (SOURCE_MOUSE_RELATIVE) must still count as attached",
                game.touchInput.hasExternalMouse());
        assertTrue("Switching to SOURCE_MOUSE_RELATIVE must keep physicalMouseActive latched",
                game.touchInput.physicalMouseActive());
        assertTrue("Switching to SOURCE_MOUSE_RELATIVE must keep local mouse cursor enabled",
                pointer.isMouseLocalCursor());
    }

    @Test
    public void physicalMouseClassifierRejectsVirtualOrFinger12290AndGamepadRelativeAndTracksCompositeExternalMice()
            throws Exception {
        // Real gamepad sending SOURCE_MOUSE_RELATIVE must not latch physical mouse mode.
        assertFalse(GameMouseInput.isPhysicalMouseEventCandidate(
                InputDevice.SOURCE_MOUSE_RELATIVE, MotionEvent.ACTION_MOVE, 0, MotionEvent.TOOL_TYPE_UNKNOWN,
                true, false, true,
                InputDevice.SOURCE_MOUSE_RELATIVE | InputDevice.SOURCE_GAMEPAD,
                false, true, "Wireless Controller"));

        // Touch/finger or virtual pointer emitting 12290 (SOURCE_TOUCHSCREEN | SOURCE_MOUSE) must not
        // latch physical mouse mode and strip the host OS cursor on idd-push (#222), whether internal,
        // external / pre-Android-10, or missing an InputDevice.
        assertFalse(GameMouseInput.isPhysicalMouseEventCandidate(
                12290, MotionEvent.ACTION_MOVE, 0, MotionEvent.TOOL_TYPE_FINGER,
                true, false, false,
                InputDevice.SOURCE_TOUCHSCREEN | InputDevice.SOURCE_MOUSE,
                false, false, "Lenovo Touchscreen"));
        assertFalse(GameMouseInput.isPhysicalMouseEventCandidate(
                12290, MotionEvent.ACTION_MOVE, 0, MotionEvent.TOOL_TYPE_FINGER,
                true, false, true,
                InputDevice.SOURCE_TOUCHSCREEN | InputDevice.SOURCE_MOUSE,
                false, false, "External Touchscreen"));
        assertFalse(GameMouseInput.isPhysicalMouseEventCandidate(
                12290, MotionEvent.ACTION_MOVE, 0, MotionEvent.TOOL_TYPE_FINGER,
                false, false, false, 0,
                false, false, null));
        assertFalse(GameMouseInput.isPhysicalMouseEventCandidate(
                12290, MotionEvent.ACTION_HOVER_MOVE, 0, MotionEvent.TOOL_TYPE_MOUSE,
                true, true, false,
                InputDevice.SOURCE_TOUCHSCREEN | InputDevice.SOURCE_MOUSE,
                false, false, "Virtual Pointer Bridge"));

        // External composite gaming mice (e.g. 2.4 GHz mouse exposing SOURCE_JOYSTICK without sticks)
        // must count as attached external mice so unplugging them clears physicalMouseActive() and
        // restores host OS cursor compositing instead of leaving 0x5540 stuck active (#222).
        assertTrue(GameMouseInput.isExternalMouseOrRelativeCandidate(
                false, true, InputDevice.SOURCE_MOUSE | InputDevice.SOURCE_JOYSTICK,
                false, false, "EWEADN E11 PRO"));
        assertTrue(GameMouseInput.isExternalMouseOrRelativeCandidate(
                false, true, InputDevice.SOURCE_MOUSE_RELATIVE | InputDevice.SOURCE_GAMEPAD,
                false, false, "EWEADN E11 PRO"));
        assertFalse(GameMouseInput.isExternalMouseOrRelativeCandidate(
                false, true, InputDevice.SOURCE_MOUSE | InputDevice.SOURCE_GAMEPAD,
                false, true, "DualSense Wireless Controller"));
        assertFalse(GameMouseInput.isExternalMouseOrRelativeCandidate(
                false, true, InputDevice.SOURCE_TOUCHSCREEN | InputDevice.SOURCE_MOUSE,
                false, false, "sec_touchpad"));

        RecordingConnection connection = new RecordingConnection();
        Game game = game(connection);
        PreferenceConfiguration prefs = ReflectionHelpers.getField(game, "prefConfig");
        prefs.localMouseCursor = true;
        prefs.mouseMode = com.limelight.preferences.MouseModeChoice.CAPTURED;
        prefs.width = 1920;
        prefs.height = 1080;
        com.limelight.ui.StreamView streamView = new com.limelight.ui.StreamView(game);
        streamView.layout(0, 0, 1920, 1080);
        ReflectionHelpers.setField(game, "streamView", streamView);
        ReflectionHelpers.setField(game, "grabbedInput", true);
        com.limelight.ui.LocalCursorView cursorView = new com.limelight.ui.LocalCursorView(game);
        com.limelight.binding.input.touch.TrackpadPointer pointer =
                new com.limelight.binding.input.touch.TrackpadPointer(connection, streamView, cursorView, false, null, null);
        pointer.setReferenceSize(1920, 1080);
        ReflectionHelpers.setField(game, "trackpadPointer", pointer);

        InputManager im = (InputManager) RuntimeEnvironment.getApplication().getSystemService(Context.INPUT_SERVICE);
        InputDevice compositeMouse = inputDevice(
                77, "EWEADN E11 PRO", 0xa8a5, 0x2255, true,
                InputDevice.SOURCE_MOUSE | InputDevice.SOURCE_JOYSTICK,
                InputDevice.KEYBOARD_TYPE_NONE);
        Shadows.shadowOf(im).addInputDevice(compositeMouse);
        assertTrue("Composite non-gamepad mouse must register as external mouse",
                game.touchInput.hasExternalMouse());
        game.touchInput.notePhysicalMouseUsed();
        assertTrue(game.touchInput.physicalMouseActive());
        assertTrue(pointer.isMouseLocalCursor());

        // Removing the composite gaming mouse must clear physicalMouseActive() and mouse local cursor.
        android.util.SparseArray<InputDevice> devices =
                Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE
                        ? ReflectionHelpers.callInstanceMethod(Shadows.shadowOf(im), "getInputDevices")
                        : ReflectionHelpers.callInstanceMethod(
                                org.robolectric.shadow.api.Shadow.extract(
                                        ReflectionHelpers.callStaticMethod(
                                                Class.forName("android.hardware.input.InputManagerGlobal"),
                                                "getInstance")),
                                "getInputDevices");
        devices.remove(compositeMouse.getId());
        game.touchInput.onInputDevicesChanged();
        assertFalse("Unplugging composite mouse must clear physicalMouseActive",
                game.touchInput.physicalMouseActive());
        assertFalse("Unplugging composite mouse must turn off mouseLocalCursor",
                pointer.isMouseLocalCursor());
    }

    @Test
    public void metaKeyCaptureUnavailableLogsOncePerSessionIntoRedactedReport() {
        Game game = game(new RecordingConnection());
        String before = LimeLog.getRedactedLog();

        game.keyboardInput.setMetaKeyCaptureState(false);
        assertEquals("Disabling capture must not emit unavailable diagnostic", before, LimeLog.getRedactedLog());

        game.keyboardInput.setMetaKeyCaptureState(true);
        String afterFirst = LimeLog.getRedactedLog();
        String expected = "System keys capture (Win/Meta): unavailable on Android API "
                + Build.VERSION.SDK_INT + " (requires Android 16.1+ or Samsung One UI)";
        String lastLine = afterFirst.substring(afterFirst.lastIndexOf('\n') + 1);
        assertTrue("Expected diagnostic line in redacted report, got: " + lastLine, lastLine.contains(expected));

        game.keyboardInput.setMetaKeyCaptureState(true);
        assertEquals("Diagnostic must log only once per stream session", afterFirst, LimeLog.getRedactedLog());
    }

    private static class RecordingConnection extends NvConnection {
        final List<Boolean> rightButton = new ArrayList<>();
        final List<String> mouseButtons = new ArrayList<>();
        final List<Short> vScrolls = new ArrayList<>();
        final List<Short> hScrolls = new ArrayList<>();
        final List<int[]> positions = new ArrayList<>();
        final List<int[]> moves = new ArrayList<>();

        RecordingConnection() {
            super(null, new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
        }

        @Override public boolean canSendInput() { return true; }
        @Override public void sendMouseButtonDown(byte button) {
            mouseButtons.add(button + ":down");
            if (button == MouseButtonPacket.BUTTON_RIGHT) rightButton.add(true);
        }
        @Override public void sendMouseButtonUp(byte button) {
            mouseButtons.add(button + ":up");
            if (button == MouseButtonPacket.BUTTON_RIGHT) rightButton.add(false);
        }
        @Override public void sendMouseHighResScroll(short amount) { vScrolls.add(amount); }
        @Override public void sendMouseHighResHScroll(short amount) { hScrolls.add(amount); }
        @Override public void sendMousePosition(short x, short y, short rw, short rh) {
            positions.add(new int[] {x, y, rw, rh});
        }
        @Override public void sendMouseMove(short dx, short dy) {
            moves.add(new int[] {dx, dy});
        }
    }
}
