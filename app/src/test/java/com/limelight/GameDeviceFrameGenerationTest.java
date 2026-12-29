/** What a reconnect takes along of the choice for frame generation on this device. */
package com.limelight;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNotEquals;

import android.app.Application;
import android.content.Intent;

import com.limelight.preferences.FrameGenerationChoice;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.annotation.Config;

@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class GameDeviceFrameGenerationTest {
    private static PreferenceConfiguration lowLatency(FrameGenerationChoice choice) {
        PreferenceConfiguration config = new PreferenceConfiguration();
        config.framePacing = PreferenceConfiguration.FRAME_PACING_MIN_LATENCY;
        config.frameGeneration = choice;
        return config;
    }

    @Test
    public void aGamesOwnValueGivesWayToTheChoiceMadeInTheStream() {
        PreferenceConfiguration config = lowLatency(FrameGenerationChoice.OFF);
        GameDeviceFrameGeneration.apply(config, new Intent());
        assertEquals(FrameGenerationChoice.OFF, config.frameGeneration);
        GameDeviceFrameGeneration.apply(config, new Intent().putExtra(GameDeviceFrameGeneration.EXTRA_CHOICE, "own"));
        assertEquals(FrameGenerationChoice.OWN, config.frameGeneration);
        assertEquals("the pacing is the player's", PreferenceConfiguration.FRAME_PACING_MIN_LATENCY, config.framePacing);
        assertEquals(R.string.pacing_latency, config.frameGenerationRestsWith());
        GameDeviceFrameGeneration.apply(config, new Intent().putExtra(GameDeviceFrameGeneration.EXTRA_BALANCED, true));
        assertEquals(PreferenceConfiguration.FRAME_PACING_BALANCED, config.framePacing);
        assertEquals(0, config.frameGenerationRestsWith());
    }

    @Test
    public void theMenuNamesTheChoicesThatConnectAnew() {
        android.content.Context context = org.robolectric.RuntimeEnvironment.getApplication();
        CharSequence[] items = GameDeviceFrameGeneration.items(context,
                java.util.Arrays.asList(FrameGenerationChoice.OFF, FrameGenerationChoice.OWN), choice -> !choice.on());
        assertEquals("Off (reconnects stream)", items[0].toString());
        assertEquals("Nightjar’s own", items[1].toString());
    }

    @Test
    public void onlyALowestDelayPacingInChargeIsNamed() {
        assertEquals(0, lowLatency(FrameGenerationChoice.OFF).frameGenerationRestsWith());
        PreferenceConfiguration config = lowLatency(FrameGenerationChoice.AUTOMATIC);
        assertNotEquals(0, config.frameGenerationRestsWith());
        config.vrr = true;
        assertEquals("Variable refresh rate is in charge", 0, config.frameGenerationRestsWith());
        config.paceForFrameGeneration();
        assertEquals(PreferenceConfiguration.FRAME_PACING_MIN_LATENCY, config.framePacing);
    }

    @Test
    public void unifiedSourcesPutThisDeviceAboveThePcAndGateThePc() {
        assertEquals(java.util.Arrays.asList(GameDeviceFrameGeneration.Source.OFF),
                GameDeviceFrameGeneration.unifiedSources(false, false));
        assertEquals(java.util.Arrays.asList(GameDeviceFrameGeneration.Source.OFF, GameDeviceFrameGeneration.Source.DEVICE),
                GameDeviceFrameGeneration.unifiedSources(true, false));
        assertEquals(java.util.Arrays.asList(GameDeviceFrameGeneration.Source.OFF, GameDeviceFrameGeneration.Source.PC),
                GameDeviceFrameGeneration.unifiedSources(false, true));
        assertEquals(java.util.Arrays.asList(GameDeviceFrameGeneration.Source.OFF,
                        GameDeviceFrameGeneration.Source.DEVICE, GameDeviceFrameGeneration.Source.PC),
                GameDeviceFrameGeneration.unifiedSources(true, true));
        assertEquals(GameDeviceFrameGeneration.Source.OFF, GameDeviceFrameGeneration.activeSource(false, false));
        assertEquals(GameDeviceFrameGeneration.Source.DEVICE, GameDeviceFrameGeneration.activeSource(true, false));
        assertEquals(GameDeviceFrameGeneration.Source.PC, GameDeviceFrameGeneration.activeSource(false, true));
        assertEquals(GameDeviceFrameGeneration.Source.DEVICE, GameDeviceFrameGeneration.activeSource(true, true));
    }

    @Test
    public void deviceMethodsExcludeOff() {
        android.content.Context context = org.robolectric.RuntimeEnvironment.getApplication();
        java.util.List<FrameGenerationChoice> methods = GameDeviceFrameGeneration.deviceMethods(context, FrameGenerationChoice.OFF);
        assertEquals(java.util.Arrays.asList(FrameGenerationChoice.AUTOMATIC, FrameGenerationChoice.OWN, FrameGenerationChoice.CHIP), methods);
    }
}
