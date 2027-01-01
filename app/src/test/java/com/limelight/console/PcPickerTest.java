package com.limelight.console;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

import android.app.Activity;
import android.app.Application;
import android.os.Bundle;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.TextView;

import com.limelight.R;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

/** The button that names the PC. Its row hands out the width, so another name has to ask for the room it needs. */
@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, application = Application.class, qualifiers = "w960dp-h540dp-land-television-night-xhdpi")
public class PcPickerTest {
    /** An activity in the app's look. */
    public static class Screen extends Activity {
        @Override
        protected void onCreate(Bundle state) {
            setTheme(R.style.AppTheme);
            super.onCreate(state);
        }
    }

    private static HomeModel.HostCard pc(String name) {
        return new HomeModel.HostCard("pc", name, HomeModel.HostLine.GAMES, 0, true);
    }

    private static void layOut(View frame) {
        frame.measure(View.MeasureSpec.makeMeasureSpec(1920, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY));
        frame.layout(0, 0, 1920, 1080);
    }

    @Test
    public void anotherPcsLongerNameIsShownWhole() {
        try (var controller = Robolectric.buildActivity(Screen.class).setup()) {
            FrameLayout frame = new FrameLayout(controller.get());
            View picker = controller.get().getLayoutInflater().inflate(R.layout.view_shell_pc, frame, false);
            frame.addView(picker);
            PcPicker.show(picker, pc("PC"), false, null);
            layOut(frame);
            int before = picker.getWidth();

            PcPicker.show(picker, pc("Living room"), false, null);
            layOut(frame);
            TextView name = picker.findViewById(R.id.home_pc_name);
            assertEquals("Living room", name.getText().toString());
            assertTrue("it grew from " + before + " to " + picker.getWidth(), picker.getWidth() > before);
            assertEquals("no letter is cut off", 0, name.getLayout().getEllipsisCount(0));
        }
    }
}
