package com.limelight.ui;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.LinearGradient;
import android.graphics.Paint;
import android.graphics.RectF;
import android.graphics.Shader;
import android.util.AttributeSet;
import android.view.View;
import android.widget.LinearLayout;

import androidx.core.content.res.ResourcesCompat;
import androidx.dynamicanimation.animation.FloatValueHolder;
import androidx.dynamicanimation.animation.SpringAnimation;
import androidx.dynamicanimation.animation.SpringForce;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;

/**
 * The tabs and the pill that marks the current one. The pill's edges are two springs, the leading edge stiffer than the
 * trailing one, so it stretches toward where it is going and any new target retargets from where it is. It starts each
 * screen at the tab the last screen had selected, so moving between destinations reads as one bar.
 */
public class GlassTabs extends LinearLayout {
    /** The tab the last bar marked, as an index; screens replace each other but the pill carries on. */
    private static int lastSelected = -1;
    /** The pill's share of its own opacity while another tab holds focus. */
    static final float PILL_BEHIND_FOCUS = 0.35f;

    private final Paint trackRim = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint pill = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint pillSheen = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint pillRim = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final boolean highContrast;
    private final boolean day;
    private final int pillAlpha;
    private final int pillRimAlpha;
    private final float inset;
    private final RectF rect = new RectF();
    private float left = -1f;
    private float right;
    private SpringAnimation leftSpring;
    private SpringAnimation rightSpring;
    private View target;
    private FocusRing ring;

    public GlassTabs(Context context) {
        this(context, null);
    }

    public GlassTabs(Context context, AttributeSet attrs) {
        super(context, attrs);
        setWillNotDraw(false);
        AppTheme.Look look = AppTheme.look(context);
        highContrast = look == AppTheme.Look.HIGH_CONTRAST;
        day = look == AppTheme.Look.DAY;
        inset = context.getResources().getDimension(R.dimen.glass_tab_inset);
        trackRim.setStyle(Paint.Style.STROKE);
        trackRim.setStrokeWidth(Math.max(1f, context.getResources().getDisplayMetrics().density));
        trackRim.setColor(MaterialColors.getColor(context, R.attr.glassControlRim, 0));
        // Luminous frosted inner active capsule in Night/OLED (matching translucent liquid-glass dock), while keeping
        // High Contrast and Day tokens intact. Active tab icon/label retain Rubylight Ruby accent.
        pill.setColor(highContrast || day ? MaterialColors.getColor(context, R.attr.glassSelectedFill, 0) : 0x29FFFFFF);
        pillRim.setStyle(Paint.Style.STROKE);
        pillRim.setStrokeWidth(Math.max(1f, context.getResources().getDisplayMetrics().density));
        pillRim.setColor(highContrast || day ? MaterialColors.getColor(context, R.attr.glassSelectedRim, 0) : 0x4CFFFFFF);
        pillAlpha = pill.getAlpha();
        pillRimAlpha = pillRim.getAlpha();
    }

    @Override
    protected void onSizeChanged(int w, int h, int oldw, int oldh) {
        super.onSizeChanged(w, h, oldw, oldh);
        if (w <= 0 || h <= 0) return;
        if (!highContrast) {
            int topRim = day ? ResourcesCompat.getColor(getResources(), R.color.nj_day_glass_chrome_live_rim_top, null) : 0x4AFFFFFF;
            int midRim = day ? ResourcesCompat.getColor(getResources(), R.color.nj_day_glass_chrome_live_rim_mid, null) : 0x1AFFFFFF;
            int botRim = day ? ResourcesCompat.getColor(getResources(), R.color.nj_day_glass_chrome_live_rim_bottom, null) : 0x22FFFFFF;
            trackRim.setShader(new LinearGradient(0, 0, 0, h,
                    new int[] {topRim, midRim, botRim}, new float[] {0f, 0.42f, 1f}, Shader.TileMode.CLAMP));
            float top = inset;
            float pillHeight = Math.max(1f, h - inset * 2f);
            // Frosted upper catchlight fades cleanly above the vertical midline so pill contrast & focus dimming stay exact.
            pillSheen.setShader(new LinearGradient(0, top, 0, top + pillHeight * 0.36f,
                    new int[] {day ? 0x44FFFFFF : 0x38FFFFFF, 0x00FFFFFF}, new float[] {0f, 1f}, Shader.TileMode.CLAMP));
            if (!day) {
                pillRim.setShader(new LinearGradient(0, top, 0, top + pillHeight,
                        new int[] {0x52FFFFFF, 0x18FFFFFF, 0x24FFFFFF}, new float[] {0f, 0.45f, 1f}, Shader.TileMode.CLAMP));
            }
        } else {
            trackRim.setShader(null);
            pillSheen.setShader(null);
            pillRim.setShader(null);
        }
    }

    /** For tests: forgets the last bar. */
    static void clearLast() {
        lastSelected = -1;
    }

    /** Springs the pill to the tab at once, ahead of the screen change the tap starts. */
    public void pillTo(View tab) {
        target = tab;
        moveTo(tab, true);
    }

    @Override
    protected void onLayout(boolean changed, int l, int t, int r, int b) {
        super.onLayout(changed, l, t, r, b);
        View selected = target != null ? target : selectedTab();
        if (selected == null) return;
        if (left < 0f) {
            View from = lastSelected >= 0 && lastSelected < getChildCount() ? getChildAt(lastSelected) : selected;
            if (from.getVisibility() != VISIBLE || from.getWidth() == 0) from = selected;
            left = from.getLeft() + inset;
            right = from.getRight() - inset;
            lastSelected = indexOfChild(selected);
            if (from != selected) moveTo(selected, true);
            return;
        }
        moveTo(selected, false);
    }

    private View selectedTab() {
        for (int i = 0; i < getChildCount(); i++) {
            View child = getChildAt(i);
            if (child.isSelected() && child.getVisibility() == VISIBLE) return child;
        }
        return null;
    }

    private void moveTo(View tab, boolean animate) {
        float toLeft = tab.getLeft() + inset;
        float toRight = tab.getRight() - inset;
        lastSelected = indexOfChild(tab);
        if (!animate || Motion.reduced(getContext())) {
            if (leftSpring != null) leftSpring.cancel();
            if (rightSpring != null) rightSpring.cancel();
            left = toLeft;
            right = toRight;
            invalidate();
            return;
        }
        boolean forward = toLeft > left;
        spring(true, toLeft, !forward);
        spring(false, toRight, forward);
    }

    private void spring(boolean leftEdge, float to, boolean leading) {
        SpringAnimation spring = leftEdge ? leftSpring : rightSpring;
        if (spring == null) {
            spring = new SpringAnimation(new FloatValueHolder(leftEdge ? left : right));
            spring.setSpring(new SpringForce(to));
            spring.addUpdateListener((animation, value, velocity) -> {
                if (animation == leftSpring) left = value;
                else right = value;
                invalidate();
            });
            if (leftEdge) leftSpring = spring;
            else rightSpring = spring;
        }
        SpringForce base = Springs.force(this, Springs.Kind.TAB_PILL);
        spring.getSpring().setDampingRatio(base.getDampingRatio())
                .setStiffness(leading ? base.getStiffness() * 1.6f : base.getStiffness());
        spring.animateToFinalPosition(to);
    }

    /**
     * Whether the pill steps back: another tab than the current one holds focus. A full pill there next to the ring
     * read as two chosen tabs on a TV (nightjar#7), so only the ring stays strong and the pill stays as a trace of
     * where the screen is.
     */
    boolean pillBehindFocus() {
        View focused = getFocusedChild();
        View current = target != null ? target : selectedTab();
        return focused != null && current != null && focused != current;
    }

    @Override
    protected void dispatchDraw(Canvas canvas) {
        if (getWidth() > 0 && getHeight() > 0 && getChildCount() > 0) {
            float tr = getHeight() / 2f;
            float th = trackRim.getStrokeWidth() / 2f;
            rect.set(th, th, getWidth() - th, getHeight() - th);
            canvas.drawRoundRect(rect, tr - th, tr - th, trackRim);
        }
        if (left >= 0f && getChildCount() > 0) {
            float top = inset;
            float bottom = getHeight() - inset;
            float r = (bottom - top) / 2f;
            float share = pillBehindFocus() ? PILL_BEHIND_FOCUS : 1f;
            pill.setAlpha(Math.round(pillAlpha * share));
            pillRim.setAlpha(Math.round(pillRimAlpha * share));
            rect.set(left, top, right, bottom);
            canvas.drawRoundRect(rect, r, r, pill);
            if (!highContrast && pillSheen.getShader() != null) {
                pillSheen.setAlpha(Math.round(255 * share));
                canvas.drawRoundRect(rect, r, r, pillSheen);
            }
            float half = pillRim.getStrokeWidth() / 2f;
            rect.inset(half, half);
            canvas.drawRoundRect(rect, r - half, r - half, pillRim);
        }
        super.dispatchDraw(canvas);
        View focused = getFocusedChild();
        if (focused != null) {
            if (ring == null) ring = new FocusRing(this, false);
            float top = inset;
            float bottom = getHeight() - inset;
            ring.drawRing(canvas, focused.getLeft() + inset, top, focused.getRight() - inset, bottom, (bottom - top) / 2f);
        }
    }

    private final android.view.ViewTreeObserver.OnGlobalFocusChangeListener focusLeaves = (from, to) -> {
        if ((from != null && from.getParent() == this) || (to != null && to.getParent() == this)) invalidate();
    };

    @Override
    protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        getViewTreeObserver().addOnGlobalFocusChangeListener(focusLeaves);
    }

    @Override
    protected void onDetachedFromWindow() {
        getViewTreeObserver().removeOnGlobalFocusChangeListener(focusLeaves);
        super.onDetachedFromWindow();
    }

    @Override
    public void requestChildFocus(View child, View focused) {
        super.requestChildFocus(child, focused);
        invalidate();
    }

    @Override
    public void clearChildFocus(View child) {
        super.clearChildFocus(child);
        invalidate();
    }
}
