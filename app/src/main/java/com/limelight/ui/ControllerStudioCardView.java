package com.limelight.ui;

import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.RectF;
import android.os.Build;
import android.os.CombinedVibration;
import android.os.SystemClock;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.os.VibratorManager;
import android.preference.PreferenceManager;
import android.text.TextPaint;
import android.text.TextUtils;
import android.util.AttributeSet;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.widget.FrameLayout;

import androidx.annotation.Nullable;
import androidx.annotation.RequiresApi;
import androidx.core.content.ContextCompat;
import androidx.core.graphics.ColorUtils;

import com.google.android.material.button.MaterialButton;
import com.google.android.material.color.MaterialColors;
import com.limelight.R;
import com.limelight.binding.input.ControllerAxisMap;
import com.limelight.binding.input.ControllerTestModel;
import com.limelight.nvstream.input.ControllerPacket;

/**
 * Interactive Visual Controller Studio header card for the Controller and Controls settings
 * screens, pairing a tactile vector controller diagram (live touch/drag sticks, triggers with
 * deadzone tick marks, press glow ripples, stick comet trails, spring-back rebound, and an
 * accessible >=48 dp Rumble Test button that drives real hardware rumble on connected
 * controllers) with a directly scrubbable stick deadzone & response curve visualizer.
 */
public final class ControllerStudioCardView extends FrameLayout {
    static final String PREF_STICK_DZ = "seekbar_deadzone";
    static final String PREF_STICK_OUTER_DZ = "seekbar_stick_outer_deadzone";
    static final String PREF_TRIGGER_DZ = "seekbar_trigger_deadzone";
    static final String PREF_SWAP_FACE = "checkbox_flip_face_buttons";
    static final String PREF_MOTION = "checkbox_gamepad_motion_sensors";
    static final String PREF_TOUCHPAD_MOUSE = "checkbox_gamepad_touchpad_as_mouse";

    private static final long RUMBLE_DURATION_MS = 520L;
    static final long HARDWARE_RUMBLE_MS = 350L;
    private static final long RIPPLE_DURATION_MS = 240L;
    private static final long TRAIL_DURATION_MS = 280L;
    private static final int TRAIL_CAP = 10;

    /** Testable seam for Android InputDevice hardware rumble pulses. */
    interface RumbleBackend {
        boolean supportsRumble(@Nullable InputDevice device);

        boolean vibrate(@Nullable InputDevice device, long durationMs);

        void stop();
    }

    private static final class PlatformRumbleBackend implements RumbleBackend {
        @Nullable private VibratorManager activeManager;
        @Nullable private Vibrator activeVibrator;

        @Override
        public boolean supportsRumble(@Nullable InputDevice device) {
            if (device == null || device.isVirtual()) return false;
            try {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    VibratorManager vm = device.getVibratorManager();
                    if (vm != null && vm.getVibratorIds().length > 0) return true;
                }
                @SuppressWarnings("deprecation")
                Vibrator v = device.getVibrator();
                return v != null && v.hasVibrator();
            } catch (RuntimeException unavailable) {
                return false;
            }
        }

        @Override
        public boolean vibrate(@Nullable InputDevice device, long durationMs) {
            stop();
            if (device == null || device.isVirtual() || durationMs <= 0L) return false;
            try {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    VibratorManager vm = device.getVibratorManager();
                    if (vm != null) {
                        int[] ids = vm.getVibratorIds();
                        if (ids.length > 0) {
                            vibrateApi31(vm, ids, durationMs);
                            activeManager = vm;
                            return true;
                        }
                    }
                }
                @SuppressWarnings("deprecation")
                Vibrator v = device.getVibrator();
                if (v != null && v.hasVibrator()) {
                    vibrateLegacy(v, durationMs);
                    activeVibrator = v;
                    return true;
                }
            } catch (RuntimeException ignored) {
                stop();
            }
            return false;
        }

        @RequiresApi(Build.VERSION_CODES.S)
        private static void vibrateApi31(VibratorManager vm, int[] ids, long durationMs) {
            CombinedVibration.ParallelCombination combo = CombinedVibration.startParallel();
            VibrationEffect effect = VibrationEffect.createOneShot(
                    durationMs, VibrationEffect.DEFAULT_AMPLITUDE);
            for (int id : ids) {
                combo.addVibrator(id, effect);
            }
            vm.vibrate(combo.combine());
        }

        @SuppressWarnings("deprecation")
        private static void vibrateLegacy(Vibrator v, long durationMs) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                v.vibrate(VibrationEffect.createOneShot(
                        durationMs, VibrationEffect.DEFAULT_AMPLITUDE));
            } else {
                v.vibrate(durationMs);
            }
        }

        @Override
        public void stop() {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && activeManager != null) {
                try {
                    activeManager.cancel();
                } catch (RuntimeException ignored) {
                }
                activeManager = null;
            }
            if (activeVibrator != null) {
                try {
                    activeVibrator.cancel();
                } catch (RuntimeException ignored) {
                }
                activeVibrator = null;
            }
        }
    }
    private static final int[] TRACKED_FLAGS = {
            ControllerPacket.A_FLAG, ControllerPacket.B_FLAG,
            ControllerPacket.X_FLAG, ControllerPacket.Y_FLAG,
            ControllerPacket.UP_FLAG, ControllerPacket.DOWN_FLAG,
            ControllerPacket.LEFT_FLAG, ControllerPacket.RIGHT_FLAG,
            ControllerPacket.LB_FLAG, ControllerPacket.RB_FLAG,
            ControllerPacket.BACK_FLAG, ControllerPacket.SPECIAL_BUTTON_FLAG,
            ControllerPacket.PLAY_FLAG,
            ControllerPacket.LS_CLK_FLAG, ControllerPacket.RS_CLK_FLAG,
    };

    private final float dp;
    private final float sp;
    private final Paint fillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint strokePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint dashedPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final TextPaint textPaint = new TextPaint(Paint.ANTI_ALIAS_FLAG);
    private final Path bodyPath = new Path();
    private final Path curvePath = new Path();
    private final Path curveAreaPath = new Path();
    private final Path plotClipPath = new Path();
    private final RectF cardRect = new RectF();
    private final RectF padRect = new RectF();
    private final RectF chartRect = new RectF();
    private final RectF pillRect = new RectF();
    private final RectF plotRect = new RectF();
    private final RectF rumblePillRect = new RectF();

    private int stickDeadzonePercent = 7;
    private int stickOuterDeadzonePercent = 0;
    private int triggerDeadzonePercent = 2;
    private boolean swapFaceButtons;
    private boolean motionEnabled;
    private boolean touchpadAsMouse;

    private final ControllerStudioInput input;
    private static final int[] FACE_KEYS = {KeyEvent.KEYCODE_BUTTON_Y, KeyEvent.KEYCODE_BUTTON_B,
            KeyEvent.KEYCODE_BUTTON_A, KeyEvent.KEYCODE_BUTTON_X};
    private static final int[] SWAPPED_KEYS = {KeyEvent.KEYCODE_BUTTON_X, KeyEvent.KEYCODE_BUTTON_A,
            KeyEvent.KEYCODE_BUTTON_B, KeyEvent.KEYCODE_BUTTON_Y};
    private static final int[] DIRECTIONS = {KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_RIGHT,
            KeyEvent.KEYCODE_DPAD_DOWN, KeyEvent.KEYCODE_DPAD_LEFT};
    private static final int[] DX = {0, 1, 0, -1}, DY = {-1, 0, 1, 0};
    private static final String[] ARROWS = {"↑", "→", "↓", "←"};
    private static final String[] FACE = {"Y", "B", "A", "X"}, SWAPPED = {"X", "A", "B", "Y"};
    private static final String[] PERCENT = new String[101];
    static {
        for (int i = 0; i <= 100; i++) PERCENT[i] = i + "%";
    }
    private float diagramScale, diagramLeft, diagramTop;
    private int touched, pointer = -1;
    private float tx, ty, downX, downY;
    private boolean dragged;
    private boolean scrubbingCurve;
    private float curveScrub = -1f;
    private java.util.function.IntConsumer editControl, buttonsChanged;

    // Real focusable >=48 dp Rumble Test button + bounded hardware rumble backend.
    private final MaterialButton rumbleButton;
    /** The buttons' part of the card, their margins included. */
    private int footerHeight;
    /** Leads to the page where the controller moves no menu; only the settings' card has it. */
    @Nullable private GlassButton testButton;
    /** What that button is for, where a wide card has room for it beside the buttons. */
    private android.widget.TextView testWords;
    private RumbleBackend rumbleBackend = new PlatformRumbleBackend();
    @Nullable private InputDevice explicitRumbleDevice;
    private boolean hardwareRumbleActive;
    private final Runnable stopHardwareRumbleTask = this::stopHardwareRumble;

    // Zero-allocation visual animation state (visual only; never alters input.output).
    private long lastDrawMs;
    private long rumbleStartMs = -1L, rumbleEndMs = -1L;
    private float visLx, visLy, visRx, visRy;
    private float lastTrailSampleLx, lastTrailSampleLy, lastTrailSampleRx, lastTrailSampleRy;
    private int prevButtonsMask;
    private final long[] buttonPressMs = new long[TRACKED_FLAGS.length];
    private final float[] buttonGlow = new float[TRACKED_FLAGS.length];
    private final float[] trailLx = new float[TRAIL_CAP], trailLy = new float[TRAIL_CAP];
    private final float[] trailRx = new float[TRAIL_CAP], trailRy = new float[TRAIL_CAP];
    private final long[] trailAtL = new long[TRAIL_CAP], trailAtR = new long[TRAIL_CAP];
    private int trailLenL, trailLenR;

    public void setOnButtonsChanged(java.util.function.IntConsumer listener) {
        buttonsChanged = listener;
        listener.accept(input.output.buttons);
    }
    private String[] badges;
    private int hint;
    private String caption, deadzoneTitle, readout;
    private int lastButtons = -1;
    private boolean highContrast;
    private boolean reducedMotion;
    private int inkColor, mutedColor, moonColor, onMoonColor, rimColor, cardFillColor, accentInkColor;
    private float fontScale = 1f;

    public void setEditor(java.util.function.IntConsumer editor) {
        editControl = editor;
        updateInput();
    }

    /** The settings screen only observes. The tester owns any navigation it suppresses. */
    public void observe(KeyEvent event) {
        if (input.key(event)) {
            refreshRumbleButtonState();
            updateInput();
        }
    }

    public void observe(MotionEvent event) {
        if (input.move(event)) {
            refreshRumbleButtonState();
            updateInput();
        }
    }

    public void showUsb(int buttons, float lx, float ly, float rx, float ry, float lt, float rt) {
        input.usb(buttons, lx, ly, rx, ry, lt, rt);
        updateInput();
    }

    public void showUsbMappings(int vendorId, int productId) {
        input.selectUsb(vendorId, productId);
        refreshRumbleButtonState();
        updateInput();
    }

    public void showMappings(String deviceKey) {
        input.reload(deviceKey);
        refreshRumbleButtonState();
        updateInput();
    }

    public void deviceRemoved(int id) {
        if (explicitRumbleDevice != null && explicitRumbleDevice.getId() == id) {
            explicitRumbleDevice = null;
        }
        stopRumble();
        input.removed(id);
        refreshRumbleButtonState();
        updateInput();
    }

    /** Binds the currently selected controller for hardware rumble testing and updates button copy. */
    public void setRumbleDevice(@Nullable InputDevice device) {
        if (explicitRumbleDevice != device) {
            stopHardwareRumble();
            explicitRumbleDevice = device;
        }
        refreshRumbleButtonState();
    }

    /** Puts the button that starts the controller test into the card, before the rumble test. */
    public void setOnTest(Runnable open) {
        testButton = (GlassButton) android.view.LayoutInflater.from(getContext())
                .inflate(R.layout.settings_button_main, this, false);
        testButton.setId(R.id.controller_studio_test);
        testButton.setText(R.string.controller_test_open);
        testButton.setOnClickListener(v -> open.run());
        addView(testButton, 0);
        testWords = new android.widget.TextView(getContext());
        testWords.setText(R.string.controller_test_try);
        androidx.core.widget.TextViewCompat.setTextAppearance(testWords, R.style.TextAppearance_Nightjar_Label);
        testWords.setTextColor(mutedColor);
        testWords.setMaxLines(2);
        addView(testWords);
    }

    /** Left and right go between the two buttons: the settings take an unused left as the way back to their sections. */
    @Override public boolean dispatchKeyEvent(KeyEvent event) {
        if (super.dispatchKeyEvent(event)) return true;
        if (testButton == null || event.getAction() != KeyEvent.ACTION_DOWN || !event.hasNoModifiers()) return false;
        boolean stacked = testButton.getBottom() <= rumbleButton.getTop();
        View left = testButton.getLeft() < rumbleButton.getLeft() ? testButton : rumbleButton;
        View right = left == testButton ? rumbleButton : testButton;
        if (stacked) return false;
        if (event.getKeyCode() == KeyEvent.KEYCODE_DPAD_RIGHT && left.hasFocus()) return right.requestFocus();
        return event.getKeyCode() == KeyEvent.KEYCODE_DPAD_LEFT && right.hasFocus() && left.requestFocus();
    }

    /** Refreshes the Rumble Test button label and accessibility state after controller changes. */
    public void refreshRumbleButtonState() {
        InputDevice target = resolveRumbleDevice();
        boolean supported = target != null && rumbleBackend.supportsRumble(target);
        rumbleButton.setText(supported
                ? R.string.controller_studio_rumble_test
                : R.string.controller_studio_rumble_visual_only);
        if (supported) {
            rumbleButton.setContentDescription(getResources().getString(R.string.controller_studio_rumble_test));
        } else if (target != null) {
            rumbleButton.setContentDescription(
                    getResources().getString(R.string.controller_studio_rumble_unsupported_a11y));
        } else {
            rumbleButton.setContentDescription(
                    getResources().getString(R.string.controller_studio_rumble_visual_only));
        }
    }

    /** Returns the real focusable, TalkBack-accessible (>=48 dp) Rumble Test button. */
    public MaterialButton rumbleButton() {
        return rumbleButton;
    }

    /** Test seam for injecting a deterministic rumble backend in JVM unit tests. */
    void setRumbleBackendForTest(RumbleBackend backend) {
        stopHardwareRumble();
        rumbleBackend = backend != null ? backend : new PlatformRumbleBackend();
        refreshRumbleButtonState();
    }

    @Nullable
    private InputDevice resolveRumbleDevice() {
        if (explicitRumbleDevice != null && !explicitRumbleDevice.isVirtual()) {
            return explicitRumbleDevice;
        }
        InputDevice fromInput = input.activeDevice();
        if (fromInput != null && !fromInput.isVirtual()) {
            return fromInput;
        }
        int[] ids = InputDevice.getDeviceIds();
        if (ids != null) {
            for (int id : ids) {
                InputDevice candidate = InputDevice.getDevice(id);
                if (candidate != null && !candidate.isVirtual()
                        && ((candidate.getSources() & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD
                        || (candidate.getSources() & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK)) {
                    return candidate;
                }
            }
        }
        return null;
    }

    /** Fires the interactive visual wave and, when supported, a short bounded hardware rumble pulse. */
    public void triggerRumblePreview() {
        stopHardwareRumble();
        long now = SystemClock.uptimeMillis();
        rumbleStartMs = now;
        rumbleEndMs = now + RUMBLE_DURATION_MS;
        refreshRumbleButtonState();
        InputDevice target = resolveRumbleDevice();
        if (target != null && rumbleBackend.vibrate(target, HARDWARE_RUMBLE_MS)) {
            hardwareRumbleActive = true;
            postDelayed(stopHardwareRumbleTask, HARDWARE_RUMBLE_MS + 40L);
        } else {
            Haptics.feedback(this, Haptics.Event.SNAP_GRID);
        }
        postInvalidateOnAnimation();
    }

    /** Immediately stops any active hardware rumble pulse and visual rumble wave. */
    public void stopRumble() {
        stopHardwareRumble();
        rumbleStartMs = rumbleEndMs = -1L;
        invalidate();
    }

    private void stopHardwareRumble() {
        removeCallbacks(stopHardwareRumbleTask);
        if (hardwareRumbleActive) {
            hardwareRumbleActive = false;
            rumbleBackend.stop();
        }
    }

    /** Whether the visual rumble preview pulse is currently active. */
    boolean isRumblePreviewActive() {
        return rumbleEndMs > SystemClock.uptimeMillis();
    }

    /** Whether a hardware rumble pulse is currently active on the connected controller. */
    boolean isHardwareRumbleActive() {
        return hardwareRumbleActive;
    }

    public void clearInput() {
        stopHardwareRumble();
        pointer = -1;
        touched = 0;
        scrubbingCurve = false;
        curveScrub = -1f;
        visLx = visLy = visRx = visRy = 0f;
        lastTrailSampleLx = lastTrailSampleLy = lastTrailSampleRx = lastTrailSampleRy = 0f;
        trailLenL = trailLenR = 0;
        rumbleStartMs = rumbleEndMs = -1L;
        java.util.Arrays.fill(buttonGlow, 0f);
        java.util.Arrays.fill(buttonPressMs, 0L);
        prevButtonsMask = 0;
        input.reset();
        updateInput();
    }

    @Override protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        resolveThemeColors();
        refreshRumbleButtonState();
    }

    @Override protected void onConfigurationChanged(android.content.res.Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        resolveThemeColors();
    }

    @Override public void onWindowFocusChanged(boolean hasWindowFocus) {
        super.onWindowFocusChanged(hasWindowFocus);
        if (!hasWindowFocus) {
            stopRumble();
        }
    }

    @Override protected void onVisibilityChanged(View changedView, int visibility) {
        super.onVisibilityChanged(changedView, visibility);
        if (visibility != VISIBLE) {
            stopRumble();
        }
    }

    @Override protected void onDetachedFromWindow() {
        clearInput();
        super.onDetachedFromWindow();
    }

    private void updateInput() {
        input.update(stickDeadzonePercent, stickOuterDeadzonePercent, triggerDeadzonePercent,
                swapFaceButtons, touched, tx, ty, curveScrub);
        int nextHint = editControl == null ? R.string.controller_live_try : R.string.controller_live_edit;
        int flags = input.output.buttons;
        long now = SystemClock.uptimeMillis();
        for (int i = 0; i < TRACKED_FLAGS.length; i++) {
            boolean down = (flags & TRACKED_FLAGS[i]) != 0;
            boolean was = (prevButtonsMask & TRACKED_FLAGS[i]) != 0;
            if (down && !was) {
                buttonPressMs[i] = now;
                buttonGlow[i] = 1f;
            } else if (down) {
                buttonGlow[i] = 1f;
            }
        }
        prevButtonsMask = flags;

        if (nextHint != hint || lastButtons != flags) {
            hint = nextHint;
            if (flags != lastButtons && buttonsChanged != null) buttonsChanged.accept(flags);
            lastButtons = flags;
            StringBuilder pressed = new StringBuilder();
            for (int flag : ControllerTestModel.BUTTONS) {
                if ((flag & flags) == 0) continue;
                if (pressed.length() > 0) pressed.append(" · ");
                pressed.append(buttonName(getContext(), flag));
            }
            caption = pressed.length() == 0 ? getResources().getString(hint)
                    : getResources().getString(R.string.controller_test_pressed, pressed);
            updateAccessibilitySummary();
        }
        postInvalidateOnAnimation();
    }

    private int hit(float x, float y) {
        if (y < 0 || y > 164 || x < 0 || x > 300) return 0;
        if (y <= 41 && Math.abs(x - 150) > 24 && Math.abs(x - 150) < 112) {
            if (y <= 21) return x < 150 ? KeyEvent.KEYCODE_BUTTON_L2 : KeyEvent.KEYCODE_BUTTON_R2;
            return x < 150 ? KeyEvent.KEYCODE_BUTTON_L1 : KeyEvent.KEYCODE_BUTTON_R1;
        }
        if (Math.hypot(x - 61, y - 79) <= 30) return KeyEvent.KEYCODE_BUTTON_THUMBL;
        if (Math.hypot(x - 193, y - 113) <= 26) return KeyEvent.KEYCODE_BUTTON_THUMBR;
        if (Math.hypot(x - 107, y - 115) <= 32) return DIRECTIONS[direction(x - 107, y - 115)];
        if (Math.hypot(x - 243, y - 87) <= 38) return FACE_KEYS[direction(x - 243, y - 87)];
        if (y >= 46 && y <= 81 && x >= 103 && x <= 197) {
            if (x < 135) return KeyEvent.KEYCODE_BUTTON_SELECT;
            return x < 165 ? KeyEvent.KEYCODE_BUTTON_MODE : KeyEvent.KEYCODE_BUTTON_START;
        }
        return 0;
    }

    private static int direction(float x, float y) {
        return Math.abs(x) > Math.abs(y) ? (x > 0 ? 1 : 3) : (y > 0 ? 2 : 0);
    }

    @Override public boolean onTouchEvent(MotionEvent event) {
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN) {
            downX = event.getX();
            downY = event.getY();
            dragged = false;
            scrubbingCurve = false;

            // 1. Directly scrubbable Stick Deadzone & Response Curve plot.
            float plotSlop = 8f * dp;
            if (!plotRect.isEmpty()
                    && downX >= plotRect.left - plotSlop && downX <= plotRect.right + plotSlop
                    && downY >= plotRect.top - plotSlop && downY <= plotRect.bottom + plotSlop) {
                scrubbingCurve = true;
                pointer = event.getPointerId(0);
                if (getParent() != null) getParent().requestDisallowInterceptTouchEvent(true);
                curveScrub = clamp01((downX - plotRect.left) / Math.max(1f, plotRect.width()));
                updateInput();
                return true;
            }

            // 2. Interactive Controller hardware diagram controls.
            if (diagramScale > 0) {
                touched = hit((downX - diagramLeft) / diagramScale, (downY - diagramTop) / diagramScale);
                if (touched == 0) return super.onTouchEvent(event);
                pointer = event.getPointerId(0);
                if (analogTouch() && getParent() != null) getParent().requestDisallowInterceptTouchEvent(true);
            } else {
                return super.onTouchEvent(event);
            }
        }
        if (pointer == -1) return super.onTouchEvent(event);
        int index = event.findPointerIndex(pointer);
        boolean cancel = action == MotionEvent.ACTION_CANCEL || index == -1;

        if (scrubbingCurve) {
            if (cancel || action == MotionEvent.ACTION_UP ||
                    (action == MotionEvent.ACTION_POINTER_UP && event.getActionIndex() == index)) {
                scrubbingCurve = false;
                curveScrub = -1f;
                pointer = -1;
            } else {
                curveScrub = clamp01((event.getX(index) - plotRect.left) / Math.max(1f, plotRect.width()));
            }
            updateInput();
            return true;
        }

        if (!cancel) {
            float x = (event.getX(index) - diagramLeft) / diagramScale;
            float y = (event.getY(index) - diagramTop) / diagramScale;
            dragged |= Math.hypot(event.getX(index) - downX, event.getY(index) - downY) >
                    android.view.ViewConfiguration.get(getContext()).getScaledTouchSlop();
            if (touched == KeyEvent.KEYCODE_BUTTON_L2 || touched == KeyEvent.KEYCODE_BUTTON_R2) {
                float raw = (x - (touched == KeyEvent.KEYCODE_BUTTON_L2 ? 48 : 174)) / 78f;
                tx = raw >= 0.999f ? 1f : Math.max(0f, raw);
            } else {
                boolean left = touched == KeyEvent.KEYCODE_BUTTON_THUMBL;
                tx = (x - (left ? 61 : 193)) / 23;
                ty = (y - (left ? 79 : 113)) / 23;
                float length = Math.max(1, (float) Math.hypot(tx, ty));
                tx /= length;
                ty /= length;
            }
        }
        if (cancel || action == MotionEvent.ACTION_UP ||
                (action == MotionEvent.ACTION_POINTER_UP && event.getActionIndex() == index)) {
            int control = touched;
            touched = 0;
            pointer = -1;
            if (!cancel && !dragged && editControl != null) {
                performClick();
                editControl.accept(control);
            }
        }
        updateInput();
        return true;
    }

    @Override public boolean performClick() {
        return super.performClick();
    }

    private boolean analogTouch() {
        return touched == KeyEvent.KEYCODE_BUTTON_THUMBL || touched == KeyEvent.KEYCODE_BUTTON_THUMBR ||
                touched == KeyEvent.KEYCODE_BUTTON_L2 || touched == KeyEvent.KEYCODE_BUTTON_R2;
    }

    public static String buttonName(Context context, int flag) {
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
            case ControllerPacket.BACK_FLAG: return context.getString(R.string.controller_button_select);
            case ControllerPacket.PLAY_FLAG: return context.getString(R.string.controller_button_start);
            case ControllerPacket.SPECIAL_BUTTON_FLAG: return context.getString(R.string.controller_button_guide);
            case ControllerPacket.UP_FLAG: return "↑";
            case ControllerPacket.DOWN_FLAG: return "↓";
            case ControllerPacket.LEFT_FLAG: return "←";
            case ControllerPacket.RIGHT_FLAG: return "→";
            case ControllerPacket.TOUCHPAD_FLAG: return context.getString(R.string.controller_test_touchpad);
            case ControllerPacket.MISC_FLAG: return context.getString(R.string.controller_test_misc);
            case ControllerPacket.PADDLE1_FLAG: return "P1";
            case ControllerPacket.PADDLE2_FLAG: return "P2";
            case ControllerPacket.PADDLE3_FLAG: return "P3";
            default: return "P4";
        }
    }

    public ControllerStudioCardView(Context context) {
        this(context, null);
    }

    public ControllerStudioCardView(Context context, AttributeSet attrs) {
        super(context, attrs);
        setWillNotDraw(false);
        setDescendantFocusability(FOCUS_AFTER_DESCENDANTS);
        input = new ControllerStudioInput(context);
        dp = context.getResources().getDisplayMetrics().density;
        sp = context.getResources().getDisplayMetrics().scaledDensity;
        strokePaint.setStyle(Paint.Style.STROKE);
        strokePaint.setStrokeCap(Paint.Cap.ROUND);
        strokePaint.setStrokeJoin(Paint.Join.ROUND);
        dashedPaint.setStyle(Paint.Style.STROKE);
        dashedPaint.setStrokeCap(Paint.Cap.ROUND);
        dashedPaint.setPathEffect(new android.graphics.DashPathEffect(new float[] {4f * dp, 3f * dp}, 0f));
        textPaint.setTypeface(AppTheme.strongFace(context));
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_YES);

        rumbleButton = new MaterialButton(context, null, R.attr.nightjarButtonTonalStyle);
        rumbleButton.setId(R.id.controller_studio_rumble_test);
        rumbleButton.setAllCaps(false);
        rumbleButton.setFocusable(true);
        rumbleButton.setClickable(true);
        rumbleButton.setIconResource(R.drawable.ic_pulse);
        int minTouch = getResources().getDimensionPixelSize(R.dimen.nj_size_touch_min);
        rumbleButton.setMinHeight(minTouch);
        rumbleButton.setMinimumHeight(minTouch);
        rumbleButton.setOnClickListener(v -> triggerRumblePreview());
        // Its focus ring stands outside it.
        setClipChildren(false);
        setClipToPadding(false);
        addView(rumbleButton, new LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT));

        resolveThemeColors();
        refreshRumbleButtonState();
        syncFromPreferences(PreferenceManager.getDefaultSharedPreferences(context));
    }

    private void resolveThemeColors() {
        Context ctx = getContext();
        highContrast = AppTheme.isHighContrast(ctx);
        reducedMotion = Motion.reduced(ctx);
        inkColor = highContrast
                ? 0xFFFFFFFF
                : MaterialColors.getColor(this, com.google.android.material.R.attr.colorOnSurface, 0xFFF5F7FA);
        mutedColor = highContrast
                ? 0xFFFFFFFF
                : MaterialColors.getColor(this, com.google.android.material.R.attr.colorOnSurfaceVariant, 0xFFB8C0CC);
        moonColor = highContrast
                ? ContextCompat.getColor(ctx, R.color.nj_hc_color_moon)
                : MaterialColors.getColor(this, androidx.appcompat.R.attr.colorPrimary,
                        ContextCompat.getColor(ctx, R.color.nj_color_moon));
        onMoonColor = resolvePrimaryButtonInk(
                MaterialColors.getColor(this, com.google.android.material.R.attr.colorOnPrimary, 0xFF111318),
                moonColor);
        int surface = MaterialColors.getColor(this, com.google.android.material.R.attr.colorSurfaceContainerHigh, 0xFF171B24);
        rimColor = highContrast
                ? ContextCompat.getColor(ctx, R.color.nj_hc_color_rim)
                : MaterialColors.getColor(this, R.attr.glassGroupRim, ColorUtils.setAlphaComponent(inkColor, 0x24));
        cardFillColor = highContrast ? 0xFF000000 : ColorUtils.setAlphaComponent(surface, 0xEB);
        accentInkColor = resolveAccentInk(moonColor, cardFillColor, inkColor, highContrast);
        fontScale = Math.max(1f, getResources().getConfiguration().fontScale);
    }

    private static int percentage(SharedPreferences prefs, String key, int fallback, int min, int max) {
        try {
            return clamp(prefs.getInt(key, fallback), min, max);
        } catch (ClassCastException oldPreference) {
            return fallback;
        }
    }

    /** Synchronizes diagram highlights and response curve with the current controller preferences. */
    public void syncFromPreferences(SharedPreferences prefs) {
        if (prefs == null) return;
        resolveThemeColors();
        stickDeadzonePercent = percentage(prefs, PREF_STICK_DZ, 7, -20, 20);
        stickOuterDeadzonePercent = percentage(prefs, PREF_STICK_OUTER_DZ, 0, 0, 50);
        triggerDeadzonePercent = percentage(prefs, PREF_TRIGGER_DZ, 2, 0, 30);
        swapFaceButtons = prefs.getBoolean(PREF_SWAP_FACE, false);
        motionEnabled = Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
                && prefs.getBoolean(PREF_MOTION, Build.VERSION.SDK_INT != Build.VERSION_CODES.S);
        touchpadAsMouse = prefs.getBoolean(PREF_TOUCHPAD_MOUSE, false);
        String order = swapFaceButtons ? "B·A·Y·X" : "A·B·X·Y";
        String touchpad = getResources().getString(R.string.controller_studio_touchpad);
        badges = Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
                ? new String[] {order, getResources().getString(R.string.controller_studio_gyro), touchpad}
                : new String[] {order, touchpad};
        refreshRumbleButtonState();
        lastButtons = -1;
        deadzoneTitle = getResources().getString(R.string.title_seekbar_deadzone);
        readout = deadzoneReadout();
        input.reload();
        updateInput();
        requestLayout();
        invalidate();
    }

    /** Applies a local draft without touching the player's settings or releasing held controls. */
    void previewDeadzones(int inner, int outer, int trigger) {
        stickDeadzonePercent = inner;
        stickOuterDeadzonePercent = outer;
        triggerDeadzonePercent = trigger;
        readout = deadzoneReadout();
        updateInput();
        updateAccessibilitySummary();
    }

    public int stickDeadzonePercent() {
        return stickDeadzonePercent;
    }

    public int stickOuterDeadzonePercent() {
        return stickOuterDeadzonePercent;
    }

    public int triggerDeadzonePercent() {
        return triggerDeadzonePercent;
    }

    public boolean facesSwapped() {
        return swapFaceButtons;
    }

    public boolean motionEnabled() {
        return motionEnabled;
    }

    /**
     * Piecewise stick magnitude response matching {@code nightjar_policy::controller::deadzone::apply_stick_deadzone}:
     * positive {@code deadzonePercent} drops {@code <= r} to 0 and passes outer deflections raw;
     * zero or negative anti-deadzone drops {@code <= 0.01} to 0 and remaps {@code [0.01, 1]} to {@code [|r|, 1]}.
     */
    static float stickOutput(float input, int deadzonePercent) {
        return stickOutput(input, deadzonePercent, 0);
    }

    /**
     * Piecewise stick magnitude response matching {@code nightjar_policy::controller::deadzone::apply_stick_deadzone_range},
     * including optional outer deadzone saturation ({@code outerDeadzonePercent} in {@code 0..=50}).
     */
    static float stickOutput(float input, int deadzonePercent, int outerDeadzonePercent) {
        float x = Math.max(0f, Math.min(1f, input));
        float r = deadzonePercent / 100f;
        float outer = Math.max(0f, Math.min(0.5f, outerDeadzonePercent / 100f));
        if (outer <= 0f) {
            if (r > 0f) {
                return x <= r ? 0f : x;
            }
            if (x <= 0.01f) {
                return 0f;
            }
            float anti = -r;
            return Math.min(1f, anti + x * (1f - anti));
        }
        float outerLimit = 1f - outer;
        if (r > 0f) {
            if (x <= r) {
                return 0f;
            }
            if (outerLimit <= r) {
                return 1f;
            }
            return Math.max(0f, Math.min(1f, (x - r) / (outerLimit - r)));
        }
        if (x <= 0.01f) {
            return 0f;
        }
        float anti = Math.max(0f, Math.min(1f, -r));
        float norm = Math.max(0f, Math.min(1f, x / outerLimit));
        return Math.max(0f, Math.min(1f, anti + norm * (1f - anti)));
    }

    static int resolvePrimaryButtonInk(int candidateOnPrimary, int moonFill) {
        int opaqueFill = ColorUtils.setAlphaComponent(moonFill, 0xFF);
        int opaqueCandidate = ColorUtils.setAlphaComponent(candidateOnPrimary, 0xFF);
        if (ColorUtils.calculateContrast(opaqueCandidate, opaqueFill) >= 4.5) {
            return opaqueCandidate;
        }
        return ColorUtils.calculateContrast(0xFFFFFFFF, opaqueFill)
                >= ColorUtils.calculateContrast(0xFF111318, opaqueFill)
                ? 0xFFFFFFFF
                : 0xFF111318;
    }

    /**
     * Resolves accent text ink on {@code surfaceFill} so readouts and active pills always meet the
     * WCAG contrast floor ({@code >= 4.5:1}, or {@code >= 7.0:1} under High Contrast) across Night,
     * Day, OLED, and High-Contrast themes.
     */
    static int resolveAccentInk(int candidateAccent, int surfaceFill, int fallbackInk, boolean highContrast) {
        double floor = highContrast ? 7.0 : 4.5;
        int opaqueBg = ColorUtils.setAlphaComponent(surfaceFill, 0xFF);
        int opaqueCandidate = ColorUtils.setAlphaComponent(candidateAccent, 0xFF);
        if (ColorUtils.calculateContrast(opaqueCandidate, opaqueBg) >= floor) {
            return opaqueCandidate;
        }
        int opaqueFallback = ColorUtils.setAlphaComponent(fallbackInk, 0xFF);
        if (ColorUtils.calculateContrast(opaqueFallback, opaqueBg) >= floor) {
            return opaqueFallback;
        }
        return ColorUtils.calculateContrast(0xFFFFFFFF, opaqueBg)
                >= ColorUtils.calculateContrast(0xFF111318, opaqueBg)
                ? 0xFFFFFFFF
                : 0xFF111318;
    }

    private void updateAccessibilitySummary() {
        String faces = swapFaceButtons ? "B A Y X" : "A B X Y";
        String summary = getResources().getString(
                R.string.controller_studio_a11y_summary,
                faces, stickDeadzonePercent, triggerDeadzonePercent);
        if (stickOuterDeadzonePercent > 0) {
            summary += ", " + getResources().getString(R.string.title_seekbar_stick_outer_deadzone)
                    + " " + java.text.NumberFormat.getPercentInstance(
                            getResources().getConfiguration().locale).format(stickOuterDeadzonePercent / 100.0);
        }
        setContentDescription(caption + ". " + summary);
    }

    /**
     * Maps a normalized physical stick deflection in {@code [0, 1]} to a radius fraction inside
     * the stick well so inner and outer deadzone rings share one consistent scale and never cross.
     */
    static float stickRingShare(float deflectionFraction) {
        float clamped = Math.max(0f, Math.min(1f, deflectionFraction));
        return 0.10f + 0.85f * clamped;
    }

    String deadzoneReadout() {
        if (stickOuterDeadzonePercent > 0) {
            return getResources().getString(
                    R.string.controller_studio_deadzone_readout_outer,
                    stickDeadzonePercent, stickOuterDeadzonePercent, triggerDeadzonePercent);
        }
        return getResources().getString(
                R.string.controller_studio_deadzone_readout,
                stickDeadzonePercent, triggerDeadzonePercent);
    }

    @Override
    protected void onMeasure(int widthMeasureSpec, int heightMeasureSpec) {
        int width = MeasureSpec.getSize(widthMeasureSpec);
        if (getVisibility() == GONE) {
            setMeasuredDimension(width, 0);
            return;
        }
        int minTouch = getResources().getDimensionPixelSize(R.dimen.nj_size_touch_min);
        int innerAvailW = Math.max(0, width - Math.round(44 * dp));
        rumbleButton.measure(
                MeasureSpec.makeMeasureSpec(innerAvailW, MeasureSpec.AT_MOST),
                MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED));
        int buttonH = Math.max(minTouch, rumbleButton.getMeasuredHeight());
        if (testButton != null) {
            testButton.measure(
                    MeasureSpec.makeMeasureSpec(innerAvailW, MeasureSpec.AT_MOST),
                    MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED));
            int testH = Math.max(minTouch, testButton.getMeasuredHeight());
            boolean row = buttonsShareARow(innerAvailW);
            buttonH = row ? Math.max(buttonH, testH) : buttonH + buttonGap() + testH;
            int room = innerAvailW - testButton.getMeasuredWidth() - rumbleButton.getMeasuredWidth() - 3 * buttonGap();
            testWords.setVisibility(row && room >= 180 * dp ? VISIBLE : INVISIBLE);
            testWords.measure(MeasureSpec.makeMeasureSpec(Math.max(0, room), MeasureSpec.AT_MOST),
                    MeasureSpec.makeMeasureSpec(buttonH, MeasureSpec.AT_MOST));
        }
        footerHeight = buttonH + Math.round(18 * dp);
        float footerDp = footerHeight / dp;

        boolean wide = width >= Math.round(520 * dp);
        boolean tv = ControlCenterCards.television(getContext());
        float fontScale = Math.max(1f, getResources().getConfiguration().fontScale);
        // On TV wide panes (e.g. 960x540dp), keep the card compact (~264dp) so the first focusable
        // row below the header fits inside the viewport with its top gap and focus ring unclipped.
        float base = (tv && wide ? 198f : (wide ? 268f : 382f)) + footerDp;
        float scaled = base * (tv ? 1.25f : 1f);
        if (tv && wide) {
            // Reserve room for the first focusable row below the diagram on a short TV.
            // Grow for larger text after fitting the diagram, so labels still have room.
            float screenHeight = getResources().getDisplayMetrics().heightPixels / dp;
            scaled = Math.max(base, Math.min(scaled, screenHeight * 0.44f));
        }
        scaled += (fontScale - 1f) * (wide ? 80f : 104f);
        int desiredHeight = Math.round(scaled * dp);
        setMeasuredDimension(width, resolveSize(desiredHeight, heightMeasureSpec));
    }

    private int buttonGap() {
        return getResources().getDimensionPixelSize(R.dimen.space_s);
    }

    private boolean buttonsShareARow(int width) {
        return testButton.getMeasuredWidth() + buttonGap() + rumbleButton.getMeasuredWidth() <= width;
    }

    @Override
    protected void onLayout(boolean changed, int left, int top, int right, int bottom) {
        int w = right - left;
        int h = bottom - top;
        if (w <= 0 || h <= 0 || getVisibility() == GONE) {
            rumblePillRect.setEmpty();
            return;
        }
        int minTouch = getResources().getDimensionPixelSize(R.dimen.nj_size_touch_min);
        int padX = Math.round((8f + 14f) * dp);
        int cardBottom = h - Math.round(10f * dp);
        int innerBottom = cardBottom - Math.round(10f * dp);
        boolean rtl = getLayoutDirection() == LAYOUT_DIRECTION_RTL;
        int beforeRumble = 0;
        if (testButton != null) {
            int tw = testButton.getMeasuredWidth();
            int th = Math.max(minTouch, testButton.getMeasuredHeight());
            boolean row = buttonsShareARow(Math.max(0, w - 2 * padX));
            int bottomEdge = row ? innerBottom
                    : innerBottom - Math.max(minTouch, rumbleButton.getMeasuredHeight()) - buttonGap();
            int tl = rtl ? w - padX - tw : padX;
            testButton.layout(tl, bottomEdge - th, tl + tw, bottomEdge);
            if (row) beforeRumble = tw + buttonGap();
        }
        int bw = Math.min(Math.max(0, w - 2 * padX), rumbleButton.getMeasuredWidth());
        int bh = Math.max(minTouch, rumbleButton.getMeasuredHeight());
        int bt = Math.max(0, innerBottom - bh);
        int bl = rtl ? (w - padX - beforeRumble - bw) : padX + beforeRumble;
        rumbleButton.layout(bl, bt, bl + bw, bt + bh);
        rumblePillRect.set(bl, bt, bl + bw, bt + bh);
        if (testButton != null && testWords.getVisibility() == VISIBLE) {
            int ww = testWords.getMeasuredWidth(), wh = testWords.getMeasuredHeight();
            int wl = rtl ? bl - 2 * buttonGap() - ww : bl + bw + 2 * buttonGap();
            int wt = bt + (bh - wh) / 2;
            testWords.layout(wl, wt, wl + ww, wt + wh);
        }
    }

    private boolean stepAnimations(long now, boolean reduced) {
        float dt = lastDrawMs > 0 && now >= lastDrawMs ? Math.min(0.067f, (now - lastDrawMs) / 1000f) : 0f;
        lastDrawMs = now;
        boolean animate = false;

        // Smooth visual rebound for Left & Right stick pucks (output itself stays instantaneous).
        float targetLx = input.output.lx / 32767f;
        float targetLy = input.output.ly / 32767f;
        float targetRx = input.output.rx / 32767f;
        float targetRy = input.output.ry / 32767f;
        if (reduced) {
            visLx = targetLx;
            visLy = targetLy;
            visRx = targetRx;
            visRy = targetRy;
        } else {
            float follow = dt <= 0f ? 1f : 1f - (float) Math.exp(-26f * dt);
            float rebound = dt <= 0f ? 1f : 1f - (float) Math.exp(-16f * dt);
            visLx = approach(visLx, targetLx, targetLx != 0f ? follow : rebound);
            visLy = approach(visLy, targetLy, targetLy != 0f ? follow : rebound);
            visRx = approach(visRx, targetRx, targetRx != 0f ? follow : rebound);
            visRy = approach(visRy, targetRy, targetRy != 0f ? follow : rebound);
            if (visLx != targetLx || visLy != targetLy || visRx != targetRx || visRy != targetRy) {
                animate = true;
            }
        }

        // Stick motion trails (zero allocation ring buffers). Stationary/drifting sticks expire once
        // and never spin continuous idle repaints.
        float rawLyUp = -input.rawLy;
        float rawRyUp = -input.rawRy;
        trailLenL = updateTrail(now, reduced, input.rawLx, rawLyUp,
                trailLx, trailLy, trailAtL, trailLenL, lastTrailSampleLx, lastTrailSampleLy);
        if (input.rawLx * input.rawLx + rawLyUp * rawLyUp <= 0.0025f) {
            lastTrailSampleLx = 0f;
            lastTrailSampleLy = 0f;
        } else if (trailLenL > 0 && trailAtL[trailLenL - 1] == now) {
            lastTrailSampleLx = input.rawLx;
            lastTrailSampleLy = rawLyUp;
        }
        trailLenR = updateTrail(now, reduced, input.rawRx, rawRyUp,
                trailRx, trailRy, trailAtR, trailLenR, lastTrailSampleRx, lastTrailSampleRy);
        if (input.rawRx * input.rawRx + rawRyUp * rawRyUp <= 0.0025f) {
            lastTrailSampleRx = 0f;
            lastTrailSampleRy = 0f;
        } else if (trailLenR > 0 && trailAtR[trailLenR - 1] == now) {
            lastTrailSampleRx = input.rawRx;
            lastTrailSampleRy = rawRyUp;
        }
        if (trailLenL > 0 || trailLenR > 0) animate = true;

        // Button press glow decay & ripples.
        int flags = input.output.buttons;
        for (int i = 0; i < TRACKED_FLAGS.length; i++) {
            boolean down = (flags & TRACKED_FLAGS[i]) != 0;
            if (down) {
                buttonGlow[i] = 1f;
            } else if (reduced) {
                buttonGlow[i] = 0f;
            } else if (buttonGlow[i] > 0f) {
                buttonGlow[i] = Math.max(0f, buttonGlow[i] - dt / 0.16f);
                if (buttonGlow[i] > 0f) animate = true;
            }
            if (!reduced && buttonPressMs[i] > 0 && now >= buttonPressMs[i] && now - buttonPressMs[i] < RIPPLE_DURATION_MS) {
                animate = true;
            }
        }

        if (rumbleEndMs > now) animate = true;
        return animate;
    }

    private static float approach(float current, float target, float factor) {
        float next = current + (target - current) * factor;
        return Math.abs(next - target) < 0.002f ? target : next;
    }

    private static int updateTrail(long now, boolean reduced, float x, float y,
                                   float[] xs, float[] ys, long[] ats, int len,
                                   float lastSampleX, float lastSampleY) {
        if (reduced) return 0;
        if (x * x + y * y > 0.0025f) {
            double movedFromLast = Math.hypot(lastSampleX - x, lastSampleY - y);
            boolean push = len == 0
                    ? movedFromLast > 0.045
                    : Math.hypot(xs[len - 1] - x, ys[len - 1] - y) > 0.045;
            if (push) {
                if (len < TRAIL_CAP) {
                    xs[len] = x;
                    ys[len] = y;
                    ats[len] = now;
                    len++;
                } else {
                    System.arraycopy(xs, 1, xs, 0, TRAIL_CAP - 1);
                    System.arraycopy(ys, 1, ys, 0, TRAIL_CAP - 1);
                    System.arraycopy(ats, 1, ats, 0, TRAIL_CAP - 1);
                    xs[TRAIL_CAP - 1] = x;
                    ys[TRAIL_CAP - 1] = y;
                    ats[TRAIL_CAP - 1] = now;
                }
            }
        }
        int write = 0;
        for (int i = 0; i < len; i++) {
            if (now >= ats[i] && now - ats[i] < TRAIL_DURATION_MS) {
                xs[write] = xs[i];
                ys[write] = ys[i];
                ats[write] = ats[i];
                write++;
            }
        }
        return write;
    }

    private int flagSlot(int buttonFlag) {
        for (int i = 0; i < TRACKED_FLAGS.length; i++) {
            if (TRACKED_FLAGS[i] == buttonFlag) return i;
        }
        return -1;
    }

    @Override
    protected void onDraw(Canvas canvas) {
        super.onDraw(canvas);
        if (getWidth() <= 0 || getHeight() <= 0 || getVisibility() == GONE) return;

        long now = SystemClock.uptimeMillis();
        boolean reduced = reducedMotion;
        boolean keepAnimating = stepAnimations(now, reduced);

        boolean highContrast = this.highContrast;
        int ink = inkColor;
        int muted = mutedColor;
        int moon = moonColor;
        int onMoon = onMoonColor;
        int rim = rimColor;
        int cardFill = cardFillColor;
        int accentInk = accentInkColor;

        float gutterH = 8 * dp;
        float gutterTop = 6 * dp;
        float gutterBottom = 10 * dp;
        cardRect.set(gutterH, gutterTop, getWidth() - gutterH, getHeight() - gutterBottom);
        float radius = 18 * dp;

        fillPaint.setColor(cardFill);
        canvas.drawRoundRect(cardRect, radius, radius, fillPaint);
        strokePaint.setStrokeWidth(highContrast ? 2 * dp : dp);
        strokePaint.setColor(rim);
        canvas.drawRoundRect(cardRect, radius, radius, strokePaint);

        float innerPad = 14 * dp;
        textPaint.setTextSize(13 * sp);
        float captionY = cardRect.top + innerPad - textPaint.ascent();
        float contentTop = captionY + textPaint.descent() + 8 * dp;

        // Live right-aligned numeric stick/trigger telemetry pill in the header when active.
        String liveTelemetry = buildLiveTelemetry();
        float telemetryReserve = 0f;
        if (liveTelemetry != null) {
            textPaint.setTextSize(10.5f * sp);
            float tw = textPaint.measureText(liveTelemetry);
            float pillW = tw + 12 * dp;
            float pillH = Math.max(18 * dp, (textPaint.descent() - textPaint.ascent()) + 4 * dp);
            float pillTop = cardRect.top + innerPad - 1 * dp;
            pillRect.set(cardRect.right - innerPad - pillW, pillTop, cardRect.right - innerPad, pillTop + pillH);
            fillPaint.setColor(highContrast ? 0xFF000000 : ColorUtils.setAlphaComponent(moon, 0x24));
            canvas.drawRoundRect(pillRect, pillH * 0.5f, pillH * 0.5f, fillPaint);
            strokePaint.setStrokeWidth((highContrast ? 1.5f : 1f) * dp);
            strokePaint.setColor(accentInk);
            canvas.drawRoundRect(pillRect, pillH * 0.5f, pillH * 0.5f, strokePaint);
            textPaint.setTextAlign(Paint.Align.CENTER);
            textPaint.setColor(accentInk);
            float ty = pillRect.centerY() - (textPaint.ascent() + textPaint.descent()) * 0.5f;
            canvas.drawText(liveTelemetry, pillRect.centerX(), ty, textPaint);
            telemetryReserve = pillW + 8 * dp;
        }

        textPaint.setTextSize(13 * sp);
        textPaint.setTextAlign(Paint.Align.LEFT);
        textPaint.setColor(lastButtons == 0 && !isRumblePreviewActive() ? ink : accentInk);
        float availCaptionW = Math.max(0, cardRect.width() - 2 * innerPad - telemetryReserve);
        String line = TextUtils.ellipsize(caption, textPaint, availCaptionW, TextUtils.TruncateAt.END).toString();
        canvas.drawText(line, cardRect.left + innerPad, captionY, textPaint);

        boolean wide = cardRect.width() >= 500 * dp;
        int dividerColor = highContrast ? rim : ColorUtils.setAlphaComponent(ink, 0x16);
        float footerReserve = rumbleButton.getHeight() > 0 ? footerHeight : innerPad;
        float contentBottom = Math.max(contentTop + 40 * dp, cardRect.bottom - footerReserve);
        if (wide) {
            float split = cardRect.left + cardRect.width() * 0.54f;
            padRect.set(cardRect.left + innerPad, contentTop, split - 8 * dp, contentBottom);
            chartRect.set(split + 10 * dp, contentTop, cardRect.right - innerPad, contentBottom);
            strokePaint.setStrokeWidth(highContrast ? 1.5f * dp : dp);
            strokePaint.setColor(dividerColor);
            canvas.drawLine(split, contentTop, split, contentBottom, strokePaint);
        } else {
            float midY = contentTop + (contentBottom - contentTop) * 0.62f;
            padRect.set(cardRect.left + innerPad, contentTop, cardRect.right - innerPad, midY - 6 * dp);
            chartRect.set(cardRect.left + innerPad, midY + 6 * dp, cardRect.right - innerPad, contentBottom);
            strokePaint.setStrokeWidth(highContrast ? 1.5f * dp : dp);
            strokePaint.setColor(dividerColor);
            canvas.drawLine(cardRect.left + innerPad, midY, cardRect.right - innerPad, midY, strokePaint);
        }

        drawControllerDiagram(canvas, padRect, now, reduced, ink, muted, moon, accentInk, onMoon, highContrast);
        drawDeadzoneCurve(canvas, chartRect, ink, muted, moon, accentInk, highContrast);

        if (keepAnimating) {
            postInvalidateOnAnimation();
        }
    }

    private String buildLiveTelemetry() {
        if (input.stickTravel > 0.01f) {
            float x = input.activeStick == 0 ? input.rawLx : input.rawRx;
            float y = input.activeStick == 0 ? -input.rawLy : -input.rawRy;
            String tag = input.activeStick == 0 ? "L" : "R";
            return String.format(java.util.Locale.US, "%s %+.2f, %+.2f", tag, x, y);
        }
        int lt = input.output.lt & 255;
        int rt = input.output.rt & 255;
        if (lt > 0 || rt > 0) {
            if (lt >= rt) return "LT " + PERCENT[Math.round(lt * 100f / 255f)];
            return "RT " + PERCENT[Math.round(rt * 100f / 255f)];
        }
        return null;
    }

    private void drawControllerDiagram(Canvas canvas, RectF area, long now, boolean reduced,
                                       int ink, int muted, int moon, int accentInk, int onMoon,
                                       boolean highContrast) {
        float badgeH = Math.max(20f * dp, 16f * dp * fontScale);
        float badgeGap = 6 * dp;
        float rowGap = 4 * dp;
        String[] badgeLabels = badges;
        textPaint.setTextSize(10.5f * sp);
        int badgeRows = 1;
        float probeX = area.left;
        for (String label : badgeLabels) {
            float w = Math.min(area.width(), textPaint.measureText(label) + 14 * dp);
            if (probeX > area.left && probeX + w > area.right) {
                badgeRows++;
                probeX = area.left;
            }
            probeX += w + badgeGap;
        }
        float badgeBlockH = badgeRows * badgeH + (badgeRows - 1) * rowGap;
        float diagramBottom = area.bottom - badgeBlockH - 5 * dp;
        diagramScale = Math.min(area.width() / 300f, (diagramBottom - area.top) / 164f);
        diagramLeft = area.centerX() - 150 * diagramScale;
        diagramTop = (area.top + diagramBottom) * .5f - 82 * diagramScale;
        if (diagramScale <= 0) return;

        float rumbleProgress = -1f;
        if (rumbleEndMs > now && rumbleStartMs >= 0 && now >= rumbleStartMs) {
            rumbleProgress = clamp01((now - rumbleStartMs) / (float) RUMBLE_DURATION_MS);
        }
        float shakeX = 0f, shakeY = 0f;
        if (rumbleProgress >= 0f && !reduced) {
            float env = (1f - rumbleProgress) * (1f - rumbleProgress);
            float t = rumbleProgress * (RUMBLE_DURATION_MS / 1000f);
            shakeX = (float) Math.sin(t * 72f) * 3.4f * env;
            shakeY = (float) Math.cos(t * 58f) * 1.4f * env;
        }

        int saved = canvas.save();
        canvas.translate(diagramLeft, diagramTop);
        canvas.scale(diagramScale, diagramScale);
        canvas.translate(shakeX, shakeY);
        ControllerAxisMap.Report state = input.output;
        int edge = rumbleProgress >= 0f ? accentInk
                : (highContrast ? ink : ColorUtils.setAlphaComponent(ink, 0x68));
        int face = highContrast ? 0xFF000000 : ColorUtils.setAlphaComponent(ink, 0x14);

        // Acoustic rumble shockwaves radiating from both grips during Rumble Test.
        if (rumbleProgress >= 0f) {
            float[] gx = {38f, 262f};
            for (float cx : gx) {
                if (!reduced) {
                    for (int wave = 0; wave < 3; wave++) {
                        float phase = rumbleProgress * 2.2f - wave * 0.28f;
                        if (phase <= 0f || phase >= 1f) continue;
                        float r = 20f + phase * 30f;
                        int alpha = Math.round((1f - phase) * (1f - rumbleProgress) * (highContrast ? 220 : 120));
                        strokePaint.setColor(ColorUtils.setAlphaComponent(accentInk, Math.max(0, Math.min(255, alpha))));
                        strokePaint.setStrokeWidth(1.8f);
                        canvas.drawCircle(cx, 124f, r, strokePaint);
                    }
                } else {
                    strokePaint.setColor(accentInk);
                    strokePaint.setStrokeWidth(2f);
                    canvas.drawCircle(cx, 124f, 28f, strokePaint);
                }
            }
        }

        bodyPath.reset();
        bodyPath.moveTo(64, 46);
        bodyPath.lineTo(236, 46);
        bodyPath.cubicTo(281, 46, 300, 103, 290, 143);
        bodyPath.cubicTo(282, 176, 251, 157, 226, 146);
        bodyPath.lineTo(74, 146);
        bodyPath.cubicTo(49, 157, 18, 176, 10, 143);
        bodyPath.cubicTo(0, 103, 19, 46, 64, 46);
        bodyPath.close();
        fillPaint.setColor(face);
        canvas.drawPath(bodyPath, fillPaint);
        strokePaint.setColor(edge);
        strokePaint.setStrokeWidth(rumbleProgress >= 0f ? 2.1f : (highContrast ? 2f : 1.4f));
        canvas.drawPath(bodyPath, strokePaint);

        if (!highContrast) {
            // Subtle upper studio bridge keyline for crisp hardware dimensionality.
            strokePaint.setColor(ColorUtils.setAlphaComponent(ink, 0x22));
            strokePaint.setStrokeWidth(1.1f);
            canvas.drawLine(72, 50, 228, 50, strokePaint);
        }

        drawTrigger(canvas, 48, "LT", state.lt & 255, input.rawLt, ink, muted, edge, moon, accentInk, highContrast);
        drawTrigger(canvas, 174, "RT", state.rt & 255, input.rawRt, ink, muted, edge, moon, accentInk, highContrast);
        drawKey(canvas, 87, 32, 36, 9, "LB", KeyEvent.KEYCODE_BUTTON_L1, now, reduced, ink, face, edge, moon, accentInk, onMoon, highContrast);
        drawKey(canvas, 213, 32, 36, 9, "RB", KeyEvent.KEYCODE_BUTTON_R1, now, reduced, ink, face, edge, moon, accentInk, onMoon, highContrast);
        drawKey(canvas, 119, 63, 11, 9, "−", KeyEvent.KEYCODE_BUTTON_SELECT, now, reduced, ink, face, edge, moon, accentInk, onMoon, highContrast);
        drawKey(canvas, 150, 63, 12, 12, "◆", KeyEvent.KEYCODE_BUTTON_MODE, now, reduced, ink, face, edge, moon, accentInk, onMoon, highContrast);
        drawKey(canvas, 181, 63, 11, 9, "+", KeyEvent.KEYCODE_BUTTON_START, now, reduced, ink, face, edge, moon, accentInk, onMoon, highContrast);

        float dzShare = stickRingShare(Math.abs(stickDeadzonePercent) / 100f);
        drawStickWell(canvas, 61, 79, 26, dzShare, ink, moon, accentInk, highContrast);
        drawStickWell(canvas, 193, 113, 23, dzShare, ink, moon, accentInk, highContrast);
        drawStick(canvas, 61, 79, 26, visLx, visLy, input.rawLx, -input.rawLy,
                trailLx, trailLy, trailAtL, trailLenL, now, reduced,
                ControllerPacket.LS_CLK_FLAG, ink, muted, moon, accentInk, highContrast);
        drawStick(canvas, 193, 113, 23, visRx, visRy, input.rawRx, -input.rawRy,
                trailRx, trailRy, trailAtR, trailLenR, now, reduced,
                ControllerPacket.RS_CLK_FLAG, ink, muted, moon, accentInk, highContrast);
        // In the editor a tap chooses the original physical source, even with swapped faces.
        boolean showSwapped = swapFaceButtons && editControl == null;
        for (int i = 0; i < 4; i++) {
            drawKey(canvas, 107 + DX[i] * 18, 115 + DY[i] * 18, 8, 8, ARROWS[i], DIRECTIONS[i],
                    now, reduced, ink, face, edge, moon, accentInk, onMoon, highContrast);
            drawKey(canvas, 243 + DX[i] * 22, 87 + DY[i] * 22, 12, 12,
                    (showSwapped ? SWAPPED : FACE)[i], (showSwapped ? SWAPPED_KEYS : FACE_KEYS)[i],
                    now, reduced, ink, face, edge, moon, accentInk, onMoon, highContrast);
        }
        canvas.restoreToCount(saved);

        // Studio capability pills along the bottom of the diagram pane (Rumble Test is promoted
        // to the real >=48 dp focusable MaterialButton in the footer below).
        float py = area.bottom - badgeBlockH;
        float px = area.left;
        int touchpadIndex = badgeLabels.length - 1;
        for (int i = 0; i < badgeLabels.length; i++) {
            textPaint.setTextSize(10.5f * sp);
            float maxPillW = area.width();
            String fitted = TextUtils.ellipsize(
                    badgeLabels[i], textPaint, Math.max(0f, maxPillW - 14 * dp), TextUtils.TruncateAt.END).toString();
            float w = Math.min(maxPillW, textPaint.measureText(fitted) + 14 * dp);
            if (px > area.left && px + w > area.right) {
                px = area.left;
                py += badgeH + rowGap;
            }
            boolean active = i == 0 ? swapFaceButtons : i == touchpadIndex ? touchpadAsMouse : motionEnabled;
            px = drawBadge(canvas, px, py, w, badgeH, fitted, active, false,
                    ink, muted, moon, accentInk, highContrast) + badgeGap;
        }
    }

    private void drawKey(Canvas canvas, float x, float y, float w, float h, String label, int key,
                         long now, boolean reduced, int ink, int fill, int edge, int moon,
                         int accentInk, int onMoon, boolean highContrast) {
        int flag = ControllerTestModel.buttonFlag(key);
        boolean active = (input.output.buttons & flag) != 0;
        int slot = flagSlot(flag);
        float glow = slot >= 0 ? buttonGlow[slot] : (active ? 1f : 0f);
        float radius = key >= KeyEvent.KEYCODE_DPAD_UP && key <= KeyEvent.KEYCODE_DPAD_RIGHT ? 4 : h;

        // Expanding concentric press ripple on button press (skipped in Reduced Motion).
        if (!reduced && slot >= 0 && buttonPressMs[slot] > 0 && now >= buttonPressMs[slot]) {
            long elapsed = now - buttonPressMs[slot];
            if (elapsed < RIPPLE_DURATION_MS) {
                float t = elapsed / (float) RIPPLE_DURATION_MS;
                float expand = (1f - (1f - t) * (1f - t)) * 9f;
                int alpha = Math.round((1f - t) * (highContrast ? 220 : 140));
                pillRect.set(x - w - expand, y - h - expand, x + w + expand, y + h + expand);
                strokePaint.setColor(ColorUtils.setAlphaComponent(accentInk, Math.max(0, Math.min(255, alpha))));
                strokePaint.setStrokeWidth(1.5f);
                canvas.drawRoundRect(pillRect, radius + expand, radius + expand, strokePaint);
            }
        }

        // Soft outer press halo while active or decaying.
        if (glow > 0.02f && !highContrast) {
            pillRect.set(x - w - 3f, y - h - 3f, x + w + 3f, y + h + 3f);
            fillPaint.setColor(ColorUtils.setAlphaComponent(moon, Math.round(0x40 * glow)));
            canvas.drawRoundRect(pillRect, radius + 3f, radius + 3f, fillPaint);
        }

        float sink = active ? 0.7f : 0f;
        pillRect.set(x - w + sink, y - h + sink, x + w - sink, y + h - sink);
        int bodyFill = active ? moon
                : (glow > 0.02f && !highContrast ? ColorUtils.blendARGB(fill, moon, glow * 0.45f) : fill);
        fillPaint.setColor(bodyFill);
        canvas.drawRoundRect(pillRect, radius, radius, fillPaint);
        strokePaint.setColor(active || glow > 0.05f ? moon : edge);
        strokePaint.setStrokeWidth(active ? 2.6f : 1.2f);
        canvas.drawRoundRect(pillRect, radius, radius, strokePaint);
        textPaint.setTextSize(h >= 12 ? 14 : 12);
        textPaint.setColor(active ? onMoon : ink);
        textPaint.setTextAlign(Paint.Align.CENTER);
        canvas.drawText(label, x, y - (textPaint.ascent() + textPaint.descent()) * .5f, textPaint);
    }

    private void drawStick(Canvas canvas, float cx, float cy, float r, float vx, float vy,
                           float rawX, float rawY, float[] txs, float[] tys, long[] tats, int tLen,
                           long now, boolean reduced, int button, int ink, int muted, int moon,
                           int accent, boolean highContrast) {
        float maxTravel = r - 5f;
        // Fading luminous comet trail while dragging stick.
        if (!reduced && !highContrast && tLen > 1) {
            for (int i = 0; i < tLen; i++) {
                float age = clamp01((now - tats[i]) / (float) TRAIL_DURATION_MS);
                float alpha = (1f - age) * 0.36f;
                float tm = Math.max(1f, (float) Math.hypot(txs[i], tys[i]));
                float px = cx + maxTravel * txs[i] / tm;
                float py = cy - maxTravel * tys[i] / tm;
                fillPaint.setColor(ColorUtils.setAlphaComponent(moon, Math.round(255 * alpha)));
                canvas.drawCircle(px, py, 1.8f + (1f - age) * 1.6f, fillPaint);
            }
        }

        float magnitude = Math.max(1f, (float) Math.hypot(vx, vy));
        float dx = maxTravel * vx / magnitude, dy = -maxTravel * vy / magnitude;
        boolean down = (input.output.buttons & button) != 0;
        boolean rawMoved = rawX * rawX + rawY * rawY > 0.0004f;
        boolean visMoved = vx * vx + vy * vy > 0.0004f;

        // Raw pre-deadzone reference dot when raw position differs from post-deadzone output.
        if (rawMoved) {
            float rm = Math.max(1f, (float) Math.hypot(rawX, rawY));
            float rpx = cx + maxTravel * rawX / rm;
            float rpy = cy - maxTravel * rawY / rm;
            if (Math.hypot(rpx - (cx + dx), rpy - (cy + dy)) > 2.4f) {
                strokePaint.setColor(muted);
                strokePaint.setStrokeWidth(1.2f);
                canvas.drawCircle(rpx, rpy, 2.8f, strokePaint);
            }
        }

        if (visMoved) {
            strokePaint.setColor(accent);
            strokePaint.setStrokeWidth(2f);
            canvas.drawLine(cx, cy, cx + dx, cy + dy, strokePaint);
        }
        fillPaint.setColor(visMoved || rawMoved || down ? accent : ink);
        float puckR = down ? 7f : (visMoved || rawMoved ? 5f : 3.5f);
        canvas.drawCircle(cx + dx, cy + dy, puckR, fillPaint);
        if (down) {
            strokePaint.setColor(accent);
            strokePaint.setStrokeWidth(2f);
            canvas.drawCircle(cx, cy, r + 2f, strokePaint);
        }
    }

    private void drawTrigger(Canvas canvas, float x, String name, int value, float rawTravel,
                             int ink, int muted, int edge, int moon, int accent, boolean highContrast) {
        textPaint.setTextSize(12);
        textPaint.setColor(value > 0 ? accent : ink);
        textPaint.setTextAlign(Paint.Align.LEFT);
        canvas.drawText(name, x, 12, textPaint);
        textPaint.setTextAlign(Paint.Align.RIGHT);
        canvas.drawText(PERCENT[Math.round(value * 100f / 255)], x + 78, 12, textPaint);
        strokePaint.setStrokeWidth(4.5f);
        strokePaint.setColor(edge);
        canvas.drawLine(x, 18, x + 78, 18, strokePaint);

        // Muted raw travel bar while inside trigger deadzone.
        if (rawTravel > 0.01f && value == 0 && !highContrast) {
            strokePaint.setColor(ColorUtils.setAlphaComponent(muted, 0x88));
            canvas.drawLine(x, 18, x + 78 * rawTravel, 18, strokePaint);
        }
        if (value > 0) {
            if (!highContrast) {
                strokePaint.setStrokeWidth(8f);
                strokePaint.setColor(ColorUtils.setAlphaComponent(moon, 0x38));
                canvas.drawLine(x, 18, x + 78 * value / 255f, 18, strokePaint);
            }
            strokePaint.setStrokeWidth(4.5f);
            strokePaint.setColor(accent);
            canvas.drawLine(x, 18, x + 78 * value / 255f, 18, strokePaint);
        }
        // Trigger deadzone threshold tick mark.
        if (triggerDeadzonePercent > 0) {
            float tickX = x + 78f * (triggerDeadzonePercent / 100f);
            strokePaint.setStrokeWidth(1.4f);
            strokePaint.setColor(ink);
            canvas.drawLine(tickX, 14.5f, tickX, 21.5f, strokePaint);
        }
    }

    private void drawStickWell(Canvas canvas, float cx, float cy, float r, float dzShare,
                               int ink, int moon, int accentInk, boolean highContrast) {
        fillPaint.setColor(highContrast ? 0xFF000000 : ColorUtils.setAlphaComponent(ink, 0x14));
        canvas.drawCircle(cx, cy, r, fillPaint);
        strokePaint.setStrokeWidth(highContrast ? 1.6f : 1.2f);
        strokePaint.setColor(highContrast ? ink : ColorUtils.setAlphaComponent(ink, 0x52));
        canvas.drawCircle(cx, cy, r, strokePaint);
        // Subtle 4-way cardinal compass ticks inside the stick well rim.
        strokePaint.setStrokeWidth(1.1f);
        strokePaint.setColor(highContrast ? ink : ColorUtils.setAlphaComponent(ink, 0x38));
        for (int i = 0; i < 4; i++) {
            float vx = DX[i], vy = DY[i];
            canvas.drawLine(cx + vx * r * 0.78f, cy + vy * r * 0.78f,
                    cx + vx * r * 0.94f, cy + vy * r * 0.94f, strokePaint);
        }
        float innerStroke = highContrast ? 1.75f : 1.25f;
        float outerStroke = highContrast ? 1.5f : 1.1f;
        float dzR = r * dzShare;
        float outerR = 0f;
        if (stickOuterDeadzonePercent > 0) {
            outerR = r * stickRingShare(1f - stickOuterDeadzonePercent / 100f);
            float strokeGap = (innerStroke + outerStroke) * 0.5f + 1;
            dzR = Math.min(dzR, Math.max(0f, outerR - strokeGap));
        }
        if (!highContrast) {
            fillPaint.setColor(ColorUtils.setAlphaComponent(moon, 0x28));
            canvas.drawCircle(cx, cy, dzR, fillPaint);
        }
        if (stickOuterDeadzonePercent > 0) {
            dashedPaint.setStrokeWidth(outerStroke);
            dashedPaint.setColor(accentInk);
            canvas.drawCircle(cx, cy, outerR, dashedPaint);
        }
        strokePaint.setStrokeWidth(innerStroke);
        strokePaint.setColor(accentInk);
        canvas.drawCircle(cx, cy, dzR, strokePaint);
    }

    private float drawBadge(Canvas canvas, float x, float y, float w, float h, String label,
                            boolean active, boolean interactive, int ink, int muted, int moon,
                            int accentInk, boolean highContrast) {
        textPaint.setTextAlign(Paint.Align.LEFT);
        textPaint.setTextSize(10.5f * sp);
        pillRect.set(x, y, x + w, y + h);
        fillPaint.setColor(highContrast ? 0xFF000000
                : active ? ColorUtils.setAlphaComponent(moon, 0x28)
                : interactive ? ColorUtils.setAlphaComponent(ink, 0x16)
                : ColorUtils.setAlphaComponent(ink, 0x10));
        canvas.drawRoundRect(pillRect, h / 2f, h / 2f, fillPaint);
        strokePaint.setStrokeWidth((highContrast ? 1.5f : 1f) * dp);
        strokePaint.setColor(active ? (highContrast ? accentInk : ColorUtils.setAlphaComponent(moon, 0xAA))
                : interactive ? (highContrast ? accentInk : ColorUtils.setAlphaComponent(moon, 0x66))
                : (highContrast ? ink : ColorUtils.setAlphaComponent(ink, 0x28)));
        canvas.drawRoundRect(pillRect, h / 2f, h / 2f, strokePaint);
        textPaint.setColor(active || interactive ? (highContrast ? accentInk : ink) : muted);
        float ty = pillRect.centerY() - (textPaint.ascent() + textPaint.descent()) * 0.5f;
        canvas.drawText(label, x + 7 * dp, ty, textPaint);
        return x + w;
    }

    private void drawDeadzoneCurve(Canvas canvas, RectF area, int ink, int muted, int moon,
                                   int accentInk, boolean highContrast) {
        String title = deadzoneTitle;

        textPaint.setTextSize(12f * sp);
        float titleW = textPaint.measureText(title);
        float titleAscent = textPaint.ascent();
        float titleDescent = textPaint.descent();

        textPaint.setTextSize(11f * sp);
        float readoutW = textPaint.measureText(readout);

        float headerBaseline = area.top - titleAscent;
        float plotTop;
        if (titleW + readoutW + 8 * dp <= area.width()) {
            textPaint.setTextAlign(Paint.Align.LEFT);
            textPaint.setTextSize(12f * sp);
            textPaint.setColor(ink);
            canvas.drawText(title, area.left, headerBaseline, textPaint);

            textPaint.setTextAlign(Paint.Align.RIGHT);
            textPaint.setTextSize(11f * sp);
            textPaint.setColor(accentInk);
            canvas.drawText(readout, area.right, headerBaseline, textPaint);
            plotTop = headerBaseline + titleDescent + 8 * dp;
        } else {
            textPaint.setTextAlign(Paint.Align.LEFT);
            textPaint.setTextSize(12f * sp);
            textPaint.setColor(ink);
            String fittedTitle = TextUtils.ellipsize(title, textPaint, area.width(), TextUtils.TruncateAt.END).toString();
            canvas.drawText(fittedTitle, area.left, headerBaseline, textPaint);

            textPaint.setTextSize(11f * sp);
            textPaint.setColor(accentInk);
            float readoutBaseline = headerBaseline + titleDescent - textPaint.ascent() + 2 * dp;
            String fittedReadout = TextUtils.ellipsize(readout, textPaint, area.width(), TextUtils.TruncateAt.END).toString();
            canvas.drawText(fittedReadout, area.left, readoutBaseline, textPaint);
            plotTop = readoutBaseline + textPaint.descent() + 6 * dp;
        }

        float plotBottom = area.bottom - 2 * dp;
        float plotLeft = area.left;
        float plotRight = area.right;
        float plotW = plotRight - plotLeft;
        float plotH = plotBottom - plotTop;
        if (plotH < 24 * dp || plotW < 40 * dp) {
            plotRect.setEmpty();
            return;
        }
        plotRect.set(plotLeft, plotTop, plotRight, plotBottom);

        float plotRadius = 8 * dp;
        pillRect.set(plotLeft, plotTop, plotRight, plotBottom);
        fillPaint.setColor(highContrast ? 0xFF000000 : ColorUtils.setAlphaComponent(ink, 0x0A));
        canvas.drawRoundRect(pillRect, plotRadius, plotRadius, fillPaint);

        // Clip grid, shaded deadzone band, and response area cleanly to the rounded plot frame.
        plotClipPath.reset();
        plotClipPath.addRoundRect(pillRect, plotRadius, plotRadius, Path.Direction.CW);
        int saved = canvas.save();
        canvas.clipPath(plotClipPath);

        strokePaint.setStrokeWidth(dp);
        strokePaint.setColor(highContrast ? ColorUtils.setAlphaComponent(ink, 0x44) : ColorUtils.setAlphaComponent(ink, 0x16));
        for (int i = 1; i <= 3; i++) {
            float gx = plotLeft + plotW * (i / 4f);
            float gy = plotTop + plotH * (i / 4f);
            canvas.drawLine(gx, plotTop, gx, plotBottom, strokePaint);
            canvas.drawLine(plotLeft, gy, plotRight, gy, strokePaint);
        }

        // 1:1 linear reference diagonal so deadzone / anti-deadzone deviation is immediately clear.
        dashedPaint.setStrokeWidth(1.1f * dp);
        dashedPaint.setColor(highContrast ? ColorUtils.setAlphaComponent(ink, 0x80) : ColorUtils.setAlphaComponent(muted, 0x66));
        canvas.drawLine(plotLeft, plotBottom, plotRight, plotTop, dashedPaint);

        float threshold = stickDeadzonePercent > 0 ? stickDeadzonePercent / 100f : 0.01f;
        float outerLimit = 1f - Math.max(0f, Math.min(0.5f, stickOuterDeadzonePercent / 100f));
        float kneeX = plotLeft + plotW * threshold;
        float kneeY = plotBottom - plotH * stickOutput(Math.min(1f, threshold + 0.001f), stickDeadzonePercent, stickOuterDeadzonePercent);
        float outerX = plotLeft + plotW * Math.max(threshold, outerLimit);

        if (!highContrast) {
            pillRect.set(plotLeft, plotTop, kneeX, plotBottom);
            fillPaint.setColor(ColorUtils.setAlphaComponent(muted, 0x18));
            canvas.drawRect(pillRect, fillPaint);
            if (stickOuterDeadzonePercent > 0) {
                pillRect.set(outerX, plotTop, plotRight, plotBottom);
                fillPaint.setColor(ColorUtils.setAlphaComponent(muted, 0x18));
                canvas.drawRect(pillRect, fillPaint);
            }
        }
        if (stickDeadzonePercent > 0) {
            dashedPaint.setStrokeWidth(1.1f * dp);
            dashedPaint.setColor(accentInk);
            canvas.drawLine(kneeX, plotTop, kneeX, plotBottom, dashedPaint);
        }
        if (stickOuterDeadzonePercent > 0) {
            dashedPaint.setStrokeWidth(1.1f * dp);
            dashedPaint.setColor(accentInk);
            canvas.drawLine(outerX, plotTop, outerX, plotBottom, dashedPaint);
        }

        if (!highContrast) {
            curveAreaPath.reset();
            curveAreaPath.moveTo(kneeX, plotBottom);
            curveAreaPath.lineTo(kneeX, kneeY);
            curveAreaPath.lineTo(outerX, plotTop);
            curveAreaPath.lineTo(plotRight, plotTop);
            curveAreaPath.lineTo(plotRight, plotBottom);
            curveAreaPath.close();
            fillPaint.setColor(ColorUtils.setAlphaComponent(moon, 0x22));
            canvas.drawPath(curveAreaPath, fillPaint);
        }

        curvePath.reset();
        curvePath.moveTo(plotLeft, plotBottom);
        curvePath.lineTo(kneeX, plotBottom);
        curvePath.lineTo(kneeX, kneeY);
        curvePath.lineTo(outerX, plotTop);
        curvePath.lineTo(plotRight, plotTop);
        strokePaint.setStrokeWidth((highContrast ? 2.5f : 2.2f) * dp);
        strokePaint.setColor(accentInk);
        canvas.drawPath(curvePath, strokePaint);

        fillPaint.setColor(accentInk);
        canvas.drawCircle(kneeX, kneeY, 3.4f * dp, fillPaint);
        if (stickOuterDeadzonePercent > 0) {
            canvas.drawCircle(outerX, plotTop, 3.4f * dp, fillPaint);
        }

        float travel = input.stickTravel;
        if (travel > 0) {
            float mapped = stickOutput(travel, stickDeadzonePercent, stickOuterDeadzonePercent);
            float px = plotLeft + plotW * travel;
            float py = plotBottom - plotH * mapped;
            float refY = plotBottom - plotH * travel;

            // Crosshairs to X and Y axes + delta line between raw 1:1 diagonal and remapped output.
            strokePaint.setColor(accentInk);
            strokePaint.setStrokeWidth(1.3f * dp);
            canvas.drawLine(px, plotBottom, px, py, strokePaint);
            strokePaint.setColor(ColorUtils.setAlphaComponent(accentInk, 0xAA));
            canvas.drawLine(plotLeft, py, px, py, strokePaint);
            if (Math.abs(refY - py) > 3 * dp) {
                strokePaint.setColor(muted);
                strokePaint.setStrokeWidth(1.2f * dp);
                canvas.drawLine(px, refY, px, py, strokePaint);
                fillPaint.setColor(cardFillColor);
                canvas.drawCircle(px, refY, 3.2f * dp, fillPaint);
                canvas.drawCircle(px, refY, 3.2f * dp, strokePaint);
            }
            if (!highContrast) {
                fillPaint.setColor(ColorUtils.setAlphaComponent(moon, 0x44));
                canvas.drawCircle(px, py, 9f * dp, fillPaint);
            }
            fillPaint.setColor(ink);
            canvas.drawCircle(px, py, 5.8f * dp, fillPaint);
            fillPaint.setColor(accentInk);
            canvas.drawCircle(px, py, 3.8f * dp, fillPaint);

            // Live "raw% → out%" pill tucked cleanly away from the active crosshair line.
            String io = PERCENT[clamp(Math.round(travel * 100f), 0, 100)] + " → "
                    + PERCENT[clamp(Math.round(mapped * 100f), 0, 100)];
            textPaint.setTextSize(10f * sp);
            float ioW = textPaint.measureText(io);
            float ioH = (textPaint.descent() - textPaint.ascent()) + 4 * dp;
            float ioPadX = 6 * dp;
            float pillW = ioW + ioPadX * 2f;
            boolean nearTop = py < plotTop + ioH + 10 * dp;
            float bx = nearTop ? Math.max(plotLeft + 4 * dp, plotRight - pillW - 6 * dp) : (plotLeft + 6 * dp);
            float by = nearTop ? Math.max(plotTop + 4 * dp, plotBottom - ioH - 6 * dp) : (plotTop + 5 * dp);
            pillRect.set(bx, by, bx + pillW, by + ioH);
            fillPaint.setColor(highContrast ? 0xFF000000 : ColorUtils.setAlphaComponent(cardFillColor, 0xE6));
            canvas.drawRoundRect(pillRect, ioH * 0.5f, ioH * 0.5f, fillPaint);
            strokePaint.setStrokeWidth((highContrast ? 1.2f : 0.9f) * dp);
            strokePaint.setColor(ColorUtils.setAlphaComponent(accentInk, highContrast ? 0xFF : 0xAA));
            canvas.drawRoundRect(pillRect, ioH * 0.5f, ioH * 0.5f, strokePaint);
            textPaint.setTextAlign(Paint.Align.CENTER);
            textPaint.setColor(accentInk);
            float ty = pillRect.centerY() - (textPaint.ascent() + textPaint.descent()) * 0.5f;
            canvas.drawText(io, pillRect.centerX(), ty, textPaint);
        }
        canvas.restoreToCount(saved);

        // Crisp outer hairline around the rounded plot frame (lit accent while scrubbing).
        pillRect.set(plotLeft, plotTop, plotRight, plotBottom);
        strokePaint.setStrokeWidth((highContrast || scrubbingCurve ? 1.5f : 1f) * dp);
        strokePaint.setColor(scrubbingCurve ? accentInk
                : (highContrast ? ink : ColorUtils.setAlphaComponent(ink, 0x22)));
        canvas.drawRoundRect(pillRect, plotRadius, plotRadius, strokePaint);
    }

    private static float clamp01(float v) {
        return Math.max(0f, Math.min(1f, v));
    }

    private static int clamp(int v, int lo, int hi) {
        return Math.max(lo, Math.min(hi, v));
    }
}
