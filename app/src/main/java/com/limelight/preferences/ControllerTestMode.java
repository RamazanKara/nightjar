/**
 * Whom a held button of a controller belongs to on the test page: the test, the page, or nobody, because it was down when a test
 * began or ended. Holding Back for a second is the way out with a controller, and shows how far it has come.
 */
package com.limelight.preferences;

import android.os.Handler;
import android.os.SystemClock;
import android.view.KeyEvent;
import android.view.View;

import com.google.android.material.progressindicator.LinearProgressIndicator;

import java.util.HashSet;
import java.util.Set;
import java.util.function.BooleanSupplier;

final class ControllerTestMode {
    /** Opens the page with its test running. That test's end leads back to where it was started. */
    static final String EXTRA_NOW = "test_now";

    private static final long HOLD_MS = 1000, FRAME_MS = 16;
    /** A button that is stuck, or a stick that drifts far, may not keep the page for good. */
    private static final long SETTLE_MS = 3000;

    private final Handler handler;
    private final LinearProgressIndicator bar;
    private final BooleanSupplier axesAtRest;
    private final Runnable heldLongEnough;
    private final Set<Long> held = new HashSet<>(), spent = new HashSet<>();
    private boolean testing, backHeld;
    private long backSince;
    private Runnable leave;
    private long leavingSince;

    private final Runnable frame = this::showHold;
    private final Runnable settle = this::leaveIfReleased;

    ControllerTestMode(Handler handler, LinearProgressIndicator bar, BooleanSupplier axesAtRest, Runnable heldLongEnough) {
        this.handler = handler;
        this.bar = bar;
        this.axesAtRest = axesAtRest;
        this.heldLongEnough = heldLongEnough;
        bar.setMax((int) HOLD_MS);
    }

    /** Whether the page or its test may use this key of a controller; not if its press began before the last {@link #turn}. */
    boolean takes(KeyEvent event) {
        long key = (long) event.getDeviceId() << 32 | event.getKeyCode();
        if (event.getAction() != KeyEvent.ACTION_DOWN) {
            held.remove(key);
            boolean mine = !spent.remove(key);
            leaveIfReleased();
            return mine && leave == null;
        }
        if (event.getRepeatCount() == 0) {
            held.add(key);
            spent.remove(key);
        }
        return leave == null && held.contains(key) && !spent.contains(key);
    }

    /** Back went down or up on the controller in use. */
    void back(boolean down) {
        if (down == backHeld) return;
        backHeld = down;
        backSince = SystemClock.uptimeMillis();
        handler.removeCallbacks(frame);
        if (down && leave == null) showHold();
        else bar.setProgressCompat(0, false);
        bar.setVisibility(testing || down && leave == null ? View.VISIBLE : View.INVISIBLE);
        leaveIfReleased();
    }

    private void showHold() {
        long lasted = SystemClock.uptimeMillis() - backSince;
        bar.setProgressCompat((int) Math.min(lasted, HOLD_MS), false);
        if (lasted < HOLD_MS) handler.postDelayed(frame, Math.min(FRAME_MS, HOLD_MS - lasted));
        else heldLongEnough.run();
    }

    /** A test begins or ends: what is held now belongs to neither side of it. */
    void turn(boolean testing) {
        this.testing = testing;
        spent.addAll(held);
        handler.removeCallbacks(frame);
        bar.setProgressCompat(0, false);
        bar.setVisibility(testing ? View.VISIBLE : View.INVISIBLE);
    }

    /** Runs {@code action} once everything is let go: the release would otherwise go Back on the screen behind this one. */
    void leaveWhenReleased(Runnable action) {
        leave = action;
        leavingSince = SystemClock.uptimeMillis();
        handler.postDelayed(settle, SETTLE_MS);
        leaveIfReleased();
    }

    /** The sticks, triggers or a USB controller moved. */
    void leaveIfReleased() {
        if (leave == null || backHeld) return;
        boolean late = SystemClock.uptimeMillis() - leavingSince >= SETTLE_MS;
        if (!late && !(held.isEmpty() && axesAtRest.getAsBoolean())) return;
        Runnable action = leave;
        forget();
        action.run();
    }

    /** The controller is gone, or the page: its releases never arrive here. */
    void gone() {
        Runnable action = leave;
        forget();
        if (action != null) action.run();
    }

    private void forget() {
        held.clear();
        spent.clear();
        backHeld = false;
        leave = null;
        handler.removeCallbacks(frame);
        handler.removeCallbacks(settle);
        bar.setProgressCompat(0, false);
    }

    boolean leaving() {
        return leave != null;
    }
}
