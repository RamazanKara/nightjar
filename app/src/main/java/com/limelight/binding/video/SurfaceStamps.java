/** Tracks future timestamps sent to a MediaCodec output surface, in the System.nanoTime clock. */
package com.limelight.binding.video;

import java.util.Locale;

final class SurfaceStamps {
    // At 60 Hz leave space even in a four-picture pool. Balanced on faster panels can
    // legitimately have four or more pictures booked, including its turn of reserve.
    private static final int SMALL_LIMIT = 3;
    // Give a transient shortage about 30 s. Reopen one place per 100 ms so that a
    // real shortage can show up again before we try another. Five steps fit in 30 s.
    private static final long RETRY_NS = 29_000_000_000L;
    private static final long PROBE_NS = 100_000_000L;
    private final long[] pending = new long[8];
    private int size, proven, limit = pending.length;
    private long retryNs;
    private int peak, lastInputs;
    private long lastOutputNs;
    private long longestNs, displayLeadNs;
    private boolean disabled;
    private long bypassed, worstBypassedNs;
    private String stall, timeout;

    // No codec call under this lock. The submitting thread must be able to take a snapshot
    // even if the vendor blocks in releaseOutputBuffer on the other thread.
    synchronized boolean reserve(long nowNs, long stampNs, boolean displayClock, long refreshNs) {
        expire(nowNs);
        long leadNs = stampNs - nowNs;
        int cap = refreshNs > 0 && refreshNs <= VsyncTimeline.MAX_SHORT_TURN_NS ? limit : SMALL_LIMIT;
        // PC frame timing and an explicit audio offset have their own time limits. They still
        // use the same surface buffers, so the count check applies to them too.
        if (disabled || size >= cap || (displayClock && leadNs > Math.max(80_000_000L, 3 * refreshNs))) {
            bypassed++;
            worstBypassedNs = Math.max(worstBypassedNs, leadNs);
            return false;
        }
        pending[size++] = stampNs;
        peak = Math.max(peak, size);
        longestNs = Math.max(longestNs, leadNs);
        if (displayClock) displayLeadNs = Math.max(displayLeadNs, leadNs);
        return true;
    }

    // A real stall is noticed long after an ordinary timestamp has expired. Keep the
    // high water marks until another picture actually comes out, not until the next poll.
    synchronized void onOutput(long nowNs, int inputs, int fpsMilliHz) {
        // The synchronous codec may poll for 50 ms, long enough for a small pool to fill
        // and drain. Check before expiring: did a whole frame go by with all these buffers
        // still out, then output resume just as the first one came due? Require continued
        // input too, so a pause in the stream does not by itself shrink the pool.
        if (limit < pending.length && nowNs >= retryNs) {
            limit++;
            retryNs = nowNs + PROBE_NS;
        }
        if (size > SMALL_LIMIT && size > proven && lastOutputNs != 0 &&
                inputs - lastInputs >= 2 && fpsMilliHz > 0) {
            long periodNs = 1_000_000_000_000L / fpsMilliHz;
            long firstNs = pending[0];
            for (int i = 1; i < size; i++) firstNs = Math.min(firstNs, pending[i]);
            if (firstNs > lastOutputNs + periodNs && nowNs >= firstNs && nowNs - firstNs <= periodNs) {
                limit = Math.min(limit, size - 1);
                retryNs = nowNs + RETRY_NS;
            }
        }
        lastOutputNs = nowNs;
        lastInputs = inputs;
        expire(nowNs);
        // An output with N times still pending proves room for at least N + 1 pictures.
        // Later jitter at that depth cannot be evidence of a smaller pool.
        proven = Math.max(proven, size);
        peak = size;
        longestNs = remainingNs(nowNs);
        displayLeadNs = 0;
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

    private long remainingNs(long nowNs) {
        long worstNs = 0;
        for (int i = 0; i < size; i++) worstNs = Math.max(worstNs, pending[i] - nowNs);
        return worstNs;
    }

    synchronized String onStall(long nowNs, boolean inputTimeout, int fpsMilliHz) {
        expire(nowNs);
        // A stall after a normal handoff is not evidence against pacing. Require both a
        // crowded Surface and a display lead beyond two stream frames (at least 50 ms).
        long normalNs = fpsMilliHz > 0 ? Math.max(50_000_000L, 2_000_000_000_000L / fpsMilliHz) : 50_000_000L;
        boolean pressure = peak >= SMALL_LIMIT && displayLeadNs > normalNs;
        if (pressure) disabled = true;
        String snapshot = String.format(Locale.ROOT, "%d ahead, worst %.2f ms, peak %d ahead, %.2f ms",
                size, remainingNs(nowNs) / 1e6, peak, longestNs / 1e6);
        if (inputTimeout) {
            if (timeout == null || pressure) timeout = snapshot;
        } else if (stall == null || pressure) {
            stall = snapshot;
        }
        return "surface " + snapshot + status();
    }

    private String status() {
        return (disabled ? ", holds off" : "") + (limit < pending.length ? ", limit " + limit : "") +
                (bypassed == 0 ? "" : String.format(Locale.ROOT, ", bypassed %d, worst %.2f ms",
                        bypassed, worstBypassedNs / 1e6));
    }

    synchronized String report() {
        if (stall == null && timeout == null && bypassed == 0 && limit == pending.length) return "";
        return " | surface stamps" + (stall != null ? ", stall IDR " + stall : "") +
                (timeout != null ? ", input timeout " + timeout : "") + status();
    }

    synchronized void reset(boolean newStream) {
        peak = size = 0;
        lastOutputNs = 0;
        displayLeadNs = longestNs = 0;
        if (newStream) {
            proven = 0;
            limit = pending.length;
            disabled = false;
            stall = timeout = null;
            bypassed = worstBypassedNs = 0;
        }
    }
}
