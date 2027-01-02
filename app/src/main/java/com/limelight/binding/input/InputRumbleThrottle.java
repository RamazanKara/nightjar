/**
 * Keeps gamepad rumble calls rare on TVs with Android 14, whose input service aborts under frequent
 * InputDevice vibration and takes the whole system down with it. The race is in Android's own code
 * (fixed in Android 15): first seen on TCL televisions, then on a Homatics box.
 *
 * <p>Ported from pabragin/moonlight-tcl e76cfde4 (Pavel Bragin, GPL-3.0): a motor level is sent only
 * when it starts, stops or changes by about 6 %, at most ten times a second, and the newest level is
 * always the one delivered.
 */
package com.limelight.binding.input;

import android.content.Context;
import android.content.pm.PackageManager;
import android.os.Build;

public final class InputRumbleThrottle {
    private static final int ANDROID_14_SDK = 34;
    static final long MIN_INTERVAL_MS = 100;
    static final long ONE_SHOT_MS = 60_000;
    private static final long REFRESH_MS = ONE_SHOT_MS - 1_000;
    static final int MIN_DELTA = 0x1000;

    private static final long NEVER = Long.MIN_VALUE / 4;

    private boolean pending;
    private boolean pendingTriggersMatter;
    private short pendingLow, pendingHigh, pendingLeft, pendingRight;
    private short sentLow, sentHigh, sentLeft, sentRight;
    private long sentAtMs = NEVER;

    /** True for a television or TV box running Android 14 (API 34), whoever made it. */
    static boolean throttlesTvRumble(int sdkInt, boolean television) {
        return sdkInt == ANDROID_14_SDK && television;
    }

    /** True when {@code context} runs on a television or TV box with Android 14 (API 34). */
    public static boolean isAndroid14Tv(Context context) {
        if (context == null) {
            return false;
        }
        PackageManager packageManager = context.getPackageManager();
        return packageManager != null && throttlesTvRumble(
                Build.VERSION.SDK_INT,
                packageManager.hasSystemFeature(PackageManager.FEATURE_TELEVISION)
                        || packageManager.hasSystemFeature(PackageManager.FEATURE_LEANBACK));
    }

    /** Whether two motor levels differ enough to be worth another input-service call. */
    static boolean changeWorthSending(short requested, short sent) {
        int req = requested & 0xFFFF;
        int cur = sent & 0xFFFF;
        if (req == cur) {
            return false;
        }
        if (req == 0 || cur == 0) {
            return true;
        }
        return Math.abs(req - cur) >= MIN_DELTA;
    }

    /** Records the newest desired motor levels; the latest offer always replaces an undelivered one. */
    void offer(short low, short high, short left, short right, boolean triggersMatter) {
        pendingLow = low;
        pendingHigh = high;
        pendingLeft = left;
        pendingRight = right;
        pendingTriggersMatter = triggersMatter;
        pending = true;
    }

    /**
     * How long until the pending levels may be sent: 0 now, a positive delay in milliseconds, or -1
     * when there is nothing worth sending (already delivered or within {@link #MIN_DELTA}).
     */
    long readyAt(long nowMs) {
        if (!pending) {
            return -1;
        }
        boolean worth = changeWorthSending(pendingLow, sentLow)
                || changeWorthSending(pendingHigh, sentHigh)
                || (pendingTriggersMatter && (changeWorthSending(pendingLeft, sentLeft)
                        || changeWorthSending(pendingRight, sentRight)));
        // Renew only on a continuing request. Never schedule a restart after the host goes quiet.
        boolean running = pendingLow != 0 || pendingHigh != 0
                || (pendingTriggersMatter && (pendingLeft != 0 || pendingRight != 0));
        if (!worth && !(running && nowMs - sentAtMs >= REFRESH_MS)) {
            return -1;
        }
        long wait = MIN_INTERVAL_MS - (nowMs - sentAtMs);
        return wait > 0 ? wait : 0;
    }

    short pendingLow() {
        return pendingLow;
    }

    short pendingHigh() {
        return pendingHigh;
    }

    short pendingLeft() {
        return pendingLeft;
    }

    short pendingRight() {
        return pendingRight;
    }

    boolean pendingTriggersMatter() {
        return pendingTriggersMatter;
    }

    void markSent(long nowMs) {
        sentLow = pendingLow;
        sentHigh = pendingHigh;
        sentLeft = pendingLeft;
        sentRight = pendingRight;
        sentAtMs = nowMs;
        pending = false;
    }

    /** The motors were cancelled directly (pause, removal): the next level starts from zero. */
    void reset() {
        sentLow = sentHigh = sentLeft = sentRight = 0;
        sentAtMs = NEVER;
        pending = false;
    }

    void clearPending() {
        pending = false;
    }
}
