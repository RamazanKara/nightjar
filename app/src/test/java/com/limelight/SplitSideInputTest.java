/** Tests controller and keyboard routing while two players share a screen. */
package com.limelight;

import android.app.Application;
import android.app.Dialog;
import android.os.Bundle;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.Message;
import android.os.Messenger;
import android.view.InputDevice;
import android.view.InputEvent;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.Window;
import android.widget.Button;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowInputDevice;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.shadows.ShadowSystemClock;
import org.robolectric.util.ReflectionHelpers;

import java.lang.reflect.Proxy;
import java.time.Duration;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.TimeUnit;

import static com.limelight.GameRecoveryTestSupport.cleanupRecovery;
import static com.limelight.SplitHeldPictureTest.*;
import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

/**
 * Tests whose a press is on a split screen side ({@link SplitSide}) while its connecting screen or the way to its Control
 * Center is open: Android gives every controller's buttons to the window that has the focus.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class)
public class SplitSideInputTest {
    @Test public void returningFromASettingsPickerKeepsOneInputRouterOnTheMenuWindow() {
        GameSplitFirst side = streamingSide();
        try {
            Dialog menu = new Dialog(side);
            Window.Callback original = menu.getWindow().getCallback();
            side.split.watch(menu);
            Window.Callback routed = menu.getWindow().getCallback();
            assertNotSame(original, routed);
            side.split.watch(new Dialog(side));
            side.split.watch(menu);
            assertSame(routed, menu.getWindow().getCallback());
        } finally {
            cleanupRecovery(side);
        }
    }

    /** What the side handed on to the other one. */
    private final List<KeyEvent> toOther = new ArrayList<>();
    private final Messenger other = new Messenger(new Handler(Looper.getMainLooper(), message -> {
        if (message.what == SplitScreenService.MSG_INPUT) {
            toOther.add((KeyEvent) message.getData().getParcelable(SplitScreenService.KEY_EVENT));
        }
        return true;
    }));

    /** Has {@code side} play beside another one; what comes from there is sent to the messenger returned. */
    private Messenger besideAnother(GameSplitFirst side) throws Exception {
        Messenger[] mine = new Messenger[1];
        side.split.onServiceConnected(null, new Messenger(new Handler(Looper.getMainLooper(), message -> {
            if (message.what == SplitScreenService.MSG_HELLO) mine[0] = message.replyTo;
            return true;
        })).getBinder());
        ShadowLooper.idleMainLooper();
        state(mine[0], side, SplitScreenService.NO_SIDE, SplitScreenService.NO_SIDE, false);
        return mine[0];
    }

    private static void send(Messenger to, int what, Bundle data) throws Exception {
        Message message = Message.obtain(null, what);
        message.setData(data);
        to.send(message);
        ShadowLooper.idleMainLooper();
    }

    /** A press the other side's window received for this one. */
    private static void handOver(Messenger to, InputDevice pad, int key) throws Exception {
        for (KeyEvent event : press(pad, key)) handOver(to, event);
    }

    private static void handOver(Messenger to, InputEvent event) throws Exception {
        Bundle data = new Bundle();
        data.putParcelable(SplitScreenService.KEY_EVENT, (android.os.Parcelable) event);
        send(to, SplitScreenService.MSG_INPUT, data);
    }

    /** {@code pad}'s stick pushed down. */
    private static MotionEvent stickDown(InputDevice pad) {
        MotionEvent.PointerProperties properties = new MotionEvent.PointerProperties();
        MotionEvent.PointerCoords coords = new MotionEvent.PointerCoords();
        coords.setAxisValue(MotionEvent.AXIS_Y, 1);
        MotionEvent event = MotionEvent.obtain(0, 0, MotionEvent.ACTION_MOVE, 1, new MotionEvent.PointerProperties[] {properties},
                new MotionEvent.PointerCoords[] {coords}, 0, 0, 1, 1, pad.getId(), 0, InputDevice.SOURCE_JOYSTICK, 0);
        shadowOf((InputEvent) event).setDevice(pad);
        return event;
    }

    /** Opens a dialog as the side's Control Center, on the screen over both sides; each key that steers it is added to {@code steered}. */
    private static SplitOverlayFirst openMenu(GameSplitFirst side, List<Integer> steered) {
        Dialog menu = new Dialog(side) {
            @Override public boolean dispatchKeyEvent(KeyEvent event) {
                if (event.getAction() == KeyEvent.ACTION_DOWN) steered.add(event.getKeyCode());
                return true;
            }
        };
        Button row = new Button(side);
        row.setFocusableInTouchMode(true);
        menu.setContentView(row);
        side.splitStage.with(() -> side.menuActions.showStreamDialog(menu));
        SplitOverlayFirst screen = Robolectric.buildActivity(SplitOverlayFirst.class).setup().get();
        ShadowLooper.idleMainLooper();
        assertSame(screen.getWindow(), side.dialogWindow());
        assertTrue(menu.isShowing());
        assertTrue(row.requestFocus());
        return screen;
    }

    /** As the service says it: the side the Control Center shows, the one whose player has it, and "Who plays where" open or not. */
    private void state(Messenger to, GameSplitFirst side, int panel, int driver, boolean selector) throws Exception {
        Bundle state = new Bundle();
        state.putParcelable(SplitScreenService.KEY_PEER, other);
        state.putString(SplitScreenService.KEY_PLACED, side.getIntent().getStringExtra(SplitScreen.EXTRA_PLACED));
        state.putInt(SplitScreenService.KEY_PANEL, panel);
        state.putInt(SplitScreenService.KEY_DRIVER, driver);
        state.putBoolean(SplitScreenService.KEY_SELECTOR, selector);
        send(to, SplitScreenService.MSG_STATE, state);
    }

    private static Dialog connecting(GameSplitFirst side) {
        side.connected = false;
        side.connecting = true;
        side.spinner = side.streamConnection.showConnecting("Connecting");
        ShadowLooper.idleMainLooper();
        assertTrue(side.spinner.dialog().isShowing());
        return side.spinner.dialog();
    }

    @Test public void theOtherPlayersPadPlaysOnAndCancelsNothing() throws Exception {
        InputDevice own = pad(OWN_PAD), other = pad(OTHER_PAD);
        GameSplitFirst side = streamingSide();
        try {
            besideAnother(side);
            Dialog screen = connecting(side);
            for (KeyEvent event : press(other, KeyEvent.KEYCODE_BUTTON_B)) screen.getWindow().getCallback().dispatchKeyEvent(event);
            ShadowLooper.idleMainLooper();
            assertEquals("both events reach the other game", 2, toOther.size());
            assertFalse(side.isFinishing());
            assertTrue(screen.isShowing());
            for (KeyEvent event : press(own, KeyEvent.KEYCODE_BUTTON_B)) screen.getWindow().getCallback().dispatchKeyEvent(event);
            assertTrue("this side's own B cancels its start", side.isFinishing());
            assertEquals(2, toOther.size());
        } finally {
            cleanupRecovery(side);
        }
    }

    @Test public void aPadWhoseSideHasNoFocusCancelsItsOwnStart() throws Exception {
        InputDevice own = pad(OWN_PAD);
        GameSplitFirst side = streamingSide();
        try {
            Messenger mine = besideAnother(side);
            connecting(side);
            handOver(mine, own, KeyEvent.KEYCODE_BUTTON_B);
            assertTrue(side.isFinishing());
        } finally {
            cleanupRecovery(side);
        }
    }

    /** As in a stream alone: whoever is still pressing the game's buttons does not end the reconnect with them. */
    @Test public void pressesMeantForTheLostGameDoNotEndTheReconnect() throws Exception {
        InputDevice own = pad(OWN_PAD);
        GameSplitFirst side = streamingSide();
        side.getIntent().putExtra("Reconnect", true);
        try {
            Messenger mine = besideAnother(side);
            connecting(side);
            for (int press = 0; press < 6; press++) {
                handOver(mine, own, KeyEvent.KEYCODE_BUTTON_A);
                ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS);
            }
            assertFalse(side.isFinishing());
            assertTrue(side.spinner.dialog().isShowing());
        } finally {
            cleanupRecovery(side);
        }
    }

    /** The stick is let go in the game by then, so no release comes to where it was pushed. */
    @Test public void aStickHeldAsTheConnectingScreenGoesSteersNoControlCenter() throws Exception {
        InputDevice own = pad(OWN_PAD);
        GameSplitFirst side = streamingSide();
        try {
            Messenger mine = besideAnother(side);
            connecting(side);
            handOver(mine, stickDown(own));
            side.streamConnection.dismissConnecting();
            side.connecting = false;
            side.connected = true;
            List<Integer> steered = new ArrayList<>();
            openMenu(side, steered);
            ShadowLooper.idleMainLooper(2, TimeUnit.SECONDS);
            assertEquals(List.of(), steered);
            handOver(mine, stickDown(own));
            ShadowLooper.idleMainLooper(2, TimeUnit.SECONDS);
            assertTrue("pushed again, it steers and repeats: " + steered.size(), steered.size() > 5);
        } finally {
            cleanupRecovery(side);
        }
    }

    @Test public void aStickHeldAsASideGoesSteersNothingMore() throws Exception {
        InputDevice own = pad(OWN_PAD);
        GameSplitFirst side = streamingSide();
        try {
            Messenger mine = besideAnother(side);
            List<Integer> steered = new ArrayList<>();
            openMenu(side, steered);
            handOver(mine, stickDown(own));
            assertEquals(List.of(KeyEvent.KEYCODE_DPAD_DOWN), steered);
            side.split.release(false);
            ShadowLooper.idleMainLooper(2, TimeUnit.SECONDS);
            assertEquals(1, steered.size());
        } finally {
            cleanupRecovery(side);
        }
    }

    /** Whoever is still pressing the game's buttons reads first why the stream ended. */
    @Test public void pressesMeantForTheLostGameDoNotLeaveTheFailurePage() throws Exception {
        InputDevice own = pad(OWN_PAD);
        GameSplitFirst side = streamingSide();
        try {
            Messenger mine = besideAnother(side);
            side.streamRecovery.showReconnectDialog(R.string.conn_terminated_title, "Lost connection");
            ShadowLooper.idleMainLooper();
            Dialog page = side.streamMenu;
            for (int press = 0; press < 6; press++) {
                handOver(mine, own, KeyEvent.KEYCODE_BUTTON_A);
                ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS);
                assertTrue("press " + press, page.isShowing());
            }
            ShadowLooper.idleMainLooper(2, TimeUnit.SECONDS);
            handOver(mine, own, KeyEvent.KEYCODE_BUTTON_B);
            assertTrue("after a quiet second its buttons count", side.isFinishing());
        } finally {
            cleanupRecovery(side);
        }
    }

    /** The stream ends for good with its Control Center open: the other player's game stays in sight. */
    @Test public void howTheStreamEndedIsSaidInItsHalf() {
        GameSplitFirst side = streamingSide();
        try {
            SplitOverlayFirst screen = openMenu(side, new ArrayList<>());
            side.streamRecovery.showReconnectDialog(R.string.conn_terminated_title, "Lost connection");
            ShadowLooper.idleMainLooper(2, TimeUnit.SECONDS);
            assertTrue(side.streamMenu.isShowing());
            assertNotSame(standsOn(screen.getWindow()), standsOn(side.streamMenu.getWindow()));
            assertTrue(screen.isFinishing());
        } finally {
            cleanupRecovery(side);
        }
    }

    /** With that page up, "Who plays where" stands over both sides as ever, and leaves the page where it is. */
    @Test public void whoPlaysWhereOpensOverBothSidesBesideThatPage() throws Exception {
        GameSplitFirst side = streamingSide();
        try {
            Messenger mine = besideAnother(side);
            side.streamRecovery.showReconnectDialog(R.string.conn_terminated_title, "Lost connection");
            ShadowLooper.idleMainLooper();
            Dialog page = side.streamMenu;
            state(mine, side, SplitScreenService.NO_SIDE, SplitScreenService.NO_SIDE, true);
            SplitOverlayFirst screen = Robolectric.buildActivity(SplitOverlayFirst.class).setup().get();
            ShadowLooper.idleMainLooper();
            Dialog selector = ReflectionHelpers.getField(side.splitSelector, "selector");
            assertNotNull(selector);
            assertSame(standsOn(screen.getWindow()), standsOn(selector.getWindow()));
            state(mine, side, SplitScreenService.NO_SIDE, SplitScreenService.NO_SIDE, false);
            ShadowLooper.idleMainLooper(2, TimeUnit.SECONDS);
            assertTrue(screen.isFinishing());
            assertTrue(page.isShowing());
        } finally {
            cleanupRecovery(side);
        }
    }

    /** The activity a window belongs to. */
    private static IBinder standsOn(Window window) {
        IBinder token = window.getAttributes().token;
        assertNotNull(token);
        return token;
    }

    /** It ends while the other player has this side's Control Center: that is over, and this side's own player answers. */
    @Test public void theSidesOwnPlayerAnswersHowItsStreamEnded() throws Exception {
        InputDevice own = pad(OWN_PAD);
        GameSplitFirst side = streamingSide();
        try {
            Messenger mine = besideAnother(side);
            state(mine, side, 0, 1, false);
            side.streamRecovery.showReconnectDialog(R.string.conn_terminated_title, "Lost connection");
            ShadowLooper.idleMainLooper(2, TimeUnit.SECONDS);
            handOver(mine, own, KeyEvent.KEYCODE_BUTTON_B);
            assertTrue(side.isFinishing());
        } finally {
            cleanupRecovery(side);
        }
    }

    /** Asked to show the Control Center, a side has another dialog instead: the next one it opens is its own to drive. */
    @Test public void aDialogInTheControlCentersPlaceEndsTheOtherPlayersTurn() throws Exception {
        GameSplitFirst side = streamingSide();
        try {
            Messenger mine = besideAnother(side);
            send(mine, SplitScreenService.MSG_PANEL_SHOW, new Bundle());
            assertTrue(side.splitStage.opening());
            side.split.panelClosed();
            side.split.panelOpened();
            assertEquals(0, ReflectionHelpers.<Integer>getField(side.split, "driver").intValue());
        } finally {
            side.splitStage.release();
            cleanupRecovery(side);
        }
    }

    @Test public void aTvRemoteFollowsTheOpenMenuAndThePadsKeepTheirSides() throws Exception {
        GameSplitFirst side = streamingSide();
        side.tvWindows = true;
        try {
            Messenger mine = besideAnother(side);
            assertTrue(side.layoutChanges());
            KeyEvent ok = remote(KeyEvent.KEYCODE_DPAD_CENTER);
            assertEquals(0, side.split.ownerOf(ok));
            state(mine, side, 1, 1, false);
            assertTrue(side.split.route(ok, false));
            ShadowLooper.idleMainLooper();
            assertEquals(KeyEvent.KEYCODE_DPAD_CENTER, toOther.get(0).getKeyCode());
            state(mine, side, 0, 1, false);
            assertEquals("the menu is here but still operated by the other side", 1, side.split.ownerOf(ok));
            assertEquals(0, side.split.ownerOf(press(pad(OWN_PAD), KeyEvent.KEYCODE_BUTTON_A)[0]));
            assertEquals(1, side.split.ownerOf(press(pad(OTHER_PAD), KeyEvent.KEYCODE_BUTTON_A)[0]));
        } finally {
            cleanupRecovery(side);
        }
    }

    /** A TV window with a real coordinator, counting each reconnect in place. */
    private static CountingSide tvSide(int which) {
        CountingSide side = GameRecoveryTestSupport.establishedGame(CountingSide.class);
        side.setIntent(new android.content.Intent().putExtra(Game.EXTRA_HOST, "pc.test")
                .putExtra(SplitScreen.EXTRA_SIDE, which));
        side.tvWindows = true;
        side.split = new SplitSide(side);
        side.splitStage = new SplitStage(side);
        side.splitSelector = new SplitSelector(side);
        return side;
    }

    private static KeyEvent remote(int key) {
        long now = android.os.SystemClock.uptimeMillis();
        return new KeyEvent(now, now, KeyEvent.ACTION_DOWN, key, 0, 0, 500, 0, 0, InputDevice.SOURCE_DPAD);
    }

    private static void pressRemote(GameSplitSide upper, int key) {
        KeyEvent down = remote(key);
        assertTrue(upper.dispatchKeyEvent(down));
        assertTrue(upper.dispatchKeyEvent(KeyEvent.changeAction(down, KeyEvent.ACTION_UP)));
        ShadowLooper.idleMainLooper();
    }

    @Test public void aTvRemoteRetriesTheFailedLowerGameWithoutTakingTheUpperGamepad() throws Exception {
        IBinder service = Robolectric.buildService(SplitScreenService.class).create().get().onBind(null);
        CountingSide lower = tvSide(0), upper = tvSide(1);
        try {
            lower.split.onServiceConnected(null, service);
            upper.split.onServiceConnected(null, service);
            upper.split.place("pad:" + OTHER_PAD, 1);
            lower.connected = false;
            lower.streamRecovery.showVideoFailure("Lost connection");
            ShadowLooper.idleMainLooper(2, TimeUnit.SECONDS);
            assertEquals(1, upper.split.ownerOf(press(pad(OTHER_PAD), KeyEvent.KEYCODE_BUTTON_A)[0]));
            assertFalse(upper.split.inputTaken());
            assertEquals(0, upper.split.ownerOf(remote(KeyEvent.KEYCODE_DPAD_CENTER)));
            assertTrue(lower.streamMenu.findViewById(R.id.conn_back).requestFocusFromTouch());
            pressRemote(upper, KeyEvent.KEYCODE_DPAD_DOWN);
            assertTrue(lower.streamMenu.findViewById(R.id.conn_retry).hasFocus());
            pressRemote(upper, KeyEvent.KEYCODE_DPAD_CENTER);
            GameRecoveryTestSupport.awaitOnUi(() -> lower.remade == 1);
            assertNull(lower.streamMenu);
            assertEquals(1, upper.split.ownerOf(remote(KeyEvent.KEYCODE_BACK)));
            assertTrue(upper.connected);
            assertNull(upper.streamMenu);
            assertEquals(0, upper.remade);
        } finally {
            cleanupRecovery(lower);
            cleanupRecovery(upper);
        }
    }

    @Test public void aTvRemoteLeavesTheFailedLowerGameAfterRecreationAndTheSurvivorFillsTheScreen() throws Exception {
        IBinder service = Robolectric.buildService(SplitScreenService.class).create().get().onBind(null);
        CountingSide old = tvSide(0), lower = tvSide(0), upper = tvSide(1);
        try {
            upper.split.onServiceConnected(null, service);
            old.streamRecovery.showVideoFailure("Lost connection");
            old.split.onServiceConnected(null, service);
            ShadowLooper.idleMainLooper();
            assertEquals(0, upper.split.ownerOf(remote(KeyEvent.KEYCODE_BACK)));
            lower.split.onServiceConnected(null, service);
            ShadowLooper.idleMainLooper();
            assertEquals(1, upper.split.ownerOf(remote(KeyEvent.KEYCODE_BACK)));
            lower.connected = false;
            lower.streamRecovery.showReconnectDialog(R.string.conn_error_title, "Could not start");
            old.streamMenu.dismiss();
            ShadowLooper.idleMainLooper();
            assertEquals(0, upper.split.ownerOf(remote(KeyEvent.KEYCODE_BACK)));
            pressRemote(upper, KeyEvent.KEYCODE_BACK);
            assertTrue(lower.isFinishing());
            assertNull(upper.streamMenu);
            assertTrue(upper.connected);
            lower.split.release(true);
            GameRecoveryTestSupport.awaitOnUi(() -> upper.remade == 1);
            assertTrue(upper.split.alone());
            assertTrue(upper.getIntent().getBooleanExtra(SplitScreen.EXTRA_ALONE, false));
        } finally {
            cleanupRecovery(old);
            cleanupRecovery(lower);
            cleanupRecovery(upper);
        }
    }

    /** The keyboard plays on the other side: its volume keys are the device's all the same. */
    @Test public void theVolumeKeysBelongToTheWindowThatGotThem() {
        InputDevice keys = ShadowInputDevice.makeInputDeviceNamed("Keys");
        ReflectionHelpers.setField(keys, "mId", 3);
        ReflectionHelpers.setField(keys, "mSources", InputDevice.SOURCE_KEYBOARD);
        ReflectionHelpers.setField(keys, "mMotionRanges", new ArrayList<InputDevice.MotionRange>());
        GameSplitFirst side = streamingSide();
        side.getIntent().putExtra(SplitScreen.EXTRA_PLACED, "[[\"keyboard_mouse\",1]]");
        SplitSide split = new SplitSide(side);
        try {
            for (int key : new int[] {KeyEvent.KEYCODE_VOLUME_UP, KeyEvent.KEYCODE_VOLUME_DOWN, KeyEvent.KEYCODE_VOLUME_MUTE,
                    KeyEvent.KEYCODE_CAMERA, KeyEvent.KEYCODE_HEADSETHOOK}) {
                assertEquals(KeyEvent.keyCodeToString(key), SplitSide.ANY, split.ownerOf(keyOf(keys, key)));
            }
            for (int key : new int[] {KeyEvent.KEYCODE_W, KeyEvent.KEYCODE_ESCAPE, KeyEvent.KEYCODE_BACK, KeyEvent.KEYCODE_MENU,
                    KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE}) {
                assertEquals(KeyEvent.keyCodeToString(key), 1, split.ownerOf(keyOf(keys, key)));
            }
        } finally {
            cleanupRecovery(side);
        }
    }

    private static KeyEvent keyOf(InputDevice device, int key) {
        KeyEvent event = new KeyEvent(0, 0, KeyEvent.ACTION_DOWN, key, 0, 0, device.getId(), 0, 0, InputDevice.SOURCE_KEYBOARD);
        shadowOf(event).setDevice(device);
        return event;
    }

    /** The stream ends while the screen over both sides opens for the Control Center it was asked to show. */
    @Test public void aSideThatCouldNotShowTheControlCenterDrivesTheNextOneItOpens() throws Exception {
        IBinder binder = Robolectric.buildService(SplitScreenService.class).create().get().onBind(null);
        Messenger service = new Messenger(binder);
        int[] heard = new int[2];
        Message hello = Message.obtain(null, SplitScreenService.MSG_HELLO, 1, 0);
        hello.setData(new Bundle());
        hello.replyTo = new Messenger(new Handler(Looper.getMainLooper(), state -> {
            if (state.what == SplitScreenService.MSG_STATE) {
                heard[0] = state.getData().getInt(SplitScreenService.KEY_PANEL);
                heard[1] = state.getData().getInt(SplitScreenService.KEY_DRIVER);
            }
            return true;
        }));
        service.send(hello);
        GameSplitFirst side = streamingSide();
        try {
            side.split.onServiceConnected(null, binder);
            service.send(Message.obtain(null, SplitScreenService.MSG_PANEL, 1, 1));
            Message show = Message.obtain(null, SplitScreenService.MSG_PANEL_SHOW, 0, 0);
            show.setData(new Bundle());
            service.send(show);
            ShadowLooper.idleMainLooper();
            assertTrue("waits for the screen over both sides", side.splitStage.opening());
            side.connected = false;
            ShadowLooper.idleMainLooper(2, TimeUnit.SECONDS);
            assertNull(side.streamMenu);
            assertArrayEquals("it stays on the other side", new int[] {1, 1}, heard);
            side.split.panelOpened();
            ShadowLooper.idleMainLooper();
            assertArrayEquals(new int[] {0, 0}, heard);
        } finally {
            cleanupRecovery(side);
        }
    }

    /** Should the screen over both sides not come, the dialog opens in the side's half, and only once. */
    @Test public void withoutTheScreenOverBothSidesADialogOpensInItsHalf() {
        GameSplitFirst side = streamingSide();
        try {
            SplitStage stage = side.splitStage;
            List<Boolean> opened = new ArrayList<>();
            stage.with(() -> opened.add(stage.ready()));
            assertFalse(stage.ready());
            ShadowLooper.idleMainLooper(4, TimeUnit.SECONDS);
            assertEquals(List.of(true), opened);
            assertNull(stage.window());
            assertFalse("the next one asks for the screen again", stage.ready());
            SplitOverlayFirst late = Robolectric.buildActivity(SplitOverlayFirst.class).get();
            stage.opened(late);
            assertTrue("it would lie over both games", late.isFinishing());
        } finally {
            cleanupRecovery(side);
        }
    }

    /** If that screen comes just as the wait for it ends, the dialog stands on it and not under it. */
    @Test public void aDialogStandsOnTheScreenThatComesAsTheWaitEnds() {
        GameSplitFirst side = streamingSide();
        try {
            Dialog menu = new Dialog(side);
            side.splitStage.with(() -> side.menuActions.showStreamDialog(menu));
            ActivityController<SplitOverlayFirst> opening = Robolectric.buildActivity(SplitOverlayFirst.class).create();
            SplitOverlayFirst screen = opening.get();
            // The wait runs out while Android attaches the screen: its end is due before the step the screen posts for the dialog.
            Window.Callback own = screen.getWindow().getCallback();
            screen.getWindow().setCallback((Window.Callback) Proxy.newProxyInstance(getClass().getClassLoader(),
                    new Class<?>[] {Window.Callback.class}, (proxy, method, args) -> {
                        if (method.getName().equals("onAttachedToWindow")) ShadowSystemClock.advanceBy(Duration.ofSeconds(4));
                        return method.invoke(own, args);
                    }));
            opening.start().postCreate(null).resume().visible();
            ShadowLooper.idleMainLooper();
            assertTrue(menu.isShowing());
            assertFalse(screen.isFinishing());
            assertSame(standsOn(screen.getWindow()), standsOn(menu.getWindow()));
        } finally {
            cleanupRecovery(side);
        }
    }
}
