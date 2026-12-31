package com.limelight;

import android.app.Application;
import android.hardware.display.DisplayManager;
import android.os.Looper;
import android.os.SystemClock;
import android.view.Display;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.Window;
import android.view.WindowManager;

import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.StreamPresentation;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDisplayManager;

import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;

/** How long a stream keeps the screen on (nightjar#526), and which input counts. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class GameScreenHoldTest {
    private Game game;

    private void stream(int minutes) {
        game = Robolectric.buildActivity(Game.class).get();
        game.setTheme(R.style.StreamTheme);
        game.setContentView(new View(game));
        game.prefConfig = new PreferenceConfiguration();
        game.prefConfig.screenTimeoutMinutes = minutes;
        game.screenHold.start();
    }

    private static void minutes(int minutes) {
        Shadows.shadowOf(Looper.getMainLooper()).idleFor(minutes, TimeUnit.MINUTES);
    }

    private static boolean held(Window window) {
        return (window.getAttributes().flags & WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON) != 0;
    }

    private void assertHeldAgainBy(String input, Runnable send) {
        minutes(11);
        assertFalse("before " + input, held(game.getWindow()));
        send.run();
        Shadows.shadowOf(Looper.getMainLooper()).idle();
        assertTrue(input, held(game.getWindow()));
    }

    @Test public void byDefaultTheScreenStaysOnForTheWholeStreamAndNothingRuns() {
        stream(0);
        assertTrue("no timer", Shadows.shadowOf(Looper.getMainLooper()).isIdle());
        assertEquals(java.time.Duration.ZERO, Shadows.shadowOf(Looper.getMainLooper()).getNextScheduledTaskTime());
        minutes(600);
        assertTrue(held(game.getWindow()));
        game.screenHold.stop();
        assertFalse(held(game.getWindow()));
    }

    @Test public void afterTheTimeWithoutInputTheScreenIsTheDevicesOwn() {
        stream(10);
        minutes(9);
        game.screenHold.noteInput();
        minutes(9);
        assertTrue("ten minutes count from the last input", held(game.getWindow()));
        minutes(1);
        assertFalse(held(game.getWindow()));
        game.screenHold.noteInput();
        Shadows.shadowOf(Looper.getMainLooper()).idle();
        assertTrue(held(game.getWindow()));
        minutes(10);
        assertFalse("and again", held(game.getWindow()));
    }

    @Test public void anEndedStreamHoldsNothingWhateverComesLate() {
        stream(5);
        game.screenHold.stop();
        game.screenHold.noteInput();
        minutes(6);
        assertFalse(held(game.getWindow()));
        stream(5);
        minutes(5);
        game.screenHold.noteInput();
        game.screenHold.stop();
        Shadows.shadowOf(Looper.getMainLooper()).idle();
        assertFalse("the press came just before the end", held(game.getWindow()));
    }

    @Test public void keysTouchesMiceTextAndControllersCount() throws Exception {
        stream(10);
        assertHeldAgainBy("a key", () -> game.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_VOLUME_MUTE)));
        assertHeldAgainBy("a touch", () -> game.dispatchTouchEvent(motion(MotionEvent.ACTION_CANCEL, InputDevice.SOURCE_TOUCHSCREEN, 5)));
        assertHeldAgainBy("a mouse", () -> game.touchInput.handleMotionEvent(null, motion(MotionEvent.ACTION_HOVER_MOVE, InputDevice.SOURCE_MOUSE, 5)));
        assertHeldAgainBy("text", () -> game.handleTextInput("a"));
        Thread reader = new Thread(game::onControllerInput);
        minutes(11);
        assertFalse(held(game.getWindow()));
        reader.start();
        reader.join();
        assertFalse("windows change on the UI thread only", held(game.getWindow()));
        Shadows.shadowOf(Looper.getMainLooper()).idle();
        assertTrue("a controller Nightjar reads itself", held(game.getWindow()));
    }

    @Test public void aStickCountsWhenItMovesAndNotAtRest() {
        stream(10);
        stick(0.05f);
        assertHeldAgainBy("a stick", () -> stick(0.6f));
        assertHeldAgainBy("letting it go", () -> stick(0.05f));
        minutes(11);
        for (float drift : new float[] {0.1f, 0.02f, 0.12f, 0.05f}) stick(drift);
        Shadows.shadowOf(Looper.getMainLooper()).idle();
        assertFalse("noise at rest", held(game.getWindow()));
    }

    private void stick(float x) {
        game.screenHold.noteInput(motion(MotionEvent.ACTION_MOVE, InputDevice.SOURCE_JOYSTICK, x));
    }

    @Test public void thePictureOnAnotherDisplayIsLetGoToo() {
        int id = ShadowDisplayManager.addDisplay("w1280dp-h720dp");
        Display display = RuntimeEnvironment.getApplication().getSystemService(DisplayManager.class).getDisplay(id);
        game = Robolectric.buildActivity(Game.class).get();
        game.setTheme(R.style.StreamTheme);
        game.prefConfig = new PreferenceConfiguration();
        game.prefConfig.screenTimeoutMinutes = 5;
        game.externalPresentation = new StreamPresentation(game, display);
        game.externalPresentation.create();
        Window window = game.externalPresentation.getWindow();
        game.screenHold.start();
        assertTrue(held(window));
        minutes(5);
        assertFalse(held(window));
        assertFalse(held(game.getWindow()));
        game.screenHold.noteInput();
        Shadows.shadowOf(Looper.getMainLooper()).idle();
        assertTrue(held(window));
    }

    private static MotionEvent motion(int action, int source, float x) {
        long now = SystemClock.uptimeMillis();
        MotionEvent event = MotionEvent.obtain(now, now, action, x, 0, 0);
        event.setSource(source);
        return event;
    }
}
