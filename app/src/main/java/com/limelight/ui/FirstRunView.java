package com.limelight.ui;

import android.annotation.SuppressLint;
import android.content.Context;
import android.util.AttributeSet;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;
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
        int padBottom = getResources().getBoolean(R.bool.first_run_low) ? Math.min(bottom, metrics.px(4)) : bottom;
        if (column.getPaddingLeft() != left || column.getPaddingRight() != right || column.getPaddingBottom() != padBottom) {
            column.setPadding(left, column.getPaddingTop(), right, padBottom);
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
        boolean low = getResources().getBoolean(R.bool.first_run_low);
        View words = column.findViewById(R.id.first_run_words), actions = column.findViewById(R.id.first_run_actions);
        int room = Math.max(1, width - column.getPaddingLeft() - column.getPaddingRight());
        int most = Math.min(room, metrics.px(WORDS_MOST_DP));
        if (!metrics.phone()) {
            int share = Math.round(width * (tight || isNarrow(getContext()) ? WORDS_SHARE_NARROW : WORDS_SHARE));
            most = Math.min(most, low ? Math.max(share, beside) : share);
        }
        int asked = MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED);
        words.measure(MeasureSpec.makeMeasureSpec(most, MeasureSpec.EXACTLY), asked);
        MarginLayoutParams at = (MarginLayoutParams) words.getLayoutParams(), row = (MarginLayoutParams) actions.getLayoutParams();
        int actionsTop = low ? metrics.px(6)
                : getResources().getDimensionPixelSize(tight ? R.dimen.space_s : R.dimen.first_run_actions_top);
        boolean changed = row.topMargin != actionsTop;
        if (changed) {
            row.topMargin = actionsTop;
        }
        int under = words.getMeasuredHeight() + row.topMargin;
        int across = metrics.phone() || top + under >= birdFoot ? room : Math.min(room, Math.max(most, beside));
        actions.measure(MeasureSpec.makeMeasureSpec(across, MeasureSpec.EXACTLY), asked);
        int baseTop = low ? Math.max(0, top - metrics.px(8)) : top;
        int over = foot == 0 || tight || low ? baseTop : Math.max(baseTop, foot - under - actions.getMeasuredHeight());
        if (at.width != most || at.topMargin != over || row.width != across) {
            at.width = most;
            at.topMargin = over;
            row.width = across;
            words.forceLayout();
            actions.forceLayout();
            changed = true;
        } else if (changed) {
            actions.forceLayout();
        }
        changed |= fitTransfer(column, room, most, over + under + actions.getMeasuredHeight(), overList, tight, low);
        if (changed) column.forceLayout();
    }

    /**
     * Places the transfer card under the actions: aligned with the words on tall screens, and as a single horizontal row
     * on short landscape windows or over the first PCs on a TV so everything stays on screen without clipping.
     */
    private boolean fitTransfer(ViewGroup column, int room, int most, int belowActions,
                                boolean overList, boolean tight, boolean low) {
        LinearLayout transfer = column.findViewById(R.id.first_run_transfer);
        if (transfer == null) return false;
        boolean horizontal = (low || (overList && !metrics.phone())) && room >= metrics.px(400);
        int targetWidth = horizontal
                ? (metrics.phone() || belowActions >= birdFoot ? room : Math.min(room, Math.max(most, beside)))
                : most;
        int targetOrientation = horizontal ? LinearLayout.HORIZONTAL : LinearLayout.VERTICAL;
        int padH = getResources().getDimensionPixelSize(R.dimen.space_l);
        int padV = low ? metrics.px(6) : getResources().getDimensionPixelSize(
                tight ? R.dimen.space_xs : horizontal ? R.dimen.space_s : R.dimen.space_m);
        int topGap = getResources().getDimensionPixelSize(
                low ? R.dimen.space_xs : tight ? R.dimen.space_s : horizontal ? R.dimen.space_m : R.dimen.space_l);
        int innerGap = getResources().getDimensionPixelSize(R.dimen.space_m);
        int rowGap = getResources().getDimensionPixelSize(R.dimen.space_m);
        MarginLayoutParams lp = (MarginLayoutParams) transfer.getLayoutParams();
        boolean changed = lp.width != targetWidth || lp.topMargin != topGap
                || transfer.getOrientation() != targetOrientation
                || transfer.getPaddingTop() != padV || transfer.getPaddingBottom() != padV;
        if (changed) {
            lp.width = targetWidth;
            lp.topMargin = topGap;
            transfer.setOrientation(targetOrientation);
            transfer.setPadding(padH, padV, padH, padV);
            View title = transfer.findViewById(R.id.first_run_transfer_title);
            View action = transfer.findViewById(R.id.first_run_transfer_action);
            if (title != null && title.getLayoutParams() instanceof LinearLayout.LayoutParams) {
                LinearLayout.LayoutParams tlp = (LinearLayout.LayoutParams) title.getLayoutParams();
                tlp.width = horizontal ? 0 : ViewGroup.LayoutParams.MATCH_PARENT;
                tlp.weight = horizontal ? 1f : 0f;
                tlp.setMarginEnd(horizontal ? rowGap : 0);
                title.forceLayout();
            }
            if (action != null && action.getLayoutParams() instanceof LinearLayout.LayoutParams) {
                LinearLayout.LayoutParams alp = (LinearLayout.LayoutParams) action.getLayoutParams();
                alp.topMargin = horizontal ? 0 : innerGap;
                action.forceLayout();
            }
            transfer.forceLayout();
        }
        View headsetAlpha = column.findViewById(R.id.first_run_headset_alpha);
        if (headsetAlpha instanceof LinearLayout && headsetAlpha.getVisibility() == VISIBLE) {
            LinearLayout alphaCard = (LinearLayout) headsetAlpha;
            MarginLayoutParams hlp = (MarginLayoutParams) alphaCard.getLayoutParams();
            int alphaTop = getResources().getDimensionPixelSize(
                    low ? R.dimen.space_xs : tight ? R.dimen.space_s : R.dimen.space_m);
            if (hlp.width != targetWidth || hlp.topMargin != alphaTop
                    || alphaCard.getPaddingTop() != padV || alphaCard.getPaddingBottom() != padV) {
                hlp.width = targetWidth;
                hlp.topMargin = alphaTop;
                alphaCard.setPadding(padH, padV, padH, padV);
                alphaCard.forceLayout();
                changed = true;
            }
            changed |= fitHeadsetAlphaCard(
                    alphaCard,
                    alphaCard.findViewById(R.id.first_run_headset_alpha_text),
                    alphaCard.findViewById(R.id.first_run_headset_alpha_report),
                    targetWidth, metrics.px(400), innerGap);
        }
        View found = column.findViewById(R.id.first_run_found);
        if (found != null) {
            int foundTop = getResources().getDimensionPixelSize(tight ? R.dimen.space_m : R.dimen.first_run_found_top);
            MarginLayoutParams flp = (MarginLayoutParams) found.getLayoutParams();
            if (flp.topMargin != foundTop) {
                flp.topMargin = foundTop;
                found.forceLayout();
                changed = true;
            }
        }
        return changed;
    }

    /**
     * Switches a headset alpha card between horizontal (wide windows) and stacked vertical
     * (below 400 dp) so long translated button labels never squeeze the summary column.
     */
    public static boolean fitHeadsetAlphaCard(
            LinearLayout card, View textColumn, View button, int availablePx, int thresholdPx, int gapPx) {
        if (card == null || card.getVisibility() != VISIBLE) return false;
        boolean horizontal = availablePx >= thresholdPx;
        int wantOrientation = horizontal ? LinearLayout.HORIZONTAL : LinearLayout.VERTICAL;
        int wantGravity = horizontal ? android.view.Gravity.CENTER_VERTICAL : android.view.Gravity.START;
        boolean changed = card.getOrientation() != wantOrientation;
        if (changed) {
            card.setOrientation(wantOrientation);
            card.setGravity(wantGravity);
        }
        if (textColumn != null && textColumn.getLayoutParams() instanceof LinearLayout.LayoutParams) {
            LinearLayout.LayoutParams tlp = (LinearLayout.LayoutParams) textColumn.getLayoutParams();
            int wantW = horizontal ? 0 : ViewGroup.LayoutParams.MATCH_PARENT;
            float wantWeight = horizontal ? 1f : 0f;
            int wantEnd = horizontal ? gapPx : 0;
            if (tlp.width != wantW || tlp.weight != wantWeight || tlp.getMarginEnd() != wantEnd) {
                tlp.width = wantW;
                tlp.weight = wantWeight;
                tlp.setMarginEnd(wantEnd);
                textColumn.forceLayout();
                changed = true;
            }
        }
        if (button != null && button.getLayoutParams() instanceof LinearLayout.LayoutParams) {
            LinearLayout.LayoutParams blp = (LinearLayout.LayoutParams) button.getLayoutParams();
            int wantTop = horizontal ? 0 : gapPx;
            if (blp.topMargin != wantTop) {
                blp.topMargin = wantTop;
                button.forceLayout();
                changed = true;
            }
        }
        if (changed) card.forceLayout();
        return changed;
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
