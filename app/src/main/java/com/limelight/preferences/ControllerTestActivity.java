package com.limelight.preferences;

import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Typeface;
import android.hardware.Sensor;
import android.hardware.SensorEvent;
import android.hardware.SensorEventListener;
import android.hardware.input.InputManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.util.AttributeSet;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.TextView;

import com.google.android.material.chip.Chip;
import com.google.android.material.chip.ChipGroup;
import com.google.android.material.color.MaterialColors;
import com.limelight.R;
import com.limelight.binding.input.ControllerTestModel;
import com.limelight.binding.input.driver.AbstractController;
import com.limelight.binding.input.driver.UsbDriverListener;
import com.limelight.binding.input.driver.UsbDriverService;
import com.limelight.nvstream.input.ControllerPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.ui.NightjarActivity;
import com.limelight.ui.TopAppBar;
import com.limelight.utils.UiHelper;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import java.util.TreeSet;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Shows what a controller sends and tries what it can receive: rumble, lights, motion and touch.
 * Leaving the page stops rumble and gives the lights and the USB driver back.
 */
public class ControllerTestActivity extends NightjarActivity implements UsbDriverListener,
        SensorEventListener, InputManager.InputDeviceListener {
    /** A TV lays out Settings' screens at {@link com.limelight.ui.AppTheme#TV_COMPACT_PERCENT} of the interface size. */
    @Override
    protected boolean compactOnTelevision() {
        return true;
    }

    private static final long HOLD_TO_LEAVE_MS = 1000;

    private final Handler handler = new Handler(Looper.getMainLooper());
    private final Runnable leave = this::finish;

    private TextView deviceView, pressedView, stickValuesView, axesView, motionView, touchpadView;
    private final List<Chip> chips = new ArrayList<>();
    private SticksView sticks;
    private ControllerTestOutputs outputs;

    // The controller under test: an Android input device, or one Nightjar's USB driver owns.
    private InputDevice device;
    private AbstractController usbController;
    private ControllerTestModel.Layout layout = new ControllerTestModel.Layout();
    private final Set<Integer> axes = new TreeSet<>();
    private final StringBuilder axesText = new StringBuilder();
    private int keyButtons, hatButtons, usbButtons, lastHat;
    private float leftX, leftY, rightX, rightY, leftTrigger, rightTrigger;
    private float[] gyro, accel;
    private final float[] gyroValues = new float[3], accelValues = new float[3];
    private String touch;
    private boolean resumed;
    private final List<AbstractController> usbControllers = new ArrayList<>();

    // Coalesced latest-value buffer for 250-1000 Hz USB state and IMU callbacks so the main
    // Looper never receives per-packet lambda or float[] allocations.
    private volatile int activeUsbControllerId = Integer.MIN_VALUE;
    private final Object usbReportLock = new Object();
    private boolean pendingStateDirty, pendingGyroDirty, pendingAccelDirty;
    private int pendingStateControllerId, pendingButtonFlags;
    private float pendingLeftX, pendingLeftY, pendingRightX, pendingRightY, pendingLeftTrigger, pendingRightTrigger;
    private int pendingGyroControllerId, pendingAccelControllerId;
    private float pendingGyroX, pendingGyroY, pendingGyroZ;
    private float pendingAccelX, pendingAccelY, pendingAccelZ;
    private final AtomicBoolean usbUiFlushScheduled = new AtomicBoolean();
    private final Runnable flushUsbReports = this::flushUsbReportsOnMainThread;

    private InputManager inputManager;
    private boolean usbBound;
    private UsbDriverService.UsbDriverBinder usbBinder;
    private final ServiceConnection usbConnection = new ServiceConnection() {
        @Override
        public void onServiceConnected(ComponentName name, IBinder service) {
            if (!(service instanceof UsbDriverService.UsbDriverBinder)) {
                return;
            }
            usbBinder = (UsbDriverService.UsbDriverBinder) service;
            usbBinder.setListener(ControllerTestActivity.this);
            usbBinder.start();
        }

        @Override
        public void onServiceDisconnected(ComponentName name) {
            usbBinder = null;
        }
    };

    private long backHoldStartMs;
    private final androidx.activity.OnBackPressedCallback holdBackCallback =
            new androidx.activity.OnBackPressedCallback(true) {
                @Override
                public void handleOnBackStarted(androidx.activity.BackEventCompat backEvent) {
                    backHoldStartMs = android.os.SystemClock.uptimeMillis();
                    handler.removeCallbacks(leave);
                    handler.postDelayed(leave, HOLD_TO_LEAVE_MS);
                }

                @Override
                public void handleOnBackCancelled() {
                    backHoldStartMs = 0L;
                    handler.removeCallbacks(leave);
                }

                @Override
                public void handleOnBackPressed() {
                    long heldMs = backHoldStartMs == 0L ? 0L : android.os.SystemClock.uptimeMillis() - backHoldStartMs;
                    backHoldStartMs = 0L;
                    handler.removeCallbacks(leave);
                    if (heldMs >= HOLD_TO_LEAVE_MS) {
                        finish();
                    }
                }
            };

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        UiHelper.setLocale(this);
        super.onCreate(savedInstanceState);
        getOnBackPressedDispatcher().addCallback(this, holdBackCallback);
        FrameLayout page = TopAppBar.setUpPage(this, R.string.controller_test_title, this::finish);
        View body = getLayoutInflater().inflate(R.layout.controller_test, page, false);
        TopAppBar.addScrollingBody(page, body);
        deviceView = body.findViewById(R.id.controller_test_device);
        pressedView = body.findViewById(R.id.controller_test_pressed);
        stickValuesView = body.findViewById(R.id.controller_test_stick_values);
        axesView = body.findViewById(R.id.controller_test_axes);
        TextView rumbleNote = body.findViewById(R.id.controller_test_rumble_note);
        TextView lightsNote = body.findViewById(R.id.controller_test_lights_note);
        motionView = body.findViewById(R.id.controller_test_motion_values);
        touchpadView = body.findViewById(R.id.controller_test_touchpad_values);
        ChipGroup buttonChips = body.findViewById(R.id.controller_test_buttons);
        ChipGroup rumbleActions = body.findViewById(R.id.controller_test_rumble_actions);
        ChipGroup lightActions = body.findViewById(R.id.controller_test_light_actions);
        sticks = body.findViewById(R.id.controller_test_sticks);
        for (int flag : ControllerTestModel.BUTTONS) {
            Chip chip = new Chip(this);
            chip.setText(buttonName(flag));
            chip.setCheckable(true);
            chip.setCheckedIconVisible(false);
            chip.setClickable(false);
            chip.setFocusable(false);
            chip.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
            chip.setTag(flag);
            chips.add(chip);
            buttonChips.addView(chip);
        }
        outputs = new ControllerTestOutputs(this, handler, this, () -> device, () -> usbController,
                rumbleActions, lightActions, rumbleNote, lightsNote);
        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(this);
        outputs.configure(config);
        outputs.start();
        usbBound = bindService(new Intent(this, UsbDriverService.class), usbConnection, Context.BIND_AUTO_CREATE);
        inputManager = (InputManager) getSystemService(Context.INPUT_SERVICE);
        inputManager.registerInputDeviceListener(this, handler);
        UiHelper.notifyNewRootView(this);
        selectSingleConnectedController();
        outputs.buildActions();
        render();
    }

    @Override
    protected void onResume() {
        super.onResume();
        resumed = true;
        if (device != null) {
            buttonMap = com.limelight.binding.input.ControllerButtonMap.load(this,
                    com.limelight.binding.input.ControllerButtonMap.deviceKey(
                            device.getVendorId(), device.getProductId(), device.getName()));
        }
        // Pausing turned a USB pad's motion reports off.
        outputs.armUsbMotion(usbController);
        outputs.registerSensors();
        outputs.resumeCompanionRumble();
    }

    @Override
    protected void onPause() {
        resumed = false;
        backHoldStartMs = 0L;
        handler.removeCallbacks(leave);
        outputs.pause();
        super.onPause();
    }

    @Override
    protected void onDestroy() {
        inputManager.unregisterInputDeviceListener(this);
        outputs.destroy();
        if (usbBinder != null) {
            usbBinder.setListener(null);
            usbBinder.stop();
            usbBinder = null;
        }
        if (usbBound) {
            unbindService(usbConnection);
            usbBound = false;
        }
        handler.removeCallbacksAndMessages(null);
        usbUiFlushScheduled.set(false);
        super.onDestroy();
    }

    private void selectSingleConnectedController() {
        for (int id : InputDevice.getDeviceIds()) {
            InputDevice candidate = InputDevice.getDevice(id);
            if (candidate != null && !candidate.isVirtual() &&
                    (candidate.getSources() & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD) {
                select(candidate);
                return;
            }
        }
    }

    private void resetReadings() {
        resetReadings(true);
    }

    private void resetReadings(boolean closeCompanion) {
        keyButtons = hatButtons = usbButtons = lastHat = 0;
        leftX = leftY = rightX = rightY = leftTrigger = rightTrigger = 0;
        gyro = accel = null;
        touch = null;
        axes.clear();
        if (closeCompanion) {
            outputs.reset();
        } else {
            outputs.resetKeepingCompanion();
        }
    }

    private void select(InputDevice dev) {
        outputs.releaseForNext(dev);
        resetReadings(false);
        usbController = null;
        activeUsbControllerId = Integer.MIN_VALUE;
        device = dev;
        buttonMap = com.limelight.binding.input.ControllerButtonMap.load(this,
                com.limelight.binding.input.ControllerButtonMap.deviceKey(
                        dev.getVendorId(), dev.getProductId(), dev.getName()));
        for (InputDevice.MotionRange range : dev.getMotionRanges()) {
            if ((range.getSource() & InputDevice.SOURCE_CLASS_JOYSTICK) != 0) {
                axes.add(range.getAxis());
            }
        }
        boolean nonStandardDs4 = dev.getVendorId() == 0x054c && dev.hasKeys(KeyEvent.KEYCODE_BUTTON_C)[0];
        layout = ControllerTestModel.layout(axes, nonStandardDs4);
        outputs.selectInputDevice(dev);
        if (resumed) {
            outputs.registerSensors();
        }
        outputs.buildActions();
        render();
    }

    private com.limelight.binding.input.ControllerButtonMap buttonMap;

    private static boolean isController(InputDevice dev, int source, int keyCode, int scanCode) {
        if (dev == null || dev.isVirtual()) return false;
        int sources = dev.getSources();
        boolean devHasPad = (sources & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD
                || (sources & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK;
        if ((source & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD ||
                (source & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK ||
                ((source & InputDevice.SOURCE_DPAD) == InputDevice.SOURCE_DPAD &&
                        (sources & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD)) {
            return true;
        }
        return devHasPad && com.limelight.binding.input.ControllerButtonMap.isScanCodeSource(
                com.limelight.binding.input.ControllerButtonMap.sourceForKey(keyCode, scanCode));
    }

    private static boolean isController(InputDevice dev, int source) {
        return isController(dev, source, KeyEvent.KEYCODE_UNKNOWN, 0);
    }

    private static boolean isDpadKey(int keyCode) {
        return keyCode == KeyEvent.KEYCODE_DPAD_UP || keyCode == KeyEvent.KEYCODE_DPAD_DOWN ||
                keyCode == KeyEvent.KEYCODE_DPAD_LEFT || keyCode == KeyEvent.KEYCODE_DPAD_RIGHT ||
                keyCode == KeyEvent.KEYCODE_DPAD_CENTER;
    }

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        InputDevice dev = event.getDevice();
        if (!isController(dev, event.getSource(), event.getKeyCode(), event.getScanCode())
                || (event.getFlags() & KeyEvent.FLAG_FALLBACK) != 0) {
            return super.dispatchKeyEvent(event);
        }
        if (usbController == null && (device == null || dev.getId() != device.getId())) {
            select(dev);
        }
        int keyCode = event.getKeyCode();
        boolean down = event.getAction() == KeyEvent.ACTION_DOWN;
        int flag = ControllerTestModel.buttonFlag(keyCode, event.getScanCode(), buttonMap);
        if (flag != 0 && event.getAction() != KeyEvent.ACTION_MULTIPLE) {
            keyButtons = down ? keyButtons | flag : keyButtons & ~flag;
            renderButtons();
        }
        if (keyCode == KeyEvent.KEYCODE_BUTTON_B || keyCode == KeyEvent.KEYCODE_BACK) {
            if (down && event.getRepeatCount() == 0) {
                handler.postDelayed(leave, HOLD_TO_LEAVE_MS);
            }
            else if (!down) {
                handler.removeCallbacks(leave);
            }
            return true;
        }
        if (isDpadKey(keyCode)) {
            return super.dispatchKeyEvent(event);
        }
        if (keyCode == KeyEvent.KEYCODE_BUTTON_A && !down) {
            View focused = getCurrentFocus();
            if (focused != null && focused.isClickable()) {
                focused.performClick();
            }
        }
        return true;
    }

    @Override
    public boolean dispatchGenericMotionEvent(MotionEvent event) {
        InputDevice dev = event.getDevice();
        if ((event.getSource() & InputDevice.SOURCE_CLASS_JOYSTICK) != 0 && isController(dev, event.getSource()) &&
                event.getActionMasked() == MotionEvent.ACTION_MOVE) {
            if (usbController == null && (device == null || dev.getId() != device.getId())) {
                select(dev);
            }
            readAxes(event);
            return true;
        }
        if (event.getSource() == InputDevice.SOURCE_TOUCHPAD && dev != null) {
            readTouchpad(event, dev);
            return true;
        }
        return super.dispatchGenericMotionEvent(event);
    }

    private void readAxes(MotionEvent event) {
        leftX = event.getAxisValue(MotionEvent.AXIS_X);
        leftY = event.getAxisValue(MotionEvent.AXIS_Y);
        rightX = layout.rightStickX == -1 ? 0 : event.getAxisValue(layout.rightStickX);
        rightY = layout.rightStickY == -1 ? 0 : event.getAxisValue(layout.rightStickY);
        leftTrigger = layout.leftTrigger == -1 ? 0 : layout.trigger(event.getAxisValue(layout.leftTrigger));
        rightTrigger = layout.rightTrigger == -1 ? 0 : layout.trigger(event.getAxisValue(layout.rightTrigger));
        int hat = ControllerTestModel.hatFlags(event.getAxisValue(MotionEvent.AXIS_HAT_X),
                event.getAxisValue(MotionEvent.AXIS_HAT_Y));
        if (hat != lastHat) {
            moveFocusForHat(hat & ~lastHat);
            lastHat = hat;
        }
        hatButtons = hat;
        axesText.setLength(0);
        int column = 0;
        for (int axis : axes) {
            if (column > 0) axesText.append(column % 2 == 0 ? '\n' : ' ');
            String name = MotionEvent.axisToString(axis).replace("AXIS_", "");
            axesText.append(String.format(Locale.ROOT, "%-9s%+.2f", name, event.getAxisValue(axis)));
            column++;
        }
        renderSticks();
        renderButtons();
    }

    // A hat-only D-pad sends no keys, so it moves through the page here as a D-pad would.
    private void moveFocusForHat(int newlyPressed) {
        int direction;
        if ((newlyPressed & ControllerPacket.UP_FLAG) != 0) direction = View.FOCUS_UP;
        else if ((newlyPressed & ControllerPacket.DOWN_FLAG) != 0) direction = View.FOCUS_DOWN;
        else if ((newlyPressed & ControllerPacket.LEFT_FLAG) != 0) direction = View.FOCUS_LEFT;
        else if ((newlyPressed & ControllerPacket.RIGHT_FLAG) != 0) direction = View.FOCUS_RIGHT;
        else return;
        View focused = getCurrentFocus();
        if (focused == null) {
            getWindow().getDecorView().requestFocus(direction);
            return;
        }
        View next = focused.focusSearch(direction);
        if (next != null) {
            next.requestFocus(direction);
        }
    }

    private void readTouchpad(MotionEvent event, InputDevice dev) {
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) {
            touch = null;
        }
        else {
            InputDevice.MotionRange x = dev.getMotionRange(MotionEvent.AXIS_X, InputDevice.SOURCE_TOUCHPAD);
            InputDevice.MotionRange y = dev.getMotionRange(MotionEvent.AXIS_Y, InputDevice.SOURCE_TOUCHPAD);
            if (x != null && y != null && x.getRange() > 0 && y.getRange() > 0) {
                showTouch((event.getX() - x.getMin()) / x.getRange(), (event.getY() - y.getMin()) / y.getRange());
                return;
            }
        }
        renderTouch();
    }

    private void showTouch(float x, float y) {
        outputs.markHasTouchpad();
        touch = getString(R.string.controller_test_touch_at,
                Math.round(Math.max(0, Math.min(1, x)) * 100), Math.round(Math.max(0, Math.min(1, y)) * 100));
        renderTouch();
    }

    @Override
    public void onSensorChanged(SensorEvent event) {
        int type = event.sensor.getType();
        if ((type == Sensor.TYPE_GYROSCOPE || type == Sensor.TYPE_GYROSCOPE_UNCALIBRATED) && event.values.length >= 3) {
            gyroValues[0] = event.values[0];
            gyroValues[1] = event.values[1];
            gyroValues[2] = event.values[2];
            gyro = gyroValues;
        }
        else if (event.sensor.getType() == Sensor.TYPE_ACCELEROMETER && event.values.length >= 3) {
            accelValues[0] = event.values[0];
            accelValues[1] = event.values[1];
            accelValues[2] = event.values[2];
            accel = accelValues;
        }
        renderMotion();
    }

    @Override
    public void onAccuracyChanged(Sensor sensor, int accuracy) {}

    @Override
    public void onInputDeviceAdded(int deviceId) {
        if (device == null && usbController == null) {
            selectSingleConnectedController();
        }
    }

    @Override
    public void onInputDeviceRemoved(int deviceId) {
        if (device != null && device.getId() == deviceId) {
            outputs.release();
            resetReadings();
            device = null;
            outputs.buildActions();
            render();
            selectSingleConnectedController();
        }
    }

    @Override
    public void onInputDeviceChanged(int deviceId) {}

    // Nightjar's USB driver: Android sees no input from a pad the driver owns, so it reports here.
    private AbstractController findUsbController(int controllerId) {
        for (AbstractController c : usbControllers) {
            if (c.getControllerId() == controllerId) return c;
        }
        return null;
    }

    private void activateUsbController(AbstractController controller) {
        outputs.release();
        resetReadings();
        device = null;
        usbController = controller;
        activeUsbControllerId = controller.getControllerId();
        outputs.selectUsbController(controller);
        if (resumed) {
            outputs.registerSensors();
        }
        outputs.buildActions();
        render();
    }

    private void scheduleUsbUiFlush() {
        if (usbUiFlushScheduled.compareAndSet(false, true)) {
            if (Looper.myLooper() == Looper.getMainLooper()) {
                flushUsbReports.run();
            } else {
                handler.post(flushUsbReports);
            }
        }
    }

    private void flushUsbReportsOnMainThread() {
        usbUiFlushScheduled.set(false);
        if (isFinishing() || isDestroyed()) {
            return;
        }
        boolean applyState;
        int stateControllerId = 0, buttons = 0;
        float lx = 0f, ly = 0f, rx = 0f, ry = 0f, lt = 0f, rt = 0f;
        boolean applyGyro, applyAccel;
        int gyroControllerId = 0, accelControllerId = 0;
        float gx = 0f, gy = 0f, gz = 0f, ax = 0f, ay = 0f, az = 0f;
        synchronized (usbReportLock) {
            applyState = pendingStateDirty;
            if (applyState) {
                pendingStateDirty = false;
                stateControllerId = pendingStateControllerId;
                buttons = pendingButtonFlags;
                lx = pendingLeftX;
                ly = pendingLeftY;
                rx = pendingRightX;
                ry = pendingRightY;
                lt = pendingLeftTrigger;
                rt = pendingRightTrigger;
            }
            applyGyro = pendingGyroDirty;
            if (applyGyro) {
                pendingGyroDirty = false;
                gyroControllerId = pendingGyroControllerId;
                gx = pendingGyroX;
                gy = pendingGyroY;
                gz = pendingGyroZ;
            }
            applyAccel = pendingAccelDirty;
            if (applyAccel) {
                pendingAccelDirty = false;
                accelControllerId = pendingAccelControllerId;
                ax = pendingAccelX;
                ay = pendingAccelY;
                az = pendingAccelZ;
            }
        }
        if (applyState) {
            if (usbController == null || usbController.getControllerId() != stateControllerId) {
                boolean activeInput = buttons != 0 || lt > 0.25f || rt > 0.25f
                        || Math.abs(lx) > 0.25f || Math.abs(ly) > 0.25f
                        || Math.abs(rx) > 0.25f || Math.abs(ry) > 0.25f;
                AbstractController other = activeInput ? findUsbController(stateControllerId) : null;
                if (other != null) {
                    activateUsbController(other);
                }
            }
            if (usbController != null && usbController.getControllerId() == stateControllerId) {
                usbButtons = buttons;
                leftX = lx;
                leftY = ly;
                rightX = rx;
                rightY = ry;
                leftTrigger = lt;
                rightTrigger = rt;
                renderSticks();
                renderButtons();
            }
        }
        boolean motionChanged = false;
        if (applyGyro && usbController != null && usbController.getControllerId() == gyroControllerId) {
            gyroValues[0] = gx;
            gyroValues[1] = gy;
            gyroValues[2] = gz;
            gyro = gyroValues;
            motionChanged = true;
        }
        if (applyAccel && usbController != null && usbController.getControllerId() == accelControllerId) {
            accelValues[0] = ax;
            accelValues[1] = ay;
            accelValues[2] = az;
            accel = accelValues;
            motionChanged = true;
        }
        if (motionChanged) {
            renderMotion();
        }
    }

    private void onMainThread(Runnable action) {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            if (!isFinishing() && !isDestroyed()) {
                action.run();
            }
            return;
        }
        handler.post(() -> {
            if (!isFinishing() && !isDestroyed()) {
                action.run();
            }
        });
    }

    @Override
    public void reportControllerState(int controllerId, int buttonFlags, float leftStickX, float leftStickY,
                                      float rightStickX, float rightStickY, float leftTrigger, float rightTrigger) {
        boolean activeInput = buttonFlags != 0 || leftTrigger > 0.25f || rightTrigger > 0.25f
                || Math.abs(leftStickX) > 0.25f || Math.abs(leftStickY) > 0.25f
                || Math.abs(rightStickX) > 0.25f || Math.abs(rightStickY) > 0.25f;
        int activeId = activeUsbControllerId;
        if (activeId != Integer.MIN_VALUE && controllerId != activeId && !activeInput) {
            return;
        }
        synchronized (usbReportLock) {
            if (pendingStateDirty && pendingStateControllerId != controllerId && !activeInput) {
                return;
            }
            pendingStateDirty = true;
            pendingStateControllerId = controllerId;
            pendingButtonFlags = buttonFlags;
            pendingLeftX = leftStickX;
            pendingLeftY = leftStickY;
            pendingRightX = rightStickX;
            pendingRightY = rightStickY;
            pendingLeftTrigger = leftTrigger;
            pendingRightTrigger = rightTrigger;
        }
        scheduleUsbUiFlush();
    }

    @Override
    public void reportControllerTouch(int controllerId, byte eventType, int pointerId, float x, float y, float pressure) {
        onMainThread(() -> {
            if (usbController == null || usbController.getControllerId() != controllerId) return;
            if (eventType == MoonBridge.LI_TOUCH_EVENT_UP || eventType == MoonBridge.LI_TOUCH_EVENT_CANCEL) {
                touch = null;
                renderTouch();
            }
            else {
                showTouch(x, y);
            }
        });
    }

    @Override
    public void reportControllerMotion(int controllerId, byte motionType, float x, float y, float z) {
        int activeId = activeUsbControllerId;
        if (activeId != Integer.MIN_VALUE && controllerId != activeId) {
            return;
        }
        synchronized (usbReportLock) {
            if (motionType == MoonBridge.LI_MOTION_TYPE_GYRO) {
                pendingGyroDirty = true;
                pendingGyroControllerId = controllerId;
                pendingGyroX = x;
                pendingGyroY = y;
                pendingGyroZ = z;
            } else if (motionType == MoonBridge.LI_MOTION_TYPE_ACCEL) {
                pendingAccelDirty = true;
                pendingAccelControllerId = controllerId;
                pendingAccelX = x;
                pendingAccelY = y;
                pendingAccelZ = z;
            } else {
                return;
            }
        }
        scheduleUsbUiFlush();
    }

    @Override
    public void reportControllerBattery(int controllerId, byte state, byte percentage) {}

    @Override
    public void deviceAdded(AbstractController controller) {
        onMainThread(() -> {
            if (!usbControllers.contains(controller)) {
                usbControllers.add(controller);
            }
            if (usbController == null) {
                activateUsbController(controller);
            }
        });
    }

    @Override
    public void deviceRemoved(AbstractController controller) {
        onMainThread(() -> {
            usbControllers.remove(controller);
            int removedId = controller.getControllerId();
            synchronized (usbReportLock) {
                if (pendingStateDirty && pendingStateControllerId == removedId) {
                    pendingStateDirty = false;
                }
                if (pendingGyroDirty && pendingGyroControllerId == removedId) {
                    pendingGyroDirty = false;
                }
                if (pendingAccelDirty && pendingAccelControllerId == removedId) {
                    pendingAccelDirty = false;
                }
            }
            if (usbController != controller) return;
            outputs.cancelRumbleTimeout();
            resetReadings();
            usbController = null;
            activeUsbControllerId = Integer.MIN_VALUE;
            if (!usbControllers.isEmpty()) {
                activateUsbController(usbControllers.get(0));
                return;
            }
            outputs.buildActions();
            render();
            selectSingleConnectedController();
        });
    }

    private void render() {
        if (usbController != null) {
            deviceView.setText(getString(R.string.controller_test_usb_device,
                    String.format(Locale.ROOT, "%04x:%04x", usbController.getVendorId(), usbController.getProductId())));
        }
        else if (device != null) {
            String name = device.getName() == null || device.getName().trim().isEmpty() ?
                    getString(R.string.controller_mapping_unnamed) : device.getName().trim();
            deviceView.setText(name);
        }
        else {
            deviceView.setText(R.string.controller_test_waiting);
        }
        renderButtons();
        renderSticks();
        renderMotion();
        renderTouch();
    }

    private void renderButtons() {
        int pressed = keyButtons | hatButtons | usbButtons | ControllerTestModel.triggerFlags(leftTrigger, rightTrigger);
        StringBuilder names = new StringBuilder();
        for (Chip chip : chips) {
            int flag = (Integer) chip.getTag();
            boolean on = (pressed & flag) != 0;
            if (chip.isChecked() != on) chip.setChecked(on);
            if (on) {
                if (names.length() > 0) names.append(", ");
                names.append(chip.getText());
            }
        }
        String text = names.length() == 0 ? getString(R.string.controller_test_pressed_none) :
                getString(R.string.controller_test_pressed, names);
        if (!text.contentEquals(pressedView.getText())) pressedView.setText(text);
    }

    private void renderSticks() {
        sticks.set(leftX, leftY, rightX, rightY, leftTrigger, rightTrigger);
        stickValuesView.setText(getString(R.string.controller_test_stick_values, leftX, leftY, rightX, rightY,
                Math.round(leftTrigger * 100), Math.round(rightTrigger * 100)));
        axesView.setText(axesText);
        axesView.setVisibility(axesText.length() == 0 ? View.GONE : View.VISIBLE);
    }

    private void renderMotion() {
        boolean hasMotion = outputs.hasMotion();
        motionView.setTypeface(hasMotion ? Typeface.MONOSPACE : Typeface.DEFAULT);
        if (!hasMotion) {
            boolean api = usbController != null || Build.VERSION.SDK_INT >= Build.VERSION_CODES.S;
            motionView.setText(device == null && usbController == null ? R.string.controller_test_waiting_short :
                    api ? R.string.controller_test_not_available : R.string.controller_test_needs_android_12);
            return;
        }
        motionView.setText(getString(R.string.controller_test_motion_values, vector(gyro), vector(accel)));
    }

    private String vector(float[] values) {
        if (values == null || values.length < 3) return getString(R.string.controller_test_waiting_motion);
        return String.format(Locale.ROOT, "%+7.2f %+7.2f %+7.2f", values[0], values[1], values[2]);
    }

    private void renderTouch() {
        touchpadView.setText(device == null && usbController == null ? getString(R.string.controller_test_waiting_short) :
                !outputs.hasTouchpad() ? getString(R.string.controller_test_not_available) :
                touch != null ? touch : getString(R.string.controller_test_touch_none));
    }

    private String buttonName(int flag) {
        switch (flag) {
            case ControllerPacket.A_FLAG: return "A";
            case ControllerPacket.B_FLAG: return "B";
            case ControllerPacket.X_FLAG: return "X";
            case ControllerPacket.Y_FLAG: return "Y";
            case ControllerPacket.LB_FLAG: return "LB";
            case ControllerPacket.RB_FLAG: return "RB";
            case ControllerTestModel.LT_FLAG: return "LT";
            case ControllerTestModel.RT_FLAG: return "RT";
            case ControllerPacket.LS_CLK_FLAG: return "LS";
            case ControllerPacket.RS_CLK_FLAG: return "RS";
            case ControllerPacket.BACK_FLAG: return getString(R.string.controller_button_select);
            case ControllerPacket.PLAY_FLAG: return getString(R.string.controller_button_start);
            case ControllerPacket.SPECIAL_BUTTON_FLAG: return getString(R.string.controller_button_guide);
            case ControllerPacket.UP_FLAG: return "↑";
            case ControllerPacket.DOWN_FLAG: return "↓";
            case ControllerPacket.LEFT_FLAG: return "←";
            case ControllerPacket.RIGHT_FLAG: return "→";
            case ControllerPacket.TOUCHPAD_FLAG: return getString(R.string.controller_test_touchpad);
            case ControllerPacket.MISC_FLAG: return getString(R.string.controller_test_misc);
            case ControllerPacket.PADDLE1_FLAG: return "P1";
            case ControllerPacket.PADDLE2_FLAG: return "P2";
            case ControllerPacket.PADDLE3_FLAG: return "P3";
            default: return "P4";
        }
    }

    /** Both sticks as a dot in a circle, each with its trigger as a bar underneath. */
    public static class SticksView extends View {
        private final Paint outline = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint track = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final float density;
        private float lx, ly, rx, ry, lt, rt;

        public SticksView(Context context, AttributeSet attrs) {
            super(context, attrs);
            density = getResources().getDisplayMetrics().density;
            outline.setStyle(Paint.Style.STROKE);
            outline.setStrokeWidth(2 * density);
            outline.setColor(MaterialColors.getColor(context, com.google.android.material.R.attr.colorOutline, 0xFF888888));
            fill.setColor(MaterialColors.getColor(context, androidx.appcompat.R.attr.colorPrimary, 0xFFFFB300));
            track.setColor(MaterialColors.getColor(context, com.google.android.material.R.attr.colorSurfaceVariant, 0xFF444444));
        }

        void set(float lx, float ly, float rx, float ry, float lt, float rt) {
            if (lx == this.lx && ly == this.ly && rx == this.rx && ry == this.ry && lt == this.lt && rt == this.rt) return;
            this.lx = lx; this.ly = ly; this.rx = rx; this.ry = ry; this.lt = lt; this.rt = rt;
            invalidate();
        }

        @Override
        protected void onMeasure(int widthMeasureSpec, int heightMeasureSpec) {
            int width = MeasureSpec.getSize(widthMeasureSpec);
            float circle = Math.min(width / 2f - 16 * density, 140 * density);
            setMeasuredDimension(width, Math.round(circle + 28 * density));
        }

        @Override
        protected void onDraw(Canvas canvas) {
            float half = getWidth() / 2f;
            float diameter = Math.min(half - 16 * density, 140 * density);
            drawStick(canvas, half / 2, diameter, lx, ly, lt);
            drawStick(canvas, half + half / 2, diameter, rx, ry, rt);
        }

        private void drawStick(Canvas canvas, float centerX, float diameter, float x, float y, float trigger) {
            float radius = diameter / 2;
            float centerY = radius + outline.getStrokeWidth();
            canvas.drawCircle(centerX, centerY, radius - outline.getStrokeWidth(), outline);
            canvas.drawLine(centerX - radius, centerY, centerX + radius, centerY, track);
            canvas.drawLine(centerX, centerY - radius, centerX, centerY + radius, track);
            float dot = 7 * density;
            float reach = radius - dot - outline.getStrokeWidth();
            canvas.drawCircle(centerX + clamp(x) * reach, centerY + clamp(y) * reach, dot, fill);
            float top = diameter + 12 * density, bottom = top + 8 * density;
            canvas.drawRect(centerX - radius, top, centerX + radius, bottom, track);
            canvas.drawRect(centerX - radius, top, centerX - radius + diameter * Math.max(0, Math.min(1, trigger)), bottom, fill);
        }

        private static float clamp(float value) {
            return Math.max(-1, Math.min(1, value));
        }
    }
}
