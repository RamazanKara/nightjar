package com.limelight.binding.input.capture;

import android.annotation.TargetApi;
import android.app.Activity;
import android.content.pm.PackageManager;
import android.hardware.input.InputManager;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.View;


/**
 * Android O+ native pointer capture provider delivering relative mouse axes on the stream view.
 * Extends {@link AndroidPointerIconCaptureProvider} to retain pointer-icon hiding when native
 * pointer capture is unavailable (such as DeX or ChromeOS).
 */
@TargetApi(Build.VERSION_CODES.O)
public class AndroidNativePointerCaptureProvider extends AndroidPointerIconCaptureProvider implements InputManager.InputDeviceListener {
    private final InputManager inputManager;
    private final View targetView;
    private final boolean isChromeOs;
    private final Handler handler = new Handler(Looper.getMainLooper());
    private final Runnable recapture = () -> onInputDeviceAdded(0);

    public AndroidNativePointerCaptureProvider(Activity activity, View targetView) {
        super(activity, targetView);
        this.inputManager = activity.getSystemService(InputManager.class);
        this.targetView = targetView;
        PackageManager pm = targetView.getContext().getPackageManager();
        this.isChromeOs = pm != null && pm.hasSystemFeature("org.chromium.arc.device_management");
    }

    public static boolean isCaptureProviderSupported() {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.O;
    }

    // We only capture the pointer if we have a compatible InputDevice
    // present. This is a workaround for an Android 12 regression causing
    // incorrect mouse input when using the SPen.
    // https://github.com/moonlight-stream/moonlight-android/issues/1030
    private boolean hasCaptureCompatibleInputDevice() {
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice device = InputDevice.getDevice(id);
            if (device == null) {
                continue;
            }

            // Skip touchscreens when considering compatible capture devices.
            // Samsung devices on Android 12 will report a sec_touchpad device
            // with SOURCE_TOUCHSCREEN, SOURCE_KEYBOARD, and SOURCE_MOUSE.
            // Upon enabling pointer capture, that device will switch to
            // SOURCE_KEYBOARD and SOURCE_TOUCHPAD.
            // Only skip on non ChromeOS devices cause the ChromeOS pointer else
            // gets disabled removing relative mouse capabilities
            // on Chromebooks with touchscreens
            if (device.supportsSource(InputDevice.SOURCE_TOUCHSCREEN) && !isChromeOs && !isKeyboardWithTouchpad(device)) {
                continue;
            }

            if (device.supportsSource(InputDevice.SOURCE_MOUSE) ||
                    device.supportsSource(InputDevice.SOURCE_MOUSE_RELATIVE) ||
                    device.supportsSource(InputDevice.SOURCE_TOUCHPAD)) {
                return true;
            }
        }

        return false;
    }

    /**
     * A keyboard cover that reports itself as touchscreen, keyboard, mouse and touchpad at once. Without capture its
     * touchpad loses taps, two-finger scrolling and gestures. The Samsung device above names no touchpad here.
     * From Moonlight V+ (Yundi339, GPL-3.0), commit 10efaffc (#1117).
     */
    private static boolean isKeyboardWithTouchpad(InputDevice device) {
        return device.supportsSource(InputDevice.SOURCE_TOUCHPAD) && device.supportsSource(InputDevice.SOURCE_KEYBOARD)
                && device.supportsSource(InputDevice.SOURCE_MOUSE);
    }

    @Override
    public void showCursor() {
        super.showCursor();
        handler.removeCallbacks(recapture);

        // It is important to unregister the listener *before* releasing pointer capture,
        // because releasing pointer capture can cause an onInputDeviceChanged() callback
        // for devices with a touchpad (like a DS4 controller).
        inputManager.unregisterInputDeviceListener(this);
        targetView.releasePointerCapture();
    }

    private void requestCapture() {
        // Android 17's no-argument request converts a touchpad to SOURCE_MOUSE_RELATIVE.
        // Both TrackpadContext and native PC gestures need the individual contacts, even
        // when the pad connects after a mouse. Mice stay relative in either capture mode.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.CINNAMON_BUN) {
            targetView.requestPointerCapture(View.POINTER_CAPTURE_MODE_ABSOLUTE);
        } else {
            targetView.requestPointerCapture();
        }
    }

    @Override
    public void hideCursor() {
        super.hideCursor();

        // Listen for device events to enable/disable capture
        inputManager.registerInputDeviceListener(this, null);

        // Capture now if we have a capture-capable device
        if (hasCaptureCompatibleInputDevice()) {
            requestCapture();
        }
    }

    @Override
    public void onWindowFocusChanged(boolean focusActive) {
        handler.removeCallbacks(recapture);
        // NB: We have to check cursor visibility here because Android pointer capture
        // doesn't support capturing the cursor while it's visible. Enabling pointer
        // capture implicitly hides the cursor.
        if (!focusActive || !isCapturing || isCursorVisible) {
            return;
        }

        // Recapture the pointer if focus was regained. On Android Q,
        // we have to delay a bit before requesting capture because otherwise
        // we'll hit the "requestPointerCapture called for a window that has no focus"
        // error and it will not actually capture the cursor.
        handler.postDelayed(recapture, 500);
    }

    @Override
    public void destroy() {
        disableCapture();
    }

    @Override
    public boolean eventHasRelativeMouseAxes(MotionEvent event) {
        // SOURCE_MOUSE_RELATIVE is how SOURCE_MOUSE appears when our view has pointer capture.
        // SOURCE_TOUCHPAD will have relative axes populated iff our view has pointer capture.
        // See https://developer.android.com/reference/android/view/View#requestPointerCapture()
        // One UI 9 / Android 14-16 may report combined source bitmasks and TOOL_TYPE_FINGER or
        // TOOL_TYPE_UNKNOWN for trackpad relative mouse events (nightjar#250).
        boolean mouseRelative = event.isFromSource(InputDevice.SOURCE_MOUSE_RELATIVE);
        boolean touchpad = event.isFromSource(InputDevice.SOURCE_TOUCHPAD);
        int toolType = event.getPointerCount() > 0 ? event.getToolType(0) : MotionEvent.TOOL_TYPE_UNKNOWN;
        boolean isStylus = toolType == MotionEvent.TOOL_TYPE_STYLUS || toolType == MotionEvent.TOOL_TYPE_ERASER;
        return (mouseRelative && !isStylus) || (touchpad && targetView.hasPointerCapture());
    }

    private static float sumAxis(MotionEvent event, int axis) {
        float value = event.getAxisValue(axis);
        for (int i = 0; i < event.getHistorySize(); i++) {
            value += event.getHistoricalAxisValue(axis, i);
        }
        return value;
    }

    @Override
    public float getRelativeAxisX(MotionEvent event) {
        if (event.isFromSource(InputDevice.SOURCE_TOUCHPAD)) {
            return sumAxis(event, MotionEvent.AXIS_RELATIVE_X);
        }
        if (event.isFromSource(InputDevice.SOURCE_MOUSE_RELATIVE)) {
            float x = sumAxis(event, MotionEvent.AXIS_X);
            if (x != 0f) {
                return x;
            }
            float relX = sumAxis(event, MotionEvent.AXIS_RELATIVE_X);
            return relX != 0f ? relX : x;
        }
        return sumAxis(event, MotionEvent.AXIS_RELATIVE_X);
    }

    @Override
    public float getRelativeAxisY(MotionEvent event) {
        if (event.isFromSource(InputDevice.SOURCE_TOUCHPAD)) {
            return sumAxis(event, MotionEvent.AXIS_RELATIVE_Y);
        }
        if (event.isFromSource(InputDevice.SOURCE_MOUSE_RELATIVE)) {
            float y = sumAxis(event, MotionEvent.AXIS_Y);
            if (y != 0f) {
                return y;
            }
            float relY = sumAxis(event, MotionEvent.AXIS_RELATIVE_Y);
            return relY != 0f ? relY : y;
        }
        return sumAxis(event, MotionEvent.AXIS_RELATIVE_Y);
    }

    @Override
    public void onInputDeviceAdded(int deviceId) {
        // Check if we've added a capture-compatible device
        if (isCapturing && !isCursorVisible && targetView.hasWindowFocus() &&
                !targetView.hasPointerCapture() && hasCaptureCompatibleInputDevice()) {
            requestCapture();
        }
    }

    @Override
    public void onInputDeviceRemoved(int deviceId) {
        // Check if the capture-compatible device was removed
        if (targetView.hasPointerCapture() && !hasCaptureCompatibleInputDevice()) {
            targetView.releasePointerCapture();
        }
    }

    @Override
    public void onInputDeviceChanged(int deviceId) {
        // Emulating a remove+add should be sufficient for our purposes.
        //
        // Note: This callback must be handled carefully because it can happen as a result of
        // calling requestPointerCapture(). This can cause trackpad devices to gain SOURCE_MOUSE_RELATIVE
        // and re-enter this callback.
        onInputDeviceRemoved(deviceId);
        onInputDeviceAdded(deviceId);
    }
}
