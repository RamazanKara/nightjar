package com.limelight.console;

import android.app.Activity;
import android.view.MotionEvent;
import android.view.VelocityTracker;
import android.view.View;
import android.view.ViewConfiguration;
import android.widget.ScrollView;

import com.limelight.ui.Motion;
import com.limelight.ui.Springs;

/**
 * Interactive swipe-down-to-dismiss helper for portrait Game Detail screens.
 * Engages only when the vertical {@link ScrollView} rests at {@code scrollY == 0} and the user drags downward
 * past touch slop; tracks finger movement smoothly in screen coordinates and either dismisses the activity or
 * springs back via {@link Springs.Kind#SHEET}, respecting {@link Motion#reduced(android.content.Context)}.
 */
final class DetailSwipeDismissHelper implements View.OnTouchListener {
    private static final float DISMISS_DISTANCE_DP = 112f;
    private static final float DISMISS_VELOCITY_DP_S = 900f;
    private static final float DRAG_RESISTANCE = 0.72f;

    private final Activity activity;
    private final ScrollView scroll;
    private final View target;
    private final float touchSlop;
    private final float dismissDistancePx;
    private final float dismissVelocityPx;

    private VelocityTracker velocity;
    private float startX;
    private float startY;
    private boolean tracking;
    private boolean dragging;

    DetailSwipeDismissHelper(Activity activity, ScrollView scroll, View target) {
        this.activity = activity;
        this.scroll = scroll;
        this.target = target;
        float density = activity.getResources().getDisplayMetrics().density;
        touchSlop = ViewConfiguration.get(activity).getScaledTouchSlop();
        dismissDistancePx = DISMISS_DISTANCE_DP * density;
        dismissVelocityPx = DISMISS_VELOCITY_DP_S * density;
    }

    /** Installs swipe-down-to-dismiss on {@code scroll}, translating {@code target} during a downward pull. */
    static void attach(Activity activity, ScrollView scroll, View target) {
        if (activity == null || scroll == null || target == null) return;
        scroll.setOnTouchListener(new DetailSwipeDismissHelper(activity, scroll, target));
    }

    @Override
    public boolean onTouch(View v, MotionEvent event) {
        if (scroll.getScrollY() > 0 && !dragging) {
            tracking = false;
            recycleVelocity();
            return false;
        }
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
                beginTracking(event);
                return false;
            case MotionEvent.ACTION_MOVE: {
                if (!dragging) {
                    if (!tracking) {
                        // Intercepted mid-gesture from a clickable child (Play/Favourite/Synopsis) or just reached scrollY == 0:
                        // anchor start coordinates cleanly on this event instead of trapping downward scrolling.
                        beginTracking(event);
                        return false;
                    }
                    addScreenMovement(event);
                    float dx = event.getRawX() - startX;
                    float dy = event.getRawY() - startY;
                    if (scroll.getScrollY() == 0 && dy > touchSlop && dy > Math.abs(dx) * 1.25f) {
                        dragging = true;
                        Springs.cancelTranslationY(target);
                        startY = event.getRawY();
                    } else {
                        return false;
                    }
                } else {
                    addScreenMovement(event);
                }
                float pull = Math.max(0f, (event.getRawY() - startY) * DRAG_RESISTANCE);
                target.setTranslationY(pull);
                float progress = Math.min(1f, pull / (dismissDistancePx * 1.6f));
                target.setAlpha(1f - progress * 0.28f);
                return true;
            }
            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_CANCEL: {
                tracking = false;
                if (!dragging) {
                    recycleVelocity();
                    return false;
                }
                dragging = false;
                addScreenMovement(event);
                float vy = 0f;
                if (velocity != null) {
                    velocity.computeCurrentVelocity(1000);
                    vy = velocity.getYVelocity();
                }
                recycleVelocity();
                boolean shouldDismiss = event.getActionMasked() == MotionEvent.ACTION_UP
                        && (target.getTranslationY() >= dismissDistancePx || vy >= dismissVelocityPx);
                if (shouldDismiss) {
                    // With its cover on the way back the page only fades: the cover leaves from under the finger.
                    if (Motion.reduced(activity) || activity instanceof GameDetailActivity && ((GameDetailActivity) activity).coverGoesBack()) {
                        activity.finish();
                    } else {
                        target.animate()
                                .translationY(Math.max(target.getHeight() * 0.45f, dismissDistancePx * 2f))
                                .alpha(0f)
                                .setDuration(140)
                                .withEndAction(activity::finish)
                                .start();
                    }
                } else {
                    target.setAlpha(1f);
                    Springs.translationY(target, 0f, Springs.Kind.SHEET);
                }
                return true;
            }
            default:
                return false;
        }
    }

    private void beginTracking(MotionEvent event) {
        startX = event.getRawX();
        startY = event.getRawY();
        tracking = true;
        dragging = false;
        recycleVelocity();
        velocity = VelocityTracker.obtain();
        addScreenMovement(event);
    }

    /** Feeds screen-space coordinates into VelocityTracker so translating {@code target} never attenuates flick speed. */
    private void addScreenMovement(MotionEvent event) {
        if (velocity == null) return;
        MotionEvent screenEvent = MotionEvent.obtain(event);
        try {
            screenEvent.offsetLocation(event.getRawX() - event.getX(), event.getRawY() - event.getY());
            velocity.addMovement(screenEvent);
        } finally {
            screenEvent.recycle();
        }
    }

    private void recycleVelocity() {
        if (velocity != null) {
            velocity.recycle();
            velocity = null;
        }
    }
}
