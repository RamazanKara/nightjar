package com.limelight;

import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.graphics.Rect;
import android.hardware.usb.UsbDevice;
import android.preference.PreferenceManager;
import android.view.InputDevice;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;

import com.limelight.binding.input.driver.UsbControllerPrompts;
import com.limelight.binding.input.driver.UsbPads;
import com.limelight.binding.usb.UsbAnswers;
import com.limelight.binding.usb.UsbGear;
import com.limelight.binding.usb.UsbTable;
import com.limelight.nativeapi.KnownCapabilities;
import com.limelight.nativeapi.NativeApiClient;
import com.limelight.nvstream.http.NvApp;
import com.limelight.ui.UsbCards;
import com.limelight.ui.UsbQuestionCard.Stage;
import com.limelight.ui.UsbQuestionPanel;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.function.BooleanSupplier;

import static org.junit.Assert.*;

/** The question about a USB device over a running stream: who gets it, who may answer it, and that it goes by itself. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, qualifiers = "w832dp-h750dp-land-420dpi",
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class, instrumentedPackages = "com.limelight.nvstream.jni")
public class GameUsbTest {
    private static final String WHEEL = "046d:c24f";
    private final Context context = RuntimeEnvironment.getApplication();
    private ActivityController<GameModernControlsTouchTest.StreamGame> controller;
    private Game game;
    private boolean takesUsb = true;
    /** The PC, for a start that has to ask it first. */
    private NativeApiClient pc;

    @Before
    public void stream() {
        UsbGear.takesUsb(context);
        PreferenceManager.getDefaultSharedPreferences(context).edit().putBoolean("checkbox_show_onscreen_controls", true).commit();
        controller = Robolectric.buildActivity(GameModernControlsTouchTest.StreamGame.class,
                new Intent(context, GameModernControlsTouchTest.StreamGame.class).putExtra(Game.EXTRA_HOST, "192.0.2.1")
                        .putExtra(Game.EXTRA_UNIQUEID, "device").putExtra(Game.EXTRA_APP_ID, 11).putExtra(Game.EXTRA_APP_NAME, "Desktop")
                        .putExtra(Game.EXTRA_PC_UUID, "pc").putExtra(Game.EXTRA_PC_NAME, "Living Room")).setup();
        idle(0);
        game = controller.get();
        game.connected = game.foreground = true;
        game.streamMenu = null; // the connecting screen has gone
        game.conn = new GameTouchInputTest.RecordingConnection() {
            @Override public boolean canSendInput() { return true; }
            @Override public boolean offersUsbForwarding() { return takesUsb; }
            @Override public NativeApiClient nativeApiClient() { return pc; }
        };
    }

    @After
    public void leave() {
        if (game.usbForwarding != null) game.usbForwarding.stop();
        controller.pause().stop().destroy();
        UsbAnswers.streamStarts(false, "pc");
        UsbAnswers.before(context, "pc");
        UsbControllerPrompts.resetForTests(context);
        idle(0);
    }

    private static void idle(long ms) {
        ShadowLooper.idleMainLooper(ms, TimeUnit.MILLISECONDS);
    }

    private UsbQuestionPanel question() {
        return ReflectionHelpers.getField(game.usb, "question");
    }

    private UsbDevice wheel() {
        UsbDevice wheel = UsbGear.wheel("/dev/bus/usb/001/004");
        UsbGear.plugIn(context, wheel, false);
        return wheel;
    }

    /** The question of a wheel that was plugged in just now, ready to take presses. */
    private UsbQuestionPanel asked() {
        game.usb.start();
        wheel();
        idle(UsbTable.SETTLED_MS);
        assertNotNull(question());
        idle(UsbTable.CARD_STILL_MS);
        return question();
    }

    private static KeyEvent key(int code, int action, int source) {
        return new KeyEvent(0, 0, action, code, 0, 0, KeyCharacterMap.VIRTUAL_KEYBOARD, 0, 0, source);
    }

    private boolean press(int code, int source) {
        boolean down = game.usb.key(key(code, KeyEvent.ACTION_DOWN, source));
        boolean up = game.usb.key(key(code, KeyEvent.ACTION_UP, source));
        assertEquals("a key that went to the PC comes up there too", down, up);
        return down;
    }

    @Test
    public void itAsksAboutWhatIsPluggedInDuringTheStreamAndClosesWithNothingDecided() {
        UsbGear.plugIn(context, UsbGear.stick("/dev/bus/usb/001/002"), false);
        game.usb.start();
        idle(20_000);
        assertNull("it was there before, so the question was on the way here", question());

        UsbGear.plugIn(context, UsbGear.drive("/dev/bus/usb/001/003"), false);
        idle(20_000);
        assertNull(question());

        wheel();
        idle(UsbTable.SETTLED_MS);
        assertNotNull(question());
        assertEquals(Stage.ASK, question().stage());
        idle(UsbTable.CARD_IN_STREAM_MS - 500);
        assertNotNull(question());
        // Every frame drawn meanwhile moves this clock a little further.
        idle(1000);
        assertNull(question());
        UsbAnswers answers = game.usb.forwarding().answers();
        assertFalse(answers.along(WHEEL) || answers.keep(WHEEL) || answers.once(WHEEL));
        idle(60_000);
        assertNull("once is enough", question());
    }

    /** Runs what comes before the launch, as the connection's thread does; {@code during} runs over and over while it waits for a device. Answers how long it took. */
    private long launch(BooleanSupplier givenUp, Runnable during) throws InterruptedException {
        long began = System.nanoTime();
        Thread connection = new Thread(() -> game.usb.bringAhead(givenUp));
        connection.start();
        while (connection.isAlive()) {
            idle(0);
            if (game.usbForwarding != null) during.run();
            connection.join(10);
            assertTrue("the game never starts", System.nanoTime() - began < 20_000_000_000L);
        }
        long took = (System.nanoTime() - began) / 1_000_000;
        idle(0);
        return took;
    }

    private void comesAlong(boolean allowed) {
        UsbGear.plugIn(context, UsbGear.wheel("/dev/bus/usb/001/004"), allowed);
        new UsbAnswers(context).answer(WHEEL, true, true);
    }

    @Test
    public void aLaunchWithoutUsbDevicesAsksAndWaitsForNothing() throws Exception {
        UsbGear.pcSays("pc", "ready", 3);
        assertTrue(launch(() -> false, () -> { }) < 1000);
        wheel();
        assertTrue("one that stays here", launch(() -> false, () -> { }) < 1000);
        assertNull(game.usbForwarding);
        // A PC that takes devices only in a stream, or that is not ready.
        comesAlong(true);
        for (Object[] pc : new Object[][] {{"ready", 2}, {"needs_setup", 3}, {null, 3}}) {
            UsbGear.pcSays("pc", (String) pc[0], (int) pc[1]);
            assertTrue(launch(() -> false, () -> { }) < 1000);
            assertNull(game.usbForwarding);
        }
        UsbGear.pcSays("pc", "ready", 3);
        game.prefConfig.usbAutoForwarding = false;
        assertTrue("this game keeps them here", launch(() -> false, () -> { }) < 1000);
        assertNull(game.usbForwarding);
    }

    /** A shortcut's start can be the first to ask the PC. It asks only for a device that comes along, and not for long. */
    @Test
    public void aStartThatNobodyAskedThePcForHearsFromItFirst() throws Exception {
        wheel();
        KnownCapabilities.clear();
        AtomicInteger asked = new AtomicInteger();
        CountDownLatch over = new CountDownLatch(1);
        pc = UsbGear.pc("pc", "ready", 3, () -> {
            asked.incrementAndGet();
            try {
                over.await(20, TimeUnit.SECONDS);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        });
        assertTrue("one that stays here", launch(() -> false, () -> { }) < 1000);
        assertEquals(0, asked.get());

        comesAlong(true);
        long took = launch(() -> false, () -> { });
        assertEquals(1, asked.get());
        assertTrue(took + " ms", took >= 1800 && took < 4000);
        assertNull("the game starts without it", game.usbForwarding);
        assertTrue("a stopped launch waits no longer", launch(() -> true, () -> { }) < 1000);
        over.countDown();
        // A stopped launch leaves its question behind: on a busy machine the answer comes later than this line.
        for (Thread question : Thread.getAllStackTraces().keySet()) {
            if (question.getName().equals("USB before the launch")) question.join(20_000);
        }
        KnownCapabilities.clear();

        pc = null;
        assertTrue("a PC without the native API", launch(() -> false, () -> { }) < 1000);
        assertNull(game.usbForwarding);

        pc = UsbGear.pc("pc", "ready", 3, () -> { });
        // On a busy machine the answer can take longer than a start waits. The next one knows it.
        for (int start = 0; start < 5 && game.usbForwarding == null; start++) {
            launch(() -> game.usbForwarding != null, () -> { });
        }
        assertNotNull("it goes there before the game", game.usbForwarding);
    }

    @Test
    public void onlyAGameOnThisScreenBringsThem() throws Exception {
        UsbGear.pcSays("pc", "ready", 3);
        comesAlong(true);
        NvApp played = game.app, small = new NvApp("Desktop", 11, false), quit = new NvApp("Terminate", 2147483504, false);
        small.setSmallStreamInputOnly(true);
        NvApp[] others = {small, quit, new NvApp("Input", 2147483506, false), new NvApp("Monitor", 2147483505, false), NvApp.speakersOnly("Sound")};
        for (NvApp other : others) {
            game.app = other;
            launch(() -> false, () -> { });
            assertNull(other.getAppName(), game.usbForwarding);
        }
        game.app = played;
        launch(() -> true, () -> { });
        assertNotNull(game.usbForwarding);
    }

    /** A security key chosen for the next game stays here for a remote's input and a second screen, and goes with the game. */
    @Test
    public void whatWasChosenOnceWaitsForTheNextRealStream() {
        UsbDevice key = UsbGear.device("/dev/bus/usb/001/006", "YubiKey", 0x1050, 0x0407, new int[] {11, 0, 0});
        UsbGear.plugIn(context, key, true);
        UsbGear.plugIn(context, UsbGear.wheel("/dev/bus/usb/001/004"), true);
        UsbAnswers.before(context, "pc").answer("1050:0407", false, true);
        UsbAnswers.before(context, "pc").answer(WHEEL, true, true);
        NvApp played = game.app, input = new NvApp("Desktop", 11, false);
        input.setSmallStreamInputOnly(true);
        for (boolean second : new boolean[] {false, true}) {
            game.app = second ? played : input;
            game.getIntent().putExtra(DualScreen.EXTRA_SECOND_SCREEN, second);
            game.prefConfig.usbAutoForwarding = true;
            game.usb.streamStarts();
            game.usb.start();
            assertNull(game.usbForwarding);
            assertFalse("its driver here has the wheel", game.prefConfig.usbAutoForwarding);
            game.usb.stop();
            assertTrue(UsbAnswers.before(context, "pc").once("1050:0407"));
        }
        game.getIntent().removeExtra(DualScreen.EXTRA_SECOND_SCREEN);
        game.app = played;
        game.prefConfig.usbAutoForwarding = true;
        game.usb.streamStarts();
        game.usb.start();
        assertTrue(game.usbForwarding.isForwarded(key));
        assertTrue(game.usbForwarding.isForwarded(UsbGear.wheel("/dev/bus/usb/001/004")));
    }

    @Test
    public void theLaunchWaitsForAndroidsQuestionAndGoesOnWithTheAnswer() throws Exception {
        UsbGear.pcSays("pc", "ready", 3);
        comesAlong(false);
        UsbDevice wheel = UsbGear.wheel("/dev/bus/usb/001/004");
        long began = System.nanoTime();
        // Longer than the PC gets: the game must not start under the dialog.
        long took = launch(() -> false, () -> {
            if (!game.usbForwarding.asksAbout(wheel) || System.nanoTime() - began < 6_000_000_000L) return;
            UsbGear.answered(context, "com.limelight.USB_FORWARDING_PERMISSION", wheel, false);
        });
        assertTrue(took + " ms", took >= 6000 && took < 9000);
        assertEquals(UsbTable.Stand.FAILED, game.usbForwarding.stand(wheel));
    }

    @Test
    public void aSlowDeviceDoesNotHoldTheGameForLong() throws Exception {
        UsbGear.pcSays("pc", "ready", 3);
        comesAlong(true);
        UsbGear.opensSlowly(game.usb.forwarding());
        long took = launch(() -> false, () -> { });
        assertEquals(UsbTable.Stand.ON_ITS_WAY, game.usbForwarding.stand(UsbGear.wheel("/dev/bus/usb/001/004")));
        assertTrue(took + " ms", took >= 4500 && took < 8000);
        assertTrue("a stopped launch waits no longer", launch(() -> true, () -> { }) < 1000);
    }

    @Test
    public void onlyAFreePictureGetsIt() {
        game.usb.start();
        game.streamMenu = new android.app.Dialog(game);
        wheel();
        idle(10_000);
        assertNull("the menu is open", question());
        game.streamMenu = null;
        idle(1000);
        assertNotNull(question());
        game.usb.giveWay();
        assertNull(question());
        idle(20_000);
        assertNull(question());
    }

    @Test
    public void aGameThatKeepsDevicesHereAsksNothing() {
        game.usb.start();
        game.prefConfig.usbAutoForwarding = false;
        wheel();
        idle(10_000);
        assertNull(question());
        game.prefConfig.usbAutoForwarding = true;
        PreferenceManager.getDefaultSharedPreferences(context).edit().putBoolean("checkbox_usb_ask", false).commit();
        UsbGear.plugIn(context, UsbGear.otherWheel("/dev/bus/usb/001/005"), false);
        idle(10_000);
        assertNull(question());
    }

    @Test
    public void aPcThatTakesNoneIsNotAskedAbout() {
        takesUsb = false;
        game.usb.start();
        wheel();
        idle(10_000);
        assertNull(question());
        assertFalse(game.usb.listed());
    }

    @Test
    public void theTouchControlsStepAsideAndComeBack() {
        List<Rect> before = new ArrayList<>(), beside = new ArrayList<>(), after = new ArrayList<>();
        game.modernController.collectVisibleBounds(before);
        asked();
        game.modernController.collectVisibleBounds(beside);
        assertTrue(before.size() + " " + beside.size(), beside.size() < before.size());
        assertFalse("the others keep working", beside.isEmpty());
        game.usb.giveWay();
        idle(0);
        game.modernController.collectVisibleBounds(after);
        assertEquals(before, after);
    }

    @Test
    public void aRemoteChoosesAndAControllerPlaysOn() {
        asked();
        assertFalse(press(KeyEvent.KEYCODE_BUTTON_A, InputDevice.SOURCE_GAMEPAD));
        assertFalse("OK belongs to the game until an answer is chosen", press(KeyEvent.KEYCODE_ENTER, InputDevice.SOURCE_KEYBOARD));
        assertFalse(press(KeyEvent.KEYCODE_W, InputDevice.SOURCE_KEYBOARD));
        assertNotNull(question());
        assertTrue(press(KeyEvent.KEYCODE_DPAD_RIGHT, InputDevice.SOURCE_KEYBOARD));
        assertTrue(press(KeyEvent.KEYCODE_DPAD_LEFT, InputDevice.SOURCE_KEYBOARD));
        assertTrue(press(KeyEvent.KEYCODE_ENTER, InputDevice.SOURCE_KEYBOARD));
        assertNull(question());
        assertTrue("the first arrow chooses yes, the second no", game.usb.forwarding().answers().keep(WHEEL));
    }

    @Test
    public void theRingLeavesAYesThatTakesNoMorePresses() {
        UsbQuestionPanel question = asked();
        assertTrue(press(KeyEvent.KEYCODE_DPAD_RIGHT, InputDevice.SOURCE_KEYBOARD));
        assertTrue(UsbCards.ring(question, true));
        assertTrue(press(KeyEvent.KEYCODE_ENTER, InputDevice.SOURCE_KEYBOARD));
        assertEquals(Stage.WORKING, question.stage());
        assertFalse(UsbCards.ring(question, true));
        assertTrue("it stands on the answer that still counts", UsbCards.ring(question, false));
    }

    @Test
    public void backClosesItWithNothingDecided() {
        asked();
        assertTrue(press(KeyEvent.KEYCODE_ESCAPE, InputDevice.SOURCE_KEYBOARD));
        assertNull(question());
        UsbAnswers answers = game.usb.forwarding().answers();
        assertFalse(answers.along(WHEEL) || answers.keep(WHEEL));
    }

    @Test
    public void aKeyHeldSinceBeforeAnswersNothing() {
        game.usb.start();
        wheel();
        idle(UsbTable.SETTLED_MS);
        assertNotNull(question());
        assertFalse("within the first half second", press(KeyEvent.KEYCODE_ESCAPE, InputDevice.SOURCE_KEYBOARD));
        UsbCards.press(question(), true);
        UsbCards.press(question(), false);
        assertEquals(Stage.ASK, question().stage());
        idle(UsbTable.CARD_STILL_MS);
        assertFalse(game.usb.key(key(KeyEvent.KEYCODE_ESCAPE, KeyEvent.ACTION_UP, InputDevice.SOURCE_KEYBOARD)));
        assertNotNull(question());
    }

    @Test
    public void yesStaysUntilTheDeviceIsThereOrSaysWhyNot() {
        UsbQuestionPanel question = asked();
        UsbCards.press(question, true);
        assertEquals(Stage.WORKING, question.stage());
        idle(UsbTable.CARD_IN_STREAM_MS + 1000);
        assertSame("Android's question may take its time", question, question());
        UsbGear.answered(context, "com.limelight.USB_FORWARDING_PERMISSION", UsbGear.wheel("/dev/bus/usb/001/004"), false);
        assertEquals(Stage.FAILED, question.stage());
        assertEquals(game.getString(R.string.usb_android_refused), UsbCards.text(question));
        idle(UsbTable.CARD_IN_STREAM_MS + 1);
        assertNull(question());
        assertFalse("Android's no is a no", game.usb.forwarding().answers().along(WHEEL));
        assertFalse(game.usb.forwarding().answers().keep(WHEEL));
    }

    @Test
    public void pulledOutItGoes() {
        asked();
        UsbGear.unplug(context, UsbGear.wheel("/dev/bus/usb/001/004"));
        assertNull(question());
        wheel();
        idle(UsbTable.SETTLED_MS);
        assertNotNull(question());
        game.usb.stop();
        assertNull(question());
    }

    @Test
    public void dualSenseWaitsWhileWheelPanelIsOpenAndRoutesThroughStreamDialog() {
        UsbControllerPrompts.resetForTests(context);
        game.streamConnection.launchCurtain.end();
        game.usbControllerPrompt.resume();
        asked();
        assertTrue(game.usb.isQuestionOpen());

        // Plug in a DualSense while the wheel/stick panel is open: must wait instead of stacking.
        UsbGear.plugIn(context, UsbPads.dualSense("/dev/bus/usb/001/005"), false);
        idle(UsbTable.SETTLED_MS + 1500);
        assertTrue(game.usb.isQuestionOpen());
        assertFalse("DualSense prompt must wait while wheel panel is open",
                game.usbControllerPrompt.isShowing());

        // Closing the wheel panel allows the DualSense prompt to open through showStreamDialog.
        assertTrue(press(KeyEvent.KEYCODE_ESCAPE, InputDevice.SOURCE_KEYBOARD));
        assertNull(question());
        assertFalse(game.usb.isQuestionOpen());
        idle(1200);
        assertTrue("DualSense prompt must open after wheel panel closes",
                game.usbControllerPrompt.isShowing());
        assertSame("DualSense prompt must own streamMenu via showStreamDialog",
                game.usbControllerPrompt.dialog(), game.streamMenu);

        // Control Center does not stack over it; a terminal failure dialog replaces it cleanly.
        game.showStreamMenu();
        assertFalse("Control Center must not stack over DualSense prompt",
                game.menuActions.streamMenuOpen());
        assertTrue(game.usbControllerPrompt.isShowing());

        game.streamRecovery.showStartupFailure("Connection refused", false, false);
        assertFalse("terminal failure dialog must replace DualSense prompt",
                game.usbControllerPrompt.isShowing());
        assertNotNull(game.streamMenu);
        assertTrue(game.streamMenu.isShowing());
    }
}
