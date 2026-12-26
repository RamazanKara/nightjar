package com.limelight.preferences;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNotSame;
import static org.junit.Assert.assertSame;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Application;
import android.graphics.drawable.Drawable;
import android.preference.Preference;
import android.preference.PreferenceManager;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ListView;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;

import com.limelight.R;
import com.limelight.ui.TvScreensPreviewTest;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowLooper;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.TimeUnit;

/**
 * TV Settings' rail under the D-pad (nightjar#7, reported by @VirtualGIT20): each Up or Down press moves exactly one
 * row, Presets included, and the ring and the shown section agree on the section rows.
 */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, qualifiers = "w960dp-h540dp-land-television-xhdpi",
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
// Real text metrics: the rows' heights decide whether the list moves its selection or scrolls inside a row.
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class TvSettingsFocusTest {
    /** These tests walk the whole list of sections: More settings is open, as for a user who chose it. */
    @org.junit.Before
    public void openMoreSettings() {
        StreamSettings.rememberRail(org.robolectric.RuntimeEnvironment.getApplication(), true);
    }

    private ActivityController<StreamSettings> controller;

    @After
    public void tearDown() {
        if (controller != null) controller.pause().stop().destroy();
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit().clear().commit();
    }

    private StreamSettings open() {
        controller = Robolectric.buildActivity(StreamSettings.class).setup().visible();
        StreamSettings screen = controller.get();
        // A TV has no touch mode; Robolectric starts in it, where the D-pad would not move a list's selection.
        TvScreensPreviewTest.leaveTouchMode(screen);
        settle(screen);
        return screen;
    }

    private static void settle(StreamSettings screen) {
        ShadowLooper.idleMainLooper(300, TimeUnit.MILLISECONDS);
        screen.getFragmentManager().executePendingTransactions();
        View root = screen.getWindow().getDecorView();
        int width = screen.getResources().getDisplayMetrics().widthPixels;
        int height = screen.getResources().getDisplayMetrics().heightPixels;
        root.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY));
        root.layout(0, 0, width, height);
        // A device draws after every layout, and its pre-draw pass may still move a list (SettingsRail.snapTopRow);
        // this manual layout has no frame after it, so run that pass here until a frame would draw. A device measures
        // before it lays out again, which reads a padding the pass changed.
        for (int i = 0; i < 5 && root.getViewTreeObserver().dispatchOnPreDraw(); i++) {
            root.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY));
            root.layout(0, 0, width, height);
        }
        ShadowLooper.idleMainLooper(300, TimeUnit.MILLISECONDS);
    }

    private static ListView sections(StreamSettings screen) {
        return (ListView) screen.getFragmentManager().findFragmentById(R.id.settings_sections).getView()
                .findViewById(android.R.id.list);
    }

    private static String keyAt(ListView list, int position) {
        Object item = position < 0 ? null : list.getItemAtPosition(position);
        return item instanceof Preference ? ((Preference) item).getKey() : null;
    }

    private static void press(StreamSettings screen, int keyCode) {
        TvScreensPreviewTest.key(screen, keyCode);
        settle(screen);
    }

    @Test
    public void theStudiosTestButtonIsReachedAndOpenedWithTheDpad() {
        StreamSettings screen = open();
        SettingsStructureTest.open(screen, StreamSettings.CONTROLLER_SECTION);
        settle(screen);
        ListView rows = screen.getFragmentManager().findFragmentById(R.id.stream_settings).getView().findViewById(android.R.id.list);
        screen.focusContentPane(rows);
        settle(screen);
        View test = screen.findViewById(R.id.controller_studio_test), rumble = screen.findViewById(R.id.controller_studio_rumble_test);
        for (int i = 0; i < 3 && !test.hasFocus() && !rumble.hasFocus(); i++) press(screen, KeyEvent.KEYCODE_DPAD_UP);
        assertTrue("Up from the rows reaches the card", test.hasFocus() || rumble.hasFocus());
        if (test.hasFocus()) press(screen, KeyEvent.KEYCODE_DPAD_RIGHT);
        assertTrue(rumble.hasFocus());
        press(screen, KeyEvent.KEYCODE_DPAD_LEFT);
        assertTrue("Left stays in the card", test.hasFocus());
        press(screen, KeyEvent.KEYCODE_DPAD_CENTER);
        android.content.Intent opened = org.robolectric.Shadows.shadowOf(screen).getNextStartedActivity();
        assertNotNull(opened);
        assertEquals(ControllerTestActivity.class.getName(), opened.getComponent().getClassName());
        assertTrue(opened.getBooleanExtra(ControllerTestMode.EXTRA_NOW, false));
        press(screen, KeyEvent.KEYCODE_DPAD_LEFT);
        assertTrue("and from the left button to the sections", sections(screen).hasFocus());
    }

    @Test
    public void everyDownPressMovesTheRailOneRowPresetsIncluded() {
        StreamSettings screen = open();
        ListView list = sections(screen);
        assertTrue("the rail has the first focus", list.hasFocus());
        // The rail opens on Essentials at the top of the list across all form factors; Down goes through the rows in order.
        int start = list.getSelectedItemPosition();
        assertEquals("essentials", keyAt(list, start));
        assertEquals(0, list.getFirstVisiblePosition());
        assertEquals(list.getListPaddingTop(), list.getChildAt(0).getTop());
        List<String> visited = new ArrayList<>();
        visited.add(keyAt(list, list.getSelectedItemPosition()));
        for (int i = 1; i < list.getCount(); i++) {
            int before = list.getSelectedItemPosition();
            press(screen, KeyEvent.KEYCODE_DPAD_DOWN);
            assertEquals("Down from " + keyAt(list, before) + " moves one row", before + 1, list.getSelectedItemPosition());
            assertTrue(list.hasFocus());
            visited.add(keyAt(list, list.getSelectedItemPosition()));
        }
        // Debug only on request (Show debug settings).
        assertEquals(Arrays.asList("essentials", "simple", "controller", "input", "audio", "app", "more_sections", "stream_presets", "stream_profiles", "video", "display",
                "streaming", "advanced"), visited);
        for (int i = list.getCount() - 2; i >= 0; i--) {
            press(screen, KeyEvent.KEYCODE_DPAD_UP);
            assertEquals("Up moves one row", i, list.getSelectedItemPosition());
        }
    }

    private static String shownSection(StreamSettings screen) {
        return screen.getFragmentManager().findFragmentById(R.id.stream_settings).getArguments().getString("section");
    }

    /**
     * The list a TV shows first, More settings folded: Down from App lands on More settings, the last row; Select
     * unfolds the rest under it and focus stays, so Down walks into what it unfolded.
     */
    @Test
    public void foldedDownFromAppReachesMoreSettingsAndSelectUnfoldsUnderIt() {
        StreamSettings.rememberRail(RuntimeEnvironment.getApplication(), false);
        StreamSettings screen = open();
        ListView list = sections(screen);
        assertEquals(7, list.getCount());
        assertEquals("essentials", keyAt(list, list.getSelectedItemPosition()));
        goToRow(screen, "app");
        press(screen, KeyEvent.KEYCODE_DPAD_DOWN);
        assertEquals(StreamSettings.RAIL_MORE_KEY, keyAt(list, list.getSelectedItemPosition()));
        press(screen, KeyEvent.KEYCODE_DPAD_DOWN);
        assertEquals("More settings is the last row while folded", StreamSettings.RAIL_MORE_KEY,
                keyAt(list, list.getSelectedItemPosition()));
        assertTrue(list.hasFocus());

        press(screen, KeyEvent.KEYCODE_DPAD_CENTER);
        // The presets, Profiles and four sections; Debug only on request.
        assertEquals(13, list.getCount());
        assertTrue("focus stays in the rail", list.hasFocus());
        assertEquals("and on the row that was pressed", StreamSettings.RAIL_MORE_KEY, keyAt(list, list.getSelectedItemPosition()));
        press(screen, KeyEvent.KEYCODE_DPAD_DOWN);
        assertEquals("stream_presets", keyAt(list, list.getSelectedItemPosition()));
        assertTrue(list.hasFocus());
    }

    /** Folding while a section behind the fold is shown: the pane goes back to Essentials, and focus stays on More settings. */
    @Test
    public void foldingWhileVideoShowsReturnsToControlsWithFocusOnMoreSettings() {
        StreamSettings.rememberRail(RuntimeEnvironment.getApplication(), false);
        StreamSettings screen = open();
        ListView list = sections(screen);
        goToRow(screen, StreamSettings.RAIL_MORE_KEY);
        press(screen, KeyEvent.KEYCODE_DPAD_CENTER);
        goToRow(screen, "video");
        // The pane follows the selected row after its pause.
        ShadowLooper.idleMainLooper(1, TimeUnit.SECONDS);
        settle(screen);
        assertEquals("video", shownSection(screen));
        goToRow(screen, StreamSettings.RAIL_MORE_KEY);
        ShadowLooper.idleMainLooper(1, TimeUnit.SECONDS);
        settle(screen);
        assertEquals("More settings has no page: the pane keeps Video", "video", shownSection(screen));

        press(screen, KeyEvent.KEYCODE_DPAD_CENTER);
        ShadowLooper.idleMainLooper(1, TimeUnit.SECONDS);
        settle(screen);
        assertEquals(7, list.getCount());
        assertEquals("essentials", shownSection(screen));
        assertTrue("focus stays in the rail", list.hasFocus());
        assertEquals(StreamSettings.RAIL_MORE_KEY, keyAt(list, list.getSelectedItemPosition()));
        assertEquals("the pill is on the section shown", "essentials", keyAt(list, list.getCheckedItemPosition()));
    }

    /** TV run on a TCL C6K: after a few presses a row sat half under the subtitle. No rail row is ever cut at the top. */
    @Test
    public void noRailRowIsLeftHalfScrolledUnderTheSubtitle() {
        assertNoRailRowCut();
    }

    /**
     * TV run on a TCL C6K in German: on Erweitert, the last row, its summary's second line pushed Audio half under the
     * subtitle, and the list could not scroll past its end to take Audio away.
     */
    @Test
    @Config(qualifiers = "de-w960dp-h540dp-land-television-xhdpi")
    public void theLastRailRowLeavesNoRowCutAtTheTopInGerman() {
        assertNoRailRowCut();
    }

    private void assertNoRailRowCut() {
        StreamSettings screen = open();
        ListView list = sections(screen);
        for (int i = 0; i < list.getCount() && list.getSelectedItemPosition() != 0; i++) press(screen, KeyEvent.KEYCODE_DPAD_UP);
        int padding = list.getPaddingBottom();
        List<String> cut = new ArrayList<>();
        int[] keys = new int[2 * list.getCount()];
        for (int i = 0; i < keys.length; i++) keys[i] = i < list.getCount() ? KeyEvent.KEYCODE_DPAD_DOWN : KeyEvent.KEYCODE_DPAD_UP;
        for (int key : keys) {
            press(screen, key);
            View first = null;
            // A row ending in the selector's padding shows only its pill's transparent inset: it is gone, not cut.
            for (int c = 0; c < list.getChildCount() && first == null; c++) {
                if (list.getChildAt(c).getBottom() > list.getListPaddingTop()) first = list.getChildAt(c);
            }
            View selected = list.getSelectedView();
            String at = keyAt(list, list.getSelectedItemPosition());
            if (first.getTop() < list.getPaddingTop()) cut.add(at + ": " + keyAt(list, list.getPositionForView(first)) + " at " + first.getTop());
            assertTrue("the selected row " + at + " is whole", selected.getTop() >= 0 && selected.getBottom() <= list.getHeight());
        }
        assertTrue("rows cut at the top: " + cut, cut.isEmpty());
        assertEquals("the room made past the last row is given back", padding, list.getPaddingBottom());
    }

    /**
     * TV run on a TCL C6K: with search results on the right the rail still marked Controls. Results are no section, so no
     * row is marked, and Left from the results comes back to the rail.
     */
    @Test
    public void searchResultsMarkNoRailRowAndLeftReturnsToTheRail() {
        StreamSettings screen = open();
        ListView list = sections(screen);
        assertEquals("essentials", keyAt(list, list.getCheckedItemPosition()));
        openSearch(screen);
        androidx.appcompat.widget.SearchView field = screen.findViewById(R.id.settings_search);
        assertEquals(View.VISIBLE, field.getVisibility());
        field.setQuery("controller", true);
        settle(screen);
        list = sections(screen);
        assertEquals("no row stands for the results", ListView.INVALID_POSITION, list.getCheckedItemPosition());
        SettingsRail rail = org.robolectric.util.ReflectionHelpers.getField(screen, "rail");
        assertEquals("no pill", -1, rail.position());
        ListView results = (ListView) screen.getFragmentManager().findFragmentById(R.id.stream_settings).getView()
                .findViewById(android.R.id.list);
        results.requestFocus();
        settle(screen);
        press(screen, KeyEvent.KEYCODE_DPAD_LEFT);
        assertTrue("Left lands on the rail", list.hasFocus());
    }

    /** Search stands over the sections: Up from the first row reaches its field, and Select opens it. */
    private static void openSearch(StreamSettings screen) {
        View search = screen.findViewById(R.id.settings_search);
        StringBuilder walk = new StringBuilder();
        for (int i = 0; i < sections(screen).getCount() + 5 && !search.hasFocus(); i++) {
            press(screen, KeyEvent.KEYCODE_DPAD_UP);
            View focus = screen.getWindow().getDecorView().findFocus();
            walk.append(focus == null ? "none" : focus.getId() == View.NO_ID ? focus.getClass().getSimpleName()
                    : screen.getResources().getResourceEntryName(focus.getId())).append(' ');
        }
        assertTrue("the keys reach the search: " + walk, search.hasFocus());
        press(screen, KeyEvent.KEYCODE_DPAD_CENTER);
    }

    @Test
    public void onASectionTheRingAndTheShownSectionAreTheSameRow() {
        StreamSettings screen = open();
        ListView list = sections(screen);
        // Display: past Presets, and not the section a TV opens on (Essentials).
        goToRow(screen, "display");
        String selected = keyAt(list, list.getSelectedItemPosition());
        assertEquals("display", selected);
        // The pane follows the selected row after its pause, and the mark follows the pane.
        ShadowLooper.idleMainLooper(1, TimeUnit.SECONDS);
        settle(screen);
        assertEquals(selected, keyAt(list, list.getCheckedItemPosition()));
        View row = list.getSelectedView();
        assertNotNull(row);
        assertTrue("selected Display & image stays above bottom overscan padding (" + row.getBottom()
                + " <= " + (list.getHeight() - list.getListPaddingBottom()) + ")",
                row.getBottom() <= list.getHeight() - list.getListPaddingBottom());
    }

    /**
     * Presets and Profiles have no page to show, so the pane keeps its section while one has focus, and so does the pill:
     * the ring says where focus is, the pill what the pane shows. The pill leaving made the pane nameless.
     */
    @Test
    public void thePillStaysOnTheSectionShownWhileARowWithoutAPageHasFocus() {
        StreamSettings screen = open();
        ListView list = sections(screen);
        View bar = screen.findViewById(R.id.settings_rail_bar);
        int opened = StreamSettings.RootFragment.positionOf(list, "essentials");
        assertEquals("the section it opens on is marked", opened, list.getCheckedItemPosition());
        // Video, the section beside Profiles: the way up to Presets passes no other section, whose preview would load.
        goToRow(screen, "video");
        ShadowLooper.idleMainLooper(1, TimeUnit.SECONDS);
        settle(screen);
        int shown = StreamSettings.RootFragment.positionOf(list, "video");
        android.app.Fragment pane = screen.getFragmentManager().findFragmentById(R.id.stream_settings);
        assertEquals("the section shown is marked", shown, list.getCheckedItemPosition());
        assertEquals(View.VISIBLE, bar.getVisibility());

        for (String key : new String[] {"stream_presets", "stream_profiles"}) {
            goToRow(screen, key);
            assertEquals(key + ": the section shown stays marked", shown, list.getCheckedItemPosition());
            assertEquals(key + ": the pill stays", View.VISIBLE, bar.getVisibility());
            assertSame(key + ": the pane stays", pane, screen.getFragmentManager().findFragmentById(R.id.stream_settings));
        }

        // Focus on the pane's section again.
        goToRow(screen, "video");
        assertEquals(shown, list.getCheckedItemPosition());
        assertEquals(View.VISIBLE, bar.getVisibility());
        assertSame(pane, screen.getFragmentManager().findFragmentById(R.id.stream_settings));

        // Right from a row without a page: focus is in the pane, whose section is still marked.
        goToRow(screen, "stream_profiles");
        press(screen, KeyEvent.KEYCODE_DPAD_RIGHT);
        assertFalse(list.hasFocus());
        assertEquals(shown, list.getCheckedItemPosition());
        assertEquals(View.VISIBLE, bar.getVisibility());
    }

    /** Passing a section on the way to Presets must not load it under the Presets row: its preview is dropped. */
    @Test
    public void reachingARowWithoutAPageDropsThePreviewOnItsWay() {
        StreamSettings screen = open();
        StreamSettings.SettingsFragment pane =
                (StreamSettings.SettingsFragment) screen.getFragmentManager().findFragmentById(R.id.stream_settings);
        android.preference.PreferenceScreen initialScreen = pane.getPreferenceScreen();
        assertEquals("essentials", shownSection(screen));
        screen.sectionRowSelected("video");
        screen.sectionRowSelected("stream_profiles");
        ShadowLooper.idleMainLooper(1, TimeUnit.SECONDS);
        settle(screen);
        assertSame(pane, screen.getFragmentManager().findFragmentById(R.id.stream_settings));
        assertEquals("essentials", shownSection(screen));
        assertSame(initialScreen, pane.getPreferenceScreen());
        // Without the row in between, the same preview does load: the pause above is long enough to tell.
        screen.sectionRowSelected("video");
        ShadowLooper.idleMainLooper(1, TimeUnit.SECONDS);
        settle(screen);
        assertSame(pane, screen.getFragmentManager().findFragmentById(R.id.stream_settings));
        assertEquals("video", shownSection(screen));
        assertNotSame(initialScreen, pane.getPreferenceScreen());
    }

    /** The window gave first focus to the tab row's scroller, which shows no ring: a real TV opened with no row marked. */
    @Test
    public void theFirstFocusIsTakenBackFromTheTabsButNotFromARow() {
        StreamSettings screen = open();
        assertTrue(StreamSettings.yieldsFirstFocus(screen, screen.findViewById(R.id.shell_bar)));
        assertTrue(StreamSettings.yieldsFirstFocus(screen, screen.findViewById(R.id.shell_home)));
        assertTrue(StreamSettings.yieldsFirstFocus(screen, null));
        assertFalse(StreamSettings.yieldsFirstFocus(screen, sections(screen)));
    }

    @Test
    public void thePresetsRowIsAsCompactAsASectionAndSelectOpensTheList() {
        StreamSettings screen = open();
        ListView list = sections(screen);
        int presets = StreamSettings.RootFragment.positionOf(list, "stream_presets");
        int video = StreamSettings.RootFragment.positionOf(list, "video");
        goToRow(screen, "video");
        View presetRow = list.getChildAt(presets - list.getFirstVisiblePosition());
        View videoRow = list.getChildAt(video - list.getFirstVisiblePosition());
        assertNotNull(presetRow);
        assertNotNull(videoRow);
        assertNull("no chips on the rail", presetRow.findViewById(R.id.preset_chips));
        // Its second line names the preset in use, and the row stays a row: taller than a section by at most that line.
        TextView value = presetRow.findViewById(R.id.preset_value);
        assertEquals(View.VISIBLE, value.getVisibility());
        assertFalse("the preset in use is named", value.getText().toString().isEmpty());
        assertTrue("Presets " + presetRow.getHeight() + " px against Video " + videoRow.getHeight() + " px",
                presetRow.getHeight() <= videoRow.getHeight() + value.getHeight());
        while (list.getSelectedItemPosition() != presets) {
            press(screen, list.getSelectedItemPosition() < presets ? KeyEvent.KEYCODE_DPAD_DOWN : KeyEvent.KEYCODE_DPAD_UP);
        }
        press(screen, KeyEvent.KEYCODE_DPAD_CENTER);
        AlertDialog chooser = (AlertDialog) ShadowDialog.getLatestDialog();
        assertNotNull("Select on Presets opens the preset list", chooser);
        assertTrue(chooser.isShowing());
        int allPresets = screen.getResources().getStringArray(R.array.stream_preset_names).length;
        int expectedPresets = com.limelight.binding.video.DisplayFrameRatePolicy.vrrOffered(screen)
                ? allPresets : allPresets - 1;
        assertEquals(expectedPresets, chooser.getListView().getCount());
        chooser.dismiss();
    }

    private static void goToRow(StreamSettings screen, String key) {
        ListView list = sections(screen);
        int target = StreamSettings.RootFragment.positionOf(list, key);
        for (int i = 0; i < 2 * list.getCount() && list.getSelectedItemPosition() != target; i++) {
            press(screen, list.getSelectedItemPosition() < target ? KeyEvent.KEYCODE_DPAD_DOWN : KeyEvent.KEYCODE_DPAD_UP);
        }
        assertEquals(key, keyAt(list, list.getSelectedItemPosition()));
    }

    /** The one field stands over the sections for good: with nothing typed, Down goes back to the rail and no result stays. */
    @Test
    public void anEmptySearchFieldGivesTheFocusBackToTheRail() {
        StreamSettings screen = open();
        openSearch(screen);
        androidx.appcompat.widget.SearchView field = screen.findViewById(R.id.settings_search);
        assertEquals(View.VISIBLE, field.getVisibility());
        assertTrue(field.hasFocus());
        press(screen, KeyEvent.KEYCODE_DPAD_DOWN);
        assertFalse("focus left the field", field.hasFocus());
        assertEquals("the section shown stays", "essentials", shownSection(screen));
        assertTrue("focus is on the rail", sections(screen).hasFocus());
    }

    /**
     * nightjar#7: picking a section ends the search and empties its field. A field with a query keeps it while focus is
     * elsewhere: that is the search still on screen.
     */
    @Test
    public void aSectionEndsTheSearchAndAQueryStaysUntilThen() {
        StreamSettings screen = open();
        openSearch(screen);
        androidx.appcompat.widget.SearchView field = screen.findViewById(R.id.settings_search);
        field.setQuery("controller", false);
        settle(screen);
        sections(screen).requestFocus();
        settle(screen);
        assertEquals("the query stays while the results show", "controller", field.getQuery().toString());
        TextView context = screen.findViewById(R.id.settings_context);
        String none = screen.getResources().getQuantityString(R.plurals.settings_search_count, 0, 0);
        assertFalse("results are listed: " + context.getText(), none.contentEquals(context.getText()));
        goToRow(screen, "video");
        press(screen, KeyEvent.KEYCODE_DPAD_CENTER);
        assertEquals("a section ends the search", "", field.getQuery().toString());
        ListView list = sections(screen);
        assertEquals("video", keyAt(list, list.getCheckedItemPosition()));
        assertEquals(View.GONE, context.getVisibility());
    }

    private static android.graphics.Bitmap render(Drawable drawable, StreamSettings screen, int[] from, int[] to) {
        if (drawable == null) return android.graphics.Bitmap.createBitmap(Math.round(400 * screen.getResources().getDisplayMetrics().density),
                Math.round(56 * screen.getResources().getDisplayMetrics().density), android.graphics.Bitmap.Config.ARGB_8888);
        Drawable copy = drawable.getConstantState().newDrawable(screen.getResources(), screen.getTheme()).mutate();
        float density = screen.getResources().getDisplayMetrics().density;
        int w = Math.round(400 * density), h = Math.round(56 * density);
        copy.setBounds(0, 0, w, h);
        copy.setState(from);
        copy.jumpToCurrentState();
        // No jump here: a fade would still draw the state left.
        if (to != null) copy.setState(to);
        return drawWithRoom(copy, w, h, room(screen));
    }

    /** The focus ring stands around what it is for, outside its bounds, so everything is drawn with this much room around it. */
    private static int room(android.content.Context context) {
        return Math.round(12 * context.getResources().getDisplayMetrics().density);
    }

    private static android.graphics.Bitmap drawWithRoom(Drawable drawable, int w, int h, int room) {
        android.graphics.Bitmap bitmap = android.graphics.Bitmap.createBitmap(w + 2 * room, h + 2 * room, android.graphics.Bitmap.Config.ARGB_8888);
        android.graphics.Canvas canvas = new android.graphics.Canvas(bitmap);
        canvas.translate(room, room);
        drawable.draw(canvas);
        return bitmap;
    }

    /** The outermost colour over the middle of the row, in the room above it; 0 for none. */
    private static int ringOver(android.graphics.Bitmap bitmap, int room) {
        for (int y = 0; y < room; y++) {
            int pixel = bitmap.getPixel(bitmap.getWidth() / 2, y);
            if (android.graphics.Color.alpha(pixel) == 0xFF) return pixel;
        }
        return 0;
    }

    private static final int[] FOCUSED = {android.R.attr.state_enabled, android.R.attr.state_focused};
    private static final int[] IDLE = {android.R.attr.state_enabled};

    /**
     * nightjar#7 (Shield TV): the ring was on one rail row and a grey fill on another (the shown section), and the right
     * pane's focused row was grey and ringed, so grey meant focus there and the shown section here. Focus is now one
     * look in both panes, the ring around the row and no fill; the shown section is filled and has no ring.
     */
    @Test
    public void focusIsTheRingAloneInBothPanesAndTheShownSectionIsFilled() {
        StreamSettings screen = open();
        // Presets opens a dialog and leaves the current pane in place.
        goToRow(screen, "stream_presets");
        ListView list = sections(screen);
        int room = room(screen);
        int ring = com.google.android.material.color.MaterialColors.getColor(screen, R.attr.glassRing, 0);
        int ink = com.google.android.material.color.MaterialColors.getColor(screen, R.attr.glassOnSelected, 0);
        ListView pane = (ListView) screen.getFragmentManager().findFragmentById(R.id.stream_settings).getView()
                .findViewById(android.R.id.list);
        android.graphics.Bitmap rail = render(list.getSelector(), screen, FOCUSED, null);
        android.graphics.Bitmap row = render(pane.getSelector(), screen, FOCUSED, null);
        int w = rail.getWidth(), h = rail.getHeight();
        assertEquals("the rail's ring is the theme's", ring, ringOver(rail, room));
        assertEquals("and the right pane's too", ring, ringOver(row, room));
        assertEquals("focus fills nothing on the rail", 0, android.graphics.Color.alpha(rail.getPixel(w / 2, h / 2)));
        assertEquals("nor in the right pane", 0, android.graphics.Color.alpha(row.getPixel(w / 2, h / 2)));

        // Focus in the right pane: the rail shows only the mark of the section it opened.
        goToRow(screen, "input");
        press(screen, KeyEvent.KEYCODE_DPAD_RIGHT);
        assertFalse(list.hasFocus());
        int input = StreamSettings.RootFragment.positionOf(list, "input");
        assertEquals(input, list.getCheckedItemPosition());
        View shown = list.getChildAt(input - list.getFirstVisiblePosition());
        View other = list.getChildAt(StreamSettings.RootFragment.positionOf(list, "audio") - list.getFirstVisiblePosition());
        assertTrue(shown.isActivated());
        // One view slides behind the rows and is the fill of the section shown: it stands on that row, which draws none of its own.
        assertNull(shown.getBackground());
        View bar = screen.findViewById(R.id.settings_rail_bar);
        assertEquals(View.VISIBLE, bar.getVisibility());
        int[] barAt = new int[2], rowAt = new int[2];
        bar.getLocationInWindow(barAt);
        shown.getLocationInWindow(rowAt);
        assertEquals("the fill stands on the shown section", rowAt[1] + shown.getHeight() / 2f, barAt[1] + bar.getHeight() / 2f, 1f);
        android.graphics.Bitmap pill = render(bar.getBackground(), screen, bar.getDrawableState(), null);
        assertTrue("the shown section is filled", android.graphics.Color.alpha(pill.getPixel(pill.getWidth() / 2, pill.getHeight() / 2)) > 0);
        assertEquals("and has no ring", 0, ringOver(pill, room));
        android.graphics.Bitmap rest = render(other.getBackground(), screen, other.getDrawableState(), null);
        assertEquals("another section is not", 0, android.graphics.Color.alpha(rest.getPixel(rest.getWidth() / 2, rest.getHeight() / 2)));
        assertEquals("its title takes the selected fill's ink", ink, ((TextView) shown.findViewById(android.R.id.title)).getCurrentTextColor());
        android.widget.ImageView icon = shown.findViewById(android.R.id.icon);
        assertEquals("and its icon", ink, androidx.core.widget.ImageViewCompat.getImageTintList(icon)
                .getColorForState(icon.getDrawableState(), 0));
        assertTrue("another section's title does not",
                ink != ((TextView) other.findViewById(android.R.id.title)).getCurrentTextColor());
    }

    /** nightjar#7: the ring faded out of the row it left while it was already on the next, two rings at once. It goes at once. */
    @Test
    public void theRingLeavesARowAtOnceInBothPanes() {
        StreamSettings screen = open();
        ListView list = sections(screen);
        ListView pane = (ListView) screen.getFragmentManager().findFragmentById(R.id.stream_settings).getView()
                .findViewById(android.R.id.list);
        for (Drawable selector : new Drawable[] {list.getSelector(), pane.getSelector()}) {
            android.graphics.Bitmap left = render(selector, screen, FOCUSED, IDLE);
            for (int y = 0; y < left.getHeight(); y++) {
                for (int x = 0; x < left.getWidth(); x++) {
                    if (android.graphics.Color.alpha(left.getPixel(x, y)) != 0) {
                        throw new AssertionError("the ring is still drawn at " + x + "," + y);
                    }
                }
            }
        }
    }

    /**
     * nightjar#7 (Shield TV): Right into a section put its first row at the pane's top with its group's gap scrolled away, so
     * the list's top fade lay over the row and its ring had no top edge. The list stays at its top and the whole ring shows.
     */
    @Test
    public void enteringASectionShowsTheFirstRowsWholeRing() {
        // Every section, Debug included: it is listed on request.
        PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit().putBoolean(SettingRules.SHOW_DEBUG, true).commit();
        StreamSettings screen = open();
        List<String> sections = new ArrayList<>(StreamSettings.SECTIONS.keySet());
        sections.add(0, "essentials");
        for (String section : sections) {
            goToRow(screen, section);
            // The pane follows the selected row after its pause.
            ShadowLooper.idleMainLooper(1, TimeUnit.SECONDS);
            settle(screen);
            press(screen, KeyEvent.KEYCODE_DPAD_RIGHT);
            ListView pane = (ListView) screen.getFragmentManager().findFragmentById(R.id.stream_settings).getView()
                    .findViewById(android.R.id.list);
            assertTrue(section + ": Right enters the pane", pane.hasFocus());
            int first = PaneFocus.target(-1, pane.getCount(), pane.getAdapter()::isEnabled);
            assertEquals(section + ": on its first row", first, pane.getSelectedItemPosition());
            assertEquals(section + ": nothing above the first row is scrolled away", 0, pane.getFirstVisiblePosition());
            assertEquals(section + ": its group's gap shows", pane.getListPaddingTop(), pane.getChildAt(0).getTop());
            // The ring is the list's selector, drawn over the row widened by the selector's padding.
            View row = pane.getSelectedView();
            android.graphics.Rect padding = new android.graphics.Rect();
            pane.getSelector().getPadding(padding);
            int ringTop = row.getTop() - padding.top;
            int ringBottom = row.getBottom() + padding.bottom;
            // The list shows its bounds, or what is inside its padding when it clips there, and its top fade takes the first
            // strength × length pixels of that.
            int top = pane.getClipToPadding() ? pane.getPaddingTop() : 0;
            int bottom = pane.getHeight() - (pane.getClipToPadding() ? pane.getPaddingBottom() : 0);
            float strength = org.robolectric.util.ReflectionHelpers.<Float>callInstanceMethod(pane, "getTopFadingEdgeStrength");
            float faded = top + Math.max(0f, Math.min(1f, strength)) * pane.getVerticalFadingEdgeLength();
            assertTrue(section + ": the ring (" + ringTop + " to " + ringBottom + ") is inside the list (" + top + " to " + bottom + ")",
                    ringTop >= top && ringBottom <= bottom);
            assertTrue(section + ": the ring's top edge at " + ringTop + " is below the top fade, which ends at " + faded,
                    ringTop >= faded);
            press(screen, KeyEvent.KEYCODE_DPAD_LEFT);
            assertTrue(section + ": Left returns to the rail", sections(screen).hasFocus());
        }
    }

    /**
     * nightjar#445, reported from a Shield TV: a section's opened More row put the focus past its first entry and scrolled
     * that one away. A changed setting stands under the closed row already and was skipped. The focus takes the row right
     * under More settings, both stay whole on the screen, and closing it leaves the focus on More settings.
     */
    @Test
    public void openingASectionsMoreRowSelectsTheRowRightUnderIt() {
        for (boolean changed : new boolean[] {false, true}) {
            String state = changed ? "first entry changed" : "nothing changed";
            // On unless the user turns it off.
            PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication()).edit()
                    .putBoolean("checkbox_fractional_vsync", !changed).commit();
            StreamSettings screen = open();
            goToRow(screen, "display");
            ShadowLooper.idleMainLooper(1, TimeUnit.SECONDS);
            settle(screen);
            press(screen, KeyEvent.KEYCODE_DPAD_RIGHT);
            ListView pane = (ListView) screen.getFragmentManager().findFragmentById(R.id.stream_settings).getView()
                    .findViewById(android.R.id.list);
            assertTrue(pane.hasFocus());
            int more = StreamSettings.RootFragment.positionOf(pane, "more_display");
            for (int i = 0; i < pane.getCount() && pane.getSelectedItemPosition() < more; i++) press(screen, KeyEvent.KEYCODE_DPAD_DOWN);
            assertEquals(state, "more_display", keyAt(pane, pane.getSelectedItemPosition()));
            assertEquals(state, changed, StreamSettings.RootFragment.positionOf(pane, "checkbox_fractional_vsync") >= 0);

            press(screen, KeyEvent.KEYCODE_DPAD_CENTER);
            assertTrue(state, screen.moreOpen.contains("display"));
            assertEquals(state, "checkbox_fractional_vsync", keyAt(pane, pane.getSelectedItemPosition()));
            assertWhole(state, pane, pane.getSelectedItemPosition());
            assertWhole(state, pane, StreamSettings.RootFragment.positionOf(pane, "more_display"));

            press(screen, KeyEvent.KEYCODE_DPAD_UP);
            assertEquals(state, "more_display", keyAt(pane, pane.getSelectedItemPosition()));
            press(screen, KeyEvent.KEYCODE_DPAD_CENTER);
            assertFalse(state, screen.moreOpen.contains("display"));
            assertEquals(state, "more_display", keyAt(pane, pane.getSelectedItemPosition()));
            assertWhole(state, pane, pane.getSelectedItemPosition());
            controller.pause().stop().destroy();
            controller = null;
        }
    }

    /**
     * With large text or in a low window, More settings, what stands under it and the row to select don't fit together. The selected
     * row is whole then; it was placed past the list's lower edge.
     */
    @Test
    public void theRowUnderMoreSettingsIsWholeWhereBothDoNotFit() {
        int[] heights = {90, 80, 120, 110, 90, 90};
        String[] keys = {"first", "more_test", "heading", "target", "next", "last"};
        ActivityController<android.app.Activity> plain = Robolectric.buildActivity(android.app.Activity.class).setup().visible();
        try {
            android.app.Activity screen = plain.get();
            TvScreensPreviewTest.leaveTouchMode(screen);
            Preference[] rows = new Preference[keys.length];
            for (int i = 0; i < keys.length; i++) {
                rows[i] = new Preference(screen);
                rows[i].setKey(keys[i]);
            }
            ListView list = new ListView(screen);
            list.setDividerHeight(0);
            list.setVerticalFadingEdgeEnabled(true);
            list.setFadingEdgeLength(20);
            android.widget.FrameLayout page = new android.widget.FrameLayout(screen);
            page.addView(list, 800, heights[0]);
            screen.setContentView(page);
            list.setAdapter(new android.widget.BaseAdapter() {
                @Override public int getCount() { return rows.length; }
                @Override public Object getItem(int position) { return rows[position]; }
                @Override public long getItemId(int position) { return position; }
                @Override public boolean areAllItemsEnabled() { return false; }
                @Override public boolean isEnabled(int position) { return position != 2; }
                @Override public View getView(int position, View old, ViewGroup parent) {
                    View row = new View(screen);
                    row.setMinimumHeight(heights[position]);
                    return row;
                }
            });
            for (int height : new int[] {600, 330, 240, 140}) {
                layOut(list, height);
                list.setSelectionFromTop(1, 0);
                layOut(list, height);
                StreamSettingsFragment.selectAfterMore(list, "more_test", true);
                layOut(list, height);
                assertEquals("height " + height, "target", keyAt(list, list.getSelectedItemPosition()));
                View row = list.getChildAt(3 - list.getFirstVisiblePosition());
                assertTrue("height " + height + ": the row at " + row.getTop() + " to " + row.getBottom(),
                        row.getTop() >= 20 && row.getBottom() <= height);
            }
        } finally {
            plain.pause().stop().destroy();
        }
    }

    private static void layOut(ListView list, int height) {
        list.getLayoutParams().height = height;
        ShadowLooper.idleMainLooper(100, TimeUnit.MILLISECONDS);
        list.measure(View.MeasureSpec.makeMeasureSpec(800, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY));
        list.layout(0, 0, 800, height);
    }

    /**
     * nightjar#445: Settings on a TV showed few rows at once. They are lower there, as no finger has to hit them, and their words
     * keep the size they have elsewhere. The width's own values outrank the television's, so a value in the wrong folder is lost.
     */
    @Test
    public void aTelevisionsRowsAreLowWithWordsOfTheSameSize() {
        StreamSettings screen = open();
        ListView rail = sections(screen);
        goToRow(screen, "video");
        ShadowLooper.idleMainLooper(1, TimeUnit.SECONDS);
        settle(screen);
        ListView pane = (ListView) screen.getFragmentManager().findFragmentById(R.id.stream_settings).getView()
                .findViewById(android.R.id.list);
        float density = screen.getResources().getDisplayMetrics().density;
        View section = rail.getChildAt(rail.getSelectedItemPosition() - rail.getFirstVisiblePosition());
        View row = pane.getChildAt(StreamSettings.RootFragment.positionOf(pane, "list_fps") - pane.getFirstVisiblePosition());
        assertEquals("a section", 44, section.getHeight() / density, .5f);
        assertEquals("a setting", 52, row.getHeight() / density, 1f);
        assertEquals("a section's name", 15, ((TextView) section.findViewById(android.R.id.title)).getTextSize() / density, .01f);
        assertEquals("a setting's name", 16, ((TextView) row.findViewById(android.R.id.title)).getTextSize() / density, .01f);
    }

    /** The row is on the screen from its top edge, below the list's top fade, to its bottom edge. */
    private static void assertWhole(String state, ListView list, int position) {
        View row = list.getChildAt(position - list.getFirstVisiblePosition());
        assertNotNull(state + ": " + keyAt(list, position) + " is on the screen", row);
        int top = list.getFirstVisiblePosition() == 0 ? 0 : list.getVerticalFadingEdgeLength();
        assertTrue(state + ": " + keyAt(list, position) + " at " + row.getTop() + " to " + row.getBottom() + " of " + list.getHeight(),
                row.getTop() >= top && row.getBottom() <= list.getHeight());
    }

    /**
     * TV run on a TCL C6K: the preset list marked its D-pad row with a grey block. The row takes the ring the
     * Settings lists use, and nothing fills it.
     */
    @Test
    public void thePresetListMarksItsRowWithTheRingAlone() {
        StreamSettings screen = open();
        ListView list = sections(screen);
        int presets = StreamSettings.RootFragment.positionOf(list, "stream_presets");
        while (list.getSelectedItemPosition() != presets) {
            press(screen, list.getSelectedItemPosition() < presets ? KeyEvent.KEYCODE_DPAD_DOWN : KeyEvent.KEYCODE_DPAD_UP);
        }
        press(screen, KeyEvent.KEYCODE_DPAD_CENTER);
        AlertDialog chooser = (AlertDialog) ShadowDialog.getLatestDialog();
        android.graphics.drawable.Drawable selector = chooser.getListView().getSelector().getConstantState()
                .newDrawable(chooser.getContext().getResources(), chooser.getContext().getTheme()).mutate();
        float density = screen.getResources().getDisplayMetrics().density;
        int w = Math.round(400 * density), h = Math.round(48 * density);
        selector.setBounds(0, 0, w, h);
        selector.setState(new int[] {android.R.attr.state_enabled, android.R.attr.state_focused});
        selector.jumpToCurrentState();
        int room = room(screen);
        android.graphics.Bitmap row = drawWithRoom(selector, w, h, room);
        int ring = com.google.android.material.color.MaterialColors.getColor(chooser.getContext(), R.attr.glassRing, 0);
        assertEquals("the outline is the glass ring", ring | 0xFF000000, ringOver(row, room));
        assertEquals("no grey block inside it", 0, android.graphics.Color.alpha(row.getPixel(row.getWidth() / 2, row.getHeight() / 2)));
        chooser.dismiss();
    }

    /**
     * nightjar#7 (TCL C6K): the right pane kept a deep foot it did not clip to. A ListView fills that foot scrolling
     * down and drops its rows scrolling up, so the bottom row showed one way and left a blank band the other. The pane
     * now ends on the screen's edge, as a handheld's rail does; the rail keeps its foot for the expanding summary.
     */
    @Test
    public void theRightPaneEndsOnTheScreensEdgeAndTheRailKeepsItsFoot() {
        StreamSettings screen = open();
        ListView pane = (ListView) screen.getFragmentManager().findFragmentById(R.id.stream_settings).getView()
                .findViewById(android.R.id.list);
        int small = screen.getResources().getDimensionPixelSize(R.dimen.space_xs);
        assertEquals("the right pane's foot", small, pane.getPaddingBottom());
        assertTrue("the rail keeps its foot", sections(screen).getPaddingBottom() > small);
    }
}
