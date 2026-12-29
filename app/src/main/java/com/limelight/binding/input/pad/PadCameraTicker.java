package com.limelight.binding.input.pad;

import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;

/**
 * Runs an {@link PadTouchZoneHandler.AimForwarder}'s camera stick between touch events. There is one for each
 * forwarder, however many fingers and views aim with it, and it keeps its own pace: a view that restarted the wait
 * with every touch event would never let the stick go while another finger moves.
 */
final class PadCameraTicker implements Runnable {
    /** Fine enough that a turn eases off evenly in games up to 120 fps. */
    private static final int TICK_MS = 8;

    private final Handler handler = new Handler(Looper.getMainLooper());
    private final PadTouchZoneHandler.AimForwarder aim;
    private long lastNs;
    private boolean running;

    private PadCameraTicker(PadTouchZoneHandler.AimForwarder aim) {
        this.aim = aim;
    }

    static void drive(PadTouchZoneHandler.AimForwarder aim) {
        aim.setTicker(new PadCameraTicker(aim)::pushed);
    }

    /** The stick was pushed just now: time without a movement counts from here. */
    private void pushed() {
        lastNs = SystemClock.elapsedRealtimeNanos();
        if (running) return;
        running = true;
        handler.postDelayed(this, TICK_MS);
    }

    @Override
    public void run() {
        long now = SystemClock.elapsedRealtimeNanos();
        long elapsed = now - lastNs;
        lastNs = now;
        running = aim.tickDecay(elapsed);
        if (running) handler.postDelayed(this, TICK_MS);
    }
}
