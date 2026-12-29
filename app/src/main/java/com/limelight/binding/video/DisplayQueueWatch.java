package com.limelight.binding.video;

import com.limelight.nvstream.jni.HandleReaper;
import com.limelight.nvstream.jni.NightjarPolicyJni;

/**
 * Low latency, Balanced, and Smoothest (relative-only): a buffer too many in the display's
 * queue (nightjar#7), backed by {@code nightjar_policy::video_queue::DisplayQueueWatch}.
 */
final class DisplayQueueWatch implements AutoCloseable {
    enum Mode { LOW_LATENCY, BALANCED, RELATIVE_ONLY }

    private Mode mode = Mode.BALANCED;
    private boolean pendingEvent;
    private final long handle = NightjarPolicyJni.queueSlabCreate(NightjarPolicyJni.QUEUE_SLAB_DISPLAY_WATCH);
    private final HandleReaper.Token reaper = HandleReaper.register(
            this,
            handle,
            h -> NightjarPolicyJni.queueSlabDestroy(NightjarPolicyJni.QUEUE_SLAB_DISPLAY_WATCH, h));

    @Override
    public void close() {
        reaper.close();
    }

    static boolean applies(boolean settingOn, boolean latencyOrBalanced, boolean scheduled, boolean renderCallbacks,
                           boolean vrr, int streamFrameRateMilliHz, long refreshNs) {
        return NightjarPolicyJni.displayQueueApplies(settingOn, latencyOrBalanced, scheduled, renderCallbacks, vrr,
                streamFrameRateMilliHz, refreshNs);
    }

    /** Called with each frame's state; a change of either starts over. */
    synchronized void configure(boolean enabled, long refreshNs) {
        configure(enabled, refreshNs, Mode.BALANCED);
    }

    /** Called with each frame's state; {@code relativeOnly} skips the startup probe (Smoothest mode). */
    synchronized void configure(boolean enabled, long refreshNs, boolean relativeOnly) {
        configure(enabled, refreshNs, relativeOnly ? Mode.RELATIVE_ONLY : Mode.BALANCED);
    }

    synchronized void configure(boolean enabled, long refreshNs, Mode mode) {
        if (mode != this.mode) {
            // Low latency and Balanced learn their floors from different clocks.
            NightjarPolicyJni.displayQueueOp(0, handle, 0, 0, 0);
            this.mode = mode;
        }
        if (NightjarPolicyJni.displayQueueOp(0, handle, refreshNs,
                mode == Mode.RELATIVE_ONLY ? 1 : 0, enabled ? 1 : 0) != 0) {
            pendingEvent = true;
        }
    }

    /**
     * One frame the display showed: {@code waitNs} from its hand-off to its render time
     * {@code renderNs} (the platform's, so callback batching does not matter).
     */
    synchronized void onRendered(long waitNs, long renderNs) {
        recordWaits(waitNs, waitNs, renderNs);
    }

    private void recordWaits(long handoffWaitNs, long relativeWaitNs, long renderNs) {
        if (NightjarPolicyJni.displayQueueOp(1, handle, handoffWaitNs, relativeWaitNs, renderNs) != 0) {
            pendingEvent = true;
        }
    }

    /**
     * Measure growth from the planned slot to exclude arrival phase in Balanced and
     * the app's reserve in Smoothest (#450). Low latency and unplanned frames use handoff.
     */
    synchronized void onShown(long handoffNs, long plannedNs, long renderNs) {
        long originNs = mode != Mode.LOW_LATENCY && plannedNs > 0 ? plannedNs : handoffNs;
        recordWaits(renderNs - handoffNs, renderNs - originNs, renderNs);
    }

    /** Whether the frame about to be shown is dropped instead; true once per decision. */
    synchronized boolean takeDrop(long nowNs) {
        long res = NightjarPolicyJni.displayQueueOp(2, handle, nowNs, 0, 0);
        if ((res & 2L) != 0) {
            pendingEvent = true;
        }
        return (res & 1L) != 0;
    }

    /** The line to log about the last decision, once, or null. */
    synchronized String takeEvent() {
        if (!pendingEvent) {
            return null;
        }
        pendingEvent = false;
        return NightjarPolicyJni.displayQueueTakeEvent(handle);
    }
}
