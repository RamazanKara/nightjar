package com.limelight.preferences;

import android.app.Application;
import android.content.SharedPreferences;
import android.preference.Preference;
import android.preference.PreferenceManager;

import com.limelight.binding.audio.AudioPassthrough;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;

import static org.junit.Assert.*;

/** A setting that works only in some setups says why where it does nothing (client/AGENTS.md). */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class UnusedSettingTagsTest {
    private SharedPreferences prefs;

    @Before
    public void clear() {
        prefs = PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication());
        // Most of these settings belong to Low latency.
        prefs.edit().clear().putString("frame_pacing", "latency").commit();
    }

    private String reason(String key) {
        return SettingRules.unusedReason(RuntimeEnvironment.getApplication(), key, prefs);
    }

    @Test @Config(sdk = 30)
    public void directToScreenNeedsAndroid12() {
        prefs.edit().putString("video_format", "forcepyrowave").commit();
        assertEquals("Needs Android 12 or later.", reason(PreferenceConfiguration.DIRECT_TO_SCREEN_PREF_STRING));
    }

    @Test @Config(sdk = 34)
    public void directToScreenIsUsedOnlyWhereTheLayerIs() {
        String key = PreferenceConfiguration.DIRECT_TO_SCREEN_PREF_STRING;
        for (String[] pacing : new String[][] {{"ultra", null}, {"balanced", null}, {"latency", "Not used with Low latency"},
                {"cap-fps", "Not used with Balanced with a frame rate limit"},
                {"smoothness", "Not used with Smoothest video (more delay)"}}) {
            prefs.edit().clear().putString("video_format", "forcepyrowave").putString("frame_pacing", pacing[0]).commit();
            assertEquals(pacing[0], pacing[1], reason(key));
        }
        prefs.edit().putString("frame_pacing", "balanced")
                .putString(PreferenceConfiguration.FRAME_GENERATION_PREF_STRING, "automatic").commit();
        assertEquals("Not used with Frame generation on this device", reason(key));
        // Ultra low latency has no predicted pictures
        prefs.edit().putString("frame_pacing", "ultra").commit();
        assertNull(reason(key));
        // Unlocked above the screen's refresh Balanced goes by the PC's frame times, Ultra low latency still as they come
        prefs.edit().putBoolean("checkbox_unlock_fps", true).putString("list_fps", "500").commit();
        assertNull(reason(key));
        prefs.edit().putString("frame_pacing", "balanced").remove(PreferenceConfiguration.FRAME_GENERATION_PREF_STRING).commit();
        assertEquals("Not used with Show all frame rates", reason(key));
        prefs.edit().putBoolean("checkbox_unlock_fps", false).putString("frame_pacing", "ultra").commit();
        prefs.edit().putBoolean(PreferenceConfiguration.FRAME_WARP_PREF_STRING, true).commit();
        assertEquals("Not used with Frame Warp", reason(key));
    }

    @Test @Config(sdk = 34)
    public void directToScreenNamesTheSettingThatPreventsIt() {
        com.limelight.binding.video.DisplayFrameRatePolicy.vrrOfferedOverride = true;
        try {
            String key = PreferenceConfiguration.DIRECT_TO_SCREEN_PREF_STRING;
            assertEquals("Not used without PyroWave", reason(key));
            prefs.edit().putString("video_format", "forcepyrowave").putString("frame_pacing", "ultra").commit();
            assertNull(reason(key));
            prefs.edit().putBoolean(PreferenceConfiguration.VRR_PREF_STRING, true).commit();
            assertEquals("Not used with Variable refresh rate", reason(key));
            prefs.edit().putString(key, "off").commit();
            assertNull("off", reason(key));
            prefs.edit().clear().putString("frame_pacing", "latency").putString(key, "fastest").commit();
            assertEquals("Not used without Render through Vulkan", reason(key));
            prefs.edit().putBoolean(PreferenceConfiguration.VULKAN_RENDER_PREF_STRING, true).commit();
            assertNull(reason(key));
            prefs.edit().putString("frame_pacing", "balanced").commit();
            assertEquals("Not used without Low latency", reason(key));
            prefs.edit().putBoolean(PreferenceConfiguration.VRR_PREF_STRING, true).commit();
            assertEquals("Not used with Variable refresh rate", reason(key));
            prefs.edit().putString("video_format", "forcepyrowave")
                    .putBoolean(PreferenceConfiguration.VULKAN_RENDER_PREF_STRING, false).commit();
            assertEquals("Not used with Variable refresh rate", reason(key));
            prefs.edit().putBoolean(PreferenceConfiguration.VRR_PREF_STRING, false).commit();
            assertNull("Balanced PyroWave falls back to the direct layer", reason(key));
            prefs.edit().putBoolean(PreferenceConfiguration.FRAME_WARP_PREF_STRING, true).commit();
            assertEquals("Not used with Frame Warp", reason(key));
            prefs.edit().putBoolean(PreferenceConfiguration.FRAME_WARP_PREF_STRING, false).commit();
            for (String latency : new String[] {"latency", "ultra"}) {
                prefs.edit().putString("frame_pacing", latency).commit();
                assertNull(latency, reason(key));
            }
        } finally {
            com.limelight.binding.video.DisplayFrameRatePolicy.vrrOfferedOverride = null;
        }
    }

    @Test @Config(sdk = 30)
    public void frameGenerationNamesTheLowestDelayPacingItRestsWith() {
        String key = PreferenceConfiguration.FRAME_GENERATION_PREF_STRING;
        assertNull("off", reason(key));
        prefs.edit().putString(key, "automatic").commit();
        assertEquals("Not used with Low latency", reason(key));
        prefs.edit().putString("frame_pacing", "ultra").commit();
        assertEquals("Not used with Ultra low latency", reason(key));
        SharedPreferences.Editor editor = prefs.edit();
        FrameGenerationChoice.savePacing(editor);
        editor.commit();
        assertNull(reason(key));
        com.limelight.binding.video.DisplayFrameRatePolicy.vrrOfferedOverride = true;
        try {
            prefs.edit().putBoolean(PreferenceConfiguration.VRR_PREF_STRING, true).commit();
            assertEquals("Not used with Variable refresh rate", reason(key));
            prefs.edit().putString("video_format", "forcepyrowave").commit();
            assertNull("PyroWave paces the frames itself", reason(key));
        } finally {
            com.limelight.binding.video.DisplayFrameRatePolicy.vrrOfferedOverride = null;
        }
    }

    @Test
    public void thermalProtectionNamesTheTwoItActsThrough() {
        assertEquals("Not used without Bitrate › Adjust sooner or Adaptive quality",
                reason(PreferenceConfiguration.THERMAL_PROTECTION_PREF_STRING));
        String help = RuntimeEnvironment.getApplication().getString(com.limelight.R.string.dialog_thermal_protection);
        assertFalse(help, help.contains("Aggressive"));
        assertTrue(help, help.contains("frame rate"));
        // Adjust sooner acts on heat. A fixed bitrate leaves only Adaptive quality to respond.
        prefs.edit().putString(AutoBitrateChoice.SETTINGS_KEY, AutoBitrateChoice.SOONER).commit();
        assertNull(reason(PreferenceConfiguration.THERMAL_PROTECTION_PREF_STRING));
        prefs.edit().putString(AutoBitrateChoice.SETTINGS_KEY, AutoBitrateChoice.KEEP).commit();
        assertNotNull(reason(PreferenceConfiguration.THERMAL_PROTECTION_PREF_STRING));
        prefs.edit().clear().putString("adaptive_quality_mode", "motion").commit();
        assertNull(reason(PreferenceConfiguration.THERMAL_PROTECTION_PREF_STRING));
    }

    @Test
    public void rowsThatAnotherSwitchOverrulesNameIt() {
        prefs.edit().putString("adaptive_quality_mode", "motion").commit();
        assertNull(reason("adaptive_quality_mode"));
        prefs.edit().putString("video_format", "forcepyrowave").commit();
        assertEquals("Not used with PyroWave", reason("adaptive_quality_mode"));
        prefs.edit().putString("adaptive_quality_mode", "off").commit();
        assertNull("Off needs no reason", reason("adaptive_quality_mode"));

        assertNull(reason("checkbox_onscreen_own_player"));
        prefs.edit().putBoolean("checkbox_only_show_L3R3", true).commit();
        assertTrue(reason("checkbox_onscreen_own_player").startsWith("Not used with "));

        assertNull(reason("list_audio_passthrough_format"));
        assertNull(reason("checkbox_mute_on_focus_loss"));
        prefs.edit().putBoolean("checkbox_mute_audio", true).commit();
        assertNull("Off passthrough needs no mute tag", reason("list_audio_passthrough_format"));
        assertTrue(reason("checkbox_mute_on_focus_loss").startsWith("Not used with "));
        prefs.edit().putString("list_audio_passthrough_format", "auto").commit();
        assertTrue(reason("list_audio_passthrough_format").startsWith("Not used with "));
    }

    @Test
    public void onlyMuteRulesOutTheSoundBufferBeforeTheStreamStarts() {
        String key = PreferenceConfiguration.SOUND_BUFFER_PREF_STRING;
        assertNull(reason(key));
        prefs.edit().putBoolean(PreferenceConfiguration.MUTE_AUDIO_PREF_STRING, true).commit();
        assertEquals("Not used with Mute audio", reason(key));
        prefs.edit().putBoolean(PreferenceConfiguration.MUTE_AUDIO_PREF_STRING, false)
                .putString(PreferenceConfiguration.AUDIO_PASSTHROUGH_FORMAT_PREF_STRING, "ac3").commit();
        // Even a Dolby output cannot pass through an explicit AC3 request with 7.1 speakers.
        prefs.edit().putString(PreferenceConfiguration.AUDIO_CONFIG_PREF_STRING, "71")
                .putString(key, "120").commit();
        int ac3 = AudioPassthrough.selectedCodec("ac3");
        assertEquals(0, AudioPassthrough.requestedCodecs(ac3, ac3, 8));
        assertNull(reason(key));
        // Stereo can fall back to decoded sound too, depending on the output and the PC.
        prefs.edit().putString(PreferenceConfiguration.AUDIO_CONFIG_PREF_STRING, "2").commit();
        assertEquals(0, AudioPassthrough.requestedCodecs(0, ac3, 2));
        assertNull(reason(key));
        prefs.edit().putString(PreferenceConfiguration.AUDIO_PASSTHROUGH_FORMAT_PREF_STRING, "auto").commit();
        assertNull(reason(key));
    }

    /**
     * The default screen's mode now at {@code hz}, and its other modes at {@code others}, all of its size:
     * fractional V-Sync's row names the refresh of the mode the stream switches to (DisplayModeChoice).
     */
    private static void screenAt(float hz, float... others) {
        android.view.Display display = PreferenceConfiguration.defaultDisplay(RuntimeEnvironment.getApplication());
        org.robolectric.Shadows.shadowOf(display).setRefreshRate(hz);
        android.view.Display.Mode now = display.getMode();
        android.view.Display.Mode[] modes = new android.view.Display.Mode[others.length + 1];
        modes[0] = mode(now.getModeId(), now.getPhysicalWidth(), now.getPhysicalHeight(), hz);
        for (int i = 0; i < others.length; i++) {
            modes[i + 1] = mode(now.getModeId() + 100 + i, now.getPhysicalWidth(), now.getPhysicalHeight(), others[i]);
        }
        org.robolectric.shadows.ShadowDisplayManager.setSupportedModes(android.view.Display.DEFAULT_DISPLAY, modes);
    }

    /** Display.Mode's constructor is hidden from apps. */
    private static android.view.Display.Mode mode(int id, int width, int height, float hz) {
        try {
            java.lang.reflect.Constructor<android.view.Display.Mode> make = android.view.Display.Mode.class
                    .getDeclaredConstructor(int.class, int.class, int.class, float.class);
            make.setAccessible(true);
            return make.newInstance(id, width, height, hz);
        } catch (ReflectiveOperationException e) {
            throw new AssertionError(e);
        }
    }

    @Test
    public void fractionalVsyncNamesWhatShowsFramesWithoutIt() {
        String key = SettingRules.FRACTIONAL_VSYNC;
        screenAt(120f);
        assertNull("Low latency", reason(key));
        // Balanced shows a stream at a half to a quarter of the refresh from the vsync callback, at that
        // cadence already, and sends no phase report there.
        prefs.edit().putString("frame_pacing", "balanced").commit();
        assertTrue(reason(key).startsWith("Not used with Balanced"));
        prefs.edit().putString("frame_pacing", "ultra").commit();
        assertEquals("Not used with Ultra low latency", reason(key));
        prefs.edit().putString("frame_pacing", "smoothness").commit();
        assertEquals("Not used with Smoothest video", reason(key));
        prefs.edit().putString("frame_pacing", "cap-fps").commit();
        assertEquals("Not used with Balanced with a frame rate limit", reason(key));
        prefs.edit().clear().putString("frame_pacing", "latency")
                .putBoolean(PreferenceConfiguration.VRR_PREF_STRING, true).commit();
        if (SettingRules.vrrOn(RuntimeEnvironment.getApplication(), prefs)) {
            assertEquals("Not used with Variable refresh rate", reason(key));
        } else {
            assertNull("VRR not offered here: the pacing decides", reason(key));
        }
    }

    @Test
    public void fractionalVsyncNamesTheScreensRefreshWhenItIsNoMultiple() {
        String key = SettingRules.FRACTIONAL_VSYNC;
        prefs.edit().putString(PreferenceConfiguration.FPS_PREF_STRING, "60").commit();
        screenAt(60f);
        assertEquals("the stream's own rate", "Not used at this screen’s 60 Hz: that isn’t 2 to 4 times the frame rate", reason(key));
        screenAt(59.94f);
        assertEquals("its broadcast rate", "Not used at this screen’s 60 Hz: that isn’t 2 to 4 times the frame rate", reason(key));
        screenAt(144f);
        assertEquals("Not used at this screen’s 144 Hz: that isn’t 2 to 4 times the frame rate", reason(key));
        screenAt(119.88f);
        assertNull("within the rate tolerance of twice 60", reason(key));
        prefs.edit().putString(PreferenceConfiguration.FPS_PREF_STRING, "30").commit();
        assertNull("four times", reason(key));
        prefs.edit().putString(PreferenceConfiguration.FPS_PREF_STRING, "24").commit();
        assertNotNull("five times is past the hold's 4", reason(key));
    }

    /** The stream takes its own mode: the highest refresh that is a whole multiple of the frame rate. */
    @Test
    public void fractionalVsyncNamesTheRefreshTheStreamSwitchesTo() {
        String key = SettingRules.FRACTIONAL_VSYNC;
        prefs.edit().putString(PreferenceConfiguration.FPS_PREF_STRING, "60").commit();
        screenAt(144f, 120f, 60f);
        assertNull("144 Hz now, but the stream holds at 120 Hz", reason(key));
        screenAt(90f, 60f);
        assertEquals("60 Hz, the only multiple, even below the 90 Hz now",
                "Not used at the 60 Hz streams switch this screen to: that isn’t 2 to 4 times the frame rate", reason(key));
        screenAt(144f, 100f);
        assertEquals("no multiple: the stream keeps the highest", "Not used at this screen’s 144 Hz: that isn’t 2 to 4 times the frame rate", reason(key));
        screenAt(60f, 120f);
        assertNull("60 Hz now, but the stream raises it to 120 Hz", reason(key));
        // With "Reduce refresh rate" the stream asks Android for the frame rate, and Android picks the refresh.
        prefs.edit().putBoolean(PreferenceConfiguration.REDUCE_REFRESH_RATE_PREF_STRING, true).commit();
        assertNull(reason(key));
        prefs.edit().putBoolean(PreferenceConfiguration.REDUCE_REFRESH_RATE_PREF_STRING, false)
                .putString(PreferenceConfiguration.FPS_PREF_STRING, "120").commit();
        screenAt(60f);
        assertNull("no mode reaches 120 fps: the stream asks Android for it", reason(key));
    }

    @Test
    @Config(sdk = 29)
    public void fractionalVsyncNamesTheRendererThatKeepsNoTurn() {
        String key = SettingRules.FRACTIONAL_VSYNC;
        screenAt(120f);
        assertNull(reason(key));
        prefs.edit().putBoolean(PreferenceConfiguration.FRAME_WARP_PREF_STRING, true).commit();
        assertEquals("Not used with Frame Warp", reason(key));
        prefs.edit().putBoolean(PreferenceConfiguration.VULKAN_RENDER_PREF_STRING, true).commit();
        assertTrue(reason(key).startsWith("Not used with "));
        assertNotEquals("Not used with Frame Warp", reason(key));
    }

    @Test
    @Config(sdk = 29)
    public void phaseLockSaysWhyWhereUnusedAndDisablingItMarksFractionalVsync() {
        String key = SettingRules.PHASE_LOCK;
        screenAt(120f);
        assertNull(reason(key));
        prefs.edit().putString("upscaling_mode", "fsr1").commit();
        assertTrue(reason(key).startsWith("Not used with "));
        prefs.edit().putString("upscaling_mode", "off")
                .putString("video_format", "forcepyrowave").commit();
        assertEquals("Not used with PyroWave", reason(key));
        prefs.edit().putString("video_format", "auto")
                .putBoolean(PreferenceConfiguration.FRAME_WARP_PREF_STRING, true).commit();
        assertEquals("Not used with Frame Warp", reason(key));
        prefs.edit().putBoolean(PreferenceConfiguration.FRAME_WARP_PREF_STRING, false)
                .putBoolean(PreferenceConfiguration.VULKAN_RENDER_PREF_STRING, true).commit();
        assertTrue(reason(key).startsWith("Not used with "));
        prefs.edit().putBoolean(PreferenceConfiguration.VULKAN_RENDER_PREF_STRING, false)
                .putBoolean(PreferenceConfiguration.VRR_PREF_STRING, true).commit();
        if (SettingRules.vrrOn(RuntimeEnvironment.getApplication(), prefs)) {
            assertEquals("Not used with Variable refresh rate", reason(key));
        }
        prefs.edit().clear().putString("frame_pacing", "latency").putBoolean(SettingRules.PHASE_LOCK, false).commit();
        assertEquals("Not used without Display phase lock", reason(SettingRules.FRACTIONAL_VSYNC));
    }

    @Test
    @Config(sdk = 29)
    public void upscalingIsUnusedWithFrameWarpAsWellAsVulkan() {
        assertTrue(SettingRules.upscalingApplies(RuntimeEnvironment.getApplication(), prefs));
        prefs.edit().putBoolean(PreferenceConfiguration.FRAME_WARP_PREF_STRING, true).commit();
        assertFalse(SettingRules.upscalingApplies(RuntimeEnvironment.getApplication(), prefs));
    }

    @Test
    @Config(sdk = 34)
    public void anUpscalerSaysThatFrameGenerationTakesItsPlace() {
        android.content.Context context = RuntimeEnvironment.getApplication();
        prefs.edit().putString(PreferenceConfiguration.UPSCALING_PREF_STRING, "fsr1").putString("frame_pacing", "balanced")
                .putString(PreferenceConfiguration.FRAME_GENERATION_PREF_STRING, "automatic").commit();
        assertFalse(SettingRules.upscalingApplies(context, prefs));
        assertTrue("the chosen one stays and says why", SettingRules.upscalingShown(context, prefs));
        assertEquals("Not used with Frame generation on this device", reason(SettingRules.FRACTIONAL_VSYNC));
        // Where nothing is generated the video keeps its own path.
        prefs.edit().putString("frame_pacing", "latency").commit();
        assertTrue(SettingRules.upscalingApplies(context, prefs));
        prefs.edit().putString("frame_pacing", "balanced").putString("video_format", "forcepyrowave").commit();
        assertTrue("PyroWave has a renderer of its own", SettingRules.upscalingApplies(context, prefs));
    }

    @Test
    public void changedFractionalVsyncRowStaysAndSaysWhy() {
        prefs.edit().putInt(PreferenceConfiguration.PREFS_VERSION_PREF_STRING, PreferenceConfiguration.PROFILE_NATIVE_VERSION)
                .putString("frame_pacing", "smoothness").putBoolean(SettingRules.FRACTIONAL_VSYNC, false).commit();
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            Preference row = SettingsStructureTest.open(screen, "display").findPreference(SettingRules.FRACTIONAL_VSYNC);
            assertNotNull("shown, not hidden (a hidden row is detached)", row);
            assertEquals("Not used with Smoothest video", String.valueOf(row.getSummary()));
        }
    }

    @Test
    public void theRowShowsItsReason() {
        prefs.edit().putString("adaptive_quality_mode", "motion").putString("video_format", "forcepyrowave").commit();
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            Preference row = SettingsStructureTest.open(screen, "video").findPreference("adaptive_quality_mode");
            assertTrue(String.valueOf(row.getSummary()), String.valueOf(row.getSummary()).endsWith("Not used with PyroWave"));
        }
    }

    @Test
    @Config(sdk = 29)
    public void lowLatencyReleaseModeReportsEligibilityAndUpdatesFractionalVsyncAndPhaseLock() {
        com.limelight.binding.video.DisplayFrameRatePolicy.vrrOfferedOverride = true;
        try {
            String key = SettingRules.LOW_LATENCY_RELEASE_MODE;
            screenAt(120f);
            prefs.edit().putString(PreferenceConfiguration.FPS_PREF_STRING, "60").commit();

            // Standard is always valid.
            assertNull(reason(key));

            // Follow PC frame timing is active on Low latency direct output, supersedes
            // Fractional V-Sync, and keeps Display phase lock active.
            prefs.edit().putString(key, "host_timing").commit();
            assertNull(reason(key));
            assertEquals("Not used with Follow PC frame timing", reason(SettingRules.FRACTIONAL_VSYNC));
            assertNull("Follow PC frame timing keeps Display phase lock active", reason(SettingRules.PHASE_LOCK));

            // Fast V-Sync needs matching stream & display rate (60 vs 120 Hz -> mismatch), so it
            // reports its reason inline and does not mark Fractional V-Sync / Phase Lock unused.
            prefs.edit().putString(key, "fast_vsync").commit();
            assertEquals("Needs matching stream and display rate", reason(key));
            assertNull(reason(SettingRules.FRACTIONAL_VSYNC));
            assertNull(reason(SettingRules.PHASE_LOCK));

            // A 60 Hz screen switches to 120 Hz for this stream. Android decides the rate
            // itself with Reduce refresh rate, so Settings cannot promise a mismatch then.
            screenAt(60f, 120f);
            assertEquals("Needs matching stream and display rate", reason(key));
            prefs.edit().putBoolean(PreferenceConfiguration.REDUCE_REFRESH_RATE_PREF_STRING, true).commit();
            assertNull(reason(key));
            prefs.edit().putBoolean(PreferenceConfiguration.REDUCE_REFRESH_RATE_PREF_STRING, false).commit();

            // At 1:1 (60 fps on 60 Hz), Fast V-Sync is active and disables Phase Lock.
            screenAt(60f);
            assertNull(reason(key));
            assertEquals("Not used with Fast V-Sync", reason(SettingRules.PHASE_LOCK));

            // Immediate is active on direct Low latency and disables Phase Lock + Fractional V-Sync.
            screenAt(120f);
            prefs.edit().putString(key, "immediate").commit();
            assertNull(reason(key));
            assertEquals("Not used with Immediate", reason(SettingRules.FRACTIONAL_VSYNC));
            assertEquals("Not used with Immediate", reason(SettingRules.PHASE_LOCK));

            // Unlocked FPS above reported display refresh forces HostFrameClock, bypassing Immediate/Fast V-Sync.
            screenAt(60f);
            prefs.edit()
                    .putBoolean(PreferenceConfiguration.UNLOCK_FPS_STRING, true)
                    .putString(PreferenceConfiguration.FPS_PREF_STRING, "120")
                    .commit();
            assertEquals("Not used with Show all frame rates", reason(key));
            prefs.edit().putString(key, "fast_vsync").commit();
            assertEquals("Not used with Show all frame rates", reason(key));
            prefs.edit().putString(key, "host_timing").commit();
            assertNull("Follow PC frame timing stays active with unlocked FPS", reason(key));
            prefs.edit()
                    .putBoolean(PreferenceConfiguration.UNLOCK_FPS_STRING, false)
                    .putString(PreferenceConfiguration.FPS_PREF_STRING, "60")
                    .putString(key, "immediate")
                    .commit();
            screenAt(120f);

            // Ultra low latency makes no frame wait, so it leaves out the methods that do.
            prefs.edit().putString("frame_pacing", "ultra").commit();
            assertNull(reason(key));
            for (String waits : new String[] {"host_timing", "fast_vsync"}) {
                prefs.edit().putString(key, waits).commit();
                assertEquals("Not used with Ultra low latency", reason(key));
                assertNull("the phase lock goes on", reason(SettingRules.PHASE_LOCK));
            }
            prefs.edit().putString(key, "immediate").commit();

            // Ineligible modes report the exact blocking setting while keeping the saved selection.
            prefs.edit().putString("frame_pacing", "balanced").commit();
            assertEquals("Not used without Low latency", reason(key));
            prefs.edit().putString("frame_pacing", "latency")
                    .putString("upscaling_mode", "fsr1").commit();
            assertTrue(reason(key).startsWith("Not used with "));
            prefs.edit().putString("upscaling_mode", "off")
                    .putString("video_format", "forcepyrowave").commit();
            assertEquals("Not used with PyroWave", reason(key));
            prefs.edit().putString("video_format", "auto")
                    .putBoolean(PreferenceConfiguration.VULKAN_RENDER_PREF_STRING, true).commit();
            assertEquals("Not used with Render through Vulkan", reason(key));
            prefs.edit().putBoolean(PreferenceConfiguration.VULKAN_RENDER_PREF_STRING, false)
                    .putBoolean(PreferenceConfiguration.VRR_PREF_STRING, true).commit();
            assertEquals("Not used with Variable refresh rate", reason(key));
        } finally {
            com.limelight.binding.video.DisplayFrameRatePolicy.vrrOfferedOverride = null;
        }
    }

    @Test
    public void legacyImmediateAndFastVsyncBooleansMigrateIntoReleaseModeEnum() {
        // Both enabled -> Immediate wins (preserving prior precedence), legacy keys retired.
        prefs.edit()
                .putBoolean("checkbox_immediate_release", true)
                .putBoolean("checkbox_fast_vsync", true)
                .commit();
        PreferenceConfiguration both = PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication());
        assertEquals(PreferenceConfiguration.LOW_LATENCY_RELEASE_IMMEDIATE, both.lowLatencyReleaseMode);
        assertEquals("immediate", prefs.getString(SettingRules.LOW_LATENCY_RELEASE_MODE, null));
        assertFalse(prefs.contains("checkbox_immediate_release"));
        assertFalse(prefs.contains("checkbox_fast_vsync"));

        // Only Fast V-Sync enabled -> fast_vsync.
        prefs.edit().clear().putBoolean("checkbox_fast_vsync", true).commit();
        PreferenceConfiguration fast = PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication());
        assertEquals(PreferenceConfiguration.LOW_LATENCY_RELEASE_FAST_VSYNC, fast.lowLatencyReleaseMode);
        assertEquals("fast_vsync", prefs.getString(SettingRules.LOW_LATENCY_RELEASE_MODE, null));
        assertFalse(prefs.contains("checkbox_fast_vsync"));

        // Explicit new enum value is never overwritten by a leftover legacy boolean.
        prefs.edit().clear()
                .putString(SettingRules.LOW_LATENCY_RELEASE_MODE, "host_timing")
                .putBoolean("checkbox_immediate_release", true)
                .commit();
        PreferenceConfiguration explicit = PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication());
        assertEquals(PreferenceConfiguration.LOW_LATENCY_RELEASE_HOST_TIMING, explicit.lowLatencyReleaseMode);
        assertFalse(prefs.contains("checkbox_immediate_release"));
    }
}
