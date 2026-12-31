package com.limelight.ui;

import android.app.Application;
import android.content.Context;
import android.content.res.Configuration;

import com.limelight.binding.input.StreamHotkeys;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.util.Locale;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class)
public class StreamMenuHintTest {
    /** The real TV's virtual-search: keyboard, D-pad and the gamepad bit, no axes, and only a remote in the hand. */
    @Test
    public void aBuiltInDeviceWithNoAxesIsNoPad() {
        int search = android.view.InputDevice.SOURCE_KEYBOARD | android.view.InputDevice.SOURCE_DPAD | android.view.InputDevice.SOURCE_GAMEPAD;
        assertFalse(StreamMenuHint.isPad(search, 34, false));
        assertFalse(StreamMenuHint.isPad(android.view.InputDevice.SOURCE_KEYBOARD | android.view.InputDevice.SOURCE_DPAD, 34, true));
        assertTrue(StreamMenuHint.isPad(search | android.view.InputDevice.SOURCE_JOYSTICK, 34, false));
    }

    @Test
    public void anOutsidePadWithOnlyTheGamepadBitIsAPadFromApi29() {
        assertTrue(StreamMenuHint.isPad(android.view.InputDevice.SOURCE_GAMEPAD, 29, true));
        assertFalse("nothing says it is outside", StreamMenuHint.isPad(android.view.InputDevice.SOURCE_GAMEPAD, 28, true));
        assertTrue("axes are enough on any API", StreamMenuHint.isPad(android.view.InputDevice.SOURCE_JOYSTICK, 28, false));
    }

    /** A TCL TV's own Bluetooth remote: external, a joystick by its sources, without a stick. The hints began with a pad's letters. */
    @Test
    public void aRemoteThatClaimsToBeAJoystickIsNoPadWithoutAStick() {
        assertFalse(StreamMenuHint.isPad(device(false)));
        assertTrue("with a stick it is one", StreamMenuHint.isPad(device(true)));
    }

    private static android.view.InputDevice device(boolean stick) {
        int joystick = android.view.InputDevice.SOURCE_JOYSTICK;
        android.view.InputDevice device = org.robolectric.shadows.ShadowInputDevice.makeInputDeviceNamed("Consumer Control");
        ReflectionHelpers.setField(device, "mId", 7);
        ReflectionHelpers.setField(device, "mSources", android.view.InputDevice.SOURCE_KEYBOARD | android.view.InputDevice.SOURCE_DPAD | joystick);
        ReflectionHelpers.setField(device, "mIsExternal", true);
        ReflectionHelpers.setField(device, "mKeyboardType", android.view.InputDevice.KEYBOARD_TYPE_NON_ALPHABETIC);
        ReflectionHelpers.setField(device, "mMotionRanges", new java.util.ArrayList<android.view.InputDevice.MotionRange>());
        for (int axis : stick ? new int[] {android.view.MotionEvent.AXIS_X, android.view.MotionEvent.AXIS_Y} : new int[0]) {
            ReflectionHelpers.callInstanceMethod(device, "addMotionRange", ReflectionHelpers.ClassParameter.from(int.class, axis),
                    ReflectionHelpers.ClassParameter.from(int.class, joystick), ReflectionHelpers.ClassParameter.from(float.class, -1f),
                    ReflectionHelpers.ClassParameter.from(float.class, 1f), ReflectionHelpers.ClassParameter.from(float.class, 0f),
                    ReflectionHelpers.ClassParameter.from(float.class, 0f), ReflectionHelpers.ClassParameter.from(float.class, 0f));
        }
        return device;
    }

    private static Context context(Locale locale) {
        Context app = RuntimeEnvironment.getApplication();
        Configuration config = new Configuration(app.getResources().getConfiguration());
        config.setLocale(locale);
        return app.createConfigurationContext(config);
    }

    @Test
    public void theHintNamesOnlyTheInputsThisDeviceHas() {
        Context en = context(Locale.US);
        assertEquals("To open the Control Center, swipe back twice from the screen edge.",
                StreamMenuHint.text(en, StreamMenuHint.Back.GESTURE, false, null));
        assertEquals("To open the Control Center, swipe down from the top and tap Back.",
                StreamMenuHint.text(en, StreamMenuHint.Back.BUTTONS, false, null));
        assertEquals("To open the Control Center, swipe back twice from the screen edge or press Start + Select + LB + RB on the controller.",
                StreamMenuHint.text(en, StreamMenuHint.Back.GESTURE, true, null));
        // The controller's is the chosen "Buttons to show/hide the Control Center"; Unset and the quit combo's name none.
        assertEquals("To open the Control Center, swipe back twice from the screen edge or press Start + Select on the controller.",
                StreamMenuHint.text(en, StreamMenuHint.Back.GESTURE, StreamMenuHint.comboLabel(en, "start_select", "off"), null));
        assertEquals("LB + RB + X + Y", StreamMenuHint.comboLabel(en, "lb_rb_x_y", "off"));
        assertEquals(null, StreamMenuHint.comboLabel(en, "unset", "off"));
        assertEquals(null, StreamMenuHint.comboLabel(en, "lb_rb_a_b", "lb_rb_a_b"));
        assertEquals("Start + Select + LB + RB", StreamMenuHint.comboLabel(en, "something_older", "off"));
        // A TV remote, a controller and a keyboard.
        assertEquals("To open the Control Center, press Back, press Start + Select + LB + RB on the controller " +
                        "or press Ctrl + Alt + Shift + Tab.",
                StreamMenuHint.text(en, StreamMenuHint.Back.REMOTE, true, "Ctrl + Alt + Shift + Tab"));
    }

    /** The connecting screen and the first game name one way: the one in the hand, or Back. */
    @Test
    public void whatIsInTheHandIsTheOnlyWayNamed() {
        Context en = context(Locale.US);
        String combo = com.limelight.preferences.PreferenceConfiguration.DEFAULT_GAMEPAD_MENU_COMBO;
        org.robolectric.Shadows.shadowOf(RuntimeEnvironment.getApplication().getPackageManager())
                .setSystemFeature(android.content.pm.PackageManager.FEATURE_LEANBACK, true);
        String back = "For the menu or to leave, press Back.";
        String pad = "For the menu or to leave, press Start + Select + LB + RB on the controller.";
        assertEquals(pad, StreamMenuHint.inHand(en, InputSource.PAD, true, combo, "off"));
        assertEquals("nothing pressed yet, and a controller is there", pad, StreamMenuHint.inHand(en, null, true, combo, "off"));
        assertEquals("the remote started the game", back, StreamMenuHint.inHand(en, InputSource.REMOTE, true, combo, "off"));
        assertEquals("a finger did", back, StreamMenuHint.inHand(en, InputSource.NONE, true, combo, "off"));
        assertEquals("its combination is unset", back, StreamMenuHint.inHand(en, InputSource.PAD, true, "unset", "off"));
        android.content.SharedPreferences prefs =
                android.preference.PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication());
        prefs.edit().clear().commit();
        assertEquals("For the menu or to leave, press Ctrl + Alt + Shift + Tab.",
                StreamMenuHint.inHand(en, InputSource.KEYBOARD, false, combo, "off"));
        assertEquals("Für das Menü oder zum Verlassen drücke Zurück.",
                StreamMenuHint.inHand(context(Locale.GERMANY), InputSource.REMOTE, false, combo, "off"));
    }

    @Test
    public void germanReadsAsOneNaturalSentence() {
        assertEquals("Zum Öffnen des Kontrollzentrums wische zweimal vom Bildschirmrand nach innen oder drücke am Controller " +
                        "Start + Select + LB + RB.",
                StreamMenuHint.text(context(Locale.GERMANY), StreamMenuHint.Back.GESTURE, true, null));
    }

    /** The keyboard's way is the stream menu's hotkey as the user bound it, in the app's language; none while it is off. */
    @Test
    public void theKeyboardWayIsTheStreamMenusHotkeyAsBound() throws Exception {
        android.content.SharedPreferences prefs =
                android.preference.PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication());
        prefs.edit().clear().commit();
        Context en = context(Locale.US);
        assertEquals("Strg + Alt + Umschalt + Tab", StreamHotkeys.streamMenuLabel(context(Locale.GERMANY), prefs));
        StreamHotkeys.record(prefs, StreamHotkeys.STREAM_MENU, new String[] {"CTRL", "F2"});
        assertEquals("To open the Control Center, press Back or press Ctrl + F2.",
                StreamMenuHint.text(en, StreamMenuHint.Back.REMOTE, false, StreamHotkeys.streamMenuLabel(en, prefs)));
        StreamHotkeys.turnOff(prefs, StreamHotkeys.STREAM_MENU);
        assertNull(StreamHotkeys.streamMenuLabel(en, prefs));
        assertEquals("To open the Control Center, press Back.",
                StreamMenuHint.text(en, StreamMenuHint.Back.REMOTE, false, StreamHotkeys.streamMenuLabel(en, prefs)));
    }

    @Test
    @Config(sdk = 28, qualifiers = "television")
    public void onlyTheFirstPieTvStreamSuggestsGameMode() {
        Context app = RuntimeEnvironment.getApplication();
        assertTrue(StreamMenuHint.manualGameMode(app));
        StreamMenuHint.suggestGameMode(app, new StreamMessages(app));
        StreamMenuHint.suggestGameMode(app, new StreamMessages(app));
        assertEquals(1, org.robolectric.shadows.ShadowToast.shownToastCount());
        assertFalse(StreamMenuHint.seen(app));
    }

    @Test
    @Config(sdk = 28, qualifiers = "normal")
    public void piePhonesGetNoTvHint() {
        assertFalse(StreamMenuHint.manualGameMode(RuntimeEnvironment.getApplication()));
    }

    @Test
    @Config(sdk = 29, qualifiers = "television")
    public void newerTvsKeepAutomaticGameMode() {
        assertFalse(StreamMenuHint.manualGameMode(RuntimeEnvironment.getApplication()));
    }

    @Test
    public void theSeenFlagIsStoredOnce() {
        Context app = RuntimeEnvironment.getApplication();
        assertFalse(StreamMenuHint.seen(app));
        StreamMenuHint.markSeen(app);
        assertTrue(StreamMenuHint.seen(app));
        assertTrue(app.getSharedPreferences("FirstRun", Context.MODE_PRIVATE).getBoolean("stream_menu_hint_seen", false));
    }

    @Test
    public void tvAndLeanbackReturnRemoteEvenWhenTouchscreenIsReported() {
        Context app = RuntimeEnvironment.getApplication();
        org.robolectric.Shadows.shadowOf(app.getPackageManager())
                .setSystemFeature(android.content.pm.PackageManager.FEATURE_TOUCHSCREEN, true);
        org.robolectric.Shadows.shadowOf(app.getPackageManager())
                .setSystemFeature(android.content.pm.PackageManager.FEATURE_LEANBACK, false);

        Configuration tvMode = new Configuration(app.getResources().getConfiguration());
        tvMode.uiMode = (tvMode.uiMode & ~Configuration.UI_MODE_TYPE_MASK) | Configuration.UI_MODE_TYPE_TELEVISION;
        assertEquals(StreamMenuHint.Back.REMOTE, StreamMenuHint.back(app.createConfigurationContext(tvMode)));

        Configuration normalMode = new Configuration(app.getResources().getConfiguration());
        normalMode.uiMode = (normalMode.uiMode & ~Configuration.UI_MODE_TYPE_MASK) | Configuration.UI_MODE_TYPE_NORMAL;
        org.robolectric.Shadows.shadowOf(app.getPackageManager())
                .setSystemFeature(android.content.pm.PackageManager.FEATURE_LEANBACK, true);
        assertEquals(StreamMenuHint.Back.REMOTE, StreamMenuHint.back(app.createConfigurationContext(normalMode)));

        org.robolectric.Shadows.shadowOf(app.getPackageManager())
                .setSystemFeature(android.content.pm.PackageManager.FEATURE_LEANBACK, false);
        assertEquals(StreamMenuHint.Back.BUTTONS, StreamMenuHint.back(app.createConfigurationContext(normalMode)));
    }

    @Test
    public void placingDropsHintClearOfTopCenterTouchControlsAndOverlay() {
        android.app.Activity activity = org.robolectric.Robolectric.buildActivity(android.app.Activity.class).setup().get();
        android.widget.FrameLayout parent = new android.widget.FrameLayout(activity);
        android.widget.TextView overlay = new android.widget.TextView(activity);
        android.widget.FrameLayout.LayoutParams overlayLp = new android.widget.FrameLayout.LayoutParams(
                584, 52, android.view.Gravity.TOP | android.view.Gravity.END);
        overlayLp.topMargin = 16;
        overlayLp.setMarginEnd(16);
        parent.addView(overlay, overlayLp);

        android.widget.TextView hint = new android.widget.TextView(activity);
        android.widget.FrameLayout.LayoutParams hintLp = new android.widget.FrameLayout.LayoutParams(
                904, 78, android.view.Gravity.TOP | android.view.Gravity.CENTER_HORIZONTAL);
        hintLp.topMargin = 16;
        parent.addView(hint, hintLp);
        activity.setContentView(parent);
        parent.measure(android.view.View.MeasureSpec.makeMeasureSpec(1704, android.view.View.MeasureSpec.EXACTLY),
                android.view.View.MeasureSpec.makeMeasureSpec(786, android.view.View.MeasureSpec.EXACTLY));
        parent.layout(0, 0, 1704, 786);

        java.util.List<android.graphics.Rect> obstacles = java.util.Arrays.asList(
                new android.graphics.Rect(670, 28, 766, 124),
                new android.graphics.Rect(804, 28, 900, 124),
                new android.graphics.Rect(938, 28, 1034, 124));
        StreamMenuHint.place(hint, overlay, out -> out.addAll(obstacles));
        int top = ((android.widget.FrameLayout.LayoutParams) hint.getLayoutParams()).topMargin;
        android.graphics.Rect hintRect = new android.graphics.Rect(hint.getLeft(), top, hint.getRight(), top + hint.getHeight());
        assertTrue("Hint top " + top + " must clear Select/Home/Start bottom (124)", top > 124);
        for (android.graphics.Rect obstacle : obstacles) {
            assertFalse("Hint " + hintRect + " overlaps " + obstacle, android.graphics.Rect.intersects(hintRect, obstacle));
        }
    }
}
