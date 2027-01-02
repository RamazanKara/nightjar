package com.limelight.console;

import android.content.Context;
import android.view.View;

import androidx.recyclerview.widget.GridLayoutManager;
import androidx.recyclerview.widget.RecyclerView;

import com.limelight.R;
import com.limelight.ui.GlassForm;
import com.limelight.ui.PageMetrics;

import java.util.function.IntFunction;
import java.util.function.IntPredicate;
import java.util.function.ToIntFunction;

/**
 * Home's grid and list, with two rules added to the D-pad. When no card lies above the focused one, Up leaves the grid
 * for the shell bar. A plain grid answers such a press with the section header above the first row, which cannot take
 * focus, so it scrolled to the header and kept focus on the card for every further press: a controller could not reach
 * the Home, PCs and Settings tabs from a long list. And Up from the card a Down press landed on goes back to the card it
 * came from.
 */
final class HomeGridLayoutManager extends GridLayoutManager {
    private final IntPredicate cardBefore;
    private final IntPredicate heading;
    private final IntFunction<String> keyAt;
    private final ToIntFunction<String> positionOfKey;
    /** The card the last Down left and the card it landed on, by stable key; null when focus has moved on since. */
    private String downFrom;
    private String downTo;
    /** The direction and starting card of the focus search under way, until a card takes the focus. */
    private int searchDirection;
    private String searchFrom;
    /** The keyline a focused card is brought to is the TV grid's: a phone's first row sits under the glass top row. */
    private final boolean television;
    /** How much a focused TV card grows, and the gap and ring drawn around it outside its bounds. */
    private final float focusScale;
    private final int ring;
    private int barFoot, clear;

    /**
     * @param cardBefore whether some card (not a header) is listed before the adapter position
     * @param heading whether the adapter position is a section's heading
     * @param keyAt the stable key of the card at the adapter position, null for a heading
     * @param positionOfKey the adapter position of the card with the key, or -1
     */
    HomeGridLayoutManager(Context context, int spanCount, IntPredicate cardBefore, IntPredicate heading,
            IntFunction<String> keyAt, ToIntFunction<String> positionOfKey) {
        super(context, spanCount);
        this.cardBefore = cardBefore;
        this.heading = heading;
        this.keyAt = keyAt;
        this.positionOfKey = positionOfKey;
        this.television = GlassForm.of(context) == GlassForm.TELEVISION;
        android.content.res.Resources res = context.getResources();
        focusScale = androidx.core.content.res.ResourcesCompat.getFloat(res, R.dimen.nj_focus_scale_cover_tv);
        ring = PageMetrics.ringReach(context);
    }

    /** Optional Showcase handoff between the "Your games" horizontal shelf and the "All games" grid below it. */
    interface ShelfHandoff {
        boolean isShelf(int position);
        View downFromShelf(RecyclerView list, View focused, int shelfPosition);
        View upFromGrid(RecyclerView list, View focused, int position, boolean onHeader);
        /** Whether the stage stands beside the games: back from the first card of a row leads to it. */
        boolean stageBeside();
    }

    private ShelfHandoff shelfHandoff;
    private RecyclerView attached;

    void setShelfHandoff(ShelfHandoff handoff) {
        shelfHandoff = handoff;
    }

    @Override
    public void onAttachedToWindow(RecyclerView view) {
        super.onAttachedToWindow(view);
        attached = view;
    }

    @Override
    public void onDetachedFromWindow(RecyclerView view, RecyclerView.Recycler recycler) {
        super.onDetachedFromWindow(view, recycler);
        attached = null;
    }

    /**
     * Up from the card a Down press landed on goes back to the card it came from (nightjar#7). The platform's search
     * takes the card nearest the middle of the one focused: from a List line as wide as the screen that was the second
     * card of the row above, not the first one focus had come down from.
     */
    @Override
    public View onInterceptFocusSearch(View focused, int direction) {
        View card = findContainingItemView(focused);
        int position = card == null ? RecyclerView.NO_POSITION : getPosition(card);
        if (shelfHandoff != null && attached != null && position != RecyclerView.NO_POSITION) {
            if (direction == View.FOCUS_DOWN && shelfHandoff.isShelf(position)) {
                View target = shelfHandoff.downFromShelf(attached, focused, position);
                if (target != null) return target;
            }
            if (direction == View.FOCUS_UP && !shelfHandoff.isShelf(position)) {
                boolean onHeader = heading.test(position);
                if (onHeader || (rowStart(position) > 0 && heading.test(rowStart(position) - 1))) {
                    View target = shelfHandoff.upFromGrid(attached, focused, position, onHeader);
                    if (target != null) return target;
                }
            }
            // Keep Left/Right inside Showcase's poster grid (advancing to the next/previous card rather than escaping to header View).
            if ((direction == View.FOCUS_RIGHT || direction == View.FOCUS_LEFT)
                    && !shelfHandoff.isShelf(position) && !heading.test(position) && keyAt.apply(position) != null) {
                boolean forward = (direction == View.FOCUS_RIGHT) == (getLayoutDirection() == View.LAYOUT_DIRECTION_LTR);
                int nextPos = position + (forward ? 1 : -1);
                if (!forward && position == rowStart(position) && shelfHandoff.stageBeside()) {
                    return super.onInterceptFocusSearch(focused, direction);
                } else if (nextPos >= 0 && nextPos < getItemCount() && !heading.test(nextPos)
                        && !shelfHandoff.isShelf(nextPos) && keyAt.apply(nextPos) != null) {
                    View next = findViewByPosition(nextPos);
                    if (next != null && next.isFocusable()) return next;
                } else {
                    return focused;
                }
            }
        }
        searchDirection = direction;
        searchFrom = position == RecyclerView.NO_POSITION ? null : keyAt.apply(position);
        if (direction == View.FOCUS_UP && searchFrom != null && searchFrom.equals(downTo)) {
            int back = positionOfKey.applyAsInt(downFrom);
            View view = back >= 0 && row(back) < row(position) ? findViewByPosition(back) : null;
            if (view != null && view.isFocusable()) return view;
        }
        return super.onInterceptFocusSearch(focused, direction);
    }

    @Override
    public boolean onRequestChildFocus(RecyclerView parent, RecyclerView.State state, View child, View focused) {
        int position = getPosition(child);
        String key = position == RecyclerView.NO_POSITION ? null : keyAt.apply(position);
        // The search is this move's only while focus still sits on the card it started from: a probe that moved nothing,
        // a press that left the list, focus coming in from the tabs or after a refresh leave it behind.
        View before = parent.getFocusedChild();
        int beforeAt = before == null ? RecyclerView.NO_POSITION : getPosition(before);
        String beforeKey = beforeAt == RecyclerView.NO_POSITION ? null : keyAt.apply(beforeAt);
        if (searchFrom != null && !searchFrom.equals(beforeKey)) {
            searchDirection = 0;
            searchFrom = null;
        }
        int from = searchFrom == null ? -1 : positionOfKey.applyAsInt(searchFrom);
        if (searchDirection == View.FOCUS_DOWN && key != null && from >= 0 && row(position) > row(from)) {
            downFrom = searchFrom;
            downTo = key;
        } else if (key == null || !key.equals(downTo)) {
            downFrom = null;
            downTo = null;
        }
        searchDirection = 0;
        searchFrom = null;
        return super.onRequestChildFocus(parent, state, child, focused);
    }

    /** The grid row of the adapter position. */
    private int row(int position) {
        return getSpanSizeLookup().getSpanGroupIndex(position, getSpanCount());
    }

    boolean inLastRow(int position) {
        int last = getItemCount() - 1;
        return position + getSpanCount() > last && row(position) == row(last);
    }

    @Override
    public View onFocusSearchFailed(View focused, int focusDirection, RecyclerView.Recycler recycler, RecyclerView.State state) {
        View found = super.onFocusSearchFailed(focused, focusDirection, recycler, state);
        if (found == null || found.hasFocusable() || focusDirection != View.FOCUS_UP) {
            return found;
        }
        // A header: worth scrolling to only while cards remain above it; else the search goes on outside the grid.
        return cardBefore.test(getPosition(found)) ? found : null;
    }

    /**
     * On a TV a focused card comes to rest at one keyline under the list's top edge, in both directions. The list's tall
     * foot padding leaves a padded view only a sliver high, so the platform's scroll put every card's top exactly on that
     * edge: the card's lift and focus ring, drawn past its bounds, were cut by the list's clip and dimmed by its fade, and
     * the section's title went above the edge (nightjar#7). A card in its section's first row brings its title in above
     * it; any other card stands its ring's reach below the fade. Either stands higher where its foot would leave the list.
     */
    @Override
    public boolean requestChildRectangleOnScreen(RecyclerView parent, View child, android.graphics.Rect rect, boolean immediate,
            boolean focusedChildVisible) {
        int position = getPosition(child);
        // On TV in Showcase, returning to the "Your games" shelf brings the shelf cleanly to the top of the list.
        if (television && shelfHandoff != null && position != RecyclerView.NO_POSITION && shelfHandoff.isShelf(position)) {
            int dy = child.getTop() - parent.getPaddingTop();
            if (dy == 0 || dy < 0 && !parent.canScrollVertically(-1)) return false;
            if (immediate) parent.scrollBy(0, dy);
            else parent.smoothScrollBy(0, dy);
            return true;
        }
        // Elsewhere the page runs under the frame's bar: a card comes in whole below it with its ring, the first row with its heading.
        boolean shelfRow = !television && shelfHandoff != null && position != RecyclerView.NO_POSITION && shelfHandoff.isShelf(position);
        boolean onShelfHeading = shelfRow && !rect.isEmpty() && rect.bottom <= child.getHeight() / 2;
        int rowBottom = onShelfHeading ? child.getTop() + rect.bottom
                : shelfRow ? child.getBottom() - child.getPaddingBottom() + ring : child.getBottom();
        int dy = television ? child.getTop() - keyline(parent, child)
                : ShelfLayoutManager.rowShift(child.getTop() - headingOver(child), rowBottom,
                        position == 0 ? 0 : Math.max(getPaddingTop(), barFoot), position == 0 ? 0 : clear,
                        getHeight() - getPaddingBottom());
        if (dy == 0 || dy < 0 && !parent.canScrollVertically(-1)) return false;
        if (immediate) parent.scrollBy(0, dy);
        else parent.smoothScrollBy(0, dy);
        return true;
    }

    /**
     * A TV keeps a screen's worth of rows above the list's edge laid out: the title over a row that focus comes back up
     * to is measured where it has to stand, and the top fade has content to dissolve. The focused card stays laid out wherever it is:
     * a key can focus one past the edge, and a layout before the scroll to it (a cover arrives) dropped it and its focus.
     */
    @Override
    protected void calculateExtraLayoutSpace(RecyclerView.State state, int[] extraLayoutSpace) {
        super.calculateExtraLayoutSpace(state, extraLayoutSpace);
        if (television) extraLayoutSpace[0] = Math.max(extraLayoutSpace[0], getHeight());
        View focused = getFocusedChild();
        if (focused == null) return;
        extraLayoutSpace[0] = Math.max(extraLayoutSpace[0], getPaddingTop() - getDecoratedTop(focused));
        extraLayoutSpace[1] = Math.max(extraLayoutSpace[1], getDecoratedBottom(focused) - (getHeight() - getPaddingBottom()));
    }

    /** The heading's height over a card in its section's first row, else 0. */
    private int headingOver(View child) {
        int start = rowStart(getPosition(child));
        if (start <= 0 || !heading.test(start - 1)) return 0;
        View head = findViewByPosition(start - 1);
        return head != null ? child.getTop() - head.getTop() : headingHeight();
    }

    /** How far the frame's bar covers the list from its top, and how far it fades out under that, in pixels. */
    void setBarFoot(int pixels, int fade) {
        barFoot = pixels;
        clear = pixels == 0 ? 0 : fade + ring;
    }

    /** Where the top of the focused card {@code child} rests on a TV. */
    private int keyline(RecyclerView parent, View child) {
        int top = parent.getPaddingTop(), reach = focusReach(child.getHeight(), focusScale, ring);
        int foot = parent.getHeight() - parent.getPaddingBottom() - child.getHeight();
        return Math.max(top + reach, Math.min(top + over(parent, child, reach), foot));
    }

    /** What stands between the list's top and that card where there is room: its section's title, or the fade and its ring. */
    private int over(RecyclerView parent, View child, int reach) {
        int start = rowStart(getPosition(child));
        if (start > 0 && heading.test(start - 1)) {
            View head = findViewByPosition(start - 1);
            int title = head != null ? child.getTop() - head.getTop() : headingHeight();
            if (title > 0) return title;
        }
        int fade = parent.isVerticalFadingEdgeEnabled() ? parent.getVerticalFadingEdgeLength() : 0;
        return fade + reach;
    }

    /** The height a laid-out section heading takes, or 0 when none is laid out. */
    private int headingHeight() {
        for (int i = 0; i < getChildCount(); i++) {
            View child = getChildAt(i);
            int position = getPosition(child);
            if (position >= 0 && heading.test(position)) return getDecoratedMeasuredHeight(child);
        }
        return 0;
    }

    /** How far past its top a card {@code height} tall reaches when focused: half its growth, then the gap and ring. */
    static int focusReach(int height, float scale, int ring) {
        return Math.round(height * Math.max(0f, scale - 1f) / 2f + ring * Math.max(1f, scale));
    }

    /** The first position on the grid row of {@code position}. */
    private int rowStart(int position) {
        SpanSizeLookup spans = getSpanSizeLookup();
        int row = spans.getSpanGroupIndex(position, getSpanCount());
        int start = position;
        while (start > 0 && spans.getSpanGroupIndex(start - 1, getSpanCount()) == row) start--;
        return start;
    }
}
