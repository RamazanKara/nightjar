package com.limelight.ui;

import android.content.Context;
import android.content.res.ColorStateList;
import android.content.res.Resources;
import android.content.res.TypedArray;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.drawable.GradientDrawable;
import android.util.AttributeSet;

import androidx.core.graphics.ColorUtils;

import com.google.android.material.button.MaterialButton;
import com.google.android.material.color.MaterialColors;
import com.limelight.R;

/**
 * A filled button without an outline, 12 dp round. One per screen is ruby ({@code glassMoon}), Quit game and Delete are danger, and a
 * quiet one ({@code glassLink}) shows its fill only under a pointer or a finger. High contrast adds the rim. Focus is the ring outside.
 */
public class GlassButton extends MaterialButton {
    /** What stays of the ink on a button that cannot be pressed. */
    private static final int DISABLED_INK = 102;

    private final Motion.Feedback feedback = new Motion.Feedback();
    private boolean moon;
    private boolean link;
    /** The colour of the words, with the page's own colour as its ink. */
    private boolean light;
    private final FocusRing focusRing;
    private final float pressScale;
    private final int hover;
    private final int press;
    private final int rimWidth;
    private final GradientDrawable shape = new GradientDrawable();
    private final boolean constructed;

    private final int quietInk;
    private boolean danger;
    private int restInk;
    private boolean startsLine;
    private boolean chosen;
    /** The room its words have beside others, kept while it starts a line. */
    private int restStart, restEnd;

    public GlassButton(Context context, AttributeSet attrs) {
        super(context, attrs);
        TypedArray a = context.obtainStyledAttributes(attrs, R.styleable.GlassButton);
        moon = a.getBoolean(R.styleable.GlassButton_glassMoon, false);
        link = a.getBoolean(R.styleable.GlassButton_glassLink, false);
        a.recycle();
        Resources res = context.getResources();
        shape.setCornerRadius(res.getDimension(R.dimen.nj_radius_control));
        // One made in code has no style to say its ink.
        quietInk = moon || attrs == null ? MaterialColors.getColor(context, com.google.android.material.R.attr.colorOnSurface, Color.WHITE) : getCurrentTextColor();
        restInk = moon ? MaterialColors.getColor(context, R.attr.nightjarFilledCtaText, Color.WHITE) : quietInk;
        hover = MaterialColors.getColor(context, R.attr.glassHover, 0);
        press = MaterialColors.getColor(context, R.attr.glassPress, 0);
        PluginContext plugin = PluginContext.of(context);
        rimWidth = AppTheme.isHighContrast(context) ? res.getDimensionPixelSize(R.dimen.nj_glass_chrome_solid_rim_width)
                : plugin == null ? 0 : Math.round(plugin.line * res.getDisplayMetrics().density);
        setBackgroundTintList(null);
        setBackground(shape);
        setStateListAnimator(null);
        setElevation(0f);
        pressScale = Motion.pressScale(context);
        focusRing = new FocusRing(context);
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O) setDefaultFocusHighlightEnabled(false);
        constructed = true;
        applyLook();
    }

    /** Whether this is the quiet kind, whose words alone show while nothing is on it. */
    boolean isLink() {
        return link;
    }

    /**
     * A link that starts a line of its own has less room around its words. With them on the page's margin its box and ring then still end
     * inside the narrowest one, and a finger has as much as before. It is measured as it stands beside others when this is called.
     */
    void setStartsLine(boolean starts) {
        if (starts == startsLine) return;
        startsLine = starts;
        if (!starts) {
            setPaddingRelative(restStart, getPaddingTop(), restEnd, getPaddingBottom());
            return;
        }
        restStart = getPaddingStart();
        restEnd = getPaddingEnd();
        int words = getMeasuredWidth() - restStart - restEnd;
        int room = getResources().getDimensionPixelSize(R.dimen.nj_space_s);
        int touch = getResources().getDimensionPixelSize(R.dimen.touch_target);
        setPaddingRelative(room, getPaddingTop(), Math.max(room, touch - room - words), getPaddingBottom());
    }

    boolean startsLine() {
        return startsLine;
    }

    /** A button that cannot be pressed keeps its shape and fades its words, so nothing around it moves. */
    @Override
    public void setEnabled(boolean enabled) {
        super.setEnabled(enabled);
        setAlpha(1f);
        if (constructed) applyLook();
    }

    private int color(int attr) {
        return MaterialColors.getColor(getContext(), attr, 0);
    }

    private void applyLook() {
        boolean on = isEnabled();
        int fill = !on && !link ? color(R.attr.glassControlFill)
                : danger ? color(R.attr.nightjarDangerFill)
                : light ? color(com.google.android.material.R.attr.colorOnSurface) | 0xFF000000
                : moon ? color(R.attr.nightjarFilledCtaFill)
                : link ? Color.TRANSPARENT : color(R.attr.glassControlFill);
        int ink = !on ? ColorUtils.setAlphaComponent(color(com.google.android.material.R.attr.colorOnSurface), DISABLED_INK)
                : danger ? color(R.attr.nightjarDangerText) : light ? color(R.attr.glassCanvas) | 0xFF000000 : restInk;
        int lift = !on ? 0 : isPressed() ? press : isHovered() ? hover : 0;
        shape.setColor(lift == 0 ? fill : Color.alpha(fill) == 0 ? lift : ColorUtils.compositeColors(lift, fill));
        boolean rim = rimWidth > 0 && !link && !(moon && on);
        shape.setStroke(rim ? rimWidth : 0, rim ? color(danger && on ? R.attr.nightjarDangerBorder : R.attr.nightjarButtonRestStroke) : 0);
        setTextColor(ink);
        setIconTint(ColorStateList.valueOf(ink));
        invalidate();
    }

    /** Switches the button between its standard control corner radius and a full circle/pill. */
    public void setRound(boolean round) {
        shape.setCornerRadius(round ? 999f * getResources().getDisplayMetrics().density
                : getResources().getDimension(R.dimen.nj_radius_control));
        invalidate();
    }

    /** Play on a page that is artwork: as light as the name over it. */
    public void setLight() {
        light = true;
        applyLook();
    }

    /** Words or a sign alone until something is on it: on artwork a field would only cover more of it. */
    public void setBare() {
        link = true;
        applyLook();
    }

    /** The page's one ruby is the action that helps most now, which can be another button than before. */
    public void setMoon(boolean moon) {
        if (this.moon == moon) return;
        this.moon = moon;
        restInk = moon ? color(R.attr.nightjarFilledCtaText) : quietInk;
        applyLook();
    }

    /** Shows the ring without the focus: over a stream the focus stays with the game. */
    void setChosen(boolean chosen) {
        if (this.chosen == chosen) return;
        this.chosen = chosen;
        invalidate();
    }

    /** Quit game, Delete, Unpair: danger ink on the soft danger fill. */
    public void setDanger() {
        danger = true;
        applyLook();
    }

    public boolean isDanger() {
        return danger;
    }

    @Override
    protected void onFocusChanged(boolean gainFocus, int direction, android.graphics.Rect previously) {
        super.onFocusChanged(gainFocus, direction, previously);
        invalidate();
    }

    @Override
    public void setPressed(boolean pressed) {
        boolean changed = pressed != isPressed();
        super.setPressed(pressed);
        if (!changed || !constructed) return;
        applyLook();
        feedback.move(this, pressed ? pressScale : 1f, 1f, false, false);
    }

    @Override
    public void setHovered(boolean hovered) {
        boolean changed = hovered != isHovered();
        super.setHovered(hovered);
        if (changed && constructed) applyLook();
    }

    @Override
    protected void onDetachedFromWindow() {
        feedback.cancel();
        setScaleX(1f);
        setScaleY(1f);
        setTranslationZ(0f);
        super.onDetachedFromWindow();
    }

    @Override
    public void draw(Canvas canvas) {
        super.draw(canvas);
        if (isFocused() || chosen) {
            float radius = Math.min(shape.getCornerRadius(), Math.min(getWidth(), getHeight()) / 2f);
            focusRing.drawRing(canvas, 0, 0, getWidth(), getHeight(), radius);
        }
    }
}
