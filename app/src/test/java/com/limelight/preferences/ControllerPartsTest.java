/**
 * The Controller page by parts: a chosen part shows its live view and brings its own rows below the card, which stay the ordinary
 * settings in every other way (conditions, search, links, reset). Dragging a dead zone stores the same value its slider would.
 */
package com.limelight.preferences;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.content.SharedPreferences;
import android.preference.Preference;
import android.preference.PreferenceCategory;
import android.preference.PreferenceGroup;
import android.preference.PreferenceManager;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.CheckedTextView;
import android.widget.ListView;

import com.limelight.R;
import com.limelight.ui.ControllerPart;
import com.limelight.ui.ControllerPartView;
import com.limelight.ui.ControllerStudioCardView;
import com.limelight.ui.TvScreensPreviewTest;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

import java.util.Arrays;
import java.util.List;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, qualifiers = "w393dp-h851dp-port-night-xhdpi",
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class ControllerPartsTest {
    private static final String INNER = "seekbar_deadzone", OUTER = "seekbar_stick_outer_deadzone", TRIGGER = "seekbar_trigger_deadzone";
    private ActivityController<StreamSettings> controller;

    @After public void close() {
        if (controller != null) controller.close();
        prefs().edit().clear().commit();
        RuntimeEnvironment.setFontScale(1);
    }

    private static SharedPreferences prefs() {
        return PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication());
    }

    /** The first view of a kind below {@code root}, or null. */
    static <T extends View> T find(View root, Class<T> type) {
        if (type.isInstance(root)) return type.cast(root);
        for (int i = 0; root instanceof ViewGroup && i < ((ViewGroup) root).getChildCount(); i++) {
            T found = find(((ViewGroup) root).getChildAt(i), type);
            if (found != null) return found;
        }
        return null;
    }

    private StreamSettings open(String key) {
        controller = Robolectric.buildActivity(StreamSettings.class,
                StreamSettings.intent(RuntimeEnvironment.getApplication(), StreamSettings.CONTROLLER_SECTION, key)).setup();
        settle();
        return controller.get();
    }

    private void settle() {
        StreamSettings screen = controller.get();
        SettingsStructureTest.settle(screen);
        View root = screen.getWindow().getDecorView();
        int w = screen.getResources().getDisplayMetrics().widthPixels, h = screen.getResources().getDisplayMetrics().heightPixels;
        root.measure(View.MeasureSpec.makeMeasureSpec(w, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(h, View.MeasureSpec.EXACTLY));
        root.layout(0, 0, w, h);
        // A device draws after a layout, and what waits for that (the focus put back, a list moved) may lay out again.
        for (int i = 0; i < 5 && root.getViewTreeObserver().dispatchOnPreDraw(); i++) {
            root.measure(View.MeasureSpec.makeMeasureSpec(w, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(h, View.MeasureSpec.EXACTLY));
            root.layout(0, 0, w, h);
        }
        SettingsStructureTest.settle(screen);
    }

    private StreamSettingsFragment page() {
        return (StreamSettingsFragment) SettingsStructureTest.shown(controller.get());
    }

    private ListView list() {
        return page().getView().findViewById(android.R.id.list);
    }

    private ControllerStudioCardView card() {
        return find(list(), ControllerStudioCardView.class);
    }

    private ControllerPartView view() {
        return find(card(), ControllerPartView.class);
    }

    private CheckedTextView tile(ControllerPart part) {
        for (int i = 0; i < card().getChildCount(); i++) {
            if (card().getChildAt(i).getTag() == part) return (CheckedTextView) card().getChildAt(i);
        }
        throw new AssertionError(part);
    }

    private void choose(ControllerPart part) {
        tile(part).performClick();
        settle();
    }

    /** The rows below the card, or none where the chosen part has none to show. */
    private List<String> rows() {
        Preference group = page().getPreferenceScreen().findPreference(StreamSettingsFragment.PART_GROUP);
        return group == null ? Arrays.asList() : SettingsStructureTest.keys((PreferenceGroup) group);
    }

    private void drag(float fromX, float fromY, float toX, float toY) {
        View view = view();
        view.dispatchTouchEvent(MotionEvent.obtain(1, 1, MotionEvent.ACTION_DOWN, fromX, fromY, 0));
        view.dispatchTouchEvent(MotionEvent.obtain(1, 9, MotionEvent.ACTION_MOVE, (fromX + toX) / 2, (fromY + toY) / 2, 0));
        view.dispatchTouchEvent(MotionEvent.obtain(1, 17, MotionEvent.ACTION_MOVE, toX, toY, 0));
        view.dispatchTouchEvent(MotionEvent.obtain(1, 25, MotionEvent.ACTION_UP, toX, toY, 0));
        settle();
    }

    /** Draws the view, which is what places the values that can be dragged. */
    private android.graphics.RectF handle(String field) {
        View view = view();
        android.graphics.Bitmap picture = android.graphics.Bitmap.createBitmap(view.getWidth(), view.getHeight(), android.graphics.Bitmap.Config.ARGB_8888);
        view.draw(new android.graphics.Canvas(picture));
        picture.recycle();
        return org.robolectric.util.ReflectionHelpers.getField(view, field);
    }

    @Test public void theChosenPartsRowsStandBelowTheCardAndTheOthersInTheirOwnGroups() {
        StreamSettings screen = open(null);
        assertEquals(ControllerPart.STICKS, screen.controllerPart);
        assertEquals(StreamSettingsFragment.PART_GROUP, page().getPreferenceScreen().getPreference(0).getKey());
        assertEquals(Arrays.asList(INNER, OUTER, "controller_stick_calibration"), rows());
        assertFalse("More settings stays closed", screen.moreOpen.contains(StreamSettings.CONTROLLER_SECTION));

        choose(ControllerPart.TRIGGERS);
        assertEquals(Arrays.asList(TRIGGER), rows());
        assertTrue(tile(ControllerPart.TRIGGERS).isChecked());
        assertFalse(tile(ControllerPart.STICKS).isChecked());
        assertNull("folded again", page().getPreferenceScreen().findPreference(INNER));

        PreferenceCategory main = (PreferenceCategory) page().getPreferenceScreen().findPreference("category_controller_main");
        choose(ControllerPart.VIBRATION);
        assertEquals("list_rumble_feel", rows().get(0));
        assertFalse(SettingsStructureTest.keys(main).contains("list_rumble_feel"));
        choose(ControllerPart.BUTTONS);
        assertEquals("a row goes back to its place", Arrays.asList(StreamSettings.CONTROLLERS_KEY, "controller_test", "list_rumble_feel"),
                SettingsStructureTest.keys(main));
        assertTrue(rows().contains("checkbox_flip_face_buttons") && rows().contains("controller_button_mapping"));

        // Another section, and Quick settings, find every row where it belongs.
        SettingsStructureTest.open(screen, "audio");
        settle();
        assertNull(page().getPreferenceScreen().findPreference("controller_button_mapping"));
        SettingsStructureTest.open(screen, StreamSettings.CONTROLLER_SECTION);
        settle();
        assertEquals("the part stays chosen", ControllerPart.BUTTONS, screen.controllerPart);
        assertTrue(rows().contains("controller_button_mapping"));
    }

    @Test public void everyPartFitsTheCardWithoutChangingItsHeight() {
        for (float scale : new float[] {1, 1.6f}) {
            if (controller != null) controller.close();
            RuntimeEnvironment.setFontScale(scale);
            open(null);
            int height = card().getHeight();
            float touch = 48 * controller.get().getResources().getDisplayMetrics().density;
            for (ControllerPart part : ControllerPart.values()) {
                choose(part);
                assertEquals(part + " at " + scale, height, card().getHeight());
                assertTrue(part + " has a live view", view().getWidth() > touch && view().getHeight() > touch / 2);
                for (int i = 0; i < card().getChildCount(); i++) {
                    View child = card().getChildAt(i);
                    if (child.getVisibility() != View.VISIBLE) continue;
                    String where = part + " at " + scale + ": " + child;
                    assertTrue(where, child.getLeft() >= 0 && child.getRight() <= card().getWidth()
                            && child.getTop() >= 0 && child.getBottom() <= card().getHeight());
                    if (child.isFocusable()) assertTrue(where, child.getHeight() >= Math.floor(touch) && child.getWidth() >= Math.floor(touch));
                    for (int j = 0; j < i; j++) {
                        View other = card().getChildAt(j);
                        assertFalse(where + " over " + other, other.getVisibility() == View.VISIBLE && child.getLeft() < other.getRight()
                                && other.getLeft() < child.getRight() && child.getTop() < other.getBottom() && other.getTop() < child.getBottom());
                    }
                }
                handle("innerHandle");
            }
        }
    }

    @Test public void draggingADeadZoneStoresWhatItsSliderWould() {
        open(null);
        float inner = view().getWidth() / 2f * .92f / 100;
        android.graphics.RectF at = handle("innerHandle");
        float x = at.centerX(), y = at.centerY(), step = 6 * inner * (float) Math.sqrt(.5);
        // Up and right widens it from 7.
        view().dispatchTouchEvent(MotionEvent.obtain(1, 1, MotionEvent.ACTION_DOWN, x, y, 0));
        view().dispatchTouchEvent(MotionEvent.obtain(1, 9, MotionEvent.ACTION_MOVE, x + step, y - step, 0));
        int shown = card().stickDeadzonePercent();
        assertTrue("shown while it moves: " + shown, shown >= 12 && shown <= 14);
        assertFalse("and stored once the finger is up", prefs().contains(INNER));
        view().dispatchTouchEvent(MotionEvent.obtain(1, 17, MotionEvent.ACTION_UP, x + step, y - step, 0));
        settle();
        assertEquals(shown, prefs().getInt(INNER, -99));
        assertEquals(shown + "%", ((SeekBarPreference) page().findPreference(INNER)).getValueText().replace(" ", ""));
        assertTrue(tile(ControllerPart.STICKS).getText().toString().contains(shown + "%"));

        at = handle("outerHandle");
        drag(at.centerX(), at.centerY(), at.centerX() + 2 * step, at.centerY() - 2 * step);
        int outer = prefs().getInt(OUTER, -99);
        assertTrue("inward is more: " + outer, outer >= 10 && outer <= 14);
        assertEquals("the other one is left alone", shown, prefs().getInt(INNER, -99));

        choose(ControllerPart.TRIGGERS);
        at = handle("innerHandle");
        drag(at.centerX(), at.centerY(), at.centerX() + 5000, at.centerY());
        assertEquals("the slider's own end", 30, prefs().getInt(TRIGGER, -99));
    }

    @Test public void aNegativeDeadZoneKeepsItsMeaningAndACancelledDragChangesNothing() {
        prefs().edit().putInt(INNER, -10).commit();
        open(null);
        android.graphics.RectF at = handle("innerHandle");
        float x = at.centerX(), y = at.centerY();
        view().dispatchTouchEvent(MotionEvent.obtain(1, 1, MotionEvent.ACTION_DOWN, x, y, 0));
        view().dispatchTouchEvent(MotionEvent.obtain(1, 9, MotionEvent.ACTION_MOVE, x - 900, y + 900, 0));
        assertEquals(-1, card().stickDeadzonePercent());
        view().dispatchTouchEvent(MotionEvent.obtain(1, 17, MotionEvent.ACTION_CANCEL, x - 900, y + 900, 0));
        settle();
        assertEquals(-10, card().stickDeadzonePercent());
        assertEquals(-10, prefs().getInt(INNER, 0));
        drag(x, y, x + 900, y - 900);
        assertEquals(-20, prefs().getInt(INNER, 0));
    }

    @Test public void playingTheDialMovesTheSticksWithoutStoringAnything() {
        open(null);
        handle("innerHandle");
        float w = view().getWidth(), h = view().getHeight();
        view().dispatchTouchEvent(MotionEvent.obtain(1, 1, MotionEvent.ACTION_DOWN, w * .3f, h * .3f, 0));
        view().dispatchTouchEvent(MotionEvent.obtain(1, 9, MotionEvent.ACTION_UP, w * .3f, h * .3f, 0));
        settle();
        for (String key : new String[] {INNER, OUTER, TRIGGER}) assertFalse(key, prefs().contains(key));
    }

    @Test public void controllersOffLeavesThePartsRowsGreyedWithTheirReasonAndTheDialStill() {
        prefs().edit().putInt(INNER, 12).putBoolean("checkbox_send_controllers", false).commit();
        StreamSettings screen = open(null);
        assertEquals("a changed value stays, the others wait for search", Arrays.asList(INNER), rows());
        Preference row = page().findPreference(INNER);
        assertFalse(row.isEnabled());
        assertEquals(StreamSettings.CONTROLLERS_KEY, page().blocked.get(INNER).parent);
        android.graphics.RectF at = handle("innerHandle");
        drag(at.centerX(), at.centerY(), at.centerX() + 60, at.centerY() - 60);
        assertEquals("nothing to tune", 12, prefs().getInt(INNER, 0));

        StreamSettings.SettingsFragment results = SettingsStructureTest.search(screen, "dead zone");
        PreferenceGroup found = results.getPreferenceScreen();
        Preference link = found.findPreference("search_result_" + TRIGGER);
        assertNotNull("inactive settings stay searchable", link);
        link.getOnPreferenceClickListener().onPreferenceClick(link);
        settle();
        assertNotNull("and lead to the setting they need", page().getPreferenceScreen().findPreference(StreamSettings.CONTROLLERS_KEY));

        prefs().edit().putBoolean("checkbox_send_controllers", true).commit();
        settle();
        assertTrue(page().findPreference(INNER).isEnabled());
        assertEquals(Arrays.asList(INNER, OUTER, "controller_stick_calibration"), rows());
    }

    @Test public void aLinkOrSearchResultChoosesThePartAndItSurvivesRecreation() {
        StreamSettings screen = open(TRIGGER);
        assertEquals(ControllerPart.TRIGGERS, screen.controllerPart);
        assertEquals(Arrays.asList(TRIGGER), rows());
        assertFalse("its part shows it without More settings", screen.moreOpen.contains(StreamSettings.CONTROLLER_SECTION));

        Preference link = SettingsStructureTest.search(screen, "swap").getPreferenceScreen().findPreference("search_result_checkbox_flip_face_buttons");
        assertNotNull(link);
        link.getOnPreferenceClickListener().onPreferenceClick(link);
        settle();
        assertEquals(ControllerPart.BUTTONS, screen.controllerPart);
        list().setSelection(0);
        settle();
        assertTrue(tile(ControllerPart.BUTTONS).isChecked());

        controller.recreate();
        settle();
        assertEquals(ControllerPart.BUTTONS, controller.get().controllerPart);
        assertTrue(rows().contains("checkbox_flip_face_buttons"));
    }

    @Test public void aSettingPutBackToItsDefaultOnTheCardIsNotLeftOutsideMoreSettings() {
        prefs().edit().putInt(TRIGGER, 9).commit();
        StreamSettings screen = open(null);
        choose(ControllerPart.TRIGGERS);
        ((SeekBarPreference) page().findPreference(TRIGGER)).acceptValue(2);
        settle();
        assertEquals(Arrays.asList(TRIGGER), rows());
        choose(ControllerPart.STICKS);
        assertFalse(screen.revealed.contains(TRIGGER));
        assertNull(page().getPreferenceScreen().findPreference(TRIGGER));
    }

    @Test public void theRowsSliderShowsOnTheCardWhileItMoves() {
        open(null);
        ListView list = list();
        com.limelight.ui.StepSlider slider = null;
        for (int i = 1; i < list.getAdapter().getCount() && slider == null; i++) {
            Object row = list.getAdapter().getItem(i);
            if (row instanceof Preference && INNER.equals(((Preference) row).getKey())) {
                slider = list.getAdapter().getView(i, null, list).findViewById(R.id.settings_slider);
            }
        }
        assertNotNull(slider);
        ControllerStudioCardView card = page().visibleStudio();
        slider.onKeyDown(KeyEvent.KEYCODE_DPAD_RIGHT, new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_RIGHT));
        assertEquals(7 + slider.getKeyStep(), card.stickDeadzonePercent());
        assertFalse(prefs().contains(INNER));
    }

    @Test public void theDeadZonesDialogHasTheLiveViewAndDragsItsOwnValueOnly() {
        prefs().edit().putInt(OUTER, 20).commit();
        open(null);
        SeekBarPreference outer = (SeekBarPreference) page().findPreference(OUTER);
        View body = outer.onCreateDialogView();
        ControllerPartView dial = find(body, ControllerPartView.class);
        assertNotNull(dial);
        assertEquals("20", android.text.TextUtils.isEmpty(outer.getValueText()) ? "" : outer.getValueText().replaceAll("[^0-9]", ""));
        assertNull("no other slider has one", find(((SeekBarPreference) page().findPreference("seekbar_bitrate_kbps")).onCreateDialogView(),
                ControllerPartView.class));
    }

    @Test @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
    public void aRemoteReachesEveryTileAndTheRowsOfThePart() {
        StreamSettings screen = open(null);
        TvScreensPreviewTest.leaveTouchMode(screen);
        settle();
        screen.focusContentPane(list());
        settle();
        assertEquals("the first row of the part", INNER, ((Preference) list().getSelectedItem()).getKey());
        ControllerPart[] parts = ControllerPart.values();
        assertNotNull("with the card above it", card());
        press(KeyEvent.KEYCODE_DPAD_UP);
        assertSame("Up from the rows is on their part", tile(parts[0]), focused());
        int top = card().getTop();
        for (ControllerPart part : parts) {
            assertSame(part.name(), tile(part), focused());
            press(KeyEvent.KEYCODE_DPAD_CENTER);
            assertEquals(part, screen.controllerPart);
            assertSame("choosing keeps the focus", tile(part), focused());
            assertEquals("and the card in place", top, card().getTop());
            if (part.ordinal() < parts.length - 1) press(KeyEvent.KEYCODE_DPAD_RIGHT);
        }
        press(KeyEvent.KEYCODE_DPAD_DOWN);
        assertEquals("Down goes to the part's rows", rows().get(0), ((Preference) list().getSelectedItem()).getKey());
        press(KeyEvent.KEYCODE_DPAD_UP);
        assertSame(tile(parts[parts.length - 1]), focused());
        for (int i = 0; i < parts.length && focused() != tile(parts[0]); i++) press(KeyEvent.KEYCODE_DPAD_LEFT);
        assertSame(tile(parts[0]), focused());
        press(KeyEvent.KEYCODE_DPAD_LEFT);
        View sections = screen.getFragmentManager().findFragmentById(R.id.settings_sections).getView().findViewById(android.R.id.list);
        assertTrue("Left of the first tile are the sections", sections.hasFocus());
    }

    private View focused() {
        return controller.get().getWindow().getDecorView().findFocus();
    }

    private void press(int key) {
        TvScreensPreviewTest.key(controller.get(), key);
        settle();
    }
}
