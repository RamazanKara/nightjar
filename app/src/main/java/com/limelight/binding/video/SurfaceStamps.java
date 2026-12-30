/** Tracks future timestamps sent to a MediaCodec output surface, in the System.nanoTime clock. */
package com.limelight.binding.video;

import java.util.Locale;

final class SurfaceStamps {
    // Leave room for another picture even in a pool of four. A burst can share a timestamp,
    // so bounding the number of refreshes in the planner alone cannot bound the buffer count.
    private final long[] pending = new long[3];
    private int size;
    private boolean disabled;
    private long bypassed, worstBypassedNs;
    private String stall, timeout;

    // No codec call under this lock. The submitting thread must be able to take a snapshot
    // even if the vendor blocks in releaseOutputBuffer on the other thread.
    synchronized long reserve(long nowNs, long stampNs, boolean displayClock) {
        expire(nowNs);
        // PC frame timing and an explicit audio offset have their own time limits. They still
        // use the same surface buffers, so the count and stall checks apply to them too.
        if (disabled || size == pending.length ||
                (displayClock && stampNs - nowNs > FramePacingPolicy.MAX_QUEUED_FRAME_NS)) {
            bypassed++;
            worstBypassedNs = Math.max(worstBypassedNs, stampNs - nowNs);
            return nowNs;
        }
        pending[size++] = stampNs;
        return stampNs;
    }

    synchronized void failed(long stampNs) {
        for (int i = 0; i < size; i++) {
            if (pending[i] == stampNs) {
                pending[i] = pending[--size];
                break;
            }
        }
    }

    private void expire(long nowNs) {
        for (int i = size - 1; i >= 0; i--) {
            if (pending[i] <= nowNs) pending[i] = pending[--size];
        }
    }

    synchronized String onStall(long nowNs, boolean inputTimeout) {
        expire(nowNs);
        long worstNs = 0;
        for (int i = 0; i < size; i++) worstNs = Math.max(worstNs, pending[i] - nowNs);
        // A release already handed to Android cannot be recalled. Do not send another
        // future timestamp for this stream if output dried up with one still outstanding.
        if (size != 0) disabled = true;
        String snapshot = String.format(Locale.ROOT, "%d ahead, worst %.2f ms", size, worstNs / 1e6);
        // Keep evidence of the original stall even if the decoder stalls again after holds stopped.
        if (inputTimeout) {
            if (timeout == null || size != 0) timeout = snapshot;
        } else if (stall == null || size != 0) {
            stall = snapshot;
        }
        return "surface " + snapshot + status();
    }

    private String status() {
        return (disabled ? ", holds off" : "") +
                (bypassed == 0 ? "" : String.format(Locale.ROOT, ", bypassed %d, worst %.2f ms",
                        bypassed, worstBypassedNs / 1e6));
    }

    synchronized String report() {
        if (stall == null && timeout == null && bypassed == 0) return "";
        return " | surface stamps" + (stall != null ? ", stall IDR " + stall : "") +
                (timeout != null ? ", input timeout " + timeout : "") + status();
    }

    synchronized void reset(boolean newStream) {
        size = 0;
        if (newStream) {
            disabled = false;
            stall = timeout = null;
            bypassed = worstBypassedNs = 0;
        }
    }
}
