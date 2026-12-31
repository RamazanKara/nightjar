package com.limelight.computers;

import android.app.Application;
import android.content.Context;
import android.hardware.usb.UsbDevice;
import android.preference.PreferenceManager;

import com.limelight.R;
import com.limelight.binding.usb.UsbAnswers;
import com.limelight.binding.usb.UsbGear;
import com.limelight.binding.usb.UsbTable;
import com.limelight.nativeapi.KnownCapabilities;
import com.limelight.nativeapi.NativeApiFixtures;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.ui.ToolbarIconTintTest;
import com.limelight.ui.UsbCards;
import com.limelight.ui.UsbQuestionCard.Stage;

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
import org.robolectric.shadows.ShadowToast;

import java.util.Collections;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;

/** Who is asked on the launcher's pages when something is plugged in, and what comes after "Use on PC". */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class UsbQuestionsTest {
    private static final String PERMISSION = "com.limelight.USB_QUESTION_PERMISSION", WHEEL = "046d:c24f";
    private final Context context = RuntimeEnvironment.getApplication();
    private final ComputerDetails pc = NativeApiFixtures.nativeHost("pc", "Living Room", true);
    private ActivityController<ToolbarIconTintTest.Screen> screen;
    private UsbQuestions questions;
    private int closed, changed;

    private final UsbQuestions.Page page = new UsbQuestions.Page() {
        private final ComputerManagerService.ComputerManagerBinder binder = new ComputerManagerService().new ComputerManagerBinder() {
            @Override public ComputerDetails getComputer(String uuid) { return "pc".equals(uuid) ? pc : null; }
        };
        @Override public ComputerManagerService.ComputerManagerBinder binder() { return binder; }
        @Override public String pc() { return null; }
    };

    @Before
    public void open() throws Exception {
        KnownCapabilities.clear();
        UsbQuestions.forget();
        UsbGear.takesUsb(context);
        UsbGear.pcSays("pc", "ready");
        screen = page();
        questions = UsbQuestions.on(screen.get(), page, () -> closed++);
    }

    private static ActivityController<ToolbarIconTintTest.Screen> page() {
        ActivityController<ToolbarIconTintTest.Screen> screen = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup();
        screen.windowFocusChanged(true);
        return screen;
    }

    @After
    public void leave() {
        screen.close();
        KnownCapabilities.clear();
        UsbAnswers.streamStarts(false, "pc");
        UsbAnswers.before(context, "pc");
        ShadowLooper.idleMainLooper();
    }

    private static void idle(long ms) {
        ShadowLooper.idleMainLooper(ms, TimeUnit.MILLISECONDS);
    }

    private UsbDevice wheel(boolean allowed) {
        UsbDevice wheel = UsbGear.wheel("/dev/bus/usb/001/004");
        UsbGear.plugIn(context, wheel, allowed);
        return wheel;
    }

    private UsbAnswers answers() {
        return UsbAnswers.before(context, "pc");
    }

    @Test
    public void aWheelIsAskedAboutOnceItHasSettled() {
        wheel(true);
        idle(UsbTable.SETTLED_MS - 1);
        assertFalse("some wheels come back as another model a second later", questions.isOpen());
        idle(2);
        assertTrue(questions.isOpen());
        assertEquals(Stage.ASK, questions.sheet().stage());
        assertEquals(context.getString(R.string.usb_ask_state, "Living Room"), UsbCards.state(questions.sheet()));

        UsbCards.press(questions.sheet(), true);
        assertTrue("a press that was on its way already", questions.isOpen());
        assertFalse(answers().along(WHEEL));

        UsbCards.answer(questions.sheet(), true);
        assertFalse(questions.isOpen());
        assertTrue(answers().along(WHEEL));
        assertEquals(context.getString(R.string.usb_will_come, "Logitech G29"), ShadowToast.getTextOfLatestToast());
        assertEquals(1, closed);
        // Plugged in anew it comes along without a word.
        UsbGear.unplug(context, UsbGear.wheel("/dev/bus/usb/001/004"));
        UsbGear.plugIn(context, UsbGear.wheel("/dev/bus/usb/001/005"), true);
        idle(5000);
        assertFalse(questions.isOpen());
    }

    @Test
    public void keepHereIsRememberedToo() {
        wheel(true);
        idle(UsbTable.SETTLED_MS);
        UsbCards.answer(questions.sheet(), false);
        assertFalse(questions.isOpen());
        assertTrue(answers().keep(WHEEL));
        UsbGear.unplug(context, UsbGear.wheel("/dev/bus/usb/001/004"));
        UsbGear.plugIn(context, UsbGear.wheel("/dev/bus/usb/001/006"), true);
        idle(5000);
        assertFalse(questions.isOpen());
    }

    @Test
    public void closedWithoutAnAnswerItComesBackWithTheNextPlugInOnly() {
        UsbDevice wheel = wheel(true);
        idle(UsbTable.SETTLED_MS);
        questions.sheet().dismiss();
        idle(5000);
        assertFalse(questions.isOpen());
        assertFalse(answers().along(WHEEL) || answers().keep(WHEEL));
        screen.pause().resume();
        idle(5000);
        assertFalse(questions.isOpen());
        UsbGear.unplug(context, wheel);
        wheel(true);
        idle(UsbTable.SETTLED_MS);
        assertTrue(questions.isOpen());
    }

    @Test
    public void aPageMadeAnewAsksAgainWhatWasOpen() {
        wheel(true);
        idle(UsbTable.SETTLED_MS);
        assertTrue(questions.isOpen());
        screen.close();
        screen = page();
        questions = UsbQuestions.on(screen.get(), page, () -> closed++);
        idle(UsbTable.SETTLED_MS);
        assertTrue(questions.isOpen());
    }

    @Test
    public void twoWheelsAreAskedAboutOneAfterTheOther() {
        wheel(true);
        UsbGear.plugIn(context, UsbGear.otherWheel("/dev/bus/usb/001/009"), true);
        idle(UsbTable.SETTLED_MS);
        UsbCards.answer(questions.sheet(), true);
        assertFalse(questions.isOpen());
        idle(1000);
        assertTrue(questions.isOpen());
        UsbCards.answer(questions.sheet(), false);
        assertTrue(answers().along(WHEEL));
        assertTrue(answers().keep("044f:b66e"));
    }

    @Test
    public void pulledOutItHasNothingLeftToAsk() {
        UsbDevice wheel = wheel(true);
        idle(UsbTable.SETTLED_MS);
        assertTrue(questions.isOpen());
        UsbGear.unplug(context, wheel);
        assertFalse(questions.isOpen());
        assertFalse(answers().along(WHEEL) || answers().keep(WHEEL));
    }

    @Test
    public void onlyPlayGearAPcThatTakesItAndTheSettingBringUpTheQuestion() throws Exception {
        UsbGear.plugIn(context, UsbGear.drive("/dev/bus/usb/001/010"), true);
        UsbGear.plugIn(context, UsbGear.keyboard("/dev/bus/usb/001/011"), true);
        idle(5000);
        assertFalse(questions.isOpen());

        PreferenceManager.getDefaultSharedPreferences(context).edit().putBoolean("checkbox_usb_ask", false).commit();
        wheel(true);
        idle(5000);
        assertFalse("Ask about USB devices is off", questions.isOpen());

        PreferenceManager.getDefaultSharedPreferences(context).edit().putBoolean("checkbox_usb_ask", true).commit();
        UsbGear.pcSays("pc", "off");
        idle(5000);
        assertFalse("the PC takes none", questions.isOpen());

        // What the PC says later counts from then on.
        UsbGear.pcSays("pc", "needs_setup");
        idle(5000);
        assertTrue(questions.isOpen());
    }

    @Test
    public void whatIsMissingIsSaidInTheSameCard() throws Exception {
        String[] pcSays = {"needs_setup", "needs_restart", "needs_administrator"};
        Stage[] then = {Stage.SET_UP, Stage.RESTART, Stage.ADMINISTRATOR};
        for (int i = 0; i < pcSays.length; i++) {
            UsbGear.pcSays("pc", pcSays[i]);
            context.getSharedPreferences("usb_forwarding", Context.MODE_PRIVATE).edit().clear().commit();
            UsbDevice wheel = wheel(true);
            idle(UsbTable.SETTLED_MS);
            UsbCards.answer(questions.sheet(), true);
            assertTrue(pcSays[i], questions.isOpen());
            assertEquals(then[i], questions.sheet().stage());
            questions.sheet().dismiss();
            assertFalse("nothing comes along that the PC cannot take yet", answers().along(WHEEL) || answers().once(WHEEL));
            UsbGear.unplug(context, wheel);
            idle(1000);
        }
    }

    @Test
    public void androidsPermissionComesAfterTheAnswer() {
        UsbDevice wheel = wheel(false);
        idle(UsbTable.SETTLED_MS);
        UsbCards.answer(questions.sheet(), true);
        assertEquals(Stage.WORKING, questions.sheet().stage());
        UsbGear.answered(context, PERMISSION, wheel, false);
        assertEquals(Stage.FAILED, questions.sheet().stage());
        assertEquals(context.getString(R.string.usb_android_refused), UsbCards.text(questions.sheet()));
        assertTrue(questions.isOpen());
        assertFalse("Android's no is a no", answers().along(WHEEL) || answers().once(WHEEL));
        UsbCards.answer(questions.sheet(), false);
        assertFalse(questions.isOpen());
        assertTrue(answers().keep(WHEEL));

        UsbGear.unplug(context, wheel);
        context.getSharedPreferences("usb_forwarding", Context.MODE_PRIVATE).edit().clear().commit();
        wheel = wheel(false);
        idle(UsbTable.SETTLED_MS);
        UsbCards.answer(questions.sheet(), true);
        UsbGear.answered(context, PERMISSION, wheel, true);
        assertTrue(answers().along(WHEEL));
    }

    /** "Automatic USB forwarding" is off: a yes is for the next stream, and nothing promises more. */
    @Test
    public void withoutAutomaticForwardingItIsAskedForOnce() {
        answers().bringAlong("044f:b66e", true, true);
        PreferenceManager.getDefaultSharedPreferences(context).edit().putBoolean("checkbox_usb_auto_forwarding", false).commit();
        wheel(true);
        idle(UsbTable.SETTLED_MS);
        String once = context.getString(R.string.usb_will_come_once, "Logitech G29");
        assertEquals(once, UsbCards.text(questions.sheet()));
        UsbCards.answer(questions.sheet(), true);
        assertEquals(once, ShadowToast.getTextOfLatestToast());
        assertFalse(answers().along(WHEEL));
        assertTrue(answers().once(WHEEL));
        assertFalse("the list does not say that it comes along by itself", answers().along("044f:b66e"));

        PreferenceManager.getDefaultSharedPreferences(context).edit().putBoolean("checkbox_usb_auto_forwarding", true).commit();
        assertTrue("it was only set aside", answers().along("044f:b66e"));
        assertFalse(answers().along(WHEEL));
    }

    @Test
    public void onItsOwnPageThePressIsTheYes() {
        UsbDevice drive = UsbGear.drive("/dev/bus/usb/001/012");
        UsbGear.plugIn(context, drive, false);
        UsbQuestions list = UsbQuestions.under(screen.get(), page, () -> changed++);
        UsbTable.Row row = UsbTable.rows(Collections.singletonList(drive), answers(), device -> UsbTable.Stand.HERE, false, "ready", false).get(0);
        list.use(row, pc);
        assertFalse("nothing is missing on the PC, so no card comes up", list.isOpen());
        UsbGear.answered(context, PERMISSION, drive, true);
        assertFalse(list.isOpen());
        assertEquals(context.getString(R.string.usb_will_come_once, "SanDisk Ultra"), ShadowToast.getTextOfLatestToast());
        assertTrue(answers().once("0781:5581"));
        assertFalse(answers().along("0781:5581"));
        assertTrue(changed > 0);
    }

    /** "Bring it along by itself" asks Android first, whatever the PC still needs, and a no leaves it off. */
    @Test
    public void theSwitchOnItsOwnPageCountsOnceAndroidSaysYes() throws Exception {
        UsbGear.pcSays("pc", "needs_setup");
        UsbDevice camera = UsbGear.device("/dev/bus/usb/001/013", "Webcam", 0x046d, 0x082d, new int[] {14, 1, 0});
        UsbGear.plugIn(context, camera, false);
        UsbQuestions list = UsbQuestions.under(screen.get(), page, () -> changed++);
        UsbTable.Row row = UsbTable.rows(Collections.singletonList(camera), answers(), device -> UsbTable.Stand.HERE, false, "needs_setup", false).get(0);
        list.bringAlong(row, pc);
        assertFalse(answers().along("046d:082d"));
        UsbGear.answered(context, PERMISSION, camera, false);
        assertEquals(Stage.FAILED, list.sheet().stage());
        assertFalse(answers().along("046d:082d"));
        idle(UsbTable.CARD_STILL_MS);
        UsbCards.answer(list.sheet(), true);
        UsbGear.answered(context, PERMISSION, camera, true);
        assertFalse(list.isOpen());
        assertTrue(answers().along("046d:082d"));
    }
}
