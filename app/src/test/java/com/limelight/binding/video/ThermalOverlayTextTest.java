package com.limelight.binding.video;

import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.content.ContextWrapper;
import android.content.BroadcastReceiver;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.res.Resources;
import android.os.BatteryManager;
import android.os.Handler;
import android.os.Looper;
import android.os.PowerManager;

import com.limelight.R;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowSystemClock;
import org.robolectric.util.ReflectionHelpers;

import java.time.Duration;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

/** The overlay says what heat does to the stream only when it does something, in every language. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.binding.video.PyroWaveDecoderRenderer"})
public class ThermalOverlayTextTest {
    private ActivityController<Activity> activity;

    @Before
    public void setUp() {
        ReflectionHelpers.setStaticField(MediaCodecHelper.class, "initialized", true);
        activity = Robolectric.buildActivity(Activity.class).create();
    }

    @After
    public void tearDown() {
        activity.close();
    }

    @Test
    public void eachLevelHasItsOwnWords() {
        assertEquals(R.string.perf_overlay_thermal_hot, MediaCodecDecoderRenderer.thermalState(ThermalMonitor.HOT, false, false));
        assertEquals(R.string.perf_overlay_thermal_hot, MediaCodecDecoderRenderer.thermalState(ThermalMonitor.HOT, true, false));
        assertEquals(R.string.perf_overlay_thermal_hot_easing, MediaCodecDecoderRenderer.thermalState(ThermalMonitor.HOT, false, true));
        assertEquals(R.string.perf_overlay_thermal_warm, MediaCodecDecoderRenderer.thermalState(ThermalMonitor.WARM, false, false));
        assertEquals(R.string.perf_overlay_thermal_warm, MediaCodecDecoderRenderer.thermalState(ThermalMonitor.WARM, false, true));
        assertEquals(R.string.perf_overlay_thermal_warm_holding, MediaCodecDecoderRenderer.thermalState(ThermalMonitor.WARM, true, false));
        assertEquals(R.string.perf_overlay_thermal_normal, MediaCodecDecoderRenderer.thermalState(ThermalMonitor.NORMAL, false, false));
        assertEquals(R.string.perf_overlay_thermal_normal, MediaCodecDecoderRenderer.thermalState(ThermalMonitor.NORMAL, true, true));
    }

    private MediaCodecDecoderRenderer renderer(boolean thermalProtection) {
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.thermalProtection = thermalProtection;
        return new MediaCodecDecoderRenderer(activity.get(), prefs, null, 0, false, false, "", null);
    }

    @Test
    public void theLineFollowsWhatHeatIsDoing() {
        MediaCodecDecoderRenderer renderer = renderer(false);
        ReflectionHelpers.setField(renderer, "thermalLevel", ThermalMonitor.HOT);
        String plain = ReflectionHelpers.callInstanceMethod(renderer, "thermalStats");
        assertTrue(plain, plain.contains("hot"));
        assertFalse(plain, plain.contains("easing"));

        renderer.setHeatEffects(false, true);
        String easing = ReflectionHelpers.callInstanceMethod(renderer, "thermalStats");
        assertTrue(easing, easing.contains("hot, easing load"));
    }

    @Test
    public void automaticQualityAloneHasNoBitrateToHoldWhenWarm() {
        MediaCodecDecoderRenderer renderer = renderer(true);
        ReflectionHelpers.setField(renderer, "thermalLevel", ThermalMonitor.WARM);
        renderer.setHeatEffects(false, true);
        String quality = ReflectionHelpers.callInstanceMethod(renderer, "thermalStats");
        assertTrue(quality, quality.contains("warm"));
        assertFalse(quality, quality.contains("holding"));

        renderer.setHeatEffects(true, true);
        String bitrate = ReflectionHelpers.callInstanceMethod(renderer, "thermalStats");
        assertTrue(bitrate, bitrate.contains("warm, holding bitrate"));
    }

    // PyroWave gives up its forced clocks on a hot device with no controller at all: the once-a-second tick.
    @Test
    public void clocksEasedWithoutAControllerShowAsEasing() {
        MediaCodecDecoderRenderer renderer = renderer(false);
        Runnable tick = ReflectionHelpers.getField(renderer, "updateLatencyStats");
        ReflectionHelpers.setField(renderer, "latencyHandler", new Handler(Looper.getMainLooper()));
        ReflectionHelpers.setField(renderer, "videoFormat", MoonBridge.VIDEO_FORMAT_PYROWAVE);
        PyroWaveDecoderRenderer pyroWave = ReflectionHelpers.getField(renderer, "pyroWaveRenderer");
        ReflectionHelpers.setField(pyroWave, "maxClocksContext", activity.get().getApplicationContext());
        Shadows.shadowOf(activity.get().getSystemService(PowerManager.class))
                .setCurrentThermalStatus(PowerManager.THERMAL_STATUS_MODERATE);
        ShadowSystemClock.advanceBy(Duration.ofMinutes(1));
        tick.run();
        assertEquals("not hot yet", ThermalMonitor.WARM, renderer.getThermalLevel());
        assertTrue(pyroWave.hasMaxClocks());

        Shadows.shadowOf(activity.get().getSystemService(PowerManager.class))
                .setCurrentThermalStatus(PowerManager.THERMAL_STATUS_SEVERE);
        ShadowSystemClock.advanceBy(Duration.ofMinutes(1));
        String plain = ReflectionHelpers.callInstanceMethod(renderer, "thermalStats");
        assertFalse(plain, plain.contains("easing"));
        tick.run();
        assertEquals(ThermalMonitor.HOT, renderer.getThermalLevel());
        assertTrue("a single hot reading keeps the clocks", pyroWave.hasMaxClocks());
        ShadowSystemClock.advanceBy(Duration.ofSeconds(10));
        tick.run();
        assertFalse("sustained heat rests clocks even with protection off", pyroWave.hasMaxClocks());
        String easing = ReflectionHelpers.callInstanceMethod(renderer, "thermalStats");
        assertTrue(easing, easing.contains("hot, easing load"));
    }

    @Test
    public void aForecastAloneNeedsProtectionButActualThrottlingAlwaysRests() {
        for (boolean protection : new boolean[]{false, true}) {
            assertRest(0.92f, PowerManager.THERMAL_STATUS_NONE, protection, protection);
            assertRest(1f, PowerManager.THERMAL_STATUS_NONE, protection, true);
            assertRest(Float.NaN, PowerManager.THERMAL_STATUS_SEVERE, protection, true);
        }
    }

    @Test public void openingTheOverlayMidStreamShowsBatteryDrawOnTheNextTick() {
        int[] reads = {0};
        Context device = new ContextWrapper(activity.get()) {
            @Override public Context getApplicationContext() { return this; }
            @Override public Intent registerReceiver(BroadcastReceiver receiver, IntentFilter filter) {
                reads[0]++;
                return new Intent(Intent.ACTION_BATTERY_CHANGED)
                        .putExtra(BatteryManager.EXTRA_PRESENT, true)
                        .putExtra(BatteryManager.EXTRA_PLUGGED, 0)
                        .putExtra(BatteryManager.EXTRA_VOLTAGE, 4000);
            }
        };
        Shadows.shadowOf((BatteryManager) device.getSystemService(Context.BATTERY_SERVICE))
                .setIntProperty(BatteryManager.BATTERY_PROPERTY_CURRENT_NOW, -1_000_000);
        try (PowerMonitor monitor = new PowerMonitor(device)) {
            monitor.tick(false, ThermalMonitor.NORMAL, false, false);
            ShadowSystemClock.advanceBy(Duration.ofSeconds(30));
            assertEquals(0, reads[0]);
            for (int open = 1; open <= 2; open++) {
                monitor.tick(false, ThermalMonitor.NORMAL, false, true);
                assertEquals(open, reads[0]);
                assertNotNull(monitor.line());
                ShadowSystemClock.advanceBy(Duration.ofSeconds(1));
                monitor.tick(false, ThermalMonitor.NORMAL, false, false);
                assertEquals(open, reads[0]);
                assertNull(monitor.line());
                ShadowSystemClock.advanceBy(Duration.ofSeconds(1));
            }
        }
    }

    @Test public void aClosedOverlayAndABatterylessDeviceNeedNoBatteryPolling() {
        int[] reads = {0};
        Context device = new ContextWrapper(activity.get()) {
            @Override public Context getApplicationContext() { return this; }
            @Override public Intent registerReceiver(BroadcastReceiver receiver, IntentFilter filter) {
                reads[0]++;
                return new Intent(Intent.ACTION_BATTERY_CHANGED).putExtra(BatteryManager.EXTRA_PRESENT, false);
            }
        };
        try (PowerMonitor monitor = new PowerMonitor(device)) {
            monitor.tick(true, ThermalMonitor.HOT, false, false);
            assertEquals(0, reads[0]);
            monitor.tick(true, ThermalMonitor.HOT, false, true);
            ShadowSystemClock.advanceBy(Duration.ofSeconds(15));
            monitor.tick(true, ThermalMonitor.HOT, false, true);
            assertEquals(1, reads[0]);
            assertTrue(monitor.resting());
        }
    }

    private void assertRest(float forecast, int status, boolean protection, boolean expected) {
        try (PowerMonitor monitor = new PowerMonitor(activity.get())) {
            boolean throttled = ThermalMonitor.throttles(forecast, status);
            int level = ThermalMonitor.levelFor(forecast, status);
            monitor.tick(throttled, level, protection, false);
            assertFalse(monitor.resting());
            for (int i = 0; i < 60; i++) {
                ShadowSystemClock.advanceBy(Duration.ofSeconds(10));
                monitor.tick(throttled, level, protection, false);
                assertEquals(expected, monitor.resting());
            }
        }
    }

    @Test
    public void frameGenerationIgnoresBriefSpikesAndRestsWithoutBitrateProtection() {
        MediaCodecDecoderRenderer renderer = renderer(false);
        renderer.latencyHandler = new Handler(Looper.getMainLooper());
        renderer.vulkanHelper.frameGeneration = new DeviceFrameGeneration();
        PowerManager manager = activity.get().getSystemService(PowerManager.class);
        java.util.List<Boolean> changes = new java.util.ArrayList<>();
        Runnable tick = () -> {
            renderer.updateLatencyStats.run();
            renderer.vulkanHelper.pollFrameGeneration(numbers -> false, changes::add);
        };
        Shadows.shadowOf(manager).setCurrentThermalStatus(PowerManager.THERMAL_STATUS_SEVERE);
        tick.run();
        ShadowSystemClock.advanceBy(Duration.ofSeconds(9));
        tick.run();
        assertTrue(changes.isEmpty());
        ShadowSystemClock.advanceBy(Duration.ofSeconds(1));
        tick.run();
        assertEquals(java.util.Collections.singletonList(true), changes);
        Shadows.shadowOf(manager).setCurrentThermalStatus(PowerManager.THERMAL_STATUS_NONE);
        ShadowSystemClock.advanceBy(Duration.ofSeconds(2));
        tick.run();
        ShadowSystemClock.advanceBy(Duration.ofSeconds(59));
        tick.run();
        assertEquals(1, changes.size());
        ShadowSystemClock.advanceBy(Duration.ofSeconds(1));
        tick.run();
        assertEquals(java.util.Arrays.asList(true, false), changes);
    }

    @Test
    public void hotWithoutClocksOrAControllerStaysPlain() {
        MediaCodecDecoderRenderer renderer = renderer(true);
        Runnable tick = ReflectionHelpers.getField(renderer, "updateLatencyStats");
        ReflectionHelpers.setField(renderer, "latencyHandler", new Handler(Looper.getMainLooper()));
        Shadows.shadowOf(activity.get().getSystemService(PowerManager.class))
                .setCurrentThermalStatus(PowerManager.THERMAL_STATUS_SEVERE);
        ShadowSystemClock.advanceBy(Duration.ofMinutes(1));
        tick.run();
        assertEquals(ThermalMonitor.HOT, renderer.getThermalLevel());
        String plain = ReflectionHelpers.callInstanceMethod(renderer, "thermalStats");
        assertFalse(plain, plain.contains("easing"));
    }

    @Test
    public void theShortWordsLeadTheLongOnesInEveryLanguage() {
        for (String locale : new String[] {"en", "de", "es", "fr", "it", "ja", "ko", "pl", "pt-rBR", "ru", "tr", "uk", "vi",
                "zh-rCN", "zh-rTW"}) {
            RuntimeEnvironment.setQualifiers(locale);
            Resources res = RuntimeEnvironment.getApplication().getResources();
            String hot = res.getString(R.string.perf_overlay_thermal_hot);
            String easing = res.getString(R.string.perf_overlay_thermal_hot_easing);
            String warm = res.getString(R.string.perf_overlay_thermal_warm);
            String holding = res.getString(R.string.perf_overlay_thermal_warm_holding);
            assertTrue(locale + " " + easing, easing.startsWith(hot) && hot.length() < easing.length());
            assertTrue(locale + " " + holding, holding.startsWith(warm) && warm.length() < holding.length());
        }
    }
}
