package com.limelight.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Activity;
import android.graphics.Rect;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ScrollView;
import android.widget.TextView;

import androidx.appcompat.app.AppCompatActivity;

import com.limelight.R;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowLooper;

import java.util.concurrent.atomic.AtomicInteger;

/** Connecting and a failed connection: the words follow the stage, the window goes when it is done, every way out works. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34)
public class ConnectingScreenTest {
    public static class Stream extends AppCompatActivity {
        @Override protected void onCreate(android.os.Bundle state) {
            setTheme(R.style.StreamTheme);
            super.onCreate(state);
        }
    }

    private static String text(android.app.Dialog dialog, int id) {
        return ((TextView) dialog.findViewById(id)).getText().toString();
    }

    @Test
    public void theWordFollowsTheStageAndTheWindowGoesWhenDone() {
        ActivityController<Stream> controller = Robolectric.buildActivity(Stream.class).setup();
        AtomicInteger cancelled = new AtomicInteger();
        ConnectingScreen screen = ConnectingScreen.show(controller.get(), "Racing Game", "Living-room PC", "Connecting", "Starting connection", cancelled::incrementAndGet);
        android.app.Dialog dialog = screen.dialog();
        ShadowLooper.idleMainLooper();
        assertTrue(dialog.isShowing());
        assertEquals("Racing Game", text(dialog, R.id.conn_title));
        assertEquals("Living-room PC", text(dialog, R.id.conn_pc));
        assertEquals("Connecting", text(dialog, R.id.conn_word));
        assertEquals("Starting connection", text(dialog, R.id.conn_line));
        assertTrue("the ring turns while it connects", screen.isRingTurning());

        ConnectingSteps steps = dialog.findViewById(R.id.conn_steps);
        assertEquals("the first stage is under way", 1, steps.step());
        int[] stages = {R.string.conn_stage_finding, R.string.conn_stage_setup, R.string.conn_stage_stream,
                R.string.conn_stage_video, R.string.conn_stage_audio, R.string.conn_stage_input};
        for (int i = 0; i < stages.length; i++) {
            screen.setStage(controller.get().getString(stages[i]));
            assertEquals(controller.get().getString(stages[i]), i + 1, steps.step());
        }

        screen.setStage("Starting");
        ShadowLooper.idleMainLooper();
        assertEquals("another word leaves the bars where they are", ConnectingSteps.STEPS, steps.step());
        assertEquals("Starting", text(dialog, R.id.conn_word));
        assertEquals(View.GONE, dialog.findViewById(R.id.conn_line).getVisibility());

        screen.dismiss();
        ShadowLooper.idleMainLooper();
        assertFalse("the window is removed, not hidden, so the stream has nothing over it", dialog.isShowing());
        assertFalse(screen.isRingTurning());
        assertEquals(0, cancelled.get());
        controller.pause().stop().destroy();
    }

    /** The press that started the game can come twice: Cancel takes keys only after a moment, Back works from the start. */
    @Test
    public void aSecondPressRightAwayCancelsNothingButBackStillDoes() {
        ActivityController<Stream> controller = Robolectric.buildActivity(Stream.class).setup();
        AtomicInteger cancelled = new AtomicInteger();
        ConnectingScreen screen = ConnectingScreen.show(controller.get(), "Racing Game", "PC", "Connecting", null, cancelled::incrementAndGet);
        View cancel = screen.dialog().findViewById(R.id.conn_cancel);
        assertFalse("no key can press Cancel yet", cancel.isFocusable());
        ShadowLooper.idleMainLooper(500, java.util.concurrent.TimeUnit.MILLISECONDS);
        assertFalse(cancel.isFocusable());
        ShadowLooper.idleMainLooper(200, java.util.concurrent.TimeUnit.MILLISECONDS);
        assertTrue("then Cancel is there for keys", cancel.isFocusable());
        controller.pause().stop().destroy();

        ActivityController<Stream> again = Robolectric.buildActivity(Stream.class).setup();
        ConnectingScreen early = ConnectingScreen.show(again.get(), "Racing Game", "PC", "Connecting", null, cancelled::incrementAndGet);
        early.dialog().onBackPressed();
        ShadowLooper.idleMainLooper();
        assertEquals("Back ends it at once", 1, cancelled.get());
        again.pause().stop().destroy();
    }

    @Test
    public void aCoverIsReadNoLargerThanTheWindowNeeds() {
        assertEquals(1, ConnectingScreen.sampleSize(600, 900, 1080, 2340));
        assertEquals(2, ConnectingScreen.sampleSize(2400, 3600, 1080, 1080));
        assertEquals(4, ConnectingScreen.sampleSize(9000, 13500, 1920, 1080));
        int[] sample = new int[1];
        assertNull(ConnectingScreen.readCover("big.png", 1920, 1080, (path, options) -> {
            if (options.inJustDecodeBounds) {
                options.outWidth = 9000;
                options.outHeight = 13500;
                return null;
            }
            sample[0] = options.inSampleSize;
            throw new OutOfMemoryError("test");
        }));
        assertEquals("sampled before it ran out", 4, sample[0]);
    }

    @Test
    public void cancelEndsItAsBackDoes() {
        ActivityController<Stream> controller = Robolectric.buildActivity(Stream.class).setup();
        AtomicInteger cancelled = new AtomicInteger();
        ConnectingScreen screen = ConnectingScreen.show(controller.get(), "Racing Game", "PC", "Connecting", null, cancelled::incrementAndGet);
        assertEquals(View.GONE, screen.dialog().findViewById(R.id.conn_line).getVisibility());
        screen.dialog().findViewById(R.id.conn_cancel).performClick();
        ShadowLooper.idleMainLooper();
        assertEquals(1, cancelled.get());
        assertFalse(screen.dialog().isShowing());
        controller.pause().stop().destroy();
    }

    @Test
    public void aFinishingActivityOpensNothing() {
        ActivityController<Stream> controller = Robolectric.buildActivity(Stream.class).setup();
        Activity activity = controller.get();
        activity.finish();
        assertNull(ConnectingScreen.show(activity, "Racing Game", "PC", "Connecting", null, () -> { }));
        controller.pause().stop().destroy();
    }

    @Test
    public void aFailureSaysAllOfItAndOffersTryAgainAndTheNetworkTest() throws Exception {
        ActivityController<Stream> controller = Robolectric.buildActivity(Stream.class).setup();
        AtomicInteger tried = new AtomicInteger();
        AtomicInteger back = new AtomicInteger();
        String message = "Stream failed to start.\nClose protected videos or restart the PC.\n\nError code: 5031";
        ConnectingScreen screen = ConnectingScreen.failure(controller.get(), "Racing Game", "Living-room PC", null, "Connection Error", message,
                new ConnectingScreen.Failure() {
                    @Override public void onTryAgain() {
                        tried.incrementAndGet();
                    }

                    @Override public CharSequence testNetwork() {
                        return "Blocked";
                    }

                    @Override public void onBack() {
                        back.incrementAndGet();
                    }
                });
        screen.showFailure();
        android.app.Dialog dialog = screen.dialog();
        ShadowLooper.idleMainLooper();
        assertEquals("Connection Error", text(dialog, R.id.conn_error_title));
        assertEquals("what to do is there at once", "Stream failed to start.\nClose protected videos or restart the PC.",
                text(dialog, R.id.conn_error_message));
        assertEquals(View.GONE, dialog.findViewById(R.id.conn_error_detail_text).getVisibility());
        assertEquals(View.GONE, dialog.findViewById(R.id.conn_rows).getVisibility());
        dialog.findViewById(R.id.conn_error_details).performClick();
        assertEquals(View.VISIBLE, dialog.findViewById(R.id.conn_rows).getVisibility());
        assertEquals(View.VISIBLE, dialog.findViewById(R.id.conn_error_detail_text).getVisibility());
        assertEquals("diagnostics are not lost", message,
                text(dialog, R.id.conn_error_message) + "\n\n" + text(dialog, R.id.conn_error_detail_text));
        assertEquals("Racing Game, Living-room PC", text(dialog, R.id.conn_error_what));
        assertEquals(View.GONE, dialog.findViewById(R.id.conn_cancel).getVisibility());
        assertFalse("nothing is under way", screen.isRingTurning());
        assertEquals(dialog.getContext().getString(R.string.pair_try_again), text(dialog, R.id.conn_retry));
        assertEquals("Test the network", text(dialog, R.id.conn_test));

        View test = dialog.findViewById(R.id.conn_test);
        test.performClick();
        assertTrue("the row keeps a remote's focus while it runs", test.isEnabled());
        assertEquals(dialog.getContext().getString(R.string.pc_checking), text(dialog, R.id.conn_test_result));
        View working = dialog.findViewById(R.id.conn_test_working);
        for (int i = 0; i < 200 && working.getVisibility() == View.VISIBLE; i++) {
            Thread.sleep(5);
            ShadowLooper.idleMainLooper();
        }
        assertEquals(View.GONE, working.getVisibility());
        assertEquals("Blocked", text(dialog, R.id.conn_test_result));
        assertEquals(View.VISIBLE, dialog.findViewById(R.id.conn_test_result).getVisibility());
        assertNotNull(screen);

        dialog.findViewById(R.id.conn_retry).performClick();
        dialog.findViewById(R.id.conn_retry).performClick();
        ShadowLooper.idleMainLooper();
        assertEquals(1, tried.get());
        assertEquals(0, back.get());
        assertFalse(dialog.isShowing());
        controller.pause().stop().destroy();
    }

    @Test
    public void thePcsReasonIsThereAtOnceAndPortsAndReportsWaitUnderShowDetails() {
        try (ActivityController<Stream> controller = Robolectric.buildActivity(Stream.class).setup()) {
            Activity activity = controller.get();
            String reason = activity.getString(R.string.startup_host_message, "encoder unavailable", 503);
            for (String rest : new String[] {"", "UDP 47998\nUDP 48000"}) {
                ConnectingScreen screen = ConnectingScreen.failure(activity, "Game", "Desk", null,
                        "Couldn’t connect", rest.isEmpty() ? reason : reason + "\n\n" + rest, new ConnectingScreen.Failure() {
                            @Override public boolean offerNetworkTest() { return false; }
                            @Override public CharSequence testNetwork() { throw new AssertionError(); }
                            @Override public void onTryAgain() { }
                            @Override public void onBack() { }
                        });
                screen.showFailure();
                android.app.Dialog dialog = screen.dialog();
                assertEquals(reason, text(dialog, R.id.conn_error_message));
                View detail = dialog.findViewById(R.id.conn_error_detail_text);
                assertEquals(View.GONE, detail.getVisibility());
                View more = dialog.findViewById(R.id.conn_error_details);
                assertEquals(rest.isEmpty() ? View.GONE : View.VISIBLE, more.getVisibility());
                if (!rest.isEmpty()) {
                    assertTrue(more.performClick());
                    assertEquals(View.VISIBLE, detail.getVisibility());
                    assertEquals(rest, text(dialog, R.id.conn_error_detail_text));
                }
                screen.dismiss();
            }
        }
    }

    @Test
    public void aFailedNetworkTestCanBeRunAgainAndNeverShowsAnExceptionAsAdvice() throws Exception {
        var preferences = android.preference.PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication());
        preferences.edit().putString(Motion.REDUCE_MOTION, Motion.REDUCE).commit();
        try (ActivityController<Stream> controller = Robolectric.buildActivity(Stream.class).setup()) {
            AtomicInteger tests = new AtomicInteger();
            ConnectingScreen screen = ConnectingScreen.failure(controller.get(), "Game", "Desk", null,
                    "Stream ended", "Lost connection", new ConnectingScreen.Failure() {
                        @Override public void onTryAgain() { }
                        @Override public void onBack() { }
                        @Override public CharSequence testNetwork() {
                            if (tests.incrementAndGet() == 1) throw new IllegalStateException("internal error");
                            return null;
                        }
                    });
            screen.showFailure();
            android.app.Dialog dialog = screen.dialog();
            dialog.findViewById(R.id.conn_error_details).performClick();
            for (int attempt = 1; attempt <= 2; attempt++) {
                View test = dialog.findViewById(R.id.conn_test);
                test.performClick();
                test.performClick();
                View working = dialog.findViewById(R.id.conn_test_working);
                assertEquals("reduced motion uses the status alone", View.GONE, working.getVisibility());
                String checking = controller.get().getString(R.string.pc_checking);
                assertEquals(checking, text(dialog, R.id.conn_test_result));
                for (int i = 0; i < 200 && checking.equals(text(dialog, R.id.conn_test_result)); i++) {
                    Thread.sleep(5);
                    ShadowLooper.idleMainLooper();
                }
                assertEquals(View.GONE, working.getVisibility());
                assertEquals(attempt, tests.get());
                assertEquals(controller.get().getString(R.string.nettest_text_unknown), text(dialog, R.id.conn_test_result));
            }
            screen.dismiss();
        } finally {
            preferences.edit().remove(Motion.REDUCE_MOTION).commit();
        }
    }

    @Test
    public void escapeAndControllerBackCancelImmediatelyAndOnlyOnce() {
        for (int key : new int[]{android.view.KeyEvent.KEYCODE_ESCAPE, android.view.KeyEvent.KEYCODE_BUTTON_B}) {
            try (ActivityController<Stream> controller = Robolectric.buildActivity(Stream.class).setup()) {
                AtomicInteger cancelled = new AtomicInteger();
                ConnectingScreen screen = ConnectingScreen.show(controller.get(), "Game", "Desk",
                        "Connecting", null, cancelled::incrementAndGet);
                screen.dialog().dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_DOWN, key));
                assertEquals(0, cancelled.get());
                screen.dialog().dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_UP, key));
                assertTrue(screen.isDismissed());
                assertEquals(1, cancelled.get());
                screen.dialog().cancel();
                assertEquals(1, cancelled.get());
            }
        }
    }

    /** The connection drops while B is held in the game: Android sends this new window the repeats and the release. */
    @Test
    public void releasingAButtonHeldInTheGameDoesNotCancel() {
        for (int key : new int[]{android.view.KeyEvent.KEYCODE_ESCAPE, android.view.KeyEvent.KEYCODE_BUTTON_B}) {
            try (ActivityController<Stream> controller = Robolectric.buildActivity(Stream.class).setup()) {
                AtomicInteger cancelled = new AtomicInteger();
                ConnectingScreen screen = ConnectingScreen.show(controller.get(), "Game", "Desk",
                        "Reconnecting", null, cancelled::incrementAndGet);
                screen.dialog().dispatchKeyEvent(new android.view.KeyEvent(0, 500, android.view.KeyEvent.ACTION_DOWN, key, 3));
                screen.dialog().dispatchKeyEvent(new android.view.KeyEvent(0, 600, android.view.KeyEvent.ACTION_UP, key, 0));
                assertFalse(screen.isDismissed());
                assertEquals(0, cancelled.get());
                screen.dialog().dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_DOWN, key));
                screen.dialog().dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_UP, key));
                assertTrue(screen.isDismissed());
                assertEquals(1, cancelled.get());
            }
        }
    }

    private static void key(ConnectingScreen screen, int action, int key, int source) {
        long now = android.os.SystemClock.uptimeMillis();
        screen.dialog().dispatchKeyEvent(new android.view.KeyEvent(now, now, action, key, 0, 0, 1, 0, 0, source));
    }

    private static void press(ConnectingScreen screen, int key, int source) {
        key(screen, android.view.KeyEvent.ACTION_DOWN, key, source);
        key(screen, android.view.KeyEvent.ACTION_UP, key, source);
        ShadowLooper.idleMainLooper();
    }

    private static final int PAD = android.view.InputDevice.SOURCE_GAMEPAD;
    private static final int KEYBOARD = android.view.InputDevice.SOURCE_KEYBOARD;

    private static ConnectingScreen reconnecting(Activity activity, AtomicInteger cancelled) {
        ConnectingScreen screen = ConnectingScreen.show(activity, "Game", "Desk", "Reconnecting", null, cancelled::incrementAndGet);
        screen.followsLostStream();
        return screen;
    }

    /** A network that stays away for 30 seconds under a player who goes on pressing: the reconnect must live through it. */
    @Test
    public void buttonsPressedForTheLostGameDoNotCancelTheReconnect() {
        InputSource.remember(InputSource.PAD);
        try (ActivityController<Stream> controller = Robolectric.buildActivity(Stream.class).setup()) {
            AtomicInteger cancelled = new AtomicInteger();
            ConnectingScreen screen = reconnecting(controller.get(), cancelled);
            int[] taps = {android.view.KeyEvent.KEYCODE_BUTTON_A, android.view.KeyEvent.KEYCODE_BUTTON_B,
                    android.view.KeyEvent.KEYCODE_BUTTON_X, android.view.KeyEvent.KEYCODE_BUTTON_R1, android.view.KeyEvent.KEYCODE_BACK};
            for (int i = 0; i < 120; i++) {
                press(screen, taps[i % taps.length], PAD);
                ShadowLooper.idleMainLooper(250, java.util.concurrent.TimeUnit.MILLISECONDS);
            }
            assertFalse(screen.isDismissed());
            View cancel = screen.dialog().findViewById(R.id.conn_cancel);
            assertFalse("nothing to press while the buttons are the game's", cancel.isFocused());

            // Whoever lets go finds the focus on Cancel, and has a way out with the controller alone.
            ShadowLooper.idleMainLooper(ConnectingScreen.QUIET_BEFORE_PRESS_MS, java.util.concurrent.TimeUnit.MILLISECONDS);
            assertTrue(cancel.isFocused());
            press(screen, android.view.KeyEvent.KEYCODE_BUTTON_B, PAD);
            assertTrue(screen.isDismissed());
            assertEquals(1, cancelled.get());
        }
    }

    /** Android hands a pad's A on as DPAD_CENTER. */
    @Test
    public void okThatBeganInTheQuietSecondNeverCounts() {
        pressBeganInTheQuietSecond(android.view.KeyEvent.KEYCODE_DPAD_CENTER);
    }

    @Test
    public void backThatBeganInTheQuietSecondNeverCounts() {
        pressBeganInTheQuietSecond(android.view.KeyEvent.KEYCODE_BUTTON_B);
    }

    /** A button of the game at 800 ms begins the second anew, so at 1200 ms Cancel must neither have the focus nor count. */
    private static void pressBeganInTheQuietSecond(int key) {
        InputSource.remember(InputSource.PAD);
        try (ActivityController<Stream> controller = Robolectric.buildActivity(Stream.class).setup()) {
            AtomicInteger cancelled = new AtomicInteger();
            ConnectingScreen screen = reconnecting(controller.get(), cancelled);
            ShadowLooper.idleMainLooper(800, java.util.concurrent.TimeUnit.MILLISECONDS);
            press(screen, android.view.KeyEvent.KEYCODE_BUTTON_X, PAD);
            ShadowLooper.idleMainLooper(400, java.util.concurrent.TimeUnit.MILLISECONDS);
            key(screen, android.view.KeyEvent.ACTION_DOWN, key, PAD);
            ShadowLooper.idleMainLooper(2 * ConnectingScreen.QUIET_BEFORE_PRESS_MS, java.util.concurrent.TimeUnit.MILLISECONDS);
            key(screen, android.view.KeyEvent.ACTION_UP, key, PAD);
            ShadowLooper.idleMainLooper();
            assertFalse(screen.isDismissed());
            assertEquals(0, cancelled.get());
        }
    }

    /** A stick that drifts sends D-pad presses without end, a held button or key its repeats. */
    @Test
    public void aDriftingStickAndHeldButtonsDoNotShutTheWayOut() {
        InputSource.remember(InputSource.PAD);
        try (ActivityController<Stream> controller = Robolectric.buildActivity(Stream.class).setup()) {
            AtomicInteger cancelled = new AtomicInteger();
            ConnectingScreen screen = reconnecting(controller.get(), cancelled);
            key(screen, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_L2, PAD);
            for (int i = 0; i < 12; i++) {
                long now = android.os.SystemClock.uptimeMillis();
                for (int action : new int[] {KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP}) {
                    screen.dialog().dispatchKeyEvent(new KeyEvent(now, now, action, KeyEvent.KEYCODE_DPAD_LEFT, 0, 0, 1, 0,
                            KeyEvent.FLAG_FALLBACK, android.view.InputDevice.SOURCE_JOYSTICK));
                }
                screen.dialog().dispatchKeyEvent(new KeyEvent(now, now, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_L2,
                        i + 1, 0, 1, 0, 0, PAD));
                ShadowLooper.idleMainLooper(100, java.util.concurrent.TimeUnit.MILLISECONDS);
            }
            assertTrue(screen.dialog().findViewById(R.id.conn_cancel).isFocused());
            press(screen, KeyEvent.KEYCODE_BUTTON_B, PAD);
            assertEquals(1, cancelled.get());
        }
    }

    @Test
    public void aRemotesBackAndTouchLeaveAReconnectAtOnce() {
        for (int way = 0; way < 2; way++) {
            try (ActivityController<Stream> controller = Robolectric.buildActivity(Stream.class).setup()) {
                AtomicInteger cancelled = new AtomicInteger();
                ConnectingScreen screen = reconnecting(controller.get(), cancelled);
                // Android follows a Back only once the window is attached, and sends it no key before.
                ShadowLooper.idleMainLooper(100, java.util.concurrent.TimeUnit.MILLISECONDS);
                assertTrue(screen.dialog().getWindow().getDecorView().isAttachedToWindow());
                if (way == 0) press(screen, android.view.KeyEvent.KEYCODE_BACK, KEYBOARD | android.view.InputDevice.SOURCE_DPAD);
                if (way == 1) screen.dialog().findViewById(R.id.conn_cancel).performClick();
                ShadowLooper.idleMainLooper();
                assertEquals("way " + way, 1, cancelled.get());
            }
        }
    }

    /** As the picture freezes a keyboard's first Escape is for the game's own menu. */
    @Test
    public void escapeMeantForTheGameDoesNotCancelTheReconnect() {
        try (ActivityController<Stream> controller = Robolectric.buildActivity(Stream.class).setup()) {
            AtomicInteger cancelled = new AtomicInteger();
            ConnectingScreen screen = reconnecting(controller.get(), cancelled);
            press(screen, android.view.KeyEvent.KEYCODE_ESCAPE, KEYBOARD);
            assertEquals("the first key", 0, cancelled.get());
            press(screen, android.view.KeyEvent.KEYCODE_W, KEYBOARD);
            press(screen, android.view.KeyEvent.KEYCODE_ESCAPE, KEYBOARD);
            press(screen, android.view.KeyEvent.KEYCODE_ENTER, KEYBOARD);
            press(screen, android.view.KeyEvent.KEYCODE_SPACE, KEYBOARD);
            assertEquals(0, cancelled.get());
            ShadowLooper.idleMainLooper(ConnectingScreen.QUIET_BEFORE_PRESS_MS, java.util.concurrent.TimeUnit.MILLISECONDS);
            press(screen, android.view.KeyEvent.KEYCODE_ESCAPE, KEYBOARD);
            assertEquals(1, cancelled.get());
        }
    }

    /** The panel lets a failed start change what it asked for; a row that opens nothing is not offered. */
    @Test
    public void aFailureOffersTheStreamsSettingsWithTheirValues() {
        ActivityController<Stream> controller = Robolectric.buildActivity(Stream.class).setup();
        AtomicInteger opened = new AtomicInteger();
        String line = ConnectingScreen.settingsLine(controller.get(), 1920, 1080, 60, 20000);
        assertEquals("1920 × 1080, 60 fps, 20 Mbps", line);
        ConnectingScreen screen = ConnectingScreen.failure(controller.get(), "Racing Game", "PC", null, "Connection Error", "No.",
                new ConnectingScreen.Failure() {
                    @Override public void onTryAgain() { }

                    @Override public CharSequence testNetwork() {
                        return "";
                    }

                    @Override public void onBack() { }

                    @Override public CharSequence streamSettings() {
                        return line;
                    }

                    @Override public void onStreamSettings() {
                        opened.incrementAndGet();
                    }
                });
        screen.showFailure();
        android.app.Dialog dialog = screen.dialog();
        ShadowLooper.idleMainLooper();
        View row = dialog.findViewById(R.id.conn_settings);
        assertEquals(View.GONE, dialog.findViewById(R.id.conn_rows).getVisibility());
        dialog.findViewById(R.id.conn_error_details).performClick();
        assertEquals(View.VISIBLE, dialog.findViewById(R.id.conn_rows).getVisibility());
        assertEquals(View.VISIBLE, row.getVisibility());
        assertEquals("Stream settings\n" + line, text(dialog, R.id.conn_settings));
        assertEquals("Stream settings, " + line, row.getContentDescription().toString());
        row.performClick();
        ShadowLooper.idleMainLooper();
        assertEquals(1, opened.get());
        assertFalse(dialog.isShowing());
        controller.pause().stop().destroy();
    }

    @Test
    public void aFailureWithoutSettingsHasNoSuchRow() {
        ActivityController<Stream> controller = Robolectric.buildActivity(Stream.class).setup();
        ConnectingScreen screen = ConnectingScreen.failure(controller.get(), "Racing Game", "PC", null, "Connection Error", "No.",
                new ConnectingScreen.Failure() {
                    @Override public void onTryAgain() { }

                    @Override public CharSequence testNetwork() {
                        return "";
                    }

                    @Override public void onBack() { }
                });
        screen.showFailure();
        ShadowLooper.idleMainLooper();
        assertEquals(View.GONE, screen.dialog().findViewById(R.id.conn_settings).getVisibility());
        controller.pause().stop().destroy();
    }

    @Test
    public void backLeavesAFailure() {
        ActivityController<Stream> controller = Robolectric.buildActivity(Stream.class).setup();
        AtomicInteger back = new AtomicInteger();
        ConnectingScreen screen = ConnectingScreen.failure(controller.get(), "Racing Game", "PC", null, "Connection Error", "No.",
                new ConnectingScreen.Failure() {
                    @Override public void onTryAgain() { }

                    @Override public CharSequence testNetwork() {
                        return "";
                    }

                    @Override public void onBack() {
                        back.incrementAndGet();
                    }
                });
        screen.showFailure();
        screen.dialog().findViewById(R.id.conn_back).performClick();
        ShadowLooper.idleMainLooper();
        assertEquals(1, back.get());
        controller.pause().stop().destroy();
    }

    private static void setTouchMode(boolean inTouchMode) throws Exception {
        java.lang.reflect.Method method = org.robolectric.shadows.ShadowWindowManagerGlobal.class.getDeclaredMethod("setInTouchMode", boolean.class);
        method.setAccessible(true);
        method.invoke(null, inTouchMode);
    }

    @Test
    public void firstButtonAPressInTouchModeActivatesShowPcScreenAndGuideOpensMenu() throws Exception {
        setTouchMode(true);
        try {
            InputSource.remember(InputSource.NONE);
            ActivityController<Stream> controller = Robolectric.buildActivity(Stream.class).setup();
            AtomicInteger cancelled = new AtomicInteger();
            AtomicInteger shown = new AtomicInteger();
            AtomicInteger menu = new AtomicInteger();
            ConnectingScreen screen = ConnectingScreen.show(controller.get(), "Racing Game", "PC", "Starting", null, cancelled::incrementAndGet);
            screen.showCurtain("Starting", null, null, shown::incrementAndGet);
            screen.setOnMenuListener(menu::incrementAndGet);
            android.app.Dialog dialog = screen.dialog();
            ShadowLooper.idleMainLooper();
            assertNull("touch launch leaves focus unset until controller presses A", dialog.getCurrentFocus());

            dialog.dispatchKeyEvent(new android.view.KeyEvent(0, 0, android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_BUTTON_A, 0, 0, 1, 0, 0, android.view.InputDevice.SOURCE_GAMEPAD));
            dialog.dispatchKeyEvent(new android.view.KeyEvent(0, 10, android.view.KeyEvent.ACTION_UP, android.view.KeyEvent.KEYCODE_BUTTON_A, 0, 0, 1, 0, 0, android.view.InputDevice.SOURCE_GAMEPAD));
            ShadowLooper.idleMainLooper();
            assertEquals("first A press in touch mode activates Show PC screen", 1, shown.get());

            dialog.dispatchKeyEvent(new android.view.KeyEvent(0, 20, android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_BUTTON_MODE, 0, 0, 1, 0, 0, android.view.InputDevice.SOURCE_GAMEPAD));
            dialog.dispatchKeyEvent(new android.view.KeyEvent(0, 30, android.view.KeyEvent.ACTION_UP, android.view.KeyEvent.KEYCODE_BUTTON_MODE, 0, 0, 1, 0, 0, android.view.InputDevice.SOURCE_GAMEPAD));
            ShadowLooper.idleMainLooper();
            assertEquals("Guide opens Control Center over Launch Curtain", 1, menu.get());
            controller.pause().stop().destroy();
        } finally {
            setTouchMode(false);
        }
    }

    private static Rect visibleButton(View button) {
        Rect bounds = new Rect();
        assertTrue(button.getGlobalVisibleRect(bounds));
        assertEquals(button.getWidth(), bounds.width());
        assertEquals(button.getHeight(), bounds.height());
        assertTrue(button.getHeight() >= button.getResources().getDimensionPixelSize(R.dimen.touch_target));
        return bounds;
    }

    /** Large type on a small phone: a name wider than the line ends it behind its hyphen, never inside a word. */
    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(qualifiers = "de-w360dp-h640dp-port-xhdpi")
    public void aLongNameBreaksAtItsHyphen() {
        RuntimeEnvironment.setFontScale(2f);
        try (var controller = Robolectric.buildActivity(Stream.class).setup().visible()) {
            String game = "Landwirtschafts-Simulator 25";
            ConnectingScreen screen = ConnectingScreen.failure(controller.get(), game, "Studio-PC", null, "Verbindung", "Nein.",
                    new ConnectingScreen.Failure() {
                        @Override public void onTryAgain() { }

                        @Override public CharSequence testNetwork() {
                            return "";
                        }

                        @Override public void onBack() { }
                    });
            screen.showFailure();
            ShadowLooper.idleMainLooper();
            TextView what = screen.dialog().findViewById(R.id.conn_error_what);
            android.text.Layout lines = what.getLayout();
            assertTrue("too wide for one line", lines.getLineCount() > 1);
            for (int i = 0; i < lines.getLineCount() - 1; i++) {
                char last = what.getText().charAt(lines.getLineEnd(i) - 1);
                assertFalse("line " + i + " ends inside a word", Character.isLetterOrDigit(last));
            }
            assertEquals("read aloud it is one name", game + ", Studio-PC", what.getContentDescription().toString());
            screen.dismiss();
        } finally {
            RuntimeEnvironment.setFontScale(1f);
        }
    }

    /** The dot of "a launcher wants you to sign in" stood between its two lines, where a failure's stands on the first. */
    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(qualifiers = "de-w360dp-h640dp-port-xhdpi")
    public void theDotOfAQuestionStandsOnItsFirstLine() {
        for (float type : new float[] {1f, 2f}) {
            RuntimeEnvironment.setFontScale(type);
            try (var controller = Robolectric.buildActivity(Stream.class).setup().visible()) {
                Activity activity = controller.get();
                ConnectingScreen screen = ConnectingScreen.show(activity, "Racing Game", "Studio-PC",
                        activity.getString(R.string.launch_curtain_opening), null, () -> { });
                screen.showCurtain(null, activity.getString(R.string.launch_curtain_sign_in_any), "Racing Game", () -> { });
                ShadowLooper.idleMainLooper();
                ViewGroup question = screen.dialog().findViewById(R.id.conn_attention);
                TextView line = question.findViewById(R.id.conn_attention_line);
                View dot = question.getChildAt(0);
                if (type == 2f) assertTrue("too long for one line", line.getLineCount() > 1);
                assertEquals("on the first line's middle at " + type, line.getTop() + line.getLayout().getLineBottom(0) / 2f,
                        (dot.getTop() + dot.getBottom()) / 2f, 1f);
                screen.dismiss();
            } finally {
                RuntimeEnvironment.setFontScale(1f);
            }
        }
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(qualifiers = "de-w360dp-h640dp-port-notnight-xhdpi")
    public void narrowDayPhoneKeepsTranslatedActionsSeparateAndRecoveryInView() {
        RuntimeEnvironment.setFontScale(2f);
        InputSource.remember(InputSource.REMOTE);
        try (var controller = Robolectric.buildActivity(Stream.class).setup().visible()) {
            Activity activity = controller.get();
            ConnectingScreen launch = ConnectingScreen.show(activity, "Racing Game", "Living room PC",
                    activity.getString(R.string.launch_curtain_opening), null, () -> { });
            launch.showCurtain(null, activity.getString(R.string.launch_curtain_sign_in_any), "Racing Game", () -> { });
            ShadowLooper.idleMainLooper();
            Rect show = visibleButton(launch.dialog().findViewById(R.id.conn_show_screen));
            Rect cancel = visibleButton(launch.dialog().findViewById(R.id.conn_cancel));
            assertTrue(show.bottom < cancel.top);
            assertEquals(View.GONE, launch.dialog().findViewById(R.id.conn_attention_title).getVisibility());
            launch.dismiss();

            ConnectingScreen failed = ConnectingScreen.failure(activity, "Racing Game", "Living room PC", null,
                    activity.getString(R.string.conn_terminated_title),
                    activity.getString(R.string.lost_connection) + "\n\n" + activity.getString(R.string.stream_recovery_stopped),
                    new ConnectingScreen.Failure() {
                        @Override public int retryLabel() { return R.string.stream_reconnect; }
                        @Override public void onTryAgain() { }
                        @Override public void onBack() { }
                        @Override public CharSequence testNetwork() { return null; }
                    });
            failed.showFailure();
            ShadowLooper.idleMainLooper();
            ScrollView scroll = failed.dialog().findViewById(R.id.conn_error_scroll);
            assertEquals("the look of the screen the game was picked on", AppTheme.Look.DAY, AppTheme.look(scroll.getContext()));
            assertTrue(scroll.getClipToPadding());
            assertEquals("the reason and the action are both visible from the top", 0, scroll.getScrollY());
            View retry = failed.dialog().findViewById(R.id.conn_retry);
            assertTrue("the remote starts on reconnect", retry.hasFocus());
            visibleButton(retry);
            failed.dismiss();
        } finally {
            RuntimeEnvironment.setFontScale(1f);
            InputSource.remember(InputSource.NONE);
        }
    }

    static ConnectingScreen blockedStart(Activity activity, boolean settings) {
        return ConnectingScreen.failure(activity, "Racing Game", "Living room PC", null,
                activity.getString(R.string.conn_error_title),
                activity.getString(settings ? R.string.startup_device_resolution_unsupported : R.string.startup_not_paired),
                new ConnectingScreen.Failure() {
                    @Override public int retryLabel() { return 0; }
                    @Override public boolean offerNetworkTest() { return false; }
                    @Override public void onTryAgain() { throw new AssertionError(); }
                    @Override public void onBack() { }
                    @Override public CharSequence testNetwork() { throw new AssertionError(); }
                    @Override public CharSequence streamSettings() {
                        return settings ? ConnectingScreen.settingsLine(activity, 5120, 2880, 60, 20000) : null;
                    }
                });
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(qualifiers = "de-w851dp-h393dp-land-night-xhdpi")
    public void permanentBlockersKeepInstructionsAndTheirOnlyActionReachableWithAKeyboard() {
        RuntimeEnvironment.setFontScale(2f);
        InputSource.remember(InputSource.KEYBOARD);
        try (var controller = Robolectric.buildActivity(Stream.class).setup().visible()) {
            Activity activity = controller.get();
            for (boolean settings : new boolean[] {false, true}) {
                String reason = activity.getString(settings ? R.string.startup_device_resolution_unsupported : R.string.startup_not_paired);
                ConnectingScreen failed = blockedStart(activity, settings);
                failed.showFailure();
                ShadowLooper.idleMainLooper();
                View action = failed.dialog().findViewById(settings ? R.id.conn_settings : R.id.conn_back);
                assertTrue(action.hasFocus());
                visibleButton(action);
                visibleButton(failed.dialog().findViewById(R.id.conn_back));
                ScrollView scroll = failed.dialog().findViewById(R.id.conn_error_scroll);
                assertEquals(settings ? "Stream settings" : "Back", 0, scroll.getScrollY());
                assertEquals("what to do is there without another press", reason, text(failed.dialog(), R.id.conn_error_message));
                assertEquals(View.GONE, failed.dialog().findViewById(R.id.conn_error_details).getVisibility());
                failed.dismiss();
            }
        } finally {
            RuntimeEnvironment.setFontScale(1f);
            InputSource.remember(InputSource.NONE);
        }
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(qualifiers = "de-w851dp-h393dp-land-night-xhdpi")
    public void dpadScrollsLongInstructionsWithoutLosingTheFocusedAction() {
        RuntimeEnvironment.setFontScale(2f);
        InputSource.remember(InputSource.PAD);
        try (var controller = Robolectric.buildActivity(Stream.class).setup().visible()) {
            Activity activity = controller.get();
            ConnectingScreen screen = ConnectingScreen.show(activity, "Racing Game", "PC",
                    activity.getString(R.string.launch_curtain_opening), null, () -> { });
            String attention = activity.getString(R.string.launch_curtain_sign_in_any);
            screen.showCurtain(null, attention, "Login window\nAccount settings", () -> { });
            ShadowLooper.idleMainLooper(650, java.util.concurrent.TimeUnit.MILLISECONDS);
            View show = screen.dialog().findViewById(R.id.conn_show_screen);
            View cancel = screen.dialog().findViewById(R.id.conn_cancel);
            assertTrue(visibleButton(show).right < visibleButton(cancel).left);
            assertTrue(show.hasFocus());
            ScrollView text = screen.dialog().findViewById(R.id.conn_text_scroll);
            text.setSmoothScrollingEnabled(false);
            assertTrue(text.canScrollVertically(1));
            screen.dialog().dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_DOWN));
            int down = text.getScrollY();
            assertTrue(down > 0);
            assertTrue(show.hasFocus());
            screen.dialog().dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_UP));
            assertTrue("and back up again, still from the button", text.getScrollY() < down);
            assertTrue(show.hasFocus());
            assertTrue(cancel.requestFocus());
            screen.showCurtain(null, attention, "Login window", () -> { });
            ShadowLooper.idleMainLooper();
            assertTrue("a changing window title must not take focus", cancel.hasFocus());
            screen.dismiss();
        } finally {
            RuntimeEnvironment.setFontScale(1f);
            InputSource.remember(InputSource.NONE);
        }
    }

    /** nightjar#448: a stick pushed off the button must not land on the game's name, the PC and the word under them. */
    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(qualifiers = "w960dp-h600dp-land-night-xhdpi")
    public void theWordsOfAStartAreNoFocusStop() {
        InputSource.remember(InputSource.PAD);
        try (var controller = Robolectric.buildActivity(Stream.class).setup().visible()) {
            ConnectingScreen screen = ConnectingScreen.show(controller.get(), "Racing Game", "PC", "Starting", null, () -> { });
            ShadowLooper.idleMainLooper();
            View window = screen.dialog().getWindow().getDecorView();
            assertNull("nothing has the focus before Cancel takes it", window.findFocus());
            ShadowLooper.idleMainLooper(650, java.util.concurrent.TimeUnit.MILLISECONDS);
            View cancel = screen.dialog().findViewById(R.id.conn_cancel);
            assertTrue(cancel.hasFocus());
            for (int direction : new int[] {View.FOCUS_UP, View.FOCUS_DOWN, View.FOCUS_LEFT, View.FOCUS_RIGHT}) {
                assertNull("direction " + direction, cancel.focusSearch(direction));
            }
            // What the first press after a touch does: Android looks for the first stop from the top.
            cancel.clearFocus();
            window.restoreDefaultFocus();
            assertTrue(cancel.hasFocus());
            screen.dismiss();
        } finally {
            InputSource.remember(InputSource.NONE);
        }
    }

    /** A long reason still scrolls by keys to its last row and back, and nothing draws a box over the whole page on the way. */
    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(qualifiers = "de-w851dp-h393dp-land-night-xhdpi")
    public void aLongReasonScrollsByKeysWithoutABoxAroundThePage() {
        RuntimeEnvironment.setFontScale(2f);
        InputSource.remember(InputSource.PAD);
        try (var controller = Robolectric.buildActivity(Stream.class).setup().visible()) {
            Activity activity = controller.get();
            String reason = String.join(" ", java.util.Collections.nCopies(6, activity.getString(R.string.startup_device_resolution_unsupported)));
            ConnectingScreen screen = ConnectingScreen.failure(activity, "Racing Game", "PC", null, activity.getString(R.string.conn_error_title), reason,
                    new ConnectingScreen.Failure() {
                        @Override public void onTryAgain() { }
                        @Override public CharSequence testNetwork() { return ""; }
                        @Override public void onBack() { }
                    });
            screen.showFailure();
            ShadowLooper.idleMainLooper();
            ScrollView page = screen.dialog().findViewById(R.id.conn_error_scroll);
            page.setSmoothScrollingEnabled(false);
            View retry = screen.dialog().findViewById(R.id.conn_retry);
            View back = screen.dialog().findViewById(R.id.conn_back);
            View test = screen.dialog().findViewById(R.id.conn_test);
            assertTrue(retry.hasFocus());
            press(screen, page, KeyEvent.KEYCODE_DPAD_UP, back);
            assertEquals("the page is back at its top", 0, page.getScrollY());
            press(screen, page, KeyEvent.KEYCODE_DPAD_DOWN, retry);
            View more = screen.dialog().findViewById(R.id.conn_error_details);
            press(screen, page, KeyEvent.KEYCODE_DPAD_DOWN, more);
            more.performClick();
            ShadowLooper.idleMainLooper();
            press(screen, page, KeyEvent.KEYCODE_DPAD_DOWN, test);
            screen.dismiss();
        } finally {
            RuntimeEnvironment.setFontScale(1f);
            InputSource.remember(InputSource.NONE);
        }
    }

    /** Presses a direction until {@code target} has the focus and is in sight. Every press must move the page or the focus. */
    private static void press(ConnectingScreen screen, ScrollView page, int key, View target) {
        View window = screen.dialog().getWindow().getDecorView();
        for (int presses = 0; presses < 40 && !target.hasFocus(); presses++) {
            int scrolled = page.getScrollY();
            View focused = window.findFocus();
            screen.dialog().dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, key));
            screen.dialog().dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, key));
            ShadowLooper.idleMainLooper();
            assertTrue("press " + presses, page.getScrollY() != scrolled || window.findFocus() != focused);
            assertFalse("a box over the whole page", page.isFocused() && page.getDefaultFocusHighlightEnabled());
        }
        assertTrue(target.hasFocus());
        visibleButton(target);
    }

    /** nightjar#7: Cancel button's focus ring/halo must not be clipped by its parent containers in portrait or TV landscape. */
    @Test
    @Config(qualifiers = "w411dp-h891dp-port-xxhdpi")
    public void cancelButtonContainersDisableClippingInPortrait() {
        assertCancelAncestorsUnclipped();
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void cancelButtonContainersDisableClippingOnTvLandscape() {
        assertCancelAncestorsUnclipped();
    }

    private void assertCancelAncestorsUnclipped() {
        ActivityController<Stream> controller = Robolectric.buildActivity(Stream.class).setup();
        try {
            ConnectingScreen screen = ConnectingScreen.show(controller.get(), "Racing Game", "PC", "Connecting", null, () -> { });
            android.app.Dialog dialog = screen.dialog();
            ShadowLooper.idleMainLooper();
            View cancel = dialog.findViewById(R.id.conn_cancel);
            View host = dialog.findViewById(R.id.conn_host);
            assertNotNull(cancel);
            assertNotNull(host);
            android.view.ViewParent parent = cancel.getParent();
            while (parent instanceof android.view.ViewGroup) {
                android.view.ViewGroup group = (android.view.ViewGroup) parent;
                assertFalse(group.getClass().getSimpleName() + " must not clip children", group.getClipChildren());
                assertFalse(group.getClass().getSimpleName() + " must not clip to padding", group.getClipToPadding());
                if (group == host) break;
                parent = group.getParent();
            }
            screen.dismiss();
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** A TV may cut off its edge: Back, which takes focus, stands inside what every set shows. */
    @Test
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void onATvTheFailurePagesBackIsOutOfTheOverscan() {
        try (var controller = Robolectric.buildActivity(Stream.class).setup().visible()) {
            ConnectingScreen screen = ConnectingScreen.failure(controller.get(), "Racing Game", "PC", null, "Connection Error", "No.",
                    new ConnectingScreen.Failure() {
                        @Override public void onTryAgain() { }
                        @Override public CharSequence testNetwork() { return "Fine"; }
                        @Override public void onBack() { }
                    });
            screen.showFailure();
            ShadowLooper.idleMainLooper();
            View back = screen.dialog().findViewById(R.id.conn_back);
            int[] at = new int[2];
            back.getLocationInWindow(at);
            assertTrue("Back starts at " + at[1], at[1] >= back.getResources().getDimensionPixelSize(R.dimen.shell_overscan_vertical));
            screen.dismiss();
        }
    }

    /** The PC's words and what to do take four lines on a TV: they keep clear of Back, with the button in sight. */
    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void onATvLongWordsKeepClearOfBack() {
        try (var controller = Robolectric.buildActivity(Stream.class).setup().visible()) {
            Activity activity = controller.get();
            String reason = activity.getString(R.string.startup_permission_denied) + "\n" + activity.getString(R.string.host_failure_reason,
                    "Turn on Launch apps for this device in the Rubylight console, under Devices.");
            ConnectingScreen screen = ConnectingScreen.failure(activity, "Racing Game", "PC", null, activity.getString(R.string.conn_error_title), reason,
                    new ConnectingScreen.Failure() {
                        @Override public void onTryAgain() { }
                        @Override public CharSequence testNetwork() { return "Fine"; }
                        @Override public void onBack() { }
                    });
            screen.showFailure();
            ShadowLooper.idleMainLooper();
            View back = screen.dialog().findViewById(R.id.conn_back);
            int[] over = new int[2], under = new int[2];
            back.getLocationInWindow(over);
            screen.dialog().findViewById(R.id.conn_error_status).getLocationInWindow(under);
            float clear = (under[1] - over[1] - back.getHeight()) / activity.getResources().getDisplayMetrics().density;
            assertTrue(clear + " dp", clear >= 12);
            visibleButton(screen.dialog().findViewById(R.id.conn_retry));
            screen.dismiss();
        }
    }

    /** A game's wide art fills the window; a cover stands sharp beside the words, over its own colours, and never over them. */
    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void aCoverStandsBesideTheWordsAndWideArtHasNoCover() {
        try (var controller = Robolectric.buildActivity(Stream.class).setup().visible()) {
            ConnectingScreen screen = ConnectingScreen.show(controller.get(), "Racing Game", "PC", "Connecting", null, () -> { });
            screen.showCover(android.graphics.Bitmap.createBitmap(200, 300, android.graphics.Bitmap.Config.ARGB_8888));
            ShadowLooper.idleMainLooper();
            View cover = screen.dialog().findViewById(R.id.conn_cover);
            assertEquals(View.VISIBLE, cover.getVisibility());
            Rect art = new Rect(), words = new Rect();
            assertTrue(cover.getGlobalVisibleRect(art));
            assertEquals("whole", cover.getHeight(), art.height());
            assertTrue(screen.dialog().findViewById(R.id.conn_title).getGlobalVisibleRect(words));
            assertTrue(words.right <= art.left);
            screen.showCover(android.graphics.Bitmap.createBitmap(320, 180, android.graphics.Bitmap.Config.ARGB_8888));
            ShadowLooper.idleMainLooper();
            assertEquals(View.GONE, cover.getVisibility());
            screen.dismiss();
        }
    }

    /** The words of a failure stay readable over any picture: both scrims together are as strong as the words need, to their end. */
    @Test
    public void theScrimReachesAsFarAsTheWords() {
        for (float end : new float[] {.45f, .6f, .8f}) {
            for (float x = 0f; x <= end; x += .05f) {
                float t = Math.max(0f, Math.min(1f, (x - .38f) / .46f));
                float art = .74f * (1f - t * t * (3f - 2f * t));
                float both = 1f - (1f - art) * (1f - WordsScrim.missing(x, end, .74f));
                assertTrue(x + " of " + end + ": " + both, both >= .739f);
            }
            assertEquals("the far side keeps the picture", 0f, WordsScrim.missing(1.2f, end, .74f), 0f);
        }
    }

    /** AAU-27: ConnectingScreen returns null on finishing activities and ignores async UI updates once dismissed or finishing. */
    @Test
    public void asyncUiUpdatesGuardAgainstDismissedAndFinishingActivity() {
        ActivityController<Stream> controller = Robolectric.buildActivity(Stream.class).setup();
        Stream activity = controller.get();
        ConnectingScreen screen = ConnectingScreen.show(activity, "Racing Game", "PC", "Connecting", "Init", () -> { });
        assertNotNull(screen);
        screen.dismiss();
        ShadowLooper.idleMainLooper();
        screen.setWord("AfterDismiss");
        screen.setDetail("AfterDismissDetail");
        screen.showFailure();
        ShadowLooper.idleMainLooper();
        assertFalse(screen.dialog().isShowing());

        activity.finish();
        assertNull("failure returns null when activity is finishing", ConnectingScreen.failure(activity, "Game", "PC",
                null, "Err", "Msg", new ConnectingScreen.Failure() {
                    @Override public void onTryAgain() { }
                    @Override public CharSequence testNetwork() { return ""; }
                    @Override public void onBack() { }
                }));
        controller.pause().stop().destroy();
    }
}
