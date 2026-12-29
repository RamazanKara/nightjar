package com.limelight.ui;

import android.app.Application;
import android.view.View;
import com.limelight.R;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.annotation.Config;
import static org.junit.Assert.*;

@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class)
public class ActionSheetTest {
    @Test @Config(qualifiers = "television")
    public void focusedTvTogglesHaveRoomForTheirRing() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            ActionSheet sheet = new ActionSheet(controller.get(), "Menu");
            var row = sheet.addToggleRow();
            var first = sheet.addToggle(row, R.drawable.ic_play, "Play", false);
            var second = sheet.addToggle(row, R.drawable.ic_settings, "Settings", false);
            sheet.show();
            row.measure(View.MeasureSpec.makeMeasureSpec(600, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(200, View.MeasureSpec.AT_MOST));
            row.layout(0, 0, 600, row.getMeasuredHeight());
            first.requestFocus();
            first.jumpDrawablesToCurrentState();
            android.content.res.Resources res = first.getResources();
            float ring = res.getDimension(R.dimen.glass_ring_gap) + res.getDimension(R.dimen.glass_ring_width);
            assertTrue("the ring stands outside the toggle, clear of the next one", second.getLeft() - first.getRight() > ring);
            assertTrue("and of the row's own edge", first.getLeft() >= ring && first.getTop() >= ring);
            assertFalse(row.getClipChildren());
            sheet.dismiss();
        }
    }

    /** On a TV the ring of the way back touched the page's title, and its arrow stood further in than the rows' icons. */
    @Test @Config(qualifiers = "w960dp-h540dp-television-xhdpi")
    public void theWayBackStartsWithTheRowsAndKeepsItsRingOffTheTitle() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            for (boolean large : new boolean[] {false, true}) {
                ActionSheet sheet = new ActionSheet(controller.get(), "Power");
                View row = sheet.addAction(R.drawable.ic_power, "Restart PC");
                sheet.setBackHandler(() -> { });
                if (large) sheet.sizeActionsForTelevision();
                sheet.show();
                var root = (android.view.ViewGroup) sheet.getWindow().getDecorView();
                root.measure(View.MeasureSpec.makeMeasureSpec(1920, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY));
                root.layout(0, 0, 1920, 1080);
                View back = sheet.findViewById(R.id.action_sheet_back);
                View title = ((android.view.ViewGroup) back.getParent()).getChildAt(1);
                android.graphics.Rect box = new android.graphics.Rect(0, 0, back.getWidth(), back.getHeight()),
                        first = new android.graphics.Rect(0, 0, row.getWidth(), row.getHeight());
                root.offsetDescendantRectToMyCoords(back, box);
                root.offsetDescendantRectToMyCoords(row, first);
                assertEquals("its box starts where the rows' do", first.left, box.left);
                int reach = PageMetrics.ringReach(back.getContext());
                assertTrue("the title is clear of the ring", title.getLeft() - back.getRight() >= reach + reach / 2);
                FocusRingReach.assertWhole(back);
                sheet.dismiss();
            }
        }
    }

    /** On a handheld the ring around a row that leads to another page was cut down to its corners: the row has a frame of its own. */
    @Test
    public void everyRowLetsItsRingOut() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            ActionSheet sheet = new ActionSheet(controller.get(), "Menu");
            View[] rows = {sheet.addAction(R.drawable.ic_play, "Play"), sheet.addPageAction(R.drawable.ic_settings, "Settings"),
                    sheet.addAction(sheet.addGroup(), R.drawable.ic_play, "In a group")};
            for (View row : rows) {
                for (var at = (android.view.ViewGroup) row.getParent(); !(at instanceof ActionSheet.StillScroll);
                     at = (android.view.ViewGroup) at.getParent()) {
                    assertFalse(at.getClipChildren());
                }
            }
            sheet.dismiss();
        }
    }

    /**
     * Emulator run, phone held upright: the stream menu's four toggles stacked into four full-width bars that took
     * half the screen. Too wide for one line, they form two columns of equal tiles; narrower still, they stack.
     */
    @Test @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    public void fourTogglesTooWideForOneLineFormTwoColumns() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            ActionSheet sheet = new ActionSheet(controller.get(), "Stream");
            var row = (ActionSheet.ToggleRow) sheet.addToggleRow();
            var buttons = new com.google.android.material.button.MaterialButton[] {
                    sheet.addToggle(row, R.drawable.ic_play, "System keyboard", false),
                    sheet.addToggle(row, R.drawable.ic_settings, "PC keyboard", false),
                    sheet.addToggle(row, R.drawable.ic_play, "Overlay", true),
                    sheet.addToggle(row, R.drawable.ic_settings, "Microphone", true)};
            sheet.show();
            float density = row.getResources().getDisplayMetrics().density;
            int width = Math.round(380 * density);
            row.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
            row.layout(0, 0, width, row.getMeasuredHeight());
            assertEquals(2, row.columns());
            assertEquals(buttons[0].getTop(), buttons[1].getTop());
            assertEquals(buttons[0].getWidth(), buttons[1].getWidth());
            assertTrue(buttons[1].getLeft() > buttons[0].getRight());
            assertTrue(buttons[2].getTop() > buttons[0].getBottom());
            assertEquals(buttons[0].getLeft(), buttons[2].getLeft());
            assertEquals(buttons[3].getRight(), buttons[1].getRight());
            assertTrue(row.getMeasuredHeight() >= buttons[3].getBottom());
            int wide = Math.round(900 * density);
            row.measure(View.MeasureSpec.makeMeasureSpec(wide, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
            assertEquals(4, row.columns());
            int narrow = Math.round(120 * density);
            row.measure(View.MeasureSpec.makeMeasureSpec(narrow, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
            assertEquals(1, row.columns());
            sheet.dismiss();
        }
    }

    @Test @Config(qualifiers = "television")
    public void tvMenuFocusFollowsTheRemoteAndClearsThePreviousRow() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            ActionSheet sheet = new ActionSheet(controller.get(), "Menu");
            var first = sheet.addAction(R.drawable.ic_play, "Play");
            var second = sheet.addAction(R.drawable.ic_settings, "Settings");
            sheet.show();
            first.requestFocus();
            assertTrue(glass(first).ringShown());
            second.requestFocus();
            assertFalse(glass(first).ringShown());
            assertTrue(glass(second).ringShown());
            assertEquals(R.style.TvSheetAnimation, sheet.getWindow().getAttributes().windowAnimations);
            sheet.dismiss();
        }
    }

    /**
     * TV run on a TCL C6K: the focused row of the PC menu grew 2.5 % and its left edge stood about 12 px out of line
     * with the rows under it. A row and a toggle take the ring and keep their size.
     */
    @Test @Config(qualifiers = "television")
    public void tvMenuRowsTakeTheRingWithoutZooming() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            ActionSheet sheet = new ActionSheet(controller.get(), "Menu");
            var row = sheet.addAction(R.drawable.ic_play, "Play");
            var page = sheet.addPageAction(R.drawable.ic_settings, "Settings");
            var toggles = sheet.addToggleRow();
            var toggle = sheet.addToggle(toggles, R.drawable.ic_play, "Toggle", false);
            sheet.show();
            for (var button : new com.google.android.material.button.MaterialButton[] {row, page}) {
                button.requestFocus();
                button.jumpDrawablesToCurrentState();
                assertTrue(button.isFocused());
                assertEquals(1f, button.getScaleX(), 0.001f);
                assertEquals(1f, button.getScaleY(), 0.001f);
                assertTrue(glass(button).ringShown());
            }
            toggle.requestFocus();
            toggle.jumpDrawablesToCurrentState();
            assertEquals(1f, toggle.getScaleX(), 0.001f);
            assertTrue(glass(toggle).ringShown());
            sheet.dismiss();
        }
    }

    /** High contrast keeps its thicker ring on a row, still without the zoom. */
    @Test @Config(qualifiers = "television")
    public void tvMenuRowsInHighContrastTakeTheThickRingWithoutZooming() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            controller.get().getTheme().applyStyle(R.style.ThemeOverlay_Nightjar_HighContrast, true);
            android.preference.PreferenceManager.getDefaultSharedPreferences(controller.get()).edit().putBoolean(AppTheme.HIGH_CONTRAST, true).commit();
            ActionSheet sheet = new ActionSheet(controller.get(), "Menu");
            var row = sheet.addAction(R.drawable.ic_play, "Play");
            sheet.addAction(R.drawable.ic_settings, "Settings");
            sheet.show();
            row.requestFocus();
            row.jumpDrawablesToCurrentState();
            assertEquals(1f, row.getScaleX(), 0.001f);
            assertTrue(glass(row).ringShown());
            assertEquals(4 * row.getResources().getDisplayMetrics().density, glass(row).ringWidth(), 0.001f);
            sheet.dismiss();
        }
    }

    private static GlassControlDrawable glass(View row) {
        return (GlassControlDrawable) row.getBackground();
    }

    /** A phone's focused row had a fill and no ring: it takes the ring every other control has, with no zoom. */
    @Test
    public void aPhonesFocusedRowTakesTheSameRingWithoutAZoom() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            ActionSheet sheet = new ActionSheet(controller.get(), "Menu");
            sheet.addAction(R.drawable.ic_play, "Play");
            var row = sheet.addAction(R.drawable.ic_settings, "Settings");
            sheet.show();
            assertFalse(glass(row).ringShown());
            row.requestFocus();
            row.jumpDrawablesToCurrentState();
            assertTrue(glass(row).ringShown());
            assertEquals(row.getResources().getDimension(R.dimen.glass_ring_width), glass(row).ringWidth(), 0.001f);
            assertEquals(1f, row.getScaleX(), 0.001f);
            sheet.dismiss();
        }
    }
    @Test @Config(qualifiers = "television")
    public void tvPageChangesStayVisibleWhenSystemAnimationsAreDisabled() {
        org.robolectric.util.ReflectionHelpers.callStaticMethod(android.animation.ValueAnimator.class, "setDurationScale",
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(float.class, 0f));
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            ActionSheet sheet = new ActionSheet(controller.get(), "Menu");
            sheet.addAction(R.drawable.ic_settings, "Settings");
            sheet.show();
            sheet.clearActions();
            var action = sheet.addAction(R.drawable.ic_play, "Play");
            sheet.focusFirstAction();
            org.robolectric.shadows.ShadowLooper.idleMainLooper(32, java.util.concurrent.TimeUnit.MILLISECONDS);
            View content = (View) action.getParent();
            assertEquals(1f, content.getAlpha(), 0.001f);
            assertEquals(0f, content.getTranslationY(), 0.001f);
            assertTrue(action.hasFocus());
            sheet.dismiss();
        } finally {
            org.robolectric.util.ReflectionHelpers.callStaticMethod(android.animation.ValueAnimator.class, "setDurationScale",
                    org.robolectric.util.ReflectionHelpers.ClassParameter.from(float.class, 1f));
        }
    }

    @Test @Config(qualifiers = "television")
    public void tvSafeAreaStaysInsideTheSheetInsteadOfLiftingItOffTheScreen() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup()) {
            ActionSheet sheet = new ActionSheet(controller.get(), "Menu");
            sheet.addAction(R.drawable.ic_settings, "Settings");
            sheet.show();
            View content = sheet.findViewById(android.R.id.content);
            assertEquals(0, content.getPaddingBottom());
            View body = org.robolectric.util.ReflectionHelpers.getField(sheet, "body");
            assertEquals(Math.round(24 * body.getResources().getDisplayMetrics().density), body.getPaddingBottom());
            sheet.dismiss();
        }
    }

    /**
     * Home's Hold OK options on a 1080p TV ran past the screen's bottom edge, the last row (Unpair) cut by it. A TV's sheet
     * is a rounded panel a gap clear of both edges; the rows scroll inside it.
     */
    @Test @Config(qualifiers = "w960dp-h540dp-land-television-xhdpi")
    public void aLongTvSheetFitsTheScreenWithAGapAboveAndBelow() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            ActionSheet sheet = new ActionSheet(controller.get(), "Living-room PC");
            for (int i = 0; i < 10; i++) sheet.addAction(R.drawable.ic_settings, "Action " + i);
            sheet.show();
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            View decor = sheet.getWindow().getDecorView();
            decor.measure(View.MeasureSpec.makeMeasureSpec(1920, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY));
            decor.layout(0, 0, 1920, 1080);
            View body = org.robolectric.util.ReflectionHelpers.getField(sheet, "body");
            int[] at = new int[2];
            body.getLocationInWindow(at);
            int gap = sheet.televisionGap();
            assertTrue("clear of the top: " + at[1], at[1] >= gap);
            assertTrue("clear of the bottom: " + (at[1] + body.getHeight()), at[1] + body.getHeight() <= 1080 - gap);
            assertTrue("rounded all round", body.getBackground() instanceof GlassPanelDrawable && body.getClipToOutline());
            assertNull(sheet.findViewById(com.google.android.material.R.id.design_bottom_sheet).getBackground());
            sheet.dismiss();
        }
    }

    /**
     * Review, day previews: a TV's PC menu drew near-black rows on its night glass, opened from a test screen that skipped
     * AppTheme. A TV's app screens are night in every theme (AppTheme.isDark) and so is its sheet's glass: by day, by night
     * and in high contrast its title, rows, icons and close read on that glass.
     */
    @Test @Config(qualifiers = "w960dp-h540dp-land-television-notnight-xhdpi")
    public void aTvSheetReadsOnItsGlassByDay() {
        tvSheetReadsOnItsGlass();
    }

    @Test @Config(qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
    public void aTvSheetReadsOnItsGlassByNight() {
        tvSheetReadsOnItsGlass();
    }

    @Test @Config(qualifiers = "w960dp-h540dp-land-television-notnight-xhdpi")
    public void aTvSheetReadsOnItsGlassInHighContrast() {
        android.preference.PreferenceManager.getDefaultSharedPreferences(org.robolectric.RuntimeEnvironment.getApplication())
                .edit().putBoolean(AppTheme.HIGH_CONTRAST, true).commit();
        tvSheetReadsOnItsGlass();
    }

    private static void tvSheetReadsOnItsGlass() {
        try (var controller = Robolectric.buildActivity(AppThemeTest.Screen.class).setup().visible()) {
            ActionSheet sheet = new ActionSheet(controller.get(), "homepc");
            sheet.addAction(R.drawable.ic_lock, "Pair");
            sheet.addAction(R.drawable.ic_settings, "PC settings");
            sheet.addDivider();
            sheet.addDestructiveAction(R.drawable.ic_delete, "Remove PC");
            sheet.show();
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            android.view.ViewGroup frame = sheet.findViewById(com.google.android.material.R.id.design_bottom_sheet);
            android.view.ViewGroup body = (android.view.ViewGroup) frame.getChildAt(0);
            assertTrue(body.getBackground() instanceof GlassPanelDrawable);
            int glass = ((GlassPanelDrawable) body.getBackground()).fillColor();
            java.util.List<String> read = new java.util.ArrayList<>();
            assertReads(body, glass, read);
            assertTrue("the title, three rows with their icons and the close: " + read, read.size() >= 8);
            sheet.dismiss();
        }
    }

    /** Every shown word reads at 4.5:1 on the glass, and every icon at 3:1. */
    private static void assertReads(View view, int glass, java.util.List<String> read) {
        if (view.getVisibility() != View.VISIBLE) return;
        if (view instanceof com.google.android.material.button.MaterialButton) {
            var button = (com.google.android.material.button.MaterialButton) view;
            if (button.getIcon() != null && button.getIconTint() != null) {
                assertContrast(button.getText() + " icon", button.getIconTint().getColorForState(button.getDrawableState(), 0),
                        glass, 3.0, read);
            }
        }
        if (view instanceof android.widget.TextView) {
            var text = (android.widget.TextView) view;
            if (text.getText().length() > 0) assertContrast(text.getText().toString(), text.getCurrentTextColor(), glass, 4.5, read);
        } else if (view instanceof android.widget.ImageView && ((android.widget.ImageView) view).getImageTintList() != null) {
            var image = (android.widget.ImageView) view;
            assertContrast(String.valueOf(image.getContentDescription()),
                    image.getImageTintList().getColorForState(image.getDrawableState(), 0), glass, 3.0, read);
        }
        if (!(view instanceof android.view.ViewGroup)) return;
        android.view.ViewGroup group = (android.view.ViewGroup) view;
        for (int i = 0; i < group.getChildCount(); i++) assertReads(group.getChildAt(i), glass, read);
    }

    private static void assertContrast(String what, int ink, int glass, double minimum, java.util.List<String> read) {
        int opaqueGlass = androidx.core.graphics.ColorUtils.compositeColors(glass, 0xFF000000);
        double ratio = androidx.core.graphics.ColorUtils.calculateContrast(
                androidx.core.graphics.ColorUtils.compositeColors(ink, opaqueGlass), opaqueGlass);
        assertTrue(String.format(java.util.Locale.ROOT, "%s: %.2f:1 is under %.1f:1", what, ratio, minimum), ratio >= minimum);
        read.add(what);
    }

    /**
     * On the real TV focus reaching the stream menu's Bitrate slid the tiles under the head although Bitrate was wholly in
     * view: the platform's scroll keeps a focused row clear of the fading edge too. A row in view stays put; one out of view
     * is still brought in.
     */
    @Test
    public void aFocusedRowInViewDoesNotScrollTheSheet() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            android.content.Context context = controller.get();
            ActionSheet.StillScroll scroll = new ActionSheet.StillScroll(context);
            scroll.setVerticalFadingEdgeEnabled(true);
            scroll.setFadingEdgeLength(48);
            android.widget.LinearLayout rows = new android.widget.LinearLayout(context);
            rows.setOrientation(android.widget.LinearLayout.VERTICAL);
            View[] row = new View[4];
            for (int i = 0; i < row.length; i++) {
                row[i] = new View(context);
                row[i].setFocusable(true);
                rows.addView(row[i], new android.widget.LinearLayout.LayoutParams(100, 100));
            }
            scroll.addView(rows);
            controller.get().setContentView(scroll, new android.view.ViewGroup.LayoutParams(100, 340));
            scroll.measure(View.MeasureSpec.makeMeasureSpec(100, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(340, View.MeasureSpec.EXACTLY));
            scroll.layout(0, 0, 100, 340);
            assertTrue(row[0].requestFocus());
            assertTrue(row[2].requestFocus());
            assertEquals("row 3 ends at 300 of 340: in view, though in the fading edge", 0, scroll.getScrollY());
            assertTrue(row[3].requestFocus());
            assertTrue("row 4 is brought in", scroll.getScrollY() > 0);
        }
    }

    /** nightjar#445: a row in view stood with its ring in the fade, or half outside the scroll. */
    @Test
    public void theRingOfTheRowKeysAreOnIsNeverFadedOrCut() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            android.content.Context context = controller.get();
            ActionSheet.StillScroll scroll = new ActionSheet.StillScroll(context);
            scroll.setVerticalFadingEdgeEnabled(true);
            scroll.setFadingEdgeLength(48);
            android.widget.LinearLayout rows = new android.widget.LinearLayout(context);
            rows.setOrientation(android.widget.LinearLayout.VERTICAL);
            View[] row = new View[6];
            for (int i = 0; i < row.length; i++) {
                row[i] = new View(context);
                row[i].setFocusable(true);
                rows.addView(row[i], new android.widget.LinearLayout.LayoutParams(100, 100));
            }
            scroll.addView(rows);
            controller.get().setContentView(scroll, new android.view.ViewGroup.LayoutParams(100, 340));
            scroll.measure(View.MeasureSpec.makeMeasureSpec(100, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(340, View.MeasureSpec.EXACTLY));
            scroll.layout(0, 0, 100, 340);
            ControlCenterTest.byKeys(scroll);
            assertTrue(row[2].requestFocus());
            assertEquals("row 3 is in view and stays", 0, scroll.getScrollY());
            assertEquals("its ring is not faded", 0f, fade(scroll, "Bottom"), 0f);
            scroll.scrollTo(0, 100);
            assertEquals("away from the ring the top fades as ever", 1f, fade(scroll, "Top"), 0f);
            scroll.scrollTo(0, 190);
            assertEquals(0f, fade(scroll, "Top"), 0f);
            scroll.scrollTo(0, 0);
            android.graphics.Rect flush = new android.graphics.Rect(0, 240, 100, 340);
            assertTrue("a row flush with the edge is brought in for its ring",
                    scroll.computeScrollDeltaToGetChildRectOnScreen(flush) > 0);
        }
    }

    private static float fade(View scroll, String edge) {
        return org.robolectric.util.ReflectionHelpers.callInstanceMethod(scroll, "get" + edge + "FadingEdgeStrength");
    }

    @Test @Config(sdk = 35) public void navigationInsetsReachTheMaterialSheet() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup()) {
            ActionSheet sheet = new ActionSheet(controller.get(), "PC actions");
            sheet.addAction(R.drawable.ic_settings, "Last action");
            sheet.show();
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle();
            View decor = sheet.getWindow().getDecorView();
            decor.measure(View.MeasureSpec.makeMeasureSpec(786, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(1704, View.MeasureSpec.EXACTLY));
            decor.layout(0, 0, 786, 1704);
            var insets = new androidx.core.view.WindowInsetsCompat.Builder()
                    .setInsets(androidx.core.view.WindowInsetsCompat.Type.systemBars(),
                            androidx.core.graphics.Insets.of(0, 48, 0, 96)).build();
            androidx.core.view.ViewCompat.dispatchApplyWindowInsets(decor, insets);
            View surface = sheet.findViewById(com.google.android.material.R.id.design_bottom_sheet);
            assertEquals(96, surface.getPaddingBottom());
            // Repeated dispatch must not accumulate padding.
            androidx.core.view.ViewCompat.dispatchApplyWindowInsets(decor, insets);
            assertEquals(96, surface.getPaddingBottom());
            sheet.dismiss();
        }
    }

    @Test public void controllerBackAndEscapeDismissWithoutActivatingAnAction() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup()) {
            for (int key : new int[]{android.view.KeyEvent.KEYCODE_BUTTON_B, android.view.KeyEvent.KEYCODE_ESCAPE}) {
                ActionSheet sheet = new ActionSheet(controller.get(), "PC actions");
                boolean[] activated = {false};
                sheet.addAction(R.drawable.ic_settings, "Action").setOnClickListener(v -> activated[0] = true);
                sheet.show();
                sheet.dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_DOWN, key));
                sheet.dispatchKeyEvent(new android.view.KeyEvent(android.view.KeyEvent.ACTION_UP, key));
                assertFalse(sheet.isShowing());
                assertFalse(activated[0]);
            }
        }
    }

    /** Nightjar #81: a Y the sheet has nothing for must not come back as Space and press the focused action. */
    @Test public void aPadsYDoesNotPressTheFocusedAction() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup()) {
            ActionSheet sheet = new ActionSheet(controller.get(), "Stream");
            boolean[] activated = {false};
            sheet.addAction(R.drawable.ic_settings, "Action").setOnClickListener(v -> activated[0] = true);
            sheet.show();
            int y = android.view.KeyEvent.KEYCODE_BUTTON_Y;
            for (int action : new int[] {android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.ACTION_UP}) {
                assertTrue(sheet.dispatchKeyEvent(new android.view.KeyEvent(action, y)));
            }
            assertTrue(sheet.isShowing());
            assertFalse(activated[0]);
            sheet.dismiss();
        }
    }

    /** A pad's Disconnect in the stream menu must leave PCs knowing a pad chose it; a tap on the next sheet says touch again. */
    @Test public void aSheetRemembersTheInputThatDroveIt() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup()) {
            InputSource.remember(null);
            ActionSheet sheet = new ActionSheet(controller.get(), "Stream");
            sheet.addAction(R.drawable.ic_settings, "Disconnect");
            sheet.show();
            long now = android.os.SystemClock.uptimeMillis();
            sheet.dispatchKeyEvent(new android.view.KeyEvent(now, now, android.view.KeyEvent.ACTION_DOWN,
                    android.view.KeyEvent.KEYCODE_DPAD_DOWN, 0, 0, 0, 0, 0, android.view.InputDevice.SOURCE_GAMEPAD));
            assertEquals(InputSource.PAD, InputSource.last());
            // A key with no source (adb's) says nothing about the hand.
            sheet.dispatchKeyEvent(new android.view.KeyEvent(now, now, android.view.KeyEvent.ACTION_DOWN,
                    android.view.KeyEvent.KEYCODE_DPAD_DOWN, 0));
            assertEquals(InputSource.PAD, InputSource.last());

            android.view.MotionEvent down = android.view.MotionEvent.obtain(now, now, android.view.MotionEvent.ACTION_DOWN, 10, 10, 0);
            down.setSource(android.view.InputDevice.SOURCE_TOUCHSCREEN);
            sheet.dispatchTouchEvent(down);
            down.recycle();
            assertEquals(InputSource.NONE, InputSource.last());
            sheet.dismiss();
        } finally {
            InputSource.remember(null);
        }
    }

    @Test public void longMenusHaveAnAccessibleCloseOutsideTheScrollableActions() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup()) {
            var activity = controller.get();
            ActionSheet sheet = new ActionSheet(activity, "PC actions");
            var action = sheet.addAction(R.drawable.ic_settings, "A long translated menu action");
            for (int i = 0; i < 20; i++) sheet.addAction(R.drawable.ic_settings, "Action " + i);
            sheet.show();
            View close = sheet.findViewById(R.id.action_sheet_close);
            assertEquals(activity.getString(R.string.sheet_close), close.getContentDescription());
            assertNotSame(action.getParent(), close.getParent());
            assertTrue(action.getMaxLines() > 3);
            close.performClick();
            assertFalse(sheet.isShowing());
        }
    }

    private static ActionSheet panel(android.app.Activity activity) {
        // Its button is not on the screen, so the window places it.
        ActionSheet sheet = ActionSheet.under(activity, "Open World", new View(activity));
        sheet.setSubtitle("1440p · 144 FPS");
        for (int i = 0; i < 24; i++) sheet.addAction(R.drawable.ic_settings, "Row " + i);
        sheet.show();
        return sheet;
    }

    private static ActionSheet.PanelFrame layOut(ActionSheet sheet, int width, int height) {
        View decor = sheet.getWindow().getDecorView();
        decor.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY));
        decor.layout(0, 0, width, height);
        android.view.ViewGroup bottom = sheet.findViewById(com.google.android.material.R.id.design_bottom_sheet);
        return (ActionSheet.PanelFrame) bottom.getChildAt(0);
    }

    private static void tap(View view, float x, float y) {
        long now = android.os.SystemClock.uptimeMillis();
        for (int action : new int[] {android.view.MotionEvent.ACTION_DOWN, android.view.MotionEvent.ACTION_UP}) {
            android.view.MotionEvent event = android.view.MotionEvent.obtain(now, now, action, x, y, 0);
            view.dispatchTouchEvent(event);
            event.recycle();
        }
    }

    /** The design's 452 dp where there is room; two thirds of a landscape window at most, never under 360 dp. */
    @Test public void aPanelIsAsWideAsTheDesktopMenuWhereThereIsRoom() {
        assertEquals(904, ActionSheet.PanelFrame.panelWidth(1920, 1080, 16, 2f));
        assertEquals(678, ActionSheet.PanelFrame.panelWidth(1600, 720, 16, 1.5f));
        assertEquals(360, ActionSheet.PanelFrame.panelWidth(500, 400, 8, 1f));
        assertEquals("upright, the window's width less its margins", 688, ActionSheet.PanelFrame.panelWidth(720, 1600, 16, 2f));
    }

    /** A panel whose button is gone sits at the end edge in landscape with the page beside it, and a tap beside it closes it. */
    @Test @Config(qualifiers = "w960dp-h540dp-land")
    public void aPanelFloatsAtTheEndAndATapBesideItClosesIt() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            ActionSheet sheet = panel(controller.get());
            ActionSheet.PanelFrame frame = layOut(sheet, 960, 540);
            View body = frame.getChildAt(0);
            assertEquals(452, body.getWidth());
            assertEquals("docked at the end edge", frame.getWidth() - frame.getPaddingRight() - 12, body.getRight());
            assertTrue("the page shows beside it", body.getLeft() > 400);
            assertTrue("it stays inside the window", body.getTop() >= 0 && body.getBottom() <= 540);
            assertEquals(View.GONE, sheet.findViewById(R.id.action_sheet_close).getVisibility());
            assertEquals(View.VISIBLE, sheet.subtitle().getVisibility());

            tap(frame, body.getLeft() + 40, body.getTop() + 4);
            assertTrue("a tap on the panel's own surface keeps it", sheet.isShowing());
            tap(frame, 20, 270);
            assertFalse("a tap beside it closes it", sheet.isShowing());
        }
    }

    @Test @Config(qualifiers = "w400dp-h800dp-port")
    public void anUprightPanelIsCentred() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            ActionSheet sheet = panel(controller.get());
            View body = layOut(sheet, 400, 800).getChildAt(0);
            assertEquals(376, body.getWidth());
            assertEquals(12, body.getLeft());
            sheet.dismiss();
        }
    }

    /**
     * A phone held sideways: the ways out are a slim row of capsules, each on one line.
     */
    @Test @Config(qualifiers = "w800dp-h360dp-land")
    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    public void aShortWindowKeepsTheFooterSlim() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup().visible()) {
            var activity = controller.get();
            ActionSheet.FooterBar footer = new ActionSheet.FooterBar(activity, 6);
            ActionSheetRows.addFooterAction(activity, footer, R.drawable.ic_settings, "Disconnect", false, null, 8, true, false);
            ActionSheetRows.addFooterAction(activity, footer, R.drawable.ic_stop, "Quit game", true, null, 8, true, false);
            activity.setContentView(footer);
            footer.measure(View.MeasureSpec.makeMeasureSpec(420, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
            footer.layout(0, 0, 420, footer.getMeasuredHeight());
            View disconnect = footer.getChildAt(0), quit = footer.getChildAt(1);
            assertEquals("the ways out share a line", disconnect.getTop(), quit.getTop());
            assertEquals("side by side, as wide as each other", disconnect.getWidth(), quit.getWidth());
            float density = footer.getResources().getDisplayMetrics().density;
            assertTrue("the ways out are slim: " + quit.getHeight(), quit.getHeight() <= 44 * density);
            for (int i = 0; i < footer.getChildCount(); i++) {
                android.widget.TextView button = (android.widget.TextView) footer.getChildAt(i);
                assertNotNull("the icon sits beside the label", button.getCompoundDrawablesRelative()[0]);
                assertEquals("button " + i + " keeps its label whole", 0, button.getLayout().getEllipsisCount(0));
            }
        }
    }

    @Test public void otherSheetsStaySheets() {
        try (var controller = Robolectric.buildActivity(ToolbarIconTintTest.Screen.class).setup()) {
            ActionSheet sheet = new ActionSheet(controller.get(), "PC actions");
            sheet.show();
            assertFalse(sheet.isPanel());
            assertEquals(View.VISIBLE, sheet.findViewById(R.id.action_sheet_close).getVisibility());
            sheet.dismiss();
        }
    }

    @Test @Config(sdk = 30)
    public void sheetsHideTheSystemBarsOnlyOverAnImmersiveStream() {
        androidx.core.view.WindowInsetsCompat shown = new androidx.core.view.WindowInsetsCompat.Builder()
                .setVisible(androidx.core.view.WindowInsetsCompat.Type.statusBars(), true)
                .setVisible(androidx.core.view.WindowInsetsCompat.Type.navigationBars(), true)
                .setVisible(androidx.core.view.WindowInsetsCompat.Type.captionBar(), false).build();
        androidx.core.view.WindowInsetsCompat immersive = new androidx.core.view.WindowInsetsCompat.Builder()
                .setVisible(androidx.core.view.WindowInsetsCompat.Type.statusBars(), false)
                .setVisible(androidx.core.view.WindowInsetsCompat.Type.navigationBars(), false).build();
        // A phone never shows a caption bar; that must not read as "bars hidden" on the home screen.
        assertFalse(ActionSheet.hidesSystemBars(shown));
        assertTrue(ActionSheet.hidesSystemBars(immersive));
        assertFalse(ActionSheet.hidesSystemBars(null));
    }
}
