package com.limelight.preferences;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.LinearGradient;
import android.graphics.Matrix;
import android.graphics.Paint;
import android.graphics.RectF;
import android.graphics.Shader;
import android.preference.Preference;
import android.preference.PreferenceCategory;
import android.util.TypedValue;
import android.view.View;
import android.widget.ListView;

import androidx.core.content.res.ResourcesCompat;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;
import com.limelight.ui.AppTheme;
import com.limelight.ui.NightSkyView;

/**
 * A preference list whose rows stand in groups: one flat tint with a rim behind each run of rows, a hairline between rows. A
 * flat tint on the sky, never glass (no nested blur). Headings and spacers end a group. One draw per group, no layer.
 */
public final class GroupedListView extends ListView {
    private final Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint sheen = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint rim = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint hairline = new Paint();
    private final RectF box = new RectF();
    private final Matrix shaderMatrix = new Matrix();
    private final LinearGradient rimShader;
    private final LinearGradient sheenShader;
    private final float radius;
    private final float inset;
    private final boolean highContrast;
    private boolean bottomFade;

    GroupedListView(Context context) {
        super(context);
        setId(android.R.id.list);
        AppTheme.Look look = AppTheme.look(context);
        highContrast = look == AppTheme.Look.HIGH_CONTRAST;
        boolean day = look == AppTheme.Look.DAY;
        radius = getResources().getDimension(R.dimen.nj_radius_group);
        inset = getResources().getDimension(R.dimen.settings_row_inset);
        fill.setColor(NightSkyView.groupFill(context));
        rim.setStyle(Paint.Style.STROKE);
        rim.setStrokeWidth(TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, highContrast ? 2 : 1, getResources().getDisplayMetrics()));
        rim.setColor(MaterialColors.getColor(this, R.attr.glassGroupRim));
        int rimTopColor = ResourcesCompat.getColor(getResources(),
                day ? R.color.nj_day_detail_card_rim : R.color.nj_detail_card_rim, null);
        int rimBottomColor = ResourcesCompat.getColor(getResources(),
                day ? R.color.nj_day_tint_group_rim_bottom : R.color.nj_tint_group_rim_bottom, null);
        // Unit [0..1] vertical shaders scaled per group via Matrix so dispatchDraw() allocates zero objects per frame.
        rimShader = highContrast ? null : new LinearGradient(0f, 0f, 0f, 1f, rimTopColor, rimBottomColor, Shader.TileMode.CLAMP);
        sheenShader = highContrast ? null : new LinearGradient(0f, 0f, 0f, 1f,
                new int[] {day ? 0x18FFFFFF : 0x14FFFFFF, 0x00FFFFFF}, new float[] {0f, 0.28f}, Shader.TileMode.CLAMP);
        rim.setShader(rimShader);
        sheen.setShader(sheenShader);
        hairline.setColor(NightSkyView.separator(context));
        // Scrolled, the rows fade out at the top as they do into the page's foot, not cut off under the title (#61).
        setVerticalFadingEdgeEnabled(true);
        setFadingEdgeLength(getResources().getDimensionPixelSize(R.dimen.settings_top_fade));
    }

    /** Enables the bottom vertical fading edge (used on the TV settings rail so overflow fades cleanly above overscan). */
    void setBottomFadeEnabled(boolean enabled) {
        bottomFade = enabled;
    }

    /** The bottom is the page's: its foot fade on a phone, the screen's edge elsewhere unless enabled on the TV rail. */
    @Override
    protected float getBottomFadingEdgeStrength() {
        return bottomFade ? super.getBottomFadingEdgeStrength() : 0f;
    }

    /** The group draws its own hairlines; PreferenceFragment sets the theme's full-width divider after onCreateView. */
    @Override
    public void setDivider(android.graphics.drawable.Drawable divider) {
        super.setDivider(null);
    }

    /** Puts a grouped list where a preference fragment's list is, before the fragment binds it. */
    public static ListView adopt(View root) {
        ListView old = root.findViewById(android.R.id.list);
        if (old == null || old instanceof GroupedListView) return old;
        android.view.ViewGroup parent = (android.view.ViewGroup) old.getParent();
        int index = parent.indexOfChild(old);
        GroupedListView list = new GroupedListView(old.getContext());
        list.setVerticalScrollBarEnabled(false);
        list.setOverScrollMode(OVER_SCROLL_NEVER);
        parent.removeViewAt(index);
        parent.addView(list, index, old.getLayoutParams());
        return list;
    }

    /** Whether the row at this position stands in a group. */
    private boolean grouped(int position) {
        if (position < 0 || position >= getCount()) return false;
        Object item = getItemAtPosition(position);
        return item instanceof Preference && !(item instanceof PreferenceCategory);
    }

    @Override
    protected void dispatchDraw(Canvas canvas) {
        int first = getFirstVisiblePosition();
        int count = getChildCount();
        int start = -1;
        for (int i = 0; i <= count; i++) {
            boolean row = i < count && grouped(first + i);
            if (row && start < 0) start = i;
            if (!row && start >= 0) {
                drawGroup(canvas, first, start, i - 1);
                start = -1;
            }
        }
        super.dispatchDraw(canvas);
    }

    private void drawGroup(Canvas canvas, int first, int from, int to) {
        View top = getChildAt(from);
        View bottom = getChildAt(to);
        // A group running past the list's edge keeps its corners out of sight.
        // A row cut at the edge, or dropped there while scrolling, never closes the card on screen.
        float y0 = grouped(first + from - 1) ? Math.min(top.getTop(), 0) - radius * 2 : top.getTop();
        float y1 = grouped(first + to + 1) ? Math.max(bottom.getBottom(), getHeight()) + radius * 2 : bottom.getBottom();
        box.set(top.getLeft(), y0, top.getRight(), y1);
        canvas.drawRoundRect(box, radius, radius, fill);
        if (sheenShader != null && y1 > y0) {
            shaderMatrix.setScale(1f, y1 - y0);
            shaderMatrix.postTranslate(0f, y0);
            sheenShader.setLocalMatrix(shaderMatrix);
            canvas.drawRoundRect(box, radius, radius, sheen);
        }
        float half = rim.getStrokeWidth() / 2;
        box.inset(half, half);
        if (rimShader != null && y1 > y0) {
            shaderMatrix.setScale(1f, y1 - y0);
            shaderMatrix.postTranslate(0f, y0);
            rimShader.setLocalMatrix(shaderMatrix);
        }
        canvas.drawRoundRect(box, radius, radius, rim);
        for (int i = from + 1; i <= to; i++) {
            View row = getChildAt(i);
            canvas.drawRect(row.getLeft() + inset, row.getTop(), row.getRight() - inset, row.getTop() + half * 2, hairline);
        }
    }
}
