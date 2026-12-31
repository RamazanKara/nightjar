/** A look's facts, as boxes in two columns or as a table. Where a word would not fit into its column, they stand under each other. */
package com.limelight.console;

import android.content.Context;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.limelight.ui.NameFit;
import com.limelight.ui.PageMetrics;

import java.util.ArrayList;
import java.util.List;

final class PluginFacts extends LinearLayout {
    /** A table's names: as wide as the longest, but the values keep half of a phone's page with large text. */
    private static final int NAMES_LEAST_DP = 104, NAMES_MOST_DP = 168, BESIDE_NAMES_DP = 16;
    private final boolean boxes;
    private final int between;
    /** Each row's two parts: two boxes, or a name and its value. */
    private final List<LinearLayout> rows = new ArrayList<>();
    private int names, known = -1;

    /** Boxes, {@code between} pixels apart. */
    PluginFacts(Context context, List<? extends View> cells, int between) {
        super(context);
        boxes = true;
        this.between = between;
        setOrientation(VERTICAL);
        for (int i = 0; i < cells.size(); i += 2) {
            LinearLayout row = new LinearLayout(context);
            row.setBaselineAligned(false);
            row.addView(cells.get(i));
            // An odd last fact is as wide as those above it.
            row.addView(i + 1 < cells.size() ? cells.get(i + 1) : new View(context));
            take(row, i == 0 ? 0 : between);
        }
    }

    /** A table: each of {@code facts} is a name and its value. The values begin in one line, right of the longest name. */
    PluginFacts(Context context, List<LinearLayout> facts, PageMetrics metrics) {
        super(context);
        boxes = false;
        between = metrics.px(BESIDE_NAMES_DP);
        names = metrics.px(NAMES_LEAST_DP);
        setOrientation(VERTICAL);
        int free = MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED);
        for (LinearLayout row : facts) {
            row.getChildAt(0).measure(free, free);
            names = Math.max(names, row.getChildAt(0).getMeasuredWidth());
            row.setGravity(Gravity.TOP);
            row.setPadding(0, metrics.px(8), 0, metrics.px(8));
            take(row, 0);
        }
        names = Math.min(names, metrics.px(NAMES_MOST_DP));
    }

    private void take(LinearLayout row, int over) {
        LayoutParams at = new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT);
        at.topMargin = over;
        rows.add(row);
        addView(row, at);
        arrange(row, true);
    }

    @Override
    protected void onMeasure(int widthSpec, int heightSpec) {
        int width = MeasureSpec.getSize(widthSpec);
        if (width != known && MeasureSpec.getMode(widthSpec) != MeasureSpec.UNSPECIFIED) {
            known = width;
            boolean beside = NameFit.narrow(scale -> room(scale, width, true));
            if (!beside) NameFit.narrow(scale -> room(scale, width, false));
            for (LinearLayout row : rows) arrange(row, beside);
        }
        super.onMeasure(widthSpec, heightSpec);
    }

    /** The room the longest word has with letters of {@code scale}, 1 and more is enough. All facts get the same letters: no box looks
     *  different from the next. */
    private float room(double scale, int width, boolean beside) {
        letters(this, (float) scale);
        int half = (width - between) / 2;
        float least = 2;
        for (LinearLayout row : rows) {
            least = Math.min(least, room(row.getChildAt(0), !beside ? width : boxes ? half : names));
            least = Math.min(least, room(row.getChildAt(1), !beside ? width : boxes ? half : width - names - between));
        }
        return least;
    }

    /** How much of its longest word's width each line of {@code view} has in {@code width} pixels, at the least. */
    private static float room(View view, int width) {
        width -= view.getPaddingLeft() + view.getPaddingRight();
        float least = 2;
        if (view instanceof TextView) {
            TextView line = (TextView) view;
            float needs = NameFit.longest(line.getText().toString(), line.getPaint(), view.getResources().getConfiguration().getLocales().get(0));
            if (needs > 0) least = width / needs;
        } else if (view instanceof ViewGroup) {
            for (int i = 0; i < ((ViewGroup) view).getChildCount(); i++) least = Math.min(least, room(((ViewGroup) view).getChildAt(i), width));
        }
        return least;
    }

    private static void letters(View view, float scale) {
        if (view instanceof TextView) ((TextView) view).setTextScaleX(scale);
        else if (view instanceof ViewGroup) for (int i = 0; i < ((ViewGroup) view).getChildCount(); i++) letters(((ViewGroup) view).getChildAt(i), scale);
    }

    private void arrange(LinearLayout row, boolean beside) {
        row.setOrientation(beside ? HORIZONTAL : VERTICAL);
        if (!boxes) row.setBaselineAligned(beside);
        View first = row.getChildAt(0), second = row.getChildAt(1);
        // Boxes beside each other are equally high.
        int high = beside && boxes ? LayoutParams.MATCH_PARENT : LayoutParams.WRAP_CONTENT;
        LayoutParams one = new LayoutParams(!beside ? LayoutParams.MATCH_PARENT : boxes ? 0 : names, high, beside && boxes ? 1 : 0);
        LayoutParams two = new LayoutParams(beside ? 0 : LayoutParams.MATCH_PARENT, high, beside ? 1 : 0);
        if (beside) two.setMarginStart(between);
        else if (boxes) two.topMargin = between;
        first.setLayoutParams(one);
        second.setLayoutParams(two);
        // The free half beside an odd last box is no line of its own.
        if (boxes && !(second instanceof ViewGroup)) second.setVisibility(beside ? INVISIBLE : GONE);
    }
}
