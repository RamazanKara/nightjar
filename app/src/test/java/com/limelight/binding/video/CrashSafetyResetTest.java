package com.limelight.binding.video;

import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.content.SharedPreferences;
import android.os.Build;
import android.os.Looper;
import android.preference.PreferenceManager;

import com.limelight.PcViewLifecycleTest;
import com.limelight.console.ConsoleHomeActivity;
import com.limelight.console.GameDetailActivity;
import com.limelight.preferences.GlPreferences;
import com.limelight.preferences.FrameGenerationChoice;
import com.limelight.preferences.HdrFormatChoice;
import com.limelight.preferences.HostStreamProfile;
import com.limelight.preferences.HostStreamProfile;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowLooper;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

/**
 * Regression tests for AND-09: repeated decoder crash notifications from Console Home
 * and Game Detail, unclean stream-exit tombstone promotion across process restarts, and full
 * explicit reset coverage across modern video and low-latency settings.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class CrashSafetyResetTest {
    public static class TestHome extends ConsoleHomeActivity {
        @Override public boolean bindService(Intent intent, ServiceConnection connection, int flags) { return false; }
        @Override protected void checkForUpdates() {}
    }

    public static class TestDetail extends GameDetailActivity {
        @Override public boolean bindService(Intent intent, ServiceConnection connection, int flags) { return false; }
    }

    private Application app;
    private SharedPreferences tombstone;
    private SharedPreferences prefs;

    @Before
    public void setUp() {
        app = RuntimeEnvironment.getApplication();
        tombstone = app.getSharedPreferences("DecoderTombstone", 0);
        tombstone.edit().clear().commit();
        prefs = PreferenceManager.getDefaultSharedPreferences(app);
        prefs.edit().clear().commit();
        GlPreferences gl = GlPreferences.readPreferences(app);
        gl.savedFingerprint = Build.FINGERPRINT;
        gl.glRenderer = "Test renderer";
        gl.writePreferences();
        ShadowDialog.reset();
    }

    @After
    public void tearDown() {
        tombstone.edit().clear().commit();
        prefs.edit().clear().commit();
        ShadowDialog.reset();
    }

    @Test
    public void uncleanStreamExitPromotesOnlyAcrossProcessRestart() {
        CrashAccounting.markStreamActive(tombstone, "pc-crash", 1001);
        assertFalse("same PID (e.g. active PiP stream) must not be promoted as a crash",
                CrashAccounting.promoteUncleanStreamExit(tombstone, 1001));
        assertEquals(0, tombstone.getInt("CrashCount", 0));

        assertTrue("different PID after process death must promote into CrashCount",
                CrashAccounting.promoteUncleanStreamExit(tombstone, 2002));
        assertEquals(1, tombstone.getInt("CrashCount", 0));
        assertEquals("LastNotifiedCrashCount must stay behind so dialog shows",
                0, tombstone.getInt("LastNotifiedCrashCount", 0));
        assertEquals("pc-crash", tombstone.getString("CrashHostUuid", null));

        // Second check in the same relaunched process is a no-op.
        assertFalse(CrashAccounting.promoteUncleanStreamExit(tombstone, 2002));
        assertEquals(1, tombstone.getInt("CrashCount", 0));

        // Clean stop clears StreamActive so no false crash is recorded.
        CrashAccounting.markStreamActive(tombstone, "pc-crash", 2002);
        CrashAccounting.clearStreamActive(tombstone);
        assertFalse(CrashAccounting.promoteUncleanStreamExit(tombstone, 3003));
        assertEquals(1, tombstone.getInt("CrashCount", 0));
    }

    @Test
    public void resetStreamingSettingsClearsModernVideoAndLowLatencyOverrides() {
        prefs.edit()
                .putString("video_format", "forceav1")
                .putBoolean("resolution_follows_screen", true)
                .putBoolean("checkbox_vulkan_render", true)
                .putBoolean("checkbox_gpu_max_clocks", true)
                .putBoolean("checkbox_pyrowave_preacquire", true)
                .putString("upscaling_mode", "fsr1")
                .putInt("upscaling_sharpness", 90)
                .putBoolean("checkbox_frame_warp", true)
                .putBoolean("checkbox_motion_cover", true)
                .putString("list_frame_generation", "automatic")
                .putBoolean("checkbox_yuv444", true)
                .putBoolean("experimental_packed_444", true)
                .putString(HdrFormatChoice.PREF_KEY, HdrFormatChoice.HDR10.value)
                .putBoolean("checkbox_hdr_window_color_mode", true)
                .putBoolean("debug_hdr_hlg_only", true)
                .putBoolean("checkbox_texture_view", true)
                .putBoolean("checkbox_vrr", true)
                .putBoolean("checkbox_real_vrr", false)
                .putBoolean("checkbox_host_frame_times", true)
                .putBoolean("checkbox_arr_fixed_timing", true)
                .putString("frame_pacing", "smoothness")
                .putBoolean("checkbox_experimental_chipset_tuning", true)
                .putString("list_hevc_low_latency_mode", "1")
                .putBoolean("checkbox_disable_hevc_low_latency", true)
                .putBoolean("checkbox_covering_decoder_size", true)
                .putBoolean("checkbox_codec_low_latency", true)
                .putBoolean("checkbox_vendor_low_latency", true)
                .putBoolean("checkbox_codec_performance", true)
                .putBoolean("checkbox_phone_performance_hints", true)
                .putString("list_decoder_cpu_warmup", "strong")
                .putString(PreferenceConfiguration.CUSTOM_DECODER_FLAGS_PREF_STRING, "low-latency=0")
                .commit();
        tombstone.edit().putString("CrashHostUuid", "crash-host").commit();
        app.getSharedPreferences("HostStreamProfiles", Context.MODE_PRIVATE).edit()
                .putString("crash-host", "v2;codec=FORCE_AV1;vrr=true;upscaling=fsr1;sharpness=80")
                .commit();

        PreferenceConfiguration.resetStreamingSettings(app);

        PreferenceConfiguration after = PreferenceConfiguration.readPreferences(app);
        assertEquals(PreferenceConfiguration.FormatOption.AUTO, after.videoFormat);
        assertFalse(after.vulkanRender);
        assertFalse(prefs.contains("checkbox_gpu_max_clocks"));
        assertFalse(prefs.contains("checkbox_pyrowave_preacquire"));
        assertEquals(UpscalingPolicy.Mode.OFF, after.upscalingMode);
        assertFalse(after.frameWarp);
        assertFalse(after.motionCover);
        assertEquals(FrameGenerationChoice.OFF, after.frameGeneration);
        assertFalse(after.enableYuv444);
        assertFalse(after.packed444);
        assertEquals(HdrFormatChoice.AUTO, after.hdrFormat);
        assertFalse(after.hdrWindowColorMode);
        assertFalse(prefs.contains("checkbox_hdr_window_color_mode"));
        assertFalse(after.debugHdrHlgOnly);
        assertFalse(prefs.contains("checkbox_texture_view"));
        assertFalse(after.vrr);
        assertFalse(prefs.contains("checkbox_host_frame_times"));
        assertFalse(prefs.contains("checkbox_arr_fixed_timing"));
        assertFalse(prefs.contains("checkbox_experimental_chipset_tuning"));
        assertFalse(prefs.contains("list_hevc_low_latency_mode"));
        assertFalse(prefs.contains("checkbox_disable_hevc_low_latency"));
        assertEquals(PreferenceConfiguration.HEVC_LOW_LATENCY_AUTO, after.hevcLowLatency());
        assertFalse(prefs.contains("checkbox_covering_decoder_size"));
        assertFalse(prefs.contains("checkbox_codec_low_latency"));
        assertFalse(prefs.contains("checkbox_vendor_low_latency"));
        assertFalse(prefs.contains("checkbox_codec_performance"));
        assertFalse("phone performance hints must be disabled after crash reset", after.phonePerformanceHints);
        assertEquals("off", after.decoderCpuWarmup);
        assertFalse(prefs.contains("list_decoder_cpu_warmup"));
        assertEquals("", after.customDecoderFlags);
        assertFalse(prefs.contains(PreferenceConfiguration.CUSTOM_DECODER_FLAGS_PREF_STRING));
        assertNull("crashed host profile must be cleared",
                app.getSharedPreferences("HostStreamProfiles", Context.MODE_PRIVATE).getString("crash-host", null));
    }

    @Test
    public void consoleHomeAfterProcessDeathKeepsSavedSettingsAndShowsACrashNotice() {
        prefs.edit().putBoolean("checkbox_vulkan_render", true).putBoolean("checkbox_frame_warp", true).commit();
        SharedPreferences profiles = app.getSharedPreferences("HostStreamProfiles", Context.MODE_PRIVATE);
        HostStreamProfile explicit = new HostStreamProfile();
        explicit.bitrate = 40_000;
        explicit.codec = PreferenceConfiguration.FormatOption.FORCE_HEVC;
        explicit.save(app, "pc-home");
        String saved = profiles.getString("pc-home", null);
        assertNotNull(saved);
        // Two earlier crashes + one unclean native crash from a dead process = 3 strikes.
        tombstone.edit().putInt("CrashCount", 2).putInt("LastNotifiedCrashCount", 2).commit();
        CrashAccounting.markStreamActive(tombstone, "pc-home", android.os.Process.myPid() + 77);

        ActivityController<TestHome> controller = Robolectric.buildActivity(TestHome.class).create().start().resume();
        try {
            ShadowLooper.idleMainLooper();
            assertNotNull("ConsoleHomeActivity must show decoder crash notice on 3rd crash",
                    ShadowDialog.getLatestDialog());
            assertTrue(prefs.getBoolean("checkbox_vulkan_render", false));
            assertTrue(prefs.getBoolean("checkbox_frame_warp", false));
            assertEquals(saved, profiles.getString("pc-home", null));
            assertEquals(3, tombstone.getInt("CrashCount", 0));
        } finally {
            profiles.edit().remove("pc-home").commit();
            controller.pause().stop().destroy();
            shadowOf(Looper.getMainLooper()).idle();
        }
    }

    @Test
    public void gameDetailAfterThreeGiveUpsKeepsSavedSettingsAndShowsACrashNotice() {
        prefs.edit().putBoolean("checkbox_vulkan_render", true).putString("upscaling_mode", "sgsr1").commit();
        CrashAccounting.recordGiveUp(tombstone, "pc-detail");
        CrashAccounting.recordGiveUp(tombstone, "pc-detail");
        CrashAccounting.recordGiveUp(tombstone, "pc-detail");

        Intent intent = new Intent(app, TestDetail.class)
                .putExtra(GameDetailActivity.EXTRA_HOST_UUID, "pc-detail")
                .putExtra(GameDetailActivity.EXTRA_APP_ID, 1)
                .putExtra(GameDetailActivity.EXTRA_TITLE, "Game")
                .putExtra(GameDetailActivity.EXTRA_HOST_NAME, "PC");
        ActivityController<TestDetail> controller = Robolectric.buildActivity(TestDetail.class, intent).create().start().resume();
        try {
            ShadowLooper.idleMainLooper();
            assertNotNull("GameDetailActivity must show decoder crash notice on 3rd strike",
                    ShadowDialog.getLatestDialog());
            assertTrue(prefs.getBoolean("checkbox_vulkan_render", false));
            assertEquals("sgsr1", prefs.getString("upscaling_mode", null));
        } finally {
            controller.pause().stop().destroy();
            shadowOf(Looper.getMainLooper()).idle();
        }
    }
}
