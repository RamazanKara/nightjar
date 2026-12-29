package com.limelight.binding.video;

/**
 * What the problem report says of a stream drawn by the Vulkan renderer: why it was chosen, whether
 * the screen tells when pictures are shown, and the pictures that were never shown, by reason. Those
 * go to the row's drops ({@link FrameLatencyStats#describeDrops}). Counts only, no device names.
 */
final class VulkanStreamReport {
    static final String FULL_RANGE = "SDR full range fallback";

    /** Queue overflows, pacer skips, failed draws, acquire timeouts and whether a present was timed. */
    static final int COUNTS = 5;

    private final long[] taken = new long[COUNTS];
    private String reasons;
    private boolean started;
    private boolean timingAvailable;
    private boolean timingUsed;
    private long acquireTimeouts;

    /** Everything that asks for the Vulkan renderer on this stream; any one of them would do. */
    static String reasons(boolean setting, boolean frameWarp, boolean motionCover, boolean frameGeneration,
                          boolean colorLut, boolean hdr) {
        StringBuilder text = new StringBuilder();
        add(text, setting, "setting");
        add(text, frameWarp, "Frame Warp");
        add(text, motionCover, "motion cover");
        add(text, frameGeneration, "frame generation");
        add(text, colorLut, hdr ? "HDR color LUT" : "color LUT");
        return text.toString();
    }

    private static void add(StringBuilder text, boolean applies, String reason) {
        if (applies) text.append(text.length() == 0 ? "" : " + ").append(reason);
    }

    synchronized void chosenBy(String reasons) {
        this.reasons = reasons;
    }

    /** The renderer runs. Returns why, for the log. */
    synchronized String started(boolean timingAvailable) {
        started = true;
        this.timingAvailable = timingAvailable;
        return reasons();
    }

    /**
     * Takes what the renderer has counted. Before its stop, in case that takes too long to wait for, and
     * again after it for what it still drew meanwhile.
     */
    synchronized void drain(MediaCodecDecoderRenderer r, VulkanRendererBridge vulkan) {
        if (vulkan == null) return;
        int presented = vulkan.takePresentedFrames();
        if (presented > 0) r.pictureShown = true;
        r.pendingRenderedFrames.addAndGet(presented);
        if (!vulkan.takeDrawCounts(taken)) return;
        r.frameLatencyStats.addDrops("queue_overflow", taken[0]);
        r.frameLatencyStats.addDrops("pacer_skip", taken[1]);
        r.frameLatencyStats.addDrops("failed_draw", taken[2]);
        acquireTimeouts += taken[3];
        timingUsed |= taken[4] != 0;
    }

    /** This stream's part of the row, or null if Vulkan never drew it. The next stream starts afresh. */
    synchronized String takeRowPart() {
        String text = !started ? null : "Vulkan chosen by " + reasons() + ", VK_GOOGLE_display_timing " +
                (!timingAvailable ? "unavailable" : timingUsed ? "active" : "available, not used") +
                ", acquire timeouts " + acquireTimeouts;
        started = timingAvailable = timingUsed = false;
        acquireTimeouts = 0;
        return text;
    }

    private String reasons() {
        return reasons == null || reasons.isEmpty() ? "unknown" : reasons;
    }
}
