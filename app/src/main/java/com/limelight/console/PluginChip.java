/** The same small fact on the stage and in the About section. */
package com.limelight.console;

import android.graphics.drawable.GradientDrawable;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;
import com.limelight.ui.PageMetrics;
import com.limelight.ui.WrapRow;

final class PluginChip {
    private PluginChip() {}

    static void tile(View view, PageMetrics metrics) {
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(MaterialColors.getColor(view, R.attr.glassGroupFill));
        bg.setCornerRadius(view.getResources().getDimension(R.dimen.nj_radius_tile));
        view.setBackground(bg);
        int space = metrics.px(12);
        view.setPadding(space, space, space, space);
    }

    static void add(WrapRow row, String value, PageMetrics metrics) {
        TextView item = new TextView(row.getContext());
        item.setTextAppearance(R.style.TextAppearance_Nightjar_Supporting);
        item.setText(value);
        tile(item, metrics);
        int x = metrics.px(10), y = metrics.px(5);
        item.setPadding(x, y, x, y);
        ViewGroup.MarginLayoutParams lp = new ViewGroup.MarginLayoutParams(-2, -2);
        lp.setMarginStart(metrics.px(8));
        row.addView(item, lp);
    }
}
