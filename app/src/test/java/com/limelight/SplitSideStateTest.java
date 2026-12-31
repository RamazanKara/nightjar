package com.limelight;

import android.app.Application;
import android.app.Dialog;
import android.content.Context;
import android.content.Intent;
import android.hardware.input.InputManager;
import android.os.Binder;
import android.os.Bundle;
import android.os.DeadObjectException;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.Message;
import android.os.Messenger;
import android.os.Parcel;
import android.view.InputDevice;
import android.view.InputEvent;
import android.view.KeyEvent;
import android.view.MotionEvent;

import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.input.capture.NullCaptureProvider;
import com.limelight.nvstream.http.NvApp;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowInputDevice;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;
import org.robolectric.util.ReflectionHelpers.ClassParameter;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

/**
 * Tests that a split screen side ({@link SplitSide}) goes on with the split screen as it is now after a reconnect, and that
 * its controllers play whichever window has the focus, until something asks for all of them.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni", qualifiers = "w1920dp-h1080dp-land-mdpi")
public class SplitSideStateTest {
    private static final int OWN_PAD = 21, OTHER_PAD = 22, NEW_PAD = 23;
    private static final String PLACED = "[[\"keyboard_mouse\",0],[\"pad:21\",0],[\"pad:22\",1]]";

    /** A side whose second start is only noted: Robolectric has no screen to make it again on. */
    public static class Side extends GameSplitSide {
        int remade;
        boolean countStarts;
        int startedAgain;
        final List<Integer> played = new ArrayList<>();

        @Override public void recreate() { remade++; }
        /** As Android has it: each half of the screen counts as multi-window. Null for the whole screen. */
        android.graphics.Rect half;
        @Override public boolean isInMultiWindowMode() { return half != null; }
        @Override android.graphics.Rect windowBounds() { return half; }
        @Override void startAgain() {
            if (countStarts) startedAgain++;
            else super.startAgain();
        }
        @Override void playForwardedKey(KeyEvent event) { played.add(event.getKeyCode()); }
    }

    private Side side;
    private Messenger toSide;
    private final Bundle state = new Bundle();
    private final Messenger other = new Messenger(new Handler(Looper.getMainLooper(), message -> true));

    @Before public void start() throws Exception {
        shadowOf(RuntimeEnvironment.getApplication()).declareComponentUnbindable(new android.content.ComponentName(
                "com.nvidia.blakepairing", "com.nvidia.blakepairing.AccessoryService"));
        side = Robolectric.buildActivity(Side.class).get();
        side.setTheme(R.style.AppTheme);
        side.prefConfig = new PreferenceConfiguration();
        side.prefConfig.fps = 60;
        side.app = new NvApp("Game", 73, false);
        side.conn = new GameRecoveryTestSupport.MuteConnection();
        side.tombstonePrefs = side.getSharedPreferences("split-test", 0);
        side.inputCaptureProvider = new NullCaptureProvider();
        side.foreground = side.connected = side.grabbedInput = true;
        side.setIntent(new Intent().putExtra(SplitScreen.EXTRA_SIDE, 0).putExtra(SplitScreen.EXTRA_LAYOUT, "side_by_side")
                .putExtra(SplitScreen.EXTRA_SHARE, 40).putExtra(SplitScreen.EXTRA_BITRATE, 40_000)
                .putExtra(SplitScreen.EXTRA_FULL_SIZE, new int[] {1920, 1080})
                .putExtra(SplitScreen.EXTRA_PLACED, PLACED).putExtra(SplitScreen.EXTRA_SELECTOR, true));
        side.split = new SplitSide(side);
        side.splitStage = new SplitStage(side);
        side.splitSelector = new SplitSelector(side);
        toSide = hello().replyTo;
        state.putParcelable(SplitScreenService.KEY_PEER, other);
        state.putString(SplitScreenService.KEY_PLACED, PLACED);
        state.putInt(SplitScreenService.KEY_SHARE, 40);
        say();
    }

    @After public void stop() {
        if (side.controllerHandler != null) side.controllerHandler.destroy();
        side.splitStage.release();
        side.bitrateHandler.removeCallbacksAndMessages(null);
        ControllerHandler.setPadsOfThisProcess(id -> true);
    }

    /** What the side tells a coordinator it was just connected to. */
    private Message hello() {
        Message[] heard = new Message[1];
        side.split.onServiceConnected(null, new Messenger(new Handler(Looper.getMainLooper(), message -> {
            if (message.what == SplitScreenService.MSG_HELLO) heard[0] = Message.obtain(message);
            return true;
        })).getBinder());
        ShadowLooper.idleMainLooper();
        return heard[0];
    }

    private void tell(int what, Bundle data) throws Exception {
        Message message = Message.obtain(null, what);
        message.setData(data);
        toSide.send(message);
        ShadowLooper.idleMainLooper();
    }

    /** The coordinator says {@link #state}. */
    private void say() throws Exception {
        tell(SplitScreenService.MSG_STATE, new Bundle(state));
    }

    private static InputDevice pad(int id) {
        InputDevice pad = ShadowInputDevice.makeInputDeviceNamed("Pad " + id);
        ReflectionHelpers.setField(pad, "mId", id);
        ReflectionHelpers.setField(pad, "mSources", InputDevice.SOURCE_GAMEPAD | InputDevice.SOURCE_JOYSTICK);
        ReflectionHelpers.setField(pad, "mKeyboardType", InputDevice.KEYBOARD_TYPE_NONE);
        ReflectionHelpers.setField(pad, "mIsExternal", true);
        ReflectionHelpers.setField(pad, "mMotionRanges", new ArrayList<InputDevice.MotionRange>());
        for (int axis : new int[] {MotionEvent.AXIS_X, MotionEvent.AXIS_Y}) {
            ReflectionHelpers.callInstanceMethod(pad, "addMotionRange", ClassParameter.from(int.class, axis),
                    ClassParameter.from(int.class, InputDevice.SOURCE_JOYSTICK), ClassParameter.from(float.class, -1f),
                    ClassParameter.from(float.class, 1f), ClassParameter.from(float.class, 0f),
                    ClassParameter.from(float.class, 0f), ClassParameter.from(float.class, 0f));
        }
        return pad;
    }

    /** A press of A on one of the pads, as this side's window or the other side's hands it over. */
    private static KeyEvent press(int pad) {
        KeyEvent event = new KeyEvent(0, 0, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_A, 0, 0, pad, 0, 0,
                InputDevice.SOURCE_GAMEPAD);
        shadowOf((InputEvent) event).setDevice(pad(pad));
        return event;
    }

    private void handOver(KeyEvent event) throws Exception {
        Bundle data = new Bundle();
        data.putParcelable(SplitScreenService.KEY_EVENT, event);
        tell(SplitScreenService.MSG_INPUT, data);
    }

    /** The start a side made for itself as its stream dropped, at the rate and step it had settled on. */
    private Intent retry() {
        return new Intent(side.getIntent()).putExtra(GameRecovery.EXTRA_RECOVERY_MANUAL_BITRATE, 16_000)
                .putExtra(GameRecovery.EXTRA_RECOVERY_QUALITY_STEP, new int[] {640, 720, 60});
    }

    private void drop() {
        side.connected = false;
        side.recoveryHandoffInProgress = true;
    }

    @Test public void aSideThatReconnectsAsTheOtherEndsTakesTheWholeScreen() throws Exception {
        side.getIntent().putExtra(Game.EXTRA_SYSTEM_KEYS, false);
        Intent retry = retry();
        drop();
        tell(SplitScreenService.MSG_ALONE, new Bundle());
        side.streamRecovery.handOff(retry);
        assertEquals(1, side.remade);
        assertTrue(side.getIntent().getBooleanExtra(SplitScreen.EXTRA_ALONE, false));
        assertFalse("its share", side.getIntent().hasExtra(GameRecovery.EXTRA_RECOVERY_MANUAL_BITRATE));
        assertFalse("its half", side.getIntent().hasExtra(GameRecovery.EXTRA_RECOVERY_QUALITY_STEP));
        assertEquals("a reconnect keeps the system keys' choice", Boolean.FALSE, side.systemKeysToggled());
        PreferenceConfiguration config = new PreferenceConfiguration();
        config.fps = 60;
        SplitScreen.configureSide(config, side.getIntent());
        assertEquals(1920, config.width);
        assertEquals(40_000, config.bitrate);
        assertTrue("every controller is its own then", new SplitSide(side).ownsPad(OTHER_PAD));
    }

    /** The side left when the other ended offers "Split screen" again: it starts as a stream of its own, which opens the setup. */
    @Test public void theSideLeftAloneOffersSplitScreenAgain() throws Exception {
        GameMenuActions menu = new GameMenuActions(side);
        assertTrue("in a split screen", menu.splitScreenOffered(false));
        side.getIntent().putExtra(SplitScreen.EXTRA_ALONE, true).putExtra(Game.EXTRA_PC_UUID, "this-pc");
        side.split = new SplitSide(side);
        // Left from a reconnect of the side: a stream of its own begins without it.
        side.getIntent().putExtra(GameRecovery.EXTRA_RECOVERY_QUALITY_STEP, new int[] {640, 720, 60});
        // The side came back from a trip to Home long ago: its minute to reconnect is over.
        side.getIntent().putExtra(Game.EXTRA_TRIP_RESUME_STARTED, 1L).putExtra("RecoveryAttempts", 1);
        side.getIntent().putExtra(Game.EXTRA_SYSTEM_KEYS, false);
        com.limelight.computers.ComputerDatabaseManager database =
                new com.limelight.computers.ComputerDatabaseManager(RuntimeEnvironment.getApplication());
        com.limelight.nvstream.http.ComputerDetails pc = new com.limelight.nvstream.http.ComputerDetails();
        pc.uuid = "other-pc";
        pc.name = "Other PC";
        pc.serverCert = com.limelight.nativeapi.NativeApiFixtures.certificate();
        database.updateComputer(pc);
        database.close();
        Thread reader = menu.readOtherPcs();
        assertNotNull("the side left alone learns of the other PCs", reader);
        reader.join(10_000);
        ShadowLooper.idleMainLooper();
        assertTrue(menu.splitScreenOffered(true));
        assertFalse("a device that can't split", menu.splitScreenOffered(false));

        side.conn.setMicrophoneMuted(true);
        menu.showSplitScreen();
        Intent own = shadowOf(side).getNextStartedActivity();
        assertNotNull(own);
        assertEquals(Game.class.getName(), own.getComponent().getClassName());
        assertEquals("this-pc", own.getStringExtra(Game.EXTRA_PC_UUID));
        assertTrue("the game keeps running", own.getBooleanExtra(Game.EXTRA_JOIN_RUNNING, false));
        assertTrue(own.getBooleanExtra(SplitScreen.EXTRA_OPEN_SETUP, false));
        assertFalse(own.hasExtra(SplitScreen.EXTRA_SIDE));
        assertFalse(own.hasExtra(SplitScreen.EXTRA_ALONE));
        assertFalse(own.hasExtra(SplitScreen.EXTRA_BITRATE));
        assertFalse(own.hasExtra(GameRecovery.EXTRA_RECOVERY_QUALITY_STEP));
        assertFalse("no trip resume", own.hasExtra(Game.EXTRA_TRIP_RESUME_STARTED));
        assertFalse(own.hasExtra("RecoveryAttempts"));
        assertFalse("a stream of its own follows the setting", own.hasExtra(Game.EXTRA_SYSTEM_KEYS));
        assertTrue("muted stays muted", own.getBooleanExtra(Game.EXTRA_MICROPHONE_MUTED, false));
        assertTrue(side.isFinishing());
    }

    /**
     * Every extra the stream screen and its recovery put on a start is one that a stream of its own keeps, or one that
     * belongs to the start before. A new one fails here until it is named in one of the two.
     */
    @Test public void everyExtraOfAStartIsKeptOrLeftBehind() throws Exception {
        List<String> kept = Arrays.asList(Game.EXTRA_HOST, Game.EXTRA_PORT, Game.EXTRA_HTTPS_PORT, Game.EXTRA_APP_NAME,
                Game.EXTRA_APP_ID, Game.EXTRA_APP_UUID, Game.EXTRA_APP_STABLE_ID, Game.EXTRA_APP_ART_KEY, Game.EXTRA_APP_HDR,
                Game.EXTRA_MONITOR_RESUME, Game.EXTRA_SMALL_STREAM_INPUT_ONLY, Game.EXTRA_UNIQUEID, Game.EXTRA_PC_UUID,
                Game.EXTRA_PC_NAME, Game.EXTRA_SERVER_ID, Game.EXTRA_SERVER_CERT, Game.EXTRA_JOIN_RUNNING,
                // What the player set, and what this device was found unable to do.
                Game.EXTRA_MICROPHONE_MUTED, Game.EXTRA_MOUSE_MODE_LOCK, Game.EXTRA_MAGNIFIER_OPEN, Game.EXTRA_PACKED_OFF,
                Game.EXTRA_SPDIF_OFF,
                "rubylight.passthroughNotice", "rubylight.guardedResume");
        List<String> left = Arrays.asList(Game.EXTRA_REPLACED_APP_NAME, Game.EXTRA_PAUSE_AND_PLAY, Game.EXTRA_STREAM_NETWORK,
                Game.EXTRA_STREAM_PROFILE, Game.EXTRA_SHORTCUT_TITLE,
                Game.EXTRA_RECOVERY_MEDIA_FAILURE, Game.EXTRA_TRIP_RESUME_STARTED, "rubylight.tripBudget",
                "rubylight.outputResumeOnly", "RecoveryAttempts", "RecoveryStarted", "RecoveryVideoShown", "Reconnect",
                GameRecovery.EXTRA_RECOVERY_RELAUNCH, GameRecovery.EXTRA_RECOVERY_MANUAL_BITRATE,
                GameRecovery.EXTRA_RECOVERY_AUTO_BITRATE, GameRecovery.EXTRA_RECOVERY_QUALITY_STEP,
                GameRecovery.EXTRA_RECOVERY_PACKET_SIZE, GameRecovery.EXTRA_RECOVERY_PACKET_NETWORK,
                Game.EXTRA_SYSTEM_KEYS);
        java.util.Map<String, String> extras = new java.util.TreeMap<>();
        for (Class<?> owner : new Class<?>[] {Game.class, GameRecovery.class}) {
            for (java.lang.reflect.Field field : owner.getDeclaredFields()) {
                if (!field.getName().startsWith("EXTRA_") || field.getType() != String.class) continue;
                field.setAccessible(true);
                extras.put((String) field.get(null), field.getName());
            }
        }
        Intent before = new Intent();
        for (String key : extras.keySet()) before.putExtra(key, "of the start before");
        Intent own = SplitScreen.ownStream(before);
        for (java.util.Map.Entry<String, String> extra : extras.entrySet()) {
            assertTrue(extra.getValue() + ": name it as kept or as left behind",
                    kept.contains(extra.getKey()) != left.contains(extra.getKey()));
            assertEquals(extra.getValue(), kept.contains(extra.getKey()), own.hasExtra(extra.getKey()));
        }
    }

    @Test public void aSideThatBeganWithPauseAndPlayCanOnlyRejoinWhenItTakesTheWholeScreen() {
        Intent own = SplitScreen.ownStream(side.getIntent().putExtra(Game.EXTRA_PAUSE_AND_PLAY, "single press"));
        assertFalse(own.hasExtra(Game.EXTRA_PAUSE_AND_PLAY));
        side.setIntent(own);
        assertTrue(side.streamRecovery.isResumeOnlyStream());
        assertTrue(side.streamRecovery.isJoinRunningStream());
    }

    /** The side's own stream is the same stream coming back: it asks for no PIN, as a reconnect by itself does not. */
    @Test public void theStreamOfItsOwnAsksNoPinAsAReconnectDoesNot() throws Exception {
        com.limelight.pin.PinGate.resetForTests();
        com.limelight.pin.PinStore store = new com.limelight.pin.PinStore(RuntimeEnvironment.getApplication());
        store.setPin("2468".getBytes(java.nio.charset.StandardCharsets.US_ASCII));
        store.setMode(com.limelight.pin.PinStore.Mode.STREAMS);
        try {
            side.getIntent().putExtra(SplitScreen.EXTRA_ALONE, true).putExtra(Game.EXTRA_PC_UUID, "this-pc");
            side.split = new SplitSide(side);
            assertTrue("a new start on this PC would ask", com.limelight.pin.PinGate.streamLocked(side, "this-pc"));
            new GameMenuActions(side).showSplitScreen();
            assertEquals(Game.class.getName(), shadowOf(side).getNextStartedActivity().getComponent().getClassName());
        } finally {
            store.setMode(com.limelight.pin.PinStore.Mode.OFF);
            com.limelight.pin.PinGate.resetForTests();
            com.limelight.pin.PinStore.clearForTests(RuntimeEnvironment.getApplication());
        }
    }

    /** A stream that ends for split screen says so to the sides that start in its place. */
    @Test public void leavingForSplitScreenKeepsTheMicrophoneMuted() {
        side.conn.setMicrophoneMuted(true);
        new GameMenuActions(side).leaveForSplitScreen();
        assertTrue(side.getIntent().getBooleanExtra(Game.EXTRA_MICROPHONE_MUTED, false));
        assertTrue(side.isFinishing());
    }

    @Test public void aReconnectGoesOnWithTheShareTheLayoutAndThePlayersOfNow() throws Exception {
        Intent retry = retry();
        drop();
        String moved = "[[\"keyboard_mouse\",1],[\"pad:21\",1],[\"pad:22\",0]]";
        state.putString(SplitScreenService.KEY_PLACED, moved);
        state.putInt(SplitScreenService.KEY_SHARE, 70);
        state.putString(SplitScreenService.KEY_LAYOUT, "top_bottom");
        say();
        side.streamRecovery.handOff(retry);
        Intent next = side.getIntent();
        assertEquals(70, next.getIntExtra(SplitScreen.EXTRA_SHARE, 0));
        assertEquals("top_bottom", next.getStringExtra(SplitScreen.EXTRA_LAYOUT));
        assertEquals(moved, next.getStringExtra(SplitScreen.EXTRA_PLACED));
        assertFalse("closed since", next.getBooleanExtra(SplitScreen.EXTRA_SELECTOR, true));
        assertFalse("the rate of the share before", next.hasExtra(GameRecovery.EXTRA_RECOVERY_MANUAL_BITRATE));
        assertFalse(next.getBooleanExtra(SplitScreen.EXTRA_ALONE, false));
    }

    private void turnTo(String qualifiers) {
        RuntimeEnvironment.setQualifiers(qualifiers);
        android.util.DisplayMetrics screen = RuntimeEnvironment.getApplication().getResources().getDisplayMetrics();
        side.half = new android.graphics.Rect(0, 0, screen.widthPixels / 2 - 1, screen.heightPixels);
        side.onConfigurationChanged(RuntimeEnvironment.getApplication().getResources().getConfiguration());
        shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofSeconds(2));
    }

    /** The device is turned while both play: each side starts again once in the new shape, and back again (nightjar#545). */
    @Test public void aTurnedScreenGivesTheSideItsNewShape() {
        side.countStarts = true;
        turnTo("+land");
        assertEquals("nothing turned", 0, side.startedAgain);
        turnTo("w1080dp-h1920dp-port-mdpi");
        assertEquals(1, side.startedAgain);
        Intent retry = retry();
        drop();
        side.streamRecovery.handOff(retry);
        org.junit.Assert.assertArrayEquals(new int[] {1080, 1920},
                side.getIntent().getIntArrayExtra(SplitScreen.EXTRA_FULL_SIZE));
        assertFalse("its size before", side.getIntent().hasExtra(GameRecovery.EXTRA_RECOVERY_QUALITY_STEP));
        side.connected = true;
        turnTo("+port");
        assertEquals("it has that shape now", 1, side.startedAgain);
        turnTo("w1920dp-h1080dp-land-mdpi");
        assertEquals(2, side.startedAgain);
        // Both sides in a window on a screen that turns: their size stays.
        RuntimeEnvironment.setQualifiers("w1080dp-h1920dp-port-mdpi");
        side.half = new android.graphics.Rect(0, 0, 540, 960);
        side.onConfigurationChanged(RuntimeEnvironment.getApplication().getResources().getConfiguration());
        shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofSeconds(2));
        assertEquals("in a window", 2, side.startedAgain);
    }

    /** A size picked in the setup, while a foldable opens, closes and half opens: one new start for a turned screen, none for the rest. */
    @Test public void aFoldableStartsAPickedSizeAgainOnlyWhereItsScreenTurned() {
        shadowOf(RuntimeEnvironment.getApplication().getPackageManager())
                .setSystemFeature(android.content.pm.PackageManager.FEATURE_SENSOR_HINGE_ANGLE, true);
        side.countStarts = true;
        side.getIntent().putExtra(SplitScreen.EXTRA_FULL_SIZE, new int[] {1080, 2520});
        turnTo("w1080dp-h2520dp-port-mdpi");
        assertEquals("the cover screen as it was", 0, side.startedAgain);
        turnTo("w1968dp-h2184dp-port-mdpi");
        assertEquals("opened, still upright", 0, side.startedAgain);
        turnTo("w1968dp-h2184dp-port-mdpi");
        assertEquals("half open: the same screen", 0, side.startedAgain);
        // On the way the display passes through the other shape: nothing happens before it rests.
        for (String step : new String[] {"w2520dp-h1080dp-land-mdpi", "w1080dp-h2520dp-port-mdpi"}) {
            RuntimeEnvironment.setQualifiers(step);
            android.util.DisplayMetrics screen = RuntimeEnvironment.getApplication().getResources().getDisplayMetrics();
            side.half = new android.graphics.Rect(0, 0, screen.widthPixels / 2 - 1, screen.heightPixels);
            side.onConfigurationChanged(RuntimeEnvironment.getApplication().getResources().getConfiguration());
            shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(500));
        }
        shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofSeconds(2));
        assertEquals("closed, still upright", 0, side.startedAgain);
        // Opened to an inner screen that lies on its side, in two steps: one start.
        for (String step : new String[] {"w2208dp-h1080dp-land-mdpi", "w2208dp-h1840dp-land-mdpi"}) {
            RuntimeEnvironment.setQualifiers(step);
            android.util.DisplayMetrics screen = RuntimeEnvironment.getApplication().getResources().getDisplayMetrics();
            side.half = new android.graphics.Rect(0, 0, screen.widthPixels / 2 - 1, screen.heightPixels);
            side.onConfigurationChanged(RuntimeEnvironment.getApplication().getResources().getConfiguration());
            shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(500));
        }
        shadowOf(Looper.getMainLooper()).idleFor(java.time.Duration.ofSeconds(2));
        assertEquals("opened to a wide screen", 1, side.startedAgain);
    }

    private void startedIn(int width, int height) {
        Intent retry = retry();
        drop();
        side.streamRecovery.handOff(retry);
        org.junit.Assert.assertArrayEquals(new int[] {width, height},
                side.getIntent().getIntArrayExtra(SplitScreen.EXTRA_FULL_SIZE));
        assertFalse("its size before", side.getIntent().hasExtra(GameRecovery.EXTRA_RECOVERY_QUALITY_STEP));
        side.connected = true;
    }

    /** The screen's own size, while a foldable opens and closes: each side starts again once at the panel in use. */
    @Test @Config(sdk = 33) public void aFoldableStartsTheSideAgainAtThePanelInUse() {
        shadowOf(RuntimeEnvironment.getApplication().getPackageManager())
                .setSystemFeature(android.content.pm.PackageManager.FEATURE_SENSOR_HINGE_ANGLE, true);
        side.countStarts = true;
        side.getIntent().putExtra(SplitScreen.EXTRA_FULL_SIZE, new int[] {1080, 2520}).putExtra(SplitScreen.EXTRA_OWN_SIZE, true);
        turnTo("w1080dp-h2520dp-port-mdpi");
        assertEquals("the cover screen as it was", 0, side.startedAgain);
        turnTo("w1968dp-h2184dp-port-mdpi");
        assertEquals("opened, still upright", 1, side.startedAgain);
        startedIn(1968, 2184);
        turnTo("w1968dp-h2184dp-port-mdpi");
        assertEquals("half open: the same screen", 1, side.startedAgain);
        turnTo("w1080dp-h2520dp-port-mdpi");
        assertEquals("closed", 2, side.startedAgain);
        startedIn(1080, 2520);
        turnTo("w2184dp-h1968dp-land-mdpi");
        assertEquals("opened and turned at once", 3, side.startedAgain);
        startedIn(2184, 1968);
    }

    /** A TV or tablet whose screen takes another size is no foldable: the stream itself may have picked that mode. */
    @Test @Config(sdk = 33) public void aScreenThatDoesNotFoldKeepsTheSizeItStartedWith() {
        side.countStarts = true;
        side.getIntent().putExtra(SplitScreen.EXTRA_OWN_SIZE, true);
        turnTo("w3840dp-h2160dp-land-mdpi");
        assertEquals(0, side.startedAgain);
    }

    /** The Orientation setting turns a whole stream, never the half split screen gave a side. */
    @Test public void theOrientationSettingLeavesTheHalfAlone() {
        for (int mode : new int[] {com.limelight.ui.StreamOrientation.PORTRAIT, com.limelight.ui.StreamOrientation.ROTATE}) {
            side.streamOrientation = mode;
            side.prefConfig.virtualDisplay = true;
            side.prefConfig.width = 1600;
            side.prefConfig.height = 1276;
            side.videoOutput.startInWindowShape(com.limelight.nvstream.http.TestHosts.fixture("rubylight-serverinfo.xml"), true);
            assertEquals("1600x1276", side.prefConfig.width + "x" + side.prefConfig.height);
            assertFalse(side.hostShapesStream);
        }
    }

    @Test public void aReconnectWithNothingChangedKeepsItsBitrate() {
        Intent retry = retry();
        drop();
        side.streamRecovery.handOff(retry);
        assertEquals(16_000, side.getIntent().getIntExtra(GameRecovery.EXTRA_RECOVERY_MANUAL_BITRATE, 0));
        assertTrue(side.getIntent().hasExtra(GameRecovery.EXTRA_RECOVERY_QUALITY_STEP));
    }

    @Test public void anotherSplitScreenInItsPlaceBringsItsOwnState() {
        Intent another = new Intent().putExtra(SplitScreen.EXTRA_SIDE, 0).putExtra(SplitScreen.EXTRA_LAYOUT, "top_bottom")
                .putExtra(SplitScreen.EXTRA_SHARE, 60).putExtra(SplitScreen.EXTRA_PLACED, "[[\"keyboard_mouse\",1]]");
        side.onNewIntent(another);
        assertEquals(1, side.remade);
        assertEquals("top_bottom", side.getIntent().getStringExtra(SplitScreen.EXTRA_LAYOUT));
        assertEquals(60, side.getIntent().getIntExtra(SplitScreen.EXTRA_SHARE, 0));
        assertEquals("[[\"keyboard_mouse\",1]]", side.getIntent().getStringExtra(SplitScreen.EXTRA_PLACED));
    }

    @Test public void aCoordinatorMadeAgainHearsWhoPlaysWhereNow() throws Exception {
        String moved = "[[\"keyboard_mouse\",0],[\"pad:21\",1],[\"pad:22\",1]]";
        state.putString(SplitScreenService.KEY_PLACED, moved);
        side.getIntent().putExtra(SplitScreen.EXTRA_STARTED, 7L);
        say();
        Bundle hello = hello().getData();
        assertEquals("which split screen it is of", 7, hello.getLong(SplitScreen.EXTRA_STARTED));
        assertEquals(moved, hello.getString(SplitScreen.EXTRA_PLACED));
        assertFalse("the selector was closed", hello.getBoolean(SplitScreen.EXTRA_SELECTOR, true));
    }

    @Test public void theSideLeftAloneLeavesTheBitrateOfItsShareBehind() throws Exception {
        side.sessionManualBitrate = 16_000;
        tell(SplitScreenService.MSG_ALONE, new Bundle());
        GameRecoveryTestSupport.awaitOnUi(() -> side.remade == 1);
        assertTrue(side.getIntent().getBooleanExtra(SplitScreen.EXTRA_ALONE, false));
        assertEquals(0, side.getIntent().getIntExtra(GameRecovery.EXTRA_RECOVERY_MANUAL_BITRATE, 0));
    }

    @Test public void aStreamOnItsWayAsTheOtherEndsStartsAgainOnceItIsUp() throws Exception {
        // Set up for its half, and not connecting yet: there is nothing to reconnect.
        side.connected = false;
        tell(SplitScreenService.MSG_ALONE, new Bundle());
        assertFalse(side.recoveryHandoffInProgress);
        side.connected = true;
        side.splitStreamStarted();
        GameRecoveryTestSupport.awaitOnUi(() -> side.remade == 1);
        assertTrue(side.getIntent().getBooleanExtra(SplitScreen.EXTRA_ALONE, false));
    }

    @Test public void aShareMovedWhileTheStreamStartsIsSetOnceItIsUp() throws Exception {
        List<Integer> sent = new ArrayList<>();
        side.connected = false;
        state.putInt(SplitScreenService.KEY_SHARE, 70);
        say();
        side.connected = true;
        // The PC is asked first what it counts the bitrate as; until it answered it takes no other.
        side.adaptation.startStreamBitrate(new StreamRateChanges((serial, kbps, mhz) -> sent.add(kbps)));
        side.splitStreamStarted();
        assertTrue(side.adaptation.bitrateWaiting());
        assertEquals(Arrays.asList(0), sent);
        side.adaptation.streamBitrateKnown(side.rateChanges, 16_000);
        ShadowLooper.idleMainLooper(300, TimeUnit.MILLISECONDS);
        assertEquals(Arrays.asList(0, 28_000), sent);
        ShadowLooper.idleMainLooper(300, TimeUnit.MILLISECONDS);
        assertEquals("once", 2, sent.size());
    }

    @Test public void aBitrateSetForTheShareBeforeDoesNotComeBack() throws Exception {
        side.sessionManualBitrate = 16_000;
        side.adaptation.startStreamBitrate(new StreamRateChanges((serial, kbps, mhz) -> true));
        side.adaptation.streamBitrateKnown(side.rateChanges, 16_000);
        state.putInt(SplitScreenService.KEY_SHARE, 70);
        say();
        ShadowLooper.idleMainLooper(300, TimeUnit.MILLISECONDS);
        assertEquals("until the PC has answered", 0, side.sessionManualBitrate);
    }

    @Test public void aNewControllerIsNobodysUntilItWasPlaced() throws Exception {
        InputManager manager = (InputManager) side.getSystemService(Context.INPUT_SERVICE);
        for (int id : new int[] {OWN_PAD, OTHER_PAD, NEW_PAD}) shadowOf(manager).addInputDevice(pad(id));
        assertTrue(side.split.ownsPad(OWN_PAD));
        assertFalse(side.split.ownsPad(OTHER_PAD));
        assertFalse("both sides would tell their PC", side.split.ownsPad(NEW_PAD));
        assertTrue("what the selector never places plays where it is received", side.split.ownsPad(99));
        state.putString(SplitScreenService.KEY_PLACED, PLACED.replace("]]", "],[\"pad:23\",0]]"));
        say();
        assertTrue(side.split.ownsPad(NEW_PAD));
    }

    @Test public void whoAsksAsTheControllersMoveNeverSeesHalfAList() throws Exception {
        java.util.Map<String, Integer> asked = ReflectionHelpers.getField(side.split, "placed");
        assertEquals(3, asked.size());
        state.putString(SplitScreenService.KEY_PLACED, "[[\"keyboard_mouse\",1]]");
        say();
        assertEquals("the list somebody is reading stays as it was", 3, asked.size());
        assertEquals(Integer.valueOf(0), asked.get("pad:21"));
        assertNotSame(asked, ReflectionHelpers.getField(side.split, "placed"));
    }

    private boolean controllersOn() {
        return ReflectionHelpers.getField(side.controllerHandler, "inputEnabled");
    }

    private void withControllers() {
        side.controllerHandler = new ControllerHandler(side, side.conn, null, side.prefConfig);
    }

    @Test public void theControllersOfTheSideWithoutTheFocusRumbleAndAim() throws Exception {
        withControllers();
        side.lifecycle.onWindowFocusChanged(false);
        assertTrue(controllersOn());
        side.touchInput.setInputGrabState(false);
        assertFalse("under its own Control Center", controllersOn());
        side.grabbedInput = true;
        side.foreground = false;
        side.lifecycle.onWindowFocusChanged(false);
        assertFalse("off screen", controllersOn());
        side.foreground = true;
        tell(SplitScreenService.MSG_ALONE, new Bundle());
        side.grabbedInput = true;
        side.lifecycle.onWindowFocusChanged(false);
        assertFalse("alone it is a stream like any other", controllersOn());
    }

    @Test public void theSelectorAndAQuestionLetGoOfWhatIsHeld() throws Exception {
        withControllers();
        Object held = ReflectionHelpers.getField(side.controllerHandler, "defaultContext");
        for (String who : new String[] {SplitScreenService.KEY_SELECTOR, SplitScreenService.KEY_ASKS}) {
            ReflectionHelpers.setField(held, "inputMap", 1);
            if (who.equals(SplitScreenService.KEY_SELECTOR)) state.putBoolean(who, true);
            else state.putInt(who, 1);
            say();
            assertEquals(who, 0, (int) ReflectionHelpers.getField(held, "inputMap"));
            assertFalse(who, controllersOn());
            if (who.equals(SplitScreenService.KEY_SELECTOR)) state.putBoolean(who, false);
            else state.putInt(who, SplitScreenService.NO_SIDE);
            say();
            assertTrue(who, controllersOn());
        }
    }

    @Test public void nothingPlaysUnderTheSelector() throws Exception {
        handOver(press(OWN_PAD));
        assertEquals("the other side's window had it", 1, side.played.size());
        assertFalse("its own window plays it", side.split.route(press(OWN_PAD), false));
        state.putBoolean(SplitScreenService.KEY_SELECTOR, true);
        say();
        handOver(press(OWN_PAD));
        assertEquals(1, side.played.size());
        assertTrue(side.split.route(press(OWN_PAD), false));
        // Once the other side is gone there is no selector.
        state.putParcelable(SplitScreenService.KEY_PEER, null);
        say();
        assertFalse(side.split.route(press(OWN_PAD), false));
    }

    @Test public void underAControlCenterTheOtherPlayerDrivesTheSidePlaysOn() throws Exception {
        state.putInt(SplitScreenService.KEY_PANEL, 0);
        state.putInt(SplitScreenService.KEY_DRIVER, 1);
        say();
        side.splitStage.with(() -> side.menuActions.showStreamDialog(new Dialog(side)));
        Robolectric.buildActivity(SplitOverlayFirst.class).setup();
        ShadowLooper.idleMainLooper();
        assertNotNull(side.streamMenu);
        assertTrue("its sticks and keys", side.grabbedInput);
        state.putInt(SplitScreenService.KEY_DRIVER, 0);
        say();
        side.menuActions.showStreamDialog(new Dialog(side));
        assertFalse("its own player has the menu", side.grabbedInput);
    }

    /** A side's messenger whose process can go. */
    private static final class Process extends Binder {
        boolean gone;
        IBinder.DeathRecipient watch;

        @Override protected boolean onTransact(int code, Parcel data, Parcel reply, int flags) throws android.os.RemoteException {
            if (gone) throw new DeadObjectException();
            return true;
        }

        @Override public void linkToDeath(IBinder.DeathRecipient recipient, int flags) { watch = recipient; }
    }

    /** The two sides of one split screen say hello, with what it was started with. */
    private static void hello(Messenger service, int which, long started, int share, String layout, Messenger to) throws Exception {
        Bundle data = new Bundle();
        data.putLong(SplitScreen.EXTRA_STARTED, started);
        data.putInt(SplitScreen.EXTRA_SHARE, share);
        data.putString(SplitScreen.EXTRA_LAYOUT, layout);
        data.putString(SplitScreen.EXTRA_PLACED, "[[\"keyboard_mouse\"," + (started > 1 ? 1 : 0) + "]]");
        Message message = Message.obtain(null, SplitScreenService.MSG_HELLO, which, 0);
        message.setData(data);
        message.replyTo = to;
        service.send(message);
        ShadowLooper.idleMainLooper();
    }

    /** The sides stay bound to the coordinator while another split screen takes their place, so it serves both. */
    @Test public void anotherSplitScreenTakesNothingOfTheOneBefore() throws Exception {
        Messenger service = new Messenger(Robolectric.buildService(SplitScreenService.class).create().get().onBind(null));
        List<Integer> alone = new ArrayList<>();
        Bundle[] last = new Bundle[1];
        Messenger to = new Messenger(new Handler(Looper.getMainLooper(), message -> {
            if (message.what == SplitScreenService.MSG_ALONE) alone.add(message.what);
            if (message.what == SplitScreenService.MSG_STATE) last[0] = new Bundle(message.getData());
            return true;
        }));
        hello(service, 0, 1, 30, "side_by_side", to);
        hello(service, 1, 1, 30, "side_by_side", to);
        service.send(Message.obtain(null, SplitScreenService.MSG_SHARE, 40, 0));
        // A side that reconnects takes the split screen as it is now, not as it began.
        hello(service, 0, 1, 30, "side_by_side", to);
        assertEquals(40, last[0].getInt(SplitScreenService.KEY_SHARE));
        service.send(Message.obtain(null, SplitScreenService.MSG_ENDED, 1, 0));
        ShadowLooper.idleMainLooper();
        assertEquals(1, alone.size());
        // The side left starts split screen again, in its own place.
        for (int which = 0; which < 2; which++) {
            hello(service, which, 2, 70, "top_bottom", to);
            assertEquals(70, last[0].getInt(SplitScreenService.KEY_SHARE));
            assertEquals("top_bottom", last[0].getString(SplitScreenService.KEY_LAYOUT));
            assertTrue(last[0].getString(SplitScreenService.KEY_PLACED).contains("[\"keyboard_mouse\",1]"));
        }
        assertEquals("no side of this one has ended", 1, alone.size());
    }

    @Test public void aSideThatCrashedAsTheStateWentOutStillEnds() throws Exception {
        Messenger service = new Messenger(Robolectric.buildService(SplitScreenService.class).create().get().onBind(null));
        List<Integer> heard = new ArrayList<>();
        Process second = new Process();
        Messenger[] sides = {new Messenger(new Handler(Looper.getMainLooper(), message -> heard.add(message.what))),
                new Messenger(second)};
        for (int i = 0; i < 2; i++) {
            Message hello = Message.obtain(null, SplitScreenService.MSG_HELLO, i, 0);
            hello.setData(new Bundle());
            hello.replyTo = sides[i];
            service.send(hello);
        }
        ShadowLooper.idleMainLooper();
        second.gone = true;
        service.send(Message.obtain(null, SplitScreenService.MSG_SHARE, 60, 0));
        ShadowLooper.idleMainLooper();
        second.watch.binderDied();
        ShadowLooper.idleMainLooper();
        assertTrue(heard.contains(SplitScreenService.MSG_ALONE));
    }
}
