package com.limelight.ui;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.RectF;
import android.util.AttributeSet;
import android.view.View;
import android.widget.LinearLayout;

import androidx.dynamicanimation.animation.FloatValueHolder;
import androidx.dynamicanimation.animation.SpringAnimation;
import androidx.dynamicanimation.animation.SpringForce;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;

import java.util.ArrayList;

/**
 * The destinations and the neutral pill that marks the current one: behind the whole item on a wide window, behind the icon on a
 * phone. The pill's edges are two springs, the leading edge stiffer than the trailing one, so it stretches toward where it is going
 * and any new target retargets from where it is. It starts each screen at the item the last screen had selected, so moving between
 * destinations reads as one bar.
 */
public class GlassTabs extends LinearLayout {
    /** The tab the last bar marked, as an index; screens replace each other but the pill carries on. */
    private static int lastSelected = -1;
    /** The pill's share of its own opacity while another tab holds focus. */
    static final float PILL_BEHIND_FOCUS = 0.35f;

    private final Paint pill = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint outline = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final int pillAlpha;
    private final float radius;
    private final float density;
    /** On artwork the current one has a line under its word instead of the pill. */
    private final boolean bare;
    private final RectF rect = new RectF();
    private float left = -1f;
    private float right;
    private SpringAnimation leftSpring;
    private SpringAnimation rightSpring;
    private FocusRing ring;

    public GlassTabs(Context context) {
        this(context, null);
    }

    public GlassTabs(Context context, AttributeSet attrs) {
        super(context, attrs);
        setWillNotDraw(false);
        setClipChildren(false);
        setClipToPadding(false);
        setBaselineAligned(false);
        density = context.getResources().getDisplayMetrics().density;
        PluginContext look = PluginContext.of(context);
        bare = look != null && look.artPage;
        radius = context.getResources().getDimension(R.dimen.nj_radius_control);
        pill.setColor(MaterialColors.getColor(context, R.attr.glassSelectedFill, 0));
        pillAlpha = pill.getAlpha();
        // High contrast marks the current one with an outline in the label's ink: its fill is the page's black.
        outline.setStyle(Paint.Style.STROKE);
        outline.setStrokeWidth(context.getResources().getDimension(R.dimen.nj_glass_chrome_solid_rim_width));
        outline.setColor(MaterialColors.getColor(context, R.attr.glassSelectedRim, 0));
    }

    /** How far inside its item a destination's icon starts: a bar without the mark lines that up with the page. */
    int wordInset() {
        return getChildCount() == 0 ? 0 : getChildAt(0).getPaddingStart();
    }

    /** For tests: forgets the last bar. */
    static void clearLast() {
        lastSelected = -1;
    }

    @Override
    protected void onLayout(boolean changed, int l, int t, int r, int b) {
        super.onLayout(changed, l, t, r, b);
        View selected = selectedTab();
        if (selected == null) return;
        if (left < 0f) {
            View from = lastSelected >= 0 && lastSelected < getChildCount() ? getChildAt(lastSelected) : selected;
            if (from.getVisibility() != VISIBLE || from.getWidth() == 0) from = selected;
            left = pillLeft(from);
            right = pillRight(from);
            lastSelected = indexOfChild(selected);
            if (from != selected) moveTo(selected, true);
            return;
        }
        if (!gliding()) moveTo(selected, false);
    }

    private boolean gliding() {
        return leftSpring != null && leftSpring.isRunning() || rightSpring != null && rightSpring.isRunning();
    }

    /** Another item was selected on the same page: the pill goes there. */
    void followSelection() {
        View selected = selectedTab();
        if (selected != null && left >= 0f && selected.getWidth() > 0) moveTo(selected, isLaidOut());
        else invalidate();
    }

    private View selectedTab() {
        for (int i = 0; i < getChildCount(); i++) {
            View child = getChildAt(i);
            if (child.isSelected() && child.getVisibility() == VISIBLE) return child;
        }
        return null;
    }

    /**
     * Down from a phone's page comes to the current destination: the focus search alone takes the nearest tab, which can be another
     * one. {@link ShellFocus#upToCurrentTab} does the same for a bar over the page.
     */
    @Override
    public void addFocusables(ArrayList<View> views, int direction, int focusableMode) {
        View current = direction == FOCUS_DOWN && !hasFocus() ? selectedTab() : null;
        if (current != null && current.isFocusable()) current.addFocusables(views, direction, focusableMode);
        else super.addFocusables(views, direction, focusableMode);
    }

    private static boolean stacked(View tab) {
        return tab instanceof ShellItem && ((ShellItem) tab).stacked();
    }

    private float pillLeft(View tab) {
        return stacked(tab) ? (tab.getLeft() + tab.getRight()) / 2f - ShellItem.PILL_WIDTH_DP / 2f * density : tab.getLeft();
    }

    private float pillRight(View tab) {
        return stacked(tab) ? (tab.getLeft() + tab.getRight()) / 2f + ShellItem.PILL_WIDTH_DP / 2f * density : tab.getRight();
    }

    private void moveTo(View tab, boolean animate) {
        float toLeft = pillLeft(tab);
        float toRight = pillRight(tab);
        lastSelected = indexOfChild(tab);
        if (!animate || !Motion.canAnimate(getContext())) {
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
        View current = selectedTab();
        return focused != null && current != null && focused != current;
    }

    @Override
    protected void dispatchDraw(Canvas canvas) {
        View current = selectedTab();
        if (left >= 0f && current != null && !bare) {
            float top = current.getTop(), bottom = current.getBottom();
            if (stacked(current)) {
                float middle = top + ((ShellItem) current).iconMiddle();
                top = middle - ShellItem.PILL_HEIGHT_DP / 2f * density;
                bottom = top + ShellItem.PILL_HEIGHT_DP * density;
            }
            pill.setAlpha(Math.round(pillAlpha * (pillBehindFocus() ? PILL_BEHIND_FOCUS : 1f)));
            rect.set(left, top, right, bottom);
            canvas.drawRoundRect(rect, radius, radius, pill);
            if (outline.getColor() != 0) {
                float half = outline.getStrokeWidth() / 2f;
                rect.inset(half, half);
                canvas.drawRoundRect(rect, radius - half, radius - half, outline);
            }
        }
        super.dispatchDraw(canvas);
        if (bare && current instanceof ShellItem && !stacked(current)) {
            int saved = canvas.save();
            canvas.translate(current.getLeft(), current.getTop());
            ChosenLine.draw(canvas, (ShellItem) current);
            canvas.restoreToCount(saved);
        }
        View focused = getFocusedChild();
        if (focused == null) return;
        if (ring == null) ring = new FocusRing(getContext());
        // A phone's items fill the bar from edge to edge: there the ring stands inside its item, elsewhere around it.
        float in = stacked(focused) ? ring.outset() + density : 0f;
        ring.drawRing(canvas, focused.getLeft() + in, focused.getTop() + in, focused.getRight() - in, focused.getBottom() - in,
                radius);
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
