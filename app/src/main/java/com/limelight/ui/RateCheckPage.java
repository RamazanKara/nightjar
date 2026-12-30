/** Check after the library settles. Retry cancelled work and refresh an expired answer only on input. */
package com.limelight.ui;

import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.MotionEvent;
import android.view.ViewTreeObserver;

import com.limelight.nvstream.AutoRateCheck;

public abstract class RateCheckPage extends NightjarActivity {
    private static final long QUIET_MS = 600;
    private static final long FRESH_MS = 60_000;
    private static final int MAX_RETRIES = 2;
    // A long download is a reason to skip a page check. Never keep waking an unattended TV.
    private static final long MAX_LOAD_MS = 10_000;
    private final Handler timer = new Handler(Looper.getMainLooper());
    private final ViewTreeObserver.OnScrollChangedListener scrolling = this::activityChanged;
    private final ViewTreeObserver.OnGlobalFocusChangeListener moving = (from, to) -> activityChanged();
    private boolean visiting, touching, pending;
    private boolean repeated, loading;
    private long readyAt, expiresAt, loadingUntil, retryAt;
    private int retries;
    private final java.util.function.Consumer<AutoRateCheck> interrupted =
            job -> timer.post(() -> workerInterrupted(job));
    private AutoRateCheck check;

    protected abstract boolean checkSelectedPc(AutoRateCheck candidate);

    private final Runnable idle = this::whenQuiet;

    private void whenQuiet() {
        pending = false;
        if (!visiting || touching || !hasWindowFocus() || isFinishing() || hasBlockingOverlay() || check != null) return;
        readyAt = Math.max(readyAt, AutoRateCheck.nextPageCheckAt());
        if (SystemClock.uptimeMillis() < readyAt) {
            rateTargetReady();
            return;
        }
        AutoRateCheck candidate = new AutoRateCheck(interrupted);
        if (checkSelectedPc(candidate)) {
            check = candidate;
            expiresAt = SystemClock.uptimeMillis() + FRESH_MS;
        }
    }

    /** Only the worker that actually stopped without an answer may give back this visit. */
    final void workerInterrupted(AutoRateCheck job) {
        if (!visiting || check != job || retries >= MAX_RETRIES) return;
        retries++;
        check = null;
        retryAt = SystemClock.uptimeMillis() + AutoRateCheck.COOLDOWN_MS;
        activityChanged();
    }

    /** A slow first PC response can arrive after the initial timer. Polls never reset a spent visit. */
    protected final void rateTargetReady() {
        if (visiting && !pending && !touching && check == null) {
            pending = timer.postAtTime(idle, readyAt);
        }
    }

    /** Called at the quiet deadline, never from the click path. Count a full quiet window
     * from when the last queued cover or app list has finished. */
    protected final boolean libraryQuiet(boolean busy) {
        if (!busy && !loading) return true;
        loading = busy;
        long now = SystemClock.uptimeMillis();
        if (now < loadingUntil) {
            readyAt = now + QUIET_MS;
            rateTargetReady();
        }
        return false;
    }

    protected final void rateInput() {
        if (check != null && !repeated && SystemClock.uptimeMillis() >= expiresAt) {
            check.cancel();
            check = null;
            repeated = true;
        }
        activityChanged();
    }

    private void activityChanged() {
        if (check != null) {
            check.cancel();
            return;
        }
        // A fling advances the deadline without allocating a new callback per frame.
        readyAt = Math.max(retryAt, SystemClock.uptimeMillis() + QUIET_MS);
        loadingUntil = readyAt + MAX_LOAD_MS;
        rateTargetReady();
    }

    @Override void setBlockingOverlay(boolean open) {
        super.setBlockingOverlay(open);
        activityChanged();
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
        activityChanged();
    }

    @Override protected void onResume() {
        super.onResume();
        visiting = true;
        ViewTreeObserver tree = getWindow().getDecorView().getViewTreeObserver();
        tree.addOnScrollChangedListener(scrolling);
        tree.addOnGlobalFocusChangeListener(moving);
        activityChanged();
    }

    @Override protected void onPause() {
        visiting = false;
        touching = pending = repeated = loading = false;
        retries = 0;
        retryAt = 0;
        timer.removeCallbacks(idle);
        ViewTreeObserver tree = getWindow().getDecorView().getViewTreeObserver();
        tree.removeOnScrollChangedListener(scrolling);
        tree.removeOnGlobalFocusChangeListener(moving);
        if (check != null) check.cancel();
        check = null;
        super.onPause();
    }
}
