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
 * frame and a TV's remote has a key for it. On a half-open screen a second one of these has the stage and the way back in the other half.
 */
public final class GamePage extends ViewGroup {
    /** Under this content width the two columns stand under each other. */
    private static final int COLUMNS_FROM = 680;
    /** The way back's own padding, which puts its arrow on the page's margin. */
    private static final int BACK_REACH = 14;
    /** The free space under the way back: its focus ring and 4. */
    private static final int UNDER_BACK = 8;
    /** Between a look's facts and the button under them. */
    private static final int UNDER_FACTS = 12;
    /** Over the first column where no stage stands over it. */
    private static final int WITHOUT_STAGE = 16;

    private final PageMetrics metrics;
    private GameStage stage;
    private View back, rows, about;
    /** A look's facts, which stand over the stream's rows in the second column; null in Nightjar's own look. */
    private View more;
    private int left, right, barFoot, roomHeight;
    private final boolean aboutFirst;

    public GamePage(Context context, AttributeSet attrs) {
        super(context, attrs);
        metrics = PageMetrics.of(context);
        // A collapsed Stream group does not get the leading column to itself.
        aboutFirst = com.limelight.ui.PluginContext.of(context) != null;
        setClipChildren(false);
        setClipToPadding(false);
    }

    @Override
    protected void onFinishInflate() {
        super.onFinishInflate();
        find();
        back.setVisibility(metrics.form == GlassForm.HANDHELD ? VISIBLE : GONE);
    }

    private void find() {
        stage = findViewById(R.id.detail_stage);
        back = findViewById(R.id.detail_back);
        rows = findViewById(R.id.detail_rows);
        about = findViewById(R.id.detail_about);
        more = findViewById(R.id.detail_more);
    }

    /** The stage and the way back go to the page in the other half of the screen, or come back from it. */
    void hand(GamePage other) {
        View[] parts = {stage, back};
        for (View part : parts) {
            removeView(part);
            other.addView(part);
        }
        find();
        other.find();
    }

    /**
     * What the window and the frame take of each side; {@code barFoot} is where the frame's bar, or a phone's own top row, ends.
     * {@code room} is the page's height under that and over what stands at the foot. {@code paneFoot} is where the stage's own half of
     * a half-open screen ends, 0 on a flat one.
     */
    void place(int left, int windowTop, int right, int barFoot, int room, int paneFoot) {
        this.left = left;
        this.right = right;
        this.barFoot = barFoot;
        this.roomHeight = room;
        if (stage != null) {
            stage.place(left, windowTop, right, barFoot, paneFoot > 0 ? 0 : metrics.phone() ? 32 : metrics.large ? 16 : 8);
            stage.setRoom(room, paneFoot);
        }
        requestLayout();
    }

    private boolean beside(int content) {
        // A look has its facts in the second column. With large letters both would break their words.
        return about.getVisibility() != GONE && (aboutFirst ? aside(getContext(), metrics, content) > 0 : content >= metrics.px(COLUMNS_FROM));
    }

    /** Between the two columns under a look's stage; 0 where {@code content} has only one. */
    static int aside(Context look, PageMetrics metrics, int content) {
        float letters = Math.max(1, look.getResources().getConfiguration().fontScale / 1.3f);
        return content >= metrics.px(COLUMNS_FROM * letters) ? metrics.px(metrics.large ? 48 : 32) : 0;
    }

    private int gap() {
        return metrics.px(metrics.large ? 48 : 32);
    }

    private int side(int width) {
        return metrics.marginPx() + metrics.centring(width - left - right);
    }

    private int content(int width) {
        return Math.max(1, width - left - right - 2 * side(width));
    }

    @Override
    protected void onMeasure(int widthSpec, int heightSpec) {
        int width = MeasureSpec.getSize(widthSpec), content = content(width);
        int free = MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED);
        int over = 0, foot = barFoot + metrics.px(WITHOUT_STAGE);
        if (stage != null) {
            if (back.getVisibility() != GONE) {
                back.measure(MeasureSpec.makeMeasureSpec(content, MeasureSpec.AT_MOST), free);
                over = back.getMeasuredHeight() + metrics.px(UNDER_BACK);
            }
            stage.setOver(over);
            stage.measure(MeasureSpec.makeMeasureSpec(width, MeasureSpec.EXACTLY), free);
            foot = stage.getMeasuredHeight();
        }
        if (rows == null) {
            setMeasuredDimension(width, foot);
            return;
        }
        boolean beside = beside(content);
        // A look's only column is as wide as its stage.
        int column = beside ? (content - gap()) / 2 : aboutFirst && aside(getContext(), metrics, content) == 0 ? content
                : Math.min(content, getResources().getDimensionPixelSize(R.dimen.nj_layout_settings_max_width));
        rows.measure(MeasureSpec.makeMeasureSpec(column, MeasureSpec.EXACTLY), free);
        int high = rows.getMeasuredHeight();
        if (more == null) more = findViewById(R.id.detail_more);
        int facts = 0;
        if (more != null && more.getVisibility() != GONE) {
            more.measure(MeasureSpec.makeMeasureSpec(column, MeasureSpec.EXACTLY), free);
            facts = more.getMeasuredHeight() + metrics.px(beside ? UNDER_FACTS : 12);
        }
        if (about.getVisibility() != GONE) {
            about.measure(MeasureSpec.makeMeasureSpec(column, MeasureSpec.EXACTLY), free);
            high = beside ? Math.max(high + facts, about.getMeasuredHeight()) : high + metrics.px(32) + facts + about.getMeasuredHeight();
        }
        boolean fronts = stage != null && ShowcaseGameFront.active(getContext(), false);
        int secondGap = fronts ? barFoot + metrics.px(8) : 0;
        int secondHigh = secondGap + high;
        if (fronts && roomHeight > 0) secondHigh = Math.max(secondHigh, barFoot + roomHeight);
        setMeasuredDimension(width, foot + secondHigh);
    }

    @Override
    protected void onLayout(boolean changed, int l, int t, int r, int b) {
        int width = r - l, content = content(width), foot = barFoot + metrics.px(WITHOUT_STAGE);
        boolean rtl = getLayoutDirection() == LAYOUT_DIRECTION_RTL;
        int start = side(width) + (rtl ? right : left);
        if (stage != null) {
            foot = stage.getMeasuredHeight();
            stage.layout(0, 0, width, foot);
            if (back.getVisibility() != GONE) put(back, start - metrics.px(BACK_REACH), barFoot, width);
        }
        if (rows == null) return;
        if (stage != null && ShowcaseGameFront.active(getContext(), false)) {
            foot += barFoot + metrics.px(8);
        }
        boolean stacked = about.getVisibility() != GONE && !beside(content);
        if (about.getVisibility() != GONE) {
            put(about, stacked || aboutFirst ? start : start + rows.getMeasuredWidth() + gap(), foot, width);
        }
        int rowsTop = stacked ? foot + about.getMeasuredHeight() + metrics.px(32) : foot;
        int rowsStart = aboutFirst && beside(content) ? start + about.getMeasuredWidth() + gap() : start;
        if (more != null && more.getVisibility() != GONE) {
            put(more, rowsStart, stacked ? foot + about.getMeasuredHeight() + metrics.px(12) : foot, width);
            rowsTop += more.getMeasuredHeight() + metrics.px(stacked ? 12 : UNDER_FACTS);
        } else if (aboutFirst && beside(content)) {
            // The button that opens these rows stands on one line with the heading beside it.
            View heading = ((ViewGroup) about).getChildAt(0);
            rowsTop -= Math.max(0, (getResources().getDimensionPixelSize(R.dimen.touch_target) - heading.getMeasuredHeight()) / 2);
        }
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
