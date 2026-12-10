package com.limelight.binding.video;

import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Test;

import static org.junit.Assert.assertEquals;

public class MediaCodecVulkanHelperTest {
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
