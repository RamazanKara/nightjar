/** A foreground library visit can spend one quiet moment checking the selected PC. */
package com.limelight.ui;

import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.MotionEvent;
import android.view.ViewTreeObserver;

import com.limelight.nvstream.AutoRateCheck;

public abstract class RateCheckPage extends NightjarActivity {
    private static final long QUIET_MS = 600;
    private final Handler timer = new Handler(Looper.getMainLooper());
    private final ViewTreeObserver.OnScrollChangedListener scrolling = this::rateInput;
    private final ViewTreeObserver.OnGlobalFocusChangeListener moving = (from, to) -> rateInput();
    private boolean visiting, touching, pending;
    private long readyAt;
    private AutoRateCheck check;

    protected abstract boolean checkSelectedPc(AutoRateCheck candidate);

    private final Runnable idle = this::whenQuiet;

    private void whenQuiet() {
        pending = false;
        if (!visiting || touching || !hasWindowFocus() || isFinishing() || hasBlockingOverlay() || check != null) return;
        if (SystemClock.uptimeMillis() < readyAt) {
            rateTargetReady();
            return;
        }
        AutoRateCheck candidate = new AutoRateCheck();
        if (checkSelectedPc(candidate)) check = candidate;
    }

    /** A slow first PC response can arrive after the initial timer. Polls never reset a spent visit. */
    protected final void rateTargetReady() {
        if (visiting && !pending && !touching && check == null) {
            pending = timer.postAtTime(idle, readyAt);
        }
    }

    protected final void rateInput() {
        if (check != null) {
            check.cancel();
            return;
        }
        // A fling advances the deadline without allocating a new callback per frame.
        readyAt = SystemClock.uptimeMillis() + QUIET_MS;
        rateTargetReady();
    }

    @Override void setBlockingOverlay(boolean open) {
        super.setBlockingOverlay(open);
        rateInput();
    }

    @Override public boolean dispatchGenericMotionEvent(MotionEvent event) {
        rateInput();
        return super.dispatchGenericMotionEvent(event);
    }

    @Override public boolean dispatchTouchEvent(MotionEvent event) {
        int action = event.getActionMasked();
        touching = action != MotionEvent.ACTION_UP && action != MotionEvent.ACTION_CANCEL;
        rateInput();
        return super.dispatchTouchEvent(event);
    }

    @Override public void onWindowFocusChanged(boolean focused) {
        super.onWindowFocusChanged(focused);
        touching = false;
        rateInput();
    }

    @Override protected void onResume() {
        super.onResume();
        visiting = true;
        ViewTreeObserver tree = getWindow().getDecorView().getViewTreeObserver();
        tree.addOnScrollChangedListener(scrolling);
        tree.addOnGlobalFocusChangeListener(moving);
        rateInput();
    }

    @Override protected void onPause() {
        visiting = false;
        touching = pending = false;
        timer.removeCallbacks(idle);
        ViewTreeObserver tree = getWindow().getDecorView().getViewTreeObserver();
        tree.removeOnScrollChangedListener(scrolling);
        tree.removeOnGlobalFocusChangeListener(moving);
        if (check != null) check.cancel();
        check = null;
        super.onPause();
    }
}
