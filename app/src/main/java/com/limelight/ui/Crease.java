package com.limelight.ui;

import android.app.Activity;
import android.graphics.Rect;

import androidx.core.content.ContextCompat;
import androidx.core.util.Consumer;
import androidx.window.java.layout.WindowInfoTrackerCallbackAdapter;
import androidx.window.layout.DisplayFeature;
import androidx.window.layout.FoldingFeature;
import androidx.window.layout.WindowInfoTracker;
import androidx.window.layout.WindowLayoutInfo;

/**
 * The crease of a folding screen through this window, flat or half open. A page stands on both sides of it, a question wholly on
 * one: below it, or beside it at the end of the line. {@link AdaptiveLayout} keeps a whole page on one side of a half-open fold.
 */
public final class Crease {
    /** Nothing to press stands nearer to it than this. */
    public static final int CLEAR_DP = 24;

    private final Activity activity;
    private final Runnable changed;
    private final WindowInfoTrackerCallbackAdapter tracker;
    private final Consumer<WindowLayoutInfo> listener = this::accept;
    private Rect bounds;
    private boolean halfOpen;

    public Crease(Activity activity, Runnable changed) {
        this.activity = activity;
        this.changed = changed;
        tracker = new WindowInfoTrackerCallbackAdapter(WindowInfoTracker.getOrCreate(activity));
    }

    public void start() {
        tracker.addWindowLayoutInfoListener(activity, ContextCompat.getMainExecutor(activity), listener);
    }

    public void stop() {
        tracker.removeWindowLayoutInfoListener(listener);
    }

    private void accept(WindowLayoutInfo info) {
        Rect was = bounds;
        boolean wasHalfOpen = halfOpen;
        bounds = null;
        halfOpen = false;
        for (DisplayFeature feature : info.getDisplayFeatures()) {
            if (!(feature instanceof FoldingFeature)) continue;
            bounds = new Rect(feature.getBounds());
            halfOpen = ((FoldingFeature) feature).getState() == FoldingFeature.State.HALF_OPENED;
        }
        if (!java.util.Objects.equals(was, bounds) || wasHalfOpen != halfOpen) changed.run();
    }

    /** In the window's pixels; null on a screen without one. */
    public Rect bounds() {
        return bounds;
    }

    public boolean halfOpen() {
        return halfOpen;
    }

    /** The two sides of it in {@code within}, the one read first in front; one alone without a crease in there. */
    public static Rect[] sides(Rect within, Rect crease, int clear, boolean rtl) {
        if (crease == null || !Rect.intersects(within, new Rect(crease.left - 1, crease.top - 1, crease.right + 1, crease.bottom + 1))) {
            return new Rect[] {within};
        }
        if (crease.height() >= crease.width()) {
            Rect left = new Rect(within.left, within.top, crease.left - clear, within.bottom);
            Rect right = new Rect(crease.right + clear, within.top, within.right, within.bottom);
            return rtl ? new Rect[] {right, left} : new Rect[] {left, right};
        }
        return new Rect[] {new Rect(within.left, within.top, within.right, crease.top - clear),
                new Rect(within.left, crease.bottom + clear, within.right, within.bottom)};
    }
}
