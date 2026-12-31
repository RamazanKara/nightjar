package com.limelight.console;

import android.content.Context;
import android.graphics.Rect;
import android.util.AttributeSet;
import android.view.View;

import com.limelight.R;

import androidx.recyclerview.widget.RecyclerView;

/**
 * A list whose rows fade out only at its top, under a heading. The platform fades the bottom too, and ends that fade at
 * the bottom padding's edge: with clipToPadding off, rows below it stood bright under a hard line.
 */
public class TopFadeRecyclerView extends RecyclerView {
    public TopFadeRecyclerView(Context context) {
        super(context);
    }

    public TopFadeRecyclerView(Context context, AttributeSet attrs) {
        super(context, attrs);
    }

    public TopFadeRecyclerView(Context context, AttributeSet attrs, int defStyle) {
        super(context, attrs, defStyle);
    }

    @Override
    protected boolean isPaddingOffsetRequired() {
        return true;
    }

    @Override
    protected int getTopPaddingOffset() {
        return -getPaddingTop();
    }

    /** No fade while the control the keys are on stands in it: its ring lost its top edge there. */
    @Override
    protected float getTopFadingEdgeStrength() {
        View focused = isInTouchMode() ? null : findFocus();
        if (focused != null && focused != this) {
            Rect at = new Rect(0, 0, focused.getWidth(), focused.getHeight());
            offsetDescendantRectToMyCoords(focused, at);
            int ring = getResources().getDimensionPixelSize(R.dimen.glass_ring_gap) + getResources().getDimensionPixelSize(R.dimen.glass_ring_width);
            // Twice the ring: a cover grows a little under the keys.
            if (at.bottom > 0 && at.top - 2 * ring < getVerticalFadingEdgeLength()) return 0f;
        }
        return super.getTopFadingEdgeStrength();
    }

    @Override
    public void requestChildFocus(View child, View focused) {
        super.requestChildFocus(child, focused);
        invalidate();
    }

    private boolean footFades;

    /** Something stands right under the list, which ends there without a padding: its rows fade out over it. */
    void setFootFades(boolean fades) {
        footFades = fades;
    }

    @Override
    protected float getBottomFadingEdgeStrength() {
        return footFades ? super.getBottomFadingEdgeStrength() : 0f;
    }
}
