/** Keeps the stream health reader and frame bookkeeping within their steady-state allocation budgets. */
package com.limelight.binding.video;

import org.junit.Assume;
import org.junit.Test;

import java.lang.reflect.Method;

import static org.junit.Assert.assertTrue;

public class FrameLatencyBudgetTest {
    @Test public void frameHistoryAndHealthReadsReuseStorage() throws Exception {
        // android.jar does not expose the host JVM management interfaces.
        Object bean;
        Method bytes;
        try {
            bean = Class.forName("java.lang.management.ManagementFactory").getMethod("getThreadMXBean").invoke(null);
            Class<?> type = Class.forName("com.sun.management.ThreadMXBean");
            Assume.assumeTrue(type.isInstance(bean));
            Assume.assumeTrue((Boolean) type.getMethod("isThreadAllocatedMemoryEnabled").invoke(bean));
            bytes = type.getMethod("getThreadAllocatedBytes", long.class);
        } catch (ClassNotFoundException e) {
            Assume.assumeNoException(e);
            return;
        }

        FrameLatencyStats stats = new FrameLatencyStats();
        stats.setLiveCsvCaptureEnabled(false);
        Long thread = Thread.currentThread().getId();
        // Fill and wrap both the completed-frame pool and every active sample window.
        frames(stats, 1, 20000);
        for (int i = 0; i < 100; i++) stats.summarizeRecent(20000L * PERIOD, 2_000_000_000L);
        // The VM itself allocates once in a while, for example when it drops compiled code. What the
        // frames allocate shows in every round, so the leanest of three counts.
        long tracking = Long.MAX_VALUE;
        for (int round = 1; round <= 3; round++) {
            long before = (Long) bytes.invoke(bean, thread);
            frames(stats, 20000 * round + 1, 20000 * (round + 1));
            tracking = Math.min(tracking, (Long) bytes.invoke(bean, thread) - before);
        }
        // Allow counter and VM overhead, but even a single boxed value per frame must fail.
        assertTrue("allocated " + tracking + " bytes tracking frames", tracking < 4096);

        long start = (Long) bytes.invoke(bean, thread);
        for (int i = 0; i < 100; i++) stats.summarizeRecent(80000L * PERIOD, 2_000_000_000L);
        long perRead = ((Long) bytes.invoke(bean, thread) - start) / 100;
        // The small result escapes to the reader. A new stage array of 600 longs exceeds this alone.
        assertTrue("allocated " + perRead + " bytes per health tick", perRead < 2048);
    }

    private static final long PERIOD = 8_333_333L;

    private static void frames(FrameLatencyStats stats, int first, int last) {
        for (int i = first; i <= last; i++) {
            long t = i * PERIOD;
            stats.onFrameReceived(t);
            stats.onDecoderInput(i, i, t, t + 100_000, t + 200_000, (char) 55);
            stats.onDecoderQueued(i, t + 300_000);
            stats.onDecoderOutput(0, i, t + 2_500_000);
            stats.onArtemisDecodeCounted(i);
            stats.onOutputHandedOff(0, t + 2_600_000, t + 4_200_000, true);
            stats.onFrameRendered(i, t + 5_200_000, t + 5_400_000);
        }
    }
}
