/**
 * Where the Control Center stands in its window ({@link ControlCenterDock}): the first page along the bottom, in one row, in a phone's
 * rails or in the bar under an upright phone's picture ({@link ControlCenterLine}), and what More opens as nightjar-policy's
 * {@code control_center::placement} says, a dock at the end edge on everything wide and a sheet at the bottom on an upright phone.
 * Opened with the round button over the stream, all of it drops down from that button instead ({@link #dropFrom}), but on a phone.
 * It keeps the panel clear of the system bars and a cutout, paints nothing over the game around it, closes on a tap beside what the
 * panel stands on, and on the sheet follows a finger: a drag down from the header or the footer, or one the page hands over once it is
 * scrolled to its top, moves the sheet and past a threshold closes it; a swipe across the page steps to the next module.
 */
package com.limelight.ui;

import android.animation.Animator;
import android.animation.AnimatorListenerAdapter;
import android.animation.ValueAnimator;
import android.content.Context;
import android.graphics.Rect;
import android.graphics.RectF;
import android.view.MotionEvent;
import android.view.VelocityTracker;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.ViewGroup;

import androidx.core.graphics.Insets;
import androidx.core.view.NestedScrollingParent2;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;

import com.google.android.material.slider.Slider;
import com.limelight.R;

final class ControlCenterFrame extends ViewGroup implements NestedScrollingParent2 {
    /** What the frame tells the Control Center. */
    interface Listener {
        /** A tap beside the panel. */
        void onOutsideTap();

        /** The sheet was dragged or flung off the screen. */
        void onDraggedAway();

        /** A swipe across the page: to the next module, or to the one before. */
        void onSwipe(boolean forward);

        /** The panel stands where it rests, at its size: its surfaces and what lies under them follow. */
        void onPanelLaidOut();

        /** A finger or the settling moved the panel as it is, a frame at a time: what lies under it follows. */
        void onPanelMoved();

        /** Whether the panel has something there, in its own pixels: between the first page's surfaces it has only the game. */
        boolean onSurface(float x, float y);

        /** What the system bars and a cutout keep has changed: the first page has another room. */
        void onInsets();

        /** The window has another size: the placement may be another now. */
        void onResized(int width, int height);
    }

    /** Where the panel stands. */
    enum Place {
        /** Along the bottom, as high as its row. */
        ROW,
        /** From side to side and nearly from top to bottom: rails and what is between them. */
        RAILS,
        /** Under an upright phone's picture, as high as its rows; it follows a finger as the sheet does. */
        STACK,
        /** The same rows in a wide window with no room for one, in the middle, or at the round button: no wider than a hand. */
        CARD,
        /** The modules, as high as their grid: at the end edge or on the sheet. */
        GRID,
        /** A module's page or one under it: the dock from top to bottom, or the sheet at its steady height. */
        PAGE
    }

    /** The widest a {@link Place#CARD} gets. */
    private static final int CARD_DP = 480;
    /** The share of the window's height the sheet takes, whatever its page holds: it does not jump between modules. */
    private static final float SHEET_SHARE = 0.64f;
    /** Very large type gets this much more room, at most. */
    private static final float MOST_TYPE_ROOM = 1.3f;

    private final View panel;
    private final Listener listener;
    private final Rect insets = new Rect();
    private final int slop, margin, dockSide, dockEnds, foot, least, topGap, dismissAt, flingAway, ring;
    private final float typeRoom;
    private final long settleMs;
    private final int[] at = new int[2], mine = new int[2];
    private boolean sheet, compact;
    private Place place = Place.PAGE;
    private View page;
    // The sheet's way down from where it rests, in pixels.
    private float offset;
    private ValueAnimator settle;
    private boolean gone;
    private VelocityTracker velocity;
    // The round button the panel drops from, where it was last seen in this window, and where the panel stands for that.
    private View button;
    private final RectF buttonAt = new RectF(), droppedAt = new RectF();
    private ControlCenterModel.Dropdown dropped, measuredFor;
    private int droppedWidth, droppedHeight;
    // The stream was laid out anew: the button finds its place in it first, and the panel follows.
    private final OnLayoutChangeListener streamLaidOut = (v, l, t, r, b, ol, ot, or, ob) -> post(this::requestLayout);
    // The stream's view that has the listener. The button may be gone from here, or from there, when it is taken off again.
    private View followed;
    private float downX, downY, lastY;
    private boolean downOutside, downOnPage, downInPage, dragging, swiping, nested;

    ControlCenterFrame(Context context, View panel, Listener listener) {
        super(context);
        this.panel = panel;
        this.listener = listener;
        android.content.res.Resources res = context.getResources();
        slop = ViewConfiguration.get(context).getScaledTouchSlop();
        margin = res.getDimensionPixelSize(R.dimen.control_center_margin);
        dockSide = res.getDimensionPixelSize(R.dimen.control_center_dock_side);
        dockEnds = res.getDimensionPixelSize(R.dimen.control_center_dock_ends);
        foot = res.getDimensionPixelSize(R.dimen.control_center_sheet_foot);
        typeRoom = Math.max(1f, Math.min(MOST_TYPE_ROOM, res.getConfiguration().fontScale));
        least = Math.round(res.getDimensionPixelSize(R.dimen.control_center_sheet_least) * typeRoom);
        topGap = res.getDimensionPixelSize(R.dimen.control_center_sheet_top_gap);
        dismissAt = res.getDimensionPixelSize(R.dimen.control_center_sheet_dismiss);
        flingAway = Math.round(1200 * res.getDisplayMetrics().density);
        // What the first page keeps around itself for a focus ring lies outside its surfaces: it stands this much further out.
        ring = Math.round(8 * res.getDisplayMetrics().density);
        settleMs = Motion.reduced(context) ? 0 : res.getInteger(R.integer.motion_base);
        setClipChildren(false);
        addView(panel);
        ViewCompat.setOnApplyWindowInsetsListener(this, (view, windowInsets) -> {
            Insets bars = windowInsets.getInsets(WindowInsetsCompat.Type.systemBars() | WindowInsetsCompat.Type.displayCutout());
            setInsets(bars.left, bars.top, bars.right, bars.bottom);
            return windowInsets;
        });
    }

    /** What the window keeps for the system bars and a cutout: the panel stays clear of it. */
    void setInsets(int left, int top, int right, int bottom) {
        if (insets.left == left && insets.top == top && insets.right == right && insets.bottom == bottom) return;
        insets.set(left, top, right, bottom);
        dropped = null;
        listener.onInsets();
        requestLayout();
    }

    Rect insets() {
        return insets;
    }

    /** The round button over the stream opened the Control Center: the panel drops from it. Null puts it in its usual place. */
    void dropFrom(View button) {
        this.button = button;
        dropped = null;
        if (isAttachedToWindow()) follow(button);
        requestLayout();
    }

    // The stream is in another window and outlives this one, so it keeps the listener no longer than this is shown and needs it.
    private void follow(View button) {
        View stream = button != null && button.getParent() instanceof View parent ? parent : null;
        if (stream == followed) return;
        if (followed != null) followed.removeOnLayoutChangeListener(streamLaidOut);
        if (stream != null) stream.addOnLayoutChangeListener(streamLaidOut);
        followed = stream;
    }

    @Override
    protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        follow(button);
    }

    // The button is in the stream's window. Switched off from the menu, it leaves the panel where it is.
    private void findButton() {
        if (!button.isShown() || button.getWidth() == 0) return;
        getLocationOnScreen(mine);
        button.getLocationOnScreen(at);
        float left = at[0] - mine[0], top = at[1] - mine[1];
        buttonAt.set(left, top, left + button.getWidth(), top + button.getHeight());
    }

    /** Whether the panel drops from the round button. */
    boolean drops() {
        return button != null;
    }

    /** Where it does in a window of this size; null where it stands in its usual place. */
    ControlCenterModel.Dropdown dropdown(int width, int height) {
        if (button == null) return null;
        findButton();
        if (buttonAt.isEmpty()) return null;
        if (dropped == null || droppedWidth != width || droppedHeight != height || !droppedAt.equals(buttonAt)) {
            RectF room = new RectF(insets.left + dockSide, insets.top + dockEnds,
                    width - insets.right - dockSide, height - insets.bottom - dockEnds);
            droppedAt.set(buttonAt);
            dropped = ControlCenterModel.dropdown(room, buttonAt, dockWidth(width), getResources().getDisplayMetrics().density);
            droppedWidth = width;
            droppedHeight = height;
        }
        return dropped;
    }

    // Above the gesture bar, and never closer to the edge than the design's foot.
    private int sheetFoot() {
        return Math.max(foot, insets.bottom + margin);
    }

    /**
     * On an upright phone's sheet or in a wide window, {@code compact} at a handheld's and a TV's width of the dock. {@code page} is the
     * part of the panel that scrolls.
     */
    void place(Place place, boolean sheet, boolean compact, View page) {
        this.place = place;
        this.sheet = sheet;
        this.compact = compact;
        this.page = page;
        cancelSettle();
        offset = 0;
        gone = false;
        panel.setTranslationY(0);
        requestLayout();
    }

    boolean sheet() {
        return sheet;
    }

    Place place() {
        return place;
    }

    // The first page and the modules leave the game in view. A module's page keeps a steady height while stepping to the next.
    private int panelHeight(int maximum) {
        return MeasureSpec.makeMeasureSpec(Math.max(0, maximum), place == Place.PAGE ? MeasureSpec.EXACTLY : MeasureSpec.AT_MOST);
    }

    /** The room a first page has across a window this wide, inside its own surfaces' edges. */
    int lineWidth(Place place, int width) {
        int free = width - insets.left - insets.right;
        switch (place) {
            case RAILS: return free;
            case STACK: return free - 2 * margin;
            // At the round button as wide as the pages behind it.
            case CARD: if (button != null) return dockWidth(width);
                return Math.min(Math.round(typeRoom * CARD_DP * getResources().getDisplayMetrics().density), free - 2 * dockSide);
            default: return free - 2 * dockSide;
        }
    }

    /** And from top to bottom. */
    int lineHeight(Place place, int width, int height) {
        int free = height - insets.top - insets.bottom;
        ControlCenterModel.Dropdown from = place == Place.CARD ? dropdown(width, height) : null;
        if (from != null) return (int) from.area.height();
        return place == Place.STACK ? height - insets.top - topGap - sheetFoot() : free - 2 * dockEnds;
    }

    /** How far over the window's bottom edge the first page ends. */
    int lineFoot(Place place) {
        return place == Place.STACK ? sheetFoot() : insets.bottom + dockEnds;
    }

    private boolean firstPage() {
        return place != Place.GRID && place != Place.PAGE;
    }

    /** How far the sheet is dragged down now, in pixels. */
    float offset() {
        return offset;
    }

    private static int exactly(int size) {
        return MeasureSpec.makeMeasureSpec(Math.max(0, size), MeasureSpec.EXACTLY);
    }

    /** The dock's width in a window this wide: the token's, more for large type, or what the window leaves. */
    int dockWidth(int width) {
        int wanted = Math.round(typeRoom * getResources().getDimensionPixelSize(
                compact ? R.dimen.nj_size_control_center_width_compact : R.dimen.control_center_width));
        return Math.min(wanted, width - insets.left - insets.right - dockSide * 2);
    }

    @Override
    protected void onMeasure(int widthSpec, int heightSpec) {
        int width = MeasureSpec.getSize(widthSpec), height = MeasureSpec.getSize(heightSpec);
        setMeasuredDimension(width, height);
        measuredFor = dropdown(width, height);
        if (firstPage()) {
            // A stack paints its panel to the edge; the others stand on surfaces of their own inside it.
            int around = place == Place.ROW || place == Place.RAILS ? 2 * ring : 0, tall = lineHeight(place, width, height) + around;
            panel.measure(exactly(lineWidth(place, width) + around), MeasureSpec.makeMeasureSpec(Math.max(0, tall),
                    place == Place.RAILS ? MeasureSpec.EXACTLY : MeasureSpec.AT_MOST));
        } else if (sheet) {
            int room = height - insets.top - topGap - sheetFoot();
            int tall = Math.max(least, Math.round(height * SHEET_SHARE));
            panel.measure(exactly(width - insets.left - insets.right - margin * 2), panelHeight(Math.min(room, tall)));
        } else {
            ControlCenterModel.Dropdown from = measuredFor;
            int tall = from != null ? (int) from.area.height() : height - insets.top - insets.bottom - dockEnds * 2;
            // On an upright phone a page leaves some of the game in view, as the sheet does.
            if (from != null && height > width) tall = Math.min(tall, Math.max(least, Math.round(height * SHEET_SHARE)));
            panel.measure(exactly(dockWidth(width)), panelHeight(tall));
        }
    }

    @Override
    protected void onLayout(boolean changed, int l, int t, int r, int b) {
        int width = r - l, height = b - t;
        int wide = panel.getMeasuredWidth(), tall = panel.getMeasuredHeight();
        ControlCenterModel.Dropdown from = dropdown(width, height);
        // Where this window is on the screen is known only now; where that moved the button, the panel's size may differ too.
        if (from != measuredFor) post(this::requestLayout);
        if (from != null) {
            int left = Math.round(from.left(wide)), top = Math.round(from.top(tall));
            panel.layout(left, top, left + wide, top + tall);
        } else if (firstPage()) {
            int free = width - insets.left - insets.right, left = insets.left + (free - wide) / 2;
            int foot = height - lineFoot(place) + (place == Place.ROW || place == Place.RAILS ? ring : 0);
            panel.layout(left, foot - tall, left + wide, foot);
        } else if (sheet) {
            int foot = height - sheetFoot();
            panel.layout(insets.left + margin, foot - tall, insets.left + margin + wide, foot);
        } else {
            boolean rtl = getLayoutDirection() == LAYOUT_DIRECTION_RTL;
            int left = rtl ? insets.left + dockSide : width - insets.right - dockSide - wide;
            // The modules' grid stands at the bottom, where the row it was opened from is.
            int foot = height - insets.bottom - dockEnds;
            panel.layout(left, foot - tall, left + wide, foot);
        }
        listener.onPanelLaidOut();
    }

    @Override
    protected void onSizeChanged(int w, int h, int oldW, int oldH) {
        super.onSizeChanged(w, h, oldW, oldH);
        if (oldW != 0 || oldH != 0) listener.onResized(w, h);
    }

    private boolean inPanel(float x, float y) {
        return x >= panel.getLeft() && x < panel.getRight() && y >= panel.getTop() + offset && y < panel.getBottom() + offset
                && listener.onSurface(x - panel.getLeft(), y - panel.getTop() - offset);
    }

    private boolean inside(View view, float x, float y) {
        if (view == null || !view.isShown()) return false;
        getLocationInWindow(mine);
        view.getLocationInWindow(at);
        float wx = x + mine[0], wy = y + mine[1];
        return wx >= at[0] && wx < at[0] + view.getWidth() && wy >= at[1] && wy < at[1] + view.getHeight();
    }

    // A slider's own drag is sideways: a finger that starts on one never steps to another module.
    private boolean onSlider(View view, float x, float y) {
        if (view.getVisibility() != VISIBLE) return false;
        if (view instanceof Slider) return inside(view, x, y);
        if (view instanceof ViewGroup group) {
            for (int i = 0; i < group.getChildCount(); i++) if (onSlider(group.getChildAt(i), x, y)) return true;
        }
        return false;
    }

    private void track(MotionEvent event) {
        if (velocity == null) velocity = VelocityTracker.obtain();
        velocity.addMovement(event);
    }

    private void down(MotionEvent event) {
        downX = event.getX();
        downY = lastY = event.getY();
        downOutside = !inPanel(downX, downY);
        downInPage = !downOutside && inside(page, downX, downY);
        downOnPage = downInPage && !onSlider(panel, downX, downY);
        dragging = swiping = false;
        cancelSettle();
        if (velocity != null) velocity.clear();
        track(event);
    }

    // Whether the finger's move became the sheet's drag or the page's swipe.
    private boolean claims(MotionEvent event) {
        if (downOutside || dragging || swiping) return dragging || swiping;
        float dx = event.getX() - downX, dy = event.getY() - downY;
        // A drag that starts in the page is the page's own scroll, which hands over what it cannot use (onNestedScroll).
        if (sheet && !downInPage && dy > slop && Math.abs(dy) > Math.abs(dx)) {
            dragging = true;
            lastY = event.getY();
        } else if (downOnPage && Math.abs(dx) > slop * 2 && Math.abs(dx) > Math.abs(dy) * 2) {
            swiping = true;
        }
        return dragging || swiping;
    }

    @Override
    public boolean onInterceptTouchEvent(MotionEvent event) {
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
                down(event);
                return downOutside;
            case MotionEvent.ACTION_MOVE:
                track(event);
                return downOutside || claims(event);
            default:
                return false;
        }
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
                // No child took it: beside the panel, or on a part of it with nothing to press.
                if (!dragging && !swiping && event.getX() == downX && event.getY() == downY) return true;
                down(event);
                return true;
            case MotionEvent.ACTION_MOVE:
                track(event);
                if (claims(event) && dragging) {
                    dragBy(event.getY() - lastY);
                    lastY = event.getY();
                }
                return true;
            case MotionEvent.ACTION_UP:
                track(event);
                if (dragging) {
                    velocity.computeCurrentVelocity(1000);
                    release(velocity.getYVelocity());
                } else if (swiping) {
                    boolean towardStart = event.getX() < downX;
                    listener.onSwipe(towardStart != (getLayoutDirection() == LAYOUT_DIRECTION_RTL));
                } else if (downOutside && !inPanel(event.getX(), event.getY())
                        && Math.abs(event.getX() - downX) <= slop && Math.abs(event.getY() - downY) <= slop) {
                    listener.onOutsideTap();
                }
                dragging = swiping = false;
                return true;
            case MotionEvent.ACTION_CANCEL:
                if (dragging) release(0);
                dragging = swiping = false;
                return true;
            default:
                return true;
        }
    }

    /** Moves the sheet with a finger: down by {@code dy} pixels, or back up, never above where it rests. */
    void dragBy(float dy) {
        if (!sheet || gone) return;
        cancelSettle();
        moveTo(Math.max(0f, offset + dy));
    }

    private void moveTo(float to) {
        if (to == offset) return;
        offset = to;
        panel.setTranslationY(to);
        listener.onPanelMoved();
    }

    /**
     * The finger let go at {@code velocityY} pixels a second, down being positive: past the threshold or flung down the
     * sheet leaves and the Control Center closes; else it returns to where it rests.
     */
    void release(float velocityY) {
        if (!sheet || gone) return;
        boolean away = velocityY > flingAway || (offset > dismissAt && velocityY > -flingAway);
        if (!away && offset == 0f) return;
        float to = away ? getHeight() - panel.getTop() : 0f;
        if (away) gone = true;
        cancelSettle();
        if (settleMs <= 0 || to == offset) {
            moveTo(to);
            if (away) listener.onDraggedAway();
            return;
        }
        settle = ValueAnimator.ofFloat(offset, to);
        settle.setDuration(settleMs);
        settle.addUpdateListener(animation -> moveTo((float) animation.getAnimatedValue()));
        settle.addListener(new AnimatorListenerAdapter() {
            private boolean cancelled;

            @Override public void onAnimationCancel(Animator animation) {
                cancelled = true;
            }

            @Override public void onAnimationEnd(Animator animation) {
                settle = null;
                if (away && !cancelled) listener.onDraggedAway();
            }
        });
        settle.start();
    }

    private void cancelSettle() {
        if (settle == null) return;
        ValueAnimator running = settle;
        settle = null;
        running.cancel();
    }

    @Override
    protected void onDetachedFromWindow() {
        follow(null);
        cancelSettle();
        if (velocity != null) {
            velocity.recycle();
            velocity = null;
        }
        super.onDetachedFromWindow();
    }

    // The page's scroll hands over what it cannot use: at its top, a finger still pulling down moves the sheet.

    @Override
    public boolean onStartNestedScroll(View child, View target, int axes, int type) {
        return sheet && !gone && type == ViewCompat.TYPE_TOUCH && (axes & ViewCompat.SCROLL_AXIS_VERTICAL) != 0;
    }

    @Override
    public void onNestedScrollAccepted(View child, View target, int axes, int type) {
        cancelSettle();
        nested = true;
    }

    @Override
    public void onStopNestedScroll(View target, int type) {
        if (!nested) return;
        nested = false;
        if (offset > 0f && settle == null) release(0);
    }

    @Override
    public void onNestedScroll(View target, int dxConsumed, int dyConsumed, int dxUnconsumed, int dyUnconsumed, int type) {
        if (nested && dyUnconsumed < 0) dragBy(-dyUnconsumed);
    }

    @Override
    public void onNestedPreScroll(View target, int dx, int dy, int[] consumed, int type) {
        // On its way back up the sheet takes the finger's move before the page scrolls again.
        if (!nested || offset <= 0f || dy <= 0) return;
        int take = (int) Math.min(dy, offset);
        dragBy(-take);
        consumed[1] = take;
    }

    @Override
    public boolean onNestedPreFling(View target, float velocityX, float velocityY) {
        if (offset <= 0f) return false;
        // A scroll's fling counts up for a finger moving up.
        release(-velocityY);
        return true;
    }
}
