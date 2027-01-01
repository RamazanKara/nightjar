/** A selectable label on the game switch. */
package com.limelight.ui;

import android.content.Context;
import android.graphics.Canvas;
import android.util.AttributeSet;

import com.google.android.material.color.MaterialColors;

/** One of the words that say which games a row holds: the chosen one in full ink over a line, the others quiet. */
public final class ChoiceWord extends GlassButton {
    public ChoiceWord(Context context, AttributeSet attrs) {
        super(context, attrs);
        // Keep the requested size whenever it fits between the other word and the two icons.
        int max = Math.round(getTextSize());
        int min = Math.round(10 * getResources().getDisplayMetrics().density);
        if (min < max) androidx.core.widget.TextViewCompat.setAutoSizeTextTypeUniformWithConfiguration(
                this, min, max, 1, android.util.TypedValue.COMPLEX_UNIT_PX);
        ink();
    }

    @Override
    public void setSelected(boolean selected) {
        super.setSelected(selected);
        ink();
    }

    @Override
    protected void drawableStateChanged() {
        super.drawableStateChanged();
        ink();
    }

    private void ink() {
        boolean full = isSelected() || isFocused() || isHovered() || isPressed();
        int color = MaterialColors.getColor(getContext(), full ? com.google.android.material.R.attr.colorOnSurface
                : com.google.android.material.R.attr.colorOnSurfaceVariant, 0);
        if (getCurrentTextColor() != color) setTextColor(color);
    }

    @Override
    public void draw(Canvas canvas) {
        super.draw(canvas);
        if (isSelected()) ChosenLine.draw(canvas, this);
    }
}
