/** Controllers without any light of their own: the input service a test lacks would have to list them. */
package com.limelight.binding.input;

import android.hardware.lights.Light;

import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;

import java.util.Collections;
import java.util.List;

@Implements(className = "android.hardware.input.InputDeviceLightsManager")
public class ControllerLights {
    @Implementation protected List<Light> getLights() {
        return Collections.emptyList();
    }
}
