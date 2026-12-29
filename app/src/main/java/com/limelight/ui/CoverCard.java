package com.limelight.ui;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Outline;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.RectF;
import android.util.AttributeSet;
import android.view.View;
import android.view.ViewOutlineProvider;
import android.widget.LinearLayout;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;

/**
 * A cover on the canvas: its art with one hairline rim, whatever stands under it, and the focus ring around the art alone. Nothing
 * zooms or dims; a pointer lifts the art one step, as it does a control's fill, and a press pushes it in. The art's slot keeps its
 * size whatever is loading, so nothing jumps.
 */
public class CoverCard extends LinearLayout {
    private View frame;
    private final Motion.Feedback feedback = new Motion.Feedback();
    private final float radius;
    private final Paint rim = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint lift = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final float pressScale;
    private final FocusRing focusRing;
    private final RectF rect = new RectF();
    private final Path softClip = new Path();

    public CoverCard(Context context) {
        this(context, null);
    }

    public CoverCard(Context context, AttributeSet attrs) {
        super(context, attrs);
        android.content.res.Resources res = context.getResources();
        setOrientation(VERTICAL);
        setWillNotDraw(false);
        setClipChildren(false);
        setClipToPadding(false);
        radius = res.getDimension(R.dimen.glass_cover_radius);
        rim.setStyle(Paint.Style.STROKE);
        rim.setColor(MaterialColors.getColor(context, R.attr.glassSeparator, 0));
        rim.setStrokeWidth(AppTheme.isHighContrast(context) ? res.getDimension(R.dimen.nj_glass_chrome_solid_rim_width)
                : Math.max(1f, res.getDisplayMetrics().density));
        lift.setColor(MaterialColors.getColor(context, R.attr.glassHover, 0));
        pressScale = Motion.pressScale(context);
        focusRing = new FocusRing(context);
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O) setDefaultFocusHighlightEnabled(false);
    }

    @Override
    protected void onFinishInflate() {
        super.onFinishInflate();
        frame = findViewById(R.id.console_cover_frame);
        if (frame == null) return;
        frame.setOutlineProvider(new ViewOutlineProvider() {
            @Override public void getOutline(View view, Outline outline) {
                outline.setRoundRect(0, 0, view.getWidth(), view.getHeight(), radius);
            }
        });
        frame.setClipToOutline(true);
    }

    @Override
    protected void onDetachedFromWindow() {
        super.onDetachedFromWindow();
        reset();
    }

    @Override
    public boolean hasOverlappingRendering() {
        return false;
    }

    @Override
    protected void onFocusChanged(boolean gainFocus, int direction, android.graphics.Rect previously) {
        super.onFocusChanged(gainFocus, direction, previously);
        invalidate();
    }

    /** Whether this card shows focus now. A card in a grid shows the grid's selection instead (GridCover). */
    protected boolean showsFocus() {
        return isFocused();
    }

    @Override
    public void setPressed(boolean pressed) {
        boolean changed = pressed != isPressed();
        super.setPressed(pressed);
        if (changed) feedback.move(this, pressed ? pressScale : 1f, 1f, false, false);
    }

    @Override
    public void setHovered(boolean hovered) {
        boolean changed = hovered != isHovered();
        super.setHovered(hovered);
        if (changed) invalidate();
    }

    void finishFeedback() {
        feedback.finish();
    }

    /** A card coming back from the recycled pool starts at rest. */
    public void reset() {
        feedback.cancel();
        setScaleX(1f);
        setScaleY(1f);
        setTranslationZ(0f);
    }

    /**
     * A software canvas, which draws a picture of this view (a screenshot, a drag shadow), knows no outline clip: there the
     * art is clipped to the same round rectangle by hand, so no square corner shows behind the rim.
     */
    @Override
    protected boolean drawChild(Canvas canvas, View child, long drawingTime) {
        if (child != frame || canvas.isHardwareAccelerated()) return super.drawChild(canvas, child, drawingTime);
        int saved = canvas.save();
        softClip.rewind();
        rect.set(child.getLeft(), child.getTop(), child.getRight(), child.getBottom());
        softClip.addRoundRect(rect, radius, radius, Path.Direction.CW);
        canvas.clipPath(softClip);
        boolean more = super.drawChild(canvas, child, drawingTime);
        canvas.restoreToCount(saved);
        return more;
    }

    @Override
    protected void dispatchDraw(Canvas canvas) {
        super.dispatchDraw(canvas);
        if (frame == null || frame.getVisibility() == GONE) return;
        float l = frame.getLeft();
        float t = frame.getTop();
        float r = frame.getRight();
        float b = frame.getBottom();
        if (isHovered()) {
            rect.set(l, t, r, b);
            canvas.drawRoundRect(rect, radius, radius, lift);
        }
        float half = rim.getStrokeWidth() / 2f;
        rect.set(l + half, t + half, r - half, b - half);
        canvas.drawRoundRect(rect, radius - half, radius - half, rim);
        if (showsFocus()) focusRing.drawRing(canvas, l, t, r, b, radius);
    }
}
