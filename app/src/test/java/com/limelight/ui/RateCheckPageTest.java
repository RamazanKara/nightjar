/** The quiet period starts again on input. No periodic wakeups while a page sits open. */
package com.limelight.ui;

import android.app.Application;
import android.os.Looper;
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
        int calls;
        boolean focused = true;
        @Override protected void onCreate(android.os.Bundle state) {
            setTheme(com.limelight.R.style.AppTheme);
            super.onCreate(state);
            setContentView(new android.widget.FrameLayout(this));
        }
        @Override public boolean hasWindowFocus() { return focused; }
        @Override protected boolean checkSelectedPc(AutoRateCheck candidate) {
            calls++;
            return true;
        }
    }

    private static void waitMs(long ms) {
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(ms));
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
}
