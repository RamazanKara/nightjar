/**
 * The controller studio's local input state. Physical, USB and finger input share the
 * per-controller button and axis maps. No events are injected or sent to a game.
 */
package com.limelight.ui;

import android.content.Context;
import android.util.SparseIntArray;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;

import com.limelight.binding.input.ControllerAxisMap;
import com.limelight.binding.input.ControllerButtonMap;
import com.limelight.binding.input.ControllerTestModel;
import com.limelight.binding.input.GamepadStickCalibration;
import com.limelight.nvstream.jni.NightjarInputJni;
import com.limelight.preferences.ControllerMapLayers;

import java.util.Objects;

final class ControllerStudioInput {
    private final Context context;
    private final SparseIntArray held = new SparseIntArray();
    private ControllerButtonMap buttons = new ControllerButtonMap();
    private ControllerAxisMap axes = new ControllerAxisMap();
    private ControllerTestModel.Layout layout = new ControllerTestModel.Layout();
    private final int[] normalized = new int[6];
    private final int[] remapState = new int[1];
    private int faceQuirks;
    private GamepadStickCalibration calibration = GamepadStickCalibration.IDENTITY;
    private int hat, usb;
    private float x, y, rx, ry, lt, rt;
    private boolean hasAxes;
    private InputDevice activeDevice;
    private String key;
    /** The PC or game whose own remaps go over the main mapping, or null. */
    ControllerMapLayers.Scope mapScope;
    final ControllerAxisMap.Report output = new ControllerAxisMap.Report();
    float stickTravel;
    /** Raw pre-deadzone stick coordinates (`-1..1`, Y positive down matching Android/touch) and triggers (`0..1`). */
    float rawLx, rawLy, rawRx, rawRy, rawLt, rawRt;
    /** Which stick (`0` = left, `1` = right) currently drives {@link #stickTravel}. */
    int activeStick;

    ControllerStudioInput(Context context) {
        this.context = context;
    }

    void reset() {
        held.clear();
        hasAxes = false;
        usb = hat = 0;
        x = y = rx = ry = lt = rt = 0;
        rawLx = rawLy = rawRx = rawRy = rawLt = rawRt = 0;
        stickTravel = 0;
        activeStick = 0;
    }

    void reload(String deviceKey) {
        if (!Objects.equals(deviceKey, key)) {
            reset();
            activeDevice = null;
            layout = new ControllerTestModel.Layout();
            calibration = GamepadStickCalibration.IDENTITY;
            key = deviceKey;
        }
        reload();
    }

    void reload() {
        if (key == null) {
            buttons = new ControllerButtonMap();
            axes = new ControllerAxisMap();
        } else {
            ControllerMapLayers.Maps maps = ControllerMapLayers.forStream(context, mapScope, key);
            buttons = maps.buttons;
            axes = maps.axes;
        }
        if (activeDevice != null) {
            calibration = GamepadStickCalibration.load(context, activeDevice.getVendorId(),
                    activeDevice.getProductId(), activeDevice.getName(), activeDevice.getDescriptor());
        }
    }

    void selectUsb(int vendor, int product) {
        reset();
        activeDevice = null;
        layout = new ControllerTestModel.Layout();
        key = ControllerButtonMap.deviceKey(vendor, product, null);
        calibration = GamepadStickCalibration.load(context, vendor, product, null, null);
        reload();
    }

    private boolean selected(int id) {
        return activeDevice != null && id == activeDevice.getId();
    }

    private void select(InputDevice device) {
        if (selected(device.getId())) return;
        reset();
        activeDevice = device;
        key = ControllerButtonMap.deviceKey(device.getVendorId(), device.getProductId(), device.getName());
        reload();
        boolean sony = device.getVendorId() == 0x054c;
        boolean nonStandard = sony && device.hasKeys(KeyEvent.KEYCODE_BUTTON_C)[0];
        layout = ControllerTestModel.layout(ControllerTestModel.axes(device), nonStandard);
        faceQuirks = 0;
        if (sony && layout.triggersIdleNegative) {
            faceQuirks = nonStandard ? NightjarInputJni.QUIRK_NON_STD_DS4 : NightjarInputJni.QUIRK_LINUX_STD_FACE;
        }
    }

    void removed(int id) {
        if (selected(id)) reload(null);
    }

    /** What the game gets for a button of this controller, with the player's mapping. */
    int mapped(int flag, boolean swap) {
        return buttons.mapButtonFlags(flag, swap);
    }

    InputDevice activeDevice() {
        return activeDevice;
    }

    boolean key(KeyEvent event) {
        if ((event.getFlags() & KeyEvent.FLAG_FALLBACK) != 0 || event.getAction() == KeyEvent.ACTION_MULTIPLE) {
            return false;
        }
        InputDevice device = event.getDevice();
        if (device == null || device.isVirtual() ||
                !(device.supportsSource(InputDevice.SOURCE_GAMEPAD) ||
                        device.supportsSource(InputDevice.SOURCE_JOYSTICK))) return false;
        int code = event.getKeyCode();
        int source = ControllerButtonMap.sourceForKey(code, event.getScanCode());
        if (!ControllerButtonMap.isRemappableSource(source) && ControllerTestModel.buttonFlag(code) == 0) return false;
        if (event.getAction() == KeyEvent.ACTION_DOWN) {
            select(device);
            // Keep the original source for user mappings. The default may depend on the
            // scan code even for a normal Android key (older DualShock drivers).
            int fallback = NightjarInputJni.remapKeyEvent(false, code, event.getScanCode(),
                    event.getFlags(), event.hasNoModifiers(), device.getVendorId(), device.getProductId(),
                    android.os.Build.VERSION.SDK_INT, faceQuirks, remapState);
            held.put(source, fallback);
        } else if (selected(device.getId())) {
            held.delete(source);
        }
        return true;
    }

    boolean move(MotionEvent event) {
        if (!event.isFromSource(InputDevice.SOURCE_JOYSTICK) || event.getActionMasked() != MotionEvent.ACTION_MOVE) {
            return false;
        }
        InputDevice device = event.getDevice();
        if (device == null || device.isVirtual()) return false;
        select(device);
        hasAxes = true;
        hat = ControllerTestModel.hatFlags(event.getAxisValue(MotionEvent.AXIS_HAT_X),
                event.getAxisValue(MotionEvent.AXIS_HAT_Y));
        x = event.getAxisValue(MotionEvent.AXIS_X);
        y = event.getAxisValue(MotionEvent.AXIS_Y);
        rx = layout.rightStickX < 0 ? 0 : event.getAxisValue(layout.rightStickX);
        ry = layout.rightStickY < 0 ? 0 : event.getAxisValue(layout.rightStickY);
        lt = layout.leftTriggerValue(event);
        rt = layout.rightTriggerValue(event);
        return true;
    }

    void usb(int flags, float lx, float ly, float rightX, float rightY, float left, float right) {
        hasAxes = true;
        usb = flags;
        x = lx;
        y = ly;
        rx = rightX;
        ry = rightY;
        lt = left;
        rt = right;
    }

    /** Test touch input is transient. A finger never changes or releases a hardware key. */
    void update(int inner, int outer, int triggerZone, boolean swap, int touched, float tx, float ty) {
        update(inner, outer, triggerZone, swap, touched, tx, ty, -1f);
    }

    /**
     * Updates the live studio output from hardware, USB, diagram touch, or direct response-curve
     * scrubbing ({@code curveScrub >= 0} drives a transient horizontal left-stick preview).
     */
    void update(int inner, int outer, int triggerZone, boolean swap, int touched, float tx, float ty,
                float curveScrub) {
        // Touching a stick models its travel. L3/R3 come only from an actual click report.
        boolean stick = touched == KeyEvent.KEYCODE_BUTTON_THUMBL || touched == KeyEvent.KEYCODE_BUTTON_THUMBR;
        int touchButtons = stick ? 0 : ControllerTestModel.buttonFlag(touched);
        int flags = hat | buttons.mapButtonFlags(usb | touchButtons, swap);
        for (int i = 0; i < held.size(); i++) {
            int fallback = held.valueAt(i);
            if (swap) fallback = NightjarInputJni.flipFaceButtonKeyCode(fallback);
            flags |= ControllerTestModel.mappedButtonFlag(held.keyAt(i), fallback, buttons);
        }
        // A controller's offset at rest is meaningful only once there's a real sample.
        float lx = hasAxes ? calibration.normalizeLeftX(x) : 0;
        float ly = hasAxes ? calibration.normalizeLeftY(y) : 0;
        float rightX = hasAxes ? calibration.normalizeRightX(rx) : 0;
        float rightY = hasAxes ? calibration.normalizeRightY(ry) : 0;
        if (touched == KeyEvent.KEYCODE_BUTTON_THUMBL) { lx = tx; ly = ty; }
        else if (curveScrub >= 0f) { lx = Math.min(1f, curveScrub); ly = 0f; }
        if (touched == KeyEvent.KEYCODE_BUTTON_THUMBR) { rightX = tx; rightY = ty; }
        float left = touched == KeyEvent.KEYCODE_BUTTON_L2 ? tx : lt;
        float right = touched == KeyEvent.KEYCODE_BUTTON_R2 ? tx : rt;
        if (layout.leftTrigger < 0 && touched != KeyEvent.KEYCODE_BUTTON_L2 &&
                (flags & ControllerTestModel.LT_FLAG) != 0) left = 1;
        if (layout.rightTrigger < 0 && touched != KeyEvent.KEYCODE_BUTTON_R2 &&
                (flags & ControllerTestModel.RT_FLAG) != 0) right = 1;
        flags &= ~(ControllerTestModel.LT_FLAG | ControllerTestModel.RT_FLAG);
        rawLx = lx;
        rawLy = ly;
        rawRx = rightX;
        rawRy = rightY;
        rawLt = Math.max(0f, Math.min(1f, left));
        rawRt = Math.max(0f, Math.min(1f, right));
        float lm = (float) Math.hypot(lx, ly), rm = (float) Math.hypot(rightX, rightY);
        activeStick = rm > lm ? 1 : 0;
        stickTravel = Math.min(1f, Math.max(lm, rm));
        if (stickTravel == 0 && left == 0 && right == 0) {
            axes.apply(flags, (byte) 0, (byte) 0, (short) 0, (short) 0, (short) 0, (short) 0, output);
            return;
        }
        // Use the same signed Y and radial deadzone calculations as a streamed controller report.
        NightjarInputJni.normalizeUsbAxes(lx, ly, rightX, rightY, left, right, inner / 100f,
                inner / 100f, outer / 100f, triggerZone / 100f, normalized);
        axes.apply(flags, (byte) normalized[4], (byte) normalized[5], (short) normalized[0],
                (short) normalized[1], (short) normalized[2], (short) normalized[3], output);
        output.buttons |= ControllerTestModel.triggerFlags((output.lt & 255) / 255f, (output.rt & 255) / 255f);
    }
}
