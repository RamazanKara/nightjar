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

    private void touch(int action, float x, float y) {
        view().dispatchTouchEvent(MotionEvent.obtain(1, 1, action, x, y, 0));
    }

    /** Two fingers on the view, the first with id 0; {@code index} is the one the action is about. */
    private void touch(int action, int index, float x0, float y0, float x1, float y1) {
        MotionEvent.PointerProperties[] fingers = {new MotionEvent.PointerProperties(), new MotionEvent.PointerProperties()};
        MotionEvent.PointerCoords[] at = {new MotionEvent.PointerCoords(), new MotionEvent.PointerCoords()};
        fingers[0].id = 0;
        fingers[1].id = 1;
        at[0].x = x0;
        at[0].y = y0;
        at[1].x = x1;
        at[1].y = y1;
        MotionEvent event = MotionEvent.obtain(1, 5, action | index << MotionEvent.ACTION_POINTER_INDEX_SHIFT, 2, fingers, at,
                0, 0, 1, 1, 0, 0, android.view.InputDevice.SOURCE_TOUCHSCREEN, 0);
        view().dispatchTouchEvent(event);
        event.recycle();
    }

    private float slop() {
        return android.view.ViewConfiguration.get(controller.get()).getScaledTouchSlop();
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
        float x = at.centerX(), y = at.centerY(), step = (slop() + 6 * inner) * (float) Math.sqrt(.5);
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
        float expected = 6 * 2 + slop() / inner;
        assertEquals("inward is more", expected, outer, 1.5f);
        assertEquals("the other one is left alone", shown, prefs().getInt(INNER, -99));

        choose(ControllerPart.TRIGGERS);
        at = handle("innerHandle");
        // The value moves with the finger from where the drag began, without a jump of the way before it.
        touch(MotionEvent.ACTION_DOWN, at.centerX(), at.centerY());
        touch(MotionEvent.ACTION_MOVE, at.centerX() + slop() + 1, at.centerY());
        assertEquals(2, card().triggerDeadzonePercent());
        touch(MotionEvent.ACTION_CANCEL, at.centerX(), at.centerY());
        drag(at.centerX(), at.centerY(), at.centerX() + 5000, at.centerY());
        assertEquals("the slider's own end", 30, prefs().getInt(TRIGGER, -99));
    }

    @Test public void aTapOnAValueLeavesItHoweverTheFingerShakes() {
        for (ControllerPart part : new ControllerPart[] {ControllerPart.STICKS, ControllerPart.TRIGGERS}) {
            if (controller != null) controller.close();
            open(null);
            if (part != ControllerPart.STICKS) choose(part);
            for (String field : part == ControllerPart.STICKS ? new String[] {"innerHandle", "outerHandle"} : new String[] {"innerHandle"}) {
                String before = tile(part).getText().toString();
                android.graphics.RectF at = handle(field);
                float x = at.centerX(), y = at.centerY(), shake = slop() * .69f;
                touch(MotionEvent.ACTION_DOWN, x, y);
                touch(MotionEvent.ACTION_MOVE, x + shake, y - shake);
                touch(MotionEvent.ACTION_MOVE, x - shake, y + shake);
                assertEquals(before, tile(part).getText().toString());
                touch(MotionEvent.ACTION_UP, x + shake, y - shake);
                settle();
                assertEquals(before, tile(part).getText().toString());
                for (String key : new String[] {INNER, OUTER, TRIGGER}) assertFalse(field + " stored " + key, prefs().contains(key));
            }
        }
    }

    @Test public void aSecondFingerNeitherMovesNorEndsADrag() {
        open(null);
        choose(ControllerPart.TRIGGERS);
        android.graphics.RectF at = handle("innerHandle");
        float x = at.centerX(), y = at.centerY(), percent = (view().getWidth() - 24) / 100f, to = x + slop() + 10 * percent;
        touch(MotionEvent.ACTION_DOWN, x, y);
        touch(MotionEvent.ACTION_MOVE, to, y);
        int dragged = card().triggerDeadzonePercent();
        assertEquals(12, dragged, 1);
        touch(MotionEvent.ACTION_POINTER_DOWN, 1, to, y, x + 300, y);
        touch(MotionEvent.ACTION_MOVE, 1, to, y, x + 500, y);
        assertEquals("the other finger moves", dragged, card().triggerDeadzonePercent());
        touch(MotionEvent.ACTION_POINTER_UP, 1, to, y, x + 500, y);
        assertFalse("and leaves", prefs().contains(TRIGGER));
        touch(MotionEvent.ACTION_MOVE, to + 5 * percent, y);
        assertEquals("the first one still drags", dragged + 5, card().triggerDeadzonePercent(), 1);

        // Up first, it stores the value, and the finger that stays does not take it over.
        touch(MotionEvent.ACTION_POINTER_DOWN, 1, to, y, x, y);
        touch(MotionEvent.ACTION_POINTER_UP, 0, to, y, x, y);
        settle();
        assertEquals(dragged, prefs().getInt(TRIGGER, -99));
        MotionEvent.PointerProperties[] left = {new MotionEvent.PointerProperties()};
        left[0].id = 1;
        MotionEvent.PointerCoords[] there = {new MotionEvent.PointerCoords()};
        there[0].x = x + 400;
        there[0].y = y;
        for (int action : new int[] {MotionEvent.ACTION_MOVE, MotionEvent.ACTION_UP}) {
            view().dispatchTouchEvent(MotionEvent.obtain(1, 30, action, 1, left, there, 0, 0, 1, 1, 0, 0, android.view.InputDevice.SOURCE_TOUCHSCREEN, 0));
        }
        settle();
        assertEquals(dragged, prefs().getInt(TRIGGER, -99));
        assertEquals(dragged, card().triggerDeadzonePercent());
    }

    /** A value drawn on a tile is a new line of text, not a new layout of the page. */
    @Test public void draggingLaysThePageOutOnlyWhenATileGrows() {
        open(null);
        choose(ControllerPart.TRIGGERS);
        android.graphics.RectF at = handle("innerHandle");
        float x = at.centerX(), y = at.centerY(), percent = (view().getWidth() - 24) / 100f;
        touch(MotionEvent.ACTION_DOWN, x, y);
        String before = tile(ControllerPart.TRIGGERS).getText().toString();
        for (int i = 1; i <= 20; i++) {
            touch(MotionEvent.ACTION_MOVE, x + slop() + i * percent, y);
            assertFalse("step " + i, card().isLayoutRequested() || list().isLayoutRequested());
        }
        assertFalse(before.equals(tile(ControllerPart.TRIGGERS).getText().toString()));
        touch(MotionEvent.ACTION_CANCEL, x, y);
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
        assertEquals("the lowest there is", -30, prefs().getInt(INNER, 0));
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

    private View strength(String value) {
        for (int i = 0; i < card().getChildCount(); i++) if (value.equals(card().getChildAt(i).getTag())) return card().getChildAt(i);
        throw new AssertionError(value);
    }

    /** Controllers off turns the Vibration row off, so its choices and the test on the card go with it. */
    @Test @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
    public void controllersOffLeavesNoVibrationToPickOrTryAndNoRemoteStuckOnIt() {
        prefs().edit().putString("list_rumble_feel", "strong").putBoolean("checkbox_send_controllers", false).commit();
        StreamSettings screen = open(null);
        TvScreensPreviewTest.leaveTouchMode(screen);
        settle();
        choose(ControllerPart.VIBRATION);
        String[] values = {"off", "subtle", "standard", "strong"};
        assertFalse(page().findPreference("list_rumble_feel").isEnabled());
        for (String value : values) {
            assertFalse(value, strength(value).isEnabled() || strength(value).isFocusable());
            strength(value).performClick();
            settle();
            assertEquals(value + " is not picked", "strong", prefs().getString("list_rumble_feel", null));
        }
        assertFalse(card().rumbleButton().isEnabled());
        card().triggerRumblePreview();
        assertEquals("nothing plays", 0L, (long) org.robolectric.util.ReflectionHelpers.<Long>getField(view(), "testUntil"));

        // Up from the tile passes the strengths by, and the way back down is open.
        assertTrue(card().focusChosenPart());
        press(KeyEvent.KEYCODE_DPAD_UP);
        for (String value : values) assertFalse(value, strength(value).isFocused());
        assertFalse(card().rumbleButton().isFocused());
        for (int i = 0; i < 4 && focused() != tile(ControllerPart.VIBRATION); i++) press(KeyEvent.KEYCODE_DPAD_DOWN);
        assertTrue("back on the card or the rows below", focused() == list() || card().hasFocus());

        // On again they work; and going off under the focus leaves it on the part.
        prefs().edit().putBoolean("checkbox_send_controllers", true).commit();
        settle();
        assertTrue(strength("subtle").isEnabled() && strength("subtle").isFocusable() && card().rumbleButton().isEnabled());
        strength("subtle").performClick();
        settle();
        assertEquals("subtle", prefs().getString("list_rumble_feel", null));
        assertTrue(strength("subtle").requestFocus());
        prefs().edit().putBoolean("checkbox_send_controllers", false).commit();
        settle();
        assertSame(tile(ControllerPart.VIBRATION), focused());
    }

    /** Button remapping and Vibration are main rows: their part holds them all the same, so a result has to choose it. */
    @Test public void aSearchResultForAMainRowChoosesItsPartToo() {
        StreamSettings screen = open(null);
        for (Object[] row : new Object[][] {{"controller_button_mapping", ControllerPart.BUTTONS}, {"list_rumble_feel", ControllerPart.VIBRATION}}) {
            String key = (String) row[0];
            screen.controllerPart = ControllerPart.STICKS;
            CharSequence title = page().findPreference(key).getTitle();
            Preference link = SettingsStructureTest.search(screen, title.toString()).getPreferenceScreen().findPreference("search_result_" + key);
            assertNotNull(key, link);
            link.getOnPreferenceClickListener().onPreferenceClick(link);
            settle();
            assertEquals(key, row[1], screen.controllerPart);
            assertTrue(key + " stands with its part", rows().contains(key));
            assertFalse(screen.moreOpen.contains(StreamSettings.CONTROLLER_SECTION));
            controller.close();
            screen = open(key);
            assertEquals("a link too", row[1], screen.controllerPart);
        }
    }

    /** An input device whose motion sensors are the test's. */
    @org.robolectric.annotation.Implements(android.view.InputDevice.class)
    public static class PadWithSensors extends org.robolectric.shadows.ShadowInputDevice {
        static android.hardware.SensorManager sensors;

        @org.robolectric.annotation.Implementation
        protected android.hardware.SensorManager getSensorManager() {
            return sensors;
        }
    }

    @Test @Config(shadows = {com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class, PadWithSensors.class})
    public void theControllersGyroscopeAndMotorsStopWhilePaused() {
        PadWithSensors.sensors = (android.hardware.SensorManager) RuntimeEnvironment.getApplication().getSystemService(android.content.Context.SENSOR_SERVICE);
        org.robolectric.shadows.ShadowSensorManager shadow = org.robolectric.Shadows.shadowOf(PadWithSensors.sensors);
        shadow.addSensor(org.robolectric.shadows.ShadowSensor.newInstance(android.hardware.Sensor.TYPE_GYROSCOPE));
        android.view.InputDevice pad = org.robolectric.shadows.ShadowInputDevice.makeInputDeviceNamed("Test gamepad");
        org.robolectric.util.ReflectionHelpers.setField(pad, "mId", 43);
        prefs().edit().putBoolean("checkbox_gamepad_motion_sensors", true).commit();
        open(null);
        controller.visible();
        settle();
        card().setRumbleDevice(pad);
        assertTrue("only for the part that shows it", shadow.getListeners().isEmpty());
        choose(ControllerPart.MOTION);
        assertEquals(1, shadow.getListeners().size());

        card().triggerRumblePreview();
        assertTrue(org.robolectric.util.ReflectionHelpers.<Long>getField(view(), "testUntil") > 0);
        ControllerStudioCardView card = card();
        ControllerPartView view = view();
        controller.pause();
        assertTrue("paused", shadow.getListeners().isEmpty());
        assertEquals(0L, (long) org.robolectric.util.ReflectionHelpers.<Long>getField(view, "testUntil"));
        // Nothing that arrives while it is paused brings it back.
        card.setPart(ControllerPart.STICKS);
        card.setPart(ControllerPart.MOTION);
        card.syncFromPreferences(prefs());
        assertTrue(shadow.getListeners().isEmpty());

        controller.resume();
        settle();
        assertEquals("back in front", 1, shadow.getListeners().size());
        controller.pause().stop();
        assertTrue(shadow.getListeners().isEmpty());
        controller.restart().start().resume();
    }

    @Test public void aStoredPartThisVersionDoesNotHaveIsTheFirstOne() {
        assertEquals(ControllerPart.STICKS, ControllerPart.at(-1));
        assertEquals(ControllerPart.STICKS, ControllerPart.at(ControllerPart.values().length));
        for (ControllerPart part : ControllerPart.values()) assertEquals(part, ControllerPart.at(part.ordinal()));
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
