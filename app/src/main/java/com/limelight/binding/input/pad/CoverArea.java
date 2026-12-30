/** Observe the presentable rear area without moving the foreground activity to it. */
package com.limelight.binding.input.pad;

import android.app.Activity;
import android.os.Build;
import android.view.Display;
import android.view.InputDevice;

import androidx.core.content.ContextCompat;
import androidx.core.util.Consumer;
import androidx.window.area.WindowAreaCapability;
import androidx.window.area.WindowAreaController;
import androidx.window.area.WindowAreaInfo;
import androidx.window.java.area.WindowAreaControllerCallbackAdapter;

import java.util.List;

@androidx.annotation.OptIn(markerClass = androidx.window.core.ExperimentalWindowApi.class)
public final class CoverArea {
    private WindowAreaControllerCallbackAdapter api;
    private WindowAreaInfo available;
    private CoverRearm.Status status = CoverRearm.Status.UNKNOWN;

    CoverRearm.Status status() { return status; }
    private Consumer<List<WindowAreaInfo>> listener;

    public void watch(Activity activity, Runnable changed) {
        if (Build.VERSION.SDK_INT < 34 || api != null) return;
        try {
            api = new WindowAreaControllerCallbackAdapter(WindowAreaController.getOrCreate());
            listener = areas -> {
                if (api == null || activity.isDestroyed()) return;
                available = null;
                status = CoverRearm.Status.UNKNOWN;
                for (WindowAreaInfo area : areas) {
                    if (area.getType() != WindowAreaInfo.Type.TYPE_REAR_FACING) continue;
                    WindowAreaCapability.Status current = area.getCapability(
                            WindowAreaCapability.Operation.OPERATION_PRESENT_ON_AREA).getStatus();
                    if (current == WindowAreaCapability.Status.WINDOW_AREA_STATUS_AVAILABLE) {
                        status = CoverRearm.Status.AVAILABLE;
                        if (Build.VERSION.SDK_INT < 37 || hasSecondaryTouchscreen()) available = area;
                    } else if (current == WindowAreaCapability.Status.WINDOW_AREA_STATUS_UNAVAILABLE) {
                        status = CoverRearm.Status.UNAVAILABLE;
                    } else if (current == WindowAreaCapability.Status.WINDOW_AREA_STATUS_ACTIVE) {
                        status = CoverRearm.Status.ACTIVE;
                    }
                    break;
                }
                changed.run();
            };
            api.addWindowAreaInfoListListener(activity.getMainExecutor(), listener);
        } catch (RuntimeException unavailable) {
            stop();
        }
    }

    // On Android 17 require an independently routed touchscreen before offering the pad.
    // Earlier releases expose only the OEM's rear presentation capability.
    @androidx.annotation.RequiresApi(37)
    private static boolean hasSecondaryTouchscreen() {
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice device = InputDevice.getDevice(id);
            if (device != null && device.supportsSource(InputDevice.SOURCE_TOUCHSCREEN)
                    && device.getAssociatedDisplayId() > Display.DEFAULT_DISPLAY) return true;
        }
        return false;
    }

    public boolean available() { return available != null; }

    void present(Activity activity, androidx.window.area.WindowAreaPresentationSessionCallback callback) {
        api.presentContentOnWindowArea(available.getToken(), activity, ContextCompat.getMainExecutor(activity), callback);
    }

    public void stop() {
        if (api != null) api.removeWindowAreaInfoListListener(listener);
        api = null;
        available = null;
    }
}
