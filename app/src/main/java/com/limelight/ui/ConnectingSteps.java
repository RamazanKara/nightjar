package com.limelight.ui;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.util.AttributeSet;
import android.view.View;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;

/**
 * How far a start has come: six short bars, one for each stage the protocol names, ruby up to the one under way. The words above say
 * the same, so TalkBack passes it by. Nothing on it moves; it draws again when a stage does.
 */
public final class ConnectingSteps extends View {
    static final int STEPS = 6;

    private final Paint done = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint rest = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final float gap, radius;
    private final int high;
    private int step;
    private int download = -1;

    public ConnectingSteps(Context context, AttributeSet attrs) {
        super(context, attrs);
        android.content.res.Resources res = getResources();
        gap = res.getDimension(R.dimen.connecting_step_gap);
        high = res.getDimensionPixelSize(R.dimen.connecting_step_height);
        radius = high / 2f;
        done.setColor(MaterialColors.getColor(context, R.attr.nightjarFilledCtaFill, 0));
        boolean contrast = AppTheme.isHighContrast(context);
        rest.setColor(MaterialColors.getColor(context, contrast ? R.attr.glassControlRim : R.attr.glassTrack, 0));
        if (contrast) {
            rest.setStyle(Paint.Style.STROKE);
            rest.setStrokeWidth(Math.max(1f, res.getDisplayMetrics().density));
        }
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
    }

    /** The stage under way, from 1 to {@link #STEPS}; 0 before the first. */
    void setStep(int step) {
        int next = Math.max(0, Math.min(STEPS, step));
        if (this.step == next) return;
        this.step = next;
        invalidate();
    }

    /** A single continuous bar replaces the six connection steps for a known download size. */
    void setDownload(int perMille) {
        if (download == perMille) return;
        download = Math.min(1000, perMille);
        invalidate();
    }

    int step() {
        return step;
    }

    @Override
    protected void onMeasure(int widthMeasureSpec, int heightMeasureSpec) {
        setMeasuredDimension(getDefaultSize(getSuggestedMinimumWidth(), widthMeasureSpec), high);
    }

    @Override
    protected void onDraw(Canvas canvas) {
        if (download >= 0) {
            float in = rest.getStyle() == Paint.Style.FILL ? 0f : rest.getStrokeWidth() / 2f;
            canvas.drawRoundRect(in, in, getWidth() - in, getHeight() - in, radius, radius, rest);
            float fill = getWidth() * (download / 1000f);
            float left = getLayoutDirection() == LAYOUT_DIRECTION_RTL ? getWidth() - fill : 0f;
            canvas.drawRoundRect(left, 0, left + fill, getHeight(), radius, radius, done);
            return;
        }
        float wide = (getWidth() - gap * (STEPS - 1)) / STEPS;
        if (wide <= 0f) return;
        boolean rtl = getLayoutDirection() == LAYOUT_DIRECTION_RTL;
        for (int i = 0; i < STEPS; i++) {
            float left = (rtl ? STEPS - 1 - i : i) * (wide + gap);
            boolean on = i < step;
            float in = on || rest.getStyle() == Paint.Style.FILL ? 0f : rest.getStrokeWidth() / 2f;
            canvas.drawRoundRect(left + in, in, left + wide - in, getHeight() - in, radius - in, radius - in, on ? done : rest);
        }
    }
}
