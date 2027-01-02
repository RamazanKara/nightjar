package com.limelight.preferences;

import android.app.Application;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.preference.ListPreference;
import android.preference.Preference;
import android.preference.PreferenceCategory;
import android.preference.PreferenceGroup;
import android.preference.PreferenceManager;
import android.preference.PreferenceScreen;
import android.preference.SwitchPreference;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;
import androidx.appcompat.widget.SearchView;

import com.google.android.material.color.MaterialColors;
import com.limelight.binding.video.DisplayFrameRatePolicy;
import com.limelight.HelpTopicsActivity;
import com.limelight.R;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowLooper;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class SettingsStructureTest {
    /** These tests walk the whole list of sections: More settings is open, as for a user who chose it. */
    @org.junit.Before
    public void openMoreSettings() {
        StreamSettings.rememberRail(org.robolectric.RuntimeEnvironment.getApplication(), true);
    }

    private static ActivityController<StreamSettings> settings() {
        ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class);
        controller.get().savedPcReader = task -> { };
        return controller;
    }

    /** Exercise the preference tree without laying out a window and binding list rows on every change. */
    static ActivityController<StreamSettings> startPreferences(SettingDevices devices) {
        ActivityController<StreamSettings> controller = settings();
        if (devices != null) controller.get().devices = devices;
        // Android grants this to the app itself; with USB the screen listens for controllers being plugged in.
        shadowOf(RuntimeEnvironment.getApplication()).grantPermissions(
                RuntimeEnvironment.getApplication().getPackageName() + ".DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION");
        controller.create().start().postCreate(null).resume().postResume();
        return controller;
    }

    static void settle(StreamSettings screen) {
        ShadowLooper.idleMainLooper(150, TimeUnit.MILLISECONDS);
        screen.getFragmentManager().executePendingTransactions();
    }

    static android.app.Fragment shown(StreamSettings screen) {
        return screen.getFragmentManager().findFragmentById(R.id.stream_settings);
    }

    /** Opens a section with its More row open, so every row shows (SettingsTiersTest covers the fold). */
    static StreamSettings.SettingsFragment open(StreamSettings screen, String section) {
        screen.moreOpen.add(section);
        screen.showSection(section);
        settle(screen);
        return (StreamSettings.SettingsFragment) shown(screen);
    }

    static List<String> keys(PreferenceGroup group) {
        List<String> keys = new ArrayList<>();
        for (int i = 0; i < group.getPreferenceCount(); i++) keys.add(group.getPreference(i).getKey());
        return keys;
    }

    static StreamSettings.SettingsFragment search(StreamSettings screen, String query) {
        ((SearchView) screen.findViewById(R.id.settings_search)).setQuery(query, false);
        settle(screen);
        return (StreamSettings.SettingsFragment) shown(screen);
    }

    /** Empties the search field; a phone's list of sections comes back when no section was open. */
    static android.app.Fragment clearSearch(StreamSettings screen) {
        ((SearchView) screen.findViewById(R.id.settings_search)).setQuery("", false);
        settle(screen);
        return shown(screen);
    }

    /** The group title above the search result for a setting, or null when the setting is not found. */
    static CharSequence resultGroup(StreamSettings.SettingsFragment fragment, String key) {
        PreferenceScreen results = fragment.getPreferenceScreen();
        for (int i = 0; i < results.getPreferenceCount(); i++) {
            Preference item = results.getPreference(i);
            if (item instanceof PreferenceGroup && ((PreferenceGroup) item).findPreference("search_result_" + key) != null) {
                return item.getTitle();
            }
        }
        return null;
    }

    private static void touchscreen() {
        shadowOf(RuntimeEnvironment.getApplication().getPackageManager())
                .setSystemFeature(PackageManager.FEATURE_TOUCHSCREEN, true);
    }

    private static SharedPreferences prefs() {
        return PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication());
    }

    @Before
    public void aScreenWithArr() {
        DisplayFrameRatePolicy.vrrOfferedOverride = true;
    }

    @After
    public void clear() {
        prefs().edit().clear().commit();
        DisplayFrameRatePolicy.vrrOfferedOverride = null;
    }

    @Test
    public void essentialsEditTheExistingDefaultsAndCustomizationIsSeparate() {
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            StreamSettings screen = controller.get();
            settle(screen);
            assertNull("a phone opens on the list of sections", screen.section);
            screen.showSection("essentials");
            settle(screen);
            assertEquals(View.VISIBLE, screen.findViewById(R.id.settings_scope).getVisibility());
            StreamSettings.SettingsFragment landing = (StreamSettings.SettingsFragment) shown(screen);
            PreferenceScreen page = landing.getPreferenceScreen();
            assertEquals(4, page.getPreferenceCount());
            assertNotNull(page.findPreference("simple_smoothness"));
            assertNotNull(page.findPreference("simple_picture"));
            assertNotNull(page.findPreference("simple_screen"));
            assertNotNull(page.findPreference("simple_back_to_recommended"));
            assertNotNull(page.findPreference("controllers"));
            assertNotNull(page.findPreference("list_audio_config"));
            assertTrue(page.findPreference("seekbar_bitrate_kbps") instanceof BitrateSeekBarPreference);
            for (String advanced : new String[] {"list_resolution", "list_fps", "automatic_bitrate",
                    "video_format", "lower_bitrate", "frame_pacing", "list_mobile_bitrate_kbps",
                    "checkbox_vrr", "stream_profiles"}) {
                assertNull(advanced, page.findPreference(advanced));
            }
            ListPreference audio = (ListPreference) page.findPreference("list_audio_config");
            String value = audio.getEntryValues()[1].toString();
            audio.setValue(value);
            settle(screen);
            assertEquals(value, prefs().getString("list_audio_config", null));
            assertEquals(value, ((ListPreference) open(screen, "audio").findPreference("list_audio_config")).getValue());
            assertNotNull(open(screen, "simple").getPreferenceScreen().findPreference("simple_picture"));
            assertEquals(SettingsEssentials.SECTION, screen.section);
            assertNotNull(open(screen, "advanced").getPreferenceScreen().findPreference("video_format"));
        }
    }

    @Test
    public void searchingEssentialsFindsTheOriginalRowOnceAndClearingReturnsToDefaults() {
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            StreamSettings screen = controller.get();
            settle(screen);
            PreferenceScreen results = search(screen, "resolution").getPreferenceScreen();
            int matches = 0;
            for (int i = 0; i < results.getPreferenceCount(); i++) {
                Preference item = results.getPreference(i);
                if (item instanceof PreferenceGroup && ((PreferenceGroup) item).findPreference("search_result_list_resolution") != null) matches++;
            }
            assertEquals(1, matches);
            assertTrue("the list of sections is back", clearSearch(screen) instanceof StreamSettings.RootFragment);
            assertNull(screen.section);
        }
    }

    /** Video bitrate and Touch mode wrote their value under the title, the only rows that did. */
    @Test
    public void aRowHoldingOneValueSaysItAtItsEnd() {
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            StreamSettings screen = controller.get();
            settle(screen);
            screen.showSection("video");
            settle(screen);
            StreamSettings.SettingsFragment video = (StreamSettings.SettingsFragment) shown(screen);
            assertEquals("one bitrate value opens a dialog", R.layout.settings_preference_value, video.findPreference("seekbar_bitrate_kbps").getLayoutResource());
            screen.showSection("input");
            settle(screen);
            StreamSettings.SettingsFragment input = (StreamSettings.SettingsFragment) shown(screen);
            assertEquals(R.layout.settings_preference_value, input.findPreference("touch_mode").getLayoutResource());
        }
    }

    @Test
    public void overviewListsTheSectionsInOrder() {
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            StreamSettings screen = controller.get();
            screen.showSection(null);
            settle(screen);
            PreferenceScreen root = ((StreamSettings.RootFragment) shown(screen)).getPreferenceScreen();
            // Debug only on request (Show debug settings) or while one of its settings is changed.
            assertEquals(Arrays.asList("essentials", "customized", "controller", "input", "audio", "app", "more_sections", "stream_presets", "stream_profiles", "video", "display",
                "streaming", "advanced"), keys(root));
            prefs().edit().putBoolean(SettingRules.SHOW_DEBUG, true).commit();
            settle(screen);
            assertEquals(Arrays.asList("essentials", "customized", "controller", "input", "audio", "app", "more_sections", "stream_presets", "stream_profiles", "video", "display",
                "streaming", "advanced", "debug"), keys(root));
            assertEquals(screen.getString(R.string.settings_section_display), root.findPreference("display").getTitle());
            assertNotNull(root.findPreference("display").getSummary());
            assertNotNull(root.findPreference("audio").getSummary());
        }
    }

    /** nightjar#44: profiles hold values of every section, so they sit with the presets, not in Video. */
    @Test
    public void profilesSitUnderThePresetsAndOpenTheirScreen() {
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            StreamSettings screen = controller.get();
            screen.showSection(null);
            settle(screen);
            PreferenceScreen root = ((StreamSettings.RootFragment) shown(screen)).getPreferenceScreen();
            Preference profiles = root.findPreference("stream_profiles");
            assertEquals(screen.getString(R.string.profiles_summary_none), profiles.getSummary().toString());
            profiles.getOnPreferenceClickListener().onPreferenceClick(profiles);
            assertEquals(StreamProfilesActivity.class.getName(),
                    shadowOf(screen).getNextStartedActivity().getComponent().getClassName());

            assertNull("not in Video any more", open(screen, "video").findPreference("stream_profiles"));
        }
    }

    @Test
    public void searchFindsTheProfilesAndItsResultOpensThem() {
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            StreamSettings screen = controller.get();
            settle(screen);
            Preference result = search(screen, screen.getString(R.string.profiles_title))
                    .getPreferenceScreen().findPreference("search_result_stream_profiles");
            assertNotNull(result);
            result.getOnPreferenceClickListener().onPreferenceClick(result);
            assertEquals(StreamProfilesActivity.class.getName(),
                    shadowOf(screen).getNextStartedActivity().getComponent().getClassName());
        }
    }

    @Test
    public void groupsNeverRepeatTheirSectionTitle() {
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            StreamSettings screen = controller.get();
            for (String section : StreamSettings.SECTIONS.keySet()) {
                PreferenceScreen shown = open(screen, section).getPreferenceScreen();
                String title = screen.getString(StreamSettings.sectionTitle(section));
                Set<CharSequence> groups = new HashSet<>();
                for (int i = 0; i < shown.getPreferenceCount(); i++) {
                    PreferenceCategory group = (PreferenceCategory) shown.getPreference(i);
                    assertNotEquals(section, title, String.valueOf(group.getTitle()));
                    assertTrue(section + " repeats a group", group.getTitle() == null || groups.add(group.getTitle()));
                    assertTrue(section + " has an empty group", group.getPreferenceCount() > 0);
                }
                // A single group needs no heading of its own.
                if (shown.getPreferenceCount() == 1) assertNull(section, shown.getPreference(0).getTitle());
            }
        }
    }

    @Test
    public void controllerAndExpertSectionsKeepTuningBehindMore() {
        shadowOf(RuntimeEnvironment.getApplication().getPackageManager())
                .setSystemFeature(PackageManager.FEATURE_USB_HOST, true);
        touchscreen();
        try (ActivityController<StreamSettings> activity = startPreferences(null)) {
            StreamSettings screen = activity.get();
            PreferenceScreen controls = open(screen, "input").getPreferenceScreen();
            // The main rows in an untitled first group, then the More row (open here), then the groups behind it.
            assertEquals(Arrays.asList("category_input_main", "category_more_input"), keys(controls).subList(0, 2));
            assertEquals(Arrays.asList("touch_mode", "checkbox_absolute_mouse_mode",
                    "checkbox_show_onscreen_controls"),
                    keys((PreferenceGroup) controls.getPreference(0)));
            assertEquals(Arrays.asList("category_input_main", "category_more_input", "category_input_settings",
                    "category_keyboard_shortcuts", "category_onscreen_controls"), Arrays.asList(StreamSettings.SECTIONS.get("input")));
            // The controller editor: every controller setting in one place, its main rows first.
            PreferenceScreen controller = open(screen, StreamSettings.CONTROLLER_SECTION).getPreferenceScreen();
            // Before them the rows of the chosen part, the sticks at first (ControllerPartsTest).
            assertEquals(Arrays.asList("controller_part", "category_controller_main", "category_more_controller"),
                    keys(controller).subList(0, 3));
            assertEquals(Arrays.asList("seekbar_deadzone", "seekbar_stick_outer_deadzone", "controller_stick_calibration"),
                    keys((PreferenceGroup) controller.getPreference(0)));
            assertEquals(Arrays.asList(StreamSettings.CONTROLLERS_KEY, "controller_button_mapping", "controller_test",
                    "list_rumble_feel"),
                    keys((PreferenceGroup) controller.getPreference(1)));
            assertEquals("seekbar_trigger_deadzone",
                    keys((PreferenceGroup) controller.findPreference("category_gamepad_settings")).get(0));
            assertEquals(Arrays.asList("category_controller_main", "category_more_controller", "category_controller_shortcuts",
                    "category_gamepad_settings", "category_stream_menu", "category_usb_controllers"),
                    Arrays.asList(StreamSettings.SECTIONS.get(StreamSettings.CONTROLLER_SECTION)));
            // How the menu opens and what it holds, in one place; the keyboard's shortcuts sit with the keyboard.
            PreferenceGroup menu = (PreferenceGroup) open(screen, "controller").findPreference("category_stream_menu");
            assertEquals(Arrays.asList("control_center_favorites", "list_control_center_scale",
                    "checkbox_floating_menu_button"), keys(menu));
            PreferenceGroup keyboard = (PreferenceGroup) open(screen, "input").findPreference("category_keyboard_shortcuts");
            assertEquals("keyboard_shortcuts_editor", keys(keyboard).get(keys(keyboard).size() - 1));
            PreferenceGroup usb = (PreferenceGroup) open(screen, "controller").findPreference("category_usb_controllers");
            assertEquals(Arrays.asList("checkbox_usb_driver", "checkbox_usb_bind_all", "checkbox_usb_dualsense",
                    "checkbox_usb_switch_pro", "checkbox_usb_ask", "checkbox_usb_auto_forwarding"), keys(usb));
            // DualSense haptics shows under the DualSense switch while that is on.
            prefs().edit().putBoolean("checkbox_usb_dualsense", true).commit();
            usb = (PreferenceGroup) open(screen, "controller").findPreference("category_usb_controllers");
            assertEquals(Arrays.asList("checkbox_usb_driver", "checkbox_usb_bind_all", "checkbox_usb_dualsense",
                    "checkbox_usb_dualsense_haptics", "checkbox_usb_switch_pro",
                    "checkbox_usb_ask", "checkbox_usb_auto_forwarding"), keys(usb));
            // The waveform-to-rumble fallback sits with audio-to-haptics, whose output it outranks (#339).
            PreferenceGroup audio = (PreferenceGroup) open(screen, "audio").findPreference("category_audio_settings");
            assertEquals("checkbox_waveform_rumble_fallback", keys(audio).get(keys(audio).size() - 1));
            // Expert keeps codec up front, with color choices under More.
            StreamSettings.SettingsFragment display = open(screen, "display");
            assertNull(display.findPreference("checkbox_yuv444"));
            assertNull(display.getPreferenceScreen().findPreference(StreamSettings.SHARP_COLOR_KEY));
            PreferenceScreen advanced = open(screen, "advanced").getPreferenceScreen();
            assertEquals("video_format", keys((PreferenceGroup) advanced.getPreference(0)).get(0));
            assertNotNull(advanced.findPreference("more_advanced"));
            PreferenceGroup compatibility = (PreferenceGroup) advanced.findPreference("category_advanced_compatibility");
            assertTrue(keys(compatibility).contains(StreamSettings.SHARP_COLOR_KEY));
            assertTrue(keys(compatibility).contains("checkbox_enable_sdr_10bit"));
            assertTrue(StreamSettings.foldsInSection(screen, "advanced", HdrFormatChoice.PREF_KEY));
        }
    }

    /** Every controller shortcut sits in one group, in the order desktop Nightjar draws it (nightjar#452). */
    @Test
    public void everyControllerShortcutIsInOneGroup() {
        prefs().edit().putBoolean("gamepad_radial_wheel", true).commit();
        try (ActivityController<StreamSettings> activity = startPreferences(null)) {
            PreferenceScreen controller = open(activity.get(), StreamSettings.CONTROLLER_SECTION).getPreferenceScreen();
            PreferenceGroup shortcuts = (PreferenceGroup) controller.findPreference("category_controller_shortcuts");
            assertEquals(Arrays.asList("controller_shortcuts_help", "list_gamepad_menu_combo", "list_guide_menu_hold",
                    "back_button", "list_gamepad_quit_combo", "checkbox_mouse_emulation", "analog_scrolling",
                    "checkbox_mouse_emulation_fixed_step", "seekbar_mouse_emulation_sensitivity", "gamepad_radial_wheel",
                    "list_gamepad_radial_wheel_button", "radial_wheel_places", "controller_shortcut_combos",
                    "controller_button_combos", "list_stream_menu_button_y",
                    "list_stream_menu_button_x", "list_stream_menu_button_lb", "list_stream_menu_button_rb"),
                    keys(shortcuts));
            // The first line only says how to open the Control Center: no arrow that promises a page.
            assertEquals(0, shortcuts.findPreference("controller_shortcuts_help").getWidgetLayoutResource());
            java.util.regex.Pattern shortcut = java.util.regex.Pattern.compile(
                    "combo|guide_menu|back_button|radial_wheel|mouse_emulation|stream_menu_button");
            for (int i = 0; i < controller.getPreferenceCount(); i++) {
                PreferenceGroup group = (PreferenceGroup) controller.getPreference(i);
                if (group == shortcuts) continue;
                for (String key : keys(group)) assertFalse(key, shortcut.matcher(key).find());
            }
        }
    }

    @Test
    public void searchNamesTheSectionOnceAndTheGroupWhenThereIsOne() {
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            StreamSettings screen = controller.get();
            StreamSettings.SettingsFragment results = search(screen, "language");
            assertEquals(screen.getString(R.string.settings_section_app), resultGroup(results, "list_languages").toString());
            // Sharpness is always in the list (a PC's upscaler may use it); search finds it and says why it does nothing here.
            StreamSettings.SettingsFragment unused = search(screen, "sharpness");
            assertNotNull(resultGroup(unused, "upscaling_sharpness"));
            assertTrue(String.valueOf(unused.getPreferenceScreen().findPreference("search_result_upscaling_sharpness").getSummary())
                    .contains(screen.getString(R.string.tag_unused_without, screen.getString(R.string.title_upscaling))));
            ((SearchView) screen.findViewById(R.id.settings_search)).setQuery("", false);
            settle(screen);
            prefs().edit().putString("upscaling_mode", "fsr1").commit();
            results = search(screen, "sharpness");
            assertEquals(screen.getString(R.string.settings_section_display) + " · " + screen.getString(R.string.settings_category_image),
                    resultGroup(results, "upscaling_sharpness").toString());
            // Words from the explanation behind a switch's info button still find it.
            assertNotNull(resultGroup(search(screen, "equalizers"), "checkbox_enable_audiofx"));
        }
    }

    /** protocol/policy/search-questions.json: what people type, which every app answers among its first three results. */
    @Test
    public void theSharedQuestionsAreAnsweredAmongTheFirstThree() throws Exception {
        touchscreen();
        mobileData(true);
        org.json.JSONArray questions = new org.json.JSONArray(new String(java.nio.file.Files.readAllBytes(
                java.nio.file.Paths.get("../protocol/policy/search-questions.json")), java.nio.charset.StandardCharsets.UTF_8));
        assertEquals(62, questions.length());
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            StreamSettings.SettingsFragment fragment = open(controller.get(), "video");
            List<String> missed = new ArrayList<>();
            int asked = 0;
            for (int i = 0; i < questions.length(); i++) {
                String ask = questions.getJSONObject(i).getString("ask");
                org.json.JSONArray wanted = questions.getJSONObject(i).optJSONArray("android");
                if (wanted == null) continue;
                Set<String> offered = new HashSet<>();
                for (int k = 0; k < wanted.length(); k++) {
                    // This device can lack what a row needs, such as a second screen.
                    if (fragment.allPreferences.containsKey(wanted.getString(k)) && !fragment.hidden.contains(wanted.getString(k))) {
                        offered.add(wanted.getString(k));
                    }
                }
                if (offered.isEmpty()) continue;
                asked++;
                List<String> first = new ArrayList<>();
                for (StreamSettingsSearchAndSummaries.Found row : StreamSettingsSearchAndSummaries.find(fragment, ask)) {
                    if (first.size() < 3) first.add(row.pref.getKey());
                }
                if (java.util.Collections.disjoint(first, offered)) missed.add(ask + " " + first + " not " + offered);
            }
            assertEquals("missed", new ArrayList<String>(), missed);
            assertTrue("asked " + asked, asked >= 40);
        }
    }

    @Test
    public void aResultSaysWhichOfPeoplesWordsFoundItAndAnEmptySearchOffersPages() {
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            StreamSettings screen = controller.get();
            Preference pacing = search(screen, "judder").getPreferenceScreen().findPreference("search_result_frame_pacing");
            assertTrue(String.valueOf(pacing.getSummary()).endsWith(screen.getString(R.string.settings_search_also, "judder")));
            StreamSettings.SettingsFragment nothing = search(screen, "teleport");
            assertEquals(0, nothing.displayedResultCount);
            assertNotNull(nothing.getPreferenceScreen().findPreference("search_result_help"));
        }
    }

    @Test
    public void automaticQualityMinimumsFollowTheMode() {
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            PreferenceScreen video = open(controller.get(), "video").getPreferenceScreen();
            ListPreference mode = (ListPreference) video.findPreference("adaptive_quality_mode");
            assertEquals("off", mode.getValue());
            // Always shown, saying why while Automatic quality is off here: the stream menu can turn it on for a PC or
            // one stream (SettingRules.NOTE_ROWS).
            String reason = RuntimeEnvironment.getApplication().getString(com.limelight.R.string.tag_unused_without,
                    RuntimeEnvironment.getApplication().getString(com.limelight.R.string.title_adaptive_quality_setting));
            assertTrue(String.valueOf(video.findPreference("adaptive_quality_min_resolution").getSummary()).contains(reason));
            assertTrue(String.valueOf(video.findPreference("adaptive_quality_min_fps").getSummary()).contains(reason));
            mode.setValue("motion");
            settle(controller.get());
            assertTrue(video.findPreference("adaptive_quality_min_resolution").isEnabled());
            assertTrue(video.findPreference("adaptive_quality_min_fps").isEnabled());
            assertFalse(String.valueOf(video.findPreference("adaptive_quality_min_fps").getSummary()).contains(reason));
            mode.setValue("off");
            settle(controller.get());
            assertNotNull(video.findPreference("adaptive_quality_min_resolution"));
            assertNotNull(video.findPreference("adaptive_quality_min_fps"));
        }
        // A stored mode shows them when the screen opens.
        prefs().edit().putString("adaptive_quality_mode", "detail").commit();
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            assertTrue(open(controller.get(), "video").getPreferenceScreen().findPreference("adaptive_quality_min_fps").isEnabled());
        }
    }

    private static void mobileData(boolean has) {
        shadowOf(RuntimeEnvironment.getApplication().getPackageManager())
                .setSystemFeature(PackageManager.FEATURE_TELEPHONY, has);
    }

    @Test
    public void mobileDataRowsShowOnlyWithMobileDataOrAValueThatStillActs() {
        // A TV or a Wi-Fi tablet: no mobile data rows, in their sections or in search, and roaming offers no Any network.
        mobileData(false);
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            StreamSettings screen = controller.get();
            assertNull(resultGroup(search(screen, "mobile data"), "list_mobile_bitrate_kbps"));
            ((SearchView) screen.findViewById(R.id.settings_search)).setQuery("", false);
            settle(screen);
            assertNull(open(screen, "video").getPreferenceScreen().findPreference("list_mobile_bitrate_kbps"));
            PreferenceScreen streaming = open(screen, "streaming").getPreferenceScreen();
            assertNotNull(streaming.findPreference("checkbox_client_roaming"));
            assertEquals(2, SwitchPairChoice.ROAMING.offered(screen, prefs()));
        }
        // A value set earlier still acts on a metered Wi-Fi, so it stays to undo it.
        prefs().edit().putString("list_mobile_bitrate_kbps", "10000").putBoolean("checkbox_roaming_metered", true).commit();
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            StreamSettings screen = controller.get();
            assertNotNull(open(screen, "video").getPreferenceScreen().findPreference("list_mobile_bitrate_kbps"));
            assertEquals(3, SwitchPairChoice.ROAMING.offered(screen, prefs()));
        }
        prefs().edit().clear().commit();
        mobileData(true);
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            StreamSettings screen = controller.get();
            assertNotNull(resultGroup(search(screen, "mobile data"), "list_mobile_bitrate_kbps"));
            ((SearchView) screen.findViewById(R.id.settings_search)).setQuery("", false);
            settle(screen);
            assertNotNull(open(screen, "video").getPreferenceScreen().findPreference("list_mobile_bitrate_kbps"));
            assertEquals(3, SwitchPairChoice.ROAMING.offered(screen, prefs()));
        }
    }

    @Test
    public void roamingIsOneChoice() {
        mobileData(true);
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            PreferenceScreen streaming = open(controller.get(), "streaming").getPreferenceScreen();
            Preference roaming = streaming.findPreference("checkbox_client_roaming");
            assertEquals(controller.get().getString(R.string.roaming_not_metered), String.valueOf(roaming.getSummary()));
            assertNull("one row", streaming.findPreference("checkbox_roaming_metered"));
        }
    }

    @Test
    public void playOverTheInternetIsOnInConnection() {
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            StreamSettings screen = controller.get();
            assertNotNull(resultGroup(search(screen, "Play over the internet"), "checkbox_internet_play"));
            ((SearchView) screen.findViewById(R.id.settings_search)).setQuery("", false);
            settle(screen);
            PreferenceGroup connection = (PreferenceGroup) open(screen, "streaming").getPreferenceScreen()
                    .findPreference("category_streaming_connection");
            assertTrue(((SwitchPreference) connection.findPreference("checkbox_internet_play")).isChecked());
        }
    }

    @Test
    public void automaticUsbForwardingIsOnAndShownWithoutAnotherSwitch() {
        shadowOf(RuntimeEnvironment.getApplication().getPackageManager())
                .setSystemFeature(PackageManager.FEATURE_USB_HOST, true);
        touchscreen();
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            PreferenceScreen controls = open(controller.get(), StreamSettings.CONTROLLER_SECTION).getPreferenceScreen();
            assertNull(controls.findPreference("checkbox_usb_forwarding"));
            assertTrue(((SwitchPreference) controls.findPreference("checkbox_usb_auto_forwarding")).isChecked());
        }
    }

    // Moonlight V+'s clipboard sync is an established feature there: off until asked, but no Experimental label.
    @Test
    public void clipboardSyncIsOffAndShown() {
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            PreferenceScreen input = open(controller.get(), "input").getPreferenceScreen();
            SwitchPreference sync = (SwitchPreference) input.findPreference("checkbox_clipboard_sync");
            assertFalse(sync.isChecked());
            assertEquals(controller.get().getString(R.string.title_clipboard_sync), String.valueOf(sync.getTitle()));
            assertFalse(String.valueOf(sync.getTitle()).contains("Experimental"));
        }
    }

    @Test
    public void adaptiveRefreshHidesFramePacingAndTheLowerRefreshRate() {
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            // Rows that do not apply are hidden, not greyed (SettingRules), and come back in place.
            PreferenceScreen display = open(controller.get(), "display").getPreferenceScreen();
            SwitchPreference vrr = (SwitchPreference) display.findPreference("checkbox_vrr");
            assertNotNull(display.findPreference("frame_pacing"));
            assertNotNull(display.findPreference("checkbox_reduce_refresh_rate"));
            vrr.setChecked(true);
            assertNull(display.findPreference("frame_pacing"));
            assertNull(display.findPreference("checkbox_reduce_refresh_rate"));
            assertNull(open(controller.get(), "essentials").getPreferenceScreen().findPreference("frame_pacing"));
            display = open(controller.get(), "display").getPreferenceScreen();
            vrr = (SwitchPreference) display.findPreference("checkbox_vrr");
            vrr.setChecked(false);
            assertNotNull(display.findPreference("frame_pacing"));
            assertNotNull(display.findPreference("checkbox_reduce_refresh_rate"));
        }
    }

    @Test
    public void variableRefreshRateIsASimpleSwitch() {
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            StreamSettings.SettingsFragment fragment = open(controller.get(), "display");
            assertNull("no row of its own for Real VRR", fragment.findPreference("checkbox_real_vrr"));
            SwitchPreference vrr = (SwitchPreference) fragment.findPreference("checkbox_vrr");
            assertNotNull(vrr);
            assertFalse(vrr.isChecked());
            vrr.setChecked(true);
            assertTrue(prefs().getBoolean("checkbox_vrr", false));
            vrr.setChecked(false);
            assertFalse(prefs().getBoolean("checkbox_vrr", true));
        }
    }

    @Test
    public void gpuDriverIsHiddenWithoutAnArm64AdrenoOrMaliGpu() {
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            StreamSettings.SettingsFragment advanced = open(controller.get(), "advanced");
            assertNull(advanced.getPreferenceScreen().findPreference("gpu_driver"));
            assertNull(resultGroup(search(controller.get(), "GPU driver"), "gpu_driver"));
        }
    }

    @Test
    @Config(sdk = 30, shadows = {com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
            GpuDriverSettingsTest.SupportedDriverStore.class},
            instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.binding.video"})
    public void gpuDriverIsShownOnArm64AdrenoAndMaliDevices() {
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            StreamSettings screen = controller.get();
            Preference driver = open(screen, "advanced").getPreferenceScreen().findPreference("gpu_driver");
            assertNotNull(driver);
            assertEquals(screen.getString(R.string.gpu_driver_system), driver.getSummary().toString());
            // It is an expert option now, no longer next to upscaling.
            assertNull(open(screen, "display").getPreferenceScreen().findPreference("gpu_driver"));
        }
    }

    @Test
    @Config(sdk = 30, shadows = {com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
            com.limelight.binding.video.GpuDriverStoreTest.MaliOnlyGpu.class},
            instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.binding.video"})
    public void maliDeviceShowsCustomGpuDriver() {
        org.robolectric.shadows.ShadowBuild.setSupportedAbis(new String[] {"arm64-v8a"});
        try (ActivityController<StreamSettings> controller = startPreferences(null)) {
            StreamSettings screen = controller.get();
            PreferenceScreen advanced = open(screen, "advanced").getPreferenceScreen();
            assertNotNull("Custom GPU driver row must show on arm64 Mali devices",
                    advanced.findPreference("gpu_driver"));
        }
    }

    @Test
    public void switchRowsShowNoOnOffTextAndDisabledRowsLookDisabled() {
        touchscreen();
        try (ActivityController<StreamSettings> controller = settings().setup()) {
            StreamSettings screen = controller.get();
            StreamSettings.SettingsFragment display = open(screen, "display");
            FrameLayout parent = new FrameLayout(screen);
            SwitchPreference color = (SwitchPreference) open(screen, "advanced").findPreference("checkbox_enable_sdr_10bit");
            View row = color.getView(null, parent);
            // Its line says what it does, never On or Off, which its switch shows; the whole explanation is a long press away.
            TextView line = row.findViewById(android.R.id.summary);
            assertEquals(View.VISIBLE, line.getVisibility());
            assertEquals(HelpLine.of(screen, screen.getString(R.string.summary_enable_sdr10)).toString(), line.getText().toString());
            assertNotNull(row.getTag(R.id.preference_help));
            // Two sentences: the line has the first, and a button beside the switch says there is more.
            View more = row.findViewById(R.id.preference_info);
            assertEquals(View.VISIBLE, more.getVisibility());
            more.performClick();
            AlertDialog whole = (AlertDialog) ShadowDialog.getLatestDialog();
            assertTrue(whole.isShowing());
            whole.dismiss();
            int enabledTitle = ((TextView) row.findViewById(android.R.id.title)).getCurrentTextColor();

            // Rows that do not apply are hidden now; a row greyed for another reason (old SHIELD HDR) looks disabled.
            color.setEnabled(false);
            View disabled = color.getView(null, parent);
            assertFalse(disabled.isEnabled());
            assertNotEquals(enabledTitle, ((TextView) disabled.findViewById(android.R.id.title)).getCurrentTextColor());
            // Its explanation still opens, to say why it is unavailable.
            View info = disabled.findViewById(R.id.preference_info);
            assertTrue(info.isEnabled());
            info.performClick();
            AlertDialog explanation = (AlertDialog) ShadowDialog.getLatestDialog();
            assertTrue(explanation.isShowing());
            explanation.dismiss();

            // A host-dependent switch says so briefly.
            TextView hostLine = open(screen, "audio").findPreference("checkbox_enable_mic").getView(null, parent)
                    .findViewById(android.R.id.summary);
            assertEquals(View.VISIBLE, hostLine.getVisibility());
            assertEquals(screen.getString(R.string.settings_needs_host_support), hostLine.getText().toString());
        }
    }

    @Test
    public void resetAsksWithADestructiveConfirmation() {
        try (ActivityController<StreamSettings> controller = settings().setup()) {
            StreamSettings screen = controller.get();
            Preference reset = open(screen, "app").findPreference("reset_all");
            reset.getOnPreferenceClickListener().onPreferenceClick(reset);
            AlertDialog confirm = (AlertDialog) ShadowDialog.getLatestDialog();
            assertTrue(confirm.isShowing());
            // Visually isolated outlined soft-danger control (theme-aware Day/Night/HC).
            android.widget.Button positive = confirm.getButton(AlertDialog.BUTTON_POSITIVE);
            assertEquals(com.google.android.material.color.MaterialColors.getColor(positive, R.attr.nightjarDangerText, 0),
                    positive.getCurrentTextColor());
            assertEquals(R.drawable.button_danger, shadowOf(confirm.getButton(AlertDialog.BUTTON_POSITIVE).getBackground())
                    .getCreatedFromResId());
            confirm.getButton(AlertDialog.BUTTON_NEGATIVE).performClick();
        }
    }

    @Test
    public void helpOpensTheBundledPage() {
        try (ActivityController<StreamSettings> controller = settings().setup()) {
            StreamSettings screen = controller.get();
            Preference help = open(screen, "app").findPreference("help");
            help.getOnPreferenceClickListener().onPreferenceClick(help);
            assertEquals(HelpTopicsActivity.class.getName(),
                    shadowOf(screen).getNextStartedActivity().getComponent().getClassName());
        }
    }

    @Test
    public void fullFrameRateOfMediaTekTuningIsOfferedOnTvsOnly() {
        touchscreen();
        for (String feature : new String[] {"", PackageManager.FEATURE_LEANBACK, "amazon.hardware.fire_tv"}) {
            boolean tv = !feature.isEmpty();
            shadowOf(RuntimeEnvironment.getApplication().getPackageManager()).setSystemFeature(feature, tv);
            try (ActivityController<StreamSettings> controller = settings().setup()) {
                StreamSettings.SettingsFragment fragment = open(controller.get(), "advanced");
                controller.get().hasMediaTekDecoder = true;
                android.preference.ListPreference list = (android.preference.ListPreference)
                        fragment.findPreference(PreferenceConfiguration.MTK_LOW_LATENCY_MODE_PREF_STRING);
                list.setEntryValues(R.array.mtk_low_latency_mode_values);
                list.setEntries(R.array.mtk_low_latency_mode_names);
                list.setValue("tv_full_rate");
                StreamSettingsRowBindings.showKnownPcRows(fragment);
                assertEquals("imported from a TV", tv ? "tv_full_rate" : "auto", list.getValue());
                assertNotNull("the row names its choice", list.getEntry());
                List<CharSequence> values = java.util.Arrays.asList(list.getEntryValues());
                assertEquals("tv " + feature, tv, values.contains("tv_full_rate"));
                assertEquals(list.getEntries().length, values.size());
                assertTrue(values.containsAll(java.util.Arrays.asList("auto", "boost", "off")));
            } finally {
                shadowOf(RuntimeEnvironment.getApplication().getPackageManager()).setSystemFeature(feature, false);
            }
        }
    }

    @Test
    public void steamHapticsTargetIsHiddenOnTvAndDevicesWithoutAVibrator() {
        touchscreen();
        // Standard phone with vibrator: shown in Controller > Controllers.
        android.os.Vibrator vibrator = (android.os.Vibrator)
                RuntimeEnvironment.getApplication().getSystemService(android.content.Context.VIBRATOR_SERVICE);
        shadowOf(vibrator).setHasVibrator(true);
        shadowOf(RuntimeEnvironment.getApplication().getPackageManager())
                .setSystemFeature(PackageManager.FEATURE_LEANBACK, false);
        try (ActivityController<StreamSettings> controller = settings().setup()) {
            PreferenceScreen prefs = open(controller.get(), StreamSettings.CONTROLLER_SECTION).getPreferenceScreen();
            assertNotNull(prefs.findPreference(PreferenceConfiguration.STEAM_HAPTICS_TARGET_PREF_STRING));
        }

        // Android TV: hidden.
        shadowOf(RuntimeEnvironment.getApplication().getPackageManager())
                .setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        try (ActivityController<StreamSettings> controller = settings().setup()) {
            PreferenceScreen prefs = open(controller.get(), StreamSettings.CONTROLLER_SECTION).getPreferenceScreen();
            assertNull(prefs.findPreference(PreferenceConfiguration.STEAM_HAPTICS_TARGET_PREF_STRING));
        } finally {
            shadowOf(RuntimeEnvironment.getApplication().getPackageManager())
                    .setSystemFeature(PackageManager.FEATURE_LEANBACK, false);
        }

        // Device without vibrator: hidden.
        shadowOf(vibrator).setHasVibrator(false);
        try (ActivityController<StreamSettings> controller = settings().setup()) {
            PreferenceScreen prefs = open(controller.get(), StreamSettings.CONTROLLER_SECTION).getPreferenceScreen();
            assertNull(prefs.findPreference(PreferenceConfiguration.STEAM_HAPTICS_TARGET_PREF_STRING));
        } finally {
            shadowOf(vibrator).setHasVibrator(true);
        }
    }

    @Test
    public void touchModeHelpKeepsThePickerOpen() {
        try (ActivityController<StreamSettings> controller = settings().setup()) {
            StreamSettings screen = controller.get();
            Preference touch = open(screen, "input").findPreference("touch_mode");
            assertEquals(screen.getResources().getStringArray(R.array.stream_touch_modes)[0], touch.getSummary().toString());
            touch.getOnPreferenceClickListener().onPreferenceClick(touch);
            AlertDialog picker = (AlertDialog) ShadowDialog.getLatestDialog();
            picker.getButton(AlertDialog.BUTTON_NEUTRAL).performClick();
            ShadowLooper.idleMainLooper();
            AlertDialog help = (AlertDialog) ShadowDialog.getLatestDialog();
            assertNotSame(picker, help);
            assertTrue(picker.isShowing());
            assertEquals(screen.getString(R.string.settings_touch_mode_help),
                    ((TextView) help.findViewById(android.R.id.message)).getText().toString());
            help.dismiss();
            picker.dismiss();
        }
    }

    /** A button only where it has something to add: a row whose line is the whole explanation stays plain. */
    @Test
    public void aSwitchHasTheButtonExactlyWhereItsLineLeavesSomethingOut() {
        touchscreen();
        try (ActivityController<StreamSettings> controller = settings().setup()) {
            StreamSettings screen = controller.get();
            FrameLayout parent = new FrameLayout(screen);
            int plain = 0, more = 0;
            for (String section : new String[] {"video", "display", "audio", "controller", "app"}) {
                android.preference.PreferenceScreen page = open(screen, section).getPreferenceScreen();
                for (MaterialSwitchPreference row : switches(page, new java.util.ArrayList<>())) {
                    if (!row.isEnabled() || row.getExplanation() == null) continue;
                    View view = row.getView(null, parent);
                    String line = ((TextView) view.findViewById(android.R.id.summary)).getText().toString();
                    String said = row.getExplanation().toString().trim();
                    boolean whole = said.equals(line) || said.equals(line + ".");
                    assertEquals(row.getKey() + ": " + line, whole ? View.GONE : View.VISIBLE, view.findViewById(R.id.preference_info).getVisibility());
                    if (whole) plain++;
                    else more++;
                }
            }
            assertTrue("both kinds: " + plain + " and " + more, plain > 0 && more > 0);
        }
    }

    private static java.util.List<MaterialSwitchPreference> switches(android.preference.PreferenceGroup group, java.util.List<MaterialSwitchPreference> into) {
        for (int i = 0; i < group.getPreferenceCount(); i++) {
            Preference row = group.getPreference(i);
            if (row instanceof MaterialSwitchPreference) into.add((MaterialSwitchPreference) row);
            else if (row instanceof android.preference.PreferenceGroup) switches((android.preference.PreferenceGroup) row, into);
        }
        return into;
    }
}
