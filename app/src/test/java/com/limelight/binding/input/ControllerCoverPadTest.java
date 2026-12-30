/** A rear contact cannot replace another source's held controls or reserve another player. */
package com.limelight.binding.input;

import android.app.Activity;
import android.app.Application;

import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.preferences.PreferenceConfiguration;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 29, application = Application.class,
        shadows = ControllerPreparationTestSupport.ControllerBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class ControllerCoverPadTest {
    private static class Reports extends ControllerPreparationTestSupport.Connection {
        int[] last;
        Reports() { super(73); }

        @Override public void sendControllerInput(short slot, short mask, int buttons, byte lt, byte rt,
                                                  short lx, short ly, short rx, short ry) {
            last = new int[] {slot, mask, buttons, lt & 255, rt & 255, lx};
        }
    }

    @Test public void coverSharesPlayerOneAndReleasesIndependently() {
        try (ActivityController<Activity> activity = Robolectric.buildActivity(Activity.class).create()) {
            Reports reports = new Reports();
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.onscreenController = true;
            ControllerHandler handler = new ControllerHandler(activity.get(), reports, null, prefs);
            try {
                handler.reportCoverState(0, 0, 0);
                assertNull(reports.last);
                handler.reportCoverState(ControllerPacket.RB_FLAG, 128, 255);
                assertArrayEquals(new int[]{0, 1, ControllerPacket.RB_FLAG, 128, 255, 0}, reports.last);
                handler.reportOscState(ControllerPacket.A_FLAG, (short) 100, (short) 0,
                        (short) 0, (short) 0, (byte) 200, (byte) 0);
                assertArrayEquals(new int[]{0, 1, ControllerPacket.A_FLAG | ControllerPacket.RB_FLAG,
                        200, 255, 100}, reports.last);
                handler.reportCoverState(0, 0, 0);
                assertArrayEquals(new int[]{0, 1, ControllerPacket.A_FLAG, 200, 0, 100}, reports.last);
                handler.reportCoverState(ControllerPacket.LB_FLAG, 255, 0);
                handler.setInputEnabled(false);
                assertEquals(0, handler.coverState);
                handler.reportCoverState(ControllerPacket.RB_FLAG, 0, 255);
                assertEquals(0, handler.coverState);
            } finally {
                handler.destroy();
            }
        }
    }
}
