package com.limelight.preferences;

import android.app.Application;
import android.content.SharedPreferences;
import android.view.Display;

import com.limelight.R;
import com.limelight.binding.video.DisplayFrameRatePolicy;
import com.limelight.binding.video.RefreshSwitchMonitorTest;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.util.Arrays;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;

import static com.limelight.preferences.SettingsKeysTest.RETIRED;
import static com.limelight.preferences.SettingsKeysTest.keysInXml;
import static com.limelight.preferences.SettingsKeysTest.prefs;
import static org.junit.Assert.*;

/** Preference migrations, composite picker choices, and Reset-all clearing behavior. */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class SettingsMigrationsAndChoicesTest {
    @Before
    public void aScreenWithArr() {
        DisplayFrameRatePolicy.vrrOfferedOverride = true;
    }

    @After
    public void clear() {
        prefs().edit().clear().commit();
        RuntimeEnvironment.getApplication().getSharedPreferences("StreamProfiles", 0).edit().clear().commit();
        DisplayFrameRatePolicy.vrrOfferedOverride = null;
    }

    @Test
    public void passthroughDefaultsToOffAndUnknownFormatsKeepAutomatic() {
        Application app = RuntimeEnvironment.getApplication();
        PreferenceConfiguration defaults = PreferenceConfiguration.readPreferences(app);
        assertFalse(defaults.audioPassthrough);
        assertEquals(0, defaults.audioPassthroughCodec);
        prefs().edit().putBoolean("checkbox_audio_passthrough", true)
                .putString("list_audio_passthrough_format", "future").commit();
        PreferenceConfiguration migrated = PreferenceConfiguration.readPreferences(app);
        assertTrue(migrated.audioPassthrough);
        assertEquals(0, migrated.audioPassthroughCodec);
        prefs().edit().putString("list_audio_passthrough_format", "eac3").commit();
        PreferenceConfiguration eac3 = PreferenceConfiguration.readPreferences(app);
        assertTrue(eac3.audioPassthrough);
        assertEquals(com.limelight.binding.audio.AudioPassthrough.CODEC_EAC3, eac3.audioPassthroughCodec);
        assertFalse(eac3.audioPassthroughSpdif);
        prefs().edit().putString("list_audio_passthrough_format", "ac3_spdif").commit();
        PreferenceConfiguration optical = PreferenceConfiguration.readPreferences(app);
        assertEquals(com.limelight.binding.audio.AudioPassthrough.CODEC_AC3, optical.audioPassthroughCodec);
        assertTrue(optical.audioPassthroughSpdif);
    }

    /** A TV's menu may run without HDR while the stream's mode has it. */
    @Test
    @Config(sdk = 35, shadows = RefreshSwitchMonitorTest.FakePanel.class)
    public void hdrIsOfferedWhereOnlyAnotherModeOfTheScreenShowsIt() {
        Application app = RuntimeEnvironment.getApplication();
        Display.Mode menu = RefreshSwitchMonitorTest.mode(1, 1920, 1080, 60f, new int[0]);
        Display.Mode hdr = RefreshSwitchMonitorTest.mode(2, 3840, 2160, 60f, new int[] {
                Display.HdrCapabilities.HDR_TYPE_HDR10, Display.HdrCapabilities.HDR_TYPE_DOLBY_VISION});
        try {
            RefreshSwitchMonitorTest.FakePanel.set(menu, menu, hdr);
            assertFalse("a phone stays in its mode", SimpleProfile.hdrOffered(app));
            org.robolectric.Shadows.shadowOf(app.getPackageManager())
                    .setSystemFeature(android.content.pm.PackageManager.FEATURE_LEANBACK, true);
            assertTrue(SimpleProfile.hdrOffered(app));
            assertTrue("and what else that mode shows", com.limelight.binding.video.HdrPolicy.hasDolbyVision(
                    com.limelight.binding.video.HdrPolicy.offeredHdrTypes(app, PreferenceConfiguration.activeDisplay(app))));
            RefreshSwitchMonitorTest.FakePanel.set(menu, menu);
            assertFalse("no mode shows HDR", SimpleProfile.hdrOffered(app));
            RefreshSwitchMonitorTest.FakePanel.set(hdr, menu, hdr);
            assertFalse("the TV's own settings keep it off", SimpleProfile.hdrOffered(app));
        } finally {
            RefreshSwitchMonitorTest.FakePanel.clear();
        }
    }

    /** What the player turned on counts as their choice; HDR that Auto found possible does not. */
    @Test
    public void hdrIsThePlayersChoiceUnlessAutoSetIt() {
        Application app = RuntimeEnvironment.getApplication();
        prefs().edit().putBoolean("checkbox_enable_hdr", true).commit();
        assertTrue(PreferenceConfiguration.readPreferences(app).hdrChosen);
        prefs().edit().putBoolean(TipSettings.AUTO_HDR, true).commit();
        PreferenceConfiguration automatic = PreferenceConfiguration.readPreferences(app);
        assertTrue(automatic.enableHdr);
        assertFalse(automatic.hdrChosen);
        // Turned on for one profile, as for one PC or game.
        app.getSharedPreferences("StreamProfiles", 0).edit().putString("order", "1").putString("name.1", "TV")
                .putString("values.1", "v2;hdr=true").putString("active", "1").commit();
        assertTrue(PreferenceConfiguration.readPreferences(app, "pc").hdrChosen);
        app.getSharedPreferences("StreamProfiles", 0).edit().putString("values.1", "v2;hdr=false").commit();
        assertFalse(PreferenceConfiguration.readPreferences(app, "pc").hdrChosen);
    }

    @Test
    public void renamedSettingsKeepTheirStoredValueUnderTheNewName() {
        for (String[] rename : PreferenceConfiguration.RENAMED_PREFS) {
            assertTrue(rename[0], RETIRED.contains(rename[0]));
        }
        prefs().edit().putBoolean("checkbox_auto_bitrate", true).putBoolean("adaptive_bitrate", false).commit();
        assertTrue(PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication()).autoBitrate);
        assertFalse(prefs().contains("checkbox_auto_bitrate"));
        assertFalse(prefs().contains("adaptive_bitrate"));
        assertEquals(AutoBitrateChoice.SOONER, prefs().getString(AutoBitrateChoice.SETTINGS_KEY, null));
        assertTrue(PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication()).autoBitrate);
        prefs().edit().putBoolean("checkbox_auto_bitrate", false).commit();
        assertFalse(PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication()).autoBitrate);
        assertFalse(prefs().contains("checkbox_auto_bitrate"));
        assertEquals(AutoBitrateChoice.PC, prefs().getString(AutoBitrateChoice.SETTINGS_KEY, null));

        // Direct migrateKeyNames + retireUnusedPrefs must preserve checkbox_auto_bitrate in lower_bitrate.
        prefs().edit().clear().putBoolean("checkbox_auto_bitrate", true).commit();
        PreferenceMigrations.migrateKeyNames(prefs());
        PreferenceMigrations.retireUnusedPrefs(prefs());
        assertFalse(prefs().contains("checkbox_auto_bitrate"));
        assertFalse(prefs().contains(AutoBitrateChoice.RETIRED_BUSY));
        assertEquals(AutoBitrateChoice.SOONER, prefs().getString(AutoBitrateChoice.SETTINGS_KEY, null));
        assertTrue(PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication()).autoBitrate);
    }

    /** Up to 8.1.1 the overlay's opacity was a share of a panel 80% opaque: what a person chose keeps its look, once. */
    @Test
    public void anEarlierOverlayOpacityLooksTheSameUnderItsNewNumber() {
        Application app = RuntimeEnvironment.getApplication();
        assertEquals("a new install", 80, PreferenceConfiguration.readPreferences(app).overlayOpacity);
        for (int[] share : new int[][] {{100, 80}, {95, 75}, {75, 60}, {50, 40}, {25, 20}, {20, 20}}) {
            // The XML default may be written before the first read, and an imported backup brings the old key back.
            prefs().edit().clear().putInt("performance_overlay_panel_opacity", 80)
                    .putInt("performance_overlay_opacity", share[0]).commit();
            for (int read = 1; read <= 2; read++) {
                assertEquals(share[0] + "%, read " + read, share[1], PreferenceConfiguration.readPreferences(app).overlayOpacity);
                assertFalse(prefs().contains("performance_overlay_opacity"));
            }
        }
    }

    // nightjar#243: 7.2.0 removed "Low-latency decoding" and deleted a saved Off, which some boxes need for AV1.
    @Test
    public void lowLatencyDecodingOffFromBefore720KeepsAv1WithoutItsFlags() {
        Application app = RuntimeEnvironment.getApplication();
        Object[][] cases = {
                {false, false, PreferenceConfiguration.AV1_LOW_LATENCY_OFF},
                {true, false, PreferenceConfiguration.AV1_LOW_LATENCY_AUTO},
                {false, true, PreferenceConfiguration.AV1_LOW_LATENCY_AUTO},
                {true, true, PreferenceConfiguration.AV1_LOW_LATENCY_AUTO},
        };
        for (Object[] row : cases) {
            prefs().edit().clear()
                    .putInt(SettingsCatalogGen.PREFS_VERSION_PREF_STRING, SettingsCatalogGen.PROFILE_NATIVE_VERSION)
                    // The XML default may be written before the first read.
                    .putString("list_av1_low_latency_mode", "auto")
                    .putBoolean("checkbox_codec_low_latency", (Boolean) row[0])
                    .putBoolean("checkbox_vendor_low_latency", (Boolean) row[1]).commit();
            PreferenceConfiguration read = PreferenceConfiguration.readPreferences(app);
            assertEquals(Arrays.toString(row), row[2], read.av1LowLatencyMode);
            assertEquals(PreferenceConfiguration.HEVC_LOW_LATENCY_AUTO, read.hevcLowLatency());
            assertFalse(prefs().contains("checkbox_codec_low_latency"));
            assertFalse(prefs().contains("checkbox_vendor_low_latency"));
            assertEquals(row[2], PreferenceConfiguration.readPreferences(app).av1LowLatencyMode);
        }
        // A choice made since then stays, also when an older backup brings the switch back.
        prefs().edit().putString("list_av1_low_latency_mode", "on")
                .putBoolean("checkbox_codec_low_latency", false).putBoolean("checkbox_vendor_low_latency", false).commit();
        assertEquals(PreferenceConfiguration.AV1_LOW_LATENCY_ON, PreferenceConfiguration.readPreferences(app).av1LowLatencyMode);
    }

    @Test
    public void theThemeMovesFromItsTwoSwitchesToOneValue() {
        Object[][] cases = {
                {false, false, "system"}, {true, false, "dark"}, {true, true, "oled_black"},
                {false, true, "oled_black"},
        };
        for (Object[] row : cases) {
            prefs().edit().clear().putBoolean("checkbox_always_dark", (Boolean) row[0])
                    .putBoolean("checkbox_oled_black", (Boolean) row[1]).commit();
            PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication());
            assertEquals(row[2], prefs().getString(com.limelight.ui.AppTheme.THEME, null));
            assertFalse(prefs().contains("checkbox_always_dark"));
            assertFalse(prefs().contains("checkbox_oled_black"));
        }
        prefs().edit().putString(com.limelight.ui.AppTheme.THEME, "oled_black").putBoolean("checkbox_always_dark", false).commit();
        assertEquals("system", com.limelight.ui.AppTheme.theme(prefs()));
        PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication());
        assertEquals("system", prefs().getString(com.limelight.ui.AppTheme.THEME, null));
        assertFalse(com.limelight.ui.AppTheme.isDark(RuntimeEnvironment.getApplication()));
    }

    @Test
    public void theControllerStyleIsGoneAndOnlyAModernChoiceSkipsTheClassicCarryOver() {
        Application app = RuntimeEnvironment.getApplication();
        SharedPreferences controller = app.getSharedPreferences("osc_modern", android.content.Context.MODE_PRIVATE);
        controller.edit().clear().commit();
        prefs().edit().putString("list_osc_style", "classic").commit();
        PreferenceConfiguration.readPreferences(app);
        assertFalse(prefs().contains("list_osc_style"));
        assertFalse(controller.contains("classic-migrated"));
        assertTrue(controller.getBoolean("classic-style", false));

        controller.edit().clear().commit();
        prefs().edit().putString("list_osc_style", "modern").commit();
        PreferenceConfiguration.readPreferences(app);
        assertFalse(controller.contains("classic-style"));
        assertFalse(prefs().contains("list_osc_style"));
        assertTrue(controller.getBoolean("classic-migrated", false));

        controller.edit().clear().commit();
        prefs().edit().putInt("list_osc_style", 1).commit();
        PreferenceConfiguration.readPreferences(app);
        PreferenceConfiguration.readPreferences(app);
        assertFalse(prefs().contains("list_osc_style"));
        assertFalse(controller.contains("classic-migrated"));
        assertTrue(controller.getBoolean("classic-style", false));
    }

    @Test
    public void aDecoderCrashResetClearsTheScreenOutputWithVulkan() {
        SharedPreferences p = prefs();
        p.edit().putBoolean("checkbox_vulkan_render", true)
                .putString("list_direct_to_screen", "fastest").commit();
        PreferenceConfiguration.resetStreamingSettings(RuntimeEnvironment.getApplication());
        assertFalse(p.contains("checkbox_vulkan_render"));
        assertFalse(p.contains("list_direct_to_screen"));
    }

    @Test
    public void whoHadTheVulkanFrontBufferKeepsItAndEveryoneElseGoesStraightToTheScreen() {
        SharedPreferences p = prefs();
        p.edit().putBoolean("checkbox_vulkan_front_buffer", true).commit();
        assertEquals(DirectToScreen.FASTEST, PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication()).directToScreen);
        assertFalse(p.contains("checkbox_vulkan_front_buffer"));
        assertEquals("fastest", p.getString("list_direct_to_screen", null));

        p.edit().clear().putBoolean("checkbox_vulkan_front_buffer", false).commit();
        assertEquals(DirectToScreen.ON, PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication()).directToScreen);
        assertFalse(p.contains("checkbox_vulkan_front_buffer"));

        // An older backup does not undo a choice made since.
        p.edit().clear().putBoolean("checkbox_vulkan_front_buffer", true).putString("list_direct_to_screen", "off").commit();
        assertEquals(DirectToScreen.OFF, PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication()).directToScreen);
    }

    @Test
    public void renderThroughOpenGlUsersMoveToVulkanOnce() {
        SharedPreferences p = prefs();
        p.edit().putBoolean("checkbox_gl_render", true).commit();
        assertTrue(PreferenceConfiguration.migrateRetiredGlRender(p, 33));
        assertFalse(p.contains("checkbox_gl_render"));
        assertTrue(p.getBoolean("checkbox_vulkan_render", false));
        assertTrue(PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication()).vulkanRender);

        p.edit().putBoolean("checkbox_vulkan_render", false).commit();
        assertFalse(PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication()).vulkanRender);
    }

    @Test
    public void openGlUsersWithAnUpscalerOrAnOldAndroidDoNotGetVulkan() {
        SharedPreferences p = prefs();
        p.edit().putBoolean("checkbox_gl_render", true).putString("upscaling_mode", "fsr1").commit();
        assertFalse(PreferenceConfiguration.migrateRetiredGlRender(p, 33));
        assertFalse(p.contains("checkbox_gl_render"));
        assertFalse(p.contains("checkbox_vulkan_render"));

        p.edit().putBoolean("checkbox_gl_render", true).remove("upscaling_mode").commit();
        assertFalse(PreferenceConfiguration.migrateRetiredGlRender(p, 28));
        assertFalse(p.contains("checkbox_gl_render"));
        assertFalse(p.contains("checkbox_vulkan_render"));

        p.edit().putBoolean("checkbox_gl_render", true).putString("upscaling_mode", "off").commit();
        assertTrue(PreferenceConfiguration.migrateRetiredGlRender(p, 29));
        assertTrue(p.getBoolean("checkbox_vulkan_render", false));
    }

    @Test
    public void anExplicitVulkanChoiceBeatsTheOldOpenGlSwitch() {
        SharedPreferences p = prefs();
        p.edit().putBoolean("checkbox_gl_render", true).putBoolean("checkbox_vulkan_render", false).commit();
        assertFalse(PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication()).vulkanRender);
        assertFalse(p.contains("checkbox_gl_render"));
    }

    @Test
    public void anOffOpenGlSwitchLeavesVulkanUnsetAndIsDropped() {
        SharedPreferences p = prefs();
        p.edit().putBoolean("checkbox_gl_render", false).commit();
        assertFalse(PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication()).vulkanRender);
        assertFalse(p.contains("checkbox_gl_render"));
        assertFalse(p.contains("checkbox_vulkan_render"));
    }

    @Test
    public void touchModeKeepsTheOlderSwitchesAndAddsTheNewerModes() {
        Application app = RuntimeEnvironment.getApplication();
        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(app);
        assertEquals(com.limelight.binding.input.touch.TouchMode.TRACKPAD, config.touchMode);
        assertTrue(config.touchscreenTrackpad);

        prefs().edit().putBoolean("checkbox_touchscreen_trackpad", false).putBoolean("checkbox_native_touch", true).commit();
        assertEquals(com.limelight.binding.input.touch.TouchMode.MULTI_TOUCH,
                PreferenceConfiguration.readPreferences(app).touchMode);

        for (int mode : new int[] {com.limelight.binding.input.touch.TouchMode.LOCAL_CURSOR,
                com.limelight.binding.input.touch.TouchMode.OFF, com.limelight.binding.input.touch.TouchMode.TOUCHPAD,
                com.limelight.binding.input.touch.TouchMode.DIRECT}) {
            SharedPreferences.Editor editor = prefs().edit();
            com.limelight.binding.input.touch.TouchMode.save(editor, mode);
            editor.commit();
            config = PreferenceConfiguration.readPreferences(app);
            assertEquals(mode, config.touchMode);
            assertEquals(mode != com.limelight.binding.input.touch.TouchMode.DIRECT,
                    prefs().getBoolean("checkbox_touchscreen_trackpad", true));
            assertEquals(mode != com.limelight.binding.input.touch.TouchMode.DIRECT, config.touchscreenTrackpad);
            assertFalse(prefs().getBoolean("checkbox_native_touch", true));
        }
    }

    @Test
    public void mouseModeKeepsTheOlderSwitchAndAddsAutomaticAsTheDefault() {
        Application app = RuntimeEnvironment.getApplication();
        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(app);
        assertEquals(MouseModeChoice.AUTOMATIC, config.mouseMode);
        assertFalse(config.absoluteMouseMode);

        // A Desktop pointer picked in an older version stays one; its Captured (the switch off) becomes Automatic.
        prefs().edit().putBoolean("checkbox_absolute_mouse_mode", true).commit();
        config = PreferenceConfiguration.readPreferences(app);
        assertEquals(MouseModeChoice.DESKTOP, config.mouseMode);
        assertTrue(config.absoluteMouseMode);

        for (int mode : new int[] {MouseModeChoice.CAPTURED, MouseModeChoice.DESKTOP, MouseModeChoice.AUTOMATIC}) {
            SharedPreferences.Editor editor = prefs().edit();
            MouseModeChoice.save(editor, mode);
            editor.commit();
            config = PreferenceConfiguration.readPreferences(app);
            assertEquals(mode, config.mouseMode);
            assertEquals(mode, MouseModeChoice.read(app, prefs()));
            // An older version reads the switch: on only for Desktop pointer.
            assertEquals(mode == MouseModeChoice.DESKTOP, prefs().getBoolean("checkbox_absolute_mouse_mode", false));
            assertEquals(mode == MouseModeChoice.DESKTOP, config.absoluteMouseMode);
        }
        assertEquals("automatic", prefs().getString(MouseModeChoice.PREF, null));

        // An older version turned the switch on after this one saved Automatic: its Desktop pointer wins.
        prefs().edit().putBoolean("checkbox_absolute_mouse_mode", true).commit();
        assertEquals(MouseModeChoice.DESKTOP, PreferenceConfiguration.readPreferences(app).mouseMode);
        // ... and off after Desktop pointer: Automatic, the default for a switch that is off.
        prefs().edit().putString(MouseModeChoice.PREF, "desktop").putBoolean("checkbox_absolute_mouse_mode", false).commit();
        assertEquals(MouseModeChoice.AUTOMATIC, PreferenceConfiguration.readPreferences(app).mouseMode);
    }

    /** Below Android 8 the Mouse mode row is hidden: the player can't pick a mode, so it stays Captured. */
    @Test
    @Config(sdk = 25)
    public void aDeviceWithoutPointerCaptureHidesTheRowAndStaysCaptured() {
        Application app = RuntimeEnvironment.getApplication();
        assertFalse(MouseModeChoice.offered(app));
        // What PreferenceReader asks (the stream configuration's own read is covered on the SHIELD below).
        assertEquals(MouseModeChoice.CAPTURED, MouseModeChoice.read(app, prefs()));
        assertEquals(MouseModeChoice.CAPTURED, MouseModeChoice.resolve(app, null, false));
        prefs().edit().putString(MouseModeChoice.PREF, "automatic").putBoolean("checkbox_absolute_mouse_mode", false).commit();
        assertEquals(MouseModeChoice.CAPTURED, MouseModeChoice.read(app, prefs()));
        assertEquals(MouseModeChoice.CAPTURED, MouseModeChoice.resolve(app, "automatic", false));
    }

    /** On the SHIELD's raw pointer path the row is hidden too; a normal device offers the choice and defaults to Automatic. */
    @Test
    public void theShieldHidesTheRowAndStaysCapturedWhereANormalDeviceIsAutomatic() {
        Application app = RuntimeEnvironment.getApplication();
        assertTrue(MouseModeChoice.offered(app));
        assertEquals(MouseModeChoice.AUTOMATIC, PreferenceConfiguration.readPreferences(app).mouseMode);

        org.robolectric.Shadows.shadowOf(app.getPackageManager()).setSystemFeature(MouseModeChoice.SHIELD_FEATURE, true);
        try {
            assertFalse(MouseModeChoice.offered(app));
            assertEquals(MouseModeChoice.CAPTURED, PreferenceConfiguration.readPreferences(app).mouseMode);
            prefs().edit().putString(MouseModeChoice.PREF, "automatic").commit();
            PreferenceConfiguration config = PreferenceConfiguration.readPreferences(app);
            assertEquals(MouseModeChoice.CAPTURED, config.mouseMode);
            assertFalse(config.absoluteMouseMode);
            assertEquals(MouseModeChoice.CAPTURED, MouseModeChoice.read(app, prefs()));
        } finally {
            org.robolectric.Shadows.shadowOf(app.getPackageManager()).setSystemFeature(MouseModeChoice.SHIELD_FEATURE, false);
        }
    }

    @Test
    public void mouseModeResolvesTheStoredValueOnlyWhileItAgreesWithTheSwitch() {
        assertEquals(MouseModeChoice.AUTOMATIC, MouseModeChoice.resolve(null, false));
        assertEquals(MouseModeChoice.DESKTOP, MouseModeChoice.resolve(null, true));
        assertEquals(MouseModeChoice.AUTOMATIC, MouseModeChoice.resolve("bogus", false));
        assertEquals(MouseModeChoice.CAPTURED, MouseModeChoice.resolve("captured", false));
        assertEquals(MouseModeChoice.AUTOMATIC, MouseModeChoice.resolve("automatic", false));
        assertEquals(MouseModeChoice.DESKTOP, MouseModeChoice.resolve("desktop", true));
        assertEquals(MouseModeChoice.DESKTOP, MouseModeChoice.resolve("captured", true));
        assertEquals(MouseModeChoice.DESKTOP, MouseModeChoice.resolve("automatic", true));
        assertEquals(MouseModeChoice.AUTOMATIC, MouseModeChoice.resolve("desktop", false));
        // The picker's names, in the order of the stored values.
        String[] names = RuntimeEnvironment.getApplication().getResources().getStringArray(R.array.mouse_mode_names);
        assertArrayEquals(new String[] {"Captured", "Desktop pointer", "Automatic"}, names);
        assertEquals("captured", MouseModeChoice.value(MouseModeChoice.CAPTURED));
        assertEquals("desktop", MouseModeChoice.value(MouseModeChoice.DESKTOP));
        assertEquals("automatic", MouseModeChoice.value(MouseModeChoice.AUTOMATIC));
        assertEquals(StreamSettings.MOUSE_MODE_KEY, MouseModeChoice.LEGACY_PREF);
    }

    @Test
    public void videoScalingKeepsTheOlderStretchSwitchAndAddsTheNewerModes() {
        Application app = RuntimeEnvironment.getApplication();
        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(app);
        assertEquals(com.limelight.ui.VideoScaling.FIT, config.videoScaling);
        assertFalse(config.stretchVideo);
        assertEquals(com.limelight.ui.VideoScaling.CENTER, config.videoAlignment);

        prefs().edit().putBoolean("checkbox_stretch_video", true).commit();
        config = PreferenceConfiguration.readPreferences(app);
        assertEquals(com.limelight.ui.VideoScaling.STRETCH, config.videoScaling);
        assertTrue(config.stretchVideo);

        for (int mode = com.limelight.ui.VideoScaling.FIT; mode <= com.limelight.ui.VideoScaling.NATIVE; mode++) {
            SharedPreferences.Editor editor = prefs().edit();
            com.limelight.ui.VideoScaling.save(editor, mode);
            editor.commit();
            config = PreferenceConfiguration.readPreferences(app);
            assertEquals(mode, config.videoScaling);
            boolean stretch = mode == com.limelight.ui.VideoScaling.STRETCH;
            assertEquals(stretch, prefs().getBoolean("checkbox_stretch_video", !stretch));
            assertEquals(stretch, config.stretchVideo);
        }

        SharedPreferences.Editor editor = prefs().edit();
        com.limelight.ui.VideoScaling.save(editor, com.limelight.ui.VideoScaling.FILL);
        editor.putBoolean("checkbox_stretch_video", true).commit();
        assertEquals(com.limelight.ui.VideoScaling.STRETCH, PreferenceConfiguration.readPreferences(app).videoScaling);

        prefs().edit().putString("video_alignment", "top").commit();
        assertEquals(com.limelight.ui.VideoScaling.TOP, PreferenceConfiguration.readPreferences(app).videoAlignment);
    }

    @Test
    public void sharperColoredTextMigratesPacked444AndUsesSingleSwitch() {
        Application app = RuntimeEnvironment.getApplication();
        Boolean[][] cases = {
                {null, null, false}, {false, null, false}, {null, false, false}, {false, false, false},
                {true, null, true}, {null, true, true}, {true, false, true}, {false, true, true}, {true, true, true},
        };
        for (Boolean[] c : cases) {
            SharedPreferences.Editor editor = prefs().edit().clear();
            if (c[0] != null) editor.putBoolean("checkbox_yuv444", c[0]);
            if (c[1] != null) editor.putBoolean("experimental_packed_444", c[1]);
            editor.commit();
            PreferenceConfiguration config = PreferenceConfiguration.readPreferences(app);
            String name = c[0] + "/" + c[1];
            assertEquals(name, c[2], config.enableYuv444);
            assertEquals(name, c[2], config.packed444);
            assertEquals(name, c[2], PreferenceConfiguration.sharpColor(prefs()));
            assertFalse(name + ": retired key removed", prefs().contains("experimental_packed_444"));
        }
        SharedPreferences.Editor editor = prefs().edit().clear();
        PreferenceConfiguration.saveSharpColor(editor, true);
        editor.commit();
        assertTrue(prefs().getBoolean("checkbox_yuv444", false));
        editor = prefs().edit();
        PreferenceConfiguration.saveSharpColor(editor, false);
        editor.commit();
        assertFalse(prefs().getBoolean("checkbox_yuv444", true));
        PreferenceConfiguration layered = PreferenceConfiguration.readPreferences(app);
        HostStreamProfile.deserialize("v2;yuv444=true").applyTo(layered);
        assertTrue(layered.enableYuv444 && layered.packed444);
        HostStreamProfile.deserialize("v2;yuv444=false").applyTo(layered);
        assertFalse(layered.enableYuv444 || layered.packed444);
    }

    @Test
    public void controllersReadTheOlderSwitchAsItStreamed() {
        Application app = RuntimeEnvironment.getApplication();
        assertEquals(ControllersChoice.PLAYER_EACH, ControllersChoice.read(prefs()));
        prefs().edit().putBoolean("checkbox_multi_controller", false).commit();
        assertEquals("an older off reads as One player", ControllersChoice.ONE_PLAYER, ControllersChoice.read(prefs()));
        assertTrue(PreferenceConfiguration.readPreferences(app).sendControllers);
        assertFalse(PreferenceConfiguration.readPreferences(app).multiController);

        SharedPreferences.Editor editor = prefs().edit();
        ControllersChoice.save(editor, ControllersChoice.OFF);
        editor.commit();
        assertEquals(ControllersChoice.OFF, ControllersChoice.read(prefs()));
        assertFalse(PreferenceConfiguration.readPreferences(app).sendControllers);
        assertFalse("Off keeps the player choice for when controllers come back",
                prefs().getBoolean("checkbox_multi_controller", true));

        editor = prefs().edit();
        ControllersChoice.save(editor, ControllersChoice.PLAYER_EACH);
        editor.commit();
        assertEquals(ControllersChoice.PLAYER_EACH, ControllersChoice.read(prefs()));
        assertTrue(PreferenceConfiguration.readPreferences(app).multiController);
        editor = prefs().edit();
        ControllersChoice.save(editor, ControllersChoice.ONE_PLAYER);
        editor.commit();
        assertEquals(ControllersChoice.ONE_PLAYER, ControllersChoice.read(prefs()));
    }

    @Test
    public void whenNightjarOpensReadsTheStoredPairAsOneChoice() {
        String[][] cases = {
                {null, null, StartScreenChoice.HOME}, {"pcs", "true", StartScreenChoice.HOME},
                {"pcs", "false", StartScreenChoice.PCS}, {null, "false", StartScreenChoice.PCS},
                {"last", "true", StartScreenChoice.LAST}, {"last", "false", StartScreenChoice.LAST},
                {"chosen", "true", StartScreenChoice.CHOSEN}, {"chosen", "false", StartScreenChoice.CHOSEN},
                {"a newer screen", "false", StartScreenChoice.PCS}, {"a newer screen", "true", StartScreenChoice.HOME},
        };
        for (String[] c : cases) {
            SharedPreferences.Editor editor = prefs().edit().clear();
            if (c[0] != null) editor.putString("list_open_on_start", c[0]);
            if (c[1] != null) editor.putBoolean("checkbox_console_home", Boolean.parseBoolean(c[1]));
            editor.commit();
            String name = c[0] + "/" + c[1];
            assertEquals(name, c[2], StartScreenChoice.read(prefs()));
            PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication());
            assertEquals(name, c[0], prefs().getString("list_open_on_start", null));
        }
        prefs().edit().clear().putBoolean("checkbox_console_home", true).commit();
        SharedPreferences.Editor editor = prefs().edit();
        StartScreenChoice.save(prefs(), editor, StartScreenChoice.LAST);
        editor.commit();
        assertEquals("last", prefs().getString("list_open_on_start", null));
        assertTrue("a game choice keeps Home as it was", prefs().getBoolean("checkbox_console_home", false));
        editor = prefs().edit();
        StartScreenChoice.save(prefs(), editor, StartScreenChoice.PCS);
        editor.commit();
        assertEquals("pcs", prefs().getString("list_open_on_start", null));
        assertFalse(prefs().getBoolean("checkbox_console_home", true));
        assertEquals(StartScreenChoice.PCS, StartScreenChoice.read(prefs()));
    }

    @Test
    public void resetAllPutsThePickerChoicesBack() {
        prefs().edit().putBoolean("checkbox_yuv444", true)
                .putBoolean("checkbox_send_controllers", false).putBoolean("checkbox_multi_controller", false)
                .putBoolean("checkbox_console_home", false).putString("list_open_on_start", "last").commit();
        StreamSettings.resetAllSettings(RuntimeEnvironment.getApplication());
        assertFalse(PreferenceConfiguration.sharpColor(prefs()));
        assertEquals(ControllersChoice.PLAYER_EACH, ControllersChoice.read(prefs()));
        assertEquals(StartScreenChoice.HOME, StartScreenChoice.read(prefs()));
    }

    @Test
    public void resetAllClearsEveryKeyThePickersWrite() throws Exception {
        prefs().edit().clear().commit();
        StreamSettings.resetAllSettings(RuntimeEnvironment.getApplication());
        Map<String, ?> untouched = new HashMap<>(prefs().getAll());
        prefs().edit().clear().commit();
        SharedPreferences.Editor editor = prefs().edit();
        for (int i = 0; i < 3; i++) {
            ControllersChoice.save(editor, i);
            LowerRefreshChoice.save(editor, i);
        }
        for (int i = 0; i < 4; i++) ThemeChoice.save(editor, i);
        for (int i = 0; i <= OverlayChoice.MODES.length; i++) OverlayChoice.save(editor, i);
        for (int i = 0; i < DisplayArrangementChoice.ARRANGEMENTS.length; i++) DisplayArrangementChoice.saveMain(editor, i);
        for (String screen : StartScreenChoice.SCREENS) StartScreenChoice.save(prefs(), editor, screen);
        for (SwitchPairChoice pair : SwitchPairChoice.values()) {
            for (int i = 0; i < 3; i++) pair.save(editor, i);
        }
        for (String choice : FramePacingChoice.VALUES) FramePacingChoice.save(editor, choice);
        for (int i = 0; i < 3; i++) MouseModeChoice.save(editor, i);
        PreferenceConfiguration.writeHevcLowLatencyMode(editor, PreferenceConfiguration.HEVC_LOW_LATENCY_OFF);
        editor.commit();
        Set<String> pickerOnly = new HashSet<>(prefs().getAll().keySet());
        pickerOnly.removeAll(keysInXml().keySet());
        assertTrue(pickerOnly.contains(PreferenceConfiguration.CONTENT_RATE_FRAME_RATE_PREF_STRING));
        assertTrue(pickerOnly.contains(MouseModeChoice.PREF));
        assertTrue(pickerOnly.contains(PreferenceConfiguration.DISABLE_HEVC_LOW_LATENCY_PREF_STRING));

        StreamSettings.resetAllSettings(RuntimeEnvironment.getApplication());

        for (String key : pickerOnly) {
            assertEquals("Reset all settings keeps " + key, untouched.get(key), prefs().getAll().get(key));
        }
        assertEquals(PreferenceConfiguration.DEFAULT_FRAME_PACING, FramePacingChoice.read(prefs()));
        assertEquals(PreferenceConfiguration.HEVC_LOW_LATENCY_AUTO,
                PreferenceConfiguration.readHevcLowLatencyMode(prefs()));
    }

    @Test
    public void resetAllClearsSimpleProfileVrrState() {
        prefs().edit()
                .putBoolean(SimpleProfile.VRR_OPT_IN, true)
                .putBoolean(SimpleProfile.VRR_LAST, true)
                .commit();
        StreamSettings.resetAllSettings(RuntimeEnvironment.getApplication());
        assertFalse(prefs().contains(SimpleProfile.VRR_OPT_IN));
        assertFalse(prefs().contains(SimpleProfile.VRR_LAST));
    }

    @Test
    public void autoBitrateAndMigrationsAvoidFullMapCopiesAndUiHelperSkipsFullPrefRead() {
        Application app = RuntimeEnvironment.getApplication();
        prefs().edit().putString(AutoBitrateChoice.SETTINGS_KEY, AutoBitrateChoice.SOONER).commit();
        int[] getAllCalls = {0};
        SharedPreferences noGetAll = new SharedPreferences() {
            @Override public Map<String, ?> getAll() {
                getAllCalls[0]++;
                return prefs().getAll();
            }
            @Override public String getString(String key, String defValue) { return prefs().getString(key, defValue); }
            @Override public Set<String> getStringSet(String key, Set<String> defValues) { return prefs().getStringSet(key, defValues); }
            @Override public int getInt(String key, int defValue) { return prefs().getInt(key, defValue); }
            @Override public long getLong(String key, long defValue) { return prefs().getLong(key, defValue); }
            @Override public float getFloat(String key, float defValue) { return prefs().getFloat(key, defValue); }
            @Override public boolean getBoolean(String key, boolean defValue) { return prefs().getBoolean(key, defValue); }
            @Override public boolean contains(String key) { return prefs().contains(key); }
            @Override public Editor edit() { return prefs().edit(); }
            @Override public void registerOnSharedPreferenceChangeListener(OnSharedPreferenceChangeListener l) {
                prefs().registerOnSharedPreferenceChangeListener(l);
            }
            @Override public void unregisterOnSharedPreferenceChangeListener(OnSharedPreferenceChangeListener l) {
                prefs().unregisterOnSharedPreferenceChangeListener(l);
            }
        };

        assertEquals(AutoBitrateChoice.SOONER, AutoBitrateChoice.read(noGetAll));
        PreferenceMigrations.retireOscStyle(app, noGetAll);
        PreferenceMigrations.migrateKeyNames(noGetAll);
        assertEquals("clean preference reads must not copy the full preference map", 0, getAllCalls[0]);

        prefs().edit().putBoolean("checkbox_gl_render", true).putString("list_languages", "de").commit();
        try (var controller = org.robolectric.Robolectric.buildActivity(com.limelight.ui.UiNavigationTest.Screen.class).create()) {
            com.limelight.utils.UiHelper.setLocale(controller.get());
            assertTrue("UiHelper.setLocale must read only list_languages without running full migrations",
                    prefs().contains("checkbox_gl_render"));
            assertEquals("de", controller.get().getResources().getConfiguration().locale.getLanguage());
        }
    }

    @Test
    public void retiredKeyWrittenAfterCleanReadIsStillCleanedOnNextRead() {
        Application app = RuntimeEnvironment.getApplication();
        PreferenceConfiguration.readPreferences(app);
        prefs().edit().putBoolean(SettingsCatalogGen.LEGACY_DISABLE_FRAME_DROP_PREF_STRING, true).commit();
        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(app);
        assertFalse(prefs().contains(SettingsCatalogGen.LEGACY_DISABLE_FRAME_DROP_PREF_STRING));
        assertEquals(PreferenceConfiguration.FRAME_PACING_BALANCED, config.framePacing);
    }

    @Test
    public void disableWarningsDefaultsOnAndUpgradingUsersMigrateOnce() {
        Application app = RuntimeEnvironment.getApplication();
        // New installs default to hiding unsolicited stream warnings/hints.
        assertTrue(new PreferenceConfiguration().disableWarnings);
        assertTrue(PreferenceConfiguration.readPreferences(app).disableWarnings);

        // Fresh install applying XML defaults also starts with checkbox_disable_warnings = true.
        prefs().edit().clear().commit();
        android.preference.PreferenceManager.setDefaultValues(app, R.xml.preferences, true);
        assertTrue(prefs().getBoolean("checkbox_disable_warnings", false));
        assertTrue(PreferenceConfiguration.readPreferences(app).disableWarnings);

        // Upgrading user who stored false from an older version is flipped to true once.
        prefs().edit().clear().putBoolean("checkbox_disable_warnings", false).commit();
        assertTrue(PreferenceConfiguration.readPreferences(app).disableWarnings);
        assertTrue(prefs().getBoolean("checkbox_disable_warnings", false));

        // Explicitly opting back into warnings after upgrade is preserved across future reads.
        prefs().edit().putBoolean("checkbox_disable_warnings", false).commit();
        assertFalse(PreferenceConfiguration.readPreferences(app).disableWarnings);
        assertFalse(PreferenceConfiguration.readPreferences(app).disableWarnings);
        assertFalse(PreferenceConfiguration.migrateDisableWarningsDefault(prefs()));
        assertFalse(prefs().getBoolean("checkbox_disable_warnings", true));
    }

    // 8.0.0 to 8.0.2 had it on, and a first start, a look at the settings or a reset stored every default.
    @Test
    public void keepWifiAwakeGoesOffOnceUnlessItWasChosenBeforeItWasTheDefault() {
        Application app = RuntimeEnvironment.getApplication();
        // A new install, before and after the defaults are stored.
        assertFalse(PreferenceConfiguration.readPreferences(app).wifiKeepAwake);
        prefs().edit().clear().commit();
        android.preference.PreferenceManager.setDefaultValues(app, R.xml.preferences, true);
        assertFalse(prefs().getBoolean("checkbox_wifi_keepawake", true));
        // The migration tells 8.0.x by this key: every install that stored its defaults has it.
        assertTrue(prefs().contains("list_work_shortcut_mode"));
        assertFalse(PreferenceConfiguration.readPreferences(app).wifiKeepAwake);

        // 8.0.2, never touched.
        prefs().edit().clear().putBoolean("checkbox_wifi_keepawake", true)
                .putString("list_work_shortcut_mode", "smart").commit();
        assertFalse(PreferenceConfiguration.readPreferences(app).wifiKeepAwake);
        assertFalse(prefs().getBoolean("checkbox_wifi_keepawake", true));
        // Turned on again it stays on.
        prefs().edit().putBoolean("checkbox_wifi_keepawake", true).commit();
        assertTrue(PreferenceConfiguration.readPreferences(app).wifiKeepAwake);
        assertTrue(PreferenceConfiguration.readPreferences(app).wifiKeepAwake);

        // 7.9.7 had it off and no Work shortcut routing: an "on" was chosen.
        prefs().edit().clear().putBoolean("checkbox_wifi_keepawake", true).commit();
        assertTrue(PreferenceConfiguration.readPreferences(app).wifiKeepAwake);
        prefs().edit().putString("list_work_shortcut_mode", "smart").commit();
        assertTrue(PreferenceConfiguration.readPreferences(app).wifiKeepAwake);

        // An install from before 7.9.6 has nothing stored and got it from 8.0.x only by its default.
        prefs().edit().clear().putString("list_fps", "60").commit();
        assertFalse(PreferenceConfiguration.readPreferences(app).wifiKeepAwake);
    }

    @Test
    public void aBackupFrom802BringsKeepWifiAwakeOnlyAsAChoice() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        com.limelight.backup.ClientBackupManager manager = new com.limelight.backup.ClientBackupManager(app);
        char[] password = "correct-horse-battery".toCharArray();
        // As 8.0.2 stored its defaults.
        prefs().edit().clear().putBoolean("checkbox_wifi_keepawake", true)
                .putString("list_work_shortcut_mode", "smart").commit();
        String of802 = manager.exportEncrypted(password, false);
        assertFalse(PreferenceConfiguration.readPreferences(app).wifiKeepAwake);
        prefs().edit().putBoolean("checkbox_wifi_keepawake", true).commit();
        String chosen = manager.exportEncrypted(password, false);

        manager.applyPreparedRestore(manager.prepareRestore(of802, password), false);
        assertFalse(PreferenceConfiguration.readPreferences(app).wifiKeepAwake);
        manager.applyPreparedRestore(manager.prepareRestore(chosen, password), false);
        assertTrue(PreferenceConfiguration.readPreferences(app).wifiKeepAwake);
    }
}
