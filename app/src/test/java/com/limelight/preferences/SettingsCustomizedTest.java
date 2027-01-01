package com.limelight.preferences;

import android.app.Application;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.media.MediaCodecInfo;
import android.media.MediaFormat;
import android.preference.ListPreference;
import android.preference.Preference;
import android.preference.PreferenceGroup;
import android.preference.PreferenceManager;
import android.preference.PreferenceScreen;
import android.preference.TwoStatePreference;
import android.view.Display;

import androidx.appcompat.app.AlertDialog;

import com.limelight.PcViewLifecycleTest;
import com.limelight.R;
import com.limelight.binding.input.WheelSlots;
import com.limelight.binding.video.MediaCodecHelper;
import com.limelight.binding.video.PerformanceHudConfig;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.MediaCodecInfoBuilder;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowMediaCodecList;
import org.robolectric.util.ReflectionHelpers;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.Map;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;
import static com.limelight.preferences.SettingsStructureTest.open;
import static com.limelight.preferences.SettingsStructureTest.settle;

/** Customized settings lists what is not at its default, from every section, and each row leads to its setting and back. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, qualifiers = "en", application = Application.class, shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.binding.video"})
public class SettingsCustomizedTest {
    private static final String PHONE = "en-w393dp-h852dp-port-xhdpi", TABLET = "en-w1280dp-h800dp-land-xhdpi",
            TV = "en-w960dp-h540dp-land-television-xhdpi";
    private static final String HOST_AUDIO = "checkbox_host_audio";
    private Application app;
    private SharedPreferences prefs;

    @Before @After
    public void clear() {
        app = RuntimeEnvironment.getApplication();
        prefs = PreferenceManager.getDefaultSharedPreferences(app);
        prefs.edit().clear().commit();
    }

    @Test @Config(qualifiers = PHONE)
    public void onAPhone() { listsAndLeads(); }

    @Test @Config(qualifiers = TABLET)
    public void onATablet() { listsAndLeads(); }

    @Test @Config(qualifiers = TV)
    public void onATv() { listsAndLeads(); }

    private void listsAndLeads() {
        Intent intent = new Intent(app, StreamSettings.class).putExtra(StreamSettings.EXTRA_SECTION, SettingsCustomized.SECTION);
        ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class, intent).setup().visible();
        try {
            StreamSettings screen = controller.get();
            SettingsStructureTest.settle(screen);
            assertEquals("nothing is changed", Collections.singletonList(SettingsCustomized.NOTHING_CHANGED), keys(screen));

            // Rows of three sections; two of them keep their choice in switches of other names.
            SharedPreferences.Editor editor = prefs.edit().putBoolean(HOST_AUDIO, true);
            ControllersChoice.save(editor, ControllersChoice.ONE_PLAYER);
            StartScreenChoice.save(prefs, editor, StartScreenChoice.PCS);
            editor.commit();
            SettingsStructureTest.settle(screen);
            assertEquals("each once, in the settings' order", Arrays.asList("search_result_controllers", "search_result_" + HOST_AUDIO,
                    "search_result_list_open_on_start"), keys(screen));
            Preference audio = page(screen).findPreference("search_result_" + HOST_AUDIO);
            assertEquals("sound choice says its value", app.getString(R.string.sound_destination_both), String.valueOf(audio.getSummary()));

            audio.getOnPreferenceClickListener().onPreferenceClick(audio);
            SettingsStructureTest.settle(screen);
            assertEquals("the row leads to the setting", "audio", screen.section);
            assertNotNull(page(screen).findPreference(HOST_AUDIO));
            prefs.edit().putBoolean(HOST_AUDIO, false).commit();
            screen.getOnBackPressedDispatcher().onBackPressed();
            SettingsStructureTest.settle(screen);
            assertEquals("Back returns to the list", SettingsCustomized.SECTION, screen.section);
            assertEquals("without the setting set back meanwhile", Arrays.asList("search_result_controllers",
                    "search_result_list_open_on_start"), keys(screen));
        } finally {
            controller.pause().stop().destroy();
        }
    }

    /** A new install stores this screen's size and frame rate: neither is the player's change. */
    @Test
    public void whatFollowsTheScreenIsNotCustomized() {
        String rate = Integer.toString(com.limelight.binding.video.DisplayFrameRatePolicy.streamFrameRate(
                PreferenceResolution.panelMaxRefreshRate(app)));
        prefs.edit().putString(PreferenceConfiguration.RESOLUTION_PREF_STRING, "2560x1440")
                .putBoolean(PreferenceConfiguration.RESOLUTION_FOLLOWS_SCREEN_PREF_STRING, true)
                .putString(PreferenceConfiguration.FPS_PREF_STRING, rate)
                .putInt(PreferenceConfiguration.BITRATE_PREF_STRING, 12345)
                .putBoolean(PreferenceConfiguration.BITRATE_USER_SET_PREF_STRING, false).commit();
        assertFalse(changed(PreferenceConfiguration.RESOLUTION_PREF_STRING));
        assertFalse(changed(PreferenceConfiguration.FPS_PREF_STRING));
        assertFalse(changed(PreferenceConfiguration.BITRATE_PREF_STRING));

        // 1280x720 is preferences.xml's default, and still a choice here.
        prefs.edit().putString(PreferenceConfiguration.RESOLUTION_PREF_STRING, "1280x720")
                .putBoolean(PreferenceConfiguration.RESOLUTION_FOLLOWS_SCREEN_PREF_STRING, false)
                .putString(PreferenceConfiguration.FPS_PREF_STRING, "24")
                .putBoolean(PreferenceConfiguration.BITRATE_USER_SET_PREF_STRING, true).commit();
        assertTrue(changed(PreferenceConfiguration.RESOLUTION_PREF_STRING));
        assertTrue(changed(PreferenceConfiguration.FPS_PREF_STRING));
        assertTrue(changed(PreferenceConfiguration.BITRATE_PREF_STRING));
        assertFalse("the bitrate's row says it", changed(StreamSettings.AUTOMATIC_BITRATE_KEY));
    }

    @Test
    public void wheelUsesItsSavedPlaces() {
        assertFalse(changed("radial_wheel_places"));
        prefs.edit().putString(WheelSlots.PREF, "[\"action:disconnect\"]").commit();
        assertTrue(changed("radial_wheel_places"));
        prefs.edit().putString(WheelSlots.PREF, "").commit();
        assertFalse(changed("radial_wheel_places"));
    }

    @Test @Config(qualifiers = PHONE)
    public void idleSearchLeadsToParentAndCustomizedCanResetJustTheChild() {
        String gain = "seekbar_mic_gain";
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            StreamSettingsFragment audio = open(screen, "audio");
            assertNull(page(screen).findPreference(gain));
            String title = audio.findPreference(gain).getTitle().toString();
            String parent = audio.findPreference("checkbox_enable_mic").getTitle().toString();
            Preference hit = SettingsStructureTest.search(screen, title).getPreferenceScreen().findPreference("search_result_" + gain);
            assertTrue(hit.getSummary().toString().contains(parent));
            hit.getOnPreferenceClickListener().onPreferenceClick(hit);
            settle(screen);
            assertEquals("audio", screen.section);
            assertNotNull(page(screen).findPreference("checkbox_enable_mic"));
            assertNull(page(screen).findPreference(gain));

            prefs.edit().putInt(gain, 125).putBoolean("checkbox_mic_button", false).commit();
            settle(screen);
            assertFalse(page(screen).findPreference(gain).isEnabled());
            prefs.edit().putBoolean("checkbox_enable_mic", true).commit();
            settle(screen);
            assertTrue(page(screen).findPreference(gain).isEnabled());
            assertEquals(125, prefs.getInt(gain, 0));
            prefs.edit().putBoolean("checkbox_enable_mic", false).commit();
            open(screen, SettingsCustomized.SECTION);
            Preference row = page(screen).findPreference("search_result_" + gain);
            assertTrue(row.getSummary().toString().contains("125"));
            assertTrue(row.getSummary().toString().contains(parent));
            row.getOnPreferenceClickListener().onPreferenceClick(row);
            AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
            assertEquals(parent, dialog.getButton(AlertDialog.BUTTON_POSITIVE).getText().toString());
            dialog.getButton(AlertDialog.BUTTON_NEUTRAL).performClick();
            settle(screen);
            assertFalse(changed(gain));
            assertNull(page(screen).findPreference("search_result_" + gain));
            assertNotNull(page(screen).findPreference("search_result_checkbox_mic_button"));
            assertFalse(SettingRules.micOn(prefs));
        }
    }

    @Test
    public void hudAndCompactInfoFollowTheEffectiveStyleAndSecondScreen() {
        String info = PreferenceConfiguration.COMPACT_OVERLAY_DEVICE_INFO_PREF_STRING;
        String hud = SettingRules.HUD_CUSTOMIZE;
        try (ActivityController<StreamSettings> controller = SettingsStructureTest.startPreferences(null)) {
            StreamSettings screen = controller.get();
            PreferenceScreen streaming = open(screen, "streaming").getPreferenceScreen();
            assertNull(streaming.findPreference(hud));
            prefs.edit().putBoolean(OverlayChoice.ENABLED_KEY, true).putString(OverlayChoice.MODE_KEY, "micro").commit();
            assertTrue(streaming.findPreference(hud).isEnabled());
            assertNull(streaming.findPreference(info));
            prefs.edit().putString(OverlayChoice.MODE_KEY, "compact").commit();
            assertNotNull(streaming.findPreference(info));
            prefs.edit().putString(OverlayChoice.MODE_KEY, "statistics").commit();
            assertNull(streaming.findPreference(info));
            SharedPreferences.Editor editor = prefs.edit();
            PerformanceHudConfig.defaults().withStyle(PerformanceHudConfig.Style.STANDARD).save(editor);
            editor.putInt(SettingRules.OVERLAY_OPACITY, 60).commit();
            assertNotNull(streaming.findPreference(info));
            prefs.edit().putString(OverlayChoice.MODE_KEY, "debug").commit();
            assertNull(streaming.findPreference(info));
            prefs.edit().putBoolean(OverlayChoice.ENABLED_KEY, false).commit();
            assertFalse(streaming.findPreference(hud).isEnabled());
            assertFalse(streaming.findPreference(SettingRules.OVERLAY_OPACITY).isEnabled());
            assertNull(streaming.findPreference(SettingRules.OVERLAY_POSITION));
            assertTrue(changed(hud));
            prefs.edit().putBoolean("checkbox_dual_screen", true).commit();
            assertTrue(streaming.findPreference(hud).isEnabled());
            assertTrue(streaming.findPreference(info).isEnabled());
            assertEquals(60, prefs.getInt(SettingRules.OVERLAY_OPACITY, 0));
            assertTrue(PerformanceHudConfig.load(prefs).styleCustomized);
        }
    }

    @Test
    public void mutedPlaybackPreservesDeviceGateAndLeavesSendingIndependent() {
        SettingsHideTest.Devices devices = new SettingsHideTest.Devices();
        prefs.edit().putBoolean("checkbox_mute_audio", true).putString("list_sound_buffer", "120").commit();
        try (ActivityController<StreamSettings> controller = SettingsStructureTest.startPreferences(devices)) {
            StreamSettingsFragment audio = open(controller.get(), "audio");
            PreferenceScreen rows = audio.getPreferenceScreen();
            assertNull(rows.findPreference("checkbox_sound_as_media"));
            devices.leAudioEarbuds = true;
            audio.devicesChanged();
            String[] playback = {"checkbox_sound_as_media", "list_sound_buffer", "list_audio_passthrough_format",
                    "audio_output_device", "checkbox_enable_audiofx", "checkbox_mute_on_focus_loss"};
            for (String key : playback) {
                assertTrue(key, rows.findPreference(key).isEnabled());
                assertTrue(key, rows.findPreference(key).getSummary().toString().contains(app.getString(R.string.sound_destination_muted)));
            }
            for (String key : new String[] {HOST_AUDIO, "checkbox_enable_mic", "list_mic_input_device"}) {
                assertTrue(key, rows.findPreference(key).isEnabled());
            }
            prefs.edit().putBoolean("checkbox_mute_audio", false).commit();
            for (String key : playback) {
                assertTrue(key, rows.findPreference(key).isEnabled());
                assertFalse(key, String.valueOf(rows.findPreference(key).getSummary()).contains(app.getString(R.string.sound_destination_muted)));
            }
            assertEquals("120", prefs.getString("list_sound_buffer", null));
        }
    }

    @Test
    public void partialPadAndSharingOnlyDisableInapplicableChoices() {
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_TOUCHSCREEN, true);
        prefs.edit().putBoolean("checkbox_show_onscreen_controls", true).putBoolean("checkbox_only_show_L3R3", true).commit();
        try (ActivityController<StreamSettings> controller = SettingsStructureTest.startPreferences(null)) {
            PreferenceScreen input = open(controller.get(), "input").getPreferenceScreen();
            for (String key : new String[] {"list_osc_stick_mode", "seekbar_osc_stick_deadzone",
                    "checkbox_show_guide_button", "checkbox_show_touchpad_button"}) {
                assertNull(key, input.findPreference(key));
            }
            assertTrue(input.findPreference("checkbox_osc_steam_controls").isEnabled());
            Preference own = input.findPreference("checkbox_onscreen_own_player");
            Preference hide = input.findPreference("checkbox_osc_auto_hide");
            assertFalse(own.isEnabled());
            assertFalse(hide.isEnabled());
            prefs.edit().putBoolean("checkbox_only_show_L3R3", false).putBoolean("checkbox_onscreen_own_player", true).commit();
            assertTrue(own.isEnabled());
            assertFalse(hide.isEnabled());
            prefs.edit().putBoolean("checkbox_multi_controller", false).commit();
            assertFalse(own.isEnabled());
            assertTrue(hide.isEnabled());
            assertTrue(prefs.getBoolean("checkbox_onscreen_own_player", false));
        }
    }

    @Test @Config(sdk = 31)
    public void android12FirstLaunchAndResetAllLeaveMotionImplicit() {
        // Use the PC library's normal first-run path without waiting for a real GL surface.
        GlPreferences gl = GlPreferences.readPreferences(app);
        gl.savedFingerprint = android.os.Build.FINGERPRINT;
        gl.glRenderer = "Test renderer";
        gl.writePreferences();
        String motion = PreferenceConfiguration.GAMEPAD_MOTION_SENSORS_PREF_STRING;
        try (ActivityController<PcViewLifecycleTest.Library> library =
                     Robolectric.buildActivity(PcViewLifecycleTest.Library.class).setup()) {
            assertTrue("PC library filled XML defaults", prefs.contains("checkbox_spatial_sound"));
            assertFalse(prefs.contains(motion));
        }
        assertMotionNotCustomized(motion);

        prefs.edit().putBoolean(motion, true).commit();
        StreamSettingsDefaults.fill(app, prefs, false);
        assertTrue("ordinary launch keeps an explicit choice", prefs.getBoolean(motion, false));
        StreamSettings.resetAllSettings(app);
        assertFalse(prefs.contains(motion));
        assertMotionNotCustomized(motion);
    }

    private void assertMotionNotCustomized(String motion) {
        try (ActivityController<StreamSettings> controller = SettingsStructureTest.startPreferences(null)) {
            PreferenceScreen rows = open(controller.get(), SettingsCustomized.SECTION).getPreferenceScreen();
            assertNull(rows.findPreference("search_result_" + motion));
            assertFalse(prefs.contains(motion));
        }
    }

    @Test @Config(sdk = 31)
    public void android12MotionDefaultStaysImplicitAndDeviceMotionIsIndependent() {
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_SENSOR_GYROSCOPE, true);
        String motion = PreferenceConfiguration.GAMEPAD_MOTION_SENSORS_PREF_STRING;
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            PreferenceScreen rows = open(screen, StreamSettings.CONTROLLER_SECTION).getPreferenceScreen();
            TwoStatePreference pad = (TwoStatePreference) rows.findPreference(motion);
            assertFalse(pad.isChecked());
            assertFalse(prefs.contains(motion));
            assertFalse(changed(motion));
            assertTrue(rows.findPreference("checkbox_gamepad_motion_fallback").isEnabled());
            assertTrue(rows.findPreference("list_gyro_button").isEnabled());
            pad.setChecked(true);
            assertTrue(prefs.getBoolean(motion, false));
            prefs.edit().putBoolean("checkbox_send_controllers", false).commit();
            assertFalse(rows.findPreference("checkbox_gamepad_motion_fallback").isEnabled());
            assertTrue(rows.findPreference("list_gyro_button").isEnabled());
            Preference row = open(screen, SettingsCustomized.SECTION).getPreferenceScreen().findPreference("search_result_" + motion);
            row.getOnPreferenceClickListener().onPreferenceClick(row);
            AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
            dialog.getButton(AlertDialog.BUTTON_NEUTRAL).performClick();
            settle(screen);
            assertFalse(prefs.contains(motion));
            assertFalse(pad.isChecked());
            assertTrue(pad.isPersistent());
            prefs.edit().putBoolean("checkbox_send_controllers", true).commit();
            open(screen, StreamSettings.CONTROLLER_SECTION);
            assertFalse(prefs.contains(motion));
            assertFalse(pad.isChecked());
        }
    }

    @Test
    public void restoredRowsUseTheirOwnSummariesInsteadOfDialogHelp() {
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_USB_HOST, true);
        shadowOf(app.getPackageManager()).setSystemFeature(PackageManager.FEATURE_TOUCHSCREEN, true);
        try (ActivityController<StreamSettings> controller = SettingsStructureTest.startPreferences(null)) {
            StreamSettings screen = controller.get();
            prefs.edit().putBoolean("checkbox_show_onscreen_controls", true).commit();
            assertNull(open(screen, "input").getPreferenceScreen().findPreference("reset_osc").getSummary());
            prefs.edit().putBoolean("checkbox_usb_dualsense_haptics", true).commit();
            Preference haptics = open(screen, StreamSettings.CONTROLLER_SECTION).getPreferenceScreen()
                    .findPreference("checkbox_usb_dualsense_haptics");
            assertFalse(haptics.isEnabled());
            prefs.edit().putBoolean("checkbox_usb_dualsense", true).commit();
            assertTrue(haptics.isEnabled());
            assertEquals(app.getString(R.string.settings_needs_host_support), haptics.getSummary());
        }
    }

    /** HDR10+ is a choice of its own only on a screen that shows it with a decoder that needs longer for it. */
    @Test
    public void hdr10PlusIsListedOnlyWhereItAddsDelay() throws Exception {
        SimpleProfileTest.hdrDisplay(app);
        ShadowMediaCodecList.addCodec(MediaCodecInfoBuilder.newBuilder().setName("c2.qti.hevc.decoder").setIsHardwareAccelerated(true)
                .setCapabilities(MediaCodecInfoBuilder.CodecCapabilitiesBuilder.newBuilder()
                        .setMediaFormat(MediaFormat.createVideoFormat("video/hevc", 1920, 1080))
                        .setProfileLevels(new MediaCodecInfo.CodecProfileLevel[0]).setColorFormats(new int[] {21}).build()).build());
        MediaCodecHelper.forgetCodecList();
        Map<String, List<String>> declared = ReflectionHelpers.getStaticField(MediaCodecHelper.class, "vendorParameterCache");
        declared.put("c2.qti.hevc.decoder", Arrays.asList("vendor.qti-ext-dec-picture-order.enable", "vendor.qti-ext-output-fence.enable"));
        try {
            assertEquals(Arrays.asList("auto", "hdr10"), hdrFormatsListed(false));
            assertEquals(Arrays.asList("auto", "hdr10", "hdr10_plus"), hdrFormatsListed(true));
            prefs.edit().putString(HdrFormatChoice.PREF_KEY, "hdr10_plus").commit();
            assertEquals("a stored choice stays", Arrays.asList("auto", "hdr10", "hdr10_plus"), hdrFormatsListed(false));
        } finally {
            declared.remove("c2.qti.hevc.decoder");
            MediaCodecHelper.forgetCodecList();
        }
    }

    private List<String> hdrFormatsListed(boolean hdr10PlusScreen) throws Exception {
        Display display = PreferenceConfiguration.defaultDisplay(app);
        shadowOf(display).setDisplayHdrCapabilities(display.getDisplayId(), 1000f, 500f, 0.0001f, hdr10PlusScreen ?
                new int[] {Display.HdrCapabilities.HDR_TYPE_HDR10, Display.HdrCapabilities.HDR_TYPE_HDR10_PLUS} :
                new int[] {Display.HdrCapabilities.HDR_TYPE_HDR10});
        prefs.edit().putBoolean("checkbox_enable_hdr", true).commit();
        try (ActivityController<StreamSettings> controller = SettingsStructureTest.startPreferences(null)) {
            StreamSettingsFragment advanced = open(controller.get(), "advanced");
            for (Thread thread : Thread.getAllStackTraces().keySet()) {
                if ("HDR10+ decoder probe".equals(thread.getName())) thread.join(5000);
            }
            shadowOf(android.os.Looper.getMainLooper()).idle();
            List<String> listed = new ArrayList<>();
            for (CharSequence value : ((ListPreference) advanced.findPreference(HdrFormatChoice.PREF_KEY)).getEntryValues()) {
                listed.add(value.toString());
            }
            return listed;
        }
    }

    @Test @Config(sdk = 30)
    public void hdrBrightnessStaysEditableWhileFormatWaitsForHdrOrAnOverride() {
        SimpleProfileTest.hdrDisplay(app);
        // A fresh install with a compatible display starts in HDR Auto. Test explicit Off.
        prefs.edit().putBoolean("checkbox_enable_hdr", false).commit();
        try (ActivityController<StreamSettings> controller = SettingsStructureTest.startPreferences(null)) {
            StreamSettings screen = controller.get();
            String brightness = PreferenceConfiguration.HDR_MAX_BRIGHTNESS_PREF_STRING;
            Preference row = open(screen, "video").getPreferenceScreen().findPreference(brightness);
            assertTrue(row.isEnabled());
            assertEquals(SettingRules.unusedReason(app, brightness, prefs), row.getSummary());
            PreferenceScreen advanced = open(screen, "advanced").getPreferenceScreen();
            assertNull(advanced.findPreference(HdrFormatChoice.PREF_KEY));
            prefs.edit().putString(HdrFormatChoice.PREF_KEY, "hdr10").commit();
            assertFalse(advanced.findPreference(HdrFormatChoice.PREF_KEY).isEnabled());
            prefs.edit().putBoolean("checkbox_enable_hdr", true).commit();
            assertTrue(advanced.findPreference(HdrFormatChoice.PREF_KEY).isEnabled());
            assertEquals("hdr10", prefs.getString(HdrFormatChoice.PREF_KEY, null));
            assertNull(open(screen, "video").getPreferenceScreen().findPreference(brightness).getSummary());
        }
    }

    @Test
    public void explicitCodecKeepsQualityAndDecoderChoices() {
        prefs.edit().putString("video_format", "forcepyrowave").putString(SettingRules.ADAPTIVE_QUALITY, "motion")
                .putString(SettingRules.ADAPTIVE_QUALITY_MIN_FPS, "60").commit();
        try (ActivityController<StreamSettings> controller = SettingsStructureTest.startPreferences(null)) {
            StreamSettings screen = controller.get();
            PreferenceScreen video = open(screen, "video").getPreferenceScreen();
            for (String key : new String[] {SettingRules.ADAPTIVE_QUALITY, SettingRules.ADAPTIVE_QUALITY_MIN_FPS,
                    SettingRules.ADAPTIVE_QUALITY_MIN_RESOLUTION}) {
                assertTrue(key, video.findPreference(key).isEnabled());
                assertTrue(key, video.findPreference(key).getSummary().toString().contains("PyroWave"));
            }
            prefs.edit().putString(SettingRules.ADAPTIVE_QUALITY, "off").commit();
            assertTrue(video.findPreference(SettingRules.ADAPTIVE_QUALITY).isEnabled());
            assertTrue(video.findPreference(SettingRules.ADAPTIVE_QUALITY).getSummary().toString().contains("PyroWave"));
            prefs.edit().putString("video_format", "forceav1").commit();
            assertTrue(video.findPreference(SettingRules.ADAPTIVE_QUALITY_MIN_FPS).isEnabled());
            assertFalse(video.findPreference(SettingRules.ADAPTIVE_QUALITY_MIN_FPS).getSummary().toString().contains("PyroWave"));
            assertEquals("60", prefs.getString(SettingRules.ADAPTIVE_QUALITY_MIN_FPS, null));
            String hevc = PreferenceConfiguration.HEVC_LOW_LATENCY_MODE_PREF_STRING;
            PreferenceScreen advanced = open(screen, "advanced").getPreferenceScreen();
            assertNull(advanced.findPreference(hevc));
            prefs.edit().putBoolean(SettingRules.SHOW_DEBUG, true).commit();
            assertTrue(advanced.findPreference(hevc).isEnabled());
            assertTrue(advanced.findPreference(hevc).getSummary().toString().contains("HEVC"));
            prefs.edit().putString("video_format", "forceh265").commit();
            assertFalse(advanced.findPreference(hevc).getSummary().toString().contains("HEVC"));
            String av1 = PreferenceConfiguration.AV1_LOW_LATENCY_MODE_PREF_STRING;
            assertTrue(SettingRules.unusedReason(app, av1, prefs).contains("AV1"));
            prefs.edit().putString("video_format", "auto").commit();
            assertNull(SettingRules.unusedReason(app, av1, prefs));
        }
    }

    private boolean changed(String key) {
        return SettingsCustomized.changed(app, key, prefs, prefs.getAll());
    }

    private static PreferenceScreen page(StreamSettings screen) {
        return ((StreamSettings.SettingsFragment) SettingsStructureTest.shown(screen)).getPreferenceScreen();
    }

    /** The page's rows by key, whatever group they are in. */
    private static List<String> keys(StreamSettings screen) {
        List<String> keys = new ArrayList<>();
        PreferenceScreen page = page(screen);
        for (int i = 0; i < page.getPreferenceCount(); i++) {
            Preference entry = page.getPreference(i);
            if (entry instanceof PreferenceGroup) keys.addAll(SettingsStructureTest.keys((PreferenceGroup) entry));
            else keys.add(entry.getKey());
        }
        return keys;
    }
}
