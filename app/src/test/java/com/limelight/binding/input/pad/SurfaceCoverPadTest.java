/** A cancelled touch stays released even if the presentation later receives the rest of the gesture. */
package com.limelight.binding.input.pad;

import android.app.Activity;
import android.app.Application;
import android.view.MotionEvent;
import android.view.View;

import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;

import java.util.ArrayList;
import java.util.List;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 30, application = Application.class, qualifiers = "w400dp-h800dp-port")
public class SurfaceCoverPadTest {
    private static void send(View view, int action) {
        MotionEvent event = MotionEvent.obtain(0, 10, action, 100, 100, 0);
        try {
            assertTrue(view.dispatchTouchEvent(event));
        } finally {
            event.recycle();
        }
    }

    @Test public void cancelFocusLossAndDetachEachEndTheTrigger() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).setup()) {
            Activity host = activity.get();
            boolean[] active = {true};
            List<Integer> reports = new ArrayList<>();
            CoverView view = new CoverView(host, host.getWindow().getDecorView().getDisplay(), new CoverPad(null),
                    (buttons, lt, rt) -> reports.add(rt), new PreferenceConfiguration(), () -> active[0]);
            host.setContentView(view);
            view.layout(0, 0, 400, 800);
            send(view, MotionEvent.ACTION_DOWN);
            send(view, MotionEvent.ACTION_CANCEL);
            send(view, MotionEvent.ACTION_DOWN);
            active[0] = false;
            send(view, MotionEvent.ACTION_MOVE);
            active[0] = true;
            send(view, MotionEvent.ACTION_MOVE);
            send(view, MotionEvent.ACTION_DOWN);
            host.setContentView(new View(host));
            assertEquals(List.of(255, 0, 255, 0, 0, 255, 0), reports);
        }
    }
}
