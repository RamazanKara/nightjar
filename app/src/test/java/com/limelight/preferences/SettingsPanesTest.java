package com.limelight.preferences;

import android.app.Application;
import android.preference.Preference;
import android.preference.PreferenceManager;
import android.view.KeyEvent;
import android.view.View;
import android.widget.ListView;

import androidx.appcompat.widget.SearchView;

import com.limelight.R;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowLooper;

import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;

/** Settings shows the sections beside the chosen section on a TV and from 840 dp wide; a phone keeps one pane. */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class SettingsPanesTest {
    /** These tests walk the whole list of sections: More settings is open, as for a user who chose it. */
    @org.junit.Before
    public void openMoreSettings() {
        StreamSettings.rememberRail(org.robolectric.RuntimeEnvironment.getApplication(), true);
    }

    private static final String WIDE = "w1280dp-h720dp-land-mdpi";
    private static final String TV = "w960dp-h540dp-land-television-xhdpi";

    private static void settle(StreamSettings screen) {
        ShadowLooper.idleMainLooper(300, TimeUnit.MILLISECONDS);
        screen.getFragmentManager().executePendingTransactions();
        layout(screen);
    }

    private static void layout(StreamSettings screen) {
        View root = screen.findViewById(android.R.id.content);
        int width = screen.getResources().getDisplayMetrics().widthPixels;
        int height = screen.getResources().getDisplayMetrics().heightPixels;
        root.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY));
        root.layout(0, 0, width, height);
    }

    private static ActivityController<StreamSettings> open() {
        ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup().visible();
        settle(controller.get());
        return controller;
    }

    private static ListView sections(StreamSettings screen) {
        return (ListView) screen.getFragmentManager().findFragmentById(R.id.settings_sections).getView()
                .findViewById(android.R.id.list);
    }

    private static ListView content(StreamSettings screen) {
        return (ListView) screen.getFragmentManager().findFragmentById(R.id.stream_settings).getView()
                .findViewById(android.R.id.list);
    }

    private static String shownSection(StreamSettings screen) {
        android.app.Fragment fragment = screen.getFragmentManager().findFragmentById(R.id.stream_settings);
        assertTrue(fragment instanceof StreamSettings.SettingsFragment);
        return fragment.getArguments().getString("section");
    }

    private static int row(ListView list, String key) {
        int position = StreamSettings.RootFragment.positionOf(list, key);
        assertTrue("no row " + key, position >= 0);
        return position;
    }

    private static void key(android.app.Activity target, int keyCode) {
        target.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, keyCode));
        target.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, keyCode));
    }

    private static boolean within(View container, View view) {
        for (android.view.ViewParent p = view == null ? null : view.getParent(); p != null; p = p.getParent()) {
            if (p == container) return true;
        }
        return false;
    }

    /** One pane starts on the list of sections. */
    private static void assertShowsTheList(StreamSettings screen) {
        assertTrue("the list of sections", screen.getFragmentManager().findFragmentById(R.id.stream_settings) instanceof StreamSettings.RootFragment);
        assertNull(screen.section);
        assertEquals(screen.getString(R.string.settings), screen.getTitle().toString());
    }

    private static void openScreenDetails(StreamSettings screen) {
        screen.activateSection(SettingsEssentials.SECTION, true);
        settle(screen);
        ListView list = content(screen);
        Preference row = (Preference) list.getItemAtPosition(row(list, "simple_screen"));
        assertTrue(row.getOnPreferenceClickListener().onPreferenceClick(row));
        settle(screen);
        assertEquals("video", shownSection(screen));
    }

    private static void checkQuickReturn() {
        androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(false);
        try (ActivityController<StreamSettings> controller = open()) {
            StreamSettings screen = controller.get();
            openScreenDetails(screen);
            screen.getOnBackPressedDispatcher().onBackPressed();
            settle(screen);
            assertEquals(SettingsEssentials.SECTION, shownSection(screen));
            assertTrue(content(screen).hasFocus());
            assertEquals(row(content(screen), "simple_screen"), content(screen).getSelectedItemPosition());
        } finally {
            androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(true);
        }
    }

    @Test public void screenDetailsReturnToQuickRow() { checkQuickReturn(); }

    @Test @Config(qualifiers = TV)
    public void resettingAnInactiveOverrideKeepsTheNextCustomizedRowSelected() {
        androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(false);
        android.content.SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(
                org.robolectric.RuntimeEnvironment.getApplication());
        prefs.edit().putBoolean("checkbox_host_audio", true).putBoolean("checkbox_mic_button", false)
                .putBoolean("checkbox_mic_auto_gain", true).putInt("seekbar_mic_gain", 125)
                .putString(SettingRules.OVERLAY_POSITION, "bottom_right").putString(SettingRules.OVERLAY_SIZE, "75")
                .putInt(SettingRules.OVERLAY_OPACITY, 60).commit();
        try (ActivityController<StreamSettings> controller = open()) {
            StreamSettings screen = controller.get();
            screen.activateSection(SettingsCustomized.SECTION, true);
            settle(screen);
            ListView list = content(screen);
            int position = row(list, "search_result_" + SettingRules.OVERLAY_SIZE);
            assertTrue(position >= 5);
            list.requestFocus();
            list.setSelection(position);
            settle(screen);
            assertEquals(position, list.getSelectedItemPosition());
            key(screen, KeyEvent.KEYCODE_DPAD_CENTER);
            settle(screen);
            androidx.appcompat.app.AlertDialog dialog = (androidx.appcompat.app.AlertDialog)
                    org.robolectric.shadows.ShadowDialog.getLatestDialog();
            dialog.getButton(android.content.DialogInterface.BUTTON_NEUTRAL).performClick();
            settle(screen);
            assertFalse(prefs.contains(SettingRules.OVERLAY_SIZE));
            assertTrue(list.hasFocus());
            assertEquals(row(list, "search_result_" + SettingRules.OVERLAY_OPACITY), list.getSelectedItemPosition());
        } finally {
            prefs.edit().clear().commit();
            androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(true);
        }
    }

    @Test @Config(qualifiers = TV)
    public void tvScreenDetailsReturnToQuickRow() { checkQuickReturn(); }

    @Test public void directVideoBackReturnsToList() {
        try (ActivityController<StreamSettings> controller = open()) {
            StreamSettings screen = controller.get();
            screen.activateSection("video", true);
            settle(screen);
            screen.getOnBackPressedDispatcher().onBackPressed();
            settle(screen);
            assertShowsTheList(screen);
        }
    }

    @Test @Config(qualifiers = TV)
    public void pickingAnotherSectionCancelsQuickReturn() {
        try (ActivityController<StreamSettings> controller = open()) {
            StreamSettings screen = controller.get();
            openScreenDetails(screen);
            screen.activateSection("audio", true);
            settle(screen);
            screen.getOnBackPressedDispatcher().onBackPressed();
            settle(screen);
            assertEquals("audio", shownSection(screen));
            assertTrue(sections(screen).hasFocus());
        }
    }

    @Test
    public void aPhoneKeepsOnePane() {
        ActivityController<StreamSettings> controller = open();
        try {
            StreamSettings screen = controller.get();
            assertNull(screen.findViewById(R.id.settings_sections));
            assertShowsTheList(screen);
            screen.showSection("essentials");
            settle(screen);
            assertEquals("a section takes the list's place", "essentials", shownSection(screen));
        } finally { controller.pause().stop().destroy(); }
    }

    private static Preference findRow(StreamSettings screen, String key) {
        ListView list = (ListView) screen.getFragmentManager().findFragmentById(R.id.stream_settings).getView()
                .findViewById(android.R.id.list);
        int position = StreamSettings.RootFragment.positionOf(list, key);
        return position < 0 ? null : (Preference) list.getItemAtPosition(position);
    }

    @Test @Config(qualifiers = WIDE)
    public void aWideScreenShowsTheSectionsAndTheFirstSection() {
        ActivityController<StreamSettings> controller = open();
        try {
            StreamSettings screen = controller.get();
            assertTrue(screen.getFragmentManager().findFragmentById(R.id.settings_sections)
                    instanceof StreamSettings.RootFragment);
            assertEquals("essentials", shownSection(screen));
            assertEquals(screen.getString(R.string.settings), screen.getTitle().toString());
            assertEquals("the page is headed by the section it shows", screen.getString(R.string.settings_essentials),
                    ((android.widget.TextView) screen.findViewById(R.id.settings_title)).getText().toString());
            assertEquals(View.VISIBLE, screen.findViewById(R.id.shell_bar).getVisibility());
            ListView list = sections(screen);
            assertTrue("the section on the right is marked on the left", list.isItemChecked(row(list, "essentials")));
        } finally { controller.pause().stop().destroy(); }
    }

    @Test @Config(qualifiers = TV)
    public void aTelevisionShowsEssentialsFirstAndFocusesTheSections() {
        ActivityController<StreamSettings> controller = open();
        try {
            StreamSettings screen = controller.get();
            assertEquals("essentials", shownSection(screen));
            ListView list = sections(screen);
            assertTrue("first focus is on content, not the toolbar", list.hasFocus());
            assertTrue("Essentials is marked on the left", list.isItemChecked(row(list, "essentials")));
            assertFalse(content(screen).hasFocus());
        } finally { controller.pause().stop().destroy(); }
    }

    /** The search over the sections is the first thing on the page, but what a remote starts on is a section. */
    @Test @Config(qualifiers = TV)
    public void theWindowsOwnFirstFocusIsASectionAndNotTheSearch() {
        ActivityController<StreamSettings> controller = open();
        try {
            StreamSettings screen = controller.get();
            screen.getWindow().getDecorView().clearFocus();
            assertTrue(screen.getWindow().getDecorView().restoreDefaultFocus());
            assertTrue(sections(screen).hasFocus());
        } finally { controller.pause().stop().destroy(); }
    }

    @Test @Config(qualifiers = WIDE)
    public void focusOnASectionRowShowsItOnTheRight() {
        ActivityController<StreamSettings> controller = open();
        try {
            StreamSettings screen = controller.get();
            ListView list = sections(screen);
            assertTrue(list.requestFocusFromTouch());
            list.setSelection(row(list, "audio"));
            settle(screen);
            assertEquals("audio", shownSection(screen));
            assertTrue(list.hasFocus());
            assertTrue(list.isItemChecked(row(list, "audio")));
            list.setSelection(row(list, "advanced"));
            settle(screen);
            assertEquals("advanced", shownSection(screen));
        } finally { controller.pause().stop().destroy(); }
    }

    @Test @Config(qualifiers = WIDE)
    public void aTouchOnASectionRowShowsItWithoutMovingFocus() {
        // Without real graphics Robolectric's windows open for keys.
        androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(true);
        ActivityController<StreamSettings> controller = open();
        try {
            StreamSettings screen = controller.get();
            assertFalse("no focus to move under a finger", sections(screen).hasFocus());
            touchesStreaming(screen);
        } finally { controller.pause().stop().destroy(); }
    }

    /** Opened with a controller, then touched: the list the keys were on keeps the focus, and a tap went into the page like Center. */
    @Test @Config(qualifiers = WIDE)
    public void aTouchAfterKeysShowsTheSectionWithoutMovingFocus() {
        androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(false);
        ActivityController<StreamSettings> controller = open();
        try {
            StreamSettings screen = controller.get();
            assertTrue("the keys start on the sections", sections(screen).hasFocus());
            touchMode(screen, true);
            touchesStreaming(screen);
        } finally { controller.pause().stop().destroy(); }
    }

    private static void touchesStreaming(StreamSettings screen) {
        ListView list = sections(screen);
        assertTrue("a finger", list.isInTouchMode());
        Preference streaming = (Preference) list.getItemAtPosition(row(list, "streaming"));
        assertTrue(streaming.getOnPreferenceClickListener().onPreferenceClick(streaming));
        settle(screen);
        assertEquals("streaming", shownSection(screen));
        assertFalse(content(screen).hasFocus());
    }

    @Test @Config(qualifiers = TV)
    public void centerEntersThePaneAndLeftReturnsToTheSection() {
        ActivityController<StreamSettings> controller = open();
        try {
            StreamSettings screen = controller.get();
            ListView list = sections(screen);
            list.setSelection(row(list, "audio"));
            settle(screen);
            assertEquals("audio", shownSection(screen));
            key(screen, KeyEvent.KEYCODE_DPAD_CENTER);
            settle(screen);
            assertTrue("Center enters the pane", content(screen).hasFocus());
            assertFalse(sections(screen).hasFocus());
            key(screen, KeyEvent.KEYCODE_DPAD_LEFT);
            settle(screen);
            assertTrue("Left returns to the list", sections(screen).hasFocus());
            assertEquals("audio", ((Preference) sections(screen).getSelectedItem()).getKey());
            assertEquals("the pane did not change", "audio", shownSection(screen));
        } finally { controller.pause().stop().destroy(); }
    }

    @Test @Config(qualifiers = TV)
    public void rightEntersThePaneOnItsFirstRowAndLeftComesBackToTheRowItLeft() {
        ActivityController<StreamSettings> controller = open();
        try {
            StreamSettings screen = controller.get();
            ListView list = sections(screen);
            list.setSelection(row(list, "audio"));
            settle(screen);
            org.robolectric.shadows.ShadowDialog.reset();
            key(screen, KeyEvent.KEYCODE_DPAD_RIGHT);
            settle(screen);
            ListView pane = content(screen);
            assertTrue("Right enters the pane", pane.hasFocus());
            assertFalse(sections(screen).hasFocus());
            assertNull("the key's release opens no explanation", org.robolectric.shadows.ShadowDialog.getLatestDialog());
            int first = PaneFocus.target(-1, pane.getCount(), pane.getAdapter()::isEnabled);
            assertEquals("the first focusable row", first, pane.getSelectedItemPosition());
            int last = PaneFocus.target(pane.getCount() - 1, pane.getCount(), pane.getAdapter()::isEnabled);
            pane.setSelection(last);
            settle(screen);
            key(screen, KeyEvent.KEYCODE_DPAD_LEFT);
            settle(screen);
            assertTrue("Left returns to the section", sections(screen).hasFocus());
            assertEquals("audio", ((Preference) sections(screen).getSelectedItem()).getKey());
            key(screen, KeyEvent.KEYCODE_DPAD_RIGHT);
            settle(screen);
            assertTrue(content(screen).hasFocus());
            assertEquals("back on the row it was left on", last, content(screen).getSelectedItemPosition());
        } finally { controller.pause().stop().destroy(); }
    }

    @Test @Config(qualifiers = TV)
    public void rightRightAfterMovingToAnotherSectionEntersThatSectionNotTheOldOne() {
        ActivityController<StreamSettings> controller = open();
        try {
            StreamSettings screen = controller.get();
            ListView list = sections(screen);
            String before = shownSection(screen);
            assertNotEquals("audio", before);
            assertTrue(list.requestFocus());
            list.setSelection(row(list, "audio"));
            layout(screen);
            ShadowLooper.idleMainLooper(); // delivers the selection, not the pane's 100 ms pause
            assertEquals("audio", org.robolectric.util.ReflectionHelpers.getField(screen, "previewSection"));
            // The pane has not followed the selection yet: Right does not wait for it.
            assertEquals(before, shownSection(screen));
            key(screen, KeyEvent.KEYCODE_DPAD_RIGHT);
            settle(screen);
            assertEquals("audio", shownSection(screen));
            assertTrue("the new pane has focus: " + screen.findViewById(android.R.id.content).findFocus() + " sections=" + sections(screen).hasFocus(), content(screen).hasFocus());
            assertFalse("focus did not bounce back to the list", sections(screen).hasFocus());
            ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS);
            assertTrue(content(screen).hasFocus());
        } finally { controller.pause().stop().destroy(); }
    }

    /** PreferenceFragment sets the theme's divider after onCreateView; a line past the group's edge came back with it. */
    @Test @Config(qualifiers = TV)
    public void aGroupedListKeepsNoDividerOfItsOwn() {
        ActivityController<StreamSettings> controller = open();
        try {
            assertEquals(null, content(controller.get()).getDivider());
            assertEquals(null, sections(controller.get()).getDivider());
        } finally { controller.pause().stop().destroy(); }
    }

    /** A rail's row is an icon and a name: the pane beside it says the rest. */
    @Test @Config(qualifiers = TV)
    public void aRailRowCarriesNoSummary() {
        ActivityController<StreamSettings> controller = open();
        try {
            ListView list = sections(controller.get());
            for (int i = 0; i < list.getChildCount(); i++) {
                assertEquals(null, list.getChildAt(i).findViewById(android.R.id.summary));
            }
        } finally { controller.pause().stop().destroy(); }
    }

    @Test
    public void phoneSummariesAreNeverCapped() {
        ActivityController<StreamSettings> controller = open();
        try {
            StreamSettings screen = controller.get();
            ListView list = content(screen);
            for (int i = 0; i < list.getChildCount(); i++) {
                android.widget.TextView summary = list.getChildAt(i).findViewById(android.R.id.summary);
                if (summary != null) assertEquals(Integer.MAX_VALUE, summary.getMaxLines());
            }
            View row = screen.getLayoutInflater().inflate(R.layout.settings_section, list, false);
            assertEquals(screen.getResources().getDimensionPixelSize(R.dimen.settings_entry_height), row.getMinimumHeight());
            assertTrue(row.getMinimumHeight() >= screen.getResources().getDimensionPixelSize(R.dimen.touch_target));
        } finally { controller.pause().stop().destroy(); }
    }

    @Test @Config(qualifiers = TV)
    public void backInTheContentPaneReturnsToTheListBeforeLeaving() {
        ActivityController<StreamSettings> controller = open();
        try {
            StreamSettings screen = controller.get();
            ListView list = sections(screen);
            list.setSelection(row(list, "audio"));
            settle(screen);
            key(screen, KeyEvent.KEYCODE_DPAD_CENTER);
            settle(screen);
            assertTrue(content(screen).hasFocus());
            screen.getOnBackPressedDispatcher().onBackPressed();
            settle(screen);
            assertTrue(sections(screen).hasFocus());
            assertFalse(screen.isFinishing());
            screen.getOnBackPressedDispatcher().onBackPressed();
            settle(screen);
            assertTrue(screen.isFinishing());
        } finally { controller.pause().stop().destroy(); }
    }

    @Test @Config(qualifiers = WIDE)
    public void theSearchOverTheSectionsIsAlwaysThereAndResultsFillTheRightPane() {
        ActivityController<StreamSettings> controller = open();
        try {
            StreamSettings screen = controller.get();
            SearchView view = screen.findViewById(R.id.settings_search);
            assertEquals(View.VISIBLE, view.getVisibility());
            view.setQuery("bitrate", false);
            settle(screen);
            android.app.Fragment results = screen.getFragmentManager().findFragmentById(R.id.stream_settings);
            assertTrue(results instanceof StreamSettings.SettingsFragment);
            assertTrue("the list of sections stays", screen.getFragmentManager()
                    .findFragmentById(R.id.settings_sections) instanceof StreamSettings.RootFragment);
            // A result opens its setting in its section and Back returns to the results.
            android.preference.PreferenceScreen results0 = ((StreamSettings.SettingsFragment) results).getPreferenceScreen();
            Preference result = firstLeaf(results0);
            assertNotNull(result);
            assertEquals("search_result_seekbar_bitrate_kbps", result.getKey());
            assertNull(results0.findPreference("search_result_automatic_bitrate"));
            result.getOnPreferenceClickListener().onPreferenceClick(result);
            settle(screen);
            assertEquals("video", shownSection(screen));
            assertEquals("", view.getQuery().toString());

            PreferenceManager.getDefaultSharedPreferences(screen).edit()
                    .putBoolean(PreferenceConfiguration.BITRATE_USER_SET_PREF_STRING, true).commit();
            screen.showSection("audio");
            settle(screen);
            view.setQuery("bitrate", false);
            settle(screen);
            result = firstLeaf(((StreamSettings.SettingsFragment) screen.getFragmentManager()
                    .findFragmentById(R.id.stream_settings)).getPreferenceScreen());
            assertNotNull(result);
            assertEquals("with a bitrate of one's own the setting of that name comes first",
                    "search_result_seekbar_bitrate_kbps", result.getKey());
        } finally { controller.pause().stop().destroy(); }
    }

    @Test @Config(qualifiers = WIDE)
    public void pickingASectionEndsTheSearch() {
        ActivityController<StreamSettings> controller = open();
        try {
            StreamSettings screen = controller.get();
            SearchView view = screen.findViewById(R.id.settings_search);
            screen.openSearch();
            view.setQuery("bitrate", false);
            settle(screen);
            ListView list = sections(screen);
            Preference audio = (Preference) list.getItemAtPosition(row(list, "audio"));
            audio.getOnPreferenceClickListener().onPreferenceClick(audio);
            settle(screen);
            assertEquals("", view.getQuery().toString());
            assertEquals("audio", shownSection(screen));
        } finally { controller.pause().stop().destroy(); }
    }

    @Test @Config(qualifiers = WIDE)
    public void aDeepLinkOpensItsSectionWithTheSettingSelectedAndFocused() {
        android.content.Intent intent = StreamSettings.intent(
                org.robolectric.RuntimeEnvironment.getApplication(), "audio", "list_audio_config");
        ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class, intent).setup().visible();
        try {
            StreamSettings screen = controller.get();
            settle(screen);
            settle(screen);
            assertEquals("audio", shownSection(screen));
            ListView list = content(screen);
            assertEquals("list_audio_config", ((Preference) list.getSelectedItem()).getKey());
            assertTrue(list.hasFocus());
        } finally { controller.pause().stop().destroy(); }
    }

    @Test
    public void aPhoneSectionKeepsItsSectionAndGainsTheListWhenTheScreenTurnsWide() {
        ActivityController<StreamSettings> phone = open();
        android.os.Bundle state = new android.os.Bundle();
        try {
            StreamSettings screen = phone.get();
            screen.showSection("advanced");
            settle(screen);
            phone.saveInstanceState(state);
        } finally { phone.pause().stop().destroy(); }
        org.robolectric.RuntimeEnvironment.setQualifiers("+" + WIDE);
        ActivityController<StreamSettings> wide = Robolectric.buildActivity(StreamSettings.class).setup(state).visible();
        try {
            StreamSettings screen = wide.get();
            settle(screen);
            assertEquals("advanced", shownSection(screen));
            assertNotNull("the list of sections is back", screen.getFragmentManager().findFragmentById(R.id.settings_sections));
            ListView list = sections(screen);
            assertTrue(list.isItemChecked(row(list, "advanced")));
        } finally { wide.pause().stop().destroy(); }
    }

    private static final String PHONE = "w411dp-h800dp-port-mdpi";

    /** Saves the screen the way the system does before it destroys it. */
    private static android.os.Bundle save(ActivityController<StreamSettings> controller) {
        android.os.Bundle state = new android.os.Bundle();
        controller.saveInstanceState(state);
        controller.pause().stop().destroy();
        return state;
    }

    private static ActivityController<StreamSettings> restore(String qualifiers, android.os.Bundle state) {
        org.robolectric.RuntimeEnvironment.setQualifiers("+" + qualifiers);
        ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup(state).visible();
        settle(controller.get());
        return controller;
    }

    @Test @Config(qualifiers = WIDE)
    public void theRailOpensAtItsTopWithEssentialsFirstAlsoWhenRecreatedWide() {
        ActivityController<StreamSettings> first = open();
        ListView rail = sections(first.get());
        assertEquals("essentials", ((Preference) rail.getItemAtPosition(0)).getKey());
        assertEquals(0, rail.getFirstVisiblePosition());
        assertEquals("the first row stands whole", rail.getListPaddingTop(), rail.getChildAt(0).getTop());
        ActivityController<StreamSettings> second = restore(WIDE, save(first));
        try {
            ListView list = sections(second.get());
            assertEquals("essentials", ((Preference) list.getItemAtPosition(0)).getKey());
            assertEquals("essentials", shownSection(second.get()));
        } finally { second.pause().stop().destroy(); }
    }

    /** The first selection put Video at the rail's top, so a rail that fits its screen opened with Presets cut in half. */
    @Test @Config(qualifiers = "w1280dp-h840dp-land-mdpi")
    public void theFirstSelectionLeavesTheRailWhereItIs() {
        ActivityController<StreamSettings> controller = open();
        try {
            StreamSettings screen = controller.get();
            ListView list = sections(screen);
            int video = row(list, "video");
            int top = list.getChildAt(video).getTop();
            StreamSettings.selectInPlace(list, video);
            settle(screen);
            assertEquals(0, list.getFirstVisiblePosition());
            assertEquals("the row stays where it stood", top, list.getChildAt(video).getTop());
        } finally { controller.pause().stop().destroy(); }
    }

    @Test @Config(qualifiers = WIDE)
    public void aPickedSectionSurvivesAWideRecreation() {
        ActivityController<StreamSettings> first = open();
        first.get().showSection("audio");
        settle(first.get());
        ActivityController<StreamSettings> second = restore(WIDE, save(first));
        try {
            assertEquals("audio", shownSection(second.get()));
            ListView list = sections(second.get());
            assertTrue(list.isItemChecked(row(list, "audio")));
        } finally { second.pause().stop().destroy(); }
    }

    @Test @Config(qualifiers = WIDE)
    public void narrowingTheScreenShowsTheListWhenNoSectionWasPicked() {
        ActivityController<StreamSettings> wide = open();
        assertEquals("essentials", shownSection(wide.get()));
        ActivityController<StreamSettings> phone = restore(PHONE, save(wide));
        try {
            StreamSettings screen = phone.get();
            assertNull("one pane", screen.findViewById(R.id.settings_sections));
            assertNull("the pane of the wide layout is gone", screen.getFragmentManager().findFragmentById(R.id.settings_sections));
            assertShowsTheList(screen);
        } finally { phone.pause().stop().destroy(); }
    }

    @Test @Config(qualifiers = WIDE)
    public void narrowingTheScreenKeepsAPickedSection() {
        ActivityController<StreamSettings> wide = open();
        wide.get().showSection("streaming");
        settle(wide.get());
        ActivityController<StreamSettings> phone = restore(PHONE, save(wide));
        try {
            assertEquals("streaming", shownSection(phone.get()));
            assertNull(phone.get().getFragmentManager().findFragmentById(R.id.settings_sections));
        } finally { phone.pause().stop().destroy(); }
    }

    @Test
    public void aPhoneOverviewGainsASectionNotASecondListWhenTheScreenTurnsWide() {
        ActivityController<StreamSettings> phone = open();
        phone.get().showSection(null);
        settle(phone.get());
        assertTrue(phone.get().getFragmentManager().findFragmentById(R.id.stream_settings) instanceof StreamSettings.RootFragment);
        ActivityController<StreamSettings> wide = restore(WIDE, save(phone));
        try {
            StreamSettings screen = wide.get();
            assertEquals("essentials", shownSection(screen));
            assertTrue(screen.getFragmentManager().findFragmentById(R.id.settings_sections) instanceof StreamSettings.RootFragment);
        } finally { wide.pause().stop().destroy(); }
    }

    private static android.content.res.Configuration resized(StreamSettings screen, int widthDp, int heightDp) {
        android.content.res.Configuration config = new android.content.res.Configuration(screen.getResources().getConfiguration());
        config.screenWidthDp = widthDp;
        config.screenHeightDp = heightDp;
        config.smallestScreenWidthDp = Math.min(widthDp, heightDp);
        config.orientation = widthDp > heightDp ? android.content.res.Configuration.ORIENTATION_LANDSCAPE :
                android.content.res.Configuration.ORIENTATION_PORTRAIT;
        return config;
    }

    @Test @Config(qualifiers = WIDE)
    public void crossingTheTwoPaneWidthRecreatesTheScreen() {
        ActivityController<StreamSettings> controller = open();
        StreamSettings screen = controller.get();
        try {
            assertNotNull(screen.findViewById(R.id.settings_sections));
            // A window resize (split screen, freeform) does not recreate an activity that handles screenSize itself.
            controller.configurationChange(resized(screen, 1000, 700));
            assertFalse("still two panes: kept", screen.isDestroyed());
            controller.configurationChange(resized(screen, 411, 800));
            ShadowLooper.idleMainLooper(300, TimeUnit.MILLISECONDS);
            assertTrue("one pane: recreated for the other layout", screen.isDestroyed());
        } finally {
            try { controller.pause().stop().destroy(); } catch (RuntimeException ignored) { /* already recreated */ }
        }
    }

    @Test @Config(qualifiers = WIDE)
    public void backFromAResultReturnsToTheSearchResults() {
        ActivityController<StreamSettings> controller = open();
        try {
            StreamSettings screen = controller.get();
            screen.showSection("audio");
            settle(screen);
            screen.openSearch();
            SearchView view = screen.findViewById(R.id.settings_search);
            view.setQuery("bitrate", false);
            settle(screen);
            Preference result = firstLeaf(((StreamSettings.SettingsFragment) screen.getFragmentManager()
                    .findFragmentById(R.id.stream_settings)).getPreferenceScreen());
            result.getOnPreferenceClickListener().onPreferenceClick(result);
            settle(screen);
            assertEquals("", view.getQuery().toString());
            assertEquals("video", shownSection(screen));
            screen.getOnBackPressedDispatcher().onBackPressed();
            settle(screen);
            assertEquals("the query is back", "bitrate", view.getQuery().toString());
            assertEquals("the results are showing", screen.getString(R.string.settings_search_results),
                    screen.getTitle().toString());
            screen.getOnBackPressedDispatcher().onBackPressed();
            settle(screen);
            assertEquals("the section it came from", "audio", shownSection(screen));
        } finally { controller.pause().stop().destroy(); }
    }

    /** Review, TV preview: "Search results" stood beside the bar's back arrow and again over the pane. Once, on every form. */
    @Test @Config(qualifiers = WIDE)
    public void searchResultsAreNamedOnceBesideTwoPanes() {
        searchResultsAreNamedOnce();
    }

    @Test @Config(qualifiers = TV)
    public void searchResultsAreNamedOnceOnATv() {
        searchResultsAreNamedOnce();
    }

    @Test @Config(qualifiers = PHONE)
    public void searchResultsAreNamedOnceOnAPhone() {
        searchResultsAreNamedOnce();
    }

    private static void searchResultsAreNamedOnce() {
        ActivityController<StreamSettings> controller = open();
        try {
            StreamSettings screen = controller.get();
            screen.openSearch();
            SearchView view = screen.findViewById(R.id.settings_search);
            view.setQuery("controller", true);
            settle(screen);
            String title = screen.getString(R.string.settings_search_results);
            java.util.List<View> named = new java.util.ArrayList<>();
            collectShown(screen.getWindow().getDecorView(), title, named);
            assertEquals("named once: " + named, 1, named.size());
        } finally { controller.pause().stop().destroy(); }
    }

    private static void collectShown(View view, String text, java.util.List<View> found) {
        if (view instanceof android.widget.TextView && view.isShown()
                && text.contentEquals(((android.widget.TextView) view).getText())) found.add(view);
        if (!(view instanceof android.view.ViewGroup)) return;
        android.view.ViewGroup group = (android.view.ViewGroup) view;
        for (int i = 0; i < group.getChildCount(); i++) collectShown(group.getChildAt(i), text, found);
    }

    @Test @Config(qualifiers = WIDE)
    public void clickingThePresetRowKeepsTheShownSectionMarked() {
        ActivityController<StreamSettings> controller = open();
        try {
            StreamSettings screen = controller.get();
            screen.showSection("audio");
            settle(screen);
            ListView list = sections(screen);
            String key = "stream_presets";
            int position = row(list, key);
            list.performItemClick(list.getChildAt(position - list.getFirstVisiblePosition()), position, list.getItemIdAtPosition(position));
            settle(screen);
            assertTrue(key + " leaves the shown section marked", list.isItemChecked(row(list, "audio")));
            assertFalse(key + " is not marked", list.isItemChecked(row(list, key)));
        } finally { controller.pause().stop().destroy(); }
    }

    private static Preference firstLeaf(android.preference.PreferenceGroup group) {
        for (int i = 0; i < group.getPreferenceCount(); i++) {
            Preference preference = group.getPreference(i);
            if (preference instanceof android.preference.PreferenceGroup) {
                Preference found = firstLeaf((android.preference.PreferenceGroup) preference);
                if (found != null) return found;
            } else if (preference.getOnPreferenceClickListener() != null) {
                return preference;
            }
        }
        return null;
    }

    /** Left is the way back from every row: on a slider's it changed the bitrate instead, and stored it. OK opens the slider. */
    @Test @Config(qualifiers = TV)
    public void leftOnASlidersRowGoesBackToTheSectionsAndChangesNothing() {
        ActivityController<StreamSettings> controller = open();
        try {
            StreamSettings screen = controller.get();
            android.content.SharedPreferences stored = android.preference.PreferenceManager.getDefaultSharedPreferences(screen);
            // The slider has a row only with a bitrate of one's own.
            stored.edit().putBoolean(PreferenceConfiguration.BITRATE_USER_SET_PREF_STRING, true).commit();
            ListView list = sections(screen);
            list.setSelection(row(list, "video"));
            settle(screen);
            key(screen, KeyEvent.KEYCODE_DPAD_RIGHT);
            settle(screen);
            ListView pane = content(screen);
            pane.setSelection(row(pane, "seekbar_bitrate_kbps"));
            settle(screen);
            assertTrue("on the slider", pane.getSelectedItem() instanceof SeekBarPreference);
            Object before = stored.getAll().get("seekbar_bitrate_kbps");
            org.robolectric.shadows.ShadowDialog.reset();
            key(screen, KeyEvent.KEYCODE_DPAD_LEFT);
            settle(screen);
            assertTrue("Left returns to the sections", sections(screen).hasFocus());
            assertEquals("and moves nothing", before, stored.getAll().get("seekbar_bitrate_kbps"));

            key(screen, KeyEvent.KEYCODE_DPAD_RIGHT);
            settle(screen);
            assertTrue(content(screen).getSelectedItem() instanceof SeekBarPreference);
            key(screen, KeyEvent.KEYCODE_DPAD_CENTER);
            settle(screen);
            android.app.Dialog dialog = org.robolectric.shadows.ShadowDialog.getLatestDialog();
            assertNotNull("OK opens the slider", dialog);
            assertTrue(dialog.isShowing());
            dialog.dismiss();
        } finally { controller.pause().stop().destroy(); }
    }

    /** The list ends where the search field's gap does: without room of its own over the first row, its focus ring lost its top edge. */
    @Test @Config(qualifiers = TV)
    public void theFirstSectionsRingHasRoomUnderTheSearch() {
        ActivityController<StreamSettings> controller = open();
        try {
            StreamSettings screen = controller.get();
            ListView list = sections(screen);
            int ring = screen.getResources().getDimensionPixelSize(R.dimen.settings_list_inset);
            View first = list.getChildAt(0);
            assertTrue("room over the first row: " + first.getTop(), first.getTop() >= ring);
            int[] row = new int[2], search = new int[2];
            View field = screen.findViewById(R.id.settings_search_field);
            first.getLocationInWindow(row);
            field.getLocationInWindow(search);
            assertEquals("it stands as far under the search as before", screen.getResources().getDimensionPixelSize(R.dimen.space_s),
                    row[1] - search[1] - field.getHeight());
        } finally { controller.pause().stop().destroy(); }
    }

    /** With a controller one pane starts on its first section. Nothing had the focus, and Down went to Search in the far corner. */
    @Test @Config(qualifiers = "w832dp-h468dp-land-xhdpi")
    public void openedWithKeysOnePaneStartsOnItsFirstSection() {
        androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(false);
        try {
            ActivityController<StreamSettings> controller = open();
            try {
                StreamSettings screen = controller.get();
                assertNull("one pane", screen.findViewById(R.id.settings_sections));
                ListView list = content(screen);
                assertTrue("the list has the keys, not " + screen.findViewById(android.R.id.content).findFocus(), list.hasFocus());
                assertEquals(row(list, "essentials"), list.getSelectedItemPosition());
            } finally { controller.pause().stop().destroy(); }
        } finally {
            androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(true);
        }
    }

    /** The window gives its first focus before the list has rows, and to what is over it: seen on a real handheld, where Down then went to Search. */
    @Test @Config(qualifiers = "w832dp-h468dp-land-xhdpi")
    public void openedWithKeysTheListTakesTheFocusTheWindowGaveToATab() {
        opensOn(null);
    }

    @Test @Config(qualifiers = WIDE)
    public void openedWithKeysBesideAPageTheSectionsTakeItFromTheScope() {
        opensOn(R.id.settings_scope);
    }

    /** The window gave its first focus to the empty field before the sections were there: a real TV opened its keyboard, which kept every key. */
    @Test @Config(qualifiers = TV)
    public void onATelevisionTheEmptySearchNeverTakesTheFirstFocus() {
        theFieldWaitsForTheSections();
    }

    @Test @Config(qualifiers = WIDE)
    public void besideAPageTheEmptySearchNeverTakesTheFirstFocus() {
        theFieldWaitsForTheSections();
    }

    private static void theFieldWaitsForTheSections() {
        androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(false);
        try {
            ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).create().start().postCreate(null).resume();
            try {
                StreamSettings screen = controller.get();
                View search = screen.findViewById(R.id.settings_search);
                assertFalse("the field took the focus before the sections were there", search.requestFocus());
                screen.getWindow().getDecorView().restoreDefaultFocus();
                assertFalse("the window gave it to the field", search.hasFocus());
                controller.visible();
                settle(screen);
                assertTrue("the sections have the keys, not " + screen.findViewById(android.R.id.content).findFocus(), sections(screen).hasFocus());
                assertTrue("later the field is there for the keys again", search.requestFocus());
            } finally { controller.pause().stop().destroy(); }
        } finally {
            androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(true);
        }
    }

    private static void opensOn(Integer first) {
        androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(false);
        try {
            ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).create().start().postCreate(null).resume();
            try {
                StreamSettings screen = controller.get();
                View given = first != null ? screen.findViewById(first) : ((android.view.ViewGroup) screen.findViewById(R.id.shell_home).getParent()).getFocusables(View.FOCUS_DOWN).get(0);
                assertTrue("the window's pick", given.requestFocus());
                controller.visible();
                settle(screen);
                View sections = screen.findViewById(R.id.settings_sections);
                assertEquals(first != null, sections != null);
                ListView list = sections != null ? sections(screen) : content(screen);
                assertTrue("the list has the keys, not " + screen.findViewById(android.R.id.content).findFocus(), list.hasFocus());
                assertEquals(row(list, sections != null ? screen.section : "essentials"), list.getSelectedItemPosition());
            } finally { controller.pause().stop().destroy(); }
        } finally {
            androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(true);
        }
    }

    /** A real handheld opens every window in touch mode, also after a key. The next key then wakes the focus, and it woke on Search. */
    @Test @Config(qualifiers = "w832dp-h468dp-land-xhdpi")
    public void theFirstKeyOnOnePaneLandsOnItsFirstSection() {
        androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(true);
        ActivityController<StreamSettings> controller = open();
        try {
            StreamSettings screen = controller.get();
            ListView list = content(screen);
            assertFalse("nothing has the focus under a finger", list.hasFocus());
            touchMode(screen, false);
            settle(screen);
            assertTrue("the list has the keys, not " + screen.findViewById(android.R.id.content).findFocus(), list.hasFocus());
            assertEquals(row(list, "essentials"), list.getSelectedItemPosition());
        } finally { controller.pause().stop().destroy(); }
    }

    /** With the list the keys were on gone, the window gave the focus to Back over the section, and to Search over the list again. */
    @Test @Config(qualifiers = "w832dp-h468dp-land-xhdpi")
    public void withKeysOnePaneGoesToTheSectionsRowsAndBackToItsRow() {
        androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(false);
        try {
            ActivityController<StreamSettings> controller = open();
            try {
                StreamSettings screen = controller.get();
                settle(screen);
                assertTrue("the list has the keys", content(screen).hasFocus());
                screen.activateSection("audio", true);
                settle(screen);
                assertEquals("audio", screen.section);
                assertTrue("the section's rows have them, not " + screen.findViewById(android.R.id.content).findFocus(), content(screen).hasFocus());
                screen.onBackPressed();
                settle(screen);
                assertNull(screen.section);
                ListView list = content(screen);
                assertTrue("the list again, not " + screen.findViewById(android.R.id.content).findFocus(), list.hasFocus());
                assertEquals("on the row it was left by", row(list, "audio"), list.getSelectedItemPosition());
            } finally { controller.pause().stop().destroy(); }
        } finally {
            androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(true);
        }
    }

    /** The results were the same page as the list of sections, so the way back from them left the focus on Back. */
    @Test @Config(qualifiers = "w832dp-h468dp-land-xhdpi")
    public void withKeysOnePaneGoesFromAResultBackThroughTheResultsToTheSections() {
        androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(false);
        try {
            ActivityController<StreamSettings> controller = open();
            try {
                StreamSettings screen = controller.get();
                settle(screen);
                screen.openSearch();
                SearchView view = screen.findViewById(R.id.settings_search);
                view.setQuery("bitrate", false);
                settle(screen);
                assertTrue("typing keeps the field", view.hasFocus());
                assertTrue(content(screen).requestFocus());
                Preference result = firstLeaf(((StreamSettings.SettingsFragment) screen.getFragmentManager()
                        .findFragmentById(R.id.stream_settings)).getPreferenceScreen());
                result.getOnPreferenceClickListener().onPreferenceClick(result);
                settle(screen);
                assertEquals("video", shownSection(screen));
                assertTrue("the section's rows have the keys, not " + screen.findViewById(android.R.id.content).findFocus(), content(screen).hasFocus());
                screen.getOnBackPressedDispatcher().onBackPressed();
                settle(screen);
                assertEquals("bitrate", view.getQuery().toString());
                assertTrue("the results, not " + screen.findViewById(android.R.id.content).findFocus(), content(screen).hasFocus());
                screen.getOnBackPressedDispatcher().onBackPressed();
                settle(screen);
                assertShowsTheList(screen);
                assertTrue("the sections, not " + screen.findViewById(android.R.id.content).findFocus(), content(screen).hasFocus());
            } finally { controller.pause().stop().destroy(); }
        } finally {
            androidx.test.platform.app.InstrumentationRegistry.getInstrumentation().setInTouchMode(true);
        }
    }

    /** What the window does itself with the first touch or key. */
    private static void touchMode(StreamSettings screen, boolean touch) {
        Object window = org.robolectric.util.ReflectionHelpers.callInstanceMethod(screen.getWindow().getDecorView(), "getViewRootImpl");
        org.robolectric.util.ReflectionHelpers.callInstanceMethod(window, "ensureTouchModeLocally",
                org.robolectric.util.ReflectionHelpers.ClassParameter.from(boolean.class, touch));
    }
}
