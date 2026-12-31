package com.limelight.binding.input.pad;

import android.annotation.SuppressLint;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.RectF;
import android.view.MotionEvent;
import android.view.View;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.animation.AnimationUtils;

import com.limelight.binding.input.LayoutGamepad;
import com.limelight.binding.input.TouchGyroSensor;
import com.limelight.ui.Haptics;

/**
 * Play-mode view for a {@link PadCustomButton}: draws with {@link PadSkin70}, owns a
 * {@link HaloLayer} for unclipped press glow, displays a toggle-latch indicator, enforces strict
 * {@code activePointerId} isolation, routes Hold/Toggle key/chord/mouse/scroll bindings via
 * {@link PadHeldInputs}, forwards frame-space drag-aim with historical samples, and releases
 * unconditionally on cancel, hide, detach, or editing.
 */
@SuppressLint("ViewConstructor")
final class PadCustomButtonView extends View {
    /** Minimum press hold duration before a deferred {@code SWITCH_LAYOUT} fires so paired keystrokes never drop. */
    static final long MIN_SWITCH_PRESS_MS = 50L;

    /** Callback invoked on {@code ACTION_UP} when a {@code SWITCH_LAYOUT} button completes its press. */
    interface LayoutSwitchListener {
        void onSwitchLayout(String targetPresetId, boolean toggleBack);
    }

    final PadCustomButton button;
    private final PadSkin70 skin;
    private final PadHeldInputs heldInputs;
    private final PadDragAimHelper dragAim;
    private final float density;
    private final HaloLayer haloLayer;
    private final RectF shapeRect = new RectF();

    private ModernController.PointerSink pointerSink;
    TouchGyroSensor gyro;
    private LayoutGamepad gamepad;
    private int gamepadSlot = -1;
    private int secondaryGamepadSlot = -1;
    private Runnable gamepadChanged;
    private LayoutSwitchListener layoutSwitchListener;
    Runnable groupTap;
    Runnable groupCancel;
    private boolean hapticsEnabled = true;
    private float restingAlpha = 1f;
    private int activePointerId = MotionEvent.INVALID_POINTER_ID;
    private boolean pressed;
    private final boolean slider;
    private float sliderValue;
    private final Runnable springBack = () -> setSliderValue(0);
    private boolean latched;
    private boolean pendingSwitch;
    private boolean pendingSwitchScheduled;
    private long downEventTimeMs;
    private float pressLevel;
    private long releasedAtMs;

    private final Runnable pendingSwitchCommit = this::commitPendingSwitch;

    private final Runnable easeTick = new Runnable() {
        @Override
        public void run() {
            if (pressed || latched || restingAlpha <= 0f) return;
            long now = AnimationUtils.currentAnimationTimeMillis();
            pressLevel = PadPainter.easeBack(now - releasedAtMs);
            applyAlphaAndRedraw();
            if (pressLevel > 0f) {
                postOnAnimation(this);
            }
        }
    };

    @SuppressLint("ViewConstructor")
    static final class HaloLayer extends View {
        private final PadCustomButtonView owner;

        HaloLayer(Context context, PadCustomButtonView owner) {
            super(context);
            this.owner = owner;
            setFocusable(false);
            setClickable(false);
            setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        }

        @Override
        protected void onDraw(Canvas canvas) {
            if (owner.restingAlpha <= 0f || owner.pressLevel <= 0f) return;
            owner.drawHalo(canvas, (getWidth() - owner.getWidth()) / 2f,
                    (getHeight() - owner.getHeight()) / 2f, owner.getWidth(), owner.getHeight());
        }

        @Override
        public boolean hasOverlappingRendering() {
            return false;
        }

        @SuppressLint("ClickableViewAccessibility")
        @Override
        public boolean onTouchEvent(MotionEvent event) {
            return false;
        }
    }

    PadCustomButtonView(Context context, PadCustomButton button, PadSkin70 skin,
                        PadHeldInputs heldInputs, PadTouchZoneHandler.AimForwarder aimForwarder,
                        int aimToken) {
        super(context);
        this.button = button;
        slider = button.bindingKind == PadCustomButton.BindingKind.SLIDER;
        this.skin = skin;
        this.heldInputs = heldInputs;
        this.density = context.getResources().getDisplayMetrics().density;
        this.dragAim = new PadDragAimHelper(this, this.density, aimForwarder, aimToken);
        this.haloLayer = new HaloLayer(context, this);
        setFocusable(false);
        setHapticFeedbackEnabled(true);
        setContentDescription(slider ? PadSlider.name(context, button.axis) : button.effectiveLabel());
        setClickable(!slider);
        if (slider) setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_YES);
    }

    void setPrepareAim(Runnable prepareAim) {
        dragAim.setPrepareAim(prepareAim);
    }

    View haloLayer() {
        return haloLayer;
    }

    int haloReach() {
        return (int) Math.ceil(skin.glowReach());
    }

    void setPointerSink(ModernController.PointerSink sink) {
        this.pointerSink = sink;
    }

    void setGamepad(LayoutGamepad gamepad, int slot, Runnable gamepadChanged) {
        setGamepad(gamepad, slot, -1, gamepadChanged);
    }

    void setGamepad(LayoutGamepad gamepad, int slot, int secondarySlot, Runnable gamepadChanged) {
        this.gamepad = gamepad;
        this.gamepadSlot = slot;
        this.secondaryGamepadSlot = secondarySlot;
        this.gamepadChanged = gamepadChanged;
    }

    void setLayoutSwitchListener(LayoutSwitchListener listener) {
        this.layoutSwitchListener = listener;
    }

    void setHaptics(boolean enabled) {
        this.hapticsEnabled = enabled;
    }

    void setRestingAlpha(float alpha) {
        float clamped = Math.max(0f, Math.min(1f, alpha));
        boolean wasVisible = restingAlpha > 0f;
        restingAlpha = clamped;
        applyAlphaAndRedraw();
        if (wasVisible != (clamped > 0f)) {
            invalidate();
            haloLayer.invalidate();
        }
    }

    @Override
    public boolean hasOverlappingRendering() {
        return false;
    }

    private void slide(MotionEvent event, int index) {
        setSliderValue(PadSlider.value(button, event.getX(index), event.getY(index), getWidth(), getHeight(), density));
    }

    private void setSliderValue(float value) {
        if (sliderValue == value) return;
        sliderValue = value;
        invalidate();
        if (gamepad == null || gamepadSlot < 0) return;
        PadCustomButton.Axis axis = button.axis;
        if (axis.trigger) gamepad.setTrigger(gamepadSlot, axis.side, value);
        else gamepad.setStickAxis(gamepadSlot, axis.side, axis.y, value);
        if (gamepadChanged != null) gamepadChanged.run();
    }

    @Override
    public void onInitializeAccessibilityNodeInfo(AccessibilityNodeInfo info) {
        super.onInitializeAccessibilityNodeInfo(info);
        if (!slider) return;
        info.setClassName(android.widget.SeekBar.class.getName());
        info.setRangeInfo(AccessibilityNodeInfo.RangeInfo.obtain(AccessibilityNodeInfo.RangeInfo.RANGE_TYPE_INT,
                button.axis.trigger ? 0 : -100, 100, Math.round(sliderValue * 100)));
        info.setScrollable(true);
        info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SET_PROGRESS);
        info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_FORWARD);
        info.addAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_SCROLL_BACKWARD);
    }

    @Override
    public boolean performAccessibilityAction(int action, android.os.Bundle args) {
        if (!slider) return super.performAccessibilityAction(action, args);
        float value;
        if (action == AccessibilityNodeInfo.ACTION_SCROLL_FORWARD) value = sliderValue + .1f;
        else if (action == AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD) value = sliderValue - .1f;
        else if (action == android.R.id.accessibilityActionSetProgress && args != null) {
            value = args.getFloat(AccessibilityNodeInfo.ACTION_ARGUMENT_PROGRESS_VALUE, Float.NaN) / 100;
        } else return super.performAccessibilityAction(action, args);
        if (!isShown() || !Float.isFinite(value)) return false;
        removeCallbacks(springBack);
        setSliderValue(Math.max(button.axis.trigger ? 0 : -1, Math.min(1, value)));
        sendAccessibilityEvent(android.view.accessibility.AccessibilityEvent.TYPE_VIEW_SELECTED);
        if (button.spring) postDelayed(springBack, 250);
        if (groupTap != null) groupTap.run();
        return true;
    }

    @Override
    public boolean performClick() {
        if (slider) return false;
        if (!isShown() || activePointerId != MotionEvent.INVALID_POINTER_ID) return false;
        super.performClick();
        long now = android.os.SystemClock.uptimeMillis();
        MotionEvent down = MotionEvent.obtain(now, now, MotionEvent.ACTION_DOWN, getWidth()/2f, getHeight()/2f, 0);
        handleDown(down, 0);
        down.recycle();
        handleUp(now);
        return true;
    }

    @Override
    public void onWindowFocusChanged(boolean focused) {
        super.onWindowFocusChanged(focused);
        if (!focused) cancelInput();
    }

    private void cancelInput() {
        releaseInput();
        if (groupCancel != null) groupCancel.run();
    }

    @SuppressLint("ClickableViewAccessibility")
    @Override
    public boolean onTouchEvent(MotionEvent event) {
        if (android.os.Build.VERSION.SDK_INT >= 33 && (event.getFlags() & MotionEvent.FLAG_CANCELED) != 0
                && event.getPointerId(event.getActionIndex()) == activePointerId) {
            cancelInput();
            return true;
        }
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_DOWN: {
                requestUnbufferedDispatch(event);
                if (activePointerId == MotionEvent.INVALID_POINTER_ID) {
                    handleDown(event, 0);
                }
                return true;
            }
            case MotionEvent.ACTION_POINTER_DOWN: {
                if (activePointerId == MotionEvent.INVALID_POINTER_ID) {
                    requestUnbufferedDispatch(event);
                    handleDown(event, event.getActionIndex());
                }
                return true;
            }
            case MotionEvent.ACTION_MOVE: {
                if (activePointerId == MotionEvent.INVALID_POINTER_ID) return false;
                int index = event.findPointerIndex(activePointerId);
                if (index < 0) {
                    if (slider) releaseInput();
                    else holdGyro(latched);
                    return true;
                }
                if (slider) slide(event, index);
                if (button.dragAim && dragAim.isAiming()) {
                    int history = event.getHistorySize();
                    for (int h = 0; h < history; h++) {
                        dragAim.move(event.getHistoricalX(index, h), event.getHistoricalY(index, h),
                                PadControlView.eventTimeNs(event, h), true);
                    }
                    dragAim.move(event.getX(index), event.getY(index),
                            PadControlView.eventTimeNs(event, -1), false);
                }
                return true;
            }
            case MotionEvent.ACTION_POINTER_UP: {
                int id = event.getPointerId(event.getActionIndex());
                if (id == activePointerId) {
                    if (slider && !button.spring) slide(event, event.getActionIndex());
                    handleUp(event.getEventTime());
                }
                return true;
            }
            case MotionEvent.ACTION_UP: {
                int id = event.getPointerId(event.getActionIndex());
                if (id == activePointerId) {
                    if (slider && !button.spring) slide(event, event.getActionIndex());
                    handleUp(event.getEventTime());
                } else if (activePointerId != MotionEvent.INVALID_POINTER_ID) {
                    releaseInput();
                }
                return true;
            }
            case MotionEvent.ACTION_CANCEL:
                cancelInput();
                return true;
            default:
                return false;
        }
    }

    private void handleDown(MotionEvent event, int index) {
        if (pendingSwitchScheduled) {
            removeCallbacks(pendingSwitchCommit);
            pendingSwitchScheduled = false;
            pendingSwitch = false;
            if (pressed) {
                pressed = false;
                applyAllNonSwitch(false);
            }
        }
        activePointerId = event.getPointerId(index);
        downEventTimeMs = event.getEventTime();
        removeCallbacks(easeTick);
        if (slider) {
            removeCallbacks(springBack);
            pressed = true;
            pressLevel = 1f;
            slide(event, index);
        } else if (button.hasSwitchLayout()) {
            // Defer layout switch until ACTION_UP while holding paired non-switch actions cleanly (#294).
            pendingSwitch = true;
            pressed = true;
            pressLevel = 1f;
            applyAllNonSwitch(true);
        } else if (!hasHoldableNonSwitchAction()) {
            pressed = true;
            pressLevel = 1f;
            applyAllNonSwitch(true);
        } else if (button.toggle) {
            latched = !latched;
            pressLevel = latched ? 1f : 0f;
            applyAllNonSwitch(latched);
        } else {
            pressed = true;
            pressLevel = 1f;
            applyAllNonSwitch(true);
        }
        // A toggle button aims while it is switched on, every other one while the finger is on it. Some Android versions
        // take the window's focus for a moment when the screen turns; that lets go of everything held, a toggle too.
        holdGyro(pressed || latched);
        if (button.dragAim) {
            dragAim.begin(event.getX(index), event.getY(index));
        }
        if (hapticsEnabled) {
            if (button.haptic == null || button.haptic.isDefault()) {
                Haptics.perform(this, Haptics.Kind.CLICK);
            } else {
                Haptics.performStyle(this, button.haptic, Haptics.Kind.CLICK);
            }
        }
        applyAlphaAndRedraw();
    }

    private void handleUp(long eventTimeMs) {
        holdGyro(latched);
        activePointerId = MotionEvent.INVALID_POINTER_ID;
        dragAim.end();
        if (slider && button.spring) setSliderValue(0);
        if (pendingSwitch) {
            long heldMs = Math.max(0L, eventTimeMs - downEventTimeMs);
            long delayMs = hasHoldableNonSwitchAction() ? Math.max(0L, MIN_SWITCH_PRESS_MS - heldMs) : 0L;
            pendingSwitchScheduled = true;
            removeCallbacks(pendingSwitchCommit);
            if (delayMs == 0L) {
                // Release paired inputs immediately, but post the layout switch so ViewGroup.dispatchTouchEvent
                // finishes iterating active touch targets before overlay.sync() removes sibling views.
                if (pressed) {
                    pressed = false;
                    applyAllNonSwitch(false);
                }
                startEase();
                post(pendingSwitchCommit);
            } else {
                postDelayed(pendingSwitchCommit, delayMs);
            }
            return;
        }
        if (!hasHoldableNonSwitchAction()) {
            pressed = false;
            startEase();
        } else if (!button.toggle && pressed) {
            pressed = false;
            applyAllNonSwitch(false);
            startEase();
        } else {
            applyAlphaAndRedraw();
        }
        if (groupTap != null) groupTap.run();
    }

    private void commitPendingSwitch() {
        pendingSwitchScheduled = false;
        if (!pendingSwitch) return;
        pendingSwitch = false;
        if (pressed) {
            pressed = false;
            applyAllNonSwitch(false);
        }
        startEase();
        LayoutSwitchListener listener = layoutSwitchListener;
        String targetPresetId = button.switchTargetPresetId();
        if (groupTap != null) groupTap.run();
        if (listener != null && !targetPresetId.isEmpty()) {
            listener.onSwitchLayout(targetPresetId, button.isSwitchToggleBack());
        }
    }

    private void startEase() {
        if (restingAlpha <= 0f) {
            pressLevel = 0f;
            applyAlphaAndRedraw();
            return;
        }
        releasedAtMs = AnimationUtils.currentAnimationTimeMillis();
        removeCallbacks(easeTick);
        postOnAnimation(easeTick);
        applyAlphaAndRedraw();
    }

    private boolean hasHoldableNonSwitchAction() {
        return isHoldableKind(button.bindingKind)
                || (button.secondary != null && isHoldableKind(button.secondary.bindingKind));
    }

    private static boolean isHoldableKind(PadCustomButton.BindingKind kind) {
        return kind == PadCustomButton.BindingKind.KEY
                || kind == PadCustomButton.BindingKind.KEY_CHORD
                || kind == PadCustomButton.BindingKind.MOUSE_BUTTON
                || kind == PadCustomButton.BindingKind.GAMEPAD_BUTTON;
    }

    private void applyAllNonSwitch(boolean down) {
        applyPrimaryNonSwitch(down);
        PadButtonAction sec = button.secondary;
        if (sec != null) {
            applySecondaryNonSwitch(sec, down);
        }
    }

    private void applyPrimaryNonSwitch(boolean down) {
        switch (button.bindingKind) {
            case KEY:
                if (heldInputs != null) heldInputs.key(button.keyAt(0), down);
                break;
            case KEY_CHORD:
                if (heldInputs != null) {
                    if (down) {
                        for (int i = 0; i < button.keyCount(); i++) heldInputs.key(button.keyAt(i), true);
                    } else {
                        for (int i = button.keyCount() - 1; i >= 0; i--) heldInputs.key(button.keyAt(i), false);
                    }
                }
                break;
            case MOUSE_BUTTON:
                if (heldInputs != null) heldInputs.mouse(button.mouseButton, down);
                break;
            case MOUSE_SCROLL:
                if (down && pointerSink != null) {
                    pointerSink.scroll(button.scrollDirection * 120, 0);
                }
                break;
            case GAMEPAD_BUTTON:
                applyGamepadInput(gamepadSlot, button.gamepadInput, down, false);
                break;
            case SWITCH_LAYOUT:
            default:
                break;
        }
    }

    private void applySecondaryNonSwitch(PadButtonAction sec, boolean down) {
        switch (sec.bindingKind) {
            case KEY:
                if (heldInputs != null) heldInputs.key(sec.keyAt(0), down);
                break;
            case KEY_CHORD:
                if (heldInputs != null) {
                    if (down) {
                        for (int i = 0; i < sec.keyCount(); i++) heldInputs.key(sec.keyAt(i), true);
                    } else {
                        for (int i = sec.keyCount() - 1; i >= 0; i--) heldInputs.key(sec.keyAt(i), false);
                    }
                }
                break;
            case MOUSE_BUTTON:
                if (heldInputs != null) heldInputs.mouse(sec.mouseButton, down);
                break;
            case MOUSE_SCROLL:
                if (down && pointerSink != null) {
                    pointerSink.scroll(sec.scrollDirection * 120, 0);
                }
                break;
            case GAMEPAD_BUTTON: {
                int slot = secondaryGamepadSlot >= 0 ? secondaryGamepadSlot : gamepadSlot;
                boolean combine = secondaryGamepadSlot < 0
                        && button.bindingKind == PadCustomButton.BindingKind.GAMEPAD_BUTTON;
                applyGamepadInput(slot, sec.gamepadInput, down, combine);
                break;
            }
            case SWITCH_LAYOUT:
            default:
                break;
        }
    }

    private void applyGamepadInput(int slot, PadCustomButton.GamepadInput input, boolean down, boolean combinePrimary) {
        if (gamepad == null || slot < 0 || input == null) return;
        if (input.triggerSide >= 0) {
            gamepad.setTrigger(slot, input.triggerSide, down ? 1f : 0f);
        } else if (combinePrimary && button.gamepadInput != null && button.gamepadInput.triggerSide < 0) {
            int combined = button.gamepadInput.buttonFlag | input.buttonFlag;
            gamepad.setButtons(slot, down ? combined : 0);
        } else {
            gamepad.setButtons(slot, down ? input.buttonFlag : 0);
        }
        if (gamepadChanged != null) gamepadChanged.run();
    }

    private void holdGyro(boolean on) {
        if (gyro != null) gyro.contact(this, on);
    }

    void releaseInput() {
        if (slider) {
            removeCallbacks(springBack);
            setSliderValue(0);
        }
        holdGyro(false);
        activePointerId = MotionEvent.INVALID_POINTER_ID;
        removeCallbacks(easeTick);
        removeCallbacks(pendingSwitchCommit);
        pendingSwitch = false;
        pendingSwitchScheduled = false;
        dragAim.cancel();
        if (pressed || latched) {
            pressed = false;
            latched = false;
            if (hasHoldableNonSwitchAction()) applyAllNonSwitch(false);
        }
        pressLevel = 0f;
        applyAlphaAndRedraw();
    }

    @Override
    public void setVisibility(int visibility) {
        super.setVisibility(visibility);
        haloLayer.setVisibility(visibility);
        if (visibility != VISIBLE) releaseInput();
    }

    @Override
    protected void onVisibilityChanged(View changedView, int visibility) {
        super.onVisibilityChanged(changedView, visibility);
        if (visibility != VISIBLE) releaseInput();
    }

    @Override
    protected void onDetachedFromWindow() {
        super.onDetachedFromWindow();
        releaseInput();
    }

    private void applyAlphaAndRedraw() {
        boolean active = pressed || latched;
        float level = active ? 1f : pressLevel;
        float alpha = PadControlView.alpha(restingAlpha, level);
        if (Float.compare(getAlpha(), alpha) != 0) setAlpha(alpha);
        if (Float.compare(haloLayer.getAlpha(), alpha) != 0) haloLayer.setAlpha(alpha);
        if (restingAlpha > 0f) {
            invalidate();
            haloLayer.invalidate();
        }
    }

    @Override
    protected void onDraw(Canvas canvas) {
        if (restingAlpha <= 0f) return;
        if (slider) PadSlider.draw(canvas, skin, button, 0, 0, getWidth(), getHeight(), pressLevel, sliderValue);
        else drawButton(canvas, skin, button, 0f, 0f, getWidth(), getHeight(), pressLevel, latched);
    }

    private void drawHalo(Canvas canvas, float left, float top, float width, float height) {
        float edge = PadPainter.EDGE_DP * density;
        if (button.shape == PadCustomButton.Shape.ROUND) {
            skin.glowDisc(canvas, left + width / 2f, top + height / 2f,
                    width / 2f - edge, height / 2f - edge, pressLevel);
        } else {
            shapeRect.set(left + edge, top + edge, left + width - edge, top + height - edge);
            float radius = button.shape == PadCustomButton.Shape.PILL
                    ? Math.min(shapeRect.width(), shapeRect.height()) / 2f
                    : Math.min(shapeRect.width(), shapeRect.height()) * 0.22f;
            skin.glowSlab(canvas, shapeRect, radius, pressLevel);
        }
    }

    /** Shared {@link PadSkin70} renderer used by both live play and {@link PadEditorSurface}. */
    static void drawButton(Canvas canvas, PadSkin70 skin, PadCustomButton button,
                           float left, float top, float width, float height,
                           float pressLevel, boolean latched) {
        if (skin.hidden() || width <= 0f || height <= 0f) return;
        if (button.bindingKind == PadCustomButton.BindingKind.SLIDER) {
            PadSlider.draw(canvas, skin, button, left, top, width, height, pressLevel, 0);
            return;
        }
        float edge = PadPainter.EDGE_DP * skin.density;
        float cx = left + width / 2f;
        float cy = top + height / 2f;
        float minSide = Math.min(width, height);
        float rx = width / 2f - edge;
        float ry = height / 2f - edge;
        if (button.shape == PadCustomButton.Shape.ROUND) {
            skin.disc(canvas, cx, cy, rx, ry, pressLevel);
        } else {
            skin.inner.set(left + edge, top + edge, left + width - edge, top + height - edge);
            float radius = button.shape == PadCustomButton.Shape.PILL
                    ? Math.min(skin.inner.width(), skin.inner.height()) / 2f
                    : Math.min(skin.inner.width(), skin.inner.height()) * 0.22f;
            skin.slab(canvas, skin.inner, radius, pressLevel);
        }
        float sunk = skin.sink(pressLevel);
        float innerMin = Math.max(8f * skin.density, minSide - 2f * edge - 2f * sunk);
        float innerWidth = Math.max(8f * skin.density, width - 2f * edge - 2f * sunk);
        android.graphics.Bitmap picture = button.picture.isEmpty() ? null : skin.pictures.icons.get(button.picture);
        boolean hasIcon = picture != null || button.icon != null && button.icon != PadCustomButton.Icon.NONE;
        if (hasIcon) {
            boolean hasCaption = button.label != null && !button.label.isEmpty();
            if (hasCaption) {
                String text = button.effectiveLabel();
                float iconCy = button.toggle ? cy - innerMin * 0.16f : cy - innerMin * 0.12f;
                PadCustomIcons.draw(canvas, skin, button.icon, picture, cx, iconCy, innerMin * 0.23f);
                float captionSize = innerMin * 0.20f;
                float captionY = button.toggle ? cy + innerMin * 0.18f : cy + innerMin * 0.26f;
                float room = innerWidth * 0.78f;
                if (button.shape == PadCustomButton.Shape.ROUND) {
                    // A round button is narrower below its middle.
                    float low = (captionY - cy + captionSize / 2f) * 2f / innerMin;
                    room = Math.min(room, innerWidth * 0.92f * (float) Math.sqrt(Math.max(0f, 1f - low * low)));
                }
                skin.text(canvas, text, cx, captionY, skin.fit(text, captionSize, 8f * skin.density, room));
            } else {
                float iconCy = button.toggle ? cy - innerMin * 0.08f : cy;
                PadCustomIcons.draw(canvas, skin, button.icon, picture, cx, iconCy, innerMin * 0.30f);
            }
        } else {
            String text = button.effectiveLabel();
            float baseTextSize = innerMin * (text.length() <= 2 ? 0.40f : 0.32f);
            float textCy = button.toggle ? cy - innerMin * 0.08f : cy;
            skin.text(canvas, text, cx, textCy,
                    skin.fit(text, baseTextSize, 9f * skin.density, innerWidth * 0.78f));
        }
        if (button.toggle) {
            float dotR = Math.max(2.5f * skin.density, innerMin * 0.065f);
            float dotY = top + height - edge - sunk - Math.max(6f * skin.density, innerMin * 0.16f);
            int color = latched ? skin.pressedRim : PadSkin70.alpha(skin.rim, 0.55f);
            canvas.drawCircle(cx, dotY, dotR, skin.fill(color));
        }
    }
}
