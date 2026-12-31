package com.limelight.ui;

import android.annotation.SuppressLint;
import android.content.Context;
import android.util.AttributeSet;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ScrollView;

import com.limelight.R;

/**
 * The first run's words and actions: under the scan's bird on a phone held upright, and beside it on a wide window, where the actions
 * stand on the line Play has on Home. It scrolls while it has the page to itself. Once PCs are found it is the head of their list,
 * which scrolls it ({@link #setHead}).
 */
public final class FirstRunView extends ScrollView {
    /** The widest the words run, in dp, and how much of a wide window they take. */
    private static final int WORDS_MOST_DP = 560;
    private static final float WORDS_SHARE = .44f, WORDS_SHARE_NARROW = .58f;
    private static final int NARROW_DP = 840;
    private final PageMetrics metrics;
    private boolean head;
    private int top, foot;
    private int beside, birdFoot;
    private Runnable scrolled = () -> { };

    public FirstRunView(Context context, AttributeSet attrs) {
        super(context, attrs);
        metrics = PageMetrics.of(context);
    }

    /** A wide window with too little width for words as narrow as the design's. */
    public static boolean isNarrow(Context context) {
        return context.getResources().getConfiguration().screenWidthDp < NARROW_DP;
    }

    /**
     * The words start at {@code top}. On a wide window they end at {@code foot} instead, unless they need the room down from
     * {@code top}; 0 for a phone. The sides are the page's.
     */
    public void place(int left, int top, int right, int foot, int bottom) {
        View column = getChildAt(0);
        if (column.getPaddingLeft() != left || column.getPaddingRight() != right || column.getPaddingBottom() != bottom) {
            column.setPadding(left, column.getPaddingTop(), right, bottom);
        }
        if (this.top == top && this.foot == foot) return;
        this.top = top;
        this.foot = foot;
        requestLayout();
    }

    /** The scan's bird, before {@link #place}: how wide the page is up to it, and its foot, under which the actions have the page's width. */
    public void setBird(int beside, int foot) {
        this.beside = beside;
        birdFoot = foot;
    }

    /** Over a list, which has the touches that miss a button and moves this view as it scrolls. */
    public void setHead(boolean head) {
        if (this.head == head) return;
        this.head = head;
        if (head) scrollTo(0, 0);
        requestLayout();
    }

    public void setOnScrolled(Runnable scrolled) {
        this.scrolled = scrolled;
    }

    /** How high the words are for a page this wide, from the page's top to under their last line, with the line over a list of PCs. */
    public int headHeight(int width) {
        ViewGroup column = (ViewGroup) getChildAt(0);
        View found = column.findViewById(R.id.first_run_found);
        int before = found.getVisibility();
        found.setVisibility(VISIBLE);
        fit(column, width, true);
        column.measure(MeasureSpec.makeMeasureSpec(width, MeasureSpec.EXACTLY), MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED));
        int height = column.getMeasuredHeight();
        found.setVisibility(before);
        // It was measured out of turn.
        requestLayout();
        return height;
    }

    @Override
    protected void onMeasure(int widthSpec, int heightSpec) {
        if (getChildCount() > 0) fit((ViewGroup) getChildAt(0), MeasureSpec.getSize(widthSpec), head);
        super.onMeasure(widthSpec, heightSpec);
    }

    /**
     * Gives the words and the actions their width and the space over them, which depends on their height. Over a TV's list they start at
     * the page's top and run wider: with a row of PCs and the keys' line under them they fit the screen.
     */
    private void fit(ViewGroup column, int width, boolean overList) {
        boolean tight = overList && metrics.form == GlassForm.TELEVISION;
        View words = column.findViewById(R.id.first_run_words), actions = column.findViewById(R.id.first_run_actions);
        int room = Math.max(1, width - column.getPaddingLeft() - column.getPaddingRight());
        int most = Math.min(room, metrics.px(WORDS_MOST_DP));
        if (!metrics.phone()) {
            int share = Math.round(width * (tight || isNarrow(getContext()) ? WORDS_SHARE_NARROW : WORDS_SHARE));
            most = Math.min(most, getResources().getBoolean(R.bool.first_run_low) ? Math.max(share, beside) : share);
        }
        int asked = MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED);
        words.measure(MeasureSpec.makeMeasureSpec(most, MeasureSpec.EXACTLY), asked);
        MarginLayoutParams at = (MarginLayoutParams) words.getLayoutParams(), row = (MarginLayoutParams) actions.getLayoutParams();
        int under = words.getMeasuredHeight() + row.topMargin;
        int across = metrics.phone() || top + under >= birdFoot ? room : Math.min(room, Math.max(most, beside));
        actions.measure(MeasureSpec.makeMeasureSpec(across, MeasureSpec.EXACTLY), asked);
        int over = foot == 0 || tight ? top : Math.max(top, foot - under - actions.getMeasuredHeight());
        if (at.width == most && at.topMargin == over && row.width == across) return;
        at.width = most;
        at.topMargin = over;
        row.width = across;
        // Asks for no other pass: all are measured again in this one.
        words.forceLayout();
        actions.forceLayout();
        column.forceLayout();
    }

    @Override
    protected void onScrollChanged(int l, int t, int oldl, int oldt) {
        super.onScrollChanged(l, t, oldl, oldt);
        if (scrolled != null) scrolled.run();
    }

    @Override
    public boolean onInterceptTouchEvent(MotionEvent event) {
        return !head && super.onInterceptTouchEvent(event);
    }

    @SuppressLint("ClickableViewAccessibility")
    @Override
    public boolean onTouchEvent(MotionEvent event) {
        return !head && super.onTouchEvent(event);
    }

    @Override
    public boolean onGenericMotionEvent(MotionEvent event) {
        return !head && super.onGenericMotionEvent(event);
    }
}
