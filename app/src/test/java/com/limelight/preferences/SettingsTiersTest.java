package com.limelight.preferences;

import android.app.Application;
import android.content.Context;
import android.content.pm.PackageManager;
import android.content.res.XmlResourceParser;
import android.preference.Preference;
import android.preference.PreferenceGroup;
import android.preference.PreferenceManager;
import android.preference.PreferenceScreen;

import com.limelight.R;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.xmlpull.v1.XmlPullParser;

import java.util.ArrayList;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import static com.limelight.preferences.SettingsStructureTest.search;
import static com.limelight.preferences.SettingsStructureTest.settle;
import static com.limelight.preferences.SettingsStructureTest.shown;
import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

/** Each section opens on its main rows (settings_tiers.xml); its More row unfolds the rest in place. */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, qualifiers = "en", application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class SettingsTiersTest {
    private static final String ANDROID = "http://schemas.android.com/apk/res/android";

    private static Context context() {
        return RuntimeEnvironment.getApplication();
    }

    @After
    public void clear() {
        PreferenceManager.getDefaultSharedPreferences(context()).edit().clear().commit();
        context().getSharedPreferences("SettingsScreenState", Context.MODE_PRIVATE).edit().clear().commit();
    }

    /** preferences.xml: each section's keys in order, with the key each row depends on. */
    private static Map<String, List<String>> sectionKeys(Map<String, String> dependencies) throws Exception {
        Map<String, List<String>> sections = new LinkedHashMap<>();
        String section = null;
        try (XmlResourceParser parser = context().getResources().getXml(R.xml.preferences)) {
            for (int event = parser.getEventType(); event != XmlPullParser.END_DOCUMENT; event = parser.next()) {
                if (event != XmlPullParser.START_TAG) continue;
                String key = parser.getAttributeValue(ANDROID, "key");
                if (key == null) continue;
                if (parser.getName().equals("PreferenceCategory")) {
                    section = StreamSettings.sectionOf(key);
                    assertNotNull(key + " belongs to a section", section);
                    continue;
                }
                sections.computeIfAbsent(section, s -> new ArrayList<>()).add(key);
                String dependency = parser.getAttributeValue(ANDROID, "dependency");
                if (dependency != null) dependencies.put(key, dependency);
            }
        }
        return sections;
    }

    /** The keys of the rows a section's list shows now, More row included. */
    private static List<String> visible(StreamSettings.SettingsFragment fragment) {
        List<String> keys = new ArrayList<>();
        PreferenceScreen screen = fragment.getPreferenceScreen();
        for (int i = 0; i < screen.getPreferenceCount(); i++) {
            PreferenceGroup group = (PreferenceGroup) screen.getPreference(i);
            assertTrue(group.getKey() + " shows with no row", group.getPreferenceCount() > 0);
            keys.addAll(SettingsStructureTest.keys(group));
        }
        return keys;
    }

    private static StreamSettings.SettingsFragment openFolded(StreamSettings screen, String section) {
        screen.moreOpen.remove(section);
        screen.showSection(section);
        settle(screen);
        return (StreamSettings.SettingsFragment) shown(screen);
    }

    private static void click(Preference preference) {
        preference.getOnPreferenceClickListener().onPreferenceClick(preference);
    }

    @Test
    public void everyMainKeyIsARowOfItsSectionAndNoSectionHasMoreThanEight() throws Exception {
        Map<String, List<String>> sections = sectionKeys(new LinkedHashMap<>());
        for (String section : StreamSettings.SECTIONS.keySet()) {
            List<String> main = StreamSettings.mainKeys(context(), section);
            assertTrue(section + " has at most 8 main rows", main.size() <= 8);
            assertFalse(section + " has main rows", main.isEmpty());
            assertEquals(section + " lists a key twice", main.size(), new HashSet<>(main).size());
            for (String key : main) {
                assertTrue(key + " is a row of " + section, sections.get(section).contains(key));
            }
            // The main rows come first, in the tier's order (Customize's switches sit among them), then the More row.
            List<String> rows = sections.get(section);
            if (SettingsEssentials.SECTION.equals(section)) {
                // Quick settings also borrows controls from their primary sections.
                assertEquals(section + " shows its main rows", main, rows);
                continue;
            }
            List<String> first = new ArrayList<>(rows.subList(0, rows.indexOf(StreamSettings.MORE_PREFIX + section)));
            assertEquals(section + " opens on its main rows, then More", main, first);
        }
    }

    @Test
    public void noRowDeclaresADependencyBecauseRowsThatDoNotApplyAreHidden() throws Exception {
        Map<String, String> dependencies = new LinkedHashMap<>();
        sectionKeys(dependencies);
        assertEquals("rows hide through SettingRules instead of greying", new LinkedHashMap<>(), dependencies);
    }

    @Test
    public void turningOnTheOverlayMakesItsAppearanceReachableUnderMore() {
        android.content.SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context());
        prefs.edit().putBoolean("checkbox_enable_perf_overlay", true).commit();
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            StreamSettings.SettingsFragment streaming = openFolded(screen, "streaming");
            List<String> folded = visible(streaming);
            assertTrue(folded.contains("checkbox_enable_perf_overlay"));
            click(streaming.findPreference("more_streaming"));
            settle(screen);
            List<String> open = visible(streaming);
            for (String key : new String[]{SettingRules.OVERLAY_POSITION, SettingRules.OVERLAY_SIZE, SettingRules.OVERLAY_OPACITY}) {
                assertFalse(key, folded.contains(key));
                assertTrue(key, open.contains(key));
            }
        }
    }

    /** A row hidden because its switch is off leaves the More count, and comes back in its place when it is on. */
    @Test
    public void aHiddenDependentRowLeavesTheMoreCountAndComesBack() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            android.content.SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context());
            prefs.edit().putBoolean("checkbox_dual_screen", false).commit();
            StreamSettings.SettingsFragment fragment = openFolded(screen, "streaming");
            click(fragment.findPreference("more_streaming"));
            settle(screen);
            assertFalse(visible(fragment).contains("list_resolution_screen2"));
            prefs.edit().putBoolean("checkbox_dual_screen", true).commit();
            settle(screen);
            List<String> shown = visible(fragment);
            assertEquals("back right after its switch", shown.indexOf("checkbox_dual_screen") + 1,
                    shown.indexOf("list_resolution_screen2"));
            click(fragment.findPreference("more_streaming"));
            settle(screen);
            assertFalse(visible(fragment).contains("list_resolution_screen2"));
        }
    }

    /** The Controller page starts with the rows of the chosen part, whichever tier they are of; the rest stands as in every section. */
    private static List<String> besideThePart(StreamSettings screen, String section, StreamSettings.SettingsFragment fragment) {
        List<String> rows = visible(fragment);
        if (!StreamSettings.CONTROLLER_SECTION.equals(section)) return rows;
        List<String> part = SettingsStructureTest.keys((PreferenceGroup) fragment.getPreferenceScreen().getPreference(0));
        assertFalse(part.isEmpty());
        assertTrue(part + " are of the chosen part", screen.controllerPart.keys.containsAll(part));
        List<String> rest = rows.subList(part.size(), rows.size());
        assertTrue("no row stands twice", java.util.Collections.disjoint(part, rest));
        return new ArrayList<>(rest);
    }

    @Test
    public void eachSectionOpensOnItsMainRowsAndItsMoreRowShowsEveryOtherInPlace() throws Exception {
        shadowOf(context().getPackageManager()).setSystemFeature(PackageManager.FEATURE_TOUCHSCREEN, true);
        Map<String, List<String>> sections = sectionKeys(new LinkedHashMap<>());
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            for (String section : StreamSettings.SECTIONS.keySet()) {
                String moreKey = StreamSettings.MORE_PREFIX + section;
                StreamSettings.SettingsFragment fragment = openFolded(screen, section);
                List<String> folded = besideThePart(screen, section, fragment);
                Preference more = fragment.findPreference(moreKey);
                if (SettingsEssentials.SECTION.equals(section)) {
                    assertNull(more);
                    List<String> expected = new ArrayList<>(SettingsEssentials.KEYS);
                    expected.retainAll(folded);
                    assertEquals("quick controls retain their order without duplicates", expected, folded);
                    assertTrue(folded.contains(PreferenceConfiguration.BITRATE_PREF_STRING));
                    assertEquals(4, fragment.getPreferenceScreen().getPreferenceCount());
                    continue;
                }
                if (sections.get(section).stream().noneMatch(key -> !key.equals(moreKey) &&
                        StreamSettings.foldsInSection(context(), section, key))) {
                    // Debug: every row is main, so nothing folds and the More row stays hidden.
                    assertFalse(section + " has no More row to open", folded.contains(moreKey));
                    List<String> rows = new ArrayList<>(sections.get(section));
                    rows.remove(moreKey);
                    assertTrue(section + " shows only its rows", rows.containsAll(folded));
                    continue;
                }
                assertEquals(section + " ends on its More row", moreKey, folded.get(folded.size() - 1));
                assertTrue("a D-pad reaches the More row", more.isSelectable() && more.isEnabled());
                assertEquals("the fold has one plain label, never the section name again",
                        screen.getString(R.string.settings_more), String.valueOf(more.getTitle()));
                for (String key : folded) {
                    assertFalse(key + " folds in " + section, StreamSettings.foldsInSection(context(), section, key));
                }

                click(more);
                settle(screen);
                List<String> open = besideThePart(screen, section, fragment);
                // Nothing is lost: every row of the section is main or behind the More row (or behind Customize, or
                // does not apply on this device or with these values).
                List<String> unfolded = new ArrayList<>(open);
                unfolded.removeAll(folded);
                assertFalse(section + " unfolds rows", unfolded.isEmpty());
                for (String key : unfolded) {
                    assertTrue(key + " was folded in " + section, StreamSettings.foldsInSection(context(), section, key));
                }
                assertEquals("the label stays plain when the rows unfold",
                        screen.getString(R.string.settings_more), String.valueOf(more.getTitle()));
                // In place: the rows keep the order of preferences.xml.
                List<String> order = new ArrayList<>(sections.get(section));
                order.retainAll(open);
                assertEquals(section + " keeps its order", order, open);

                click(more);
                settle(screen);
                assertEquals(section + " folds again", folded, besideThePart(screen, section, fragment));
            }
        }
    }

    /** nightjar#61: someone who always opens More had to do it on every visit. It stays as they left it, per section. */
    @Test
    public void aMoreRowStaysAsTheUserLeftItBetweenVisits() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            StreamSettings.SettingsFragment fragment = openFolded(screen, "audio");
            click(fragment.findPreference("more_audio"));
            settle(screen);
        }
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            assertEquals("only that section", new HashSet<>(java.util.Collections.singleton("audio")), screen.moreOpen);
            screen.showSection("audio");
            settle(screen);
            StreamSettings.SettingsFragment audio = (StreamSettings.SettingsFragment) shown(screen);
            assertEquals(screen.getString(R.string.settings_more),
                    String.valueOf(audio.findPreference("more_audio").getTitle()));
            assertTrue("its folded rows show", visible(audio).stream().anyMatch(key -> StreamSettings.foldsInSection(context(), "audio", key)));

            // Closing it again is kept too.
            click(audio.findPreference("more_audio"));
            settle(screen);
        }
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            assertTrue(controller.get().moreOpen.isEmpty());
        }
    }

    /** A search result or link opens the More row for the visit; only the user's own choice stays. */
    @Test
    public void aLinkUnfoldingASectionIsNotKept() {
        android.content.Intent link = StreamSettings.intent(context(), null, foldedKey());
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class, link).setup()) {
            assertFalse(controller.get().moreOpen.isEmpty());
        }
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            assertTrue(controller.get().moreOpen.isEmpty());
        }
    }

    /** A row of the Audio section behind its More row. */
    private static String foldedKey() {
        try {
            List<String> rows = new ArrayList<>(sectionKeys(new LinkedHashMap<>()).get("audio"));
            rows.removeAll(StreamSettings.mainKeys(context(), "audio"));
            for (String row : rows) {
                if (StreamSettings.foldsInSection(context(), "audio", row)) return row;
            }
        } catch (Exception e) {
            throw new AssertionError(e);
        }
        throw new AssertionError("Audio has no folded row");
    }

    @Test
    public void theMoreRowUnfoldsItsRowsUnderTheSamePlainLabel() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            StreamSettings.SettingsFragment fragment = openFolded(screen, "audio");
            Preference more = fragment.findPreference("more_audio");
            int before = visible(fragment).size();
            click(more);
            settle(screen);
            assertTrue("unfolding adds the section's folded rows", visible(fragment).size() > before);
            assertEquals(screen.getString(R.string.settings_more), String.valueOf(more.getTitle()));
        }
    }

    @Test
    public void searchFindsAFoldedRowAndOpeningItUnfoldsItsSection() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            String key = "list_network_grace";
            assertTrue(StreamSettings.foldsInSection(screen, "streaming", key));
            assertFalse(visible(openFolded(screen, "streaming")).contains(key));

            StreamSettings.SettingsFragment results = search(screen, "Network dropout timeout");
            Preference result = results.getPreferenceScreen().findPreference("search_result_" + key);
            assertNotNull("search finds the folded row", result);
            assertNull("search lists no More row", results.getPreferenceScreen().findPreference("search_result_more_streaming"));
            click(result);
            settle(screen);
            StreamSettings.SettingsFragment section = (StreamSettings.SettingsFragment) shown(screen);
            assertTrue("the result's row shows", visible(section).contains(key));
            assertEquals(screen.getString(R.string.settings_more),
                    String.valueOf(section.findPreference("more_streaming").getTitle()));
        }
    }

    @Test
    public void aLinkToAFoldedRowOpensItsSectionUnfolded() {
        android.content.Intent link = StreamSettings.intent(context(), null, "checkbox_show_gyro_diagnostics");
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class, link).setup()) {
            StreamSettings screen = controller.get();
            settle(screen);
            StreamSettings.SettingsFragment section = (StreamSettings.SettingsFragment) shown(screen);
            assertTrue(visible(section).contains("checkbox_show_gyro_diagnostics"));
            assertTrue(screen.moreOpen.contains("debug"));
        }
    }

    @Test
    public void theFoldSurvivesARecreate() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            StreamSettings.SettingsFragment fragment = openFolded(screen, "audio");
            click(fragment.findPreference("more_audio"));
            controller.recreate();
            StreamSettings again = controller.get();
            settle(again);
            assertTrue(again.moreOpen.contains("audio"));
        }
    }

    @Test
    public void diagnosticsSitInDebug() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            for (String key : new String[] {"checkbox_show_gyro_diagnostics",
                    "latency_benchmark", "export_latency_csv"}) {
                assertEquals(key, "debug", StreamSettings.sectionOfKey(screen, key));
            }
            screen.moreOpen.add("debug");
            screen.showSection("debug");
            settle(screen);
            PreferenceGroup diagnostics = (PreferenceGroup) ((StreamSettings.SettingsFragment) shown(screen))
                    .getPreferenceScreen().findPreference("category_debug_diagnostics");
            assertEquals("checkbox_show_gyro_diagnostics", SettingsStructureTest.keys(diagnostics).get(0));
            assertNull(diagnostics.findPreference("checkbox_link_probe"));
            assertEquals("USB Switch Pro driver", screen.getString(R.string.title_usb_switch_pro));
        }
    }

    @Test
    public void oldSearchTermsOpenTheCombinedBitrateEditor() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            StreamSettings.SettingsFragment video = SettingsStructureTest.open(screen, "video");
            BitrateSeekBarPreference bitrate = (BitrateSeekBarPreference) video.findPreference("seekbar_bitrate_kbps");
            assertEquals(screen.getString(R.string.bitrate_mode_auto), bitrate.getValueText());
            for (String query : new String[] {"Adaptive bitrate", "Automatic bitrate", "Bitrate"}) {
                PreferenceScreen results = search(screen, query).getPreferenceScreen();
                Preference result = results.findPreference("search_result_seekbar_bitrate_kbps");
                assertNotNull(query, result);
                assertEquals(screen.getString(R.string.title_seekbar_bitrate), String.valueOf(result.getTitle()));
                assertNull(results.findPreference("search_result_automatic_bitrate"));
                assertNull(results.findPreference("search_result_lower_bitrate"));
                assertNull(results.findPreference("search_result_checkbox_rate_change_bitrate"));
            }
            assertNull(SettingsStructureTest.open(screen, "debug").findPreference("checkbox_rate_change_bitrate"));
        }
    }

    /** The summary line a row of the section's list shows, or null when it shows none. */
    private static String rowSummary(StreamSettings.SettingsFragment fragment, String key) {
        android.widget.ListView list = fragment.getView().findViewById(android.R.id.list);
        int position = StreamSettings.RootFragment.positionOf(list, key);
        assertTrue(key + " is listed", position >= 0);
        android.view.View row = list.getAdapter().getView(position, null, list);
        android.widget.TextView summary = row.findViewById(android.R.id.summary);
        return summary == null || summary.getVisibility() != android.view.View.VISIBLE ||
                summary.getText().length() == 0 ? null : summary.getText().toString();
    }

    @Test
    public void germanLabelsSayNoExperimentell() {
        Context german = context().createConfigurationContext(configuration("de"));
        assertEquals("Switch Pro per USB", german.getString(R.string.title_usb_switch_pro));
        for (int id : new int[] {R.string.title_client_roaming, R.string.title_usb_forwarding,
                R.string.files_menu}) {
            assertFalse(german.getString(id), german.getString(id).contains("xperiment"));
        }
    }

    private static android.content.res.Configuration configuration(String language) {
        android.content.res.Configuration configuration = new android.content.res.Configuration(
                context().getResources().getConfiguration());
        configuration.setLocale(new java.util.Locale(language));
        return configuration;
    }

    @Test
    public void searchFindsThePixelFormatInExpert() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            StreamSettings.SettingsFragment results = search(screen, screen.getString(R.string.title_enable_sdr10));
            assertNotNull(results.getPreferenceScreen().findPreference("search_result_checkbox_enable_sdr_10bit"));
        }
    }

    /** nightjar#422: a customized (non-default) setting stays visible outside its closed More fold. */
    @Test
    public void aCustomizedFoldedRowStaysSurfacedOutsideClosedMoreFold() {
        String key = "checkbox_mute_audio";
        assertTrue(StreamSettings.foldsInSection(context(), "audio", key));
        android.content.SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(context());
        prefs.edit().putBoolean(key, true).commit();

        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            StreamSettings.SettingsFragment fragment = openFolded(screen, "audio");
            assertFalse("Audio fold remains closed", screen.moreOpen.contains("audio"));
            assertTrue("customized folded row stays visible", visible(fragment).contains(key));

            // Resetting it back to default keeps it for this visit so focus is not yanked away.
            prefs.edit().putBoolean(key, false).commit();
            settle(screen);
            assertTrue("row remains visible for the current visit after reset", visible(fragment).contains(key));
        }

        // On the next visit, the default-valued row folds back behind More settings.
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            StreamSettings.SettingsFragment fragment = openFolded(screen, "audio");
            assertFalse("default row folds away again on the next visit", visible(fragment).contains(key));
        }

        // Dynamic-default preference (checkbox_small_icon_mode) is detected as customized too.
        boolean smallDefault = PreferenceConfiguration.getDefaultSmallMode(context());
        prefs.edit().putBoolean(PreferenceConfiguration.SMALL_ICONS_PREF_STRING, !smallDefault).commit();
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            StreamSettings.SettingsFragment fragment = openFolded(screen, "app");
            assertTrue("customized dynamic-default row stays visible",
                    visible(fragment).contains(PreferenceConfiguration.SMALL_ICONS_PREF_STRING));
        }

        // Compound backing key reset (checkbox_yuv444 -> sharp_color) stays visible for the visit.
        prefs.edit().putBoolean(PreferenceConfiguration.YUV444_PREF_STRING, true).commit();
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            StreamSettings.SettingsFragment fragment = openFolded(screen, "advanced");
            assertTrue("customized sharp_color stays visible",
                    visible(fragment).contains(StreamSettings.SHARP_COLOR_KEY));
            prefs.edit().putBoolean(PreferenceConfiguration.YUV444_PREF_STRING, false).commit();
            settle(screen);
            assertTrue("reset sharp_color stays visible for the current visit",
                    visible(fragment).contains(StreamSettings.SHARP_COLOR_KEY));
        }
    }
}
