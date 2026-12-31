/** A camera for the tests of what is offered only where there is one. */
package com.limelight;

import android.content.Context;
import android.content.pm.PackageManager;
import android.hardware.camera2.CameraManager;

import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.shadows.ShadowCameraCharacteristics;
import org.robolectric.shadows.ShadowCameraManager;

public final class TestCamera {
    private TestCamera() {
    }

    /** The device says it can have a camera, and has one. */
    public static void plugIn() {
        possible();
        shadow().addCamera("0", ShadowCameraCharacteristics.newCameraCharacteristics());
    }

    /** As {@link #plugIn()}, on a device that may have one from before. */
    public static void plugInAgain() {
        unplug();
        plugIn();
    }

    /** No camera, whether there was one or not. */
    public static void unplug() {
        Shadows.shadowOf(RuntimeEnvironment.getApplication().getPackageManager()).setSystemFeature(PackageManager.FEATURE_CAMERA_ANY, false);
        try {
            shadow().removeCamera("0");
        } catch (IllegalArgumentException none) {
            // There was none.
        }
    }

    private static ShadowCameraManager shadow() {
        return Shadows.shadowOf((CameraManager) RuntimeEnvironment.getApplication().getSystemService(Context.CAMERA_SERVICE));
    }

    /** The device says it can have one, as a TV with a USB socket does. */
    public static void possible() {
        Shadows.shadowOf(RuntimeEnvironment.getApplication().getPackageManager()).setSystemFeature(PackageManager.FEATURE_CAMERA_ANY, true);
    }
}
