package com.limelight.ui;

import android.content.Context;
import android.graphics.Rect;
import android.util.AttributeSet;
import android.view.FocusFinder;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ScrollView;

import java.util.function.IntConsumer;

/**
 * The scroll of a page. What gets focus comes to stand in it with its ring, which the platform's own scroll cut at the edge. Where the
 * page runs under the frame's bars it stands between them, and focus on the page's first part brings back its start. Unlike Android's
 * scroll it takes the focus itself only where a remote or a pad has something to scroll and nothing to press.
 */
public final class PageScroll extends ScrollView {
    private int over, under, first;
    private boolean pane;
    /** What stays in view while the page gets another height, and how far under its head it stood; until the player scrolls. */
    private View held;
    private int heldAt;
    private boolean fromStart, keepFocus = true, placing;
    private final int reach;
    private IntConsumer listener;

    public PageScroll(Context context) {
        this(context, null);
    }

    public PageScroll(Context context, AttributeSet attrs) {
        super(context, attrs);
        FocusRing ring = new FocusRing(context);
        reach = (int) Math.ceil(ring.outset()) + Math.round(4 * getResources().getDisplayMetrics().density);
        setSmoothScrollingEnabled(!Motion.reduced(context));
    }

    /** What lies over the page at its top and foot, in pixels. */
    public void setCovered(int over, int under) {
        this.over = over;
        this.under = under;
    }

    /** In one half of a folded screen the page ends where the scroll does, and fades at the top, where no bar covers it. */
    public void setPane(boolean pane) {
        if (this.pane == pane) return;
        this.pane = pane;
        setVerticalFadingEdgeEnabled(pane);
        setFadingEdgeLength(Math.round(16 * getResources().getDisplayMetrics().density));
        clip();
    }

    /** How far under the page's head this part of it stands. */
    public int under(View part) {
        return in(part).top - getScrollY() - over;
    }

    private Rect in(View part) {
        Rect at = new Rect(0, 0, part.getWidth(), part.getHeight());
        offsetDescendantRectToMyCoords(part, at);
        return at;
    }

    /**
     * The page is getting another height or place. The control with the focus comes into view again, and without one {@code row}, which
     * stood {@code at} pixels under the head. A page that was at its start scrolls no further than it takes to show the row.
     */
    public void hold(View row, int at, boolean fromStart) {
        hold(row, at, fromStart, true);
    }

    /** With {@code keepFocus} off, {@code row} counts although something else on the page has the focus. Without a row nothing is held. */
    public void hold(View row, int at, boolean fromStart, boolean keepFocus) {
        held = row;
        heldAt = at;
        this.fromStart = fromStart;
        this.keepFocus = keepFocus;
    }

    private void showHeld() {
        View focused = keepFocus ? findFocus() : null;
        if (focused != null && focused != this) scrollBy(0, computeScrollDeltaToGetChildRectOnScreen(in(focused)));
        else if (!fromStart) scrollTo(0, Math.max(0, Math.min(in(held).top - heldAt - over, most())));
        else {
            scrollTo(0, 0);
            scrollBy(0, computeScrollDeltaToGetChildRectOnScreen(in(held)));
        }
    }

    private void clip() {
        setClipBounds(pane ? new Rect(0, 0, getWidth(), getHeight()) : null);
    }

    @Override
    protected void onSizeChanged(int w, int h, int oldw, int oldh) {
        // Android scrolls to the focus here. That is not the player's scroll, and one still on its way would leave what the layout shows.
        placing = held != null;
        setSmoothScrollingEnabled(false);
        super.onSizeChanged(w, h, oldw, oldh);
        setSmoothScrollingEnabled(!Motion.reduced(getContext()));
        placing = false;
        clip();
    }

    /** The foot stands under the frame's bar: a fade there would lie as a band over the page. */
    @Override
    protected float getBottomFadingEdgeStrength() {
        return pane ? 0f : super.getBottomFadingEdgeStrength();
    }

    /** The page's first part, the stage, ends here: its controls are shown with everything over them. */
    public void setFirst(int pixels) {
        first = pixels;
    }

    /** Hears how far the page has scrolled, in pixels. */
    public void setOnScrolled(IntConsumer listener) {
        this.listener = listener;
    }

    /** How far the page can scroll, in pixels. */
    private int most() {
        return getChildCount() == 0 ? 0 : Math.max(0, getChildAt(0).getHeight() - (getHeight() - getPaddingTop() - getPaddingBottom()));
    }

    /**
     * After a layout Android gives the focus back by itself, to the stage's button, and scrolls up to it. That is not the player's move:
     * what is held stays in sight.
     */
    @Override
    @androidx.annotation.RequiresApi(26)
    public boolean restoreDefaultFocus() {
        if (held == null) return super.restoreDefaultFocus();
        boolean before = placing;
        placing = true;
        setSmoothScrollingEnabled(false);
        boolean found = super.restoreDefaultFocus();
        showHeld();
        setSmoothScrollingEnabled(!Motion.reduced(getContext()));
        placing = before;
        return found;
    }

    @Override
    protected void onLayout(boolean changed, int l, int t, int r, int b) {
        placing = held != null && held.getRootView() == getRootView();
        if (placing) setSmoothScrollingEnabled(false);
        super.onLayout(changed, l, t, r, b);
        if (placing) {
            showHeld();
            setSmoothScrollingEnabled(!Motion.reduced(getContext()));
        }
        placing = false;
        // It had the focus while nothing in sight could be pressed. What has come into sight since takes it over.
        if (isFocused() && (held == null || keepFocus)) requestFocus(FOCUS_DOWN);
        // Android makes a scroll focusable whatever its layout says: around words that all show, a stop with a grey box (nightjar#448).
        setFocusable(most() > 0);
    }

    @Override
    protected void onScrollChanged(int l, int t, int oldl, int oldt) {
        super.onScrollChanged(l, t, oldl, oldt);
        if (!placing) held = null;
        if (listener != null) listener.accept(Math.max(0, t));
    }

    /**
     * Down leads to what lies below. While the page scrolls on to its foot, the last control keeps the focus and goes out at the top. It
     * then stands higher than the page's head, and Android took the way back up there for what comes next: Down jumped to the top.
     */
    @Override
    public View focusSearch(View focused, int direction) {
        View next = super.focusSearch(focused, direction);
        if (direction != FOCUS_DOWN || focused == this || next == null || SubPageFocus.within(this, next)) return next;
        int[] page = new int[2], found = new int[2];
        getLocationInWindow(page);
        next.getLocationInWindow(found);
        if (found[1] + next.getHeight() > page[1] + over) return next;
        // On from what shows of the page: a bar over its foot ends where the page does and would not lie below the whole of it.
        ViewGroup root = (ViewGroup) getRootView();
        Rect shown = new Rect(getScrollX(), getScrollY() + over, getScrollX() + getWidth(), getScrollY() + getHeight() - under);
        root.offsetDescendantRectToMyCoords(this, shown);
        return FocusFinder.getInstance().findNextFocusFromRect(root, shown, direction);
    }

    @Override
    protected int computeScrollDeltaToGetChildRectOnScreen(Rect rect) {
        if (getChildCount() == 0) return 0;
        int from = getScrollY(), foot = getHeight() - under, to = from;
        if (rect.bottom + reach <= Math.min(first, foot)) {
            to = 0;
        } else {
            if (rect.bottom + reach > from + foot) to = rect.bottom + reach - foot;
            if (rect.top - reach < to + over) to = rect.top - reach - over;
        }
        return Math.max(0, Math.min(to, most())) - from;
    }
}
