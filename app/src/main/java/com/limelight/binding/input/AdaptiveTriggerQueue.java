package com.limelight.binding.input;

import java.util.concurrent.atomic.AtomicLong;

/**
 * The newest pair of 16-bit values for one pad, coalesced for the outputs thread. A producer that wins
 * {@link #offer} posts one flush; everything offered until {@link #finish} replaces the waiting pair.
 */
final class AdaptiveTriggerQueue {
    private static final long HAS_PENDING = 1L << 32;
    private static final long SCHEDULED = 1L << 33;
    private static final long VALUE_MASK = 0xFFFF_FFFFL;

    private final AtomicLong state = new AtomicLong();

    /** Stores the newest values, replacing any waiting ones. True when the caller must post a flush. */
    boolean offer(short first, short second) {
        long values = ((first & 0xFFFFL) << 16) | (second & 0xFFFFL);
        while (true) {
            long current = state.get();
            if ((current & SCHEDULED) == 0) {
                if (state.compareAndSet(current, values | HAS_PENDING | SCHEDULED)) {
                    return true;
                }
            } else {
                if (state.compareAndSet(current, (current & SCHEDULED) | values | HAS_PENDING)) {
                    return false;
                }
            }
        }
    }

    /** Outputs thread: newest waiting values packed in an int, or -1 when none are waiting. */
    long take() {
        while (true) {
            long current = state.get();
            if ((current & HAS_PENDING) == 0) {
                return -1L;
            }
            if (state.compareAndSet(current, current & ~HAS_PENDING)) {
                return current & VALUE_MASK;
            }
        }
    }

    /** Outputs thread after driving: true when new values arrived meanwhile and the caller must drain again. */
    boolean finish() {
        while (true) {
            long current = state.get();
            if ((current & HAS_PENDING) != 0) {
                return true;
            }
            if (state.compareAndSet(current, current & ~SCHEDULED)) {
                return false;
            }
        }
    }

    /** Outputs thread on stop: drops waiting values and lets a later offer schedule again. */
    void reset() {
        state.set(0L);
    }
}
