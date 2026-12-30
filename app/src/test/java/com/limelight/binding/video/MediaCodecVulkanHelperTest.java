package com.limelight.binding.video;

import com.limelight.preferences.DirectToScreen;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Test;

import static org.junit.Assert.*;

public class MediaCodecVulkanHelperTest {
    @Test
    public void drawingKeepsTheOldBudgetOrUsesThePicturePeriodAndRestsWhenWarm() {
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        assertEquals(2_000_000L, MediaCodecVulkanHelper.hintTargetNs(prefs, ThermalMonitor.NORMAL, 120000, 120));
        assertEquals(0, MediaCodecVulkanHelper.hintTargetNs(prefs, ThermalMonitor.WARM, 120000, 120));
        assertEquals(2_000_000L, MediaCodecVulkanHelper.hintTargetNs(prefs, ThermalMonitor.NORMAL, 120000, 120));
        prefs.phonePerformanceHints = true;
        assertEquals(16_683_350L, MediaCodecVulkanHelper.hintTargetNs(prefs, ThermalMonitor.NORMAL, 59940, 120));
        assertEquals(0, MediaCodecVulkanHelper.hintTargetNs(prefs, ThermalMonitor.WARM, 120000, 120));
        assertEquals(0, MediaCodecVulkanHelper.hintTargetNs(prefs, ThermalMonitor.HOT, 120000, 120));
        assertEquals(8_333_333L, MediaCodecVulkanHelper.hintTargetNs(prefs, ThermalMonitor.NORMAL, 0, 120));
        assertEquals(2_000_000L, MediaCodecVulkanHelper.hintTargetNs(prefs, ThermalMonitor.NORMAL, 0, 0));
    }

    @Test
    public void frontBufferNeedsExplicitVulkanAndLowestLatencyWithoutVrr() {
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.framePacing = PreferenceConfiguration.FRAME_PACING_MIN_LATENCY;
        prefs.vulkanRender = true;
        assertFalse(MediaCodecVulkanHelper.wantsFrontBuffer(prefs, false));
        assertFalse(MediaCodecVulkanHelper.wantsFrontBuffer(prefs, true));
        prefs.directToScreen = DirectToScreen.FASTEST;
        assertTrue(MediaCodecVulkanHelper.wantsFrontBuffer(prefs, false));
        prefs.vulkanRender = false;
        assertTrue(MediaCodecVulkanHelper.wantsFrontBuffer(prefs, true));
        assertFalse(MediaCodecVulkanHelper.wantsFrontBuffer(prefs, false));
        prefs.vulkanRender = true;
        prefs.vrr = true;
        assertFalse(MediaCodecVulkanHelper.wantsFrontBuffer(prefs, true));
        assertFalse(MediaCodecVulkanHelper.wantsFrontBuffer(prefs, false));
        prefs.vrr = false;
        for (int mode : new int[]{PreferenceConfiguration.FRAME_PACING_BALANCED,
                PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS, PreferenceConfiguration.FRAME_PACING_CAP_FPS}) {
            prefs.framePacing = mode;
            assertFalse(MediaCodecVulkanHelper.wantsFrontBuffer(prefs, true));
            assertFalse(MediaCodecVulkanHelper.wantsFrontBuffer(prefs, false));
        }
    }

    @Test
    public void pyroWaveGoesStraightToTheScreenUnlessTheSettingSaysOtherwise() {
        PreferenceConfiguration prefs = new PreferenceConfiguration();
        prefs.framePacing = PreferenceConfiguration.FRAME_PACING_BALANCED;
        assertEquals(PyroWaveDecoderRenderer.SCREEN_DIRECT, MediaCodecVulkanHelper.pyroWaveScreen(prefs));
        // Drawing into the picture on screen needs the lowest delay; the other pacings go straight to the screen.
        prefs.directToScreen = DirectToScreen.FASTEST;
        assertEquals(PyroWaveDecoderRenderer.SCREEN_DIRECT, MediaCodecVulkanHelper.pyroWaveScreen(prefs));
        prefs.framePacing = PreferenceConfiguration.FRAME_PACING_MIN_LATENCY;
        assertEquals(PyroWaveDecoderRenderer.SCREEN_FRONT_BUFFER, MediaCodecVulkanHelper.pyroWaveScreen(prefs));
        prefs.directToScreen = DirectToScreen.OFF;
        assertEquals(PyroWaveDecoderRenderer.SCREEN_QUEUED, MediaCodecVulkanHelper.pyroWaveScreen(prefs));
    }

    @Test
    public void onlyOmxDecodersOnTheDirectPathAreSaidToReportFramesLate() {
        assertTrue(MediaCodecVulkanHelper.scanoutNote("OMX.Nvidia.h265.decode").contains("when it leaves the screen"));
        assertEquals("", MediaCodecVulkanHelper.scanoutNote("c2.qti.hevc.decoder"));
        // The Vulkan renderer has its own present times.
        assertEquals("", MediaCodecVulkanHelper.scanoutNote(null));
    }

    @Test
    public void framePacingMapsToItsJitterPreset() {
        // Native JitterBuffer order: LowLatency 0, Balanced 1, Smooth 2, LowestLatency 3, Instant 4.
        assertEquals(4, MediaCodecVulkanHelper.jitterBufferForFramePacing(
                PreferenceConfiguration.FRAME_PACING_MIN_LATENCY));
        assertEquals(1, MediaCodecVulkanHelper.jitterBufferForFramePacing(
                PreferenceConfiguration.FRAME_PACING_BALANCED));
        assertEquals(0, MediaCodecVulkanHelper.jitterBufferForFramePacing(
                PreferenceConfiguration.FRAME_PACING_CAP_FPS));
        assertEquals(2, MediaCodecVulkanHelper.jitterBufferForFramePacing(
                PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS));
        assertEquals("unknown pacing keeps the old fixed preset", 3,
                MediaCodecVulkanHelper.jitterBufferForFramePacing(-1));
    }
}
