package com.limelight.preferences;

import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.preference.Preference;
import android.preference.PreferenceFragment;
import android.preference.PreferenceGroup;
import android.preference.PreferenceManager;
import android.preference.PreferenceScreen;
import android.preference.TwoStatePreference;
import android.view.InputDevice;

import com.limelight.R;
import com.limelight.binding.input.touch.TouchMode;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.function.BiConsumer;

import static com.limelight.preferences.SettingsStructureTest.keys;
import static com.limelight.preferences.SettingsStructureTest.open;
import static com.limelight.preferences.SettingsStructureTest.resultGroup;
import static com.limelight.preferences.SettingsStructureTest.search;
import static com.limelight.preferences.SettingsStructureTest.settle;
import static com.limelight.preferences.SettingsStructureTest.shown;
import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

/**
 * Settings shows the rows that can do something: Debug only with Show debug settings or a changed Debug setting, and the
 * rows that can leave (SettingRules.leavesWhenIdle) only in the mode or on the device they act in, or while they hold a changed value.
 * Search finds every one of them.
 */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, qualifiers = "en", application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class SettingsHideTest {
    /** A touch-screen handheld with nothing attached, that does not fold. */
    static final SettingDevices NOTHING_ATTACHED = new Devices();

    /** Device facts a test switches. */
    static final class Devices implements SettingDevices {
        boolean touchpad, mouse, stylus, keyboard, leAudioEarbuds, folds, television, touchscreen = true;
        @Override public boolean touchscreen() { return touchscreen; }
        @Override public boolean touchpad() { return touchpad; }
        @Override public boolean mouse() { return mouse; }
        @Override public boolean stylus() { return stylus; }
        @Override public boolean keyboard() { return keyboard; }
        @Override public boolean leAudioEarbuds() { return leAudioEarbuds; }
        @Override public boolean folds() { return folds; }
        @Override public boolean television() { return television; }
    }

    private final Devices devices = new Devices();

    private static Context context() {
        return RuntimeEnvironment.getApplication();
    }

    private static SharedPreferences prefs() {
        return PreferenceManager.getDefaultSharedPreferences(context());
    }

    private static SharedPreferences gameInfoKeys() {
        return com.limelight.console.GameInfo.keyPrefs(context());
    }

    @Before
    public void touchscreen() {
        shadowOf(context().getPackageManager()).setSystemFeature(PackageManager.FEATURE_TOUCHSCREEN, true);
    }

    @After
    public void clear() {
        prefs().edit().clear().commit();
        gameInfoKeys().edit().clear().commit();
        context().getSharedPreferences("SettingsScreenState", Context.MODE_PRIVATE).edit().clear().commit();
        for (String name : new String[] {StreamProfiles.PREFERENCES, "AppStreamSettings", "HostStreamProfiles", "AdaptiveQuality"}) {
            context().getSharedPreferences(name, Context.MODE_PRIVATE).edit().clear().commit();
        }
    }

    private ActivityController<StreamSettings> start() {
        return SettingsStructureTest.startPreferences(devices);
    }

    private ActivityController<StreamSettings> startVisible() {
        ActivityController<StreamSettings> built = Robolectric.buildActivity(StreamSettings.class);
        built.get().devices = devices;
        built.get().savedPcReader = task -> { };
        return built.setup();
    }

    /** The keys of the rows a section's list shows now. */
    private static List<String> visible(StreamSettings.SettingsFragment fragment) {
        List<String> keys = new ArrayList<>();
        PreferenceScreen screen = fragment.getPreferenceScreen();
        for (int i = 0; i < screen.getPreferenceCount(); i++) {
            PreferenceGroup group = (PreferenceGroup) screen.getPreference(i);
            assertTrue(group.getKey() + " shows with no row", group.getPreferenceCount() > 0);
            keys.addAll(keys(group));
        }
        return keys;
    }

    /** Whether the list of sections (the overview, with More settings open) shows this row. */
    private static boolean listed(StreamSettings screen, String row) {
        return ((PreferenceFragment) shown(screen)).getPreferenceScreen().findPreference(row) != null;
    }

    private static Preference result(StreamSettings.SettingsFragment fragment, String key) {
        return fragment.getPreferenceScreen().findPreference("search_result_" + key);
    }

    @Test
    @Config(sdk = {28, 29})
    public void passthroughFormatFollowsAndroidSupportAndTheMoreSwitch() {
        String format = "list_audio_passthrough_format";
        prefs().edit().putString(format, "unknown").commit();
        boolean available = android.os.Build.VERSION.SDK_INT >= 29;
        try (ActivityController<StreamSettings> controller = start()) {
            StreamSettings screen = controller.get();
            StreamSettings.SettingsFragment audio = open(screen, "audio");
            assertTrue(StreamSettings.foldsInSection(context(), "audio", format));
            assertEquals(available, visible(audio).contains(format));
            if (available) {
                android.preference.ListPreference picker = (android.preference.ListPreference) audio.findPreference(format);
                assertArrayEquals(new String[] {"off", "auto", "ac3", "eac3"}, picker.getEntryValues());
                picker.setValue("ac3");
                assertEquals("ac3", prefs().getString(format, null));
                picker.setValue("off");
                assertEquals("off", prefs().getString(format, null));
            }
        }
    }

    @Test
    public void showDebugSettingsIsAnAppSwitchOffByDefaultAndItsValueIsKept() {
        try (ActivityController<StreamSettings> controller = start()) {
            StreamSettings screen = controller.get();
            StreamSettings.SettingsFragment app = open(screen, "app");
            Preference row = app.findPreference(SettingRules.SHOW_DEBUG);
            assertTrue("a row of App", visible(app).contains(SettingRules.SHOW_DEBUG));
            assertTrue("behind App's More row", StreamSettings.foldsInSection(context(), "app", SettingRules.SHOW_DEBUG));
            assertFalse(((TwoStatePreference) row).isChecked());
            assertFalse(prefs().getBoolean(SettingRules.SHOW_DEBUG, true));
            ((TwoStatePreference) row).setChecked(true);
            assertTrue("stored", prefs().getBoolean(SettingRules.SHOW_DEBUG, false));
        }
        try (ActivityController<StreamSettings> controller = start()) {
            StreamSettings.SettingsFragment app = open(controller.get(), "app");
            assertTrue("read back", ((TwoStatePreference) app.findPreference(SettingRules.SHOW_DEBUG)).isChecked());
        }
    }

    @Test
    public void debugIsListedOnlyOnRequestOrWhileOneOfItsSettingsIsChanged() {
        StreamSettings.rememberRail(context(), true);
        try (ActivityController<StreamSettings> controller = start()) {
            StreamSettings screen = controller.get();
            screen.showSection(null);
            settle(screen);
            assertTrue("More settings is open", listed(screen, "advanced"));
            assertFalse("not by default", listed(screen, "debug"));
            prefs().edit().putBoolean(SettingRules.SHOW_DEBUG, true).commit();
            settle(screen);
            assertTrue("with the switch, at once", listed(screen, "debug"));
            prefs().edit().putBoolean(SettingRules.SHOW_DEBUG, false).commit();
            settle(screen);
            assertFalse(listed(screen, "debug"));
            prefs().edit().putBoolean("checkbox_show_gyro_diagnostics", true).commit();
            settle(screen);
            assertTrue("a changed Debug setting keeps it in sight", listed(screen, "debug"));
            prefs().edit().putBoolean("checkbox_show_gyro_diagnostics", false).commit();
            settle(screen);
            assertFalse("back at its default", listed(screen, "debug"));
        }
    }

    @Test
    public void searchFindsADebugSettingAndALinkStillOpensDebug() {
        try (ActivityController<StreamSettings> controller = start()) {
            StreamSettings screen = controller.get();
            StreamSettings.SettingsFragment results = search(screen, "Gyro");
            assertNotNull("found with the switch off", resultGroup(results, "checkbox_show_gyro_diagnostics"));
            result(results, "checkbox_show_gyro_diagnostics").getOnPreferenceClickListener().onPreferenceClick(result(results, "checkbox_show_gyro_diagnostics"));
            settle(screen);
            StreamSettings.SettingsFragment debug = (StreamSettings.SettingsFragment) shown(screen);
            assertTrue("the result opens Debug", visible(debug).contains("checkbox_show_gyro_diagnostics"));
            assertTrue("listed while it shows", screen.debugListed());
        }
        Intent link = StreamSettings.intent(context(), null, "checkbox_show_gyro_diagnostics");
        ActivityController<StreamSettings> built = Robolectric.buildActivity(StreamSettings.class, link);
        built.get().devices = devices;
        built.get().savedPcReader = task -> { };
        try (ActivityController<StreamSettings> controller = built.setup()) {
            settle(controller.get());
            assertTrue("a link into Debug opens it", visible((StreamSettings.SettingsFragment) shown(controller.get())).contains("checkbox_show_gyro_diagnostics"));
        }
    }

    /**
     * A row of SettingRules.WHEN_ROWS: its section, what makes it do nothing, what makes it act, and a changed value. A
     * device row's facts come from SettingDevices, whose listener devicesChanged stands in for here
     * (aMouseAttachedOrRemovedShowsOrHidesItsRowsThroughTheListener runs the real one).
     */
    private static final class Row {
        final String key, section;
        final boolean device;
        final BiConsumer<SharedPreferences.Editor, Devices> off, on, changed;

        Row(String key, String section, BiConsumer<SharedPreferences.Editor, Devices> off,
                BiConsumer<SharedPreferences.Editor, Devices> on, BiConsumer<SharedPreferences.Editor, Devices> changed) {
            this(key, section, false, off, on, changed);
        }

        Row(String key, String section, boolean device, BiConsumer<SharedPreferences.Editor, Devices> off,
                BiConsumer<SharedPreferences.Editor, Devices> on, BiConsumer<SharedPreferences.Editor, Devices> changed) {
            this.key = key;
            this.section = section;
            this.device = device;
            this.off = off;
            this.on = on;
            this.changed = changed;
        }
    }

    private static final BiConsumer<SharedPreferences.Editor, Devices> NO_TOUCH_SCREEN = (e, d) -> d.touchscreen = false;
    private static final BiConsumer<SharedPreferences.Editor, Devices> TOUCH_SCREEN = (e, d) -> d.touchscreen = true;

    /** No touch screen, and a changed value. */
    private static BiConsumer<SharedPreferences.Editor, Devices> untouchable(BiConsumer<SharedPreferences.Editor, Devices> changed) {
        return (e, d) -> { d.touchscreen = false; changed.accept(e, d); };
    }

    private static final BiConsumer<SharedPreferences.Editor, Devices> NOTHING = (e, d) -> { };

    private static BiConsumer<SharedPreferences.Editor, Devices> on(String key) {
        return (e, d) -> e.putBoolean(key, true);
    }

    private static BiConsumer<SharedPreferences.Editor, Devices> set(String key, String value) {
        return (e, d) -> e.putString(key, value);
    }

    private static BiConsumer<SharedPreferences.Editor, Devices> number(String key, int value) {
        return (e, d) -> e.putInt(key, value);
    }

    private static final List<Row> ROWS = Arrays.asList(
            new Row("checkbox_vibrate_always", "controller", NOTHING, on("checkbox_vibrate_fallback"), on("checkbox_vibrate_always")),
            new Row("seekbar_mouse_speed", "input", true, NOTHING, (e, d) -> d.mouse = true, number("seekbar_mouse_speed", 150)),
            new Row("checkbox_mouse_nav_buttons", "input", true, NOTHING, (e, d) -> d.mouse = true, on("checkbox_mouse_nav_buttons")),
            new Row("checkbox_local_mouse_cursor", "input", true, NOTHING, (e, d) -> d.mouse = true, on("checkbox_local_mouse_cursor")),
            // The touch rows act in any touch mode (an external display, the stream menu, the second screen): only a
            // device without a touch screen leaves them out.
            new Row("seekbar_trackpad_speed", "input", true, NO_TOUCH_SCREEN, TOUCH_SCREEN, untouchable(number("seekbar_trackpad_speed", 150))),
            new Row("seekbar_local_cursor_speed", "input", true, NO_TOUCH_SCREEN, TOUCH_SCREEN, untouchable(number("seekbar_local_cursor_speed", 150))),
            new Row(SettingRules.ACCELERATION_CURVE, "input", true, NO_TOUCH_SCREEN, TOUCH_SCREEN, untouchable(set(SettingRules.ACCELERATION_CURVE, "strong"))),
            new Row(SettingRules.MOMENTUM_GLIDE, "input", true, NO_TOUCH_SCREEN, TOUCH_SCREEN, untouchable(set(SettingRules.MOMENTUM_GLIDE, "long"))),
            new Row("list_trackpad_area", "input", true, NO_TOUCH_SCREEN, TOUCH_SCREEN, untouchable(set("list_trackpad_area", "right"))),
            new Row("checkbox_multi_touch_finger_taps", "input", true, NO_TOUCH_SCREEN, TOUCH_SCREEN, untouchable(on("checkbox_multi_touch_finger_taps"))),
            new Row("checkbox_finger_tap_on_cancel", "input", true, NO_TOUCH_SCREEN, TOUCH_SCREEN, untouchable(on("checkbox_finger_tap_on_cancel"))),
            new Row("list_three_finger_tap", "input", true, NO_TOUCH_SCREEN, TOUCH_SCREEN, untouchable(set("list_three_finger_tap", "middle_click"))),
            new Row("list_four_finger_tap", "input", true, NO_TOUCH_SCREEN, TOUCH_SCREEN, untouchable(set("list_four_finger_tap", "desktop_controls"))),
            new Row("seekbar_trackpad_scroll_speed", "input", true, NO_TOUCH_SCREEN, TOUCH_SCREEN, untouchable(number("seekbar_trackpad_scroll_speed", 100))),
            new Row("checkbox_right_alt_as_meta", "input", true, NOTHING, (e, d) -> d.keyboard = true, on("checkbox_right_alt_as_meta")),
            new Row("checkbox_pinch_to_zoom", "input", true, NO_TOUCH_SCREEN, TOUCH_SCREEN, untouchable(on("checkbox_pinch_to_zoom"))),
            new Row("checkbox_zoom_follows_pointer", "input", true, NO_TOUCH_SCREEN, TOUCH_SCREEN, untouchable(on("checkbox_zoom_follows_pointer"))),
            new Row("seekbar_trackpad_sensitivity_x", "input", true, NOTHING, (e, d) -> d.touchpad = true, number("seekbar_trackpad_sensitivity_x", 150)),
            new Row("seekbar_trackpad_sensitivity_y", "input", true, NOTHING, (e, d) -> d.touchpad = true, number("seekbar_trackpad_sensitivity_y", 150)),
            new Row("checkbox_trackpad_swap_axis", "input", true, NOTHING, (e, d) -> d.touchpad = true, on("checkbox_trackpad_swap_axis")),
            new Row("checkbox_native_touchpad", "input", true, NOTHING, (e, d) -> d.touchpad = true, on("checkbox_native_touchpad")),
            new Row("stylus_button_primary", "input", true, NOTHING, (e, d) -> d.stylus = true, set("stylus_button_primary", "key_ctrl_z")),
            new Row("stylus_button_secondary", "input", true, NOTHING, (e, d) -> d.stylus = true, set("stylus_button_secondary", "key_shift")),
            new Row("stylus_button_tertiary", "input", true, NOTHING, (e, d) -> d.stylus = true, set("stylus_button_tertiary", "key_space")),
            new Row("stylus_button_tail", "input", true, NOTHING, (e, d) -> d.stylus = true, set("stylus_button_tail", "control_center")),
            new Row("checkbox_back_as_meta", "input", true, NOTHING, (e, d) -> d.keyboard = true, on("checkbox_back_as_meta")),
            new Row("checkbox_sound_as_media", "audio", true, NOTHING, (e, d) -> d.leAudioEarbuds = true, on("checkbox_sound_as_media")),
            new Row("performance_overlay_position", "streaming", NOTHING, (e, d) -> OverlayChoice.save(e, 1),
                    set("performance_overlay_position", "bottom_right")),
            new Row("performance_overlay_size", "streaming", NOTHING, (e, d) -> OverlayChoice.save(e, 1),
                    set("performance_overlay_size", "75")),
            new Row("performance_overlay_panel_opacity", "streaming", NOTHING, (e, d) -> OverlayChoice.save(e, 1),
                    number("performance_overlay_panel_opacity", 60)),
            new Row("list_resolution_screen2", "streaming", NOTHING, on("checkbox_dual_screen"), set("list_resolution_screen2", "1280x720")),
            new Row("upscaling_sharpness", "display", NOTHING, set("upscaling_mode", "fsr1"), number("upscaling_sharpness", 70)),
            new Row(PreferenceConfiguration.COMPACT_OVERLAY_DEVICE_INFO_PREF_STRING, "streaming", NOTHING,
                    (e, d) -> OverlayChoice.save(e, 2), on(PreferenceConfiguration.COMPACT_OVERLAY_DEVICE_INFO_PREF_STRING)),
            new Row("game_info_igdb_client_secret", "advanced", NOTHING,
                    (e, d) -> gameInfoKeys().edit().putString(com.limelight.console.GameInfo.KEY_IGDB_ID, "id").commit(),
                    (e, d) -> gameInfoKeys().edit().putString(com.limelight.console.GameInfo.KEY_IGDB_SECRET, "secret").commit()));

    private void reset(BiConsumer<SharedPreferences.Editor, Devices> state) {
        prefs().edit().clear().commit();
        gameInfoKeys().edit().clear().commit();
        devices.touchpad = devices.mouse = devices.stylus = devices.keyboard = devices.leAudioEarbuds = devices.folds = devices.television = false;
        devices.touchscreen = true;
        SharedPreferences.Editor editor = prefs().edit();
        state.accept(editor, devices);
        editor.commit();
    }

    @Test
    public void everyWhenRowIsTested() {
        List<String> tested = new ArrayList<>();
        for (Row row : ROWS) tested.add(row.key);
        List<String> rows = new ArrayList<>(SettingRules.WHEN_ROWS);
        // Removed on a device without amplitude control, as Robolectric's vibrator is; its rule is Vibrate device for rumble.
        rows.remove("seekbar_vibrate_fallback_strength");
        assertEquals(rows.size(), tested.size());
        assertTrue(tested.containsAll(rows));
    }

    @Test
    public void aRowThatCanDoNothingLeavesTheListAndComesBackWhenItCan() {
        try (ActivityController<StreamSettings> controller = start()) {
            StreamSettings screen = controller.get();
            for (Row row : ROWS) {
                reset(row.off);
                StreamSettings.SettingsFragment fragment = open(screen, row.section);
                assertNotNull(row.key, fragment.findPreference(row.key));
                assertFalse(row.key + " does nothing now", visible(fragment).contains(row.key));
                // The IGDB client ID is set in its own dialog (anIgdbClientIdSetInItsDialogShowsTheSecretAtOnce).
                if (row.key.equals(SettingRules.IGDB_SECRET)) continue;
                // Without leaving the screen: the setting it follows changes (its listener), or the device is attached.
                SharedPreferences.Editor editor = prefs().edit();
                row.on.accept(editor, devices);
                editor.commit();
                if (row.device) fragment.devicesChanged();
                settle(screen);
                assertTrue(row.key + " acts now", visible(fragment).contains(row.key));
            }
        }
    }

    @Test
    public void aRowHoldingAChangedValueStaysAndSaysWhy() {
        try (ActivityController<StreamSettings> controller = start()) {
            StreamSettings screen = controller.get();
            for (Row row : ROWS) {
                reset(row.off);
                SharedPreferences.Editor editor = prefs().edit();
                row.changed.accept(editor, devices);
                editor.commit();
                StreamSettings.SettingsFragment fragment = open(screen, row.section);
                assertTrue(row.key + " holds a changed value", visible(fragment).contains(row.key));
                String reason = SettingRules.whenReason(context(), row.key, prefs(), devices);
                assertNotNull(row.key + " still does nothing", reason);
                CharSequence summary = fragment.findPreference(row.key).getSummary();
                assertTrue(row.key + ": " + summary, summary != null && summary.toString().contains(reason));
            }
        }
    }

    @Test
    public void searchFindsARowThatDoesNothingAndOpeningItShowsIt() {
        try (ActivityController<StreamSettings> controller = start()) {
            StreamSettings screen = controller.get();
            StreamSettings.SettingsFragment results = search(screen, "Trackpad sensitivity X");
            Preference found = result(results, "seekbar_trackpad_sensitivity_x");
            assertNotNull("found without a touchpad", found);
            assertTrue(String.valueOf(found.getSummary()),
                    String.valueOf(found.getSummary()).endsWith(context().getString(R.string.tag_unused_no_touchpad)));
            found.getOnPreferenceClickListener().onPreferenceClick(found);
            settle(screen);
            assertTrue("shown for this visit", visible((StreamSettings.SettingsFragment) shown(screen)).contains("seekbar_trackpad_sensitivity_x"));
        }
    }

    @Test
    public void automaticallyNegotiatedControlsLeaveTheListButRemainReachable() {
        String hevc = PreferenceConfiguration.HEVC_LOW_LATENCY_MODE_PREF_STRING;
        try (ActivityController<StreamSettings> controller = start()) {
            StreamSettings screen = controller.get();
            screen.hasAv1Decoder = screen.hasMediaTekDecoder = true;
            for (String section : new String[] {"display", "advanced"}) {
                List<String> rows = visible(open(screen, section));
                for (String key : SettingRules.AUTOMATIC_ROWS) assertFalse(key, rows.contains(key));
            }
            StreamSettings.SettingsFragment expert = open(screen, "advanced");
            String title = expert.findPreference(hevc).getTitle().toString();
            Preference found = result(search(screen, title), hevc);
            assertNotNull(found);
            found.getOnPreferenceClickListener().onPreferenceClick(found);
            settle(screen);
            assertTrue(visible((StreamSettings.SettingsFragment) shown(screen)).contains(hevc));
            SharedPreferences.Editor editor = prefs().edit();
            PreferenceConfiguration.writeHevcLowLatencyMode(editor, PreferenceConfiguration.HEVC_LOW_LATENCY_OFF);
            assertTrue(editor.putBoolean(SettingRules.PHASE_LOCK, false).commit());
        }
        try (ActivityController<StreamSettings> controller = start()) {
            StreamSettings screen = controller.get();
            assertTrue(visible(open(screen, "advanced")).contains(hevc));
            assertTrue(visible(open(screen, "display")).contains(SettingRules.PHASE_LOCK));
            prefs().edit().putBoolean(SettingRules.SHOW_DEBUG, true).commit();
            settle(screen);
            assertTrue(visible(open(screen, "display")).contains(SettingRules.FRACTIONAL_VSYNC));
        }
    }

    @Test
    public void aRowSetBackToItsDefaultStaysForThisVisit() {
        try (ActivityController<StreamSettings> controller = start()) {
            StreamSettings screen = controller.get();
            reset(on("checkbox_trackpad_swap_axis"));
            StreamSettings.SettingsFragment fragment = open(screen, "input");
            assertTrue(visible(fragment).contains("checkbox_trackpad_swap_axis"));
            prefs().edit().putBoolean("checkbox_trackpad_swap_axis", false).commit();
            settle(screen);
            assertTrue("the edit keeps its row", visible(fragment).contains("checkbox_trackpad_swap_axis"));
        }
        try (ActivityController<StreamSettings> controller = start()) {
            assertFalse("gone on the next visit", visible(open(controller.get(), "input")).contains("checkbox_trackpad_swap_axis"));
        }
    }

    @Test
    public void theFoldedTrackpadRowsLeaveWithoutATouchScreenUnlessChanged() {
        try (ActivityController<StreamSettings> controller = start()) {
            StreamSettings screen = controller.get();
            // Trackpad acceleration and Glide after a flick are one row each, Off among their values.
            reset((e, d) -> TouchMode.save(e, TouchMode.DIRECT));
            StreamSettings.SettingsFragment fragment = open(screen, "input");
            assertTrue(visible(fragment).containsAll(Arrays.asList(SettingRules.ACCELERATION_CURVE,
                    "seekbar_trackpad_speed", SettingRules.MOMENTUM_GLIDE)));
            // No touch screen: both leave, unless changed; a changed Glide stays, saying why.
            prefs().edit().putString(SettingRules.MOMENTUM_GLIDE, "long").commit();
            devices.touchscreen = false;
            fragment.devicesChanged();
            settle(screen);
            List<String> rows = visible(fragment);
            assertFalse(rows.contains(SettingRules.ACCELERATION_CURVE));
            assertTrue("changed, so it stays", rows.contains(SettingRules.MOMENTUM_GLIDE));
            assertTrue(String.valueOf(fragment.findPreference(SettingRules.MOMENTUM_GLIDE).getSummary())
                    .contains(context().getString(R.string.tag_unused_no_touchscreen)));
            prefs().edit().putString(SettingRules.ACCELERATION_CURVE, "strong").commit();
            settle(screen);
            assertTrue(visible(fragment).contains(SettingRules.ACCELERATION_CURVE));
        }
    }

    /**
     * What the stream menu or a PC's, game's or profile's settings can make act, without showing the row there, stays in
     * the main settings with its reason.
     */
    @Test
    @Config(sdk = 30)
    public void rowsAStreamOrAPcCanMakeActAreAlwaysShownWithTheirReason() {
        SimpleProfileTest.hdrDisplay(context());
        Object[][] rows = {
                {"video", "adaptive_quality_min_resolution", NOTHING},
                {"video", "adaptive_quality_min_fps", NOTHING},
                {"display", SettingRules.FRACTIONAL_VSYNC, set("frame_pacing", "ultra").andThen(off(SettingRules.FRACTIONAL_VSYNC))},
                {"video", PreferenceConfiguration.HDR_MAX_BRIGHTNESS_PREF_STRING, off("checkbox_enable_hdr")},
                {"display", SettingRules.PHASE_LOCK, set("upscaling_mode", "fsr1").andThen(off(SettingRules.PHASE_LOCK))},
                {"advanced", PreferenceConfiguration.DIRECT_TO_SCREEN_PREF_STRING, NOTHING},
                {"audio", "checkbox_mute_on_focus_loss", on("checkbox_mute_audio")}};
        try (ActivityController<StreamSettings> controller = start()) {
            StreamSettings screen = controller.get();
            for (Object[] row : rows) {
                String key = (String) row[1];
                @SuppressWarnings("unchecked") BiConsumer<SharedPreferences.Editor, Devices> idle = (BiConsumer<SharedPreferences.Editor, Devices>) row[2];
                reset(idle);
                StreamSettings.SettingsFragment fragment = open(screen, (String) row[0]);
                assertTrue(key + " is shown", visible(fragment).contains(key));
                String reason = SettingRules.NOTE_ROWS.contains(key) ? SettingRules.whenReason(context(), key, prefs(), devices)
                        : SettingRules.unusedReason(context(), key, prefs());
                assertNotNull(key, reason);
                assertTrue(key, String.valueOf(fragment.findPreference(key).getSummary()).contains(reason));
            }
        }
    }

    /** PyroWave upscales in its own renderer, whatever Render through Vulkan says. */
    @Test
    @Config(sdk = 30)
    public void pyroWaveKeepsTheUpscalingRowsWithVulkan() {
        try (ActivityController<StreamSettings> controller = start()) {
            StreamSettings screen = controller.get();
            reset(on("checkbox_vulkan_render"));
            assertFalse(visible(open(screen, "display")).contains("upscaling_mode"));
            reset(on("checkbox_vulkan_render").andThen(set("upscaling_mode", "fsr1")).andThen(set("video_format", "forcepyrowave")));
            List<String> shown = visible(open(screen, "display"));
            assertTrue(shown.contains("upscaling_mode") && shown.contains("upscaling_sharpness"));
        }
    }

    /** With FSR chosen Upscaling and Sharpness stay and say why: a stream that cannot use Vulkan falls back and uses both. */
    @Test
    @Config(sdk = 30)
    public void aChosenUpscalerStaysWithItsReasonWhileVulkanTakesOver() {
        try (ActivityController<StreamSettings> controller = start()) {
            StreamSettings screen = controller.get();
            for (String vulkan : new String[] {"checkbox_vulkan_render", PreferenceConfiguration.FRAME_WARP_PREF_STRING}) {
                reset(on(vulkan).andThen(set("upscaling_mode", "fsr1")));
                StreamSettings.SettingsFragment display = open(screen, "display");
                assertTrue(vulkan, visible(display).contains("upscaling_mode") && visible(display).contains("upscaling_sharpness"));
                assertTrue(vulkan, String.valueOf(display.findPreference("upscaling_mode").getSummary())
                        .contains(context().getString(com.limelight.R.string.upscaling_vulkan_short)));
                String reason = SettingRules.whenReason(context(), "upscaling_sharpness", prefs(), devices);
                assertNotNull(vulkan, reason);
                assertTrue(vulkan, String.valueOf(display.findPreference("upscaling_sharpness").getSummary()).contains(reason));
                // Without a mode that sharpens there is nothing to adjust, whatever renders.
                reset(on(vulkan).andThen(set("upscaling_mode", "bilinear")));
                assertFalse(vulkan, visible(open(screen, "display")).contains("upscaling_sharpness"));
            }
        }
    }

    /** The rows that belong to another row come and go with it; a changed one stays with the reason its tag gives. */
    @Test
    @Config(sdk = 30)
    public void aRowThatBelongsToAnotherComesAndGoesWithIt() {
        SimpleProfileTest.hdrDisplay(context());
        // Section, row, what makes it act, a changed value.
        Object[][] rows = {
                {"advanced", HdrFormatChoice.PREF_KEY, on("checkbox_enable_hdr"), off("checkbox_enable_hdr"),
                        set(HdrFormatChoice.PREF_KEY, "hdr10")},
                {"input", "checkbox_onscreen_own_player",
                        on("checkbox_show_onscreen_controls").andThen(off("checkbox_only_show_L3R3")),
                        on("checkbox_show_onscreen_controls").andThen(on("checkbox_only_show_L3R3")), on("checkbox_onscreen_own_player")}};
        try (ActivityController<StreamSettings> controller = start()) {
            StreamSettings screen = controller.get();
            for (Object[] row : rows) {
                String key = (String) row[1];
                @SuppressWarnings("unchecked") BiConsumer<SharedPreferences.Editor, Devices> acts = (BiConsumer<SharedPreferences.Editor, Devices>) row[2];
                @SuppressWarnings("unchecked") BiConsumer<SharedPreferences.Editor, Devices> idle = (BiConsumer<SharedPreferences.Editor, Devices>) row[3];
                @SuppressWarnings("unchecked") BiConsumer<SharedPreferences.Editor, Devices> changed = (BiConsumer<SharedPreferences.Editor, Devices>) row[4];
                reset(acts);
                StreamSettings.SettingsFragment fragment = open(screen, (String) row[0]);
                assertTrue(key + " acts", visible(fragment).contains(key));
                store(idle);
                settle(screen);
                if ("checkbox_onscreen_own_player".equals(key)) {
                    assertTrue("Own player stays visible", visible(fragment).contains(key));
                    assertFalse(fragment.findPreference(key).isEnabled());
                } else {
                    assertFalse(key + " does nothing now", visible(fragment).contains(key));
                }
                reset(idle.andThen(changed));
                fragment = open(screen, (String) row[0]);
                assertTrue(key + " holds a changed value", visible(fragment).contains(key));
                String reason = SettingRules.whenReason(context(), key, prefs(), devices);
                assertNotNull(key, reason);
                assertTrue(key, String.valueOf(fragment.findPreference(key).getSummary()).contains(reason));
            }
        }
    }

    /** HDR window color mode (Android 14+) comes and goes with HDR, and stays with its reason when turned on. */
    @Test
    @Config(sdk = 34)
    public void hdrWindowColorModeFollowsHdrOnAndroid14AndKeepsChangedValueVisible() {
        SimpleProfileTest.hdrDisplay(context());
        String key = "checkbox_hdr_window_color_mode";
        try (ActivityController<StreamSettings> controller = start()) {
            StreamSettings screen = controller.get();
            reset(on("checkbox_enable_hdr"));
            StreamSettings.SettingsFragment fragment = open(screen, "advanced");
            assertTrue(key + " acts with HDR on", visible(fragment).contains(key));

            store(off("checkbox_enable_hdr"));
            settle(screen);
            assertFalse(key + " hides when HDR is off and default", visible(fragment).contains(key));

            reset(off("checkbox_enable_hdr").andThen(on(key)));
            fragment = open(screen, "advanced");
            assertTrue(key + " stays visible when changed", visible(fragment).contains(key));
            String reason = SettingRules.whenReason(context(), key, prefs(), devices);
            assertNotNull(key, reason);
            assertTrue(key, String.valueOf(fragment.findPreference(key).getSummary()).contains(reason));
        }
    }

    /** What a cancelled tap does matters only while a tap with three or four fingers does something. */
    @Test
    public void theCancelledTapFollowsTheTapsItBelongsTo() {
        try (ActivityController<StreamSettings> controller = start()) {
            StreamSettings screen = controller.get();
            reset(TOUCH_SCREEN);
            assertTrue(visible(open(screen, "input")).contains("checkbox_finger_tap_on_cancel"));
            reset(TOUCH_SCREEN.andThen(set("list_three_finger_tap", "none")));
            assertFalse(visible(open(screen, "input")).contains("checkbox_finger_tap_on_cancel"));
            reset(TOUCH_SCREEN.andThen(set("list_three_finger_tap", "none")).andThen(set("list_four_finger_tap", "keyboard")));
            assertTrue(visible(open(screen, "input")).contains("checkbox_finger_tap_on_cancel"));
        }
    }

    private void store(BiConsumer<SharedPreferences.Editor, Devices> state) {
        SharedPreferences.Editor editor = prefs().edit();
        state.accept(editor, devices);
        editor.commit();
    }

    private static BiConsumer<SharedPreferences.Editor, Devices> off(String key) {
        return (e, d) -> e.putBoolean(key, false);
    }

    @Test
    public void aPhysicalKeyboardIsNotMistakenForAGamepad() throws Exception {
        android.hardware.input.InputManager input =
                (android.hardware.input.InputManager) context().getSystemService(Context.INPUT_SERVICE);
        InputDevice keyboard = org.robolectric.shadows.ShadowInputDevice.makeInputDeviceNamed("Keyboard");
        org.robolectric.util.ReflectionHelpers.setField(keyboard, "mId", 42);
        org.robolectric.util.ReflectionHelpers.setField(keyboard, "mKeyboardType", InputDevice.KEYBOARD_TYPE_ALPHABETIC);
        org.robolectric.util.ReflectionHelpers.setField(keyboard, "mSources", InputDevice.SOURCE_KEYBOARD);
        shadowOf(input).addInputDevice(keyboard);
        try {
            SettingDevices attached = SettingDevices.of(context());
            assertTrue(attached.keyboard());
            for (int source : new int[]{InputDevice.SOURCE_GAMEPAD, InputDevice.SOURCE_JOYSTICK}) {
                org.robolectric.util.ReflectionHelpers.setField(keyboard, "mSources", InputDevice.SOURCE_KEYBOARD | source);
                assertFalse(attached.keyboard());
            }
        } finally {
            removeDevice(input, 42);
        }
    }

    @Test
    public void aMouseAttachedOrRemovedShowsOrHidesItsRowsThroughTheListener() throws Exception {
        android.hardware.input.InputManager input =
                (android.hardware.input.InputManager) context().getSystemService(Context.INPUT_SERVICE);
        ActivityController<StreamSettings> built = Robolectric.buildActivity(StreamSettings.class);
        built.get().savedPcReader = task -> { };
        // The device's own answers (SettingDevices.of), not a stand-in.
        try (ActivityController<StreamSettings> controller = built.setup()) {
            StreamSettings screen = controller.get();
            StreamSettings.SettingsFragment fragment = open(screen, "input");
            assertFalse(visible(fragment).contains("checkbox_mouse_nav_buttons"));
            // Android 9 has no InputDevice.Builder: a named device given a mouse's source and an ID.
            android.view.InputDevice mouse = org.robolectric.shadows.ShadowInputDevice.makeInputDeviceNamed("Mouse");
            org.robolectric.util.ReflectionHelpers.setField(mouse, "mId", 41);
            org.robolectric.util.ReflectionHelpers.setField(mouse, "mSources", android.view.InputDevice.SOURCE_MOUSE);
            shadowOf(input).addInputDevice(mouse);
            notifyListeners(input, 41, true);
            settle(screen);
            assertTrue("attached", visible(fragment).contains("checkbox_mouse_nav_buttons"));
            removeDevice(input, 41);
            notifyListeners(input, 41, false);
            settle(screen);
            assertFalse("removed", visible(fragment).contains("checkbox_mouse_nav_buttons"));
            // Paused, the screen no longer listens.
            controller.pause();
            assertEquals(0, listeners(input).size());
        }
    }

    /** InputManager's registered listeners, as Android calls them when a device comes or goes. */
    private static List<android.hardware.input.InputManager.InputDeviceListener> listeners(android.hardware.input.InputManager input)
            throws Exception {
        java.lang.reflect.Field delegates = android.hardware.input.InputManager.class.getDeclaredField("mInputDeviceListeners");
        delegates.setAccessible(true);
        List<android.hardware.input.InputManager.InputDeviceListener> found = new ArrayList<>();
        for (Object delegate : (List<?>) delegates.get(input)) {
            java.lang.reflect.Field listener = delegate.getClass().getDeclaredField("mListener");
            listener.setAccessible(true);
            found.add((android.hardware.input.InputManager.InputDeviceListener) listener.get(delegate));
        }
        return found;
    }

    private static void notifyListeners(android.hardware.input.InputManager input, int id, boolean added) throws Exception {
        List<android.hardware.input.InputManager.InputDeviceListener> registered = listeners(input);
        assertFalse("the screen listens for devices", registered.isEmpty());
        for (android.hardware.input.InputManager.InputDeviceListener listener : registered) {
            if (added) listener.onInputDeviceAdded(id);
            else listener.onInputDeviceRemoved(id);
        }
    }

    /** Takes a device out of InputManager's list, as Android does when it is unplugged. */
    private static void removeDevice(android.hardware.input.InputManager input, int id) throws Exception {
        java.lang.reflect.Field devices = android.hardware.input.InputManager.class.getDeclaredField("mInputDevices");
        devices.setAccessible(true);
        ((android.util.SparseArray<?>) devices.get(input)).remove(id);
    }

    @Test
    public void anIgdbClientIdSetInItsDialogShowsTheSecretAtOnce() {
        try (ActivityController<StreamSettings> controller = startVisible()) {
            StreamSettings screen = controller.get();
            StreamSettings.SettingsFragment fragment = open(screen, "advanced");
            List<String> rows = visible(fragment);
            assertFalse(rows.contains(SettingRules.IGDB_SECRET));
            assertFalse(rows.contains(SettingRules.IGDB_ID));
            assertFalse(rows.contains(SettingRules.STEAMGRIDDB));
            StreamSettings.SettingsFragment generic = search(screen, "game info");
            assertNull(result(generic, SettingRules.IGDB_ID));
            assertNull(result(generic, SettingRules.STEAMGRIDDB));
            assertNotNull(result(search(screen, "steamgriddb"), SettingRules.STEAMGRIDDB));
            Preference found = result(search(screen, "IGDB"), SettingRules.IGDB_ID);
            assertNotNull(found);
            found.getOnPreferenceClickListener().onPreferenceClick(found);
            settle(screen);
            fragment = (StreamSettings.SettingsFragment) shown(screen);
            assertTrue(visible(fragment).contains(SettingRules.IGDB_ID));
            assertFalse(visible(fragment).contains(SettingRules.IGDB_SECRET));
            Preference id = fragment.findPreference(SettingRules.IGDB_ID);
            id.getOnPreferenceClickListener().onPreferenceClick(id);
            androidx.appcompat.app.AlertDialog dialog =
                    (androidx.appcompat.app.AlertDialog) org.robolectric.shadows.ShadowDialog.getLatestDialog();
            android.widget.EditText field = findEditText(dialog.getWindow().getDecorView());
            field.setText("client");
            dialog.getButton(android.content.DialogInterface.BUTTON_POSITIVE).performClick();
            settle(screen);
            assertTrue("the secret can act now", visible(fragment).contains(SettingRules.IGDB_SECRET));
        }
    }

    private static android.widget.EditText findEditText(android.view.View view) {
        if (view instanceof android.widget.EditText) return (android.widget.EditText) view;
        if (view instanceof android.view.ViewGroup) {
            android.view.ViewGroup group = (android.view.ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                android.widget.EditText found = findEditText(group.getChildAt(i));
                if (found != null) return found;
            }
        }
        return null;
    }

    @Test
    public void aDeviceRowHiddenBecauseItDoesNothingComesBackInItsPlace() {
        try (ActivityController<StreamSettings> controller = start()) {
            StreamSettings screen = controller.get();
            StreamSettings.SettingsFragment fragment = open(screen, "input");
            assertFalse("no touchpad: its own row is left out",
                    visible(fragment).contains("checkbox_native_touchpad"));
            assertEquals(screen.getString(R.string.settings_more),
                    String.valueOf(fragment.findPreference("more_input").getTitle()));
            devices.touchpad = true;
            fragment.devicesChanged();
            assertTrue("a touchpad adds its rows", visible(fragment).contains("checkbox_native_touchpad"));
            assertEquals("the fold keeps its plain label",
                    screen.getString(R.string.settings_more),
                    String.valueOf(fragment.findPreference("more_input").getTitle()));
        }
    }

    @Test
    public void aGamesFullColorRangeRowIsAlwaysListedWithTheImageRows() {
        Intent intent = HostStreamSettings.intentForGame(context(), "pc", "PC", "game-uuid", 7, "Racer");
        for (boolean set : new boolean[] {false, true}) {
            AppStreamSettings.save(context(), "pc", "game-uuid", 7, HostStreamProfile.deserialize(set ? "v2;full_range=true" : "v2"));
            try (ActivityController<HostStreamSettings> controller = Robolectric.buildActivity(HostStreamSettings.class, intent).setup()) {
                PreferenceFragment fragment = (PreferenceFragment) controller.get().getFragmentManager().findFragmentById(R.id.host_profile_settings);
                Preference fullRange = fragment.findPreference("full_range");
                assertNotNull(fullRange);
                assertSame(fragment.findPreference("yuv444").getParent(), fullRange.getParent());
                // Listed or not, the fragment knows it: another choice on this page can bring it back.
                assertNotNull(fragment.findPreference("sharpness"));
            }
        }
    }

    private static int countOccurrences(String text, String needle) {
        int count = 0;
        int idx = 0;
        while ((idx = text.indexOf(needle, idx)) >= 0) {
            count++;
            idx += needle.length();
        }
        return count;
    }

    @Test
    @Config(qualifiers = "en-w1280dp-h720dp-land-mdpi")
    public void repeatedSectionSwitchesNeverDuplicateWhenReasonsOnOffScreenRows() {
        // Changed values, so each row stays in its list and says why it does nothing.
        prefs().edit().putInt("performance_overlay_panel_opacity", 60).putInt("upscaling_sharpness", 70)
                .putString("adaptive_quality_min_resolution", "1080").putString("adaptive_quality_min_fps", "60").commit();
        try (ActivityController<StreamSettings> controller = start()) {
            StreamSettings screen = controller.get();
            settle(screen);

            String sharpnessReason = SettingRules.whenReason(
                    context(), PreferenceConfiguration.UPSCALING_SHARPNESS_PREF_STRING, prefs(), devices);
            String adaptiveReason = SettingRules.whenReason(
                    context(), SettingRules.ADAPTIVE_QUALITY_MIN_RESOLUTION, prefs(), devices);
            String overlayReason = SettingRules.whenReason(
                    context(), "performance_overlay_panel_opacity", prefs(), devices);
            assertNotNull(sharpnessReason);
            assertNotNull(adaptiveReason);
            assertNotNull(overlayReason);

            // Unfold Display and Video (or open them via More) so their rows stay active off-screen.
            open(screen, "display");
            open(screen, "video");

            // Search once to populate all search summaries and clear searchSummariesStale.
            StreamSettings.SettingsFragment initialSearch = search(screen, "Sharpness");
            Preference initialSharpness = result(initialSearch, PreferenceConfiguration.UPSCALING_SHARPNESS_PREF_STRING);
            assertNotNull(initialSharpness);
            assertEquals(1, countOccurrences(String.valueOf(initialSharpness.getSummary()), sharpnessReason));

            // Switch across unrelated sections (switchSectionInPlace(..., false) keeps searchSummariesStale == false)
            // and trigger refreshState() while off-screen rows live outside getPreferenceScreen().
            for (String section : new String[]{"audio", "input", "app", "audio", "controller"}) {
                StreamSettings.SettingsFragment switched = open(screen, section);
                switched.refreshState();
            }

            // Re-searching hits the early-return in prepareSearchSummaries(): off-screen rows must not repeat reasons.
            StreamSettings.SettingsFragment searchSharpness = search(screen, "Sharpness");
            Preference cachedSharpness = result(searchSharpness, PreferenceConfiguration.UPSCALING_SHARPNESS_PREF_STRING);
            assertNotNull(cachedSharpness);
            assertEquals(String.valueOf(cachedSharpness.getSummary()),
                    1, countOccurrences(String.valueOf(cachedSharpness.getSummary()), sharpnessReason));

            StreamSettings.SettingsFragment searchAdaptive = search(screen, "Minimum");
            Preference minRes = result(searchAdaptive, SettingRules.ADAPTIVE_QUALITY_MIN_RESOLUTION);
            Preference minFps = result(searchAdaptive, SettingRules.ADAPTIVE_QUALITY_MIN_FPS);
            assertNotNull(minRes);
            assertNotNull(minFps);
            assertEquals(String.valueOf(minRes.getSummary()),
                    1, countOccurrences(String.valueOf(minRes.getSummary()), adaptiveReason));
            assertEquals(String.valueOf(minFps.getSummary()),
                    1, countOccurrences(String.valueOf(minFps.getSummary()), adaptiveReason));

            StreamSettings.SettingsFragment searchOpacity = search(screen, "Opacity");
            Preference cachedOpacity = result(searchOpacity, "performance_overlay_panel_opacity");
            assertNotNull(cachedOpacity);
            assertEquals(String.valueOf(cachedOpacity.getSummary()),
                    1, countOccurrences(String.valueOf(cachedOpacity.getSummary()), overlayReason));

            // Opening the owning sections after repeated switches also preserves a single reason suffix.
            StreamSettings.SettingsFragment display = open(screen, "display");
            CharSequence displaySummary = display.findPreference(PreferenceConfiguration.UPSCALING_SHARPNESS_PREF_STRING).getSummary();
            assertEquals(String.valueOf(displaySummary), 1, countOccurrences(String.valueOf(displaySummary), sharpnessReason));

            StreamSettings.SettingsFragment video = open(screen, "video");
            CharSequence videoResSummary = video.findPreference(SettingRules.ADAPTIVE_QUALITY_MIN_RESOLUTION).getSummary();
            CharSequence videoFpsSummary = video.findPreference(SettingRules.ADAPTIVE_QUALITY_MIN_FPS).getSummary();
            assertEquals(String.valueOf(videoResSummary), 1, countOccurrences(String.valueOf(videoResSummary), adaptiveReason));
            assertEquals(String.valueOf(videoFpsSummary), 1, countOccurrences(String.valueOf(videoFpsSummary), adaptiveReason));
        }
    }

}
