package com.limelight.ui;

import android.app.Activity;
import android.app.Application;
import android.os.SystemClock;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;

import androidx.core.view.ViewCompat;

import com.google.android.material.button.MaterialButton;
import com.limelight.R;
import com.limelight.nvstream.http.NvApp;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

import static com.limelight.ui.ControlCenterTest.*;
import static com.limelight.ui.StreamMenu.Item.*;
import static com.limelight.ui.StreamMenuTestSupport.*;
import static org.junit.Assert.*;

/**
 * Steering the Control Center. The triggers step through the modules that have something and stop at both ends, one
 * step a pull however the pad says it, while Y, X, LB and RB stay the user's own buttons; Guide and the menu chord close
 * it; a remote reaches the rail, steps along it and enters the page with its arrows and OK alone; it opens again on the
 * module and card it was left on, never on a way out; and on an upright phone the sheet follows a finger down, takes
 * what its page cannot scroll, and a swipe across the page steps.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, qualifiers = ControlCenterTest.HANDHELD)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class ControlCenterNavigationTest {
    @Test
    public void theFirstPageIsOneRowOfFourToTenActionsPlusMoreOnEveryKindOfStream() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            activity.setTheme(R.style.StreamTheme);
            for (NvApp.Role role : NvApp.Role.values()) {
                for (String fixture : List.of("rubylight-serverinfo.xml", "sunshine-serverinfo.xml",
                        "butterpollo-viewer-serverinfo.xml")) {
                    StreamMenu.Options state = options(fixture, role);
                    List<StreamMenu.Item> chosen = new ArrayList<>();
                    StreamMenu menu = new StreamMenu(activity, () -> state, chosen::add);
                    menu.show();
                    String what = role + " on " + fixture;
                    assertNull(what + ": the modules are not made yet", menu.sheet().railView());
                    assertSame(what + ": the focus starts on Return", menu.row(CLOSE), menu.sheet().page().firstAction());
                    List<View> row = new ArrayList<>(menu.sheet().line().startTiles());
                    row.add(menu.sheet().line().middle());
                    row.addAll(menu.sheet().line().endTiles());
                    // More is excluded, Return to stream is included.
                    int actions = row.size() - 1;
                    assertTrue(what + " has " + actions, actions >= 4 && actions <= 10);
                    // The ways out are the last of the row, and More is right before them.
                    int exits = role == NvApp.Role.STREAM && menu.row(QUIT_GAME) != null ? 2 : 1;
                    assertSame(what, menu.row(DISCONNECT), row.get(row.size() - exits));
                    assertSame(what, menu.row(MORE), row.get(row.size() - exits - 1));
                    assertEquals("Leave", menu.row(DISCONNECT).getText().toString());
                    assertNull(menu.row(SUSPEND_GAME));
                    assertNull(menu.row(RESUME_GAME));
                    menu.row(MORE).performClick();
                    assertEquals(View.VISIBLE, menu.sheet().railView().getVisibility());
                    menu.back();
                    assertNotNull(menu.row(MORE));
                    menu.back();
                    assertFalse(menu.sheet().isShowing());
                    assertTrue(chosen.isEmpty());
                }
            }
        }
    }

    @Test @Config(qualifiers = "w852dp-h393dp-land-xxhdpi")
    public void compactDockKeepsTheNetworkDelayOnScreenWithControllerHints() throws Exception {
        assertCompactHeader("Network");
    }

    @Test @Config(qualifiers = "de-w852dp-h393dp-land-xxhdpi")
    public void compactDockKeepsTheLocalizedNetworkDelayOnScreen() throws Exception {
        assertCompactHeader("Netzwerk");
    }

    private static void assertCompactHeader(String network) throws Exception {
        StreamMenu.gamepadForTest = true;
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            activity.setTheme(R.style.StreamTheme);
            StreamMenu.Options state = everything(NvApp.Role.STREAM);
            state.streamWidth = 2560;
            state.streamHeight = 1440;
            state.streamFps = 144;
            state.videoFormat = 0x0200;
            state.hdr = true;
            state.connection = new com.limelight.console.ConnectionInfo("Gaming PC", 0x0200, 2560, 1440, 144, 40000, null, 84);
            StreamMenu menu = new StreamMenu(activity, () -> state, item -> { });
            menu.show();
            layOut(activity, menu);
            ControlCenterDock dock = menu.sheet();
            String facts = network + " 84 ms · 2560 × 1440 · 144 fps";
            // The row's own line has the figures alone, whole, and a screen reader hears all of them.
            assertFalse(dock.hint(true).isShown());
            MaterialButton pill = menu.row(OVERLAY_PAGE);
            assertTrue(pill.isShown());
            assertTrue(pill.getText().toString(), pill.getText().toString().contains("144 fps") && pill.getText().toString().contains("84 ms"));
            for (int line = 0; line < pill.getLayout().getLineCount(); line++) assertEquals(0, pill.getLayout().getEllipsisCount(line));
            assertTrue(String.valueOf(pill.getContentDescription()), pill.getContentDescription().toString().contains(facts + " · HEVC HDR"));
            for (boolean page : new boolean[] {false, true}) {
                if (page) dock.railEntry(menu.module()).performClick();
                else menu.row(MORE).performClick();
                layOut(activity, menu);
                assertEquals("a page is stepped on from", page, dock.hint(true).isShown());
                assertTrue(dock.subtitle().isShown());
                assertEquals(facts + " · HEVC HDR", dock.subtitle().getText().toString());
                android.text.Layout line = dock.subtitle().getLayout();
                // Beside Return's own button the grid's title is narrower, and has a second line instead.
                int last = line.getLineCount() - 1;
                assertTrue(last <= (page ? 0 : 1));
                int end = line.getEllipsisCount(last) == 0 ? line.getLineVisibleEnd(last) : line.getLineStart(last) + line.getEllipsisStart(last);
                assertTrue("Visible on " + (page ? "a page" : "More") + ": " + line.getText().subSequence(0, end),
                        end >= facts.length());
            }
            menu.sheet().dismiss();
        }
    }

    @Test
    public void qualityAndMoreReturnFocusToTheirOwnShortcut() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            activity.setTheme(R.style.StreamTheme);
            StreamMenu.Options state = everything(NvApp.Role.STREAM);
            state.rateChange = true;
            state.quickSuspendOffered = true;
            state.gates = java.util.Collections.singleton("quick_suspend");
            List<StreamMenu.Item> chosen = new ArrayList<>();
            StreamMenu menu = new StreamMenu(activity, () -> state, chosen::add);
            menu.show();
            settle();
            byKeys(menu.sheet().panel());
            layOut(activity, menu);
            assertEquals("Pause", menu.row(SUSPEND_GAME).getText().toString());
            state.quickSuspendPaused = true;
            menu.refresh();
            assertNull(menu.row(SUSPEND_GAME));
            assertNotNull(menu.row(RESUME_GAME));
            assertNull(menu.row(BITRATE));
            menu.row(RATE_CHANGE).performClick();
            settle();
            assertEquals(ControlCenterModel.PICTURE, menu.module());
            // The row is the one slider now, and Back returns to the tile it was opened from.
            assertSame(menu.track().slider, menu.bitrateSlider());
            assertSame(menu.sheet().line().middle(), menu.track());
            assertSame(menu.bitrateSlider(), menu.sheet().getCurrentFocus());
            menu.back();
            assertSame(menu.row(RATE_CHANGE), menu.sheet().getCurrentFocus());
            // A wheel shortcut opens the page, where the exact value stands over the slider in one tile.
            menu.openQuality(RATE_CHANGE);
            settle();
            assertEquals(ControlCenterModel.PICTURE, menu.module());
            assertNull(menu.track());
            assertSame(menu.bitrateSlider(), menu.sheet().getCurrentFocus());
            assertSame(menu.row(RATE_CHANGE).getParent().getParent(), menu.bitrateSlider().getParent().getParent());
            menu.back();
            assertSame(menu.row(RATE_CHANGE), menu.sheet().getCurrentFocus());
            menu.row(MORE).performClick();
            menu.back();
            assertSame(menu.row(MORE), menu.sheet().getCurrentFocus());
            assertTrue(chosen.isEmpty());
            menu.sheet().dismiss();
        }
    }

    @Before
    public void aDeviceThatDoesNotBlur() {
        quietDevice();
    }

    @After
    public void forget() {
        forgetDevice();
    }

    /** A split screen of Hades and Celeste, with {@code shown} in the Control Center. */
    static StreamMenu.Split split(int shown, java.util.function.Consumer<String> showOther) {
        StreamMenu.Split split = new StreamMenu.Split();
        split.names[0] = "Left · Hades";
        split.names[1] = "Right · Celeste";
        split.shown = shown;
        split.showOther = showOther;
        split.share = 60;
        split.shareText = share -> "Left " + share + "% · Right " + (100 - share) + "%";
        split.shareChange = share -> { };
        return split;
    }

    /** The half of a sideways phone a split screen's side has, its Control Center on the window over both. */
    public static class Half extends Activity implements StreamWindow {
        android.view.Window over;

        @Override public boolean usesFullDisplayForVideo() { return true; }
        @Override public boolean isWindowedStream() { return false; }
        @Override public android.view.Window dialogWindow() { return over; }
    }

    /**
     * Over a split screen the Control Center is where it is over one stream: a dock on a sideways phone, although each side
     * is an upright half, which a sheet from the bottom would fit; and the side switch stands on the row, which has no title, and
     * under a module's.
     */
    @Test
    @Config(qualifiers = "w320dp-h360dp-port-xxhdpi")
    public void overASplitScreenItIsShapedAsOverOneStream() throws Exception {
        StreamMenu.gamepadForTest = true;
        try (var controller = Robolectric.buildActivity(Half.class).setup().visible();
             var both = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Half half = controller.get();
            StreamMenu.Options state = everything(NvApp.Role.STREAM);
            StreamMenu upright = open(half, state, new ArrayList<>(), null);
            assertEquals("the half alone", ControlCenterModel.SHEET, upright.sheet().placement());
            upright.sheet().dismiss();

            half.over = both.get().getWindow();
            float density = half.getResources().getDisplayMetrics().density;
            half.over.getDecorView().layout(0, 0, Math.round(640 * density), Math.round(360 * density));
            state.split = split(1, tab -> { });
            StreamMenu menu = open(half, state, new ArrayList<>(), null);
            ControlCenterDock dock = menu.sheet();
            assertEquals(ControlCenterModel.DOCK, dock.placement());
            ViewGroup column = (ViewGroup) dock.side(0).getParent().getParent();
            assertSame(dock.panel(), column);
            assertSame("the title says which module it is", title(dock), column.getChildAt(0));
            assertEquals(View.VISIBLE, title(dock).getVisibility());
            assertSame("the sides under it", dock.side(0).getParent(), column.getChildAt(1));
            assertEquals(View.VISIBLE, ((View) dock.side(0).getParent()).getVisibility());

            menu.back();
            assertEquals(View.VISIBLE, ((View) dock.side(0).getParent()).getVisibility());
            menu.back();
            assertEquals("Hades and Celeste are named in the switch", View.GONE, title(dock).getVisibility());
            assertSame("over the row", dock.line().pill.notes, dock.side(0).getParent().getParent());
            assertEquals(View.VISIBLE, ((View) dock.side(0).getParent()).getVisibility());
        }
    }

    // The title's row, at the top of the panel's column.
    private static View title(ControlCenterDock dock) {
        View at = dock.subtitle();
        while (at.getParent() != dock.panel()) at = (View) at.getParent();
        return at;
    }

    /** One Control Center for both sides: it names them, and the left stick's click, F6 or the other's pill shows that one. */
    @Test
    public void aSplitScreensControlCenterSwitchesSidesOnTheModuleItIsOn() throws Exception {
        StreamMenu.gamepadForTest = true;
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            List<String> asked = new ArrayList<>();
            StreamMenu.Options state = everything(NvApp.Role.STREAM);
            state.splitScreenOffered = true;
            state.split = split(0, asked::add);
            StreamMenu menu = open(activity, state, new ArrayList<>(), null);
            ControlCenterDock dock = menu.sheet();
            assertEquals("Left · Hades", dock.side(0).getText().toString());
            assertTrue(dock.side(0).isSelected());
            assertFalse(dock.side(1).isSelected());
            dock.side(0).performClick();
            assertTrue("it shows this side already", asked.isEmpty());
            dock.side(1).performClick();
            menu.select(ControlCenterModel.AUDIO);
            press(menu, KeyEvent.KEYCODE_BUTTON_THUMBL);
            press(menu, KeyEvent.KEYCODE_F6);
            assertEquals(Arrays.asList(ControlCenterModel.QUICK, ControlCenterModel.AUDIO, ControlCenterModel.AUDIO), asked);
        }
    }

    /** Split screen is a module of its own, the last the triggers step to, with the choices themselves on a split side. */
    @Test
    public void splitScreenIsAModuleOfItsOwn() throws Exception {
        StreamMenu.gamepadForTest = true;
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            List<StreamMenu.Item> chosen = new ArrayList<>();
            StreamMenu.Options state = everything(NvApp.Role.STREAM);
            state.splitScreenOffered = true;
            StreamMenu menu = open(activity, state, chosen, null);
            assertNull("a stream alone has no sides", menu.sheet().side(0));
            for (int i = 1; i < menu.modules().size(); i++) press(menu, KeyEvent.KEYCODE_BUTTON_R2);
            assertEquals(ControlCenterModel.SPLIT, menu.module());
            assertNotNull("a stream alone adds a second PC here", menu.row(SPLIT_SCREEN));
            menu.sheet().dismiss();

            state.split = split(0, tab -> { });
            StreamMenu side = open(activity, state, chosen, null);
            side.select(ControlCenterModel.SPLIT);
            assertNull(side.row(SPLIT_SCREEN));
            assertNull("a device that cannot cut the screen again", side.row(SPLIT_LAYOUT));
            side.sheet().dismiss();
            state.split.layoutLabel = R.string.split_screen_to_top_bottom;
            side = open(activity, state, chosen, null);
            side.select(ControlCenterModel.SPLIT);
            assertEquals("Switch to top and bottom", side.row(SPLIT_LAYOUT).getText().toString());
            layOut(activity, side);
            byKeys(side.sheet().panel());
            View share = side.row(SPLIT_SELECTOR).focusSearch(View.FOCUS_DOWN);
            assertTrue(String.valueOf(share), share instanceof StepSlider);
            assertSame("not on what ends the side", side.row(SPLIT_LAYOUT), share.focusSearch(View.FOCUS_DOWN));
            side.row(SPLIT_SELECTOR).performClick();
            side.row(SPLIT_LAYOUT).performClick();
            ArrayList<View> leaves = new ArrayList<>();
            side.sheet().panel().findViewsWithText(leaves, "Leave", View.FIND_VIEWS_WITH_TEXT);
            assertEquals("only the shared footer may leave the side", List.of(side.row(DISCONNECT)), leaves);
            side.row(DISCONNECT).performClick();
            assertEquals(Arrays.asList(SPLIT_SELECTOR, SPLIT_LAYOUT, DISCONNECT), chosen);
        }
    }

    @Test
    public void triggersStepThroughTheModulesAndBumpersRunShortcuts() throws Exception {
        StreamMenu.gamepadForTest = true;
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            List<StreamMenu.Item> chosen = new ArrayList<>();
            StreamMenu menu = open(activity, everything(NvApp.Role.STREAM), chosen, null);
            ControlCenterDock dock = menu.sheet();
            List<String> tabs = menu.modules();
            assertEquals(ControlCenterTest.allButClips(), tabs);
            assertEquals("the rail is the model's modules", menu.dock().modules(), tabs);
            assertEquals(ControlCenterModel.QUICK, menu.module());
            // The header shows LT / RT hints, dimmed at the ends.
            assertEquals(View.VISIBLE, dock.hint(false).getVisibility());
            assertEquals(View.VISIBLE, dock.hint(true).getVisibility());
            assertEquals("LT", dock.hint(false).getText().toString());
            assertEquals("RT", dock.hint(true).getText().toString());
            assertTrue("nothing before Quick", dock.hint(false).getAlpha() < 1f);
            assertEquals(1f, dock.hint(true).getAlpha(), 0f);

            // LT / RT step through all of them and stop at both ends.
            press(menu, KeyEvent.KEYCODE_BUTTON_L2);
            assertEquals("it stops at the first", ControlCenterModel.QUICK, menu.module());
            for (int at = 1; at < tabs.size(); at++) {
                press(menu, KeyEvent.KEYCODE_BUTTON_R2);
                assertEquals(tabs.get(at), menu.module());
                assertEquals("as the policy steps", menu.dock().step(tabs.get(at - 1), true), menu.module());
                assertEquals("the title says so", activity.getString(ControlCenterCards.label(tabs.get(at))), dock.heading().toString());
                assertFalse(tabs.get(at) + " has something to choose", menu.entries().isEmpty());
            }
            press(menu, KeyEvent.KEYCODE_BUTTON_R2);
            assertEquals("it stops at the last", ControlCenterModel.POWER, menu.module());
            assertTrue("nothing after Power", dock.hint(true).getAlpha() < 1f);
            assertEquals(1f, dock.hint(false).getAlpha(), 0f);

            menu.select(ControlCenterModel.PC);
            // A held trigger steps once (repeats and analog axis beside digital key step nothing).
            dock.dispatchGenericMotionEvent(triggers(0f, 0f));
            long now = SystemClock.uptimeMillis();
            dock.dispatchKeyEvent(new KeyEvent(now, now, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_L2, 0));
            dock.dispatchKeyEvent(new KeyEvent(now, now + 400, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_L2, 1));
            dock.dispatchKeyEvent(new KeyEvent(now, now + 450, KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BUTTON_L2, 2));
            assertEquals(ControlCenterModel.AUDIO, menu.module());
            dock.dispatchGenericMotionEvent(triggers(1f, 0f));
            assertEquals(ControlCenterModel.AUDIO, menu.module());
            dock.dispatchKeyEvent(new KeyEvent(now, now + 500, KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BUTTON_L2, 0));
            dock.dispatchGenericMotionEvent(triggers(0f, 0f));
            dock.dispatchGenericMotionEvent(triggers(1f, 0f));
            assertEquals(ControlCenterModel.PICTURE, menu.module());
            dock.dispatchGenericMotionEvent(triggers(1f, 0f));
            assertEquals("held, it steps once", ControlCenterModel.PICTURE, menu.module());
            dock.dispatchGenericMotionEvent(triggers(0f, 0f));
            dock.dispatchGenericMotionEvent(triggers(0f, 1f));
            assertEquals(ControlCenterModel.AUDIO, menu.module());
            dock.dispatchGenericMotionEvent(triggers(0f, 0f));
            assertTrue("a step chooses nothing", chosen.isEmpty());

            // Y, RB and LB stay the user's card hotkeys and jump to their tab (issue #245).
            press(menu, KeyEvent.KEYCODE_BUTTON_R1);
            assertEquals(Arrays.asList(OVERLAY), chosen);
            assertEquals(ControlCenterModel.QUICK, menu.module());
            chosen.clear();
            press(menu, KeyEvent.KEYCODE_BUTTON_Y);
            assertEquals(Arrays.asList(KEYBOARD), chosen);
            assertEquals(ControlCenterModel.QUICK, menu.module());

            // Guide: the release of the hold that opened it closes nothing; a press of its own does.
            dock.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_BUTTON_MODE));
            assertTrue(dock.isShowing());
            press(menu, KeyEvent.KEYCODE_BUTTON_MODE);
            settle();
            assertFalse(dock.isShowing());
        }
    }

    /** A joystick's move with the two triggers at these values. */
    private static MotionEvent triggers(float left, float right) {
        MotionEvent.PointerProperties[] pointer = {new MotionEvent.PointerProperties()};
        pointer[0].id = 0;
        MotionEvent.PointerCoords[] axes = {new MotionEvent.PointerCoords()};
        axes[0].setAxisValue(MotionEvent.AXIS_LTRIGGER, left);
        axes[0].setAxisValue(MotionEvent.AXIS_RTRIGGER, right);
        long now = SystemClock.uptimeMillis();
        return MotionEvent.obtain(now, now, MotionEvent.ACTION_MOVE, 1, pointer, axes, 0, 0, 1f, 1f, 0, 0,
                InputDevice.SOURCE_JOYSTICK, 0);
    }

    @Test
    public void aTriggerHeldWhileItOpensStepsNothingAndTheMenuChordClosesIt() throws Exception {
        StreamMenu.gamepadForTest = true;
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            List<StreamMenu.Item> chosen = new ArrayList<>();
            StreamMenu menu = open(activity, everything(NvApp.Role.STREAM), chosen, null);
            ControlCenterDock dock = menu.sheet();
            dock.dispatchGenericMotionEvent(triggers(0f, 1f));
            assertEquals("the first reading only says where the trigger is", ControlCenterModel.QUICK, menu.module());
            dock.dispatchGenericMotionEvent(triggers(0f, 0f));
            dock.dispatchGenericMotionEvent(triggers(0f, 1f));
            assertEquals(ControlCenterModel.PICTURE, menu.module());

            // The chord that opens the menu closes it once every button of it is let go; its LB and RB run no card.
            int[] chord = {KeyEvent.KEYCODE_BUTTON_START, KeyEvent.KEYCODE_BUTTON_SELECT, KeyEvent.KEYCODE_BUTTON_L1,
                    KeyEvent.KEYCODE_BUTTON_R1};
            for (int key : chord) dock.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, key));
            assertTrue(dock.isShowing());
            assertEquals(StreamMenu.Page.MAIN, menu.page());
            for (int i = 0; i < chord.length - 1; i++) dock.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, chord[i]));
            assertTrue("until the last of them is up", dock.isShowing());
            dock.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, chord[chord.length - 1]));
            assertFalse(dock.isShowing());
            assertTrue(chosen.isEmpty());
        }
    }

    @Test
    public void aModuleWithNothingIsLeftOutOfTheGridAndSteppedOver() throws Exception {
        StreamMenu.gamepadForTest = true;
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            // Without mic or host audio, Audio is left out and Picture steps straight to the next module.
            StreamMenu menu = open(activity, options("rubylight-serverinfo.xml", NvApp.Role.STREAM), new ArrayList<>(), null);
            List<String> tabs = menu.modules();
            assertEquals(Arrays.asList(ControlCenterModel.QUICK, ControlCenterModel.PICTURE, ControlCenterModel.PC,
                    ControlCenterModel.CONTROLLER, ControlCenterModel.POWER), tabs);
            assertFalse(tabs.contains(ControlCenterModel.AUDIO));
            assertNull(menu.sheet().railEntry(ControlCenterModel.AUDIO));
            assertEquals(tabs.size(), ((ViewGroup) menu.sheet().railEntry(tabs.get(0)).getParent()).getChildCount());
            menu.select(ControlCenterModel.AUDIO);
            assertEquals("a tab not shown cannot be chosen", ControlCenterModel.QUICK, menu.module());
            for (int at = 1; at < tabs.size(); at++) {
                press(menu, KeyEvent.KEYCODE_BUTTON_R2);
                assertEquals(tabs.get(at), menu.module());
                assertFalse(tabs.get(at) + " has something", menu.entries().isEmpty());
            }
            assertEquals(ControlCenterModel.POWER, menu.module());
            menu.sheet().dismiss();

            // A viewer who cannot type has nothing on Quick: the rail starts at the first module that has something.
            StreamMenu viewer = open(activity, options("butterpollo-viewer-serverinfo.xml", NvApp.Role.INPUT_ONLY),
                    new ArrayList<>(), null);
            List<String> shown = viewer.modules();
            assertFalse(shown.toString(), shown.isEmpty() || shown.contains(ControlCenterModel.QUICK));
            assertEquals(shown.get(0), viewer.module());
            assertFalse(viewer.entries().isEmpty());
            press(viewer, KeyEvent.KEYCODE_BUTTON_L2);
            assertEquals("back from the first shown module stays", shown.get(0), viewer.module());
            for (int at = 1; at < shown.size(); at++) {
                press(viewer, KeyEvent.KEYCODE_BUTTON_R2);
                assertEquals(shown.get(at), viewer.module());
            }
            press(viewer, KeyEvent.KEYCODE_BUTTON_R2);
            assertEquals(shown.get(shown.size() - 1), viewer.module());
            viewer.sheet().dismiss();
        }
    }

    @Test @Config(qualifiers = TELEVISION)
    public void aRemoteReachesTheModulesMovesAmongThemAndEntersThePage() throws Exception {
        StreamMenu.gamepadForTest = false;
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            List<StreamMenu.Item> chosen = new ArrayList<>();
            StreamMenu menu = open(activity, everything(NvApp.Role.STREAM), chosen, null);
            ControlCenterDock dock = menu.sheet();
            byKeys(dock.panel());
            layOut(activity, menu);
            List<String> modules = menu.modules();
            assertEquals("a remote has no triggers to show", View.GONE, dock.hint(true).getVisibility());
            assertEquals(View.GONE, dock.hint(false).getVisibility());
            dock.focusFirstAction();
            View card = dock.getCurrentFocus();
            assertSame(menu.grid().getChildAt(0), card);
            View arrow = dock.panel().findViewById(R.id.action_sheet_back);
            assertSame("Up from the top row reaches the way back to the modules", arrow, card.focusSearch(View.FOCUS_UP));
            assertTrue(arrow.requestFocus());
            press(menu, KeyEvent.KEYCODE_DPAD_CENTER);
            layOut(activity, menu);
            assertEquals("on the module it came from", modules.get(0), dock.focusedModule());

            // Among the modules the arrows move the focus alone, three to a row, and hold at the first.
            assertNull("nothing before the first", within(dock, dock.getCurrentFocus().focusSearch(View.FOCUS_LEFT)));
            assertSame(dock.railEntry(modules.get(1)), dock.getCurrentFocus().focusSearch(View.FOCUS_RIGHT));
            assertTrue(dock.railEntry(modules.get(1)).requestFocus());
            assertSame(dock.railEntry(modules.get(2)), dock.getCurrentFocus().focusSearch(View.FOCUS_RIGHT));
            assertSame(dock.railEntry(modules.get(4)), dock.getCurrentFocus().focusSearch(View.FOCUS_DOWN));
            assertSame(dock.railEntry(modules.get(0)), dock.getCurrentFocus().focusSearch(View.FOCUS_LEFT));
            for (String module : modules) assertTrue("every module is a stop for the D-pad", dock.railEntry(module).isFocusable());
            assertEquals("and opens nothing", modules.get(0), menu.module());
            // OK enters the module's page on its first card or row, and Back is on that module again.
            press(menu, KeyEvent.KEYCODE_DPAD_CENTER);
            layOut(activity, menu);
            assertEquals(modules.get(1), menu.module());
            assertNull(dock.focusedModule());
            assertNotNull(dock.page().firstAction());
            assertSame(dock.page().firstAction(), dock.getCurrentFocus());
            dock.onBackPressed();
            assertEquals(modules.get(1), dock.focusedModule());
            press(menu, KeyEvent.KEYCODE_DPAD_CENTER);
            assertSame(dock.page().firstAction(), dock.getCurrentFocus());
            assertEquals(modules.get(1), menu.module());
            assertTrue("moving about chooses nothing", chosen.isEmpty());

            // Back leaves a page one level down, then the Control Center.
            menu.reveal(OVERLAY_PAGE).performClick();
            assertEquals(StreamMenu.Page.OVERLAY, menu.page());
            dock.onBackPressed();
            assertEquals(StreamMenu.Page.MAIN, menu.page());
            assertTrue(dock.isShowing());
            dock.onBackPressed();
            assertEquals(ControlCenterModel.PICTURE, dock.focusedModule());
            dock.onBackPressed();
            assertNotNull(menu.row(MORE));
            assertSame("where the modules were opened", menu.row(MORE), dock.getCurrentFocus());
            dock.onBackPressed();
            settle();
            assertFalse(dock.isShowing());
            assertTrue(chosen.isEmpty());
        }
    }

    /** A module's tile, or null for anything else. */
    private static View within(ControlCenterDock dock, View view) {
        return view != null && view.getParent() == dock.railView() ? view : null;
    }

    @Test
    public void reopenedInTheSameStreamItShowsTheModuleAndTheCardItWasLeftOnButNeverAWayOut() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            // A pad or a remote opened it: the stream's own window is out of touch mode.
            byKeys(activity.getWindow().getDecorView());
            StreamMenu.Options state = everything(NvApp.Role.STREAM);
            List<StreamMenu.Item> chosen = new ArrayList<>();
            StreamMenu.Session session = new StreamMenu.Session();
            StreamMenu menu = open(activity, state, chosen, session);
            assertEquals("a stream's first opening is on Quick", ControlCenterModel.QUICK, menu.module());
            byKeys(menu.sheet().panel());
            layOut(activity, menu);
            MaterialButton left = menu.reveal(HOST_STATUS);
            assertEquals(ControlCenterModel.PC, menu.module());
            assertNotSame("not the row a page starts on anyway", menu.sheet().page().firstAction(), left);
            assertTrue(left.requestFocus());
            menu.sheet().dismiss();
            settle();
            assertEquals(ControlCenterModel.PC, session.module);
            assertEquals(HOST_STATUS, session.focused);

            StreamMenu again = open(activity, state, chosen, session);
            assertEquals(ControlCenterModel.PC, again.module());
            assertEquals(activity.getString(ControlCenterCards.label(ControlCenterModel.PC)), again.sheet().heading().toString());
            again.sheet().onWindowFocusChanged(true);
            assertSame("the focus is back where it was", again.row(HOST_STATUS), again.sheet().getCurrentFocus());
            // Left on a way out, it never opens there: OK right after opening must not disconnect.
            byKeys(again.sheet().panel());
            assertTrue(again.row(DISCONNECT).requestFocus());
            again.sheet().dismiss();
            settle();
            assertEquals(ControlCenterModel.PC, session.module);
            assertNull(session.focused);
            StreamMenu third = open(activity, state, chosen, session);
            third.sheet().onWindowFocusChanged(true);
            assertEquals(ControlCenterModel.PC, third.module());
            assertNotNull(third.sheet().page().firstAction());
            assertSame(third.sheet().page().firstAction(), third.sheet().getCurrentFocus());
            third.sheet().dismiss();
            settle();

            // Another stream starts on Quick again.
            StreamMenu fresh = open(activity, state, chosen, new StreamMenu.Session());
            assertEquals(ControlCenterModel.QUICK, fresh.module());
            fresh.sheet().dismiss();
            assertTrue(chosen.isEmpty());
        }
    }

    @Test @Config(qualifiers = PHONE_UPRIGHT)
    public void theSheetFollowsAFingerDownAndClosesPastItsThreshold() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            StreamMenu menu = open(activity, everything(NvApp.Role.STREAM), new ArrayList<>(), null);
            layOut(activity, menu);
            ControlCenterDock dock = menu.sheet();
            ControlCenterFrame frame = dock.frame();
            View panel = dock.panel(), scroll = dock.page().scroll();
            int dismiss = dock.getContext().getResources().getDimensionPixelSize(R.dimen.control_center_sheet_dismiss);
            // A short pull follows the finger and returns.
            frame.dragBy(dismiss / 2f);
            assertEquals(dismiss / 2f, frame.offset(), 0.5f);
            assertEquals(frame.offset(), panel.getTranslationY(), 0.5f);
            frame.dragBy(-dismiss * 2f);
            assertEquals("never above where it rests", 0f, frame.offset(), 0f);
            frame.dragBy(dismiss / 2f);
            frame.release(0f);
            settle();
            assertEquals(0f, frame.offset(), 0f);
            assertEquals(0f, panel.getTranslationY(), 0f);
            assertTrue(dock.isShowing());

            // The page hands over what it cannot scroll: at its top, a finger still pulling down moves the sheet.
            assertTrue(frame.onStartNestedScroll(scroll, scroll, ViewCompat.SCROLL_AXIS_VERTICAL, ViewCompat.TYPE_TOUCH));
            assertFalse("a fling's own scroll moves nothing",
                    frame.onStartNestedScroll(scroll, scroll, ViewCompat.SCROLL_AXIS_VERTICAL, ViewCompat.TYPE_NON_TOUCH));
            frame.onNestedScrollAccepted(scroll, scroll, ViewCompat.SCROLL_AXIS_VERTICAL, ViewCompat.TYPE_TOUCH);
            frame.onNestedScroll(scroll, 0, 30, 0, 0, ViewCompat.TYPE_TOUCH);
            assertEquals("while the page scrolls the sheet stays", 0f, frame.offset(), 0f);
            frame.onNestedScroll(scroll, 0, 0, 0, -60, ViewCompat.TYPE_TOUCH);
            assertEquals(60f, frame.offset(), 0f);
            int[] consumed = new int[2];
            frame.onNestedPreScroll(scroll, 0, 25, consumed, ViewCompat.TYPE_TOUCH);
            assertEquals("on its way back up the sheet takes the move first", 25, consumed[1]);
            assertEquals(35f, frame.offset(), 0f);
            frame.onStopNestedScroll(scroll, ViewCompat.TYPE_TOUCH);
            settle();
            assertEquals(0f, frame.offset(), 0f);
            assertTrue(dock.isShowing());

            // Past the threshold, letting go closes it.
            frame.dragBy(dismiss + 10f);
            frame.release(0f);
            settle();
            assertFalse(dock.isShowing());
            assertNull("and nothing of it stays", dock.surface().kind());

            // A fling down closes it from anywhere.
            StreamMenu flung = open(activity, everything(NvApp.Role.STREAM), new ArrayList<>(), null);
            layOut(activity, flung);
            flung.sheet().frame().dragBy(4f);
            flung.sheet().frame().release(100000f);
            settle();
            assertFalse(flung.sheet().isShowing());
        }
    }

    private static long clock = 1000;

    private static void touch(View frame, int action, float x, float y) {
        clock += 16;
        MotionEvent event = MotionEvent.obtain(1000, clock, action, x, y, 0);
        frame.dispatchTouchEvent(event);
        event.recycle();
    }

    private static void swipe(View frame, float fromX, float toX, float y) {
        touch(frame, MotionEvent.ACTION_DOWN, fromX, y);
        for (int step = 1; step <= 4; step++) touch(frame, MotionEvent.ACTION_MOVE, fromX + (toX - fromX) * step / 4f, y);
        touch(frame, MotionEvent.ACTION_UP, toX, y);
    }

    @Test @Config(qualifiers = PHONE_UPRIGHT)
    public void aSwipeAcrossThePageStepsAndATapBesideTheSheetClosesIt() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            List<StreamMenu.Item> chosen = new ArrayList<>();
            StreamMenu.Options state = everything(NvApp.Role.STREAM);
            // A PC that changes the stream's rate in place: Picture carries the bitrate's track.
            state.rateChange = true;
            StreamMenu menu = open(activity, state, chosen, null);
            layOut(activity, menu);
            ControlCenterDock dock = menu.sheet();
            ControlCenterFrame frame = dock.frame();
            View panel = dock.panel(), scroll = dock.page().scroll();
            List<String> modules = menu.modules();
            float width = frame.getWidth();
            // Across the top of the page: its cards, never the bitrate's track further down.
            float y = inWindow(scroll)[1] - inWindow(frame)[1] + 6f;
            swipe(frame, width * 0.2f, width * 0.8f, y);
            assertEquals("nothing before the first", modules.get(0), menu.module());
            swipe(frame, width * 0.8f, width * 0.2f, y);
            layOut(activity, menu);
            assertEquals("toward the start is the next module", modules.get(1), menu.module());
            // A finger that starts on a slider moves the slider, never the page.
            assertEquals(ControlCenterModel.PICTURE, menu.module());
            View track = menu.bitrateSlider();
            assertNotNull(track);
            assertTrue(track.isShown());
            // Under the cards, so the page is scrolled to it: into its lower half, clear of the row the swipes run along.
            int inPage = inWindow(track)[1] - inWindow(scroll)[1] + scroll.getScrollY();
            scroll.scrollTo(0, Math.max(0, inPage - scroll.getHeight() / 2));
            float left = inWindow(track)[0] - inWindow(frame)[0];
            float middle = inWindow(track)[1] - inWindow(frame)[1] + track.getHeight() / 2f;
            assertTrue("in sight", middle > y + track.getHeight() / 2f
                    && middle < inWindow(scroll)[1] - inWindow(frame)[1] + scroll.getHeight());
            swipe(frame, left + track.getWidth() * 0.8f, left + track.getWidth() * 0.2f, middle);
            assertEquals(ControlCenterModel.PICTURE, menu.module());
            swipe(frame, width * 0.8f, width * 0.2f, y);
            layOut(activity, menu);
            assertEquals(modules.get(2), menu.module());
            swipe(frame, width * 0.2f, width * 0.8f, y);
            layOut(activity, menu);
            assertEquals(modules.get(1), menu.module());
            assertTrue("a swipe chooses nothing", chosen.isEmpty());
            assertTrue(dock.isShowing());
            assertEquals(0f, frame.offset(), 0f);

            // A tap on the sheet's own top edge is the sheet's; one on the picture beside it closes.
            touch(frame, MotionEvent.ACTION_DOWN, width / 2f, panel.getTop() + 4f);
            touch(frame, MotionEvent.ACTION_UP, width / 2f, panel.getTop() + 4f);
            assertTrue(dock.isShowing());
            touch(frame, MotionEvent.ACTION_DOWN, width / 2f, panel.getTop() / 2f);
            touch(frame, MotionEvent.ACTION_UP, width / 2f, panel.getTop() / 2f);
            settle();
            assertFalse(dock.isShowing());
            assertTrue(chosen.isEmpty());
        }
    }
}
