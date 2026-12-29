package com.limelight.binding.input.pad;

import android.view.View;

/**
 * Shared drag-aim lifecycle helper for {@link PadControlView} and {@link PadCustomButtonView}: hands a held button's
 * finger, in frame coordinates, to {@link PadTouchZoneHandler.AimForwarder}.
 */
final class PadDragAimHelper {
    private final View host;
    private final float density;
    private PadTouchZoneHandler.AimForwarder aimForwarder;
    private int aimToken;
    private Runnable prepareAim;
    private boolean aimingActive;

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
        if (prepareAim != null) prepareAim.run();
        aimingActive = aimForwarder.begin(aimToken, host.getLeft() + localX, host.getTop() + localY);
        return aimingActive;
    }

    void move(float localX, float localY, long eventTimeNs, boolean historical) {
        if (!aimingActive || aimForwarder == null) return;
        aimForwarder.move(aimToken, host.getLeft() + localX, host.getTop() + localY,
                eventTimeNs, density, historical);
    }

    void end() {
        if (!aimingActive || aimForwarder == null) return;
        aimForwarder.end(aimToken);
        aimingActive = false;
    }

    /** Ends the aim, and the turn it may have left behind. */
    void cancel() {
        if (aimForwarder != null) aimForwarder.cancel(aimToken);
        aimingActive = false;
    }
}
