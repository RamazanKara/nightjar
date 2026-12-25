package com.limelight.preferences;

import android.app.Activity;
import android.app.Application;

import com.limelight.R;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import static org.junit.Assert.*;

/** Scrolled, a settings list fades out at its top as it does into the page's foot (Nightjar #61), never cut off under the title. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class)
public class GroupedListViewTest {
    /** nightjar#445: coming from touch, and on a tall row, the row keys are on stood with its ring in the fade. */
    @Test
    public void theRowKeysAreOnComesClearOfTheFadeWithItsRing() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            activity.setTheme(R.style.StreamTheme);
            GroupedListView list = new GroupedListView(activity);
            String[] rows = new String[30];
            java.util.Arrays.fill(rows, "Row");
            list.setAdapter(new android.widget.ArrayAdapter<>(activity, android.R.layout.simple_list_item_1, rows));
            activity.setContentView(list, new android.view.ViewGroup.LayoutParams(600, 600));
            layOut(list);
            Object root = org.robolectric.util.ReflectionHelpers.callInstanceMethod(list.getRootView(), "getViewRootImpl");
            org.robolectric.util.ReflectionHelpers.callInstanceMethod(root, "ensureTouchMode",
                    org.robolectric.util.ReflectionHelpers.ClassParameter.from(boolean.class, false));
            assertTrue(list.requestFocus());
            // Selected flush with the top edge, as the platform leaves it.
            list.setSelectionFromTop(10, 0);
            layOut(list);
            list.draw(new android.graphics.Canvas(android.graphics.Bitmap.createBitmap(600, 600, android.graphics.Bitmap.Config.ARGB_8888)));
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            android.view.View row = list.getSelectedView();
            int clear = list.getListPaddingTop() + list.getVerticalFadingEdgeLength() + com.limelight.ui.PageMetrics.ringReach(activity);
            assertTrue("row at " + row.getTop() + ", clear from " + clear, row.getTop() >= clear);
        }
    }

    private static void layOut(android.view.View view) {
        view.measure(android.view.View.MeasureSpec.makeMeasureSpec(600, android.view.View.MeasureSpec.EXACTLY),
                android.view.View.MeasureSpec.makeMeasureSpec(600, android.view.View.MeasureSpec.EXACTLY));
        view.layout(0, 0, 600, 600);
    }

    @Test
    public void theTopFadesAndTheBottomIsLeftToThePage() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup()) {
            Activity activity = controller.get();
            activity.setTheme(R.style.StreamTheme);
            GroupedListView list = new GroupedListView(activity);
            assertTrue(list.isVerticalFadingEdgeEnabled());
            assertEquals(activity.getResources().getDimensionPixelSize(R.dimen.settings_top_fade), list.getVerticalFadingEdgeLength());
            assertEquals(0f, list.getBottomFadingEdgeStrength(), 0f);
        }
    }

    /** A list of fixed rows, 100 high, that a test changes. */
    private static final class Rows extends android.widget.ArrayAdapter<String> {
        /** Every row is a new view at each change, as preferences with a layout of their own are. */
        boolean fresh;

        Rows(Activity activity, java.util.List<String> rows) {
            super(activity, android.R.layout.simple_list_item_1, rows);
        }

        @Override
        public android.view.View getView(int position, android.view.View old, android.view.ViewGroup parent) {
            android.widget.TextView row = (android.widget.TextView) super.getView(position, fresh ? null : old, parent);
            row.setHeight(100);
            return row;
        }
    }

    private interface Step {
        void run(Activity activity, GroupedListView list, Rows rows);
    }

    private static void withList(int count, Step step) {
        // Frames come with the clock, one for each step (frames()): left alone, Robolectric runs a motion to its end at once.
        org.robolectric.shadows.ShadowChoreographer.setPaused(true);
        org.robolectric.shadows.ShadowChoreographer.setFrameDelay(java.time.Duration.ofMillis(15));
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            activity.setTheme(R.style.StreamTheme);
            GroupedListView list = new GroupedListView(activity);
            java.util.List<String> names = new java.util.ArrayList<>();
            for (int i = 0; i < count; i++) names.add("Row " + i);
            Rows rows = new Rows(activity, names);
            list.setAdapter(rows);
            activity.setContentView(list, new android.view.ViewGroup.LayoutParams(600, 600));
            frames(2);
            frame(list);
            step.run(activity, list, rows);
        }
    }

    /** One frame up to where it would draw. */
    private static void frame(GroupedListView list) {
        layOut(list);
        list.getViewTreeObserver().dispatchOnPreDraw();
    }

    private static android.view.View row(GroupedListView list, String name) {
        for (int i = 0; i < list.getChildCount(); i++) {
            if (name.contentEquals(((android.widget.TextView) list.getChildAt(i)).getText())) return list.getChildAt(i);
        }
        throw new AssertionError(name + " is not on screen");
    }

    private static void frames(int count) {
        for (int i = 0; i < count; i++) {
            org.robolectric.shadows.ShadowLooper.idleMainLooper(15, java.util.concurrent.TimeUnit.MILLISECONDS);
        }
    }

    private static void settle() {
        frames(60);
    }

    @Test
    public void rowsMakeRoomForANewOneFromWhereTheyStood() {
        withList(4, (activity, list, rows) -> {
            int second = row(list, "Row 1").getTop();
            rows.insert("New", 1);
            frame(list);
            assertEquals("starts where it was", second, row(list, "Row 1").getY(), 1f);
            assertTrue("laid out at its new place at once", row(list, "Row 1").getTop() > second);
            assertEquals(0f, row(list, "New").getAlpha(), 0.01f);
            assertEquals("above it nothing moves", 0f, row(list, "Row 0").getTranslationY(), 0f);
            settle();
            assertEquals(0f, row(list, "Row 1").getTranslationY(), 0f);
            assertEquals(1f, row(list, "New").getAlpha(), 0f);
        });
    }

    @Test
    public void rowsCloseUpWhenOneLeavesAndAChangeOnTheWayStartsFromTheScreen() {
        withList(9, (activity, list, rows) -> {
            int third = row(list, "Row 2").getTop();
            rows.remove("Row 1");
            frame(list);
            assertEquals(third, row(list, "Row 2").getY(), 1f);
            android.view.View last = list.getChildAt(list.getChildCount() - 1);
            assertTrue("one that comes in from below glides along", last.getTranslationY() > 0f);
            list.draw(new android.graphics.Canvas(android.graphics.Bitmap.createBitmap(600, 600, android.graphics.Bitmap.Config.ARGB_8888)));
            rows.insert("Row 1", 1);
            frame(list);
            assertEquals("back from where it is", third, row(list, "Row 2").getY(), 1f);
            settle();
            for (int i = 0; i < list.getChildCount(); i++) {
                assertEquals(0f, list.getChildAt(i).getTranslationY(), 0f);
                assertEquals(1f, list.getChildAt(i).getAlpha(), 0f);
            }
        });
    }

    @Test
    public void nothingMovesUnderReduceMotionOrWhenAnotherPageOpens() {
        withList(4, (activity, list, rows) -> {
            java.util.List<String> other = new java.util.ArrayList<>(java.util.Arrays.asList("A", "Row 1", "B"));
            list.setAdapter(new Rows(activity, other));
            frame(list);
            assertEquals(1f, row(list, "A").getAlpha(), 0f);
            assertEquals(0f, row(list, "Row 1").getTranslationY(), 0f);
            android.preference.PreferenceManager.getDefaultSharedPreferences(activity).edit()
                    .putString(com.limelight.ui.Motion.REDUCE_MOTION, com.limelight.ui.Motion.REDUCE).commit();
            ((Rows) list.getAdapter()).insert("New", 0);
            frame(list);
            assertEquals(1f, row(list, "New").getAlpha(), 0f);
            assertEquals(0f, row(list, "Row 1").getTranslationY(), 0f);
        });
    }

    /** The list's last row leaves: what ends the list ends where it did, and comes in with the rest. */
    @Test
    public void theFootOfTheListComesInWithTheRows() {
        withList(3, (activity, list, rows) -> {
            RowMotion motion = motion(list);
            int height = row(list, "Row 2").getHeight();
            rows.remove("Row 2");
            frame(list);
            assertEquals(height + list.getDividerHeight(), motion.footShift(), 1f);
            settle();
            assertEquals(0f, motion.footShift(), 0f);
            rows.add("New");
            frame(list);
            assertEquals(-height - list.getDividerHeight(), motion.footShift(), 1f);
            assertTrue(motion.arriving(row(list, "New")));
            assertFalse(motion.arriving(row(list, "Row 1")));
        });
    }

    private static RowMotion motion(GroupedListView list) {
        return org.robolectric.util.ReflectionHelpers.getField(list, "motion");
    }

    private static int gone(GroupedListView list) {
        return ((java.util.List<?>) org.robolectric.util.ReflectionHelpers.getField(motion(list), "gone")).size();
    }

    /** Profiles, the PIN lock and a PC's page build their rows anew: the same settings are the same rows. */
    @Test
    public void aPageThatBuildsItsRowsAnewMovesOnlyWhatChanged() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            activity.setTheme(R.style.StreamTheme);
            java.util.List<android.preference.Preference> items = new java.util.ArrayList<>(settings(activity, "a", "b", "c"));
            GroupedListView list = new GroupedListView(activity);
            var adapter = new android.widget.ArrayAdapter<android.preference.Preference>(activity,
                    android.R.layout.simple_list_item_1, items);
            list.setAdapter(adapter);
            activity.setContentView(list, new android.view.ViewGroup.LayoutParams(600, 600));
            frame(list);
            items.clear();
            items.addAll(settings(activity, "a", "b", "c"));
            adapter.notifyDataSetChanged();
            frame(list);
            for (int i = 0; i < 3; i++) assertEquals(1f, list.getChildAt(i).getAlpha(), 0f);
            assertEquals(0, gone(list));
            items.clear();
            items.addAll(settings(activity, "a", "new", "b", "c"));
            adapter.notifyDataSetChanged();
            frame(list);
            assertEquals(0f, list.getChildAt(1).getAlpha(), 0.01f);
            assertTrue(list.getChildAt(2).getTranslationY() < 0f && list.getChildAt(2).getAlpha() == 1f);
        }
    }

    private static java.util.List<android.preference.Preference> settings(Activity activity, String... keys) {
        java.util.List<android.preference.Preference> settings = new java.util.ArrayList<>();
        for (String key : keys) {
            android.preference.Preference setting = new android.preference.Preference(activity);
            setting.setKey(key);
            setting.setTitle(key);
            settings.add(setting);
        }
        return settings;
    }

    @Test
    public void scrollingEndsTheMotionAndLeavesNoRowMoved() {
        withList(30, (activity, list, rows) -> {
            rows.remove("Row 1");
            frame(list);
            assertEquals("the row that left fades", 1, gone(list));
            partOfTheWay(list);
            list.scrollListBy(250);
            frames(2);
            assertEquals(0, gone(list));
            for (int i = 0; i < list.getChildCount(); i++) {
                assertEquals(0f, list.getChildAt(i).getTranslationY(), 0f);
                assertEquals(1f, list.getChildAt(i).getAlpha(), 0f);
            }
        });
    }

    /** A few frames into a motion that is far from its end. */
    private static void partOfTheWay(GroupedListView list) {
        frames(4);
        float progress = org.robolectric.util.ReflectionHelpers.getField(motion(list), "progress");
        assertTrue("on its way: " + progress, progress > 0.01f && progress < 0.45f);
    }

    @Test
    public void aRowThatStillFadesOutGoesOnFadingOrComesBackFromThere() {
        withList(5, (activity, list, rows) -> {
            rows.remove("Row 1");
            frame(list);
            partOfTheWay(list);
            rows.remove("Row 3");
            frame(list);
            assertEquals("both fade", 2, gone(list));
            rows.insert("Row 1", 1);
            frame(list);
            assertEquals(1, gone(list));
            float alpha = row(list, "Row 1").getAlpha();
            assertTrue("half faded, not gone: " + alpha, alpha > 0.05f && alpha < 0.99f);
            settle();
            assertEquals(1f, row(list, "Row 1").getAlpha(), 0f);
        });
    }

    /** A new value during a motion makes a settings list build its rows anew: they go on from where they are. */
    @Test
    public void aNewValueOnTheWayDoesNotMakeTheRowsJump() {
        withList(4, (activity, list, rows) -> {
            rows.fresh = true;
            rows.insert("New", 1);
            frame(list);
            partOfTheWay(list);
            android.view.View old = row(list, "Row 1");
            float y = old.getY(), foot = motion(list).footShift();
            assertTrue(old.getTranslationY() < -1f && foot < -1f);
            rows.notifyDataSetChanged();
            frame(list);
            assertNotSame(old, row(list, "Row 1"));
            assertEquals(y, row(list, "Row 1").getY(), 1f);
            assertEquals("the card ends with its last row", foot, motion(list).footShift(), 1f);
            settle();
            assertEquals(0f, row(list, "Row 1").getTranslationY(), 0f);
        });
    }

    /** The same where the last row left or is new, so that no row carries the card's end, and for rows on their way past the foot. */
    @Test
    public void aNewValueOnTheWayKeepsTheFootAndTheRowsPushedPastIt() {
        withList(3, (activity, list, rows) -> {
            for (Runnable change : new Runnable[] {() -> rows.remove("Row 2"), () -> rows.add("New")}) {
                change.run();
                frame(list);
                partOfTheWay(list);
                float foot = motion(list).footShift();
                assertTrue("on its way: " + foot, Math.abs(foot) > 1f);
                rows.notifyDataSetChanged();
                frame(list);
                assertEquals(foot, motion(list).footShift(), 1f);
                settle();
                assertEquals(0f, motion(list).footShift(), 0f);
            }
        });
        withList(30, (activity, list, rows) -> {
            rows.insert("New", 1);
            frame(list);
            int pushed = gone(list);
            assertTrue("a row leaves past the foot", pushed > 0);
            partOfTheWay(list);
            rows.notifyDataSetChanged();
            frame(list);
            assertEquals(pushed, gone(list));
            settle();
            assertEquals(0, gone(list));
        });
    }

    @Test
    public void theFrameAMotionStartsInIsNotShownAndAnEmptiedListIsFine() {
        withList(4, (activity, list, rows) -> {
            rows.remove("Row 1");
            layOut(list);
            assertTrue(list.getViewTreeObserver().dispatchOnPreDraw());
            assertFalse(list.getViewTreeObserver().dispatchOnPreDraw());
            settle();
            rows.clear();
            list.setVisibility(android.view.View.VISIBLE);
            frame(list);
            assertEquals(0, gone(list));
        });
    }

    @Test
    public void aListThatGoesAwayForgetsAChangeThatWaits() {
        withList(4, (activity, list, rows) -> {
            rows.remove("Row 1");
            assertNotNull(org.robolectric.util.ReflectionHelpers.getField(motion(list), "waiting"));
            ((android.view.ViewGroup) list.getParent()).removeView(list);
            assertNull(org.robolectric.util.ReflectionHelpers.getField(motion(list), "waiting"));
            assertNull(org.robolectric.util.ReflectionHelpers.getField(motion(list), "before"));
        });
    }

    /** A press or the ring of a row that glides is drawn on the row, not where it will stand. */
    @Test
    public void thePressGoesWithItsRow() {
        withList(4, (activity, list, rows) -> {
            float[] moved = {0f}, drawnAt = {Float.NaN};
            list.setSelector(new android.graphics.drawable.ColorDrawable(0xff00ff00) {
                @Override public void draw(android.graphics.Canvas canvas) {
                    drawnAt[0] = getBounds().top + moved[0];
                }
            });
            rows.insert("New", 0);
            frame(list);
            android.view.View row = row(list, "Row 1");
            assertTrue(row.getTranslationY() < 0f);
            android.graphics.drawable.Drawable selector = list.getSelector();
            selector.setBounds(0, row.getTop(), 600, row.getBottom());
            selector.draw(new android.graphics.Canvas() {
                @Override public void translate(float dx, float dy) {
                    moved[0] += dy;
                }
            });
            assertEquals(row.getY(), drawnAt[0], 0.5f);
            assertEquals("the canvas is as it was", 0f, moved[0], 0f);
        });
    }

    /** The fold's press and a list's choice are felt; a stream on screen silences both (HapticsFeedbackTest). */
    @Test
    public void aFoldAndAChoiceAreFelt() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup().visible()) {
            Activity activity = controller.get();
            activity.setTheme(R.style.StreamTheme);
            int felt = com.limelight.ui.HapticsForTests.toggle();
            FoldPreference fold = new FoldPreference(activity, null);
            android.view.View row = fold.getView(null, new android.widget.FrameLayout(activity));
            fold.onClick();
            assertEquals(felt, org.robolectric.Shadows.shadowOf(row).lastHapticFeedbackPerformed());

            int[] chosen = {-1};
            var dialog = new com.limelight.ui.NavigationDialogBuilder(activity)
                    .setSingleChoiceItems(new String[] {"A", "B"}, 0, (shown, which) -> chosen[0] = which).create();
            dialog.show();
            android.widget.ListView choices = dialog.getListView();
            choices.performItemClick(null, 1, 1);
            assertEquals(1, chosen[0]);
            assertEquals(felt, org.robolectric.Shadows.shadowOf(choices).lastHapticFeedbackPerformed());
            dialog.dismiss();
        }
    }
}
