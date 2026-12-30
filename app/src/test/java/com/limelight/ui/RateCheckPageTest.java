/** The quiet period starts again on input. No periodic wakeups while a page sits open. */
package com.limelight.ui;

import android.app.Application;
import android.os.Looper;
import android.os.SystemClock;
import android.view.MotionEvent;

import com.limelight.nvstream.AutoRateCheck;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.time.Duration;

import static org.junit.Assert.assertEquals;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class)
public class RateCheckPageTest {
    public static class Library extends RateCheckPage {
        int calls, visits;
        long visitedAt;
        boolean loading;
        AutoRateCheck current;
        boolean focused = true;
        @Override protected void onCreate(android.os.Bundle state) {
            setTheme(com.limelight.R.style.AppTheme);
            super.onCreate(state);
            setContentView(new android.widget.FrameLayout(this));
        }
        @Override public boolean hasWindowFocus() { return focused; }
        @Override protected boolean checkSelectedPc(AutoRateCheck candidate) {
            visitedAt = SystemClock.uptimeMillis();
            visits++;
            if (!libraryQuiet(loading)) return false;
            current = candidate;
            calls++;
            return true;
        }
    }

    private static void waitMs(long ms) {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(ms));
    }

    // Creating a window can advance Robolectric's clock. Check the actual timer boundary.
    private static void waitUntil(long uptime) {
        waitMs(uptime - SystemClock.uptimeMillis());
    }

    @Test public void scrollingHoldingAndLeavingNeverStartBackgroundWork() {
        try (var screen = Robolectric.buildActivity(Library.class).setup().visible()) {
            Library page = screen.get();
            waitMs(500);
            page.rateInput();
            waitMs(500);
            assertEquals(0, page.calls);
            page.setBlockingOverlay(true);
            waitMs(700);
            assertEquals(0, page.calls);
            page.setBlockingOverlay(false);
            page.dispatchTouchEvent(MotionEvent.obtain(0, 0, MotionEvent.ACTION_DOWN, 0, 0, 0));
            waitMs(1000);
            assertEquals(0, page.calls);
            page.dispatchTouchEvent(MotionEvent.obtain(0, 0, MotionEvent.ACTION_UP, 0, 0, 0));
            waitMs(599);
            assertEquals(0, page.calls);
            waitMs(1);
            assertEquals(1, page.calls);
            page.rateInput();
            page.rateTargetReady();
            waitMs(120_000);
            assertEquals(1, page.calls);
            screen.pause().resume();
            page.focused = false;
            page.onWindowFocusChanged(false);
            waitMs(700);
            assertEquals(1, page.calls);
            screen.pause();
            waitMs(700);
            assertEquals(1, page.calls);
        }
    }

    @Test public void queuedAndRunningTransfersHoldOffTheWholeQuietWindow() {
        try (var screen = Robolectric.buildActivity(Library.class).setup().visible()) {
            Library page = screen.get();
            page.loading = true;
            waitMs(2400);
            assertEquals(0, page.calls);
            page.loading = false;
            page.rateTargetReady();
            waitMs(600);
            assertEquals(0, page.calls);
            waitUntil(page.visitedAt + 599);
            assertEquals(0, page.calls);
            waitMs(1);
            assertEquals(1, page.calls);
        }
    }

    @Test public void aStuckDownloadDoesNotKeepWakingThePage() {
        try (var screen = Robolectric.buildActivity(Library.class).setup().visible()) {
            Library page = screen.get();
            page.loading = true;
            waitMs(15_000);
            int visits = page.visits;
            waitMs(120_000);
            assertEquals(visits, page.visits);
            assertEquals(0, page.calls);
        }
    }

    @Test public void onlyInputAfterExpiryCanBuyOneMoreQuietCheck() {
        try (var screen = Robolectric.buildActivity(Library.class).setup().visible()) {
            Library page = screen.get();
            waitMs(600);
            assertEquals(1, page.calls);
            waitUntil(page.visitedAt + 59_999);
            page.rateInput();
            waitMs(60_000);
            page.onWindowFocusChanged(true);
            page.rateTargetReady();
            page.setBlockingOverlay(false);
            waitMs(1000);
            assertEquals(1, page.calls);
            page.rateInput();
            waitMs(599);
            assertEquals(1, page.calls);
            waitMs(1);
            assertEquals(2, page.calls);
            waitMs(120_000);
            page.rateInput();
            waitMs(1000);
            assertEquals(2, page.calls);
        }
    }

    @Test public void aGameOpenedOneSecondIntoTheHomeCheckWaitsOutTheOriginalDeadline() {
        try (var home = Robolectric.buildActivity(Library.class).setup().visible()) {
            waitMs(600);
            assertEquals(1, home.get().calls);
            // The fake worker reaches the HTTP request now, on the same clock as the page.
            org.robolectric.util.ReflectionHelpers.setStaticField(AutoRateCheck.class,
                    "nextPageCheckAt", SystemClock.uptimeMillis() + AutoRateCheck.COOLDOWN_MS);
            waitMs(1000);
            home.pause();
            try (var game = Robolectric.buildActivity(Library.class).setup().visible()) {
                waitUntil(AutoRateCheck.nextPageCheckAt() - 1);
                assertEquals(0, game.get().calls);
                waitMs(1);
                assertEquals(1, game.get().calls);
            }
        } finally {
            org.robolectric.util.ReflectionHelpers.setStaticField(AutoRateCheck.class, "nextPageCheckAt", 0L);
        }
    }

    @Test public void touchDuringTheCheckAllowsTwoSpacedRetriesAndNoMore() {
        try (var screen = Robolectric.buildActivity(Library.class).setup().visible()) {
            Library page = screen.get();
            waitMs(600);
            for (int attempt = 1; attempt <= 3; attempt++) {
                assertEquals(attempt, page.calls);
                AutoRateCheck old = page.current;
                page.dispatchTouchEvent(MotionEvent.obtain(0, 0, MotionEvent.ACTION_DOWN, 0, 0, 0));
                page.workerInterrupted(old); // Worker reports cancellation, without an answer.
                page.dispatchTouchEvent(MotionEvent.obtain(0, 0, MotionEvent.ACTION_UP, 0, 0, 0));
                waitMs(5249);
                assertEquals(attempt, page.calls);
                waitMs(1);
                page.workerInterrupted(old); // A late callback cannot cancel the replacement.
            }
            waitMs(120_000);
            assertEquals(3, page.calls);
        }
    }
}
