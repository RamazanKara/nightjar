package com.limelight;

import android.app.Application;
import android.content.ComponentName;
import android.hardware.display.DisplayManager;
import android.hardware.usb.UsbConfiguration;
import android.hardware.usb.UsbDevice;
import android.hardware.usb.UsbInterface;
import android.hardware.usb.UsbManager;
import android.os.Looper;
import android.os.SystemClock;
import android.view.Display;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.Window;
import android.view.WindowManager;

import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.usb.UsbForwarding;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.StreamConfiguration;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.StreamPresentation;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.shadow.api.Shadow;
import org.robolectric.shadows.ShadowDisplayManager;
import org.robolectric.util.ReflectionHelpers;

import java.util.Map;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;

/** How long a stream keeps the screen on (nightjar#526), and which input counts. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class GameScreenHoldTest {
    private Game game;

    private static final class Pc extends NvConnection {
        Pc() {
            super(null, new ComputerDetails.AddressTuple("127.0.0.1", 47989), 47984, "test",
                    new StreamConfiguration.Builder().build(), null, null);
        }

        @Override public void sendControllerInput(short number, short mask, int buttons, byte leftTrigger,
                                                  byte rightTrigger, short leftX, short leftY, short rightX, short rightY) { }
    }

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

    /** Its own keep-on flag was there before the stream, and a reconnect shows the same window. */
    @Test public void thePictureOnAnotherDisplayStaysOnThroughAReconnect() {
        for (int minutes : new int[] {0, 5}) {
            int id = ShadowDisplayManager.addDisplay("w1280dp-h720dp");
            Display display = RuntimeEnvironment.getApplication().getSystemService(DisplayManager.class).getDisplay(id);
            stream(minutes);
            game.externalPresentation = new StreamPresentation(game, display);
            game.externalPresentation.create();
            Window window = game.externalPresentation.getWindow();
            game.screenHold.stop();
            assertTrue("setting " + minutes, held(window));
            assertFalse(held(game.getWindow()));
            game.screenHold.start();
            minutes(6);
            assertEquals("setting " + minutes, minutes == 0, held(window));
            game.screenHold.stop();
            assertTrue("let go before the reconnect, setting " + minutes, held(window));
        }
    }

    @Test public void aStickHeldAtItsEndHoldsTheScreenUntilItIsLetGo() {
        stream(10);
        // Robolectric answers a binding without a binder, which Android never does: no SHIELD service runs here.
        Shadows.shadowOf(RuntimeEnvironment.getApplication()).declareComponentUnbindable(
                new ComponentName("com.nvidia.blakepairing", "com.nvidia.blakepairing.AccessoryService"));
        game.controllerHandler = new ControllerHandler(game, new Pc(), null, game.prefConfig);
        try {
            game.controllerHandler.reportOscState(0, Short.MAX_VALUE, (short) 0, (short) 0, (short) 0, (byte) 0, (byte) 0);
            minutes(35);
            assertTrue("no new event, but in use", held(game.getWindow()));
            game.controllerHandler.reportOscState(0, (short) 3000, (short) 0, (short) 0, (short) 0, (byte) 0, (byte) 0);
            minutes(21);
            assertFalse("the drift of a stick at rest", held(game.getWindow()));
        } finally {
            game.controllerHandler.destroy();
        }
    }

    @Test public void aMouseThatGoesToThePcOverUsbHoldsTheScreen() {
        stream(10);
        minutes(10);
        assertFalse(held(game.getWindow()));
        UsbForwarding usb = game.menuActions.usbForwarding();
        UsbDevice mouse = Shadow.newInstanceOf(UsbDevice.class);
        ReflectionHelpers.setField(mouse, "mName", "/dev/bus/usb/001/004");
        ReflectionHelpers.setField(mouse, "mProductName", "Mouse");
        ReflectionHelpers.setField(mouse, "mConfigurations", new UsbConfiguration[0]);
        ReflectionHelpers.setField(mouse, "mInterfaces", new UsbInterface[0]);
        Shadows.shadowOf(game.getSystemService(UsbManager.class)).addOrUpdateUsbDevice(mouse, true);
        // It stays "being attached": the thread that would ask the PC does not run here.
        ReflectionHelpers.setField(usb, "worker", new java.util.concurrent.ScheduledThreadPoolExecutor(0) {
            @Override public void execute(Runnable task) { }
        });
        ReflectionHelpers.callInstanceMethod(usb, "open", ReflectionHelpers.ClassParameter.from(UsbDevice.class, mouse));
        Shadows.shadowOf(Looper.getMainLooper()).idle();
        assertTrue("plugged in", held(game.getWindow()));
        minutes(35);
        assertTrue("in use, which nobody sees here", held(game.getWindow()));
        Map<String, Object> forwarded = ReflectionHelpers.getField(usb, "forwarded");
        forwarded.clear();
        minutes(21);
        assertFalse("detached", held(game.getWindow()));
    }

    private static MotionEvent motion(int action, int source, float x) {
        long now = SystemClock.uptimeMillis();
        MotionEvent event = MotionEvent.obtain(now, now, action, x, 0, 0);
        event.setSource(source);
        return event;
    }
}
