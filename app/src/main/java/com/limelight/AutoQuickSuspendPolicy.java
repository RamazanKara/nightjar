package com.limelight;

/**
 * Pure decision rules for Android console-style Automatic Quick Suspend on device sleep and
 * unlock-gated resume on wake. Keeps screen-off gating, sleep recovery override, and lock-screen
 * deferral unit-testable without Android system services or network calls.
 */
public final class AutoQuickSuspendPolicy {
    /** Maximum time the background stop thread waits for an in-flight sleep-suspend before closing ENet. */
    public static final long STOP_WAIT_MS = 1_500L;

    private AutoQuickSuspendPolicy() {}

    /**
     * Whether an active stream should automatically send Quick Suspend as the device goes to sleep.
     * Pressing Home or switching apps keeps {@code isInteractive} true and never triggers a suspend.
     */
    public static boolean shouldAutoSuspend(
            boolean settingOn,
            boolean connected,
            boolean finishing,
            boolean isStreamRole,
            boolean quickSuspendOffered,
            boolean alreadyPaused,
            boolean isInteractive,
            boolean inPip) {
        return settingOn
                && connected
                && !finishing
                && isStreamRole
                && quickSuspendOffered
                && !alreadyPaused
                && !isInteractive
                && !inPip;
    }

    /**
     * Whether a stopped stream should stay alive for resume across sleep. An auto-suspended stream
     * always survives sleep and reconnects on unlock even when general Auto-reconnect is off.
     */
    public static boolean keepsStreamAliveAcrossSleep(boolean autoReconnect, boolean autoSuspendedForSleep) {
        return autoReconnect || autoSuspendedForSleep;
    }

    /**
     * Whether reconnecting or unfreezing an auto-suspended stream must wait until the lock screen
     * is dismissed ({@code ACTION_USER_PRESENT}), preventing wake-ups when peeking notifications.
     */
    public static boolean shouldDeferResumeForKeyguard(boolean autoSuspendedForSleep, boolean keyguardLocked) {
        return autoSuspendedForSleep && keyguardLocked;
    }
}
