package com.limelight.ui;

import android.content.Context;
import android.content.res.ColorStateList;
import android.content.res.Resources;
import android.content.res.TypedArray;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.LinearGradient;
import android.graphics.Paint;
import android.graphics.RectF;
import android.graphics.Shader;
import android.graphics.drawable.GradientDrawable;
import android.util.AttributeSet;

import androidx.core.content.res.ResourcesCompat;
import androidx.core.graphics.ColorUtils;

import com.google.android.material.button.MaterialButton;
import com.google.android.material.color.MaterialColors;
import com.limelight.R;

/**
 * A capsule button of the glass screens: solid moon for Play (the one thing that is never glass), or the control tint.
 * Focus rings it with the same ring as a cover, ink on the moon; the ring and the glow lie outside its bounds.
 * Disabled state swaps to a crisp muted surface and specular rim instead of raw view-alpha dimming.
 */
public class GlassButton extends MaterialButton {
    private final boolean moon;
    private final boolean link;
    private final boolean highContrast;
    private final boolean day;
    private final FocusRing focusRing;
    private final Paint glow = new Paint(Paint.FILTER_BITMAP_FLAG);
    private final Paint specularRim = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint topSheen = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final RectF bevelRect = new RectF();
    private final float glowBlur;
    private final float focusScale;
    private final float pressScale;
    private final Runnable invalidator = this::invalidate;
    private final GradientDrawable shape = new GradientDrawable();
    private final boolean constructed;

    private boolean overArt;
    private boolean danger;
    private int enabledTextColor;

    /** A button that cannot be pressed uses a muted surface + crisp specular rim instead of alpha-washing the capsule. */
    @Override
    public void setEnabled(boolean enabled) {
        super.setEnabled(enabled);
        setAlpha(1f);
        if (constructed) applyLook();
    }

    public GlassButton(Context context, AttributeSet attrs) {
        super(context, attrs);
        TypedArray a = context.obtainStyledAttributes(attrs, R.styleable.GlassButton);
        moon = a.getBoolean(R.styleable.GlassButton_glassMoon, false);
        link = a.getBoolean(R.styleable.GlassButton_glassLink, false);
        a.recycle();
        Resources res = context.getResources();
        AppTheme.Look look = AppTheme.look(context);
        highContrast = look == AppTheme.Look.HIGH_CONTRAST;
        day = look == AppTheme.Look.DAY;
        shape.setCornerRadius(res.getDimension(R.dimen.nj_radius_capsule));
        enabledTextColor = moon
                ? ResourcesCompat.getColor(res, highContrast ? R.color.nj_hc_color_on_moon : R.color.nj_color_on_moon, null)
                : getCurrentTextColor();
        setBackgroundTintList(null);
        setBackground(shape);
        glow.setColor(ResourcesCompat.getColor(res, day ? R.color.nj_day_play_glow : R.color.nj_play_glow, null));
        glowBlur = moon && !highContrast ? res.getDimension(R.dimen.glass_play_glow) : 0f;
        specularRim.setStyle(Paint.Style.STROKE);
        specularRim.setStrokeWidth(Math.max(1f, res.getDisplayMetrics().density));
        boolean reduced = Motion.reduced(context);
        focusScale = reduced ? 1f : ResourcesCompat.getFloat(res, R.dimen.nj_focus_scale_control);
        pressScale = reduced ? 1f : 0.97f;
        focusRing = new FocusRing(this, moon);
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O) setDefaultFocusHighlightEnabled(false);
        constructed = true;
        applyLook();
    }

    private void applyLook() {
        Resources res = getResources();
        int strokePx = Math.max(1, Math.round(res.getDisplayMetrics().density * (highContrast ? 1.5f : 0.85f)));
        if (!isEnabled()) {
            if (link) {
                shape.setColor(Color.TRANSPARENT);
                shape.setStroke(0, Color.TRANSPARENT);
            } else {
                int mutedFill = highContrast ? 0xFF141414 : day ? 0x160F172A : 0xB8141720;
                int mutedRim = highContrast ? ResourcesCompat.getColor(res, R.color.nj_hc_color_rim, null)
                        : day ? 0x260F172A : 0x22FFFFFF;
                shape.setColor(mutedFill);
                shape.setStroke(strokePx, mutedRim);
            }
            int mutedText = highContrast ? 0xB0FFFFFF
                    : ColorUtils.setAlphaComponent(day ? 0xFF111318 : 0xFFF5F7FA, 118);
            setTextColor(mutedText);
            setIconTint(ColorStateList.valueOf(mutedText));
            invalidate();
            return;
        }
        if (danger) {
            int fill = highContrast ? 0xFF2B0D10 : ResourcesCompat.getColor(res,
                    day ? R.color.nj_day_color_danger_soft_fill : R.color.nj_color_danger_soft_fill, null);
            int border = highContrast ? ResourcesCompat.getColor(res, R.color.nj_hc_color_error, null)
                    : ResourcesCompat.getColor(res,
                    day ? R.color.nj_day_color_danger_border : R.color.nj_color_danger_border, null);
            int text = highContrast ? ResourcesCompat.getColor(res, R.color.nj_hc_color_error, null)
                    : ResourcesCompat.getColor(res,
                    day ? R.color.nj_day_color_danger_text : R.color.nj_color_danger_text, null);
            shape.setColor(fill);
            shape.setStroke(Math.max(1, Math.round(res.getDisplayMetrics().density * (highContrast ? 2f : 1.5f))), border);
            setTextColor(text);
            setIconTint(ColorStateList.valueOf(text));
        } else if (moon) {
            if (highContrast) {
                shape.setColor(ResourcesCompat.getColor(res, R.color.nj_hc_color_moon, null));
                shape.setStroke(0, Color.TRANSPARENT);
            } else {
                shape.setOrientation(GradientDrawable.Orientation.TOP_BOTTOM);
                shape.setColors(new int[] {ResourcesCompat.getColor(res, R.color.nj_play_fill_top, null),
                        ResourcesCompat.getColor(res, R.color.nj_play_fill_bottom, null)});
                shape.setStroke(0, Color.TRANSPARENT);
            }
            setTextColor(enabledTextColor);
            setIconTint(ColorStateList.valueOf(enabledTextColor));
        } else if (link) {
            shape.setColor(Color.TRANSPARENT);
            shape.setStroke(0, Color.TRANSPARENT);
            setTextColor(enabledTextColor);
            setIconTint(ColorStateList.valueOf(enabledTextColor));
        } else {
            if (highContrast) {
                shape.setColor(MaterialColors.getColor(getContext(), overArt ? R.attr.glassControlOverArt : R.attr.glassControlFill, 0));
                shape.setStroke(strokePx, MaterialColors.getColor(getContext(),
                        com.google.android.material.R.attr.colorOnSurface, 0));
            } else if (day) {
                shape.setColor(overArt ? 0xECFFFFFF : 0xE2EEF2F8);
                shape.setStroke(strokePx, MaterialColors.getColor(getContext(), R.attr.glassControlRim, 0));
            } else {
                // Sculpted translucent liquid-glass control pill: dense base fill paired with specular top sheen & bevel rim.
                shape.setColor(overArt ? 0xDC222738 : 0xCC1E2333);
                shape.setStroke(0, Color.TRANSPARENT);
            }
            setTextColor(enabledTextColor);
            setIconTint(ColorStateList.valueOf(enabledTextColor));
        }
        rebuildSpecular(getWidth(), getHeight());
        invalidate();
    }

    /** This control floats over covers with nothing to frost it: the denser fill keeps its words readable on bright art. */
    public void setOverArt() {
        overArt = true;
        applyLook();
    }

    /** Visually isolated outlined soft-danger treatment for destructive actions such as Quit game. */
    public void setDanger() {
        danger = true;
        applyLook();
    }

    @Override
    protected void onSizeChanged(int w, int h, int oldw, int oldh) {
        super.onSizeChanged(w, h, oldw, oldh);
        rebuildSpecular(w, h);
    }

    private void rebuildSpecular(int w, int h) {
        if (w <= 0 || h <= 0 || highContrast || link) {
            specularRim.setShader(null);
            topSheen.setShader(null);
            return;
        }
        Resources res = getResources();
        if (moon && isEnabled()) {
            int rimTop = ResourcesCompat.getColor(res, R.color.nj_play_rim_top, null);
            int rimBottom = ResourcesCompat.getColor(res, day ? R.color.nj_day_play_rim_bottom : R.color.nj_play_rim_bottom, null);
            specularRim.setShader(new LinearGradient(0, 0, 0, h,
                    new int[] {rimTop, 0x10FFFFFF, rimBottom}, new float[] {0f, 0.5f, 1f}, Shader.TileMode.CLAMP));
            topSheen.setShader(new LinearGradient(0, 0, 0, h * 0.45f,
                    new int[] {0x2BFFFFFF, 0x00FFFFFF}, new float[] {0f, 1f}, Shader.TileMode.CLAMP));
        } else if (!danger && isEnabled()) {
            int top = day ? 0xCCFFFFFF : 0x4AFFFFFF;
            int mid = day ? 0x1C0F172A : 0x16FFFFFF;
            int bottom = day ? 0x260F172A : 0x20FFFFFF;
            specularRim.setShader(new LinearGradient(0, 0, 0, h,
                    new int[] {top, mid, bottom}, new float[] {0f, 0.42f, 1f}, Shader.TileMode.CLAMP));
            topSheen.setShader(new LinearGradient(0, 0, 0, h * 0.38f,
                    new int[] {day ? 0x33FFFFFF : 0x24FFFFFF, 0x00FFFFFF}, new float[] {0f, 1f}, Shader.TileMode.CLAMP));
        } else {
            specularRim.setShader(null);
            topSheen.setShader(null);
        }
    }

    @Override
    protected void onFocusChanged(boolean gainFocus, int direction, android.graphics.Rect previously) {
        super.onFocusChanged(gainFocus, direction, previously);
        retarget();
    }

    @Override
    public void setPressed(boolean pressed) {
        boolean changed = pressed != isPressed();
        super.setPressed(pressed);
        if (changed) retarget();
    }

    private void retarget() {
        Springs.scale(this, isPressed() ? pressScale : isFocused() ? focusScale : 1f,
                isPressed() ? Springs.Kind.PRESS : Springs.Kind.FOCUS);
    }

    @Override
    public void draw(Canvas canvas) {
        float w = getWidth();
        float h = getHeight();
        float r = h / 2f;
        if (glowBlur > 0f && isEnabled()) {
            GlassShadow shadow = GlassShadow.get(r, glowBlur, invalidator);
            if (shadow != null) shadow.draw(canvas, 0, 0, w, h, glow);
        }
        if (isFocused()) focusRing.drawHalo(canvas, 0, 0, w, h, r);
        super.draw(canvas);
        if (isEnabled() && !highContrast && !link && w > 0f && h > 0f) {
            if (topSheen.getShader() != null) {
                bevelRect.set(0f, 0f, w, h);
                canvas.drawRoundRect(bevelRect, r, r, topSheen);
            }
            if (specularRim.getShader() != null) {
                float half = specularRim.getStrokeWidth() / 2f;
                bevelRect.set(half, half, w - half, h - half);
                canvas.drawRoundRect(bevelRect, Math.max(0f, r - half), Math.max(0f, r - half), specularRim);
            }
        }
        if (isFocused()) focusRing.drawRing(canvas, 0, 0, w, h, r);
    }
}
