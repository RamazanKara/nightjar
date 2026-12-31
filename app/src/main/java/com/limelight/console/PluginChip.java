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

    /** A small surface with a fact on it. Its words keep clear of the corners, however round a look has them. */
    static void tile(View view, PageMetrics metrics) {
        float corner = plate(view, R.dimen.nj_radius_group);
        int down = metrics.px(12), in = Math.max(down, Math.round(corner * .7f));
        view.setPadding(in, down, in, down);
    }

    private static float plate(View view, int radius) {
        GradientDrawable bg = new GradientDrawable();
        float corner = view.getResources().getDimension(radius);
        bg.setColor(MaterialColors.getColor(view, R.attr.glassGroupFill));
        bg.setCornerRadius(corner);
        view.setBackground(bg);
        return corner;
    }

    static void add(WrapRow row, String value, PageMetrics metrics) {
        TextView item = new TextView(row.getContext());
        item.setTextAppearance(R.style.TextAppearance_Nightjar_Supporting);
        item.setText(value);
        plate(item, R.dimen.nj_radius_tile);
        int x = metrics.px(10), y = metrics.px(5);
        item.setPadding(x, y, x, y);
        ViewGroup.MarginLayoutParams lp = new ViewGroup.MarginLayoutParams(-2, -2);
        lp.setMarginStart(metrics.px(8));
        row.addView(item, lp);
    }
}
