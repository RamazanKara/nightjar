/** What marks the chosen word where it stands right on artwork: a line under it, as wide as the word. */
package com.limelight.ui;

import android.graphics.Canvas;
import android.graphics.Paint;
import android.widget.TextView;

final class ChosenLine {
    private static final float UNDER_DP = 2f, HIGH_DP = 2f;
    private static final Paint PAINT = new Paint(Paint.ANTI_ALIAS_FLAG);

    private ChosenLine() {
    }

    /** Under the word of {@code text}, which stands in the middle of its height; on the canvas of {@code text} itself. */
    static void draw(Canvas canvas, TextView text) {
        if (text.getLayout() == null) return;
        float density = text.getResources().getDisplayMetrics().density;
        float wide = text.getLayout().getLineWidth(0);
        float left = text.getTotalPaddingLeft() + text.getLayout().getLineLeft(0) - text.getScrollX();
        float top = text.getTotalPaddingTop() + text.getLayout().getLineBottom(0) + UNDER_DP * density;
        PAINT.setColor(text.getCurrentTextColor());
        canvas.drawRoundRect(left, top, left + wide, top + HIGH_DP * density, density, density, PAINT);
    }
}
