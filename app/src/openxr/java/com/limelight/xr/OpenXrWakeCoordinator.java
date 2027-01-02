/**
 * Single-thread (UI-thread) state machine owning sleep, wake, swapchain recreate, decoder
 * reattach, in-place stream reconnect, and leave for {@link OpenXrBigScreenActivity}.
 *
 * <p>Pure JVM logic with zero locks and zero cross-thread latches: every transition is decided
 * sequentially on the UI thread and returns one concrete {@link Action} for the activity to run.
 */
package com.limelight.xr;

/** Deterministic lifecycle coordinator for Big Screen sleep/wake, drops, and leave. */
final class OpenXrWakeCoordinator {
    static final long REATTACH_WATCHDOG_MS = 2500L;
    static final long RECONNECT_GIVE_UP_MS = 25_000L;

    enum State { LIVE, SLEEPING, RECREATING_SURFACE, REATTACHING, RECONNECTING, EXITED }

    enum Action {
        NONE, PARK_FOR_SLEEP, STOP_DEAD_STREAM, REQUEST_SURFACE_RECREATE,
        REATTACH_DECODER, START_IN_PLACE_RECONNECT, SCHEDULE_IN_PLACE_RETRY, RECOVERED_TO_LIVE, LEAVE
    }

    private State state = State.LIVE;
    private boolean streamAlive = true;
    private int generation;
    private int baselineRenderedFrames;
    private long phaseStartedMs;
    private long reconnectStartedMs;

    State state() { return state; }
    boolean isStreamAlive() { return streamAlive; }
    void markStreamStopped() { streamAlive = false; }
    boolean isRecovering() {
        return state == State.RECREATING_SURFACE || state == State.REATTACHING || state == State.RECONNECTING;
    }
    int generation() { return generation; }

    /** Headset sleep ({@code STOPPING} or {@code onStop}). Idempotent while already sleeping. */
    Action onSleep() {
        if (state == State.SLEEPING || state == State.EXITED) return Action.NONE;
        generation++;
        state = State.SLEEPING;
        return Action.PARK_FOR_SLEEP;
    }

    /** Stream disconnected or failed to start while Big Screen is active or asleep. */
    Action onStreamEnded(long nowMs) {
        if (state == State.EXITED) return Action.NONE;
        streamAlive = false;
        if (state == State.SLEEPING || state == State.RECREATING_SURFACE) return Action.STOP_DEAD_STREAM;
        if (state == State.RECONNECTING) {
            generation++;
            if (nowMs - reconnectStartedMs >= RECONNECT_GIVE_UP_MS) {
                state = State.EXITED;
                return Action.LEAVE;
            }
            return Action.SCHEDULE_IN_PLACE_RETRY;
        }
        // Stream ended while LIVE or REATTACHING: recreate the swapchain Surface first so the
        // new MediaCodec never configures onto a Surface still wedged by the previous codec.
        generation++;
        state = State.RECREATING_SURFACE;
        reconnectStartedMs = nowMs;
        phaseStartedMs = nowMs;
        return Action.REQUEST_SURFACE_RECREATE;
    }

    /** Headset wake ({@code READY} after {@code STOPPING} or {@code onStart} on running session). */
    Action onWake(long nowMs) {
        if (state != State.SLEEPING) return Action.NONE;
        generation++;
        state = State.RECREATING_SURFACE;
        reconnectStartedMs = 0L;
        phaseStartedMs = nowMs;
        return Action.REQUEST_SURFACE_RECREATE;
    }

    /** Asynchronous completion posted by the render thread after recreating the video swapchain. */
    Action onSurfaceRecreated(
            int gen, boolean surfaceValid, int renderedFrames, int reconnectBaselineFrames, long nowMs) {
        if (state != State.RECREATING_SURFACE || gen != generation) return Action.NONE;
        if (!surfaceValid) {
            generation++;
            state = State.EXITED;
            return Action.LEAVE;
        }
        if (streamAlive) {
            state = State.REATTACHING;
            phaseStartedMs = nowMs;
            baselineRenderedFrames = renderedFrames;
            return Action.REATTACH_DECODER;
        }
        return enterReconnecting(nowMs, false, reconnectBaselineFrames);
    }

    /** Decoder rejected live restart on the fresh surface; escalate to in-place reconnect. */
    Action onReattachFailed(long nowMs, int reconnectBaselineFrames) {
        if (state != State.REATTACHING) return Action.NONE;
        streamAlive = false;
        return enterReconnecting(nowMs, true, reconnectBaselineFrames);
    }

    /** Periodic 100 ms tick while reattaching or reconnecting in-place. */
    Action onTick(
            int gen, int renderedFrames, int reconnectBaselineFrames, long nowMs, boolean streamConnected) {
        if (gen != generation) return Action.NONE;
        if (state == State.REATTACHING) {
            if (renderedFrames > baselineRenderedFrames) {
                state = State.LIVE;
                streamAlive = true;
                return Action.RECOVERED_TO_LIVE;
            }
            if (!streamConnected || nowMs - phaseStartedMs >= REATTACH_WATCHDOG_MS) {
                return onReattachFailed(nowMs, reconnectBaselineFrames);
            }
        } else if (state == State.RECONNECTING) {
            if (streamConnected && renderedFrames > baselineRenderedFrames) {
                state = State.LIVE;
                streamAlive = true;
                return Action.RECOVERED_TO_LIVE;
            }
            if (nowMs - reconnectStartedMs >= RECONNECT_GIVE_UP_MS) {
                generation++;
                state = State.EXITED;
                return Action.LEAVE;
            }
        }
        return Action.NONE;
    }

    /** Terminal leave ({@code Back}, slim-bar {@code Exit}, or {@code onDestroy}). */
    void onLeave() {
        generation++;
        state = State.EXITED;
    }

    private Action enterReconnecting(long nowMs, boolean bumpGen, int baselineFrames) {
        if (bumpGen) generation++;
        state = State.RECONNECTING;
        if (reconnectStartedMs == 0L || bumpGen) reconnectStartedMs = nowMs;
        phaseStartedMs = nowMs;
        baselineRenderedFrames = baselineFrames;
        return Action.START_IN_PLACE_RECONNECT;
    }
}
