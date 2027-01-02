/** How many vibrators Android offers for every controller in a test: none unless it says otherwise. */
package com.limelight.binding.input;

import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.annotation.Resetter;

@Implements(className = "android.hardware.input.InputDeviceVibratorManager")
public class ControllerMotors {
    public static int offered;
    public static int cancelCalls;

    /** Would ask Android's input service, which isn't there in a test. */
    @Implementation protected void initializeVibrators() {}

    @Implementation protected int[] getVibratorIds() {
        int[] ids = new int[offered];
        for (int i = 0; i < ids.length; i++) ids[i] = i;
        return ids;
    }

    @Implementation protected void cancel() {
        cancelCalls++;
    }

    @Resetter public static void reset() {
        offered = 0;
        cancelCalls = 0;
    }
}
