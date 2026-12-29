package com.limelight;

import android.app.Application;
import android.content.ComponentName;
import android.content.Intent;
import android.graphics.Bitmap;
import android.hardware.display.DisplayManager;
import android.media.MediaCodecInfo.CodecCapabilities;
import android.media.MediaCodecInfo.CodecProfileLevel;
import android.media.MediaFormat;
import android.os.SystemClock;
import android.view.ContextThemeWrapper;
import android.view.Display;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.PixelCopy;
import android.view.View;

import com.limelight.binding.input.driver.UsbDriverService;
import com.limelight.binding.video.MediaCodecHelper;
import com.limelight.grid.assets.DiskAssetLoader;
import com.limelight.nvstream.http.LaunchConfirmation;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.nvstream.jni.NightjarJni;
import com.limelight.ui.LaunchCurtainController;
import com.limelight.ui.StreamPresentation;
import com.limelight.ui.StreamView;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.MediaCodecInfoBuilder;
import org.robolectric.shadows.MediaCodecInfoBuilder.CodecCapabilitiesBuilder;
import org.robolectric.shadows.ShadowDisplayManager;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.shadows.ShadowMediaCodecList;
import org.robolectric.util.ReflectionHelpers;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.util.concurrent.TimeUnit;
import java.util.function.Consumer;

import static com.limelight.GameRecoveryTestSupport.*;
import static org.junit.Assert.*;

/**
 * Tests the last picture a dropped stream keeps on screen while it reconnects ({@link RecoveryHold} and its part of
 * {@link GameRecovery}): when there is one, whose it is, and what ends it.
 */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class GameRecoveryHoldTest {
    /** A stream on a PC that does not answer, so its recovery waits and never starts the next screen. */
    private static Game streamOfASilentPc() {
        Game game = establishedGame();
        game.setIntent(new Intent().putExtra(Game.EXTRA_HOST, "pc.test"));
        Game.RouteProbe silent = (host, port) -> NightjarJni.ROUTE_SILENT;
        ReflectionHelpers.setField(game.streamRecovery, "routeProbe", silent);
        return game;
    }

    private static void assertHolds(String condition, Game game) {
        assertTrue(condition, game.streamView.holdsPicture());
        assertEquals(condition, View.VISIBLE, game.notificationOverlayView.getVisibility());
        assertNull(condition, game.spinner);
    }

    private static void assertReconnectScreen(String condition, Game game) {
        assertNotNull(condition, game.spinner);
        assertFalse(condition, game.streamRecovery.holdsPicture());
        if (game.streamView != null) assertFalse(condition, game.streamView.holdsPicture());
        assertEquals(condition, View.GONE, game.notificationOverlayView.getVisibility());
    }

    private static StreamPresentation onAnotherDisplay(Game game) {
        int id = ShadowDisplayManager.addDisplay("w1920dp-h1080dp");
        Display display = game.getSystemService(DisplayManager.class).getDisplay(id);
        return new StreamPresentation(game, display);
    }

    /** Drops {@code game}, which shows a picture, and returns the intent of its first attempt. */
    private static Intent dropped(Game game) throws InterruptedException {
        assertTrue(game.streamRecovery.tryAutomaticRecovery());
        ShadowLooper.idleMainLooper();
        assertTrue(game.streamView.holdsPicture());
        return awaitRecoveryLaunch(game, 1);
    }

    /** The stream screen that {@code intent} starts, up to where it knows its views; it has shown no video yet. */
    private static Game nextScreen(Game game, Intent intent) {
        ReflectionHelpers.setField(game.decoderRenderer, "lastVideoFrameTimeMs", 0L);
        ReflectionHelpers.setField(game.decoderRenderer, "pictureShown", false);
        game.connected = false;
        game.connecting = true;
        showPicture(game, PixelCopy.ERROR_SOURCE_NO_DATA);
        startStream(game, intent);
        game.streamRecovery.takeHold();
        game.streamRecovery.showHold();
        return game;
    }

    @Test public void withoutAPictureTheReconnectScreenComesAtOnce() {
        java.util.Map<String, Consumer<Game>> reasons = new java.util.LinkedHashMap<>();
        reasons.put("the copy fails", game -> showPicture(game, PixelCopy.ERROR_SOURCE_NO_DATA));
        reasons.put("the surface goes away under the copy", game -> game.streamRecovery.holdCopier =
                (surface, copy, listener, handler) -> { throw new IllegalArgumentException("Surface isn't valid"); });
        reasons.put("no memory", game -> game.streamRecovery.holdCopier =
                (surface, copy, listener, handler) -> { throw new OutOfMemoryError("test"); });
        reasons.put("no surface", game -> game.videoSurface = null);
        reasons.put("a released surface", game -> game.videoSurface.release());
        reasons.put("no layout yet", game -> game.streamView.layout(0, 0, 0, 0));
        reasons.put("the video is on another display", game -> {
            game.externalPresentation = onAnotherDisplay(game);
            game.streamRecovery.holdCopier = (surface, copy, listener, handler) -> {
                throw new AssertionError("at once, not after a copy nobody will see");
            };
        });
        reasons.put("no video yet", game -> ReflectionHelpers.setField(game.decoderRenderer, "lastVideoFrameTimeMs", 0L));
        for (java.util.Map.Entry<String, Consumer<Game>> reason : reasons.entrySet()) {
            Game game = streamOfASilentPc();
            showPicture(game, PixelCopy.SUCCESS);
            reason.getValue().accept(game);
            try {
                assertTrue(reason.getKey(), game.streamRecovery.tryAutomaticRecovery());
                ShadowLooper.idleMainLooper();
                assertReconnectScreen(reason.getKey(), game);
                assertTrue(reason.getKey() + ": the reconnect goes on", game.recoveryHandoffInProgress);
            } finally {
                cleanupRecovery(game);
            }
        }
    }

    @Test public void aPictureThatIsOnlyOnALayerAboveTheSurfaceIsntHeldAsBlack() {
        Game game = streamOfASilentPc();
        showPicture(game, PixelCopy.SUCCESS);
        game.streamRecovery.holdCopier = null;
        StreamScreenshotTest.LayerRenderer renderer = new StreamScreenshotTest.LayerRenderer(game, false);
        ReflectionHelpers.setField(renderer, "lastVideoFrameTimeMs", 1L);
        ReflectionHelpers.setField(game, "decoderRenderer", renderer);
        try {
            assertTrue(game.streamRecovery.tryAutomaticRecovery());
            ShadowLooper.idleMainLooper();
            assertEquals(1, renderer.asked);
            assertReconnectScreen("the window below holds no picture", game);
        } finally {
            cleanupRecovery(game);
        }
    }

    @Test public void aCopyThatNeverAnswersGivesWayToTheReconnectScreen() {
        Game game = streamOfASilentPc();
        showPicture(game, PixelCopy.SUCCESS);
        game.streamRecovery.holdCopier = (surface, copy, listener, handler) -> { };
        try {
            assertTrue(game.streamRecovery.tryAutomaticRecovery());
            ShadowLooper.idleMainLooper(RecoveryHold.COPY_MS - 10, TimeUnit.MILLISECONDS);
            assertNull(game.spinner);
            ShadowLooper.idleMainLooper(20, TimeUnit.MILLISECONDS);
            assertReconnectScreen("no answer", game);
        } finally {
            cleanupRecovery(game);
        }
    }

    @Test public void afterTenSecondsTheReconnectScreenComes() {
        Game game = streamOfASilentPc();
        showPicture(game, PixelCopy.SUCCESS);
        game.prefConfig.networkGraceSeconds = 60;
        try {
            assertTrue(game.streamRecovery.tryAutomaticRecovery());
            ShadowLooper.idleMainLooper(9900, TimeUnit.MILLISECONDS);
            assertHolds("9.9 s", game);
            ShadowLooper.idleMainLooper(200, TimeUnit.MILLISECONDS);
            assertReconnectScreen("10.1 s", game);
        } finally {
            cleanupRecovery(game);
        }
    }

    /** The picture of one PC's desktop must never stand over another PC's stream. */
    @Test public void onlyTheReconnectItWasMeantForGetsThePicture() throws Exception {
        Game game = establishedGame();
        showPicture(game, PixelCopy.SUCCESS);
        try {
            Intent retry = dropped(game);
            Intent again = new Intent(retry);
            RecoveryHold hold = RecoveryHold.take(retry);
            assertNotNull(hold);
            assertNotNull(hold.picture);
            assertNull("one screen has it, no second one", RecoveryHold.take(again));

            hold.handOver(retry);
            assertNull("another PC's stream", RecoveryHold.take(new Intent().putExtra(Game.EXTRA_HOST, "other.test")));
            assertNull("and it is gone for good", RecoveryHold.take(retry));

            Intent older = new Intent();
            new RecoveryHold().handOver(older);
            hold.handOver(retry);
            assertNull("an earlier drop's screen", RecoveryHold.take(older));
        } finally {
            cleanupRecovery(game);
        }
    }

    @Test public void aPictureWhoseScreenNeverStartsIsLetGo() throws Exception {
        Game game = establishedGame();
        showPicture(game, PixelCopy.SUCCESS);
        try {
            dropped(game);
            assertNotNull(ReflectionHelpers.getStaticField(RecoveryHold.class, "next"));
            ShadowLooper.idleMainLooper(RecoveryHold.HOLD_MS, TimeUnit.MILLISECONDS);
            assertNull(ReflectionHelpers.getStaticField(RecoveryHold.class, "next"));
        } finally {
            cleanupRecovery(game);
        }
    }

    /** Ten seconds in all, however many stream screens the reconnect takes. */
    @Test public void anAttemptThatFailsKeepsThePictureAndItsTime() throws Exception {
        Game first = establishedGame();
        showPicture(first, PixelCopy.SUCCESS);
        long drop = SystemClock.elapsedRealtime();
        Game second = streamOfASilentPc();
        try {
            Intent retry = dropped(first);
            nextScreen(second, retry.putExtra(Game.EXTRA_HOST, "pc.test"));
            assertHolds("the next screen", second);
            ShadowLooper.idleMainLooper(2, TimeUnit.SECONDS);
            assertTrue(second.streamRecovery.tryAutomaticRecovery());
            assertHolds("its attempt failed", second);
            ShadowLooper.idleMainLooper(drop + 9900 - SystemClock.elapsedRealtime(), TimeUnit.MILLISECONDS);
            assertHolds("9.9 s after the drop", second);
            ShadowLooper.idleMainLooper(200, TimeUnit.MILLISECONDS);
            assertReconnectScreen("10.1 s after the drop", second);
        } finally {
            cleanupRecovery(second);
            cleanupRecovery(first);
        }
    }

    @Test public void aDisplayThatCameInBetweenGetsTheReconnectScreen() throws Exception {
        Game first = establishedGame();
        showPicture(first, PixelCopy.SUCCESS);
        Game second = establishedGame();
        try {
            Intent retry = dropped(first);
            second.externalPresentation = onAnotherDisplay(second);
            nextScreen(second, retry);
            assertReconnectScreen("another display", second);
        } finally {
            cleanupRecovery(second);
            cleanupRecovery(first);
        }
    }

    /** A PC that refuses the reconnect for good, as with somebody else signed in to Windows: its words, not the picture. */
    @Test
    @Config(shadows = RecoveryBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void aRefusalForGoodEndsThePictureAndCanBeRead() throws Exception {
        String words = "Somebody else is signed in to Windows now.";
        Game first = establishedGame();
        showPicture(first, PixelCopy.SUCCESS);
        Game second = establishedGame();
        try {
            nextScreen(second, dropped(first));
            assertHolds("before the PC's answer", second);
            second.displayMessage(words);
            second.stageFailed("Game", 0, 503);
            ShadowLooper.idleMainLooper();
            assertFalse(second.streamView.holdsPicture());
            assertEquals(View.GONE, second.notificationOverlayView.getVisibility());
            assertNull("no further try", second.pendingRecovery);
            assertTrue(second.streamMenu.<android.widget.TextView>findViewById(R.id.conn_error_message).getText()
                    .toString().contains(words));
        } finally {
            cleanupRecovery(second);
            cleanupRecovery(first);
        }
    }

    /** The held picture stands where the connecting screen would, so whatever puts that away ends it too. */
    @Test public void aQuestionOrAPromptOverThePictureEndsIt() throws Exception {
        LaunchConfirmation confirmation = new LaunchConfirmation(false, LaunchConfirmation.nowMs());
        java.util.Map<String, Consumer<Game>> prompts = new java.util.LinkedHashMap<>();
        prompts.put("start another game?", game -> game.launchConfirmationRequired(confirmation));
        prompts.put("the stream moved", game -> game.menuActions.showTerminalDialog(
                new android.app.AlertDialog.Builder(game).setMessage("moved").create()));
        prompts.put("the reconnect's time is up", game -> game.recoveryTimeout.run());
        for (java.util.Map.Entry<String, Consumer<Game>> prompt : prompts.entrySet()) {
            Game first = establishedGame();
            showPicture(first, PixelCopy.SUCCESS);
            Game second = establishedGame();
            try {
                nextScreen(second, dropped(first));
                assertHolds(prompt.getKey(), second);
                prompt.getValue().accept(second);
                ShadowLooper.idleMainLooper();
                assertFalse(prompt.getKey(), second.streamView.holdsPicture());
                assertEquals(prompt.getKey(), View.GONE, second.notificationOverlayView.getVisibility());
                ShadowLooper.idleMainLooper(RecoveryHold.HOLD_MS, TimeUnit.MILLISECONDS);
                assertNull(prompt.getKey() + ": no reconnect screen over it", second.spinner);
            } finally {
                if (second.streamConnection.launchConfirmationDialog != null) {
                    second.streamConnection.launchConfirmationDialog.dismiss();
                }
                cleanupRecovery(second);
                cleanupRecovery(first);
            }
        }
    }

    @Test public void leavingTheStreamLetsThePictureGo() {
        Game game = streamOfASilentPc();
        showPicture(game, PixelCopy.SUCCESS);
        try {
            assertTrue(game.streamRecovery.tryAutomaticRecovery());
            ShadowLooper.idleMainLooper();
            assertHolds("before", game);
            game.onPause();
            game.onStop();
            assertFalse(game.streamRecovery.holdsPicture());
            assertFalse(game.streamView.holdsPicture());
            ShadowLooper.idleMainLooper(RecoveryHold.HOLD_MS, TimeUnit.MILLISECONDS);
            assertNull("nothing comes up behind the home screen", game.spinner);
        } finally {
            cleanupRecovery(game);
        }
    }

    /** Picture-in-picture hides the notices, and shows the one that is wanted on the way out. */
    @Test public void theBannerStaysHiddenInPictureInPicture() {
        Game game = streamOfASilentPc();
        showPicture(game, PixelCopy.SUCCESS);
        game.isHidingOverlays = true;
        try {
            assertTrue(game.streamRecovery.tryAutomaticRecovery());
            ShadowLooper.idleMainLooper();
            assertTrue(game.streamView.holdsPicture());
            assertEquals(View.GONE, game.notificationOverlayView.getVisibility());
            assertEquals(View.VISIBLE, game.requestedNotificationOverlayVisibility);
            game.streamRecovery.endHold();
            assertEquals(View.GONE, game.requestedNotificationOverlayVisibility);
        } finally {
            cleanupRecovery(game);
        }
    }

    private static void press(Game game, int action, int key, int source, int flags) {
        game.dispatchKeyEvent(new KeyEvent(0, 0, action, key, 0, 0, 1, 0, flags, source));
    }

    /** The picture looks like the stream, where Back opens the menu: it must not close the stream here either. */
    @Test public void backAndTheMenuShowTheReconnectScreenAndTheReconnectGoesOn() {
        java.util.Map<String, Consumer<Game>> ways = new java.util.LinkedHashMap<>();
        ways.put("Back", Game::onBackPressed);
        ways.put("the menu button on the screen", Game::showStreamMenu);
        ways.put("a USB controller's menu button", Game::showStreamMenuFromController);
        ways.put("a remote's Back", game -> {
            press(game, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, InputDevice.SOURCE_DPAD, 0);
            assertHolds("a remote's Back goes down", game);
            press(game, KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BACK, InputDevice.SOURCE_DPAD, 0);
        });
        for (int key : new int[] {KeyEvent.KEYCODE_BACK, KeyEvent.KEYCODE_MENU, KeyEvent.KEYCODE_BUTTON_MODE,
                KeyEvent.KEYCODE_BUTTON_SELECT, KeyEvent.KEYCODE_BUTTON_START}) {
            String name = "a controller's " + KeyEvent.keyCodeToString(key);
            ways.put(name, game -> {
                press(game, KeyEvent.ACTION_DOWN, key, InputDevice.SOURCE_GAMEPAD, 0);
                assertHolds(name + " goes down: its release must not reach the reconnect screen", game);
                press(game, KeyEvent.ACTION_UP, key, InputDevice.SOURCE_GAMEPAD, 0);
            });
        }
        for (java.util.Map.Entry<String, Consumer<Game>> way : ways.entrySet()) {
            Game game = streamOfASilentPc();
            showPicture(game, PixelCopy.SUCCESS);
            try {
                assertTrue(game.streamRecovery.tryAutomaticRecovery());
                ShadowLooper.idleMainLooper();
                assertHolds(way.getKey(), game);
                way.getValue().accept(game);
                assertReconnectScreen(way.getKey(), game);
                assertFalse(way.getKey(), game.isFinishing());
                assertTrue(way.getKey(), game.recoveryHandoffInProgress);
            } finally {
                cleanupRecovery(game);
            }
        }
    }

    /** What was meant for the game, or began before the drop, changes nothing; nor does a press Android takes back. */
    @Test public void pressesMeantForTheGameLeaveThePicture() {
        Game game = streamOfASilentPc();
        showPicture(game, PixelCopy.SUCCESS);
        try {
            assertTrue(game.streamRecovery.tryAutomaticRecovery());
            ShadowLooper.idleMainLooper();
            press(game, KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BUTTON_START, InputDevice.SOURCE_GAMEPAD, 0);
            assertHolds("the release of a press from before", game);
            for (int key : new int[] {KeyEvent.KEYCODE_BUTTON_A, KeyEvent.KEYCODE_BUTTON_B}) {
                press(game, KeyEvent.ACTION_DOWN, key, InputDevice.SOURCE_GAMEPAD, 0);
                press(game, KeyEvent.ACTION_UP, key, InputDevice.SOURCE_GAMEPAD, 0);
                assertHolds(KeyEvent.keyCodeToString(key), game);
            }
            press(game, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK, InputDevice.SOURCE_GAMEPAD, 0);
            press(game, KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BACK, InputDevice.SOURCE_GAMEPAD, KeyEvent.FLAG_CANCELED);
            assertHolds("a cancelled press", game);
            assertFalse(game.isFinishing());
        } finally {
            cleanupRecovery(game);
        }
    }

    /** Once the stream is back, Back is the stream's again, held picture or not. */
    @Test public void aStreamThatIsBackKeepsItsOwnBack() throws Exception {
        Game first = establishedGame();
        showPicture(first, PixelCopy.SUCCESS);
        Game second = establishedGame();
        try {
            nextScreen(second, dropped(first));
            second.connected = true;
            assertFalse(second.streamRecovery.endHoldEarly());
            assertHolds("until its first picture", second);
        } finally {
            second.connected = false;
            cleanupRecovery(second);
            cleanupRecovery(first);
        }
    }

    /** It lies over the video: it goes at the refresh after the new stream's first picture, not before and not later. */
    @Test public void thePictureGoesWithTheFirstNewPictureOnTheScreen() throws Exception {
        Game first = establishedGame();
        showPicture(first, PixelCopy.SUCCESS);
        Game second = establishedGame();
        java.util.ArrayDeque<Runnable> refresh = new java.util.ArrayDeque<>();
        try {
            nextScreen(second, dropped(first));
            StreamView view = new StreamView(second) {
                @Override public void postOnAnimation(Runnable action) { refresh.add(action); }
                @Override public boolean removeCallbacks(Runnable action) { return refresh.remove(action); }
            };
            second.streamView = view;
            second.streamRecovery.showHold();
            for (int i = 0; i < 3; i++) {
                assertEquals("one look a refresh", 1, refresh.size());
                refresh.remove().run();
                assertHolds("no picture yet", second);
            }
            ReflectionHelpers.setField(second.decoderRenderer, "lastVideoFrameTimeMs", 1L);
            refresh.remove().run();
            assertHolds("received, not shown", second);
            ReflectionHelpers.callInstanceMethod(second.decoderRenderer, "noteFrameRendered");
            refresh.remove().run();
            assertFalse(view.holdsPicture());
            assertEquals(View.GONE, second.notificationOverlayView.getVisibility());
            assertTrue("no more looks", refresh.isEmpty());
            ShadowLooper.idleMainLooper(RecoveryHold.HOLD_MS, TimeUnit.MILLISECONDS);
            assertNull("the reconnect screen stays away", second.spinner);
        } finally {
            cleanupRecovery(second);
            cleanupRecovery(first);
        }
    }

    /** The PC starts the game again for this reconnect: its launch curtain goes over the stream, not under the picture. */
    @Test
    @Config(shadows = PcViewLifecycleTest.NoNativeMoonBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void theLaunchCurtainTakesThePicturesPlace() throws Exception {
        String unheard = "{\"down\":true,\"stage\":null,\"due_ms\":10000}";
        String opening = "{\"down\":true,\"stage\":\"opening\",\"due_ms\":10000}";
        String ready = "{\"down\":false,\"stage\":null,\"due_ms\":null}";
        // What the curtain says as the connection stands, and then.
        for (String[] words : new String[][] {{opening, opening}, {unheard, opening}, {unheard, ready}, {ready, ready}}) {
            String condition = String.join(", then ", words);
            Game first = establishedGame();
            showPicture(first, PixelCopy.SUCCESS);
            Game second = establishedGame();
            String[] state = {words[0]};
            LaunchCurtainController curtain = second.streamConnection.launchCurtain;
            ReflectionHelpers.setField(curtain, "engine", new LaunchCurtainController.Engine() {
                @Override public String state() { return state[0]; }
                @Override public String tick() { return state[0]; }
                @Override public String dismiss() { return state[0]; }
                @Override public void end() { }
            });
            try {
                nextScreen(second, dropped(first));
                try {
                    second.streamConnection.connectionStarted();
                } catch (NullPointerException later) {
                    // Past the curtain the start goes on to parts of a stream screen this one has none of.
                }
                assertTrue(second.connected);
                if (!words[0].equals(opening)) assertHolds(condition, second);
                state[0] = words[1];
                curtain.changed();
                ShadowLooper.idleMainLooper();
                assertEquals(condition, words[1].equals(opening), curtain.isDown());
                if (curtain.isDown()) {
                    assertReconnectScreen(condition, second);
                    assertEquals(second.getString(R.string.launch_curtain_opening), second.spinner.dialog()
                            .<android.widget.TextView>findViewById(R.id.conn_word).getText().toString());
                } else {
                    assertHolds(condition, second);
                }
            } finally {
                curtain.end();
                second.connected = false;
                cleanupRecovery(second);
                cleanupRecovery(first);
            }
        }
    }

    /** The banner is the stream's own as well: what the new one says before its first picture stays up after it. */
    @Test public void aNoticeOfTheNewStreamOutlivesThePicture() throws Exception {
        Game first = establishedGame();
        showPicture(first, PixelCopy.SUCCESS);
        Game second = establishedGame();
        second.prefConfig.disableWarnings = false;
        try {
            nextScreen(second, dropped(first));
            second.connected = true;
            second.connectionStatusUpdate(MoonBridge.CONN_STATUS_POOR);
            second.streamRecovery.endHold();
            assertFalse(second.streamView.holdsPicture());
            assertEquals(second.getString(R.string.poor_connection_msg),
                    second.notificationOverlayView.getText().toString());
            assertEquals(View.VISIBLE, second.notificationOverlayView.getVisibility());
            assertEquals(View.VISIBLE, second.requestedNotificationOverlayVisibility);
        } finally {
            second.connected = false;
            cleanupRecovery(second);
            cleanupRecovery(first);
        }
    }

    private static File cover(Application app) throws IOException {
        File file = new DiskAssetLoader(app).getFile("pc", "art");
        file.getParentFile().mkdirs();
        try (FileOutputStream out = new FileOutputStream(file)) {
            assertTrue(Bitmap.createBitmap(16, 16, Bitmap.Config.ARGB_8888).compress(Bitmap.CompressFormat.PNG, 100, out));
        }
        return file;
    }

    // Retroid, Android 13, 2026-12-23: a shortcut's stream finished first and the next one got a task of its own. The two
    // held pictures slid past each other, though the start asked for no animation.
    @Test public void aHeldPictureStaysInItsTaskSoThatNothingSlides() throws Exception {
        // {alone in its task, split screen, picture-in-picture, holds a picture, replaced in place}
        boolean[][] drops = {
                {true, false, false, true, true},
                {true, true, false, true, true},
                {false, false, false, true, false},
                {true, false, true, true, false},
                {true, false, false, false, false},
        };
        for (boolean[] drop : drops) {
            String condition = "root " + drop[0] + ", split " + drop[1] + ", pip " + drop[2] + ", held " + drop[3];
            Game game = establishedGame();
            showPicture(game, drop[3] ? PixelCopy.SUCCESS : PixelCopy.ERROR_SOURCE_NO_DATA);
            placeWindow(game, drop[0], drop[1], drop[2]);
            StartOrder order = new StartOrder(game);
            try {
                assertTrue(condition, game.streamRecovery.tryAutomaticRecovery());
                Intent next = awaitRecoveryLaunch(game, 1);
                assertHandOff(condition, game, order, next, drop[4]);
                assertEquals(condition, drop[3], (next.getFlags() & Intent.FLAG_ACTIVITY_NO_ANIMATION) != 0);
                if (drop[4]) {
                    // As Android up to 10 does with a singleTask start before it clears the task.
                    game.onNewIntent(new Intent(next));
                    assertEquals(condition + ": started once", 1, order.finishingAtStart.size());
                }
            } finally {
                order.close();
                cleanupRecovery(game);
            }
        }
    }

    /** A shortcut opened while a stream still shows in picture-in-picture. */
    @Test public void aNewIntentToAStreamThatHasNotHandedOffStartsItsGame() {
        Game game = establishedGame();
        StartOrder order = new StartOrder(game);
        try {
            game.onNewIntent(new Intent(game, Game.class));
            assertEquals(java.util.Collections.singletonList(true), order.finishingAtStart);
        } finally {
            order.close();
            cleanupRecovery(game);
        }
    }

    /** One Android for each of StreamTheme's three definitions, of which the newest that fits counts alone. */
    @Test
    @Config(sdk = {25, 29, 34})
    public void noBlackScreenOfAndroidsOwnComesBeforeTheNextStreamScreen() {
        assertTrue(new ContextThemeWrapper(RuntimeEnvironment.getApplication(), R.style.StreamTheme).getTheme()
                .obtainStyledAttributes(new int[] {android.R.attr.windowDisablePreview}).getBoolean(0, false));
    }

    /** The real start of the next stream screen: under the picture, and without it for any other stream. */
    @Test
    @Config(shadows = PcViewLifecycleTest.NoNativeMoonBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
    public void theNextStreamScreenStartsUnderThePicture() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        Shadows.shadowOf(app).declareComponentUnbindable(new ComponentName(app, UsbDriverService.class));
        Shadows.shadowOf(app).declareComponentUnbindable(
                new ComponentName("com.nvidia.blakepairing", "com.nvidia.blakepairing.AccessoryService"));
        MediaCodecHelper.forgetCodecList();
        CodecProfileLevel high = new CodecProfileLevel();
        high.profile = CodecProfileLevel.AVCProfileHigh;
        ShadowMediaCodecList.addCodec(MediaCodecInfoBuilder.newBuilder().setName("c2.test.avc.decoder")
                .setIsHardwareAccelerated(true).setCapabilities(CodecCapabilitiesBuilder.newBuilder()
                        .setMediaFormat(MediaFormat.createVideoFormat("video/avc", 1920, 1080))
                        .setProfileLevels(new CodecProfileLevel[] {high})
                        .setColorFormats(new int[] {CodecCapabilities.COLOR_FormatYUV420Flexible}).build()).build());
        Intent stream = new Intent(app, Game.class)
                .putExtra(Game.EXTRA_HOST, "192.0.2.1")
                .putExtra(Game.EXTRA_UNIQUEID, "device")
                .putExtra(Game.EXTRA_PC_UUID, "pc")
                .putExtra(Game.EXTRA_APP_ART_KEY, "art")
                .putExtra(Game.EXTRA_APP_ID, 73);
        Game game = establishedGame();
        game.setIntent(new Intent(stream));
        Game.RouteProbe answers = (host, port) -> null;
        ReflectionHelpers.setField(game.streamRecovery, "routeProbe", answers);
        showPicture(game, PixelCopy.SUCCESS);
        File cover = cover(app);
        ActivityController<Game> next = null;
        try {
            Intent retry = dropped(game);
            assertNotEquals("no slide between two screens with the same picture",
                    0, retry.getFlags() & Intent.FLAG_ACTIVITY_NO_ANIMATION);
            assertEquals("nor as this one goes", 0, Shadows.shadowOf(game).getPendingTransitionExitAnimationResourceId());
            next = Robolectric.buildActivity(Game.class, retry).create();
            assertFalse("it starts", next.get().displayedFailureDialog);
            assertHolds("the next screen", next.get());
            assertEquals("for this one start only", 0, next.get().getIntent().getFlags() & Intent.FLAG_ACTIVITY_NO_ANIMATION);
            assertEquals(app.getString(R.string.stream_recovery_hold),
                    next.get().notificationOverlayView.getText().toString());
            for (int i = 0; i < 300 && next.get().streamConnection.menuCover == null; i++) {
                Thread.sleep(10);
                ShadowLooper.idleMainLooper();
            }
            assertNotNull("the stream menu shows the game's cover", next.get().streamConnection.menuCover);
            next.destroy();
            next = null;

            new RecoveryHold().handOver(new Intent());
            next = Robolectric.buildActivity(Game.class, stream).create();
            assertFalse(next.get().displayedFailureDialog);
            assertReconnectScreen("another stream", next.get());
        } finally {
            if (next != null) next.destroy();
            cleanupRecovery(game);
            MediaCodecHelper.forgetCodecList();
            cover.delete();
        }
    }
}
