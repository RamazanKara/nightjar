package com.limelight.console;

import android.content.Context;
import android.util.AttributeSet;
import android.view.View;
import android.view.ViewGroup;

import com.limelight.R;
import com.limelight.ui.GlassForm;
import com.limelight.ui.PageMetrics;

/**
 * A game's page: the stage, then how the game streams beside what it is. Without room for two columns, or with nothing to say about the
 * game, they stand under each other. On a handheld and a tablet the way back stands over the stage's words; a phone has it in the
 * frame and a TV's remote has a key for it.
 */
public final class GamePage extends ViewGroup {
    /** Under this content width the two columns stand under each other. */
    private static final int COLUMNS_FROM = 680;
    /** The way back's own padding, which puts its arrow on the page's margin. */
    private static final int BACK_REACH = 14;
    /** The free space under the way back: its focus ring and 4. */
    private static final int UNDER_BACK = 8;

    private final PageMetrics metrics;
    private GameStage stage;
    private View back, rows, about;
    private int left, right, barFoot;
    private final boolean streamFirst, aboutFirst;

    public GamePage(Context context, AttributeSet attrs) {
        super(context, attrs);
        metrics = PageMetrics.of(context);
        com.limelight.ui.PluginContext plugin = com.limelight.ui.PluginContext.of(context);
        org.json.JSONArray blocks = plugin == null ? null : plugin.game.optJSONArray("blocks");
        streamFirst = blocks != null && "stream".equals(blocks.optString(0));
        aboutFirst = blocks != null && !streamFirst;
        setClipChildren(false);
        setClipToPadding(false);
    }

    @Override
    protected void onFinishInflate() {
        super.onFinishInflate();
        stage = findViewById(R.id.detail_stage);
        back = findViewById(R.id.detail_back);
        rows = findViewById(R.id.detail_rows);
        about = findViewById(R.id.detail_about);
        back.setVisibility(metrics.form == GlassForm.HANDHELD ? VISIBLE : GONE);
    }

    /** What the window and the frame take of each side; {@code barFoot} is where the frame's bar, or a phone's own top row, ends. */
    void place(int left, int windowTop, int right, int barFoot) {
        this.left = left;
        this.right = right;
        this.barFoot = barFoot;
        stage.place(left, windowTop, right, barFoot, metrics.phone() ? 32 : metrics.large ? 16 : 8);
        requestLayout();
    }

    private boolean beside(int content) {
        return about.getVisibility() != GONE && content >= metrics.px(COLUMNS_FROM);
    }

    private int gap() {
        return metrics.px(metrics.large ? 48 : 32);
    }

    private int content(int width) {
        return Math.max(1, width - left - right - 2 * stage.side(width));
    }

    @Override
    protected void onMeasure(int widthSpec, int heightSpec) {
        int width = MeasureSpec.getSize(widthSpec), content = content(width);
        int free = MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED);
        int over = 0;
        if (back.getVisibility() != GONE) {
            back.measure(MeasureSpec.makeMeasureSpec(content, MeasureSpec.AT_MOST), free);
            over = back.getMeasuredHeight() + metrics.px(UNDER_BACK);
        }
        stage.setOver(over);
        stage.measure(MeasureSpec.makeMeasureSpec(width, MeasureSpec.EXACTLY), free);
        boolean beside = beside(content);
        int column = beside ? (content - gap()) / 2 : Math.min(content, getResources().getDimensionPixelSize(R.dimen.nj_layout_settings_max_width));
        rows.measure(MeasureSpec.makeMeasureSpec(column, MeasureSpec.EXACTLY), free);
        int high = rows.getMeasuredHeight();
        if (about.getVisibility() != GONE) {
            about.measure(MeasureSpec.makeMeasureSpec(column, MeasureSpec.EXACTLY), free);
            high = beside ? Math.max(high, about.getMeasuredHeight()) : high + metrics.px(32) + about.getMeasuredHeight();
        }
        setMeasuredDimension(width, stage.getMeasuredHeight() + high);
    }

    @Override
    protected void onLayout(boolean changed, int l, int t, int r, int b) {
        int width = r - l, content = content(width), foot = stage.getMeasuredHeight();
        boolean rtl = getLayoutDirection() == LAYOUT_DIRECTION_RTL;
        int start = stage.side(width) + (rtl ? right : left);
        stage.layout(0, 0, width, foot);
        if (back.getVisibility() != GONE) put(back, start - metrics.px(BACK_REACH), barFoot, width);
        boolean stacked = about.getVisibility() != GONE && !beside(content);
        if (about.getVisibility() != GONE) {
            int aboutTop = stacked && streamFirst ? foot + rows.getMeasuredHeight() + metrics.px(32) : foot;
            put(about, stacked || aboutFirst ? start : start + rows.getMeasuredWidth() + gap(), aboutTop, width);
        }
        int rowsTop = stacked && !streamFirst ? foot + about.getMeasuredHeight() + metrics.px(32) : foot;
        int rowsStart = aboutFirst && beside(content) ? start + about.getMeasuredWidth() + gap() : start;
        put(rows, rowsStart, rowsTop, width);
    }

    private void put(View view, int start, int top, int width) {
        int at = getLayoutDirection() == LAYOUT_DIRECTION_RTL ? width - start - view.getMeasuredWidth() : start;
        view.layout(at, top, at + view.getMeasuredWidth(), top + view.getMeasuredHeight());
    }

    @Override
    public LayoutParams generateLayoutParams(AttributeSet attrs) {
        return new LayoutParams(getContext(), attrs);
    }

    @Override
    public boolean shouldDelayChildPressedState() {
        return false;
    }
}
