/**
 * Deterministic sleep/wake and "Reconnecting" state machine for {@link OpenXrBigScreenActivity}.
 *
 * <p>Pure JVM logic (zero Android framework dependency) so 5 s sleep, 60 s sleep, rapid double
 * sleep, watchdog escalation to full reconnect, and Leave after/during wake can all be proven
 * deterministically in unit tests.
 */
package com.limelight.xr;

/** Tracks Big Screen stream visual recovery across headset sleep/wake cycles. */
final class OpenXrWakeCoordinator {
    static final long RECONNECT_WATCHDOG_MS = 2500L;

    enum State {
        LIVE,
        SLEEPING,
        RECONNECTING,
        EXITED
    }

    enum Action {
        NONE,
        RECOVERED_TO_LIVE,
        ESCALATE_FULL_RECONNECT
    }

    private State state = State.LIVE;
    private int wakeGeneration;
    private int baselineRenderedFrames;
    private long wakeStartedMs;
    private boolean escalatedThisWake;

    State state() {
        return state;
    }

    boolean isReconnecting() {
        return state == State.RECONNECTING;
    }

    int wakeGeneration() {
        return wakeGeneration;
    }

    /** Called on headset sleep ({@code STOPPING} or {@code Activity.onStop}). */
    void onSleep() {
        if (state == State.EXITED) return;
        wakeGeneration++;
        escalatedThisWake = false;
        state = State.SLEEPING;
    }

    /**
     * Called when the OpenXR session wakes ({@code READY} after {@code STOPPING}) and we start
     * recreating the video swapchain + reattaching {@code MediaCodec}.
     *
     * @return the generation token for this wake attempt; stale callbacks with older tokens are ignored.
     */
    int onWakeStart(int currentRenderedFrames, long nowMs) {
        if (state == State.EXITED) return wakeGeneration;
        wakeGeneration++;
        baselineRenderedFrames = currentRenderedFrames;
        wakeStartedMs = nowMs;
        escalatedThisWake = false;
        state = State.RECONNECTING;
        return wakeGeneration;
    }

    /**
     * Called periodically while reconnecting (every ~100 ms) with the latest confirmed rendered
     * frame counter and current monotonic time.
     */
    Action onWakeTick(int generation, int currentRenderedFrames, long nowMs, boolean streamConnected) {
        if (state != State.RECONNECTING || generation != wakeGeneration) {
            return Action.NONE;
        }
        if (currentRenderedFrames > baselineRenderedFrames) {
            state = State.LIVE;
            return Action.RECOVERED_TO_LIVE;
        }
        if (!escalatedThisWake && (!streamConnected || nowMs - wakeStartedMs >= RECONNECT_WATCHDOG_MS)) {
            escalatedThisWake = true;
            return Action.ESCALATE_FULL_RECONNECT;
        }
        return Action.NONE;
    }

    /** Called when leaving Big Screen ({@code Back}, slim-bar {@code Exit}, or {@code onDestroy}). */
    void onLeave() {
        wakeGeneration++;
        state = State.EXITED;
    }
}
