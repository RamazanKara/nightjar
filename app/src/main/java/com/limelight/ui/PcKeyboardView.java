package com.limelight.ui;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Rect;
import android.graphics.RectF;
import android.os.Build;
import android.os.Bundle;
import android.os.SystemClock;
import android.view.MotionEvent;
import android.view.View;
import android.view.accessibility.AccessibilityEvent;

import androidx.annotation.NonNull;
import androidx.core.graphics.ColorUtils;
import androidx.core.view.ViewCompat;
import androidx.core.view.accessibility.AccessibilityNodeInfoCompat;
import androidx.customview.widget.ExploreByTouchHelper;

import com.limelight.R;
import com.limelight.binding.input.keyboard.PcKey;
import com.limelight.binding.input.keyboard.PcKeyboardController;
import com.limelight.binding.input.keyboard.PcKeyboardLayout;
import com.limelight.binding.input.keyboard.PcModifier;
import com.limelight.binding.input.keyboard.StickyModifiers;

import java.util.ArrayList;
import java.util.List;

/**
 * Draws the PC keyboard and turns touches into presses on its {@link PcKeyboardController}. Keys are
 * laid out from the layout's unit positions, so every size and aspect works. Nothing here allocates
 * while drawing or touching, apart from the boxed pointer id the engine uses as an owner.
 */
public final class PcKeyboardView extends View {
    // The stream's glass: opaque night keys on the see-through panel, so a label reads over any game. A held modifier
    // takes the selected tint, a locked one the moon, and the focused key the ring (on the moon, the moon's ink).
    // High contrast adds a light rim to every key and takes its own moon, ring and white labels.
    private final int key, keyModifier, keyPressed, armed, locked, focus, focusOnLocked, rim;
    private final int label, labelSecondary, labelArmed, labelLocked;

    private final PcKeyboardController controller;
    private final Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint stroke = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint text = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final RectF rect = new RectF();
    private final Runnable ticker = this::tick;
    private final float density;
    private final float gap;
    private final int translucentRim;
    private float unitX, unitY;
    private float keyOpacity = 1f;
    private boolean ticking, haptics = true;
    private int heightLimit = Integer.MAX_VALUE;

    private static final int ACCESSIBILITY_POINTER = -1;
    private final KeyNodes keyNodes;

    public PcKeyboardView(Context context, PcKeyboardController controller) {
        this(context, controller, 100);
    }

    public PcKeyboardView(Context context, PcKeyboardController controller, int opacityPercent) {
        super(context);
        this.controller = controller;
        keyNodes = new KeyNodes();
        density = context.getResources().getDisplayMetrics().density;
        gap = Math.max(1.5f, 2 * density);
        keyOpacity = Math.max(0f, Math.min(1f, opacityPercent / 100f));
        boolean highContrast = AppTheme.isHighContrast(context);
        Context glass = StreamGlass.themed(context);
        key = color(context, R.color.nj_color_surface_high);
        keyModifier = color(context, R.color.nj_color_surface);
        keyPressed = color(context, R.color.nj_color_surface_bright);
        armed = androidx.core.graphics.ColorUtils.compositeColors(
                com.google.android.material.color.MaterialColors.getColor(glass, R.attr.glassSelectedFill, 0x47F5B041), key);
        labelArmed = com.google.android.material.color.MaterialColors.getColor(glass, R.attr.glassOnSelected, 0xFFFFD79A);
        locked = color(context, highContrast ? R.color.nj_hc_color_moon : R.color.nj_color_moon);
        labelLocked = color(context, highContrast ? R.color.nj_hc_color_on_moon : R.color.nj_color_on_moon);
        focus = color(context, highContrast ? R.color.nj_hc_focus_ring_color : R.color.nj_focus_ring_color);
        focusOnLocked = color(context, highContrast ? R.color.nj_hc_color_on_moon : R.color.nj_color_on_moon);
        rim = highContrast ? color(context, R.color.nj_hc_color_rim) : 0;
        translucentRim = color(context, R.color.nj_tint_control_rim_mid);
        label = color(context, highContrast ? R.color.nj_hc_color_label : R.color.nj_color_label);
        labelSecondary = highContrast ? label : color(context, R.color.nj_color_label_secondary);
        stroke.setStyle(Paint.Style.STROKE);
        text.setTextAlign(Paint.Align.CENTER);
        text.setTypeface(AppTheme.boldFace(context));
        setContentDescription(context.getString(R.string.pc_keyboard_title));
        ViewCompat.setAccessibilityDelegate(this, keyNodes);
        // After the delegate, which makes its view focusable: the keys never take focus from the stream.
        setFocusable(false);
    }

    /** Updates key-cap fill opacity (0..100%) while keeping labels crisp. */
    public void setOpacityPercent(int opacityPercent) {
        float clamped = Math.max(0f, Math.min(1f, opacityPercent / 100f));
        if (keyOpacity == clamped) return;
        keyOpacity = clamped;
        invalidate();
    }

    float keyOpacity() {
        return keyOpacity;
    }

    private static int color(Context context, int id) {
        return androidx.core.content.ContextCompat.getColor(context, id);
    }

    /** The focused key's ring: on a locked modifier the moon's ink, so it never vanishes into the key. */
    int focusRing(boolean locked) {
        return locked ? focusOnLocked : focus;
    }

    /** The second legends' colour, readable on the tray in every theme. */
    int secondaryLabel() {
        return labelSecondary;
    }

    /** Whether a key going down vibrates: the stream's Vibrate on press. */
    public void setHaptics(boolean haptics) {
        this.haptics = haptics;
    }

    /** Redraw, and keep the repeat and navigation timer running while something needs it. */
    public void changed() {
        invalidate();
        // Legends, modifier states and the keys there are may all have changed; does nothing without a screen reader.
        keyNodes.invalidateRoot();
        if (controller.needsTick() && !ticking) {
            ticking = true;
            postOnAnimation(ticker);
        }
    }

    private void tick() {
        ticking = false;
        controller.tick(SystemClock.uptimeMillis());
        invalidate();
        if (controller.needsTick() && isAttachedToWindow()) {
            ticking = true;
            postOnAnimation(ticker);
        }
    }

    @Override
    protected void onDetachedFromWindow() {
        controller.releaseTouches();
        removeCallbacks(ticker);
        ticking = false;
        super.onDetachedFromWindow();
    }

    /** The most height the keys may take; the overlay sets it from the window and the size setting. */
    void setHeightLimit(int limit) {
        heightLimit = limit;
    }

    @Override
    protected void onMeasure(int widthSpec, int heightSpec) {
        int width = MeasureSpec.getSize(widthSpec);
        PcKeyboardLayout layout = controller.layout();
        // The full keyboard's keys are about as tall as they are wide at most; a short window squeezes them instead of
        // scrolling. With fewer rows the keyboard keeps that height, so the keys left get taller.
        int natural = Math.round(width / layout.widthUnits() * PcKeyboardLayout.FULL_ROWS * 1.1f);
        setMeasuredDimension(width, Math.max(1, Math.min(natural, heightLimit)));
    }

    @Override
    protected void onSizeChanged(int w, int h, int oldw, int oldh) {
        PcKeyboardLayout layout = controller.layout();
        unitX = w / layout.widthUnits();
        unitY = h / (float) layout.rowCount();
        updateGestureExclusion(w, h);
    }

    @Override
    protected void onLayout(boolean changed, int left, int top, int right, int bottom) {
        super.onLayout(changed, left, top, right, bottom);
        updateGestureExclusion(right - left, bottom - top);
    }

    /**
     * Excludes left and right edge bands (capped at Android's 200 dp per-edge budget) so tapping
     * edge keys (Esc, Tab, Shift, Backspace, Enter) never triggers Android 10+ back gestures.
     */
    private void updateGestureExclusion(int w, int h) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || w <= 0 || h <= 0) return;
        int edgeWidth = Math.min(w / 2, Math.round(32 * density));
        int bandHeight = Math.min(h, Math.round(200 * density));
        int top = Math.max(0, h - bandHeight);
        List<Rect> rects = new ArrayList<>(2);
        rects.add(new Rect(0, top, edgeWidth, h));
        rects.add(new Rect(Math.max(0, w - edgeWidth), top, w, h));
        ViewCompat.setSystemGestureExclusionRects(this, rects);
    }

    private void bounds(PcKey key, int row, RectF out) {
        out.set(key.x * unitX + gap / 2, row * unitY + gap / 2,
                (key.x + key.width) * unitX - gap / 2, (row + 1) * unitY - gap / 2);
    }

    private int applyKeyOpacity(int baseColor) {
        if (keyOpacity >= 0.99f) return baseColor;
        // Soften key fill over the translucent tray backdrop so the two dark layers do not
        // double-composite into a near-opaque sheet at low opacity settings (Rubylight #145).
        int alpha = Math.round(Color.alpha(baseColor) * keyOpacity * 0.6f);
        return ColorUtils.setAlphaComponent(baseColor, alpha);
    }

    private int applyLabelOpacity(int baseColor) {
        if (keyOpacity >= 0.99f) return baseColor;
        float labelAlpha = Math.max(0.75f, keyOpacity);
        int alpha = Math.round(Color.alpha(baseColor) * labelAlpha);
        return ColorUtils.setAlphaComponent(baseColor, alpha);
    }

    @Override
    protected void onDraw(Canvas canvas) {
        PcKeyboardLayout layout = controller.layout();
        unitX = getWidth() / layout.widthUnits();
        unitY = getHeight() / (float) layout.rowCount();
        float radius = Math.min(unitX, unitY) * 0.14f;
        float baseSize = Math.min(unitY * 0.42f, unitX * 0.5f);
        float ring = Math.max(2f, unitY * 0.07f);
        stroke.setStrokeWidth(ring);
        boolean translucent = keyOpacity < 0.99f;
        if (translucent) {
            text.setShadowLayer(Math.max(1f, 2f * density), 0f, Math.max(1f, density), 0xCC000000);
        } else {
            text.clearShadowLayer();
        }
        boolean shift = controller.engine().modifiers().isActive(PcModifier.SHIFT);
        boolean altGr = controller.engine().modifiers().isActive(PcModifier.ALTGR);
        // The header's buttons draw their own ring while one holds the selection.
        PcKey focused = controller.isFocusVisible() && controller.headerSelection() == null ? controller.focus().focused() : null;

        List<List<PcKey>> rows = layout.rows();
        for (int row = 0; row < rows.size(); row++) {
            List<PcKey> keys = rows.get(row);
            for (int i = 0; i < keys.size(); i++) {
                PcKey key = keys.get(i);
                bounds(key, row, rect);
                StickyModifiers.State state = key.modifier == null ? StickyModifiers.State.OFF
                        : controller.engine().modifiers().state(key.modifier);
                boolean pressed = controller.engine().isKeyHeld(key);
                int baseFill = pressed ? keyPressed : state == StickyModifiers.State.LOCKED ? locked
                        : state == StickyModifiers.State.ONCE ? armed : key.modifier != null ? keyModifier : this.key;
                fill.setColor(applyKeyOpacity(baseFill));
                canvas.drawRoundRect(rect, radius, radius, fill);
                int keyRim = rim != 0 ? rim : (translucent ? translucentRim : 0);
                if (keyRim != 0) {
                    stroke.setStrokeWidth(Math.max(1f, gap / 2));
                    stroke.setColor(keyRim);
                    canvas.drawRoundRect(rect, radius, radius, stroke);
                    stroke.setStrokeWidth(ring);
                }
                if (key == focused) {
                    stroke.setColor(focusRing(state == StickyModifiers.State.LOCKED && !pressed));
                    canvas.drawRoundRect(rect, radius, radius, stroke);
                }
                drawLabel(canvas, key, shift, altGr, baseSize, pressed ? label : state == StickyModifiers.State.LOCKED
                        ? labelLocked : state == StickyModifiers.State.ONCE ? labelArmed : label);
            }
        }
    }

    private void drawLabel(Canvas canvas, PcKey key, boolean shift, boolean altGr, float baseSize, int color) {
        String label = key.labelFor(shift, altGr);
        float size = baseSize;
        float room = rect.width() - gap * 2;
        text.setTextSize(size);
        float measured = text.measureText(label);
        if (measured > room) {
            size *= room / measured;
            text.setTextSize(size);
        }
        int effectiveColor = applyLabelOpacity(color);
        text.setColor(effectiveColor);
        float x = rect.centerX();
        float y = rect.centerY() - (text.ascent() + text.descent()) / 2;
        // A key with a second legend shows it small in the corner: the shifted character on the main layout.
        if (key.shiftLabel != null && !shift && key.shiftLabel.length() <= 2) {
            float small = Math.min(size * 0.6f, baseSize * 0.6f);
            text.setTextSize(small);
            text.setColor(applyLabelOpacity(color == this.label ? labelSecondary : color));
            canvas.drawText(key.shiftLabel, rect.left + rect.width() * 0.26f, rect.top + rect.height() * 0.34f, text);
            text.setTextSize(size);
            text.setColor(effectiveColor);
            y = rect.centerY() + size * 0.5f;
        }
        canvas.drawText(label, x, y, text);
    }

    /** Only a screen reader's exploring finger arrives here; typing goes through {@link #onTouchEvent}. */
    @Override
    protected boolean dispatchHoverEvent(MotionEvent event) {
        return keyNodes.dispatchHoverEvent(event) || super.dispatchHoverEvent(event);
    }

    /** The keys as a screen reader sees them, numbered row by row. */
    private final class KeyNodes extends ExploreByTouchHelper {
        KeyNodes() {
            super(PcKeyboardView.this);
        }

        @Override
        protected int getVirtualViewAt(float x, float y) {
            PcKey at = keyAt(x, y);
            int id = 0;
            for (List<PcKey> row : controller.layout().rows()) {
                for (PcKey key : row) {
                    if (key == at) return id;
                    id++;
                }
            }
            return INVALID_ID;
        }

        @Override
        protected void getVisibleVirtualViews(List<Integer> ids) {
            int id = 0;
            for (List<PcKey> row : controller.layout().rows()) {
                for (int i = 0; i < row.size(); i++) ids.add(id++);
            }
        }

        @Override
        @SuppressWarnings("deprecation") // ExploreByTouchHelper asks for the bounds in the parent.
        protected void onPopulateNodeForVirtualView(int id, @NonNull AccessibilityNodeInfoCompat node) {
            PcKeyboardLayout layout = controller.layout();
            unitX = getWidth() / layout.widthUnits();
            unitY = getHeight() / (float) layout.rowCount();
            int row = 0, index = id;
            while (row < layout.rowCount() - 1 && index >= layout.rows().get(row).size()) {
                index -= layout.rows().get(row++).size();
            }
            List<PcKey> keys = layout.rows().get(row);
            PcKey key = keys.get(Math.max(0, Math.min(index, keys.size() - 1)));
            RectF at = new RectF();
            bounds(key, row, at);
            Rect out = new Rect();
            at.roundOut(out);
            if (out.isEmpty()) out.set(0, 0, 1, 1); // Not laid out yet; the helper refuses empty bounds.
            node.setBoundsInParent(out);
            StickyModifiers modifiers = controller.engine().modifiers();
            node.setContentDescription(key.labelFor(modifiers.isActive(PcModifier.SHIFT),
                    modifiers.isActive(PcModifier.ALTGR)));
            node.setClassName(android.widget.Button.class.getName());
            if (key.modifier != null) {
                node.setCheckable(true);
                node.setChecked(modifiers.isActive(key.modifier));
            }
            node.addAction(AccessibilityNodeInfoCompat.ACTION_CLICK);
        }

        @Override
        protected boolean onPerformActionForVirtualView(int id, int action, Bundle arguments) {
            if (id < 0 || action != AccessibilityNodeInfoCompat.ACTION_CLICK) return false;
            int index = id;
            for (List<PcKey> row : controller.layout().rows()) {
                if (index < row.size()) {
                    // A press and its release, under an owner no finger has.
                    controller.touchDown(row.get(index), ACCESSIBILITY_POINTER, SystemClock.uptimeMillis());
                    controller.touchUp(ACCESSIBILITY_POINTER);
                    changed();
                    sendEventForVirtualView(id, AccessibilityEvent.TYPE_VIEW_CLICKED);
                    return true;
                }
                index -= row.size();
            }
            return false;
        }
    }

    private PcKey keyAt(float x, float y) {
        PcKeyboardLayout layout = controller.layout();
        // The layout may have changed since the last frame without a new size.
        unitX = getWidth() / layout.widthUnits();
        unitY = getHeight() / (float) layout.rowCount();
        int row = (int) (y / unitY);
        if (row < 0 || row >= layout.rowCount()) return null;
        List<PcKey> keys = layout.rows().get(row);
        float units = x / unitX;
        PcKey nearest = null;
        float nearestDistance = Float.MAX_VALUE;
        for (int i = 0; i < keys.size(); i++) {
            PcKey key = keys.get(i);
            if (units >= key.x && units < key.x + key.width) return key;
            // The gap between two keys goes to the closer one, so a finger between them still types.
            float distance = Math.min(Math.abs(units - key.x), Math.abs(units - (key.x + key.width)));
            if (distance < nearestDistance) {
                nearestDistance = distance;
                nearest = key;
            }
        }
        return nearestDistance < 0.35f ? nearest : null;
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        int action = event.getActionMasked();
        switch (action) {
            case MotionEvent.ACTION_DOWN:
            case MotionEvent.ACTION_POINTER_DOWN: {
                int index = event.getActionIndex();
                PcKey key = keyAt(event.getX(index), event.getY(index));
                if (key != null) {
                    int pointerId = event.getPointerId(index);
                    controller.touchDown(key, pointerId, event.getEventTime());
                    if (haptics) Haptics.perform(this, Haptics.Kind.KEY);
                    changed();
                }
                return true;
            }
            case MotionEvent.ACTION_UP:
            case MotionEvent.ACTION_POINTER_UP: {
                int pointerId = event.getPointerId(event.getActionIndex());
                controller.touchUp(pointerId);
                changed();
                return true;
            }
            case MotionEvent.ACTION_CANCEL:
                controller.releaseTouches();
                changed();
                return true;
            default:
                return true;
        }
    }
}
