package com.limelight.console;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import android.app.Activity;
import android.app.Application;
import android.os.Looper;
import android.view.MotionEvent;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.ScrollView;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;

import java.time.Duration;

/**
 * Unit tests for {@link DetailSwipeDismissHelper} covering Bug #2: child-intercepted {@code ACTION_MOVE} events
 * never trap downward scrolling, upward drags at {@code scrollY == 0} never engage dismiss, and screen-space velocity
 * measurement dismisses fast downward flicks accurately while the target view translates.
 */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class)
public class DetailSwipeDismissHelperTest {
    private static MotionEvent screenEvent(long downTime, long eventTime, int action, float rawX, float rawY, float localOffsetY) {
        MotionEvent ev = MotionEvent.obtain(downTime, eventTime, action, rawX, rawY - localOffsetY, 0);
        // Simulate rawY = localY + localOffsetY by offsetting event location? In Robolectric rawY == getY() + edge offset;
        // setSource + direct MotionEvent.obtain sets getX()==getRawX() unless offsetLocation is called, so adjust cleanly.
        if (localOffsetY != 0f) {
            // Keep screen-space rawY while simulating a translated child whose local Y stays constant.
            ev.offsetLocation(0f, localOffsetY);
        }
        return ev;
    }

    @Test
    public void moveWithoutPriorDownAnchorsCleanlyInsteadOfTrappingScroll() {
        ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).setup();
        try {
            Activity activity = controller.get();
            ScrollView scroll = new ScrollView(activity);
            FrameLayout target = new FrameLayout(activity);
            DetailSwipeDismissHelper helper = new DetailSwipeDismissHelper(activity, scroll, target);

            // Simulate ACTION_MOVE arriving first because a clickable child (Play/Favourite/Synopsis) consumed ACTION_DOWN.
            MotionEvent firstMove = MotionEvent.obtain(100L, 120L, MotionEvent.ACTION_MOVE, 200f, 500f, 0);
            assertFalse("first untracked ACTION_MOVE initializes tracking and does not intercept", helper.onTouch(scroll, firstMove));
            assertEquals("target does not jump downward on intercepted first move", 0f, target.getTranslationY(), 0.01f);
            firstMove.recycle();

            // User continues scrolling upward (finger moves up -> smaller rawY) to read Synopsis below.
            MotionEvent scrollUp = MotionEvent.obtain(100L, 140L, MotionEvent.ACTION_MOVE, 200f, 410f, 0);
            assertFalse("upward finger drag (scrolling down page) is never trapped", helper.onTouch(scroll, scrollUp));
            assertEquals(0f, target.getTranslationY(), 0.01f);
            scrollUp.recycle();

            MotionEvent up = MotionEvent.obtain(100L, 160L, MotionEvent.ACTION_UP, 200f, 400f, 0);
            assertFalse(helper.onTouch(scroll, up));
            up.recycle();
            assertFalse(activity.isFinishing());
        } finally {
            controller.pause().stop().destroy();
        }
    }

    @Test
    public void fastDownwardFlickDismissesUsingScreenSpaceVelocity() {
        ActivityController<Activity> controller = Robolectric.buildActivity(Activity.class).setup();
        try {
            Activity activity = controller.get();
            ScrollView scroll = new ScrollView(activity);
            FrameLayout target = new FrameLayout(activity);
            target.layout(0, 0, 412, 915);
            DetailSwipeDismissHelper helper = new DetailSwipeDismissHelper(activity, scroll, target);

            // Short distance (< 112dp) but high downward screen-space velocity (> 900dp/s).
            MotionEvent down = screenEvent(0L, 0L, MotionEvent.ACTION_DOWN, 200f, 200f, 0f);
            assertFalse(helper.onTouch(scroll, down));
            down.recycle();

            MotionEvent m1 = screenEvent(0L, 10L, MotionEvent.ACTION_MOVE, 200f, 235f, 0f);
            assertTrue("downward drag past touch slop engages dismiss drag", helper.onTouch(scroll, m1));
            m1.recycle();

            MotionEvent m2 = screenEvent(0L, 20L, MotionEvent.ACTION_MOVE, 200f, 275f, target.getTranslationY());
            assertTrue(helper.onTouch(scroll, m2));
            m2.recycle();

            MotionEvent m3 = screenEvent(0L, 30L, MotionEvent.ACTION_MOVE, 200f, 320f, target.getTranslationY());
            assertTrue(helper.onTouch(scroll, m3));
            m3.recycle();

            MotionEvent up = screenEvent(0L, 35L, MotionEvent.ACTION_UP, 200f, 345f, target.getTranslationY());
            assertTrue(helper.onTouch(scroll, up));
            up.recycle();

            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300));
            assertTrue("fast downward flick dismisses activity cleanly", activity.isFinishing());
        } finally {
            controller.pause().stop().destroy();
        }
    }
}
