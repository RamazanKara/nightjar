package com.limelight.binding.input.pad;

import android.annotation.SuppressLint;
import android.content.Context;
import android.graphics.Rect;
import android.view.Gravity;
import android.view.View;
import android.widget.FrameLayout;

import com.limelight.binding.input.ControllerHandler;
import com.limelight.binding.input.LayoutGamepad;
import com.limelight.binding.input.TouchGyroSensor;
import com.limelight.binding.input.TouchLayout;
import com.limelight.binding.input.touch.PointerAcceleration;
import com.limelight.ui.OverlayPlacement;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Map;
import java.util.function.BooleanSupplier;

/**
 * Coordinates {@link PadTouchZoneView}s and {@link PadCustomButtonView}s inside {@link ModernController}'s
 * stream frame with strict Z-order (touch zones below {@link PadReachLayer}/{@link PadControlView}
 * and custom buttons above touch zones), zero child additions when empty, edge-to-edge negative
 * margins for touch zones, and safe-inset placement for custom buttons.
 */
final class PadCustomOverlay {
    private static final int ZONE_TOKEN_BASE = 0x10000;
    private static final int BUTTON_TOKEN_BASE = 0x20000;
    static final int CONTROL_TOKEN_BASE = 0x30000;
    private static final int[] MOVE_STICK_SLOTS = {
            PadLayout.Control.WASD.ordinal(),
            PadLayout.Control.FACE.ordinal(),
    };
    private static final int[] LOOK_STICK_SLOTS = {
            PadLayout.Control.DPAD.ordinal(),
            PadLayout.Control.SELECT.ordinal(),
    };

    private final Context context;
    private final FrameLayout frame;
    private final PadSkin70 skin;
    private final PadHeldInputs heldInputs;
    private final LayoutGamepad gamepad;
    private final Runnable gamepadChanged;
    private final PadTouchZoneHandler.AimForwarder aimForwarder = new PadTouchZoneHandler.AimForwarder();
    private final List<PadTouchZoneView> zoneViews = new ArrayList<>();
    private final List<PadCustomButtonView> buttonViews = new ArrayList<>();
    private View outside;
    private PadCustomButton openGroup;
    private final float[] box = new float[4];

    private ModernController.PointerSink pointerSink;
    private PadCustomButtonView.LayoutSwitchListener layoutSwitchListener;
    private boolean hapticsEnabled = true;
    private boolean explicitSafeInsets;
    private int safeLeft, safeTop, safeRight, safeBottom;
    private boolean hasLookZone;
    ControllerHandler controller;
    BooleanSupplier playing;
    TouchGyroSensor gyro;
    /** The built-in controls on the frame, which outlive a layout's zones; the chosen ones hold the gyro too. */
    private final Map<PadLayout.Control, PadControlView> controls;
    private String defaultStickCurve = PointerAcceleration.LINEAR;
    private int defaultStickSpeedPercent = PadTouchZone.DEFAULT_SENSITIVITY;

    private boolean legacyMouseAim;

    private abstract class CameraOutput implements PadTouchZoneHandler.PointerOut {
        @Override public float gain(boolean horizontal) {
            return legacyMouseAim && pointerSink != null ? pointerSink.legacyAimGain(horizontal) : 1;
        }

        @Override public void move(int dx, int dy) {
            if (pointerSink != null) pointerSink.aim(dx, dy);
        }
    }

    private final PadTouchZoneHandler.PointerOut pointerOut = new CameraOutput() {
        @Override
        public void tap(int mouseButton) {
            // Zone views dispatch tap clicks via PadTouchZoneView.onTap; fallback via sink if direct.
            if (pointerSink != null) {
                for (PadTouchZoneView zv : zoneViews) {
                    if (zv.zone.kind.isLook()) {
                        zv.onTap(mouseButton);
                        return;
                    }
                }
            }
        }
    };

    PadCustomOverlay(Context context, FrameLayout frame, PadSkin70 skin, PadHeldInputs heldInputs,
                     LayoutGamepad gamepad, Runnable gamepadChanged,
                     Map<PadLayout.Control, PadControlView> controls) {
        this.context = context;
        this.frame = frame;
        this.skin = skin;
        this.heldInputs = heldInputs;
        this.gamepad = gamepad;
        this.gamepadChanged = gamepadChanged;
        this.controls = controls;
        this.safeLeft = frame.getPaddingLeft();
        this.safeTop = frame.getPaddingTop();
        this.safeRight = frame.getPaddingRight();
        this.safeBottom = frame.getPaddingBottom();
        PadCameraTicker.drive(aimForwarder);
    }

    void setPointerSink(ModernController.PointerSink sink) {
        this.pointerSink = sink;
        for (PadTouchZoneView zv : zoneViews) zv.setPointerSink(sink);
        for (PadCustomButtonView bv : buttonViews) bv.setPointerSink(sink);
    }

    void setHaptics(boolean haptics) {
        this.hapticsEnabled = haptics;
        for (PadCustomButtonView bv : buttonViews) bv.setHaptics(haptics);
    }

    void setLayoutSwitchListener(PadCustomButtonView.LayoutSwitchListener listener) {
        this.layoutSwitchListener = listener;
        for (PadCustomButtonView bv : buttonViews) bv.setLayoutSwitchListener(listener);
    }

    boolean setSafeInsets(int left, int top, int right, int bottom) {
        if (explicitSafeInsets && safeLeft == left && safeTop == top
                && safeRight == right && safeBottom == bottom) {
            return false;
        }
        explicitSafeInsets = true;
        safeLeft = Math.max(0, left);
        safeTop = Math.max(0, top);
        safeRight = Math.max(0, right);
        safeBottom = Math.max(0, bottom);
        return true;
    }

    PadTouchZoneHandler.AimForwarder aimForwarder() {
        return aimForwarder;
    }

    void setDefaultStickAimConfig(String curve, int speedPercent) {
        this.defaultStickCurve = curve == null ? PointerAcceleration.LINEAR : curve;
        this.defaultStickSpeedPercent = Math.max(PadTouchZone.MIN_SENSITIVITY,
                Math.min(PadTouchZone.MAX_SENSITIVITY, speedPercent));
    }

    /**
     * When no {@code LOOK_*} touch zone defines the layout's camera output, selects right-stick
     * camera mode for controller buttons or mouse mode for KBM buttons when idle.
     */
    void prepareButtonAim(boolean preferStick) {
        if (hasLookZone) return;
        if (aimForwarder.activeCount() == 0 && !aimForwarder.isDecaying()) {
            if (preferStick) {
                aimForwarder.reconfigure(defaultStickCurve, defaultStickSpeedPercent, false, true);
            } else {
                aimForwarder.reconfigure(null, PadTouchZone.DEFAULT_SENSITIVITY, false, false);
            }
        }
    }

    /** Rebuilds overlay views from {@code layout} while guaranteeing 0 views added when empty. */
    @SuppressLint("RtlHardcoded")
    void sync(PadLayout layout, boolean shown, boolean editing, float baseOpacity) {
        removeViews();
        List<PadTouchZone> zones = layout.touchZones();
        List<PadCustomButton> buttons = layout.customButtons();
        legacyMouseAim = layout.legacyMouseAim;
        configureAimFromZones(zones);
        skin.pictures.prepare(PadNamedPresets.store(context), layout, () -> {
            for (PadCustomButtonView view : buttonViews) view.invalidate();
        });
        PadTouchZoneHandler.StickSink aimStickSink = stickSink(LOOK_STICK_SLOTS[0]);
        aimForwarder.setSinks(pointerOut, aimStickSink);
        if (zones.isEmpty() && buttons.isEmpty()) return;

        PadTouchZone owner = PadGyroConfig.owner(layout);
        int customSlotBase = PadLayout.Control.values().length;
        int gyroSlot = customSlotBase + buttons.size() * 2;
        int moveSlotIdx = 0;
        int lookSlotIdx = 0;

        int zoneInsertAt = firstModernChildIndex();
        for (int i = 0; i < zones.size(); i++) {
            PadTouchZone z = zones.get(i);
            PadTouchZoneHandler handler = new PadTouchZoneHandler(z, heldInputs, aimForwarder, ZONE_TOKEN_BASE + i);
            PadTouchZoneView zv = new PadTouchZoneView(context, z, handler, skin);
            PadTouchZoneHandler.StickSink zoneStick = null;
            if (z.kind == PadTouchZone.Kind.MOVE_STICK) {
                int slotIndex = MOVE_STICK_SLOTS[Math.min(moveSlotIdx++, MOVE_STICK_SLOTS.length - 1)];
                zoneStick = stickSink(slotIndex);
            } else if (z.kind == PadTouchZone.Kind.LOOK_STICK) {
                int slotIndex = LOOK_STICK_SLOTS[Math.min(lookSlotIdx++, LOOK_STICK_SLOTS.length - 1)];
                zoneStick = slotIndex == LOOK_STICK_SLOTS[0]
                        ? aimStickSink : stickSink(slotIndex);
            }
            PadTouchZoneHandler.PointerOut zonePointerOut = z.kind.isLook() ? new CameraOutput() {
                @Override
                public void tap(int mouseButton) {
                    zv.onTap(mouseButton);
                }
            } : null;
            handler.setSinks(zonePointerOut, zoneStick);
            if (z == owner && controller != null) {
                boolean stick = z.kind == PadTouchZone.Kind.LOOK_STICK;
                if (stick) gamepad.ensureSlotCount(gyroSlot + 1);
                gyro = new TouchGyroSensor(controller, zv, playing,
                        new PadGyroAim(z, pointerOut, stick ? stickSink(gyroSlot) : null),
                        z.gyro.buttons.isEmpty(), stick);
                zv.gyro = gyro;
                for (PadControlView view : controls.values()) {
                    if (z.gyro.buttons.contains(PadGyroConfig.id(view.control))) view.gyro = gyro;
                }
            }
            zv.setPointerSink(pointerSink);
            zoneViews.add(zv);
            frame.addView(zv, zoneInsertAt++, new FrameLayout.LayoutParams(0, 0, Gravity.TOP | Gravity.LEFT));
        }

        int buttonInsertAt = afterLastModernChildIndex();
        if (gamepad != null && !buttons.isEmpty()) {
            gamepad.ensureSlotCount(customSlotBase + buttons.size() * 2);
        }
        for (int i = 0; i < buttons.size(); i++) {
            PadCustomButton b = buttons.get(i);
            PadCustomButtonView bv = new PadCustomButtonView(context, b, skin, heldInputs,
                    aimForwarder, BUTTON_TOKEN_BASE + i);
            if (gyro != null && owner.gyro.buttons.contains(b.id)) bv.gyro = gyro;
            bv.setPrepareAim(() -> prepareButtonAim(b.bindingKind == PadCustomButton.BindingKind.GAMEPAD_BUTTON));
            bv.setPointerSink(pointerSink);
            bv.setGamepad(gamepad, customSlotBase + i * 2, customSlotBase + i * 2 + 1, gamepadChanged);
            bv.setLayoutSwitchListener(layoutSwitchListener);
            bv.setHaptics(hapticsEnabled);
            buttonViews.add(bv);
            frame.addView(bv.haloLayer(), buttonInsertAt++,
                    new FrameLayout.LayoutParams(0, 0, Gravity.TOP | Gravity.LEFT));
        }
        // The dismiss target sits above normal controls and below entries. Keep it attached throughout
        // dispatch so the pointer which closes a group cannot be retargeted to the game.
        boolean groups = false;
        for (PadCustomButtonView bv : buttonViews) {
            if (!bv.button.groupId.isEmpty()) continue;
            if (bv.button.bindingKind == PadCustomButton.BindingKind.GROUP && layout.hasGroupMembers(bv.button.id)) {
                groups = true;
                bv.groupTap = () -> showGroup(bv.button);
                bv.setContentDescription(context.getString(com.limelight.R.string.pad_group) + " " + bv.button.groupName());
            }
            frame.addView(bv, buttonInsertAt++, new FrameLayout.LayoutParams(0, 0, Gravity.TOP | Gravity.LEFT));
        }
        if (groups) {
            outside = new View(context) {
                @Override public boolean onTouchEvent(android.view.MotionEvent event) {
                    if (event.getActionMasked() == android.view.MotionEvent.ACTION_UP) performClick();
                    if (event.getActionMasked() == android.view.MotionEvent.ACTION_CANCEL) showGroup(null);
                    return true;
                }
            };
            outside.setOnClickListener(v -> showGroup(null));
            outside.setContentDescription(context.getString(com.limelight.R.string.pad_group_close));
            outside.setVisibility(View.GONE);
            frame.addView(outside, buttonInsertAt++, new FrameLayout.LayoutParams(-1, -1, Gravity.TOP | Gravity.LEFT));
            for (PadCustomButtonView bv : buttonViews) {
                if (bv.button.groupId.isEmpty()) continue;
                bv.groupTap = () -> {
                    if (openGroup != null && openGroup.closeAfterPress) showGroup(null);
                };
                bv.groupCancel = () -> showGroup(null);
                frame.addView(bv, buttonInsertAt++, new FrameLayout.LayoutParams(0, 0, Gravity.TOP | Gravity.LEFT));
            }
        }
        applyPassiveFrameRateCategory();
        place(shown, editing, baseOpacity);
    }

    @SuppressLint("RtlHardcoded")
    void place(boolean shown, boolean editing, float baseOpacity) {
        if (zoneViews.isEmpty() && buttonViews.isEmpty()) return;
        boolean visible = shown && !editing;
        if (!visible) releaseInput();

        int frameW = frame.getWidth();
        int frameH = frame.getHeight();
        int padL = frame.getPaddingLeft();
        int padT = frame.getPaddingTop();
        int padR = frame.getPaddingRight();
        int padB = frame.getPaddingBottom();
        int insetL = explicitSafeInsets ? safeLeft : padL;
        int insetT = explicitSafeInsets ? safeTop : padT;
        int insetR = explicitSafeInsets ? safeRight : padR;
        int insetB = explicitSafeInsets ? safeBottom : padB;
        float density = context.getResources().getDisplayMetrics().density;

        if ((padL | padT | padR | padB) != 0) {
            frame.setClipToPadding(false);
            frame.setClipChildren(false);
        }

        if (outside != null) {
            FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) outside.getLayoutParams();
            lp.setMargins(-padL, -padT, -padR, -padB);
            outside.setLayoutParams(lp);
        }

        for (PadTouchZoneView zv : zoneViews) {
            zv.setVisibility(visible ? View.VISIBLE : View.GONE);
            zv.setBaseOpacity(baseOpacity);
            if (frameW <= 0 || frameH <= 0) continue;
            zv.zone.pixelBounds(frameW, frameH, box);
            int zLeft = Math.round(box[0]);
            int zTop = Math.round(box[1]);
            int zRight = Math.round(box[0] + box[2]);
            int zBottom = Math.round(box[1] + box[3]);
            FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) zv.getLayoutParams();
            lp.gravity = Gravity.TOP | Gravity.LEFT;
            lp.width = Math.max(1, zRight - zLeft);
            lp.height = Math.max(1, zBottom - zTop);
            lp.leftMargin = zLeft - padL;
            lp.topMargin = zTop - padT;
            zv.setLayoutParams(lp);
        }

        if (gyro != null) gyro.setVisible(visible);
        int safeW = Math.max(0, frameW - insetL - insetR);
        int safeH = Math.max(0, frameH - insetT - insetB);
        for (PadCustomButtonView bv : buttonViews) {
            bv.setVisibility(visible && (bv.button.groupId.isEmpty() || inOpenGroup(bv)) ? View.VISIBLE : View.GONE);
            if (frameW > 0 && frameH > 0) {
                bv.button.bounds(safeW, safeH, density, box);
                FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) bv.getLayoutParams();
                lp.gravity = Gravity.TOP | Gravity.LEFT;
                lp.width = Math.round(box[2]);
                lp.height = Math.round(box[3]);
                lp.leftMargin = Math.round(box[0]) + (insetL - padL);
                lp.topMargin = Math.round(box[1]) + (insetT - padT);
                bv.setLayoutParams(lp);
                int reach = bv.haloReach();
                FrameLayout.LayoutParams hp = (FrameLayout.LayoutParams) bv.haloLayer().getLayoutParams();
                hp.gravity = Gravity.TOP | Gravity.LEFT;
                hp.width = lp.width + 2 * reach;
                hp.height = lp.height + 2 * reach;
                hp.leftMargin = lp.leftMargin - reach;
                hp.topMargin = lp.topMargin - reach;
                bv.haloLayer().setLayoutParams(hp);
            }
            bv.setRestingAlpha(baseOpacity * bv.button.opacity / 100f);
        }
    }

    private boolean inOpenGroup(PadCustomButtonView view) {
        return openGroup != null && openGroup.id.equals(view.button.groupId);
    }

    private void showGroup(PadCustomButton group) {
        if (openGroup == group) return;
        openGroup = group;
        outside.setVisibility(group == null ? View.GONE : View.VISIBLE);
        for (PadCustomButtonView view : buttonViews) {
            // setVisibility also releases held and latched actions, including a secondary binding.
            if (!view.button.groupId.isEmpty()) view.setVisibility(inOpenGroup(view) ? View.VISIBLE : View.GONE);
        }
    }

    void releaseInput() {
        showGroup(null);
        if (gyro != null) gyro.setVisible(false);
        for (PadTouchZoneView zv : zoneViews) zv.releaseInput();
        for (PadCustomButtonView bv : buttonViews) bv.releaseInput();
        aimForwarder.cancelAll();
    }

    void removeViews() {
        if (gyro != null) {
            gyro.close();
            gyro = null;
            for (PadControlView view : controls.values()) view.gyro = null;
        }
        releaseInput();
        for (PadTouchZoneView zv : zoneViews) frame.removeView(zv);
        for (PadCustomButtonView bv : buttonViews) {
            frame.removeView(bv);
            frame.removeView(bv.haloLayer());
        }
        if (outside != null) frame.removeView(outside);
        outside = null;
        zoneViews.clear();
        buttonViews.clear();
    }

    void collectVisibleBounds(List<Rect> out) {
        for (PadCustomButtonView bv : buttonViews) {
            if (bv.button.opacity > 0) OverlayPlacement.addVisible(bv, frame, out);
        }
    }

    /** Keeps passive custom touch zones and buttons from casting Android 15+ frame-rate votes. */
    void applyPassiveFrameRateCategory() {
        if (android.os.Build.VERSION.SDK_INT < android.os.Build.VERSION_CODES.VANILLA_ICE_CREAM) {
            return;
        }
        for (PadTouchZoneView zv : zoneViews) {
            zv.setRequestedFrameRate(View.REQUESTED_FRAME_RATE_CATEGORY_NO_PREFERENCE);
        }
        for (PadCustomButtonView bv : buttonViews) {
            bv.setRequestedFrameRate(View.REQUESTED_FRAME_RATE_CATEGORY_NO_PREFERENCE);
            bv.haloLayer().setRequestedFrameRate(View.REQUESTED_FRAME_RATE_CATEGORY_NO_PREFERENCE);
        }
    }

    List<PadTouchZoneView> zoneViews() {
        return Collections.unmodifiableList(zoneViews);
    }

    List<PadCustomButtonView> buttonViews() {
        return Collections.unmodifiableList(buttonViews);
    }

    private void configureAimFromZones(List<PadTouchZone> zones) {
        for (PadTouchZone z : zones) {
            if (z.kind.isLook()) {
                hasLookZone = true;
                aimForwarder.reconfigure(z.accelerationCurve, z.sensitivityPercent, z.invertY,
                        z.kind == PadTouchZone.Kind.LOOK_STICK);
                return;
            }
        }
        hasLookZone = false;
        aimForwarder.reconfigure(null, PadTouchZone.DEFAULT_SENSITIVITY, false, false);
    }

    private PadTouchZoneHandler.StickSink stickSink(int slotIndex) {
        return (right, x, y) -> {
            gamepad.setStick(slotIndex, right ? TouchLayout.RIGHT : TouchLayout.LEFT, x, y);
            gamepadChanged.run();
        };
    }

    private int firstModernChildIndex() {
        int count = frame.getChildCount();
        for (int i = 0; i < count; i++) {
            if (isModernGamepadChild(frame.getChildAt(i))) return i;
        }
        return count;
    }

    private int afterLastModernChildIndex() {
        int last = -1;
        int count = frame.getChildCount();
        for (int i = 0; i < count; i++) {
            if (isModernGamepadChild(frame.getChildAt(i))) last = i;
        }
        return last >= 0 ? last + 1 : count;
    }

    private static boolean isModernGamepadChild(View child) {
        return child instanceof PadReachLayer
                || child instanceof PadControlView.HaloLayer
                || child instanceof PadControlView
                || child instanceof PadControlView.KnobLayer;
    }
}
