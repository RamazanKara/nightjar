package com.limelight.preferences;

import android.app.Application;
import android.content.SharedPreferences;
import android.preference.ListPreference;
import android.preference.Preference;
import android.preference.PreferenceManager;
import android.preference.PreferenceScreen;
import android.preference.SwitchPreference;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;

import static com.limelight.preferences.SettingsStructureTest.open;
import static org.junit.Assert.*;
import com.limelight.binding.video.DisplayFrameRatePolicy;

/** The settings simplification batch: what shows, what greys, and which keys the merged controls write. */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, qualifiers = "en", application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.binding.video"})
public class SettingsBatchTest {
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

    private static PreferenceScreen section(ActivityController<StreamSettings> controller, String section) {
        return open(controller.get(), section).getPreferenceScreen();
    }

    private static android.preference.PreferenceGroup groupOf(PreferenceScreen screen, String key) {
        for (int i = 0; i < screen.getPreferenceCount(); i++) {
            android.preference.PreferenceGroup group = (android.preference.PreferenceGroup) screen.getPreference(i);
            if (group.findPreference(key) != null) return group;
        }
        throw new AssertionError(key);
    }

    // Frame pacing and its neighbours

    @Test
    public void displayQueueRecoveryShowsOnlyWhereTheWatchRuns() {
        SharedPreferences p = prefs();
        Application app = RuntimeEnvironment.getApplication();
        for (String pacing : new String[] {"latency", "balanced"}) {
            p.edit().clear().putString("frame_pacing", pacing).commit();
            assertTrue(pacing, SettingRules.displayQueueRecoveryApplies(app, p));
            // The PC's frame times schedule every frame, so the watch never runs (MediaCodecDecoderRenderer).
            p.edit().putBoolean("checkbox_host_frame_times", true).commit();
            assertFalse(pacing, SettingRules.displayQueueRecoveryApplies(app, p));
            p.edit().putBoolean("checkbox_host_frame_times", false).putBoolean("checkbox_vrr", true).commit();
            assertFalse(pacing, SettingRules.displayQueueRecoveryApplies(app, p));
        }
        for (String pacing : new String[] {"cap-fps", "smoothness"}) {
            p.edit().clear().putString("frame_pacing", pacing).commit();
            assertFalse(pacing, SettingRules.displayQueueRecoveryApplies(app, p));
        }
    }

    @Test
    public void fractionalVsyncAppliesOnlyWherePacingUsesIt() {
        android.app.Application app = RuntimeEnvironment.getApplication();
        SharedPreferences p = prefs();
        p.edit().clear().commit();
        assertTrue("Lowest latency, the default", SettingRules.fractionalVsyncApplies(app, p));
        // Balanced shows a stream at a half to a quarter of the refresh at that cadence already.
        for (String pacing : new String[] {"balanced", "cap-fps", "smoothness"}) {
            p.edit().putString("frame_pacing", pacing).commit();
            assertFalse(pacing, SettingRules.fractionalVsyncApplies(app, p));
        }
        p.edit().putString("frame_pacing", "balanced").putBoolean(SettingRules.DROP_LATE_FRAMES, false).commit();
        assertFalse("Balanced, keep every frame", SettingRules.fractionalVsyncApplies(app, p));
        p.edit().remove(SettingRules.DROP_LATE_FRAMES).commit();
        p.edit().putString("frame_pacing", "latency").putBoolean("checkbox_host_frame_times", true).commit();
        assertFalse("host frame times", SettingRules.fractionalVsyncApplies(app, p));
    }

    @Test
    public void ruleFunctionsFollowTheStoredChoices() {
        SharedPreferences p = prefs();
        p.edit().clear().commit();
        assertTrue(SettingRules.framePacingApplies(RuntimeEnvironment.getApplication(), p));
        // The PC's frame times are one of Frame pacing's choices now, so the row stays.
        p.edit().putBoolean("checkbox_host_frame_times", true).commit();
        assertTrue(SettingRules.framePacingApplies(RuntimeEnvironment.getApplication(), p));
        p.edit().putBoolean("checkbox_host_frame_times", false).putBoolean("checkbox_vrr", true).commit();
        assertFalse(SettingRules.framePacingApplies(RuntimeEnvironment.getApplication(), p));
        assertFalse(SettingRules.upscalingUsesSharpness(p));
        p.edit().putString("upscaling_mode", "bilinear").commit();
        assertFalse(SettingRules.upscalingUsesSharpness(p));
        p.edit().putString("upscaling_mode", "fsr1").commit();
        assertTrue(SettingRules.upscalingUsesSharpness(p));
        p.edit().putString("upscaling_mode", "sgsr1").commit();
        assertTrue(SettingRules.upscalingUsesSharpness(p));
        assertFalse(SettingRules.qualityLimitsApply(p));
        p.edit().putString("adaptive_quality_mode", "balanced").commit();
        assertTrue(SettingRules.qualityLimitsApply(p));
        // Passthrough: Android 10 or later.
        assertTrue(SettingRules.audioPassthroughApplies(29));
        assertFalse(SettingRules.audioPassthroughApplies(28));
    }

    @Test
    public void sharperColoredTextWorksWithPyroWave() {
        SharedPreferences p = prefs();
        p.edit().clear().commit();
        assertTrue(SettingRules.sharpColorApplies(p));
        p.edit().putString("video_format", "forcepyrowave").commit();
        assertTrue("PyroWave's own 4:4:4 is gated by this setting", SettingRules.sharpColorApplies(p));
        // Less color banding stays HEVC's and AV1's: PyroWave is 8-bit unless the stream is HDR.
        assertFalse(SettingRules.sdr10Applies(p));
        p.edit().putString("video_format", "forceh265").commit();
        assertTrue(SettingRules.sharpColorApplies(p));
    }

    @Test
    public void sharperColoredTextIsShownWithPyroWaveChosen() {
        prefs().edit().putString("video_format", "forcepyrowave").commit();
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            PreferenceScreen video = section(controller, "video");
            assertNotNull(video.findPreference(StreamSettings.SHARP_COLOR_KEY));
            // The choice reaches the stream settings, which ask for PyroWave 4:4:4 when it is on.
            prefs().edit().putBoolean("checkbox_yuv444", true).commit();
            assertTrue(PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication()).enableYuv444);
        }
    }

    @Test
    public void framePacingOffersThePcsFrameTimesAndHidesOnlyWithVariableRefresh() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            PreferenceScreen display = section(controller, "display");
            ListPreference pacing = (ListPreference) display.findPreference("frame_pacing");
            assertNotNull(pacing);
            // A main row, beside Variable refresh rate.
            java.util.List<String> keys = SettingsStructureTest.keys(groupOf(display, "frame_pacing"));
            assertEquals(keys.indexOf("checkbox_vrr") + 1, keys.indexOf("frame_pacing"));
            assertEquals("latency", pacing.getValue());
            prefs().edit().putBoolean("checkbox_host_frame_times", true).commit();
            assertNotNull("the PC's frame times are one of its choices", display.findPreference("frame_pacing"));
            assertEquals("host", ((ListPreference) display.findPreference("frame_pacing")).getValue());
            prefs().edit().putBoolean("checkbox_vrr", true).commit();
            assertNull(display.findPreference("frame_pacing"));
            // Hiding it never changes the stored choice.
            assertEquals("latency", prefs().getString("frame_pacing", "latency"));
            assertTrue(prefs().getBoolean("checkbox_host_frame_times", false));
            // The old switch has no row anywhere.
            for (String name : StreamSettings.SECTIONS.keySet()) {
                assertNull(name, section(controller, name).findPreference("checkbox_host_frame_times"));
            }
        }
    }

    @Test
    public void keepOnlyTheNewestFrameIsBalancedsTwoChoices() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            PreferenceScreen display = section(controller, "display");
            ListPreference pacing = (ListPreference) display.findPreference("frame_pacing");
            pacing.setValue("balanced-every");
            assertEquals("balanced", prefs().getString("frame_pacing", null));
            assertFalse(prefs().getBoolean("checkbox_drop_late_frames", true));
            pacing.setValue("balanced");
            assertTrue(prefs().getBoolean("checkbox_drop_late_frames", false));
            // Another pacing leaves Balanced's choice for when Balanced comes back.
            pacing.setValue("balanced-every");
            pacing.setValue("smoothness");
            assertEquals("smoothness", prefs().getString("frame_pacing", null));
            assertFalse(prefs().getBoolean("checkbox_drop_late_frames", true));
            pacing.setValue("host");
            assertTrue(prefs().getBoolean("checkbox_host_frame_times", false));
            assertEquals("the pacing under it stays", "smoothness", prefs().getString("frame_pacing", null));
            pacing.setValue("latency");
            assertFalse(prefs().getBoolean("checkbox_host_frame_times", true));
            // The old switch has no row anywhere.
            for (String name : StreamSettings.SECTIONS.keySet()) {
                assertNull(name, section(controller, name).findPreference("checkbox_drop_late_frames"));
            }
        }
    }

    @Test
    public void lowerRefreshRateIsOneRowOverItsTwoSwitches() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            PreferenceScreen display = section(controller, "display");
            assertNull(display.findPreference("checkbox_content_rate_frame_rate"));
            ListPreference lower = (ListPreference) display.findPreference("checkbox_reduce_refresh_rate");
            assertEquals("off", lower.getValue());
            lower.setValue("matched");
            assertTrue(prefs().getBoolean("checkbox_reduce_refresh_rate", false));
            assertTrue(prefs().getBoolean("checkbox_content_rate_frame_rate", false));
            lower.setValue("on");
            assertFalse(prefs().getBoolean("checkbox_content_rate_frame_rate", true));
            lower.setValue("matched");
            lower.setValue("off");
            assertFalse(prefs().getBoolean("checkbox_reduce_refresh_rate", true));
            assertTrue("Off keeps the matched choice", prefs().getBoolean("checkbox_content_rate_frame_rate", false));
            // Variable refresh rate replaces the row.
            ((android.preference.ListPreference) display.findPreference("checkbox_vrr")).setValue("fastest");
            assertNull(display.findPreference("checkbox_reduce_refresh_rate"));
            assertNull(display.findPreference("checkbox_content_rate_frame_rate"));
        }
    }

    // Frame rate list

    @Test
    public void theFrameRateListOffersAllRatesOnlyWhenUnlockedAndNoSwitchRemainsInAdvanced() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            for (String name : StreamSettings.SECTIONS.keySet()) {
                assertNull(name, section(controller, name).findPreference("checkbox_unlock_fps"));
            }
            assertFalse(rates(controller).contains("120"));
            prefs().edit().putBoolean("checkbox_unlock_fps", true).commit();
            controller.get().reloadSettings();
            SettingsStructureTest.settle(controller.get());
            assertTrue(rates(controller).contains("120"));
            assertTrue(PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication()).unlockFps);
        }
    }

    @Test
    public void theFrameRatePickerButtonTogglesTheStoredUnlockChoice() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            Preference fps = section(controller, "video").findPreference("list_fps");
            assertTrue(fps instanceof FpsPreference);
            ((FpsPreference) fps).showDialog(null);
            androidx.appcompat.app.AlertDialog dialog =
                    (androidx.appcompat.app.AlertDialog) org.robolectric.shadows.ShadowDialog.getLatestDialog();
            android.widget.Button button = dialog.getButton(androidx.appcompat.app.AlertDialog.BUTTON_POSITIVE);
            assertEquals("Show all frame rates", button.getText().toString());
            button.performClick();
            SettingsStructureTest.settle(controller.get());
            assertTrue(prefs().getBoolean("checkbox_unlock_fps", false));
            assertTrue(rates(controller).contains("120"));
            ((FpsPreference) section(controller, "video").findPreference("list_fps")).showDialog(null);
            dialog = (androidx.appcompat.app.AlertDialog) org.robolectric.shadows.ShadowDialog.getLatestDialog();
            assertEquals("Show supported frame rates only",
                    dialog.getButton(androidx.appcompat.app.AlertDialog.BUTTON_POSITIVE).getText().toString());
        }
    }

    @Test
    public void frameRatePickerShowsHelpButtonAndOpensHelpDialog() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            FpsPreference fps = (FpsPreference) section(controller, "video").findPreference("list_fps");
            if (fps.getDialogMessage() == null) {
                fps.setDialogMessage(RuntimeEnvironment.getApplication().getString(com.limelight.R.string.summary_fps_list));
            }
            fps.showDialog(null);
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            androidx.appcompat.app.AlertDialog picker =
                    (androidx.appcompat.app.AlertDialog) org.robolectric.shadows.ShadowDialog.getLatestDialog();
            android.widget.Button positive = picker.getButton(androidx.appcompat.app.AlertDialog.BUTTON_POSITIVE);
            android.view.ViewGroup bar = (android.view.ViewGroup) positive.getParent();
            android.widget.Button helpButton = null;
            String helpText = RuntimeEnvironment.getApplication().getString(com.limelight.R.string.help);
            for (int i = 0; i < bar.getChildCount(); i++) {
                android.view.View child = bar.getChildAt(i);
                if (child instanceof android.widget.Button && helpText.contentEquals(((android.widget.Button) child).getText())) {
                    helpButton = (android.widget.Button) child;
                    break;
                }
            }
            assertNotNull("FpsPreference dialog button bar must expose Help button", helpButton);
            assertTrue(helpButton.performClick());
            org.robolectric.shadows.ShadowLooper.idleMainLooper();
            androidx.appcompat.app.AlertDialog helpDialog =
                    (androidx.appcompat.app.AlertDialog) org.robolectric.shadows.ShadowDialog.getLatestDialog();
            assertNotSame(picker, helpDialog);
            assertTrue(helpDialog.isShowing());
        }
    }

    @Test
    public void customFrameRateDialogValidatesPersistsAndRestoresEntryOnReopen() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            FpsPreference fps = (FpsPreference) section(controller, "video").findPreference("list_fps");
            fps.showDialog(null);
            androidx.appcompat.app.AlertDialog picker =
                    (androidx.appcompat.app.AlertDialog) org.robolectric.shadows.ShadowDialog.getLatestDialog();
            picker.getButton(androidx.appcompat.app.AlertDialog.BUTTON_NEUTRAL).performClick();
            org.robolectric.shadows.ShadowLooper.idleMainLooper();

            androidx.appcompat.app.AlertDialog editor =
                    (androidx.appcompat.app.AlertDialog) org.robolectric.shadows.ShadowDialog.getLatestDialog();
            android.widget.EditText input = editor.findViewById(android.R.id.edit);
            input.setText("5");
            editor.getButton(androidx.appcompat.app.AlertDialog.BUTTON_POSITIVE).performClick();
            assertTrue("below 10 FPS stays open", editor.isShowing());
            input.setText("501");
            editor.getButton(androidx.appcompat.app.AlertDialog.BUTTON_POSITIVE).performClick();
            assertTrue("above 500 FPS stays open", editor.isShowing());

            input.setText("75");
            editor.getButton(androidx.appcompat.app.AlertDialog.BUTTON_POSITIVE).performClick();
            assertFalse(editor.isShowing());
            assertEquals("75", prefs().getString(PreferenceConfiguration.FPS_PREF_STRING, null));
            assertEquals(75, PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication()).fps);
        }
        try (ActivityController<StreamSettings> reopened = Robolectric.buildActivity(StreamSettings.class).setup()) {
            FpsPreference fps = (FpsPreference) section(reopened, "video").findPreference("list_fps");
            assertEquals("75", fps.getValue());
            assertTrue("saved custom FPS entry restored on reopen", fps.findIndexOfValue("75") >= 0);
        }
    }

    private static java.util.List<String> rates(ActivityController<StreamSettings> controller) {
        android.preference.ListPreference fps =
                (android.preference.ListPreference) section(controller, "video").findPreference("list_fps");
        java.util.List<String> values = new java.util.ArrayList<>();
        for (CharSequence value : fps.getEntryValues()) values.add(value.toString());
        return values;
    }

    // Automatic stream quality

    @Test
    public void theQualityModeSitsWithTheVideoSettingsAndItsLimitsShowOnlyWhenOn() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            PreferenceScreen video = section(controller, "video");
            // Behind Video's More row, in the group after the main rows; its limits follow it while it is on.
            assertSame(video.findPreference("category_basic_settings"), groupOf(video, "adaptive_quality_mode"));
            assertEquals("Adaptive quality", video.findPreference("adaptive_quality_mode").getTitle().toString());
            // Always shown: the stream menu turns Automatic quality on for a PC or one stream (SettingRules.NOTE_ROWS).
            assertNotNull(video.findPreference("adaptive_quality_min_resolution"));
            assertNotNull(video.findPreference("adaptive_quality_min_fps"));
            prefs().edit().putString("adaptive_quality_mode", "balanced").commit();
            java.util.List<String> keys = SettingsStructureTest.keys(groupOf(video, "adaptive_quality_mode"));
            assertEquals(keys.indexOf("adaptive_quality_mode") + 1, keys.indexOf("adaptive_quality_min_resolution"));
            assertEquals(keys.indexOf("adaptive_quality_min_resolution") + 1, keys.indexOf("adaptive_quality_min_fps"));
            prefs().edit().putString("adaptive_quality_mode", "off").commit();
            assertNotNull(video.findPreference("adaptive_quality_min_fps"));
            // The summary no longer talks about host reconfiguration or an adaptive decoder.
            String summary = RuntimeEnvironment.getApplication().getString(com.limelight.R.string.summary_adaptive_quality_setting);
            assertFalse(summary.contains("reconfiguration"));
            assertFalse(summary.contains("adaptive decoder"));
        }
    }

    // Low-latency decoding

    @Test
    public void customizeFoldsTheIndividualDecodingSwitchesAndSearchStillFindsThem() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            PreferenceScreen advanced = section(controller, "advanced");
            assertNotNull(advanced.findPreference("low_latency_decoding"));
            Preference customize = advanced.findPreference("low_latency_customize");
            assertEquals("Customize", customize.getTitle().toString());
            for (String key : StreamSettings.LOW_LATENCY_CUSTOMIZED) assertNull(key, advanced.findPreference(key));
            // Folded settings are still found by search.
            StreamSettings.SettingsFragment results = SettingsStructureTest.search(controller.get(), "HEVC");
            assertNotNull(SettingsStructureTest.resultGroup(results, "list_hevc_low_latency_mode"));
            SettingsStructureTest.search(controller.get(), "");
            advanced = section(controller, "advanced");
            customize = advanced.findPreference("low_latency_customize");
            customize.getOnPreferenceClickListener().onPreferenceClick(customize);
            java.util.List<String> keys = SettingsStructureTest.keys(groupOf(advanced, "low_latency_customize"));
            assertEquals(keys.indexOf("low_latency_customize") + 1, keys.indexOf("checkbox_codec_low_latency"));
            for (String key : StreamSettings.LOW_LATENCY_CUSTOMIZED) assertTrue(key, keys.contains(key));
            assertEquals("Hide the individual switches", customize.getSummary().toString());
            customize.getOnPreferenceClickListener().onPreferenceClick(customize);
            assertNull(advanced.findPreference("checkbox_codec_performance"));
        }
    }

    // This class runs at API 28, a Fire TV Stick 4K Max's Android 9: the decoder gets the flag on
    // every version, so the switch that turns it off and on works there too (#56).
    @Test
    public void androidLowLatencySwitchWorksBelowAndroid11() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            PreferenceScreen advanced = section(controller, "advanced");
            Preference customize = advanced.findPreference("low_latency_customize");
            customize.getOnPreferenceClickListener().onPreferenceClick(customize);
            Preference android = advanced.findPreference("checkbox_codec_low_latency");
            assertTrue(android.isEnabled());
            assertFalse(controller.get().getString(com.limelight.R.string.summary_codec_low_latency).contains("11"));
        }
    }

    @Test
    public void customizeStaysOpenAcrossARotation() {
        android.os.Bundle saved = new android.os.Bundle();
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            PreferenceScreen advanced = section(controller, "advanced");
            Preference customize = advanced.findPreference("low_latency_customize");
            customize.getOnPreferenceClickListener().onPreferenceClick(customize);
            assertNotNull(advanced.findPreference("checkbox_codec_performance"));
            controller.saveInstanceState(saved);
        }
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup(saved)) {
            SettingsStructureTest.settle(controller.get());
            PreferenceScreen advanced = ((StreamSettings.SettingsFragment) SettingsStructureTest.shown(controller.get())).getPreferenceScreen();
            for (String key : StreamSettings.LOW_LATENCY_CUSTOMIZED) assertNotNull(key, advanced.findPreference(key));
            assertEquals("Hide the individual switches", advanced.findPreference("low_latency_customize").getSummary().toString());
        }
    }

    @Test
    public void theHevcListOffersAutoOnAndOffAndStillStoresOffAsTheDisableChoice() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            PreferenceScreen advanced = section(controller, "advanced");
            Preference customize = advanced.findPreference("low_latency_customize");
            customize.getOnPreferenceClickListener().onPreferenceClick(customize);
            ListPreference hevc = (ListPreference) advanced.findPreference("list_hevc_low_latency_mode");
            assertEquals("HEVC low-latency flags", hevc.getTitle().toString());
            assertEquals(java.util.Arrays.asList("Auto", "On", "Off"), java.util.Arrays.asList(
                    hevc.getEntries()[0].toString(), hevc.getEntries()[1].toString(), hevc.getEntries()[2].toString()));
            // Nothing stored: Auto, as before, when "disable" was off.
            assertEquals("auto", hevc.getValue());
            assertFalse(PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication()).disableHevcLowLatency);
            hevc.setValue("off");
            assertTrue(prefs().getBoolean("checkbox_disable_hevc_low_latency", false));
            assertEquals("off", prefs().getString("list_hevc_low_latency_mode", null));
            assertTrue(PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication()).disableHevcLowLatency);
            hevc.setValue("on");
            assertFalse(prefs().getBoolean("checkbox_disable_hevc_low_latency", true));
            assertEquals("on", prefs().getString("list_hevc_low_latency_mode", null));
        }
        // An older install that had turned the flags off shows Off.
        prefs().edit().clear().putBoolean("checkbox_disable_hevc_low_latency", true).commit();
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            PreferenceScreen advanced = section(controller, "advanced");
            Preference customize = advanced.findPreference("low_latency_customize");
            customize.getOnPreferenceClickListener().onPreferenceClick(customize);
            ListPreference hevc = (ListPreference) advanced.findPreference("list_hevc_low_latency_mode");
            assertEquals("off", hevc.getValue());
            assertEquals("Off", hevc.getEntry().toString());
        }
    }

    // Image

    @Test
    public void sharpnessIsAlwaysShownAndSaysWhenOnlyTheSharpUpscalersUseIt() {
        // A PC's, game's or profile's upscaler may sharpen with it, so it never leaves the list (SettingRules.NOTE_ROWS).
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            PreferenceScreen display = section(controller, "display");
            for (String mode : new String[] {"off", "bilinear", "fsr1", "sgsr1", "off"}) {
                prefs().edit().putString("upscaling_mode", mode).commit();
                org.robolectric.shadows.ShadowLooper.idleMainLooper();
                android.preference.Preference row = display.findPreference("upscaling_sharpness");
                assertNotNull(mode, row);
                boolean sharp = mode.startsWith("fsr") || mode.startsWith("sgsr");
                String summary = String.valueOf(row.getSummary());
                assertEquals(mode + ": " + summary, !sharp, summary.contains("Not used"));
            }
        }
    }

    @Test
    public void theUpscalingEntriesUseThePlainNamesAndTheValuesStayTheSame() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            android.preference.ListPreference mode =
                    (android.preference.ListPreference) section(controller, "display").findPreference("upscaling_mode");
            java.util.List<String> names = new java.util.ArrayList<>();
            for (CharSequence name : mode.getEntries()) names.add(name.toString());
            java.util.List<String> values = new java.util.ArrayList<>();
            for (CharSequence value : mode.getEntryValues()) values.add(value.toString());
            assertEquals(java.util.Arrays.asList("Off", "Smooth", "Sharp (FSR)", "Sharp, Snapdragon (SGSR)"), names);
            assertEquals(java.util.Arrays.asList("off", "bilinear", "fsr1", "sgsr1"), values);
        }
    }

    @Test
    public void vulkanRenderingSitsInAdvancedAndFullRangeInDisplayImage() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            PreferenceScreen display = section(controller, "display");
            PreferenceScreen advanced = section(controller, "advanced");
            assertNull(display.findPreference("checkbox_vulkan_render"));
            assertEquals("category_advanced_compatibility", groupOf(advanced, "checkbox_vulkan_render").getKey());
            PreferenceScreen debug = section(controller, "debug");
            assertNull(debug.findPreference("checkbox_full_range"));
            assertNull(advanced.findPreference("checkbox_full_range"));
            assertEquals("category_upscaling", groupOf(display, "checkbox_full_range").getKey());
        }
    }

    // Optimize game settings and render scale

    @Test
    public void gameOptimizationHintIsUnderCompatibilityAndStaysOnByDefault() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            PreferenceScreen advanced = section(controller, "advanced");
            SwitchPreference sops = (SwitchPreference) advanced.findPreference("checkbox_enable_sops");
            assertEquals("category_advanced_compatibility", groupOf(advanced, "checkbox_enable_sops").getKey());
            assertEquals("Optimize game settings (SOPS)", sops.getTitle().toString());
            assertTrue(sops.isChecked());
            assertEquals("Allow PC to adjust in-game settings", sops.getSummary().toString());
            // User-facing text stays host-neutral: no host brand and no host-specific variable name.
            String explanation = ((MaterialSwitchPreference) sops).getExplanation().toString();
            assertEquals("Allow the PC to adjust in-game settings for streaming. Turn off if you want games to keep your own graphics settings.", explanation);
            assertFalse(explanation.contains("SUNSHINE_CLIENT_ENABLE_SOPS"));
            assertFalse(explanation.contains("Rubylight"));
            assertNull(section(controller, "video").findPreference("checkbox_enable_sops"));
        }
    }

    @Test
    public void theHostRenderScaleIsNamedAfterThePcRenderResolution() {
        assertEquals("PC render resolution",
                RuntimeEnvironment.getApplication().getString(com.limelight.R.string.title_virtual_display_scale));
        // It shows while the PC streams on its virtual display (SettingRules.virtualDisplayScaleApplies).
        prefs().edit().putBoolean("checkbox_virtual_display", true).commit();
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            Preference scale = section(controller, "display").findPreference("seekbar_virtual_display_scale");
            assertEquals("PC render resolution", scale.getTitle().toString());
        }
    }

    @Test
    public void pcDisplayScalingSitsBesideTheRenderResolutionAndOffersWhatWindowsOffers() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            android.preference.ListPreference dpi = (android.preference.ListPreference)
                    section(controller, "display").findPreference("list_virtual_display_dpi");
            assertEquals("PC display scaling", dpi.getTitle().toString());
            // Sent with or without "Host virtual display": the host makes one of its own by default.
            assertNull(dpi.getDependency());
            assertTrue(dpi.isEnabled());
            assertEquals("0", dpi.getValue());
            assertEquals("PC’s own", dpi.getEntries()[0].toString());
            assertEquals("200%", dpi.getEntries()[5].toString());
            int[] offered = PreferenceConfiguration.VIRTUAL_DISPLAY_DPI_VALUES;
            assertEquals(offered.length, dpi.getEntryValues().length);
            assertEquals(offered.length, dpi.getEntries().length);
            for (int i = 0; i < offered.length; i++) {
                assertEquals(Integer.toString(offered[i]), dpi.getEntryValues()[i].toString());
            }
        }
    }

    // Pickers that write the two older switches

    @Test
    public void themeChoiceWritesOneValueAndReadsTheOlderSwitches() {
        SharedPreferences p = prefs();
        assertEquals(ThemeChoice.SYSTEM, ThemeChoice.read(p));
        p.edit().putBoolean("checkbox_always_dark", true).commit();
        assertEquals(ThemeChoice.DARK, ThemeChoice.read(p));
        p.edit().putBoolean("checkbox_oled_black", true).commit();
        assertEquals(ThemeChoice.OLED_BLACK, ThemeChoice.read(p));
        // OLED black without Dark was a value the older two switches could hold.
        p.edit().putBoolean("checkbox_always_dark", false).commit();
        assertEquals(ThemeChoice.OLED_BLACK, ThemeChoice.read(p));
        for (int choice = 0; choice < 4; choice++) {
            SharedPreferences.Editor editor = p.edit();
            ThemeChoice.save(editor, choice);
            editor.commit();
            assertEquals(choice, ThemeChoice.read(p));
            assertEquals(new String[] {"system", "dark", "oled_black", "light"}[choice], p.getString("theme", null));
            assertFalse(p.contains("checkbox_always_dark"));
            assertFalse(p.contains("checkbox_oled_black"));
        }
    }

    @Test
    public void overlayChoiceWritesTheSwitchAndTheModeAndReadsOlderValues() {
        SharedPreferences p = prefs();
        assertEquals(0, OverlayChoice.read(p));
        p.edit().putBoolean("checkbox_enable_perf_overlay", true).commit();
        assertEquals("Switch on, no mode stored: the default Compact", 2, OverlayChoice.read(p));
        p.edit().putString("performance_overlay_mode", "micro").commit();
        assertEquals(1, OverlayChoice.read(p));
        p.edit().putString("performance_overlay_mode", "statistics").commit();
        assertEquals(3, OverlayChoice.read(p));
        p.edit().putString("performance_overlay_mode", "debug").commit();
        assertEquals(4, OverlayChoice.read(p));
        p.edit().putString("performance_overlay_mode", "bogus").commit();
        assertEquals(2, OverlayChoice.read(p));
        p.edit().putBoolean("checkbox_enable_perf_overlay", false).putString("performance_overlay_mode", "debug").commit();
        assertEquals("A mode kept while the switch is off still reads as Off", 0, OverlayChoice.read(p));
        for (int choice = 0; choice < 5; choice++) {
            SharedPreferences.Editor editor = p.edit();
            OverlayChoice.save(editor, choice);
            editor.commit();
            assertEquals(choice, OverlayChoice.read(p));
            assertEquals(choice != 0, p.getBoolean("checkbox_enable_perf_overlay", false));
            if (choice != 0) assertEquals(OverlayChoice.MODES[choice - 1], p.getString("performance_overlay_mode", ""));
        }
        SharedPreferences.Editor editor = p.edit();
        OverlayChoice.save(editor, 0);
        editor.commit();
        assertEquals("Off keeps the last mode for the next time", "debug", p.getString("performance_overlay_mode", ""));
    }

    @Test
    public void highContrastIsNotedOnTheThemePickerBecauseItKeepsTheAppBlack() {
        prefs().edit().putBoolean("checkbox_high_contrast", true).commit();
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            Preference theme = section(controller, "app").findPreference("theme");
            assertEquals("System\nHigh contrast keeps the app black", theme.getSummary().toString());
        }
    }

    @Test
    public void thePickersOnTheInterfaceAndStreamPagesWriteTheStoredKeys() {
        prefs().edit().putBoolean("checkbox_always_dark", true).commit();
        // Choosing a theme restarts the screen, so these controllers are left open and each choice is read back
        // from a fresh screen.
        ActivityController<StreamSettings> first = Robolectric.buildActivity(StreamSettings.class).setup();
        PreferenceScreen app = section(first, "app");
        Preference theme = app.findPreference("theme");
        assertNull(app.findPreference("checkbox_oled_black"));
        assertEquals("Theme", theme.getTitle().toString());
        assertEquals("Dark", theme.getSummary().toString());
        choose(theme, 2);
        assertEquals("oled_black", prefs().getString("theme", null));
        assertFalse(prefs().contains("checkbox_always_dark"));
        ActivityController<StreamSettings> second = Robolectric.buildActivity(StreamSettings.class).setup();
        theme = section(second, "app").findPreference("theme");
        assertEquals("OLED black", theme.getSummary().toString());
        choose(theme, 0);
        assertEquals("system", prefs().getString("theme", null));
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            assertEquals("System", section(controller, "app").findPreference("theme").getSummary().toString());
            PreferenceScreen streaming = section(controller, "streaming");
            Preference overlay = streaming.findPreference("checkbox_enable_perf_overlay");
            assertNull(streaming.findPreference("performance_overlay_mode"));
            assertEquals("Performance overlay", overlay.getTitle().toString());
            assertEquals("Off", overlay.getSummary().toString());
            choose(overlay, 3);
            assertTrue(prefs().getBoolean("checkbox_enable_perf_overlay", false));
            assertEquals("statistics", prefs().getString("performance_overlay_mode", ""));
            assertEquals("Statistics", overlay.getSummary().toString());
            choose(overlay, 0);
            assertFalse(prefs().getBoolean("checkbox_enable_perf_overlay", true));
            assertEquals("Off", overlay.getSummary().toString());
        }
    }

    /** Opens a picker row and taps the choice at {@code index}. */
    private static void choose(Preference row, int index) {
        row.getOnPreferenceClickListener().onPreferenceClick(row);
        androidx.appcompat.app.AlertDialog dialog =
                (androidx.appcompat.app.AlertDialog) org.robolectric.shadows.ShadowDialog.getLatestDialog();
        android.widget.ListView list = dialog.getListView();
        list.performItemClick(list.getChildAt(index), index, list.getAdapter().getItemId(index));
        assertFalse(dialog.isShowing());
    }
}
