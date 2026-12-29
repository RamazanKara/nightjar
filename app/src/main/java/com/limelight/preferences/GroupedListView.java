package com.limelight.preferences;

import android.content.Context;
import android.database.DataSetObserver;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Rect;
import android.graphics.RectF;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.DrawableWrapper;
import android.graphics.drawable.GradientDrawable;
import android.preference.Preference;
import android.preference.PreferenceCategory;
import android.view.MotionEvent;
import android.view.View;
import android.widget.ListAdapter;
import android.widget.ListView;

import com.google.android.material.color.MaterialColors;
import com.limelight.R;
import com.limelight.ui.AppTheme;

/**
 * A preference list whose rows stand in groups: one flat surface behind each run of rows, a hairline between two rows that starts at
 * their text, and the surface's own corners for the press, the pointer's lift and the focus ring of a group's first and last row.
 * A surface is one opaque draw: no nested blur, no layer. {@link com.limelight.ui.RowGroup} is the same look outside a list.
 */
public final class GroupedListView extends ListView {
    /** A row's place in its group, the level of the selector's drawables (settings_row_ring, settings_row_lift). */
    static final int INSIDE = 0, FIRST = 1, LAST = 2, ON_CANVAS = 4;

    private final Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint rim = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint hairline = new Paint();
    private final GradientDrawable lift = new GradientDrawable();
    private final RectF box = new RectF();
    private final float radius;
    private final float inset;
    private final int line;
    private int hovered = INVALID_POSITION;
    private boolean plain;
    private boolean bottomFade;
    private int ringedAt = INVALID_POSITION;
    private boolean rowsChanged;
    private boolean holding;
    private java.util.function.BooleanSupplier onUp;
    private final RowMotion motion = new RowMotion(this);
    private final DataSetObserver rows = new DataSetObserver() {
        @Override
        public void onChanged() {
            rowsChanged = true;
            motion.changed();
        }

        @Override
        public void onInvalidated() {
            motion.reset();
        }
    };

    GroupedListView(Context context) {
        super(context);
        setId(android.R.id.list);
        radius = getResources().getDimension(R.dimen.nj_radius_group);
        inset = getResources().getDimension(R.dimen.settings_row_inset);
        float density = getResources().getDisplayMetrics().density;
        line = Math.max(1, Math.round(density));
        fill.setColor(MaterialColors.getColor(this, R.attr.glassGroupFill));
        rim.setStyle(Paint.Style.STROKE);
        rim.setStrokeWidth(AppTheme.isHighContrast(context) ? getResources().getDimension(R.dimen.nj_glass_chrome_solid_rim_width) : Math.max(1f, density));
        rim.setColor(MaterialColors.getColor(this, R.attr.glassGroupRim));
        hairline.setColor(MaterialColors.getColor(this, R.attr.glassSeparator));
        lift.setColor(MaterialColors.getColor(this, R.attr.glassHover));
        // A row's ring stands outside it: the list draws it over the gap between two rows.
        setClipChildren(false);
        // A long press opens the row's explanation, whose first sentence is its muted line.
        setOnItemLongClickListener((list, row, position, id) -> {
            Object help = row.getTag(R.id.preference_help);
            if (help instanceof Runnable) ((Runnable) help).run();
            return help instanceof Runnable;
        });
        // Scrolled, the rows fade out at the top as they do into the page's foot, not cut off under the title (#61).
        setVerticalFadingEdgeEnabled(true);
        setFadingEdgeLength(getResources().getDimensionPixelSize(R.dimen.settings_top_fade));
    }

    /** Set again while a layout waits, even the same padding makes the platform put the rows back where they were before it. */
    @Override
    public void setPadding(int left, int top, int right, int bottom) {
        if (left == getPaddingLeft() && top == getPaddingTop() && right == getPaddingRight() && bottom == getPaddingBottom()) return;
        super.setPadding(left, top, right, bottom);
    }

    /**
     * Keeps the controller card and the focus in it where they are while the rows below change. The platform cannot select a
     * header: it selects the first row instead, puts that where the card was, and takes the focus itself.
     */
    @Override
    protected void layoutChildren() {
        View card = isInTouchMode() ? null : getFocusedChild();
        View focused = card instanceof com.limelight.ui.ControllerStudioCardView ? card.findFocus() : null;
        int first = focused != null && rowsChanged ? StreamSettingsFragment.firstRow(this) : INVALID_POSITION;
        rowsChanged = false;
        if (first != INVALID_POSITION) {
            int top = card.getBottom() + getDividerHeight() - getListPaddingTop();
            for (int i = 1; i < first; i++) top += StreamSettingsFragment.rowHeight(this, i);
            holding = true;
            setSelectionFromTop(first, top);
            holding = false;
        }
        super.layoutChildren();
        if (focused != null && !focused.isFocused()) focused.requestFocus();
    }

    /** Not for the place {@link #layoutChildren} asks for: that layout is already running. */
    @Override
    public void requestLayout() {
        if (!holding) super.requestLayout();
    }

    /** Asked first for Up on a row. A key listener would not do: the preference fragment sets its own. */
    void setOnUp(java.util.function.BooleanSupplier onUp) {
        this.onUp = onUp;
    }

    /** The controller card moves the focus among its own controls; the list would jump to another row of them. */
    @Override
    public boolean onKeyDown(int keyCode, android.view.KeyEvent event) {
        boolean sideways = keyCode == android.view.KeyEvent.KEYCODE_DPAD_LEFT || keyCode == android.view.KeyEvent.KEYCODE_DPAD_RIGHT;
        if (sideways && getFocusedChild() instanceof com.limelight.ui.ControllerStudioCardView) return false;
        if (keyCode == android.view.KeyEvent.KEYCODE_DPAD_UP && event.hasNoModifiers() && isFocused() && onUp != null && onUp.getAsBoolean()) return true;
        return super.onKeyDown(keyCode, event);
    }

    /** The platform draws the press and the ring where their row was laid out: they go with it while it moves. */
    @Override
    public void setSelector(Drawable selector) {
        super.setSelector(selector == null ? null : new DrawableWrapper(selector) {
            @Override
            public void draw(Canvas canvas) {
                float shift = shiftAt(getBounds().centerY());
                canvas.translate(0f, shift);
                super.draw(canvas);
                canvas.translate(0f, -shift);
            }

            @Override
            public Drawable getCurrent() {
                return selector.getCurrent();
            }

            @Override
            public ConstantState getConstantState() {
                return selector.getConstantState();
            }
        });
    }

    /** How far the row laid out at {@code y} is from there. */
    float shiftAt(int y) {
        for (int i = 0; i < getChildCount(); i++) {
            View row = getChildAt(i);
            if (y >= row.getTop() && y < row.getBottom()) return row.getTranslationY();
        }
        return 0f;
    }

    @Override
    public void setAdapter(ListAdapter adapter) {
        // The platform's constructor may come here before the fields exist.
        if (motion != null && getAdapter() != null) getAdapter().unregisterDataSetObserver(rows);
        super.setAdapter(adapter);
        if (motion == null) return;
        if (adapter != null) getAdapter().registerDataSetObserver(rows);
        motion.reset();
    }

    @Override
    protected void onDetachedFromWindow() {
        motion.stop();
        super.onDetachedFromWindow();
    }

    /** Rows straight on the canvas, without surfaces and lines: the sections beside a wide page. */
    void setPlain() {
        plain = true;
        setDividerHeight(getResources().getDimensionPixelSize(R.dimen.space_xs));
        invalidate();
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

    /** The platform leaves a row taller than a third of the list where it is, once a part of it shows: its ring stood in the fade. */
    @Override
    public int getMaxScrollAmount() {
        return Math.max(super.getMaxScrollAmount(), getHeight() - 2 * getVerticalFadingEdgeLength());
    }

    /** The same for a button inside the first row, which the platform brings in without its ring. */
    @Override
    public void requestChildFocus(View child, View focused) {
        super.requestChildFocus(child, focused);
        if (isInTouchMode()) return;
        post(() -> {
            if (findFocus() != focused || focused == this) return;
            Rect at = new Rect(0, 0, focused.getWidth(), focused.getHeight());
            offsetDescendantRectToMyCoords(focused, at);
            int over = at.top - getListPaddingTop() - getVerticalFadingEdgeLength();
            if (over < 0 && canScrollList(-1)) scrollListBy(over);
        });
    }

    /**
     * Brings the row keys are on in with its ring, clear of the fade. The platform's own move does not count the ring, and
     * coming from touch it selects a row where it stands.
     */
    private void clearRing() {
        View row = getSelectedView();
        if (row == null || isInTouchMode()) return;
        int reach = com.limelight.ui.PageMetrics.ringReach(getContext());
        int fade = getVerticalFadingEdgeLength();
        int above = row.getTop() - reach - getListPaddingTop() - fade;
        int below = row.getBottom() + reach + (bottomFade ? fade : 0) - getHeight();
        if (above < 0) {
            if (canScrollList(-1)) scrollListBy(above);
        } else if (below > 0 && canScrollList(1)) {
            scrollListBy(Math.min(below, above));
        }
    }

    /** The group draws its own hairlines; PreferenceFragment sets the theme's full-width divider after onCreateView. */
    @Override
    public void setDivider(Drawable divider) {
        super.setDivider(null);
        if (plain) setDividerHeight(getResources().getDimensionPixelSize(R.dimen.space_xs));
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

    /** The list of a page under Settings (a PC, Profiles): {@link #adopt} with the page's selector, whose inset is the side margin, and room for the first and last ring. */
    public static ListView adoptPage(View root) {
        ListView list = adopt(root);
        com.limelight.ui.UiNavigation.bindPreferencesWhenReady(list);
        list.setDivider(null);
        list.setSelector(R.drawable.settings_row_focus);
        list.setPadding(0, list.getResources().getDimensionPixelSize(R.dimen.space_s), 0, list.getResources().getDimensionPixelSize(R.dimen.space_xl));
        list.setClipToPadding(false);
        return list;
    }

    /** Whether the row at this position stands in a group. */
    private boolean grouped(int position) {
        if (position < 0 || position >= getCount()) return false;
        Object item = getItemAtPosition(position);
        return item instanceof Preference && !(item instanceof PreferenceCategory);
    }

    /** Where the row at {@code position} stands in its group. On the canvas every row has a control's corners. */
    int placeOf(int position) {
        if (plain) return ON_CANVAS;
        return (grouped(position - 1) ? 0 : FIRST) | (grouped(position + 1) ? 0 : LAST);
    }

    /** The row under a finger, or else the one the D-pad is on. */
    private int activeRow() {
        for (int i = 0; i < getChildCount(); i++) {
            if (getChildAt(i).isPressed()) return getFirstVisiblePosition() + i;
        }
        return getSelectedItemPosition();
    }

    @Override
    protected void dispatchDraw(Canvas canvas) {
        int first = getFirstVisiblePosition();
        int count = getChildCount();
        int start = -1;
        for (int i = 0; !plain && i <= count; i++) {
            boolean row = i < count && grouped(first + i);
            if (row && start < 0) start = i;
            if (!row && start >= 0) {
                drawGroup(canvas, first, start, i - 1);
                start = -1;
            }
        }
        View over = plain ? getChildAt(hovered - first) : null;
        if (over != null) drawLift(canvas, over, ON_CANVAS);
        Drawable selector = getSelector();
        int active = activeRow();
        if (selector != null && active >= 0) selector.setLevel(placeOf(active));
        int keyed = isInTouchMode() || !hasFocus() ? INVALID_POSITION : getSelectedItemPosition();
        if (keyed != ringedAt) {
            ringedAt = keyed;
            if (keyed != INVALID_POSITION) post(this::clearRing);
        }
        super.dispatchDraw(canvas);
        motion.draw(canvas);
    }

    private void drawGroup(Canvas canvas, int first, int from, int to) {
        View top = getChildAt(from);
        View bottom = getChildAt(to);
        // A group running past the list's edge keeps its corners out of sight.
        // A row cut at the edge, or dropped there while scrolling, never closes the card on screen.
        float y0 = grouped(first + from - 1) ? Math.min(top.getTop(), 0) - radius * 2 : top.getTop() + edgeShift(from - 1, from, first + from == 0);
        float y1 = grouped(first + to + 1) ? Math.max(bottom.getBottom(), getHeight()) + radius * 2 : bottom.getBottom() + edgeShift(to + 1, to, first + to == getCount() - 1);
        box.set(top.getLeft(), y0, top.getRight(), y1);
        canvas.drawRoundRect(box, radius, radius, fill);
        if (rim.getColor() >>> 24 != 0) {
            float half = rim.getStrokeWidth() / 2;
            box.inset(half, half);
            canvas.drawRoundRect(box, radius - half, radius - half, rim);
        }
        boolean rtl = getLayoutDirection() == LAYOUT_DIRECTION_RTL;
        for (int i = from; i <= to; i++) {
            View row = getChildAt(i);
            if (first + i == hovered && row.isEnabled()) drawLift(canvas, row, placeOf(first + i));
            if (i == from) continue;
            float words = wordsStart(row);
            canvas.drawRect(rtl ? row.getLeft() : row.getLeft() + words, row.getY(),
                    rtl ? row.getRight() - words : row.getRight(), row.getY() + line, hairline);
        }
    }

    /**
     * How far a group's edge is from its place while rows move: it goes with the row beyond it, so the surface grows and shrinks
     * around the rows that come and go. At the list's own end there is none, and the edge follows what the list shows there.
     */
    private float edgeShift(int beyond, int own, boolean end) {
        View neighbour = getChildAt(beyond);
        if (neighbour != null && !motion.arriving(neighbour)) return neighbour.getTranslationY();
        if (neighbour == null && end) return beyond > own ? motion.footShift() : 0f;
        return getChildAt(own).getTranslationY();
    }

    /** From a row's start to its text: behind its icon where it has one. */
    private float wordsStart(View row) {
        View icon = row.findViewById(android.R.id.icon);
        if (icon == null || icon.getVisibility() != VISIBLE || !leads(row, icon)) return inset;
        android.view.ViewGroup.MarginLayoutParams room = (android.view.ViewGroup.MarginLayoutParams) icon.getLayoutParams();
        return row.getPaddingStart() + icon.getLayoutParams().width + room.getMarginEnd();
    }

    private static boolean leads(View row, View icon) {
        return icon.getParent() == row && ((android.view.ViewGroup) row).getChildAt(0) == icon;
    }

    private void drawLift(Canvas canvas, View row, int place) {
        float control = getResources().getDimension(R.dimen.nj_radius_control);
        float top = place == ON_CANVAS ? control : (place & FIRST) != 0 ? radius : 0;
        float bottom = place == ON_CANVAS ? control : (place & LAST) != 0 ? radius : 0;
        lift.setCornerRadii(new float[] {top, top, top, top, bottom, bottom, bottom, bottom});
        int y = Math.round(row.getY());
        lift.setBounds(row.getLeft(), y, row.getRight(), y + row.getHeight());
        lift.draw(canvas);
    }

    /** The rows take no hover of their own: the list answers a pointer with the row's lift. */
    @Override
    public boolean onInterceptHoverEvent(MotionEvent event) {
        int now = event.getActionMasked() == MotionEvent.ACTION_HOVER_EXIT ? INVALID_POSITION
                : pointToPosition(Math.round(event.getX()), Math.round(event.getY()));
        if (now != hovered) {
            hovered = now;
            invalidate();
        }
        return super.onInterceptHoverEvent(event);
    }
}
