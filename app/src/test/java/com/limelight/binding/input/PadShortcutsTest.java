package com.limelight.binding.input;

import android.app.Application;
import android.os.Looper;
import android.os.SystemClock;
import android.view.KeyEvent;

import com.limelight.binding.input.driver.AbstractController;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.time.Duration;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.Map;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

/** The controller combos that send a keyboard shortcut: exactly which buttons the PC sees, from keys and USB reports. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class PadShortcutsTest {
    private static final int BACK = ControllerPacket.BACK_FLAG, X = ControllerPacket.X_FLAG,
            LB = ControllerPacket.LB_FLAG, UP = ControllerPacket.UP_FLAG;
    private static final int SELECT = KeyEvent.KEYCODE_BUTTON_SELECT, KEY_X = KeyEvent.KEYCODE_BUTTON_X;
    private static final int COMBO_X = 0, COMBO_UP = 3;

    private final Application app = RuntimeEnvironment.getApplication();
    private final Recorder connection = new Recorder();
    private final List<String> fired = new ArrayList<>();
    private boolean gameHasPads = true;
    private ControllerHandler handler;
    private ControllerHandler.InputDeviceContext pad;

    @Before public void start() {
        shadowOf(app).declareComponentUnbindable(
                new android.content.ComponentName("com.nvidia.blakepairing", "com.nvidia.blakepairing.AccessoryService"));
        KeyboardShortcuts.save(app, Arrays.asList(shortcut("a", "Start", "WIN"), shortcut("b", "Switch", "WIN+TAB")));
        assertTrue(PadShortcuts.assign(app, "a", COMBO_X));
        begin(new PreferenceConfiguration());
    }

    @After public void stop() {
        handler.destroy();
    }

    private void begin(PreferenceConfiguration prefs) {
        if (handler != null) handler.destroy();
        handler = new ControllerHandler(
                Robolectric.buildActivity(ControllerInputReleaseTest.MenuGame.class).get(), connection, null, prefs);
        handler.setPadShortcutHost(new ControllerHandler.PadShortcutHost() {
            @Override public boolean takesPadShortcuts() { return gameHasPads; }
            @Override public void sendPadShortcut(int[] keys) { fired.add(KeyboardShortcuts.format(keys)); }
        });
        pad = ReflectionHelpers.getField(handler, "defaultContext");
        pad.assignedControllerNumber = true;
        connection.buttons.clear();
        fired.clear();
    }

    private static KeyboardShortcuts.Shortcut shortcut(String id, String name, String chord) {
        return new KeyboardShortcuts.Shortcut(id, name, KeyboardShortcuts.parseChord(chord));
    }

    private void down(int key) { down(key, 0); }

    private void down(int key, int repeat) {
        long now = SystemClock.uptimeMillis();
        handler.handleButtonDown(new KeyEvent(now, now, KeyEvent.ACTION_DOWN, key, repeat, 0, 0, 0));
    }

    private void up(int key) {
        long now = SystemClock.uptimeMillis();
        handler.handleButtonUp(new KeyEvent(now - 100, now, KeyEvent.ACTION_UP, key, 0, 0, 0, 0));
    }

    private static void idle(long ms) {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(ms));
    }

    private void sent(Integer... expected) {
        assertEquals(Arrays.asList(expected), connection.take());
    }

    @Test public void withNothingAssignedEveryReportIsAsBefore() {
        PadShortcuts.clear(app);
        begin(new PreferenceConfiguration());
        down(SELECT);
        down(KEY_X);
        up(KEY_X);
        up(SELECT);
        sent(BACK, BACK | X, BACK, 0);
        assertNull(pad.shortcutGate);
        assertTrue(fired.isEmpty());
    }

    @Test public void selectTapsHoldsAndPassesOnInOrder() {
        down(SELECT);
        down(SELECT, 1);
        sent();
        idle(100);
        up(SELECT);
        sent(BACK);
        idle(50);
        sent(0);

        down(SELECT);
        idle(249);
        sent();
        idle(1);
        sent(BACK);
        down(KEY_X);
        up(KEY_X);
        idle(50);
        up(SELECT);
        sent(BACK | X, BACK, 0);

        // Let go right after it was passed on: the PC still sees it for 50 ms.
        down(SELECT);
        idle(255);
        up(SELECT);
        sent(BACK);
        idle(44);
        sent();
        idle(1);
        sent(0);

        down(SELECT);
        down(KeyEvent.KEYCODE_BUTTON_L1);
        sent(BACK, BACK | LB);
        idle(50);
        up(SELECT);
        up(KeyEvent.KEYCODE_BUTTON_L1);
        sent(LB, 0);
        // The extra button without a place in the combos passes it on as well.
        down(SELECT);
        down(KeyEvent.KEYCODE_BUTTON_L2);
        assertEquals(BACK, (int) connection.take().get(0));
        assertTrue(fired.isEmpty());
    }

    @Test public void theComboFiresOnceAndNeverReachesThePc() {
        for (int[] order : new int[][] {{SELECT, KEY_X}, {KEY_X, SELECT}}) {
            fired.clear();
            down(SELECT);
            down(KEY_X);
            assertEquals(Collections.singletonList("WIN"), fired);
            down(KEY_X, 1);
            down(SELECT, 1);
            // A stick's report goes out in between, without them.
            pad.leftStickX = 1000;
            handler.sendControllerInputPacket(pad);
            up(order[0]);
            down(order[0]);
            up(order[0]);
            idle(1000);
            up(order[1]);
            idle(1000);
            for (int buttons : connection.take()) assertEquals(0, buttons);
            assertEquals(1, fired.size());
        }
        down(SELECT);
        down(KEY_X);
        assertEquals("both were up", 2, fired.size());
    }

    @Test public void theOtherButtonFirstIsNoCombo() {
        down(KEY_X);
        down(SELECT);
        sent(X, X | BACK);
        assertTrue(fired.isEmpty());
    }

    @Test public void aHatDirectionFiresAndStaysHiddenUntilItIsLetGo() {
        assertTrue(PadShortcuts.assign(app, "b", COMBO_UP));
        begin(new PreferenceConfiguration());
        down(SELECT);
        assertEquals(UP, handler.padShortcuts.hat(pad, 0, -1));
        assertEquals(Collections.singletonList("WIN + TAB"), fired);
        up(SELECT);
        assertEquals(UP, handler.padShortcuts.hat(pad, 0, -1));
        assertEquals(0, handler.padShortcuts.hat(pad, 0, 0));
        assertEquals("a new press", 0, handler.padShortcuts.hat(pad, 0, -1));
        sent();
    }

    @Test public void theMenuOpeningInTheMiddleLeavesNothingBehind() {
        down(SELECT);
        handler.setInputEnabled(false);
        idle(1000);
        connection.take();
        handler.setInputEnabled(true);
        down(SELECT, 5);
        up(SELECT);
        idle(1000);
        sent();

        down(SELECT);
        down(KEY_X);
        handler.setInputEnabled(false);
        connection.take();
        handler.setInputEnabled(true);
        down(KEY_X, 5);
        up(KEY_X);
        up(SELECT);
        sent();
        assertEquals(1, fired.size());

        // The menu's window got the releases: the next press starts over.
        down(SELECT);
        down(KEY_X);
        handler.setInputEnabled(false);
        connection.take();
        handler.setInputEnabled(true);
        down(SELECT);
        down(KEY_X);
        assertEquals(3, fired.size());
        sent();
    }

    @Test public void offWhileSomethingElseHasTheControllerOrItIsTheMouse() {
        gameHasPads = false;
        down(SELECT);
        down(KEY_X);
        up(KEY_X);
        up(SELECT);
        sent(BACK, BACK | X, BACK, 0);
        gameHasPads = true;
        pad.mouseEmulationActive = true;
        down(SELECT);
        down(KEY_X);
        assertTrue(fired.isEmpty());
    }

    @Test public void unpluggedWhileSelectWaitsNothingFollows() {
        down(SELECT);
        pad.destroy();
        idle(1000);
        sent();
        assertNull(pad.shortcutGate);
    }

    @Test public void remappedButtonsCountByTheirPlace() {
        pad.buttonMap.put(SELECT, KeyEvent.KEYCODE_BUTTON_Y);
        pad.buttonMap.put(KEY_X, KeyEvent.KEYCODE_BUTTON_A);
        down(SELECT);
        down(KEY_X);
        up(KEY_X);
        up(SELECT);
        sent();
        assertEquals(1, fired.size());
        down(SELECT);
        up(SELECT);
        idle(100);
        sent(ControllerPacket.Y_FLAG, 0);
    }

    @Test public void aWaitingGuideGoesFirstAndBackAsGuideIsNoSelect() {
        down(KeyEvent.KEYCODE_BUTTON_MODE);
        down(SELECT);
        sent(ControllerPacket.SPECIAL_BUTTON_FLAG, ControllerPacket.SPECIAL_BUTTON_FLAG | BACK);

        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.backAsGuide = true;
        prefs.guideMenuHoldMs = 0;
        begin(prefs);
        down(KeyEvent.KEYCODE_BACK);
        down(KEY_X);
        sent(ControllerPacket.SPECIAL_BUTTON_FLAG, ControllerPacket.SPECIAL_BUTTON_FLAG | X);
        assertTrue(fired.isEmpty());
    }

    /** Start waiting for its wheel is a button like any other: Select goes on first, and Start stays the wheel's. */
    @Test public void holdStartPassesAWaitingSelectOnAndTheOpenWheelTurnsTheCombosOff() {
        boolean[] open = new boolean[1];
        handler.setRadialWheelHost(new ControllerHandler.RadialWheelHost() {
            @Override public StartRadialWheelState.StartDownAction onStartDown(Object key, boolean repeat) {
                return StartRadialWheelState.StartDownAction.HOLD_START;
            }
            @Override public StartRadialWheelState.StartUpAction onStartUp(Object key) {
                return StartRadialWheelState.StartUpAction.TAP;
            }
            @Override public boolean onChord(Object key) { return false; }
            @Override public boolean isOverlayVisible() { return open[0]; }
            @Override public boolean isWheelOpen() { return open[0]; }
            @Override public void onStickInput(float x, float y) { }
            @Override public void onHatInput(float x, float y) { }
            @Override public boolean onButtonWhileOverlayVisible(int keyCode, boolean pressed) { return false; }
            @Override public void dismiss(boolean keepSwallowingIfHeld) { }
            @Override public void onOwnerGone(Object key) { }
        });
        down(SELECT);
        sent();
        down(KeyEvent.KEYCODE_BUTTON_START);
        assertEquals(BACK, (int) connection.take().get(0));
        up(KeyEvent.KEYCODE_BUTTON_START);
        up(SELECT);
        idle(1000);
        assertEquals(0, connection.last());
        connection.take();

        open[0] = true;
        down(SELECT);
        down(KEY_X);
        assertTrue(fired.isEmpty());
    }

    private ControllerHandler.UsbDeviceContext usbPad(int id) {
        Map<Integer, ControllerHandler.UsbDeviceContext> usb = ReflectionHelpers.getField(handler, "usbDeviceContexts");
        ControllerHandler.UsbDeviceContext context = handler.new UsbDeviceContext();
        context.assignedControllerNumber = true;
        context.buttonMap = new ControllerButtonMap();
        context.device = new UsbPad(id);
        usb.put(id, context);
        return context;
    }

    private void usb(int id, int buttons, float stick) {
        handler.usb.reportControllerState(id, buttons, stick, 0, 0, 0, 0, 0);
    }

    @Test public void aUsbDriversReportsFollowTheSameRules() {
        ControllerHandler.UsbDeviceContext usb = usbPad(3);
        usb(3, BACK, 0);
        usb(3, BACK, 0.5f);
        for (int buttons : connection.take()) assertEquals(0, buttons);
        usb(3, 0, 0);
        assertEquals(BACK, connection.last());
        connection.take();
        idle(50);
        sent(0);

        usb(3, BACK, 0);
        usb(3, BACK | LB, 0);
        idle(50);
        usb(3, 0, 0);
        sent(0, BACK, BACK | LB, 0);

        usb(3, BACK, 0);
        idle(250);
        sent(0, BACK);
        idle(50);
        usb(3, 0, 0);
        connection.take();

        // Both in one report, repeated, and let go one by one.
        usb(3, BACK | X, 0);
        usb(3, BACK | X, 0.5f);
        usb(3, X, 0);
        usb(3, BACK | X, 0);
        usb(3, BACK, 0);
        usb(3, 0, 0);
        idle(1000);
        for (int buttons : connection.take()) assertEquals(0, buttons);
        assertEquals(Collections.singletonList("WIN"), fired);

        // Unplugged while Select waits.
        usb(3, BACK, 0);
        usb.destroy();
        Map<Integer, ControllerHandler.UsbDeviceContext> pads = ReflectionHelpers.getField(handler, "usbDeviceContexts");
        pads.remove(3);
        idle(1000);
        for (int buttons : connection.take()) assertEquals(0, buttons);
    }

    private void rightTrigger(float value) {
        android.view.MotionEvent.PointerProperties[] props = {new android.view.MotionEvent.PointerProperties()};
        android.view.MotionEvent.PointerCoords[] coords = {new android.view.MotionEvent.PointerCoords()};
        coords[0].setAxisValue(android.view.MotionEvent.AXIS_RTRIGGER, value);
        long now = SystemClock.uptimeMillis();
        handler.handleMotionEvent(android.view.MotionEvent.obtain(now, now, android.view.MotionEvent.ACTION_MOVE,
                1, props, coords, 0, 0, 1f, 1f, 0, 0, android.view.InputDevice.SOURCE_JOYSTICK, 0));
    }

    private void usbTrigger(int id, int buttons, float right) {
        handler.usb.reportControllerState(id, buttons, 0, 0, 0, 0, 0, right);
    }

    /** Select+R2 is a usual hotkey, and many controllers send R2 as an axis only. */
    @Test public void aPulledTriggerPassesSelectOnFirst() {
        pad.leftTriggerAxis = android.view.MotionEvent.AXIS_LTRIGGER;
        pad.rightTriggerAxis = android.view.MotionEvent.AXIS_RTRIGGER;
        down(SELECT);
        connection.take();
        rightTrigger(1f);
        assertEquals(BACK, connection.last());
        assertEquals("Select before the trigger", Arrays.asList(BACK, BACK), connection.take());
        assertEquals(Arrays.asList(0, 255), connection.lastTriggers());
        down(KEY_X);
        assertTrue(fired.isEmpty());

        // Held from before, it is not in the way of a combo.
        begin(new PreferenceConfiguration());
        pad.leftTriggerAxis = android.view.MotionEvent.AXIS_LTRIGGER;
        pad.rightTriggerAxis = android.view.MotionEvent.AXIS_RTRIGGER;
        rightTrigger(1f);
        down(SELECT);
        rightTrigger(0.9f);
        down(KEY_X);
        assertEquals(1, fired.size());
    }

    @Test public void aUsbReportsPulledTriggerPassesSelectOnFirst() {
        usbPad(3);
        usb(3, BACK, 0);
        connection.take();
        usbTrigger(3, BACK, 1f);
        assertEquals(Arrays.asList(BACK, BACK), connection.take());
        assertEquals(Arrays.asList(0, 255), connection.lastTriggers());
        usbTrigger(3, BACK | X, 1f);
        assertTrue(fired.isEmpty());
        idle(50);
        usb(3, 0, 0);
        usbTrigger(3, 0, 1f);
        usbTrigger(3, BACK, 1f);
        usbTrigger(3, BACK | X, 0.9f);
        assertEquals(1, fired.size());
    }

    /** The PC still sees a tapped Select when Start comes, but the player holds only Start. */
    @Test public void aSelectAlreadyLetGoOpensNoMenuWithStart() {
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.gamepadMenuCombo = "start_select";
        begin(prefs);
        ControllerInputReleaseTest.MenuGame game = (ControllerInputReleaseTest.MenuGame) handler.activityContext;
        down(SELECT);
        up(SELECT);
        idle(20);
        down(KeyEvent.KEYCODE_BUTTON_START);
        idle(100);
        up(KeyEvent.KEYCODE_BUTTON_START);
        idle(100);
        assertEquals(0, game.menuCount);

        usbPad(3);
        usb(3, BACK, 0);
        usb(3, 0, 0);
        usb(3, ControllerPacket.PLAY_FLAG, 0);
        idle(100);
        usb(3, 0, 0);
        idle(100);
        assertEquals(0, game.menuCount);

        // Held together it opens as ever.
        down(SELECT);
        down(KeyEvent.KEYCODE_BUTTON_START);
        idle(100);
        up(SELECT);
        up(KeyEvent.KEYCODE_BUTTON_START);
        idle(100);
        assertEquals(1, game.menuCount);
    }

    /** Controllers sharing a player are one report to the PC: what one holds back must not leave with the other's. */
    @Test public void anotherControllerOfTheSamePlayerCarriesNoHeldBackButton() {
        usbPad(3);
        usbPad(4);
        usb(3, BACK, 0);
        usb(4, X, 0);
        usb(4, X, 0.5f);
        for (int buttons : connection.take()) assertEquals(0, buttons & BACK);
        assertTrue("one controller's X is no combo with the other's Select", fired.isEmpty());
        usb(3, BACK | X, 0);
        usb(4, 0, 0.25f);
        assertEquals(1, fired.size());
        assertEquals(0, connection.last());
    }

    @Test public void aUsbPadsMenuOpeningInTheMiddleLeavesNothingBehind() {
        usbPad(3);
        usb(3, BACK, 0);
        usb(3, BACK | X, 0);
        handler.setInputEnabled(false);
        usb(3, BACK | X, 0);
        connection.take();
        handler.setInputEnabled(true);
        usb(3, BACK | X, 0.5f);
        usb(3, X, 0);
        usb(3, 0, 0);
        for (int buttons : connection.take()) assertEquals(0, buttons);
        assertEquals(1, fired.size());
    }

    @Test public void theComboIsTheDevicesOwnAndGoesWithItsShortcut() {
        List<KeyboardShortcuts.Shortcut> saved = KeyboardShortcuts.load(app);
        assertFalse("taken", PadShortcuts.assign(app, "b", COMBO_X));
        assertFalse(KeyboardShortcuts.encode(saved).contains("combo"));

        // Another name and another place keep it.
        KeyboardShortcuts.save(app, Arrays.asList(saved.get(1), shortcut("a", "Menu", "WIN")));
        assertEquals("a", PadShortcuts.owners(app, KeyboardShortcuts.load(app))[COMBO_X]);
        // Other keys drop it, and going back to the old ones does not bring it back.
        KeyboardShortcuts.save(app, Collections.singletonList(shortcut("a", "Menu", "WIN+D")));
        KeyboardShortcuts.save(app, Collections.singletonList(shortcut("a", "Menu", "WIN")));
        assertNull(PadShortcuts.owners(app, KeyboardShortcuts.load(app))[COMBO_X]);
        assertSame(PadShortcuts.Table.EMPTY, PadShortcuts.load(app));

        assertTrue(PadShortcuts.assign(app, "a", COMBO_X));
        KeyboardShortcuts.save(app, new ArrayList<>());
        KeyboardShortcuts.save(app, Collections.singletonList(shortcut("a", "Menu", "WIN")));
        assertNull("deleted and made again", PadShortcuts.owners(app, KeyboardShortcuts.load(app))[COMBO_X]);
    }

    @Test public void namesFollowTheController() {
        assertEquals("Select+X", PadShortcuts.label(app, COMBO_X, 0x045e));
        assertEquals("Share+□", PadShortcuts.label(app, COMBO_X, 0x054c));
        assertEquals("− + Y", PadShortcuts.label(app, COMBO_X, 0x057e));
        assertEquals("Select+D-pad up", PadShortcuts.label(app, COMBO_UP, 0));
    }

    private static class UsbPad extends AbstractController {
        UsbPad(int id) { super(id, null, 0x045e, 0x02ea); }
        @Override public boolean start() { return true; }
        @Override public void stop() { }
        @Override public void rumble(short low, short high) { }
        @Override public void rumbleTriggers(short left, short right) { }
    }

    private static class Recorder extends NvConnection {
        final List<Integer> buttons = new ArrayList<>();
        private int last;
        /** The right trigger of the last two reports. */
        private int triggerBefore, trigger;

        Recorder() {
            super(null, new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
        }

        @Override public void sendControllerInput(short number, short mask, int state, byte leftTrigger,
                                                   byte rightTrigger, short leftX, short leftY, short rightX, short rightY) {
            buttons.add(last = state);
            triggerBefore = trigger;
            trigger = rightTrigger & 0xff;
        }

        int last() { return last; }

        List<Integer> lastTriggers() { return Arrays.asList(triggerBefore, trigger); }

        List<Integer> take() {
            List<Integer> taken = new ArrayList<>(buttons);
            buttons.clear();
            return taken;
        }
    }
}
