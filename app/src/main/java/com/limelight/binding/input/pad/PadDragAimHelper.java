package com.limelight.binding.input.pad;

import android.os.SystemClock;
import android.view.View;

/**
 * Shared frame-coordinate drag-aim and release-decay lifecycle helper for {@link PadControlView}
 * and {@link PadCustomButtonView}, delegating to {@link PadTouchZoneHandler.AimForwarder}.
 */
final class PadDragAimHelper {
    private static final int DECAY_TICK_MS = 16;

    private final View host;
    private final float density;
    private PadTouchZoneHandler.AimForwarder aimForwarder;
    private int aimToken;
    private Runnable prepareAim;
    private boolean aimingActive;
    private boolean decaying;
    private long decayTickNs;

    private final Runnable decayTick = new Runnable() {
        @Override
        public void run() {
            long now = SystemClock.elapsedRealtimeNanos();
            long elapsed = Math.max(1_000_000L, now - decayTickNs);
            decayTickNs = now;
            if (aimForwarder != null && aimForwarder.tickDecay(elapsed)) {
                host.postDelayed(this, DECAY_TICK_MS);
            } else {
                decaying = false;
            }
        }
    };

    PadDragAimHelper(View host, float density, PadTouchZoneHandler.AimForwarder aimForwarder, int aimToken) {
        this.host = host;
        this.density = density;
        this.aimForwarder = aimForwarder;
        this.aimToken = aimToken;
    }

    void setTarget(PadTouchZoneHandler.AimForwarder aimForwarder, int aimToken, Runnable prepareAim) {
        if (this.aimForwarder != aimForwarder || this.aimToken != aimToken) {
            cancel();
            this.aimForwarder = aimForwarder;
            this.aimToken = aimToken;
        }
        this.prepareAim = prepareAim;
    }

    void setPrepareAim(Runnable prepareAim) {
        this.prepareAim = prepareAim;
    }

    boolean isAiming() {
        return aimingActive;
    }

    boolean begin(float localX, float localY) {
        if (aimForwarder == null) return false;
        host.removeCallbacks(decayTick);
        decaying = false;
        if (prepareAim != null) prepareAim.run();
        aimingActive = aimForwarder.begin(aimToken, host.getLeft() + localX, host.getTop() + localY);
        return aimingActive;
    }

    void move(float localX, float localY, long eventTimeNs, boolean historical) {
        if (!aimingActive || aimForwarder == null) return;
        aimForwarder.move(aimToken, host.getLeft() + localX, host.getTop() + localY,
                eventTimeNs, density, historical);
        if (!historical) {
            host.removeCallbacks(decayTick);
            if (aimForwarder.needsIdleDecay()) {
                decaying = true;
                decayTickNs = SystemClock.elapsedRealtimeNanos();
                host.postDelayed(decayTick, DECAY_TICK_MS);
            } else {
                decaying = false;
            }
        }
    }

    void end() {
        if (!aimingActive || aimForwarder == null) return;
        boolean willDecay = aimForwarder.end(aimToken);
        aimingActive = false;
        host.removeCallbacks(decayTick);
        decaying = willDecay;
        if (willDecay) {
            decayTickNs = SystemClock.elapsedRealtimeNanos();
            host.postDelayed(decayTick, DECAY_TICK_MS);
        }
    }

    void cancel() {
        host.removeCallbacks(decayTick);
        if (aimForwarder != null && (aimingActive || decaying)) {
            aimForwarder.cancel(aimToken);
        }
        aimingActive = false;
        decaying = false;
    }
}
